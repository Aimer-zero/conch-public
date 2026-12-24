//! Parallel host execution runtime shared by Desktop GUI (Agent / Global Ops Workbench)
//! and MCP Server (both Tauri GUI and standalone headless `conch mcp-serve`).

use crate::{
    mcp::{
        self,
        jobs::{JobSink, StreamExecOutcome},
        BoxFuture, McpKubeContext, McpSessionInfo, ServerShared,
    },
    pty::{ExecResult, SessionManager},
    redact::redact_sensitive,
    scheduler::ephemeral_ssh,
    ssh,
    store::{Host, Store},
};
use serde::{Deserialize, Serialize};
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;

pub const DEFAULT_CONCURRENCY: usize = 6;
pub const MAX_CONCURRENCY: usize = 10;

/// Abstraction over live Desktop sessions + ephemeral SSH vs MCP backend (GUI or Headless).
pub trait OpsRuntime: Send + Sync {
    fn list_active_sessions(&self) -> Vec<McpSessionInfo>;

    /// Async session snapshot that merges live Desktop Conch sessions when running headless.
    fn list_detailed_sessions<'a>(&'a self) -> BoxFuture<'a, Vec<McpSessionInfo>> {
        let items = self.list_active_sessions();
        Box::pin(async move { items })
    }

    fn list_kube_contexts<'a>(&'a self) -> BoxFuture<'a, Vec<McpKubeContext>>;

    fn resolve_kubeconfig<'a>(&'a self, context: &'a str) -> BoxFuture<'a, Option<PathBuf>>;

    /// Execute a validated read-only command on a saved host, reusing an active session
    /// for that verified `host.id` when available or falling back to ephemeral SSH.
    fn exec_host_readonly<'a>(
        &'a self,
        host: &'a Host,
        command: &'a str,
        timeout_secs: u64,
        cancel: CancellationToken,
    ) -> BoxFuture<'a, Result<ExecResult, String>>;

    fn record_audit(&self, target: &str, command: &str, outcome: &str);
}

/// Desktop runtime backed directly by Tauri managed states (`Store`, `SessionManager`, `Profiles`).
pub struct DesktopOpsRuntime<'a> {
    pub store: &'a Mutex<Store>,
    pub mgr: &'a SessionManager,
    pub profiles: &'a crate::kube::aks::Profiles,
}

impl<'a> OpsRuntime for DesktopOpsRuntime<'a> {
    fn list_active_sessions(&self) -> Vec<McpSessionInfo> {
        let host_meta: std::collections::HashMap<i64, (String, String, String, u16)> = self
            .store
            .lock()
            .ok()
            .and_then(|s| {
                let list = s.host_list().ok()?;
                Some(
                    list.into_iter()
                        .map(|h| {
                            let eff_user = mcp::effective_host_username(&s, &h);
                            (h.id, (h.env, eff_user, h.host, h.port))
                        })
                        .collect(),
                )
            })
            .unwrap_or_default();
        self.mgr
            .mcp_sessions()
            .unwrap_or_default()
            .into_iter()
            .map(|mut m| {
                if let Some((env, eff_user, host_addr, port)) = host_meta.get(&m.host_id) {
                    m.env = env.clone();
                    let user_changed =
                        !m.username.is_empty() && !eff_user.is_empty() && m.username != *eff_user;
                    let host_changed = !m.host.is_empty()
                        && !host_addr.is_empty()
                        && !m.host.eq_ignore_ascii_case(host_addr);
                    let port_changed = m.port > 0 && *port > 0 && m.port != *port;
                    m.config_stale = user_changed || host_changed || port_changed;
                }
                m
            })
            .collect()
    }

