//! Multi-Deployment running imageID/digest, ReplicaSet revision, Ready state, and read-only HTTP verification.

use super::{
    prepare_exec_ctx, run_kubectl_json, validate_k8s_label, TOOL_RELEASE_VERIFY,
};
use crate::mcp::tools::{DispatchErr, DispatchOk};
use crate::mcp::ServerShared;
use crate::redact::redact_sensitive;
use serde::Serialize;
use serde_json::{json, Value};
use std::{
    collections::{BTreeSet, HashMap},
    time::{Duration, Instant},
};

// ── 1. Release Verify Engine ─────────────────────────────────────────────────

#[derive(Debug, Clone)]
pub(crate) struct ReleaseVerifySpec {
    pub name: String,
    pub expected_digest: Option<String>,
    pub expected_image: Option<String>,
    pub container: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ReplicaVersionInfo {
    pub pod_name: String,
    pub container_name: String,
    pub replica_set: String,
    pub revision: Option<u64>,
    pub is_current_replica_set: bool,
    pub declared_image: String,
    pub running_image: String,
    pub image_id: String,
    pub image_digest: String,
    pub started_at: String,
    pub ready: bool,
    pub phase: String,
    pub restarts: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub waiting_reason: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DeploymentReleaseVerify {
    pub deployment: String,
    pub verdict: String,
    pub verdict_label: String,
    pub desired_replicas: u64,
    pub ready_replicas: u64,
    pub updated_replicas: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub current_replica_set: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub current_revision: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expected_digest: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expected_image: Option<String>,
    pub unique_running_digests: Vec<String>,
    pub replicas: Vec<ReplicaVersionInfo>,
}

fn extract_digest(image_id: &str) -> String {
    if let Some(idx) = image_id.find("sha256:") {
        let rest = &image_id[idx..];
        rest.split_whitespace().next().unwrap_or(rest).to_string()
    } else {
        image_id.trim().to_string()
    }
}

fn digest_matches(actual_image_id: &str, actual_digest: &str, expected: &str) -> bool {
    let exp = expected.trim().to_ascii_lowercase();
    if exp.is_empty() {
        return true;
    }
    let exp_norm = exp.strip_prefix("sha256:").unwrap_or(&exp);
    let act_norm = actual_digest
        .to_ascii_lowercase()
        .strip_prefix("sha256:")
        .unwrap_or(&actual_digest.to_ascii_lowercase())
        .to_string();
    let act_id_lower = actual_image_id.to_ascii_lowercase();
    act_norm == exp_norm
        || (exp_norm.len() >= 12 && act_norm.starts_with(exp_norm))
        || act_id_lower.contains(&exp)
}

pub(crate) fn evaluate_release_verify(
    deployments_json: &Value,
    replicasets_json: &Value,
    pods_json: &Value,
    specs: &[ReleaseVerifySpec],
) -> Vec<DeploymentReleaseVerify> {
    let deploys = deployments_json["items"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let rsets = replicasets_json["items"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let pods = pods_json["items"].as_array().cloned().unwrap_or_default();

    let mut results = Vec::with_capacity(specs.len());
    for spec in specs {
        let Some(dep) = deploys
            .iter()
            .find(|d| d["metadata"]["name"].as_str() == Some(spec.name.as_str()))
        else {
            results.push(DeploymentReleaseVerify {
                deployment: spec.name.clone(),
                verdict: "not_found".into(),
                verdict_label: "未找到对应 Deployment".into(),
                desired_replicas: 0,
                ready_replicas: 0,
                updated_replicas: 0,
                current_replica_set: None,
                current_revision: None,
                expected_digest: spec.expected_digest.clone(),
                expected_image: spec.expected_image.clone(),
                unique_running_digests: vec![],
                replicas: vec![],
            });
            continue;
        };

        let dep_uid = dep["metadata"]["uid"].as_str().unwrap_or("");
        let desired = dep["spec"]["replicas"].as_u64().unwrap_or(1);
        let ready_count = dep["status"]["readyReplicas"].as_u64().unwrap_or(0);
        let updated_count = dep["status"]["updatedReplicas"].as_u64().unwrap_or(0);

        // Owned ReplicaSets + their revisions
        let mut owned_rs: Vec<(String, String, Option<u64>)> = rsets
            .iter()
            .filter(|rs| {
                rs["metadata"]["ownerReferences"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .any(|o| {
                        o["kind"].as_str() == Some("Deployment")
                            && (o["name"].as_str() == Some(spec.name.as_str())
                                || (!dep_uid.is_empty() && o["uid"].as_str() == Some(dep_uid)))
                    })
            })
            .map(|rs| {
                let name = rs["metadata"]["name"].as_str().unwrap_or("").to_string();
                let uid = rs["metadata"]["uid"].as_str().unwrap_or("").to_string();
                let rev = rs["metadata"]["annotations"]["deployment.kubernetes.io/revision"]
                    .as_str()
                    .and_then(|s| s.parse::<u64>().ok());
                (name, uid, rev)
            })
            .collect();
        owned_rs.sort_by(|a, b| b.2.unwrap_or(0).cmp(&a.2.unwrap_or(0)).then(a.0.cmp(&b.0)));

        let current_rs = owned_rs.first().map(|(n, _, _)| n.clone());
        let current_rev = owned_rs.first().and_then(|(_, _, r)| *r);
        let rs_by_name: HashMap<&str, Option<u64>> = owned_rs
            .iter()
            .map(|(n, _, r)| (n.as_str(), *r))
            .collect();
        let rs_by_uid: HashMap<&str, (&str, Option<u64>)> = owned_rs
            .iter()
            .filter(|(_, u, _)| !u.is_empty())
            .map(|(n, u, r)| (u.as_str(), (n.as_str(), *r)))
            .collect();

        let mut replicas = Vec::new();
        for pod in &pods {
            // Find owning ReplicaSet
            let owner_rs = pod["metadata"]["ownerReferences"]
                .as_array()
                .into_iter()
                .flatten()
                .find_map(|o| {
                    if o["kind"].as_str() != Some("ReplicaSet") {
                        return None;
                    }
                    let oname = o["name"].as_str().unwrap_or("");
                    let ouid = o["uid"].as_str().unwrap_or("");
                    if let Some((rn, rev)) = rs_by_uid.get(ouid) {
                        return Some((rn.to_string(), *rev));
                    }
                    if let Some(rev) = rs_by_name.get(oname) {
                        return Some((oname.to_string(), *rev));
                    }
                    None
                });
            let Some((rs_name, rs_rev)) = owner_rs else {
                continue;
            };
            let pod_name = pod["metadata"]["name"].as_str().unwrap_or("").to_string();
            let phase = pod["status"]["phase"].as_str().unwrap_or("Unknown").to_string();
            let pod_start = pod["status"]["startTime"].as_str().unwrap_or("").to_string();
            let declared_map: HashMap<&str, &str> = pod["spec"]["containers"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|c| Some((c["name"].as_str()?, c["image"].as_str().unwrap_or(""))))
                .collect();

            let statuses = pod["status"]["containerStatuses"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            if statuses.is_empty() {
                for (cname, dimg) in &declared_map {
                    if spec.container.as_deref().is_some_and(|want| want != *cname) {
                        continue;
                    }
                    replicas.push(ReplicaVersionInfo {
                        pod_name: pod_name.clone(),
                        container_name: (*cname).to_string(),
                        replica_set: rs_name.clone(),
                        revision: rs_rev,
                        is_current_replica_set: current_rs.as_deref() == Some(rs_name.as_str()),
                        declared_image: (*dimg).to_string(),
                        running_image: String::new(),
                        image_id: String::new(),
                        image_digest: String::new(),
                        started_at: pod_start.clone(),
                        ready: false,
                        phase: phase.clone(),
                        restarts: 0,
                        waiting_reason: Some("Pending".into()),
                    });
                }
                continue;
            }
            for cs in statuses {
                let cname = cs["name"].as_str().unwrap_or("").to_string();
                if spec
                    .container
                    .as_deref()
                    .is_some_and(|want| want != cname.as_str())
                {
                    continue;
                }
                let running_image = cs["image"].as_str().unwrap_or("").to_string();
                let image_id = cs["imageID"].as_str().unwrap_or("").to_string();
                let image_digest = extract_digest(&image_id);
                let declared_image = declared_map
                    .get(cname.as_str())
                    .copied()
                    .unwrap_or(&running_image)
                    .to_string();
                let started_at = cs["state"]["running"]["startedAt"]
                    .as_str()
                    .or_else(|| cs["lastState"]["terminated"]["startedAt"].as_str())
                    .unwrap_or(&pod_start)
                    .to_string();
                let ready = cs["ready"].as_bool().unwrap_or(false);
                let restarts = cs["restartCount"].as_u64().unwrap_or(0);
                let waiting_reason = cs["state"]["waiting"]["reason"]
                    .as_str()
                    .or_else(|| cs["state"]["terminated"]["reason"].as_str())
                    .map(str::to_string);
                replicas.push(ReplicaVersionInfo {
                    pod_name: pod_name.clone(),
                    container_name: cname,
                    replica_set: rs_name.clone(),
                    revision: rs_rev,
                    is_current_replica_set: current_rs.as_deref() == Some(rs_name.as_str()),
                    declared_image,
                    running_image,
                    image_id,
                    image_digest,
                    started_at,
                    ready,
                    phase: phase.clone(),
                    restarts,
                    waiting_reason,
                });
            }
        }
        replicas.sort_by(|a, b| a.pod_name.cmp(&b.pod_name).then(a.container_name.cmp(&b.container_name)));

        let unique_digests: Vec<String> = replicas
            .iter()
            .map(|r| {
                if !r.image_digest.is_empty() {
                    r.image_digest.clone()
                } else {
                    r.running_image.clone()
                }
            })
            .filter(|s| !s.is_empty())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();

        let all_ready = !replicas.is_empty()
            && replicas.iter().all(|r| r.ready && r.phase == "Running")
            && ready_count >= desired;
        let has_expected = spec.expected_digest.is_some() || spec.expected_image.is_some();

        let (verdict, verdict_label) = if replicas.is_empty() {
            ("no_running_replicas", "无运行中副本")
        } else if unique_digests.len() > 1 {
            ("mixed_versions", "副本运行镜像摘要不一致（存在新旧混跑）")
        } else if has_expected {
            let matches_all = replicas.iter().all(|r| {
                let dig_ok = spec
                    .expected_digest
                    .as_deref()
                    .is_none_or(|exp| digest_matches(&r.image_id, &r.image_digest, exp));
                let img_ok = spec.expected_image.as_deref().is_none_or(|exp| {
                    r.running_image == exp
                        || r.declared_image == exp
                        || r.running_image.ends_with(exp)
                });
                dig_ok && img_ok
            });
            if !matches_all {
                ("mismatch", "运行镜像与预期版本不匹配")
            } else if !all_ready {
                ("not_ready", "镜像摘要已匹配，但存在未 Ready 副本")
            } else {
                ("verified_match", "已核验一致（摘要匹配且全部 Ready）")
            }
        } else if !all_ready {
            ("not_ready", "副本版本一致，但存在未 Ready 副本（目标版本待核对）")
        } else {
            ("consistent_unverified", "副本版本一致，目标版本待核对")
        };

        results.push(DeploymentReleaseVerify {
            deployment: spec.name.clone(),
            verdict: verdict.into(),
            verdict_label: verdict_label.into(),
            desired_replicas: desired,
            ready_replicas: ready_count,
            updated_replicas: updated_count,
            current_replica_set: current_rs,
            current_revision: current_rev,
            expected_digest: spec.expected_digest.clone(),
            expected_image: spec.expected_image.clone(),
            unique_running_digests: unique_digests,
            replicas,
        });
    }
    results
}

async fn run_readonly_http_verify(spec: &Value) -> Value {
    let url = spec["url"].as_str().map(str::trim).unwrap_or("");
    let expected_status = spec["expectedStatus"].as_u64().unwrap_or(200) as u16;
    let max_latency_ms = spec["maxLatencyMs"].as_u64();
    let expected_contains = spec["expectedContains"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty());

    if url.is_empty() || !(url.starts_with("http://") || url.starts_with("https://")) {
        return json!({
            "passed": false,
            "url": url,
            "detail": "只读 HTTP 校验仅支持 http:// 或 https:// 地址。"
        });
    }
    if url.contains("169.254.169.254") || url.contains("metadata.google.internal") {
        return json!({
            "passed": false,
            "url": url,
            "detail": "已拦截云元数据地址访问。"
        });
    }

    let started = Instant::now();
    let client = match reqwest::Client::builder()
        .timeout(Duration::from_secs(12))
        .build()
    {
        Ok(c) => c,
        Err(e) => {
            return json!({
                "passed": false,
                "url": url,
                "detail": format!("HTTP 客户端初始化失败：{e}")
            });
        }
    };
    match client.get(url).send().await {
        Ok(resp) => {
            let status = resp.status().as_u16();
            let body = resp.text().await.unwrap_or_default();
            let elapsed_ms = started.elapsed().as_millis() as u64;
            let status_ok = status == expected_status;
            let latency_ok = max_latency_ms.is_none_or(|lim| elapsed_ms <= lim);
            let body_ok = expected_contains.is_none_or(|needle| body.contains(needle));
            let passed = status_ok && latency_ok && body_ok;
            json!({
                "passed": passed,
                "url": url,
                "status": status,
                "expectedStatus": expected_status,
                "durationMs": elapsed_ms,
                "bodyMatched": body_ok,
                "detail": format!(
                    "HTTP {status} (期望 {expected_status}) · {elapsed_ms}ms{}",
                    if body_ok { "" } else { " · 响应体未命中预期关键字" }
                ),
            })
        }
        Err(e) => json!({
            "passed": false,
            "url": url,
            "durationMs": started.elapsed().as_millis() as u64,
            "detail": redact_sensitive(&format!("HTTP 校验失败：{e}")),
        }),
    }
}


pub(super) async fn dispatch_release_verify(
    shared: &ServerShared,
    args: &Value,
) -> Result<DispatchOk, DispatchErr> {
    let exec_ctx = prepare_exec_ctx(shared, args, TOOL_RELEASE_VERIFY).await?;
    let ns_raw = args.get("namespace").and_then(Value::as_str).unwrap_or("");
    let ns = validate_k8s_label(ns_raw, "namespace")
        .map_err(|e| ("kube".into(), TOOL_RELEASE_VERIFY.into(), true, e))?;

    let raw_deps = args
        .get("deployments")
        .and_then(Value::as_array)
        .ok_or_else(|| {
            (
                "kube".into(),
                TOOL_RELEASE_VERIFY.into(),
                true,
                "deployments 必须是非空数组".into(),
            )
        })?;
    if raw_deps.is_empty() || raw_deps.len() > 20 {
        return Err((
            "kube".into(),
            TOOL_RELEASE_VERIFY.into(),
            true,
            "deployments 数量需在 1~20 之间".into(),
        ));
    }

    let mut specs = Vec::with_capacity(raw_deps.len());
    for item in raw_deps {
        if let Some(s) = item.as_str() {
            let name = validate_k8s_label(s, "deployment")
                .map_err(|e| ("kube".into(), TOOL_RELEASE_VERIFY.into(), true, e))?;
            specs.push(ReleaseVerifySpec {
                name,
                expected_digest: None,
                expected_image: None,
                container: None,
            });
        } else if let Some(obj) = item.as_object() {
            let name = validate_k8s_label(
                obj.get("name").and_then(Value::as_str).unwrap_or(""),
                "deployment.name",
            )
            .map_err(|e| ("kube".into(), TOOL_RELEASE_VERIFY.into(), true, e))?;
            let expected_digest = obj
                .get("expectedDigest")
                .or_else(|| obj.get("expected_digest"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let expected_image = obj
                .get("expectedImage")
                .or_else(|| obj.get("expected_image"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let container = match obj
                .get("container")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                Some(c) => Some(
                    validate_k8s_label(c, "container")
                        .map_err(|e| ("kube".into(), TOOL_RELEASE_VERIFY.into(), true, e))?,
                ),
                None => None,
            };
            specs.push(ReleaseVerifySpec {
                name,
                expected_digest,
                expected_image,
                container,
            });
        } else {
            return Err((
                "kube".into(),
                TOOL_RELEASE_VERIFY.into(),
                true,
                "deployments 元素必须为字符串或对象".into(),
            ));
        }
    }

    let dep_args = vec!["-n".into(), ns.clone(), "get".into(), "deployments".into(), "-o".into(), "json".into()];
    let rs_args = vec!["-n".into(), ns.clone(), "get".into(), "replicasets".into(), "-o".into(), "json".into()];
    let pod_args = vec!["-n".into(), ns.clone(), "get".into(), "pods".into(), "-o".into(), "json".into()];

    let (dep_res, rs_res, pod_res) = tokio::join!(
        run_kubectl_json(shared, &exec_ctx, &dep_args, 20),
        run_kubectl_json(shared, &exec_ctx, &rs_args, 20),
        run_kubectl_json(shared, &exec_ctx, &pod_args, 20),
    );
    let dep_json = dep_res.map_err(|e| (exec_ctx.target.context.clone(), TOOL_RELEASE_VERIFY.into(), false, e))?;
    let rs_json = rs_res.unwrap_or_else(|_| json!({ "items": [] }));
    let pod_json = pod_res.map_err(|e| (exec_ctx.target.context.clone(), TOOL_RELEASE_VERIFY.into(), false, e))?;

    let verified = evaluate_release_verify(&dep_json, &rs_json, &pod_json, &specs);
    let http_check = match args.get("verifyHttp").or_else(|| args.get("verify_http")) {
        Some(spec) if spec.is_object() => Some(run_readonly_http_verify(spec).await),
        _ => None,
    };

    let all_consistent = verified
        .iter()
        .all(|d| matches!(d.verdict.as_str(), "verified_match" | "consistent_unverified"));
    let has_mismatch = verified
        .iter()
        .any(|d| matches!(d.verdict.as_str(), "mismatch" | "mixed_versions" | "not_found" | "no_running_replicas"));
    let http_ok = http_check
        .as_ref()
        .is_none_or(|c| c["passed"].as_bool().unwrap_or(false));

    let overall_status = if has_mismatch || !http_ok {
        "failed"
    } else if all_consistent && verified.iter().all(|d| d.verdict == "verified_match") {
        "verified"
    } else if all_consistent {
        "consistent_unverified"
    } else {
        "degraded"
    };

    let payload = json!({
        "cluster": exec_ctx.target.echo_json(),
        "namespace": ns,
        "overallStatus": overall_status,
        "deployments": verified,
        "businessVerify": http_check,
    });
    let audit = format!(
        "kube:release_verify · {} / {} ({})",
        exec_ctx.target.context,
        ns,
        specs.iter().map(|s| s.name.as_str()).collect::<Vec<_>>().join(",")
    );
    Ok((
        exec_ctx.target.context,
        audit,
        serde_json::to_string_pretty(&payload).unwrap_or_default(),
    ))
}
