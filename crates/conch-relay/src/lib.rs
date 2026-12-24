//! Stateless blind WebSocket relay server for Conch Remote Assist.
//!
//! Security & performance invariants:
//! - Blind forwarding: after pairing (`CreateRoom` + `JoinRoom` + `PeerJoined` / `PeerAccept`),
//!   the relay forwards `Message::Binary` frames verbatim (or prefixed with a 4-byte `peer_id`
//!   in multi-probe cluster rooms) without ever inspecting or decrypting payloads.
//! - Low latency: sets `TCP_NODELAY` on every accepted socket, uses `write_buffer_size(0)`
//!   for immediate writes, splits WebSocket streams for full-duplex concurrent pumping,
//!   and emits WebSocket `Ping` frames every 20s to keep NAT/corporate proxies warm.
//! - Hardened security: constant-time `--auth-token` check (`ring::constant_time`),
//!   optional Ed25519 controller identity allowlist (`--allow-controller-key`),
//!   pre-allocation frame ceiling (`max_frame_bytes`), per-IP creation & bad-guess rate limits,
//!   global anti-distributed-brute-force join circuit breaker, 12-char 60-bit v2 pairing codes,
//!   room join expiry, and hard `max_session_ttl` session cutoff.

use conch_assist_proto::{
    build_relay_create_transcript, crypto::validate_pubkey_b64, decode_mux_frame, encode_mux_frame,
    generate_pairing_code, generate_pairing_code_v2, normalize_pairing_code, parse_trust_key,
    verify_ed25519_signature, RelayMessage, MAX_FRAME_BYTES, MUX_HEADER_LEN,
};
use futures_util::{SinkExt, StreamExt};
use rustls_pki_types::{pem::PemObject, CertificateDer, PrivateKeyDer};
use std::{
    collections::HashMap,
    net::{IpAddr, SocketAddr},
    path::PathBuf,
    pin::Pin,
    sync::{Arc, OnceLock},
    task::{Context, Poll},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio::{
    io::{AsyncRead, AsyncWrite, ReadBuf},
    net::{TcpListener, TcpStream},
    sync::{mpsc, oneshot, Mutex},
    task::JoinHandle,
    time,
};
use tokio_rustls::TlsAcceptor;
use tokio_tungstenite::{
    accept_async_with_config,
    tungstenite::{protocol::WebSocketConfig, Message},
    WebSocketStream,
};

const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
const PING_INTERVAL: Duration = Duration::from_secs(20);
const MAX_BAD_JOIN_GUESSES: usize = 3;
const RATE_LIMIT_WINDOW: Duration = Duration::from_secs(60);
const HARD_MAX_PEERS_PER_ROOM: u32 = 32;
const AUTH_TS_SKEW_SECS: u64 = 120;

fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Configuration for [`start_relay`].
#[derive(Clone, Debug)]
pub struct RelayConfig {
    /// Listen socket address, e.g. `"0.0.0.0:8787"` or `"127.0.0.1:0"`.
    pub bind: String,
    /// Optional shared secret required by `CreateRoom` (verified in constant time).
    pub auth_token: Option<String>,
    /// Maximum allowed WebSocket message/frame size in bytes (default: 1 MiB).
    pub max_frame_bytes: usize,
    /// Maximum time a single-probe waiting room remains joinable before expiry (default: 5 min).
    pub room_join_ttl: Duration,
    /// Hard upper bound on any bridged session lifetime (default: 2 hours).
    pub max_session_ttl: Duration,
    /// Maximum rooms a single client IP may create per rolling minute (default: 20).
    pub max_rooms_per_ip_per_min: usize,
    /// Optional allowlist of Ed25519 controller identity public keys.
    /// When non-empty, `CreateRoom` MUST carry a valid Ed25519 signature over
    /// `build_relay_create_transcript` within ±120s from one of these keys.
    pub allow_controller_keys: Vec<[u8; 32]>,
    /// Global rolling-minute failed join ceiling across ALL IPs (anti-distributed-brute-force; default: 60).
    pub max_global_bad_joins_per_min: usize,
    /// Maximum concurrent probes allowed in a multi-probe cluster room (default: 16, hard cap: 32).
    pub max_peers_per_room: u32,
    /// Emit 12-char `XXXX-XXXX-XXXX` (60-bit) v2 pairing codes by default (`false` emits 8-char v1).
    pub use_v2_pairing_code: bool,
    /// Optional PEM certificate chain path for native TLS (`wss://`). Must be paired with `tls_key_path`.
    pub tls_cert_path: Option<PathBuf>,
    /// Optional PEM private key path for native TLS (`wss://`). Must be paired with `tls_cert_path`.
    pub tls_key_path: Option<PathBuf>,
}

impl Default for RelayConfig {
    fn default() -> Self {
        Self {
            bind: "0.0.0.0:8787".to_string(),
            auth_token: None,
            max_frame_bytes: MAX_FRAME_BYTES,
            room_join_ttl: Duration::from_secs(300),
            max_session_ttl: Duration::from_secs(7200),
            max_rooms_per_ip_per_min: 20,
            allow_controller_keys: Vec::new(),
            max_global_bad_joins_per_min: 60,
            max_peers_per_room: 16,
            use_v2_pairing_code: true,
            tls_cert_path: None,
            tls_key_path: None,
        }
    }
}

/// Transport stream wrapper allowing transparent plaintext (`ws://`) or native TLS (`wss://`).
enum RelayStream {
    Plain(TcpStream),
    Tls(Box<tokio_rustls::server::TlsStream<TcpStream>>),
}

impl AsyncRead for RelayStream {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        match self.get_mut() {
            RelayStream::Plain(s) => Pin::new(s).poll_read(cx, buf),
            RelayStream::Tls(s) => Pin::new(s.as_mut()).poll_read(cx, buf),
        }
    }
}

