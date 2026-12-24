//! End-to-end Ingress (rewrite annotations) -> Service -> EndpointSlice -> Pod route verification.

use super::{
    prepare_exec_ctx, run_kubectl_json, validate_k8s_label, TOOL_ROUTE_CHECK,
};
use crate::mcp::{tools::{DispatchErr, DispatchOk}, ServerShared};
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};

// ── 3. Request Route Check Engine ────────────────────────────────────────────

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RouteRewriteConfig {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rewrite_target: Option<String>,
    pub use_regex: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rewritten_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub backend_protocol: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub upstream_vhost: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub app_root: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub extra_middlewares: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RouteEndpointPod {
    pub address: String,
    pub port: u16,
    pub ready: bool,
    pub serving: bool,
    pub terminating: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pod_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pod_phase: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pod_ready: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pod_restarts: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub waiting_reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub node_name: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RouteServiceHop {
    pub name: String,
    pub namespace: String,
    pub found: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub service_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cluster_ip: Option<String>,
    pub requested_port: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub matched_service_port: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target_port: Option<String>,
    pub selector: BTreeMap<String, String>,
    pub endpoint_source: String,
    pub ready_endpoints: usize,
    pub total_endpoints: usize,
    pub endpoints: Vec<RouteEndpointPod>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MatchedIngressHop {
    pub ingress_name: String,
    pub namespace: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ingress_class: Option<String>,
    pub rule_host: String,
    pub rule_path: String,
    pub path_type: String,
    pub rewrite: RouteRewriteConfig,
    pub service: RouteServiceHop,
    pub status: String,
    pub diagnosis: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RouteCheckReport {
    pub host: String,
    pub path: String,
    pub status: String,
    pub diagnosis: String,
    pub matched_routes: Vec<MatchedIngressHop>,
    pub candidate_rules_on_host: Vec<String>,
}

fn host_matches(rule_host: &str, req_host: &str) -> bool {
    let rh = rule_host.trim().to_ascii_lowercase();
    let qh = req_host.trim().to_ascii_lowercase();
    if rh.is_empty() || rh == "*" {
        return true;
    }
    if qh.is_empty() {
        return true;
    }
    if rh == qh {
        return true;
    }
    if let Some(suffix) = rh.strip_prefix("*.") {
        if let Some(prefix) = qh.strip_suffix(suffix) {
            return prefix.ends_with('.') && prefix.len() > 1 && !prefix[..prefix.len() - 1].contains('.');
        }
    }
    false
}

fn apply_nginx_rewrite(
    rule_path: &str,
    req_path: &str,
    rewrite_target: &str,
    use_regex: bool,
) -> Option<String> {
    if use_regex || rewrite_target.contains('$') {
        if let Ok(re) = regex::Regex::new(&format!("^{rule_path}")) {
            if let Some(caps) = re.captures(req_path) {
                let mut out = rewrite_target.to_string();
                for idx in (1..caps.len()).rev() {
                    let val = caps.get(idx).map(|m| m.as_str()).unwrap_or("");
                    out = out.replace(&format!("${idx}"), val);
                }
                return Some(out);
            }
        }
    }
    Some(rewrite_target.to_string())
}

fn path_matches(
    rule_path: &str,
    path_type: &str,
    req_path: &str,
    use_regex: bool,
) -> Option<(u8, usize)> {
    let rp = if rule_path.is_empty() { "/" } else { rule_path };
    if use_regex || path_type == "ImplementationSpecific" && (rp.contains('(') || rp.contains(".*")) {
        if let Ok(re) = regex::Regex::new(&format!("^{rp}")) {
            if let Some(m) = re.find(req_path) {
                return Some((2, m.end()));
            }
        }
    }
    match path_type {
        "Exact" => (req_path == rp).then_some((3, rp.len())),
        "Prefix" | "ImplementationSpecific" | "" => {
            if rp == "/" {
                return Some((1, 1));
            }
            let trimmed = rp.trim_end_matches('/');
            if req_path == trimmed
                || req_path
                    .strip_prefix(trimmed)
                    .is_some_and(|rest| rest.starts_with('/'))
            {
                Some((2, trimmed.len()))
            } else {
                None
            }
        }
        _ => None,
    }
}

pub(crate) fn trace_ingress_route(
    host_opt: Option<&str>,
    raw_path: &str,
    ingresses_json: &Value,
    services_json: &Value,
    endpointslices_json: &Value,
    endpoints_json: &Value,
    pods_json: &Value,
) -> RouteCheckReport {
    let req_host = host_opt.unwrap_or("").trim().to_string();
    let req_path = if raw_path.trim().starts_with('/') {
        raw_path.trim().to_string()
    } else {
        format!("/{}", raw_path.trim())
    };
    let req_path_no_query = req_path.split('?').next().unwrap_or(&req_path);

    let ingresses = ingresses_json["items"].as_array().cloned().unwrap_or_default();
    let services = services_json["items"].as_array().cloned().unwrap_or_default();
    let epslices = endpointslices_json["items"].as_array().cloned().unwrap_or_default();
    let endpoints = endpoints_json["items"].as_array().cloned().unwrap_or_default();
    let pods = pods_json["items"].as_array().cloned().unwrap_or_default();

    let svc_map: HashMap<(String, String), &Value> = services
        .iter()
        .filter_map(|s| {
            Some((
                (
                    s["metadata"]["namespace"].as_str()?.to_string(),
                    s["metadata"]["name"].as_str()?.to_string(),
                ),
                s,
            ))
        })
        .collect();
    let pod_map: HashMap<(String, String), &Value> = pods
        .iter()
        .filter_map(|p| {
            Some((
                (
                    p["metadata"]["namespace"].as_str()?.to_string(),
                    p["metadata"]["name"].as_str()?.to_string(),
                ),
                p,
            ))
        })
        .collect();

    let mut candidate_rules = Vec::new();
    let mut ranked_matches: Vec<(u8, usize, MatchedIngressHop)> = Vec::new();

    for ing in &ingresses {
        let ing_name = ing["metadata"]["name"].as_str().unwrap_or("").to_string();
        let ing_ns = ing["metadata"]["namespace"]
            .as_str()
            .unwrap_or("default")
            .to_string();
        let anns = &ing["metadata"]["annotations"];
        let ing_class = ing["spec"]["ingressClassName"]
            .as_str()
            .or_else(|| anns["kubernetes.io/ingress.class"].as_str())
            .map(str::to_string);
        let rewrite_target = anns["nginx.ingress.kubernetes.io/rewrite-target"]
            .as_str()
            .map(str::to_string);
        let use_regex = anns["nginx.ingress.kubernetes.io/use-regex"]
            .as_str()
            .is_some_and(|v| v.eq_ignore_ascii_case("true"))
            || rewrite_target.as_deref().is_some_and(|t| t.contains('$'));
        let backend_protocol = anns["nginx.ingress.kubernetes.io/backend-protocol"]
            .as_str()
            .map(str::to_string);
        let upstream_vhost = anns["nginx.ingress.kubernetes.io/upstream-vhost"]
            .as_str()
            .map(str::to_string);
        let app_root = anns["nginx.ingress.kubernetes.io/app-root"]
            .as_str()
            .map(str::to_string);
        let extra_middlewares = anns["traefik.ingress.kubernetes.io/router.middlewares"]
            .as_str()
            .map(str::to_string);

        for rule in ing["spec"]["rules"].as_array().into_iter().flatten() {
            let rule_host = rule["host"].as_str().unwrap_or("");
            if !host_matches(rule_host, &req_host) {
                continue;
            }
            for p in rule["http"]["paths"].as_array().into_iter().flatten() {
                let rule_path = p["path"].as_str().unwrap_or("/");
                let path_type = p["pathType"].as_str().unwrap_or("Prefix");
                let svc_name = p["backend"]["service"]["name"]
                    .as_str()
                    .or_else(|| p["backend"]["serviceName"].as_str())
                    .unwrap_or("")
                    .to_string();
                let req_port_num = p["backend"]["service"]["port"]["number"]
                    .as_u64()
                    .or_else(|| p["backend"]["servicePort"].as_u64());
                let req_port_name = p["backend"]["service"]["port"]["name"]
                    .as_str()
                    .or_else(|| p["backend"]["servicePort"].as_str())
                    .map(str::to_string);
                let requested_port_label = req_port_num
                    .map(|n| n.to_string())
                    .or_else(|| req_port_name.clone())
                    .unwrap_or_else(|| "-".into());

                candidate_rules.push(format!(
                    "{ing_ns}/{ing_name}: {}{} ({path_type}) -> {svc_name}:{requested_port_label}",
                    if rule_host.is_empty() { "*" } else { rule_host },
                    rule_path
                ));

                let Some((priority, match_len)) =
                    path_matches(rule_path, path_type, req_path_no_query, use_regex)
                else {
                    continue;
                };

                let rewritten_path = rewrite_target
                    .as_deref()
                    .and_then(|rt| apply_nginx_rewrite(rule_path, req_path_no_query, rt, use_regex));
                let rewrite = RouteRewriteConfig {
                    rewrite_target: rewrite_target.clone(),
                    use_regex,
                    rewritten_path: rewritten_path.clone(),
                    backend_protocol: backend_protocol.clone(),
                    upstream_vhost: upstream_vhost.clone(),
                    app_root: app_root.clone(),
                    extra_middlewares: extra_middlewares.clone(),
                };

                let svc_hop = build_service_hop(
                    &ing_ns,
                    &svc_name,
                    req_port_num,
                    req_port_name.as_deref(),
                    &svc_map,
                    &epslices,
                    &endpoints,
                    &pod_map,
                );

                let (hop_status, hop_diag) = diagnose_route_hop(&svc_hop, &rewrite);
                ranked_matches.push((
                    priority,
                    match_len,
                    MatchedIngressHop {
                        ingress_name: ing_name.clone(),
                        namespace: ing_ns.clone(),
                        ingress_class: ing_class.clone(),
                        rule_host: if rule_host.is_empty() {
                            "*".into()
                        } else {
                            rule_host.to_string()
                        },
                        rule_path: rule_path.to_string(),
                        path_type: path_type.to_string(),
                        rewrite,
                        service: svc_hop,
                        status: hop_status,
                        diagnosis: hop_diag,
                    },
                ));
            }
        }
    }

    ranked_matches.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.cmp(&a.1)));
    let matched_routes: Vec<MatchedIngressHop> =
        ranked_matches.into_iter().map(|(_, _, h)| h).collect();

    let (status, diagnosis) = if let Some(top) = matched_routes.first() {
        (top.status.clone(), top.diagnosis.clone())
    } else if !candidate_rules.is_empty() {
        (
            "broken".into(),
            format!(
                "域名「{}」存在 Ingress 规则，但无规则匹配路径「{}」（易导致 404），请核对 candidateRulesOnHost。",
                if req_host.is_empty() { "*" } else { &req_host },
                req_path_no_query
            ),
        )
    } else {
        (
            "broken".into(),
            format!(
                "未找到匹配域名「{}」与路径「{}」的 Ingress 规则（易导致 404）。",
                if req_host.is_empty() { "*" } else { &req_host },
                req_path_no_query
            ),
        )
    };

    RouteCheckReport {
        host: if req_host.is_empty() { "*".into() } else { req_host },
        path: req_path,
        status,
        diagnosis,
        matched_routes,
        candidate_rules_on_host: candidate_rules.into_iter().take(20).collect(),
    }
}

#[allow(clippy::too_many_arguments)]
fn build_service_hop(
    ns: &str,
    svc_name: &str,
    req_port_num: Option<u64>,
    req_port_name: Option<&str>,
    svc_map: &HashMap<(String, String), &Value>,
    epslices: &[Value],
    endpoints: &[Value],
    pod_map: &HashMap<(String, String), &Value>,
) -> RouteServiceHop {
    let requested_port = req_port_num
        .map(|n| n.to_string())
        .or_else(|| req_port_name.map(str::to_string))
        .unwrap_or_else(|| "-".into());
    let Some(svc) = svc_map.get(&(ns.to_string(), svc_name.to_string())).copied() else {
        return RouteServiceHop {
            name: svc_name.to_string(),
            namespace: ns.to_string(),
            found: false,
            service_type: None,
            cluster_ip: None,
            requested_port,
            matched_service_port: None,
            target_port: None,
            selector: BTreeMap::new(),
            endpoint_source: "none".into(),
            ready_endpoints: 0,
            total_endpoints: 0,
            endpoints: vec![],
        };
    };

    let service_type = svc["spec"]["type"].as_str().map(str::to_string);
    let cluster_ip = svc["spec"]["clusterIP"].as_str().map(str::to_string);
    let selector: BTreeMap<String, String> = svc["spec"]["selector"]
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string())))
        .collect();

    let svc_ports = svc["spec"]["ports"].as_array().cloned().unwrap_or_default();
    let matched_port_obj = svc_ports.iter().find(|sp| {
        if let Some(num) = req_port_num {
            sp["port"].as_u64() == Some(num)
        } else if let Some(name) = req_port_name {
            sp["name"].as_str() == Some(name)
        } else {
            true
        }
    });
    let matched_service_port = matched_port_obj.and_then(|sp| sp["port"].as_u64()).map(|n| n as u16);
    let matched_port_name = matched_port_obj
        .and_then(|sp| sp["name"].as_str())
        .map(str::to_string);
    let target_port = matched_port_obj.and_then(|sp| {
        sp["targetPort"]
            .as_u64()
            .map(|n| n.to_string())
            .or_else(|| sp["targetPort"].as_str().map(str::to_string))
    });

    // Prefer EndpointSlice (`kubernetes.io/service-name`), fall back to legacy Endpoints.
    let slices: Vec<&Value> = epslices
        .iter()
        .filter(|es| {
            es["metadata"]["namespace"].as_str() == Some(ns)
                && es["metadata"]["labels"]["kubernetes.io/service-name"].as_str()
                    == Some(svc_name)
        })
        .collect();

    let mut ep_pods = Vec::new();
    let endpoint_source = if !slices.is_empty() {
        for es in slices {
            let slice_ports = es["ports"].as_array().cloned().unwrap_or_default();
            let chosen_ep_port = slice_ports
                .iter()
                .find(|p| {
                    matched_port_name
                        .as_deref()
                        .is_some_and(|mn| p["name"].as_str() == Some(mn))
                })
                .or_else(|| slice_ports.first())
                .and_then(|p| p["port"].as_u64())
                .unwrap_or(0) as u16;
            for ep in es["endpoints"].as_array().into_iter().flatten() {
                let ready = ep["conditions"]["ready"].as_bool().unwrap_or(false);
                let serving = ep["conditions"]["serving"].as_bool().unwrap_or(ready);
                let terminating = ep["conditions"]["terminating"].as_bool().unwrap_or(false);
                let pod_name = (ep["targetRef"]["kind"].as_str() == Some("Pod"))
                    .then(|| ep["targetRef"]["name"].as_str().map(str::to_string))
                    .flatten();
                let node_name = ep["nodeName"].as_str().map(str::to_string);
                let addr = ep["addresses"]
                    .as_array()
                    .and_then(|a| a.first())
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                ep_pods.push(enrich_endpoint_pod(
                    ns,
                    addr,
                    chosen_ep_port,
                    ready,
                    serving,
                    terminating,
                    pod_name,
                    node_name,
                    pod_map,
                ));
            }
        }
        "EndpointSlice".to_string()
    } else if let Some(ep_obj) = endpoints.iter().find(|e| {
        e["metadata"]["namespace"].as_str() == Some(ns)
            && e["metadata"]["name"].as_str() == Some(svc_name)
    }) {
        for subset in ep_obj["subsets"].as_array().into_iter().flatten() {
            let sub_ports = subset["ports"].as_array().cloned().unwrap_or_default();
            let port = sub_ports
                .iter()
                .find(|p| {
                    matched_port_name
                        .as_deref()
                        .is_some_and(|mn| p["name"].as_str() == Some(mn))
                })
                .or_else(|| sub_ports.first())
                .and_then(|p| p["port"].as_u64())
                .unwrap_or(0) as u16;
            for (field, is_ready) in [("addresses", true), ("notReadyAddresses", false)] {
                for a in subset[field].as_array().into_iter().flatten() {
                    let ip = a["ip"].as_str().unwrap_or("").to_string();
                    let pod_name = (a["targetRef"]["kind"].as_str() == Some("Pod"))
                        .then(|| a["targetRef"]["name"].as_str().map(str::to_string))
                        .flatten();
                    let node_name = a["nodeName"].as_str().map(str::to_string);
                    ep_pods.push(enrich_endpoint_pod(
                        ns, ip, port, is_ready, is_ready, false, pod_name, node_name, pod_map,
                    ));
                }
            }
        }
        "Endpoints".to_string()
    } else {
        "none".to_string()
    };

    let ready_endpoints = ep_pods.iter().filter(|e| e.ready && !e.terminating).count();
    let total_endpoints = ep_pods.len();

    RouteServiceHop {
        name: svc_name.to_string(),
        namespace: ns.to_string(),
        found: true,
        service_type,
        cluster_ip,
        requested_port,
        matched_service_port,
        target_port,
        selector,
        endpoint_source,
        ready_endpoints,
        total_endpoints,
        endpoints: ep_pods,
    }
}

