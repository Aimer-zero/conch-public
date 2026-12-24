//! Native `kube-rs` WebSocket interactive Exec / Attach terminal session.

use super::{SessionEntry, SessionManager, WindowTerminal, WindowTerminalStart};
use base64::Engine;
use futures_util::SinkExt;
use kube_client::api::{AttachedProcess, TerminalSize};
use std::collections::VecDeque;
use std::sync::{
    atomic::{AtomicU64, Ordering},
    Arc, Mutex,
};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Emitter, Manager};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use tokio_util::task::task_tracker::TaskTrackerToken;

const WS_KEEPALIVE_INTERVAL: Duration = Duration::from_secs(25);

fn now_epoch_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub struct KubeWsSession {
    pub(super) identity: Arc<()>,
    pub(super) flow: Arc<crate::terminal_flow::Flow>,
    pub(super) stdin_tx: Option<mpsc::Sender<Vec<u8>>>,
    pub(super) resize_tx: Option<mpsc::Sender<TerminalSize>>,
    cancel: CancellationToken,
    pub(super) window_terminal: Option<Arc<Mutex<WindowTerminal>>>,
    _command_files: Option<tempfile::TempDir>,
    _tool_terminal: TaskTrackerToken,
}

impl KubeWsSession {
    pub(super) fn close(self) {
        self.flow.close();
        self.cancel.cancel();
    }
}

fn status_exit_code(
    status: Option<k8s_openapi::apimachinery::pkg::apis::meta::v1::Status>,
) -> Option<u32> {
    let status = status?;
    if status.status.as_deref() == Some("Success") {
        return Some(0);
    }
    status
        .details
        .as_ref()?
        .causes
        .as_ref()?
        .iter()
        .find_map(|cause| {
            if cause.reason.as_deref() == Some("ExitCode") {
                cause.message.as_deref()?.trim().parse::<u32>().ok()
            } else {
                None
            }
        })
}

async fn read_opt<T: AsyncRead + Unpin>(
    reader: &mut Option<T>,
    buf: &mut [u8],
) -> std::io::Result<usize> {
    match reader.as_mut() {
        Some(r) => r.read(buf).await,
        None => std::future::pending().await,
    }
}

async fn emit_ws_output<R: tauri::Runtime>(
    app: &AppHandle<R>,
    sid: &str,
    event: &str,
    flow: &crate::terminal_flow::Flow,
    window_terminal: Option<&Arc<Mutex<WindowTerminal>>>,
    bytes: &[u8],
) -> bool {
    if bytes.is_empty() {
        return true;
    }
    if let Some(r) = app.try_state::<crate::recording::Recordings>() {
        r.output(sid, bytes);
    }
    for chunk in bytes.chunks(16 * 1024) {
        let Some(end) = flow.reserve(chunk.len()).await else {
            return false;
        };
        let payload = base64::engine::general_purpose::STANDARD.encode(chunk);
        let packet = serde_json::json!({ "data": payload, "epoch": flow.epoch, "end": end });
        let result = if let Some(terminal) = window_terminal {
            let owner = {
                let Ok(mut state) = terminal.lock() else {
                    return false;
                };
                if state.target.is_some() {
                    state.append(end, chunk);
                }
                state.owner.clone()
            };
            app.emit_to(tauri::EventTarget::webview_window(owner), event, packet)
        } else {
            app.emit(event, packet)
        };
        if result.is_err() {
            return false;
        }
    }
    true
}

