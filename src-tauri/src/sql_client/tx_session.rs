//! Stateful interactive SQL transaction session manager (`conch_db_tx`) supporting
//! MySQL, PostgreSQL, and SQLite pinned to a single database connection across multiple MCP turns.
//!
//! Safety guarantees:
//! - Bounded active sessions (`MAX_TX_SESSIONS = 8`).
//! - Automatic idle watchdog (`15s..=300s`, default `120s`) sends `ROLLBACK` and closes
//!   abandoned transactions so DB row locks can never leak.
//! - Built-in pre-flight row-limit enforcement (`max_affected_rows`) and automatic inverse
//!   rollback SQL accumulation across statements in the transaction.

use super::{
    load_conn_and_password_async,
    mysql::MysqlSession,
    pool::open_db_transport_stream,
    postgres::PgSession,
    readonly_guard, sqlite, statement_preview,
    write_safety::{
        build_preview_queries, generate_rollback_sql, parse_dml_statement, redact_preview_sample,
        SqlWritePreviewReport, StatementWritePreview, DEFAULT_MAX_AFFECTED_ROWS,
        HARD_MAX_AFFECTED_ROWS,
    },
    SqlQueryResult, SqlTiming, SqlWriteStatementResult, DB_OP_TIMEOUT,
};
use crate::{
    infra_transport::LoopbackTunnelGuard,
    store::{DbConnectionRecord, Store},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex, OnceLock,
    },
    time::{Duration, Instant},
};
use tokio::sync::{mpsc, oneshot, Mutex as AsyncMutex};

