//! SFTP file operations on an existing verified SSH connection. No shell command interpolation.

mod registry;
pub mod scp;
mod transfer;
pub use registry::Transfers;
pub use transfer::*;

use crate::pty::SessionManager;
use russh_sftp::client::SftpSession;
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashSet, VecDeque},
    future::Future,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};
use tauri::{ipc::Channel, State};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio_util::sync::CancellationToken;

/// Per-session active file transfer transport state (latched on automatic SFTP -> SCP fallback).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileTransportState {
    pub mode: &'static str,
    pub fallback_reason: Option<String>,
}

impl FileTransportState {
    pub fn for_configured(configured: &str) -> Self {
        let norm = crate::store::normalize_file_transfer_mode(configured);
        Self {
            mode: if norm == "scp" { "scp" } else { "sftp" },
            fallback_reason: None,
        }
    }
}

/// JSON payload returned by `sftp_transport_mode`.
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SftpTransportStatus {
    pub mode: String,
    pub configured: String,
    pub fallback_reason: Option<String>,
}

pub(crate) fn resolve_transport_mode(configured: &str, state: &FileTransportState) -> bool {
    match crate::store::normalize_file_transfer_mode(configured).as_str() {
        "scp" => true,
        "sftp" => false,
        _ => state.mode == "scp",
    }
}

pub(crate) fn should_use_scp(binding: &Binding) -> bool {
    let state = binding
        .active_file_transport
        .lock()
        .map(|g| g.clone())
        .unwrap_or_else(|_| FileTransportState::for_configured(&binding.file_transfer_mode));
    resolve_transport_mode(&binding.file_transfer_mode, &state)
}

pub(crate) fn latch_scp_fallback(mgr: &SessionManager, sid: &str, reason: impl Into<String>) {
    mgr.latch_scp_fallback(sid, reason.into());
}

/// Decide whether an SFTP subsystem open/init failure is eligible for automatic SCP fallback
/// when `file_transfer_mode == "auto"`.
///
/// Only falls back on SFTP subsystem/init errors (declined subsystem, channel failure, EOF,
/// missing `sftp-server`); NEVER falls back on timeouts or dead SSH connections.
pub(crate) fn is_sftp_fallback_eligible(handle_closed: bool, error: &str) -> bool {
    if handle_closed {
        return false;
    }
    let lower = error.to_ascii_lowercase();
    if error.contains("超时")
        || error.contains("无效的文件账号")
        || lower.contains("timed out")
        || lower.contains("timeout")
        || lower.contains("disconnect")
        || lower.contains("connection reset")
        || lower.contains("connection aborted")
        || lower.contains("connection refused")
        || lower.contains("network unreachable")
        || lower.contains("not connected")
        || lower.contains("senderror")
    {
        return false;
    }
    lower.contains("request denied")
        || lower.contains("request failed")
        || lower.contains("subsystem")
        || lower.contains("channel failure")
        || lower.contains("channel closed")
        || lower.contains("unexpected eof")
        || lower.contains("early eof")
        || lower.contains("end of file")
        || lower.contains("eof")
        || lower.contains("sftp-server")
        || lower.contains("not found")
        || lower.contains("disabled")
        || lower.contains("unsupported")
        || lower.contains("unexpected behavior")
        || lower.contains("unexpected packet")
        || lower.contains("broken pipe")
        || lower.contains("exit 127")
        || lower.contains("command not found")
}

#[tauri::command]
pub fn sftp_transport_mode(
    mgr: State<'_, SessionManager>,
    sid: String,
) -> Result<SftpTransportStatus, String> {
    mgr.file_transport_status(&sid)
}

pub(crate) async fn bounded<T, E: std::fmt::Display>(
    future: impl Future<Output = Result<T, E>>,
) -> Result<T, String> {
    tokio::time::timeout(Duration::from_secs(30), future)
        .await
        .map_err(|_| "SFTP 请求超时，请检查连接后重试".to_string())?
        .map_err(|e| e.to_string())
}

pub(crate) struct Binding {
    pub handle: Arc<russh::client::Handle<crate::ssh::SshHandler>>,
    pub scope: String,
    pub user: Option<String>,
    pub file_transfer_mode: String,
    pub active_file_transport: Arc<Mutex<FileTransportState>>,
}

pub(crate) fn valid_user(user: &str) -> bool {
    !user.is_empty() && user.len() <= 64 && !user.starts_with('-') && user.bytes().all(|b| b.is_ascii_alphanumeric() || b"_.-$".contains(&b))
}

