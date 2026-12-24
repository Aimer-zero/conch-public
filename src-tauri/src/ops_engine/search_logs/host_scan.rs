//! Single-host container, systemd, and mounted-log discovery and full-window scanning.

use super::{
    script::{
        build_host_scan_script, classify_database_instance, container_matches_filter,
        format_line_count, is_permission_error_text, is_safe_mounted_log_path,
        is_timeout_error_text, parse_host_discovery, parse_rfc3339_utc, resolve_time_expr_utc,
        split_scanned_sources, DiscoveredContainer, ScanPlan, HOST_DISCOVERY_SCRIPT,
    },
    types::{
        DiscoveredInstanceItem, HistoricalSourceCheck, IncompleteHostItem, SearchLogHostStatus,
        SearchLogMatch, SearchLogSourceCoverage, MAX_CONTAINERS_PER_HOST,
        MAX_MOUNTED_LOG_FILES_PER_HOST, MAX_SYSTEMD_PER_HOST,
    },
};
use super::super::{
    log_intelligence::parse_rich_log_output,
    runner::OpsRuntime,
};
use crate::{
    agent_tools::extract_iso_timestamp,
    redact::redact_sensitive,
    store::Host,
};
use chrono::{Duration as ChronoDuration, Utc};
use std::{
    collections::{BTreeSet, HashMap},
    time::{Duration, Instant},
};
use tokio_util::sync::CancellationToken;

pub(super) struct PerHostOutcome {
    pub(super) host_status: SearchLogHostStatus,
    pub(super) incomplete: Option<IncompleteHostItem>,
    pub(super) matches: Vec<SearchLogMatch>,
    pub(super) sources: Vec<SearchLogSourceCoverage>,
    pub(super) historical: Vec<HistoricalSourceCheck>,
    pub(super) instances: Vec<DiscoveredInstanceItem>,
    pub(super) boundaries: Vec<String>,
}

