//! Host discovery parsing, server-side POSIX scan script construction, and time/SID helpers.

use super::types::{MAX_DISPLAY_LIMIT, MAX_MOUNTED_LOG_FILES_PER_HOST};
use super::super::{
    log_intelligence::DOCKER_LOG_CONTEXT_AWK,
    runner::OpsRuntime,
};
use crate::{
    agent_policy,
    agent_tools::{
        docker_name, format_docker_time_flag, quote, DockerTimeExpr, DOCKER_LOG_FILTER_AWK,
    },
    store::{Host, Store},
};
use chrono::{DateTime, Duration as ChronoDuration, FixedOffset, NaiveDateTime, Offset, TimeZone, Utc};
use std::collections::HashMap;

// ── Host Discovery Parsing ───────────────────────────────────────────────────

#[derive(Debug, Clone)]
pub(super) struct DiscoveredContainer {
    pub(super) name: String,
    pub(super) image: String,
    pub(super) state: String,
    pub(super) status: String,
    pub(super) created_at: Option<String>,
    pub(super) started_at: Option<String>,
    pub(super) finished_at: Option<String>,
    pub(super) mounts: Vec<(String, String)>,
}

#[derive(Debug, Clone, Default)]
pub(super) struct HostDiscovery {
    pub(super) now_utc: Option<DateTime<Utc>>,
    pub(super) local_offset_secs: i32,
    pub(super) docker_error: Option<String>,
    pub(super) docker_available: bool,
    pub(super) containers: Vec<DiscoveredContainer>,
    pub(super) systemd_units: Vec<String>,
}

pub(super) const HOST_DISCOVERY_SCRIPT: &str = r#"printf '__CONCH_NOW__\t%s\t%s\t%s\n' "$(date -u +%s)" "$(date -u +%Y-%m-%dT%H:%M:%SZ)" "$(date +%Y-%m-%dT%H:%M:%S%z)"
echo '__CONCH_DOCKER_BEGIN__'
if command -v docker >/dev/null 2>&1; then
  docker ps -a --no-trunc --format '{{.ID}}	{{.Names}}	{{.Image}}	{{.State}}	{{.Status}}	{{.CreatedAt}}' 2>&1
else
  echo '__CONCH_NO_DOCKER__'
fi
echo '__CONCH_DOCKER_END__'
echo '__CONCH_INSPECT_BEGIN__'
if command -v docker >/dev/null 2>&1; then
  cids=$(docker ps -aq 2>/dev/null | head -n 40)
  if [ -n "$cids" ]; then
    printf '%s\n' "$cids" | xargs docker inspect --format '{{.Name}}	{{.Created}}	{{.State.StartedAt}}	{{.State.FinishedAt}}	{{range .Mounts}}{{.Source}}=>{{.Destination}}|{{end}}' 2>/dev/null || true
  fi
fi
echo '__CONCH_INSPECT_END__'
echo '__CONCH_SYSTEMD_BEGIN__'
if command -v systemctl >/dev/null 2>&1; then
  systemctl list-units --type=service --state=running,failed --no-pager --no-legend 2>/dev/null | head -n 50 || true
fi
echo '__CONCH_SYSTEMD_END__'"#;

fn parse_tz_offset_secs(local_iso: &str) -> i32 {
    // Expect suffix like +0800 or -0500 or +08:00
    let trimmed = local_iso.trim();
    let bytes = trimmed.as_bytes();
    if bytes.len() >= 5 {
        let tail5 = &trimmed[trimmed.len() - 5..];
        let b = tail5.as_bytes();
        if (b[0] == b'+' || b[0] == b'-') && b[1..].iter().all(|c| c.is_ascii_digit()) {
            let sign = if b[0] == b'-' { -1 } else { 1 };
            let hh: i32 = tail5[1..3].parse().unwrap_or(0);
            let mm: i32 = tail5[3..5].parse().unwrap_or(0);
            return sign * (hh * 3600 + mm * 60);
        }
    }
    0
}

