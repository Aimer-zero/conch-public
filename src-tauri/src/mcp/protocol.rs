//! Minimal, strictly hardened HTTP/1.1 + MCP 2025-03-26 Streamable HTTP transport.

use super::{constant_time_eq, proposals, resources, tools, McpConfig, ServerShared};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};
use tokio_util::sync::CancellationToken;

const PROTOCOL_VERSION: &str = "2025-03-26";
// 握手时告知各客户端如何查证问题，实际授权以调用时的策略为准。
const SERVER_INSTRUCTIONS: &str = concat!(
    "Conch local operations MCP server. For an authorized infrastructure incident ",
    "(API latency, server/Kubernetes/Docker errors, MongoDB, Redis or RabbitMQ issues), ",
    "call conch_inventory first to identify available, authorized assets and scope. ",
    "Use conch_system_triage for cross-layer incidents (set deep_diagnosis only when needed), ",
    "or conch_trace_diagnose for a particular slow/failed trace. ",
    "For missing evidence, use conch_db_connections and conch_db_query (SQL or MongoDB JSON), ",
    "conch_redis_query, conch_mq_inspect (queue statistics), or relevant logs/metrics tools. ",
    "Prefer these scoped tools to generic shell or computer interaction when they can answer the question. ",
    "If a tool returns an unavailable, unconfigured or denied result, report the evidence gap; ",
    "do not bypass the scope or invent data. Use another authorized method only if necessary. ",
    "Return evidence-backed cause candidates and uncertainty. ",
    "Conch enforces environment scope, read-only inspection defaults, opt-in human-approved ",
    "change proposals, redacted MCP Resources & SRE Prompts, and local SQLite auditing. ",
    "For Remote Assist, call conch_assist_nodes first and use only operations the node advertises. ",
    "Get customer-approved aliases via conch_assist_inspect (shared_resources). ",
    "Use conch_assist_exec_readonly for a permitted SSH check or conch_assist_exec_job for sampling. ",
    "conch_assist_propose_exec requests customer approval. Check its status before reporting execution. ",
    "Desktop input requires full MCP access and separate customer consent."
);
const MAX_HEADER_BYTES: usize = 16 * 1024;
const MAX_BODY_BYTES: usize = 256 * 1024;
const READ_TIMEOUT: Duration = Duration::from_secs(10);
const TOOL_TIMEOUT: Duration = Duration::from_secs(30);

trait HttpIo: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin {}
impl<T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin> HttpIo for T {}

pub(crate) async fn serve_loop(
    listener: TcpListener,
    shared: Arc<ServerShared>,
    cancel: CancellationToken,
) {
    serve_loop_with_tls(listener, shared, cancel, None).await;
}

pub(crate) async fn serve_loop_with_tls(
    listener: TcpListener,
    shared: Arc<ServerShared>,
    cancel: CancellationToken,
    tls: Option<tokio_rustls::TlsAcceptor>,
) {
    loop {
        tokio::select! {
            _ = cancel.cancelled() => break,
            accepted = listener.accept() => {
                let Ok((stream, _peer)) = accepted else { continue };
                let shared_conn = shared.clone();
                let tls = tls.clone();
                let cancel = cancel.clone();
                tokio::spawn(async move {
                    let serve = async move {
                        if let Some(acceptor) = tls {
                            let mut first = [0u8; 1];
                            if !matches!(tokio::time::timeout(READ_TIMEOUT, stream.peek(&mut first)).await, Ok(Ok(1))) {
                                return;
                            }
                            if first[0] == 0x16 {
                                if let Ok(Ok(stream)) = tokio::time::timeout(READ_TIMEOUT, acceptor.accept(stream)).await {
                                    let _ = handle_connection(stream, shared_conn).await;
                                }
                                return;
                            }
                        }
                        let _ = handle_connection(stream, shared_conn).await;
                    };
                    tokio::select! { _ = cancel.cancelled() => (), _ = serve => () }
                });
            }
        }
    }
}

struct HttpRequest {
    method: String,
    path: String,
    headers: HashMap<String, String>,
    body: Vec<u8>,
}

