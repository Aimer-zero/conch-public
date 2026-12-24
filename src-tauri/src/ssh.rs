//! M2 Task 3：SSH 连接与认证核心（russh 0.63）。
//!
//! 独立纯函数层：不依赖 SessionManager（Task 5 才接入）。
//! 三种认证：`Password` / `Key{path,passphrase}` / `Agent`（ssh-agent）。
//! host key 策略：`KeyPolicy::AcceptAll`（仅测试）与
//! `KeyPolicy::Check{known, captured}`（比对已知指纹，回捕服务器指纹）。
//!
//! API 适配说明（相对计划书伪码，russh 0.63.3 实际 API）：
//! - Handler trait 为原生 async fn in trait（RPITIT），无需第三方宏包装；
//! - `check_server_key` 收到 `&russh::keys::PublicKeyOrCertificate`，
//!   经 `.public_key()` 取出 `PublicKey` 再取指纹；
//! - `authenticate_password` 返回 `Result<AuthResult, _>`，用 `.success()` 判定；
//! - 公钥认证用 `authenticate_publickey(user, PrivateKeyWithHashAlg)`；
//! - agent 认证：`AgentClient::connect_env()` + `request_identities()`
//!   + `authenticate_publickey_with(user, pk, hash_alg, &mut agent)`。

use russh::client::AuthResult;
use serde::Serialize;
use std::collections::HashMap;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::{
    atomic::{AtomicU64, Ordering},
    Arc, Mutex,
};
use std::task::{Context, Poll};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf};
use tokio_util::sync::CancellationToken;

/// 密钥路径的前导 `~` 展开为用户 home 目录（`~` 本身或 `~/...`）。
/// 覆盖旧版手工输入的路径与
/// `~/.ssh/config` 导入的 `IdentityFile`（原样落库，不带展开）。
/// home 环境变量（unix HOME / windows USERPROFILE）缺失时原样返回，交由下游报 IO 错误。
pub(crate) fn expand_tilde(p: &str) -> String {
    let home = std::env::var("HOME")
        .or_else(|_| std::env::var("USERPROFILE"))
        .ok();
    match (p, home) {
        ("~", Some(h)) => h,
        (rest, Some(h)) if rest.starts_with("~/") => std::path::Path::new(&h)
            .join(&rest[2..])
            .to_string_lossy()
            .into_owned(),
        _ => p.to_string(),
    }
}

/// 认证凭据。
#[derive(Debug, Clone)]
pub enum AuthCred {
    Password(String),
    Key {
        path: String,
        passphrase: Option<String>,
        cert_path: Option<String>,
    },
    Agent,
    KeyboardInteractive,
}

/// FIDO2 / U2F hardware security key touch notification payload emitted on `ssh-fido-touch`.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FidoTouchEvent {
    pub sid: String,
    pub active: bool,
    pub key_label: String,
    pub algorithm: String,
}

pub type FidoNotifier = Arc<dyn Fn(FidoTouchEvent) + Send + Sync>;

struct FidoTouchGuard {
    notifier: Option<FidoNotifier>,
    key_label: String,
    algorithm: String,
}

impl FidoTouchGuard {
    fn start(notifier: Option<&FidoNotifier>, key_label: String, algorithm: String) -> Self {
        if let Some(cb) = notifier {
            cb(FidoTouchEvent {
                sid: String::new(),
                active: true,
                key_label: key_label.clone(),
                algorithm: algorithm.clone(),
            });
        }
        Self {
            notifier: notifier.cloned(),
            key_label,
            algorithm,
        }
    }
}

impl Drop for FidoTouchGuard {
    fn drop(&mut self) {
        if let Some(ref cb) = self.notifier {
            cb(FidoTouchEvent {
                sid: String::new(),
                active: false,
                key_label: self.key_label.clone(),
                algorithm: self.algorithm.clone(),
            });
        }
    }
}

/// M4-1：每主机连接选项（keepalive + 连接/认证超时），由 `commands::connect_opts`
/// 从 Host 记录装配；默认值与 hosts 表列 DEFAULT 一致。
///
/// keepalive 语义（russh 0.63 原生）：`keepalive_interval` 内无任何数据收到即发探测，
/// 连续 `keepalive_max` 次无响应由 russh 断开连接——读循环随之 break 并 emit
/// `exit://` reason="disconnected"，前端既有退避重连自动接管。
#[derive(Clone)]
pub struct ConnectOpts {
    /// None = 禁用 keepalive
    pub keepalive_interval: Option<Duration>,
    pub keepalive_max: usize,
    pub connect_timeout: Duration,
    pub auth_timeout: Duration,
    pub forward_agent: bool,
    pub forward_x11: crate::x11::X11ForwardMode,
    pub proxy: Option<crate::ssh_proxy::ProxyConfig>,
    /// Per-host opt-in compatibility for legacy SSH devices (DH-SHA1 / CBC / HMAC-SHA1 / ssh-rsa).
    pub legacy_crypto: bool,
    /// Optional callback invoked around FIDO2 (`sk-*`) hardware signing calls.
    pub fido_notifier: Option<FidoNotifier>,
    /// Present only for an interactive connection; never stored with host credentials.
    pub auth_responder: Option<crate::auth::Responder>,
}

impl std::fmt::Debug for ConnectOpts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ConnectOpts")
            .field("keepalive_interval", &self.keepalive_interval)
            .field("keepalive_max", &self.keepalive_max)
            .field("connect_timeout", &self.connect_timeout)
            .field("auth_timeout", &self.auth_timeout)
            .field("forward_agent", &self.forward_agent)
            .field("forward_x11", &self.forward_x11)
            .field("proxy", &self.proxy)
            .field("legacy_crypto", &self.legacy_crypto)
            .field("has_fido_notifier", &self.fido_notifier.is_some())
            .field("has_auth_responder", &self.auth_responder.is_some())
            .finish()
    }
}

impl Default for ConnectOpts {
    fn default() -> Self {
        Self {
            keepalive_interval: Some(Duration::from_secs(30)),
            keepalive_max: 3,
            connect_timeout: Duration::from_secs(15),
            auth_timeout: Duration::from_secs(30),
            forward_agent: false,
            forward_x11: crate::x11::X11ForwardMode::Off,
            proxy: None,
            legacy_crypto: false,
            fido_notifier: None,
            auth_responder: None,
        }
    }
}

/// Build SSH algorithm preferences for a connection.
/// - Default (`legacy_crypto = false`): strict modern defaults (`russh::Preferred::DEFAULT`).
/// - Opt-in (`legacy_crypto = true`): preserves modern algorithms first, then appends legacy
///   KEX / cipher / MAC fallbacks for old Linux (CentOS 6 / OpenSSH < 7) and network switches.
pub(crate) fn preferred_for(legacy_crypto: bool) -> russh::Preferred {
    if !legacy_crypto {
        return russh::Preferred::DEFAULT;
    }
    let mut kex = russh::Preferred::DEFAULT.kex.into_owned();
    for alg in [
        russh::kex::ECDH_SHA2_NISTP256,
        russh::kex::ECDH_SHA2_NISTP384,
        russh::kex::ECDH_SHA2_NISTP521,
        russh::kex::DH_G14_SHA1,
        russh::kex::DH_GEX_SHA1,
        russh::kex::DH_G1_SHA1,
    ] {
        if !kex.contains(&alg) {
            kex.push(alg);
        }
    }
    let mut cipher = russh::Preferred::DEFAULT.cipher.into_owned();
    for alg in [
        russh::cipher::AES_128_GCM,
        russh::cipher::AES_256_CBC,
        russh::cipher::AES_192_CBC,
        russh::cipher::AES_128_CBC,
    ] {
        if !cipher.contains(&alg) {
            cipher.push(alg);
        }
    }
    let mut mac = russh::Preferred::DEFAULT.mac.into_owned();
    for alg in [russh::mac::HMAC_SHA1_ETM, russh::mac::HMAC_SHA1] {
        if !mac.contains(&alg) {
            mac.push(alg);
        }
    }
    russh::Preferred {
        kex: std::borrow::Cow::Owned(kex),
        cipher: std::borrow::Cow::Owned(cipher),
        mac: std::borrow::Cow::Owned(mac),
        ..russh::Preferred::DEFAULT
    }
}

