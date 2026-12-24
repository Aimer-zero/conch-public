//! Local Ask AI Functions & CLI Control Socket Server (`~/.conch/cli.sock`).
//!
//! Serves HTTP/1.1 over a user-private Unix domain socket (`0600`) on macOS/Linux
//! (or localhost ephemeral port recorded in `~/.conch/cli.port` on Windows) so that:
//! 1. Any external coding agent running inside an Ask AI session can invoke typed Conch
//!    functions via `.agents/skills/` or `.claude/skills/` (`POST /ask-ai/functions/invoke`).
//! 2. The standalone `conch` CLI (`conch open`, `conch clusters ls/show/connect`) can talk
//!    directly to the running Conch desktop instance!

use super::{background::BackgroundAiState, cli_socket_path};
use crate::notifications::NotificationRegistry;
use crate::pty::SessionManager;
use crate::store::Store;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::Mutex;
use tauri::{AppHandle, Emitter, Manager};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio_util::sync::CancellationToken;

#[derive(Debug, Clone)]
pub struct AskAiFunctionSpec {
    pub id: &'static str,
    pub description: &'static str,
    pub input_schema_json: &'static str,
    pub example_input_json: &'static str,
}

pub fn builtin_function_specs() -> Vec<AskAiFunctionSpec> {
    vec![
        AskAiFunctionSpec {
            id: "conch.list_clusters",
            description: "List all Kubernetes clusters currently discovered by Conch (local kubeconfig + linked files).",
            input_schema_json: r#"{"type":"object","properties":{}}"#,
            example_input_json: r#"{}"#,
        },
        AskAiFunctionSpec {
            id: "conch.open_resource",
            description: "Open a specific Kubernetes resource's details drawer inside the running Conch desktop UI.",
            input_schema_json: r#"{"type":"object","required":["cluster","type","name"],"properties":{"cluster":{"type":"string"},"type":{"type":"string"},"namespace":{"type":"string"},"name":{"type":"string"}}}"#,
            example_input_json: r#"{"cluster":"dev","type":"pods","namespace":"default","name":"nginx"}"#,
        },
        AskAiFunctionSpec {
            id: "conch.open_view",
            description: "Navigate the Conch Kubernetes workspace to a section (overview, pods, deployments, nodes, events, securityCenter, applications, cost, topology).",
            input_schema_json: r#"{"type":"object","required":["section"],"properties":{"cluster":{"type":"string"},"section":{"type":"string"}}}"#,
            example_input_json: r#"{"cluster":"dev","section":"securityCenter"}"#,
        },
        AskAiFunctionSpec {
            id: "conch.list_notifications",
            description: "List currently visible notifications in Conch's Notification Center.",
            input_schema_json: r#"{"type":"object","properties":{}}"#,
            example_input_json: r#"{}"#,
        },
        AskAiFunctionSpec {
            id: "conch.dismiss_notification",
            description: "Dismiss one notification by id, or pass {\"all\": true} to clear all notifications.",
            input_schema_json: r#"{"type":"object","properties":{"id":{"type":"string"},"all":{"type":"boolean"}}}"#,
            example_input_json: r#"{"id":"ntf-1234"}"#,
        },
        AskAiFunctionSpec {
            id: "conch.list_ai_jobs",
            description: "List recent background Ask AI structured analysis jobs and their status/results.",
            input_schema_json: r#"{"type":"object","properties":{}}"#,
            example_input_json: r#"{}"#,
        },
        AskAiFunctionSpec {
            id: "conch.list_sessions",
            description: "List active terminal and SSH sessions open inside Conch.",
            input_schema_json: r#"{"type":"object","properties":{}}"#,
            example_input_json: r#"{}"#,
        },
    ]
}

