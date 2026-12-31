//! Terminal IDs are never MCP capabilities. Each explicit approval creates a fresh
//! handle, bound to one confirmed Koko session until user input or disconnect.
use crate::pty::{
    bastion_exec::{self, BastionTap, PtyByteWriter},
    ExecResult,
};
use std::{
    collections::HashMap,
    future::Future,
    pin::Pin,
    sync::{Arc, LazyLock, Mutex},
};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

pub(crate) struct GrantInfo {
    pub sid: String,
    pub label: String,
    pub env: String,
}
struct Grant {
    sid: String,
    env: String,
    revoked: CancellationToken,
}
impl Drop for Grant {
    fn drop(&mut self) {
        self.revoked.cancel();
    }
}

struct Live {
    terminal: Arc<Terminal>,
    grant: Option<Grant>,
}

static LIVE: LazyLock<Mutex<HashMap<String, Live>>> = LazyLock::new(Mutex::default);

pub(super) struct Terminal {
    label: String,
    tap: BastionTap,
    serial: Arc<tokio::sync::Mutex<()>>,
    tx: mpsc::Sender<PendingInput>,
    on_revoke: Box<dyn Fn() + Send + Sync>,
}

pub(super) struct PendingInput {
    pub data: Vec<u8>,
    revoked: CancellationToken,
    cancelled: CancellationToken,
}

impl PendingInput {
    pub fn allowed(&self) -> bool {
        !self.revoked.is_cancelled() && !self.cancelled.is_cancelled()
    }
}

impl Terminal {
    pub fn new(
        label: String,
        on_revoke: impl Fn() + Send + Sync + 'static,
    ) -> (Arc<Self>, mpsc::Receiver<PendingInput>) {
        let (tx, rx) = mpsc::channel(1);
        (
            Arc::new(Self {
                label,
                tap: Default::default(),
                serial: Default::default(),
                tx,
                on_revoke: Box::new(on_revoke),
            }),
            rx,
        )
    }

    // 只有收到并核对 TERMINAL_SESSION 后，才允许用户在远程 Shell 授权。
    pub fn ready(self: &Arc<Self>, sid: &str) -> Result<(), String> {
        let mut live = LIVE.lock().map_err(|_| "JMS_CLOSED")?;
        if live.contains_key(sid) {
            return Err("JMS_BUSY".into());
        }
        live.insert(
            sid.to_string(),
            Live {
                terminal: self.clone(),
                grant: None,
            },
        );
        Ok(())
    }

    pub fn close(self: &Arc<Self>, sid: &str) {
        if let Ok(mut live) = LIVE.lock() {
            if live
                .get(sid)
                .is_some_and(|l| Arc::ptr_eq(&l.terminal, self))
            {
                live.remove(sid);
            }
        }
    }

    pub fn receive(&self, bytes: &[u8]) {
        if let Ok(tap) = self.tap.lock() {
            if let Some(tx) = tap.as_ref() {
                let _ = tx.send(String::from_utf8_lossy(bytes).into_owned());
            }
        }
    }

    pub fn revoke(&self, expected: Option<&str>) {
        let removed = LIVE.lock().ok().and_then(|mut live| {
            let entry = live
                .values_mut()
                .find(|l| std::ptr::eq(&*l.terminal, self))?;
            let grant = entry.grant.as_ref()?;
            if expected.is_some_and(|id| id != grant.sid) {
                return None;
            }
            entry.grant.take()
        });
        if removed.is_some() {
            drop(removed);
            (self.on_revoke)();
        }
    }
}