pub(crate) fn account_scope(scope: &str, user: Option<&str>) -> Result<String, String> {
    let Some(user) = user else { return Ok(scope.into()) };
    if !valid_user(user) { return Err("无效的文件账号".into()); }
    let mut parts: Vec<serde_json::Value> = serde_json::from_str(scope).map_err(|e| e.to_string())?;
    if parts.len() != 6 || parts[0] != "ssh" { return Err("无法识别传输主机".into()); }
    // Retain the login identity and route: sudo sessions must not share direct-login checkpoints.
    parts[1] = serde_json::json!([parts[1], parts[4], "sudo", user]).to_string().into();
    parts[4] = user.into();
    serde_json::to_string(&parts).map_err(|e| e.to_string())
}

fn user_command(user: &str) -> Result<String, String> {
    if !valid_user(user) { return Err("无效的文件账号".into()); }
    Ok(format!("for p in /usr/lib/openssh/sftp-server /usr/libexec/openssh/sftp-server /usr/lib/ssh/sftp-server /usr/lib/sftp-server /usr/libexec/sftp-server; do if test -x \"$p\"; then exec sudo -n -H -u {} -- \"$p\" -d %d; fi; done; exit 127", crate::shell_integration::shell_quote(user)))
}

pub(crate) enum ConnectError {
    FallbackEligible(String),
    Fatal(String),
}

impl ConnectError {
    pub(crate) fn into_message(self) -> String {
        match self {
            Self::FallbackEligible(m) | Self::Fatal(m) => m,
        }
    }
}

pub(crate) async fn open_channel_classified(
    binding: &Binding,
) -> Result<russh::Channel<russh::client::Msg>, ConnectError> {
    let mut channel = bounded(binding.handle.channel_open_session())
        .await
        .map_err(ConnectError::Fatal)?;
    let init_res = if let Some(user) = &binding.user {
        let cmd = user_command(user).map_err(ConnectError::Fatal)?;
        bounded(channel.exec(true, cmd)).await
    } else {
        bounded(channel.request_subsystem(true, "sftp")).await
    };
    init_res.map_err(|err| {
        if is_sftp_fallback_eligible(binding.handle.is_closed(), &err) {
            ConnectError::FallbackEligible(err)
        } else {
            ConnectError::Fatal(err)
        }
    })?;
    // russh 0.63 queues `request_subsystem`/`exec` without awaiting the server's
    // SSH_MSG_CHANNEL_SUCCESS / SSH_MSG_CHANNEL_FAILURE reply. Consume that reply
    // before handing the channel to `into_stream()` so declined SFTP subsystems
    // fail immediately instead of stalling until timeout.
    loop {
        match tokio::time::timeout(Duration::from_secs(15), channel.wait()).await {
            Err(_) => {
                let _ = channel.close().await;
                return Err(ConnectError::Fatal(
                    "SFTP 请求超时，请检查连接后重试".into(),
                ));
            }
            Ok(Some(russh::ChannelMsg::Success)) => break,
            Ok(Some(russh::ChannelMsg::Failure)) => {
                let _ = channel.close().await;
                let reason = if binding.user.is_some() {
                    "远端拒绝启动 SFTP 执行通道（channel failure）"
                } else {
                    "远端服务器已禁用或拒绝 SFTP 子系统（subsystem request failed）"
                };
                return Err(ConnectError::FallbackEligible(reason.into()));
            }
            Ok(Some(
                russh::ChannelMsg::WindowAdjusted { .. }
                | russh::ChannelMsg::XonXoff { .. }
                | russh::ChannelMsg::ExtendedData { .. },
            )) => continue,
            Ok(Some(russh::ChannelMsg::ExitStatus { exit_status })) => {
                let _ = channel.close().await;
                return Err(ConnectError::FallbackEligible(format!(
                    "远端 sftp-server 提前退出（exit {exit_status}）"
                )));
            }
            Ok(Some(russh::ChannelMsg::Eof | russh::ChannelMsg::Close)) | Ok(None) => {
                let err = "SFTP 通道提前关闭（Unexpected EOF）".to_string();
                return if is_sftp_fallback_eligible(binding.handle.is_closed(), &err) {
                    Err(ConnectError::FallbackEligible(err))
                } else {
                    Err(ConnectError::Fatal(err))
                };
            }
            Ok(Some(russh::ChannelMsg::Data { .. })) => {
                let _ = channel.close().await;
                return Err(ConnectError::FallbackEligible(
                    "远端 SFTP 子系统返回了非预期响应（unexpected packet）".into(),
                ));
            }
            Ok(Some(_)) => continue,
        }
    }
    Ok(channel)
}

pub(crate) async fn open_channel(binding: &Binding) -> Result<russh::Channel<russh::client::Msg>, String> {
    open_channel_classified(binding)
        .await
        .map_err(ConnectError::into_message)
}