/// Live traffic & connection counters shared between `SshHandler` and `TunnelManager` for `-R` tunnels.
#[derive(Default)]
pub struct TunnelCounters {
    pub active_conns: AtomicU64,
    pub total_conns: AtomicU64,
    pub bytes_tx: AtomicU64,
    pub bytes_rx: AtomicU64,
}

#[derive(Clone)]
pub struct RemoteForwardEntry {
    pub local_host: String,
    pub local_port: u16,
    pub counters: Arc<TunnelCounters>,
    pub cancel: CancellationToken,
}

/// Per-SSH-connection registry for remote port forwarding (`-R` / `forwarded-tcpip`) routes.
#[derive(Clone)]
pub struct RemoteForwardRegistry {
    entries: Arc<Mutex<HashMap<(String, u32), RemoteForwardEntry>>>,
    semaphore: Arc<tokio::sync::Semaphore>,
}

impl Default for RemoteForwardRegistry {
    fn default() -> Self {
        Self {
            entries: Arc::new(Mutex::new(HashMap::new())),
            semaphore: Arc::new(tokio::sync::Semaphore::new(64)),
        }
    }
}

impl RemoteForwardRegistry {
    pub fn register(
        &self,
        bind_host: String,
        bind_port: u32,
        entry: RemoteForwardEntry,
    ) -> Result<(), String> {
        let mut map = self.entries.lock().map_err(|e| e.to_string())?;
        let key = (bind_host, bind_port);
        if map.contains_key(&key) {
            return Err("该远端监听地址与端口已存在转发规则".into());
        }
        map.insert(key, entry);
        Ok(())
    }

    pub fn unregister(&self, bind_host: &str, bind_port: u32) -> Option<RemoteForwardEntry> {
        let mut map = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        let removed = map.remove(&(bind_host.to_string(), bind_port));
        if let Some(ref e) = removed {
            e.cancel.cancel();
        }
        removed
    }

    pub fn lookup(&self, connected_address: &str, connected_port: u32) -> Option<RemoteForwardEntry> {
        let map = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, e)) = map
            .iter()
            .find(|((host, port), _)| *port == connected_port && host == connected_address)
        {
            return Some(e.clone());
        }
        for fallback in ["", "0.0.0.0", "127.0.0.1", "localhost", "::", "::1"] {
            if let Some((_, e)) = map
                .iter()
                .find(|((host, port), _)| *port == connected_port && host == fallback)
            {
                return Some(e.clone());
            }
        }
        None
    }

    pub fn clear_all(&self) {
        let mut map = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        for (_, entry) in map.drain() {
            entry.cancel.cancel();
        }
    }

    pub fn len(&self) -> usize {
        self.entries.lock().unwrap_or_else(|e| e.into_inner()).len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

struct RemoteCountingStream<S> {
    inner: S,
    tx: Arc<TunnelCounters>,
}

impl<S: AsyncRead + Unpin> AsyncRead for RemoteCountingStream<S> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        let before = buf.filled().len();
        let res = Pin::new(&mut self.inner).poll_read(cx, buf);
        if let Poll::Ready(Ok(())) = &res {
            let delta = buf.filled().len().saturating_sub(before);
            if delta > 0 {
                self.tx.bytes_tx.fetch_add(delta as u64, Ordering::Relaxed);
            }
        }
        res
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for RemoteCountingStream<S> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        let res = Pin::new(&mut self.inner).poll_write(cx, buf);
        if let Poll::Ready(Ok(n)) = &res {
            if *n > 0 {
                self.tx.bytes_rx.fetch_add(*n as u64, Ordering::Relaxed);
            }
        }
        res
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

/// host key 校验策略。
pub enum KeyPolicy {
    /// 仅隔离测试；生产连接必须使用 Check。
    AcceptAll,
    /// 比对 Host CA (`@cert-authority`) / `@revoked` / 已知指纹，并将判定写入 `captured`。
    Check {
        host: String,
        port: u16,
        known: Option<String>,
        trust: Arc<crate::ssh_pki::HostTrustStore>,
        captured: Arc<Mutex<Option<crate::ssh_pki::CapturedHostKey>>>,
    },
}

impl KeyPolicy {
    /// Convenience constructor for plain TOFU checks without custom Host CAs.
    pub fn check_tofu(
        host: impl Into<String>,
        port: u16,
        known: Option<String>,
        captured: Arc<Mutex<Option<crate::ssh_pki::CapturedHostKey>>>,
    ) -> Self {
        Self::Check {
            host: host.into(),
            port,
            known,
            trust: Arc::new(crate::ssh_pki::HostTrustStore::default()),
            captured,
        }
    }
}

pub struct SshHandler {
    policy: KeyPolicy,
    forward_agent: bool,
    remote_forwards: RemoteForwardRegistry,
    x11: Option<crate::x11::X11SessionState>,
}

impl russh::client::Handler for SshHandler {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        server_public_key: &russh::keys::PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        match &self.policy {
            KeyPolicy::AcceptAll => Ok(true),
            KeyPolicy::Check {
                host,
                port,
                known,
                trust,
                captured,
            } => {
                let verdict = crate::ssh_pki::verify_server_key(
                    host,
                    *port,
                    server_public_key,
                    known.as_deref(),
                    trust,
                );
                let accepted = verdict.is_accepted();
                let record = crate::ssh_pki::CapturedHostKey {
                    fingerprint: verdict.fingerprint().to_string(),
                    algorithm: server_public_key.public_key().algorithm().as_str().to_string(),
                    verdict,
                };
                *captured.lock().unwrap_or_else(|e| e.into_inner()) = Some(record);
                Ok(accepted)
            }
        }
    }

    async fn server_channel_open_agent_forward(
        &mut self,
        channel: russh::Channel<russh::client::Msg>,
        reply: russh::client::ChannelOpenHandle,
        _session: &mut russh::client::Session,
    ) -> Result<(), Self::Error> {
        if !self.forward_agent {
            reply
                .reject(russh::ChannelOpenFailure::AdministrativelyProhibited)
                .await;
            return Ok(());
        }
        #[cfg(unix)]
        {
            let Some(sock) = std::env::var_os("SSH_AUTH_SOCK").filter(|s| !s.is_empty()) else {
                reply
                    .reject(russh::ChannelOpenFailure::ConnectFailed)
                    .await;
                return Ok(());
            };
            let Ok(mut agent_stream) = tokio::net::UnixStream::connect(&sock).await else {
                reply
                    .reject(russh::ChannelOpenFailure::ConnectFailed)
                    .await;
                return Ok(());
            };
            reply.accept().await;
            tokio::spawn(async move {
                let mut ch_stream = channel.into_stream();
                let _ = tokio::io::copy_bidirectional(&mut ch_stream, &mut agent_stream).await;
            });
            Ok(())
        }
        #[cfg(windows)]
        {
            let pipe = std::env::var_os("SSH_AUTH_SOCK")
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| r"\\.\pipe\openssh-ssh-agent".into());
            let Ok(mut agent_stream) =
                tokio::net::windows::named_pipe::ClientOptions::new().open(&pipe)
            else {
                reply
                    .reject(russh::ChannelOpenFailure::ConnectFailed)
                    .await;
                return Ok(());
            };
            reply.accept().await;
            tokio::spawn(async move {
                let mut ch_stream = channel.into_stream();
                let _ = tokio::io::copy_bidirectional(&mut ch_stream, &mut agent_stream).await;
            });
            Ok(())
        }
        #[cfg(not(any(unix, windows)))]
        {
            let _ = channel;
            reply
                .reject(russh::ChannelOpenFailure::ConnectFailed)
                .await;
            Ok(())
        }
    }

    async fn server_channel_open_forwarded_tcpip(
        &mut self,
        channel: russh::Channel<russh::client::Msg>,
        connected_address: &str,
        connected_port: u32,
        _originator_address: &str,
        _originator_port: u32,
        reply: russh::client::ChannelOpenHandle,
        _session: &mut russh::client::Session,
    ) -> Result<(), Self::Error> {
        let Some(entry) = self.remote_forwards.lookup(connected_address, connected_port) else {
            reply
                .reject(russh::ChannelOpenFailure::AdministrativelyProhibited)
                .await;
            return Ok(());
        };
        if entry.cancel.is_cancelled() {
            reply
                .reject(russh::ChannelOpenFailure::AdministrativelyProhibited)
                .await;
            return Ok(());
        }
        let Ok(permit) = self.remote_forwards.semaphore.clone().try_acquire_owned() else {
            reply
                .reject(russh::ChannelOpenFailure::ResourceShortage)
                .await;
            return Ok(());
        };
        reply.accept().await;
        tokio::spawn(async move {
            let _permit = permit;
            entry.counters.active_conns.fetch_add(1, Ordering::Relaxed);
            entry.counters.total_conns.fetch_add(1, Ordering::Relaxed);
            let dialed = tokio::select! {
                _ = entry.cancel.cancelled() => None,
                res = tokio::time::timeout(
                    Duration::from_secs(10),
                    tokio::net::TcpStream::connect((entry.local_host.as_str(), entry.local_port)),
                ) => res.ok().and_then(Result::ok),
            };
            if let Some(tcp) = dialed {
                let mut counted = RemoteCountingStream {
                    inner: tcp,
                    tx: Arc::clone(&entry.counters),
                };
                let mut ssh_stream = channel.into_stream();
                let _ = tokio::select! {
                    _ = entry.cancel.cancelled() => Ok((0, 0)),
                    res = tokio::io::copy_bidirectional(&mut counted, &mut ssh_stream) => res,
                };
            } else {
                let _ = channel.close().await;
            }
            entry.counters.active_conns.fetch_sub(1, Ordering::Relaxed);
        });
        Ok(())
    }

    async fn server_channel_open_x11(
        &mut self,
        channel: russh::Channel<russh::client::Msg>,
        _originator_address: &str,
        _originator_port: u32,
        reply: russh::client::ChannelOpenHandle,
        _session: &mut russh::client::Session,
    ) -> Result<(), Self::Error> {
        let Some(ref x11_state) = self.x11 else {
            reply
                .reject(russh::ChannelOpenFailure::AdministrativelyProhibited)
                .await;
            return Ok(());
        };
        crate::x11::handle_incoming_x11_channel(x11_state.clone(), channel, reply).await;
        Ok(())
    }
}

