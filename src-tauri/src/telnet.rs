//! Native pure-Rust asynchronous Telnet client (RFC 854 + NAWS + TTYPE + encoding_rs).
//! Integrates directly with Conch's `SessionManager` (`SessionEntry::Stream`) and flow-control.

use crate::pty::{SessionManager, StreamSession};
use crate::session_diagnostics::{SessionCodec, SessionDiagnostics, SessionFileLogger};
use base64::Engine;
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Emitter, Manager};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

const IAC: u8 = 255;
const DONT: u8 = 254;
const DO: u8 = 253;
const WONT: u8 = 252;
const WILL: u8 = 251;
const SB: u8 = 250;
const SE: u8 = 240;

const OPT_ECHO: u8 = 1;
const OPT_SGA: u8 = 3;
const OPT_TTYPE: u8 = 24;
const OPT_NAWS: u8 = 31;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum IacState {
    Data,
    Iac,
    Cmd(u8),
    Subneg,
    SubnegIac,
}

pub(crate) struct TelnetParser {
    state: IacState,
    subneg_buf: Vec<u8>,
    cols: u16,
    rows: u16,
}

impl TelnetParser {
    pub fn new(cols: u16, rows: u16) -> Self {
        Self {
            state: IacState::Data,
            subneg_buf: Vec::new(),
            cols,
            rows,
        }
    }

    pub fn set_size(&mut self, cols: u16, rows: u16) {
        self.cols = cols;
        self.rows = rows;
    }

    /// Process incoming Telnet wire bytes. Returns `(plain_terminal_bytes, iac_reply_bytes)`.
    pub fn feed(&mut self, input: &[u8]) -> (Vec<u8>, Vec<u8>) {
        let mut data = Vec::with_capacity(input.len());
        let mut reply = Vec::new();
        for &b in input {
            match self.state {
                IacState::Data => {
                    if b == IAC {
                        self.state = IacState::Iac;
                    } else {
                        data.push(b);
                    }
                }
                IacState::Iac => match b {
                    IAC => {
                        data.push(IAC);
                        self.state = IacState::Data;
                    }
                    DO | DONT | WILL | WONT => {
                        self.state = IacState::Cmd(b);
                    }
                    SB => {
                        self.subneg_buf.clear();
                        self.state = IacState::Subneg;
                    }
                    _ => {
                        self.state = IacState::Data;
                    }
                },
                IacState::Cmd(cmd) => {
                    match (cmd, b) {
                        (DO, OPT_NAWS) => {
                            reply.extend_from_slice(&[IAC, WILL, OPT_NAWS]);
                            reply.extend_from_slice(&build_naws_frame(self.cols, self.rows));
                        }
                        (DO, OPT_TTYPE) => {
                            reply.extend_from_slice(&[IAC, WILL, OPT_TTYPE]);
                        }
                        (DO, OPT_SGA) => {
                            reply.extend_from_slice(&[IAC, WILL, OPT_SGA]);
                        }
                        (DO, opt) => {
                            reply.extend_from_slice(&[IAC, WONT, opt]);
                        }
                        (WILL, OPT_ECHO | OPT_SGA) => {
                            reply.extend_from_slice(&[IAC, DO, b]);
                        }
                        (WILL, opt) => {
                            reply.extend_from_slice(&[IAC, DONT, opt]);
                        }
                        _ => {}
                    }
                    self.state = IacState::Data;
                }
                IacState::Subneg => {
                    if b == IAC {
                        self.state = IacState::SubnegIac;
                    } else if self.subneg_buf.len() < 128 {
                        self.subneg_buf.push(b);
                    }
                }
                IacState::SubnegIac => {
                    if b == SE {
                        // RFC 1091: TTYPE SEND (24, 1) -> TTYPE IS "xterm-256color"
                        if self.subneg_buf.as_slice() == [OPT_TTYPE, 1] {
                            reply.extend_from_slice(&[IAC, SB, OPT_TTYPE, 0]);
                            reply.extend_from_slice(b"xterm-256color");
                            reply.extend_from_slice(&[IAC, SE]);
                        }
                        self.subneg_buf.clear();
                        self.state = IacState::Data;
                    } else if b == IAC {
                        if self.subneg_buf.len() < 128 {
                            self.subneg_buf.push(IAC);
                        }
                        self.state = IacState::Subneg;
                    } else {
                        self.state = IacState::Data;
                    }
                }
            }
        }
        (data, reply)
    }
}

