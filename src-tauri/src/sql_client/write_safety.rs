//! Safe SQL write preview, row-limit enforcement, and automatic inverse rollback SQL generation
//! shared by `conch_db_execute` (`preview: true` / pre-flight guard) and `conch_db_tx`.

use super::{
    quote_mysql_ident, quote_mysql_literal, quote_pg_ident, quote_sql_literal, readonly_guard,
    SqlQueryResult,
};
use serde::{Deserialize, Serialize};

pub const DEFAULT_MAX_AFFECTED_ROWS: u64 = 100;
pub const HARD_MAX_AFFECTED_ROWS: u64 = 1000;
const PREVIEW_SAMPLE_LIMIT: usize = 20;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedDml {
    pub kind: String, // "update" | "delete" | "insert" | "other"
    pub table: Option<String>,
    pub where_clause: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StatementWritePreview {
    pub index: usize,
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub table: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub estimated_affected_rows: Option<u64>,
    pub max_affected_rows: u64,
    pub exceeds_limit: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub columns: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub before_rows: Vec<Vec<Option<String>>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rollback_sql: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SqlWritePreviewReport {
    pub preview: bool,
    pub safe_to_execute: bool,
    pub max_affected_rows: u64,
    pub total_estimated_affected_rows: u64,
    pub statements: Vec<StatementWritePreview>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rollback_sql: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub blockers: Vec<String>,
}

/// Strip leading SQL line/block comments and whitespace without touching string literals.
fn strip_leading_comments(raw: &str) -> &str {
    let mut s = raw.trim_start();
    loop {
        if let Some(rest) = s.strip_prefix("--") {
            s = rest.split_once('\n').map(|(_, after)| after).unwrap_or("");
            s = s.trim_start();
        } else if let Some(rest) = s.strip_prefix("/*") {
            s = rest.split_once("*/").map(|(_, after)| after).unwrap_or("");
            s = s.trim_start();
        } else {
            break;
        }
    }
    s
}

/// Find a top-level SQL keyword (outside single/double/backtick quotes and parentheses).
fn find_top_level_keyword(sql: &str, keyword: &str) -> Option<usize> {
    let bytes = sql.as_bytes();
    let kw = keyword.as_bytes();
    let mut i = 0usize;
    let mut depth = 0usize;
    let mut in_single = false;
    let mut in_double = false;
    let mut in_backtick = false;
    while i < bytes.len() {
        let b = bytes[i];
        if in_single {
            if b == b'\\' && i + 1 < bytes.len() {
                i += 2;
                continue;
            }
            if b == b'\'' {
                if bytes.get(i + 1) == Some(&b'\'') {
                    i += 2;
                    continue;
                }
                in_single = false;
            }
            i += 1;
            continue;
        }
        if in_double {
            if b == b'"' {
                in_double = false;
            }
            i += 1;
            continue;
        }
        if in_backtick {
            if b == b'`' {
                in_backtick = false;
            }
            i += 1;
            continue;
        }
        match b {
            b'\'' => {
                in_single = true;
                i += 1;
            }
            b'"' => {
                in_double = true;
                i += 1;
            }
            b'`' => {
                in_backtick = true;
                i += 1;
            }
            b'(' => {
                depth += 1;
                i += 1;
            }
            b')' => {
                depth = depth.saturating_sub(1);
                i += 1;
            }
            _ => {
                if depth == 0 && i + kw.len() <= bytes.len() {
                    let prev_ok = i == 0
                        || !(bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_');
                    let next_ok = i + kw.len() == bytes.len()
                        || !(bytes[i + kw.len()].is_ascii_alphanumeric()
                            || bytes[i + kw.len()] == b'_');
                    if prev_ok
                        && next_ok
                        && bytes[i..i + kw.len()].eq_ignore_ascii_case(kw)
                    {
                        return Some(i);
                    }
                }
                i += 1;
            }
        }
    }
    None
}

fn clean_table_token(raw: &str) -> Option<String> {
    let tok = raw
        .trim()
        .trim_end_matches(';')
        .split_whitespace()
        .next()?
        .trim_matches(|c| c == '`' || c == '"');
    if tok.is_empty() || tok.len() > 128 || tok.chars().any(char::is_control) {
        return None;
    }
    if tok
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-' | '`' | '"'))
    {
        Some(tok.replace(['`', '"'], ""))
    } else {
        None
    }
}

/// Extract DML verb, target table, and top-level `WHERE` predicate (if any).
pub fn parse_dml_statement(raw_sql: &str) -> ParsedDml {
    let s = strip_leading_comments(raw_sql).trim().trim_end_matches(';').trim();
    let upper_prefix: String = s.chars().take(16).collect::<String>().to_ascii_uppercase();

    if upper_prefix.starts_with("UPDATE ") || upper_prefix.starts_with("UPDATE\t") || upper_prefix.starts_with("UPDATE\n") {
        let after_update = s[6..].trim_start();
        let table = clean_table_token(after_update);
        let where_clause = find_top_level_keyword(s, "WHERE").map(|pos| {
            let tail = s[pos + 5..].trim();
            trim_trailing_dml_clauses(tail)
        });
        return ParsedDml {
            kind: "update".into(),
            table,
            where_clause,
        };
    }

    if upper_prefix.starts_with("DELETE ") || upper_prefix.starts_with("DELETE\t") || upper_prefix.starts_with("DELETE\n") {
        let after_delete = s[6..].trim_start();
        let table_src = if let Some(pos) = find_top_level_keyword(after_delete, "FROM") {
            after_delete[pos + 4..].trim_start()
        } else {
            after_delete
        };
        let table = clean_table_token(table_src);
        let where_clause = find_top_level_keyword(s, "WHERE").map(|pos| {
            let tail = s[pos + 5..].trim();
            trim_trailing_dml_clauses(tail)
        });
        return ParsedDml {
            kind: "delete".into(),
            table,
            where_clause,
        };
    }

    if upper_prefix.starts_with("INSERT ") || upper_prefix.starts_with("INSERT\t") || upper_prefix.starts_with("INSERT\n") {
        let after_insert = s[6..].trim_start();
        let table_src = if let Some(pos) = find_top_level_keyword(after_insert, "INTO") {
            after_insert[pos + 4..].trim_start()
        } else {
            after_insert
        };
        let first_part = table_src.split('(').next().unwrap_or(table_src);
        let table = clean_table_token(first_part);
        return ParsedDml {
            kind: "insert".into(),
            table,
            where_clause: None,
        };
    }

    ParsedDml {
        kind: "other".into(),
        table: None,
        where_clause: None,
    }
}

fn trim_trailing_dml_clauses(where_tail: &str) -> String {
    let mut end = where_tail.len();
    for kw in ["RETURNING", "ORDER", "LIMIT"] {
        if let Some(pos) = find_top_level_keyword(where_tail, kw) {
            if pos < end {
                end = pos;
            }
        }
    }
    where_tail[..end].trim().to_string()
}

fn quote_ident_for_dialect(db_type: &str, name: &str) -> Result<String, String> {
    if name.contains('.') {
        let parts: Result<Vec<String>, String> = name
            .split('.')
            .map(|p| quote_ident_for_dialect(db_type, p))
            .collect();
        return Ok(parts?.join("."));
    }
    if db_type == "mysql" {
        quote_mysql_ident(name)
    } else {
        quote_pg_ident(name)
    }
}

fn quote_literal_for_dialect(db_type: &str, val: &Option<String>) -> String {
    if db_type == "mysql" {
        quote_mysql_literal(val)
    } else {
        quote_sql_literal(val)
    }
}

/// Build safe read-only preview queries (`COUNT(*)` and `SELECT * LIMIT 20`) for a parsed UPDATE/DELETE.
pub fn build_preview_queries(
    db_type: &str,
    parsed: &ParsedDml,
) -> Result<Option<(String, String)>, String> {
    if parsed.kind != "update" && parsed.kind != "delete" {
        return Ok(None);
    }
    let Some(ref table) = parsed.table else {
        return Ok(None);
    };
    let Some(ref where_clause) = parsed.where_clause else {
        return Err(format!(
            "安全写入保护：{} 语句针对表 `{table}` 缺少 WHERE 条件，已禁止全表修改/删除。",
            parsed.kind.to_ascii_uppercase()
        ));
    };
    if where_clause.trim().is_empty() {
        return Err(format!(
            "安全写入保护：{} 语句的 WHERE 条件为空，已禁止执行。",
            parsed.kind.to_ascii_uppercase()
        ));
    }
    let qtable = quote_ident_for_dialect(db_type, table)?;
    let count_sql = format!("SELECT COUNT(*) AS cnt FROM {qtable} WHERE {where_clause}");
    let sample_sql = format!(
        "SELECT * FROM {qtable} WHERE {where_clause} LIMIT {PREVIEW_SAMPLE_LIMIT}"
    );
    Ok(Some((count_sql, sample_sql)))
}

/// Generate inverse rollback SQL statements from pre-image rows captured before an UPDATE or DELETE.
pub fn generate_rollback_sql(
    db_type: &str,
    parsed: &ParsedDml,
    columns: &[String],
    rows: &[Vec<Option<String>>],
) -> Vec<String> {
    let Some(ref table) = parsed.table else {
        return Vec::new();
    };
    let Ok(qtable) = quote_ident_for_dialect(db_type, table) else {
        return Vec::new();
    };
    if columns.is_empty() || rows.is_empty() {
        return Vec::new();
    }
    let qcols: Vec<String> = columns
        .iter()
        .filter_map(|c| quote_ident_for_dialect(db_type, c).ok())
        .collect();
    if qcols.len() != columns.len() {
        return Vec::new();
    }

    let mut out = Vec::with_capacity(rows.len());
    match parsed.kind.as_str() {
        "delete" => {
            let col_list = qcols.join(", ");
            for row in rows {
                let vals: Vec<String> = (0..columns.len())
                    .map(|idx| quote_literal_for_dialect(db_type, row.get(idx).unwrap_or(&None)))
                    .collect();
                out.push(format!("INSERT INTO {qtable} ({col_list}) VALUES ({});", vals.join(", ")));
            }
        }
        "update" => {
            // Identify likely primary key column (`id` or `<table>_id` or first column) for concise WHERE.
            let pk_idx = columns
                .iter()
                .position(|c| c.eq_ignore_ascii_case("id"))
                .or_else(|| {
                    let short = table.rsplit('.').next().unwrap_or(table);
                    let cand = format!("{short}_id");
                    columns.iter().position(|c| c.eq_ignore_ascii_case(&cand))
                })
                .unwrap_or(0);
            for row in rows {
                let mut sets = Vec::new();
                for (idx, qcol) in qcols.iter().enumerate().take(columns.len()) {
                    if idx == pk_idx && columns.len() > 1 {
                        continue;
                    }
                    let lit = quote_literal_for_dialect(db_type, row.get(idx).unwrap_or(&None));
                    sets.push(format!("{qcol} = {lit}"));
                }
                let pk_val = row.get(pk_idx).unwrap_or(&None);
                let where_pk = match pk_val {
                    None => format!("{} IS NULL", qcols[pk_idx]),
                    Some(_) => format!(
                        "{} = {}",
                        qcols[pk_idx],
                        quote_literal_for_dialect(db_type, pk_val)
                    ),
                };
                if !sets.is_empty() {
                    out.push(format!(
                        "UPDATE {qtable} SET {} WHERE {where_pk};",
                        sets.join(", ")
                    ));
                }
            }
        }
        _ => {}
    }
    out
}

/// Redact sensitive columns on preview sample rows while preserving column layout.
pub fn redact_preview_sample(columns: &[String], rows: &mut [Vec<Option<String>>]) {
    let mut tmp = SqlQueryResult {
        columns: columns.to_vec(),
        rows: std::mem::take(&mut rows.to_vec()),
        affected_rows: 0,
        elapsed_ms: 0,
        truncated: false,
        message: String::new(),
        timing: None,
    };
    readonly_guard::redact_sensitive_sql_result(&mut tmp);
    for (dst, src) in rows.iter_mut().zip(tmp.rows.into_iter()) {
        *dst = src;
    }
}
