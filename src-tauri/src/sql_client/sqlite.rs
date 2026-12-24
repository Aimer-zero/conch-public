//! Local SQLite driver powered by bundled `rusqlite`.

use super::{
    quote_pg_ident, statement_preview, SqlQueryResult, SqlTableColumn, SqlTablePage,
    SqlWriteResult, SqlWriteStatementResult, MAX_RESULT_ROWS,
};
use rusqlite::{types::ValueRef, Connection};
use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

fn open_sqlite(path: &str) -> Result<Connection, String> {
    let conn = Connection::open(path).map_err(|e| format!("打开 SQLite 文件失败：{e}"))?;
    let _ = conn.busy_timeout(Duration::from_secs(5));
    Ok(conn)
}

fn value_ref_to_string(v: ValueRef<'_>) -> Option<String> {
    match v {
        ValueRef::Null => None,
        ValueRef::Integer(i) => Some(i.to_string()),
        ValueRef::Real(f) => Some(f.to_string()),
        ValueRef::Text(bytes) => Some(String::from_utf8_lossy(bytes).to_string()),
        ValueRef::Blob(bytes) => {
            if bytes.len() <= 64 {
                let mut hex = String::with_capacity(bytes.len() * 2 + 2);
                hex.push_str("0x");
                for b in bytes {
                    use std::fmt::Write;
                    let _ = write!(&mut hex, "{b:02x}");
                }
                Some(hex)
            } else {
                Some(format!("<BLOB {} bytes>", bytes.len()))
            }
        }
    }
}

pub fn test_connection(path: &str) -> Result<String, String> {
    let conn = open_sqlite(path)?;
    let ver: String = conn
        .query_row("SELECT sqlite_version()", [], |r| r.get(0))
        .map_err(|e| format!("SQLite 校验失败：{e}"))?;
    Ok(format!("SQLite {ver}"))
}

pub fn list_tables(path: &str) -> Result<Vec<String>, String> {
    let conn = open_sqlite(path)?;
    let mut st = conn
        .prepare(
            "SELECT name FROM sqlite_master WHERE type IN ('table','view') AND name NOT LIKE 'sqlite_%' ORDER BY name ASC",
        )
        .map_err(|e| e.to_string())?;
    let rows = st
        .query_map([], |r| r.get::<_, String>(0))
        .map_err(|e| e.to_string())?;
    rows.collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())
}

pub fn describe_table(path: &str, table: &str) -> Result<Vec<SqlTableColumn>, String> {
    let conn = open_sqlite(path)?;
    let qtable = quote_pg_ident(table)?;
    let mut st = conn
        .prepare(&format!("PRAGMA table_info({qtable})"))
        .map_err(|e| e.to_string())?;
    let rows = st
        .query_map([], |r| {
            let notnull: i64 = r.get(3)?;
            let pk: i64 = r.get(5)?;
            Ok(SqlTableColumn {
                name: r.get(1)?,
                data_type: r.get::<_, String>(2).unwrap_or_default(),
                nullable: notnull == 0,
                primary_key: pk > 0,
                default_value: r.get(4)?,
                extra: if pk > 0 { format!("PK#{pk}") } else { String::new() },
            })
        })
        .map_err(|e| e.to_string())?;
    rows.collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())
}

pub fn read_table(
    path: &str,
    table: &str,
    limit: u64,
    offset: u64,
    order_by: Option<&str>,
    order_desc: bool,
) -> Result<SqlTablePage, String> {
    let started = Instant::now();
    let columns = describe_table(path, table)?;
    let conn = open_sqlite(path)?;
    let qtable = quote_pg_ident(table)?;
    let total_rows: u64 = conn
        .query_row(&format!("SELECT COUNT(*) FROM {qtable}"), [], |r| {
            r.get::<_, i64>(0)
        })
        .map(|v| v.max(0) as u64)
        .map_err(|e| e.to_string())?;

    let order_clause = match order_by {
        Some(col) => format!(
            " ORDER BY {} {}",
            quote_pg_ident(col)?,
            if order_desc { "DESC" } else { "ASC" }
        ),
        None => String::new(),
    };
    let sql = format!("SELECT * FROM {qtable}{order_clause} LIMIT {limit} OFFSET {offset}");
    let mut st = conn.prepare(&sql).map_err(|e| e.to_string())?;
    let col_count = st.column_count();
    let mut rows = Vec::new();
    let mut iter = st.query([]).map_err(|e| e.to_string())?;
    while let Some(row) = iter.next().map_err(|e| e.to_string())? {
        let mut vals = Vec::with_capacity(col_count);
        for i in 0..col_count {
            vals.push(value_ref_to_string(row.get_ref(i).map_err(|e| e.to_string())?));
        }
        rows.push(vals);
    }
    Ok(SqlTablePage {
        table: table.to_string(),
        columns,
        rows,
        total_rows,
        limit,
        offset,
        elapsed_ms: started.elapsed().as_millis() as u64,
    })
}

