//! Compare only the business fields selected by the caller, after SQL result redaction.
use super::{fnv1a_hex, WatchConfig, WatchSample};
use crate::sql_client::{readonly_guard::is_sensitive_column_name, SqlQueryResult};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashSet};

const MAX_SNAPSHOT_BYTES: usize = 512 * 1024;
const MAX_EXAMPLES: usize = 5;
const MAX_EXAMPLE_BYTES: usize = 12 * 1024;
type Row = Vec<Option<String>>;
type Key = Vec<String>;

#[derive(Clone, Debug)]
pub(super) struct Snapshot {
    key_columns: Vec<String>,
    columns: Vec<String>,
    rows: BTreeMap<Key, Row>,
}

impl Snapshot {
    /// Keep accurate totals, but never duplicate the full prior result in the event history.
    pub(super) fn changes_since(&self, previous: &Self) -> Value {
        if previous.columns != self.columns {
            return json!({"schemaChanged": true, "columns": self.columns});
        }
        let mut changes = Vec::new();
        let (mut added, mut updated, mut removed) = (0, 0, 0);
        let mut remaining = MAX_EXAMPLE_BYTES;
        let mut record = |kind: &str, key: &Key, before: Option<&Row>, after: Option<&Row>| {
            if changes.len() < MAX_EXAMPLES {
                let bytes = key.iter().map(String::len).sum::<usize>()
                    + before.map_or(0, row_bytes)
                    + after.map_or(0, row_bytes);
                if bytes <= remaining {
                    remaining -= bytes;
                    changes.push(json!({"kind":kind, "key":key, "before":before, "after":after}));
                }
            }
        };
        for (key, row) in &self.rows {
            match previous.rows.get(key) {
                None => {
                    added += 1;
                    record("added", key, None, Some(row));
                }
                Some(old) if old != row => {
                    updated += 1;
                    record("updated", key, Some(old), Some(row));
                }
                _ => {}
            }
        }
        for (key, row) in &previous.rows {
            if !self.rows.contains_key(key) {
                removed += 1;
                record("removed", key, Some(row), None);
            }
        }
        json!({
            "keyColumns":self.key_columns, "columns":self.columns,
            "added":added,"updated":updated,"removed":removed,
            "changes":changes,"truncated":added + updated + removed > changes.len()
        })
    }
}

impl WatchConfig {
    pub(super) fn has_projection(&self) -> bool {
        !self.key_columns.is_empty()
            || !self.watch_columns.is_empty()
            || !self.ignore_columns.is_empty()
            || self.metric_column.is_some()
    }

    pub(super) fn validate_columns(&self) -> Result<(), String> {
        if !self.has_projection() {
            return Ok(());
        }
        if self.kind != "sql" {
            return Err("字段选择只适用于 SQL / Column options require kind=sql".into());
        }
        let mut seen = HashSet::new();
        for name in self
            .key_columns
            .iter()
            .chain(&self.watch_columns)
            .chain(&self.ignore_columns)
        {
            if name.trim().is_empty() || !seen.insert(name) {
                return Err("字段为空、重复或冲突 / Empty, duplicate or conflicting column".into());
            }
        }
        if self
            .key_columns
            .iter()
            .chain(&self.metric_column)
            .any(|name| is_sensitive_column_name(name))
        {
            return Err(
                "敏感列不能用作行键或指标 / Redacted keys and metrics are not supported".into(),
            );
        }
        Ok(())
    }
}

fn column_index(columns: &[String], name: &str) -> Result<usize, String> {
    columns
        .iter()
        .position(|c| c == name)
        .ok_or_else(|| format!("查询结果缺少字段 / Missing result column: {name}"))
}

fn metric_value(rows: &[Row], index: usize) -> Result<Option<f64>, String> {
    let mut max: Option<f64> = None;
    for row in rows {
        let Some(value) = row[index].as_deref() else {
            continue;
        };
        let number = value
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|n| n.is_finite())
            .ok_or("指标列应为数值 / Expected a numeric metric column")?;
        max = Some(max.map_or(number, |v| v.max(number)));
    }
    Ok(max)
}

fn legacy_metric(rows: &[Row]) -> Option<f64> {
    if let [row] = rows {
        if let Some(n) = row
            .iter()
            .flatten()
            .find_map(|v| v.trim().parse::<f64>().ok().filter(|n| n.is_finite()))
        {
            return Some(n);
        }
    }
    Some(rows.len() as f64)
}

fn row_bytes(row: &Row) -> usize {
    row.iter().flatten().map(String::len).sum::<usize>()
}

