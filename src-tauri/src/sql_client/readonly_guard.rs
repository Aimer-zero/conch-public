//! Strict read-only SQL & Redis policy guards, connection metadata
//! parsing (`optionsJson`), and sensitive-column redaction shared across MCP and AI Agent.

use super::SqlQueryResult;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DbConnectionMeta {
    pub env: String,
    pub read_only: bool,
    pub mcp_access: String,
}

impl Default for DbConnectionMeta {
    fn default() -> Self {
        Self {
            env: "dev".into(),
            read_only: false,
            mcp_access: "inherit".into(),
        }
    }
}

pub fn parse_db_meta(options_json: &str) -> DbConnectionMeta {
    let Ok(val) = serde_json::from_str::<serde_json::Value>(options_json) else {
        return DbConnectionMeta::default();
    };
    let env_raw = val
        .get("env")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("dev")
        .trim()
        .to_ascii_lowercase();
    let env = match env_raw.as_str() {
        "local" | "dev" | "staging" | "prod" => env_raw,
        _ => "dev".into(),
    };
    let mcp_raw = val
        .get("mcpAccess")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("inherit")
        .trim()
        .to_ascii_lowercase();
    let mcp_access = match mcp_raw.as_str() {
        "disabled" | "readonly" | "readwrite" | "inherit" => mcp_raw,
        _ => "inherit".into(),
    };
    let read_only = val
        .get("readOnly")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(env == "prod");
    DbConnectionMeta {
        env,
        read_only,
        mcp_access,
    }
}

/// Strip SQL comments (`-- ...` and `/* ... */`) and quoted string literals
/// while keeping identifiers/keywords intact for static read-only validation.
fn sanitize_sql_for_analysis(sql: &str) -> Result<String, String> {
    let bytes = sql.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;
    let mut out = String::with_capacity(len);
    while i < len {
        let b = bytes[i];
        // Line comment --
        if b == b'-' && i + 1 < len && bytes[i + 1] == b'-' {
            i += 2;
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            out.push(' ');
            continue;
        }
        // MySQL # line comment
        if b == b'#' {
            i += 1;
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            out.push(' ');
            continue;
        }
        // Block comment /* ... */
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
            // Reject MySQL executable comments /*!50000 ... */
            if i + 2 < len && bytes[i + 2] == b'!' {
                return Err("只读 SQL 策略禁止使用 MySQL 可执行条件注释（/*! ... */）。".into());
            }
            i += 2;
            let mut closed = false;
            while i + 1 < len {
                if bytes[i] == b'*' && bytes[i + 1] == b'/' {
                    i += 2;
                    closed = true;
                    break;
                }
                i += 1;
            }
            if !closed {
                return Err("SQL 块注释未闭合。".into());
            }
            out.push(' ');
            continue;
        }
        // Single-quoted string literal
        if b == b'\'' {
            i += 1;
            while i < len {
                if bytes[i] == b'\\' && i + 1 < len {
                    i += 2;
                    continue;
                }
                if bytes[i] == b'\'' {
                    if i + 1 < len && bytes[i + 1] == b'\'' {
                        i += 2;
                        continue;
                    }
                    i += 1;
                    break;
                }
                i += 1;
            }
            out.push_str(" '' ");
            continue;
        }
        // PostgreSQL dollar-quoted string $tag$ ... $tag$
        if b == b'$' {
            let mut j = i + 1;
            while j < len && (bytes[j].is_ascii_alphanumeric() || bytes[j] == b'_') {
                j += 1;
            }
            if j < len && bytes[j] == b'$' {
                let tag = &sql[i..=j];
                if let Some(end_rel) = sql[j + 1..].find(tag) {
                    i = j + 1 + end_rel + tag.len();
                    out.push_str(" '' ");
                    continue;
                } else {
                    return Err("SQL 美元引号字符串未闭合。".into());
                }
            }
        }
        // Double-quoted or backtick-quoted identifier: keep spaces so keywords outside stay clear
        if b == b'"' || b == b'`' {
            let q = b;
            i += 1;
            while i < len {
                if bytes[i] == q {
                    if i + 1 < len && bytes[i + 1] == q {
                        i += 2;
                        continue;
                    }
                    i += 1;
                    break;
                }
                i += 1;
            }
            out.push_str(" ident ");
            continue;
        }
        if let Some(ch) = sql[i..].chars().next() {
            out.push(ch);
            i += ch.len_utf8();
        } else {
            break;
        }
    }
    Ok(out)
}

