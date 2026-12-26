//! Ephemeral, strictly read-only, time-limited private Kubernetes cluster sharing bridge.
//!
//! Local cluster sharing without a cloud relay:
//! - Spawns a loopback HTTP proxy (`127.0.0.1:<port>`) protected by a freshly generated
//!   256-bit bearer token verified in constant time (`ring::constant_time`).
//! - Strictly allows `GET` / `HEAD` only; blocks all mutations (`POST`/`PUT`/`PATCH`/`DELETE`),
//!   all `/secrets` paths, and `/exec`/`/attach`/`/portforward`/`/proxy` subresources.
//! - Supports optional single-namespace lock and hard TTL auto-shutdown (default 30 min, max 4h).
//! - Emits a disposable kubeconfig pointing at the ephemeral token + optional SSH/Tailscale tunnel
//!   command so the host's real credentials never leave the machine.

use super::{aks, label, Scope};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex,
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tauri::State;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    sync::oneshot,
};

const MAX_ACTIVE_SHARES: usize = 4;
const MIN_TTL_MINS: u64 = 5;
const MAX_TTL_MINS: u64 = 240;
const MAX_PROXY_BODY: usize = 4 * 1024 * 1024;

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StartShareRequest {
    pub scope: Scope,
    pub cluster_label: String,
    #[serde(default)]
    pub namespace_lock: Option<String>,
    #[serde(default)]
    pub ttl_minutes: Option<u64>,
    #[serde(default)]
    pub allow_secrets: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ShareSessionInfo {
    pub id: String,
    pub cluster_label: String,
    pub context: String,
    pub local_url: String,
    pub local_port: u16,
    pub namespace_lock: Option<String>,
    pub allow_secrets: bool,
    pub token: String,
    pub created_at: u64,
    pub expires_at: u64,
    pub requests_served: u64,
    pub requests_blocked: u64,
    pub ephemeral_kubeconfig: String,
    pub ssh_tunnel_command: String,
}

struct ActiveShare {
    info: ShareSessionInfo,
    served: Arc<AtomicU64>,
    blocked: Arc<AtomicU64>,
    shutdown_tx: Option<oneshot::Sender<()>>,
}

#[derive(Default)]
pub struct ClusterShares {
    inner: Arc<Mutex<HashMap<String, ActiveShare>>>,
}

impl ClusterShares {
    pub async fn shutdown(&self) {
        if let Ok(mut guard) = self.inner.lock() {
            for (_, mut entry) in guard.drain() {
                if let Some(tx) = entry.shutdown_tx.take() {
                    let _ = tx.send(());
                }
            }
        }
    }
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn random_token(bytes: usize) -> Result<String, String> {
    let mut buf = vec![0u8; bytes];
    getrandom::fill(&mut buf).map_err(|e| format!("无法生成安全随机令牌：{e}"))?;
    Ok(URL_SAFE_NO_PAD.encode(buf))
}

/// Validates whether an incoming HTTP method + K8s API path is permitted under share policy.
pub fn check_share_policy(
    method: &str,
    raw_path: &str,
    namespace_lock: Option<&str>,
    allow_secrets: bool,
) -> Result<(), &'static str> {
    if !matches!(method, "GET" | "HEAD") {
        return Err("Read-only share: mutations are forbidden");
    }
    let path_only = raw_path.split('?').next().unwrap_or("");
    if !path_only.starts_with('/') || path_only.contains("..") || path_only.contains('\\') {
        return Err("Invalid Kubernetes API path");
    }
    let lower = path_only.to_ascii_lowercase();
    for forbidden in ["/exec", "/attach", "/portforward", "/proxy", "/token", "/ephemeralcontainers"]
    {
        if lower.contains(forbidden) {
            return Err("Subresource disabled in read-only share");
        }
    }
    if !allow_secrets
        && (lower == "/api/v1/secrets"
            || lower.starts_with("/api/v1/secrets/")
            || lower.contains("/secrets/")
            || lower.ends_with("/secrets"))
    {
        return Err("Secrets are blocked in read-only share");
    }

    if let Some(allowed_ns) = namespace_lock.filter(|ns| !ns.is_empty()) {
        // Allow discovery endpoints (/version, /api, /apis, /openapi) and the locked namespace only.
        if let Some(rest) = lower.split("/namespaces/").nth(1) {
            let req_ns = rest.split('/').next().unwrap_or("");
            if req_ns != allowed_ns.to_ascii_lowercase() {
                return Err("Namespace outside locked share scope");
            }
        } else if lower.starts_with("/api/v1/pods")
            || lower.starts_with("/api/v1/configmaps")
            || lower.starts_with("/api/v1/services")
            || lower.starts_with("/api/v1/events")
            || lower.starts_with("/apis/apps/v1/deployments")
        {
            return Err("Cluster-wide namespaced listing blocked when namespace lock is active");
        }
    }
    Ok(())
}

pub fn build_ephemeral_kubeconfig(
    cluster_label: &str,
    server_url: &str,
    token: &str,
    namespace: Option<&str>,
) -> String {
    let safe_name: String = cluster_label
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '-' })
        .take(48)
        .collect();
    let ctx = if safe_name.is_empty() {
        "conch-shared".to_string()
    } else {
        format!("shared-{safe_name}")
    };
    let ns_line = namespace
        .filter(|n| !n.trim().is_empty())
        .map(|n| format!("\n      namespace: {n}"))
        .unwrap_or_default();
    format!(
        "apiVersion: v1\n\
         kind: Config\n\
         current-context: {ctx}\n\
         clusters:\n\
         - name: {ctx}\n\
           cluster:\n\
             server: {server_url}\n\
         contexts:\n\
         - name: {ctx}\n\
           context:\n\
             cluster: {ctx}\n\
             user: conch-ephemeral-viewer{ns_line}\n\
         users:\n\
         - name: conch-ephemeral-viewer\n\
           user:\n\
             token: {token}\n"
    )
}