fn selected_columns(cfg: &WatchConfig, result: &SqlQueryResult) -> Result<Vec<usize>, String> {
    // 截断时不能把未返回的行当成删除。要求调用方缩小范围或先聚合。
    if result.truncated || result.rows.len() > 100 {
        return Err("结果超过 100 行，请先筛选或聚合 / Incomplete snapshot, filter or aggregate to 100 rows".into());
    }
    let columns = &result.columns;
    if columns.iter().collect::<HashSet<_>>().len() != columns.len()
        || result.rows.iter().any(|row| row.len() != columns.len())
    {
        return Err(
            "结果列名重复或行不完整 / Duplicate columns or incomplete row, use SQL aliases".into(),
        );
    }
    let indexes = |names: &[String]| {
        names
            .iter()
            .map(|name| column_index(columns, name))
            .collect::<Result<Vec<_>, _>>()
    };
    let mut display = indexes(&cfg.key_columns)?;
    let ignored = indexes(&cfg.ignore_columns)?;
    if cfg.watch_columns.is_empty() {
        let fields = (0..columns.len())
            .filter(|i| !display.contains(i) && !ignored.contains(i))
            .collect::<Vec<_>>();
        display.extend(fields);
    } else {
        display.extend(indexes(&cfg.watch_columns)?);
    }
    if display.is_empty() {
        return Err("没有可比较的列 / No columns left to compare".into());
    }
    Ok(display)
}

fn keyed_snapshot(columns: &[String], key_count: usize, rows: &[Row]) -> Result<Snapshot, String> {
    let mut indexed = BTreeMap::new();
    for row in rows {
        let key = row[..key_count]
            .iter()
            .cloned()
            .collect::<Option<Key>>()
            .ok_or("行键不能为 NULL / NULL row key")?;
        if indexed.insert(key, row[key_count..].to_vec()).is_some() {
            return Err(
                "行键重复，请使用组合键 / Duplicate row key, choose a unique composite key".into(),
            );
        }
    }
    Ok(Snapshot {
        key_columns: columns[..key_count].to_vec(),
        columns: columns[key_count..].to_vec(),
        rows: indexed,
    })
}

// 比较、计量和展示分别处理。计时字段可不参与比较，仍然按它的最大值告警。
fn project(cfg: &WatchConfig, result: &mut SqlQueryResult) -> Result<Option<f64>, String> {
    let display = selected_columns(cfg, result)?;
    let metric = match cfg.metric_column.as_deref() {
        Some(col) => metric_value(&result.rows, column_index(&result.columns, col)?)?,
        None => None,
    };
    result.columns = display.iter().map(|i| result.columns[*i].clone()).collect();
    let mut bytes = result.columns.iter().map(String::len).sum::<usize>();
    for row in &mut result.rows {
        *row = display.iter().map(|i| row[*i].take()).collect();
        bytes += row_bytes(row);
        if bytes > MAX_SNAPSHOT_BYTES {
            return Err(
                "比较数据过大，请精简列 / Snapshot exceeds 512 KiB, select fewer columns".into(),
            );
        }
    }
    if !cfg.key_columns.is_empty() {
        result.rows.sort_unstable();
    }
    Ok(match cfg.metric_column {
        Some(_) => metric,
        None if cfg.key_columns.is_empty() => legacy_metric(&result.rows),
        None => Some(result.rows.len() as f64),
    })
}

pub(super) fn sample(
    cfg: &WatchConfig,
    name: &str,
    mut res: SqlQueryResult,
) -> Result<WatchSample, String> {
    let numeric_value = if cfg.has_projection() {
        project(cfg, &mut res)?
    } else {
        legacy_metric(&res.rows)
    };
    let snapshot = if cfg.key_columns.is_empty() {
        None
    } else {
        Some(keyed_snapshot(
            &res.columns,
            cfg.key_columns.len(),
            &res.rows,
        )?)
    };
    let fingerprint =
        fnv1a_hex(&serde_json::to_string(&(&res.columns, &res.rows)).map_err(|e| e.to_string())?);
    let count = res.rows.len();
    let summary = match numeric_value {
        Some(v)
            if count == 1
                && res.columns.len() == 1
                && cfg.metric_column.is_none()
                && cfg.key_columns.is_empty() =>
        {
            format!("SQL[{name}] {} = {v}", res.columns[0])
        }
        Some(v) => format!("SQL[{name}] 返回 {count} 行，主指标 {v} / {count} rows, metric {v}"),
        None => format!("SQL[{name}] 返回 {count} 行 / {count} rows"),
    };
    let mut bytes = 0;
    let sample_rows: Vec<_> = res
        .rows
        .into_iter()
        .take(MAX_EXAMPLES)
        .take_while(|row| {
            bytes += row_bytes(row);
            bytes <= MAX_EXAMPLE_BYTES
        })
        .collect();
    Ok(WatchSample {
        fingerprint,
        numeric_value,
        anomaly: false,
        summary,
        snapshot,
        detail: json!({
            "connection":name, "rowCount":count, "columns":res.columns, "sampleRows":sample_rows,
            "truncated":res.truncated, "elapsedMs":res.elapsed_ms
        }),
    })
}
