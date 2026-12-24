use super::*;

impl ToolExecutor {
    pub(super) async fn tool_sql_readonly(&self, args: &Value) -> Result<String, String> {
        let query = args
            .get("query")
            .or_else(|| args.get("sql"))
            .or_else(|| args.get("command"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                "missing required string argument 'query' / 'sql' / 'command'".to_string()
            })?;

        let target_hint = args
            .get("alias")
            .or_else(|| args.get("target"))
            .and_then(Value::as_str)
            .map(str::trim);
        let db = self.resolve_db_target(target_hint)?;

        let max_rows = args
            .get("max_rows")
            .and_then(Value::as_u64)
            .unwrap_or(DEFAULT_SQL_MAX_ROWS as u64)
            .clamp(1, MAX_DB_QUERY_ROWS as u64) as usize;

        match db.engine.as_str() {
            "mysql" => {
                let normalized = validate_and_normalize_readonly_sql(query, max_rows)?;
                exec_mysql_readonly(&db.raw_dsn, &normalized).await
            }
            "postgres" => {
                let normalized = validate_and_normalize_readonly_sql(query, max_rows)?;
                exec_postgres_readonly(&db.raw_dsn, &normalized).await
            }
            "redis" => exec_redis_readonly(&db.raw_dsn, query).await,
            other => Err(format!("unsupported db engine '{other}'")),
        }
    }

    pub(super) async fn tool_db_inspect(&self, args: &Value) -> Result<String, String> {
        let target_hint = args
            .get("alias")
            .or_else(|| args.get("target"))
            .and_then(Value::as_str)
            .map(str::trim);
        let db = self.resolve_db_target(target_hint)?;

        let action = args
            .get("action")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "missing required string argument 'action'".to_string())?
            .to_ascii_lowercase();

