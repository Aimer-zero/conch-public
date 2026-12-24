//! Zero-dependency 5-field Cron expression parser + wake catch-up evaluator.

use chrono::{DateTime, Datelike, Local, LocalResult, NaiveDate, NaiveDateTime, TimeZone, Timelike};

/// Minimum accepted Unix timestamp for one-shot (`"once"`) schedules: 2020-01-01T00:00:00Z.
pub const MIN_ONCE_UNIX_SECS: i64 = 1_577_836_800;
/// Maximum accepted Unix timestamp for one-shot (`"once"`) schedules: 2200-01-01T00:00:00Z
/// (guards against accidental millisecond timestamps).
const MAX_ONCE_UNIX_SECS: i64 = 7_258_118_400;

#[derive(Debug, Clone)]
pub struct CronExpr {
    minutes: [bool; 60],
    hours: [bool; 24],
    doms: [bool; 32],
    months: [bool; 13],
    dows: [bool; 7],
    dom_star: bool,
    dow_star: bool,
}

fn parse_token(raw: &str, aliases: Option<&[(&str, usize)]>) -> Option<usize> {
    let t = raw.trim();
    if let Ok(n) = t.parse::<usize>() {
        return Some(n);
    }
    if let Some(map) = aliases {
        let upper = t.to_ascii_uppercase();
        for (name, val) in map {
            if upper == *name {
                return Some(*val);
            }
        }
    }
    None
}

const MONTH_ALIASES: &[(&str, usize)] = &[
    ("JAN", 1), ("FEB", 2), ("MAR", 3), ("APR", 4),
    ("MAY", 5), ("JUN", 6), ("JUL", 7), ("AUG", 8),
    ("SEP", 9), ("OCT", 10), ("NOV", 11), ("DEC", 12),
];

const DOW_ALIASES: &[(&str, usize)] = &[
    ("SUN", 0), ("MON", 1), ("TUE", 2), ("WED", 3),
    ("THU", 4), ("FRI", 5), ("SAT", 6),
];

pub fn expand_cron_macro(expr: &str) -> &str {
    let trimmed = expr.trim();
    if trimmed.eq_ignore_ascii_case("@hourly") {
        "0 * * * *"
    } else if trimmed.eq_ignore_ascii_case("@daily") || trimmed.eq_ignore_ascii_case("@midnight") {
        "0 0 * * *"
    } else if trimmed.eq_ignore_ascii_case("@weekly") {
        "0 0 * * 0"
    } else if trimmed.eq_ignore_ascii_case("@monthly") {
        "0 0 1 * *"
    } else if trimmed.eq_ignore_ascii_case("@yearly") || trimmed.eq_ignore_ascii_case("@annually") {
        "0 0 1 1 *"
    } else {
        trimmed
    }
}

fn parse_field(
    field: &str,
    min: usize,
    max: usize,
    map_seven_to_zero: bool,
    aliases: Option<&[(&str, usize)]>,
) -> Result<Vec<usize>, String> {
    let f = field.trim();
    if f.is_empty() {
        return Err("Cron 字段为空".into());
    }
    let mut out = Vec::new();
    for part in f.split(',') {
        let part = part.trim();
        let (range_part, step) = match part.split_once('/') {
            Some((lhs, rhs)) => {
                let s: usize = rhs
                    .trim()
                    .parse()
                    .map_err(|_| format!("Cron 步长无效：{part}"))?;
                if s == 0 {
                    return Err(format!("Cron 步长不能为 0：{part}"));
                }
                (lhs.trim(), s)
            }
            None => (part, 1usize),
        };
        let (start, end) = if range_part == "*" {
            (min, max)
        } else if let Some((a, b)) = range_part.split_once('-') {
            let sa = parse_token(a, aliases).ok_or_else(|| format!("Cron 范围无效：{part}"))?;
            let sb = parse_token(b, aliases).ok_or_else(|| format!("Cron 范围无效：{part}"))?;
            (sa, sb)
        } else {
            let v = parse_token(range_part, aliases)
                .ok_or_else(|| format!("Cron 数值无效：{part}"))?;
            if part.contains('/') {
                (v, max)
            } else {
                (v, v)
            }
        };
        let upper_bound = if map_seven_to_zero { max.max(7) } else { max };
        if start < min || end > upper_bound || start > end {
            return Err(format!("Cron 数值越界：{part}（允许 {min}..={upper_bound}）"));
        }
        let mut cur = start;
        while cur <= end {
            let normalized = if map_seven_to_zero && cur == 7 { 0 } else { cur };
            out.push(normalized);
            match cur.checked_add(step) {
                Some(next) => cur = next,
                None => break,
            }
        }
    }
    if out.is_empty() {
        return Err(format!("Cron 字段未匹配任何值：{field}"));
    }
    Ok(out)
}