impl AsyncWrite for RelayStream {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        match self.get_mut() {
            RelayStream::Plain(s) => Pin::new(s).poll_write(cx, buf),
            RelayStream::Tls(s) => Pin::new(s.as_mut()).poll_write(cx, buf),
        }
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        match self.get_mut() {
            RelayStream::Plain(s) => Pin::new(s).poll_flush(cx),
            RelayStream::Tls(s) => Pin::new(s.as_mut()).poll_flush(cx),
        }
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        match self.get_mut() {
            RelayStream::Plain(s) => Pin::new(s).poll_shutdown(cx),
            RelayStream::Tls(s) => Pin::new(s.as_mut()).poll_shutdown(cx),
        }
    }
}

fn ensure_rustls_crypto_provider() {
    static PROVIDER: OnceLock<()> = OnceLock::new();
    PROVIDER.get_or_init(|| {
        let _ = rustls::crypto::ring::default_provider().install_default();
    });
}

fn build_tls_acceptor(cfg: &RelayConfig) -> Result<Option<Arc<TlsAcceptor>>, String> {
    match (&cfg.tls_cert_path, &cfg.tls_key_path) {
        (None, None) => Ok(None),
        (Some(_), None) | (None, Some(_)) => {
            Err("both --tls-cert and --tls-key must be provided together".to_string())
        }
        (Some(cert_path), Some(key_path)) => {
            ensure_rustls_crypto_provider();
            let certs: Vec<CertificateDer<'static>> = CertificateDer::pem_file_iter(cert_path)
                .map_err(|e| {
                    format!(
                        "failed to open TLS certificate '{}': {e}",
                        cert_path.display()
                    )
                })?
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| {
                    format!(
                        "failed to parse TLS certificate '{}': {e}",
                        cert_path.display()
                    )
                })?;
            if certs.is_empty() {
                return Err(format!(
                    "TLS certificate file '{}' contains no PEM certificates",
                    cert_path.display()
                ));
            }
            let key = PrivateKeyDer::from_pem_file(key_path).map_err(|e| {
                format!(
                    "failed to load TLS private key '{}': {e}",
                    key_path.display()
                )
            })?;
            let server_cfg = rustls::ServerConfig::builder()
                .with_no_client_auth()
                .with_single_cert(certs, key)
                .map_err(|e| format!("invalid TLS certificate/key pair: {e}"))?;
            Ok(Some(Arc::new(TlsAcceptor::from(Arc::new(server_cfg)))))
        }
    }
}

struct JoinedProbe {
    probe_pubkey_b64: String,
    probe_ws: WebSocketStream<RelayStream>,
}

enum RoomKind {
    Single {
        join_tx: oneshot::Sender<JoinedProbe>,
    },
    Cluster {
        join_tx: mpsc::Sender<JoinedProbe>,
    },
}

struct PendingRoom {
    kind: RoomKind,
    expires_at: Instant,
    bad_attempts: usize,
}

struct RelayState {
    rooms: HashMap<String, PendingRoom>,
    ip_room_creations: HashMap<IpAddr, Vec<Instant>>,
    ip_failed_joins: HashMap<IpAddr, Vec<Instant>>,
    global_failed_joins: Vec<Instant>,
}

impl RelayState {
    fn new() -> Self {
        Self {
            rooms: HashMap::new(),
            ip_room_creations: HashMap::new(),
            ip_failed_joins: HashMap::new(),
            global_failed_joins: Vec::new(),
        }
    }

    fn sweep(&mut self, now: Instant, join_ttl: Duration) {
        self.rooms.retain(|_, room| room.expires_at > now);
        self.ip_room_creations.retain(|_, hits| {
            hits.retain(|t| now.duration_since(*t) < RATE_LIMIT_WINDOW);
            !hits.is_empty()
        });
        let fail_window = join_ttl.max(RATE_LIMIT_WINDOW);
        self.ip_failed_joins.retain(|_, hits| {
            hits.retain(|t| now.duration_since(*t) < fail_window);
            !hits.is_empty()
        });
        self.global_failed_joins
            .retain(|t| now.duration_since(*t) < RATE_LIMIT_WINDOW);
    }

    fn record_room_creation(&mut self, ip: IpAddr, limit: usize, now: Instant) -> bool {
        let hits = self.ip_room_creations.entry(ip).or_default();
        hits.retain(|t| now.duration_since(*t) < RATE_LIMIT_WINDOW);
        if hits.len() >= limit {
            return false;
        }
        hits.push(now);
        true
    }

    fn is_global_join_circuit_open(&mut self, limit: usize, now: Instant) -> bool {
        if limit == 0 {
            return false;
        }
        self.global_failed_joins
            .retain(|t| now.duration_since(*t) < RATE_LIMIT_WINDOW);
        self.global_failed_joins.len() >= limit
    }

    fn is_join_locked_out(&mut self, ip: IpAddr, now: Instant, join_ttl: Duration) -> bool {
        let fail_window = join_ttl.max(RATE_LIMIT_WINDOW);
        if let Some(hits) = self.ip_failed_joins.get_mut(&ip) {
            hits.retain(|t| now.duration_since(*t) < fail_window);
            return hits.len() >= MAX_BAD_JOIN_GUESSES;
        }
        false
    }

    fn record_failed_join(&mut self, ip: IpAddr, now: Instant, join_ttl: Duration) -> usize {
        self.global_failed_joins
            .retain(|t| now.duration_since(*t) < RATE_LIMIT_WINDOW);
        self.global_failed_joins.push(now);

        let fail_window = join_ttl.max(RATE_LIMIT_WINDOW);
        let hits = self.ip_failed_joins.entry(ip).or_default();
        hits.retain(|t| now.duration_since(*t) < fail_window);
        hits.push(now);
        hits.len()
    }
}

#[allow(deprecated)]
fn verify_auth_token(expected: Option<&str>, provided: Option<&str>) -> bool {
    match expected {
        None => true,
        Some(exp) => {
            let Some(got) = provided else {
                return false;
            };
            ring::constant_time::verify_slices_are_equal(exp.as_bytes(), got.as_bytes()).is_ok()
        }
    }
}

