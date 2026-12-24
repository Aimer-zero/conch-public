//! Auditable AI SRE Remediation Engine (Diagnose -> Minimal Patch Diff -> Server-Side Dry-Run -> Apply).
//!
//! Inspects live Pod / Deployment specs, container states, and Warning events to synthesize
//! minimal RFC 6902 JSON Patch remediation proposals with human-readable unified YAML diffs,
//! native Kubernetes `?dryRun=All` server-side validation, and explicit human-approved apply.

use super::{aks, json, label, text, PodRef, Scope};
use serde::{Deserialize, Serialize};
use serde_json::{json as j, Value};
use tauri::State;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RemediationProposal {
    pub id: String,
    pub title: String,
    pub diagnosis: String,
    /// `"low" | "medium" | "high"`
    pub risk: String,
    /// `"Deployment" | "StatefulSet" | "DaemonSet" | "Pod"`
    pub target_kind: String,
    pub target_name: String,
    pub namespace: String,
    /// `"json" | "merge"`
    pub patch_type: String,
    pub patch_json: String,
    pub before_yaml: String,
    pub after_yaml: String,
    pub diff_preview: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemediationPlan {
    pub target_kind: String,
    pub target_name: String,
    pub namespace: String,
    pub status_summary: String,
    pub proposals: Vec<RemediationProposal>,
    pub ai_prompt: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemediationDryRunResult {
    pub passed: bool,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub validated_yaml: Option<String>,
}

/// Parses Kubernetes memory quantities like `128Mi`, `512Mi`, `1Gi`, `2048Mi` into MiB.
pub fn parse_memory_mib(raw: &str) -> Option<u64> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    if let Some(n) = s.strip_suffix("Gi").and_then(|v| v.parse::<u64>().ok()) {
        return Some(n.saturating_mul(1024));
    }
    if let Some(n) = s.strip_suffix("Mi").and_then(|v| v.parse::<u64>().ok()) {
        return Some(n);
    }
    if let Some(n) = s.strip_suffix("Ki").and_then(|v| v.parse::<u64>().ok()) {
        return Some((n / 1024).max(1));
    }
    if let Some(n) = s.strip_suffix('G').and_then(|v| v.parse::<u64>().ok()) {
        return Some(n.saturating_mul(1000));
    }
    if let Some(n) = s.strip_suffix('M').and_then(|v| v.parse::<u64>().ok()) {
        return Some(n);
    }
    s.parse::<u64>().ok().map(|bytes| (bytes / (1024 * 1024)).max(1))
}

pub fn format_memory_mib(mib: u64) -> String {
    if mib >= 1024 && mib.is_multiple_of(1024) {
        format!("{}Gi", mib / 1024)
    } else {
        format!("{mib}Mi")
    }
}

pub fn parse_cpu_millicores(raw: &str) -> Option<u64> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    if let Some(m) = s.strip_suffix('m').and_then(|v| v.parse::<u64>().ok()) {
        return Some(m);
    }
    s.parse::<f64>()
        .ok()
        .filter(|v| v.is_finite() && *v > 0.0)
        .map(|cores| (cores * 1000.0).round() as u64)
}

fn simple_unified_diff(before: &str, after: &str) -> String {
    let mut out = String::from("--- current\n+++ proposed\n");
    for line in before.lines() {
        out.push_str("- ");
        out.push_str(line);
        out.push('\n');
    }
    for line in after.lines() {
        out.push_str("+ ");
        out.push_str(line);
        out.push('\n');
    }
    out
}

fn resolve_owner_deployment(pod: &Value) -> Option<String> {
    let owners = pod["metadata"]["ownerReferences"].as_array()?;
    for o in owners {
        let kind = text(&o["kind"]);
        let name = text(&o["name"]);
        if kind == "ReplicaSet" && !name.is_empty() {
            if let Some((prefix, _)) = name.rsplit_once('-') {
                if label(prefix) {
                    return Some(prefix.to_string());
                }
            }
        }
    }
    None
}

