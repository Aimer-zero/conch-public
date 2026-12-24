//! Async Tokio Mosh SSP client with SRTT adaptive retransmission, sliding-window
//! replay protection, full-state resync handling, and automatic UDP socket roaming.

use crate::fragment::{Fragment, FragmentAssembler, Fragmenter, DEFAULT_MTU};
use crate::ocb3::Aes128Ocb3;
use crate::proto::{
    compress_zlib, decode_mosh_key, decompress_zlib, peek_packet_header, Direction,
    HostInstruction, HostMessage, Packet, TransportInstruction, UserInstruction, UserMessage,
    MAX_DECOMPRESSED_BYTES, MOSH_PROTOCOL_VERSION, TIMESTAMP_NONE,
};
use std::collections::VecDeque;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::{Duration, Instant};
use tokio::net::UdpSocket;
use tokio::sync::{mpsc, watch};

const SHUTDOWN_STATE: u64 = u64::MAX;
const SHUTDOWN_RETRIES: usize = 16;
const MIN_RTO_MS: f64 = 50.0;
const MAX_RTO_MS: f64 = 1500.0;
const ROAM_SILENCE_TIMEOUT: Duration = Duration::from_secs(10);
const MIN_ROAM_REBIND_COOLDOWN: Duration = Duration::from_secs(1);
const EVENT_CHANNEL_CAPACITY: usize = 256;
const CLEAR_SCREEN_PREFIX: &[u8] = b"\x1b[H\x1b[2J";

/// Configuration for [`connect`].
#[derive(Debug, Clone)]
pub struct MoshConfig {
    pub remote_addr: SocketAddr,
    pub key_base64: String,
    pub cols: u16,
    pub rows: u16,
    pub heartbeat_interval: Duration,
    pub handshake_timeout: Duration,
}

impl MoshConfig {
    /// Construct a configuration with standard defaults (3s heartbeat, 10s handshake timeout).
    pub fn new(
        remote_addr: SocketAddr,
        key_base64: impl Into<String>,
        cols: u16,
        rows: u16,
    ) -> Self {
        Self {
            remote_addr,
            key_base64: key_base64.into(),
            cols,
            rows,
            heartbeat_interval: Duration::from_secs(3),
            handshake_timeout: Duration::from_secs(10),
        }
    }
}

/// Events emitted by an active Mosh SSP client session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MoshEvent {
    Output(Vec<u8>),
    EchoAck(u64),
    Resized { cols: u16, rows: u16 },
    Roamed { local_addr: String },
    Closed(String),
}

enum ClientCommand {
    Input(Vec<u8>),
    Resize { cols: u16, rows: u16 },
    Rebind,
}

/// Control handle for an active Mosh SSP client session.
#[derive(Clone, Debug)]
pub struct MoshHandle {
    cmd_tx: mpsc::UnboundedSender<ClientCommand>,
    close_tx: watch::Sender<bool>,
}

impl MoshHandle {
    fn enqueue(&self, command: ClientCommand) -> Result<(), String> {
        let closing = self.close_tx.borrow();
        if *closing || self.cmd_tx.send(command).is_err() {
            return Err("mosh session is closed".into());
        }
        Ok(())
    }

    /// Enqueue raw terminal input bytes to transmit to `mosh-server`.
    pub fn send_input(&self, bytes: Vec<u8>) -> Result<(), String> {
        self.enqueue(ClientCommand::Input(bytes))
    }

    /// Notify `mosh-server` of a terminal size change.
    pub fn resize(&self, cols: u16, rows: u16) -> Result<(), String> {
        self.enqueue(ClientCommand::Resize { cols, rows })
    }

    /// Proactively rebind the local UDP socket (network roam) while preserving session state.
    pub fn rebind(&self) -> Result<(), String> {
        self.enqueue(ClientCommand::Rebind)
    }

    /// Gracefully terminate the Mosh session.
    pub fn close(&self) {
        self.close_tx.send_replace(true);
    }
}

/// 64-packet sliding-window replay detector for authenticated `TO_CLIENT` sequence numbers.
#[derive(Debug, Default, Clone)]
pub struct ReplayWindow {
    initialized: bool,
    max_seq: u64,
    bitmap: u64,
}