const MAX_TX_SESSIONS: usize = 8;
const DEFAULT_IDLE_TIMEOUT_SECS: u64 = 120;
const MIN_IDLE_TIMEOUT_SECS: u64 = 15;
const MAX_IDLE_TIMEOUT_SECS: u64 = 300;
const MAX_ROLLBACK_SQL_ITEMS: usize = 200;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DbTxActionRequest {
    pub action: String, // "begin" | "query" | "execute" | "commit" | "rollback" | "status"
    pub connection_id: Option<String>,
    pub tx_id: Option<String>,
    pub database: Option<String>,
    pub sql: Option<String>,
    pub statements: Vec<String>,
    pub preview: bool,
    pub max_affected_rows: Option<u64>,
    pub idle_timeout_secs: Option<u64>,
    pub verify_sql: Option<String>,
    pub max_rows: usize,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DbTxSessionSummary {
    pub tx_id: String,
    pub connection_id: String,
    pub connection_name: String,
    pub db_type: String,
    pub database: String,
    pub env: String,
    pub state: String,
    pub statements_executed: usize,
    pub total_affected_rows: u64,
    pub idle_timeout_secs: u64,
    pub age_secs: u64,
    pub idle_secs: u64,
    pub expires_in_secs: u64,
}

enum SqliteWorkerCmd {
    Query {
        sql: String,
        cap: usize,
        reply: oneshot::Sender<Result<SqlQueryResult, String>>,
    },
    Commit(oneshot::Sender<Result<(), String>>),
    Rollback(oneshot::Sender<Result<(), String>>),
}

struct SqliteTxHandle {
    tx: mpsc::UnboundedSender<SqliteWorkerCmd>,
}

impl SqliteTxHandle {
    fn open(path: &str) -> Result<Self, String> {
        let path_owned = path.to_string();
        let (init_tx, init_rx) = std::sync::mpsc::channel::<Result<(), String>>();
        let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel::<SqliteWorkerCmd>();

        std::thread::Builder::new()
            .name("conch-sqlite-tx".into())
            .spawn(move || {
                let conn = match rusqlite::Connection::open(&path_owned) {
                    Ok(c) => c,
                    Err(e) => {
                        let _ = init_tx.send(Err(format!("打开 SQLite 失败：{e}")));
                        return;
                    }
                };
                let _ = conn.busy_timeout(Duration::from_secs(5));
                if let Err(e) = conn.execute_batch("BEGIN IMMEDIATE;") {
                    let _ = init_tx.send(Err(format!("开启 SQLite 事务失败：{e}")));
                    return;
                }
                let _ = init_tx.send(Ok(()));

                let mut active = true;
                while let Some(cmd) = cmd_rx.blocking_recv() {
                    match cmd {
                        SqliteWorkerCmd::Query { sql, cap, reply } => {
                            let res = run_sqlite_in_tx(&conn, &sql, cap);
                            let _ = reply.send(res);
                        }
                        SqliteWorkerCmd::Commit(reply) => {
                            let res = conn
                                .execute_batch("COMMIT;")
                                .map_err(|e| format!("提交 SQLite 事务失败：{e}"));
                            active = false;
                            let _ = reply.send(res);
                            break;
                        }
                        SqliteWorkerCmd::Rollback(reply) => {
                            let res = conn
                                .execute_batch("ROLLBACK;")
                                .map_err(|e| format!("回滚 SQLite 事务失败：{e}"));
                            active = false;
                            let _ = reply.send(res);
                            break;
                        }
                    }
                }
                if active {
                    let _ = conn.execute_batch("ROLLBACK;");
                }
            })
            .map_err(|e| format!("启动 SQLite 事务线程失败：{e}"))?;

        init_rx
            .recv_timeout(Duration::from_secs(5))
            .map_err(|_| "初始化 SQLite 事务超时。".to_string())??;
        Ok(Self { tx: cmd_tx })
    }

    async fn query(&self, sql: &str, cap: usize) -> Result<SqlQueryResult, String> {
        let (reply_tx, reply_rx) = oneshot::channel();
        self.tx
            .send(SqliteWorkerCmd::Query {
                sql: sql.to_string(),
                cap,
                reply: reply_tx,
            })
            .map_err(|_| "SQLite 事务会话已关闭。".to_string())?;
        tokio::time::timeout(DB_OP_TIMEOUT, reply_rx)
            .await
            .map_err(|_| "SQLite 事务查询超时（20s）。".to_string())?
            .map_err(|_| "SQLite 事务通道中断。".to_string())?
    }

    async fn commit(self) -> Result<(), String> {
        let (reply_tx, reply_rx) = oneshot::channel();
        let _ = self.tx.send(SqliteWorkerCmd::Commit(reply_tx));
        tokio::time::timeout(Duration::from_secs(10), reply_rx)
            .await
            .map_err(|_| "SQLite 提交超时。".to_string())?
            .map_err(|_| "SQLite 事务通道中断。".to_string())?
    }

    async fn rollback(self) -> Result<(), String> {
        let (reply_tx, reply_rx) = oneshot::channel();
        let _ = self.tx.send(SqliteWorkerCmd::Rollback(reply_tx));
        tokio::time::timeout(Duration::from_secs(10), reply_rx)
            .await
            .map_err(|_| "SQLite 回滚超时。".to_string())?
            .map_err(|_| "SQLite 事务通道中断。".to_string())?
    }
}

fn run_sqlite_in_tx(
    conn: &rusqlite::Connection,
    sql: &str,
    cap: usize,
) -> Result<SqlQueryResult, String> {
    let started = Instant::now();
    let mut st = conn
        .prepare(sql)
        .map_err(|e| format!("SQL 语法或执行错误：{e}"))?;
    let col_count = st.column_count();
    if col_count > 0 {
        let columns: Vec<String> = (0..col_count)
            .map(|i| st.column_name(i).unwrap_or("col").to_string())
            .collect();
        let mut rows = Vec::new();
        let mut truncated = false;
        let mut iter = st.query([]).map_err(|e| format!("查询执行失败：{e}"))?;
        while let Some(row) = iter.next().map_err(|e| format!("读取结果行失败：{e}"))? {
            if rows.len() >= cap {
                truncated = true;
                break;
            }
            let mut vals = Vec::with_capacity(col_count);
            for i in 0..col_count {
                let v = match row.get_ref(i).map_err(|e| e.to_string())? {
                    rusqlite::types::ValueRef::Null => None,
                    rusqlite::types::ValueRef::Integer(n) => Some(n.to_string()),
                    rusqlite::types::ValueRef::Real(f) => Some(f.to_string()),
                    rusqlite::types::ValueRef::Text(b) => {
                        Some(String::from_utf8_lossy(b).into_owned())
                    }
                    rusqlite::types::ValueRef::Blob(b) => Some(format!("<BLOB {} bytes>", b.len())),
                };
                vals.push(v);
            }
            rows.push(vals);
        }
        let count = rows.len() as u64;
        Ok(SqlQueryResult {
            columns,
            rows,
            affected_rows: count,
            elapsed_ms: started.elapsed().as_millis() as u64,
            truncated,
            message: format!("返回 {count} 行"),
            timing: None,
        })
    } else {
        let affected = st.execute([]).map_err(|e| format!("执行失败：{e}"))? as u64;
        Ok(SqlQueryResult {
            columns: Vec::new(),
            rows: Vec::new(),
            affected_rows: affected,
            elapsed_ms: started.elapsed().as_millis() as u64,
            truncated: false,
            message: format!("影响 {affected} 行"),
            timing: None,
        })
    }
}

enum TxBackend {
    Mysql {
        session: MysqlSession,
        _kube_guard: Option<LoopbackTunnelGuard>,
    },
    Postgres {
        session: PgSession,
        _kube_guard: Option<LoopbackTunnelGuard>,
    },
    Sqlite(SqliteTxHandle),
}

impl TxBackend {
    async fn query(&mut self, sql: &str, cap: usize) -> Result<SqlQueryResult, String> {
        let mut res = match self {
            TxBackend::Mysql { session, .. } => {
                tokio::time::timeout(DB_OP_TIMEOUT, session.query(sql))
                    .await
                    .map_err(|_| "MySQL 事务语句超时（20s）。".to_string())??
            }
            TxBackend::Postgres { session, .. } => {
                tokio::time::timeout(DB_OP_TIMEOUT, session.query(sql))
                    .await
                    .map_err(|_| "PostgreSQL 事务语句超时（20s）。".to_string())??
            }
            TxBackend::Sqlite(h) => h.query(sql, cap).await?,
        };
        if res.rows.len() > cap {
            res.rows.truncate(cap);
            res.truncated = true;
        }
        Ok(res)
    }

    async fn commit(self) -> Result<(), String> {
        match self {
            TxBackend::Mysql { mut session, .. } => {
                let res = tokio::time::timeout(Duration::from_secs(15), session.query("COMMIT"))
                    .await
                    .map_err(|_| "MySQL COMMIT 超时（15s）。".to_string())?;
                match res {
                    Ok(_) => {
                        session.in_transaction = false;
                        session.close().await;
                        Ok(())
                    }
                    Err(e) => {
                        let _ = session.query("ROLLBACK").await;
                        session.close().await;
                        Err(format!("MySQL 提交失败（已回滚）：{e}"))
                    }
                }
            }
            TxBackend::Postgres { mut session, .. } => {
                let res = tokio::time::timeout(Duration::from_secs(15), session.query("COMMIT"))
                    .await
                    .map_err(|_| "PostgreSQL COMMIT 超时（15s）。".to_string())?;
                match res {
                    Ok(_) => {
                        session.in_transaction = false;
                        session.close().await;
                        Ok(())
                    }
                    Err(e) => {
                        let _ = session.query("ROLLBACK").await;
                        session.close().await;
                        Err(format!("PostgreSQL 提交失败（已回滚）：{e}"))
                    }
                }
            }
            TxBackend::Sqlite(h) => h.commit().await,
        }
    }

    async fn rollback(self) -> Result<(), String> {
        match self {
            TxBackend::Mysql { mut session, .. } => {
                let res = tokio::time::timeout(Duration::from_secs(10), session.query("ROLLBACK"))
                    .await
                    .map_err(|_| "MySQL ROLLBACK 超时（10s）。".to_string())?;
                session.in_transaction = false;
                session.close().await;
                res.map(|_| ())
            }
            TxBackend::Postgres { mut session, .. } => {
                let res = tokio::time::timeout(Duration::from_secs(10), session.query("ROLLBACK"))
                    .await
                    .map_err(|_| "PostgreSQL ROLLBACK 超时（10s）。".to_string())?;
                session.in_transaction = false;
                session.close().await;
                res.map(|_| ())
            }
            TxBackend::Sqlite(h) => h.rollback().await,
        }
    }
}

struct LiveTxSession {
    tx_id: String,
    connection_id: String,
    connection_name: String,
    db_type: String,
    database: String,
    env: String,
    backend: Option<TxBackend>,
    statements_executed: usize,
    total_affected_rows: u64,
    rollback_sql_log: Vec<String>,
    created_at: Instant,
    last_activity: Instant,
    idle_timeout: Duration,
}

impl LiveTxSession {
    fn summary(&self) -> DbTxSessionSummary {
        let now = Instant::now();
        let idle = now.duration_since(self.last_activity);
        let remaining = self.idle_timeout.saturating_sub(idle);
        DbTxSessionSummary {
            tx_id: self.tx_id.clone(),
            connection_id: self.connection_id.clone(),
            connection_name: self.connection_name.clone(),
            db_type: self.db_type.clone(),
            database: self.database.clone(),
            env: self.env.clone(),
            state: "open".into(),
            statements_executed: self.statements_executed,
            total_affected_rows: self.total_affected_rows,
            idle_timeout_secs: self.idle_timeout.as_secs(),
            age_secs: now.duration_since(self.created_at).as_secs(),
            idle_secs: idle.as_secs(),
            expires_in_secs: remaining.as_secs(),
        }
    }
}

static TX_SESSIONS: OnceLock<Mutex<HashMap<String, Arc<AsyncMutex<LiveTxSession>>>>> =
    OnceLock::new();
static NEXT_TX_SEQ: AtomicU64 = AtomicU64::new(1);
static WATCHDOG_STARTED: OnceLock<()> = OnceLock::new();

fn sessions_map() -> &'static Mutex<HashMap<String, Arc<AsyncMutex<LiveTxSession>>>> {
    TX_SESSIONS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn ensure_watchdog_started() {
    WATCHDOG_STARTED.get_or_init(|| {
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn(async {
                let mut ticker = tokio::time::interval(Duration::from_secs(5));
                loop {
                    ticker.tick().await;
                    reap_expired_tx_sessions().await;
                }
            });
        }
    });
}

