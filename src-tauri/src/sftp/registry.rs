use super::TransferJob;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use tokio_util::sync::CancellationToken;

static TRANSFER_SEQ: AtomicU64 = AtomicU64::new(1);

pub(super) fn next_transfer_id() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let seq = TRANSFER_SEQ.fetch_add(1, Ordering::Relaxed);
    format!("{nanos:x}-{seq:x}")
}

pub(super) struct TransferTask {
    id: String,
    scope: String,
    cancel: CancellationToken,
    job: Arc<tokio::sync::Mutex<Option<TransferJob>>>,
    pub(super) running: bool,
    persistent_id: Option<String>,
}

#[derive(Default)]
pub(super) struct TransferRegistry {
    tasks: HashMap<String, TransferTask>,
    by_sid: HashMap<String, Vec<String>>,
}

// Active transports stay in memory; durable checkpoints are bound to the verified target.
// Multiple concurrent transfers may share one `sid`, keyed by unique transfer `id` with a `sid` index.
#[derive(Default)]
pub struct Transfers(pub(super) Mutex<TransferRegistry>);

impl Transfers {
    pub fn active_sessions(&self) -> Result<Vec<String>, String> {
        let reg = self.0.lock().map_err(|e| e.to_string())?;
        let mut sids = Vec::new();
        for (sid, ids) in &reg.by_sid {
            if ids
                .iter()
                .any(|id| reg.tasks.get(id).is_some_and(|t| t.running))
            {
                sids.push(sid.clone());
            }
        }
        Ok(sids)
    }

    pub fn has_running(&self, sid: &str) -> Result<bool, String> {
        let reg = self.0.lock().map_err(|e| e.to_string())?;
        Ok(reg
            .by_sid
            .get(sid)
            .is_some_and(|ids| ids.iter().any(|id| reg.tasks.get(id).is_some_and(|t| t.running))))
    }

    pub fn active_count_for_sid(&self, sid: &str) -> Result<usize, String> {
        let reg = self.0.lock().map_err(|e| e.to_string())?;
        Ok(reg
            .by_sid
            .get(sid)
            .map(|ids| {
                ids.iter()
                    .filter(|id| reg.tasks.get(*id).is_some_and(|t| t.running))
                    .count()
            })
            .unwrap_or(0))
    }

    pub fn is_job_running(&self, job_id: &str) -> Result<bool, String> {
        let reg = self.0.lock().map_err(|e| e.to_string())?;
        Ok(reg.tasks.values().any(|t| {
            t.running && (t.id == job_id || t.persistent_id.as_deref() == Some(job_id))
        }))
    }

    pub fn cancel_session(&self, sid: &str) -> Result<usize, String> {
        let reg = self.0.lock().map_err(|e| e.to_string())?;
        let mut count = 0;
        if let Some(ids) = reg.by_sid.get(sid) {
            for id in ids {
                if let Some(task) = reg.tasks.get(id) {
                    if task.running {
                        task.cancel.cancel();
                        count += 1;
                    }
                }
            }
        }
        Ok(count)
    }

    pub fn cancel_task(&self, id: &str) -> Result<bool, String> {
        let reg = self.0.lock().map_err(|e| e.to_string())?;
        if let Some(task) = reg.tasks.get(id) {
            task.cancel.cancel();
            return Ok(true);
        }
        for task in reg.tasks.values() {
            if task.running && task.persistent_id.as_deref() == Some(id) {
                task.cancel.cancel();
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub fn forget(&self, sid: &str) -> Result<(), String> {
        let mut reg = self.0.lock().map_err(|e| e.to_string())?;
        if let Some(ids) = reg.by_sid.remove(sid) {
            for id in ids {
                if let Some(task) = reg.tasks.remove(&id) {
                    task.cancel.cancel();
                }
            }
        }
        Ok(())
    }

    pub(super) fn register(
        &self,
        sid: &str,
        scope: &str,
        task_id: String,
        job: Arc<tokio::sync::Mutex<Option<TransferJob>>>,
        cancel: CancellationToken,
        persistent_id: Option<String>,
    ) -> Result<(), String> {
        let mut reg = self.0.lock().map_err(|e| e.to_string())?;
        if let Some(pid) = persistent_id.as_deref() {
            if reg
                .tasks
                .values()
                .any(|t| t.running && (t.id == pid || t.persistent_id.as_deref() == Some(pid)))
            {
                return Err("此传输正在另一个标签执行".into());
            }
        }
        if reg.tasks.get(&task_id).is_some_and(|t| t.running) {
            return Err("此传输正在执行中".into());
        }
        reg.tasks.insert(
            task_id.clone(),
            TransferTask {
                id: task_id.clone(),
                scope: scope.to_owned(),
                cancel,
                job,
                running: true,
                persistent_id,
            },
        );
        let TransferRegistry { tasks, by_sid } = &mut *reg;
        let list = by_sid.entry(sid.to_owned()).or_default();
        if !list.contains(&task_id) {
            list.push(task_id);
        }
        if list.len() > 32 {
            let mut drop_ids = Vec::new();
            for id in list.iter() {
                if list.len() - drop_ids.len() <= 16 {
                    break;
                }
                if tasks.get(id).is_some_and(|t| !t.running) {
                    drop_ids.push(id.clone());
                }
            }
            for id in drop_ids {
                list.retain(|x| x != &id);
                tasks.remove(&id);
            }
        }
        Ok(())
    }

    pub(super) fn set_persistent_id(&self, task_id: &str, persistent_id: String) -> Result<(), String> {
        let mut reg = self.0.lock().map_err(|e| e.to_string())?;
        if let Some(task) = reg.tasks.get_mut(task_id) {
            task.persistent_id = Some(persistent_id);
        }
        Ok(())
    }

    pub(super) fn finish(&self, task_id: &str) -> Result<(), String> {
        let mut reg = self.0.lock().map_err(|e| e.to_string())?;
        if let Some(task) = reg.tasks.get_mut(task_id) {
            task.running = false;
        }
        Ok(())
    }

    pub(super) fn latest_retry_job(
        &self,
        sid: &str,
        scope: &str,
    ) -> Result<Arc<tokio::sync::Mutex<Option<TransferJob>>>, String> {
        let reg = self.0.lock().map_err(|e| e.to_string())?;
        let ids = reg
            .by_sid
            .get(sid)
            .ok_or("当前文件账号没有可重试的传输")?;
        ids.iter()
            .rev()
            .filter_map(|id| reg.tasks.get(id))
            .find(|t| !t.running && t.scope == scope)
            .map(|t| Arc::clone(&t.job))
            .ok_or_else(|| "当前文件账号没有可重试的传输".into())
    }
}
