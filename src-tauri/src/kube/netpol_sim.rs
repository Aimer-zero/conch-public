//! Pure-Rust Kubernetes NetworkPolicy Connectivity Simulator.
//!
//! Offline evaluation of official Kubernetes `networking.k8s.io/v1` NetworkPolicy semantics
//! (Egress isolation on source Pod + Ingress isolation on destination Pod, full LabelSelector
//! `matchLabels`/`matchExpressions`, `namespaceSelector`, IPv4 `ipBlock` CIDR + `except`,
//! `port`/`endPort` ranges, and named container ports) with auto-generated minimal allow YAML.

use super::{aks, json, text, Scope};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{BTreeMap, HashMap},
    net::Ipv4Addr,
};
use tauri::State;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct NetPolSimPodItem {
    pub name: String,
    pub namespace: String,
    pub ip: String,
    pub labels: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct NetPolSimRequest {
    /// `"pod" | "cidr"`
    pub source_kind: String,
    #[serde(default)]
    pub source_namespace: Option<String>,
    #[serde(default)]
    pub source_pod: Option<String>,
    #[serde(default)]
    pub source_ip: Option<String>,
    pub dest_namespace: String,
    pub dest_pod: String,
    pub port: u16,
    /// `"TCP" | "UDP" | "SCTP"`
    pub protocol: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct NetPolSimMatchedPolicy {
    pub name: String,
    pub namespace: String,
    /// `"egress" | "ingress"`
    pub direction: String,
    /// `"allow" | "deny"`
    pub effect: String,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct NetPolSimResult {
    /// `"ALLOW" | "DENY_EGRESS" | "DENY_INGRESS" | "DENY_BOTH"`
    pub verdict: String,
    pub egress_allowed: bool,
    pub ingress_allowed: bool,
    pub egress_isolated: bool,
    pub ingress_isolated: bool,
    pub summary: String,
    pub policies: Vec<NetPolSimMatchedPolicy>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub suggested_allow_yaml: Option<String>,
}

fn value_labels(val: &Value) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    if let Some(obj) = val["metadata"]["labels"].as_object() {
        for (k, v) in obj {
            if let Some(s) = v.as_str() {
                map.insert(k.clone(), s.to_string());
            }
        }
    }
    map
}

pub fn matches_label_selector(selector: &Value, labels: &BTreeMap<String, String>) -> bool {
    if selector.is_null() {
        return true;
    }
    let Some(obj) = selector.as_object() else {
        return false;
    };
    if obj.is_empty() {
        return true;
    }
    if let Some(ml) = obj.get("matchLabels").and_then(Value::as_object) {
        for (k, v) in ml {
            let Some(expected) = v.as_str() else {
                return false;
            };
            if labels.get(k).map(String::as_str) != Some(expected) {
                return false;
            }
        }
    }
    if let Some(exprs) = obj.get("matchExpressions").and_then(Value::as_array) {
        for expr in exprs {
            let key = text(&expr["key"]);
            let op = text(&expr["operator"]);
            let vals: Vec<&str> = expr["values"]
                .as_array()
                .map(|arr| arr.iter().filter_map(Value::as_str).collect())
                .unwrap_or_default();
            let actual = labels.get(key).map(String::as_str);
            let ok = match op {
                "In" => actual.is_some_and(|a| vals.contains(&a)),
                "NotIn" => actual.is_none_or(|a| !vals.contains(&a)),
                "Exists" => actual.is_some(),
                "DoesNotExist" => actual.is_none(),
                _ => false,
            };
            if !ok {
                return false;
            }
        }
    }
    true
}

pub fn ip_in_cidr(ip: Ipv4Addr, cidr: &str) -> bool {
    let trimmed = cidr.trim();
    let (net_str, prefix_len) = match trimmed.split_once('/') {
        Some((n, p)) => match p.parse::<u32>() {
            Ok(len) if len <= 32 => (n, len),
            _ => return false,
        },
        None => (trimmed, 32),
    };
    let Ok(net_ip) = net_str.parse::<Ipv4Addr>() else {
        return false;
    };
    if prefix_len == 0 {
        return true;
    }
    let mask = u32::MAX.checked_shl(32 - prefix_len).unwrap_or(0);
    (u32::from(ip) & mask) == (u32::from(net_ip) & mask)
}

fn matches_ip_block(ip_block: &Value, peer_ip: Option<Ipv4Addr>) -> bool {
    let Some(ip) = peer_ip else {
        return false;
    };
    let cidr = text(&ip_block["cidr"]);
    if cidr.is_empty() || !ip_in_cidr(ip, cidr) {
        return false;
    }
    if let Some(excepts) = ip_block["except"].as_array() {
        for ex in excepts {
            if let Some(ex_cidr) = ex.as_str() {
                if ip_in_cidr(ip, ex_cidr) {
                    return false;
                }
            }
        }
    }
    true
}

fn pod_named_ports(pod: &Value) -> HashMap<String, (u16, String)> {
    let mut map = HashMap::new();
    if let Some(containers) = pod["spec"]["containers"].as_array() {
        for c in containers {
            if let Some(ports) = c["ports"].as_array() {
                for p in ports {
                    let pname = text(&p["name"]);
                    let num = p["containerPort"].as_u64().unwrap_or(0);
                    let proto = {
                        let raw = text(&p["protocol"]);
                        if raw.is_empty() { "TCP" } else { raw }
                    };
                    if !pname.is_empty() && num > 0 && num <= 65535 {
                        map.insert(pname.to_string(), (num as u16, proto.to_ascii_uppercase()));
                    }
                }
            }
        }
    }
    map
}

fn matches_ports(
    rule_ports: Option<&Vec<Value>>,
    target_port: u16,
    target_proto: &str,
    dest_named_ports: &HashMap<String, (u16, String)>,
) -> bool {
    let Some(ports) = rule_ports else {
        return true;
    };
    if ports.is_empty() {
        return true;
    }
    let wanted_proto = target_proto.to_ascii_uppercase();
    for entry in ports {
        let proto = {
            let p = text(&entry["protocol"]);
            if p.is_empty() { "TCP" } else { p }
        }
        .to_ascii_uppercase();
        if proto != wanted_proto {
            continue;
        }
        let port_val = &entry["port"];
        if port_val.is_null() {
            return true;
        }
        if let Some(p_num) = port_val.as_u64() {
            let start = p_num as u16;
            let end = entry["endPort"].as_u64().map(|e| e as u16).unwrap_or(start);
            if target_port >= start && target_port <= end {
                return true;
            }
        } else if let Some(p_name) = port_val.as_str() {
            if let Some((resolved_port, resolved_proto)) = dest_named_ports.get(p_name) {
                if *resolved_port == target_port && *resolved_proto == wanted_proto {
                    return true;
                }
            }
        }
    }
    false
}

struct PeerContext<'a> {
    is_pod: bool,
    namespace: &'a str,
    pod_labels: &'a BTreeMap<String, String>,
    ns_labels: &'a BTreeMap<String, String>,
    ip: Option<Ipv4Addr>,
}

fn matches_peers(peers: Option<&Vec<Value>>, policy_ns: &str, peer: &PeerContext<'_>) -> bool {
    let Some(list) = peers else {
        return true;
    };
    if list.is_empty() {
        return true;
    }
    for item in list {
        if item["ipBlock"].is_object() {
            if matches_ip_block(&item["ipBlock"], peer.ip) {
                return true;
            }
            continue;
        }
        if !peer.is_pod {
            continue;
        }
        let has_pod_sel = item["podSelector"].is_object();
        let has_ns_sel = item["namespaceSelector"].is_object();
        if !has_pod_sel && !has_ns_sel {
            return true;
        }
        let ns_ok = if has_ns_sel {
            matches_label_selector(&item["namespaceSelector"], peer.ns_labels)
        } else {
            peer.namespace == policy_ns
        };
        let pod_ok = if has_pod_sel {
            matches_label_selector(&item["podSelector"], peer.pod_labels)
        } else {
            true
        };
        if ns_ok && pod_ok {
            return true;
        }
    }
    false
}

fn policy_applies_to_direction(policy: &Value, direction: &str) -> bool {
    if let Some(types) = policy["spec"]["policyTypes"].as_array() {
        return types
            .iter()
            .filter_map(Value::as_str)
            .any(|t| t.eq_ignore_ascii_case(direction));
    }
    if direction.eq_ignore_ascii_case("Ingress") {
        true
    } else {
        policy["spec"]["egress"].is_array()
    }
}

fn build_suggested_allow_yaml(
    req: &NetPolSimRequest,
    dest_labels: &BTreeMap<String, String>,
    src_labels: &BTreeMap<String, String>,
    src_ns: &str,
) -> String {
    let mut lines = vec![
        "apiVersion: networking.k8s.io/v1".to_string(),
        "kind: NetworkPolicy".to_string(),
        "metadata:".to_string(),
        format!("  name: allow-to-{}-{}", req.dest_pod, req.port),
        format!("  namespace: {}", req.dest_namespace),
        "spec:".to_string(),
        "  podSelector:".to_string(),
    ];
    if dest_labels.is_empty() {
        lines.push("    matchLabels: {}".into());
    } else {
        lines.push("    matchLabels:".into());
        for (k, v) in dest_labels.iter().take(3) {
            lines.push(format!("      {k}: \"{v}\""));
        }
    }
    lines.push("  policyTypes:".into());
    lines.push("    - Ingress".into());
    lines.push("  ingress:".into());
    lines.push("    - from:".into());
    if req.source_kind == "cidr" {
        let ip = req.source_ip.as_deref().unwrap_or("0.0.0.0/0").trim();
        let cidr = if ip.contains('/') { ip.to_string() } else { format!("{ip}/32") };
        lines.push("        - ipBlock:".into());
        lines.push(format!("            cidr: {cidr}"));
    } else if src_ns != req.dest_namespace && !src_ns.is_empty() {
        lines.push("        - namespaceSelector:".into());
        lines.push("            matchLabels:".into());
        lines.push(format!("              kubernetes.io/metadata.name: \"{src_ns}\""));
        if !src_labels.is_empty() {
            lines.push("          podSelector:".into());
            lines.push("            matchLabels:".into());
            for (k, v) in src_labels.iter().take(2) {
                lines.push(format!("              {k}: \"{v}\""));
            }
        }
    } else {
        lines.push("        - podSelector:".into());
        if src_labels.is_empty() {
            lines.push("            matchLabels: {}".into());
        } else {
            lines.push("            matchLabels:".into());
            for (k, v) in src_labels.iter().take(2) {
                lines.push(format!("              {k}: \"{v}\""));
            }
        }
    }
    lines.push("      ports:".into());
    lines.push(format!("        - protocol: {}", req.protocol.to_ascii_uppercase()));
    lines.push(format!("          port: {}", req.port));
    lines.join("\n")
}

/// Pure offline NetworkPolicy connectivity evaluator.
pub fn evaluate_network_policies(
    req: &NetPolSimRequest,
    source_pod_obj: Option<&Value>,
    dest_pod_obj: &Value,
    ns_labels_map: &HashMap<String, BTreeMap<String, String>>,
    policies: &[Value],
) -> NetPolSimResult {
    let dest_labels = value_labels(dest_pod_obj);
    let dest_ns_labels = ns_labels_map
        .get(&req.dest_namespace)
        .cloned()
        .unwrap_or_default();
    let dest_ip = text(&dest_pod_obj["status"]["podIP"]).parse::<Ipv4Addr>().ok();
    let dest_named_ports = pod_named_ports(dest_pod_obj);

    let (src_is_pod, src_ns, src_labels, src_ns_labels, src_ip) = if req.source_kind == "cidr" {
        let raw_ip = req.source_ip.as_deref().unwrap_or("").trim();
        let ip_part = raw_ip.split('/').next().unwrap_or(raw_ip);
        (
            false,
            String::new(),
            BTreeMap::new(),
            BTreeMap::new(),
            ip_part.parse::<Ipv4Addr>().ok(),
        )
    } else if let Some(sp) = source_pod_obj {
        let s_ns = req
            .source_namespace
            .clone()
            .unwrap_or_else(|| text(&sp["metadata"]["namespace"]).to_string());
        let s_ns_lbl = ns_labels_map.get(&s_ns).cloned().unwrap_or_default();
        let s_ip = text(&sp["status"]["podIP"]).parse::<Ipv4Addr>().ok();
        (true, s_ns, value_labels(sp), s_ns_lbl, s_ip)
    } else {
        (false, String::new(), BTreeMap::new(), BTreeMap::new(), None)
    };

    let mut matched_policies: Vec<NetPolSimMatchedPolicy> = Vec::new();

    // 1. Evaluate Egress on Source Pod (skipped when source is external CIDR)
    let mut egress_isolated = false;
    let mut egress_allowed_by_any = false;
    if src_is_pod {
        let dest_peer = PeerContext {
            is_pod: true,
            namespace: &req.dest_namespace,
            pod_labels: &dest_labels,
            ns_labels: &dest_ns_labels,
            ip: dest_ip,
        };
        for pol in policies {
            let pol_ns = text(&pol["metadata"]["namespace"]);
            let pol_name = text(&pol["metadata"]["name"]);
            if pol_ns != src_ns || !policy_applies_to_direction(pol, "Egress") {
                continue;
            }
            if !matches_label_selector(&pol["spec"]["podSelector"], &src_labels) {
                continue;
            }
            egress_isolated = true;
            let rules = pol["spec"]["egress"].as_array();
            let mut pol_allows = false;
            if let Some(rule_list) = rules {
                for rule in rule_list {
                    let to_ok = matches_peers(rule["to"].as_array(), pol_ns, &dest_peer);
                    let port_ok = matches_ports(
                        rule["ports"].as_array(),
                        req.port,
                        &req.protocol,
                        &dest_named_ports,
                    );
                    if to_ok && port_ok {
                        pol_allows = true;
                        break;
                    }
                }
            }
            if pol_allows {
                egress_allowed_by_any = true;
            }
            matched_policies.push(NetPolSimMatchedPolicy {
                name: pol_name.to_string(),
                namespace: pol_ns.to_string(),
                direction: "egress".into(),
                effect: if pol_allows { "allow" } else { "deny" }.into(),
                reason: if pol_allows {
                    format!("Allows egress to {}/{} on {}/{}", req.dest_namespace, req.dest_pod, req.port, req.protocol)
                } else {
                    format!("Isolates source Pod `{}` egress and has no matching rule for port {}/{}", req.source_pod.as_deref().unwrap_or(""), req.port, req.protocol)
                },
            });
        }
    }
    let egress_allowed = !egress_isolated || egress_allowed_by_any;

    // 2. Evaluate Ingress on Destination Pod
    let mut ingress_isolated = false;
    let mut ingress_allowed_by_any = false;
    let src_peer = PeerContext {
        is_pod: src_is_pod,
        namespace: &src_ns,
        pod_labels: &src_labels,
        ns_labels: &src_ns_labels,
        ip: src_ip,
    };
    for pol in policies {
        let pol_ns = text(&pol["metadata"]["namespace"]);
        let pol_name = text(&pol["metadata"]["name"]);
        if pol_ns != req.dest_namespace || !policy_applies_to_direction(pol, "Ingress") {
            continue;
        }
        if !matches_label_selector(&pol["spec"]["podSelector"], &dest_labels) {
            continue;
        }
        ingress_isolated = true;
        let rules = pol["spec"]["ingress"].as_array();
        let mut pol_allows = false;
        if let Some(rule_list) = rules {
            for rule in rule_list {
                let from_ok = matches_peers(rule["from"].as_array(), pol_ns, &src_peer);
                let port_ok = matches_ports(
                    rule["ports"].as_array(),
                    req.port,
                    &req.protocol,
                    &dest_named_ports,
                );
                if from_ok && port_ok {
                    pol_allows = true;
                    break;
                }
            }
        }
        if pol_allows {
            ingress_allowed_by_any = true;
        }
        matched_policies.push(NetPolSimMatchedPolicy {
            name: pol_name.to_string(),
            namespace: pol_ns.to_string(),
            direction: "ingress".into(),
            effect: if pol_allows { "allow" } else { "deny" }.into(),
            reason: if pol_allows {
                format!("Allows ingress from source to {}/{} on {}/{}", req.dest_namespace, req.dest_pod, req.port, req.protocol)
            } else {
                format!("Isolates destination Pod `{}` ingress and denies this source or port {}/{}", req.dest_pod, req.port, req.protocol)
            },
        });
    }
    let ingress_allowed = !ingress_isolated || ingress_allowed_by_any;

    let (verdict, summary) = match (egress_allowed, ingress_allowed) {
        (true, true) => (
            "ALLOW".to_string(),
            format!(
                "Traffic allowed to {}/{} on {}/{}",
                req.dest_namespace, req.dest_pod, req.port, req.protocol
            ),
        ),
        (false, true) => (
            "DENY_EGRESS".to_string(),
            format!(
                "Blocked by source Egress NetworkPolicy before leaving {}",
                req.source_pod.as_deref().unwrap_or("source")
            ),
        ),
        (true, false) => (
            "DENY_INGRESS".to_string(),
            format!(
                "Blocked by destination Ingress NetworkPolicy on {}/{}",
                req.dest_namespace, req.dest_pod
            ),
        ),
        (false, false) => (
            "DENY_BOTH".to_string(),
            "Blocked by both source Egress and destination Ingress NetworkPolicies".into(),
        ),
    };

    let suggested_allow_yaml = if verdict != "ALLOW" {
        Some(build_suggested_allow_yaml(req, &dest_labels, &src_labels, &src_ns))
    } else {
        None
    };

    NetPolSimResult {
        verdict,
        egress_allowed,
        ingress_allowed,
        egress_isolated,
        ingress_isolated,
        summary,
        policies: matched_policies,
        suggested_allow_yaml,
    }
}

#[tauri::command]
pub async fn kube_netpol_sim_list_pods(
    scope: Scope,
    profiles: State<'_, aks::Profiles>,
) -> Result<Vec<NetPolSimPodItem>, String> {
    let scope = scope.bind(&profiles)?;
    let path = scope.collection_path("/api/v1", "pods")?;
    let doc = scope.list_pages(&format!("{path}?limit=300")).await?;
    let mut out = Vec::new();
    if let Some(items) = doc["items"].as_array() {
        for pod in items.iter().take(300) {
            let name = text(&pod["metadata"]["name"]);
            let namespace = text(&pod["metadata"]["namespace"]);
            if name.is_empty() || namespace.is_empty() {
                continue;
            }
            out.push(NetPolSimPodItem {
                name: name.to_string(),
                namespace: namespace.to_string(),
                ip: text(&pod["status"]["podIP"]).to_string(),
                labels: value_labels(pod),
            });
        }
    }
    out.sort_by(|a, b| a.namespace.cmp(&b.namespace).then_with(|| a.name.cmp(&b.name)));
    Ok(out)
}

#[tauri::command]
pub async fn kube_netpol_simulate(
    scope: Scope,
    request: NetPolSimRequest,
    profiles: State<'_, aks::Profiles>,
) -> Result<NetPolSimResult, String> {
    if request.port == 0 {
        return Err("目标端口必须为 1-65535 之间的整数。".into());
    }
    let scope = scope.bind(&profiles)?;

    let dest_path = format!(
        "/api/v1/namespaces/{}/pods/{}",
        request.dest_namespace, request.dest_pod
    );
    let dest_pod_obj = json(&scope.get_api(&dest_path, 4 * 1024 * 1024).await?)?;

    let src_pod_obj = if request.source_kind == "pod" {
        let s_ns = request.source_namespace.as_deref().unwrap_or(&request.dest_namespace);
        let s_pod = request.source_pod.as_deref().ok_or("请选择源 Pod。")?;
        let src_path = format!("/api/v1/namespaces/{s_ns}/pods/{s_pod}");
        Some(json(&scope.get_api(&src_path, 4 * 1024 * 1024).await?)?)
    } else {
        None
    };

    // Fetch namespaces (for namespaceSelector evaluation) + all NetworkPolicies in involved namespaces
    let mut ns_labels_map: HashMap<String, BTreeMap<String, String>> = HashMap::new();
    if let Ok(ns_doc) = scope.list_pages("/api/v1/namespaces?limit=300").await {
        if let Some(items) = ns_doc["items"].as_array() {
            for ns_obj in items {
                let n = text(&ns_obj["metadata"]["name"]);
                if !n.is_empty() {
                    let mut lbls = value_labels(ns_obj);
                    lbls.entry("kubernetes.io/metadata.name".into())
                        .or_insert_with(|| n.to_string());
                    ns_labels_map.insert(n.to_string(), lbls);
                }
            }
        }
    }

    let mut involved_ns = vec![request.dest_namespace.clone()];
    if let Some(s_ns) = request.source_namespace.as_ref() {
        if !s_ns.is_empty() && !involved_ns.contains(s_ns) {
            involved_ns.push(s_ns.clone());
        }
    }
    let mut policies = Vec::new();
    for ns in involved_ns {
        let np_path = format!("/apis/networking.k8s.io/v1/namespaces/{ns}/networkpolicies?limit=200");
        if let Ok(doc) = scope.list_pages(&np_path).await {
            if let Some(items) = doc["items"].as_array() {
                policies.extend(items.iter().cloned());
            }
        }
    }

    Ok(evaluate_network_policies(
        &request,
        src_pod_obj.as_ref(),
        &dest_pod_obj,
        &ns_labels_map,
        &policies,
    ))
}