#[derive(Debug, Deserialize)]
struct InvokePayload {
    id: String,
    #[serde(default)]
    input: Value,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeepLinkUiEvent {
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cluster: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resource_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub namespace: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub section: Option<String>,
}

#[derive(Default)]
pub struct FunctionsSocketServer {
    cancel: Mutex<Option<CancellationToken>>,
}

impl FunctionsSocketServer {
    pub fn start(&self, app: AppHandle) {
        let token = CancellationToken::new();
        if let Ok(mut guard) = self.cancel.lock() {
            if let Some(prev) = guard.replace(token.clone()) {
                prev.cancel();
            }
        }
        tauri::async_runtime::spawn(async move {
            #[cfg(unix)]
            if let Err(err) = run_unix_socket_server(app, token).await {
                eprintln!("[conch] cli socket server error: {err}");
            }
            #[cfg(windows)]
            if let Err(err) = run_windows_loopback_server(app, token).await {
                eprintln!("[conch] cli loopback server error: {err}");
            }
        });
    }

    pub async fn shutdown(&self) {
        if let Ok(mut guard) = self.cancel.lock() {
            if let Some(tok) = guard.take() {
                tok.cancel();
            }
        }
        let sock = cli_socket_path();
        let _ = std::fs::remove_file(&sock);
    }
}

#[cfg(unix)]
async fn run_unix_socket_server(app: AppHandle, cancel: CancellationToken) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    use tokio::net::UnixListener;

    let path = cli_socket_path();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let _ = std::fs::remove_file(&path);
    let listener = UnixListener::bind(&path).map_err(|e| format!("bind {}: {e}", path.display()))?;
    let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));

    loop {
        tokio::select! {
            _ = cancel.cancelled() => break,
            accepted = listener.accept() => {
                match accepted {
                    Ok((mut stream, _)) => {
                        let app_clone = app.clone();
                        tauri::async_runtime::spawn(async move {
                            let _ = handle_http_connection(&mut stream, &app_clone).await;
                        });
                    }
                    Err(_) => break,
                }
            }
        }
    }
    let _ = std::fs::remove_file(&path);
    Ok(())
}

#[cfg(windows)]
async fn run_windows_loopback_server(
    app: AppHandle,
    cancel: CancellationToken,
) -> Result<(), String> {
    use tokio::net::TcpListener;

    let path = cli_socket_path();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .map_err(|e| e.to_string())?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let _ = std::fs::write(&path, port.to_string());

    loop {
        tokio::select! {
            _ = cancel.cancelled() => break,
            accepted = listener.accept() => {
                match accepted {
                    Ok((mut stream, _)) => {
                        let app_clone = app.clone();
                        tauri::async_runtime::spawn(async move {
                            let _ = handle_http_connection(&mut stream, &app_clone).await;
                        });
                    }
                    Err(_) => break,
                }
            }
        }
    }
    let _ = std::fs::remove_file(&path);
    Ok(())
}

async fn handle_http_connection<S>(stream: &mut S, app: &AppHandle) -> Result<(), String>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    let mut buf = Vec::with_capacity(4096);
    let mut tmp = [0u8; 4096];
    let header_end;
    loop {
        let n = stream.read(&mut tmp).await.map_err(|e| e.to_string())?;
        if n == 0 {
            return Ok(());
        }
        buf.extend_from_slice(&tmp[..n]);
        if buf.len() > 256 * 1024 {
            return write_http_json(stream, 413, &json!({ "message": "Payload too large" })).await;
        }
        if let Some(pos) = find_subslice(&buf, b"\r\n\r\n") {
            header_end = pos + 4;
            break;
        }
    }

    let head = String::from_utf8_lossy(&buf[..header_end]).to_string();
    let mut lines = head.lines();
    let req_line = lines.next().unwrap_or_default();
    let mut parts = req_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let path = parts.next().unwrap_or("");

    let content_length: usize = lines
        .find_map(|line| {
            let (k, v) = line.split_once(':')?;
            if k.eq_ignore_ascii_case("content-length") {
                v.trim().parse::<usize>().ok()
            } else {
                None
            }
        })
        .unwrap_or(0)
        .min(256 * 1024);

    while buf.len() < header_end + content_length {
        let n = stream.read(&mut tmp).await.map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&tmp[..n]);
    }
    let body_bytes = &buf[header_end..(header_end + content_length).min(buf.len())];

    let (status, resp) = route_request(method, path, body_bytes, app).await;
    write_http_json(stream, status, &resp).await
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

