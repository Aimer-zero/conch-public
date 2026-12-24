//! SSH local (`-L`) and dynamic SOCKS5 (`-D`) port forwarding manager powered by
//! `russh::client::Handle::channel_open_direct_tcpip`.

use crate::pty::SessionManager;
use serde::Serialize;
use std::collections::HashMap;
use std::net::{Ipv4Addr, Ipv6Addr};
use std::pin::Pin;
use std::sync::{
    atomic::{AtomicU64, Ordering},
    Arc, Mutex,
};
use std::task::{Context, Poll};
use std::time::Duration;
use tauri::State;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf};
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

/// Wraps a local client TCP stream so TX (client -> SSH) and RX (SSH -> client) bytes
/// are counted live on every chunk rather than only after the connection closes.
struct CountingStream<S> {
    inner: S,
    tx: Arc<AtomicU64>,
    rx: Arc<AtomicU64>,
}

impl<S: AsyncRead + Unpin> AsyncRead for CountingStream<S> {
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
                self.tx.fetch_add(delta as u64, Ordering::Relaxed);
            }
        }
        res
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for CountingStream<S> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        let res = Pin::new(&mut self.inner).poll_write(cx, buf);
        if let Poll::Ready(Ok(n)) = &res {
            if *n > 0 {
                self.rx.fetch_add(*n as u64, Ordering::Relaxed);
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

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TunnelInfo {
    pub id: String,
    pub sid: String,
    pub label: String,
    pub mode: String,
    pub local_port: u16,
    pub remote_host: String,
    pub remote_port: u16,
    pub active_conns: u64,
    pub total_conns: u64,
    pub bytes_tx: u64,
    pub bytes_rx: u64,
    pub created_at: String,
}

struct RemoteCleanup {
    handle: Arc<russh::client::Handle<crate::ssh::SshHandler>>,
    registry: crate::ssh::RemoteForwardRegistry,
    bind_host: String,
    bind_port: u32,
}

impl RemoteCleanup {
    fn teardown(&self) {
        self.registry.unregister(&self.bind_host, self.bind_port);
        if !self.handle.is_closed() {
            let handle = Arc::clone(&self.handle);
            let host = self.bind_host.clone();
            let port = self.bind_port;
            if let Ok(rt) = tokio::runtime::Handle::try_current() {
                rt.spawn(async move {
                    let _ = handle.cancel_tcpip_forward(&host, port).await;
                });
            }
        }
    }
}

struct ActiveTunnel {
    id: String,
    sid: String,
    label: String,
    mode: String,
    local_port: u16,
    remote_host: String,
    remote_port: u16,
    active_conns: Arc<AtomicU64>,
    total_conns: Arc<AtomicU64>,
    bytes_tx: Arc<AtomicU64>,
    bytes_rx: Arc<AtomicU64>,
    remote_counters: Option<Arc<crate::ssh::TunnelCounters>>,
    remote_cleanup: Option<RemoteCleanup>,
    created_at: String,
    cancel: CancellationToken,
    task: Option<tokio::task::JoinHandle<()>>,
}

#[derive(Default)]
pub struct TunnelManager {
    tunnels: Arc<Mutex<HashMap<String, ActiveTunnel>>>,
    next_id: AtomicU64,
}

fn valid_remote_host(host: &str) -> bool {
    let h = host.trim();
    !h.is_empty()
        && h.len() <= 253
        && h.chars().all(|c| c.is_ascii_alphanumeric() || ".-:[]".contains(c))
}

/// Performs RFC 1928 SOCKS5 no-auth greeting + CONNECT request parsing.
async fn socks5_handshake<S>(stream: &mut S) -> Result<(String, u16), u8>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let mut header = [0u8; 2];
    stream.read_exact(&mut header).await.map_err(|_| 0x01u8)?;
    if header[0] != 0x05 {
        return Err(0x01);
    }
    let nmethods = header[1] as usize;
    if nmethods == 0 {
        return Err(0xFF);
    }
    let mut methods = vec![0u8; nmethods];
    stream.read_exact(&mut methods).await.map_err(|_| 0x01u8)?;
    if !methods.contains(&0x00) {
        let _ = stream.write_all(&[0x05, 0xFF]).await;
        return Err(0xFF);
    }
    stream.write_all(&[0x05, 0x00]).await.map_err(|_| 0x01u8)?;

    let mut req = [0u8; 4];
    stream.read_exact(&mut req).await.map_err(|_| 0x01u8)?;
    if req[0] != 0x05 {
        return Err(0x01);
    }
    if req[1] != 0x01 {
        // Only CONNECT (0x01) is supported
        let _ = stream.write_all(&[0x05, 0x07, 0x00, 0x01, 0, 0, 0, 0, 0, 0]).await;
        return Err(0x07);
    }
    let host = match req[3] {
        0x01 => {
            let mut ip = [0u8; 4];
            stream.read_exact(&mut ip).await.map_err(|_| 0x01u8)?;
            Ipv4Addr::from(ip).to_string()
        }
        0x03 => {
            let mut len = [0u8; 1];
            stream.read_exact(&mut len).await.map_err(|_| 0x01u8)?;
            let mut domain = vec![0u8; len[0] as usize];
            stream.read_exact(&mut domain).await.map_err(|_| 0x01u8)?;
            String::from_utf8(domain).map_err(|_| 0x08u8)?
        }
        0x04 => {
            let mut ip = [0u8; 16];
            stream.read_exact(&mut ip).await.map_err(|_| 0x01u8)?;
            Ipv6Addr::from(ip).to_string()
        }
        _ => {
            let _ = stream.write_all(&[0x05, 0x08, 0x00, 0x01, 0, 0, 0, 0, 0, 0]).await;
            return Err(0x08);
        }
    };
    let mut port_buf = [0u8; 2];
    stream.read_exact(&mut port_buf).await.map_err(|_| 0x01u8)?;
    let port = u16::from_be_bytes(port_buf);
    if host.is_empty() || port == 0 {
        let _ = stream.write_all(&[0x05, 0x04, 0x00, 0x01, 0, 0, 0, 0, 0, 0]).await;
        return Err(0x04);
    }
    Ok((host, port))
}

impl TunnelManager {
    pub async fn start_local_forward(
        &self,
        mgr: &SessionManager,
        sid: &str,
        label: &str,
        local_port: u16,
        remote_host: &str,
        remote_port: u16,
    ) -> Result<TunnelInfo, String> {
        let (handle, _) = mgr.ssh_binding(sid)?;
        self.start_local_forward_with_handle(
            sid,
            label,
            handle,
            local_port,
            remote_host,
            remote_port,
        )
        .await
    }

    pub async fn start_local_forward_with_handle(
        &self,
        sid: &str,
        label: &str,
        handle: Arc<russh::client::Handle<crate::ssh::SshHandler>>,
        local_port: u16,
        remote_host: &str,
        remote_port: u16,
    ) -> Result<TunnelInfo, String> {
        let remote_host = remote_host.trim().to_string();
        if !valid_remote_host(&remote_host) {
            return Err("远端目标地址无效".into());
        }
        if remote_port == 0 {
            return Err("远端端口不能为 0".into());
        }
        let listener = TcpListener::bind(("127.0.0.1", local_port))
            .await
            .map_err(|e| format!("无法监听本地端口 127.0.0.1:{local_port}：{e}"))?;
        let bound_port = listener.local_addr().map_err(|e| e.to_string())?.port();

        let id = format!("tun-{}", self.next_id.fetch_add(1, Ordering::Relaxed) + 1);
        let cancel = CancellationToken::new();
        let active_conns = Arc::new(AtomicU64::new(0));
        let total_conns = Arc::new(AtomicU64::new(0));
        let bytes_tx = Arc::new(AtomicU64::new(0));
        let bytes_rx = Arc::new(AtomicU64::new(0));
        let created_at = now_unix_secs();
        let clean_label = if label.trim().is_empty() {
            format!("127.0.0.1:{bound_port} → {remote_host}:{remote_port}")
        } else {
            label.trim().chars().take(80).collect()
        };

        let info = TunnelInfo {
            id: id.clone(),
            sid: sid.to_string(),
            label: clean_label.clone(),
            mode: "local".into(),
            local_port: bound_port,
            remote_host: remote_host.clone(),
            remote_port,
            active_conns: 0,
            total_conns: 0,
            bytes_tx: 0,
            bytes_rx: 0,
            created_at: created_at.clone(),
        };

        {
            let mut map = self.tunnels.lock().map_err(|e| e.to_string())?;
            if map.len() >= 64 {
                return Err("活跃 SSH 隧道数量已达上限（64），请先关闭不用的隧道".into());
            }
            map.insert(
                id.clone(),
                ActiveTunnel {
                    id: id.clone(),
                    sid: sid.to_string(),
                    label: clean_label,
                    mode: "local".into(),
                    local_port: bound_port,
                    remote_host: remote_host.clone(),
                    remote_port,
                    active_conns: Arc::clone(&active_conns),
                    total_conns: Arc::clone(&total_conns),
                    bytes_tx: Arc::clone(&bytes_tx),
                    bytes_rx: Arc::clone(&bytes_rx),
                    remote_counters: None,
                    remote_cleanup: None,
                    created_at,
                    cancel: cancel.clone(),
                    task: None,
                },
            );
        }

        let rhost = remote_host;
        let registry = Arc::clone(&self.tunnels);
        let id_for_task = id.clone();
        let task = tokio::spawn(async move {
            let mut health = tokio::time::interval(Duration::from_secs(1));
            loop {
                let accepted = tokio::select! {
                    biased;
                    _ = cancel.cancelled() => break,
                    _ = health.tick() => {
                        if handle.is_closed() {
                            cancel.cancel();
                            break;
                        }
                        continue;
                    }
                    res = listener.accept() => res,
                };
                let Ok((tcp, peer)) = accepted else { continue };
                let handle = Arc::clone(&handle);
                let rhost = rhost.clone();
                let conns = Arc::clone(&active_conns);
                let total = Arc::clone(&total_conns);
                let tx_cnt = Arc::clone(&bytes_tx);
                let rx_cnt = Arc::clone(&bytes_rx);
                let conn_cancel = cancel.clone();
                tokio::spawn(async move {
                    conns.fetch_add(1, Ordering::Relaxed);
                    total.fetch_add(1, Ordering::Relaxed);
                    let opened = tokio::select! {
                        _ = conn_cancel.cancelled() => None,
                        res = tokio::time::timeout(
                            Duration::from_secs(15),
                            handle.channel_open_direct_tcpip(&rhost, remote_port as u32, "127.0.0.1", peer.port() as u32),
                        ) => res.ok().and_then(Result::ok),
                    };
                    if let Some(channel) = opened {
                        let mut counted = CountingStream {
                            inner: tcp,
                            tx: tx_cnt,
                            rx: rx_cnt,
                        };
                        let mut ssh_stream = channel.into_stream();
                        let _ = tokio::select! {
                            _ = conn_cancel.cancelled() => Ok((0, 0)),
                            res = tokio::io::copy_bidirectional(&mut counted, &mut ssh_stream) => res,
                        };
                    }
                    conns.fetch_sub(1, Ordering::Relaxed);
                });
            }
            if let Ok(mut map) = registry.lock() {
                map.remove(&id_for_task);
            }
        });
        if let Ok(mut map) = self.tunnels.lock() {
            if let Some(entry) = map.get_mut(&id) {
                entry.task = Some(task);
            }
        }

        Ok(info)
    }

    pub async fn start_socks5(
        &self,
        mgr: &SessionManager,
        sid: &str,
        label: &str,
        local_port: u16,
    ) -> Result<TunnelInfo, String> {
        let (handle, _) = mgr.ssh_binding(sid)?;
        let listener = TcpListener::bind(("127.0.0.1", local_port))
            .await
            .map_err(|e| format!("无法监听本地 SOCKS5 端口 127.0.0.1:{local_port}：{e}"))?;
        let bound_port = listener.local_addr().map_err(|e| e.to_string())?.port();

        let id = format!("tun-{}", self.next_id.fetch_add(1, Ordering::Relaxed) + 1);
        let cancel = CancellationToken::new();
        let active_conns = Arc::new(AtomicU64::new(0));
        let total_conns = Arc::new(AtomicU64::new(0));
        let bytes_tx = Arc::new(AtomicU64::new(0));
        let bytes_rx = Arc::new(AtomicU64::new(0));
        let created_at = now_unix_secs();
        let clean_label = if label.trim().is_empty() {
            format!("SOCKS5 代理 · 127.0.0.1:{bound_port}")
        } else {
            label.trim().chars().take(80).collect()
        };

        let info = TunnelInfo {
            id: id.clone(),
            sid: sid.to_string(),
            label: clean_label.clone(),
            mode: "socks5".into(),
            local_port: bound_port,
            remote_host: "SOCKS5".into(),
            remote_port: 0,
            active_conns: 0,
            total_conns: 0,
            bytes_tx: 0,
            bytes_rx: 0,
            created_at: created_at.clone(),
        };

        {
            let mut map = self.tunnels.lock().map_err(|e| e.to_string())?;
            if map.len() >= 64 {
                return Err("活跃 SSH 隧道数量已达上限（64），请先关闭不用的隧道".into());
            }
            map.insert(
                id.clone(),
                ActiveTunnel {
                    id: id.clone(),
                    sid: sid.to_string(),
                    label: clean_label,
                    mode: "socks5".into(),
                    local_port: bound_port,
                    remote_host: "SOCKS5".into(),
                    remote_port: 0,
                    active_conns: Arc::clone(&active_conns),
                    total_conns: Arc::clone(&total_conns),
                    bytes_tx: Arc::clone(&bytes_tx),
                    bytes_rx: Arc::clone(&bytes_rx),
                    remote_counters: None,
                    remote_cleanup: None,
                    created_at,
                    cancel: cancel.clone(),
                    task: None,
                },
            );
        }

        let registry = Arc::clone(&self.tunnels);
        let id_for_task = id.clone();
        let task = tokio::spawn(async move {
            let mut health = tokio::time::interval(Duration::from_secs(1));
            loop {
                let accepted = tokio::select! {
                    biased;
                    _ = cancel.cancelled() => break,
                    _ = health.tick() => {
                        if handle.is_closed() {
                            cancel.cancel();
                            break;
                        }
                        continue;
                    }
                    res = listener.accept() => res,
                };
                let Ok((mut tcp, peer)) = accepted else { continue };
                let handle = Arc::clone(&handle);
                let conns = Arc::clone(&active_conns);
                let total = Arc::clone(&total_conns);
                let tx_cnt = Arc::clone(&bytes_tx);
                let rx_cnt = Arc::clone(&bytes_rx);
                let conn_cancel = cancel.clone();
                tokio::spawn(async move {
                    conns.fetch_add(1, Ordering::Relaxed);
                    total.fetch_add(1, Ordering::Relaxed);
                    let parsed = tokio::select! {
                        _ = conn_cancel.cancelled() => Err(0x01u8),
                        res = tokio::time::timeout(Duration::from_secs(10), socks5_handshake(&mut tcp)) => {
                            match res {
                                Ok(inner) => inner,
                                Err(_) => Err(0x01u8),
                            }
                        }
                    };
                    if let Ok((target_host, target_port)) = parsed {
                        let opened = tokio::select! {
                            _ = conn_cancel.cancelled() => None,
                            res = tokio::time::timeout(
                                Duration::from_secs(15),
                                handle.channel_open_direct_tcpip(&target_host, target_port as u32, "127.0.0.1", peer.port() as u32),
                            ) => res.ok().and_then(Result::ok),
                        };
                        if let Some(channel) = opened {
                            if tcp.write_all(&[0x05, 0x00, 0x00, 0x01, 0, 0, 0, 0, 0, 0]).await.is_ok() {
                                let mut counted = CountingStream {
                                    inner: tcp,
                                    tx: tx_cnt,
                                    rx: rx_cnt,
                                };
                                let mut ssh_stream = channel.into_stream();
                                let _ = tokio::select! {
                                    _ = conn_cancel.cancelled() => Ok((0, 0)),
                                    res = tokio::io::copy_bidirectional(&mut counted, &mut ssh_stream) => res,
                                };
                            }
                        } else {
                            let _ = tcp.write_all(&[0x05, 0x05, 0x00, 0x01, 0, 0, 0, 0, 0, 0]).await;
                        }
                    }
                    conns.fetch_sub(1, Ordering::Relaxed);
                });
            }
            if let Ok(mut map) = registry.lock() {
                map.remove(&id_for_task);
            }
        });
        if let Ok(mut map) = self.tunnels.lock() {
            if let Some(entry) = map.get_mut(&id) {
                entry.task = Some(task);
            }
        }

        Ok(info)
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn start_remote_forward(
        &self,
        mgr: &SessionManager,
        sid: &str,
        label: &str,
        bind_host: &str,
        bind_port: u16,
        local_host: &str,
        local_port: u16,
    ) -> Result<TunnelInfo, String> {
        let bind_host = if bind_host.trim().is_empty() {
            "127.0.0.1".to_string()
        } else {
            bind_host.trim().to_string()
        };
        let local_host = if local_host.trim().is_empty() {
            "127.0.0.1".to_string()
        } else {
            local_host.trim().to_string()
        };
        if !valid_remote_host(&bind_host) || !valid_remote_host(&local_host) {
            return Err("远端监听地址或本地目标地址无效".into());
        }
        if local_port == 0 {
            return Err("本地目标端口不能为 0".into());
        }
        {
            let map = self.tunnels.lock().map_err(|e| e.to_string())?;
            if map.len() >= 64 {
                return Err("活跃 SSH 隧道数量已达上限（64），请先关闭不用的隧道".into());
            }
        }
        let (handle, rf_registry) = mgr.ssh_remote_forwards(sid)?;
        let assigned = handle
            .tcpip_forward(&bind_host, bind_port as u32)
            .await
            .map_err(|e| format!("远端端口转发失败（请确认服务端 AllowTcpForwarding 已开启）：{e}"))?;
        let actual_port: u32 = if bind_port == 0 && assigned > 0 {
            assigned
        } else {
            bind_port as u32
        };
        let actual_port_u16 = u16::try_from(actual_port)
            .map_err(|_| format!("服务端分配了无效端口：{actual_port}"))?;

        let cancel = CancellationToken::new();
        let counters = Arc::new(crate::ssh::TunnelCounters::default());
        if let Err(err) = rf_registry.register(
            bind_host.clone(),
            actual_port,
            crate::ssh::RemoteForwardEntry {
                local_host: local_host.clone(),
                local_port,
                counters: Arc::clone(&counters),
                cancel: cancel.clone(),
            },
        ) {
            let _ = handle.cancel_tcpip_forward(&bind_host, actual_port).await;
            return Err(err);
        }

        let id = format!("tun-{}", self.next_id.fetch_add(1, Ordering::Relaxed) + 1);
        let created_at = now_unix_secs();
        let clean_label = if label.trim().is_empty() {
            format!("R {bind_host}:{actual_port_u16} → {local_host}:{local_port}")
        } else {
            label.trim().chars().take(80).collect()
        };
        let info = TunnelInfo {
            id: id.clone(),
            sid: sid.to_string(),
            label: clean_label.clone(),
            mode: "remote".into(),
            local_port,
            remote_host: bind_host.clone(),
            remote_port: actual_port_u16,
            active_conns: 0,
            total_conns: 0,
            bytes_tx: 0,
            bytes_rx: 0,
            created_at: created_at.clone(),
        };

        let overflow = {
            let mut map = self.tunnels.lock().map_err(|e| e.to_string())?;
            if map.len() >= 64 {
                true
            } else {
                map.insert(
                    id.clone(),
                    ActiveTunnel {
                        id: id.clone(),
                        sid: sid.to_string(),
                        label: clean_label,
                        mode: "remote".into(),
                        local_port,
                        remote_host: bind_host.clone(),
                        remote_port: actual_port_u16,
                        active_conns: Arc::new(AtomicU64::new(0)),
                        total_conns: Arc::new(AtomicU64::new(0)),
                        bytes_tx: Arc::new(AtomicU64::new(0)),
                        bytes_rx: Arc::new(AtomicU64::new(0)),
                        remote_counters: Some(Arc::clone(&counters)),
                        remote_cleanup: Some(RemoteCleanup {
                            handle: Arc::clone(&handle),
                            registry: rf_registry.clone(),
                            bind_host: bind_host.clone(),
                            bind_port: actual_port,
                        }),
                        created_at,
                        cancel: cancel.clone(),
                        task: None,
                    },
                );
                false
            }
        };
        if overflow {
            rf_registry.unregister(&bind_host, actual_port);
            let _ = handle.cancel_tcpip_forward(&bind_host, actual_port).await;
            return Err("活跃 SSH 隧道数量已达上限（64），请先关闭不用的隧道".into());
        }

        let tunnels_map = Arc::clone(&self.tunnels);
        let id_for_task = id.clone();
        let task = tokio::spawn(async move {
            let mut health = tokio::time::interval(Duration::from_secs(1));
            loop {
                tokio::select! {
                    biased;
                    _ = cancel.cancelled() => break,
                    _ = health.tick() => {
                        if handle.is_closed() {
                            cancel.cancel();
                            break;
                        }
                    }
                }
            }
            rf_registry.unregister(&bind_host, actual_port);
            if !handle.is_closed() {
                let _ = handle.cancel_tcpip_forward(&bind_host, actual_port).await;
            }
            if let Ok(mut map) = tunnels_map.lock() {
                map.remove(&id_for_task);
            }
        });
        if let Ok(mut map) = self.tunnels.lock() {
            if let Some(entry) = map.get_mut(&id) {
                entry.task = Some(task);
            }
        }

        Ok(info)
    }

    pub async fn auto_start_for_host(
        &self,
        mgr: &SessionManager,
        configs: Vec<crate::store::SshTunnelConfigRow>,
        sid: &str,
    ) {
        for cfg in configs.into_iter().filter(|c| c.auto_start) {
            let res = match cfg.mode.as_str() {
                "socks5" => self.start_socks5(mgr, sid, &cfg.label, cfg.local_port).await,
                "remote" => {
                    self.start_remote_forward(
                        mgr,
                        sid,
                        &cfg.label,
                        &cfg.remote_host,
                        cfg.remote_port,
                        "127.0.0.1",
                        cfg.local_port,
                    )
                    .await
                }
                _ => {
                    self.start_local_forward(
                        mgr,
                        sid,
                        &cfg.label,
                        cfg.local_port,
                        &cfg.remote_host,
                        cfg.remote_port,
                    )
                    .await
                }
            };
            if let Err(err) = res {
                eprintln!("[conch] auto_start tunnel '{}' ({}) failed: {err}", cfg.label, cfg.mode);
            }
        }
    }

    pub fn stop(&self, id: &str) -> Result<bool, String> {
        let removed = self.tunnels.lock().map_err(|e| e.to_string())?.remove(id);
        if let Some(t) = removed {
            t.cancel.cancel();
            if let Some(cleanup) = &t.remote_cleanup {
                cleanup.teardown();
            }
            if let Some(task) = t.task {
                task.abort();
            }
            Ok(true)
        } else {
            Ok(false)
        }
    }

    pub async fn stop_async(&self, id: &str) -> Result<bool, String> {
        let removed = self.tunnels.lock().map_err(|e| e.to_string())?.remove(id);
        if let Some(t) = removed {
            t.cancel.cancel();
            if let Some(cleanup) = &t.remote_cleanup {
                cleanup.teardown();
            }
            if let Some(task) = t.task {
                let _ = tokio::time::timeout(Duration::from_secs(2), task).await;
            }
            Ok(true)
        } else {
            Ok(false)
        }
    }

    pub fn stop_for_sid(&self, sid: &str) -> usize {
        let Ok(mut map) = self.tunnels.lock() else {
            return 0;
        };
        let ids: Vec<String> = map
            .iter()
            .filter(|(_, t)| t.sid == sid)
            .map(|(k, _)| k.clone())
            .collect();
        let count = ids.len();
        for id in ids {
            if let Some(t) = map.remove(&id) {
                t.cancel.cancel();
                if let Some(cleanup) = &t.remote_cleanup {
                    cleanup.teardown();
                }
                if let Some(task) = t.task {
                    task.abort();
                }
            }
        }
        count
    }

    pub fn shutdown_all(&self) -> usize {
        let mut map = self.tunnels.lock().unwrap_or_else(|e| e.into_inner());
        let count = map.len();
        for (_, tunnel) in map.drain() {
            tunnel.cancel.cancel();
            if let Some(cleanup) = &tunnel.remote_cleanup {
                cleanup.teardown();
            }
            if let Some(task) = tunnel.task {
                task.abort();
            }
        }
        count
    }

    pub fn active_count(&self) -> usize {
        self.tunnels
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .len()
    }

    pub fn list(&self) -> Result<Vec<TunnelInfo>, String> {
        let map = self.tunnels.lock().map_err(|e| e.to_string())?;
        let mut out: Vec<TunnelInfo> = map
            .values()
            .map(|t| {
                let (active_conns, total_conns, bytes_tx, bytes_rx) =
                    if let Some(ref rc) = t.remote_counters {
                        (
                            rc.active_conns.load(Ordering::Relaxed),
                            rc.total_conns.load(Ordering::Relaxed),
                            rc.bytes_tx.load(Ordering::Relaxed),
                            rc.bytes_rx.load(Ordering::Relaxed),
                        )
                    } else {
                        (
                            t.active_conns.load(Ordering::Relaxed),
                            t.total_conns.load(Ordering::Relaxed),
                            t.bytes_tx.load(Ordering::Relaxed),
                            t.bytes_rx.load(Ordering::Relaxed),
                        )
                    };
                TunnelInfo {
                    id: t.id.clone(),
                    sid: t.sid.clone(),
                    label: t.label.clone(),
                    mode: t.mode.clone(),
                    local_port: t.local_port,
                    remote_host: t.remote_host.clone(),
                    remote_port: t.remote_port,
                    active_conns,
                    total_conns,
                    bytes_tx,
                    bytes_rx,
                    created_at: t.created_at.clone(),
                }
            })
            .collect();
        out.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(out)
    }
}

fn now_unix_secs() -> String {
    format!(
        "{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0)
    )
}

#[allow(non_snake_case)]
#[tauri::command]
pub async fn ssh_tunnel_start(
    mgr: State<'_, SessionManager>,
    tunnels: State<'_, TunnelManager>,
    sid: String,
    label: Option<String>,
    localPort: u16,
    remoteHost: String,
    remotePort: u16,
) -> Result<TunnelInfo, String> {
    tunnels
        .start_local_forward(
            &mgr,
            &sid,
            label.as_deref().unwrap_or(""),
            localPort,
            &remoteHost,
            remotePort,
        )
        .await
}

#[allow(non_snake_case)]
#[tauri::command]
pub async fn ssh_tunnel_start_socks5(
    mgr: State<'_, SessionManager>,
    tunnels: State<'_, TunnelManager>,
    sid: String,
    label: Option<String>,
    localPort: u16,
) -> Result<TunnelInfo, String> {
    tunnels
        .start_socks5(&mgr, &sid, label.as_deref().unwrap_or(""), localPort)
        .await
}

#[allow(non_snake_case, clippy::too_many_arguments)]
#[tauri::command]
pub async fn ssh_tunnel_start_remote(
    mgr: State<'_, SessionManager>,
    tunnels: State<'_, TunnelManager>,
    sid: String,
    label: Option<String>,
    remoteHost: Option<String>,
    remotePort: u16,
    localHost: Option<String>,
    localPort: u16,
) -> Result<TunnelInfo, String> {
    tunnels
        .start_remote_forward(
            &mgr,
            &sid,
            label.as_deref().unwrap_or(""),
            remoteHost.as_deref().unwrap_or("127.0.0.1"),
            remotePort,
            localHost.as_deref().unwrap_or("127.0.0.1"),
            localPort,
        )
        .await
}

#[tauri::command]
pub async fn ssh_tunnel_stop(tunnels: State<'_, TunnelManager>, id: String) -> Result<bool, String> {
    tunnels.stop_async(&id).await
}

#[tauri::command]
pub fn ssh_tunnel_list(tunnels: State<'_, TunnelManager>) -> Result<Vec<TunnelInfo>, String> {
    tunnels.list()
}
