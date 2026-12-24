//! Scheduled read-only DAG Runbook executor with strict allowlist enforcement.

use super::{
    acquire_ssh_permit, ephemeral_error_entry, on_demand_ssh_enabled, partition_ssh_targets,
};
use crate::{
    agent_policy,
    pty::SessionManager,
    redact::redact_sensitive,
    runbooks::{self, RunbookStep, StructuredRunbook},
    scheduler::{
        actions_local_kube::run_local_readonly_direct, ephemeral_ssh, next_exec_id, ExecOutcome,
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

#[derive(Debug, Clone)]
pub(crate) struct SkippedRunbookStep {
    pub step_id: String,
    pub title: String,
    pub kind: String,
    pub reason: String,
}

#[derive(Debug, Clone)]
pub(crate) struct RunbookExecPlan {
    pub executable: Vec<RunbookStep>,
    pub skipped: Vec<SkippedRunbookStep>,
}

enum StepRunOutcome {
    Executed {
        output: String,
        exit_code: Option<i32>,
        duration_ms: u64,
        interrupted: bool,
    },
    Failed(String),
}

struct TargetStepTracker<'a> {
    target_label: &'a str,
    steps: &'a [RunbookStep],
    steps_out: Vec<Value>,
    anomalies: Vec<String>,
    executed_count: usize,
}

impl<'a> TargetStepTracker<'a> {
    fn new(target_label: &'a str, steps: &'a [RunbookStep]) -> Self {
        Self {
            target_label,
            steps,
            steps_out: Vec::with_capacity(steps.len()),
            anomalies: Vec::new(),
            executed_count: 0,
        }
    }

    fn record_blocked(
        &mut self,
        idx: usize,
        step: &RunbookStep,
        anomaly_msg: String,
        safe_reason: String,
    ) -> bool {
        let safe_title = redact_sensitive(&step.title);
        self.anomalies.push(anomaly_msg);
        self.steps_out.push(json!({
            "stepId": step.id,
            "title": safe_title,
            "kind": step.kind,
            "status": "blocked",
            "blocked": safe_reason,
        }));
        self.stop_if_needed(idx, step)
    }

    fn record_outcome(&mut self, idx: usize, step: &RunbookStep, outcome: StepRunOutcome) -> bool {
        let safe_title = redact_sensitive(&step.title);
        match outcome {
            StepRunOutcome::Executed {
                output,
                exit_code,
                duration_ms,
                interrupted,
            } => {
                self.executed_count += 1;
                let safe_out = redact_sensitive(&output);
                let issue = if interrupted {
                    Some(format!(
                        "{} / {safe_title}: 命令执行中断或超时",
                        self.target_label
                    ))
                } else {
                    evaluate_runbook_step_output(self.target_label, step, exit_code, &safe_out)
                };
                let capped: String = safe_out.chars().take(2000).collect();
                if let Some(anomaly) = issue {
                    self.anomalies.push(anomaly.clone());
                    self.steps_out.push(json!({
                        "stepId": step.id,
                        "title": safe_title,
                        "kind": step.kind,
                        "status": "anomaly",
                        "exitCode": exit_code,
                        "durationMs": duration_ms,
                        "output": capped,
                        "anomaly": anomaly,
                    }));
                    return self.stop_if_needed(idx, step);
                }
                self.steps_out.push(json!({
                    "stepId": step.id,
                    "title": safe_title,
                    "kind": step.kind,
                    "status": "ok",
                    "exitCode": exit_code,
                    "durationMs": duration_ms,
                    "output": capped,
                }));
                false
            }
            StepRunOutcome::Failed(err) => {
                let safe_err = redact_sensitive(&err);
                self.anomalies.push(format!(
                    "{} / {safe_title}: 执行失败 ({safe_err})",
                    self.target_label
                ));
                self.steps_out.push(json!({
                    "stepId": step.id,
                    "title": safe_title,
                    "kind": step.kind,
                    "status": "error",
                    "error": safe_err,
                }));
                self.stop_if_needed(idx, step)
            }
        }
    }

    fn stop_if_needed(&mut self, idx: usize, step: &RunbookStep) -> bool {
        if should_stop_on_failure(step) {
            push_remaining_stopped_steps(&mut self.steps_out, &self.steps[idx + 1..], step);
            true
        } else {
            false
        }
    }

    fn finish(self) -> (Vec<Value>, Vec<String>, usize) {
        (self.steps_out, self.anomalies, self.executed_count)
    }
}

fn should_stop_on_failure(step: &RunbookStep) -> bool {
    !step.on_failure.trim().eq_ignore_ascii_case("continue")
}

/// Strictly enforces Conch's read-only scheduler safety invariant for a single Runbook step.
/// Only read-only, non-approval command steps whose command passes both `is_sensitive_command`
/// and `is_session_readonly_inspect` are permitted to run unattended.
pub(crate) fn check_runbook_step_readonly(step: &RunbookStep) -> Result<(), String> {
    if !step.read_only {
        return Err("非只读步骤（readOnly=false），定时任务已安全跳过".into());
    }
    if step.require_approval {
        return Err("需人工审批步骤（requireApproval=true），后台定时任务已安全跳过".into());
    }
    match step.kind.trim() {
        "shell" | "k8s" | "docker" | "probe" | "assert" | "verify" => {}
        "approval" => return Err("人工审批步骤不支持后台自动执行，已跳过".into()),
        "ai_analyze" => return Err("AI 分析步骤不支持作为命令执行，已跳过".into()),
        "mcp" => return Err("MCP 工具步骤不支持后台定时自动执行，已跳过".into()),
        "action" => return Err("变更动作步骤不允许在只读计划任务中执行，已跳过".into()),
        other => return Err(format!("步骤类型「{other}」不支持定时任务自动执行，已跳过")),
    }
    let cmd = step.command.trim();
    if cmd.is_empty() {
        return Err("步骤命令为空，已跳过".into());
    }
    if agent_policy::is_sensitive_command(cmd) {
        return Err("命令涉及敏感凭据或受保护路径，已安全拦截".into());
    }
    if !agent_policy::is_session_readonly_inspect(cmd) {
        return Err("命令未通过 Conch 只读白名单检查，已安全跳过".into());
    }
    Ok(())
}

/// Topologically orders runbook steps and splits them into strictly read-only executable steps
/// versus safely skipped steps with explicit redacted reasons.
pub(crate) fn plan_readonly_runbook_steps(
    runbook: &StructuredRunbook,
) -> Result<RunbookExecPlan, String> {
    let ordered = runbooks::topo_sort_steps(&runbook.steps)?;
    let mut executable = Vec::new();
    let mut skipped = Vec::new();
    for step in ordered {
        match check_runbook_step_readonly(&step) {
            Ok(()) => executable.push(step),
            Err(reason) => skipped.push(SkippedRunbookStep {
                step_id: step.id.clone(),
                title: redact_sensitive(&step.title),
                kind: step.kind.clone(),
                reason: redact_sensitive(&reason),
            }),
        }
    }
    Ok(RunbookExecPlan {
        executable,
        skipped,
    })
}

/// Pure step output evaluator: checks exit code and optional `expected_pattern` (bounded regex
/// with literal substring fallback). Always redacts sensitive values in returned messages.
pub(crate) fn evaluate_runbook_step_output(
    target_label: &str,
    step: &RunbookStep,
    exit_code: Option<i32>,
    output: &str,
) -> Option<String> {
    let safe_title = redact_sensitive(&step.title);
    if exit_code.is_some_and(|c| c != 0) {
        return Some(format!(
            "{target_label} / {safe_title}: 命令返回非零退出码 {}",
            exit_code.unwrap_or(-1)
        ));
    }
    if let Some(pat) = step
        .expected_pattern
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let matched = match regex::RegexBuilder::new(pat).size_limit(1 << 20).build() {
            Ok(re) => re.is_match(output),
            Err(_) => output.contains(pat),
        };
        if !matched {
            let safe_pat = redact_sensitive(pat);
            return Some(format!(
                "{target_label} / {safe_title}: 输出未匹配期望模式「{safe_pat}」"
            ));
        }
    }
    None
}

