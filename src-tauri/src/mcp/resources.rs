//! MCP 2.0 Resources (`resources/list`, `resources/read`) and SRE Prompts
//! (`prompts/list`, `prompts/get`) backed by Conch's env-filtered sessions,
//! Kubernetes inventory, scheduler anomalies, and saved `ops_playbooks`.

use super::{tools::redact_and_cap, ServerShared};
use crate::redact::redact_sensitive;
use serde_json::{json, Value};
use std::time::Instant;

const ANOMALY_LIMIT: usize = 20;
const ANOMALY_DETAIL_CAP: usize = 4096;

pub fn list_resources() -> Value {
    json!({
        "resources": [
            {
                "uri": "conch://sessions",
                "name": "Active Conch Sessions",
                "description": "当前符合 MCP 环境作用域白名单的已连接本地与 SSH 会话列表（不含凭据，已脱敏）",
                "mimeType": "application/json"
            },
            {
                "uri": "conch://kube/contexts",
                "name": "Trusted Kubernetes Contexts",
                "description": "当前符合 MCP 环境作用域白名单的本机 Kubernetes 上下文列表（不含凭据或路径，已脱敏）",
                "mimeType": "application/json"
            },
            {
                "uri": "conch://scheduler/anomalies",
                "name": "Recent Scheduler Anomalies",
                "description": "最近 20 条计划任务巡检异常与报错记录（status=anomaly/error，敏感信息已脱敏）",
                "mimeType": "application/json"
            },
            {
                "uri": "conch://databases",
                "name": "Authorized Databases & Redis",
                "description": "当前符合 MCP 环境与单库访问策略的 MySQL/PostgreSQL/SQLite/Redis 连接列表（不含密码）",
                "mimeType": "application/json"
            }
        ]
    })
}

pub(crate) async fn read_resource(shared: &ServerShared, uri: &str) -> Result<Value, (i32, String)> {
    let started = Instant::now();
    let clean = uri.trim();
    let cfg = shared.config_snapshot();
    match clean {
        "conch://sessions" => {
            let sessions = shared.backend.list_sessions().map_err(|e| {
                let elapsed = started.elapsed().as_millis() as u64;
                shared.backend.record_audit(clean, &format!("MCP resources/read: {e}"), "mcp_error");
                shared.push_log("resources/read", clean, false, elapsed, &e);
                (-32603, e)
            })?;
            let filtered: Vec<_> = sessions
                .into_iter()
                .filter(|s| cfg.is_session_allowed(s))
                .collect();
            let text = redact_sensitive(
                &serde_json::to_string_pretty(&json!({
                    "allowedEnvs": cfg.allowed_envs,
                    "allowLocalSession": cfg.allow_local_session,
                    "sessions": filtered,
                }))
                .unwrap_or_else(|_| "{}".into()),
            );
            let elapsed = started.elapsed().as_millis() as u64;
            shared.backend.record_audit(clean, "MCP resources/read", "mcp_resource_read");
            shared.push_log("resources/read", clean, true, elapsed, &format!("读取 {} 个会话", filtered.len()));
            Ok(json!({
                "contents": [{
                    "uri": clean,
                    "mimeType": "application/json",
                    "text": text,
                }]
            }))
        }
        "conch://kube/contexts" => {
            let contexts: Vec<_> = shared
                .backend
                .kube_contexts()
                .await
                .into_iter()
                .filter(|c| cfg.is_env_allowed(&c.env))
                .collect();
            let text = redact_sensitive(
                &serde_json::to_string_pretty(&json!({
                    "allowedEnvs": cfg.allowed_envs,
                    "contexts": contexts,
                }))
                .unwrap_or_else(|_| "{}".into()),
            );
            let elapsed = started.elapsed().as_millis() as u64;
            shared.backend.record_audit(clean, "MCP resources/read", "mcp_resource_read");
            shared.push_log("resources/read", clean, true, elapsed, &format!("读取 {} 个 K8s 上下文", contexts.len()));
            Ok(json!({
                "contents": [{
                    "uri": clean,
                    "mimeType": "application/json",
                    "text": text,
                }]
            }))
        }
        "conch://databases" => {
            let conns = shared.backend.list_db_connections(&cfg).map_err(|e| {
                let elapsed = started.elapsed().as_millis() as u64;
                shared.backend.record_audit(clean, &format!("MCP resources/read: {e}"), "mcp_error");
                shared.push_log("resources/read", clean, false, elapsed, &e);
                (-32603, e)
            })?;
            let text = redact_sensitive(
                &serde_json::to_string_pretty(&json!({
                    "allowedEnvs": cfg.allowed_envs,
                    "allowLocalSession": cfg.allow_local_session,
                    "connections": conns,
                }))
                .unwrap_or_else(|_| "{}".into()),
            );
            let elapsed = started.elapsed().as_millis() as u64;
            shared.backend.record_audit(clean, "MCP resources/read", "mcp_resource_read");
            shared.push_log("resources/read", clean, true, elapsed, &format!("读取 {} 个数据库连接", conns.len()));
            Ok(json!({
                "contents": [{
                    "uri": clean,
                    "mimeType": "application/json",
                    "text": text,
                }]
            }))
        }
        "conch://scheduler/anomalies" => {
            let rows = shared
                .backend
                .list_scheduler_anomalies(ANOMALY_LIMIT, &cfg)
                .await
                .map_err(|e| {
                    let elapsed = started.elapsed().as_millis() as u64;
                    shared.backend.record_audit(clean, &format!("MCP resources/read: {e}"), "mcp_error");
                    shared.push_log("resources/read", clean, false, elapsed, &e);
                    (-32603, e)
                })?;
            let sanitized: Vec<Value> = rows
                .into_iter()
                .map(|r| {
                    json!({
                        "id": r.id,
                        "jobId": r.job_id,
                        "jobName": redact_sensitive(&r.job_name),
                        "triggerKind": r.trigger_kind,
                        "status": r.status,
                        "summary": redact_sensitive(&r.summary),
                        "detail": redact_and_cap(&r.detail_json, ANOMALY_DETAIL_CAP),
                        "aiSummaryText": r.ai_summary_text.as_deref().map(redact_sensitive),
                        "startedAt": r.started_at,
                        "finishedAt": r.finished_at,
                    })
                })
                .collect();
            let text = redact_sensitive(
                &serde_json::to_string_pretty(&json!({
                    "count": sanitized.len(),
                    "anomalies": sanitized,
                }))
                .unwrap_or_else(|_| "{}".into()),
            );
            let elapsed = started.elapsed().as_millis() as u64;
            shared.backend.record_audit(clean, "MCP resources/read", "mcp_resource_read");
            shared.push_log("resources/read", clean, true, elapsed, &format!("读取 {} 条巡检异常", sanitized.len()));
            Ok(json!({
                "contents": [{
                    "uri": clean,
                    "mimeType": "application/json",
                    "text": text,
                }]
            }))
        }
        other => {
            let elapsed = started.elapsed().as_millis() as u64;
            let msg = format!("Resource not found: {other}");
            shared.backend.record_audit(other, &format!("MCP resources/read: {msg}"), "mcp_blocked");
            shared.push_log("resources/read", other, false, elapsed, &msg);
            Err((-32002, msg))
        }
    }
}

