use base64::Engine;
use portable_pty::{CommandBuilder, MasterPty, PtySize};
use std::collections::{HashMap, VecDeque};
use std::io::{Read, Write};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
};
use tauri::{AppHandle, Emitter, Manager};
use tokio::io::AsyncReadExt;
use tokio_util::sync::CancellationToken;
use tokio_util::task::{task_tracker::TaskTrackerToken, TaskTracker};

pub(crate) mod bastion_exec;
mod kube_ws;
pub mod profiles;
mod ssh_exec;
pub use kube_ws::KubeWsSession;

pub(crate) fn classify_liveness_probe_public(
    result: Result<Result<(), russh::Error>, tokio::time::error::Elapsed>,
) -> bool {
    ssh_exec::classify_liveness_probe(result)
}

pub(crate) async fn exec_local_for_mcp(
    cmd: &str,
    timeout_secs: u64,
    cancel: &CancellationToken,
) -> Result<(String, Option<i32>, bool, bool), String> {
    ssh_exec::exec_local(cmd, timeout_secs, cancel).await
}

fn validate_connection_identity(host: &crate::store::Host, expected: Option<&str>) -> Result<(), String> {
    if let Some(expected) = expected {
        let actual = serde_json::json!([host.host, host.port, host.username, host.jump_host_id]);
        if serde_json::from_str::<serde_json::Value>(expected).ok().as_ref() != Some(&actual) {
            return Err("原主机连接身份已变化，请从主机列表重新连接；未读取凭据或发送命令".into());
        }
    }
    Ok(())
}

pub struct SessionManager {
    sessions: Mutex<HashMap<String, SessionEntry>>,
    executions: Mutex<HashMap<(String, String), CancellationToken>>,
    session_health: Mutex<HashMap<String, crate::mcp::SessionHealthRecord>>,
    tool_terminals: TaskTracker,
    pub(crate) kube_terminal_startups: crate::kube::streams::Streams,
}

/// 会话条目：本地 PTY、SSH 交互通道、共享 SSH 通道的容器 Exec 终端、kube-rs WebSocket 容器终端，或 Telnet/串口流终端。
#[allow(clippy::large_enum_variant)]
pub enum SessionEntry {
    Local(LocalSession),
    Ssh(SshSession),
    SshExec(SshExecSession),
    KubeWs(KubeWsSession),
    Stream(StreamSession),
}

pub struct StreamSession {
    pub identity: Arc<()>,
    pub flow: Arc<crate::terminal_flow::Flow>,
    pub kind: &'static str, // "telnet" | "serial" | "jumpserver"
    pub target_label: String,
    pub codec: Arc<Mutex<crate::session_diagnostics::SessionCodec>>,
    pub stdin_tx: tokio::sync::mpsc::Sender<Vec<u8>>,
    pub resize_tx: Option<tokio::sync::mpsc::Sender<(u16, u16)>>,
    pub close_tx: Mutex<Option<tokio::sync::oneshot::Sender<()>>>,
}

impl Drop for StreamSession {
    fn drop(&mut self) {
        self.flow.close();
        if let Ok(mut tx) = self.close_tx.lock() {
            if let Some(sender) = tx.take() {
                let _ = sender.send(());
            }
        }
    }
}

impl StreamSession {
    pub fn close(self) {
        self.flow.close();
        if let Ok(mut tx) = self.close_tx.lock() {
            if let Some(sender) = tx.take() {
                let _ = sender.send(());
            }
        }
    }
}

pub struct SshExecSession {
    identity: Arc<()>,
    flow: Arc<crate::terminal_flow::Flow>,
    pub label: String,
    pub writer: Arc<russh::ChannelWriteHalf<russh::client::Msg>>,
}

impl Drop for SshExecSession {
    fn drop(&mut self) {
        self.flow.close();
    }
}

impl SshExecSession {
    /// 只关闭该子通道，绝不断开父 SSH 连接。
    pub async fn close(self) -> Result<(), String> {
        self.flow.close();
        let _ = self.writer.close().await;
        Ok(())
    }
}

impl SessionEntry {
    // 消费所有权：Local 的 Child::kill/wait 需要 &mut，只能由 remove 出来的
    // owned 值调用；Ssh 的 close 是异步 IO，由 async 命令 .await。
    pub async fn close(self) -> Result<(), String> {
        match self {
            SessionEntry::Local(mut s) => tauri::async_runtime::spawn_blocking(move || s.close())
                .await.map_err(|e| e.to_string())?,
            SessionEntry::Ssh(s) => s.close().await,
            SessionEntry::SshExec(s) => s.close().await,
            SessionEntry::KubeWs(s) => { s.close(); Ok(()) }
            SessionEntry::Stream(s) => { s.close(); Ok(()) }
        }
    }
}

pub struct LocalSession {
    interactive_only: bool,
    identity: Arc<()>,
    input: Arc<LocalInput>,
    flow: Arc<crate::terminal_flow::Flow>,
    master: Arc<Mutex<Box<dyn MasterPty + Send>>>,
    writer: Arc<tokio::sync::Mutex<Box<dyn Write + Send>>>,
    child: Box<dyn portable_pty::Child + Send>,
    window_terminal: Option<Arc<Mutex<WindowTerminal>>>,
    completion: Option<tokio::sync::oneshot::Sender<()>>,
    _command_files: Option<tempfile::TempDir>,
    _tool_terminal: Option<TaskTrackerToken>,
}

#[derive(Clone, serde::Serialize)]
pub(crate) struct KubeTerminalTarget {
    pub scope: crate::kube::Scope,
    pub pod: crate::kube::PodRef,
    pub container: String,
    pub tool: &'static str,
    #[serde(rename = "nodeShell", skip_serializing_if = "Option::is_none")]
    pub node_shell: Option<crate::kube::node_shell::Terminal>,
}

pub(crate) struct WindowTerminalStart<'a> {
    pub owner: &'a str,
    pub target: Option<KubeTerminalTarget>,
    pub completion: Option<tokio::sync::oneshot::Sender<()>>,
}

pub(super) struct WindowTerminal {
    pub(super) owner: String,
    pub(super) target: Option<KubeTerminalTarget>,
    pub(super) output: VecDeque<u8>,
    pub(super) end: u64,
}

impl WindowTerminal {
    pub(super) fn append(&mut self, end: u64, bytes: &[u8]) {
        const LIMIT: usize = 512 * 1024;
        let excess = (self.output.len() + bytes.len()).saturating_sub(LIMIT);
        self.output.drain(..excess);
        self.output.extend(bytes);
        self.end = end;
    }
}

#[derive(serde::Serialize)]
pub(crate) struct TerminalReplay {
    data: String,
    epoch: u64,
    end: u64,
    clipped: bool,
}

struct LocalInput {
    last_write: Mutex<std::time::Instant>,
    #[cfg(target_os = "macos")]
    resize_generation: std::sync::atomic::AtomicU64,
}
impl Default for LocalInput {
    fn default() -> Self {
        Self {
            last_write: Mutex::new(std::time::Instant::now()),
            #[cfg(target_os = "macos")]
            resize_generation: std::sync::atomic::AtomicU64::new(0),
        }
    }
}

impl LocalSession {
    fn close(&mut self) -> Result<(), String> {
        self.flow.close();
        #[cfg(unix)]
        if self.interactive_only {
            if let Some(pid) = self.child.process_id() {
                // portable-pty starts the terminal leader in its own session.
                kill_local_process_group(pid);
            }
        }
        #[cfg(windows)]
        if let Some(pid) = self.child.process_id() {
            kill_windows_process_tree(pid);
        }
        let _ = self.child.kill();
        let _ = self.child.wait(); // 回收子进程，避免 zombie
        Ok(())
    }
}

#[cfg(unix)]
pub(crate) fn kill_local_process_group(pid: u32) {
    if let Ok(pid @ 2..) = libc::pid_t::try_from(pid) {
        unsafe { libc::kill(-pid, libc::SIGKILL); }
    }
}

#[cfg(windows)]
pub(crate) fn windows_taskkill_args(pid: u32) -> Option<[String; 4]> {
    (pid > 0).then(|| ["/PID".into(), pid.to_string(), "/T".into(), "/F".into()])
}

