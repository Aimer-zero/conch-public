//! UI-cooperative MCP tools following Conch's "AI proposes, human approves"
//! philosophy: an external AI client can focus clusters, open K8s resource views,
//! pre-fill YAML drafts in Conch's dry-run create dialog, or draft commands in a
//! terminal input WITHOUT ever pressing Enter or directly mutating resources.

use super::{
    prom::resolve_kube_target,
    tools::{check_session_scope, DispatchErr, DispatchOk},
    ServerShared,
};
use crate::kube;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

pub(super) const KUBE_CONNECT_CLUSTER: &str = "conch_kube_connect_cluster";
pub(super) const KUBE_DISCONNECT_CLUSTER: &str = "conch_kube_disconnect_cluster";
pub(super) const KUBE_PROPOSE_YAML: &str = "conch_kube_propose_yaml";
pub(super) const KUBE_OPEN_VIEW: &str = "conch_kube_open_view";
pub(super) const TERMINAL_PREFILL: &str = "conch_terminal_prefill";

const MAX_YAML_BYTES: usize = 128 * 1024;
const MAX_PREFILL_BYTES: usize = 2048;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct McpUiActionEvent {
    pub action: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub connection_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub namespace: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub view: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub yaml: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sid: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
}

pub(super) fn is_ui_bridge_tool(name: &str) -> bool {
    matches!(
        name,
        KUBE_CONNECT_CLUSTER
            | KUBE_DISCONNECT_CLUSTER
            | KUBE_PROPOSE_YAML
            | KUBE_OPEN_VIEW
            | TERMINAL_PREFILL
    )
}