fn is_os_noise_systemd_unit(unit: &str) -> bool {
    let lower = unit.to_ascii_lowercase();
    let prefixes = [
        "systemd-",
        "dbus",
        "getty@",
        "serial-getty@",
        "user@",
        "cron",
        "crond",
        "ssh",
        "sshd",
        "snapd",
        "polkit",
        "rsyslog",
        "syslog",
        "networkmanager",
        "networkd",
        "ufw",
        "firewalld",
        "containerd",
        "docker",
        "chrony",
        "ntp",
        "multipathd",
        "irqbalance",
        "auditd",
        "unattended-upgrades",
        "accounts-daemon",
        "acpid",
        "atd",
        "avahi",
        "bluetooth",
        "cups",
        "modemmanager",
        "udisks",
        "upower",
        "wpa_supplicant",
        "cloud-",
        "qemu-guest",
        "vgauth",
        "vmtoolsd",
        "aliyun",
        "aegis",
    ];
    prefixes.iter().any(|p| lower.starts_with(p))
}

pub(super) fn classify_database_instance(image: &str, name: &str) -> Option<&'static str> {
    let hay = format!("{} {}", image.to_ascii_lowercase(), name.to_ascii_lowercase());
    // Skip metric exporters (e.g. mysql-exporter, mongodb-exporter) — they are monitoring sidecars, not DB instances.
    if hay.contains("exporter") {
        return None;
    }
    if hay.contains("mysql") || hay.contains("mariadb") {
        Some("MySQL/MariaDB")
    } else if hay.contains("mongo") {
        Some("MongoDB")
    } else if hay.contains("postgres") {
        Some("PostgreSQL")
    } else if hay.contains("clickhouse") {
        Some("ClickHouse")
    } else if hay.contains("elasticsearch") || hay.contains("opensearch") {
        Some("Elasticsearch")
    } else if hay.contains("redis") && !hay.contains("sentinel") {
        Some("Redis")
    } else {
        None
    }
}

pub(super) fn is_permission_error_text(msg: &str) -> bool {
    let lower = msg.to_ascii_lowercase();
    lower.contains("permission denied")
        || lower.contains("insufficient permissions")
        || lower.contains("operation not permitted")
        || lower.contains("eacces")
        || msg.contains("权限不足")
}

pub(super) fn is_timeout_error_text(msg: &str) -> bool {
    let lower = msg.to_ascii_lowercase();
    lower.contains("timed out") || lower.contains("timeout") || msg.contains("超时")
}

struct ContainerInspectInfo {
    created: Option<String>,
    started: Option<String>,
    finished: Option<String>,
    mounts: Vec<(String, String)>,
}

