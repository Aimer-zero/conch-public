//! Kubernetes context listing and structured read-only `conch_kube_query` MCP tools.

use super::{
    check_session_scope, next_exec_id, redact_and_cap, DispatchErr, DispatchOk, MAX_OUTPUT_BYTES,
};
use crate::{
    agent_policy,
    agent_tools::{self, KUBE_QUERY},
    mcp::{McpConfig, ServerShared},
};
use serde_json::{json, Value};

pub(super) async fn kube_contexts(shared: &ServerShared) -> Result<DispatchOk, DispatchErr> {
        let cfg = shared.config_snapshot();
        let contexts: Vec<_> = shared
            .backend
            .kube_contexts()
            .await
            .into_iter()
            .filter(|c| cfg.is_env_allowed(&c.env))
            .collect();
        let text = serde_json::to_string_pretty(&json!({ "contexts": contexts }))
            .unwrap_or_else(|_| "{}".into());
        Ok(("kube".into(), "mcp:kube_contexts".into(), text))
}

pub(super) async fn kube_query(shared: &ServerShared, _name: &str, args: &Value) -> Result<DispatchOk, DispatchErr> {
        let cfg = shared.config_snapshot();
        let want_sudo = args.get("sudo").and_then(Value::as_bool).unwrap_or(false);
        if want_sudo && !cfg.allows_full_access() {
            return Err((
                "kube".into(),
                "kube_query(sudo)".into(),
                true,
                "MCP 只读模式不支持 sudo（可在 Conch「设置 → MCP」切换为「完全访问」）。".into(),
            ));
        }
        let rendered = agent_tools::render(KUBE_QUERY, &args.to_string())
            .map_err(|e| ("kube".into(), "kube_query".into(), true, e))?;
        if !(rendered.read_only || (want_sudo && cfg.allows_full_access())) {
            return Err((
                "kube".into(),
                rendered.command,
                true,
                "仅允许只读 Kubernetes 查询。".into(),
            ));
        }
        let ctx_name = args
            .get("context")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let conn_id = args
            .get("connectionId")
            .or_else(|| args.get("connection_id"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let all_namespaces = args
            .get("all_namespaces")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let explicit_ns = args
            .get("namespace")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        if let Some(sid) = args
            .get("sid")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let session = match check_session_scope(shared, sid) {
                Ok(s) => s,
                Err(reason) => return Err((sid.into(), rendered.command, true, reason)),
            };
            let resolved_sid = session.sid.as_str();
            let resolved_target = if ctx_name.is_some() || conn_id.is_some() || session.kind == "local" {
                match crate::mcp::kube_ops::resolve_kube_target(shared, ctx_name, conn_id).await {
                    Ok(t) => Some(t),
                    Err(reason) => return Err((resolved_sid.into(), rendered.command, true, reason)),
                }
            } else {
                None
            };
            if let Err(reason) = shared.backend.check_denial_only(resolved_sid, &rendered.command) {
                return Err((resolved_sid.into(), rendered.command, true, reason));
            }
            let exec_id = next_exec_id("kube");
            let res = shared
                .backend
                .exec_session(resolved_sid, &rendered.command, 25, &exec_id)
                .await
                .map_err(|e| (resolved_sid.into(), rendered.command.clone(), false, e))?;
            let cluster_echo = resolved_target
                .as_ref()
                .map(|t| t.echo_json())
                .unwrap_or_else(|| json!({
                    "context": ctx_name.unwrap_or("remote-default"),
                    "connectionId": conn_id,
                    "env": McpConfig::normalize_scope_env(&session.env),
                }));
            let ns_echo = if all_namespaces {
                "* (all namespaces)".to_string()
            } else {
                explicit_ns
                    .map(str::to_string)
                    .or_else(|| resolved_target.as_ref().map(|t| t.default_namespace.clone()))
                    .unwrap_or_else(|| "default".into())
            };
            let payload = json!({
                "cluster": cluster_echo,
                "namespace": ns_echo,
                "allNamespaces": all_namespaces,
                "sid": resolved_sid,
                "command": rendered.command,
                "exitCode": res.code,
                "durationMs": res.duration_ms,
                "output": redact_and_cap(&res.output, MAX_OUTPUT_BYTES),
            });
            Ok((
                resolved_sid.into(),
                rendered.command,
                serde_json::to_string_pretty(&payload).unwrap_or_default(),
            ))
        } else {
            let mut argv = agent_tools::render_kube_query_argv(&args.to_string())
                .map_err(|e| ("kube".into(), rendered.command.clone(), true, e))?;
            if agent_policy::is_sensitive_command(&rendered.command) {
                return Err((
                    "kube".into(),
                    rendered.command,
                    true,
                    "命令涉及敏感凭据或受保护资源，MCP 服务已拒绝。".into(),
                ));
            }
            let resolved = match crate::mcp::kube_ops::resolve_kube_target(shared, ctx_name, conn_id).await {
                Ok(t) => t,
                Err(reason) => return Err(("kube".into(), rendered.command, true, reason)),
            };
            if !resolved.context.is_empty()
                && !argv.iter().any(|a| a == "--context" || a.starts_with("--context="))
            {
                argv.insert(1, format!("--context={}", resolved.context));
            }
            let resolved_kc = if !resolved.context.is_empty() {
                shared
                    .backend
                    .resolve_kubeconfig_for_target(&resolved.context, resolved.connection_id.as_deref())
                    .await
            } else {
                None
            };
            let (output, code) = shared
                .backend
                .exec_local_argv(&argv, 25, resolved_kc)
                .await
                .map_err(|e| ("kube".into(), rendered.command.clone(), false, e))?;
            let ns_echo = if all_namespaces {
                "* (all namespaces)".to_string()
            } else {
                explicit_ns
                    .map(str::to_string)
                    .unwrap_or_else(|| resolved.default_namespace.clone())
            };
            let payload = json!({
                "cluster": resolved.echo_json(),
                "namespace": ns_echo,
                "allNamespaces": all_namespaces,
                "command": rendered.command,
                "exitCode": code,
                "output": redact_and_cap(&output, MAX_OUTPUT_BYTES),
            });
            Ok((
                "kube".into(),
                rendered.command,
                serde_json::to_string_pretty(&payload).unwrap_or_default(),
            ))
        }
}
