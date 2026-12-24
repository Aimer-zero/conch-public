//! Hardened pure-Rust SCP + POSIX exec fallback engine for SSH hosts where the SFTP
//! subsystem is disabled, unavailable, or explicitly overridden (`file_transfer_mode = "scp"`).
//!
//! Security & compatibility invariants:
//! - Every remote path and sudo username is strictly validated (rejecting `\0`) and quoted
//!   with `crate::shell_integration::shell_quote`.
//! - SCP `C<mode> <size> <basename>` filenames reject `/`, `\`, `\r`, `\n`, `\0`, `.`, `..`, and `""`.
//! - Honors sudo file account switching (`sudo -n -H -u <user> -- ...`) matching SFTP behavior.
//! - Real streaming `scp -f` / `scp -t` over `russh::Channel::into_stream()` with 64 KiB chunks,
//!   bandwidth limiter, cancellation, atomic temp-file publish, and automatic bounded `cat`
//!   fallback for ultra-minimal embedded boxes lacking an `scp` binary.

use super::{bounded, child_path, valid_user, RemoteEntry};
use crate::shell_integration::shell_quote;
use crate::transfer_queue::BandwidthLimiter;
use chrono::{Datelike, FixedOffset, NaiveDate, NaiveDateTime, NaiveTime, TimeZone, Utc};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio_util::sync::CancellationToken;

const CHUNK_SIZE: usize = 64 * 1024;
const MAX_EXEC_STDOUT_BYTES: usize = 16 * 1024 * 1024;
const MAX_EXEC_STDERR_BYTES: usize = 64 * 1024;
const MAX_SCP_HEADER_LINE: usize = 8192;
const NO_SCP_SENTINEL: &str = "__CONCH_NO_SCP__";
const ENOENT_SENTINEL: &str = "__CONCH_ENOENT__";
const CAT_OK_SENTINEL: &str = "__CONCH_CAT_OK__";

static SCP_TMP_SEQ: AtomicU64 = AtomicU64::new(1);

/// Detailed remote directory entry parsed from `LC_ALL=C ls -la`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScpEntry {
    pub name: String,
    pub kind: &'static str,
    pub permissions: u32,
    pub owner: String,
    pub group: String,
    pub size: Option<u64>,
    pub modified: Option<u32>,
    pub link_target: Option<String>,
}

/// Detailed remote lstat result retrieved over POSIX exec.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemoteStat {
    pub kind: &'static str,
    pub size: u64,
    pub modified: Option<u32>,
    pub permissions: Option<u32>,
    pub uid: Option<u32>,
    pub gid: Option<u32>,
}

impl RemoteStat {
    pub fn is_dir(&self) -> bool {
        self.kind == "directory"
    }
    pub fn is_file(&self) -> bool {
        self.kind == "file"
    }
}

/// Parsed SCP `C<mode> <size> <filename>` header.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ScpHeader {
    pub mode: u32,
    pub size: u64,
    pub name: String,
}

/// Single-byte SCP status acknowledgement (`\0`, `\x01` warning, `\x02` fatal).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ScpAck {
    Ok,
    Warning(String),
    Fatal(String),
}

#[derive(Debug)]
pub(crate) enum ScpWireError {
    NoScpBinary,
    Message(String),
}

/// Validate a remote path argument (reject empty or NUL bytes).
pub(crate) fn validate_remote_path(path: &str) -> Result<(), String> {
    if path.is_empty() || path.contains('\0') {
        return Err("远端路径不能为空或包含空字符".into());
    }
    Ok(())
}

/// Validate a single-segment filename used in SCP `C0644 <size> <name>` headers.
/// Strictly rejects `/`, `\`, `\r`, `\n`, `\0`, empty, `.`, and `..`.
pub(crate) fn validate_scp_basename(name: &str) -> Result<(), String> {
    if name.is_empty()
        || name == "."
        || name == ".."
        || name.contains(['/', '\\', '\r', '\n', '\0'])
    {
        return Err(format!("不安全的 SCP 文件名：{name:?}"));
    }
    Ok(())
}

/// Wrap a POSIX shell command with `sudo -n -H -u <user> -- sh -c <cmd>` when a file user is set.
pub(crate) fn wrap_shell_command(user: Option<&str>, script: &str) -> Result<String, String> {
    let Some(u) = user.filter(|u| !u.is_empty()) else {
        return Ok(script.to_string());
    };
    if !valid_user(u) {
        return Err("无效的文件账号".into());
    }
    Ok(format!(
        "sudo -n -H -u {} -- sh -c {}",
        shell_quote(u),
        shell_quote(script)
    ))
}

struct ExecOutput {
    stdout: Vec<u8>,
    stderr: Vec<u8>,
    code: Option<u32>,
}

async fn exec_capture(
    handle: &russh::client::Handle<crate::ssh::SshHandler>,
    cmd: &str,
    timeout_secs: u64,
    cancel: &CancellationToken,
) -> Result<ExecOutput, String> {
    let deadline = tokio::time::sleep(Duration::from_secs(timeout_secs));
    tokio::pin!(deadline);

    let mut ch = tokio::select! {
        biased;
        _ = cancel.cancelled() => return Err("操作已取消".into()),
        _ = &mut deadline => return Err("SCP 请求超时，请检查连接后重试".into()),
        res = handle.channel_open_session() => res.map_err(|e| format!("打开 SSH 通道失败：{e}"))?,
    };

    tokio::select! {
        biased;
        _ = cancel.cancelled() => Err("操作已取消".into()),
        _ = &mut deadline => Err("SCP 请求超时，请检查连接后重试".into()),
        res = async {
            ch.exec(true, cmd)
                .await
                .map_err(|e| format!("远端执行命令失败：{e}"))?;
            let mut stdout = Vec::new();
            let mut stderr = Vec::new();
            let mut code = None;
            while let Some(msg) = ch.wait().await {
                match msg {
                    russh::ChannelMsg::Data { data } => {
                        if stdout.len() + data.len() > MAX_EXEC_STDOUT_BYTES {
                            return Err("远端命令输出超过安全上限（16 MiB）".into());
                        }
                        stdout.extend_from_slice(&data);
                    }
                    russh::ChannelMsg::ExtendedData { data, .. } => {
                        if stderr.len() < MAX_EXEC_STDERR_BYTES {
                            let take = (MAX_EXEC_STDERR_BYTES - stderr.len()).min(data.len());
                            stderr.extend_from_slice(&data[..take]);
                        }
                    }
                    russh::ChannelMsg::ExitStatus { exit_status } => code = Some(exit_status),
                    russh::ChannelMsg::Close => break,
                    _ => {}
                }
            }
            Ok(ExecOutput { stdout, stderr, code })
        } => res,
    }
}

fn format_exec_error(action: &str, out: &ExecOutput) -> String {
    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let detail = if !stderr.is_empty() {
        stderr
    } else if !stdout.is_empty() {
        stdout
    } else {
        match out.code {
            Some(c) => format!("退出码 {c}"),
            None => "远端通道异常关闭".into(),
        }
    };
    format!("{action}：{detail}")
}

