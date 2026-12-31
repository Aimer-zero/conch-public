//! Read-only & proposal-gated remote command execution and async background job MCP tools.

use super::{
    check_session_scope, has_local_kube_override_flag, next_exec_id, redacted_excerpt, str_arg,
    DispatchErr, DispatchOk, MAX_OUTPUT_BYTES,
};
use crate::mcp::{
    jobs::{
        DEFAULT_JOB_TIMEOUT_SECS, DEFAULT_POLL_LIMIT_BYTES, MAX_JOB_OUTPUT_BYTES,
        MAX_JOB_TIMEOUT_SECS, MAX_POLL_LIMIT_BYTES,
    },
    McpHostInfo, ServerShared,
};
use serde_json::{json, Value};

pub(super) async fn exec_readonly(shared: &ServerShared, name: &str, args: &Value) -> Result<DispatchOk, DispatchErr> {
        let sid = str_arg(args, "sid")
            .map_err(|e| ("-".into(), name.into(), true, e))?;
        let command = str_arg(args, "command")
            .map_err(|e| (sid.into(), name.into(), true, e))?;
        if crate::mcp::jumpserver::reserved_sid(sid) {
            return crate::mcp::jumpserver::exec_readonly(shared, sid, command, args).await;
        }
        let session = match check_session_scope(shared, sid) {
            Ok(s) => s,
            Err(reason) => return Err((sid.into(), command.into(), true, reason)),
        };
        let resolved_sid = session.sid.as_str();
        if session.kind == "local" && has_local_kube_override_flag(command) {
            return Err((
                resolved_sid.into(),
                command.into(),
                true,
                "本机终端执行 kubectl/oc/k3s/microk8s 时禁止使用 --context / --kubeconfig / --server 参数，请改用受环境白名单保护的 conch_kube_query。".into(),
            ));
        }
        if let Err(reason) = shared.backend.check_readonly_exec(resolved_sid, command) {
            let msg = if shared.config_snapshot().allows_full_access() {
                format!("{reason}（当前 MCP 已设为「完全访问」，请改用 conch_exec 执行非只读或 sudo/su 命令。）")
            } else {
                reason
            };
            return Err((resolved_sid.into(), command.into(), true, msg));
        }
        let timeout = args
            .get("timeout_secs")
            .and_then(Value::as_u64)
            .unwrap_or(15)
            .clamp(1, 25);
        // When running headless and Desktop Conch holds a matching live tab (not config-stale),
        // forward the full JSON response directly so `execMode` & `shellAccountMismatch` metadata
        // from the live desktop terminal is preserved without a redundant session list call.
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
                    let scope_envs = shared.config_snapshot().allowed_envs;
                    if let Ok(bridged) = crate::mcp::desktop_bridge::call_tool_scoped(
                        &desc,
                        "conch_exec_readonly",
                        json!({
                            "sid": live_sid,
                            "command": command,
                            "timeout_secs": timeout,
                        }),
                        timeout.saturating_add(10),
                        Some(&scope_envs),
                    )
                    .await
                    {
                        return Ok((resolved_sid.into(), command.into(), bridged));
                    }
                }
            }
        }
        let exec_id = next_exec_id("exec");
        let res = shared
            .backend
            .exec_session(resolved_sid, command, timeout, &exec_id)
            .await
            .map_err(|e| (resolved_sid.into(), command.into(), false, e))?;
        let (output, capped) = redacted_excerpt(&res.output, MAX_OUTPUT_BYTES);
        let mut payload = json!({
            "exitCode": res.code,
            "durationMs": res.duration_ms,
            "truncated": res.truncated || capped,
            "output": output,
            "execMode": if session.exec_mode.is_empty() { "ssh_exec" } else { session.exec_mode.as_str() },
        });
        if session.kind == "ssh" {
            if let Some(obj) = payload.as_object_mut() {
                if !session.username.is_empty() {
                    obj.insert("loginUser".into(), json!(session.username));
                }
                if let Some(ref prompt_user) = session.shell_prompt_user {
                    obj.insert("shellPromptUser".into(), json!(prompt_user));
                    if session.exec_mode != "interactive_pty"
                        && !session.username.is_empty()
                        && prompt_user != &session.username
                    {
                        obj.insert(
                            "shellAccountMismatch".into(),
                            json!(format!(
                                "当前在独立 SSH 通道以 {} 执行；Conch 桌面终端已切换为 {}。如需同步执行，请在 Conch 终端顶栏点击「同步终端账号 ({})」或在主机配置中修改 SSH 用户名并重连。",
                                session.username, prompt_user, prompt_user
                            )),
                        );
                    }
                }
            }
        }
        Ok((
            resolved_sid.into(),
            command.into(),
            serde_json::to_string_pretty(&payload).unwrap_or_default(),
        ))
}

