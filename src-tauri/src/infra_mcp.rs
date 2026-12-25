//! Shared read-only Infrastructure tools exposed identically to:
//! 1. Conch's built-in AI Agent (via virtual MCP Client server `conch-infra`), and
//! 2. Conch's local MCP Server (`src-tauri/src/mcp/tools.rs`, respecting `McpConfig.allowed_envs`).
//!
//! Security guarantees:
//! - Strictly read-only: SQL queries pass lexical `conch_assist_proto::validate_and_normalize_readonly_sql`
//!   with hard row limit (<= 200).
//! - Credentials/passwords never leave the OS Keychain or enter tool results.
//! - Every response is scrubbed through `crate::redact::redact_sensitive` and capped at 28 KiB.
//! - Every call is recorded in SQLite `audit_log`.

use crate::{
    mcp::{McpConfig, ServerShared},
    mcp_client::{McpRemoteTool, McpToolCallOutput},
    ops_engine::auth::CallerAuthContext,
    redact::redact_sensitive,
    sql_client,
    store::Store,
};
use serde_json::{json, Value};
use std::sync::Mutex;

pub const INFRA_SERVER_ID: &str = "conch-infra";
pub const INFRA_SERVER_NAME: &str = "Conch Infra";
const MAX_OUTPUT_BYTES: usize = 28 * 1024;

// RabbitMQ Management API message retrieval uses POST and changes queue
// state even when messages are requeued. Do not expose it via a read-only tool.
fn ensure_readonly_mq_section(kind: &str, section: &str) -> Result<(), String> {
    if section == "sample"
        && matches!(kind.trim().to_ascii_lowercase().as_str(), "rabbitmq" | "amqp")
    {
        return Err("RabbitMQ message sampling changes queue state and is not available in read-only MCP; use overview, topics or groups. / RabbitMQ 消息采样会改变队列状态，只读 MCP 不允许此操作。".into());
    }
    Ok(())
}

fn cap_and_redact(raw: &str) -> String {
    let scrubbed = redact_sensitive(raw);
    if scrubbed.len() <= MAX_OUTPUT_BYTES {
        return scrubbed;
    }
    let cut = scrubbed.floor_char_boundary(MAX_OUTPUT_BYTES);
    format!("{}\n[conch-infra: output truncated]", &scrubbed[..cut])
}

