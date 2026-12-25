//! Read-only Database (SQLite / PostgreSQL / MySQL) & Redis MCP tools.
//!
//! Enforces per-connection `mcpAccess` (`inherit` / `readonly` / `disabled`),
//! environment scoping (`local` / `dev` / `staging` / `prod` with stricter SSH jump-host
//! env inheritance), strict SQL/Redis read-only validation, sensitive column masking,
//! and bounded 32 KiB JSON responses.

use super::{
    tools::{redact_and_cap, str_arg, DispatchErr, DispatchOk, MAX_OUTPUT_BYTES},
    McpConfig, ServerShared,
};
use crate::{
    sql_client::readonly_guard::parse_db_meta,
    store::{DbConnectionRecord, Store},
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpDbConnectionInfo {
    pub id: String,
    pub name: String,
    pub db_type: String,
    pub host: String,
    pub port: u16,
    pub database_name: String,
    pub ssh_host_id: Option<i64>,
    pub env: String,
    pub read_only: bool,
    pub mcp_access: String,
    #[serde(default)]
    pub writable: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub write_blocker: Option<String>,
}

fn env_severity(env: &str) -> u8 {
    match env.trim().to_ascii_lowercase().as_str() {
        "prod" => 4,
        "staging" => 3,
        "dev" => 2,
        "local" => 1,
        _ => 2,
    }
}

/// Resolve the effective environment of a database connection, taking the stricter
/// environment among `optionsJson.env`, the Schema v10 `env_tag` column, and its
/// optional SSH jump host.
pub(crate) fn resolve_effective_db_env(store: &Store, rec: &DbConnectionRecord) -> String {
    let meta = parse_db_meta(&rec.options_json);
    let has_explicit_json_env = serde_json::from_str::<serde_json::Value>(&rec.options_json)
        .ok()
        .and_then(|v| v.get("env").and_then(serde_json::Value::as_str).map(|s| !s.trim().is_empty()))
        .unwrap_or(false);
    let mut effective = meta.env;
    let col_env = rec.env_tag.trim().to_ascii_lowercase();
    if matches!(col_env.as_str(), "local" | "dev" | "staging" | "prod")
        && (!has_explicit_json_env || env_severity(&col_env) > env_severity(&effective))
    {
        effective = col_env;
    }
    if let Some(host_id) = rec.ssh_host_id {
        if let Ok(host) = store.host_by_id(host_id) {
            let host_env = host.env.trim().to_ascii_lowercase();
            if matches!(host_env.as_str(), "prod" | "staging" | "dev")
                && env_severity(&host_env) > env_severity(&effective)
            {
                effective = host_env;
            }
        }
    }
    effective
}

pub(crate) fn is_db_connection_allowed(
    cfg: &McpConfig,
    effective_env: &str,
    mcp_access: &str,
) -> bool {
    match mcp_access {
        "disabled" => false,
        "readonly" | "readwrite" => true,
        _ => {
            if effective_env == "local" {
                cfg.allow_local_session
            } else {
                cfg.is_env_allowed(effective_env)
            }
        }
    }
}

pub(crate) fn check_db_connection_writable(
    cfg: &McpConfig,
    info: &McpDbConnectionInfo,
) -> Result<(), String> {
    if !cfg.allows_data_write() {
        return Err(
            "当前 MCP 权限级别为「只读 (readonly)」，已禁止写入数据库。请在 Conch「设置 → MCP」将权限级别调整为「数据读写」或「完全访问」。"
                .into(),
        );
    }
    if info.mcp_access == "disabled" {
        return Err(format!(
            "数据库连接「{}」已配置为禁止 MCP 访问，已拒绝写入。",
            info.name
        ));
    }
    if info.mcp_access == "readonly" {
        return Err(format!(
            "数据库连接「{}」的单连接 MCP 策略为「仅允许只读 (readonly)」，已拒绝写入。请在 Conch「数据库」工作台编辑该连接，将「MCP 访问」设为「允许 MCP 读写」或「跟随全局策略」。",
            info.name
        ));
    }
    if info.mcp_access != "readwrite" {
        let env_ok = if info.env == "local" {
            cfg.allow_local_session
        } else {
            cfg.is_env_allowed(&info.env)
        };
        if !env_ok {
            return Err(format!(
                "数据库连接「{}」所属环境（{}）不在当前 MCP 允许白名单内，请在「数据库」工作台将其设为「允许 MCP 读写」或调整 MCP 环境白名单。",
                info.name,
                info.env.to_uppercase()
            ));
        }
    }
    if info.read_only {
        return Err(format!(
            "数据库连接「{}」在数据库工作台开启了只读保护（RO 锁），已阻止写入。如确认需要写入，请先在 Conch「数据库」工作台编辑该连接并关闭「只读模式」。",
            info.name
        ));
    }
    Ok(())
}

pub(crate) fn build_db_connection_info(
    store: &Store,
    rec: &DbConnectionRecord,
) -> McpDbConnectionInfo {
    let meta = parse_db_meta(&rec.options_json);
    let env = resolve_effective_db_env(store, rec);
    McpDbConnectionInfo {
        id: rec.id.clone(),
        name: rec.name.clone(),
        db_type: rec.db_type.clone(),
        host: if rec.db_type == "sqlite" {
            "<local-sqlite>".into()
        } else {
            rec.host.clone()
        },
        port: rec.port,
        database_name: rec.database_name.clone(),
        ssh_host_id: rec.ssh_host_id,
        env,
        read_only: meta.read_only || rec.read_only,
        mcp_access: meta.mcp_access,
        writable: false,
        write_blocker: None,
    }
}

fn default_mcp_access_level() -> String {
    "readonly".into()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DbConnectionsVisibilityReport {
    pub connections: Vec<McpDbConnectionInfo>,
    /// `"ok" | "unconfigured" | "filtered_by_scope"`
    pub status: String,
    #[serde(default = "default_mcp_access_level")]
    pub mcp_access_level: String,
    pub visible_count: usize,
    pub configured_total: usize,
    pub filtered_count: usize,
    pub blocked_by_env_count: usize,
    pub disabled_count: usize,
    pub blocked_by_host_allowlist_count: usize,
    pub allowed_envs: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
}

pub(crate) fn list_db_connections_report_from_store(
    store: &Store,
    cfg: &McpConfig,
    host_filter: Option<&dyn Fn(i64) -> bool>,
) -> Result<DbConnectionsVisibilityReport, String> {
    let conns = store.db_connection_list()?;
    let configured_total = conns.len();
    let mut connections = Vec::new();
    let mut blocked_by_env_count = 0usize;
    let mut disabled_count = 0usize;
    let mut blocked_by_host_allowlist_count = 0usize;

    for rec in conns {
        if let (Some(filter), Some(hid)) = (host_filter, rec.ssh_host_id) {
            if !filter(hid) {
                blocked_by_host_allowlist_count += 1;
                continue;
            }
        }
        let mut info = build_db_connection_info(store, &rec);
        if info.mcp_access == "disabled" {
            disabled_count += 1;
            continue;
        }
        if !is_db_connection_allowed(cfg, &info.env, &info.mcp_access) {
            blocked_by_env_count += 1;
            continue;
        }
        match check_db_connection_writable(cfg, &info) {
            Ok(()) => {
                info.writable = true;
                info.write_blocker = None;
            }
            Err(reason) => {
                info.writable = false;
                info.write_blocker = Some(reason);
            }
        }
        connections.push(info);
    }

    let visible_count = connections.len();
    let filtered_count = configured_total.saturating_sub(visible_count);
    let (status, hint) = if configured_total == 0 {
        (
            "unconfigured",
            Some(
                "尚未在 Conch 中配置任何数据库连接。请在桌面端「数据库」工作台新增只读连接（支持 MongoDB / MySQL / PostgreSQL / ClickHouse / SQLite / Redis）；生产环境日志库建议勾选只读并将「MCP 访问」设为「仅允许只读 (readonly)」。"
                    .to_string(),
            ),
        )
    } else if visible_count == 0 {
        let mut reasons = Vec::new();
        if blocked_by_env_count > 0 {
            reasons.push(format!(
                "{blocked_by_env_count} 个连接所属环境不在当前 MCP 允许范围（allowedEnvs=[{}]）内",
                cfg.allowed_envs.join(", ")
            ));
        }
        if disabled_count > 0 {
            reasons.push(format!(
                "{disabled_count} 个连接的「MCP 访问」设为禁用（disabled）"
            ));
        }
        if blocked_by_host_allowlist_count > 0 {
            reasons.push(format!(
                "{blocked_by_host_allowlist_count} 个连接关联的 SSH 跳板机不在当前 --hosts 白名单内"
            ));
        }
        (
            "filtered_by_scope",
            Some(format!(
                "当前作用域无可用数据库连接（Conch 共已配置 {configured_total} 个，均被策略过滤：{}）。可在 Conch「数据库」工作台将目标只读连接的「MCP 访问」改为「仅允许只读 (readonly)」，或在「设置 → MCP」调整允许环境白名单。",
                reasons.join("；")
            )),
        )
    } else if filtered_count > 0 {
        (
            "ok",
            Some(format!(
                "已返回 {visible_count} 个可见连接；另有 {filtered_count} 个连接因 MCP 环境策略或单连接访问开关未展示。"
            )),
        )
    } else {
        ("ok", None)
    };

    Ok(DbConnectionsVisibilityReport {
        connections,
        status: status.into(),
        mcp_access_level: cfg.normalized_access_level().into(),
        visible_count,
        configured_total,
        filtered_count,
        blocked_by_env_count,
        disabled_count,
        blocked_by_host_allowlist_count,
        allowed_envs: cfg.allowed_envs.clone(),
        hint,
    })
}

pub(crate) fn list_allowed_db_connections_from_store(
    store: &Store,
    cfg: &McpConfig,
    host_filter: Option<&dyn Fn(i64) -> bool>,
) -> Result<Vec<McpDbConnectionInfo>, String> {
    Ok(list_db_connections_report_from_store(store, cfg, host_filter)?.connections)
}

pub(crate) fn ensure_db_connection_allowed(
    store: &Store,
    connection_id: &str,
    cfg: &McpConfig,
    host_filter: Option<&dyn Fn(i64) -> bool>,
) -> Result<McpDbConnectionInfo, String> {
    let rec = store.db_connection_get(connection_id)?;
    if let (Some(filter), Some(hid)) = (host_filter, rec.ssh_host_id) {
        if !filter(hid) {
            return Err(format!(
                "数据库连接「{}」关联的 SSH 跳板机 (id={hid}) 不在当前允许主机白名单内，已拒绝访问。",
                rec.name
            ));
        }
    }
    let info = build_db_connection_info(store, &rec);
    if info.mcp_access == "disabled" {
        return Err(format!(
            "数据库连接「{}」已配置为禁止 MCP 访问，已拒绝执行。",
            info.name
        ));
    }
    if !is_db_connection_allowed(cfg, &info.env, &info.mcp_access) {
        return Err(format!(
            "数据库连接「{}」所属环境（{}）不在当前 MCP 允许白名单内，请在数据库工作台将其设置为「允许 MCP 只读」或调整 MCP 环境策略。",
            info.name,
            info.env.to_uppercase()
        ));
    }
    Ok(info)
}

pub(crate) fn ensure_db_connection_writable(
    store: &Store,
    connection_id: &str,
    cfg: &McpConfig,
    host_filter: Option<&dyn Fn(i64) -> bool>,
) -> Result<McpDbConnectionInfo, String> {
    let rec = store.db_connection_get(connection_id)?;
    if let (Some(filter), Some(hid)) = (host_filter, rec.ssh_host_id) {
        if !filter(hid) {
            return Err(format!(
                "数据库连接「{}」关联的 SSH 跳板机 (id={hid}) 不在当前允许主机白名单内，已拒绝写入。",
                rec.name
            ));
        }
    }
    let mut info = build_db_connection_info(store, &rec);
    check_db_connection_writable(cfg, &info)?;
    info.writable = true;
    Ok(info)
}

pub(super) fn is_db_tool(name: &str) -> bool {
    matches!(
        name,
        "conch_db_connections"
            | "conch_db_list_databases"
            | "conch_db_list_tables"
            | "conch_db_describe_table"
            | "conch_db_query"
            | "conch_db_execute"
            | "conch_db_tx"
            | "conch_redis_databases"
            | "conch_redis_scan_keys"
            | "conch_redis_get_key"
            | "conch_redis_query"
            | "conch_redis_execute"
    )
}

pub(super) fn definitions_for_config(cfg: &McpConfig) -> Vec<Value> {
    let mut defs = definitions();
    if cfg.allows_data_write() {
        defs.push(json!({
            "name": "conch_db_execute",
            "description": "在允许写入的数据库连接上安全执行单条或多条 SQL（MySQL/PostgreSQL/SQLite/ClickHouse）或 MongoDB 写命令。支持 preview=true 写入前影响行数与原始行预览、自动生成逆向回滚 SQL、max_affected_rows 硬上限拦截、原子事务提交与 verify_sql 写后自动校验。需 Conch MCP 权限设为「数据读写」或「完全访问」且目标连接未开启 RO 只读锁。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "connection_id": { "type": "string", "description": "conch_db_connections 返回的可写数据库连接 ID" },
                    "sql": { "type": "string", "description": "单条或多条分号分隔的 SQL 语句，或单条 MongoDB JSON 命令（与 statements 二选一）" },
                    "statements": { "type": "array", "items": { "type": "string" }, "minItems": 1, "maxItems": 50, "description": "推荐：按顺序执行的 SQL 语句或 MongoDB JSON 命令数组（SQL 默认在同一事务内原子提交）" },
                    "database": { "type": "string", "description": "可选：目标数据库名（留空使用连接默认库）" },
                    "transactional": { "type": "boolean", "description": "是否包裹在原子事务内（MySQL/PostgreSQL/SQLite 默认 true，失败自动回滚）" },
                    "preview": { "type": "boolean", "description": "true 时仅执行只读预检（返回预计影响行数、脱敏原始行样本、是否超限及自动生成的逆向回滚 SQL，不修改任何数据）" },
                    "max_affected_rows": { "type": "integer", "minimum": 1, "maximum": 1000, "description": "单批允许影响的最大行数上限（默认 1000，超出时自动拦截执行）" },
                    "verify_sql": { "type": "string", "description": "可选：提交成功后立即执行的只读 SELECT 校验语句，返回写后实时状态" },
                    "max_rows": { "type": "integer", "minimum": 1, "maximum": 500, "description": "单条语句返回结果集最大行数（默认 100，上限 500）" }
                },
                "required": ["connection_id"],
                "additionalProperties": false
            }
        }));
        defs.push(json!({
            "name": "conch_db_tx",
            "description": "交互式数据库事务会话（复合单工具：begin / query / execute / commit / rollback / status），将多轮查询与写入严格绑定在同一条 MySQL / PostgreSQL / SQLite 连接上，支持事务内写入前预览（preview=true）、最大影响行数拦截、自动累计逆向回滚 SQL、提交后 verify_sql 校验，以及空闲超时自动 ROLLBACK 防止锁残留。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["begin", "query", "execute", "commit", "rollback", "status"], "description": "事务操作：begin 开启事务、query 事务内只读查证、execute 事务内预览或写入、commit 提交、rollback 回滚、status 查询状态" },
                    "connection_id": { "type": "string", "description": "action=begin 时必填：可写数据库连接 ID" },
                    "tx_id": { "type": "string", "description": "action=query/execute/commit/rollback 时必填（status 可选，省略时列出所有活跃事务）" },
                    "database": { "type": "string", "description": "action=begin 时可选：覆盖默认库名" },
                    "sql": { "type": "string", "description": "action=query/execute 时的单条 SQL" },
                    "statements": { "type": "array", "items": { "type": "string" }, "minItems": 1, "maxItems": 50, "description": "action=execute 时的多条 SQL 语句数组" },
                    "preview": { "type": "boolean", "description": "action=execute 时可选：true 仅在事务内预览影响行数、原始行与自动回滚 SQL，不修改数据" },
                    "max_affected_rows": { "type": "integer", "minimum": 1, "maximum": 1000, "description": "action=execute 时最大允许影响行数（默认 100，上限 1000）" },
                    "idle_timeout_secs": { "type": "integer", "minimum": 15, "maximum": 300, "description": "action=begin 时空闲自动回滚超时秒数（默认 120，范围 15-300）" },
                    "verify_sql": { "type": "string", "description": "action=commit 时可选：提交后执行的只读 SELECT 校验语句" },
                    "max_rows": { "type": "integer", "minimum": 1, "maximum": 500, "description": "结果集最大行数（默认 100）" }
                },
                "required": ["action"],
                "additionalProperties": false
            }
        }));
        defs.push(json!({
            "name": "conch_redis_execute",
            "description": "在允许写入的 Redis 连接上执行数据读写命令（如 SET/DEL/EXPIRE/HSET/HDEL/LPUSH/ZREM 等）。在「数据读写」模式下自动阻断 FLUSHALL/CONFIG/SHUTDOWN/ACL/EVAL 等管理与脚本命令；需 MCP 权限设为「数据读写」或「完全访问」且目标连接未开启 RO 只读锁。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "connection_id": { "type": "string", "description": "conch_db_connections 返回的可写 Redis 连接 ID" },
                    "command": { "type": "string", "description": "单条 Redis 命令（如 SET key value EX 60、DEL key、HSET hash field val）" },
                    "db": { "type": "integer", "minimum": 0, "maximum": 64, "description": "逻辑库编号，默认 0" }
                },
                "required": ["connection_id", "command"],
                "additionalProperties": false
            }
        }));
    }
    defs
}

