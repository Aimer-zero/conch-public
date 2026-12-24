//! Stdio and Streamable HTTP transports, tool discovery, and fail-closed audited execution
//! for external MCP servers.

use super::{
    is_forbidden_metadata_ip, is_loopback_url, validate_mcp_http_url, McpClientServer,
    McpRemoteTool, McpToolCallOutput, MAX_HTTP_BODY_BYTES, MAX_LINE_BYTES, PROTOCOL_VERSION,
    RPC_TIMEOUT,
};
use crate::{redact::redact_sensitive, store::Store};
use serde_json::{json, Value};
use std::{net::IpAddr, process::Stdio, sync::Mutex};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

pub(super) fn sanitize_ident(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    let trimmed = out.trim_matches('_');
    if trimmed.is_empty() {
        "server".into()
    } else {
        trimmed.chars().take(40).collect()
    }
}

pub fn redact_json_strings(val: &Value) -> Value {
    match val {
        Value::String(s) => Value::String(redact_sensitive(s)),
        Value::Array(arr) => Value::Array(arr.iter().map(redact_json_strings).collect()),
        Value::Object(map) => {
            let mut out = serde_json::Map::with_capacity(map.len());
            for (k, v) in map {
                out.insert(k.clone(), redact_json_strings(v));
            }
            Value::Object(out)
        }
        other => other.clone(),
    }
}

fn extract_rpc_result(resp: &Value, expected_id: i64) -> Result<Option<Value>, String> {
    if resp.get("id").and_then(Value::as_i64) != Some(expected_id) {
        return Ok(None);
    }
    if let Some(err) = resp.get("error").filter(|v| !v.is_null()) {
        let msg = err
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("MCP 远端返回错误");
        return Err(format!("MCP RPC 错误：{}", redact_sensitive(msg)));
    }
    Ok(Some(resp.get("result").cloned().unwrap_or(Value::Null)))
}

pub(super) fn parse_sse_rpc_body(body: &str, expected_id: i64) -> Result<Value, String> {
    let mut data_buf = String::new();
    let mut last_match: Option<Value> = None;
    let flush = |buf: &mut String, last: &mut Option<Value>| -> Result<(), String> {
        let trimmed = buf.trim();
        if trimmed.is_empty() {
            buf.clear();
            return Ok(());
        }
        if let Ok(v) = serde_json::from_str::<Value>(trimmed) {
            if let Some(res) = extract_rpc_result(&v, expected_id)? {
                *last = Some(res);
            }
        }
        buf.clear();
        Ok(())
    };
    for line in body.lines() {
        let line = line.trim_end_matches('\r');
        if line.is_empty() {
            flush(&mut data_buf, &mut last_match)?;
        } else if let Some(rest) = line.strip_prefix("data:") {
            if !data_buf.is_empty() {
                data_buf.push('\n');
            }
            data_buf.push_str(rest.trim_start());
        }
    }
    flush(&mut data_buf, &mut last_match)?;
    last_match.ok_or_else(|| "MCP SSE 响应中未找到匹配的 JSON-RPC 结果".into())
}

async fn read_rpc_response_line<R: tokio::io::AsyncBufRead + Unpin>(
    reader: &mut R,
    expected_id: i64,
) -> Result<Value, String> {
    let mut buf = Vec::new();
    for _ in 0..256 {
        buf.clear();
        let n = reader
            .read_until(b'\n', &mut buf)
            .await
            .map_err(|e| format!("读取 MCP stdio 输出失败：{e}"))?;
        if n == 0 {
            return Err("MCP stdio 进程提前关闭了输出流".into());
        }
        if buf.len() > MAX_LINE_BYTES {
            return Err("MCP stdio 单行响应超过 2 MiB 限制".into());
        }
        let line = String::from_utf8_lossy(&buf);
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(v) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        if let Some(result) = extract_rpc_result(&v, expected_id)? {
            return Ok(result);
        }
    }
    Err("读取 MCP stdio 响应超时或超出消息数量限制".into())
}