pub(super) fn parse_host_discovery(raw: &str) -> HostDiscovery {
    let mut out = HostDiscovery::default();
    let mut section = "";
    let mut inspect_map: HashMap<String, ContainerInspectInfo> = HashMap::new();

    for line in raw.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("__CONCH_NOW__\t") {
            let cols: Vec<&str> = rest.split('\t').collect();
            if let Some(epoch) = cols.first().and_then(|s| s.parse::<i64>().ok()) {
                out.now_utc = DateTime::from_timestamp(epoch, 0);
            }
            if let Some(local_iso) = cols.get(2) {
                out.local_offset_secs = parse_tz_offset_secs(local_iso);
            }
            continue;
        }
        match trimmed {
            "__CONCH_DOCKER_BEGIN__" => {
                section = "docker";
                out.docker_available = true;
                continue;
            }
            "__CONCH_DOCKER_END__" | "__CONCH_INSPECT_END__" | "__CONCH_SYSTEMD_END__" => {
                section = "";
                continue;
            }
            "__CONCH_INSPECT_BEGIN__" => {
                section = "inspect";
                continue;
            }
            "__CONCH_SYSTEMD_BEGIN__" => {
                section = "systemd";
                continue;
            }
            _ => {}
        }

        match section {
            "docker" => {
                if trimmed == "__CONCH_NO_DOCKER__" {
                    out.docker_available = false;
                    continue;
                }
                if trimmed.is_empty() {
                    continue;
                }
                let cols: Vec<&str> = line.split('\t').collect();
                if cols.len() >= 5 {
                    let name = cols[1].trim().trim_start_matches('/').to_string();
                    let image = cols[2].trim().to_string();
                    let state = cols[3].trim().to_ascii_lowercase();
                    let status = cols[4].trim().to_string();
                    let created = cols
                        .get(5)
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty());
                    if !name.is_empty() && docker_name(&name, "container").is_ok() {
                        out.containers.push(DiscoveredContainer {
                            name,
                            image,
                            state,
                            status,
                            created_at: created,
                            started_at: None,
                            finished_at: None,
                            mounts: Vec::new(),
                        });
                    }
                } else if out.docker_error.is_none()
                    && (trimmed.starts_with("Error")
                        || trimmed.contains("Cannot connect to the Docker daemon")
                        || is_permission_error_text(trimmed))
                {
                    out.docker_error = Some(trimmed.to_string());
                }
            }
            "inspect" => {
                if trimmed.is_empty() {
                    continue;
                }
                let cols: Vec<&str> = line.split('\t').collect();
                if cols.len() >= 4 {
                    let name = cols[0].trim().trim_start_matches('/').to_string();
                    let created = clean_docker_ts(cols[1]);
                    let started = clean_docker_ts(cols[2]);
                    let finished = clean_docker_ts(cols[3]);
                    let mut mounts = Vec::new();
                    if let Some(mraw) = cols.get(4) {
                        for pair in mraw.split('|') {
                            if let Some((src, dst)) = pair.split_once("=>") {
                                let s = src.trim();
                                let d = dst.trim();
                                if !s.is_empty() && !d.is_empty() {
                                    mounts.push((s.to_string(), d.to_string()));
                                }
                            }
                        }
                    }
                    inspect_map.insert(
                        name,
                        ContainerInspectInfo {
                            created,
                            started,
                            finished,
                            mounts,
                        },
                    );
                }
            }
            "systemd" => {
                if trimmed.is_empty() {
                    continue;
                }
                let unit = trimmed
                    .trim_start_matches('●')
                    .split_whitespace()
                    .next()
                    .unwrap_or("");
                if unit.ends_with(".service")
                    && unit.len() <= 128
                    && unit
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_' | b'@'))
                    && !is_os_noise_systemd_unit(unit)
                {
                    out.systemd_units.push(unit.to_string());
                }
            }
            _ => {}
        }
    }

    for c in &mut out.containers {
        if let Some(info) = inspect_map.remove(&c.name) {
            if info.created.is_some() {
                c.created_at = info.created;
            }
            c.started_at = info.started;
            c.finished_at = info.finished;
            c.mounts = info.mounts;
        }
    }
    out
}

fn clean_docker_ts(raw: &str) -> Option<String> {
    let t = raw.trim();
    if t.is_empty() || t.starts_with("0001-01-01") {
        None
    } else {
        Some(t.to_string())
    }
}