#[allow(deprecated)]
fn key_in_allowlist(allowlist: &[[u8; 32]], candidate: &[u8; 32]) -> bool {
    let mut matched = false;
    for allowed in allowlist {
        if ring::constant_time::verify_slices_are_equal(allowed, candidate).is_ok() {
            matched = true;
        }
    }
    matched
}

fn verify_controller_identity(
    allowlist: &[[u8; 32]],
    controller_pubkey_b64: &str,
    identity_pub: Option<&str>,
    auth_ts_secs: Option<u64>,
    auth_sig_b64: Option<&str>,
) -> Result<(), String> {
    if allowlist.is_empty() {
        return Ok(());
    }
    let pub_str = identity_pub
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "controller Ed25519 identity key is required".to_string())?;
    let ts_secs =
        auth_ts_secs.ok_or_else(|| "controller auth timestamp (auth_ts_secs) is required".to_string())?;
    let sig_b64 = auth_sig_b64
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "controller Ed25519 signature (auth_sig_b64) is required".to_string())?;

    let now = now_unix_secs();
    if now.abs_diff(ts_secs) > AUTH_TS_SKEW_SECS {
        return Err("controller auth timestamp outside allowed ±120s window".to_string());
    }

    let parsed_key = parse_trust_key(pub_str)?;
    if !key_in_allowlist(allowlist, &parsed_key) {
        return Err("controller Ed25519 key is not in relay allowlist".to_string());
    }

    let transcript = build_relay_create_transcript(controller_pubkey_b64, ts_secs);
    verify_ed25519_signature(&parsed_key, &transcript, sig_b64)
        .map_err(|e| format!("controller Ed25519 auth failed: {e}"))
}

fn ws_config(max_frame_bytes: usize) -> WebSocketConfig {
    WebSocketConfig::default()
        .write_buffer_size(0)
        .max_message_size(Some(max_frame_bytes))
        .max_frame_size(Some(max_frame_bytes))
}

async fn send_relay_msg(
    ws: &mut WebSocketStream<RelayStream>,
    msg: &RelayMessage,
) -> Result<(), String> {
    let json = serde_json::to_string(msg).map_err(|e| format!("serialize RelayMessage: {e}"))?;
    ws.send(Message::text(json))
        .await
        .map_err(|e| format!("ws send failed: {e}"))
}

async fn send_error_and_close(
    ws: &mut WebSocketStream<RelayStream>,
    code: &str,
    message: impl Into<String>,
) {
    let _ = send_relay_msg(
        ws,
        &RelayMessage::RelayError {
            code: code.to_string(),
            message: message.into(),
        },
    )
    .await;
    let _ = ws.close(None).await;
}

/// Start the stateless blind WebSocket relay server on `cfg.bind`.
/// Returns the bound [`SocketAddr`] and accept-loop handle.
pub async fn start_relay(cfg: RelayConfig) -> Result<(SocketAddr, JoinHandle<()>), String> {
    let tls_acceptor = build_tls_acceptor(&cfg)?;
    let listener = TcpListener::bind(&cfg.bind)
        .await
        .map_err(|e| format!("failed to bind relay on {}: {e}", cfg.bind))?;
    let local_addr = listener
        .local_addr()
        .map_err(|e| format!("failed to read relay local_addr: {e}"))?;

    let cfg = Arc::new(cfg);
    let state = Arc::new(Mutex::new(RelayState::new()));

    // Background sweeper cleans up expired rooms and rate-limit buckets.
    let sweep_state = Arc::clone(&state);
    let sweep_ttl = cfg.room_join_ttl;
    let sweeper = tokio::spawn(async move {
        let mut tick = time::interval(Duration::from_secs(30));
        loop {
            tick.tick().await;
            let mut guard = sweep_state.lock().await;
            guard.sweep(Instant::now(), sweep_ttl);
        }
    });

    let handle = tokio::spawn(async move {
        loop {
            match listener.accept().await {
                Ok((stream, peer_addr)) => {
                    // Eliminate 40ms Nagle delayed-ACK latency on every accepted socket.
                    let _ = stream.set_nodelay(true);
                    let cfg = Arc::clone(&cfg);
                    let state = Arc::clone(&state);
                    let tls_acceptor = tls_acceptor.clone();
                    tokio::spawn(async move {
                        let relay_stream = match tls_acceptor {
                            Some(acceptor) => {
                                match time::timeout(HANDSHAKE_TIMEOUT, acceptor.accept(stream))
                                    .await
                                {
                                    Ok(Ok(tls_stream)) => RelayStream::Tls(Box::new(tls_stream)),
                                    _ => return,
                                }
                            }
                            None => RelayStream::Plain(stream),
                        };
                        handle_connection(relay_stream, peer_addr, cfg, state).await;
                    });
                }
                Err(_) => {
                    time::sleep(Duration::from_millis(25)).await;
                }
            }
        }
    });

    let combined = tokio::spawn(async move {
        tokio::select! {
            _ = handle => {},
            _ = sweeper => {},
        }
    });

    Ok((local_addr, combined))
}

