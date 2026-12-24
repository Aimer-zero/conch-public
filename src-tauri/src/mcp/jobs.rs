//! Async long-running diagnostic job engine for MCP (works in both Desktop and Headless CLI modes).
//!
//! Enables external AI clients to submit long-running SSH or local diagnostic jobs (up to 3600s),
//! poll live redacted output incrementally by byte offset or tail lines, list active/recent jobs,
//! and cancel running jobs cleanly without hitting synchronous 30s MCP tool timeouts.

use crate::redact::{redact_sensitive, LogBoundary};
use serde_json::{json, Value};
use std::{
    collections::VecDeque,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex,
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::io::AsyncReadExt;
use tokio_util::sync::CancellationToken;

pub const MAX_CONCURRENT_JOBS: usize = 8;
pub const MAX_RETAINED_JOBS: usize = 64;
pub const DEFAULT_JOB_TIMEOUT_SECS: u64 = 300;
pub const MAX_JOB_TIMEOUT_SECS: u64 = 3600;
pub const MAX_JOB_OUTPUT_BYTES: usize = 256 * 1024;
pub const DEFAULT_POLL_LIMIT_BYTES: usize = 16 * 1024;
pub const MAX_POLL_LIMIT_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobStatus {
    Running,
    Completed,
    Failed,
    Cancelled,
    TimedOut,
}

impl JobStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
            Self::TimedOut => "timed_out",
        }
    }

    pub fn is_terminal(self) -> bool {
        !matches!(self, Self::Running)
    }
}

#[derive(Debug, Clone)]
pub enum StreamExecOutcome {
    Completed(Option<i32>),
    TimedOut,
    Cancelled,
    Failed(String),
}

pub struct McpJobRecord {
    pub id: String,
    pub target: String,
    pub command: String,
    pub label: String,
    pub status: JobStatus,
    pub started_at_ms: u64,
    pub finished_at_ms: Option<u64>,
    pub exit_code: Option<i32>,
    pub error: Option<String>,
    // The prefix stays pageable; the rest of the byte budget follows the live stream.
    head: Vec<u8>,
    tail: VecDeque<u8>,
    boundary: LogBoundary,
    pub total_bytes_seen: usize,
    pub truncated: bool,
    pub max_output_bytes: usize,
    pub cancel: CancellationToken,
}

impl McpJobRecord {
    pub fn append_chunk(&mut self, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        self.total_bytes_seen = self.total_bytes_seen.saturating_add(bytes.len());
        let head_cap = self.max_output_bytes / 2;
        let head_len = bytes.len().min(head_cap - self.head.len());
        self.head.extend_from_slice(&bytes[..head_len]);
        let bytes = &bytes[head_len..];
        let tail_cap = self.max_output_bytes - head_cap;
        let overflow = (self.tail.len() + bytes.len()).saturating_sub(tail_cap);
        if overflow > 0 && !self.truncated {
            self.boundary.consume(&self.head);
            self.truncated = true;
        }
        let evicted = overflow.min(self.tail.len());
        let (front, back) = self.tail.as_slices();
        let n = evicted.min(front.len());
        self.boundary.consume(&front[..n]);
        self.boundary.consume(&back[..evicted - n]);
        self.tail.drain(..evicted);
        let skip = overflow - evicted;
        self.boundary.consume(&bytes[..skip]);
        self.tail.extend(&bytes[skip..]);
    }

    fn duration_ms(&self) -> u64 {
        let end = self.finished_at_ms.unwrap_or_else(now_ms);
        end.saturating_sub(self.started_at_ms)
    }

    fn summary_json(&self) -> Value {
        json!({
            "jobId": self.id,
            "label": self.label,
            "target": self.target,
            "command": redact_sensitive(&self.command),
            "status": self.status.as_str(),
            "exitCode": self.exit_code,
            "error": self.error.as_deref().map(redact_sensitive),
            "startedAtMs": self.started_at_ms,
            "finishedAtMs": self.finished_at_ms,
            "durationMs": self.duration_ms(),
            "bytesCaptured": self.head.len() + self.tail.len(),
            "totalBytesSeen": self.total_bytes_seen,
            "truncated": self.truncated,
        })
    }