impl ReplayWindow {
    /// Non-mutating check used before AEAD verification to reject obvious duplicates/stale packets.
    pub fn would_accept(&self, seq: u64) -> bool {
        if !self.initialized || seq > self.max_seq {
            return true;
        }
        let diff = self.max_seq - seq;
        if diff >= 64 {
            return false;
        }
        (self.bitmap & (1u64 << diff)) == 0
    }

    /// Record an authenticated packet's sequence number; returns `false` if replayed or too old.
    pub fn accept(&mut self, seq: u64) -> bool {
        if !self.initialized {
            self.initialized = true;
            self.max_seq = seq;
            self.bitmap = 1u64;
            return true;
        }
        if seq > self.max_seq {
            let diff = seq - self.max_seq;
            if diff >= 64 {
                self.bitmap = 1u64;
            } else {
                self.bitmap = (self.bitmap << diff) | 1u64;
            }
            self.max_seq = seq;
            return true;
        }
        let diff = self.max_seq - seq;
        if diff >= 64 {
            return false;
        }
        let mask = 1u64 << diff;
        if (self.bitmap & mask) != 0 {
            return false;
        }
        self.bitmap |= mask;
        true
    }
}

struct SessionState {
    remote_addr: SocketAddr,
    cipher: Aes128Ocb3,
    socket: UdpSocket,
    fragmenter: Fragmenter,
    assembler: FragmentAssembler,
    replay: ReplayWindow,

    start_instant: Instant,
    next_send_seq: u64,

    // Client-to-server state stream (numbered 0, 1, 2, ...).
    current_client_state: u64,
    server_acked_client_state: u64,
    client_history: VecDeque<(u64, UserInstruction)>,

    // Server-to-client state stream.
    last_applied_host_state: u64,

    // RTT & timestamp tracking.
    last_recv_ts: Option<(u16, Instant)>,
    last_server_recv: Instant,
    last_roam_at: Option<Instant>,
    srtt_ms: f64,
    rttvar_ms: f64,
    rtt_initialized: bool,

    // Timers.
    heartbeat_interval: Duration,
    retransmit_attempts: u32,
    next_retransmit_at: Option<Instant>,
    next_heartbeat_at: Instant,
    last_nack_at: Option<Instant>,
}

impl SessionState {
    async fn new(cfg: &MoshConfig) -> Result<Self, String> {
        let key = decode_mosh_key(&cfg.key_base64).map_err(|e| e.to_string())?;
        let cipher = Aes128Ocb3::new(&key);
        let socket = bind_matching_udp(cfg.remote_addr).await?;

        let now = Instant::now();
        let mut client_history = VecDeque::new();
        client_history.push_back((
            1,
            UserInstruction::Resize {
                width: i32::from(cfg.cols.max(1)),
                height: i32::from(cfg.rows.max(1)),
            },
        ));

        Ok(Self {
            remote_addr: cfg.remote_addr,
            cipher,
            socket,
            fragmenter: Fragmenter::new(DEFAULT_MTU),
            assembler: FragmentAssembler::default(),
            replay: ReplayWindow::default(),
            start_instant: now,
            next_send_seq: 1,
            current_client_state: 1,
            server_acked_client_state: 0,
            client_history,
            last_applied_host_state: 0,
            last_recv_ts: None,
            last_server_recv: now,
            last_roam_at: None,
            srtt_ms: 100.0,
            rttvar_ms: 50.0,
            rtt_initialized: false,
            heartbeat_interval: cfg.heartbeat_interval.max(Duration::from_millis(50)),
            retransmit_attempts: 0,
            next_retransmit_at: None,
            next_heartbeat_at: now + cfg.heartbeat_interval.max(Duration::from_millis(50)),
            last_nack_at: None,
        })
    }

    fn timestamp16(&self, now: Instant) -> u16 {
        let ms = (now.duration_since(self.start_instant).as_millis() % 65536) as u16;
        if ms == TIMESTAMP_NONE {
            0xFFFE
        } else {
            ms
        }
    }