async fn ensure_chunk_bytes(
    stream: &mut impl HttpIo,
    raw: &mut Vec<u8>,
    cursor: usize,
    need_total: usize,
    tmp: &mut [u8; 4096],
) -> Result<(), (u16, &'static str)> {
    while raw.len() - cursor < need_total {
        let n = tokio::time::timeout(READ_TIMEOUT, stream.read(tmp))
            .await
            .map_err(|_| (408, "Request Timeout"))?
            .map_err(|_| (400, "Bad Request"))?;
        if n == 0 {
            return Err((400, "Incomplete Chunked Body"));
        }
        raw.extend_from_slice(&tmp[..n]);
        if raw.len() - cursor > MAX_BODY_BYTES + MAX_HEADER_BYTES {
            return Err((413, "Payload Too Large"));
        }
    }
    Ok(())
}

async fn read_chunked_body(
    stream: &mut impl HttpIo,
    mut raw: Vec<u8>,
) -> Result<Vec<u8>, (u16, &'static str)> {
    let mut decoded = Vec::new();
    let mut tmp = [0u8; 4096];
    let mut cursor = 0usize;

    loop {
        // Find chunk-size line terminated by CRLF.
        let line_end = loop {
            if let Some(rel) = raw[cursor..].windows(2).position(|w| w == b"\r\n") {
                break cursor + rel;
            }
            if raw.len() - cursor > 1024 {
                return Err((400, "Invalid Chunk Header"));
            }
            let n = tokio::time::timeout(READ_TIMEOUT, stream.read(&mut tmp))
                .await
                .map_err(|_| (408, "Request Timeout"))?
                .map_err(|_| (400, "Bad Request"))?;
            if n == 0 {
                return Err((400, "Incomplete Chunked Body"));
            }
            raw.extend_from_slice(&tmp[..n]);
        };

        let size_line =
            std::str::from_utf8(&raw[cursor..line_end]).map_err(|_| (400, "Invalid Chunk Size"))?;
        let hex_part = size_line
            .split(';')
            .next()
            .unwrap_or("")
            .trim();
        let chunk_size =
            usize::from_str_radix(hex_part, 16).map_err(|_| (400, "Invalid Chunk Size"))?;
        cursor = line_end + 2;

        if chunk_size == 0 {
            // Drain optional trailing headers ending with CRLF (or immediate empty CRLF).
            loop {
                if let Some(rel) = raw[cursor..].windows(2).position(|w| w == b"\r\n") {
                    if rel == 0 {
                        return Ok(decoded);
                    }
                    cursor += rel + 2;
                    continue;
                }
                let n = tokio::time::timeout(READ_TIMEOUT, stream.read(&mut tmp))
                    .await
                    .map_err(|_| (408, "Request Timeout"))?
                    .map_err(|_| (400, "Bad Request"))?;
                if n == 0 {
                    return Ok(decoded);
                }
                raw.extend_from_slice(&tmp[..n]);
                if raw.len() - cursor > MAX_HEADER_BYTES {
                    return Err((431, "Request Header Fields Too Large"));
                }
            }
        }

        if decoded.len().saturating_add(chunk_size) > MAX_BODY_BYTES {
            return Err((413, "Payload Too Large"));
        }
        ensure_chunk_bytes(stream, &mut raw, cursor, chunk_size + 2, &mut tmp).await?;
        if &raw[cursor + chunk_size..cursor + chunk_size + 2] != b"\r\n" {
            return Err((400, "Invalid Chunk Terminator"));
        }
        decoded.extend_from_slice(&raw[cursor..cursor + chunk_size]);
        cursor += chunk_size + 2;
        if cursor >= 16 * 1024 {
            raw.drain(..cursor);
            cursor = 0;
        }
    }
}