pub fn parse_cron(expr: &str) -> Result<CronExpr, String> {
    let expanded = expand_cron_macro(expr);
    let parts: Vec<&str> = expanded.split_whitespace().collect();
    if parts.len() != 5 {
        return Err("Cron 表达式须为 5 段（分 时 日 月 周），例如 30 9 * * 1-5，或使用 @daily / @hourly".into());
    }
    let mut minutes = [false; 60];
    let mut hours = [false; 24];
    let mut doms = [false; 32];
    let mut months = [false; 13];
    let mut dows = [false; 7];

    for v in parse_field(parts[0], 0, 59, false, None)? {
        minutes[v] = true;
    }
    for v in parse_field(parts[1], 0, 23, false, None)? {
        hours[v] = true;
    }
    for v in parse_field(parts[2], 1, 31, false, None)? {
        doms[v] = true;
    }
    for v in parse_field(parts[3], 1, 12, false, Some(MONTH_ALIASES))? {
        months[v] = true;
    }
    for v in parse_field(parts[4], 0, 6, true, Some(DOW_ALIASES))? {
        dows[v] = true;
    }

    Ok(CronExpr {
        minutes,
        hours,
        doms,
        months,
        dows,
        dom_star: parts[2].trim() == "*",
        dow_star: parts[4].trim() == "*",
    })
}

impl CronExpr {
    fn matches_date(&self, date: NaiveDate) -> bool {
        let month = date.month() as usize;
        if !self.months[month] {
            return false;
        }
        let dom = date.day() as usize;
        let dow = date.weekday().num_days_from_sunday() as usize;
        match (self.dom_star, self.dow_star) {
            (true, true) => true,
            (false, true) => self.doms[dom],
            (true, false) => self.dows[dow],
            (false, false) => self.doms[dom] || self.dows[dow],
        }
    }

    fn matches_local_dt<Tz: TimeZone>(&self, dt: &chrono::DateTime<Tz>) -> bool {
        self.matches_date(dt.date_naive())
            && self.hours[dt.hour() as usize]
            && self.minutes[dt.minute() as usize]
    }

    /// Find the next local-time firing timestamp strictly after `after_unix_secs`.
    /// Searches up to 8 years ahead (handling leap-year Feb 29 schedules including
    /// century boundaries) and handles DST fall-back ambiguous instants cleanly.
    pub fn next_after(&self, after_unix_secs: i64) -> Option<i64> {
        self.next_after_in_tz(&Local, after_unix_secs)
    }