pub(super) async fn exec_or_propose(shared: &ServerShared, name: &str, args: &Value) -> Result<DispatchOk, DispatchErr> {
        let sid = str_arg(args, "sid")
            .map_err(|e| ("-".into(), name.into(), true, e))?;
        let command = str_arg(args, "command")
            .map_err(|e| (sid.into(), name.into(), true, e))?;
        let cfg = shared.config_snapshot();
        if !cfg.allows_full_access() {
            return Err((
                sid.into(),
                command.into(),
                true,
                format!(
                    "当前 MCP 权限级别为「{}」，已禁止执行 conch_exec。请在 Conch「设置 → MCP」将权限级别设为「完全访问 (full)」。",
                    cfg.normalized_access_level()
                ),
            ));
        }
        let session = match check_session_scope(shared, sid) {
            Ok(s) => s,
            Err(reason) => return Err((sid.into(), command.into(), true, reason)),
        };
        let resolved_sid = session.sid.as_str();
        if session.kind == "local" && has_local_kube_override_flag(command) {
            return Err((
                resolved_sid.into(),
                command.into(),
                true,
                "本机终端执行 kubectl/oc/k3s/microk8s 时禁止使用 --context / --kubeconfig / --server 参数，请改用受环境白名单保护的 conch_kube_query。".into(),
            ));
        }
        if let Some(reason) = crate::agent_policy::catastrophic_command_reason(command) {
            return Err((resolved_sid.into(), command.into(), true, reason.into()));
        }
        if let Err(reason) = shared.backend.check_denial_only(resolved_sid, command) {
            return Err((resolved_sid.into(), command.into(), true, reason));
        }
        let timeout = args
            .get("timeout_secs")
            .and_then(Value::as_u64)
            .unwrap_or(15)
            .clamp(1, 25);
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
                    if let Ok(bridged) = crate::mcp::desktop_bridge::call_tool_with_policy(
                        &desc,
                        "conch_exec",
                        json!({
                            "sid": live_sid,
                            "command": command,
                            "timeout_secs": timeout,
                        }),
                        timeout.saturating_add(10),
                        Some(&cfg.allowed_envs),
                        Some("full"),
                    )
                    .await
                    {
                        return Ok((resolved_sid.into(), command.into(), bridged));
                    }
                }
            }
        }
        let exec_id = next_exec_id("full-exec");
        let res = shared
            .backend
            .exec_session(resolved_sid, command, timeout, &exec_id)
            .await
            .map_err(|e| (resolved_sid.into(), command.into(), false, e))?;
        let (output, capped) = redacted_excerpt(&res.output, MAX_OUTPUT_BYTES);
        let mut payload = json!({
            "exitCode": res.code,
            "durationMs": res.duration_ms,
            "truncated": res.truncated || capped,
            "output": output,
            "execMode": if session.exec_mode.is_empty() { "ssh_exec" } else { session.exec_mode.as_str() },
        });
        if session.kind == "ssh" {
            if let Some(obj) = payload.as_object_mut() {
                if !session.username.is_empty() {
                    obj.insert("loginUser".into(), json!(session.username));
                }
                if let Some(ref prompt_user) = session.shell_prompt_user {
                    obj.insert("shellPromptUser".into(), json!(prompt_user));
                    if session.exec_mode != "interactive_pty"
                        && !session.username.is_empty()
                        && prompt_user != &session.username
                    {
                        obj.insert(
                            "shellAccountMismatch".into(),
                            json!(format!(
                                "当前在独立 SSH 通道以 {} 执行；Conch 桌面终端已切换为 {}。如需同步执行，请在 Conch 终端顶栏点击「同步终端账号 ({})」或在主机配置中修改 SSH 用户名并重连。",
                                session.username, prompt_user, prompt_user
                            )),
                        );
                    }
                }
            }
        }
        Ok((
            resolved_sid.into(),
            command.into(),
            serde_json::to_string_pretty(&payload).unwrap_or_default(),
        ))
}