    fn poll_json(&self, offset: usize, limit: usize, tail_lines: Option<usize>) -> Value {
        let end = self.total_bytes_seen;
        let tail_start = end - self.tail.len();
        let (base, raw) = if !self.truncated {
            let mut all = self.head.clone();
            all.extend(&self.tail);
            (0, all)
        } else if tail_lines.is_some() || offset >= self.head.len() {
            (tail_start, self.tail.iter().copied().collect())
        } else {
            (0, self.head.clone())
        };
        let (start, stop) = if let Some(lines) = tail_lines {
            let content = raw.strip_suffix(b"\n").unwrap_or(&raw);
            let start = if lines == 0 {
                raw.len()
            } else {
                content
                    .iter()
                    .enumerate()
                    .rev()
                    .filter(|(_, byte)| **byte == b'\n')
                    .nth(lines - 1)
                    .map_or(0, |(index, _)| index + 1)
            };
            (start, raw.len())
        } else {
            let mut start = offset.saturating_sub(base).min(raw.len());
            while start < raw.len() && (raw[start] & 0xc0) == 0x80 {
                start += 1;
            }
            let mut stop = start.saturating_add(limit).min(raw.len());
            while stop < raw.len() && stop > start && (raw[stop] & 0xc0) == 0x80 {
                stop -= 1;
            }
            if stop == start && start < raw.len() {
                stop = (start + limit).min(raw.len());
            }
            (start, stop)
        };
        let mut context = if base == 0 {
            Default::default()
        } else {
            self.boundary.clone()
        };
        context.note_format(&raw);
        context.consume(&raw[..start]);
        let mut text = context.redact_suffix(&raw[start..stop]);
        // A page boundary can bisect a token before the normal redactor recognizes it.
        if stop < raw.len() && stop > start && raw[stop - 1] != b'\n' {
            let rest = &raw[stop..];
            let lookahead = rest.iter().position(|&b| b == b'\n').unwrap_or(rest.len());
            let complete = context.redact_suffix(&raw[start..stop + lookahead]);
            if !complete.starts_with(&text) {
                let safe_len = text
                    .chars()
                    .zip(complete.chars())
                    .take_while(|(a, b)| a == b)
                    .map(|(c, _)| c.len_utf8())
                    .sum();
                text.truncate(safe_len);
                text.push_str("[REDACTED]");
            }
        }
        if tail_lines.is_some() {
            text = text.lines().collect::<Vec<_>>().join("\n");
        }
        let slice_start = base + start;
        let next_offset = base + stop;
        json!({
            "jobId": self.id,
            "label": self.label,
            "target": self.target,
            "status": self.status.as_str(),
            "exitCode": self.exit_code,
            "error": self.error.as_deref().map(redact_sensitive),
            "startedAtMs": self.started_at_ms,
            "finishedAtMs": self.finished_at_ms,
            "durationMs": self.duration_ms(),
            "bytesCaptured": self.head.len() + self.tail.len(),
            "tailStartOffset": if self.truncated { tail_start } else { 0 },
            "totalBytesSeen": self.total_bytes_seen,
            "truncated": self.truncated,
            "offset": slice_start,
            "nextOffset": next_offset,
            "hasMore": next_offset < end,
            "skippedBytes": if tail_lines.is_none() { base.saturating_sub(offset) } else { 0 },
            "output": text,
        })
    }

}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[derive(Clone)]
pub struct JobSink {
    record: Arc<Mutex<McpJobRecord>>,
}

pub struct MemoryJobReader {
    record: Arc<Mutex<McpJobRecord>>,
}

impl MemoryJobReader {
    pub fn snapshot(&self) -> (String, bool) {
        let Ok(guard) = self.record.lock() else {
            return (String::new(), false);
        };
        let mut all = guard.head.clone();
        all.extend(&guard.tail);
        (String::from_utf8_lossy(&all).to_string(), guard.truncated)
    }
}

impl JobSink {
    pub fn memory_pair(max_output_bytes: usize) -> (Self, MemoryJobReader) {
        let cap = max_output_bytes.clamp(4096, MAX_JOB_OUTPUT_BYTES);
        let rec = Arc::new(Mutex::new(McpJobRecord {
            id: "inline".into(),
            target: "inline".into(),
            command: String::new(),
            label: "inline".into(),
            status: JobStatus::Running,
            started_at_ms: now_ms(),
            finished_at_ms: None,
            exit_code: None,
            error: None,
            head: Vec::new(),
            tail: VecDeque::new(),
            boundary: LogBoundary::default(),
            total_bytes_seen: 0,
            truncated: false,
            max_output_bytes: cap,
            cancel: CancellationToken::new(),
        }));
        (
            Self {
                record: rec.clone(),
            },
            MemoryJobReader { record: rec },
        )
    }