async fn write_http_json<S>(stream: &mut S, status: u16, body: &Value) -> Result<(), String>
where
    S: tokio::io::AsyncWrite + Unpin,
{
    let reason = match status {
        200 => "OK",
        400 => "Bad Request",
        404 => "Not Found",
        413 => "Payload Too Large",
        _ => "Internal Server Error",
    };
    let encoded = serde_json::to_string(body).unwrap_or_else(|_| "{}".into());
    let resp = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        encoded.len(),
        encoded
    );
    stream
        .write_all(resp.as_bytes())
        .await
        .map_err(|e| e.to_string())?;
    let _ = stream.flush().await;
    Ok(())
}

fn focus_main_window(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.show();
        let _ = w.unminimize();
        let _ = w.set_focus();
    }
}

async fn route_request(method: &str, path: &str, body: &[u8], app: &AppHandle) -> (u16, Value) {
    match (method, path) {
        ("GET", "/cli/health") => (
            200,
            json!({
                "ok": true,
                "version": env!("CARGO_PKG_VERSION"),
                "pid": std::process::id(),
            }),
        ),
        ("POST", "/cli/open") => {
            focus_main_window(app);
            (200, json!({ "ok": true }))
        }
        ("GET", "/cli/clusters") => {
            let profiles = app.state::<crate::kube::aks::Profiles>();
            let inventory = crate::kube::local::read_inventory(&profiles).await;
            (200, json!({ "ok": true, "inventory": inventory }))
        }
        ("POST", "/cli/clusters/disconnect") => {
            let payload: Value = serde_json::from_slice(body).unwrap_or_default();
            let cluster = payload
                .get("cluster")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_string();
            if cluster.is_empty() {
                return (400, json!({ "message": "Missing cluster name" }));
            }
            crate::kube::client_pool::invalidate_all();
            let _ = app.emit(
                "conch-cli-cluster-disconnect",
                json!({ "cluster": cluster }),
            );
            (200, json!({ "ok": true, "disconnected": cluster }))
        }
        ("POST", "/cli/clusters/show") | ("POST", "/cli/clusters/connect") => {
            let payload: Value = serde_json::from_slice(body).unwrap_or_default();
            let cluster = payload
                .get("cluster")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_string();
            if cluster.is_empty() {
                return (400, json!({ "message": "Missing cluster name" }));
            }
            focus_main_window(app);
            let event = DeepLinkUiEvent {
                kind: "view".into(),
                cluster: Some(cluster.clone()),
                resource_type: None,
                namespace: None,
                name: None,
                section: Some("overview".into()),
            };
            let _ = app.emit_to("main", "conch-deep-link", &event);
            (200, json!({ "ok": true, "cluster": cluster }))
        }
        ("POST", "/cli/deep-link") => {
            let payload: Value = serde_json::from_slice(body).unwrap_or_default();
            let url_str = payload
                .get("url")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim();
            match url_str.parse::<tauri::Url>() {
                Ok(parsed) => {
                    if let Some(ev) = crate::kube::links::parse_resource_or_view_link(&parsed) {
                        focus_main_window(app);
                        let _ = app.emit_to("main", "conch-deep-link", &ev);
                        (200, json!({ "ok": true, "dispatched": ev }))
                    } else {
                        (400, json!({ "message": "Unsupported conch:// URL" }))
                    }
                }
                Err(_) => (400, json!({ "message": "Invalid URL" })),
            }
        }
        ("POST", "/ask-ai/functions/invoke") => {
            let Ok(payload) = serde_json::from_slice::<InvokePayload>(body) else {
                return (400, json!({ "message": "Invalid JSON body" }));
            };
            invoke_ask_ai_function(&payload.id, &payload.input, app).await
        }
        _ => (404, json!({ "message": format!("Unknown route {method} {path}") })),
    }
}