async fn reap_expired_tx_sessions() {
    let candidates: Vec<(String, Arc<AsyncMutex<LiveTxSession>>)> = {
        let map = sessions_map().lock().unwrap_or_else(|e| e.into_inner());
        map.iter().map(|(k, v)| (k.clone(), Arc::clone(v))).collect()
    };
    let now = Instant::now();
    for (id, arc) in candidates {
        let expired = {
            let guard = arc.lock().await;
            now.duration_since(guard.last_activity) >= guard.idle_timeout
        };
        if expired {
            let removed = {
                let mut map = sessions_map().lock().unwrap_or_else(|e| e.into_inner());
                map.remove(&id)
            };
            if let Some(sess_arc) = removed {
                let backend = sess_arc.lock().await.backend.take();
                if let Some(b) = backend {
                    let _ = b.rollback().await;
                }
            }
        }
    }
}

/// Gracefully rollback and close all open interactive transactions on shutdown.
pub async fn close_all_tx_sessions() {
    let drained: Vec<Arc<AsyncMutex<LiveTxSession>>> = {
        let mut map = sessions_map().lock().unwrap_or_else(|e| e.into_inner());
        map.drain().map(|(_, v)| v).collect()
    };
    for sess_arc in drained {
        let backend = sess_arc.lock().await.backend.take();
        if let Some(b) = backend {
            let _ = b.rollback().await;
        }
    }
}