fn split_sql_statements(sql: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut chars = sql.chars().peekable();
    while let Some(ch) = chars.next() {
        if let Some(q) = quote {
            cur.push(ch);
            if ch == q {
                if chars.peek() == Some(&q) {
                    cur.push(chars.next().unwrap());
                } else {
                    quote = None;
                }
            }
        } else if ch == '\'' || ch == '"' || ch == '`' {
            quote = Some(ch);
            cur.push(ch);
        } else if ch == '-' && chars.peek() == Some(&'-') {
            for c in chars.by_ref() {
                if c == '\n' {
                    cur.push('\n');
                    break;
                }
            }
        } else if ch == ';' {
            let trimmed = cur.trim();
            if !trimmed.is_empty() {
                out.push(trimmed.to_string());
            }
            cur.clear();
        } else {
            cur.push(ch);
        }
    }
    let tail = cur.trim();
    if !tail.is_empty() {
        out.push(tail.to_string());
    }
    out
}

pub fn execute_readonly_query(
    path: &str,
    sql: &str,
    max_rows: usize,
) -> Result<SqlQueryResult, String> {
    let started = Instant::now();
    let conn = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|e| format!("以只读模式打开 SQLite 文件失败：{e}"))?;
    let _ = conn.busy_timeout(Duration::from_secs(5));
    let _ = conn.execute_batch("PRAGMA query_only = ON;");
    let mut st = conn
        .prepare(sql)
        .map_err(|e| format!("SQL 语法或只读校验失败：{e}"))?;
    let col_count = st.column_count();
    if col_count == 0 {
        return Err("只读 SQL 查询未返回结果集。".into());
    }
    let columns: Vec<String> = (0..col_count)
        .map(|i| st.column_name(i).unwrap_or("col").to_string())
        .collect();
    let limit = max_rows.clamp(1, MAX_RESULT_ROWS);
    let mut rows = Vec::new();
    let mut truncated = false;
    let mut iter = st.query([]).map_err(|e| format!("只读查询执行失败：{e}"))?;
    while let Some(row) = iter.next().map_err(|e| format!("读取结果行失败：{e}"))? {
        if rows.len() >= limit {
            truncated = true;
            break;
        }
        let mut vals = Vec::with_capacity(col_count);
        for i in 0..col_count {
            vals.push(value_ref_to_string(row.get_ref(i).map_err(|e| e.to_string())?));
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
}

pub fn execute_batch(
    path: &str,
    statements: &[String],
    transactional: bool,
    max_rows: usize,
) -> Result<SqlWriteResult, String> {
    if statements.is_empty() {
        return Err("SQL 语句不能为空。".into());
    }
    let started = Instant::now();
    let conn = open_sqlite(path)?;
    let cap = max_rows.clamp(1, MAX_RESULT_ROWS);
    if transactional {
        conn.execute_batch("BEGIN IMMEDIATE;")
            .map_err(|e| format!("开启 SQLite 事务失败：{e}"))?;
    }

    let mut results = Vec::with_capacity(statements.len());
    let mut total_affected = 0u64;
    for (idx, stmt_sql) in statements.iter().enumerate() {
        let step_started = Instant::now();
        let step_res: Result<SqlWriteStatementResult, String> = (|| {
            let mut st = conn
                .prepare(stmt_sql)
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
                        vals.push(value_ref_to_string(row.get_ref(i).map_err(|e| e.to_string())?));
                    }
                    rows.push(vals);
                }
                let count = rows.len() as u64;
                Ok(SqlWriteStatementResult {
                    index: idx,
                    statement_preview: statement_preview(stmt_sql),
                    affected_rows: count,
                    columns,
                    rows,
                    truncated,
                    elapsed_ms: step_started.elapsed().as_millis() as u64,
                    message: format!("返回 {count} 行"),
                })
            } else {
                let affected = st
                    .execute([])
                    .map_err(|e| format!("执行失败：{e}"))? as u64;
                Ok(SqlWriteStatementResult {
                    index: idx,
                    statement_preview: statement_preview(stmt_sql),
                    affected_rows: affected,
                    columns: Vec::new(),
                    rows: Vec::new(),
                    truncated: false,
                    elapsed_ms: step_started.elapsed().as_millis() as u64,
                    message: format!("影响 {affected} 行"),
                })
            }
        })();
        match step_res {
            Ok(item) => {
                total_affected = total_affected.saturating_add(item.affected_rows);
                results.push(item);
            }
            Err(err) => {
                if transactional {
                    let _ = conn.execute_batch("ROLLBACK;");
                    return Err(format!(
                        "第 {} 条 SQL 执行失败（事务已自动回滚）：{err}",
                        idx + 1
                    ));
                }
                return Err(format!("第 {} 条 SQL 执行失败：{err}", idx + 1));
            }
        }
    }

    if transactional {
        if let Err(err) = conn.execute_batch("COMMIT;") {
            let _ = conn.execute_batch("ROLLBACK;");
            return Err(format!("提交 SQLite 事务失败（已回滚）：{err}"));
        }
    }

    Ok(SqlWriteResult {
        transactional,
        committed: true,
        statement_count: results.len(),
        total_affected_rows: total_affected,
        elapsed_ms: started.elapsed().as_millis() as u64,
        results,
        timing: None,
    })
}

