//! Ephemeral loopback-only TLS bridge between Desktop Conch and local `conch mcp-serve`.
//!
//! Why this exists:
//! When an external AI client (Codex, Claude, Cursor, Antigravity) spawns headless
//! `conch mcp-serve` in the background while Desktop Conch is already running:
//! 1. Desktop Conch already holds live authenticated SSH sessions (`desktop_terminal`) and
//!    runs in an interactive GUI session that can access/prompt the macOS Keychain.
//! 2. Background/sandboxed or ad-hoc-upgraded `conch mcp-serve` child processes often hit
//!    macOS Keychain `errSecInteractionNotAllowed` (-25308) / `errSecAuthFailed` (-25293)
//!    because macOS cannot present a GUI authorization prompt to a headless child process.
//!
//! Security model:
//! - Desktop Conch binds an ephemeral loopback listener on `127.0.0.1:0` with a fresh
//!   per-launch self-signed TLS cert and a fresh 256-bit random Bearer token (ZERO Keychain
//!   read required to start; ZERO user passwords, SSH keys, or vault secrets ever written).
//! - The descriptor is written atomically to `<app_data_dir>/desktop-bridge.json` with
//!   strict `0600` owner-only permissions and deleted on Desktop shutdown.
//! - Every client validates symlink refusal, owner-only permissions, PID liveness, TLS cert
//!   pinning, and enforces its own CLI `--hosts`/`--envs`/`--no-local` allowlists BEFORE
//!   forwarding any read-only call, so no privilege escalation is possible.

use super::{
    jobs::{JobSink, StreamExecOutcome},
    now_epoch_ms, McpSessionInfo,
};
use crate::{monitor, pty::ExecResult};
use base64::{engine::general_purpose::STANDARD, Engine};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};
use tokio_util::sync::CancellationToken;

pub const BRIDGE_FILENAME: &str = "desktop-bridge.json";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopBridgeDescriptor {
    pub pid: u32,
    pub port: u16,
    pub cert_der_base64: String,
    pub token: String,
    pub started_at_ms: u64,
}

pub fn descriptor_path(data_dir: &Path) -> PathBuf {
    data_dir.join(BRIDGE_FILENAME)
}

/// Create a fresh per-launch TLS acceptor and base64 DER cert for `127.0.0.1`.
pub(crate) fn create_ephemeral_tls() -> Result<(tokio_rustls::TlsAcceptor, String), String> {
    let pair = rcgen::generate_simple_self_signed(vec!["127.0.0.1".into()])
        .map_err(|e| format!("生成桌面桥接 TLS 证书失败：{e}"))?;
    let cert_der = pair.cert.der().clone();
    let key = rustls::pki_types::PrivatePkcs8KeyDer::from(pair.signing_key.serialize_der()).into();
    let tls = rustls::ServerConfig::builder_with_provider(std::sync::Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .map_err(|e| e.to_string())?
    .with_no_client_auth()
    .with_single_cert(vec![cert_der.clone()], key)
    .map_err(|e| e.to_string())?;
    Ok((
        tokio_rustls::TlsAcceptor::from(std::sync::Arc::new(tls)),
        STANDARD.encode(cert_der),
    ))
}

/// Atomically persist `<data_dir>/desktop-bridge.json` with strict `0o600` permissions on Unix.
pub fn write_descriptor_atomic(data_dir: &Path, desc: &DesktopBridgeDescriptor) -> Result<PathBuf, String> {
    std::fs::create_dir_all(data_dir)
        .map_err(|e| format!("无法创建桥接目录 {}：{e}", data_dir.display()))?;
    let target = descriptor_path(data_dir);
    let tmp = data_dir.join(format!(".{BRIDGE_FILENAME}.{}.tmp", desc.pid));
    let payload = serde_json::to_vec(desc).map_err(|e| e.to_string())?;

    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&tmp)
            .map_err(|e| format!("写入桌面桥接文件失败：{e}"))?;
        f.write_all(&payload)
            .map_err(|e| format!("写入桌面桥接文件失败：{e}"))?;
        let _ = f.sync_all();
    }
    #[cfg(not(unix))]
    {
        std::fs::write(&tmp, &payload).map_err(|e| format!("写入桌面桥接文件失败：{e}"))?;
    }

    std::fs::rename(&tmp, &target).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("发布桌面桥接文件失败：{e}")
    })?;
    Ok(target)
}

