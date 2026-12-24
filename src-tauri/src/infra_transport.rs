//! Unified infrastructure transport layer shared across Database, ClickHouse, MongoDB,
//! S3/Object Storage, Tunneled HTTP/gRPC/WebSocket, Message Queues, Observability,
//! Config Centers, and TLS Certificate checks.
//!
//! Supports three canonical channel modes:
//! - `Direct`: direct TCP / HTTP(S) connection
//! - `SshTunnel`: multi-hop unattended SSH `direct-tcpip` or ephemeral loopback forward
//! - `KubeService`: ephemeral `kubectl port-forward svc/<name> 127.0.0.1:0:<port>`

use crate::{
    secrets,
    ssh_tunnel::{self, AsyncBiStream},
    store::{InfraConnection, InfraConnectionInput, Store},
};
use std::{
    net::SocketAddr,
    process::Stdio,
    sync::{Mutex, OnceLock},
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    net::TcpStream,
    time::timeout,
};
use tokio_util::sync::CancellationToken;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InfraChannel {
    Direct {
        host: String,
        port: u16,
    },
    SshTunnel {
        ssh_host_id: i64,
        target_host: String,
        target_port: u16,
    },
    KubeService {
        kube_context: String,
        namespace: String,
        service: String,
        port: u16,
    },
}

pub fn validate_kube_ident(raw: &str, label: &str) -> Result<String, String> {
    let clean = raw.trim();
    if clean.is_empty()
        || clean.len() > 253
        || clean.starts_with('-')
        || !clean
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._-/:@".contains(c))
    {
        return Err(format!("{label} 名称格式无效：{clean}"));
    }
    Ok(clean.to_string())
}

pub fn validate_host_port(host: &str, port: u16) -> Result<(String, u16), String> {
    let clean = host.trim();
    if clean.is_empty()
        || clean.len() > 256
        || clean.chars().any(char::is_control)
        || clean.contains(char::is_whitespace)
        || port == 0
    {
        return Err(format!("目标主机或端口无效：{clean}:{port}"));
    }
    Ok((clean.to_string(), port))
}

/// Extract the `(host, port, is_tls)` tuple from an HTTP(S)/WS(S)/bare endpoint URL.
pub fn parse_endpoint_host_port(raw_url: &str, fallback_port: u16) -> Result<(String, u16, bool), String> {
    let trimmed = raw_url.trim();
    if trimmed.is_empty() {
        return Err("目标地址不能为空。".into());
    }
    let normalized = if trimmed.contains("://") {
        trimmed.to_string()
    } else {
        format!("http://{trimmed}")
    };
    let parsed = reqwest::Url::parse(&normalized)
        .map_err(|e| format!("无法解析目标地址「{trimmed}」：{e}"))?;
    let host = parsed
        .host_str()
        .filter(|h| !h.is_empty())
        .ok_or_else(|| format!("目标地址缺少主机名：{trimmed}"))?
        .to_string();
    let is_tls = matches!(parsed.scheme(), "https" | "wss" | "grpcs");
    let default_port = if fallback_port > 0 {
        fallback_port
    } else if is_tls {
        443
    } else {
        80
    };
    let port = parsed.port_or_known_default().unwrap_or(default_port);
    Ok((host, port, is_tls))
}

/// Guard owning an ephemeral local TCP forward (SSH or K8s Service). Cancels cleanly on drop.
pub struct LoopbackTunnelGuard {
    pub local_port: u16,
    cancel: CancellationToken,
    child: Option<tokio::process::Child>,
}

impl Drop for LoopbackTunnelGuard {
    fn drop(&mut self) {
        self.cancel.cancel();
        if let Some(ref mut child) = self.child {
            let _ = child.start_kill();
        }
    }
}

/// Parse `Forwarding from 127.0.0.1:54321 -> 5432` from `kubectl port-forward` output.
pub(crate) fn parse_kubectl_forward_port(line: &str) -> Option<u16> {
    let marker = "127.0.0.1:";
    let idx = line.find(marker)?;
    let rest = &line[idx + marker.len()..];
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse::<u16>().ok().filter(|p| *p > 0)
}

