//! Generic continuous change & anomaly watcher (`conch_watch`, composite tool #2).
//!
//! Monitors 8 read-only target kinds reusing Conch's existing authorized engines:
//!   - `sql`          : Read-only SELECT result hash / numeric cell / row count
//!   - `logs`         : Incremental new log errors / query hits via `conch_search_logs`
//!   - `http`         : Read-only GET/HEAD status, latency & body fingerprint via `http_workbench`
//!   - `docker`       : Container counts & unhealthy/exited states across host(s)
//!   - `kube_pod`     : Kubernetes Pod anomaly / restart / warning state
//!   - `mq`           : Consumer group lag / queue depth via `mq_client`
//!   - `redis`        : Redis INFO metrics (connected_clients, used_memory, ops/sec, evicted) / slowlog
//!   - `host_metrics` : Host CPU load ratio, memory %, disk %, failed services & OOM events
//!
//! Emits ONLY baseline, changes, anomalies, threshold breaches, and stop events so AI callers
//! never burn tokens re-polling unchanged state.

mod plan;
mod sql;
use plan::Plan;
use tokio::time::Instant;

use super::{
    auth::{CallerAuthContext, HostTargetFilter},
    kube_triage::run_kube_cluster_triage,
    runner::OpsRuntime,
    search_logs::{run_search_logs, SearchLogsRequest},
    triage::run_group_triage,
};
use crate::{mcp::BoxFuture, redact::redact_sensitive, sql_client, store::Store};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::{HashMap, VecDeque},
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex, OnceLock,
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio_util::sync::CancellationToken;

const MAX_ACTIVE_WATCHES: usize = 8;
const MAX_STORED_WATCHES: usize = 24;
const MAX_EVENTS_PER_WATCH: usize = 200;

fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn fnv1a_hex(material: &str) -> String {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in material.as_bytes() {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    format!("{h:016x}")
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WatchConfig {
    pub kind: String, // sql | logs | http | docker | kube_pod | mq | redis | host_metrics
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub connection_id: Option<String>,
    #[serde(default)]
    pub database: Option<String>,
    #[serde(default)]
    pub sql: Option<String>,
    #[serde(default)]
    pub sid: Option<String>,
    #[serde(default)]
    pub group: Option<String>,
    #[serde(default)]
    pub env: Option<String>,
    #[serde(default)]
    pub host_ids: Vec<i64>,
    #[serde(default)]
    pub host_aliases: Vec<String>,
    #[serde(default)]
    pub query: Vec<String>,
    #[serde(default)]
    pub services: Vec<String>,
    #[serde(default)]
    pub mode: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub method: Option<String>,
    #[serde(default)]
    pub channel_kind: Option<String>,
    #[serde(default)]
    pub ssh_host_id: Option<i64>,
    #[serde(default)]
    pub kube_context: Option<String>,
    #[serde(default)]
    pub kube_namespace: Option<String>,
    #[serde(default)]
    pub topic: Option<String>,
    #[serde(default)]
    pub metric: Option<String>,
    #[serde(default)]
    pub key_columns: Vec<String>,
    #[serde(default)]
    pub watch_columns: Vec<String>,
    #[serde(default)]
    pub ignore_columns: Vec<String>,
    #[serde(default)]
    pub metric_column: Option<String>,
    #[serde(skip_deserializing)]
    pub interval_secs: u64,
    #[serde(default)]
    pub threshold: Option<f64>,
    #[serde(default = "default_threshold_op")]
    pub threshold_op: String,
}

fn default_threshold_op() -> String {
    "gte".into()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WatchSample {
    pub fingerprint: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub numeric_value: Option<f64>,
    pub anomaly: bool,
    pub summary: String,
    pub detail: Value,
    #[serde(skip)]
    snapshot: Option<sql::Snapshot>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WatchEvent {
    pub seq: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    pub timestamp_ms: u64,
    /// `"baseline" | "changed" | "anomaly" | "threshold" | "recovered" | "error" | "stopped"`
    pub kind: String,
    pub summary: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub delta: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub numeric_value: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WatchStatusView {
    pub watch_id: String,
    pub label: String,
    pub kind: String,
    /// `"running" | "stopped"`
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stop_reason: Option<String>,
    pub interval_secs: u64,
    pub max_duration_secs: u64,
    pub elapsed_secs: u64,
    pub cycles: u64,
    pub unchanged_streak: u32,
    pub event_count: usize,
    pub latest_seq: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub latest_value: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub latest_summary: Option<String>,
    pub has_background_poller: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub targets: Vec<TargetStatus>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TargetStatus {
    pub label: String,
    pub kind: String,
    pub latest_value: Option<f64>,
    pub latest_summary: Option<String>,
    pub error: Option<String>,
}

#[derive(Default)]
struct TargetState {
    last: Option<WatchSample>,
    error: Option<String>,
}

struct WatchEntry {
    id: String,
    plan: Arc<Plan>,
    auth: CallerAuthContext,
    started_at: Instant,
    last_polled_at: Instant,
    status: String,
    stop_reason: Option<String>,
    cycles: u64,
    unchanged_streak: u32,
    next_seq: u64,
    states: Vec<TargetState>,
    events: VecDeque<WatchEvent>,
    cancel: CancellationToken,
    has_background_poller: bool,
    // 一个组合使用一条事件流。空闲等待不持有全局锁，也不额外查询数据源。
    notify: tokio::sync::watch::Sender<u64>,
    capacity: Option<tokio::sync::OwnedSemaphorePermit>,
    poll_lock: Arc<tokio::sync::Mutex<()>>,
}

type SampleResult = Result<WatchSample, String>;

impl WatchEntry {
    fn new(
        id: String,
        plan: Arc<Plan>,
        auth: CallerAuthContext,
        has_background_poller: bool,
        capacity: tokio::sync::OwnedSemaphorePermit,
    ) -> Self {
        let now = Instant::now();
        Self {
            id,
            auth,
            has_background_poller,
            states: (0..plan.targets.len())
                .map(|_| TargetState::default())
                .collect(),
            plan,
            started_at: now,
            last_polled_at: now,
            status: "running".into(),
            stop_reason: None,
            cycles: 0,
            unchanged_streak: 0,
            next_seq: 1,
            events: VecDeque::new(),
            cancel: CancellationToken::new(),
            notify: tokio::sync::watch::channel(0).0,
            capacity: Some(capacity),
            poll_lock: Arc::new(tokio::sync::Mutex::new(())),
        }
    }

    fn in_scope(&self, auth: &CallerAuthContext) -> bool {
        // 同进程中的内置 Agent、外部 MCP 和不同授权范围不能互读监控结果。
        self.auth.caller == auth.caller
            && self.auth.allowed_envs == auth.allowed_envs
            && self.auth.allow_local_session == auth.allow_local_session
            && self.auth.allow_cross_host_prod_read == auth.allow_cross_host_prod_read
            && self.auth.host_allowlist == auth.host_allowlist
    }

    fn view(&self) -> WatchStatusView {
        let sample = self.single_sample();
        let targets = if self.plan.grouped {
            self.plan
                .targets
                .iter()
                .zip(&self.states)
                .map(|(cfg, state)| TargetStatus {
                    label: cfg.label.clone().unwrap_or_default(),
                    kind: cfg.kind.clone(),
                    latest_value: state.last.as_ref().and_then(|s| s.numeric_value),
                    latest_summary: state.last.as_ref().map(|s| redact_sensitive(&s.summary)),
                    error: state.error.clone(),
                })
                .collect()
        } else {
            vec![]
        };
        WatchStatusView {
            watch_id: self.id.clone(),
            label: self.plan.label.clone(),
            kind: self.plan.kind().to_string(),
            status: self.status.clone(),
            stop_reason: self.stop_reason.clone(),
            interval_secs: self.plan.interval_secs,
            max_duration_secs: self.plan.max_duration_secs,
            elapsed_secs: self.started_at.elapsed().as_secs(),
            cycles: self.cycles,
            unchanged_streak: self.unchanged_streak,
            event_count: self.events.len(),
            latest_seq: self.next_seq.saturating_sub(1),
            latest_value: sample.and_then(|s| s.numeric_value),
            latest_summary: sample.map(|s| redact_sensitive(&s.summary)),
            has_background_poller: self.has_background_poller,
            targets,
        }
    }

    fn single_sample(&self) -> Option<&WatchSample> {
        if self.plan.grouped {
            None
        } else {
            self.states[0].last.as_ref()
        }
    }

    fn push_event(
        &mut self,
        target: Option<usize>,
        kind: &str,
        summary: String,
        delta: Option<String>,
        numeric_value: Option<f64>,
        detail: Option<Value>,
    ) {
        let seq = self.next_seq;
        self.next_seq += 1;
        if self.events.len() >= MAX_EVENTS_PER_WATCH {
            self.events.pop_front();
        }
        self.events.push_back(WatchEvent {
            seq,
            timestamp_ms: now_unix_ms(),
            kind: kind.into(),
            target: target
                .filter(|_| self.plan.grouped)
                .and_then(|i| self.plan.targets[i].label.clone()),
            summary: redact_sensitive(&summary),
            delta: delta.map(|d| redact_sensitive(&d)),
            numeric_value,
            detail,
        });
        self.notify.send_replace(seq);
    }

    fn mark_stopped(&mut self, reason: &str) {
        if self.status == "stopped" {
            return;
        }
        self.status = "stopped".into();
        self.stop_reason = Some(reason.into());
        self.cancel.cancel();
        self.capacity.take();
        for state in &mut self.states {
            if let Some(sample) = &mut state.last {
                sample.snapshot = None;
                sample.detail = Value::Null;
            }
        }
        self.push_event(
            None,
            "stopped",
            format!("监控已结束 / Watch stopped: {reason}"),
            None,
            self.single_sample().and_then(|s| s.numeric_value),
            None,
        );
    }

    fn deadline(&self) -> Instant {
        self.started_at + Duration::from_secs(self.plan.max_duration_secs)
    }

    fn next_poll(&self) -> Instant {
        self.last_polled_at + Duration::from_secs(self.plan.interval_secs)
    }

    fn expire(&mut self) {
        if Instant::now() >= self.deadline() {
            self.mark_stopped("max_duration_reached");
        }
    }

    // 只在整轮采样结束后判断停止条件。部分失败不能算作归零，也不覆盖上次成功快照。
    fn ingest(&mut self, results: Vec<SampleResult>) {
        let initial = self.cycles == 0;
        self.cycles += 1;
        self.last_polled_at = Instant::now();
        let mut changed = false;
        let mut anomaly = false;
        let mut threshold = false;
        let mut failed = false;
        let mut all_zero = true;
        for (i, result) in results.into_iter().enumerate() {
            match result {
                Ok(sample) => {
                    let cfg = &self.plan.targets[i];
                    let breached =
                        check_threshold(sample.numeric_value, cfg.threshold, &cfg.threshold_op);
                    threshold |= breached;
                    anomaly |= sample.anomaly;
                    all_zero &= sample.numeric_value.is_some_and(|v| v.abs() < f64::EPSILON);
                    changed |= self.ingest_target(i, sample, breached);
                }
                Err(message) => {
                    failed = true;
                    let err = redact_sensitive(&message);
                    if self.states[i].error.as_ref() != Some(&err) {
                        self.states[i].error = Some(err.clone());
                        self.push_event(
                            Some(i),
                            "error",
                            format!("采集异常 / Sample failed: {err}"),
                            None,
                            None,
                            None,
                        );
                    }
                }
            }
        }
        if !(initial || changed || anomaly || threshold || failed) {
            self.unchanged_streak = self.unchanged_streak.saturating_add(1);
        } else {
            self.unchanged_streak = 0;
        }
        let stop = match self.plan.stop_condition.as_str() {
            "on_change" => changed,
            "on_anomaly" => anomaly,
            "on_threshold" => threshold,
            "on_zero" => !failed && all_zero,
            _ => false,
        };
        if stop {
            self.mark_stopped(&format!("stop_condition:{}", self.plan.stop_condition));
        } else if let Some(n) = self
            .plan
            .max_unchanged_cycles
            .filter(|n| self.unchanged_streak >= *n)
        {
            self.mark_stopped(&format!("max_unchanged_cycles_reached ({n})"));
        } else {
            self.expire();
        }
    }

    fn ingest_target(&mut self, i: usize, sample: WatchSample, breached: bool) -> bool {
        let cfg = &self.plan.targets[i];
        let state = &mut self.states[i];
        let recovered = state.error.take().is_some();
        let prev = state.last.as_ref();
        let changed = prev.is_some_and(|p| p.fingerprint != sample.fingerprint);
        let was_breached = prev
            .is_some_and(|p| check_threshold(p.numeric_value, cfg.threshold, &cfg.threshold_op));
        // 比较字段可排除计时列，但跨越阈值和恢复正常仍然各发一次。
        let transition =
            prev.is_some_and(|p| p.anomaly != sample.anomaly || was_breached != breached);
        let legacy_alert =
            !self.plan.grouped && !cfg.has_projection() && (sample.anomaly || breached);
        if prev.is_none() || changed || transition || recovered || legacy_alert {
            let kind = if breached {
                "threshold"
            } else if sample.anomaly {
                "anomaly"
            } else if prev.is_none() {
                "baseline"
            } else if recovered || transition {
                "recovered"
            } else {
                "changed"
            };
            let mut delta = prev.filter(|_| changed || transition).map(|p| {
                match (p.numeric_value, sample.numeric_value) {
                    (Some(a), Some(b)) if (a - b).abs() > f64::EPSILON => {
                        format!("{a} -> {b} ({:+.2})", b - a)
                    }
                    _ => format!("{} -> {}", p.summary, sample.summary),
                }
            });
            let mut detail = sample.detail.clone();
            if let (Some(previous), Some(current)) = (
                prev.and_then(|s| s.snapshot.as_ref()),
                sample.snapshot.as_ref(),
            ) {
                let diff = current.changes_since(previous);
                if changed && diff["schemaChanged"] != true {
                    delta = Some(format!(
                        "+{} / ~{} / -{} (新增 / 修改 / 删除 · added / updated / removed)",
                        diff["added"], diff["updated"], diff["removed"]
                    ));
                }
                detail["rowChanges"] = diff;
                // 有行键时增量只传变化行，避免把没有变化的前五行反复交给调用方。
                if let Some(fields) = detail.as_object_mut() {
                    fields.remove("sampleRows");
                }
            }
            self.push_event(
                Some(i),
                kind,
                sample.summary.clone(),
                delta,
                sample.numeric_value,
                Some(detail),
            );
        }
        self.states[i].last = Some(sample);
        changed
    }
}

fn check_threshold(val: Option<f64>, threshold: Option<f64>, op: &str) -> bool {
    let (Some(v), Some(t)) = (val, threshold) else {
        return false;
    };
    match op {
        "lte" => v <= t,
        "gt" => v > t,
        "lt" => v < t,
        "eq" => (v - t).abs() < f64::EPSILON,
        _ => v >= t,
    }
}

/// Optional `'static` background sampler provided by MCP Server (`HeadlessMcpBackend` / `DesktopMcpBackend`)
/// so `conch_watch(action="start")` runs a true continuous tokio ticker in the background.
pub trait WatchBackgroundSampler: Send + Sync + 'static {
    fn sample_once<'a>(
        &'a self,
        cfg: &'a WatchConfig,
        auth: &'a CallerAuthContext,
    ) -> BoxFuture<'a, Result<WatchSample, String>>;
}

pub struct WatchManager {
    slots: Arc<tokio::sync::Semaphore>,
    watches: tokio::sync::Mutex<HashMap<String, WatchEntry>>,
    seq: AtomicU64,
}

impl WatchManager {
    pub fn new() -> Self {
        Self {
            slots: Arc::new(tokio::sync::Semaphore::new(MAX_ACTIVE_WATCHES)),
            watches: tokio::sync::Mutex::new(HashMap::new()),
            seq: AtomicU64::new(1),
        }
    }

    fn next_id(&self) -> String {
        let n = self.seq.fetch_add(1, Ordering::Relaxed);
        format!("w-{:x}-{n}", now_unix_ms() & 0xfffff)
    }

    pub async fn cancel_all(&self) {
        let mut guard = self.watches.lock().await;
        for entry in guard.values_mut() {
            if entry.status == "running" {
                entry.mark_stopped("shutdown");
            }
        }
    }
}

impl Default for WatchManager {
    fn default() -> Self {
        Self::new()
    }
}

static GLOBAL_WATCH_MANAGER: OnceLock<Arc<WatchManager>> = OnceLock::new();

pub fn global_watch_manager() -> Arc<WatchManager> {
    Arc::clone(GLOBAL_WATCH_MANAGER.get_or_init(|| Arc::new(WatchManager::new())))
}

pub async fn cancel_all_watches() {
    if let Some(mgr) = GLOBAL_WATCH_MANAGER.get() {
        mgr.cancel_all().await;
    }
}

/// Execute a single authorized read-only sample for any of the 8 watch target kinds.
pub async fn sample_watch_target<R: OpsRuntime>(
    store: &Mutex<Store>,
    runtime: &R,
    auth: &CallerAuthContext,
    cfg: &WatchConfig,
) -> Result<WatchSample, String> {
    match cfg.kind.as_str() {
        "sql" => sample_sql(store, auth, cfg).await,
        "logs" => sample_logs(store, runtime, auth, cfg).await,
        "http" => sample_http(store, auth, cfg).await,
        "docker" => sample_docker(store, runtime, auth, cfg).await,
        "kube_pod" => sample_kube_pod(runtime, auth, cfg).await,
        "mq" => sample_mq(store, auth, cfg).await,
        "redis" => sample_redis(store, auth, cfg).await,
        "host_metrics" => sample_host_metrics(store, runtime, auth, cfg).await,
        other => Err(format!(
            "不支持的监控类型 `{other}`，支持：sql / logs / http / docker / kube_pod / mq / redis / host_metrics。"
        )),
    }
}

fn resolve_authorized_db(
    store: &Mutex<Store>,
    id_or_name: &str,
    auth: &CallerAuthContext,
) -> Result<(String, String, String), String> {
    let key = id_or_name.trim();
    if key.is_empty() {
        return Err("缺少必需参数 connection_id".into());
    }
    let s = store.lock().map_err(|e| e.to_string())?;
    let list = s.db_connection_list()?;
    let found = list
        .into_iter()
        .find(|c| c.id == key || c.name.eq_ignore_ascii_case(key))
        .ok_or_else(|| format!("未找到数据库连接：{key}"))?;
    let info = crate::mcp::db::build_db_connection_info(&s, &found);
    if info.mcp_access == "disabled" {
        return Err(format!("数据库连接「{}」已禁止 AI / MCP 访问。", info.name));
    }
    if !auth.is_db_allowed(&info.env, &info.mcp_access) {
        return Err(auth.denial_reason_for_env(&info.name, &info.env));
    }
    Ok((found.id, found.name, found.db_type))
}

async fn sample_sql(
    store: &Mutex<Store>,
    auth: &CallerAuthContext,
    cfg: &WatchConfig,
) -> Result<WatchSample, String> {
    let conn_arg = cfg
        .connection_id
        .as_deref()
        .ok_or_else(|| "kind=sql 必须提供 connection_id".to_string())?;
    let sql = cfg
        .sql
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "kind=sql 必须提供只读 sql 语句".to_string())?;
    let (conn_id, conn_name, _) = resolve_authorized_db(store, conn_arg, auth)?;
    let res = sql_client::execute_readonly_query_from_store(
        store,
        &conn_id,
        sql,
        cfg.database.clone(),
        100,
    )
    .await?;

    sql::sample(cfg, &conn_name, res)
}

async fn sample_logs<R: OpsRuntime>(
    store: &Mutex<Store>,
    runtime: &R,
    auth: &CallerAuthContext,
    cfg: &WatchConfig,
) -> Result<WatchSample, String> {
    // Poll an incremental window slightly wider than interval_secs so boundary lines are not missed.
    let lookback_secs = (cfg.interval_secs.saturating_mul(2)).clamp(30, 600);
    let req = SearchLogsRequest {
        sid: cfg.sid.clone(),
        group: cfg.group.clone(),
        host_ids: cfg.host_ids.clone(),
        host_aliases: cfg.host_aliases.clone(),
        since: Some(format!("{lookback_secs}s")),
        until: None,
        query: cfg.query.clone(),
        exclude: Vec::new(),
        mode: Some(cfg.mode.clone().unwrap_or_else(|| {
            if cfg.query.is_empty() {
                "errors"
            } else {
                "search"
            }
            .into()
        })),
        include_mode: None,
        case_insensitive: true,
        limit: 30,
        services: cfg.services.clone(),
        kube_context: cfg.kube_context.clone(),
        kube_namespace: cfg.kube_namespace.clone(),
        connection_id: None,
        include_systemd: true,
        include_mounted_logs: false,
        deduplicate: true,
        group_by_exception: true,
        include_stacktrace: false,
        context_before: 0,
        context_after: 0,
        sort_by: Some("relevance".into()),
        timeout_secs: 15,
    };
    let rep = run_search_logs(store, runtime, auth, &req).await?;
    let real_matches: Vec<_> = rep.matches.iter().filter(|m| !m.noise_flag).collect();
    let count = real_matches.len();
    let sigs: Vec<String> = rep
        .exception_groups
        .iter()
        .filter(|g| !g.noise_flag)
        .map(|g| format!("{}:{}", g.signature, g.count))
        .collect();
    let fp = fnv1a_hex(&format!("{count}|{}", sigs.join(",")));
    let anomaly = count > 0;
    let summary = if count == 0 {
        format!(
            "日志监控：近 {lookback_secs}s 无新增有效异常（已扫描 {} 行）",
            rep.summary.total_scanned_lines
        )
    } else {
        let top = real_matches
            .first()
            .map(|m| {
                format!(
                    "{} / {}: {}",
                    m.host,
                    m.service,
                    m.message.chars().take(120).collect::<String>()
                )
            })
            .unwrap_or_default();
        format!("日志监控：近 {lookback_secs}s 检出 {count} 类新增命中 — {top}")
    };
    Ok(WatchSample {
        snapshot: None,
        fingerprint: fp,
        numeric_value: Some(count as f64),
        anomaly,
        summary,
        detail: json!({
            "matchedCount": count,
            "scannedLines": rep.summary.total_scanned_lines,
            "exceptionGroups": rep.exception_groups.iter().take(5).collect::<Vec<_>>(),
            "verdict": rep.summary.verdict,
        }),
    })
}

async fn sample_http(
    store: &Mutex<Store>,
    auth: &CallerAuthContext,
    cfg: &WatchConfig,
) -> Result<WatchSample, String> {
    let url = cfg
        .url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "kind=http 必须提供 url".to_string())?;
    let method = cfg
        .method
        .as_deref()
        .unwrap_or("GET")
        .trim()
        .to_ascii_uppercase();
    if method != "GET" && method != "HEAD" {
        return Err(format!(
            "conch_watch(http) 仅允许只读 GET/HEAD，已拒绝 {method}"
        ));
    }
    if let Some(hid) = cfg.ssh_host_id {
        let s = store.lock().map_err(|e| e.to_string())?;
        if let Ok(h) = s.host_by_id(hid) {
            if !auth.is_host_allowed(&h) {
                return Err(auth.denial_reason_for_env(&h.alias, &h.env));
            }
        }
    }
    let t0 = Instant::now();
    let resp = crate::http_workbench::send_http_internal(
        store,
        &crate::http_workbench::HttpWorkbenchRequest {
            saved_id: None,
            method: method.clone(),
            url: url.to_string(),
            headers: vec![],
            body: String::new(),
            auth_type: "none".into(),
            auth_secret: None,
            channel_kind: cfg.channel_kind.clone().unwrap_or_else(|| "direct".into()),
            ssh_host_id: cfg.ssh_host_id,
            kube_context: cfg.kube_context.clone().unwrap_or_default(),
            kube_namespace: cfg.kube_namespace.clone().unwrap_or_default(),
            kube_service: String::new(),
            kube_port: 0,
            allow_invalid_certs: false,
            timeout_secs: Some(12),
        },
    )
    .await?;
    let elapsed_ms = t0.elapsed().as_millis() as u64;

    let anomaly = resp.status >= 400;
    let body_hash = fnv1a_hex(&resp.body);
    let fp = fnv1a_hex(&format!("{}|{}", resp.status, body_hash));
    let summary = format!(
        "HTTP {} {} -> {} ({}ms)",
        method, url, resp.status, elapsed_ms
    );
    Ok(WatchSample {
        snapshot: None,
        fingerprint: fp,
        numeric_value: Some(elapsed_ms as f64),
        anomaly,
        summary,
        detail: json!({
            "url": url,
            "status": resp.status,
            "elapsedMs": elapsed_ms,
            "bodyHash": body_hash,
        }),
    })
}

async fn sample_docker<R: OpsRuntime>(
    store: &Mutex<Store>,
    runtime: &R,
    auth: &CallerAuthContext,
    cfg: &WatchConfig,
) -> Result<WatchSample, String> {
    let filter = HostTargetFilter {
        group: cfg.group.clone(),
        env: cfg.env.clone(),
        host_ids: cfg.host_ids.clone(),
        host_aliases: cfg.host_aliases.clone(),
        max_hosts: 20,
    };
    let report =
        run_group_triage(store, runtime, auth, &filter, 15, CancellationToken::new()).await?;
    let mut unhealthy: Vec<String> = Vec::new();
    let mut total_containers = 0usize;
    let mut state_parts = Vec::new();
    for node in &report.nodes {
        total_containers += node.metrics.docker_total;
        state_parts.push(format!(
            "{}:{}:{}",
            node.alias,
            node.metrics.docker_total,
            node.metrics.docker_unhealthy.join(",")
        ));
        for c in &node.metrics.docker_unhealthy {
            unhealthy.push(format!("{} / {c}", node.alias));
        }
    }
    let anomaly = !unhealthy.is_empty() || report.summary.unreachable > 0;
    let fp = fnv1a_hex(&state_parts.join("|"));
    let summary = if unhealthy.is_empty() {
        format!(
            "Docker 监控：{} 台主机共 {total_containers} 个容器全部健康",
            report.nodes.len()
        )
    } else {
        format!(
            "Docker 监控：发现 {} 个异常容器（{}）",
            unhealthy.len(),
            unhealthy
                .iter()
                .take(5)
                .cloned()
                .collect::<Vec<_>>()
                .join("、")
        )
    };
    Ok(WatchSample {
        snapshot: None,
        fingerprint: fp,
        numeric_value: Some(unhealthy.len() as f64),
        anomaly,
        summary,
        detail: json!({
            "hostsChecked": report.nodes.len(),
            "totalContainers": total_containers,
            "unhealthyCount": unhealthy.len(),
            "unhealthyContainers": unhealthy,
        }),
    })
}

async fn sample_kube_pod<R: OpsRuntime>(
    runtime: &R,
    auth: &CallerAuthContext,
    cfg: &WatchConfig,
) -> Result<WatchSample, String> {
    let ctxs = cfg
        .kube_context
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| vec![s.to_string()])
        .unwrap_or_default();
    let report = run_kube_cluster_triage(
        runtime,
        auth,
        &ctxs,
        cfg.env.as_deref(),
        cfg.kube_namespace.as_deref(),
        15,
    )
    .await?;
    let mut bad_pods: Vec<String> = Vec::new();
    let mut total_pods = 0usize;
    for cl in &report.clusters {
        total_pods += cl.total_pods;
        for p in &cl.unhealthy_pods {
            bad_pods.push(format!(
                "{}/{}/{}({}:r={})",
                cl.context, p.namespace, p.name, p.reason, p.restarts
            ));
        }
    }
    bad_pods.sort();
    let fp = fnv1a_hex(&format!("{}|{}", total_pods, bad_pods.join(",")));
    let anomaly = !bad_pods.is_empty() || report.unreachable > 0;
    let summary = if bad_pods.is_empty() {
        format!(
            "K8s Pod 监控：{} 个集群共 {total_pods} 个 Pod 正常",
            report.clusters.len()
        )
    } else {
        format!(
            "K8s Pod 监控：发现 {} 个异常 Pod（{}）",
            bad_pods.len(),
            bad_pods
                .iter()
                .take(5)
                .cloned()
                .collect::<Vec<_>>()
                .join("、")
        )
    };
    Ok(WatchSample {
        snapshot: None,
        fingerprint: fp,
        numeric_value: Some(bad_pods.len() as f64),
        anomaly,
        summary,
        detail: json!({
            "clusters": report.clusters.len(),
            "totalPods": total_pods,
            "unhealthyCount": bad_pods.len(),
            "unhealthyPods": bad_pods,
        }),
    })
}

async fn sample_mq(
    store: &Mutex<Store>,
    auth: &CallerAuthContext,
    cfg: &WatchConfig,
) -> Result<WatchSample, String> {
    let cid = cfg
        .connection_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "kind=mq 必须提供 connection_id".to_string())?;
    let found = {
        let s = store.lock().map_err(|e| e.to_string())?;
        let list = s.infra_connection_list(Some("mq"))?;
        list.into_iter()
            .find(|c| c.id == cid || c.name.eq_ignore_ascii_case(cid))
            .ok_or_else(|| format!("未找到消息队列连接：{cid}"))?
    };
    if !auth.is_infra_allowed(&found.env_tag) {
        return Err(auth.denial_reason_for_env(&found.name, &found.env_tag));
    }
    let groups =
        crate::mq_client::mq_list_groups_internal(store, &found.id, cfg.topic.as_deref()).await?;
    let total_lag: i64 = groups.iter().map(|g| g.lag.max(0)).sum();
    let max_lag: i64 = groups.iter().map(|g| g.lag.max(0)).max().unwrap_or(0);
    let mut parts: Vec<String> = groups
        .iter()
        .map(|g| format!("{}:{}:{}", g.group, g.topic, g.lag))
        .collect();
    parts.sort();
    let fp = fnv1a_hex(&parts.join("|"));
    let anomaly = max_lag > cfg.threshold.map(|t| t as i64).unwrap_or(10_000);
    let summary = format!(
        "MQ[{}] {} 个消费组，总积压 {total_lag}（单组最高 {max_lag}）",
        found.name,
        groups.len()
    );
    Ok(WatchSample {
        snapshot: None,
        fingerprint: fp,
        numeric_value: Some(total_lag as f64),
        anomaly,
        summary,
        detail: json!({
            "connection": found.name,
            "groupCount": groups.len(),
            "totalLag": total_lag,
            "maxLag": max_lag,
            "topGroups": groups.iter().take(5).collect::<Vec<_>>(),
        }),
    })
}