/// Pure remediation analyzer for cluster inspection.
pub fn synthesize_remediation_plan(
    target_kind: &str,
    target_name: &str,
    namespace: &str,
    workload_obj: &Value,
    pod_statuses: Option<&Value>,
    events: &[Value],
) -> RemediationPlan {
    let is_deployment = target_kind == "Deployment";
    let base_ptr = if is_deployment {
        "/spec/template/spec/containers"
    } else {
        "/spec/containers"
    };
    let pod_spec = if is_deployment {
        &workload_obj["spec"]["template"]["spec"]
    } else {
        &workload_obj["spec"]
    };
    let containers = pod_spec["containers"].as_array().cloned().unwrap_or_default();

    let status_root = pod_statuses.unwrap_or(&workload_obj["status"]);
    let container_statuses = status_root["containerStatuses"]
        .as_array()
        .cloned()
        .unwrap_or_default();

    let mut oom_containers: Vec<String> = Vec::new();
    let mut image_pull_containers: Vec<String> = Vec::new();
    let mut crashloop_containers: Vec<String> = Vec::new();

    for st in &container_statuses {
        let cname = text(&st["name"]).to_string();
        if text(&st["lastState"]["terminated"]["reason"]) == "OOMKilled"
            || text(&st["state"]["terminated"]["reason"]) == "OOMKilled"
        {
            oom_containers.push(cname.clone());
        }
        let wait_reason = text(&st["state"]["waiting"]["reason"]);
        if matches!(wait_reason, "ImagePullBackOff" | "ErrImagePull") {
            image_pull_containers.push(cname.clone());
        }
        if wait_reason == "CrashLoopBackOff" {
            crashloop_containers.push(cname.clone());
        }
    }

    let mut unschedulable_cpu = false;
    let mut unschedulable_mem = false;
    let mut liveness_unhealthy = false;
    let mut event_summaries: Vec<String> = Vec::new();
    for ev in events.iter().take(20) {
        let reason = text(&ev["reason"]);
        let msg = text(&ev["message"]);
        if !reason.is_empty() {
            event_summaries.push(format!("[{reason}] {msg}"));
        }
        let lower = msg.to_ascii_lowercase();
        if reason == "FailedScheduling" && lower.contains("insufficient cpu") {
            unschedulable_cpu = true;
        }
        if reason == "FailedScheduling" && lower.contains("insufficient memory") {
            unschedulable_mem = true;
        }
        if reason == "Unhealthy" && lower.contains("liveness") {
            liveness_unhealthy = true;
        }
        if lower.contains("oomkilled") && oom_containers.is_empty() {
            if let Some(first) = containers.first().map(|c| text(&c["name"]).to_string()) {
                if !first.is_empty() {
                    oom_containers.push(first);
                }
            }
        }
    }

    let mut proposals: Vec<RemediationProposal> = Vec::new();

    for (idx, c) in containers.iter().enumerate() {
        let cname = text(&c["name"]);
        if cname.is_empty() {
            continue;
        }
        let res = &c["resources"];
        let has_resources = res.is_object();
        let has_limits = res["limits"].is_object();
        let has_requests = res["requests"].is_object();
        let cur_mem_limit = text(&res["limits"]["memory"]);
        let cur_mem_req = text(&res["requests"]["memory"]);
        let cur_cpu_req = text(&res["requests"]["cpu"]);

        // 1. OOMKilled -> double memory limit cleanly (capped at 16Gi)
        if oom_containers.iter().any(|n| n == cname) {
            let cur_mib = parse_memory_mib(cur_mem_limit).unwrap_or(256);
            let next_mib = (cur_mib.saturating_mul(2)).clamp(256, 16 * 1024);
            let next_str = format_memory_mib(next_mib);
            let mut ops = Vec::new();
            if !has_resources {
                ops.push(j!({"op": "add", "path": format!("{base_ptr}/{idx}/resources"), "value": {"limits": {"memory": next_str}}}));
            } else if !has_limits {
                ops.push(j!({"op": "add", "path": format!("{base_ptr}/{idx}/resources/limits"), "value": {"memory": next_str}}));
            } else {
                ops.push(j!({"op": "add", "path": format!("{base_ptr}/{idx}/resources/limits/memory"), "value": next_str}));
            }
            let before = format!(
                "container: {cname}\nresources:\n  limits:\n    memory: {}",
                if cur_mem_limit.is_empty() { "<unset>" } else { cur_mem_limit }
            );
            let after = format!("container: {cname}\nresources:\n  limits:\n    memory: {next_str}");
            proposals.push(RemediationProposal {
                id: format!("oom-{cname}"),
                title: format!("Increase memory limit for `{cname}` ({} -> {next_str})", if cur_mem_limit.is_empty() { "unset" } else { cur_mem_limit }),
                diagnosis: format!("Container `{cname}` terminated with OOMKilled. Doubling memory limit from {} to {next_str} prevents repeat OOM restarts.", if cur_mem_limit.is_empty() { "default" } else { cur_mem_limit }),
                risk: "low".into(),
                target_kind: target_kind.to_string(),
                target_name: target_name.to_string(),
                namespace: namespace.to_string(),
                patch_type: "json".into(),
                patch_json: serde_json::to_string_pretty(&ops).unwrap_or_default(),
                diff_preview: simple_unified_diff(&before, &after),
                before_yaml: before,
                after_yaml: after,
            });
        }

        // 2. CrashLoopBackOff with Liveness probe failure -> extend initialDelaySeconds & failureThreshold
        if (crashloop_containers.iter().any(|n| n == cname) || liveness_unhealthy)
            && c["livenessProbe"].is_object()
        {
            let cur_delay = c["livenessProbe"]["initialDelaySeconds"].as_u64().unwrap_or(10);
            let cur_fail = c["livenessProbe"]["failureThreshold"].as_u64().unwrap_or(3);
            let next_delay = (cur_delay + 30).min(180);
            let next_fail = cur_fail.max(5);
            let ops = vec![
                j!({"op": "add", "path": format!("{base_ptr}/{idx}/livenessProbe/initialDelaySeconds"), "value": next_delay}),
                j!({"op": "add", "path": format!("{base_ptr}/{idx}/livenessProbe/failureThreshold"), "value": next_fail}),
            ];
            let before = format!(
                "container: {cname}\nlivenessProbe:\n  initialDelaySeconds: {cur_delay}\n  failureThreshold: {cur_fail}"
            );
            let after = format!(
                "container: {cname}\nlivenessProbe:\n  initialDelaySeconds: {next_delay}\n  failureThreshold: {next_fail}"
            );
            proposals.push(RemediationProposal {
                id: format!("probe-{cname}"),
                title: format!("Relax livenessProbe startup grace for `{cname}` ({cur_delay}s -> {next_delay}s)"),
                diagnosis: format!("Container `{cname}` is restarting due to liveness probe failures during startup. Increasing initialDelaySeconds to {next_delay}s and failureThreshold to {next_fail} prevents premature kills."),
                risk: "low".into(),
                target_kind: target_kind.to_string(),
                target_name: target_name.to_string(),
                namespace: namespace.to_string(),
                patch_type: "json".into(),
                patch_json: serde_json::to_string_pretty(&ops).unwrap_or_default(),
                diff_preview: simple_unified_diff(&before, &after),
                before_yaml: before,
                after_yaml: after,
            });
        }

        // 3. Unschedulable CPU/Memory -> right-size requests down by 30%
        if (unschedulable_cpu && !cur_cpu_req.is_empty()) || (unschedulable_mem && !cur_mem_req.is_empty()) {
            let mut ops = Vec::new();
            let mut before_lines = vec![format!("container: {cname}"), "resources:".into(), "  requests:".into()];
            let mut after_lines = vec![format!("container: {cname}"), "resources:".into(), "  requests:".into()];
            if unschedulable_cpu {
                if let Some(m) = parse_cpu_millicores(cur_cpu_req) {
                    let next_m = ((m * 70) / 100).max(50);
                    let next_cpu = format!("{next_m}m");
                    ops.push(j!({"op": "replace", "path": format!("{base_ptr}/{idx}/resources/requests/cpu"), "value": next_cpu}));
                    before_lines.push(format!("    cpu: {cur_cpu_req}"));
                    after_lines.push(format!("    cpu: {next_cpu}"));
                }
            }
            if unschedulable_mem {
                if let Some(mib) = parse_memory_mib(cur_mem_req) {
                    let next_mib = ((mib * 70) / 100).max(64);
                    let next_mem = format_memory_mib(next_mib);
                    ops.push(j!({"op": "replace", "path": format!("{base_ptr}/{idx}/resources/requests/memory"), "value": next_mem}));
                    before_lines.push(format!("    memory: {cur_mem_req}"));
                    after_lines.push(format!("    memory: {next_mem}"));
                }
            }
            if !ops.is_empty() && has_requests {
                let before = before_lines.join("\n");
                let after = after_lines.join("\n");
                proposals.push(RemediationProposal {
                    id: format!("sched-{cname}"),
                    title: format!("Right-size resource requests for `{cname}` to unblock scheduling"),
                    diagnosis: "FailedScheduling event indicates insufficient cluster CPU/memory. Trimming requests by 30% allows pods to schedule while preserving limits.".into(),
                    risk: "medium".into(),
                    target_kind: target_kind.to_string(),
                    target_name: target_name.to_string(),
                    namespace: namespace.to_string(),
                    patch_type: "json".into(),
                    patch_json: serde_json::to_string_pretty(&ops).unwrap_or_default(),
                    diff_preview: simple_unified_diff(&before, &after),
                    before_yaml: before,
                    after_yaml: after,
                });
            }
        }

        // 4. ImagePullBackOff with imagePullPolicy: Always -> switch to IfNotPresent
        if image_pull_containers.iter().any(|n| n == cname) {
            let cur_pol = text(&c["imagePullPolicy"]);
            if cur_pol != "IfNotPresent" {
                let ops = vec![j!({"op": "add", "path": format!("{base_ptr}/{idx}/imagePullPolicy"), "value": "IfNotPresent"})];
                let before = format!(
                    "container: {cname}\nimage: {}\nimagePullPolicy: {}",
                    text(&c["image"]),
                    if cur_pol.is_empty() { "Always" } else { cur_pol }
                );
                let after = format!(
                    "container: {cname}\nimage: {}\nimagePullPolicy: IfNotPresent",
                    text(&c["image"])
                );
                proposals.push(RemediationProposal {
                    id: format!("imgpull-{cname}"),
                    title: format!("Set imagePullPolicy: IfNotPresent on `{cname}`"),
                    diagnosis: format!("Container `{cname}` failed image pull. Switching imagePullPolicy to IfNotPresent allows node-cached images and reduces registry rate-limit errors."),
                    risk: "low".into(),
                    target_kind: target_kind.to_string(),
                    target_name: target_name.to_string(),
                    namespace: namespace.to_string(),
                    patch_type: "json".into(),
                    patch_json: serde_json::to_string_pretty(&ops).unwrap_or_default(),
                    diff_preview: simple_unified_diff(&before, &after),
                    before_yaml: before,
                    after_yaml: after,
                });
            }
        }

        // 5. Security hardening: privileged container -> drop privileged + allowPrivilegeEscalation
        if c["securityContext"]["privileged"].as_bool() == Some(true) {
            let ops = vec![
                j!({"op": "replace", "path": format!("{base_ptr}/{idx}/securityContext/privileged"), "value": false}),
                j!({"op": "add", "path": format!("{base_ptr}/{idx}/securityContext/allowPrivilegeEscalation"), "value": false}),
            ];
            let before = format!("container: {cname}\nsecurityContext:\n  privileged: true");
            let after = format!("container: {cname}\nsecurityContext:\n  privileged: false\n  allowPrivilegeEscalation: false");
            proposals.push(RemediationProposal {
                id: format!("sec-priv-{cname}"),
                title: format!("Disable privileged mode on `{cname}`"),
                diagnosis: format!("Container `{cname}` runs in privileged mode, violating Kubernetes Pod Security Restricted baseline."),
                risk: "high".into(),
                target_kind: target_kind.to_string(),
                target_name: target_name.to_string(),
                namespace: namespace.to_string(),
                patch_type: "json".into(),
                patch_json: serde_json::to_string_pretty(&ops).unwrap_or_default(),
                diff_preview: simple_unified_diff(&before, &after),
                before_yaml: before,
                after_yaml: after,
            });
        }

        // 6. Missing resource limits -> propose safe baseline limits
        if !has_limits && proposals.len() < 4 {
            let ops = if !has_resources {
                vec![j!({"op": "add", "path": format!("{base_ptr}/{idx}/resources"), "value": {"requests": {"cpu": "100m", "memory": "128Mi"}, "limits": {"cpu": "500m", "memory": "512Mi"}}})]
            } else {
                vec![j!({"op": "add", "path": format!("{base_ptr}/{idx}/resources/limits"), "value": {"cpu": "500m", "memory": "512Mi"}})]
            };
            let before = format!("container: {cname}\nresources:\n  limits: <unset>");
            let after = format!("container: {cname}\nresources:\n  limits:\n    cpu: 500m\n    memory: 512Mi");
            proposals.push(RemediationProposal {
                id: format!("limits-{cname}"),
                title: format!("Add baseline CPU/Memory limits to `{cname}`"),
                diagnosis: format!("Container `{cname}` has no CPU/Memory limits configured, risking noisy-neighbor node starvation."),
                risk: "low".into(),
                target_kind: target_kind.to_string(),
                target_name: target_name.to_string(),
                namespace: namespace.to_string(),
                patch_type: "json".into(),
                patch_json: serde_json::to_string_pretty(&ops).unwrap_or_default(),
                diff_preview: simple_unified_diff(&before, &after),
                before_yaml: before,
                after_yaml: after,
            });
        }
    }

    let status_summary = if !oom_containers.is_empty() {
        format!("OOMKilled detected on {}", oom_containers.join(", "))
    } else if !crashloop_containers.is_empty() {
        format!("CrashLoopBackOff detected on {}", crashloop_containers.join(", "))
    } else if !image_pull_containers.is_empty() {
        format!("ImagePullBackOff detected on {}", image_pull_containers.join(", "))
    } else if unschedulable_cpu || unschedulable_mem {
        "FailedScheduling: insufficient cluster capacity".into()
    } else {
        format!("{target_kind}/{target_name} baseline hygiene & hardening review")
    };

    let ai_prompt = format!(
        "Diagnose and propose a minimal Kubernetes patch for {target_kind} {namespace}/{target_name}.\nStatus: {status_summary}\nRecent events:\n{}\nProvide root cause, exact strategic/JSON patch, and rollout verification steps.",
        if event_summaries.is_empty() {
            "- No warning events recorded".into()
        } else {
            event_summaries.iter().take(6).map(|e| format!("- {e}")).collect::<Vec<_>>().join("\n")
        }
    );

    RemediationPlan {
        target_kind: target_kind.to_string(),
        target_name: target_name.to_string(),
        namespace: namespace.to_string(),
        status_summary,
        proposals,
        ai_prompt,
    }
}

