//! Linked Kubernetes Pod log discovery, rollout replacement detection, and filtering.

use super::{
    script::{
        container_matches_filter, format_line_count, is_permission_error_text, parse_rfc3339_utc,
        resolve_time_expr_utc, ScanPlan,
    },
    types::{HistoricalSourceCheck, SearchLogMatch, SearchLogSourceCoverage},
};
use super::super::runner::OpsRuntime;
use crate::{
    agent_tools::extract_iso_timestamp,
    redact::redact_sensitive,
};
use chrono::Utc;
use serde_json::Value;

/// Optionally search K8s Pods when `kube_context` is supplied or linked via `ServiceTopology`.
pub(super) async fn search_kube_pods_if_linked<R: OpsRuntime>(
    runtime: &R,
    context: &str,
    namespace: &str,
    plan: &ScanPlan,
) -> (
    Vec<SearchLogMatch>,
    Vec<SearchLogSourceCoverage>,
    Vec<HistoricalSourceCheck>,
) {
    let mut matches = Vec::new();
    let mut sources = Vec::new();
    let mut historical = Vec::new();
    let host_label = format!("k8s:{context}/{namespace}");

    if !crate::kube::label(namespace) {
        return (matches, sources, historical);
    }
    let kc = runtime.resolve_kubeconfig(context).await;
    let kc_os = kc.as_deref().map(std::path::Path::as_os_str);

    let pod_argv = vec![
        "kubectl".into(),
        format!("--context={context}"),
        "-n".into(),
        namespace.into(),
        "get".into(),
        "pods".into(),
        "-o".into(),
        "json".into(),
    ];
    let rs_argv = vec![
        "kubectl".into(),
        format!("--context={context}"),
        "-n".into(),
        namespace.into(),
        "get".into(),
        "replicasets".into(),
        "-o".into(),
        "json".into(),
    ];
    let (pod_out, rs_out) = tokio::join!(
        crate::mcp::tools::run_local_argv(&pod_argv, 12, kc_os),
        crate::mcp::tools::run_local_argv(&rs_argv, 10, kc_os),
    );
    let pods_json = match pod_out {
        Ok((raw, Some(0))) => match serde_json::from_str::<Value>(&raw) {
            Ok(v) => v,
            Err(_) => return (matches, sources, historical),
        },
        Ok((raw, _)) => {
            let err = redact_sensitive(raw.trim());
            sources.push(SearchLogSourceCoverage {
                host: host_label,
                host_id: None,
                service: format!("pods@{namespace}"),
                source_type: "kubernetes".into(),
                read_status: if is_permission_error_text(&err) || err.contains("Forbidden") {
                    "permission_denied"
                } else {
                    "error"
                }
                .into(),
                status_detail: format!("K8s Pod 列表读取失败：{err}"),
                scanned_lines: 0,
                matched_count: 0,
                returned_count: 0,
                first_read_time: None,
                last_read_time: None,
                first_match_time: None,
                last_match_time: None,
                container_created_at: None,
                container_started_at: None,
                historical_sources_checked: Vec::new(),
            });
            return (matches, sources, historical);
        }
        Err(err) => {
            sources.push(SearchLogSourceCoverage {
                host: host_label,
                host_id: None,
                service: format!("pods@{namespace}"),
                source_type: "kubernetes".into(),
                read_status: "error".into(),
                status_detail: format!("K8s 执行失败：{err}"),
                scanned_lines: 0,
                matched_count: 0,
                returned_count: 0,
                first_read_time: None,
                last_read_time: None,
                first_match_time: None,
                last_match_time: None,
                container_created_at: None,
                container_started_at: None,
                historical_sources_checked: Vec::new(),
            });
            return (matches, sources, historical);
        }
    };

    let now_utc = Utc::now();
    let local_offset_secs = chrono::Local::now().offset().local_minus_utc();
    let since_utc = resolve_time_expr_utc(&plan.since_expr, now_utc, local_offset_secs);
    let until_utc = plan
        .until_expr
        .as_ref()
        .and_then(|u| resolve_time_expr_utc(u, now_utc, local_offset_secs))
        .or(Some(now_utc));

    // Collect old scaled-down ReplicaSets for rollout replacement disclosure
    if let Ok((raw_rs, Some(0))) = rs_out {
        if let Ok(rs_val) = serde_json::from_str::<Value>(&raw_rs) {
            for rs in rs_val["items"].as_array().into_iter().flatten() {
                let replicas = rs["status"]["replicas"].as_u64().unwrap_or(0);
                if replicas == 0 {
                    let rs_name = rs["metadata"]["name"].as_str().unwrap_or("");
                    if !rs_name.is_empty() && container_matches_filter(rs_name, "", &plan.service_filters) {
                        let created = rs["metadata"]["creationTimestamp"].as_str().unwrap_or("");
                        historical.push(HistoricalSourceCheck {
                            host: host_label.clone(),
                            service: rs_name.to_string(),
                            source_type: "kube_old_replicaset".into(),
                            source_ref: format!("ReplicaSet/{rs_name} (replicas=0, created={created})"),
                            read_status: "unavailable".into(),
                            scanned_lines: 0,
                            matched_count: 0,
                            detail: "滚动发布后旧 ReplicaSet 已缩容为 0，旧 Pod 日志已无法从 K8s API 取回".into(),
                        });
                    }
                }
            }
        }
    }

    let pods: Vec<&Value> = pods_json["items"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or(&[])
        .iter()
        .filter(|p| {
            let pname = p["metadata"]["name"].as_str().unwrap_or("");
            container_matches_filter(pname, "", &plan.service_filters)
        })
        .take(12)
        .collect();

    for pod in pods {
        let pod_name = pod["metadata"]["name"].as_str().unwrap_or("");
        if pod_name.is_empty() {
            continue;
        }
        let pod_start = pod["status"]["startTime"].as_str().map(str::to_string);
        let pod_start_dt = parse_rfc3339_utc(pod_start.as_deref());
        let container_names: Vec<(String, i64)> = pod["status"]["containerStatuses"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|cs| {
                let cname = cs["name"].as_str()?.to_string();
                let restarts = cs["restartCount"].as_i64().unwrap_or(0);
                Some((cname, restarts))
            })
            .collect();
        for (cname, restarts) in container_names {
            let svc_label = format!("{pod_name}/{cname}");
            let mut argv = vec![
                "kubectl".into(),
                format!("--context={context}"),
                "-n".into(),
                namespace.into(),
                "logs".into(),
                pod_name.into(),
                "-c".into(),
                cname.clone(),
                "--timestamps".into(),
            ];
            if let Some(s) = since_utc {
                argv.push(format!("--since-time={}", s.to_rfc3339()));
            }
            let log_res = crate::mcp::tools::run_local_argv(&argv, 12, kc_os).await;
            let mut scanned = 0usize;
            let mut matched = 0usize;
            let mut first_read: Option<String> = None;
            let mut last_read: Option<String> = None;
            let mut first_match: Option<String> = None;
            let mut last_match: Option<String> = None;
            let mut local_matches = Vec::new();
            let mut pod_err: Option<String> = None;

            match log_res {
                Ok((raw, Some(0))) => {
                    for line in raw.lines() {
                        let ts_opt = extract_iso_timestamp(line).map(str::to_string);
                        if let (Some(ts_s), Some(u)) = (ts_opt.as_deref(), until_utc) {
                            if let Some(dt) = parse_rfc3339_utc(Some(ts_s)) {
                                if dt > u {
                                    continue;
                                }
                            }
                        }
                        scanned += 1;
                        if let Some(ref ts) = ts_opt {
                            if first_read.is_none() {
                                first_read = Some(ts.clone());
                            }
                            last_read = Some(ts.clone());
                        }
                        let hay = if plan.case_insensitive {
                            line.to_ascii_lowercase()
                        } else {
                            line.to_string()
                        };
                        let ok_inc = if plan.query.is_empty() {
                            true
                        } else if plan.include_any {
                            plan.query.iter().any(|q| {
                                let needle = if plan.case_insensitive { q.to_ascii_lowercase() } else { q.clone() };
                                hay.contains(&needle)
                            })
                        } else {
                            plan.query.iter().all(|q| {
                                let needle = if plan.case_insensitive { q.to_ascii_lowercase() } else { q.clone() };
                                hay.contains(&needle)
                            })
                        };
                        let ok_exc = !plan.exclude.iter().any(|e| {
                            let needle = if plan.case_insensitive { e.to_ascii_lowercase() } else { e.clone() };
                            hay.contains(&needle)
                        });
                        if ok_inc && ok_exc {
                            matched += 1;
                            if let Some(ref ts) = ts_opt {
                                if first_match.is_none() {
                                    first_match = Some(ts.clone());
                                }
                                last_match = Some(ts.clone());
                            }
                            if local_matches.len() < plan.per_source_limit {
                                local_matches.push(SearchLogMatch {
                                    timestamp: ts_opt,
                                    host: host_label.clone(),
                                    host_id: None,
                                    service: svc_label.clone(),
                                    source_type: "kubernetes".into(),
                                    message: redact_sensitive(line.trim()),
                                    context_before: Vec::new(),
                                    context_after: Vec::new(),
                                    stacktrace: Vec::new(),
                                    duplicate_count: None,
                                    exception_type: None,
                                    noise_flag: false,
                                    relevance_score: None,
                                });
                            }
                        }
                    }
                }
                Ok((raw, _)) => pod_err = Some(redact_sensitive(raw.trim())),
                Err(e) => pod_err = Some(redact_sensitive(&e)),
            }

            let mut pod_hist = Vec::new();
            if restarts > 0 {
                let mut prev_argv = argv.clone();
                prev_argv.push("--previous".into());
                if let Ok((praw, Some(0))) = crate::mcp::tools::run_local_argv(&prev_argv, 10, kc_os).await {
                    let p_scanned = praw.lines().count();
                    let mut p_matched = 0usize;
                    for pl in praw.lines() {
                        let hay = if plan.case_insensitive { pl.to_ascii_lowercase() } else { pl.to_string() };
                        let ok_inc = if plan.query.is_empty() {
                            true
                        } else if plan.include_any {
                            plan.query.iter().any(|q| hay.contains(&if plan.case_insensitive { q.to_ascii_lowercase() } else { q.clone() }))
                        } else {
                            plan.query.iter().all(|q| hay.contains(&if plan.case_insensitive { q.to_ascii_lowercase() } else { q.clone() }))
                        };
                        let ok = ok_inc
                            && !plan.exclude.iter().any(|e| hay.contains(&if plan.case_insensitive { e.to_ascii_lowercase() } else { e.clone() }));
                        if ok {
                            p_matched += 1;
                            if local_matches.len() < plan.per_source_limit {
                                local_matches.push(SearchLogMatch {
                                    timestamp: extract_iso_timestamp(pl).map(str::to_string),
                                    host: host_label.clone(),
                                    host_id: None,
                                    service: format!("{svc_label} (previous)"),
                                    source_type: "kubernetes".into(),
                                    message: redact_sensitive(pl.trim()),
                                    context_before: Vec::new(),
                                    context_after: Vec::new(),
                                    stacktrace: Vec::new(),
                                    duplicate_count: None,
                                    exception_type: None,
                                    noise_flag: false,
                                    relevance_score: None,
                                });
                            }
                        }
                    }
                    let hc = HistoricalSourceCheck {
                        host: host_label.clone(),
                        service: svc_label.clone(),
                        source_type: "kube_previous_container".into(),
                        source_ref: format!("{svc_label} --previous (restarts={restarts})"),
                        read_status: if p_scanned == 0 { "empty_window" } else { "complete" }.into(),
                        scanned_lines: p_scanned,
                        matched_count: p_matched,
                        detail: format!("已检查重启前容器日志：读了 {} 行，命中 {} 条", format_line_count(p_scanned), p_matched),
                    };
                    pod_hist.push(hc.clone());
                    historical.push(hc);
                }
            }

            let started_after_window = match (pod_start_dt, since_utc, until_utc) {
                (Some(ps), _, Some(u)) if ps > u => true,
                (Some(ps), Some(s), _) if ps > s && scanned == 0 => true,
                _ => false,
            };
            let returned = local_matches.len();
            matches.extend(local_matches);

            let (read_status, status_detail) = if let Some(ref e) = pod_err {
                if is_permission_error_text(e) || e.contains("Forbidden") {
                    ("permission_denied", format!("权限不足（{e}）"))
                } else {
                    ("error", format!("读取失败：{e}"))
                }
            } else if started_after_window && matched == 0 && scanned == 0 {
                let mut attached = pod_hist.clone();
                attached.extend(historical.iter().cloned());
                (
                    "window_not_covered",
                    format!(
                        "当前来源未覆盖故障时间（Pod 启动于 {}，晚于目标查询时段）；已记录历史来源 {} 项",
                        pod_start.as_deref().unwrap_or("未知"),
                        attached.len()
                    ),
                )
            } else if scanned == 0 {
                ("empty_window", "该时间段读到 0 行（Pod 可读）".into())
            } else {
                (
                    "complete",
                    format!(
                        "读了 {} 行，命中 {} 条，返回 {} 条",
                        format_line_count(scanned),
                        matched,
                        returned
                    ),
                )
            };

            sources.push(SearchLogSourceCoverage {
                host: host_label.clone(),
                host_id: None,
                service: svc_label,
                source_type: "kubernetes".into(),
                read_status: read_status.into(),
                status_detail,
                scanned_lines: scanned,
                matched_count: matched,
                returned_count: returned,
                first_read_time: first_read,
                last_read_time: last_read,
                first_match_time: first_match,
                last_match_time: last_match,
                container_created_at: None,
                container_started_at: pod_start.clone(),
                historical_sources_checked: pod_hist,
            });
        }
    }

    (matches, sources, historical)
}
