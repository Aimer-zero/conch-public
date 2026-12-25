//! Strictly read-only MCP troubleshooting tools backed by Conch's existing
//! session manager, policy whitelist, structured tool renderer, and redactor.

mod docker;
mod exec;
mod kube;
mod ops_bridge;
mod session;

use super::{proposals, McpConfig, McpHostInfo, McpSessionInfo, ServerShared};
use crate::{agent_policy, redact::redact_sensitive};
use serde_json::{json, Value};
use std::{
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, Instant},
};

pub(crate) const MAX_OUTPUT_BYTES: usize = 32 * 1024;
pub(super) const MAX_SFTP_BYTES: usize = 64 * 1024;
pub(super) const DEFAULT_SFTP_BYTES: usize = 16 * 1024;

pub(crate) struct ToolOutcome {
    pub text: String,
    pub is_error: bool,
}

pub(crate) fn next_exec_id(tool: &str) -> String {
    static SEQ: AtomicU64 = AtomicU64::new(1);
    format!("mcp-{tool}-{}", SEQ.fetch_add(1, Ordering::Relaxed))
}

pub(crate) fn redact_and_cap(raw: &str, max_bytes: usize) -> String {
    redacted_excerpt(raw, max_bytes).0
}

pub(crate) fn redacted_excerpt(raw: &str, max_bytes: usize) -> (String, bool) {
    let cleaned = redact_sensitive(raw);
    if cleaned.len() <= max_bytes {
        return (cleaned, false);
    }
    let marker = "\n[conch-mcp: output truncated]\n";
    if max_bytes <= marker.len() {
        return (marker[..max_bytes].to_string(), true);
    }
    let room = max_bytes - marker.len();
    let head = cleaned.floor_char_boundary(room / 2);
    let tail = cleaned.ceil_char_boundary(cleaned.len() - room.div_ceil(2));
    (format!("{}{marker}{}", &cleaned[..head], &cleaned[tail..]), true)
}

pub(crate) fn validate_readonly_sftp_path(path: &str) -> Result<String, String> {
    let clean = path.trim();
    if clean.is_empty()
        || !clean.starts_with('/')
        || clean.len() > 4096
        || clean.chars().any(char::is_control)
    {
        return Err("仅支持读取远端绝对路径文件（不能包含控制字符）。".into());
    }
    if clean.split('/').any(|seg| seg == "..") {
        return Err("路径不能包含上级目录跳转（..）。".into());
    }
    if agent_policy::is_sensitive_path(clean) {
        return Err("路径涉及敏感凭据或密钥文件，MCP 只读服务已拒绝读取。".into());
    }
    Ok(clean.to_string())
}

/// Reject `kubectl`/`oc`/`k3s`/`microk8s` invocations on a local session that override
/// `--context`, `--kubeconfig`, or `--server` (`-s`), preventing bypass of MCP cluster env scopes.
pub(crate) fn has_local_kube_override_flag(command: &str) -> bool {
    let Some(statements) = agent_policy::split_safe_readonly_chains(command) else {
        return false;
    };
    for stmt in statements {
        let Some(segments) = agent_policy::split_safe_readonly_pipes(&stmt) else {
            continue;
        };
        for seg in segments {
            let Some(argv) = agent_policy::readonly_words(&seg) else {
                continue;
            };
            let Some(head) = argv.first() else {
                continue;
            };
            let bin = head
                .rsplit(['/', '\\'])
                .next()
                .unwrap_or(head)
                .to_ascii_lowercase();
            if !matches!(bin.as_str(), "kubectl" | "oc" | "k3s" | "microk8s") {
                continue;
            }
            for arg in &argv[1..] {
                let lower = arg.to_ascii_lowercase();
                if matches!(
                    lower.as_str(),
                    "--context" | "--kubeconfig" | "--server" | "-s"
                ) || lower.starts_with("--context=")
                    || lower.starts_with("--kubeconfig=")
                    || lower.starts_with("--server=")
                    || lower.starts_with("-s=")
                    || (lower.starts_with("-s") && !lower.starts_with("--") && lower.contains("://"))
                {
                    return true;
                }
            }
        }
    }
    false
}

