//! Local read-only scheduled inspection engine with wake catch-up, desktop notifications,
//! Keychain-backed Webhook delivery (Feishu/DingTalk/WeCom/Slack/Generic), and optional AI briefs.

mod actions;
pub(crate) mod actions_local_kube;
mod commands;
pub mod cron;
pub(crate) mod ephemeral_ssh;
pub mod notify;
pub mod notify_channels;
pub mod templates;
pub use commands::*;

use crate::{
    agent_policy, batch, kube, monitor,
    preferences::Profile,
    secrets,
    store::{
        NewMetricSnapshot, ScheduledJobInput, ScheduledJobRow, ScheduledRunRow, Store,
        WebhookChannelRow,
    },
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::HashSet,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, Mutex,
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_notification::NotificationExt;
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;

pub const TRAY_MINIMIZE_SETTING_KEY: &str = "tray.minimize_to_tray.v1";
const MAX_CONCURRENT_EPHEMERAL_SSH: usize = 3;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrayPrefs {
    pub minimize_to_tray: bool,
}

pub struct SchedulerState {
    cancel: Mutex<Option<CancellationToken>>,
    handle: tokio::sync::Mutex<Option<tauri::async_runtime::JoinHandle<()>>>,
    in_flight: Arc<Mutex<HashSet<String>>>,
    minimize_to_tray: Arc<AtomicBool>,
    ssh_sem: Arc<Semaphore>,
}

impl Default for SchedulerState {
    fn default() -> Self {
        Self {
            cancel: Mutex::new(None),
            handle: tokio::sync::Mutex::new(None),
            in_flight: Arc::new(Mutex::new(HashSet::new())),
            minimize_to_tray: Arc::new(AtomicBool::new(true)),
            ssh_sem: Arc::new(Semaphore::new(MAX_CONCURRENT_EPHEMERAL_SSH)),
        }
    }
}

impl SchedulerState {
    pub(super) fn ssh_semaphore(&self) -> Arc<Semaphore> {
        self.ssh_sem.clone()
    }

    pub fn running_jobs_count(&self) -> usize {
        self.in_flight
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .len()
    }
}

/// RAII guard guaranteeing `job_id` is removed from `in_flight` on every exit or panic path.
struct InFlightGuard {
    set: Arc<Mutex<HashSet<String>>>,
    job_id: String,
}

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.set.lock() {
            guard.remove(&self.job_id);
        }
    }
}