pub(super) async fn job_submit(shared: &std::sync::Arc<ServerShared>, name: &str, args: &Value) -> Result<DispatchOk, DispatchErr> {
        let command = str_arg(args, "command")
            .map_err(|e| ("-".into(), name.into(), true, e))?
            .to_string();
        if let Some(reason) = crate::agent_policy::catastrophic_command_reason(&command) {
            return Err(("-".into(), command, true, reason.into()));
        }
        let label = args
            .get("label")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("")
            .chars()
            .take(80)
            .collect::<String>();
        let timeout_secs = args
            .get("timeout_secs")
            .and_then(Value::as_u64)
            .unwrap_or(DEFAULT_JOB_TIMEOUT_SECS)
            .clamp(5, MAX_JOB_TIMEOUT_SECS);
        let max_output_bytes = args
            .get("max_output_bytes")
            .and_then(Value::as_u64)
            .map(|v| (v as usize).clamp(4096, MAX_JOB_OUTPUT_BYTES))
            .unwrap_or(128 * 1024);

        let sid_arg = args
            .get("sid")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let host_id_arg = args.get("host_id").and_then(Value::as_i64);
        let host_alias_arg = args
            .get("host_alias")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());

        enum JobTarget {
            Session(String),
            Host(i64, String),
        }

        let cfg = shared.config_snapshot();
        let resolved = if let Some(sid) = sid_arg {
            let session = match check_session_scope(shared, sid) {
                Ok(s) => s,
                Err(reason) => return Err((sid.into(), command, true, reason)),
            };
            let resolved_sid = session.sid.as_str();
            if session.kind == "local" && has_local_kube_override_flag(&command) {
                return Err((
                    resolved_sid.into(),
                    command,
                    true,
                    "本机终端执行 kubectl/oc/k3s/microk8s 时禁止使用 --context / --kubeconfig / --server 参数，请改用受环境白名单保护的 conch_kube_query。".into(),
                ));
            }
            let policy_res = if shared.backend.allow_non_readonly_jobs() || cfg.allows_full_access() {
                shared.backend.check_denial_only(resolved_sid, &command)
            } else {
                shared.backend.check_readonly_exec(resolved_sid, &command)
            };
            if let Err(reason) = policy_res {
                return Err((resolved_sid.into(), command, true, reason));
            }
            JobTarget::Session(session.sid)
        } else if host_id_arg.is_some() || host_alias_arg.is_some() {
            let target_id = if let Some(id) = host_id_arg {
                id
            } else {
                let alias = host_alias_arg.unwrap_or_default();
                let hosts = shared
                    .backend
                    .list_authorized_hosts(&cfg)
                    .map_err(|e| (alias.into(), command.clone(), false, e))?;
                let matched: Vec<McpHostInfo> = hosts
                    .into_iter()
                    .filter(|h| {
                        h.alias.eq_ignore_ascii_case(alias)
                            || h.host.eq_ignore_ascii_case(alias)
                    })
                    .collect();
                if matched.len() > 1 {
                    let cands: Vec<String> = matched
                        .iter()
                        .take(8)
                        .map(|h| format!("host_id={} ({}@{}:{})", h.id, h.username, h.host, h.port))
                        .collect();
                    return Err((
                        alias.into(),
                        command.clone(),
                        true,
                        format!(
                            "存在 {} 台同名主机匹配「{alias}」，请改用精确 host_id 指定目标：{}",
                            matched.len(),
                            cands.join("、")
                        ),
                    ));
                }
                matched
                    .into_iter()
                    .next()
                    .map(|h| h.id)
                    .ok_or_else(|| {
                        (
                            alias.into(),
                            command.clone(),
                            true,
                            format!("未在已授权主机列表中找到别名为「{alias}」的主机。"),
                        )
                    })?
            };
            let info = shared
                .backend
                .check_host_job_policy(target_id, &command, &cfg)
                .map_err(|reason| (format!("host:{target_id}"), command.clone(), true, reason))?;
            JobTarget::Host(info.id, format!("host:{} ({})", info.id, info.alias))
        } else {
            return Err((
                "-".into(),
                command,
                true,
                "请提供 sid、host_id 或 host_alias 之一作为异步任务目标。".into(),
            ));
        };

        let target_label = match &resolved {
            JobTarget::Session(sid) => sid.clone(),
            JobTarget::Host(_, lbl) => lbl.clone(),
        };
        let (meta, cancel, sink) = shared
            .jobs
            .register(target_label.clone(), command.clone(), label, max_output_bytes)
            .map_err(|e| (target_label.clone(), command.clone(), true, e))?;

        let backend = shared.backend.clone();
        let cmd_bg = command.clone();
        tokio::spawn(async move {
            let outcome = match resolved {
                JobTarget::Session(sid) => {
                    backend
                        .exec_streaming_session(&sid, &cmd_bg, timeout_secs, cancel, sink.clone())
                        .await
                }
                JobTarget::Host(host_id, _) => {
                    backend
                        .exec_streaming_host(host_id, &cmd_bg, timeout_secs, cancel, sink.clone())
                        .await
                }
            };
            sink.finish(outcome);
        });

        Ok((
            target_label,
            format!("job_submit: {command}"),
            serde_json::to_string_pretty(&meta).unwrap_or_default(),
        ))
}

