//! Pure-Rust async ClickHouse HTTP(S) client supporting direct TCP/HTTPS and
//! multi-hop SSH loopback tunneling with zero extra Cargo dependencies.

use super::{
    quote_mysql_ident, SqlQueryResult, SqlTableColumn, SqlTablePage, DB_OP_TIMEOUT, MAX_RESULT_ROWS,
};
use crate::{
    infra_transport::{self, InfraChannel},
    store::{DbConnectionRecord, Store},
};
use serde_json::Value;
use std::{sync::Mutex, time::Instant};

fn build_clickhouse_query_path(rec: &DbConnectionRecord, readonly: bool) -> String {
    let mut qs = vec!["default_format=JSON".to_string()];
    let db = rec.database_name.trim();
    if !db.is_empty() {
        let encoded_db: String = url::form_urlencoded::byte_serialize(db.as_bytes()).collect();
        qs.push(format!("database={encoded_db}"));
    }
    if readonly {
        // Enforce ClickHouse server-side read-only mode (1 = only read queries allowed).
        qs.push("readonly=1".to_string());
    }
    format!("/?{}", qs.join("&"))
}

fn json_cell_to_string(v: &Value) -> Option<String> {
    match v {
        Value::Null => None,
        Value::String(s) => Some(s.clone()),
        Value::Bool(b) => Some(b.to_string()),
        Value::Number(n) => Some(n.to_string()),
        other => Some(other.to_string()),
    }
}

async fn execute_query_inner(
    store: &Mutex<Store>,
    rec: &DbConnectionRecord,
    password: &str,
    sql: &str,
    readonly: bool,
) -> Result<SqlQueryResult, String> {
    let started = Instant::now();
    let scheme = if rec.ssl_mode == "require" {
        "https"
    } else {
        "http"
    };
    let host = if rec.host.trim().is_empty() {
        "127.0.0.1"
    } else {
        rec.host.trim()
    };
    let port = if rec.port > 0 { rec.port } else { 8123 };
    let path_and_query = build_clickhouse_query_path(rec, readonly);

    let url = format!("{scheme}://{host}:{port}{path_and_query}");
    let channel = if !rec.kube_service.trim().is_empty() {
        InfraChannel::KubeService {
            kube_context: rec.kube_context.clone(),
            namespace: super::effective_kube_namespace(&rec.kube_namespace).to_owned(),
            service: rec.kube_service.clone(),
            port: super::effective_kube_port(rec.kube_port, port),
        }
    } else if let Some(ssh_host_id) = rec.ssh_host_id {
        InfraChannel::SshTunnel {
            ssh_host_id,
            target_host: host.to_owned(),
            target_port: port,
        }
    } else {
        InfraChannel::Direct {
            host: host.to_owned(),
            port,
        }
    };
    let context =
        infra_transport::prepare_http_context(store, &url, &channel, false, DB_OP_TIMEOUT).await?;
    let mut req = context
        .request(reqwest::Method::POST)
        .header("Content-Type", "text/plain; charset=utf-8")
        .body(sql.trim().to_string());
    if !rec.username.trim().is_empty() {
        req = req.header("X-ClickHouse-User", rec.username.trim());
    }
    if !password.is_empty() {
        req = req.header("X-ClickHouse-Key", password);
    }

    let resp = req
        .send()
        .await
        .map_err(|e| format!("ClickHouse HTTP 请求失败：{e}"))?;
    let status = resp.status();
    let body = resp
        .text()
        .await
        .map_err(|e| format!("读取 ClickHouse 响应失败：{e}"))?;

    if !status.is_success() {
        let excerpt: String = body.trim().chars().take(600).collect();
        return Err(format!(
            "ClickHouse 错误（HTTP {}）：{excerpt}",
            status.as_u16()
        ));
    }

    let elapsed_ms = started.elapsed().as_millis() as u64;
    let trimmed = body.trim();
    if trimmed.is_empty() {
        return Ok(SqlQueryResult {
            columns: vec![],
            rows: vec![],
            affected_rows: 0,
            elapsed_ms,
            truncated: false,
            message: "执行成功".into(),
            timing: None,
        });
    }

    if let Ok(parsed) = serde_json::from_str::<Value>(trimmed) {
        if let (Some(meta), Some(data)) = (
            parsed.get("meta").and_then(Value::as_array),
            parsed.get("data").and_then(Value::as_array),
        ) {
            let columns: Vec<String> = meta
                .iter()
                .filter_map(|m| m.get("name").and_then(Value::as_str).map(str::to_string))
                .collect();
            let truncated = data.len() > MAX_RESULT_ROWS;
            let rows: Vec<Vec<Option<String>>> = data
                .iter()
                .take(MAX_RESULT_ROWS)
                .map(|row| match row {
                    Value::Object(map) => columns
                        .iter()
                        .map(|c| map.get(c).and_then(json_cell_to_string))
                        .collect(),
                    Value::Array(arr) => arr.iter().map(json_cell_to_string).collect(),
                    other => vec![json_cell_to_string(other)],
                })
                .collect();
            let count = rows.len();
            return Ok(SqlQueryResult {
                columns,
                rows,
                affected_rows: count as u64,
                elapsed_ms,
                truncated,
                message: format!("返回 {count} 行"),
                timing: None,
            });
        }
    }

    // Fallback for plain text responses (e.g., EXPLAIN PLAN)
    let lines: Vec<Vec<Option<String>>> = trimmed
        .lines()
        .take(MAX_RESULT_ROWS)
        .map(|l| vec![Some(l.to_string())])
        .collect();
    let count = lines.len();
    Ok(SqlQueryResult {
        columns: vec!["result".into()],
        rows: lines,
        affected_rows: count as u64,
        elapsed_ms,
        truncated: false,
        message: format!("返回 {count} 行"),
        timing: None,
    })
}