pub(super) struct ExecOutcome {
    pub status: &'static str,
    pub summary: String,
    pub detail: Value,
    pub snapshots: Vec<NewMetricSnapshot>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AlertDecision {
    pub should_notify: bool,
    pub next_consecutive: i64,
    pub next_last_alert_at: Option<i64>,
    pub suppressed_reason: Option<&'static str>,
}

/// Pure alert deduplication & cooldown evaluator.
///
/// - Clamps `consecutive_threshold` to `1..=20` and `cooldown_secs` to `0..=604_800`.
/// - `ok` resets `next_consecutive = 0` while preserving `last_alert_at`.
/// - `anomaly` / `error` increments `next_consecutive`; for `on_anomaly` scheduled/catchup runs,
///   notifies only once `next_consecutive >= threshold` AND cooldown has elapsed.
/// - Manual runs (`trigger_kind == "manual"`) keep user-requested test visibility (no silent
///   suppression) without perturbing scheduled streak/cooldown state on anomaly.
#[allow(clippy::too_many_arguments)]
pub(crate) fn evaluate_alert_dispatch(
    notify_policy: &str,
    status: &str,
    trigger_kind: &str,
    prev_consecutive: i64,
    consecutive_threshold: i64,
    cooldown_secs: i64,
    last_alert_at: Option<i64>,
    now: i64,
) -> AlertDecision {
    let threshold = consecutive_threshold.clamp(1, 20);
    let cooldown = cooldown_secs.clamp(0, 604_800);
    let prev = prev_consecutive.max(0);

    if status == "ok" {
        return AlertDecision {
            should_notify: notify_policy == "always",
            next_consecutive: 0,
            next_last_alert_at: last_alert_at,
            suppressed_reason: None,
        };
    }

    if trigger_kind == "manual" {
        return AlertDecision {
            should_notify: matches!(notify_policy, "on_anomaly" | "always"),
            next_consecutive: prev,
            next_last_alert_at: last_alert_at,
            suppressed_reason: None,
        };
    }

    let next_consecutive = prev.saturating_add(1);
    match notify_policy {
        "always" => AlertDecision {
            should_notify: true,
            next_consecutive,
            next_last_alert_at: Some(now),
            suppressed_reason: None,
        },
        "on_anomaly" => {
            if next_consecutive < threshold {
                AlertDecision {
                    should_notify: false,
                    next_consecutive,
                    next_last_alert_at: last_alert_at,
                    suppressed_reason: Some("threshold_not_met"),
                }
            } else if cooldown > 0
                && last_alert_at.is_some_and(|t| now.saturating_sub(t) < cooldown)
            {
                AlertDecision {
                    should_notify: false,
                    next_consecutive,
                    next_last_alert_at: last_alert_at,
                    suppressed_reason: Some("cooldown_active"),
                }
            } else {
                AlertDecision {
                    should_notify: true,
                    next_consecutive,
                    next_last_alert_at: Some(now),
                    suppressed_reason: None,
                }
            }
        }
        _ => AlertDecision {
            should_notify: false,
            next_consecutive,
            next_last_alert_at: last_alert_at,
            suppressed_reason: None,
        },
    }
}

pub(crate) use notify_channels::{is_in_quiet_hours, parse_hhmm_minutes};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AlertDecisionV2 {
    pub should_notify: bool,
    pub is_recovery: bool,
    pub effective_status: &'static str,
    pub next_consecutive: i64,
    pub next_last_alert_at: Option<i64>,
    pub suppressed_reason: Option<&'static str>,
}

/// Alerting 2.0 evaluator: adds auto-recovery (`resolved`) transitions and quiet-hours suppression
/// on top of `evaluate_alert_dispatch`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn evaluate_alert_dispatch_v2(
    notify_policy: &str,
    status: &'static str,
    trigger_kind: &str,
    prev_consecutive: i64,
    prev_run_status: Option<&str>,
    consecutive_threshold: i64,
    cooldown_secs: i64,
    last_alert_at: Option<i64>,
    notify_on_recovery: bool,
    in_quiet_hours: bool,
    now: i64,
) -> AlertDecisionV2 {
    let quiet_applies = in_quiet_hours && trigger_kind != "manual";
    if status == "ok" {
        let was_anomalous =
            prev_consecutive > 0 || matches!(prev_run_status, Some("anomaly" | "error"));
        if was_anomalous && notify_on_recovery && notify_policy != "never" {
            return AlertDecisionV2 {
                should_notify: !quiet_applies,
                is_recovery: true,
                effective_status: "resolved",
                next_consecutive: 0,
                next_last_alert_at: last_alert_at,
                suppressed_reason: quiet_applies.then_some("quiet_hours"),
            };
        }
        let want = notify_policy == "always";
        return AlertDecisionV2 {
            should_notify: want && !quiet_applies,
            is_recovery: false,
            effective_status: "ok",
            next_consecutive: 0,
            next_last_alert_at: last_alert_at,
            suppressed_reason: (want && quiet_applies).then_some("quiet_hours"),
        };
    }

    let base = evaluate_alert_dispatch(
        notify_policy,
        status,
        trigger_kind,
        prev_consecutive,
        consecutive_threshold,
        cooldown_secs,
        last_alert_at,
        now,
    );
    if base.should_notify && quiet_applies {
        return AlertDecisionV2 {
            should_notify: false,
            is_recovery: false,
            effective_status: status,
            next_consecutive: base.next_consecutive,
            next_last_alert_at: last_alert_at,
            suppressed_reason: Some("quiet_hours"),
        };
    }
    AlertDecisionV2 {
        should_notify: base.should_notify,
        is_recovery: false,
        effective_status: status,
        next_consecutive: base.next_consecutive,
        next_last_alert_at: base.next_last_alert_at,
        suppressed_reason: base.suppressed_reason,
    }
}