    fn timestamp_reply(&self, now: Instant) -> u16 {
        match self.last_recv_ts {
            Some((peer_ts, recv_at)) => {
                let dwell_ms = now.duration_since(recv_at).as_millis();
                if dwell_ms < 60_000 {
                    let echoed = peer_ts.wrapping_add(dwell_ms as u16);
                    if echoed == TIMESTAMP_NONE {
                        0xFFFE
                    } else {
                        echoed
                    }
                } else {
                    TIMESTAMP_NONE
                }
            }
            None => TIMESTAMP_NONE,
        }
    }

    fn update_srtt(&mut self, rtt_ms: u16) {
        let sample = f64::from(rtt_ms).max(1.0);
        if !self.rtt_initialized {
            self.srtt_ms = sample;
            self.rttvar_ms = sample / 2.0;
            self.rtt_initialized = true;
        } else {
            let err = (self.srtt_ms - sample).abs();
            self.rttvar_ms = 0.75 * self.rttvar_ms + 0.25 * err;
            self.srtt_ms = 0.875 * self.srtt_ms + 0.125 * sample;
        }
    }

    fn current_rto(&self) -> Duration {
        let base = self.srtt_ms + 4.0 * self.rttvar_ms;
        let backoff = 1.5_f64.powi(self.retransmit_attempts.min(6) as i32);
        let ms = (base * backoff).clamp(MIN_RTO_MS, MAX_RTO_MS);
        Duration::from_millis(ms.round() as u64)
    }

    fn has_unacked_input(&self) -> bool {
        self.current_client_state > self.server_acked_client_state
    }

    fn push_user_instruction(&mut self, inst: UserInstruction) {
        self.current_client_state += 1;
        self.client_history
            .push_back((self.current_client_state, inst));
        self.retransmit_attempts = 0;
    }

    fn apply_command(&mut self, cmd: ClientCommand) {
        match cmd {
            ClientCommand::Input(bytes) if !bytes.is_empty() => {
                self.push_user_instruction(UserInstruction::Keystroke(bytes))
            }
            ClientCommand::Resize { cols, rows } => {
                self.push_user_instruction(UserInstruction::Resize {
                    width: i32::from(cols.max(1)),
                    height: i32::from(rows.max(1)),
                })
            }
            _ => {}
        }
    }

