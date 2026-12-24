//! One-click read-only Kubernetes Pod & Topology Resource root-cause diagnostic aggregator.
//! Concurrently collects status/conditions, Warning events, and container logs, redacts all
//! output through `crate::redact`, and builds a concise bounded Agent prompt (<= 8000 chars).

use super::{aks, dns_fragment, json, label, pod, text, url_encode, PodRef, Scope};
use crate::redact::redact_sensitive;
use serde::Serialize;
use serde_json::Value;

const MAX_EVIDENCE_CHARS: usize = 8000;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PodDiagnoseContext {
    pub pod_name: String,
    pub namespace: String,
    pub status_summary: String,
    pub restarts: u64,
    pub warning_events: usize,
    pub prompt: String,
    pub redacted_evidence: String,
}

fn summarize_events(val: Option<Value>, kind_filter: Option<&str>) -> (usize, String) {
    let Some(v) = val else {
        return (0, "（未读取到事件）".into());
    };
    let mut items = v["items"].as_array().cloned().unwrap_or_default();
    if let Some(kind) = kind_filter {
        items.retain(|ev| text(&ev["involvedObject"]["kind"]).eq_ignore_ascii_case(kind));
    }
    if items.is_empty() {
        return (0, "（暂无近期事件）".into());
    }
    let mut warnings = 0usize;
    let mut lines = Vec::new();
    for ev in items.iter().rev().take(15) {
        let ev_type = text(&ev["type"]);
        if ev_type.eq_ignore_ascii_case("Warning") {
            warnings += 1;
        }
        let reason = text(&ev["reason"]);
        let message = text(&ev["message"]);
        let count = ev["series"]["count"]
            .as_u64()
            .or_else(|| ev["count"].as_u64())
            .unwrap_or(1);
        lines.push(format!("[{ev_type}] {reason} (x{count}): {message}"));
    }
    (warnings, lines.join("\n"))
}

fn tail_chars(s: &str, max_chars: usize) -> String {
    let total = s.chars().count();
    if total <= max_chars {
        return s.to_string();
    }
    s.chars().skip(total - max_chars).collect()
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        return s.to_string();
    }
    let keep = max_chars.saturating_sub(18);
    let mut out: String = s.chars().take(keep).collect();
    out.push_str("\n…（已按 8000 字符上限截断）");
    out
}

fn summarize_container_group(
    statuses: Option<&Vec<Value>>,
    prefix: &str,
    total_restarts: &mut u64,
    first_problem: &mut Option<String>,
    out: &mut Vec<String>,
) {
    let Some(list) = statuses else { return };
    for cs in list {
        let cname = text(&cs["name"]);
        let ready = cs["ready"].as_bool().unwrap_or(false);
        let restarts = cs["restartCount"].as_u64().unwrap_or(0);
        *total_restarts += restarts;
        let image = text(&cs["image"]);
        let waiting_reason = text(&cs["state"]["waiting"]["reason"]);
        let waiting_msg = text(&cs["state"]["waiting"]["message"]);
        let term_reason = text(&cs["state"]["terminated"]["reason"]);
        let term_exit = cs["state"]["terminated"]["exitCode"].as_i64();
        let last_reason = text(&cs["lastState"]["terminated"]["reason"]);
        let last_exit = cs["lastState"]["terminated"]["exitCode"].as_i64();

        let failed_term = term_exit.is_some_and(|c| c != 0);
        if (!ready || restarts > 0 || !waiting_reason.is_empty() || failed_term)
            && first_problem.is_none()
        {
            *first_problem = Some(cname.to_string());
        }

        let mut detail = format!("- {prefix}{cname} (ready={ready}, restarts={restarts}, image={image})");
        if !waiting_reason.is_empty() {
            detail.push_str(&format!(" waiting={waiting_reason}({waiting_msg})"));
        }
        if !term_reason.is_empty() {
            detail.push_str(&format!(
                " terminated={term_reason}(exit={})",
                term_exit.unwrap_or(-1)
            ));
        }
        if !last_reason.is_empty() {
            detail.push_str(&format!(
                " lastTerminated={last_reason}(exit={})",
                last_exit.unwrap_or(-1)
            ));
        }
        out.push(detail);
    }
}