#[allow(clippy::too_many_arguments)]
fn enrich_endpoint_pod(
    ns: &str,
    address: String,
    port: u16,
    ready: bool,
    serving: bool,
    terminating: bool,
    pod_name: Option<String>,
    node_name: Option<String>,
    pod_map: &HashMap<(String, String), &Value>,
) -> RouteEndpointPod {
    let pod_val = pod_name
        .as_deref()
        .and_then(|pn| pod_map.get(&(ns.to_string(), pn.to_string())).copied());
    let pod_phase = pod_val.and_then(|p| p["status"]["phase"].as_str().map(str::to_string));
    let pod_ready = pod_val.map(|p| {
        p["status"]["conditions"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|c| c["type"].as_str() == Some("Ready") && c["status"].as_str() == Some("True"))
    });
    let pod_restarts = pod_val.map(|p| {
        p["status"]["containerStatuses"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|cs| cs["restartCount"].as_u64())
            .sum()
    });
    let waiting_reason = pod_val.and_then(|p| {
        p["status"]["containerStatuses"]
            .as_array()
            .into_iter()
            .flatten()
            .find_map(|cs| {
                cs["state"]["waiting"]["reason"]
                    .as_str()
                    .or_else(|| cs["state"]["terminated"]["reason"].as_str())
                    .map(str::to_string)
            })
    });
    RouteEndpointPod {
        address,
        port,
        ready,
        serving,
        terminating,
        pod_name,
        pod_phase,
        pod_ready,
        pod_restarts,
        waiting_reason,
        node_name,
    }
}