    pub(crate) fn next_after_in_tz<Tz: TimeZone>(
        &self,
        tz: &Tz,
        after_unix_secs: i64,
    ) -> Option<i64> {
        let start_ts = after_unix_secs - after_unix_secs.rem_euclid(60) + 60;

        // First scan the next 3 hours minute-by-minute in strict UTC order.
        // This guarantees exact chronological ordering across any DST fall-back fold
        // (including midnight folds and 30m/1h/2h shifts) with zero 60-minute blackout
        // and naturally skips nonexistent spring-forward gap minutes.
        const NEAR_WINDOW_MINS: i64 = 180;
        for step in 0..NEAR_WINDOW_MINS {
            let ts = start_ts + step * 60;
            if let Some(dt) = tz.timestamp_opt(ts, 0).single() {
                if self.matches_local_dt(&dt) {
                    return Some(ts);
                }
            }
        }

        // Fast calendar jump beyond the 3-hour window (up to 8 years for Feb 29 across century gaps).
        let resume_ts = start_ts + NEAR_WINDOW_MINS * 60;
        let resume_dt = tz.timestamp_opt(resume_ts, 0).single()?;
        let max_date = NaiveDate::from_ymd_opt(resume_dt.year() + 8, 12, 31)?;
        let mut date = resume_dt.date_naive();
        let mut hour = resume_dt.hour();
        let mut minute = resume_dt.minute();

        // Bound total loop iterations while supporting up to 8 calendar years of date search.
        for _ in 0..4096 {
            if date > max_date {
                return None;
            }
            let month = date.month() as usize;
            if !self.months[month] {
                let (ny, nm) = if month == 12 {
                    (date.year() + 1, 1)
                } else {
                    (date.year(), date.month() + 1)
                };
                date = NaiveDate::from_ymd_opt(ny, nm, 1)?;
                hour = 0;
                minute = 0;
                continue;
            }
            if !self.matches_date(date) {
                date = date.succ_opt()?;
                hour = 0;
                minute = 0;
                continue;
            }
            let mut found_hm = None;
            for h in hour..24 {
                if !self.hours[h as usize] {
                    continue;
                }
                let m_start = if h == hour { minute } else { 0 };
                for m in m_start..60 {
                    if self.minutes[m as usize] {
                        found_hm = Some((h, m));
                        break;
                    }
                }
                if found_hm.is_some() {
                    break;
                }
            }
            if let Some((h, m)) = found_hm {
                if let Some(naive_dt) = date.and_hms_opt(h, m, 0) {
                    let candidate = match tz.from_local_datetime(&naive_dt) {
                        LocalResult::Single(dt) => {
                            let ts = dt.timestamp();
                            (ts > after_unix_secs).then_some(ts)
                        }
                        LocalResult::Ambiguous(earliest, latest) => {
                            let e = earliest.timestamp();
                            let l = latest.timestamp();
                            if e > after_unix_secs {
                                Some(e)
                            } else if l > after_unix_secs {
                                Some(l)
                            } else {
                                None
                            }
                        }
                        LocalResult::None => None,
                    };
                    if let Some(ts) = candidate {
                        return Some(ts);
                    }
                }
                // DST spring-forward gap or already-elapsed instant: step by 1 minute.
                if m + 1 < 60 {
                    hour = h;
                    minute = m + 1;
                } else if h + 1 < 24 {
                    hour = h + 1;
                    minute = 0;
                } else {
                    date = date.succ_opt()?;
                    hour = 0;
                    minute = 0;
                }
                continue;
            }
            date = date.succ_opt()?;
            hour = 0;
            minute = 0;
        }
        None
    }
}