pub async fn stdio_rpc(
    server: &McpClientServer,
    method: &str,
    params: Value,
) -> Result<Value, String> {
    if server.command.trim().is_empty() {
        return Err("MCP stdio 命令不能为空".into());
    }
    tokio::time::timeout(RPC_TIMEOUT, async {
        let mut cmd = tokio::process::Command::new(&server.command);
        cmd.args(&server.args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .env_clear();
        for base_var in [
            "PATH",
            "HOME",
            "USER",
            "LOGNAME",
            "SHELL",
            "LANG",
            "LC_ALL",
            "LC_CTYPE",
            "TMPDIR",
            "TEMP",
            "TMP",
            "SystemRoot",
            "USERPROFILE",
            "APPDATA",
            "LOCALAPPDATA",
        ] {
            if let Ok(val) = std::env::var(base_var) {
                cmd.env(base_var, val);
            }
        }
        for key in &server.env_keys {
            if let Ok(val) = std::env::var(key) {
                cmd.env(key, val);
            }
        }
        let mut child = cmd
            .spawn()
            .map_err(|e| format!("启动 MCP stdio 进程失败：{e}"))?;
        let mut stdin = child
            .stdin
            .take()
            .ok_or_else(|| "无法打开 MCP 子进程 stdin".to_string())?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| "无法打开 MCP 子进程 stdout".to_string())?;
        let mut reader = BufReader::new(stdout);

        let init_req = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": PROTOCOL_VERSION,
                "capabilities": {},
                "clientInfo": { "name": "conch", "version": env!("CARGO_PKG_VERSION") }
            }
        });
        let mut init_line = serde_json::to_string(&init_req).map_err(|e| e.to_string())?;
        init_line.push('\n');
        stdin
            .write_all(init_line.as_bytes())
            .await
            .map_err(|e| format!("写入 initialize 失败：{e}"))?;
        stdin.flush().await.map_err(|e| e.to_string())?;
        let _init_res = read_rpc_response_line(&mut reader, 1).await?;

        let notif = "{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\",\"params\":{}}\n";
        stdin
            .write_all(notif.as_bytes())
            .await
            .map_err(|e| format!("写入 initialized 通知失败：{e}"))?;
        stdin.flush().await.map_err(|e| e.to_string())?;

        let call_req = json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": method,
            "params": params,
        });
        let mut call_line = serde_json::to_string(&call_req).map_err(|e| e.to_string())?;
        call_line.push('\n');
        stdin
            .write_all(call_line.as_bytes())
            .await
            .map_err(|e| format!("写入 {method} 请求失败：{e}"))?;
        stdin.flush().await.map_err(|e| e.to_string())?;

        let res = read_rpc_response_line(&mut reader, 2).await?;
        drop(stdin);
        let _ = child.kill().await;
        Ok(res)
    })
    .await
    .map_err(|_| "MCP stdio 请求超时（15s）".to_string())?
}