/// Parse an RFC3339 or server-local ISO time expression into `DateTime<Utc>` for window coverage checks.
pub(super) fn resolve_time_expr_utc(
    expr: &DockerTimeExpr,
    now_utc: DateTime<Utc>,
    local_offset_secs: i32,
) -> Option<DateTime<Utc>> {
    let offset = FixedOffset::east_opt(local_offset_secs).unwrap_or_else(|| Utc.fix());
    let local_now = now_utc.with_timezone(&offset);
    match expr {
        DockerTimeExpr::TodayTime(hms) => {
            let s = format!("{}T{hms}", local_now.format("%Y-%m-%d"));
            NaiveDateTime::parse_from_str(&s, "%Y-%m-%dT%H:%M:%S")
                .ok()
                .and_then(|ndt| offset.from_local_datetime(&ndt).single())
                .map(|dt| dt.with_timezone(&Utc))
        }
        DockerTimeExpr::YesterdayTime(hms) => {
            let yday = local_now - ChronoDuration::days(1);
            let s = format!("{}T{hms}", yday.format("%Y-%m-%d"));
            NaiveDateTime::parse_from_str(&s, "%Y-%m-%dT%H:%M:%S")
                .ok()
                .and_then(|ndt| offset.from_local_datetime(&ndt).single())
                .map(|dt| dt.with_timezone(&Utc))
        }
        DockerTimeExpr::Literal(lit) => {
            if let Ok(dt) = DateTime::parse_from_rfc3339(lit) {
                return Some(dt.with_timezone(&Utc));
            }
            if let Ok(epoch) = lit.parse::<i64>() {
                return DateTime::from_timestamp(epoch, 0);
            }
            if lit.len() <= 8 {
                let (d, u) = lit.split_at(lit.len().saturating_sub(1));
                if let Ok(n) = d.parse::<i64>() {
                    let delta = match u {
                        "s" => Some(ChronoDuration::seconds(n)),
                        "m" => Some(ChronoDuration::minutes(n)),
                        "h" => Some(ChronoDuration::hours(n)),
                        _ => None,
                    };
                    if let Some(dur) = delta {
                        return Some(now_utc - dur);
                    }
                }
            }
            // Naive YYYY-MM-DDTHH:MM[:SS] interpreted in server local timezone
            let fmt = if lit.len() == 16 {
                "%Y-%m-%dT%H:%M"
            } else {
                "%Y-%m-%dT%H:%M:%S"
            };
            NaiveDateTime::parse_from_str(lit, fmt)
                .ok()
                .and_then(|ndt| offset.from_local_datetime(&ndt).single())
                .map(|dt| dt.with_timezone(&Utc))
        }
    }
}

pub(super) fn parse_rfc3339_utc(raw: Option<&str>) -> Option<DateTime<Utc>> {
    let s = raw?.trim();
    if let Ok(dt) = DateTime::parse_from_rfc3339(s) {
        return Some(dt.with_timezone(&Utc));
    }
    // Docker inspect timestamps sometimes have 9 fractional digits or +0800 without colon
    if let Ok(dt) = DateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S %z %Z") {
        return Some(dt.with_timezone(&Utc));
    }
    None
}

pub(super) fn is_safe_mounted_log_path(src: &str, dst: &str) -> bool {
    let s = src.trim();
    if !s.starts_with('/') || s.len() > 240 || s.contains("..") {
        return false;
    }
    if !s
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b"/_.-+".contains(&b))
    {
        return false;
    }
    if agent_policy::is_sensitive_path(s) {
        return false;
    }
    let sl = s.to_ascii_lowercase();
    let dl = dst.to_ascii_lowercase();
    let looks_like_log = dl.contains("log")
        || sl.contains("/log")
        || sl.contains("/logs")
        || sl.ends_with(".log");
    let blocked_prefixes = [
        "/etc",
        "/root",
        "/proc",
        "/sys",
        "/dev",
        "/boot",
        "/var/run",
        "/run",
        "/usr",
        "/bin",
        "/sbin",
        "/lib",
    ];
    looks_like_log && !blocked_prefixes.iter().any(|p| sl == *p || sl.starts_with(&format!("{p}/")))
}

fn format_journalctl_time(expr: &DockerTimeExpr) -> String {
    match expr {
        DockerTimeExpr::Literal(lit) => {
            if lit.ends_with('s') || lit.ends_with('m') || lit.ends_with('h') {
                quote(&format!("-{lit}"))
            } else {
                let normalized = lit.replace('T', " ");
                quote(normalized.trim_end_matches('Z'))
            }
        }
        DockerTimeExpr::TodayTime(hms) => format!("\"$(date +%Y-%m-%d) {hms}\""),
        DockerTimeExpr::YesterdayTime(hms) => format!(
            "\"$(date -d yesterday +%Y-%m-%d 2>/dev/null || date -v-1d +%Y-%m-%d) {hms}\""
        ),
    }
}

#[derive(Debug, Clone)]
pub(super) struct ScanPlan {
    pub(super) since_expr: DockerTimeExpr,
    pub(super) until_expr: Option<DockerTimeExpr>,
    pub(super) query: Vec<String>,
    pub(super) exclude: Vec<String>,
    pub(super) include_any: bool,
    pub(super) case_insensitive: bool,
    pub(super) per_source_limit: usize,
    pub(super) service_filters: Vec<String>,
    pub(super) include_systemd: bool,
    pub(super) include_mounted_logs: bool,
    pub(super) include_stacktrace: bool,
    pub(super) context_before: usize,
    pub(super) context_after: usize,
    pub(super) per_host_timeout_secs: u64,
}

