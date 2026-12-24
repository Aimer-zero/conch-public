//! Group-scoped automatic log discovery & search (`conch_search_logs`).
//!
//! Split into focused submodules:
//! - `types`: public request/report/coverage/blocker schemas
//! - `script`: host discovery parsing, POSIX single-channel scan scripts, and time/SID helpers
//! - `host_scan`: per-host Docker/systemd/mounted-file scanning with timeout isolation
//! - `kube_logs`: linked Kubernetes Pod & rollout-window log scanning
//! - `catalog`: findings grouping, DB/Observability boundary probing, and actionable blockers

mod catalog;
mod host_scan;
mod kube_logs;
mod script;
mod types;

pub use types::*;

use catalog::{build_findings, build_source_catalog_and_blockers};
use host_scan::scan_single_host;
use kube_logs::search_kube_pods_if_linked;
use script::{format_line_count, resolve_group_from_sid, ScanPlan};
use super::{
    auth::{resolve_host_targets, CallerAuthContext, HostTargetFilter},
    log_intelligence::{apply_log_intelligence, LogIntelligenceOpts},
    runner::{OpsRuntime, DEFAULT_CONCURRENCY},
    topology,
};
use crate::{
    agent_tools::parse_docker_time,
    store::Store,
};
use std::{
    collections::BTreeSet,
    sync::{Arc, Mutex},
    time::Instant,
};
use tokio::sync::Semaphore;

