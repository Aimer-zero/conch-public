//! Built-in Database Client (SQLite, PostgreSQL v3, MySQL 4.1+/8.0, ClickHouse HTTP,
//! MongoDB OP_MSG/BSON, Redis RESP) with direct TCP/TLS and SSH `direct-tcpip` tunneling —
//! zero external C libraries or extra Cargo crates.

pub mod clickhouse;
pub mod dba;
pub mod dba_deep;
pub mod dba_guard;
pub mod deadlocks;
pub mod mongodb;
pub mod mysql;
pub mod pool;
pub mod postgres;
pub mod readonly_guard;
pub mod redis;
pub mod sqlite;
pub mod tls;
pub mod tx_session;
pub mod write_safety;

use crate::{
    secrets,
    store::{DbConnectionInput, DbConnectionRecord, Store},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    sync::Mutex,
    time::{Duration, Instant},
};
use tauri::State;

const DB_OP_TIMEOUT: Duration = Duration::from_secs(20);
const MAX_RESULT_ROWS: usize = 2000;

pub use crate::ssh_tunnel::AsyncBiStream as AsyncSqlStream;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SqlTableColumn {
    pub name: String,
    pub data_type: String,
    pub nullable: bool,
    pub primary_key: bool,
    pub default_value: Option<String>,
    #[serde(default)]
    pub extra: String,
}

