//! Unified Rust Ops Engine: single source of truth for all 10 full-system operations tools
//! shared identically by Conch's MCP Server, built-in terminal Agent, and Global AI Ops Workbench:
//!   1. `conch_inventory`
//!   2. `conch_group_triage`
//!   3. `conch_group_exec_readonly`
//!   4. `conch_compare`
//!   5. `conch_service_topology`
//!   6. `conch_kube_cluster_triage`
//!   7. `conch_system_triage`
//!   8. `conch_incident_timeline`
//!   9. `conch_change_plan`
//!  10. `conch_verify_change`

pub mod auth;
pub mod business_cost;
pub mod change_plan;
pub mod compare;
pub mod deep_discovery;
pub mod investigations;
pub mod kube_triage;
pub mod log_intelligence;
pub mod runner;
pub mod search_logs;
pub mod system_triage;
pub mod topology;
pub mod trace_diagnose;
pub mod triage;
pub mod watch;

use crate::{
    mcp::ServerShared,
    mcp_client::{McpRemoteTool, McpToolCallOutput},
    pty::SessionManager,
    redact::redact_sensitive,
    store::Store,
};
use auth::{AgentOpsScopeConfig, CallerAuthContext, HostTargetFilter};
use change_plan::{BusinessVerifySpec, ChangePlan, CreateChangePlanInput};
use runner::{DesktopOpsRuntime, McpOpsRuntime, OpsRuntime};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use system_triage::{IncidentSnapshotSummary, SystemTriageRequest};
use tauri::State;
use tokio_util::sync::CancellationToken;
use topology::{ServiceTopology, ServiceTopologyInput};

pub const OPS_SERVER_ID: &str = "conch-ops";
pub const OPS_SERVER_NAME: &str = "Conch System Ops";

/// Shared schema for `verify_specs` items across `conch_change_plan` and `conch_verify_change`.
fn verify_spec_item_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "kind": { "type": "string", "enum": ["http", "command", "docker", "metric_compare"] },
            "label": { "type": "string" },
            "url": { "type": "string" },
            "expected_status": { "type": "integer" },
            "max_latency_ms": { "type": "integer" },
            "command": { "type": "string" },
            "container_name": { "type": "string" },
            "expected_contains": { "type": "string" },
            "obs_connection_id": { "type": "string" },
            "prom_url": { "type": "string" },
            "metric_name": { "type": "string" },
            "canary_query": { "type": "string" },
            "baseline_query": { "type": "string" },
            "window_mins": { "type": "integer" },
            "direction": { "type": "string", "enum": ["lower_is_better", "higher_is_better"] },
            "max_relative_degradation_pct": { "type": "number" },
            "max_abs_delta": { "type": "number" }
        },
        "required": ["kind"]
    })
}

/// Schema for `conch_search_logs` (factored out to keep `json!` recursion depth shallow).
fn search_logs_tool_schema() -> Value {
    json!({
        "name": "conch_search_logs",
        "description": "按主机分组（或当前会话 sid 所属分组）自动发现可读日志来源（运行中/已退出 Docker 容器、非系统 systemd 服务、容器挂载日志文件及关联 K8s Pod），并在完整时间窗内先于服务端筛选再限量返回（搜索范围与返回条数分离，避免大日志漏检）。明确给出每台主机与每个来源的读取状态、扫描行数、首末读取时间、命中数、离线/超时主机、容器被替换导致的“当前来源未覆盖故障时间”与已检查历史来源，以及数据库实例的业务表搜索边界。",
        "inputSchema": {
            "type": "object",
            "properties": {
                "sid": { "type": "string", "description": "可选：当前会话 ID / host:<id> / 别名 / IP，将自动解析其所属主机分组并并发查询组内全部已授权主机" },
                "group": { "type": "string", "description": "可选：主机分组名称（如 正式环境）" },
                "host_ids": { "type": "array", "items": { "type": "integer" }, "description": "可选：显式指定已保存主机 ID 列表" },
                "host_aliases": { "type": "array", "items": { "type": "string" }, "description": "可选：显式指定已保存主机别名或地址列表" },
                "since": { "type": "string", "description": "起始时间：支持相对时长（10m、2h）、今天/昨天（今天、today、今天 09:30、昨天 16:45、yesterday 16:45）或 ISO/RFC3339 时间戳（默认 2h）" },
                "until": { "type": "string", "description": "可选：结束时间（同 since 格式，如 昨天 16:48 或 2026-12-09T16:48:00+08:00）" },
                "mode": { "type": "string", "enum": ["search", "errors"], "description": "查询模式：search（默认，按 query 检索）或 errors（错误汇总模式：仅传分组与时间窗即可自动扫描全组常见报错并聚合成时间/服务/根因/日志来源与阻塞步骤）" },
                "include_mode": { "type": "string", "enum": ["all", "any"], "description": "多关键词匹配逻辑：all（search 默认）或 any（errors 默认）" },
                "query": { "description": "搜索关键词/单号/traceId（字符串或字符串数组；mode=errors 时可省略，自动启用常见报错关键词）", "oneOf": [{ "type": "string" }, { "type": "array", "items": { "type": "string" } }] },
                "exclude": { "description": "可选：排除词（字符串或字符串数组，命中任意排除词即在服务端过滤）", "oneOf": [{ "type": "string" }, { "type": "array", "items": { "type": "string" } }] },
                "case_insensitive": { "type": "boolean", "description": "是否忽略大小写（默认 false）" },
                "limit": { "type": "integer", "minimum": 1, "maximum": 500, "description": "最多返回的命中日志条数（默认 50，最大 500；仅限制展示条数，不影响完整时间窗全量扫描）" },
                "services": { "type": "array", "items": { "type": "string" }, "description": "可选：按服务/容器/Pod/镜像关键字缩小搜索范围" },
                "kube_context": { "type": "string", "description": "可选：显式附加查询的 Kubernetes context（未传时也会自动从服务拓扑关联）" },
                "kube_namespace": { "type": "string", "description": "可选：Kubernetes 命名空间" },
                "connectionId": { "type": "string", "description": "可选：Kubernetes 连接标识（与 conch_kube_contexts 一致）" },
                "connection_id": { "type": "string", "description": "connectionId 的别名" },
                "include_systemd": { "type": "boolean", "description": "是否自动纳入非系统 systemd 服务日志（默认 true）" },
                "include_mounted_logs": { "type": "boolean", "description": "是否按只读安全策略检查容器挂载的宿主机日志文件（含轮转及 .gz 压缩历史日志，默认 true）" },
                "deduplicate": { "type": "boolean", "description": "是否去重合并跨日志通道/同堆栈重复报错，并保留原始样本与重复次数（默认 false）" },
                "group_by_exception": { "type": "boolean", "description": "是否按异常类型与归一化签名聚合成 exceptionGroups（含影响主机/服务/首末时间/堆栈样本，默认 false）" },
                "include_stacktrace": { "type": "boolean", "description": "是否自动折叠捕获命中行之后的 Java/Python/Go/Node.js 多行异常堆栈（默认 false）" },
                "context_before": { "type": "integer", "minimum": 0, "maximum": 30, "description": "可选：每条命中日志附带前 N 行上下文（0~30，默认 0）" },
                "context_after": { "type": "integer", "minimum": 0, "maximum": 50, "description": "可选：每条命中日志附带后 N 行上下文（0~50，默认 0）" },
                "sort_by": { "type": "string", "enum": ["time", "relevance"], "description": "排序方式：time（默认按时间）或 relevance（按异常严重度与相关性排序，并自动降权 ERROR 级别的“消息处理成功”等伪报错噪音）" },
                "timeout_secs": { "type": "integer", "minimum": 5, "maximum": 60, "description": "单台主机超时秒数（默认 25，单机超时不影响返回其他主机结果）" }
            },
            "additionalProperties": false
        }
    })
}

