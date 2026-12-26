//! Native VNC (RFB) WebSocket-to-TCP / SSH-tunnel bridge with single-use token authentication
//! and structured `SessionDiagnostics` instrumentation.

use crate::{
    secrets,
    session_diagnostics::SessionDiagnostics,
    ssh_tunnel::{self, AsyncBiStream, SshChainHandles},
    store::Store,
};
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Duration,
};
use tauri::State;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};
use tokio_tungstenite::{
    accept_hdr_async,
    tungstenite::{
        handshake::server::{Callback, ErrorResponse, Request, Response},
        http::StatusCode,
        Message,
    },
};
use tokio_util::sync::CancellationToken;

struct VncTokenAuthorization {
    expected_query: String,
}

impl Callback for VncTokenAuthorization {
    fn on_request(self, request: &Request, response: Response) -> Result<Response, ErrorResponse> {
        if request.uri().query().unwrap_or("") == self.expected_query {
            Ok(response)
        } else {
            let mut error = ErrorResponse::new(Some("Unauthorized VNC token".into()));
            *error.status_mut() = StatusCode::UNAUTHORIZED;
            Err(error)
        }
    }
}


#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VncSessionInfo {
    pub session_id: String,
    pub ws_url: String,
    pub token: String,
    pub host: String,
    pub port: u16,
    pub via_ssh_host_id: Option<i64>,
    pub password: String,
    pub connected_at: String,
}

struct ActiveVnc {
    info: VncSessionInfo,
    cancel: CancellationToken,
}

#[derive(Default)]
pub struct VncManager {
    sessions: Arc<Mutex<HashMap<String, ActiveVnc>>>,
}

impl VncManager {
    pub fn close(&self, session_id: &str) -> bool {
        let removed = self
            .sessions
            .lock()
            .ok()
            .and_then(|mut map| map.remove(session_id));
        if let Some(active) = removed {
            active.cancel.cancel();
            true
        } else {
            false
        }
    }

    pub fn info(&self, session_id: &str) -> Option<VncSessionInfo> {
        self.sessions
            .lock()
            .ok()
            .and_then(|map| map.get(session_id).map(|a| a.info.clone()))
    }
}