/// Resolve a remote path (`"."`, `"~"`, `"~/..."`, or any path) to its canonical absolute path.
pub async fn canonicalize(
    handle: &russh::client::Handle<crate::ssh::SshHandler>,
    path: &str,
    user: Option<&str>,
) -> Result<String, String> {
    validate_remote_path(path)?;
    let trimmed = path.trim();
    let script = if trimmed.is_empty() || trimmed == "." || trimmed == "~" {
        "{ cd -- \"$HOME\" 2>/dev/null || cd \"$HOME\"; } && pwd -P".to_string()
    } else if let Some(rest) = trimmed.strip_prefix("~/") {
        if rest.is_empty() {
            "{ cd -- \"$HOME\" 2>/dev/null || cd \"$HOME\"; } && pwd -P".to_string()
        } else {
            let q = shell_quote(rest);
            format!(
                "{{ cd -- \"$HOME\" 2>/dev/null || cd \"$HOME\"; }} && {{ cd -- {q} 2>/dev/null || cd {q}; }} && pwd -P"
            )
        }
    } else {
        let q = shell_quote(trimmed);
        format!("{{ cd -- {q} 2>/dev/null || cd {q}; }} && pwd -P")
    };
    let cmd = wrap_shell_command(user, &script)?;
    let out = exec_capture(handle, &cmd, 30, &CancellationToken::new()).await?;
    if out.code != Some(0) {
        return Err(format_exec_error("无法定位远端目录", &out));
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let resolved = text
        .lines()
        .rev()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("");
    if !resolved.starts_with('/') || resolved.contains('\0') {
        return Err(format!("远端返回了无效的目录路径：{resolved}"));
    }
    Ok(resolved.to_string())
}

/// Parse permission mode string from `ls -la` (e.g. `drwxr-xr-x`, `-rw-r--r--@`, `lrwxrwxrwx+`).
pub(crate) fn parse_ls_mode(mode_str: &str) -> Option<(&'static str, u32)> {
    let bytes = mode_str.as_bytes();
    if bytes.len() < 10 {
        return None;
    }
    let kind = match bytes[0] {
        b'd' => "directory",
        b'-' => "file",
        b'l' => "link",
        b'b' | b'c' | b'p' | b's' | b'D' => "other",
        _ => return None,
    };
    let mut mode = 0u32;
    // Owner
    match bytes[1] {
        b'r' => mode |= 0o400,
        b'-' => {}
        _ => return None,
    }
    match bytes[2] {
        b'w' => mode |= 0o200,
        b'-' => {}
        _ => return None,
    }
    match bytes[3] {
        b'x' => mode |= 0o100,
        b's' => mode |= 0o4100,
        b'S' => mode |= 0o4000,
        b'-' => {}
        _ => return None,
    }
    // Group
    match bytes[4] {
        b'r' => mode |= 0o040,
        b'-' => {}
        _ => return None,
    }
    match bytes[5] {
        b'w' => mode |= 0o020,
        b'-' => {}
        _ => return None,
    }
    match bytes[6] {
        b'x' => mode |= 0o010,
        b's' => mode |= 0o2010,
        b'S' => mode |= 0o2000,
        b'-' => {}
        _ => return None,
    }
    // Other
    match bytes[7] {
        b'r' => mode |= 0o004,
        b'-' => {}
        _ => return None,
    }
    match bytes[8] {
        b'w' => mode |= 0o002,
        b'-' => {}
        _ => return None,
    }
    match bytes[9] {
        b'x' => mode |= 0o001,
        b't' => mode |= 0o1001,
        b'T' => mode |= 0o1000,
        b'-' => {}
        _ => return None,
    }
    Some((kind, mode))
}

fn next_token(line: &str, start: usize) -> Option<(&str, usize)> {
    let bytes = line.as_bytes();
    let mut i = start;
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    if i >= bytes.len() {
        return None;
    }
    let tok_start = i;
    while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    Some((&line[tok_start..i], i))
}

fn month_number(tok: &str) -> Option<u32> {
    match tok {
        "Jan" => Some(1),
        "Feb" => Some(2),
        "Mar" => Some(3),
        "Apr" => Some(4),
        "May" => Some(5),
        "Jun" => Some(6),
        "Jul" => Some(7),
        "Aug" => Some(8),
        "Sep" => Some(9),
        "Oct" => Some(10),
        "Nov" => Some(11),
        "Dec" => Some(12),
        _ => None,
    }
}

fn parse_hms(s: &str) -> Option<NaiveTime> {
    // Strip optional fractional seconds (e.g. "09:26:53.123456789")
    let base = s.split('.').next()?;
    let mut parts = base.split(':');
    let h: u32 = parts.next()?.parse().ok()?;
    let m: u32 = parts.next()?.parse().ok()?;
    let sec: u32 = match parts.next() {
        Some(v) => v.parse().ok()?,
        None => 0,
    };
    if parts.next().is_some() {
        return None;
    }
    NaiveTime::from_hms_opt(h, m, sec)
}

fn parse_tz_offset(tok: &str) -> Option<FixedOffset> {
    if tok == "Z" || tok == "UTC" {
        return FixedOffset::east_opt(0);
    }
    let bytes = tok.as_bytes();
    let sign = match bytes.first()? {
        b'+' => 1i32,
        b'-' => -1i32,
        _ => return None,
    };
    let rest = &tok[1..];
    let (h, m): (i32, i32) = if let Some((hh, mm)) = rest.split_once(':') {
        (hh.parse().ok()?, mm.parse().ok()?)
    } else if rest.len() == 4 {
        (rest[..2].parse().ok()?, rest[2..].parse().ok()?)
    } else {
        return None;
    };
    if !(0..=23).contains(&h) || !(0..=59).contains(&m) {
        return None;
    }
    FixedOffset::east_opt(sign * (h * 3600 + m * 60))
}

fn parse_ls_timestamp(line: &str, pos: usize, now_utc: chrono::DateTime<Utc>) -> Option<(Option<u32>, usize)> {
    let (t1, end1) = next_token(line, pos)?;

    // 1. GNU `--time-style=+%s` single epoch-seconds token (e.g. "1700000000")
    if !t1.is_empty()
        && t1.bytes().all(|b| b.is_ascii_digit())
        && t1.len() <= 12
    {
        if let Ok(ts) = t1.parse::<u64>() {
            return Some((u32::try_from(ts).ok(), end1));
        }
    }

    // 2. ISO / long-iso / full-iso: `YYYY-MM-DD HH:MM[:SS[.ns]] [+ZZZZ]`
    if t1.len() == 10 && t1.as_bytes()[4] == b'-' && t1.as_bytes()[7] == b'-' {
        let year: i32 = t1[0..4].parse().ok()?;
        let month: u32 = t1[5..7].parse().ok()?;
        let day: u32 = t1[8..10].parse().ok()?;
        let date = NaiveDate::from_ymd_opt(year, month, day)?;
        let (t2, end2) = next_token(line, end1)?;
        let time = parse_hms(t2)?;
        let ndt = NaiveDateTime::new(date, time);
        if let Some((t3, end3)) = next_token(line, end2) {
            if let Some(offset) = parse_tz_offset(t3) {
                let ts = offset
                    .from_local_datetime(&ndt)
                    .single()
                    .map(|dt| dt.timestamp())
                    .and_then(|s| u32::try_from(s).ok());
                return Some((ts, end3));
            }
        }
        let ts = u32::try_from(ndt.and_utc().timestamp()).ok();
        return Some((ts, end2));
    }

    // 3. Standard POSIX / GNU / macOS BSD / BusyBox: `Mon DD HH:MM` or `Mon DD YYYY`
    if let Some(month) = month_number(t1) {
        let (t2, end2) = next_token(line, end1)?;
        let day: u32 = t2.parse().ok()?;
        let (t3, end3) = next_token(line, end2)?;
        if t3.contains(':') {
            let time = parse_hms(t3)?;
            // Optional `Mon DD HH:MM:SS YYYY` (e.g. `ls -laT` / BusyBox `ls -e`)
            if t3.matches(':').count() == 2 {
                if let Some((t4, end4)) = next_token(line, end3) {
                    if t4.len() == 4 && t4.bytes().all(|b| b.is_ascii_digit()) {
                        if let Ok(year) = t4.parse::<i32>() {
                            if let Some(date) = NaiveDate::from_ymd_opt(year, month, day) {
                                let ts = u32::try_from(NaiveDateTime::new(date, time).and_utc().timestamp()).ok();
                                return Some((ts, end4));
                            }
                        }
                    }
                }
            }
            let now_year = now_utc.year();
            let now_ts = now_utc.timestamp();
            let candidate_year = if let Some(d) = NaiveDate::from_ymd_opt(now_year, month, day) {
                let ts = NaiveDateTime::new(d, time).and_utc().timestamp();
                // POSIX ls prints HH:MM only for timestamps within ~6 months of now.
                if ts > now_ts + 183 * 86_400 {
                    now_year - 1
                } else {
                    now_year
                }
            } else {
                // e.g. Feb 29 in a previous leap year
                now_year - 1
            };
            let ts = NaiveDate::from_ymd_opt(candidate_year, month, day)
                .map(|d| NaiveDateTime::new(d, time).and_utc().timestamp())
                .and_then(|s| u32::try_from(s).ok());
            return Some((ts, end3));
        } else if t3.len() == 4 && t3.bytes().all(|b| b.is_ascii_digit()) {
            let year: i32 = t3.parse().ok()?;
            let date = NaiveDate::from_ymd_opt(year, month, day)?;
            let ts = u32::try_from(date.and_hms_opt(0, 0, 0)?.and_utc().timestamp()).ok();
            return Some((ts, end3));
        }
    }

    None
}

/// Parse a single `ls -la` line using a reference timestamp.
pub(crate) fn parse_ls_line_at(line: &str, now_utc: chrono::DateTime<Utc>) -> Option<ScpEntry> {
    let trimmed_end = line.trim_end_matches('\r');
    if trimmed_end.is_empty() || trimmed_end.starts_with("total ") {
        return None;
    }
    let (mode_tok, pos) = next_token(trimmed_end, 0)?;
    let (kind, permissions) = parse_ls_mode(mode_tok)?;
    let (links_tok, pos) = next_token(trimmed_end, pos)?;
    if links_tok.parse::<u64>().is_err() {
        return None;
    }
    let (owner_tok, pos) = next_token(trimmed_end, pos)?;
    let (group_tok, pos) = next_token(trimmed_end, pos)?;
    let (size_tok, mut pos) = next_token(trimmed_end, pos)?;

    let size = if kind == "other" && size_tok.ends_with(',') {
        // Device node: `major, minor` spans two tokens.
        let (_minor, next_pos) = next_token(trimmed_end, pos)?;
        pos = next_pos;
        None
    } else {
        Some(size_tok.parse::<u64>().ok()?)
    };

    let (modified, ts_end) = parse_ls_timestamp(trimmed_end, pos, now_utc)?;
    if trimmed_end.as_bytes().get(ts_end) != Some(&b' ') {
        return None;
    }
    let raw_name = &trimmed_end[ts_end + 1..];
    if raw_name.is_empty() {
        return None;
    }

    let (name, link_target) = if kind == "link" {
        match raw_name.split_once(" -> ") {
            Some((n, t)) => (n.to_string(), Some(t.to_string())),
            None => (raw_name.to_string(), None),
        }
    } else {
        (raw_name.to_string(), None)
    };

    if name == "." || name == ".." {
        return None;
    }

    Some(ScpEntry {
        name,
        kind,
        permissions,
        owner: owner_tok.to_string(),
        group: group_tok.to_string(),
        size,
        modified,
        link_target,
    })
}

/// Parse full `LC_ALL=C ls -la` output into `ScpEntry` items.
pub(crate) fn parse_ls_output_at(output: &str, now_utc: chrono::DateTime<Utc>) -> Vec<ScpEntry> {
    output
        .lines()
        .filter_map(|line| parse_ls_line_at(line, now_utc))
        .collect()
}

/// List a remote directory over POSIX exec, returning `(canonical_path, entries)`.
pub async fn list_dir_entries(
    handle: &russh::client::Handle<crate::ssh::SshHandler>,
    path: &str,
    user: Option<&str>,
) -> Result<(String, Vec<ScpEntry>), String> {
    let canon = canonicalize(handle, path, user).await?;
    let q = shell_quote(&canon);
    let script = format!(
        "if LC_ALL=C ls --time-style=+%s -d -- / >/dev/null 2>&1; then \
           LC_ALL=C ls -la --time-style=+%s -- {q}; \
         elif LC_ALL=C ls -d -- / >/dev/null 2>&1; then \
           LC_ALL=C ls -la -- {q}; \
         else \
           LC_ALL=C ls -la {q}; \
         fi"
    );
    let cmd = wrap_shell_command(user, &script)?;
    let out = exec_capture(handle, &cmd, 30, &CancellationToken::new()).await?;
    if out.code != Some(0) {
        return Err(format_exec_error("读取远端目录失败", &out));
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let entries = parse_ls_output_at(&text, Utc::now());
    Ok((canon, entries))
}

/// List a remote directory and convert into SFTP-compatible `RemoteEntry` records.
pub async fn list_dir(
    handle: &russh::client::Handle<crate::ssh::SshHandler>,
    path: &str,
    user: Option<&str>,
) -> Result<(String, Vec<RemoteEntry>), String> {
    let (canon, parsed) = list_dir_entries(handle, path, user).await?;
    let mut entries: Vec<RemoteEntry> = parsed
        .into_iter()
        .filter(|e| child_path(&canon, &e.name).is_ok())
        .map(|e| RemoteEntry {
            name: e.name,
            kind: e.kind,
            size: e.size,
            modified: e.modified,
        })
        .collect();
    entries.sort_by(|a, b| (a.kind != "directory", &a.name).cmp(&(b.kind != "directory", &b.name)));
    Ok((canon, entries))
}

pub(crate) fn parse_stat_output(output: &str) -> Result<Option<RemoteStat>, String> {
    let trimmed = output.trim();
    if trimmed == ENOENT_SENTINEL || trimmed.lines().any(|l| l.trim() == ENOENT_SENTINEL) {
        return Ok(None);
    }
    if let Some(rest) = trimmed.strip_prefix("STAT:") {
        let line = rest.lines().next().unwrap_or("").trim();
        let parts: Vec<&str> = line.split('|').collect();
        if parts.len() != 6 {
            return Err(format!("无法解析远端文件属性：{line}"));
        }
        let ft_lower = parts[0].trim().to_ascii_lowercase();
        let kind = if ft_lower.contains("directory") {
            "directory"
        } else if ft_lower.contains("symbolic link") || ft_lower.contains("symlink") {
            "link"
        } else if ft_lower.contains("regular") {
            "file"
        } else {
            "other"
        };
        let size = parts[1].trim().parse::<u64>().unwrap_or(0);
        let modified = parts[2]
            .trim()
            .parse::<i64>()
            .ok()
            .and_then(|v| u32::try_from(v).ok());
        let permissions = u32::from_str_radix(parts[3].trim(), 8).ok();
        let uid = parts[4].trim().parse::<u32>().ok();
        let gid = parts[5].trim().parse::<u32>().ok();
        return Ok(Some(RemoteStat {
            kind,
            size,
            modified,
            permissions,
            uid,
            gid,
        }));
    }
    if let Some(rest) = trimmed.strip_prefix("LS:") {
        let line = rest.lines().next().unwrap_or("");
        if let Some(entry) = parse_ls_line_at(line, Utc::now()) {
            return Ok(Some(RemoteStat {
                kind: entry.kind,
                size: entry.size.unwrap_or(0),
                modified: entry.modified,
                permissions: Some(entry.permissions),
                uid: entry.owner.parse::<u32>().ok(),
                gid: entry.group.parse::<u32>().ok(),
            }));
        }
    }
    Err(format!("无法解析远端文件属性：{trimmed}"))
}

/// Inspect remote file metadata without following symlinks (`lstat` semantics).
/// Returns `Ok(None)` when the path does not exist.
pub async fn stat(
    handle: &russh::client::Handle<crate::ssh::SshHandler>,
    path: &str,
    user: Option<&str>,
) -> Result<Option<RemoteStat>, String> {
    validate_remote_path(path)?;
    let q = shell_quote(path);
    let script = format!(
        "if [ ! -e {q} ] && [ ! -L {q} ]; then printf '{ENOENT_SENTINEL}\\n'; exit 0; fi; \
         if stat -c '%F|%s|%Y|%a|%u|%g' -- / >/dev/null 2>&1; then \
           printf 'STAT:'; stat -c '%F|%s|%Y|%a|%u|%g' -- {q}; \
         elif stat -c '%F|%s|%Y|%a|%u|%g' / >/dev/null 2>&1; then \
           printf 'STAT:'; stat -c '%F|%s|%Y|%a|%u|%g' {q}; \
         elif stat -f '%HT|%z|%m|%Lp|%u|%g' / >/dev/null 2>&1; then \
           printf 'STAT:'; stat -f '%HT|%z|%m|%Lp|%u|%g' {q}; \
         elif LC_ALL=C ls -ld -- / >/dev/null 2>&1; then \
           printf 'LS:'; LC_ALL=C ls -ld -- {q}; \
         else \
           printf 'LS:'; LC_ALL=C ls -ld {q}; \
         fi"
    );
    let cmd = wrap_shell_command(user, &script)?;
    let out = exec_capture(handle, &cmd, 30, &CancellationToken::new()).await?;
    if out.code != Some(0) {
        return Err(format_exec_error("读取远端文件属性失败", &out));
    }
    parse_stat_output(&String::from_utf8_lossy(&out.stdout))
}

/// Parse an SCP `C<mode> <size> <filename>` header line (without trailing `\n`).
pub(crate) fn parse_scp_c_header(line: &str) -> Result<ScpHeader, String> {
    let rest = line
        .strip_prefix('C')
        .ok_or_else(|| format!("无效的 SCP 文件头：{line:?}"))?;
    let mut parts = rest.splitn(3, ' ');
    let mode_str = parts.next().ok_or("SCP 文件头缺少权限字段")?;
    let size_str = parts.next().ok_or("SCP 文件头缺少大小字段")?;
    let name = parts.next().ok_or("SCP 文件头缺少文件名字段")?;

    if mode_str.len() != 4 || !mode_str.bytes().all(|b| (b'0'..=b'7').contains(&b)) {
        return Err(format!("无效的 SCP 权限字段：{mode_str:?}"));
    }
    let mode = u32::from_str_radix(mode_str, 8)
        .map_err(|_| format!("无效的 SCP 权限字段：{mode_str:?}"))?;
    let size = size_str
        .parse::<u64>()
        .map_err(|_| format!("无效的 SCP 大小字段：{size_str:?}"))?;
    validate_scp_basename(name)?;

    Ok(ScpHeader {
        mode,
        size,
        name: name.to_string(),
    })
}

async fn read_line_bounded<R: AsyncRead + Unpin>(reader: &mut R) -> Result<String, String> {
    let mut buf = Vec::with_capacity(128);
    let mut byte = [0u8; 1];
    loop {
        let n = bounded(reader.read(&mut byte)).await?;
        if n == 0 {
            return Err("SCP 协议头意外截断（EOF）".into());
        }
        if byte[0] == b'\n' {
            break;
        }
        if buf.len() >= MAX_SCP_HEADER_LINE {
            return Err("SCP 协议响应行过长".into());
        }
        buf.push(byte[0]);
    }
    if buf.last() == Some(&b'\r') {
        buf.pop();
    }
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

pub(crate) async fn read_scp_ack<R: AsyncRead + Unpin>(reader: &mut R) -> Result<ScpAck, String> {
    let mut b = [0u8; 1];
    let n = bounded(reader.read(&mut b)).await?;
    if n == 0 {
        return Err("SCP 通道提前关闭（EOF）".into());
    }
    match b[0] {
        0 => Ok(ScpAck::Ok),
        1 => Ok(ScpAck::Warning(read_line_bounded(reader).await?)),
        2 => Ok(ScpAck::Fatal(read_line_bounded(reader).await?)),
        other => Err(format!("收到未知 SCP 响应字节：0x{other:02x}")),
    }
}

fn ack_to_wire_result(ack: ScpAck) -> Result<(), ScpWireError> {
    match ack {
        ScpAck::Ok => Ok(()),
        ScpAck::Fatal(msg) if msg.trim() == NO_SCP_SENTINEL => Err(ScpWireError::NoScpBinary),
        ScpAck::Warning(msg) | ScpAck::Fatal(msg) => {
            let trimmed = msg.trim();
            Err(ScpWireError::Message(if trimmed.is_empty() {
                "远端 SCP 拒绝请求".into()
            } else {
                trimmed.to_string()
            }))
        }
    }
}

/// Execute the SCP sink (`scp -f`) wire protocol over any bidirectional async stream.
pub(crate) async fn scp_sink_stream<S, W>(
    stream: &mut S,
    writer: &mut W,
    max_bytes: Option<u64>,
    on_progress: &impl Fn(u64, u64),
    limiter: Option<Arc<BandwidthLimiter>>,
    cancel: &CancellationToken,
) -> Result<ScpHeader, ScpWireError>
where
    S: AsyncRead + AsyncWrite + Unpin,
    W: AsyncWrite + Unpin,
{
    // Send initial NUL to prompt remote `scp -f`.
    bounded(stream.write_all(&[0u8]))
        .await
        .map_err(ScpWireError::Message)?;
    bounded(stream.flush())
        .await
        .map_err(ScpWireError::Message)?;

    // Read header (skip optional `T` mtime header if remote sends one).
    let header = loop {
        let mut first = [0u8; 1];
        let n = bounded(stream.read(&mut first))
            .await
            .map_err(ScpWireError::Message)?;
        if n == 0 {
            return Err(ScpWireError::NoScpBinary);
        }
        match first[0] {
            b'C' => {
                let rest = read_line_bounded(stream)
                    .await
                    .map_err(ScpWireError::Message)?;
                let line = format!("C{rest}");
                break parse_scp_c_header(&line).map_err(ScpWireError::Message)?;
            }
            b'T' => {
                let _ = read_line_bounded(stream)
                    .await
                    .map_err(ScpWireError::Message)?;
                bounded(stream.write_all(&[0u8]))
                    .await
                    .map_err(ScpWireError::Message)?;
                bounded(stream.flush())
                    .await
                    .map_err(ScpWireError::Message)?;
            }
            1 => {
                let msg = read_line_bounded(stream)
                    .await
                    .map_err(ScpWireError::Message)?;
                return Err(ScpWireError::Message(msg));
            }
            2 => {
                let msg = read_line_bounded(stream)
                    .await
                    .map_err(ScpWireError::Message)?;
                if msg.trim() == NO_SCP_SENTINEL {
                    return Err(ScpWireError::NoScpBinary);
                }
                return Err(ScpWireError::Message(msg));
            }
            other => {
                return Err(ScpWireError::Message(format!(
                    "收到非预期的 SCP 协议字节：0x{other:02x}"
                )));
            }
        }
    };

    if let Some(limit) = max_bytes {
        if header.size > limit {
            return Err(ScpWireError::Message(format!(
                "文件大小（{} 字节）超过限制（{limit} 字节）",
                header.size
            )));
        }
    }

    // Acknowledge `C` header so remote begins streaming file payload.
    bounded(stream.write_all(&[0u8]))
        .await
        .map_err(ScpWireError::Message)?;
    bounded(stream.flush())
        .await
        .map_err(ScpWireError::Message)?;

    let total = header.size;
    let mut remaining = total;
    let mut transferred = 0u64;
    let mut buf = vec![0u8; CHUNK_SIZE];
    let mut last_report = Instant::now();
    on_progress(0, total);

    while remaining > 0 {
        if cancel.is_cancelled() {
            return Err(ScpWireError::Message("已取消传输".into()));
        }
        let max_chunk = limiter
            .as_ref()
            .map_or(buf.len(), |lim| lim.suggested_chunk_size(buf.len()));
        let want = (remaining.min(max_chunk as u64)) as usize;
        let n = tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err(ScpWireError::Message("已取消传输".into())),
            r = bounded(stream.read(&mut buf[..want])) => r.map_err(ScpWireError::Message)?,
        };
        if n == 0 {
            return Err(ScpWireError::Message("SCP 传输中断：远端提前结束数据流".into()));
        }
        if let Some(ref lim) = limiter {
            lim.consume(n, cancel)
                .await
                .map_err(ScpWireError::Message)?;
        }
        bounded(writer.write_all(&buf[..n]))
            .await
            .map_err(ScpWireError::Message)?;
        remaining -= n as u64;
        transferred += n as u64;
        if last_report.elapsed() >= Duration::from_millis(100) {
            on_progress(transferred, total);
            last_report = Instant::now();
        }
    }
    bounded(writer.flush())
        .await
        .map_err(ScpWireError::Message)?;

    // Read trailing status byte sent by remote after payload.
    let trailing = read_scp_ack(stream).await.map_err(ScpWireError::Message)?;
    ack_to_wire_result(trailing)?;

    // Send final confirmation NUL.
    bounded(stream.write_all(&[0u8]))
        .await
        .map_err(ScpWireError::Message)?;
    bounded(stream.flush())
        .await
        .map_err(ScpWireError::Message)?;

    on_progress(transferred, total);
    Ok(header)
}

/// Execute the SCP source (`scp -t`) wire protocol over any bidirectional async stream.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn scp_source_stream<S, R>(
    stream: &mut S,
    reader: &mut R,
    basename: &str,
    mode: u32,
    size: u64,
    on_progress: &impl Fn(u64, u64),
    limiter: Option<Arc<BandwidthLimiter>>,
    cancel: &CancellationToken,
) -> Result<(), ScpWireError>
where
    S: AsyncRead + AsyncWrite + Unpin,
    R: AsyncRead + Unpin,
{
    validate_scp_basename(basename).map_err(ScpWireError::Message)?;

    // Wait for initial NUL ready signal from remote `scp -t`.
    let mut first = [0u8; 1];
    let n = bounded(stream.read(&mut first))
        .await
        .map_err(ScpWireError::Message)?;
    if n == 0 {
        return Err(ScpWireError::NoScpBinary);
    }
    let init_ack = match first[0] {
        0 => ScpAck::Ok,
        1 => ScpAck::Warning(read_line_bounded(stream).await.map_err(ScpWireError::Message)?),
        2 => ScpAck::Fatal(read_line_bounded(stream).await.map_err(ScpWireError::Message)?),
        other => {
            return Err(ScpWireError::Message(format!(
                "收到未知 SCP 初始响应字节：0x{other:02x}"
            )));
        }
    };
    ack_to_wire_result(init_ack)?;

    // Send `C<mode> <size> <basename>\n`.
    let header_line = format!("C{:04o} {size} {basename}\n", mode & 0o777);
    bounded(stream.write_all(header_line.as_bytes()))
        .await
        .map_err(ScpWireError::Message)?;
    bounded(stream.flush())
        .await
        .map_err(ScpWireError::Message)?;

    // Wait for remote acknowledgement of header.
    let header_ack = read_scp_ack(stream).await.map_err(ScpWireError::Message)?;
    ack_to_wire_result(header_ack)?;

    // Stream exact `size` payload bytes in 64 KiB chunks.
    let mut remaining = size;
    let mut transferred = 0u64;
    let mut buf = vec![0u8; CHUNK_SIZE];
    let mut last_report = Instant::now();
    on_progress(0, size);

    while remaining > 0 {
        if cancel.is_cancelled() {
            return Err(ScpWireError::Message("已取消传输".into()));
        }
        let max_chunk = limiter
            .as_ref()
            .map_or(buf.len(), |lim| lim.suggested_chunk_size(buf.len()));
        let want = (remaining.min(max_chunk as u64)) as usize;
        let n = bounded(reader.read(&mut buf[..want]))
            .await
            .map_err(ScpWireError::Message)?;
        if n == 0 {
            return Err(ScpWireError::Message("源文件在传输期间变小，请重试".into()));
        }
        if let Some(ref lim) = limiter {
            lim.consume(n, cancel)
                .await
                .map_err(ScpWireError::Message)?;
        }
        tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err(ScpWireError::Message("已取消传输".into())),
            r = bounded(stream.write_all(&buf[..n])) => r.map_err(ScpWireError::Message)?,
        };
        remaining -= n as u64;
        transferred += n as u64;
        if last_report.elapsed() >= Duration::from_millis(100) {
            on_progress(transferred, size);
            last_report = Instant::now();
        }
    }

    // Send trailing NUL terminator and wait for remote final ACK.
    bounded(stream.write_all(&[0u8]))
        .await
        .map_err(ScpWireError::Message)?;
    bounded(stream.flush())
        .await
        .map_err(ScpWireError::Message)?;

    let final_ack = read_scp_ack(stream).await.map_err(ScpWireError::Message)?;
    ack_to_wire_result(final_ack)?;

    let _ = stream.shutdown().await;
    on_progress(transferred, size);
    Ok(())
}

