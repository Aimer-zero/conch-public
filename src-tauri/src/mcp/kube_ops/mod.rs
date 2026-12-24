//! High-signal Kubernetes MCP diagnostic tools built for real rollout & incident triage:
//! 1. `conch_kube_release_verify` — Multi-Deployment actual running `imageID`/digest,
//!    ReplicaSet revision, start time, Ready state verification + optional read-only HTTP check.
//! 2. `conch_kube_workload_logs` — Cross-Pod chronological merged logs for Deployment(s) with
//!    time range, include/exclude, `trace_id`, `[pod/container]` tags, and rolling-update gap detection.
//! 3. `conch_kube_route_check` — End-to-end `host + path` routing verification across
//!    `Ingress (with rewrite annotations) -> Service -> EndpointSlice -> Pod`.

mod release_verify;
mod route_check;
mod workload_logs;

use super::{
    tools::{check_session_scope, next_exec_id, redact_and_cap, DispatchErr, DispatchOk},
    McpConfig, McpKubeContext, ServerShared,
};
use crate::{agent_tools, kube};
use serde::Serialize;
use serde_json::{json, Value};

pub const TOOL_RELEASE_VERIFY: &str = "conch_kube_release_verify";
pub const TOOL_WORKLOAD_LOGS: &str = "conch_kube_workload_logs";
pub const TOOL_ROUTE_CHECK: &str = "conch_kube_route_check";

