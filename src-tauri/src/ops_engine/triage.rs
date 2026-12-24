//! Global asset inventory, host-group parallel health triage, and group read-only
//! execution with output clustering.

use super::{
    auth::{resolve_host_targets, CallerAuthContext, DeniedTarget, HostTargetFilter},
    runner::{run_parallel_readonly, HostExecOutcome, OpsRuntime, DEFAULT_CONCURRENCY},
};
use crate::{agent_policy, store::Store};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap},
    time::Instant,
};
use tokio_util::sync::CancellationToken;

/// Compact, strictly read-only, secret-free diagnostic script for Linux/macOS SSH hosts.
/// Emits structured `@@SECTION@@` markers so results parse reliably without brittle heuristics.
pub const TRIAGE_PROBE_CMD: &str = concat!(
    "printf '@@HOST@@\\n'; hostname 2>/dev/null || uname -n; ",
    "printf '@@LOAD@@\\n'; (cat /proc/loadavg 2>/dev/null || uptime 2>/dev/null); ",
    "printf '@@CORES@@\\n'; (nproc 2>/dev/null || sysctl -n hw.ncpu 2>/dev/null || echo 1); ",
    "printf '@@MEM@@\\n'; (free -m 2>/dev/null | awk 'NR==2{printf \"%s %s\\n\",$2,$3}'); ",
    "printf '@@DISK@@\\n'; (df -P -x tmpfs -x devtmpfs -x overlay -x squashfs 2>/dev/null || df -P 2>/dev/null | grep -Ev '^(tmpfs|devtmpfs|overlay|squashfs|none|devfs|map )') | awk 'NR>1{print $5 \" \" $6}' | head -n 12; ",
    "printf '@@SYSTEMD@@\\n'; (command -v systemctl >/dev/null 2>&1 && systemctl --failed --no-legend --no-pager 2>/dev/null | head -n 10) || true; ",
    "printf '@@DOCKER@@\\n'; if command -v docker >/dev/null 2>&1; then _dout=$(docker ps -a --format '{{.Names}}\\t{{.Status}}\\t{{.Image}}' 2>&1); _drc=$?; if [ $_drc -eq 0 ]; then printf '%s\\n' \"$_dout\" | head -n 40; else printf '@@DOCKER_ERR@@\\n%s\\n' \"$_dout\" | head -n 3; fi; fi; ",
    "printf '@@OOM@@\\n'; (dmesg -T 2>/dev/null || dmesg 2>/dev/null || true) | grep -iE 'out of memory|oom-killer|killed process|read-only file system|i/o error' | tail -n 5 || true"
);

/// Build guaranteed-unique display keys for a slice of host outcomes so hosts sharing
/// identical aliases (e.g. multiple "正式环境-应用1" entries) never collide in maps or clusters.
pub(crate) fn disambiguated_host_keys(outcomes: &[HostExecOutcome]) -> Vec<String> {
    let mut alias_counts: HashMap<&str, usize> = HashMap::new();
    let mut alias_host_counts: HashMap<(&str, &str), usize> = HashMap::new();
    for o in outcomes {
        *alias_counts.entry(o.alias.as_str()).or_insert(0) += 1;
        *alias_host_counts
            .entry((o.alias.as_str(), o.host.as_str()))
            .or_insert(0) += 1;
    }
    outcomes
        .iter()
        .map(|o| {
            if alias_counts.get(o.alias.as_str()).copied().unwrap_or(0) <= 1 {
                o.alias.clone()
            } else if alias_host_counts
                .get(&(o.alias.as_str(), o.host.as_str()))
                .copied()
                .unwrap_or(0)
                <= 1
            {
                format!("{} ({})", o.alias, o.host)
            } else {
                format!("{} ({} #{})", o.alias, o.host, o.host_id)
            }
        })
        .collect()
}