async fn handle_connection(
    stream: RelayStream,
    peer_addr: SocketAddr,
    cfg: Arc<RelayConfig>,
    state: Arc<Mutex<RelayState>>,
) {
    // Allow +4 bytes on the WS parser ceiling so multi-probe mux frames carrying a full
    // `max_frame_bytes` ciphertext are accepted; single-probe mode still enforces `max_frame_bytes`.
    let accept_ceiling = cfg.max_frame_bytes.saturating_add(MUX_HEADER_LEN);
    let Ok(mut ws) = accept_async_with_config(stream, Some(ws_config(accept_ceiling))).await else {
        return;
    };

    // Wait for initial pairing control frame (`CreateRoom` or `JoinRoom`).
    let first_msg = match time::timeout(HANDSHAKE_TIMEOUT, ws.next()).await {
        Ok(Some(Ok(Message::Text(txt)))) => match serde_json::from_str::<RelayMessage>(&txt) {
            Ok(m) => m,
            Err(e) => {
                send_error_and_close(&mut ws, "bad_request", format!("invalid JSON: {e}")).await;
                return;
            }
        },
        Ok(Some(Ok(Message::Ping(p)))) => {
            let _ = ws.send(Message::Pong(p)).await;
            send_error_and_close(&mut ws, "bad_request", "expected create_room or join_room").await;
            return;
        }
        _ => {
            let _ = ws.close(None).await;
            return;
        }
    };

    match first_msg {
        RelayMessage::CreateRoom {
            auth_token,
            ttl_secs,
            controller_pubkey_b64,
            allow_multi_probe,
            max_peers,
            controller_identity_pub,
            auth_ts_secs,
            auth_sig_b64,
        } => {
            handle_create_room(
                ws,
                peer_addr.ip(),
                CreateRoomRequest {
                    auth_token,
                    ttl_secs,
                    controller_pubkey_b64,
                    allow_multi_probe,
                    max_peers,
                    controller_identity_pub,
                    auth_ts_secs,
                    auth_sig_b64,
                },
                cfg,
                state,
            )
            .await;
        }
        RelayMessage::JoinRoom {
            code,
            probe_pubkey_b64,
        } => {
            handle_join_room(ws, peer_addr.ip(), code, probe_pubkey_b64, cfg, state).await;
        }
        _ => {
            send_error_and_close(
                &mut ws,
                "bad_request",
                "first message must be create_room or join_room",
            )
            .await;
        }
    }
}

struct CreateRoomRequest {
    auth_token: Option<String>,
    ttl_secs: u64,
    controller_pubkey_b64: String,
    allow_multi_probe: bool,
    max_peers: Option<u32>,
    controller_identity_pub: Option<String>,
    auth_ts_secs: Option<u64>,
    auth_sig_b64: Option<String>,
}

async fn handle_create_room(
    mut ws: WebSocketStream<RelayStream>,
    peer_ip: IpAddr,
    req: CreateRoomRequest,
    cfg: Arc<RelayConfig>,
    state: Arc<Mutex<RelayState>>,
) {
    if !verify_auth_token(cfg.auth_token.as_deref(), req.auth_token.as_deref()) {
        send_error_and_close(&mut ws, "unauthorized", "invalid relay auth token").await;
        return;
    }

    if let Err(e) = validate_pubkey_b64(&req.controller_pubkey_b64) {
        send_error_and_close(&mut ws, "invalid_pubkey", e).await;
        return;
    }

    if let Err(e) = verify_controller_identity(
        &cfg.allow_controller_keys,
        &req.controller_pubkey_b64,
        req.controller_identity_pub.as_deref(),
        req.auth_ts_secs,
        req.auth_sig_b64.as_deref(),
    ) {
        send_error_and_close(&mut ws, "unauthorized", e).await;
        return;
    }

    let max_secs = cfg.max_session_ttl.as_secs().max(1);
    let requested_secs = if req.ttl_secs == 0 {
        max_secs
    } else {
        req.ttl_secs
    };
    let session_ttl = Duration::from_secs(requested_secs.min(max_secs));
    let now = Instant::now();

    if req.allow_multi_probe {
        let cfg_cap = cfg.max_peers_per_room.clamp(1, HARD_MAX_PEERS_PER_ROOM);
        let effective_max_peers = match req.max_peers {
            Some(m) if m > 0 => m.min(cfg_cap),
            _ => cfg_cap,
        };
        let (join_tx, join_rx) = mpsc::channel::<JoinedProbe>(32);
        let expires_at = now + session_ttl;

        let code = match allocate_and_register_room(
            &state,
            peer_ip,
            now,
            &cfg,
            PendingRoom {
                kind: RoomKind::Cluster { join_tx },
                expires_at,
                bad_attempts: 0,
            },
        )
        .await
        {
            Ok(c) => c,
            Err((err_code, msg)) => {
                send_error_and_close(&mut ws, err_code, msg).await;
                return;
            }
        };

        if send_relay_msg(
            &mut ws,
            &RelayMessage::RoomCreated {
                code: code.clone(),
                expires_in_secs: session_ttl.as_secs(),
            },
        )
        .await
        .is_err()
        {
            let mut guard = state.lock().await;
            guard.rooms.remove(&code);
            return;
        }

        bridge_cluster_room(
            code,
            ws,
            join_rx,
            effective_max_peers,
            session_ttl,
            cfg.max_frame_bytes,
            state,
        )
        .await;
        return;
    }

    // Classic 1-to-1 single-probe room (100% backward compatible, zero framing overhead).
    let (join_tx, mut join_rx) = oneshot::channel::<JoinedProbe>();
    let expires_at = now + cfg.room_join_ttl;

    let code = match allocate_and_register_room(
        &state,
        peer_ip,
        now,
        &cfg,
        PendingRoom {
            kind: RoomKind::Single { join_tx },
            expires_at,
            bad_attempts: 0,
        },
    )
    .await
    {
        Ok(c) => c,
        Err((err_code, msg)) => {
            send_error_and_close(&mut ws, err_code, msg).await;
            return;
        }
    };

    if send_relay_msg(
        &mut ws,
        &RelayMessage::RoomCreated {
            code: code.clone(),
            expires_in_secs: cfg.room_join_ttl.as_secs(),
        },
    )
    .await
    .is_err()
    {
        let mut guard = state.lock().await;
        guard.rooms.remove(&code);
        return;
    }

    let join_deadline = time::sleep(cfg.room_join_ttl);
    tokio::pin!(join_deadline);

    let joined = loop {
        tokio::select! {
            res = &mut join_rx => {
                match res {
                    Ok(joined) => break joined,
                    Err(_) => {
                        send_error_and_close(&mut ws, "room_destroyed", "room closed after invalid attempts").await;
                        return;
                    }
                }
            }
            _ = &mut join_deadline => {
                let mut guard = state.lock().await;
                guard.rooms.remove(&code);
                drop(guard);
                send_error_and_close(&mut ws, "room_expired", "pairing window expired").await;
                return;
            }
            msg = ws.next() => {
                match msg {
                    Some(Ok(Message::Ping(p))) => {
                        if ws.send(Message::Pong(p)).await.is_err() {
                            let mut guard = state.lock().await;
                            guard.rooms.remove(&code);
                            return;
                        }
                    }
                    Some(Ok(Message::Text(txt))) => {
                        if let Ok(RelayMessage::Ping { ts_ms }) = serde_json::from_str::<RelayMessage>(&txt) {
                            let _ = send_relay_msg(&mut ws, &RelayMessage::Pong { ts_ms }).await;
                        } else if let Ok(RelayMessage::Close { .. }) = serde_json::from_str::<RelayMessage>(&txt) {
                            let mut guard = state.lock().await;
                            guard.rooms.remove(&code);
                            let _ = ws.close(None).await;
                            return;
                        }
                    }
                    Some(Ok(Message::Pong(_))) => {}
                    _ => {
                        let mut guard = state.lock().await;
                        guard.rooms.remove(&code);
                        return;
                    }
                }
            }
        }
    };

    let JoinedProbe {
        probe_pubkey_b64,
        mut probe_ws,
    } = joined;

    // Notify both sides of peer's ephemeral X25519 public key before entering blind binary relay.
    let ctrl_joined = RelayMessage::PeerJoined {
        peer_pubkey_b64: probe_pubkey_b64,
        peer_id: None,
    };
    let probe_joined = RelayMessage::PeerJoined {
        peer_pubkey_b64: req.controller_pubkey_b64,
        peer_id: None,
    };
    let (r1, r2) = tokio::join!(
        send_relay_msg(&mut ws, &ctrl_joined),
        send_relay_msg(&mut probe_ws, &probe_joined),
    );
    if r1.is_err() || r2.is_err() {
        let _ = ws.close(None).await;
        let _ = probe_ws.close(None).await;
        return;
    }

    bridge_blind_duplex(ws, probe_ws, session_ttl, cfg.max_frame_bytes).await;
}