pub fn build_naws_frame(cols: u16, rows: u16) -> Vec<u8> {
    let mut out = vec![IAC, SB, OPT_NAWS];
    for byte in [
        (cols >> 8) as u8,
        (cols & 0xff) as u8,
        (rows >> 8) as u8,
        (rows & 0xff) as u8,
    ] {
        out.push(byte);
        if byte == IAC {
            out.push(IAC);
        }
    }
    out.extend_from_slice(&[IAC, SE]);
    out
}

pub fn normalize_outbound_telnet_bytes(input: &[u8], line_ending: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(input.len() + 4);
    for &b in input {
        if b == IAC {
            out.push(IAC);
            out.push(IAC);
        } else if b == b'\r' {
            match line_ending {
                "LF" => out.push(b'\n'),
                "CR" => out.push(b'\r'),
                _ => out.extend_from_slice(b"\r\n"),
            }
        } else {
            out.push(b);
        }
    }
    out
}

#[allow(clippy::too_many_arguments)]
pub async fn open_telnet_session(
    app: &AppHandle,
    mgr: &SessionManager,
    sid: &str,
    host: &str,
    port: u16,
    label: &str,
    encoding: &str,
    line_ending: &str,
    connect_timeout_secs: u64,
    session_log_mode: &str,
    session_log_dir: &str,
    session_log_auto_filename: bool,
    expect_rules: &str,
) -> Result<(), String> {
    let clean_host = host.trim();
    if clean_host.is_empty() || port == 0 {
        return Err("Telnet 主机地址或端口无效".into());
    }
    let diag = app.try_state::<SessionDiagnostics>();
    if let Some(d) = diag.as_deref() {
        d.start(sid, &format!("telnet://{clean_host}:{port}"), label);
        d.record(sid, "info", "connect", format!("Connecting Telnet to {clean_host}:{port}"), None);
    }

    let timeout = std::time::Duration::from_secs(connect_timeout_secs.clamp(2, 60));
    let stream = match tokio::time::timeout(timeout, TcpStream::connect((clean_host, port))).await {
        Ok(Ok(s)) => s,
        Ok(Err(e)) => {
            let msg = format!("Telnet 连接失败（{clean_host}:{port}）：{e}");
            if let Some(d) = diag.as_deref() {
                d.record(sid, "error", "connect", &msg, None);
                d.finish(sid, "failed", Some(msg.clone()));
            }
            return Err(msg);
        }
        Err(_) => {
            let msg = format!("Telnet 连接超时（{}s）：{clean_host}:{port}", timeout.as_secs());
            if let Some(d) = diag.as_deref() {
                d.record(sid, "error", "connect", &msg, None);
                d.finish(sid, "failed", Some(msg.clone()));
            }
            return Err(msg);
        }
    };
    let _ = stream.set_nodelay(true);

    let (mut reader, mut writer) = stream.into_split();
    let (stdin_tx, mut stdin_rx) = tokio::sync::mpsc::channel::<Vec<u8>>(128);
    let stdin_tx_expect = stdin_tx.clone();
    let (resize_tx, mut resize_rx) = tokio::sync::mpsc::channel::<(u16, u16)>(16);
    let (close_tx, mut close_rx) = tokio::sync::oneshot::channel::<()>();

    let identity = Arc::new(());
    let flow = Arc::new(crate::terminal_flow::Flow::default());
    let codec = Arc::new(Mutex::new(SessionCodec::new(encoding)));
    let codec_reader = codec.clone();
    let target_label = if label.trim().is_empty() {
        format!("Telnet ({clean_host}:{port})")
    } else {
        format!("{label} (telnet://{clean_host}:{port})")
    };

    let session = StreamSession {
        identity: identity.clone(),
        flow: flow.clone(),
        kind: "telnet",
        target_label: target_label.clone(),
        codec,
        stdin_tx,
        resize_tx: Some(resize_tx),
        close_tx: Mutex::new(Some(close_tx)),
    };
    if let Err(boxed) = mgr.insert_stream_session_if_absent(sid.to_string(), session) {
        let (dup, err) = *boxed;
        dup.close();
        return Err(err);
    }
    if let Some(d) = diag.as_deref() {
        d.finish(sid, "connected", Some("Telnet TCP stream open".into()));
    }
    let _ = app.emit(&format!("ready://{sid}"), ());

    let default_log_dir = app
        .path()
        .app_data_dir()
        .unwrap_or_else(|_| std::env::temp_dir().join("conch"));
    let mut logger = SessionFileLogger::open(
        session_log_mode,
        session_log_dir,
        session_log_auto_filename,
        label,
        sid,
        &default_log_dir,
    )
    .ok()
    .flatten();

    let app2 = app.clone();
    let sid2 = sid.to_string();
    let term_event = format!("term://{sid}");
    let exit_event = format!("exit://{sid}");
    let line_ending_owned = crate::store::normalize_telnet_line_ending(line_ending);
    let mut expect_runner = crate::expect_engine::ExpectRunner::from_json(expect_rules);

    tauri::async_runtime::spawn(async move {
        let mut parser = TelnetParser::new(80, 24);
        let mut buf = [0u8; 8192];
        let mut reason = "closed";
        loop {
            tokio::select! {
                _ = &mut close_rx => {
                    reason = "closed";
                    break;
                }
                maybe_in = stdin_rx.recv() => {
                    let Some(bytes) = maybe_in else { break; };
                    let wire = normalize_outbound_telnet_bytes(&bytes, &line_ending_owned);
                    if writer.write_all(&wire).await.is_err() {
                        reason = "disconnected";
                        break;
                    }
                }
                maybe_sz = resize_rx.recv() => {
                    if let Some((cols, rows)) = maybe_sz {
                        parser.set_size(cols, rows);
                        let frame = build_naws_frame(cols, rows);
                        let _ = writer.write_all(&frame).await;
                    }
                }
                read_res = reader.read(&mut buf) => {
                    match read_res {
                        Ok(0) => {
                            reason = "closed";
                            break;
                        }
                        Ok(n) => {
                            let (plain, reply) = parser.feed(&buf[..n]);
                            if !reply.is_empty() {
                                let _ = writer.write_all(&reply).await;
                            }
                            if !plain.is_empty() {
                                let decoded = codec_reader
                                    .lock()
                                    .map(|mut c| c.decode_output(&plain))
                                    .unwrap_or(plain);
                                let log_bytes: Vec<u8> = if let Some(exp) = expect_runner.as_mut() {
                                    let text_lossy = String::from_utf8_lossy(&decoded);
                                    let actions = exp.feed(&text_lossy);
                                    if !actions.is_empty() {
                                        for act in actions {
                                            let tx_clone = stdin_tx_expect.clone();
                                            tokio::spawn(async move {
                                                if act.delay_ms > 0 {
                                                    tokio::time::sleep(std::time::Duration::from_millis(act.delay_ms)).await;
                                                }
                                                let _ = tx_clone.send(act.payload).await;
                                            });
                                        }
                                    }
                                    exp.redact_secrets(&text_lossy).into_bytes()
                                } else {
                                    decoded.clone()
                                };
                                if let Some(l) = logger.as_mut() {
                                    l.write_chunk(&log_bytes);
                                }
                                if let Some(r) = app2.try_state::<crate::recording::Recordings>() {
                                    r.output(&sid2, &log_bytes);
                                }
                                let mut failed = false;
                                for chunk in decoded.chunks(16 * 1024) {
                                    let Some(end) = flow.reserve(chunk.len()).await else {
                                        failed = true;
                                        break;
                                    };
                                    let b64 = base64::engine::general_purpose::STANDARD.encode(chunk);
                                    if app2
                                        .emit(&term_event, serde_json::json!({"data": b64, "epoch": flow.epoch, "end": end}))
                                        .is_err()
                                    {
                                        failed = true;
                                        break;
                                    }
                                }
                                if failed {
                                    break;
                                }
                            }
                        }
                        Err(_) => {
                            reason = "disconnected";
                            break;
                        }
                    }
                }
            }
        }
        let _ = writer.shutdown().await;
        if !app2.state::<SessionManager>().reap_stream(&sid2, &identity) {
            return;
        }
        if let Some(d) = app2.try_state::<SessionDiagnostics>() {
            d.finish(&sid2, reason, None);
        }
        let _ = app2.emit(&exit_event, serde_json::json!({ "code": Option::<i32>::None, "reason": reason }));
        if let Some(r) = app2.try_state::<crate::recording::Recordings>() {
            let _ = r.stop(&sid2);
        }
    });

    Ok(())
}
