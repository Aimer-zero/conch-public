//! Per-session connection diagnostics, local lifecycle hook execution,
//! streaming charset transcoding (`encoding_rs`), and streaming session log files.

use chrono::Local;
use encoding_rs::Encoding;
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, VecDeque},
    fs::{File, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    sync::Mutex,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const MAX_DIAGNOSTIC_SESSIONS: usize = 128;
const MAX_EVENTS_PER_SESSION: usize = 250;
const LOCAL_HOOK_TIMEOUT_SECS: u64 = 15;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiagnosticEvent {
    pub ts: u64,
    pub elapsed_ms: u64,
    pub level: String,   // "info" | "warn" | "error"
    pub phase: String,   // "pre_connect" | "jump_hop" | "connect" | "hostkey" | "auth" | "channel" | "post_connect" | "disconnect"
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub details: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionDiagnosticReport {
    pub version: u32,
    pub id: String,
    pub target: String,
    pub label: String,
    pub started_at: u64,
    pub ended_at: Option<u64>,
    pub duration_ms: u64,
    pub outcome: String, // "running" | "connected" | "failed" | "disconnected" | "closed"
    pub final_reason: Option<String>,
    pub last_error: Option<String>,
    pub event_count_total: usize,
    pub events_truncated: bool,
    pub truncated_event_count: usize,
    pub summary: String,
    pub events: Vec<DiagnosticEvent>,
}

struct SessionTrace {
    report: ConnectionDiagnosticReport,
    started_instant: Instant,
}

#[derive(Default)]
pub struct SessionDiagnostics {
    inner: Mutex<(HashMap<String, SessionTrace>, VecDeque<String>)>,
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

impl SessionDiagnostics {
    pub fn start(&self, sid: &str, target: &str, label: &str) {
        let Ok(mut guard) = self.inner.lock() else {
            return;
        };
        let (map, order) = &mut *guard;
        if !map.contains_key(sid) {
            order.push_back(sid.to_string());
            while order.len() > MAX_DIAGNOSTIC_SESSIONS {
                if let Some(old) = order.pop_front() {
                    map.remove(&old);
                }
            }
        }
        map.insert(
            sid.to_string(),
            SessionTrace {
                started_instant: Instant::now(),
                report: ConnectionDiagnosticReport {
                    version: 1,
                    id: sid.to_string(),
                    target: target.to_string(),
                    label: label.to_string(),
                    started_at: now_ms(),
                    ended_at: None,
                    duration_ms: 0,
                    outcome: "running".into(),
                    final_reason: None,
                    last_error: None,
                    event_count_total: 0,
                    events_truncated: false,
                    truncated_event_count: 0,
                    summary: format!("Connecting to {target}"),
                    events: Vec::new(),
                },
            },
        );
    }

    pub fn record(
        &self,
        sid: &str,
        level: &str,
        phase: &str,
        message: impl Into<String>,
        details: Option<String>,
    ) {
        let Ok(mut guard) = self.inner.lock() else {
            return;
        };
        let (map, order) = &mut *guard;
        if !map.contains_key(sid) {
            order.push_back(sid.to_string());
            map.insert(
                sid.to_string(),
                SessionTrace {
                    started_instant: Instant::now(),
                    report: ConnectionDiagnosticReport {
                        version: 1,
                        id: sid.to_string(),
                        target: sid.to_string(),
                        label: sid.to_string(),
                        started_at: now_ms(),
                        ended_at: None,
                        duration_ms: 0,
                        outcome: "running".into(),
                        final_reason: None,
                        last_error: None,
                        event_count_total: 0,
                        events_truncated: false,
                        truncated_event_count: 0,
                        summary: String::new(),
                        events: Vec::new(),
                    },
                },
            );
        }
        if let Some(trace) = map.get_mut(sid) {
            let msg = message.into();
            let elapsed_ms = trace.started_instant.elapsed().as_millis() as u64;
            trace.report.duration_ms = elapsed_ms;
            trace.report.event_count_total += 1;
            if level == "error" {
                trace.report.last_error = Some(msg.clone());
            }
            if trace.report.events.len() < MAX_EVENTS_PER_SESSION {
                trace.report.events.push(DiagnosticEvent {
                    ts: now_ms(),
                    elapsed_ms,
                    level: level.to_string(),
                    phase: phase.to_string(),
                    message: msg,
                    details,
                });
            } else {
                trace.report.events_truncated = true;
                trace.report.truncated_event_count += 1;
            }
        }
    }

    pub fn finish(&self, sid: &str, outcome: &str, reason: Option<String>) {
        let Ok(mut guard) = self.inner.lock() else {
            return;
        };
        if let Some(trace) = guard.0.get_mut(sid) {
            let elapsed_ms = trace.started_instant.elapsed().as_millis() as u64;
            trace.report.ended_at = Some(now_ms());
            trace.report.duration_ms = elapsed_ms;
            trace.report.outcome = outcome.to_string();
            trace.report.final_reason = reason.clone();
            if outcome == "failed" {
                if let Some(r) = reason.as_ref() {
                    trace.report.last_error = Some(r.clone());
                }
            }
            trace.report.summary = match reason {
                Some(r) if !r.is_empty() => format!("{} ({} ms): {}", outcome, elapsed_ms, r),
                _ => format!("{} ({} ms)", outcome, elapsed_ms),
            };
        }
    }

    pub fn report(&self, sid: &str) -> Option<ConnectionDiagnosticReport> {
        let guard = self.inner.lock().ok()?;
        guard.0.get(sid).map(|t| t.report.clone())
    }
}

// ---------------------------------------------------------------------------
// Local Lifecycle Hook Runner (`pre_connect` / `post_connect` / `pre_disconnect`)
// ---------------------------------------------------------------------------

pub async fn run_local_hook(
    cmd: &str,
    stage: &str,
    sid: &str,
    diag: Option<&SessionDiagnostics>,
) -> Result<String, String> {
    let trimmed = cmd.trim();
    if trimmed.is_empty() {
        return Ok(String::new());
    }
    if let Some(d) = diag {
        d.record(
            sid,
            "info",
            stage,
            format!("Running local hook: {}", crate::redact::redact_sensitive(trimmed)),
            None,
        );
    }
    #[cfg(unix)]
    let mut process = {
        let mut c = tokio::process::Command::new("/bin/sh");
        c.arg("-c").arg(trimmed);
        c
    };
    #[cfg(windows)]
    let mut process = {
        let mut c = tokio::process::Command::new("cmd");
        c.args(["/C", trimmed]);
        c
    };
    process
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());

    let output = tokio::time::timeout(Duration::from_secs(LOCAL_HOOK_TIMEOUT_SECS), process.output())
        .await
        .map_err(|_| {
            let msg = format!("本地钩子 [{stage}] 执行超时（>{LOCAL_HOOK_TIMEOUT_SECS}s）");
            if let Some(d) = diag {
                d.record(sid, "error", stage, msg.clone(), None);
            }
            msg
        })?
        .map_err(|e| {
            let msg = format!("本地钩子 [{stage}] 启动失败：{e}");
            if let Some(d) = diag {
                d.record(sid, "error", stage, msg.clone(), None);
            }
            msg
        })?;

    let stdout = crate::redact::redact_sensitive(String::from_utf8_lossy(&output.stdout).trim());
    let stderr = crate::redact::redact_sensitive(String::from_utf8_lossy(&output.stderr).trim());
    let code = output.status.code().unwrap_or(-1);
    let combined_details = match (stdout.is_empty(), stderr.is_empty()) {
        (true, true) => None,
        (false, true) => Some(format!("[stdout] {stdout}")),
        (true, false) => Some(format!("[stderr] {stderr}")),
        (false, false) => Some(format!("[stdout] {stdout}\n[stderr] {stderr}")),
    };

    if output.status.success() {
        if let Some(d) = diag {
            d.record(
                sid,
                "info",
                stage,
                format!("Local hook exited with code {code}"),
                combined_details,
            );
        }
        Ok(stdout)
    } else {
        let msg = if stderr.is_empty() {
            format!("本地钩子 [{stage}] 返回非零退出码：{code}")
        } else {
            format!("本地钩子 [{stage}] 失败（exit {code}）：{stderr}")
        };
        if let Some(d) = diag {
            d.record(sid, "error", stage, msg.clone(), combined_details);
        }
        Err(msg)
    }
}

// ---------------------------------------------------------------------------
// Streaming Charset Codec (`encoding_rs`)
// ---------------------------------------------------------------------------

pub struct SessionCodec {
    label: String,
    encoding: &'static Encoding,
    decoder: Option<encoding_rs::Decoder>,
}

impl SessionCodec {
    pub fn new(raw_label: &str) -> Self {
        let label = crate::store::normalize_encoding(raw_label);
        let encoding = encoding_for_label(&label);
        let decoder = if encoding == encoding_rs::UTF_8 {
            None
        } else {
            Some(encoding.new_decoder_without_bom_handling())
        };
        Self {
            label,
            encoding,
            decoder,
        }
    }

    pub fn label(&self) -> &str {
        &self.label
    }

    pub fn set_encoding(&mut self, raw_label: &str) -> Result<String, String> {
        let validated = crate::store::validate_encoding(raw_label)?;
        let encoding = encoding_for_label(&validated);
        self.label = validated.clone();
        self.encoding = encoding;
        self.decoder = if encoding == encoding_rs::UTF_8 {
            None
        } else {
            Some(encoding.new_decoder_without_bom_handling())
        };
        Ok(validated)
    }

    /// Decode incoming remote PTY bytes into UTF-8 bytes for xterm.js without copying in UTF-8 mode.
    pub fn decode_output_cow<'a>(&mut self, input: &'a [u8]) -> std::borrow::Cow<'a, [u8]> {
        let Some(ref mut decoder) = self.decoder else {
            return std::borrow::Cow::Borrowed(input);
        };
        if input.is_empty() {
            return std::borrow::Cow::Borrowed(&[]);
        }
        let mut out = String::with_capacity(input.len() * 2 + 16);
        let mut src = input;
        loop {
            let max_len = decoder
                .max_utf8_buffer_length(src.len())
                .unwrap_or(src.len() * 4 + 16);
            out.reserve(max_len);
            let (res, read, _) = decoder.decode_to_string(src, &mut out, false);
            src = &src[read..];
            match res {
                encoding_rs::CoderResult::InputEmpty => break,
                encoding_rs::CoderResult::OutputFull => {
                    out.reserve(src.len() * 4 + 64);
                }
            }
        }
        std::borrow::Cow::Owned(out.into_bytes())
    }

    /// Decode incoming remote PTY bytes into UTF-8 bytes for xterm.js.
    pub fn decode_output(&mut self, input: &[u8]) -> Vec<u8> {
        self.decode_output_cow(input).into_owned()
    }

    /// Encode outbound UTF-8 terminal input bytes into the target session charset.
    pub fn encode_input(&self, utf8_bytes: &[u8]) -> Vec<u8> {
        if self.encoding == encoding_rs::UTF_8 {
            return utf8_bytes.to_vec();
        }
        let Ok(text) = std::str::from_utf8(utf8_bytes) else {
            return utf8_bytes.to_vec();
        };
        let (encoded, _, _) = self.encoding.encode(text);
        encoded.into_owned()
    }
}

