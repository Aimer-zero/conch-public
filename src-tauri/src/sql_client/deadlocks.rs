//! Structured MySQL InnoDB deadlock parser, Conch host correlator, and
//! bounded deduplicated history persisted in SQLite `settings`.

use crate::store::Store;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::sync::Mutex;

const DEADLOCK_HISTORY_KEY_PREFIX: &str = "dba.deadlocks.v1:";
const MAX_STORED_DEADLOCKS: usize = 50;

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DeadlockLockInfo {
    pub lock_type: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub space_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page_no: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schema: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub table: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub index: Option<String>,
    pub mode: String,
    pub raw: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DeadlockTransaction {
    pub label: String,
    pub tx_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_secs: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mysql_thread_id: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_ip: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user: Option<String>,
    pub sql: String,
    #[serde(default)]
    pub holds_locks: Vec<DeadlockLockInfo>,
    #[serde(default)]
    pub waits_for_locks: Vec<DeadlockLockInfo>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DeadlockSnapshot {
    pub signature: String,
    pub occurred_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schema: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub table: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub index: Option<String>,
    pub tx1: DeadlockTransaction,
    pub tx2: DeadlockTransaction,
    pub victim_tx: String,
    #[serde(default)]
    pub correlated_hosts: Vec<String>,
    pub occurrence_count: u64,
    pub first_seen_at: String,
    pub last_seen_at: String,
    #[serde(default)]
    pub recommendations: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeadlockReport {
    pub has_deadlock: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest: Option<DeadlockSnapshot>,
    pub history_count: usize,
    #[serde(default)]
    pub history: Vec<DeadlockSnapshot>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_excerpt: Option<String>,
}

/// Extract the `LATEST DETECTED DEADLOCK` section from `SHOW ENGINE INNODB STATUS`.
pub fn extract_deadlock_section(raw_status: &str) -> Option<String> {
    let marker = "LATEST DETECTED DEADLOCK";
    let start_idx = raw_status.find(marker)?;
    let rest = &raw_status[start_idx + marker.len()..];
    let mut lines = rest.lines().peekable();

    // Skip any leading blank lines and the immediate dashed underline `------------------------`.
    while let Some(line) = lines.peek() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.chars().all(|c| c == '-') {
            lines.next();
        } else {
            break;
        }
    }

    let mut out = Vec::new();
    while let Some(line) = lines.next() {
        let trimmed = line.trim();
        // InnoDB section headers look like:
        // ------------
        // TRANSACTIONS
        // ------------
        if trimmed.len() >= 8 && trimmed.chars().all(|c| c == '-') {
            if let Some(next_line) = lines.peek() {
                let next_trimmed = next_line.trim();
                if !next_trimmed.is_empty()
                    && next_trimmed
                        .chars()
                        .all(|c| c.is_ascii_uppercase() || c == ' ' || c == '/' || c == '&' || c == '-')
                {
                    break;
                }
            }
        }
        out.push(line);
    }

    let text = out.join("\n").trim().to_string();
    if text.is_empty() {
        None
    } else {
        Some(text)
    }
}

/// Parse InnoDB's `LATEST DETECTED DEADLOCK` output into a structured [`DeadlockSnapshot`].
pub fn parse_innodb_deadlock(raw_status: &str) -> Option<DeadlockSnapshot> {
    let section = extract_deadlock_section(raw_status)?;
    let mut occurred_at = String::new();
    let mut tx1 = DeadlockTransaction {
        label: "(1)".into(),
        ..Default::default()
    };
    let mut tx2 = DeadlockTransaction {
        label: "(2)".into(),
        ..Default::default()
    };
    let mut victim_tx = String::new();

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum ActiveBlock {
        None,
        Tx1Meta,
        Tx1Holds,
        Tx1Waits,
        Tx2Meta,
        Tx2Holds,
        Tx2Waits,
    }

    let mut block = ActiveBlock::None;
    let mut tx1_sql_lines: Vec<String> = Vec::new();
    let mut tx2_sql_lines: Vec<String> = Vec::new();

    for raw_line in section.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            continue;
        }

        if occurred_at.is_empty() && looks_like_innodb_timestamp(trimmed) {
            occurred_at = extract_timestamp_prefix(trimmed);
            continue;
        }

        if trimmed.starts_with("*** (1) TRANSACTION:") {
            block = ActiveBlock::Tx1Meta;
            continue;
        }
        if trimmed.starts_with("*** (1) HOLDS THE LOCK(S):") {
            block = ActiveBlock::Tx1Holds;
            continue;
        }
        if trimmed.starts_with("*** (1) WAITING FOR THIS LOCK TO BE GRANTED:") {
            block = ActiveBlock::Tx1Waits;
            continue;
        }
        if trimmed.starts_with("*** (2) TRANSACTION:") {
            block = ActiveBlock::Tx2Meta;
            continue;
        }
        if trimmed.starts_with("*** (2) HOLDS THE LOCK(S):") {
            block = ActiveBlock::Tx2Holds;
            continue;
        }
        if trimmed.starts_with("*** (2) WAITING FOR THIS LOCK TO BE GRANTED:") {
            block = ActiveBlock::Tx2Waits;
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("*** WE ROLL BACK TRANSACTION ") {
            victim_tx = rest.trim().to_string();
            block = ActiveBlock::None;
            continue;
        }

        match block {
            ActiveBlock::Tx1Meta => parse_tx_meta_or_sql(trimmed, &mut tx1, &mut tx1_sql_lines),
            ActiveBlock::Tx2Meta => parse_tx_meta_or_sql(trimmed, &mut tx2, &mut tx2_sql_lines),
            ActiveBlock::Tx1Holds => {
                if let Some(lock) = parse_lock_line(trimmed) {
                    tx1.holds_locks.push(lock);
                }
            }
            ActiveBlock::Tx1Waits => {
                if let Some(lock) = parse_lock_line(trimmed) {
                    tx1.waits_for_locks.push(lock);
                }
            }
            ActiveBlock::Tx2Holds => {
                if let Some(lock) = parse_lock_line(trimmed) {
                    tx2.holds_locks.push(lock);
                }
            }
            ActiveBlock::Tx2Waits => {
                if let Some(lock) = parse_lock_line(trimmed) {
                    tx2.waits_for_locks.push(lock);
                }
            }
            ActiveBlock::None => {}
        }
    }

    tx1.sql = tx1_sql_lines.join(" ").trim().to_string();
    tx2.sql = tx2_sql_lines.join(" ").trim().to_string();

    if tx1.tx_id.is_empty() && tx2.tx_id.is_empty() && tx1.sql.is_empty() && tx2.sql.is_empty() {
        return None;
    }

    // Pick primary schema / table / index from waited locks first, then held locks.
    let primary_lock = tx2
        .waits_for_locks
        .first()
        .or_else(|| tx1.waits_for_locks.first())
        .or_else(|| tx2.holds_locks.first())
        .or_else(|| tx1.holds_locks.first());
    let schema = primary_lock.and_then(|l| l.schema.clone());
    let table = primary_lock.and_then(|l| l.table.clone());
    let index = primary_lock.and_then(|l| l.index.clone());

    if occurred_at.is_empty() {
        occurred_at = chrono::Utc::now().to_rfc3339();
    }

    let signature = compute_deadlock_signature(
        schema.as_deref(),
        table.as_deref(),
        index.as_deref(),
        &tx1.sql,
        &tx2.sql,
        &victim_tx,
    );
    let recommendations = build_recommendations(
        schema.as_deref(),
        table.as_deref(),
        index.as_deref(),
        &tx1,
        &tx2,
    );

    Some(DeadlockSnapshot {
        signature,
        occurred_at: occurred_at.clone(),
        schema,
        table,
        index,
        tx1,
        tx2,
        victim_tx,
        correlated_hosts: Vec::new(),
        occurrence_count: 1,
        first_seen_at: occurred_at.clone(),
        last_seen_at: occurred_at,
        recommendations,
    })
}

fn looks_like_innodb_timestamp(line: &str) -> bool {
    let b = line.as_bytes();
    b.len() >= 19
        && b[0..4].iter().all(u8::is_ascii_digit)
        && b[4] == b'-'
        && b[7] == b'-'
        && b[10] == b' '
        && b[13] == b':'
        && b[16] == b':'
}

fn extract_timestamp_prefix(line: &str) -> String {
    // Typical: `2026-12-14 14:23:18 0x7f8b2c0a1700` -> `2026-12-14 14:23:18`
    let mut parts = line.split_whitespace();
    match (parts.next(), parts.next()) {
        (Some(d), Some(t)) => format!("{d} {t}"),
        _ => line.trim().to_string(),
    }
}

fn parse_tx_meta_or_sql(line: &str, tx: &mut DeadlockTransaction, sql_lines: &mut Vec<String>) {
    if let Some(rest) = line.strip_prefix("TRANSACTION ") {
        let id = rest
            .split(|c: char| c == ',' || c.is_whitespace())
            .next()
            .unwrap_or("")
            .trim();
        if !id.is_empty() {
            tx.tx_id = id.to_string();
        }
        if let Some(active_pos) = rest.find("ACTIVE ") {
            let after = &rest[active_pos + 7..];
            if let Some(num) = after.split_whitespace().next().and_then(|s| s.parse::<u64>().ok()) {
                tx.active_secs = Some(num);
            }
        }
        return;
    }

    if line.starts_with("MySQL thread id ") {
        if let Some(after) = line.strip_prefix("MySQL thread id ") {
            if let Some(tid) = after
                .split(|c: char| c == ',' || c.is_whitespace())
                .next()
                .and_then(|s| s.parse::<u64>().ok())
            {
                tx.mysql_thread_id = Some(tid);
            }
        }
        // Format: `... query id 987654 192.0.2.14 app_user updating`
        if let Some(qid_pos) = line.find("query id ") {
            let after = &line[qid_pos + 9..];
            let tokens: Vec<&str> = after.split_whitespace().collect();
            // tokens[0] = numeric query id, tokens[1] = host/ip (or user if localhost omitted), tokens[2] = user
            if tokens.len() >= 3 {
                let candidate_host = tokens[1];
                let candidate_user = tokens[2];
                if looks_like_host_or_ip(candidate_host) {
                    tx.host_ip = Some(candidate_host.to_string());
                    tx.user = Some(candidate_user.to_string());
                } else {
                    tx.user = Some(candidate_host.to_string());
                }
            } else if tokens.len() == 2 {
                tx.user = Some(tokens[1].to_string());
            }
        }
        return;
    }

    // Ignore non-SQL InnoDB metadata lines inside the transaction header.
    let lower = line.to_ascii_lowercase();
    if lower.starts_with("mysql tables in use ")
        || lower.starts_with("lock wait ")
        || lower.starts_with("trx read view ")
        || lower.starts_with("table lock ")
        || lower.starts_with("record locks ")
        || lower.starts_with("undo log entries ")
        || lower.starts_with("started ")
        || lower.starts_with("physical record:")
        || lower.starts_with("record lock, heap no ")
        || lower.starts_with("0:")
        || lower.starts_with("1:")
        || lower.starts_with("2:")
        || lower.starts_with("3:")
    {
        return;
    }

    sql_lines.push(line.to_string());
}

fn looks_like_host_or_ip(token: &str) -> bool {
    token == "localhost"
        || token.contains('.')
        || token.contains(':')
        || token.starts_with("10.")
        || token.starts_with("172.")
        || token.starts_with("192.")
}

fn parse_lock_line(line: &str) -> Option<DeadlockLockInfo> {
    let upper = line.to_ascii_uppercase();
    if !upper.starts_with("RECORD LOCKS ") && !upper.starts_with("TABLE LOCK ") {
        return None;
    }

    let lock_type = if upper.starts_with("RECORD LOCKS ") {
        "RECORD".to_string()
    } else {
        "TABLE".to_string()
    };

    let space_id = extract_token_after(line, "space id ");
    let page_no = extract_token_after(line, "page no ");

    // Extract index name: `index idx_sku_bin of table` or `index `PRIMARY` of table`
    let index = line.find("index ").and_then(|pos| {
        let after = &line[pos + 6..];
        let raw_idx = after.split_whitespace().next()?;
        let cleaned = raw_idx.trim_matches(|c| c == '`' || c == '"' || c == ',');
        if cleaned.is_empty() {
            None
        } else {
            Some(cleaned.to_string())
        }
    });

    // Extract table reference: ``of table `db`.`tbl` `` or ``table `db`.`tbl` ``
    let (schema, table) = extract_table_ref(line);

    // Extract lock mode suffix (`lock_mode X locks rec but not gap`, `lock mode IX`, etc.)
    let mode = if let Some(pos) = line.find("lock_mode ") {
        line[pos + 10..].trim().to_string()
    } else if let Some(pos) = line.find("lock mode ") {
        line[pos + 10..].trim().to_string()
    } else {
        "unknown".to_string()
    };

    Some(DeadlockLockInfo {
        lock_type,
        space_id,
        page_no,
        schema,
        table,
        index,
        mode,
        raw: line.to_string(),
    })
}

fn extract_token_after(line: &str, needle: &str) -> Option<String> {
    let pos = line.find(needle)?;
    let after = &line[pos + needle.len()..];
    let tok = after
        .split(|c: char| c.is_whitespace() || c == ',')
        .next()?
        .trim();
    if tok.is_empty() {
        None
    } else {
        Some(tok.to_string())
    }
}

fn extract_table_ref(line: &str) -> (Option<String>, Option<String>) {
    let needle = if let Some(p) = line.find("of table ") {
        &line[p + 9..]
    } else if let Some(p) = line.find("TABLE LOCK table ") {
        &line[p + 17..]
    } else if let Some(p) = line.find("table ") {
        &line[p + 6..]
    } else {
        return (None, None);
    };

    let token = needle.split_whitespace().next().unwrap_or("");
    if token.is_empty() {
        return (None, None);
    }

    if let Some((s, t)) = token.split_once('.') {
        let clean_s = s.trim_matches(|c| c == '`' || c == '"' || c == ',');
        let clean_t = t.trim_matches(|c| c == '`' || c == '"' || c == ',');
        (
            (!clean_s.is_empty()).then(|| clean_s.to_string()),
            (!clean_t.is_empty()).then(|| clean_t.to_string()),
        )
    } else {
        let clean_t = token.trim_matches(|c| c == '`' || c == '"' || c == ',');
        (None, (!clean_t.is_empty()).then(|| clean_t.to_string()))
    }
}

fn normalize_sql_for_signature(sql: &str) -> String {
    let mut out = String::with_capacity(sql.len());
    let mut in_single = false;
    let mut prev_space = false;
    let bytes = sql.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let ch = bytes[i] as char;
        if in_single {
            if ch == '\'' {
                if i + 1 < bytes.len() && bytes[i + 1] == b'\'' {
                    i += 2;
                    continue;
                }
                in_single = false;
                out.push('?');
            }
            i += 1;
            continue;
        }
        if ch == '\'' {
            in_single = true;
            prev_space = false;
            i += 1;
            continue;
        }
        if ch.is_ascii_digit() {
            while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'.') {
                i += 1;
            }
            out.push('?');
            prev_space = false;
            continue;
        }
        if ch.is_ascii_whitespace() {
            if !prev_space && !out.is_empty() {
                out.push(' ');
                prev_space = true;
            }
            i += 1;
            continue;
        }
        out.push(ch.to_ascii_lowercase());
        prev_space = false;
        i += 1;
    }
    out.trim().to_string()
}

