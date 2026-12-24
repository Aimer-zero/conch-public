use super::*;

impl ToolExecutor {
    pub(super) async fn tool_kube_readonly(&self, args: &Value) -> Result<String, String> {
        validate_kube_args_no_secrets(args)?;

        let action = args
            .get("action")
            .and_then(Value::as_str)
            .map(str::trim)
            .ok_or_else(|| {
                "missing required 'action' (contexts|namespaces|nodes|pods|deployments|services|events|logs|describe|top_nodes|top_pods|get)".to_string()
            })?;

        let namespace = args
            .get("namespace")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let all_namespaces = args
            .get("all_namespaces")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let context = args
            .get("context")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());

        let mut base_argv: Vec<String> = Vec::new();
        if let Some(ctx) = context {
            base_argv.push("--context".into());
            base_argv.push(require_safe_kube_ident(Some(ctx), "context")?);
        }

        let push_ns = |argv: &mut Vec<String>| -> Result<(), String> {
            if all_namespaces {
                argv.push("-A".into());
            } else if let Some(ns) = namespace {
                argv.push("-n".into());
                argv.push(require_safe_kube_ident(Some(ns), "namespace")?);
            }
            Ok(())
        };

        match action {
            "contexts" => {
                let mut argv = base_argv;
                argv.extend(["config".into(), "get-contexts".into()]);
                let refs: Vec<&str> = argv.iter().map(String::as_str).collect();
                run_cmd_bounded("kubectl", &refs, DEFAULT_TOOL_TIMEOUT, None, &[]).await
            }
            "namespaces" | "nodes" | "pods" | "deployments" | "services" | "events" => {
                let mut argv = base_argv;
                if matches!(action, "pods" | "deployments" | "services" | "events") {
                    push_ns(&mut argv)?;
                }
                argv.extend(["get".into(), action.into(), "-o".into(), "json".into()]);
                if action == "events" {
                    argv.push("--sort-by=.lastTimestamp".into());
                }
                let refs: Vec<&str> = argv.iter().map(String::as_str).collect();
                let raw =
                    run_cmd_bounded("kubectl", &refs, DEFAULT_TOOL_TIMEOUT, None, &[]).await?;
                Ok(compact_kube_list_json(action, &raw).unwrap_or(raw))
            }
            "top_nodes" => {
                let mut argv = base_argv;
                argv.extend(["top".into(), "nodes".into()]);
                let refs: Vec<&str> = argv.iter().map(String::as_str).collect();
                run_cmd_bounded("kubectl", &refs, DEFAULT_TOOL_TIMEOUT, None, &[]).await
            }
            "top_pods" => {
                let mut argv = base_argv;
                push_ns(&mut argv)?;
                argv.extend(["top".into(), "pods".into()]);
                let refs: Vec<&str> = argv.iter().map(String::as_str).collect();
                run_cmd_bounded("kubectl", &refs, DEFAULT_TOOL_TIMEOUT, None, &[]).await
            }
            "get" | "describe" => {
                let mut argv = base_argv;
                push_ns(&mut argv)?;
                let resource = require_safe_kube_ident(
                    args.get("resource").and_then(Value::as_str),
                    "resource",
                )?;
                argv.push(action.to_string());
                argv.push(resource);
                if let Some(name) = args
                    .get("name")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    argv.push(require_safe_kube_ident(Some(name), "name")?);
                }
                if action == "get" {
                    argv.push("-o".into());
                    argv.push("wide".into());
                }
                let refs: Vec<&str> = argv.iter().map(String::as_str).collect();
                run_cmd_bounded("kubectl", &refs, DEFAULT_TOOL_TIMEOUT, None, &[]).await
            }
            "logs" => {
                let mut argv = base_argv;
                if let Some(ns) = namespace {
                    argv.push("-n".into());
                    argv.push(require_safe_kube_ident(Some(ns), "namespace")?);
                }
                let pod = require_safe_kube_ident(
                    args.get("resource")
                        .or_else(|| args.get("name"))
                        .or_else(|| args.get("pod"))
                        .and_then(Value::as_str),
                    "resource",
                )?;
                let tail = args
                    .get("tail")
                    .and_then(Value::as_u64)
                    .unwrap_or(100)
                    .clamp(1, MAX_TAIL_LINES as u64);
                argv.extend(["logs".into(), pod, format!("--tail={tail}")]);
                if args
                    .get("previous")
                    .and_then(Value::as_bool)
                    .unwrap_or(false)
                {
                    argv.push("--previous".into());
                }
                if let Some(container) = args
                    .get("container")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    argv.push("-c".into());
                    argv.push(require_safe_kube_ident(Some(container), "container")?);
                }
                let refs: Vec<&str> = argv.iter().map(String::as_str).collect();
                run_cmd_bounded("kubectl", &refs, DEFAULT_TOOL_TIMEOUT, None, &[]).await
            }
            other => Err(format!(
                "forbidden kubectl action '{other}': allowed contexts, namespaces, nodes, pods, deployments, services, events, logs, describe, top_nodes, top_pods, get"
            )),
        }
    }
}