/// Execute `conch_search_logs`: group-scoped auto-discovery, full-window search, and truthful coverage.
pub async fn run_search_logs<R: OpsRuntime>(
    store: &Mutex<Store>,
    runtime: &R,
    auth: &CallerAuthContext,
    req: &SearchLogsRequest,
) -> Result<SearchLogsReport, String> {
    let started = Instant::now();
    let limit = if req.limit == 0 {
        DEFAULT_DISPLAY_LIMIT
    } else {
        req.limit.clamp(1, MAX_DISPLAY_LIMIT)
    };
    let timeout_secs = if req.timeout_secs == 0 {
        25
    } else {
        req.timeout_secs.clamp(5, 60)
    };

    let mode_norm = req
        .mode
        .as_deref()
        .map(str::trim)
        .map(str::to_ascii_lowercase)
        .unwrap_or_else(|| "search".into());
    let is_error_mode = matches!(mode_norm.as_str(), "errors" | "error" | "anomalies");
    let effective_mode = if is_error_mode { "errors" } else { "search" }.to_string();

    // Validate query / exclude terms cleanly (reject control chars / empty patterns)
    let mut query_terms: Vec<String> = Vec::new();
    for q in &req.query {
        let clean = q.trim();
        if clean.is_empty() {
            continue;
        }
        if clean.len() > 200 || clean.chars().any(char::is_control) {
            return Err("query 包含控制字符或超长（上限 200 字符）".into());
        }
        query_terms.push(clean.to_string());
    }
    if is_error_mode && query_terms.is_empty() {
        query_terms = DEFAULT_ERROR_KEYWORDS.iter().map(|s| (*s).to_string()).collect();
    }
    let include_any = req
        .include_mode
        .as_deref()
        .map(|s| s.trim().eq_ignore_ascii_case("any"))
        .unwrap_or(is_error_mode);
    let effective_case_insensitive = req.case_insensitive || is_error_mode;
    let effective_include_mode = if include_any { "any" } else { "all" }.to_string();
    let mut exclude_terms: Vec<String> = Vec::new();
    for e in &req.exclude {
        let clean = e.trim();
        if clean.is_empty() {
            continue;
        }
        if clean.len() > 200 || clean.chars().any(char::is_control) {
            return Err("exclude 包含控制字符或超长（上限 200 字符）".into());
        }
        exclude_terms.push(clean.to_string());
    }

    let effective_since_raw = req
        .since
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("2h")
        .to_string();
    let since_expr = parse_docker_time(&effective_since_raw, "since")?;
    let effective_until_raw = req
        .until
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let until_expr = match effective_until_raw.as_deref() {
        Some(u) => Some(parse_docker_time(u, "until")?),
        None => None,
    };

    // 1. Resolve target group & authorized hosts from `sid` or `group`
    let (resolved_from, resolved_group, scope_note, resolution) = {
        let guard = store.lock().map_err(|e| e.to_string())?;
        let all_hosts = guard.host_list()?;
        let mut group = req
            .group
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let mut host_ids = req.host_ids.clone();
        let mut note: Option<String> = None;

        let from_desc = if let Some(sid) = req.sid.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            let (anchor_host, anchor_group) = resolve_group_from_sid(&guard, runtime, sid)?;
            if !auth.is_host_allowed(&anchor_host) {
                return Err(auth.denial_reason_for_env(&anchor_host.alias, &anchor_host.env));
            }
            if group.is_none() {
                if let Some(g) = anchor_group {
                    group = Some(g.clone());
                    format!("sid:{sid} ({}) -> group:{g}", anchor_host.alias)
                } else {
                    if host_ids.is_empty() {
                        host_ids.push(anchor_host.id);
                    }
                    note = Some(format!(
                        "主机「{}」未归属任何分组，仅搜索该单台主机。",
                        anchor_host.alias
                    ));
                    format!("sid:{sid} ({})", anchor_host.alias)
                }
            } else {
                format!("sid:{sid} + group:{}", group.as_deref().unwrap_or(""))
            }
        } else if let Some(ref g) = group {
            format!("group:{g}")
        } else if !host_ids.is_empty() || !req.host_aliases.is_empty() {
            "explicit_hosts".into()
        } else {
            // If caller omitted both sid and group, auto-select if only 1 non-empty group exists;
            // otherwise search all authorized hosts (capped by caller scope).
            let groups: BTreeSet<String> = all_hosts
                .iter()
                .filter(|h| auth.is_host_allowed(h))
                .map(|h| h.group_name.trim().to_string())
                .filter(|g| !g.is_empty())
                .collect();
            if groups.len() == 1 {
                if let Some(only) = groups.into_iter().next() {
                    group = Some(only.clone());
                    format!("auto_only_group:{only}")
                } else {
                    "all_authorized_hosts".into()
                }
            } else {
                "all_authorized_hosts".into()
            }
        };

        let filter = HostTargetFilter {
            group: group.clone(),
            env: None,
            host_ids,
            host_aliases: req.host_aliases.clone(),
            max_hosts: 20,
        };
        let res = resolve_host_targets(&all_hosts, auth, &filter);
        (from_desc, group, note, res)
    };

    // 2. Discover linked K8s cluster & saved DB connections via ServiceTopology for this group/hosts
    let mut linked_kube_targets: Vec<(String, String)> = Vec::new();
    let mut denied_kube_sources: Vec<SearchLogSourceCoverage> = Vec::new();
    let mut discovery_boundaries: Vec<String> = Vec::new();
    let mut discovered_instances: Vec<DiscoveredInstanceItem> = Vec::new();

    let explicit_ctx = req
        .kube_context
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let explicit_conn = req
        .connection_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());

    if explicit_ctx.is_some() || explicit_conn.is_some() {
        let kube_ctxs = runtime.list_kube_contexts().await;
        let matched = kube_ctxs.iter().find(|c| {
            let ctx_ok = explicit_ctx.map(|x| c.name == x).unwrap_or(true);
            let conn_ok = explicit_conn
                .map(|id| c.connection_id.as_deref() == Some(id))
                .unwrap_or(true);
            ctx_ok && conn_ok
        });
        if let Some(kc) = matched {
            if !auth.is_kube_allowed(&kc.env) {
                let reason = auth.denial_reason_for_env(&kc.name, &kc.env);
                denied_kube_sources.push(SearchLogSourceCoverage {
                    host: format!("k8s:{}", kc.name),
                    host_id: None,
                    service: format!("cluster:{}", kc.name),
                    source_type: "kubernetes".into(),
                    read_status: "permission_denied".into(),
                    status_detail: reason,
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
            } else {
                let ns = req
                    .kube_namespace
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .or_else(|| {
                        let d = kc.namespace.trim();
                        (!d.is_empty()).then_some(d)
                    })
                    .unwrap_or("default");
                linked_kube_targets.push((kc.name.clone(), ns.to_string()));
            }
        } else if let Some(ctx) = explicit_ctx {
            let ns = req
                .kube_namespace
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("default");
            if !auth.is_kube_allowed("untagged") {
                denied_kube_sources.push(SearchLogSourceCoverage {
                    host: format!("k8s:{ctx}/{ns}"),
                    host_id: None,
                    service: format!("cluster:{ctx}"),
                    source_type: "kubernetes".into(),
                    read_status: "permission_denied".into(),
                    status_detail: auth.denial_reason_for_env(ctx, "untagged"),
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
            } else {
                linked_kube_targets.push((ctx.to_string(), ns.to_string()));
            }
        }
    } else if let Ok(topo) = topology::query_service_topology(store, runtime, auth, None, None, true).await {
        let host_id_set: BTreeSet<String> = resolution
            .authorized
            .iter()
            .map(|h| h.id.to_string())
            .collect();
        let kube_ctxs = runtime.list_kube_contexts().await;
        for svc in topo.services {
            let matches_group = svc.edges.iter().any(|e| {
                (e.target_kind == "host" && host_id_set.contains(&e.target_id))
                    || (e.target_kind == "host_group"
                        && resolved_group
                            .as_deref()
                            .is_some_and(|g| e.target_id.eq_ignore_ascii_case(g)))
            });
            if !matches_group {
                continue;
            }
            for e in &svc.edges {
                if e.target_kind == "kube_cluster" {
                    if let Some(kc) = kube_ctxs
                        .iter()
                        .find(|c| c.name == e.target_id && auth.is_kube_allowed(&c.env))
                    {
                        let ns = if kc.namespace.trim().is_empty() {
                            "default".to_string()
                        } else {
                            kc.namespace.clone()
                        };
                        if !linked_kube_targets.iter().any(|(c, _)| c == &kc.name) {
                            linked_kube_targets.push((kc.name.clone(), ns));
                        }
                    }
                } else if e.target_kind == "database" || e.target_kind == "redis" {
                    discovered_instances.push(DiscoveredInstanceItem {
                        host: format!("topology:{}", svc.name),
                        kind: e.target_kind.clone(),
                        name: e.target_label.clone(),
                        image: None,
                        state: "linked".into(),
                        status: "已配置数据库连接".into(),
                        searchable_note: "已通过服务拓扑关联该数据实例；仅凭连接信息无法自动判断业务报文表，未自动扫描业务表。".into(),
                    });
                }
            }
        }
    }

    if resolution.authorized.is_empty()
        && resolution.denied.is_empty()
        && linked_kube_targets.is_empty()
        && denied_kube_sources.is_empty()
    {
        return Err(format!(
            "未在「{resolved_from}」下找到可查询的主机或 Kubernetes 集群，请先用 conch_inventory 查看可用分组与资产。"
        ));
    }

    // 3. Concurrently scan all authorized hosts with bounded concurrency and per-host timeout isolation
    let scan_plan = ScanPlan {
        since_expr,
        until_expr,
        query: query_terms.clone(),
        exclude: exclude_terms.clone(),
        include_any,
        case_insensitive: effective_case_insensitive,
        per_source_limit: limit,
        service_filters: req.services.clone(),
        include_systemd: req.include_systemd,
        include_mounted_logs: req.include_mounted_logs,
        include_stacktrace: req.include_stacktrace,
        context_before: req.context_before.min(30),
        context_after: req.context_after.min(50),
        per_host_timeout_secs: timeout_secs,
    };
    let authorized_hosts_snapshot = resolution.authorized.clone();
    let sem = Arc::new(Semaphore::new(DEFAULT_CONCURRENCY));
    let mut host_futs = Vec::with_capacity(resolution.authorized.len());
    for host in resolution.authorized {
        let permit_sem = Arc::clone(&sem);
        let plan_ref = &scan_plan;
        host_futs.push(async move {
            let _permit = permit_sem.acquire_owned().await;
            scan_single_host(host, runtime, plan_ref).await
        });
    }

    let host_outcomes = futures_util::future::join_all(host_futs).await;

    let mut hosts_out = Vec::new();
    let mut incomplete_hosts = Vec::new();
    let mut all_matches = Vec::new();
    let mut all_sources = Vec::new();
    let mut all_historical = Vec::new();

    // Add any denied hosts in the target group explicitly so caller knows what was NOT checked!
    for denied in &resolution.denied {
        let hid = denied.id.parse::<i64>().ok();
        hosts_out.push(SearchLogHostStatus {
            host_id: hid.unwrap_or(0),
            alias: denied.label.clone(),
            host: denied.label.clone(),
            env: denied.env.clone(),
            status: "denied".into(),
            sources_checked: 0,
            scanned_lines: 0,
            matched_count: 0,
            duration_ms: 0,
            error: Some(denied.reason.clone()),
        });
        incomplete_hosts.push(IncompleteHostItem {
            host_id: hid,
            alias: denied.label.clone(),
            host: denied.label.clone(),
            status: "denied".into(),
            reason: denied.reason.clone(),
        });
    }

    for outcome in host_outcomes {
        hosts_out.push(outcome.host_status);
        if let Some(inc) = outcome.incomplete {
            incomplete_hosts.push(inc);
        }
        all_matches.extend(outcome.matches);
        all_sources.extend(outcome.sources);
        all_historical.extend(outcome.historical);
        discovered_instances.extend(outcome.instances);
        for b in outcome.boundaries {
            if !discovery_boundaries.contains(&b) {
                discovery_boundaries.push(b);
            }
        }
    }

    // 4. Search linked K8s clusters (if any) + record any scope-denied K8s targets
    all_sources.extend(denied_kube_sources);
    for (ctx, ns) in &linked_kube_targets {
        let (km, ks, kh) = search_kube_pods_if_linked(runtime, ctx, ns, &scan_plan).await;
        all_matches.extend(km);
        all_sources.extend(ks);
        all_historical.extend(kh);
    }

    // 5. Apply smart deduplication, exception grouping, benign ERROR noise demotion & sorting
    let sort_by_relevance = req
        .sort_by
        .as_deref()
        .is_some_and(|s| s.trim().eq_ignore_ascii_case("relevance"));
    let want_intelligence =
        req.deduplicate || req.group_by_exception || sort_by_relevance;
    let (exception_groups, deduplicated_removed_count, noise_demoted_count) = if want_intelligence {
        let intel = apply_log_intelligence(
            all_matches,
            &LogIntelligenceOpts {
                deduplicate: req.deduplicate,
                group_by_exception: req.group_by_exception,
                sort_by_relevance,
            },
            &query_terms,
        );
        all_matches = intel.matches;
        (
            intel.exception_groups,
            intel.deduplicated_removed_count,
            intel.noise_demoted_count,
        )
    } else {
        all_matches.sort_by(|a, b| {
            a.timestamp
                .as_deref()
                .unwrap_or("")
                .cmp(b.timestamp.as_deref().unwrap_or(""))
                .then(a.host.cmp(&b.host))
                .then(a.service.cmp(&b.service))
        });
        (Vec::new(), 0, 0)
    };
    let total_matched: usize = all_sources
        .iter()
        .map(|s| s.matched_count)
        .sum::<usize>()
        .max(all_matches.len());
    let truncated = total_matched > limit || all_matches.len() > limit;
    if all_matches.len() > limit {
        // Keep earliest or top-relevance window up to `limit`
        all_matches.truncate(limit);
    }
    let returned_matches = all_matches.len();

    let hosts_total = hosts_out.len();
    let hosts_checked = hosts_out
        .iter()
        .filter(|h| matches!(h.status.as_str(), "complete" | "partial"))
        .count();
    let hosts_incomplete = incomplete_hosts.len();

    let sources_total = all_sources.len();
    let sources_complete = all_sources
        .iter()
        .filter(|s| s.read_status == "complete")
        .count();
    let sources_empty_window = all_sources
        .iter()
        .filter(|s| s.read_status == "empty_window")
        .count();
    let sources_window_not_covered = all_sources
        .iter()
        .filter(|s| matches!(s.read_status.as_str(), "window_not_covered" | "partial_window"))
        .count();
    let sources_permission_denied = all_sources
        .iter()
        .filter(|s| s.read_status == "permission_denied")
        .count();
    let sources_timeout = all_sources
        .iter()
        .filter(|s| s.read_status == "timeout")
        .count();
    let sources_error = all_sources
        .iter()
        .filter(|s| {
            matches!(
                s.read_status.as_str(),
                "error" | "host_unreachable" | "credentials_unavailable"
            )
        })
        .count();
    let total_scanned_lines: usize = all_sources.iter().map(|s| s.scanned_lines).sum();

    // Only synthesize anomaly findings when caller is in error mode or passed explicit search terms
    // so unfiltered log dumps do not emit noisy generic findings on ordinary INFO lines.
    let findings = if is_error_mode || !query_terms.is_empty() {
        build_findings(&all_matches)
    } else {
        Vec::new()
    };
    let (mut source_catalog, blockers) = build_source_catalog_and_blockers(
        store,
        auth,
        &authorized_hosts_snapshot,
        resolved_group.as_deref(),
        &all_sources,
        &discovered_instances,
        &incomplete_hosts,
    )
    .await;

    // Keep sourceCatalog compact on large groups (<= 80 entries), prioritizing external DB/Obs/K8s
    // sources and matched/unhealthy/partial-coverage containers before trailing 0-hit healthy containers.
    const MAX_SOURCE_CATALOG_ITEMS: usize = 80;
    if source_catalog.len() > MAX_SOURCE_CATALOG_ITEMS {
        let matched_keys: BTreeSet<(String, String)> = all_sources
            .iter()
            .filter(|s| s.matched_count > 0)
            .map(|s| (s.host.clone(), s.service.clone()))
            .collect();
        let (mut high_signal, mut routine_docker): (
            Vec<DiscoveredSourceEntry>,
            Vec<DiscoveredSourceEntry>,
        ) = source_catalog.into_iter().partition(|entry| {
            entry.kind != "docker_container"
                || !entry.readable
                || matches!(
                    entry.access_status.as_str(),
                    "window_not_covered" | "partial_window" | "timeout" | "error" | "permission_denied"
                )
                || matched_keys.contains(&(entry.host.clone(), entry.service.clone()))
        });
        let remaining_slots = MAX_SOURCE_CATALOG_ITEMS.saturating_sub(high_signal.len());
        let omitted = routine_docker.len().saturating_sub(remaining_slots);
        routine_docker.truncate(remaining_slots);
        high_signal.extend(routine_docker);
        source_catalog = high_signal;
        if omitted > 0 {
            discovery_boundaries.push(format!(
                "sourceCatalog 已优先保留数据库/可观测/异常及命中来源并限制为 {MAX_SOURCE_CATALOG_ITEMS} 条，已省略 {omitted} 个 0 命中正常 Docker 容器（完整列表仍在 sources 中）。"
            ));
        }
    }

    let verdict = if hosts_total > 0 && hosts_checked == 0 {
        "blocked"
    } else if hosts_incomplete > 0
        || sources_timeout > 0
        || sources_permission_denied > 0
        || sources_error > 0
    {
        "partial_incomplete"
    } else if total_matched > 0 {
        "complete_with_matches"
    } else if sources_window_not_covered > 0 {
        "window_not_covered"
    } else {
        "complete_no_match"
    };

    let incomplete_label = if incomplete_hosts.is_empty() {
        String::new()
    } else {
        let names: Vec<String> = incomplete_hosts
            .iter()
            .map(|h| format!("{}（{}）", h.alias, h.reason))
            .collect();
        format!("；{} 台未完整检查：{}", incomplete_hosts.len(), names.join("、"))
    };
    let uncovered_label = if sources_window_not_covered > 0 {
        format!("；{} 个当前来源未覆盖故障时间（详见 historicalSourcesChecked）", sources_window_not_covered)
    } else {
        String::new()
    };
    let blocker_label = if verdict == "blocked" {
        blockers
            .first()
            .map(|b| format!("；卡在 [{}] 阶段：{}", b.step, b.reason))
            .unwrap_or_default()
    } else {
        String::new()
    };

    let headline = format!(
        "已查 {hosts_checked}/{hosts_total} 台主机（{sources_total} 个日志来源，共扫描 {} 行），命中 {total_matched} 条，返回 {returned_matches} 条{incomplete_label}{uncovered_label}{blocker_label}",
        format_line_count(total_scanned_lines)
    );

    runtime.record_audit(
        &resolved_from,
        &format!(
            "conch_search_logs mode={effective_mode} since={} query={:?} limit={limit}",
            effective_since_raw, query_terms
        ),
        verdict,
    );

    Ok(SearchLogsReport {
        scope: SearchLogsScope {
            resolved_from,
            group: resolved_group,
            note: scope_note,
            mode: effective_mode,
            include_mode: effective_include_mode,
            window: SearchLogsWindow {
                since: req.since.clone(),
                until: req.until.clone(),
                effective_since: effective_since_raw,
                effective_until: effective_until_raw,
            },
            query: query_terms,
            exclude: exclude_terms,
            case_insensitive: effective_case_insensitive,
            limit,
        },
        summary: SearchLogsSummary {
            verdict: verdict.into(),
            headline,
            hosts_total,
            hosts_checked,
            hosts_incomplete,
            sources_total,
            sources_complete,
            sources_empty_window,
            sources_window_not_covered,
            sources_permission_denied,
            sources_timeout,
            sources_error,
            total_scanned_lines,
            total_matched,
            returned_matches,
            truncated,
        },
        findings,
        exception_groups,
        deduplicated_removed_count,
        noise_demoted_count,
        blockers,
        matches: all_matches,
        hosts: hosts_out,
        incomplete_hosts,
        sources: all_sources,
        source_catalog,
        historical_sources_checked: all_historical,
        discovered_instances,
        discovery_boundaries,
        elapsed_ms: started.elapsed().as_millis() as u64,
    })
}