    fn list_kube_contexts<'b>(&'b self) -> BoxFuture<'b, Vec<McpKubeContext>> {
        Box::pin(async move {
            let envs = self
                .store
                .lock()
                .map(|s| mcp::load_cluster_envs(&s))
                .unwrap_or_default();
            mcp::collect_kube_contexts_public(self.profiles, &envs).await
        })
    }

    fn resolve_kubeconfig<'b>(&'b self, context: &'b str) -> BoxFuture<'b, Option<PathBuf>> {
        Box::pin(async move {
            let inventory = crate::kube::local::read_inventory(self.profiles).await;
            if let Some(ctx) = inventory.contexts.into_iter().find(|c| c.name == context) {
                if let Some(source_id) = ctx.source_id.filter(|id| id.starts_with("local@")) {
                    return crate::kube::local::config(self.profiles, &source_id).ok();
                }
                return None;
            }
            if context.starts_with("cloud@") {
                return crate::kube::cloud::config(self.profiles, context, context).ok();
            }
            self.profiles.config(context, context).ok()
        })
    }

    fn exec_host_readonly<'b>(
        &'b self,
        host: &'b Host,
        command: &'b str,
        timeout_secs: u64,
        cancel: CancellationToken,
    ) -> BoxFuture<'b, Result<ExecResult, String>> {
        Box::pin(async move {
            let started = Instant::now();
            // 1. Prefer the healthiest non-disconnected live SSH session verified to match host config.
            let eff_user = self
                .store
                .lock()
                .ok()
                .map(|s| mcp::effective_host_username(&s, host))
                .unwrap_or_else(|| host.username.clone());
            let active_sid = self
                .mgr
                .mcp_sessions()
                .unwrap_or_default()
                .into_iter()
                .filter(|m| {
                    m.kind == "ssh"
                        && m.host_id == host.id
                        && m.status != "disconnected"
                        && m.matches_saved_host(host, &eff_user)
                })
                .max_by_key(McpSessionInfo::health_rank)
                .map(|m| m.sid);
            if let Some(sid) = active_sid {
                let exec_id = mcp::tools::next_exec_id("ops");
                if let Ok(res) = self.mgr.exec_for_tool(&sid, command, timeout_secs, &exec_id).await {
                    return Ok(res);
                }
            }
            // 2. Fallback: establish an on-demand ephemeral SSH connection via saved credentials.
            let snapshots = {
                let s = self.store.lock().map_err(|e| e.to_string())?;
                ephemeral_ssh::resolve_unattended_chain_snapshots(&s, host.id)?
            };
            let chain = ephemeral_ssh::hydrate_unattended_chain(snapshots).await?;
            let cmd = command.to_string();
            let cancel_inner = cancel.clone();
            let outcome = ephemeral_ssh::with_ephemeral_ssh(
                chain,
                Duration::from_secs(timeout_secs.saturating_add(12)),
                move |handle, _ephemeral_cancel| async move {
                    let mut buf = Vec::<u8>::new();
                    let stream_res = ssh::exec_streaming(
                        &handle,
                        &cmd,
                        timeout_secs,
                        &cancel_inner,
                        |chunk| {
                            if buf.len() < 256 * 1024 {
                                buf.extend_from_slice(chunk);
                            }
                        },
                    )
                    .await;
                    let text = String::from_utf8_lossy(&buf).to_string();
                    match stream_res {
                        StreamExecOutcome::Completed(code) => Ok(ExecResult {
                            output: text,
                            code,
                            duration_ms: started.elapsed().as_millis() as u64,
                            truncated: buf.len() >= 256 * 1024,
                            interrupted: false,
                        }),
                        StreamExecOutcome::TimedOut => Err(format!("命令执行超时（{timeout_secs}s）")),
                        StreamExecOutcome::Cancelled => Err("任务已取消".into()),
                        StreamExecOutcome::Failed(e) => Err(e),
                    }
                },
            )
            .await?;
            Ok(outcome)
        })
    }

    fn record_audit(&self, target: &str, command: &str, outcome: &str) {
        if let Ok(s) = self.store.lock() {
            let _ = s.audit_add(
                0,
                command,
                "safe",
                &format!("ops:{target}: {outcome}"),
                "auto_readonly",
            );
        }
    }
}

/// MCP Server runtime backed by `Arc<ServerShared>` (works identically for GUI & Headless MCP).
pub(crate) struct McpOpsRuntime {
    pub(crate) shared: Arc<ServerShared>,
}

impl OpsRuntime for McpOpsRuntime {
    fn list_active_sessions(&self) -> Vec<McpSessionInfo> {
        self.shared.backend.list_sessions().unwrap_or_default()
    }