pub fn execute_query(path: &str, sql: &str) -> Result<SqlQueryResult, String> {
    let started = Instant::now();
    let conn = open_sqlite(path)?;
    let statements = split_sql_statements(sql);
    if statements.is_empty() {
        return Err("SQL 语句不能为空。".into());
    }
    let mut total_affected = 0u64;
    for stmt in &statements[..statements.len() - 1] {
        let mut st = conn.prepare(stmt).map_err(|e| format!("SQL 语法或执行错误：{e}"))?;
        if st.column_count() == 0 {
            total_affected += st.execute([]).map_err(|e| format!("执行失败：{e}"))? as u64;
        }
    }
    let last_sql = statements.last().expect("non-empty statements");
    let mut st = conn.prepare(last_sql).map_err(|e| format!("SQL 语法或执行错误：{e}"))?;
    let col_count = st.column_count();
    if col_count > 0 {
        let columns: Vec<String> = (0..col_count)
            .map(|i| st.column_name(i).unwrap_or("col").to_string())
            .collect();
        let mut rows = Vec::new();
        let mut truncated = false;
        let mut iter = st.query([]).map_err(|e| format!("查询执行失败：{e}"))?;
        while let Some(row) = iter.next().map_err(|e| format!("读取结果行失败：{e}"))? {
            if rows.len() >= MAX_RESULT_ROWS {
                truncated = true;
                break;
            }
            let mut vals = Vec::with_capacity(col_count);
            for i in 0..col_count {
                vals.push(value_ref_to_string(row.get_ref(i).map_err(|e| e.to_string())?));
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
        let affected = total_affected + st.execute([]).map_err(|e| format!("执行失败：{e}"))? as u64;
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

pub fn insert_row(
    path: &str,
    table: &str,
    values: &BTreeMap<String, Option<String>>,
) -> Result<SqlQueryResult, String> {
    let started = Instant::now();
    let conn = open_sqlite(path)?;
    let qtable = quote_pg_ident(table)?;
    let mut cols = Vec::with_capacity(values.len());
    let mut placeholders = Vec::with_capacity(values.len());
    let mut params_vec: Vec<rusqlite::types::Value> = Vec::with_capacity(values.len());
    for (idx, (k, v)) in values.iter().enumerate() {
        cols.push(quote_pg_ident(k)?);
        placeholders.push(format!("?{}", idx + 1));
        params_vec.push(match v {
            None => rusqlite::types::Value::Null,
            Some(s) => rusqlite::types::Value::Text(s.clone()),
        });
    }
    let sql = format!(
        "INSERT INTO {qtable} ({}) VALUES ({})",
        cols.join(", "),
        placeholders.join(", ")
    );
    let affected = conn
        .execute(&sql, rusqlite::params_from_iter(params_vec))
        .map_err(|e| format!("插入记录失败：{e}"))? as u64;
    Ok(SqlQueryResult {
        columns: Vec::new(),
        rows: Vec::new(),
        affected_rows: affected,
        elapsed_ms: started.elapsed().as_millis() as u64,
        truncated: false,
        message: format!("已插入 {affected} 行"),
        timing: None,
    })
}

pub fn update_row(
    path: &str,
    table: &str,
    pk_values: &BTreeMap<String, Option<String>>,
    updates: &BTreeMap<String, Option<String>>,
) -> Result<SqlQueryResult, String> {
    let started = Instant::now();
    let conn = open_sqlite(path)?;
    let qtable = quote_pg_ident(table)?;
    let mut set_parts = Vec::new();
    let mut where_parts = Vec::new();
    let mut params_vec: Vec<rusqlite::types::Value> = Vec::new();
    for (k, v) in updates {
        params_vec.push(match v {
            None => rusqlite::types::Value::Null,
            Some(s) => rusqlite::types::Value::Text(s.clone()),
        });
        set_parts.push(format!("{} = ?{}", quote_pg_ident(k)?, params_vec.len()));
    }
    for (k, v) in pk_values {
        let col = quote_pg_ident(k)?;
        match v {
            None => where_parts.push(format!("{col} IS NULL")),
            Some(s) => {
                params_vec.push(rusqlite::types::Value::Text(s.clone()));
                where_parts.push(format!("{col} = ?{}", params_vec.len()));
            }
        }
    }
    let sql = format!(
        "UPDATE {qtable} SET {} WHERE {}",
        set_parts.join(", "),
        where_parts.join(" AND ")
    );
    let affected = conn
        .execute(&sql, rusqlite::params_from_iter(params_vec))
        .map_err(|e| format!("更新记录失败：{e}"))? as u64;
    Ok(SqlQueryResult {
        columns: Vec::new(),
        rows: Vec::new(),
        affected_rows: affected,
        elapsed_ms: started.elapsed().as_millis() as u64,
        truncated: false,
        message: format!("已更新 {affected} 行"),
        timing: None,
    })
}

pub fn delete_row(
    path: &str,
    table: &str,
    pk_values: &BTreeMap<String, Option<String>>,
) -> Result<SqlQueryResult, String> {
    let started = Instant::now();
    let conn = open_sqlite(path)?;
    let qtable = quote_pg_ident(table)?;
    let mut where_parts = Vec::new();
    let mut params_vec: Vec<rusqlite::types::Value> = Vec::new();
    for (k, v) in pk_values {
        let col = quote_pg_ident(k)?;
        match v {
            None => where_parts.push(format!("{col} IS NULL")),
            Some(s) => {
                params_vec.push(rusqlite::types::Value::Text(s.clone()));
                where_parts.push(format!("{col} = ?{}", params_vec.len()));
            }
        }
    }
    let sql = format!("DELETE FROM {qtable} WHERE {}", where_parts.join(" AND "));
    let affected = conn
        .execute(&sql, rusqlite::params_from_iter(params_vec))
        .map_err(|e| format!("删除记录失败：{e}"))? as u64;
    Ok(SqlQueryResult {
        columns: Vec::new(),
        rows: Vec::new(),
        affected_rows: affected,
        elapsed_ms: started.elapsed().as_millis() as u64,
        truncated: false,
        message: format!("已删除 {affected} 行"),
        timing: None,
    })
}