pub(crate) fn now_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

pub(super) fn next_exec_id(prefix: &str) -> String {
    static SEQ: AtomicU64 = AtomicU64::new(1);
    format!("sched-{prefix}-{}", SEQ.fetch_add(1, Ordering::Relaxed))
}

pub fn webhook_secret_key(id: &str) -> String {
    format!("webhook.{id}.url")
}

pub fn webhook_extra_secret_key(id: &str) -> String {
    format!("webhook.{id}.secret")
}

pub(crate) fn validate_job_input(input: &ScheduledJobInput) -> Result<(), String> {
    if input.name.trim().is_empty() {
        return Err("计划任务名称不能为空。".into());
    }
    let q_start = input.quiet_hours_start.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let q_end = input.quiet_hours_end.as_deref().map(str::trim).filter(|s| !s.is_empty());
    match (q_start, q_end) {
        (Some(s), Some(e)) => {
            if parse_hhmm_minutes(s).is_none() || parse_hhmm_minutes(e).is_none() {
                return Err("静默时段必须采用 HH:MM 格式（如 23:00 至 07:00）。".into());
            }
        }
        (None, None) => {}
        _ => return Err("静默时段必须同时配置开始时间与结束时间。".into()),
    }
    cron::validate_schedule(input.schedule_kind.trim(), input.schedule_expr.trim())?;
    if !matches!(
        input.target_kind.trim(),
        "ssh_hosts" | "kube_contexts" | "local"
    ) {
        return Err("目标类型仅支持 ssh_hosts、kube_contexts 或 local。".into());
    }
    if input.target_kind.trim() != "local" {
        let scope_mode = input
            .action_payload
            .get("targetScopeMode")
            .and_then(Value::as_str)
            .unwrap_or("");
        let invalidated = input
            .action_payload
            .get("targetScopeInvalidated")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if scope_mode == "missing" || invalidated || (scope_mode == "specific" && input.target_ids.is_empty()) {
            return Err("指定的巡检目标已失效或为空，请重新选择目标或明确切换为全量范围。".into());
        }
    }
    if !matches!(
        input.notify_policy.trim(),
        "on_anomaly" | "always" | "never"
    ) {
        return Err("通知策略仅支持 on_anomaly、always 或 never。".into());
    }
    match input.action_kind.trim() {
        "batch_checks" => {
            if let Some(arr) = input.action_payload.get("checkIds").and_then(Value::as_array) {
                for item in arr {
                    let id = item.as_str().unwrap_or("");
                    batch::command(id)?;
                }
            }
        }
        "kube_health" => {}
        "readonly_command" => {
            let cmd = input
                .action_payload
                .get("command")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "只读命令巡检必须填写命令内容。".to_string())?;
            if agent_policy::is_sensitive_command(cmd) {
                return Err("命令涉及敏感凭据或受保护路径，计划任务已拒绝保存。".into());
            }
            if !agent_policy::is_session_readonly_inspect(cmd) {
                return Err("计划任务仅允许只读排查命令（须通过 Conch 只读白名单检查）。".into());
            }
        }
        "runbook" => {
            let runbook_id = input
                .action_payload
                .get("runbookId")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "Runbook 巡检必须指定 runbookId。".to_string())?;
            if runbook_id.len() > 120 {
                return Err("Runbook ID 长度无效。".into());
            }
            if !matches!(input.target_kind.trim(), "ssh_hosts" | "local") {
                return Err("Runbook 巡检目标类型仅支持 ssh_hosts 或 local。".into());
            }
        }
        "ops_system_triage" => {}
        _ => {
            return Err(
                "不支持的巡检动作类型（仅支持 batch_checks / kube_health / readonly_command / runbook / ops_system_triage）。"
                    .into(),
            )
        }
    }
    Ok(())
}