pub struct ConnectOutcome {
    pub handle: russh::client::Handle<SshHandler>,
    pub remote_forwards: RemoteForwardRegistry,
    pub x11: Option<crate::x11::X11SessionState>,
}

// 手动实现（russh::client::Handle 未实现 Debug），供测试 `expect_err` 使用。
impl std::fmt::Debug for ConnectOutcome {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ConnectOutcome").finish_non_exhaustive()
    }
}

/// Resolve the RSA signature hash algorithm to use for an RSA key.
/// - `Ok(Some(alg))`: server advertised `server-sig-algs`; respect its negotiated algorithm (`Sha512`, `Sha256`, or `None` for legacy `ssh-rsa`).
/// - `Ok(None)` or `Err(_)`: server did not advertise `server-sig-algs`; if `legacy_crypto` is enabled,
///   fall back to legacy `ssh-rsa` (`None`), otherwise fall back to `rsa-sha2-512` (OpenSSH >= 8.8).
pub(crate) fn pick_rsa_hash_for(
    negotiated: Result<Option<Option<russh::keys::HashAlg>>, russh::Error>,
    legacy_crypto: bool,
) -> Option<russh::keys::HashAlg> {
    match negotiated {
        Ok(Some(alg)) => alg,
        Ok(None) | Err(_) => {
            if legacy_crypto {
                None
            } else {
                Some(russh::keys::HashAlg::Sha512)
            }
        }
    }
}

/// SHA256:xxx 形式的公钥指纹。
pub fn fingerprint(key: &russh::keys::PublicKey) -> String {
    key.fingerprint(russh::keys::HashAlg::Sha256).to_string()
}

pub async fn connect(
    host: &str,
    port: u16,
    user: &str,
    cred: &AuthCred,
    policy: KeyPolicy,
    opts: &ConnectOpts,
) -> Result<ConnectOutcome, String> {
    connect_via(host, port, user, cred, policy, opts, None).await
}

/// Resolve an OpenSSH user certificate for `key`:
/// - Explicit `cert_path` (if `Some(non_empty)`) is strictly validated (returns `(cert, true)`).
/// - Otherwise checks sibling `<expanded_key_path>-cert.pub` (returns `(cert, false)` if present).
pub(crate) fn resolve_user_cert(
    expanded_key_path: &str,
    explicit_cert_path: Option<&str>,
    key: &russh::keys::PrivateKey,
) -> Result<Option<(russh::keys::Certificate, bool)>, String> {
    let explicit = explicit_cert_path
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(expand_tilde);

    let (cert_file, is_explicit) = match explicit {
        Some(p) => (p, true),
        None => {
            let sibling = format!("{expanded_key_path}-cert.pub");
            if std::path::Path::new(&sibling).is_file() {
                (sibling, false)
            } else {
                return Ok(None);
            }
        }
    };

    let cert_meta = std::fs::metadata(&cert_file)
        .map_err(|e| format!("读取 OpenSSH 用户证书 {cert_file} 失败：{e}"))?;
    if !cert_meta.is_file() || cert_meta.len() > 128 * 1024 {
        return Err(format!("OpenSSH 用户证书 {cert_file} 无效或超过大小限制（128 KB）"));
    }
    let raw = std::fs::read_to_string(&cert_file)
        .map_err(|e| format!("读取 OpenSSH 用户证书 {cert_file} 失败：{e}"))?;
    let cert = russh::keys::Certificate::from_openssh(raw.trim())
        .map_err(|e| format!("解析 OpenSSH 用户证书 {cert_file} 失败：{e}"))?;

    if cert.cert_type() != russh::keys::ssh_key::certificate::CertType::User {
        if is_explicit {
            return Err("指定的证书不是用户证书（CertType::User）".into());
        }
        return Ok(None);
    }

    if cert.public_key() != key.public_key().key_data() {
        if is_explicit {
            return Err("指定的用户证书与当前私钥不匹配".into());
        }
        return Ok(None);
    }

    let now = crate::ssh_pki::now_unix_secs();
    if now < cert.valid_after() {
        return Err("OpenSSH 用户证书尚未生效，请检查系统时间或证书有效期".into());
    }
    if now >= cert.valid_before() {
        return Err("OpenSSH 用户证书已过期，请重新签发后再连接".into());
    }

    Ok(Some((cert, is_explicit)))
}

const SSH_SK_HELPER_VERSION: u8 = 5;
const SSH_SK_HELPER_SIGN: u32 = 1;

fn ssh_put_string(buf: &mut Vec<u8>, bytes: &[u8]) {
    buf.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
    buf.extend_from_slice(bytes);
}

fn ssh_put_u32(buf: &mut Vec<u8>, v: u32) {
    buf.extend_from_slice(&v.to_be_bytes());
}

fn serialize_sk_private_key(key: &russh::keys::PrivateKey) -> Result<Vec<u8>, String> {
    use russh::keys::ssh_key::private::KeypairData;
    let mut out = Vec::new();
    match key.key_data() {
        KeypairData::SkEd25519(sk) => {
            ssh_put_string(&mut out, b"sk-ssh-ed25519@openssh.com");
            ssh_put_string(&mut out, sk.public().public_key().as_ref());
            ssh_put_string(&mut out, sk.public().application().as_bytes());
            out.push(sk.flags());
            ssh_put_string(&mut out, sk.key_handle());
            ssh_put_string(&mut out, b"");
            Ok(out)
        }
        KeypairData::SkEcdsaSha2NistP256(sk) => {
            ssh_put_string(&mut out, b"sk-ecdsa-sha2-nistp256@openssh.com");
            ssh_put_string(&mut out, b"nistp256");
            ssh_put_string(&mut out, sk.public().ec_point().as_bytes());
            ssh_put_string(&mut out, sk.public().application().as_bytes());
            out.push(sk.flags());
            ssh_put_string(&mut out, sk.key_handle());
            ssh_put_string(&mut out, b"");
            Ok(out)
        }
        _ => Err("密钥不是 FIDO2 硬件安全密钥（sk-ed25519 / sk-ecdsa）".into()),
    }
}