/// Per-stage latency telemetry for DB queries (identifies queue vs SSH tunnel vs DB handshake vs SQL).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SqlTiming {
    pub queue_ms: u64,
    pub tunnel_ms: u64,
    pub db_connect_ms: u64,
    pub sql_ms: u64,
    pub total_ms: u64,
    pub tunnel_reused: bool,
    pub pool_reused: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SqlQueryResult {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<Option<String>>>,
    pub affected_rows: u64,
    pub elapsed_ms: u64,
    pub truncated: bool,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timing: Option<SqlTiming>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SqlWriteStatementResult {
    pub index: usize,
    pub statement_preview: String,
    pub affected_rows: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub columns: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rows: Vec<Vec<Option<String>>>,
    pub truncated: bool,
    pub elapsed_ms: u64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SqlWriteResult {
    pub transactional: bool,
    pub committed: bool,
    pub statement_count: usize,
    pub total_affected_rows: u64,
    pub elapsed_ms: u64,
    pub results: Vec<SqlWriteStatementResult>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timing: Option<SqlTiming>,
}

pub(crate) fn statement_preview(sql: &str) -> String {
    let compact: String = sql.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut out: String = compact.chars().take(120).collect();
    if compact.chars().count() > 120 {
        out.push('…');
    }
    out
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SqlTablePage {
    pub table: String,
    pub columns: Vec<SqlTableColumn>,
    pub rows: Vec<Vec<Option<String>>>,
    pub total_rows: u64,
    pub limit: u64,
    pub offset: u64,
    pub elapsed_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SqlTestResult {
    pub ok: bool,
    pub version: String,
    pub elapsed_ms: u64,
    pub message: String,
}

pub fn db_secret_key(id: &str) -> String {
    format!("db.{id}.password")
}

pub fn validate_sql_identifier(ident: &str) -> Result<&str, String> {
    let trimmed = ident.trim();
    if trimmed.is_empty() || trimmed.len() > 128 || trimmed.chars().any(char::is_control) {
        return Err("无效的数据库对象名称。".into());
    }
    if trimmed.contains('\0') || trimmed.contains(';') {
        return Err("数据库对象名称包含非法字符。".into());
    }
    Ok(trimmed)
}

pub fn quote_pg_ident(ident: &str) -> Result<String, String> {
    let clean = validate_sql_identifier(ident)?;
    Ok(format!("\"{}\"", clean.replace('"', "\"\"")))
}

/// Split an optional `schema.table` reference (defaulting to `public`) and quote both identifiers.
pub fn split_pg_schema_table(raw: &str) -> Result<(&str, &str), String> {
    let clean = validate_sql_identifier(raw)?;
    if let Some((schema, table)) = clean.split_once('.') {
        Ok((validate_sql_identifier(schema)?, validate_sql_identifier(table)?))
    } else {
        Ok(("public", clean))
    }
}

pub fn quote_pg_table_ref(raw: &str) -> Result<String, String> {
    let (schema, table) = split_pg_schema_table(raw)?;
    Ok(format!("{}.{}", quote_pg_ident(schema)?, quote_pg_ident(table)?))
}

pub fn quote_mysql_ident(ident: &str) -> Result<String, String> {
    let clean = validate_sql_identifier(ident)?;
    Ok(format!("`{}`", clean.replace('`', "``")))
}

pub fn quote_sql_literal(val: &Option<String>) -> String {
    match val {
        None => "NULL".to_string(),
        Some(s) => format!("'{}'", s.replace('\'', "''")),
    }
}

pub fn quote_mysql_literal(val: &Option<String>) -> String {
    match val {
        None => "NULL".to_string(),
        Some(s) => format!(
            "'{}'",
            s.replace('\\', "\\\\")
                .replace('\'', "\\'")
                .replace('\0', "\\0")
                .replace('\n', "\\n")
                .replace('\r', "\\r")
        ),
    }
}

pub(crate) async fn load_conn_and_password_async(
    store: &Mutex<Store>,
    connection_id: &str,
) -> Result<(DbConnectionRecord, String), String> {
    let rec = {
        let s = store.lock().map_err(|e| e.to_string())?;
        s.db_connection_get(connection_id)?
    };
    if rec.db_type == "sqlite" || secrets::service().is_err() {
        return Ok((rec, String::new()));
    }
    let secret_key = db_secret_key(&rec.id);
    let password = tokio::task::spawn_blocking(move || {
        secrets::get_cached(&secret_key, Duration::from_secs(30))
    })
    .await
    .map_err(|e| e.to_string())??
    .unwrap_or_default();
    Ok((rec, password))
}

pub(crate) async fn list_databases_from_store(
    store: &Mutex<Store>,
    connection_id: &str,
) -> Result<Vec<String>, String> {
    let (rec, password) = load_conn_and_password_async(store, connection_id).await?;
    match rec.db_type.as_str() {
        "sqlite" => Ok(vec!["main".into()]),
        "redis" => Err("该连接是 Redis 实例，请使用 redis 工具（conch_redis_databases）。".into()),
        "clickhouse" => clickhouse::list_databases(store, &rec, &password).await,
        "mongodb" => {
            let r = rec.clone();
            with_network_stream(store, &rec, move |stream| async move {
                mongodb::list_databases(stream, &r, &password).await
            })
            .await
        }
        "postgres" => {
            let r = rec.clone();
            with_network_stream(store, &rec, move |stream| async move {
                postgres::list_databases(stream, &r, &password).await
            })
            .await
        }
        _ => {
            let r = rec.clone();
            with_network_stream(store, &rec, move |stream| async move {
                mysql::list_databases(stream, &r, &password).await
            })
            .await
        }
    }
}

pub(crate) async fn list_tables_from_store(
    store: &Mutex<Store>,
    connection_id: &str,
    database: Option<String>,
) -> Result<Vec<String>, String> {
    let (mut rec, password) = load_conn_and_password_async(store, connection_id).await?;
    if let Some(db) = database.filter(|s| !s.trim().is_empty()) {
        rec.database_name = db;
    }
    match rec.db_type.as_str() {
        "sqlite" => {
            let path = rec.file_path.clone();
            tokio::task::spawn_blocking(move || sqlite::list_tables(&path))
                .await
                .map_err(|e| e.to_string())?
        }
        "redis" => Err("该连接是 Redis 实例，请使用 conch_redis_scan_keys。".into()),
        "clickhouse" => clickhouse::list_tables(store, &rec, &password).await,
        "mongodb" => {
            let r = rec.clone();
            with_network_stream(store, &rec, move |stream| async move {
                mongodb::list_collections(stream, &r, &password).await
            })
            .await
        }
        "postgres" => {
            let r = rec.clone();
            with_network_stream(store, &rec, move |stream| async move {
                postgres::list_tables(stream, &r, &password).await
            })
            .await
        }
        _ => {
            let r = rec.clone();
            with_network_stream(store, &rec, move |stream| async move {
                mysql::list_tables(stream, &r, &password).await
            })
            .await
        }
    }
}

pub(crate) async fn describe_table_from_store(
    store: &Mutex<Store>,
    connection_id: &str,
    table: &str,
    database: Option<String>,
) -> Result<Vec<SqlTableColumn>, String> {
    let (mut rec, password) = load_conn_and_password_async(store, connection_id).await?;
    if let Some(db) = database.filter(|s| !s.trim().is_empty()) {
        rec.database_name = db;
    }
    let clean_table = validate_sql_identifier(table)?.to_string();
    match rec.db_type.as_str() {
        "sqlite" => {
            let path = rec.file_path.clone();
            tokio::task::spawn_blocking(move || sqlite::describe_table(&path, &clean_table))
                .await
                .map_err(|e| e.to_string())?
        }
        "redis" => Err("该连接是 Redis 实例，不支持关系型表结构查询。".into()),
        "clickhouse" => clickhouse::describe_table(store, &rec, &password, &clean_table).await,
        "mongodb" => {
            let r = rec.clone();
            with_network_stream(store, &rec, move |stream| async move {
                mongodb::describe_collection_schema(stream, &r, &password, &clean_table).await
            })
            .await
        }
        "postgres" => {
            let r = rec.clone();
            with_network_stream(store, &rec, move |stream| async move {
                postgres::describe_table(stream, &r, &password, &clean_table).await
            })
            .await
        }
        _ => {
            let r = rec.clone();
            with_network_stream(store, &rec, move |stream| async move {
                mysql::describe_table(stream, &r, &password, &clean_table).await
            })
            .await
        }
    }
}

pub(crate) async fn execute_readonly_query_from_store(
    store: &Mutex<Store>,
    connection_id: &str,
    sql: &str,
    database: Option<String>,
    max_rows: usize,
) -> Result<SqlQueryResult, String> {
    let (mut rec, password) = load_conn_and_password_async(store, connection_id).await?;
    if let Some(db) = database.filter(|s| !s.trim().is_empty()) {
        rec.database_name = db;
    }
    let cap = max_rows.clamp(1, 500);
    if rec.db_type == "mongodb" {
        let mut cmd: serde_json::Value = serde_json::from_str(sql.trim())
            .map_err(|e| format!("MongoDB 只读查询需传入 JSON 命令（例如 {{\"find\":\"orders\",\"filter\":{{}},\"limit\":20}}）：{e}"))?;
        mongodb::validate_readonly_mongo_command(&cmd)?;
        if let Some(map) = cmd.as_object_mut() {
            if map.contains_key("find") {
                let lim = map
                    .get("limit")
                    .and_then(serde_json::Value::as_u64)
                    .unwrap_or(cap as u64)
                    .min(cap as u64) as i64;
                map.insert("limit".into(), serde_json::Value::Number(lim.into()));
            }
        }
        let r = rec.clone();
        let mut out = with_network_stream(store, &rec, move |stream| async move {
            mongodb::run_command(stream, &r, &password, cmd).await
        })
        .await?;
        mongodb::redact_sensitive_mongo_value(&mut out.output);
        if let Some(docs) = out
            .output
            .pointer("/cursor/firstBatch")
            .and_then(serde_json::Value::as_array)
        {
            let truncated = docs.len() > cap;
            let rows: Vec<Vec<Option<String>>> = docs
                .iter()
                .take(cap)
                .map(|d| vec![Some(d.to_string())])
                .collect();
            let count = rows.len();
            return Ok(SqlQueryResult {
                columns: vec!["document".into()],
                rows,
                affected_rows: count as u64,
                elapsed_ms: out.elapsed_ms,
                truncated,
                message: format!("返回 {count} 篇 MongoDB 文档"),
                timing: None,
            });
        }
        return Ok(SqlQueryResult {
            columns: vec!["output".into()],
            rows: vec![vec![Some(out.output.to_string())]],
            affected_rows: 1,
            elapsed_ms: out.elapsed_ms,
            truncated: false,
            message: "MongoDB 只读命令执行成功".into(),
            timing: None,
        });
    }

    readonly_guard::validate_readonly_sql(sql)?;
    let mut res = match rec.db_type.as_str() {
        "sqlite" => {
            let path = rec.file_path.clone();
            let q = sql.to_string();
            let started = Instant::now();
            let mut out = tokio::task::spawn_blocking(move || {
                sqlite::execute_readonly_query(&path, &q, cap)
            })
            .await
            .map_err(|e| e.to_string())??;
            let ms = started.elapsed().as_millis() as u64;
            out.timing = Some(SqlTiming {
                queue_ms: 0,
                tunnel_ms: 0,
                db_connect_ms: 0,
                sql_ms: out.elapsed_ms,
                total_ms: ms,
                tunnel_reused: false,
                pool_reused: false,
            });
            out
        }
        "redis" => return Err("该连接是 Redis 实例，请使用 conch_redis_query。".into()),
        "clickhouse" => clickhouse::execute_readonly_query(store, &rec, &password, sql).await?,
        "postgres" => pool::execute_pg_pooled(store, &rec, &password, sql).await?,
        _ => pool::execute_mysql_pooled(store, &rec, &password, sql).await?,
    };
    if res.rows.len() > cap {
        res.rows.truncate(cap);
        res.truncated = true;
    }
    readonly_guard::redact_sensitive_sql_result(&mut res);
    Ok(res)
}

pub(crate) async fn redis_list_databases_from_store(
    store: &Mutex<Store>,
    connection_id: &str,
) -> Result<Vec<redis::RedisDbInfo>, String> {
    let (rec, password) = load_conn_and_password_async(store, connection_id).await?;
    if rec.db_type != "redis" {
        return Err("目标连接不是 Redis 实例。".into());
    }
    let r = rec.clone();
    with_network_stream(store, &rec, move |stream| async move {
        redis::list_databases(stream, &r, &password).await
    })
    .await
}

pub(crate) async fn redis_scan_keys_from_store(
    store: &Mutex<Store>,
    connection_id: &str,
    db: u16,
    cursor: &str,
    pattern: &str,
    count: u32,
) -> Result<redis::RedisScanPage, String> {
    let (rec, password) = load_conn_and_password_async(store, connection_id).await?;
    if rec.db_type != "redis" {
        return Err("目标连接不是 Redis 实例。".into());
    }
    let r = rec.clone();
    let cur = cursor.to_string();
    let pat = pattern.to_string();
    let lim = count.clamp(1, 200);
    with_network_stream(store, &rec, move |stream| async move {
        redis::scan_keys(stream, &r, &password, db, &cur, &pat, lim).await
    })
    .await
}

pub(crate) async fn redis_get_key_from_store(
    store: &Mutex<Store>,
    connection_id: &str,
    db: u16,
    key: &str,
) -> Result<redis::RedisKeyDetail, String> {
    let (rec, password) = load_conn_and_password_async(store, connection_id).await?;
    if rec.db_type != "redis" {
        return Err("目标连接不是 Redis 实例。".into());
    }
    let r = rec.clone();
    let k = key.to_string();
    with_network_stream(store, &rec, move |stream| async move {
        redis::get_key(stream, &r, &password, db, &k).await
    })
    .await
}

pub(crate) async fn execute_write_statements_from_store(
    store: &Mutex<Store>,
    connection_id: &str,
    statements: Vec<String>,
    database: Option<String>,
    transactional: bool,
    max_rows: usize,
    allow_admin: bool,
) -> Result<SqlWriteResult, String> {
    if statements.is_empty() {
        return Err("至少需要提供一条 SQL 语句或 MongoDB JSON 命令。".into());
    }
    if statements.len() > 50 {
        return Err("单次写入最多允许 50 条语句，请拆批执行。".into());
    }
    let (mut rec, password) = load_conn_and_password_async(store, connection_id).await?;
    if let Some(db) = database.filter(|s| !s.trim().is_empty()) {
        rec.database_name = db;
    }
    let cap = max_rows.clamp(1, 500);

    if rec.db_type == "redis" {
        return Err("该连接是 Redis 实例，请改用 conch_redis_execute。".into());
    }
    if rec.db_type == "mongodb" {
        if transactional && statements.len() > 1 {
            return Err(
                "MongoDB 连接不支持隐式多语句 SQL 事务；请传 transactional: false 或拆分为单条命令。".into(),
            );
        }
        let started = Instant::now();
        let mut results = Vec::with_capacity(statements.len());
        let mut total_affected = 0u64;
        for (idx, raw) in statements.iter().enumerate() {
            let cmd: serde_json::Value = serde_json::from_str(raw.trim()).map_err(|e| {
                format!(
                    "第 {} 条 MongoDB 命令不是有效 JSON（例如 {{\"update\":\"orders\",\"updates\":[...]}}）：{e}",
                    idx + 1
                )
            })?;
            if !allow_admin {
                if let Some(map) = cmd.as_object() {
                    let blocked = ["shutdown", "dropDatabase", "dropAllUsersFromDatabase", "dropAllRolesFromDatabase", "fsyncUnlock"];
                    if let Some(bad) = blocked.iter().find(|k| map.contains_key(**k)) {
                        return Err(format!(
                            "数据读写模式（data_rw）禁止 MongoDB 管理命令 `{bad}`，如需执行请切换至「完全访问」。"
                        ));
                    }
                }
            }
            let r = rec.clone();
            let pwd = password.clone();
            let mut out = with_network_stream(store, &rec, move |stream| async move {
                mongodb::run_command(stream, &r, &pwd, cmd).await
            })
            .await
            .map_err(|e| format!("第 {} 条 MongoDB 命令执行失败：{e}", idx + 1))?;
            mongodb::redact_sensitive_mongo_value(&mut out.output);
            let affected = out
                .output
                .get("nModified")
                .or_else(|| out.output.get("n"))
                .and_then(serde_json::Value::as_u64)
                .unwrap_or(1);
            total_affected = total_affected.saturating_add(affected);
            results.push(SqlWriteStatementResult {
                index: idx,
                statement_preview: statement_preview(raw),
                affected_rows: affected,
                columns: vec!["output".into()],
                rows: vec![vec![Some(out.output.to_string())]],
                truncated: false,
                elapsed_ms: out.elapsed_ms,
                message: "MongoDB 命令执行成功".into(),
            });
        }
        return Ok(SqlWriteResult {
            transactional: false,
            committed: true,
            statement_count: results.len(),
            total_affected_rows: total_affected,
            elapsed_ms: started.elapsed().as_millis() as u64,
            results,
            timing: None,
        });
    }

    for (idx, stmt) in statements.iter().enumerate() {
        readonly_guard::validate_write_sql_statement(stmt, allow_admin)
            .map_err(|e| format!("第 {} 条语句校验未通过：{e}", idx + 1))?;
    }

    let mut out = match rec.db_type.as_str() {
        "sqlite" => {
            let path = rec.file_path.clone();
            tokio::task::spawn_blocking(move || {
                sqlite::execute_batch(&path, &statements, transactional, cap)
            })
            .await
            .map_err(|e| e.to_string())??
        }
        "clickhouse" => {
            if transactional && statements.len() > 1 {
                return Err(
                    "ClickHouse 不支持多语句原子事务；请传 transactional: false 或拆分为单条语句。".into(),
                );
            }
            let started = Instant::now();
            let mut results = Vec::with_capacity(statements.len());
            let mut total_affected = 0u64;
            for (idx, stmt) in statements.iter().enumerate() {
                let mut res = clickhouse::execute_query(store, &rec, &password, stmt)
                    .await
                    .map_err(|e| format!("第 {} 条 ClickHouse 语句执行失败：{e}", idx + 1))?;
                if res.rows.len() > cap {
                    res.rows.truncate(cap);
                    res.truncated = true;
                }
                total_affected = total_affected.saturating_add(res.affected_rows);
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
            SqlWriteResult {
                transactional: false,
                committed: true,
                statement_count: results.len(),
                total_affected_rows: total_affected,
                elapsed_ms: started.elapsed().as_millis() as u64,
                results,
                timing: None,
            }
        }
        "postgres" => {
            let r = rec.clone();
            with_network_stream(store, &rec, move |stream| async move {
                postgres::execute_batch(stream, &r, &password, &statements, transactional, cap).await
            })
            .await?
        }
        _ => {
            let r = rec.clone();
            with_network_stream(store, &rec, move |stream| async move {
                mysql::execute_batch(stream, &r, &password, &statements, transactional, cap).await
            })
            .await?
        }
    };
    for item in &mut out.results {
        readonly_guard::redact_sensitive_columns_and_rows(&item.columns, &mut item.rows);
    }
    Ok(out)
}

pub(crate) async fn redis_execute_write_command_from_store(
    store: &Mutex<Store>,
    connection_id: &str,
    db: u16,
    command: &str,
    allow_admin: bool,
) -> Result<redis::RedisCommandResult, String> {
    readonly_guard::validate_write_redis_command(command, allow_admin)?;
    let (rec, password) = load_conn_and_password_async(store, connection_id).await?;
    if rec.db_type != "redis" {
        return Err("目标连接不是 Redis 实例。".into());
    }
    let r = rec.clone();
    let cmd = command.to_string();
    with_network_stream(store, &rec, move |stream| async move {
        redis::execute_command(stream, &r, &password, db, &cmd).await
    })
    .await
}

pub(crate) async fn redis_execute_readonly_command_from_store(
    store: &Mutex<Store>,
    connection_id: &str,
    db: u16,
    command: &str,
) -> Result<redis::RedisCommandResult, String> {
    readonly_guard::validate_readonly_redis_command(command)?;
    let (rec, password) = load_conn_and_password_async(store, connection_id).await?;
    if rec.db_type != "redis" {
        return Err("目标连接不是 Redis 实例。".into());
    }
    let r = rec.clone();
    let cmd = command.to_string();
    with_network_stream(store, &rec, move |stream| async move {
        redis::execute_command(stream, &r, &password, db, &cmd).await
    })
    .await
}

fn load_conn_and_password(
    store: &Mutex<Store>,
    connection_id: &str,
) -> Result<(DbConnectionRecord, String), String> {
    let rec = {
        let s = store.lock().map_err(|e| e.to_string())?;
        s.db_connection_get(connection_id)?
    };
    if rec.db_type == "sqlite" || secrets::service().is_err() {
        return Ok((rec, String::new()));
    }
    let password = secrets::get_cached(&db_secret_key(&rec.id), Duration::from_secs(30))?
        .unwrap_or_default();
    Ok((rec, password))
}

pub(crate) async fn with_network_stream<T, F, Fut>(
    store: &Mutex<Store>,
    rec: &DbConnectionRecord,
    work: F,
) -> Result<T, String>
where
    F: FnOnce(Box<dyn AsyncSqlStream>) -> Fut + Send,
    Fut: std::future::Future<Output = Result<T, String>> + Send,
{
    if !rec.kube_service.trim().is_empty() {
        let ch = crate::infra_transport::InfraChannel::KubeService {
            kube_context: rec.kube_context.clone(),
            namespace: effective_kube_namespace(&rec.kube_namespace).to_owned(),
            service: rec.kube_service.clone(),
            port: effective_kube_port(rec.kube_port, rec.port),
        };
        return crate::infra_transport::with_tcp_stream(store, &ch, DB_OP_TIMEOUT, work).await;
    }
    if let Some(ssh_host_id) = rec.ssh_host_id {
        let (stream, _timing) = crate::ssh_tunnel::open_pooled_direct_tcpip_stream(
            store,
            ssh_host_id,
            &rec.host,
            rec.port,
        )
        .await?;
        tokio::time::timeout(DB_OP_TIMEOUT, work(stream))
            .await
            .map_err(|_| "数据库请求执行超时（20s）。".to_string())?
    } else {
        let addr = format!("{}:{}", rec.host, rec.port);
        let tcp = tokio::time::timeout(
            Duration::from_secs(10),
            tokio::net::TcpStream::connect(&addr),
        )
        .await
        .map_err(|_| format!("连接数据库 {addr} 超时（10s）。"))?
        .map_err(|e| format!("连接数据库 {addr} 失败：{e}"))?;
        let _ = tcp.set_nodelay(true);
        tokio::time::timeout(DB_OP_TIMEOUT, work(Box::new(tcp)))
            .await
            .map_err(|_| "数据库请求执行超时（20s）。".to_string())?
    }
}

// ── Tauri Commands ──────────────────────────────────────────────────────────

#[tauri::command(async)]
pub fn sql_connection_list(
    store: State<'_, Mutex<Store>>,
) -> Result<Vec<DbConnectionRecord>, String> {
    let s = store.lock().map_err(|e| e.to_string())?;
    s.db_connection_list()
}

fn db_default_port(db_type: &str) -> u16 {
    match db_type {
        "postgres" => 5432,
        "sqlite" => 0,
        "clickhouse" => 8123,
        "mongodb" => 27017,
        "redis" => 6379,
        _ => 3306,
    }
}

fn effective_kube_namespace(namespace: &str) -> &str {
    match namespace.trim() {
        "" => "default",
        value => value,
    }
}

fn effective_kube_port(kube_port: u16, db_port: u16) -> u16 {
    if kube_port == 0 {
        db_port
    } else {
        kube_port
    }
}

fn db_target_identity_matches(existing: &DbConnectionRecord, input: &DbConnectionInput) -> bool {
    let draft_type = input.db_type.trim().to_lowercase();
    let draft_host = if input.host.trim().is_empty() {
        "127.0.0.1"
    } else {
        input.host.trim()
    };
    let draft_port = if input.port > 0 {
        input.port
    } else {
        db_default_port(&draft_type)
    };
    existing.db_type.eq_ignore_ascii_case(&draft_type)
        && existing.host.trim() == draft_host
        && existing.port == draft_port
        && existing.username.trim() == input.username.trim()
        && existing.ssh_host_id == input.ssh_host_id
        && kube_target_matches(existing, input, draft_port)
}

fn kube_target_matches(
    existing: &DbConnectionRecord,
    input: &DbConnectionInput,
    draft_port: u16,
) -> bool {
    if existing.kube_context.trim() != input.kube_context.trim()
        || existing.kube_service.trim() != input.kube_service.trim()
    {
        return false;
    }
    // 仅在服务转发时比较实际命名空间和端口，显式填写默认值不应清除密码。
    input.kube_service.trim().is_empty()
        || (effective_kube_namespace(&existing.kube_namespace)
            == effective_kube_namespace(&input.kube_namespace)
            && effective_kube_port(existing.kube_port, existing.port)
                == effective_kube_port(input.kube_port, draft_port))
}

fn save_db_connection(
    store: &Store,
    input: &DbConnectionInput,
) -> Result<DbConnectionRecord, String> {
    crate::credentials::save(store, || {
        let existing = input
            .id
            .as_deref()
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .map(|id| store.db_connection_get(id))
            .transpose()?;
        let target_changed = existing
            .as_ref()
            .is_some_and(|old| !db_target_identity_matches(old, input));
        let saved = store.db_connection_save(input)?;
        let key = db_secret_key(&saved.id);
        let changes = match input.password.as_deref() {
            Some("") => vec![(key, None)],
            Some(password) => vec![(key, Some(password.to_owned()))],
            None if target_changed => vec![(key, None)],
            None => Vec::new(),
        };
        Ok((saved, changes))
    })
}

#[tauri::command(async)]
pub fn sql_connection_save(
    store: State<'_, Mutex<Store>>,
    input: DbConnectionInput,
) -> Result<DbConnectionRecord, String> {
    let rec = {
        let store = store.lock().map_err(|e| e.to_string())?;
        save_db_connection(&store, &input)?
    };
    pool::invalidate_connection(&rec.id);
    Ok(rec)
}

#[tauri::command(async)]
pub fn sql_connection_delete(
    store: State<'_, Mutex<Store>>,
    id: String,
) -> Result<bool, String> {
    let deleted = {
        let store = store.lock().map_err(|e| e.to_string())?;
        crate::credentials::save(&store, || {
            let deleted = store.db_connection_delete(&id)?;
            let changes = if deleted {
                vec![(db_secret_key(id.trim()), None)]
            } else {
                Vec::new()
            };
            Ok((deleted, changes))
        })?
    };
    pool::invalidate_connection(id.trim());
    Ok(deleted)
}

async fn run_test_connection(
    store: &Mutex<Store>,
    rec: &DbConnectionRecord,
    password: &str,
) -> Result<SqlTestResult, String> {
    let started = Instant::now();
    let version = match rec.db_type.as_str() {
        "sqlite" => {
            let path = rec.file_path.clone();
            tokio::task::spawn_blocking(move || sqlite::test_connection(&path))
                .await
                .map_err(|e| e.to_string())??
        }
        "postgres" => {
            let r = rec.clone();
            let pwd = password.to_string();
            with_network_stream(store, rec, move |stream| async move {
                postgres::test_connection(stream, &r, &pwd).await
            })
            .await?
        }
        "redis" => {
            let r = rec.clone();
            let pwd = password.to_string();
            with_network_stream(store, rec, move |stream| async move {
                redis::test_connection(stream, &r, &pwd).await
            })
            .await?
        }
        "clickhouse" => clickhouse::test_connection(store, rec, password).await?,
        "mongodb" => {
            let r = rec.clone();
            let pwd = password.to_string();
            with_network_stream(store, rec, move |stream| async move {
                mongodb::test_connection(stream, &r, &pwd).await
            })
            .await?
        }
        _ => {
            let r = rec.clone();
            let pwd = password.to_string();
            with_network_stream(store, rec, move |stream| async move {
                mysql::test_connection(stream, &r, &pwd).await
            })
            .await?
        }
    };
    Ok(SqlTestResult {
        ok: true,
        version: version.clone(),
        elapsed_ms: started.elapsed().as_millis() as u64,
        message: format!("连接成功：{version}"),
    })
}

#[tauri::command]
pub async fn sql_test_connection(
    store: State<'_, Mutex<Store>>,
    connection_id: String,
) -> Result<SqlTestResult, String> {
    let (rec, password) = load_conn_and_password(&store, &connection_id)?;
    run_test_connection(&store, &rec, &password).await
}

fn saved_draft_password(store: &Mutex<Store>, input: &DbConnectionInput) -> Result<String, String> {
    let Some(id) = input
        .id
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty())
    else {
        return Ok(String::new());
    };
    let store = store.lock().map_err(|e| e.to_string())?;
    let existing = store.db_connection_get(id)?;
    if existing.db_type == "sqlite"
        || !db_target_identity_matches(&existing, input)
        || secrets::service().is_err()
    {
        return Ok(String::new());
    }
    Ok(secrets::get_cached(&db_secret_key(id), Duration::from_secs(30))?.unwrap_or_default())
}

#[tauri::command]
pub async fn sql_test_connection_draft(
    store: State<'_, Mutex<Store>>,
    input: DbConnectionInput,
) -> Result<SqlTestResult, String> {
    let db_type = input.db_type.trim().to_lowercase();
    let default_port = db_default_port(&db_type);
    let password = match input.password.as_deref() {
        Some(value) => value.to_owned(),
        None => saved_draft_password(&store, &input)?,
    };
    let rec = DbConnectionRecord {
        id: input.id.unwrap_or_else(|| "draft".into()),
        name: input.name,
        db_type,
        host: if input.host.trim().is_empty() {
            "127.0.0.1".into()
        } else {
            input.host.trim().into()
        },
        port: if input.port > 0 { input.port } else { default_port },
        username: input.username,
        database_name: input.database_name,
        file_path: input.file_path,
        ssl_mode: if input.ssl_mode.trim().is_empty() {
            "prefer".into()
        } else {
            input.ssl_mode
        },
        ssh_host_id: input.ssh_host_id,
        options_json: if input.options_json.trim().is_empty() {
            "{}".into()
        } else {
            input.options_json
        },
        created_at: String::new(),
        updated_at: String::new(),
        env_tag: input.env_tag,
        read_only: input.read_only,
        kube_context: input.kube_context,
        kube_namespace: input.kube_namespace,
        kube_service: input.kube_service,
        kube_port: input.kube_port,
    };
    run_test_connection(&store, &rec, &password).await
}

#[tauri::command]
pub async fn sql_list_databases(
    store: State<'_, Mutex<Store>>,
    connection_id: String,
) -> Result<Vec<String>, String> {
    let (rec, password) = load_conn_and_password(&store, &connection_id)?;
    match rec.db_type.as_str() {
        "sqlite" => Ok(vec!["main".into()]),
        "clickhouse" => clickhouse::list_databases(&store, &rec, &password).await,
        "mongodb" => {
            let r = rec.clone();
            with_network_stream(&store, &rec, move |stream| async move {
                mongodb::list_databases(stream, &r, &password).await
            })
            .await
        }
        "postgres" => {
            let r = rec.clone();
            with_network_stream(&store, &rec, move |stream| async move {
                postgres::list_databases(stream, &r, &password).await
            })
            .await
        }
        _ => {
            let r = rec.clone();
            with_network_stream(&store, &rec, move |stream| async move {
                mysql::list_databases(stream, &r, &password).await
            })
            .await
        }
    }
}

#[tauri::command]
pub async fn sql_list_tables(
    store: State<'_, Mutex<Store>>,
    connection_id: String,
    database: Option<String>,
) -> Result<Vec<String>, String> {
    let (mut rec, password) = load_conn_and_password(&store, &connection_id)?;
    if let Some(db) = database.filter(|s| !s.trim().is_empty()) {
        rec.database_name = db;
    }
    match rec.db_type.as_str() {
        "sqlite" => {
            let path = rec.file_path.clone();
            tokio::task::spawn_blocking(move || sqlite::list_tables(&path))
                .await
                .map_err(|e| e.to_string())?
        }
        "clickhouse" => clickhouse::list_tables(&store, &rec, &password).await,
        "mongodb" => {
            let r = rec.clone();
            with_network_stream(&store, &rec, move |stream| async move {
                mongodb::list_collections(stream, &r, &password).await
            })
            .await
        }
        "postgres" => {
            let r = rec.clone();
            with_network_stream(&store, &rec, move |stream| async move {
                postgres::list_tables(stream, &r, &password).await
            })
            .await
        }
        _ => {
            let r = rec.clone();
            with_network_stream(&store, &rec, move |stream| async move {
                mysql::list_tables(stream, &r, &password).await
            })
            .await
        }
    }
}

#[tauri::command]
pub async fn sql_describe_table(
    store: State<'_, Mutex<Store>>,
    connection_id: String,
    table: String,
    database: Option<String>,
) -> Result<Vec<SqlTableColumn>, String> {
    let (mut rec, password) = load_conn_and_password(&store, &connection_id)?;
    if let Some(db) = database.filter(|s| !s.trim().is_empty()) {
        rec.database_name = db;
    }
    let clean_table = validate_sql_identifier(&table)?.to_string();
    match rec.db_type.as_str() {
        "sqlite" => {
            let path = rec.file_path.clone();
            tokio::task::spawn_blocking(move || sqlite::describe_table(&path, &clean_table))
                .await
                .map_err(|e| e.to_string())?
        }
        "clickhouse" => clickhouse::describe_table(&store, &rec, &password, &clean_table).await,
        "mongodb" => {
            let r = rec.clone();
            with_network_stream(&store, &rec, move |stream| async move {
                mongodb::describe_collection_schema(stream, &r, &password, &clean_table).await
            })
            .await
        }
        "postgres" => {
            let r = rec.clone();
            with_network_stream(&store, &rec, move |stream| async move {
                postgres::describe_table(stream, &r, &password, &clean_table).await
            })
            .await
        }
        _ => {
            let r = rec.clone();
            with_network_stream(&store, &rec, move |stream| async move {
                mysql::describe_table(stream, &r, &password, &clean_table).await
            })
            .await
        }
    }
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn sql_read_table(
    store: State<'_, Mutex<Store>>,
    connection_id: String,
    table: String,
    database: Option<String>,
    limit: Option<u64>,
    offset: Option<u64>,
    order_by: Option<String>,
    order_desc: Option<bool>,
) -> Result<SqlTablePage, String> {
    let (mut rec, password) = load_conn_and_password(&store, &connection_id)?;
    if let Some(db) = database.filter(|s| !s.trim().is_empty()) {
        rec.database_name = db;
    }
    let clean_table = validate_sql_identifier(&table)?.to_string();
    let lim = limit.unwrap_or(100).clamp(1, 500);
    let off = offset.unwrap_or(0);
    let clean_order = match order_by.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(col) => Some(validate_sql_identifier(col)?.to_string()),
        None => None,
    };
    let desc = order_desc.unwrap_or(false);
    match rec.db_type.as_str() {
        "sqlite" => {
            let path = rec.file_path.clone();
            tokio::task::spawn_blocking(move || {
                sqlite::read_table(&path, &clean_table, lim, off, clean_order.as_deref(), desc)
            })
            .await
            .map_err(|e| e.to_string())?
        }
        "clickhouse" => {
            clickhouse::read_table(
                &store,
                &rec,
                &password,
                &clean_table,
                lim,
                off,
                clean_order.as_deref(),
                desc,
            )
            .await
        }
        "postgres" => {
            let r = rec.clone();
            with_network_stream(&store, &rec, move |stream| async move {
                postgres::read_table(stream, &r, &password, &clean_table, lim, off, clean_order.as_deref(), desc).await
            })
            .await
        }
        _ => {
            let r = rec.clone();
            with_network_stream(&store, &rec, move |stream| async move {
                mysql::read_table(stream, &r, &password, &clean_table, lim, off, clean_order.as_deref(), desc).await
            })
            .await
        }
    }
}

#[tauri::command]
pub async fn sql_execute_query(
    store: State<'_, Mutex<Store>>,
    connection_id: String,
    sql: String,
    database: Option<String>,
) -> Result<SqlQueryResult, String> {
    if sql.trim().is_empty() {
        return Err("SQL 语句不能为空。".into());
    }
    if sql.len() > 256 * 1024 {
        return Err("单次 SQL 语句不得超过 256 KiB。".into());
    }
    let (mut rec, password) = load_conn_and_password(&store, &connection_id)?;
    if let Some(db) = database.filter(|s| !s.trim().is_empty()) {
        rec.database_name = db;
    }
    match rec.db_type.as_str() {
        "sqlite" => {
            let path = rec.file_path.clone();
            tokio::task::spawn_blocking(move || sqlite::execute_query(&path, &sql))
                .await
                .map_err(|e| e.to_string())?
        }
        "clickhouse" => clickhouse::execute_query(&store, &rec, &password, &sql).await,
        "postgres" => {
            let r = rec.clone();
            with_network_stream(&store, &rec, move |stream| async move {
                postgres::execute_query(stream, &r, &password, &sql).await
            })
            .await
        }
        _ => {
            let r = rec.clone();
            with_network_stream(&store, &rec, move |stream| async move {
                mysql::execute_query(stream, &r, &password, &sql).await
            })
            .await
        }
    }
}

#[tauri::command]
pub async fn sql_insert_row(
    store: State<'_, Mutex<Store>>,
    connection_id: String,
    table: String,
    database: Option<String>,
    values: BTreeMap<String, Option<String>>,
) -> Result<SqlQueryResult, String> {
    if values.is_empty() {
        return Err("插入行至少需要一个字段值。".into());
    }
    let (mut rec, password) = load_conn_and_password(&store, &connection_id)?;
    if let Some(db) = database.filter(|s| !s.trim().is_empty()) {
        rec.database_name = db;
    }
    let clean_table = validate_sql_identifier(&table)?.to_string();
    match rec.db_type.as_str() {
        "sqlite" => {
            let path = rec.file_path.clone();
            tokio::task::spawn_blocking(move || sqlite::insert_row(&path, &clean_table, &values))
                .await
                .map_err(|e| e.to_string())?
        }
        "postgres" => {
            let cols: Result<Vec<String>, String> =
                values.keys().map(|k| quote_pg_ident(k)).collect();
            let vals: Vec<String> = values.values().map(quote_sql_literal).collect();
            let sql = format!(
                "INSERT INTO {} ({}) VALUES ({})",
                quote_pg_table_ref(&clean_table)?,
                cols?.join(", "),
                vals.join(", ")
            );
            let r = rec.clone();
            with_network_stream(&store, &rec, move |stream| async move {
                postgres::execute_query(stream, &r, &password, &sql).await
            })
            .await
        }
        _ => {
            let cols: Result<Vec<String>, String> =
                values.keys().map(|k| quote_mysql_ident(k)).collect();
            let vals: Vec<String> = values.values().map(quote_mysql_literal).collect();
            let sql = format!(
                "INSERT INTO {} ({}) VALUES ({})",
                quote_mysql_ident(&clean_table)?,
                cols?.join(", "),
                vals.join(", ")
            );
            let r = rec.clone();
            with_network_stream(&store, &rec, move |stream| async move {
                mysql::execute_query(stream, &r, &password, &sql).await
            })
            .await
        }
    }
}

#[tauri::command]
pub async fn sql_update_row(
    store: State<'_, Mutex<Store>>,
    connection_id: String,
    table: String,
    database: Option<String>,
    pk_values: BTreeMap<String, Option<String>>,
    updates: BTreeMap<String, Option<String>>,
) -> Result<SqlQueryResult, String> {
    if pk_values.is_empty() {
        return Err("更新行必须指定主键或唯一定位条件。".into());
    }
    if updates.is_empty() {
        return Err("未提供需要更新的字段。".into());
    }
    let (mut rec, password) = load_conn_and_password(&store, &connection_id)?;
    if let Some(db) = database.filter(|s| !s.trim().is_empty()) {
        rec.database_name = db;
    }
    let clean_table = validate_sql_identifier(&table)?.to_string();
    match rec.db_type.as_str() {
        "sqlite" => {
            let path = rec.file_path.clone();
            tokio::task::spawn_blocking(move || {
                sqlite::update_row(&path, &clean_table, &pk_values, &updates)
            })
            .await
            .map_err(|e| e.to_string())?
        }
        "postgres" => {
            let mut set_parts = Vec::with_capacity(updates.len());
            for (k, v) in &updates {
                set_parts.push(format!("{} = {}", quote_pg_ident(k)?, quote_sql_literal(v)));
            }
            let mut where_parts = Vec::with_capacity(pk_values.len());
            for (k, v) in &pk_values {
                let col = quote_pg_ident(k)?;
                match v {
                    None => where_parts.push(format!("{col} IS NULL")),
                    Some(_) => where_parts.push(format!("{col} = {}", quote_sql_literal(v))),
                }
            }
            let sql = format!(
                "UPDATE {} SET {} WHERE {}",
                quote_pg_table_ref(&clean_table)?,
                set_parts.join(", "),
                where_parts.join(" AND ")
            );
            let r = rec.clone();
            with_network_stream(&store, &rec, move |stream| async move {
                postgres::execute_query(stream, &r, &password, &sql).await
            })
            .await
        }
        _ => {
            let mut set_parts = Vec::with_capacity(updates.len());
            for (k, v) in &updates {
                set_parts.push(format!("{} = {}", quote_mysql_ident(k)?, quote_mysql_literal(v)));
            }
            let mut where_parts = Vec::with_capacity(pk_values.len());
            for (k, v) in &pk_values {
                let col = quote_mysql_ident(k)?;
                match v {
                    None => where_parts.push(format!("{col} IS NULL")),
                    Some(_) => where_parts.push(format!("{col} = {}", quote_mysql_literal(v))),
                }
            }
            let sql = format!(
                "UPDATE {} SET {} WHERE {} LIMIT 1",
                quote_mysql_ident(&clean_table)?,
                set_parts.join(", "),
                where_parts.join(" AND ")
            );
            let r = rec.clone();
            with_network_stream(&store, &rec, move |stream| async move {
                mysql::execute_query(stream, &r, &password, &sql).await
            })
            .await
        }
    }
}

#[tauri::command]
pub async fn sql_delete_row(
    store: State<'_, Mutex<Store>>,
    connection_id: String,
    table: String,
    database: Option<String>,
    pk_values: BTreeMap<String, Option<String>>,
) -> Result<SqlQueryResult, String> {
    if pk_values.is_empty() {
        return Err("删除行必须指定主键或唯一定位条件。".into());
    }
    let (mut rec, password) = load_conn_and_password(&store, &connection_id)?;
    if let Some(db) = database.filter(|s| !s.trim().is_empty()) {
        rec.database_name = db;
    }
    let clean_table = validate_sql_identifier(&table)?.to_string();
    match rec.db_type.as_str() {
        "sqlite" => {
            let path = rec.file_path.clone();
            tokio::task::spawn_blocking(move || sqlite::delete_row(&path, &clean_table, &pk_values))
                .await
                .map_err(|e| e.to_string())?
        }
        "postgres" => {
            let mut where_parts = Vec::with_capacity(pk_values.len());
            for (k, v) in &pk_values {
                let col = quote_pg_ident(k)?;
                match v {
                    None => where_parts.push(format!("{col} IS NULL")),
                    Some(_) => where_parts.push(format!("{col} = {}", quote_sql_literal(v))),
                }
            }
            let sql = format!(
                "DELETE FROM {} WHERE {}",
                quote_pg_table_ref(&clean_table)?,
                where_parts.join(" AND ")
            );
            let r = rec.clone();
            with_network_stream(&store, &rec, move |stream| async move {
                postgres::execute_query(stream, &r, &password, &sql).await
            })
            .await
        }
        _ => {
            let mut where_parts = Vec::with_capacity(pk_values.len());
            for (k, v) in &pk_values {
                let col = quote_mysql_ident(k)?;
                match v {
                    None => where_parts.push(format!("{col} IS NULL")),
                    Some(_) => where_parts.push(format!("{col} = {}", quote_mysql_literal(v))),
                }
            }
            let sql = format!(
                "DELETE FROM {} WHERE {} LIMIT 1",
                quote_mysql_ident(&clean_table)?,
                where_parts.join(" AND ")
            );
            let r = rec.clone();
            with_network_stream(&store, &rec, move |stream| async move {
                mysql::execute_query(stream, &r, &password, &sql).await
            })
            .await
        }
    }
}

// ── Redis Commands (Direct TCP / TLS / Multi-hop SSH Tunnel) ────────────────

#[tauri::command]
pub async fn redis_list_databases(
    store: State<'_, Mutex<Store>>,
    connection_id: String,
) -> Result<Vec<redis::RedisDbInfo>, String> {
    let (rec, password) = load_conn_and_password(&store, &connection_id)?;
    let r = rec.clone();
    with_network_stream(&store, &rec, move |stream| async move {
        redis::list_databases(stream, &r, &password).await
    })
    .await
}

#[tauri::command]
pub async fn redis_scan_keys(
    store: State<'_, Mutex<Store>>,
    connection_id: String,
    db: u16,
    cursor: Option<String>,
    pattern: Option<String>,
    count: Option<u32>,
) -> Result<redis::RedisScanPage, String> {
    let (rec, password) = load_conn_and_password(&store, &connection_id)?;
    let r = rec.clone();
    let cur = cursor.unwrap_or_else(|| "0".into());
    let pat = pattern.unwrap_or_else(|| "*".into());
    let lim = count.unwrap_or(100);
    with_network_stream(&store, &rec, move |stream| async move {
        redis::scan_keys(stream, &r, &password, db, &cur, &pat, lim).await
    })
    .await
}

#[tauri::command]
pub async fn redis_get_key(
    store: State<'_, Mutex<Store>>,
    connection_id: String,
    db: u16,
    key: String,
) -> Result<redis::RedisKeyDetail, String> {
    let (rec, password) = load_conn_and_password(&store, &connection_id)?;
    let r = rec.clone();
    with_network_stream(&store, &rec, move |stream| async move {
        redis::get_key(stream, &r, &password, db, &key).await
    })
    .await
}

#[tauri::command]
pub async fn redis_set_key(
    store: State<'_, Mutex<Store>>,
    connection_id: String,
    db: u16,
    input: redis::RedisMutationInput,
) -> Result<String, String> {
    let (rec, password) = load_conn_and_password(&store, &connection_id)?;
    let r = rec.clone();
    with_network_stream(&store, &rec, move |stream| async move {
        redis::set_key(stream, &r, &password, db, &input).await
    })
    .await
}

#[tauri::command]
pub async fn redis_delete_key(
    store: State<'_, Mutex<Store>>,
    connection_id: String,
    db: u16,
    key: String,
) -> Result<u64, String> {
    let (rec, password) = load_conn_and_password(&store, &connection_id)?;
    let r = rec.clone();
    with_network_stream(&store, &rec, move |stream| async move {
        redis::delete_key(stream, &r, &password, db, &key).await
    })
    .await
}

#[tauri::command]
pub async fn redis_set_ttl(
    store: State<'_, Mutex<Store>>,
    connection_id: String,
    db: u16,
    key: String,
    ttl_secs: i64,
) -> Result<bool, String> {
    let (rec, password) = load_conn_and_password(&store, &connection_id)?;
    let r = rec.clone();
    with_network_stream(&store, &rec, move |stream| async move {
        redis::set_ttl(stream, &r, &password, db, &key, ttl_secs).await
    })
    .await
}

#[tauri::command]
pub async fn redis_execute_command(
    store: State<'_, Mutex<Store>>,
    connection_id: String,
    db: u16,
    command: String,
) -> Result<redis::RedisCommandResult, String> {
    let (rec, password) = load_conn_and_password(&store, &connection_id)?;
    let r = rec.clone();
    with_network_stream(&store, &rec, move |stream| async move {
        redis::execute_command(stream, &r, &password, db, &command).await
    })
    .await
}

// ── MongoDB Commands (Pure-Rust OP_MSG / BSON / SCRAM-SHA-256) ──────────────

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn mongo_find(
    store: State<'_, Mutex<Store>>,
    connection_id: String,
    collection: String,
    database: Option<String>,
    filter: Option<serde_json::Value>,
    sort: Option<serde_json::Value>,
    limit: Option<u64>,
    skip: Option<u64>,
) -> Result<mongodb::MongoFindResult, String> {
    let (mut rec, password) = load_conn_and_password(&store, &connection_id)?;
    if let Some(db) = database.filter(|s| !s.trim().is_empty()) {
        rec.database_name = db;
    }
    let clean_coll = validate_sql_identifier(&collection)?.to_string();
    let flt = filter.unwrap_or_else(|| serde_json::json!({}));
    let lim = limit.unwrap_or(50).clamp(1, 200);
    let skp = skip.unwrap_or(0);
    let r = rec.clone();
    with_network_stream(&store, &rec, move |stream| async move {
        mongodb::find_documents(stream, &r, &password, &clean_coll, flt, sort, lim, skp).await
    })
    .await
}

#[tauri::command]
pub async fn mongo_insert_document(
    store: State<'_, Mutex<Store>>,
    connection_id: String,
    collection: String,
    database: Option<String>,
    document: serde_json::Value,
) -> Result<mongodb::MongoCommandResult, String> {
    let (mut rec, password) = load_conn_and_password(&store, &connection_id)?;
    if readonly_guard::parse_db_meta(&rec.options_json).read_only {
        return Err("当前 MongoDB 连接已开启只读安全锁（RO），已拦截文档写入。".into());
    }
    if let Some(db) = database.filter(|s| !s.trim().is_empty()) {
        rec.database_name = db;
    }
    let clean_coll = validate_sql_identifier(&collection)?.to_string();
    let r = rec.clone();
    with_network_stream(&store, &rec, move |stream| async move {
        mongodb::insert_document(stream, &r, &password, &clean_coll, document).await
    })
    .await
}

#[tauri::command]
pub async fn mongo_update_document(
    store: State<'_, Mutex<Store>>,
    connection_id: String,
    collection: String,
    database: Option<String>,
    filter: serde_json::Value,
    update: serde_json::Value,
) -> Result<mongodb::MongoCommandResult, String> {
    let (mut rec, password) = load_conn_and_password(&store, &connection_id)?;
    if readonly_guard::parse_db_meta(&rec.options_json).read_only {
        return Err("当前 MongoDB 连接已开启只读安全锁（RO），已拦截文档更新。".into());
    }
    if let Some(db) = database.filter(|s| !s.trim().is_empty()) {
        rec.database_name = db;
    }
    let clean_coll = validate_sql_identifier(&collection)?.to_string();
    let r = rec.clone();
    with_network_stream(&store, &rec, move |stream| async move {
        mongodb::update_document(stream, &r, &password, &clean_coll, filter, update).await
    })
    .await
}

#[tauri::command]
pub async fn mongo_delete_document(
    store: State<'_, Mutex<Store>>,
    connection_id: String,
    collection: String,
    database: Option<String>,
    filter: serde_json::Value,
) -> Result<mongodb::MongoCommandResult, String> {
    let (mut rec, password) = load_conn_and_password(&store, &connection_id)?;
    if readonly_guard::parse_db_meta(&rec.options_json).read_only {
        return Err("当前 MongoDB 连接已开启只读安全锁（RO），已拦截文档删除。".into());
    }
    if let Some(db) = database.filter(|s| !s.trim().is_empty()) {
        rec.database_name = db;
    }
    let clean_coll = validate_sql_identifier(&collection)?.to_string();
    let r = rec.clone();
    with_network_stream(&store, &rec, move |stream| async move {
        mongodb::delete_document(stream, &r, &password, &clean_coll, filter).await
    })
    .await
}

#[tauri::command]
pub async fn mongo_run_command(
    store: State<'_, Mutex<Store>>,
    connection_id: String,
    database: Option<String>,
    command: serde_json::Value,
) -> Result<mongodb::MongoCommandResult, String> {
    let (mut rec, password) = load_conn_and_password(&store, &connection_id)?;
    if readonly_guard::parse_db_meta(&rec.options_json).read_only {
        mongodb::validate_readonly_mongo_command(&command)?;
    }
    if let Some(db) = database.filter(|s| !s.trim().is_empty()) {
        rec.database_name = db;
    }
    let r = rec.clone();
    with_network_stream(&store, &rec, move |stream| async move {
        mongodb::run_command(stream, &r, &password, command).await
    })
    .await
}

/// Built-in AI Agent read-only Database & Redis tool entrypoint enforcing
/// per-connection `mcpAccess` rules, strict read-only SQL/Redis guards,
/// sensitive-column masking, and 32 KiB output bounding.
#[tauri::command]
pub async fn agent_db_tool_call(
    store: State<'_, Mutex<Store>>,
    tool_name: String,
    args_json: String,
) -> Result<String, String> {
    let args: serde_json::Value = serde_json::from_str(&args_json)
        .unwrap_or_else(|_| serde_json::Value::Object(serde_json::Map::new()));
    let str_param = |k: &str| -> Result<String, String> {
        args.get(k)
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .ok_or_else(|| format!("缺少必需参数 {k}"))
    };
    let ensure_allowed = |conn_id: &str| -> Result<(), String> {
        let s = store.lock().map_err(|e| e.to_string())?;
        let rec = s.db_connection_get(conn_id)?;
        let meta = readonly_guard::parse_db_meta(&rec.options_json);
        if meta.mcp_access == "disabled" {
            return Err(format!("数据库连接「{}」已禁止 AI / MCP 访问。", rec.name));
        }
        Ok(())
    };

    let val: serde_json::Value = match tool_name.trim() {
        "list_connections" => {
            let s = store.lock().map_err(|e| e.to_string())?;
            let list: Vec<serde_json::Value> = s
                .db_connection_list()?
                .into_iter()
                .filter_map(|rec| {
                    let meta = readonly_guard::parse_db_meta(&rec.options_json);
                    if meta.mcp_access == "disabled" {
                        return None;
                    }
                    let env = crate::mcp::db::resolve_effective_db_env(&s, &rec);
                    Some(serde_json::json!({
                        "id": rec.id,
                        "name": rec.name,
                        "dbType": rec.db_type,
                        "host": if rec.db_type == "sqlite" { "<local-sqlite>" } else { &rec.host },
                        "port": rec.port,
                        "databaseName": rec.database_name,
                        "env": env,
                        "readOnly": meta.read_only,
                    }))
                })
                .collect();
            serde_json::json!({ "connections": list })
        }
        "list_databases" => {
            let conn_id = str_param("connection_id")?;
            ensure_allowed(&conn_id)?;
            let dbs = list_databases_from_store(&store, &conn_id).await?;
            serde_json::json!({ "connectionId": conn_id, "databases": dbs })
        }
        "list_tables" => {
            let conn_id = str_param("connection_id")?;
            ensure_allowed(&conn_id)?;
            let db = args.get("database").and_then(serde_json::Value::as_str).map(str::to_string);
            let tables = list_tables_from_store(&store, &conn_id, db.clone()).await?;
            serde_json::json!({ "connectionId": conn_id, "database": db, "tables": tables })
        }
        "describe_table" => {
            let conn_id = str_param("connection_id")?;
            let table = str_param("table")?;
            ensure_allowed(&conn_id)?;
            let db = args.get("database").and_then(serde_json::Value::as_str).map(str::to_string);
            let cols = describe_table_from_store(&store, &conn_id, &table, db.clone()).await?;
            serde_json::json!({ "connectionId": conn_id, "database": db, "table": table, "columns": cols })
        }
        "query" => {
            let conn_id = str_param("connection_id")?;
            let sql = str_param("sql")?;
            ensure_allowed(&conn_id)?;
            let db = args.get("database").and_then(serde_json::Value::as_str).map(str::to_string);
            let max_rows = args.get("max_rows").and_then(serde_json::Value::as_u64).unwrap_or(100).clamp(1, 500) as usize;
            let res = execute_readonly_query_from_store(&store, &conn_id, &sql, db.clone(), max_rows).await?;
            serde_json::json!({
                "connectionId": conn_id,
                "database": db,
                "columns": res.columns,
                "rows": res.rows,
                "rowCount": res.rows.len(),
                "truncated": res.truncated,
                "elapsedMs": res.elapsed_ms,
                "message": res.message,
            })
        }
        "redis_databases" => {
            let conn_id = str_param("connection_id")?;
            ensure_allowed(&conn_id)?;
            let dbs = redis_list_databases_from_store(&store, &conn_id).await?;
            serde_json::json!({ "connectionId": conn_id, "databases": dbs })
        }
        "redis_scan" => {
            let conn_id = str_param("connection_id")?;
            ensure_allowed(&conn_id)?;
            let db = args.get("db").and_then(serde_json::Value::as_u64).unwrap_or(0).min(64) as u16;
            let cursor = args.get("cursor").and_then(serde_json::Value::as_str).unwrap_or("0");
            let pattern = args.get("pattern").and_then(serde_json::Value::as_str).unwrap_or("*");
            let count = args.get("count").and_then(serde_json::Value::as_u64).unwrap_or(50).clamp(1, 200) as u32;
            let page = redis_scan_keys_from_store(&store, &conn_id, db, cursor, pattern, count).await?;
            serde_json::json!({ "connectionId": conn_id, "db": db, "nextCursor": page.cursor, "keys": page.keys })
        }
        "redis_get" => {
            let conn_id = str_param("connection_id")?;
            let key = str_param("key")?;
            ensure_allowed(&conn_id)?;
            let db = args.get("db").and_then(serde_json::Value::as_u64).unwrap_or(0).min(64) as u16;
            let detail = redis_get_key_from_store(&store, &conn_id, db, &key).await?;
            serde_json::json!({ "connectionId": conn_id, "db": db, "detail": detail })
        }
        "redis_query" => {
            let conn_id = str_param("connection_id")?;
            let command = str_param("command")?;
            ensure_allowed(&conn_id)?;
            let db = args.get("db").and_then(serde_json::Value::as_u64).unwrap_or(0).min(64) as u16;
            let res = redis_execute_readonly_command_from_store(&store, &conn_id, db, &command).await?;
            serde_json::json!({ "connectionId": conn_id, "db": db, "output": res.output, "elapsedMs": res.elapsed_ms })
        }
        other => return Err(format!("未知的数据库 Agent 工具：{other}")),
    };
    let text = serde_json::to_string_pretty(&val).unwrap_or_else(|_| "{}".into());
    Ok(crate::mcp::tools::redact_and_cap(&text, 32 * 1024))
}

// ── DBA Diagnostics & Saved Queries ─────────────────────────────────────────

#[tauri::command]
pub async fn sql_table_ddl(
    store: State<'_, Mutex<Store>>,
    connection_id: String,
    table: String,
    database: Option<String>,
) -> Result<dba::SqlTableDdlInfo, String> {
    dba::get_table_ddl_and_indexes(&store, &connection_id, &table, database).await
}

#[tauri::command]
pub async fn sql_explain_query(
    store: State<'_, Mutex<Store>>,
    connection_id: String,
    sql: String,
    database: Option<String>,
    analyze: Option<bool>,
    allow_write: Option<bool>,
) -> Result<SqlQueryResult, String> {
    dba::explain_sql(
        &store,
        &connection_id,
        &sql,
        database,
        analyze.unwrap_or(false),
        allow_write.unwrap_or(false),
    )
    .await
}

#[tauri::command]
pub async fn sql_dba_inspect(
    store: State<'_, Mutex<Store>>,
    connection_id: String,
    section: String,
    database: Option<String>,
) -> Result<dba::DbaInspectResult, String> {
    dba::inspect_dba(&store, &connection_id, &section, database).await
}

#[tauri::command]
pub async fn sql_kill_session(
    store: State<'_, Mutex<Store>>,
    connection_id: String,
    pid: u64,
    confirm: bool,
) -> Result<String, String> {
    dba::kill_session(&store, &connection_id, pid, confirm).await
}

#[tauri::command]
pub fn sql_saved_query_list(
    store: State<'_, Mutex<Store>>,
    connection_id: Option<String>,
) -> Result<Vec<crate::store::SqlSavedQuery>, String> {
    let s = store.lock().map_err(|e| e.to_string())?;
    s.sql_saved_query_list(connection_id.as_deref())
}

#[tauri::command]
pub fn sql_saved_query_save(
    store: State<'_, Mutex<Store>>,
    input: crate::store::SqlSavedQueryInput,
) -> Result<crate::store::SqlSavedQuery, String> {
    let s = store.lock().map_err(|e| e.to_string())?;
    s.sql_saved_query_save(&input)
}

#[tauri::command]
pub fn sql_saved_query_delete(
    store: State<'_, Mutex<Store>>,
    id: String,
) -> Result<bool, String> {
    let s = store.lock().map_err(|e| e.to_string())?;
    s.sql_saved_query_delete(&id)
}
