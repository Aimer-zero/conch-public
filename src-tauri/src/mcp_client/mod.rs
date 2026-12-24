//! Conch Agent as an External MCP Client (stdio & Streamable HTTP transports).
//!
//! Security guarantees:
//! - Auth tokens live exclusively in the OS Keychain under `mcp_client::<id>` via `spawn_blocking`.
//! - `env_keys` stores variable names only (rejects `=`), never secret values in SQLite.
//! - HTTP transport rejects SSRF metadata IPs/hostnames and disables HTTP redirects.
//! - Tool calls fail closed when `!readonly_tools.contains(tool)` AND `!approved`.

pub mod remote_assist;
mod transport;

pub use remote_assist::*;
pub use transport::{
    call_server_tool, discover_server_tools, http_rpc, redact_json_strings, stdio_rpc,
};

use crate::{secrets, store::Store};
use rusqlite::params;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    net::{IpAddr, Ipv4Addr, Ipv6Addr},
    sync::{
        atomic::{AtomicU64, Ordering},
        Mutex,
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tauri::State;

pub(super) const RPC_TIMEOUT: Duration = Duration::from_secs(15);
pub(super) const MAX_LINE_BYTES: usize = 2 * 1024 * 1024;
pub(super) const MAX_HTTP_BODY_BYTES: usize = 4 * 1024 * 1024;
pub(super) const PROTOCOL_VERSION: &str = "2025-03-26";

fn default_true() -> bool {
    true
}

fn now_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn next_mcp_server_id() -> String {
    static SEQ: AtomicU64 = AtomicU64::new(1);
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    format!("mcp-cli-{now:x}-{}", SEQ.fetch_add(1, Ordering::Relaxed))
}

pub fn token_secret_key(id: &str) -> String {
    format!("mcp_client::{id}")
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpClientServer {
    pub id: String,
    pub name: String,
    pub transport: String,
    pub command: String,
    pub args: Vec<String>,
    pub env_keys: Vec<String>,
    pub url: String,
    pub enabled: bool,
    pub readonly_tools: Vec<String>,
    pub require_approval: bool,
    pub has_auth_token: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpClientServerInput {
    #[serde(default)]
    pub id: Option<String>,
    pub name: String,
    pub transport: String,
    #[serde(default)]
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env_keys: Vec<String>,
    #[serde(default)]
    pub url: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub readonly_tools: Vec<String>,
    #[serde(default = "default_true")]
    pub require_approval: bool,
    #[serde(default)]
    pub auth_token: Option<String>,
    #[serde(default)]
    pub clear_auth_token: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpRemoteTool {
    pub server_id: String,
    pub server_name: String,
    pub tool_name: String,
    pub namespaced_name: String,
    pub description: String,
    pub input_schema: Value,
    pub read_only_hint: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub session_approved: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpToolCallOutput {
    pub ok: bool,
    pub content: String,
    pub is_error: bool,
    pub server_name: String,
    pub tool_name: String,
}

pub fn ensure_schema(store: &Store) -> Result<(), String> {
    store
        .conn
        .execute_batch(
            "CREATE TABLE IF NOT EXISTS mcp_client_servers(
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                transport TEXT NOT NULL,
                command TEXT NOT NULL DEFAULT '',
                args_json TEXT NOT NULL DEFAULT '[]',
                env_keys_json TEXT NOT NULL DEFAULT '[]',
                url TEXT NOT NULL DEFAULT '',
                enabled INTEGER NOT NULL DEFAULT 1,
                readonly_tools_json TEXT NOT NULL DEFAULT '[]',
                require_approval INTEGER NOT NULL DEFAULT 1,
                created_at INTEGER NOT NULL,
                updated_at INTEGER NOT NULL
            );",
        )
        .map_err(|e| e.to_string())
}

pub(super) fn is_forbidden_metadata_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_forbidden_ipv4(v4),
        IpAddr::V6(v6) => is_forbidden_ipv6(v6),
    }
}

fn is_forbidden_ipv4(v4: Ipv4Addr) -> bool {
    let oct = v4.octets();
    v4.is_link_local()
        || v4.is_unspecified()
        || v4.is_multicast()
        || v4.is_broadcast()
        || oct == [100, 100, 100, 200]
}

fn is_forbidden_ipv6(v6: Ipv6Addr) -> bool {
    if let Some(mapped) = v6.to_ipv4_mapped() {
        return is_forbidden_ipv4(mapped);
    }
    let seg0 = v6.segments()[0];
    let is_link_local = (seg0 & 0xffc0) == 0xfe80;
    v6.is_unspecified() || is_link_local || v6.is_multicast()
}

pub fn validate_mcp_http_url(raw: &str) -> Result<String, String> {
    let clean = raw.trim();
    if clean.is_empty() || clean.len() > 2048 || clean.chars().any(char::is_control) {
        return Err("MCP HTTP URL 无效".into());
    }
    let parsed = reqwest::Url::parse(clean).map_err(|_| "MCP HTTP URL 格式无效".to_string())?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err("MCP HTTP URL 仅支持 http:// 或 https://".into());
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err("MCP HTTP URL 不允许包含嵌入式凭据".into());
    }
    let host = parsed
        .host_str()
        .filter(|h| !h.is_empty())
        .ok_or_else(|| "MCP HTTP URL 缺少有效主机名".to_string())?;
    let lower_host = host.trim_end_matches('.').to_ascii_lowercase();
    if matches!(
        lower_host.as_str(),
        "metadata.google.internal"
            | "metadata.goog"
            | "metadata"
            | "instance-data"
            | "metadata.azure.com"
    ) || lower_host.ends_with(".metadata.google.internal")
        || lower_host.starts_with("169.254.")
    {
        return Err("拒绝访问云元数据地址（SSRF 防护）".into());
    }
    if parsed.host().is_none() {
        return Err("MCP HTTP URL 缺少有效主机名".into());
    }
    if let Ok(ip) = host.trim_matches(&['[', ']'][..]).parse::<IpAddr>() {
        if is_forbidden_metadata_ip(ip) {
            return Err("拒绝访问链路本地或云元数据 IP（SSRF 防护）".into());
        }
    }
    Ok(clean.to_string())
}

pub(super) fn is_loopback_url(url: &str) -> bool {
    reqwest::Url::parse(url)
        .ok()
        .and_then(|u| u.host_str().map(str::to_ascii_lowercase))
        .is_some_and(|h| matches!(h.as_str(), "127.0.0.1" | "localhost" | "[::1]" | "::1"))
}

fn validate_server_input(input: &McpClientServerInput) -> Result<(), String> {
    let name = input.name.trim();
    if name.is_empty() || name.len() > 120 || name.chars().any(char::is_control) {
        return Err("MCP 服务器名称无效".into());
    }
    match input.transport.trim() {
        "stdio" => {
            let cmd = input.command.trim();
            if cmd.is_empty() || cmd.len() > 1024 || cmd.chars().any(char::is_control) {
                return Err("stdio 传输必须指定有效的可执行命令".into());
            }
            if input.args.len() > 64
                || input
                    .args
                    .iter()
                    .any(|a| a.len() > 4096 || a.chars().any(char::is_control))
            {
                return Err("stdio 命令参数数量或内容无效".into());
            }
            for key in &input.env_keys {
                let k = key.trim();
                if k.is_empty()
                    || k.len() > 128
                    || k.contains('=')
                    || !k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                {
                    return Err(format!("环境变量名「{key}」无效（仅允许变量名，不得包含 = 或值）"));
                }
            }
        }
        "http" => {
            validate_mcp_http_url(&input.url)?;
        }
        other => {
            return Err(format!("不支持的 MCP 传输类型「{other}」（仅支持 stdio 或 http）"));
        }
    }
    if input.readonly_tools.len() > 256 {
        return Err("只读工具白名单最多 256 项".into());
    }
    Ok(())
}

fn row_to_server(r: &rusqlite::Row<'_>) -> rusqlite::Result<McpClientServer> {
    let args_raw: String = r.get(4)?;
    let env_raw: String = r.get(5)?;
    let ro_raw: String = r.get(8)?;
    Ok(McpClientServer {
        id: r.get(0)?,
        name: r.get(1)?,
        transport: r.get(2)?,
        command: r.get(3)?,
        args: serde_json::from_str(&args_raw).unwrap_or_default(),
        env_keys: serde_json::from_str(&env_raw).unwrap_or_default(),
        url: r.get(6)?,
        enabled: r.get::<_, i64>(7)? != 0,
        readonly_tools: serde_json::from_str(&ro_raw).unwrap_or_default(),
        require_approval: r.get::<_, i64>(9)? != 0,
        has_auth_token: false,
    })
}

pub fn store_list_servers(store: &Store) -> Result<Vec<McpClientServer>, String> {
    let mut st = store
        .conn
        .prepare(
            "SELECT id,name,transport,command,args_json,env_keys_json,url,enabled,readonly_tools_json,require_approval
             FROM mcp_client_servers ORDER BY created_at DESC, id DESC",
        )
        .map_err(|e| e.to_string())?;
    let rows = st.query_map([], row_to_server).map_err(|e| e.to_string())?;
    rows.collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())
}