/// Preview SQL write statements (read-only) without mutating any data, returning estimated row
/// counts, sample pre-image rows, limit check, and auto-generated inverse rollback SQL.
pub(crate) async fn preview_write_statements_from_store(
    store: &Mutex<Store>,
    connection_id: &str,
    statements: &[String],
    database: Option<String>,
    max_affected_rows: u64,
    allow_admin: bool,
) -> Result<SqlWritePreviewReport, String> {
    if statements.is_empty() {
        return Err("至少需要提供一条 SQL 语句。".into());
    }
    let (mut rec, password) = load_conn_and_password_async(store, connection_id).await?;
    if let Some(db) = database.filter(|s| !s.trim().is_empty()) {
        rec.database_name = db;
    }
    if matches!(rec.db_type.as_str(), "redis" | "mongodb") {
        return Err(format!(
            "{} 连接暂不支持 SQL 行级写入预览。",
            rec.db_type
        ));
    }
    for (idx, stmt) in statements.iter().enumerate() {
        readonly_guard::validate_write_sql_statement(stmt, allow_admin)
            .map_err(|e| format!("第 {} 条语句校验未通过：{e}", idx + 1))?;
    }
    let limit = max_affected_rows.clamp(1, HARD_MAX_AFFECTED_ROWS);
    let mut previews = Vec::with_capacity(statements.len());
    let mut all_rollback_sql = Vec::new();
    let mut blockers = Vec::new();
    let mut total_estimated = 0u64;

    for (idx, stmt) in statements.iter().enumerate() {
        let parsed = parse_dml_statement(stmt);
        match build_preview_queries(&rec.db_type, &parsed) {
            Err(block_msg) => {
                blockers.push(format!("语句 #{}: {block_msg}", idx + 1));
                previews.push(StatementWritePreview {
                    index: idx,
                    kind: parsed.kind,
                    table: parsed.table,
                    estimated_affected_rows: None,
                    max_affected_rows: limit,
                    exceeds_limit: true,
                    columns: Vec::new(),
                    before_rows: Vec::new(),
                    rollback_sql: Vec::new(),
                    warnings: vec![block_msg],
                });
            }
            Ok(None) => {
                let mut warnings = Vec::new();
                if parsed.kind == "insert" {
                    warnings.push("INSERT 语句无法预查原始行；提交后可按新插入主键执行 DELETE 回滚。".into());
                } else {
                    warnings.push("非 UPDATE/DELETE 语句，未执行影响行数预估。".into());
                }
                previews.push(StatementWritePreview {
                    index: idx,
                    kind: parsed.kind,
                    table: parsed.table,
                    estimated_affected_rows: None,
                    max_affected_rows: limit,
                    exceeds_limit: false,
                    columns: Vec::new(),
                    before_rows: Vec::new(),
                    rollback_sql: Vec::new(),
                    warnings,
                });
            }
            Ok(Some((count_sql, sample_sql))) => {
                let cnt_res =
                    run_preview_readonly_sql(store, &rec, &password, &count_sql).await?;
                let est = cnt_res
                    .rows
                    .first()
                    .and_then(|r| r.first())
                    .and_then(|v| v.as_deref())
                    .and_then(|s| s.parse::<u64>().ok())
                    .unwrap_or(0);
                total_estimated = total_estimated.saturating_add(est);
                let exceeds = est > limit;
                if exceeds {
                    blockers.push(format!(
                        "语句 #{} 预计影响 {est} 行，超过安全上限 max_affected_rows={limit}。",
                        idx + 1
                    ));
                }
                let mut sample_res = if est > 0 {
                    run_preview_readonly_sql(store, &rec, &password, &sample_sql).await?
                } else {
                    SqlQueryResult {
                        columns: Vec::new(),
                        rows: Vec::new(),
                        affected_rows: 0,
                        elapsed_ms: 0,
                        truncated: false,
                        message: String::new(),
                        timing: None,
                    }
                };
                // Generate rollback SQL from real pre-image BEFORE display redaction, then redact preview output.
                let rb = generate_rollback_sql(
                    &rec.db_type,
                    &parsed,
                    &sample_res.columns,
                    &sample_res.rows,
                );
                let mut warnings = Vec::new();
                if est as usize > sample_res.rows.len() && !sample_res.rows.is_empty() {
                    warnings.push(format!(
                        "预计影响 {est} 行，预览与自动回滚 SQL 仅展示前 {} 条样本。",
                        sample_res.rows.len()
                    ));
                }
                redact_preview_sample(&sample_res.columns, &mut sample_res.rows);
                all_rollback_sql.extend(rb.iter().take(20).cloned());
                previews.push(StatementWritePreview {
                    index: idx,
                    kind: parsed.kind,
                    table: parsed.table,
                    estimated_affected_rows: Some(est),
                    max_affected_rows: limit,
                    exceeds_limit: exceeds,
                    columns: sample_res.columns,
                    before_rows: sample_res.rows,
                    rollback_sql: rb,
                    warnings,
                });
            }
        }
    }

    if total_estimated > limit && blockers.is_empty() {
        blockers.push(format!(
            "本批写入累计预计影响 {total_estimated} 行，超过安全上限 max_affected_rows={limit}。"
        ));
    }

    Ok(SqlWritePreviewReport {
        preview: true,
        safe_to_execute: blockers.is_empty(),
        max_affected_rows: limit,
        total_estimated_affected_rows: total_estimated,
        statements: previews,
        rollback_sql: all_rollback_sql,
        blockers,
    })
}