pub(super) fn definitions() -> Vec<Value> {
    vec![
        json!({
            "name": "conch_db_connections",
            "annotations": { "title": "List authorized database connections", "readOnlyHint": true },
            "description": "List authorized data-source connections before querying MongoDB, Redis or SQL databases. 列出当前符合 MCP 作用域与连接策略的数据库（MySQL/PostgreSQL/SQLite/ClickHouse/MongoDB/Redis）连接（不含密码或敏感路径）。",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }
        }),
        json!({
            "name": "conch_db_list_databases",
            "description": "列出指定连接下的数据库/Schema 列表（只读，支持 MySQL/PostgreSQL/SQLite/ClickHouse/MongoDB）。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "connection_id": { "type": "string", "description": "conch_db_connections 返回的连接 ID" }
                },
                "required": ["connection_id"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "conch_db_list_tables",
            "description": "列出指定连接与数据库下的数据表、视图或 MongoDB 集合名称（只读）。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "connection_id": { "type": "string", "description": "数据库连接 ID" },
                    "database": { "type": "string", "description": "可选：目标数据库名（留空使用连接默认库）" }
                },
                "required": ["connection_id"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "conch_db_describe_table",
            "description": "查看指定数据表列定义或 MongoDB 集合抽样字段结构（只读）。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "connection_id": { "type": "string", "description": "数据库连接 ID" },
                    "table": { "type": "string", "description": "表名或集合名（PostgreSQL 可用 schema.table）" },
                    "database": { "type": "string", "description": "可选：目标数据库名" }
                },
                "required": ["connection_id", "table"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "conch_db_query",
            "annotations": { "title": "Read-only SQL or MongoDB query", "readOnlyHint": true },
            "description": "Read-only SQL or MongoDB JSON command using a discovered connection ID; use conch_redis_query for Redis. 在指定连接上执行严格只读查询：SQL（MySQL/PostgreSQL/SQLite/ClickHouse）仅允许单条 SELECT/SHOW/DESCRIBE/EXPLAIN/WITH；MongoDB 接受只读 JSON 命令（如 {\"find\":\"orders\",\"filter\":{\"status\":\"paid\"},\"limit\":20} 或 {\"dbStats\":1}）。自动阻断写入、多语句注入、$where/$function 与高危函数，并自动脱敏密码/Token 字段。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "connection_id": { "type": "string", "description": "数据库连接 ID" },
                    "sql": { "type": "string", "description": "单条只读 SQL 语句或 MongoDB 只读 JSON 命令（建议带 LIMIT）" },
                    "database": { "type": "string", "description": "可选：目标数据库名" },
                    "max_rows": { "type": "integer", "minimum": 1, "maximum": 500, "description": "最大返回行数/文档数（默认 100，上限 500）" }
                },
                "required": ["connection_id", "sql"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "conch_redis_databases",
            "description": "列出指定 Redis 连接的逻辑库（db0..db15）及各库 Key 数量（只读）。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "connection_id": { "type": "string", "description": "Redis 连接 ID" }
                },
                "required": ["connection_id"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "conch_redis_scan_keys",
            "description": "使用安全非阻塞游标 SCAN 扫描指定 Redis 逻辑库的 Key（禁止 KEYS *，单次最多返回 200 条）。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "connection_id": { "type": "string", "description": "Redis 连接 ID" },
                    "db": { "type": "integer", "minimum": 0, "maximum": 64, "description": "逻辑库编号，默认 0" },
                    "pattern": { "type": "string", "description": "匹配模式，默认 *" },
                    "cursor": { "type": "string", "description": "SCAN 游标，默认 0" },
                    "count": { "type": "integer", "minimum": 1, "maximum": 200, "description": "扫描数量提示，默认 50" }
                },
                "required": ["connection_id"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "conch_redis_get_key",
            "description": "查看指定 Redis Key 的类型、TTL 与值（支持 String/Hash/List/Set/ZSet/Stream，输出自动脱敏）。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "connection_id": { "type": "string", "description": "Redis 连接 ID" },
                    "key": { "type": "string", "description": "目标 Key 名" },
                    "db": { "type": "integer", "minimum": 0, "maximum": 64, "description": "逻辑库编号，默认 0" }
                },
                "required": ["connection_id", "key"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "conch_redis_query",
            "annotations": { "title": "Read-only Redis diagnostics", "readOnlyHint": true },
            "description": "Read-only Redis diagnostics (memory, latency, slow log, replication or selected keys); use an authorized Redis connection ID. 在指定 Redis 连接上执行严格只读排查命令（如 INFO memory、SLOWLOG GET 10、MEMORY USAGE key、TTL key、GET/HGETALL/LRANGE/ZRANGE；禁止写入、KEYS、CONFIG、ACL、EVAL）。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "connection_id": { "type": "string", "description": "Redis 连接 ID" },
                    "command": { "type": "string", "description": "单条只读 Redis 命令" },
                    "db": { "type": "integer", "minimum": 0, "maximum": 64, "description": "逻辑库编号，默认 0" }
                },
                "required": ["connection_id", "command"],
                "additionalProperties": false
            }
        }),
    ]
}

