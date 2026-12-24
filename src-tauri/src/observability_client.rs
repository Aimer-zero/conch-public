//! M7 Standalone Observability & Search Client (`Elasticsearch / OpenSearch`, `Prometheus`, `Loki`).
//!
//! Powered by Conch's unified `infra_transport::prepare_http_context` (Direct, SSH Tunnel, and
//! Kubernetes Service port-forward), with OS Keychain auth secrets and automatic output redaction.

use crate::{
    infra_transport::{
        self, base_http_url_for_infra, channel_for_infra, load_infra_conn_and_secret_async,
        pct_encode_segment,
    },
    redact::redact_sensitive,
    store::{InfraConnection, Store},
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    sync::Mutex,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tauri::State;

const OP_TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ObsHealthSummary {
    pub kind: String,
    pub status: String, // "green" | "yellow" | "red" | "ok"
    pub title: String,
    pub stats: Vec<(String, String)>,
    pub elapsed_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ObsIndexInfo {
    pub name: String,
    pub health: String,
    pub status: String,
    pub docs_or_count: String,
    pub size: String,
    pub shards: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ObsAlertItem {
    pub name: String,
    pub state: String,
    pub severity: String,
    pub summary: String,
    pub labels: String,
    pub active_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ObsSeriesPoint {
    pub timestamp: i64,
    pub value: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ObsQueryItem {
    pub id: String,
    pub timestamp: String,
    pub labels: String,
    pub body: String,
    pub numeric_values: Vec<f64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub series_points: Vec<ObsSeriesPoint>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ObsQueryResult {
    pub kind: String,
    pub total: usize,
    pub items: Vec<ObsQueryItem>,
    pub raw_summary: String,
    pub elapsed_ms: u64,
}

fn default_port_for_obs(kind: &str) -> u16 {
    match kind.trim().to_ascii_lowercase().as_str() {
        "elasticsearch" | "opensearch" | "es" => 9200,
        "prometheus" | "prom" => 9090,
        "loki" => 3100,
        _ => 9200,
    }
}

async fn obs_http_request(
    store: &Mutex<Store>,
    conn: &InfraConnection,
    secret: &str,
    method: reqwest::Method,
    path_and_query: &str,
    body_json: Option<&str>,
) -> Result<(u16, String), String> {
    let fallback = default_port_for_obs(&conn.kind);
    let base = base_http_url_for_infra(conn, fallback)?;
    let full_url = format!("{base}{path_and_query}");
    let ch = channel_for_infra(conn, fallback)?;
    let ctx = infra_transport::prepare_http_context(store, &full_url, &ch, false, OP_TIMEOUT).await?;

    let mut req = ctx.request(method);
    let user = conn.username.trim();
    if !user.is_empty() {
        req = req.basic_auth(user, Some(secret));
    } else if !secret.is_empty() {
        if secret.starts_with("ApiKey ") || secret.starts_with("Bearer ") {
            req = req.header("Authorization", secret);
        } else {
            req = req.header("Authorization", format!("Bearer {secret}"));
        }
    }
    if let Some(b) = body_json {
        req = req
            .header("Content-Type", "application/json")
            .body(b.to_string());
    }
    let resp = req
        .send()
        .await
        .map_err(|e| format!("Observability HTTP 请求失败：{e}"))?;
    let status = resp.status().as_u16();
    let text = resp.text().await.unwrap_or_default();
    if !(200..300).contains(&status) {
        return Err(format!("HTTP {status}：{}", redact_sensitive(text.trim())));
    }
    Ok((status, text))
}

pub async fn obs_health_internal(
    store: &Mutex<Store>,
    connection_id: &str,
) -> Result<ObsHealthSummary, String> {
    let started = Instant::now();
    let (conn, secret) = load_infra_conn_and_secret_async(store, connection_id).await?;
    let kind = conn.kind.trim().to_ascii_lowercase();

    match kind.as_str() {
        "elasticsearch" | "opensearch" | "es" => {
            let (_, txt) =
                obs_http_request(store, &conn, &secret, reqwest::Method::GET, "/_cluster/health", None)
                    .await?;
            let v: Value = serde_json::from_str(&txt)
                .map_err(|e| format!("解析 ES 健康状态失败：{e}"))?;
            let status = v.get("status").and_then(Value::as_str).unwrap_or("unknown").to_string();
            let name = v.get("cluster_name").and_then(Value::as_str).unwrap_or(&conn.name).to_string();
            let nodes = v.get("number_of_nodes").and_then(Value::as_u64).unwrap_or(0);
            let active = v.get("active_shards").and_then(Value::as_u64).unwrap_or(0);
            let unassigned = v.get("unassigned_shards").and_then(Value::as_u64).unwrap_or(0);
            let relocating = v.get("relocating_shards").and_then(Value::as_u64).unwrap_or(0);
            Ok(ObsHealthSummary {
                kind,
                status,
                title: name,
                stats: vec![
                    ("Nodes".into(), nodes.to_string()),
                    ("Active Shards".into(), active.to_string()),
                    ("Unassigned".into(), unassigned.to_string()),
                    ("Relocating".into(), relocating.to_string()),
                ],
                elapsed_ms: started.elapsed().as_millis() as u64,
            })
        }
        "prometheus" | "prom" => {
            let build = obs_http_request(
                store,
                &conn,
                &secret,
                reqwest::Method::GET,
                "/api/v1/status/buildinfo",
                None,
            )
            .await
            .ok()
            .and_then(|(_, t)| serde_json::from_str::<Value>(&t).ok());
            let version = build
                .as_ref()
                .and_then(|v| v.pointer("/data/version"))
                .and_then(Value::as_str)
                .unwrap_or("ok")
                .to_string();
            let alerts_res = obs_http_request(
                store,
                &conn,
                &secret,
                reqwest::Method::GET,
                "/api/v1/alerts",
                None,
            )
            .await
            .ok()
            .and_then(|(_, t)| serde_json::from_str::<Value>(&t).ok());
            let alerts = alerts_res
                .as_ref()
                .and_then(|v| v.pointer("/data/alerts"))
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let firing = alerts
                .iter()
                .filter(|a| a.get("state").and_then(Value::as_str) == Some("firing"))
                .count();
            Ok(ObsHealthSummary {
                kind: "prometheus".into(),
                status: if firing > 0 { "yellow".into() } else { "green".into() },
                title: format!("Prometheus {version}"),
                stats: vec![
                    ("Version".into(), version),
                    ("Firing Alerts".into(), firing.to_string()),
                    ("Total Alerts".into(), alerts.len().to_string()),
                ],
                elapsed_ms: started.elapsed().as_millis() as u64,
            })
        }
        "loki" => {
            let labels_txt = obs_http_request(
                store,
                &conn,
                &secret,
                reqwest::Method::GET,
                "/loki/api/v1/labels",
                None,
            )
            .await?
            .1;
            let val: Value = serde_json::from_str(&labels_txt).unwrap_or_else(|_| json!({}));
            let label_count = val
                .get("data")
                .and_then(Value::as_array)
                .map(|a| a.len())
                .unwrap_or(0);
            Ok(ObsHealthSummary {
                kind: "loki".into(),
                status: "green".into(),
                title: conn.name.clone(),
                stats: vec![
                    ("Ready".into(), "ok".into()),
                    ("Labels".into(), label_count.to_string()),
                ],
                elapsed_ms: started.elapsed().as_millis() as u64,
            })
        }
        other => Err(format!("不支持的可观测数据源类型：{other}")),
    }
}

pub async fn obs_list_indices_internal(
    store: &Mutex<Store>,
    connection_id: &str,
) -> Result<Vec<ObsIndexInfo>, String> {
    let (conn, secret) = load_infra_conn_and_secret_async(store, connection_id).await?;
    let kind = conn.kind.trim().to_ascii_lowercase();

    match kind.as_str() {
        "elasticsearch" | "opensearch" | "es" => {
            let (_, txt) = obs_http_request(
                store,
                &conn,
                &secret,
                reqwest::Method::GET,
                "/_cat/indices?format=json&s=index:asc",
                None,
            )
            .await?;
            let arr: Vec<Value> = serde_json::from_str(&txt).unwrap_or_default();
            Ok(arr
                .into_iter()
                .take(200)
                .map(|row| ObsIndexInfo {
                    name: row.get("index").and_then(Value::as_str).unwrap_or("").to_string(),
                    health: row.get("health").and_then(Value::as_str).unwrap_or("-").to_string(),
                    status: row.get("status").and_then(Value::as_str).unwrap_or("-").to_string(),
                    docs_or_count: row.get("docs.count").and_then(Value::as_str).unwrap_or("0").to_string(),
                    size: row.get("store.size").and_then(Value::as_str).unwrap_or("-").to_string(),
                    shards: format!(
                        "{}p/{}r",
                        row.get("pri").and_then(Value::as_str).unwrap_or("-"),
                        row.get("rep").and_then(Value::as_str).unwrap_or("-")
                    ),
                })
                .collect())
        }
        "prometheus" | "prom" => {
            let (_, txt) = obs_http_request(
                store,
                &conn,
                &secret,
                reqwest::Method::GET,
                "/api/v1/label/__name__/values",
                None,
            )
            .await?;
            let v: Value = serde_json::from_str(&txt).unwrap_or_else(|_| json!({}));
            let names = v.get("data").and_then(Value::as_array).cloned().unwrap_or_default();
            Ok(names
                .into_iter()
                .take(200)
                .filter_map(|x| x.as_str().map(str::to_string))
                .map(|name| ObsIndexInfo {
                    name,
                    health: "green".into(),
                    status: "metric".into(),
                    docs_or_count: "-".into(),
                    size: "-".into(),
                    shards: "-".into(),
                })
                .collect())
        }
        "loki" => {
            let (_, txt) = obs_http_request(
                store,
                &conn,
                &secret,
                reqwest::Method::GET,
                "/loki/api/v1/labels",
                None,
            )
            .await?;
            let v: Value = serde_json::from_str(&txt).unwrap_or_else(|_| json!({}));
            let labels = v.get("data").and_then(Value::as_array).cloned().unwrap_or_default();
            Ok(labels
                .into_iter()
                .take(200)
                .filter_map(|x| x.as_str().map(str::to_string))
                .map(|name| ObsIndexInfo {
                    name,
                    health: "green".into(),
                    status: "label".into(),
                    docs_or_count: "-".into(),
                    size: "-".into(),
                    shards: "-".into(),
                })
                .collect())
        }
        other => Err(format!("不支持的可观测数据源类型：{other}")),
    }
}

pub async fn obs_list_alerts_internal(
    store: &Mutex<Store>,
    connection_id: &str,
) -> Result<Vec<ObsAlertItem>, String> {
    let (conn, secret) = load_infra_conn_and_secret_async(store, connection_id).await?;
    let kind = conn.kind.trim().to_ascii_lowercase();

    match kind.as_str() {
        "prometheus" | "prom" => {
            let (_, txt) =
                obs_http_request(store, &conn, &secret, reqwest::Method::GET, "/api/v1/alerts", None)
                    .await?;
            let v: Value = serde_json::from_str(&txt).unwrap_or_else(|_| json!({}));
            let arr = v
                .pointer("/data/alerts")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            Ok(arr
                .into_iter()
                .map(|a| {
                    let labels_obj = a.get("labels").cloned().unwrap_or_else(|| json!({}));
                    let ann = a.get("annotations").cloned().unwrap_or_else(|| json!({}));
                    ObsAlertItem {
                        name: labels_obj
                            .get("alertname")
                            .and_then(Value::as_str)
                            .unwrap_or("Alert")
                            .to_string(),
                        state: a.get("state").and_then(Value::as_str).unwrap_or("").to_string(),
                        severity: labels_obj
                            .get("severity")
                            .and_then(Value::as_str)
                            .unwrap_or("warning")
                            .to_string(),
                        summary: ann
                            .get("summary")
                            .or_else(|| ann.get("description"))
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string(),
                        labels: labels_obj.to_string(),
                        active_at: a.get("activeAt").and_then(Value::as_str).unwrap_or("").to_string(),
                    }
                })
                .collect())
        }
        "elasticsearch" | "opensearch" | "es" => {
            let (_, txt) = obs_http_request(
                store,
                &conn,
                &secret,
                reqwest::Method::GET,
                "/_cat/shards?format=json",
                None,
            )
            .await?;
            let arr: Vec<Value> = serde_json::from_str(&txt).unwrap_or_default();
            Ok(arr
                .into_iter()
                .filter(|s| s.get("state").and_then(Value::as_str) != Some("STARTED"))
                .take(100)
                .map(|s| ObsAlertItem {
                    name: format!(
                        "{} [shard {}]",
                        s.get("index").and_then(Value::as_str).unwrap_or("-"),
                        s.get("shard").and_then(Value::as_str).unwrap_or("-")
                    ),
                    state: s.get("state").and_then(Value::as_str).unwrap_or("UNASSIGNED").to_string(),
                    severity: "warning".into(),
                    summary: s.get("unassigned.reason").and_then(Value::as_str).unwrap_or("Shard not started").to_string(),
                    labels: format!(
                        "prirep={} node={}",
                        s.get("prirep").and_then(Value::as_str).unwrap_or("-"),
                        s.get("node").and_then(Value::as_str).unwrap_or("-")
                    ),
                    active_at: String::new(),
                })
                .collect())
        }
        "loki" => Ok(Vec::new()),
        other => Err(format!("不支持的可观测数据源类型：{other}")),
    }
}

pub async fn obs_query_internal(
    store: &Mutex<Store>,
    connection_id: &str,
    target: Option<&str>,
    query: &str,
    range_mins: Option<u64>,
    limit: Option<usize>,
) -> Result<ObsQueryResult, String> {
    let started = Instant::now();
    let (conn, secret) = load_infra_conn_and_secret_async(store, connection_id).await?;
    let kind = conn.kind.trim().to_ascii_lowercase();
    let cap = limit.unwrap_or(50).clamp(1, 200);
    let q = query.trim();

    match kind.as_str() {
        "elasticsearch" | "opensearch" | "es" => {
            let idx = target
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("_all");
            let encoded_idx = if idx == "_all" {
                "_all".to_string()
            } else {
                pct_encode_segment(idx)
            };
            let body = if q.is_empty() || q == "*" {
                json!({ "size": cap, "query": { "match_all": {} } }).to_string()
            } else if q.starts_with('{') {
                q.to_string()
            } else {
                json!({
                    "size": cap,
                    "query": { "query_string": { "query": q } }
                })
                .to_string()
            };
            let (_, txt) = obs_http_request(
                store,
                &conn,
                &secret,
                reqwest::Method::POST,
                &format!("/{encoded_idx}/_search"),
                Some(&body),
            )
            .await?;
            let v: Value = serde_json::from_str(&txt)
                .map_err(|e| format!("解析 ES 查询结果失败：{e}"))?;
            let hits = v
                .pointer("/hits/hits")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let total = v
                .pointer("/hits/total/value")
                .or_else(|| v.pointer("/hits/total"))
                .and_then(Value::as_u64)
                .unwrap_or(hits.len() as u64) as usize;
            let items = hits
                .into_iter()
                .map(|h| {
                    let src = h.get("_source").cloned().unwrap_or_else(|| json!({}));
                    let ts = src
                        .get("@timestamp")
                        .or_else(|| src.get("timestamp"))
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    ObsQueryItem {
                        id: h.get("_id").and_then(Value::as_str).unwrap_or("").to_string(),
                        timestamp: ts,
                        labels: h.get("_index").and_then(Value::as_str).unwrap_or(idx).to_string(),
                        body: redact_sensitive(
                            &serde_json::to_string_pretty(&src).unwrap_or_else(|_| src.to_string()),
                        ),
                        numeric_values: vec![],
                        series_points: vec![],
                    }
                })
                .collect();
            Ok(ObsQueryResult {
                kind,
                total,
                items,
                raw_summary: format!("total hits: {total}"),
                elapsed_ms: started.elapsed().as_millis() as u64,
            })
        }
        "prometheus" | "prom" => {
            if q.is_empty() {
                return Err("PromQL 查询表达式不能为空。".into());
            }
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            let mins = range_mins.unwrap_or(0);
            let path = if mins > 0 {
                let start = now.saturating_sub(mins * 60);
                let step = ((mins * 60) / 30).max(15);
                format!(
                    "/api/v1/query_range?query={}&start={start}&end={now}&step={step}",
                    pct_encode_segment(q)
                )
            } else {
                format!("/api/v1/query?query={}", pct_encode_segment(q))
            };
            let (_, txt) =
                obs_http_request(store, &conn, &secret, reqwest::Method::GET, &path, None).await?;
            let items = parse_prometheus_result_items(&txt, cap)?;
            let total = items.len();
            Ok(ObsQueryResult {
                kind: "prometheus".into(),
                total,
                items,
                raw_summary: format!("{total} series"),
                elapsed_ms: started.elapsed().as_millis() as u64,
            })
        }
        "loki" => {
            let logql = if q.is_empty() { "{job=~\".+\"}" } else { q };
            let now_ns = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            let mins = range_mins.unwrap_or(30).max(1) as u128;
            let start_ns = now_ns.saturating_sub(mins * 60 * 1_000_000_000);
            let path = format!(
                "/loki/api/v1/query_range?query={}&limit={cap}&start={start_ns}&end={now_ns}&direction=backward",
                pct_encode_segment(logql)
            );
            let (_, txt) =
                obs_http_request(store, &conn, &secret, reqwest::Method::GET, &path, None).await?;
            let v: Value = serde_json::from_str(&txt)
                .map_err(|e| format!("解析 Loki 响应失败：{e}"))?;
            let streams = v
                .pointer("/data/result")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let mut items = Vec::new();
            for st in streams {
                let labels = st.get("stream").map(|s| s.to_string()).unwrap_or_default();
                for pair in st.get("values").and_then(Value::as_array).into_iter().flatten() {
                    if items.len() >= cap {
                        break;
                    }
                    if let Some(arr) = pair.as_array() {
                        let ts = arr.first().and_then(Value::as_str).unwrap_or("").to_string();
                        let line = arr.get(1).and_then(Value::as_str).unwrap_or("");
                        items.push(ObsQueryItem {
                            id: format!("loki-{}", items.len()),
                            timestamp: ts,
                            labels: redact_sensitive(&labels),
                            body: redact_sensitive(line),
                            numeric_values: vec![],
                            series_points: vec![],
                        });
                    }
                }
            }
            let total = items.len();
            Ok(ObsQueryResult {
                kind: "loki".into(),
                total,
                items,
                raw_summary: format!("{total} log lines"),
                elapsed_ms: started.elapsed().as_millis() as u64,
            })
        }
        other => Err(format!("不支持的可观测数据源类型：{other}")),
    }
}

fn parse_prom_timestamp_secs(val: Option<&Value>) -> Option<i64> {
    let raw = val.and_then(|v| {
        v.as_f64()
            .or_else(|| v.as_str().and_then(|s| s.trim().parse::<f64>().ok()))
    })?;
    if !raw.is_finite() || raw <= 0.0 {
        return None;
    }
    // Strictly floor fractional seconds so a pre-release sample at (release - 0.1s) is NEVER rounded forward.
    Some(raw.floor() as i64)
}

fn parse_prom_sample_value(val: Option<&Value>) -> Option<(f64, String)> {
    let v = val?;
    if let Some(s) = v.as_str() {
        let f = s.trim().parse::<f64>().ok()?;
        if f.is_finite() {
            return Some((f, s.to_string()));
        }
        return None;
    }
    if let Some(f) = v.as_f64().filter(|f| f.is_finite()) {
        return Some((f, f.to_string()));
    }
    None
}

pub(crate) fn parse_prometheus_result_items(txt: &str, cap: usize) -> Result<Vec<ObsQueryItem>, String> {
    let v: Value =
        serde_json::from_str(txt).map_err(|e| format!("解析 Prometheus 响应失败：{e}"))?;
    let results = v
        .pointer("/data/result")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let items: Vec<ObsQueryItem> = results
        .into_iter()
        .take(cap)
        .enumerate()
        .map(|(idx, series)| {
            let labels = series.get("metric").map(|m| m.to_string()).unwrap_or_default();
            let mut nums = Vec::new();
            let mut series_points = Vec::new();
            let mut latest_str = String::new();
            let mut ts_str = String::new();

            let mut ingest_pair = |arr: &[Value]| {
                let ts_opt = parse_prom_timestamp_secs(arr.first());
                if let Some(ts) = ts_opt {
                    ts_str = ts.to_string();
                }
                if let Some((f, s)) = parse_prom_sample_value(arr.get(1)) {
                    nums.push(f);
                    latest_str = s;
                    if let Some(ts) = ts_opt {
                        series_points.push(ObsSeriesPoint { timestamp: ts, value: f });
                    }
                } else if let Some(s) = arr.get(1).and_then(Value::as_str) {
                    latest_str = s.to_string();
                }
            };

            if let Some(vals) = series.get("values").and_then(Value::as_array) {
                for pair in vals {
                    if let Some(arr) = pair.as_array() {
                        ingest_pair(arr);
                    }
                }
            } else if let Some(val) = series.get("value").and_then(Value::as_array) {
                ingest_pair(val);
            }

            ObsQueryItem {
                id: format!("series-{idx}"),
                timestamp: ts_str,
                labels: redact_sensitive(&labels),
                body: latest_str,
                numeric_values: nums,
                series_points,
            }
        })
        .collect();
    Ok(items)
}

/// Execute an exact-window Prometheus `/api/v1/query_range` request via a saved Observability
/// connection (Direct / SSH tunnel / K8s port-forward), preserving every sample's original Unix
/// timestamp in `ObsQueryItem::series_points`.
pub async fn obs_query_prom_range_internal(
    store: &Mutex<Store>,
    connection_id: &str,
    promql: &str,
    start_secs: u64,
    end_secs: u64,
    step_secs: u64,
    limit: Option<usize>,
) -> Result<ObsQueryResult, String> {
    let started = Instant::now();
    let (conn, secret) = load_infra_conn_and_secret_async(store, connection_id).await?;
    let kind = conn.kind.trim().to_ascii_lowercase();
    if !matches!(kind.as_str(), "prometheus" | "prom") {
        return Err(format!(
            "可观测连接「{}」类型为 {}，不是 Prometheus 数据源。",
            conn.name, conn.kind
        ));
    }
    let q = promql.trim();
    if q.is_empty() {
        return Err("PromQL 查询表达式不能为空。".into());
    }
    let cap = limit.unwrap_or(50).clamp(1, 200);
    let step = step_secs.max(1);
    let path = format!(
        "/api/v1/query_range?query={}&start={start_secs}&end={end_secs}&step={step}",
        pct_encode_segment(q)
    );
    let (_, txt) =
        obs_http_request(store, &conn, &secret, reqwest::Method::GET, &path, None).await?;
    let items = parse_prometheus_result_items(&txt, cap)?;
    let total = items.len();
    Ok(ObsQueryResult {
        kind: "prometheus".into(),
        total,
        items,
        raw_summary: format!("{total} series"),
        elapsed_ms: started.elapsed().as_millis() as u64,
    })
}

#[tauri::command]
pub async fn obs_health(
    store: State<'_, Mutex<Store>>,
    connection_id: String,
) -> Result<ObsHealthSummary, String> {
    obs_health_internal(&store, &connection_id).await
}

#[tauri::command]
pub async fn obs_list_indices(
    store: State<'_, Mutex<Store>>,
    connection_id: String,
) -> Result<Vec<ObsIndexInfo>, String> {
    obs_list_indices_internal(&store, &connection_id).await
}

#[tauri::command]
pub async fn obs_list_alerts(
    store: State<'_, Mutex<Store>>,
    connection_id: String,
) -> Result<Vec<ObsAlertItem>, String> {
    obs_list_alerts_internal(&store, &connection_id).await
}

#[tauri::command]
pub async fn obs_query(
    store: State<'_, Mutex<Store>>,
    connection_id: String,
    target: Option<String>,
    query: String,
    range_mins: Option<u64>,
    limit: Option<usize>,
) -> Result<ObsQueryResult, String> {
    obs_query_internal(&store, &connection_id, target.as_deref(), &query, range_mins, limit).await
}