pub(super) fn is_kube_ops_tool(name: &str) -> bool {
    matches!(
        name,
        TOOL_RELEASE_VERIFY | TOOL_WORKLOAD_LOGS | TOOL_ROUTE_CHECK
    )
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ResolvedKubeTarget {
    pub context: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub connection_id: Option<String>,
    pub env: String,
    #[serde(skip)]
    pub default_namespace: String,
}

impl ResolvedKubeTarget {
    pub fn echo_json(&self) -> Value {
        json!({
            "context": self.context,
            "connectionId": self.connection_id,
            "env": McpConfig::normalize_scope_env(&self.env),
        })
    }
}

/// Resolve `(context, connectionId)` against Conch's discovered K8s contexts and enforce MCP
/// environment scope, disambiguating duplicate context names identically to `conch_helm_query`.
pub(crate) async fn resolve_kube_target(
    shared: &ServerShared,
    context_arg: Option<&str>,
    connection_id_arg: Option<&str>,
) -> Result<ResolvedKubeTarget, String> {
    let cfg = shared.config_snapshot();
    let contexts = shared.backend.kube_contexts().await;
    let ctx_clean = context_arg.map(str::trim).filter(|s| !s.is_empty());
    let conn_clean = connection_id_arg.map(str::trim).filter(|s| !s.is_empty());

    if ctx_clean.is_some() || conn_clean.is_some() {
        let matched: Vec<&McpKubeContext> = contexts
            .iter()
            .filter(|c| {
                ctx_clean.is_none_or(|name| c.name == name)
                    && conn_clean.is_none_or(|id| c.connection_id.as_deref() == Some(id))
            })
            .collect();

        if matched.len() > 1 {
            let ids: Vec<String> = matched
                .iter()
                .filter_map(|c| c.connection_id.clone())
                .collect();
            return Err(format!(
                "存在 {} 个同名集群匹配「{}」，请补充 conch_kube_contexts 返回的 connectionId（可选：{}）。",
                matched.len(),
                ctx_clean.unwrap_or(""),
                ids.join("、")
            ));
        }

        if let Some(found) = matched.first() {
            if !cfg.is_env_allowed(&found.env) {
                return Err(format!(
                    "Kubernetes 集群「{}」所属环境（{}）不在 MCP 允许白名单内，已拒绝访问。",
                    found.name,
                    McpConfig::normalize_scope_env(&found.env).to_uppercase()
                ));
            }
            return Ok(ResolvedKubeTarget {
                context: found.name.clone(),
                connection_id: found.connection_id.clone(),
                env: found.env.clone(),
                default_namespace: if found.namespace.is_empty() {
                    "default".into()
                } else {
                    found.namespace.clone()
                },
            });
        }

        if conn_clean.is_some() {
            return Err(format!(
                "未找到 connectionId=「{}」对应的集群连接，请先调用 conch_kube_contexts 核对。",
                conn_clean.unwrap_or("")
            ));
        }

        let ctx_name = ctx_clean.unwrap_or("");
        let env = shared.backend.kube_context_env(ctx_name).await;
        if !cfg.is_env_allowed(&env) {
            return Err(format!(
                "Kubernetes 集群「{ctx_name}」所属环境（{}）不在 MCP 允许白名单内，已拒绝访问。",
                McpConfig::normalize_scope_env(&env).to_uppercase()
            ));
        }
        return Ok(ResolvedKubeTarget {
            context: ctx_name.to_string(),
            connection_id: None,
            env,
            default_namespace: "default".into(),
        });
    }

    if let Some(disallowed) = contexts.iter().find(|c| !cfg.is_env_allowed(&c.env)) {
        return Err(format!(
            "当前存在不在 MCP 允许白名单内的集群（如「{}」/ {}），请显式指定允许范围内的 context 或 connectionId。",
            disallowed.name,
            McpConfig::normalize_scope_env(&disallowed.env).to_uppercase()
        ));
    }
    if let Some(first) = contexts.first() {
        return Ok(ResolvedKubeTarget {
            context: first.name.clone(),
            connection_id: first.connection_id.clone(),
            env: first.env.clone(),
            default_namespace: if first.namespace.is_empty() {
                "default".into()
            } else {
                first.namespace.clone()
            },
        });
    }
    if !cfg.is_env_allowed("") {
        return Err("当前 MCP 作用域策略未开放未标记环境，请指定允许范围内的 context 或 connectionId。".into());
    }
    Ok(ResolvedKubeTarget {
        context: "default".into(),
        connection_id: None,
        env: String::new(),
        default_namespace: "default".into(),
    })
}

pub(super) fn definitions() -> Vec<Value> {
    vec![
        json!({
            "name": TOOL_RELEASE_VERIFY,
            "description": "发布核验：一次性核对命名空间下多个 Deployment 的实际运行版本。列出每个副本实际运行的 imageID/摘要、所属 ReplicaSet 修订号、启动时间与 Ready 状态（即使复用同名 tag 也能按摘要识别旧版本）；若未提供预期摘要，明确标注「副本版本一致，目标版本待核对」。可选附带一条只读 HTTP 业务校验。结果开头回显集群与命名空间。",
            "annotations": { "readOnlyHint": true, "destructiveHint": false },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "context": { "type": "string", "description": "Kubernetes 集群 context（与 connectionId 可二选一或联用）" },
                    "connectionId": { "type": "string", "description": "来自 conch_kube_contexts 的连接标识（同名集群必传）" },
                    "connection_id": { "type": "string", "description": "connectionId 的别名" },
                    "sid": { "type": "string", "description": "可选：在指定远端 SSH 会话执行 kubectl/k3s" },
                    "runtime": { "type": "string", "enum": ["kubectl", "k3s"] },
                    "namespace": { "type": "string", "minLength": 1, "maxLength": 63, "description": "目标命名空间" },
                    "deployments": {
                        "type": "array",
                        "minItems": 1,
                        "maxItems": 20,
                        "description": "待核验的 Deployment 列表：可传字符串名称，或对象 { name, expectedDigest?, expectedImage?, container? }",
                        "items": {
                            "oneOf": [
                                { "type": "string", "minLength": 1 },
                                {
                                    "type": "object",
                                    "properties": {
                                        "name": { "type": "string", "minLength": 1 },
                                        "expectedDigest": { "type": "string", "description": "预期镜像摘要（如 sha256:... 或前 12+ 位摘要）" },
                                        "expected_digest": { "type": "string" },
                                        "expectedImage": { "type": "string", "description": "预期镜像名称/tag（可选）" },
                                        "expected_image": { "type": "string" },
                                        "container": { "type": "string", "description": "仅核对指定容器名（多容器 Pod 可选）" }
                                    },
                                    "required": ["name"]
                                }
                            ]
                        }
                    },
                    "verifyHttp": {
                        "type": "object",
                        "description": "可选：只读 HTTP 业务校验（GET 请求）",
                        "properties": {
                            "url": { "type": "string" },
                            "expectedStatus": { "type": "integer", "default": 200 },
                            "expectedContains": { "type": "string" },
                            "maxLatencyMs": { "type": "integer" }
                        },
                        "required": ["url"]
                    },
                    "verify_http": {
                        "type": "object",
                        "description": "verifyHttp 的别名",
                        "properties": {
                            "url": { "type": "string" },
                            "expectedStatus": { "type": "integer", "default": 200 },
                            "expectedContains": { "type": "string" },
                            "maxLatencyMs": { "type": "integer" }
                        },
                        "required": ["url"]
                    }
                },
                "required": ["namespace", "deployments"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": TOOL_WORKLOAD_LOGS,
            "description": "跨 Pod 查日志：按一个或多个 Deployment 与时间范围并发拉取所有副本日志，支持包含词、排除词与 traceId 筛选，按时间戳合并并保留 Pod/容器名；滚动发布期间明确标出哪些旧 ReplicaSet 或已终止旧 Pod 的日志已无法从 K8s 取回。结果开头回显集群与命名空间。",
            "annotations": { "readOnlyHint": true, "destructiveHint": false },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "context": { "type": "string" },
                    "connectionId": { "type": "string" },
                    "connection_id": { "type": "string" },
                    "sid": { "type": "string" },
                    "runtime": { "type": "string", "enum": ["kubectl", "k3s"] },
                    "namespace": { "type": "string", "minLength": 1, "maxLength": 63 },
                    "deployment": { "type": "string", "description": "单个 Deployment 名称（与 deployments/selector 三选一）" },
                    "deployments": { "type": "array", "items": { "type": "string" }, "minItems": 1, "maxItems": 6, "description": "多个 Deployment 名称（如 [\"orders\", \"billing\"] 跨服务追踪同一请求）" },
                    "selector": { "type": "string", "description": "可选：按标签选择器筛选 Pod（如 app=orders）" },
                    "container": { "type": "string", "description": "可选：限定容器名" },
                    "since": { "type": "string", "description": "起始时间：如 15m、2h、14:40 或 RFC3339 时间戳" },
                    "until": { "type": "string", "description": "结束时间（同 since 格式）" },
                    "include": { "oneOf": [{ "type": "string" }, { "type": "array", "items": { "type": "string" } }] },
                    "exclude": { "oneOf": [{ "type": "string" }, { "type": "array", "items": { "type": "string" } }] },
                    "traceId": { "type": "string", "description": "按 traceId 追踪请求在各副本间的流转" },
                    "trace_id": { "type": "string" },
                    "include_mode": { "type": "string", "enum": ["all", "any"] },
                    "case_insensitive": { "type": "boolean" },
                    "include_previous": { "type": "boolean", "description": "是否同时拉取重启容器的 --previous 日志（默认 false）" },
                    "tail": { "type": "integer", "minimum": 1, "maximum": 2000, "description": "合并后最多返回行数（默认 200）" }
                },
                "required": ["namespace"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": TOOL_ROUTE_CHECK,
            "description": "请求路由核对：输入域名与路径，沿 Ingress → Service → EndpointSlice → Pod 逐层列出实际命中规则、路径重写配置与重写后上游路径、后端端口及 Pod Ready 状态，直接定位 404/502 根因。结果开头回显集群与命名空间。",
            "annotations": { "readOnlyHint": true, "destructiveHint": false },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "context": { "type": "string" },
                    "connectionId": { "type": "string" },
                    "connection_id": { "type": "string" },
                    "sid": { "type": "string" },
                    "runtime": { "type": "string", "enum": ["kubectl", "k3s"] },
                    "host": { "type": "string", "description": "请求域名（如 api.example.com；省略时匹配通配或无 host 规则）" },
                    "path": { "type": "string", "minLength": 1, "description": "请求路径（如 /api/orders/retry）" },
                    "namespace": { "type": "string", "description": "可选：限定命名空间；省略时扫描全集群 Ingress" }
                },
                "required": ["path"],
                "additionalProperties": false
            }
        }),
    ]
}