fn cap_json_output(val: Value) -> String {
    let text = serde_json::to_string_pretty(&val).unwrap_or_else(|_| "{}".into());
    if text.len() <= MAX_OUTPUT_BYTES {
        text
    } else {
        let truncated = redact_and_cap(&text, MAX_OUTPUT_BYTES - 256);
        serde_json::to_string_pretty(&json!({
            "truncated": true,
            "truncationHint": "结果超出 32 KiB MCP 单次返回上限，请在查询中添加更严格的 LIMIT 或过滤条件。",
            "excerpt": truncated
        }))
        .unwrap_or(truncated)
    }
}

pub(super) async fn dispatch(
    shared: &ServerShared,
    name: &str,
    args: &Value,
) -> Result<DispatchOk, DispatchErr> {
    match dispatch_local(shared, name, args).await {
        Ok(ok) => Ok(ok),
        Err((target, cmd, blocked, err)) => {
            // Lossless tool-level Desktop Bridge fallback for DB & Redis tools
            // when headless `conch mcp-serve` hits OS Keychain locks (scope was ALREADY verified!).
            if name != "conch_db_connections" && super::desktop_bridge::is_keychain_error(&err) {
                if let Some(dir) = shared.backend.desktop_bridge_data_dir() {
                    if let Some(desc) = super::desktop_bridge::load_active(dir) {
                        let snap = shared.config_snapshot();
                        match super::desktop_bridge::call_tool_with_policy(
                            &desc,
                            name,
                            args.clone(),
                            40,
                            Some(&snap.allowed_envs),
                            Some(snap.normalized_access_level()),
                        )
                        .await
                        {
                            Ok(bridged) => return Ok((target, cmd, bridged)),
                            Err(be) => {
                                return Err((
                                    target,
                                    cmd,
                                    blocked,
                                    format!("{err}（已尝试复用运行中的 Conch 桌面端桥接，同样受阻：{be}）"),
                                ));
                            }
                        }
                    }
                }
            }
            Err((target, cmd, blocked, err))
        }
    }
}