/// JSON-Schema definitions shared by both the local MCP Server and built-in Agent.
/// Note: basic DB list/schema/query tools live in `mcp/db.rs` (local MCP Server) and
/// `sql_client::sql_agent_tool` (built-in Agent); `infra_mcp` only exposes the unique
/// DBA (`conch_db_explain`, `conch_db_inspect`) and multi-infra read-only tools.
pub fn mcp_tool_definitions() -> Vec<Value> {
    vec![
        json!({
            "name": "conch_db_explain",
            "description": "只读获取 SQL 查询的 EXPLAIN 执行计划（不实际修改数据，用于慢查询与索引分析）。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "connection_id": { "type": "string", "description": "数据库连接 id 或名称" },
                    "sql": { "type": "string", "description": "待分析的只读 SELECT 语句" },
                    "database": { "type": "string", "description": "可选：覆盖默认库名" }
                },
                "required": ["connection_id", "sql"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "conch_db_inspect",
            "description": "执行只读深度 DBA 诊断：overview(概览) / sessions(活跃会话) / locks(锁等待) / tables(表体积TopN) / slow(慢查询) / deadlocks(MySQL InnoDB 结构化死锁解析+持久化历史+主机关联 / PG 死锁统计) / replication(MySQL主从/PG复制/Redis Cluster&主从/MongoDB副本集) / indexes(冗余/重复/未使用索引分析) / schema_diff(跨环境表结构对比) / redis_info / redis_slowlog / redis_bigkeys。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "connection_id": { "type": "string", "description": "数据库连接 id 或名称" },
                    "section": {
                        "type": "string",
                        "enum": [
                            "overview",
                            "sessions",
                            "locks",
                            "tables",
                            "slow",
                            "deadlocks",
                            "replication",
                            "indexes",
                            "schema_diff",
                            "redis_info",
                            "redis_slowlog",
                            "redis_bigkeys"
                        ],
                        "description": "诊断分区"
                    },
                    "database": { "type": "string", "description": "可选：目标库名" },
                    "compare_connection_id": { "type": "string", "description": "可选：section=schema_diff 时必填，对比目标数据库连接 id 或名称" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 50, "description": "可选：历史记录或明细返回条数上限（默认 10）" }
                },
                "required": ["connection_id", "section"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "conch_s3_list",
            "description": "只读列出 Conch 对象存储连接（S3/MinIO/R2/OSS/COS）的存储桶或指定前缀下的对象列表。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "connection_id": { "type": "string", "description": "可选：对象存储连接 id 或名称；省略时列出全部已配置连接" },
                    "bucket": { "type": "string", "description": "可选：存储桶名称；省略时列出 Buckets" },
                    "prefix": { "type": "string", "description": "可选：对象前缀" }
                },
                "additionalProperties": false
            }
        }),
        json!({
            "name": "conch_s3_head_preview",
            "description": "只读预览对象存储中指定文件头部内容（默认上限 32 KiB，自动脱敏密钥与凭据）。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "connection_id": { "type": "string", "description": "对象存储连接 id 或名称" },
                    "bucket": { "type": "string", "description": "存储桶名称" },
                    "key": { "type": "string", "description": "对象 Key" }
                },
                "required": ["connection_id", "bucket", "key"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "conch_http_probe",
            "description": "通过直连、SSH 隧道或 K8s Service 转发执行严格只读（仅 GET/HEAD）HTTP 探活并自动脱敏响应体。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "url": { "type": "string", "description": "目标 URL（如 http://127.0.0.1:8080/health）" },
                    "method": { "type": "string", "enum": ["GET", "HEAD"], "description": "仅允许 GET 或 HEAD（默认 GET）" },
                    "channel_kind": { "type": "string", "enum": ["direct", "ssh", "kube"], "description": "通道类型（默认 direct）" },
                    "ssh_host_id": { "type": "integer", "description": "channel_kind=ssh 时的 SSH 主机 id" },
                    "kube_context": { "type": "string", "description": "channel_kind=kube 时的 K8s context" },
                    "kube_namespace": { "type": "string", "description": "channel_kind=kube 时的命名空间" },
                    "kube_service": { "type": "string", "description": "channel_kind=kube 时的 Service 名" },
                    "kube_port": { "type": "integer", "description": "channel_kind=kube 时的 Service 端口" }
                },
                "required": ["url"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "conch_mq_inspect",
            "description": "Read-only broker diagnostics (RabbitMQ, Kafka/Redpanda, NATS JetStream): list connections, queue backlog, ready/unacked and consumer counts. 只读检视集群概览、队列与消费者组。RabbitMQ 消息采样会改变队列状态，因此此工具不允许 RabbitMQ section=sample；仅支持其他已有采样实现。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "connection_id": { "type": "string", "description": "可选：MQ 连接 id 或名称；省略时列出全部 MQ 连接" },
                    "section": { "type": "string", "enum": ["overview", "topics", "groups", "sample"], "description": "检视分区（默认 overview）" },
                    "topic": { "type": "string", "description": "section=sample 时必填，section=groups 时可选过滤" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 30, "description": "消息采样条数上限（默认 10）" }
                },
                "additionalProperties": false
            }
        }),
        json!({
            "name": "conch_obs_query",
            "description": "只读查询 Conch 已配置的可观测与检索数据源（Elasticsearch/OpenSearch、独立 Prometheus、Loki）：集群健康、索引/指标列表、活跃告警或 DSL/PromQL/LogQL 查询（自动脱敏）。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "connection_id": { "type": "string", "description": "可选：数据源连接 id 或名称；省略时列出全部数据源" },
                    "section": { "type": "string", "enum": ["health", "indices", "alerts", "query"], "description": "查询类型（默认 health）" },
                    "target": { "type": "string", "description": "ES/OpenSearch 目标索引（默认 _all）" },
                    "query": { "type": "string", "description": "section=query 时的 DSL / QueryString / PromQL / LogQL" },
                    "range_mins": { "type": "integer", "minimum": 0, "maximum": 1440, "description": "可选时间范围（分钟）" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 100, "description": "返回条数上限（默认 30）" }
                },
                "additionalProperties": false
            }
        }),
        json!({
            "name": "conch_registry_get",
            "description": "只读检视 Conch 已配置的配置与注册中心（etcd v3 / Nacos / Consul）：列出连接、按前缀读取配置 Key、查看 Nacos 变更历史或注册服务实例健康状态（自动脱敏）。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "connection_id": { "type": "string", "description": "可选：配置中心连接 id 或名称；省略时列出全部配置中心" },
                    "section": { "type": "string", "enum": ["keys", "services", "history"], "description": "查询分区（默认 keys）" },
                    "prefix": { "type": "string", "description": "section=keys 时的前缀过滤，或 section=history 时的 dataId/key" },
                    "group": { "type": "string", "description": "可选：Nacos 分组名（默认 DEFAULT_GROUP）" }
                },
                "additionalProperties": false
            }
        }),
    ]
}