pub fn tool_definitions(allow_proposals: bool) -> Vec<Value> {
    let cfg = McpConfig {
        allow_proposals,
        ..McpConfig::default()
    };
    tool_definitions_for_config(&cfg)
}

pub fn tool_definitions_for_config(cfg: &McpConfig) -> Vec<Value> {
    let mut defs = vec![
        json!({
            "name": "conch_list_sessions",
            "description": "列出当前已在 Conch 中打开的桌面终端会话或无窗口按需 SSH 目标（不含任何凭据）。每个会话返回当前连接状态（connected/disconnected/unverified）、是否已验证、最后成功通信时间、最近失败原因，以及连接来源（desktop_terminal 桌面已打开终端 / on_demand_ssh 执行命令时按需建立）。传入 probe=true 可并发探测活性以发现 VPN 断网或半开连接。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "probe": { "type": "boolean", "description": "可选：是否主动并发探测 SSH 会话活性（默认 false；排查断网/重连失败时传 true）" },
                    "sids": { "type": "array", "items": { "type": "string" }, "description": "可选：仅过滤或主动探测指定会话 ID 列表" }
                },
                "additionalProperties": false
            }
        }),
        json!({
            "name": "conch_exec_readonly",
            "description": "在指定已连接会话上执行只读排查命令（经 Conch 后端只读白名单与敏感路径阻断检查，写命令与 .env/密钥读取会被直接拒绝，输出自动脱敏）。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "sid": { "type": "string", "description": "conch_list_sessions 返回的会话 ID" },
                    "command": { "type": "string", "description": "单条只读命令或安全只读管道（如 df -h、ps aux | grep nginx、tail -n 100 /var/log/nginx/error.log）" },
                    "timeout_secs": { "type": "integer", "minimum": 1, "maximum": 25, "description": "可选超时秒数（默认 15，最大 25）" }
                },
                "required": ["sid", "command"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "conch_host_metrics",
            "description": "采集指定已连接会话主机的实时 CPU、内存、磁盘、系统负载、运行时间与网卡吞吐（只读探针）。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "sid": { "type": "string", "description": "conch_list_sessions 返回的会话 ID" }
                },
                "required": ["sid"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "conch_docker_query",
            "description": "在单个或多个指定会话上执行结构化只读 Docker / Compose 查询（ps/inspect/logs/stats/images/top/compose_ls/compose_ps/compose_logs）；inspect 自动隐藏环境变量，不支持 sudo 与变更。logs/compose_logs 支持服务端时间窗（since/until）与包含词（include）/排除词（exclude）先筛选再截取，返回匹配数、首末匹配时间与截断标记。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "sid": { "type": "string", "description": "单机目标会话 ID（与 sids 二选一）" },
                    "sids": { "type": "array", "items": { "type": "string" }, "minItems": 1, "maxItems": 10, "description": "可选：多机并发查询的会话 ID 列表（如同时查 148、149 节点日志）" },
                    "verb": { "type": "string", "enum": ["ps", "inspect", "logs", "stats", "images", "top", "compose_ls", "compose_ps", "compose_logs"] },
                    "target": { "type": "string", "description": "容器名或 ID（inspect/logs/top）" },
                    "all": { "type": "boolean", "description": "仅 ps：包含已停止容器" },
                    "project": { "type": "string", "description": "Compose 项目名（compose_ps/compose_logs）" },
                    "service": { "type": "string", "description": "Compose 服务名（compose_logs，可选）" },
                    "tail": { "type": "integer", "minimum": 1, "maximum": 2000, "description": "筛选后返回的最大日志行数，默认 200" },
                    "since": { "type": "string", "description": "起始时间：支持相对时长（10m、2h）、当天时刻（14:40、14:40:00）或 ISO/RFC3339 时间戳" },
                    "until": { "type": "string", "description": "结束时间（同 since 格式）" },
                    "include": { "description": "包含词（字符串或字符串数组，服务端先筛选再截取）", "oneOf": [{ "type": "string" }, { "type": "array", "items": { "type": "string" } }] },
                    "exclude": { "description": "排除词（字符串或字符串数组，命中任意排除词即在服务端过滤）", "oneOf": [{ "type": "string" }, { "type": "array", "items": { "type": "string" } }] },
                    "include_mode": { "type": "string", "enum": ["all", "any"], "description": "多个包含词的匹配逻辑：all（默认，全部包含）或 any（包含任意）" },
                    "case_insensitive": { "type": "boolean", "description": "是否忽略大小写（默认 false）" },
                    "scan_limit": { "type": "integer", "minimum": 100, "maximum": 100000, "description": "未传 since 时服务端最大扫描原始日志行数（默认 50000）" },
                    "sudo": { "type": "boolean", "description": "可选：在「完全访问」模式下使用 sudo -n 执行（只读/数据读写模式禁止）" }
                },
                "required": ["verb"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "conch_kube_contexts",
            "description": "列出 Conch 已发现与接入的本机 Kubernetes 上下文名称、集群与默认命名空间（不含凭据或文件路径）。",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }
        }),
        json!({
            "name": "conch_kube_query",
            "description": "执行结构化只读 Kubernetes（含 k3s）查询（get/describe/logs/events/top_pods/top_nodes/rollout_status/rollout_history/api_resources/version/contexts/can_i）；禁止读取 Secret 内容；支持 context 与 connectionId（同名集群精确区分），结果开头始终回显当前集群与命名空间。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "sid": { "type": "string", "description": "可选：在指定远端 SSH 会话执行；省略则直接在本机执行" },
                    "runtime": { "type": "string", "enum": ["kubectl", "k3s"] },
                    "context": { "type": "string", "description": "Kubernetes 集群 context 名称" },
                    "connectionId": { "type": "string", "description": "来自 conch_kube_contexts 的连接标识（与 conch_helm_query / conch_kube_open_view 统一，同名集群必传）" },
                    "connection_id": { "type": "string", "description": "connectionId 的别名" },
                    "namespace": { "type": "string" },
                    "all_namespaces": { "type": "boolean" },
                    "verb": { "type": "string", "enum": ["get", "describe", "logs", "events", "top_pods", "top_nodes", "rollout_status", "rollout_history", "api_resources", "version", "contexts", "can_i"] },
                    "resource": { "type": "string" },
                    "name": { "type": "string" },
                    "selector": { "type": "string" },
                    "output": { "type": "string", "enum": ["wide", "yaml", "json", "name"] },
                    "container": { "type": "string" },
                    "tail": { "type": "integer", "minimum": 1, "maximum": 2000 },
                    "since": { "type": "string" },
                    "previous": { "type": "boolean" },
                    "sudo": { "type": "boolean", "description": "可选：仅 k3s 且在「完全访问」模式下使用 sudo -n 执行" }
                },
                "required": ["verb"],
                "additionalProperties": false
            }
        }),
        super::helm::schema(),
        json!({
            "name": "conch_sftp_read_head",
            "description": "通过已验证的 SSH SFTP 通道只读查看远端普通文本配置文件或日志尾部（不经过远端 Shell、不跟随符号链接、拒绝 .env/私钥等敏感文件，返回前自动脱敏）。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "sid": { "type": "string", "description": "已连接的 SSH 会话 ID" },
                    "path": { "type": "string", "description": "远端绝对文件路径（如 /etc/nginx/nginx.conf）" },
                    "max_bytes": { "type": "integer", "minimum": 256, "maximum": 65536, "description": "最大读取字节数（默认 16384，上限 65536）" },
                    "tail_lines": { "type": "integer", "minimum": 1, "maximum": 500, "description": "可选：仅返回文件末尾 N 行" }
                },
                "required": ["sid", "path"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "conch_list_hosts",
            "description": "列出当前 MCP 环境与主机白名单内已授权的 SSH 主机（不含任何密码或密钥）。在无窗口独立模式（conch mcp-serve）或需要按需直连离线主机提交长任务时使用。",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }
        }),
        json!({
            "name": "conch_job_submit",
            "description": "提交异步长耗时诊断任务（最长支持 3600 秒，立即返回 jobId，不阻塞 30s 同步超时）。可指定已打开会话 sid 或已授权保存主机 host_id / host_alias（自动复用多级跳板、代理与已信任指纹按需建连），随后通过 conch_job_status 增量拉取脱敏输出或 conch_job_cancel 取消。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "sid": { "type": "string", "description": "目标会话 ID（如 ssh-1 / local / host:3），与 host_id / host_alias 三选一" },
                    "host_id": { "type": "integer", "description": "已授权保存主机 ID（桌面关闭或主机离线时按需建连）" },
                    "host_alias": { "type": "string", "description": "已授权保存主机别名（不区分大小写）" },
                    "command": { "type": "string", "description": "待执行的诊断命令（默认须符合只读白名单；无窗口模式显式启用 --allow-exec 时放开非只读诊断，仍强制敏感路径阻断、禁止规则与审计）" },
                    "label": { "type": "string", "description": "可选任务标签（如 nginx-trace）" },
                    "timeout_secs": { "type": "integer", "minimum": 5, "maximum": 3600, "description": "任务超时秒数（默认 300，最长 3600）" },
                    "max_output_bytes": { "type": "integer", "minimum": 4096, "maximum": 262144, "description": "输出缓存上限字节（默认 131072，上限 262144）；溢出后各保留一半开头和最新输出" }
                },
                "required": ["command"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "conch_job_status",
            "description": "查询异步任务的实时状态（running/completed/failed/cancelled/timed_out）、退出码与增量/尾部输出（输出自动脱敏）。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "job_id": { "type": "string", "description": "conch_job_submit 返回的 jobId" },
                    "offset": { "type": "integer", "minimum": 0, "description": "可选：增量读取起始字节游标（默认 0，可用上次返回的 nextOffset 续读；游标落入已淘汰区时，从 tailStartOffset 恢复）" },
                    "limit": { "type": "integer", "minimum": 256, "maximum": 65536, "description": "本次最大返回字节数（默认 16384，上限 65536）" },
                    "tail_lines": { "type": "integer", "minimum": 1, "maximum": 1000, "description": "可选：读取最新保留的末尾 N 行，任务超出缓存后继续更新（忽略 offset/limit）" }
                },
                "required": ["job_id"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "conch_job_cancel",
            "description": "立即取消正在运行中的异步任务（终止远端 SSH exec 通道或本机进程组并写入审计日志）。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "job_id": { "type": "string", "description": "待取消的任务 jobId" }
                },
                "required": ["job_id"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "conch_job_list",
            "description": "列出当前活跃与最近的异步任务（最多保留最近 64 条）。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "status": { "type": "string", "enum": ["running", "completed", "failed", "cancelled", "timed_out"], "description": "可选：按任务状态筛选" }
                },
                "additionalProperties": false
            }
        }),
    ];
    if cfg.allows_full_access() {
        defs.push(json!({
            "name": "conch_exec",
            "description": "在指定已授权会话上执行完整 Shell 命令（支持变更命令、sudo、容器/服务运维等；仍强制环境与主机白名单、敏感凭据路径阻断、用户自定义禁止规则、脱敏与本地审计）。仅在 Conch MCP 权限设为「完全访问 (full)」时可用。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "sid": { "type": "string", "description": "conch_list_sessions 返回的会话 ID、主机别名或 host:<id>" },
                    "command": { "type": "string", "description": "待执行的 Shell 命令" },
                    "timeout_secs": { "type": "integer", "minimum": 1, "maximum": 25, "description": "可选超时秒数（默认 15，最大 25；更长命令请改用 conch_job_submit）" }
                },
                "required": ["sid", "command"],
                "additionalProperties": false
            }
        }));
    }
    defs.extend(super::assist::definitions());
    defs.extend(super::db::definitions_for_config(cfg));
    defs.extend(super::prom::definitions());
    defs.extend(super::kube_ops::definitions());
    defs.extend(super::ui_bridge::definitions());
    defs.extend(crate::infra_mcp::mcp_tool_definitions());
    defs.extend(crate::ops_engine::mcp_tool_definitions());
    if cfg.allow_proposals {
        defs.extend(proposals::proposal_tool_definitions());
    }
    // Stable discovery order: surface the three existing, high-level diagnostic tools
    // first without removing or renaming any of the more granular tools.
    defs.sort_by_key(|def| match def.get("name").and_then(Value::as_str) {
        Some("conch_inventory") => 0,
        Some("conch_system_triage") => 1,
        Some("conch_trace_diagnose") => 2,
        _ => 3,
    });
    defs
}