#[cfg(windows)]
pub(crate) fn kill_windows_process_tree(pid: u32) {
    let Some(args) = windows_taskkill_args(pid) else {
        return;
    };
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let _ = std::process::Command::new("taskkill")
        .args(args)
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
}

/// Mosh UDP roaming terminal transport attached to an `SshSession` while the
/// verified `russh` handle remains active for SFTP/SCP, HostStatus metrics,
/// tunnels, and Agent exec.
pub enum MoshTransport {
    /// Built-in zero-install pure-Rust Mosh SSP engine (`conch-mosh`).
    Native(conch_mosh::MoshHandle),
    /// Escape-hatch external `mosh-client` child PTY (only when `CONCH_MOSH_CLIENT` is set).
    ExternalPty {
        master: Arc<Mutex<Box<dyn MasterPty + Send>>>,
        writer: Arc<tokio::sync::Mutex<Box<dyn Write + Send>>>,
        child: Mutex<Box<dyn portable_pty::Child + Send>>,
    },
}

fn close_external_mosh_child(child: &Mutex<Box<dyn portable_pty::Child + Send>>) {
    if let Ok(mut child) = child.lock() {
        #[cfg(unix)]
        if let Some(pid) = child.process_id() {
            kill_local_process_group(pid);
        }
        #[cfg(windows)]
        if let Some(pid) = child.process_id() {
            kill_windows_process_tree(pid);
        }
        let _ = child.kill();
        let _ = child.wait();
    }
}

/// SSH 会话：russh 0.63 的 `Handle` 未实现 Clone（内含 UnboundedReceiver），
/// 故整体 Arc 化以便在 sessions 锁外分发；写侧用 `Channel::split()` 拆出的写半——
/// `data`/`window_change`/`close` 均为 `&self`，Arc 包装以便在 sessions 锁外分发。
/// M3 Task 3：exec 需锁外取 `&Handle` 开独立 exec 通道，故 handle 同样 Arc 化
/// （`channel_open_session`/`disconnect` 均为 `&self`，Arc 不阻碍既有用法）。
pub struct SshSession {
    identity: Arc<()>,
    flow: Arc<crate::terminal_flow::Flow>,
    pub host_id: i64,
    pub login_username: String,
    pub login_host: String,
    pub login_port: u16,
    pub target_label: String,
    pub trust_scope: String,
    pub persistent: Option<String>,
    pub persistence_scope: String,
    pub sftp_user: Option<String>,
    pub file_transfer_mode: String,
    pub active_file_transport: Arc<Mutex<crate::sftp::FileTransportState>>,
    pub handle: Arc<russh::client::Handle<crate::ssh::SshHandler>>,
    pub remote_forwards: crate::ssh::RemoteForwardRegistry,
    pub mosh: Option<MoshTransport>,
    pub writer: Option<Arc<russh::ChannelWriteHalf<russh::client::Msg>>>,
    pub bastion_single_pty: bool,
    /// Execute AI Agent / MCP tool commands inside this session's interactive PTY shell
    /// (inheriting same-host `su`/`sudo -i` account switches).
    pub follow_interactive_shell: Arc<AtomicBool>,
    /// True once the user explicitly clicked the per-tab toggle pill so auto-sync respects manual choice.
    pub follow_shell_manual_override: Arc<AtomicBool>,
    /// Last detected prompt username inside the interactive terminal.
    pub shell_prompt_user: Arc<Mutex<Option<String>>>,
    pub bastion_lock: Arc<tokio::sync::Mutex<()>>,
    pub bastion_tap: bastion_exec::BastionTap,
    pub codec: Arc<Mutex<crate::session_diagnostics::SessionCodec>>,
    pub jump_handles: Vec<Arc<russh::client::Handle<crate::ssh::SshHandler>>>,
    pub local_cmd_pre_disconnect: String,
}

impl Drop for SshSession {
    fn drop(&mut self) {
        self.flow.close();
        if let Some(MoshTransport::Native(ref mosh_handle)) = self.mosh {
            mosh_handle.close();
        }
        if Arc::strong_count(&self.handle) <= 1 {
            self.remote_forwards.clear_all();
        }
        if let Ok(mut tap) = self.bastion_tap.lock() {
            *tap = None;
        }
    }
}

impl SshSession {
    /// 先执行断开前本地钩子，再礼貌关闭通道；仅当本会话是底层 SSH Handle 的最后持有者时才断开整条连接
    /// （保护通过 `session_clone_ssh` 复用的兄弟终端不被误断）。
    pub async fn close(mut self) -> Result<(), String> {
        self.flow.close();
        let pre_disc = self.local_cmd_pre_disconnect.trim().to_string();
        if !pre_disc.is_empty() {
            let _ = crate::session_diagnostics::run_local_hook(&pre_disc, "pre_disconnect", "", None).await;
        }
        if let Some(mosh) = self.mosh.take() {
            match mosh {
                MoshTransport::Native(mosh_handle) => mosh_handle.close(),
                MoshTransport::ExternalPty { child, .. } => {
                    let _ = tauri::async_runtime::spawn_blocking(move || {
                        close_external_mosh_child(&child);
                    })
                    .await;
                }
            }
        }
        if let Some(writer) = self.writer.take() {
            let _ = writer.close().await;
        }
        // Only disconnect the underlying SSH transport if no cloned sibling sessions share it.
        if Arc::strong_count(&self.handle) <= 1 {
            let _ = self
                .handle
                .disconnect(russh::Disconnect::ByApplication, "", "en")
                .await;
            for jh in self.jump_handles.drain(..).rev() {
                if Arc::strong_count(&jh) <= 1 {
                    let _ = jh
                        .disconnect(russh::Disconnect::ByApplication, "", "en")
                        .await;
                }
            }
        }
        Ok(())
    }
}