/// Validates a `"runbook"` job against the persisted SQLite Runbook definition:
/// ensures the runbook exists, its DAG is acyclic, and it contains at least one
/// executable read-only step passing Conch's read-only command whitelist.
pub(crate) fn validate_runbook_job_in_store(
    store: &Store,
    input: &ScheduledJobInput,
) -> Result<(), String> {
    let runbook_id = input
        .action_payload
        .get("runbookId")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "Runbook 巡检必须指定 runbookId。".to_string())?;
    let rb = crate::runbooks::load_runbook_by_id(store, runbook_id)?
        .ok_or_else(|| format!("找不到指定的 Runbook（ID: {runbook_id}）。"))?;
    let plan = actions::plan_readonly_runbook_steps(&rb)?;
    if plan.executable.is_empty() {
        return Err(format!(
            "Runbook「{}」不包含可安全执行的只读步骤（计划任务仅允许通过只读白名单的步骤）。",
            rb.name
        ));
    }
    Ok(())
}

/// Pure anomaly detector for host resource metrics.
pub(crate) fn detect_metric_anomalies(
    label: &str,
    sample: &monitor::Sample,
    disk_warn_pct: f64,
    mem_warn_pct: f64,
    load_warn_ratio: f64,
) -> Vec<String> {
    let mut issues = Vec::new();
    if let (Some(used), Some(total)) = (sample.disk_used, sample.disk_total) {
        if total > 0.0 {
            let pct = (used / total) * 100.0;
            if pct >= disk_warn_pct {
                issues.push(format!("{label}: 磁盘使用率 {pct:.1}% ≥ {disk_warn_pct:.0}%"));
            }
        }
    }
    if let (Some(used), Some(total)) = (sample.memory_used, sample.memory_total) {
        if total > 0.0 {
            let pct = (used / total) * 100.0;
            if pct >= mem_warn_pct {
                issues.push(format!("{label}: 内存使用率 {pct:.1}% ≥ {mem_warn_pct:.0}%"));
            }
        }
    }
    if let (Some(load), Some(cores)) = (sample.load, sample.cores) {
        if cores > 0.0 {
            let ratio = load / cores;
            if ratio >= load_warn_ratio {
                issues.push(format!(
                    "{label}: 1m 负载 {load:.2} / {cores:.0} 核（{ratio:.2}x ≥ {load_warn_ratio:.1}x）"
                ));
            }
        }
    }
    issues
}

/// Pure anomaly detector for read-only command output.
pub(crate) fn evaluate_command_output(
    label: &str,
    exit_code: Option<i32>,
    output: &str,
    expect_contains: Option<&str>,
    forbid_contains: Option<&str>,
) -> Option<String> {
    if exit_code.is_some_and(|c| c != 0) {
        return Some(format!(
            "{label}: 命令返回非零退出码 {}",
            exit_code.unwrap_or(-1)
        ));
    }
    if let Some(exp) = expect_contains.map(str::trim).filter(|s| !s.is_empty()) {
        if !output.contains(exp) {
            return Some(format!("{label}: 输出未包含期望关键字「{exp}」"));
        }
    }
    if let Some(forbid) = forbid_contains.map(str::trim).filter(|s| !s.is_empty()) {
        if output.contains(forbid) {
            return Some(format!("{label}: 输出命中异常关键字「{forbid}」"));
        }
    }
    None
}

