//! Single-PTY Bastion execution engine for JumpServer / cloud bastions that disable
//! secondary SSH `exec` subchannels or restrict `MaxSessions 1`.
//!
//! Design invariants:
//! - **Zero polling / zero artificial sleep**: strictly event-driven via `tokio::select!`
//!   on an unbounded tap fed directly by the SSH interactive PTY reader loop.
//! - **Strict nonce & injection safety**: 16-byte (32-hex-char) OS CSPRNG nonce via
//!   `getrandom`, markers strictly required at line start (`\n`), and dangerous terminal
//!   control characters rejected before writing to the PTY.
//! - **Bounded memory**: streaming O(n) ANSI/CR stripper + `OutputBuffer` cap (`MAX_OUTPUT`
//!   = 200 KiB: 50 KiB head + 150 KiB tail) so runaway remote output never exhausts RAM.
//! - Cancellation and timeout drop the output tap without sending input to the foreground program.

use super::ExecResult;
use crate::output::OutputBuffer;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

/// Shared tap slot read by the SSH PTY reader loop when a single-PTY command is active.
pub(crate) type BastionTap = Arc<Mutex<Option<mpsc::UnboundedSender<String>>>>;

/// Handles extracted from `SshSession` (outside the global session map lock) to run a command
/// over the session's active interactive SSH PTY.
pub(crate) struct BastionTarget {
    pub writer: Arc<russh::ChannelWriteHalf<russh::client::Msg>>,
    pub lock: Arc<tokio::sync::Mutex<()>>,
    pub tap: BastionTap,
}

/// Minimal async byte writer abstraction so `exec_via_single_pty_with_writer` can be tested
/// end-to-end against an in-memory mock PTY channel without a live SSH daemon.
pub(crate) trait PtyByteWriter: Send + Sync {
    fn write_bytes<'a>(
        &'a self,
        data: &'a [u8],
    ) -> Pin<Box<dyn Future<Output = Result<(), String>> + Send + 'a>>;
}

impl PtyByteWriter for russh::ChannelWriteHalf<russh::client::Msg> {
    fn write_bytes<'a>(
        &'a self,
        data: &'a [u8],
    ) -> Pin<Box<dyn Future<Output = Result<(), String>> + Send + 'a>> {
        Box::pin(async move { self.data(data).await.map_err(|e| e.to_string()) })
    }
}

/// RAII guard guaranteeing `bastion_tap` is cleared on normal return, error, timeout, cancel, or drop.
struct TapGuard {
    tap: BastionTap,
}

impl TapGuard {
    fn install(tap: &BastionTap, tx: mpsc::UnboundedSender<String>) -> Result<Self, String> {
        let mut guard = tap
            .lock()
            .map_err(|e| format!("bastion tap lock poisoned: {e}"))?;
        *guard = Some(tx);
        drop(guard);
        Ok(Self {
            tap: Arc::clone(tap),
        })
    }
}

impl Drop for TapGuard {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.tap.lock() {
            *guard = None;
        }
    }
}

/// Generate a 16-byte (32 lowercase hex chars, 128-bit) cryptographic nonce via OS CSPRNG.
pub(crate) fn generate_nonce() -> Result<String, String> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|e| format!("无法生成堡垒机单通道安全随机令牌：{e}"))?;
    let mut out = String::with_capacity(32);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    Ok(out)
}

fn posix_single_quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('\'');
    for ch in s.chars() {
        if ch == '\'' {
            out.push_str("'\\''");
        } else {
            out.push(ch);
        }
    }
    out.push('\'');
    out
}

