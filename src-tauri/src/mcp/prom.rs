//! Read-only Prometheus / VictoriaMetrics PromQL MCP tools routed safely over
//! Conch's Kubernetes API Server Service Proxy (`kube-rs` HTTP/2 client pool).
//!
//! Every tool enforces Conch's cluster environment allowlist (both before and after
//! async execution), connection identity pinning, input validation, strict output
//! byte limits, and actionable `truncationHint` metadata when results are trimmed.

use super::{
    tools::{DispatchErr, DispatchOk, MAX_OUTPUT_BYTES},
    McpKubeContext, ServerShared,
};
use crate::kube::{self, history::Source, Scope};
use serde::Deserialize;
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use tauri::Manager;

pub(super) const PROM_QUERY: &str = "conch_prom_query";
pub(super) const PROM_RANGE_QUERY: &str = "conch_prom_range_query";
pub(super) const PROM_ALERTS: &str = "conch_prom_alerts";
pub(super) const PROM_TARGETS: &str = "conch_prom_targets";
pub(super) const PROM_LABEL_VALUES: &str = "conch_prom_label_values";
pub(super) const PROM_METRIC_METADATA: &str = "conch_prom_metric_metadata";
pub(super) const PROM_LIST_METRICS: &str = "conch_prom_list_metrics";

const MAX_QUERY_LEN: usize = 4096;
const DEFAULT_MAX_ITEMS: usize = 200;
const MAX_ALLOWED_ITEMS: usize = 1000;

pub(super) fn is_prom_tool(name: &str) -> bool {
    matches!(
        name,
        PROM_QUERY
            | PROM_RANGE_QUERY
            | PROM_ALERTS
            | PROM_TARGETS
            | PROM_LABEL_VALUES
            | PROM_METRIC_METADATA
            | PROM_LIST_METRICS
    )
}

fn service_schema() -> Value {
    json!({
        "type": "object",
        "description": "可选：显式指定 Prometheus / VictoriaMetrics Service；省略时自动发现集群内最佳指标服务。",
        "properties": {
            "namespace": { "type": "string", "minLength": 1, "maxLength": 63 },
            "name": { "type": "string", "minLength": 1, "maxLength": 253 },
            "port": { "type": "integer", "minimum": 1, "maximum": 65535 }
        },
        "required": ["namespace", "name", "port"],
        "additionalProperties": false
    })
}