pub(crate) fn str_arg<'a>(args: &'a Value, key: &str) -> Result<&'a str, String> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("缺少必需参数 {key}"))
}

pub(super) fn session_matches_query(s: &McpSessionInfo, trimmed: &str) -> bool {
    if s.sid.eq_ignore_ascii_case(trimmed) {
        return true;
    }
    if s.kind == "ssh" {
        let alias_prefix = s.label.split(" (").next().unwrap_or(&s.label).trim();
        if alias_prefix.eq_ignore_ascii_case(trimmed) || s.label.eq_ignore_ascii_case(trimmed) {
            return true;
        }
        // Also allow matching the saved host address inside `alias (user@host:port)`.
        if let Some(after_at) = s.label.rsplit_once('@').map(|(_, r)| r) {
            let host_only = after_at
                .trim_end_matches(')')
                .rsplit_once(':')
                .map(|(h, _)| h)
                .unwrap_or(after_at.trim_end_matches(')'));
            if !host_only.is_empty() && host_only.eq_ignore_ascii_case(trimmed) {
                return true;
            }
        }
    }
    false
}

pub(crate) fn check_session_scope(
    shared: &ServerShared,
    sid: &str,
) -> Result<McpSessionInfo, String> {
    let cfg = shared.config_snapshot();
    let sessions = shared.backend.list_sessions()?;
    let trimmed = sid.trim();
    let exact = sessions.iter().find(|s| s.sid == trimmed).cloned();
    let session = match exact {
        Some(found) => found,
        None => {
            // If caller passes `host:<id>`, reuse an active SSH tab for that host_id when open,
            // otherwise fall back to authorized saved hosts so GUI MCP matches headless parity.
            if let Some(target_host_id) = trimmed
                .strip_prefix("host:")
                .and_then(|raw| raw.trim().parse::<i64>().ok())
            {
                if let Some(active) = sessions
                    .iter()
                    .filter(|s| {
                        s.kind == "ssh"
                            && s.host_id == target_host_id
                            && s.status != "disconnected"
                            && !s.config_stale
                    })
                    .max_by_key(|s| s.health_rank())
                    .cloned()
                {
                    active
                } else if let Some(host) = shared
                    .backend
                    .list_authorized_hosts(&cfg)
                    .unwrap_or_default()
                    .into_iter()
                    .find(|h| h.id == target_host_id)
                {
                    McpSessionInfo {
                        sid: format!("host:{}", host.id),
                        kind: "ssh".into(),
                        host_id: host.id,
                        label: format!("{} ({}@{}:{})", host.alias, host.username, host.host, host.port),
                        username: host.username,
                        host: host.host,
                        port: host.port,
                        exec_mode: "ssh_exec".into(),
                        shell_prompt_user: None,
                        config_stale: false,
                        persistent: false,
                        env: host.env,
                        status: "unverified".into(),
                        status_label: "未验证".into(),
                        verified: false,
                        has_session: false,
                        can_execute: None,
                        execution_status: "unverified".into(),
                        execution_blocker: None,
                        connection_mode: "on_demand_ssh".into(),
                        last_ok_at: None,
                        last_error: None,
                        last_error_at: None,
                    }
                } else {
                    return Err(format!(
                        "未找到已授权的主机会话 {trimmed}（可能不存在或所属环境不在 MCP 白名单内）。"
                    ));
                }
            } else {
                let mut fuzzy: Vec<McpSessionInfo> = sessions
                    .into_iter()
                    .filter(|s| !s.config_stale && session_matches_query(s, trimmed))
                    .collect();
                let same_physical_host = fuzzy.len() > 1
                    && fuzzy[0].kind == "ssh"
                    && fuzzy[0].host_id > 0
                    && fuzzy
                        .iter()
                        .all(|s| s.kind == "ssh" && s.host_id == fuzzy[0].host_id);
                if fuzzy.len() == 1 {
                    fuzzy.remove(0)
                } else if same_physical_host {
                    // Multiple desktop tabs open to the exact same saved server (e.g., 1 dead + 1 live):
                    // pick the healthiest live tab deterministically instead of falsely erroring.
                    fuzzy
                        .into_iter()
                        .max_by_key(McpSessionInfo::health_rank)
                        .unwrap()
                } else if fuzzy.len() > 1 {
                    let candidates: Vec<String> = fuzzy
                        .iter()
                        .take(8)
                        .map(|s| format!("{}（{}）", s.sid, s.label))
                        .collect();
                    return Err(format!(
                        "存在 {} 个同名会话匹配「{trimmed}」，请改用精确 sid 指定目标：{}",
                        fuzzy.len(),
                        candidates.join("、")
                    ));
                } else {
                    // Fallback to authorized saved hosts by alias or host address (e.g. GUI MCP without open tab).
                    let saved: Vec<McpHostInfo> = shared
                        .backend
                        .list_authorized_hosts(&cfg)
                        .unwrap_or_default()
                        .into_iter()
                        .filter(|h| {
                            h.alias.eq_ignore_ascii_case(trimmed)
                                || h.host.eq_ignore_ascii_case(trimmed)
                        })
                        .collect();
                    if saved.len() == 1 {
                        let host = &saved[0];
                        McpSessionInfo {
                            sid: format!("host:{}", host.id),
                            kind: "ssh".into(),
                            host_id: host.id,
                            label: format!(
                                "{} ({}@{}:{})",
                                host.alias, host.username, host.host, host.port
                            ),
                            username: host.username.clone(),
                            host: host.host.clone(),
                            port: host.port,
                            exec_mode: "ssh_exec".into(),
                            shell_prompt_user: None,
                            config_stale: false,
                            persistent: false,
                            env: host.env.clone(),
                            status: "unverified".into(),
                            status_label: "未验证".into(),
                            verified: false,
                            has_session: false,
                            can_execute: None,
                            execution_status: "unverified".into(),
                            execution_blocker: None,
                            connection_mode: "on_demand_ssh".into(),
                            last_ok_at: None,
                            last_error: None,
                            last_error_at: None,
                        }
                    } else if saved.len() > 1 {
                        let candidates: Vec<String> = saved
                            .iter()
                            .take(8)
                            .map(|h| {
                                format!(
                                    "host:{}（{} {}@{}:{}）",
                                    h.id, h.alias, h.username, h.host, h.port
                                )
                            })
                            .collect();
                        return Err(format!(
                            "存在 {} 台同名主机匹配「{trimmed}」，请改用精确 host:<id> 或 IP 指定目标：{}",
                            saved.len(),
                            candidates.join("、")
                        ));
                    } else {
                        return Err("会话不存在或已结束。".to_string());
                    }
                }
            }
        }
    };
    if !cfg.is_session_allowed(&session) {
        if session.kind == "local" {
            return Err("当前 MCP 作用域策略已禁止访问本机终端会话。".into());
        }
        return Err(format!(
            "目标会话「{}」所属环境（{}）不在 MCP 允许白名单内，已拒绝访问。",
            session.label,
            McpConfig::normalize_scope_env(&session.env).to_uppercase()
        ));
    }
    Ok(session)
}

