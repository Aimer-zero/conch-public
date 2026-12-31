//! Ephemeral zero-install E2EE diagnostics probe for Conch Remote Assist.
//!
//! Security & performance invariants:
//! - TLS-by-default transport policy: plain `ws://` is allowed ONLY for loopback hosts
//!   (`127.0.0.1`, `localhost`, `[::1]`) unless `--allow-insecure-ws` is explicitly passed.
//! - Compile-time enterprise pinning: `CONCH_LOCKED_RELAY_HOSTS` and `CONCH_LOCKED_TRUST_KEYS`
//!   cannot be cleared or overridden via CLI flags.
//! - Ed25519 Controller Identity anti-impersonation gate: when trust keys are configured,
//!   the probe verifies encrypted `AssistEnvelope::ControllerAuth` over a domain-separated
//!   transcript (`code`, `peer_id`, ephemeral X25519 pubkeys, `relay_host`, `ts_secs`) BEFORE
//!   accepting or executing ANY RPC request.
//! - `--approve none` requires `--trust-key` / `authorized_keys` unless `--allow-unverified-none`
//!   is explicitly passed for private trusted networks.
//! - `TCP_NODELAY` (`disable_nagle = true`) and `write_buffer_size(0)` minimize RPC RTT.
//! - Concurrent RPC dispatch bounded by `Semaphore::new(6)` ensures the WS read loop
//!   never blocks while tools execute; interactive `[y/N]` stdin prompts are serialized via
//!   a shared terminal reader with a 60s fail-closed timeout.
//! - Local JSONL audit logging redacts all credentials before touching disk.

pub mod desktop;
pub mod invitation;
pub mod tools;
#[cfg(windows)]
mod window_share;

use chrono::Utc;
use conch_assist_proto::{
    build_handshake_transcript, format_key_fingerprint, normalize_pairing_code,
    parse_authorized_keys_text, parse_trust_key, redact_json_value, verify_ed25519_signature,
    ApproveMode, AssistEnvelope, EphemeralKeypair, ProbeMode, RelayMessage, Role, ToolCallResult,
    MAX_FRAME_BYTES, PROTOCOL_VERSION,
};
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use std::{
    fs::OpenOptions,
    future::Future,
    io::{self, BufRead, Write},
    path::{Path, PathBuf},
    pin::Pin,
    sync::{Arc, Mutex as StdMutex, OnceLock},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio::{
    sync::{broadcast, mpsc, oneshot, Mutex as TokioMutex, Semaphore},
    time,
};
use tokio_tungstenite::{
    connect_async_with_config,
    tungstenite::{protocol::WebSocketConfig, Bytes, Message},
};
use url::Url;

pub use tools::{current_hostname, ToolExecutor, ToolExecutorOptions};

const MAX_CONCURRENT_RPCS: usize = 6;
const APPROVAL_TIMEOUT: Duration = Duration::from_secs(60);
const CONTROLLER_AUTH_TIMEOUT: Duration = Duration::from_secs(10);
const CONTROLLER_AUTH_SKEW_SECS: u64 = 120;

/// Optional compile-time enterprise pinning: comma/newline-separated Ed25519 trust keys.
const LOCKED_TRUST_KEYS: Option<&str> = option_env!("CONCH_LOCKED_TRUST_KEYS");
/// Optional compile-time enterprise pinning: comma-separated allowlisted relay hostnames.
const LOCKED_RELAY_HOSTS: Option<&str> = option_env!("CONCH_LOCKED_RELAY_HOSTS");

fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn trust_key_in_list(keys: &[[u8; 32]], candidate: &[u8; 32]) -> bool {
    let mut found = false;
    for k in keys {
        let diff = k
            .iter()
            .zip(candidate.iter())
            .fold(0u8, |acc, (&a, &b)| acc | (a ^ b));
        if diff == 0 {
            found = true;
        }
    }
    found
}

/// Probe runtime configuration.
#[derive(Clone, Debug)]
pub struct ProbeConfig {
    pub code: String,
    pub relay_url: String,
    pub mode: ProbeMode,
    pub approve_mode: ApproveMode,
    pub ttl: Duration,
    pub allow_log_dirs: Vec<PathBuf>,
    pub db_dsns: Vec<String>,
    pub enable_docker: bool,
    pub enable_kube: bool,
    pub allow_custom_exec: bool,
    pub allow_insecure_ws: bool,
    pub audit_log_path: Option<PathBuf>,
    /// Human-friendly node label (defaults to hostname when empty).
    pub label: String,
    /// Node role tag (e.g. `app`, `db`, `cache`, `gateway`, `k8s`, `bastion`, `node`).
    pub role: String,
    /// CLI `--trust-key` Ed25519 controller public keys (`conch-ed25519:<b64>`).
    pub trust_keys: Vec<String>,
    /// Optional explicit `--authorized-keys` path; when `None`, auto-loads
    /// `~/.config/conch-probe/authorized_keys` if that file exists.
    pub authorized_keys_path: Option<PathBuf>,
    /// Explicit opt-in required to use `--approve none` without Ed25519 trust keys.
    pub allow_unverified_none: bool,
    /// Require operator confirmation of the 4-digit SAS code before accepting any RPC.
    pub require_sas_confirm: bool,
    /// `--db-env ALIAS=ENV_VAR` or `--db-env ENV_VAR` entries.
    pub db_env_vars: Vec<String>,
    /// `--db-file ALIAS=/path` or `--db-file /path` entries.
    pub db_files: Vec<String>,
    /// Strictly opt-in read-only fleet SSH targets (`--ssh-targets user@host,...`).
    pub ssh_targets: Vec<String>,
    /// Customer consent to screen, input and clipboard access for this session.
    pub enable_desktop: bool,
}

impl Default for ProbeConfig {
    fn default() -> Self {
        Self {
            code: String::new(),
            relay_url: String::new(),
            mode: ProbeMode::Readonly,
            approve_mode: ApproveMode::ReadonlyAuto,
            ttl: Duration::from_secs(1800),
            allow_log_dirs: Vec::new(),
            db_dsns: Vec::new(),
            enable_docker: false,
            enable_kube: false,
            allow_custom_exec: false,
            allow_insecure_ws: false,
            audit_log_path: None,
            label: String::new(),
            role: "node".to_string(),
            trust_keys: Vec::new(),
            authorized_keys_path: None,
            allow_unverified_none: false,
            require_sas_confirm: false,
            db_env_vars: Vec::new(),
            db_files: Vec::new(),
            ssh_targets: Vec::new(),
            enable_desktop: false,
        }
    }
}

/// Information emitted once the E2EE handshake (and optional Ed25519/SAS verification) succeeds.
#[derive(Clone, Debug)]
pub struct ProbeConnectedInfo {
    pub code: String,
    pub sas_code: String,
    pub mode: ProbeMode,
    pub approve_mode: ApproveMode,
    pub peer_id: Option<u32>,
    pub controller_fingerprint: Option<String>,
}

/// Details presented to an [`Approver`] when operator confirmation is required.
#[derive(Clone, Debug)]
pub struct ApprovalRequest {
    pub id: String,
    pub tool: String,
    pub read_only: bool,
    pub args_redacted: Value,
}

/// Decision returned by an [`Approver`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ApprovalDecision {
    Approved,
    Denied(String),
}