/// Start an ephemeral `kubectl port-forward svc/<service> 127.0.0.1:0:<port>` tunnel.
pub async fn start_kube_service_loopback(
    kube_context: &str,
    namespace: &str,
    service: &str,
    remote_port: u16,
) -> Result<LoopbackTunnelGuard, String> {
    let ns = validate_kube_ident(namespace, "Namespace")?;
    let svc = validate_kube_ident(service, "Service")?;
    if remote_port == 0 {
        return Err("Kubernetes Service 端口不能为 0。".into());
    }
    let mut cmd = tokio::process::Command::new("kubectl");
    #[cfg(target_os = "macos")]
    if let Ok(path) = crate::kube::cli_path() {
        cmd.env("PATH", path);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    if !kube_context.trim().is_empty() {
        let ctx = validate_kube_ident(kube_context, "Context")?;
        cmd.args(["--context", &ctx]);
    }
    let svc_target = if svc.contains('/') {
        svc
    } else {
        format!("svc/{svc}")
    };
    cmd.args([
        "-n",
        &ns,
        "port-forward",
        "--address",
        "127.0.0.1",
        &svc_target,
        &format!("0:{remote_port}"),
    ])
    .stdin(Stdio::null())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped())
    .kill_on_drop(true);

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("启动 kubectl port-forward 失败（请确认本机已安装 kubectl）：{e}"))?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| "无法读取 kubectl port-forward 输出流。".to_string())?;
    let stderr = child.stderr.take();
    let mut reader = BufReader::new(stdout).lines();

    let wait_res = timeout(Duration::from_secs(12), async {
        while let Ok(Some(line)) = reader.next_line().await {
            if let Some(port) = parse_kubectl_forward_port(&line) {
                return Ok::<u16, String>(port);
            }
        }
        let mut err_buf = String::new();
        if let Some(mut se) = stderr {
            use tokio::io::AsyncReadExt;
            let mut bytes = Vec::new();
            let _ = se.read_to_end(&mut bytes).await;
            err_buf = String::from_utf8_lossy(&bytes).trim().to_string();
        }
        Err(if err_buf.is_empty() {
            "kubectl port-forward 未输出监听端口即退出。".into()
        } else {
            format!("kubectl port-forward 启动失败：{err_buf}")
        })
    })
    .await;

    match wait_res {
        Ok(Ok(local_port)) => Ok(LoopbackTunnelGuard {
            local_port,
            cancel: CancellationToken::new(),
            child: Some(child),
        }),
        Ok(Err(e)) => {
            let _ = child.kill().await;
            Err(e)
        }
        Err(_) => {
            let _ = child.kill().await;
            Err("建立 Kubernetes Service 端口转发超时（12s）。".into())
        }
    }
}

/// Start an ephemeral loopback tunnel if `channel` is SSH or Kubernetes; returns `None` for Direct.
pub async fn open_loopback_if_needed(
    store: &Mutex<Store>,
    channel: &InfraChannel,
) -> Result<Option<LoopbackTunnelGuard>, String> {
    match channel {
        InfraChannel::Direct { .. } => Ok(None),
        InfraChannel::SshTunnel {
            ssh_host_id,
            target_host,
            target_port,
        } => {
            let (host, port) = validate_host_port(target_host, *target_port)?;
            let cancel = CancellationToken::new();
            let local_port = ssh_tunnel::start_ssh_loopback_forward(
                store,
                *ssh_host_id,
                host,
                port,
                cancel.clone(),
            )
            .await?;
            Ok(Some(LoopbackTunnelGuard {
                local_port,
                cancel,
                child: None,
            }))
        }
        InfraChannel::KubeService {
            kube_context,
            namespace,
            service,
            port,
        } => {
            let guard =
                start_kube_service_loopback(kube_context, namespace, service, *port).await?;
            Ok(Some(guard))
        }
    }
}