fn diagnose_route_hop(svc: &RouteServiceHop, rewrite: &RouteRewriteConfig) -> (String, String) {
    let rewrite_note = rewrite
        .rewritten_path
        .as_deref()
        .map(|rp| format!("（路径重写后发往上游：{rp}）"))
        .unwrap_or_default();

    if !svc.found {
        return (
            "broken".into(),
            format!("目标 Service「{}/{}」不存在（会导致 503/502）{rewrite_note}", svc.namespace, svc.name),
        );
    }
    if svc.matched_service_port.is_none() {
        return (
            "broken".into(),
            format!(
                "Ingress 指向端口「{}」，但 Service「{}」未定义该端口（会导致 502/503）{rewrite_note}",
                svc.requested_port, svc.name
            ),
        );
    }
    if svc.total_endpoints == 0 {
        return (
            "broken".into(),
            format!(
                "Service「{}」无任何后端 Endpoint（请检查 Selector 与 Pod 标签匹配；会导致 503/502）{rewrite_note}",
                svc.name
            ),
        );
    }
    if svc.ready_endpoints == 0 {
        let reasons: Vec<String> = svc
            .endpoints
            .iter()
            .filter_map(|e| {
                e.waiting_reason
                    .as_ref()
                    .map(|r| format!("{}={r}", e.pod_name.as_deref().unwrap_or(&e.address)))
            })
            .take(3)
            .collect();
        let detail = if reasons.is_empty() {
            "所有后端 Pod 均未 Ready".into()
        } else {
            reasons.join(", ")
        };
        return (
            "broken".into(),
            format!(
                "Service「{}」有 {} 个后端但 0 个 Ready（{}；会导致 502/503）{rewrite_note}",
                svc.name, svc.total_endpoints, detail
            ),
        );
    }
    if svc.ready_endpoints < svc.total_endpoints {
        return (
            "degraded".into(),
            format!(
                "路由可达 Service「{}」（{}/{} 后端 Ready，targetPort={}）{rewrite_note}",
                svc.name,
                svc.ready_endpoints,
                svc.total_endpoints,
                svc.target_port.as_deref().unwrap_or("-")
            ),
        );
    }
    (
        "healthy".into(),
        format!(
            "路由健康：命中 Service「{}」端口 {} → targetPort={}，{}/{} 后端 Pod Ready{rewrite_note}",
            svc.name,
            svc.matched_service_port.unwrap_or(0),
            svc.target_port.as_deref().unwrap_or("-"),
            svc.ready_endpoints,
            svc.total_endpoints
        ),
    )
}