    pub fn push(&self, bytes: &[u8]) {
        if let Ok(mut guard) = self.record.lock() {
            guard.append_chunk(bytes);
        }
    }

    pub fn finish(&self, outcome: StreamExecOutcome) {
        if let Ok(mut guard) = self.record.lock() {
            if guard.status.is_terminal() {
                return;
            }
            guard.finished_at_ms = Some(now_ms());
            match outcome {
                StreamExecOutcome::Completed(code) => {
                    guard.exit_code = code;
                    guard.status = JobStatus::Completed;
                }
                StreamExecOutcome::TimedOut => {
                    guard.status = JobStatus::TimedOut;
                    guard.error = Some("任务执行超时已自动中止".into());
                }
                StreamExecOutcome::Cancelled => {
                    guard.status = JobStatus::Cancelled;
                    guard.error = Some("任务已被取消".into());
                }
                StreamExecOutcome::Failed(err) => {
                    guard.status = JobStatus::Failed;
                    guard.error = Some(err);
                }
            }
        }
    }
}

pub struct McpJobManager {
    seq: AtomicU64,
    jobs: Mutex<VecDeque<Arc<Mutex<McpJobRecord>>>>,
}

impl Default for McpJobManager {
    fn default() -> Self {
        Self {
            seq: AtomicU64::new(1),
            jobs: Mutex::new(VecDeque::with_capacity(MAX_RETAINED_JOBS)),
        }
    }
}

impl McpJobManager {
    /// Register a new running job and return its metadata JSON, cancellation token, and output sink.
    pub fn register(
        &self,
        target: String,
        command: String,
        label: String,
        max_output_bytes: usize,
    ) -> Result<(Value, CancellationToken, JobSink), String> {
        let mut guard = self.jobs.lock().map_err(|e| e.to_string())?;
        let active_count = guard
            .iter()
            .filter(|j| j.lock().is_ok_and(|r| r.status == JobStatus::Running))
            .count();
        if active_count >= MAX_CONCURRENT_JOBS {
            return Err(format!(
                "并发异步任务已达上限（{MAX_CONCURRENT_JOBS} 个），请等待已有任务完成或调用 conch_job_cancel 取消。"
            ));
        }

        // Evict oldest finished records if capacity exceeded.
        while guard.len() >= MAX_RETAINED_JOBS {
            if let Some(pos) = guard
                .iter()
                .position(|j| j.lock().is_ok_and(|r| r.status.is_terminal()))
            {
                guard.remove(pos);
            } else {
                break;
            }
        }

        let seq = self.seq.fetch_add(1, Ordering::Relaxed);
        let id = format!("job-{seq}");
        let started_at_ms = now_ms();
        let cancel = CancellationToken::new();
        let cap = max_output_bytes.clamp(4096, MAX_JOB_OUTPUT_BYTES);
        let rec = Arc::new(Mutex::new(McpJobRecord {
            id: id.clone(),
            target: target.clone(),
            command,
            label: if label.is_empty() { id.clone() } else { label },
            status: JobStatus::Running,
            started_at_ms,
            finished_at_ms: None,
            exit_code: None,
            error: None,
            head: Vec::new(),
            tail: VecDeque::new(),
            boundary: Default::default(),
            total_bytes_seen: 0,
            truncated: false,
            max_output_bytes: cap,
            cancel: cancel.clone(),
        }));
        let initial = rec
            .lock()
            .map(|r| r.summary_json())
            .unwrap_or_else(|_| json!({ "jobId": id, "status": "running", "target": target }));
        guard.push_back(rec.clone());
        Ok((initial, cancel, JobSink { record: rec }))
    }

    pub fn poll(
        &self,
        job_id: &str,
        offset: usize,
        limit: usize,
        tail_lines: Option<usize>,
    ) -> Result<Value, String> {
        let rec = self.find(job_id)?;
        let guard = rec.lock().map_err(|e| e.to_string())?;
        Ok(guard.poll_json(offset, limit.clamp(256, MAX_POLL_LIMIT_BYTES), tail_lines))
    }

    pub fn cancel(&self, job_id: &str) -> Result<Value, String> {
        let rec = self.find(job_id)?;
        let mut guard = rec.lock().map_err(|e| e.to_string())?;
        if guard.status == JobStatus::Running {
            guard.cancel.cancel();
            guard.status = JobStatus::Cancelled;
            guard.finished_at_ms = Some(now_ms());
            guard.error = Some("任务已被用户/客户端取消".into());
        }
        Ok(guard.summary_json())
    }