fn split_remote_parent_and_name(remote_path: &str) -> Result<(&str, &str), String> {
    validate_remote_path(remote_path)?;
    if remote_path.contains(['\r', '\n']) {
        return Err("远端文件路径不能包含换行符".into());
    }
    let (parent, name) = remote_path
        .rsplit_once('/')
        .ok_or_else(|| "远端文件路径必须包含父目录".to_string())?;
    validate_scp_basename(name)?;
    let parent = if parent.is_empty() { "/" } else { parent };
    Ok((parent, name))
}

async fn open_scp_exec_stream(
    handle: &russh::client::Handle<crate::ssh::SshHandler>,
    script: &str,
    user: Option<&str>,
) -> Result<russh::ChannelStream<russh::client::Msg>, String> {
    let cmd = wrap_shell_command(user, script)?;
    let mut ch = bounded(handle.channel_open_session()).await?;
    bounded(ch.exec(true, cmd)).await?;
    loop {
        match tokio::time::timeout(Duration::from_secs(15), ch.wait()).await {
            Err(_) => {
                let _ = ch.close().await;
                return Err("SCP 请求超时，请检查连接后重试".into());
            }
            Ok(Some(russh::ChannelMsg::Success)) => break,
            Ok(Some(russh::ChannelMsg::Failure)) => {
                let _ = ch.close().await;
                return Err("远端服务器拒绝执行 SCP 命令（exec channel failure）".into());
            }
            Ok(Some(
                russh::ChannelMsg::WindowAdjusted { .. }
                | russh::ChannelMsg::XonXoff { .. }
                | russh::ChannelMsg::ExtendedData { .. },
            )) => continue,
            Ok(Some(russh::ChannelMsg::Eof | russh::ChannelMsg::Close)) | Ok(None) => {
                return Err("SCP 执行通道提前关闭（Unexpected EOF）".into());
            }
            Ok(Some(_)) => continue,
        }
    }
    Ok(ch.into_stream())
}

