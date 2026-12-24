//! One durable timeline for transfer results; live permits are never restored after restart.
use crate::{pty::SessionManager, store::Store};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tauri::State;
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

pub const CONFIG_SETTING_KEY: &str = "sftp.transfer_queue.config.v1";

fn default_max_global() -> usize {
    2
}
fn default_max_per_host() -> usize {
    2
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TransferQueueConfig {
    #[serde(default = "default_max_global")]
    pub max_global: usize,
    #[serde(default = "default_max_per_host")]
    pub max_per_host: usize,
    #[serde(default)]
    pub rate_limit_kbps: u64,
}

impl Default for TransferQueueConfig {
    fn default() -> Self {
        Self {
            max_global: default_max_global(),
            max_per_host: default_max_per_host(),
            rate_limit_kbps: 0,
        }
    }
}

impl TransferQueueConfig {
    pub fn clamped(self) -> Self {
        Self {
            max_global: self.max_global.clamp(1, 6),
            max_per_host: self.max_per_host.clamp(1, 4),
            rate_limit_kbps: self.rate_limit_kbps.min(1_048_576),
        }
    }
}

struct LimiterState {
    rate_kbps: u64,
    rate_bps: u64,
    tokens: f64,
    last_refill: Instant,
}

/// Per-transfer in-place pause/resume gate woken immediately on resume or cancellation.
#[derive(Default)]
pub struct PauseGate {
    paused: std::sync::atomic::AtomicBool,
    notify: Notify,
}

impl PauseGate {
    pub fn set_paused(&self, paused: bool) {
        self.paused.store(paused, std::sync::atomic::Ordering::SeqCst);
        self.notify.notify_waiters();
    }

    pub fn is_paused(&self) -> bool {
        self.paused.load(std::sync::atomic::Ordering::SeqCst)
    }

    pub async fn wait_if_paused(&self, cancel: &CancellationToken) -> Result<(), String> {
        while self.is_paused() {
            if cancel.is_cancelled() {
                return Err("已取消传输，断点保留".into());
            }
            let notified = self.notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if !self.is_paused() {
                break;
            }
            tokio::select! {
                biased;
                _ = cancel.cancelled() => return Err("已取消传输，断点保留".into()),
                _ = notified => {}
            }
        }
        Ok(())
    }
}

/// Shared async token-bucket bandwidth limiter that respects live rate updates,
/// optional per-transfer pause gates, and wakes immediately upon cancellation.
pub struct BandwidthLimiter {
    state: Arc<Mutex<LimiterState>>,
    rate_changed: Arc<Notify>,
    pause_gate: Option<Arc<PauseGate>>,
}

impl BandwidthLimiter {
    pub fn new(rate_limit_kbps: u64) -> Self {
        let clamped = rate_limit_kbps.min(1_048_576);
        Self {
            state: Arc::new(Mutex::new(LimiterState {
                rate_kbps: clamped,
                rate_bps: clamped.saturating_mul(1024),
                tokens: 0.0,
                last_refill: Instant::now(),
            })),
            rate_changed: Arc::new(Notify::new()),
            pause_gate: None,
        }
    }

    pub fn with_pause_gate(&self, gate: Arc<PauseGate>) -> Self {
        Self {
            state: Arc::clone(&self.state),
            rate_changed: Arc::clone(&self.rate_changed),
            pause_gate: Some(gate),
        }
    }

    pub fn rate_kbps(&self) -> u64 {
        self.state.lock().map(|s| s.rate_kbps).unwrap_or(0)
    }

    pub fn set_rate_kbps(&self, rate_limit_kbps: u64) {
        let clamped = rate_limit_kbps.min(1_048_576);
        let rate_bps = clamped.saturating_mul(1024);
        if let Ok(mut s) = self.state.lock() {
            s.rate_kbps = clamped;
            s.rate_bps = rate_bps;
            s.last_refill = Instant::now();
            if rate_bps == 0 {
                s.tokens = 0.0;
            } else {
                let max_burst = (rate_bps as f64 * 0.1).clamp(1.0, 65_536.0);
                s.tokens = s.tokens.min(max_burst);
            }
        }
        self.rate_changed.notify_waiters();
    }

    /// Adaptive read/write chunk size so throttled transfers report smooth progress.
    pub fn suggested_chunk_size(&self, default_size: usize) -> usize {
        let rate_bps = self.state.lock().map(|s| s.rate_bps).unwrap_or(0);
        if rate_bps == 0 {
            default_size
        } else {
            (rate_bps / 8).clamp(4096, default_size as u64) as usize
        }
    }

    pub async fn consume(&self, bytes: usize, cancel: &CancellationToken) -> Result<(), String> {
        if let Some(gate) = &self.pause_gate {
            gate.wait_if_paused(cancel).await?;
        }
        if bytes == 0 {
            return Ok(());
        }
        let mut remaining = bytes;
        while remaining > 0 {
            if cancel.is_cancelled() {
                return Err("已取消传输，断点保留".into());
            }
            let changed = self.rate_changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            let wait_dur = {
                let mut s = self.state.lock().map_err(|e| e.to_string())?;
                if s.rate_bps == 0 {
                    return Ok(());
                }
                let now = Instant::now();
                let elapsed = now.saturating_duration_since(s.last_refill).as_secs_f64();
                s.last_refill = now;
                let max_burst = (s.rate_bps as f64 * 0.1).clamp(1.0, 65_536.0);
                s.tokens = (s.tokens + elapsed * s.rate_bps as f64).min(max_burst);
                if s.tokens >= 1.0 {
                    let take = (s.tokens.floor() as usize).min(remaining);
                    s.tokens -= take as f64;
                    remaining -= take;
                    if remaining == 0 {
                        return Ok(());
                    }
                }
                let needed = (remaining as f64 - s.tokens).max(1.0);
                let wait_secs = (needed / s.rate_bps as f64).clamp(0.002, 0.25);
                Duration::from_secs_f64(wait_secs)
            };
            tokio::select! {
                biased;
                _ = cancel.cancelled() => return Err("已取消传输，断点保留".into()),
                _ = changed => {}
                _ = tokio::time::sleep(wait_dur) => {}
            }
        }
        Ok(())
    }
}

struct SlotState {
    config: TransferQueueConfig,
    hydrated: bool,
    active_global: usize,
    active_hosts: HashMap<String, usize>,
}

struct SlotManager {
    state: Mutex<SlotState>,
    notify: Notify,
}

pub struct SlotGuard {
    slots: Arc<SlotManager>,
    host: String,
}

impl Drop for SlotGuard {
    fn drop(&mut self) {
        if let Ok(mut state) = self.slots.state.lock() {
            state.active_global = state.active_global.saturating_sub(1);
            if let Some(count) = state.active_hosts.get_mut(&self.host) {
                *count = count.saturating_sub(1);
                if *count == 0 {
                    state.active_hosts.remove(&self.host);
                }
            }
        }
        self.slots.notify.notify_waiters();
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Record {
    pub id: String,
    pub scope: String,
    pub server: String,
    pub account: String,
    pub protocol: String,
    pub direction: String,
    pub destination: String,
    pub phase: String,
    pub transferred: u64,
    pub total: u64,
    pub done: usize,
    pub items: usize,
    pub speed: u64,
    pub error: Option<String>,
    pub updated_at: u64,
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

impl Record {
    pub fn new(
        id: String,
        scope: String,
        server: String,
        account: String,
        protocol: &str,
        direction: &str,
        destination: String,
    ) -> Self {
        Self {
            id,
            scope,
            server,
            account,
            protocol: protocol.into(),
            direction: direction.into(),
            destination,
            phase: "queued".into(),
            transferred: 0,
            total: 0,
            done: 0,
            items: 0,
            speed: 0,
            error: None,
            updated_at: now(),
        }
    }

    fn save(&self, store: &Store) -> Result<(), String> {
        store
            .conn
            .execute(
                "INSERT INTO transfer_records(id, record_json) VALUES (?1,?2) ON CONFLICT(id) DO UPDATE SET record_json=excluded.record_json",
                rusqlite::params![self.id, serde_json::to_string(self).map_err(|e| e.to_string())?],
            )
            .map_err(|e| format!("传输记录保存失败：{e}"))?;
        Ok(())
    }
}

struct Active {
    record: Record,
    sid: String,
    cancel: CancellationToken,
    pause_gate: Arc<PauseGate>,
    started: Option<(Instant, u64)>,
}

pub struct Queue {
    active: Mutex<HashMap<String, Active>>,
    slots: Arc<SlotManager>,
    limiter: Arc<BandwidthLimiter>,
}

impl Default for Queue {
    fn default() -> Self {
        let config = TransferQueueConfig::default();
        Self {
            active: Mutex::new(HashMap::new()),
            slots: Arc::new(SlotManager {
                state: Mutex::new(SlotState {
                    config,
                    hydrated: false,
                    active_global: 0,
                    active_hosts: HashMap::new(),
                }),
                notify: Notify::new(),
            }),
            limiter: Arc::new(BandwidthLimiter::new(config.rate_limit_kbps)),
        }
    }
}

pub struct Run<'a> {
    queue: &'a Queue,
    pub id: String,
}

impl Drop for Run<'_> {
    fn drop(&mut self) {
        if let Ok(mut a) = self.queue.active.lock() {
            a.remove(&self.id);
        }
    }
}

impl Queue {
    pub fn limiter(&self) -> Arc<BandwidthLimiter> {
        Arc::clone(&self.limiter)
    }

    pub fn limiter_for(&self, id: &str) -> Arc<BandwidthLimiter> {
        let gate = self
            .active
            .lock()
            .ok()
            .and_then(|g| g.get(id).map(|a| Arc::clone(&a.pause_gate)));
        match gate {
            Some(g) => Arc::new(self.limiter.with_pause_gate(g)),
            None => Arc::clone(&self.limiter),
        }
    }

    pub fn config(&self) -> TransferQueueConfig {
        self.slots
            .state
            .lock()
            .map(|s| s.config)
            .unwrap_or_default()
    }

    /// Lazy-load persisted config from SQLite on first store access.
    pub fn hydrate_from_store(&self, store: &Store) {
        let already = self
            .slots
            .state
            .lock()
            .map(|s| s.hydrated)
            .unwrap_or(true);
        if already {
            return;
        }
        let loaded = store
            .setting_get(CONFIG_SETTING_KEY)
            .ok()
            .flatten()
            .and_then(|raw| serde_json::from_str::<TransferQueueConfig>(&raw).ok())
            .map(TransferQueueConfig::clamped);
        let applied = {
            let Ok(mut state) = self.slots.state.lock() else {
                return;
            };
            if state.hydrated {
                return;
            }
            state.hydrated = true;
            if let Some(cfg) = loaded {
                state.config = cfg;
                Some(cfg)
            } else {
                None
            }
        };
        if let Some(cfg) = applied {
            self.limiter.set_rate_kbps(cfg.rate_limit_kbps);
            self.slots.notify.notify_waiters();
        }
    }

    /// Update live concurrency & rate limits in memory without touching SQLite.
    pub fn set_config(&self, config: TransferQueueConfig) -> TransferQueueConfig {
        let clamped = config.clamped();
        if let Ok(mut state) = self.slots.state.lock() {
            state.config = clamped;
            state.hydrated = true;
        }
        self.limiter.set_rate_kbps(clamped.rate_limit_kbps);
        self.slots.notify.notify_waiters();
        clamped
    }

    /// Persist and immediately apply new concurrency & bandwidth limits.
    pub fn update_config(
        &self,
        store: &Store,
        config: TransferQueueConfig,
    ) -> Result<TransferQueueConfig, String> {
        let clamped = config.clamped();
        let json = serde_json::to_string(&clamped).map_err(|e| e.to_string())?;
        store.setting_set(CONFIG_SETTING_KEY, &json)?;
        Ok(self.set_config(clamped))
    }

    pub fn begin(
        &self,
        store: &Store,
        record: Record,
        sid: &str,
        cancel: CancellationToken,
    ) -> Result<Run<'_>, String> {
        self.hydrate_from_store(store);
        let mut active = self.active.lock().map_err(|e| e.to_string())?;
        if active.contains_key(&record.id) {
            return Err("此任务已在传输队列中".into());
        }
        record.save(store)?;
        let id = record.id.clone();
        active.insert(
            id.clone(),
            Active {
                record,
                sid: sid.into(),
                cancel,
                pause_gate: Arc::new(PauseGate::default()),
                started: None,
            },
        );
        Ok(Run { queue: self, id })
    }

    pub async fn acquire(
        &self,
        host: &str,
        cancel: &CancellationToken,
    ) -> Result<SlotGuard, String> {
        loop {
            if cancel.is_cancelled() {
                return Err("已取消排队".into());
            }
            let notified = self.slots.notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            {
                let mut state = self.slots.state.lock().map_err(|e| e.to_string())?;
                let host_active = state.active_hosts.get(host).copied().unwrap_or(0);
                if state.active_global < state.config.max_global
                    && host_active < state.config.max_per_host
                {
                    state.active_global += 1;
                    *state.active_hosts.entry(host.to_owned()).or_insert(0) += 1;
                    return Ok(SlotGuard {
                        slots: Arc::clone(&self.slots),
                        host: host.to_owned(),
                    });
                }
            }
            tokio::select! {
                biased;
                _ = cancel.cancelled() => return Err("已取消排队".into()),
                _ = notified => {}
            }
        }
    }

    pub fn clear_finished(&self, store: &mut Store) -> Result<usize, String> {
        let active_ids: HashSet<String> = self
            .active
            .lock()
            .map_err(|e| e.to_string())?
            .keys()
            .cloned()
            .collect();
        let tx = store.conn.transaction().map_err(|e| e.to_string())?;
        let candidate_ids: Vec<String> = {
            let mut stmt = tx
                .prepare(
                    "SELECT id FROM transfer_records WHERE json_extract(record_json,'$.phase') = 'complete'",
                )
                .map_err(|e| e.to_string())?;
            let ids = stmt
                .query_map([], |r| r.get::<_, String>(0))
                .map_err(|e| e.to_string())?
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| e.to_string())?;
            ids
        };
        let mut deleted = 0usize;
        for id in candidate_ids {
            if active_ids.contains(&id) {
                continue;
            }
            deleted += tx
                .execute("DELETE FROM transfer_records WHERE id=?1", [&id])
                .map_err(|e| e.to_string())?;
        }
        tx.commit().map_err(|e| e.to_string())?;
        Ok(deleted)
    }
}

