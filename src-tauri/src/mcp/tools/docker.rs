//! Structured read-only Docker inspection & full-window server-side log query MCP tool.

use super::{
    check_session_scope, next_exec_id, redacted_excerpt, DispatchErr, DispatchOk, MAX_OUTPUT_BYTES,
};
use crate::{
    agent_tools::{self, DOCKER_QUERY},
    mcp::ServerShared,
    redact::redact_sensitive,
};
use serde_json::{json, Value};

pub(super) async fn docker_query(shared: &ServerShared, name: &str, args: &Value) -> Result<DispatchOk, DispatchErr> {
        let multi_sids: Vec<String> = args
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
        let single_sid = args
            .get("sid")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        if multi_sids.len() > 10 {
            return Err((
                "-".into(),
                "docker_query".into(),
                true,
                "sids 单次最多支持 10 台主机并发查询。".into(),
            ));
        }
        let target_sids: Vec<String> = if !multi_sids.is_empty() {
            multi_sids.clone()
        } else if let Some(s) = single_sid.clone() {
            vec![s]
        } else {
            return Err((
                "-".into(),
                name.into(),
                true,
                "缺少参数 sid 或 sids".into(),
            ));
        };
        let is_multi = !multi_sids.is_empty();
        let target_label = if is_multi {
            target_sids.join(",")
        } else {
            target_sids[0].clone()
        };

        let cfg = shared.config_snapshot();
        let want_sudo = args.get("sudo").and_then(Value::as_bool).unwrap_or(false);
        if want_sudo && !cfg.allows_full_access() {
            return Err((
                target_label,
                "docker_query(sudo)".into(),
                true,
                "MCP 只读模式不支持 sudo（可在 Conch「设置 → MCP」切换为「完全访问」）。".into(),
            ));
        }
        let rendered = agent_tools::render(DOCKER_QUERY, &args.to_string())
            .map_err(|e| (target_label.clone(), "docker_query".into(), true, e))?;
        if !(rendered.read_only || (want_sudo && cfg.allows_full_access())) {
            return Err((
                target_label,
                rendered.command,
                true,
                "仅允许只读 Docker 查询。".into(),
            ));
        }
        let verb = args.get("verb").and_then(Value::as_str).unwrap_or("");
        let is_logs = matches!(verb, "logs" | "compose_logs");
        let requested_tail = args
            .get("tail")
            .and_then(Value::as_u64)
            .unwrap_or(200)
            .clamp(1, 2000) as usize;

        let mut resolved_sessions = Vec::with_capacity(target_sids.len());
        for raw_sid in &target_sids {
            let session = match check_session_scope(shared, raw_sid) {
                Ok(s) => s,
                Err(reason) => return Err((raw_sid.clone(), "docker_query".into(), true, reason)),
            };
            if let Err(reason) = shared.backend.check_denial_only(&session.sid, &rendered.command) {
                return Err((session.sid, rendered.command, true, reason));
            }
            resolved_sessions.push(session);
        }

        if !is_multi {
            let session = &resolved_sessions[0];
            let resolved_sid = session.sid.as_str();
            // Prefer live Desktop Conch SSH tab via pinned-TLS bridge FIRST when running headless
            // so `docker ps/logs` (with awk/format flags) never hits macOS Keychain unnecessarily.
            if session.host_id > 0 {
                if let Some(dir) = shared.backend.desktop_bridge_data_dir() {
                    if let (Some(desc), Some(live_sid)) = (
                        crate::mcp::desktop_bridge::load_active(dir),
                        crate::mcp::desktop_bridge::find_live_desktop_ssh_sid_for_host(
                            dir,
                            session.host_id,
                            (!session.username.is_empty()).then_some(session.username.as_str()),
                            (!session.host.is_empty()).then_some(session.host.as_str()),
                            (session.port > 0).then_some(session.port),
                        )
                        .await,
                    ) {
                        let mut single_args = args.clone();
                        if let Some(obj) = single_args.as_object_mut() {
                            obj.remove("sids");
                            obj.insert("sid".into(), json!(live_sid));
                        }
                        let scope_envs = shared.config_snapshot().allowed_envs;
                        if let Ok(bridged) = crate::mcp::desktop_bridge::call_tool_scoped(
                            &desc,
                            "conch_docker_query",
                            single_args,
                            30,
                            Some(&scope_envs),
                        )
                        .await
                        {
                            return Ok((resolved_sid.into(), rendered.command, bridged));
                        }
                    }
                }
            }
            let exec_id = next_exec_id("docker");
            let res = match shared
                .backend
                .exec_session(resolved_sid, &rendered.command, 20, &exec_id)
                .await
            {
                Ok(r) => r,
                Err(e) => {
                    let mut final_err = e;
                    if crate::mcp::desktop_bridge::is_keychain_error(&final_err) {
                        if let Some(dir) = shared.backend.desktop_bridge_data_dir() {
                            if let Some(desc) = crate::mcp::desktop_bridge::load_active(dir) {
                                let target_bridge_sid = if session.host_id > 0 {
                                    crate::mcp::desktop_bridge::find_live_desktop_ssh_sid_for_host(
                                        dir,
                                        session.host_id,
                                        (!session.username.is_empty()).then_some(session.username.as_str()),
                                        (!session.host.is_empty()).then_some(session.host.as_str()),
                                        (session.port > 0).then_some(session.port),
                                    )
                                    .await
                                    .unwrap_or_else(|| resolved_sid.to_string())
                                } else {
                                    resolved_sid.to_string()
                                };
                                let mut single_args = args.clone();
                                if let Some(obj) = single_args.as_object_mut() {
                                    obj.remove("sids");
                                    obj.insert("sid".into(), json!(target_bridge_sid));
                                }
                                let scope_envs = shared.config_snapshot().allowed_envs;
                                match crate::mcp::desktop_bridge::call_tool_scoped(
                                    &desc,
                                    "conch_docker_query",
                                    single_args,
                                    30,
                                    Some(&scope_envs),
                                )
                                .await
                                {
                                    Ok(bridged) => {
                                        return Ok((
                                            resolved_sid.into(),
                                            rendered.command,
                                            bridged,
                                        ));
                                    }
                                    Err(bridge_err) => {
                                        final_err = format!(
                                            "{final_err}（已尝试复用运行中的 Conch 桌面端桥接，同样受阻：{bridge_err}）"
                                        );
                                    }
                                }
                            }
                        }
                    }
                    return Err((resolved_sid.into(), rendered.command.clone(), false, final_err));
                }
            };
            let payload = if is_logs {
                let parsed = agent_tools::parse_docker_log_output(&res.output, requested_tail);
                let (output, capped) = redacted_excerpt(&parsed.output, MAX_OUTPUT_BYTES);
                let mut obj = json!({
                    "sid": resolved_sid,
                    "label": session.label,
                    "command": rendered.command,
                    "exitCode": res.code,
                    "durationMs": res.duration_ms,
                    "scannedLines": parsed.scanned_lines,
                    "matchedCount": parsed.matched_count,
                    "returnedCount": parsed.returned_count,
                    "firstReadTime": parsed.first_read_time,
                    "lastReadTime": parsed.last_read_time,
                    "firstMatchTime": parsed.first_match_time,
                    "lastMatchTime": parsed.last_match_time,
                    "truncated": res.truncated || parsed.truncated || capped,
                    "output": output,
                });
                if let Some(derr) = parsed.docker_error {
                    obj["dockerError"] = json!(redact_sensitive(&derr));
                }
                obj
            } else {
                let (output, capped) = redacted_excerpt(&res.output, MAX_OUTPUT_BYTES);
                json!({
                    "command": rendered.command,
                    "exitCode": res.code,
                    "durationMs": res.duration_ms,
                    "truncated": res.truncated || capped,
                    "output": output,
                })
            };
            Ok((
                resolved_sid.into(),
                rendered.command,
                serde_json::to_string_pretty(&payload).unwrap_or_default(),
            ))
        } else {
            let per_host_cap = (MAX_OUTPUT_BYTES / resolved_sessions.len().max(1)).max(2048);
            let cmd_str = rendered.command.clone();
            let futs = resolved_sessions.into_iter().map(|session| {
                let cmd = cmd_str.clone();
                async move {
                    if session.host_id > 0 {
                        if let Some(dir) = shared.backend.desktop_bridge_data_dir() {
                            if let (Some(desc), Some(live_sid)) = (
                                crate::mcp::desktop_bridge::load_active(dir),
                                crate::mcp::desktop_bridge::find_live_desktop_ssh_sid_for_host(
                                    dir,
                                    session.host_id,
                                    (!session.username.is_empty()).then_some(session.username.as_str()),
                                    (!session.host.is_empty()).then_some(session.host.as_str()),
                                    (session.port > 0).then_some(session.port),
                                )
                                .await,
                            ) {
                                let mut single_args = args.clone();
                                if let Some(obj) = single_args.as_object_mut() {
                                    obj.remove("sids");
                                    obj.insert("sid".into(), json!(live_sid));
                                }
                                let scope_envs = shared.config_snapshot().allowed_envs;
                                if let Ok(bridged) = crate::mcp::desktop_bridge::call_tool_scoped(
                                    &desc,
                                    "conch_docker_query",
                                    single_args,
                                    30,
                                    Some(&scope_envs),
                                )
                                .await
                                {
                                    if let Ok(mut parsed_val) =
                                        serde_json::from_str::<Value>(&bridged)
                                    {
                                        if let Some(o) = parsed_val.as_object_mut() {
                                            let ok_flag = o
                                                .get("exitCode")
                                                .and_then(Value::as_i64)
                                                .unwrap_or(0)
                                                == 0;
                                            o.entry("sid")
                                                .or_insert_with(|| json!(session.sid));
                                            o.entry("label")
                                                .or_insert_with(|| json!(session.label));
                                            o.entry("ok")
                                                .or_insert_with(|| json!(ok_flag));
                                        }
                                        return parsed_val;
                                    }
                                }
                            }
                        }
                    }
                    let exec_id = next_exec_id("docker");
                    match shared.backend.exec_session(&session.sid, &cmd, 20, &exec_id).await {
                        Ok(res) if is_logs => {
                            let parsed = agent_tools::parse_docker_log_output(&res.output, requested_tail);
                            let (output, capped) = redacted_excerpt(&parsed.output, per_host_cap);
                            let mut obj = json!({
                                "sid": session.sid,
                                "label": session.label,
                                "ok": parsed.docker_error.is_none() && res.code.unwrap_or(0) == 0,
                                "exitCode": res.code,
                                "durationMs": res.duration_ms,
                                "scannedLines": parsed.scanned_lines,
                                "matchedCount": parsed.matched_count,
                                "returnedCount": parsed.returned_count,
                                "firstReadTime": parsed.first_read_time,
                                "lastReadTime": parsed.last_read_time,
                                "firstMatchTime": parsed.first_match_time,
                                "lastMatchTime": parsed.last_match_time,
                                "truncated": res.truncated || parsed.truncated || capped,
                                "output": output,
                            });
                            if let Some(derr) = parsed.docker_error {
                                obj["dockerError"] = json!(redact_sensitive(&derr));
                            }
                            obj
                        }
                        Ok(res) => {
                            let (output, capped) = redacted_excerpt(&res.output, per_host_cap);
                            json!({
                                "sid": session.sid,
                                "label": session.label,
                                "ok": res.code.unwrap_or(0) == 0,
                                "exitCode": res.code,
                                "durationMs": res.duration_ms,
                                "truncated": res.truncated || capped,
                                "output": output,
                            })
                        }
                        Err(e) => {
                            let mut final_err = e;
                            if crate::mcp::desktop_bridge::is_keychain_error(&final_err) {
                                if let Some(dir) = shared.backend.desktop_bridge_data_dir() {
                                    if let Some(desc) = crate::mcp::desktop_bridge::load_active(dir)
                                    {
                                        let target_bridge_sid = if session.host_id > 0 {
                                            crate::mcp::desktop_bridge::find_live_desktop_ssh_sid_for_host(
                                                dir,
                                                session.host_id,
                                                (!session.username.is_empty())
                                                    .then_some(session.username.as_str()),
                                                (!session.host.is_empty())
                                                    .then_some(session.host.as_str()),
                                                (session.port > 0).then_some(session.port),
                                            )
                                            .await
                                            .unwrap_or_else(|| session.sid.clone())
                                        } else {
                                            session.sid.clone()
                                        };
                                        let mut single_args = args.clone();
                                        if let Some(obj) = single_args.as_object_mut() {
                                            obj.remove("sids");
                                            obj.insert("sid".into(), json!(target_bridge_sid));
                                        }
                                        let scope_envs = shared.config_snapshot().allowed_envs;
                                        match crate::mcp::desktop_bridge::call_tool_scoped(
                                            &desc,
                                            "conch_docker_query",
                                            single_args,
                                            30,
                                            Some(&scope_envs),
                                        )
                                        .await
                                        {
                                            Ok(bridged) => {
                                                if let Ok(mut parsed_val) =
                                                    serde_json::from_str::<Value>(&bridged)
                                                {
                                                    if let Some(o) = parsed_val.as_object_mut() {
                                                        let ok_flag = o
                                                            .get("exitCode")
                                                            .and_then(Value::as_i64)
                                                            .unwrap_or(0)
                                                            == 0;
                                                        o.entry("sid")
                                                            .or_insert_with(|| json!(session.sid));
                                                        o.entry("label")
                                                            .or_insert_with(|| json!(session.label));
                                                        o.entry("ok")
                                                            .or_insert_with(|| json!(ok_flag));
                                                    }
                                                    return parsed_val;
                                                }
                                            }
                                            Err(bridge_err) => {
                                                final_err = format!(
                                                    "{final_err}（已尝试复用运行中的 Conch 桌面端桥接，同样受阻：{bridge_err}）"
                                                );
                                            }
                                        }
                                    }
                                }
                            }
                            json!({
                                "sid": session.sid,
                                "label": session.label,
                                "ok": false,
                                "error": redact_sensitive(&final_err),
                            })
                        }
                    }
                }
            });
            let results: Vec<Value> = futures_util::future::join_all(futs).await;
            let total_matched: usize = results
                .iter()
                .filter_map(|r| r.get("matchedCount").and_then(Value::as_u64))
                .map(|n| n as usize)
                .sum();
            let payload = json!({
                "command": rendered.command,
                "hostCount": results.len(),
                "totalMatched": total_matched,
                "results": results,
            });
            Ok((
                target_label,
                rendered.command,
                serde_json::to_string_pretty(&payload).unwrap_or_default(),
            ))
        }
}