fn scp_sink_command(remote_path: &str) -> String {
    let q = shell_quote(remote_path);
    format!(
        "if command -v scp >/dev/null 2>&1; then exec scp -f -- {q}; else printf '\\002{NO_SCP_SENTINEL}\\n'; exit 127; fi"
    )
}

fn scp_source_command(parent_dir: &str) -> String {
    let q = shell_quote(parent_dir);
    format!(
        "if command -v scp >/dev/null 2>&1; then exec scp -t -- {q}; else printf '\\002{NO_SCP_SENTINEL}\\n'; exit 127; fi"
    )
}

/// Read bounded bytes from a remote file via `scp -f`, automatically falling back
/// to bounded `cat -- <path>` if `scp` is not installed on the remote host.
pub async fn read_bytes(
    handle: &russh::client::Handle<crate::ssh::SshHandler>,
    path: &str,
    max_bytes: usize,
    user: Option<&str>,
) -> Result<Vec<u8>, String> {
    validate_remote_path(path)?;
    let mut stream = open_scp_exec_stream(handle, &scp_sink_command(path), user).await?;
    let mut data = Vec::new();
    let cancel = CancellationToken::new();
    match scp_sink_stream(
        &mut stream,
        &mut data,
        Some(max_bytes as u64),
        &|_, _| {},
        None,
        &cancel,
    )
    .await
    {
        Ok(_) => return Ok(data),
        Err(ScpWireError::NoScpBinary) => {}
        Err(ScpWireError::Message(e)) => return Err(e),
    }

    // Fallback for ultra-minimal boxes without `scp`: bounded `cat -- <path>`.
    let q = shell_quote(path);
    let script = format!("cat -- {q} 2>/dev/null || cat {q}");
    let cmd = wrap_shell_command(user, &script)?;
    let mut ch = bounded(handle.channel_open_session()).await?;
    bounded(ch.exec(true, cmd)).await?;
    let mut out = Vec::new();
    let mut stderr = Vec::new();
    let mut code = None;
    let deadline = tokio::time::sleep(Duration::from_secs(30));
    tokio::pin!(deadline);
    loop {
        tokio::select! {
            biased;
            _ = &mut deadline => return Err("读取远端文件超时".into()),
            msg = ch.wait() => {
                let Some(msg) = msg else { break; };
                match msg {
                    russh::ChannelMsg::Data { data } => {
                        if out.len() + data.len() > max_bytes {
                            let _ = ch.close().await;
                            return Err(format!("文件大小超过限制（{max_bytes} 字节）"));
                        }
                        out.extend_from_slice(&data);
                    }
                    russh::ChannelMsg::ExtendedData { data, .. } => {
                        if stderr.len() < 4096 {
                            let take = (4096 - stderr.len()).min(data.len());
                            stderr.extend_from_slice(&data[..take]);
                        }
                    }
                    russh::ChannelMsg::ExitStatus { exit_status } => code = Some(exit_status),
                    russh::ChannelMsg::Close => break,
                    _ => {}
                }
            }
        }
    }
    if code != Some(0) {
        let err = String::from_utf8_lossy(&stderr).trim().to_string();
        return Err(if err.is_empty() {
            "读取远端文件失败".into()
        } else {
            format!("读取远端文件失败：{err}")
        });
    }
    Ok(out)
}