async fn read_request(stream: &mut impl HttpIo) -> Result<HttpRequest, (u16, &'static str)> {
    let mut buf = Vec::with_capacity(4096);
    let mut tmp = [0u8; 4096];
    let header_end;
    loop {
        if buf.len() > MAX_HEADER_BYTES {
            return Err((431, "Request Header Fields Too Large"));
        }
        let n = tokio::time::timeout(READ_TIMEOUT, stream.read(&mut tmp))
            .await
            .map_err(|_| (408, "Request Timeout"))?
            .map_err(|_| (400, "Bad Request"))?;
        if n == 0 {
            return Err((400, "Empty Request"));
        }
        buf.extend_from_slice(&tmp[..n]);
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            header_end = pos + 4;
            break;
        }
    }

    let head = std::str::from_utf8(&buf[..header_end - 4]).map_err(|_| (400, "Invalid UTF-8"))?;
    let mut lines = head.split("\r\n");
    let first = lines.next().ok_or((400, "Missing Request Line"))?;
    let mut parts = first.split_whitespace();
    let method = parts.next().ok_or((400, "Missing Method"))?.to_string();
    let raw_path = parts.next().ok_or((400, "Missing Path"))?;
    let path = raw_path.split('?').next().unwrap_or(raw_path).to_string();

    let mut headers = HashMap::new();
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }

    let body = if headers
        .get("transfer-encoding")
        .is_some_and(|v| v.to_ascii_lowercase().contains("chunked"))
    {
        read_chunked_body(stream, buf[header_end..].to_vec()).await?
    } else {
        let content_len = headers
            .get("content-length")
            .and_then(|v| v.parse::<usize>().ok())
            .unwrap_or(0);
        if content_len > MAX_BODY_BYTES {
            return Err((413, "Payload Too Large"));
        }

        let mut body = buf[header_end..].to_vec();
        while body.len() < content_len {
            let n = tokio::time::timeout(READ_TIMEOUT, stream.read(&mut tmp))
                .await
                .map_err(|_| (408, "Request Timeout"))?
                .map_err(|_| (400, "Bad Request"))?;
            if n == 0 {
                break;
            }
            body.extend_from_slice(&tmp[..n]);
            if body.len() > MAX_BODY_BYTES {
                return Err((413, "Payload Too Large"));
            }
        }
        body.truncate(content_len);
        body
    };

    Ok(HttpRequest {
        method,
        path,
        headers,
        body,
    })
}

fn is_loopback_host(host: &str) -> bool {
    let trimmed = host.trim().to_ascii_lowercase();
    if trimmed == "[::1]" || trimmed.starts_with("[::1]:") {
        return true;
    }
    let bare = trimmed.split_once(':').map(|(h, _)| h).unwrap_or(&trimmed);
    matches!(bare, "127.0.0.1" | "localhost")
}

fn is_allowed_origin(origin: &str) -> bool {
    let Ok(url) = reqwest::Url::parse(origin.trim()) else {
        return false;
    };
    if !matches!(url.scheme(), "http" | "https") {
        return false;
    }
    matches!(url.host_str(), Some("127.0.0.1" | "localhost" | "[::1]"))
}

async fn write_http(
    stream: &mut impl HttpIo,
    status: u16,
    reason: &str,
    extra_headers: &[(&str, &str)],
    body: &[u8],
) -> std::io::Result<()> {
    let mut head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n",
        body.len()
    );
    for (k, v) in extra_headers {
        head.push_str(&format!("{k}: {v}\r\n"));
    }
    head.push_str("\r\n");
    stream.write_all(head.as_bytes()).await?;
    if !body.is_empty() {
        stream.write_all(body).await?;
    }
    stream.flush().await
}

async fn write_json(
    stream: &mut impl HttpIo,
    status: u16,
    reason: &str,
    extra_headers: &[(&str, &str)],
    payload: &Value,
) -> std::io::Result<()> {
    let bytes = serde_json::to_vec(payload).unwrap_or_else(|_| b"{}".to_vec());
    write_http(stream, status, reason, extra_headers, &bytes).await
}