pub(crate) async fn connect_binding_classified(
    binding: &Binding,
) -> Result<SftpSession, ConnectError> {
    let channel = open_channel_classified(binding).await?;
    bounded(SftpSession::new_with_config(channel.into_stream(), transfer_config()))
        .await
        .map_err(|error| {
            let formatted = match &binding.user {
                Some(user) => format!(
                    "无法以 {user} 启动 SFTP：需要登录账号已获准免密 sudo 到该用户，且服务器安装了 sftp-server。可改用该用户直接登录。{error}"
                ),
                None => error.clone(),
            };
            if is_sftp_fallback_eligible(binding.handle.is_closed(), &error) {
                ConnectError::FallbackEligible(formatted)
            } else {
                ConnectError::Fatal(formatted)
            }
        })
}

pub(crate) enum FileSession {
    Sftp(SftpSession),
    Scp,
}

pub(crate) async fn resolve_session(
    mgr: &SessionManager,
    sid: &str,
    binding: &Binding,
) -> Result<FileSession, String> {
    if should_use_scp(binding) {
        return Ok(FileSession::Scp);
    }
    match connect_binding_classified(binding).await {
        Ok(session) => Ok(FileSession::Sftp(session)),
        Err(ConnectError::FallbackEligible(reason)) if binding.file_transfer_mode == "auto" => {
            latch_scp_fallback(mgr, sid, reason);
            Ok(FileSession::Scp)
        }
        Err(err) => Err(err.into_message()),
    }
}

// Terminal completion stays under the SSH login identity even when the file panel uses sudo.
pub(crate) async fn list_login_dir(
    mgr: &SessionManager,
    sid: &str,
    path: &str,
) -> Result<Directory, String> {
    let mut binding = mgr.sftp_binding(sid)?;
    binding.user = None;
    match resolve_session(mgr, sid, &binding).await? {
        FileSession::Sftp(session) => {
            let result = list(&session, path).await;
            let _ = session.close().await;
            result
        }
        FileSession::Scp => {
            let (canon, entries) = scp::list_dir(&binding.handle, path, None).await?;
            Ok(Directory {
                path: canon,
                entries,
            })
        }
    }
}

#[derive(Serialize)]
pub struct Accounts { user: Option<String>, users: Vec<String> }
fn account_names(passwd: &str) -> Vec<String> {
    let mut users: Vec<String> = passwd.lines().filter_map(|line| {
        let fields: Vec<_> = line.split(':').collect();
        if fields.len() != 7 || !valid_user(fields[0]) { return None; }
        let uid = fields[2].parse::<u32>().ok()?;
        (uid == 0 || (uid >= 1000 && !fields[6].ends_with("nologin") && !fields[6].ends_with("false")))
            .then(|| fields[0].to_owned())
    }).collect();
    users.sort(); users.dedup(); users.truncate(256); users
}
#[tauri::command]
pub async fn sftp_users(mgr: State<'_, SessionManager>, sid: String) -> Result<Accounts, String> {
    let binding = mgr.sftp_binding(&sid)?;
    let (output, code, interrupted, truncated) = crate::ssh::exec_once(&binding.handle, "getent passwd 2>/dev/null || cat /etc/passwd", 10, &CancellationToken::new()).await?;
    if interrupted || truncated || code != Some(0) { return Err("无法读取远端用户列表".into()); }
    Ok(Accounts { user: binding.user, users: account_names(&output) })
}
#[tauri::command]
pub async fn sftp_set_user(mgr: State<'_, SessionManager>, transfers: State<'_, Transfers>, editors: State<'_, crate::sftp_editor::DirtyEditors>, sid: String, user: Option<String>) -> Result<(), String> {
    let available = || -> Result<(), String> {
        if transfers.has_running(&sid)? || editors.contains(&sid) {
            return Err("请先结束传输并保存文件，再切换文件账号".into());
        }
        Ok(())
    };
    available()?;
    let mut binding = mgr.sftp_binding(&sid)?;
    if let Some(user) = &user { if !valid_user(user) { return Err("无效的文件账号".into()); } }
    binding.user = user;
    if should_use_scp(&binding) {
        scp::canonicalize(&binding.handle, ".", binding.user.as_deref()).await?;
    } else {
        match connect_binding_classified(&binding).await {
            Ok(session) => {
                let result = bounded(session.canonicalize(".")).await;
                let _ = session.close().await;
                result?;
            }
            Err(ConnectError::FallbackEligible(reason)) if binding.file_transfer_mode == "auto" => {
                // Only latch to SCP if sudo/POSIX canonicalize succeeds for the requested user.
                if scp::canonicalize(&binding.handle, ".", binding.user.as_deref())
                    .await
                    .is_ok()
                {
                    latch_scp_fallback(&mgr, &sid, reason);
                } else {
                    return Err(reason);
                }
            }
            Err(err) => return Err(err.into_message()),
        }
    }
    available()?;
    mgr.set_sftp_user(&sid, &binding)
}

fn transfer_config() -> russh_sftp::client::Config {
    russh_sftp::client::Config { max_concurrent_reads: 32, max_concurrent_writes: 64, request_timeout_secs: 30, ..Default::default() }
}