fn push_remaining_stopped_steps(
    steps_out: &mut Vec<Value>,
    remaining: &[RunbookStep],
    failed_step: &RunbookStep,
) {
    let failed_title = redact_sensitive(&failed_step.title);
    for rem in remaining {
        steps_out.push(json!({
            "stepId": rem.id,
            "title": redact_sensitive(&rem.title),
            "kind": rem.kind,
            "status": "skipped",
            "reason": format!("前置步骤「{failed_title}」失败（onFailure=stop），已中止后续步骤"),
        }));
    }
}

fn skipped_steps_to_json(skipped: &[SkippedRunbookStep]) -> Vec<Value> {
    skipped
        .iter()
        .map(|s| {
            json!({
                "stepId": s.step_id,
                "title": s.title,
                "kind": s.kind,
                "reason": s.reason,
            })
        })
        .collect()
}

struct RunbookCtx<'a> {
    runbook: &'a StructuredRunbook,
    safe_rb_name: &'a str,
    plan: &'a RunbookExecPlan,
    skipped_json: Vec<Value>,
    skipped_note: &'a str,
    step_timeout: u64,
}

async fn run_runbook_local(
    app: &AppHandle,
    mgr: &SessionManager,
    ctx: RunbookCtx<'_>,
    existing_local: Option<crate::mcp::McpSessionInfo>,
) -> ExecOutcome {
    let RunbookCtx {
        runbook,
        safe_rb_name,
        plan,
        skipped_json,
        skipped_note,
        step_timeout,
    } = ctx;
    let mut tracker = TargetStepTracker::new("local", &plan.executable);

    for (idx, step) in plan.executable.iter().enumerate() {
        let safe_title = redact_sensitive(&step.title);
        if let Err(reason) = check_runbook_step_readonly(step) {
            let safe_reason = redact_sensitive(&reason);
            let msg = format!("local / {safe_title}: {safe_reason}");
            if tracker.record_blocked(idx, step, msg, safe_reason) {
                break;
            }
            continue;
        }
        let cmd = step.command.trim();
        let denial = {
            let store_state = app.state::<Mutex<Store>>();
            store_state.lock().ok().and_then(|store| {
                if let Some(ref s) = existing_local {
                    agent_policy::check_denial(&store, mgr, &s.sid, cmd)
                        .ok()
                        .flatten()
                } else {
                    agent_policy::check_host_denial(&store, 0, cmd).err()
                }
            })
        };
        if let Some(reason) = denial {
            let safe_reason = redact_sensitive(&reason);
            let msg = format!("local / {safe_title}: 安全策略拦截 ({safe_reason})");
            if tracker.record_blocked(idx, step, msg, safe_reason) {
                break;
            }
            continue;
        }

        let exec_res = if let Some(ref s) = existing_local {
            mgr.exec(&s.sid, cmd, step_timeout, &next_exec_id("rb"))
                .await
                .map(|r| (r.output, r.code, r.duration_ms))
        } else {
            run_local_readonly_direct(cmd, step_timeout).await
        };
        let outcome = match exec_res {
            Ok((output, exit_code, duration_ms)) => StepRunOutcome::Executed {
                output,
                exit_code,
                duration_ms,
                interrupted: false,
            },
            Err(err) => StepRunOutcome::Failed(err),
        };
        if tracker.record_outcome(idx, step, outcome) {
            break;
        }
    }

    let (steps_out, anomalies, executed_count) = tracker.finish();
    let target_entry = json!({
        "label": "local",
        "connection": if existing_local.is_some() { "active_session" } else { "local_direct" },
        "steps": steps_out,
    });
    let detail = json!({
        "runbookId": runbook.id,
        "runbookName": safe_rb_name,
        "executedStepCount": executed_count,
        "skippedSteps": skipped_json,
        "results": [target_entry],
        "anomalies": anomalies,
    });
    if anomalies.is_empty() {
        ExecOutcome {
            status: "ok",
            summary: format!(
                "Runbook「{safe_rb_name}」已在本机执行 {executed_count} 个只读步骤，全部通过。{skipped_note}"
            ),
            detail,
            snapshots: Vec::new(),
        }
    } else if executed_count == 0 {
        ExecOutcome {
            status: "error",
            summary: format!(
                "Runbook「{safe_rb_name}」本机执行失败：{}",
                anomalies.iter().take(3).cloned().collect::<Vec<_>>().join("；")
            ),
            detail,
            snapshots: Vec::new(),
        }
    } else {
        ExecOutcome {
            status: "anomaly",
            summary: format!(
                "Runbook「{safe_rb_name}」在本机发现 {} 项异常：{}{skipped_note}",
                anomalies.len(),
                anomalies.iter().take(3).cloned().collect::<Vec<_>>().join("；")
            ),
            detail,
            snapshots: Vec::new(),
        }
    }
}