pub(crate) fn list_prompts(shared: &ServerShared) -> Value {
    let mut prompts = vec![
        json!({
            "name": "diagnose_host",
            "description": "系统化排查指定主机的高负载、CPU/内存/磁盘瓶颈、异常进程与关键服务日志（优先只读工具）",
            "arguments": [
                { "name": "sid", "description": "目标会话 ID（来自 conch_list_sessions 或 conch://sessions）", "required": true },
                { "name": "symptom", "description": "观察到的异常现象（如 CPU 100%、磁盘满、服务 502）", "required": false }
            ]
        }),
        json!({
            "name": "diagnose_kube_workload",
            "description": "系统化排查 Kubernetes 工作负载（Pod 状态、重启、Events、容器日志与发布历史）",
            "arguments": [
                { "name": "namespace", "description": "目标命名空间", "required": true },
                { "name": "workload", "description": "Deployment / StatefulSet / DaemonSet 或 Pod 名称", "required": true },
                { "name": "context", "description": "可选：目标 kubeconfig context 名称", "required": false }
            ]
        }),
        json!({
            "name": "triage_scheduler_anomaly",
            "description": "分诊 Conch 计划任务巡检异常（基于 conch://scheduler/anomalies 定位根因并给出只读核查方案）",
            "arguments": [
                { "name": "job_name", "description": "可选：聚焦特定计划任务名称", "required": false }
            ]
        }),
    ];

    if let Ok(playbooks) = shared.backend.list_ops_playbooks() {
        for pb in playbooks {
            let desc = if pb.description.trim().is_empty() {
                format!("[{}] {}", pb.category, redact_sensitive(&pb.title))
            } else {
                format!(
                    "[{}] {} — {}",
                    pb.category,
                    redact_sensitive(&pb.title),
                    redact_sensitive(&pb.description)
                )
            };
            prompts.push(json!({
                "name": format!("playbook:{}", pb.id),
                "description": desc,
                "arguments": [
                    { "name": "target", "description": "可选：目标会话 ID、主机名或集群上下文", "required": false }
                ]
            }));
        }
    }

    json!({ "prompts": prompts })
}

fn opt_arg<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

