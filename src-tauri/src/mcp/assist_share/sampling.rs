use super::{
    checks::{decode, Runner},
    now_epoch_ms, select, Resource,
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
}

pub(super) struct Job {
    progress: Arc<Mutex<Progress>>,
    task: JoinHandle<()>,
}

impl Drop for Job {
    fn drop(&mut self) {
        self.task.abort()
    }
}

impl Job {
    fn snapshot(&self, cancel: bool) -> Result<Value, String> {
        let mut progress = self.progress.lock().map_err(|_| MISSING)?;
        if progress.state == "running" {
            if cancel {
                progress.state = "cancelled";
                self.task.abort();
            } else if self.task.is_finished() {
                progress.state = "failed";
            }
        }
        Ok(json!(&*progress))
    }
}

// 控制端重新打开工作台后仍可查看进度或取消同一任务。
pub(super) fn current(active: &Mutex<Option<Job>>) -> Result<Option<Value>, String> {
    active
        .lock()
        .map_err(|_| MISSING)?
        .as_ref()
        .map(|job| job.snapshot(false))
        .transpose()
}

pub(super) fn request(
    active: &Mutex<Option<Job>>,
    runner: Arc<Runner>,
    args: &Value,
) -> Result<Value, String> {
    static SEQUENCE: AtomicU64 = AtomicU64::new(1);
    let req = decode::<Request>(args)?;
    let mut current = active.lock().map_err(|_| MISSING)?;
    match req {
        Request::Start {
            targets,
            samples,
            interval_secs,
        } => {
            let (count, interval) = (samples.unwrap_or(6), interval_secs.unwrap_or(5));
            if !(1..=60).contains(&count) || !(2..=60).contains(&interval) {
                return Err("Invalid sampling interval or count / 采样次数或间隔超出范围".into());
            }
            let selected = select(&runner.resources, &targets)?;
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
            }));
            let task = tokio::spawn(collect(
                progress.clone(),
                runner,
                selected,
                count,
                Duration::from_secs(interval),
            ));
            current.insert(Job { progress, task }).snapshot(false)
        }
        Request::Status { job_id } | Request::Cancel { job_id } => {
            let job = current.as_ref().ok_or(MISSING)?;
            if job.progress.lock().map_err(|_| MISSING)?.job_id != job_id {
                return Err(MISSING.into());
            }
            job.snapshot(matches!(req, Request::Cancel { .. }))
        }
    }
}

async fn collect(
    progress: Arc<Mutex<Progress>>,
    runner: Arc<Runner>,
    resources: Vec<Resource>,
    count: u32,
    interval: Duration,
) {
    for sample in 1..=count {
        if sample > 1 {
            tokio::time::sleep(interval).await;
        }
        let mut responses = stream::iter(
            resources
                .iter()
                .map(|r| runner.check(r, "overview"))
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
            // 最近 16 份结果足够展示一轮，限制会话内存和单次回包体积。
            if status.results.len() == 16 {
                status.results.pop_front();
            }
            status.results.push_back(row);
            while status.results.len() > 1 && json!(status.results).to_string().len() > 48 * 1024 {
                status.results.pop_front();
            }
        }
    }
    if let Ok(mut status) = progress.lock() {
        if status.state == "running" {
            status.state = "completed";
        }
    }
}
