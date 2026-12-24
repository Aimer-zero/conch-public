//! Slow-Request (`trace_id`) to Exact Fault Correlation Engine (`conch_trace_diagnose`).
//!
//! Traces a single slow or failing request across Gateway/HTTP -> Kubernetes Pods / Host Services
//! -> Downstream Calls -> Database Lock/Query Waits, aligns the trace's real event timestamp with
//! the most recent Deployment/service release, and ranks root causes by actual critical-path
//! latency contribution (`selfMs` share %) and error origin rather than inspection discovery time.

use super::{
    auth::CallerAuthContext,
    runner::OpsRuntime,
    topology,
};
use crate::{
    observability_client,
    redact::redact_sensitive,
    sql_client,
    store::Store,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{BTreeMap, HashMap},
    sync::Mutex,
    time::{Duration, Instant},
};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TraceSpanInput {
    #[serde(default)]
    pub span_id: String,
    #[serde(default)]
    pub parent_span_id: Option<String>,
    pub service: String,
    pub operation: String,
    /// `"gateway" | "pod" | "downstream" | "database" | "cache" | "mq" | "host"`
    #[serde(default = "default_layer")]
    pub layer: String,
    #[serde(default)]
    pub pod_name: Option<String>,
    #[serde(default)]
    pub host: Option<String>,
    #[serde(default)]
    pub start_offset_ms: f64,
    pub duration_ms: f64,
    #[serde(default)]
    pub timestamp: Option<String>,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub http_status: Option<u16>,
    #[serde(default)]
    pub sql_statement: Option<String>,
    #[serde(default)]
    pub db_wait_event: Option<String>,
    #[serde(default)]
    pub error_message: Option<String>,
    #[serde(default)]
    pub evidence: Option<String>,
    #[serde(default)]
    pub source: Option<String>,
}

