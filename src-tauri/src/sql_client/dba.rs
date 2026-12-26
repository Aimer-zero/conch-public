//! DBA diagnostics, schema DDL/index/FK inspection, EXPLAIN plans,
//! Redis INFO/SLOWLOG/BigKey inspection, and strict production/read-only write guards.

use super::{
    load_conn_and_password_async, pool, quote_mysql_ident, quote_pg_ident, quote_pg_table_ref,
    redis, split_pg_schema_table, sqlite, validate_sql_identifier, with_network_stream,
    SqlQueryResult,
};
use crate::store::{DbConnectionRecord, Store};
use serde::{Deserialize, Serialize};
use std::{sync::Mutex, time::Instant};

pub use super::dba_guard::*;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SqlTableIndex {
    pub name: String,
    pub columns: String,
    pub unique: bool,
    pub index_type: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SqlForeignKey {
    pub name: String,
    pub column: String,
    pub ref_table: String,
    pub ref_column: String,
    pub on_delete: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SqlTableDdlInfo {
    pub table: String,
    pub ddl: String,
    pub indexes: Vec<SqlTableIndex>,
    pub foreign_keys: Vec<SqlForeignKey>,
    pub elapsed_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DbaMetricItem {
    pub label: String,
    pub value: String,
    pub status: String, // "ok" | "warn" | "danger" | "neutral"
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DbaInspectResult {
    pub section: String,
    pub db_type: String,
    pub summary: String,
    pub metrics: Vec<DbaMetricItem>,
    pub columns: Vec<String>,
    pub rows: Vec<Vec<Option<String>>>,
    pub elapsed_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub details: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timing: Option<super::SqlTiming>,
}

pub(super) async fn run_sql_raw(
    store: &Mutex<Store>,
    rec: &DbConnectionRecord,
    password: &str,
    sql: &str,
) -> Result<SqlQueryResult, String> {
    match rec.db_type.as_str() {
        "sqlite" => {
            let path = rec.file_path.clone();
            let q = sql.to_string();
            tokio::task::spawn_blocking(move || sqlite::execute_query(&path, &q))
                .await
                .map_err(|e| e.to_string())?
        }
        "clickhouse" => super::clickhouse::execute_query(store, rec, password, sql).await,
        "postgres" => pool::execute_pg_pooled(store, rec, password, sql).await,
        _ => pool::execute_mysql_pooled(store, rec, password, sql).await,
    }
}

pub async fn get_table_ddl_and_indexes(
    store: &Mutex<Store>,
    connection_id: &str,
    table: &str,
    database: Option<String>,
) -> Result<SqlTableDdlInfo, String> {
    let started = Instant::now();
    let (mut rec, password) = load_conn_and_password_async(store, connection_id).await?;
    if let Some(db) = database.filter(|s| !s.trim().is_empty()) {
        rec.database_name = db;
    }
    let clean_table = validate_sql_identifier(table)?.to_string();

    match rec.db_type.as_str() {
        "sqlite" => {
            let path = rec.file_path.clone();
            let tbl = clean_table.clone();
            tokio::task::spawn_blocking(move || -> Result<SqlTableDdlInfo, String> {
                let escaped = tbl.replace('\'', "''");
                let ddl_res = sqlite::execute_query(
                    &path,
                    &format!("SELECT sql FROM sqlite_master WHERE name = '{escaped}' LIMIT 1"),
                )?;
                let ddl = ddl_res
                    .rows
                    .first()
                    .and_then(|r| r.first())
                    .and_then(|v| v.clone())
                    .unwrap_or_default();

                let qtbl = quote_pg_ident(&tbl)?;
                let idx_list =
                    sqlite::execute_query(&path, &format!("PRAGMA index_list({qtbl})"))?;
                let mut indexes = Vec::new();
                for row in &idx_list.rows {
                    let name = row.get(1).and_then(|v| v.clone()).unwrap_or_default();
                    if name.is_empty() {
                        continue;
                    }
                    let unique = row.get(2).and_then(|v| v.as_deref()) == Some("1");
                    let origin = row.get(3).and_then(|v| v.clone()).unwrap_or_default();
                    let qidx = quote_pg_ident(&name)?;
                    let info = sqlite::execute_query(&path, &format!("PRAGMA index_info({qidx})"))
                        .unwrap_or(SqlQueryResult {
                            columns: vec![],
                            rows: vec![],
                            affected_rows: 0,
                            elapsed_ms: 0,
                            truncated: false,
                            message: String::new(),
                            timing: None,
                        });
                    let cols = info
                        .rows
                        .iter()
                        .filter_map(|r| r.get(2).and_then(|v| v.clone()))
                        .collect::<Vec<_>>()
                        .join(", ");
                    indexes.push(SqlTableIndex {
                        name,
                        columns: cols,
                        unique,
                        index_type: if origin.is_empty() {
                            "BTREE".into()
                        } else {
                            origin
                        },
                    });
                }

                let fk_res =
                    sqlite::execute_query(&path, &format!("PRAGMA foreign_key_list({qtbl})"))?;
                let foreign_keys = fk_res
                    .rows
                    .iter()
                    .map(|r| SqlForeignKey {
                        name: format!("fk_{}", r.first().and_then(|v| v.as_deref()).unwrap_or("0")),
                        ref_table: r.get(2).and_then(|v| v.clone()).unwrap_or_default(),
                        column: r.get(3).and_then(|v| v.clone()).unwrap_or_default(),
                        ref_column: r.get(4).and_then(|v| v.clone()).unwrap_or_default(),
                        on_delete: r.get(6).and_then(|v| v.clone()).unwrap_or_default(),
                    })
                    .collect();

                Ok(SqlTableDdlInfo {
                    table: tbl,
                    ddl,
                    indexes,
                    foreign_keys,
                    elapsed_ms: started.elapsed().as_millis() as u64,
                })
            })
            .await
            .map_err(|e| e.to_string())?
        }
        "mysql" => {
            let qtbl = quote_mysql_ident(&clean_table)?;
            let ddl_res =
                run_sql_raw(store, &rec, &password, &format!("SHOW CREATE TABLE {qtbl}")).await?;
            let ddl = ddl_res
                .rows
                .first()
                .and_then(|r| r.get(1))
                .and_then(|v| v.clone())
                .unwrap_or_default();

            let idx_res =
                run_sql_raw(store, &rec, &password, &format!("SHOW INDEX FROM {qtbl}")).await;
            let mut idx_map: std::collections::BTreeMap<String, (Vec<String>, bool, String)> =
                std::collections::BTreeMap::new();
            if let Ok(ir) = idx_res {
                for row in &ir.rows {
                    let key_name = row.get(2).and_then(|v| v.clone()).unwrap_or_default();
                    let col_name = row.get(4).and_then(|v| v.clone()).unwrap_or_default();
                    let non_unique = row.get(1).and_then(|v| v.as_deref()) == Some("1");
                    let idx_type = row
                        .get(10)
                        .and_then(|v| v.clone())
                        .unwrap_or_else(|| "BTREE".into());
                    if !key_name.is_empty() {
                        let entry = idx_map
                            .entry(key_name)
                            .or_insert_with(|| (Vec::new(), !non_unique, idx_type));
                        if !col_name.is_empty() {
                            entry.0.push(col_name);
                        }
                    }
                }
            }
            let indexes = idx_map
                .into_iter()
                .map(|(name, (cols, unique, index_type))| SqlTableIndex {
                    name,
                    columns: cols.join(", "),
                    unique,
                    index_type,
                })
                .collect();

            let esc_tbl = clean_table.replace('\'', "''");
            let fk_sql = format!(
                "SELECT CONSTRAINT_NAME, COLUMN_NAME, REFERENCED_TABLE_NAME, REFERENCED_COLUMN_NAME \
                 FROM information_schema.KEY_COLUMN_USAGE \
                 WHERE TABLE_SCHEMA = DATABASE() AND TABLE_NAME = '{esc_tbl}' AND REFERENCED_TABLE_NAME IS NOT NULL"
            );
            let foreign_keys = run_sql_raw(store, &rec, &password, &fk_sql)
                .await
                .map(|res| {
                    res.rows
                        .into_iter()
                        .map(|r| SqlForeignKey {
                            name: r.first().and_then(|v| v.clone()).unwrap_or_default(),
                            column: r.get(1).and_then(|v| v.clone()).unwrap_or_default(),
                            ref_table: r.get(2).and_then(|v| v.clone()).unwrap_or_default(),
                            ref_column: r.get(3).and_then(|v| v.clone()).unwrap_or_default(),
                            on_delete: String::new(),
                        })
                        .collect()
                })
                .unwrap_or_default();

            Ok(SqlTableDdlInfo {
                table: clean_table,
                ddl,
                indexes,
                foreign_keys,
                elapsed_ms: started.elapsed().as_millis() as u64,
            })
        }
        "postgres" => {
            let (schema, tbl) = split_pg_schema_table(&clean_table)?;
            let esc_schema = schema.replace('\'', "''");
            let esc_tbl = tbl.replace('\'', "''");

            let cols_res = run_sql_raw(
                store,
                &rec,
                &password,
                &format!(
                    "SELECT column_name, data_type, is_nullable, column_default \
                     FROM information_schema.columns \
                     WHERE table_schema = '{esc_schema}' AND table_name = '{esc_tbl}' \
                     ORDER BY ordinal_position"
                ),
            )
            .await?;
            let col_lines: Vec<String> = cols_res
                .rows
                .iter()
                .map(|r| {
                    let c = r.first().and_then(|v| v.as_deref()).unwrap_or("");
                    let dt = r.get(1).and_then(|v| v.as_deref()).unwrap_or("");
                    let nn = if r.get(2).and_then(|v| v.as_deref()) == Some("NO") {
                        " NOT NULL"
                    } else {
                        ""
                    };
                    let def = r
                        .get(3)
                        .and_then(|v| v.as_deref())
                        .map(|d| format!(" DEFAULT {d}"))
                        .unwrap_or_default();
                    format!("  \"{c}\" {dt}{nn}{def}")
                })
                .collect();
            let ddl = format!(
                "CREATE TABLE {} (\n{}\n);",
                quote_pg_table_ref(&clean_table)?,
                col_lines.join(",\n")
            );

            let idx_res = run_sql_raw(
                store,
                &rec,
                &password,
                &format!(
                    "SELECT indexname, indexdef FROM pg_indexes \
                     WHERE schemaname = '{esc_schema}' AND tablename = '{esc_tbl}' ORDER BY indexname"
                ),
            )
            .await
            .ok();
            let indexes = idx_res
                .map(|ir| {
                    ir.rows
                        .into_iter()
                        .map(|r| {
                            let name = r.first().and_then(|v| v.clone()).unwrap_or_default();
                            let def = r.get(1).and_then(|v| v.clone()).unwrap_or_default();
                            let unique = def.to_ascii_uppercase().contains("UNIQUE INDEX");
                            SqlTableIndex {
                                name,
                                columns: def,
                                unique,
                                index_type: "PG".into(),
                            }
                        })
                        .collect()
                })
                .unwrap_or_default();

            let fk_sql = format!(
                "SELECT tc.constraint_name, kcu.column_name, ccu.table_name, ccu.column_name, rc.delete_rule \
                 FROM information_schema.table_constraints tc \
                 JOIN information_schema.key_column_usage kcu ON tc.constraint_name = kcu.constraint_name AND tc.table_schema = kcu.table_schema \
                 JOIN information_schema.constraint_column_usage ccu ON ccu.constraint_name = tc.constraint_name AND ccu.table_schema = tc.table_schema \
                 LEFT JOIN information_schema.referential_constraints rc ON rc.constraint_name = tc.constraint_name AND rc.constraint_schema = tc.table_schema \
                 WHERE tc.constraint_type = 'FOREIGN KEY' AND tc.table_schema = '{esc_schema}' AND tc.table_name = '{esc_tbl}'"
            );
            let foreign_keys = run_sql_raw(store, &rec, &password, &fk_sql)
                .await
                .map(|res| {
                    res.rows
                        .into_iter()
                        .map(|r| SqlForeignKey {
                            name: r.first().and_then(|v| v.clone()).unwrap_or_default(),
                            column: r.get(1).and_then(|v| v.clone()).unwrap_or_default(),
                            ref_table: r.get(2).and_then(|v| v.clone()).unwrap_or_default(),
                            ref_column: r.get(3).and_then(|v| v.clone()).unwrap_or_default(),
                            on_delete: r.get(4).and_then(|v| v.clone()).unwrap_or_default(),
                        })
                        .collect()
                })
                .unwrap_or_default();

            Ok(SqlTableDdlInfo {
                table: clean_table,
                ddl,
                indexes,
                foreign_keys,
                elapsed_ms: started.elapsed().as_millis() as u64,
            })
        }
        "clickhouse" => {
            let qtbl = if rec.database_name.trim().is_empty() {
                quote_mysql_ident(&clean_table)?
            } else {
                format!(
                    "{}.{}",
                    quote_mysql_ident(&rec.database_name)?,
                    quote_mysql_ident(&clean_table)?
                )
            };
            let ddl_res = run_sql_raw(store, &rec, &password, &format!("SHOW CREATE TABLE {qtbl}")).await?;
            let ddl = ddl_res
                .rows
                .first()
                .and_then(|r| r.first())
                .and_then(|v| v.clone())
                .unwrap_or_default();
            Ok(SqlTableDdlInfo {
                table: clean_table,
                ddl,
                indexes: vec![],
                foreign_keys: vec![],
                elapsed_ms: started.elapsed().as_millis() as u64,
            })
        }
        other => Err(format!("引擎 {other} 不支持 DDL / 索引结构查询。")),
    }
}

pub async fn explain_sql(
    store: &Mutex<Store>,
    connection_id: &str,
    sql: &str,
    database: Option<String>,
    analyze: bool,
    allow_write: bool,
) -> Result<SqlQueryResult, String> {
    let trimmed = sql.trim().trim_end_matches(';').trim();
    if trimmed.is_empty() {
        return Err("EXPLAIN 需要非空 SQL 语句。".into());
    }
    let (mut rec, password) = load_conn_and_password_async(store, connection_id).await?;
    if let Some(db) = database.filter(|s| !s.trim().is_empty()) {
        rec.database_name = db;
    }
    if analyze {
        enforce_mutation_guard(&rec, "EXPLAIN ANALYZE（会实际执行查询）", allow_write)?;
    } else {
        // Pure EXPLAIN on non-SELECT queries can still be confusing; verify statement is read-only.
        validate_readonly_sql(trimmed, None)?;
    }

    let explain_stmt = match rec.db_type.as_str() {
        "sqlite" => format!("EXPLAIN QUERY PLAN {trimmed}"),
        "postgres" => {
            if analyze {
                format!("EXPLAIN (ANALYZE, BUFFERS, FORMAT TEXT) {trimmed}")
            } else {
                format!("EXPLAIN (FORMAT TEXT) {trimmed}")
            }
        }
        "clickhouse" => format!("EXPLAIN PLAN {trimmed}"),
        _ => {
            if analyze {
                format!("EXPLAIN ANALYZE {trimmed}")
            } else {
                format!("EXPLAIN {trimmed}")
            }
        }
    };
    run_sql_raw(store, &rec, &password, &explain_stmt).await
}

pub async fn inspect_dba(
    store: &Mutex<Store>,
    connection_id: &str,
    section: &str,
    database: Option<String>,
) -> Result<DbaInspectResult, String> {
    inspect_dba_ext(store, connection_id, section, database, None, None).await
}

pub async fn inspect_dba_ext(
    store: &Mutex<Store>,
    connection_id: &str,
    section: &str,
    database: Option<String>,
    compare_connection_id: Option<String>,
    limit: Option<usize>,
) -> Result<DbaInspectResult, String> {
    let started = Instant::now();
    let (mut rec, password) = load_conn_and_password_async(store, connection_id).await?;
    if let Some(db) = database.as_ref().filter(|s| !s.trim().is_empty()) {
        rec.database_name = db.clone();
    }
    let sec = section.trim().to_ascii_lowercase();
    let row_limit = limit.unwrap_or(10).clamp(1, 50);

    match sec.as_str() {
        "deadlocks" => {
            return Box::pin(super::dba_deep::inspect_deadlocks(
                store, &rec, &password, row_limit, started,
            ))
            .await;
        }
        "replication" => {
            return Box::pin(super::dba_deep::inspect_replication(
                store, &rec, &password, started,
            ))
            .await;
        }
        "indexes" => {
            return Box::pin(super::dba_deep::inspect_indexes(
                store, &rec, &password, row_limit, started,
            ))
            .await;
        }
        "schema_diff" => {
            let cmp = compare_connection_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    "section=schema_diff 需要提供对比目标数据库连接参数 compare_connection_id。"
                        .to_string()
                })?;
            return Box::pin(super::dba_deep::inspect_schema_diff(
                store, &rec, &password, cmp, database, started,
            ))
            .await;
        }
        _ => {}
    }

    if rec.db_type == "redis" {
        return Box::pin(inspect_redis_dba(store, &rec, &password, &sec, started)).await;
    }
    if rec.db_type == "mongodb" {
        let cmd = match sec.as_str() {
            "sessions" | "slow" => serde_json::json!({ "currentOp": 1, "active": true }),
            "tables" => serde_json::json!({ "dbStats": 1 }),
            _ => serde_json::json!({ "serverStatus": 1 }),
        };
        let r = rec.clone();
        let pwd = password.clone();
        let res = with_network_stream(store, &rec, move |stream| async move {
            super::mongodb::run_command(stream, &r, &pwd, cmd).await
        })
        .await?;
        let rows: Vec<Vec<Option<String>>> = res
            .output
            .as_object()
            .into_iter()
            .flat_map(|m| m.iter())
            .take(80)
            .map(|(k, v)| {
                let s = match v {
                    serde_json::Value::String(st) => st.clone(),
                    other => other.to_string(),
                };
                vec![Some(k.clone()), Some(s.chars().take(240).collect())]
            })
            .collect();
        return Ok(DbaInspectResult {
            section: sec,
            db_type: "mongodb".into(),
            summary: "MongoDB 诊断状态".into(),
            metrics: vec![DbaMetricItem {
                label: "Fields".into(),
                value: rows.len().to_string(),
                status: "neutral".into(),
            }],
            columns: vec!["Key".into(), "Value".into()],
            rows,
            elapsed_ms: started.elapsed().as_millis() as u64,
            details: Some(res.output),
            timing: None,
        });
    }

    let (query, summary_label) = match (rec.db_type.as_str(), sec.as_str()) {
        ("mysql", "overview") => (
            "SHOW GLOBAL STATUS WHERE Variable_name IN ('Uptime','Threads_connected','Threads_running','Questions','Slow_queries','Innodb_row_lock_current_waits','Innodb_buffer_pool_reads','Innodb_buffer_pool_read_requests')",
            "MySQL 运行指标概览",
        ),
        ("mysql", "sessions") => (
            "SELECT ID, USER, HOST, DB, COMMAND, TIME, STATE, LEFT(COALESCE(INFO,''), 240) AS INFO FROM information_schema.PROCESSLIST ORDER BY TIME DESC LIMIT 100",
            "MySQL 活跃会话（按耗时降序）",
        ),
        ("mysql", "locks") => (
            "SELECT trx_id, trx_state, trx_started, trx_mysql_thread_id, trx_rows_locked, trx_rows_modified, LEFT(COALESCE(trx_query,''), 200) AS query FROM information_schema.INNODB_TRX ORDER BY trx_started ASC LIMIT 50",
            "MySQL InnoDB 活跃事务与锁状态",
        ),
        ("mysql", "tables") => (
            "SELECT TABLE_SCHEMA, TABLE_NAME, ENGINE, TABLE_ROWS, ROUND((DATA_LENGTH + INDEX_LENGTH)/1048576, 2) AS total_mb, ROUND(DATA_LENGTH/1048576, 2) AS data_mb, ROUND(INDEX_LENGTH/1048576, 2) AS index_mb FROM information_schema.TABLES WHERE TABLE_SCHEMA NOT IN ('information_schema','mysql','performance_schema','sys') ORDER BY (DATA_LENGTH + INDEX_LENGTH) DESC LIMIT 30",
            "MySQL 库表体积 Top 30",
        ),
        ("mysql", "slow") => (
            "SELECT ID, USER, DB, TIME, STATE, LEFT(COALESCE(INFO,''), 260) AS SQL_TEXT FROM information_schema.PROCESSLIST WHERE COMMAND <> 'Sleep' AND TIME >= 1 ORDER BY TIME DESC LIMIT 50",
            "MySQL 当前耗时查询（>=1s）",
        ),
        ("postgres", "overview") => (
            "SELECT datname, numbackends, xact_commit, xact_rollback, blks_read, blks_hit, deadlocks, conflicts FROM pg_stat_database WHERE datname NOT LIKE 'template%' ORDER BY numbackends DESC LIMIT 20",
            "PostgreSQL 数据库统计概览",
        ),
        ("postgres", "sessions") => (
            "SELECT pid, usename, datname, state, EXTRACT(EPOCH FROM (now() - query_start))::int AS secs, wait_event_type, wait_event, LEFT(query, 240) AS query FROM pg_stat_activity WHERE pid <> pg_backend_pid() ORDER BY secs DESC NULLS LAST LIMIT 100",
            "PostgreSQL 活跃会话",
        ),
        ("postgres", "locks") => (
            "SELECT a.pid, a.usename, a.state, array_to_string(pg_blocking_pids(a.pid), ',') AS blocked_by, EXTRACT(EPOCH FROM (now() - a.query_start))::int AS secs, LEFT(a.query, 220) AS query FROM pg_stat_activity a WHERE cardinality(pg_blocking_pids(a.pid)) > 0 ORDER BY secs DESC LIMIT 50",
            "PostgreSQL 锁阻塞链",
        ),
        ("postgres", "tables") => (
            "SELECT schemaname, relname, n_live_tup, pg_size_pretty(pg_total_relation_size(relid)) AS total_size, pg_size_pretty(pg_relation_size(relid)) AS table_size, pg_size_pretty(pg_indexes_size(relid)) AS index_size FROM pg_stat_user_tables ORDER BY pg_total_relation_size(relid) DESC LIMIT 30",
            "PostgreSQL 表体积 Top 30",
        ),
        ("postgres", "slow") => (
            "SELECT pid, usename, datname, EXTRACT(EPOCH FROM (now() - query_start))::int AS secs, state, LEFT(query, 260) AS query FROM pg_stat_activity WHERE state = 'active' AND pid <> pg_backend_pid() ORDER BY secs DESC LIMIT 50",
            "PostgreSQL 当前活跃耗时查询",
        ),
        ("clickhouse", "overview") => (
            "SELECT metric, value, description FROM system.metrics ORDER BY value DESC LIMIT 40",
            "ClickHouse 实时指标概览",
        ),
        ("clickhouse", "sessions") => (
            "SELECT query_id, user, elapsed, read_rows, memory_usage, substring(query, 1, 220) AS query FROM system.processes ORDER BY elapsed DESC LIMIT 50",
            "ClickHouse 当前活跃查询",
        ),
        ("clickhouse", "tables") => (
            "SELECT database, table, sum(rows) AS total_rows, formatReadableSize(sum(bytes_on_disk)) AS disk_size, count() AS parts FROM system.parts WHERE active = 1 GROUP BY database, table ORDER BY sum(bytes_on_disk) DESC LIMIT 30",
            "ClickHouse 活跃表分区与体积 Top 30",
        ),
        ("clickhouse", "slow") => (
            "SELECT event_time, user, query_duration_ms, read_rows, formatReadableSize(memory_usage) AS mem, substring(query, 1, 220) AS query FROM system.query_log WHERE type = 'QueryFinish' ORDER BY query_duration_ms DESC LIMIT 30",
            "ClickHouse 历史慢查询 Top 30",
        ),
        ("sqlite", "overview") => (
            "SELECT name, type, COALESCE(tbl_name, '') AS tbl FROM sqlite_master WHERE name NOT LIKE 'sqlite_%' ORDER BY type, name LIMIT 100",
            "SQLite 对象与模式概览",
        ),
        ("sqlite", "tables") => (
            "SELECT name AS table_name, type, LENGTH(COALESCE(sql,'')) AS ddl_bytes FROM sqlite_master WHERE type IN ('table','view') AND name NOT LIKE 'sqlite_%' ORDER BY name ASC",
            "SQLite 表与视图清单",
        ),
        ("sqlite", _) => (
            "PRAGMA quick_check",
            "SQLite 完整性快速检查",
        ),
        (other, sec_name) => {
            return Err(format!("引擎 {other} 暂不支持 DBA 诊断分区「{sec_name}」。"));
        }
    };

    let res = run_sql_raw(store, &rec, &password, query).await?;
    let mut metrics = Vec::new();
    if rec.db_type == "mysql" && sec == "overview" {
        for row in &res.rows {
            if let (Some(Some(k)), Some(Some(v))) = (row.first(), row.get(1)) {
                let status = if k == "Slow_queries" && v.parse::<u64>().unwrap_or(0) > 0 {
                    "warn"
                } else if k == "Innodb_row_lock_current_waits" && v.parse::<u64>().unwrap_or(0) > 0 {
                    "danger"
                } else {
                    "neutral"
                };
                metrics.push(DbaMetricItem {
                    label: k.clone(),
                    value: v.clone(),
                    status: status.into(),
                });
            }
        }
    } else if rec.db_type == "sqlite" && sec == "overview" {
        let table_count = res
            .rows
            .iter()
            .filter(|r| r.get(1).and_then(|v| v.as_deref()) == Some("table"))
            .count();
        let index_count = res
            .rows
            .iter()
            .filter(|r| r.get(1).and_then(|v| v.as_deref()) == Some("index"))
            .count();
        metrics.push(DbaMetricItem {
            label: "Tables".into(),
            value: table_count.to_string(),
            status: "neutral".into(),
        });
        metrics.push(DbaMetricItem {
            label: "Indexes".into(),
            value: index_count.to_string(),
            status: "neutral".into(),
        });
    } else {
        metrics.push(DbaMetricItem {
            label: "Rows".into(),
            value: res.rows.len().to_string(),
            status: if (sec == "locks" || sec == "slow") && !res.rows.is_empty() {
                "warn".into()
            } else {
                "neutral".into()
            },
        });
    }

    Ok(DbaInspectResult {
        section: sec,
        db_type: rec.db_type,
        summary: summary_label.into(),
        metrics,
        columns: res.columns,
        rows: res.rows,
        elapsed_ms: started.elapsed().as_millis() as u64,
        details: None,
        timing: res.timing,
    })
}

async fn inspect_redis_dba(
    store: &Mutex<Store>,
    rec: &DbConnectionRecord,
    password: &str,
    section: &str,
    started: Instant,
) -> Result<DbaInspectResult, String> {
    let sec = match section {
        "redis_slowlog" | "slow" => "redis_slowlog",
        "redis_bigkeys" | "tables" => "redis_bigkeys",
        _ => "redis_info",
    };
    let r = rec.clone();
    let pwd = password.to_string();

    match sec {
        "redis_info" => {
            let cmd_res = with_network_stream(store, rec, move |stream| async move {
                redis::execute_command(stream, &r, &pwd, 0, "INFO").await
            })
            .await?;
            let mut kv: std::collections::BTreeMap<String, String> =
                std::collections::BTreeMap::new();
            for line in cmd_res.output.lines() {
                let l = line.trim();
                if l.is_empty() || l.starts_with('#') {
                    continue;
                }
                if let Some((k, v)) = l.split_once(':') {
                    kv.insert(k.trim().to_string(), v.trim().to_string());
                }
            }
            let pick = |k: &str| kv.get(k).cloned().unwrap_or_else(|| "—".into());
            let evicted = kv
                .get("evicted_keys")
                .and_then(|v| v.parse::<u64>().ok())
                .unwrap_or(0);
            let hits = kv
                .get("keyspace_hits")
                .and_then(|v| v.parse::<f64>().ok())
                .unwrap_or(0.0);
            let misses = kv
                .get("keyspace_misses")
                .and_then(|v| v.parse::<f64>().ok())
                .unwrap_or(0.0);
            let hit_rate = if hits + misses > 0.0 {
                format!("{:.1}%", (hits / (hits + misses)) * 100.0)
            } else {
                "—".into()
            };
            let metrics = vec![
                DbaMetricItem {
                    label: "Version".into(),
                    value: pick("redis_version"),
                    status: "neutral".into(),
                },
                DbaMetricItem {
                    label: "Used Memory".into(),
                    value: pick("used_memory_human"),
                    status: "neutral".into(),
                },
                DbaMetricItem {
                    label: "Connected Clients".into(),
                    value: pick("connected_clients"),
                    status: "neutral".into(),
                },
                DbaMetricItem {
                    label: "Ops/sec".into(),
                    value: pick("instantaneous_ops_per_sec"),
                    status: "neutral".into(),
                },
                DbaMetricItem {
                    label: "Hit Rate".into(),
                    value: hit_rate,
                    status: "neutral".into(),
                },
                DbaMetricItem {
                    label: "Evicted Keys".into(),
                    value: evicted.to_string(),
                    status: if evicted > 0 { "warn".into() } else { "ok".into() },
                },
            ];
            let rows = kv
                .into_iter()
                .take(120)
                .map(|(k, v)| vec![Some(k), Some(v)])
                .collect();
            Ok(DbaInspectResult {
                section: sec.into(),
                db_type: "redis".into(),
                summary: "Redis INFO 运行指标".into(),
                metrics,
                columns: vec!["Metric".into(), "Value".into()],
                rows,
                elapsed_ms: started.elapsed().as_millis() as u64,
                details: None,
                timing: None,
            })
        }
        "redis_slowlog" => {
            let cmd_res = with_network_stream(store, rec, move |stream| async move {
                redis::execute_command(stream, &r, &pwd, 0, "SLOWLOG GET 32").await
            })
            .await?;
            let rows: Vec<Vec<Option<String>>> = cmd_res
                .output
                .lines()
                .filter(|l| !l.trim().is_empty())
                .take(200)
                .enumerate()
                .map(|(i, line)| vec![Some((i + 1).to_string()), Some(line.to_string())])
                .collect();
            Ok(DbaInspectResult {
                section: sec.into(),
                db_type: "redis".into(),
                summary: "Redis SLOWLOG（最近 32 条慢命令）".into(),
                metrics: vec![DbaMetricItem {
                    label: "Lines".into(),
                    value: rows.len().to_string(),
                    status: if rows.is_empty() { "ok".into() } else { "warn".into() },
                }],
                columns: vec!["#".into(), "Entry".into()],
                rows,
                elapsed_ms: started.elapsed().as_millis() as u64,
                details: None,
                timing: None,
            })
        }
        _ => {
            // Non-blocking BigKey sampler via SCAN 0 COUNT 100
            let page = with_network_stream(store, rec, move |stream| async move {
                redis::scan_keys(stream, &r, &pwd, 0, "0", "*", 80).await
            })
            .await?;
            let mut sampled: Vec<(String, String, i64, u64)> = Vec::new();
            for item in page.keys.into_iter().take(25) {
                let r2 = rec.clone();
                let pwd2 = password.to_string();
                let key_name = item.key.clone();
                if let Ok(detail) = with_network_stream(store, rec, move |stream| async move {
                    redis::get_key(stream, &r2, &pwd2, 0, &key_name).await
                })
                .await
                {
                    let weight = detail
                        .memory_bytes
                        .unwrap_or_else(|| detail.size.saturating_mul(16));
                    sampled.push((item.key, item.key_type, item.ttl, weight));
                }
            }
            sampled.sort_by_key(|key| std::cmp::Reverse(key.3));
            let rows = sampled
                .into_iter()
                .map(|(k, t, ttl, bytes)| {
                    vec![
                        Some(k),
                        Some(t),
                        Some(if ttl < 0 { "∞".into() } else { format!("{ttl}s") }),
                        Some(bytes.to_string()),
                    ]
                })
                .collect::<Vec<_>>();
            Ok(DbaInspectResult {
                section: sec.into(),
                db_type: "redis".into(),
                summary: "Redis 非阻塞 BigKey 采样 Top 25".into(),
                metrics: vec![DbaMetricItem {
                    label: "Sampled Keys".into(),
                    value: rows.len().to_string(),
                    status: "neutral".into(),
                }],
                columns: vec![
                    "Key".into(),
                    "Type".into(),
                    "TTL".into(),
                    "Est. Bytes".into(),
                ],
                rows,
                elapsed_ms: started.elapsed().as_millis() as u64,
                details: None,
                timing: None,
            })
        }
    }
}

pub async fn kill_session(
    store: &Mutex<Store>,
    connection_id: &str,
    pid: u64,
    confirm: bool,
) -> Result<String, String> {
    if !confirm {
        return Err(format!(
            "{WRITE_GUARD_PREFIX}终止数据库会话 #{pid} 需要明确确认。"
        ));
    }
    let (rec, password) = load_conn_and_password_async(store, connection_id).await?;
    let sql = match rec.db_type.as_str() {
        "mysql" => format!("KILL QUERY {pid}"),
        "postgres" => format!("SELECT pg_cancel_backend({pid})"),
        other => return Err(format!("引擎 {other} 不支持终止会话。")),
    };
    let _ = run_sql_raw(store, &rec, &password, &sql).await?;
    if let Ok(s) = store.lock() {
        let _ = s.audit_add(0, &sql, "warn", &format!("db:{} kill session", rec.name), "approved");
    }
    Ok(format!("已发送取消会话请求（PID {pid}）。"))
}