/// UTF-8 safe truncation by Unicode scalar count (never panics on multi-byte characters).
pub(crate) fn truncate_chars(s: &str, max_chars: usize) -> String {
    let mut chars = s.chars();
    let prefix: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{prefix}…")
    } else {
        prefix
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InventoryHostSummary {
    pub id: i64,
    pub alias: String,
    pub host: String,
    pub port: u16,
    pub username: String,
    pub env: String,
    pub group_name: String,
    pub protocol: String,
    /// True ONLY when an active verified live session exists (`status == "connected"`),
    /// never for unverified cold `on_demand_ssh` saved-host entries.
    pub connected: bool,
    /// True when a live desktop/pooled session handle exists (even if unprobed).
    pub has_session: bool,
    /// `Some(true)` = ready to run commands now; `Some(false)` = blocked/disconnected/auth_required; `None` = unverified.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub can_execute: Option<bool>,
    /// `"connected" | "disconnected" | "unverified" | "auth_required"`
    pub session_status: String,
    /// `"desktop_terminal" | "on_demand_ssh"`
    pub connection_mode: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub execution_blocker: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active_sid: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InventoryGroupSummary {
    pub name: String,
    pub authorized_count: usize,
    pub denied_count: usize,
    pub connected_count: usize,
    pub ready_count: usize,
    pub auth_required_count: usize,
    pub envs: Vec<String>,
    pub hosts: Vec<InventoryHostSummary>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InventoryKubeSummary {
    pub name: String,
    pub namespace: String,
    pub env: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InventoryDbSummary {
    pub id: String,
    pub name: String,
    pub db_type: String,
    pub env: String,
    pub read_only: bool,
    pub mcp_access: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InventoryInfraSummary {
    pub id: String,
    pub category: String,
    pub kind: String,
    pub name: String,
    pub endpoint: String,
    pub env: String,
    pub read_only: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SystemInventoryReport {
    pub caller: String,
    pub allowed_envs: Vec<String>,
    pub groups: Vec<InventoryGroupSummary>,
    pub total_authorized_hosts: usize,
    pub total_denied_hosts: usize,
    pub kube_contexts: Vec<InventoryKubeSummary>,
    pub denied_kube_count: usize,
    pub databases: Vec<InventoryDbSummary>,
    pub denied_db_count: usize,
    pub infra: Vec<InventoryInfraSummary>,
    pub denied_infra_count: usize,
    pub http_probes: Vec<serde_json::Value>,
    pub gaps: Vec<String>,
}

pub async fn collect_inventory<R: OpsRuntime>(
    store: &std::sync::Mutex<Store>,
    runtime: &R,
    auth: &CallerAuthContext,
    group_filter: Option<&str>,
    env_filter: Option<&str>,
) -> Result<SystemInventoryReport, String> {
    let active_sessions = runtime.list_detailed_sessions().await;
    let mut session_by_host: HashMap<i64, crate::mcp::McpSessionInfo> = HashMap::new();
    for s in active_sessions {
        if s.kind == "ssh" && s.host_id > 0 {
            session_by_host
                .entry(s.host_id)
                .and_modify(|cur| {
                    if s.health_rank() > cur.health_rank() {
                        *cur = s.clone();
                    }
                })
                .or_insert(s);
        }
    }

    let (hosts, db_rows, infra_rows, http_rows, s3_rows) = {
        let s = store.lock().map_err(|e| e.to_string())?;
        let hosts = s.host_list()?;
        let db_rows: Vec<_> = s
            .db_connection_list()
            .unwrap_or_default()
            .into_iter()
            .map(|c| {
                let info = crate::mcp::db::build_db_connection_info(&s, &c);
                (c, info)
            })
            .collect();
        let infra_rows = s.infra_connection_list(None).unwrap_or_default();
        let http_rows = s.http_saved_request_list().unwrap_or_default();
        let s3_rows = s.object_storage_list().unwrap_or_default();
        (hosts, db_rows, infra_rows, http_rows, s3_rows)
    };

    let group_q = group_filter.map(str::trim).filter(|s| !s.is_empty());
    let env_q = env_filter
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(CallerAuthContext::normalize_env);

    let mut by_group: BTreeMap<String, (Vec<InventoryHostSummary>, usize)> = BTreeMap::new();
    let mut total_auth_hosts = 0usize;
    let mut total_denied_hosts = 0usize;

    for h in hosts {
        let group_label = if h.group_name.trim().is_empty() {
            "未分组".to_string()
        } else {
            h.group_name.trim().to_string()
        };
        if let Some(gq) = group_q {
            let matches = group_label.eq_ignore_ascii_case(gq)
                || (gq.eq_ignore_ascii_case("ungrouped") && h.group_name.trim().is_empty());
            if !matches {
                continue;
            }
        }
        let norm_env = CallerAuthContext::normalize_env(&h.env);
        if let Some(eq) = env_q {
            if norm_env != eq {
                continue;
            }
        }
        let entry = by_group.entry(group_label.clone()).or_insert_with(|| (Vec::new(), 0));
        if auth.is_host_allowed(&h) {
            total_auth_hosts += 1;
            let sess = session_by_host.get(&h.id);
            let has_session = sess.is_some_and(|s| s.has_session);
            let connected = sess.is_some_and(|s| s.has_session && s.status == "connected");
            let can_execute = sess.and_then(|s| s.can_execute);
            let session_status = sess
                .map(|s| s.status.clone())
                .unwrap_or_else(|| "unverified".into());
            let connection_mode = sess
                .map(|s| s.connection_mode.clone())
                .unwrap_or_else(|| "on_demand_ssh".into());
            let execution_blocker = sess.and_then(|s| s.execution_blocker.clone());
            let active_sid = sess
                .filter(|s| s.has_session)
                .map(|s| s.sid.clone());
            entry.0.push(InventoryHostSummary {
                id: h.id,
                alias: h.alias,
                host: h.host,
                port: h.port,
                username: h.username,
                env: norm_env.into(),
                group_name: group_label,
                protocol: if h.protocol.is_empty() {
                    "ssh".into()
                } else {
                    h.protocol
                },
                connected,
                has_session,
                can_execute,
                session_status,
                connection_mode,
                execution_blocker,
                active_sid,
            });
        } else {
            total_denied_hosts += 1;
            entry.1 += 1;
        }
    }

    let groups: Vec<InventoryGroupSummary> = by_group
        .into_iter()
        .map(|(name, (hosts, denied_count))| {
            let connected_count = hosts.iter().filter(|h| h.connected).count();
            let ready_count = hosts.iter().filter(|h| h.can_execute == Some(true)).count();
            let auth_required_count = hosts
                .iter()
                .filter(|h| h.session_status == "auth_required")
                .count();
            let mut envs: Vec<String> = hosts.iter().map(|h| h.env.clone()).collect();
            envs.sort();
            envs.dedup();
            InventoryGroupSummary {
                name,
                authorized_count: hosts.len(),
                denied_count,
                connected_count,
                ready_count,
                auth_required_count,
                envs,
                hosts,
            }
        })
        .collect();

    let all_kube = runtime.list_kube_contexts().await;
    let mut kube_contexts = Vec::new();
    let mut denied_kube_count = 0usize;
    for k in all_kube {
        let norm_env = CallerAuthContext::normalize_env(&k.env);
        if let Some(eq) = env_q {
            if norm_env != eq {
                continue;
            }
        }
        if auth.is_kube_allowed(norm_env) {
            kube_contexts.push(InventoryKubeSummary {
                name: k.name,
                namespace: k.namespace,
                env: norm_env.into(),
                source: k.source,
            });
        } else {
            denied_kube_count += 1;
        }
    }

    let mut databases = Vec::new();
    let mut denied_db_count = 0usize;
    for (c, info) in db_rows {
        let norm_env = CallerAuthContext::normalize_env(&info.env);
        if let Some(eq) = env_q {
            if norm_env != eq {
                continue;
            }
        }
        if auth.is_db_allowed(norm_env, &info.mcp_access) {
            databases.push(InventoryDbSummary {
                id: c.id,
                name: c.name,
                db_type: c.db_type,
                env: norm_env.into(),
                read_only: c.read_only,
                mcp_access: info.mcp_access,
            });
        } else {
            denied_db_count += 1;
        }
    }

    let mut infra = Vec::new();
    let mut denied_infra_count = 0usize;
    for c in infra_rows {
        let norm_env = CallerAuthContext::normalize_env(&c.env_tag);
        if let Some(eq) = env_q {
            if norm_env != eq {
                continue;
            }
        }
        if auth.is_infra_allowed(norm_env) {
            infra.push(InventoryInfraSummary {
                id: c.id,
                category: c.category,
                kind: c.kind,
                name: c.name,
                endpoint: c.endpoint,
                env: norm_env.into(),
                read_only: c.read_only,
            });
        } else {
            denied_infra_count += 1;
        }
    }
    for s3 in s3_rows {
        let norm_env = CallerAuthContext::normalize_env(&s3.env_tag);
        if let Some(eq) = env_q {
            if norm_env != eq {
                continue;
            }
        }
        if auth.is_infra_allowed(norm_env) {
            infra.push(InventoryInfraSummary {
                id: s3.id,
                category: "storage".into(),
                kind: s3.provider,
                name: s3.name,
                endpoint: s3.endpoint,
                env: norm_env.into(),
                read_only: true,
            });
        } else {
            denied_infra_count += 1;
        }
    }

    let mut http_probes = Vec::new();
    for req in http_rows {
        let norm_env = CallerAuthContext::normalize_env(&req.env_tag);
        if let Some(eq) = env_q {
            if norm_env != eq {
                continue;
            }
        }
        if auth.is_infra_allowed(norm_env) {
            http_probes.push(serde_json::json!({
                "id": req.id,
                "name": req.name,
                "groupName": req.group_name,
                "method": req.method,
                "url": req.url,
                "env": norm_env,
            }));
        } else {
            denied_infra_count += 1;
        }
    }

    let mut gaps = Vec::new();
    if total_denied_hosts > 0 {
        gaps.push(format!(
            "有 {total_denied_hosts} 台主机因所属环境不在当前允许策略（{:?}）内被隐藏。",
            auth.allowed_envs
        ));
    }
    if denied_kube_count > 0 {
        gaps.push(format!(
            "有 {denied_kube_count} 个 Kubernetes 集群因环境权限限制未列出。"
        ));
    }
    if denied_db_count > 0 {
        gaps.push(format!(
            "有 {denied_db_count} 个数据库连接因禁止 AI 访问或环境权限受限未列出。"
        ));
    } else if databases.is_empty() {
        gaps.push(
            "当前未配置任何数据库连接（可在 Conch「数据库」工作台添加只读连接并开启 MCP 只读访问）。"
                .into(),
        );
    }
    if denied_infra_count > 0 {
        gaps.push(format!(
            "有 {denied_infra_count} 个基础设施连接因环境权限限制未列出。"
        ));
    } else if infra.is_empty() {
        gaps.push(
            "当前未配置可观测/MQ/存储/注册中心连接（可在 Conch「基础设施中心」添加；主机容器与系统日志可直接通过 conch_search_logs 自动发现）。"
                .into(),
        );
    }
    let auth_blocked_hosts: usize = groups.iter().map(|g| g.auth_required_count).sum();
    if auth_blocked_hosts > 0 {
        gaps.push(format!(
            "有 {auth_blocked_hosts} 台主机因系统凭据/钥匙串未授权暂时无法执行命令（详见各主机 executionBlocker）。"
        ));
    }

    Ok(SystemInventoryReport {
        caller: auth.caller.as_str().into(),
        allowed_envs: auth.allowed_envs.clone(),
        groups,
        total_authorized_hosts: total_auth_hosts,
        total_denied_hosts,
        kube_contexts,
        denied_kube_count,
        databases,
        denied_db_count,
        infra,
        denied_infra_count,
        http_probes,
        gaps,
    })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostTriageFinding {
    pub severity: String,
    pub category: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostTriageMetrics {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hostname: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub load_1m: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cpu_cores: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mem_used_pct: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_disk_pct: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_disk_mount: Option<String>,
    pub failed_services: Vec<String>,
    pub docker_total: usize,
    pub docker_unhealthy: Vec<String>,
    pub oom_events: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostTriageNode {
    pub host_id: i64,
    pub alias: String,
    pub host: String,
    pub env: String,
    pub group_name: String,
    /// `"critical" | "warning" | "healthy" | "unreachable"`
    pub status: String,
    pub severity_score: u32,
    pub duration_ms: u64,
    pub metrics: HostTriageMetrics,
    pub findings: Vec<HostTriageFinding>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GroupTriageSummary {
    pub total: usize,
    pub healthy: usize,
    pub warning: usize,
    pub critical: usize,
    pub unreachable: usize,
    pub denied: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GroupTriageReport {
    pub scope_label: String,
    pub elapsed_ms: u64,
    pub summary: GroupTriageSummary,
    pub nodes: Vec<HostTriageNode>,
    pub common_patterns: Vec<String>,
    pub denied: Vec<DeniedTarget>,
    pub unresolved: Vec<String>,
    pub truncated_count: usize,
    pub gaps: Vec<String>,
}

pub(crate) fn split_probe_sections(raw: &str) -> HashMap<String, Vec<String>> {
    let mut map: HashMap<String, Vec<String>> = HashMap::new();
    let mut current: Option<String> = None;
    for line in raw.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("@@").and_then(|s| s.strip_suffix("@@")) {
            if !rest.is_empty() && rest.chars().all(|c| c.is_ascii_uppercase() || c == '_') {
                current = Some(rest.to_string());
                map.entry(rest.to_string()).or_default();
                continue;
            }
        }
        if let Some(key) = &current {
            if !trimmed.is_empty() {
                map.entry(key.clone()).or_default().push(trimmed.to_string());
            }
        }
    }
    map
}

pub fn parse_triage_probe(outcome: &HostExecOutcome) -> HostTriageNode {
    if let Some(err) = &outcome.error {
        return HostTriageNode {
            host_id: outcome.host_id,
            alias: outcome.alias.clone(),
            host: outcome.host.clone(),
            env: outcome.env.clone(),
            group_name: outcome.group_name.clone(),
            status: "unreachable".into(),
            severity_score: 95,
            duration_ms: outcome.duration_ms,
            metrics: HostTriageMetrics {
                hostname: None,
                load_1m: None,
                cpu_cores: None,
                mem_used_pct: None,
                max_disk_pct: None,
                max_disk_mount: None,
                failed_services: vec![],
                docker_total: 0,
                docker_unhealthy: vec![],
                oom_events: vec![],
            },
            findings: vec![HostTriageFinding {
                severity: "critical".into(),
                category: "connectivity".into(),
                message: format!("SSH 连接或巡检失败：{err}"),
            }],
            error: Some(err.clone()),
        };
    }

    let sec = split_probe_sections(&outcome.output);
    let hostname = sec.get("HOST").and_then(|v| v.first()).cloned();
    let cpu_cores = sec
        .get("CORES")
        .and_then(|v| v.first())
        .and_then(|s| s.parse::<u32>().ok())
        .filter(|&c| c > 0);

    let load_1m = sec.get("LOAD").and_then(|v| v.first()).and_then(|line| {
        if let Some(idx) = line.find("load average:") {
            line[idx + 13..]
                .split(|c: char| c == ',' || c.is_whitespace())
                .find(|s| !s.is_empty())
                .and_then(|s| s.parse::<f64>().ok())
        } else if let Some(idx) = line.find("load averages:") {
            line[idx + 14..]
                .split_whitespace()
                .next()
                .and_then(|s| s.parse::<f64>().ok())
        } else {
            line.split_whitespace()
                .next()
                .and_then(|s| s.parse::<f64>().ok())
        }
    });

    let mem_used_pct = sec.get("MEM").and_then(|v| v.first()).and_then(|line| {
        let mut parts = line.split_whitespace();
        let total = parts.next()?.parse::<f64>().ok()?;
        let used = parts.next()?.parse::<f64>().ok()?;
        if total > 0.0 {
            Some(((used / total) * 100.0).round().clamp(0.0, 100.0) as u8)
        } else {
            None
        }
    });

    let mut max_disk_pct: Option<u8> = None;
    let mut max_disk_mount: Option<String> = None;
    if let Some(lines) = sec.get("DISK") {
        for line in lines {
            let mut parts = line.splitn(2, ' ');
            let pct_raw = parts.next().unwrap_or("").trim_end_matches('%');
            let mount = parts.next().unwrap_or("").trim();
            if let Ok(pct) = pct_raw.parse::<u8>() {
                if max_disk_pct.is_none_or(|cur| pct > cur) {
                    max_disk_pct = Some(pct);
                    max_disk_mount = Some(mount.to_string());
                }
            }
        }
    }

    let failed_services: Vec<String> = sec
        .get("SYSTEMD")
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|line| {
            let clean = line.trim_start_matches('●').trim();
            clean.split_whitespace().next().map(str::to_string)
        })
        .filter(|s| s.contains('.'))
        .collect();

    let docker_lines = sec.get("DOCKER").cloned().unwrap_or_default();
    let docker_errors = sec.get("DOCKER_ERR").cloned().unwrap_or_default();
    let docker_total = docker_lines.len();
    let mut docker_unhealthy = Vec::new();
    for line in &docker_lines {
        let parts: Vec<&str> = line.split('\t').collect();
        if parts.len() >= 2 {
            let cname = parts[0].trim();
            let status = parts[1].trim();
            let low = status.to_ascii_lowercase();
            if low.starts_with("exited")
                || low.starts_with("restarting")
                || low.starts_with("dead")
                || low.contains("unhealthy")
            {
                docker_unhealthy.push(format!("{cname} ({status})"));
            }
        }
    }

    let oom_events = sec.get("OOM").cloned().unwrap_or_default();

    let mut findings = Vec::new();
    let mut score = 0u32;

    if let Some(pct) = max_disk_pct {
        let mount = max_disk_mount.as_deref().unwrap_or("/");
        if pct >= 90 {
            score += 45;
            findings.push(HostTriageFinding {
                severity: "critical".into(),
                category: "disk".into(),
                message: format!("磁盘 {mount} 使用率达 {pct}%"),
            });
        } else if pct >= 80 {
            score += 20;
            findings.push(HostTriageFinding {
                severity: "warning".into(),
                category: "disk".into(),
                message: format!("磁盘 {mount} 使用率偏高（{pct}%）"),
            });
        }
    }

    if let Some(pct) = mem_used_pct {
        if pct >= 92 {
            score += 40;
            findings.push(HostTriageFinding {
                severity: "critical".into(),
                category: "memory".into(),
                message: format!("内存使用率达 {pct}%"),
            });
        } else if pct >= 82 {
            score += 18;
            findings.push(HostTriageFinding {
                severity: "warning".into(),
                category: "memory".into(),
                message: format!("内存使用率偏高（{pct}%）"),
            });
        }
    }

    if let (Some(l1), Some(cores)) = (load_1m, cpu_cores) {
        let ratio = l1 / f64::from(cores);
        if ratio >= 2.0 {
            score += 35;
            findings.push(HostTriageFinding {
                severity: "critical".into(),
                category: "cpu".into(),
                message: format!("1分钟负载 {l1:.2}（{cores} 核，负载比 {ratio:.2}）"),
            });
        } else if ratio >= 1.2 {
            score += 15;
            findings.push(HostTriageFinding {
                severity: "warning".into(),
                category: "cpu".into(),
                message: format!("1分钟负载偏高 {l1:.2}（{cores} 核）"),
            });
        }
    }

    if !failed_services.is_empty() {
        score += 30;
        findings.push(HostTriageFinding {
            severity: "critical".into(),
            category: "systemd".into(),
            message: format!(
                "{} 个 systemd 服务异常：{}",
                failed_services.len(),
                failed_services.iter().take(5).cloned().collect::<Vec<_>>().join(", ")
            ),
        });
    }

    if !docker_unhealthy.is_empty() {
        score += 35;
        findings.push(HostTriageFinding {
            severity: "critical".into(),
            category: "docker".into(),
            message: format!(
                "{} 个容器异常：{}",
                docker_unhealthy.len(),
                docker_unhealthy.iter().take(5).cloned().collect::<Vec<_>>().join(", ")
            ),
        });
    } else if !docker_errors.is_empty() {
        score += 15;
        findings.push(HostTriageFinding {
            severity: "warning".into(),
            category: "docker".into(),
            message: format!(
                "Docker 检查失败（可能缺少权限或 daemon 未运行）：{}",
                truncate_chars(&docker_errors.join(" "), 160)
            ),
        });
    }

    if !oom_events.is_empty() {
        score += 35;
        findings.push(HostTriageFinding {
            severity: "critical".into(),
            category: "kernel".into(),
            message: format!("检测到 {} 条内核 OOM / I/O 报错", oom_events.len()),
        });
    }

    let status = if findings.iter().any(|f| f.severity == "critical") {
        "critical"
    } else if findings.iter().any(|f| f.severity == "warning") {
        "warning"
    } else {
        "healthy"
    };

    HostTriageNode {
        host_id: outcome.host_id,
        alias: outcome.alias.clone(),
        host: outcome.host.clone(),
        env: outcome.env.clone(),
        group_name: outcome.group_name.clone(),
        status: status.into(),
        severity_score: score.min(100),
        duration_ms: outcome.duration_ms,
        metrics: HostTriageMetrics {
            hostname,
            load_1m,
            cpu_cores,
            mem_used_pct,
            max_disk_pct,
            max_disk_mount,
            failed_services,
            docker_total,
            docker_unhealthy,
            oom_events,
        },
        findings,
        error: None,
    }
}

pub async fn run_group_triage<R: OpsRuntime>(
    store: &std::sync::Mutex<Store>,
    runtime: &R,
    auth: &CallerAuthContext,
    filter: &HostTargetFilter,
    timeout_secs: u64,
    cancel: CancellationToken,
) -> Result<GroupTriageReport, String> {
    let started = Instant::now();
    let hosts = {
        let s = store.lock().map_err(|e| e.to_string())?;
        s.host_list()?
    };
    let resolved = resolve_host_targets(&hosts, auth, filter);
    let scope_label = if let Some(g) = filter.group.as_deref().filter(|s| !s.trim().is_empty()) {
        format!("分组「{}」", g.trim())
    } else if let Some(e) = filter.env.as_deref().filter(|s| !s.trim().is_empty()) {
        format!("环境「{}」", e.trim().to_uppercase())
    } else if !filter.host_ids.is_empty() || !filter.host_aliases.is_empty() {
        format!("指定 {} 台主机", resolved.authorized.len())
    } else {
        "全部已授权主机".into()
    };

    let outcomes = run_parallel_readonly(
        runtime,
        &resolved.authorized,
        TRIAGE_PROBE_CMD,
        timeout_secs.clamp(8, 60),
        DEFAULT_CONCURRENCY,
        cancel,
    )
    .await;

    let mut nodes: Vec<HostTriageNode> = outcomes.iter().map(parse_triage_probe).collect();
    nodes.sort_by(|a, b| {
        b.severity_score
            .cmp(&a.severity_score)
            .then_with(|| a.alias.cmp(&b.alias))
    });

    let healthy = nodes.iter().filter(|n| n.status == "healthy").count();
    let warning = nodes.iter().filter(|n| n.status == "warning").count();
    let critical = nodes.iter().filter(|n| n.status == "critical").count();
    let unreachable = nodes.iter().filter(|n| n.status == "unreachable").count();

    let mut common_patterns = Vec::new();
    let disk_hot = nodes
        .iter()
        .filter(|n| n.metrics.max_disk_pct.is_some_and(|p| p >= 80))
        .count();
    let docker_bad = nodes
        .iter()
        .filter(|n| !n.metrics.docker_unhealthy.is_empty())
        .count();
    let mem_hot = nodes
        .iter()
        .filter(|n| n.metrics.mem_used_pct.is_some_and(|p| p >= 82))
        .count();
    if disk_hot > 0 {
        common_patterns.push(format!("{disk_hot} 台主机磁盘使用率 ≥ 80%"));
    }
    if mem_hot > 0 {
        common_patterns.push(format!("{mem_hot} 台主机内存使用率 ≥ 82%"));
    }
    if docker_bad > 0 {
        common_patterns.push(format!("{docker_bad} 台主机存在异常/退出的 Docker 容器"));
    }
    if unreachable > 0 {
        common_patterns.push(format!("{unreachable} 台主机无法连接或采集超时"));
    }

    let mut gaps = Vec::new();
    if !resolved.denied.is_empty() {
        gaps.push(format!(
            "{} 台匹配主机因权限策略被跳过（详见 denied 字段）。",
            resolved.denied.len()
        ));
    }
    if !resolved.unresolved.is_empty() {
        gaps.push(format!(
            "以下目标未在已保存主机列表中找到：{}",
            resolved.unresolved.join(", ")
        ));
    }
    if resolved.truncated_count > 0 {
        gaps.push(format!(
            "本次巡检达到单次上限，另有 {} 台主机未执行。",
            resolved.truncated_count
        ));
    }
    if nodes.is_empty() && resolved.denied.is_empty() {
        gaps.push("未找到符合条件的可巡检 SSH 主机。".into());
    }

    runtime.record_audit(
        &scope_label,
        "ops:group_triage",
        &format!(
            "ok={} warn={} crit={} unreach={} denied={}",
            healthy,
            warning,
            critical,
            unreachable,
            resolved.denied.len()
        ),
    );

    Ok(GroupTriageReport {
        scope_label,
        elapsed_ms: started.elapsed().as_millis() as u64,
        summary: GroupTriageSummary {
            total: nodes.len(),
            healthy,
            warning,
            critical,
            unreachable,
            denied: resolved.denied.len(),
        },
        nodes,
        common_patterns,
        denied: resolved.denied,
        unresolved: resolved.unresolved,
        truncated_count: resolved.truncated_count,
        gaps,
    })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OutputCluster {
    pub fingerprint: String,
    pub count: usize,
    pub is_outlier: bool,
    pub hosts: Vec<String>,
    pub sample_output: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GroupExecReadonlyReport {
    pub command: String,
    pub elapsed_ms: u64,
    pub total: usize,
    pub succeeded: usize,
    pub failed: usize,
    pub clusters: Vec<OutputCluster>,
    pub results: Vec<HostExecOutcome>,
    pub denied: Vec<DeniedTarget>,
    pub unresolved: Vec<String>,
    pub truncated_count: usize,
}

fn normalize_output_for_cluster(raw: &str) -> String {
    raw.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .take(30)
        .collect::<Vec<_>>()
        .join("\n")
}

pub async fn run_group_exec_readonly<R: OpsRuntime>(
    store: &std::sync::Mutex<Store>,
    runtime: &R,
    auth: &CallerAuthContext,
    filter: &HostTargetFilter,
    command: &str,
    timeout_secs: u64,
    cancel: CancellationToken,
) -> Result<GroupExecReadonlyReport, String> {
    let cmd = command.trim();
    if cmd.is_empty() {
        return Err("缺少必需参数 command".into());
    }
    if agent_policy::is_sensitive_command(cmd) {
        return Err("命令涉及敏感凭据或受保护路径，已拒绝多机只读执行。".into());
    }
    if !agent_policy::is_session_readonly_inspect(cmd) {
        return Err(
            "命令不在 Conch 只读白名单内（conch_group_exec_readonly 仅允许安全的只读排查命令）。"
                .into(),
        );
    }

    let started = Instant::now();
    let (hosts, host_denials) = {
        let s = store.lock().map_err(|e| e.to_string())?;
        let hosts = s.host_list()?;
        let mut denials = HashMap::new();
        for h in &hosts {
            if let Err(reason) = agent_policy::check_host_denial(&s, h.id, cmd) {
                denials.insert(h.id, reason);
            }
        }
        (hosts, denials)
    };

    let mut resolved = resolve_host_targets(&hosts, auth, filter);
    let mut runnable = Vec::new();
    for h in resolved.authorized {
        if let Some(reason) = host_denials.get(&h.id) {
            resolved.denied.push(DeniedTarget {
                asset_type: "host".into(),
                id: h.id.to_string(),
                label: h.alias,
                env: CallerAuthContext::normalize_env(&h.env).into(),
                reason: reason.clone(),
            });
        } else {
            runnable.push(h);
        }
    }

    let results = run_parallel_readonly(
        runtime,
        &runnable,
        cmd,
        timeout_secs.clamp(5, 60),
        DEFAULT_CONCURRENCY,
        cancel,
    )
    .await;

    let succeeded = results.iter().filter(|r| r.ok).count();
    let failed = results.len().saturating_sub(succeeded);

    // Cluster hosts by normalized output + exit status so anomalies jump out immediately.
    let host_keys = disambiguated_host_keys(&results);
    let mut groups: HashMap<String, (Vec<String>, String)> = HashMap::new();
    for (idx, r) in results.iter().enumerate() {
        let key = if let Some(err) = &r.error {
            format!("ERR:{err}")
        } else {
            format!(
                "EXIT:{:?}\n{}",
                r.exit_code,
                normalize_output_for_cluster(&r.output)
            )
        };
        let sample = if let Some(err) = &r.error {
            format!("[连接/执行失败] {err}")
        } else {
            let trimmed = r.output.trim();
            truncate_chars(trimmed, 1200)
        };
        let entry = groups.entry(key).or_insert_with(|| (Vec::new(), sample));
        entry.0.push(host_keys[idx].clone());
    }

    let max_group_size = groups.values().map(|(hs, _)| hs.len()).max().unwrap_or(0);
    let total_groups = groups.len();
    let mut clusters: Vec<OutputCluster> = groups
        .into_iter()
        .enumerate()
        .map(|(idx, (_k, (hosts, sample_output)))| {
            let count = hosts.len();
            let is_outlier = total_groups > 1 && count < max_group_size;
            OutputCluster {
                fingerprint: format!("cluster-{}", idx + 1),
                count,
                is_outlier,
                hosts,
                sample_output,
            }
        })
        .collect();
    // Put outliers first so the AI immediately focuses on deviating hosts.
    clusters.sort_by(|a, b| {
        b.is_outlier
            .cmp(&a.is_outlier)
            .then_with(|| a.count.cmp(&b.count))
    });

    runtime.record_audit(
        &format!("group({} hosts)", runnable.len()),
        &format!("ops:group_exec_readonly: {cmd}"),
        &format!("ok={succeeded} fail={failed} clusters={}", clusters.len()),
    );

    Ok(GroupExecReadonlyReport {
        command: cmd.to_string(),
        elapsed_ms: started.elapsed().as_millis() as u64,
        total: results.len(),
        succeeded,
        failed,
        clusters,
        results,
        denied: resolved.denied,
        unresolved: resolved.unresolved,
        truncated_count: resolved.truncated_count,
    })
}
