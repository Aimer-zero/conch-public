//! Read-only business & service health verification checks (`http`, `metric_compare`, `docker`, `command`).

use super::{
    is_allowed_readonly_check, load_plan,
    metrics::{
        evaluate_metric_compare_guarded, fetch_prom_range_points, resolve_series_aggregation,
        MetricGuardOpts,
    },
    now_ms, save_plan, BusinessVerifySpec, ChangeVerifyReport, VerifyCheckOutcome,
};
use crate::{
    ops_engine::{
        auth::{resolve_host_targets, CallerAuthContext, HostTargetFilter},
        runner::{run_parallel_readonly, OpsRuntime, DEFAULT_CONCURRENCY},
    },
    redact::redact_sensitive,
    store::{Host, Store},
};
use std::{
    sync::Mutex,
    time::{Duration, Instant},
};
use tokio_util::sync::CancellationToken;

/// Run strictly read-only business & service verification checks (HTTP status/latency,
/// Docker container health, metric comparison, or whitelisted readonly command across target hosts).
#[allow(clippy::too_many_arguments)]
pub async fn verify_change_checks<R: OpsRuntime>(
    store: &Mutex<Store>,
    runtime: &R,
    auth: &CallerAuthContext,
    plan_id: Option<&str>,
    target_host_ids: &[i64],
    specs: &[BusinessVerifySpec],
    timeout_secs: u64,
    cancel: CancellationToken,
) -> Result<ChangeVerifyReport, String> {
    verify_change_checks_with_context(
        store,
        runtime,
        auth,
        plan_id,
        target_host_ids,
        specs,
        timeout_secs,
        None,
        cancel,
    )
    .await
}

async fn run_http_verify(
    store: &Mutex<Store>,
    spec: &BusinessVerifySpec,
    label: String,
    per_timeout: u64,
) -> VerifyCheckOutcome {
    let url = spec.url.as_deref().map(str::trim).unwrap_or("");
    let expected_status = spec.expected_status.unwrap_or(200);
    let t0 = Instant::now();
    let res = tokio::time::timeout(
        Duration::from_secs(per_timeout),
        crate::http_workbench::send_http_internal(
            store,
            &crate::http_workbench::HttpWorkbenchRequest {
                saved_id: None,
                method: "GET".into(),
                url: url.into(),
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
                timeout_secs: Some(per_timeout.min(20)),
            },
        ),
    )
    .await;
    let elapsed = t0.elapsed().as_millis() as u64;
    match res {
        Ok(Ok(resp)) => {
            let status_ok = resp.status == expected_status;
            let latency_ok = spec
                .max_latency_ms
                .is_none_or(|max_ms| elapsed <= max_ms);
            let body_ok = spec
                .expected_contains
                .as_deref()
                .filter(|s| !s.is_empty())
                .is_none_or(|needle| resp.body.contains(needle));
            let passed = status_ok && latency_ok && body_ok;
            VerifyCheckOutcome {
                kind: "http".into(),
                label,
                target: url.into(),
                passed,
                status: if passed { "passed" } else { "failed" }.into(),
                duration_ms: elapsed,
                detail: format!(
                    "HTTP {} (期望 {}) · {}ms{}{}",
                    resp.status,
                    expected_status,
                    elapsed,
                    spec.max_latency_ms
                        .map(|m| format!(" (上限 {m}ms)"))
                        .unwrap_or_default(),
                    if body_ok { "" } else { " · 响应体未包含预期关键字" }
                ),
                metric_comparison: None,
            }
        }
        Ok(Err(e)) => VerifyCheckOutcome {
            kind: "http".into(),
            label,
            target: url.into(),
            passed: false,
            status: "failed".into(),
            duration_ms: elapsed,
            detail: redact_sensitive(&format!("探活失败：{e}")),
            metric_comparison: None,
        },
        Err(_) => VerifyCheckOutcome {
            kind: "http".into(),
            label,
            target: url.into(),
            passed: false,
            status: "failed".into(),
            duration_ms: elapsed,
            detail: format!("HTTP 探活超时（{per_timeout}s）"),
            metric_comparison: None,
        },
    }
}