impl Run<'_> {
    pub fn progress(&self, phase: &str, bytes: u64, total: u64, done: usize, items: usize) {
        if let Ok(mut active) = self.queue.active.lock() {
            if let Some(a) = active.get_mut(&self.id) {
                if a.cancel.is_cancelled() {
                    return;
                }
                if phase == "transferring" && a.started.is_none() {
                    a.started = Some((Instant::now(), bytes));
                }
                let started = a.started.unwrap_or_else(|| (Instant::now(), bytes));
                a.record.phase = phase.into();
                a.record.transferred = bytes;
                a.record.total = total;
                a.record.done = done;
                a.record.items = items;
                a.record.speed = if phase == "transferring" {
                    (bytes.saturating_sub(started.1) as f64
                        / started.0.elapsed().as_secs_f64().max(0.001)) as u64
                } else {
                    0
                };
                a.record.updated_at = now();
            }
        }
    }

    pub fn destination(&self, path: &str) {
        if let Ok(mut a) = self.queue.active.lock() {
            if let Some(a) = a.get_mut(&self.id) {
                a.record.destination = path.into();
            }
        }
    }

    pub fn set_protocol(&self, protocol: &str) {
        if let Ok(mut a) = self.queue.active.lock() {
            if let Some(a) = a.get_mut(&self.id) {
                a.record.protocol = protocol.into();
                a.record.updated_at = now();
            }
        }
    }

    pub fn save(&self, store: &Store) -> Result<(), String> {
        let a = self.queue.active.lock().map_err(|e| e.to_string())?;
        a.get(&self.id)
            .ok_or("传输任务已结束")?
            .record
            .save(store)
    }

    pub fn finish(
        &self,
        store: &Store,
        error: Option<&str>,
        cancelled: bool,
    ) -> Result<(), String> {
        let mut a = self.queue.active.lock().map_err(|e| e.to_string())?;
        let a = a.get_mut(&self.id).ok_or("传输任务已结束")?;
        a.record.phase = match error {
            _ if cancelled => "cancelled",
            None => "complete",
            Some(e) if e.to_lowercase().contains("permission denied") || e.contains("权限") => {
                "permission"
            }
            Some(e) if e.contains("同名") || e.contains("已存在") => "conflict",
            Some(_) => "interrupted",
        }
        .into();
        a.record.error = error.map(str::to_owned);
        a.record.speed = 0;
        a.record.updated_at = now();
        a.record.save(store)
    }
}