    async fn shutdown(&mut self, buf: &mut [u8]) -> &'static str {
        // SSP reserves the final state number for shutdown in either direction.
        if self.last_applied_host_state == SHUTDOWN_STATE {
            let _ = self.send_current_state(false).await;
            return "closed by server";
        }
        self.current_client_state = SHUTDOWN_STATE;
        for _ in 0..SHUTDOWN_RETRIES {
            let _ = self.send_current_state(false).await;
            let next = tokio::time::Instant::now()
                + self
                    .current_rto()
                    .clamp(Duration::from_millis(100), Duration::from_millis(600));
            while tokio::time::Instant::now() < next {
                let Ok(Ok((len, src))) =
                    tokio::time::timeout_at(next, self.socket.recv_from(buf)).await
                else {
                    break;
                };
                if src != self.remote_addr {
                    continue;
                }
                self.handle_datagram(&buf[..len]);
                if self.last_applied_host_state == SHUTDOWN_STATE {
                    let _ = self.send_current_state(false).await;
                    return "closed by server";
                }
                if self.server_acked_client_state == SHUTDOWN_STATE {
                    return "closed by client";
                }
            }
        }
        "shutdown acknowledgement timed out"
    }

    fn build_current_instruction(&self) -> TransportInstruction {
        let diff = if self.has_unacked_input() {
            let instructions: Vec<UserInstruction> = self
                .client_history
                .iter()
                .filter(|(num, _)| *num > self.server_acked_client_state)
                .map(|(_, inst)| inst.clone())
                .collect();
            UserMessage { instructions }.encode()
        } else {
            Vec::new()
        };

        TransportInstruction {
            protocol_version: Some(MOSH_PROTOCOL_VERSION),
            old_num: Some(self.server_acked_client_state),
            new_num: Some(self.current_client_state),
            ack_num: Some(self.last_applied_host_state),
            // Mosh SSP `throwaway_num` is in sender state space (oldest client state retained),
            // so `mosh-server` keeps `old_num` in its `received_states` table.
            throwaway_num: Some(self.server_acked_client_state),
            diff,
            chaff: Vec::new(),
        }
    }

    async fn rebind_socket(&mut self, now: Instant) -> Result<String, String> {
        let new_sock = bind_matching_udp(self.remote_addr).await?;
        let local_addr = new_sock
            .local_addr()
            .map(|a| a.to_string())
            .unwrap_or_else(|_| "unknown".to_string());
        self.socket = new_sock;
        self.last_roam_at = Some(now);
        Ok(local_addr)
    }

    async fn send_current_state(
        &mut self,
        allow_silence_roam: bool,
    ) -> Result<Option<MoshEvent>, String> {
        let now = Instant::now();
        let mut roamed_event = None;

        if allow_silence_roam
            && now.duration_since(self.last_server_recv) >= ROAM_SILENCE_TIMEOUT
            && self
                .last_roam_at
                .is_none_or(|t| now.duration_since(t) >= ROAM_SILENCE_TIMEOUT)
        {
            if let Ok(local_addr) = self.rebind_socket(now).await {
                roamed_event = Some(MoshEvent::Roamed { local_addr });
            }
        }

        let inst = self.build_current_instruction();
        let compressed = compress_zlib(&inst.encode()).map_err(|e| e.to_string())?;
        let fragments = self
            .fragmenter
            .make_fragments(&compressed)
            .map_err(|e| e.to_string())?;

        let ts = self.timestamp16(now);
        let ts_reply = self.timestamp_reply(now);

        for frag in fragments {
            let pkt = Packet {
                direction: Direction::ToServer,
                seq: self.next_send_seq,
                timestamp: ts,
                timestamp_reply: ts_reply,
                payload: frag.encode(),
            };
            self.next_send_seq = self.next_send_seq.wrapping_add(1).max(1);
            let wire = pkt.encode(&self.cipher);

            if let Err(err) = self.socket.send_to(&wire, self.remote_addr).await {
                if is_roamable_send_error(&err)
                    && self
                        .last_roam_at
                        .is_none_or(|t| now.duration_since(t) >= MIN_ROAM_REBIND_COOLDOWN)
                {
                    if let Ok(local_addr) = self.rebind_socket(now).await {
                        roamed_event = Some(MoshEvent::Roamed { local_addr });
                        let _ = self.socket.send_to(&wire, self.remote_addr).await;
                    }
                }
            }
        }

        self.next_heartbeat_at = now + self.heartbeat_interval;
        if self.has_unacked_input() {
            self.next_retransmit_at = Some(now + self.current_rto());
        } else {
            self.next_retransmit_at = None;
        }

        Ok(roamed_event)
    }

    /// Process a received raw UDP datagram from `remote_addr`.
    /// Returns `(valid_instruction_received, should_send_ack, events)`.
    fn handle_datagram(&mut self, datagram: &[u8]) -> (bool, bool, Vec<MoshEvent>) {
        let Ok((dir, seq)) = peek_packet_header(datagram) else {
            return (false, false, Vec::new());
        };
        if dir != Direction::ToClient || !self.replay.would_accept(seq) {
            return (false, false, Vec::new());
        }
        let Ok(pkt) = Packet::decode(&self.cipher, Some(Direction::ToClient), datagram) else {
            return (false, false, Vec::new());
        };
        if !self.replay.accept(pkt.seq) {
            return (false, false, Vec::new());
        }

        let now = Instant::now();
        self.last_server_recv = now;
        if pkt.timestamp != TIMESTAMP_NONE {
            self.last_recv_ts = Some((pkt.timestamp, now));
        }
        if pkt.timestamp_reply != TIMESTAMP_NONE {
            let cur_ts = self.timestamp16(now);
            let rtt_ms = cur_ts.wrapping_sub(pkt.timestamp_reply);
            if rtt_ms < 30_000 {
                self.update_srtt(rtt_ms);
            }
        }

        let Ok(frag) = Fragment::decode(&pkt.payload) else {
            return (false, false, Vec::new());
        };
        let Ok(Some(compressed)) = self.assembler.add_fragment(frag) else {
            return (false, false, Vec::new());
        };
        let Ok(raw_inst) = decompress_zlib(&compressed, MAX_DECOMPRESSED_BYTES) else {
            return (false, false, Vec::new());
        };
        let Ok(inst) = TransportInstruction::decode(&raw_inst) else {
            return (false, false, Vec::new());
        };
        if let Some(ver) = inst.protocol_version {
            if ver != MOSH_PROTOCOL_VERSION {
                return (false, false, Vec::new());
            }
        }

        // Advance server-acknowledged client state and prune acknowledged client history.
        if let Some(ack) = inst.ack_num {
            let clamped = ack.min(self.current_client_state);
            if clamped > self.server_acked_client_state {
                self.server_acked_client_state = clamped;
                self.retransmit_attempts = 0;
                while self
                    .client_history
                    .front()
                    .is_some_and(|(num, _)| *num <= self.server_acked_client_state)
                {
                    self.client_history.pop_front();
                }
                if !self.has_unacked_input() {
                    self.next_retransmit_at = None;
                }
            }
        }

        let old_num = inst.old_num.unwrap_or(0);
        let new_num = inst.new_num.unwrap_or(0);
        let mut events = Vec::new();
        let mut should_ack = false;

        let is_incremental =
            old_num == self.last_applied_host_state && new_num > self.last_applied_host_state;
        let is_full_resync = old_num == 0
            && new_num > self.last_applied_host_state
            && self.last_applied_host_state > 0;

        if is_incremental || is_full_resync {
            if !inst.diff.is_empty() {
                if let Ok(host_msg) = HostMessage::decode(&inst.diff) {
                    let mut prepend_clear = is_full_resync;
                    for h_inst in host_msg.instructions {
                        match h_inst {
                            HostInstruction::HostBytes(mut bytes) => {
                                if prepend_clear {
                                    let mut combined =
                                        Vec::with_capacity(CLEAR_SCREEN_PREFIX.len() + bytes.len());
                                    combined.extend_from_slice(CLEAR_SCREEN_PREFIX);
                                    combined.append(&mut bytes);
                                    events.push(MoshEvent::Output(combined));
                                    prepend_clear = false;
                                } else if !bytes.is_empty() {
                                    events.push(MoshEvent::Output(bytes));
                                }
                            }
                            HostInstruction::Resize { width, height } => {
                                if width > 0 && height > 0 {
                                    events.push(MoshEvent::Resized {
                                        cols: width.min(i32::from(u16::MAX)) as u16,
                                        rows: height.min(i32::from(u16::MAX)) as u16,
                                    });
                                }
                            }
                            HostInstruction::EchoAck(num) => {
                                events.push(MoshEvent::EchoAck(num));
                            }
                        }
                    }
                    if prepend_clear {
                        events.push(MoshEvent::Output(CLEAR_SCREEN_PREFIX.to_vec()));
                    }
                }
            }
            self.last_applied_host_state = new_num;
            should_ack = true;
        } else if new_num > self.last_applied_host_state {
            // Gap detected: inform server of our true `last_applied_host_state` so it can resync.
            if self
                .last_nack_at
                .is_none_or(|t| now.duration_since(t) >= Duration::from_millis(50))
            {
                self.last_nack_at = Some(now);
                should_ack = true;
            }
        }

        (true, should_ack, events)
    }

    fn next_timer_deadline(&self) -> Instant {
        match self.next_retransmit_at {
            Some(retx) if self.has_unacked_input() => retx.min(self.next_heartbeat_at),
            _ => self.next_heartbeat_at,
        }
    }
}