async fn run_active_ssh_target(
    app: &AppHandle,
    mgr: &SessionManager,
    session: &crate::mcp::McpSessionInfo,
    steps: &[RunbookStep],
    step_timeout: u64,
) -> (Value, Vec<String>, usize) {
    let mut tracker = TargetStepTracker::new(&session.label, steps);
    for (idx, step) in steps.iter().enumerate() {
        let safe_title = redact_sensitive(&step.title);
        if let Err(reason) = check_runbook_step_readonly(step) {
            let safe_reason = redact_sensitive(&reason);
            let msg = format!("{} / {safe_title}: {safe_reason}", session.label);
            if tracker.record_blocked(idx, step, msg, safe_reason) {
                break;
            }
            continue;
        }
        let cmd = step.command.trim();
        let denial = {
            let store_state = app.state::<Mutex<Store>>();
            store_state.lock().ok().and_then(|store| {
                agent_policy::check_denial(&store, mgr, &session.sid, cmd)
                    .ok()
                    .flatten()
            })
        };
        if let Some(reason) = denial {
            let safe_reason = redact_sensitive(&reason);
            let msg = format!(
                "{} / {safe_title}: 安全策略拦截 ({safe_reason})",
                session.label
            );
            if tracker.record_blocked(idx, step, msg, safe_reason) {
                break;
            }
            continue;
        }
        let outcome = match mgr.exec(&session.sid, cmd, step_timeout, &next_exec_id("rb")).await {
            Ok(res) => StepRunOutcome::Executed {
                output: res.output,
                exit_code: res.code,
                duration_ms: res.duration_ms,
                interrupted: false,
            },
            Err(err) => StepRunOutcome::Failed(err),
        };
        if tracker.record_outcome(idx, step, outcome) {
            break;
        }
    }
    let (steps_out, host_anomalies, executed) = tracker.finish();
    let entry = json!({
        "sid": session.sid,
        "hostId": session.host_id,
        "label": session.label,
        "connection": "active_session",
        "steps": steps_out,
    });
    (entry, host_anomalies, executed)
}

