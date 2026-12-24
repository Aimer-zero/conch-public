//! Shared unattended multi-hop SSH transport and loopback TCP forwarding utilities.
//! Used uniformly by `scheduler::ephemeral_ssh`, `sql_client`, `vnc`, and `rdp` so
//! multi-hop dialing, hostkey verification, and guaranteed cleanup on partial failure
//! live in a single canonical module with zero cross-domain coupling.

use crate::{
    commands::HostTestHop,
    scheduler::ephemeral_ssh::{
        harden_connect_opts, hydrate_unattended_chain, resolve_unattended_chain_snapshots,
        validate_unattended_chain, UnattendedHopSnapshot,
    },
    ssh::{self, KeyPolicy, SshHandler},
    store::Store,
};
use std::{
    collections::{hash_map::DefaultHasher, HashMap},
    hash::{Hash, Hasher},
    sync::{Arc, Mutex, OnceLock},
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    net::TcpListener,
    sync::Notify,
};
use tokio_util::sync::CancellationToken;

const DISCONNECT_TIMEOUT_SECS: u64 = 5;
const DIRECT_TCPIP_OPEN_TIMEOUT: Duration = Duration::from_secs(6);
const POOLED_SSH_IDLE_TTL: Duration = Duration::from_secs(180);
const POOLED_SSH_MAX_LIFETIME: Duration = Duration::from_secs(900);
const POOLED_SSH_MAX_HOSTS: usize = 16;

/// Neutral bidirectional async byte stream trait shared by SQL, VNC, RDP, and tunnels.
pub trait AsyncBiStream: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> AsyncBiStream for T {}

/// Holds every hop's SSH handle in dial order and guarantees reverse-order teardown.
pub struct SshChainHandles(pub Vec<Arc<russh::client::Handle<SshHandler>>>);

impl SshChainHandles {
    pub fn target(&self) -> Option<Arc<russh::client::Handle<SshHandler>>> {
        self.0.last().cloned()
    }

    pub async fn disconnect_all(self) {
        disconnect_handles(self.0).await;
    }
}

pub async fn disconnect_handles(handles: Vec<Arc<russh::client::Handle<SshHandler>>>) {
    for handle in handles.into_iter().rev() {
        let _ = tokio::time::timeout(
            Duration::from_secs(DISCONNECT_TIMEOUT_SECS),
            handle.disconnect(russh::Disconnect::ByApplication, "", "en"),
        )
        .await;
    }
}

/// Dial a validated unattended SSH jump-host chain. If any intermediate or target hop fails,
/// every previously opened hop handle is disconnected before returning the error.
pub(crate) async fn dial_unattended_chain(chain: Vec<HostTestHop>) -> Result<SshChainHandles, String> {
    validate_unattended_chain(&chain)?;
    let mut handles: Vec<Arc<russh::client::Handle<SshHandler>>> =
        Vec::with_capacity(chain.len());

    let trust_store = Arc::new(crate::ssh_pki::HostTrustStore::load_from(
        &[],
        &crate::ssh_pki::load_known_hosts_cas(),
    ));

    for hop in chain {
        let captured: Arc<Mutex<Option<crate::ssh_pki::CapturedHostKey>>> =
            Arc::new(Mutex::new(None));
        let policy = KeyPolicy::Check {
            host: hop.host.host.clone(),
            port: hop.host.port,
            known: hop.known.clone(),
            trust: Arc::clone(&trust_store),
            captured: captured.clone(),
        };
        let opts = harden_connect_opts(hop.opts);
        let jump = handles.last().cloned();
        match ssh::connect_via(
            &hop.host.host,
            hop.host.port,
            &hop.host.username,
            &hop.cred,
            policy,
            &opts,
            jump,
        )
        .await
        {
            Ok(out) => handles.push(Arc::new(out.handle)),
            Err(err) => {
                disconnect_handles(handles).await;
                let cap = captured.lock().ok().and_then(|g| g.clone());
                if let Some(crate::ssh_pki::CapturedHostKey {
                    verdict: crate::ssh_pki::HostKeyVerdict::Revoked { reason, .. },
                    ..
                }) = cap
                {
                    return Err(format!(
                        "主机「{}」密钥已被吊销（@revoked），连接已中止：{reason}",
                        hop.host.alias
                    ));
                }
                let fp = cap.map(|c| c.fingerprint);
                if fp.is_some() && fp != hop.known {
                    return Err(format!(
                        "主机「{}」指纹已变更或与已信任指纹不匹配，连接已中止，请先手动核实",
                        hop.host.alias
                    ));
                }
                return Err(format!("主机「{}」SSH 隧道连接失败：{err}", hop.host.alias));
            }
        }
    }

    if handles.is_empty() {
        return Err("目标主机链路为空。".into());
    }
    Ok(SshChainHandles(handles))
}