/// Strictly verify that a SQL string is a single, non-mutating read-only query.
pub fn validate_readonly_sql(sql: &str) -> Result<(), String> {
    if sql.trim().is_empty() {
        return Err("SQL 语句不能为空。".into());
    }
    if sql.len() > 16 * 1024 {
        return Err("只读 SQL 查询长度超出上限（16 KiB）。".into());
    }
    if sql.contains('\0') {
        return Err("SQL 语句包含非法空字节。".into());
    }

    let cleaned = sanitize_sql_for_analysis(sql)?;
    let trimmed = cleaned.trim().trim_end_matches(';').trim();
    if trimmed.is_empty() {
        return Err("SQL 语句不能为空。".into());
    }
    if trimmed.contains(';') {
        return Err("只读模式仅允许单条 SQL 语句，已拦截多语句拼接（;）。".into());
    }

    let upper = trimmed.to_ascii_uppercase();
    let tokens: Vec<&str> = upper
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .filter(|s| !s.is_empty())
        .collect();
    let Some(first) = tokens.first().copied() else {
        return Err("无法解析 SQL 语句关键字。".into());
    };

    const ALLOWED_LEADING: &[&str] = &[
        "SELECT", "SHOW", "DESCRIBE", "DESC", "EXPLAIN", "VALUES", "WITH", "PRAGMA",
    ];
    if !ALLOWED_LEADING.contains(&first) {
        return Err(format!(
            "只读 SQL 策略已拦截写入或管理操作（首词 `{first}` 不在只读白名单中）。"
        ));
    }

    // Disallow write PRAGMAs like `PRAGMA journal_mode = WAL`
    if first == "PRAGMA" && trimmed.contains('=') {
        return Err("只读 SQL 策略禁止修改 PRAGMA 参数。".into());
    }

    // Block mutating keywords anywhere in the statement (prevents writable CTEs,
    // `EXPLAIN ANALYZE DELETE ...`, `SELECT ... INTO OUTFILE`, `COPY`, `ATTACH`, etc.)
    const FORBIDDEN_KEYWORDS: &[&str] = &[
        "INSERT",
        "UPDATE",
        "DELETE",
        "MERGE",
        "REPLACE",
        "UPSERT",
        "CREATE",
        "ALTER",
        "DROP",
        "TRUNCATE",
        "GRANT",
        "REVOKE",
        "ATTACH",
        "DETACH",
        "VACUUM",
        "REINDEX",
        "CALL",
        "EXEC",
        "EXECUTE",
        "COPY",
        "DO",
        "SET",
        "RESET",
        "LOCK",
        "UNLOCK",
        "LOAD",
        "OUTFILE",
        "DUMPFILE",
        "LOAD_FILE",
        "INTO",
        "FOR_UPDATE",
        "PG_READ_FILE",
        "PG_READ_BINARY_FILE",
        "PG_LS_DIR",
        "PG_TERMINATE_BACKEND",
        "PG_CANCEL_BACKEND",
        "PG_RELOAD_CONF",
        "LO_IMPORT",
        "LO_EXPORT",
        "DBLINK",
        "DBLINK_EXEC",
    ];
    for tok in &tokens {
        if FORBIDDEN_KEYWORDS.contains(tok) {
            return Err(format!(
                "只读 SQL 策略检测到潜在变更或高危关键字 `{tok}`，已拒绝执行。"
            ));
        }
    }
    // Block `EXPLAIN ANALYZE` since Postgres `EXPLAIN ANALYZE` executes the statement.
    if first == "EXPLAIN" && tokens.contains(&"ANALYZE") {
        return Err("只读 SQL 策略禁止执行 `EXPLAIN ANALYZE`，请改用普通 `EXPLAIN`。".into());
    }

    Ok(())
}