fn summarize_pod_json(raw: &Value) -> (String, u64, Option<String>, Option<(String, String)>) {
    let phase = text(&raw["status"]["phase"]);
    let node = text(&raw["spec"]["nodeName"]);
    let qos = text(&raw["status"]["qosClass"]);
    let mut total_restarts = 0u64;
    let mut first_problem_container: Option<String> = None;
    let mut container_lines = Vec::new();

    summarize_container_group(
        raw["status"]["initContainerStatuses"].as_array(),
        "[init] ",
        &mut total_restarts,
        &mut first_problem_container,
        &mut container_lines,
    );
    summarize_container_group(
        raw["status"]["containerStatuses"].as_array(),
        "",
        &mut total_restarts,
        &mut first_problem_container,
        &mut container_lines,
    );

    let owner = raw["metadata"]["ownerReferences"]
        .as_array()
        .and_then(|arr| arr.iter().find(|o| o["controller"] == true))
        .map(|o| (text(&o["kind"]).to_string(), text(&o["name"]).to_string()));

    let mut cond_lines = Vec::new();
    if let Some(conds) = raw["status"]["conditions"].as_array() {
        for c in conds {
            if c["status"] != "True" {
                cond_lines.push(format!(
                    "Condition {}={} ({}): {}",
                    text(&c["type"]),
                    text(&c["status"]),
                    text(&c["reason"]),
                    text(&c["message"])
                ));
            }
        }
    }

    let pvc_names: Vec<&str> = raw["spec"]["volumes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| {
            let name = text(&v["persistentVolumeClaim"]["claimName"]);
            (!name.is_empty()).then_some(name)
        })
        .collect();

    let mut summary = format!("Phase={phase}, Node={node}, QoS={qos}, Restarts={total_restarts}");
    if !pvc_names.is_empty() {
        summary.push_str(&format!("\n挂载 PVC: {}", pvc_names.join(", ")));
    }
    if !cond_lines.is_empty() {
        summary.push_str(&format!("\n异常条件:\n{}", cond_lines.join("\n")));
    }
    if !container_lines.is_empty() {
        summary.push_str(&format!("\n容器状态:\n{}", container_lines.join("\n")));
    }

    (summary, total_restarts, first_problem_container, owner)
}

pub(super) async fn diagnose_pod(
    scope: Scope,
    target: PodRef,
    container: Option<String>,
    chain_summary: Option<String>,
) -> Result<PodDiagnoseContext, String> {
    target.validate()?;
    let ns = scope.namespace.clone();
    if ns.is_empty() {
        return Err("诊断 Pod 必须指定命名空间。".into());
    }

    let pod_path = scope.path(&format!("pods/{}", target.name))?;
    let ev_path = scope.path(&format!(
        "events?fieldSelector=involvedObject.uid%3D{}",
        url_encode(&target.uid)
    ))?;

    let (pod_bytes, ev_bytes) = tokio::join!(
        scope.get_api(&pod_path, 2 * 1024 * 1024),
        scope.get_api(&ev_path, 2 * 1024 * 1024),
    );
    let pod_raw = json(&pod_bytes?)?;
    if text(&pod_raw["metadata"]["uid"]) != target.uid {
        return Err("目标 Pod 已被重建或替换，请刷新列表后重新诊断。".into());
    }
    let parsed_pod = pod(&pod_raw)?;
    let ev_val = ev_bytes.ok().and_then(|b| json(&b).ok());

    let (pod_summary, restarts, problem_container, owner) = summarize_pod_json(&pod_raw);
    let (warning_events, events_text) = summarize_events(ev_val, None);

    let chosen_container = container
        .filter(|s| !s.trim().is_empty())
        .or(problem_container)
        .or_else(|| parsed_pod.containers.first().map(|c| c.name.clone()));

    let (prev_logs, cur_logs) = if let Some(ref cname) = chosen_container {
        let cur_path = scope.path(&format!(
            "pods/{}/log?container={}&tailLines=80&timestamps=true",
            target.name,
            url_encode(cname)
        ))?;
        let prev_path = scope.path(&format!(
            "pods/{}/log?container={}&previous=true&tailLines=80&timestamps=true",
            target.name,
            url_encode(cname)
        ))?;
        let has_restarts = parsed_pod
            .containers
            .iter()
            .any(|c| c.name == *cname && c.restarts.unwrap_or(0) > 0);
        let cur_fut = scope.get_api(&cur_path, 128 * 1024);
        let prev_fut = async {
            if has_restarts {
                scope.get_api(&prev_path, 128 * 1024).await.ok()
            } else {
                None
            }
        };
        let (c_res, p_res) = tokio::join!(cur_fut, prev_fut);
        let cur_txt = c_res
            .ok()
            .map(|b| String::from_utf8_lossy(&b).into_owned())
            .unwrap_or_default();
        let prev_txt = p_res
            .map(|b| String::from_utf8_lossy(&b).into_owned())
            .unwrap_or_default();
        (prev_txt, cur_txt)
    } else {
        (String::new(), String::new())
    };

    let owner_line = owner
        .map(|(k, n)| format!("{k}/{n}"))
        .unwrap_or_else(|| "无控制器".into());

    let mut evidence = format!(
        "=== Pod 基本与容器状态 ===\nCluster: {} | Namespace: {} | Pod: {} | Owner: {}\n{}\n\n=== 近期事件 (Warning: {}) ===\n{}",
        scope.context, ns, target.name, owner_line, pod_summary, warning_events, events_text
    );
    if let Some(chain) = chain_summary.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        evidence.push_str(&format!("\n\n=== 拓扑关联链路 ===\n{}", tail_chars(chain, 800)));
    }
    if !prev_logs.trim().is_empty() {
        evidence.push_str(&format!(
            "\n\n=== 上一次崩溃容器日志尾部 ({}) ===\n{}",
            chosen_container.as_deref().unwrap_or(""),
            tail_chars(&prev_logs, 2200)
        ));
    }
    if !cur_logs.trim().is_empty() {
        evidence.push_str(&format!(
            "\n\n=== 当前容器日志尾部 ({}) ===\n{}",
            chosen_container.as_deref().unwrap_or(""),
            tail_chars(&cur_logs, 2200)
        ));
    }

    let safe_evidence = truncate_chars(&redact_sensitive(&evidence), MAX_EVIDENCE_CHARS);
    let status_summary = format!(
        "{} · 重启 {} 次 · Warning 事件 {} 条",
        parsed_pod.reason.if_empty_or(&parsed_pod.phase),
        restarts,
        warning_events
    );
    let chain_hint = if chain_summary.as_deref().is_some_and(|s| !s.trim().is_empty()) {
        "\n请结合拓扑上下游关联链路一并定位故障传播路径。"
    } else {
        ""
    };
    let prompt = format!(
        "请对异常 Pod `{ns}/{}`（集群 `{}`）进行根因诊断。{chain_hint}\n以下是 Conch 已自动并发采集并脱敏的 Pod 状态、事件与容器日志证据。请直接给出：\n1. 最可能的根本原因（附对应证据行）\n2. 建议的只读进一步核查项（如需要）\n3. 推荐的修复方案与具体命令（仅提供建议，待我确认后执行）",
        target.name, scope.context
    );

    Ok(PodDiagnoseContext {
        pod_name: target.name,
        namespace: ns,
        status_summary,
        restarts,
        warning_events,
        prompt,
        redacted_evidence: safe_evidence,
    })
}