/// Connect to a `mosh-server` over UDP using the Mosh State Synchronization Protocol.
///
/// Performs the initial resize handshake within `cfg.handshake_timeout` and spawns an
/// asynchronous session task returning `(MoshHandle, mpsc::Receiver<MoshEvent>)`.
pub async fn connect(cfg: MoshConfig) -> Result<(MoshHandle, mpsc::Receiver<MoshEvent>), String> {
    let mut state = SessionState::new(&cfg).await?;
    let (event_tx, event_rx) = mpsc::channel(EVENT_CHANNEL_CAPACITY);
    let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();

    // Perform initial handshake: transmit initial resize until the first authenticated
    // server TransportInstruction arrives or `handshake_timeout` elapses.
    let deadline = Instant::now() + cfg.handshake_timeout;
    let mut recv_buf = vec![0u8; 65536];
    let _ = state.send_current_state(false).await?;

    let mut retry_delay = Duration::from_millis(100);
    loop {
        let now = Instant::now();
        if now >= deadline {
            return Err(format!(
                "Mosh handshake timed out after {:?} waiting for {}",
                cfg.handshake_timeout, cfg.remote_addr
            ));
        }
        let next_retry = (now + retry_delay).min(deadline);

        tokio::select! {
            recv = state.socket.recv_from(&mut recv_buf) => {
                if let Ok((len, src)) = recv {
                    if src == state.remote_addr {
                        let (valid, should_ack, events) = state.handle_datagram(&recv_buf[..len]);
                        for ev in events {
                            let _ = event_tx.try_send(ev);
                        }
                        if valid {
                            if should_ack {
                                let _ = state.send_current_state(false).await;
                            }
                            break;
                        }
                    }
                }
            }
            _ = tokio::time::sleep_until(tokio::time::Instant::from_std(next_retry)) => {
                if Instant::now() >= deadline {
                    return Err(format!(
                        "Mosh handshake timed out after {:?} waiting for {}",
                        cfg.handshake_timeout, cfg.remote_addr
                    ));
                }
                let _ = state.send_current_state(false).await;
                retry_delay = (retry_delay * 2).min(Duration::from_millis(500));
            }
        }
    }

    let (close_tx, close_rx) = watch::channel(false);
    tokio::spawn(run_session_loop(state, cmd_rx, event_tx, close_rx));
    Ok((MoshHandle { cmd_tx, close_tx }, event_rx))
}