        let database = match args
            .get("database")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(d) => Some(validate_sql_ident(d, "database")?),
            None => None,
        };

        let sql_arg = args
            .get("sql")
            .or_else(|| args.get("query"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());

        match db.engine.as_str() {
            "mysql" => {
                self.inspect_mysql(db, &action, database.as_deref(), sql_arg)
                    .await
            }
            "postgres" => {
                self.inspect_postgres(db, &action, database.as_deref(), sql_arg)
                    .await
            }
            "redis" => self.inspect_redis(db, &action).await,
            other => Err(format!("unsupported db engine '{other}'")),
        }
    }

    async fn inspect_mysql(
        &self,
        db: &DbTarget,
        action: &str,
        database: Option<&str>,
        sql_arg: Option<&str>,
    ) -> Result<String, String> {
        match action {
            "overview" => {
                let server = exec_mysql_readonly(
                    &db.raw_dsn,
                    "SELECT VERSION() AS version, @@hostname AS hostname, @@uptime AS uptime_secs, @@max_connections AS max_connections",
                )
                .await?;
                let status = exec_mysql_readonly(
                    &db.raw_dsn,
                    "SHOW GLOBAL STATUS WHERE Variable_name IN ('Threads_connected','Threads_running','Questions','Slow_queries','Innodb_buffer_pool_reads','Innodb_buffer_pool_read_requests','Aborted_connects')",
                )
                .await?;
                Ok(json!({
                    "alias": db.alias,
                    "engine": "mysql",
                    "action": "overview",
                    "server": server.trim(),
                    "status": status.trim(),
                })
                .to_string())
            }
            "processlist" => {
                exec_mysql_readonly(
                    &db.raw_dsn,
                    "SELECT ID, USER, HOST, DB, COMMAND, TIME, STATE, LEFT(INFO, 240) AS INFO \
                     FROM information_schema.PROCESSLIST \
                     WHERE COMMAND != 'Sleep' OR TIME > 5 \
                     ORDER BY TIME DESC LIMIT 100",
                )
                .await
            }
            "locks" => {
                let ps_q = "SELECT REQUESTING_ENGINE_LOCK_ID, REQUESTING_ENGINE_TRANSACTION_ID, \
                            BLOCKING_ENGINE_LOCK_ID, BLOCKING_ENGINE_TRANSACTION_ID \
                            FROM performance_schema.data_lock_waits LIMIT 50";
                match exec_mysql_readonly(&db.raw_dsn, ps_q).await {
                    Ok(out) => Ok(out),
                    Err(_) => {
                        let legacy_q = "SELECT requesting_trx_id, requested_lock_id, blocking_trx_id, blocking_lock_id \
                                        FROM information_schema.INNODB_LOCK_WAITS LIMIT 50";
                        match exec_mysql_readonly(&db.raw_dsn, legacy_q).await {
                            Ok(out) => Ok(out),
                            Err(_) => {
                                let st = exec_mysql_readonly(&db.raw_dsn, "SHOW ENGINE INNODB STATUS")
                                    .await?;
                                Ok(truncate_chars(&st, 16 * 1024))
                            }
                        }
                    }
                }
            }
            "databases" => {
                exec_mysql_readonly(
                    &db.raw_dsn,
                    "SELECT table_schema AS db_name, COUNT(*) AS table_count, \
                     ROUND(SUM(COALESCE(data_length,0) + COALESCE(index_length,0)) / 1024 / 1024, 2) AS total_mb \
                     FROM information_schema.TABLES \
                     GROUP BY table_schema ORDER BY total_mb DESC LIMIT 100",
                )
                .await
            }
            "tables" => {
                let q = if let Some(d) = database {
                    format!(
                        "SELECT table_schema, table_name, engine, table_rows, \
                         ROUND(COALESCE(data_length,0) / 1024 / 1024, 2) AS data_mb, \
                         ROUND(COALESCE(index_length,0) / 1024 / 1024, 2) AS index_mb \
                         FROM information_schema.TABLES \
                         WHERE table_schema = '{d}' \
                         ORDER BY (COALESCE(data_length,0) + COALESCE(index_length,0)) DESC LIMIT 30"
                    )
                } else {
                    "SELECT table_schema, table_name, engine, table_rows, \
                     ROUND(COALESCE(data_length,0) / 1024 / 1024, 2) AS data_mb, \
                     ROUND(COALESCE(index_length,0) / 1024 / 1024, 2) AS index_mb \
                     FROM information_schema.TABLES \
                     WHERE table_schema NOT IN ('information_schema','mysql','performance_schema','sys') \
                     ORDER BY (COALESCE(data_length,0) + COALESCE(index_length,0)) DESC LIMIT 30"
                        .to_string()
                };
                exec_mysql_readonly(&db.raw_dsn, &q).await
            }
            "innodb_status" => {
                let raw = exec_mysql_readonly(&db.raw_dsn, "SHOW ENGINE INNODB STATUS").await?;
                Ok(truncate_chars(&raw, 16 * 1024))
            }
            "slow_vars" => {
                exec_mysql_readonly(
                    &db.raw_dsn,
                    "SHOW VARIABLES WHERE Variable_name IN \
                     ('slow_query_log','long_query_time','max_connections','innodb_buffer_pool_size',\
                      'wait_timeout','lock_wait_timeout','tx_isolation','transaction_isolation')",
                )
                .await
            }
            "explain" => {
                let sql = sql_arg
                    .ok_or_else(|| "action='explain' requires non-empty 'sql'".to_string())?;
                let validated = validate_and_normalize_readonly_sql(sql, MAX_DB_QUERY_ROWS)?;
                let explain_q = if validated.to_ascii_uppercase().starts_with("EXPLAIN ") {
                    validated
                } else {
                    format!("EXPLAIN {validated}")
                };
                exec_mysql_readonly(&db.raw_dsn, &explain_q).await
            }
            other => Err(format!(
                "unsupported mysql inspect action '{other}': allowed overview, processlist, locks, databases, tables, innodb_status, slow_vars, explain"
            )),
        }
    }

    async fn inspect_postgres(
        &self,
        db: &DbTarget,
        action: &str,
        database: Option<&str>,
        sql_arg: Option<&str>,
    ) -> Result<String, String> {
        match action {
            "overview" => {
                exec_postgres_readonly(
                    &db.raw_dsn,
                    "SELECT version(), current_database() AS database, \
                     pg_postmaster_start_time() AS started_at, \
                     (SELECT count(*) FROM pg_stat_activity) AS active_connections, \
                     current_setting('max_connections') AS max_connections",
                )
                .await
            }
            "activity" => {
                exec_postgres_readonly(
                    &db.raw_dsn,
                    "SELECT pid, usename, client_addr, datname, state, wait_event_type, wait_event, \
                     EXTRACT(EPOCH FROM (now() - query_start))::int AS secs, LEFT(query, 240) AS query \
                     FROM pg_stat_activity \
                     WHERE state != 'idle' OR now() - state_change > interval '5 seconds' \
                     ORDER BY query_start ASC NULLS LAST LIMIT 100",
                )
                .await
            }
            "locks" => {
                exec_postgres_readonly(
                    &db.raw_dsn,
                    "SELECT blocked_locks.pid AS blocked_pid, blocked_activity.usename AS blocked_user, \
                     blocking_locks.pid AS blocking_pid, blocking_activity.usename AS blocking_user, \
                     LEFT(blocked_activity.query, 180) AS blocked_query, \
                     LEFT(blocking_activity.query, 180) AS blocking_query \
                     FROM pg_catalog.pg_locks blocked_locks \
                     JOIN pg_catalog.pg_stat_activity blocked_activity ON blocked_activity.pid = blocked_locks.pid \
                     JOIN pg_catalog.pg_locks blocking_locks ON blocking_locks.locktype = blocked_locks.locktype \
                       AND blocking_locks.database IS NOT DISTINCT FROM blocked_locks.database \
                       AND blocking_locks.relation IS NOT DISTINCT FROM blocked_locks.relation \
                       AND blocking_locks.page IS NOT DISTINCT FROM blocked_locks.page \
                       AND blocking_locks.tuple IS NOT DISTINCT FROM blocked_locks.tuple \
                       AND blocking_locks.pid != blocked_locks.pid \
                     JOIN pg_catalog.pg_stat_activity blocking_activity ON blocking_activity.pid = blocking_locks.pid \
                     WHERE NOT blocked_locks.granted LIMIT 50",
                )
                .await
            }
            "databases" => {
                exec_postgres_readonly(
                    &db.raw_dsn,
                    "SELECT datname, pg_size_pretty(pg_database_size(datname)) AS size, \
                     ROUND(pg_database_size(datname) / 1024.0 / 1024.0, 2) AS total_mb \
                     FROM pg_database WHERE NOT datistemplate \
                     ORDER BY pg_database_size(datname) DESC LIMIT 100",
                )
                .await
            }
            "tables" => {
                let q = if let Some(schema) = database {
                    format!(
                        "SELECT schemaname, relname, n_live_tup, n_dead_tup, \
                         pg_size_pretty(pg_total_relation_size(relid)) AS total_size \
                         FROM pg_stat_user_tables WHERE schemaname = '{schema}' \
                         ORDER BY pg_total_relation_size(relid) DESC LIMIT 30"
                    )
                } else {
                    "SELECT schemaname, relname, n_live_tup, n_dead_tup, \
                     pg_size_pretty(pg_total_relation_size(relid)) AS total_size \
                     FROM pg_stat_user_tables \
                     ORDER BY pg_total_relation_size(relid) DESC LIMIT 30"
                        .to_string()
                };
                exec_postgres_readonly(&db.raw_dsn, &q).await
            }
            "indexes" => {
                let q = if let Some(schema) = database {
                    format!(
                        "SELECT schemaname, relname, indexrelname, idx_scan, \
                         pg_size_pretty(pg_relation_size(indexrelid)) AS index_size \
                         FROM pg_stat_user_indexes WHERE schemaname = '{schema}' \
                         ORDER BY pg_relation_size(indexrelid) DESC LIMIT 30"
                    )
                } else {
                    "SELECT schemaname, relname, indexrelname, idx_scan, \
                     pg_size_pretty(pg_relation_size(indexrelid)) AS index_size \
                     FROM pg_stat_user_indexes \
                     ORDER BY pg_relation_size(indexrelid) DESC LIMIT 30"
                        .to_string()
                };
                exec_postgres_readonly(&db.raw_dsn, &q).await
            }
            "explain" => {
                let sql = sql_arg
                    .ok_or_else(|| "action='explain' requires non-empty 'sql'".to_string())?;
                let validated = validate_and_normalize_readonly_sql(sql, MAX_DB_QUERY_ROWS)?;
                let explain_q = if validated.to_ascii_uppercase().starts_with("EXPLAIN ") {
                    validated
                } else {
                    format!("EXPLAIN {validated}")
                };
                exec_postgres_readonly(&db.raw_dsn, &explain_q).await
            }
            other => Err(format!(
                "unsupported postgres inspect action '{other}': allowed overview, activity, locks, databases, tables, indexes, explain"
            )),
        }
    }

    async fn inspect_redis(&self, db: &DbTarget, action: &str) -> Result<String, String> {
        match action {
            "overview" => {
                let server = exec_redis_readonly(&db.raw_dsn, "INFO server").await?;
                let memory = exec_redis_readonly(&db.raw_dsn, "INFO memory").await?;
                let stats = exec_redis_readonly(&db.raw_dsn, "INFO stats").await?;
                let clients = exec_redis_readonly(&db.raw_dsn, "INFO clients").await?;
                Ok(json!({
                    "alias": db.alias,
                    "engine": "redis",
                    "action": "overview",
                    "server": server.trim(),
                    "memory": memory.trim(),
                    "stats": stats.trim(),
                    "clients": clients.trim(),
                })
                .to_string())
            }
            "slowlog" => exec_redis_readonly(&db.raw_dsn, "SLOWLOG GET 20").await,
            "clients" => exec_redis_readonly(&db.raw_dsn, "CLIENT LIST").await,
            "latency" => exec_redis_readonly(&db.raw_dsn, "LATENCY LATEST").await,
            "keyspace" => {
                let dbsize = exec_redis_readonly(&db.raw_dsn, "DBSIZE").await?;
                let keyspace = exec_redis_readonly(&db.raw_dsn, "INFO keyspace").await?;
                Ok(json!({
                    "alias": db.alias,
                    "engine": "redis",
                    "action": "keyspace",
                    "dbsize": dbsize.trim(),
                    "keyspace": keyspace.trim(),
                })
                .to_string())
            }
            other => Err(format!(
                "unsupported redis inspect action '{other}': allowed overview, slowlog, clients, latency, keyspace"
            )),
        }
    }

    fn resolve_db_target(&self, hint: Option<&str>) -> Result<&DbTarget, String> {
        if self.db_targets.is_empty() {
            return Err("no database configured".to_string());
        }
        let Some(h) = hint.filter(|s| !s.is_empty()) else {
            return Ok(&self.db_targets[0]);
        };
        let norm_h = if h.eq_ignore_ascii_case("postgresql") {
            "postgres"
        } else {
            h
        };
        if let Some(found) = self
            .db_targets
            .iter()
            .find(|t| t.alias.eq_ignore_ascii_case(norm_h) || t.engine.eq_ignore_ascii_case(norm_h))
        {
            return Ok(found);
        }
        if let Ok(idx) = h.parse::<usize>() {
            if let Some(found) = self.db_targets.get(idx) {
                return Ok(found);
            }
        }
        Err(format!(
            "unknown db alias '{h}' (available: {})",
            self.db_targets
                .iter()
                .map(|t| format!("{} ({})", t.alias, t.engine))
                .collect::<Vec<_>>()
                .join(", ")
        ))
    }
}