async fn sample_redis(
    store: &Mutex<Store>,
    auth: &CallerAuthContext,
    cfg: &WatchConfig,
) -> Result<WatchSample, String> {
    let conn_arg = cfg
        .connection_id
        .as_deref()
        .ok_or_else(|| "kind=redis 必须提供 connection_id".to_string())?;
    let (conn_id, conn_name, db_type) = resolve_authorized_db(store, conn_arg, auth)?;
    if !db_type.eq_ignore_ascii_case("redis") {
        return Err(format!("连接「{conn_name}」类型为 {db_type}，不是 Redis。"));
    }
    let res = sql_client::dba::inspect_dba(store, &conn_id, "redis_info", None).await?;
    let metric_key = cfg
        .metric
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("connected_clients");
    let mut val_str = None;
    let mut evicted = 0u64;
    for row in &res.rows {
        if let (Some(Some(k)), Some(Some(v))) = (row.first(), row.get(1)) {
            if k.eq_ignore_ascii_case(metric_key) {
                val_str = Some(v.clone());
            }
            if k == "evicted_keys" {
                evicted = v.parse::<u64>().unwrap_or(0);
            }
        }
    }
    let numeric_value = val_str.as_deref().and_then(|s| s.parse::<f64>().ok());
    let fp = fnv1a_hex(&format!(
        "{metric_key}={}|evicted={evicted}",
        val_str.as_deref().unwrap_or("?")
    ));
    let summary = format!(
        "Redis[{conn_name}] {metric_key}={}（evicted_keys={evicted}）",
        val_str.as_deref().unwrap_or("—")
    );
    Ok(WatchSample {
        snapshot: None,
        fingerprint: fp,
        numeric_value,
        anomaly: evicted > 0,
        summary,
        detail: json!({
            "connection": conn_name,
            "metric": metric_key,
            "value": val_str,
            "evictedKeys": evicted,
            "metrics": res.metrics,
        }),
    })
}