pub(super) fn set_grant(sid: &str, env: Option<String>) -> Result<(), String> {
    let mut live = LIVE.lock().map_err(|_| "JMS_CLOSED")?;
    let entry = live.get_mut(sid).ok_or("JMS_WAITING")?;
    entry.grant = match env {
        None => None,
        Some(env) if matches!(env.as_str(), "prod" | "staging" | "dev") => {
            if entry.terminal.tx.is_closed() {
                return Err("JMS_CLOSED".into());
            }
            Some(Grant {
                sid: format!(
                    "jms:{}",
                    bastion_exec::generate_nonce().map_err(|_| "JMS_CLOSED")?
                ),
                env,
                revoked: CancellationToken::new(),
            })
        }
        _ => return Err("JMS_SCOPE".into()),
    };
    Ok(())
}

pub(crate) fn list_grants() -> Vec<GrantInfo> {
    let Ok(live) = LIVE.lock() else {
        return Vec::new();
    };
    live.values()
        .filter_map(|entry| {
            let grant = entry.grant.as_ref()?;
            if entry.terminal.tx.is_closed() {
                return None;
            }
            Some(GrantInfo {
                sid: grant.sid.clone(),
                label: entry.terminal.label.clone(),
                env: grant.env.clone(),
            })
        })
        .collect()
}

struct Writer {
    terminal: Arc<Terminal>,
    revoked: CancellationToken,
    cancelled: CancellationToken,
}

impl PtyByteWriter for Writer {
    fn write_bytes<'a>(
        &'a self,
        data: &'a [u8],
    ) -> Pin<Box<dyn Future<Output = Result<(), String>> + Send + 'a>> {
        Box::pin(async move {
            // Koko 以 CR 识别交互式回车，触发命令审核及审计。只替换包装器末尾的 LF。
            let mut data = data.strip_suffix(b"\n").ok_or("JMS_PROTOCOL")?.to_vec();
            data.push(b'\r');
            let pending = PendingInput {
                data,
                revoked: self.revoked.clone(),
                cancelled: self.cancelled.clone(),
            };
            if !pending.allowed() {
                return Err("JMS_SCOPE".into());
            }
            self.terminal
                .tx
                .send(pending)
                .await
                .map_err(|_| "JMS_CLOSED".into())
        })
    }
}

// 请求端可能在等待回包时断开。无法确认已回到 Shell 的会话必须重新授权。
struct ExecutionGuard<'a> {
    terminal: &'a Terminal,
    grant: &'a str,
    completed: bool,
}

impl Drop for ExecutionGuard<'_> {
    fn drop(&mut self) {
        if !self.completed {
            self.terminal.revoke(Some(self.grant));
        }
    }
}

// Only mcp::jumpserver calls this after the user's current policy and session
// environment have been checked. The transport rechecks the grant before writing.
pub(crate) async fn exec_readonly(
    sid: &str,
    cmd: &str,
    timeout_secs: u64,
    cancel: &CancellationToken,
) -> Result<ExecResult, String> {
    let writer = LIVE
        .lock()
        .map_err(|_| "JMS_CLOSED")?
        .values()
        .find_map(|entry| {
            let grant = entry.grant.as_ref()?;
            (grant.sid == sid).then(|| Writer {
                terminal: entry.terminal.clone(),
                revoked: grant.revoked.clone(),
                cancelled: cancel.child_token(),
            })
        })
        .ok_or("JMS_SCOPE")?;
    let terminal = &writer.terminal;
    // Future cancellation must invalidate any byte buffer still waiting for the socket.
    let mut execution = ExecutionGuard {
        terminal,
        grant: sid,
        completed: false,
    };
    let _cancel_pending = writer.cancelled.clone().drop_guard();
    let execute = bastion_exec::exec_via_single_pty_with_writer(
        &writer,
        &terminal.serial,
        &terminal.tap,
        cmd,
        timeout_secs.clamp(1, 25),
        &writer.cancelled,
    );
    let result = tokio::select! {
        biased;
        _ = writer.revoked.cancelled() => return Err("JMS_SCOPE".into()),
        result = execute => result,
    };
    execution.completed = matches!(&result, Ok(r) if !r.interrupted && r.code.is_some());
    result
}