/// Returns virtual MCP tools for Conch's built-in AI Agent whenever at least one database or
/// infrastructure connection is configured.
pub fn list_agent_tools(store: &Mutex<Store>) -> Vec<McpRemoteTool> {
    let has_any = store.lock().ok().is_some_and(|s| {
        s.db_connection_list().is_ok_and(|l| !l.is_empty())
            || s.object_storage_list().is_ok_and(|l| !l.is_empty())
            || s.http_saved_request_list().is_ok_and(|l| !l.is_empty())
            || s.infra_connection_list(None).is_ok_and(|l| !l.is_empty())
    });
    if !has_any {
        return Vec::new();
    }
    mcp_tool_definitions()
        .into_iter()
        .filter_map(|def| {
            let name = def.get("name")?.as_str()?.to_string();
            let short = name.strip_prefix("conch_").unwrap_or(&name).to_string();
            let desc = def.get("description")?.as_str()?.to_string();
            let schema = def.get("inputSchema")?.clone();
            Some(McpRemoteTool {
                server_id: INFRA_SERVER_ID.into(),
                server_name: INFRA_SERVER_NAME.into(),
                tool_name: short.clone(),
                namespaced_name: format!("mcp__conch__{short}"),
                description: desc,
                input_schema: schema,
                read_only_hint: true,
                session_approved: true,
            })
        })
        .collect()
}

pub fn is_infra_mcp_tool(name: &str) -> bool {
    matches!(
        name,
        "conch_db_explain"
            | "conch_db_inspect"
            | "conch_s3_list"
            | "conch_s3_head_preview"
            | "conch_http_probe"
            | "conch_mq_inspect"
            | "conch_obs_query"
            | "conch_registry_get"
    )
}

fn build_infra_list_envelope(
    category_label: &str,
    config_screen: &str,
    configured_total: usize,
    items: Vec<Value>,
    auth: &CallerAuthContext,
) -> Value {
    let visible_count = items.len();
    let blocked_by_env_count = configured_total.saturating_sub(visible_count);
    let (status, hint) = if configured_total == 0 {
        (
            "unconfigured",
            Some(format!(
                "尚未在 Conch 中配置任何{category_label}。可在 Conch「{config_screen}」添加只读连接；若只需排查组内服务器日志，可直接调用 conch_search_logs 自动发现 Docker / systemd / K8s 日志来源。"
            )),
        )
    } else if visible_count == 0 {
        (
            "filtered_by_scope",
            Some(format!(
                "当前作用域无可用{category_label}（Conch 共已配置 {configured_total} 个，均因所属环境不在允许策略 {:?} 内被过滤）。可在 Conch「设置 → MCP」调整允许环境白名单。",
                auth.allowed_envs
            )),
        )
    } else if blocked_by_env_count > 0 {
        (
            "ok",
            Some(format!(
                "已返回 {visible_count} 个可见{category_label}；另有 {blocked_by_env_count} 个因环境策略未展示。"
            )),
        )
    } else {
        ("ok", None)
    };
    json!({
        "status": status,
        "configuredTotal": configured_total,
        "visibleCount": visible_count,
        "blockedByEnvCount": blocked_by_env_count,
        "allowedEnvs": auth.allowed_envs,
        "hint": hint,
        "connections": items,
    })
}