async fn run_session_loop(
    mut state: SessionState,
    mut cmd_rx: mpsc::UnboundedReceiver<ClientCommand>,
    event_tx: mpsc::Sender<MoshEvent>,
    mut close_rx: watch::Receiver<bool>,
) {
    let mut buf = vec![0; 65536];
    tokio::select! {
        _ = run_connected(&mut state, &mut cmd_rx, &event_tx, &mut buf) => {}
        _ = close_rx.changed() => {}
        _ = event_tx.closed() => {}
    }
    cmd_rx.close();
    if state.last_applied_host_state != SHUTDOWN_STATE {
        while let Ok(cmd) = cmd_rx.try_recv() {
            state.apply_command(cmd);
        }
    }
    let reason = state.shutdown(&mut buf).await;
    drop(state);
    let _ = event_tx.send(MoshEvent::Closed(reason.into())).await;
}

async fn run_connected(
    state: &mut SessionState,
    cmd_rx: &mut mpsc::UnboundedReceiver<ClientCommand>,
    event_tx: &mpsc::Sender<MoshEvent>,
    recv_buf: &mut [u8],
) {
    while state.last_applied_host_state != SHUTDOWN_STATE {
        let wakeup = tokio::time::Instant::from_std(state.next_timer_deadline());

        tokio::select! {
            cmd = cmd_rx.recv() => {
                let Some(first_cmd) = cmd else {
                    break;
                };
                let mut do_rebind = matches!(first_cmd, ClientCommand::Rebind);
                state.apply_command(first_cmd);
                // Bound each batch so a busy writer cannot starve shutdown or incoming ACKs.
                for _ in 1..256 {
                    let Ok(cmd) = cmd_rx.try_recv() else { break };
                    do_rebind |= matches!(cmd, ClientCommand::Rebind);
                    state.apply_command(cmd);
                }

                if do_rebind {
                    if let Ok(local_addr) = state.rebind_socket(Instant::now()).await {
                        if event_tx.send(MoshEvent::Roamed { local_addr }).await.is_err() {
                            break;
                        }
                    }
                }

                if let Ok(Some(roamed)) = state.send_current_state(true).await {
                    if event_tx.send(roamed).await.is_err() { break; }
                }
            }

            recv = state.socket.recv_from(recv_buf) => {
                match recv {
                    Ok((len, src)) if src == state.remote_addr => {
                        let (_valid, should_ack, events) = state.handle_datagram(&recv_buf[..len]);
                        for ev in events {
                            if event_tx.send(ev).await.is_err() {
                                return;
                            }
                        }
                        if should_ack && state.last_applied_host_state != SHUTDOWN_STATE {
                            if let Ok(Some(roamed)) = state.send_current_state(false).await {
                                if event_tx.send(roamed).await.is_err() {
                                    break;
                                }
                            }
                        }
                    }
                    Ok(_) => {}
                    Err(err) if is_roamable_send_error(&err) => {
                        let now = Instant::now();
                        if state.last_roam_at.is_none_or(|t| now.duration_since(t) >= MIN_ROAM_REBIND_COOLDOWN) {
                            if let Ok(local_addr) = state.rebind_socket(now).await {
                                if event_tx.send(MoshEvent::Roamed { local_addr }).await.is_err() {
                                    break;
                                }
                                let _ = state.send_current_state(false).await;
                            }
                        }
                    }
                    Err(_) => {}
                }
            }

            _ = tokio::time::sleep_until(wakeup) => {
                let now = Instant::now();
                let retransmit_due = state.has_unacked_input()
                    && state.next_retransmit_at.is_some_and(|t| now >= t);
                let heartbeat_due = now >= state.next_heartbeat_at;

                if retransmit_due {
                    state.retransmit_attempts = state.retransmit_attempts.saturating_add(1);
                }
                if retransmit_due || heartbeat_due {
                    if let Ok(Some(roamed)) = state.send_current_state(true).await {
                        if event_tx.send(roamed).await.is_err() {
                            break;
                        }
                    }
                }
            }
        }
    }
}