/// Pure anomaly detector for K8s health reports.
pub(crate) fn evaluate_kube_health(
    context: &str,
    report: &kube::health::ClusterHealthReport,
    score_threshold: u8,
) -> Vec<String> {
    let mut issues = Vec::new();
    if report.score < score_threshold {
        issues.push(format!(
            "{context}: 健康评分 {} < 阈值 {}",
            report.score, score_threshold
        ));
    }
    if report.counts.nodes_unhealthy > 0 {
        issues.push(format!("{context}: {} 个异常节点", report.counts.nodes_unhealthy));
    }
    if report.counts.pods_unhealthy > 0 {
        issues.push(format!("{context}: {} 个异常 Pod", report.counts.pods_unhealthy));
    }
    if report.counts.deployments_unhealthy > 0 {
        issues.push(format!(
            "{context}: {} 个未就绪 Deployment",
            report.counts.deployments_unhealthy
        ));
    }
    if report.counts.pvcs_pending > 0 {
        issues.push(format!("{context}: {} 个 Pending PVC", report.counts.pvcs_pending));
    }
    issues
}

async fn load_ai_provider_for_brief(app: &AppHandle) -> Option<(Profile, String)> {
    let chosen = {
        let store_state = app.state::<Mutex<Store>>();
        let store = store_state.lock().ok()?;
        let profiles = crate::preferences::profiles(&store).ok()?;
        let fast_name = store
            .setting_get("agent.routing.v1")
            .ok()
            .flatten()
            .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
            .and_then(|v| {
                v.get("fastProvider")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            });
        fast_name
            .and_then(|name| profiles.iter().find(|p| p.name == name).cloned())
            .or_else(|| {
                store
                    .setting_get("provider.default")
                    .ok()
                    .flatten()
                    .and_then(|raw| serde_json::from_str::<Profile>(&raw).ok())
            })?
    };
    let key = format!("llm.{}.key", chosen.name);
    let api_key = tokio::task::spawn_blocking(move || secrets::get(&key).ok().flatten())
        .await
        .ok()
        .flatten()
        .unwrap_or_default();
    Some((chosen, api_key))
}

