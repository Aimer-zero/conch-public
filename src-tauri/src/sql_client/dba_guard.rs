//! Production / read-only SQL & Redis write-protection guards.

use crate::store::DbConnectionRecord;

pub const WRITE_GUARD_PREFIX: &str = "WRITE_GUARD_REQUIRED:";

/// Returns `true` when this database connection has read-only or production write protection enabled.
pub fn is_write_protected(rec: &DbConnectionRecord) -> bool {
    rec.read_only || rec.env_tag.eq_ignore_ascii_case("prod")
}

/// Validates whether a SQL statement is strictly read-only using `conch_assist_proto::sql_guard`.
pub fn validate_readonly_sql(sql: &str, max_rows: Option<u32>) -> Result<String, String> {
    let limit = max_rows
        .map(|v| v as usize)
        .unwrap_or(conch_assist_proto::DEFAULT_SQL_MAX_ROWS);
    conch_assist_proto::validate_and_normalize_readonly_sql(sql, limit)
}

/// Enforces production / read-only guard on SQL execution.
pub fn enforce_sql_write_guard(
    rec: &DbConnectionRecord,
    sql: &str,
    allow_write: bool,
) -> Result<(), String> {
    if !is_write_protected(rec) || allow_write {
        return Ok(());
    }
    if validate_readonly_sql(sql, None).is_ok() {
        return Ok(());
    }
    let scope = if rec.env_tag.eq_ignore_ascii_case("prod") {
        "生产库（PROD）"
    } else {
        "只读保护库"
    };
    Err(format!(
        "{WRITE_GUARD_PREFIX}当前连接「{}」为{scope}，检测到写操作或非只读语句，请二次确认后再执行。",
        rec.name
    ))
}

pub fn enforce_mutation_guard(
    rec: &DbConnectionRecord,
    action_label: &str,
    allow_write: bool,
) -> Result<(), String> {
    if !is_write_protected(rec) || allow_write {
        return Ok(());
    }
    let scope = if rec.env_tag.eq_ignore_ascii_case("prod") {
        "生产库（PROD）"
    } else {
        "只读保护库"
    };
    Err(format!(
        "{WRITE_GUARD_PREFIX}当前连接「{}」为{scope}，{action_label}需要二次确认。",
        rec.name
    ))
}

/// Conservative allowlist of read-only Redis commands.
pub fn is_redis_command_readonly(command: &str) -> bool {
    let first = command
        .split_whitespace()
        .next()
        .unwrap_or("")
        .to_ascii_uppercase();
    matches!(
        first.as_str(),
        "PING"
            | "ECHO"
            | "INFO"
            | "DBSIZE"
            | "TIME"
            | "GET"
            | "MGET"
            | "STRLEN"
            | "GETRANGE"
            | "EXISTS"
            | "TYPE"
            | "TTL"
            | "PTTL"
            | "SCAN"
            | "HGET"
            | "HMGET"
            | "HGETALL"
            | "HLEN"
            | "HKEYS"
            | "HVALS"
            | "HEXISTS"
            | "HSCAN"
            | "LRANGE"
            | "LLEN"
            | "LINDEX"
            | "SMEMBERS"
            | "SCARD"
            | "SISMEMBER"
            | "SSCAN"
            | "ZRANGE"
            | "ZREVRANGE"
            | "ZCARD"
            | "ZSCORE"
            | "ZCOUNT"
            | "ZSCAN"
            | "XLEN"
            | "XRANGE"
            | "XREVRANGE"
            | "XINFO"
            | "MEMORY"
            | "OBJECT"
            | "SLOWLOG"
            | "CLIENT"
            | "CLUSTER"
            | "CONFIG"
            | "SELECT"
    ) && !{
        let upper = command.trim().to_ascii_uppercase();
        upper.starts_with("CONFIG SET")
            || upper.starts_with("CONFIG REWRITE")
            || upper.starts_with("CLIENT KILL")
            || upper.starts_with("CLIENT PAUSE")
            || upper.starts_with("SLOWLOG RESET")
            || upper.starts_with("CLUSTER ")
                && !upper.starts_with("CLUSTER INFO")
                && !upper.starts_with("CLUSTER NODES")
                && !upper.starts_with("CLUSTER SLOTS")
    }
}

pub fn enforce_redis_write_guard(
    rec: &DbConnectionRecord,
    command: &str,
    allow_write: bool,
) -> Result<(), String> {
    if !is_write_protected(rec) || allow_write || is_redis_command_readonly(command) {
        return Ok(());
    }
    let scope = if rec.env_tag.eq_ignore_ascii_case("prod") {
        "生产 Redis（PROD）"
    } else {
        "只读保护 Redis"
    };
    Err(format!(
        "{WRITE_GUARD_PREFIX}当前连接「{}」为{scope}，该 Redis 命令可能修改状态，请二次确认后再执行。",
        rec.name
    ))
}