pub(super) fn job_status(shared: &ServerShared, name: &str, args: &Value) -> Result<DispatchOk, DispatchErr> {
        let job_id = str_arg(args, "job_id")
            .map_err(|e| ("-".into(), name.into(), true, e))?;
        let offset = args
            .get("offset")
            .and_then(Value::as_u64)
            .unwrap_or(0) as usize;
        let limit = args
            .get("limit")
            .and_then(Value::as_u64)
            .map(|v| (v as usize).clamp(256, MAX_POLL_LIMIT_BYTES))
            .unwrap_or(DEFAULT_POLL_LIMIT_BYTES);
        let tail_lines = args
            .get("tail_lines")
            .and_then(Value::as_u64)
            .map(|v| (v as usize).clamp(1, 1000));
        let snapshot = shared
            .jobs
            .poll(job_id, offset, limit, tail_lines)
            .map_err(|e| (job_id.into(), format!("job_status {job_id}"), false, e))?;
        Ok((
            job_id.into(),
            format!("job_status {job_id}"),
            serde_json::to_string_pretty(&snapshot).unwrap_or_default(),
        ))
}

pub(super) fn job_cancel(shared: &ServerShared, name: &str, args: &Value) -> Result<DispatchOk, DispatchErr> {
        let job_id = str_arg(args, "job_id")
            .map_err(|e| ("-".into(), name.into(), true, e))?;
        let snapshot = shared
            .jobs
            .cancel(job_id)
            .map_err(|e| (job_id.into(), format!("job_cancel {job_id}"), false, e))?;
        Ok((
            job_id.into(),
            format!("job_cancel {job_id}"),
            serde_json::to_string_pretty(&snapshot).unwrap_or_default(),
        ))
}

pub(super) fn job_list(shared: &ServerShared, args: &Value) -> Result<DispatchOk, DispatchErr> {
        let status_filter = args.get("status").and_then(Value::as_str);
        let list = shared.jobs.list(status_filter);
        Ok((
            "jobs".into(),
            "mcp:job_list".into(),
            serde_json::to_string_pretty(&list).unwrap_or_default(),
        ))
}