pub(super) async fn dispatch_route_check(
    shared: &ServerShared,
    args: &Value,
) -> Result<DispatchOk, DispatchErr> {
    let exec_ctx = prepare_exec_ctx(shared, args, TOOL_ROUTE_CHECK).await?;
    let path = args
        .get("path")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| ("kube".into(), TOOL_ROUTE_CHECK.into(), true, "缺少参数 path".into()))?;
    let host = args
        .get("host")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let ns_opt = match args
        .get("namespace")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(n) => Some(validate_k8s_label(n, "namespace").map_err(|e| ("kube".into(), TOOL_ROUTE_CHECK.into(), true, e))?),
        None => None,
    };

    let scope_flags = |resource: &str| -> Vec<String> {
        let mut a = vec!["get".into(), resource.into(), "-o".into(), "json".into()];
        if let Some(ref ns) = ns_opt {
            a.extend(["-n".into(), ns.clone()]);
        } else {
            a.push("-A".into());
        }
        a
    };

    let ing_args = scope_flags("ingresses.networking.k8s.io");
    let svc_args = scope_flags("services");
    let es_args = scope_flags("endpointslices.discovery.k8s.io");
    let ep_args = scope_flags("endpoints");
    let pod_args = scope_flags("pods");

    let (ing_res, svc_res, es_res, ep_res, pod_res) = tokio::join!(
        run_kubectl_json(shared, &exec_ctx, &ing_args, 20),
        run_kubectl_json(shared, &exec_ctx, &svc_args, 20),
        run_kubectl_json(shared, &exec_ctx, &es_args, 20),
        run_kubectl_json(shared, &exec_ctx, &ep_args, 15),
        run_kubectl_json(shared, &exec_ctx, &pod_args, 20),
    );

    let ing_json = ing_res.map_err(|e| (exec_ctx.target.context.clone(), TOOL_ROUTE_CHECK.into(), false, e))?;
    let svc_json = svc_res.unwrap_or_else(|_| json!({ "items": [] }));
    let es_json = es_res.unwrap_or_else(|_| json!({ "items": [] }));
    let ep_json = ep_res.unwrap_or_else(|_| json!({ "items": [] }));
    let pod_json = pod_res.unwrap_or_else(|_| json!({ "items": [] }));

    let report = trace_ingress_route(host, path, &ing_json, &svc_json, &es_json, &ep_json, &pod_json);

    let payload = json!({
        "cluster": exec_ctx.target.echo_json(),
        "namespace": ns_opt.clone().unwrap_or_else(|| "* (all namespaces)".into()),
        "host": report.host,
        "path": report.path,
        "status": report.status,
        "diagnosis": report.diagnosis,
        "matchedRoutes": report.matched_routes,
        "candidateRulesOnHost": report.candidate_rules_on_host,
    });
    let audit = format!(
        "kube:route_check · {} / {} {}{}",
        exec_ctx.target.context,
        ns_opt.as_deref().unwrap_or("*"),
        host.unwrap_or("*"),
        path
    );
    Ok((
        exec_ctx.target.context,
        audit,
        serde_json::to_string_pretty(&payload).unwrap_or_default(),
    ))
}
