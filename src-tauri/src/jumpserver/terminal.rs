//! Koko v2.28 token WebSocket. The browser session is never imported and
//! the short-lived URL is never passed to a webview, logs or MCP.
use super::{
    grants::{PendingInput, Terminal},
    Target,
};
use crate::{
    pty::{SessionManager, StreamSession},
    session_diagnostics::SessionCodec,
    terminal_flow::Flow,
};
use base64::Engine;
use futures_util::{SinkExt, StreamExt};
use serde_json::json;
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};
use tauri::{AppHandle, Emitter, Manager, Runtime};
use tokio::{
    net::TcpStream,
    sync::{mpsc, oneshot},
    time::timeout,
};
use tokio_tungstenite::{
    connect_async_tls_with_config,
    tungstenite::{client::IntoClientRequest, protocol::WebSocketConfig, Message},
    Connector, MaybeTlsStream, WebSocketStream,
};
use url::Url;

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;
const DEADLINE: Duration = Duration::from_secs(15);
const MAX_FRAME: usize = 2 * 1024 * 1024;

#[derive(serde::Deserialize)]
struct Frame {
    id: String,
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    data: String,
}
fn message(channel: &str, kind: &str, data: &str) -> Message {
    Message::Text(
        json!({"id":channel,"type":kind,"data":data})
            .to_string()
            .into(),
    )
}
fn size(channel: &str, kind: &str, cols: u16, rows: u16) -> Message {
    message(
        channel,
        kind,
        &json!({"cols":cols.max(1),"rows":rows.max(1)}).to_string(),
    )
}

async fn send(socket: &mut Socket, frame: Message) -> Result<(), String> {
    timeout(DEADLINE, socket.send(frame))
        .await
        .map_err(|_| "JMS_TIMEOUT")?
        .map_err(|_| "JMS_CLOSED".into())
}

pub(super) async fn connect(
    origin: &Url,
    tls: Arc<rustls::ClientConfig>,
    token: &str,
    cols: u16,
    rows: u16,
) -> Result<(Socket, String), String> {
    let mut endpoint = origin.clone();
    endpoint.set_scheme("wss").map_err(|_| "JMS_GATEWAY")?;
    endpoint.set_path("/koko/ws/token/");
    endpoint
        .query_pairs_mut()
        .append_pair("target_id", token)
        .append_pair("type", "token");
    let mut request = endpoint
        .as_str()
        .into_client_request()
        .map_err(|_| "JMS_PROTOCOL")?;
    request.headers_mut().insert(
        "Origin",
        origin
            .origin()
            .ascii_serialization()
            .parse()
            .map_err(|_| "JMS_GATEWAY")?,
    );
    request.headers_mut().insert(
        "Sec-WebSocket-Protocol",
        http::HeaderValue::from_static("JMS-KOKO"),
    );
    let limits = WebSocketConfig::default()
        .max_message_size(Some(MAX_FRAME))
        .max_frame_size(Some(MAX_FRAME));
    timeout(DEADLINE, async {
        use tokio_tungstenite::tungstenite::Error;
        let (mut socket, _) = connect_async_tls_with_config(
            request,
            Some(limits),
            true,
            Some(Connector::Rustls(tls)),
        )
        .await
        .map_err(|err| match err {
            Error::Tls(_) => "JMS_TLS",
            Error::Io(ref io)
                if io
                    .get_ref()
                    .is_some_and(|cause| cause.is::<rustls::Error>()) =>
            {
                "JMS_TLS"
            }
            Error::Http(ref response) if matches!(response.status().as_u16(), 400 | 401 | 403) => {
                "JMS_PERMISSION"
            }
            Error::Http(ref response) if response.status().is_server_error() => "JMS_NETWORK",
            Error::Http(_) => "JMS_PROTOCOL",
            Error::Protocol(_) => "JMS_PROTOCOL",
            _ => "JMS_NETWORK",
        })?;
        let Some(Ok(Message::Text(text))) = socket.next().await else {
            return Err("JMS_PROTOCOL".into());
        };
        let hello: Frame = serde_json::from_str(&text).map_err(|_| "JMS_PROTOCOL")?;
        if hello.kind != "CONNECT" || hello.id.is_empty() || hello.id.len() > 128 {
            return Err("JMS_PROTOCOL".into());
        }
        send(&mut socket, size(&hello.id, "TERMINAL_INIT", cols, rows)).await?;
        Ok((socket, hello.id))
    })
    .await
    .map_err(|_| "JMS_TIMEOUT")?
}

struct Bridge {
    sid: String,
    target: Target,
    channel: String,
    terminal: Arc<Terminal>,
    flow: Arc<Flow>,
    input: mpsc::Receiver<Vec<u8>>,
    resize: mpsc::Receiver<(u16, u16)>,
    commands: mpsc::Receiver<PendingInput>,
    closed: oneshot::Receiver<()>,
}

impl Drop for Bridge {
    fn drop(&mut self) {
        self.terminal.close(&self.sid);
    }
}

