//! Conch Remote Assist 2.0 controller & virtual MCP cluster integration.
//!
//! Manages an ephemeral end-to-end encrypted (`X25519` + `HKDF-SHA256` + `AES-256-GCM`)
//! WebSocket tunnel (supporting both single-probe legacy rooms and multi-probe blind
//! multiplexed cluster rooms) through `conch-relay` to one or more remote `conch-probe`
//! nodes, exposing cluster inspection, parallel fan-out, and per-node capabilities
//! natively as `mcp__assist__*` tools inside Conch's MCP client registry.
//!
//! Security & performance invariants:
//! - Persistent Ed25519 Controller Identity stored in OS Keychain (`remote_assist::identity_ed25519`)
//!   with automatic in-memory fallback for headless/CI environments and an ephemeral constructor
//!   for unit/E2E tests. Signs both `CreateRoom` (for relay `--allow-controller-key`) and per-peer
//!   encrypted `AssistEnvelope::ControllerAuth` (for probe `--trust-key` / `authorized_keys`).
//! - TLS-by-default relay policy: `wss://` required for all non-loopback hosts unless
//!   `allow_insecure_ws` is explicitly enabled; cloud metadata IPs/hostnames and embedded
//!   URL credentials are blocked (including async DNS SSRF checks before dialing).
//! - Full-duplex split WebSocket I/O with `TCP_NODELAY` (`disable_nagle = true`),
//!   `write_buffer_size(0)`, pre-allocation `MAX_FRAME_BYTES + MUX_HEADER_LEN` limits,
//!   per-peer independent X25519 channels (`ChannelSender` / `ChannelReceiver`), and 20s WS
//!   `Ping` keepalives.
//! - Local approval policy (`none` / `readonly-auto` / `every`) is enforced fail-closed
//!   before transmitting any RPC, while each remote probe independently enforces its own
//!   approval ceiling (the controller can never escalate beyond the probe's policy).
//! - Outbound arguments and inbound tool results are redacted before transmission, audit
//!   logging, and LLM exposure.

mod identity;
use identity::*;
mod relay;
mod session;
mod transport;
use transport::*;
mod cluster;
use cluster::*;
mod single;
use single::*;
mod rpc;

pub use identity::validate_assist_relay_url;
pub(crate) async fn check_share_relay(url: &url::Url) -> Result<(), String> {
    identity::check_relay_dns_ssrf(url).await
}