// ── Shared Kubectl Execution Helper ──────────────────────────────────────────

pub(super) struct KubeExecCtx {
    pub(super) sid: Option<String>,
    pub(super) runtime: String,
    pub(super) target: ResolvedKubeTarget,
    pub(super) kubeconfig: Option<std::path::PathBuf>,
}

pub(super) async fn prepare_exec_ctx(
    shared: &ServerShared,
    args: &Value,
    tool: &str,
) -> Result<KubeExecCtx, DispatchErr> {
    let runtime = args
        .get("runtime")
        .and_then(Value::as_str)
        .unwrap_or("kubectl");
    if !matches!(runtime, "kubectl" | "k3s") {
        return Err(("kube".into(), tool.into(), true, format!("不支持的 runtime：{runtime}")));
    }
    let ctx_arg = args.get("context").and_then(Value::as_str);
    let conn_arg = args
        .get("connectionId")
        .or_else(|| args.get("connection_id"))
        .and_then(Value::as_str);

    if let Some(sid_raw) = args
        .get("sid")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let session = check_session_scope(shared, sid_raw)
            .map_err(|e| (sid_raw.into(), tool.into(), true, e))?;
        let target = if ctx_arg.is_some() || conn_arg.is_some() || session.kind == "local" {
            resolve_kube_target(shared, ctx_arg, conn_arg)
                .await
                .map_err(|e| (session.sid.clone(), tool.into(), true, e))?
        } else {
            ResolvedKubeTarget {
                context: ctx_arg.unwrap_or("remote-default").to_string(),
                connection_id: None,
                env: session.env.clone(),
                default_namespace: "default".into(),
            }
        };
        return Ok(KubeExecCtx {
            sid: Some(session.sid),
            runtime: runtime.to_string(),
            target,
            kubeconfig: None,
        });
    }

    let target = resolve_kube_target(shared, ctx_arg, conn_arg)
        .await
        .map_err(|e| ("kube".into(), tool.into(), true, e))?;
    let kubeconfig = shared
        .backend
        .resolve_kubeconfig_for_target(&target.context, target.connection_id.as_deref())
        .await;
    Ok(KubeExecCtx {
        sid: None,
        runtime: runtime.to_string(),
        target,
        kubeconfig,
    })
}