async fn run_metric_compare_verify(
    store: &Mutex<Store>,
    spec: &BusinessVerifySpec,
    label: String,
    per_timeout: u64,
    post_release_since_ms: Option<u64>,
) -> VerifyCheckOutcome {
    let t0 = Instant::now();
    let metric_name = spec
        .metric_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&label)
        .to_string();
    let canary_q = spec.canary_query.as_deref().map(str::trim).unwrap_or("");
    let baseline_q = spec.baseline_query.as_deref().map(str::trim).unwrap_or("");
    let window_mins = spec.window_mins.unwrap_or(15).clamp(1, 120);
    let direction = spec
        .direction
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("lower_is_better")
        .to_string();
    let effective_agg =
        resolve_series_aggregation(spec.series_aggregation.as_deref(), &direction);
    let source_target = spec
        .obs_connection_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|id| format!("obs:{id}"))
        .or_else(|| {
            spec.prom_url
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        })
        .unwrap_or_else(|| "prometheus".into());

    if canary_q.is_empty() || baseline_q.is_empty() {
        return VerifyCheckOutcome {
            kind: "metric_compare".into(),
            label,
            target: source_target,
            passed: false,
            status: "failed".into(),
            duration_ms: t0.elapsed().as_millis() as u64,
            detail: "缺少灰度组或稳定组 PromQL 查询表达式。".into(),
            metric_comparison: None,
        };
    }

    let since_secs = post_release_since_ms.map(|ms| (ms / 1000) as i64);
    let observed_secs = post_release_since_ms.map(|ts| now_ms().saturating_sub(ts) / 1000);
    let min_obs_secs = if post_release_since_ms.is_some() {
        Some(spec.min_observation_secs.unwrap_or(60))
    } else {
        spec.min_observation_secs
    };
    let min_samples = spec.min_samples.unwrap_or(2).max(1);
    let traffic_q = spec
        .traffic_query
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let (c_res, b_res) = tokio::join!(
        fetch_prom_range_points(
            store,
            spec.obs_connection_id.as_deref(),
            spec.prom_url.as_deref(),
            canary_q,
            window_mins,
            per_timeout,
            effective_agg,
            since_secs,
        ),
        fetch_prom_range_points(
            store,
            spec.obs_connection_id.as_deref(),
            spec.prom_url.as_deref(),
            baseline_q,
            window_mins,
            per_timeout,
            effective_agg,
            since_secs,
        ),
    );
    let traffic_value = if let Some(tq) = traffic_q {
        fetch_prom_range_points(
            store,
            spec.obs_connection_id.as_deref(),
            spec.prom_url.as_deref(),
            tq,
            window_mins,
            per_timeout,
            "sum",
            since_secs,
        )
        .await
        .ok()
        .and_then(|s| {
            if s.points.is_empty() {
                None
            } else {
                Some(s.points.iter().map(|p| p.value).sum::<f64>() / s.points.len() as f64)
            }
        })
    } else {
        None
    };
    let elapsed = t0.elapsed().as_millis() as u64;
    match (c_res, b_res) {
        (Ok(canary_fetched), Ok(baseline_fetched)) => {
            let (status, detail, outcome) = evaluate_metric_compare_guarded(
                &metric_name,
                &direction,
                window_mins,
                canary_q,
                baseline_q,
                canary_fetched,
                baseline_fetched,
                spec.max_relative_degradation_pct,
                spec.max_abs_delta,
                effective_agg,
                MetricGuardOpts {
                    observed_secs,
                    min_observation_secs: min_obs_secs,
                    min_samples,
                    traffic_value,
                    min_traffic: spec.min_traffic,
                },
            );
            VerifyCheckOutcome {
                kind: "metric_compare".into(),
                label,
                target: source_target,
                passed: status == "passed",
                status: status.into(),
                duration_ms: elapsed,
                detail,
                metric_comparison: Some(outcome),
            }
        }
        (Err(e), _) | (_, Err(e)) => {
            let waiting_for_scrape = observed_secs
                .zip(min_obs_secs)
                .is_some_and(|(obs, min_o)| min_o > 0 && obs < min_o)
                && (e.contains("空序列")
                    || e.contains("未返回有效样本点")
                    || e.contains("未返回发布后有效样本点"));
            VerifyCheckOutcome {
                kind: "metric_compare".into(),
                label,
                target: source_target,
                passed: false,
                status: if waiting_for_scrape {
                    "inconclusive"
                } else {
                    "failed"
                }
                .into(),
                duration_ms: elapsed,
                detail: if waiting_for_scrape {
                    format!(
                        "发布后仅观察 {}s（要求至少 {}s），Prometheus 尚未采集到足够发布后样本，请稍后重新验证。",
                        observed_secs.unwrap_or(0),
                        min_obs_secs.unwrap_or(60)
                    )
                } else {
                    redact_sensitive(&format!("Prometheus 指标对比查询失败：{e}"))
                },
                metric_comparison: None,
            }
        }
    }
}