#[tauri::command]
pub async fn kube_pod_diagnose_context(
    scope: Scope,
    target: PodRef,
    container: Option<String>,
    profiles: tauri::State<'_, aks::Profiles>,
) -> Result<PodDiagnoseContext, String> {
    diagnose_pod(scope.bind(&profiles)?, target, container, None).await
}

fn resource_api_path(kind: &str, namespace: &str, name: &str) -> Option<String> {
    let lower = kind.trim().to_ascii_lowercase();
    if lower == "node" || lower == "nodes" {
        return Some(format!("/api/v1/nodes/{name}"));
    }
    if namespace.is_empty() {
        return None;
    }
    let (prefix, plural) = match lower.as_str() {
        "deployment" | "deployments" => ("/apis/apps/v1", "deployments"),
        "statefulset" | "statefulsets" => ("/apis/apps/v1", "statefulsets"),
        "daemonset" | "daemonsets" => ("/apis/apps/v1", "daemonsets"),
        "replicaset" | "replicasets" => ("/apis/apps/v1", "replicasets"),
        "job" | "jobs" => ("/apis/batch/v1", "jobs"),
        "cronjob" | "cronjobs" => ("/apis/batch/v1", "cronjobs"),
        "service" | "services" => ("/api/v1", "services"),
        "ingress" | "ingresses" => ("/apis/networking.k8s.io/v1", "ingresses"),
        "persistentvolumeclaim" | "persistentvolumeclaims" | "pvc" => {
            ("/api/v1", "persistentvolumeclaims")
        }
        "configmap" | "configmaps" => ("/api/v1", "configmaps"),
        "secret" | "secrets" => ("/api/v1", "secrets"),
        "horizontalpodautoscaler" | "horizontalpodautoscalers" | "hpa" => {
            ("/apis/autoscaling/v2", "horizontalpodautoscalers")
        }
        "poddisruptionbudget" | "poddisruptionbudgets" | "pdb" => {
            ("/apis/policy/v1", "poddisruptionbudgets")
        }
        "networkpolicy" | "networkpolicies" => ("/apis/networking.k8s.io/v1", "networkpolicies"),
        _ => return None,
    };
    Some(format!("{prefix}/namespaces/{namespace}/{plural}/{name}"))
}

