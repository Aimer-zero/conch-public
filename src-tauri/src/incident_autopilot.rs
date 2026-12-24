//! Cross-Layer Incident Autopilot: parallel read-only evidence collector spanning
//! Host/SSH telemetry, Kubernetes workloads/events/logs, Database DBA diagnostics,
//! and Infrastructure (MQ / Observability / HTTP probes).
//!
//! Every collected string is redacted through `crate::redact::redact_sensitive` before
//! being returned to the UI, exported as a Postmortem Markdown report, or sent to the AI Agent.

use crate::{
    kube::{aks, diagnose::collect_autopilot_kube_snapshot, Scope as KubeScope},
    monitor, mq_client, observability_client,
    pty::SessionManager,
    redact::redact_sensitive,
    sql_client,
    store::Store,
};
use serde::{Deserialize, Serialize};
use std::{
    sync::Mutex,
    time::{Duration, Instant},
};
use tauri::State;

const LAYER_TIMEOUT: Duration = Duration::from_secs(7);
const MAX_PROMPT_CHARS: usize = 9_000;

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IncidentAutopilotRequest {
    pub title: Option<String>,
    pub sid: Option<String>,
    pub kube_scope: Option<KubeScope>,
    pub pod_name: Option<String>,
    pub sql_connection_id: Option<String>,
    pub sql_database: Option<String>,
    pub mq_connection_id: Option<String>,
    pub obs_connection_id: Option<String>,
    pub http_url: Option<String>,
    pub locale: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct IncidentLayerResult {
    pub layer: String,       // "host" | "kubernetes" | "database" | "infra"
    pub label: String,
    pub status: String,      // "ok" | "warn" | "critical" | "skipped" | "error"
    pub elapsed_ms: u64,
    pub summary: String,
    pub metrics: Vec<(String, String)>,
    pub evidence: String,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct IncidentTimelineEvent {
    pub timestamp: String,
    pub layer: String,
    pub severity: String, // "info" | "warn" | "critical"
    pub source: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct IncidentFinding {
    pub layer: String,
    pub severity: String, // "warn" | "critical" | "info"
    pub title: String,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IncidentAutopilotReport {
    pub id: String,
    pub title: String,
    pub generated_at: String,
    pub total_elapsed_ms: u64,
    pub severity: String, // "healthy" | "warning" | "critical"
    pub health_score: u8,
    pub layers: Vec<IncidentLayerResult>,
    pub timeline: Vec<IncidentTimelineEvent>,
    pub findings: Vec<IncidentFinding>,
    pub ai_prompt: String,
    pub markdown: String,
}

fn random_hex_id() -> String {
    let mut buf = [0u8; 6];
    let _ = getrandom::fill(&mut buf);
    buf.iter().map(|b| format!("{b:02x}")).collect()
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        return s.to_string();
    }
    let keep = max_chars.saturating_sub(24);
    let mut out: String = s.chars().take(keep).collect();
    out.push_str("\n…[truncated]");
    out
}

fn non_empty(opt: &Option<String>) -> Option<&str> {
    opt.as_deref().map(str::trim).filter(|s| !s.is_empty())
}

fn skipped_layer(layer: &str, label: &str, en: bool) -> IncidentLayerResult {
    IncidentLayerResult {
        layer: layer.into(),
        label: label.into(),
        status: "skipped".into(),
        elapsed_ms: 0,
        summary: if en {
            "Not selected in incident scope".into()
        } else {
            "未选择该层采集范围".into()
        },
        metrics: Vec::new(),
        evidence: String::new(),
        error: None,
    }
}

async fn collect_host_layer(
    mgr: &SessionManager,
    sid: Option<&str>,
    en: bool,
) -> (
    IncidentLayerResult,
    Vec<IncidentFinding>,
    Vec<IncidentTimelineEvent>,
) {
    let label = if en { "Host / SSH" } else { "主机 / SSH" };
    let Some(sid) = sid else {
        return (skipped_layer("host", label, en), Vec::new(), Vec::new());
    };
    let started = Instant::now();
    let now = chrono::Utc::now().to_rfc3339();
    let exec_sample = format!("autopilot-sample-{}", random_hex_id());
    let exec_details = format!("autopilot-details-{}", random_hex_id());

    let res = tokio::time::timeout(LAYER_TIMEOUT, async {
        tokio::join!(
            monitor::sample_session(mgr, sid, &exec_sample, false),
            monitor::host_details_session(mgr, sid, &exec_details, false),
        )
    })
    .await;

    let elapsed_ms = started.elapsed().as_millis() as u64;
    let Ok((sample_res, details_res)) = res else {
        return (
            IncidentLayerResult {
                layer: "host".into(),
                label: label.into(),
                status: "error".into(),
                elapsed_ms,
                summary: if en {
                    "Host telemetry probe timed out (7s)".into()
                } else {
                    "主机监控采集超时 (7s)".into()
                },
                metrics: Vec::new(),
                evidence: String::new(),
                error: Some("timeout".into()),
            },
            Vec::new(),
            vec![IncidentTimelineEvent {
                timestamp: now,
                layer: "host".into(),
                severity: "warn".into(),
                source: sid.into(),
                message: if en {
                    "Host telemetry probe timed out after 7s".into()
                } else {
                    "主机只读监控采集超过 7 秒超时".into()
                },
            }],
        );
    };

    let sample = match sample_res {
        Ok(s) => s,
        Err(err) => {
            let safe_err = redact_sensitive(&err);
            return (
                IncidentLayerResult {
                    layer: "host".into(),
                    label: label.into(),
                    status: "error".into(),
                    elapsed_ms,
                    summary: safe_err.clone(),
                    metrics: Vec::new(),
                    evidence: String::new(),
                    error: Some(safe_err),
                },
                Vec::new(),
                Vec::new(),
            );
        }
    };

    let mut findings = Vec::new();
    let mut timeline = Vec::new();
    let mut metrics = Vec::new();
    let mut status = "ok";

    metrics.push(("OS".into(), sample.os.clone()));
    if let (Some(load), Some(cores)) = (sample.load, sample.cores) {
        let ratio = if cores > 0.0 { load / cores } else { load };
        metrics.push(("Load (1m)".into(), format!("{load:.2} / {cores:.0}c")));
        if ratio >= 2.5 {
            status = "critical";
            findings.push(IncidentFinding {
                layer: "host".into(),
                severity: "critical".into(),
                title: if en {
                    format!("Severe CPU saturation (load {load:.2} on {cores:.0} cores)")
                } else {
                    format!("主机 CPU 负载严重过载 (load {load:.2} / {cores:.0} 核)")
                },
                detail: format!("load1={load:.2}, ratio={ratio:.2}x"),
            });
        } else if ratio >= 1.5 {
            if status == "ok" {
                status = "warn";
            }
            findings.push(IncidentFinding {
                layer: "host".into(),
                severity: "warn".into(),
                title: if en {
                    format!("Elevated CPU load ({load:.2} on {cores:.0} cores)")
                } else {
                    format!("主机 CPU 负载偏高 ({load:.2} / {cores:.0} 核)")
                },
                detail: format!("load1={load:.2}, ratio={ratio:.2}x"),
            });
        }
    }

    if let (Some(used), Some(total)) = (sample.memory_used, sample.memory_total) {
        if total > 0.0 {
            let pct = (used / total) * 100.0;
            metrics.push(("Memory".into(), format!("{pct:.1}%")));
            if pct >= 93.0 {
                status = "critical";
                findings.push(IncidentFinding {
                    layer: "host".into(),
                    severity: "critical".into(),
                    title: if en {
                        format!("Critical host memory pressure ({pct:.1}%)")
                    } else {
                        format!("主机内存使用率告警 ({pct:.1}%)")
                    },
                    detail: format!(
                        "{:.2} GiB / {:.2} GiB",
                        used / 1_073_741_824.0,
                        total / 1_073_741_824.0
                    ),
                });
            } else if pct >= 85.0 {
                if status == "ok" {
                    status = "warn";
                }
                findings.push(IncidentFinding {
                    layer: "host".into(),
                    severity: "warn".into(),
                    title: if en {
                        format!("High host memory usage ({pct:.1}%)")
                    } else {
                        format!("主机内存占用偏高 ({pct:.1}%)")
                    },
                    detail: format!(
                        "{:.2} GiB / {:.2} GiB",
                        used / 1_073_741_824.0,
                        total / 1_073_741_824.0
                    ),
                });
            }
        }
    }

    if let (Some(used), Some(total)) = (sample.disk_used, sample.disk_total) {
        if total > 0.0 {
            let pct = (used / total) * 100.0;
            metrics.push(("Disk /".into(), format!("{pct:.1}%")));
            if pct >= 93.0 {
                status = "critical";
                findings.push(IncidentFinding {
                    layer: "host".into(),
                    severity: "critical".into(),
                    title: if en {
                        format!("Root filesystem nearly full ({pct:.1}%)")
                    } else {
                        format!("根分区磁盘空间即将耗尽 ({pct:.1}%)")
                    },
                    detail: format!(
                        "{:.1} GiB / {:.1} GiB",
                        used / 1_073_741_824.0,
                        total / 1_073_741_824.0
                    ),
                });
            } else if pct >= 85.0 {
                if status == "ok" {
                    status = "warn";
                }
                findings.push(IncidentFinding {
                    layer: "host".into(),
                    severity: "warn".into(),
                    title: if en {
                        format!("High root disk usage ({pct:.1}%)")
                    } else {
                        format!("根分区磁盘占用较高 ({pct:.1}%)")
                    },
                    detail: format!(
                        "{:.1} GiB / {:.1} GiB",
                        used / 1_073_741_824.0,
                        total / 1_073_741_824.0
                    ),
                });
            }
        }
    }

    let mut evidence = format!(
        "OS={} | Load={:?} | Cores={:?} | MemUsed={:?}/{:?} | DiskUsed={:?}/{:?}",
        sample.os,
        sample.load,
        sample.cores,
        sample.memory_used,
        sample.memory_total,
        sample.disk_used,
        sample.disk_total
    );

    if let Ok(details) = details_res {
        if !details.top_cpu.is_empty() {
            evidence.push_str("\nTop CPU processes:");
            for p in details.top_cpu.iter().take(5) {
                evidence.push_str(&format!(
                    "\n- PID {} {} (CPU {:.1}%, MEM {:.1}%)",
                    p.pid, p.command, p.cpu_pct, p.mem_pct
                ));
            }
        }
        if !details.listening_ports.is_empty() {
            metrics.push((
                "Listening Ports".into(),
                details.listening_ports.len().to_string(),
            ));
        }
    }

    let summary = metrics
        .iter()
        .map(|(k, v)| format!("{k}: {v}"))
        .collect::<Vec<_>>()
        .join(" · ");

    timeline.push(IncidentTimelineEvent {
        timestamp: now,
        layer: "host".into(),
        severity: if status == "ok" { "info" } else { status }.into(),
        source: sid.into(),
        message: redact_sensitive(&summary),
    });

    (
        IncidentLayerResult {
            layer: "host".into(),
            label: label.into(),
            status: status.into(),
            elapsed_ms,
            summary: redact_sensitive(&summary),
            metrics,
            evidence: redact_sensitive(&evidence),
            error: None,
        },
        findings,
        timeline,
    )
}

async fn collect_kube_layer(
    scope: Option<KubeScope>,
    pod_name: Option<&str>,
    profiles: &aks::Profiles,
    en: bool,
) -> (
    IncidentLayerResult,
    Vec<IncidentFinding>,
    Vec<IncidentTimelineEvent>,
) {
    let label = "Kubernetes";
    let Some(scope) = scope else {
        return (
            skipped_layer("kubernetes", label, en),
            Vec::new(),
            Vec::new(),
        );
    };
    let started = Instant::now();
    let res = tokio::time::timeout(
        LAYER_TIMEOUT,
        collect_autopilot_kube_snapshot(scope, profiles, pod_name),
    )
    .await;
    let elapsed_ms = started.elapsed().as_millis() as u64;

    let snap = match res {
        Ok(Ok(s)) => s,
        Ok(Err(err)) => {
            let safe_err = redact_sensitive(&err);
            return (
                IncidentLayerResult {
                    layer: "kubernetes".into(),
                    label: label.into(),
                    status: "error".into(),
                    elapsed_ms,
                    summary: safe_err.clone(),
                    metrics: Vec::new(),
                    evidence: String::new(),
                    error: Some(safe_err),
                },
                Vec::new(),
                Vec::new(),
            );
        }
        Err(_) => {
            return (
                IncidentLayerResult {
                    layer: "kubernetes".into(),
                    label: label.into(),
                    status: "error".into(),
                    elapsed_ms,
                    summary: if en {
                        "Kubernetes API snapshot timed out (7s)".into()
                    } else {
                        "Kubernetes 集群采集超时 (7s)".into()
                    },
                    metrics: Vec::new(),
                    evidence: String::new(),
                    error: Some("timeout".into()),
                },
                Vec::new(),
                Vec::new(),
            );
        }
    };

    let mut findings = Vec::new();
    let mut timeline = Vec::new();
    let status = if snap.degraded_pods > 0 && (snap.restarts >= 3 || snap.warning_events >= 3) {
        "critical"
    } else if snap.degraded_pods > 0 || snap.warning_events > 0 {
        "warn"
    } else {
        "ok"
    };

    if snap.degraded_pods > 0 {
        findings.push(IncidentFinding {
            layer: "kubernetes".into(),
            severity: if snap.restarts >= 3 {
                "critical"
            } else {
                "warn"
            }
            .into(),
            title: if en {
                format!(
                    "{} degraded Pod(s) detected ({} restarts)",
                    snap.degraded_pods, snap.restarts
                )
            } else {
                format!(
                    "检测到 {} 个异常 Pod（累计重启 {} 次）",
                    snap.degraded_pods, snap.restarts
                )
            },
            detail: redact_sensitive(&snap.summary),
        });
    }
    if snap.warning_events > 0 {
        findings.push(IncidentFinding {
            layer: "kubernetes".into(),
            severity: if snap.warning_events >= 5 {
                "critical"
            } else {
                "warn"
            }
            .into(),
            title: if en {
                format!("{} Warning Kubernetes event(s) in scope", snap.warning_events)
            } else {
                format!("当前范围内存在 {} 条 Kubernetes Warning 事件", snap.warning_events)
            },
            detail: snap
                .events
                .iter()
                .filter(|e| e.event_type.eq_ignore_ascii_case("Warning"))
                .take(3)
                .map(|e| format!("{} {}: {}", e.reason, e.object, e.message))
                .collect::<Vec<_>>()
                .join(" | "),
        });
    }

    for ev in snap.events.iter().take(12) {
        let sev = if ev.event_type.eq_ignore_ascii_case("Warning") {
            "warn"
        } else {
            "info"
        };
        timeline.push(IncidentTimelineEvent {
            timestamp: ev.timestamp.clone(),
            layer: "kubernetes".into(),
            severity: sev.into(),
            source: ev.object.clone(),
            message: redact_sensitive(&format!("[{}] {}", ev.reason, ev.message)),
        });
    }

    let metrics = vec![
        ("Degraded Pods".into(), snap.degraded_pods.to_string()),
        ("Restarts".into(), snap.restarts.to_string()),
        ("Warning Events".into(), snap.warning_events.to_string()),
    ];

    (
        IncidentLayerResult {
            layer: "kubernetes".into(),
            label: label.into(),
            status: status.into(),
            elapsed_ms,
            summary: redact_sensitive(&snap.summary),
            metrics,
            evidence: redact_sensitive(&snap.raw_evidence),
            error: None,
        },
        findings,
        timeline,
    )
}

async fn collect_db_layer(
    store: &Mutex<Store>,
    conn_id: Option<&str>,
    database: Option<String>,
    en: bool,
) -> (
    IncidentLayerResult,
    Vec<IncidentFinding>,
    Vec<IncidentTimelineEvent>,
) {
    let label = if en { "Database / DBA" } else { "数据库 / DBA" };
    let Some(conn_id) = conn_id else {
        return (skipped_layer("database", label, en), Vec::new(), Vec::new());
    };
    let started = Instant::now();
    let now = chrono::Utc::now().to_rfc3339();
    let res = tokio::time::timeout(LAYER_TIMEOUT, async {
        tokio::join!(
            sql_client::dba::inspect_dba(store, conn_id, "overview", database.clone()),
            sql_client::dba::inspect_dba(store, conn_id, "slow_queries", database),
        )
    })
    .await;
    let elapsed_ms = started.elapsed().as_millis() as u64;

    let Ok((ov_res, slow_res)) = res else {
        return (
            IncidentLayerResult {
                layer: "database".into(),
                label: label.into(),
                status: "error".into(),
                elapsed_ms,
                summary: if en {
                    "Database DBA probe timed out (7s)".into()
                } else {
                    "数据库 DBA 巡检超时 (7s)".into()
                },
                metrics: Vec::new(),
                evidence: String::new(),
                error: Some("timeout".into()),
            },
            Vec::new(),
            Vec::new(),
        );
    };

    let ov = match ov_res {
        Ok(v) => v,
        Err(err) => {
            let safe = redact_sensitive(&err);
            return (
                IncidentLayerResult {
                    layer: "database".into(),
                    label: label.into(),
                    status: "error".into(),
                    elapsed_ms,
                    summary: safe.clone(),
                    metrics: Vec::new(),
                    evidence: String::new(),
                    error: Some(safe),
                },
                Vec::new(),
                Vec::new(),
            );
        }
    };

    let mut findings = Vec::new();
    let mut timeline = Vec::new();
    let mut metrics = Vec::new();
    let mut status = "ok";

    for m in &ov.metrics {
        metrics.push((m.label.clone(), m.value.clone()));
        if m.status == "danger" {
            status = "critical";
            findings.push(IncidentFinding {
                layer: "database".into(),
                severity: "critical".into(),
                title: format!("DB {} = {}", m.label, m.value),
                detail: redact_sensitive(&ov.summary),
            });
        } else if m.status == "warn" {
            if status == "ok" {
                status = "warn";
            }
            findings.push(IncidentFinding {
                layer: "database".into(),
                severity: "warn".into(),
                title: format!("DB {} = {}", m.label, m.value),
                detail: redact_sensitive(&ov.summary),
            });
        }
    }

    let mut evidence = format!("=== Database Overview ({}) ===\n{}", ov.db_type, ov.summary);
    if let Ok(slow) = slow_res {
        metrics.push(("Slow/Active Rows".into(), slow.rows.len().to_string()));
        if !slow.rows.is_empty() {
            if status == "ok" {
                status = "warn";
            }
            findings.push(IncidentFinding {
                layer: "database".into(),
                severity: "warn".into(),
                title: if en {
                    format!("{} slow / active query row(s) captured", slow.rows.len())
                } else {
                    format!("捕获 {} 条慢查询 / 活跃会话记录", slow.rows.len())
                },
                detail: redact_sensitive(&slow.summary),
            });
            evidence.push_str("\n\n=== Slow / Active Queries ===\n");
            evidence.push_str(&slow.columns.join(" | "));
            for row in slow.rows.iter().take(6) {
                let line = row
                    .iter()
                    .map(|c| c.as_deref().unwrap_or("NULL"))
                    .collect::<Vec<_>>()
                    .join(" | ");
                evidence.push('\n');
                evidence.push_str(&line);
            }
        }
    }

    timeline.push(IncidentTimelineEvent {
        timestamp: now,
        layer: "database".into(),
        severity: if status == "ok" { "info" } else { status }.into(),
        source: format!("{} ({conn_id})", ov.db_type),
        message: redact_sensitive(&ov.summary),
    });

    (
        IncidentLayerResult {
            layer: "database".into(),
            label: label.into(),
            status: status.into(),
            elapsed_ms,
            summary: redact_sensitive(&ov.summary),
            metrics,
            evidence: redact_sensitive(&evidence),
            error: None,
        },
        findings,
        timeline,
    )
}

async fn collect_infra_layer(
    store: &Mutex<Store>,
    mq_conn_id: Option<&str>,
    obs_conn_id: Option<&str>,
    http_url: Option<&str>,
    en: bool,
) -> (
    IncidentLayerResult,
    Vec<IncidentFinding>,
    Vec<IncidentTimelineEvent>,
) {
    let label = if en {
        "Infra (MQ / Obs / HTTP)"
    } else {
        "基础设施 (MQ / 告警 / HTTP)"
    };
    if mq_conn_id.is_none() && obs_conn_id.is_none() && http_url.is_none() {
        return (skipped_layer("infra", label, en), Vec::new(), Vec::new());
    }

    let started = Instant::now();
    let now = chrono::Utc::now().to_rfc3339();
    let mut findings = Vec::new();
    let mut timeline = Vec::new();
    let mut metrics = Vec::new();
    let mut evidence_parts = Vec::new();
    let mut status = "ok";
    let mut any_error: Option<String> = None;

    let mq_fut = async {
        if let Some(id) = mq_conn_id {
            Some(
                tokio::time::timeout(LAYER_TIMEOUT, mq_client::mq_overview_internal(store, id))
                    .await,
            )
        } else {
            None
        }
    };
    let obs_fut = async {
        if let Some(id) = obs_conn_id {
            Some(
                tokio::time::timeout(
                    LAYER_TIMEOUT,
                    observability_client::obs_list_alerts_internal(store, id),
                )
                .await,
            )
        } else {
            None
        }
    };
    let http_fut = async {
        let url = http_url?;
        let trimmed = url.trim();
        if !(trimmed.starts_with("http://") || trimmed.starts_with("https://")) {
            return Some(Err("仅支持 http:// 或 https:// 只读探测地址".to_string()));
        }
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(5))
            .build()
            .ok()?;
        let t0 = Instant::now();
        let res = client.get(trimmed).send().await;
        let ms = t0.elapsed().as_millis() as u64;
        Some(match res {
            Ok(resp) => Ok((resp.status().as_u16(), ms)),
            Err(e) => Err(e.to_string()),
        })
    };

    let (mq_res, obs_res, http_res) = tokio::join!(mq_fut, obs_fut, http_fut);

    if let Some(res) = mq_res {
        match res {
            Ok(Ok(ov)) => {
                metrics.push((
                    format!("MQ ({})", ov.kind),
                    format!(
                        "{} brokers · {} topics · {} msgs",
                        ov.broker_count, ov.topic_count, ov.message_total
                    ),
                ));
                evidence_parts.push(format!(
                    "MQ {} cluster={} version={} brokers={} topics={} messages={}",
                    ov.kind,
                    ov.cluster_name,
                    ov.version,
                    ov.broker_count,
                    ov.topic_count,
                    ov.message_total
                ));
                if ov.message_total >= 100_000 {
                    if status == "ok" {
                        status = "warn";
                    }
                    findings.push(IncidentFinding {
                        layer: "infra".into(),
                        severity: "warn".into(),
                        title: if en {
                            format!("MQ backlog elevated ({} messages)", ov.message_total)
                        } else {
                            format!("消息队列堆积量偏高 ({} 条)", ov.message_total)
                        },
                        detail: format!("{} / {}", ov.kind, ov.cluster_name),
                    });
                }
            }
            Ok(Err(e)) => any_error = Some(redact_sensitive(&e)),
            Err(_) => any_error = Some("MQ probe timeout".into()),
        }
    }

    if let Some(res) = obs_res {
        match res {
            Ok(Ok(alerts)) => {
                let firing: Vec<_> = alerts
                    .iter()
                    .filter(|a| a.state.eq_ignore_ascii_case("firing"))
                    .collect();
                metrics.push(("Firing Alerts".into(), firing.len().to_string()));
                if !firing.is_empty() {
                    status = if firing
                        .iter()
                        .any(|a| a.severity.eq_ignore_ascii_case("critical"))
                    {
                        "critical"
                    } else if status == "ok" {
                        "warn"
                    } else {
                        status
                    };
                    findings.push(IncidentFinding {
                        layer: "infra".into(),
                        severity: if status == "critical" {
                            "critical"
                        } else {
                            "warn"
                        }
                        .into(),
                        title: if en {
                            format!("{} firing alert(s) in Observability", firing.len())
                        } else {
                            format!("可观测系统存在 {} 条触发中告警", firing.len())
                        },
                        detail: firing
                            .iter()
                            .take(4)
                            .map(|a| format!("[{}] {}: {}", a.severity, a.name, a.summary))
                            .collect::<Vec<_>>()
                            .join(" | "),
                    });
                    for a in firing.iter().take(8) {
                        timeline.push(IncidentTimelineEvent {
                            timestamp: if a.active_at.trim().is_empty() {
                                now.clone()
                            } else {
                                a.active_at.clone()
                            },
                            layer: "infra".into(),
                            severity: if a.severity.eq_ignore_ascii_case("critical") {
                                "critical"
                            } else {
                                "warn"
                            }
                            .into(),
                            source: a.name.clone(),
                            message: redact_sensitive(&a.summary),
                        });
                    }
                }
                evidence_parts.push(format!(
                    "Observability alerts: total={}, firing={}",
                    alerts.len(),
                    firing.len()
                ));
            }
            Ok(Err(e)) => any_error = Some(redact_sensitive(&e)),
            Err(_) => any_error = Some("Observability probe timeout".into()),
        }
    }

    if let Some(res) = http_res {
        let safe_url = redact_sensitive(http_url.unwrap_or_default());
        match res {
            Ok((code, ms)) => {
                metrics.push(("HTTP Probe".into(), format!("HTTP {code} · {ms}ms")));
                evidence_parts.push(format!("HTTP GET {safe_url} -> status={code} latency={ms}ms"));
                if code >= 500 {
                    status = "critical";
                    findings.push(IncidentFinding {
                        layer: "infra".into(),
                        severity: "critical".into(),
                        title: format!("HTTP endpoint returned {code} ({ms}ms)"),
                        detail: safe_url.clone(),
                    });
                } else if code >= 400 || ms >= 2_000 {
                    if status == "ok" {
                        status = "warn";
                    }
                    findings.push(IncidentFinding {
                        layer: "infra".into(),
                        severity: "warn".into(),
                        title: format!("HTTP endpoint degraded: status {code} ({ms}ms)"),
                        detail: safe_url.clone(),
                    });
                }
                timeline.push(IncidentTimelineEvent {
                    timestamp: now,
                    layer: "infra".into(),
                    severity: if code >= 500 {
                        "critical"
                    } else if code >= 400 || ms >= 2_000 {
                        "warn"
                    } else {
                        "info"
                    }
                    .into(),
                    source: safe_url,
                    message: format!("HTTP GET {code} in {ms}ms"),
                });
            }
            Err(e) => {
                let safe_err = redact_sensitive(&e);
                status = "critical";
                any_error = Some(safe_err.clone());
                findings.push(IncidentFinding {
                    layer: "infra".into(),
                    severity: "critical".into(),
                    title: format!("HTTP probe failed for {safe_url}"),
                    detail: safe_err.clone(),
                });
                evidence_parts.push(format!("HTTP GET {safe_url} FAILED: {safe_err}"));
            }
        }
    }

    let elapsed_ms = started.elapsed().as_millis() as u64;
    if metrics.is_empty() && any_error.is_some() {
        status = "error";
    }
    let summary = if metrics.is_empty() {
        any_error
            .clone()
            .unwrap_or_else(|| "No infra metrics returned".into())
    } else {
        metrics
            .iter()
            .map(|(k, v)| format!("{k}: {v}"))
            .collect::<Vec<_>>()
            .join(" · ")
    };

    (
        IncidentLayerResult {
            layer: "infra".into(),
            label: label.into(),
            status: status.into(),
            elapsed_ms,
            summary: redact_sensitive(&summary),
            metrics,
            evidence: redact_sensitive(&evidence_parts.join("\n")),
            error: any_error,
        },
        findings,
        timeline,
    )
}

/// Pure synthesis engine: computes health score, severity, sorted timeline,
/// redacted AI root-cause prompt, and Postmortem Markdown draft.
pub fn synthesize_report(
    title: &str,
    layers: Vec<IncidentLayerResult>,
    mut findings: Vec<IncidentFinding>,
    mut timeline: Vec<IncidentTimelineEvent>,
    total_elapsed_ms: u64,
    en: bool,
) -> IncidentAutopilotReport {
    let generated_at = chrono::Utc::now().to_rfc3339();
    let id = format!("inc-{}", random_hex_id());

    // Redact every finding & timeline entry defensively.
    for f in &mut findings {
        f.title = redact_sensitive(&f.title);
        f.detail = redact_sensitive(&f.detail);
    }
    for t in &mut timeline {
        t.source = redact_sensitive(&t.source);
        t.message = redact_sensitive(&t.message);
    }
    timeline.sort_by(|a, b| a.timestamp.cmp(&b.timestamp));

    let mut score: i32 = 100;
    let mut crit_count = 0usize;
    let mut warn_count = 0usize;
    for f in &findings {
        if f.severity == "critical" {
            crit_count += 1;
            score -= 24;
        } else if f.severity == "warn" {
            warn_count += 1;
            score -= 10;
        }
    }
    for l in &layers {
        if l.status == "error" {
            score -= 12;
        }
    }
    let health_score = score.clamp(0, 100) as u8;
    let severity = if crit_count > 0 || health_score < 60 {
        "critical"
    } else if warn_count > 0 || layers.iter().any(|l| l.status == "error") || health_score < 90 {
        "warning"
    } else {
        "healthy"
    }
    .to_string();

    let clean_title = redact_sensitive(if title.trim().is_empty() {
        if en {
            "Cross-Layer Incident Triage"
        } else {
            "全栈故障联合排查"
        }
    } else {
        title.trim()
    });

    // Build Markdown Postmortem draft
    let mut md = String::new();
    md.push_str(&format!("# Incident Postmortem: {clean_title}\n\n"));
    md.push_str(&format!(
        "- **Incident ID**: `{id}`\n- **Generated At**: `{generated_at}`\n- **Severity**: `{severity}` (Health Score: `{health_score}/100`)\n- **Collection Time**: `{total_elapsed_ms}ms`\n\n"
    ));

    md.push_str("## 1. Layer Health Summary\n\n");
    md.push_str("| Layer | Status | Elapsed | Summary |\n| --- | --- | ---: | --- |\n");
    for l in &layers {
        let sum = l.summary.replace('|', "\\|").replace('\n', " ");
        md.push_str(&format!(
            "| {} | `{}` | {}ms | {} |\n",
            l.label, l.status, l.elapsed_ms, sum
        ));
    }

    md.push_str("\n## 2. Correlated Anomaly Findings\n\n");
    if findings.is_empty() {
        md.push_str("- No anomalies detected across selected layers.\n");
    } else {
        for f in &findings {
            md.push_str(&format!(
                "- **[{}][{}]** {} — {}\n",
                f.severity.to_uppercase(),
                f.layer,
                f.title,
                f.detail
            ));
        }
    }

    md.push_str("\n## 3. Chronological Timeline\n\n");
    if timeline.is_empty() {
        md.push_str("- No timeline events captured.\n");
    } else {
        for ev in &timeline {
            md.push_str(&format!(
                "- `{}` `[{} / {}]` **{}**: {}\n",
                ev.timestamp, ev.layer, ev.severity, ev.source, ev.message
            ));
        }
    }

    md.push_str("\n## 4. Redacted Evidence Appendix\n\n");
    for l in &layers {
        if !l.evidence.trim().is_empty() {
            md.push_str(&format!("### {}\n\n```text\n{}\n```\n\n", l.label, l.evidence));
        }
    }

    // Build bounded AI Agent prompt
    let header = if en {
        format!(
            "Perform cross-layer root-cause analysis for incident \"{clean_title}\" (severity={severity}, health={health_score}/100).\nBelow is Conch's parallel read-only redacted evidence across Host/SSH, Kubernetes, Database, and Infra layers. Provide:\n1. Most likely root cause & cross-layer propagation chain\n2. Highest-priority verification checks\n3. Safe remediation plan & exact commands (await confirmation before executing)\n\n"
        )
    } else {
        format!(
            "请对「{clean_title}」（严重级={severity}，健康度={health_score}/100）进行跨层根因分析。\n以下是 Conch 并行只读采集并已脱敏的 Host / Kubernetes / Database / Infra 证据，请给出：\n1. 最可能的根因及跨层故障传播链\n2. 优先验证项（只读排查命令）\n3. 安全修复步骤与具体命令（仅建议，待我确认后再执行）\n\n"
        )
    };
    let ai_prompt = truncate_chars(&redact_sensitive(&format!("{header}{md}")), MAX_PROMPT_CHARS);

    IncidentAutopilotReport {
        id,
        title: clean_title,
        generated_at,
        total_elapsed_ms,
        severity,
        health_score,
        layers,
        timeline,
        findings,
        ai_prompt,
        markdown: redact_sensitive(&md),
    }
}

#[tauri::command]
pub async fn incident_autopilot_collect(
    mgr: State<'_, SessionManager>,
    store: State<'_, Mutex<Store>>,
    profiles: State<'_, aks::Profiles>,
    req: IncidentAutopilotRequest,
) -> Result<IncidentAutopilotReport, String> {
    let en = req
        .locale
        .as_deref()
        .is_some_and(|l| l.eq_ignore_ascii_case("en"));
    let started = Instant::now();

    let (host_res, kube_res, db_res, infra_res) = tokio::join!(
        collect_host_layer(&mgr, non_empty(&req.sid), en),
        collect_kube_layer(req.kube_scope.clone(), non_empty(&req.pod_name), &profiles, en),
        collect_db_layer(
            &store,
            non_empty(&req.sql_connection_id),
            req.sql_database.clone(),
            en
        ),
        collect_infra_layer(
            &store,
            non_empty(&req.mq_connection_id),
            non_empty(&req.obs_connection_id),
            non_empty(&req.http_url),
            en
        ),
    );

    let layers = vec![host_res.0, kube_res.0, db_res.0, infra_res.0];
    let mut findings = Vec::new();
    findings.extend(host_res.1);
    findings.extend(kube_res.1);
    findings.extend(db_res.1);
    findings.extend(infra_res.1);

    let mut timeline = Vec::new();
    timeline.extend(host_res.2);
    timeline.extend(kube_res.2);
    timeline.extend(db_res.2);
    timeline.extend(infra_res.2);

    let total_elapsed_ms = started.elapsed().as_millis() as u64;
    let title = req.title.as_deref().unwrap_or_default();
    Ok(synthesize_report(
        title,
        layers,
        findings,
        timeline,
        total_elapsed_ms,
        en,
    ))
}