pub(super) async fn execute_job(
    app: &AppHandle,
    job: ScheduledJobRow,
    trigger_kind: &str,
) -> Result<ScheduledRunRow, String> {
    let state = app.state::<SchedulerState>();
    let _in_flight_guard = {
        let mut guard = state.in_flight.lock().map_err(|e| e.to_string())?;
        if !guard.insert(job.id.clone()) {
            return Err("该计划任务正在执行中，请稍候。".into());
        }
        InFlightGuard {
            set: state.in_flight.clone(),
            job_id: job.id.clone(),
        }
    };

    let started_at = now_unix_secs();
    // For manual runs, record last_run_at without altering scheduled next_run_at.
    if trigger_kind == "manual" {
        let store_state = app.state::<Mutex<Store>>();
        if let Ok(store) = store_state.lock() {
            let _ = store.scheduled_job_update_state(&job.id, None, Some(started_at), job.next_run_at);
        };
    }

    let mut outcome = match job.action_kind.as_str() {
        "batch_checks" => actions::run_batch_checks(app, &job).await,
        "kube_health" => actions_local_kube::run_kube_health(app, &job).await,
        "readonly_command" => actions::run_readonly_command(app, &job).await,
        "runbook" => actions::run_runbook(app, &job).await,
        "ops_system_triage" => actions::run_ops_system_triage(app, &job).await,
        other => ExecOutcome {
            status: "error",
            summary: format!("不支持的动作类型：{other}"),
            detail: json!({ "error": other }),
            snapshots: Vec::new(),
        },
    };
    let finished_at = now_unix_secs();

    // Atomically re-read fresh dedup state & previous run status from SQLite and persist next state.
    let (fresh_job, decision) = {
        let store_state = app.state::<Mutex<Store>>();
        let store = store_state.lock().map_err(|e| e.to_string())?;
        let fresh = store
            .scheduled_job_get(&job.id)
            .ok()
            .flatten()
            .unwrap_or_else(|| job.clone());
        let prev_status = store.scheduled_last_run_status(&fresh.id).ok().flatten();
        let quiet_now = is_in_quiet_hours(
            fresh.quiet_hours_start.as_deref(),
            fresh.quiet_hours_end.as_deref(),
            chrono::Local::now().time(),
        );
        let decision = evaluate_alert_dispatch_v2(
            &fresh.notify_policy,
            outcome.status,
            trigger_kind,
            fresh.consecutive_anomalies,
            prev_status.as_deref(),
            fresh.consecutive_threshold,
            fresh.cooldown_secs,
            fresh.last_alert_at,
            fresh.notify_on_recovery,
            quiet_now,
            finished_at,
        );
        let _ = store.scheduled_job_update_alert_state(
            &fresh.id,
            decision.next_consecutive,
            decision.next_last_alert_at,
        );
        (fresh, decision)
    };

    if let Some(obj) = outcome.detail.as_object_mut() {
        obj.insert(
            "alertSuppressed".into(),
            json!(decision.suppressed_reason.is_some()),
        );
        if let Some(reason) = decision.suppressed_reason {
            obj.insert("alertSuppressedReason".into(), json!(reason));
        }
        obj.insert("isRecovery".into(), json!(decision.is_recovery));
        obj.insert(
            "consecutiveAnomalies".into(),
            json!(decision.next_consecutive),
        );
        obj.insert(
            "consecutiveThreshold".into(),
            json!(fresh_job.consecutive_threshold.clamp(1, 20)),
        );
        obj.insert(
            "cooldownSecs".into(),
            json!(fresh_job.cooldown_secs.clamp(0, 604_800)),
        );
    }

    if let Some(reason) = decision.suppressed_reason {
        let note = match reason {
            "threshold_not_met" => format!(
                "（告警已抑制：连续异常 {}/{} 次未达阈值）",
                decision.next_consecutive,
                fresh_job.consecutive_threshold.clamp(1, 20)
            ),
            "cooldown_active" => "（告警已抑制：处于冷却窗口内）".to_string(),
            "quiet_hours" => "（告警已抑制：处于静默维护时段内）".to_string(),
            _ => "（告警已抑制）".to_string(),
        };
        outcome.summary.push_str(&note);
    }

    let raw_detail = serde_json::to_string(&outcome.detail).unwrap_or_else(|_| "{}".into());

    // Optional AI brief ONLY when status == "anomaly" and alert is not suppressed (manual runs keep visibility).
    let allow_ai_brief = fresh_job.ai_summary
        && outcome.status == "anomaly"
        && (trigger_kind == "manual" || decision.should_notify);
    let ai_brief = if allow_ai_brief {
        if let Some((profile, api_key)) = load_ai_provider_for_brief(app).await {
            let report = format!("{}\n{}", outcome.summary, raw_detail);
            notify::generate_ai_brief(
                &profile.base_url,
                &api_key,
                &profile.model,
                &fresh_job.name,
                &report,
            )
            .await
        } else {
            None
        }
    } else {
        None
    };

    let mut webhook_errors = Vec::new();
    if decision.should_notify {
        let dispatch_status = decision.effective_status;
        let title = match dispatch_status {
            "anomaly" => format!("Conch 巡检异常：{}", fresh_job.name),
            "error" => format!("Conch 巡检失败：{}", fresh_job.name),
            "resolved" => format!("Conch 巡检恢复：{}", fresh_job.name),
            _ => format!("Conch 巡检正常：{}", fresh_job.name),
        };
        let body = ai_brief
            .as_deref()
            .map(|ai| format!("{}\nAI: {ai}", outcome.summary))
            .unwrap_or_else(|| outcome.summary.clone());
        let _ = app.notification().builder().title(&title).body(&body).show();

        // Dispatch enabled Webhooks with URLs & secrets fetched solely from OS Keychain off the Tokio worker.
        if !fresh_job.webhook_ids.is_empty() {
            let channels: Vec<WebhookChannelRow> = {
                let store_state = app.state::<Mutex<Store>>();
                store_state
                    .lock()
                    .ok()
                    .and_then(|s| s.webhook_channels_list().ok())
                    .unwrap_or_default()
            };
            for wid in &fresh_job.webhook_ids {
                let Some(ch) = channels.iter().find(|c| &c.id == wid && c.enabled) else {
                    continue;
                };
                let url_key = webhook_secret_key(&ch.id);
                let sec_key = webhook_extra_secret_key(&ch.id);
                let secret_res = tokio::task::spawn_blocking(move || {
                    let url = secrets::get(&url_key)?;
                    let sec = secrets::get(&sec_key).ok().flatten();
                    Ok::<(Option<String>, Option<String>), String>((url, sec))
                })
                .await
                .map_err(|e| e.to_string())
                .and_then(|r| r);
                match secret_res {
                    Ok((Some(url), sec)) => {
                        if let Err(err) = notify::send_webhook_v2(
                            &ch.kind,
                            &url,
                            &fresh_job.id,
                            &fresh_job.name,
                            dispatch_status,
                            &outcome.summary,
                            ai_brief.as_deref(),
                            &ch.custom_template,
                            &ch.custom_headers,
                            &ch.extra_config,
                            sec.as_deref(),
                        )
                        .await
                        {
                            webhook_errors.push(format!("{}: {err}", ch.name));
                        }
                    }
                    Ok((None, _)) => {
                        webhook_errors.push(format!("{}: 系统钥匙串中缺少 Webhook URL", ch.name));
                    }
                    Err(err) => {
                        webhook_errors.push(format!("{}: 读取钥匙串失败 ({err})", ch.name));
                    }
                }
            }
        }
    }

    if !webhook_errors.is_empty() {
        if let Some(obj) = outcome.detail.as_object_mut() {
            obj.insert("webhookErrors".into(), json!(webhook_errors));
        }
        outcome.summary.push_str(&format!(
            "（Webhook 推送失败：{}）",
            webhook_errors.join("；")
        ));
    }

    let detail_json = serde_json::to_string(&outcome.detail).unwrap_or_else(|_| "{}".into());

    let row = {
        let store_state = app.state::<Mutex<Store>>();
        let store = store_state.lock().map_err(|e| e.to_string())?;
        for snap in &outcome.snapshots {
            let _ = store.scheduled_metric_snapshot_add(snap);
        }
        let row = store.scheduled_run_insert(
            &fresh_job.id,
            &fresh_job.name,
            trigger_kind,
            outcome.status,
            &outcome.summary,
            &detail_json,
            ai_brief.as_deref(),
            started_at,
            finished_at,
        )?;
        let audit_cmd = format!("scheduler:{}:{}", fresh_job.action_kind, fresh_job.name);
        let audit_action = match outcome.status {
            "ok" => "scheduler_ok",
            "anomaly" => "scheduler_anomaly",
            _ => "scheduler_error",
        };
        let _ = store.audit_add(0, &audit_cmd, "scheduler", &row.summary, audit_action);
        row
    };

    drop(_in_flight_guard);
    let _ = app.emit("scheduler-run-finished", &row);
    Ok(row)
}