/// Remove `<data_dir>/desktop-bridge.json` only if it still belongs to `expected_pid`.
pub fn remove_descriptor_if_owned(data_dir: &Path, expected_pid: u32) {
    let target = descriptor_path(data_dir);
    let Ok(raw) = std::fs::read(&target) else {
        return;
    };
    if let Ok(desc) = serde_json::from_slice::<DesktopBridgeDescriptor>(&raw) {
        if desc.pid == expected_pid {
            let _ = std::fs::remove_file(&target);
        }
    }
}

fn is_pid_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    #[cfg(unix)]
    {
        if pid > i32::MAX as u32 {
            return false;
        }
        // SAFETY: kill(pid, 0) checks process existence without delivering any signal.
        let rc = unsafe { libc::kill(pid as i32, 0) };
        if rc == 0 {
            return true;
        }
        let err = std::io::Error::last_os_error();
        matches!(err.raw_os_error(), Some(libc::EPERM))
    }
    #[cfg(not(unix))]
    {
        let _ = pid;
        true
    }
}

/// Load and validate an active Desktop Conch bridge descriptor if Desktop Conch is running.
pub fn load_active(data_dir: &Path) -> Option<DesktopBridgeDescriptor> {
    let path = descriptor_path(data_dir);
    let meta = std::fs::symlink_metadata(&path).ok()?;
    if !meta.file_type().is_file() {
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        // Refuse tampered group/world-readable bridge descriptors.
        if (meta.permissions().mode() & 0o077) != 0 {
            return None;
        }
    }
    if meta.len() > 32 * 1024 {
        return None;
    }
    let raw = std::fs::read(&path).ok()?;
    let desc: DesktopBridgeDescriptor = serde_json::from_slice(&raw).ok()?;
    if desc.port < 1024
        || desc.token.len() < 32
        || desc.cert_der_base64.is_empty()
        || desc.cert_der_base64.len() > 16384
    {
        return None;
    }
    if !is_pid_alive(desc.pid) {
        return None;
    }
    Some(desc)
}

/// Detect whether an error stems from OS Keychain / credential vault access failure.
pub fn is_keychain_error(err: &str) -> bool {
    let lower = err.to_ascii_lowercase();
    err.contains("钥匙串")
        || err.contains("凭据命名空间")
        || err.contains("系统凭据")
        || err.contains("凭据管理器")
        || err.contains("存储被锁定")
        || err.contains("访问未获授权")
        || lower.contains("keychain")
        || lower.contains("errsec")
        || lower.contains("-25308")
        || lower.contains("-25293")
        || lower.contains("secret service")
        || lower.contains("nostorageaccess")
}

/// Invoke an MCP tool over the pinned-TLS loopback Desktop bridge.
pub async fn call_tool(
    desc: &DesktopBridgeDescriptor,
    tool_name: &str,
    arguments: Value,
    timeout_secs: u64,
) -> Result<String, String> {
    call_tool_scoped(desc, tool_name, arguments, timeout_secs, None).await
}

/// Invoke an MCP tool over the pinned-TLS loopback Desktop bridge while strictly intersecting
/// the bridge listener's allowed environments with `scope_envs` (preventing any scope widening
/// on indirect topology/DB/K8s/observability discovery).
pub async fn call_tool_scoped(
    desc: &DesktopBridgeDescriptor,
    tool_name: &str,
    arguments: Value,
    timeout_secs: u64,
    scope_envs: Option<&[String]>,
) -> Result<String, String> {
    call_tool_with_policy(desc, tool_name, arguments, timeout_secs, scope_envs, None).await
}