pub(super) fn start<R: Runtime>(
    app: AppHandle<R>,
    sid: String,
    target: Target,
    socket: Socket,
    channel: String,
) -> Result<(), String> {
    let (stdin_tx, input) = mpsc::channel(128);
    let (resize_tx, resize) = mpsc::channel(16);
    let (close_tx, closed) = oneshot::channel();
    let flow = Arc::new(Flow::default());
    let identity = Arc::new(());
    let stream = StreamSession {
        identity: identity.clone(),
        flow: flow.clone(),
        kind: "jumpserver",
        target_label: target.label.clone(),
        codec: Arc::new(Mutex::new(SessionCodec::new("UTF-8"))),
        stdin_tx,
        resize_tx: Some(resize_tx),
        close_tx: Mutex::new(Some(close_tx)),
    };
    app.state::<SessionManager>()
        .insert_stream_session_if_absent(sid.clone(), stream)
        .map_err(|_| "JMS_BUSY")?;
    let event_app = app.clone();
    let tab = sid.clone();
    let (terminal, commands) = Terminal::new(target.label.clone(), move || {
        let _ = event_app.emit("jumpserver-revoked", &tab);
    });
    let mut bridge = Bridge {
        sid: sid.clone(),
        target,
        channel,
        terminal,
        flow,
        input,
        resize,
        commands,
        closed,
    };
    let _ = app.emit(&format!("ready://{sid}"), ());
    tauri::async_runtime::spawn(async move {
        let result = bridge.run(&app, socket).await;
        drop(bridge);
        if app.state::<SessionManager>().reap_stream(&sid, &identity) {
            let reason = if result.is_ok() {
                "closed"
            } else {
                "disconnected"
            };
            let _ = app.emit(
                &format!("exit://{sid}"),
                json!({"code":null,"reason":reason}),
            );
            if let Some(r) = app.try_state::<crate::recording::Recordings>() {
                let _ = r.stop(&sid);
            }
        }
    });
    Ok(())
}

impl Bridge {
    async fn output<R: Runtime>(&self, app: &AppHandle<R>, bytes: &[u8]) -> Result<(), String> {
        let event = format!("term://{}", self.sid);
        if let Some(r) = app.try_state::<crate::recording::Recordings>() {
            r.output(&self.sid, bytes);
        }
        for chunk in bytes.chunks(16 * 1024) {
            let end = self.flow.reserve(chunk.len()).await.ok_or("JMS_CLOSED")?;
            self.terminal.receive(chunk);
            let data = base64::engine::general_purpose::STANDARD.encode(chunk);
            app.emit(
                &event,
                json!({"data":data,"epoch":self.flow.epoch,"end":end}),
            )
            .map_err(|_| "JMS_CLOSED")?;
        }
        Ok(())
    }

    async fn handle_frame<R: Runtime>(
        &self,
        app: &AppHandle<R>,
        socket: &mut Socket,
        text: &str,
    ) -> Result<bool, String> {
        let frame: Frame = serde_json::from_str(text).map_err(|_| "JMS_PROTOCOL")?;
        if frame.id != self.channel {
            return Err("JMS_PROTOCOL".into());
        }
        match frame.kind.as_str() {
            "TERMINAL_SESSION" => {
                check_target(&self.target, &frame.data)?;
                self.terminal.ready(&self.sid)?;
            }
            "TERMINAL_DATA" => self.output(app, frame.data.as_bytes()).await?,
            "TERMINAL_ACTION" => self.terminal.revoke(None),
            "PING" => send(socket, message(&self.channel, "PONG", "")).await?,
            "CLOSE" => return Ok(false),
            "TERMINAL_ERROR" | "CONNECT" => return Err("JMS_PROTOCOL".into()),
            _ => {}
        }
        Ok(true)
    }

    async fn run<R: Runtime>(
        &mut self,
        app: &AppHandle<R>,
        mut socket: Socket,
    ) -> Result<(), String> {
        let mut ping = tokio::time::interval(Duration::from_secs(25));
        ping.tick().await;
        loop {
            // 收到退出或人工键入时，优先撤销授权。恢复网络时绝不重放旧输入。
            tokio::select! {
                biased;
                _ = &mut self.closed => break,
                Some(bytes) = self.input.recv() => {
                    self.terminal.revoke(None);
                    send(&mut socket, Message::Binary(bytes.into())).await?;
                }
                Some(input) = self.commands.recv() => {
                    if input.allowed() {
                        send(&mut socket, Message::Binary(input.data.into())).await?;
                    }
                }
                Some((w,h)) = self.resize.recv() => {
                    send(&mut socket, size(&self.channel, "TERMINAL_RESIZE", w, h)).await?;
                }
                _ = ping.tick() => send(&mut socket, message(&self.channel, "PING", "")).await?,
                data = socket.next() => match data {
                    Some(Ok(Message::Binary(bytes))) => self.output(app, &bytes).await?,
                    Some(Ok(Message::Text(text))) => {
                        if !self.handle_frame(app, &mut socket, &text).await? { break; }
                    }
                    Some(Ok(Message::Close(_))) => break,
                    Some(Ok(_)) => {},
                    _ => return Err("JMS_CLOSED".into()),
                }
            }
        }
        self.terminal.close(&self.sid);
        let _ = timeout(Duration::from_secs(1), socket.close(None)).await;
        Ok(())
    }
}

fn check_target(target: &Target, data: &str) -> Result<(), String> {
    let data: serde_json::Value = serde_json::from_str(data).map_err(|_| "JMS_PROTOCOL")?;
    let session = &data["session"];
    if session["protocol"] != "ssh"
        || session["asset_id"] != target.asset_id
        || session["system_user_id"] != target.account_id
        || session["id"].as_str().is_none_or(str::is_empty)
    {
        return Err("JMS_SCOPE".into());
    }
    Ok(())
}