fn compute_deadlock_signature(
    schema: Option<&str>,
    table: Option<&str>,
    index: Option<&str>,
    tx1_sql: &str,
    tx2_sql: &str,
    victim_tx: &str,
) -> String {
    let mut a = normalize_sql_for_signature(tx1_sql);
    let mut b = normalize_sql_for_signature(tx2_sql);
    if a > b {
        std::mem::swap(&mut a, &mut b);
    }
    let material = format!(
        "{}|{}|{}|{}|{}|{}",
        schema.unwrap_or(""),
        table.unwrap_or(""),
        index.unwrap_or(""),
        a,
        b,
        victim_tx
    );
    // Deterministic FNV-1a 64-bit digest.
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in material.as_bytes() {
        hash ^= *byte as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("dl-{hash:016x}")
}

fn build_recommendations(
    schema: Option<&str>,
    table: Option<&str>,
    index: Option<&str>,
    tx1: &DeadlockTransaction,
    tx2: &DeadlockTransaction,
) -> Vec<String> {
    let mut recs = Vec::new();
    let tbl_label = match (schema, table) {
        (Some(s), Some(t)) => format!("{s}.{t}"),
        (None, Some(t)) => t.to_string(),
        _ => "目标表".to_string(),
    };

    let all_modes: Vec<String> = tx1
        .holds_locks
        .iter()
        .chain(tx1.waits_for_locks.iter())
        .chain(tx2.holds_locks.iter())
        .chain(tx2.waits_for_locks.iter())
        .map(|l| l.mode.to_ascii_lowercase())
        .collect();

    let has_gap = all_modes
        .iter()
        .any(|m| m.contains("gap") && !m.contains("not gap"));
    let has_insert_intention = all_modes.iter().any(|m| m.contains("insert intention"));

    if has_gap || has_insert_intention {
        recs.push(format!(
            "检测到 Gap Lock / Insert Intention 冲突（表 {tbl_label}，索引 {}）：并发范围更新或唯一键插入在 REPEATABLE READ 隔离级别下易互相持有间隙锁。建议避免对不存在记录执行范围 UPDATE/SELECT FOR UPDATE，或评估业务是否可降级为 READ COMMITTED。",
            index.unwrap_or("unknown")
        ));
    }

    if let Some(idx) = index {
        if idx.eq_ignore_ascii_case("PRIMARY") || idx.eq_ignore_ascii_case("GEN_CLUST_INDEX") {
            recs.push(format!(
                "锁冲突集中在聚簇索引 {idx}（表 {tbl_label}）：请确认两个事务的 WHERE 条件均命中高选择性二级索引，且批量更新多行前在应用层按主键升序排序，避免相反加锁顺序。"
            ));
        } else {
            recs.push(format!(
                "冲突索引为 {idx}（表 {tbl_label}）：当事务先锁二级索引再回表锁 PRIMARY 时容易形成交叉等待，建议按固定业务键顺序更新，并检查是否缺少更精准的联合索引。"
            ));
        }
    }

    let max_active = tx1.active_secs.unwrap_or(0).max(tx2.active_secs.unwrap_or(0));
    if max_active >= 5 {
        recs.push(format!(
            "参与死锁的事务最长已活跃 {max_active} 秒：建议拆分大事务、避免在数据库事务内调用外部 HTTP/RPC，缩短持锁窗口。"
        ));
    }

    if recs.is_empty() {
        recs.push(format!(
            "建议统一 {tbl_label} 并发写入的加锁顺序，缩短事务范围，并在应用层对 MySQL 1213 (Deadlock) 增加幂等重试。"
        ));
    }
    recs
}

/// Correlate deadlock client IPs against saved Conch SSH hosts.
pub fn correlate_hosts(store: &Mutex<Store>, snap: &mut DeadlockSnapshot) {
    let mut ips = BTreeSet::new();
    if let Some(ip) = snap.tx1.host_ip.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        ips.insert(ip.to_string());
    }
    if let Some(ip) = snap.tx2.host_ip.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        ips.insert(ip.to_string());
    }
    if ips.is_empty() {
        return;
    }

    let hosts = store
        .lock()
        .ok()
        .and_then(|s| s.host_list().ok())
        .unwrap_or_default();

    let mut correlated = Vec::new();
    for ip in ips {
        let matched: Vec<String> = hosts
            .iter()
            .filter(|h| h.host.eq_ignore_ascii_case(&ip) || h.alias.eq_ignore_ascii_case(&ip))
            .map(|h| {
                if h.group_name.trim().is_empty() {
                    format!("{} ({})", h.alias, h.host)
                } else {
                    format!("{} ({}) [{}]", h.alias, h.host, h.group_name)
                }
            })
            .collect();
        if matched.is_empty() {
            correlated.push(format!("{ip} (未匹配 Conch 主机)"));
        } else {
            correlated.extend(matched);
        }
    }
    snap.correlated_hosts = correlated;
}