fn find_ssh_sk_helper() -> Option<PathBuf> {
    if let Ok(env_path) = std::env::var("SSH_SK_HELPER") {
        let p = PathBuf::from(env_path.trim());
        if p.is_file() {
            return Some(p);
        }
    }
    // Check Homebrew OpenSSH Cellar first on macOS (Apple's stock binary disables internal FIDO).
    #[cfg(target_os = "macos")]
    for cellar in [
        "/opt/homebrew/Cellar/openssh",
        "/usr/local/Cellar/openssh",
    ] {
        if let Ok(rd) = std::fs::read_dir(cellar) {
            let mut versions: Vec<PathBuf> = rd
                .flatten()
                .map(|e| e.path().join("libexec/ssh-sk-helper"))
                .filter(|p| p.is_file())
                .collect();
            versions.sort();
            if let Some(latest) = versions.pop() {
                return Some(latest);
            }
        }
    }
    for candidate in [
        "/opt/homebrew/libexec/ssh-sk-helper",
        "/usr/local/libexec/ssh-sk-helper",
        "/usr/libexec/ssh-sk-helper",
        "/usr/lib/openssh/ssh-sk-helper",
        "/usr/lib/ssh/ssh-sk-helper",
    ] {
        let p = PathBuf::from(candidate);
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

pub(crate) fn build_sk_helper_sign_frame(
    key: &russh::keys::PrivateKey,
    provider: &str,
    data: &[u8],
    pin: &str,
) -> Result<Vec<u8>, String> {
    let key_blob = serialize_sk_private_key(key)?;
    let mut body = Vec::with_capacity(key_blob.len() + data.len() + 64);
    ssh_put_u32(&mut body, SSH_SK_HELPER_SIGN);
    ssh_put_string(&mut body, &key_blob);
    ssh_put_string(&mut body, provider.as_bytes());
    ssh_put_string(&mut body, data);
    ssh_put_string(&mut body, b""); // alg
    ssh_put_u32(&mut body, 0); // compat
    ssh_put_string(&mut body, pin.as_bytes());

    let mut frame = Vec::with_capacity(5 + body.len());
    ssh_put_u32(&mut frame, (1 + body.len()) as u32);
    frame.push(SSH_SK_HELPER_VERSION);
    frame.extend_from_slice(&body);
    Ok(frame)
}

pub(crate) fn parse_sk_helper_sign_response(frame_payload: &[u8]) -> Result<Vec<u8>, String> {
    if frame_payload.len() < 5 {
        return Err("ssh-sk-helper 响应格式不完整".into());
    }
    let version = frame_payload[0];
    if version != SSH_SK_HELPER_VERSION {
        return Err(format!(
            "ssh-sk-helper 协议版本不匹配（收到 {version}，预期 {SSH_SK_HELPER_VERSION}）"
        ));
    }
    let resp_type = u32::from_be_bytes([
        frame_payload[1],
        frame_payload[2],
        frame_payload[3],
        frame_payload[4],
    ]);
    if resp_type != SSH_SK_HELPER_SIGN {
        return Err(format!("ssh-sk-helper 拒绝签名请求（响应码 {resp_type}）"));
    }
    if frame_payload.len() < 9 {
        return Err("ssh-sk-helper 响应缺少签名数据".into());
    }
    let sig_len = u32::from_be_bytes([
        frame_payload[5],
        frame_payload[6],
        frame_payload[7],
        frame_payload[8],
    ]) as usize;
    let sig_end = 9usize
        .checked_add(sig_len)
        .ok_or_else(|| "ssh-sk-helper 签名长度溢出".to_string())?;
    let sig_blob = frame_payload
        .get(9..sig_end)
        .ok_or_else(|| "ssh-sk-helper 响应签名数据截断".to_string())?;
    Ok(sig_blob.to_vec())
}

#[derive(Debug)]
enum SkHelperError {
    Send(russh::SendError),
    Message(String),
}

impl From<russh::SendError> for SkHelperError {
    fn from(e: russh::SendError) -> Self {
        Self::Send(e)
    }
}

impl std::fmt::Display for SkHelperError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Send(e) => write!(f, "send error: {e}"),
            Self::Message(m) => f.write_str(m),
        }
    }
}

/// Custom `russh::auth::Signer` backed by OpenSSH's platform `ssh-sk-helper` for FIDO2 keys.
struct SshSkHelperSigner {
    key: russh::keys::PrivateKey,
    pin: String,
    key_label: String,
    fido_notifier: Option<FidoNotifier>,
}

impl russh::Signer for SshSkHelperSigner {
    type Error = SkHelperError;

    async fn auth_sign(
        &mut self,
        _key: &russh::keys::agent::AgentIdentity,
        _hash_alg: Option<russh::keys::HashAlg>,
        mut to_sign: Vec<u8>,
    ) -> Result<Vec<u8>, Self::Error> {
        let helper = find_ssh_sk_helper().ok_or_else(|| {
            SkHelperError::Message(
                "未找到系统 ssh-sk-helper，无法直接调用 FIDO2 硬件密钥；请先在终端执行 `ssh-add` 将密钥加载到 ssh-agent，或配置 `SSH_SK_HELPER` / `SSH_SK_PROVIDER` 后重试".into(),
            )
        })?;
        let provider = std::env::var("SSH_SK_PROVIDER")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "internal".into());
        let frame = build_sk_helper_sign_frame(&self.key, &provider, &to_sign, &self.pin)
            .map_err(SkHelperError::Message)?;

        let alg_label = crate::ssh_pki::algorithm_label(&self.key.algorithm());
        let _touch_guard = FidoTouchGuard::start(
            self.fido_notifier.as_ref(),
            self.key_label.clone(),
            alg_label,
        );

        let mut child = tokio::process::Command::new(&helper)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| {
                SkHelperError::Message(format!(
                    "启动 FIDO2 签名助手 {} 失败：{e}；请确认硬件密钥已插入或改用 ssh-agent（`ssh-add`）",
                    helper.display()
                ))
            })?;

        let mut stdin = child
            .stdin
            .take()
            .ok_or_else(|| SkHelperError::Message("无法写入 ssh-sk-helper stdin".into()))?;
        let mut stdout = child
            .stdout
            .take()
            .ok_or_else(|| SkHelperError::Message("无法读取 ssh-sk-helper stdout".into()))?;
        let mut stderr = child.stderr.take();

        stdin.write_all(&frame).await.map_err(|e| {
            SkHelperError::Message(format!("向 ssh-sk-helper 发送签名请求失败：{e}"))
        })?;
        let _ = stdin.shutdown().await;
        drop(stdin);

        let mut len_buf = [0u8; 4];
        if let Err(e) = stdout.read_exact(&mut len_buf).await {
            let mut err_txt = String::new();
            if let Some(se) = stderr.take() {
                let _ = tokio::time::timeout(
                    Duration::from_secs(2),
                    se.take(8192).read_to_string(&mut err_txt),
                )
                .await;
            }
            let _ = tokio::time::timeout(Duration::from_secs(2), child.wait()).await;
            let detail = err_txt.trim();
            return Err(SkHelperError::Message(if detail.is_empty() {
                format!(
                    "FIDO2 硬件密钥签名失败（{e}）。请确认硬件密钥已插入并轻触确认，或在终端执行 `ssh-add` 加载后重试"
                )
            } else {
                format!(
                    "FIDO2 硬件密钥签名失败（{detail}）。请确认硬件密钥已插入、已配置 `SSH_SK_PROVIDER` 或先执行 `ssh-add` 加载到 ssh-agent 后重试"
                )
            }));
        }

        let resp_len = u32::from_be_bytes(len_buf) as usize;
        if resp_len == 0 || resp_len > 64 * 1024 {
            let _ = tokio::time::timeout(Duration::from_secs(2), child.wait()).await;
            return Err(SkHelperError::Message(format!(
                "ssh-sk-helper 返回异常帧长度：{resp_len}"
            )));
        }
        let mut payload = vec![0u8; resp_len];
        stdout.read_exact(&mut payload).await.map_err(|e| {
            SkHelperError::Message(format!("读取 ssh-sk-helper 签名响应失败：{e}"))
        })?;
        let _ = tokio::time::timeout(Duration::from_secs(2), child.wait()).await;

        let sig_blob = parse_sk_helper_sign_response(&payload).map_err(SkHelperError::Message)?;
        ssh_put_string(&mut to_sign, &sig_blob);
        Ok(to_sign)
    }
}

fn auth_rejected() -> AuthResult {
    AuthResult::Failure { remaining_methods: russh::MethodSet::empty(), partial_success: false }
}

fn auth_progressed(result: &AuthResult) -> bool {
    matches!(result, AuthResult::Success | AuthResult::Failure { partial_success: true, .. })
}