/// Apply a `DueDecision` state transition to SQLite and return `Some(trigger_kind)`
/// when the caller should spawn `execute_job`.
pub(crate) fn apply_due_decision_to_store(
    store: &Store,
    job_id: &str,
    decision: &cron::DueDecision,
    now: i64,
) -> Result<Option<&'static str>, String> {
    match *decision {
        cron::DueDecision::NotDue => Ok(None),
        cron::DueDecision::Expired => {
            store.scheduled_job_update_state(job_id, Some(false), None, None)?;
            Ok(None)
        }
        cron::DueDecision::SkipMissed { next_run_at } => {
            store.scheduled_job_update_state(job_id, None, None, Some(next_run_at))?;
            Ok(None)
        }
        cron::DueDecision::Run {
            trigger_kind,
            next_run_at,
        } => {
            store.scheduled_job_update_state(job_id, None, Some(now), Some(next_run_at))?;
            Ok(Some(trigger_kind))
        }
        cron::DueDecision::RunOnce { trigger_kind } => {
            // Persist `last_run_at = now` first, then auto-disable (`enabled = false, next_run_at = None`)
            // so the one-shot job can never loop even if execution fails or the app restarts.
            store.scheduled_job_update_state(job_id, None, Some(now), None)?;
            store.scheduled_job_update_state(job_id, Some(false), None, None)?;
            Ok(Some(trigger_kind))
        }
    }
}