/// Strictly verify that a Redis CLI command is read-only and non-blocking.
pub fn validate_readonly_redis_command(command: &str) -> Result<Vec<String>, String> {
    let trimmed = command.trim();
    if trimmed.is_empty() {
        return Err("Redis 命令不能为空。".into());
    }
    if trimmed.len() > 2048 || trimmed.chars().any(char::is_control) {
        return Err("Redis 命令过长或包含控制字符。".into());
    }
    let tokens = shell_words::split(trimmed)
        .map_err(|e| format!("无法解析 Redis 命令参数：{e}"))?;
    let Some(cmd) = tokens.first() else {
        return Err("Redis 命令不能为空。".into());
    };
    let verb = cmd.to_ascii_uppercase();
    let sub = tokens.get(1).map(|s| s.to_ascii_uppercase());

    const SIMPLE_READONLY: &[&str] = &[
        "PING", "ECHO", "INFO", "DBSIZE", "TIME", "TYPE", "TTL", "PTTL", "EXISTS", "GET",
        "MGET", "STRLEN", "GETRANGE", "HGET", "HMGET", "HGETALL", "HLEN", "HKEYS", "HVALS",
        "HEXISTS", "LLEN", "LRANGE", "LINDEX", "SCARD", "SMEMBERS", "SISMEMBER", "ZCARD",
        "ZRANGE", "ZREVRANGE", "ZSCORE", "ZRANK", "ZREVRANK", "ZCOUNT", "XLEN", "XRANGE",
        "XREVRANGE", "SCAN", "HSCAN", "SSCAN", "ZSCAN",
    ];
    if SIMPLE_READONLY.contains(&verb.as_str()) {
        return Ok(tokens);
    }

    let allowed_sub = matches!(
        (verb.as_str(), sub.as_deref()),
        ("SLOWLOG", Some("GET" | "LEN"))
            | ("MEMORY", Some("USAGE" | "STATS" | "DOCTOR"))
            | ("CLIENT", Some("LIST" | "INFO" | "ID"))
            | ("CLUSTER", Some("INFO" | "NODES" | "SLOTS"))
            | ("XINFO", Some("STREAM" | "GROUPS" | "CONSUMERS"))
            | ("OBJECT", Some("ENCODING" | "IDLETIME" | "FREQ" | "REFCOUNT"))
    );
    if allowed_sub {
        return Ok(tokens);
    }

    Err(format!(
        "只读 Redis 策略已拦截命令 `{verb}`（仅允许非阻塞只读排查命令，禁止写入/KEYS/CONFIG/EVAL/ACL）。"
    ))
}

