//! Scheduled cross-layer system triage executor powered by the unified Rust Ops Engine.
//! Runs `conch_system_triage` across hosts/groups, K8s clusters, databases, Redis, MQ,
//! HTTP probes, and service topology graphs, automatically persisting an incident snapshot
//! into `ops_incident_snapshots` so anomalies appear in AI Ops history and trigger alerts.

use crate::{
    ops_engine::{
        auth::CallerAuthContext,
        runner::DesktopOpsRuntime,
        system_triage::{run_system_triage, SystemTriageRequest},
    },
    pty::SessionManager,
    scheduler::ExecOutcome,
    store::{NewMetricSnapshot, ScheduledJobRow, Store},
};
use serde_json::{json, Value};
use std::{
    sync::Mutex,
    time::{SystemTime, UNIX_EPOCH},
};
use tauri::{AppHandle, Manager};
use tokio_util::sync::CancellationToken;

fn now_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

pub(in crate::scheduler) async fn run_ops_system_triage(
    app: &AppHandle,
    job: &ScheduledJobRow,
) -> ExecOutcome {
    let store_state = app.state::<Mutex<Store>>();
    let mgr = app.state::<SessionManager>();
    let profiles = app.state::<crate::kube::aks::Profiles>();

    let auth = {
        let Ok(store) = store_state.lock() else {
            return ExecOutcome {
                status: "error",
                summary: "无法锁定配置库以读取 AI 运维作用域策略。".into(),
                detail: json!({ "error": "store_lock_failed" }),
                snapshots: Vec::new(),
            };
        };
        CallerAuthContext::for_agent(&store)
    };

    let service = job
        .action_payload
        .get("service")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let group = job
        .action_payload
        .get("group")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let env = job
        .action_payload
        .get("env")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let symptom = job
        .action_payload
        .get("symptom")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| Some(format!("定时全栈巡检：{}", job.name)));
    let include_unconfirmed = job
        .action_payload
        .get("includeUnconfirmedTopology")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let timeout_secs = job
        .action_payload
        .get("timeoutSecs")
        .and_then(Value::as_u64)
        .map(|s| s.clamp(10, 60));

    let mut host_ids: Vec<i64> = Vec::new();
    let mut kube_contexts: Vec<String> = Vec::new();
    if job.target_kind == "ssh_hosts" {
        for tid in &job.target_ids {
            if let Ok(id) = tid.trim().parse::<i64>() {
                if id > 0 {
                    host_ids.push(id);
                }
            }
        }
    } else if job.target_kind == "kube_contexts" {
        for tid in &job.target_ids {
            let clean = tid.trim();
            if !clean.is_empty() && clean != "*" {
                kube_contexts.push(clean.to_string());
            }
        }
    }

    let req = SystemTriageRequest {
        service,
        group,
        env,
        symptom,
        host_ids,
        kube_contexts,
        include_unconfirmed_topology: include_unconfirmed,
        timeout_secs,
        ..Default::default()
    };

    let runtime = DesktopOpsRuntime {
        store: store_state.inner(),
        mgr: mgr.inner(),
        profiles: profiles.inner(),
    };

    match run_system_triage(
        store_state.inner(),
        &runtime,
        &auth,
        &req,
        CancellationToken::new(),
    )
    .await
    {
        Ok(report) => {
            let sampled_at = now_unix_secs();
            let mut snapshots = Vec::new();
            if let Some(hosts_rep) = &report.hosts {
                for node in &hosts_rep.nodes {
                    let load_ratio = node
                        .metrics
                        .load_1m
                        .zip(node.metrics.cpu_cores)
                        .filter(|(_, c)| *c > 0)
                        .map(|(l, c)| l / f64::from(c));
                    snapshots.push(NewMetricSnapshot {
                        job_id: job.id.clone(),
                        target_key: format!("host:{}", node.host_id),
                        target_label: format!("{} ({})", node.alias, node.host),
                        kind: "host".into(),
                        sampled_at,
                        disk_pct: node.metrics.max_disk_pct.map(f64::from),
                        mem_pct: node.metrics.mem_used_pct.map(f64::from),
                        load_ratio,
                        kube_score: None,
                        status: if node.status == "healthy" {
                            "ok"
                        } else {
                            "anomaly"
                        }
                        .into(),
                    });
                }
            }
            let status = match report.severity.as_str() {
                "critical" | "warning" => "anomaly",
                _ => "ok",
            };
            let top_issues: Vec<String> = report
                .root_cause_candidates
                .iter()
                .take(4)
                .map(|c| c.title.clone())
                .collect();
            let summary = if top_issues.is_empty() {
                format!("全栈巡检正常（{}，耗时 {}ms）", report.scope_label, report.elapsed_ms)
            } else {
                format!(
                    "全栈巡检发现 {} 项异常（{}）：{}",
                    report.root_cause_candidates.len(),
                    report.scope_label,
                    top_issues.join("；")
                )
            };
            ExecOutcome {
                status,
                summary,
                detail: json!({
                    "incidentId": report.incident_id,
                    "scopeLabel": report.scope_label,
                    "severity": report.severity,
                    "overview": report.overview,
                    "rootCauseCandidates": report.root_cause_candidates.iter().take(6).collect::<Vec<_>>(),
                    "gaps": report.gaps,
                }),
                snapshots,
            }
        }
        Err(err) => ExecOutcome {
            status: "error",
            summary: format!("定时全栈巡检失败：{err}"),
            detail: json!({ "error": err }),
            snapshots: Vec::new(),
        },
    }
}