async fn authenticate_interactive(
    handle: &mut russh::client::Handle<SshHandler>,
    user: &str,
    opts: &ConnectOpts,
) -> Result<AuthResult, String> {
    use russh::client::KeyboardInteractiveAuthResponse as Reply;
    let respond = opts.auth_responder.as_ref().ok_or("SSH_AUTH_INTERACTIVE_REQUIRED")?;
    let deadline = opts.auth_timeout.max(Duration::from_secs(180));
    tokio::time::timeout(deadline, async {
        let mut reply = tokio::time::timeout(
            opts.auth_timeout,
            handle.authenticate_keyboard_interactive_start(user, None::<String>),
        ).await.map_err(|_| "SSH_AUTH_TIMEOUT")?.map_err(|e| format!("auth: {e}"))?;
        let mut rounds = 0;
        loop {
            match reply {
                Reply::Success => return Ok(AuthResult::Success),
                Reply::Failure { remaining_methods, partial_success } => {
                    return Ok(AuthResult::Failure { remaining_methods, partial_success });
                }
                Reply::InfoRequest { name, instructions, prompts } => {
                    rounds += 1;
                    if rounds > 8 {
                        return Err("SSH_AUTH_TOO_MANY_ROUNDS".into());
                    }
                    let instructions = format!("{name}\n{instructions}");
                    let prompts: Vec<_> = prompts.into_iter().map(|p| crate::auth::Prompt {
                        text: p.prompt, echo: p.echo,
                    }).collect();
                    if prompts.len() > 16 || prompts.iter().any(|p| p.text.len() > 2048) || instructions.len() > 8192 {
                        return Err("SSH_AUTH_INVALID_CHALLENGE".into());
                    }
                    let count = prompts.len();
                    let responses = respond(instructions, prompts).await?;
                    if responses.len() != count || responses.iter().any(|v| v.len() > 4096) {
                        return Err("SSH_AUTH_INVALID_RESPONSE".into());
                    }
                    reply = tokio::time::timeout(
                        opts.auth_timeout,
                        handle.authenticate_keyboard_interactive_respond(responses),
                    ).await.map_err(|_| "SSH_AUTH_TIMEOUT")?.map_err(|e| format!("auth: {e}"))?;
                }
            }
        }
    }).await.map_err(|_| "SSH_AUTH_TIMEOUT".to_owned())?
}

