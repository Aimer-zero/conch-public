//! Multi-cluster Kubernetes global anomaly scanner (`conch_kube_cluster_triage`).
//! Concurrently inspects authorized K8s clusters for NotReady/pressured nodes,
//! CrashLoopBackOff / OOMKilled / ImagePullBackOff / Pending / high-restart pods,
//! recent Warning events, and unbound PVCs — surfacing explicit RBAC/connectivity gaps.

use super::{
    auth::{CallerAuthContext, DeniedTarget},
    runner::OpsRuntime,
};
use crate::{mcp, redact::redact_sensitive};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::time::Instant;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KubeNodeAnomaly {
    pub name: String,
    pub status: String,
    pub conditions: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KubePodAnomaly {
    pub namespace: String,
    pub name: String,
    pub phase: String,
    pub reason: String,
    pub restarts: i64,
    pub ready: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub resource_signals: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_log_tail: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KubeWarningEvent {
    pub namespace: String,
    pub object: String,
    pub reason: String,
    pub count: i64,
    pub message: String,
    pub last_timestamp: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KubeClusterTriageItem {
    pub context: String,
    pub env: String,
    /// `"healthy" | "warning" | "critical" | "unreachable"`
    pub status: String,
    pub elapsed_ms: u64,
    pub total_nodes: usize,
    pub total_pods: usize,
    pub not_ready_nodes: Vec<KubeNodeAnomaly>,
    pub unhealthy_pods: Vec<KubePodAnomaly>,
    pub warning_events: Vec<KubeWarningEvent>,
    pub pending_pvcs: Vec<String>,
    pub gaps: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KubeClusterTriageReport {
    pub elapsed_ms: u64,
    pub total_clusters: usize,
    pub healthy: usize,
    pub warning: usize,
    pub critical: usize,
    pub unreachable: usize,
    pub clusters: Vec<KubeClusterTriageItem>,
    pub denied: Vec<DeniedTarget>,
    pub gaps: Vec<String>,
}

async fn run_kubectl_json(
    context: &str,
    kubeconfig: Option<&std::path::Path>,
    args: &[&str],
    timeout_secs: u64,
) -> Result<Value, String> {
    let mut argv: Vec<String> = vec!["kubectl".into(), "--context".into(), context.into()];
    argv.extend(args.iter().map(|s| (*s).to_string()));
    argv.extend(["-o".into(), "json".into()]);
    let (raw, code) = mcp::tools::run_local_argv(
        &argv,
        timeout_secs,
        kubeconfig.map(std::path::Path::as_os_str),
    )
    .await?;
    if code.unwrap_or(1) != 0 {
        return Err(redact_sensitive(raw.trim()));
    }
    serde_json::from_str::<Value>(&raw)
        .map_err(|e| format!("kubectl JSON 解析失败: {e}"))
}

pub(crate) fn parse_nodes_json(val: &Value) -> (usize, Vec<KubeNodeAnomaly>) {
    let items = val
        .get("items")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let mut anomalies = Vec::new();
    for item in items {
        let name = item
            .pointer("/metadata/name")
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_string();
        let conds = item
            .pointer("/status/conditions")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let mut ready = false;
        let mut bad_conds = Vec::new();
        for c in conds {
            let ty = c.get("type").and_then(Value::as_str).unwrap_or("");
            let st = c.get("status").and_then(Value::as_str).unwrap_or("");
            if ty == "Ready" {
                ready = st == "True";
                if !ready {
                    bad_conds.push(format!("Ready={st}"));
                }
            } else if matches!(ty, "MemoryPressure" | "DiskPressure" | "PIDPressure" | "NetworkUnavailable")
                && st == "True"
            {
                bad_conds.push(format!("{ty}=True"));
            }
        }
        if !ready || !bad_conds.is_empty() {
            anomalies.push(KubeNodeAnomaly {
                name,
                status: if ready { "Pressured".into() } else { "NotReady".into() },
                conditions: bad_conds,
            });
        }
    }
    (items.len(), anomalies)
}

pub(crate) fn parse_pods_json(val: &Value) -> (usize, Vec<KubePodAnomaly>) {
    let items = val
        .get("items")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let mut anomalies = Vec::new();
    for item in items {
        let ns = item
            .pointer("/metadata/namespace")
            .and_then(Value::as_str)
            .unwrap_or("default")
            .to_string();
        let name = item
            .pointer("/metadata/name")
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_string();
        let phase = item
            .pointer("/status/phase")
            .and_then(Value::as_str)
            .unwrap_or("Unknown")
            .to_string();
        if phase == "Succeeded" {
            continue;
        }
        let cstatuses = item
            .pointer("/status/containerStatuses")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let mut total_c = 0usize;
        let mut ready_c = 0usize;
        let mut restarts = 0i64;
        let mut reason = String::new();
        let mut resource_signals: Vec<String> = Vec::new();
        for cs in cstatuses {
            total_c += 1;
            if cs.get("ready").and_then(Value::as_bool).unwrap_or(false) {
                ready_c += 1;
            }
            restarts += cs.get("restartCount").and_then(Value::as_i64).unwrap_or(0);
            if let Some(wr) = cs.pointer("/state/waiting/reason").and_then(Value::as_str) {
                reason = wr.to_string();
            } else if let Some(tr) = cs.pointer("/lastState/terminated/reason").and_then(Value::as_str) {
                if reason.is_empty() && (tr == "OOMKilled" || tr == "Error") {
                    reason = tr.to_string();
                }
            }
            let exit_code = cs
                .pointer("/lastState/terminated/exitCode")
                .or_else(|| cs.pointer("/state/terminated/exitCode"))
                .and_then(Value::as_i64);
            let term_reason = cs
                .pointer("/lastState/terminated/reason")
                .or_else(|| cs.pointer("/state/terminated/reason"))
                .and_then(Value::as_str)
                .unwrap_or("");
            if term_reason == "OOMKilled" || exit_code == Some(137) {
                let cname = cs.get("name").and_then(Value::as_str).unwrap_or("container");
                resource_signals.push(format!("{cname}: OOMKilled (exitCode=137)"));
            }
        }
        // Check Pod scheduling/resource shortage conditions (e.g. Insufficient cpu / memory)
        if let Some(conds) = item.pointer("/status/conditions").and_then(Value::as_array) {
            for c in conds {
                if c.get("type").and_then(Value::as_str) == Some("PodScheduled")
                    && c.get("status").and_then(Value::as_str) == Some("False")
                {
                    if let Some(msg) = c.get("message").and_then(Value::as_str) {
                        if !msg.trim().is_empty() {
                            resource_signals.push(format!(
                                "Unschedulable: {}",
                                msg.trim().chars().take(120).collect::<String>()
                            ));
                        }
                    }
                }
            }
        }
        // Check missing CPU/memory limits on unhealthy pods (common cause of CPU throttling / OOM eviction)
        if let Some(spec_cs) = item.pointer("/spec/containers").and_then(Value::as_array) {
            for sc in spec_cs {
                let cname = sc.get("name").and_then(Value::as_str).unwrap_or("container");
                let has_cpu_limit = sc.pointer("/resources/limits/cpu").is_some();
                let has_mem_limit = sc.pointer("/resources/limits/memory").is_some();
                if !has_mem_limit {
                    resource_signals.push(format!("{cname}: 未配置 memory limit"));
                } else if has_cpu_limit {
                    if let Some(cpu_lim) = sc.pointer("/resources/limits/cpu").and_then(Value::as_str) {
                        if cpu_lim.ends_with('m')
                            && cpu_lim.trim_end_matches('m').parse::<u64>().unwrap_or(1000) <= 200
                        {
                            resource_signals.push(format!(
                                "{cname}: CPU limit 偏小 ({cpu_lim})，高并发下易触发 CFS 限流"
                            ));
                        }
                    }
                }
            }
        }
        let is_bad = phase != "Running"
            || (total_c > 0 && ready_c < total_c)
            || restarts >= 5
            || !reason.is_empty();
        if is_bad {
            anomalies.push(KubePodAnomaly {
                namespace: ns,
                name,
                phase: phase.clone(),
                reason: if reason.is_empty() { phase } else { reason },
                restarts,
                ready: format!("{ready_c}/{total_c}"),
                resource_signals,
                previous_log_tail: None,
            });
        }
    }
    anomalies.sort_by(|a, b| b.restarts.cmp(&a.restarts).then_with(|| a.name.cmp(&b.name)));
    anomalies.truncate(30);
    (items.len(), anomalies)
}

pub(crate) fn parse_events_json(val: &Value) -> Vec<KubeWarningEvent> {
    let items = val
        .get("items")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let mut events: Vec<KubeWarningEvent> = items
        .iter()
        .map(|ev| {
            let ns = ev
                .pointer("/metadata/namespace")
                .and_then(Value::as_str)
                .unwrap_or("default")
                .to_string();
            let kind = ev
                .pointer("/involvedObject/kind")
                .and_then(Value::as_str)
                .unwrap_or("");
            let obj_name = ev
                .pointer("/involvedObject/name")
                .and_then(Value::as_str)
                .unwrap_or("");
            let object = if kind.is_empty() {
                obj_name.to_string()
            } else {
                format!("{kind}/{obj_name}")
            };
            let reason = ev
                .get("reason")
                .and_then(Value::as_str)
                .unwrap_or("Warning")
                .to_string();
            let count = ev.get("count").and_then(Value::as_i64).unwrap_or(1);
            let message = redact_sensitive(
                ev.get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim(),
            );
            let last_ts = ev
                .get("lastTimestamp")
                .or_else(|| ev.get("eventTime"))
                .or_else(|| ev.pointer("/metadata/creationTimestamp"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            KubeWarningEvent {
                namespace: ns,
                object,
                reason,
                count,
                message: message.chars().take(240).collect(),
                last_timestamp: last_ts,
            }
        })
        .collect();
    events.sort_by(|a, b| {
        b.last_timestamp
            .cmp(&a.last_timestamp)
            .then_with(|| b.count.cmp(&a.count))
    });
    events.truncate(15);
    events
}

pub async fn run_kube_cluster_triage<R: OpsRuntime>(
    runtime: &R,
    auth: &CallerAuthContext,
    requested_contexts: &[String],
    env_filter: Option<&str>,
    namespace: Option<&str>,
    timeout_secs: u64,
) -> Result<KubeClusterTriageReport, String> {
    let started = Instant::now();
    let all_contexts = runtime.list_kube_contexts().await;
    let env_q = env_filter
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(CallerAuthContext::normalize_env);

    let mut targets = Vec::new();
    let mut denied = Vec::new();
    let mut gaps = Vec::new();

    if requested_contexts.is_empty() {
        for c in &all_contexts {
            let norm = CallerAuthContext::normalize_env(&c.env);
            if let Some(eq) = env_q {
                if norm != eq {
                    continue;
                }
            }
            if auth.is_kube_allowed(norm) {
                targets.push((c.name.clone(), norm.to_string()));
            } else {
                denied.push(DeniedTarget {
                    asset_type: "kube_cluster".into(),
                    id: c.name.clone(),
                    label: c.name.clone(),
                    env: norm.into(),
                    reason: auth.denial_reason_for_env(&c.name, norm),
                });
            }
        }
    } else {
        for req in requested_contexts {
            let key = req.trim();
            if key.is_empty() {
                continue;
            }
            if let Some(found) = all_contexts.iter().find(|c| c.name == key) {
                let norm = CallerAuthContext::normalize_env(&found.env);
                if auth.is_kube_allowed(norm) {
                    targets.push((found.name.clone(), norm.to_string()));
                } else {
                    denied.push(DeniedTarget {
                        asset_type: "kube_cluster".into(),
                        id: found.name.clone(),
                        label: found.name.clone(),
                        env: norm.into(),
                        reason: auth.denial_reason_for_env(&found.name, norm),
                    });
                }
            } else {
                gaps.push(format!("未在已发现的 kubeconfig 中找到集群上下文：{key}"));
            }
        }
    }

    if targets.len() > 5 {
        gaps.push(format!(
            "本次 K8s 巡检达到单次上限（5 个集群），另有 {} 个集群未扫描。",
            targets.len() - 5
        ));
        targets.truncate(5);
    }

    let ns_clean = namespace.map(str::trim).filter(|s| !s.is_empty());
    let per_cmd_timeout = timeout_secs.clamp(6, 30);

    let mut futs = Vec::with_capacity(targets.len());
    for (ctx_name, env) in targets {
        futs.push(async move {
            let t0 = Instant::now();
            let kc = runtime.resolve_kubeconfig(&ctx_name).await;
            let kc_ref = kc.as_deref();
            let pod_args: Vec<&str> = match ns_clean {
                Some(ns) => vec!["get", "pods", "-n", ns],
                None => vec!["get", "pods", "-A"],
            };
            let ev_args: Vec<&str> = match ns_clean {
                Some(ns) => vec!["get", "events", "-n", ns, "--field-selector", "type=Warning"],
                None => vec!["get", "events", "-A", "--field-selector", "type=Warning"],
            };
            let pvc_args: Vec<&str> = match ns_clean {
                Some(ns) => vec!["get", "pvc", "-n", ns],
                None => vec!["get", "pvc", "-A"],
            };

            let (nodes_res, pods_res, events_res, pvc_res) = tokio::join!(
                run_kubectl_json(&ctx_name, kc_ref, &["get", "nodes"], per_cmd_timeout),
                run_kubectl_json(&ctx_name, kc_ref, &pod_args, per_cmd_timeout),
                run_kubectl_json(&ctx_name, kc_ref, &ev_args, per_cmd_timeout),
                run_kubectl_json(&ctx_name, kc_ref, &pvc_args, per_cmd_timeout),
            );

            let mut cgaps = Vec::new();
            let mut any_ok = false;
            let (total_nodes, not_ready_nodes) = match nodes_res {
                Ok(v) => {
                    any_ok = true;
                    parse_nodes_json(&v)
                }
                Err(e) => {
                    cgaps.push(format!("nodes 采集失败（可能缺少权限或集群不可达）：{e}"));
                    (0, vec![])
                }
            };
            let (total_pods, mut unhealthy_pods) = match pods_res {
                Ok(v) => {
                    any_ok = true;
                    parse_pods_json(&v)
                }
                Err(e) => {
                    cgaps.push(format!("pods 采集失败：{e}"));
                    (0, vec![])
                }
            };
            // Automatically fetch `--previous --tail=25` crash logs for up to 3 top restarting /
            // CrashLoopBackOff / OOMKilled pods so AI has pre-crash evidence in one round-trip.
            let prev_targets: Vec<(usize, String, String)> = unhealthy_pods
                .iter()
                .enumerate()
                .filter(|(_, p)| {
                    p.restarts > 0
                        || p.reason == "CrashLoopBackOff"
                        || p.reason == "OOMKilled"
                        || p.reason == "Error"
                })
                .take(3)
                .map(|(idx, p)| (idx, p.namespace.clone(), p.name.clone()))
                .collect();
            if !prev_targets.is_empty() {
                let prev_futs = prev_targets.into_iter().map(|(idx, ns, pod)| {
                    let ctx = ctx_name.clone();
                    async move {
                        let argv = vec![
                            "kubectl".into(),
                            "--context".into(),
                            ctx,
                            "logs".into(),
                            "-n".into(),
                            ns,
                            pod,
                            "--previous".into(),
                            "--tail=25".into(),
                        ];
                        let tail = match mcp::tools::run_local_argv(
                            &argv,
                            6,
                            kc_ref.map(std::path::Path::as_os_str),
                        )
                        .await
                        {
                            Ok((raw, Some(0))) if !raw.trim().is_empty() => {
                                let clean = redact_sensitive(raw.trim());
                                Some(clean.chars().take(1200).collect::<String>())
                            }
                            _ => None,
                        };
                        (idx, tail)
                    }
                });
                for (idx, tail) in futures_util::future::join_all(prev_futs).await {
                    if let Some(t) = tail {
                        if let Some(p) = unhealthy_pods.get_mut(idx) {
                            p.previous_log_tail = Some(t);
                        }
                    }
                }
            }
            let warning_events = match events_res {
                Ok(v) => {
                    any_ok = true;
                    parse_events_json(&v)
                }
                Err(e) => {
                    cgaps.push(format!("events 采集失败：{e}"));
                    vec![]
                }
            };
            let pending_pvcs = match pvc_res {
                Ok(v) => {
                    any_ok = true;
                    v.get("items")
                        .and_then(Value::as_array)
                        .map(|items| {
                            items
                                .iter()
                                .filter(|p| {
                                    p.pointer("/status/phase").and_then(Value::as_str) != Some("Bound")
                                })
                                .map(|p| {
                                    let ns = p
                                        .pointer("/metadata/namespace")
                                        .and_then(Value::as_str)
                                        .unwrap_or("default");
                                    let name = p
                                        .pointer("/metadata/name")
                                        .and_then(Value::as_str)
                                        .unwrap_or("pvc");
                                    let ph = p
                                        .pointer("/status/phase")
                                        .and_then(Value::as_str)
                                        .unwrap_or("Pending");
                                    format!("{ns}/{name} ({ph})")
                                })
                                .take(15)
                                .collect::<Vec<_>>()
                        })
                        .unwrap_or_default()
                }
                Err(e) => {
                    cgaps.push(format!("pvc 采集失败：{e}"));
                    vec![]
                }
            };

            let status = if !any_ok {
                "unreachable"
            } else if !not_ready_nodes.is_empty()
                || unhealthy_pods.iter().any(|p| {
                    matches!(
                        p.reason.as_str(),
                        "CrashLoopBackOff" | "OOMKilled" | "ImagePullBackOff" | "ErrImagePull"
                    )
                })
            {
                "critical"
            } else if !unhealthy_pods.is_empty()
                || !pending_pvcs.is_empty()
                || !warning_events.is_empty()
            {
                "warning"
            } else {
                "healthy"
            };

            KubeClusterTriageItem {
                context: ctx_name,
                env,
                status: status.into(),
                elapsed_ms: t0.elapsed().as_millis() as u64,
                total_nodes,
                total_pods,
                not_ready_nodes,
                unhealthy_pods,
                warning_events,
                pending_pvcs,
                gaps: cgaps,
            }
        });
    }

    let clusters = futures_util::future::join_all(futs).await;
    let healthy = clusters.iter().filter(|c| c.status == "healthy").count();
    let warning = clusters.iter().filter(|c| c.status == "warning").count();
    let critical = clusters.iter().filter(|c| c.status == "critical").count();
    let unreachable = clusters.iter().filter(|c| c.status == "unreachable").count();

    if clusters.is_empty() && denied.is_empty() {
        gaps.push("当前未发现可用的 Kubernetes 集群上下文。".into());
    }

    runtime.record_audit(
        &format!("kube({} clusters)", clusters.len()),
        "ops:kube_cluster_triage",
        &format!("ok={healthy} warn={warning} crit={critical} unreach={unreachable}"),
    );

    Ok(KubeClusterTriageReport {
        elapsed_ms: started.elapsed().as_millis() as u64,
        total_clusters: clusters.len(),
        healthy,
        warning,
        critical,
        unreachable,
        clusters,
        denied,
        gaps,
    })
}
