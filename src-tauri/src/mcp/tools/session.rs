//! Session listing, host metrics, host catalog, and read-only SFTP head inspection MCP tools.

use super::{
    check_session_scope, next_exec_id, redact_and_cap, session_matches_query, str_arg,
    validate_readonly_sftp_path, DispatchErr, DispatchOk, DEFAULT_SFTP_BYTES, MAX_SFTP_BYTES,
};
use crate::mcp::ServerShared;
use serde_json::{json, Value};

pub(super) async fn list_sessions(
    shared: &ServerShared,
    name: &str,
    args: &Value,
) -> Result<DispatchOk, DispatchErr> {
        let cfg = shared.config_snapshot();
        let probe = args.get("probe").and_then(Value::as_bool).unwrap_or(false);
        let target_sids: Vec<String> = args
            .get("sids")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        let sessions: Vec<_> = shared
            .backend
            .list_sessions_detailed(probe, target_sids.clone())
            .await
            .map_err(|e| ("local".into(), name.into(), false, e))?
            .into_iter()
            .filter(|s| cfg.is_session_allowed(s))
            .filter(|s| {
                target_sids.is_empty()
                    || target_sids
                        .iter()
                        .any(|q| session_matches_query(s, q) || s.sid == *q)
            })
            .collect();
        let connected = sessions.iter().filter(|s| s.status == "connected").count();
        let disconnected = sessions.iter().filter(|s| s.status == "disconnected").count();
        let unverified = sessions.iter().filter(|s| s.status == "unverified").count();
        let auth_required = sessions.iter().filter(|s| s.status == "auth_required").count();
        let ready_to_execute = sessions.iter().filter(|s| s.can_execute == Some(true)).count();
        let has_live_session = sessions.iter().filter(|s| s.has_session).count();
        let text = serde_json::to_string_pretty(&json!({
            "probed": probe,
            "accessLevel": cfg.normalized_access_level(),
            "followSwitchedShell": cfg.follow_switched_shell,
            "summary": {
                "total": sessions.len(),
                "hasLiveSession": has_live_session,
                "readyToExecute": ready_to_execute,
                "connected": connected,
                "disconnected": disconnected,
                "unverified": unverified,
                "authRequired": auth_required,
            },
            "sessions": sessions,
        }))
        .unwrap_or_else(|_| "{}".into());
        Ok(("local".into(), "mcp:list_sessions".into(), text))
}

pub(super) async fn host_metrics(shared: &ServerShared, name: &str, args: &Value) -> Result<DispatchOk, DispatchErr> {
        let sid = str_arg(args, "sid")
            .map_err(|e| ("-".into(), name.into(), true, e))?;
        let session = match check_session_scope(shared, sid) {
            Ok(s) => s,
            Err(reason) => return Err((sid.into(), "mcp:host_metrics".into(), true, reason)),
        };
        let resolved_sid = session.sid.as_str();
        let exec_id = next_exec_id("metrics");
        let sample = shared
            .backend
            .host_metrics(resolved_sid, &exec_id)
            .await
            .map_err(|e| (resolved_sid.into(), "mcp:host_metrics".into(), false, e))?;
        let text = serde_json::to_string_pretty(&sample).unwrap_or_default();
        Ok((resolved_sid.into(), "mcp:host_metrics".into(), text))
}

pub(super) async fn sftp_read_head(shared: &ServerShared, name: &str, args: &Value) -> Result<DispatchOk, DispatchErr> {
        let sid = str_arg(args, "sid")
            .map_err(|e| ("-".into(), name.into(), true, e))?;
        let session = match check_session_scope(shared, sid) {
            Ok(s) => s,
            Err(reason) => return Err((sid.into(), "sftp_read".into(), true, reason)),
        };
        let resolved_sid = session.sid.as_str();
        let raw_path = str_arg(args, "path")
            .map_err(|e| (resolved_sid.into(), name.into(), true, e))?;
        let path = validate_readonly_sftp_path(raw_path)
            .map_err(|e| (resolved_sid.into(), format!("sftp_read {raw_path}"), true, e))?;
        let max_bytes = args
            .get("max_bytes")
            .and_then(Value::as_u64)
            .map(|v| (v as usize).clamp(256, MAX_SFTP_BYTES))
            .unwrap_or(DEFAULT_SFTP_BYTES);
        let tail_lines = args
            .get("tail_lines")
            .and_then(Value::as_u64)
            .map(|v| (v as usize).clamp(1, 500));
        let content = shared
            .backend
            .sftp_read_slice(resolved_sid, &path, max_bytes, tail_lines)
            .await
            .map_err(|e| (resolved_sid.into(), format!("sftp_read {path}"), false, e))?;
        let payload = json!({
            "path": path,
            "content": redact_and_cap(&content, MAX_SFTP_BYTES),
        });
        Ok((
            resolved_sid.into(),
            format!("sftp_read {path}"),
            serde_json::to_string_pretty(&payload).unwrap_or_default(),
        ))
}

pub(super) async fn list_hosts(shared: &ServerShared, name: &str) -> Result<DispatchOk, DispatchErr> {
        let cfg = shared.config_snapshot();
        let hosts = shared
            .backend
            .list_authorized_hosts(&cfg)
            .map_err(|e| ("hosts".into(), name.into(), false, e))?;
        let text = serde_json::to_string_pretty(&json!({ "hosts": hosts }))
            .unwrap_or_else(|_| "{}".into());
        Ok(("hosts".into(), "mcp:list_hosts".into(), text))
}