    pub fn list(&self, status_filter: Option<&str>) -> Value {
        let filter = status_filter
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty());
        let records: Vec<Arc<Mutex<McpJobRecord>>> = self
            .jobs
            .lock()
            .map(|g| g.iter().rev().cloned().collect())
            .unwrap_or_default();
        let mut items = Vec::with_capacity(records.len());
        for rec in records {
            if let Ok(guard) = rec.lock() {
                if let Some(ref want) = filter {
                    if guard.status.as_str() != want {
                        continue;
                    }
                }
                items.push(guard.summary_json());
            }
        }
        json!({ "jobs": items })
    }

    pub fn cancel_all(&self) {
        if let Ok(guard) = self.jobs.lock() {
            for rec in guard.iter() {
                if let Ok(mut r) = rec.lock() {
                    if r.status == JobStatus::Running {
                        r.cancel.cancel();
                        r.status = JobStatus::Cancelled;
                        r.finished_at_ms = Some(now_ms());
                        r.error = Some("MCP 服务正在关闭，任务已取消".into());
                    }
                }
            }
        }
    }

    fn find(&self, job_id: &str) -> Result<Arc<Mutex<McpJobRecord>>, String> {
        let needle = job_id.trim();
        let guard = self.jobs.lock().map_err(|e| e.to_string())?;
        guard
            .iter()
            .find(|r| r.lock().is_ok_and(|rec| rec.id == needle))
            .cloned()
            .ok_or_else(|| format!("未找到异步任务：{needle}"))
    }
}

/// Execute a local shell command with live chunk streaming, process-group cleanup, and cancellation.
pub(crate) async fn exec_local_streaming(
    cmd: &str,
    timeout_secs: u64,
    cancel: CancellationToken,
    sink: JobSink,
) -> StreamExecOutcome {
    use std::process::Stdio;
    let mut command = tokio::process::Command::new(if cfg!(windows) {
        "powershell.exe"
    } else {
        "sh"
    });
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command
            .args(["-NoProfile", "-NonInteractive", "-Command"])
            .creation_flags(0x0800_0000);
    }
    #[cfg(unix)]
    command.arg("-c").process_group(0);
    let mut child = match command
        .arg(cmd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
    {
        Ok(c) => c,
        Err(e) => return StreamExecOutcome::Failed(format!("无法启动本地任务：{e}")),
    };
    let pid = child.id();
    let mut stdout = match child.stdout.take() {
        Some(s) => s,
        None => return StreamExecOutcome::Failed("无法读取本地任务 stdout".into()),
    };
    let mut stderr = match child.stderr.take() {
        Some(s) => s,
        None => return StreamExecOutcome::Failed("无法读取本地任务 stderr".into()),
    };

    let outcome = tokio::select! {
        biased;
        _ = cancel.cancelled() => StreamExecOutcome::Cancelled,
        _ = tokio::time::sleep(Duration::from_secs(timeout_secs)) => StreamExecOutcome::TimedOut,
        res = async {
            let mut out = [0u8; 8192];
            let mut err = [0u8; 8192];
            let (mut stdout_open, mut stderr_open) = (true, true);
            let mut status = None;
            while stdout_open || stderr_open || status.is_none() {
                tokio::select! {
                    n = stdout.read(&mut out), if stdout_open => {
                        match n {
                            Ok(0) => stdout_open = false,
                            Ok(n) => sink.push(&out[..n]),
                            Err(e) => return StreamExecOutcome::Failed(e.to_string()),
                        }
                    }
                    n = stderr.read(&mut err), if stderr_open => {
                        match n {
                            Ok(0) => stderr_open = false,
                            Ok(n) => sink.push(&err[..n]),
                            Err(e) => return StreamExecOutcome::Failed(e.to_string()),
                        }
                    }
                    st = child.wait(), if status.is_none() => {
                        match st {
                            Ok(s) => status = Some(s),
                            Err(e) => return StreamExecOutcome::Failed(e.to_string()),
                        }
                    }
                }
            }
            StreamExecOutcome::Completed(status.and_then(|s| s.code()))
        } => res,
    };

    if matches!(outcome, StreamExecOutcome::Cancelled | StreamExecOutcome::TimedOut) {
        if let Some(pid) = pid {
            #[cfg(unix)]
            crate::pty::kill_local_process_group(pid);
            #[cfg(windows)]
            crate::pty::kill_windows_process_tree(pid);
        }
        let _ = child.start_kill();
        let _ = tokio::time::timeout(Duration::from_secs(3), child.wait()).await;
    }
    outcome
}