fn is_pod_unhealthy(pod_val: &Value) -> bool {
    let phase = text(&pod_val["status"]["phase"]);
    if matches!(phase, "Failed" | "Pending" | "Unknown") {
        return true;
    }
    for key in ["initContainerStatuses", "containerStatuses"] {
        if let Some(arr) = pod_val["status"][key].as_array() {
            for cs in arr {
                let ready = cs["ready"].as_bool().unwrap_or(false);
                let restarts = cs["restartCount"].as_u64().unwrap_or(0);
                let waiting = !text(&cs["state"]["waiting"]["reason"]).is_empty();
                let non_zero_exit = cs["state"]["terminated"]["exitCode"]
                    .as_i64()
                    .is_some_and(|c| c != 0);
                if (!ready && phase != "Succeeded") || restarts > 0 || waiting || non_zero_exit {
                    return true;
                }
            }
        }
    }
    false
}

fn label_selector_query(map: Option<&serde_json::Map<String, Value>>) -> Option<String> {
    let map = map.filter(|m| !m.is_empty())?;
    let pairs: Vec<String> = map
        .iter()
        .filter_map(|(k, v)| v.as_str().map(|val| format!("{k}={val}")))
        .collect();
    if pairs.is_empty() {
        None
    } else {
        Some(url_encode(&pairs.join(",")))
    }
}

fn summarize_conditions(raw: &Value) -> Vec<String> {
    raw["status"]["conditions"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|c| {
            format!(
                "- {}={} ({}): {}",
                text(&c["type"]),
                text(&c["status"]),
                text(&c["reason"]),
                text(&c["message"])
            )
        })
        .collect()
}

fn summarize_resource_json(kind: &str, raw: &Value) -> (String, String) {
    let lower = kind.trim().to_ascii_lowercase();
    let mut lines = Vec::new();
    let badge = match lower.as_str() {
        "deployment" | "statefulset" | "replicaset" => {
            let desired = raw["spec"]["replicas"].as_i64().unwrap_or(1);
            let ready = raw["status"]["readyReplicas"].as_i64().unwrap_or(0);
            let updated = raw["status"]["updatedReplicas"].as_i64().unwrap_or(0);
            let available = raw["status"]["availableReplicas"].as_i64().unwrap_or(0);
            let paused = raw["spec"]["paused"].as_bool().unwrap_or(false);
            lines.push(format!(
                "Replicas: desired={desired}, ready={ready}, updated={updated}, available={available}, paused={paused}"
            ));
            format!("{ready}/{desired} 就绪")
        }
        "daemonset" => {
            let desired = raw["status"]["desiredNumberScheduled"].as_i64().unwrap_or(0);
            let ready = raw["status"]["numberReady"].as_i64().unwrap_or(0);
            let mis = raw["status"]["numberMisscheduled"].as_i64().unwrap_or(0);
            lines.push(format!(
                "DaemonSet: desired={desired}, ready={ready}, misscheduled={mis}"
            ));
            format!("{ready}/{desired} 就绪")
        }
        "service" => {
            let svc_type = text(&raw["spec"]["type"]);
            let cluster_ip = text(&raw["spec"]["clusterIP"]);
            let ports: Vec<String> = raw["spec"]["ports"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|p| {
                    format!(
                        "{}->{}",
                        p["port"].as_i64().unwrap_or(0),
                        p["targetPort"]
                    )
                })
                .collect();
            lines.push(format!(
                "Service: type={svc_type}, clusterIP={cluster_ip}, ports=[{}]",
                ports.join(", ")
            ));
            if let Some(sel) = raw["spec"]["selector"].as_object() {
                let s: Vec<String> = sel
                    .iter()
                    .map(|(k, v)| format!("{k}={}", text(v)))
                    .collect();
                lines.push(format!("Selector: {}", s.join(", ")));
            }
            svc_type.if_empty_or("Service").to_owned()
        }
        "ingress" => {
            let class = text(&raw["spec"]["ingressClassName"]);
            let hosts: Vec<String> = raw["spec"]["rules"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|r| r["host"].as_str().map(String::from))
                .collect();
            lines.push(format!(
                "Ingress: class={class}, hosts=[{}]",
                hosts.join(", ")
            ));
            format!("{} 条规则", hosts.len())
        }
        "persistentvolumeclaim" | "pvc" => {
            let phase = text(&raw["status"]["phase"]);
            let sc = text(&raw["spec"]["storageClassName"]);
            let vol = text(&raw["spec"]["volumeName"]);
            let req = text(&raw["spec"]["resources"]["requests"]["storage"]);
            lines.push(format!(
                "PVC: phase={phase}, storageClass={sc}, volume={vol}, requested={req}"
            ));
            phase.if_empty_or("PVC").to_owned()
        }
        "node" => {
            let unsched = raw["spec"]["unschedulable"].as_bool().unwrap_or(false);
            let taints = raw["spec"]["taints"]
                .as_array()
                .map(|a| a.len())
                .unwrap_or(0);
            lines.push(format!("Node: unschedulable={unsched}, taints={taints}"));
            if unsched {
                "禁止调度".to_owned()
            } else {
                "Node".to_owned()
            }
        }
        "secret" => {
            // Never inspect or include Secret values — only type and key names.
            let stype = text(&raw["type"]);
            let keys: Vec<&str> = raw["data"]
                .as_object()
                .into_iter()
                .flatten()
                .map(|(k, _)| k.as_str())
                .collect();
            lines.push(format!(
                "Secret: type={stype}, keys={} [{}]（已跳过敏感键值内容）",
                keys.len(),
                keys.join(", ")
            ));
            stype.if_empty_or("Secret").to_owned()
        }
        _ => {
            let phase = text(&raw["status"]["phase"]);
            if !phase.is_empty() {
                lines.push(format!("{kind}: phase={phase}"));
                phase.to_owned()
            } else {
                kind.to_owned()
            }
        }
    };

    let conds = summarize_conditions(raw);
    if !conds.is_empty() {
        lines.push(format!("状态条件:\n{}", conds.join("\n")));
    }
    (badge, lines.join("\n"))
}