async fn sample_host_metrics<R: OpsRuntime>(
    store: &Mutex<Store>,
    runtime: &R,
    auth: &CallerAuthContext,
    cfg: &WatchConfig,
) -> Result<WatchSample, String> {
    let filter = HostTargetFilter {
        group: cfg.group.clone(),
        env: cfg.env.clone(),
        host_ids: cfg.host_ids.clone(),
        host_aliases: cfg.host_aliases.clone(),
        max_hosts: 20,
    };
    let report =
        run_group_triage(store, runtime, auth, &filter, 15, CancellationToken::new()).await?;
    let mut max_pct: f64 = 0.0;
    let mut parts = Vec::new();
    for node in &report.nodes {
        let mem = node.metrics.mem_used_pct.unwrap_or(0) as f64;
        let disk = node.metrics.max_disk_pct.unwrap_or(0) as f64;
        let load_pct = match (node.metrics.load_1m, node.metrics.cpu_cores) {
            (Some(l), Some(c)) if c > 0 => (l / c as f64) * 100.0,
            _ => 0.0,
        };
        max_pct = max_pct.max(mem).max(disk).max(load_pct);
        parts.push(format!(
            "{}:{}:m{}:d{}:c{:.0}",
            node.alias, node.status, mem as u32, disk as u32, load_pct
        ));
    }
    let anomaly = report.summary.critical > 0 || report.summary.unreachable > 0;
    let fp = fnv1a_hex(&parts.join("|"));
    let summary = format!(
        "主机监控：{} 台主机（critical={} / warning={} / unreachable={}，最高资源水位 {:.1}%）",
        report.nodes.len(),
        report.summary.critical,
        report.summary.warning,
        report.summary.unreachable,
        max_pct
    );
    Ok(WatchSample {
        snapshot: None,
        fingerprint: fp,
        numeric_value: Some((max_pct * 10.0).round() / 10.0),
        anomaly,
        summary,
        detail: json!({
            "summary": report.summary,
            "maxUtilizationPct": (max_pct * 10.0).round() / 10.0,
            "hosts": parts,
        }),
    })
}