fn remediation_api_path(target_kind: &str, namespace: &str, target_name: &str, dry_run: bool) -> Result<String, String> {
    if !label(namespace) || !label(target_name) {
        return Err("无效的命名空间或资源名称。".into());
    }
    let base = match target_kind {
        "Deployment" => format!("/apis/apps/v1/namespaces/{namespace}/deployments/{target_name}"),
        "StatefulSet" => format!("/apis/apps/v1/namespaces/{namespace}/statefulsets/{target_name}"),
        "DaemonSet" => format!("/apis/apps/v1/namespaces/{namespace}/daemonsets/{target_name}"),
        "Pod" => format!("/api/v1/namespaces/{namespace}/pods/{target_name}"),
        _ => return Err(format!("暂不支持自动 Patch 资源类型：{target_kind}")),
    };
    if dry_run {
        Ok(format!("{base}?dryRun=All&fieldManager=conch-remediate"))
    } else {
        Ok(format!("{base}?fieldManager=conch-remediate"))
    }
}

#[tauri::command]
pub async fn kube_remediation_analyze(
    scope: Scope,
    kind: String,
    target: PodRef,
    profiles: State<'_, aks::Profiles>,
) -> Result<RemediationPlan, String> {
    target.validate()?;
    let scope = scope.bind(&profiles)?;
    let kind_lower = kind.trim().to_ascii_lowercase();

    let (target_kind, target_name, workload_obj, pod_status_opt, ns) =
        if kind_lower == "deployment" || kind_lower == "deployments" {
            let path = scope.path(&format!("apps/deployments/{}", target.name))?;
            let obj = json(&scope.get_api(&path, 4 * 1024 * 1024).await?)?;
            let ns = {
                let m = text(&obj["metadata"]["namespace"]);
                if m.is_empty() { scope.namespace.clone() } else { m.to_string() }
            };
            ("Deployment".to_string(), target.name.clone(), obj, None, ns)
        } else {
            let pod_obj = target.current_raw(&scope).await?;
            let ns = {
                let m = text(&pod_obj["metadata"]["namespace"]);
                if m.is_empty() { scope.namespace.clone() } else { m.to_string() }
            };
            if let Some(dep_name) = resolve_owner_deployment(&pod_obj) {
                let dep_path = format!("/apis/apps/v1/namespaces/{ns}/deployments/{dep_name}");
                if let Ok(raw) = scope.get_api(&dep_path, 4 * 1024 * 1024).await {
                    if let Ok(dep_obj) = json(&raw) {
                        let pod_status = pod_obj["status"].clone();
                        return Ok(synthesize_remediation_plan(
                            "Deployment",
                            &dep_name,
                            &ns,
                            &dep_obj,
                            Some(&pod_status),
                            &fetch_object_events(&scope, &ns, &target.name).await,
                        ));
                    }
                }
            }
            let st = pod_obj["status"].clone();
            ("Pod".to_string(), target.name.clone(), pod_obj, Some(st), ns)
        };

    let events = fetch_object_events(&scope, &ns, &target.name).await;
    Ok(synthesize_remediation_plan(
        &target_kind,
        &target_name,
        &ns,
        &workload_obj,
        pod_status_opt.as_ref(),
        &events,
    ))
}