pub(super) async fn scan_single_host<R: OpsRuntime>(
    host: Host,
    runtime: &R,
    plan: &ScanPlan,
) -> PerHostOutcome {
    let started = Instant::now();
    let host_display = format!("{} ({})", host.alias, host.host);
    let cancel = CancellationToken::new();

    // 1. Discover running/exited containers, mounts, and systemd services
    let disc_timeout = (plan.per_host_timeout_secs / 3).clamp(5, 15);
    let disc_fut = runtime.exec_host_readonly(&host, HOST_DISCOVERY_SCRIPT, disc_timeout, cancel.clone());
    let disc_res = tokio::time::timeout(Duration::from_secs(disc_timeout + 3), disc_fut).await;
    let disc_raw = match disc_res {
        Ok(Ok(r)) => r.output,
        Ok(Err(err)) => {
            let clean_err = redact_sensitive(&err);
            let is_kc = crate::mcp::desktop_bridge::is_keychain_error(&clean_err);
            let is_perm = is_permission_error_text(&clean_err);
            let is_to = is_timeout_error_text(&clean_err);
            let status = if is_kc {
                "auth_required"
            } else if is_to {
                "timeout"
            } else if is_perm {
                "partial"
            } else {
                "unreachable"
            };
            let read_status = if is_kc {
                "credentials_unavailable"
            } else if is_to {
                "timeout"
            } else if is_perm {
                "permission_denied"
            } else {
                "host_unreachable"
            };
            let detail = if is_kc {
                format!("凭据不可用（卡在系统钥匙串授权）：{clean_err}")
            } else if is_to {
                format!("扫描超时，结果不完整（{clean_err}）")
            } else if is_perm {
                format!("权限不足（{clean_err}）")
            } else {
                format!("主机未查：{clean_err}")
            };
            return PerHostOutcome {
                host_status: SearchLogHostStatus {
                    host_id: host.id,
                    alias: host.alias.clone(),
                    host: host.host.clone(),
                    env: host.env.clone(),
                    status: status.into(),
                    sources_checked: 0,
                    scanned_lines: 0,
                    matched_count: 0,
                    duration_ms: started.elapsed().as_millis() as u64,
                    error: Some(clean_err.clone()),
                },
                incomplete: Some(IncompleteHostItem {
                    host_id: Some(host.id),
                    alias: host.alias.clone(),
                    host: host.host.clone(),
                    status: status.into(),
                    reason: clean_err.clone(),
                }),
                matches: Vec::new(),
                sources: vec![SearchLogSourceCoverage {
                    host: host_display,
                    host_id: Some(host.id),
                    service: "(host-discovery)".into(),
                    source_type: "docker".into(),
                    read_status: read_status.into(),
                    status_detail: detail,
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
                }],
                historical: Vec::new(),
                instances: Vec::new(),
                boundaries: Vec::new(),
            };
        }
        Err(_) => {
            cancel.cancel();
            let reason = format!("主机服务发现超时（>{disc_timeout}s）");
            return PerHostOutcome {
                host_status: SearchLogHostStatus {
                    host_id: host.id,
                    alias: host.alias.clone(),
                    host: host.host.clone(),
                    env: host.env.clone(),
                    status: "timeout".into(),
                    sources_checked: 0,
                    scanned_lines: 0,
                    matched_count: 0,
                    duration_ms: started.elapsed().as_millis() as u64,
                    error: Some(reason.clone()),
                },
                incomplete: Some(IncompleteHostItem {
                    host_id: Some(host.id),
                    alias: host.alias.clone(),
                    host: host.host.clone(),
                    status: "timeout".into(),
                    reason: reason.clone(),
                }),
                matches: Vec::new(),
                sources: vec![SearchLogSourceCoverage {
                    host: host_display,
                    host_id: Some(host.id),
                    service: "(host-discovery)".into(),
                    source_type: "docker".into(),
                    read_status: "timeout".into(),
                    status_detail: format!("扫描超时，结果不完整（{reason}）"),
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
                }],
                historical: Vec::new(),
                instances: Vec::new(),
                boundaries: Vec::new(),
            };
        }
    };

    let disc = parse_host_discovery(&disc_raw);
    let now_utc = disc.now_utc.unwrap_or_else(Utc::now);
    let since_utc = resolve_time_expr_utc(&plan.since_expr, now_utc, disc.local_offset_secs);
    let until_utc = plan
        .until_expr
        .as_ref()
        .and_then(|u| resolve_time_expr_utc(u, now_utc, disc.local_offset_secs))
        .or(Some(now_utc));

    let mut sources = Vec::new();
    let mut historical_all = Vec::new();
    let mut instances = Vec::new();
    let mut boundaries = Vec::new();
    let mut matches = Vec::new();

    if let Some(ref derr) = disc.docker_error {
        let is_perm = is_permission_error_text(derr);
        sources.push(SearchLogSourceCoverage {
            host: host_display.clone(),
            host_id: Some(host.id),
            service: "docker-daemon".into(),
            source_type: "docker".into(),
            read_status: if is_perm { "permission_denied" } else { "error" }.into(),
            status_detail: if is_perm {
                format!("权限不足：无法读取 Docker 容器列表（{}）", redact_sensitive(derr))
            } else {
                format!("Docker 读取失败：{}", redact_sensitive(derr))
            },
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
    }

    // Classify discovered DB/middleware instances and build candidate containers to scan
    let mut selected_containers: Vec<&DiscoveredContainer> = Vec::new();
    let mut mounted_log_roots_set: BTreeSet<String> = BTreeSet::new();

    for c in &disc.containers {
        if let Some(db_kind) = classify_database_instance(&c.image, &c.name) {
            let note = format!(
                "已发现 {db_kind} 实例「{}」（状态：{}）；仅凭端口与镜像名无法判断哪张业务表保存接口报文，未自动扫业务表（容器标准输出仍已纳入检查）。",
                c.name, c.status
            );
            instances.push(DiscoveredInstanceItem {
                host: host_display.clone(),
                kind: db_kind.into(),
                name: c.name.clone(),
                image: Some(c.image.clone()),
                state: c.state.clone(),
                status: c.status.clone(),
                searchable_note: note.clone(),
            });
            boundaries.push(format!("{}：{note}", host.alias));
        }

        if container_matches_filter(&c.name, &c.image, &plan.service_filters)
            && selected_containers.len() < MAX_CONTAINERS_PER_HOST
        {
            selected_containers.push(c);
            if plan.include_mounted_logs {
                for (src, dst) in &c.mounts {
                    if is_safe_mounted_log_path(src, dst) {
                        mounted_log_roots_set.insert(src.clone());
                    }
                }
            }
        }
    }

    let selected_systemd: Vec<&String> = if plan.include_systemd {
        disc.systemd_units
            .iter()
            .filter(|u| container_matches_filter(u, "", &plan.service_filters))
            .take(MAX_SYSTEMD_PER_HOST)
            .collect()
    } else {
        Vec::new()
    };

    let mounted_roots: Vec<String> = mounted_log_roots_set
        .into_iter()
        .take(MAX_MOUNTED_LOG_FILES_PER_HOST)
        .collect();

    if selected_containers.is_empty() && selected_systemd.is_empty() && mounted_roots.is_empty() {
        let had_err = sources.iter().any(|s| s.read_status != "complete");
        if !had_err && !disc.docker_available {
            boundaries.push(format!(
                "{}：未检测到 Docker，且未发现匹配的非系统 systemd 服务日志来源。",
                host.alias
            ));
        }
        return PerHostOutcome {
            host_status: SearchLogHostStatus {
                host_id: host.id,
                alias: host.alias.clone(),
                host: host.host.clone(),
                env: host.env.clone(),
                status: if had_err { "partial" } else { "complete" }.into(),
                sources_checked: sources.len(),
                scanned_lines: 0,
                matched_count: 0,
                duration_ms: started.elapsed().as_millis() as u64,
                error: disc.docker_error.clone(),
            },
            incomplete: had_err.then(|| IncompleteHostItem {
                host_id: Some(host.id),
                alias: host.alias.clone(),
                host: host.host.clone(),
                status: "partial".into(),
                reason: disc
                    .docker_error
                    .clone()
                    .unwrap_or_else(|| "未发现可读日志来源".into()),
            }),
            matches,
            sources,
            historical: historical_all,
            instances,
            boundaries,
        };
    }

    // 2. Run single-channel full-window scan across all selected sources on this host
    let scan_script = build_host_scan_script(
        &selected_containers,
        &selected_systemd,
        &mounted_roots,
        plan,
    );
    let remaining_budget = plan
        .per_host_timeout_secs
        .saturating_sub(started.elapsed().as_secs())
        .max(8);
    let scan_cancel = CancellationToken::new();
    let scan_fut = runtime.exec_host_readonly(&host, &scan_script, remaining_budget, scan_cancel.clone());
    let scan_res = tokio::time::timeout(Duration::from_secs(remaining_budget + 3), scan_fut).await;

    let scan_raw = match scan_res {
        Ok(Ok(r)) => r.output,
        Ok(Err(err)) => {
            let clean = redact_sensitive(&err);
            let is_to = is_timeout_error_text(&clean);
            let is_perm = is_permission_error_text(&clean);
            let status = if is_to { "timeout" } else { "partial" };
            let read_status = if is_to {
                "timeout"
            } else if is_perm {
                "permission_denied"
            } else {
                "error"
            };
            let detail = if is_to {
                format!("扫描超时，结果不完整（{clean}）")
            } else if is_perm {
                format!("权限不足（{clean}）")
            } else {
                format!("日志扫描失败：{clean}")
            };
            sources.push(SearchLogSourceCoverage {
                host: host_display.clone(),
                host_id: Some(host.id),
                service: "(host-scan)".into(),
                source_type: "docker".into(),
                read_status: read_status.into(),
                status_detail: detail,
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
            return PerHostOutcome {
                host_status: SearchLogHostStatus {
                    host_id: host.id,
                    alias: host.alias.clone(),
                    host: host.host.clone(),
                    env: host.env.clone(),
                    status: status.into(),
                    sources_checked: sources.len(),
                    scanned_lines: 0,
                    matched_count: 0,
                    duration_ms: started.elapsed().as_millis() as u64,
                    error: Some(clean.clone()),
                },
                incomplete: Some(IncompleteHostItem {
                    host_id: Some(host.id),
                    alias: host.alias.clone(),
                    host: host.host.clone(),
                    status: status.into(),
                    reason: clean,
                }),
                matches,
                sources,
                historical: historical_all,
                instances,
                boundaries,
            };
        }
        Err(_) => {
            scan_cancel.cancel();
            let reason = format!("日志扫描超时（>{remaining_budget}s），结果不完整");
            sources.push(SearchLogSourceCoverage {
                host: host_display.clone(),
                host_id: Some(host.id),
                service: "(host-scan)".into(),
                source_type: "docker".into(),
                read_status: "timeout".into(),
                status_detail: format!("扫描超时，结果不完整（{reason}）"),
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
            return PerHostOutcome {
                host_status: SearchLogHostStatus {
                    host_id: host.id,
                    alias: host.alias.clone(),
                    host: host.host.clone(),
                    env: host.env.clone(),
                    status: "timeout".into(),
                    sources_checked: sources.len(),
                    scanned_lines: 0,
                    matched_count: 0,
                    duration_ms: started.elapsed().as_millis() as u64,
                    error: Some(reason.clone()),
                },
                incomplete: Some(IncompleteHostItem {
                    host_id: Some(host.id),
                    alias: host.alias.clone(),
                    host: host.host.clone(),
                    status: "timeout".into(),
                    reason,
                }),
                matches,
                sources,
                historical: historical_all,
                instances,
                boundaries,
            };
        }
    };

    let container_map: HashMap<&str, &DiscoveredContainer> = disc
        .containers
        .iter()
        .map(|c| (c.name.as_str(), c))
        .collect();

    let scanned_blocks = split_scanned_sources(&scan_raw);
    let mut host_historical_checks: Vec<HistoricalSourceCheck> = Vec::new();
    let mut host_total_scanned = 0usize;
    let mut host_total_matched = 0usize;

    // First pass: parse every scanned block, record exited containers & mounted files as historical checks too
    struct ParsedBlock {
        source_type: String,
        name: String,
        state: String,
        parsed: crate::agent_tools::ParsedDockerLogOutput,
        created_at: Option<String>,
        started_at: Option<String>,
        replaced_after_window: bool,
        partial_window: bool,
    }

    let mut parsed_blocks = Vec::with_capacity(scanned_blocks.len());
    for blk in scanned_blocks {
        let (parsed, rich_lines) = parse_rich_log_output(&blk.body, plan.per_source_limit);
        let c_meta = if blk.source_type == "docker" {
            container_map.get(blk.name.as_str()).copied()
        } else {
            None
        };
        let created_at = c_meta.and_then(|c| c.created_at.clone());
        let started_at = c_meta.and_then(|c| c.started_at.clone());
        let created_dt = parse_rfc3339_utc(created_at.as_deref());
        let started_dt = parse_rfc3339_utc(started_at.as_deref());
        let effective_birth = started_dt.or(created_dt);

        // Container is considered replaced/recreated after the incident window when:
        // - its birth/start timestamp is strictly AFTER `until_utc`, OR
        // - its birth/start timestamp is AFTER `since_utc` AND 0 lines were read inside the window!
        let replaced_after_window = match (effective_birth, since_utc, until_utc) {
            (Some(birth), _, Some(u)) if birth > u => true,
            (Some(birth), Some(s), _) if birth > s && parsed.scanned_lines == 0 => true,
            _ => false,
        };
        // Mid-window restart/recreate: container started strictly AFTER `since_utc + 60s`
        // (and within `until_utc`), scanned lines AFTER restart, and matched 0 lines —
        // so the earlier portion of [since, birth] was NOT covered by this container!
        let partial_window = match (effective_birth, since_utc, until_utc) {
            (Some(birth), Some(s), Some(u)) => {
                !replaced_after_window
                    && birth > s + ChronoDuration::seconds(60)
                    && birth <= u
                    && parsed.scanned_lines > 0
                    && parsed.matched_count == 0
            }
            (Some(birth), Some(s), None) => {
                !replaced_after_window
                    && birth > s + ChronoDuration::seconds(60)
                    && parsed.scanned_lines > 0
                    && parsed.matched_count == 0
            }
            _ => false,
        };

        // Emit matches from ALL readable blocks (including exited containers & mounted logs!)
        for item in rich_lines {
            let trimmed = item.line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let ts = extract_iso_timestamp(trimmed).map(str::to_string);
            let msg = redact_sensitive(trimmed);
            let context_before = item
                .context_before
                .into_iter()
                .map(|l| redact_sensitive(l.trim()))
                .collect();
            let context_after = item
                .context_after
                .into_iter()
                .map(|l| redact_sensitive(l.trim()))
                .collect();
            let stacktrace = item
                .stacktrace
                .into_iter()
                .map(|l| redact_sensitive(l.trim_end()))
                .collect();
            matches.push(SearchLogMatch {
                timestamp: ts,
                host: host_display.clone(),
                host_id: Some(host.id),
                service: blk.name.clone(),
                source_type: blk.source_type.clone(),
                message: msg,
                context_before,
                context_after,
                stacktrace,
                duplicate_count: None,
                exception_type: None,
                noise_flag: false,
                relevance_score: None,
            });
        }

        host_total_scanned = host_total_scanned.saturating_add(parsed.scanned_lines);
        host_total_matched = host_total_matched.saturating_add(parsed.matched_count);

        // Record exited Docker containers and mounted host log files as checked historical sources
        if blk.source_type == "docker" && blk.state != "running" {
            let status_str = if let Some(ref e) = parsed.docker_error {
                if is_permission_error_text(e) {
                    "permission_denied"
                } else {
                    "error"
                }
            } else if parsed.scanned_lines == 0 {
                "empty_window"
            } else {
                "complete"
            };
            let finish_info = c_meta
                .and_then(|c| c.finished_at.as_deref())
                .map(|f| format!("，退出于 {f}"))
                .unwrap_or_default();
            host_historical_checks.push(HistoricalSourceCheck {
                host: host_display.clone(),
                service: blk.name.clone(),
                source_type: "docker_exited".into(),
                source_ref: format!("{} ({}{})", blk.name, blk.state, finish_info),
                read_status: status_str.into(),
                scanned_lines: parsed.scanned_lines,
                matched_count: parsed.matched_count,
                detail: if let Some(ref e) = parsed.docker_error {
                    format!("读取失败：{}", redact_sensitive(e))
                } else if parsed.scanned_lines == 0 {
                    "已检查已退出历史容器，该时间段读到 0 行".into()
                } else {
                    format!(
                        "已检查已退出历史容器：读了 {} 行，命中 {} 条",
                        format_line_count(parsed.scanned_lines),
                        parsed.matched_count
                    )
                },
            });
        } else if blk.source_type == "file" {
            let status_str = if let Some(ref e) = parsed.docker_error {
                if is_permission_error_text(e) {
                    "permission_denied"
                } else {
                    "error"
                }
            } else if parsed.scanned_lines == 0 {
                "empty_window"
            } else {
                "complete"
            };
            host_historical_checks.push(HistoricalSourceCheck {
                host: host_display.clone(),
                service: blk.name.clone(),
                source_type: "mounted_log_file".into(),
                source_ref: blk.name.clone(),
                read_status: status_str.into(),
                scanned_lines: parsed.scanned_lines,
                matched_count: parsed.matched_count,
                detail: if let Some(ref e) = parsed.docker_error {
                    if is_permission_error_text(e) {
                        format!("权限不足：{}", redact_sensitive(e))
                    } else {
                        format!("读取失败：{}", redact_sensitive(e))
                    }
                } else if parsed.scanned_lines == 0 {
                    "已检查宿主机挂载日志文件，读到 0 行".into()
                } else {
                    format!(
                        "已检查宿主机挂载日志文件：读了 {} 行，命中 {} 条",
                        format_line_count(parsed.scanned_lines),
                        parsed.matched_count
                    )
                },
            });
        }

        parsed_blocks.push(ParsedBlock {
            source_type: blk.source_type,
            name: blk.name,
            state: blk.state,
            parsed,
            created_at,
            started_at,
            replaced_after_window,
            partial_window,
        });
    }

    // Second pass: classify every source with unambiguous read_status & historical coverage
    for pb in parsed_blocks {
        let first_read_dt = parse_rfc3339_utc(pb.parsed.first_read_time.as_deref());
        let read_after_window = match (first_read_dt, until_utc) {
            (Some(fr), Some(u)) => fr > u,
            _ => false,
        };
        let is_window_not_covered = pb.replaced_after_window
            && pb.parsed.matched_count == 0
            && (pb.parsed.scanned_lines == 0 || read_after_window)
            && pb.parsed.docker_error.is_none();

        let (read_status, status_detail, attached_hist) = if let Some(ref derr) = pb.parsed.docker_error {
            if is_timeout_error_text(derr) {
                let clean = redact_sensitive(derr);
                let detail = if pb.parsed.scanned_lines > 0 {
                    format!(
                        "{clean}（超时前已扫描 {} 行、命中 {} 条）",
                        format_line_count(pb.parsed.scanned_lines),
                        pb.parsed.matched_count
                    )
                } else {
                    clean
                };
                ("timeout", detail, Vec::new())
            } else if is_permission_error_text(derr) {
                (
                    "permission_denied",
                    format!("权限不足（{}）", redact_sensitive(derr)),
                    Vec::new(),
                )
            } else {
                (
                    "error",
                    format!("读取失败：{}", redact_sensitive(derr)),
                    Vec::new(),
                )
            }
        } else if is_window_not_covered {
            let birth_label = pb
                .started_at
                .as_deref()
                .or(pb.created_at.as_deref())
                .unwrap_or("未知时间");
            let mut checked = host_historical_checks.clone();
            if checked.is_empty() {
                checked.push(HistoricalSourceCheck {
                    host: host_display.clone(),
                    service: pb.name.clone(),
                    source_type: "docker_exited".into(),
                    source_ref: "docker ps -a (exited) & 宿主挂载日志".into(),
                    read_status: "unavailable".into(),
                    scanned_lines: 0,
                    matched_count: 0,
                    detail: "同主机未发现保留的已退出历史容器或可读宿主挂载日志".into(),
                });
            }
            let hist_names: Vec<String> = checked
                .iter()
                .map(|h| format!("{} [{}]", h.source_ref, h.detail))
                .collect();
            (
                "window_not_covered",
                format!(
                    "当前来源未覆盖故障时间（当前容器启动于 {birth_label}，晚于目标查询时段，0 条不代表未发生）；已检查历史来源：{}",
                    hist_names.join("；")
                ),
                checked,
            )
        } else if pb.partial_window {
            let birth_label = pb
                .started_at
                .as_deref()
                .or(pb.created_at.as_deref())
                .unwrap_or("未知时间");
            let mut checked = host_historical_checks.clone();
            if checked.is_empty() {
                checked.push(HistoricalSourceCheck {
                    host: host_display.clone(),
                    service: pb.name.clone(),
                    source_type: "docker_exited".into(),
                    source_ref: "docker ps -a (exited) & 宿主挂载日志".into(),
                    read_status: "unavailable".into(),
                    scanned_lines: 0,
                    matched_count: 0,
                    detail: "同主机未发现保留的已退出历史容器或可读宿主挂载日志".into(),
                });
            }
            let hist_names: Vec<String> = checked
                .iter()
                .map(|h| format!("{} [{}]", h.source_ref, h.detail))
                .collect();
            (
                "partial_window",
                format!(
                    "读了 {} 行，命中 0 条；注意：容器启动于 {birth_label}，仅覆盖重启后时段（此前时段未覆盖，0 条不代表此前未发生）；已检查历史来源：{}",
                    format_line_count(pb.parsed.scanned_lines),
                    hist_names.join("；")
                ),
                checked,
            )
        } else if pb.parsed.scanned_lines == 0 {
            (
                "empty_window",
                "该时间段读到 0 行（来源可读）".into(),
                Vec::new(),
            )
        } else if pb.parsed.matched_count == 0 {
            let range = match (&pb.parsed.first_read_time, &pb.parsed.last_read_time) {
                (Some(a), Some(b)) => format!("（覆盖 {a} ~ {b}）"),
                _ => String::new(),
            };
            (
                "complete",
                format!(
                    "读了 {} 行，命中 0 条{range}",
                    format_line_count(pb.parsed.scanned_lines)
                ),
                Vec::new(),
            )
        } else {
            let trunc_note = if pb.parsed.truncated {
                format!("，返回末尾 {} 条", pb.parsed.returned_count)
            } else {
                format!("，返回 {} 条", pb.parsed.returned_count)
            };
            (
                "complete",
                format!(
                    "读了 {} 行，命中 {} 条{trunc_note}",
                    format_line_count(pb.parsed.scanned_lines),
                    pb.parsed.matched_count
                ),
                Vec::new(),
            )
        };

        for h in &attached_hist {
            if !historical_all
                .iter()
                .any(|x: &HistoricalSourceCheck| x.host == h.host && x.source_ref == h.source_ref)
            {
                historical_all.push(h.clone());
            }
        }

        sources.push(SearchLogSourceCoverage {
            host: host_display.clone(),
            host_id: Some(host.id),
            service: if pb.state == "exited" || pb.state == "dead" {
                format!("{} (已退出)", pb.name)
            } else {
                pb.name
            },
            source_type: pb.source_type,
            read_status: read_status.into(),
            status_detail,
            scanned_lines: pb.parsed.scanned_lines,
            matched_count: pb.parsed.matched_count,
            returned_count: pb.parsed.returned_count,
            first_read_time: pb.parsed.first_read_time,
            last_read_time: pb.parsed.last_read_time,
            first_match_time: pb.parsed.first_match_time,
            last_match_time: pb.parsed.last_match_time,
            container_created_at: pb.created_at,
            container_started_at: pb.started_at,
            historical_sources_checked: attached_hist,
        });
    }

    for h in host_historical_checks {
        if !historical_all
            .iter()
            .any(|x| x.host == h.host && x.source_ref == h.source_ref)
        {
            historical_all.push(h);
        }
    }

    let had_issues = sources
        .iter()
        .any(|s| matches!(s.read_status.as_str(), "permission_denied" | "timeout" | "error"));

    PerHostOutcome {
        host_status: SearchLogHostStatus {
            host_id: host.id,
            alias: host.alias.clone(),
            host: host.host.clone(),
            env: host.env.clone(),
            status: if had_issues { "partial" } else { "complete" }.into(),
            sources_checked: sources.len(),
            scanned_lines: host_total_scanned,
            matched_count: host_total_matched,
            duration_ms: started.elapsed().as_millis() as u64,
            error: None,
        },
        incomplete: had_issues.then(|| IncompleteHostItem {
            host_id: Some(host.id),
            alias: host.alias.clone(),
            host: host.host.clone(),
            status: "partial".into(),
            reason: "部分来源权限不足或读取出错，详见 sources".into(),
        }),
        matches,
        sources,
        historical: historical_all,
        instances,
        boundaries,
    }
}