pub(super) fn split_inline_alias_dsn(raw: &str) -> (Option<String>, String) {
    let trimmed = raw.trim();
    match trimmed.split_once('=') {
        Some((lhs, rhs))
            if !lhs.contains("://")
                && !lhs.is_empty()
                && lhs
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
                && rhs.contains("://") =>
        {
            (Some(lhs.to_string()), rhs.trim().to_string())
        }
        _ => (None, trimmed.to_string()),
    }
}

pub(super) fn split_alias_spec(spec: &str, flag: &str) -> Result<(Option<String>, String), String> {
    let trimmed = spec.trim();
    if trimmed.is_empty() {
        return Err(format!("{flag} value cannot be empty"));
    }
    if let Some((lhs, rhs)) = trimmed.split_once('=') {
        let alias = lhs.trim();
        let target = rhs.trim();
        if alias.is_empty() || target.is_empty() {
            return Err(format!("invalid {flag} spec '{trimmed}'"));
        }
        if !alias
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
        {
            return Err(format!("invalid database alias '{alias}' in {flag}"));
        }
        Ok((Some(alias.to_string()), target.to_string()))
    } else {
        Ok((None, trimmed.to_string()))
    }
}

pub(super) fn register_db_target(
    explicit_alias: Option<String>,
    dsn_str: &str,
    targets: &mut Vec<DbTarget>,
    engine_counts: &mut HashMap<String, usize>,
) -> Result<(), String> {
    let parsed = Url::parse(dsn_str)
        .map_err(|e| format!("invalid database DSN '{}': {e}", redact_text(dsn_str)))?;
    let engine = match parsed.scheme().to_ascii_lowercase().as_str() {
        "mysql" => "mysql".to_string(),
        "postgres" | "postgresql" => "postgres".to_string(),
        "redis" => "redis".to_string(),
        other => {
            return Err(format!(
                "unsupported database DSN scheme '{other}' (supported: mysql, postgres, redis)"
            ));
        }
    };

    let alias = match explicit_alias {
        Some(a) => {
            if a.len() > 64
                || !a
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
            {
                return Err(format!("invalid database alias '{a}'"));
            }
            a
        }
        None => {
            let count = engine_counts.entry(engine.clone()).or_insert(0);
            *count += 1;
            format!("{engine}-{count}")
        }
    };

    if targets.iter().any(|t| t.alias.eq_ignore_ascii_case(&alias)) {
        return Err(format!("duplicate database alias '{alias}'"));
    }

    targets.push(DbTarget {
        alias,
        engine,
        raw_dsn: dsn_str.to_string(),
    });
    Ok(())
}