/// Build a single-channel POSIX read-only scan script for all selected sources on a host.
pub(super) fn build_host_scan_script(
    containers: &[&DiscoveredContainer],
    systemd_units: &[&String],
    mounted_log_roots: &[String],
    plan: &ScanPlan,
) -> String {
    let mut lines = Vec::new();
    lines.push(format!("export CONCH_INC_N={}", plan.query.len()));
    lines.push(format!("export CONCH_EXC_N={}", plan.exclude.len()));
    lines.push(format!(
        "export CONCH_INC_ANY={}",
        if plan.include_any { 1 } else { 0 }
    ));
    lines.push(format!(
        "export CONCH_CI={}",
        if plan.case_insensitive { 1 } else { 0 }
    ));
    lines.push(format!(
        "export CONCH_TAIL={}",
        plan.per_source_limit.clamp(1, MAX_DISPLAY_LIMIT)
    ));
    for (idx, term) in plan.query.iter().enumerate() {
        lines.push(format!("export CONCH_INC_{idx}={}", quote(term)));
    }
    for (idx, term) in plan.exclude.iter().enumerate() {
        lines.push(format!("export CONCH_EXC_{idx}={}", quote(term)));
    }
    let want_rich_awk =
        plan.include_stacktrace || plan.context_before > 0 || plan.context_after > 0;
    if want_rich_awk {
        lines.push(format!(
            "export CONCH_CTX_B={}",
            plan.context_before.min(30)
        ));
        lines.push(format!("export CONCH_CTX_A={}", plan.context_after.min(50)));
        lines.push(format!(
            "export CONCH_STACK={}",
            if plan.include_stacktrace { 1 } else { 0 }
        ));
    }
    let awk_quoted = if want_rich_awk {
        quote(DOCKER_LOG_CONTEXT_AWK)
    } else {
        quote(DOCKER_LOG_FILTER_AWK)
    };
    let per_src_timeout = (plan.per_host_timeout_secs / 2).clamp(6, 15);
    // Probe positional `timeout` support once so a single multi-GB noisy container cannot starve
    // all remaining containers on the same host (works across GNU coreutils, modern BusyBox, and
    // hosts without `timeout`).
    lines.push("conch_has_timeout=0; command -v timeout >/dev/null 2>&1 && timeout 1 true >/dev/null 2>&1 && conch_has_timeout=1".into());

    let since_docker = format_docker_time_flag("--since", &plan.since_expr);
    let until_docker = plan
        .until_expr
        .as_ref()
        .map(|u| format!(" {}", format_docker_time_flag("--until", u)))
        .unwrap_or_default();

    for c in containers {
        let qname = quote(&c.name);
        lines.push(format!(
            "printf '__CONCH_SRC_BEGIN__\\tdocker\\t%s\\t%s\\n' {} {}",
            qname,
            quote(&c.state)
        ));
        // Critical: NO `--tail` when `--since` is provided so ALL lines in [since, until] are scanned!
        lines.push(format!(
            "if [ \"$conch_has_timeout\" -eq 1 ]; then ( timeout {per_src_timeout} docker logs {since_docker}{until_docker} --timestamps {qname} 2>&1; rc=$?; [ \"$rc\" -eq 124 ] && printf '__CONCH_TIMEOUT__\\t扫描超时，结果不完整（单容器日志扫描超过 {per_src_timeout}s）\\n' ) | awk {awk_quoted}; else docker logs {since_docker}{until_docker} --timestamps {qname} 2>&1 | awk {awk_quoted}; fi"
        ));
        lines.push("echo '__CONCH_SRC_END__'".into());
    }

    if !systemd_units.is_empty() {
        let since_j = format_journalctl_time(&plan.since_expr);
        let until_j = plan
            .until_expr
            .as_ref()
            .map(|u| format!(" --until {}", format_journalctl_time(u)))
            .unwrap_or_default();
        for unit in systemd_units {
            let qu = quote(unit);
            lines.push(format!(
                "printf '__CONCH_SRC_BEGIN__\\tsystemd\\t%s\\trunning\\n' {qu}"
            ));
            lines.push(format!(
                "if [ \"$conch_has_timeout\" -eq 1 ]; then ( timeout {per_src_timeout} journalctl -u {qu} --since {since_j}{until_j} --no-pager -o short-iso 2>&1; rc=$?; [ \"$rc\" -eq 124 ] && printf '__CONCH_TIMEOUT__\\t扫描超时，结果不完整（单服务日志扫描超过 {per_src_timeout}s）\\n' ) | awk {awk_quoted}; else journalctl -u {qu} --since {since_j}{until_j} --no-pager -o short-iso 2>&1 | awk {awk_quoted}; fi"
            ));
            lines.push("echo '__CONCH_SRC_END__'".into());
        }
    }

    if !mounted_log_roots.is_empty() {
        // Safely discover up to MAX_MOUNTED_LOG_FILES_PER_HOST regular non-symlink .log files
        // under mounted log roots and scan them read-only with the exact same awk counter.
        let roots_joined: Vec<String> = mounted_log_roots.iter().map(|r| quote(r)).collect();
        lines.push(format!(
            "conch_files=$(for root in {}; do if [ -f \"$root\" ] && [ ! -L \"$root\" ]; then printf '%s\\n' \"$root\"; elif [ -d \"$root\" ]; then find \"$root\" -maxdepth 2 -type f \\( -name '*.log' -o -name '*.log.*' \\) ! -name '*.zip' ! -name '*.key' ! -name '*.pem' ! -name '.env*' 2>/dev/null; fi; done | head -n {})",
            roots_joined.join(" "),
            MAX_MOUNTED_LOG_FILES_PER_HOST
        ));
        lines.push(format!(
            "printf '%s\\n' \"$conch_files\" | while IFS= read -r lf; do [ -z \"$lf\" ] && continue; [ -L \"$lf\" ] && continue; printf '__CONCH_SRC_BEGIN__\\tfile\\t%s\\tmounted\\n' \"$lf\"; if [ ! -r \"$lf\" ]; then printf '__CONCH_LOG_META__\\t0\\t0\\t0\\t\\t\\t0\\t\\t\\n__CONCH_DOCKER_ERR__\\tPermission denied: %s\\n' \"$lf\"; else case \"$lf\" in *.gz) if command -v gzip >/dev/null 2>&1; then gzip -dc \"$lf\" 2>/dev/null | tail -c 20971520 | awk {awk_quoted} 2>&1; else printf '__CONCH_LOG_META__\\t0\\t0\\t0\\t\\t\\t0\\t\\t\\n__CONCH_DOCKER_ERR__\\tgzip unavailable for %s\\n' \"$lf\"; fi ;; *) sz=$(wc -c < \"$lf\" 2>/dev/null || echo 0); if [ \"$sz\" -gt 52428800 ] 2>/dev/null; then tail -c 52428800 \"$lf\" | tail -n +2 | awk {awk_quoted} 2>&1; else awk {awk_quoted} < \"$lf\" 2>&1; fi ;; esac; fi; echo '__CONCH_SRC_END__'; done"
        ));
    }

    lines.join("\n")
}