/// Timing & reuse breakdown when acquiring a pooled SSH `direct-tcpip` stream.
#[derive(Debug, Clone, Copy, Default)]
pub struct TunnelAcquireTiming {
    pub queue_ms: u64,
    pub tunnel_ms: u64,
    pub tunnel_reused: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct TunnelPoolKey {
    host_id: i64,
    chain_hash: u64,
}

struct PooledTunnelEntry {
    handles: Arc<SshChainHandles>,
    created_at: Instant,
    last_used: Instant,
}

#[derive(Default)]
struct SshTunnelPoolState {
    entries: HashMap<TunnelPoolKey, PooledTunnelEntry>,
    in_flight: HashMap<TunnelPoolKey, Arc<Notify>>,
}

static SSH_TUNNEL_POOL: OnceLock<Mutex<SshTunnelPoolState>> = OnceLock::new();

fn tunnel_pool() -> &'static Mutex<SshTunnelPoolState> {
    SSH_TUNNEL_POOL.get_or_init(|| Mutex::new(SshTunnelPoolState::default()))
}

fn chain_snapshots_hash(snapshots: &[UnattendedHopSnapshot]) -> u64 {
    let mut h = DefaultHasher::new();
    for snap in snapshots {
        snap.host.id.hash(&mut h);
        snap.host.host.hash(&mut h);
        snap.host.port.hash(&mut h);
        snap.host.username.hash(&mut h);
        snap.host.auth_type.hash(&mut h);
        snap.host.key_path.hash(&mut h);
        snap.host.proxy_type.hash(&mut h);
        snap.host.proxy_host.hash(&mut h);
        snap.host.proxy_port.hash(&mut h);
        snap.host.proxy_command.hash(&mut h);
        snap.host.proxy_username.hash(&mut h);
        snap.host.legacy_crypto.hash(&mut h);
        snap.host.credential_id.hash(&mut h);
        snap.known.hash(&mut h);
    }
    h.finish()
}

fn evict_expired_tunnels(state: &mut SshTunnelPoolState, now: Instant) -> Vec<Arc<SshChainHandles>> {
    let mut evicted = Vec::new();
    state.entries.retain(|_, entry| {
        let handle_open = entry.handles.target().is_some_and(|h| !h.is_closed());
        let alive = handle_open
            && now.duration_since(entry.last_used) < POOLED_SSH_IDLE_TTL
            && now.duration_since(entry.created_at) < POOLED_SSH_MAX_LIFETIME;
        if !alive {
            evicted.push(Arc::clone(&entry.handles));
        }
        alive
    });
    while state.entries.len() > POOLED_SSH_MAX_HOSTS {
        if let Some(oldest_key) = state
            .entries
            .iter()
            .min_by_key(|(_, v)| v.last_used)
            .map(|(k, _)| *k)
        {
            if let Some(old) = state.entries.remove(&oldest_key) {
                evicted.push(old.handles);
            }
        } else {
            break;
        }
    }
    evicted
}

fn spawn_disconnect_arc(handles: Arc<SshChainHandles>) {
    if let Ok(owned) = Arc::try_unwrap(handles) {
        tokio::spawn(async move {
            owned.disconnect_all().await;
        });
    } else {
        // Other channels still hold Arc references; disconnect_handles safely closes once dropped,
        // or we leave them alive for active streams to finish cleanly.
    }
}

/// Invalidate all pooled SSH tunnels associated with a specific host ID (e.g. after editing host config).
pub async fn invalidate_pooled_host(host_id: i64) {
    let removed: Vec<Arc<SshChainHandles>> = {
        let mut guard = tunnel_pool().lock().unwrap_or_else(|e| e.into_inner());
        let mut out = Vec::new();
        guard.entries.retain(|k, v| {
            if k.host_id == host_id {
                out.push(Arc::clone(&v.handles));
                false
            } else {
                true
            }
        });
        out
    };
    for h in removed {
        if let Ok(owned) = Arc::try_unwrap(h) {
            owned.disconnect_all().await;
        }
    }
}

/// Disconnect and clear every pooled SSH tunnel on shutdown.
pub async fn close_all_pooled_tunnels() {
    let removed: Vec<Arc<SshChainHandles>> = {
        let mut guard = tunnel_pool().lock().unwrap_or_else(|e| e.into_inner());
        guard.entries.drain().map(|(_, v)| v.handles).collect()
    };
    for h in removed {
        if let Ok(owned) = Arc::try_unwrap(h) {
            owned.disconnect_all().await;
        }
    }
}

/// Evict idle/stale pooled SSH tunnels after OS sleep/wake or network changes so the next
/// database/infra/MCP query immediately dials a fresh socket instead of hitting a half-open pipe.
pub async fn prune_stale_on_resume() {
    let removed: Vec<Arc<SshChainHandles>> = {
        let mut guard = tunnel_pool().lock().unwrap_or_else(|e| e.into_inner());
        guard.entries.drain().map(|(_, v)| v.handles).collect()
    };
    for h in removed {
        spawn_disconnect_arc(h);
    }
}