fn validate_sql_ident(raw: &str, field: &str) -> Result<String, String> {
    if raw.is_empty()
        || raw.len() > 64
        || !raw
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '$'))
    {
        return Err(format!("invalid SQL identifier for '{field}': '{raw}'"));
    }
    Ok(raw.to_string())
}

async fn exec_mysql_readonly(dsn: &str, normalized_sql: &str) -> Result<String, String> {
    let url = Url::parse(dsn).map_err(|e| format!("invalid mysql DSN: {e}"))?;
    let host = url.host_str().unwrap_or("127.0.0.1");
    let port = url.port().unwrap_or(3306).to_string();
    let user = url.username();
    let pass = url.password().unwrap_or("");
    let db = url.path().trim_start_matches('/');

    let mut args = vec![
        "--batch".to_string(),
        "--connect-timeout=5".to_string(),
        "-h".to_string(),
        host.to_string(),
        "-P".to_string(),
        port,
    ];
    if !user.is_empty() {
        args.push("-u".to_string());
        args.push(user.to_string());
    }
    if !db.is_empty() {
        args.push(db.to_string());
    }

    let script = format!("SET SESSION TRANSACTION READ ONLY;\n{normalized_sql};\n");
    let env: Vec<(&str, &str)> = if !pass.is_empty() {
        vec![("MYSQL_PWD", pass)]
    } else {
        vec![]
    };
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    run_cmd_bounded(
        "mysql",
        &refs,
        DEFAULT_TOOL_TIMEOUT,
        Some(script.as_bytes()),
        &env,
    )
    .await
}