fn random_hex(bytes_len: usize) -> Result<String, String> {
    let mut buf = vec![0u8; bytes_len];
    getrandom::fill(&mut buf).map_err(|e| format!("生成安全随机令牌失败：{e}"))?;
    let mut out = String::with_capacity(bytes_len * 2);
    for b in buf {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    Ok(out)
}

async fn connect_rfb_target(
    store: &Mutex<Store>,
    host: &str,
    port: u16,
    jump_host_id: Option<i64>,
) -> Result<(Box<dyn AsyncBiStream>, Option<SshChainHandles>), String> {
    if let Some(jid) = jump_host_id {
        let handles = ssh_tunnel::dial_host_chain_by_id(store, jid).await?;
        match ssh_tunnel::open_direct_tcpip_stream(&handles, host, port).await {
            Ok(stream) => Ok((stream, Some(handles))),
            Err(err) => {
                handles.disconnect_all().await;
                Err(err)
            }
        }
    } else {
        let addr = format!("{host}:{port}");
        let tcp = tokio::time::timeout(
            Duration::from_secs(10),
            tokio::net::TcpStream::connect(&addr),
        )
        .await
        .map_err(|_| format!("连接 VNC 目标 {addr} 超时（10s）"))?
        .map_err(|e| format!("连接 VNC 目标 {addr} 失败：{e}"))?;
        let _ = tcp.set_nodelay(true);
        Ok((Box::new(tcp), None))
    }
}

#[tauri::command]
pub async fn vnc_session_create(
    store: State<'_, Mutex<Store>>,
    vnc: State<'_, VncManager>,
    diag: State<'_, SessionDiagnostics>,
    host_id: i64,
    session_id: Option<String>,
) -> Result<VncSessionInfo, String> {
    let host_rec = {
        let s = store.lock().map_err(|e| e.to_string())?;
        s.host_by_id(host_id)?
    };
    let port = if host_rec.port == 0 { 5900 } else { host_rec.port };
    let sid = session_id
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| format!("vnc-{}-{}", host_id, chrono::Utc::now().timestamp_millis()));

    diag.start(&sid, &format!("vnc://{}:{}", host_rec.host, port), &host_rec.alias);
    diag.record(
        &sid,
        "info",
        "connect",
        format!("开始建立 VNC (RFB) 桥接 -> {}:{}", host_rec.host, port),
        None,
    );

    let password = if !host_rec.credential_id.trim().is_empty() {
        secrets::get(&format!("cred.{}.password", host_rec.credential_id.trim()))?.unwrap_or_default()
    } else {
        secrets::get(&format!("host.{}.password", host_rec.id))?.unwrap_or_default()
    };

    let (rfb_stream, ssh_handles) =
        match connect_rfb_target(&store, &host_rec.host, port, host_rec.jump_host_id).await {
            Ok(pair) => {
                diag.record(&sid, "info", "tcp", "已建立到目标 RFB 端口的数据通道", None);
                pair
            }
            Err(err) => {
                diag.record(&sid, "error", "tcp", &err, None);
                diag.finish(&sid, "failed", Some(err.clone()));
                return Err(err);
            }
        };

    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .map_err(|e| format!("绑定本地 VNC WebSocket 代理失败：{e}"))?;
    let local_port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let token = random_hex(24)?;
    let ws_url = format!("ws://127.0.0.1:{local_port}/?token={token}");

    let cancel = CancellationToken::new();
    let cancel_bg = cancel.clone();
    let expected_token = token.clone();
    let sid_bg = sid.clone();

    let info = VncSessionInfo {
        session_id: sid.clone(),
        ws_url,
        token,
        host: host_rec.host.clone(),
        port,
        via_ssh_host_id: host_rec.jump_host_id,
        password,
        connected_at: chrono::Utc::now().to_rfc3339(),
    };

    vnc.close(&sid);
    {
        let mut map = vnc.sessions.lock().map_err(|e| e.to_string())?;
        map.insert(
            sid.clone(),
            ActiveVnc {
                info: info.clone(),
                cancel: cancel.clone(),
            },
        );
    }

    diag.record(
        &sid,
        "info",
        "bridge",
        format!("本地 WebSocket 认证桥接已就绪 (127.0.0.1:{local_port})"),
        None,
    );
    diag.finish(&sid, "connected", Some("VNC RFB bridge ready".into()));

    let sessions_bg = Arc::clone(&vnc.sessions);
    tokio::spawn(async move {
        let accept_res = tokio::select! {
            _ = cancel_bg.cancelled() => None,
            res = tokio::time::timeout(Duration::from_secs(30), listener.accept()) => res.ok().and_then(Result::ok),
        };
        let Some((tcp_ws, _)) = accept_res else {
            if let Ok(mut map) = sessions_bg.lock() {
                map.remove(&sid_bg);
            }
            if let Some(handles) = ssh_handles {
                handles.disconnect_all().await;
            }
            return;
        };

        let ws_res = accept_hdr_async(tcp_ws, VncTokenAuthorization {
            expected_query: format!("token={expected_token}"),
        })
        .await;

        let Ok(ws_stream) = ws_res else {
            if let Ok(mut map) = sessions_bg.lock() {
                map.remove(&sid_bg);
            }
            if let Some(handles) = ssh_handles {
                handles.disconnect_all().await;
            }
            return;
        };

        let (mut ws_tx, mut ws_rx) = ws_stream.split();
        let (mut rfb_rd, mut rfb_wr) = tokio::io::split(rfb_stream);
        let cancel_r = cancel_bg.clone();
        let cancel_w = cancel_bg.clone();

        let to_ws = tokio::spawn(async move {
            let mut buf = vec![0u8; 32 * 1024];
            loop {
                tokio::select! {
                    _ = cancel_r.cancelled() => break,
                    n = rfb_rd.read(&mut buf) => {
                        match n {
                            Ok(0) | Err(_) => break,
                            Ok(n) => {
                                if ws_tx.send(Message::Binary(buf[..n].to_vec().into())).await.is_err() {
                                    break;
                                }
                            }
                        }
                    }
                }
            }
            let _ = ws_tx.close().await;
        });

        let to_rfb = tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = cancel_w.cancelled() => break,
                    msg = ws_rx.next() => {
                        match msg {
                            Some(Ok(Message::Binary(bytes))) => {
                                if rfb_wr.write_all(&bytes).await.is_err() {
                                    break;
                                }
                            }
                            Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                            _ => {}
                        }
                    }
                }
            }
        });

        tokio::select! {
            _ = to_ws => {},
            _ = to_rfb => {},
            _ = cancel_bg.cancelled() => {},
        }
        cancel_bg.cancel();
        if let Ok(mut map) = sessions_bg.lock() {
            map.remove(&sid_bg);
        }
        if let Some(handles) = ssh_handles {
            handles.disconnect_all().await;
        }
    });

    Ok(info)
}

#[tauri::command]
pub fn vnc_session_close(vnc: State<'_, VncManager>, session_id: String) -> bool {
    vnc.close(session_id.trim())
}

#[tauri::command]
pub fn vnc_session_info(vnc: State<'_, VncManager>, session_id: String) -> Option<VncSessionInfo> {
    vnc.info(session_id.trim())
}