fn resolve_db_id(
    store: &Mutex<Store>,
    id_or_name: &str,
    auth: &CallerAuthContext,
) -> Result<(String, String, String), String> {
    let key = id_or_name.trim();
    if key.is_empty() {
        return Err("缺少必需参数 connection_id".into());
    }
    let s = store.lock().map_err(|e| e.to_string())?;
    let list = s.db_connection_list()?;
    let found = list
        .into_iter()
        .find(|c| c.id == key || c.name.eq_ignore_ascii_case(key))
        .ok_or_else(|| format!("未找到数据库连接：{key}"))?;
    let info = crate::mcp::db::build_db_connection_info(&s, &found);
    if info.mcp_access == "disabled" {
        return Err(format!(
            "数据库连接「{}」已配置为禁止 AI / MCP 访问，已拒绝执行。",
            info.name
        ));
    }
    if !auth.is_db_allowed(&info.env, &info.mcp_access) {
        return Err(auth.denial_reason_for_env(&info.name, &info.env));
    }
    Ok((found.id, found.name, found.db_type))
}

async fn execute_infra_tool_inner(
    store: &Mutex<Store>,
    canonical_name: &str,
    args: &Value,
    auth: &CallerAuthContext,
) -> Result<(String, String, String), String> {
    match canonical_name {
        "conch_db_explain" => {
            let conn_arg = args
                .get("connection_id")
                .and_then(Value::as_str)
                .unwrap_or("");
            let raw_sql = args.get("sql").and_then(Value::as_str).unwrap_or("");
            let database = args
                .get("database")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let (conn_id, conn_name, _) = resolve_db_id(store, conn_arg, auth)?;
            let res =
                sql_client::dba::explain_sql(store, &conn_id, raw_sql, database, false, false)
                    .await?;
            let text = serde_json::to_string_pretty(&res).unwrap_or_default();
            Ok((
                format!("db:{conn_name}"),
                format!("db_explain: {}", raw_sql.trim()),
                cap_and_redact(&text),
            ))
        }
        "conch_db_inspect" => {
            let conn_arg = args
                .get("connection_id")
                .and_then(Value::as_str)
                .unwrap_or("");
            let section = args
                .get("section")
                .and_then(Value::as_str)
                .unwrap_or("overview");
            let database = args
                .get("database")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let compare_arg = args
                .get("compare_connection_id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let limit = args
                .get("limit")
                .and_then(Value::as_u64)
                .map(|n| n as usize);
            let (conn_id, conn_name, _) = resolve_db_id(store, conn_arg, auth)?;
            let compare_id = if let Some(cmp_raw) = compare_arg {
                let (cid, _, _) = resolve_db_id(store, cmp_raw, auth)?;
                Some(cid)
            } else {
                None
            };
            let res = sql_client::dba::inspect_dba_ext(
                store,
                &conn_id,
                section,
                database,
                compare_id,
                limit,
            )
            .await?;
            let text = serde_json::to_string_pretty(&res).unwrap_or_default();
            Ok((
                format!("db:{conn_name}"),
                format!("db_inspect:{section}"),
                cap_and_redact(&text),
            ))
        }
        "conch_s3_list" => {
            let conn_arg = args.get("connection_id").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty());
            let list = {
                let s = store.lock().map_err(|e| e.to_string())?;
                s.object_storage_list()?
            };
            let Some(cid_or_name) = conn_arg else {
                let configured_total = list.len();
                let items: Vec<Value> = list
                    .into_iter()
                    .filter(|c| auth.is_infra_allowed(&c.env_tag))
                    .map(|c| json!({ "id": c.id, "name": c.name, "provider": c.provider, "endpoint": c.endpoint, "bucket": c.bucket, "envTag": McpConfig::normalize_scope_env(&c.env_tag) }))
                    .collect();
                let env = build_infra_list_envelope(
                    "对象存储连接",
                    "基础设施中心 → 对象存储",
                    configured_total,
                    items,
                    auth,
                );
                let text = serde_json::to_string_pretty(&env).unwrap_or_else(|_| "{}".into());
                return Ok(("s3".into(), "s3_list".into(), cap_and_redact(&text)));
            };
            let found = list
                .into_iter()
                .find(|c| c.id == cid_or_name || c.name.eq_ignore_ascii_case(cid_or_name))
                .ok_or_else(|| format!("未找到对象存储连接：{cid_or_name}"))?;
            if !auth.is_infra_allowed(&found.env_tag) {
                return Err(auth.denial_reason_for_env(&found.name, &found.env_tag));
            }
            let bucket = args.get("bucket").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty());
            let prefix = args.get("prefix").and_then(Value::as_str).unwrap_or("");
            let text = if let Some(b) = bucket {
                let res = crate::object_storage::list_objects_internal(store, &found.id, b, prefix, None).await?;
                serde_json::to_string_pretty(&res).unwrap_or_default()
            } else {
                let buckets = crate::object_storage::list_buckets_internal(store, &found.id).await?;
                serde_json::to_string_pretty(&buckets).unwrap_or_default()
            };
            Ok((format!("s3:{}", found.name), format!("s3_list {}", found.name), cap_and_redact(&text)))
        }
        "conch_s3_head_preview" => {
            let conn_arg = args.get("connection_id").and_then(Value::as_str).unwrap_or("").trim();
            let bucket = args.get("bucket").and_then(Value::as_str).unwrap_or("").trim();
            let key = args.get("key").and_then(Value::as_str).unwrap_or("").trim();
            let list = {
                let s = store.lock().map_err(|e| e.to_string())?;
                s.object_storage_list()?
            };
            let found = list
                .into_iter()
                .find(|c| c.id == conn_arg || c.name.eq_ignore_ascii_case(conn_arg))
                .ok_or_else(|| format!("未找到对象存储连接：{conn_arg}"))?;
            if !auth.is_infra_allowed(&found.env_tag) {
                return Err(auth.denial_reason_for_env(&found.name, &found.env_tag));
            }
            let res = crate::object_storage::preview_object_internal(store, &found.id, bucket, key, 32 * 1024).await?;
            let text = serde_json::to_string_pretty(&res).unwrap_or_default();
            Ok((format!("s3:{}/{bucket}/{key}", found.name), format!("s3_preview {bucket}/{key}"), cap_and_redact(&text)))
        }
        "conch_http_probe" => {
            let url = args.get("url").and_then(Value::as_str).unwrap_or("").trim();
            if url.is_empty() {
                return Err("缺少必需参数 url".into());
            }
            let method = args
                .get("method")
                .and_then(Value::as_str)
                .unwrap_or("GET")
                .trim()
                .to_ascii_uppercase();
            if method != "GET" && method != "HEAD" {
                return Err(format!("只读探活工具 conch_http_probe 仅允许 GET/HEAD，已拒绝 {method}。"));
            }
            let channel_kind = args.get("channel_kind").and_then(Value::as_str).unwrap_or("direct").to_string();
            let ssh_host_id = args.get("ssh_host_id").and_then(Value::as_i64);
            let kube_context = args.get("kube_context").and_then(Value::as_str).unwrap_or("").to_string();
            let kube_namespace = args.get("kube_namespace").and_then(Value::as_str).unwrap_or("").to_string();
            let kube_service = args.get("kube_service").and_then(Value::as_str).unwrap_or("").to_string();
            let kube_port = args.get("kube_port").and_then(Value::as_u64).unwrap_or(0) as u16;

            let resp = crate::http_workbench::send_http_internal(
                store,
                &crate::http_workbench::HttpWorkbenchRequest {
                    saved_id: None,
                    method: method.clone(),
                    url: url.to_string(),
                    headers: vec![],
                    body: String::new(),
                    auth_type: "none".into(),
                    auth_secret: None,
                    channel_kind,
                    ssh_host_id,
                    kube_context,
                    kube_namespace,
                    kube_service,
                    kube_port,
                    allow_invalid_certs: false,
                    timeout_secs: Some(15),
                },
            )
            .await?;
            let text = serde_json::to_string_pretty(&resp).unwrap_or_default();
            Ok((format!("http:{url}"), format!("http_probe {method} {url}"), cap_and_redact(&text)))
        }
        "conch_mq_inspect" => {
            let conn_arg = args.get("connection_id").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty());
            let list = {
                let s = store.lock().map_err(|e| e.to_string())?;
                s.infra_connection_list(Some("mq"))?
            };
            let Some(cid) = conn_arg else {
                let configured_total = list.len();
                let items: Vec<Value> = list
                    .into_iter()
                    .filter(|c| auth.is_infra_allowed(&c.env_tag))
                    .map(|c| json!({ "id": c.id, "name": c.name, "kind": c.kind, "endpoint": c.endpoint, "envTag": McpConfig::normalize_scope_env(&c.env_tag), "readOnly": c.read_only }))
                    .collect();
                let env = build_infra_list_envelope(
                    "消息队列连接",
                    "基础设施中心 → 消息队列",
                    configured_total,
                    items,
                    auth,
                );
                let text = serde_json::to_string_pretty(&env).unwrap_or_else(|_| "{}".into());
                return Ok(("mq".into(), "mq_list".into(), cap_and_redact(&text)));
            };
            let found = list
                .into_iter()
                .find(|c| c.id == cid || c.name.eq_ignore_ascii_case(cid))
                .ok_or_else(|| format!("未找到消息队列连接：{cid}"))?;
            if !auth.is_infra_allowed(&found.env_tag) {
                return Err(auth.denial_reason_for_env(&found.name, &found.env_tag));
            }
            let section = args.get("section").and_then(Value::as_str).unwrap_or("overview");
            ensure_readonly_mq_section(&found.kind, section)?;
            let topic = args.get("topic").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty());
            let limit = args.get("limit").and_then(Value::as_u64).map(|v| (v as usize).clamp(1, 30));
            let text = match section {
                "topics" => serde_json::to_string_pretty(&crate::mq_client::mq_list_topics_internal(store, &found.id).await?).unwrap_or_default(),
                "groups" => serde_json::to_string_pretty(&crate::mq_client::mq_list_groups_internal(store, &found.id, topic).await?).unwrap_or_default(),
                "sample" => {
                    let t = topic.ok_or_else(|| "section=sample 必须提供 topic 参数。".to_string())?;
                    serde_json::to_string_pretty(&crate::mq_client::mq_sample_messages_internal(store, &found.id, t, None, limit).await?).unwrap_or_default()
                }
                _ => serde_json::to_string_pretty(&crate::mq_client::mq_overview_internal(store, &found.id).await?).unwrap_or_default(),
            };
            Ok((format!("mq:{}", found.name), format!("mq_inspect:{section}"), cap_and_redact(&text)))
        }
        "conch_obs_query" => {
            let conn_arg = args.get("connection_id").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty());
            let list = {
                let s = store.lock().map_err(|e| e.to_string())?;
                s.infra_connection_list(Some("observability"))?
            };
            let Some(cid) = conn_arg else {
                let configured_total = list.len();
                let items: Vec<Value> = list
                    .into_iter()
                    .filter(|c| auth.is_infra_allowed(&c.env_tag))
                    .map(|c| json!({ "id": c.id, "name": c.name, "kind": c.kind, "endpoint": c.endpoint, "envTag": McpConfig::normalize_scope_env(&c.env_tag) }))
                    .collect();
                let env = build_infra_list_envelope(
                    "可观测数据源（Elasticsearch / Prometheus / Loki）",
                    "基础设施中心 → 可观测检索",
                    configured_total,
                    items,
                    auth,
                );
                let text = serde_json::to_string_pretty(&env).unwrap_or_else(|_| "{}".into());
                return Ok(("observability".into(), "obs_list".into(), cap_and_redact(&text)));
            };
            let found = list
                .into_iter()
                .find(|c| c.id == cid || c.name.eq_ignore_ascii_case(cid))
                .ok_or_else(|| format!("未找到可观测数据源：{cid}"))?;
            if !auth.is_infra_allowed(&found.env_tag) {
                return Err(auth.denial_reason_for_env(&found.name, &found.env_tag));
            }
            let section = args.get("section").and_then(Value::as_str).unwrap_or("health");
            let target = args.get("target").and_then(Value::as_str);
            let query = args.get("query").and_then(Value::as_str).unwrap_or("");
            let range_mins = args.get("range_mins").and_then(Value::as_u64);
            let limit = args.get("limit").and_then(Value::as_u64).map(|v| (v as usize).clamp(1, 100));
            let text = match section {
                "indices" => serde_json::to_string_pretty(&crate::observability_client::obs_list_indices_internal(store, &found.id).await?).unwrap_or_default(),
                "alerts" => serde_json::to_string_pretty(&crate::observability_client::obs_list_alerts_internal(store, &found.id).await?).unwrap_or_default(),
                "query" => serde_json::to_string_pretty(&crate::observability_client::obs_query_internal(store, &found.id, target, query, range_mins, limit).await?).unwrap_or_default(),
                _ => serde_json::to_string_pretty(&crate::observability_client::obs_health_internal(store, &found.id).await?).unwrap_or_default(),
            };
            Ok((format!("obs:{}", found.name), format!("obs_query:{section}"), cap_and_redact(&text)))
        }
        "conch_registry_get" => {
            let conn_arg = args.get("connection_id").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty());
            let list = {
                let s = store.lock().map_err(|e| e.to_string())?;
                s.infra_connection_list(Some("registry"))?
            };
            let Some(cid) = conn_arg else {
                let configured_total = list.len();
                let items: Vec<Value> = list
                    .into_iter()
                    .filter(|c| auth.is_infra_allowed(&c.env_tag))
                    .map(|c| json!({ "id": c.id, "name": c.name, "kind": c.kind, "endpoint": c.endpoint, "envTag": McpConfig::normalize_scope_env(&c.env_tag), "readOnly": c.read_only }))
                    .collect();
                let env = build_infra_list_envelope(
                    "配置/注册中心连接",
                    "基础设施中心 → 配置与注册中心",
                    configured_total,
                    items,
                    auth,
                );
                let text = serde_json::to_string_pretty(&env).unwrap_or_else(|_| "{}".into());
                return Ok(("registry".into(), "registry_list".into(), cap_and_redact(&text)));
            };
            let found = list
                .into_iter()
                .find(|c| c.id == cid || c.name.eq_ignore_ascii_case(cid))
                .ok_or_else(|| format!("未找到配置/注册中心连接：{cid}"))?;
            if !auth.is_infra_allowed(&found.env_tag) {
                return Err(auth.denial_reason_for_env(&found.name, &found.env_tag));
            }
            let section = args.get("section").and_then(Value::as_str).unwrap_or("keys");
            let prefix = args.get("prefix").and_then(Value::as_str);
            let group = args.get("group").and_then(Value::as_str);
            let text = match section {
                "services" => serde_json::to_string_pretty(&crate::registry_client::registry_list_services_internal(store, &found.id).await?).unwrap_or_default(),
                "history" => {
                    let k = prefix.map(str::trim).filter(|s| !s.is_empty()).ok_or_else(|| "section=history 必须提供 prefix(key) 参数。".to_string())?;
                    serde_json::to_string_pretty(&crate::registry_client::registry_get_history_internal(store, &found.id, k, group).await?).unwrap_or_default()
                }
                _ => serde_json::to_string_pretty(&crate::registry_client::registry_list_keys_internal(store, &found.id, prefix).await?).unwrap_or_default(),
            };
            Ok((format!("registry:{}", found.name), format!("registry_get:{section}"), cap_and_redact(&text)))
        }
        other => Err(format!("未知的基础设施只读工具：{other}")),
    }
}