pub async fn execute_query(
    store: &Mutex<Store>,
    rec: &DbConnectionRecord,
    password: &str,
    sql: &str,
) -> Result<SqlQueryResult, String> {
    execute_query_inner(store, rec, password, sql, false).await
}

pub async fn execute_readonly_query(
    store: &Mutex<Store>,
    rec: &DbConnectionRecord,
    password: &str,
    sql: &str,
) -> Result<SqlQueryResult, String> {
    execute_query_inner(store, rec, password, sql, true).await
}

pub async fn test_connection(
    store: &Mutex<Store>,
    rec: &DbConnectionRecord,
    password: &str,
) -> Result<String, String> {
    let res = execute_readonly_query(store, rec, password, "SELECT version() AS ver").await?;
    let ver = res
        .rows
        .first()
        .and_then(|r| r.first())
        .and_then(|v| v.clone())
        .unwrap_or_else(|| "unknown".into());
    Ok(format!("ClickHouse {ver}"))
}

pub async fn list_databases(
    store: &Mutex<Store>,
    rec: &DbConnectionRecord,
    password: &str,
) -> Result<Vec<String>, String> {
    let res = execute_readonly_query(store, rec, password, "SHOW DATABASES").await?;
    Ok(res
        .rows
        .into_iter()
        .filter_map(|r| r.into_iter().next().flatten())
        .collect())
}

pub async fn list_tables(
    store: &Mutex<Store>,
    rec: &DbConnectionRecord,
    password: &str,
) -> Result<Vec<String>, String> {
    let sql = if rec.database_name.trim().is_empty() {
        "SHOW TABLES".to_string()
    } else {
        format!("SHOW TABLES FROM {}", quote_mysql_ident(&rec.database_name)?)
    };
    let res = execute_readonly_query(store, rec, password, &sql).await?;
    Ok(res
        .rows
        .into_iter()
        .filter_map(|r| r.into_iter().next().flatten())
        .collect())
}

pub async fn describe_table(
    store: &Mutex<Store>,
    rec: &DbConnectionRecord,
    password: &str,
    table: &str,
) -> Result<Vec<SqlTableColumn>, String> {
    let target = if rec.database_name.trim().is_empty() {
        quote_mysql_ident(table)?
    } else {
        format!(
            "{}.{}",
            quote_mysql_ident(&rec.database_name)?,
            quote_mysql_ident(table)?
        )
    };
    let res =
        execute_readonly_query(store, rec, password, &format!("DESCRIBE TABLE {target}")).await?;
    Ok(res
        .rows
        .into_iter()
        .map(|r| {
            let name = r.first().and_then(|v| v.clone()).unwrap_or_default();
            let data_type = r.get(1).and_then(|v| v.clone()).unwrap_or_default();
            let default_type = r.get(2).and_then(|v| v.clone()).unwrap_or_default();
            let default_expr = r.get(3).and_then(|v| v.clone());
            SqlTableColumn {
                name,
                nullable: data_type.starts_with("Nullable("),
                data_type,
                primary_key: false,
                default_value: default_expr.filter(|s| !s.is_empty()),
                extra: default_type,
            }
        })
        .collect())
}

#[allow(clippy::too_many_arguments)]
pub async fn read_table(
    store: &Mutex<Store>,
    rec: &DbConnectionRecord,
    password: &str,
    table: &str,
    limit: u64,
    offset: u64,
    order_by: Option<&str>,
    order_desc: bool,
) -> Result<SqlTablePage, String> {
    let started = Instant::now();
    let columns = describe_table(store, rec, password, table).await?;
    let target = if rec.database_name.trim().is_empty() {
        quote_mysql_ident(table)?
    } else {
        format!(
            "{}.{}",
            quote_mysql_ident(&rec.database_name)?,
            quote_mysql_ident(table)?
        )
    };
    let count_res = execute_readonly_query(
        store,
        rec,
        password,
        &format!("SELECT count() AS c FROM {target}"),
    )
    .await?;
    let total_rows = count_res
        .rows
        .first()
        .and_then(|r| r.first())
        .and_then(|v| v.as_deref())
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(0);

    let order_clause = match order_by {
        Some(col) => format!(
            " ORDER BY {} {}",
            quote_mysql_ident(col)?,
            if order_desc { "DESC" } else { "ASC" }
        ),
        None => String::new(),
    };
    let data_res = execute_readonly_query(
        store,
        rec,
        password,
        &format!("SELECT * FROM {target}{order_clause} LIMIT {limit} OFFSET {offset}"),
    )
    .await?;

    Ok(SqlTablePage {
        table: table.to_string(),
        columns,
        rows: data_res.rows,
        total_rows,
        limit,
        offset,
        elapsed_ms: started.elapsed().as_millis() as u64,
    })
}