/// RAII guard ensuring single-flight `in_flight` slots are ALWAYS removed and waiters
/// notified even if the dialer future is cancelled or panics mid-handshake.
struct InFlightDialGuard {
    key: TunnelPoolKey,
    armed: bool,
}

impl InFlightDialGuard {
    fn new(key: TunnelPoolKey) -> Self {
        Self { key, armed: true }
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for InFlightDialGuard {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let notifier = {
            let mut state = tunnel_pool().lock().unwrap_or_else(|e| e.into_inner());
            state.in_flight.remove(&self.key)
        };
        if let Some(n) = notifier {
            n.notify_waiters();
        }
    }
}

/// Acquire a pooled SSH chain via single-flight coalescing so N concurrent DB/infra queries
/// hitting the same jump host dial SSH ONCE and multiplex lightweight `direct-tcpip` channels.
async fn acquire_pooled_chain(
    store_state: &Mutex<Store>,
    host_id: i64,
) -> Result<(TunnelPoolKey, Arc<SshChainHandles>, u64, u64, bool), String> {
    let snapshots = {
        let store = store_state.lock().map_err(|e| e.to_string())?;
        resolve_unattended_chain_snapshots(&store, host_id)?
    };
    let key = TunnelPoolKey {
        host_id,
        chain_hash: chain_snapshots_hash(&snapshots),
    };

    let queue_started = Instant::now();
    let mut queued = false;
    loop {
        let wait_notify: Option<Arc<Notify>> = {
            let mut state = tunnel_pool().lock().unwrap_or_else(|e| e.into_inner());
            let now = Instant::now();
            let stale = evict_expired_tunnels(&mut state, now);
            for h in stale {
                spawn_disconnect_arc(h);
            }
            if let Some(entry) = state.entries.get_mut(&key) {
                entry.last_used = now;
                let queue_ms = if queued {
                    queue_started.elapsed().as_millis() as u64
                } else {
                    0
                };
                return Ok((key, Arc::clone(&entry.handles), queue_ms, 0, true));
            }
            if let Some(existing_notify) = state.in_flight.get(&key) {
                Some(Arc::clone(existing_notify))
            } else {
                state.in_flight.insert(key, Arc::new(Notify::new()));
                None
            }
        };

        if let Some(notify) = wait_notify {
            queued = true;
            // Wait for the in-flight dialer to populate the pool (or fail and notify).
            let _ = tokio::time::timeout(Duration::from_secs(20), notify.notified()).await;
            continue;
        }

        // We are the designated single-flight dialer for `key`.
        let mut in_flight_guard = InFlightDialGuard::new(key);
        let dial_started = Instant::now();
        let dial_res = async {
            let chain = hydrate_unattended_chain(snapshots).await?;
            dial_unattended_chain(chain).await
        }
        .await;
        let dial_ms = dial_started.elapsed().as_millis() as u64;

        let notify_done = {
            let mut state = tunnel_pool().lock().unwrap_or_else(|e| e.into_inner());
            let n = state.in_flight.remove(&key);
            in_flight_guard.disarm();
            if let Ok(ref handles) = dial_res {
                let now = Instant::now();
                let arc_h = Arc::new(SshChainHandles(handles.0.clone()));
                // Evict older hash entries for the same host_id when config changed
                let mut old_entries = Vec::new();
                state.entries.retain(|k, v| {
                    if k.host_id == host_id && *k != key {
                        old_entries.push(Arc::clone(&v.handles));
                        false
                    } else {
                        true
                    }
                });
                for h in old_entries {
                    spawn_disconnect_arc(h);
                }
                state.entries.insert(
                    key,
                    PooledTunnelEntry {
                        handles: Arc::clone(&arc_h),
                        created_at: now,
                        last_used: now,
                    },
                );
                if let Some(notifier) = n {
                    notifier.notify_waiters();
                }
                return Ok((key, arc_h, 0, dial_ms, false));
            }
            n
        };
        if let Some(notifier) = notify_done {
            notifier.notify_waiters();
        }
        return Err(dial_res.err().unwrap_or_else(|| "SSH 隧道连接失败".into()));
    }
}

/// Open a `direct-tcpip` stream over the process-wide pooled SSH chain for `ssh_host_id`.
/// Automatically evicts and re-dials once if a pooled SSH handle went stale.
pub async fn open_pooled_direct_tcpip_stream(
    store_state: &Mutex<Store>,
    ssh_host_id: i64,
    target_host: &str,
    target_port: u16,
) -> Result<(Box<dyn AsyncBiStream>, TunnelAcquireTiming), String> {
    let mut total_queue_ms = 0u64;
    let mut total_tunnel_ms = 0u64;

    for attempt in 0..2 {
        let (key, handles, q_ms, dial_ms, reused) =
            acquire_pooled_chain(store_state, ssh_host_id).await?;
        total_queue_ms = total_queue_ms.saturating_add(q_ms);
        total_tunnel_ms = total_tunnel_ms.saturating_add(dial_ms);

        let ch_started = Instant::now();
        match open_direct_tcpip_stream(&handles, target_host, target_port).await {
            Ok(stream) => {
                total_tunnel_ms =
                    total_tunnel_ms.saturating_add(ch_started.elapsed().as_millis() as u64);
                return Ok((
                    stream,
                    TunnelAcquireTiming {
                        queue_ms: total_queue_ms,
                        tunnel_ms: total_tunnel_ms,
                        tunnel_reused: reused,
                    },
                ));
            }
            Err(err) if attempt == 0 && reused => {
                // Pooled SSH connection died while idle; evict and re-dial cleanly once.
                let removed = {
                    let mut state = tunnel_pool().lock().unwrap_or_else(|e| e.into_inner());
                    state.entries.remove(&key).map(|e| e.handles)
                };
                if let Some(old) = removed {
                    spawn_disconnect_arc(old);
                }
                let _ = err;
            }
            Err(err) => return Err(err),
        }
    }
    Err(format!(
        "建立 SSH 隧道至 {target_host}:{target_port} 失败"
    ))
}

/// Resolve and hydrate an unattended SSH chain from SQLite + OS Keychain, then dial it.
pub async fn dial_host_chain_by_id(
    store_state: &Mutex<Store>,
    host_id: i64,
) -> Result<SshChainHandles, String> {
    let snapshots = {
        let store = store_state.lock().map_err(|e| e.to_string())?;
        resolve_unattended_chain_snapshots(&store, host_id)?
    };
    let chain = hydrate_unattended_chain(snapshots).await?;
    dial_unattended_chain(chain).await
}

/// Open a `direct-tcpip` stream over the final hop of an active SSH chain.
/// Bounded by `DIRECT_TCPIP_OPEN_TIMEOUT` so half-open pooled sockets fail fast after OS wake.
pub async fn open_direct_tcpip_stream(
    handles: &SshChainHandles,
    target_host: &str,
    target_port: u16,
) -> Result<Box<dyn AsyncBiStream>, String> {
    let target = handles
        .target()
        .ok_or_else(|| "SSH 隧道未就绪".to_string())?;
    if target.is_closed() {
        return Err(format!(
            "SSH 隧道底层连接已关闭，无法连接 {target_host}:{target_port}"
        ));
    }
    let channel = tokio::time::timeout(
        DIRECT_TCPIP_OPEN_TIMEOUT,
        target.channel_open_direct_tcpip(target_host, u32::from(target_port), "127.0.0.1", 0),
    )
    .await
    .map_err(|_| {
        format!(
            "建立 SSH direct-tcpip 隧道至 {target_host}:{target_port} 超时（{}s）",
            DIRECT_TCPIP_OPEN_TIMEOUT.as_secs()
        )
    })?
    .map_err(|e| format!("建立 SSH direct-tcpip 隧道至 {target_host}:{target_port} 失败：{e}"))?;
    Ok(Box::new(channel.into_stream()))
}

/// Bind an ephemeral `127.0.0.1:0` loopback listener that forwards accepted TCP connections
/// through the specified SSH jump host to `target_host:target_port` until `cancel` fires.
pub async fn start_ssh_loopback_forward(
    store_state: &Mutex<Store>,
    jump_host_id: i64,
    target_host: String,
    target_port: u16,
    cancel: CancellationToken,
) -> Result<u16, String> {
    let handles = dial_host_chain_by_id(store_state, jump_host_id).await?;
    let target_handle = handles
        .target()
        .ok_or_else(|| "SSH 跳板链为空".to_string())?;

    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .map_err(|e| format!("绑定本地 SSH 隧道转发端口失败：{e}"))?;
    let local_port = listener
        .local_addr()
        .map_err(|e| e.to_string())?
        .port();

    tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = cancel.cancelled() => break,
                accepted = listener.accept() => {
                    let Ok((mut inbound, _)) = accepted else { break };
                    let h = Arc::clone(&target_handle);
                    let th = target_host.clone();
                    tokio::spawn(async move {
                        if let Ok(ch) = h.channel_open_direct_tcpip(&th, u32::from(target_port), "127.0.0.1", 0).await {
                            let mut stream = ch.into_stream();
                            let _ = tokio::io::copy_bidirectional(&mut inbound, &mut stream).await;
                        }
                    });
                }
            }
        }
        handles.disconnect_all().await;
    });

    Ok(local_port)
}