/// Execute async stream work over Direct TCP, SSH `direct-tcpip`, or Kubernetes Service forward.
pub async fn with_tcp_stream<T, F, Fut>(
    store: &Mutex<Store>,
    channel: &InfraChannel,
    op_timeout: Duration,
    work: F,
) -> Result<T, String>
where
    F: FnOnce(Box<dyn AsyncBiStream>) -> Fut + Send,
    Fut: std::future::Future<Output = Result<T, String>> + Send,
{
    match channel {
        InfraChannel::Direct { host, port } => {
            let (h, p) = validate_host_port(host, *port)?;
            let addr = format!("{h}:{p}");
            let tcp = timeout(Duration::from_secs(10), TcpStream::connect(&addr))
                .await
                .map_err(|_| format!("连接 {addr} 超时（10s）。"))?
                .map_err(|e| format!("连接 {addr} 失败：{e}"))?;
            let _ = tcp.set_nodelay(true);
            timeout(op_timeout, work(Box::new(tcp)))
                .await
                .map_err(|_| format!("请求执行超时（{}s）。", op_timeout.as_secs()))?
        }
        InfraChannel::SshTunnel {
            ssh_host_id,
            target_host,
            target_port,
        } => {
            let (h, p) = validate_host_port(target_host, *target_port)?;
            let (stream, _timing) =
                ssh_tunnel::open_pooled_direct_tcpip_stream(store, *ssh_host_id, &h, p).await?;
            timeout(op_timeout, work(stream))
                .await
                .map_err(|_| format!("经 SSH 隧道执行请求超时（{}s）。", op_timeout.as_secs()))?
        }
        InfraChannel::KubeService {
            kube_context,
            namespace,
            service,
            port,
        } => {
            let guard =
                start_kube_service_loopback(kube_context, namespace, service, *port).await?;
            let addr = format!("127.0.0.1:{}", guard.local_port);
            let tcp = timeout(Duration::from_secs(8), TcpStream::connect(&addr))
                .await
                .map_err(|_| format!("连接 K8s 本地转发端口 {addr} 超时。"))?
                .map_err(|e| format!("连接 K8s 本地转发端口 {addr} 失败：{e}"))?;
            let _ = tcp.set_nodelay(true);
            let result = timeout(op_timeout, work(Box::new(tcp)))
                .await
                .map_err(|_| format!("经 K8s Service 转发执行超时（{}s）。", op_timeout.as_secs()))?;
            drop(guard);
            result
        }
    }
}

/// Process-wide pooled `reqwest::Client` instances (`strict` TLS and `allow_invalid_certs`)
/// so HTTP/S3/ClickHouse/MQ/Observability/Registry requests reuse TLS root stores and
/// keep-alive TCP connection pools instead of rebuilding a fresh client per call.
pub fn shared_http_client(allow_invalid_certs: bool) -> Result<reqwest::Client, String> {
    static STRICT: OnceLock<Result<reqwest::Client, String>> = OnceLock::new();
    static INSECURE: OnceLock<Result<reqwest::Client, String>> = OnceLock::new();
    let cell = if allow_invalid_certs { &INSECURE } else { &STRICT };
    cell.get_or_init(|| {
        reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .pool_idle_timeout(Duration::from_secs(60))
            .pool_max_idle_per_host(8)
            .tcp_nodelay(true)
            .danger_accept_invalid_certs(allow_invalid_certs)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|e| format!("初始化共享 HTTP 客户端失败：{e}"))
    })
    .clone()
}

/// Prepared tunneled HTTP endpoint with a matching `reqwest::Client` and rewritten URL.
pub struct TunneledHttpContext {
    pub client: reqwest::Client,
    pub effective_url: String,
    pub host_header: Option<String>,
    pub timeout: Duration,
    pub _guard: Option<LoopbackTunnelGuard>,
}

impl TunneledHttpContext {
    /// Create a `RequestBuilder` bound to `effective_url`, per-request `timeout`, and any
    /// preserved tunnel `Host` header.
    pub fn request(&self, method: reqwest::Method) -> reqwest::RequestBuilder {
        let mut req = self
            .client
            .request(method, &self.effective_url)
            .timeout(self.timeout);
        if let Some(ref host_hdr) = self.host_header {
            req = req.header("Host", host_hdr);
        }
        req
    }
}