/// Create an editor file privately and exclusively, also on hosts without scp.
pub(crate) async fn write_new_private_bytes(
    handle: &russh::client::Handle<crate::ssh::SshHandler>,
    path: &str,
    data: &[u8],
    user: Option<&str>,
) -> Result<(), String> {
    validate_remote_path(path)?;
    let mut reader = std::io::Cursor::new(data);
    cat_upload_fallback(
        handle, path, &mut reader, data.len() as u64, &|_, _| {},
        None, &CancellationToken::new(), user, true,
    ).await
}

#[allow(clippy::too_many_arguments)]
async fn cat_download_fallback(
    handle: &russh::client::Handle<crate::ssh::SshHandler>,
    remote_path: &str,
    writer: &mut tokio::fs::File,
    expected_size: Option<u64>,
    on_progress: &impl Fn(u64, u64),
    limiter: Option<Arc<BandwidthLimiter>>,
    cancel: &CancellationToken,
    user: Option<&str>,
) -> Result<(), String> {
    let total = match expected_size {
        Some(sz) => sz,
        None => stat(handle, remote_path, user)
            .await?
            .map(|s| s.size)
            .unwrap_or(0),
    };
    let q = shell_quote(remote_path);
    let script = format!("cat -- {q} 2>/dev/null || cat {q}");
    let cmd = wrap_shell_command(user, &script)?;
    let mut ch = bounded(handle.channel_open_session()).await?;
    bounded(ch.exec(true, cmd)).await?;

    let mut transferred = 0u64;
    let mut stderr = Vec::new();
    let mut code = None;
    let mut last_report = Instant::now();
    on_progress(0, total);

    loop {
        if cancel.is_cancelled() {
            let _ = ch.close().await;
            return Err("已取消传输".into());
        }
        let msg = tokio::select! {
            biased;
            _ = cancel.cancelled() => {
                let _ = ch.close().await;
                return Err("已取消传输".into());
            }
            m = tokio::time::timeout(Duration::from_secs(30), ch.wait()) => {
                m.map_err(|_| "SCP 下载超时，请检查连接后重试".to_string())?
            }
        };
        let Some(msg) = msg else { break };
        match msg {
            russh::ChannelMsg::Data { data } => {
                if let Some(ref lim) = limiter {
                    lim.consume(data.len(), cancel).await?;
                }
                bounded(writer.write_all(&data)).await?;
                transferred += data.len() as u64;
                if last_report.elapsed() >= Duration::from_millis(100) {
                    on_progress(transferred, total.max(transferred));
                    last_report = Instant::now();
                }
            }
            russh::ChannelMsg::ExtendedData { data, .. } => {
                if stderr.len() < 4096 {
                    let take = (4096 - stderr.len()).min(data.len());
                    stderr.extend_from_slice(&data[..take]);
                }
            }
            russh::ChannelMsg::ExitStatus { exit_status } => code = Some(exit_status),
            russh::ChannelMsg::Close => break,
            _ => {}
        }
    }
    bounded(writer.flush()).await?;
    if code != Some(0) {
        let err = String::from_utf8_lossy(&stderr).trim().to_string();
        return Err(if err.is_empty() {
            "下载远端文件失败".into()
        } else {
            format!("下载远端文件失败：{err}")
        });
    }
    on_progress(transferred, total.max(transferred));
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn cat_upload_fallback<R: AsyncRead + Unpin>(
    handle: &russh::client::Handle<crate::ssh::SshHandler>,
    remote_path: &str,
    reader: &mut R,
    total: u64,
    on_progress: &impl Fn(u64, u64),
    limiter: Option<Arc<BandwidthLimiter>>,
    cancel: &CancellationToken,
    user: Option<&str>,
    private_new: bool,
) -> Result<(), String> {
    let q = shell_quote(remote_path);
    let setup = if private_new { "umask 077; set -C; " } else { "" };
    let script = format!("{setup}cat > {q} && printf '{CAT_OK_SENTINEL}\\n'");
    let mut stream = open_scp_exec_stream(handle, &script, user).await?;

    let mut remaining = total;
    let mut transferred = 0u64;
    let mut buf = vec![0u8; CHUNK_SIZE];
    let mut last_report = Instant::now();
    on_progress(0, total);

    while remaining > 0 {
        if cancel.is_cancelled() {
            return Err("已取消传输".into());
        }
        let max_chunk = limiter
            .as_ref()
            .map_or(buf.len(), |lim| lim.suggested_chunk_size(buf.len()));
        let want = (remaining.min(max_chunk as u64)) as usize;
        let n = bounded(reader.read(&mut buf[..want])).await?;
        if n == 0 {
            return Err("源文件在传输期间变小，请重试".into());
        }
        if let Some(ref lim) = limiter {
            lim.consume(n, cancel).await?;
        }
        tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err("已取消传输".into()),
            r = bounded(stream.write_all(&buf[..n])) => r?,
        };
        remaining -= n as u64;
        transferred += n as u64;
        if last_report.elapsed() >= Duration::from_millis(100) {
            on_progress(transferred, total);
            last_report = Instant::now();
        }
    }
    bounded(stream.flush()).await?;
    bounded(stream.shutdown()).await?;

    let mut ack = Vec::new();
    bounded(
        stream
            .take(MAX_EXEC_STDERR_BYTES as u64)
            .read_to_end(&mut ack),
    )
    .await?;
    let ack_str = String::from_utf8_lossy(&ack);
    if !ack_str.contains(CAT_OK_SENTINEL) {
        return Err("远端写入文件未确认完成".into());
    }
    on_progress(transferred, total);
    Ok(())
}