async fn bind_matching_udp(remote: SocketAddr) -> Result<UdpSocket, String> {
    let bind_addr = match remote.ip() {
        IpAddr::V4(_) => SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), 0),
        IpAddr::V6(_) => SocketAddr::new(IpAddr::V6(Ipv6Addr::UNSPECIFIED), 0),
    };
    UdpSocket::bind(bind_addr)
        .await
        .map_err(|e| format!("failed to bind local UDP socket {bind_addr}: {e}"))
}

fn is_roamable_send_error(err: &std::io::Error) -> bool {
    use std::io::ErrorKind;
    if matches!(
        err.kind(),
        ErrorKind::AddrNotAvailable | ErrorKind::InvalidInput
    ) {
        return true;
    }
    if let Some(code) = err.raw_os_error() {
        #[cfg(any(target_os = "macos", target_os = "ios", target_os = "freebsd"))]
        {
            // EINVAL(22), EADDRNOTAVAIL(49), ENETDOWN(50), ENETUNREACH(51), EHOSTUNREACH(65)
            return matches!(code, 22 | 49 | 50 | 51 | 65);
        }
        #[cfg(target_os = "linux")]
        {
            // EINVAL(22), EADDRNOTAVAIL(99), ENETDOWN(100), ENETUNREACH(101), EHOSTUNREACH(113)
            return matches!(code, 22 | 99 | 100 | 101 | 113);
        }
        #[cfg(target_os = "windows")]
        {
            // WSAEINVAL(10022), WSAEADDRNOTAVAIL(10049), WSAENETDOWN(10050),
            // WSAENETUNREACH(10051), WSAEHOSTUNREACH(10065)
            return matches!(code, 10022 | 10049 | 10050 | 10051 | 10065);
        }
        #[cfg(not(any(
            target_os = "macos",
            target_os = "ios",
            target_os = "freebsd",
            target_os = "linux",
            target_os = "windows"
        )))]
        {
            let _ = code;
        }
    }
    false
}