async fn allocate_and_register_room(
    state: &Arc<Mutex<RelayState>>,
    peer_ip: IpAddr,
    now: Instant,
    cfg: &RelayConfig,
    room: PendingRoom,
) -> Result<String, (&'static str, &'static str)> {
    let mut guard = state.lock().await;
    guard.sweep(now, cfg.room_join_ttl);
    if !guard.record_room_creation(peer_ip, cfg.max_rooms_per_ip_per_min, now) {
        return Err((
            "rate_limited",
            "too many rooms created from this IP; retry shortly",
        ));
    }

    let mut candidate = None;
    for _ in 0..16 {
        let generated = if cfg.use_v2_pairing_code {
            generate_pairing_code_v2()
        } else {
            generate_pairing_code()
        };
        if let Ok(c) = generated {
            if !guard.rooms.contains_key(&c) {
                candidate = Some(c);
                break;
            }
        }
    }
    let Some(code) = candidate else {
        return Err(("internal_error", "failed to allocate pairing code"));
    };

    guard.rooms.insert(code.clone(), room);
    Ok(code)
}

async fn handle_join_room(
    mut ws: WebSocketStream<RelayStream>,
    peer_ip: IpAddr,
    raw_code: String,
    probe_pubkey_b64: String,
    cfg: Arc<RelayConfig>,
    state: Arc<Mutex<RelayState>>,
) {
    let now = Instant::now();
    {
        let mut guard = state.lock().await;
        guard.sweep(now, cfg.room_join_ttl);
        if guard.is_global_join_circuit_open(cfg.max_global_bad_joins_per_min, now) {
            drop(guard);
            send_error_and_close(
                &mut ws,
                "rate_limited",
                "global join circuit breaker active; try again later",
            )
            .await;
            return;
        }
        if guard.is_join_locked_out(peer_ip, now, cfg.room_join_ttl) {
            drop(guard);
            send_error_and_close(
                &mut ws,
                "too_many_attempts",
                "too many failed pairing attempts; try again later",
            )
            .await;
            return;
        }
    }

    let code = match normalize_pairing_code(&raw_code) {
        Ok(c) => c,
        Err(e) => {
            let mut guard = state.lock().await;
            guard.record_failed_join(peer_ip, now, cfg.room_join_ttl);
            drop(guard);
            send_error_and_close(&mut ws, "invalid_code", e).await;
            return;
        }
    };

    if let Err(e) = validate_pubkey_b64(&probe_pubkey_b64) {
        let mut guard = state.lock().await;
        guard.record_failed_join(peer_ip, now, cfg.room_join_ttl);
        if let Some(room) = guard.rooms.get_mut(&code) {
            room.bad_attempts += 1;
            if room.bad_attempts >= MAX_BAD_JOIN_GUESSES {
                guard.rooms.remove(&code);
            }
        }
        drop(guard);
        send_error_and_close(&mut ws, "invalid_pubkey", e).await;
        return;
    }

    enum JoinTarget {
        Single(oneshot::Sender<JoinedProbe>),
        Cluster(mpsc::Sender<JoinedProbe>),
    }

    let target = {
        let mut guard = state.lock().await;
        let expired = guard.rooms.get(&code).is_some_and(|r| r.expires_at <= now);
        if expired {
            guard.rooms.remove(&code);
        }
        let is_cluster = matches!(
            guard.rooms.get(&code),
            Some(PendingRoom {
                kind: RoomKind::Cluster { .. },
                ..
            })
        );
        if is_cluster {
            match guard.rooms.get(&code) {
                Some(PendingRoom {
                    kind: RoomKind::Cluster { join_tx },
                    ..
                }) => Some(JoinTarget::Cluster(join_tx.clone())),
                _ => None,
            }
        } else {
            match guard.rooms.remove(&code) {
                Some(PendingRoom {
                    kind: RoomKind::Single { join_tx },
                    ..
                }) => Some(JoinTarget::Single(join_tx)),
                _ => {
                    guard.record_failed_join(peer_ip, now, cfg.room_join_ttl);
                    None
                }
            }
        }
    };

    let Some(target) = target else {
        send_error_and_close(&mut ws, "room_not_found", "pairing code invalid or expired").await;
        return;
    };

    let joined = JoinedProbe {
        probe_pubkey_b64,
        probe_ws: ws,
    };

    match target {
        JoinTarget::Single(tx) => {
            let _ = tx.send(joined);
        }
        JoinTarget::Cluster(tx) => {
            if let Err(mpsc::error::SendError(mut returned)) = tx.send(joined).await {
                send_error_and_close(
                    &mut returned.probe_ws,
                    "room_not_found",
                    "cluster room closed",
                )
                .await;
            }
        }
    }
}

