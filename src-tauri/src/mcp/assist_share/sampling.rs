use super::{
    checks::{decode, limit_row, Runner},
    exec, now_epoch_ms, select, Resource,
};
use futures_util::{stream, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::VecDeque,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};
use tokio::task::JoinHandle;

const MISSING: &str = "Job not found in this session / 当前共享中没有此任务";
const BUSY: &str = "Sampling already in progress / 已有采样任务正在运行";

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum Request {
    Start {
        targets: Vec<String>,
        samples: Option<u32>,
        interval_secs: Option<u64>,
    },
    Status {
        job_id: u64,
    },
    Cancel {
        job_id: u64,
    },
}

#[derive(Serialize)]
struct Progress {
    job_id: u64,
    state: &'static str,
    completed: usize,
    total: usize,
    failed: usize,
    results: VecDeque<Value>,
    #[serde(skip)]
    buffered_bytes: usize,
}

pub(super) struct Job {
    command: Option<String>,
    progress: Arc<Mutex<Progress>>,
    task: JoinHandle<()>,
}

impl Drop for Job {
    fn drop(&mut self) {
        self.task.abort()
    }
}

impl Job {
    fn snapshot(&self, cancel: bool, after_seq: Option<usize>) -> Result<Value, String> {
        let mut progress = self.progress.lock().map_err(|_| MISSING)?;
        if progress.state == "running" {
            if cancel {
                progress.state = "cancelled";
                self.task.abort();
            } else if self.task.is_finished() {
                progress.state = "failed";
            }
        }
        match after_seq {
            Some(cursor) => progress.page(cursor),
            None => Ok(json!(&*progress)),
        }
    }
}

impl Progress {
    fn append(&mut self, mut row: Value, custom: bool) {
        let (limit, bytes) = if custom {
            (256, 512 * 1024)
        } else {
            (16, 48 * 1024)
        };
        limit_row(&mut row, 24 * 1024);
        self.buffered_bytes += row.to_string().len() + 1;
        self.results.push_back(row);
        while self.results.len() > limit || (self.results.len() > 1 && self.buffered_bytes > bytes)
        {
            if let Some(old) = self.results.pop_front() {
                self.buffered_bytes -= old.to_string().len() + 1;
            }
        }
    }

    // 每次轮询受单次 RPC 大小限制。游标过旧时显式报告缺失条数，避免误认采样连续。
    fn page(&self, after_seq: usize) -> Result<Value, String> {
        if after_seq > self.completed {
            return Err("Invalid result cursor / 结果游标超出范围".into());
        }
        let evicted = self.completed - self.results.len();
        let mut next = after_seq.max(evicted);
        let mut remaining = 48 * 1024;
        let mut rows = Vec::new();
        for row in self.results.iter().skip(next - evicted) {
            let size = row.to_string().len() + 1;
            if size > remaining {
                break;
            }
            remaining -= size;
            next += 1;
            rows.push(row);
        }
        Ok(json!({
            "job_id":self.job_id, "state":self.state, "completed":self.completed,
            "total":self.total, "failed":self.failed, "results":rows, "next_seq":next,
            "has_more":next < self.completed, "dropped":evicted.saturating_sub(after_seq)
        }))
    }
}

// 控制端重新打开工作台后仍可查看进度或取消同一任务。
pub(super) fn current(active: &Mutex<Option<Job>>) -> Result<Option<Value>, String> {
    active
        .lock()
        .map_err(|_| MISSING)?
        .as_ref()
        .map(|job| job.snapshot(false, None))
        .transpose()
}

pub(super) fn request(
    active: &Mutex<Option<Job>>,
    runner: Arc<Runner>,
    args: &Value,
) -> Result<Value, String> {
    handle(active, runner, decode(args)?, None, None)
}

