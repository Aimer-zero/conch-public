//! Cross-layer System Triage (`conch_system_triage`) & Incident Timeline (`conch_incident_timeline`).
//! Automatically expands targets from confirmed/discovered Service Topology graphs, collects
//! Host Groups, Multi-Cluster K8s, Databases/Redis, MQ, HTTP probes, and Observability alerts
//! in parallel, synthesizes a chronological timeline + evidence-backed root-cause candidates,
//! and explicitly surfaces every permission/metric/collection gap.

use super::{
    auth::{CallerAuthContext, DeniedTarget, HostTargetFilter},
    deep_discovery::{run_deep_discovery, DeepDiscoveryReport},
    kube_triage::{run_kube_cluster_triage, KubeClusterTriageReport},
    runner::OpsRuntime,
    search_logs::{run_search_logs, SearchLogsRequest},
    topology::{resolve_service_targets, ResolvedTopologyTargets},
    triage::{run_group_triage, GroupTriageReport},
};
use crate::{redact::redact_sensitive, sql_client, store::Store};
use rusqlite::params;
use serde::{Deserialize, Serialize};
use std::{
    sync::Mutex,
    time::{Instant, SystemTime, UNIX_EPOCH},
};
use tokio_util::sync::CancellationToken;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SystemTriageRequest {
    #[serde(default)]
    pub service: Option<String>,
    #[serde(default)]
    pub group: Option<String>,
    #[serde(default)]
    pub env: Option<String>,
    #[serde(default)]
    pub symptom: Option<String>,
    #[serde(default)]
    pub since: Option<String>,
    #[serde(default)]
    pub auto_discover: bool,
    #[serde(default)]
    pub deep_diagnosis: bool,
    #[serde(default)]
    pub host_ids: Vec<i64>,
    #[serde(default)]
    pub kube_contexts: Vec<String>,
    #[serde(default)]
    pub db_ids: Vec<String>,
    #[serde(default)]
    pub mq_ids: Vec<String>,
    #[serde(default)]
    pub obs_ids: Vec<String>,
    #[serde(default)]
    pub http_urls: Vec<String>,
    #[serde(default)]
    pub include_unconfirmed_topology: bool,
    #[serde(default)]
    pub timeout_secs: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LayerAssetCheck {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub env: String,
    /// `"healthy" | "warning" | "critical" | "error"`
    pub status: String,
    pub summary: String,
    pub elapsed_ms: u64,
}

fn default_observed_time() -> String {
    "observed_time".into()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IncidentTimelineEvent {
    pub timestamp: String,
    /// `"event_time"` (from real event/log timestamp) | `"observed_time"` (triage discovery time)
    #[serde(default = "default_observed_time")]
    pub time_source: String,
    pub layer: String,
    pub asset: String,
    pub severity: String,
    pub summary: String,
    pub evidence_ref: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EvidenceItem {
    pub layer: String,
    pub asset: String,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RootCauseCandidate {
    pub rank: usize,
    pub title: String,
    /// `"high" | "medium" | "low"`
    pub confidence: String,
    pub category: String,
    pub affected_assets: Vec<String>,
    pub evidence: Vec<EvidenceItem>,
    pub next_checks: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LayerSummaryCounts {
    pub total: usize,
    pub healthy: usize,
    pub warning: usize,
    pub critical: usize,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TriageScopeSnapshot {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub env: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub host_ids: Vec<i64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub kube_contexts: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub db_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mq_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub obs_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub http_urls: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SystemTriageReport {
    pub incident_id: String,
    pub title: String,
    pub scope_label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_scope: Option<TriageScopeSnapshot>,
    pub severity: String,
    pub elapsed_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub topology_used: Option<ResolvedTopologyTargets>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deep_discovery: Option<DeepDiscoveryReport>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub log_diagnosis: Option<serde_json::Value>,
    pub overview: serde_json::Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hosts: Option<GroupTriageReport>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kube: Option<KubeClusterTriageReport>,
    pub databases: Vec<LayerAssetCheck>,
    pub infra: Vec<LayerAssetCheck>,
    pub root_cause_candidates: Vec<RootCauseCandidate>,
    pub timeline: Vec<IncidentTimelineEvent>,
    pub denied: Vec<DeniedTarget>,
    pub gaps: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IncidentSnapshotSummary {
    pub id: String,
    pub title: String,
    pub scope_label: String,
    pub service_id: String,
    pub severity: String,
    pub created_at: String,
    pub report: serde_json::Value,
}

fn parse_since_window_secs(raw: &str) -> Option<i64> {
    let s = raw.trim().to_ascii_lowercase();
    if s.is_empty() {
        return None;
    }
    let (num_str, mult) = if let Some(n) = s.strip_suffix("ms") {
        return n.trim().parse::<i64>().ok().map(|v| (v / 1000).max(1));
    } else if let Some(n) = s.strip_suffix('s') {
        (n, 1i64)
    } else if let Some(n) = s.strip_suffix('m') {
        (n, 60i64)
    } else if let Some(n) = s.strip_suffix('h') {
        (n, 3600i64)
    } else if let Some(n) = s.strip_suffix('d') {
        (n, 86400i64)
    } else {
        return None;
    };
    num_str
        .trim()
        .parse::<i64>()
        .ok()
        .filter(|&v| v > 0)
        .map(|v| v.saturating_mul(mult))
}

fn event_within_window(timestamp: &str, cutoff_unix: i64) -> bool {
    match chrono::DateTime::parse_from_rfc3339(timestamp.trim()) {
        Ok(dt) => dt.timestamp() >= cutoff_unix,
        Err(_) => true,
    }
}

fn now_iso_utc() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

fn new_incident_id() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(1);
    let ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    format!("inc-{ms:x}-{}", SEQ.fetch_add(1, Ordering::Relaxed))
}

async fn check_databases(
    store: &Mutex<Store>,
    auth: &CallerAuthContext,
    explicit_ids: &[String],
    env_filter: Option<&str>,
    deep_diagnosis: bool,
) -> (Vec<LayerAssetCheck>, Vec<DeniedTarget>, Vec<String>) {
    let env_q = env_filter
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(CallerAuthContext::normalize_env);
    let rows = {
        let Ok(s) = store.lock() else {
            return (vec![], vec![], vec!["无法锁定数据库配置库".into()]);
        };
        s.db_connection_list()
            .unwrap_or_default()
            .into_iter()
            .map(|c| {
                let info = crate::mcp::db::build_db_connection_info(&s, &c);
                (c, info)
            })
            .collect::<Vec<_>>()
    };

    let mut targets = Vec::new();
    let mut denied = Vec::new();
    for (c, info) in rows {
        if !explicit_ids.is_empty()
            && !explicit_ids
                .iter()
                .any(|id| id == &c.id || id.eq_ignore_ascii_case(&c.name))
        {
            continue;
        }
        let norm = CallerAuthContext::normalize_env(&info.env);
        if explicit_ids.is_empty() {
            if let Some(eq) = env_q {
                if norm != eq {
                    continue;
                }
            }
        }
        if auth.is_db_allowed(norm, &info.mcp_access) {
            targets.push((c, norm.to_string()));
        } else {
            denied.push(DeniedTarget {
                asset_type: "database".into(),
                id: c.id,
                label: c.name,
                env: norm.into(),
                reason: if info.mcp_access == "disabled" {
                    "该数据库连接已禁止 AI / MCP 访问".into()
                } else {
                    auth.denial_reason_for_env(&info.name, norm)
                },
            });
        }
    }

    let mut gaps = Vec::new();
    if targets.len() > 6 {
        gaps.push(format!(
            "数据库并发检查达到上限（6 个），另有 {} 个未检查。",
            targets.len() - 6
        ));
        targets.truncate(6);
    }

    let mut futs = Vec::with_capacity(targets.len());
    for (c, env) in targets {
        futs.push(Box::pin(async move {
            let t0 = Instant::now();
            let res = tokio::time::timeout(
                std::time::Duration::from_secs(12),
                Box::pin(sql_client::dba::inspect_dba(store, &c.id, "overview", None)),
            )
            .await;
            let elapsed = t0.elapsed().as_millis() as u64;
            match res {
                Ok(Ok(val)) => {
                    let mut severity = "healthy";
                    let mut signals: Vec<String> = Vec::new();
                    for m in &val.metrics {
                        if m.status == "danger" {
                            severity = "critical";
                            signals.push(format!("{}={}", m.label, m.value));
                        } else if m.status == "warn" {
                            if severity != "critical" {
                                severity = "warning";
                            }
                            signals.push(format!("{}={}", m.label, m.value));
                        }
                    }

                    // In deep_diagnosis mode, also run locks / deadlocks / slow (SQL) or replication / slowlog (Redis)
                    if deep_diagnosis {
                        if matches!(c.db_type.as_str(), "mysql" | "postgres") {
                            let (locks_res, slow_res, dl_res) = tokio::join!(
                                Box::pin(tokio::time::timeout(
                                    std::time::Duration::from_secs(10),
                                    sql_client::dba::inspect_dba_ext(store, &c.id, "locks", None, None, Some(5))
                                )),
                                Box::pin(tokio::time::timeout(
                                    std::time::Duration::from_secs(10),
                                    sql_client::dba::inspect_dba_ext(store, &c.id, "slow", None, None, Some(5))
                                )),
                                Box::pin(tokio::time::timeout(
                                    std::time::Duration::from_secs(10),
                                    sql_client::dba::inspect_dba_ext(store, &c.id, "deadlocks", None, None, Some(5))
                                )),
                            );
                            if let Ok(Ok(lr)) = locks_res {
                                if !lr.rows.is_empty() {
                                    if severity != "critical" {
                                        severity = "warning";
                                    }
                                    signals.push(format!("活跃锁事务={}", lr.rows.len()));
                                }
                            }
                            if let Ok(Ok(sr)) = slow_res {
                                if !sr.rows.is_empty() {
                                    if severity != "critical" {
                                        severity = "warning";
                                    }
                                    signals.push(format!("当前慢SQL={}", sr.rows.len()));
                                }
                            }
                            if let Ok(Ok(dl)) = dl_res {
                                let has_dl = dl
                                    .details
                                    .as_ref()
                                    .and_then(|d| d.get("hasDeadlock"))
                                    .and_then(|v| v.as_bool())
                                    .unwrap_or(false);
                                if has_dl {
                                    severity = "critical";
                                    signals.push(dl.summary);
                                }
                            }
                        } else if c.db_type.eq_ignore_ascii_case("redis") {
                            let (repl_res, slow_res) = tokio::join!(
                                Box::pin(tokio::time::timeout(
                                    std::time::Duration::from_secs(8),
                                    sql_client::dba::inspect_dba_ext(store, &c.id, "replication", None, None, Some(5))
                                )),
                                Box::pin(tokio::time::timeout(
                                    std::time::Duration::from_secs(8),
                                    sql_client::dba::inspect_dba_ext(store, &c.id, "redis_slowlog", None, None, Some(5))
                                )),
                            );
                            if let Ok(Ok(rr)) = repl_res {
                                for m in &rr.metrics {
                                    if m.status == "danger" {
                                        severity = "critical";
                                        signals.push(format!("Redis {}={}", m.label, m.value));
                                    }
                                }
                            }
                            if let Ok(Ok(sr)) = slow_res {
                                if !sr.rows.is_empty() {
                                    if severity != "critical" {
                                        severity = "warning";
                                    }
                                    signals.push(format!("Redis SLOWLOG={} 条", sr.rows.len()));
                                }
                            }
                        }
                    }

                    let summary = if signals.is_empty() {
                        format!("{}（{} 项指标正常）", val.summary, val.metrics.len())
                    } else {
                        redact_sensitive(&format!("{} · {}", val.summary, signals.join("；")))
                    };
                    LayerAssetCheck {
                        id: c.id,
                        name: c.name,
                        kind: c.db_type,
                        env,
                        status: severity.into(),
                        summary: summary.chars().take(300).collect(),
                        elapsed_ms: elapsed,
                    }
                }
                Ok(Err(e)) => LayerAssetCheck {
                    id: c.id,
                    name: c.name,
                    kind: c.db_type,
                    env,
                    status: "error".into(),
                    summary: redact_sensitive(&format!("检查失败：{e}")),
                    elapsed_ms: elapsed,
                },
                Err(_) => LayerAssetCheck {
                    id: c.id,
                    name: c.name,
                    kind: c.db_type,
                    env,
                    status: "error".into(),
                    summary: "数据库概览采集超时（12s）".into(),
                    elapsed_ms: elapsed,
                },
            }
        }));
    }

    let checks = futures_util::future::join_all(futs).await;
    (checks, denied, gaps)
}

async fn check_infra(
    store: &Mutex<Store>,
    auth: &CallerAuthContext,
    mq_ids: &[String],
    obs_ids: &[String],
    http_urls: &[String],
    env_filter: Option<&str>,
    has_explicit_objects: bool,
) -> (Vec<LayerAssetCheck>, Vec<DeniedTarget>, Vec<String>) {
    let env_q = env_filter
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(CallerAuthContext::normalize_env);
    let (infras, saved_http) = {
        let Ok(s) = store.lock() else {
            return (vec![], vec![], vec!["无法锁定基础设施配置库".into()]);
        };
        (
            s.infra_connection_list(None).unwrap_or_default(),
            s.http_saved_request_list().unwrap_or_default(),
        )
    };

    let mut denied = Vec::new();
    let mut mq_targets = Vec::new();
    let mut obs_targets = Vec::new();

    for c in infras {
        let norm = CallerAuthContext::normalize_env(&c.env_tag);
        let explicit = (c.category == "mq" && !mq_ids.is_empty())
            || (c.category == "observability" && !obs_ids.is_empty());
        let matches = match c.category.as_str() {
            "mq" => {
                if !mq_ids.is_empty() {
                    mq_ids
                        .iter()
                        .any(|id| id == &c.id || id.eq_ignore_ascii_case(&c.name))
                } else if has_explicit_objects {
                    false
                } else {
                    env_q.is_none_or(|eq| eq == norm)
                }
            }
            "observability" => {
                if !obs_ids.is_empty() {
                    obs_ids
                        .iter()
                        .any(|id| id == &c.id || id.eq_ignore_ascii_case(&c.name))
                } else if has_explicit_objects {
                    false
                } else {
                    env_q.is_none_or(|eq| eq == norm)
                }
            }
            _ => false,
        };
        if !matches && !explicit {
            continue;
        }
        if !matches {
            continue;
        }
        if !auth.is_infra_allowed(norm) {
            denied.push(DeniedTarget {
                asset_type: c.category,
                id: c.id,
                label: c.name.clone(),
                env: norm.into(),
                reason: auth.denial_reason_for_env(&c.name, norm),
            });
            continue;
        }
        if c.category == "mq" {
            mq_targets.push((c, norm.to_string()));
        } else if c.category == "observability" {
            obs_targets.push((c, norm.to_string()));
        }
    }

    let mut urls: Vec<(String, String, String)> = http_urls
        .iter()
        .filter(|u| !u.trim().is_empty())
        .map(|u| ("http-probe".into(), u.trim().to_string(), "custom".into()))
        .collect();
    if urls.is_empty() && !has_explicit_objects {
        for r in saved_http {
            let norm = CallerAuthContext::normalize_env(&r.env_tag);
            if env_q.is_some_and(|eq| eq != norm) {
                continue;
            }
            if !auth.is_infra_allowed(norm) {
                continue;
            }
            if matches!(r.method.to_ascii_uppercase().as_str(), "GET" | "HEAD") {
                urls.push((r.name, r.url, norm.into()));
            }
        }
    }
    mq_targets.truncate(4);
    obs_targets.truncate(4);
    urls.truncate(4);

    let mq_futs = mq_targets.into_iter().map(|(c, env)| async move {
        let t0 = Instant::now();
        let res = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            crate::mq_client::mq_overview_internal(store, &c.id),
        )
        .await;
        let elapsed = t0.elapsed().as_millis() as u64;
        match res {
            Ok(Ok(ov)) => {
                let text = redact_sensitive(&serde_json::to_string(&ov).unwrap_or_default());
                let status = if text.to_ascii_lowercase().contains("error") {
                    "warning"
                } else {
                    "healthy"
                };
                LayerAssetCheck {
                    id: c.id,
                    name: c.name,
                    kind: format!("mq:{}", c.kind),
                    env,
                    status: status.into(),
                    summary: text.chars().take(200).collect(),
                    elapsed_ms: elapsed,
                }
            }
            Ok(Err(e)) => LayerAssetCheck {
                id: c.id,
                name: c.name,
                kind: format!("mq:{}", c.kind),
                env,
                status: "error".into(),
                summary: redact_sensitive(&format!("MQ 巡检失败：{e}")),
                elapsed_ms: elapsed,
            },
            Err(_) => LayerAssetCheck {
                id: c.id,
                name: c.name,
                kind: format!("mq:{}", c.kind),
                env,
                status: "error".into(),
                summary: "MQ 采集超时（10s）".into(),
                elapsed_ms: elapsed,
            },
        }
    });

    let obs_futs = obs_targets.into_iter().map(|(c, env)| async move {
        let t0 = Instant::now();
        let res = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            crate::observability_client::obs_list_alerts_internal(store, &c.id),
        )
        .await;
        let elapsed = t0.elapsed().as_millis() as u64;
        match res {
            Ok(Ok(alerts)) => {
                let firing = alerts
                    .iter()
                    .filter(|a| a.state.eq_ignore_ascii_case("firing"))
                    .count();
                let status = if firing > 0 { "critical" } else { "healthy" };
                LayerAssetCheck {
                    id: c.id,
                    name: c.name,
                    kind: format!("obs:{}", c.kind),
                    env,
                    status: status.into(),
                    summary: if firing > 0 {
                        format!("{} 条活跃告警（Firing）", firing)
                    } else {
                        format!("无活跃告警（共 {} 条规则）", alerts.len())
                    },
                    elapsed_ms: elapsed,
                }
            }
            Ok(Err(e)) => LayerAssetCheck {
                id: c.id,
                name: c.name,
                kind: format!("obs:{}", c.kind),
                env,
                status: "error".into(),
                summary: redact_sensitive(&format!("可观测告警拉取失败：{e}")),
                elapsed_ms: elapsed,
            },
            Err(_) => LayerAssetCheck {
                id: c.id,
                name: c.name,
                kind: format!("obs:{}", c.kind),
                env,
                status: "error".into(),
                summary: "告警查询超时（10s）".into(),
                elapsed_ms: elapsed,
            },
        }
    });

    let http_futs = urls.into_iter().map(|(name, url, env)| async move {
        let t0 = Instant::now();
        let res = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            crate::http_workbench::send_http_internal(
                store,
                &crate::http_workbench::HttpWorkbenchRequest {
                    saved_id: None,
                    method: "GET".into(),
                    url: url.clone(),
                    headers: vec![],
                    body: String::new(),
                    auth_type: "none".into(),
                    auth_secret: None,
                    channel_kind: "direct".into(),
                    ssh_host_id: None,
                    kube_context: String::new(),
                    kube_namespace: String::new(),
                    kube_service: String::new(),
                    kube_port: 0,
                    allow_invalid_certs: false,
                    timeout_secs: Some(8),
                },
            ),
        )
        .await;
        let elapsed = t0.elapsed().as_millis() as u64;
        match res {
            Ok(Ok(resp)) => {
                let status = if resp.status >= 500 {
                    "critical"
                } else if resp.status >= 400 || elapsed >= 2000 {
                    "warning"
                } else {
                    "healthy"
                };
                LayerAssetCheck {
                    id: url.clone(),
                    name,
                    kind: "http_probe".into(),
                    env,
                    status: status.into(),
                    summary: format!("HTTP {} · {}ms · {}", resp.status, elapsed, url),
                    elapsed_ms: elapsed,
                }
            }
            Ok(Err(e)) => LayerAssetCheck {
                id: url.clone(),
                name,
                kind: "http_probe".into(),
                env,
                status: "critical".into(),
                summary: redact_sensitive(&format!("HTTP 探活失败：{e}")),
                elapsed_ms: elapsed,
            },
            Err(_) => LayerAssetCheck {
                id: url.clone(),
                name,
                kind: "http_probe".into(),
                env,
                status: "critical".into(),
                summary: format!("HTTP 探活超时（10s）：{url}"),
                elapsed_ms: elapsed,
            },
        }
    });

    let (mq_res, obs_res, http_res) = tokio::join!(
        futures_util::future::join_all(mq_futs),
        futures_util::future::join_all(obs_futs),
        futures_util::future::join_all(http_futs),
    );
    let mut checks = Vec::new();
    checks.extend(http_res);
    checks.extend(obs_res);
    checks.extend(mq_res);
    (checks, denied, vec![])
}

pub async fn run_system_triage<R: OpsRuntime>(
    store: &Mutex<Store>,
    runtime: &R,
    auth: &CallerAuthContext,
    req: &SystemTriageRequest,
    cancel: CancellationToken,
) -> Result<SystemTriageReport, String> {
    let started = Instant::now();
    let timeout = req.timeout_secs.unwrap_or(20).clamp(8, 60);

    // 1. Expand targets from confirmed (and optionally auto-discovered) Service Topology Graph.
    let topology = if let Some(svc) = req.service.as_deref().filter(|s| !s.trim().is_empty()) {
        resolve_service_targets(store, runtime, auth, svc, req.include_unconfirmed_topology).await?
    } else {
        None
    };

    let mut host_ids = req.host_ids.clone();
    let mut group = req.group.clone();
    let mut kube_contexts = req.kube_contexts.clone();
    let mut db_ids = req.db_ids.clone();
    let mut mq_ids = req.mq_ids.clone();
    let mut obs_ids = req.obs_ids.clone();
    let mut http_urls = req.http_urls.clone();
    let mut gaps = Vec::new();

    if let Some(ref topo) = topology {
        if host_ids.is_empty() {
            host_ids = topo.host_ids.clone();
        }
        if group.is_none() && host_ids.is_empty() {
            group = topo.host_groups.first().cloned();
        }
        if kube_contexts.is_empty() {
            kube_contexts = topo.kube_contexts.clone();
        }
        if db_ids.is_empty() {
            db_ids = topo.db_ids.clone();
        }
        if mq_ids.is_empty() {
            mq_ids = topo.mq_ids.clone();
        }
        if obs_ids.is_empty() {
            obs_ids = topo.obs_ids.clone();
        }
        if http_urls.is_empty() {
            http_urls = topo.http_urls.clone();
        }
        if !topo.confirmed {
            gaps.push(format!(
                "服务「{}」当前使用的是自动发现候选拓扑（含 {} 条未确认依赖），建议人工核实并确认。",
                topo.service_name, topo.unconfirmed_edge_count
            ));
        }
    } else if let Some(svc) = req.service.as_deref().filter(|s| !s.trim().is_empty()) {
        gaps.push(format!(
            "未在资产关系图中找到服务「{svc}」，已退回按当前环境/分组范围排查。"
        ));
    }

    let has_explicit_objects = topology.is_none()
        && group.as_deref().map(str::trim).filter(|s| !s.is_empty()).is_none()
        && (!host_ids.is_empty()
            || !kube_contexts.is_empty()
            || !db_ids.is_empty()
            || !mq_ids.is_empty()
            || !obs_ids.is_empty()
            || !http_urls.is_empty());

    let host_filter = HostTargetFilter {
        group: group.clone(),
        host_ids: host_ids.clone(),
        host_aliases: vec![],
        env: req.env.clone(),
        max_hosts: 20,
    };

    // 1b. Optional deep runtime auto-discovery: discovers running Docker/Systemd apps + versions
    //     + MySQL/MongoDB/Redis/MQ/Nginx links, auto-expands authorized DB/MQ IDs, and surfaces
    //     explicit missing-connection or permission-denied gaps.
    let want_auto_discover = (req.auto_discover || req.deep_diagnosis)
        && (!has_explicit_objects || !host_ids.is_empty());
    let deep_discovery = if want_auto_discover {
        match Box::pin(run_deep_discovery(
            store,
            runtime,
            auth,
            &host_filter,
            timeout.min(18),
            cancel.clone(),
        ))
        .await
        {
            Ok(dd) => {
                for mw in &dd.middlewares {
                    if mw.match_status == "matched_authorized" {
                        if let Some(cid) = &mw.matched_connection_id {
                            if matches!(
                                mw.kind.as_str(),
                                "mysql" | "postgres" | "mongodb" | "redis" | "clickhouse"
                            ) {
                                if !db_ids.contains(cid) {
                                    db_ids.push(cid.clone());
                                }
                            } else if matches!(mw.kind.as_str(), "rabbitmq" | "kafka") {
                                if !mq_ids.contains(cid) {
                                    mq_ids.push(cid.clone());
                                }
                            } else if mw.kind == "elasticsearch" && !obs_ids.contains(cid) {
                                obs_ids.push(cid.clone());
                            }
                        }
                    } else if let Some(rem) = &mw.remediation {
                        gaps.push(rem.clone());
                    }
                }
                Some(dd)
            }
            Err(e) => {
                gaps.push(format!("运行时深度自动发现异常：{e}"));
                None
            }
        }
    } else {
        None
    };

    // 2. Run all 4 layers (+ optional smart deduplicated error log search in deep_diagnosis mode) concurrently.
    //    When the caller resolved a Service Topology OR pinned explicit objects without a group,
    //    ONLY inspect the layers actually bound to that service / pinned targets — e.g. a DB-only
    //    service topology must never silently fan out across all authorized hosts, clusters, or infra.
    let scoped_to_explicit_targets = topology.is_some() || has_explicit_objects;
    let run_hosts_layer = !scoped_to_explicit_targets || !host_ids.is_empty() || group.is_some();
    let run_kube_layer = !scoped_to_explicit_targets || !kube_contexts.is_empty();
    let run_db_layer = !scoped_to_explicit_targets || !db_ids.is_empty();
    let run_infra_layer = !scoped_to_explicit_targets
        || !mq_ids.is_empty()
        || !obs_ids.is_empty()
        || !http_urls.is_empty();

    let effective_since = req
        .since
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("1h")
        .to_string();

    let log_fut = async {
        if !req.deep_diagnosis || (!run_hosts_layer && !run_kube_layer) {
            return None;
        }
        let log_req = SearchLogsRequest {
            sid: None,
            group: group.clone(),
            host_ids: host_ids.clone(),
            host_aliases: Vec::new(),
            since: Some(effective_since.clone()),
            until: None,
            query: Vec::new(),
            exclude: Vec::new(),
            mode: Some("errors".into()),
            include_mode: Some("any".into()),
            case_insensitive: true,
            limit: 30,
            services: Vec::new(),
            kube_context: kube_contexts.first().cloned(),
            kube_namespace: None,
            connection_id: None,
            include_systemd: true,
            include_mounted_logs: false,
            deduplicate: true,
            group_by_exception: true,
            include_stacktrace: true,
            context_before: 2,
            context_after: 3,
            sort_by: Some("relevance".into()),
            timeout_secs: timeout.min(20),
        };
        run_search_logs(store, runtime, auth, &log_req).await.ok()
    };

    let host_fut = async {
        if !run_hosts_layer {
            return Ok(None);
        }
        run_group_triage(store, runtime, auth, &host_filter, timeout, cancel.clone())
            .await
            .map(Some)
    };
    let kube_fut = async {
        if !run_kube_layer {
            return Ok(None);
        }
        run_kube_cluster_triage(
            runtime,
            auth,
            &kube_contexts,
            req.env.as_deref(),
            None,
            timeout,
        )
        .await
        .map(Some)
    };
    let db_fut = async {
        if !run_db_layer {
            return (Vec::new(), Vec::new(), Vec::new());
        }
        check_databases(
            store,
            auth,
            &db_ids,
            req.env.as_deref(),
            req.deep_diagnosis,
        )
        .await
    };
    let infra_fut = async {
        if !run_infra_layer {
            return (Vec::new(), Vec::new(), Vec::new());
        }
        check_infra(
            store,
            auth,
            &mq_ids,
            &obs_ids,
            &http_urls,
            req.env.as_deref(),
            scoped_to_explicit_targets,
        )
        .await
    };

    let (host_res, kube_res, db_res, infra_res, log_report_opt) = tokio::join!(
        Box::pin(host_fut),
        Box::pin(kube_fut),
        Box::pin(db_fut),
        Box::pin(infra_fut),
        Box::pin(log_fut),
    );

    let mut denied = Vec::new();
    let hosts_report = match host_res {
        Ok(Some(r)) => {
            denied.extend(r.denied.clone());
            gaps.extend(r.gaps.clone());
            Some(r)
        }
        Ok(None) => None,
        Err(e) => {
            gaps.push(format!("主机层采集异常：{e}"));
            None
        }
    };
    let kube_report = match kube_res {
        Ok(Some(r)) => {
            denied.extend(r.denied.clone());
            gaps.extend(r.gaps.clone());
            Some(r)
        }
        Ok(None) => None,
        Err(e) => {
            gaps.push(format!("Kubernetes 层采集异常：{e}"));
            None
        }
    };
    let (databases, db_denied, db_gaps) = db_res;
    denied.extend(db_denied);
    gaps.extend(db_gaps);
    let (infra, infra_denied, infra_gaps) = infra_res;
    denied.extend(infra_denied);
    gaps.extend(infra_gaps);

    // 3. Build chronological incident timeline + evidence-backed root-cause candidates.
    let now_ts = now_iso_utc();
    let mut timeline = Vec::new();
    let mut candidates: Vec<RootCauseCandidate> = Vec::new();

    if let Some(ref hr) = hosts_report {
        for node in &hr.nodes {
            for f in &node.findings {
                timeline.push(IncidentTimelineEvent {
                    timestamp: now_ts.clone(),
                    time_source: "observed_time".into(),
                    layer: "host".into(),
                    asset: node.alias.clone(),
                    severity: f.severity.clone(),
                    summary: f.message.clone(),
                    evidence_ref: format!("host:{} ({})", node.host_id, node.host),
                });
            }
            if node.status == "critical" || node.status == "unreachable" {
                candidates.push(RootCauseCandidate {
                    rank: 0,
                    title: format!(
                        "主机「{}」存在严重异常（{}）",
                        node.alias,
                        node.findings
                            .first()
                            .map(|f| f.message.as_str())
                            .unwrap_or("节点不可达")
                    ),
                    confidence: if node.findings.len() >= 2 || node.status == "unreachable" {
                        "high".into()
                    } else {
                        "medium".into()
                    },
                    category: "host".into(),
                    affected_assets: vec![node.alias.clone()],
                    evidence: node
                        .findings
                        .iter()
                        .map(|f| EvidenceItem {
                            layer: "host".into(),
                            asset: node.alias.clone(),
                            detail: f.message.clone(),
                        })
                        .collect(),
                    next_checks: vec![
                        format!("对「{}」与同组正常节点执行 conch_compare 定位配置/容器差异", node.alias),
                        "查看异常容器/服务最近日志并核实磁盘与 OOM 记录".into(),
                    ],
                });
            }
        }
    }

    if let Some(ref kr) = kube_report {
        for c in &kr.clusters {
            for ev in &c.warning_events {
                let has_event_ts = !ev.last_timestamp.is_empty();
                timeline.push(IncidentTimelineEvent {
                    timestamp: if !has_event_ts {
                        now_ts.clone()
                    } else {
                        ev.last_timestamp.clone()
                    },
                    time_source: if has_event_ts {
                        "event_time".into()
                    } else {
                        "observed_time".into()
                    },
                    layer: "kubernetes".into(),
                    asset: format!("{}/{}", c.context, ev.object),
                    severity: "warning".into(),
                    summary: format!("[{}] {} (×{})", ev.reason, ev.message, ev.count),
                    evidence_ref: format!("kube:{}:{}", c.context, ev.namespace),
                });
            }
            if !c.not_ready_nodes.is_empty() || !c.unhealthy_pods.is_empty() {
                let mut evs = Vec::new();
                for n in &c.not_ready_nodes {
                    evs.push(EvidenceItem {
                        layer: "kubernetes".into(),
                        asset: format!("{}/node/{}", c.context, n.name),
                        detail: format!("{} ({})", n.status, n.conditions.join(", ")),
                    });
                }
                for p in c.unhealthy_pods.iter().take(5) {
                    evs.push(EvidenceItem {
                        layer: "kubernetes".into(),
                        asset: format!("{}/{}/{}", c.context, p.namespace, p.name),
                        detail: format!("reason={} ready={} restarts={}", p.reason, p.ready, p.restarts),
                    });
                }
                candidates.push(RootCauseCandidate {
                    rank: 0,
                    title: format!(
                        "Kubernetes 集群「{}」存在异常工作负载/节点（{} 个异常 Pod，{} 个异常节点）",
                        c.context,
                        c.unhealthy_pods.len(),
                        c.not_ready_nodes.len()
                    ),
                    confidence: if c.status == "critical" { "high" } else { "medium" }.into(),
                    category: "kubernetes".into(),
                    affected_assets: vec![c.context.clone()],
                    evidence: evs,
                    next_checks: vec![
                        "拉取异常 Pod 的 --previous 日志与 describe 事件".into(),
                        "核对对应 Deployment 近期镜像变更与资源配额".into(),
                    ],
                });
            }
        }
    }

    for db in &databases {
        if db.status != "healthy" {
            timeline.push(IncidentTimelineEvent {
                timestamp: now_ts.clone(),
                time_source: "observed_time".into(),
                layer: "database".into(),
                asset: db.name.clone(),
                severity: if db.status == "critical" || db.status == "error" {
                    "critical".into()
                } else {
                    "warning".into()
                },
                summary: db.summary.clone(),
                evidence_ref: format!("db:{}", db.id),
            });
            candidates.push(RootCauseCandidate {
                rank: 0,
                title: format!("数据层「{}」({}) 检测到异常信号", db.name, db.kind),
                confidence: if db.status == "critical" { "high" } else { "medium" }.into(),
                category: "database".into(),
                affected_assets: vec![db.name.clone()],
                evidence: vec![EvidenceItem {
                    layer: "database".into(),
                    asset: db.name.clone(),
                    detail: db.summary.clone(),
                }],
                next_checks: vec![
                    format!("调用 conch_db_inspect(connection_id=\"{}\", section=\"sessions\"/\"locks\"/\"slow_queries\") 进一步取证", db.id),
                ],
            });
        }
    }

    for inf in &infra {
        if inf.status != "healthy" {
            timeline.push(IncidentTimelineEvent {
                timestamp: now_ts.clone(),
                time_source: "observed_time".into(),
                layer: "infra".into(),
                asset: inf.name.clone(),
                severity: if inf.status == "critical" {
                    "critical".into()
                } else {
                    "warning".into()
                },
                summary: inf.summary.clone(),
                evidence_ref: format!("infra:{}:{}", inf.kind, inf.id),
            });
            candidates.push(RootCauseCandidate {
                rank: 0,
                title: format!("基础设施「{}」({}) 异常：{}", inf.name, inf.kind, inf.summary),
                confidence: if inf.status == "critical" { "high" } else { "medium" }.into(),
                category: "infra".into(),
                affected_assets: vec![inf.name.clone()],
                evidence: vec![EvidenceItem {
                    layer: "infra".into(),
                    asset: inf.name.clone(),
                    detail: inf.summary.clone(),
                }],
                next_checks: vec!["结合下游服务主机和数据库延迟对比定位瓶颈点".into()],
            });
        }
    }

    let mut log_diagnosis_val: Option<serde_json::Value> = None;
    if let Some(ref lr) = log_report_opt {
        let real_groups: Vec<_> = lr
            .exception_groups
            .iter()
            .filter(|g| !g.noise_flag)
            .take(8)
            .cloned()
            .collect();
        for g in &real_groups {
            let ts = g
                .last_seen
                .clone()
                .or_else(|| g.first_seen.clone())
                .unwrap_or_else(|| now_ts.clone());
            let has_ev_ts = g.last_seen.is_some() || g.first_seen.is_some();
            timeline.push(IncidentTimelineEvent {
                timestamp: ts,
                time_source: if has_ev_ts {
                    "event_time".into()
                } else {
                    "observed_time".into()
                },
                layer: "logs".into(),
                asset: format!("{} / {}", g.hosts.join(","), g.services.join(",")),
                severity: if g.relevance_score >= 70 {
                    "critical".into()
                } else {
                    "warning".into()
                },
                summary: format!(
                    "[{} ×{}] {}",
                    g.exception_type,
                    g.count,
                    g.sample_message.chars().take(180).collect::<String>()
                ),
                evidence_ref: format!("logs:{}", g.signature),
            });
            if g.relevance_score >= 55 {
                candidates.push(RootCauseCandidate {
                    rank: 0,
                    title: format!(
                        "应用日志聚合检出高频异常「{}」（×{}，涉及 {}）",
                        g.exception_type,
                        g.count,
                        g.services.join("/")
                    ),
                    confidence: if g.relevance_score >= 75 || g.count >= 3 {
                        "high".into()
                    } else {
                        "medium".into()
                    },
                    category: "application_logs".into(),
                    affected_assets: g.services.clone(),
                    evidence: vec![EvidenceItem {
                        layer: "logs".into(),
                        asset: g.hosts.join(", "),
                        detail: if g.sample_stacktrace.is_empty() {
                            g.sample_message.chars().take(240).collect()
                        } else {
                            format!(
                                "{} | stack: {}",
                                g.sample_message.chars().take(160).collect::<String>(),
                                g.sample_stacktrace.iter().take(2).cloned().collect::<Vec<_>>().join(" -> ")
                            )
                        },
                    }],
                    next_checks: vec![
                        "如涉及数据库死锁或超时，结合 conch_db_inspect(section=\"deadlocks\"/\"locks\") 与对应时间窗日志交叉验证".into(),
                    ],
                });
            }
        }
        log_diagnosis_val = Some(serde_json::json!({
            "verdict": lr.summary.verdict,
            "headline": lr.summary.headline,
            "scannedLines": lr.summary.total_scanned_lines,
            "matchedCount": lr.summary.total_matched,
            "deduplicatedRemovedCount": lr.deduplicated_removed_count,
            "noiseDemotedCount": lr.noise_demoted_count,
            "exceptionGroups": real_groups,
        }));
    }

    // Rank root-cause candidates by confidence + evidence volume.
    candidates.sort_by(|a, b| {
        let rank_conf = |c: &str| match c {
            "high" => 3,
            "medium" => 2,
            _ => 1,
        };
        rank_conf(&b.confidence)
            .cmp(&rank_conf(&a.confidence))
            .then_with(|| b.evidence.len().cmp(&a.evidence.len()))
    });
    for (i, c) in candidates.iter_mut().enumerate() {
        c.rank = i + 1;
    }

    if let Some(window_secs) = parse_since_window_secs(&effective_since) {
        let now_unix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        let cutoff = now_unix.saturating_sub(window_secs);
        timeline.retain(|ev| ev.time_source != "event_time" || event_within_window(&ev.timestamp, cutoff));
    }
    timeline.sort_by(|a, b| b.timestamp.cmp(&a.timestamp));
    timeline.truncate(50);

    let host_counts = hosts_report
        .as_ref()
        .map(|h| LayerSummaryCounts {
            total: h.summary.total,
            healthy: h.summary.healthy,
            warning: h.summary.warning,
            critical: h.summary.critical + h.summary.unreachable,
        })
        .unwrap_or(LayerSummaryCounts {
            total: 0,
            healthy: 0,
            warning: 0,
            critical: 0,
        });
    let kube_counts = kube_report
        .as_ref()
        .map(|k| LayerSummaryCounts {
            total: k.total_clusters,
            healthy: k.healthy,
            warning: k.warning,
            critical: k.critical + k.unreachable,
        })
        .unwrap_or(LayerSummaryCounts {
            total: 0,
            healthy: 0,
            warning: 0,
            critical: 0,
        });
    let db_counts = LayerSummaryCounts {
        total: databases.len(),
        healthy: databases.iter().filter(|d| d.status == "healthy").count(),
        warning: databases.iter().filter(|d| d.status == "warning").count(),
        critical: databases
            .iter()
            .filter(|d| d.status == "critical" || d.status == "error")
            .count(),
    };
    let infra_counts = LayerSummaryCounts {
        total: infra.len(),
        healthy: infra.iter().filter(|i| i.status == "healthy").count(),
        warning: infra.iter().filter(|i| i.status == "warning").count(),
        critical: infra
            .iter()
            .filter(|i| i.status == "critical" || i.status == "error")
            .count(),
    };

    let total_checked = host_counts.total + kube_counts.total + db_counts.total + infra_counts.total;
    let severity = if host_counts.critical > 0
        || kube_counts.critical > 0
        || db_counts.critical > 0
        || infra_counts.critical > 0
    {
        "critical"
    } else if host_counts.warning > 0
        || kube_counts.warning > 0
        || db_counts.warning > 0
        || infra_counts.warning > 0
    {
        "warning"
    } else if total_checked == 0 || !denied.is_empty() || !gaps.is_empty() {
        "incomplete"
    } else {
        "healthy"
    };

    let scope_label = topology
        .as_ref()
        .map(|t| format!("服务「{}」", t.service_name))
        .or_else(|| group.as_ref().map(|g| format!("分组「{g}」")))
        .or_else(|| {
            if !has_explicit_objects {
                return None;
            }
            let mut parts: Vec<String> = Vec::new();
            if !host_ids.is_empty() {
                if let Some(hr) = hosts_report.as_ref() {
                    if hr.nodes.len() == 1 {
                        parts.push(format!("主机 {}", hr.nodes[0].alias));
                    } else {
                        parts.push(format!("主机 {} 台", host_ids.len()));
                    }
                } else {
                    parts.push(format!("主机 {} 台", host_ids.len()));
                }
            }
            if !kube_contexts.is_empty() {
                if kube_contexts.len() == 1 {
                    parts.push(format!("集群 {}", kube_contexts[0]));
                } else {
                    parts.push(format!("集群 {} 个", kube_contexts.len()));
                }
            }
            if !db_ids.is_empty() {
                if databases.len() == 1 {
                    parts.push(format!("数据库 {}", databases[0].name));
                } else {
                    parts.push(format!("数据库 {} 个", db_ids.len()));
                }
            }
            if !mq_ids.is_empty() {
                parts.push(format!("MQ {} 个", mq_ids.len()));
            }
            if !obs_ids.is_empty() {
                parts.push(format!("数据源 {} 个", obs_ids.len()));
            }
            if !http_urls.is_empty() {
                parts.push(format!("HTTP {} 个", http_urls.len()));
            }
            Some(format!("指定对象（{}）", parts.join(" · ")))
        })
        .or_else(|| req.env.as_ref().map(|e| format!("环境「{}」", e.to_uppercase())))
        .unwrap_or_else(|| "全系统已授权资源".into());

    let title = req
        .symptom
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| format!("{scope_label} · {s}"))
        .unwrap_or_else(|| format!("{scope_label} 全栈诊断"));

    let incident_id = new_incident_id();
    let request_scope = TriageScopeSnapshot {
        service: topology
            .as_ref()
            .map(|t| t.service_name.clone())
            .or_else(|| {
                req.service
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
            }),
        group: group.clone(),
        env: req
            .env
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        since: Some(effective_since.clone()),
        host_ids: req.host_ids.clone(),
        kube_contexts: req.kube_contexts.clone(),
        db_ids: req.db_ids.clone(),
        mq_ids: req.mq_ids.clone(),
        obs_ids: req.obs_ids.clone(),
        http_urls: req.http_urls.clone(),
    };
    let report = SystemTriageReport {
        incident_id: incident_id.clone(),
        title: title.clone(),
        scope_label: scope_label.clone(),
        since: Some(effective_since.clone()),
        request_scope: Some(request_scope),
        severity: severity.into(),
        elapsed_ms: started.elapsed().as_millis() as u64,
        topology_used: topology.clone(),
        deep_discovery,
        log_diagnosis: log_diagnosis_val,
        overview: serde_json::json!({
            "hosts": host_counts,
            "kubernetes": kube_counts,
            "databases": db_counts,
            "infra": infra_counts,
            "timeWindow": effective_since,
        }),
        hosts: hosts_report,
        kube: kube_report,
        databases,
        infra,
        root_cause_candidates: candidates,
        timeline,
        denied,
        gaps,
    };

    // Persist compact snapshot for historical incident search & timeline replay.
    if let Ok(s) = store.lock() {
        let summary_json = serde_json::to_string(&report).unwrap_or_else(|_| "{}".into());
        let _ = s.conn.execute(
            "INSERT OR REPLACE INTO ops_incident_snapshots(id, title, scope_label, service_id, severity, summary_json)
             VALUES(?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                incident_id,
                title,
                scope_label,
                topology.as_ref().map(|t| t.service_id.as_str()).unwrap_or(""),
                report.severity,
                redact_sensitive(&summary_json),
            ],
        );
    }

    runtime.record_audit(
        &report.scope_label,
        "ops:system_triage",
        &format!(
            "severity={} candidates={} timeline={}",
            report.severity,
            report.root_cause_candidates.len(),
            report.timeline.len()
        ),
    );

    Ok(report)
}

pub fn list_incident_snapshots(
    store: &Store,
    query: Option<&str>,
    limit: usize,
) -> Result<Vec<IncidentSnapshotSummary>, String> {
    let lim = limit.clamp(1, 50) as i64;
    let q = query.map(str::trim).filter(|s| !s.is_empty());
    let mut out = Vec::new();
    if let Some(q_str) = q {
        let pat = format!("%{q_str}%");
        let mut stmt = store
            .conn
            .prepare(
                "SELECT id, title, scope_label, service_id, severity, created_at, summary_json
                 FROM ops_incident_snapshots
                 WHERE title LIKE ?1 OR scope_label LIKE ?1 OR summary_json LIKE ?1
                 ORDER BY created_at DESC LIMIT ?2",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![pat, lim], |r| {
                let raw: String = r.get(6)?;
                Ok(IncidentSnapshotSummary {
                    id: r.get(0)?,
                    title: r.get(1)?,
                    scope_label: r.get(2)?,
                    service_id: r.get(3)?,
                    severity: r.get(4)?,
                    created_at: r.get(5)?,
                    report: serde_json::from_str(&raw).unwrap_or_else(|_| serde_json::json!({})),
                })
            })
            .map_err(|e| e.to_string())?;
        for r in rows {
            out.push(r.map_err(|e| e.to_string())?);
        }
    } else {
        let mut stmt = store
            .conn
            .prepare(
                "SELECT id, title, scope_label, service_id, severity, created_at, summary_json
                 FROM ops_incident_snapshots
                 ORDER BY created_at DESC LIMIT ?1",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![lim], |r| {
                let raw: String = r.get(6)?;
                Ok(IncidentSnapshotSummary {
                    id: r.get(0)?,
                    title: r.get(1)?,
                    scope_label: r.get(2)?,
                    service_id: r.get(3)?,
                    severity: r.get(4)?,
                    created_at: r.get(5)?,
                    report: serde_json::from_str(&raw).unwrap_or_else(|_| serde_json::json!({})),
                })
            })
            .map_err(|e| e.to_string())?;
        for r in rows {
            out.push(r.map_err(|e| e.to_string())?);
        }
    }
    Ok(out)
}

pub fn get_incident_snapshot(
    store: &Store,
    id: &str,
) -> Result<IncidentSnapshotSummary, String> {
    let trimmed = id.trim();
    if trimmed.is_empty() {
        return Err("快照 ID 不能为空".into());
    }
    store
        .conn
        .query_row(
            "SELECT id, title, scope_label, service_id, severity, created_at, summary_json
             FROM ops_incident_snapshots
             WHERE id = ?1",
            params![trimmed],
            |r| {
                let raw: String = r.get(6)?;
                Ok(IncidentSnapshotSummary {
                    id: r.get(0)?,
                    title: r.get(1)?,
                    scope_label: r.get(2)?,
                    service_id: r.get(3)?,
                    severity: r.get(4)?,
                    created_at: r.get(5)?,
                    report: serde_json::from_str(&raw).unwrap_or_else(|_| serde_json::json!({})),
                })
            },
        )
        .map_err(|e| format!("未找到历史快照「{trimmed}」：{e}"))
}