/// Composite handler for MCP tool `conch_watch` (`action: start | status | events | stop`).
pub async fn handle_watch_action<R: OpsRuntime>(
    mgr: Arc<WatchManager>,
    store: &Mutex<Store>,
    runtime: &R,
    auth: &CallerAuthContext,
    args: &Value,
    bg_sampler: Option<Arc<dyn WatchBackgroundSampler>>,
) -> Result<(String, String, Value), String> {
    let action = args["action"]
        .as_str()
        .unwrap_or("status")
        .trim()
        .to_ascii_lowercase();
    let wid = args["watch_id"]
        .as_str()
        .map(str::trim)
        .filter(|id| !id.is_empty());
    let poll_now = args["poll_now"].as_bool().unwrap_or(false);
    match action.as_str() {
        "start" => start_watch(mgr, store, runtime, auth, Plan::parse(args)?, bg_sampler).await,
        "status" if wid.is_none() => {
            let mut guard = mgr.watches.lock().await;
            let mut list: Vec<_> = guard
                .values_mut()
                .filter(|w| w.in_scope(auth))
                .map(|w| {
                    w.expire();
                    w.view()
                })
                .collect();
            list.sort_by(|a, b| b.watch_id.cmp(&a.watch_id));
            Ok((
                "watches".into(),
                "watch:status:all".into(),
                json!({"count":list.len(),"watches":list}),
            ))
        }
        "status" | "stop" | "events" => {
            let id = wid.ok_or("需要 watch_id / Missing watch_id")?;
            if action == "events" {
                let cursor = args["since_seq"].as_u64().unwrap_or(0);
                let wait = match args.get("wait_secs") {
                    None => 0,
                    Some(v) => v
                        .as_u64()
                        .filter(|n| *n <= 60)
                        .ok_or("等待秒数须为 0–60 / wait_secs must be 0–60")?,
                };
                let until = Instant::now() + Duration::from_secs(wait);
                if wait == 0 {
                    poll_on_demand(&mgr, store, runtime, auth, id, poll_now).await?;
                } else if poll_now {
                    if let Ok(result) = tokio::time::timeout_at(
                        until,
                        poll_on_demand(&mgr, store, runtime, auth, id, true),
                    )
                    .await
                    {
                        result?;
                    }
                }
                return read_events(&mgr, store, runtime, auth, id, cursor, until).await;
            }
            if action == "status" {
                poll_on_demand(&mgr, store, runtime, auth, id, poll_now).await?;
            }
            let mut guard = mgr.watches.lock().await;
            let w = authorized_entry(&mut guard, id, auth)?;
            if action == "stop" {
                w.mark_stopped("manual_stop");
            }
            let view = w.view();
            let label = w.plan.label.clone();
            drop(guard);
            let cmd = format!("watch:{action}:{id}");
            if action == "stop" {
                runtime.record_audit(&label, &format!("ops:{cmd}"), "stopped");
            }
            Ok((label, cmd, json!({"watch":view})))
        }
        _ => Err(format!(
            "不支持的监控操作 / Unknown conch_watch action: {action}"
        )),
    }
}