async fn run_preview_readonly_sql(
    store: &Mutex<Store>,
    rec: &DbConnectionRecord,
    password: &str,
    sql: &str,
) -> Result<SqlQueryResult, String> {
    match rec.db_type.as_str() {
        "sqlite" => {
            let path = rec.file_path.clone();
            let q = sql.to_string();
            tokio::task::spawn_blocking(move || sqlite::execute_readonly_query(&path, &q, 50))
                .await
                .map_err(|e| e.to_string())?
        }
        "clickhouse" => super::clickhouse::execute_readonly_query(store, rec, password, sql).await,
        "postgres" => super::pool::execute_pg_pooled(store, rec, password, sql).await,
        _ => super::pool::execute_mysql_pooled(store, rec, password, sql).await,
    }
}

async fn preview_inside_tx_backend(
    backend: &mut TxBackend,
    db_type: &str,
    statements: &[String],
    limit: u64,
) -> Result<SqlWritePreviewReport, String> {
    let mut previews = Vec::with_capacity(statements.len());
    let mut all_rollback_sql = Vec::new();
    let mut blockers = Vec::new();
    let mut total_estimated = 0u64;

    for (idx, stmt) in statements.iter().enumerate() {
        let parsed = parse_dml_statement(stmt);
        match build_preview_queries(db_type, &parsed) {
            Err(block_msg) => {
                blockers.push(format!("语句 #{}: {block_msg}", idx + 1));
                previews.push(StatementWritePreview {
                    index: idx,
                    kind: parsed.kind,
                    table: parsed.table,
                    estimated_affected_rows: None,
                    max_affected_rows: limit,
                    exceeds_limit: true,
                    columns: Vec::new(),
                    before_rows: Vec::new(),
                    rollback_sql: Vec::new(),
                    warnings: vec![block_msg],
                });
            }
            Ok(None) => {
                previews.push(StatementWritePreview {
                    index: idx,
                    kind: parsed.kind,
                    table: parsed.table,
                    estimated_affected_rows: None,
                    max_affected_rows: limit,
                    exceeds_limit: false,
                    columns: Vec::new(),
                    before_rows: Vec::new(),
                    rollback_sql: Vec::new(),
                    warnings: Vec::new(),
                });
            }
            Ok(Some((count_sql, sample_sql))) => {
                let cnt_res = backend.query(&count_sql, 5).await?;
                let est = cnt_res
                    .rows
                    .first()
                    .and_then(|r| r.first())
                    .and_then(|v| v.as_deref())
                    .and_then(|s| s.parse::<u64>().ok())
                    .unwrap_or(0);
                total_estimated = total_estimated.saturating_add(est);
                let exceeds = est > limit;
                if exceeds {
                    blockers.push(format!(
                        "语句 #{} 预计影响 {est} 行，超过安全上限 max_affected_rows={limit}。",
                        idx + 1
                    ));
                }
                let mut sample_res = if est > 0 {
                    backend.query(&sample_sql, 20).await?
                } else {
                    SqlQueryResult {
                        columns: Vec::new(),
                        rows: Vec::new(),
                        affected_rows: 0,
                        elapsed_ms: 0,
                        truncated: false,
                        message: String::new(),
                        timing: None,
                    }
                };
                let rb =
                    generate_rollback_sql(db_type, &parsed, &sample_res.columns, &sample_res.rows);
                redact_preview_sample(&sample_res.columns, &mut sample_res.rows);
                all_rollback_sql.extend(rb.iter().take(20).cloned());
                previews.push(StatementWritePreview {
                    index: idx,
                    kind: parsed.kind,
                    table: parsed.table,
                    estimated_affected_rows: Some(est),
                    max_affected_rows: limit,
                    exceeds_limit: exceeds,
                    columns: sample_res.columns,
                    before_rows: sample_res.rows,
                    rollback_sql: rb,
                    warnings: Vec::new(),
                });
            }
        }
    }
    if total_estimated > limit && blockers.is_empty() {
        blockers.push(format!(
            "累计预计影响 {total_estimated} 行，超过安全上限 max_affected_rows={limit}。"
        ));
    }
    Ok(SqlWritePreviewReport {
        preview: true,
        safe_to_execute: blockers.is_empty(),
        max_affected_rows: limit,
        total_estimated_affected_rows: total_estimated,
        statements: previews,
        rollback_sql: all_rollback_sql,
        blockers,
    })
}