fn watch_tool_schema() -> Value {
    // 单目标和组合内的每个目标共用参数定义。采样周期和停止条件只允许在顶层设置。
    let target = json!({
        "kind": { "type": "string", "enum": ["sql", "logs", "http", "docker", "kube_pod", "mq", "redis", "host_metrics"], "description": "单目标类型，和 targets 二选一 / Single target kind, omit for a group" },
        "label": { "type": "string", "description": "可选：便于识别的监控名称" },
        "connection_id": { "type": "string", "description": "kind=sql/redis/mq 时的连接 ID 或名称" },
        "database": { "type": "string", "description": "可选：kind=sql 时覆盖默认库名" },
        "sql": { "type": "string", "description": "kind=sql 时必填：只读 SELECT 语句（单行首数值列或行数作为主指标）" },
        "key_columns": { "type": "array", "items":{"type":"string"}, "uniqueItems": true, "description": "SQL 唯一行键，支持组合键，忽略行序并输出行差异 / Unique non-null SQL key(s) for order-independent row diffs" },
        "watch_columns": { "type": "array", "items":{"type":"string"}, "uniqueItems": true, "description": "SQL 比较字段，默认比较所有非键且未忽略的列 / SQL fields to compare, defaults to all non-key, non-ignored columns" },
        "ignore_columns": { "type": "array", "items":{"type":"string"}, "uniqueItems": true, "description": "忽略时钟等易变列，不与行键或比较列重叠 / Exclude volatile columns, disjoint from keys and watched fields" },
        "metric_column": { "type": "string", "description": "SQL 独立阈值指标，取最大非空数值，可同时忽略该列的日常波动 / Threshold on max non-null number, even in an ignored column" },
        "sid": { "type": "string", "description": "可选：kind=logs 时的会话/主机标识" },
        "group": { "type": "string", "description": "可选：kind=logs/docker/host_metrics 时的主机分组名" },
        "env": { "type": "string", "enum": ["dev", "staging", "prod", "untagged"] },
        "host_ids": { "type": "array", "items": { "type": "integer" } },
        "host_aliases": { "type": "array", "items": { "type": "string" } },
        "query": { "description": "可选：kind=logs 时的搜索关键词", "oneOf": [{ "type": "string" }, { "type": "array", "items": { "type": "string" } }] },
        "services": { "type": "array", "items": { "type": "string" }, "description": "可选：kind=logs 时的服务名过滤" },
        "mode": { "type": "string", "enum": ["search", "errors"], "description": "可选：kind=logs 时的检索模式" },
        "url": { "type": "string", "description": "kind=http 时必填：只读 GET/HEAD 探测 URL" },
        "method": { "type": "string", "enum": ["GET", "HEAD"] },
        "channel_kind": { "type": "string", "enum": ["direct", "ssh", "kube"] },
        "ssh_host_id": { "type": "integer" },
        "kube_context": { "type": "string", "description": "可选：kind=kube_pod/logs/http 时的 K8s context" },
        "kube_namespace": { "type": "string", "description": "可选：K8s 命名空间" },
        "topic": { "type": "string", "description": "可选：kind=mq 时的 Topic/Queue 过滤" },
        "metric": { "type": "string", "description": "可选：kind=redis 时关注的 INFO 指标键（默认 connected_clients）" },
        "threshold": { "type": "number", "description": "可选：异常阈值（触发 threshold 事件）" },
        "threshold_op": { "type": "string", "enum": ["gte", "lte", "gt", "lt", "eq"], "description": "阈值比较符（默认 gte）" }
    });
    let mut properties = json!({
        "action": { "type": "string", "enum": ["start", "status", "events", "stop"], "description": "操作类型：start(启动监控并采集基线) / status(查看单个或全部任务状态) / events(按 since_seq 增量拉取变化/异常事件) / stop(手动停止)" },
        "watch_id": { "type": "string", "description": "监控任务 ID（events / stop 必填；status 省略时列出全部监控任务）" },
        "since_seq": { "type": "integer", "minimum": 0, "description": "action=events 时的增量游标，仅返回 seq > since_seq 的新变化/异常事件" },
        "wait_secs": { "type": "integer", "minimum": 0, "maximum": 60, "description": "events 等待游标之后的事件或停止，默认立即返回 / Wait for newer events or stop, default 0 seconds" },
        "poll_now": { "type": "boolean", "description": "可选：在 status/events 时立即触发一次按需采样（默认 false）" },
        "interval_secs": { "type": "integer", "minimum": 5, "maximum": 300, "description": "采样间隔秒数（默认 15）" },
        "max_duration_secs": { "type": "integer", "minimum": 15, "maximum": 3600, "description": "最长监控秒数（默认 600）" },
        "max_unchanged_cycles": { "type": "integer", "minimum": 1, "maximum": 500, "description": "可选：连续 N 次无变化后自动停止" },
        "stop_condition": { "type": "string", "enum": ["manual", "on_change", "on_anomaly", "on_threshold", "on_zero"], "description": "自动结束条件（默认 manual；组合监控 on_zero 要求全部目标归零，其他条件任一目标满足即停止） / Group on_zero requires all targets, other conditions match any target" },
        "targets": {
            "type": "array", "minItems": 1, "maxItems": 8,
            "description": "组合监控，共享采样周期和游标，每个目标可指定唯一标签 / Monitor up to 8 targets with one interval and cursor. Use unique labels.",
            "items": {"type": "object", "required": ["kind"], "additionalProperties": false, "properties": target}
        }
    });
    if let (Some(all), Value::Object(fields)) = (properties.as_object_mut(), target) {
        all.extend(fields);
    }
    json!({
        "name": "conch_watch",
        "description": "持续只读监控 SQL、日志、HTTP、Docker、Kubernetes、MQ、Redis 和主机。重复查询时优先使用 start + events。可组合多个目标、按字段识别变化、等待增量事件。 / Monitor a single source or multiple targets. Prefer start + events over repeated calls. Supports keyed SQL diffs, thresholds, stop conditions and long polling.",
        "inputSchema": {
            "type": "object",
            "properties": properties,
            "required": ["action"],
            "additionalProperties": false
        }
    })
}