enum EphemeralPrep {
    Ready {
        label: String,
        snaps: Vec<ephemeral_ssh::UnattendedHopSnapshot>,
        step_denials: Vec<Option<String>>,
    },
    AllBlocked {
        label: String,
        anomalies: Vec<String>,
        steps_out: Vec<Value>,
    },
    Error {
        label: String,
        err: String,
    },
}

fn prepare_ephemeral_host(
    app: &AppHandle,
    host_id: i64,
    steps: &[RunbookStep],
) -> EphemeralPrep {
    let store_state = app.state::<Mutex<Store>>();
    let store = match store_state.lock() {
        Ok(s) => s,
        Err(e) => {
            return EphemeralPrep::Error {
                label: format!("host#{host_id}"),
                err: e.to_string(),
            }
        }
    };
    let label = store
        .host_by_id(host_id)
        .map(|h| h.alias)
        .unwrap_or_else(|_| format!("host#{host_id}"));
    let mut step_denials: Vec<Option<String>> = Vec::with_capacity(steps.len());
    let mut any_will_run = false;
    for step in steps {
        match agent_policy::check_host_denial(&store, host_id, step.command.trim()) {
            Ok(()) => {
                step_denials.push(None);
                any_will_run = true;
            }
            Err(reason) => {
                step_denials.push(Some(redact_sensitive(&reason)));
                if should_stop_on_failure(step) {
                    break;
                }
            }
        }
    }
    if !any_will_run {
        let mut tracker = TargetStepTracker::new(&label, steps);
        for (idx, denial) in step_denials.into_iter().enumerate() {
            let step = &steps[idx];
            if let Some(reason) = denial {
                let msg = format!(
                    "{label} / {}: 安全策略拦截 ({reason})",
                    redact_sensitive(&step.title)
                );
                if tracker.record_blocked(idx, step, msg, reason) {
                    break;
                }
            }
        }
        let (steps_out, anomalies, _) = tracker.finish();
        return EphemeralPrep::AllBlocked {
            label,
            anomalies,
            steps_out,
        };
    }

    let full_denials: Vec<Option<String>> = steps
        .iter()
        .map(|st| {
            agent_policy::check_host_denial(&store, host_id, st.command.trim())
                .err()
                .map(|r| redact_sensitive(&r))
        })
        .collect();
    match ephemeral_ssh::resolve_unattended_chain_snapshots(&store, host_id) {
        Ok(snaps) => EphemeralPrep::Ready {
            label,
            snaps,
            step_denials: full_denials,
        },
        Err(err) => EphemeralPrep::Error {
            label,
            err: redact_sensitive(&err),
        },
    }
}

