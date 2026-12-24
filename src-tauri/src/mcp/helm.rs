use super::{
    tools::{DispatchErr, DispatchOk, MAX_OUTPUT_BYTES},
    McpKubeContext, ServerShared,
};
use crate::kube::{self, Scope};
use serde::Deserialize;
use serde_json::{json, Value};

const TOOL: &str = "conch_helm_query";

pub(super) fn schema() -> Value {
    json!({
        "name": TOOL,
        "description": "查看本机已授权 Kubernetes 连接下的 Helm 发布或修订历史。使用 conch_kube_contexts 返回的 context，同名连接可通过 connectionId 区分。",
        "annotations": { "readOnlyHint": true, "destructiveHint": false },
        "inputSchema": {
            "type": "object",
            "properties": {
                "context": { "type": "string", "minLength": 1, "maxLength": 512 },
                "connectionId": { "type": "string", "minLength": 1, "description": "来自 conch_kube_contexts 的连接标识" },
                "namespace": { "type": "string", "minLength": 1, "maxLength": 63 },
                "operation": { "type": "string", "enum": ["list", "history"] },
                "release": { "type": "string", "description": "查询历史时必填的 Helm 发布名称" }
            },
            "required": ["context", "namespace", "operation"],
            "additionalProperties": false
        }
    })
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Operation {
    List,
    History,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Request {
    context: String,
    connection_id: Option<String>,
    namespace: String,
    operation: Operation,
    release: Option<String>,
}

impl Request {
    fn target<'a>(&self, contexts: &'a [McpKubeContext]) -> Result<&'a McpKubeContext, String> {
        let mut matches = contexts.iter().filter(|ctx| {
            ctx.name == self.context
                && self
                    .connection_id
                    .as_ref()
                    .is_none_or(|id| ctx.connection_id.as_ref() == Some(id))
        });
        let target = matches
            .next()
            .ok_or("未找到指定集群连接，请刷新 conch_kube_contexts。")?;
        if matches.next().is_some() {
            return Err("存在同名集群，请指定 conch_kube_contexts 返回的 connectionId。".into());
        }
        if target.connection_id.as_deref().unwrap_or("").is_empty() {
            return Err("无法核对当前连接身份，请重新读取集群来源。".into());
        }
        Ok(target)
    }
}

pub(super) async fn query(shared: &ServerShared, args: &Value) -> Result<DispatchOk, DispatchErr> {
    let blocked = |reason: String| ("kube".into(), TOOL.into(), true, reason);
    let req: Request =
        serde_json::from_value(args.clone()).map_err(|_| blocked("Helm 查询参数无效。".into()))?;
    if !kube::label(&req.namespace) || req.context.trim().is_empty() {
        return Err(blocked("请选择集群连接和有效的命名空间。".into()));
    }
    let operation = match (&req.operation, &req.release) {
        (Operation::List, None) => "list",
        (Operation::History, Some(name)) if kube::helm::release_name(name) => "history",
        _ => {
            return Err(blocked(
                "list 查询整个命名空间，history 需要指定有效的 release。".into(),
            ))
        }
    };
    let contexts = shared.backend.kube_contexts().await;
    let target = req.target(&contexts).map_err(blocked)?;
    if !shared.config_snapshot().is_env_allowed(&target.env) {
        return Err(blocked("目标集群的环境不在 MCP 允许范围内。".into()));
    }
    let scope = Scope::from_context(
        target.name.clone(),
        req.namespace.clone(),
        target.profile.clone(),
        target.connection_id.clone(),
    );
    let audit = format!(
        "helm {operation} · {} / {}{}",
        target.name,
        req.namespace,
        req.release
            .as_ref()
            .map(|r| format!(" / {r}"))
            .unwrap_or_default()
    );
    let page = shared
        .backend
        .helm_metadata(scope, req.release.clone())
        .await
        .map_err(|reason| (target.name.clone(), audit.clone(), false, reason))?;
    let current_contexts = shared.backend.kube_contexts().await;
    let current = req.target(&current_contexts).map_err(blocked)?;
    if current.connection_id != target.connection_id || current.profile != target.profile {
        return Err(blocked("Helm 查询期间连接已变更，请刷新集群来源。".into()));
    }
    if !shared.config_snapshot().is_env_allowed(&current.env) {
        return Err(blocked("Helm 查询期间环境授权已变更。".into()));
    }
    let mut response = json!({"context":target.name, "connectionId":target.connection_id,
        "namespace":req.namespace, "operation":operation, "release":req.release,
        "items":[], "limited":page.limited});
    let mut size = response.to_string().len();
    let mut rows = Vec::new();
    for item in page.items {
        size += item.to_string().len() + 1;
        if size > MAX_OUTPUT_BYTES {
            response["limited"] = Value::Bool(true);
            break;
        }
        rows.push(item);
    }
    response["items"] = Value::Array(rows);
    Ok((target.name.clone(), audit, response.to_string()))
}