fn encoding_for_label(label: &str) -> &'static Encoding {
    match label {
        "GBK" | "GB2312" => encoding_rs::GBK,
        "GB18030" => encoding_rs::GB18030,
        "BIG5" => encoding_rs::BIG5,
        "Shift_JIS" => encoding_rs::SHIFT_JIS,
        "EUC-JP" => encoding_rs::EUC_JP,
        "EUC-KR" => encoding_rs::EUC_KR,
        "ISO-8859-1" => encoding_rs::WINDOWS_1252,
        _ => encoding_rs::UTF_8,
    }
}

// ---------------------------------------------------------------------------
// Streaming Session Log File Writer (`disabled` | `printable` | `all`)
// ---------------------------------------------------------------------------

pub struct SessionFileLogger {
    mode: String,
    file: File,
    path: PathBuf,
}

impl SessionFileLogger {
    pub fn open(
        mode: &str,
        dir_override: &str,
        auto_filename: bool,
        alias: &str,
        sid: &str,
        default_base_dir: &Path,
    ) -> Result<Option<Self>, String> {
        let norm_mode = crate::store::normalize_session_log_mode(mode);
        if norm_mode == "disabled" {
            return Ok(None);
        }
        let dir = if dir_override.trim().is_empty() {
            default_base_dir.join("session_logs")
        } else {
            PathBuf::from(crate::ssh::expand_tilde(dir_override.trim()))
        };
        std::fs::create_dir_all(&dir).map_err(|e| format!("创建会话日志目录失败：{e}"))?;

        let safe_alias: String = alias
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '-' | '_') { c } else { '_' })
            .take(48)
            .collect();
        let safe_alias = if safe_alias.is_empty() { "session".into() } else { safe_alias };
        let filename = if auto_filename {
            let stamp = Local::now().format("%Y%m%d-%H%M%S");
            let short_sid: String = sid.chars().take(8).collect();
            format!("{safe_alias}_{stamp}_{short_sid}.log")
        } else {
            format!("{safe_alias}.log")
        };
        let path = dir.join(filename);
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .map_err(|e| format!("打开会话日志文件失败：{e}"))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
        }
        Ok(Some(Self {
            mode: norm_mode,
            file,
            path,
        }))
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn write_chunk(&mut self, utf8_bytes: &[u8]) {
        if utf8_bytes.is_empty() {
            return;
        }
        if self.mode == "all" {
            let _ = self.file.write_all(utf8_bytes);
        } else {
            let cleaned = strip_ansi_for_printable_log(&String::from_utf8_lossy(utf8_bytes));
            let _ = self.file.write_all(cleaned.as_bytes());
        }
        let _ = self.file.flush();
    }
}

/// Strip ANSI CSI/OSC/DCS escape sequences while preserving readable printable lines.
pub fn strip_ansi_for_printable_log(input: &str) -> String {
    crate::ansi::strip_ansi(input)
        .chars()
        .filter(|&ch| ch != '\r' && (ch == '\n' || ch == '\t' || !ch.is_control()))
        .collect()
}