pub(crate) async fn check_kube_context_scope(
    shared: &ServerShared,
    context_arg: Option<&str>,
) -> Result<(String, String), String> {
    let cfg = shared.config_snapshot();
    let contexts = shared.backend.kube_contexts().await;
    if let Some(ctx) = context_arg {
        let env = match contexts.iter().find(|c| c.name == ctx) {
            Some(found) => found.env.clone(),
            None => shared.backend.kube_context_env(ctx).await,
        };
        if !cfg.is_env_allowed(&env) {
            return Err(format!(
                "目标集群上下文「{ctx}」所属环境（{}）不在 MCP 允许白名单内，已拒绝访问。",
                McpConfig::normalize_scope_env(&env).to_uppercase()
            ));
        }
        return Ok((ctx.to_string(), env));
    }
    if let Some(disallowed) = contexts.iter().find(|c| !cfg.is_env_allowed(&c.env)) {
        return Err(format!(
            "当前存在不在 MCP 允许白名单内的集群（如「{}」/ {}），请显式指定允许范围内的 context。",
            disallowed.name,
            McpConfig::normalize_scope_env(&disallowed.env).to_uppercase()
        ));
    }
    if let Some(first) = contexts.first() {
        return Ok((first.name.clone(), first.env.clone()));
    }
    if !cfg.is_env_allowed("") {
        return Err("当前 MCP 作用域策略未开放未标记环境，请指定允许范围内的 context。".into());
    }
    Ok(("default".into(), String::new()))
}