async fn handle_connection(mut stream: impl HttpIo, shared: Arc<ServerShared>) -> std::io::Result<()> {
    let req = match read_request(&mut stream).await {
        Ok(r) => r,
        Err((code, reason)) => {
            return write_json(
                &mut stream,
                code,
                reason,
                &[],
                &json!({ "error": reason }),
            )
            .await;
        }
    };

    // Anti DNS-rebinding: reject non-loopback Host headers.
    if let Some(host) = req.headers.get("host") {
        if !is_loopback_host(host) {
            return write_json(
                &mut stream,
                403,
                "Forbidden",
                &[],
                &json!({ "error": "Invalid Host header; loopback only" }),
            )
            .await;
        }
    }

    // Anti browser CSRF: reject any cross-origin browser requests.
    if let Some(origin) = req.headers.get("origin") {
        if !origin.trim().is_empty() && !is_allowed_origin(origin) {
            return write_json(
                &mut stream,
                403,
                "Forbidden",
                &[],
                &json!({ "error": "Cross-origin requests are not allowed" }),
            )
            .await;
        }
    }

    if req.path == "/health" && req.method == "GET" {
        let mode = shared.config_snapshot().mode();
        return write_json(
            &mut stream,
            200,
            "OK",
            &[],
            &json!({ "ok": true, "service": "conch-mcp", "mode": mode, "version": env!("CARGO_PKG_VERSION") }),
        )
        .await;
    }

    if req.path != "/mcp" {
        return write_json(
            &mut stream,
            404,
            "Not Found",
            &[],
            &json!({ "error": "Endpoint not found; use POST /mcp" }),
        )
        .await;
    }

    // Mandatory constant-time Bearer token authentication on /mcp.
    let provided = req
        .headers
        .get("authorization")
        .and_then(|v| v.strip_prefix("Bearer ").or_else(|| v.strip_prefix("bearer ")))
        .map(str::trim)
        .unwrap_or("");
    if !constant_time_eq(provided.as_bytes(), shared.token.as_bytes()) {
        return write_json(
            &mut stream,
            401,
            "Unauthorized",
            &[("WWW-Authenticate", "Bearer realm=\"conch-mcp\"")],
            &json!({
                "jsonrpc": "2.0",
                "id": Value::Null,
                "error": { "code": -32001, "message": "Unauthorized: missing or invalid Bearer token" }
            }),
        )
        .await;
    }

    match req.method.as_str() {
        "DELETE" => write_http(&mut stream, 200, "OK", &[], b"{}").await,
        "GET" => {
            write_json(
                &mut stream,
                405,
                "Method Not Allowed",
                &[("Allow", "POST, DELETE")],
                &json!({ "error": "Server does not open unsolicited SSE streams; use POST /mcp" }),
            )
            .await
        }
        "POST" => {
            let scoped = narrow_shared_for_request(&shared, &req.headers);
            handle_rpc(&mut stream, scoped, &req.body).await
        }
        _ => {
            write_json(
                &mut stream,
                405,
                "Method Not Allowed",
                &[("Allow", "POST, DELETE")],
                &json!({ "error": "Method not allowed" }),
            )
            .await
        }
    }
}

/// Strictly narrow `shared.config.allowed_envs` and/or `access_level` when a local loopback
/// Desktop Bridge caller sends `X-Conch-Scope-Envs` / `X-Conch-Access-Level` (intersection only —
/// can NEVER widen beyond `shared`'s own config).
fn narrow_shared_for_request(
    shared: &Arc<ServerShared>,
    headers: &HashMap<String, String>,
) -> Arc<ServerShared> {
    let raw_envs = headers.get("x-conch-scope-envs");
    let raw_level = headers.get("x-conch-access-level");
    if raw_envs.is_none() && raw_level.is_none() {
        return Arc::clone(shared);
    }
    let mut cfg = shared.config_snapshot();
    if let Some(raw) = raw_envs {
        let requested: Vec<String> = raw
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| McpConfig::normalize_scope_env(s).to_string())
            .collect();
        cfg.allowed_envs
            .retain(|env| requested.iter().any(|r| r == env));
    }
    if let Some(raw) = raw_level {
        let req_norm = McpConfig::normalize_access_level(raw);
        if McpConfig::access_level_rank(req_norm) < McpConfig::access_level_rank(&cfg.access_level) {
            cfg.access_level = req_norm.to_string();
        }
    }
    Arc::new(ServerShared {
        token: shared.token.clone(),
        config: Arc::new(Mutex::new(cfg)),
        proposals: Arc::clone(&shared.proposals),
        jobs: Arc::clone(&shared.jobs),
        read_concurrency: Arc::clone(&shared.read_concurrency),
        proposal_concurrency: Arc::clone(&shared.proposal_concurrency),
        requests_total: Arc::clone(&shared.requests_total),
        blocked_total: Arc::clone(&shared.blocked_total),
        next_log_id: Arc::clone(&shared.next_log_id),
        logs: Arc::clone(&shared.logs),
        backend: Arc::clone(&shared.backend),
    })
}