/// Canonical 14-tool schema definitions exposed identically to MCP Server and built-in AI Agent.
pub fn mcp_tool_definitions() -> Vec<Value> {
    let verify_item = verify_spec_item_schema();
    vec![
        json!({
            "name": "conch_inventory",
            "annotations": { "title": "Discover authorized infrastructure", "readOnlyHint": true },
            "description": "发现资产的首选入口 / First call for authorized infrastructure discovery (SSH, Kubernetes, databases, MongoDB, Redis, RabbitMQ, logs and metrics). 查询当前已授权范围内的全系统资产目录：主机分组树、各组主机状态/环境标签/活跃会话、Kubernetes 集群、数据库/Redis、MQ/监控/S3/注册中心与 HTTP 探活清单，并明确列出因权限被过滤的资产数量。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "group": { "type": "string", "description": "可选：按主机分组名过滤（如 正式环境 / ungrouped）" },
                    "env": { "type": "string", "enum": ["dev", "staging", "prod", "untagged"], "description": "可选：按环境标签过滤" }
                },
                "additionalProperties": false
            }
        }),
        json!({
            "name": "conch_group_triage",
            "description": "对指定主机分组或主机集合并发执行只读健康体检（SSH 连通性、CPU 负载、内存、磁盘、异常 systemd 服务、异常/退出 Docker 容器、内核 OOM/IO 报错），按异常严重度排序汇总并标记共性故障。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "group": { "type": "string", "description": "可选：主机分组名称（如 正式环境）" },
                    "env": { "type": "string", "enum": ["dev", "staging", "prod", "untagged"], "description": "可选：按环境标签筛选主机" },
                    "host_ids": { "type": "array", "items": { "type": "integer" }, "description": "可选：显式指定已保存的主机 ID 列表" },
                    "host_aliases": { "type": "array", "items": { "type": "string" }, "description": "可选：显式指定已保存的主机别名或地址列表" },
                    "max_hosts": { "type": "integer", "minimum": 1, "maximum": 50, "description": "单次最大巡检主机数（默认 20）" },
                    "timeout_secs": { "type": "integer", "minimum": 8, "maximum": 60, "description": "单机超时秒数（默认 20）" }
                },
                "additionalProperties": false
            }
        }),
        json!({
            "name": "conch_group_exec_readonly",
            "description": "对分组内多台已授权主机并发执行同一条白名单只读排查命令（如 docker ps、df -h、ss -lnt），自动脱敏并按输出特征聚类，高亮与其他节点不一致的异常主机。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "command": { "type": "string", "description": "严格白名单只读排查命令" },
                    "group": { "type": "string", "description": "可选：主机分组名称" },
                    "env": { "type": "string", "enum": ["dev", "staging", "prod", "untagged"], "description": "可选：环境标签过滤" },
                    "host_ids": { "type": "array", "items": { "type": "integer" }, "description": "可选：已保存的主机 ID 列表" },
                    "host_aliases": { "type": "array", "items": { "type": "string" }, "description": "可选：已保存的主机别名列表" },
                    "max_hosts": { "type": "integer", "minimum": 1, "maximum": 50 },
                    "timeout_secs": { "type": "integer", "minimum": 5, "maximum": 60 }
                },
                "required": ["command"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "conch_compare",
            "description": "横向对比 2~10 台已保存主机（如主备节点 148 与 149）的资源水位、Docker 容器差异（缺失/异常/镜像版本不一致）、异常 systemd 服务、Keepalived/VIP、监听 TCP 端口差异及可选只读命令输出，输出结构化差异矩阵。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "host_ids": { "type": "array", "items": { "type": "integer" }, "description": "可选：待对比的主机 ID 列表（2~10 台）" },
                    "host_aliases": { "type": "array", "items": { "type": "string" }, "description": "可选：待对比的主机别名或地址列表" },
                    "group": { "type": "string", "description": "可选：直接对比该分组下的全部已授权主机（最多 10 台）" },
                    "command": { "type": "string", "description": "可选：附加一条只读对比命令" },
                    "timeout_secs": { "type": "integer", "minimum": 8, "maximum": 60 }
                },
                "additionalProperties": false
            }
        }),
        json!({
            "name": "conch_service_topology",
            "description": "查询或深度自动发现应用/服务与主机分组、主机、Docker/Systemd 应用版本与日志源、K8s 集群、MySQL/MongoDB/Redis/RabbitMQ/Kafka/Nginx 及可观测系统的资产依赖关系图（deep_discover=true 时实时探测容器/端口/Nginx 上游并自动匹配 Conch 已授权连接，明确标注缺失或无权连接）。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "service": { "type": "string", "description": "可选：服务或应用名称关键字（如 登录服务 / 正式环境）" },
                    "group": { "type": "string", "description": "可选：主机分组名称（配合 deep_discover=true 深入扫描组内服务器架构与中间件）" },
                    "env": { "type": "string", "enum": ["dev", "staging", "prod", "untagged"], "description": "可选：按环境标签过滤" },
                    "include_discovered": { "type": "boolean", "description": "是否包含自动发现的候选依赖关系（默认 true）" },
                    "deep_discover": { "type": "boolean", "description": "是否对已授权主机执行实时深度架构发现（Docker 镜像摘要/日志源/依赖环境变量/监听端口/Nginx 上游 + 自动匹配数据库/MQ/Redis 授权连接，默认 false）" }
                },
                "additionalProperties": false
            }
        }),
        json!({
            "name": "conch_kube_cluster_triage",
            "description": "并发扫描单个或多个已授权 Kubernetes 集群：提取 NotReady/压力节点、CrashLoopBackOff/OOMKilled/Pending/高重启 Pod、近期 Warning 事件与未绑定 PVC，并明确列出 RBAC 或连接缺失项。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "contexts": { "type": "array", "items": { "type": "string" }, "description": "可选：指定集群 context 列表（省略时扫描全部已授权集群，最多 5 个）" },
                    "env": { "type": "string", "enum": ["dev", "staging", "prod", "untagged"], "description": "可选：按集群环境标签筛选" },
                    "namespace": { "type": "string", "description": "可选：限定单个命名空间" },
                    "timeout_secs": { "type": "integer", "minimum": 6, "maximum": 30 }
                },
                "additionalProperties": false
            }
        }),
        json!({
            "name": "conch_system_triage",
            "description": "故障排查主入口 / Preferred cross-layer troubleshooting for API errors, host/container failures, database latency and MQ backlog; discover assets with conch_inventory first. 全栈跨层联合诊断：支持按分组/服务自动发现架构与中间件（auto_discover）、并发执行深度根因排查（deep_diagnosis=true 时自动联动去重堆栈日志检索 + 主机/Docker/K8s含--previous崩溃日志与OOM分析 + 数据库死锁/锁等待/慢SQL + Redis主从与慢日志 + MQ积压），一次调用输出按证据强度排序的根因候选、关联时间线与缺失权限/连接清单。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "service": { "type": "string", "description": "可选：服务/应用名称（自动从资产关系图展开关联资源）" },
                    "group": { "type": "string", "description": "可选：主机分组名称" },
                    "env": { "type": "string", "enum": ["dev", "staging", "prod", "untagged"], "description": "可选：环境标签" },
                    "symptom": { "type": "string", "description": "可选：故障现象描述（如 任务执行缓慢 / 登录接口响应慢 / 死锁）" },
                    "since": { "type": "string", "description": "可选：deep_diagnosis=true 时的日志排查时间窗（如 30m / 2h / 今天 14:00，默认 30m）" },
                    "auto_discover": { "type": "boolean", "description": "是否自动扫描组内主机运行时架构并关联已授权 DB/Redis/MQ 连接（deep_diagnosis=true 时默认启用）" },
                    "deep_diagnosis": { "type": "boolean", "description": "是否启用一站式深度根因排查（自动发现 + 去重堆栈日志 + DB死锁/锁/慢SQL + Redis/MQ + K8s崩溃取证，默认 false）" },
                    "host_ids": { "type": "array", "items": { "type": "integer" } },
                    "kube_contexts": { "type": "array", "items": { "type": "string" } },
                    "db_ids": { "type": "array", "items": { "type": "string" } },
                    "mq_ids": { "type": "array", "items": { "type": "string" } },
                    "obs_ids": { "type": "array", "items": { "type": "string" } },
                    "http_urls": { "type": "array", "items": { "type": "string" } },
                    "include_unconfirmed_topology": { "type": "boolean", "description": "是否使用自动发现的未确认依赖边（默认 true）" },
                    "timeout_secs": { "type": "integer", "minimum": 8, "maximum": 60 }
                },
                "additionalProperties": false
            }
        }),
        json!({
            "name": "conch_incident_timeline",
            "description": "检索历史全栈诊断快照与故障时间线（支持按服务/现象/主机关键字检索，用于复盘或继续上次排查）。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "可选：按标题、作用域或异常证据关键字检索" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 30, "description": "返回最近条数（默认 10）" }
                },
                "additionalProperties": false
            }
        }),
        json!({
            "name": "conch_change_plan",
            "description": "生成可人工审批的结构化变更与灰度计划（仅创建待审批计划，绝不直接执行写操作）：绑定已验证主机 ID、风险评估、首台灰度批次、业务健康验证项与明确回滚方案。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "title": { "type": "string", "description": "变更标题" },
                    "command": { "type": "string", "description": "待审批执行的变更命令" },
                    "reason": { "type": "string", "description": "变更原因与证据依据" },
                    "impact": { "type": "string", "description": "影响范围评估" },
                    "group": { "type": "string", "description": "可选：目标主机分组" },
                    "host_ids": { "type": "array", "items": { "type": "integer" }, "description": "可选：目标已保存主机 ID 列表" },
                    "host_aliases": { "type": "array", "items": { "type": "string" }, "description": "可选：目标已保存主机别名列表" },
                    "pre_check_command": { "type": "string", "description": "可选：变更前只读检查命令" },
                    "rollback_command": { "type": "string", "description": "明确回滚命令（与 rollback_unavailable_reason 二选一必填）" },
                    "rollback_unavailable_reason": { "type": "string", "description": "若无法自动回滚，必须说明人工恢复步骤" },
                    "canary_first": { "type": "boolean", "description": "是否首台灰度验证后再滚动其余节点（多机/生产强制开启）" },
                    "verify_specs": {
                        "type": "array",
                        "description": "变更后业务/服务健康验证项（支持 http / docker / command / metric_compare；生产环境或多机变更至少必填 1 项）",
                        "items": verify_item.clone()
                    }
                },
                "required": ["title", "command"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "conch_verify_change",
            "description": "对变更计划或指定目标执行严格只读的业务与服务健康验证（HTTP 状态码/延迟/关键字、Docker 容器健康状态、只读核验命令、Prometheus 灰度/稳定组业务指标对比），判断是否通过或建议触发回滚。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "plan_id": { "type": "string", "description": "可选：已创建的变更计划 ID（自动加载其目标主机与验证项）" },
                    "host_ids": { "type": "array", "items": { "type": "integer" } },
                    "verify_specs": {
                        "type": "array",
                        "items": verify_item
                    },
                    "timeout_secs": { "type": "integer", "minimum": 5, "maximum": 45 }
                },
                "additionalProperties": false
            }
        }),
        json!({
            "name": "conch_trace_diagnose",
            "description": "慢请求追因分析 / Diagnose a particular slow or failed request; prefer an existing trace ID, use a known read-only health URL only when authorized. 按 trace_id 或实时探活 URL 关联 Gateway/Pod/下游调用/数据库等待，按真实独占耗时占比（selfMs）与错误源排序根因候选，并与最近一次发布变更时间对齐，所有 Span 均附带可核验原始证据。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "trace_id": { "type": "string", "description": "可选：待追踪的 trace_id" },
                    "url": { "type": "string", "description": "可选：实时只读 GET 探活 URL（自动捕获 X-Trace-Id 与 Server-Timing / JSON Span）" },
                    "service": { "type": "string", "description": "可选：业务服务名称（从资产关系图自动补齐关联 DB/监控/集群）" },
                    "obs_id": { "type": "string", "description": "可选：Loki/Elasticsearch 可观测连接 ID" },
                    "db_id": { "type": "string", "description": "可选：关联数据库连接 ID（提取慢查询/锁等待）" },
                    "kube_context": { "type": "string", "description": "可选：K8s 集群 context（对齐近期 Deployment 发布记录）" },
                    "kube_namespace": { "type": "string" },
                    "deployments": { "type": "array", "items": { "type": "string" } },
                    "spans": { "type": "array", "description": "可选：直接传入 Span 列表" },
                    "release_events": { "type": "array", "description": "可选：直接传入发布时间记录用于时间对齐" },
                    "timeout_secs": { "type": "integer", "minimum": 5, "maximum": 45 }
                },
                "additionalProperties": false
            }
        }),
        json!({
            "name": "conch_business_cost",
            "description": "业务维度单位成本与费用变化归因：结合服务拓扑聚合多集群工作负载与专属虚机，计算每万笔订单/请求成本，将环比变化拆解为业务量增长、副本数变化、节点换型与空闲容量四维因子，并单列共享资源分摊依据。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "service": { "type": "string", "description": "可选：按服务名过滤" },
                    "env": { "type": "string", "enum": ["dev", "staging", "prod", "untagged"] },
                    "window_hours": { "type": "number", "minimum": 1, "maximum": 720, "description": "统计窗口小时数（默认 24）" },
                    "obs_connection_id": { "type": "string", "description": "可选：Prometheus 连接 ID（自动拉取前后窗口业务量）" },
                    "prom_url": { "type": "string", "description": "可选：直连 Prometheus 地址" },
                    "services": { "type": "array", "description": "可选：显式业务服务成本快照列表" },
                    "shared_resources": { "type": "array", "description": "可选：共享资源成本池及分摊规则" }
                },
                "additionalProperties": false
            }
        }),
        search_logs_tool_schema(),
        watch_tool_schema(),
    ]
}