async fn exec_postgres_readonly(dsn: &str, normalized_sql: &str) -> Result<String, String> {
    let url = Url::parse(dsn).map_err(|e| format!("invalid postgres DSN: {e}"))?;
    let host = url.host_str().unwrap_or("127.0.0.1");
    let port = url.port().unwrap_or(5432).to_string();
    let user = url.username();
    let pass = url.password().unwrap_or("");
    let db = url.path().trim_start_matches('/');

    let mut args = vec![
        "--no-psqlrc".to_string(),
        "-v".to_string(),
        "ON_ERROR_STOP=1".to_string(),
        "-P".to_string(),
        "pager=off".to_string(),
        "-h".to_string(),
        host.to_string(),
        "-p".to_string(),
        port,
    ];
    if !user.is_empty() {
        args.push("-U".to_string());
        args.push(user.to_string());
    }
    if !db.is_empty() {
        args.push("-d".to_string());
        args.push(db.to_string());
    }

    let script = format!("{normalized_sql};\n");
    let mut env = vec![(
        "PGOPTIONS",
        "-c default_transaction_read_only=on -c statement_timeout=15000",
    )];
    if !pass.is_empty() {
        env.push(("PGPASSWORD", pass));
    }
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    run_cmd_bounded(
        "psql",
        &refs,
        DEFAULT_TOOL_TIMEOUT,
        Some(script.as_bytes()),
        &env,
    )
    .await
}