async fn handle_rpc(
    stream: &mut impl HttpIo,
    shared: Arc<ServerShared>,
    body: &[u8],
) -> std::io::Result<()> {
    let payload: Value = match serde_json::from_slice(body) {
        Ok(v) => v,
        Err(_) => {
            return write_json(
                stream,
                400,
                "Bad Request",
                &[],
                &json!({
                    "jsonrpc": "2.0",
                    "id": Value::Null,
                    "error": { "code": -32700, "message": "Parse error: invalid JSON" }
                }),
            )
            .await;
        }
    };

    if !payload.is_object() {
        return write_json(
            stream,
            400,
            "Bad Request",
            &[],
            &json!({
                "jsonrpc": "2.0",
                "id": Value::Null,
                "error": { "code": -32600, "message": "Invalid Request: expected JSON object" }
            }),
        )
        .await;
    }

    match dispatch_rpc_value(&shared, payload).await {
        Some(response) => write_json(stream, 200, "OK", &[], &response).await,
        None => write_http(stream, 202, "Accepted", &[], b"").await,
    }
}

/// Transport-agnostic MCP 2.0 JSON-RPC dispatcher shared by Streamable HTTP and headless stdio.
/// Returns `None` for JSON-RPC notifications (no `id` or `notifications/*`).
pub(crate) async fn dispatch_rpc_value(
    shared: &Arc<ServerShared>,
    payload: Value,
) -> Option<Value> {
    let Some(obj) = payload.as_object() else {
        return Some(json!({
            "jsonrpc": "2.0",
            "id": Value::Null,
            "error": { "code": -32600, "message": "Invalid Request: expected JSON object" }
        }));
    };

    let method = obj.get("method").and_then(Value::as_str).unwrap_or("");
    let id = obj.get("id").cloned();
    let params = obj.get("params").cloned().unwrap_or(Value::Null);

    // JSON-RPC notification (no id): no response payload.
    if id.is_none() || method.starts_with("notifications/") {
        return None;
    }
    let id = id.unwrap_or(Value::Null);

    let response = match method {
        "initialize" => json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": {
                "protocolVersion": PROTOCOL_VERSION,
                "capabilities": {
                    "tools": { "listChanged": false },
                    "resources": { "subscribe": false, "listChanged": false },
                    "prompts": { "listChanged": false }
                },
                "serverInfo": {
                    "name": "conch",
                    "version": env!("CARGO_PKG_VERSION")
                },
                "instructions": SERVER_INSTRUCTIONS
            }
        }),
        "ping" => json!({ "jsonrpc": "2.0", "id": id, "result": {} }),
        "tools/list" => {
            let cfg = shared.config_snapshot();
            json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": { "tools": tools::tool_definitions_for_config(&cfg) }
            })
        }
        "resources/list" => json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": resources::list_resources()
        }),
        "resources/read" => {
            let uri = params
                .get("uri")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim();
            if uri.is_empty() {
                json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "error": { "code": -32602, "message": "Missing resource uri" }
                })
            } else {
                match resources::read_resource(shared, uri).await {
                    Ok(res) => json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": res
                    }),
                    Err((code, message)) => json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "error": { "code": code, "message": message }
                    }),
                }
            }
        }
        "prompts/list" => json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": resources::list_prompts(shared)
        }),
        "prompts/get" => {
            let prompt_name = params
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim();
            let arguments = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            if prompt_name.is_empty() {
                json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "error": { "code": -32602, "message": "Missing prompt name" }
                })
            } else {
                match resources::get_prompt(shared, prompt_name, &arguments) {
                    Ok(res) => json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": res
                    }),
                    Err((code, message)) => json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "error": { "code": code, "message": message }
                    }),
                }
            }
        }
        "tools/call" => {
            let tool_name = params
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim();
            let arguments = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            if tool_name.is_empty() {
                json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "error": { "code": -32602, "message": "Missing tool name" }
                })
            } else {
                let local_proposal = proposals::is_proposal_tool(tool_name);
                let is_proposal = local_proposal || tool_name == super::assist::PROPOSE_EXEC;
                let permit = if is_proposal {
                    shared
                        .proposal_concurrency
                        .clone()
                        .try_acquire_owned()
                        .ok()
                } else {
                    tokio::time::timeout(
                        Duration::from_secs(10),
                        shared.read_concurrency.clone().acquire_owned(),
                    )
                    .await
                    .ok()
                    .and_then(Result::ok)
                };
                match permit {
                    None => json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {
                            "content": [{
                                "type": "text",
                                "text": if is_proposal {
                                    "并发 MCP 变更提案过多（上限 4 路），请稍后重试。"
                                } else {
                                    "并发 MCP 只读工具调用排队超时（上限 12 路），请稍后重试。"
                                }
                            }],
                            "isError": true
                        }
                    }),
                    Some(_permit) => {
                        if local_proposal {
                            // Proposal tools manage independent human-approval wait and post-approval execution budgets.
                            let res = tools::call_tool(shared, tool_name, &arguments).await;
                            json!({
                                "jsonrpc": "2.0",
                                "id": id,
                                "result": {
                                    "content": [{ "type": "text", "text": res.text }],
                                    "isError": res.is_error
                                }
                            })
                        } else {
                            let timeout = if super::assist::is_assist_tool(tool_name) {
                                Duration::from_secs(85)
                            } else if crate::ops_engine::is_ops_engine_tool(tool_name) {
                                Duration::from_secs(75)
                            } else {
                                TOOL_TIMEOUT
                            };
                            let outcome = tokio::time::timeout(
                                timeout,
                                tools::call_tool(shared, tool_name, &arguments),
                            )
                            .await;
                            match outcome {
                                Ok(res) => {
                                    let content = if res.is_error {
                                        Ok(json!([{"type":"text","text":res.text}]))
                                    } else { super::assist::content_blocks(tool_name,&arguments,&res.text) };
                                    match content {
                                        Ok(content) => {
                                            let mut result = json!({"content":content, "isError":res.is_error});
                                            // 旧客户端和桌面桥接仍读文本块，新客户端可直接取结构化的游标和轮询号。
                                            if !res.is_error && super::assist::is_exec_tool(tool_name) {
                                                if let Ok(value) = serde_json::from_str::<Value>(&res.text) {
                                                    result["structuredContent"] = value;
                                                }
                                            }
                                            json!({"jsonrpc":"2.0", "id":id, "result":result})
                                        }
                                        Err(e) => json!({"jsonrpc":"2.0", "id":id, "result":{"content":[{"type":"text","text":e}],"isError":true}}),
                                    }
                                }
                                Err(_) => {
                                    let secs = timeout.as_secs();
                                    shared.push_log(tool_name, "-", false, timeout.as_millis() as u64, &format!("工具执行超时（{secs}s）"));
                                    json!({
                                        "jsonrpc": "2.0",
                                        "id": id,
                                        "result": {
                                            "content": [{ "type": "text", "text": format!("MCP 工具调用超时（{secs}s）。") }],
                                            "isError": true
                                        }
                                    })
                                }
                            }
                        }
                    }
                }
            }
        }
        _ => json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": { "code": -32601, "message": format!("Method not found: {method}") }
        }),
    };

    Some(response)
}