/// Validate that NO argument to `probe_kube_readonly` references Kubernetes Secrets or unsafe chars.
pub fn validate_kube_args_no_secrets(args: &Value) -> Result<(), String> {
    for field in [
        "action",
        "resource",
        "name",
        "pod",
        "namespace",
        "container",
        "context",
    ] {
        if let Some(raw) = args.get(field).and_then(Value::as_str) {
            if is_kube_secret_resource(raw) {
                return Err(
                    "access denied: reading Kubernetes Secret resources is explicitly forbidden"
                        .to_string(),
                );
            }
            if raw.contains("..") {
                return Err(format!("invalid path traversal in '{field}'"));
            }
        }
    }
    Ok(())
}

/// Extract compact, safe structured status JSON from a raw `kubectl get <kind> -o json` response.
pub fn compact_kube_list_json(kind: &str, raw: &str) -> Result<String, String> {
    let val: Value =
        serde_json::from_str(raw).map_err(|e| format!("failed to parse kubectl JSON: {e}"))?;
    let items = val
        .get("items")
        .and_then(Value::as_array)
        .ok_or_else(|| "kubectl JSON missing items array".to_string())?;

    let mut out = Vec::new();
    for item in items.iter().take(150) {
        let item_kind = item.get("kind").and_then(Value::as_str).unwrap_or("");
        if item_kind.eq_ignore_ascii_case("secret") {
            continue;
        }
        let meta = item.get("metadata");
        let name = meta
            .and_then(|m| m.get("name"))
            .and_then(Value::as_str)
            .unwrap_or("");
        let ns = meta
            .and_then(|m| m.get("namespace"))
            .and_then(Value::as_str)
            .unwrap_or("");
        let created = meta
            .and_then(|m| m.get("creationTimestamp"))
            .and_then(Value::as_str)
            .unwrap_or("");

        match kind {
            "pods" => {
                let status = item.get("status");
                let spec = item.get("spec");
                let phase = status
                    .and_then(|s| s.get("phase"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let pod_ip = status
                    .and_then(|s| s.get("podIP"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let node = spec
                    .and_then(|s| s.get("nodeName"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let cs = status
                    .and_then(|s| s.get("containerStatuses"))
                    .and_then(Value::as_array);
                let total_c = cs.map(|a| a.len()).unwrap_or(0);
                let mut ready_c = 0usize;
                let mut restarts = 0u64;
                if let Some(arr) = cs {
                    for c in arr {
                        if c.get("ready").and_then(Value::as_bool) == Some(true) {
                            ready_c += 1;
                        }
                        restarts += c.get("restartCount").and_then(Value::as_u64).unwrap_or(0);
                    }
                }
                out.push(json!({
                    "name": name,
                    "namespace": ns,
                    "phase": phase,
                    "ready": format!("{ready_c}/{total_c}"),
                    "restarts": restarts,
                    "node": node,
                    "pod_ip": pod_ip,
                    "created": created,
                }));
            }
            "nodes" => {
                let status = item.get("status");
                let ready = status
                    .and_then(|s| s.get("conditions"))
                    .and_then(Value::as_array)
                    .and_then(|arr| {
                        arr.iter()
                            .find(|c| c.get("type").and_then(Value::as_str) == Some("Ready"))
                    })
                    .and_then(|c| c.get("status"))
                    .and_then(Value::as_str)
                    .unwrap_or("Unknown");
                let version = status
                    .and_then(|s| s.get("nodeInfo"))
                    .and_then(|n| n.get("kubeletVersion"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let internal_ip = status
                    .and_then(|s| s.get("addresses"))
                    .and_then(Value::as_array)
                    .and_then(|arr| {
                        arr.iter()
                            .find(|a| a.get("type").and_then(Value::as_str) == Some("InternalIP"))
                    })
                    .and_then(|a| a.get("address"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let alloc = status.and_then(|s| s.get("allocatable"));
                out.push(json!({
                    "name": name,
                    "ready": ready == "True",
                    "version": version,
                    "internal_ip": internal_ip,
                    "cpu": alloc.and_then(|a| a.get("cpu")).and_then(Value::as_str).unwrap_or(""),
                    "memory": alloc.and_then(|a| a.get("memory")).and_then(Value::as_str).unwrap_or(""),
                    "created": created,
                }));
            }
            "deployments" => {
                let spec = item.get("spec");
                let status = item.get("status");
                out.push(json!({
                    "name": name,
                    "namespace": ns,
                    "replicas": spec.and_then(|s| s.get("replicas")).and_then(Value::as_u64).unwrap_or(0),
                    "ready_replicas": status.and_then(|s| s.get("readyReplicas")).and_then(Value::as_u64).unwrap_or(0),
                    "available_replicas": status.and_then(|s| s.get("availableReplicas")).and_then(Value::as_u64).unwrap_or(0),
                    "updated_replicas": status.and_then(|s| s.get("updatedReplicas")).and_then(Value::as_u64).unwrap_or(0),
                    "created": created,
                }));
            }
            "services" => {
                let spec = item.get("spec");
                let ports: Vec<String> = spec
                    .and_then(|s| s.get("ports"))
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .map(|p| {
                                let port = p.get("port").and_then(Value::as_u64).unwrap_or(0);
                                let proto =
                                    p.get("protocol").and_then(Value::as_str).unwrap_or("TCP");
                                format!("{port}/{proto}")
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                out.push(json!({
                    "name": name,
                    "namespace": ns,
                    "type": spec.and_then(|s| s.get("type")).and_then(Value::as_str).unwrap_or(""),
                    "cluster_ip": spec.and_then(|s| s.get("clusterIP")).and_then(Value::as_str).unwrap_or(""),
                    "ports": ports,
                    "created": created,
                }));
            }
            "events" => {
                let involved = item.get("involvedObject");
                let obj_kind = involved
                    .and_then(|o| o.get("kind"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let obj_name = involved
                    .and_then(|o| o.get("name"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                if obj_kind.eq_ignore_ascii_case("secret") {
                    continue;
                }
                out.push(json!({
                    "namespace": ns,
                    "type": item.get("type").and_then(Value::as_str).unwrap_or(""),
                    "reason": item.get("reason").and_then(Value::as_str).unwrap_or(""),
                    "object": format!("{obj_kind}/{obj_name}"),
                    "count": item.get("count").and_then(Value::as_u64).unwrap_or(1),
                    "message": item.get("message").and_then(Value::as_str).unwrap_or(""),
                    "last_timestamp": item.get("lastTimestamp").and_then(Value::as_str).unwrap_or(created),
                }));
            }
            "namespaces" => {
                out.push(json!({
                    "name": name,
                    "status": item.get("status").and_then(|s| s.get("phase")).and_then(Value::as_str).unwrap_or(""),
                    "created": created,
                }));
            }
            _ => {
                out.push(json!({ "name": name, "namespace": ns, "created": created }));
            }
        }
    }

    Ok(Value::Array(out).to_string())
}