pub(crate) async fn run_local_argv(
    argv: &[String],
    timeout_secs: u64,
    kubeconfig: Option<&std::ffi::OsStr>,
) -> Result<(String, Option<i32>), String> {
    let (program, rest) = argv.split_first().ok_or("命令为空")?;
    let mut cmd = tokio::process::Command::new(program);
    cmd.args(rest)
        .kill_on_drop(true)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    #[cfg(unix)]
    cmd.process_group(0);
    #[cfg(target_os = "macos")]
    if let Ok(path) = crate::kube::cli_path() {
        cmd.env("PATH", path);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    if let Some(kc) = kubeconfig {
        cmd.env("KUBECONFIG", kc);
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("无法启动 {program}：{e}"))?;
    let child_pid = child.id();
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let waited = tokio::time::timeout(Duration::from_secs(timeout_secs), async {
        let (out_bytes, err_bytes) = tokio::join!(
            crate::scheduler::actions_local_kube::read_and_drain_capped(stdout, 128 * 1024),
            crate::scheduler::actions_local_kube::read_and_drain_capped(stderr, 32 * 1024)
        );
        let status = child.wait().await.map_err(|e| e.to_string())?;
        Ok::<_, String>((out_bytes, err_bytes, status.code()))
    })
    .await;
    let (out_bytes, err_bytes, code) = match waited {
        Ok(res) => res?,
        Err(_) => {
            #[cfg(unix)]
            if let Some(pid) = child_pid {
                crate::pty::kill_local_process_group(pid);
            }
            let _ = child.kill().await;
            let _ = child.wait().await;
            return Err("本机命令执行超时".to_string());
        }
    };
    let mut combined = String::from_utf8_lossy(&out_bytes).into_owned();
    if !err_bytes.is_empty() {
        if !combined.is_empty() && !combined.ends_with('\n') {
            combined.push('\n');
        }
        combined.push_str(&String::from_utf8_lossy(&err_bytes));
    }
    Ok((combined, code))
}

pub(crate) async fn call_tool(shared: &std::sync::Arc<ServerShared>, name: &str, args: &Value) -> ToolOutcome {
    if proposals::is_proposal_tool(name) {
        return proposals::call_proposal_tool(shared, name, args).await;
    }
    let started = Instant::now();
    let result = dispatch(shared, name, args).await;
    let elapsed = started.elapsed().as_millis() as u64;
    match result {
        Ok((target, audit_cmd, text)) => {
            shared
                .backend
                .record_audit(&audit_cmd, &format!("MCP 工具 {name}"), "mcp_allowed");
            shared.push_log(name, &target, true, elapsed, &audit_cmd);
            // Inner tool payloads are already bounded (32 KiB / 64 KiB SFTP); only redact here so JSON is never sliced mid-object.
            ToolOutcome {
                text: if super::assist::wants_window(name, args) { text } else { redact_sensitive(&text) },
                is_error: false,
            }
        }
        Err((target, audit_cmd, blocked, reason)) => {
            let action = if blocked { "mcp_blocked" } else { "mcp_error" };
            shared
                .backend
                .record_audit(&audit_cmd, &format!("MCP {name}: {reason}"), action);
            shared.push_log(name, &target, !blocked, elapsed, &reason);
            ToolOutcome {
                text: redact_and_cap(&reason, 4096),
                is_error: true,
            }
        }
    }
}

pub(super) type DispatchOk = (String, String, String);
pub(super) type DispatchErr = (String, String, bool, String);

async fn dispatch(
    shared: &std::sync::Arc<ServerShared>,
    name: &str,
    args: &Value,
) -> Result<DispatchOk, DispatchErr> {
    match name {
        n if super::db::is_db_tool(n) => super::db::dispatch(shared, n, args).await,
        n if super::prom::is_prom_tool(n) => super::prom::dispatch(shared, n, args).await,
        n if super::kube_ops::is_kube_ops_tool(n) => {
            super::kube_ops::dispatch(shared, n, args).await
        }
        n if crate::infra_mcp::is_infra_mcp_tool(n) => {
            crate::infra_mcp::dispatch_mcp_server_tool(shared, n, args).await
        }
        n if crate::ops_engine::is_ops_engine_tool(n) => {
            ops_bridge::dispatch_ops_engine_tool(shared, n, args).await
        }
        n if super::ui_bridge::is_ui_bridge_tool(n) => {
            super::ui_bridge::dispatch(shared, n, args).await
        }
        super::assist::LIST | super::assist::INSPECT | super::assist::CONTROL => {
            let target = args
                .get("target")
                .and_then(Value::as_str)
                .unwrap_or("remote-assist");
            let result =
                super::assist::dispatch(shared.backend.as_ref(), &shared.config_snapshot(), name, args)
                    .await;
            result
                .and_then(|text| {
                    if super::assist::wants_window(name, args) {
                        super::assist::content_blocks(name, args, &text)?;
                    }
                    Ok((target.into(), name.into(), text))
                })
                .map_err(|err| (target.into(), name.into(), true, err))
        }
        "conch_list_sessions" => session::list_sessions(shared, name, args).await,
        "conch_exec_readonly" => exec::exec_readonly(shared, name, args).await,
        "conch_exec" => exec::exec_or_propose(shared, name, args).await,
        "conch_host_metrics" => session::host_metrics(shared, name, args).await,
        "conch_docker_query" => docker::docker_query(shared, name, args).await,
        "conch_kube_contexts" => kube::kube_contexts(shared).await,
        "conch_kube_query" => kube::kube_query(shared, name, args).await,
        "conch_helm_query" => super::helm::query(shared, args).await,
        "conch_sftp_read_head" => session::sftp_read_head(shared, name, args).await,
        "conch_list_hosts" => session::list_hosts(shared, name).await,
        "conch_job_submit" => exec::job_submit(shared, name, args).await,
        "conch_job_status" => exec::job_status(shared, name, args),
        "conch_job_cancel" => exec::job_cancel(shared, name, args),
        "conch_job_list" => exec::job_list(shared, args),
        other => Err((
            "-".into(),
            other.into(),
            true,
            format!("未知工具：{other}"),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn readonly_discovery_prioritizes_diagnostics_and_preserves_data_sources() {
        let defs = tool_definitions_for_config(&McpConfig::default());
        let names: Vec<_> = defs.iter().filter_map(|d| d["name"].as_str()).collect();
        assert_eq!(
            &names[..3],
            &["conch_inventory", "conch_system_triage", "conch_trace_diagnose"]
        );
        for name in [
            "conch_db_connections",
            "conch_db_query",
            "conch_redis_query",
            "conch_mq_inspect",
        ] {
            assert_eq!(
                names.iter().filter(|n| **n == name).count(),
                1,
                "missing or duplicate {name}"
            );
        }
        for name in ["conch_exec", "conch_db_execute", "conch_redis_execute"] {
            assert!(!names.contains(&name), "read-only discovery exposed {name}");
        }
    }

    #[test]
    fn full_mode_preserves_existing_write_tool_discovery() {
        let cfg = McpConfig {
            access_level: "full".into(),
            ..McpConfig::default()
        };
        let defs = tool_definitions_for_config(&cfg);
        for name in ["conch_exec", "conch_db_execute", "conch_redis_execute"] {
            assert!(
                defs.iter().any(|d| d["name"].as_str() == Some(name)),
                "missing {name}"
            );
        }
    }
}