async fn invoke_ask_ai_function(id: &str, input: &Value, app: &AppHandle) -> (u16, Value) {
    match id {
        "conch.list_clusters" => {
            let profiles = app.state::<crate::kube::aks::Profiles>();
            let inv = crate::kube::local::read_inventory(&profiles).await;
            let clusters: Vec<Value> = inv
                .contexts
                .iter()
                .map(|c| {
                    json!({
                        "name": c.name,
                        "namespace": c.namespace,
                        "connectionId": c.connection_id,
                        "source": c.source,
                        "sourceId": c.source_id,
                    })
                })
                .collect();
            (200, json!({ "value": { "clusters": clusters, "count": clusters.len() } }))
        }
        "conch.open_resource" => {
            let cluster = input.get("cluster").and_then(Value::as_str).unwrap_or("").trim();
            let resource_type = input.get("type").and_then(Value::as_str).unwrap_or("").trim();
            let name = input.get("name").and_then(Value::as_str).unwrap_or("").trim();
            let namespace = input
                .get("namespace")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned);
            if cluster.is_empty() || resource_type.is_empty() || name.is_empty() {
                return (
                    400,
                    json!({ "message": "Missing required fields: cluster, type, name" }),
                );
            }
            focus_main_window(app);
            let ev = DeepLinkUiEvent {
                kind: "resource".into(),
                cluster: Some(cluster.to_string()),
                resource_type: Some(resource_type.to_string()),
                namespace,
                name: Some(name.to_string()),
                section: None,
            };
            let _ = app.emit_to("main", "conch-deep-link", &ev);
            (200, json!({ "value": { "opened": true, "target": ev } }))
        }
        "conch.open_view" => {
            let section = input.get("section").and_then(Value::as_str).unwrap_or("").trim();
            let cluster = input
                .get("cluster")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned);
            if section.is_empty() {
                return (400, json!({ "message": "Missing required field: section" }));
            }
            focus_main_window(app);
            let ev = DeepLinkUiEvent {
                kind: "view".into(),
                cluster,
                resource_type: None,
                namespace: None,
                name: None,
                section: Some(section.to_string()),
            };
            let _ = app.emit_to("main", "conch-deep-link", &ev);
            (200, json!({ "value": { "opened": true, "target": ev } }))
        }
        "conch.list_notifications" => {
            let items = app.state::<NotificationRegistry>().list();
            (200, json!({ "value": { "notifications": items, "count": items.len() } }))
        }
        "conch.dismiss_notification" => {
            let reg = app.state::<NotificationRegistry>();
            if input.get("all").and_then(Value::as_bool).unwrap_or(false) {
                let cleared = reg.clear(app);
                return (200, json!({ "value": { "cleared": cleared } }));
            }
            let target_id = input.get("id").and_then(Value::as_str).unwrap_or("").trim();
            if target_id.is_empty() {
                return (400, json!({ "message": "Provide `id` or `all: true`" }));
            }
            let dismissed = reg.dismiss(app, target_id);
            (200, json!({ "value": { "dismissed": dismissed, "id": target_id } }))
        }
        "conch.list_ai_jobs" => {
            let bg = app.state::<BackgroundAiState>();
            let store = app.state::<Mutex<Store>>();
            let jobs = store
                .lock()
                .map(|s| bg.snapshot_jobs(&s))
                .unwrap_or_default();
            (200, json!({ "value": { "jobs": jobs, "count": jobs.len() } }))
        }
        "conch.list_sessions" => {
            let sessions = app.state::<SessionManager>();
            let list = sessions.mcp_sessions().unwrap_or_default();
            (200, json!({ "value": { "sessions": list, "count": list.len() } }))
        }
        other => (
            404,
            json!({ "message": format!("Unknown Ask AI function: {other}") }),
        ),
    }
}