/// Stream a remote file into a specific local temp file (without renaming) via `scp -f`,
/// with bandwidth limiting, cancellation, and `cat` fallback.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn download_file_to_path_with_limiter(
    handle: &russh::client::Handle<crate::ssh::SshHandler>,
    remote_path: &str,
    local_temp: &Path,
    expected_size: Option<u64>,
    on_progress: &impl Fn(u64, u64),
    limiter: Option<Arc<BandwidthLimiter>>,
    cancel: &CancellationToken,
    user: Option<&str>,
) -> Result<(), String> {
    validate_remote_path(remote_path)?;
    let mut file = tokio::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(local_temp)
        .await
        .map_err(|e| format!("创建本地临时文件失败：{e}"))?;

    let res = async {
        let mut stream = open_scp_exec_stream(handle, &scp_sink_command(remote_path), user).await?;
        match scp_sink_stream(
            &mut stream,
            &mut file,
            None,
            on_progress,
            limiter.clone(),
            cancel,
        )
        .await
        {
            Ok(_) => Ok(()),
            Err(ScpWireError::NoScpBinary) => {
                // Re-truncate and fall back to streaming `cat`.
                file.set_len(0).await.map_err(|e| e.to_string())?;
                cat_download_fallback(
                    handle,
                    remote_path,
                    &mut file,
                    expected_size,
                    on_progress,
                    limiter,
                    cancel,
                    user,
                )
                .await
            }
            Err(ScpWireError::Message(e)) => Err(e),
        }
    }
    .await;

    match res {
        Ok(()) => {
            bounded(file.sync_all()).await?;
            Ok(())
        }
        Err(e) => {
            drop(file);
            let _ = tokio::fs::remove_file(local_temp).await;
            Err(e)
        }
    }
}