struct PendingPeerAccept {
    probe_ws: WebSocketStream<RelayStream>,
    deadline: Instant,
}

struct ActiveClusterPeer {
    out_tx: mpsc::Sender<Message>,
    shutdown_tx: Option<oneshot::Sender<()>>,
}

/// Full-duplex blind multiplexed relay bridge for a multi-probe cluster room.
///
/// Keeps `code` registered in `state.rooms` until `session_ttl` expires or the Controller
/// disconnects, allowing up to `max_peers` probes to join concurrently with independent
/// per-peer E2EE channels. Binary frames between Relay and Controller carry a 4-byte
/// big-endian `peer_id` prefix (`[u32 peer_id][ciphertext]`); Relay never inspects ciphertext.
async fn bridge_cluster_room(
    code: String,
    ctrl_ws: WebSocketStream<RelayStream>,
    mut join_rx: mpsc::Receiver<JoinedProbe>,
    max_peers: u32,
    session_ttl: Duration,
    max_frame_bytes: usize,
    state: Arc<Mutex<RelayState>>,
) {
    let (mut c_tx, mut c_rx) = ctrl_ws.split();
    let (c_out_tx, mut c_out_rx) = mpsc::channel::<Message>(256);

    let c_writer = tokio::spawn(async move {
        let mut ping = time::interval(PING_INTERVAL);
        ping.tick().await;
        loop {
            tokio::select! {
                maybe_msg = c_out_rx.recv() => {
                    match maybe_msg {
                        Some(msg) => {
                            if c_tx.send(msg).await.is_err() {
                                break;
                            }
                        }
                        None => break,
                    }
                }
                _ = ping.tick() => {
                    if c_tx.send(Message::Ping(Default::default())).await.is_err() {
                        break;
                    }
                }
            }
        }
        let _ = c_tx.close().await;
    });

    let (peer_left_tx, mut peer_left_rx) = mpsc::channel::<(u32, String)>(64);
    let mut next_peer_id: u32 = 1;
    let mut pending_accepts: HashMap<u32, PendingPeerAccept> = HashMap::new();
    let mut active_peers: HashMap<u32, ActiveClusterPeer> = HashMap::new();

    let ttl_sleep = time::sleep(session_ttl);
    tokio::pin!(ttl_sleep);
    let mut accept_sweep = time::interval(Duration::from_secs(1));
    accept_sweep.tick().await;

    let ctrl_max_mux_bytes = max_frame_bytes.saturating_add(MUX_HEADER_LEN);

    loop {
        tokio::select! {
            _ = &mut ttl_sleep => {
                break;
            }
            _ = accept_sweep.tick() => {
                let now = Instant::now();
                let expired_ids: Vec<u32> = pending_accepts
                    .iter()
                    .filter(|(_, p)| p.deadline <= now)
                    .map(|(&id, _)| id)
                    .collect();
                for peer_id in expired_ids {
                    if let Some(mut pending) = pending_accepts.remove(&peer_id) {
                        tokio::spawn(async move {
                            send_error_and_close(
                                &mut pending.probe_ws,
                                "handshake_timeout",
                                "controller did not accept peer in time",
                            )
                            .await;
                        });
                        if let Ok(txt) = serde_json::to_string(&RelayMessage::PeerLeft {
                            peer_id,
                            reason: "handshake_timeout".to_string(),
                        }) {
                            let _ = c_out_tx.send(Message::text(txt)).await;
                        }
                    }
                }
            }
            maybe_join = join_rx.recv() => {
                let Some(mut joined) = maybe_join else {
                    break;
                };
                if active_peers.len() + pending_accepts.len() >= max_peers as usize {
                    tokio::spawn(async move {
                        send_error_and_close(
                            &mut joined.probe_ws,
                            "room_full",
                            "cluster room reached max peers limit",
                        )
                        .await;
                    });
                    continue;
                }
                let peer_id = next_peer_id;
                next_peer_id = next_peer_id.wrapping_add(1).max(1);
                pending_accepts.insert(
                    peer_id,
                    PendingPeerAccept {
                        probe_ws: joined.probe_ws,
                        deadline: Instant::now() + HANDSHAKE_TIMEOUT,
                    },
                );
                let joining_msg = RelayMessage::PeerJoining {
                    peer_id,
                    probe_pubkey_b64: joined.probe_pubkey_b64,
                };
                if let Ok(txt) = serde_json::to_string(&joining_msg) {
                    if c_out_tx.send(Message::text(txt)).await.is_err() {
                        break;
                    }
                }
            }
            maybe_left = peer_left_rx.recv() => {
                if let Some((peer_id, reason)) = maybe_left {
                    if active_peers.remove(&peer_id).is_some() {
                        if let Ok(txt) = serde_json::to_string(&RelayMessage::PeerLeft {
                            peer_id,
                            reason,
                        }) {
                            let _ = c_out_tx.send(Message::text(txt)).await;
                        }
                    }
                }
            }
            maybe_ctrl = c_rx.next() => {
                let Some(Ok(msg)) = maybe_ctrl else {
                    break;
                };
                match msg {
                    Message::Binary(data) => {
                        if data.len() > ctrl_max_mux_bytes {
                            break;
                        }
                        if let Ok((peer_id, ciphertext)) = decode_mux_frame(&data) {
                            if let Some(peer) = active_peers.get(&peer_id) {
                                let _ = peer.out_tx.send(Message::binary(ciphertext.to_vec())).await;
                            }
                        }
                    }
                    Message::Text(txt) => {
                        let Ok(relay_msg) = serde_json::from_str::<RelayMessage>(&txt) else {
                            continue;
                        };
                        match relay_msg {
                            RelayMessage::PeerAccept {
                                peer_id,
                                controller_pubkey_b64,
                            } => {
                                let Some(mut pending) = pending_accepts.remove(&peer_id) else {
                                    continue;
                                };
                                if let Err(e) = validate_pubkey_b64(&controller_pubkey_b64) {
                                    tokio::spawn(async move {
                                        send_error_and_close(&mut pending.probe_ws, "invalid_pubkey", e).await;
                                    });
                                    if let Ok(left_txt) = serde_json::to_string(&RelayMessage::PeerLeft {
                                        peer_id,
                                        reason: "invalid_controller_pubkey".to_string(),
                                    }) {
                                        let _ = c_out_tx.send(Message::text(left_txt)).await;
                                    }
                                    continue;
                                }

                                let (p_out_tx, p_out_rx) = mpsc::channel::<Message>(128);
                                let (shut_tx, shut_rx) = oneshot::channel::<()>();
                                active_peers.insert(
                                    peer_id,
                                    ActiveClusterPeer {
                                        out_tx: p_out_tx,
                                        shutdown_tx: Some(shut_tx),
                                    },
                                );

                                tokio::spawn(run_cluster_probe_pump(
                                    peer_id,
                                    pending.probe_ws,
                                    controller_pubkey_b64,
                                    p_out_rx,
                                    shut_rx,
                                    c_out_tx.clone(),
                                    peer_left_tx.clone(),
                                    max_frame_bytes,
                                ));
                            }
                            RelayMessage::KickPeer { peer_id } => {
                                kick_cluster_peer(
                                    peer_id,
                                    &mut active_peers,
                                    &mut pending_accepts,
                                    &c_out_tx,
                                )
                                .await;
                            }
                            RelayMessage::Close { reason } => {
                                if let Some(id_str) = reason.strip_prefix("kick:") {
                                    if let Ok(peer_id) = id_str.trim().parse::<u32>() {
                                        kick_cluster_peer(
                                            peer_id,
                                            &mut active_peers,
                                            &mut pending_accepts,
                                            &c_out_tx,
                                        )
                                        .await;
                                        continue;
                                    }
                                }
                                break;
                            }
                            RelayMessage::Ping { ts_ms } => {
                                if let Ok(pong) = serde_json::to_string(&RelayMessage::Pong { ts_ms }) {
                                    if c_out_tx.send(Message::text(pong)).await.is_err() {
                                        break;
                                    }
                                }
                            }
                            _ => {}
                        }
                    }
                    Message::Ping(payload) => {
                        if c_out_tx.send(Message::Pong(payload)).await.is_err() {
                            break;
                        }
                    }
                    Message::Pong(_) | Message::Frame(_) => {}
                    Message::Close(_) => break,
                }
            }
        }
    }

    // Remove room from registry immediately and cleanly close every connected/pending probe.
    {
        let mut guard = state.lock().await;
        guard.rooms.remove(&code);
    }
    for (_, mut peer) in active_peers.drain() {
        if let Some(tx) = peer.shutdown_tx.take() {
            let _ = tx.send(());
        }
    }
    for (_, mut pending) in pending_accepts.drain() {
        tokio::spawn(async move {
            let _ = pending.probe_ws.close(None).await;
        });
    }
    drop(c_out_tx);
    let _ = time::timeout(Duration::from_secs(2), c_writer).await;
}

