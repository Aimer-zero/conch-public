//! Scheduled SSH host health & batch diagnostic checks.

use super::{
    acquire_ssh_permit, ephemeral_error_entry, extract_host_metric_snapshot,
    on_demand_ssh_enabled, partition_ssh_targets,
};
use crate::{
    agent_policy, batch, monitor,
    pty::SessionManager,
    redact::redact_sensitive,
    scheduler::{detect_metric_anomalies, ephemeral_ssh, next_exec_id, now_unix_secs, ExecOutcome},
    ssh,
    store::{ScheduledJobRow, Store},
};
use serde_json::{json, Value};
use std::{sync::Mutex, time::Duration};
use tauri::{AppHandle, Manager};

pub(in crate::scheduler) async fn run_batch_checks(app: &AppHandle, job: &ScheduledJobRow) -> ExecOutcome {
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

    let check_ids: Vec<String> = job
        .action_payload
        .get("checkIds")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect()
        })
        .filter(|v: &Vec<String>| !v.is_empty())
        .unwrap_or_else(|| vec!["load".into(), "disk".into(), "memory".into()]);

    let disk_warn = job
        .action_payload
        .get("diskWarnPct")
        .and_then(Value::as_f64)
        .unwrap_or(85.0);
    let mem_warn = job
        .action_payload
        .get("memWarnPct")
        .and_then(Value::as_f64)
        .unwrap_or(90.0);
    let load_warn = job
        .action_payload
        .get("loadWarnRatio")
        .and_then(Value::as_f64)
        .unwrap_or(2.0);

    let mut anomalies = Vec::new();
    let mut host_results = Vec::new();
    let mut snapshots = Vec::new();
    let mut connected_count = 0usize;

    for s in &active_sessions {
        connected_count += 1;
        let mut checks_out = Vec::new();
        let mut host_anomalies = Vec::new();
        let sample_res = monitor::sample_session(&mgr, &s.sid, &next_exec_id("metric"), false).await;
        let sample_val = match sample_res {
            Ok(sample) => {
                let issues = detect_metric_anomalies(
                    &s.label,
                    &sample,
                    disk_warn,
                    mem_warn,
                    load_warn,
                );
                let snap = extract_host_metric_snapshot(
                    &job.id,
                    s.host_id,
                    &s.label,
                    &sample,
                    now_unix_secs(),
                    !issues.is_empty(),
                );
                snapshots.push(snap);
                host_anomalies.extend(issues);
                serde_json::to_value(&sample).unwrap_or(Value::Null)
            }
            Err(err) => {
                host_anomalies.push(format!("{}: 探针采集失败 ({err})", s.label));
                json!({ "error": err })
            }
        };
        for cid in &check_ids {
            if let Ok(cmd) = batch::command(cid) {
                let denial = {
                    let store_state = app.state::<Mutex<Store>>();
                    store_state
                        .lock()
                        .ok()
                        .and_then(|store| agent_policy::check_host_denial(&store, s.host_id, cmd).err())
                };
                if let Some(reason) = denial {
                    host_anomalies.push(format!("{}: 巡检项 {cid} 被安全策略拦截 ({reason})", s.label));
                    checks_out.push(json!({ "checkId": cid, "blocked": reason }));
                    continue;
                }
                match mgr.exec(&s.sid, cmd, 20, &next_exec_id("batch")).await {
                    Ok(res) => {
                        if res.code.is_some_and(|c| c != 0) {
                            host_anomalies.push(format!(
                                "{}: 巡检项 {cid} 返回退出码 {}",
                                s.label,
                                res.code.unwrap_or(-1)
                            ));
                        }
                        let snippet: String = redact_sensitive(&res.output)
                            .chars()
                            .take(1500)
                            .collect();
                        checks_out.push(json!({
                            "checkId": cid,
                            "exitCode": res.code,
                            "output": snippet,
                        }));
                    }
                    Err(err) => {
                        host_anomalies.push(format!("{}: 巡检项 {cid} 执行失败 ({err})", s.label));
                        checks_out.push(json!({ "checkId": cid, "error": err }));
                    }
                }
            }
        }
        anomalies.extend(host_anomalies);
        host_results.push(json!({
            "sid": s.sid,
            "hostId": s.host_id,
            "label": s.label,
            "connection": "active_session",
            "metrics": sample_val,
            "checks": checks_out,
        }));
    }

    for host_id in offline_host_ids {
        // Resolve host label, per-check policy denials, and jump chain inside a short Store lock.
        let prep = {
            let store_state = app.state::<Mutex<Store>>();
            let out = match store_state.lock() {
                Ok(store) => {
                    let label = store
                        .host_by_id(host_id)
                        .map(|h| h.alias)
                        .unwrap_or_else(|_| format!("host#{host_id}"));
                    let mut allowed_cmds = Vec::new();
                    let mut blocked_checks = Vec::new();
                    let mut policy_anomalies = Vec::new();
                    for cid in &check_ids {
                        if let Ok(cmd) = batch::command(cid) {
                            match agent_policy::check_host_denial(&store, host_id, cmd) {
                                Ok(()) => allowed_cmds.push((cid.clone(), cmd)),
                                Err(reason) => {
                                    policy_anomalies.push(format!(
                                        "{label}: 巡检项 {cid} 被安全策略拦截 ({reason})"
                                    ));
                                    blocked_checks.push(json!({ "checkId": cid, "blocked": reason }));
                                }
                            }
                        }
                    }
                    if allowed_cmds.is_empty() && !blocked_checks.is_empty() {
                        Err((label, None, Some((policy_anomalies, blocked_checks))))
                    } else {
                        match ephemeral_ssh::resolve_unattended_chain_snapshots(&store, host_id) {
                            Ok(snaps) => Ok((label, snaps, allowed_cmds, blocked_checks, policy_anomalies)),
                            Err(err) => Err((label, Some(err), None)),
                        }
                    }
                }
                Err(e) => Err((format!("host#{host_id}"), Some(e.to_string()), None)),
            };
            out
        };

        let (label, snaps, allowed_cmds, mut checks_out, mut host_anomalies) = match prep {
            Ok(v) => v,
            Err((label, Some(err), _)) => {
                anomalies.push(format!("{label}: {err}"));
                host_results.push(ephemeral_error_entry(host_id, &label, &err));
                continue;
            }
            Err((label, None, Some((policy_anoms, blocked_checks)))) => {
                anomalies.extend(policy_anoms);
                host_results.push(json!({
                    "hostId": host_id,
                    "label": label,
                    "connection": "ephemeral_ssh",
                    "blocked": true,
                    "checks": blocked_checks,
                }));
                continue;
            }
            Err((_label, None, None)) => continue,
        };

        let chain = match ephemeral_ssh::hydrate_unattended_chain(snaps).await {
            Ok(c) => c,
            Err(err) => {
                anomalies.push(format!("{label}: {err}"));
                host_results.push(ephemeral_error_entry(host_id, &label, &err));
                continue;
            }
        };

        let permit = match acquire_ssh_permit(app).await {
            Ok(p) => p,
            Err(err) => {
                anomalies.push(format!("{label}: {err}"));
                host_results.push(ephemeral_error_entry(host_id, &label, &err));
                continue;
            }
        };

        let exec_res = ephemeral_ssh::with_ephemeral_ssh(
            chain,
            Duration::from_secs(45),
            |handle, cancel| async move {
                let sample_res = monitor::sample_ssh_handle(&handle, 12).await;
                let mut cmd_results = Vec::with_capacity(allowed_cmds.len());
                for (cid, cmd) in allowed_cmds {
                    let out = ssh::exec_once(&handle, cmd, 20, &cancel).await;
                    cmd_results.push((cid, out));
                }
                Ok((sample_res, cmd_results))
            },
        )
        .await;
        drop(permit);

        match exec_res {
            Ok((sample_res, cmd_results)) => {
                connected_count += 1;
                let sample_val = match sample_res {
                    Ok(sample) => {
                        let issues = detect_metric_anomalies(
                            &label,
                            &sample,
                            disk_warn,
                            mem_warn,
                            load_warn,
                        );
                        snapshots.push(extract_host_metric_snapshot(
                            &job.id,
                            host_id,
                            &label,
                            &sample,
                            now_unix_secs(),
                            !issues.is_empty(),
                        ));
                        host_anomalies.extend(issues);
                        serde_json::to_value(&sample).unwrap_or(Value::Null)
                    }
                    Err(err) => {
                        host_anomalies.push(format!("{label}: 探针采集失败 ({err})"));
                        json!({ "error": err })
                    }
                };
                for (cid, res) in cmd_results {
                    match res {
                        Ok((output, code, interrupted, _truncated)) => {
                            let code_i32 = code.map(|c| c as i32);
                            if interrupted || code_i32.is_some_and(|c| c != 0) {
                                host_anomalies.push(format!(
                                    "{label}: 巡检项 {cid} 返回退出码 {}",
                                    code_i32.unwrap_or(-1)
                                ));
                            }
                            let snippet: String =
                                redact_sensitive(&output).chars().take(1500).collect();
                            checks_out.push(json!({
                                "checkId": cid,
                                "exitCode": code_i32,
                                "output": snippet,
                            }));
                        }
                        Err(err) => {
                            host_anomalies.push(format!("{label}: 巡检项 {cid} 执行失败 ({err})"));
                            checks_out.push(json!({ "checkId": cid, "error": err }));
                        }
                    }
                }
                anomalies.extend(host_anomalies);
                host_results.push(json!({
                    "hostId": host_id,
                    "label": label,
                    "connection": "ephemeral_ssh",
                    "metrics": sample_val,
                    "checks": checks_out,
                }));
            }
            Err(err) => {
                anomalies.push(format!("{label}: {err}"));
                host_results.push(ephemeral_error_entry(host_id, &label, &err));
            }
        }
    }

    let total_targets = host_results.len();
    if anomalies.is_empty() {
        ExecOutcome {
            status: "ok",
            summary: format!("已巡检 {total_targets} 台主机，各项指标与只读检查均正常。"),
            detail: json!({ "hosts": host_results, "anomalies": [] }),
            snapshots,
        }
    } else if connected_count == 0 {
        ExecOutcome {
            status: "error",
            summary: format!(
                "主机巡检失败（共 {total_targets} 台目标）：{}",
                anomalies.iter().take(3).cloned().collect::<Vec<_>>().join("；")
            ),
            detail: json!({ "hosts": host_results, "anomalies": anomalies }),
            snapshots,
        }
    } else {
        ExecOutcome {
            status: "anomaly",
            summary: format!(
                "发现 {} 项异常（共巡检 {total_targets} 台主机）：{}",
                anomalies.len(),
                anomalies.iter().take(3).cloned().collect::<Vec<_>>().join("；")
            ),
            detail: json!({ "hosts": host_results, "anomalies": anomalies }),
            snapshots,
        }
    }
}