/// Merge a newly parsed deadlock into the connection's bounded SQLite `settings` history
/// and return a structured [`DeadlockReport`].
pub fn merge_deadlock_history(
    store: &Mutex<Store>,
    connection_id: &str,
    mut latest: Option<DeadlockSnapshot>,
    raw_excerpt: Option<String>,
    limit: usize,
) -> DeadlockReport {
    let key = format!("{DEADLOCK_HISTORY_KEY_PREFIX}{connection_id}");
    let mut history: Vec<DeadlockSnapshot> = store
        .lock()
        .ok()
        .and_then(|s| s.setting_get(&key).ok().flatten())
        .and_then(|raw| serde_json::from_str::<Vec<DeadlockSnapshot>>(&raw).ok())
        .unwrap_or_default();

    let mut dirty = false;
    if let Some(mut snap) = latest.take() {
        correlate_hosts(store, &mut snap);
        if let Some(existing_idx) = history.iter().position(|h| h.signature == snap.signature) {
            let mut existing = history.remove(existing_idx);
            // Idempotent when polling the exact same InnoDB deadlock timestamp twice.
            if existing.last_seen_at != snap.occurred_at {
                existing.occurrence_count = existing.occurrence_count.saturating_add(1);
                existing.last_seen_at = snap.occurred_at.clone();
                existing.occurred_at = snap.occurred_at.clone();
                existing.tx1 = snap.tx1;
                existing.tx2 = snap.tx2;
                existing.victim_tx = snap.victim_tx;
                existing.correlated_hosts = snap.correlated_hosts;
                existing.recommendations = snap.recommendations;
                dirty = true;
            } else if existing.correlated_hosts != snap.correlated_hosts {
                existing.correlated_hosts = snap.correlated_hosts;
                dirty = true;
            }
            latest = Some(existing.clone());
            history.insert(0, existing);
        } else {
            latest = Some(snap.clone());
            history.insert(0, snap);
            dirty = true;
        }
    }

    history.sort_by(|a, b| b.last_seen_at.cmp(&a.last_seen_at));
    if history.len() > MAX_STORED_DEADLOCKS {
        history.truncate(MAX_STORED_DEADLOCKS);
        dirty = true;
    }

    if dirty {
        if let (Ok(s), Ok(encoded)) = (store.lock(), serde_json::to_string(&history)) {
            let _ = s.setting_set(&key, &encoded);
        }
    }

    let history_count = history.len();
    let capped_limit = limit.clamp(1, MAX_STORED_DEADLOCKS);
    let visible_history: Vec<DeadlockSnapshot> = history.into_iter().take(capped_limit).collect();

    DeadlockReport {
        has_deadlock: latest.is_some() || history_count > 0,
        latest,
        history_count,
        history: visible_history,
        raw_excerpt: raw_excerpt.map(|s| {
            if s.len() <= 3000 {
                s
            } else {
                let cut = s.floor_char_boundary(3000);
                format!("{}…", &s[..cut])
            }
        }),
    }
}