pub fn is_ops_engine_tool(name: &str) -> bool {
    matches!(
        name,
        "conch_inventory"
            | "conch_group_triage"
            | "conch_group_exec_readonly"
            | "conch_compare"
            | "conch_service_topology"
            | "conch_kube_cluster_triage"
            | "conch_system_triage"
            | "conch_incident_timeline"
            | "conch_change_plan"
            | "conch_verify_change"
            | "conch_trace_diagnose"
            | "conch_business_cost"
            | "conch_search_logs"
            | "conch_watch"
    )
}

/// Virtual MCP tools exposed to Conch's built-in Agent (both terminal Agent and Global AI Ops).
pub fn list_agent_tools() -> Vec<McpRemoteTool> {
    mcp_tool_definitions()
        .into_iter()
        .filter_map(|def| {
            let name = def.get("name")?.as_str()?.to_string();
            let short = name.strip_prefix("conch_").unwrap_or(&name).to_string();
            let desc = def.get("description")?.as_str()?.to_string();
            let schema = def.get("inputSchema")?.clone();
            Some(McpRemoteTool {
                server_id: OPS_SERVER_ID.into(),
                server_name: OPS_SERVER_NAME.into(),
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

fn parse_str_array(args: &Value, key: &str) -> Vec<String> {
    args.get(key)
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

fn parse_str_or_array(args: &Value, key: &str) -> Vec<String> {
    match args.get(key) {
        Some(Value::String(s)) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                Vec::new()
            } else {
                vec![trimmed.to_string()]
            }
        }
        Some(Value::Array(arr)) => arr
            .iter()
            .filter_map(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect(),
        _ => Vec::new(),
    }
}

fn parse_i64_array(args: &Value, key: &str) -> Vec<i64> {
    args.get(key)
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(Value::as_i64).collect())
        .unwrap_or_default()
}

fn parse_host_filter(args: &Value) -> HostTargetFilter {
    let group = args
        .get("group")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let env = args
        .get("env")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let max_hosts = args
        .get("max_hosts")
        .and_then(Value::as_u64)
        .map(|n| n as usize)
        .unwrap_or(20);
    HostTargetFilter {
        group,
        host_ids: parse_i64_array(args, "host_ids"),
        host_aliases: parse_str_array(args, "host_aliases"),
        env,
        max_hosts,
    }
}

fn parse_verify_specs(args: &Value) -> Vec<BusinessVerifySpec> {
    args.get("verify_specs")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|v| {
                    let kind = v.get("kind")?.as_str()?.trim().to_string();
                    Some(BusinessVerifySpec {
                        kind,
                        label: v
                            .get("label")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string(),
                        url: v.get("url").and_then(Value::as_str).map(str::to_string),
                        expected_status: v
                            .get("expected_status")
                            .or_else(|| v.get("expectedStatus"))
                            .and_then(Value::as_u64)
                            .map(|n| n as u16),
                        max_latency_ms: v
                            .get("max_latency_ms")
                            .or_else(|| v.get("maxLatencyMs"))
                            .and_then(Value::as_u64),
                        command: v.get("command").and_then(Value::as_str).map(str::to_string),
                        container_name: v
                            .get("container_name")
                            .or_else(|| v.get("containerName"))
                            .and_then(Value::as_str)
                            .map(str::to_string),
                        expected_contains: v
                            .get("expected_contains")
                            .or_else(|| v.get("expectedContains"))
                            .and_then(Value::as_str)
                            .map(str::to_string),
                        obs_connection_id: v
                            .get("obs_connection_id")
                            .or_else(|| v.get("obsConnectionId"))
                            .and_then(Value::as_str)
                            .map(str::to_string),
                        prom_url: v
                            .get("prom_url")
                            .or_else(|| v.get("promUrl"))
                            .and_then(Value::as_str)
                            .map(str::to_string),
                        metric_name: v
                            .get("metric_name")
                            .or_else(|| v.get("metricName"))
                            .and_then(Value::as_str)
                            .map(str::to_string),
                        canary_query: v
                            .get("canary_query")
                            .or_else(|| v.get("canaryQuery"))
                            .and_then(Value::as_str)
                            .map(str::to_string),
                        baseline_query: v
                            .get("baseline_query")
                            .or_else(|| v.get("baselineQuery"))
                            .and_then(Value::as_str)
                            .map(str::to_string),
                        window_mins: v
                            .get("window_mins")
                            .or_else(|| v.get("windowMins"))
                            .and_then(Value::as_u64),
                        direction: v.get("direction").and_then(Value::as_str).map(str::to_string),
                        max_relative_degradation_pct: v
                            .get("max_relative_degradation_pct")
                            .or_else(|| v.get("maxRelativeDegradationPct"))
                            .and_then(Value::as_f64),
                        max_abs_delta: v
                            .get("max_abs_delta")
                            .or_else(|| v.get("maxAbsDelta"))
                            .and_then(Value::as_f64),
                        min_observation_secs: v
                            .get("min_observation_secs")
                            .or_else(|| v.get("minObservationSecs"))
                            .and_then(Value::as_u64),
                        min_samples: v
                            .get("min_samples")
                            .or_else(|| v.get("minSamples"))
                            .and_then(Value::as_u64)
                            .map(|n| n as usize),
                        traffic_query: v
                            .get("traffic_query")
                            .or_else(|| v.get("trafficQuery"))
                            .and_then(Value::as_str)
                            .map(str::to_string),
                        min_traffic: v
                            .get("min_traffic")
                            .or_else(|| v.get("minTraffic"))
                            .and_then(Value::as_f64),
                        series_aggregation: v
                            .get("series_aggregation")
                            .or_else(|| v.get("seriesAggregation"))
                            .and_then(Value::as_str)
                            .map(str::to_string),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

pub async fn execute_ops_tool_inner<R: OpsRuntime>(
    store: &Mutex<Store>,
    runtime: &R,
    canonical_name: &str,
    args: &Value,
    auth: &CallerAuthContext,
) -> Result<(String, String, String), String> {
    execute_ops_tool_with_watch(store, runtime, canonical_name, args, auth, None).await
}

pub async fn execute_ops_tool_with_watch<R: OpsRuntime>(
    store: &Mutex<Store>,
    runtime: &R,
    canonical_name: &str,
    args: &Value,
    auth: &CallerAuthContext,
    bg_sampler: Option<Arc<dyn watch::WatchBackgroundSampler>>,
) -> Result<(String, String, String), String> {
    let cancel = CancellationToken::new();
    match canonical_name {
        "conch_inventory" => {
            let group = args.get("group").and_then(Value::as_str);
            let env = args.get("env").and_then(Value::as_str);
            let report = triage::collect_inventory(store, runtime, auth, group, env).await?;
            let text = serde_json::to_string_pretty(&report).unwrap_or_default();
            Ok((
                group.unwrap_or("system").into(),
                "ops:inventory".into(),
                redact_sensitive(&text),
            ))
        }
        "conch_group_triage" => {
            let filter = parse_host_filter(args);
            let timeout = args
                .get("timeout_secs")
                .and_then(Value::as_u64)
                .unwrap_or(20);
            let report =
                triage::run_group_triage(store, runtime, auth, &filter, timeout, cancel).await?;
            let target = report.scope_label.clone();
            let text = serde_json::to_string_pretty(&report).unwrap_or_default();
            Ok((target, "ops:group_triage".into(), redact_sensitive(&text)))
        }
        "conch_group_exec_readonly" => {
            let command = args
                .get("command")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim();
            let filter = parse_host_filter(args);
            let timeout = args
                .get("timeout_secs")
                .and_then(Value::as_u64)
                .unwrap_or(20);
            let report = triage::run_group_exec_readonly(
                store, runtime, auth, &filter, command, timeout, cancel,
            )
            .await?;
            let text = serde_json::to_string_pretty(&report).unwrap_or_default();
            Ok((
                filter.group.unwrap_or_else(|| "hosts".into()),
                format!("ops:group_exec_readonly: {command}"),
                redact_sensitive(&text),
            ))
        }
        "conch_compare" => {
            let filter = parse_host_filter(args);
            let custom_cmd = args.get("command").and_then(Value::as_str);
            let timeout = args
                .get("timeout_secs")
                .and_then(Value::as_u64)
                .unwrap_or(20);
            let report =
                compare::run_compare(store, runtime, auth, &filter, custom_cmd, timeout, cancel)
                    .await?;
            let target = report
                .hosts
                .iter()
                .map(|h| h.key.as_str())
                .collect::<Vec<_>>()
                .join(" vs ");
            let text = serde_json::to_string_pretty(&report).unwrap_or_default();
            Ok((target, "ops:compare".into(), redact_sensitive(&text)))
        }
        "conch_service_topology" => {
            let service = args.get("service").and_then(Value::as_str);
            let group = args.get("group").and_then(Value::as_str);
            let env = args.get("env").and_then(Value::as_str);
            let include_discovered = args
                .get("include_discovered")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            let deep_discover = args
                .get("deep_discover")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let report = topology::query_service_topology_ext(
                store,
                runtime,
                auth,
                service,
                group,
                env,
                include_discovered,
                deep_discover,
            )
            .await?;
            let text = serde_json::to_string_pretty(&report).unwrap_or_default();
            Ok((
                service.or(group).unwrap_or("topology").into(),
                "ops:service_topology".into(),
                redact_sensitive(&text),
            ))
        }
        "conch_kube_cluster_triage" => {
            let contexts = parse_str_array(args, "contexts");
            let env = args.get("env").and_then(Value::as_str);
            let namespace = args.get("namespace").and_then(Value::as_str);
            let timeout = args
                .get("timeout_secs")
                .and_then(Value::as_u64)
                .unwrap_or(15);
            let report = kube_triage::run_kube_cluster_triage(
                runtime, auth, &contexts, env, namespace, timeout,
            )
            .await?;
            let text = serde_json::to_string_pretty(&report).unwrap_or_default();
            Ok((
                format!("kube({})", report.total_clusters),
                "ops:kube_cluster_triage".into(),
                redact_sensitive(&text),
            ))
        }
        "conch_system_triage" => {
            let req = SystemTriageRequest {
                service: args.get("service").and_then(Value::as_str).map(str::to_string),
                group: args.get("group").and_then(Value::as_str).map(str::to_string),
                env: args.get("env").and_then(Value::as_str).map(str::to_string),
                symptom: args.get("symptom").and_then(Value::as_str).map(str::to_string),
                since: args.get("since").and_then(Value::as_str).map(str::to_string),
                auto_discover: args
                    .get("auto_discover")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                deep_diagnosis: args
                    .get("deep_diagnosis")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                host_ids: parse_i64_array(args, "host_ids"),
                kube_contexts: parse_str_array(args, "kube_contexts"),
                db_ids: parse_str_array(args, "db_ids"),
                mq_ids: parse_str_array(args, "mq_ids"),
                obs_ids: parse_str_array(args, "obs_ids"),
                http_urls: parse_str_array(args, "http_urls"),
                include_unconfirmed_topology: args
                    .get("include_unconfirmed_topology")
                    .and_then(Value::as_bool)
                    .unwrap_or(true),
                timeout_secs: args.get("timeout_secs").and_then(Value::as_u64),
            };
            let report = Box::pin(system_triage::run_system_triage(
                store, runtime, auth, &req, cancel,
            ))
            .await?;
            let target = report.scope_label.clone();
            let text = serde_json::to_string_pretty(&report).unwrap_or_default();
            Ok((target, "ops:system_triage".into(), redact_sensitive(&text)))
        }
        "conch_incident_timeline" => {
            let query = args.get("query").and_then(Value::as_str);
            let limit = args
                .get("limit")
                .and_then(Value::as_u64)
                .map(|n| n as usize)
                .unwrap_or(10);
            let items = {
                let s = store.lock().map_err(|e| e.to_string())?;
                system_triage::list_incident_snapshots(&s, query, limit)?
            };
            let text = serde_json::to_string_pretty(&items).unwrap_or_default();
            Ok((
                query.unwrap_or("timeline").into(),
                "ops:incident_timeline".into(),
                redact_sensitive(&text),
            ))
        }
        "conch_change_plan" => {
            let input = CreateChangePlanInput {
                title: args
                    .get("title")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                reason: args
                    .get("reason")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                impact: args
                    .get("impact")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                command: args
                    .get("command")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                pre_check_command: args
                    .get("pre_check_command")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                rollback_command: args
                    .get("rollback_command")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                rollback_unavailable_reason: args
                    .get("rollback_unavailable_reason")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                group: args.get("group").and_then(Value::as_str).map(str::to_string),
                host_ids: parse_i64_array(args, "host_ids"),
                host_aliases: parse_str_array(args, "host_aliases"),
                verify_specs: parse_verify_specs(args),
                canary_first: args
                    .get("canary_first")
                    .and_then(Value::as_bool)
                    .unwrap_or(true),
            };
            let plan = {
                let s = store.lock().map_err(|e| e.to_string())?;
                change_plan::create_change_plan(&s, auth, &input)?
            };
            let text = serde_json::to_string_pretty(&plan).unwrap_or_default();
            Ok((
                plan.id.clone(),
                format!("ops:change_plan {}", plan.title),
                redact_sensitive(&text),
            ))
        }
        "conch_verify_change" => {
            let plan_id = args.get("plan_id").and_then(Value::as_str);
            let host_ids = parse_i64_array(args, "host_ids");
            let specs = parse_verify_specs(args);
            let timeout = args
                .get("timeout_secs")
                .and_then(Value::as_u64)
                .unwrap_or(20);
            let report = change_plan::verify_change_checks(
                store, runtime, auth, plan_id, &host_ids, &specs, timeout, cancel,
            )
            .await?;
            let text = serde_json::to_string_pretty(&report).unwrap_or_default();
            Ok((
                plan_id.unwrap_or("verify").into(),
                "ops:verify_change".into(),
                redact_sensitive(&text),
            ))
        }
        "conch_trace_diagnose" => {
            let req = trace_diagnose::TraceDiagnoseRequest {
                trace_id: args.get("trace_id").or_else(|| args.get("traceId")).and_then(Value::as_str).map(str::to_string),
                url: args.get("url").and_then(Value::as_str).map(str::to_string),
                service: args.get("service").and_then(Value::as_str).map(str::to_string),
                obs_id: args.get("obs_id").or_else(|| args.get("obsId")).and_then(Value::as_str).map(str::to_string),
                db_id: args.get("db_id").or_else(|| args.get("dbId")).and_then(Value::as_str).map(str::to_string),
                kube_context: args.get("kube_context").or_else(|| args.get("kubeContext")).and_then(Value::as_str).map(str::to_string),
                kube_namespace: args.get("kube_namespace").or_else(|| args.get("kubeNamespace")).and_then(Value::as_str).map(str::to_string),
                deployments: parse_str_array(args, "deployments"),
                spans: args
                    .get("spans")
                    .and_then(|v| serde_json::from_value(v.clone()).ok())
                    .unwrap_or_default(),
                release_events: args
                    .get("release_events")
                    .or_else(|| args.get("releaseEvents"))
                    .and_then(|v| serde_json::from_value(v.clone()).ok())
                    .unwrap_or_default(),
                timeout_secs: args.get("timeout_secs").and_then(Value::as_u64),
                offline_sample: args
                    .get("offline_sample")
                    .or_else(|| args.get("offlineSample"))
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                sample_concurrent_db_anomalies: Vec::new(),
            };
            let report = trace_diagnose::run_trace_diagnose(store, runtime, auth, &req).await?;
            let text = serde_json::to_string_pretty(&report).unwrap_or_default();
            Ok((
                report.trace_id.clone(),
                "ops:trace_diagnose".into(),
                redact_sensitive(&text),
            ))
        }
        "conch_business_cost" => {
            let req = business_cost::BusinessCostRequest {
                service: args.get("service").and_then(Value::as_str).map(str::to_string),
                env: args.get("env").and_then(Value::as_str).map(str::to_string),
                window_hours: args.get("window_hours").or_else(|| args.get("windowHours")).and_then(Value::as_f64).unwrap_or(24.0),
                obs_connection_id: args.get("obs_connection_id").or_else(|| args.get("obsConnectionId")).and_then(Value::as_str).map(str::to_string),
                prom_url: args.get("prom_url").or_else(|| args.get("promUrl")).and_then(Value::as_str).map(str::to_string),
                services: args
                    .get("services")
                    .and_then(|v| serde_json::from_value(v.clone()).ok())
                    .unwrap_or_default(),
                shared_resources: args
                    .get("shared_resources")
                    .or_else(|| args.get("sharedResources"))
                    .and_then(|v| serde_json::from_value(v.clone()).ok())
                    .unwrap_or_default(),
            };
            let report = business_cost::run_business_cost_analysis(store, runtime, auth, &req).await?;
            let text = serde_json::to_string_pretty(&report).unwrap_or_default();
            Ok((
                req.service.unwrap_or_else(|| "business_cost".into()),
                "ops:business_cost".into(),
                redact_sensitive(&text),
            ))
        }
        "conch_search_logs" => {
            let req = search_logs::SearchLogsRequest {
                sid: args.get("sid").and_then(Value::as_str).map(str::to_string),
                group: args.get("group").and_then(Value::as_str).map(str::to_string),
                host_ids: parse_i64_array(args, "host_ids"),
                host_aliases: parse_str_array(args, "host_aliases"),
                since: args.get("since").and_then(Value::as_str).map(str::to_string),
                until: args.get("until").and_then(Value::as_str).map(str::to_string),
                mode: args.get("mode").and_then(Value::as_str).map(str::to_string),
                include_mode: args
                    .get("include_mode")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                query: parse_str_or_array(args, "query"),
                exclude: parse_str_or_array(args, "exclude"),
                case_insensitive: args
                    .get("case_insensitive")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                limit: args
                    .get("limit")
                    .and_then(Value::as_u64)
                    .map(|n| n as usize)
                    .unwrap_or(50),
                services: parse_str_array(args, "services"),
                kube_context: args
                    .get("kube_context")
                    .or_else(|| args.get("kubeContext"))
                    .and_then(Value::as_str)
                    .map(str::to_string),
                kube_namespace: args
                    .get("kube_namespace")
                    .or_else(|| args.get("kubeNamespace"))
                    .and_then(Value::as_str)
                    .map(str::to_string),
                connection_id: args
                    .get("connectionId")
                    .or_else(|| args.get("connection_id"))
                    .and_then(Value::as_str)
                    .map(str::to_string),
                include_systemd: args
                    .get("include_systemd")
                    .and_then(Value::as_bool)
                    .unwrap_or(true),
                include_mounted_logs: args
                    .get("include_mounted_logs")
                    .and_then(Value::as_bool)
                    .unwrap_or(true),
                deduplicate: args
                    .get("deduplicate")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                group_by_exception: args
                    .get("group_by_exception")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                include_stacktrace: args
                    .get("include_stacktrace")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                context_before: args
                    .get("context_before")
                    .and_then(Value::as_u64)
                    .map(|n| (n as usize).min(30))
                    .unwrap_or(0),
                context_after: args
                    .get("context_after")
                    .and_then(Value::as_u64)
                    .map(|n| (n as usize).min(50))
                    .unwrap_or(0),
                sort_by: args.get("sort_by").and_then(Value::as_str).map(str::to_string),
                timeout_secs: args
                    .get("timeout_secs")
                    .and_then(Value::as_u64)
                    .unwrap_or(25),
            };
            let report = Box::pin(search_logs::run_search_logs(store, runtime, auth, &req)).await?;
            let target = report
                .scope
                .group
                .clone()
                .unwrap_or_else(|| report.scope.resolved_from.clone());
            let text = serde_json::to_string_pretty(&report).unwrap_or_default();
            Ok((target, "ops:search_logs".into(), redact_sensitive(&text)))
        }
        "conch_watch" => {
            let (target, cmd, val) = Box::pin(watch::handle_watch_action(
                watch::global_watch_manager(),
                store,
                runtime,
                auth,
                args,
                bg_sampler,
            ))
            .await?;
            let text = serde_json::to_string_pretty(&val).unwrap_or_default();
            Ok((target, cmd, redact_sensitive(&text)))
        }
        other => Err(format!("未知全系统运维工具：{other}")),
    }
}

/// Entry point for Conch's built-in AI Agent (`mcp_client_call_tool`).
pub async fn call_agent_tool(
    store: &Mutex<Store>,
    mgr: &SessionManager,
    profiles: &crate::kube::aks::Profiles,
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
    let runtime = DesktopOpsRuntime {
        store,
        mgr,
        profiles,
    };
    match execute_ops_tool_inner(store, &runtime, &canonical, &arguments, &auth).await {
        Ok((_target, _cmd, text)) => Ok(McpToolCallOutput {
            ok: true,
            content: text,
            is_error: false,
            server_name: OPS_SERVER_NAME.into(),
            tool_name: tool_name.into(),
        }),
        Err(err) => Ok(McpToolCallOutput {
            ok: false,
            content: redact_sensitive(&err),
            is_error: true,
            server_name: OPS_SERVER_NAME.into(),
            tool_name: tool_name.into(),
        }),
    }
}

/// Entry point for MCP Server (`mcp/tools.rs::call_tool`).
pub(crate) async fn call_mcp_tool(
    shared: Arc<ServerShared>,
    store: &Mutex<Store>,
    canonical_name: &str,
    args: &Value,
    host_allowlist: Vec<String>,
    bg_sampler: Option<Arc<dyn watch::WatchBackgroundSampler>>,
) -> Result<(String, String, String), String> {
    let cfg = shared.config_snapshot();
    let auth = CallerAuthContext::for_mcp(&cfg, host_allowlist);
    let runtime = McpOpsRuntime { shared };
    execute_ops_tool_with_watch(store, &runtime, canonical_name, args, &auth, bg_sampler).await
}

// ── Tauri IPC commands for Global AI Ops Workbench, Topology & Canary Plans ──

#[tauri::command]
pub fn ops_engine_scope_get(state: State<'_, Mutex<Store>>) -> Result<AgentOpsScopeConfig, String> {
    let s = state.lock().map_err(|e| e.to_string())?;
    Ok(AgentOpsScopeConfig::load(&s))
}

#[tauri::command]
pub fn ops_engine_scope_save(
    state: State<'_, Mutex<Store>>,
    config: AgentOpsScopeConfig,
) -> Result<AgentOpsScopeConfig, String> {
    let s = state.lock().map_err(|e| e.to_string())?;
    config.save(&s)
}

#[tauri::command]
pub async fn ops_engine_inventory(
    state: State<'_, Mutex<Store>>,
    mgr: State<'_, SessionManager>,
    profiles: State<'_, crate::kube::aks::Profiles>,
    group: Option<String>,
    env: Option<String>,
) -> Result<triage::SystemInventoryReport, String> {
    let auth = {
        let s = state.lock().map_err(|e| e.to_string())?;
        CallerAuthContext::for_agent(&s)
    };
    let runtime = DesktopOpsRuntime {
        store: &state,
        mgr: &mgr,
        profiles: &profiles,
    };
    triage::collect_inventory(&state, &runtime, &auth, group.as_deref(), env.as_deref()).await
}

#[tauri::command]
pub async fn ops_engine_group_triage(
    state: State<'_, Mutex<Store>>,
    mgr: State<'_, SessionManager>,
    profiles: State<'_, crate::kube::aks::Profiles>,
    group: Option<String>,
    env: Option<String>,
    host_ids: Option<Vec<i64>>,
    timeout_secs: Option<u64>,
) -> Result<triage::GroupTriageReport, String> {
    let auth = {
        let s = state.lock().map_err(|e| e.to_string())?;
        CallerAuthContext::for_agent(&s)
    };
    let runtime = DesktopOpsRuntime {
        store: &state,
        mgr: &mgr,
        profiles: &profiles,
    };
    let filter = HostTargetFilter {
        group,
        host_ids: host_ids.unwrap_or_default(),
        host_aliases: vec![],
        env,
        max_hosts: 20,
    };
    triage::run_group_triage(
        &state,
        &runtime,
        &auth,
        &filter,
        timeout_secs.unwrap_or(20),
        CancellationToken::new(),
    )
    .await
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn ops_engine_compare(
    state: State<'_, Mutex<Store>>,
    mgr: State<'_, SessionManager>,
    profiles: State<'_, crate::kube::aks::Profiles>,
    group: Option<String>,
    host_ids: Option<Vec<i64>>,
    host_aliases: Option<Vec<String>>,
    command: Option<String>,
    timeout_secs: Option<u64>,
) -> Result<compare::CompareReport, String> {
    let auth = {
        let s = state.lock().map_err(|e| e.to_string())?;
        CallerAuthContext::for_agent(&s)
    };
    let runtime = DesktopOpsRuntime {
        store: &state,
        mgr: &mgr,
        profiles: &profiles,
    };
    let filter = HostTargetFilter {
        group,
        host_ids: host_ids.unwrap_or_default(),
        host_aliases: host_aliases.unwrap_or_default(),
        env: None,
        max_hosts: 10,
    };
    compare::run_compare(
        &state,
        &runtime,
        &auth,
        &filter,
        command.as_deref(),
        timeout_secs.unwrap_or(20),
        CancellationToken::new(),
    )
    .await
}

#[tauri::command]
pub async fn ops_engine_system_triage(
    state: State<'_, Mutex<Store>>,
    mgr: State<'_, SessionManager>,
    profiles: State<'_, crate::kube::aks::Profiles>,
    req: SystemTriageRequest,
) -> Result<system_triage::SystemTriageReport, String> {
    let auth = {
        let s = state.lock().map_err(|e| e.to_string())?;
        CallerAuthContext::for_agent(&s)
    };
    let runtime = DesktopOpsRuntime {
        store: &state,
        mgr: &mgr,
        profiles: &profiles,
    };
    system_triage::run_system_triage(&state, &runtime, &auth, &req, CancellationToken::new()).await
}

#[tauri::command]
pub fn ops_engine_incidents_list(
    state: State<'_, Mutex<Store>>,
    query: Option<String>,
    limit: Option<usize>,
) -> Result<Vec<IncidentSnapshotSummary>, String> {
    let s = state.lock().map_err(|e| e.to_string())?;
    system_triage::list_incident_snapshots(&s, query.as_deref(), limit.unwrap_or(20))
}

#[tauri::command(async)]
pub fn ops_engine_incident_get(
    state: State<'_, Mutex<Store>>,
    id: String,
) -> Result<IncidentSnapshotSummary, String> {
    let s = state.lock().map_err(|e| e.to_string())?;
    system_triage::get_incident_snapshot(&s, &id)
}

#[tauri::command]
pub async fn ops_topology_list(
    state: State<'_, Mutex<Store>>,
    mgr: State<'_, SessionManager>,
    profiles: State<'_, crate::kube::aks::Profiles>,
    include_discovered: Option<bool>,
) -> Result<topology::TopologyQueryReport, String> {
    let auth = {
        let s = state.lock().map_err(|e| e.to_string())?;
        CallerAuthContext::for_agent(&s)
    };
    let runtime = DesktopOpsRuntime {
        store: &state,
        mgr: &mgr,
        profiles: &profiles,
    };
    topology::query_service_topology(
        &state,
        &runtime,
        &auth,
        None,
        None,
        include_discovered.unwrap_or(true),
    )
    .await
}

#[tauri::command]
pub fn ops_topology_save(
    state: State<'_, Mutex<Store>>,
    input: ServiceTopologyInput,
) -> Result<ServiceTopology, String> {
    let s = state.lock().map_err(|e| e.to_string())?;
    topology::save_topology(&s, &input)
}

#[tauri::command]
pub fn ops_topology_delete(state: State<'_, Mutex<Store>>, id: String) -> Result<bool, String> {
    let s = state.lock().map_err(|e| e.to_string())?;
    topology::delete_topology(&s, &id)
}

#[tauri::command]
pub fn ops_topology_confirm_edge(
    state: State<'_, Mutex<Store>>,
    edge_id: String,
    confirmed: bool,
) -> Result<bool, String> {
    let s = state.lock().map_err(|e| e.to_string())?;
    topology::confirm_topology_edge(&s, &edge_id, confirmed)
}

#[tauri::command]
pub fn ops_change_plan_list(
    state: State<'_, Mutex<Store>>,
    limit: Option<usize>,
) -> Result<Vec<ChangePlan>, String> {
    let s = state.lock().map_err(|e| e.to_string())?;
    change_plan::list_plans(&s, limit.unwrap_or(20))
}

#[tauri::command]
pub fn ops_change_plan_create(
    state: State<'_, Mutex<Store>>,
    input: CreateChangePlanInput,
) -> Result<ChangePlan, String> {
    let s = state.lock().map_err(|e| e.to_string())?;
    let auth = CallerAuthContext::for_agent(&s);
    change_plan::create_change_plan(&s, &auth, &input)
}

#[tauri::command]
pub async fn ops_change_plan_run_step(
    state: State<'_, Mutex<Store>>,
    mgr: State<'_, SessionManager>,
    profiles: State<'_, crate::kube::aks::Profiles>,
    plan_id: String,
    action: String,
    confirmation: String,
    verify_specs: Option<Vec<BusinessVerifySpec>>,
) -> Result<ChangePlan, String> {
    let runtime = DesktopOpsRuntime {
        store: &state,
        mgr: &mgr,
        profiles: &profiles,
    };
    change_plan::run_approved_plan_step(
        &state,
        &mgr,
        &runtime,
        &plan_id,
        &action,
        &confirmation,
        verify_specs,
    )
    .await
}

#[tauri::command]
pub async fn ops_engine_trace_diagnose(
    state: State<'_, Mutex<Store>>,
    mgr: State<'_, SessionManager>,
    profiles: State<'_, crate::kube::aks::Profiles>,
    req: trace_diagnose::TraceDiagnoseRequest,
) -> Result<trace_diagnose::TraceDiagnoseReport, String> {
    let auth = {
        let s = state.lock().map_err(|e| e.to_string())?;
        CallerAuthContext::for_agent(&s)
    };
    let runtime = DesktopOpsRuntime {
        store: &state,
        mgr: &mgr,
        profiles: &profiles,
    };
    trace_diagnose::run_trace_diagnose(&state, &runtime, &auth, &req).await
}

#[tauri::command]
pub async fn ops_engine_business_cost(
    state: State<'_, Mutex<Store>>,
    mgr: State<'_, SessionManager>,
    profiles: State<'_, crate::kube::aks::Profiles>,
    req: business_cost::BusinessCostRequest,
) -> Result<business_cost::BusinessCostReport, String> {
    let auth = {
        let s = state.lock().map_err(|e| e.to_string())?;
        CallerAuthContext::for_agent(&s)
    };
    let runtime = DesktopOpsRuntime {
        store: &state,
        mgr: &mgr,
        profiles: &profiles,
    };
    business_cost::run_business_cost_analysis(&state, &runtime, &auth, &req).await
}

#[tauri::command]
pub fn ops_investigation_list(
    state: State<'_, Mutex<Store>>,
    limit: Option<usize>,
) -> Result<Vec<investigations::InvestigationRecord>, String> {
    let s = state.lock().map_err(|e| e.to_string())?;
    investigations::list_investigations(&s, limit.unwrap_or(30))
}

#[tauri::command]
pub fn ops_investigation_save(
    state: State<'_, Mutex<Store>>,
    input: investigations::InvestigationInput,
) -> Result<investigations::InvestigationRecord, String> {
    let s = state.lock().map_err(|e| e.to_string())?;
    investigations::save_investigation(&s, &input)
}

#[tauri::command]
pub fn ops_investigation_delete(
    state: State<'_, Mutex<Store>>,
    id: String,
) -> Result<bool, String> {
    let s = state.lock().map_err(|e| e.to_string())?;
    investigations::delete_investigation(&s, &id)
}

#[tauri::command]
pub fn ops_investigation_handoff(
    state: State<'_, Mutex<Store>>,
    id: String,
) -> Result<investigations::InvestigationHandoffPreview, String> {
    let s = state.lock().map_err(|e| e.to_string())?;
    investigations::build_investigation_handoff(&s, &id)
}