async fn run_ephemeral_ssh_target(
    app: &AppHandle,
    host_id: i64,
    steps: &[RunbookStep],
    step_timeout: u64,
    deadline: Duration,
) -> (Value, Vec<String>, usize, bool) {
    let (label, snaps, step_denials) = match prepare_ephemeral_host(app, host_id, steps) {
        EphemeralPrep::Ready {
            label,
            snaps,
            step_denials,
        } => (label, snaps, step_denials),
        EphemeralPrep::Error { label, err } => {
            return (
                ephemeral_error_entry(host_id, &label, &err),
                vec![format!("{label}: {err}")],
                0,
                false,
            );
        }
        EphemeralPrep::AllBlocked {
            label,
            anomalies,
            steps_out,
        } => {
            return (
                json!({
                    "hostId": host_id,
                    "label": label,
                    "connection": "ephemeral_ssh",
                    "blocked": true,
                    "steps": steps_out,
                }),
                anomalies,
                0,
                false,
            );
        }
    };

    let chain = match ephemeral_ssh::hydrate_unattended_chain(snaps).await {
        Ok(c) => c,
        Err(err) => {
            let safe_err = redact_sensitive(&err);
            return (
                ephemeral_error_entry(host_id, &label, &safe_err),
                vec![format!("{label}: {safe_err}")],
                0,
                false,
            );
        }
    };

    let permit = match acquire_ssh_permit(app).await {
        Ok(p) => p,
        Err(err) => {
            let safe_err = redact_sensitive(&err);
            return (
                ephemeral_error_entry(host_id, &label, &safe_err),
                vec![format!("{label}: {safe_err}")],
                0,
                false,
            );
        }
    };

    let steps_for_task = steps.to_vec();
    let label_for_task = label.clone();
    let exec_res = ephemeral_ssh::with_ephemeral_ssh(chain, deadline, |handle, cancel| async move {
        let mut tracker = TargetStepTracker::new(&label_for_task, &steps_for_task);
        for (idx, step) in steps_for_task.iter().enumerate() {
            let safe_title = redact_sensitive(&step.title);
            if let Err(reason) = check_runbook_step_readonly(step) {
                let safe_reason = redact_sensitive(&reason);
                let msg = format!("{label_for_task} / {safe_title}: {safe_reason}");
                if tracker.record_blocked(idx, step, msg, safe_reason) {
                    break;
                }
                continue;
            }
            if let Some(reason) = step_denials.get(idx).and_then(Option::as_ref) {
                let msg = format!("{label_for_task} / {safe_title}: 安全策略拦截 ({reason})");
                if tracker.record_blocked(idx, step, msg, reason.clone()) {
                    break;
                }
                continue;
            }
            let started = Instant::now();
            let outcome = match ssh::exec_once(&handle, step.command.trim(), step_timeout, &cancel).await {
                Ok((output, code, interrupted, _truncated)) => StepRunOutcome::Executed {
                    output,
                    exit_code: code.map(|c| c as i32),
                    duration_ms: started.elapsed().as_millis() as u64,
                    interrupted,
                },
                Err(err) => StepRunOutcome::Failed(err),
            };
            if tracker.record_outcome(idx, step, outcome) {
                break;
            }
        }
        Ok(tracker.finish())
    })
    .await;
    drop(permit);

    match exec_res {
        Ok((steps_out, host_anomalies, host_exec_count)) => (
            json!({
                "hostId": host_id,
                "label": label,
                "connection": "ephemeral_ssh",
                "steps": steps_out,
            }),
            host_anomalies,
            host_exec_count,
            true,
        ),
        Err(err) => {
            let safe_err = redact_sensitive(&err);
            (
                ephemeral_error_entry(host_id, &label, &safe_err),
                vec![format!("{label}: {safe_err}")],
                0,
                false,
            )
        }
    }
}