fn valid_path(path: &str) -> Result<(), String> {
    if path.is_empty() || path.contains('\0') {
        return Err("路径不能为空或包含空字符".into());
    }
    Ok(())
}

pub(crate) fn child_path(dir: &str, name: &str) -> Result<String, String> {
    valid_path(dir)?;
    if name.is_empty() || name == "." || name == ".." || name.contains(['/', '\\', '\0']) {
        return Err("文件名不能为空、为 . / .. 或包含路径分隔符".into());
    }
    Ok(format!("{}/{}", dir.trim_end_matches('/'), name))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteEntry {
    pub(crate) name: String,
    pub(crate) kind: &'static str,
    pub(crate) size: Option<u64>,
    pub(crate) modified: Option<u32>,
}
#[derive(Serialize)]
pub struct Directory {
    pub(crate) path: String,
    pub(crate) entries: Vec<RemoteEntry>,
}

pub async fn list(session: &SftpSession, path: &str) -> Result<Directory, String> {
    valid_path(path)?;
    let path = if path == "~" || path.starts_with("~/") {
        let home = bounded(session.canonicalize(".")).await?;
        format!("{}{}", home.trim_end_matches('/'), &path[1..])
    } else { path.to_owned() };
    let path = bounded(session.canonicalize(&path)).await?;
    // ponytail: one directory is loaded in memory; add paged readdir for very large directories.
    let mut entries = Vec::new();
    for entry in bounded(session.read_dir(&path)).await? {
        let name = entry.file_name();
        // An untrusted server must not turn a row into an operation outside its parent.
        if child_path(&path, &name).is_err() {
            continue;
        }
        let meta = entry.metadata();
        // Use exact file_type: russh-sftp 3.x is_regular/is_dir test overlapping mode bits.
        entries.push(RemoteEntry {
            name,
            kind: if meta.file_type().is_dir() {
                "directory"
            } else if meta.file_type().is_symlink() {
                "link"
            } else if meta.file_type().is_file() {
                "file"
            } else {
                "other"
            },
            size: meta.size,
            modified: meta.mtime,
        });
    }
    entries.sort_by(|a, b| (a.kind != "directory", &a.name).cmp(&(b.kind != "directory", &b.name)));
    Ok(Directory { path, entries })
}

#[tauri::command]
pub async fn sftp_list(
    mgr: State<'_, SessionManager>,
    sid: String,
    path: String,
) -> Result<Directory, String> {
    let binding = mgr.sftp_binding(&sid)?;
    match resolve_session(&mgr, &sid, &binding).await? {
        FileSession::Sftp(session) => {
            let result = list(&session, &path).await;
            let _ = session.close().await;
            result
        }
        FileSession::Scp => {
            let (canon, entries) =
                scp::list_dir(&binding.handle, &path, binding.user.as_deref()).await?;
            Ok(Directory {
                path: canon,
                entries,
            })
        }
    }
}

pub async fn change(
    session: &SftpSession,
    dir: &str,
    name: &str,
    action: &str,
    new_name: Option<&str>,
) -> Result<(), String> {
    let path = child_path(dir, name)?;
    match action {
        "rename" => {
            let new_path = child_path(dir, new_name.ok_or("请输入新名称")?)?;
            // SSH_FXP_RENAME (v3), deliberately NOT posix-rename: existing destination is an error.
            bounded(session.rename(path, new_path)).await
        }
        "delete" => {
            let meta = bounded(session.symlink_metadata(&path)).await?;
            if meta.file_type().is_dir() {
                bounded(session.remove_dir(path)).await
            } else {
                bounded(session.remove_file(path)).await
            }
        }
        _ => Err("不支持的文件操作".into()),
    }
}

#[tauri::command]
pub async fn sftp_change(
    mgr: State<'_, SessionManager>,
    sid: String,
    dir: String,
    name: String,
    action: String,
    new_name: Option<String>,
) -> Result<(), String> {
    let binding = mgr.sftp_binding(&sid)?;
    match resolve_session(&mgr, &sid, &binding).await? {
        FileSession::Sftp(session) => {
            let result = change(&session, &dir, &name, &action, new_name.as_deref()).await;
            let _ = session.close().await;
            result
        }
        FileSession::Scp => {
            let path = child_path(&dir, &name)?;
            let user = binding.user.as_deref();
            match action.as_str() {
                "rename" => {
                    let new_path =
                        child_path(&dir, new_name.as_deref().ok_or("请输入新名称")?)?;
                    scp::rename_no_clobber(&binding.handle, &path, &new_path, user).await
                }
                "delete" => {
                    let meta = scp::stat(&binding.handle, &path, user)
                        .await?
                        .ok_or("目标不存在")?;
                    scp::remove(&binding.handle, &path, meta.is_dir(), user).await
                }
                _ => Err("不支持的文件操作".into()),
            }
        }
    }
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Progress {
    transferred: u64,
    total: u64,
}

static SFTP_PERFORMANCE_MODE: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
static SFTP_ASCII_LINE_MODE: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

#[tauri::command]
pub fn sftp_set_transfer_mode(performance: bool) -> bool {
    SFTP_PERFORMANCE_MODE.store(performance, std::sync::atomic::Ordering::Relaxed);
    performance
}

#[tauri::command]
pub fn sftp_get_transfer_mode() -> bool {
    SFTP_PERFORMANCE_MODE.load(std::sync::atomic::Ordering::Relaxed)
}

#[tauri::command]
pub fn sftp_set_line_mode(ascii: bool) -> bool {
    SFTP_ASCII_LINE_MODE.store(ascii, std::sync::atomic::Ordering::Relaxed);
    ascii
}

#[tauri::command]
pub fn sftp_get_line_mode() -> bool {
    SFTP_ASCII_LINE_MODE.load(std::sync::atomic::Ordering::Relaxed)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AsciiLineMode {
    Binary,
    UploadToLf,
    DownloadToLocal,
}

/// Transform a byte chunk for ASCII line-ending conversion while carrying trailing `\r` across
/// chunk boundaries. On upload: `\r\n` -> `\n` (Unix server). On download: on Windows `\n` -> `\r\n`,
/// on Unix `\r\n` -> `\n`.
pub(crate) fn convert_ascii_chunk(
    chunk: &[u8],
    mode: AsciiLineMode,
    pending_cr: &mut bool,
    out: &mut Vec<u8>,
) {
    out.clear();
    out.reserve(chunk.len() + 16);
    let to_crlf = cfg!(windows) && mode == AsciiLineMode::DownloadToLocal;
    for &b in chunk {
        if *pending_cr {
            *pending_cr = false;
            if b == b'\n' {
                if to_crlf {
                    out.extend_from_slice(b"\r\n");
                } else {
                    out.push(b'\n');
                }
                continue;
            } else {
                out.push(b'\r');
            }
        }
        if b == b'\r' {
            *pending_cr = true;
        } else if b == b'\n' {
            if to_crlf {
                out.extend_from_slice(b"\r\n");
            } else {
                out.push(b'\n');
            }
        } else {
            out.push(b);
        }
    }
}

async fn copy_with_mode<R: AsyncRead + Unpin, W: AsyncWrite + Unpin>(
    reader: &mut R,
    writer: &mut W,
    total: u64,
    progress: &impl Fn(Progress),
    limiter: Option<Arc<crate::transfer_queue::BandwidthLimiter>>,
    cancel: &CancellationToken,
    requested_mode: AsciiLineMode,
) -> Result<(), String> {
    let buf_size = if SFTP_PERFORMANCE_MODE.load(std::sync::atomic::Ordering::Relaxed) {
        512 * 1024
    } else {
        128 * 1024
    };
    let mut buf = vec![0; buf_size];
    let mut converted = Vec::new();
    let mut mode = requested_mode;
    let mut sniffed = false;
    let mut pending_cr = false;
    let mut transferred = 0;
    let mut last = std::time::Instant::now();
    progress(Progress { transferred, total });
    loop {
        if cancel.is_cancelled() {
            return Err("已取消传输，断点保留".into());
        }
        let chunk_len = limiter
            .as_ref()
            .map_or(buf.len(), |lim| lim.suggested_chunk_size(buf.len()));
        let n = bounded(reader.read(&mut buf[..chunk_len])).await?;
        if n == 0 {
            break;
        }
        if transferred + n as u64 > total {
            return Err("源文件在传输期间变大，请重试".into());
        }
        if let Some(lim) = &limiter {
            lim.consume(n, cancel).await?;
        }
        if mode != AsciiLineMode::Binary && !sniffed {
            sniffed = true;
            // Binary safeguard: if the first 8 KiB contain NUL bytes, never corrupt binary data
            let sample = &buf[..n.min(8192)];
            if sample.contains(&0) {
                mode = AsciiLineMode::Binary;
            }
        }
        if mode != AsciiLineMode::Binary {
            convert_ascii_chunk(&buf[..n], mode, &mut pending_cr, &mut converted);
            if !converted.is_empty() {
                bounded(writer.write_all(&converted)).await?;
            }
        } else {
            bounded(writer.write_all(&buf[..n])).await?;
        }
        transferred += n as u64;
        if last.elapsed() >= Duration::from_millis(100) {
            progress(Progress { transferred, total });
            last = std::time::Instant::now();
        }
    }
    if pending_cr {
        bounded(writer.write_all(b"\r")).await?;
    }
    if transferred != total {
        return Err("源文件在传输期间变小，请重试".into());
    }
    bounded(writer.flush()).await?;
    progress(Progress { transferred, total });
    Ok(())
}

// ponytail: pre-scan at most 10,000 entries / 64 levels, then transfer sequentially.
// A streaming queue is only needed if real workloads exceed these explicit bounds.
const MAX_ITEMS: usize = 10_000;
const MAX_DEPTH: usize = 64;

#[derive(Clone, Default, Serialize, Deserialize)]
struct TransferItem {
    local: PathBuf,
    remote: String,
    directory: bool,
    size: u64,
    #[serde(default)]
    source: Option<FileSnapshot>,
    #[serde(default)]
    existing: Option<FileSnapshot>,
    #[serde(default)]
    skip: bool,
    #[serde(default)]
    merge: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
struct FileSnapshot { size: u64, modified: Option<u32>, permissions: Option<u32>, directory: bool }

async fn local_file_snapshot(local: &Path) -> Result<Option<FileSnapshot>, String> {
    let meta = match tokio::fs::symlink_metadata(local).await {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.to_string()),
    };
    if !meta.is_file() && !meta.is_dir() {
        return Err("目标包含符号链接或特殊文件，已停止".into());
    }
    #[cfg(unix)]
    let permissions = {
        use std::os::unix::fs::PermissionsExt;
        Some(meta.permissions().mode() & 0o777)
    };
    #[cfg(not(unix))]
    let permissions = None;
    Ok(Some(FileSnapshot {
        size: meta.len(),
        modified: meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .and_then(|d| d.as_secs().try_into().ok()),
        permissions,
        directory: meta.is_dir(),
    }))
}

async fn file_snapshot(session: &SftpSession, local: &Path, remote: &str, local_side: bool) -> Result<Option<FileSnapshot>, String> {
    if local_side {
        local_file_snapshot(local).await
    } else {
        let result = tokio::time::timeout(std::time::Duration::from_secs(30), session.symlink_metadata(remote)).await.map_err(|_| "读取文件属性超时")?;
        let meta = match result {
            Ok(m) => m,
            Err(russh_sftp::client::error::Error::Status(s)) if s.status_code == russh_sftp::protocol::StatusCode::NoSuchFile => return Ok(None),
            Err(e) => return Err(e.to_string()),
        };
        if !meta.file_type().is_file() && !meta.file_type().is_dir() { return Err("目标包含符号链接或特殊文件，已停止".into()); }
        Ok(Some(FileSnapshot { size: meta.size.unwrap_or(0), modified: meta.mtime, permissions: meta.permissions.map(|m| m & 0o777), directory: meta.file_type().is_dir() }))
    }
}

#[derive(Clone, Copy, Default, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum ConflictPolicy { #[default] Abort, Skip, Replace }

async fn resolve_conflicts(session: &SftpSession, items: &mut [TransferItem], uploading: bool, policy: ConflictPolicy) -> Result<(), String> {
    for item in items {
        let existing = file_snapshot(session, &item.local, &item.remote, !uploading).await?;
        if let Some(existing) = existing {
            if policy == ConflictPolicy::Abort { return Err(format!("目标已存在：{}。请在传输选项选择合并跳过或覆盖并保留备份。", item.remote)); }
            if existing.directory != item.directory { return Err(format!("文件与目录类型冲突：{}", item.remote)); }
            if item.directory { item.merge = true; }
            else if policy == ConflictPolicy::Skip { item.skip = true; }
            else { item.existing = Some(existing); }
        }
    }
    Ok(())
}

async fn preserve_local_metadata(local: &Path, attrs: &FileSnapshot) -> Result<(), String> {
    let path = local.to_owned();
    let attrs = attrs.clone();
    tokio::task::spawn_blocking(move || -> Result<(), String> {
        if let Some(time) = attrs.modified {
            let times = std::fs::FileTimes::new()
                .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(time.into()));
            #[cfg(windows)]
            {
                if !attrs.directory && !path.is_dir() {
                    use std::os::windows::fs::OpenOptionsExt;
                    // Windows SetFileTime requires FILE_WRITE_ATTRIBUTES (0x0100);
                    // fall back to write(true) if needed.
                    let file = std::fs::OpenOptions::new()
                        .access_mode(0x0100)
                        .open(&path)
                        .or_else(|_| std::fs::OpenOptions::new().write(true).open(&path))
                        .map_err(|e| e.to_string())?;
                    file.set_times(times).map_err(|e| e.to_string())?;
                }
            }
            #[cfg(not(windows))]
            {
                let file = std::fs::File::open(&path).map_err(|e| e.to_string())?;
                file.set_times(times).map_err(|e| e.to_string())?;
            }
        }
        #[cfg(unix)]
        if let Some(mode) = attrs.permissions {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode & 0o777))
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    })
    .await
    .map_err(|e| e.to_string())?
}

async fn preserve_metadata(session: &SftpSession, local: &Path, remote: &str, local_side: bool, attrs: &FileSnapshot) -> Result<(), String> {
    if local_side {
        preserve_local_metadata(local, attrs).await
    } else {
        bounded(session.set_metadata(remote, russh_sftp::protocol::FileAttributes {
            permissions: attrs.permissions.map(|p| p & 0o777), mtime: attrs.modified, atime: attrs.modified, ..Default::default()
        })).await
    }
}

fn is_hard_link_unsupported(err: &std::io::Error) -> bool {
    if matches!(
        err.kind(),
        std::io::ErrorKind::AlreadyExists | std::io::ErrorKind::NotFound
    ) {
        return false;
    }
    if matches!(
        err.kind(),
        std::io::ErrorKind::Unsupported
            | std::io::ErrorKind::CrossesDevices
            | std::io::ErrorKind::PermissionDenied
    ) {
        return true;
    }
    #[cfg(unix)]
    {
        matches!(
            err.raw_os_error(),
            Some(
                libc::EPERM
                    | libc::EOPNOTSUPP
                    | libc::EXDEV
                    | libc::ENOSYS
                    | libc::EINVAL
                    | libc::EMLINK
            )
        )
    }
    #[cfg(windows)]
    {
        matches!(err.raw_os_error(), Some(1 | 17 | 50 | 1142))
    }
    #[cfg(not(any(unix, windows)))]
    {
        false
    }
}

async fn copy_local_no_clobber(src: &Path, dst: &Path) -> Result<(), String> {
    let mut reader = tokio::fs::File::open(src)
        .await
        .map_err(|e| e.to_string())?;
    let mut options = tokio::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let permissions = reader.metadata().await.map_err(|e| e.to_string())?.permissions();
        options.mode(permissions.mode() & 0o777);
    }
    let mut writer = options
        .open(dst)
        .await
        .map_err(|e| e.to_string())?;
    let copy_res = async {
        tokio::io::copy(&mut reader, &mut writer).await?;
        writer.sync_all().await
    }
    .await;
    drop(writer);
    if let Err(err) = copy_res {
        let _ = tokio::fs::remove_file(dst).await;
        return Err(err.to_string());
    }
    if let Ok(meta) = tokio::fs::metadata(src).await {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = tokio::fs::set_permissions(
                dst,
                std::fs::Permissions::from_mode(meta.permissions().mode() & 0o777),
            )
            .await;
        }
        if let Ok(mtime) = meta.modified() {
            let dst_owned = dst.to_path_buf();
            let _ = tokio::task::spawn_blocking(move || {
                #[cfg(windows)]
                let opened = {
                    use std::os::windows::fs::OpenOptionsExt;
                    std::fs::OpenOptions::new()
                        .access_mode(0x0100)
                        .open(&dst_owned)
                        .or_else(|_| std::fs::OpenOptions::new().write(true).open(&dst_owned))
                };
                #[cfg(not(windows))]
                let opened = std::fs::File::open(&dst_owned);
                if let Ok(f) = opened {
                    let _ = f.set_times(std::fs::FileTimes::new().set_modified(mtime));
                }
            })
            .await;
        }
    }
    Ok(())
}