async fn kick_cluster_peer(
    peer_id: u32,
    active_peers: &mut HashMap<u32, ActiveClusterPeer>,
    pending_accepts: &mut HashMap<u32, PendingPeerAccept>,
    c_out_tx: &mpsc::Sender<Message>,
) {
    let mut kicked = false;
    if let Some(mut peer) = active_peers.remove(&peer_id) {
        if let Some(tx) = peer.shutdown_tx.take() {
            let _ = tx.send(());
        }
        kicked = true;
    }
    if let Some(mut pending) = pending_accepts.remove(&peer_id) {
        tokio::spawn(async move {
            send_error_and_close(&mut pending.probe_ws, "kicked", "kicked by controller").await;
        });
        kicked = true;
    }
    if kicked {
        if let Ok(txt) = serde_json::to_string(&RelayMessage::PeerLeft {
            peer_id,
            reason: "kicked_by_controller".to_string(),
        }) {
            let _ = c_out_tx.send(Message::text(txt)).await;
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn run_cluster_probe_pump(
    peer_id: u32,
    mut probe_ws: WebSocketStream<RelayStream>,
    controller_pubkey_b64: String,
    mut p_out_rx: mpsc::Receiver<Message>,
    mut shutdown_rx: oneshot::Receiver<()>,
    c_out_tx: mpsc::Sender<Message>,
    peer_left_tx: mpsc::Sender<(u32, String)>,
    max_frame_bytes: usize,
) {
    let joined_msg = RelayMessage::PeerJoined {
        peer_pubkey_b64: controller_pubkey_b64,
        peer_id: Some(peer_id),
    };
    if send_relay_msg(&mut probe_ws, &joined_msg).await.is_err() {
        let _ = probe_ws.close(None).await;
        let _ = peer_left_tx
            .send((peer_id, "handshake_send_failed".to_string()))
            .await;
        return;
    }

    let (mut p_tx, mut p_rx) = probe_ws.split();
    let (p_pong_tx, mut p_pong_rx) = mpsc::channel::<Message>(16);

    let p_writer = async move {
        let mut ping = time::interval(PING_INTERVAL);
        ping.tick().await;
        loop {
            tokio::select! {
                maybe_msg = p_out_rx.recv() => {
                    match maybe_msg {
                        Some(msg) => {
                            if p_tx.send(msg).await.is_err() {
                                break;
                            }
                        }
                        None => break,
                    }
                }
                maybe_pong = p_pong_rx.recv() => {
                    match maybe_pong {
                        Some(msg) => {
                            if p_tx.send(msg).await.is_err() {
                                break;
                            }
                        }
                        None => break,
                    }
                }
                _ = ping.tick() => {
                    if p_tx.send(Message::Ping(Default::default())).await.is_err() {
                        break;
                    }
                }
            }
        }
        let _ = p_tx.close().await;
    };

    let p_reader = async {
        let mut reason = "probe_disconnected";
        while let Some(res) = p_rx.next().await {
            let Ok(msg) = res else {
                reason = "probe_read_error";
                break;
            };
            match msg {
                Message::Binary(data) => {
                    if data.len() > max_frame_bytes {
                        reason = "oversized_frame";
                        break;
                    }
                    let mux = encode_mux_frame(peer_id, &data);
                    if c_out_tx.send(Message::binary(mux)).await.is_err() {
                        reason = "controller_closed";
                        break;
                    }
                }
                Message::Ping(payload) => {
                    if p_pong_tx.send(Message::Pong(payload)).await.is_err() {
                        break;
                    }
                }
                Message::Pong(_) | Message::Frame(_) => {}
                Message::Close(_) => {
                    reason = "probe_closed";
                    break;
                }
                Message::Text(_) => {
                    reason = "unexpected_text_frame";
                    break;
                }
            }
        }
        reason
    };

    let reason = tokio::select! {
        r = p_reader => r.to_string(),
        _ = p_writer => "probe_write_failed".to_string(),
        _ = &mut shutdown_rx => "kicked_by_controller".to_string(),
    };

    let _ = peer_left_tx.send((peer_id, reason)).await;
}

/// Full-duplex blind binary frame bridge between Controller and Probe (1-to-1 room).
async fn bridge_blind_duplex(
    ctrl_ws: WebSocketStream<RelayStream>,
    probe_ws: WebSocketStream<RelayStream>,
    session_ttl: Duration,
    max_frame_bytes: usize,
) {
    let (mut c_tx, mut c_rx) = ctrl_ws.split();
    let (mut p_tx, mut p_rx) = probe_ws.split();

    let (c_out_tx, mut c_out_rx) = mpsc::channel::<Message>(64);
    let (p_out_tx, mut p_out_rx) = mpsc::channel::<Message>(64);
    let (writer_err_tx, mut writer_err_rx) = mpsc::channel::<()>(2);

    let c_err_tx = writer_err_tx.clone();
    let mut c_writer = tokio::spawn(async move {
        let mut ping = time::interval(PING_INTERVAL);
        ping.tick().await;
        loop {
            tokio::select! {
                maybe_msg = c_out_rx.recv() => {
                    match maybe_msg {
                        Some(msg) => {
                            if c_tx.send(msg).await.is_err() {
                                let _ = c_err_tx.try_send(());
                                break;
                            }
                        }
                        None => break,
                    }
                }
                _ = ping.tick() => {
                    if c_tx.send(Message::Ping(Default::default())).await.is_err() {
                        let _ = c_err_tx.try_send(());
                        break;
                    }
                }
            }
        }
        let _ = c_tx.close().await;
    });

    let p_err_tx = writer_err_tx;
    let mut p_writer = tokio::spawn(async move {
        let mut ping = time::interval(PING_INTERVAL);
        ping.tick().await;
        loop {
            tokio::select! {
                maybe_msg = p_out_rx.recv() => {
                    match maybe_msg {
                        Some(msg) => {
                            if p_tx.send(msg).await.is_err() {
                                let _ = p_err_tx.try_send(());
                                break;
                            }
                        }
                        None => break,
                    }
                }
                _ = ping.tick() => {
                    if p_tx.send(Message::Ping(Default::default())).await.is_err() {
                        let _ = p_err_tx.try_send(());
                        break;
                    }
                }
            }
        }
        let _ = p_tx.close().await;
    });

    {
        let c_to_p = async {
            while let Some(Ok(msg)) = c_rx.next().await {
                match msg {
                    Message::Binary(data) => {
                        if data.len() > max_frame_bytes {
                            break;
                        }
                        if p_out_tx.send(Message::Binary(data)).await.is_err() {
                            break;
                        }
                    }
                    Message::Ping(payload) => {
                        if c_out_tx.send(Message::Pong(payload)).await.is_err() {
                            break;
                        }
                    }
                    Message::Pong(_) => {}
                    Message::Close(_) | Message::Text(_) => break,
                    Message::Frame(_) => {}
                }
            }
        };

        let p_to_c = async {
            while let Some(Ok(msg)) = p_rx.next().await {
                match msg {
                    Message::Binary(data) => {
                        if data.len() > max_frame_bytes {
                            break;
                        }
                        if c_out_tx.send(Message::Binary(data)).await.is_err() {
                            break;
                        }
                    }
                    Message::Ping(payload) => {
                        if p_out_tx.send(Message::Pong(payload)).await.is_err() {
                            break;
                        }
                    }
                    Message::Pong(_) => {}
                    Message::Close(_) | Message::Text(_) => break,
                    Message::Frame(_) => {}
                }
            }
        };

        tokio::select! {
            _ = c_to_p => {}
            _ = p_to_c => {}
            _ = writer_err_rx.recv() => {}
            _ = time::sleep(session_ttl) => {}
        }
    }

    // Drop senders so both writers flush any final buffered frames (e.g. encrypted Goodbye)
    // and emit graceful WebSocket Close frames before returning.
    drop(c_out_tx);
    drop(p_out_tx);
    if time::timeout(Duration::from_millis(500), &mut c_writer)
        .await
        .is_err()
    {
        c_writer.abort();
    }
    if time::timeout(Duration::from_millis(500), &mut p_writer)
        .await
        .is_err()
    {
        p_writer.abort();
    }
}
