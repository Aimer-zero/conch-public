//! Read-only action executors for scheduled inspections (SSH batch checks, K8s health,
//! read-only commands, and read-only DAG runbooks).

mod batch_checks;
mod ops_triage;
mod readonly_cmd;
mod runbook;

pub(super) use batch_checks::run_batch_checks;
pub(super) use ops_triage::run_ops_system_triage;
pub(super) use readonly_cmd::run_readonly_command;
pub(super) use runbook::{plan_readonly_runbook_steps, run_runbook};

use super::SchedulerState;
use crate::{
    monitor,
    store::{NewMetricSnapshot, ScheduledJobRow},
};
use serde_json::{json, Value};
use std::{collections::HashSet, time::Duration};
use tauri::{AppHandle, Manager};

const SSH_PERMIT_WAIT_SECS: u64 = 60;

pub(super) async fn acquire_ssh_permit(app: &AppHandle) -> Result<tokio::sync::OwnedSemaphorePermit, String> {
    let ssh_sem = app.state::<SchedulerState>().ssh_semaphore();
    tokio::time::timeout(
        Duration::from_secs(SSH_PERMIT_WAIT_SECS),
        ssh_sem.acquire_owned(),
    )
    .await
    .map_err(|_| "并发按需 SSH 连接槽位已满，等待超时".to_string())?
    .map_err(|_| "按需 SSH 信号量不可用".to_string())
}

pub(super) fn ephemeral_error_entry(host_id: i64, label: &str, err: &str) -> Value {
    json!({
        "hostId": host_id,
        "label": label,
        "connection": "ephemeral_ssh",
        "error": err,
    })
}

pub(crate) fn extract_host_metric_snapshot(
    job_id: &str,
    host_id: i64,
    label: &str,
    sample: &monitor::Sample,
    sampled_at: i64,
    has_anomaly: bool,
) -> NewMetricSnapshot {
    let disk_pct = sample
        .disk_used
        .zip(sample.disk_total)
        .filter(|(_, t)| *t > 0.0)
        .map(|(u, t)| (u / t) * 100.0);
    let mem_pct = sample
        .memory_used
        .zip(sample.memory_total)
        .filter(|(_, t)| *t > 0.0)
        .map(|(u, t)| (u / t) * 100.0);
    let load_ratio = sample
        .load
        .zip(sample.cores)
        .filter(|(_, c)| *c > 0.0)
        .map(|(l, c)| l / c);
    let target_key = if host_id > 0 {
        format!("host:{host_id}")
    } else {
        format!("session:{label}")
    };
    NewMetricSnapshot {
        job_id: job_id.to_string(),
        target_key,
        target_label: label.to_string(),
        kind: "host".to_string(),
        sampled_at,
        disk_pct,
        mem_pct,
        load_ratio,
        kube_score: None,
        status: if has_anomaly { "anomaly" } else { "ok" }.to_string(),
    }
}

pub(super) fn on_demand_ssh_enabled(job: &ScheduledJobRow) -> bool {
    job.action_payload
        .get("onDemandSsh")
        .and_then(Value::as_bool)
        .unwrap_or(true)
}

pub(crate) fn job_has_invalidated_targets(job: &ScheduledJobRow) -> bool {
    if job.target_kind == "local" {
        return false;
    }
    let mode = job
        .action_payload
        .get("targetScopeMode")
        .and_then(Value::as_str)
        .unwrap_or("");
    if mode == "missing"
        || job
            .action_payload
            .get("targetScopeInvalidated")
            .and_then(Value::as_bool)
            .unwrap_or(false)
    {
        return true;
    }
    mode == "specific" && job.target_ids.is_empty()
}

pub(super) fn partition_ssh_targets(
    ssh_sessions: Vec<crate::mcp::McpSessionInfo>,
    job: &ScheduledJobRow,
) -> (Vec<crate::mcp::McpSessionInfo>, Vec<i64>) {
    if job_has_invalidated_targets(job) {
        return (Vec::new(), Vec::new());
    }
    if job.target_ids.is_empty() || job.target_ids.iter().any(|t| t == "*") {
        return (ssh_sessions, Vec::new());
    }
    let on_demand = on_demand_ssh_enabled(job);
    let mut active = Vec::new();
    let mut seen_sids = HashSet::new();
    let mut offline_hosts = Vec::new();
    let mut seen_hosts = HashSet::new();

    for tid in &job.target_ids {
        if let Some(session) = ssh_sessions.iter().find(|s| {
            let hid = s.host_id.to_string();
            tid == &hid || tid == &s.sid
        }) {
            if seen_sids.insert(session.sid.clone()) {
                active.push(session.clone());
            }
        } else if on_demand {
            if let Ok(hid) = tid.trim().parse::<i64>() {
                if hid > 0 && seen_hosts.insert(hid) {
                    offline_hosts.push(hid);
                }
            }
        }
    }
    (active, offline_hosts)
}