/// Pure-Rust zero-dependency Redis TCP RESP2 read-only client.
pub async fn exec_redis_readonly(dsn: &str, query: &str) -> Result<String, String> {
    let tokens =
        shell_words::split(query).map_err(|e| format!("failed to parse Redis command: {e}"))?;
    if tokens.is_empty() {
        return Err("Redis command is empty".to_string());
    }
    validate_redis_readonly_tokens(&tokens)?;

    let url = Url::parse(dsn).map_err(|e| format!("invalid redis DSN: {e}"))?;
    let host = url.host_str().unwrap_or("127.0.0.1");
    let port = url.port().unwrap_or(6379);
    let addr = format!("{host}:{port}");

    let stream = time::timeout(Duration::from_secs(5), TcpStream::connect(&addr))
        .await
        .map_err(|_| format!("redis connect timed out: {addr}"))?
        .map_err(|e| format!("redis connect failed: {e}"))?;
    let _ = stream.set_nodelay(true);

    let (read_half, mut write_half) = stream.into_split();
    let mut reader = TokioBufReader::new(read_half);

    if let Some(pass) = url.password() {
        let user = url.username();
        let auth_cmd: Vec<&str> = if !user.is_empty() && user != "default" {
            vec!["AUTH", user, pass]
        } else {
            vec!["AUTH", pass]
        };
        let wire = encode_resp_array(&auth_cmd);
        write_half
            .write_all(&wire)
            .await
            .map_err(|e| format!("redis AUTH write failed: {e}"))?;
        let resp = time::timeout(Duration::from_secs(5), read_resp_value(&mut reader, 0))
            .await
            .map_err(|_| "redis AUTH timed out".to_string())??;
        if resp.starts_with("ERR:") {
            return Err("redis AUTH failed".to_string());
        }
    }

    let cmd_refs: Vec<&str> = tokens.iter().map(String::as_str).collect();
    let wire = encode_resp_array(&cmd_refs);
    write_half
        .write_all(&wire)
        .await
        .map_err(|e| format!("redis write failed: {e}"))?;

    let resp = time::timeout(DEFAULT_TOOL_TIMEOUT, read_resp_value(&mut reader, 0))
        .await
        .map_err(|_| "redis command timed out".to_string())??;
    Ok(resp)
}