/// Pluggable approval hook (interactive terminal in CLI; deterministic mock in tests).
pub trait Approver: Send + Sync {
    fn approve(
        &self,
        req: ApprovalRequest,
    ) -> Pin<Box<dyn Future<Output = ApprovalDecision> + Send + '_>>;
}

#[derive(Default)]
struct PromptState {
    input: Option<broadcast::Receiver<String>>,
    sequence: u64,
    require_number: bool,
}

/// A single stdin reader serves all prompts; its lifetime is independent of the Tokio runtime.
pub struct TerminalApprover {
    state: Arc<TokioMutex<PromptState>>,
}

impl Default for TerminalApprover {
    fn default() -> Self {
        static STATE: OnceLock<Arc<TokioMutex<PromptState>>> = OnceLock::new();
        Self {
            state: Arc::clone(STATE.get_or_init(Default::default)),
        }
    }
}

fn terminal_answers() -> io::Result<broadcast::Receiver<String>> {
    let (tx, rx) = broadcast::channel(8);
    std::thread::Builder::new()
        .name("probe-stdin".into())
        .spawn(move || {
            for line in io::stdin().lock().lines() {
                let Ok(line) = line else { break };
                if tx.send(line).is_err() {
                    break;
                }
            }
        })?;
    Ok(rx)
}

impl TerminalApprover {
    pub fn new() -> Self {
        Self::default()
    }

    async fn prompt(&self, req: ApprovalRequest, timeout: Duration) -> ApprovalDecision {
        let mut state = self.state.lock().await;
        state.sequence += 1;
        let number = state.sequence;
        let numbered = state.require_number;
        // If this future is dropped or times out, a late bare "y" is ambiguous forever.
        state.require_number = true;
        let summary = serde_json::to_string(&req.args_redacted).unwrap_or_default();
        let choice = if numbered {
            format!("y {number}/N")
        } else {
            "y/N".into()
        };
        let mut answers = match &state.input {
            Some(reader) => reader.resubscribe(),
            None => match terminal_answers() {
                Ok(first) => {
                    state.input = Some(first.resubscribe());
                    first
                }
                Err(_) => return ApprovalDecision::Denied("stdin unavailable; fail-closed".into()),
            },
        };
        eprint!(
            "\n[conch-probe] APPROVE #{number} tool={} args={} [{choice}] ({}s timeout): ",
            req.tool,
            summary.chars().take(240).collect::<String>(),
            timeout.as_secs()
        );
        let _ = io::stderr().flush();
        let accept = format!("y {number}");
        let accept_long = format!("yes {number}");
        let read = async {
            loop {
                let line = answers.recv().await.ok()?;
                let answer = line.trim().to_ascii_lowercase();
                if answer == accept
                    || answer == accept_long
                    || (!numbered && matches!(answer.as_str(), "y" | "yes"))
                {
                    return Some(true);
                }
                if numbered && matches!(answer.split_whitespace().next(), Some("y" | "yes")) {
                    eprint!(
                        "[conch-probe] Type '{accept}' to approve this request, or N to deny: "
                    );
                    let _ = io::stderr().flush();
                    continue;
                }
                return Some(false);
            }
        };
        match time::timeout(timeout, read).await {
            Ok(Some(approved)) => {
                state.require_number = numbered;
                if approved {
                    ApprovalDecision::Approved
                } else {
                    ApprovalDecision::Denied("denied by operator".into())
                }
            }
            Ok(None) => ApprovalDecision::Denied("stdin closed or input lost; fail-closed".into()),
            Err(_) => {
                eprintln!("\n[conch-probe] approval #{number} timed out (denied)");
                ApprovalDecision::Denied(format!("approval timed out after {}s", timeout.as_secs()))
            }
        }
    }
}