/// Called by `mcp_client_call_tool` when the built-in AI Agent invokes `mcp__conch__*`.
pub async fn call_agent_tool(
    store: &Mutex<Store>,
    tool_name: &str,
    arguments: Value,
) -> Result<McpToolCallOutput, String> {
    let canonical = if tool_name.starts_with("conch_") {
        tool_name.to_string()
    } else {
        format!("conch_{tool_name}")
    };
    let auth = {
        let s = store.lock().map_err(|e| e.to_string())?;
        CallerAuthContext::for_agent(&s)
    };
    let result = execute_infra_tool_inner(store, &canonical, &arguments, &auth).await;
    match result {
        Ok((target, action, content)) => {
            if let Ok(s) = store.lock() {
                let _ = s.audit_add(0, &action, "safe", &format!("agent_infra:{target}"), "auto_readonly");
            }
            Ok(McpToolCallOutput {
                ok: true,
                content,
                is_error: false,
                server_name: INFRA_SERVER_NAME.into(),
                tool_name: tool_name.into(),
            })
        }
        Err(err) => {
            if let Ok(s) = store.lock() {
                let _ = s.audit_add(0, &canonical, "warn", &format!("agent_infra denied: {err}"), "denied");
            }
            Ok(McpToolCallOutput {
                ok: false,
                content: err,
                is_error: true,
                server_name: INFRA_SERVER_NAME.into(),
                tool_name: tool_name.into(),
            })
        }
    }
}