#[tauri::command]
pub async fn kube_resource_diagnose_context(
    scope: Scope,
    kind: String,
    name: String,
    uid: String,
    namespace: String,
    chain_summary: Option<String>,
    profiles: tauri::State<'_, aks::Profiles>,
) -> Result<PodDiagnoseContext, String> {
    let kind = kind.trim().to_owned();
    let name = name.trim().to_owned();
    let uid = uid.trim().to_owned();
    if kind.is_empty() || name.is_empty() || name.len() > 253 || !name.split('.').all(dns_fragment) {
        return Err("诊断目标资源标识无效。".into());
    }
    let mut scope = scope.bind(&profiles)?;
    let ns = if !namespace.trim().is_empty() {
        namespace.trim().to_owned()
    } else {
        scope.namespace.clone()
    };
    if !ns.is_empty() && !label(&ns) {
        return Err("诊断目标命名空间无效。".into());
    }
    scope.namespace = ns.clone();

    if kind.eq_ignore_ascii_case("Pod") {
        let resolved_uid = if !uid.is_empty() {
            uid
        } else {
            let path = scope.path(&format!("pods/{name}"))?;
            let raw = json(&scope.get_api(&path, 2 * 1024 * 1024).await?)?;
            text(&raw["metadata"]["uid"]).to_owned()
        };
        return diagnose_pod(scope, PodRef { name, uid: resolved_uid }, None, chain_summary).await;
    }

    let obj_path = resource_api_path(&kind, &ns, &name);
    let uid_valid = !uid.is_empty()
        && uid.len() <= 128
        && uid.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
    let ev_path = if uid_valid {
        if ns.is_empty() {
            format!("/api/v1/events?fieldSelector=involvedObject.uid%3D{}&limit=100", url_encode(&uid))
        } else {
            format!("/api/v1/namespaces/{ns}/events?fieldSelector=involvedObject.uid%3D{}&limit=100", url_encode(&uid))
        }
    } else if ns.is_empty() {
        format!("/api/v1/events?fieldSelector=involvedObject.name%3D{}&limit=100", url_encode(&name))
    } else {
        format!("/api/v1/namespaces/{ns}/events?fieldSelector=involvedObject.name%3D{}&limit=100", url_encode(&name))
    };

    let obj_fut = async {
        match obj_path.as_deref() {
            Some(p) => scope.get_api(p, 2 * 1024 * 1024).await.ok().and_then(|b| json(&b).ok()),
            None => None,
        }
    };
    let ev_fut = async {
        scope.get_api(&ev_path, 2 * 1024 * 1024).await.ok().and_then(|b| json(&b).ok())
    };
    let (obj_val, ev_val) = tokio::join!(obj_fut, ev_fut);

    let (badge, resource_summary) = obj_val
        .as_ref()
        .map(|raw| summarize_resource_json(&kind, raw))
        .unwrap_or_else(|| (kind.clone(), "（未能读取对象详情，以下仅包含事件与拓扑上下文）".into()));
    let (mut warning_events, events_text) = summarize_events(ev_val, (!uid_valid).then_some(kind.as_str()));

    // For workloads, services, and nodes, gather up to 2 related unhealthy Pods' events and tail logs.
    let lower_kind = kind.to_ascii_lowercase();
    let related_pods_path = match lower_kind.as_str() {
        "deployment" | "statefulset" | "daemonset" | "replicaset" | "job" => obj_val
            .as_ref()
            .and_then(|raw| label_selector_query(raw["spec"]["selector"]["matchLabels"].as_object()))
            .filter(|_| !ns.is_empty())
            .map(|sel| format!("/api/v1/namespaces/{ns}/pods?labelSelector={sel}&limit=50")),
        "service" => obj_val
            .as_ref()
            .and_then(|raw| label_selector_query(raw["spec"]["selector"].as_object()))
            .filter(|_| !ns.is_empty())
            .map(|sel| format!("/api/v1/namespaces/{ns}/pods?labelSelector={sel}&limit=50")),
        "node" => Some(format!(
            "/api/v1/pods?fieldSelector=spec.nodeName%3D{}&limit=50",
            url_encode(&name)
        )),
        _ => None,
    };

    let mut restarts = 0u64;
    let mut related_section = String::new();
    if let Some(pods_path) = related_pods_path {
        if let Ok(bytes) = scope.get_api(&pods_path, 4 * 1024 * 1024).await {
            if let Ok(pods_val) = json(&bytes) {
                let all_pods = pods_val["items"].as_array().cloned().unwrap_or_default();
                let unhealthy: Vec<Value> = all_pods
                    .iter()
                    .filter(|p| is_pod_unhealthy(p))
                    .take(2)
                    .cloned()
                    .collect();
                if !unhealthy.is_empty() {
                    let sampled = futures_util::future::join_all(unhealthy.into_iter().map(|p| {
                        let scope_ref = &scope;
                        async move {
                            let pname = text(&p["metadata"]["name"]).to_owned();
                            let pns = text(&p["metadata"]["namespace"]).to_owned();
                            let puid = text(&p["metadata"]["uid"]).to_owned();
                            let (psummary, prestarts, problem_c, _) = summarize_pod_json(&p);
                            let cname = problem_c.or_else(|| {
                                p["spec"]["containers"]
                                    .as_array()
                                    .and_then(|arr| arr.first())
                                    .and_then(|c| c["name"].as_str())
                                    .map(str::to_owned)
                            });
                            let pev_path = format!(
                                "/api/v1/namespaces/{pns}/events?fieldSelector=involvedObject.uid%3D{}&limit=40",
                                url_encode(&puid)
                            );
                            let plog_path = cname.as_ref().map(|c| {
                                format!(
                                    "/api/v1/namespaces/{pns}/pods/{pname}/log?container={}&tailLines=40&timestamps=true",
                                    url_encode(c)
                                )
                            });
                            let pev_fut = async {
                                scope_ref.get_api(&pev_path, 512 * 1024).await.ok().and_then(|b| json(&b).ok())
                            };
                            let plog_fut = async {
                                match plog_path.as_deref() {
                                    Some(lp) => scope_ref
                                        .get_api(lp, 64 * 1024)
                                        .await
                                        .ok()
                                        .map(|b| String::from_utf8_lossy(&b).into_owned())
                                        .unwrap_or_default(),
                                    None => String::new(),
                                }
                            };
                            let (pev_val, plog_txt) = tokio::join!(pev_fut, plog_fut);
                            let (pwarn, pev_txt) = summarize_events(pev_val, None);
                            let mut block = format!("--- 关联异常 Pod: {pns}/{pname} ---\n{psummary}\n事件 (Warning: {pwarn}):\n{pev_txt}");
                            if !plog_txt.trim().is_empty() {
                                block.push_str(&format!(
                                    "\n日志尾部 ({}):\n{}",
                                    cname.as_deref().unwrap_or(""),
                                    tail_chars(&plog_txt, 1100)
                                ));
                            }
                            (prestarts, pwarn, block)
                        }
                    }))
                    .await;
                    let mut blocks = Vec::new();
                    for (pr, pw, block) in sampled {
                        restarts += pr;
                        warning_events += pw;
                        blocks.push(block);
                    }
                    related_section = format!(
                        "\n\n=== 关联异常 Pod 证据（共匹配 {} 个 Pod，抽样异常 {} 个） ===\n{}",
                        all_pods.len(),
                        blocks.len(),
                        blocks.join("\n\n")
                    );
                } else {
                    related_section = format!(
                        "\n\n=== 关联 Pod 概览 ===\n共匹配 {} 个 Pod，当前未发现明显异常容器。",
                        all_pods.len()
                    );
                }
            }
        }
    }

    let target_display = if ns.is_empty() {
        format!("{kind}/{name}")
    } else {
        format!("{kind} {ns}/{name}")
    };
    let mut evidence = format!(
        "=== {kind} 状态与配置摘要 ===\nCluster: {} | Target: {target_display}\n{resource_summary}\n\n=== 近期事件 (Warning: {warning_events}) ===\n{events_text}{related_section}",
        scope.context
    );
    if let Some(chain) = chain_summary.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        evidence.push_str(&format!("\n\n=== 拓扑关联链路 ===\n{}", tail_chars(chain, 900)));
    }

    let safe_evidence = truncate_chars(&redact_sensitive(&evidence), MAX_EVIDENCE_CHARS);
    let status_summary = format!("{badge} · Warning 事件 {warning_events} 条");
    let chain_hint = if chain_summary.as_deref().is_some_and(|s| !s.trim().is_empty()) {
        "\n请结合拓扑上下游链路分析故障根因与影响范围。"
    } else {
        ""
    };
    let prompt = format!(
        "请对 Kubernetes 资源 `{target_display}`（集群 `{}`）进行根因诊断。{chain_hint}\n以下是 Conch 已自动并发采集并脱敏的资源状态、事件与关联 Pod 证据。请直接给出：\n1. 最可能的根本原因（附对应证据行）\n2. 建议的只读进一步核查项（如需要）\n3. 推荐的修复方案与具体命令（仅提供建议，待我确认后执行）",
        scope.context
    );

    Ok(PodDiagnoseContext {
        pod_name: format!("{kind}/{name}"),
        namespace: ns,
        status_summary,
        restarts,
        warning_events,
        prompt,
        redacted_evidence: safe_evidence,
    })
}