impl Approver for TerminalApprover {
    fn approve(
        &self,
        req: ApprovalRequest,
    ) -> Pin<Box<dyn Future<Output = ApprovalDecision> + Send + '_>> {
        Box::pin(self.prompt(req, APPROVAL_TIMEOUT))
    }
}

/// Validate relay WebSocket URL enforcing TLS (`wss://`) for all non-loopback hosts
/// and compile-time `CONCH_LOCKED_RELAY_HOSTS` pinning when set.
pub fn validate_relay_url(relay_url: &str, allow_insecure_ws: bool) -> Result<Url, String> {
    validate_relay_url_with_locked_hosts(relay_url, allow_insecure_ws, LOCKED_RELAY_HOSTS)
}

fn validate_relay_url_with_locked_hosts(
    relay_url: &str,
    allow_insecure_ws: bool,
    locked_hosts: Option<&str>,
) -> Result<Url, String> {
    let url = Url::parse(relay_url.trim())
        .map_err(|e| format!("invalid --relay URL '{relay_url}': {e}"))?;
    let host_raw = url
        .host_str()
        .filter(|h| !h.is_empty())
        .ok_or_else(|| "invalid --relay URL: missing host".to_string())?;
    let host_norm = host_raw
        .trim_matches(['[', ']'])
        .trim_end_matches('.')
        .to_ascii_lowercase();

    if let Some(raw_allow) = locked_hosts {
        let allowed: Vec<String> = raw_allow
            .split(',')
            .map(|h| {
                h.trim()
                    .trim_matches(['[', ']'])
                    .trim_end_matches('.')
                    .to_ascii_lowercase()
            })
            .filter(|h| !h.is_empty())
            .collect();
        if !allowed.is_empty() && !allowed.iter().any(|h| h == &host_norm) {
            return Err(format!(
                "relay host '{host_raw}' is not permitted by compile-time CONCH_LOCKED_RELAY_HOSTS policy"
            ));
        }
    }

    match url.scheme() {
        "wss" => Ok(url),
        "ws" => {
            let is_loopback =
                host_norm == "localhost" || host_norm == "127.0.0.1" || host_norm == "::1";
            if is_loopback || allow_insecure_ws {
                Ok(url)
            } else {
                Err(format!(
                    "insecure plaintext ws:// is refused for non-loopback relay '{}'; use wss:// or pass --allow-insecure-ws explicitly",
                    host_raw
                ))
            }
        }
        other => Err(format!(
            "unsupported relay scheme '{other}': expected wss:// (or ws:// for localhost)"
        )),
    }
}

fn default_authorized_keys_path() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .map(|h| h.join(".config").join("conch-probe").join("authorized_keys"))
}

fn resolve_trust_keys_with_locked(
    locked_env: Option<&str>,
    cli_trust_keys: &[String],
    explicit_auth_keys_path: Option<&Path>,
    default_auth_keys_path: Option<&Path>,
) -> Result<Vec<[u8; 32]>, String> {
    let mut keys: Vec<[u8; 32]> = Vec::new();
    let mut push_unique = |k: [u8; 32]| {
        if !keys.contains(&k) {
            keys.push(k);
        }
    };

    if let Some(locked_raw) = locked_env {
        for tok in locked_raw
            .split([',', ';', '\n', '\r'])
            .map(str::trim)
            .filter(|s| !s.is_empty() && !s.starts_with('#'))
        {
            let first = tok.split_whitespace().next().unwrap_or("");
            if !first.is_empty() {
                push_unique(parse_trust_key(first).map_err(|e| {
                    format!("invalid compile-time CONCH_LOCKED_TRUST_KEYS entry: {e}")
                })?);
            }
        }
    }

    for raw in cli_trust_keys {
        push_unique(parse_trust_key(raw)?);
    }

    if let Some(path) = explicit_auth_keys_path {
        let content = std::fs::read_to_string(path)
            .map_err(|e| format!("failed to read --authorized-keys '{}': {e}", path.display()))?;
        for k in parse_authorized_keys_text(&content)? {
            push_unique(k);
        }
    } else if let Some(default_path) = default_auth_keys_path {
        if default_path.is_file() {
            let content = std::fs::read_to_string(default_path).map_err(|e| {
                format!(
                    "failed to read default authorized_keys '{}': {e}",
                    default_path.display()
                )
            })?;
            for k in parse_authorized_keys_text(&content)? {
                push_unique(k);
            }
        }
    }

    Ok(keys)
}

/// Resolve all effective Ed25519 controller trust keys (compile-time locked + CLI + authorized_keys).
pub fn resolve_effective_trust_keys(cfg: &ProbeConfig) -> Result<Vec<[u8; 32]>, String> {
    let default_path = default_authorized_keys_path();
    resolve_trust_keys_with_locked(
        LOCKED_TRUST_KEYS,
        &cfg.trust_keys,
        cfg.authorized_keys_path.as_deref(),
        default_path.as_deref(),
    )
}