/// Invoke an MCP tool over the pinned-TLS loopback Desktop bridge with explicit `scope_envs`
/// and `access_level` intersection headers (strictly narrowing only — can never escalate).
pub async fn call_tool_with_policy(
    desc: &DesktopBridgeDescriptor,
    tool_name: &str,
    arguments: Value,
    timeout_secs: u64,
    scope_envs: Option<&[String]>,
    access_level: Option<&str>,
) -> Result<String, String> {
    let cert_der = STANDARD
        .decode(&desc.cert_der_base64)
        .map_err(|_| "桌面桥接证书无效".to_string())?;
    let cert = reqwest::Certificate::from_der(&cert_der)
        .map_err(|_| "桌面桥接证书解析失败".to_string())?;
    let client = reqwest::Client::builder()
        .use_rustls_tls()
        .tls_built_in_root_certs(false)
        .add_root_certificate(cert)
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(2))
        .timeout(Duration::from_secs(timeout_secs.clamp(5, 90)))
        .build()
        .map_err(|e| format!("初始化桌面桥接客户端失败：{e}"))?;

    let body = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": {
            "name": tool_name,
            "arguments": arguments,
        }
    });
    let mut req = client
        .post(format!("https://127.0.0.1:{}/mcp", desc.port))
        .bearer_auth(&desc.token);
    if let Some(envs) = scope_envs {
        req = req.header("X-Conch-Scope-Envs", envs.join(","));
    }
    if let Some(level) = access_level {
        req = req.header("X-Conch-Access-Level", level);
    }
    let mut resp = req
        .json(&body)
        .send()
        .await
        .map_err(|e| format!("连接 Conch 桌面端桥接服务失败：{e}"))?
        .error_for_status()
        .map_err(|e| format!("Conch 桌面端桥接拒绝请求：{e}"))?;

    let mut bytes = Vec::new();
    while let Some(chunk) = resp.chunk().await.map_err(|e| e.to_string())? {
        if bytes.len() + chunk.len() > 2 * 1024 * 1024 {
            return Err("桌面桥接返回结果超过 2 MiB 上限".into());
        }
        bytes.extend_from_slice(&chunk);
    }
    let rpc: Value = serde_json::from_slice(&bytes)
        .map_err(|e| format!("解析桌面桥接响应失败：{e}"))?;
    if let Some(err) = rpc.get("error") {
        let msg = err
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("桌面桥接 JSON-RPC 错误");
        return Err(msg.to_string());
    }
    if super::assist::wants_window(tool_name, &arguments) {
        return super::assist::decode_assist_result(tool_name, &arguments, &rpc);
    }
    let text = rpc["result"]["content"][0]["text"]
        .as_str()
        .ok_or_else(|| "桌面桥接未返回有效文本载荷".to_string())?
        .to_string();
    if rpc["result"]["isError"].as_bool() == Some(true) {
        return Err(text);
    }
    Ok(text)
}

/// Fetch live sessions from a running Desktop Conch instance.
pub async fn list_desktop_sessions(
    data_dir: &Path,
    probe: bool,
    target_sids: &[String],
) -> Option<Vec<McpSessionInfo>> {
    let desc = load_active(data_dir)?;
    let mut args = json!({ "probe": probe });
    if !target_sids.is_empty() {
        args["sids"] = json!(target_sids);
    }
    let text = call_tool(&desc, "conch_list_sessions", args, if probe { 12 } else { 5 })
        .await
        .ok()?;
    let val: Value = serde_json::from_str(&text).ok()?;
    serde_json::from_value::<Vec<McpSessionInfo>>(val.get("sessions")?.clone()).ok()
}

/// Return the healthiest active `desktop_terminal` SSH `sid` on Desktop Conch matching `host_id`
/// (and optional current saved `username`/`host`/`port`) if open and not config-stale.
pub async fn find_live_desktop_ssh_sid_for_host(
    data_dir: &Path,
    host_id: i64,
    expected_username: Option<&str>,
    expected_host: Option<&str>,
    expected_port: Option<u16>,
) -> Option<String> {
    let sessions = list_desktop_sessions(data_dir, false, &[]).await?;
    sessions
        .into_iter()
        .filter(|s| {
            if s.kind != "ssh"
                || s.host_id != host_id
                || s.connection_mode != "desktop_terminal"
                || s.status == "disconnected"
                || s.config_stale
            {
                return false;
            }
            if let Some(user) = expected_username.filter(|u| !u.is_empty()) {
                if !s.username.is_empty() && s.username != user {
                    return false;
                }
            }
            if let Some(host) = expected_host.filter(|h| !h.is_empty()) {
                if !s.host.is_empty() && !s.host.eq_ignore_ascii_case(host) {
                    return false;
                }
            }
            if let Some(port) = expected_port.filter(|p| *p > 0) {
                if s.port > 0 && s.port != port {
                    return false;
                }
            }
            true
        })
        .max_by_key(McpSessionInfo::health_rank)
        .map(|s| s.sid)
}


