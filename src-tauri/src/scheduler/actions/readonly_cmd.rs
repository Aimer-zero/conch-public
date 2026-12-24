//! Scheduled read-only command inspection executor (local & SSH).

use super::{
    acquire_ssh_permit, ephemeral_error_entry, on_demand_ssh_enabled, partition_ssh_targets,
};
use crate::{
    agent_policy,
    pty::SessionManager,
    redact::redact_sensitive,
    scheduler::{
        actions_local_kube::run_local_readonly_direct, ephemeral_ssh, evaluate_command_output,
        next_exec_id, ExecOutcome,
    },
    ssh,
    store::{ScheduledJobRow, Store},
};
use serde_json::{json, Value};
use std::{
    sync::Mutex,
    time::{Duration, Instant},
};
use tauri::{AppHandle, Manager};

pub(in crate::scheduler) async fn run_readonly_command(app: &AppHandle, job: &ScheduledJobRow) -> ExecOutcome {
    let cmd = job
        .action_payload
        .get("command")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    if cmd.is_empty()
        || agent_policy::is_sensitive_command(cmd)
        || !agent_policy::is_session_readonly_inspect(cmd)
    {
        return ExecOutcome {
            status: "error",
            summary: "命令未通过只读安全白名单检查，已拦截执行。".into(),
            detail: json!({ "blocked": true }),
            snapshots: Vec::new(),
        };
    }

    let timeout = job
        .action_payload
        .get("timeoutSecs")
        .and_then(Value::as_u64)
        .unwrap_or(15)
        .clamp(1, 25);
    let expect_contains = job
        .action_payload
        .get("expectContains")
        .and_then(Value::as_str);
    let forbid_contains = job
        .action_payload
        .get("forbidContains")
        .and_then(Value::as_str);

    let mgr = app.state::<SessionManager>();
    let sessions = match mgr.mcp_sessions() {
        Ok(list) => list,
        Err(err) => {
            return ExecOutcome {
                status: "error",
                summary: format!("读取活动会话失败：{err}"),
                detail: json!({ "error": err }),
                snapshots: Vec::new(),
            };
        }
    };

    // For local target: work seamlessly even when no local terminal tab is open (e.g. minimized in tray).
    if job.target_kind == "local" {
        let existing_local = sessions.into_iter().find(|s| s.kind == "local");
        let exec_res = if let Some(s) = existing_local {
            let denial = {
                let store_state = app.state::<Mutex<Store>>();
                store_state.lock().ok().and_then(|store| {
                    agent_policy::check_denial(&store, &mgr, &s.sid, cmd)
                        .ok()
                        .flatten()
                })
            };
            if let Some(reason) = denial {
                return ExecOutcome {
                    status: "anomaly",
                    summary: format!("本机巡检被安全策略拦截：{reason}"),
                    detail: json!({ "command": cmd, "anomalies": [reason] }),
                    snapshots: Vec::new(),
                };
            }
            mgr.exec(&s.sid, cmd, timeout, &next_exec_id("cmd"))
                .await
                .map(|r| (r.output, r.code, r.duration_ms))
        } else {
            let denial = {
                let store_state = app.state::<Mutex<Store>>();
                store_state
                    .lock()
                    .ok()
                    .and_then(|store| agent_policy::check_host_denial(&store, 0, cmd).err())
            };
            if let Some(reason) = denial {
                return ExecOutcome {
                    status: "anomaly",
                    summary: format!("本机巡检被安全策略拦截：{reason}"),
                    detail: json!({ "command": cmd, "anomalies": [reason] }),
                    snapshots: Vec::new(),
                };
            }
            run_local_readonly_direct(cmd, timeout).await
        };

        return match exec_res {
            Ok((output, code, duration_ms)) => {
                let safe_out = redact_sensitive(&output);
                let issue = evaluate_command_output(
                    "local",
                    code,
                    &safe_out,
                    expect_contains,
                    forbid_contains,
                );
                let capped: String = safe_out.chars().take(2000).collect();
                let entry = json!({
                    "label": "local",
                    "exitCode": code,
                    "durationMs": duration_ms,
                    "output": capped,
                });
                if let Some(anomaly) = issue {
                    ExecOutcome {
                        status: "anomaly",
                        summary: format!("发现 1 项异常：{anomaly}"),
                        detail: json!({ "command": cmd, "results": [entry], "anomalies": [anomaly] }),
                        snapshots: Vec::new(),
                    }
                } else {
                    ExecOutcome {
                        status: "ok",
                        summary: "已在本机完成只读检查，未发现异常。".into(),
                        detail: json!({ "command": cmd, "results": [entry], "anomalies": [] }),
                        snapshots: Vec::new(),
                    }
                }
            }
            Err(err) => ExecOutcome {
                status: "error",
                summary: format!("本机命令执行失败：{err}"),
                detail: json!({ "command": cmd, "error": err }),
                snapshots: Vec::new(),
            },
        };
    }

    let ssh_sessions: Vec<_> = sessions.into_iter().filter(|s| s.kind == "ssh").collect();
    let (active_sessions, offline_host_ids) = partition_ssh_targets(ssh_sessions, job);

    if active_sessions.is_empty() && offline_host_ids.is_empty() {
        return ExecOutcome {
            status: "error",
            summary: if on_demand_ssh_enabled(job) && !job.target_ids.is_empty() {
                "未找到匹配的活动 SSH 会话或可按需连接的已保存主机。".into()
            } else {
                "未找到已连接的 SSH 目标会话，本次巡检跳过（请先连接目标主机）。".into()
            },
            detail: json!({ "matchedSessions": 0, "targetIds": job.target_ids }),
            snapshots: Vec::new(),
        };
    }

    let mut anomalies = Vec::new();
    let mut outputs = Vec::new();
    let mut connected_count = 0usize;

    for s in &active_sessions {
        connected_count += 1;
        let denial = {
            let store_state = app.state::<Mutex<Store>>();
            store_state.lock().ok().and_then(|store| {
                agent_policy::check_denial(&store, &mgr, &s.sid, cmd)
                    .ok()
                    .flatten()
            })
        };
        if let Some(reason) = denial {
            anomalies.push(format!("{}: 安全策略拦截 ({reason})", s.label));
            outputs.push(json!({
                "sid": s.sid,
                "hostId": s.host_id,
                "label": s.label,
                "connection": "active_session",
                "blocked": reason,
            }));
            continue;
        }
        match mgr.exec(&s.sid, cmd, timeout, &next_exec_id("cmd")).await {
            Ok(res) => {
                let safe_out = redact_sensitive(&res.output);
                if let Some(issue) = evaluate_command_output(
                    &s.label,
                    res.code,
                    &safe_out,
                    expect_contains,
                    forbid_contains,
                ) {
                    anomalies.push(issue);
                }
                let capped: String = safe_out.chars().take(2000).collect();
                outputs.push(json!({
                    "sid": s.sid,
                    "hostId": s.host_id,
                    "label": s.label,
                    "connection": "active_session",
                    "exitCode": res.code,
                    "durationMs": res.duration_ms,
                    "output": capped,
                }));
            }
            Err(err) => {
                anomalies.push(format!("{}: 命令执行失败 ({err})", s.label));
                outputs.push(json!({
                    "sid": s.sid,
                    "hostId": s.host_id,
                    "label": s.label,
                    "connection": "active_session",
                    "error": err,
                }));
            }
        }
    }

    let cmd_owned = cmd.to_string();
    for host_id in offline_host_ids {
        let prep = {
            let store_state = app.state::<Mutex<Store>>();
            let out = match store_state.lock() {
                Ok(store) => {
                    let label = store
                        .host_by_id(host_id)
                        .map(|h| h.alias)
                        .unwrap_or_else(|_| format!("host#{host_id}"));
                    if let Err(reason) = agent_policy::check_host_denial(&store, host_id, cmd) {
                        Err((label, true, reason))
                    } else {
                        match ephemeral_ssh::resolve_unattended_chain_snapshots(&store, host_id) {
                            Ok(snaps) => Ok((label, snaps)),
                            Err(err) => Err((label, false, err)),
                        }
                    }
                }
                Err(e) => Err((format!("host#{host_id}"), false, e.to_string())),
            };
            out
        };

        let (label, snaps) = match prep {
            Ok(v) => v,
            Err((label, true, reason)) => {
                anomalies.push(format!("{label}: 安全策略拦截 ({reason})"));
                outputs.push(json!({
                    "hostId": host_id,
                    "label": label,
                    "connection": "ephemeral_ssh",
                    "blocked": reason,
                }));
                continue;
            }
            Err((label, false, err)) => {
                anomalies.push(format!("{label}: {err}"));
                outputs.push(ephemeral_error_entry(host_id, &label, &err));
                continue;
            }
        };

        let chain = match ephemeral_ssh::hydrate_unattended_chain(snaps).await {
            Ok(c) => c,
            Err(err) => {
                anomalies.push(format!("{label}: {err}"));
                outputs.push(ephemeral_error_entry(host_id, &label, &err));
                continue;
            }
        };

        let permit = match acquire_ssh_permit(app).await {
            Ok(p) => p,
            Err(err) => {
                anomalies.push(format!("{label}: {err}"));
                outputs.push(ephemeral_error_entry(host_id, &label, &err));
                continue;
            }
        };

        let cmd_for_task = cmd_owned.clone();
        let deadline = Duration::from_secs((timeout + 10).min(35));
        let exec_res = ephemeral_ssh::with_ephemeral_ssh(
            chain,
            deadline,
            |handle, cancel| async move {
                let started = Instant::now();
                let (output, code, interrupted, _truncated) =
                    ssh::exec_once(&handle, &cmd_for_task, timeout, &cancel).await?;
                Ok((
                    output,
                    code.map(|c| c as i32),
                    interrupted,
                    started.elapsed().as_millis() as u64,
                ))
            },
        )
        .await;
        drop(permit);

        match exec_res {
            Ok((output, code, interrupted, duration_ms)) => {
                connected_count += 1;
                let safe_out = redact_sensitive(&output);
                if interrupted {
                    anomalies.push(format!("{label}: 命令执行中断或超时"));
                } else if let Some(issue) = evaluate_command_output(
                    &label,
                    code,
                    &safe_out,
                    expect_contains,
                    forbid_contains,
                ) {
                    anomalies.push(issue);
                }
                let capped: String = safe_out.chars().take(2000).collect();
                outputs.push(json!({
                    "hostId": host_id,
                    "label": label,
                    "connection": "ephemeral_ssh",
                    "exitCode": code,
                    "durationMs": duration_ms,
                    "output": capped,
                }));
            }
            Err(err) => {
                anomalies.push(format!("{label}: {err}"));
                outputs.push(ephemeral_error_entry(host_id, &label, &err));
            }
        }
    }

    let total_targets = outputs.len();
    if anomalies.is_empty() {
        ExecOutcome {
            status: "ok",
            summary: format!("已在 {total_targets} 个目标完成只读检查，未发现异常。"),
            detail: json!({ "command": cmd, "results": outputs, "anomalies": [] }),
            snapshots: Vec::new(),
        }
    } else if connected_count == 0 {
        ExecOutcome {
            status: "error",
            summary: format!(
                "只读命令巡检失败（共 {total_targets} 个目标）：{}",
                anomalies.iter().take(3).cloned().collect::<Vec<_>>().join("；")
            ),
            detail: json!({ "command": cmd, "results": outputs, "anomalies": anomalies }),
            snapshots: Vec::new(),
        }
    } else {
        ExecOutcome {
            status: "anomaly",
            summary: format!(
                "发现 {} 项异常：{}",
                anomalies.len(),
                anomalies.iter().take(3).cloned().collect::<Vec<_>>().join("；")
            ),
            detail: json!({ "command": cmd, "results": outputs, "anomalies": anomalies }),
            snapshots: Vec::new(),
        }
    }
}