pub fn store_get_server(store: &Store, id: &str) -> Result<Option<McpClientServer>, String> {
    use rusqlite::OptionalExtension;
    store
        .conn
        .query_row(
            "SELECT id,name,transport,command,args_json,env_keys_json,url,enabled,readonly_tools_json,require_approval
             FROM mcp_client_servers WHERE id=?1",
            [id.trim()],
            row_to_server,
        )
        .optional()
        .map_err(|e| e.to_string())
}

pub fn store_save_server(
    store: &Store,
    input: &McpClientServerInput,
) -> Result<McpClientServer, String> {
    validate_server_input(input)?;
    let id = input
        .id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.len() <= 80 && !s.chars().any(char::is_control))
        .map(str::to_owned)
        .unwrap_or_else(next_mcp_server_id);
    let now = now_unix_secs();
    let args_json = serde_json::to_string(&input.args).map_err(|e| e.to_string())?;
    let env_keys: Vec<String> = input
        .env_keys
        .iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    let env_keys_json = serde_json::to_string(&env_keys).map_err(|e| e.to_string())?;
    let ro_tools: Vec<String> = input
        .readonly_tools
        .iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    let ro_json = serde_json::to_string(&ro_tools).map_err(|e| e.to_string())?;
    let url = if input.transport.trim() == "http" {
        input.url.trim().to_string()
    } else {
        String::new()
    };
    let command = if input.transport.trim() == "stdio" {
        input.command.trim().to_string()
    } else {
        String::new()
    };
    store
        .conn
        .execute(
            "INSERT INTO mcp_client_servers(
                id,name,transport,command,args_json,env_keys_json,url,enabled,readonly_tools_json,require_approval,created_at,updated_at
             ) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12)
             ON CONFLICT(id) DO UPDATE SET
                name=excluded.name,
                transport=excluded.transport,
                command=excluded.command,
                args_json=excluded.args_json,
                env_keys_json=excluded.env_keys_json,
                url=excluded.url,
                enabled=excluded.enabled,
                readonly_tools_json=excluded.readonly_tools_json,
                require_approval=excluded.require_approval,
                updated_at=excluded.updated_at",
            params![
                id,
                input.name.trim(),
                input.transport.trim(),
                command,
                args_json,
                env_keys_json,
                url,
                i64::from(input.enabled),
                ro_json,
                i64::from(input.require_approval),
                now,
                now,
            ],
        )
        .map_err(|e| e.to_string())?;
    store_get_server(store, &id)?.ok_or_else(|| "保存 MCP 服务器后读取失败".into())
}