pub(in crate::scheduler) async fn run_runbook(app: &AppHandle, job: &ScheduledJobRow) -> ExecOutcome {
    let runbook_id = job
        .action_payload
        .get("runbookId")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    if runbook_id.is_empty() {
        return ExecOutcome {
            status: "error",
            summary: "Runbook 巡检缺少 runbookId 配置。".into(),
            detail: json!({ "error": "missing_runbook_id" }),
            snapshots: Vec::new(),
        };
    }

    let loaded = {
        let store_state = app.state::<Mutex<Store>>();
        let out = match store_state.lock() {
            Ok(store) => runbooks::load_runbook_by_id(&store, runbook_id),
            Err(e) => Err(e.to_string()),
        };
        out
    };
    let runbook = match loaded {
        Ok(Some(rb)) => rb,
        Ok(None) => {
            let safe_id = redact_sensitive(runbook_id);
            return ExecOutcome {
                status: "error",
                summary: format!("找不到指定的 Runbook（ID: {safe_id}），请确认未删除。"),
                detail: json!({ "runbookId": safe_id, "error": "runbook_not_found" }),
                snapshots: Vec::new(),
            };
        }
        Err(err) => {
            let safe_err = redact_sensitive(&err);
            return ExecOutcome {
                status: "error",
                summary: format!("加载 Runbook 失败：{safe_err}"),
                detail: json!({ "runbookId": redact_sensitive(runbook_id), "error": safe_err }),
                snapshots: Vec::new(),
            };
        }
    };

    let safe_rb_name = redact_sensitive(&runbook.name);
    let plan = match plan_readonly_runbook_steps(&runbook) {
        Ok(p) => p,
        Err(err) => {
            let safe_err = redact_sensitive(&err);
            return ExecOutcome {
                status: "error",
                summary: format!("Runbook「{safe_rb_name}」DAG 校验失败：{safe_err}"),
                detail: json!({
                    "runbookId": runbook.id,
                    "runbookName": safe_rb_name,
                    "error": safe_err,
                }),
                snapshots: Vec::new(),
            };
        }
    };

    let skipped_json = skipped_steps_to_json(&plan.skipped);
    if plan.executable.is_empty() {
        return ExecOutcome {
            status: "error",
            summary: format!(
                "Runbook「{safe_rb_name}」没有可安全执行的只读步骤（已跳过 {} 个非只读或未通过白名单的步骤）。",
                plan.skipped.len()
            ),
            detail: json!({
                "runbookId": runbook.id,
                "runbookName": safe_rb_name,
                "executedStepCount": 0,
                "skippedSteps": skipped_json,
                "results": [],
                "anomalies": [format!("Runbook「{safe_rb_name}」不包含可执行的只读步骤")],
            }),
            snapshots: Vec::new(),
        };
    }

    let step_timeout = job
        .action_payload
        .get("timeoutSecs")
        .and_then(Value::as_u64)
        .unwrap_or(15)
        .clamp(1, 25);

    let mgr = app.state::<SessionManager>();
    let sessions = match mgr.mcp_sessions() {
        Ok(list) => list,
        Err(err) => {
            let safe_err = redact_sensitive(&err);
            return ExecOutcome {
                status: "error",
                summary: format!("读取活动会话失败：{safe_err}"),
                detail: json!({
                    "runbookId": runbook.id,
                    "runbookName": safe_rb_name,
                    "error": safe_err,
                }),
                snapshots: Vec::new(),
            };
        }
    };

    let skipped_note = if plan.skipped.is_empty() {
        String::new()
    } else {
        format!("（已安全跳过 {} 个非只读/不支持步骤）", plan.skipped.len())
    };

    if job.target_kind == "local" {
        let existing_local = sessions.into_iter().find(|s| s.kind == "local");
        return run_runbook_local(
            app,
            &mgr,
            RunbookCtx {
                runbook: &runbook,
                safe_rb_name: &safe_rb_name,
                plan: &plan,
                skipped_json,
                skipped_note: &skipped_note,
                step_timeout,
            },
            existing_local,
        )
        .await;
    }

    let ssh_sessions: Vec<_> = sessions.into_iter().filter(|s| s.kind == "ssh").collect();
    let (active_sessions, offline_host_ids) = partition_ssh_targets(ssh_sessions, job);

    if active_sessions.is_empty() && offline_host_ids.is_empty() {
        return ExecOutcome {
            status: "error",
            summary: if on_demand_ssh_enabled(job) && !job.target_ids.is_empty() {
                "未找到匹配的活动 SSH 会话或可按需连接的已保存主机。".into()
            } else {
                "未找到已连接的 SSH 目标会话，本次 Runbook 巡检跳过（请先连接目标主机）。".into()
            },
            detail: json!({
                "runbookId": runbook.id,
                "runbookName": safe_rb_name,
                "matchedSessions": 0,
                "targetIds": job.target_ids,
                "skippedSteps": skipped_json,
            }),
            snapshots: Vec::new(),
        };
    }

    let mut anomalies = Vec::new();
    let mut target_results = Vec::new();
    let mut connected_count = 0usize;
    let mut total_executed_steps = 0usize;

    for session in &active_sessions {
        connected_count += 1;
        let (entry, host_anomalies, executed) =
            run_active_ssh_target(app, &mgr, session, &plan.executable, step_timeout).await;
        total_executed_steps += executed;
        anomalies.extend(host_anomalies);
        target_results.push(entry);
    }

    let deadline = Duration::from_secs(
        ((plan.executable.len() as u64)
            .saturating_mul(step_timeout)
            .saturating_add(15))
        .clamp(20, 180),
    );

    for host_id in offline_host_ids {
        let (entry, host_anomalies, executed, connected) =
            run_ephemeral_ssh_target(app, host_id, &plan.executable, step_timeout, deadline).await;
        if connected {
            connected_count += 1;
        }
        total_executed_steps += executed;
        anomalies.extend(host_anomalies);
        target_results.push(entry);
    }

    let total_targets = target_results.len();
    let detail = json!({
        "runbookId": runbook.id,
        "runbookName": safe_rb_name,
        "executedStepCount": total_executed_steps,
        "skippedSteps": skipped_json,
        "results": target_results,
        "anomalies": anomalies,
    });
    if anomalies.is_empty() {
        ExecOutcome {
            status: "ok",
            summary: format!(
                "Runbook「{safe_rb_name}」已在 {total_targets} 台主机完成只读步骤巡检，均通过。{skipped_note}"
            ),
            detail,
            snapshots: Vec::new(),
        }
    } else if connected_count == 0 {
        ExecOutcome {
            status: "error",
            summary: format!(
                "Runbook「{safe_rb_name}」巡检失败（共 {total_targets} 台目标）：{}",
                anomalies.iter().take(3).cloned().collect::<Vec<_>>().join("；")
            ),
            detail,
            snapshots: Vec::new(),
        }
    } else {
        ExecOutcome {
            status: "anomaly",
            summary: format!(
                "Runbook「{safe_rb_name}」发现 {} 项异常（共 {total_targets} 台主机）：{}{skipped_note}",
                anomalies.len(),
                anomalies.iter().take(3).cloned().collect::<Vec<_>>().join("；")
            ),
            detail,
            snapshots: Vec::new(),
        }
    }
}