/// Strict whitelist for Redis read-only diagnostics commands.
pub fn validate_redis_readonly_tokens(tokens: &[String]) -> Result<(), String> {
    if tokens.is_empty() {
        return Err("empty redis command".to_string());
    }
    let cmd = tokens[0].to_ascii_uppercase();
    let sub = tokens.get(1).map(|s| s.to_ascii_uppercase());

    if REDIS_ALLOWED_READONLY_CMDS.contains(&cmd.as_str()) {
        if cmd == "SLOWLOG" && sub.as_deref() == Some("RESET") {
            return Err("SLOWLOG RESET is forbidden in read-only mode".to_string());
        }
        if cmd == "LATENCY" && sub.as_deref() == Some("RESET") {
            return Err("LATENCY RESET is forbidden in read-only mode".to_string());
        }
        return Ok(());
    }
    if cmd == "CLIENT" && sub.as_deref() == Some("LIST") {
        return Ok(());
    }
    if cmd == "CONFIG" && sub.as_deref() == Some("GET") {
        if let Some(arg) = tokens.get(2) {
            let lower = arg.to_ascii_lowercase();
            if lower.contains("pass") || lower.contains("auth") || lower == "*" {
                return Err("CONFIG GET for auth/password/wildcard keys is forbidden".to_string());
            }
        }
        return Ok(());
    }
    if cmd == "MEMORY" && sub.as_deref() == Some("STATS") {
        return Ok(());
    }

    Err(format!(
        "forbidden Redis command '{}': allowed read-only whitelist is INFO, SLOWLOG, LATENCY, CLIENT LIST, DBSIZE, CONFIG GET, MEMORY STATS",
        tokens.join(" ")
    ))
}

fn encode_resp_array(parts: &[&str]) -> Vec<u8> {
    let mut buf = format!("*{}\r\n", parts.len()).into_bytes();
    for p in parts {
        buf.extend_from_slice(format!("${}\r\n", p.len()).as_bytes());
        buf.extend_from_slice(p.as_bytes());
        buf.extend_from_slice(b"\r\n");
    }
    buf
}

fn read_resp_value<'a, R>(
    reader: &'a mut TokioBufReader<R>,
    depth: usize,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<String, String>> + Send + 'a>>
where
    R: tokio::io::AsyncRead + Unpin + Send,
{
    Box::pin(async move {
        if depth > 8 {
            return Err("RESP nesting depth exceeded".to_string());
        }
        let mut line = String::new();
        let n = reader
            .read_line(&mut line)
            .await
            .map_err(|e| format!("redis read failed: {e}"))?;
        if n == 0 {
            return Err("redis closed connection unexpectedly".to_string());
        }
        let trimmed = line.trim_end_matches(['\r', '\n']);
        let (prefix, rest) = trimmed.split_at(1.min(trimmed.len()));
        match prefix {
            "+" => Ok(rest.to_string()),
            "-" => Ok(format!("ERR: {rest}")),
            ":" => Ok(rest.to_string()),
            "$" => {
                let len: isize = rest
                    .parse()
                    .map_err(|_| format!("invalid RESP bulk length: {rest}"))?;
                if len < 0 {
                    return Ok("(nil)".to_string());
                }
                let ulen = (len as usize).min(MAX_TOOL_OUTPUT_BYTES * 2);
                let mut data = vec![0u8; ulen];
                reader
                    .read_exact(&mut data)
                    .await
                    .map_err(|e| format!("redis bulk read failed: {e}"))?;
                let mut crlf = [0u8; 2];
                let _ = reader.read_exact(&mut crlf).await;
                Ok(String::from_utf8_lossy(&data).into_owned())
            }
            "*" => {
                let count: isize = rest
                    .parse()
                    .map_err(|_| format!("invalid RESP array length: {rest}"))?;
                if count < 0 {
                    return Ok("(nil)".to_string());
                }
                let capped = (count as usize).min(200);
                let mut items = Vec::with_capacity(capped);
                for _ in 0..capped {
                    items.push(read_resp_value(reader, depth + 1).await?);
                }
                Ok(items.join("\n"))
            }
            other => Err(format!("unexpected RESP prefix '{other}'")),
        }
    })
}