pub fn store_delete_server(store: &Store, id: &str) -> Result<bool, String> {
    let changed = store
        .conn
        .execute("DELETE FROM mcp_client_servers WHERE id=?1", [id.trim()])
        .map_err(|e| e.to_string())?;
    Ok(changed > 0)
}

async fn load_token_async(id: String) -> Option<String> {
    let key = token_secret_key(&id);
    tokio::task::spawn_blocking(move || secrets::get(&key).ok().flatten())
        .await
        .ok()
        .flatten()
        .filter(|s| !s.trim().is_empty())
}

#[tauri::command]
pub async fn mcp_client_list(
    state: State<'_, Mutex<Store>>,
) -> Result<Vec<McpClientServer>, String> {
    let mut servers = {
        let store = state.lock().map_err(|e| e.to_string())?;
        store_list_servers(&store)?
    };
    let ids: Vec<String> = servers.iter().map(|s| s.id.clone()).collect();
    let flags = tokio::task::spawn_blocking(move || {
        ids.into_iter()
            .map(|id| {
                secrets::get(&token_secret_key(&id))
                    .ok()
                    .flatten()
                    .is_some_and(|v| !v.trim().is_empty())
            })
            .collect::<Vec<_>>()
    })
    .await
    .map_err(|e| e.to_string())?;
    for (srv, has_tok) in servers.iter_mut().zip(flags) {
        srv.has_auth_token = has_tok;
    }
    Ok(servers)
}