async fn tick(app: &AppHandle) {
    let now = now_unix_secs();
    let jobs = {
        let store_state = app.state::<Mutex<Store>>();
        let Ok(store) = store_state.lock() else { return };
        store.scheduled_jobs_list().unwrap_or_default()
    };

    for job in jobs {
        if !job.enabled {
            continue;
        }
        if job.next_run_at.is_none() {
            if let Ok(next) = cron::compute_next_run(&job.schedule_kind, &job.schedule_expr, now) {
                let store_state = app.state::<Mutex<Store>>();
                if let Ok(store) = store_state.lock() {
                    let _ = store.scheduled_job_update_state(&job.id, None, None, Some(next));
                };
            } else if job.schedule_kind == "once" {
                let store_state = app.state::<Mutex<Store>>();
                if let Ok(store) = store_state.lock() {
                    let _ = store.scheduled_job_update_state(&job.id, Some(false), None, None);
                };
            }
            continue;
        }
        let Ok(decision) = cron::evaluate_due(
            job.enabled,
            &job.schedule_kind,
            &job.schedule_expr,
            job.catch_up_on_wake,
            job.expires_at,
            job.next_run_at,
            now,
        ) else {
            continue;
        };

        let trigger = {
            let store_state = app.state::<Mutex<Store>>();
            store_state
                .lock()
                .ok()
                .and_then(|store| apply_due_decision_to_store(&store, &job.id, &decision, now).ok())
                .flatten()
        };
        if let Some(trigger_kind) = trigger {
            let app_clone = app.clone();
            let job_clone = job.clone();
            tauri::async_runtime::spawn(async move {
                let _ = execute_job(&app_clone, job_clone, trigger_kind).await;
            });
        }
    }
}

impl SchedulerState {
    pub fn minimize_to_tray(&self) -> bool {
        self.minimize_to_tray.load(Ordering::Relaxed)
    }

    pub fn start(&self, app: AppHandle) {
        let pref = app
            .state::<Mutex<Store>>()
            .lock()
            .ok()
            .and_then(|s| s.setting_get(TRAY_MINIMIZE_SETTING_KEY).ok().flatten())
            .map(|v| v != "false")
            .unwrap_or(true);
        self.minimize_to_tray.store(pref, Ordering::Relaxed);

        let token = CancellationToken::new();
        if let Ok(mut guard) = self.cancel.lock() {
            *guard = Some(token.clone());
        }
        let handle = tauri::async_runtime::spawn(async move {
            tokio::select! {
                _ = token.cancelled() => return,
                _ = tokio::time::sleep(Duration::from_secs(5)) => {}
            }
            tick(&app).await;
            let mut interval = tokio::time::interval(Duration::from_secs(15));
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                tokio::select! {
                    _ = token.cancelled() => break,
                    _ = interval.tick() => tick(&app).await,
                }
            }
        });
        if let Ok(mut guard) = self.handle.try_lock() {
            *guard = Some(handle);
        }
    }

    pub async fn shutdown(&self) {
        if let Ok(mut guard) = self.cancel.lock() {
            if let Some(tok) = guard.take() {
                tok.cancel();
            }
        }
        let handle = self.handle.lock().await.take();
        if let Some(h) = handle {
            let _ = tokio::time::timeout(Duration::from_secs(2), h).await;
        }
    }
}