/// Parse human-friendly duration strings such as `30m`, `1h`, `900s`, or `900`.
pub fn parse_ttl_duration(raw: &str) -> Result<Duration, String> {
    let s = raw.trim().to_ascii_lowercase();
    if s.is_empty() {
        return Err("empty TTL value".to_string());
    }
    let (num_part, mult) = if let Some(n) = s.strip_suffix('h') {
        (n, 3600u64)
    } else if let Some(n) = s.strip_suffix('m') {
        (n, 60u64)
    } else if let Some(n) = s.strip_suffix('s') {
        (n, 1u64)
    } else {
        (s.as_str(), 1u64)
    };
    let val: u64 = num_part
        .parse()
        .map_err(|_| format!("invalid TTL '{raw}': expected e.g. 30m, 1h, 900s, or 900"))?;
    let secs = val
        .checked_mul(mult)
        .ok_or_else(|| format!("TTL overflow: '{raw}'"))?;
    if secs == 0 {
        return Err("TTL must be > 0".to_string());
    }
    Ok(Duration::from_secs(secs))
}

fn ensure_rustls_crypto_provider() {
    static INIT: OnceLock<()> = OnceLock::new();
    INIT.get_or_init(|| {
        let _ = rustls::crypto::ring::default_provider().install_default();
    });
}

#[derive(Clone)]
struct AuditLogger {
    path: PathBuf,
    lock: Arc<StdMutex<()>>,
}

impl AuditLogger {
    fn new(path: PathBuf) -> Result<Self, String> {
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("failed to create audit log directory: {e}"))?;
        }
        open_audit_file(&path)?;
        Ok(Self {
            path,
            lock: Arc::new(StdMutex::new(())),
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn record(
        &self,
        tool: &str,
        args_redacted: &Value,
        approve_mode: ApproveMode,
        decision: &str,
        duration_ms: u64,
        bytes_out: usize,
        ok: bool,
    ) {
        let mut args_redacted = args_redacted.clone();
        if tool == desktop::ACTION && args_redacted.get("text").is_some() {
            args_redacted["text"] = json!("[desktop input omitted]");
        }
        let entry = json!({
            "ts": Utc::now().to_rfc3339(),
            "tool": tool,
            "args_redacted": args_redacted,
            "approve_mode": approve_mode.as_str(),
            "decision": decision,
            "duration_ms": duration_ms,
            "bytes_out": bytes_out,
            "ok": ok,
        });
        let Ok(line) = serde_json::to_string(&entry) else {
            return;
        };
        let _guard = self.lock.lock();
        if let Ok(mut file) = open_audit_file(&self.path) {
            let _ = writeln!(file, "{line}");
        }
    }
}

fn open_audit_file(path: &Path) -> Result<std::fs::File, String> {
    let mut opts = OpenOptions::new();
    opts.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    opts.open(path)
        .map_err(|e| format!("failed to open audit log '{}': {e}", path.display()))
}

enum OutgoingWs {
    Envelope(Box<AssistEnvelope>),
    Pong(Bytes),
}

impl OutgoingWs {
    fn envelope(env: AssistEnvelope) -> Self {
        Self::Envelope(Box::new(env))
    }
}

/// Run the probe until Ctrl+C, TTL expiry, or peer disconnect.
pub async fn run_probe_with_approver(
    cfg: ProbeConfig,
    approver: Arc<dyn Approver>,
) -> Result<(), String> {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    run_probe_with_shutdown(cfg, approver, ctrl_c, None).await
}

/// Only the customer desktop can accept a proposal and ask its local operator.
pub const SHARED_PROPOSAL: &str = "probe_shared_propose_exec";

/// Desktop resource grants are a separate tool set. No CLI or window tools are inherited.
pub trait SharedDiagnostics: Send + Sync + std::fmt::Debug {
    fn tools(&self) -> Vec<conch_assist_proto::ToolSpec>;
    fn run<'a>(&'a self, tool: &'a str, args: &'a Value)
        -> Pin<Box<dyn Future<Output = Result<String, String>> + Send + 'a>>;
}

struct RejectUnexpectedApproval;
impl Approver for RejectUnexpectedApproval {
    fn approve(&self, _: ApprovalRequest) -> Pin<Box<dyn Future<Output = ApprovalDecision> + Send + '_>> {
        Box::pin(async { ApprovalDecision::Denied("Read-only session".into()) })
    }
}

/// 客户端只信任本次邀请的控制端。忽略邀请里所有命令行资源与桌面权限。
pub async fn run_shared_diagnostics<F: Future<Output = ()> + Send>(
    invite: &conch_assist_proto::Invitation,
    resources: Arc<dyn SharedDiagnostics>,
    shutdown: F,
    connected: oneshot::Sender<ProbeConnectedInfo>,
) -> Result<(), String> {
    let ttl = invite.validate(Utc::now().timestamp_millis() as u64)?;
    let cfg = ProbeConfig {
        code: invite.code.clone(),
        relay_url: invite.relay.clone(),
        allow_insecure_ws: invite.allow_insecure_ws,
        trust_keys: vec![invite.trust_key.clone()],
        ttl: ttl.min(Duration::from_secs(7200)),
        label: "Conch".into(),
        role: "shared-resources".into(),
        ..Default::default()
    };
    run_probe_inner(cfg, Arc::new(RejectUnexpectedApproval), shutdown, Some(connected), Some(resources)).await
}

/// Run the probe with a custom shutdown future and optional post-handshake notification channel.
pub async fn run_probe_with_shutdown<F>(
    cfg: ProbeConfig,
    approver: Arc<dyn Approver>,
    shutdown: F,
    on_connected: Option<oneshot::Sender<ProbeConnectedInfo>>,
) -> Result<(), String>
where
    F: Future<Output = ()> + Send,
{
    run_probe_inner(cfg, approver, shutdown, on_connected, None).await
}