/// A jump is an already authenticated SSH transport, never an unverified TCP proxy.
pub async fn connect_via(
    host: &str, port: u16, user: &str, cred: &AuthCred, policy: KeyPolicy,
    opts: &ConnectOpts, jump: Option<Arc<russh::client::Handle<SshHandler>>>,
) -> Result<ConnectOutcome, String> {
    let x11_state = if opts.forward_x11.is_enabled() {
        let mode = opts.forward_x11;
        match crate::x11::X11SessionState::prepare(mode).await {
            Ok(state) => state,
            Err(err) if mode == crate::x11::X11ForwardMode::Untrusted => {
                return Err(format!("X11_UNTRUSTED_UNAVAILABLE: {err}"));
            }
            Err(err) => {
                eprintln!("[conch] X11 forwarding unavailable, continuing without X11: {err}");
                None
            }
        }
    } else {
        None
    };
    let config = Arc::new(russh::client::Config {
        // Interactive input should not wait for Nagle's small-packet batching.
        nodelay: true,
        keepalive_interval: opts.keepalive_interval,
        keepalive_max: opts.keepalive_max,
        preferred: preferred_for(opts.legacy_crypto),
        ..Default::default()
    });
    let remote_forwards = RemoteForwardRegistry::default();
    let handler = SshHandler {
        policy,
        forward_agent: opts.forward_agent,
        remote_forwards: remote_forwards.clone(),
        x11: x11_state.clone(),
    };
    // TCP+代理+握手整体限时：默认 15s，避免不可路由地址把命令挂死
    let mut handle = tokio::time::timeout(
        opts.connect_timeout,
        async {
            if let Some(jump) = jump {
                let channel = jump
                    .channel_open_direct_tcpip(host, port as u32, "127.0.0.1", 0)
                    .await
                    .map_err(|e| format!("connect {host}:{port}: {e}"))?;
                russh::client::connect_stream(config, channel.into_stream(), handler)
                    .await
                    .map_err(|e| format!("connect {host}:{port}: {e}"))
            } else if let Some(ref proxy) = opts.proxy {
                match proxy {
                    crate::ssh_proxy::ProxyConfig::Http {
                        host: proxy_host,
                        port: proxy_port,
                        credentials,
                    } => {
                        let stream = crate::ssh_proxy::connect_http_proxy(
                            proxy_host,
                            *proxy_port,
                            host,
                            port,
                            credentials.as_ref(),
                            opts.connect_timeout,
                        )
                        .await?;
                        russh::client::connect_stream(config, stream, handler)
                            .await
                            .map_err(|e| format!("connect {host}:{port} via HTTP proxy: {e}"))
                    }
                    crate::ssh_proxy::ProxyConfig::Socks5 {
                        host: proxy_host,
                        port: proxy_port,
                        credentials,
                    } => {
                        let stream = crate::ssh_proxy::connect_socks5_proxy(
                            proxy_host,
                            *proxy_port,
                            host,
                            port,
                            credentials.as_ref(),
                            opts.connect_timeout,
                        )
                        .await?;
                        russh::client::connect_stream(config, stream, handler)
                            .await
                            .map_err(|e| format!("connect {host}:{port} via SOCKS5 proxy: {e}"))
                    }
                    crate::ssh_proxy::ProxyConfig::Command { template } => {
                        let stream =
                            crate::ssh_proxy::spawn_proxy_command(template, host, port, user)?;
                        russh::client::connect_stream(config, stream, handler)
                            .await
                            .map_err(|e| format!("connect {host}:{port} via ProxyCommand: {e}"))
                    }
                }
            } else {
                russh::client::connect(config, (host, port), handler)
                    .await
                    .map_err(|e| format!("connect {host}:{port}: {e}"))
            }
        },
    )
    .await
    .map_err(|_| {
        format!(
            "连接超时（{}s）：{host}:{port}",
            opts.connect_timeout.as_secs()
        )
    })??;

    // Pre-decode Key credential off the Tokio async worker (bounded file read + CPU-heavy
    // Argon2id/bcrypt KDF) so we know whether it is a FIDO2 hardware key (`sk-*`)
    // and can bump the auth timeout to >= 60s before waiting on physical key touch.
    let prepared_key = match cred {
        AuthCred::Key {
            path,
            passphrase,
            cert_path,
        } => {
            let path = path.clone();
            let passphrase = passphrase.clone();
            let cert_path = cert_path.clone();
            type DecodedKeyTuple = (String, russh::keys::PrivateKey, Option<(russh::keys::Certificate, bool)>, Option<String>);
            enum KeyLoadOutcome {
                Decoded(Box<DecodedKeyTuple>),
                NeedsPassphrase { expanded: String, pem: String, cert_path: Option<String>, err: String },
            }
            let first = tokio::task::spawn_blocking(move || {
                let expanded = expand_tilde(&path);
                let meta = std::fs::metadata(&expanded)
                    .map_err(|e| format!("read key {expanded}: {e}"))?;
                if !meta.is_file() || meta.len() > 256 * 1024 {
                    return Err(format!("read key {expanded}: 密钥文件无效或超过大小限制（256 KB）"));
                }
                let pem = std::fs::read_to_string(&expanded)
                    .map_err(|e| format!("read key {expanded}: {e}"))?;
                match russh::keys::decode_secret_key(&pem, passphrase.as_deref()) {
                    Ok(key) => {
                        let cert_opt = resolve_user_cert(&expanded, cert_path.as_deref(), &key)?;
                        Ok(KeyLoadOutcome::Decoded(Box::new((expanded, key, cert_opt, passphrase))))
                    }
                    Err(e) => Ok(KeyLoadOutcome::NeedsPassphrase {
                        expanded,
                        pem,
                        cert_path,
                        err: format!("decode key: {e}"),
                    }),
                }
            })
            .await
            .map_err(|e| format!("decode key task: {e}"))??;

            let decoded = match first {
                KeyLoadOutcome::Decoded(boxed) => *boxed,
                KeyLoadOutcome::NeedsPassphrase {
                    expanded,
                    pem,
                    cert_path,
                    err,
                } => {
                    let looks_encrypted = err.to_ascii_lowercase().contains("encrypted")
                        || err.to_ascii_lowercase().contains("passphrase")
                        || err.to_ascii_lowercase().contains("decrypt")
                        || pem.contains("ENCRYPTED");
                    if looks_encrypted {
                        if let Some(responder) = &opts.auth_responder {
                            let answers = responder(
                                "私钥已加密，请输入解密口令".into(),
                                vec![crate::auth::Prompt {
                                    text: format!("Passphrase ({expanded}):"),
                                    echo: false,
                                }],
                            )
                            .await?;
                            let entered = answers.into_iter().next().unwrap_or_default();
                            let pass_opt = if entered.is_empty() { None } else { Some(entered) };
                            tokio::task::spawn_blocking(move || {
                                let key = russh::keys::decode_secret_key(&pem, pass_opt.as_deref())
                                    .map_err(|e| format!("decode key: {e}"))?;
                                let cert_opt =
                                    resolve_user_cert(&expanded, cert_path.as_deref(), &key)?;
                                Ok::<_, String>((expanded, key, cert_opt, pass_opt))
                            })
                            .await
                            .map_err(|e| format!("decode key task: {e}"))??
                        } else {
                            return Err(err);
                        }
                    } else {
                        return Err(err);
                    }
                }
            };
            Some(decoded)
        }
        _ => None,
    };

    // Pre-connect Agent & fetch identities so we know if any FIDO2 (`sk-*`) key is present
    // and can bump effective auth timeout to >= 60s cleanly.
    let is_key_fido = prepared_key
        .as_ref()
        .is_some_and(|(_, k, _, _)| crate::ssh_pki::is_sk_algorithm(&k.algorithm()));

    // 认证限时：非交互路径使用 opts.auth_timeout（默认 30s）；FIDO2 硬件触控 >= 60s；交互式认证（2FA/OTP）>= 180s。
    let effective_auth_timeout = match cred {
        AuthCred::KeyboardInteractive => opts.auth_timeout.max(Duration::from_secs(180)),
        AuthCred::Key { .. } if is_key_fido => opts.auth_timeout.max(Duration::from_secs(60)),
        _ => opts.auth_timeout,
    };

    let auth_result = if matches!(cred, AuthCred::Agent) {
        #[cfg(unix)]
        let mut agent = tokio::time::timeout(
            opts.auth_timeout,
            russh::keys::agent::client::AgentClient::connect_env(),
        )
        .await
        .map_err(|_| format!("连接 ssh-agent 超时（{}s）", opts.auth_timeout.as_secs()))?
        .map_err(|e| format!("agent: {e}"))?;
        #[cfg(windows)]
        let mut agent = tokio::time::timeout(
            opts.auth_timeout,
            russh::keys::agent::client::AgentClient::connect_named_pipe(
                std::env::var_os("SSH_AUTH_SOCK")
                    .unwrap_or_else(|| r"\\.\pipe\openssh-ssh-agent".into()),
            ),
        )
        .await
        .map_err(|_| format!("连接 ssh-agent 超时（{}s）", opts.auth_timeout.as_secs()))?
        .map_err(|e| format!("Windows OpenSSH agent 不可用，请检查 ssh-agent 服务：{e}"))?;

        let identities = tokio::time::timeout(opts.auth_timeout, agent.request_identities())
            .await
            .map_err(|_| format!("读取 ssh-agent 密钥列表超时（{}s）", opts.auth_timeout.as_secs()))?
            .map_err(|e| format!("agent ids: {e}"))?;

        let has_fido = identities
            .iter()
            .any(|id| crate::ssh_pki::is_sk_algorithm(&id.public_key().algorithm()));
        let agent_timeout = if has_fido {
            opts.auth_timeout.max(Duration::from_secs(60))
        } else {
            opts.auth_timeout
        };

        tokio::time::timeout(agent_timeout, async {
            let mut result = auth_rejected();
            let mut rsa_hash_cache: Option<Option<russh::keys::HashAlg>> = None;
            for ident in identities {
                match ident {
                    russh::keys::agent::AgentIdentity::Certificate {
                        certificate,
                        comment,
                    } => {
                        let alg = certificate.algorithm();
                        let hash_alg = if matches!(alg, russh::keys::Algorithm::Rsa { .. }) {
                            match rsa_hash_cache {
                                Some(cached) => cached,
                                None => {
                                    let resolved = pick_rsa_hash_for(
                                        handle.best_supported_rsa_hash().await,
                                        opts.legacy_crypto,
                                    );
                                    rsa_hash_cache = Some(resolved);
                                    resolved
                                }
                            }
                        } else {
                            None
                        };
                        let _touch_guard = if crate::ssh_pki::is_sk_algorithm(&alg) {
                            let label = if !comment.is_empty() {
                                comment
                            } else {
                                certificate.key_id().to_string()
                            };
                            Some(FidoTouchGuard::start(
                                opts.fido_notifier.as_ref(),
                                label,
                                crate::ssh_pki::algorithm_label(&alg),
                            ))
                        } else {
                            None
                        };
                        match handle
                            .authenticate_certificate_with(user, certificate, hash_alg, &mut agent)
                            .await
                        {
                            Ok(r) if auth_progressed(&r) => {
                                result = r;
                                break;
                            }
                            _ => continue,
                        }
                    }
                    russh::keys::agent::AgentIdentity::PublicKey { key: pk, comment } => {
                        let alg = pk.algorithm();
                        let hash_alg = if matches!(alg, russh::keys::Algorithm::Rsa { .. }) {
                            match rsa_hash_cache {
                                Some(cached) => cached,
                                None => {
                                    let resolved = pick_rsa_hash_for(
                                        handle.best_supported_rsa_hash().await,
                                        opts.legacy_crypto,
                                    );
                                    rsa_hash_cache = Some(resolved);
                                    resolved
                                }
                            }
                        } else {
                            None
                        };
                        let _touch_guard = if crate::ssh_pki::is_sk_algorithm(&alg) {
                            let label = if !comment.is_empty() {
                                comment
                            } else {
                                pk.comment().to_string()
                            };
                            Some(FidoTouchGuard::start(
                                opts.fido_notifier.as_ref(),
                                label,
                                crate::ssh_pki::algorithm_label(&alg),
                            ))
                        } else {
                            None
                        };
                        match handle
                            .authenticate_publickey_with(user, pk, hash_alg, &mut agent)
                            .await
                        {
                            Ok(r) if auth_progressed(&r) => {
                                result = r;
                                break;
                            }
                            _ => continue,
                        }
                    }
                }
            }
            Ok::<AuthResult, String>(result)
        })
        .await
        .map_err(|_| format!("认证超时（{}s）", agent_timeout.as_secs()))??
    } else {
        tokio::time::timeout(effective_auth_timeout, async {
            Ok::<AuthResult, String>(match cred {
                AuthCred::KeyboardInteractive => authenticate_interactive(&mut handle, user, opts).await?,
                AuthCred::Password(pw) => handle
                    .authenticate_password(user, pw)
                    .await
                    .map_err(|e| format!("auth: {e}"))?,
                AuthCred::Key { .. } => {
                    let (expanded, key, cert_opt, passphrase) =
                        prepared_key.expect("prepared key present");
                    let key_label = if !key.comment().is_empty() {
                        key.comment().to_string()
                    } else {
                        std::path::Path::new(&expanded)
                            .file_name()
                            .and_then(|n| n.to_str())
                            .unwrap_or(&expanded)
                            .to_string()
                    };

                    if crate::ssh_pki::is_sk_algorithm(&key.algorithm()) {
                        let target_key_data = key.public_key().key_data().clone();
                        let alg_label = crate::ssh_pki::algorithm_label(&key.algorithm());

                        // 1. Prefer signing via local ssh-agent if this FIDO2 key is already loaded.
                        #[cfg(unix)]
                        let agent_conn =
                            russh::keys::agent::client::AgentClient::connect_env().await.ok();
                        #[cfg(windows)]
                        let agent_conn =
                            russh::keys::agent::client::AgentClient::connect_named_pipe(
                                std::env::var_os("SSH_AUTH_SOCK")
                                    .unwrap_or_else(|| r"\\.\pipe\openssh-ssh-agent".into()),
                            )
                            .await
                            .ok();

                        let mut agent_handled = false;
                        let mut agent_result = auth_rejected();
                        if let Some(mut agent) = agent_conn {
                            if let Ok(ids) = agent.request_identities().await {
                                let has_match = ids
                                    .iter()
                                    .any(|id| id.public_key().key_data() == &target_key_data);
                                if has_match {
                                    agent_handled = true;
                                    let _touch_guard = FidoTouchGuard::start(
                                        opts.fido_notifier.as_ref(),
                                        key_label.clone(),
                                        alg_label.clone(),
                                    );
                                    if let Some((cert, is_explicit)) = cert_opt.clone() {
                                        match handle
                                            .authenticate_certificate_with(
                                                user,
                                                cert,
                                                None,
                                                &mut agent,
                                            )
                                            .await
                                        {
                                            Ok(r) if auth_progressed(&r) => agent_result = r,
                                            Ok(_) if is_explicit => {
                                                return Err("OpenSSH 用户证书认证被服务器拒绝，请检查证书主体（principals）与服务端 TrustedUserCAKeys 配置".into());
                                            }
                                            _ => {}
                                        }
                                    }
                                    if !auth_progressed(&agent_result) {
                                        if let Ok(r) = handle
                                            .authenticate_publickey_with(
                                                user,
                                                key.public_key().clone(),
                                                None,
                                                &mut agent,
                                            )
                                            .await
                                        {
                                            agent_result = r;
                                        }
                                    }
                                }
                            }
                        }

                        if agent_handled {
                            agent_result
                        } else {
                            // 2. Fall back to OpenSSH's platform `ssh-sk-helper`.
                            let mut signer = SshSkHelperSigner {
                                key: key.clone(),
                                pin: passphrase.unwrap_or_default(),
                                key_label,
                                fido_notifier: opts.fido_notifier.clone(),
                            };
                            let mut result = auth_rejected();
                            if let Some((cert, is_explicit)) = cert_opt {
                                let res = handle
                                    .authenticate_certificate_with(user, cert, None, &mut signer)
                                    .await
                                    .map_err(|e| format!("auth: {e}"))?;
                                if auth_progressed(&res) {
                                    result = res;
                                } else if is_explicit {
                                    return Err("OpenSSH 用户证书认证被服务器拒绝，请检查证书主体（principals）与服务端 TrustedUserCAKeys 配置".into());
                                }
                            }
                            if !auth_progressed(&result) {
                                result = handle
                                    .authenticate_publickey_with(
                                        user,
                                        key.public_key().clone(),
                                        None,
                                        &mut signer,
                                    )
                                    .await
                                    .map_err(|e| format!("auth: {e}"))?;
                            }
                            result
                        }
                    } else {
                        let key_arc = Arc::new(key);
                        let mut cert_result = auth_rejected();
                        if let Some((cert, is_explicit)) = cert_opt {
                            let res = handle
                                .authenticate_openssh_cert(user, Arc::clone(&key_arc), cert)
                                .await
                                .map_err(|e| format!("auth cert: {e}"))?;
                            if auth_progressed(&res) {
                                cert_result = res;
                            } else if is_explicit {
                                return Err("OpenSSH 用户证书认证被服务器拒绝，请检查证书主体（principals）与服务端 TrustedUserCAKeys 配置".into());
                            }
                        }
                        if auth_progressed(&cert_result) {
                            cert_result
                        } else {
                            let hash_alg = if key_arc.algorithm().is_rsa() {
                                pick_rsa_hash_for(
                                    handle.best_supported_rsa_hash().await,
                                    opts.legacy_crypto,
                                )
                            } else {
                                None
                            };
                            handle
                                .authenticate_publickey(
                                    user,
                                    russh::keys::PrivateKeyWithHashAlg::new(key_arc, hash_alg),
                                )
                                .await
                                .map_err(|e| format!("auth: {e}"))?
                        }
                    }
                }
                AuthCred::Agent => unreachable!(),
            })
        })
        .await
        .map_err(|_| format!("认证超时（{}s）", effective_auth_timeout.as_secs()))??
    };

    let authed = match auth_result {
        AuthResult::Success => true,
        AuthResult::Failure { partial_success: true, remaining_methods } => {
            // A key accepted as the first factor must never fall through to another identity.
            if !remaining_methods.contains(&russh::MethodKind::KeyboardInteractive) {
                return Err("SSH_AUTH_ADDITIONAL_METHOD_UNSUPPORTED".into());
            }
            authenticate_interactive(&mut handle, user, opts).await?.success()
        }
        AuthResult::Failure { .. } => false,
    };
    if !authed {
        return Err("auth failed: 认证失败，请检查用户名/密码/密钥".into());
    }
    Ok(ConnectOutcome {
        handle,
        remote_forwards,
        x11: x11_state,
    })
}