/// Download a remote file via streaming `scp -f` into an atomic temp file, then rename into place.
pub async fn download_file(
    handle: &russh::client::Handle<crate::ssh::SshHandler>,
    remote_path: &str,
    local_path: &Path,
    on_progress: &impl Fn(u64, u64),
    cancel: &CancellationToken,
    user: Option<&str>,
) -> Result<(), String> {
    let parent = local_path
        .parent()
        .ok_or("本地目标路径缺少父目录")?;
    let file_name = local_path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or("本地目标文件名无效")?;
    tokio::fs::create_dir_all(parent)
        .await
        .map_err(|e| format!("创建本地父目录失败：{e}"))?;
    let seq = SCP_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_path = parent.join(format!(
        ".{file_name}.conch-scp.{}.{seq}.tmp",
        std::process::id()
    ));

    download_file_to_path_with_limiter(
        handle,
        remote_path,
        &tmp_path,
        None,
        on_progress,
        None,
        cancel,
        user,
    )
    .await?;

    if let Err(err) = tokio::fs::rename(&tmp_path, local_path).await {
        let _ = tokio::fs::remove_file(&tmp_path).await;
        return Err(format!("替换本地目标文件失败：{err}"));
    }
    Ok(())
}

/// Upload a local file via streaming `scp -t` with optional bandwidth limiter and cancellation.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn upload_file_with_limiter(
    handle: &russh::client::Handle<crate::ssh::SshHandler>,
    local_path: &Path,
    remote_path: &str,
    mode: u32,
    on_progress: &impl Fn(u64, u64),
    limiter: Option<Arc<BandwidthLimiter>>,
    cancel: &CancellationToken,
    user: Option<&str>,
) -> Result<(), String> {
    let (parent, basename) = split_remote_parent_and_name(remote_path)?;
    let meta = tokio::fs::symlink_metadata(local_path)
        .await
        .map_err(|e| format!("读取本地文件属性失败：{e}"))?;
    if !meta.is_file() {
        return Err("仅支持上传普通文件".into());
    }
    let size = meta.len();
    let mut file = tokio::fs::File::open(local_path)
        .await
        .map_err(|e| format!("打开本地文件失败：{e}"))?;

    let mut stream = open_scp_exec_stream(handle, &scp_source_command(parent), user).await?;
    match scp_source_stream(
        &mut stream,
        &mut file,
        basename,
        mode,
        size,
        on_progress,
        limiter.clone(),
        cancel,
    )
    .await
    {
        Ok(()) => return Ok(()),
        Err(ScpWireError::NoScpBinary) => {}
        Err(ScpWireError::Message(e)) => return Err(e),
    }

    // Re-open local file from byte 0 for `cat` stream fallback.
    let mut file = tokio::fs::File::open(local_path)
        .await
        .map_err(|e| format!("重新打开本地文件失败：{e}"))?;
    cat_upload_fallback(
        handle,
        remote_path,
        &mut file,
        size,
        on_progress,
        limiter,
        cancel,
        user,
        false,
    )
    .await
}

/// Upload a local file via streaming `scp -t` (mode 0644 by default).
pub async fn upload_file(
    handle: &russh::client::Handle<crate::ssh::SshHandler>,
    local_path: &Path,
    remote_path: &str,
    on_progress: &impl Fn(u64, u64),
    cancel: &CancellationToken,
    user: Option<&str>,
) -> Result<(), String> {
    #[cfg(unix)]
    let mode = {
        use std::os::unix::fs::PermissionsExt;
        tokio::fs::symlink_metadata(local_path)
            .await
            .map(|m| m.permissions().mode() & 0o777)
            .unwrap_or(0o644)
    };
    #[cfg(not(unix))]
    let mode = 0o644;

    upload_file_with_limiter(
        handle,
        local_path,
        remote_path,
        mode,
        on_progress,
        None,
        cancel,
        user,
    )
    .await
}

/// Create a remote directory (`mkdir -p -- <path>`).
pub async fn mkdir(
    handle: &russh::client::Handle<crate::ssh::SshHandler>,
    path: &str,
    user: Option<&str>,
) -> Result<(), String> {
    validate_remote_path(path)?;
    let q = shell_quote(path);
    let script = format!("mkdir -p -- {q}");
    let cmd = wrap_shell_command(user, &script)?;
    let out = exec_capture(handle, &cmd, 30, &CancellationToken::new()).await?;
    if out.code != Some(0) {
        return Err(format_exec_error("创建远端目录失败", &out));
    }
    Ok(())
}

