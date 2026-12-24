//! Deep DBA inspection engines for `conch_db_inspect`:
//! - `deadlocks`: Structured MySQL InnoDB deadlock parsing + persistent deduplicated history + PG deadlocks
//! - `replication`: MySQL primary/replica lag & GTID, PG `pg_stat_replication`, Redis Cluster/Sentinel/Replica, MongoDB ReplSet
//! - `indexes`: Redundant left-prefix / duplicate / unused index analysis (MySQL / PostgreSQL / SQLite)
//! - `schema_diff`: Cross-connection table, column, and index diff (MySQL / PostgreSQL / SQLite)

use super::{
    dba::{run_sql_raw, DbaInspectResult, DbaMetricItem},
    deadlocks, load_conn_and_password_async, quote_pg_ident, redis, sqlite, with_network_stream,
};
use crate::store::{DbConnectionRecord, Store};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Mutex,
    time::Instant,
};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct IndexSpec {
    pub table: String,
    pub name: String,
    pub unique: bool,
    pub columns: Vec<String>,
    pub index_type: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RedundantIndexFinding {
    pub table: String,
    pub redundant_index: String,
    pub redundant_columns: Vec<String>,
    pub covered_by_index: String,
    pub covered_by_columns: Vec<String>,
    pub kind: String, // "duplicate" | "left_prefix"
    pub suggestion: String,
}

/// Pure function detecting duplicate and left-prefix redundant indexes on a set of index specs.
/// A unique index is never flagged as redundant against a non-unique index (because it enforces uniqueness).
pub fn find_redundant_indexes(specs: &[IndexSpec]) -> Vec<RedundantIndexFinding> {
    let mut by_table: BTreeMap<&str, Vec<&IndexSpec>> = BTreeMap::new();
    for spec in specs {
        if !spec.columns.is_empty() {
            by_table.entry(spec.table.as_str()).or_default().push(spec);
        }
    }

    let mut findings = Vec::new();
    for (table, list) in by_table {
        for (i, a) in list.iter().enumerate() {
            // Never suggest dropping PRIMARY key.
            if a.name.eq_ignore_ascii_case("PRIMARY") || a.name.ends_with("_pkey") {
                continue;
            }
            for (j, b) in list.iter().enumerate() {
                if i == j {
                    continue;
                }
                // Do not flag a unique index as redundant against a non-unique wider index.
                if a.unique && !b.unique {
                    continue;
                }
                if a.columns.len() > b.columns.len() {
                    continue;
                }
                let is_prefix = a
                    .columns
                    .iter()
                    .zip(b.columns.iter())
                    .all(|(x, y)| x.eq_ignore_ascii_case(y));
                if !is_prefix {
                    continue;
                }
                let is_duplicate = a.columns.len() == b.columns.len();
                // For identical duplicates, emit only once in deterministic order (keep PRIMARY or lexicographically smaller name).
                if is_duplicate {
                    let b_is_pk =
                        b.name.eq_ignore_ascii_case("PRIMARY") || b.name.ends_with("_pkey");
                    if !b_is_pk && a.name < b.name {
                        continue;
                    }
                }
                let kind = if is_duplicate {
                    "duplicate"
                } else {
                    "left_prefix"
                };
                findings.push(RedundantIndexFinding {
                    table: table.to_string(),
                    redundant_index: a.name.clone(),
                    redundant_columns: a.columns.clone(),
                    covered_by_index: b.name.clone(),
                    covered_by_columns: b.columns.clone(),
                    kind: kind.to_string(),
                    suggestion: if is_duplicate {
                        format!(
                            "索引 `{}` 与 `{}` 列完全一致（{}），可评估删除重复索引 `{}` 以降低写入放大。",
                            a.name,
                            b.name,
                            a.columns.join(", "),
                            a.name
                        )
                    } else {
                        format!(
                            "索引 `{}` ({}) 是 `{}` ({}) 的最左前缀，可评估删除 `{}` 以减少写入与存储开销。",
                            a.name,
                            a.columns.join(", "),
                            b.name,
                            b.columns.join(", "),
                            a.name
                        )
                    },
                });
                break;
            }
        }
    }
    findings
}

pub async fn inspect_deadlocks(
    store: &Mutex<Store>,
    rec: &DbConnectionRecord,
    password: &str,
    limit: usize,
    started: Instant,
) -> Result<DbaInspectResult, String> {
    match rec.db_type.as_str() {
        "mysql" => {
            let res = run_sql_raw(store, rec, password, "SHOW ENGINE INNODB STATUS").await?;
            let status_col_idx = res
                .columns
                .iter()
                .position(|c| c.eq_ignore_ascii_case("Status"))
                .unwrap_or(2);
            let raw_status = res
                .rows
                .first()
                .and_then(|r| r.get(status_col_idx))
                .and_then(|v| v.as_deref())
                .unwrap_or("");

            let raw_excerpt = deadlocks::extract_deadlock_section(raw_status);
            let parsed = deadlocks::parse_innodb_deadlock(raw_status);
            let report = deadlocks::merge_deadlock_history(
                store,
                &rec.id,
                parsed,
                raw_excerpt,
                limit,
            );

            let mut metrics = Vec::new();
            let mut rows = Vec::new();
            if let Some(latest) = &report.latest {
                let tbl = match (&latest.schema, &latest.table) {
                    (Some(s), Some(t)) => format!("{s}.{t}"),
                    (None, Some(t)) => t.clone(),
                    _ => "—".into(),
                };
                metrics.push(DbaMetricItem {
                    label: "Latest Deadlock".into(),
                    value: latest.occurred_at.clone(),
                    status: "danger".into(),
                });
                metrics.push(DbaMetricItem {
                    label: "Table / Index".into(),
                    value: format!("{tbl} ({})", latest.index.as_deref().unwrap_or("—")),
                    status: "warn".into(),
                });
                metrics.push(DbaMetricItem {
                    label: "Victim Tx".into(),
                    value: latest.victim_tx.clone(),
                    status: "warn".into(),
                });
                metrics.push(DbaMetricItem {
                    label: "Occurrences".into(),
                    value: latest.occurrence_count.to_string(),
                    status: if latest.occurrence_count > 1 {
                        "danger".into()
                    } else {
                        "warn".into()
                    },
                });
                metrics.push(DbaMetricItem {
                    label: "History Patterns".into(),
                    value: report.history_count.to_string(),
                    status: "neutral".into(),
                });

                for snap in &report.history {
                    let t = match (&snap.schema, &snap.table) {
                        (Some(s), Some(t)) => format!("{s}.{t}"),
                        (None, Some(t)) => t.clone(),
                        _ => "—".into(),
                    };
                    rows.push(vec![
                        Some(snap.last_seen_at.clone()),
                        Some(t),
                        Some(snap.index.clone().unwrap_or_else(|| "—".into())),
                        Some(snap.victim_tx.clone()),
                        Some(snap.occurrence_count.to_string()),
                        Some(snap.correlated_hosts.join(", ")),
                        Some(snap.tx1.sql.chars().take(120).collect()),
                        Some(snap.tx2.sql.chars().take(120).collect()),
                    ]);
                }
            } else {
                metrics.push(DbaMetricItem {
                    label: "Deadlocks".into(),
                    value: "0".into(),
                    status: "ok".into(),
                });
                metrics.push(DbaMetricItem {
                    label: "History Patterns".into(),
                    value: report.history_count.to_string(),
                    status: "neutral".into(),
                });
            }

            let summary = if let Some(latest) = &report.latest {
                format!(
                    "MySQL InnoDB 死锁专项诊断：最近发生于 {}，回滚事务 {}，累计命中 {} 次（历史已保留 {} 类死锁模式）",
                    latest.occurred_at, latest.victim_tx, latest.occurrence_count, report.history_count
                )
            } else {
                "MySQL InnoDB 当前无最新死锁记录（SHOW ENGINE INNODB STATUS 未检出 LATEST DETECTED DEADLOCK）。".into()
            };

            Ok(DbaInspectResult {
                section: "deadlocks".into(),
                db_type: "mysql".into(),
                summary,
                metrics,
                columns: vec![
                    "Last Seen".into(),
                    "Table".into(),
                    "Index".into(),
                    "Victim".into(),
                    "Count".into(),
                    "Hosts".into(),
                    "Tx1 SQL".into(),
                    "Tx2 SQL".into(),
                ],
                rows,
                elapsed_ms: started.elapsed().as_millis() as u64,
                details: Some(serde_json::to_value(&report).unwrap_or_else(|_| json!({}))),
                timing: res.timing,
            })
        }
        "postgres" => {
            let db_stats = run_sql_raw(
                store,
                rec,
                password,
                "SELECT datname, deadlocks, conflicts, COALESCE(stats_reset::text, '') AS stats_reset FROM pg_stat_database WHERE datname NOT LIKE 'template%' ORDER BY deadlocks DESC LIMIT 20",
            )
            .await?;
            let blocked = run_sql_raw(
                store,
                rec,
                password,
                "SELECT a.pid, a.usename, a.datname, array_to_string(pg_blocking_pids(a.pid), ',') AS blocked_by, EXTRACT(EPOCH FROM (now() - a.query_start))::int AS secs, LEFT(a.query, 200) AS query FROM pg_stat_activity a WHERE cardinality(pg_blocking_pids(a.pid)) > 0 ORDER BY secs DESC LIMIT 30",
            )
            .await
            .ok();

            let total_deadlocks: u64 = db_stats
                .rows
                .iter()
                .filter_map(|r| r.get(1).and_then(|v| v.as_deref()).and_then(|s| s.parse::<u64>().ok()))
                .sum();
            let active_blocked = blocked.as_ref().map(|b| b.rows.len()).unwrap_or(0);
            let details = json!({
                "totalDeadlocks": total_deadlocks,
                "activeBlockedSessions": active_blocked,
                "databaseStats": rows_to_objects(&db_stats.columns, &db_stats.rows),
                "currentLockWaits": blocked.as_ref().map(|b| rows_to_objects(&b.columns, &b.rows)).unwrap_or_default(),
            });

            Ok(DbaInspectResult {
                section: "deadlocks".into(),
                db_type: "postgres".into(),
                summary: format!(
                    "PostgreSQL 死锁统计：累计死锁 {total_deadlocks} 次，当前锁等待会话 {active_blocked} 个"
                ),
                metrics: vec![
                    DbaMetricItem {
                        label: "Total Deadlocks".into(),
                        value: total_deadlocks.to_string(),
                        status: if total_deadlocks > 0 { "warn".into() } else { "ok".into() },
                    },
                    DbaMetricItem {
                        label: "Active Lock Waits".into(),
                        value: active_blocked.to_string(),
                        status: if active_blocked > 0 { "danger".into() } else { "ok".into() },
                    },
                ],
                columns: db_stats.columns,
                rows: db_stats.rows,
                elapsed_ms: started.elapsed().as_millis() as u64,
                details: Some(details),
                timing: db_stats.timing,
            })
        }
        "sqlite" => {
            let jm = run_sql_raw(store, rec, password, "PRAGMA journal_mode").await?;
            let bt = run_sql_raw(store, rec, password, "PRAGMA busy_timeout").await?;
            let mode = jm
                .rows
                .first()
                .and_then(|r| r.first())
                .and_then(|v| v.clone())
                .unwrap_or_else(|| "unknown".into());
            let timeout = bt
                .rows
                .first()
                .and_then(|r| r.first())
                .and_then(|v| v.clone())
                .unwrap_or_else(|| "0".into());
            Ok(DbaInspectResult {
                section: "deadlocks".into(),
                db_type: "sqlite".into(),
                summary: format!(
                    "SQLite 单写者锁模式：journal_mode={mode}，busy_timeout={timeout}ms（无行级死锁队列）"
                ),
                metrics: vec![
                    DbaMetricItem {
                        label: "Journal Mode".into(),
                        value: mode.clone(),
                        status: if mode.eq_ignore_ascii_case("wal") {
                            "ok".into()
                        } else {
                            "neutral".into()
                        },
                    },
                    DbaMetricItem {
                        label: "Busy Timeout (ms)".into(),
                        value: timeout.clone(),
                        status: "neutral".into(),
                    },
                ],
                columns: vec!["Setting".into(), "Value".into()],
                rows: vec![
                    vec![Some("journal_mode".into()), Some(mode.clone())],
                    vec![Some("busy_timeout".into()), Some(timeout.clone())],
                ],
                elapsed_ms: started.elapsed().as_millis() as u64,
                details: Some(json!({ "journalMode": mode, "busyTimeoutMs": timeout })),
                timing: jm.timing,
            })
        }
        other => Err(format!("引擎 {other} 暂不支持死锁专项诊断（deadlocks）。")),
    }
}

pub async fn inspect_replication(
    store: &Mutex<Store>,
    rec: &DbConnectionRecord,
    password: &str,
    started: Instant,
) -> Result<DbaInspectResult, String> {
    match rec.db_type.as_str() {
        "mysql" => {
            // Try MySQL 8.0.22+ syntax first, fall back to MySQL 5.7/8.0 legacy syntax.
            let replica_res = match run_sql_raw(store, rec, password, "SHOW REPLICA STATUS").await {
                Ok(r) => Ok(r),
                Err(_) => run_sql_raw(store, rec, password, "SHOW SLAVE STATUS").await,
            };
            let master_res =
                match run_sql_raw(store, rec, password, "SHOW BINARY LOG STATUS").await {
                    Ok(r) => Ok(r),
                    Err(_) => run_sql_raw(store, rec, password, "SHOW MASTER STATUS").await,
                };

            let mut kv: BTreeMap<String, String> = BTreeMap::new();
            let mut timing = None;
            let mut is_replica = false;

            if let Ok(r) = &replica_res {
                timing = r.timing.clone();
                if let Some(first_row) = r.rows.first() {
                    is_replica = true;
                    for (col, val) in r.columns.iter().zip(first_row.iter()) {
                        if let Some(v) = val.as_deref().filter(|s| !s.is_empty()) {
                            kv.insert(col.clone(), v.to_string());
                        }
                    }
                }
            }

            let mut master_kv: BTreeMap<String, String> = BTreeMap::new();
            if let Ok(m) = &master_res {
                if timing.is_none() {
                    timing = m.timing.clone();
                }
                if let Some(first_row) = m.rows.first() {
                    for (col, val) in m.columns.iter().zip(first_row.iter()) {
                        if let Some(v) = val.as_deref().filter(|s| !s.is_empty()) {
                            master_kv.insert(col.clone(), v.to_string());
                        }
                    }
                }
            }

            let pick_any = |keys: &[&str]| -> Option<String> {
                for k in keys {
                    if let Some(v) = kv.get(*k) {
                        return Some(v.clone());
                    }
                }
                None
            };

            let role = if is_replica && !master_kv.is_empty() {
                "replica_with_binlog"
            } else if is_replica {
                "replica"
            } else if !master_kv.is_empty() {
                "primary"
            } else {
                "standalone"
            };

            let io_running = pick_any(&["Replica_IO_Running", "Slave_IO_Running"]);
            let sql_running = pick_any(&["Replica_SQL_Running", "Slave_SQL_Running"]);
            let seconds_behind = pick_any(&["Seconds_Behind_Source", "Seconds_Behind_Master"]);
            let source_host = pick_any(&["Source_Host", "Master_Host"]);
            let last_io_err = pick_any(&["Last_IO_Error"]);
            let last_sql_err = pick_any(&["Last_SQL_Error"]);

            let mut metrics = vec![DbaMetricItem {
                label: "Role".into(),
                value: role.into(),
                status: "neutral".into(),
            }];
            if is_replica {
                let io_ok = io_running.as_deref() == Some("Yes");
                let sql_ok = sql_running.as_deref() == Some("Yes");
                let lag_secs = seconds_behind.as_deref().and_then(|s| s.parse::<u64>().ok());
                metrics.push(DbaMetricItem {
                    label: "IO Running".into(),
                    value: io_running.clone().unwrap_or_else(|| "—".into()),
                    status: if io_ok { "ok".into() } else { "danger".into() },
                });
                metrics.push(DbaMetricItem {
                    label: "SQL Running".into(),
                    value: sql_running.clone().unwrap_or_else(|| "—".into()),
                    status: if sql_ok { "ok".into() } else { "danger".into() },
                });
                metrics.push(DbaMetricItem {
                    label: "Lag (sec)".into(),
                    value: seconds_behind.clone().unwrap_or_else(|| "NULL".into()),
                    status: match lag_secs {
                        Some(0..=5) => "ok".into(),
                        Some(6..=30) => "warn".into(),
                        _ => "danger".into(),
                    },
                });
            } else if let Some(file) = master_kv.get("File") {
                metrics.push(DbaMetricItem {
                    label: "Binlog File".into(),
                    value: file.clone(),
                    status: "ok".into(),
                });
                if let Some(pos) = master_kv.get("Position") {
                    metrics.push(DbaMetricItem {
                        label: "Binlog Pos".into(),
                        value: pos.clone(),
                        status: "neutral".into(),
                    });
                }
            }

            let mut rows: Vec<Vec<Option<String>>> = Vec::new();
            for (k, v) in &kv {
                rows.push(vec![Some(format!("replica.{k}")), Some(v.clone())]);
            }
            for (k, v) in &master_kv {
                rows.push(vec![Some(format!("primary.{k}")), Some(v.clone())]);
            }

            let details = json!({
                "role": role,
                "sourceHost": source_host,
                "ioRunning": io_running,
                "sqlRunning": sql_running,
                "secondsBehind": seconds_behind,
                "lastIoError": last_io_err,
                "lastSqlError": last_sql_err,
                "replicaStatus": kv,
                "primaryBinlog": master_kv,
            });

            Ok(DbaInspectResult {
                section: "replication".into(),
                db_type: "mysql".into(),
                summary: format!("MySQL 主从复制状态（角色：{role}）"),
                metrics,
                columns: vec!["Field".into(), "Value".into()],
                rows,
                elapsed_ms: started.elapsed().as_millis() as u64,
                details: Some(details),
                timing,
            })
        }
        "postgres" => {
            let recovery = run_sql_raw(
                store,
                rec,
                password,
                "SELECT pg_is_in_recovery() AS in_recovery, COALESCE(pg_last_xact_replay_timestamp()::text, '') AS last_replay",
            )
            .await?;
            let in_recovery = recovery
                .rows
                .first()
                .and_then(|r| r.first())
                .and_then(|v| v.as_deref())
                .is_some_and(|v| v.eq_ignore_ascii_case("t") || v.eq_ignore_ascii_case("true"));
            let last_replay = recovery
                .rows
                .first()
                .and_then(|r| r.get(1))
                .and_then(|v| v.clone())
                .unwrap_or_default();

            let repl = run_sql_raw(
                store,
                rec,
                password,
                "SELECT COALESCE(client_addr::text, '') AS client_addr, usename, application_name, state, sync_state, COALESCE(pg_wal_lsn_diff(pg_current_wal_lsn(), replay_lsn)::text, '') AS replay_lag_bytes, COALESCE(replay_lag::text, '') AS replay_lag FROM pg_stat_replication",
            )
            .await
            .ok();

            let role = if in_recovery {
                "replica"
            } else if repl.as_ref().is_some_and(|r| !r.rows.is_empty()) {
                "primary"
            } else {
                "standalone"
            };
            let replica_count = repl.as_ref().map(|r| r.rows.len()).unwrap_or(0);
            let details = json!({
                "role": role,
                "inRecovery": in_recovery,
                "lastReplayTimestamp": last_replay,
                "replicaCount": replica_count,
                "replicas": repl.as_ref().map(|r| rows_to_objects(&r.columns, &r.rows)).unwrap_or_default(),
            });
            let (columns, rows) = match repl {
                Some(r) if !r.rows.is_empty() => (r.columns, r.rows),
                _ => (recovery.columns, recovery.rows),
            };
            Ok(DbaInspectResult {
                section: "replication".into(),
                db_type: "postgres".into(),
                summary: format!("PostgreSQL 复制状态（角色：{role}，下游副本：{replica_count}）"),
                metrics: vec![
                    DbaMetricItem {
                        label: "Role".into(),
                        value: role.into(),
                        status: "neutral".into(),
                    },
                    DbaMetricItem {
                        label: "Replicas".into(),
                        value: replica_count.to_string(),
                        status: if replica_count > 0 || in_recovery {
                            "ok".into()
                        } else {
                            "neutral".into()
                        },
                    },
                ],
                columns,
                rows,
                elapsed_ms: started.elapsed().as_millis() as u64,
                details: Some(details),
                timing: recovery.timing,
            })
        }
        "redis" => inspect_redis_replication(store, rec, password, started).await,
        "mongodb" => {
            let r = rec.clone();
            let pwd = password.to_string();
            let repl_res = with_network_stream(store, rec, move |stream| async move {
                super::mongodb::run_command(stream, &r, &pwd, json!({ "replSetGetStatus": 1 }))
                    .await
            })
            .await;

            let (role, output) = match repl_res {
                Ok(res) => ("replica_set", res.output),
                Err(_) => {
                    let r2 = rec.clone();
                    let pwd2 = password.to_string();
                    let hello = with_network_stream(store, rec, move |stream| async move {
                        super::mongodb::run_command(stream, &r2, &pwd2, json!({ "hello": 1 })).await
                    })
                    .await?;
                    ("standalone_or_hello", hello.output)
                }
            };
            let rows: Vec<Vec<Option<String>>> = output
                .as_object()
                .into_iter()
                .flat_map(|m| m.iter())
                .take(60)
                .map(|(k, v)| {
                    vec![
                        Some(k.clone()),
                        Some(v.to_string().chars().take(240).collect()),
                    ]
                })
                .collect();
            Ok(DbaInspectResult {
                section: "replication".into(),
                db_type: "mongodb".into(),
                summary: format!("MongoDB 复制集/拓扑状态（模式：{role}）"),
                metrics: vec![DbaMetricItem {
                    label: "Topology".into(),
                    value: role.into(),
                    status: "neutral".into(),
                }],
                columns: vec!["Key".into(), "Value".into()],
                rows,
                elapsed_ms: started.elapsed().as_millis() as u64,
                details: Some(output),
                timing: None,
            })
        }
        other => Err(format!("引擎 {other} 暂不支持主从复制诊断（replication）。")),
    }
}

async fn inspect_redis_replication(
    store: &Mutex<Store>,
    rec: &DbConnectionRecord,
    password: &str,
    started: Instant,
) -> Result<DbaInspectResult, String> {
    let r = rec.clone();
    let pwd = password.to_string();
    let info_repl = with_network_stream(store, rec, move |stream| async move {
        redis::execute_command(stream, &r, &pwd, 0, "INFO replication").await
    })
    .await?;

    let mut kv: BTreeMap<String, String> = BTreeMap::new();
    for line in info_repl.output.lines() {
        let l = line.trim();
        if l.is_empty() || l.starts_with('#') {
            continue;
        }
        if let Some((k, v)) = l.split_once(':') {
            kv.insert(k.trim().to_string(), v.trim().to_string());
        }
    }

    // Best-effort CLUSTER INFO probe (safe read-only; ignored on non-cluster instances).
    let r2 = rec.clone();
    let pwd2 = password.to_string();
    let cluster_kv = match with_network_stream(store, rec, move |stream| async move {
        redis::execute_command(stream, &r2, &pwd2, 0, "CLUSTER INFO").await
    })
    .await
    {
        Ok(c) if !c.output.to_ascii_lowercase().contains("cluster support disabled") => {
            let mut m = BTreeMap::new();
            for line in c.output.lines() {
                if let Some((k, v)) = line.trim().split_once(':') {
                    m.insert(k.trim().to_string(), v.trim().to_string());
                }
            }
            Some(m)
        }
        _ => None,
    };

    let role = kv.get("role").cloned().unwrap_or_else(|| "unknown".into());
    let connected_slaves = kv
        .get("connected_slaves")
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(0);
    let topology = if cluster_kv.as_ref().is_some_and(|c| !c.is_empty()) {
        "cluster"
    } else if role.eq_ignore_ascii_case("sentinel") {
        "sentinel"
    } else if role.eq_ignore_ascii_case("slave")
        || role.eq_ignore_ascii_case("replica")
        || connected_slaves > 0
    {
        "master_replica"
    } else {
        "standalone"
    };

    let master_link_status = kv.get("master_link_status").cloned();
    let master_offset = kv
        .get("master_repl_offset")
        .and_then(|s| s.parse::<i64>().ok());

    // Parse slave0:ip=...,port=...,state=online,offset=...,lag=0
    let mut replicas: Vec<Value> = Vec::new();
    for (k, v) in &kv {
        if k.starts_with("slave") && k[5..].chars().all(|c| c.is_ascii_digit()) {
            let mut fields = serde_json::Map::new();
            fields.insert("slot".into(), json!(k));
            for part in v.split(',') {
                if let Some((fk, fv)) = part.split_once('=') {
                    fields.insert(fk.trim().to_string(), json!(fv.trim()));
                }
            }
            if let (Some(m_off), Some(s_off)) = (
                master_offset,
                fields
                    .get("offset")
                    .and_then(Value::as_str)
                    .and_then(|s| s.parse::<i64>().ok()),
            ) {
                fields.insert("offsetLagBytes".into(), json!((m_off - s_off).max(0)));
            }
            replicas.push(Value::Object(fields));
        }
    }

    let mut metrics = vec![
        DbaMetricItem {
            label: "Topology".into(),
            value: topology.into(),
            status: "neutral".into(),
        },
        DbaMetricItem {
            label: "Role".into(),
            value: role.clone(),
            status: "neutral".into(),
        },
        DbaMetricItem {
            label: "Connected Replicas".into(),
            value: connected_slaves.to_string(),
            status: "neutral".into(),
        },
    ];
    if let Some(link) = &master_link_status {
        metrics.push(DbaMetricItem {
            label: "Master Link".into(),
            value: link.clone(),
            status: if link == "up" { "ok".into() } else { "danger".into() },
        });
    }
    if let Some(ckv) = &cluster_kv {
        if let Some(st) = ckv.get("cluster_state") {
            metrics.push(DbaMetricItem {
                label: "Cluster State".into(),
                value: st.clone(),
                status: if st == "ok" { "ok".into() } else { "danger".into() },
            });
        }
    }

    let mut rows: Vec<Vec<Option<String>>> = kv
        .iter()
        .map(|(k, v)| vec![Some(k.clone()), Some(v.clone())])
        .collect();
    if let Some(ckv) = &cluster_kv {
        for (k, v) in ckv {
            rows.push(vec![Some(format!("cluster.{k}")), Some(v.clone())]);
        }
    }

    let details = json!({
        "topology": topology,
        "role": role,
        "connectedReplicas": connected_slaves,
        "masterLinkStatus": master_link_status,
        "masterReplOffset": master_offset,
        "replicas": replicas,
        "clusterInfo": cluster_kv,
        "replicationInfo": kv,
    });

    Ok(DbaInspectResult {
        section: "replication".into(),
        db_type: "redis".into(),
        summary: format!("Redis 集群/主从诊断（拓扑：{topology}，角色：{role}）"),
        metrics,
        columns: vec!["Key".into(), "Value".into()],
        rows,
        elapsed_ms: started.elapsed().as_millis() as u64,
        details: Some(details),
        timing: None,
    })
}

pub async fn inspect_indexes(
    store: &Mutex<Store>,
    rec: &DbConnectionRecord,
    password: &str,
    limit: usize,
    started: Instant,
) -> Result<DbaInspectResult, String> {
    let cap = limit.clamp(5, 50);
    match rec.db_type.as_str() {
        "mysql" => {
            let db_filter = if rec.database_name.trim().is_empty() {
                "TABLE_SCHEMA NOT IN ('information_schema','mysql','performance_schema','sys')"
                    .to_string()
            } else {
                format!(
                    "TABLE_SCHEMA = '{}'",
                    rec.database_name.replace('\'', "''")
                )
            };
            let stats_sql = format!(
                "SELECT TABLE_SCHEMA, TABLE_NAME, INDEX_NAME, NON_UNIQUE, SEQ_IN_INDEX, COLUMN_NAME, INDEX_TYPE, COALESCE(CARDINALITY, 0) AS CARDINALITY \
                 FROM information_schema.STATISTICS \
                 WHERE {db_filter} \
                 ORDER BY TABLE_SCHEMA, TABLE_NAME, INDEX_NAME, SEQ_IN_INDEX LIMIT 4000"
            );
            let res = run_sql_raw(store, rec, password, &stats_sql).await?;

            let mut grouped: BTreeMap<(String, String), IndexSpec> = BTreeMap::new();
            for row in &res.rows {
                let schema = cell(row, 0);
                let table = cell(row, 1);
                let idx_name = cell(row, 2);
                let non_unique = cell(row, 3) != "0";
                let col_name = cell(row, 5);
                let idx_type = cell(row, 6);
                let full_table = if schema.is_empty() {
                    table
                } else {
                    format!("{schema}.{table}")
                };
                let entry = grouped
                    .entry((full_table.clone(), idx_name.clone()))
                    .or_insert_with(|| IndexSpec {
                        table: full_table,
                        name: idx_name,
                        unique: !non_unique,
                        columns: Vec::new(),
                        index_type: idx_type,
                    });
                if !col_name.is_empty() {
                    entry.columns.push(col_name);
                }
            }
            let specs: Vec<IndexSpec> = grouped.into_values().collect();
            let redundant = find_redundant_indexes(&specs);

            // Best-effort unused indexes from performance_schema (gracefully skipped if restricted).
            let unused_sql = if rec.database_name.trim().is_empty() {
                "SELECT OBJECT_SCHEMA, OBJECT_NAME, INDEX_NAME, COUNT_STAR \
                 FROM performance_schema.table_io_waits_summary_by_index_usage \
                 WHERE INDEX_NAME IS NOT NULL AND INDEX_NAME <> 'PRIMARY' AND COUNT_STAR = 0 \
                   AND OBJECT_SCHEMA NOT IN ('mysql','performance_schema','sys','information_schema') \
                 LIMIT 50"
                    .to_string()
            } else {
                format!(
                    "SELECT OBJECT_SCHEMA, OBJECT_NAME, INDEX_NAME, COUNT_STAR \
                     FROM performance_schema.table_io_waits_summary_by_index_usage \
                     WHERE INDEX_NAME IS NOT NULL AND INDEX_NAME <> 'PRIMARY' AND COUNT_STAR = 0 \
                       AND OBJECT_SCHEMA = '{}' \
                     LIMIT 50",
                    rec.database_name.replace('\'', "''")
                )
            };
            let unused_rows: Vec<Value> = run_sql_raw(store, rec, password, &unused_sql)
                .await
                .map(|u| rows_to_objects(&u.columns, &u.rows))
                .unwrap_or_default();

            let mut rows = Vec::new();
            for f in redundant.iter().take(cap) {
                rows.push(vec![
                    Some(f.table.clone()),
                    Some(f.redundant_index.clone()),
                    Some(f.kind.clone()),
                    Some(f.redundant_columns.join(", ")),
                    Some(format!(
                        "{} ({})",
                        f.covered_by_index,
                        f.covered_by_columns.join(", ")
                    )),
                ]);
            }

            let details = json!({
                "totalIndexes": specs.len(),
                "redundantCount": redundant.len(),
                "unusedCount": unused_rows.len(),
                "redundantIndexes": redundant,
                "unusedIndexes": unused_rows,
            });

            Ok(DbaInspectResult {
                section: "indexes".into(),
                db_type: "mysql".into(),
                summary: format!(
                    "MySQL 索引健康分析：扫描 {} 个索引，发现 {} 个冗余/重复索引、{} 个未命中索引",
                    specs.len(),
                    redundant.len(),
                    unused_rows.len()
                ),
                metrics: vec![
                    DbaMetricItem {
                        label: "Total Indexes".into(),
                        value: specs.len().to_string(),
                        status: "neutral".into(),
                    },
                    DbaMetricItem {
                        label: "Redundant".into(),
                        value: redundant.len().to_string(),
                        status: if redundant.is_empty() { "ok".into() } else { "warn".into() },
                    },
                    DbaMetricItem {
                        label: "Unused (P_S)".into(),
                        value: unused_rows.len().to_string(),
                        status: if unused_rows.is_empty() { "ok".into() } else { "warn".into() },
                    },
                ],
                columns: vec![
                    "Table".into(),
                    "Redundant Index".into(),
                    "Kind".into(),
                    "Columns".into(),
                    "Covered By".into(),
                ],
                rows,
                elapsed_ms: started.elapsed().as_millis() as u64,
                details: Some(details),
                timing: res.timing,
            })
        }
        "postgres" => {
            let unused_res = run_sql_raw(
                store,
                rec,
                password,
                "SELECT s.schemaname, s.relname AS table_name, s.indexrelname AS index_name, s.idx_scan, \
                        pg_size_pretty(pg_relation_size(s.indexrelid)) AS index_size, i.indisunique, i.indisprimary \
                 FROM pg_stat_user_indexes s \
                 JOIN pg_index i ON i.indexrelid = s.indexrelid \
                 WHERE s.idx_scan = 0 AND NOT i.indisprimary AND NOT i.indisunique \
                 ORDER BY pg_relation_size(s.indexrelid) DESC LIMIT 50",
            )
            .await?;

            let unused_objs = rows_to_objects(&unused_res.columns, &unused_res.rows);
            Ok(DbaInspectResult {
                section: "indexes".into(),
                db_type: "postgres".into(),
                summary: format!(
                    "PostgreSQL 索引健康分析：发现 {} 个零扫描非唯一索引",
                    unused_res.rows.len()
                ),
                metrics: vec![DbaMetricItem {
                    label: "Unused Indexes".into(),
                    value: unused_res.rows.len().to_string(),
                    status: if unused_res.rows.is_empty() {
                        "ok".into()
                    } else {
                        "warn".into()
                    },
                }],
                columns: unused_res.columns,
                rows: unused_res.rows,
                elapsed_ms: started.elapsed().as_millis() as u64,
                details: Some(json!({ "unusedIndexes": unused_objs })),
                timing: unused_res.timing,
            })
        }
        "sqlite" => {
            let path = rec.file_path.clone();
            let specs = tokio::task::spawn_blocking(move || load_sqlite_indexes(&path))
                .await
                .map_err(|e| e.to_string())??;
            let redundant = find_redundant_indexes(&specs);
            let rows = redundant
                .iter()
                .take(cap)
                .map(|f| {
                    vec![
                        Some(f.table.clone()),
                        Some(f.redundant_index.clone()),
                        Some(f.kind.clone()),
                        Some(f.redundant_columns.join(", ")),
                        Some(format!(
                            "{} ({})",
                            f.covered_by_index,
                            f.covered_by_columns.join(", ")
                        )),
                    ]
                })
                .collect();
            Ok(DbaInspectResult {
                section: "indexes".into(),
                db_type: "sqlite".into(),
                summary: format!(
                    "SQLite 索引健康分析：扫描 {} 个索引，发现 {} 个冗余/重复索引",
                    specs.len(),
                    redundant.len()
                ),
                metrics: vec![
                    DbaMetricItem {
                        label: "Total Indexes".into(),
                        value: specs.len().to_string(),
                        status: "neutral".into(),
                    },
                    DbaMetricItem {
                        label: "Redundant".into(),
                        value: redundant.len().to_string(),
                        status: if redundant.is_empty() { "ok".into() } else { "warn".into() },
                    },
                ],
                columns: vec![
                    "Table".into(),
                    "Redundant Index".into(),
                    "Kind".into(),
                    "Columns".into(),
                    "Covered By".into(),
                ],
                rows,
                elapsed_ms: started.elapsed().as_millis() as u64,
                details: Some(json!({
                    "totalIndexes": specs.len(),
                    "redundantCount": redundant.len(),
                    "redundantIndexes": redundant,
                    "indexes": specs,
                })),
                timing: None,
            })
        }
        other => Err(format!("引擎 {other} 暂不支持索引分析（indexes）。")),
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct ColSpec {
    data_type: String,
    nullable: bool,
    default_value: String,
}

#[derive(Debug, Clone, Default)]
struct TableSchema {
    columns: BTreeMap<String, ColSpec>,
    indexes: BTreeMap<String, IndexSpec>,
}

pub async fn inspect_schema_diff(
    store: &Mutex<Store>,
    source_rec: &DbConnectionRecord,
    source_password: &str,
    compare_connection_id: &str,
    database: Option<String>,
    started: Instant,
) -> Result<DbaInspectResult, String> {
    let (mut target_rec, target_password) =
        load_conn_and_password_async(store, compare_connection_id).await?;
    if let Some(db) = database.filter(|s| !s.trim().is_empty()) {
        if target_rec.database_name.trim().is_empty() {
            target_rec.database_name = db;
        }
    }

    let (src_schema, dst_schema) = tokio::try_join!(
        load_schema_snapshot(store, source_rec, source_password),
        load_schema_snapshot(store, &target_rec, &target_password)
    )?;

    let all_tables: BTreeSet<String> = src_schema
        .keys()
        .chain(dst_schema.keys())
        .cloned()
        .collect();

    let mut missing_in_target: Vec<String> = Vec::new();
    let mut extra_in_target: Vec<String> = Vec::new();
    let mut column_diffs: Vec<Value> = Vec::new();
    let mut index_diffs: Vec<Value> = Vec::new();
    let mut rows: Vec<Vec<Option<String>>> = Vec::new();

    for tbl in all_tables {
        match (src_schema.get(&tbl), dst_schema.get(&tbl)) {
            (Some(_), None) => {
                missing_in_target.push(tbl.clone());
                rows.push(vec![
                    Some("table".into()),
                    Some(tbl),
                    Some("—".into()),
                    Some("missing_in_target".into()),
                    Some("仅源库存在".into()),
                ]);
            }
            (None, Some(_)) => {
                extra_in_target.push(tbl.clone());
                rows.push(vec![
                    Some("table".into()),
                    Some(tbl),
                    Some("—".into()),
                    Some("extra_in_target".into()),
                    Some("仅目标库存在".into()),
                ]);
            }
            (Some(s_tbl), Some(d_tbl)) => {
                let all_cols: BTreeSet<&String> = s_tbl
                    .columns
                    .keys()
                    .chain(d_tbl.columns.keys())
                    .collect();
                for col in all_cols {
                    match (s_tbl.columns.get(col), d_tbl.columns.get(col)) {
                        (Some(sc), None) => {
                            column_diffs.push(json!({
                                "table": tbl, "column": col, "kind": "missing_in_target",
                                "source": sc, "target": null
                            }));
                            rows.push(vec![
                                Some("column".into()),
                                Some(tbl.clone()),
                                Some(col.clone()),
                                Some("missing_in_target".into()),
                                Some(format!("source: {}", sc.data_type)),
                            ]);
                        }
                        (None, Some(dc)) => {
                            column_diffs.push(json!({
                                "table": tbl, "column": col, "kind": "extra_in_target",
                                "source": null, "target": dc
                            }));
                            rows.push(vec![
                                Some("column".into()),
                                Some(tbl.clone()),
                                Some(col.clone()),
                                Some("extra_in_target".into()),
                                Some(format!("target: {}", dc.data_type)),
                            ]);
                        }
                        (Some(sc), Some(dc)) if sc != dc => {
                            let kind = if !sc.data_type.eq_ignore_ascii_case(&dc.data_type) {
                                "type_mismatch"
                            } else if sc.nullable != dc.nullable {
                                "nullable_mismatch"
                            } else {
                                "default_mismatch"
                            };
                            column_diffs.push(json!({
                                "table": tbl, "column": col, "kind": kind,
                                "source": sc, "target": dc
                            }));
                            rows.push(vec![
                                Some("column".into()),
                                Some(tbl.clone()),
                                Some(col.clone()),
                                Some(kind.into()),
                                Some(format!(
                                    "{} (null={}) vs {} (null={})",
                                    sc.data_type, sc.nullable, dc.data_type, dc.nullable
                                )),
                            ]);
                        }
                        _ => {}
                    }
                }

                let all_idxs: BTreeSet<&String> = s_tbl
                    .indexes
                    .keys()
                    .chain(d_tbl.indexes.keys())
                    .collect();
                for idx in all_idxs {
                    match (s_tbl.indexes.get(idx), d_tbl.indexes.get(idx)) {
                        (Some(si), None) => {
                            index_diffs.push(json!({
                                "table": tbl, "index": idx, "kind": "missing_in_target",
                                "source": si, "target": null
                            }));
                            rows.push(vec![
                                Some("index".into()),
                                Some(tbl.clone()),
                                Some(idx.clone()),
                                Some("missing_in_target".into()),
                                Some(si.columns.join(", ")),
                            ]);
                        }
                        (None, Some(di)) => {
                            index_diffs.push(json!({
                                "table": tbl, "index": idx, "kind": "extra_in_target",
                                "source": null, "target": di
                            }));
                            rows.push(vec![
                                Some("index".into()),
                                Some(tbl.clone()),
                                Some(idx.clone()),
                                Some("extra_in_target".into()),
                                Some(di.columns.join(", ")),
                            ]);
                        }
                        (Some(si), Some(di))
                            if si.columns != di.columns || si.unique != di.unique =>
                        {
                            index_diffs.push(json!({
                                "table": tbl, "index": idx, "kind": "definition_mismatch",
                                "source": si, "target": di
                            }));
                            rows.push(vec![
                                Some("index".into()),
                                Some(tbl.clone()),
                                Some(idx.clone()),
                                Some("definition_mismatch".into()),
                                Some(format!(
                                    "({}) vs ({})",
                                    si.columns.join(", "),
                                    di.columns.join(", ")
                                )),
                            ]);
                        }
                        _ => {}
                    }
                }
            }
            (None, None) => {}
        }
    }

    let total_diffs =
        missing_in_target.len() + extra_in_target.len() + column_diffs.len() + index_diffs.len();
    let details = json!({
        "source": { "id": source_rec.id, "name": source_rec.name, "dbType": source_rec.db_type, "database": source_rec.database_name, "tableCount": src_schema.len() },
        "target": { "id": target_rec.id, "name": target_rec.name, "dbType": target_rec.db_type, "database": target_rec.database_name, "tableCount": dst_schema.len() },
        "inSync": total_diffs == 0,
        "totalDiffs": total_diffs,
        "missingInTarget": missing_in_target,
        "extraInTarget": extra_in_target,
        "columnDiffs": column_diffs,
        "indexDiffs": index_diffs,
    });

    Ok(DbaInspectResult {
        section: "schema_diff".into(),
        db_type: source_rec.db_type.clone(),
        summary: if total_diffs == 0 {
            format!(
                "表结构完全一致：「{}」与「{}」共 {} 张表零差异。",
                source_rec.name,
                target_rec.name,
                src_schema.len()
            )
        } else {
            format!(
                "跨环境表结构对比：「{}」vs「{}」发现 {total_diffs} 处差异（缺表 {} / 多表 {} / 列差异 {} / 索引差异 {}）",
                source_rec.name,
                target_rec.name,
                missing_in_target.len(),
                extra_in_target.len(),
                column_diffs.len(),
                index_diffs.len()
            )
        },
        metrics: vec![
            DbaMetricItem {
                label: "Source Tables".into(),
                value: src_schema.len().to_string(),
                status: "neutral".into(),
            },
            DbaMetricItem {
                label: "Target Tables".into(),
                value: dst_schema.len().to_string(),
                status: "neutral".into(),
            },
            DbaMetricItem {
                label: "Total Diffs".into(),
                value: total_diffs.to_string(),
                status: if total_diffs == 0 { "ok".into() } else { "warn".into() },
            },
        ],
        columns: vec![
            "Scope".into(),
            "Table".into(),
            "Object".into(),
            "Diff".into(),
            "Detail".into(),
        ],
        rows: rows.into_iter().take(200).collect(),
        elapsed_ms: started.elapsed().as_millis() as u64,
        details: Some(details),
        timing: None,
    })
}

async fn load_schema_snapshot(
    store: &Mutex<Store>,
    rec: &DbConnectionRecord,
    password: &str,
) -> Result<BTreeMap<String, TableSchema>, String> {
    match rec.db_type.as_str() {
        "mysql" => {
            let db_filter = if rec.database_name.trim().is_empty() {
                "TABLE_SCHEMA = DATABASE()".to_string()
            } else {
                format!("TABLE_SCHEMA = '{}'", rec.database_name.replace('\'', "''"))
            };
            let cols_sql = format!(
                "SELECT TABLE_NAME, COLUMN_NAME, COLUMN_TYPE, IS_NULLABLE, COALESCE(COLUMN_DEFAULT, '') \
                 FROM information_schema.COLUMNS WHERE {db_filter} ORDER BY TABLE_NAME, ORDINAL_POSITION LIMIT 10000"
            );
            let idx_sql = format!(
                "SELECT TABLE_NAME, INDEX_NAME, NON_UNIQUE, COLUMN_NAME, INDEX_TYPE \
                 FROM information_schema.STATISTICS WHERE {db_filter} ORDER BY TABLE_NAME, INDEX_NAME, SEQ_IN_INDEX LIMIT 10000"
            );
            let (cols_res, idx_res) = tokio::try_join!(
                run_sql_raw(store, rec, password, &cols_sql),
                run_sql_raw(store, rec, password, &idx_sql)
            )?;
            let mut map: BTreeMap<String, TableSchema> = BTreeMap::new();
            for row in &cols_res.rows {
                let tbl = cell(row, 0);
                let col = cell(row, 1);
                if tbl.is_empty() || col.is_empty() {
                    continue;
                }
                map.entry(tbl).or_default().columns.insert(
                    col,
                    ColSpec {
                        data_type: cell(row, 2).to_ascii_lowercase(),
                        nullable: cell(row, 3).eq_ignore_ascii_case("YES"),
                        default_value: cell(row, 4),
                    },
                );
            }
            for row in &idx_res.rows {
                let tbl = cell(row, 0);
                let idx = cell(row, 1);
                let non_unique = cell(row, 2) != "0";
                let col = cell(row, 3);
                let idx_type = cell(row, 4);
                if tbl.is_empty() || idx.is_empty() {
                    continue;
                }
                let entry = map
                    .entry(tbl.clone())
                    .or_default()
                    .indexes
                    .entry(idx.clone())
                    .or_insert_with(|| IndexSpec {
                        table: tbl,
                        name: idx,
                        unique: !non_unique,
                        columns: Vec::new(),
                        index_type: idx_type,
                    });
                if !col.is_empty() {
                    entry.columns.push(col);
                }
            }
            Ok(map)
        }
        "postgres" => {
            let cols_res = run_sql_raw(
                store,
                rec,
                password,
                "SELECT table_schema || '.' || table_name AS tbl, column_name, data_type, is_nullable, COALESCE(column_default, '') \
                 FROM information_schema.columns \
                 WHERE table_schema NOT IN ('pg_catalog','information_schema') \
                 ORDER BY tbl, ordinal_position LIMIT 10000",
            )
            .await?;
            let idx_res = run_sql_raw(
                store,
                rec,
                password,
                "SELECT schemaname || '.' || tablename AS tbl, indexname, indexdef \
                 FROM pg_indexes \
                 WHERE schemaname NOT IN ('pg_catalog','information_schema') \
                 ORDER BY tbl, indexname LIMIT 5000",
            )
            .await?;
            let mut map: BTreeMap<String, TableSchema> = BTreeMap::new();
            for row in &cols_res.rows {
                let tbl = cell(row, 0);
                let col = cell(row, 1);
                if tbl.is_empty() || col.is_empty() {
                    continue;
                }
                map.entry(tbl).or_default().columns.insert(
                    col,
                    ColSpec {
                        data_type: cell(row, 2).to_ascii_lowercase(),
                        nullable: cell(row, 3).eq_ignore_ascii_case("YES"),
                        default_value: cell(row, 4),
                    },
                );
            }
            for row in &idx_res.rows {
                let tbl = cell(row, 0);
                let idx = cell(row, 1);
                let def = cell(row, 2);
                if tbl.is_empty() || idx.is_empty() {
                    continue;
                }
                let unique = def.to_ascii_uppercase().contains("CREATE UNIQUE INDEX");
                map.entry(tbl.clone()).or_default().indexes.insert(
                    idx.clone(),
                    IndexSpec {
                        table: tbl,
                        name: idx,
                        unique,
                        columns: vec![def],
                        index_type: "BTREE".into(),
                    },
                );
            }
            Ok(map)
        }
        "sqlite" => {
            let path = rec.file_path.clone();
            tokio::task::spawn_blocking(move || load_sqlite_schema_snapshot(&path))
                .await
                .map_err(|e| e.to_string())?
        }
        other => Err(format!("引擎 {other} 暂不支持表结构对比（schema_diff）。")),
    }
}

fn load_sqlite_indexes(path: &str) -> Result<Vec<IndexSpec>, String> {
    let tables = sqlite::execute_query(
        path,
        "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' ORDER BY name",
    )?;
    let mut specs = Vec::new();
    for trow in &tables.rows {
        let tbl = cell(trow, 0);
        if tbl.is_empty() {
            continue;
        }
        let Ok(qtbl) = quote_pg_ident(&tbl) else {
            continue;
        };
        let Ok(idx_list) = sqlite::execute_query(path, &format!("PRAGMA index_list({qtbl})")) else {
            continue;
        };
        for irow in &idx_list.rows {
            let idx_name = cell(irow, 1);
            if idx_name.is_empty() {
                continue;
            }
            let unique = cell(irow, 2) == "1";
            let Ok(qidx) = quote_pg_ident(&idx_name) else {
                continue;
            };
            let cols = sqlite::execute_query(path, &format!("PRAGMA index_info({qidx})"))
                .ok()
                .map(|r| {
                    r.rows
                        .into_iter()
                        .filter_map(|c| c.get(2).and_then(|v| v.clone()))
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            specs.push(IndexSpec {
                table: tbl.clone(),
                name: idx_name,
                unique,
                columns: cols,
                index_type: "BTREE".into(),
            });
        }
    }
    Ok(specs)
}

fn load_sqlite_schema_snapshot(path: &str) -> Result<BTreeMap<String, TableSchema>, String> {
    let tables = sqlite::execute_query(
        path,
        "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' ORDER BY name",
    )?;
    let mut map: BTreeMap<String, TableSchema> = BTreeMap::new();
    for trow in &tables.rows {
        let tbl = cell(trow, 0);
        if tbl.is_empty() {
            continue;
        }
        let qtbl = quote_pg_ident(&tbl)?;
        let cols = sqlite::execute_query(path, &format!("PRAGMA table_info({qtbl})"))?;
        let entry = map.entry(tbl.clone()).or_default();
        for crow in &cols.rows {
            let name = cell(crow, 1);
            if name.is_empty() {
                continue;
            }
            entry.columns.insert(
                name,
                ColSpec {
                    data_type: cell(crow, 2).to_ascii_lowercase(),
                    nullable: cell(crow, 3) != "1",
                    default_value: cell(crow, 4),
                },
            );
        }
    }
    for spec in load_sqlite_indexes(path)? {
        map.entry(spec.table.clone())
            .or_default()
            .indexes
            .insert(spec.name.clone(), spec);
    }
    Ok(map)
}

fn cell(row: &[Option<String>], idx: usize) -> String {
    row.get(idx)
        .and_then(|v| v.as_deref())
        .unwrap_or("")
        .trim()
        .to_string()
}

fn rows_to_objects(columns: &[String], rows: &[Vec<Option<String>>]) -> Vec<Value> {
    rows.iter()
        .map(|row| {
            let mut m = serde_json::Map::new();
            for (c, v) in columns.iter().zip(row.iter()) {
                m.insert(
                    c.clone(),
                    v.clone().map(Value::String).unwrap_or(Value::Null),
                );
            }
            Value::Object(m)
        })
        .collect()
}