pub(super) fn definitions() -> Vec<Value> {
    let ui_hint = json!({ "readOnlyHint": false, "destructiveHint": false, "openWorldHint": false });
    vec![
        json!({
            "name": KUBE_CONNECT_CLUSTER,
            "description": "在 Conch 桌面端切换并聚焦至指定已授权 Kubernetes 集群（可选命名空间）。仅用于 UI 导航，不执行任何集群变更。",
            "annotations": ui_hint,
            "inputSchema": {
                "type": "object",
                "properties": {
                    "context": { "type": "string", "minLength": 1, "maxLength": 512 },
                    "connectionId": { "type": "string", "minLength": 1 },
                    "namespace": { "type": "string", "minLength": 1, "maxLength": 63 }
                },
                "required": ["context"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": KUBE_DISCONNECT_CLUSTER,
            "description": "在 Conch 桌面端断开并关闭指定已授权 Kubernetes 集群的当前工作台视图。",
            "annotations": ui_hint,
            "inputSchema": {
                "type": "object",
                "properties": {
                    "context": { "type": "string", "minLength": 1, "maxLength": 512 },
                    "connectionId": { "type": "string", "minLength": 1 }
                },
                "required": ["context"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": KUBE_PROPOSE_YAML,
            "description": "在 Conch 桌面端打开「从 YAML 创建资源」草稿窗口并预填 YAML，由人工预览服务端 dry-run 并手动确认提交。此工具绝不直接向集群 apply。",
            "annotations": ui_hint,
            "inputSchema": {
                "type": "object",
                "properties": {
                    "context": { "type": "string", "minLength": 1, "maxLength": 512 },
                    "connectionId": { "type": "string", "minLength": 1 },
                    "namespace": { "type": "string", "minLength": 1, "maxLength": 63 },
                    "yaml": { "type": "string", "minLength": 1, "maxLength": MAX_YAML_BYTES, "description": "待人工审查的 Kubernetes YAML 清单草稿" },
                    "summary": { "type": "string", "maxLength": 240, "description": "可选：向操作员展示的简要变更说明" }
                },
                "required": ["context", "yaml"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": KUBE_OPEN_VIEW,
            "description": "在 Conch 桌面端打开指定 Kubernetes 资源的详情、实时日志或终端视图（仅 UI 跳转，不修改集群）。",
            "annotations": ui_hint,
            "inputSchema": {
                "type": "object",
                "properties": {
                    "context": { "type": "string", "minLength": 1, "maxLength": 512 },
                    "connectionId": { "type": "string", "minLength": 1 },
                    "namespace": { "type": "string", "minLength": 1, "maxLength": 63 },
                    "kind": { "type": "string", "minLength": 1, "maxLength": 64, "description": "资源类型（如 pods、deployments、services、nodes）" },
                    "name": { "type": "string", "minLength": 1, "maxLength": 253, "description": "资源名称" },
                    "view": { "type": "string", "enum": ["details", "logs", "terminal"], "description": "要打开的视图（默认 details）" }
                },
                "required": ["context", "kind", "name"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": TERMINAL_PREFILL,
            "description": "向 Conch 桌面端指定已授权终端会话的输入行预填建议命令草稿，绝不发送回车执行；拒绝换行符、控制字符及命中禁止策略的命令。",
            "annotations": ui_hint,
            "inputSchema": {
                "type": "object",
                "properties": {
                    "sid": { "type": "string", "minLength": 1, "description": "conch_list_sessions 返回的会话 ID" },
                    "command": { "type": "string", "minLength": 1, "maxLength": MAX_PREFILL_BYTES, "description": "单行命令草稿（禁止包含回车/换行/控制字符）" }
                },
                "required": ["sid", "command"],
                "additionalProperties": false
            }
        }),
    ]
}

fn validate_safe_ident(raw: &str, max_len: usize, field: &str) -> Result<String, String> {
    let s = raw.trim();
    if s.is_empty()
        || s.len() > max_len
        || !s
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    {
        return Err(format!("参数 {field} 包含非法字符或长度超限。"));
    }
    Ok(s.to_string())
}

fn validate_prefill_command(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("预填命令不能为空。".into());
    }
    if trimmed.len() > MAX_PREFILL_BYTES {
        return Err(format!("预填命令长度不能超过 {MAX_PREFILL_BYTES} 字节。"));
    }
    if raw.chars().any(char::is_control) {
        return Err("预填命令禁止包含换行符、回车符或任何终端控制字符，以防意外自动执行。".into());
    }
    Ok(trimmed.to_string())
}

pub(super) async fn dispatch(
    shared: &ServerShared,
    name: &str,
    args: &Value,
) -> Result<DispatchOk, DispatchErr> {
    let blocked = |target: String, reason: String| (target, name.into(), true, reason);

    if name == TERMINAL_PREFILL {
        let sid = args
            .get("sid")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| blocked("-".into(), "缺少必需参数 sid。".into()))?;
        let raw_cmd = args
            .get("command")
            .and_then(Value::as_str)
            .ok_or_else(|| blocked(sid.into(), "缺少必需参数 command。".into()))?;
        let command =
            validate_prefill_command(raw_cmd).map_err(|r| blocked(sid.into(), r))?;
        let session = check_session_scope(shared, sid)
            .map_err(|r| blocked(sid.into(), r))?;
        shared
            .backend
            .check_denial_only(sid, &command)
            .map_err(|r| blocked(sid.into(), r))?;
        let ev = McpUiActionEvent {
            action: "terminal_prefill".into(),
            context: None,
            connection_id: None,
            namespace: None,
            kind: None,
            name: None,
            view: None,
            yaml: None,
            summary: None,
            sid: Some(session.sid.clone()),
            command: Some(command.clone()),
        };
        shared
            .backend
            .emit_ui_action(&ev)
            .map_err(|r| (session.sid.clone(), name.into(), false, r))?;
        let payload = json!({
            "prefilled": true,
            "executed": false,
            "sid": session.sid,
            "command": command,
            "message": "Command draft has been inserted into the Conch terminal input without pressing Enter; human confirmation is required to execute."
        });
        return Ok((
            session.sid,
            format!("ui:terminal_prefill · {command}"),
            payload.to_string(),
        ));
    }

    let context = args
        .get("context")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| blocked("kube".into(), "缺少必需参数 context。".into()))?;
    let connection_id = args
        .get("connectionId")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let namespace = match args.get("namespace").and_then(Value::as_str) {
        Some(ns) => {
            let clean = ns.trim();
            if !kube::label(clean) {
                return Err(blocked(context.into(), "无效的命名空间名称。".into()));
            }
            Some(clean.to_string())
        }
        None => None,
    };

    let contexts = shared.backend.kube_contexts().await;
    let target = resolve_kube_target(&contexts, context, connection_id)
        .map_err(|r| blocked(context.into(), r))?;
    if !shared.config_snapshot().is_env_allowed(&target.env) {
        return Err(blocked(
            target.name.clone(),
            format!(
                "目标集群「{}」所属环境不在 MCP 允许白名单内，已拒绝 UI 协同操作。",
                target.name
            ),
        ));
    }

    let (ev, audit, response) = match name {
        KUBE_CONNECT_CLUSTER => {
            let ev = McpUiActionEvent {
                action: "kube_connect_cluster".into(),
                context: Some(target.name.clone()),
                connection_id: target.connection_id.clone(),
                namespace: namespace.clone(),
                kind: None,
                name: None,
                view: None,
                yaml: None,
                summary: None,
                sid: None,
                command: None,
            };
            (
                ev,
                format!("ui:kube_connect · {}", target.name),
                json!({
                    "focused": true,
                    "context": target.name,
                    "connectionId": target.connection_id,
                    "namespace": namespace,
                }),
            )
        }
        KUBE_DISCONNECT_CLUSTER => {
            let ev = McpUiActionEvent {
                action: "kube_disconnect_cluster".into(),
                context: Some(target.name.clone()),
                connection_id: target.connection_id.clone(),
                namespace: None,
                kind: None,
                name: None,
                view: None,
                yaml: None,
                summary: None,
                sid: None,
                command: None,
            };
            (
                ev,
                format!("ui:kube_disconnect · {}", target.name),
                json!({
                    "disconnected": true,
                    "context": target.name,
                    "connectionId": target.connection_id,
                }),
            )
        }
        KUBE_PROPOSE_YAML => {
            let yaml = args
                .get("yaml")
                .and_then(Value::as_str)
                .ok_or_else(|| blocked(target.name.clone(), "缺少必需参数 yaml。".into()))?;
            if yaml.trim().is_empty() || yaml.len() > MAX_YAML_BYTES || yaml.contains('\0') {
                return Err(blocked(
                    target.name.clone(),
                    format!("YAML 草稿不能为空、不能包含 NUL 字节，且不能超过 {MAX_YAML_BYTES} 字节。"),
                ));
            }
            let summary = args
                .get("summary")
                .and_then(Value::as_str)
                .map(|s| s.trim().chars().take(240).collect::<String>())
                .filter(|s| !s.is_empty());
            let ev = McpUiActionEvent {
                action: "kube_propose_yaml".into(),
                context: Some(target.name.clone()),
                connection_id: target.connection_id.clone(),
                namespace: namespace.clone(),
                kind: None,
                name: None,
                view: None,
                yaml: Some(yaml.to_string()),
                summary: summary.clone(),
                sid: None,
                command: None,
            };
            (
                ev,
                format!("ui:kube_propose_yaml · {}", target.name),
                json!({
                    "proposed": true,
                    "applied": false,
                    "context": target.name,
                    "connectionId": target.connection_id,
                    "namespace": namespace,
                    "message": "YAML draft opened in Conch's dry-run creation modal; it has NOT been applied. Human review and confirmation are required."
                }),
            )
        }
        KUBE_OPEN_VIEW => {
            let kind = validate_safe_ident(
                args.get("kind").and_then(Value::as_str).unwrap_or(""),
                64,
                "kind",
            )
            .map_err(|r| blocked(target.name.clone(), r))?;
            let res_name = validate_safe_ident(
                args.get("name").and_then(Value::as_str).unwrap_or(""),
                253,
                "name",
            )
            .map_err(|r| blocked(target.name.clone(), r))?;
            let view = args
                .get("view")
                .and_then(Value::as_str)
                .unwrap_or("details");
            if !matches!(view, "details" | "logs" | "terminal") {
                return Err(blocked(
                    target.name.clone(),
                    "view 仅支持 details / logs / terminal。".into(),
                ));
            }
            let ev = McpUiActionEvent {
                action: "kube_open_view".into(),
                context: Some(target.name.clone()),
                connection_id: target.connection_id.clone(),
                namespace: namespace.clone(),
                kind: Some(kind.clone()),
                name: Some(res_name.clone()),
                view: Some(view.to_string()),
                yaml: None,
                summary: None,
                sid: None,
                command: None,
            };
            (
                ev,
                format!("ui:kube_open_view · {} · {kind}/{res_name} ({view})", target.name),
                json!({
                    "opened": true,
                    "context": target.name,
                    "connectionId": target.connection_id,
                    "namespace": namespace,
                    "kind": kind,
                    "name": res_name,
                    "view": view,
                }),
            )
        }
        _ => return Err(blocked(target.name.clone(), format!("未知 UI 协同工具：{name}"))),
    };

    shared
        .backend
        .emit_ui_action(&ev)
        .map_err(|r| (target.name.clone(), audit.clone(), false, r))?;
    Ok((target.name.clone(), audit, response.to_string()))
}