async fn post_http_jsonrpc(
    client: &reqwest::Client,
    url: &str,
    auth_token: Option<&str>,
    session_id: Option<&str>,
    payload: &Value,
    expected_id: Option<i64>,
) -> Result<(Option<String>, Value), String> {
    let mut req = client
        .post(url)
        .header("Content-Type", "application/json")
        .header("Accept", "application/json, text/event-stream")
        .json(payload);
    if let Some(tok) = auth_token.filter(|s| !s.trim().is_empty()) {
        req = req.bearer_auth(tok.trim());
    }
    if let Some(sid) = session_id.filter(|s| !s.trim().is_empty()) {
        req = req.header("Mcp-Session-Id", sid);
    }
    let resp = req
        .send()
        .await
        .map_err(|e| format!("MCP HTTP 请求失败：{e}"))?;
    let status = resp.status();
    let new_sid = resp
        .headers()
        .get("mcp-session-id")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let content_type = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();
    let bytes = resp
        .bytes()
        .await
        .map_err(|e| format!("读取 MCP HTTP 响应失败：{e}"))?;
    if bytes.len() > MAX_HTTP_BODY_BYTES {
        return Err("MCP HTTP 响应超过 4 MiB 限制".into());
    }
    if !status.is_success() {
        return Err(format!("MCP HTTP 返回错误状态 {}", status.as_u16()));
    }
    let Some(id) = expected_id else {
        return Ok((new_sid, Value::Null));
    };
    let text = String::from_utf8_lossy(&bytes);
    let trimmed = text.trim();
    if content_type.contains("text/event-stream")
        || trimmed.starts_with("event:")
        || trimmed.starts_with("data:")
    {
        let res = parse_sse_rpc_body(trimmed, id)?;
        Ok((new_sid, res))
    } else {
        let v: Value =
            serde_json::from_str(trimmed).map_err(|e| format!("解析 MCP JSON 响应失败：{e}"))?;
        let res = extract_rpc_result(&v, id)?
            .ok_or_else(|| "MCP JSON 响应缺少匹配的 id".to_string())?;
        Ok((new_sid, res))
    }
}

pub async fn http_rpc(
    url: &str,
    auth_token: Option<&str>,
    method: &str,
    params: Value,
) -> Result<Value, String> {
    let clean_url = validate_mcp_http_url(url)?;
    if let Ok(parsed) = reqwest::Url::parse(&clean_url) {
        if let (Some(host), Some(port)) = (parsed.host_str(), parsed.port_or_known_default()) {
            if host.trim_matches(&['[', ']'][..]).parse::<IpAddr>().is_err() {
                if let Ok(addrs) = tokio::net::lookup_host((host, port)).await {
                    for addr in addrs {
                        if is_forbidden_metadata_ip(addr.ip()) {
                            return Err("MCP 主机名解析到受保护的链路本地/元数据地址（SSRF 防护）".into());
                        }
                    }
                }
            }
        }
    }
    let mut builder = reqwest::Client::builder()
        .timeout(RPC_TIMEOUT)
        .redirect(reqwest::redirect::Policy::none());
    if is_loopback_url(&clean_url) {
        builder = builder.no_proxy();
    }
    let client = builder
        .build()
        .map_err(|e| format!("初始化 MCP HTTP 客户端失败：{e}"))?;

    tokio::time::timeout(RPC_TIMEOUT, async {
        let init_req = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": PROTOCOL_VERSION,
                "capabilities": {},
                "clientInfo": { "name": "conch", "version": env!("CARGO_PKG_VERSION") }
            }
        });
        let (sid, _) =
            post_http_jsonrpc(&client, &clean_url, auth_token, None, &init_req, Some(1)).await?;
        let notif = json!({
            "jsonrpc": "2.0",
            "method": "notifications/initialized",
            "params": {}
        });
        let _ =
            post_http_jsonrpc(&client, &clean_url, auth_token, sid.as_deref(), &notif, None).await;
        let req = json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": method,
            "params": params,
        });
        let (_, result) =
            post_http_jsonrpc(&client, &clean_url, auth_token, sid.as_deref(), &req, Some(2))
                .await?;
        Ok(result)
    })
    .await
    .map_err(|_| "MCP HTTP 请求超时（15s）".to_string())?
}

async fn execute_rpc(
    server: &McpClientServer,
    auth_token: Option<&str>,
    method: &str,
    params: Value,
) -> Result<Value, String> {
    match server.transport.as_str() {
        "stdio" => stdio_rpc(server, method, params).await,
        "http" => http_rpc(&server.url, auth_token, method, params).await,
        other => Err(format!("不支持的 MCP 传输类型：{other}")),
    }
}

