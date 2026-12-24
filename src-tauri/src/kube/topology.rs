use super::{
    aks, compare_event_times, json, text, Scope, PARTIAL_OBJECT_METADATA_LIST_ACCEPT,
};
use crate::redact::redact_sensitive;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet};

const MAX_PODS: usize = 120;
const FETCH_LIMIT: usize = 16 * 1024 * 1024;
const MAX_NODE_WARNINGS: usize = 5;
const MAX_NAMESPACE_WARNINGS: usize = 15;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TopologyWarning {
    pub last_seen: String,
    pub reason: String,
    pub message: String,
    pub count: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct NamespaceTopologyWarning {
    pub last_seen: String,
    pub kind: String,
    pub name: String,
    pub namespace: String,
    pub reason: String,
    pub message: String,
    pub count: i64,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TopologyNode {
    pub id: String,
    pub kind: String,
    pub resource_kind: String,
    pub name: String,
    pub namespace: String,
    pub uid: String,
    pub status: String,
    pub subtitle: String,
    pub layer: u8,
    #[serde(default)]
    pub warning_count: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub recent_warnings: Vec<TopologyWarning>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TopologyEdge {
    pub from: String,
    pub to: String,
    pub relation: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NamespaceTopology {
    pub namespace: String,
    pub nodes: Vec<TopologyNode>,
    pub edges: Vec<TopologyEdge>,
    pub truncated: bool,
    pub warnings: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub recent_warnings: Vec<NamespaceTopologyWarning>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub network_policy_edges: Vec<TopologyEdge>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub network_policies: Vec<String>,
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
    accept: Option<&str>,
    fingerprint: Option<u64>,
    label: &str,
    warnings: &mut Vec<String>,
) -> Vec<Value> {
    match scope.raw_get_at(path, accept, FETCH_LIMIT, fingerprint).await {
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

fn node_key(kind: &str, ns: &str, name: &str) -> String {
    format!("{kind}:{ns}/{name}")
}

fn pod_status(pod: &Value) -> (String, String) {
    let phase = text(&pod["status"]["phase"]);
    let statuses = pod["status"]["containerStatuses"].as_array();
    let mut restarts = 0_i64;
    let mut ready = 0_usize;
    let mut total = 0_usize;
    let mut waiting_reason: Option<&str> = None;
    if let Some(list) = statuses {
        total = list.len();
        for cs in list {
            restarts += cs["restartCount"].as_i64().unwrap_or(0);
            if cs["ready"].as_bool().unwrap_or(false) {
                ready += 1;
            }
            if let Some(reason) = cs["state"]["waiting"]["reason"].as_str() {
                if !reason.is_empty() {
                    waiting_reason = Some(reason);
                }
            }
        }
    }
    let health = if let Some(reason) = waiting_reason {
        if matches!(
            reason,
            "CrashLoopBackOff" | "ImagePullBackOff" | "ErrImagePull" | "CreateContainerConfigError"
        ) {
            "error"
        } else {
            "warning"
        }
    } else if phase == "Failed" {
        "error"
    } else if phase == "Running" && (total == 0 || ready == total) {
        "healthy"
    } else if phase == "Succeeded" {
        "neutral"
    } else {
        "warning"
    };
    let subtitle = if let Some(reason) = waiting_reason {
        format!("{reason} · {ready}/{total} · 重启 {restarts}")
    } else {
        format!("{phase} · {ready}/{total} · 重启 {restarts}")
    };
    (health.to_string(), subtitle)
}

fn workload_status(kind: &str, obj: &Value) -> (String, String) {
    if kind == "DaemonSet" {
        let desired = obj["status"]["desiredNumberScheduled"].as_i64().unwrap_or(0);
        let ready = obj["status"]["numberReady"].as_i64().unwrap_or(0);
        let status = if desired == 0 {
            "neutral"
        } else if ready >= desired {
            "healthy"
        } else if ready == 0 {
            "error"
        } else {
            "warning"
        };
        return (status.to_string(), format!("{ready}/{desired} 就绪"));
    }
    let desired = obj["spec"]["replicas"].as_i64().unwrap_or(1);
    let ready = obj["status"]["readyReplicas"].as_i64().unwrap_or(0);
    let paused = obj["spec"]["paused"].as_bool().unwrap_or(false);
    let status = if paused {
        "warning"
    } else if desired == 0 {
        "neutral"
    } else if ready >= desired {
        "healthy"
    } else if ready == 0 {
        "error"
    } else {
        "warning"
    };
    let suffix = if paused { " · 已暂停" } else { "" };
    (status.to_string(), format!("{ready}/{desired} 副本{suffix}"))
}

fn labels_match(selector: &serde_json::Map<String, Value>, labels: &serde_json::Map<String, Value>) -> bool {
    if selector.is_empty() {
        return false;
    }
    selector
        .iter()
        .all(|(k, v)| labels.get(k).and_then(Value::as_str) == v.as_str())
}

#[allow(clippy::too_many_arguments)]
pub fn build_topology(
    namespace: &str,
    ingresses: &[Value],
    services: &[Value],
    pods: &[Value],
    deployments: &[Value],
    statefulsets: &[Value],
    daemonsets: &[Value],
    replicasets: &[Value],
    warnings: Vec<String>,
) -> NamespaceTopology {
    let mut nodes: Vec<TopologyNode> = Vec::new();
    let mut node_ids: HashSet<String> = HashSet::new();
    let mut edges: Vec<TopologyEdge> = Vec::new();
    let mut edge_set: HashSet<(String, String, String)> = HashSet::new();

    let mut push_node = |node: TopologyNode| {
        if node_ids.insert(node.id.clone()) {
            nodes.push(node);
        }
    };
    let mut push_edge = |from: String, to: String, relation: &str| {
        if edge_set.insert((from.clone(), to.clone(), relation.to_string())) {
            edges.push(TopologyEdge {
                from,
                to,
                relation: relation.to_string(),
            });
        }
    };

    // Map ReplicaSet (ns, name) -> owning Deployment name
    let mut rs_to_deploy: HashMap<(String, String), String> = HashMap::new();
    for rs in replicasets {
        let ns = text(&rs["metadata"]["namespace"]).to_string();
        let name = text(&rs["metadata"]["name"]).to_string();
        if let Some(owners) = rs["metadata"]["ownerReferences"].as_array() {
            for owner in owners {
                if text(&owner["kind"]) == "Deployment" {
                    let deploy = text(&owner["name"]).to_string();
                    if !deploy.is_empty() {
                        rs_to_deploy.insert((ns.clone(), name.clone()), deploy);
                        break;
                    }
                }
            }
        }
    }

    // Layer 0: Ingresses
    for ing in ingresses {
        let ns = text(&ing["metadata"]["namespace"]).to_string();
        let name = text(&ing["metadata"]["name"]).to_string();
        let uid = text(&ing["metadata"]["uid"]).to_string();
        let id = node_key("Ingress", &ns, &name);
        let hosts: Vec<String> = ing["spec"]["rules"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|r| r["host"].as_str().map(String::from))
            .collect();
        let subtitle = if hosts.is_empty() {
            "默认路由".to_string()
        } else {
            hosts.join(", ")
        };
        push_node(TopologyNode {
            id: id.clone(),
            kind: "Ingress".into(),
            resource_kind: "ingresses".into(),
            name: name.clone(),
            namespace: ns.clone(),
            uid,
            status: "healthy".into(),
            subtitle,
            layer: 0,
            warning_count: 0,
            recent_warnings: Vec::new(),
        });

        // Default backend service
        let def_svc = text(&ing["spec"]["defaultBackend"]["service"]["name"]);
        if !def_svc.is_empty() {
            push_edge(id.clone(), node_key("Service", &ns, def_svc), "routes");
        }
        // Rule backend services
        if let Some(rules) = ing["spec"]["rules"].as_array() {
            for rule in rules {
                if let Some(paths) = rule["http"]["paths"].as_array() {
                    for p in paths {
                        let svc = text(&p["backend"]["service"]["name"]);
                        if !svc.is_empty() {
                            push_edge(id.clone(), node_key("Service", &ns, svc), "routes");
                        }
                    }
                }
            }
        }
        // TLS secrets
        if let Some(tls_list) = ing["spec"]["tls"].as_array() {
            for tls in tls_list {
                let sec = text(&tls["secretName"]);
                if !sec.is_empty() {
                    let sec_id = node_key("Secret", &ns, sec);
                    push_node(TopologyNode {
                        id: sec_id.clone(),
                        kind: "Secret".into(),
                        resource_kind: "secrets".into(),
                        name: sec.to_string(),
                        namespace: ns.clone(),
                        uid: String::new(),
                        status: "neutral".into(),
                        subtitle: "TLS 证书".into(),
                        layer: 4,
                        warning_count: 0,
                        recent_warnings: Vec::new(),
                    });
                    push_edge(id.clone(), sec_id, "uses");
                }
            }
        }
    }

    // Layer 1: Services
    let mut service_selectors: Vec<(String, String, serde_json::Map<String, Value>)> = Vec::new();
    for svc in services {
        let ns = text(&svc["metadata"]["namespace"]).to_string();
        let name = text(&svc["metadata"]["name"]).to_string();
        let uid = text(&svc["metadata"]["uid"]).to_string();
        let id = node_key("Service", &ns, &name);
        let svc_type = text(&svc["spec"]["type"]);
        let ports: Vec<String> = svc["spec"]["ports"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|p| p["port"].as_i64().map(|n| n.to_string()))
            .collect();
        let subtitle = if ports.is_empty() {
            svc_type.to_string()
        } else {
            format!("{svc_type} :{}", ports.join(","))
        };
        push_node(TopologyNode {
            id: id.clone(),
            kind: "Service".into(),
            resource_kind: "services".into(),
            name: name.clone(),
            namespace: ns.clone(),
            uid,
            status: "healthy".into(),
            subtitle,
            layer: 1,
            warning_count: 0,
            recent_warnings: Vec::new(),
        });
        if let Some(sel) = svc["spec"]["selector"].as_object() {
            if !sel.is_empty() {
                service_selectors.push((id, ns, sel.clone()));
            }
        }
    }

    // Layer 2: Workloads (Deployment, StatefulSet, DaemonSet)
    for (kind, resource_kind, items) in [
        ("Deployment", "deployments", deployments),
        ("StatefulSet", "statefulSets", statefulsets),
        ("DaemonSet", "daemonSets", daemonsets),
    ] {
        for obj in items {
            let ns = text(&obj["metadata"]["namespace"]).to_string();
            let name = text(&obj["metadata"]["name"]).to_string();
            let uid = text(&obj["metadata"]["uid"]).to_string();
            let (status, subtitle) = workload_status(kind, obj);
            push_node(TopologyNode {
                id: node_key(kind, &ns, &name),
                kind: kind.into(),
                resource_kind: resource_kind.into(),
                name,
                namespace: ns,
                uid,
                status,
                subtitle,
                layer: 2,
                warning_count: 0,
                recent_warnings: Vec::new(),
            });
        }
    }

    // Layer 3: Pods (capped at MAX_PODS)
    let truncated = pods.len() > MAX_PODS;
    for pod in pods.iter().take(MAX_PODS) {
        let ns = text(&pod["metadata"]["namespace"]).to_string();
        let name = text(&pod["metadata"]["name"]).to_string();
        let uid = text(&pod["metadata"]["uid"]).to_string();
        let id = node_key("Pod", &ns, &name);
        let (status, subtitle) = pod_status(pod);
        push_node(TopologyNode {
            id: id.clone(),
            kind: "Pod".into(),
            resource_kind: "pods".into(),
            name: name.clone(),
            namespace: ns.clone(),
            uid,
            status,
            subtitle,
            layer: 3,
            warning_count: 0,
            recent_warnings: Vec::new(),
        });

        // Service -> Pod edges
        if let Some(labels) = pod["metadata"]["labels"].as_object() {
            for (svc_id, svc_ns, selector) in &service_selectors {
                if svc_ns == &ns && labels_match(selector, labels) {
                    push_edge(svc_id.clone(), id.clone(), "selects");
                }
            }
        }

        // Workload -> Pod edges
        if let Some(owners) = pod["metadata"]["ownerReferences"].as_array() {
            for owner in owners {
                let owner_kind = text(&owner["kind"]);
                let owner_name = text(&owner["name"]);
                if owner_kind == "ReplicaSet" {
                    if let Some(deploy) = rs_to_deploy.get(&(ns.clone(), owner_name.to_string())) {
                        push_edge(node_key("Deployment", &ns, deploy), id.clone(), "owns");
                    }
                } else if matches!(owner_kind, "StatefulSet" | "DaemonSet") && !owner_name.is_empty() {
                    push_edge(node_key(owner_kind, &ns, owner_name), id.clone(), "owns");
                }
            }
        }

        // Layer 4: Pod -> PVC / ConfigMap / Secret via volumes
        if let Some(volumes) = pod["spec"]["volumes"].as_array() {
            for vol in volumes {
                let pvc = text(&vol["persistentVolumeClaim"]["claimName"]);
                if !pvc.is_empty() {
                    let pvc_id = node_key("PersistentVolumeClaim", &ns, pvc);
                    push_node(TopologyNode {
                        id: pvc_id.clone(),
                        kind: "PersistentVolumeClaim".into(),
                        resource_kind: "persistentVolumeClaims".into(),
                        name: pvc.to_string(),
                        namespace: ns.clone(),
                        uid: String::new(),
                        status: "neutral".into(),
                        subtitle: "持久化存储卷".into(),
                        layer: 4,
                        warning_count: 0,
                        recent_warnings: Vec::new(),
                    });
                    push_edge(id.clone(), pvc_id, "mounts");
                }
                let cm = text(&vol["configMap"]["name"]);
                if !cm.is_empty() {
                    let cm_id = node_key("ConfigMap", &ns, cm);
                    push_node(TopologyNode {
                        id: cm_id.clone(),
                        kind: "ConfigMap".into(),
                        resource_kind: "configMaps".into(),
                        name: cm.to_string(),
                        namespace: ns.clone(),
                        uid: String::new(),
                        status: "neutral".into(),
                        subtitle: "配置卷".into(),
                        layer: 4,
                        warning_count: 0,
                        recent_warnings: Vec::new(),
                    });
                    push_edge(id.clone(), cm_id, "mounts");
                }
                let sec = text(&vol["secret"]["secretName"]);
                if !sec.is_empty() {
                    let sec_id = node_key("Secret", &ns, sec);
                    push_node(TopologyNode {
                        id: sec_id.clone(),
                        kind: "Secret".into(),
                        resource_kind: "secrets".into(),
                        name: sec.to_string(),
                        namespace: ns.clone(),
                        uid: String::new(),
                        status: "neutral".into(),
                        subtitle: "密钥卷".into(),
                        layer: 4,
                        warning_count: 0,
                        recent_warnings: Vec::new(),
                    });
                    push_edge(id.clone(), sec_id, "mounts");
                }
            }
        }

        // Pod -> ConfigMap / Secret via envFrom
        if let Some(containers) = pod["spec"]["containers"].as_array() {
            for c in containers {
                if let Some(env_from) = c["envFrom"].as_array() {
                    for ef in env_from {
                        let cm = text(&ef["configMapRef"]["name"]);
                        if !cm.is_empty() {
                            let cm_id = node_key("ConfigMap", &ns, cm);
                            push_node(TopologyNode {
                                id: cm_id.clone(),
                                kind: "ConfigMap".into(),
                                resource_kind: "configMaps".into(),
                                name: cm.to_string(),
                                namespace: ns.clone(),
                                uid: String::new(),
                                status: "neutral".into(),
                                subtitle: "环境变量引用".into(),
                                layer: 4,
                                warning_count: 0,
                                recent_warnings: Vec::new(),
                            });
                            push_edge(id.clone(), cm_id, "uses");
                        }
                        let sec = text(&ef["secretRef"]["name"]);
                        if !sec.is_empty() {
                            let sec_id = node_key("Secret", &ns, sec);
                            push_node(TopologyNode {
                                id: sec_id.clone(),
                                kind: "Secret".into(),
                                resource_kind: "secrets".into(),
                                name: sec.to_string(),
                                namespace: ns.clone(),
                                uid: String::new(),
                                status: "neutral".into(),
                                subtitle: "密钥环境变量".into(),
                                layer: 4,
                                warning_count: 0,
                                recent_warnings: Vec::new(),
                            });
                            push_edge(id.clone(), sec_id, "uses");
                        }
                    }
                }
            }
        }
    }

    // Filter out dangling edges whose target wasn't materialized (e.g. Service referenced by Ingress doesn't exist)
    edges.retain(|e| node_ids.contains(&e.from) && node_ids.contains(&e.to));

    NamespaceTopology {
        namespace: namespace.to_string(),
        nodes,
        edges,
        truncated,
        warnings,
        recent_warnings: Vec::new(),
        network_policy_edges: Vec::new(),
        network_policies: Vec::new(),
    }
}

fn selector_matches_labels(
    selector: &Value,
    labels: Option<&serde_json::Map<String, Value>>,
) -> bool {
    let Some(sel_obj) = selector.as_object() else {
        return false;
    };
    if let Some(match_labels) = sel_obj.get("matchLabels").and_then(Value::as_object) {
        if !match_labels.is_empty() {
            let Some(lbls) = labels else {
                return false;
            };
            if !match_labels
                .iter()
                .all(|(k, v)| lbls.get(k).and_then(Value::as_str) == v.as_str())
            {
                return false;
            }
        }
    }
    if let Some(exprs) = sel_obj.get("matchExpressions").and_then(Value::as_array) {
        for expr in exprs {
            let key = text(&expr["key"]);
            let op = text(&expr["operator"]);
            let val = labels.and_then(|m| m.get(key)).and_then(Value::as_str);
            let values: Vec<&str> = expr["values"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect();
            let ok = match op {
                "In" => val.is_some_and(|v| values.contains(&v)),
                "NotIn" => val.is_none_or(|v| !values.contains(&v)),
                "Exists" => val.is_some(),
                "DoesNotExist" => val.is_none(),
                _ => false,
            };
            if !ok {
                return false;
            }
        }
    }
    // Note: in Kubernetes NetworkPolicy, an empty LabelSelector `{}` matches ALL pods.
    true
}

pub fn attach_network_policies(
    topo: &mut NamespaceTopology,
    pods: &[Value],
    network_policies: &[Value],
) {
    if network_policies.is_empty() {
        return;
    }
    let pod_node_ids: HashSet<&str> = topo
        .nodes
        .iter()
        .filter(|n| n.kind == "Pod")
        .map(|n| n.id.as_str())
        .collect();
    type PodLabelEntry<'a> = (String, String, Option<&'a serde_json::Map<String, Value>>);
    let visible_pods: Vec<PodLabelEntry<'_>> = pods
        .iter()
        .take(MAX_PODS)
        .filter_map(|p| {
            let ns = text(&p["metadata"]["namespace"]).to_owned();
            let name = text(&p["metadata"]["name"]).to_owned();
            let id = node_key("Pod", &ns, &name);
            pod_node_ids
                .contains(id.as_str())
                .then(|| (id, ns, p["metadata"]["labels"].as_object()))
        })
        .collect();

    let mut policy_names: Vec<String> = Vec::new();
    let mut policy_seen: HashSet<String> = HashSet::new();
    let mut edge_seen: HashSet<(String, String, String)> = HashSet::new();
    let mut edges: Vec<TopologyEdge> = Vec::new();

    for np in network_policies {
        let np_ns = text(&np["metadata"]["namespace"]);
        let np_name = text(&np["metadata"]["name"]);
        if np_name.is_empty() {
            continue;
        }
        let display = if topo.namespace.is_empty() && !np_ns.is_empty() {
            format!("{np_ns}/{np_name}")
        } else {
            np_name.to_owned()
        };
        if policy_seen.insert(display.clone()) {
            policy_names.push(display);
        }

        let target_selector = &np["spec"]["podSelector"];
        let targets: Vec<&str> = visible_pods
            .iter()
            .filter(|(_, pns, lbls)| pns == np_ns && selector_matches_labels(target_selector, *lbls))
            .map(|(id, _, _)| id.as_str())
            .collect();
        if targets.is_empty() {
            continue;
        }

        // Ingress rules: peer Pod -> target Pod
        if let Some(ingress_rules) = np["spec"]["ingress"].as_array() {
            let rel = format!("allow-ingress:{np_name}");
            for rule in ingress_rules {
                for peer in rule["from"].as_array().into_iter().flatten() {
                    let has_ns_sel = peer.get("namespaceSelector").is_some_and(Value::is_object);
                    let Some(pod_sel) = peer.get("podSelector").filter(|v| v.is_object()) else {
                        continue;
                    };
                    let any_ns = has_ns_sel
                        && peer["namespaceSelector"]
                            .as_object()
                            .is_some_and(|m| m.is_empty());
                    if has_ns_sel && !any_ns {
                        continue;
                    }
                    for (peer_id, peer_ns, peer_lbls) in &visible_pods {
                        if (!any_ns && peer_ns != np_ns)
                            || !selector_matches_labels(pod_sel, *peer_lbls)
                        {
                            continue;
                        }
                        for target_id in &targets {
                            if peer_id.as_str() == *target_id {
                                continue;
                            }
                            let key = (peer_id.clone(), (*target_id).to_owned(), rel.clone());
                            if edge_seen.insert(key) {
                                edges.push(TopologyEdge {
                                    from: peer_id.clone(),
                                    to: (*target_id).to_owned(),
                                    relation: rel.clone(),
                                });
                            }
                        }
                    }
                }
            }
        }

        // Egress rules: target Pod -> peer Pod
        if let Some(egress_rules) = np["spec"]["egress"].as_array() {
            let rel = format!("allow-egress:{np_name}");
            for rule in egress_rules {
                for peer in rule["to"].as_array().into_iter().flatten() {
                    let has_ns_sel = peer.get("namespaceSelector").is_some_and(Value::is_object);
                    let Some(pod_sel) = peer.get("podSelector").filter(|v| v.is_object()) else {
                        continue;
                    };
                    let any_ns = has_ns_sel
                        && peer["namespaceSelector"]
                            .as_object()
                            .is_some_and(|m| m.is_empty());
                    if has_ns_sel && !any_ns {
                        continue;
                    }
                    for (peer_id, peer_ns, peer_lbls) in &visible_pods {
                        if (!any_ns && peer_ns != np_ns)
                            || !selector_matches_labels(pod_sel, *peer_lbls)
                        {
                            continue;
                        }
                        for target_id in &targets {
                            if peer_id.as_str() == *target_id {
                                continue;
                            }
                            let key = ((*target_id).to_owned(), peer_id.clone(), rel.clone());
                            if edge_seen.insert(key) {
                                edges.push(TopologyEdge {
                                    from: (*target_id).to_owned(),
                                    to: peer_id.clone(),
                                    relation: rel.clone(),
                                });
                            }
                        }
                    }
                }
            }
        }
    }

    policy_names.sort_unstable();
    topo.network_policies = policy_names;
    topo.network_policy_edges = edges;
}

pub fn attach_topology_warnings(topo: &mut NamespaceTopology, events: &[Value]) {
    struct ParsedWarning {
        last_seen: String,
        kind: String,
        name: String,
        namespace: String,
        uid: String,
        reason: String,
        message: String,
        count: i64,
    }

    let mut parsed: Vec<ParsedWarning> = events
        .iter()
        .filter(|ev| text(&ev["type"]).eq_ignore_ascii_case("Warning"))
        .map(|ev| {
            let last_seen = [
                &ev["series"]["lastObservedTime"],
                &ev["lastTimestamp"],
                &ev["eventTime"],
                &ev["metadata"]["creationTimestamp"],
            ]
            .into_iter()
            .find_map(|v| v.as_str().filter(|s| !s.is_empty()))
            .unwrap_or_default()
            .to_owned();
            let involved = &ev["involvedObject"];
            let kind = text(&involved["kind"]).to_owned();
            let name = text(&involved["name"]).to_owned();
            let namespace = involved["namespace"]
                .as_str()
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| text(&ev["metadata"]["namespace"]))
                .to_owned();
            let uid = text(&involved["uid"]).to_owned();
            let reason = redact_sensitive(text(&ev["reason"]));
            let message: String = redact_sensitive(text(&ev["message"]))
                .chars()
                .take(500)
                .collect();
            let count = ev["series"]["count"]
                .as_i64()
                .or_else(|| ev["count"].as_i64())
                .unwrap_or(1);
            ParsedWarning {
                last_seen,
                kind,
                name,
                namespace,
                uid,
                reason,
                message,
                count,
            }
        })
        .collect();

    parsed.sort_by(|a, b| {
        compare_event_times(&a.last_seen, &b.last_seen)
            .then_with(|| a.name.cmp(&b.name))
            .then_with(|| a.reason.cmp(&b.reason))
    });

    let mut uid_index: HashMap<String, usize> = HashMap::new();
    let mut key_index: HashMap<(String, String, String), usize> = HashMap::new();
    for (idx, node) in topo.nodes.iter().enumerate() {
        if !node.uid.is_empty() {
            uid_index.insert(node.uid.clone(), idx);
        }
        key_index.insert(
            (node.kind.clone(), node.namespace.clone(), node.name.clone()),
            idx,
        );
    }

    for ev in parsed {
        let matched = (!ev.uid.is_empty())
            .then(|| uid_index.get(&ev.uid).copied())
            .flatten()
            .or_else(|| {
                key_index
                    .get(&(ev.kind.clone(), ev.namespace.clone(), ev.name.clone()))
                    .copied()
            });
        if let Some(idx) = matched {
            let node = &mut topo.nodes[idx];
            node.warning_count += 1;
            if node.recent_warnings.len() < MAX_NODE_WARNINGS {
                node.recent_warnings.push(TopologyWarning {
                    last_seen: ev.last_seen.clone(),
                    reason: ev.reason.clone(),
                    message: ev.message.clone(),
                    count: ev.count,
                });
            }
        }
        if topo.recent_warnings.len() < MAX_NAMESPACE_WARNINGS {
            topo.recent_warnings.push(NamespaceTopologyWarning {
                last_seen: ev.last_seen,
                kind: ev.kind,
                name: ev.name,
                namespace: ev.namespace,
                reason: ev.reason,
                message: ev.message,
                count: ev.count,
            });
        }
    }
}

#[tauri::command]
pub async fn kube_namespace_topology(
    scope: Scope,
    profiles: tauri::State<'_, aks::Profiles>,
) -> Result<NamespaceTopology, String> {
    let scope = scope.bind(&profiles)?;
    // Pre-verify kubeconfig fingerprint ONCE before fanning out 9 parallel API calls.
    let fingerprint = scope.tool_config().await?;
    let ns = scope.namespace.clone();
    let ing_path = api_list_path("/apis/networking.k8s.io/v1", &ns, "ingresses?resourceVersion=0");
    let svc_path = api_list_path("/api/v1", &ns, "services?resourceVersion=0");
    let pod_path = api_list_path(
        "/api/v1",
        &ns,
        &format!("pods?limit={}&resourceVersion=0", MAX_PODS + 1),
    );
    let dep_path = api_list_path("/apis/apps/v1", &ns, "deployments?resourceVersion=0");
    let sts_path = api_list_path("/apis/apps/v1", &ns, "statefulsets?resourceVersion=0");
    let ds_path = api_list_path("/apis/apps/v1", &ns, "daemonsets?resourceVersion=0");
    let rs_path = api_list_path("/apis/apps/v1", &ns, "replicasets?resourceVersion=0");
    let ev_path = api_list_path(
        "/api/v1",
        &ns,
        "events?fieldSelector=type%3DWarning&limit=500&resourceVersion=0",
    );
    let np_path = api_list_path(
        "/apis/networking.k8s.io/v1",
        &ns,
        "networkpolicies?limit=100&resourceVersion=0",
    );

    let mut w1 = Vec::new();
    let mut w2 = Vec::new();
    let mut w3 = Vec::new();
    let mut w4 = Vec::new();
    let mut w5 = Vec::new();
    let mut w6 = Vec::new();
    let mut w7 = Vec::new();
    let mut w8 = Vec::new();
    let mut w9 = Vec::new();

    let (
        ingresses,
        services,
        pods,
        deployments,
        statefulsets,
        daemonsets,
        replicasets,
        events,
        network_policies,
    ) = tokio::join!(
        fetch_items_at(&scope, &ing_path, None, fingerprint, "Ingress", &mut w1),
        fetch_items_at(&scope, &svc_path, None, fingerprint, "Service", &mut w2),
        fetch_items_at(&scope, &pod_path, None, fingerprint, "Pod", &mut w3),
        fetch_items_at(&scope, &dep_path, None, fingerprint, "Deployment", &mut w4),
        fetch_items_at(&scope, &sts_path, None, fingerprint, "StatefulSet", &mut w5),
        fetch_items_at(&scope, &ds_path, None, fingerprint, "DaemonSet", &mut w6),
        fetch_items_at(
            &scope,
            &rs_path,
            Some(PARTIAL_OBJECT_METADATA_LIST_ACCEPT),
            fingerprint,
            "ReplicaSet",
            &mut w7
        ),
        fetch_items_at(&scope, &ev_path, None, fingerprint, "Event", &mut w8),
        fetch_items_at(&scope, &np_path, None, fingerprint, "NetworkPolicy", &mut w9),
    );

    let mut warnings = Vec::new();
    warnings.extend(w1);
    warnings.extend(w2);
    warnings.extend(w3);
    warnings.extend(w4);
    warnings.extend(w5);
    warnings.extend(w6);
    warnings.extend(w7);
    warnings.extend(w8);
    warnings.extend(w9);

    let mut topo = build_topology(
        &ns,
        &ingresses,
        &services,
        &pods,
        &deployments,
        &statefulsets,
        &daemonsets,
        &replicasets,
        warnings,
    );
    attach_topology_warnings(&mut topo, &events);
    attach_network_policies(&mut topo, &pods, &network_policies);
    Ok(topo)
}