/// Dispatch all `conch_db_tx` actions (`begin`, `query`, `execute`, `commit`, `rollback`, `status`).
pub(crate) async fn handle_db_tx_action(
    store: &Mutex<Store>,
    req: &DbTxActionRequest,
    resolved_env: Option<String>,
    allow_admin: bool,
) -> Result<serde_json::Value, String> {
    ensure_watchdog_started();
    reap_expired_tx_sessions().await;

    let action = req.action.trim().to_ascii_lowercase();
    match action.as_str() {
        "status" => {
            if let Some(ref tid) = req.tx_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                let sess_arc = {
                    let map = sessions_map().lock().unwrap_or_else(|e| e.into_inner());
                    map.get(*tid).cloned()
                }
                .ok_or_else(|| format!("事务会话 `{tid}` 不存在或已提交/超时回滚。"))?;
                let guard = sess_arc.lock().await;
                return Ok(serde_json::json!({
                    "action": "status",
                    "session": guard.summary(),
                    "rollbackSqlCount": guard.rollback_sql_log.len(),
                }));
            }
            let arcs: Vec<Arc<AsyncMutex<LiveTxSession>>> = {
                let map = sessions_map().lock().unwrap_or_else(|e| e.into_inner());
                map.values().cloned().collect()
            };
            let mut list = Vec::with_capacity(arcs.len());
            for a in arcs {
                list.push(a.lock().await.summary());
            }
            Ok(serde_json::json!({
                "action": "status",
                "activeCount": list.len(),
                "maxSessions": MAX_TX_SESSIONS,
                "sessions": list,
            }))
        }
        "begin" => {
            let conn_id = req
                .connection_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "action=begin 必须提供 connection_id。".to_string())?;
            {
                let map = sessions_map().lock().unwrap_or_else(|e| e.into_inner());
                if map.len() >= MAX_TX_SESSIONS {
                    return Err(format!(
                        "当前活动事务会话已达上限（{MAX_TX_SESSIONS}），请先 commit 或 rollback 已有事务。"
                    ));
                }
            }
            let total_started = Instant::now();
            let (mut rec, password) = load_conn_and_password_async(store, conn_id).await?;
            if let Some(db) = req.database.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                rec.database_name = db.to_string();
            }
            let idle_secs = req
                .idle_timeout_secs
                .unwrap_or(DEFAULT_IDLE_TIMEOUT_SECS)
                .clamp(MIN_IDLE_TIMEOUT_SECS, MAX_IDLE_TIMEOUT_SECS);

            let (backend, timing) = match rec.db_type.as_str() {
                "sqlite" => {
                    let path = rec.file_path.clone();
                    let t0 = Instant::now();
                    let h = tokio::task::spawn_blocking(move || SqliteTxHandle::open(&path))
                        .await
                        .map_err(|e| e.to_string())??;
                    (
                        TxBackend::Sqlite(h),
                        SqlTiming {
                            queue_ms: 0,
                            tunnel_ms: 0,
                            db_connect_ms: t0.elapsed().as_millis() as u64,
                            sql_ms: 0,
                            total_ms: total_started.elapsed().as_millis() as u64,
                            tunnel_reused: false,
                            pool_reused: false,
                        },
                    )
                }
                "mysql" => {
                    let (stream, guard, t_timing) = open_db_transport_stream(store, &rec).await?;
                    let c0 = Instant::now();
                    let mut session = MysqlSession::connect(stream, &rec, &password).await?;
                    let db_connect_ms = c0.elapsed().as_millis() as u64;
                    let s0 = Instant::now();
                    session.query("START TRANSACTION").await.map_err(|e| {
                        format!("开启 MySQL 事务失败：{e}")
                    })?;
                    session.in_transaction = true;
                    (
                        TxBackend::Mysql {
                            session,
                            _kube_guard: guard,
                        },
                        SqlTiming {
                            queue_ms: t_timing.queue_ms,
                            tunnel_ms: t_timing.tunnel_ms,
                            db_connect_ms,
                            sql_ms: s0.elapsed().as_millis() as u64,
                            total_ms: total_started.elapsed().as_millis() as u64,
                            tunnel_reused: t_timing.tunnel_reused,
                            pool_reused: false,
                        },
                    )
                }
                "postgres" => {
                    let (stream, guard, t_timing) = open_db_transport_stream(store, &rec).await?;
                    let c0 = Instant::now();
                    let mut session = PgSession::connect(stream, &rec, &password).await?;
                    let db_connect_ms = c0.elapsed().as_millis() as u64;
                    let s0 = Instant::now();
                    session
                        .query("BEGIN")
                        .await
                        .map_err(|e| format!("开启 PostgreSQL 事务失败：{e}"))?;
                    session.in_transaction = true;
                    (
                        TxBackend::Postgres {
                            session,
                            _kube_guard: guard,
                        },
                        SqlTiming {
                            queue_ms: t_timing.queue_ms,
                            tunnel_ms: t_timing.tunnel_ms,
                            db_connect_ms,
                            sql_ms: s0.elapsed().as_millis() as u64,
                            total_ms: total_started.elapsed().as_millis() as u64,
                            tunnel_reused: t_timing.tunnel_reused,
                            pool_reused: false,
                        },
                    )
                }
                other => {
                    return Err(format!(
                        "数据库类型 `{other}` 不支持多轮交互式 SQL 事务（仅支持 MySQL / PostgreSQL / SQLite）。"
                    ));
                }
            };

            let seq = NEXT_TX_SEQ.fetch_add(1, Ordering::SeqCst);
            let tx_id = format!("tx-{}-{seq}", chrono::Utc::now().timestamp());
            let now = Instant::now();
            let sess = LiveTxSession {
                tx_id: tx_id.clone(),
                connection_id: rec.id.clone(),
                connection_name: rec.name.clone(),
                db_type: rec.db_type.clone(),
                database: rec.database_name.clone(),
                env: resolved_env.unwrap_or_else(|| rec.env_tag.clone()),
                backend: Some(backend),
                statements_executed: 0,
                total_affected_rows: 0,
                rollback_sql_log: Vec::new(),
                created_at: now,
                last_activity: now,
                idle_timeout: Duration::from_secs(idle_secs),
            };
            let summary = sess.summary();
            {
                let mut map = sessions_map().lock().unwrap_or_else(|e| e.into_inner());
                map.insert(tx_id.clone(), Arc::new(AsyncMutex::new(sess)));
            }
            Ok(serde_json::json!({
                "action": "begin",
                "txId": tx_id,
                "session": summary,
                "timing": timing,
                "note": format!("事务已开启并绑定单一数据库连接；如空闲超过 {idle_secs}s 将自动 ROLLBACK 并释放锁。"),
            }))
        }
        "query" => {
            let tid = require_tx_id(req)?;
            let sql = req
                .sql
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "action=query 必须提供 sql 参数。".to_string())?;
            readonly_guard::validate_readonly_sql(sql)?;
            let sess_arc = lookup_tx(&tid)?;
            let mut guard = sess_arc.lock().await;
            guard.last_activity = Instant::now();
            let cap = req.max_rows.clamp(1, 500);
            let backend = guard
                .backend
                .as_mut()
                .ok_or_else(|| "事务连接已关闭。".to_string())?;
            let mut res = backend.query(sql, cap).await?;
            readonly_guard::redact_sensitive_sql_result(&mut res);
            guard.last_activity = Instant::now();
            Ok(serde_json::json!({
                "action": "query",
                "txId": tid,
                "columns": res.columns,
                "rows": res.rows,
                "rowCount": res.rows.len(),
                "truncated": res.truncated,
                "elapsedMs": res.elapsed_ms,
                "message": res.message,
                "session": guard.summary(),
            }))
        }
        "execute" => {
            let tid = require_tx_id(req)?;
            let stmts = collect_tx_statements(req)?;
            for (idx, stmt) in stmts.iter().enumerate() {
                readonly_guard::validate_write_sql_statement(stmt, allow_admin)
                    .map_err(|e| format!("第 {} 条语句校验未通过：{e}", idx + 1))?;
            }
            let max_affected = req
                .max_affected_rows
                .unwrap_or(DEFAULT_MAX_AFFECTED_ROWS)
                .clamp(1, HARD_MAX_AFFECTED_ROWS);
            let cap = req.max_rows.clamp(1, 500);

            let sess_arc = lookup_tx(&tid)?;
            let mut guard = sess_arc.lock().await;
            guard.last_activity = Instant::now();
            let db_type = guard.db_type.clone();

            if req.preview {
                let backend = guard
                    .backend
                    .as_mut()
                    .ok_or_else(|| "事务连接已关闭。".to_string())?;
                let report =
                    preview_inside_tx_backend(backend, &db_type, &stmts, max_affected).await?;
                guard.last_activity = Instant::now();
                return Ok(serde_json::json!({
                    "action": "execute",
                    "txId": tid,
                    "previewReport": report,
                    "session": guard.summary(),
                }));
            }

            // Pre-flight row-limit & rollback-SQL capture inside the SAME pinned transaction!
            let preflight = {
                let backend = guard
                    .backend
                    .as_mut()
                    .ok_or_else(|| "事务连接已关闭。".to_string())?;
                preview_inside_tx_backend(backend, &db_type, &stmts, max_affected).await?
            };
            if !preflight.safe_to_execute {
                return Err(format!(
                    "安全写入门禁已拦截（事务保持未提交，可继续调整或回滚）：{}",
                    preflight.blockers.join("；")
                ));
            }

            let mut results = Vec::with_capacity(stmts.len());
            let mut step_affected = 0u64;
            for (idx, stmt) in stmts.iter().enumerate() {
                let backend = guard
                    .backend
                    .as_mut()
                    .ok_or_else(|| "事务连接已关闭。".to_string())?;
                let mut res = backend
                    .query(stmt, cap)
                    .await
                    .map_err(|e| format!("第 {} 条语句执行失败（事务仍处于打开状态，请决定修复或 rollback）：{e}", idx + 1))?;
                readonly_guard::redact_sensitive_sql_result(&mut res);
                step_affected = step_affected.saturating_add(res.affected_rows);
                results.push(SqlWriteStatementResult {
                    index: idx,
                    statement_preview: statement_preview(stmt),
                    affected_rows: res.affected_rows,
                    columns: res.columns,
                    rows: res.rows,
                    truncated: res.truncated,
                    elapsed_ms: res.elapsed_ms,
                    message: res.message,
                });
            }
            guard.statements_executed += results.len();
            guard.total_affected_rows = guard.total_affected_rows.saturating_add(step_affected);
            for rb in &preflight.rollback_sql {
                if guard.rollback_sql_log.len() < MAX_ROLLBACK_SQL_ITEMS {
                    guard.rollback_sql_log.push(rb.clone());
                }
            }
            guard.last_activity = Instant::now();

            Ok(serde_json::json!({
                "action": "execute",
                "txId": tid,
                "committed": false,
                "statementCount": results.len(),
                "affectedRows": step_affected,
                "rollbackSql": preflight.rollback_sql,
                "results": results,
                "session": guard.summary(),
            }))
        }
        "commit" => {
            let tid = require_tx_id(req)?;
            let sess_arc = remove_tx(&tid)?;
            let mut guard = sess_arc.lock().await;
            let conn_id = guard.connection_id.clone();
            let database = if guard.database.is_empty() {
                None
            } else {
                Some(guard.database.clone())
            };
            let summary = guard.summary();
            let rollback_sql = guard.rollback_sql_log.clone();
            let backend = guard
                .backend
                .take()
                .ok_or_else(|| "事务连接已关闭。".to_string())?;
            backend.commit().await?;

            let mut verification: Option<serde_json::Value> = None;
            if let Some(vsql) = req
                .verify_sql
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                readonly_guard::validate_readonly_sql(vsql)?;
                let vres = super::execute_readonly_query_from_store(
                    store,
                    &conn_id,
                    vsql,
                    database,
                    req.max_rows.clamp(1, 200),
                )
                .await?;
                verification = Some(serde_json::json!({
                    "sql": vsql,
                    "columns": vres.columns,
                    "rows": vres.rows,
                    "rowCount": vres.rows.len(),
                    "elapsedMs": vres.elapsed_ms,
                }));
            }

            Ok(serde_json::json!({
                "action": "commit",
                "txId": tid,
                "committed": true,
                "statementsExecuted": summary.statements_executed,
                "totalAffectedRows": summary.total_affected_rows,
                "rollbackSql": rollback_sql,
                "verification": verification,
            }))
        }
        "rollback" => {
            let tid = require_tx_id(req)?;
            let sess_arc = remove_tx(&tid)?;
            let mut guard = sess_arc.lock().await;
            let summary = guard.summary();
            let backend = guard
                .backend
                .take()
                .ok_or_else(|| "事务连接已关闭。".to_string())?;
            backend.rollback().await?;
            Ok(serde_json::json!({
                "action": "rollback",
                "txId": tid,
                "rolledBack": true,
                "statementsDiscarded": summary.statements_executed,
                "affectedRowsDiscarded": summary.total_affected_rows,
            }))
        }
        other => Err(format!(
            "不支持的 conch_db_tx action `{other}`（支持 begin / query / execute / commit / rollback / status）。"
        )),
    }
}