pub(crate) fn get_prompt(
    shared: &ServerShared,
    name: &str,
    args: &Value,
) -> Result<Value, (i32, String)> {
    let started = Instant::now();
    let clean = name.trim();

    let built = match clean {
        "diagnose_host" => {
            let sid = opt_arg(args, "sid").unwrap_or("<sid>");
            let symptom = opt_arg(args, "symptom").unwrap_or("综合健康与性能异常排查");
            let text = format!(
                "请针对 Conch 会话 `{sid}` 开展系统化只读故障排查（现象：{symptom}）：\n\
                 1. 先调用 `conch_host_metrics(sid=\"{sid}\")` 采集 CPU、内存、负载、磁盘与网络实时指标。\n\
                 2. 使用 `conch_exec_readonly` 检查 `uptime`、`df -h`、`free -m`、`ps aux --sort=-%cpu | head -n 20` 与关键服务状态（`systemctl status` / `journalctl -n 100 --no-pager`）。\n\
                 3. 若主机运行容器，调用 `conch_docker_query` 检查容器健康与近期错误日志。\n\
                 4. 汇总根因、直接证据与最小影响修复建议；未经用户明确批准，不执行任何写操作。"
            );
            Some(("主机系统化只读排障流程".to_string(), text))
        }
        "diagnose_kube_workload" => {
            let ns = opt_arg(args, "namespace").unwrap_or("default");
            let workload = opt_arg(args, "workload").unwrap_or("<workload>");
            let ctx_hint = opt_arg(args, "context")
                .map(|c| format!("（context=`{c}`）"))
                .unwrap_or_default();
            let text = format!(
                "请排查 Kubernetes 命名空间 `{ns}` 中的工作负载 `{workload}`{ctx_hint}：\n\
                 1. 调用 `conch_kube_query`（verb=`get`, resource=`pods`, namespace=`{ns}`, output=`wide`）查看 Pod 分布与重启次数。\n\
                 2. 调用 `conch_kube_query`（verb=`events`, namespace=`{ns}`）与 `describe` 核查调度、镜像拉取、探针失败与 OOMKilled 事件。\n\
                 3. 调用 `conch_kube_query`（verb=`logs`, namespace=`{ns}`, name=`{workload}`, previous=true/false）提取崩溃前后日志，再查 `rollout_status` 与 `rollout_history`。\n\
                 4. 输出根因判断与回滚/重启/扩缩容建议（若需变更，必须在获得人工确认后经受控提案执行）。"
            );
            Some(("Kubernetes 工作负载排障流程".to_string(), text))
        }
        "triage_scheduler_anomaly" => {
            let focus = opt_arg(args, "job_name")
                .map(|j| format!("，重点聚焦计划任务 `{j}`"))
                .unwrap_or_default();
            let text = format!(
                "请分诊 Conch 计划任务巡检异常{focus}：\n\
                 1. 先读取 MCP 资源 `conch://scheduler/anomalies` 获取最近 20 条 `anomaly` / `error` 记录，并读取 `conch://sessions` 与 `conch://kube/contexts` 确认当前可访问目标。\n\
                 2. 按严重程度对异常归类（主机资源告警、服务不可达、K8s 异常等），识别重复触发或关联故障。\n\
                 3. 针对每项高优先级异常，使用只读工具复核现场状态，给出根因假设与分步处置建议。"
            );
            Some(("计划任务巡检异常分诊流程".to_string(), text))
        }
        other if other.starts_with("playbook:") => {
            let pb_id = &other["playbook:".len()..];
            let playbooks = shared.backend.list_ops_playbooks().unwrap_or_default();
            playbooks.into_iter().find(|p| p.id == pb_id).map(|pb| {
                let target_line = opt_arg(args, "target")
                    .map(|t| format!("目标：{t}\n\n"))
                    .unwrap_or_default();
                let desc = format!("[{}] {}", pb.category, redact_sensitive(&pb.title));
                let body = format!("{target_line}{}", redact_sensitive(&pb.prompt));
                (desc, body)
            })
        }
        _ => None,
    };

    let elapsed = started.elapsed().as_millis() as u64;
    match built {
        Some((description, text)) => {
            shared
                .backend
                .record_audit(clean, &format!("MCP prompts/get: {description}"), "mcp_prompt_get");
            shared.push_log("prompts/get", clean, true, elapsed, &description);
            Ok(json!({
                "description": description,
                "messages": [{
                    "role": "user",
                    "content": {
                        "type": "text",
                        "text": redact_sensitive(&text),
                    }
                }]
            }))
        }
        None => {
            let msg = format!("Prompt not found: {clean}");
            shared
                .backend
                .record_audit(clean, &format!("MCP prompts/get: {msg}"), "mcp_blocked");
            shared.push_log("prompts/get", clean, false, elapsed, &msg);
            Err((-32602, msg))
        }
    }
}