/// Move or copy a local file without clobbering an existing destination.
/// Uses `hard_link` first for atomic no-clobber semantics; falls back safely on
/// filesystems where hard links are unsupported (e.g. FAT32/exFAT/SMB/FUSE).
async fn move_local_no_clobber_with(
    src: &Path,
    dst: &Path,
    remove_src: bool,
    link_future: impl Future<Output = std::io::Result<()>>,
) -> Result<(), String> {
    match link_future.await {
        Ok(()) => {}
        Err(e) if is_hard_link_unsupported(&e) => copy_local_no_clobber(src, dst).await?,
        Err(e) => return Err(e.to_string()),
    }
    if remove_src {
        tokio::fs::remove_file(src)
            .await
            .map_err(|e| format!("目标已就位，但源路径清理失败：{e}"))?;
    }
    Ok(())
}

async fn publish_local(src: &Path, dst: &Path) -> Result<(), String> {
    move_local_no_clobber_with(src, dst, true, tokio::fs::hard_link(src, dst)).await
}

// Move the reviewed old destination to a unique backup. Publishing remains no-clobber.
// SFTP has no compare-and-swap rename: concurrent external writers still require coordination.
async fn prepare_replace(session: &SftpSession, item: &TransferItem, uploading: bool, temp: &str) -> Result<(), String> {
    let Some(expected) = &item.existing else { return Ok(()) };
    let backup = format!("{temp}.bak");
    let local_backup = item.local.with_file_name(&backup);
    let found = file_snapshot(session, &item.local, &item.remote, !uploading).await?;
    let saved = file_snapshot(session, &local_backup, &backup, !uploading).await?;
    if saved.is_some() {
        if found.is_none() && saved.as_ref() == Some(expected) { return Ok(()) }
        return Err(format!("覆盖步骤状态待核实；备份已保留：{backup}"));
    }
    if found.as_ref() != Some(expected) { return Err("目标在扫描后已变化，未覆盖".into()); }
    if uploading { bounded(session.rename(&item.remote, &backup)).await?; }
    else {
        move_local_no_clobber_with(
            &item.local,
            &local_backup,
            true,
            tokio::fs::hard_link(&item.local, &local_backup),
        )
        .await?;
    }
    Ok(())
}