pub fn ssh_identity(scope: &str) -> Result<(String, String, String), String> {
    let v: Vec<serde_json::Value> = serde_json::from_str(scope).map_err(|_| "无法识别传输主机")?;
    if v.len() != 6 || v[0] != "ssh" {
        return Err("无法识别传输主机".into());
    }
    let host = v[2].as_str().ok_or("缺少传输主机")?;
    let port = v[3].as_u64().ok_or("缺少传输端口")?;
    let account = v[4].as_str().ok_or("缺少传输账号")?;
    Ok((
        format!("{host}:{port}"),
        account.into(),
        format!("ssh:{host}:{port}"),
    ))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Row {
    #[serde(flatten)]
    record: Record,
    sid: Option<String>,
    active: bool,
    resumable: bool,
}

#[tauri::command]
pub fn transfer_queue_list(
    queue: State<'_, Queue>,
    store: State<'_, Mutex<Store>>,
    mgr: State<'_, SessionManager>,
) -> Result<Vec<Row>, String> {
    let sessions = mgr
        .session_labels()?
        .into_iter()
        .filter_map(|(sid, _)| mgr.sftp_binding(&sid).ok().map(|binding| (sid, binding.scope)))
        .collect::<Vec<_>>();
    let store = store.lock().map_err(|e| e.to_string())?;
    queue.hydrate_from_store(&store);
    import_legacy(&store)?;
    list(&queue, &store, &sessions)
}

#[tauri::command]
pub fn transfer_queue_config_get(
    queue: State<'_, Queue>,
    store: State<'_, Mutex<Store>>,
) -> Result<TransferQueueConfig, String> {
    let store = store.lock().map_err(|e| e.to_string())?;
    queue.hydrate_from_store(&store);
    Ok(queue.config())
}

#[tauri::command]
pub fn transfer_queue_config_set(
    queue: State<'_, Queue>,
    store: State<'_, Mutex<Store>>,
    config: TransferQueueConfig,
) -> Result<TransferQueueConfig, String> {
    let store = store.lock().map_err(|e| e.to_string())?;
    queue.update_config(&store, config)
}

#[tauri::command]
pub fn transfer_queue_clear_finished(
    queue: State<'_, Queue>,
    store: State<'_, Mutex<Store>>,
) -> Result<usize, String> {
    let mut store = store.lock().map_err(|e| e.to_string())?;
    queue.clear_finished(&mut store)
}

fn import_legacy(store: &Store) -> Result<(), String> {
    let mut statement = store
        .conn
        .prepare("SELECT id,scope,job_json FROM sftp_jobs WHERE id NOT IN (SELECT id FROM transfer_records)")
        .map_err(|e| e.to_string())?;
    let jobs = statement
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    for (id, scope, json) in jobs {
        let Ok((server, account, _)) = ssh_identity(&scope) else {
            continue;
        };
        let value: serde_json::Value = serde_json::from_str(&json).unwrap_or_default();
        let upload = value["uploading"].as_bool().unwrap_or(true);
        let empty = vec![];
        let items = value["items"].as_array().unwrap_or(&empty);
        let destination = items
            .first()
            .and_then(|i| i[if upload { "remote" } else { "local" }].as_str())
            .unwrap_or("")
            .to_string();
        let mut record = Record::new(
            id,
            scope,
            server,
            account,
            "SFTP",
            if upload { "upload" } else { "download" },
            destination,
        );
        record.phase = "interrupted".into();
        record.items = items.len();
        record.done = (value["done"].as_u64().unwrap_or(0) as usize).min(items.len());
        record.total = items
            .iter()
            .filter_map(|i| i["size"].as_u64())
            .fold(0_u64, u64::saturating_add);
        record.error = Some(
            if items.is_empty() {
                "原传输记录不完整，已保留；请重新选择文件。"
            } else {
                "保留的未完成传输；继续前会校验断点"
            }
            .into(),
        );
        record.save(store)?;
    }
    Ok(())
}

fn list(queue: &Queue, store: &Store, sessions: &[(String, String)]) -> Result<Vec<Row>, String> {
    let mut stmt = store
        .conn
        .prepare("SELECT record_json FROM transfer_records WHERE json_extract(record_json,'$.phase') != 'complete' OR rowid IN (SELECT rowid FROM transfer_records WHERE json_extract(record_json,'$.phase') = 'complete' ORDER BY rowid DESC LIMIT 100) ORDER BY rowid DESC")
        .map_err(|e| e.to_string())?;
    let saved = stmt
        .query_map([], |r| r.get::<_, String>(0))
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    let active = queue.active.lock().map_err(|e| e.to_string())?;
    saved
        .iter()
        .map(|json| {
            let mut record: Record =
                serde_json::from_str(json).map_err(|_| "传输记录损坏；原记录已保留")?;
            let running = active.get(&record.id);
            if let Some(a) = running {
                record = a.record.clone();
            } else if ["queued", "scanning", "transferring", "paused", "cancelling"]
                .contains(&record.phase.as_str())
            {
                record.phase = "interrupted".into();
                record.speed = 0;
                record.error = Some("连接或应用已结束；不会自动重放传输".into());
            }
            let resumable = matches!(record.protocol.as_str(), "SFTP" | "SCP")
                && record.phase != "complete"
                && store
                    .conn
                    .query_row(
                        "SELECT EXISTS(SELECT 1 FROM sftp_jobs WHERE id=?1 AND scope=?2)",
                        rusqlite::params![record.id, record.scope],
                        |r| r.get::<_, bool>(0),
                    )
                    .map_err(|e| e.to_string())?;
            let sid = running.map(|a| a.sid.clone()).or_else(|| {
                let matches = || sessions.iter().filter(|(_, scope)| *scope == record.scope);
                matches()
                    .find(|(sid, _)| !active.values().any(|a| a.sid == *sid))
                    .or_else(|| matches().next())
                    .map(|(sid, _)| sid.clone())
            });
            Ok(Row {
                record,
                sid,
                active: running.is_some(),
                resumable,
            })
        })
        .collect()
}

#[tauri::command]
pub fn transfer_queue_cancel(queue: State<'_, Queue>, id: String) -> Result<(), String> {
    if let Some(a) = queue.active.lock().map_err(|e| e.to_string())?.get_mut(&id) {
        a.pause_gate.set_paused(false);
        a.cancel.cancel();
        a.record.phase = "cancelling".into();
        a.record.speed = 0;
    }
    Ok(())
}

#[tauri::command]
pub fn sftp_pause(queue: State<'_, Queue>, id: String) -> Result<bool, String> {
    if let Some(a) = queue.active.lock().map_err(|e| e.to_string())?.get_mut(&id) {
        a.pause_gate.set_paused(true);
        a.record.phase = "paused".into();
        a.record.speed = 0;
        return Ok(true);
    }
    Ok(false)
}

#[tauri::command]
pub fn sftp_resume(queue: State<'_, Queue>, id: String) -> Result<bool, String> {
    if let Some(a) = queue.active.lock().map_err(|e| e.to_string())?.get_mut(&id) {
        a.pause_gate.set_paused(false);
        a.record.phase = "transferring".into();
        return Ok(true);
    }
    Ok(false)
}

#[tauri::command]
pub fn transfer_queue_forget(
    queue: State<'_, Queue>,
    store: State<'_, Mutex<Store>>,
    id: String,
) -> Result<(), String> {
    let mut store = store.lock().map_err(|e| e.to_string())?;
    let active = queue.active.lock().map_err(|e| e.to_string())?;
    if active.contains_key(&id) {
        return Err("请先取消此任务".into());
    }
    let tx = store.conn.transaction().map_err(|e| e.to_string())?;
    tx.execute("DELETE FROM transfer_records WHERE id=?1", [&id])
        .map_err(|e| e.to_string())?;
    tx.execute("DELETE FROM sftp_jobs WHERE id=?1", [&id])
        .map_err(|e| e.to_string())?;
    tx.commit().map_err(|e| e.to_string())
}