fn authorized_entry<'a>(
    entries: &'a mut HashMap<String, WatchEntry>,
    id: &str,
    auth: &CallerAuthContext,
) -> Result<&'a mut WatchEntry, String> {
    let w = entries
        .get_mut(id)
        .filter(|w| w.in_scope(auth))
        .ok_or_else(|| format!("未找到监控任务 / Watch not found: {id}"))?;
    w.expire();
    Ok(w)
}

// 组合监控中单个服务长时间无响应时，保留其他目标的结果，下一轮再尝试恢复。
async fn sample_with_limit(
    grouped: bool,
    sample: impl std::future::Future<Output = SampleResult>,
) -> SampleResult {
    if !grouped {
        return sample.await;
    }
    tokio::time::timeout(Duration::from_secs(30), sample)
        .await
        .map_err(|_| "目标采样超时 / Target timed out after 30 seconds")?
}

async fn start_watch<R: OpsRuntime>(
    mgr: Arc<WatchManager>,
    store: &Mutex<Store>,
    runtime: &R,
    auth: &CallerAuthContext,
    plan: Plan,
    bg_sampler: Option<Arc<dyn WatchBackgroundSampler>>,
) -> Result<(String, String, Value), String> {
    // 按目标数预留配额。并发启动、基线失败或请求被取消时均由 permit 自动回收。
    {
        let mut guard = mgr.watches.lock().await;
        for entry in guard.values_mut() {
            entry.expire();
        }
    }
    let capacity = mgr
        .slots
        .clone()
        .try_acquire_many_owned(plan.targets.len() as u32)
        .map_err(|_| "活跃监控目标总数不能超过 8 / At most 8 active targets")?;
    let baseline = futures_util::future::try_join_all(plan.targets.iter().map(|cfg| async {
        sample_with_limit(plan.grouped, sample_watch_target(store, runtime, auth, cfg))
            .await
            .map_err(|e| {
                if plan.grouped {
                    format!("[{}] {e}", cfg.label.as_deref().unwrap_or(&cfg.kind))
                } else {
                    e
                }
            })
    }))
    .await?;
    let id = mgr.next_id();
    let plan = Arc::new(plan);
    let mut entry = WatchEntry::new(
        id.clone(),
        plan.clone(),
        auth.clone(),
        bg_sampler.is_some(),
        capacity,
    );
    entry.ingest(baseline.into_iter().map(Ok).collect());
    let response = json!({"watch":entry.view(),"events":entry.events});
    let cancel = entry.cancel.clone();
    {
        let mut guard = mgr.watches.lock().await;
        if guard.len() >= MAX_STORED_WATCHES {
            if let Some(key) = guard
                .values()
                .filter(|w| w.status == "stopped")
                .min_by_key(|w| w.started_at)
                .map(|w| w.id.clone())
            {
                guard.remove(&key);
            }
        }
        guard.insert(id.clone(), entry);
    }
    if let Some(sampler) = bg_sampler.filter(|_| !cancel.is_cancelled()) {
        tokio::spawn(background_loop(mgr, id, auth.clone(), sampler, cancel));
    }
    let cmd = format!("watch:start:{}", plan.kind());
    runtime.record_audit(&plan.label, &format!("ops:{cmd}"), "ok");
    Ok((plan.label.clone(), cmd, response))
}