async fn restore_after_publish_failure(session:&SftpSession,item:&TransferItem,uploading:bool,temp:&str,error:String)->String {
    if item.existing.is_none(){return error;}
    let backup=format!("{temp}.bak");
    // Both operations refuse to overwrite a destination created by another process.
    let restored = if uploading { bounded(session.rename(&backup,&item.remote)).await }
        else {
            let local_backup = item.local.with_file_name(&backup);
            move_local_no_clobber_with(
                &local_backup,
                &item.local,
                false,
                tokio::fs::hard_link(&local_backup, &item.local),
            )
            .await
        };
    match restored { Ok(())=>format!("{error}；原文件已恢复，请核实后重新发起传输"),Err(e)=>format!("{error}；原文件恢复失败（{e}），备份保留：{backup}") }
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BatchProgress {
    transferred: u64,
    total: u64,
    items_done: usize,
    items_total: usize,
    current_path: String,
    phase: &'static str,
}

pub(crate) fn local_child(parent: &Path, name: &str) -> Result<PathBuf, String> {
    child_path("/", name)?;
    let mut components = Path::new(name).components();
    if !matches!(components.next(), Some(std::path::Component::Normal(_)))
        || components.next().is_some()
    {
        return Err(format!("不安全的文件名：{name}"));
    }
    #[cfg(windows)]
    {
        let stem = name.split('.').next().unwrap_or("").to_ascii_uppercase();
        if name.contains(['<', '>', ':', '"', '|', '?', '*'])
            || name.ends_with(['.', ' '])
            || ["CON", "PRN", "AUX", "NUL"].contains(&stem.as_str())
            || (stem.len() == 4
                && (stem.starts_with("COM") || stem.starts_with("LPT"))
                && stem.as_bytes()[3].is_ascii_digit())
        {
            return Err(format!("本地系统不支持该文件名：{name}"));
        }
    }
    Ok(parent.join(name))
}

async fn plan_transfer(
    session: &SftpSession,
    roots: Vec<(PathBuf, String)>,
    uploading: bool,
) -> Result<Vec<TransferItem>, String> {
    let mut queue: VecDeque<_> = roots
        .into_iter()
        .map(|(local, remote)| (local, remote, 0))
        .collect();
    let mut items = Vec::new();
    let mut seen = HashSet::new();
    while let Some((local, remote, depth)) = queue.pop_front() {
        if depth > MAX_DEPTH || items.len() + queue.len() >= MAX_ITEMS {
            return Err("目录过大：每次最多 10,000 项、64 层，请分批传输".into());
        }
        if !seen.insert((local.clone(), remote.clone())) {
            return Err(format!("重复文件路径：{remote}"));
        }
        let (directory, regular, size) = if uploading {
            let meta = tokio::fs::symlink_metadata(&local)
                .await
                .map_err(|e| format!("{}：{e}", local.display()))?;
            (meta.is_dir(), meta.is_file(), meta.len())
        } else {
            let meta = bounded(session.symlink_metadata(&remote)).await?;
            (
                meta.file_type().is_dir(),
                meta.file_type().is_file(),
                meta.size.unwrap_or(0),
            )
        };
        if !directory && !regular {
            return Err(format!(
                "不传输符号链接或特殊文件：{}",
                if uploading {
                    local.display().to_string()
                } else {
                    remote
                }
            ));
        }
        if directory {
            if uploading {
                let mut dir = tokio::fs::read_dir(&local)
                    .await
                    .map_err(|e| e.to_string())?;
                while let Some(entry) = dir.next_entry().await.map_err(|e| e.to_string())? {
                    if items.len() + queue.len() + 1 >= MAX_ITEMS {
                        return Err("目录超过 10,000 项，请分批传输".into());
                    }
                    let name = entry
                        .file_name()
                        .into_string()
                        .map_err(|_| "不支持非 UTF-8 文件名")?;
                    queue.push_back((entry.path(), child_path(&remote, &name)?, depth + 1));
                }
            } else {
                for entry in bounded(session.read_dir(&remote)).await? {
                    if items.len() + queue.len() + 1 >= MAX_ITEMS {
                        return Err("目录超过 10,000 项，请分批传输".into());
                    }
                    let name = entry.file_name();
                    queue.push_back((
                        local_child(&local, &name)?,
                        child_path(&remote, &name)?,
                        depth + 1,
                    ));
                }
            }
        }
        items.push(TransferItem {
            source: file_snapshot(session, &local, &remote, uploading).await?,
            local,
            remote,
            directory,
            size: if directory { 0 } else { size },
            ..Default::default()
        });
    }
    Ok(items)
}