pub(super) fn exec_request(
    active: &Mutex<Option<Job>>,
    runner: Arc<Runner>,
    input: exec::Request,
) -> Result<Value, String> {
    let (request, command, cursor) = match input {
        exec::Request::Start {
            targets,
            command,
            samples,
            interval_secs,
        } => (
            Request::Start {
                targets,
                samples: Some(samples),
                interval_secs: Some(interval_secs),
            },
            Some(command),
            0,
        ),
        exec::Request::Status { job_id, after_seq } => {
            (Request::Status { job_id }, None, after_seq)
        }
        exec::Request::Cancel { job_id } => (Request::Cancel { job_id }, None, 0),
    };
    handle(active, runner, request, command, Some(cursor))
}

fn handle(
    active: &Mutex<Option<Job>>,
    runner: Arc<Runner>,
    req: Request,
    command: Option<String>,
    cursor: Option<usize>,
) -> Result<Value, String> {
    static SEQUENCE: AtomicU64 = AtomicU64::new(1);
    let mut current = active.lock().map_err(|_| MISSING)?;
    match req {
        Request::Start {
            targets,
            samples,
            interval_secs,
        } => {
            let (count, interval) = (samples.unwrap_or(6), interval_secs.unwrap_or(5));
            let max = if command.is_some() { 120 } else { 60 };
            if !(1..=max).contains(&count) || !(2..=60).contains(&interval) {
                return Err("Invalid sampling interval or count / 采样次数或间隔超出范围".into());
            }
            let selected = if command.is_some() {
                exec::targets(&runner.resources, &targets)?
            } else {
                select(&runner.resources, &targets)?
            };
            if current.as_ref().is_some_and(|j| !j.task.is_finished()) {
                return Err(BUSY.into());
            }
            let progress = Arc::new(Mutex::new(Progress {
                job_id: SEQUENCE.fetch_add(1, Ordering::Relaxed),
                state: "running",
                completed: 0,
                total: selected.len() * count as usize,
                failed: 0,
                results: VecDeque::new(),
                buffered_bytes: 0,
            }));
            let task = tokio::spawn(collect(
                progress.clone(),
                runner,
                selected,
                count,
                Duration::from_secs(interval),
                command.clone(),
            ));
            current
                .insert(Job {
                    progress,
                    task,
                    command,
                })
                .snapshot(false, cursor)
        }
        Request::Status { job_id } | Request::Cancel { job_id } => {
            let job = current.as_ref().ok_or(MISSING)?;
            if job.progress.lock().map_err(|_| MISSING)?.job_id != job_id {
                return Err(MISSING.into());
            }
            let mut page = job.snapshot(matches!(req, Request::Cancel { .. }), cursor)?;
            if let Some(command) = &job.command {
                let rows = page["results"].as_array_mut().ok_or(MISSING)?;
                runner.filter_results(rows, command);
            }
            Ok(page)
        }
    }
}

async fn collect(
    progress: Arc<Mutex<Progress>>,
    runner: Arc<Runner>,
    resources: Vec<Resource>,
    count: u32,
    interval: Duration,
    command: Option<String>,
) {
    for sample in 1..=count {
        if sample > 1 {
            tokio::time::sleep(interval).await;
        }
        if !runner.live() {
            return;
        }
        let mut responses = stream::iter(
            resources
                .iter()
                .map(|r| runner.check(r, command.as_deref().unwrap_or("overview")))
                .collect::<Vec<_>>(),
        )
        .buffer_unordered(4);
        while let Some(mut row) = responses.next().await {
            let Ok(mut status) = progress.lock() else {
                return;
            };
            if status.state != "running" {
                return;
            }
            status.completed += 1;
            status.failed += usize::from(row["ok"] != true);
            row["sequence"] = json!(status.completed);
            row["sample"] = json!(sample);
            row["at_ms"] = json!(now_epoch_ms());
            status.append(row, command.is_some());
        }
    }
    if let Ok(mut status) = progress.lock() {
        if status.state == "running" {
            status.state = "completed";
        }
    }
}