/// Create a single remote directory failing if it already exists (`mkdir -- <path>`).
pub(crate) async fn mkdir_strict(
    handle: &russh::client::Handle<crate::ssh::SshHandler>,
    path: &str,
    user: Option<&str>,
) -> Result<(), String> {
    validate_remote_path(path)?;
    let q = shell_quote(path);
    let script = format!("mkdir -- {q}");
    let cmd = wrap_shell_command(user, &script)?;
    let out = exec_capture(handle, &cmd, 30, &CancellationToken::new()).await?;
    if out.code != Some(0) {
        return Err(format_exec_error("创建远端目录失败", &out));
    }
    Ok(())
}

pub(crate) async fn mkdir_private(
    handle: &russh::client::Handle<crate::ssh::SshHandler>,
    path: &str,
    user: Option<&str>,
) -> Result<(), String> {
    validate_remote_path(path)?;
    let cmd = wrap_shell_command(user, &format!("umask 077; mkdir -m 700 -- {}", shell_quote(path)))?;
    let out = exec_capture(handle, &cmd, 30, &CancellationToken::new()).await?;
    if out.code != Some(0) { return Err(format_exec_error("EDITOR_PRIVATE_DIRECTORY", &out)); }
    Ok(())
}

pub(crate) async fn chown(
    handle: &russh::client::Handle<crate::ssh::SshHandler>,
    path: &str,
    uid: u32,
    gid: u32,
    user: Option<&str>,
) -> Result<(), String> {
    validate_remote_path(path)?;
    let cmd = wrap_shell_command(user, &format!("chown -- {uid}:{gid} {}", shell_quote(path)))?;
    let out = exec_capture(handle, &cmd, 30, &CancellationToken::new()).await?;
    if out.code != Some(0) { return Err(format_exec_error("EDITOR_OWNERSHIP_FAILED", &out)); }
    Ok(())
}

/// Rename / move a remote path (`mv -- <from> <to>`).
pub async fn rename(
    handle: &russh::client::Handle<crate::ssh::SshHandler>,
    from: &str,
    to: &str,
    user: Option<&str>,
) -> Result<(), String> {
    validate_remote_path(from)?;
    validate_remote_path(to)?;
    let q_from = shell_quote(from);
    let q_to = shell_quote(to);
    let script = format!("mv -- {q_from} {q_to}");
    let cmd = wrap_shell_command(user, &script)?;
    let out = exec_capture(handle, &cmd, 30, &CancellationToken::new()).await?;
    if out.code != Some(0) {
        return Err(format_exec_error("重命名远端文件失败", &out));
    }
    Ok(())
}

/// Rename a remote path refusing to clobber an existing destination (matching SFTP v3 rename).
pub(crate) async fn rename_no_clobber(
    handle: &russh::client::Handle<crate::ssh::SshHandler>,
    from: &str,
    to: &str,
    user: Option<&str>,
) -> Result<(), String> {
    move_exclusive(handle, from, to, user, false).await
}

/// A private staged regular file can also be published atomically using POSIX link(1).
pub(crate) async fn publish_staged_file(
    handle: &russh::client::Handle<crate::ssh::SshHandler>,
    from: &str,
    to: &str,
    user: Option<&str>,
) -> Result<(), String> {
    move_exclusive(handle, from, to, user, true).await
}

async fn move_exclusive(
    handle: &russh::client::Handle<crate::ssh::SshHandler>,
    from: &str,
    to: &str,
    user: Option<&str>,
    private_staging_file: bool,
) -> Result<(), String> {
    validate_remote_path(from)?;
    validate_remote_path(to)?;
    // link(1) operates on the exact destination, including when it already is a directory.
    // Only the transfer's private, never-reused staging path may be unlinked after publication.
    let publish = if private_staging_file {
        r#"if command -v link >/dev/null 2>&1; then
    link "$1" "$2" 2>/dev/null
else
    ln -T -- "$1" "$2" 2>/dev/null
fi && { rm -f -- "$1" || :; exit 0; }"#
    } else {
        ""
    };
    // Use an exclusive rename syscall for shared files and directories. A check followed by
    // plain mv can overwrite another client's newly published file or move inside a directory.
    const EXCLUSIVE_RENAME: &str = r#"import ctypes, os, sys
src, dst = map(os.fsencode, sys.argv[1:])
libc = ctypes.CDLL(None, use_errno=True)
if sys.platform.startswith("linux"):
    args = (-100, src, -100, dst, 1)  # AT_FDCWD, RENAME_NOREPLACE
    if hasattr(libc, "renameat2"):
        result = libc.renameat2(*args)
    else:
        # Older glibc and musl may omit the wrapper. Use only known LP64 Linux ABIs.
        number = {"x86_64": 316, "aarch64": 276}.get(os.uname().machine)
        if number is None or ctypes.sizeof(ctypes.c_long) != 8:
            sys.exit("Exclusive rename unavailable for this Linux ABI")
        libc.syscall.restype = ctypes.c_long
        result = libc.syscall(number, *args)
elif sys.platform == "darwin" and hasattr(libc, "renamex_np"):
    result = libc.renamex_np(src, dst, 4)  # RENAME_EXCL
else:
    sys.exit("Exclusive rename unavailable on this host")
if result:
    sys.exit(os.strerror(ctypes.get_errno()))"#;
    let script = format!(
        r#"set -- {} {}
{publish}
command -v python3 >/dev/null 2>&1 || {{ echo 'Exclusive rename requires remote Python 3 and OS support' >&2; exit 1; }}
exec python3 -I -S -c {} "$1" "$2""#,
        shell_quote(from), shell_quote(to), shell_quote(EXCLUSIVE_RENAME),
    );
    let cmd = wrap_shell_command(user, &script)?;
    let out = exec_capture(handle, &cmd, 30, &CancellationToken::new()).await?;
    if out.code != Some(0) {
        return Err(format_exec_error("重命名远端文件失败", &out));
    }
    Ok(())
}

/// Remove a remote file or directory (`rm -rf --` for directories, `rm -f --` for files).
pub async fn remove(
    handle: &russh::client::Handle<crate::ssh::SshHandler>,
    path: &str,
    is_dir: bool,
    user: Option<&str>,
) -> Result<(), String> {
    validate_remote_path(path)?;
    if path.trim().trim_end_matches('/').is_empty() {
        return Err("安全限制：禁止删除远端根目录".into());
    }
    let q = shell_quote(path);
    let script = if is_dir {
        format!("rm -rf -- {q}")
    } else {
        format!("rm -f -- {q}")
    };
    let cmd = wrap_shell_command(user, &script)?;
    let out = exec_capture(handle, &cmd, 30, &CancellationToken::new()).await?;
    if out.code != Some(0) {
        return Err(format_exec_error("删除远端目标失败", &out));
    }
    Ok(())
}

/// Change remote file permissions (`chmod <octal> -- <path>`).
pub async fn chmod(
    handle: &russh::client::Handle<crate::ssh::SshHandler>,
    path: &str,
    mode: u32,
    user: Option<&str>,
) -> Result<(), String> {
    validate_remote_path(path)?;
    let octal = format!("{:04o}", mode & 0o7777);
    let q = shell_quote(path);
    let script = format!("chmod -- {octal} {q}");
    let cmd = wrap_shell_command(user, &script)?;
    let out = exec_capture(handle, &cmd, 30, &CancellationToken::new()).await?;
    if out.code != Some(0) {
        return Err(format_exec_error("修改远端权限失败", &out));
    }
    Ok(())
}