/// Parse a one-shot (`"once"`) schedule expression into Unix seconds using timezone `tz`.
/// Accepts:
/// - Positive Unix timestamp in seconds (`> 1_577_836_800`, year 2020..2200)
/// - Local ISO-like datetime: `"YYYY-MM-DDTHH:MM"`, `"YYYY-MM-DD HH:MM"`,
///   `"YYYY-MM-DDTHH:MM:SS"`, or `"YYYY-MM-DD HH:MM:SS"`
/// - RFC3339 datetime with explicit offset or `Z` (e.g. `"2026-12-01T09:30:00+08:00"`)
pub(crate) fn parse_once_timestamp_in_tz<Tz: TimeZone>(tz: &Tz, expr: &str) -> Result<i64, String> {
    let s = expr.trim();
    if s.is_empty() {
        return Err("单次执行时间不能为空（支持 YYYY-MM-DDTHH:MM 或 Unix 秒级时间戳）".into());
    }
    let ts = if let Ok(raw_ts) = s.parse::<i64>() {
        raw_ts
    } else if let Ok(dt) = DateTime::parse_from_rfc3339(s) {
        dt.timestamp()
    } else {
        let parsed_naive = [
            "%Y-%m-%dT%H:%M",
            "%Y-%m-%d %H:%M",
            "%Y-%m-%dT%H:%M:%S",
            "%Y-%m-%d %H:%M:%S",
        ]
        .iter()
        .find_map(|fmt| NaiveDateTime::parse_from_str(s, fmt).ok())
        .ok_or_else(|| {
            "单次执行时间格式无效（支持 YYYY-MM-DDTHH:MM、YYYY-MM-DD HH:MM 或 Unix 秒级时间戳）"
                .to_string()
        })?;
        match tz.from_local_datetime(&parsed_naive) {
            LocalResult::Single(dt) => dt.timestamp(),
            LocalResult::Ambiguous(earliest, _) => earliest.timestamp(),
            LocalResult::None => {
                return Err("指定的本地时间位于夏令时跳变空洞中，请选择其他时间".into());
            }
        }
    };
    if ts <= MIN_ONCE_UNIX_SECS || ts > MAX_ONCE_UNIX_SECS {
        return Err("单次执行时间无效（须晚于 2020-01-01 且使用秒级时间戳）".into());
    }
    Ok(ts)
}

/// Parse a one-shot (`"once"`) schedule expression into Unix seconds in the local timezone.
pub fn parse_once_timestamp(expr: &str) -> Result<i64, String> {
    parse_once_timestamp_in_tz(&Local, expr)
}

/// Format a Unix timestamp (seconds) as a normalized local ISO datetime string
/// (`YYYY-MM-DDTHH:MM` or `YYYY-MM-DDTHH:MM:SS` if seconds are non-zero).
pub fn format_once_local_iso(unix_secs: i64) -> String {
    match Local.timestamp_opt(unix_secs, 0).single() {
        Some(dt) if dt.second() == 0 => dt.format("%Y-%m-%dT%H:%M").to_string(),
        Some(dt) => dt.format("%Y-%m-%dT%H:%M:%S").to_string(),
        None => unix_secs.to_string(),
    }
}

pub fn validate_schedule(kind: &str, expr: &str) -> Result<(), String> {
    match kind {
        "cron" => {
            parse_cron(expr)?;
            Ok(())
        }
        "interval" => {
            let secs: i64 = expr
                .trim()
                .parse()
                .map_err(|_| "间隔任务须为整数秒（如 300 表示每 5 分钟）")?;
            if !(60..=86_400 * 30).contains(&secs) {
                return Err("间隔时间须在 60 秒至 30 天之间".into());
            }
            Ok(())
        }
        "once" => {
            parse_once_timestamp(expr)?;
            Ok(())
        }
        _ => Err("调度类型仅支持 cron、interval 或 once".into()),
    }
}

pub fn compute_next_run(kind: &str, expr: &str, from_unix_secs: i64) -> Result<i64, String> {
    match kind {
        "cron" => parse_cron(expr)?
            .next_after(from_unix_secs)
            .ok_or_else(|| "无法在未来 8 年内找到下一次触发时间".into()),
        "interval" => {
            validate_schedule(kind, expr)?;
            let secs: i64 = expr.trim().parse().map_err(|_| "间隔秒数无效")?;
            Ok(from_unix_secs + secs)
        }
        "once" => {
            let ts = parse_once_timestamp(expr)?;
            if ts <= from_unix_secs {
                return Err("单次执行时间必须晚于当前时间".into());
            }
            Ok(ts)
        }
        _ => Err("不支持的调度类型".into()),
    }
}