/// Execute a read-only command via the running Desktop Conch app (reusing live SSH tabs or GUI Keychain).
pub async fn exec_readonly_via_desktop(
    data_dir: &Path,
    sid_or_host: &str,
    command: &str,
    timeout_secs: u64,
) -> Result<ExecResult, String> {
    let desc = load_active(data_dir)
        .ok_or_else(|| "Conch 桌面端未运行，无法通过桌面桥接执行".to_string())?;
    let started = now_epoch_ms();
    let text = call_tool(
        &desc,
        "conch_exec_readonly",
        json!({
            "sid": sid_or_host,
            "command": command,
            "timeout_secs": timeout_secs.clamp(1, 25),
        }),
        timeout_secs.saturating_add(10),
    )
    .await?;
    let val: Value = serde_json::from_str(&text)
        .map_err(|e| format!("解析桌面桥接执行结果失败：{e}"))?;
    Ok(ExecResult {
        output: val
            .get("output")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        code: val
            .get("exitCode")
            .and_then(Value::as_i64)
            .map(|c| c as i32),
        duration_ms: val
            .get("durationMs")
            .and_then(Value::as_u64)
            .unwrap_or_else(|| now_epoch_ms().saturating_sub(started)),
        truncated: val
            .get("truncated")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        interrupted: false,
    })
}

/// Execute a command via the running Desktop Conch app using `conch_exec` (`full` access tier).
pub async fn exec_full_via_desktop(
    data_dir: &Path,
    sid_or_host: &str,
    command: &str,
    timeout_secs: u64,
    scope_envs: Option<&[String]>,
) -> Result<ExecResult, String> {
    let desc = load_active(data_dir)
        .ok_or_else(|| "Conch 桌面端未运行，无法通过桌面桥接执行".to_string())?;
    let started = now_epoch_ms();
    let text = call_tool_with_policy(
        &desc,
        "conch_exec",
        json!({
            "sid": sid_or_host,
            "command": command,
            "timeout_secs": timeout_secs.clamp(1, 25),
        }),
        timeout_secs.saturating_add(10),
        scope_envs,
        Some("full"),
    )
    .await?;
    let val: Value = serde_json::from_str(&text)
        .map_err(|e| format!("解析桌面桥接执行结果失败：{e}"))?;
    Ok(ExecResult {
        output: val
            .get("output")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        code: val
            .get("exitCode")
            .and_then(Value::as_i64)
            .map(|c| c as i32),
        duration_ms: val
            .get("durationMs")
            .and_then(Value::as_u64)
            .unwrap_or_else(|| now_epoch_ms().saturating_sub(started)),
        truncated: val
            .get("truncated")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        interrupted: false,
    })
}

/// Read a remote file slice via the running Desktop Conch app.
pub async fn read_file_via_desktop(
    data_dir: &Path,
    sid_or_host: &str,
    path: &str,
    max_bytes: usize,
    tail_lines: Option<usize>,
) -> Result<String, String> {
    let desc = load_active(data_dir)
        .ok_or_else(|| "Conch 桌面端未运行，无法通过桌面桥接读取文件".to_string())?;
    let mut args = json!({
        "sid": sid_or_host,
        "path": path,
        "max_bytes": max_bytes,
    });
    if let Some(tl) = tail_lines {
        args["tail_lines"] = json!(tl);
    }
    let text = call_tool(&desc, "conch_sftp_read_head", args, 35).await?;
    let val: Value = serde_json::from_str(&text)
        .map_err(|e| format!("解析桌面桥接文件响应失败：{e}"))?;
    Ok(val
        .get("content")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string())
}

/// Sample host metrics via the running Desktop Conch app.
pub async fn host_metrics_via_desktop(
    data_dir: &Path,
    sid_or_host: &str,
) -> Result<monitor::Sample, String> {
    let desc = load_active(data_dir)
        .ok_or_else(|| "Conch 桌面端未运行，无法通过桌面桥接采集指标".to_string())?;
    let text = call_tool(
        &desc,
        "conch_host_metrics",
        json!({ "sid": sid_or_host }),
        25,
    )
    .await?;
    serde_json::from_str::<monitor::Sample>(&text)
        .map_err(|e| format!("解析桌面桥接主机指标失败：{e}"))
}