// 单个任务的后台与按需采样串行化。不同任务彼此独立，慢查询不占用管理器的锁。
struct Poll {
    plan: Arc<Plan>,
    deadline: Instant,
    cancel: CancellationToken,
    _lock: tokio::sync::OwnedMutexGuard<()>,
}

impl WatchManager {
    async fn begin_poll(
        &self,
        id: &str,
        auth: &CallerAuthContext,
        force: bool,
    ) -> Result<Option<Poll>, String> {
        let (cycle, lock) = {
            let mut guard = self.watches.lock().await;
            let w = authorized_entry(&mut guard, id, auth)?;
            if w.status != "running" || (!force && Instant::now() < w.next_poll()) {
                return Ok(None);
            }
            (w.cycles, w.poll_lock.clone())
        };
        let lock = lock.lock_owned().await;
        let mut guard = self.watches.lock().await;
        let w = authorized_entry(&mut guard, id, auth)?;
        if w.status != "running" || cycle != w.cycles {
            return Ok(None);
        }
        Ok(Some(Poll {
            plan: w.plan.clone(),
            deadline: w.deadline(),
            cancel: w.cancel.clone(),
            _lock: lock,
        }))
    }

    async fn finish_poll(
        &self,
        id: &str,
        poll: &Poll,
        sampling: impl std::future::Future<Output = Vec<SampleResult>>,
    ) {
        let results = tokio::select! {
            _=poll.cancel.cancelled()=>return,
            _=tokio::time::sleep_until(poll.deadline)=>None,
            values=sampling=>Some(values)
        };
        let mut guard = self.watches.lock().await;
        if let Some(w) = guard.get_mut(id) {
            w.expire();
            if w.status == "running" {
                if let Some(values) = results {
                    w.ingest(values);
                }
            }
        }
    }
}