impl SessionManager {
    pub(crate) fn open_kube_ws<R: tauri::Runtime>(
        &self,
        app: &AppHandle<R>,
        sid: &str,
        mut attached: AttachedProcess,
        command_files: Option<tempfile::TempDir>,
        terminal: Option<WindowTerminalStart<'_>>,
    ) -> Result<(), String> {
        if sid.is_empty() {
            attached.abort();
            return Err("sid must not be empty".into());
        }
        let mut sessions = self.sessions.lock().map_err(|e| e.to_string())?;
        if self.tool_terminals.is_closed() {
            attached.abort();
            return Err("Conch 正在退出。".into());
        }
        if sessions.contains_key(sid) {
            attached.abort();
            return Err("session already exists".into());
        }

        let stdin_writer = attached.stdin();
        let mut stdout_reader = attached.stdout();
        let mut stderr_reader = attached.stderr();
        let status_fut = attached.take_status();
        let term_size_sink = attached.terminal_size();

        let (stdin_tx, stdin_rx) = if stdin_writer.is_some() {
            let (tx, rx) = mpsc::channel::<Vec<u8>>(128);
            (Some(tx), Some(rx))
        } else {
            (None, None)
        };
        let (resize_tx, resize_rx) = if term_size_sink.is_some() {
            let (tx, rx) = mpsc::channel::<TerminalSize>(32);
            (Some(tx), Some(rx))
        } else {
            (None, None)
        };

        let identity = Arc::new(());
        let flow = Arc::new(crate::terminal_flow::Flow::default());
        let cancel = CancellationToken::new();
        let window_terminal = terminal.map(|t| {
            Arc::new(Mutex::new(WindowTerminal {
                owner: t.owner.into(),
                target: t.target,
                output: VecDeque::new(),
                end: 0,
            }))
        });

        sessions.insert(
            sid.to_string(),
            SessionEntry::KubeWs(KubeWsSession {
                identity: identity.clone(),
                flow: flow.clone(),
                stdin_tx,
                resize_tx,
                cancel: cancel.clone(),
                window_terminal: window_terminal.clone(),
                _command_files: command_files,
                _tool_terminal: self.tool_terminals.token(),
            }),
        );
        drop(sessions);

        let _ = app.emit(&format!("ready://{sid}"), ());

        let app2 = app.clone();
        let sid2 = sid.to_string();
        let term_event = format!("term://{sid}");
        let exit_event = format!("exit://{sid}");
        tauri::async_runtime::spawn(async move {
            let last_activity = Arc::new(AtomicU64::new(now_epoch_secs()));
            let stdin_task = match (stdin_writer, stdin_rx) {
                (Some(mut writer), Some(mut rx)) => {
                    let cancel_in = cancel.clone();
                    let activity_in = last_activity.clone();
                    Some(tauri::async_runtime::spawn(async move {
                        loop {
                            tokio::select! {
                                biased;
                                _ = cancel_in.cancelled() => break,
                                msg = rx.recv() => {
                                    let Some(data) = msg else { break };
                                    activity_in.store(now_epoch_secs(), Ordering::Relaxed);
                                    if writer.write_all(&data).await.is_err() || writer.flush().await.is_err() {
                                        break;
                                    }
                                }
                            }
                        }
                    }))
                }
                _ => None,
            };

            let resize_task = match (term_size_sink, resize_rx) {
                (Some(mut sink), Some(mut rx)) => {
                    let cancel_rs = cancel.clone();
                    let activity_rs = last_activity.clone();
                    Some(tauri::async_runtime::spawn(async move {
                        let mut last_size: Option<(u16, u16)> = None;
                        let mut keepalive = tokio::time::interval(WS_KEEPALIVE_INTERVAL);
                        keepalive.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
                        keepalive.tick().await;
                        loop {
                            tokio::select! {
                                biased;
                                _ = cancel_rs.cancelled() => break,
                                msg = rx.recv() => {
                                    let Some(size) = msg else { break };
                                    last_size = Some((size.width, size.height));
                                    activity_rs.store(now_epoch_secs(), Ordering::Relaxed);
                                    if sink.send(size).await.is_err() {
                                        cancel_rs.cancel();
                                        break;
                                    }
                                }
                                _ = keepalive.tick() => {
                                    // Send an idempotent resize keepalive ping on idle TTY WebSockets
                                    // so intermediate load balancers / NAT gateways do not drop the stream.
                                    let now = now_epoch_secs();
                                    let idle = now.saturating_sub(activity_rs.load(Ordering::Relaxed));
                                    if idle >= WS_KEEPALIVE_INTERVAL.as_secs().saturating_sub(2) {
                                        if let Some((width, height)) = last_size {
                                            activity_rs.store(now, Ordering::Relaxed);
                                            if sink.send(TerminalSize { width, height }).await.is_err() {
                                                cancel_rs.cancel();
                                                break;
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }))
                }
                _ => None,
            };

            let mut out_buf = [0u8; 4096];
            let mut err_buf = [0u8; 4096];
            loop {
                if stdout_reader.is_none() && stderr_reader.is_none() {
                    break;
                }
                tokio::select! {
                    biased;
                    _ = cancel.cancelled() => break,
                    res = read_opt(&mut stdout_reader, &mut out_buf), if stdout_reader.is_some() => {
                        match res {
                            Ok(0) | Err(_) => { stdout_reader = None; }
                            Ok(n) => {
                                last_activity.store(now_epoch_secs(), Ordering::Relaxed);
                                if !emit_ws_output(&app2, &sid2, &term_event, &flow, window_terminal.as_ref(), &out_buf[..n]).await {
                                    break;
                                }
                            }
                        }
                    }
                    res = read_opt(&mut stderr_reader, &mut err_buf), if stderr_reader.is_some() => {
                        match res {
                            Ok(0) | Err(_) => { stderr_reader = None; }
                            Ok(n) => {
                                last_activity.store(now_epoch_secs(), Ordering::Relaxed);
                                if !emit_ws_output(&app2, &sid2, &term_event, &flow, window_terminal.as_ref(), &err_buf[..n]).await {
                                    break;
                                }
                            }
                        }
                    }
                }
            }

            if let Some(t) = stdin_task {
                t.abort();
            }
            if let Some(t) = resize_task {
                t.abort();
            }

            let code = if !cancel.is_cancelled() {
                if let Some(fut) = status_fut {
                    status_exit_code(
                        tokio::time::timeout(Duration::from_millis(300), fut)
                            .await
                            .ok()
                            .flatten(),
                    )
                } else {
                    None
                }
            } else {
                None
            };
            attached.abort();

            if !app2.state::<SessionManager>().reap(&sid2, &identity) {
                return;
            }
            let exit_payload = serde_json::json!({ "code": code, "reason": "closed" });
            if let Some(terminal) = window_terminal.as_ref() {
                let owner = terminal
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .owner
                    .clone();
                let _ = app2.emit_to(
                    tauri::EventTarget::webview_window(owner),
                    &exit_event,
                    exit_payload,
                );
            } else {
                let _ = app2.emit(&exit_event, exit_payload);
            }
            if let Some(r) = app2.try_state::<crate::recording::Recordings>() {
                let _ = r.stop(&sid2);
            }
            if let Some(tm) = app2.try_state::<crate::tunnels::TunnelManager>() {
                tm.stop_for_sid(&sid2);
            }
        });

        Ok(())
    }
}