/// Wrap a POSIX shell command into a single physical PTY line bounded by cryptographic
/// begin/end markers and capturing exact `$?`.
///
/// Rejects NUL and raw terminal control characters (such as `Ctrl+C`/`Ctrl+D`/`ESC`) so
/// untrusted input cannot break out of the PTY line discipline.
pub(crate) fn build_wrapped_command(cmd: &str, nonce: &str) -> Result<String, String> {
    if cmd
        .bytes()
        .any(|b| b == 0x00 || (b < 0x20 && !matches!(b, b'\t' | b'\n' | b'\r')) || b == 0x7f)
    {
        return Err("命令包含非法终端控制字符，堡垒机单通道模式已拒绝执行".into());
    }
    let normalized = cmd.replace("\r\n", "\n");
    if normalized.contains('\r') {
        return Err("命令包含裸回车符，堡垒机单通道模式已拒绝执行".into());
    }
    let trimmed = normalized.trim();
    let inner = if trimmed.is_empty() {
        ":".to_string()
    } else if !normalized.contains('\n') && !normalized.contains('#') && !normalized.contains('!') {
        trimmed.to_string()
    } else if !normalized.contains('\n') {
        format!("sh -c {}", posix_single_quote(trimmed))
    } else {
        // Multi-line scripts (e.g. Host Status UNIX_PROBE): keep wire transmission on one
        // physical line to avoid interactive PS2 (`> `) prompts and bash history expansion.
        let quoted_lines: Vec<String> = normalized.split('\n').map(posix_single_quote).collect();
        format!("sh -c \"$(printf '%s\\n' {})\"", quoted_lines.join(" "))
    };
    Ok(format!(
        " printf '\\n__CONCH_B_{nonce}__\\n'; ( {inner} ); printf '\\n__CONCH_E_{nonce}__:%d\\n' \"$?\"\n"
    ))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AnsiState {
    Normal,
    Esc,
    Csi,
    Osc,
    OscEsc,
    StrSeq,
    StrEsc,
    SkipOne,
}

/// Stateful, single-pass O(n) ANSI CSI/OSC/ESC and `\r` stripper that handles escape
/// sequences split across arbitrary TCP/SSH chunk boundaries without regex overhead.
struct AnsiStripper {
    state: AnsiState,
}

impl AnsiStripper {
    fn new() -> Self {
        Self {
            state: AnsiState::Normal,
        }
    }

    fn push(&mut self, chunk: &str) -> String {
        let mut out = Vec::with_capacity(chunk.len());
        for &b in chunk.as_bytes() {
            match self.state {
                AnsiState::Normal => match b {
                    0x1B => self.state = AnsiState::Esc,
                    b'\r' | 0x00 | 0x07 => {}
                    _ => out.push(b),
                },
                AnsiState::Esc => match b {
                    b'[' => self.state = AnsiState::Csi,
                    b']' => self.state = AnsiState::Osc,
                    b'P' | b'X' | b'^' | b'_' => self.state = AnsiState::StrSeq,
                    b'(' | b')' | b'*' | b'+' | b'#' => self.state = AnsiState::SkipOne,
                    0x20..=0x7E => self.state = AnsiState::Normal,
                    0x1B => {}
                    _ => {
                        self.state = AnsiState::Normal;
                        if !matches!(b, b'\r' | 0x00 | 0x07) {
                            out.push(b);
                        }
                    }
                },
                AnsiState::SkipOne => {
                    self.state = AnsiState::Normal;
                    if !(0x20..=0x7E).contains(&b) && !matches!(b, b'\r' | 0x00 | 0x07) {
                        out.push(b);
                    }
                }
                AnsiState::Csi => match b {
                    0x40..=0x7E => self.state = AnsiState::Normal,
                    0x20..=0x3F => {}
                    0x1B => self.state = AnsiState::Esc,
                    _ => {
                        self.state = AnsiState::Normal;
                        if !matches!(b, b'\r' | 0x00 | 0x07) {
                            out.push(b);
                        }
                    }
                },
                AnsiState::Osc => match b {
                    0x07 => self.state = AnsiState::Normal,
                    0x1B => self.state = AnsiState::OscEsc,
                    b'\n' => {
                        // Defensive recovery: an unterminated OSC must never swallow line markers.
                        self.state = AnsiState::Normal;
                        out.push(b'\n');
                    }
                    _ => {}
                },
                AnsiState::OscEsc => match b {
                    b'\\' => self.state = AnsiState::Normal,
                    0x1B => {}
                    b'\n' => {
                        self.state = AnsiState::Normal;
                        out.push(b'\n');
                    }
                    _ => self.state = AnsiState::Osc,
                },
                AnsiState::StrSeq => match b {
                    0x07 => self.state = AnsiState::Normal,
                    0x1B => self.state = AnsiState::StrEsc,
                    b'\n' => {
                        self.state = AnsiState::Normal;
                        out.push(b'\n');
                    }
                    _ => {}
                },
                AnsiState::StrEsc => match b {
                    b'\\' => self.state = AnsiState::Normal,
                    0x1B => {}
                    b'\n' => {
                        self.state = AnsiState::Normal;
                        out.push(b'\n');
                    }
                    _ => self.state = AnsiState::StrSeq,
                },
            }
        }
        String::from_utf8(out)
            .unwrap_or_else(|e| String::from_utf8_lossy(&e.into_bytes()).into_owned())
    }
}

fn floor_char_boundary(s: &str, idx: usize) -> usize {
    let mut i = idx.min(s.len());
    while i > 0 && !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

fn parse_exit_code(s: &str) -> Option<i32> {
    if s.is_empty() || s.len() > 12 {
        return None;
    }
    let bytes = s.as_bytes();
    let digits = if bytes[0] == b'-' {
        &bytes[1..]
    } else {
        bytes
    };
    if digits.is_empty() || !digits.iter().all(u8::is_ascii_digit) {
        return None;
    }
    s.parse::<i32>().ok()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CapturePhase {
    WaitingForBegin,
    Capturing,
    Done(Option<i32>),
}

/// Bounded streaming parser for single-PTY nonce-bounded command execution.
///
/// Memory footprint is strictly O(1) (~200 KiB max via `OutputBuffer` + ~256 B sliding
/// marker window), and each incoming chunk is scanned once in O(chunk_len) time.
struct BastionCapture {
    begin_token: String,
    end_needle: String,
    ansi: AnsiStripper,
    phase: CapturePhase,
    pending: String,
    tail: String,
    buf: OutputBuffer,
}

impl BastionCapture {
    fn new(begin_marker: &str, end_prefix: &str) -> Self {
        Self {
            begin_token: format!("\n{begin_marker}\n"),
            end_needle: format!("\n{end_prefix}"),
            ansi: AnsiStripper::new(),
            phase: CapturePhase::WaitingForBegin,
            pending: String::new(),
            tail: String::new(),
            buf: OutputBuffer::default(),
        }
    }

    /// Feed a raw PTY chunk. Returns `Some(exit_code)` the instant the line-bounded end
    /// marker is matched.
    fn feed(&mut self, raw_chunk: &str) -> Option<Option<i32>> {
        if let CapturePhase::Done(code) = self.phase {
            return Some(code);
        }
        let cleaned = self.ansi.push(raw_chunk);
        if cleaned.is_empty() {
            return None;
        }
        match self.phase {
            CapturePhase::WaitingForBegin => {
                self.pending.push_str(&cleaned);
                if let Some(pos) = self.pending.find(&self.begin_token) {
                    let after_idx = pos + self.begin_token.len();
                    let rest = self.pending[after_idx..].to_string();
                    self.pending.clear();
                    self.phase = CapturePhase::Capturing;
                    self.feed_capturing(&rest)
                } else {
                    let keep = self.begin_token.len() + 64;
                    if self.pending.len() > keep {
                        let cut = floor_char_boundary(&self.pending, self.pending.len() - keep);
                        self.pending.drain(..cut);
                    }
                    None
                }
            }
            CapturePhase::Capturing => self.feed_capturing(&cleaned),
            CapturePhase::Done(code) => Some(code),
        }
    }

    fn feed_capturing(&mut self, cleaned: &str) -> Option<Option<i32>> {
        self.tail.push_str(cleaned);
        let mut search_from = 0usize;
        let mut pending_partial_idx: Option<usize> = None;

        while let Some(rel) = self.tail[search_from..].find(&self.end_needle) {
            let idx = search_from + rel;
            let after_prefix = idx + self.end_needle.len();
            let rest = &self.tail[after_prefix..];
            if let Some(nl_rel) = rest.find('\n') {
                let code_str = &rest[..nl_rel];
                if let Some(code) = parse_exit_code(code_str) {
                    self.buf.push(&self.tail.as_bytes()[..idx]);
                    self.tail.clear();
                    self.phase = CapturePhase::Done(Some(code));
                    return Some(Some(code));
                }
                // Spoofed/non-numeric suffix after end_prefix: keep scanning.
                search_from = after_prefix;
            } else {
                // End marker prefix found at tail edge without `\n` yet (chunk split).
                if rest.len() <= 16 && rest.bytes().all(|b| b.is_ascii_digit() || b == b'-') {
                    pending_partial_idx = Some(idx);
                    break;
                }
                search_from = after_prefix;
            }
        }

        let safe_flush = if let Some(partial_idx) = pending_partial_idx {
            partial_idx
        } else {
            let keep = self.end_needle.len() + 32;
            if self.tail.len() > keep {
                floor_char_boundary(&self.tail, self.tail.len() - keep)
            } else {
                0
            }
        };
        if safe_flush > 0 {
            self.buf.push(&self.tail.as_bytes()[..safe_flush]);
            self.tail.drain(..safe_flush);
        }
        None
    }

    fn finish(mut self) -> (String, bool) {
        if matches!(self.phase, CapturePhase::Capturing) && !self.tail.is_empty() {
            self.buf.push(self.tail.as_bytes());
            self.tail.clear();
        }
        self.buf.finish()
    }
}

enum AbortReason {
    Cancelled,
    TimedOut,
    Disconnected,
    Io(String),
}

fn finish_aborted(
    abort: AbortReason,
    timeout_secs: u64,
    capture: Option<BastionCapture>,
    t0: Instant,
) -> Result<ExecResult, String> {
    match abort {
        AbortReason::Io(err) => Err(format!("堡垒机单通道写入失败：{err}")),
        AbortReason::Disconnected => {
            let (partial, truncated) = capture.map_or((String::new(), false), BastionCapture::finish);
            let output = if partial.is_empty() {
                "堡垒机交互通道已断开且未收到退出码；远端进程状态未知，请先核实".into()
            } else {
                format!("{partial}\n堡垒机交互通道已断开且未收到退出码；远端进程状态未知，请先核实")
            };
            Ok(ExecResult {
                output,
                code: None,
                duration_ms: t0.elapsed().as_millis() as u64,
                truncated,
                interrupted: true,
            })
        }
        AbortReason::Cancelled | AbortReason::TimedOut => {
            // The shared terminal may now belong to a different foreground program.
            let (partial, truncated) = capture.map_or((String::new(), false), BastionCapture::finish);
            let reason = match abort {
                AbortReason::Cancelled => "采集已取消".to_string(),
                AbortReason::TimedOut => format!("命令超时（{timeout_secs}s）"),
                _ => unreachable!(),
            };
            let output = if partial.is_empty() {
                format!("{reason}；采集已停止，请在终端核实远端进程状态")
            } else {
                format!("{partial}\n{reason}；采集已停止，请在终端核实远端进程状态")
            };
            Ok(ExecResult {
                output,
                code: None,
                duration_ms: t0.elapsed().as_millis() as u64,
                truncated,
                interrupted: true,
            })
        }
    }
}

/// Execute `cmd` over an existing SSH interactive PTY channel using nonce-bounded markers.
pub(crate) async fn exec_via_single_pty(
    target: BastionTarget,
    cmd: &str,
    timeout_secs: u64,
    cancel: &CancellationToken,
) -> Result<ExecResult, String> {
    exec_via_single_pty_with_writer(
        &*target.writer,
        &target.lock,
        &target.tap,
        cmd,
        timeout_secs,
        cancel,
    )
    .await
}

pub(crate) async fn exec_via_single_pty_with_writer<W: PtyByteWriter>(
    writer: &W,
    lock: &Arc<tokio::sync::Mutex<()>>,
    tap: &BastionTap,
    cmd: &str,
    timeout_secs: u64,
    cancel: &CancellationToken,
) -> Result<ExecResult, String> {
    let t0 = Instant::now();
    if cancel.is_cancelled() {
        return Ok(ExecResult {
            output: "命令已取消（未发送到远端）".into(),
            code: None,
            duration_ms: 0,
            truncated: false,
            interrupted: true,
        });
    }

    let nonce = generate_nonce()?;
    let begin_marker = format!("__CONCH_B_{nonce}__");
    let end_prefix = format!("__CONCH_E_{nonce}__:");
    let wrapped = build_wrapped_command(cmd, &nonce)?;

    let deadline = tokio::time::sleep(Duration::from_secs(timeout_secs.max(1)));
    tokio::pin!(deadline);

    // Serialize concurrent probes/commands on the single interactive PTY while staying
    // immediately responsive to cancellation or timeout while queued.
    let _serial_guard = tokio::select! {
        biased;
        _ = cancel.cancelled() => {
            return Ok(ExecResult {
                output: "命令已取消（未发送到远端）".into(),
                code: None,
                duration_ms: t0.elapsed().as_millis() as u64,
                truncated: false,
                interrupted: true,
            });
        }
        _ = &mut deadline => {
            return Ok(ExecResult {
                output: format!("命令等待单通道锁超时（{timeout_secs}s，未发送到远端）"),
                code: None,
                duration_ms: t0.elapsed().as_millis() as u64,
                truncated: false,
                interrupted: true,
            });
        }
        guard = lock.lock() => guard,
    };

    let (tx, mut rx) = mpsc::unbounded_channel::<String>();
    let _tap_guard = TapGuard::install(tap, tx)?;

    let write_res = tokio::select! {
        biased;
        _ = cancel.cancelled() => Err(AbortReason::Cancelled),
        _ = &mut deadline => Err(AbortReason::TimedOut),
        res = writer.write_bytes(wrapped.as_bytes()) => res.map_err(AbortReason::Io),
    };
    if let Err(abort) = write_res {
        return finish_aborted(abort, timeout_secs, None, t0);
    }

    let mut capture = BastionCapture::new(&begin_marker, &end_prefix);
    let outcome = loop {
        tokio::select! {
            biased;
            _ = cancel.cancelled() => break Err(AbortReason::Cancelled),
            _ = &mut deadline => break Err(AbortReason::TimedOut),
            chunk = rx.recv() => match chunk {
                Some(text) => {
                    if let Some(code) = capture.feed(&text) {
                        break Ok(code);
                    }
                }
                None => break Err(AbortReason::Disconnected),
            }
        }
    };

    match outcome {
        Ok(code) => {
            let (output, truncated) = capture.finish();
            Ok(ExecResult {
                output,
                code,
                duration_ms: t0.elapsed().as_millis() as u64,
                truncated,
                interrupted: false,
            })
        }
        Err(abort) => finish_aborted(abort, timeout_secs, Some(capture), t0),
    }
}