async fn background_loop(
    mgr: Arc<WatchManager>,
    id: String,
    auth: CallerAuthContext,
    sampler: Arc<dyn WatchBackgroundSampler>,
    cancel: CancellationToken,
) {
    loop {
        let due = {
            let mut guard = mgr.watches.lock().await;
            let Ok(w) = authorized_entry(&mut guard, &id, &auth) else {
                return;
            };
            if w.status != "running" {
                return;
            }
            w.next_poll().min(w.deadline())
        };
        tokio::select! {
            _=cancel.cancelled()=>return,
            _=tokio::time::sleep_until(due)=>{}
        }
        if let Ok(Some(poll)) = mgr.begin_poll(&id, &auth, false).await {
            let samples =
                futures_util::future::join_all(poll.plan.targets.iter().map(|cfg| {
                    sample_with_limit(poll.plan.grouped, sampler.sample_once(cfg, &auth))
                }));
            mgr.finish_poll(&id, &poll, samples).await;
        }
    }
}

async fn poll_on_demand<R: OpsRuntime>(
    mgr: &WatchManager,
    store: &Mutex<Store>,
    runtime: &R,
    auth: &CallerAuthContext,
    id: &str,
    force: bool,
) -> Result<(), String> {
    if !force {
        let mut guard = mgr.watches.lock().await;
        if authorized_entry(&mut guard, id, auth)?.has_background_poller {
            return Ok(());
        }
    }
    if let Some(poll) = mgr.begin_poll(id, auth, force).await? {
        let samples = futures_util::future::join_all(poll.plan.targets.iter().map(|cfg| {
            sample_with_limit(
                poll.plan.grouped,
                sample_watch_target(store, runtime, auth, cfg),
            )
        }));
        mgr.finish_poll(id, &poll, samples).await;
    }
    Ok(())
}

async fn read_events<R: OpsRuntime>(
    mgr: &WatchManager,
    store: &Mutex<Store>,
    runtime: &R,
    auth: &CallerAuthContext,
    id: &str,
    cursor: u64,
    until: Instant,
) -> Result<(String, String, Value), String> {
    loop {
        let (mut receiver, wake) = {
            let mut guard = mgr.watches.lock().await;
            let w = authorized_entry(&mut guard, id, auth)?;
            if w.next_seq - 1 > cursor || w.status != "running" || Instant::now() >= until {
                let events: Vec<_> = w
                    .events
                    .iter()
                    .filter(|e| e.seq > cursor)
                    .cloned()
                    .collect();
                let missed = w
                    .events
                    .front()
                    .is_some_and(|e| e.seq > cursor.saturating_add(1));
                let view = w.view();
                let label = w.plan.label.clone();
                drop(guard);
                return Ok((
                    label,
                    format!("watch:events:{id}"),
                    json!({
                        "watch":view, "sinceSeq":cursor, "newEventCount":events.len(),"events":events,"cursorExpired":missed
                    }),
                ));
            }
            // 在检查游标的同一临界区订阅，防止刚释放锁就错过事件。
            let mut wake = until.min(w.deadline());
            if !w.has_background_poller {
                wake = wake.min(w.next_poll());
            }
            (w.notify.subscribe(), wake)
        };
        if tokio::time::timeout_at(wake, receiver.changed())
            .await
            .is_ok()
            || Instant::now() >= until
        {
            continue;
        }
        // 内置 Agent 没有常驻采样器。长轮询期间也按配置间隔采样，无需客户端反复 poll_now。
        if let Ok(result) =
            tokio::time::timeout_at(until, poll_on_demand(mgr, store, runtime, auth, id, false))
                .await
        {
            result?;
        }
    }
}