#[derive(Debug, Clone)]
pub(crate) struct KubeAutopilotEvent {
    pub timestamp: String,
    pub event_type: String,
    pub reason: String,
    pub object: String,
    pub message: String,
}

#[derive(Debug, Clone)]
pub(crate) struct KubeAutopilotSnapshot {
    pub summary: String,
    pub warning_events: usize,
    pub degraded_pods: usize,
    pub restarts: u64,
    pub events: Vec<KubeAutopilotEvent>,
    pub raw_evidence: String,
}

pub(crate) async fn collect_autopilot_kube_snapshot(
    mut scope: Scope,
    profiles: &aks::Profiles,
    pod_name: Option<&str>,
) -> Result<KubeAutopilotSnapshot, String> {
    if let Some(pname) = pod_name.map(str::trim).filter(|s| !s.is_empty()) {
        if scope.namespace.trim().is_empty() {
            scope.namespace = "default".into();
        }
        let bound = scope.bind(profiles)?;
        let pod_path = bound.path(&format!("pods/{pname}"))?;
        let pod_bytes = bound.get_api(&pod_path, 2 * 1024 * 1024).await?;
        let pod_raw = json(&pod_bytes)?;
        let uid = text(&pod_raw["metadata"]["uid"]).to_string();
        if uid.is_empty() {
            return Err(format!("Pod `{pname}` 缺少 metadata.uid"));
        }
        let diag = diagnose_pod(
            bound,
            PodRef {
                name: pname.to_string(),
                uid,
            },
            None,
            None,
        )
        .await?;
        let mut evs = Vec::new();
        for line in diag.redacted_evidence.lines() {
            let trimmed = line.trim();
            if trimmed.starts_with("[Warning]") || trimmed.starts_with("[Normal]") {
                let is_warn = trimmed.starts_with("[Warning]");
                evs.push(KubeAutopilotEvent {
                    timestamp: chrono::Utc::now().to_rfc3339(),
                    event_type: if is_warn { "Warning".into() } else { "Normal".into() },
                    reason: trimmed
                        .split(']')
                        .nth(1)
                        .and_then(|s| s.split_whitespace().next())
                        .unwrap_or("Event")
                        .to_string(),
                    object: format!("Pod/{pname}"),
                    message: redact_sensitive(trimmed),
                });
            }
        }
        return Ok(KubeAutopilotSnapshot {
            summary: diag.status_summary,
            warning_events: diag.warning_events,
            degraded_pods: usize::from(diag.restarts > 0 || diag.warning_events > 0),
            restarts: diag.restarts,
            events: evs,
            raw_evidence: diag.redacted_evidence,
        });
    }

    let bound = scope.bind(profiles)?;
    let (pods_res, ev_res) = tokio::join!(
        bound.get_json("pods?limit=80"),
        bound.get_json("events?limit=50"),
    );

    let mut degraded_pods = 0usize;
    let mut total_restarts = 0u64;
    let mut degraded_lines = Vec::new();
    if let Ok(pods_val) = pods_res {
        if let Some(items) = pods_val["items"].as_array() {
            for item in items {
                let name = text(&item["metadata"]["name"]);
                let ns = text(&item["metadata"]["namespace"]);
                let phase = text(&item["status"]["phase"]);
                let mut restarts = 0u64;
                let mut not_ready = false;
                if let Some(statuses) = item["status"]["containerStatuses"].as_array() {
                    for cs in statuses {
                        restarts += cs["restartCount"].as_u64().unwrap_or(0);
                        if cs["ready"] != true && phase != "Succeeded" {
                            not_ready = true;
                        }
                    }
                }
                total_restarts += restarts;
                if not_ready || matches!(phase, "Failed" | "Unknown") || restarts >= 3 {
                    degraded_pods += 1;
                    if degraded_lines.len() < 12 {
                        degraded_lines.push(format!(
                            "- {ns}/{name} (phase={phase}, restarts={restarts})"
                        ));
                    }
                }
            }
        }
    }

    let mut warning_events = 0usize;
    let mut events = Vec::new();
    let mut event_lines = Vec::new();
    if let Ok(ev_val) = ev_res {
        if let Some(items) = ev_val["items"].as_array() {
            for ev in items.iter().rev().take(25) {
                let ev_type = text(&ev["type"]).to_string();
                let is_warn = ev_type.eq_ignore_ascii_case("Warning");
                if is_warn {
                    warning_events += 1;
                }
                let reason = text(&ev["reason"]).to_string();
                let kind = text(&ev["involvedObject"]["kind"]);
                let name = text(&ev["involvedObject"]["name"]);
                let ns = text(&ev["involvedObject"]["namespace"]);
                let object = if ns.is_empty() {
                    format!("{kind}/{name}")
                } else {
                    format!("{ns}/{kind}/{name}")
                };
                let ts = text(&ev["lastTimestamp"])
                    .if_empty_or(text(&ev["eventTime"]))
                    .if_empty_or(text(&ev["metadata"]["creationTimestamp"]))
                    .to_string();
                let msg = redact_sensitive(text(&ev["message"]));
                if is_warn || event_lines.len() < 8 {
                    event_lines.push(format!("[{ev_type}] {reason} {object}: {msg}"));
                }
                events.push(KubeAutopilotEvent {
                    timestamp: if ts.is_empty() {
                        chrono::Utc::now().to_rfc3339()
                    } else {
                        ts
                    },
                    event_type: ev_type,
                    reason,
                    object,
                    message: msg,
                });
            }
        }
    }

    let summary = format!(
        "Cluster `{}` · {} degraded pod(s) · {} total restart(s) · {} Warning event(s)",
        bound.context, degraded_pods, total_restarts, warning_events
    );
    let mut raw = format!("=== Kubernetes Snapshot ({}) ===\n{summary}", bound.context);
    if !degraded_lines.is_empty() {
        raw.push_str("\n\nDegraded Pods:\n");
        raw.push_str(&degraded_lines.join("\n"));
    }
    if !event_lines.is_empty() {
        raw.push_str("\n\nRecent Events:\n");
        raw.push_str(&event_lines.join("\n"));
    }
    let raw_evidence = truncate_chars(&redact_sensitive(&raw), MAX_EVIDENCE_CHARS);

    Ok(KubeAutopilotSnapshot {
        summary,
        warning_events,
        degraded_pods,
        restarts: total_restarts,
        events,
        raw_evidence,
    })
}

trait StrExt {
    fn if_empty_or<'a>(&'a self, fallback: &'a str) -> &'a str;
}

impl StrExt for String {
    fn if_empty_or<'a>(&'a self, fallback: &'a str) -> &'a str {
        if self.trim().is_empty() {
            fallback
        } else {
            self.as_str()
        }
    }
}

impl StrExt for str {
    fn if_empty_or<'a>(&'a self, fallback: &'a str) -> &'a str {
        if self.trim().is_empty() {
            fallback
        } else {
            self
        }
    }
}