pub async fn execute_infra_tool_scoped(
    store: &Mutex<Store>,
    canonical_name: &str,
    args: &Value,
    scope_cfg: Option<&McpConfig>,
) -> Result<(String, String, String), String> {
    let auth = match scope_cfg {
        Some(cfg) => CallerAuthContext::for_mcp(cfg, Vec::new()),
        None => {
            let s = store.lock().map_err(|e| e.to_string())?;
            CallerAuthContext::for_agent(&s)
        }
    };
    execute_infra_tool_inner(store, canonical_name, args, &auth).await
}

/// Called by Conch's local MCP Server (`src-tauri/src/mcp/tools.rs`) with full `McpConfig` scope check.
pub(crate) async fn dispatch_mcp_server_tool(
    shared: &ServerShared,
    name: &str,
    args: &Value,
) -> Result<(String, String, String), (String, String, bool, String)> {
    let cfg = shared.config_snapshot();
    match shared.backend.call_infra_tool(name, args.clone(), cfg).await {
        Ok(ok) => Ok(ok),
        Err(e) => {
            let mut final_err = e;
            if crate::mcp::desktop_bridge::is_keychain_error(&final_err) {
                if let Some(dir) = shared.backend.desktop_bridge_data_dir() {
                    if let Some(desc) = crate::mcp::desktop_bridge::load_active(dir) {
                        let scope_envs = shared.config_snapshot().allowed_envs;
                        match crate::mcp::desktop_bridge::call_tool_scoped(
                            &desc,
                            name,
                            args.clone(),
                            40,
                            Some(&scope_envs),
                        )
                        .await
                        {
                            Ok(bridged) => return Ok(("-".into(), name.into(), bridged)),
                            Err(be) => {
                                final_err = format!(
                                    "{final_err}（已尝试复用运行中的 Conch 桌面端桥接，同样受阻：{be}）"
                                );
                            }
                        }
                    }
                }
            }
            let blocked = final_err.contains("不在 MCP 允许白名单") || final_err.contains("只读");
            Err(("-".into(), name.into(), blocked, final_err))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::ensure_readonly_mq_section;

    #[test]
    fn rabbitmq_sampling_is_rejected_before_any_broker_request() {
        for kind in ["rabbitmq", "AMQP", " RabbitMQ "] {
            assert!(ensure_readonly_mq_section(kind, "sample").is_err());
            for section in ["overview", "topics", "groups"] {
                assert!(ensure_readonly_mq_section(kind, section).is_ok());
            }
        }
        assert!(ensure_readonly_mq_section("kafka", "sample").is_ok());
    }
}