async fn dispatch_local(
    shared: &ServerShared,
    name: &str,
    args: &Value,
) -> Result<DispatchOk, DispatchErr> {
    let cfg = shared.config_snapshot();
    match name {
        "conch_db_connections" => {
            let report = shared
                .backend
                .list_db_connections_report(&cfg)
                .map_err(|e| ("db".into(), name.into(), false, e))?;
            let text = cap_json_output(serde_json::to_value(&report).unwrap_or_else(|_| json!({ "connections": [] })));
            Ok(("db".into(), "mcp:db_connections".into(), text))
        }
        "conch_db_list_databases" => {
            let conn_id = str_arg(args, "connection_id")
                .map_err(|e| ("db".into(), name.into(), true, e))?;
            let dbs = shared
                .backend
                .db_list_databases(conn_id, &cfg)
                .await
                .map_err(|e| (conn_id.into(), name.into(), true, e))?;
            let text = cap_json_output(json!({ "connectionId": conn_id, "databases": dbs }));
            Ok((conn_id.into(), format!("db:list_databases:{conn_id}"), text))
        }
        "conch_db_list_tables" => {
            let conn_id = str_arg(args, "connection_id")
                .map_err(|e| ("db".into(), name.into(), true, e))?;
            let database = args
                .get("database")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let tables = shared
                .backend
                .db_list_tables(conn_id, database.clone(), &cfg)
                .await
                .map_err(|e| (conn_id.into(), name.into(), true, e))?;
            let text = cap_json_output(json!({
                "connectionId": conn_id,
                "database": database,
                "tables": tables,
            }));
            Ok((conn_id.into(), format!("db:list_tables:{conn_id}"), text))
        }
        "conch_db_describe_table" => {
            let conn_id = str_arg(args, "connection_id")
                .map_err(|e| ("db".into(), name.into(), true, e))?;
            let table = str_arg(args, "table")
                .map_err(|e| (conn_id.into(), name.into(), true, e))?;
            let database = args
                .get("database")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let cols = shared
                .backend
                .db_describe_table(conn_id, table, database.clone(), &cfg)
                .await
                .map_err(|e| (conn_id.into(), format!("db:describe:{table}"), true, e))?;
            let text = cap_json_output(json!({
                "connectionId": conn_id,
                "database": database,
                "table": table,
                "columns": cols,
            }));
            Ok((conn_id.into(), format!("db:describe:{conn_id}:{table}"), text))
        }
        "conch_db_query" => {
            let conn_id = str_arg(args, "connection_id")
                .map_err(|e| ("db".into(), name.into(), true, e))?;
            let sql = str_arg(args, "sql")
                .map_err(|e| (conn_id.into(), name.into(), true, e))?;
            let database = args
                .get("database")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let max_rows = args
                .get("max_rows")
                .and_then(Value::as_u64)
                .unwrap_or(100)
                .clamp(1, 500) as usize;
            let res = shared
                .backend
                .db_query_readonly(conn_id, sql, database.clone(), max_rows, &cfg)
                .await
                .map_err(|e| (conn_id.into(), sql.into(), true, e))?;
            let mut payload = json!({
                "connectionId": conn_id,
                "database": database,
                "columns": res.columns,
                "rows": res.rows,
                "rowCount": res.rows.len(),
                "truncated": res.truncated,
                "elapsedMs": res.elapsed_ms,
                "message": res.message,
            });
            if let Some(timing) = res.timing {
                payload["timing"] = json!(timing);
            }
            let text = cap_json_output(payload);
            Ok((conn_id.into(), sql.into(), text))
        }
        "conch_db_execute" => {
            let conn_id = str_arg(args, "connection_id")
                .map_err(|e| ("db".into(), name.into(), true, e))?;
            if !cfg.allows_data_write() {
                return Err((
                    conn_id.into(),
                    name.into(),
                    true,
                    "当前 MCP 权限级别为「只读 (readonly)」，已禁止写入数据库。请在 Conch「设置 → MCP」将权限级别调整为「数据读写」或「完全访问」。"
                        .into(),
                ));
            }
            let database = args
                .get("database")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let transactional = args
                .get("transactional")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            let preview = args
                .get("preview")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let explicit_max_affected = args
                .get("max_affected_rows")
                .and_then(Value::as_u64);
            let verify_sql = args
                .get("verify_sql")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let max_rows = args
                .get("max_rows")
                .and_then(Value::as_u64)
                .unwrap_or(100)
                .clamp(1, 500) as usize;
            let statements: Vec<String> = if let Some(arr) = args.get("statements").and_then(Value::as_array) {
                let mut list = Vec::with_capacity(arr.len());
                for item in arr {
                    let Some(s) = item.as_str().map(str::trim).filter(|s| !s.is_empty()) else {
                        return Err((
                            conn_id.into(),
                            name.into(),
                            true,
                            "statements 数组中存在空语句或非字符串项。".into(),
                        ));
                    };
                    list.push(s.to_string());
                }
                if list.is_empty() {
                    return Err((conn_id.into(), name.into(), true, "statements 不能为空。".into()));
                }
                list
            } else if let Some(raw_sql) = args
                .get("sql")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                if raw_sql.starts_with('{') {
                    vec![raw_sql.to_string()]
                } else {
                    crate::sql_client::readonly_guard::split_sql_statements_safe(raw_sql)
                        .map_err(|e| (conn_id.into(), raw_sql.into(), true, e))?
                }
            } else {
                return Err((
                    conn_id.into(),
                    name.into(),
                    true,
                    "缺少必需参数 sql 或 statements。".into(),
                ));
            };

            let is_mongo_json = statements.first().is_some_and(|s| s.trim_start().starts_with('{'));
            if preview {
                let limit = explicit_max_affected
                    .unwrap_or(crate::sql_client::write_safety::DEFAULT_MAX_AFFECTED_ROWS)
                    .clamp(1, crate::sql_client::write_safety::HARD_MAX_AFFECTED_ROWS);
                let report = shared
                    .backend
                    .db_write_preview(conn_id, statements.clone(), database.clone(), limit, &cfg)
                    .await
                    .map_err(|e| (conn_id.into(), format!("db:preview:{conn_id}"), true, e))?;
                let text = cap_json_output(json!({
                    "connectionId": conn_id,
                    "database": database,
                    "preview": true,
                    "safeToExecute": report.safe_to_execute,
                    "maxAffectedRows": report.max_affected_rows,
                    "totalEstimatedAffectedRows": report.total_estimated_affected_rows,
                    "statements": report.statements,
                    "rollbackSql": report.rollback_sql,
                    "blockers": report.blockers,
                }));
                return Ok((conn_id.into(), format!("db:preview:{conn_id}"), text));
            }

            // Capture pre-flight rollback SQL & enforce `max_affected_rows` on SQL DML writes.
            let mut captured_rollback_sql: Vec<String> = Vec::new();
            if !is_mongo_json {
                let effective_limit = explicit_max_affected
                    .unwrap_or(crate::sql_client::write_safety::HARD_MAX_AFFECTED_ROWS)
                    .clamp(1, crate::sql_client::write_safety::HARD_MAX_AFFECTED_ROWS);
                match shared
                    .backend
                    .db_write_preview(
                        conn_id,
                        statements.clone(),
                        database.clone(),
                        effective_limit,
                        &cfg,
                    )
                    .await
                {
                    Ok(pre) => {
                        if !pre.safe_to_execute {
                            return Err((
                                conn_id.into(),
                                format!("db:execute:{conn_id}"),
                                true,
                                format!(
                                    "写入前安全预检未通过（未执行修改）：{}",
                                    pre.blockers.join("；")
                                ),
                            ));
                        }
                        captured_rollback_sql = pre.rollback_sql;
                    }
                    Err(e) if explicit_max_affected.is_some() => {
                        return Err((conn_id.into(), format!("db:execute:{conn_id}"), true, e));
                    }
                    Err(_) => {
                        // Best-effort preflight when caller did not require strict limit (e.g. non-existent table test).
                    }
                }
            }

            let audit_cmd = format!(
                "db:execute:{conn_id} ({} stmts, tx={transactional}): {}",
                statements.len(),
                statements
                    .first()
                    .map(|s| s.chars().take(120).collect::<String>())
                    .unwrap_or_default()
            );
            let res = shared
                .backend
                .db_execute_write(
                    conn_id,
                    statements,
                    database.clone(),
                    transactional,
                    max_rows,
                    &cfg,
                )
                .await
                .map_err(|e| (conn_id.into(), audit_cmd.clone(), true, e))?;

            let mut verification: Option<Value> = None;
            if let Some(ref vsql) = verify_sql {
                let vres = shared
                    .backend
                    .db_query_readonly(conn_id, vsql, database.clone(), max_rows.min(200), &cfg)
                    .await
                    .map_err(|e| {
                        (
                            conn_id.into(),
                            audit_cmd.clone(),
                            true,
                            format!("写入已提交，但写后校验 verify_sql 执行失败：{e}"),
                        )
                    })?;
                verification = Some(json!({
                    "sql": vsql,
                    "columns": vres.columns,
                    "rows": vres.rows,
                    "rowCount": vres.rows.len(),
                    "elapsedMs": vres.elapsed_ms,
                }));
            }

            let mut payload = json!({
                "connectionId": conn_id,
                "database": database,
                "transactional": res.transactional,
                "committed": res.committed,
                "statementCount": res.statement_count,
                "totalAffectedRows": res.total_affected_rows,
                "elapsedMs": res.elapsed_ms,
                "results": res.results,
            });
            if !captured_rollback_sql.is_empty() {
                payload["rollbackSql"] = json!(captured_rollback_sql);
            }
            if let Some(v) = verification {
                payload["verification"] = v;
            }
            if let Some(timing) = res.timing {
                payload["timing"] = json!(timing);
            }
            let text = cap_json_output(payload);
            Ok((conn_id.into(), audit_cmd, text))
        }
        "conch_db_tx" => {
            if !cfg.allows_data_write() {
                return Err((
                    "db_tx".into(),
                    name.into(),
                    true,
                    "当前 MCP 权限级别为「只读 (readonly)」，已禁止开启交互式数据库事务。请在 Conch「设置 → MCP」将权限级别调整为「数据读写」或「完全访问」。"
                        .into(),
                ));
            }
            let action = str_arg(args, "action")
                .map_err(|e| ("db_tx".into(), name.into(), true, e))?
                .to_string();
            let connection_id = args
                .get("connection_id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let tx_id = args
                .get("tx_id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let database = args
                .get("database")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let sql = args
                .get("sql")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let statements: Vec<String> = args
                .get("statements")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|v| v.as_str().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string))
                        .collect()
                })
                .unwrap_or_default();
            let preview = args.get("preview").and_then(Value::as_bool).unwrap_or(false);
            let max_affected_rows = args.get("max_affected_rows").and_then(Value::as_u64);
            let idle_timeout_secs = args.get("idle_timeout_secs").and_then(Value::as_u64);
            let verify_sql = args
                .get("verify_sql")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let max_rows = args
                .get("max_rows")
                .and_then(Value::as_u64)
                .unwrap_or(100)
                .clamp(1, 500) as usize;

            let target_label = tx_id
                .clone()
                .or_else(|| connection_id.clone())
                .unwrap_or_else(|| "db_tx".into());
            let audit_cmd = format!("db_tx:{action}:{target_label}");
            let req = crate::sql_client::tx_session::DbTxActionRequest {
                action,
                connection_id,
                tx_id,
                database,
                sql,
                statements,
                preview,
                max_affected_rows,
                idle_timeout_secs,
                verify_sql,
                max_rows,
            };
            let out = shared
                .backend
                .db_tx_action(req, &cfg)
                .await
                .map_err(|e| (target_label.clone(), audit_cmd.clone(), true, e))?;
            Ok((target_label, audit_cmd, cap_json_output(out)))
        }
        "conch_redis_databases" => {
            let conn_id = str_arg(args, "connection_id")
                .map_err(|e| ("redis".into(), name.into(), true, e))?;
            let dbs = shared
                .backend
                .redis_list_databases(conn_id, &cfg)
                .await
                .map_err(|e| (conn_id.into(), name.into(), true, e))?;
            let text = cap_json_output(json!({ "connectionId": conn_id, "databases": dbs }));
            Ok((conn_id.into(), format!("redis:databases:{conn_id}"), text))
        }
        "conch_redis_scan_keys" => {
            let conn_id = str_arg(args, "connection_id")
                .map_err(|e| ("redis".into(), name.into(), true, e))?;
            let db = args.get("db").and_then(Value::as_u64).unwrap_or(0).min(64) as u16;
            let cursor = args.get("cursor").and_then(Value::as_str).unwrap_or("0");
            let pattern = args.get("pattern").and_then(Value::as_str).unwrap_or("*");
            let count = args.get("count").and_then(Value::as_u64).unwrap_or(50).clamp(1, 200) as u32;
            let page = shared
                .backend
                .redis_scan_keys(conn_id, db, cursor, pattern, count, &cfg)
                .await
                .map_err(|e| (conn_id.into(), format!("redis:scan:{pattern}"), true, e))?;
            let text = cap_json_output(json!({
                "connectionId": conn_id,
                "db": db,
                "nextCursor": page.cursor,
                "keys": page.keys,
            }));
            Ok((conn_id.into(), format!("redis:scan:{conn_id}:db{db}:{pattern}"), text))
        }
        "conch_redis_get_key" => {
            let conn_id = str_arg(args, "connection_id")
                .map_err(|e| ("redis".into(), name.into(), true, e))?;
            let key = str_arg(args, "key")
                .map_err(|e| (conn_id.into(), name.into(), true, e))?;
            let db = args.get("db").and_then(Value::as_u64).unwrap_or(0).min(64) as u16;
            let detail = shared
                .backend
                .redis_get_key(conn_id, db, key, &cfg)
                .await
                .map_err(|e| (conn_id.into(), format!("redis:get:{key}"), true, e))?;
            let text = cap_json_output(json!({
                "connectionId": conn_id,
                "db": db,
                "detail": detail,
            }));
            Ok((conn_id.into(), format!("redis:get:{conn_id}:db{db}:{key}"), text))
        }
        "conch_redis_query" => {
            let conn_id = str_arg(args, "connection_id")
                .map_err(|e| ("redis".into(), name.into(), true, e))?;
            let command = str_arg(args, "command")
                .map_err(|e| (conn_id.into(), name.into(), true, e))?;
            let db = args.get("db").and_then(Value::as_u64).unwrap_or(0).min(64) as u16;
            let res = shared
                .backend
                .redis_query_readonly(conn_id, db, command, &cfg)
                .await
                .map_err(|e| (conn_id.into(), command.into(), true, e))?;
            let text = cap_json_output(json!({
                "connectionId": conn_id,
                "db": db,
                "output": res.output,
                "elapsedMs": res.elapsed_ms,
            }));
            Ok((conn_id.into(), command.into(), text))
        }
        "conch_redis_execute" => {
            let conn_id = str_arg(args, "connection_id")
                .map_err(|e| ("redis".into(), name.into(), true, e))?;
            if !cfg.allows_data_write() {
                return Err((
                    conn_id.into(),
                    name.into(),
                    true,
                    "当前 MCP 权限级别为「只读 (readonly)」，已禁止写入 Redis。请在 Conch「设置 → MCP」将权限级别调整为「数据读写」或「完全访问」。"
                        .into(),
                ));
            }
            let command = str_arg(args, "command")
                .map_err(|e| (conn_id.into(), name.into(), true, e))?;
            let db = args.get("db").and_then(Value::as_u64).unwrap_or(0).min(64) as u16;
            let res = shared
                .backend
                .redis_execute_write(conn_id, db, command, &cfg)
                .await
                .map_err(|e| (conn_id.into(), command.into(), true, e))?;
            let text = cap_json_output(json!({
                "connectionId": conn_id,
                "db": db,
                "output": redact_and_cap(&res.output, MAX_OUTPUT_BYTES / 2),
                "elapsedMs": res.elapsed_ms,
            }));
            Ok((conn_id.into(), format!("redis:execute:{conn_id}:db{db}:{command}"), text))
        }
        _ => Err(("db".into(), name.into(), true, format!("未知数据库 MCP 工具：{name}"))),
    }
}