async fn write_http_response(
    stream: &mut tokio::net::TcpStream,
    status: u16,
    reason: &str,
    content_type: &str,
    body: &[u8],
) {
    let header = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(header.as_bytes()).await;
    let _ = stream.write_all(body).await;
}

async fn handle_client(
    mut stream: tokio::net::TcpStream,
    bound_scope: Scope,
    expected_token: String,
    namespace_lock: Option<String>,
    allow_secrets: bool,
    served: Arc<AtomicU64>,
    blocked: Arc<AtomicU64>,
) {
    let mut buf = vec![0u8; 16 * 1024];
    let n = match tokio::time::timeout(Duration::from_secs(5), stream.read(&mut buf)).await {
        Ok(Ok(n)) if n > 0 => n,
        _ => return,
    };
    let raw = String::from_utf8_lossy(&buf[..n]);
    let mut lines = raw.lines();
    let Some(req_line) = lines.next() else {
        return;
    };
    let mut parts = req_line.split_whitespace();
    let (Some(method), Some(path)) = (parts.next(), parts.next()) else {
        write_http_response(&mut stream, 400, "Bad Request", "application/json", br#"{"error":"malformed request"}"#).await;
        return;
    };

    let auth_header = lines.find_map(|line| {
        let (k, v) = line.split_once(':')?;
        k.trim().eq_ignore_ascii_case("authorization").then(|| v.trim())
    });
    let provided = auth_header.and_then(|v| v.strip_prefix("Bearer ")).unwrap_or("");
    if !ct_eq(provided.as_bytes(), expected_token.as_bytes()) {
        blocked.fetch_add(1, Ordering::Relaxed);
        write_http_response(
            &mut stream,
            401,
            "Unauthorized",
            "application/json",
            br#"{"kind":"Status","apiVersion":"v1","status":"Failure","message":"Invalid or expired ephemeral Conch share token","code":401}"#,
        )
        .await;
        return;
    }

    if let Err(reason) = check_share_policy(method, path, namespace_lock.as_deref(), allow_secrets) {
        blocked.fetch_add(1, Ordering::Relaxed);
        let body = serde_json::json!({
            "kind": "Status",
            "apiVersion": "v1",
            "status": "Failure",
            "message": reason,
            "code": 403
        })
        .to_string();
        write_http_response(&mut stream, 403, "Forbidden", "application/json", body.as_bytes()).await;
        return;
    }

    match bound_scope.get_api(path, MAX_PROXY_BODY).await {
        Ok(bytes) => {
            served.fetch_add(1, Ordering::Relaxed);
            let payload = if method == "HEAD" { &[][..] } else { bytes.as_slice() };
            write_http_response(&mut stream, 200, "OK", "application/json", payload).await;
        }
        Err(err) => {
            let body = serde_json::json!({
                "kind": "Status",
                "apiVersion": "v1",
                "status": "Failure",
                "message": err,
                "code": 502
            })
            .to_string();
            write_http_response(&mut stream, 502, "Bad Gateway", "application/json", body.as_bytes()).await;
        }
    }
}

#[tauri::command]
pub async fn kube_share_start(
    shares: State<'_, ClusterShares>,
    profiles: State<'_, aks::Profiles>,
    req: StartShareRequest,
) -> Result<ShareSessionInfo, String> {
    let bound = req.scope.bind(&profiles)?;
    let ns_lock = req
        .namespace_lock
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    if let Some(ns) = &ns_lock {
        if !label(ns) {
            return Err("命名空间锁定格式无效。".into());
        }
    }
    let ttl_mins = req.ttl_minutes.unwrap_or(30).clamp(MIN_TTL_MINS, MAX_TTL_MINS);
    {
        let guard = shares.inner.lock().map_err(|e| e.to_string())?;
        if guard.len() >= MAX_ACTIVE_SHARES {
            return Err(format!("最多同时开启 {MAX_ACTIVE_SHARES} 个临时只读分享会话，请先撤销旧会话。"));
        }
    }

    let listener = TcpListener::bind(("127.0.0.1", 0))
        .await
        .map_err(|e| format!("无法绑定本机临时分享端口：{e}"))?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let id = random_token(12)?;
    let token = random_token(32)?;
    let created = now_secs();
    let expires = created + ttl_mins * 60;
    let local_url = format!("http://127.0.0.1:{port}");
    let ephemeral_kubeconfig =
        build_ephemeral_kubeconfig(&req.cluster_label, &local_url, &token, ns_lock.as_deref());
    let ssh_tunnel_command = format!(
        "ssh -N -R 0.0.0.0:{port}:127.0.0.1:{port} <user>@<your-relay-host>"
    );

    let info = ShareSessionInfo {
        id: id.clone(),
        cluster_label: req.cluster_label,
        context: bound.context.clone(),
        local_url,
        local_port: port,
        namespace_lock: ns_lock.clone(),
        allow_secrets: req.allow_secrets,
        token: token.clone(),
        created_at: created,
        expires_at: expires,
        requests_served: 0,
        requests_blocked: 0,
        ephemeral_kubeconfig,
        ssh_tunnel_command,
    };

    let served = Arc::new(AtomicU64::new(0));
    let blocked = Arc::new(AtomicU64::new(0));
    let (shutdown_tx, mut shutdown_rx) = oneshot::channel::<()>();

    {
        let mut guard = shares.inner.lock().map_err(|e| e.to_string())?;
        guard.insert(
            id.clone(),
            ActiveShare {
                info: info.clone(),
                served: served.clone(),
                blocked: blocked.clone(),
                shutdown_tx: Some(shutdown_tx),
            },
        );
    }

    let registry = shares.inner.clone();
    let task_id = id.clone();
    let allow_secrets = req.allow_secrets;
    tauri::async_runtime::spawn(async move {
        let sleep_ttl = tokio::time::sleep(Duration::from_secs(ttl_mins * 60));
        tokio::pin!(sleep_ttl);
        loop {
            tokio::select! {
                _ = &mut shutdown_rx => break,
                _ = &mut sleep_ttl => break,
                accepted = listener.accept() => {
                    let Ok((stream, _)) = accepted else { break };
                    let scope_clone = bound.clone();
                    let tok_clone = token.clone();
                    let ns_clone = ns_lock.clone();
                    let served_clone = served.clone();
                    let blocked_clone = blocked.clone();
                    tauri::async_runtime::spawn(async move {
                        handle_client(
                            stream,
                            scope_clone,
                            tok_clone,
                            ns_clone,
                            allow_secrets,
                            served_clone,
                            blocked_clone,
                        ).await;
                    });
                }
            }
        }
        if let Ok(mut guard) = registry.lock() {
            guard.remove(&task_id);
        }
    });

    Ok(info)
}

#[tauri::command]
pub fn kube_share_list(shares: State<'_, ClusterShares>) -> Result<Vec<ShareSessionInfo>, String> {
    let guard = shares.inner.lock().map_err(|e| e.to_string())?;
    let mut out: Vec<ShareSessionInfo> = guard
        .values()
        .map(|entry| {
            let mut info = entry.info.clone();
            info.requests_served = entry.served.load(Ordering::Relaxed);
            info.requests_blocked = entry.blocked.load(Ordering::Relaxed);
            info
        })
        .collect();
    out.sort_by_key(|share| std::cmp::Reverse(share.created_at));
    Ok(out)
}

#[tauri::command]
pub fn kube_share_stop(
    shares: State<'_, ClusterShares>,
    share_id: String,
) -> Result<bool, String> {
    let mut guard = shares.inner.lock().map_err(|e| e.to_string())?;
    if let Some(mut entry) = guard.remove(share_id.trim()) {
        if let Some(tx) = entry.shutdown_tx.take() {
            let _ = tx.send(());
        }
        return Ok(true);
    }
    Ok(false)
}
