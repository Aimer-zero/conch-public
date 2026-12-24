//! Prometheus canary-vs-baseline metric fetching, multi-series aggregation, and guarded evaluation.
//!
//! Both saved Observability connections (`obs_connection_id`) and direct `prom_url` endpoints
//! share the exact same canonical Prometheus JSON parser (`observability_client::parse_prometheus_result_items`)
//! and strict post-release original timestamp preservation.

use super::{MetricCompareOutcome, MetricSeriesPoint};
use crate::store::Store;
use std::{
    collections::BTreeMap,
    sync::Mutex,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

pub(crate) struct FetchedPromSeries {
    pub points: Vec<MetricSeriesPoint>,
    pub series_count: usize,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct MetricGuardOpts {
    pub observed_secs: Option<u64>,
    pub min_observation_secs: Option<u64>,
    pub min_samples: usize,
    pub traffic_value: Option<f64>,
    pub min_traffic: Option<f64>,
}

/// Resolve the effective multi-series aggregation rule.
/// Conservative default (`"auto"`): `"max"` for lower-is-better metrics (error rate, P95 latency)
/// so a single unhealthy pod/instance is NEVER masked; `"min"` for higher-is-better metrics (success rate).
pub(crate) fn resolve_series_aggregation(requested: Option<&str>, direction: &str) -> &'static str {
    match requested.map(str::trim).unwrap_or("auto") {
        "max" => "max",
        "min" => "min",
        "avg" => "avg",
        "sum" => "sum",
        "p95" => "p95",
        _ => {
            if direction == "higher_is_better" {
                "min"
            } else {
                "max"
            }
        }
    }
}

/// Aggregate multiple Prometheus time series aligned by timestamp bucket using the specified
/// aggregation rule (`"max" | "min" | "avg" | "sum" | "p95"`), optionally filtering strictly
/// to points collected at or after `post_release_since_secs`.
pub(crate) fn aggregate_prom_series(
    raw_series: &[Vec<MetricSeriesPoint>],
    aggregation: &str,
    post_release_since_secs: Option<i64>,
) -> FetchedPromSeries {
    let mut by_ts: BTreeMap<i64, Vec<f64>> = BTreeMap::new();
    let mut active_series = 0usize;
    for series in raw_series {
        let mut had_pt = false;
        for pt in series {
            if !pt.value.is_finite() {
                continue;
            }
            if let Some(since_s) = post_release_since_secs {
                if pt.timestamp < since_s {
                    continue;
                }
            }
            by_ts.entry(pt.timestamp).or_default().push(pt.value);
            had_pt = true;
        }
        if had_pt {
            active_series += 1;
        }
    }
    let points = by_ts
        .into_iter()
        .filter_map(|(ts, mut vals)| {
            if vals.is_empty() {
                return None;
            }
            let agg_val = match aggregation {
                "min" => vals.iter().copied().fold(f64::INFINITY, f64::min),
                "avg" => vals.iter().sum::<f64>() / vals.len() as f64,
                "sum" => vals.iter().sum::<f64>(),
                "p95" => {
                    vals.sort_by(|a, b| a.total_cmp(b));
                    let idx = ((vals.len() as f64 * 0.95).ceil() as usize)
                        .saturating_sub(1)
                        .min(vals.len() - 1);
                    vals[idx]
                }
                _ => vals.iter().copied().fold(f64::NEG_INFINITY, f64::max),
            };
            Some(MetricSeriesPoint {
                timestamp: ts,
                value: agg_val,
            })
        })
        .collect();
    FetchedPromSeries {
        points,
        series_count: active_series,
    }
}

fn items_to_raw_series(items: &[crate::observability_client::ObsQueryItem]) -> Vec<Vec<MetricSeriesPoint>> {
    items
        .iter()
        .filter(|item| !item.series_points.is_empty())
        .map(|item| {
            item.series_points
                .iter()
                .map(|pt| MetricSeriesPoint {
                    timestamp: pt.timestamp,
                    value: pt.value,
                })
                .collect()
        })
        .collect()
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn fetch_prom_range_points(
    store: &Mutex<Store>,
    obs_connection_id: Option<&str>,
    prom_url: Option<&str>,
    promql: &str,
    window_mins: u64,
    timeout_secs: u64,
    aggregation: &str,
    post_release_since_secs: Option<i64>,
) -> Result<FetchedPromSeries, String> {
    let now_s = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let default_start_s = now_s.saturating_sub(window_mins * 60);
    // Never dilute canary verification with pre-release metrics before `post_release_since_secs`!
    let start_s = match post_release_since_secs {
        Some(since_s) if since_s > 0 => default_start_s.max(since_s as u64).min(now_s),
        _ => default_start_s,
    };
    let span_s = now_s.saturating_sub(start_s).max(15);
    let step_s = (span_s / 20).clamp(5, 60);

    if let Some(oid) = obs_connection_id.map(str::trim).filter(|s| !s.is_empty()) {
        let res = tokio::time::timeout(
            Duration::from_secs(timeout_secs.clamp(5, 30)),
            crate::observability_client::obs_query_prom_range_internal(
                store,
                oid,
                promql,
                start_s,
                now_s,
                step_s,
                Some(50),
            ),
        )
        .await
        .map_err(|_| {
            format!(
                "Prometheus 连接「{oid}」查询超时（{}s）",
                timeout_secs.clamp(5, 30)
            )
        })??;

        let raw_series = items_to_raw_series(&res.items);
        let fetched = aggregate_prom_series(&raw_series, aggregation, post_release_since_secs);
        if fetched.points.is_empty() {
            return Err(format!(
                "Prometheus 连接「{oid}」未返回有效样本点（PromQL={promql}）"
            ));
        }
        return Ok(fetched);
    }

    let base = prom_url
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "未提供 Prometheus 连接或 URL".to_string())?;
    if !(base.starts_with("http://") || base.starts_with("https://")) {
        return Err(format!("Prometheus URL 无效：{base}"));
    }
    if base.contains("169.254.169.254") || base.contains("metadata.google.internal") {
        return Err("已拦截云元数据地址访问".into());
    }
    let url = format!("{}/api/v1/query_range", base.trim_end_matches('/'));
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(timeout_secs.clamp(5, 30)))
        .build()
        .map_err(|e| e.to_string())?;
    let resp = client
        .get(&url)
        .query(&[
            ("query", promql),
            ("start", &start_s.to_string()),
            ("end", &now_s.to_string()),
            ("step", &step_s.to_string()),
        ])
        .send()
        .await
        .map_err(|e| format!("请求 Prometheus 失败：{e}"))?;
    if !resp.status().is_success() {
        return Err(format!("Prometheus 返回 HTTP {}", resp.status().as_u16()));
    }
    let txt = resp
        .text()
        .await
        .map_err(|e| format!("读取 Prometheus 响应失败：{e}"))?;
    let items = crate::observability_client::parse_prometheus_result_items(&txt, 50)?;
    let raw_series = items_to_raw_series(&items);
    let fetched = aggregate_prom_series(&raw_series, aggregation, post_release_since_secs);
    if fetched.points.is_empty() {
        return Err(format!("Prometheus 未返回有效样本点（PromQL={promql}）"));
    }
    Ok(fetched)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn evaluate_metric_compare_guarded(
    metric_name: &str,
    direction: &str,
    window_mins: u64,
    canary_query: &str,
    baseline_query: &str,
    canary_fetched: FetchedPromSeries,
    baseline_fetched: FetchedPromSeries,
    max_relative_degradation_pct: Option<f64>,
    max_abs_delta: Option<f64>,
    series_aggregation: &str,
    guards: MetricGuardOpts,
) -> (&'static str, String, MetricCompareOutcome) {
    let canary_series = canary_fetched.points;
    let baseline_series = baseline_fetched.points;
    let avg = |pts: &[MetricSeriesPoint]| -> f64 {
        if pts.is_empty() {
            0.0
        } else {
            pts.iter().map(|p| p.value).sum::<f64>() / pts.len() as f64
        }
    };
    let canary_avg = avg(&canary_series);
    let baseline_avg = avg(&baseline_series);
    let canary_latest = canary_series.last().map(|p| p.value).unwrap_or(canary_avg);
    let baseline_latest = baseline_series.last().map(|p| p.value).unwrap_or(baseline_avg);
    let abs_delta = canary_avg - baseline_avg;
    let relative_delta_pct = if baseline_avg.abs() > 1e-9 {
        Some(((canary_avg - baseline_avg) / baseline_avg.abs()) * 100.0)
    } else {
        None
    };

    let higher_is_better = direction == "higher_is_better";
    let degradation_abs = if higher_is_better {
        baseline_avg - canary_avg
    } else {
        canary_avg - baseline_avg
    };
    let degradation_pct = if baseline_avg.abs() > 1e-9 {
        Some((degradation_abs / baseline_avg.abs()) * 100.0)
    } else if degradation_abs > 1e-9 {
        Some(100.0)
    } else {
        Some(0.0)
    };

    let pct_limit = max_relative_degradation_pct.unwrap_or(20.0).max(0.0);
    let mut violations = Vec::new();
    if let Some(dp) = degradation_pct {
        if dp > pct_limit && degradation_abs > 1e-9 {
            violations.push(format!("劣化 {dp:.1}% 超出上限 {pct_limit:.1}%"));
        }
    }
    if let Some(abs_lim) = max_abs_delta.filter(|v| *v >= 0.0) {
        if degradation_abs > abs_lim {
            violations.push(format!("绝对劣化 {degradation_abs:.4} 超出上限 {abs_lim:.4}"));
        }
    }

    let sample_count = canary_series.len().min(baseline_series.len());
    let mut inconclusive_reasons = Vec::new();
    if let (Some(obs), Some(min_o)) = (guards.observed_secs, guards.min_observation_secs) {
        if min_o > 0 && obs < min_o {
            inconclusive_reasons.push(format!(
                "发布后观察时长不足（已观察 {obs}s / 需满 {min_o}s）"
            ));
        }
    }
    if guards.min_samples > 0 && sample_count < guards.min_samples {
        inconclusive_reasons.push(format!(
            "发布后有效样本点不足（当前 {sample_count} 个 / 至少需要 {} 个）",
            guards.min_samples
        ));
    }
    if let Some(min_tr) = guards.min_traffic.filter(|v| *v > 0.0) {
        match guards.traffic_value {
            Some(tv) if tv < min_tr => inconclusive_reasons.push(format!(
                "灰度流量低于门槛（当前 {tv:.2} / 需 ≥ {min_tr:.2}）"
            )),
            None => inconclusive_reasons.push(format!(
                "未采集到灰度流量样本（要求 ≥ {min_tr:.2}）"
            )),
            _ => {}
        }
    }

    let status = if canary_series.is_empty() || baseline_series.is_empty() || !violations.is_empty() {
        "failed"
    } else if !inconclusive_reasons.is_empty() {
        "inconclusive"
    } else {
        "passed"
    };

    let mut thresh_parts = vec![
        format!("聚合 {series_aggregation}"),
        format!("相对劣化上限 {pct_limit:.1}%"),
    ];
    if let Some(abs_lim) = max_abs_delta {
        thresh_parts.push(format!("绝对偏差上限 {abs_lim:.4}"));
    }
    if let Some(min_o) = guards.min_observation_secs.filter(|&v| v > 0) {
        thresh_parts.push(format!("最短观察 {min_o}s"));
    }
    if guards.min_samples > 1 {
        thresh_parts.push(format!("样本 ≥ {}", guards.min_samples));
    }
    if let Some(min_tr) = guards.min_traffic.filter(|&v| v > 0.0) {
        thresh_parts.push(format!("流量 ≥ {min_tr:.1}"));
    }
    let threshold_summary = thresh_parts.join(" · ");

    let detail = match status {
        "passed" => format!(
            "{metric_name}（近 {window_mins}m · 聚合 {series_aggregation} · {} 序列 / {} 样本）通过：灰度均值 {canary_avg:.4} vs 稳定组 {baseline_avg:.4}（差值 {:+.4}）",
            canary_fetched.series_count.max(1),
            sample_count,
            abs_delta
        ),
        "inconclusive" => format!(
            "{metric_name} 暂不判定通过（等待继续观察）：灰度均值 {canary_avg:.4} vs 稳定组 {baseline_avg:.4}；原因：{}",
            inconclusive_reasons.join("；")
        ),
        _ => format!(
            "{metric_name}（近 {window_mins}m · 聚合 {series_aggregation}）触发熔断暂停：灰度均值 {canary_avg:.4} vs 稳定组 {baseline_avg:.4}（{}）",
            violations.join("；")
        ),
    };

    let outcome = MetricCompareOutcome {
        metric_name: metric_name.to_string(),
        direction: direction.to_string(),
        window_mins,
        canary_query: canary_query.to_string(),
        baseline_query: baseline_query.to_string(),
        canary_avg: (canary_avg * 10000.0).round() / 10000.0,
        baseline_avg: (baseline_avg * 10000.0).round() / 10000.0,
        canary_latest: (canary_latest * 10000.0).round() / 10000.0,
        baseline_latest: (baseline_latest * 10000.0).round() / 10000.0,
        abs_delta: (abs_delta * 10000.0).round() / 10000.0,
        relative_delta_pct: relative_delta_pct.map(|v| (v * 100.0).round() / 100.0),
        threshold_summary,
        canary_series,
        baseline_series,
        series_aggregation: series_aggregation.to_string(),
        canary_series_count: canary_fetched.series_count,
        baseline_series_count: baseline_fetched.series_count,
        sample_count,
        observed_secs: guards.observed_secs,
        min_observation_secs: guards.min_observation_secs,
        traffic_value: guards.traffic_value.map(|v| (v * 1000.0).round() / 1000.0),
        min_traffic: guards.min_traffic,
        status: status.to_string(),
        inconclusive_reasons,
    };

    (status, detail, outcome)
}