/// Prepare a `reqwest::Client` + effective URL that transparently routes HTTP or HTTPS
/// through `Direct`, `SshTunnel`, or `KubeService` while preserving original `Host` / SNI.
pub async fn prepare_http_context(
    store: &Mutex<Store>,
    raw_url: &str,
    channel: &InfraChannel,
    allow_invalid_certs: bool,
    op_timeout: Duration,
) -> Result<TunneledHttpContext, String> {
    let trimmed = raw_url.trim();
    let parsed = reqwest::Url::parse(trimmed)
        .map_err(|e| format!("无效的 HTTP/HTTPS URL「{trimmed}」：{e}"))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err("仅支持 http:// 或 https:// 协议。".into());
    }
    let orig_host = parsed
        .host_str()
        .filter(|h| !h.is_empty())
        .ok_or_else(|| "URL 缺少主机名。".to_string())?
        .to_string();
    let orig_port = parsed.port_or_known_default().unwrap_or(80);
    let default_port = if parsed.scheme() == "https" { 443 } else { 80 };
    let host_header_val = if orig_port == default_port {
        orig_host.clone()
    } else {
        format!("{orig_host}:{orig_port}")
    };

    // IP 地址不会经过 DNS 覆写。隧道只监听本机，不能把请求改发到远端的同号端口。
    let tls = parsed.scheme() == "https";
    if tls
        && !matches!(channel, InfraChannel::Direct { .. })
        && parsed.domain().is_none()
        && orig_host != "127.0.0.1"
    {
        return Err(
            "HTTPS 隧道请使用证书对应的域名。Use the certificate hostname for HTTPS tunnels."
                .into(),
        );
    }
    let Some(guard) = open_loopback_if_needed(store, channel).await? else {
        return Ok(TunneledHttpContext {
            client: shared_http_client(allow_invalid_certs)?,
            effective_url: parsed.to_string(),
            host_header: None,
            timeout: op_timeout,
            _guard: None,
        });
    };

    let mut rewritten = parsed;
    rewritten
        .set_port(Some(guard.local_port))
        .map_err(|_| "改写隧道端口失败。".to_string())?;
    // 本地转发不能交给系统代理。HTTPS 保留原域名做证书校验，只改变实际拨号地址。
    let mut builder = reqwest::Client::builder()
        .no_proxy()
        .timeout(op_timeout)
        .connect_timeout(Duration::from_secs(10))
        .tcp_nodelay(true)
        .danger_accept_invalid_certs(allow_invalid_certs)
        .redirect(reqwest::redirect::Policy::none());
    if tls {
        let addr = SocketAddr::from(([127, 0, 0, 1], guard.local_port));
        builder = builder.resolve_to_addrs(&orig_host, &[addr]);
    } else {
        rewritten
            .set_host(Some("127.0.0.1"))
            .map_err(|_| "改写环回地址失败。".to_string())?;
    }
    let client = builder
        .build()
        .map_err(|e| format!("初始化 HTTP 客户端失败：{e}"))?;
    Ok(TunneledHttpContext {
        client,
        effective_url: rewritten.to_string(),
        host_header: Some(host_header_val),
        timeout: op_timeout,
        _guard: Some(guard),
    })
}

// ── Shared `infra_connections` CRUD, Keychain Secrets & Write Guard (M6–M8) ──

pub fn infra_secret_key(id: &str) -> String {
    format!("infra.{id}.secret")
}

/// Async helper that offloads OS Keychain lookup (`secrets::get`) onto Tokio's blocking pool
/// so async runtime worker threads never stall on macOS Keychain IPC.
pub async fn load_infra_conn_and_secret_async(
    store: &Mutex<Store>,
    connection_id: &str,
) -> Result<(InfraConnection, String), String> {
    let conn = {
        let s = store.lock().map_err(|e| e.to_string())?;
        s.infra_connection_get(connection_id)?
    };
    let secret_key = infra_secret_key(&conn.id);
    let secret = tokio::task::spawn_blocking(move || {
        secrets::get_cached(&secret_key, Duration::from_secs(30))
            .ok()
            .flatten()
            .unwrap_or_default()
    })
    .await
    .map_err(|e| format!("读取基础设施凭据任务失败：{e}"))?;
    Ok((conn, secret))
}