pub(super) async fn run_kubectl(
    shared: &ServerShared,
    exec_ctx: &KubeExecCtx,
    extra_args: &[String],
    timeout_secs: u64,
) -> Result<String, String> {
    let mut argv = Vec::new();
    if exec_ctx.runtime == "k3s" {
        argv.push("k3s".into());
        argv.push("kubectl".into());
    } else {
        argv.push("kubectl".into());
    }
    if exec_ctx.sid.is_none() && !exec_ctx.target.context.is_empty() && exec_ctx.target.context != "remote-default" {
        argv.push(format!("--context={}", exec_ctx.target.context));
    }
    argv.extend(extra_args.iter().cloned());

    if let Some(ref sid) = exec_ctx.sid {
        let cmd = agent_tools::join_argv(&argv);
        shared.backend.check_denial_only(sid, &cmd)?;
        let exec_id = next_exec_id("kops");
        let res = shared
            .backend
            .exec_session(sid, &cmd, timeout_secs, &exec_id)
            .await?;
        if res.code.unwrap_or(0) != 0 && res.output.trim().is_empty() {
            return Err(format!("远端 kubectl 退出码 {:?}", res.code));
        }
        Ok(res.output)
    } else {
        let (out, code) = shared
            .backend
            .exec_local_argv(&argv, timeout_secs, exec_ctx.kubeconfig.clone())
            .await?;
        if code.unwrap_or(0) != 0 && !out.trim_start().starts_with('{') {
            return Err(format!(
                "kubectl 执行失败（exit={:?}）：{}",
                code,
                redact_and_cap(out.trim(), 512)
            ));
        }
        Ok(out)
    }
}

pub(super) async fn run_kubectl_json(
    shared: &ServerShared,
    exec_ctx: &KubeExecCtx,
    extra_args: &[String],
    timeout_secs: u64,
) -> Result<Value, String> {
    let raw = run_kubectl(shared, exec_ctx, extra_args, timeout_secs).await?;
    serde_json::from_str::<Value>(raw.trim()).map_err(|e| {
        format!(
            "解析 Kubernetes JSON 失败：{e}（响应片段：{}）",
            redact_and_cap(raw.trim(), 240)
        )
    })
}

pub(super) fn validate_k8s_label(val: &str, field: &str) -> Result<String, String> {
    let clean = val.trim();
    if clean.is_empty() || !kube::label(clean) {
        return Err(format!("{field} 格式无效：{val}"));
    }
    Ok(clean.to_string())
}

pub(super) fn validate_selector_safe(val: &str) -> Result<String, String> {
    let clean = val.trim();
    if clean.is_empty()
        || clean.len() > 512
        || clean.starts_with('-')
        || !clean
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "_.-/=!,() ".contains(c))
    {
        return Err(format!("selector 格式无效：{val}"));
    }
    Ok(clean.to_string())
}


// ── MCP Tool Dispatcher ──────────────────────────────────────────────────────

pub(super) async fn dispatch(
    shared: &ServerShared,
    name: &str,
    args: &Value,
) -> Result<DispatchOk, DispatchErr> {
    match name {
        TOOL_RELEASE_VERIFY => release_verify::dispatch_release_verify(shared, args).await,
        TOOL_WORKLOAD_LOGS => workload_logs::dispatch_workload_logs(shared, args).await,
        TOOL_ROUTE_CHECK => route_check::dispatch_route_check(shared, args).await,
        _ => Err(("kube".into(), name.into(), true, format!("未知工具：{name}"))),
    }
}