fn default_layer() -> String {
    "pod".into()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReleaseEventInput {
    pub service: String,
    #[serde(default)]
    pub namespace: Option<String>,
    #[serde(default)]
    pub revision: Option<String>,
    #[serde(default)]
    pub image: Option<String>,
    #[serde(default)]
    pub replica_set: Option<String>,
    pub released_at: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TraceDiagnoseRequest {
    #[serde(default)]
    pub trace_id: Option<String>,
    /// Optional read-only HTTP URL to probe directly (captures `X-Trace-Id`, `Server-Timing`,
    /// and optional JSON span payload from local or internal services).
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub service: Option<String>,
    #[serde(default)]
    pub obs_id: Option<String>,
    #[serde(default)]
    pub db_id: Option<String>,
    #[serde(default)]
    pub kube_context: Option<String>,
    #[serde(default)]
    pub kube_namespace: Option<String>,
    #[serde(default)]
    pub deployments: Vec<String>,
    #[serde(default)]
    pub spans: Vec<TraceSpanInput>,
    #[serde(default)]
    pub release_events: Vec<ReleaseEventInput>,
    #[serde(default)]
    pub timeout_secs: Option<u64>,
    /// When `true`, analyzes only the supplied inline `spans`/`release_events` without touching
    /// topology, HTTP endpoints, observability stores, databases, or Kubernetes clusters.
    #[serde(default)]
    pub offline_sample: bool,
    /// Optional isolated uncorrelated DB anomalies included ONLY when `offline_sample` is `true`
    /// so demo mode showcases correlated-vs-concurrent SQL separation without hitting any database.
    #[serde(default)]
    pub sample_concurrent_db_anomalies: Vec<ConcurrentDbAnomaly>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TraceSpanNode {
    pub span_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent_span_id: Option<String>,
    pub depth: usize,
    pub service: String,
    pub operation: String,
    pub layer: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pod_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    pub start_offset_ms: f64,
    pub duration_ms: f64,
    /// Exclusive self time (`duration_ms - direct non-overlapping children`), used for causal attribution.
    pub self_ms: f64,
    pub share_pct: f64,
    pub is_critical_bottleneck: bool,
    pub status: String, // "ok" | "slow" | "error"
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timestamp: Option<String>,
    pub time_source: String, // "event_time" | "observed_time"
    #[serde(skip_serializing_if = "Option::is_none")]
    pub http_status: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sql_statement: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub db_wait_event: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_message: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub evidence: Option<String>,
    pub source: String,
    /// `"correlated"` for spans linked to the requested trace (OTLP/Server-Timing/trace_id SQL),
    /// distinct from `concurrent_db_anomalies` which occurred concurrently without trace linkage.
    #[serde(default)]
    pub correlation: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReleaseAlignmentItem {
    pub service: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub namespace: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub revision: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub replica_set: Option<String>,
    pub released_at: String,
    /// Seconds between release and slow request (`>= 0` means release occurred before trace).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub delta_before_trace_secs: Option<i64>,
    pub suspect_recent_release: bool,
    pub summary: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TraceRootCause {
    pub rank: usize,
    pub title: String,
    pub layer: String,
    pub service: String,
    pub span_id: String,
    pub attribution_ms: f64,
    pub share_pct: f64,
    pub confidence: String, // "high" | "medium" | "low"
    pub evidence_summary: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub raw_evidence: Option<String>,
    pub next_check: String,
    /// `"correlated"` (verified trace span evidence)
    #[serde(default)]
    pub correlation: String,
}

/// Active database query observed concurrently during trace inspection that did NOT carry
/// the target `trace_id`. Kept strictly separate from `spans` and `root_causes` so a concurrent
/// slow report query is never misattributed as the root cause of an unrelated request.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConcurrentDbAnomaly {
    pub id: String,
    pub db_id: String,
    pub db_name: String,
    pub db_type: String,
    pub host: String,
    pub wait_event: String,
    pub duration_ms: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sql_statement: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timestamp: Option<String>,
    /// Always `"concurrent_uncorrelated"`.
    pub correlation: String,
    pub reason: String,
    pub evidence: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TraceEventTimelineItem {
    pub timestamp: String,
    pub offset_ms: f64,
    pub time_source: String, // "event_time" | "observed_time"
    pub layer: String,
    pub asset: String,
    pub severity: String,
    pub summary: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub span_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TraceDiagnoseReport {
    pub trace_id: String,
    pub status: String, // "ok" | "slow" | "error"
    pub total_duration_ms: f64,
    pub trace_start_time: String,
    pub summary: String,
    pub layer_breakdown_ms: BTreeMap<String, f64>,
    pub spans: Vec<TraceSpanNode>,
    pub root_causes: Vec<TraceRootCause>,
    #[serde(default)]
    pub concurrent_db_anomalies: Vec<ConcurrentDbAnomaly>,
    pub release_alignments: Vec<ReleaseAlignmentItem>,
    pub timeline: Vec<TraceEventTimelineItem>,
    pub sources_used: Vec<String>,
    pub gaps: Vec<String>,
    pub elapsed_ms: u64,
    #[serde(default)]
    pub is_sample: bool,
}

// ── Parsers (Server-Timing, OTLP/Tempo, Jaeger, Structured Logs) ─────────────

/// Parse W3C `Server-Timing` header entries:
/// `gateway;dur=18, auth-pod;dur=45;desc="pod=auth-7f9b8", db-lock-wait;dur=737;desc="UPDATE sessions SET ..."`
pub fn parse_server_timing_header(header_val: &str, base_ts: Option<&str>) -> Vec<TraceSpanInput> {
    let mut out = Vec::new();
    let mut offset = 0.0f64;
    for (idx, part) in header_val.split(',').enumerate() {
        let trimmed = part.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut segs = trimmed.split(';');
        let metric_name = segs.next().unwrap_or("").trim();
        if metric_name.is_empty() {
            continue;
        }
        let mut dur = 0.0f64;
        let mut desc = String::new();
        for attr in segs {
            let attr = attr.trim();
            if let Some(v) = attr.strip_prefix("dur=") {
                dur = v.trim().trim_matches('"').parse::<f64>().unwrap_or(0.0);
            } else if let Some(v) = attr.strip_prefix("desc=") {
                desc = v.trim().trim_matches('"').to_string();
            }
        }
        let lower = metric_name.to_ascii_lowercase();
        let layer = if lower.contains("db") || lower.contains("sql") || lower.contains("mysql") || lower.contains("pg") || lower.contains("sqlite") || lower.contains("lock") {
            "database"
        } else if lower.contains("redis") || lower.contains("cache") {
            "cache"
        } else if lower.contains("mq") || lower.contains("kafka") || lower.contains("rabbit") {
            "mq"
        } else if lower.contains("gw") || lower.contains("gateway") || lower.contains("nginx") || lower.contains("ingress") {
            "gateway"
        } else if lower.contains("downstream") || lower.contains("rpc") || lower.contains("edi") {
            "downstream"
        } else {
            "pod"
        };
        let db_wait = if layer == "database" {
            Some(metric_name.to_string())
        } else {
            None
        };
        let sql_stmt = if layer == "database" && !desc.is_empty() {
            Some(desc.clone())
        } else {
            None
        };
        let pod_name = desc
            .split_whitespace()
            .find_map(|tok| tok.strip_prefix("pod=").map(str::to_string));

        out.push(TraceSpanInput {
            span_id: format!("st-{idx}"),
            parent_span_id: if idx == 0 { None } else { Some("st-0".into()) },
            service: metric_name.to_string(),
            operation: if desc.is_empty() {
                metric_name.to_string()
            } else {
                desc.chars().take(120).collect()
            },
            layer: layer.into(),
            pod_name,
            host: None,
            start_offset_ms: offset,
            duration_ms: dur,
            timestamp: base_ts.map(str::to_string),
            status: None,
            http_status: None,
            sql_statement: sql_stmt,
            db_wait_event: db_wait,
            error_message: None,
            evidence: Some(format!("Server-Timing: {trimmed}")),
            source: Some("http_server_timing".into()),
        });
        offset += dur;
    }
    out
}

/// Extract spans from a Tempo/OTLP or Jaeger JSON trace payload, or a simple `{ spans: [...] }` JSON.
pub fn parse_trace_json_payload(val: &Value, default_source: &str) -> (Option<String>, Vec<TraceSpanInput>, Vec<ReleaseEventInput>) {
    let mut trace_id = val["traceId"]
        .as_str()
        .or_else(|| val["trace_id"].as_str())
        .map(str::to_string);
    let mut spans = Vec::new();
    let mut releases = Vec::new();

    if let Some(arr) = val["releaseEvents"].as_array().or_else(|| val["release_events"].as_array()) {
        for r in arr {
            if let Ok(rel) = serde_json::from_value::<ReleaseEventInput>(r.clone()) {
                releases.push(rel);
            }
        }
    }

    // 1. Direct Conch `spans` array
    if let Some(arr) = val["spans"].as_array() {
        for item in arr {
            if let Ok(mut sp) = serde_json::from_value::<TraceSpanInput>(item.clone()) {
                if sp.source.is_none() {
                    sp.source = Some(default_source.to_string());
                }
                spans.push(sp);
            }
        }
        if !spans.is_empty() {
            return (trace_id, spans, releases);
        }
    }

    // 2. Jaeger JSON `{ data: [{ traceID, processes, spans: [...] }] }`
    if let Some(data_arr) = val["data"].as_array() {
        if let Some(trace_obj) = data_arr.first() {
            if trace_id.is_none() {
                trace_id = trace_obj["traceID"].as_str().map(str::to_string);
            }
            let procs = trace_obj["processes"].as_object();
            let raw_spans = trace_obj["spans"].as_array().cloned().unwrap_or_default();
            let min_start_us = raw_spans
                .iter()
                .filter_map(|s| s["startTime"].as_u64())
                .min()
                .unwrap_or(0);
            for s in raw_spans {
                let sid = s["spanID"].as_str().unwrap_or("").to_string();
                let parent = s["references"]
                    .as_array()
                    .and_then(|r| r.first())
                    .and_then(|r| r["spanID"].as_str())
                    .map(str::to_string);
                let proc_id = s["processID"].as_str().unwrap_or("");
                let svc = procs
                    .and_then(|p| p.get(proc_id))
                    .and_then(|p| p["serviceName"].as_str())
                    .unwrap_or("unknown")
                    .to_string();
                let op = s["operationName"].as_str().unwrap_or("span").to_string();
                let start_us = s["startTime"].as_u64().unwrap_or(min_start_us);
                let dur_us = s["duration"].as_u64().unwrap_or(0);
                let mut sql_stmt = None;
                let mut db_wait = None;
                let mut pod_name = None;
                let mut http_status = None;
                let mut is_err = false;
                for tag in s["tags"].as_array().into_iter().flatten() {
                    let k = tag["key"].as_str().unwrap_or("");
                    match k {
                        "db.statement" => sql_stmt = tag["value"].as_str().map(str::to_string),
                        "db.system" | "db.wait_event" => db_wait = tag["value"].as_str().map(str::to_string),
                        "k8s.pod.name" | "pod" => pod_name = tag["value"].as_str().map(str::to_string),
                        "http.status_code" => http_status = tag["value"].as_u64().map(|n| n as u16),
                        "error" if tag["value"].as_bool() == Some(true) => is_err = true,
                        _ => {}
                    }
                }
                let layer = if sql_stmt.is_some() || db_wait.is_some() {
                    "database"
                } else if pod_name.is_some() {
                    "pod"
                } else {
                    "downstream"
                };
                let ts = DateTime::from_timestamp_micros(start_us as i64)
                    .map(|dt| dt.to_rfc3339_opts(chrono::SecondsFormat::Millis, true));
                spans.push(TraceSpanInput {
                    span_id: sid,
                    parent_span_id: parent,
                    service: svc,
                    operation: op,
                    layer: layer.into(),
                    pod_name,
                    host: None,
                    start_offset_ms: (start_us.saturating_sub(min_start_us)) as f64 / 1000.0,
                    duration_ms: dur_us as f64 / 1000.0,
                    timestamp: ts,
                    status: Some(if is_err { "error" } else { "ok" }.into()),
                    http_status,
                    sql_statement: sql_stmt,
                    db_wait_event: db_wait,
                    error_message: None,
                    evidence: Some(redact_sensitive(&s.to_string())),
                    source: Some(default_source.to_string()),
                });
            }
        }
    }

    (trace_id, spans, releases)
}

fn parse_kv_or_json_log_span(line: &str, idx: usize, source: &str) -> Option<TraceSpanInput> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.starts_with('{') {
        if let Ok(v) = serde_json::from_str::<Value>(trimmed) {
            let dur = v["duration_ms"]
                .as_f64()
                .or_else(|| v["durationMs"].as_f64())
                .or_else(|| v["latency_ms"].as_f64())
                .unwrap_or(0.0);
            let svc = v["service"]
                .as_str()
                .or_else(|| v["app"].as_str())
                .unwrap_or("service")
                .to_string();
            let op = v["operation"]
                .as_str()
                .or_else(|| v["path"].as_str())
                .or_else(|| v["msg"].as_str())
                .unwrap_or("log-event")
                .to_string();
            let sql_stmt = v["sql"].as_str().map(str::to_string);
            let db_wait = v["wait_event"].as_str().or_else(|| v["db_wait"].as_str()).map(str::to_string);
            let layer = v["layer"]
                .as_str()
                .unwrap_or(if sql_stmt.is_some() || db_wait.is_some() { "database" } else { "pod" })
                .to_string();
            return Some(TraceSpanInput {
                span_id: format!("log-{idx}"),
                parent_span_id: None,
                service: svc,
                operation: op,
                layer,
                pod_name: v["pod"].as_str().map(str::to_string),
                host: v["host"].as_str().map(str::to_string),
                start_offset_ms: v["start_offset_ms"].as_f64().unwrap_or(0.0),
                duration_ms: dur,
                timestamp: v["timestamp"].as_str().or_else(|| v["ts"].as_str()).map(str::to_string),
                status: v["level"].as_str().and_then(|l| {
                    if l.eq_ignore_ascii_case("error") { Some("error".into()) } else { None }
                }),
                http_status: v["status"].as_u64().map(|n| n as u16),
                sql_statement: sql_stmt,
                db_wait_event: db_wait,
                error_message: v["error"].as_str().map(str::to_string),
                evidence: Some(redact_sensitive(trimmed)),
                source: Some(source.to_string()),
            });
        }
    }
    // Extract `duration_ms=123` or `800ms` tokens from plain logs
    let mut dur = 0.0f64;
    let mut pod = None;
    for tok in trimmed.split_whitespace() {
        if let Some(v) = tok.strip_prefix("duration_ms=").or_else(|| tok.strip_prefix("latency_ms=")) {
            if let Ok(n) = v.trim_end_matches(|c: char| !c.is_ascii_digit() && c != '.').parse::<f64>() {
                dur = n;
            }
        } else if let Some(v) = tok.strip_prefix("pod=") {
            pod = Some(v.to_string());
        }
    }
    let ts = crate::agent_tools::extract_iso_timestamp(trimmed).map(str::to_string);
    let is_err = trimmed.contains("ERROR") || trimmed.contains("timeout") || trimmed.contains("502") || trimmed.contains("500");
    let lower = trimmed.to_ascii_lowercase();
    let layer = if lower.contains("mysql") || lower.contains("postgres") || lower.contains("sqlite") || lower.contains("lock wait") || lower.contains("select ") {
        "database"
    } else {
        "pod"
    };
    Some(TraceSpanInput {
        span_id: format!("log-{idx}"),
        parent_span_id: None,
        service: pod.clone().unwrap_or_else(|| "log-source".into()),
        operation: trimmed.chars().take(120).collect(),
        layer: layer.into(),
        pod_name: pod,
        host: None,
        start_offset_ms: 0.0,
        duration_ms: dur,
        timestamp: ts,
        status: Some(if is_err { "error" } else { "ok" }.into()),
        http_status: None,
        sql_statement: None,
        db_wait_event: None,
        error_message: is_err.then(|| trimmed.chars().take(200).collect()),
        evidence: Some(redact_sensitive(trimmed)),
        source: Some(source.to_string()),
    })
}

// ── Core Causal Attribution & Release Alignment Analyzer ─────────────────────

pub fn analyze_trace(
    trace_id: &str,
    raw_spans: Vec<TraceSpanInput>,
    releases: Vec<ReleaseEventInput>,
    sources_used: Vec<String>,
    gaps: Vec<String>,
    elapsed_ms: u64,
) -> TraceDiagnoseReport {
    let now_ts = Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    let mut spans_in = raw_spans;
    for (idx, sp) in spans_in.iter_mut().enumerate() {
        if sp.span_id.trim().is_empty() {
            sp.span_id = format!("span-{idx}");
        }
        if sp.duration_ms < 0.0 {
            sp.duration_ms = 0.0;
        }
        if sp.start_offset_ms < 0.0 {
            sp.start_offset_ms = 0.0;
        }
    }

    // Derive base event timestamp if spans carry RFC3339 timestamps
    let parsed_ts: Vec<Option<DateTime<Utc>>> = spans_in
        .iter()
        .map(|s| {
            s.timestamp
                .as_deref()
                .and_then(|t| DateTime::parse_from_rfc3339(t).ok())
                .map(|d| d.with_timezone(&Utc))
        })
        .collect();
    let earliest_dt = parsed_ts.iter().flatten().min().copied();
    if let Some(base_dt) = earliest_dt {
        for (sp, dt_opt) in spans_in.iter_mut().zip(parsed_ts.iter()) {
            if sp.start_offset_ms == 0.0 {
                if let Some(dt) = dt_opt {
                    let diff = (*dt - base_dt).num_milliseconds();
                    // Guard against cross-source clock skew or historical slow-log timestamps
                    // blowing up single-request end-to-end duration.
                    if diff > 0 && diff <= 600_000 {
                        sp.start_offset_ms = diff as f64;
                    }
                }
            }
        }
    }

    let trace_start_time = earliest_dt
        .map(|d| d.to_rfc3339_opts(chrono::SecondsFormat::Millis, true))
        .unwrap_or_else(|| now_ts.clone());

    // Build parent -> children map & depths
    let mut children_map: HashMap<String, Vec<usize>> = HashMap::new();
    let id_set: HashMap<String, usize> = spans_in
        .iter()
        .enumerate()
        .map(|(i, s)| (s.span_id.clone(), i))
        .collect();
    for (i, sp) in spans_in.iter().enumerate() {
        if let Some(ref pid) = sp.parent_span_id {
            if id_set.contains_key(pid) && pid != &sp.span_id {
                children_map.entry(pid.clone()).or_default().push(i);
            }
        }
    }

    let compute_depth = |idx: usize| -> usize {
        let mut d = 0usize;
        let mut cur = idx;
        let mut guard = 0usize;
        while guard < 16 {
            guard += 1;
            let Some(ref pid) = spans_in[cur].parent_span_id else {
                break;
            };
            let Some(&pidx) = id_set.get(pid) else {
                break;
            };
            if pidx == cur {
                break;
            }
            d += 1;
            cur = pidx;
        }
        d
    };

    // Total end-to-end trace duration
    let total_duration_ms = spans_in
        .iter()
        .map(|s| s.start_offset_ms + s.duration_ms)
        .fold(0.0f64, f64::max)
        .max(
            spans_in
                .iter()
                .map(|s| s.duration_ms)
                .fold(0.0f64, f64::max),
        );
    let denom = if total_duration_ms > 0.0 {
        total_duration_ms
    } else {
        1.0
    };

    // Compute exclusive self time for every span by merging direct child intervals (prevents double-counting parallel children!)
    let mut nodes: Vec<TraceSpanNode> = Vec::with_capacity(spans_in.len());
    let mut layer_breakdown_ms: BTreeMap<String, f64> = BTreeMap::new();

    for (i, sp) in spans_in.iter().enumerate() {
        let mut child_intervals: Vec<(f64, f64)> = children_map
            .get(&sp.span_id)
            .into_iter()
            .flatten()
            .map(|&ci| {
                let c = &spans_in[ci];
                let s0 = c.start_offset_ms.max(sp.start_offset_ms);
                let s1 = (c.start_offset_ms + c.duration_ms).min(sp.start_offset_ms + sp.duration_ms);
                (s0, s1.max(s0))
            })
            .collect();
        child_intervals.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut covered = 0.0f64;
        let mut cur_range: Option<(f64, f64)> = None;
        for (a, b) in child_intervals {
            if let Some((ra, rb)) = cur_range {
                if a <= rb {
                    cur_range = Some((ra, rb.max(b)));
                } else {
                    covered += rb - ra;
                    cur_range = Some((a, b));
                }
            } else {
                cur_range = Some((a, b));
            }
        }
        if let Some((ra, rb)) = cur_range {
            covered += rb - ra;
        }
        let self_ms = (sp.duration_ms - covered).max(0.0);
        let share_pct = ((self_ms / denom) * 100.0 * 10.0).round() / 10.0;
        let is_err = sp.status.as_deref() == Some("error")
            || sp.error_message.is_some()
            || sp.http_status.is_some_and(|c| c >= 500);
        let status = if is_err {
            "error"
        } else if share_pct >= 30.0 || self_ms >= 250.0 {
            "slow"
        } else {
            "ok"
        };
        let is_bottleneck = is_err || share_pct >= 35.0;
        *layer_breakdown_ms.entry(sp.layer.clone()).or_insert(0.0) +=
            (self_ms * 10.0).round() / 10.0;

        nodes.push(TraceSpanNode {
            span_id: sp.span_id.clone(),
            parent_span_id: sp.parent_span_id.clone(),
            depth: compute_depth(i),
            service: sp.service.clone(),
            operation: sp.operation.clone(),
            layer: sp.layer.clone(),
            pod_name: sp.pod_name.clone(),
            host: sp.host.clone(),
            start_offset_ms: (sp.start_offset_ms * 10.0).round() / 10.0,
            duration_ms: (sp.duration_ms * 10.0).round() / 10.0,
            self_ms: (self_ms * 10.0).round() / 10.0,
            share_pct,
            is_critical_bottleneck: is_bottleneck,
            status: status.into(),
            timestamp: sp.timestamp.clone(),
            time_source: if sp.timestamp.is_some() {
                "event_time".into()
            } else {
                "observed_time".into()
            },
            http_status: sp.http_status,
            sql_statement: sp.sql_statement.clone(),
            db_wait_event: sp.db_wait_event.clone(),
            error_message: sp.error_message.clone(),
            evidence: sp.evidence.clone().map(|e| redact_sensitive(&e)),
            source: sp.source.clone().unwrap_or_else(|| "trace".into()),
            correlation: "correlated".into(),
        });
    }

    nodes.sort_by(|a, b| {
        a.start_offset_ms
            .total_cmp(&b.start_offset_ms)
            .then(a.depth.cmp(&b.depth))
            .then(a.span_id.cmp(&b.span_id))
    });

    // Rank root-cause candidates by causal latency share + error causality!
    let mut scored: Vec<(f64, TraceRootCause)> = nodes
        .iter()
        .filter(|n| n.self_ms > 0.0 || n.status == "error")
        .map(|n| {
            let err_boost = if n.status == "error" { 50.0 } else { 0.0 };
            let score = n.share_pct + err_boost;
            let confidence = if n.share_pct >= 50.0 || (n.status == "error" && n.share_pct >= 20.0) {
                "high"
            } else if n.share_pct >= 20.0 || n.status == "error" {
                "medium"
            } else {
                "low"
            };
            let title = if let Some(ref wait) = n.db_wait_event {
                format!(
                    "数据库等待「{}」独占 {:.0}ms（占总耗时 {:.1}%）",
                    wait, n.self_ms, n.share_pct
                )
            } else if let Some(ref err) = n.error_message {
                format!(
                    "{} / {} 触发错误（{:.0}ms · {:.1}%）：{}",
                    n.service,
                    n.operation,
                    n.self_ms,
                    n.share_pct,
                    err.chars().take(80).collect::<String>()
                )
            } else {
                format!(
                    "{}（{}）独占 {:.0}ms（占总耗时 {:.1}%）",
                    n.service, n.operation, n.self_ms, n.share_pct
                )
            };
            let mut ev_parts = Vec::new();
            if let Some(ref pod) = n.pod_name {
                ev_parts.push(format!("Pod={pod}"));
            }
            if let Some(ref sql) = n.sql_statement {
                ev_parts.push(format!("SQL={}", sql.chars().take(120).collect::<String>()));
            }
            if let Some(ref wait) = n.db_wait_event {
                ev_parts.push(format!("Wait={wait}"));
            }
            if let Some(code) = n.http_status {
                ev_parts.push(format!("HTTP={code}"));
            }
            if ev_parts.is_empty() {
                ev_parts.push(format!("layer={} self={:.1}ms total={:.1}ms", n.layer, n.self_ms, n.duration_ms));
            }
            let next_check = match n.layer.as_str() {
                "database" => "检查对应 SQL 执行计划、索引缺失或并发锁阻塞（conch_db_inspect locks/slow_queries）".into(),
                "pod" => "核对对应 Pod 近期版本变更（conch_kube_release_verify）与容器 CPU/GC 指标".into(),
                "downstream" => "核查下游接口超时、重试放大或连接池耗尽".into(),
                _ => "检查上游网关转发与节点资源水位".into(),
            };
            (
                score,
                TraceRootCause {
                    rank: 0,
                    title,
                    layer: n.layer.clone(),
                    service: n.service.clone(),
                    span_id: n.span_id.clone(),
                    attribution_ms: n.self_ms,
                    share_pct: n.share_pct,
                    confidence: confidence.into(),
                    evidence_summary: ev_parts.join(" · "),
                    raw_evidence: n.evidence.clone(),
                    next_check,
                    correlation: "correlated".into(),
                },
            )
        })
        .collect();

    scored.sort_by(|a, b| {
        b.0.total_cmp(&a.0)
            .then(b.1.attribution_ms.total_cmp(&a.1.attribution_ms))
    });
    let mut root_causes: Vec<TraceRootCause> = scored
        .into_iter()
        .take(5)
        .enumerate()
        .map(|(i, (_, mut rc))| {
            rc.rank = i + 1;
            rc
        })
        .collect();

    // Release alignment against trace_start_time
    let trace_dt = DateTime::parse_from_rfc3339(&trace_start_time)
        .ok()
        .map(|d| d.with_timezone(&Utc));
    let mut release_alignments = Vec::new();
    for rel in releases {
        let rel_dt = DateTime::parse_from_rfc3339(&rel.released_at)
            .ok()
            .map(|d| d.with_timezone(&Utc));
        let delta_secs = match (trace_dt, rel_dt) {
            (Some(t), Some(r)) => Some((t - r).num_seconds()),
            _ => None,
        };
        let suspect = delta_secs.is_some_and(|d| (0..=3600).contains(&d));
        let summary = match delta_secs {
            Some(d) if (0..60).contains(&d) => format!("发布于慢请求前 {d} 秒（高度疑似关联变更）"),
            Some(d) if (60..=3600).contains(&d) => format!("发布于慢请求前 {} 分钟（近期变更窗口内）", d / 60),
            Some(d) if d > 3600 => format!("发布于慢请求前 {:.1} 小时", d as f64 / 3600.0),
            Some(d) => format!("发布晚于该请求 {} 秒", -d),
            None => "已记录发布时间，等待时间对齐".into(),
        };
        release_alignments.push(ReleaseAlignmentItem {
            service: rel.service,
            namespace: rel.namespace,
            revision: rel.revision,
            image: rel.image,
            replica_set: rel.replica_set,
            released_at: rel.released_at,
            delta_before_trace_secs: delta_secs,
            suspect_recent_release: suspect,
            summary,
        });
    }
    release_alignments.sort_by(|a, b| {
        b.suspect_recent_release
            .cmp(&a.suspect_recent_release)
            .then(
                a.delta_before_trace_secs
                    .unwrap_or(i64::MAX)
                    .abs()
                    .cmp(&b.delta_before_trace_secs.unwrap_or(i64::MAX).abs()),
            )
    });

    // If there is a suspect recent release matching top root cause service, attach a release note.
    if let (Some(top), Some(rel)) = (root_causes.first_mut(), release_alignments.iter().find(|r| r.suspect_recent_release)) {
        top.evidence_summary = format!(
            "{} · 对齐近期发布：{} ({})",
            top.evidence_summary, rel.service, rel.summary
        );
    }

    // Build unified chronological timeline (releases + trace spans)
    let mut timeline = Vec::new();
    for rel in &release_alignments {
        timeline.push(TraceEventTimelineItem {
            timestamp: rel.released_at.clone(),
            offset_ms: rel.delta_before_trace_secs.map(|s| -(s as f64) * 1000.0).unwrap_or(0.0),
            time_source: "event_time".into(),
            layer: "release".into(),
            asset: format!(
                "{}{}",
                rel.service,
                rel.revision.as_deref().map(|r| format!(" rev#{r}")).unwrap_or_default()
            ),
            severity: if rel.suspect_recent_release { "warning".into() } else { "info".into() },
            summary: format!(
                "{}{}",
                rel.summary,
                rel.image.as_deref().map(|i| format!(" · {i}")).unwrap_or_default()
            ),
            span_id: None,
        });
    }
    for n in &nodes {
        timeline.push(TraceEventTimelineItem {
            timestamp: n.timestamp.clone().unwrap_or_else(|| trace_start_time.clone()),
            offset_ms: n.start_offset_ms,
            time_source: n.time_source.clone(),
            layer: n.layer.clone(),
            asset: n.pod_name.clone().unwrap_or_else(|| n.service.clone()),
            severity: if n.status == "error" {
                "critical".into()
            } else if n.is_critical_bottleneck {
                "warning".into()
            } else {
                "info".into()
            },
            summary: format!(
                "{} · 总耗时 {:.1}ms / 独占 {:.1}ms ({:.1}%)",
                n.operation, n.duration_ms, n.self_ms, n.share_pct
            ),
            span_id: Some(n.span_id.clone()),
        });
    }
    timeline.sort_by(|a, b| a.offset_ms.total_cmp(&b.offset_ms));

    let overall_status = if nodes.is_empty() {
        "no_data"
    } else if nodes.iter().any(|n| n.status == "error") {
        "error"
    } else if total_duration_ms >= 500.0 || nodes.iter().any(|n| n.is_critical_bottleneck) {
        "slow"
    } else {
        "ok"
    };

    let summary = if let Some(top) = root_causes.first() {
        format!(
            "总耗时 {:.0}ms，首要瓶颈：{}（独占 {:.0}ms / {:.1}%）",
            total_duration_ms, top.title, top.attribution_ms, top.share_pct
        )
    } else if nodes.is_empty() {
        "未采集到该 traceId 的 Span 或日志证据，请核对可观测连接或传入实时探活 URL。".into()
    } else {
        format!("共采集 {} 个 Span，总耗时 {:.0}ms。", nodes.len(), total_duration_ms)
    };

    TraceDiagnoseReport {
        trace_id: trace_id.to_string(),
        status: overall_status.into(),
        total_duration_ms: (total_duration_ms * 10.0).round() / 10.0,
        trace_start_time,
        summary,
        layer_breakdown_ms,
        spans: nodes,
        root_causes,
        concurrent_db_anomalies: Vec::new(),
        release_alignments,
        timeline,
        sources_used,
        gaps,
        elapsed_ms,
        is_sample: false,
    }
}

/// Extract SQL comments (`/* ... */`, `-- ...`, `# ...`) while skipping quoted string literals
/// (`'...'`, `"..."`, `` `...` ``) so business values or fake comments inside SQL strings are ignored.
fn extract_sql_comments(sql: &str) -> Vec<&str> {
    let bytes = sql.as_bytes();
    let n = bytes.len();
    let mut i = 0usize;
    let mut out = Vec::new();
    while i < n {
        match bytes[i] {
            b'\'' | b'"' | b'`' => {
                let quote = bytes[i];
                i += 1;
                while i < n {
                    if bytes[i] == b'\\' && quote != b'`' && i + 1 < n {
                        i += 2;
                    } else if bytes[i] == quote {
                        if i + 1 < n && bytes[i + 1] == quote {
                            i += 2;
                        } else {
                            i += 1;
                            break;
                        }
                    } else {
                        i += 1;
                    }
                }
            }
            b'/' if i + 1 < n && bytes[i + 1] == b'*' => {
                let start = i + 2;
                i += 2;
                let mut end = n;
                while i + 1 < n {
                    if bytes[i] == b'*' && bytes[i + 1] == b'/' {
                        end = i;
                        i += 2;
                        break;
                    }
                    i += 1;
                }
                if end == n {
                    i = n;
                }
                out.push(&sql[start..end]);
            }
            b'-' if i + 1 < n && bytes[i + 1] == b'-' => {
                let start = i + 2;
                i += 2;
                while i < n && bytes[i] != b'\n' {
                    i += 1;
                }
                out.push(&sql[start..i]);
            }
            b'#' => {
                let start = i + 1;
                i += 1;
                while i < n && bytes[i] != b'\n' {
                    i += 1;
                }
                out.push(&sql[start..i]);
            }
            _ => i += 1,
        }
    }
    out
}

fn is_explicit_trace_key(key_lower: &str) -> bool {
    matches!(
        key_lower,
        "trace_id"
            | "traceid"
            | "trace-id"
            | "x-trace-id"
            | "x_trace_id"
            | "xtraceid"
            | "otel_trace_id"
            | "otel-trace-id"
            | "dd.trace_id"
            | "traceparent"
            | "trace_parent"
            | "trace-parent"
            | "request_id"
            | "requestid"
            | "request-id"
            | "x-request-id"
            | "x_request_id"
            | "req_id"
            | "req-id"
            | "correlation_id"
            | "correlationid"
            | "correlation-id"
            | "x-correlation-id"
            | "x_correlation_id"
    )
}

fn trace_field_value_matches(key_lower: &str, raw_val: &str, expected_tid: &str) -> bool {
    let val = raw_val.trim();
    if val.is_empty() {
        return false;
    }
    if matches!(key_lower, "traceparent" | "trace_parent" | "trace-parent") {
        if val.eq_ignore_ascii_case(expected_tid) {
            return true;
        }
        let parts: Vec<&str> = val.split('-').collect();
        return parts.len() == 4
            && !parts[1].is_empty()
            && parts[1].eq_ignore_ascii_case(expected_tid);
    }
    val.eq_ignore_ascii_case(expected_tid)
}

fn read_quoted_slice(s: &str, start: usize) -> Option<(&str, usize)> {
    let bytes = s.as_bytes();
    let n = bytes.len();
    if start >= n || !matches!(bytes[start], b'\'' | b'"') {
        return None;
    }
    let quote = bytes[start];
    let mut i = start + 1;
    let content_start = i;
    while i < n {
        if bytes[i] == b'\\' && i + 1 < n {
            i += 2;
        } else if bytes[i] == quote {
            return Some((&s[content_start..i], i + 1));
        } else {
            i += 1;
        }
    }
    Some((&s[content_start..n], n))
}

fn comment_has_exact_trace_id(comment: &str, expected_tid: &str) -> bool {
    let bytes = comment.as_bytes();
    let n = bytes.len();
    let mut i = 0usize;
    let is_key_char = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.');
    let is_sep_delim = |b: u8| {
        b.is_ascii_whitespace()
            || matches!(b, b',' | b';' | b'{' | b'}' | b'(' | b')' | b'[' | b']' | b'*')
    };

    while i < n {
        while i < n && is_sep_delim(bytes[i]) {
            i += 1;
        }
        if i >= n {
            break;
        }
        let key_slice = if matches!(bytes[i], b'\'' | b'"') {
            let Some((k, next_i)) = read_quoted_slice(comment, i) else {
                i += 1;
                continue;
            };
            i = next_i;
            k
        } else if is_key_char(bytes[i]) {
            let start = i;
            while i < n && is_key_char(bytes[i]) {
                i += 1;
            }
            &comment[start..i]
        } else {
            i += 1;
            continue;
        };

        while i < n && matches!(bytes[i], b' ' | b'\t') {
            i += 1;
        }
        if i >= n || !matches!(bytes[i], b'=' | b':') {
            continue;
        }
        let sep = bytes[i];
        i += 1;
        while i < n && matches!(bytes[i], b' ' | b'\t') {
            i += 1;
        }
        if i >= n {
            break;
        }

        let key_lower = key_slice.trim().to_ascii_lowercase();
        if is_explicit_trace_key(&key_lower) {
            let val_slice = if matches!(bytes[i], b'\'' | b'"') {
                let Some((v, next_i)) = read_quoted_slice(comment, i) else {
                    continue;
                };
                i = next_i;
                v
            } else {
                let start = i;
                while i < n
                    && !bytes[i].is_ascii_whitespace()
                    && !matches!(
                        bytes[i],
                        b',' | b';' | b'}' | b')' | b']' | b'\'' | b'"'
                    )
                {
                    i += 1;
                }
                &comment[start..i]
            };
            if trace_field_value_matches(&key_lower, val_slice, expected_tid) {
                return true;
            }
        } else if matches!(bytes[i], b'\'' | b'"') {
            // Skip quoted values of non-trace keys (e.g. `note="trace_id=abc123"`) so nested text is ignored.
            if let Some((_, next_i)) = read_quoted_slice(comment, i) {
                i = next_i;
            }
        } else if sep == b'=' {
            // Skip unquoted value of non-trace `k=v` pairs (e.g. `sku=abc123`).
            while i < n
                && !bytes[i].is_ascii_whitespace()
                && !matches!(bytes[i], b',' | b';' | b'}' | b')' | b']')
            {
                i += 1;
            }
        }
    }
    false
}

/// Determine whether a live MySQL `processlist` / PostgreSQL `pg_stat_activity` SQL statement
/// carries explicit, whole-token trace correlation inside SQL comments (e.g. `/* trace_id=abc123 */`,
/// `/* traceparent='00-<traceId>-<spanId>-01' */`, or `-- x-trace-id: abc123`).
/// Rejects substring/prefix matches (`abc123` inside `abc1234`), business WHERE columns (`WHERE sku='abc123'`),
/// string literals containing fake comments, and synthetic fallback trace IDs.
pub(crate) fn is_db_query_correlated_to_trace(
    trace_id: &str,
    sql_text: &str,
    trace_id_was_explicit: bool,
) -> bool {
    if !trace_id_was_explicit {
        return false;
    }
    let tid = trace_id.trim();
    if tid.len() < 6 || sql_text.trim().is_empty() {
        return false;
    }
    extract_sql_comments(sql_text)
        .into_iter()
        .any(|comment| comment_has_exact_trace_id(comment, tid))
}

/// Classify a database slow/active query row into either a trace-correlated `TraceSpanInput`
/// (when explicitly filtered by `trace_id` in SQL or carrying `trace_id` in SQL comments) OR
/// a `ConcurrentDbAnomaly` (concurrent DB pressure that must NOT be blamed as confirmed root cause).
#[derive(Debug, Clone)]
pub(crate) enum DbQueryClassification {
    Correlated(TraceSpanInput),
    Concurrent(ConcurrentDbAnomaly),
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn classify_db_query_row(
    db_id: &str,
    db_name: &str,
    db_type: &str,
    host: &str,
    row_index: usize,
    root_parent: Option<String>,
    trace_id: &str,
    trace_id_was_explicit: bool,
    sql_filtered_by_trace_id: bool,
    sql_text: &str,
    wait: &str,
    dur: f64,
    ts: Option<String>,
) -> DbQueryClassification {
    let redacted_ev = redact_sensitive(&format!(
        "db={db_name} ({db_type}) wait={wait} duration_ms={dur:.1} sql={sql_text}"
    ));
    let correlated = sql_filtered_by_trace_id
        || is_db_query_correlated_to_trace(trace_id, sql_text, trace_id_was_explicit);
    if correlated {
        DbQueryClassification::Correlated(TraceSpanInput {
            span_id: format!("db-{row_index}"),
            parent_span_id: root_parent,
            service: db_name.to_string(),
            operation: format!("{db_type} {wait}"),
            layer: "database".into(),
            pod_name: None,
            host: Some(host.to_string()),
            start_offset_ms: 0.0,
            duration_ms: dur,
            timestamp: ts,
            status: Some(if dur >= 250.0 { "slow" } else { "ok" }.into()),
            http_status: None,
            sql_statement: (!sql_text.is_empty()).then(|| sql_text.to_string()),
            db_wait_event: Some(wait.to_string()),
            error_message: None,
            evidence: Some(redacted_ev),
            source: Some(format!("database:{db_id}")),
        })
    } else {
        DbQueryClassification::Concurrent(ConcurrentDbAnomaly {
            id: format!("db-concurrent-{row_index}"),
            db_id: db_id.to_string(),
            db_name: db_name.to_string(),
            db_type: db_type.to_string(),
            host: host.to_string(),
            wait_event: wait.to_string(),
            duration_ms: (dur * 10.0).round() / 10.0,
            sql_statement: (!sql_text.is_empty()).then(|| redact_sensitive(sql_text)),
            timestamp: ts,
            correlation: "concurrent_uncorrelated".into(),
            reason: "同时发生的库内活跃查询，未在 SQL 或上下文中匹配到本次 traceId；已单独展示，不直接归因为本次慢请求根因。".into(),
            evidence: redacted_ev,
        })
    }
}

// ── Live Multi-Source Collector ──────────────────────────────────────────────

pub async fn run_trace_diagnose<R: OpsRuntime>(
    store: &Mutex<Store>,
    runtime: &R,
    auth: &CallerAuthContext,
    req: &TraceDiagnoseRequest,
) -> Result<TraceDiagnoseReport, String> {
    let started = Instant::now();
    let timeout_secs = req.timeout_secs.unwrap_or(15).clamp(5, 45);
    let mut trace_id_was_explicit = req
        .trace_id
        .as_deref()
        .map(str::trim)
        .is_some_and(|s| !s.is_empty());
    let mut trace_id = req
        .trace_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| format!("conch-tr-{}", Utc::now().timestamp_millis()));

    let mut collected_spans = req.spans.clone();
    let mut concurrent_db_anomalies: Vec<ConcurrentDbAnomaly> = Vec::new();
    let mut collected_releases = req.release_events.clone();
    let mut sources_used = Vec::new();
    let mut gaps = Vec::new();

    if !collected_spans.is_empty() {
        sources_used.push("inline_spans".into());
    }

    if req.offline_sample {
        sources_used.push("offline_sample".into());
        let mut report = analyze_trace(
            &trace_id,
            collected_spans,
            collected_releases,
            sources_used,
            gaps,
            started.elapsed().as_millis() as u64,
        );
        report.concurrent_db_anomalies = req.sample_concurrent_db_anomalies.clone();
        report.is_sample = true;
        return Ok(report);
    }

    // Resolve topology hints when `service` is specified
    let mut obs_id = req.obs_id.clone();
    let mut db_id = req.db_id.clone();
    let mut kube_context = req.kube_context.clone();
    let mut probe_url = req.url.clone();

    if let Some(svc_q) = req.service.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let topo_res = topology::query_service_topology(store, runtime, auth, Some(svc_q), None, true).await;
        if let Ok(topo) = topo_res {
            if let Some(svc) = topo.services.first() {
                sources_used.push(format!("topology:{}", svc.name));
                if probe_url.is_none() && !svc.entry_url.trim().is_empty() {
                    probe_url = Some(svc.entry_url.clone());
                }
                for edge in &svc.edges {
                    match edge.target_kind.as_str() {
                        "observability" if obs_id.is_none() => obs_id = Some(edge.target_id.clone()),
                        "database" if db_id.is_none() => db_id = Some(edge.target_id.clone()),
                        "kube_cluster" if kube_context.is_none() => kube_context = Some(edge.target_id.clone()),
                        _ => {}
                    }
                }
            }
        }
    }

    // 1. Optional live read-only HTTP probe (captures Server-Timing, X-Trace-Id, JSON spans)
    if let Some(url) = probe_url.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        if !(url.starts_with("http://") || url.starts_with("https://")) {
            gaps.push(format!("忽略非法探活 URL：{url}"));
        } else if url.contains("169.254.169.254") || url.contains("metadata.google.internal") {
            gaps.push("已拦截云元数据地址访问".into());
        } else {
            let t0 = Instant::now();
            let req_ts = Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
            let client = reqwest::Client::builder()
                .timeout(Duration::from_secs(timeout_secs))
                .build();
            match client {
                Ok(c) => match c.get(url).header("X-Trace-Id", &trace_id).send().await {
                    Ok(resp) => {
                        let status_code = resp.status().as_u16();
                        if let Some(hdr_tid) = resp
                            .headers()
                            .get("x-trace-id")
                            .or_else(|| resp.headers().get("trace-id"))
                            .and_then(|v| v.to_str().ok())
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                        {
                            trace_id = hdr_tid.to_string();
                            trace_id_was_explicit = true;
                        }
                        let server_timing = resp
                            .headers()
                            .get("server-timing")
                            .and_then(|v| v.to_str().ok())
                            .map(str::to_string);
                        let body = resp.text().await.unwrap_or_default();
                        let http_ms = t0.elapsed().as_secs_f64() * 1000.0;
                        sources_used.push(format!("http_probe:{url}"));

                        let mut added_from_http = false;
                        if let Ok(json_body) = serde_json::from_str::<Value>(&body) {
                            let (maybe_tid, body_spans, body_rels) =
                                parse_trace_json_payload(&json_body, "http_trace_body");
                            if let Some(t) = maybe_tid {
                                trace_id = t;
                                trace_id_was_explicit = true;
                            }
                            if !body_spans.is_empty() {
                                collected_spans.extend(body_spans);
                                added_from_http = true;
                            }
                            collected_releases.extend(body_rels);
                        }
                        if !added_from_http {
                            if let Some(st) = server_timing {
                                let st_spans = parse_server_timing_header(&st, Some(&req_ts));
                                if !st_spans.is_empty() {
                                    collected_spans.extend(st_spans);
                                    added_from_http = true;
                                }
                            }
                        }
                        if !added_from_http {
                            collected_spans.push(TraceSpanInput {
                                span_id: "http-root".into(),
                                parent_span_id: None,
                                service: req.service.clone().unwrap_or_else(|| "http-endpoint".into()),
                                operation: format!("GET {url}"),
                                layer: "gateway".into(),
                                pod_name: None,
                                host: None,
                                start_offset_ms: 0.0,
                                duration_ms: http_ms,
                                timestamp: Some(req_ts),
                                status: Some(if status_code >= 500 { "error" } else { "ok" }.into()),
                                http_status: Some(status_code),
                                sql_statement: None,
                                db_wait_event: None,
                                error_message: (status_code >= 500).then(|| format!("HTTP {status_code}")),
                                evidence: Some(redact_sensitive(&body.chars().take(500).collect::<String>())),
                                source: Some("http_probe".into()),
                            });
                        }
                    }
                    Err(e) => gaps.push(format!("HTTP 实时探活失败：{e}")),
                },
                Err(e) => gaps.push(format!("HTTP 客户端构建失败：{e}")),
            }
        }
    }

    // 2. Query configured Observability source (Loki / Elasticsearch) for `trace_id`
    if let Some(oid) = obs_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let obs_q = format!("\"{trace_id}\"");
        match observability_client::obs_query_internal(store, oid, None, &obs_q, Some(60), Some(30)).await {
            Ok(res) => {
                sources_used.push(format!("obs:{oid} ({})", res.kind));
                for (i, item) in res.items.iter().enumerate() {
                    if let Some(sp) = parse_kv_or_json_log_span(&item.body, i, &format!("obs:{oid}")) {
                        collected_spans.push(sp);
                    }
                }
            }
            Err(e) => gaps.push(format!("可观测源「{oid}」检索 traceId 失败：{e}")),
        }
    }

    // 3. Query configured Database (SQLite / MySQL / PostgreSQL) for trace / slow query waits
    // Enforce unified DB connection-level AI/MCP access policy (`mcpAccess`, `optionsJson.env`,
    // `env_tag`, and stricter SSH jump-host environment inheritance).
    if let Some(did) = db_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let db_info_opt = store.lock().ok().and_then(|s| {
            let rec = s.db_connection_get(did).ok()?;
            let info = crate::mcp::db::build_db_connection_info(&s, &rec);
            Some((rec, info))
        });
        if let Some((rec, info)) = db_info_opt {
            if auth.is_db_allowed(&info.env, &info.mcp_access) {
                let db_type = rec.db_type.to_ascii_lowercase();
                let safe_tid = trace_id.replace('\'', "");
                let (query_sql, sql_filtered_by_trace_id) = match db_type.as_str() {
                    "sqlite" => (
                        Some(format!(
                            "SELECT trace_id, sql_text, wait_event, duration_ms, started_at FROM slow_queries WHERE trace_id = '{safe_tid}' LIMIT 10"
                        )),
                        true,
                    ),
                    "postgresql" | "postgres" => (
                        Some(
                            "SELECT pid, state, wait_event_type, wait_event, EXTRACT(EPOCH FROM (now() - query_start))*1000 AS duration_ms, query FROM pg_stat_activity WHERE state <> 'idle' ORDER BY query_start ASC LIMIT 10".to_string(),
                        ),
                        false,
                    ),
                    "mysql" | "mariadb" => (
                        Some(
                            "SELECT id, user, state, time * 1000 AS duration_ms, info AS query FROM information_schema.processlist WHERE command <> 'Sleep' ORDER BY time DESC LIMIT 10".to_string(),
                        ),
                        false,
                    ),
                    _ => (None, false),
                };
                if let Some(sql) = query_sql {
                    match sql_client::execute_readonly_query_from_store(store, did, &sql, None, 10).await {
                        Ok(res) => {
                            sources_used.push(format!("database:{} ({})", rec.name, rec.db_type));
                            let col_idx = |names: &[&str]| -> Option<usize> {
                                res.columns.iter().position(|c| {
                                    let cl = c.to_ascii_lowercase();
                                    names.iter().any(|n| cl == *n)
                                })
                            };
                            let i_sql = col_idx(&["sql_text", "query", "info"]);
                            let i_wait = col_idx(&["wait_event", "state"]);
                            let i_dur = col_idx(&["duration_ms"]);
                            let i_ts = col_idx(&["started_at"]);
                            let mut uncorrelated_count = 0usize;
                            for (ridx, row) in res.rows.iter().enumerate() {
                                let cell_str = |idx: Option<usize>| -> Option<&str> {
                                    idx.and_then(|i| row.get(i)).and_then(Option::as_deref)
                                };
                                let sql_text = cell_str(i_sql).unwrap_or("").to_string();
                                let wait = cell_str(i_wait).unwrap_or("db_wait").to_string();
                                let dur = cell_str(i_dur)
                                    .and_then(|s| s.parse::<f64>().ok())
                                    .unwrap_or(0.0);
                                let ts = cell_str(i_ts).map(str::to_string);
                                if dur > 0.0 || !sql_text.is_empty() {
                                    let root_parent = collected_spans.first().map(|s| s.span_id.clone());
                                    match classify_db_query_row(
                                        &rec.id,
                                        &rec.name,
                                        &db_type,
                                        &rec.host,
                                        ridx,
                                        root_parent,
                                        &trace_id,
                                        trace_id_was_explicit,
                                        sql_filtered_by_trace_id,
                                        &sql_text,
                                        &wait,
                                        dur,
                                        ts,
                                    ) {
                                        DbQueryClassification::Correlated(correlated_span) => {
                                            collected_spans.push(correlated_span);
                                        }
                                        DbQueryClassification::Concurrent(concurrent) => {
                                            uncorrelated_count += 1;
                                            concurrent_db_anomalies.push(concurrent);
                                        }
                                    }
                                }
                            }
                            if uncorrelated_count > 0 {
                                gaps.push(format!(
                                    "数据库「{}」采集到 {} 条同时发生的活跃查询，但 SQL 中未携带 traceId={}，已单独列为「同期库内异常（未确认关联）」而未混入本次请求主调用链。",
                                    rec.name, uncorrelated_count, trace_id
                                ));
                            }
                        }
                        Err(e) => gaps.push(format!("数据库「{}」慢查询/等待取证未命中：{e}", rec.name)),
                    }
                }
            } else if info.mcp_access.eq_ignore_ascii_case("disabled") {
                gaps.push(format!(
                    "数据库「{}」已配置为禁止 AI/MCP 访问（mcpAccess=disabled），已跳过取证。",
                    rec.name
                ));
            } else {
                gaps.push(format!(
                    "数据库「{}」（有效环境 {}）不在当前授权环境范围内，已跳过取证。",
                    rec.name,
                    info.env.to_uppercase()
                ));
            }
        }
    }

    // 4. Query K8s ReplicaSets to align recent Deployment releases when kube_context is supplied
    if let Some(ctx) = kube_context.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let ns = req
            .kube_namespace
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("default");
        if crate::kube::label(ns) {
            let argv = vec![
                "kubectl".into(),
                format!("--context={ctx}"),
                "-n".into(),
                ns.into(),
                "get".into(),
                "replicasets".into(),
                "-o".into(),
                "json".into(),
            ];
            let kc = runtime.resolve_kubeconfig(ctx).await;
            match crate::mcp::tools::run_local_argv(
                &argv,
                12,
                kc.as_deref().map(std::path::Path::as_os_str),
            )
            .await
            {
                Ok((out, Some(0))) => {
                    if let Ok(val) = serde_json::from_str::<Value>(&out) {
                        sources_used.push(format!("kube_releases:{ctx}/{ns}"));
                        for rs in val["items"].as_array().into_iter().flatten() {
                            let replicas = rs["status"]["replicas"].as_u64().unwrap_or(0);
                            if replicas == 0 {
                                continue;
                            }
                            let owner_dep = rs["metadata"]["ownerReferences"]
                                .as_array()
                                .into_iter()
                                .flatten()
                                .find(|o| o["kind"].as_str() == Some("Deployment"))
                                .and_then(|o| o["name"].as_str())
                                .unwrap_or("");
                            if owner_dep.is_empty() {
                                continue;
                            }
                            if !req.deployments.is_empty()
                                && !req.deployments.iter().any(|d| d == owner_dep)
                            {
                                continue;
                            }
                            let created = rs["metadata"]["creationTimestamp"]
                                .as_str()
                                .unwrap_or("")
                                .to_string();
                            let rev = rs["metadata"]["annotations"]["deployment.kubernetes.io/revision"]
                                .as_str()
                                .map(str::to_string);
                            let image = rs["spec"]["template"]["spec"]["containers"]
                                .as_array()
                                .and_then(|c| c.first())
                                .and_then(|c| c["image"].as_str())
                                .map(str::to_string);
                            collected_releases.push(ReleaseEventInput {
                                service: owner_dep.to_string(),
                                namespace: Some(ns.to_string()),
                                revision: rev,
                                image,
                                replica_set: rs["metadata"]["name"].as_str().map(str::to_string),
                                released_at: created,
                            });
                        }
                    }
                }
                Ok((_, code)) => gaps.push(format!("K8s 发布历史采集失败（{ctx}/{ns} exit={code:?}）")),
                Err(e) => gaps.push(format!("K8s 发布历史采集异常（{ctx}/{ns}）：{e}")),
            }
        }
    }

    let mut report = analyze_trace(
        &trace_id,
        collected_spans,
        collected_releases,
        sources_used,
        gaps,
        started.elapsed().as_millis() as u64,
    );
    report.concurrent_db_anomalies = concurrent_db_anomalies;
    Ok(report)
}