#[tauri::command]
pub async fn mcp_client_save(
    state: State<'_, Mutex<Store>>,
    input: McpClientServerInput,
) -> Result<McpClientServer, String> {
    validate_server_input(&input)?;
    let is_new = input.id.as_deref().map(str::trim).unwrap_or("").is_empty();
    let mut saved = {
        let store = state.lock().map_err(|e| e.to_string())?;
        store_save_server(&store, &input)?
    };
    let key = token_secret_key(&saved.id);
    if input.clear_auth_token {
        let k = key.clone();
        tokio::task::spawn_blocking(move || secrets::delete(&k))
            .await
            .map_err(|e| e.to_string())??;
        saved.has_auth_token = false;
    } else if let Some(tok) = input
        .auth_token
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let k = key.clone();
        let val = tok.to_string();
        let res = tokio::task::spawn_blocking(move || secrets::set(&k, &val))
            .await
            .map_err(|e| e.to_string())?;
        if let Err(err) = res {
            if is_new {
                if let Ok(store) = state.lock() {
                    let _ = store_delete_server(&store, &saved.id);
                }
            }
            return Err(err);
        }
        saved.has_auth_token = true;
    } else {
        saved.has_auth_token = load_token_async(saved.id.clone()).await.is_some();
    }
    Ok(saved)
}

#[tauri::command]
pub async fn mcp_client_delete(state: State<'_, Mutex<Store>>, id: String) -> Result<(), String> {
    let trimmed = id.trim().to_string();
    {
        let store = state.lock().map_err(|e| e.to_string())?;
        store_delete_server(&store, &trimmed)?;
    }
    let key = token_secret_key(&trimmed);
    let _ = tokio::task::spawn_blocking(move || secrets::delete(&key)).await;
    Ok(())
}

#[tauri::command]
pub async fn mcp_client_discover(
    state: State<'_, Mutex<Store>>,
    id: String,
) -> Result<Vec<McpRemoteTool>, String> {
    let server = {
        let store = state.lock().map_err(|e| e.to_string())?;
        store_get_server(&store, &id)?.ok_or_else(|| "MCP 服务器不存在".to_string())?
    };
    let token = load_token_async(server.id.clone()).await;
    discover_server_tools(&server, token.as_deref()).await
}

#[tauri::command]
pub async fn mcp_client_list_all_tools(
    state: State<'_, Mutex<Store>>,
    assist: State<'_, RemoteAssistManager>,
) -> Result<Vec<McpRemoteTool>, String> {
    let servers: Vec<McpClientServer> = {
        let store = state.lock().map_err(|e| e.to_string())?;
        store_list_servers(&store)?
            .into_iter()
            .filter(|s| s.enabled)
            .collect()
    };
    let mut all = Vec::new();
    for srv in servers {
        let token = load_token_async(srv.id.clone()).await;
        if let Ok(tools) = discover_server_tools(&srv, token.as_deref()).await {
            all.extend(tools);
        }
    }
    all.extend(assist.list_mcp_tools().await);
    all.extend(crate::infra_mcp::list_agent_tools(&state));
    all.extend(crate::ops_engine::list_agent_tools());
    Ok(all)
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn mcp_client_call_tool(
    state: State<'_, Mutex<Store>>,
    mgr: State<'_, crate::pty::SessionManager>,
    profiles: State<'_, crate::kube::aks::Profiles>,
    assist: State<'_, RemoteAssistManager>,
    server_id: String,
    tool_name: String,
    arguments: Value,
    approved: bool,
) -> Result<McpToolCallOutput, String> {
    if server_id.trim() == REMOTE_ASSIST_SERVER_ID {
        return assist
            .call_tool(&state, &tool_name, arguments, approved)
            .await;
    }
    if server_id.trim() == crate::infra_mcp::INFRA_SERVER_ID {
        return crate::infra_mcp::call_agent_tool(&state, &tool_name, arguments).await;
    }
    if server_id.trim() == crate::ops_engine::OPS_SERVER_ID {
        return crate::ops_engine::call_agent_tool(&state, &mgr, &profiles, &tool_name, arguments)
            .await;
    }
    let server = {
        let store = state.lock().map_err(|e| e.to_string())?;
        store_get_server(&store, &server_id)?.ok_or_else(|| "MCP 服务器不存在".to_string())?
    };
    let token = load_token_async(server.id.clone()).await;
    call_server_tool(&state, &server, token.as_deref(), &tool_name, arguments, approved).await
}