/// Stream a read-only background job via the running Desktop Conch app (`conch_job_submit` +
/// incremental `conch_job_status` polling + `conch_job_cancel` forwarding on cancellation).
/// Allows `conch_job_submit` in headless `conch mcp-serve` to reuse Desktop Conch's live SSH
/// tabs and GUI Keychain authorization for commands up to 3600s.
#[allow(clippy::too_many_arguments)]
pub async fn exec_job_via_desktop(
    data_dir: &Path,
    sid_or_host: &str,
    command: &str,
    timeout_secs: u64,
    scope_envs: Option<&[String]>,
    access_level: Option<&str>,
    cancel: CancellationToken,
    sink: JobSink,
) -> StreamExecOutcome {
    let Some(desc) = load_active(data_dir) else {
        return StreamExecOutcome::Failed("Conch 桌面端未运行，无法通过桌面桥接执行后台任务".into());
    };
    let submit_text = match call_tool_with_policy(
        &desc,
        "conch_job_submit",
        json!({
            "sid": sid_or_host,
            "command": command,
            "timeout_secs": timeout_secs.clamp(5, 3600),
            "label": "bridge-job",
        }),
        20,
        scope_envs,
        access_level,
    )
    .await
    {
        Ok(t) => t,
        Err(e) => return StreamExecOutcome::Failed(e),
    };
    let submit_val: Value = match serde_json::from_str(&submit_text) {
        Ok(v) => v,
        Err(e) => return StreamExecOutcome::Failed(format!("解析桌面桥接任务响应失败：{e}")),
    };
    let Some(job_id) = submit_val.get("jobId").and_then(Value::as_str).map(str::to_string) else {
        return StreamExecOutcome::Failed("桌面桥接未返回有效 jobId".into());
    };

    let mut offset: usize = 0;
    let mut poll_ms: u64 = 120;
    loop {
        if cancel.is_cancelled() {
            let _ = call_tool_scoped(
                &desc,
                "conch_job_cancel",
                json!({ "job_id": job_id }),
                10,
                scope_envs,
            )
            .await;
            return StreamExecOutcome::Cancelled;
        }
        let status_text = match call_tool_scoped(
            &desc,
            "conch_job_status",
            json!({
                "job_id": job_id,
                "offset": offset,
                "limit": 32768,
            }),
            15,
            scope_envs,
        )
        .await
        {
            Ok(t) => t,
            Err(e) => return StreamExecOutcome::Failed(format!("轮询桌面桥接任务失败：{e}")),
        };
        let status_val: Value = match serde_json::from_str(&status_text) {
            Ok(v) => v,
            Err(e) => return StreamExecOutcome::Failed(format!("解析桌面桥接任务状态失败：{e}")),
        };
        if let Some(chunk) = status_val.get("output").and_then(Value::as_str) {
            if !chunk.is_empty() {
                sink.push(chunk.as_bytes());
                poll_ms = 120;
            }
        }
        if let Some(next) = status_val.get("nextOffset").and_then(Value::as_u64) {
            offset = next as usize;
        }
        let has_more = status_val
            .get("hasMore")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let st = status_val
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or("running");
        if st != "running" && !has_more {
            return match st {
                "completed" => {
                    let code = status_val
                        .get("exitCode")
                        .and_then(Value::as_i64)
                        .map(|c| c as i32);
                    StreamExecOutcome::Completed(code)
                }
                "timed_out" => StreamExecOutcome::TimedOut,
                "cancelled" => StreamExecOutcome::Cancelled,
                _ => {
                    let err = status_val
                        .get("error")
                        .and_then(Value::as_str)
                        .unwrap_or("桌面桥接任务执行失败")
                        .to_string();
                    StreamExecOutcome::Failed(err)
                }
            };
        }
        if has_more {
            continue;
        }
        tokio::select! {
            biased;
            _ = cancel.cancelled() => {
                let _ = call_tool_scoped(
                    &desc,
                    "conch_job_cancel",
                    json!({ "job_id": job_id }),
                    10,
                    scope_envs,
                )
                .await;
                return StreamExecOutcome::Cancelled;
            }
            _ = tokio::time::sleep(Duration::from_millis(poll_ms)) => {
                poll_ms = (poll_ms + 80).min(500);
            }
        }
    }
}