/// M3 Task 3：Agent 独立执行通道的结果载荷。
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ExecResult {
    pub output: String,
    /// 进程退出码；被信号杀死（本地）或远端未报告（SSH）时为 None
    pub code: Option<i32>,
    pub duration_ms: u64,
    pub truncated: bool,
    #[serde(default)]
    pub interrupted: bool,
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
async fn local_process_directory(pid: u32) -> Option<String> {
    #[cfg(target_os = "linux")]
    { std::fs::read_link(format!("/proc/{pid}/cwd")).ok()?.into_os_string().into_string().ok() }
    #[cfg(target_os = "macos")]
    {
        let mut command = tokio::process::Command::new("/usr/sbin/lsof");
        command.args(["-a", "-p", &pid.to_string(), "-d", "cwd", "-F0n"])
            .kill_on_drop(true).stdin(std::process::Stdio::null());
        let output = tokio::time::timeout(std::time::Duration::from_secs(2), command.output()).await.ok()?.ok()?;
        if !output.status.success() { return None; }
        output.stdout.split(|b| *b == 0).find_map(|field| field.strip_prefix(b"n/"))
            .and_then(|path| String::from_utf8([b"/", path].concat()).ok())
    }
}

impl Default for SessionManager {
    fn default() -> Self {
        Self::new()
    }
}

impl SessionManager {
    pub fn new() -> Self {
        Self {
            sessions: Mutex::new(HashMap::new()),
            executions: Mutex::new(HashMap::new()),
            session_health: Mutex::new(HashMap::new()),
            tool_terminals: TaskTracker::new(),
            kube_terminal_startups: crate::kube::streams::Streams::default(),
        }
    }

    pub(crate) fn record_session_ok(&self, sid: &str, _host_id: i64) {
        if let Ok(mut map) = self.session_health.lock() {
            map.entry(sid.to_string()).or_default().record_ok();
        }
    }

    pub(crate) fn record_session_error(&self, sid: &str, _host_id: i64, err: &str) {
        if let Ok(mut map) = self.session_health.lock() {
            map.entry(sid.to_string()).or_default().record_error(err);
        }
    }

    pub(crate) fn session_host_id(&self, sid: &str) -> i64 {
        self.sessions
            .lock()
            .ok()
            .and_then(|s| match s.get(sid) {
                Some(SessionEntry::Ssh(ssh)) => Some(ssh.host_id),
                _ => None,
            })
            .unwrap_or(0)
    }

    /// Lightweight concurrent liveness probe for MCP `conch_list_sessions(probe=true)`.
    /// Updates per-session `session_health` without forcibly closing interactive tabs.
    pub(crate) async fn probe_mcp_sessions(&self, target_sids: &[String]) {
        struct ProbeTarget {
            sid: String,
            host_id: i64,
            handle: Arc<russh::client::Handle<crate::ssh::SshHandler>>,
            jump_handles: Vec<Arc<russh::client::Handle<crate::ssh::SshHandler>>>,
            bastion_single_pty: bool,
            is_mosh: bool,
        }
        let targets: Vec<ProbeTarget> = {
            let Ok(sessions) = self.sessions.lock() else {
                return;
            };
            sessions
                .iter()
                .filter_map(|(sid, entry)| match entry {
                    SessionEntry::Ssh(s) => {
                        let host_sid = format!("host:{}", s.host_id);
                        let alias_prefix = s
                            .target_label
                            .split(" (")
                            .next()
                            .unwrap_or(&s.target_label)
                            .trim();
                        let host_only = s
                            .target_label
                            .rsplit_once('@')
                            .map(|(_, r)| {
                                let trimmed = r.trim_end_matches(')');
                                trimmed.rsplit_once(':').map(|(h, _)| h).unwrap_or(trimmed)
                            })
                            .unwrap_or("");
                        if !target_sids.is_empty()
                            && !target_sids.iter().any(|t| {
                                let q = t.trim();
                                q.eq_ignore_ascii_case(sid)
                                    || q.eq_ignore_ascii_case(&host_sid)
                                    || q.eq_ignore_ascii_case(alias_prefix)
                                    || q.eq_ignore_ascii_case(&s.target_label)
                                    || (!host_only.is_empty() && q.eq_ignore_ascii_case(host_only))
                            })
                        {
                            return None;
                        }
                        Some(ProbeTarget {
                            sid: sid.clone(),
                            host_id: s.host_id,
                            handle: s.handle.clone(),
                            jump_handles: s.jump_handles.clone(),
                            bastion_single_pty: s.bastion_single_pty,
                            is_mosh: s.mosh.is_some(),
                        })
                    }
                    _ => None,
                })
                .collect()
        };
        let futs = targets.into_iter().map(|t| async move {
            if t.is_mosh {
                self.record_session_ok(&t.sid, t.host_id);
                return;
            }
            if t.handle.is_closed() || t.jump_handles.iter().any(|h| h.is_closed()) {
                self.record_session_error(
                    &t.sid,
                    t.host_id,
                    "SSH 传输通道已关闭（VPN/网络中断或远端断开）",
                );
                return;
            }
            if t.bastion_single_pty {
                // Single-PTY bastions reject or drop on secondary channels; transport handle is open.
                self.record_session_ok(&t.sid, t.host_id);
                return;
            }
            let probe = tokio::time::timeout(std::time::Duration::from_secs(3), async {
                let ch = t.handle.channel_open_session().await?;
                let _ = ch.close().await;
                Ok::<(), russh::Error>(())
            })
            .await;
            if ssh_exec::classify_liveness_probe(probe) {
                self.record_session_ok(&t.sid, t.host_id);
            } else {
                self.record_session_error(
                    &t.sid,
                    t.host_id,
                    "SSH 活性探测失败或超时（网络/VPN 可能已断开）",
                );
            }
        });
        futures_util::future::join_all(futs).await;
    }

    pub fn acknowledge_output(&self,sid:&str,epoch:u64,end:u64) {
        if let Ok(sessions)=self.sessions.lock(){match sessions.get(sid){Some(SessionEntry::Local(s))=>s.flow.acknowledge(epoch,end),Some(SessionEntry::Ssh(s))=>s.flow.acknowledge(epoch,end),Some(SessionEntry::SshExec(s))=>s.flow.acknowledge(epoch,end),Some(SessionEntry::KubeWs(s))=>s.flow.acknowledge(epoch,end),Some(SessionEntry::Stream(s))=>s.flow.acknowledge(epoch,end),None=>{}}}
    }
    pub fn set_encoding(&self, sid: &str, encoding: &str) -> Result<String, String> {
        let sessions = self.sessions.lock().map_err(|e| e.to_string())?;
        match sessions.get(sid) {
            Some(SessionEntry::Ssh(s)) => s.codec.lock().map_err(|e| e.to_string())?.set_encoding(encoding),
            Some(SessionEntry::Stream(s)) => s.codec.lock().map_err(|e| e.to_string())?.set_encoding(encoding),
            Some(_) => crate::store::validate_encoding(encoding),
            None => Err("会话已结束".into()),
        }
    }
    pub fn insert_stream_session_if_absent(&self, sid: String, session: StreamSession) -> Result<(), Box<(StreamSession, String)>> {
        let mut sessions = match self.sessions.lock() {
            Ok(g) => g,
            Err(e) => return Err(Box::new((session, e.to_string()))),
        };
        if sessions.contains_key(&sid) {
            return Err(Box::new((session, format!("session already exists: {sid}"))));
        }
        sessions.insert(sid, SessionEntry::Stream(session));
        Ok(())
    }
    pub fn reap_stream(&self, sid: &str, identity: &Arc<()>) -> bool {
        self.reap(sid, identity)
    }
    pub fn has_sessions(&self) -> bool { self.sessions.lock().map(|s|!s.is_empty()).unwrap_or(true) }
    pub fn session_labels(&self) -> Result<Vec<(String, String)>, String> {
        Ok(self.sessions.lock().map_err(|e| e.to_string())?.iter().map(|(id, entry)| (id.clone(), match entry {
            SessionEntry::Local(_) => "本地终端".into(),
            SessionEntry::Ssh(s) => s.target_label.clone(),
            SessionEntry::SshExec(s) => s.label.clone(),
            SessionEntry::KubeWs(_) => "容器终端".into(),
            SessionEntry::Stream(s) => s.target_label.clone(),
        })).collect())
    }
    pub fn mcp_sessions(&self) -> Result<Vec<crate::mcp::McpSessionInfo>, String> {
        let now_ms = crate::mcp::now_epoch_ms();
        let health_map = self
            .session_health
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default();
        let mut out = Vec::new();
        for (id, entry) in self.sessions.lock().map_err(|e| e.to_string())?.iter() {
            match entry {
                SessionEntry::Local(s) if !s.interactive_only => {
                    let health = health_map.get(id);
                    out.push(crate::mcp::McpSessionInfo {
                        sid: id.clone(),
                        kind: "local".into(),
                        host_id: 0,
                        label: "本地终端".into(),
                        username: String::new(),
                        host: String::new(),
                        port: 0,
                        exec_mode: "local_exec".into(),
                        shell_prompt_user: None,
                        config_stale: false,
                        persistent: false,
                        env: String::new(),
                        status: "connected".into(),
                        status_label: "已连接".into(),
                        verified: true,
                        has_session: true,
                        can_execute: Some(true),
                        execution_status: "ready".into(),
                        execution_blocker: None,
                        connection_mode: "local_terminal".into(),
                        last_ok_at: health.and_then(|h| h.last_ok_at.clone()),
                        last_error: health.and_then(|h| h.last_error.clone()),
                        last_error_at: health.and_then(|h| h.last_error_at.clone()),
                    });
                }
                SessionEntry::Local(_) | SessionEntry::SshExec(_) | SessionEntry::KubeWs(_) | SessionEntry::Stream(_) => {}
                SessionEntry::Ssh(s) => {
                    let transport_alive = !s.handle.is_closed()
                        && !s.jump_handles.iter().any(|h| h.is_closed());
                    let use_interactive_pty = (s.bastion_single_pty
                        || s.follow_interactive_shell.load(Ordering::Relaxed))
                        && s.writer.is_some();
                    let shell_prompt_user = s
                        .shell_prompt_user
                        .lock()
                        .ok()
                        .and_then(|g| g.clone());
                    // Strictly isolate each desktop tab's health to its own `sid` so a dead
                    // tab for the same host can never poison a freshly connected tab.
                    let health = health_map.get(id);
                    let mut info = crate::mcp::McpSessionInfo {
                        sid: id.clone(),
                        kind: "ssh".into(),
                        host_id: s.host_id,
                        label: s.target_label.clone(),
                        username: s.login_username.clone(),
                        host: s.login_host.clone(),
                        port: s.login_port,
                        exec_mode: if use_interactive_pty {
                            "interactive_pty".into()
                        } else {
                            "ssh_exec".into()
                        },
                        shell_prompt_user,
                        config_stale: false,
                        persistent: s.persistent.is_some(),
                        env: String::new(),
                        status: "unverified".into(),
                        status_label: "未验证".into(),
                        verified: false,
                        has_session: transport_alive,
                        can_execute: None,
                        execution_status: "unverified".into(),
                        execution_blocker: None,
                        connection_mode: "desktop_terminal".into(),
                        last_ok_at: None,
                        last_error: None,
                        last_error_at: None,
                    };
                    info.apply_health(Some(transport_alive), health, now_ms);
                    out.push(info);
                }
            }
        }
        out.sort_by(|a, b| a.kind.cmp(&b.kind).then(a.label.cmp(&b.label)).then(a.sid.cmp(&b.sid)));
        Ok(out)
    }
    pub fn has_executions(&self) -> bool { self.executions.lock().map(|s| !s.is_empty()).unwrap_or(true) }

    pub fn ensure_session(&self, sid: &str) -> Result<(), String> {
        if self.sessions.lock().map_err(|e| e.to_string())?.contains_key(sid) { Ok(()) }
        else { Err("会话已结束".into()) }
    }

    /// Read only the foreground local shell's cwd, never another host or background job.
    pub async fn local_directory(&self, sid: &str) -> Result<Option<String>, String> {
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        {
            let current = || -> Option<(u32, Arc<()>)> {
                let (pid, master, identity) = {
                    let sessions = self.sessions.lock().ok()?;
                    let SessionEntry::Local(s) = sessions.get(sid)? else { return None };
                    if s.interactive_only { return None; }
                    (s.child.process_id()?, s.master.clone(), s.identity.clone())
                };
                // Resize/ConPTY operations may stall. A best-effort cwd lookup must
                // never hold the global session map while waiting for that device.
                let foreground = master.try_lock().ok()?.process_group_leader()? as u32;
                (foreground == pid).then_some((pid, identity))
            };
            let Some((pid, identity)) = current() else { return Ok(None) };
            let path = local_process_directory(pid).await;
            // A reconnect, nested SSH or running command invalidates the observation.
            Ok(path.filter(|_| current().is_some_and(|(new_pid, new_identity)|
                new_pid == pid && Arc::ptr_eq(&identity, &new_identity))))
        }
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        { let _ = sid; Ok(None) }
    }

    pub fn open_local(&self, app: &AppHandle, sid: &str) -> Result<(), String> {
        self.open_local_with_profile(app, sid, None, None, None)
    }

    pub fn open_local_with_profile(
        &self,
        app: &AppHandle,
        sid: &str,
        profile_shell: Option<&str>,
        profile_args: Option<&[String]>,
        cwd: Option<&str>,
    ) -> Result<(), String> {
        let raw_args = profile_args.unwrap_or(&[]);
        let (shell, args, resolved_cwd) = match profile_shell.map(str::trim).filter(|s| !s.is_empty()) {
            Some(ps) => profiles::validate_shell_profile(ps, raw_args, cwd)?,
            None => {
                let def = default_shell();
                let cwd_path = match cwd.map(str::trim).filter(|s| !s.is_empty()) {
                    Some(c) => profiles::validate_shell_profile(&def, raw_args, Some(c))?.2,
                    None => None,
                };
                (def, raw_args.to_vec(), cwd_path)
            }
        };
        let mut cmd = CommandBuilder::new(&shell);
        configure_local_terminal(&mut cmd);
        if args.is_empty() {
            let integration = app
                .path()
                .app_data_dir()
                .map_err(|e| e.to_string())?
                .join("shell-integration")
                .join(env!("CARGO_PKG_VERSION"));
            crate::shell_integration::configure(&mut cmd, &shell, &integration)?;
        } else {
            cmd.args(args);
        }
        if let Some(dir) = resolved_cwd {
            cmd.cwd(dir);
        }
        self.open_pty_command(app, sid, cmd, false, None, None)
    }

    pub(crate) fn open_pty_command<R: tauri::Runtime>(&self, app: &AppHandle<R>, sid: &str, cmd: CommandBuilder, interactive_only: bool,
        command_files: Option<tempfile::TempDir>, terminal: Option<WindowTerminalStart<'_>>) -> Result<(), String> {
        if sid.is_empty() {
            return Err("sid must not be empty".into());
        }
        let mut sessions = self.sessions.lock().map_err(|e| e.to_string())?;
        if interactive_only && self.tool_terminals.is_closed() { return Err("Conch 正在退出。".into()); }
        if sessions.contains_key(sid) { return Err("session already exists".into()); }
        let pair = open_local_pty(PtySize {
                rows: 24,
                cols: 80,
                pixel_width: 0,
                pixel_height: 0,
            })?;

        let mut reader = pair.master.try_clone_reader().map_err(|e| e.to_string())?;
        let writer = pair.master.take_writer().map_err(|e| e.to_string())?;
        let child = pair.slave.spawn_command(cmd).map_err(|e| e.to_string())?;
        drop(pair.slave);

        let identity = Arc::new(());
        let flow = Arc::new(crate::terminal_flow::Flow::default());
        let (window_terminal, completion) = terminal.map_or((None, None), |terminal| {
            (Some(Arc::new(Mutex::new(WindowTerminal {
                owner: terminal.owner.into(), target: terminal.target, output: VecDeque::new(), end: 0,
            }))), terminal.completion)
        });
        let wizard = completion.is_some();
        sessions.insert(
            sid.to_string(),
            SessionEntry::Local(LocalSession {
                interactive_only,
                _command_files: command_files,
                _tool_terminal: interactive_only.then(|| self.tool_terminals.token()),
                completion,
                identity: identity.clone(),
                input: Arc::new(LocalInput::default()),
                flow: flow.clone(),
                master: Arc::new(Mutex::new(pair.master)),
                writer: Arc::new(tokio::sync::Mutex::new(writer)),
                child,
                window_terminal: window_terminal.clone(),
            }),
        );
        drop(sessions);
        let event = format!("term://{sid}");
        let sid2 = sid.to_string();
        let app2 = app.clone();
        #[cfg(windows)]
        let watcher_identity = Arc::clone(&identity);
        std::thread::spawn(move || {
            #[derive(serde::Serialize, Clone)]
            struct TermPacket<'a> {
                data: &'a str,
                epoch: u64,
                end: u64,
            }
            let mut buf = [0u8; 32 * 1024];
            let mut payload = String::with_capacity(44 * 1024);
            loop {
                match reader.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        if !wizard {
                            if let Some(r) = app2.try_state::<crate::recording::Recordings>() { r.output(&sid2, &buf[..n]); }
                        }
                        let Some(end) = flow.reserve_blocking(n) else {break};
                        payload.clear();
                        base64::engine::general_purpose::STANDARD.encode_string(&buf[..n], &mut payload);
                        let packet = TermPacket {
                            data: payload.as_str(),
                            epoch: flow.epoch,
                            end,
                        };
                        let result = if let Some(terminal) = &window_terminal {
                            let owner = {
                                let Ok(mut state) = terminal.lock() else { break; };
                                if state.target.is_some() { state.append(end, &buf[..n]); }
                                state.owner.clone()
                            };
                            app2.emit_to(tauri::EventTarget::webview_window(owner), &event, packet)
                        } else { app2.emit(&event, packet) };
                        if result.is_err() { break; }
                    }
                }
            }
            app2.state::<SessionManager>().finish_local(&app2, &sid2, &identity);
        });
        // Some ConPTY versions keep the output pipe open after the shell exits.
        // Observe the child independently, then close the pseudoconsole while
        // the read thread is still draining its final output.
        #[cfg(windows)]
        {
            let app = app.clone();
            let sid = sid.to_string();
            std::thread::spawn(move || loop {
                let manager = app.state::<SessionManager>();
                match manager.local_child_exited(&sid, &watcher_identity) {
                    Some(false) => std::thread::sleep(std::time::Duration::from_millis(100)),
                    Some(true) => { manager.finish_local(&app, &sid, &watcher_identity); break; }
                    None => break, // Already closed or replaced by another connection.
                }
            });
        }

        // session 已注册：通知前端补一次 fit+resize（消除挂载期打空与初始尺寸偏差）
        if !wizard { let _ = app.emit(&format!("ready://{sid}"), ()); }
        Ok(())
    }


    pub async fn write(&self, sid: &str, data: &[u8]) -> Result<(), String> {
        enum Job {
            Local(Arc<tokio::sync::Mutex<Box<dyn Write + Send>>>, Arc<LocalInput>),
            MoshNative(conch_mosh::MoshHandle),
            MoshPty(Arc<tokio::sync::Mutex<Box<dyn Write + Send>>>),
            Ssh(Arc<russh::ChannelWriteHalf<russh::client::Msg>>, Vec<u8>),
            KubeWs(Option<tokio::sync::mpsc::Sender<Vec<u8>>>),
            Stream(tokio::sync::mpsc::Sender<Vec<u8>>, Vec<u8>),
        }
        // 锁内只取分发所需句柄，IO 一律在 sessions 锁外
        let job = {
            let guard = self.sessions.lock().map_err(|e| e.to_string())?;
            match guard.get(sid).ok_or("session not found")? {
                SessionEntry::Local(s) => Job::Local(s.writer.clone(), s.input.clone()),
                SessionEntry::Ssh(s) => {
                    let encoded = s
                        .codec
                        .lock()
                        .map(|c| c.encode_input(data))
                        .unwrap_or_else(|_| data.to_vec());
                    match &s.mosh {
                        Some(MoshTransport::Native(h)) => Job::MoshNative(h.clone()),
                        Some(MoshTransport::ExternalPty { writer, .. }) => Job::MoshPty(writer.clone()),
                        None => {
                            if let Some(w) = &s.writer {
                                Job::Ssh(w.clone(), encoded)
                            } else {
                                return Err("session writer unavailable".into());
                            }
                        }
                    }
                }
                SessionEntry::SshExec(s) => Job::Ssh(s.writer.clone(), data.to_vec()),
                SessionEntry::KubeWs(s) => Job::KubeWs(s.stdin_tx.clone()),
                SessionEntry::Stream(s) => {
                    let encoded = s
                        .codec
                        .lock()
                        .map(|c| c.encode_input(data))
                        .unwrap_or_else(|_| data.to_vec());
                    Job::Stream(s.stdin_tx.clone(), encoded)
                }
            }
        };
        match job {
            Job::Local(w, input) => {
                let data = data.to_vec();
                // Queue writes in arrival order without parking async workers.
                let mut w = w.lock_owned().await;
                tauri::async_runtime::spawn_blocking(move || {
                    w.write_all(&data).map_err(|e| e.to_string())?;
                    w.flush().map_err(|e| e.to_string())?;
                    *input.last_write.lock().map_err(|e| e.to_string())? = std::time::Instant::now();
                    Ok(())
                }).await.map_err(|e| e.to_string())?
            }
            Job::MoshNative(mosh) => mosh.send_input(data.to_vec()),
            Job::MoshPty(w) => {
                let data = data.to_vec();
                let mut w = w.lock_owned().await;
                tauri::async_runtime::spawn_blocking(move || {
                    w.write_all(&data).map_err(|e| e.to_string())?;
                    w.flush().map_err(|e| e.to_string())?;
                    Ok(())
                }).await.map_err(|e| e.to_string())?
            }
            Job::Ssh(w, encoded) => w.data(&encoded[..]).await.map_err(|e| e.to_string()),
            Job::KubeWs(Some(tx)) => tx.send(data.to_vec()).await.map_err(|_| "容器终端连接已关闭".into()),
            Job::KubeWs(None) => Ok(()),
            Job::Stream(tx, encoded) => tx.send(encoded).await.map_err(|_| "会话连接已关闭".into()),
        }
    }

    pub async fn resize(&self, sid: &str, cols: u16, rows: u16) -> Result<(), String> {
        if cols == 0 || rows == 0 || cols > i16::MAX as u16 || rows > i16::MAX as u16 {
            return Err("invalid terminal size".into());
        }
        enum Job {
            Local(Arc<Mutex<Box<dyn MasterPty + Send>>>, Arc<tokio::sync::Mutex<Box<dyn Write + Send>>>, Arc<LocalInput>),
            MoshNative(conch_mosh::MoshHandle),
            MoshPty(Arc<Mutex<Box<dyn MasterPty + Send>>>),
            Ssh(Arc<russh::ChannelWriteHalf<russh::client::Msg>>),
            KubeWs(Option<tokio::sync::mpsc::Sender<kube_client::api::TerminalSize>>),
            Stream(Option<tokio::sync::mpsc::Sender<(u16, u16)>>),
        }
        let job = {
            let guard = self.sessions.lock().map_err(|e| e.to_string())?;
            match guard.get(sid).ok_or("session not found")? {
                SessionEntry::Local(s) => Job::Local(s.master.clone(), s.writer.clone(), s.input.clone()),
                SessionEntry::Ssh(s) => match &s.mosh {
                    Some(MoshTransport::Native(h)) => Job::MoshNative(h.clone()),
                    Some(MoshTransport::ExternalPty { master, .. }) => Job::MoshPty(master.clone()),
                    None => {
                        if let Some(w) = &s.writer {
                            Job::Ssh(w.clone())
                        } else {
                            return Err("session writer unavailable".into());
                        }
                    }
                },
                SessionEntry::SshExec(s) => Job::Ssh(s.writer.clone()),
                SessionEntry::KubeWs(s) => Job::KubeWs(s.resize_tx.clone()),
                SessionEntry::Stream(s) => Job::Stream(s.resize_tx.clone()),
            }
        };
        match job {
            // ConPTY resize may wait for a cursor reply arriving via write().
            // Never hold the session map or block an async worker while waiting.
            Job::Local(master, writer, input) => {
                // macOS Bash/readline can lose pending input under rapid SIGWINCH.
                // Coalesce to the latest size after the input burst; writes never wait on the timer.
                #[cfg(target_os = "macos")]
                let input_guard = {
                    use std::sync::atomic::Ordering;
                    let generation = input.resize_generation.fetch_add(1, Ordering::Relaxed) + 1;
                    loop {
                        tokio::time::sleep(std::time::Duration::from_millis(40)).await;
                        if input.resize_generation.load(Ordering::Relaxed) != generation { return Ok(()); }
                        let guard = writer.clone().lock_owned().await;
                        if input.resize_generation.load(Ordering::Relaxed) != generation { return Ok(()); }
                        if input.last_write.lock().map_err(|e|e.to_string())?.elapsed() >= std::time::Duration::from_millis(40) { break guard; }
                    }
                };
                #[cfg(not(target_os = "macos"))]
                let _ = (writer, input);
                tauri::async_runtime::spawn_blocking(move || {
                    #[cfg(target_os = "macos")]
                    let _input_guard = input_guard;
                    master.lock().map_err(|e| e.to_string())?
                        .resize(PtySize { rows, cols, pixel_width: 0, pixel_height: 0 })
                        .map_err(|e| e.to_string())
                }).await.map_err(|e| e.to_string())?
            },
            Job::MoshNative(mosh) => mosh.resize(cols, rows),
            Job::MoshPty(master) => {
                tauri::async_runtime::spawn_blocking(move || {
                    master.lock().map_err(|e| e.to_string())?
                        .resize(PtySize { rows, cols, pixel_width: 0, pixel_height: 0 })
                        .map_err(|e| e.to_string())
                }).await.map_err(|e| e.to_string())?
            },
            Job::Ssh(writer) => writer.window_change(cols as u32, rows as u32, 0, 0)
                .await.map_err(|e| e.to_string()),
            Job::KubeWs(Some(tx)) => tx
                .send(kube_client::api::TerminalSize { width: cols, height: rows })
                .await
                .map_err(|_| "容器终端连接已关闭".into()),
            Job::KubeWs(None) => Ok(()),
            Job::Stream(Some(tx)) => { let _ = tx.try_send((cols, rows)); Ok(()) }
            Job::Stream(None) => Ok(()),
        }
    }

    /// Reuse the authenticated, host-key-verified SSH transport; never reconnect with weaker policy.
    pub fn ssh_target(&self, sid: &str) -> Result<(i64, String), String> {
        match self.sessions.lock().map_err(|e| e.to_string())?.get(sid) {
            Some(SessionEntry::Ssh(s)) => Ok((s.host_id, s.target_label.clone())),
            _ => Err("需要已连接的 SSH 会话".into()),
        }
    }

    pub fn agent_scope(&self, sid: &str) -> Result<String, String> {
        match self.sessions.lock().map_err(|e| e.to_string())?.get(sid) {
            Some(SessionEntry::Local(s)) if !s.interactive_only => Ok("local".into()),
            Some(SessionEntry::Local(_)) | Some(SessionEntry::SshExec(_)) | Some(SessionEntry::KubeWs(_)) | Some(SessionEntry::Stream(_)) => Err("此终端仅用于交互操作。".into()),
            Some(SessionEntry::Ssh(s)) => Ok(serde_json::json!(["ssh", s.trust_scope, s.target_label]).to_string()),
            None => Err("会话已结束，无法确定 Agent 目标主机".into()),
        }
    }

    pub fn persistent_name(&self, sid:&str) -> Result<String,String> {
        match self.sessions.lock().map_err(|e|e.to_string())?.get(sid){
            Some(SessionEntry::Ssh(s)) => s.persistent.clone().ok_or("当前连接不是持久会话".into()),
            _ => Err("需要已连接的 SSH 会话".into()),
        }
    }
    pub fn project_scope(&self,sid:&str)->Result<String,String>{
        match self.sessions.lock().map_err(|e|e.to_string())?.get(sid){
            Some(SessionEntry::Local(s)) if !s.interactive_only=>Ok("local".into()),
            Some(SessionEntry::Local(_)) | Some(SessionEntry::SshExec(_)) | Some(SessionEntry::KubeWs(_)) | Some(SessionEntry::Stream(_))=>Err("此终端仅用于交互操作。".into()),
            Some(SessionEntry::Ssh(s))=>Ok(s.persistence_scope.clone()),
            None=>Err("会话已结束".into()),
        }
    }

    pub fn execution_target(&self, sid: &str) -> Result<String, String> {
        match self.sessions.lock().map_err(|e| e.to_string())?.get(sid) {
            Some(SessionEntry::Local(s)) if !s.interactive_only => Ok(format!("本机独立进程 · {} · {}", std::env::consts::OS,
                std::env::var("USER").or_else(|_| std::env::var("USERNAME")).unwrap_or_else(|_| "当前应用用户".into()))),
            Some(SessionEntry::Local(_)) | Some(SessionEntry::SshExec(_)) | Some(SessionEntry::KubeWs(_)) | Some(SessionEntry::Stream(_)) => Err("此终端仅用于交互操作。".into()),
            Some(SessionEntry::Ssh(s)) => {
                if s.bastion_single_pty {
                    Ok(format!("SSH 堡垒机单通道 · {}", s.target_label))
                } else if s.follow_interactive_shell.load(Ordering::Relaxed) && s.writer.is_some() {
                    let shell_user = s
                        .shell_prompt_user
                        .lock()
                        .ok()
                        .and_then(|g| g.clone())
                        .filter(|u| !u.is_empty());
                    match shell_user {
                        Some(u) => Ok(format!("SSH 跟随终端 Shell ({u}) · {}", s.target_label)),
                        None => Ok(format!("SSH 跟随终端 Shell · {}", s.target_label)),
                    }
                } else {
                    Ok(format!("SSH 独立执行通道 · {}", s.target_label))
                }
            }
            None => Err("会话已结束".into()),
        }
    }

    pub fn connection_identity(&self, sid: &str) -> Result<Arc<()>, String> {
        match self.sessions.lock().map_err(|e|e.to_string())?.get(sid) {
            Some(SessionEntry::Local(s)) => Ok(s.identity.clone()),
            Some(SessionEntry::Ssh(s)) => Ok(s.identity.clone()),
            Some(SessionEntry::SshExec(s)) => Ok(s.identity.clone()),
            Some(SessionEntry::KubeWs(s)) => Ok(s.identity.clone()),
            Some(SessionEntry::Stream(s)) => Ok(s.identity.clone()),
            None => Err("连接已断开，原审批失效".into()),
        }
    }

    /// Observe the foreground executable without collecting arguments or environment values.
    pub async fn foreground_process(&self, sid: &str) -> Result<Option<String>, String> {
        #[cfg(unix)]
        {
            let current = || -> Option<(u32, Arc<()>)> {
                let (shell, master, identity) = {
                    let sessions = self.sessions.lock().ok()?;
                    let SessionEntry::Local(s) = sessions.get(sid)? else { return None };
                    (s.child.process_id()?, s.master.clone(), s.identity.clone())
                };
                let foreground = master.try_lock().ok()?.process_group_leader()? as u32;
                (foreground != shell).then_some((foreground, identity))
            };
            let Some((pid, identity)) = current() else { return Ok(None) };
            let mut command = tokio::process::Command::new("/bin/ps");
            command.args(["-p", &pid.to_string(), "-o", "comm="]).kill_on_drop(true).stdin(std::process::Stdio::null());
            let output = tokio::time::timeout(std::time::Duration::from_secs(1), command.output()).await;
            let Ok(Ok(output)) = output else { return Ok(Some("未识别的前台进程".into())) };
            if !output.status.success() || !current().is_some_and(|(new_pid, new_identity)| pid == new_pid && Arc::ptr_eq(&identity, &new_identity)) { return Ok(Some("正在变化的前台进程".into())) }
            let text = String::from_utf8_lossy(&output.stdout);
            Ok(std::path::Path::new(text.trim()).file_name().and_then(|v| v.to_str())
                .filter(|v| !v.is_empty() && v.len() < 100 && !v.chars().any(char::is_control)).map(str::to_owned).or_else(|| Some("未识别的前台进程".into())))
        }
        #[cfg(not(unix))]
        { let _ = sid; Ok(None) }
    }

    pub fn ssh_binding(&self, sid: &str) -> Result<(Arc<russh::client::Handle<crate::ssh::SshHandler>>, String), String> {
        match self.sessions.lock().map_err(|e| e.to_string())?.get(sid) {
            Some(SessionEntry::Ssh(s)) => Ok((s.handle.clone(), s.persistence_scope.clone())),
            _ => Err("需要已连接的 SSH 会话".into()),
        }
    }

    pub fn ssh_remote_forwards(
        &self,
        sid: &str,
    ) -> Result<(Arc<russh::client::Handle<crate::ssh::SshHandler>>, crate::ssh::RemoteForwardRegistry), String> {
        match self.sessions.lock().map_err(|e| e.to_string())?.get(sid) {
            Some(SessionEntry::Ssh(s)) => Ok((s.handle.clone(), s.remote_forwards.clone())),
            _ => Err("需要已连接的 SSH 会话".into()),
        }
    }

    pub(crate) fn sftp_binding(&self, sid: &str) -> Result<crate::sftp::Binding, String> {
        match self.sessions.lock().map_err(|e| e.to_string())?.get(sid) {
            Some(SessionEntry::Ssh(s)) => Ok(crate::sftp::Binding {
                handle: s.handle.clone(),
                scope: crate::sftp::account_scope(&s.persistence_scope, s.sftp_user.as_deref())?,
                user: s.sftp_user.clone(),
                file_transfer_mode: s.file_transfer_mode.clone(),
                active_file_transport: Arc::clone(&s.active_file_transport),
            }),
            _ => Err("需要已连接的 SSH 会话".into()),
        }
    }

    pub(crate) fn latch_scp_fallback(&self, sid: &str, reason: String) {
        if let Ok(sessions) = self.sessions.lock() {
            if let Some(SessionEntry::Ssh(s)) = sessions.get(sid) {
                if s.file_transfer_mode == "auto" {
                    if let Ok(mut st) = s.active_file_transport.lock() {
                        st.mode = "scp";
                        if st.fallback_reason.is_none() {
                            st.fallback_reason = Some(reason);
                        }
                    }
                }
            }
        }
    }

    pub(crate) fn file_transport_status(
        &self,
        sid: &str,
    ) -> Result<crate::sftp::SftpTransportStatus, String> {
        let sessions = self.sessions.lock().map_err(|e| e.to_string())?;
        match sessions.get(sid) {
            Some(SessionEntry::Ssh(s)) => {
                let st = s.active_file_transport.lock().map_err(|e| e.to_string())?;
                Ok(crate::sftp::SftpTransportStatus {
                    mode: st.mode.to_string(),
                    configured: s.file_transfer_mode.clone(),
                    fallback_reason: st.fallback_reason.clone(),
                })
            }
            _ => Err("需要已连接的 SSH 会话".into()),
        }
    }

    pub(crate) fn set_sftp_user(&self, sid: &str, binding: &crate::sftp::Binding) -> Result<(), String> {
        let mut sessions = self.sessions.lock().map_err(|e| e.to_string())?;
        match sessions.get_mut(sid) {
            Some(SessionEntry::Ssh(s)) if Arc::ptr_eq(&s.handle, &binding.handle) => { s.sftp_user = binding.user.clone(); Ok(()) },
            _ => Err("连接已变化，请重新选择文件账号".into()),
        }
    }

    /// Explicitly toggle whether AI Agent / MCP tool calls execute inside this live SSH tab's
    /// interactive PTY shell (inheriting `su`/`sudo -i` account switches).
    /// Returns `(effective_enabled, changed)`.
    pub fn set_follow_interactive_shell(&self, sid: &str, enabled: bool) -> Result<(bool, bool), String> {
        let sessions = self.sessions.lock().map_err(|e| e.to_string())?;
        match sessions.get(sid) {
            Some(SessionEntry::Ssh(s)) => {
                if s.bastion_single_pty {
                    return Ok((true, false));
                }
                if enabled && (s.mosh.is_some() || s.writer.is_none()) {
                    return Err("Mosh 或无交互 PTY 的会话不支持跟随终端 Shell 执行".into());
                }
                s.follow_shell_manual_override.store(true, Ordering::Relaxed);
                let prev = s.follow_interactive_shell.swap(enabled, Ordering::Relaxed);
                Ok((enabled, prev != enabled))
            }
            _ => Err("需要已连接的 SSH 会话".into()),
        }
    }

    /// Record the latest prompt username detected in the interactive desktop terminal,
    /// and optionally auto-follow same-host `su` / `sudo -i` account switches when
    /// `auto_follow_enabled` is true and the user has not manually overridden this tab.
    /// Returns `(effective_follow_interactive_shell, flipped)`.
    pub fn sync_shell_prompt_user(
        &self,
        sid: &str,
        prompt_user: Option<String>,
        same_host_user_switch: bool,
        auto_follow_enabled: bool,
    ) -> Result<(bool, bool), String> {
        let sanitized = prompt_user
            .map(|u| u.trim().to_string())
            .filter(|u| {
                !u.is_empty()
                    && u.len() <= 64
                    && u.chars()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
            });
        let sessions = self.sessions.lock().map_err(|e| e.to_string())?;
        if let Some(SessionEntry::Ssh(s)) = sessions.get(sid) {
            if let Ok(mut slot) = s.shell_prompt_user.lock() {
                *slot = sanitized.clone();
            }
            if s.bastion_single_pty {
                return Ok((true, false));
            }
            let can_pty = s.mosh.is_none() && s.writer.is_some();
            let manual_override = s.follow_shell_manual_override.load(Ordering::Relaxed);
            if !manual_override && can_pty {
                if auto_follow_enabled
                    && same_host_user_switch
                    && sanitized
                        .as_deref()
                        .is_some_and(|u| !s.login_username.is_empty() && u != s.login_username)
                {
                    let prev = s.follow_interactive_shell.swap(true, Ordering::Relaxed);
                    return Ok((true, !prev));
                }
                if !same_host_user_switch
                    && sanitized
                        .as_deref()
                        .is_some_and(|u| !s.login_username.is_empty() && u == s.login_username)
                {
                    let prev = s.follow_interactive_shell.swap(false, Ordering::Relaxed);
                    return Ok((false, prev));
                }
            }
            return Ok((s.follow_interactive_shell.load(Ordering::Relaxed), false));
        }
        Ok((false, false))
    }

    /// Record the latest prompt username detected in the interactive desktop terminal (informational only).
    #[allow(dead_code)]
    pub fn set_shell_prompt_user(&self, sid: &str, prompt_user: Option<String>) -> Result<(), String> {
        self.sync_shell_prompt_user(sid, prompt_user, false, false)?;
        Ok(())
    }

    pub fn persistence_scope(&self, sid: &str) -> Result<String, String> {
        match self.sessions.lock().map_err(|e| e.to_string())?.get(sid) {
            Some(SessionEntry::Local(s)) if !s.interactive_only => Ok("local".into()),
            Some(SessionEntry::Local(_)) | Some(SessionEntry::SshExec(_)) | Some(SessionEntry::KubeWs(_)) | Some(SessionEntry::Stream(_)) => Err("此终端仅用于交互操作。".into()),
            Some(SessionEntry::Ssh(s)) => Ok(s.persistence_scope.clone()),
            None => Err("连接已断开，无法确定目标".into()),
        }
    }


    pub async fn close(&self, sid: &str) -> Result<(), String> {
        self.close_from(sid, None).await
    }

    pub(crate) async fn close_from(&self, sid: &str, owner: Option<&str>) -> Result<(), String> {
        // Remove the session inside the lock, then drop the guard before
        // killing/disconnecting: 阻塞/异步 IO 都不得延展 sessions 临界区。
        let removed = {
            let mut guard = self.sessions.lock().map_err(|e| e.to_string())?;
            if owner.is_some_and(|owner| !Self::is_terminal_owner(guard.get(sid), owner)) { return Ok(()); }
            self.kube_terminal_startups.stop(sid)?;
            let removed = guard.remove(sid);
            self.cancel_execs(sid);
            if let Ok(mut health) = self.session_health.lock() {
                health.remove(sid);
            }
            removed
        };
        if let Some(entry) = removed {
            entry.close().await?;
        }
        Ok(())
    }

    pub(crate) async fn close_kube_window(&self, label: &str, prefix: &str) {
        let entries = {
            let mut sessions = self.sessions.lock().unwrap_or_else(|error| error.into_inner());
            // A moved terminal keeps its SID; cancellation follows its current window.
            self.kube_terminal_startups.stop_matching(|id| match sessions.get(id) {
                Some(entry) => Self::is_terminal_owner(Some(entry), label),
                None => id.starts_with(prefix),
            });
            sessions.extract_if(|id, entry| match entry {
                SessionEntry::Local(session) if session.interactive_only => session.window_terminal.as_ref().map_or_else(
                    || id.starts_with(prefix), |kube| kube.lock().is_ok_and(|state| state.owner == label)),
                SessionEntry::KubeWs(session) => session.window_terminal.as_ref().map_or_else(
                    || id.starts_with(prefix), |kube| kube.lock().is_ok_and(|state| state.owner == label)),
                _ => false,
            })
                .map(|(_, entry)| entry).collect::<Vec<_>>()
        };
        futures_util::future::join_all(entries.into_iter().map(SessionEntry::close)).await;
    }

    fn is_terminal_owner(entry: Option<&SessionEntry>, owner: &str) -> bool {
        match entry {
            Some(SessionEntry::Stream(stream)) if stream.kind == "jumpserver" => owner == "main",
            Some(SessionEntry::Local(session)) => session.window_terminal.as_ref()
                .is_none_or(|kube| kube.lock().is_ok_and(|state| state.owner == owner)),
            Some(SessionEntry::KubeWs(session)) => session.window_terminal.as_ref()
                .is_none_or(|kube| kube.lock().is_ok_and(|state| state.owner == owner)),
            _ => true,
        }
    }

    pub(crate) fn verify_terminal_owner(&self, sid: &str, owner: &str) -> Result<(), String> {
        let sessions = self.sessions.lock().map_err(|error| error.to_string())?;
        if Self::is_terminal_owner(sessions.get(sid), owner) { Ok(()) }
        else { Err("终端已移到另一个窗口。".into()) }
    }

    pub(crate) fn kube_terminal_target(&self, sid: &str, owner: &str) -> Result<KubeTerminalTarget, String> {
        self.with_kube_terminal(sid, owner, |state, _| state.target.clone().expect("validated target"))
    }

    pub(crate) fn move_kube_terminal(&self, sid: &str, from: &str, to: &str) -> Result<TerminalReplay, String> {
        self.with_kube_terminal(sid, from, |state, epoch| {
            state.owner = to.into();
            let clipped = state.end > state.output.len() as u64;
            let data = base64::engine::general_purpose::STANDARD.encode(state.output.make_contiguous());
            TerminalReplay { data, epoch, end: state.end, clipped }
        })
    }

    fn with_kube_terminal<T>(&self, sid: &str, owner: &str, use_terminal: impl FnOnce(&mut WindowTerminal, u64) -> T) -> Result<T, String> {
        let sessions = self.sessions.lock().map_err(|error| error.to_string())?;
        let (window_terminal, epoch) = match sessions.get(sid) {
            Some(SessionEntry::Local(session)) => (session.window_terminal.as_ref(), session.flow.epoch),
            Some(SessionEntry::KubeWs(session)) => (session.window_terminal.as_ref(), session.flow.epoch),
            _ => return Err("容器终端已结束。".into()),
        };
        let kube = window_terminal.ok_or("此终端无法跨窗口移动。")?;
        let mut state = kube.lock().map_err(|error| error.to_string())?;
        if state.target.is_none() { return Err("此终端无法跨窗口移动。".into()); }
        if state.owner != owner { return Err("终端已移到另一个窗口。".into()); }
        Ok(use_terminal(&mut state, epoch))
    }

    pub(crate) async fn close_all(&self) {
        let entries = {
            let mut sessions = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
            self.tool_terminals.close();
            if let Ok(mut execs) = self.executions.lock() {
                for (_, token) in execs.drain() {
                    token.cancel();
                }
            }
            if let Ok(mut health) = self.session_health.lock() {
                health.clear();
            }
            sessions.drain().map(|(_, entry)| entry).collect::<Vec<_>>()
        };
        tokio::join!(
            self.kube_terminal_startups.shutdown(),
            futures_util::future::join_all(entries.into_iter().map(SessionEntry::close))
        );
        self.tool_terminals.wait().await;
    }

    #[cfg(windows)]
    fn local_child_exited(&self, sid: &str, identity: &Arc<()>) -> Option<bool> {
        self.local_child_status(sid, identity).map(|status| status.is_some())
    }

    fn local_child_status(&self, sid: &str, identity: &Arc<()>) -> Option<Option<portable_pty::ExitStatus>> {
        let mut sessions = self.sessions.lock().ok()?;
        match sessions.get_mut(sid)? {
            SessionEntry::Local(session) if Arc::ptr_eq(&session.identity, identity) =>
                session.child.try_wait().ok(),
            _ => None,
        }
    }

    fn wizard_exit_code(&self, sid: &str, identity: &Arc<()>) -> Option<u32> {
        use std::time::{Duration, Instant};
        // A PTY can reach EOF before the CLI's process exit becomes visible.
        let deadline = Instant::now() + Duration::from_millis(500);
        loop {
            if let Some(status) = self.local_child_status(sid, identity)? { return Some(status.exit_code()); }
            if Instant::now() >= deadline { return None; }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn finish_local<R: tauri::Runtime>(&self, app: &AppHandle<R>, sid: &str, identity: &Arc<()>) {
        let wizard_owner = self.sessions.lock().ok().and_then(|sessions| match sessions.get(sid)? {
            SessionEntry::Local(session) if Arc::ptr_eq(&session.identity, identity) && session.completion.is_some() =>
                session.window_terminal.as_ref()?.lock().ok().map(|terminal| terminal.owner.clone()),
            _ => None,
        });
        let code = wizard_owner.as_ref().and_then(|_| self.wizard_exit_code(sid, identity));
        if !self.reap(sid, identity) { return; }
        let event = format!("exit://{sid}");
        let payload = serde_json::json!({ "code": code, "reason": "closed" });
        if let Some(owner) = wizard_owner {
            let _ = app.emit_to(tauri::EventTarget::webview_window(owner), &event, payload);
        } else { let _ = app.emit(&event, payload); }
        if let Some(r) = app.try_state::<crate::recording::Recordings>() { let _ = r.stop(sid); }
        if let Some(tm) = app.try_state::<crate::tunnels::TunnelManager>() { tm.stop_for_sid(sid); }
    }

    /// Only the owner of this connection may reap it or publish its exit.
    fn reap(&self, sid: &str, identity: &Arc<()>) -> bool {
        let removed = self.sessions.lock().ok().and_then(|mut sessions| {
            let current = match sessions.get(sid)? {
                SessionEntry::Local(s) => &s.identity,
                SessionEntry::Ssh(s) => &s.identity,
                SessionEntry::SshExec(s) => &s.identity,
                SessionEntry::KubeWs(s) => &s.identity,
                SessionEntry::Stream(s) => &s.identity,
            };
            if !Arc::ptr_eq(current, identity) { return None; }
            self.cancel_execs(sid);
            if let Ok(mut health) = self.session_health.lock() {
                health.remove(sid);
            }
            sessions.remove(sid)
        });
        let found = removed.is_some();
        match removed {
            // 子进程已死：kill 落空、wait 回收，是无副作用的一次收尾
            Some(SessionEntry::Local(mut s)) => {
                let _ = s.close();
            }
            // 连接已断：异步 close 交给 tauri 运行时，不阻塞读线程
            Some(SessionEntry::Ssh(s)) => {
                tauri::async_runtime::spawn(async move {
                    let _ = s.close().await;
                });
            }
            Some(SessionEntry::SshExec(s)) => {
                tauri::async_runtime::spawn(async move {
                    let _ = s.close().await;
                });
            }
            Some(SessionEntry::KubeWs(s)) => {
                s.close();
            }
            Some(SessionEntry::Stream(s)) => {
                s.close();
            }
            None => {}
        }
        found
    }
}

fn open_local_pty(size: PtySize) -> Result<portable_pty::PtyPair, String> {
    let pair = portable_pty::native_pty_system().openpty(size).map_err(|e| e.to_string())?;
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        let fd = pair.master.as_raw_fd().ok_or("本地终端缺少文件描述符")?;
        let mut attributes = std::mem::MaybeUninit::<libc::termios>::uninit();
        // The PTY owns this descriptor; configure it before spawning any child.
        if unsafe { libc::tcgetattr(fd, attributes.as_mut_ptr()) } != 0 {
            return Err(std::io::Error::last_os_error().to_string());
        }
        let mut attributes = unsafe { attributes.assume_init() };
        // Canonical readers must erase a whole UTF-8 character, not its last byte.
        attributes.c_iflag |= libc::IUTF8;
        if unsafe { libc::tcsetattr(fd, libc::TCSANOW, &attributes) } != 0 {
            return Err(std::io::Error::last_os_error().to_string());
        }
    }
    Ok(pair)
}

fn configure_local_terminal(cmd: &mut CommandBuilder) {
    cmd.env("TERM", "xterm-256color");
    // Finder/LaunchServices often provides no locale. In the C locale, zsh's
    // editor renders UTF-8 bytes as <00xx> and miscalculates cursor positions.
    // Set only character handling; preserve any explicit user locale.
    #[cfg(target_os = "macos")]
    if ["LC_ALL", "LC_CTYPE", "LANG"].iter()
        .all(|key| cmd.get_env(key).is_none_or(|value| value.is_empty())) {
        cmd.env("LC_CTYPE", "UTF-8");
    }
}

fn default_shell() -> String {
    if cfg!(windows) {
        "powershell.exe".into()
    } else {
        std::env::var("SHELL").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| {
            if cfg!(target_os = "macos") { "/bin/zsh".into() } else { "/bin/sh".into() }
        })
    }
}