pub async fn discover_server_tools(
    server: &McpClientServer,
    auth_token: Option<&str>,
) -> Result<Vec<McpRemoteTool>, String> {
    let result = execute_rpc(server, auth_token, "tools/list", json!({})).await?;
    let tools = result
        .get("tools")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let ns_prefix = sanitize_ident(&server.name);
    let mut out = Vec::with_capacity(tools.len());
    for t in tools {
        let Some(tool_name) = t
            .get("name")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let description = redact_sensitive(t.get("description").and_then(Value::as_str).unwrap_or(""));
        let input_schema = t
            .get("inputSchema")
            .cloned()
            .unwrap_or_else(|| json!({"type": "object", "properties": {}}));
        let remote_hint = t
            .get("annotations")
            .and_then(|a| a.get("readOnlyHint"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let in_allowlist = server.readonly_tools.iter().any(|x| x == tool_name);
        out.push(McpRemoteTool {
            server_id: server.id.clone(),
            server_name: server.name.clone(),
            tool_name: tool_name.to_string(),
            namespaced_name: format!("mcp__{ns_prefix}__{}", sanitize_ident(tool_name)),
            description,
            input_schema,
            read_only_hint: in_allowlist || remote_hint,
            session_approved: false,
        });
    }
    Ok(out)
}

fn format_tool_call_content(result: &Value) -> (String, bool) {
    let is_error = result.get("isError").and_then(Value::as_bool).unwrap_or(false);
    if let Some(items) = result.get("content").and_then(Value::as_array) {
        let mut parts = Vec::new();
        for item in items {
            if let Some(text) = item.get("text").and_then(Value::as_str) {
                parts.push(text.to_string());
            } else {
                parts.push(item.to_string());
            }
        }
        return (redact_sensitive(&parts.join("\n")), is_error);
    }
    (redact_sensitive(&result.to_string()), is_error)
}

pub async fn call_server_tool(
    store: &Mutex<Store>,
    server: &McpClientServer,
    auth_token: Option<&str>,
    tool_name: &str,
    arguments: Value,
    approved: bool,
) -> Result<McpToolCallOutput, String> {
    if !server.enabled {
        return Err(format!("MCP 服务器「{}」已禁用", server.name));
    }
    let clean_tool = tool_name.trim();
    if clean_tool.is_empty() || clean_tool.len() > 256 {
        return Err("MCP 工具名称无效".into());
    }
    let redacted_args = redact_json_strings(&arguments);
    let args_preview: String = serde_json::to_string(&redacted_args)
        .unwrap_or_else(|_| "{}".into())
        .chars()
        .take(500)
        .collect();
    let audit_cmd = format!("mcp_client:{}:{clean_tool} {args_preview}", server.name);
    let audit_reason = format!("external MCP server '{}' ({})", server.name, server.transport);

    let is_readonly_allowed = server.readonly_tools.iter().any(|t| t == clean_tool);
    if !is_readonly_allowed && !approved {
        if let Ok(s) = store.lock() {
            let _ = s.audit_add(0, &audit_cmd, "denied", &audit_reason, "blocked");
        }
        return Err(format!(
            "外部 MCP 工具「{}:{}」不在只读白名单中，必须经人工审批后方可执行",
            server.name, clean_tool
        ));
    }

    let level = if is_readonly_allowed { "safe" } else { "cautious" };
    let rpc_res = execute_rpc(
        server,
        auth_token,
        "tools/call",
        json!({ "name": clean_tool, "arguments": redacted_args }),
    )
    .await;

    match rpc_res {
        Ok(val) => {
            let (content, is_error) = format_tool_call_content(&val);
            let ok = !is_error;
            if let Ok(s) = store.lock() {
                let _ = s.audit_add(
                    0,
                    &audit_cmd,
                    level,
                    &audit_reason,
                    if ok { "succeeded" } else { "failed" },
                );
            }
            Ok(McpToolCallOutput {
                ok,
                content,
                is_error,
                server_name: server.name.clone(),
                tool_name: clean_tool.to_string(),
            })
        }
        Err(err) => {
            if let Ok(s) = store.lock() {
                let _ = s.audit_add(0, &audit_cmd, level, &format!("{audit_reason} · {err}"), "error");
            }
            Err(err)
        }
    }
}