#[derive(Debug)]
pub(super) struct ScannedSourceRaw {
    pub(super) source_type: String,
    pub(super) name: String,
    pub(super) state: String,
    pub(super) body: String,
}

pub(super) fn split_scanned_sources(raw: &str) -> Vec<ScannedSourceRaw> {
    let mut out = Vec::new();
    let mut cur: Option<(String, String, String, Vec<&str>)> = None;
    for line in raw.lines() {
        if let Some(rest) = line.strip_prefix("__CONCH_SRC_BEGIN__\t") {
            if let Some((st, nm, state, buf)) = cur.take() {
                out.push(ScannedSourceRaw {
                    source_type: st,
                    name: nm,
                    state,
                    body: buf.join("\n"),
                });
            }
            let cols: Vec<&str> = rest.split('\t').collect();
            let st = cols.first().copied().unwrap_or("docker").to_string();
            let nm = cols.get(1).copied().unwrap_or("unknown").to_string();
            let state = cols.get(2).copied().unwrap_or("").to_string();
            cur = Some((st, nm, state, Vec::new()));
            continue;
        }
        if line.trim() == "__CONCH_SRC_END__" {
            if let Some((st, nm, state, buf)) = cur.take() {
                out.push(ScannedSourceRaw {
                    source_type: st,
                    name: nm,
                    state,
                    body: buf.join("\n"),
                });
            }
            continue;
        }
        if let Some((_, _, _, ref mut buf)) = cur {
            buf.push(line);
        }
    }
    if let Some((st, nm, state, buf)) = cur.take() {
        out.push(ScannedSourceRaw {
            source_type: st,
            name: nm,
            state,
            body: buf.join("\n"),
        });
    }
    out
}