async fn run_probe_inner<F: Future<Output = ()> + Send>(
    cfg: ProbeConfig,
    approver: Arc<dyn Approver>,
    shutdown: F,
    on_connected: Option<oneshot::Sender<ProbeConnectedInfo>>,
    shared: Option<Arc<dyn SharedDiagnostics>>,
) -> Result<(), String> {
    let code = normalize_pairing_code(&cfg.code)?;
    let relay_url = validate_relay_url(&cfg.relay_url, cfg.allow_insecure_ws)?;
    let scoped = shared.is_some();
    let effective_trust_keys = if scoped {
        vec![parse_trust_key(&cfg.trust_keys[0])?]
    } else {
        resolve_effective_trust_keys(&cfg)?
    };

    // Enforce anti-impersonation gate for unattended `--approve none`.
    if cfg.approve_mode == ApproveMode::None
        && effective_trust_keys.is_empty()
        && !cfg.allow_unverified_none
    {
        return Err(
            "--approve none requires --trust-key or authorized_keys to block unauthorized controllers (pass --allow-unverified-none only on private trusted networks)"
                .to_string(),
        );
    }

    if cfg.enable_desktop && effective_trust_keys.is_empty() {
        return Err("Desktop access requires a trusted controller key / 桌面访问必须绑定控制端公钥".into());
    }
    let executor = ToolExecutor::with_options(ToolExecutorOptions {
        mode: cfg.mode,
        label: cfg.label.clone(),
        role: cfg.role.clone(),
        allow_log_dirs: cfg.allow_log_dirs.clone(),
        db_dsns: cfg.db_dsns.clone(),
        db_env_vars: cfg.db_env_vars.clone(),
        db_files: cfg.db_files.clone(),
        enable_docker: cfg.enable_docker,
        enable_kube: cfg.enable_kube,
        allow_custom_exec: cfg.allow_custom_exec,
        ssh_targets: cfg.ssh_targets.clone(),
        enable_desktop: cfg.enable_desktop,
    })?;
    let executor = executor.with_shared_diagnostics(shared)?;
    #[cfg(windows)]
    let (executor, window_server) = {
        let mut executor = executor;
        let server = if scoped || cfg.enable_desktop { None } else { match window_share::Server::start().await {
            Ok(server) => {
                executor.enable_window_share(server.share.clone());
                Some(server)
            }
            Err(e) => {
                eprintln!("[conch-probe] 无法启用窗口共享 / Window sharing unavailable: {e}");
                None
            }
        }};
        (executor, server)
    };
    let _desktop_revoke = desktop::RevokeDesktop(executor.desktop.clone());
    let executor = Arc::new(executor);

    let audit = match &cfg.audit_log_path {
        Some(p) => Some(AuditLogger::new(p.clone())?),
        None => None,
    };

    ensure_rustls_crypto_provider();

    let ws_cfg = WebSocketConfig::default()
        .write_buffer_size(0)
        .max_message_size(Some(MAX_FRAME_BYTES))
        .max_frame_size(Some(MAX_FRAME_BYTES));

    // disable_nagle = true sets TCP_NODELAY on the outbound TCP socket.
    let (mut ws, _) = connect_async_with_config(relay_url.as_str(), Some(ws_cfg), true)
        .await
        .map_err(|e| format!("failed to connect to relay {}: {e}", relay_url))?;

    let keypair = EphemeralKeypair::generate()?;
    let probe_pub_b64 = keypair.public_key_b64();
    let join_msg = RelayMessage::JoinRoom {
        code: code.clone(),
        probe_pubkey_b64: probe_pub_b64.clone(),
    };
    ws.send(Message::text(
        serde_json::to_string(&join_msg).map_err(|e| format!("serialize join: {e}"))?,
    ))
    .await
    .map_err(|e| format!("failed to send JoinRoom: {e}"))?;

    // Wait for PeerJoined (or RelayError).
    let (peer_pubkey_b64, peer_id) = loop {
        let next_msg = time::timeout(Duration::from_secs(15), ws.next())
            .await
            .map_err(|_| "timed out waiting for PeerJoined from relay".to_string())?
            .ok_or_else(|| "relay closed connection during pairing".to_string())?
            .map_err(|e| format!("relay read error during pairing: {e}"))?;

        match next_msg {
            Message::Text(txt) => {
                let msg: RelayMessage = serde_json::from_str(&txt)
                    .map_err(|e| format!("invalid relay frame: {e}"))?;
                match msg {
                    RelayMessage::PeerJoined {
                        peer_pubkey_b64,
                        peer_id,
                    } => break (peer_pubkey_b64, peer_id),
                    RelayMessage::RelayError { code, message } => {
                        return Err(format!("relay rejected join ({code}): {message}"));
                    }
                    RelayMessage::Ping { ts_ms } => {
                        let pong = serde_json::to_string(&RelayMessage::Pong { ts_ms }).unwrap();
                        let _ = ws.send(Message::text(pong)).await;
                    }
                    _ => {}
                }
            }
            Message::Ping(p) => {
                let _ = ws.send(Message::Pong(p)).await;
            }
            Message::Close(_) => {
                return Err("relay closed connection before peer joined".to_string());
            }
            _ => {}
        }
    };

    let channel =
        keypair.derive_channel_for_peer(Role::Probe, &peer_pubkey_b64, &code, peer_id)?;
    let sas_code = channel.sas_code().to_string();

    let (mut enc_tx, mut dec_rx) = channel.split();
    let (mut ws_tx, mut ws_rx) = ws.split();
    let (out_tx, mut out_rx) = mpsc::channel::<OutgoingWs>(64);

    // Immediately advertise probe capabilities & metadata via encrypted Hello.
    let hello = AssistEnvelope::Hello {
        protocol_version: PROTOCOL_VERSION,
        probe_version: env!("CARGO_PKG_VERSION").to_string(),
        hostname: if scoped { "Conch".into() } else { current_hostname() },
        os: std::env::consts::OS.to_string(),
        arch: std::env::consts::ARCH.to_string(),
        mode: cfg.mode,
        approve_mode: cfg.approve_mode,
        ttl_secs: cfg.ttl.as_secs(),
        tools: executor.specs().to_vec(),
        label: executor.label().to_string(),
        role: executor.role().to_string(),
        db_aliases: executor.db_aliases(),
        log_dirs: executor.log_dirs(),
        has_docker: executor.has_docker(),
        has_kube: executor.has_kube(),
        has_ssh_targets: executor.has_ssh_targets(),
    };
    out_tx
        .send(OutgoingWs::envelope(hello))
        .await
        .map_err(|_| "outgoing channel closed".to_string())?;

    // Dedicated outbound writer task so concurrent tool completions flush immediately.
    let writer_handle = tokio::spawn(async move {
        while let Some(item) = out_rx.recv().await {
            match item {
                OutgoingWs::Envelope(env) => {
                    let Ok(plain) = serde_json::to_vec(&*env) else {
                        continue;
                    };
                    let Ok(frame) = enc_tx.seal(&plain) else {
                        break;
                    };
                    if ws_tx.send(Message::binary(frame)).await.is_err() {
                        break;
                    }
                }
                OutgoingWs::Pong(payload) => {
                    if ws_tx.send(Message::Pong(payload)).await.is_err() {
                        break;
                    }
                }
            }
        }
        let _ = ws_tx.close().await;
    });

    // 共享被主动撤销时，外层 future 会被直接丢弃，不能让后台写任务继续发送排队的结果。
    struct StopWriter(tokio::task::AbortHandle);
    impl Drop for StopWriter {
        fn drop(&mut self) {
            self.0.abort();
        }
    }
    let _writer_guard = StopWriter(writer_handle.abort_handle());

    // Strict Handshake Auth Gate BEFORE entering the RPC loop!
    let mut controller_fingerprint: Option<String> = None;
    if !effective_trust_keys.is_empty() {
        let relay_host = relay_url.host_str().unwrap_or("");
        let auth_result = time::timeout(CONTROLLER_AUTH_TIMEOUT, async {
            loop {
                let next_msg = ws_rx
                    .next()
                    .await
                    .ok_or_else(|| "controller closed connection before ControllerAuth".to_string())?
                    .map_err(|e| format!("WS read error awaiting ControllerAuth: {e}"))?;
                match next_msg {
                    Message::Binary(frame) => {
                        if frame.len() > MAX_FRAME_BYTES {
                            return Err("oversized frame during ControllerAuth".to_string());
                        }
                        let plain = dec_rx.open(&frame)?;
                        let env: AssistEnvelope = serde_json::from_slice(&plain)
                            .map_err(|e| format!("invalid envelope during ControllerAuth: {e}"))?;
                        match env {
                            AssistEnvelope::ControllerAuth {
                                pubkey,
                                ts_secs,
                                signature_b64,
                            } => {
                                let key_bytes = parse_trust_key(&pubkey)?;
                                if !trust_key_in_list(&effective_trust_keys, &key_bytes) {
                                    return Err(format!(
                                        "controller Ed25519 key {} is not trusted",
                                        format_key_fingerprint(&key_bytes)
                                    ));
                                }
                                let now = now_unix_secs();
                                if now.abs_diff(ts_secs) > CONTROLLER_AUTH_SKEW_SECS {
                                    return Err(
                                        "ControllerAuth timestamp outside allowed ±120s window"
                                            .to_string(),
                                    );
                                }
                                let transcript = build_handshake_transcript(
                                    &code,
                                    peer_id.unwrap_or(0),
                                    &peer_pubkey_b64,
                                    &probe_pub_b64,
                                    relay_host,
                                    ts_secs,
                                )?;
                                verify_ed25519_signature(&key_bytes, &transcript, &signature_b64)?;
                                return Ok(format_key_fingerprint(&key_bytes));
                            }
                            AssistEnvelope::Goodbye { reason } => {
                                return Err(format!(
                                    "controller disconnected before auth: {reason}"
                                ));
                            }
                            _ => {
                                return Err(
                                    "rejected unauthenticated envelope before ControllerAuth"
                                        .to_string(),
                                );
                            }
                        }
                    }
                    Message::Ping(p) => {
                        let _ = out_tx.send(OutgoingWs::Pong(p)).await;
                    }
                    Message::Pong(_) | Message::Frame(_) => {}
                    Message::Close(_) => {
                        return Err("controller closed connection before ControllerAuth".to_string());
                    }
                    Message::Text(_) => {
                        return Err("unexpected plaintext frame during ControllerAuth".to_string());
                    }
                }
            }
        })
        .await;

        match auth_result {
            Ok(Ok(fp)) => {
                controller_fingerprint = Some(fp);
            }
            Ok(Err(err)) => {
                eprintln!("[conch-probe] REJECTED controller authentication: {err}");
                let _ = out_tx
                    .send(OutgoingWs::envelope(AssistEnvelope::Goodbye {
                        reason: "controller_auth_failed".to_string(),
                    }))
                    .await;
                drop(out_tx);
                let _ = time::timeout(Duration::from_secs(2), writer_handle).await;
                return Err(format!("controller authentication failed: {err}"));
            }
            Err(_) => {
                eprintln!("[conch-probe] REJECTED controller: ControllerAuth timed out (10s)");
                let _ = out_tx
                    .send(OutgoingWs::envelope(AssistEnvelope::Goodbye {
                        reason: "controller_auth_failed".to_string(),
                    }))
                    .await;
                drop(out_tx);
                let _ = time::timeout(Duration::from_secs(2), writer_handle).await;
                return Err("controller authentication failed: timed out waiting for ControllerAuth".to_string());
            }
        }
    } else if cfg.require_sas_confirm {
        let decision = approver
            .approve(ApprovalRequest {
                id: "sas-confirm".to_string(),
                tool: "session_sas_confirm".to_string(),
                read_only: true,
                args_redacted: json!({
                    "room": code,
                    "sas_code": sas_code,
                    "peer_id": peer_id,
                }),
            })
            .await;
        if let ApprovalDecision::Denied(reason) = decision {
            let _ = out_tx
                .send(OutgoingWs::envelope(AssistEnvelope::Goodbye {
                    reason: "sas_rejected".to_string(),
                }))
                .await;
            drop(out_tx);
            let _ = time::timeout(Duration::from_secs(2), writer_handle).await;
            return Err(format!("SAS confirmation rejected: {reason}"));
        }
    }

    eprintln!(
        "[conch-probe] E2EE connected | peer_id={:?} | SAS={sas_code} | controller={} | label={} | role={} | mode={} | approve={} | ttl={}s | tools={}",
        peer_id,
        controller_fingerprint.as_deref().unwrap_or("unverified"),
        executor.label(),
        executor.role(),
        cfg.mode,
        cfg.approve_mode,
        cfg.ttl.as_secs(),
        executor.specs().len()
    );

    #[cfg(windows)]
    if let Some(server) = &window_server {
        eprintln!("[conch-probe] 在此电脑用 Edge 或 Chrome 打开以共享一个窗口 / Open locally to share one window:\n{}", server.local_url());
    }

    if let Some(tx) = on_connected {
        let _ = tx.send(ProbeConnectedInfo {
            code: code.clone(),
            sas_code: sas_code.clone(),
            mode: cfg.mode,
            approve_mode: cfg.approve_mode,
            peer_id,
            controller_fingerprint: controller_fingerprint.clone(),
        });
    }

    let rpc_sem = Arc::new(Semaphore::new(MAX_CONCURRENT_RPCS));
    // 连接结束时销毁尚未完成的请求，防止断开后继续派发。
    let mut requests = tokio::task::JoinSet::new();
    let ttl_sleep = time::sleep(cfg.ttl);
    tokio::pin!(ttl_sleep);
    tokio::pin!(shutdown);

    let goodbye_reason: Option<&'static str> = loop {
        tokio::select! {
            _ = &mut shutdown => {
                break Some("operator_interrupt");
            }
            _ = &mut ttl_sleep => {
                break Some("ttl_expired");
            }
            _ = requests.join_next(), if !requests.is_empty() => {}
            maybe_msg = ws_rx.next() => {
                let Some(msg_res) = maybe_msg else {
                    break None;
                };
                let Ok(msg) = msg_res else {
                    break None;
                };
                match msg {
                    Message::Binary(frame) => {
                        if frame.len() > MAX_FRAME_BYTES {
                            break Some("oversized_frame");
                        }
                        let plain = match dec_rx.open(&frame) {
                            Ok(p) => p,
                            Err(e) => {
                                eprintln!("[conch-probe] E2EE decryption error: {e}");
                                break Some("crypto_error");
                            }
                        };
                        let env: AssistEnvelope = match serde_json::from_slice(&plain) {
                            Ok(e) => e,
                            Err(e) => {
                                eprintln!("[conch-probe] invalid envelope JSON: {e}");
                                continue;
                            }
                        };
                        match env {
                            AssistEnvelope::RpcRequest { id, tool, arguments } => {
                                let permit_sem = Arc::clone(&rpc_sem);
                                let exec = Arc::clone(&executor);
                                let appr = Arc::clone(&approver);
                                let tx = out_tx.clone();
                                let audit_log = audit.clone();
                                let approve_mode = cfg.approve_mode;

                                if requests.len() >= MAX_CONCURRENT_RPCS * 3 {
                                    break Some("too_many_requests");
                                }
                                requests.spawn(async move {
                                    let Ok(_permit) = permit_sem.acquire_owned().await else {
                                        return;
                                    };
                                    handle_rpc_request(
                                        id,
                                        tool,
                                        arguments,
                                        approve_mode,
                                        exec,
                                        appr,
                                        audit_log,
                                        tx,
                                    )
                                    .await;
                                });
                            }
                            AssistEnvelope::Goodbye { reason } => {
                                eprintln!("[conch-probe] controller ended session: {reason}");
                                break None;
                            }
                            _ => {}
                        }
                    }
                    Message::Ping(payload) => {
                        let _ = out_tx.send(OutgoingWs::Pong(payload)).await;
                    }
                    Message::Pong(_) => {}
                    Message::Close(_) => {
                        break None;
                    }
                    Message::Text(_) | Message::Frame(_) => {}
                }
            }
        }
    };

    // Revoke input before draining the encrypted writer on disconnect.
    requests.shutdown().await;
    drop(executor);
    drop(_desktop_revoke);
    if let Some(reason) = goodbye_reason {
        let _ = out_tx
            .send(OutgoingWs::envelope(AssistEnvelope::Goodbye {
                reason: reason.to_string(),
            }))
            .await;
    }
    drop(out_tx);
    let _ = time::timeout(Duration::from_secs(2), writer_handle).await;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn handle_rpc_request(
    id: String,
    tool: String,
    arguments: Value,
    approve_mode: ApproveMode,
    executor: Arc<ToolExecutor>,
    approver: Arc<dyn Approver>,
    audit: Option<AuditLogger>,
    out_tx: mpsc::Sender<OutgoingWs>,
) {
    let started = Instant::now();
    let args_redacted = redact_json_value(&arguments);

    // 1. Ceiling enforcement: tool MUST be registered under probe's configured mode/flags.
    let Some(spec) = executor.find_spec(&tool).cloned() else {
        let duration_ms = started.elapsed().as_millis() as u64;
        let msg = format!("tool '{tool}' is not enabled under this probe's configured policy");
        if let Some(a) = &audit {
            a.record(
                &tool,
                &args_redacted,
                approve_mode,
                "blocked",
                duration_ms,
                msg.len(),
                false,
            );
        }
        let _ = out_tx
            .send(OutgoingWs::envelope(AssistEnvelope::RpcResponse {
                id,
                result: ToolCallResult {
                    content: msg,
                    is_error: true,
                    duration_ms,
                    approved_by: "blocked".to_string(),
                },
            }))
            .await;
        return;
    };

    // 2. Approval engine enforcing probe's local ApproveMode ceiling.
    let desktop_grant = tool == desktop::ACTION && executor.desktop.is_some() && approve_mode != ApproveMode::Every;
    // 此操作只入队或查询本机审批，不能从中继传入审批结果。实际执行仍须客户确认。
    let queued_proposal = executor.is_shared_proposal(&tool) && approve_mode == ApproveMode::ReadonlyAuto;
    let needs_prompt = !desktop_grant && !queued_proposal && match approve_mode {
        ApproveMode::None => false,
        ApproveMode::ReadonlyAuto => !spec.read_only,
        ApproveMode::Every => true,
    };

    let approved_by = if queued_proposal {
        "customer-approval-queue".to_string()
    } else if desktop_grant { "customer-desktop-session".to_string() } else if !needs_prompt {
        match approve_mode {
            ApproveMode::None => "auto-none".to_string(),
            ApproveMode::ReadonlyAuto => "auto-readonly".to_string(),
            ApproveMode::Every => unreachable!(),
        }
    } else {
        let _ = out_tx
            .send(OutgoingWs::envelope(AssistEnvelope::ApprovalNotice {
                id: id.clone(),
                tool: tool.clone(),
                status: "pending".to_string(),
                detail: "awaiting local operator approval".to_string(),
            }))
            .await;

        let decision = approver
            .approve(ApprovalRequest {
                id: id.clone(),
                tool: tool.clone(),
                read_only: spec.read_only,
                args_redacted: args_redacted.clone(),
            })
            .await;

        match decision {
            ApprovalDecision::Approved => {
                let _ = out_tx
                    .send(OutgoingWs::envelope(AssistEnvelope::ApprovalNotice {
                        id: id.clone(),
                        tool: tool.clone(),
                        status: "approved".to_string(),
                        detail: "approved by operator".to_string(),
                    }))
                    .await;
                "operator".to_string()
            }
            ApprovalDecision::Denied(reason) => {
                let duration_ms = started.elapsed().as_millis() as u64;
                let _ = out_tx
                    .send(OutgoingWs::envelope(AssistEnvelope::ApprovalNotice {
                        id: id.clone(),
                        tool: tool.clone(),
                        status: "denied".to_string(),
                        detail: reason.clone(),
                    }))
                    .await;
                if let Some(a) = &audit {
                    a.record(
                        &tool,
                        &args_redacted,
                        approve_mode,
                        "denied",
                        duration_ms,
                        reason.len(),
                        false,
                    );
                }
                eprintln!(
                    "[conch-probe] tool={tool} approve={} decision=denied duration={}ms",
                    approve_mode, duration_ms
                );
                let _ = out_tx
                    .send(OutgoingWs::envelope(AssistEnvelope::RpcResponse {
                        id,
                        result: ToolCallResult {
                            content: format!("execution denied: {reason}"),
                            is_error: true,
                            duration_ms,
                            approved_by: "denied".to_string(),
                        },
                    }))
                    .await;
                return;
            }
        }
    };

    // 3. Execute tool (output already redacted & capped at 64 KiB).
    let exec_started = Instant::now();
    let (content, is_error) = match executor.execute(&tool, &arguments).await {
        Ok(out) => (out, false),
        Err(err) => (err, true),
    };
    let duration_ms = exec_started.elapsed().as_millis() as u64;

    eprintln!(
        "[conch-probe] tool={tool} approve={} decision={} duration={}ms bytes={} ok={}",
        approve_mode,
        approved_by,
        duration_ms,
        content.len(),
        !is_error
    );

    if let Some(a) = &audit {
        a.record(
            &tool,
            &args_redacted,
            approve_mode,
            &approved_by,
            duration_ms,
            content.len(),
            !is_error,
        );
    }

    let _ = out_tx
        .send(OutgoingWs::envelope(AssistEnvelope::RpcResponse {
            id,
            result: ToolCallResult {
                content,
                is_error,
                duration_ms,
                approved_by,
            },
        }))
        .await;
}
