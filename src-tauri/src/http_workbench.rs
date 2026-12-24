//! M5 Internal HTTP / gRPC / WebSocket Debugging Workbench powered by Conch's unified
//! `infra_transport` (Direct, multi-hop SSH Tunnel, and Kubernetes Service forwarding),
//! plus native `cURL` import parsing and OS Keychain auth secret storage.

use crate::{
    infra_transport::{self, InfraChannel},
    secrets,
    store::{HttpSavedRequest, HttpSavedRequestInput, Store},
};
use base64::{engine::general_purpose::STANDARD as B64, Engine as _};
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use std::{
    sync::Mutex,
    time::{Duration, Instant},
};
use tauri::State;
use tokio_tungstenite::tungstenite::Message;

const MAX_RESPONSE_BYTES: usize = 2 * 1024 * 1024;

pub fn http_secret_key(id: &str) -> String {
    format!("http.{id}.secret")
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KeyValueHeader {
    pub key: String,
    pub value: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HttpWorkbenchRequest {
    #[serde(default)]
    pub saved_id: Option<String>,
    pub method: String,
    pub url: String,
    #[serde(default)]
    pub headers: Vec<KeyValueHeader>,
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub auth_type: String,
    #[serde(default)]
    pub auth_secret: Option<String>,
    #[serde(default)]
    pub channel_kind: String,
    #[serde(default)]
    pub ssh_host_id: Option<i64>,
    #[serde(default)]
    pub kube_context: String,
    #[serde(default)]
    pub kube_namespace: String,
    #[serde(default)]
    pub kube_service: String,
    #[serde(default)]
    pub kube_port: u16,
    #[serde(default)]
    pub allow_invalid_certs: bool,
    #[serde(default)]
    pub timeout_secs: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HttpTimingBreakdown {
    pub tunnel_ms: u64,
    pub request_ms: u64,
    pub total_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HttpWorkbenchResponse {
    pub status: u16,
    pub status_text: String,
    pub headers: Vec<KeyValueHeader>,
    pub body: String,
    pub content_type: String,
    pub size_bytes: usize,
    pub truncated: bool,
    pub timing: HttpTimingBreakdown,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WsExchangeRequest {
    pub url: String,
    #[serde(default)]
    pub messages: Vec<String>,
    #[serde(default)]
    pub channel_kind: String,
    #[serde(default)]
    pub ssh_host_id: Option<i64>,
    #[serde(default)]
    pub kube_context: String,
    #[serde(default)]
    pub kube_namespace: String,
    #[serde(default)]
    pub kube_service: String,
    #[serde(default)]
    pub kube_port: u16,
    #[serde(default)]
    pub wait_ms: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WsFrameItem {
    pub direction: String, // "sent" | "recv" | "info"
    pub payload: String,
    pub elapsed_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WsExchangeResponse {
    pub connected: bool,
    pub frames: Vec<WsFrameItem>,
    pub total_ms: u64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GrpcCallRequest {
    pub endpoint: String,
    #[serde(default)]
    pub method: String, // e.g. "pkg.Service/Method" or empty for reflection list
    #[serde(default)]
    pub payload_json: String,
    #[serde(default)]
    pub headers: Vec<KeyValueHeader>,
    #[serde(default)]
    pub plaintext: bool,
    #[serde(default)]
    pub channel_kind: String,
    #[serde(default)]
    pub ssh_host_id: Option<i64>,
    #[serde(default)]
    pub kube_context: String,
    #[serde(default)]
    pub kube_namespace: String,
    #[serde(default)]
    pub kube_service: String,
    #[serde(default)]
    pub kube_port: u16,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GrpcCallResponse {
    pub ok: bool,
    pub output: String,
    pub elapsed_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParsedCurlRequest {
    pub method: String,
    pub url: String,
    pub headers: Vec<KeyValueHeader>,
    pub body: String,
    pub auth_type: String,
    pub auth_secret: String,
}

#[allow(clippy::too_many_arguments)]
pub fn build_channel(
    url_or_endpoint: &str,
    channel_kind: &str,
    ssh_host_id: Option<i64>,
    kube_context: &str,
    kube_namespace: &str,
    kube_service: &str,
    kube_port: u16,
    fallback_port: u16,
) -> Result<InfraChannel, String> {
    match channel_kind.trim().to_ascii_lowercase().as_str() {
        "ssh" | "ssh_tunnel" => {
            let hid = ssh_host_id.ok_or_else(|| "SSH 隧道通道必须选择目标 SSH 主机。".to_string())?;
            let (host, port, _) =
                infra_transport::parse_endpoint_host_port(url_or_endpoint, fallback_port)?;
            Ok(InfraChannel::SshTunnel {
                ssh_host_id: hid,
                target_host: host,
                target_port: port,
            })
        }
        "kube" | "k8s" | "kube_service" => {
            let (_, parsed_port, _) =
                infra_transport::parse_endpoint_host_port(url_or_endpoint, fallback_port)
                    .unwrap_or_else(|_| ("127.0.0.1".into(), fallback_port.max(80), false));
            Ok(InfraChannel::KubeService {
                kube_context: kube_context.trim().to_string(),
                namespace: kube_namespace.trim().to_string(),
                service: kube_service.trim().to_string(),
                port: if kube_port > 0 { kube_port } else { parsed_port },
            })
        }
        _ => {
            let (host, port, _) =
                infra_transport::parse_endpoint_host_port(url_or_endpoint, fallback_port)?;
            Ok(InfraChannel::Direct { host, port })
        }
    }
}

pub async fn send_http_internal(
    store: &Mutex<Store>,
    req: &HttpWorkbenchRequest,
) -> Result<HttpWorkbenchResponse, String> {
    let total_start = Instant::now();
    let channel = build_channel(
        &req.url,
        &req.channel_kind,
        req.ssh_host_id,
        &req.kube_context,
        &req.kube_namespace,
        &req.kube_service,
        req.kube_port,
        80,
    )?;

    let timeout = Duration::from_secs(req.timeout_secs.unwrap_or(20).clamp(2, 120));
    let ctx = infra_transport::prepare_http_context(
        store,
        &req.url,
        &channel,
        req.allow_invalid_certs,
        timeout,
    )
    .await?;
    let tunnel_ms = total_start.elapsed().as_millis() as u64;

    let method = reqwest::Method::from_bytes(req.method.trim().to_ascii_uppercase().as_bytes())
        .map_err(|_| format!("不支持的 HTTP 方法：{}", req.method))?;

    let mut builder = ctx.request(method);
    for h in &req.headers {
        if h.enabled && !h.key.trim().is_empty() {
            builder = builder.header(h.key.trim(), h.value.trim());
        }
    }

    let secret = match req
        .auth_secret
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(v) => v.to_string(),
        None => {
            if let Some(ref sid) = req.saved_id {
                let key = http_secret_key(sid);
                tokio::task::spawn_blocking(move || {
                    secrets::get(&key).ok().flatten().unwrap_or_default()
                })
                .await
                .unwrap_or_default()
            } else {
                String::new()
            }
        }
    };

    if !secret.is_empty() {
        match req.auth_type.trim().to_ascii_lowercase().as_str() {
            "bearer" => builder = builder.header("Authorization", format!("Bearer {secret}")),
            "basic" => builder = builder.header("Authorization", format!("Basic {}", B64.encode(secret.as_bytes()))),
            "apikey" => builder = builder.header("X-API-Key", secret),
            _ => {}
        }
    }

    if !req.body.is_empty() {
        builder = builder.body(req.body.clone());
    }

    let req_start = Instant::now();
    let resp = builder
        .send()
        .await
        .map_err(|e| format!("HTTP 请求发送失败：{e}"))?;
    let status = resp.status();
    let status_code = status.as_u16();
    let status_text = status.canonical_reason().unwrap_or("").to_string();
    let content_type = resp
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    let headers: Vec<KeyValueHeader> = resp
        .headers()
        .iter()
        .map(|(k, v)| KeyValueHeader {
            key: k.to_string(),
            value: v.to_str().unwrap_or("<binary>").to_string(),
            enabled: true,
        })
        .collect();
    let raw_bytes = resp
        .bytes()
        .await
        .map_err(|e| format!("读取 HTTP 响应体失败：{e}"))?;
    let request_ms = req_start.elapsed().as_millis() as u64;
    let total_ms = total_start.elapsed().as_millis() as u64;

    let size_bytes = raw_bytes.len();
    let truncated = size_bytes > MAX_RESPONSE_BYTES;
    let slice = &raw_bytes[..size_bytes.min(MAX_RESPONSE_BYTES)];
    let body = String::from_utf8_lossy(slice).into_owned();

    Ok(HttpWorkbenchResponse {
        status: status_code,
        status_text,
        headers,
        body,
        content_type,
        size_bytes,
        truncated,
        timing: HttpTimingBreakdown {
            tunnel_ms,
            request_ms,
            total_ms,
        },
    })
}

pub async fn exchange_ws_internal(
    store: &Mutex<Store>,
    req: &WsExchangeRequest,
) -> Result<WsExchangeResponse, String> {
    let started = Instant::now();
    let parsed = reqwest::Url::parse(req.url.trim())
        .map_err(|e| format!("无效的 WebSocket URL：{e}"))?;
    if !matches!(parsed.scheme(), "ws" | "wss") {
        return Err("WebSocket URL 必须以 ws:// 或 wss:// 开头。".into());
    }
    let channel = build_channel(
        req.url.trim(),
        &req.channel_kind,
        req.ssh_host_id,
        &req.kube_context,
        &req.kube_namespace,
        &req.kube_service,
        req.kube_port,
        if parsed.scheme() == "wss" { 443 } else { 80 },
    )?;
    let _guard = infra_transport::open_loopback_if_needed(store, &channel).await?;
    let connect_url = if let Some(ref g) = _guard {
        let mut u = parsed.clone();
        u.set_host(Some("127.0.0.1")).map_err(|_| "改写 WS 主机失败")?;
        u.set_port(Some(g.local_port)).map_err(|_| "改写 WS 端口失败")?;
        u.to_string()
    } else {
        parsed.to_string()
    };

    let (mut ws, _) = tokio::time::timeout(
        Duration::from_secs(10),
        tokio_tungstenite::connect_async(&connect_url),
    )
    .await
    .map_err(|_| "WebSocket 握手超时（10s）。".to_string())?
    .map_err(|e| format!("WebSocket 连接失败：{e}"))?;

    let mut frames = vec![WsFrameItem {
        direction: "info".into(),
        payload: format!("Connected -> {}", req.url.trim()),
        elapsed_ms: started.elapsed().as_millis() as u64,
    }];

    for msg in &req.messages {
        if !msg.is_empty() {
            ws.send(Message::Text(msg.clone().into()))
                .await
                .map_err(|e| format!("发送 WebSocket 帧失败：{e}"))?;
            frames.push(WsFrameItem {
                direction: "sent".into(),
                payload: msg.clone(),
                elapsed_ms: started.elapsed().as_millis() as u64,
            });
        }
    }

    let wait = Duration::from_millis(req.wait_ms.unwrap_or(1500).clamp(200, 10_000));
    let deadline = tokio::time::Instant::now() + wait;
    while frames.len() < 64 {
        let rem = deadline.saturating_duration_since(tokio::time::Instant::now());
        if rem.is_zero() {
            break;
        }
        match tokio::time::timeout(rem, ws.next()).await {
            Ok(Some(Ok(Message::Text(txt)))) => frames.push(WsFrameItem {
                direction: "recv".into(),
                payload: txt.to_string(),
                elapsed_ms: started.elapsed().as_millis() as u64,
            }),
            Ok(Some(Ok(Message::Binary(bin)))) => frames.push(WsFrameItem {
                direction: "recv".into(),
                payload: format!("<binary {} bytes>", bin.len()),
                elapsed_ms: started.elapsed().as_millis() as u64,
            }),
            Ok(Some(Ok(Message::Close(_)))) | Ok(None) => break,
            Ok(Some(Err(e))) => {
                frames.push(WsFrameItem {
                    direction: "info".into(),
                    payload: format!("Error: {e}"),
                    elapsed_ms: started.elapsed().as_millis() as u64,
                });
                break;
            }
            Err(_) => break,
            _ => {}
        }
    }
    let _ = ws.close(None).await;

    Ok(WsExchangeResponse {
        connected: true,
        frames,
        total_ms: started.elapsed().as_millis() as u64,
    })
}

pub fn parse_curl_command(raw: &str) -> Result<ParsedCurlRequest, String> {
    let cleaned = raw.trim().replace("\\\n", " ").replace("\\\r\n", " ");
    let tokens = shell_words::split(&cleaned).map_err(|e| format!("解析 cURL 失败：{e}"))?;
    if tokens.is_empty() {
        return Err("cURL 命令为空。".into());
    }
    let mut method = String::new();
    let mut url = String::new();
    let mut headers = Vec::new();
    let mut body_parts = Vec::new();
    let mut auth_type = "none".to_string();
    let mut auth_secret = String::new();

    let mut i = if tokens[0].eq_ignore_ascii_case("curl") { 1 } else { 0 };
    while i < tokens.len() {
        let tok = &tokens[i];
        match tok.as_str() {
            "-X" | "--request" => {
                if let Some(m) = tokens.get(i + 1) {
                    method = m.to_ascii_uppercase();
                    i += 2;
                    continue;
                }
            }
            "-H" | "--header" => {
                if let Some(h) = tokens.get(i + 1) {
                    if let Some((k, v)) = h.split_once(':') {
                        let key = k.trim().to_string();
                        let val = v.trim().to_string();
                        if key.eq_ignore_ascii_case("authorization") {
                            if let Some(b) = val.strip_prefix("Bearer ").or_else(|| val.strip_prefix("bearer ")) {
                                auth_type = "bearer".into();
                                auth_secret = b.trim().to_string();
                            } else {
                                headers.push(KeyValueHeader { key, value: val, enabled: true });
                            }
                        } else {
                            headers.push(KeyValueHeader { key, value: val, enabled: true });
                        }
                    }
                    i += 2;
                    continue;
                }
            }
            "-d" | "--data" | "--data-raw" | "--data-binary" | "--data-urlencode" => {
                if let Some(d) = tokens.get(i + 1) {
                    body_parts.push(d.clone());
                    if method.is_empty() {
                        method = "POST".into();
                    }
                    i += 2;
                    continue;
                }
            }
            "-u" | "--user" => {
                if let Some(u) = tokens.get(i + 1) {
                    auth_type = "basic".into();
                    auth_secret = u.clone();
                    i += 2;
                    continue;
                }
            }
            "-I" | "--head" => {
                method = "HEAD".into();
            }
            s if s.starts_with("http://") || s.starts_with("https://") => {
                url = s.to_string();
            }
            _ => {}
        }
        i += 1;
    }

    if url.is_empty() {
        return Err("未在 cURL 命令中找到 http:// 或 https:// URL。".into());
    }
    if method.is_empty() {
        method = "GET".into();
    }
    Ok(ParsedCurlRequest {
        method,
        url,
        headers,
        body: body_parts.join("&"),
        auth_type,
        auth_secret,
    })
}

// ── Tauri Commands ──────────────────────────────────────────────────────────

#[tauri::command]
pub fn http_saved_request_list(
    store: State<'_, Mutex<Store>>,
) -> Result<Vec<HttpSavedRequest>, String> {
    let s = store.lock().map_err(|e| e.to_string())?;
    s.http_saved_request_list()
}

#[tauri::command]
pub fn http_saved_request_save(
    store: State<'_, Mutex<Store>>,
    input: HttpSavedRequestInput,
) -> Result<HttpSavedRequest, String> {
    let rec = {
        let s = store.lock().map_err(|e| e.to_string())?;
        s.http_saved_request_save(&input)?
    };
    if let Some(secret) = input.auth_secret.as_deref() {
        if !secret.is_empty() {
            secrets::set(&http_secret_key(&rec.id), secret)?;
        }
    }
    Ok(rec)
}

#[tauri::command]
pub fn http_saved_request_delete(
    store: State<'_, Mutex<Store>>,
    id: String,
) -> Result<bool, String> {
    let deleted = {
        let s = store.lock().map_err(|e| e.to_string())?;
        s.http_saved_request_delete(&id)?
    };
    let _ = secrets::delete(&http_secret_key(id.trim()));
    Ok(deleted)
}

#[tauri::command]
pub async fn http_workbench_send(
    store: State<'_, Mutex<Store>>,
    request: HttpWorkbenchRequest,
) -> Result<HttpWorkbenchResponse, String> {
    send_http_internal(&store, &request).await
}

#[tauri::command]
pub async fn http_workbench_ws_exchange(
    store: State<'_, Mutex<Store>>,
    request: WsExchangeRequest,
) -> Result<WsExchangeResponse, String> {
    exchange_ws_internal(&store, &request).await
}

#[tauri::command]
pub async fn http_workbench_grpc_call(
    store: State<'_, Mutex<Store>>,
    request: GrpcCallRequest,
) -> Result<GrpcCallResponse, String> {
    let started = Instant::now();
    let channel = build_channel(
        &request.endpoint,
        &request.channel_kind,
        request.ssh_host_id,
        &request.kube_context,
        &request.kube_namespace,
        &request.kube_service,
        request.kube_port,
        50051,
    )?;
    let _guard = infra_transport::open_loopback_if_needed(&store, &channel).await?;
    let target = if let Some(ref g) = _guard {
        format!("127.0.0.1:{}", g.local_port)
    } else {
        request
            .endpoint
            .trim()
            .trim_start_matches("grpc://")
            .trim_start_matches("grpcs://")
            .trim_start_matches("http://")
            .trim_start_matches("https://")
            .to_string()
    };

    let mut cmd = tokio::process::Command::new("grpcurl");
    #[cfg(target_os = "macos")]
    if let Ok(path) = crate::kube::cli_path() {
        cmd.env("PATH", path);
    }
    if request.plaintext {
        cmd.arg("-plaintext");
    }
    for h in &request.headers {
        if h.enabled && !h.key.trim().is_empty() {
            cmd.args(["-H", &format!("{}: {}", h.key.trim(), h.value.trim())]);
        }
    }
    let method = request.method.trim();
    if method.is_empty() {
        cmd.args([&target, "list"]);
    } else {
        let payload = if request.payload_json.trim().is_empty() {
            "{}"
        } else {
            request.payload_json.trim()
        };
        cmd.args(["-d", payload, &target, method]);
    }
    let out = cmd.output().await.map_err(|e| {
        format!("调用 grpcurl 失败（请确认本机已安装 grpcurl，如 brew install grpcurl）：{e}")
    })?;
    let combined = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    Ok(GrpcCallResponse {
        ok: out.status.success(),
        output: combined.trim().to_string(),
        elapsed_ms: started.elapsed().as_millis() as u64,
    })
}

#[tauri::command]
pub fn http_workbench_parse_curl(raw: String) -> Result<ParsedCurlRequest, String> {
    parse_curl_command(&raw)
}