pub fn channel_for_infra(conn: &InfraConnection, fallback_port: u16) -> Result<InfraChannel, String> {
    let port_hint = if conn.port > 0 { conn.port } else { fallback_port };
    match conn.channel_kind.trim().to_ascii_lowercase().as_str() {
        "ssh" | "ssh_tunnel" => {
            let hid = conn
                .ssh_host_id
                .ok_or_else(|| "SSH 隧道通道必须选择目标 SSH 主机。".to_string())?;
            let (host, port, _) = parse_endpoint_host_port(&conn.endpoint, port_hint)?;
            Ok(InfraChannel::SshTunnel {
                ssh_host_id: hid,
                target_host: host,
                target_port: port,
            })
        }
        "kube" | "k8s" | "kube_service" => {
            let (_, parsed_port, _) = parse_endpoint_host_port(&conn.endpoint, port_hint)
                .unwrap_or_else(|_| ("127.0.0.1".into(), port_hint.max(1), false));
            Ok(InfraChannel::KubeService {
                kube_context: conn.kube_context.clone(),
                namespace: conn.kube_namespace.clone(),
                service: conn.kube_service.clone(),
                port: if conn.kube_port > 0 {
                    conn.kube_port
                } else {
                    parsed_port
                },
            })
        }
        _ => {
            let (host, port, _) = parse_endpoint_host_port(&conn.endpoint, port_hint)?;
            Ok(InfraChannel::Direct { host, port })
        }
    }
}

pub fn base_http_url_for_infra(conn: &InfraConnection, fallback_port: u16) -> Result<String, String> {
    let raw = conn.endpoint.trim();
    if raw.is_empty() {
        return Err("连接地址不能为空。".into());
    }
    if raw.starts_with("http://") || raw.starts_with("https://") {
        return Ok(raw.trim_end_matches('/').to_string());
    }
    let scheme = if conn.ssl_mode.eq_ignore_ascii_case("require") {
        "https"
    } else {
        "http"
    };
    let port_hint = if conn.port > 0 { conn.port } else { fallback_port };
    if raw.contains(':') {
        Ok(format!("{scheme}://{}", raw.trim_end_matches('/')))
    } else if port_hint > 0 {
        Ok(format!("{scheme}://{}:{port_hint}", raw.trim_end_matches('/')))
    } else {
        Ok(format!("{scheme}://{}", raw.trim_end_matches('/')))
    }
}

pub fn pct_encode_segment(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for b in raw.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(*b as char);
        } else {
            use std::fmt::Write;
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

pub fn check_infra_write_guard(
    conn: &InfraConnection,
    confirm: bool,
    action: &str,
) -> Result<(), String> {
    let is_prod = conn.env_tag.eq_ignore_ascii_case("prod");
    if (conn.read_only || is_prod) && !confirm {
        let label = if is_prod { "生产环境 (PROD)" } else { "只读保护" };
        return Err(format!(
            "WRITE_GUARD_REQUIRED:「{}」已启用{label}保护，执行 {action} 需要二次确认。",
            conn.name
        ));
    }
    Ok(())
}

#[tauri::command]
pub fn infra_connection_list(
    store: tauri::State<'_, Mutex<Store>>,
    category: Option<String>,
) -> Result<Vec<InfraConnection>, String> {
    let s = store.lock().map_err(|e| e.to_string())?;
    s.infra_connection_list(category.as_deref())
}

#[tauri::command]
pub fn infra_connection_save(
    store: tauri::State<'_, Mutex<Store>>,
    input: InfraConnectionInput,
) -> Result<InfraConnection, String> {
    let rec = {
        let s = store.lock().map_err(|e| e.to_string())?;
        s.infra_connection_save(&input)?
    };
    if let Some(secret) = input.secret.as_deref() {
        if !secret.is_empty() {
            secrets::set(&infra_secret_key(&rec.id), secret)?;
        }
    }
    Ok(rec)
}

#[tauri::command]
pub fn infra_connection_delete(
    store: tauri::State<'_, Mutex<Store>>,
    id: String,
) -> Result<bool, String> {
    let deleted = {
        let s = store.lock().map_err(|e| e.to_string())?;
        s.infra_connection_delete(&id)?
    };
    let _ = secrets::delete(&infra_secret_key(id.trim()));
    Ok(deleted)
}