/// M2 Task 5：在已认证连接上开交互 shell 通道（PTY 请求 + 可选 Agent/X11 转发 + shell 请求）。
/// 读写拆分由调用方 `Channel::split()` 完成（读循环持 `ChannelReadHalf`，
/// 写侧持 `ChannelWriteHalf`，`data`/`window_change` 均为 `&self`）。
pub async fn open_shell(
    handle: &mut russh::client::Handle<SshHandler>,
    cols: u16,
    rows: u16,
) -> Result<russh::Channel<russh::client::Msg>, String> {
    open_shell_with_options(handle, cols, rows, false, None).await
}

pub async fn open_shell_with_agent(
    handle: &mut russh::client::Handle<SshHandler>,
    cols: u16,
    rows: u16,
    forward_agent: bool,
) -> Result<russh::Channel<russh::client::Msg>, String> {
    open_shell_with_options(handle, cols, rows, forward_agent, None).await
}

pub async fn open_shell_with_options(
    handle: &mut russh::client::Handle<SshHandler>,
    cols: u16,
    rows: u16,
    forward_agent: bool,
    x11: Option<&crate::x11::X11SessionState>,
) -> Result<russh::Channel<russh::client::Msg>, String> {
    let channel = handle
        .channel_open_session()
        .await
        .map_err(|e| format!("channel: {e}"))?;
    channel
        .request_pty(true, "xterm-256color", cols as u32, rows as u32, 0, 0, &[])
        .await
        .map_err(|e| format!("pty: {e}"))?;
    if forward_agent {
        if let Err(err) = channel.agent_forward(true).await {
            eprintln!("[conch] SSH agent_forward request declined by server: {err}");
        }
    }
    if let Some(x11_state) = x11 {
        if let Err(err) = channel
            .request_x11(
                true,
                false,
                "MIT-MAGIC-COOKIE-1",
                &x11_state.fake_cookie_hex,
                x11_state.target.screen_number,
            )
            .await
        {
            eprintln!("[conch] SSH request_x11 declined by server: {err}");
        }
    }
    channel
        .request_shell(true)
        .await
        .map_err(|e| format!("shell: {e}"))?;
    Ok(channel)
}

pub(crate) fn tmux_version_supported(output: &str) -> bool {
    output.lines().any(|l| {
        l.strip_prefix("tmux ").is_some_and(|v| {
            let v = v.strip_prefix("next-").unwrap_or(v);
            let mut p = v.split('.');
            let major = p.next().and_then(|v| v.parse::<u32>().ok()).unwrap_or(0);
            let minor = p
                .next()
                .and_then(|v| {
                    v.chars()
                        .take_while(char::is_ascii_digit)
                        .collect::<String>()
                        .parse::<u32>()
                        .ok()
                })
                .unwrap_or(0);
            major > 3 || (major == 3 && minor >= 3)
        })
    })
}

/// Probe on an independent channel before selecting exec, retaining normal SSH for
/// restricted servers. Explicit persistence requires tmux >= 3.3; optional `auto_tmux`
/// attaches gracefully when tmux >= 3.3 is available and falls back to normal shell otherwise.
pub async fn open_shell_configured(
    handle: &mut russh::client::Handle<SshHandler>,
    cols: u16,
    rows: u16,
    persistent: Option<&str>,
    auto_tmux: Option<&str>,
) -> Result<(russh::Channel<russh::client::Msg>, Option<String>), String> {
    open_shell_configured_with_options(handle, cols, rows, persistent, auto_tmux, false, None).await
}

pub async fn open_shell_configured_with_agent(
    handle: &mut russh::client::Handle<SshHandler>,
    cols: u16,
    rows: u16,
    persistent: Option<&str>,
    auto_tmux: Option<&str>,
    forward_agent: bool,
) -> Result<(russh::Channel<russh::client::Msg>, Option<String>), String> {
    open_shell_configured_with_options(
        handle,
        cols,
        rows,
        persistent,
        auto_tmux,
        forward_agent,
        None,
    )
    .await
}