    fn list_detailed_sessions<'a>(&'a self) -> BoxFuture<'a, Vec<McpSessionInfo>> {
        Box::pin(async move {
            self.shared
                .backend
                .list_sessions_detailed(false, Vec::new())
                .await
                .unwrap_or_else(|_| self.list_active_sessions())
        })
    }

    fn list_kube_contexts<'a>(&'a self) -> BoxFuture<'a, Vec<McpKubeContext>> {
        Box::pin(async move { self.shared.backend.kube_contexts().await })
    }

    fn resolve_kubeconfig<'a>(&'a self, context: &'a str) -> BoxFuture<'a, Option<PathBuf>> {
        Box::pin(async move { self.shared.backend.resolve_kubeconfig(context).await })
    }

    fn exec_host_readonly<'a>(
        &'a self,
        host: &'a Host,
        command: &'a str,
        timeout_secs: u64,
        cancel: CancellationToken,
    ) -> BoxFuture<'a, Result<ExecResult, String>> {
        Box::pin(async move {
            let started = Instant::now();
            // 1. Prefer an already-open live desktop SSH tab for this verified host_id.
            //    Skip headless `on_demand_ssh` entries here so we never dial Keychain twice
            //    (once via `exec_session` and again via `exec_streaming_host`).
            let active_sid = self
                .shared
                .backend
                .list_sessions()
                .unwrap_or_default()
                .into_iter()
                .filter(|s| {
                    s.kind == "ssh"
                        && s.host_id == host.id
                        && s.connection_mode == "desktop_terminal"
                        && s.status != "disconnected"
                        && s.matches_saved_host(host, &host.username)
                })
                .max_by_key(McpSessionInfo::health_rank)
                .map(|s| s.sid);
            if let Some(sid) = active_sid {
                let exec_id = mcp::tools::next_exec_id("ops");
                if let Ok(res) = self
                    .shared
                    .backend
                    .exec_session(&sid, command, timeout_secs, &exec_id)
                    .await
                {
                    return Ok(res);
                }
                if cancel.is_cancelled() {
                    return Err("任务已取消".into());
                }
            }
            // 2. Fall back to backend's host executor (pooled SSH in headless, ephemeral in GUI).
            let (sink, reader) = JobSink::memory_pair(256 * 1024);
            let outcome = self
                .shared
                .backend
                .exec_streaming_host(host.id, command, timeout_secs, cancel, sink)
                .await;
            let (text, truncated) = reader.snapshot();
            match outcome {
                StreamExecOutcome::Completed(code) => Ok(ExecResult {
                    output: text,
                    code,
                    duration_ms: started.elapsed().as_millis() as u64,
                    truncated,
                    interrupted: false,
                }),
                StreamExecOutcome::TimedOut => Err(format!("命令执行超时（{timeout_secs}s）")),
                StreamExecOutcome::Cancelled => Err("任务已取消".into()),
                StreamExecOutcome::Failed(e) => Err(e),
            }
        })
    }

    fn record_audit(&self, target: &str, command: &str, outcome: &str) {
        self.shared
            .backend
            .record_audit(command, &format!("ops:{target}: {outcome}"), "auto_readonly");
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostExecOutcome {
    pub host_id: i64,
    pub alias: String,
    pub host: String,
    pub port: u16,
    pub env: String,
    pub group_name: String,
    pub ok: bool,
    pub exit_code: Option<i32>,
    pub duration_ms: u64,
    pub truncated: bool,
    pub output: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Execute a read-only command concurrently across saved hosts with bounded concurrency,
/// per-host timeout, cancellation, partial-failure isolation, and automatic secret redaction.
pub async fn run_parallel_readonly<R: OpsRuntime>(
    runtime: &R,
    hosts: &[Host],
    command: &str,
    timeout_secs: u64,
    concurrency: usize,
    cancel: CancellationToken,
) -> Vec<HostExecOutcome> {
    let limit = concurrency.clamp(1, MAX_CONCURRENCY);
    let sem = Arc::new(Semaphore::new(limit));
    let mut futs = Vec::with_capacity(hosts.len());

    for host in hosts {
        let sem = sem.clone();
        let cancel = cancel.clone();
        futs.push(async move {
            let _permit = match sem.acquire_owned().await {
                Ok(p) => p,
                Err(_) => {
                    return HostExecOutcome {
                        host_id: host.id,
                        alias: host.alias.clone(),
                        host: host.host.clone(),
                        port: host.port,
                        env: super::auth::CallerAuthContext::normalize_env(&host.env).into(),
                        group_name: host.group_name.clone(),
                        ok: false,
                        exit_code: None,
                        duration_ms: 0,
                        truncated: false,
                        output: String::new(),
                        error: Some("并发调度器已关闭".into()),
                    };
                }
            };
            if cancel.is_cancelled() {
                return HostExecOutcome {
                    host_id: host.id,
                    alias: host.alias.clone(),
                    host: host.host.clone(),
                    port: host.port,
                    env: super::auth::CallerAuthContext::normalize_env(&host.env).into(),
                    group_name: host.group_name.clone(),
                    ok: false,
                    exit_code: None,
                    duration_ms: 0,
                    truncated: false,
                    output: String::new(),
                    error: Some("任务已取消".into()),
                };
            }
            let started = Instant::now();
            let res = runtime
                .exec_host_readonly(host, command, timeout_secs, cancel.clone())
                .await;
            let elapsed = started.elapsed().as_millis() as u64;
            match res {
                Ok(exec) => HostExecOutcome {
                    host_id: host.id,
                    alias: host.alias.clone(),
                    host: host.host.clone(),
                    port: host.port,
                    env: super::auth::CallerAuthContext::normalize_env(&host.env).into(),
                    group_name: host.group_name.clone(),
                    ok: exec.code.unwrap_or(0) == 0,
                    exit_code: exec.code,
                    duration_ms: exec.duration_ms.max(elapsed),
                    truncated: exec.truncated,
                    output: redact_sensitive(&exec.output),
                    error: None,
                },
                Err(err) => HostExecOutcome {
                    host_id: host.id,
                    alias: host.alias.clone(),
                    host: host.host.clone(),
                    port: host.port,
                    env: super::auth::CallerAuthContext::normalize_env(&host.env).into(),
                    group_name: host.group_name.clone(),
                    ok: false,
                    exit_code: None,
                    duration_ms: elapsed,
                    truncated: false,
                    output: String::new(),
                    error: Some(redact_sensitive(&err)),
                },
            }
        });
    }

    futures_util::future::join_all(futs).await
}
