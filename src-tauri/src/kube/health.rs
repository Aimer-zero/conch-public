use super::{aks, json, text, Scope};
use serde::Serialize;
use serde_json::Value;

const FETCH_LIMIT: usize = 16 * 1024 * 1024;
const MAX_FINDINGS: usize = 100;

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct HealthFinding {
    pub severity: String,
    pub category: String,
    pub resource_kind: String,
    pub name: String,
    pub namespace: String,
    pub uid: String,
    pub summary: String,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct HealthCounts {
    pub nodes_total: usize,
    pub nodes_unhealthy: usize,
    pub pods_total: usize,
    pub pods_unhealthy: usize,
    pub deployments_total: usize,
    pub deployments_unhealthy: usize,
    pub pvcs_total: usize,
    pub pvcs_pending: usize,
    pub warning_events: usize,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClusterHealthReport {
    pub namespace: String,
    pub score: u8,
    pub counts: HealthCounts,
    pub findings: Vec<HealthFinding>,
    pub warnings: Vec<String>,
}

fn api_list_path(prefix: &str, namespace: &str, resource: &str) -> String {
    if namespace.is_empty() {
        format!("{prefix}/{resource}")
    } else {
        format!("{prefix}/namespaces/{namespace}/{resource}")
    }
}

async fn fetch_items_at(
    scope: &Scope,
    path: &str,
    fingerprint: Option<u64>,
    label: &str,
    warnings: &mut Vec<String>,
) -> Vec<Value> {
    match scope.raw_api(path, FETCH_LIMIT, None, fingerprint).await {
        Ok(bytes) => match json(&bytes) {
            Ok(val) => val["items"].as_array().cloned().unwrap_or_default(),
            Err(err) => {
                warnings.push(format!("{label}: {err}"));
                Vec::new()
            }
        },
        Err(err) => {
            warnings.push(format!("{label}: {err}"));
            Vec::new()
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub fn build_health_report(
    namespace: &str,
    nodes: &[Value],
    pods: &[Value],
    deployments: &[Value],
    pvcs: &[Value],
    volume_attachments: &[Value],
    events: &[Value],
    warnings: Vec<String>,
) -> ClusterHealthReport {
    let mut findings: Vec<HealthFinding> = Vec::new();
    let mut nodes_unhealthy = 0_usize;
    let mut pods_unhealthy = 0_usize;
    let mut deployments_unhealthy = 0_usize;
    let mut pvcs_pending = 0_usize;
    let mut warning_events = 0_usize;

    // 1. Nodes: Ready != True or Pressure == True
    for node in nodes {
        let name = text(&node["metadata"]["name"]).to_string();
        let uid = text(&node["metadata"]["uid"]).to_string();
        let mut node_has_issue = false;
        if let Some(conds) = node["status"]["conditions"].as_array() {
            for c in conds {
                let kind = text(&c["type"]);
                let status = text(&c["status"]);
                let msg = text(&c["message"]);
                if kind == "Ready" && status != "True" {
                    node_has_issue = true;
                    findings.push(HealthFinding {
                        severity: "critical".into(),
                        category: "Node".into(),
                        resource_kind: "nodes".into(),
                        name: name.clone(),
                        namespace: String::new(),
                        uid: uid.clone(),
                        summary: format!("节点未就绪 (Ready={status})"),
                        detail: msg.to_string(),
                    });
                } else if matches!(kind, "MemoryPressure" | "DiskPressure" | "PIDPressure" | "NetworkUnavailable")
                    && status == "True"
                {
                    node_has_issue = true;
                    findings.push(HealthFinding {
                        severity: "warning".into(),
                        category: "Node".into(),
                        resource_kind: "nodes".into(),
                        name: name.clone(),
                        namespace: String::new(),
                        uid: uid.clone(),
                        summary: format!("节点资源压力 ({kind})"),
                        detail: msg.to_string(),
                    });
                }
            }
        }
        if node_has_issue {
            nodes_unhealthy += 1;
        }
    }

    // 2. Pods: CrashLoopBackOff, ImagePullBackOff, Failed, Pending, high restarts
    for pod in pods {
        let name = text(&pod["metadata"]["name"]).to_string();
        let ns = text(&pod["metadata"]["namespace"]).to_string();
        let uid = text(&pod["metadata"]["uid"]).to_string();
        let phase = text(&pod["status"]["phase"]);
        let mut restarts = 0_i64;
        let mut waiting_reason = String::new();
        let mut waiting_msg = String::new();
        if let Some(cs_list) = pod["status"]["containerStatuses"].as_array() {
            for cs in cs_list {
                restarts += cs["restartCount"].as_i64().unwrap_or(0);
                let reason = text(&cs["state"]["waiting"]["reason"]);
                if !reason.is_empty() && waiting_reason.is_empty() {
                    waiting_reason = reason.to_string();
                    waiting_msg = text(&cs["state"]["waiting"]["message"]).to_string();
                }
            }
        }
        if !waiting_reason.is_empty() {
            pods_unhealthy += 1;
            let severity = if matches!(
                waiting_reason.as_str(),
                "CrashLoopBackOff" | "ImagePullBackOff" | "ErrImagePull" | "CreateContainerConfigError"
            ) {
                "critical"
            } else {
                "warning"
            };
            findings.push(HealthFinding {
                severity: severity.into(),
                category: "Pod".into(),
                resource_kind: "pods".into(),
                name,
                namespace: ns,
                uid,
                summary: format!("{waiting_reason}（重启 {restarts} 次）"),
                detail: waiting_msg,
            });
        } else if phase == "Failed" {
            pods_unhealthy += 1;
            findings.push(HealthFinding {
                severity: "critical".into(),
                category: "Pod".into(),
                resource_kind: "pods".into(),
                name,
                namespace: ns,
                uid,
                summary: "Pod 运行失败 (Failed)".into(),
                detail: text(&pod["status"]["message"]).to_string(),
            });
        } else if phase == "Pending" {
            pods_unhealthy += 1;
            findings.push(HealthFinding {
                severity: "warning".into(),
                category: "Pod".into(),
                resource_kind: "pods".into(),
                name,
                namespace: ns,
                uid,
                summary: "Pod 处于 Pending 等待调度".into(),
                detail: text(&pod["status"]["reason"]).to_string(),
            });
        } else if restarts >= 5 {
            pods_unhealthy += 1;
            findings.push(HealthFinding {
                severity: "warning".into(),
                category: "Pod".into(),
                resource_kind: "pods".into(),
                name,
                namespace: ns,
                uid,
                summary: format!("容器重启次数偏高（{restarts} 次）"),
                detail: format!("当前状态 {phase}"),
            });
        }
    }

    // 3. Deployments: readyReplicas < desired or paused
    for dep in deployments {
        let name = text(&dep["metadata"]["name"]).to_string();
        let ns = text(&dep["metadata"]["namespace"]).to_string();
        let uid = text(&dep["metadata"]["uid"]).to_string();
        let desired = dep["spec"]["replicas"].as_i64().unwrap_or(1);
        let ready = dep["status"]["readyReplicas"].as_i64().unwrap_or(0);
        let paused = dep["spec"]["paused"].as_bool().unwrap_or(false);
        if desired > 0 && ready < desired {
            deployments_unhealthy += 1;
            findings.push(HealthFinding {
                severity: if ready == 0 { "critical" } else { "warning" }.into(),
                category: "Deployment".into(),
                resource_kind: "deployments".into(),
                name,
                namespace: ns,
                uid,
                summary: format!("可用副本不足 ({ready}/{desired})"),
                detail: if paused { "发布已暂停".into() } else { "存在未就绪副本".into() },
            });
        }
    }

    // 4. PVCs: Pending or Lost
    for pvc in pvcs {
        let phase = text(&pvc["status"]["phase"]);
        if phase == "Pending" || phase == "Lost" {
            pvcs_pending += 1;
            findings.push(HealthFinding {
                severity: if phase == "Lost" { "critical" } else { "warning" }.into(),
                category: "Storage".into(),
                resource_kind: "persistentVolumeClaims".into(),
                name: text(&pvc["metadata"]["name"]).to_string(),
                namespace: text(&pvc["metadata"]["namespace"]).to_string(),
                uid: text(&pvc["metadata"]["uid"]).to_string(),
                summary: format!("PVC 状态异常 ({phase})"),
                detail: format!("StorageClass: {}", text(&pvc["spec"]["storageClassName"])),
            });
        }
    }

    // 5. VolumeAttachments: attachError present
    for va in volume_attachments {
        let err_msg = text(&va["status"]["attachError"]["message"]);
        if !err_msg.is_empty() {
            findings.push(HealthFinding {
                severity: "critical".into(),
                category: "Storage".into(),
                resource_kind: "volumeAttachments".into(),
                name: text(&va["metadata"]["name"]).to_string(),
                namespace: String::new(),
                uid: text(&va["metadata"]["uid"]).to_string(),
                summary: "卷挂载失败 (VolumeAttachment)".into(),
                detail: err_msg.to_string(),
            });
        }
    }

    // 6. Recent Warning Events (capped to 20 findings)
    let mut event_findings = 0_usize;
    for ev in events {
        if text(&ev["type"]) != "Warning" {
            continue;
        }
        warning_events += 1;
        if event_findings < 20 {
            event_findings += 1;
            let reason = text(&ev["reason"]);
            let obj_kind = text(&ev["involvedObject"]["kind"]);
            let obj_name = text(&ev["involvedObject"]["name"]);
            findings.push(HealthFinding {
                severity: "warning".into(),
                category: "Event".into(),
                resource_kind: "events".into(),
                name: if obj_name.is_empty() {
                    text(&ev["metadata"]["name"]).to_string()
                } else {
                    format!("{obj_kind}/{obj_name}")
                },
                namespace: text(&ev["metadata"]["namespace"]).to_string(),
                uid: text(&ev["metadata"]["uid"]).to_string(),
                summary: format!("Warning 事件: {reason}"),
                detail: text(&ev["message"]).to_string(),
            });
        }
    }

    // Compute health score (100 - 15*critical - 5*warning, clamped to 0..=100)
    let mut penalty: i32 = 0;
    for f in &findings {
        penalty += if f.severity == "critical" { 15 } else { 5 };
    }
    let score = (100 - penalty).clamp(0, 100) as u8;

    // Sort critical findings first
    findings.sort_by(|a, b| {
        let rank = |s: &str| if s == "critical" { 0 } else { 1 };
        rank(&a.severity).cmp(&rank(&b.severity)).then_with(|| a.category.cmp(&b.category))
    });
    findings.truncate(MAX_FINDINGS);

    ClusterHealthReport {
        namespace: namespace.to_string(),
        score,
        counts: HealthCounts {
            nodes_total: nodes.len(),
            nodes_unhealthy,
            pods_total: pods.len(),
            pods_unhealthy,
            deployments_total: deployments.len(),
            deployments_unhealthy,
            pvcs_total: pvcs.len(),
            pvcs_pending,
            warning_events,
        },
        findings,
        warnings,
    }
}

pub(crate) async fn run_health_report(
    scope: Scope,
    profiles: &aks::Profiles,
) -> Result<ClusterHealthReport, String> {
    let scope = scope.bind(profiles)?;
    // Pre-verify kubeconfig fingerprint ONCE before fanning out parallel health fetches.
    let fingerprint = scope.tool_config().await?;
    let ns = scope.namespace.clone();
    let pod_path = api_list_path("/api/v1", &ns, "pods?limit=500&resourceVersion=0");
    let dep_path = api_list_path("/apis/apps/v1", &ns, "deployments?limit=500&resourceVersion=0");
    let pvc_path = api_list_path("/api/v1", &ns, "persistentvolumeclaims?limit=500&resourceVersion=0");
    let ev_path = api_list_path(
        "/api/v1",
        &ns,
        "events?fieldSelector=type%3DWarning&limit=500&resourceVersion=0",
    );

    let mut w1 = Vec::new();
    let mut w2 = Vec::new();
    let mut w3 = Vec::new();
    let mut w4 = Vec::new();
    let mut w5 = Vec::new();
    let mut w6 = Vec::new();

    let (nodes, pods, deployments, pvcs, vas, events) = tokio::join!(
        fetch_items_at(&scope, "/api/v1/nodes?resourceVersion=0", fingerprint, "Node", &mut w1),
        fetch_items_at(&scope, &pod_path, fingerprint, "Pod", &mut w2),
        fetch_items_at(&scope, &dep_path, fingerprint, "Deployment", &mut w3),
        fetch_items_at(&scope, &pvc_path, fingerprint, "PVC", &mut w4),
        fetch_items_at(
            &scope,
            "/apis/storage.k8s.io/v1/volumeattachments?limit=500&resourceVersion=0",
            fingerprint,
            "VolumeAttachment",
            &mut w5
        ),
        fetch_items_at(&scope, &ev_path, fingerprint, "Event", &mut w6),
    );

    let mut warnings = Vec::new();
    warnings.extend(w1);
    warnings.extend(w2);
    warnings.extend(w3);
    warnings.extend(w4);
    warnings.extend(w5);
    warnings.extend(w6);

    Ok(build_health_report(
        &ns,
        &nodes,
        &pods,
        &deployments,
        &pvcs,
        &vas,
        &events,
        warnings,
    ))
}

#[tauri::command]
pub async fn kube_health_report(
    scope: Scope,
    profiles: tauri::State<'_, aks::Profiles>,
) -> Result<ClusterHealthReport, String> {
    run_health_report(scope, &profiles).await
}