pub(super) fn definitions() -> Vec<Value> {
    let readonly = json!({ "readOnlyHint": true, "destructiveHint": false });
    vec![
        json!({
            "name": PROM_QUERY,
            "description": "对授权 Kubernetes 集群内的 Prometheus / VictoriaMetrics 执行即时 PromQL 查询（/api/v1/query），结果超限时附带 truncationHint。",
            "annotations": readonly,
            "inputSchema": {
                "type": "object",
                "properties": {
                    "context": { "type": "string", "minLength": 1, "maxLength": 512, "description": "conch_kube_contexts 返回的集群 context" },
                    "connectionId": { "type": "string", "minLength": 1, "description": "同名集群时必传的 connectionId" },
                    "query": { "type": "string", "minLength": 1, "maxLength": MAX_QUERY_LEN, "description": "PromQL 表达式" },
                    "time": { "type": "string", "description": "可选：评估时间（RFC3339、Unix 时间戳，或相对时间如 -15m / now）" },
                    "service": service_schema(),
                    "tenant": { "type": "string", "description": "可选：VictoriaMetrics 多租户 ID（如 0 或 1:2）" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": MAX_ALLOWED_ITEMS, "description": "可选：最多返回的序列数量（默认 200）" }
                },
                "required": ["context", "query"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": PROM_RANGE_QUERY,
            "description": "对授权 Kubernetes 集群内的 Prometheus / VictoriaMetrics 执行区间 PromQL 查询（/api/v1/query_range），结果超限时附带 truncationHint。",
            "annotations": readonly,
            "inputSchema": {
                "type": "object",
                "properties": {
                    "context": { "type": "string", "minLength": 1, "maxLength": 512 },
                    "connectionId": { "type": "string", "minLength": 1 },
                    "query": { "type": "string", "minLength": 1, "maxLength": MAX_QUERY_LEN },
                    "start": { "type": "string", "description": "可选：起始时间（默认 -1h；支持 RFC3339、Unix 秒或 -15m/-1h/-6h/-24h）" },
                    "end": { "type": "string", "description": "可选：结束时间（默认 now）" },
                    "step": { "type": "string", "description": "可选：步长（默认 60s，支持 15s/1m/5m 或秒数）" },
                    "service": service_schema(),
                    "tenant": { "type": "string" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": MAX_ALLOWED_ITEMS }
                },
                "required": ["context", "query"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": PROM_ALERTS,
            "description": "查询授权 Kubernetes 集群内 Prometheus 当前活跃告警（/api/v1/alerts），支持按 state（firing/pending）与 severity 过滤。",
            "annotations": readonly,
            "inputSchema": {
                "type": "object",
                "properties": {
                    "context": { "type": "string", "minLength": 1, "maxLength": 512 },
                    "connectionId": { "type": "string", "minLength": 1 },
                    "state": { "type": "string", "enum": ["firing", "pending", "inactive"] },
                    "severity": { "type": "string", "minLength": 1, "maxLength": 64 },
                    "service": service_schema(),
                    "tenant": { "type": "string" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": MAX_ALLOWED_ITEMS }
                },
                "required": ["context"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": PROM_TARGETS,
            "description": "查询 Prometheus 抓取目标健康状态（/api/v1/targets），支持按 state（active/dropped/any）与 health（up/down/unknown）过滤。",
            "annotations": readonly,
            "inputSchema": {
                "type": "object",
                "properties": {
                    "context": { "type": "string", "minLength": 1, "maxLength": 512 },
                    "connectionId": { "type": "string", "minLength": 1 },
                    "state": { "type": "string", "enum": ["active", "dropped", "any"] },
                    "health": { "type": "string", "enum": ["up", "down", "unknown"] },
                    "service": service_schema(),
                    "tenant": { "type": "string" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": MAX_ALLOWED_ITEMS }
                },
                "required": ["context"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": PROM_LABEL_VALUES,
            "description": "查询 Prometheus 指定标签的所有取值（/api/v1/label/{label}/values），用于发现 namespace、pod、job、instance 等维度。",
            "annotations": readonly,
            "inputSchema": {
                "type": "object",
                "properties": {
                    "context": { "type": "string", "minLength": 1, "maxLength": 512 },
                    "connectionId": { "type": "string", "minLength": 1 },
                    "label": { "type": "string", "minLength": 1, "maxLength": 128, "description": "标签名（如 namespace、job、pod、node）" },
                    "match": { "type": "string", "maxLength": 1024, "description": "可选：series matcher（如 kube_pod_info）" },
                    "service": service_schema(),
                    "tenant": { "type": "string" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": MAX_ALLOWED_ITEMS }
                },
                "required": ["context", "label"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": PROM_METRIC_METADATA,
            "description": "查询 Prometheus 指标元信息（type/help/unit，/api/v1/metadata）。",
            "annotations": readonly,
            "inputSchema": {
                "type": "object",
                "properties": {
                    "context": { "type": "string", "minLength": 1, "maxLength": 512 },
                    "connectionId": { "type": "string", "minLength": 1 },
                    "metric": { "type": "string", "minLength": 1, "maxLength": 256, "description": "可选：精确指标名" },
                    "service": service_schema(),
                    "tenant": { "type": "string" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": MAX_ALLOWED_ITEMS }
                },
                "required": ["context"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": PROM_LIST_METRICS,
            "description": "列出 Prometheus 可用指标名称（/api/v1/label/__name__/values），支持按关键字 pattern 过滤并附带 truncationHint。",
            "annotations": readonly,
            "inputSchema": {
                "type": "object",
                "properties": {
                    "context": { "type": "string", "minLength": 1, "maxLength": 512 },
                    "connectionId": { "type": "string", "minLength": 1 },
                    "pattern": { "type": "string", "maxLength": 256, "description": "可选：不区分大小写的指标名子串过滤（如 kube_pod_ 或 container_cpu）" },
                    "service": service_schema(),
                    "tenant": { "type": "string" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": MAX_ALLOWED_ITEMS }
                },
                "required": ["context"],
                "additionalProperties": false
            }
        }),
    ]
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CommonArgs {
    context: String,
    connection_id: Option<String>,
    service: Option<Source>,
    tenant: Option<String>,
    limit: Option<usize>,
}

pub(super) fn resolve_kube_target<'a>(
    contexts: &'a [McpKubeContext],
    context: &str,
    connection_id: Option<&str>,
) -> Result<&'a McpKubeContext, String> {
    let mut matches = contexts.iter().filter(|ctx| {
        ctx.name == context
            && connection_id.is_none_or(|id| ctx.connection_id.as_deref() == Some(id))
    });
    let target = matches
        .next()
        .ok_or("未找到指定集群连接，请刷新 conch_kube_contexts。")?;
    if matches.next().is_some() {
        return Err("存在同名集群，请指定 conch_kube_contexts 返回的 connectionId。".into());
    }
    Ok(target)
}

fn validate_prom_query(expr: &str) -> Result<String, String> {
    let trimmed = expr.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_QUERY_LEN {
        return Err(format!("PromQL 表达式不能为空且长度不能超过 {MAX_QUERY_LEN} 字节。"));
    }
    if trimmed
        .chars()
        .any(|c| c.is_control() && !matches!(c, '\n' | '\t' | ' '))
    {
        return Err("PromQL 表达式包含非法控制字符。".into());
    }
    Ok(trimmed.to_string())
}

fn validate_label_name(label: &str) -> Result<String, String> {
    let trimmed = label.trim();
    let mut chars = trimmed.chars();
    let valid = !trimmed.is_empty()
        && trimmed.len() <= 128
        && chars
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_');
    if !valid {
        return Err("Prometheus 标签名无效（仅支持字母、数字与下划线，且不能以数字开头）。".into());
    }
    Ok(trimmed.to_string())
}

fn validate_metric_name(metric: &str) -> Result<String, String> {
    let trimmed = metric.trim();
    let mut chars = trimmed.chars();
    let valid = !trimmed.is_empty()
        && trimmed.len() <= 256
        && chars
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_' || c == ':')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == ':');
    if !valid {
        return Err("Prometheus 指标名无效。".into());
    }
    Ok(trimmed.to_string())
}

pub(crate) fn parse_prom_time(raw: &str, now_secs: i64) -> Result<String, String> {
    let s = raw.trim();
    if s.is_empty() || s.eq_ignore_ascii_case("now") {
        return Ok(now_secs.to_string());
    }
    if let Some(rest) = s.strip_prefix('-') {
        let secs = parse_duration_secs(rest)?;
        return Ok((now_secs - secs).to_string());
    }
    if let Ok(ts) = s.parse::<f64>() {
        if ts.is_finite() && ts >= 0.0 {
            return Ok(s.to_string());
        }
    }
    if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(s) {
        return Ok(dt.timestamp().to_string());
    }
    Err(format!(
        "无效的时间参数「{s}」，支持 RFC3339、Unix 秒或相对偏移（如 -15m、-1h、now）。"
    ))
}

pub(crate) fn parse_duration_secs(raw: &str) -> Result<i64, String> {
    let s = raw.trim();
    if s.is_empty() {
        return Err("时间间隔不能为空。".into());
    }
    if let Ok(n) = s.parse::<i64>() {
        if (1..=86400 * 30).contains(&n) {
            return Ok(n);
        }
        return Err("步长或时间偏移超出合理范围（1s ~ 30d）。".into());
    }
    let (num_str, mult) = if let Some(n) = s.strip_suffix('s') {
        (n, 1_i64)
    } else if let Some(n) = s.strip_suffix('m') {
        (n, 60_i64)
    } else if let Some(n) = s.strip_suffix('h') {
        (n, 3600_i64)
    } else if let Some(n) = s.strip_suffix('d') {
        (n, 86400_i64)
    } else {
        return Err(format!("无效的时间间隔「{s}」，支持 s/m/h/d 单位或整数秒。"));
    };
    let n = num_str
        .parse::<i64>()
        .map_err(|_| format!("无效的时间间隔「{s}」。"))?;
    let total = n
        .checked_mul(mult)
        .ok_or_else(|| "时间间隔溢出。".to_string())?;
    if !(1..=86400 * 30).contains(&total) {
        return Err("时间间隔超出允许范围（1s ~ 30d）。".into());
    }
    Ok(total)
}

fn cap_array_payload(
    items: Vec<Value>,
    limit: usize,
    base_overhead: usize,
) -> (Vec<Value>, usize, bool) {
    let total = items.len();
    let max_items = limit.clamp(1, MAX_ALLOWED_ITEMS);
    let mut kept = Vec::new();
    let mut size = base_overhead;
    let mut truncated = false;
    for item in items {
        if kept.len() >= max_items {
            truncated = true;
            break;
        }
        let item_len = item.to_string().len() + 2;
        if !kept.is_empty() && size + item_len > MAX_OUTPUT_BYTES {
            truncated = true;
            break;
        }
        size += item_len;
        kept.push(item);
    }
    (kept, total, truncated)
}

fn cap_object_payload(
    entries: Map<String, Value>,
    limit: usize,
    base_overhead: usize,
) -> (Map<String, Value>, usize, bool) {
    let total = entries.len();
    let max_items = limit.clamp(1, MAX_ALLOWED_ITEMS);
    let mut kept = Map::new();
    let mut size = base_overhead;
    let mut truncated = false;
    for (k, v) in entries {
        if kept.len() >= max_items {
            truncated = true;
            break;
        }
        let entry_len = k.len() + v.to_string().len() + 6;
        if !kept.is_empty() && size + entry_len > MAX_OUTPUT_BYTES {
            truncated = true;
            break;
        }
        size += entry_len;
        kept.insert(k, v);
    }
    (kept, total, truncated)
}

fn check_prom_status(payload: &Value) -> Result<(), String> {
    if payload["status"].as_str() == Some("error") {
        let err_type = payload["errorType"].as_str().unwrap_or("error");
        let err_msg = payload["error"].as_str().unwrap_or("Prometheus 查询失败");
        return Err(format!("Prometheus 返回错误（{err_type}）：{err_msg}"));
    }
    Ok(())
}

type PromApiRequest = (String, Vec<(String, String)>, String);

fn build_prom_api_request(
    name: &str,
    args: &Value,
    target_name: &str,
    now_secs: i64,
) -> Result<PromApiRequest, String> {
    match name {
        PROM_QUERY => {
            let query = validate_prom_query(
                args.get("query").and_then(Value::as_str).unwrap_or(""),
            )?;
            let mut p = vec![("query".into(), query.clone())];
            if let Some(time_raw) = args.get("time").and_then(Value::as_str) {
                let ts = parse_prom_time(time_raw, now_secs)?;
                p.push(("time".into(), ts));
            }
            Ok(("query".into(), p, format!("prom query · {target_name} · {query}")))
        }
        PROM_RANGE_QUERY => {
            let query = validate_prom_query(
                args.get("query").and_then(Value::as_str).unwrap_or(""),
            )?;
            let start_raw = args.get("start").and_then(Value::as_str).unwrap_or("-1h");
            let end_raw = args.get("end").and_then(Value::as_str).unwrap_or("now");
            let step_raw = args.get("step").and_then(Value::as_str).unwrap_or("60s");
            let start = parse_prom_time(start_raw, now_secs)?;
            let end = parse_prom_time(end_raw, now_secs)?;
            let step_secs = parse_duration_secs(step_raw)?;
            let p = vec![
                ("query".into(), query.clone()),
                ("start".into(), start),
                ("end".into(), end),
                ("step".into(), format!("{step_secs}s")),
            ];
            Ok((
                "query_range".into(),
                p,
                format!("prom range · {target_name} · {query}"),
            ))
        }
        PROM_ALERTS => Ok((
            "alerts".into(),
            Vec::new(),
            format!("prom alerts · {target_name}"),
        )),
        PROM_TARGETS => {
            let mut p = Vec::new();
            if let Some(state) = args.get("state").and_then(Value::as_str) {
                if !matches!(state, "active" | "dropped" | "any") {
                    return Err("state 仅支持 active / dropped / any。".into());
                }
                p.push(("state".into(), state.into()));
            }
            Ok((
                "targets".into(),
                p,
                format!("prom targets · {target_name}"),
            ))
        }
        PROM_LABEL_VALUES => {
            let label = validate_label_name(
                args.get("label").and_then(Value::as_str).unwrap_or(""),
            )?;
            let mut p = Vec::new();
            if let Some(matcher) = args.get("match").and_then(Value::as_str) {
                let clean = validate_prom_query(matcher)?;
                p.push(("match[]".into(), clean));
            }
            Ok((
                format!("label/{label}/values"),
                p,
                format!("prom label_values · {target_name} · {label}"),
            ))
        }
        PROM_METRIC_METADATA => {
            let mut p = Vec::new();
            if let Some(metric) = args.get("metric").and_then(Value::as_str) {
                let clean = validate_metric_name(metric)?;
                p.push(("metric".into(), clean));
            }
            Ok((
                "metadata".into(),
                p,
                format!("prom metadata · {target_name}"),
            ))
        }
        PROM_LIST_METRICS => Ok((
            "label/__name__/values".into(),
            Vec::new(),
            format!("prom list_metrics · {target_name}"),
        )),
        _ => Err(format!("未知 Prometheus 工具：{name}")),
    }
}

fn format_prom_response(
    name: &str,
    args: &Value,
    limit: usize,
    target_name: &str,
    connection_id: Option<&str>,
    resolved_service: &Source,
    raw_payload: &Value,
) -> Result<String, String> {
    check_prom_status(raw_payload)?;
    let mut out = json!({
        "context": target_name,
        "connectionId": connection_id,
        "service": resolved_service,
    });
    let overhead = out.to_string().len() + 512;

    match name {
        PROM_QUERY | PROM_RANGE_QUERY => {
            let result_type = raw_payload["data"]["resultType"]
                .as_str()
                .unwrap_or("unknown");
            let series = raw_payload["data"]["result"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            let (kept, total, truncated) = cap_array_payload(series, limit, overhead);
            out["resultType"] = json!(result_type);
            out["result"] = Value::Array(kept);
            out["totalSeries"] = json!(total);
            out["truncated"] = json!(truncated);
            if truncated {
                out["truncationHint"] = json!(if name == PROM_RANGE_QUERY {
                    format!(
                        "返回序列已从 {total} 条截断至 {} 条以控制在 32 KiB 预算内。建议在 PromQL 中增加标签过滤（如 namespace/pod/job）、使用 sum/topk 聚合，或增大 step / 缩短 start..end 时间窗口。",
                        out["result"].as_array().map_or(0, Vec::len)
                    )
                } else {
                    format!(
                        "返回序列已从 {total} 条截断至 {} 条以控制在 32 KiB 预算内。建议在 PromQL 中增加标签过滤或使用 topk(20, ...) / sum by (...) 聚合。",
                        out["result"].as_array().map_or(0, Vec::len)
                    )
                });
            }
        }
        PROM_ALERTS => {
            let state_filter = args.get("state").and_then(Value::as_str);
            let severity_filter = args
                .get("severity")
                .and_then(Value::as_str)
                .map(|s| s.to_ascii_lowercase());
            let alerts: Vec<Value> = raw_payload["data"]["alerts"]
                .as_array()
                .cloned()
                .unwrap_or_default()
                .into_iter()
                .filter(|a| {
                    state_filter.is_none_or(|st| {
                        a["state"]
                            .as_str()
                            .is_some_and(|v| v.eq_ignore_ascii_case(st))
                    }) && severity_filter.as_ref().is_none_or(|sev| {
                        a["labels"]["severity"]
                            .as_str()
                            .is_some_and(|v| v.eq_ignore_ascii_case(sev))
                    })
                })
                .collect();
            let (kept, total, truncated) = cap_array_payload(alerts, limit, overhead);
            out["alerts"] = Value::Array(kept);
            out["totalAlerts"] = json!(total);
            out["truncated"] = json!(truncated);
            if truncated {
                out["truncationHint"] = json!(format!(
                    "告警列表已从 {total} 条截断。请传入 state=\"firing\" 或 severity=\"critical\" 缩小范围。"
                ));
            }
        }
        PROM_TARGETS => {
            let health_filter = args.get("health").and_then(Value::as_str);
            let mut active: Vec<Value> = raw_payload["data"]["activeTargets"]
                .as_array()
                .cloned()
                .unwrap_or_default()
                .into_iter()
                .filter(|t| {
                    health_filter.is_none_or(|h| {
                        t["health"]
                            .as_str()
                            .is_some_and(|v| v.eq_ignore_ascii_case(h))
                    })
                })
                .collect();
            let dropped_count = raw_payload["data"]["droppedTargets"]
                .as_array()
                .map_or(0, Vec::len);
            active.sort_by_key(|t| match t["health"].as_str() {
                Some("down") => 0,
                Some("unknown") => 1,
                _ => 2,
            });
            let (kept, total, truncated) = cap_array_payload(active, limit, overhead);
            out["activeTargets"] = Value::Array(kept);
            out["totalActiveTargets"] = json!(total);
            out["droppedTargetsCount"] = json!(dropped_count);
            out["truncated"] = json!(truncated);
            if truncated {
                out["truncationHint"] = json!(format!(
                    "抓取目标已从 {total} 条截断（异常目标已优先置顶）。请传入 health=\"down\" 或 state=\"active\" 缩小范围。"
                ));
            }
        }
        PROM_LABEL_VALUES | PROM_LIST_METRICS => {
            let pattern = args
                .get("pattern")
                .and_then(Value::as_str)
                .map(|p| p.trim().to_ascii_lowercase())
                .filter(|p| !p.is_empty());
            let values: Vec<Value> = raw_payload["data"]
                .as_array()
                .cloned()
                .unwrap_or_default()
                .into_iter()
                .filter(|v| {
                    pattern.as_ref().is_none_or(|pat| {
                        v.as_str()
                            .is_some_and(|s| s.to_ascii_lowercase().contains(pat))
                    })
                })
                .collect();
            let (kept, total, truncated) = cap_array_payload(values, limit, overhead);
            let field = if name == PROM_LIST_METRICS {
                "metrics"
            } else {
                "values"
            };
            out[field] = Value::Array(kept);
            out["totalCount"] = json!(total);
            out["truncated"] = json!(truncated);
            if truncated {
                out["truncationHint"] = json!(if name == PROM_LIST_METRICS {
                    format!("指标列表共 {total} 项，已截断。请传入 pattern（如 \"kube_pod_\" 或 \"container_cpu\"）精确过滤。")
                } else {
                    format!("标签取值共 {total} 项，已截断。请传入 match 指标选择器或增大/缩小过滤范围。")
                });
            }
        }
        PROM_METRIC_METADATA => {
            let entries = raw_payload["data"]
                .as_object()
                .cloned()
                .unwrap_or_default();
            let (kept, total, truncated) = cap_object_payload(entries, limit, overhead);
            out["metadata"] = Value::Object(kept);
            out["totalMetrics"] = json!(total);
            out["truncated"] = json!(truncated);
            if truncated {
                out["truncationHint"] = json!(format!(
                    "指标元数据共 {total} 项，已截断。请传入精确 metric 参数查询单个指标元信息。"
                ));
            }
        }
        _ => {}
    }

    Ok(out.to_string())
}

pub(super) async fn dispatch(
    shared: &ServerShared,
    name: &str,
    args: &Value,
) -> Result<DispatchOk, DispatchErr> {
    let blocked = |reason: String| ("prometheus".into(), name.into(), true, reason);
    let common: CommonArgs = serde_json::from_value(args.clone())
        .map_err(|e| blocked(format!("Prometheus 查询参数无效：{e}")))?;
    if common.context.trim().is_empty() {
        return Err(blocked("必须指定集群 context。".into()));
    }
    if let Some(ref svc) = common.service {
        if !svc.valid() {
            return Err(blocked("指定的 Prometheus Service 参数无效。".into()));
        }
    }
    if let Some(ref tenant) = common.tenant {
        kube::history::prom_api_endpoint("query", Some(tenant)).map_err(blocked)?;
    }

    let contexts = shared.backend.kube_contexts().await;
    let target = resolve_kube_target(
        &contexts,
        &common.context,
        common.connection_id.as_deref(),
    )
    .map_err(blocked)?;
    if !shared.config_snapshot().is_env_allowed(&target.env) {
        return Err(blocked(format!(
            "目标集群「{}」所属环境不在 MCP 允许白名单内，已拒绝 Prometheus 查询。",
            target.name
        )));
    }

    let now_secs = chrono::Utc::now().timestamp();
    let limit = common.limit.unwrap_or(DEFAULT_MAX_ITEMS).clamp(1, MAX_ALLOWED_ITEMS);
    let (api_path, params, audit_detail) =
        build_prom_api_request(name, args, &target.name, now_secs).map_err(blocked)?;

    let scope = Scope::from_context(
        target.name.clone(),
        target.namespace.clone(),
        target.profile.clone(),
        target.connection_id.clone(),
    );

    let (resolved_service, raw_payload) = shared
        .backend
        .prom_proxy_get(
            scope,
            common.service.clone(),
            common.tenant.clone(),
            api_path,
            params,
        )
        .await
        .map_err(|reason| (target.name.clone(), audit_detail.clone(), false, reason))?;

    // Re-verify cluster identity and env scope after async call to eliminate TOCTOU.
    let current_contexts = shared.backend.kube_contexts().await;
    let current = resolve_kube_target(
        &current_contexts,
        &common.context,
        common.connection_id.as_deref(),
    )
    .map_err(blocked)?;
    if current.connection_id != target.connection_id || current.profile != target.profile {
        return Err(blocked("Prometheus 查询期间集群连接已变更，请刷新集群来源。".into()));
    }
    if !shared.config_snapshot().is_env_allowed(&current.env) {
        return Err(blocked("Prometheus 查询期间环境授权已变更。".into()));
    }

    let formatted = format_prom_response(
        name,
        args,
        limit,
        &target.name,
        target.connection_id.as_deref(),
        &resolved_service,
        &raw_payload,
    )
    .map_err(|reason| (target.name.clone(), audit_detail.clone(), false, reason))?;

    Ok((target.name.clone(), audit_detail, formatted))
}

/// Built-in AI Agent read-only Prometheus / VictoriaMetrics PromQL tool entrypoint.
/// Reuses Conch's exact MCP PromQL validation, kube-rs Service Proxy discovery,
/// 32 KiB payload caps, and actionable `truncationHint` metadata.
#[tauri::command]
pub async fn agent_prom_tool_call(
    app: tauri::AppHandle,
    tool_name: String,
    args_json: String,
) -> Result<String, String> {
    let canonical = match tool_name.trim() {
        "query" | PROM_QUERY => PROM_QUERY,
        "range_query" | PROM_RANGE_QUERY => PROM_RANGE_QUERY,
        "alerts" | PROM_ALERTS => PROM_ALERTS,
        "targets" | PROM_TARGETS => PROM_TARGETS,
        "label_values" | PROM_LABEL_VALUES => PROM_LABEL_VALUES,
        "metric_metadata" | PROM_METRIC_METADATA => PROM_METRIC_METADATA,
        "list_metrics" | PROM_LIST_METRICS => PROM_LIST_METRICS,
        other => return Err(format!("未知的 Prometheus Agent 工具：{other}")),
    };
    let args: Value = serde_json::from_str(&args_json)
        .map_err(|e| format!("Prometheus 参数 JSON 解析失败：{e}"))?;
    let common: CommonArgs = serde_json::from_value(args.clone())
        .map_err(|e| format!("Prometheus 查询参数无效：{e}"))?;
    if common.context.trim().is_empty() {
        return Err("必须指定集群 context（可通过 kubernetes_query 查看可用集群）。".into());
    }
    if let Some(ref svc) = common.service {
        if !svc.valid() {
            return Err("指定的 Prometheus Service 参数无效。".into());
        }
    }
    if let Some(ref tenant) = common.tenant {
        kube::history::prom_api_endpoint("query", Some(tenant))?;
    }

    let profiles = app.state::<kube::aks::Profiles>();
    let contexts = super::backend::collect_kube_contexts(&profiles, &BTreeMap::new()).await;
    let target = resolve_kube_target(
        &contexts,
        &common.context,
        common.connection_id.as_deref(),
    )?;

    let now_secs = chrono::Utc::now().timestamp();
    let limit = common
        .limit
        .unwrap_or(DEFAULT_MAX_ITEMS)
        .clamp(1, MAX_ALLOWED_ITEMS);
    let (api_path, params, _) = build_prom_api_request(canonical, &args, &target.name, now_secs)?;

    let scope = Scope::from_context(
        target.name.clone(),
        target.namespace.clone(),
        target.profile.clone(),
        target.connection_id.clone(),
    );

    let (resolved_service, raw_payload) = kube::history::prom_proxy_get(
        &profiles,
        scope,
        common.service.clone(),
        common.tenant.as_deref(),
        &api_path,
        &params,
    )
    .await?;

    let formatted = format_prom_response(
        canonical,
        &args,
        limit,
        &target.name,
        target.connection_id.as_deref(),
        &resolved_service,
        &raw_payload,
    )?;
    Ok(super::tools::redact_and_cap(&formatted, MAX_OUTPUT_BYTES))
}