fn require_tx_id(req: &DbTxActionRequest) -> Result<String, String> {
    req.tx_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .ok_or_else(|| format!("action={} 必须提供 tx_id。", req.action))
}

fn lookup_tx(tid: &str) -> Result<Arc<AsyncMutex<LiveTxSession>>, String> {
    let map = sessions_map().lock().unwrap_or_else(|e| e.into_inner());
    map.get(tid)
        .cloned()
        .ok_or_else(|| format!("事务会话 `{tid}` 不存在或已提交/超时回滚。"))
}

fn remove_tx(tid: &str) -> Result<Arc<AsyncMutex<LiveTxSession>>, String> {
    let mut map = sessions_map().lock().unwrap_or_else(|e| e.into_inner());
    map.remove(tid)
        .ok_or_else(|| format!("事务会话 `{tid}` 不存在或已提交/超时回滚。"))
}

fn collect_tx_statements(req: &DbTxActionRequest) -> Result<Vec<String>, String> {
    if !req.statements.is_empty() {
        let out: Vec<String> = req
            .statements
            .iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        if out.is_empty() {
            return Err("statements 不能为空。".into());
        }
        return Ok(out);
    }
    if let Some(sql) = req.sql.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        return readonly_guard::split_sql_statements_safe(sql);
    }
    Err("action=execute 必须提供 sql 或 statements。".into())
}