pub(super) fn format_line_count(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (idx, ch) in s.chars().rev().enumerate() {
        if idx > 0 && idx % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out.chars().rev().collect()
}

pub(super) fn container_matches_filter(name: &str, image: &str, filters: &[String]) -> bool {
    if filters.is_empty() {
        return true;
    }
    let nl = name.to_ascii_lowercase();
    let il = image.to_ascii_lowercase();
    filters.iter().any(|f| {
        let fl = f.trim().to_ascii_lowercase();
        !fl.is_empty() && (nl.contains(&fl) || il.contains(&fl))
    })
}

pub(super) fn resolve_group_from_sid<R: OpsRuntime>(
    store: &Store,
    runtime: &R,
    sid: &str,
) -> Result<(Host, Option<String>), String> {
    let trimmed = sid.trim();
    if trimmed.eq_ignore_ascii_case("local") {
        return Err("sid=local 为本机终端，不属于远端主机分组；请传入远端主机 sid 或显式指定 group。".into());
    }
    let hosts = store.host_list()?;
    // 1. Direct `host:<id>`
    if let Some(id) = trimmed
        .strip_prefix("host:")
        .and_then(|s| s.trim().parse::<i64>().ok())
    {
        let h = hosts
            .into_iter()
            .find(|h| h.id == id)
            .ok_or_else(|| format!("未找到主机 ID {id}"))?;
        let grp = (!h.group_name.trim().is_empty()).then(|| h.group_name.clone());
        return Ok((h, grp));
    }
    // 2. Active desktop/MCP session lookup
    let active = runtime.list_active_sessions();
    if let Some(sess) = active.iter().find(|s| s.sid == trimmed && s.host_id > 0) {
        if let Some(h) = hosts.iter().find(|h| h.id == sess.host_id).cloned() {
            let grp = (!h.group_name.trim().is_empty()).then(|| h.group_name.clone());
            return Ok((h, grp));
        }
    }
    // 3. Exact alias or host IP match
    let matched: Vec<Host> = hosts
        .into_iter()
        .filter(|h| {
            h.alias.eq_ignore_ascii_case(trimmed)
                || h.host.eq_ignore_ascii_case(trimmed)
                || format!("{}@{}", h.username, h.host).eq_ignore_ascii_case(trimmed)
        })
        .collect();
    match matched.as_slice() {
        [_] => {
            let Some(h) = matched.into_iter().next() else {
                return Err(format!("未找到与 sid「{trimmed}」对应的已保存主机。"));
            };
            let grp = (!h.group_name.trim().is_empty()).then(|| h.group_name.clone());
            Ok((h, grp))
        }
        [] => Err(format!("未找到与 sid「{trimmed}」对应的已保存主机。")),
        many => {
            let n = many.len();
            let cands: Vec<String> = matched
                .iter()
                .take(6)
                .map(|h| format!("host:{} ({} / {})", h.id, h.alias, h.host))
                .collect();
            Err(format!(
                "sid「{trimmed}」匹配到 {n} 台主机，请改用精确 host:<id> 或 group：{}",
                cands.join("、")
            ))
        }
    }
}