async fn run_host_command_or_docker_verify<R: OpsRuntime>(
    runtime: &R,
    resolved_hosts: &[Host],
    spec: &BusinessVerifySpec,
    label: String,
    per_timeout: u64,
    cancel: CancellationToken,
) -> Vec<VerifyCheckOutcome> {
    let cmd = if spec.kind == "docker" {
        let cname = spec.container_name.as_deref().map(str::trim).unwrap_or("");
        if cname.is_empty()
            || !cname
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
        {
            return vec![VerifyCheckOutcome {
                kind: "docker".into(),
                label,
                target: cname.into(),
                passed: false,
                status: "failed".into(),
                duration_ms: 0,
                detail: "容器名格式非法".into(),
                metric_comparison: None,
            }];
        }
        format!(
            "docker inspect -f '{{{{.State.Status}}}} {{{{if .State.Health}}}}{{{{.State.Health.Status}}}}{{{{end}}}}' {cname}"
        )
    } else {
        let c = spec.command.as_deref().map(str::trim).unwrap_or("");
        if !is_allowed_readonly_check(c) {
            return vec![VerifyCheckOutcome {
                kind: "command".into(),
                label,
                target: "policy".into(),
                passed: false,
                status: "failed".into(),
                duration_ms: 0,
                detail: format!("验证命令「{c}」不在只读白名单内"),
                metric_comparison: None,
            }];
        }
        c.to_string()
    };

    if resolved_hosts.is_empty() {
        return vec![VerifyCheckOutcome {
            kind: spec.kind.clone(),
            label,
            target: "-".into(),
            passed: false,
            status: "failed".into(),
            duration_ms: 0,
            detail: "未指定已授权的目标主机".into(),
            metric_comparison: None,
        }];
    }

    let outs = run_parallel_readonly(
        runtime,
        resolved_hosts,
        &cmd,
        per_timeout,
        DEFAULT_CONCURRENCY,
        cancel,
    )
    .await;
    outs.into_iter()
        .map(|o| {
            let contains_ok = if spec.kind == "docker" {
                let low = o.output.to_ascii_lowercase();
                low.contains("running") && !low.contains("unhealthy")
            } else {
                spec.expected_contains
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .is_none_or(|needle| o.output.contains(needle))
            };
            let passed = o.ok && o.error.is_none() && contains_ok;
            let detail = if let Some(err) = o.error {
                format!("执行失败：{err}")
            } else {
                let excerpt: String = o.output.trim().chars().take(180).collect();
                format!(
                    "exit {:?} · {}{}",
                    o.exit_code,
                    if excerpt.is_empty() { "(空)" } else { &excerpt },
                    if contains_ok { "" } else { " · 未满足预期条件" }
                )
            };
            VerifyCheckOutcome {
                kind: spec.kind.clone(),
                label: label.clone(),
                target: o.alias,
                passed,
                status: if passed { "passed" } else { "failed" }.into(),
                duration_ms: o.duration_ms,
                detail,
                metric_comparison: None,
            }
        })
        .collect()
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn verify_change_checks_with_context<R: OpsRuntime>(
    store: &Mutex<Store>,
    runtime: &R,
    auth: &CallerAuthContext,
    plan_id: Option<&str>,
    target_host_ids: &[i64],
    specs: &[BusinessVerifySpec],
    timeout_secs: u64,
    override_post_release_since_ms: Option<u64>,
    cancel: CancellationToken,
) -> Result<ChangeVerifyReport, String> {
    let started = Instant::now();
    let (resolved_hosts, active_specs, loaded_plan) = {
        let s = store.lock().map_err(|e| e.to_string())?;
        let plan_opt = match plan_id.map(str::trim).filter(|id| !id.is_empty()) {
            Some(pid) => Some(load_plan(&s, pid)?),
            None => None,
        };
        let ids: Vec<i64> = if !target_host_ids.is_empty() {
            target_host_ids.to_vec()
        } else if let Some(ref p) = plan_opt {
            if !p.executed_host_ids.is_empty() {
                p.executed_host_ids.clone()
            } else {
                p.targets.iter().map(|t| t.host_id).collect()
            }
        } else {
            vec![]
        };
        let specs_use = if !specs.is_empty() {
            specs.to_vec()
        } else if let Some(ref p) = plan_opt {
            p.verify_specs.clone()
        } else {
            vec![]
        };
        let all_hosts = s.host_list()?;
        let res = if ids.is_empty() {
            vec![]
        } else {
            resolve_host_targets(
                &all_hosts,
                auth,
                &HostTargetFilter {
                    host_ids: ids,
                    max_hosts: 20,
                    ..Default::default()
                },
            )
            .authorized
        };
        (res, specs_use, plan_opt)
    };

    if active_specs.is_empty() {
        return Err("缺少验证项 verify_specs（请指定 HTTP 接口、Docker 容器或只读验证命令）。".into());
    }

    let post_release_since_ms = override_post_release_since_ms
        .or_else(|| loaded_plan.as_ref().and_then(|p| p.last_executed_at_ms));
    let mut checks = Vec::new();
    let per_timeout = timeout_secs.clamp(5, 45);

    for spec in &active_specs {
        let label = if spec.label.trim().is_empty() {
            spec.kind.clone()
        } else {
            spec.label.trim().to_string()
        };
        match spec.kind.as_str() {
            "http" => checks.push(run_http_verify(store, spec, label, per_timeout).await),
            "metric_compare" => checks.push(
                run_metric_compare_verify(store, spec, label, per_timeout, post_release_since_ms)
                    .await,
            ),
            "command" | "docker" => checks.extend(
                run_host_command_or_docker_verify(
                    runtime,
                    &resolved_hosts,
                    spec,
                    label,
                    per_timeout,
                    cancel.clone(),
                )
                .await,
            ),
            other => checks.push(VerifyCheckOutcome {
                kind: other.into(),
                label,
                target: "-".into(),
                passed: false,
                status: "failed".into(),
                duration_ms: 0,
                detail: format!("未知验证类型：{other}"),
                metric_comparison: None,
            }),
        }
    }

    let passed_count = checks.iter().filter(|c| c.status == "passed").count();
    let failed_count = checks.iter().filter(|c| c.status == "failed").count();
    let inconclusive_count = checks.iter().filter(|c| c.status == "inconclusive").count();
    let overall_status = if failed_count > 0 {
        "failed"
    } else if inconclusive_count > 0 {
        "inconclusive"
    } else if !checks.is_empty() && passed_count == checks.len() {
        "passed"
    } else {
        "failed"
    };
    let passed = overall_status == "passed";
    let report = ChangeVerifyReport {
        plan_id: loaded_plan.as_ref().map(|p| p.id.clone()),
        passed,
        status: overall_status.into(),
        inconclusive_count,
        rollback_recommended: failed_count > 0,
        summary: match overall_status {
            "passed" => format!("全部 {} 项业务与服务健康检查通过。", checks.len()),
            "inconclusive" => format!(
                "{} / {} 项指标仍在发布后观察窗口或样本/流量不足，暂不判定通过，请稍后重新验证。",
                inconclusive_count,
                checks.len()
            ),
            _ => format!(
                "{} / {} 项健康验证未通过，建议暂停滚动并评估回滚。",
                failed_count,
                checks.len()
            ),
        },
        elapsed_ms: started.elapsed().as_millis() as u64,
        checks,
    };

    if let Some(mut plan) = loaded_plan {
        plan.last_verify = Some(report.clone());
        if let Ok(s) = store.lock() {
            let _ = save_plan(&s, &plan);
        }
    }

    runtime.record_audit(
        plan_id.unwrap_or("ad-hoc"),
        "ops:verify_change",
        &format!("passed={} checks={}", report.passed, report.checks.len()),
    );

    Ok(report)
}