pub fn compute_next_runs(
    kind: &str,
    expr: &str,
    from_unix_secs: i64,
    count: usize,
) -> Result<Vec<i64>, String> {
    let n = count.clamp(1, 20);
    match kind {
        "cron" => {
            let parsed = parse_cron(expr)?;
            let mut out = Vec::with_capacity(n);
            let mut cursor = from_unix_secs;
            for _ in 0..n {
                match parsed.next_after(cursor) {
                    Some(ts) => {
                        out.push(ts);
                        cursor = ts;
                    }
                    None => break,
                }
            }
            if out.is_empty() {
                return Err("无法在未来 8 年内找到下一次触发时间".into());
            }
            Ok(out)
        }
        "interval" => {
            validate_schedule(kind, expr)?;
            let secs: i64 = expr.trim().parse().map_err(|_| "间隔秒数无效")?;
            let mut out = Vec::with_capacity(n);
            for i in 1..=(n as i64) {
                out.push(from_unix_secs + secs * i);
            }
            Ok(out)
        }
        "once" => {
            let ts = parse_once_timestamp(expr)?;
            if ts <= from_unix_secs {
                return Err("单次执行时间已过，请选择未来的日期与时间".into());
            }
            Ok(vec![ts])
        }
        _ => Err("不支持的调度类型".into()),
    }
}

pub fn local_timezone_label() -> String {
    let offset_secs = Local::now().offset().local_minus_utc();
    if offset_secs == 0 {
        return "UTC".to_string();
    }
    let sign = if offset_secs > 0 { '+' } else { '-' };
    let abs = offset_secs.unsigned_abs();
    let hours = abs / 3600;
    let mins = (abs % 3600) / 60;
    if mins == 0 {
        format!("UTC{sign}{hours}")
    } else {
        format!("UTC{sign}{hours}:{mins:02}")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DueDecision {
    NotDue,
    Expired,
    Run {
        trigger_kind: &'static str,
        next_run_at: i64,
    },
    /// One-shot (`"once"`) job is due: fire once and immediately auto-disable (`enabled = false, next_run_at = None`).
    RunOnce {
        trigger_kind: &'static str,
    },
    SkipMissed {
        next_run_at: i64,
    },
}

/// Evaluate whether a job is due at `now_secs`.
/// Coalesces missed runs during sleep/shutdown into AT MOST ONE `wake_catchup` execution.
/// One-shot (`"once"`) jobs emit `RunOnce` (or `Expired` when missed with `catch_up_on_wake = false`)
/// so the tick loop auto-disables them and never loops.
pub fn evaluate_due(
    enabled: bool,
    schedule_kind: &str,
    schedule_expr: &str,
    catch_up_on_wake: bool,
    expires_at: Option<i64>,
    next_run_at: Option<i64>,
    now_secs: i64,
) -> Result<DueDecision, String> {
    if !enabled {
        return Ok(DueDecision::NotDue);
    }
    if let Some(exp) = expires_at {
        if now_secs >= exp {
            return Ok(DueDecision::Expired);
        }
    }
    let Some(due_at) = next_run_at else {
        return Ok(DueDecision::NotDue);
    };
    if now_secs < due_at {
        return Ok(DueDecision::NotDue);
    }
    let late_secs = now_secs - due_at;
    if schedule_kind.trim() == "once" {
        parse_once_timestamp(schedule_expr)?;
        if late_secs > 120 {
            if catch_up_on_wake {
                return Ok(DueDecision::RunOnce {
                    trigger_kind: "wake_catchup",
                });
            }
            return Ok(DueDecision::Expired);
        }
        return Ok(DueDecision::RunOnce {
            trigger_kind: "schedule",
        });
    }
    let next = compute_next_run(schedule_kind, schedule_expr, now_secs)?;
    // More than 120s past scheduled timestamp indicates wake-from-sleep or app reopen.
    if late_secs > 120 {
        if catch_up_on_wake {
            Ok(DueDecision::Run {
                trigger_kind: "wake_catchup",
                next_run_at: next,
            })
        } else {
            Ok(DueDecision::SkipMissed { next_run_at: next })
        }
    } else {
        Ok(DueDecision::Run {
            trigger_kind: "schedule",
            next_run_at: next,
        })
    }
}