async fn fetch_object_events(scope: &Scope, ns: &str, name: &str) -> Vec<Value> {
    if !label(ns) {
        return Vec::new();
    }
    let path = format!(
        "/api/v1/namespaces/{ns}/events?fieldSelector=involvedObject.name%3D{name}&limit=25"
    );
    let Ok(bytes) = scope.get_api(&path, 2 * 1024 * 1024).await else {
        return Vec::new();
    };
    let Ok(doc) = json(&bytes) else {
        return Vec::new();
    };
    doc["items"].as_array().cloned().unwrap_or_default()
}

#[tauri::command]
pub async fn kube_remediation_dry_run(
    scope: Scope,
    proposal: RemediationProposal,
    profiles: State<'_, aks::Profiles>,
) -> Result<RemediationDryRunResult, String> {
    let scope = scope.bind(&profiles)?;
    let patch_bytes = proposal.patch_json.trim().as_bytes();
    if patch_bytes.is_empty() || patch_bytes.len() > 256 * 1024 {
        return Err("补丁内容为空或超出大小限制。".into());
    }
    // Validate JSON syntax before touching the API server
    serde_json::from_slice::<Value>(patch_bytes)
        .map_err(|e| format!("补丁 JSON 语法错误：{e}"))?;

    let path = remediation_api_path(
        &proposal.target_kind,
        &proposal.namespace,
        &proposal.target_name,
        true,
    )?;
    let fingerprint = scope.tool_config().await?;
    match scope
        .raw_request("patch", &path, 4 * 1024 * 1024, Some(patch_bytes), fingerprint)
        .await
    {
        Ok(resp_bytes) => {
            let validated_yaml = json(&resp_bytes)
                .ok()
                .and_then(|v| serde_json::to_string_pretty(&v["spec"]).ok())
                .map(|s| s.chars().take(4000).collect());
            Ok(RemediationDryRunResult {
                passed: true,
                message: format!(
                    "Server-Side Dry-Run passed for {}/{}/{}",
                    proposal.target_kind, proposal.namespace, proposal.target_name
                ),
                validated_yaml,
            })
        }
        Err(err) => Ok(RemediationDryRunResult {
            passed: false,
            message: err,
            validated_yaml: None,
        }),
    }
}

#[tauri::command]
pub async fn kube_remediation_apply(
    scope: Scope,
    proposal: RemediationProposal,
    profiles: State<'_, aks::Profiles>,
) -> Result<String, String> {
    let scope = scope.bind(&profiles)?;
    let patch_bytes = proposal.patch_json.trim().as_bytes();
    serde_json::from_slice::<Value>(patch_bytes)
        .map_err(|e| format!("补丁 JSON 语法错误：{e}"))?;
    let path = remediation_api_path(
        &proposal.target_kind,
        &proposal.namespace,
        &proposal.target_name,
        false,
    )?;
    let fingerprint = scope.tool_config().await?;
    scope
        .raw_request("patch", &path, 4 * 1024 * 1024, Some(patch_bytes), fingerprint)
        .await?;
    Ok(format!(
        "Applied `{}` to {}/{}/{}",
        proposal.title, proposal.target_kind, proposal.namespace, proposal.target_name
    ))
}