pub async fn open_shell_configured_with_options(
    handle: &mut russh::client::Handle<SshHandler>,
    cols: u16,
    rows: u16,
    persistent: Option<&str>,
    auto_tmux: Option<&str>,
    forward_agent: bool,
    x11: Option<&crate::x11::X11SessionState>,
) -> Result<(russh::Channel<russh::client::Msg>, Option<String>), String> {
    if persistent.is_some_and(|n| !crate::shell_integration::tmux_name(n)) {
        return Err("无效的持久会话名称".into());
    }
    if auto_tmux.is_some_and(|n| !crate::shell_integration::tmux_name(n)) {
        return Err("无效的持久会话名称".into());
    }
    let probe = exec_once(
        handle,
        "printf '__CONCH_SHELL__%s\\n' \"$SHELL\"; tmux -V 2>/dev/null",
        5,
        &tokio_util::sync::CancellationToken::new(),
    )
    .await;
    let output = probe
        .ok()
        .filter(|(_, _, interrupted, truncated)| !interrupted && !truncated)
        .map(|r| r.0)
        .unwrap_or_default();
    let supported = output.lines().any(|l| {
        l.starts_with("__CONCH_SHELL__") && matches!(l.rsplit('/').next(), Some("bash" | "zsh"))
    });
    let has_tmux = tmux_version_supported(&output);
    if persistent.is_some() && !has_tmux {
        return Err("持久会话需要 tmux 3.3 或更新版本，当前未找到或不允许检测。请安装后重试，普通 SSH 仍可使用。".into());
    }
    let effective_auto = if persistent.is_none() && has_tmux {
        auto_tmux
    } else {
        None
    };
    let resolved_persistent = persistent.or(effective_auto).map(str::to_owned);
    if !supported && resolved_persistent.is_none() {
        return Ok((
            open_shell_with_options(handle, cols, rows, forward_agent, x11).await?,
            None,
        ));
    }
    let command = crate::shell_integration::remote_command_with_options(persistent, effective_auto)?;
    let channel = handle.channel_open_session().await.map_err(|e| e.to_string())?;
    channel
        .request_pty(true, "xterm-256color", cols as u32, rows as u32, 0, 0, &[])
        .await
        .map_err(|e| e.to_string())?;
    if forward_agent {
        if let Err(err) = channel.agent_forward(true).await {
            eprintln!("[conch] SSH agent_forward request declined by server: {err}");
        }
    }
    if let Some(x11_state) = x11 {
        if let Err(err) = channel
            .request_x11(
                true,
                false,
                "MIT-MAGIC-COOKIE-1",
                &x11_state.fake_cookie_hex,
                x11_state.target.screen_number,
            )
            .await
        {
            eprintln!("[conch] SSH request_x11 declined by server: {err}");
        }
    }
    channel.exec(true, command).await.map_err(|e| e.to_string())?;
    Ok((channel, resolved_persistent))
}

/// M3 Task 3：Agent 专用独立执行通道——在已认证连接上开一次性 exec 通道，
/// 合并 stdout/stderr（`Data` 与 `ExtendedData` 同池收集）并取回退出码。
/// 与交互 shell 通道互不干扰：`channel_open_session` 每次开新通道，exec 结束后
/// 远端关通道，客户端 `wait()` 随之返回 None（0.63 收到 CHANNEL_CLOSE 时先转发
/// `ChannelMsg::Close` 再移除通道，故循环以 None 终止）。
///
/// API 适配（相对简报伪码）：`ExtendedData` 在 0.63 带 `ext` 字段，模式须写
/// `ExtendedData { data, .. }`；`channel_open_session`/`exec` 均为 `&self`，
/// 故入参只需 `&Handle`（Handle 未实现 Clone，调用方以 Arc 在锁外分发）。
pub async fn exec_once(
    handle: &russh::client::Handle<SshHandler>,
    cmd: &str,
    timeout_secs: u64,
    cancel: &tokio_util::sync::CancellationToken,
) -> Result<(String, Option<u32>, bool, bool), String> {
    let deadline = tokio::time::sleep(std::time::Duration::from_secs(timeout_secs));
    tokio::pin!(deadline);
    let mut ch = tokio::select! {
        biased;
        _ = cancel.cancelled() => return Ok(("命令已取消（未发送到远端）".into(), None, true, false)),
        _ = &mut deadline => return Ok(("命令超时（未发送到远端）".into(), None, true, false)),
        result = handle.channel_open_session() => result.map_err(|e| format!("channel: {e}"))?,
    };
    let mut capture = crate::output::OutputBuffer::default();
    let result = tokio::select! {
        biased;
        _ = cancel.cancelled() => Err("命令已取消".to_string()),
        _ = &mut deadline => Err(format!("命令超时（{timeout_secs}s）")),
        result = async {
            ch.exec(true, cmd).await.map_err(|e| format!("exec: {e}"))?;
            let mut code = None;
            while let Some(msg) = ch.wait().await {
                match msg {
                    russh::ChannelMsg::Data { data } | russh::ChannelMsg::ExtendedData { data, .. } => {
                        capture.push(&data);
                    }
                    russh::ChannelMsg::ExitStatus { exit_status } => code = Some(exit_status),
                    _ => {}
                }
            }
            Ok(code)
        } => result,
    };
    let (mut output, truncated) = capture.finish();
    let reason = match result {
        Ok(Some(code)) => return Ok((output, Some(code), false, truncated)),
        Ok(None) => "连接已结束且未收到退出码；远端进程状态未知，请先核实，勿直接重试写操作".to_owned(),
        Err(reason) => {
            // A signal and a closed channel do not establish that the remote process tree exited.
            let _ = tokio::time::timeout(std::time::Duration::from_secs(2), async {
                let _ = ch.signal(russh::Sig::KILL).await;
                let _ = ch.close().await;
            }).await;
            format!("{reason}；远端进程状态未知，请检查主机，勿直接重试写操作")
        }
    };
    if !output.is_empty() && !output.ends_with('\n') {
        output.push('\n');
    }
    output.push_str(&reason);
    Ok((output, None, true, truncated))
}

/// Streaming variant of `exec_once` for long-running async MCP diagnostic jobs.
/// Emits stdout/stderr chunks to `on_chunk` in real time, supports up to 3600s timeouts,
/// and sends SIGKILL + channel close on timeout or cancellation.
pub async fn exec_streaming<F>(
    handle: &russh::client::Handle<SshHandler>,
    cmd: &str,
    timeout_secs: u64,
    cancel: &tokio_util::sync::CancellationToken,
    mut on_chunk: F,
) -> crate::mcp::jobs::StreamExecOutcome
where
    F: FnMut(&[u8]) + Send,
{
    use crate::mcp::jobs::StreamExecOutcome;
    let deadline = tokio::time::sleep(std::time::Duration::from_secs(timeout_secs));
    tokio::pin!(deadline);
    let mut ch = tokio::select! {
        biased;
        _ = cancel.cancelled() => return StreamExecOutcome::Cancelled,
        _ = &mut deadline => return StreamExecOutcome::TimedOut,
        res = handle.channel_open_session() => match res {
            Ok(c) => c,
            Err(e) => return StreamExecOutcome::Failed(format!("channel: {e}")),
        },
    };
    let outcome = tokio::select! {
        biased;
        _ = cancel.cancelled() => StreamExecOutcome::Cancelled,
        _ = &mut deadline => StreamExecOutcome::TimedOut,
        res = async {
            if let Err(e) = ch.exec(true, cmd).await {
                return StreamExecOutcome::Failed(format!("exec: {e}"));
            }
            let mut code: Option<i32> = None;
            while let Some(msg) = ch.wait().await {
                match msg {
                    russh::ChannelMsg::Data { data }
                    | russh::ChannelMsg::ExtendedData { data, .. } => {
                        on_chunk(&data[..]);
                    }
                    russh::ChannelMsg::ExitStatus { exit_status } => {
                        code = Some(exit_status as i32);
                    }
                    _ => {}
                }
            }
            StreamExecOutcome::Completed(code)
        } => res,
    };
    if matches!(
        outcome,
        StreamExecOutcome::Cancelled | StreamExecOutcome::TimedOut
    ) {
        let _ = tokio::time::timeout(std::time::Duration::from_secs(2), async {
            let _ = ch.signal(russh::Sig::KILL).await;
            let _ = ch.close().await;
        })
        .await;
    }
    outcome
}