use super::{is_forbidden_metadata_ip, McpRemoteTool, McpToolCallOutput};
use crate::{redact::redact_sensitive, store::Store};
use base64::{engine::general_purpose::STANDARD as B64, Engine as _};
use conch_assist_proto::{
    build_handshake_transcript, build_relay_create_transcript, decode_mux_frame, encode_mux_frame,
    scrub_bytes, ApproveMode, AssistEnvelope, ChannelReceiver, ChannelSender, ControllerIdentity,
    DbAliasInfo, EphemeralKeypair, ProbeMode, RelayMessage, Role, ToolCallResult, ToolSpec,
    MAX_FRAME_BYTES, MUX_HEADER_LEN, PROTOCOL_VERSION,
};
use conch_relay::{start_relay, RelayConfig};
use futures_util::{future::join_all, SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::{HashMap, HashSet},
    net::IpAddr,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex, OnceLock,
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tauri::State;
use tokio::{
    net::TcpStream,
    sync::{mpsc, oneshot, Mutex as TokioMutex},
    task::JoinHandle,
    time,
};
use tokio_tungstenite::{
    connect_async_with_config,
    tungstenite::{protocol::WebSocketConfig, Bytes, Message},
    MaybeTlsStream, WebSocketStream,
};
use url::{Host, Url};

pub const REMOTE_ASSIST_SERVER_ID: &str = "remote-assist";
pub const REMOTE_ASSIST_SERVER_NAME: &str = "assist";
pub const REMOTE_ASSIST_STATE_EVENT: &str = "remote-assist-state";
pub const REMOTE_ASSIST_APPROVAL_EVENT: &str = "remote-assist-approval";
pub const REMOTE_ASSIST_LOCAL_RELAY_EVENT: &str = "remote-assist-local-relay";

const IDENTITY_SECRET_KEY: &str = "remote_assist::identity_ed25519";
const DEFAULT_TTL_SECS: u64 = 1800;
const MAX_TTL_SECS: u64 = 86_400;
const DEFAULT_MAX_PEERS: u32 = 16;
const HARD_MAX_PEERS: u32 = 32;
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
const RPC_CALL_TIMEOUT: Duration = Duration::from_secs(75);
const WS_PING_INTERVAL: Duration = Duration::from_secs(20);

fn default_ttl_secs() -> u64 {
    DEFAULT_TTL_SECS
}

fn default_true() -> bool {
    true
}

fn default_max_peers() -> u32 {
    DEFAULT_MAX_PEERS
}

fn now_unix_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn next_req_id(session_id: u64) -> String {
    static SEQ: AtomicU64 = AtomicU64::new(1);
    format!("ra-{session_id}-{}", SEQ.fetch_add(1, Ordering::Relaxed))
}

fn ensure_rustls_crypto_provider() {
    static INIT: OnceLock<()> = OnceLock::new();
    INIT.get_or_init(|| {
        let _ = rustls::crypto::ring::default_provider().install_default();
    });
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAssistIdentity {
    pub public_key: String,  // "conch-ed25519:<base64>"
    pub fingerprint: String, // "SHA256:xxxxxxxx:yyyyyyyy"
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAssistToolInfo {
    pub name: String,
    pub description: String,
    pub read_only: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAssistDbAlias {
    pub alias: String,
    pub engine: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAssistNodeInfo {
    pub peer_id: u32,
    pub hostname: String,
    pub label: String,
    pub role: String,
    pub os: String,
    pub arch: String,
    pub probe_version: String,
    pub sas_code: String,
    pub probe_mode: String,
    pub probe_approve_mode: String,
    pub tools: Vec<RemoteAssistToolInfo>,
    pub db_aliases: Vec<RemoteAssistDbAlias>,
    pub log_dirs: Vec<String>,
    pub has_docker: bool,
    pub has_kube: bool,
    pub has_ssh_targets: bool,
    #[serde(default)]
    pub service_servers: Vec<String>,
    pub call_count: u64,
    pub last_rtt_ms: Option<u64>,
    pub connected_at_ms: i64,
    pub pending_approval_tool: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAssistNodeCallResult {
    pub peer_id: u32,
    pub label: String,
    pub hostname: String,
    pub role: String,
    pub tool_name: String,
    pub ok: bool,
    pub is_error: bool,
    pub content: String,
    pub duration_ms: u64,
    pub approved_by: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAssistStatus {
    #[serde(default)]
    pub room_id: u64,
    #[serde(default)]
    pub external_mcp_share: Option<String>,
    #[serde(default)]
    pub external_mcp_control: bool,
    #[serde(default)]
    pub external_mcp_proposals: bool,
    pub state: String,
    pub relay_url: String,
    pub pairing_code: Option<String>,
    pub sas_code: Option<String>,
    pub hostname: Option<String>,
    pub os: Option<String>,
    pub arch: Option<String>,
    pub probe_version: Option<String>,
    pub probe_mode: Option<String>,
    pub probe_approve_mode: Option<String>,
    pub local_approve_mode: String,
    pub ttl_secs: u64,
    pub expires_at_ms: Option<i64>,
    pub connected_at_ms: Option<i64>,
    pub tools: Vec<RemoteAssistToolInfo>,
    pub call_count: u64,
    pub last_error: Option<String>,
    pub pending_approval_tool: Option<String>,
    pub allow_multi_probe: bool,
    pub max_peers: u32,
    pub controller_public_key: Option<String>,
    pub controller_fingerprint: Option<String>,
    pub nodes: Vec<RemoteAssistNodeInfo>,
}

impl RemoteAssistStatus {
    fn idle(local_approve: ApproveMode, identity: Option<&RemoteAssistIdentity>) -> Self {
        Self {
            room_id: 0,
            external_mcp_share: None,
            external_mcp_control: false,
            external_mcp_proposals: false,
            state: "idle".to_string(),
            relay_url: String::new(),
            pairing_code: None,
            sas_code: None,
            hostname: None,
            os: None,
            arch: None,
            probe_version: None,
            probe_mode: None,
            probe_approve_mode: None,
            local_approve_mode: local_approve.as_str().to_string(),
            ttl_secs: 0,
            expires_at_ms: None,
            connected_at_ms: None,
            tools: Vec::new(),
            call_count: 0,
            last_error: None,
            pending_approval_tool: None,
            allow_multi_probe: true,
            max_peers: DEFAULT_MAX_PEERS,
            controller_public_key: identity.map(|i| i.public_key.clone()),
            controller_fingerprint: identity.map(|i| i.fingerprint.clone()),
            nodes: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAssistCreateInput {
    pub relay_url: String,
    #[serde(default)]
    pub auth_token: Option<String>,
    #[serde(default = "default_ttl_secs")]
    pub ttl_secs: u64,
    #[serde(default)]
    pub local_approve_mode: Option<String>,
    #[serde(default)]
    pub allow_insecure_ws: bool,
    #[serde(default = "default_true")]
    pub allow_multi_probe: bool,
    #[serde(default = "default_max_peers")]
    pub max_peers: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAssistApprovalPayload {
    pub id: String,
    pub tool: String,
    pub status: String,
    pub detail: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peer_id: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAssistLocalRelayStatus {
    pub running: bool,
    pub bind_addr: Option<String>,
    pub ws_url: Option<String>,
    pub lan_urls: Vec<String>,
    pub port: Option<u16>,
    pub bind_lan: bool,
    pub controller_locked: bool,
    pub auth_token_required: bool,
}

impl RemoteAssistLocalRelayStatus {
    fn idle() -> Self {
        Self {
            running: false,
            bind_addr: None,
            ws_url: None,
            lan_urls: Vec::new(),
            port: None,
            bind_lan: false,
            controller_locked: false,
            auth_token_required: false,
        }
    }

    fn refresh_lan_urls(&mut self) {
        self.lan_urls = match (self.running && self.bind_lan, self.port) {
            (true, Some(port)) => detect_lan_ipv4s()
                .into_iter()
                .map(|ip| format!("ws://{ip}:{port}"))
                .collect(),
            _ => Vec::new(),
        };
    }

    fn controller_url(&self, advertised: &Url) -> Option<Url> {
        if !self.running {
            return None;
        }
        let is_local = self
            .ws_url
            .iter()
            .chain(&self.lan_urls)
            .any(|candidate| Url::parse(candidate).is_ok_and(|url| url == *advertised));
        self.ws_url
            .as_deref()
            .filter(|_| is_local)
            .and_then(|url| Url::parse(url).ok())
    }
}

#[derive(Clone, Default)]
pub enum EventSink {
    #[default]
    None,
    Tauri(tauri::AppHandle),
}

impl EventSink {
    pub fn from_app(app: Option<tauri::AppHandle>) -> Self {
        match app {
            Some(handle) => Self::Tauri(handle),
            None => Self::None,
        }
    }

    fn emit_state(&self, status: &RemoteAssistStatus) {
        if let Self::Tauri(app) = self {
            use tauri::Emitter;
            let _ = app.emit(REMOTE_ASSIST_STATE_EVENT, status);
        }
    }

    fn emit_approval(&self, payload: &RemoteAssistApprovalPayload) {
        if let Self::Tauri(app) = self {
            use tauri::Emitter;
            let _ = app.emit(REMOTE_ASSIST_APPROVAL_EVENT, payload);
        }
    }

    fn emit_local_relay(&self, status: &RemoteAssistLocalRelayStatus) {
        if let Self::Tauri(app) = self {
            use tauri::Emitter;
            let _ = app.emit(REMOTE_ASSIST_LOCAL_RELAY_EVENT, status);
        }
    }
}

enum OutgoingControllerFrame {
    Text(Box<RelayMessage>),
    MuxBinary { peer_id: u32, frame: Vec<u8> },
    RawBinary(Vec<u8>),
    Pong(Bytes),
}

struct ActiveHandle {
    cancel_tx: Option<oneshot::Sender<String>>,
    task_handle: Option<JoinHandle<()>>,
}

struct ActivePeer {
    sas_code: String,
    enc_tx: Arc<TokioMutex<ChannelSender>>,
    info: Option<RemoteAssistNodeInfo>,
    tool_specs: Vec<ToolSpec>,
    pending_rpcs: HashMap<String, oneshot::Sender<Result<ToolCallResult, String>>>,
    pending_approval_id: Option<String>,
}

struct AssistInner {
    session_id: u64,
    status: RemoteAssistStatus,
    local_approve: ApproveMode,
    controller_identity: Option<RemoteAssistIdentity>,
    is_mux: bool,
    out_tx: Option<mpsc::Sender<OutgoingControllerFrame>>,
    peers: HashMap<u32, ActivePeer>,
    sink: EventSink,
    active: Option<ActiveHandle>,
    evidence: std::collections::VecDeque<Value>,
}

const EVERY_BLOCKS_EXTERNAL: &str =
    "逐次审批模式下无法开启外部 AI 访问。 / External AI access is unavailable in per-call approval mode.";

impl AssistInner {
    fn supports_proposals(&self) -> bool {
        self.status
            .nodes
            .iter()
            .any(|node| crate::mcp::assist::Action::ProposeExec.supported(node))
    }

    fn revoke_external_share(&mut self) {
        self.status.external_mcp_share = None;
        self.status.external_mcp_control = false;
        self.status.external_mcp_proposals = false;
        self.evidence.clear();
    }

    // 同一房间改变权限后也要更换目标 ID，避免旧请求和缓存结果跨授权生效。
    fn grant_external_access(&mut self, control: bool, proposals: bool) -> Result<(), String> {
        if self.local_approve == ApproveMode::Every {
            return Err(EVERY_BLOCKS_EXTERNAL.into());
        }
        if proposals && !self.supports_proposals() {
            return Err(
                "没有客户授权变更提案。 / No customer has enabled change proposals.".into(),
            );
        }
        if self.status.external_mcp_share.is_some()
            && self.status.external_mcp_control == control
            && self.status.external_mcp_proposals == proposals
        {
            return Ok(());
        }
        let mut bytes = [0u8; 16];
        getrandom::fill(&mut bytes).map_err(|e| e.to_string())?;
        self.status.external_mcp_share = Some(bytes.iter().map(|b| format!("{b:02x}")).collect());
        self.status.external_mcp_control = control;
        self.status.external_mcp_proposals = proposals;
        self.evidence.clear();
        Ok(())
    }

    // 外部客户端无法参与控制端逐次审批，发现、调用和诊断记录均需同一份有效授权。
    fn external_grant(&self) -> Option<&str> {
        if self.status.state != "connected" || self.local_approve == ApproveMode::Every {
            return None;
        }
        self.status.external_mcp_share.as_deref()
    }

    fn allows_external_result(&self, grant: &str, peer_id: u32) -> bool {
        self.external_grant() == Some(grant) && self.peers.contains_key(&peer_id)
    }
}

impl Default for AssistInner {
    fn default() -> Self {
        let local_approve = ApproveMode::default();
        Self {
            session_id: 0,
            status: RemoteAssistStatus::idle(local_approve, None),
            local_approve,
            controller_identity: None,
            is_mux: true,
            out_tx: None,
            peers: HashMap::new(),
            sink: EventSink::None,
            active: None,
            evidence: std::collections::VecDeque::new(),
        }
    }
}

struct RunningLocalRelay {
    handle: JoinHandle<()>,
    auth_token: Option<String>,
    status: RemoteAssistLocalRelayStatus,
}

/// Tauri managed state controlling the active Remote Assist E2EE cluster session.
pub struct RemoteAssistManager {
    lifecycle_lock: TokioMutex<()>,
    identity: TokioMutex<Option<Arc<ControllerIdentity>>>,
    use_keychain_identity: bool,
    state: Arc<Mutex<AssistInner>>,
    local_relay: TokioMutex<Option<RunningLocalRelay>>,
}

impl Default for RemoteAssistManager {
    fn default() -> Self {
        Self {
            lifecycle_lock: TokioMutex::new(()),
            identity: TokioMutex::new(None),
            use_keychain_identity: true,
            state: Arc::new(Mutex::new(AssistInner::default())),
            local_relay: TokioMutex::new(None),
        }
    }
}

impl RemoteAssistManager {
    /// Create a manager with a purely in-memory Ed25519 identity (never touches OS Keychain).
    /// Intended for unit and E2E tests.
    pub fn new_with_ephemeral_identity() -> Self {
        Self {
            lifecycle_lock: TokioMutex::new(()),
            identity: TokioMutex::new(None),
            use_keychain_identity: false,
            state: Arc::new(Mutex::new(AssistInner::default())),
            local_relay: TokioMutex::new(None),
        }
    }

    /// Return a snapshot of the current Remote Assist session status.
    pub async fn status(&self) -> RemoteAssistStatus {
        self.state
            .lock()
            .map(|g| g.status.clone())
            .unwrap_or_else(|_| RemoteAssistStatus::idle(ApproveMode::default(), None))
    }

    fn set_external_share(
        &self,
        room_id: u64,
        enabled: bool,
        allow_control: Option<bool>,
        allow_proposals: Option<bool>,
    ) -> Result<RemoteAssistStatus, String> {
        let (snapshot, sink) = {
            let mut inner = self.state.lock().map_err(|e| e.to_string())?;
            if inner.status.state != "connected" || inner.session_id != room_id {
                return Err("协助会话已变更 / Assistance room changed".into());
            }
            if !enabled {
                inner.revoke_external_share();
            } else {
                // 提案必须单独开启，不能由过期的按钮事件重新打开已撤销的共享。
                if (allow_proposals.is_some() || allow_control == Some(false))
                    && inner.external_grant().is_none()
                {
                    return Err("请先开启外部 AI 访问。 / Enable external AI access first.".into());
                }
                let control = allow_control.unwrap_or(inner.status.external_mcp_control);
                let proposals = allow_proposals.unwrap_or(inner.status.external_mcp_proposals);
                inner.grant_external_access(control, proposals)?;
            }
            (inner.status.clone(), inner.sink.clone())
        };
        sink.emit_state(&snapshot);
        Ok(snapshot)
    }

    pub(crate) fn external_nodes(&self) -> Result<String, String> {
        use crate::mcp::assist::Action;
        let inner = self.state.lock().map_err(|e| e.to_string())?;
        let status = &inner.status;
        let Some(grant) = inner.external_grant() else {
            if status.state == "connected" && inner.local_approve == ApproveMode::Every {
                return Ok(json!({"state":"approval_required", "nodes":[], "hint":"逐次审批模式下外部 AI 不能调用远程工具。 / External access is unavailable in per-call approval mode."}).to_string());
            }
            let state = if status.state == "connected" {
                "sharing_disabled"
            } else {
                &status.state
            };
            return Ok(json!({"state":state,"nodes":[], "hint":"连接节点后在远程协助工作台开启「外部 AI 访问」。 / Connect a node and enable External AI access in Remote Assist."}).to_string());
        };
        let nodes: Vec<_> = status.nodes.iter().map(|node| {
            let actions: Vec<_> = Action::ALL.into_iter().filter(|action|
                action.supported(node)
                    && (!action.is_control() || status.external_mcp_control)
                    && (*action != Action::ProposeExec || status.external_mcp_proposals)
            ).collect();
            let operations: Vec<_> = actions.iter().map(|action| {
                let spec = inner.peers.get(&node.peer_id)
                    .and_then(|peer| peer.tool_specs.iter().find(|s| action.matches_spec(&s.name, s.read_only)));
                let schema = match action {
                    Action::ClusterSsh => {
                        let targets = spec
                            .and_then(|spec| spec.input_schema.pointer("/properties/targets"))
                            .cloned().unwrap_or_else(|| json!({"type":"array","items":{"type":"string"}}));
                        json!({"type":"object","properties":{"targets":targets,
                            "preset":{"type":"string","enum":crate::mcp::assist::SSH_CHECKS}},
                            "required":["preset"],"additionalProperties":false})
                    }
                    Action::EvidenceGet => json!({"type":"object","properties":{"id":{"type":"string"}},"required":["id"],"additionalProperties":false}),
                    Action::LogTail => json!({"type":"object","properties":{"path":{"type":"string"},"lines":{"type":"integer","minimum":1,"maximum":200}},"required":["path"],"additionalProperties":false}),
                    _ if action.uses_params() || action.is_exec() || matches!(action, Action::ServiceReport | Action::FailedServices) => {
                        spec.map(|s| s.input_schema.clone()).unwrap_or_else(||json!({"type":"object"}))
                    }
                    _ => json!({"type":"object","properties":{},"additionalProperties":false}),
                };
                json!({
                    "tool": action.mcp_tool(), "action": action,
                    "argument_location": if action.uses_params() {"params"} else {"root"},
                    "params_schema": schema, "read_only": action.is_read_only()
                })
            }).collect();
            json!({"operations":operations,"control_enabled":status.external_mcp_control,"db_aliases":node.db_aliases,"target":format!("{grant}:{}",node.peer_id),"hostname":node.hostname,"label":node.label,
                "os":node.os,"arch":node.arch,"probe_version":node.probe_version,"actions":actions,"log_dirs":node.log_dirs,"service_servers":node.service_servers})
        }).collect();
        Ok(json!({"state":"connected","nodes":nodes}).to_string())
    }

    pub(crate) async fn external_inspect(
        &self,
        store: &Mutex<Store>,
        check: crate::mcp::assist::Inspection,
    ) -> Result<String, String> {
        let arguments = check.arguments()?;
        let (grant, peer) = check
            .target
            .split_once(':')
            .ok_or("Invalid target / 无效目标")?;
        let peer: u32 = peer.parse().map_err(|_| "Invalid peer / 无效节点")?;
        if check.action.is_evidence() {
            let inner = self.state.lock().map_err(|e| e.to_string())?;
            if !inner.allows_external_result(grant, peer) {
                return Err("Evidence not shared / 此证据未共享".into());
            }
            let entries: Vec<_> = inner
                .evidence
                .iter()
                .filter(|e| e["peer_id"] == peer)
                .collect();
            return match check.action {
                crate::mcp::assist::Action::EvidenceGet => entries.iter().find(|e|e["id"].as_str()==arguments["id"].as_str() && arguments["id"].is_string()).map(|v|v.to_string()).ok_or("Evidence expired or unknown / 证据已过期或不存在".into()),
                _ => Ok(json!({"evidence":entries.iter().map(|e|{let mut v=(*e).clone();v.as_object_mut().unwrap().remove("content");v}).collect::<Vec<_>>(),"retention":"Current room, last 100 results; cleared when sharing ends"}).to_string()),
            };
        }
        let result = self
            .call_node_scoped(
                store,
                Some(peer),
                check.action.tool(),
                arguments,
                false,
                Some((grant, check.action)),
            )
            .await?;
        // Do not deliver a delayed result after the operator revokes access.
        if !self
            .state
            .lock()
            .map_err(|e| e.to_string())?
            .allows_external_result(grant, peer)
        {
            return Err("Sharing ended / 已停止共享".into());
        }
        if !result.ok {
            return Err(result.content);
        }
        if check.action.is_exec() {
            return crate::mcp::assist::exec_result(&check, &result.hostname, &result.content);
        }
        if matches!(
            check.action,
            crate::mcp::assist::Action::WindowSnapshot
                | crate::mcp::assist::Action::DesktopSnapshot
        ) {
            return Ok(result.content);
        }
        if matches!(
            check.action,
            crate::mcp::assist::Action::ServiceReport | crate::mcp::assist::Action::FailedServices
        ) {
            let report: Value = serde_json::from_str(&result.content)
                .map_err(|_| "Incomplete service report / 服务诊断返回的数据不完整")?;
            if report["server"].as_str() != check.server.as_deref()
                || report["hostname"].as_str().is_none_or(str::is_empty)
            {
                return Err("Service report source mismatch / 服务诊断来源不匹配".into());
            }
            return Ok(json!({"target":check.target,"action":check.action,"access_host":result.hostname,"report":report}).to_string());
        }
        if matches!(check.action, crate::mcp::assist::Action::Metrics) {
            if let Ok(payload) = serde_json::from_str::<Value>(&result.content) {
                if payload["os"] == "windows" && payload["mem_total_mb"].as_u64() == Some(0) {
                    return Err("Windows 探针未采集到主机指标，请更新协助程序。 / Update the Windows helper to collect host metrics.".into());
                }
            }
        }
        Ok(
            json!({"target":check.target, "hostname":result.hostname, "action":check.action,
                  "content":crate::mcp::tools::redact_and_cap(&result.content, 64 * 1024)})
            .to_string(),
        )
    }
}

#[tauri::command]
pub async fn remote_assist_identity(
    assist: State<'_, RemoteAssistManager>,
) -> Result<RemoteAssistIdentity, String> {
    assist.identity().await
}

#[tauri::command]
pub async fn remote_assist_create(
    app: tauri::AppHandle,
    assist: State<'_, RemoteAssistManager>,
    input: RemoteAssistCreateInput,
) -> Result<RemoteAssistStatus, String> {
    assist.create_session(Some(app), input).await
}

#[tauri::command]
pub async fn remote_assist_status(
    assist: State<'_, RemoteAssistManager>,
) -> Result<RemoteAssistStatus, String> {
    Ok(assist.status().await)
}

#[tauri::command]
pub async fn remote_assist_set_external_mcp(
    app: tauri::AppHandle,
    mcp: State<'_, crate::mcp::McpServerState>,
    assist: State<'_, RemoteAssistManager>,
    room_id: u64,
    enabled: bool,
    allow_control: Option<bool>,
    allow_proposals: Option<bool>,
) -> Result<RemoteAssistStatus, String> {
    // 收回权限不能依赖本地 MCP 仍在运行或允许访问。
    let revoking = matches!(
        (allow_control, allow_proposals),
        (Some(false), None) | (None, Some(false)) | (Some(false), Some(false))
    );
    if enabled && !revoking {
        let status = assist.status().await;
        if status.room_id != room_id || status.state != "connected" {
            return Err("协助会话已变更 / Assistance room changed".into());
        }
        if status.local_approve_mode == ApproveMode::Every.as_str() {
            return Err(EVERY_BLOCKS_EXTERNAL.into());
        }
        mcp.ensure_assist_server(&app).await?;
        if allow_proposals == Some(true) && !mcp.status_snapshot().await.allow_proposals {
            return Err(
                "请先在 MCP 设置中开启变更提案。 / Enable change proposals in MCP settings first."
                    .into(),
            );
        }
    }
    assist.set_external_share(room_id, enabled, allow_control, allow_proposals)
}

#[tauri::command]
pub async fn remote_assist_set_local_approve(
    app: tauri::AppHandle,
    assist: State<'_, RemoteAssistManager>,
    mode: String,
) -> Result<RemoteAssistStatus, String> {
    assist.set_local_approve_mode(Some(app), &mode).await
}

#[tauri::command]
pub async fn remote_assist_disconnect(
    app: tauri::AppHandle,
    assist: State<'_, RemoteAssistManager>,
) -> Result<RemoteAssistStatus, String> {
    Ok(assist.disconnect(Some(app)).await)
}

#[tauri::command]
pub async fn remote_assist_call_node(
    state: State<'_, Mutex<Store>>,
    assist: State<'_, RemoteAssistManager>,
    peer_id: Option<u32>,
    tool_name: String,
    arguments: Option<Value>,
    approved: Option<bool>,
) -> Result<RemoteAssistNodeCallResult, String> {
    assist
        .call_node(
            &state,
            peer_id,
            &tool_name,
            arguments.unwrap_or_else(|| json!({})),
            approved.unwrap_or(false),
        )
        .await
}

#[tauri::command]
pub async fn remote_assist_fanout(
    state: State<'_, Mutex<Store>>,
    assist: State<'_, RemoteAssistManager>,
    peer_ids: Option<Vec<u32>>,
    tool_name: String,
    arguments: Option<Value>,
    approved: Option<bool>,
) -> Result<Vec<RemoteAssistNodeCallResult>, String> {
    assist
        .fanout_nodes(
            &state,
            peer_ids,
            &tool_name,
            arguments.unwrap_or_else(|| json!({})),
            approved.unwrap_or(false),
        )
        .await
}

#[tauri::command]
pub async fn remote_assist_kick_node(
    app: tauri::AppHandle,
    assist: State<'_, RemoteAssistManager>,
    peer_id: u32,
) -> Result<RemoteAssistStatus, String> {
    assist.kick_node(Some(app), peer_id).await
}

#[tauri::command]
pub async fn remote_assist_local_relay_status(
    assist: State<'_, RemoteAssistManager>,
) -> Result<RemoteAssistLocalRelayStatus, String> {
    Ok(assist.local_relay_status().await)
}

#[tauri::command]
pub async fn remote_assist_local_relay_start(
    app: tauri::AppHandle,
    assist: State<'_, RemoteAssistManager>,
    bind_lan: Option<bool>,
    port: Option<u16>,
    auth_token: Option<String>,
) -> Result<RemoteAssistLocalRelayStatus, String> {
    assist
        .local_relay_start(
            Some(EventSink::Tauri(app)),
            bind_lan.unwrap_or(false),
            port,
            auth_token,
        )
        .await
}

#[tauri::command]
pub async fn remote_assist_local_relay_stop(
    app: tauri::AppHandle,
    assist: State<'_, RemoteAssistManager>,
) -> Result<RemoteAssistLocalRelayStatus, String> {
    Ok(assist.local_relay_stop(Some(EventSink::Tauri(app))).await)
}