/// Split a SQL script into individual non-empty statements while respecting
/// single/double/backtick/dollar-quoted strings and `--` / `#` / `/* ... */` comments.
pub fn split_sql_statements_safe(sql: &str) -> Result<Vec<String>, String> {
    if sql.trim().is_empty() {
        return Err("SQL 语句不能为空。".into());
    }
    if sql.len() > 64 * 1024 {
        return Err("SQL 写脚本长度超出上限（64 KiB）。".into());
    }
    if sql.contains('\0') {
        return Err("SQL 语句包含非法空字节。".into());
    }

    let bytes = sql.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;
    let mut start = 0usize;
    let mut statements = Vec::new();

    while i < len {
        let b = bytes[i];
        // Line comment --
        if b == b'-' && i + 1 < len && bytes[i + 1] == b'-' {
            i += 2;
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        // MySQL # line comment
        if b == b'#' {
            i += 1;
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        // Block comment /* ... */
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
            i += 2;
            let mut closed = false;
            while i + 1 < len {
                if bytes[i] == b'*' && bytes[i + 1] == b'/' {
                    i += 2;
                    closed = true;
                    break;
                }
                i += 1;
            }
            if !closed {
                return Err("SQL 块注释未闭合。".into());
            }
            continue;
        }
        // Single-quoted string
        if b == b'\'' {
            i += 1;
            while i < len {
                if bytes[i] == b'\\' && i + 1 < len {
                    i += 2;
                    continue;
                }
                if bytes[i] == b'\'' {
                    if i + 1 < len && bytes[i + 1] == b'\'' {
                        i += 2;
                        continue;
                    }
                    i += 1;
                    break;
                }
                i += 1;
            }
            continue;
        }
        // PostgreSQL dollar-quoted string $tag$ ... $tag$
        if b == b'$' {
            let mut j = i + 1;
            while j < len && (bytes[j].is_ascii_alphanumeric() || bytes[j] == b'_') {
                j += 1;
            }
            if j < len && bytes[j] == b'$' {
                let tag = &sql[i..=j];
                if let Some(end_rel) = sql[j + 1..].find(tag) {
                    i = j + 1 + end_rel + tag.len();
                    continue;
                } else {
                    return Err("SQL 美元引号字符串未闭合。".into());
                }
            }
        }
        // Double-quoted or backtick identifier
        if b == b'"' || b == b'`' {
            let q = b;
            i += 1;
            while i < len {
                if bytes[i] == q {
                    if i + 1 < len && bytes[i + 1] == q {
                        i += 2;
                        continue;
                    }
                    i += 1;
                    break;
                }
                i += 1;
            }
            continue;
        }
        if b == b';' {
            let piece = sql[start..i].trim();
            if !piece.is_empty() {
                statements.push(piece.to_string());
            }
            i += 1;
            start = i;
            continue;
        }
        if let Some(ch) = sql[i..].chars().next() {
            i += ch.len_utf8();
        } else {
            break;
        }
    }

    let tail = sql[start..].trim();
    if !tail.is_empty() {
        statements.push(tail.to_string());
    }
    if statements.is_empty() {
        return Err("SQL 语句不能为空。".into());
    }
    if statements.len() > 50 {
        return Err("单次数据库写入最多允许 50 条 SQL 语句，请拆批执行。".into());
    }
    Ok(statements)
}

/// Validate a SQL write statement under MCP `data_rw` (`allow_admin = false`) or `full` (`allow_admin = true`).
/// Always blocks server filesystem read/write primitives in `data_rw` mode.
pub fn validate_write_sql_statement(sql: &str, allow_admin: bool) -> Result<(), String> {
    if sql.trim().is_empty() {
        return Err("SQL 语句不能为空。".into());
    }
    if sql.len() > 32 * 1024 {
        return Err("单条 SQL 语句长度超出上限（32 KiB）。".into());
    }
    if sql.contains('\0') {
        return Err("SQL 语句包含非法空字节。".into());
    }
    if allow_admin {
        return Ok(());
    }
    let cleaned = sanitize_sql_for_analysis(sql)?;
    let upper = cleaned.to_ascii_uppercase();
    let tokens: Vec<&str> = upper
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .filter(|s| !s.is_empty())
        .collect();
    const FILESYSTEM_AND_ADMIN_BLOCKED: &[&str] = &[
        "OUTFILE",
        "DUMPFILE",
        "LOAD_FILE",
        "PG_READ_FILE",
        "PG_READ_BINARY_FILE",
        "PG_LS_DIR",
        "PG_RELOAD_CONF",
        "LO_IMPORT",
        "LO_EXPORT",
        "DBLINK",
        "DBLINK_EXEC",
    ];
    for tok in &tokens {
        if FILESYSTEM_AND_ADMIN_BLOCKED.contains(tok) {
            return Err(format!(
                "数据读写模式（data_rw）禁止服务器文件或外部扩展函数 `{tok}`，如需执行请切换至「完全访问」。"
            ));
        }
    }
    Ok(())
}

/// Validate a Redis command for `conch_redis_execute`:
/// - Always allows read-only inspection commands.
/// - In `data_rw` (`allow_admin = false`), allows data read/write commands (`SET`, `DEL`, `HSET`, `EXPIRE`, `LPUSH`, `ZADD`, etc.)
///   while blocking destructive server-admin / flush / Lua / ACL / replication commands.
/// - In `full` (`allow_admin = true`), allows any syntactically valid command without control chars.
pub fn validate_write_redis_command(command: &str, allow_admin: bool) -> Result<Vec<String>, String> {
    let trimmed = command.trim();
    if trimmed.is_empty() {
        return Err("Redis 命令不能为空。".into());
    }
    if trimmed.len() > 4096 || trimmed.chars().any(char::is_control) {
        return Err("Redis 命令过长或包含控制字符。".into());
    }
    if let Ok(tokens) = validate_readonly_redis_command(trimmed) {
        return Ok(tokens);
    }
    let tokens = shell_words::split(trimmed)
        .map_err(|e| format!("无法解析 Redis 命令参数：{e}"))?;
    let Some(cmd) = tokens.first() else {
        return Err("Redis 命令不能为空。".into());
    };
    if allow_admin {
        return Ok(tokens);
    }
    let verb = cmd.to_ascii_uppercase();
    const ADMIN_BLOCKED_IN_DATA_RW: &[&str] = &[
        "FLUSHDB",
        "FLUSHALL",
        "CONFIG",
        "SHUTDOWN",
        "DEBUG",
        "SLAVEOF",
        "REPLICAOF",
        "MIGRATE",
        "RESTORE",
        "ACL",
        "MODULE",
        "SCRIPT",
        "EVAL",
        "EVALSHA",
        "EVAL_RO",
        "EVALSHA_RO",
        "FCALL",
        "FCALL_RO",
        "FUNCTION",
        "SAVE",
        "BGSAVE",
        "BGREWRITEAOF",
        "CLIENT",
        "CLUSTER",
        "FAILOVER",
        "SWAPDB",
        "KEYS",
        "MONITOR",
        "SYNC",
        "PSYNC",
        "LATENCY",
        "SLOWLOG",
    ];
    if ADMIN_BLOCKED_IN_DATA_RW.contains(&verb.as_str()) {
        return Err(format!(
            "数据读写模式（data_rw）已拦截高危或管理类 Redis 命令 `{verb}`；如确需执行请在 Conch「设置 → MCP」将权限级别设为「完全访问」。"
        ));
    }
    Ok(tokens)
}

pub(crate) fn is_sensitive_column_name(col: &str) -> bool {
    let lower = col.trim().to_ascii_lowercase();
    const PATTERNS: &[&str] = &[
        "password",
        "passwd",
        "pwd",
        "secret",
        "api_key",
        "apikey",
        "private_key",
        "privatekey",
        "access_key",
        "accesskey",
        "auth_token",
        "access_token",
        "refresh_token",
        "session_token",
        "jwt",
        "credential",
        "salt",
    ];
    PATTERNS.iter().any(|p| lower.contains(p))
}

/// Mask values in columns whose names indicate credentials or secrets before
/// returning query results to MCP clients or AI Agents.
pub fn redact_sensitive_sql_result(res: &mut SqlQueryResult) {
    redact_sensitive_columns_and_rows(&res.columns, &mut res.rows);
}

pub fn redact_sensitive_columns_and_rows(
    columns: &[String],
    rows: &mut [Vec<Option<String>>],
) {
    let sensitive_indices: Vec<usize> = columns
        .iter()
        .enumerate()
        .filter_map(|(idx, col)| is_sensitive_column_name(col).then_some(idx))
        .collect();
    if sensitive_indices.is_empty() {
        return;
    }
    for row in rows {
        for &idx in &sensitive_indices {
            if let Some(cell) = row.get_mut(idx) {
                if cell.is_some() {
                    *cell = Some("[REDACTED]".into());
                }
            }
        }
    }
}
