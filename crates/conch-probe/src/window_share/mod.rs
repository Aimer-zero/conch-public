//! Local, user-selected window capture. The browser only sends an image in response to a query.
use axum::{
    extract::{
        ws::{Message, WebSocket, WebSocketUpgrade},
        State,
    },
    http::{HeaderMap, StatusCode},
    response::{Html, IntoResponse, Response},
    routing::get,
    Router,
};
use conch_assist_proto::window_snapshot::{encode, MAX_BYTES};
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    net::TcpListener,
    sync::{mpsc, oneshot, watch},
    task::JoinHandle,
    time::timeout,
};

const UNAVAILABLE: &str = "请在接入机的协助程序中打开共享链接并选择一个窗口。 / Open the helper's local link and select a window.";
const ENDED: &str =
    "窗口共享已结束或取不到当前画面。 / Sharing ended or no current frame is available.";
const LIMIT: Duration = Duration::from_secs(8);
type Reply = oneshot::Sender<Result<String, String>>;

#[derive(Clone, Debug, Default)]
pub(crate) struct Share(Arc<Mutex<Option<mpsc::Sender<Reply>>>>);

impl Share {
    pub(crate) async fn snapshot(&self) -> Result<String, String> {
        let (send, receive) = oneshot::channel();
        self.0
            .lock()
            .map_err(|_| ENDED)?
            .as_ref()
            .ok_or(UNAVAILABLE)?
            .try_send(send)
            .map_err(|_| "窗口查询繁忙，请重试 / Window query busy")?;
        timeout(LIMIT + Duration::from_secs(1), receive)
            .await
            .map_err(|_| ENDED)?
            .map_err(|_| ENDED)?
    }
}

#[derive(Clone)]
struct StateData {
    host: String,
    key: String,
    share: Share,
    shutdown: watch::Receiver<bool>,
}

pub(crate) struct Server {
    pub(crate) share: Share,
    url: String,
    shutdown: watch::Sender<bool>,
    task: JoinHandle<()>,
}
impl Server {
    pub(crate) async fn start() -> Result<Self, String> {
        let mut random = [0_u8; 24];
        getrandom::fill(&mut random).map_err(|e| e.to_string())?;
        let key: String = random.iter().map(|b| format!("{b:02x}")).collect();
        let listener = TcpListener::bind(("127.0.0.1", 0))
            .await
            .map_err(|e| e.to_string())?;
        let host = listener
            .local_addr()
            .map_err(|e| e.to_string())?
            .to_string();
        let url = format!("http://{host}/#{key}");
        let (shutdown, rx) = watch::channel(false);
        let share = Share::default();
        let state = StateData {
            host,
            key,
            share: share.clone(),
            shutdown: rx,
        };
        let app = Router::new()
            .route("/", get(index))
            .route("/share.js", get(script))
            .route("/window", get(connect))
            .with_state(state);
        let task = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        Ok(Self {
            share,
            url,
            shutdown,
            task,
        })
    }

    pub(crate) fn local_url(&self) -> &str {
        &self.url
    }
}
impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.shutdown.send(true);
        self.task.abort();
    }
}

fn host_ok(headers: &HeaderMap, state: &StateData) -> bool {
    headers.get("host").and_then(|v| v.to_str().ok()) == Some(&state.host)
}

async fn index(State(state): State<StateData>, headers: HeaderMap) -> Response {
    if !host_ok(&headers, &state) {
        return StatusCode::FORBIDDEN.into_response();
    }
    // Use the exact WS origin: some browsers do not include WebSocket in connect-src 'self'.
    let csp = format!("default-src 'none'; script-src 'self'; style-src 'unsafe-inline'; connect-src ws://{}; frame-ancestors 'none'; base-uri 'none'; form-action 'none'", state.host);
    (
        [
            ("content-security-policy", csp.as_str()),
            ("referrer-policy", "no-referrer"),
            ("cache-control", "no-store"),
            ("x-content-type-options", "nosniff"),
        ],
        Html(include_str!("index.html")),
    )
        .into_response()
}

async fn script(State(state): State<StateData>, headers: HeaderMap) -> Response {
    if !host_ok(&headers, &state) {
        return StatusCode::FORBIDDEN.into_response();
    }
    (
        [
            ("content-type", "application/javascript"),
            ("cache-control", "no-store"),
            ("x-content-type-options", "nosniff"),
        ],
        include_str!("share.js"),
    )
        .into_response()
}

async fn connect(
    State(state): State<StateData>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    let expected_origin = format!("http://{}", state.host);
    let protocols = headers
        .get("sec-websocket-protocol")
        .and_then(|p| p.to_str().ok())
        .unwrap_or("");
    if !host_ok(&headers, &state)
        || headers.get("origin").and_then(|o| o.to_str().ok()) != Some(&expected_origin)
        || !protocols.split(',').any(|p| p.trim() == state.key)
        || !protocols.split(',').any(|p| p.trim() == "conch-window-v1")
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    ws.protocols(["conch-window-v1"])
        .max_message_size(MAX_BYTES)
        .max_frame_size(MAX_BYTES)
        .on_upgrade(move |socket| serve_share(state, socket))
}

async fn serve_share(mut state: StateData, mut socket: WebSocket) {
    let (sender, mut requests) = mpsc::channel(1);
    {
        let Ok(mut active) = state.share.0.lock() else {
            return;
        };
        if active.is_some() || *state.shutdown.borrow() {
            return;
        }
        *active = Some(sender.clone());
    }
    // All socket input outside of one outstanding query ends the grant.
    loop {
        let reply = tokio::select! {
            biased;
            _ = state.shutdown.changed() => break,
            _ = socket.recv() => break,
            Some(r) = requests.recv() => r,
        };
        if reply.is_closed() {
            continue;
        }
        let frame = async {
            socket.send(Message::Text("snapshot".into())).await.ok()?;
            match socket.recv().await? {
                Ok(Message::Binary(bytes)) => Some(encode(&bytes)),
                Ok(Message::Text(msg)) if msg == "unavailable" => Some(Err(ENDED.into())),
                _ => None,
            }
        };
        let result = tokio::select! {
            biased;
            _ = state.shutdown.changed() => None,
            r = timeout(LIMIT, frame) => r.ok().flatten(),
        };
        let Some(result) = result else {
            let _ = reply.send(Err(ENDED.into()));
            break;
        };
        let _ = reply.send(result);
    }
    if let Ok(mut active) = state.share.0.lock() {
        if active.as_ref().is_some_and(|s| s.same_channel(&sender)) {
            *active = None;
        }
    };
}
