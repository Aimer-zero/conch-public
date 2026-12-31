//! Tauri runtime implementation of `McpBackend` backed by `SessionManager`,
//! SQLite `Store`, Kubernetes inventory, `agent_policy`, and desktop events.

use super::{
    jobs::{exec_local_streaming, JobSink, StreamExecOutcome},
    list_scoped_anomalies_from_store, load_cluster_envs, proposals, resolve_cluster_env,
    BoxFuture, McpBackend, McpConfig, McpHostInfo, McpKubeContext, McpLogEntry, McpSessionInfo,
};
use crate::{
    agent_policy, kube, monitor,
    pty::{ExecResult, SessionManager},
    rules,
    scheduler::ephemeral_ssh,
    ssh,
    store::{OpsPlaybookRow, ScheduledRunRow, Store},
};
use tokio_util::sync::CancellationToken;
use russh_sftp::{
    client::RawSftpSession,
    protocol::{FileAttributes, OpenFlags, StatusCode},
};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Duration,
};
use tauri::{AppHandle, Emitter, Manager};

pub(crate) fn resolve_kube_entry_env(
    envs: &std::collections::BTreeMap<String, String>,
    connection_id: Option<&str>,
    context_name: &str,
    alt_name: Option<&str>,
) -> String {
    let conn = connection_id.unwrap_or("");
    let env = resolve_cluster_env(envs, conn, context_name);
    if !env.is_empty() {
        return env;
    }
    if let Some(alt) = alt_name.filter(|s| !s.is_empty() && *s != context_name) {
        let env = resolve_cluster_env(envs, conn, alt);
        if !env.is_empty() {
            return env;
        }
    }
    String::new()
}

pub(crate) async fn collect_kube_contexts(
    profiles: &kube::aks::Profiles,
    envs: &std::collections::BTreeMap<String, String>,
) -> Vec<McpKubeContext> {
    let (inventory, aks_profiles, cloud_conns) = tokio::join!(
        kube::local::read_inventory(profiles),
        kube::aks::list_profiles(profiles),
        kube::cloud::list_connections(profiles),
    );
    let mut out = Vec::with_capacity(
        inventory.contexts.len() + aks_profiles.len() + cloud_conns.len(),
    );
    for c in inventory.contexts {
        let env = resolve_cluster_env(envs, &c.connection_id, &c.name);
        out.push(McpKubeContext {
            connection_id: Some(c.connection_id),
            profile: c.source_id,
            name: c.name,
            namespace: c.namespace,
            source: c.source,
            env,
        });
    }
    for p in aks_profiles {
        let env = resolve_kube_entry_env(
            envs,
            p.connection_id.as_deref(),
            &p.id,
            Some(&p.cluster.name),
        );
        if !out.iter().any(|c| c.name == p.id) {
            out.push(McpKubeContext {
                connection_id: p.connection_id,
                profile: Some(p.id.clone()),
                name: p.id,
                namespace: "default".into(),
                source: Some("aks".into()),
                env,
            });
        }
    }
    for c in cloud_conns {
        let provider = match c.cluster.provider {
            kube::cloud::Provider::Eks => "eks",
            kube::cloud::Provider::Gke => "gke",
        };
        let env = resolve_kube_entry_env(
            envs,
            c.connection_id.as_deref(),
            &c.id,
            Some(&c.cluster.name),
        );
        if !out.iter().any(|existing| existing.name == c.id) {
            out.push(McpKubeContext {
                connection_id: c.connection_id,
                profile: Some(c.id.clone()),
                name: c.id,
                namespace: "default".into(),
                source: Some(provider.into()),
                env,
            });
        }
    }
    out
}

pub(crate) async fn resolve_kube_context_env(
    profiles: &kube::aks::Profiles,
    envs: &std::collections::BTreeMap<String, String>,
    context: &str,
) -> String {
    let direct = resolve_cluster_env(envs, "", context);
    if !direct.is_empty() {
        return direct;
    }
    let (inventory, aks_profiles, cloud_conns) = tokio::join!(
        kube::local::read_inventory(profiles),
        kube::aks::list_profiles(profiles),
        kube::cloud::list_connections(profiles),
    );
    if let Some(c) = inventory
        .contexts
        .iter()
        .find(|c| c.name == context || c.connection_id == context)
    {
        return resolve_cluster_env(envs, &c.connection_id, &c.name);
    }
    if let Some(p) = aks_profiles.iter().find(|p| {
        p.id == context
            || p.cluster.name == context
            || p.connection_id.as_deref() == Some(context)
    }) {
        return resolve_kube_entry_env(
            envs,
            p.connection_id.as_deref(),
            &p.id,
            Some(&p.cluster.name),
        );
    }
    if let Some(c) = cloud_conns.iter().find(|c| {
        c.id == context
            || c.cluster.name == context
            || c.connection_id.as_deref() == Some(context)
    }) {
        return resolve_kube_entry_env(
            envs,
            c.connection_id.as_deref(),
            &c.id,
            Some(&c.cluster.name),
        );
    }
    String::new()
}

/// Decode an SFTP byte slice safely. When a tail seek starts mid-file (`started_mid_file`),
/// advance past leading UTF-8 continuation bytes and any partial first line so multi-byte
/// characters are never corrupted into `\u{FFFD}`.
pub(crate) fn decode_sftp_slice(
    data: &[u8],
    started_mid_file: bool,
    tail_lines: Option<usize>,
) -> String {
    let mut slice = data;
    if started_mid_file {
        let skip_cont = slice
            .iter()
            .take(3)
            .take_while(|b| (**b & 0xC0) == 0x80)
            .count();
        slice = &slice[skip_cont..];
        if tail_lines.is_some() {
            if let Some(nl) = slice.iter().position(|b| *b == b'\n') {
                slice = &slice[nl + 1..];
            }
        }
    }
    let text = String::from_utf8_lossy(slice).into_owned();
    if let Some(lines) = tail_lines {
        let all: Vec<&str> = text.lines().collect();
        let keep = all.len().saturating_sub(lines);
        all[keep..].join("\n")
    } else {
        text
    }
}

fn parse_host_sid(sid: &str) -> Option<i64> {
    sid.trim().strip_prefix("host:")?.trim().parse::<i64>().ok()
}

pub(super) struct TauriMcpBackend {
    pub app: AppHandle,
}

impl TauriMcpBackend {
    fn find_matching_live_sid(&self, host_id: i64) -> Option<String> {
        let sessions = self.list_sessions().ok()?;
        sessions
            .into_iter()
            .filter(|s| {
                s.kind == "ssh"
                    && s.host_id == host_id
                    && s.status != "disconnected"
                    && !s.config_stale
            })
            .max_by_key(McpSessionInfo::health_rank)
            .map(|s| s.sid)
    }

    async fn hydrate_ephemeral_chain(
        &self,
        host_id: i64,
    ) -> Result<Vec<crate::commands::HostTestHop>, String> {
        let snapshots = {
            let store_state = self.app.state::<Mutex<Store>>();
            let store = store_state.lock().map_err(|_| "无法锁定配置库".to_string())?;
            ephemeral_ssh::resolve_unattended_chain_snapshots(&store, host_id)?
        };
        ephemeral_ssh::hydrate_unattended_chain(snapshots).await
    }
}

impl McpBackend for TauriMcpBackend {
    fn remote_assist(&self, request: Option<super::assist::Inspection>) -> BoxFuture<'_, Result<String, String>> {
        Box::pin(async move {
            // 桥接请求还须满足桌面端当前策略，避免共享期间撤销环境或提案权限后仍可调用。
            let name = request.as_ref().map_or(super::assist::LIST, |r| r.action.mcp_tool());
            let server = self.app.state::<super::McpServerState>();
            {
                let cfg = server.config.lock().map_err(|e| e.to_string())?;
                super::assist::check_policy(&cfg, name)?;
            }
            let manager = self.app.state::<crate::mcp_client::RemoteAssistManager>();
            match request {
                Some(check) => manager.external_inspect(self.app.state::<Mutex<Store>>().inner(), check).await,
                None => manager.external_nodes(),
            }
        })
    }

    fn call_infra_tool<'a>(
        &'a self,
        name: &'a str,
        args: serde_json::Value,
        cfg: McpConfig,
    ) -> BoxFuture<'a, Result<(String, String, String), String>> {
        Box::pin(async move {
            let store = self.app.state::<Mutex<Store>>();
            crate::infra_mcp::execute_infra_tool_scoped(store.inner(), name, &args, Some(&cfg))
                .await
        })
    }

    fn call_ops_tool<'a>(
        &'a self,
        shared: Arc<super::ServerShared>,
        name: &'a str,
        args: serde_json::Value,
    ) -> BoxFuture<'a, Result<(String, String, String), String>> {
        Box::pin(async move {
            struct DesktopWatchSampler {
                shared: Arc<super::ServerShared>,
                app: AppHandle,
            }
            impl crate::ops_engine::watch::WatchBackgroundSampler for DesktopWatchSampler {
                fn sample_once<'b>(
                    &'b self,
                    cfg: &'b crate::ops_engine::watch::WatchConfig,
                    auth: &'b crate::ops_engine::auth::CallerAuthContext,
                ) -> BoxFuture<'b, Result<crate::ops_engine::watch::WatchSample, String>> {
                    Box::pin(async move {
                        let store = self.app.state::<Mutex<Store>>();
                        let rt = crate::ops_engine::runner::McpOpsRuntime {
                            shared: Arc::clone(&self.shared),
                        };
                        crate::ops_engine::watch::sample_watch_target(store.inner(), &rt, auth, cfg)
                            .await
                    })
                }
            }
            let bg_sampler: Option<Arc<dyn crate::ops_engine::watch::WatchBackgroundSampler>> =
                if name == "conch_watch" {
                    Some(Arc::new(DesktopWatchSampler {
                        shared: Arc::clone(&shared),
                        app: self.app.clone(),
                    }))
                } else {
                    None
                };
            let store = self.app.state::<Mutex<Store>>();
            crate::ops_engine::call_mcp_tool(
                shared,
                store.inner(),
                name,
                &args,
                Vec::new(),
                bg_sampler,
            )
            .await
        })
    }

    fn list_sessions(&self) -> Result<Vec<McpSessionInfo>, String> {
        let mut sessions = self.app.state::<SessionManager>().mcp_sessions()?;
        let host_meta: HashMap<i64, (String, String, String, u16)> = self
            .app
            .state::<Mutex<Store>>()
            .lock()
            .ok()
            .and_then(|store| {
                let hosts = store.host_list().ok()?;
                let map = hosts
                    .into_iter()
                    .map(|h| {
                        let eff_user = super::effective_host_username(&store, &h);
                        (h.id, (h.env, eff_user, h.host, h.port))
                    })
                    .collect();
                Some(map)
            })
            .unwrap_or_default();
        for s in &mut sessions {
            if s.kind == "ssh" && s.host_id > 0 {
                if let Some((env, eff_user, host_addr, port)) = host_meta.get(&s.host_id) {
                    s.env = env.clone();
                    let user_changed = !s.username.is_empty()
                        && !eff_user.is_empty()
                        && s.username != *eff_user;
                    let host_changed = !s.host.is_empty()
                        && !host_addr.is_empty()
                        && !s.host.eq_ignore_ascii_case(host_addr);
                    let port_changed = s.port > 0 && *port > 0 && s.port != *port;
                    s.config_stale = user_changed || host_changed || port_changed;
                }
            }
        }
        Ok(sessions)
    }

    fn list_sessions_detailed<'a>(
        &'a self,
        probe: bool,
        target_sids: Vec<String>,
    ) -> BoxFuture<'a, Result<Vec<McpSessionInfo>, String>> {
        Box::pin(async move {
            // 仅在会话列表和只读接口暴露授权，其他工具仍然只认识原有终端。
            if super::jumpserver::only_web_targets(&target_sids) {
                return Ok(super::jumpserver::desktop_grants());
            }
            if probe {
                self.app
                    .state::<SessionManager>()
                    .probe_mcp_sessions(&target_sids)
                    .await;
            }
            let mut sessions = self.list_sessions()?;
            sessions.extend(super::jumpserver::desktop_grants());
            Ok(sessions)
        })
    }

    fn list_authorized_hosts(&self, cfg: &McpConfig) -> Result<Vec<McpHostInfo>, String> {
        let store_state = self.app.state::<Mutex<Store>>();
        let store = store_state.lock().map_err(|e| e.to_string())?;
        Ok(store
            .host_list()?
            .into_iter()
            .filter(|h| cfg.is_env_allowed(&h.env))
            .map(|h| McpHostInfo::from_host(&h))
            .collect())
    }

    fn check_host_job_policy(
        &self,
        host_id: i64,
        command: &str,
        cfg: &McpConfig,
    ) -> Result<McpHostInfo, String> {
        let store_state = self.app.state::<Mutex<Store>>();
        let store = store_state.lock().map_err(|e| e.to_string())?;
        let host = store.host_by_id(host_id)?;
        if !cfg.is_env_allowed(&host.env) {
            return Err(format!(
                "主机「{}」所属环境（{}）不在 MCP 允许白名单内，已拒绝访问。",
                host.alias,
                McpConfig::normalize_scope_env(&host.env).to_uppercase()
            ));
        }
        if agent_policy::is_sensitive_command(command) {
            return Err("命令涉及敏感凭据或受保护路径，MCP 只读服务已拒绝。".into());
        }
        if !cfg.allows_full_access() && !agent_policy::is_session_readonly_inspect(command) {
            return Err("命令不在 Conch 只读白名单内（异步任务默认仅允许只读排查命令）。".into());
        }
        agent_policy::check_host_denial(&store, host.id, command)?;
        Ok(McpHostInfo::from_host(&host))
    }

    fn exec_streaming_session<'a>(
        &'a self,
        sid: &'a str,
        command: &'a str,
        timeout_secs: u64,
        cancel: CancellationToken,
        sink: JobSink,
    ) -> BoxFuture<'a, StreamExecOutcome> {
        Box::pin(async move {
            if let Some(host_id) = parse_host_sid(sid) {
                return self
                    .exec_streaming_host(host_id, command, timeout_secs, cancel, sink)
                    .await;
            }
            let mgr = self.app.state::<SessionManager>();
            if mgr.ssh_handle(sid).is_ok() {
                return mgr
                    .exec_streaming_for_tool(sid, command, timeout_secs, &cancel, &sink)
                    .await;
            }
            if mgr.ensure_session(sid).is_err() {
                return StreamExecOutcome::Failed("会话不存在或已结束".into());
            }
            exec_local_streaming(command, timeout_secs, cancel, sink).await
        })
    }

    fn exec_streaming_host<'a>(
        &'a self,
        host_id: i64,
        command: &'a str,
        timeout_secs: u64,
        cancel: CancellationToken,
        sink: JobSink,
    ) -> BoxFuture<'a, StreamExecOutcome> {
        Box::pin(async move {
            // 1. Prefer an already-open live desktop SSH session matching the current host config
            //    (zero Keychain read, never reuses a stale tab after username/host edit!).
            let mgr = self.app.state::<SessionManager>();
            if let Some(live_sid) = self.find_matching_live_sid(host_id) {
                let outcome = mgr
                    .exec_streaming_for_tool(&live_sid, command, timeout_secs, &cancel, &sink)
                    .await;
                match outcome {
                    StreamExecOutcome::Completed(code) => {
                        return StreamExecOutcome::Completed(code);
                    }
                    StreamExecOutcome::TimedOut => return StreamExecOutcome::TimedOut,
                    StreamExecOutcome::Cancelled => return StreamExecOutcome::Cancelled,
                    StreamExecOutcome::Failed(_) => {
                        if cancel.is_cancelled() {
                            return StreamExecOutcome::Cancelled;
                        }
                        // Fall through to ephemeral SSH if the live tab dropped mid-flight.
                    }
                }
            }
            let snapshots = {
                let store_state = self.app.state::<Mutex<Store>>();
                let Ok(store) = store_state.lock() else {
                    return StreamExecOutcome::Failed("无法锁定配置库".into());
                };
                match ephemeral_ssh::resolve_unattended_chain_snapshots(&store, host_id) {
                    Ok(s) => s,
                    Err(e) => return StreamExecOutcome::Failed(e),
                }
            };
            let chain = match ephemeral_ssh::hydrate_unattended_chain(snapshots).await {
                Ok(c) => c,
                Err(e) => return StreamExecOutcome::Failed(e),
            };
            let cmd = command.to_string();
            let cancel_outer = cancel.clone();
            let res = ephemeral_ssh::with_ephemeral_ssh(
                chain,
                Duration::from_secs(timeout_secs.saturating_add(15)),
                move |handle, _ephemeral_cancel| async move {
                    Ok(ssh::exec_streaming(
                        &handle,
                        &cmd,
                        timeout_secs,
                        &cancel_outer,
                        |chunk| sink.push(chunk),
                    )
                    .await)
                },
            )
            .await;
            match res {
                Ok(outcome) => outcome,
                Err(e) => {
                    if cancel.is_cancelled() {
                        StreamExecOutcome::Cancelled
                    } else {
                        StreamExecOutcome::Failed(e)
                    }
                }
            }
        })
    }

    fn check_readonly_exec(&self, sid: &str, command: &str) -> Result<(), String> {
        if agent_policy::is_sensitive_command(command) {
            return Err("命令涉及敏感凭据或受保护路径，MCP 只读服务已拒绝。".into());
        }
        if !agent_policy::is_session_readonly_inspect(command) {
            return Err("命令不在 Conch 只读白名单内（MCP 只读工具仅允许只读排查命令）。".into());
        }
        let store_state = self.app.state::<Mutex<Store>>();
        let store = store_state.lock().map_err(|e| e.to_string())?;
        if super::jumpserver::reserved_sid(sid) {
            return agent_policy::check_host_denial(&store, 0, command);
        }
        if let Some(host_id) = parse_host_sid(sid) {
            return agent_policy::check_host_denial(&store, host_id, command);
        }
        let mgr = self.app.state::<SessionManager>();
        mgr.ensure_session(sid)?;
        if let Some(reason) = agent_policy::check_denial(&store, &mgr, sid, command)? {
            return Err(reason);
        }
        Ok(())
    }

    fn exec_jumpserver_readonly<'a>(
        &'a self,
        sid: &'a str,
        command: &'a str,
        timeout_secs: u64,
    ) -> BoxFuture<'a, Result<ExecResult, String>> {
        Box::pin(async move {
            crate::jumpserver::exec_readonly(sid, command, timeout_secs, &CancellationToken::new()).await
        })
    }

    fn check_denial_only(&self, sid: &str, command: &str) -> Result<(), String> {
        if agent_policy::is_sensitive_command(command) {
            return Err("命令涉及敏感凭据或受保护路径，MCP 服务已拒绝。".into());
        }
        let store_state = self.app.state::<Mutex<Store>>();
        let store = store_state.lock().map_err(|e| e.to_string())?;
        if let Some(host_id) = parse_host_sid(sid) {
            return agent_policy::check_host_denial(&store, host_id, command);
        }
        let mgr = self.app.state::<SessionManager>();
        mgr.ensure_session(sid)?;
        if let Some(reason) = agent_policy::check_denial(&store, &mgr, sid, command)? {
            return Err(reason);
        }
        Ok(())
    }

    fn exec_session<'a>(
        &'a self,
        sid: &'a str,
        command: &'a str,
        timeout_secs: u64,
        exec_id: &'a str,
    ) -> BoxFuture<'a, Result<ExecResult, String>> {
        Box::pin(async move {
            let mgr = self.app.state::<SessionManager>();
            if let Some(host_id) = parse_host_sid(sid) {
                // Prefer the healthiest already-connected live desktop SSH session matching current host config
                // (avoids unnecessary Keychain access, dead tabs, stale-account tabs, and extra SSH handshakes).
                if let Some(live_sid) = self.find_matching_live_sid(host_id) {
                    if let Ok(res) = mgr.exec_for_tool(&live_sid, command, timeout_secs, exec_id).await {
                        return Ok(res);
                    }
                }
                let started = std::time::Instant::now();
                let (sink, reader) = JobSink::memory_pair(256 * 1024);
                let outcome = self
                    .exec_streaming_host(
                        host_id,
                        command,
                        timeout_secs,
                        CancellationToken::new(),
                        sink,
                    )
                    .await;
                let (text, truncated) = reader.snapshot();
                return match outcome {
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
                };
            }
            mgr.exec_for_tool(sid, command, timeout_secs, exec_id).await
        })
    }

    fn exec_session_bound<'a>(
        &'a self,
        sid: &'a str,
        command: &'a str,
        timeout_secs: u64,
        exec_id: &'a str,
        identity: Option<&'a Arc<()>>,
    ) -> BoxFuture<'a, Result<ExecResult, String>> {
        Box::pin(async move {
            if parse_host_sid(sid).is_some() {
                return self.exec_session(sid, command, timeout_secs, exec_id).await;
            }
            let mgr = self.app.state::<SessionManager>();
            mgr.exec_bound_for_tool(sid, command, timeout_secs, exec_id, identity)
                .await
        })
    }

    fn capture_connection_identity(&self, sid: &str) -> Result<Arc<()>, String> {
        if let Some(host_id) = parse_host_sid(sid) {
            let store_state = self.app.state::<Mutex<Store>>();
            let store = store_state.lock().map_err(|e| e.to_string())?;
            store.host_by_id(host_id)?;
            return Ok(Arc::new(()));
        }
        self.app.state::<SessionManager>().connection_identity(sid)
    }

    fn host_metrics<'a>(
        &'a self,
        sid: &'a str,
        exec_id: &'a str,
    ) -> BoxFuture<'a, Result<monitor::Sample, String>> {
        Box::pin(async move {
            let mgr = self.app.state::<SessionManager>();
            if let Some(host_id) = parse_host_sid(sid) {
                if let Some(live_sid) = self.find_matching_live_sid(host_id) {
                    if let Ok(sample) = monitor::sample_session(&mgr, &live_sid, exec_id, false).await {
                        return Ok(sample);
                    }
                }
                let chain = self.hydrate_ephemeral_chain(host_id).await?;
                return ephemeral_ssh::with_ephemeral_ssh(
                    chain,
                    Duration::from_secs(20),
                    move |handle, _cancel| async move { monitor::sample_ssh_handle(&handle, 10).await },
                )
                .await;
            }
            monitor::sample_session(&mgr, sid, exec_id, false).await
        })
    }

    fn helm_metadata(
        &self, scope: kube::Scope, release: Option<String>,
    ) -> BoxFuture<'_, Result<crate::kube::helm::ReleaseMetadata, String>> {
        Box::pin(async move {
            let profiles = self.app.state::<kube::aks::Profiles>();
            kube::helm::release_metadata(&profiles, scope, release.as_deref()).await
        })
    }

    fn prom_proxy_get(
        &self,
        scope: kube::Scope,
        source: Option<kube::history::Source>,
        tenant: Option<String>,
        api_path: String,
        params: Vec<(String, String)>,
    ) -> BoxFuture<'_, Result<(kube::history::Source, serde_json::Value), String>> {
        Box::pin(async move {
            let profiles = self.app.state::<kube::aks::Profiles>();
            kube::history::prom_proxy_get(
                &profiles,
                scope,
                source,
                tenant.as_deref(),
                &api_path,
                &params,
            )
            .await
        })
    }

    fn emit_ui_action(&self, action: &super::ui_bridge::McpUiActionEvent) -> Result<(), String> {
        if let Some(w) = self.app.get_webview_window("main") {
            let _ = w.show();
            let _ = w.unminimize();
            let _ = w.set_focus();
        }
        self.app
            .emit("mcp-ui-action", action)
            .map_err(|e| e.to_string())
    }

    fn kube_contexts<'a>(&'a self) -> BoxFuture<'a, Vec<McpKubeContext>> {
        Box::pin(async move {
            let profiles = self.app.state::<kube::aks::Profiles>();
            let envs = self
                .app
                .state::<Mutex<Store>>()
                .lock()
                .map(|s| load_cluster_envs(&s))
                .unwrap_or_default();
            collect_kube_contexts(&profiles, &envs).await
        })
    }

    fn kube_context_env<'a>(&'a self, context: &'a str) -> BoxFuture<'a, String> {
        Box::pin(async move {
            let profiles = self.app.state::<kube::aks::Profiles>();
            let envs = self
                .app
                .state::<Mutex<Store>>()
                .lock()
                .map(|s| load_cluster_envs(&s))
                .unwrap_or_default();
            resolve_kube_context_env(&profiles, &envs, context).await
        })
    }

    fn resolve_kubeconfig<'a>(&'a self, context: &'a str) -> BoxFuture<'a, Option<std::path::PathBuf>> {
        self.resolve_kubeconfig_for_target(context, None)
    }

    fn resolve_kubeconfig_for_target<'a>(
        &'a self,
        context: &'a str,
        connection_id: Option<&'a str>,
    ) -> BoxFuture<'a, Option<std::path::PathBuf>> {
        Box::pin(async move {
            let profiles = self.app.state::<kube::aks::Profiles>();
            let inventory = kube::local::read_inventory(&profiles).await;
            let matched = if let Some(cid) = connection_id.filter(|s| !s.is_empty()) {
                inventory
                    .contexts
                    .into_iter()
                    .find(|c| c.connection_id == cid)
            } else {
                inventory.contexts.into_iter().find(|c| c.name == context)
            };
            if let Some(ctx) = matched {
                if let Some(source_id) = ctx.source_id.filter(|id| id.starts_with("local@")) {
                    return kube::local::config(&profiles, &source_id).ok();
                }
                return None;
            }
            if context.starts_with("cloud@") {
                return kube::cloud::config(&profiles, context, context).ok();
            }
            profiles.config(context, context).ok()
        })
    }

    fn sftp_read_slice<'a>(
        &'a self,
        sid: &'a str,
        path: &'a str,
        max_bytes: usize,
        tail_lines: Option<usize>,
    ) -> BoxFuture<'a, Result<String, String>> {
        Box::pin(async move {
            let effective_sid = if let Some(host_id) = parse_host_sid(sid) {
                self.find_matching_live_sid(host_id)
            } else {
                None
            };
            if let Some(live_sid) = effective_sid {
                let binding = self.app.state::<SessionManager>().sftp_binding(&live_sid)?;
                let channel = crate::sftp::open_channel(&binding).await?;
                let s = RawSftpSession::new(channel.into_stream());
                crate::sftp::bounded(s.init()).await?;
                let meta = crate::sftp::bounded(s.lstat(path)).await?.attrs;
                if !meta.file_type().is_file() {
                    return Err("仅允许读取普通文件（不跟随符号链接）。".into());
                }
                let size = meta.size.unwrap_or(0);
                let start_offset = if tail_lines.is_some() {
                    size.saturating_sub(max_bytes as u64)
                } else {
                    0
                };
                let handle = crate::sftp::bounded(s.open(
                    path,
                    OpenFlags::READ,
                    FileAttributes::default(),
                ))
                .await?
                .handle;
                let result = async {
                    let mut data = Vec::new();
                    while data.len() < max_bytes {
                        let want = (max_bytes - data.len()).min(32768) as u32;
                        let offset = start_offset + data.len() as u64;
                        let chunk = tokio::time::timeout(
                            Duration::from_secs(20),
                            s.read(&handle, offset, want),
                        )
                        .await
                        .map_err(|_| "SFTP 读取超时".to_string())?;
                        match chunk {
                            Ok(c) if !c.data.is_empty() => data.extend_from_slice(&c.data),
                            Ok(_) => break,
                            Err(russh_sftp::client::error::Error::Status(st))
                                if st.status_code == StatusCode::Eof =>
                            {
                                break
                            }
                            Err(e) => return Err(e.to_string()),
                        }
                    }
                    Ok(decode_sftp_slice(&data, start_offset > 0, tail_lines))
                }
                .await;
                let _ = s.close(&handle).await;
                return result;
            }
            if let Some(host_id) = parse_host_sid(sid) {
                let chain = self.hydrate_ephemeral_chain(host_id).await?;
                let path_owned = path.to_string();
                return ephemeral_ssh::with_ephemeral_ssh(
                    chain,
                    Duration::from_secs(35),
                    move |handle, _cancel| async move {
                        let binding = crate::sftp::Binding {
                            handle,
                            scope: format!("mcp-gui:host:{host_id}"),
                            user: None,
                            file_transfer_mode: "auto".into(),
                            active_file_transport: Arc::new(Mutex::new(
                                crate::sftp::FileTransportState::for_configured("auto"),
                            )),
                        };
                        let channel = crate::sftp::open_channel(&binding).await?;
                        let s = RawSftpSession::new(channel.into_stream());
                        crate::sftp::bounded(s.init()).await?;
                        let meta = crate::sftp::bounded(s.lstat(&path_owned)).await?.attrs;
                        if !meta.file_type().is_file() {
                            return Err("仅允许读取普通文件（不跟随符号链接）。".into());
                        }
                        let size = meta.size.unwrap_or(0);
                        let start_offset = if tail_lines.is_some() {
                            size.saturating_sub(max_bytes as u64)
                        } else {
                            0
                        };
                        let file_handle = crate::sftp::bounded(s.open(
                            &path_owned,
                            OpenFlags::READ,
                            FileAttributes::default(),
                        ))
                        .await?
                        .handle;
                        let result = async {
                            let mut data = Vec::new();
                            while data.len() < max_bytes {
                                let want = (max_bytes - data.len()).min(32768) as u32;
                                let offset = start_offset + data.len() as u64;
                                let chunk = tokio::time::timeout(
                                    Duration::from_secs(20),
                                    s.read(&file_handle, offset, want),
                                )
                                .await
                                .map_err(|_| "SFTP 读取超时".to_string())?;
                                match chunk {
                                    Ok(c) if !c.data.is_empty() => data.extend_from_slice(&c.data),
                                    Ok(_) => break,
                                    Err(russh_sftp::client::error::Error::Status(st))
                                        if st.status_code == StatusCode::Eof =>
                                    {
                                        break
                                    }
                                    Err(e) => return Err(e.to_string()),
                                }
                            }
                            Ok(decode_sftp_slice(&data, start_offset > 0, tail_lines))
                        }
                        .await;
                        let _ = s.close(&file_handle).await;
                        result
                    },
                )
                .await;
            }
            let mgr = self.app.state::<SessionManager>();
            let binding = mgr.sftp_binding(sid)?;
            let channel = crate::sftp::open_channel(&binding).await?;
            let s = RawSftpSession::new(channel.into_stream());
            crate::sftp::bounded(s.init()).await?;
            let meta = crate::sftp::bounded(s.lstat(path)).await?.attrs;
            if !meta.file_type().is_file() {
                return Err("仅允许读取普通文件（不跟随符号链接）。".into());
            }
            let size = meta.size.unwrap_or(0);
            let start_offset = if tail_lines.is_some() {
                size.saturating_sub(max_bytes as u64)
            } else {
                0
            };
            let handle = crate::sftp::bounded(s.open(
                path,
                OpenFlags::READ,
                FileAttributes::default(),
            ))
            .await?
            .handle;
            let result = async {
                let mut data = Vec::new();
                while data.len() < max_bytes {
                    let want = (max_bytes - data.len()).min(32768) as u32;
                    let offset = start_offset + data.len() as u64;
                    let chunk = tokio::time::timeout(
                        Duration::from_secs(20),
                        s.read(&handle, offset, want),
                    )
                    .await
                    .map_err(|_| "SFTP 读取超时".to_string())?;
                    match chunk {
                        Ok(c) if !c.data.is_empty() => data.extend_from_slice(&c.data),
                        Ok(_) => break,
                        Err(russh_sftp::client::error::Error::Status(st))
                            if st.status_code == StatusCode::Eof =>
                        {
                            break
                        }
                        Err(e) => return Err(e.to_string()),
                    }
                }
                Ok(decode_sftp_slice(&data, start_offset > 0, tail_lines))
            }
            .await;
            let _ = s.close(&handle).await;
            result
        })
    }

    fn assess_risk(&self, command: &str) -> (String, String) {
        let custom = self
            .app
            .state::<Mutex<Store>>()
            .lock()
            .ok()
            .and_then(|s| rules::stored_rules(&s).ok())
            .unwrap_or_default();
        let v = rules::assess(command, &custom);
        let lvl = match v.level {
            rules::Level::Safe => "safe",
            rules::Level::Cautious => "cautious",
            rules::Level::Dangerous => "dangerous",
        };
        (lvl.into(), v.reason)
    }

    fn emit_proposal(&self, proposal: &proposals::McpProposalEvent) -> Result<(), String> {
        if let Some(w) = self.app.get_webview_window("main") {
            let _ = w.show();
            let _ = w.unminimize();
            let _ = w.set_focus();
        }
        self.app
            .emit("mcp-proposal", proposal)
            .map_err(|e| e.to_string())
    }

    fn emit_proposal_closed(&self, id: &str) {
        let _ = self.app.emit("mcp-proposal-closed", id);
    }

    fn list_scheduler_anomalies<'a>(
        &'a self,
        limit: usize,
        cfg: &'a McpConfig,
    ) -> BoxFuture<'a, Result<Vec<ScheduledRunRow>, String>> {
        Box::pin(async move {
            let contexts = self.kube_contexts().await;
            let store_state = self.app.state::<Mutex<Store>>();
            let store = store_state.lock().map_err(|e| e.to_string())?;
            list_scoped_anomalies_from_store(&store, &contexts, cfg, limit)
        })
    }

    fn list_ops_playbooks(&self) -> Result<Vec<OpsPlaybookRow>, String> {
        let store_state = self.app.state::<Mutex<Store>>();
        let store = store_state.lock().map_err(|e| e.to_string())?;
        store.ops_playbooks_list()
    }

    fn list_db_connections(&self, cfg: &McpConfig) -> Result<Vec<super::db::McpDbConnectionInfo>, String> {
        let store_state = self.app.state::<Mutex<Store>>();
        let store = store_state.lock().map_err(|e| e.to_string())?;
        super::db::list_allowed_db_connections_from_store(&store, cfg, None)
    }

    fn list_db_connections_report(
        &self,
        cfg: &McpConfig,
    ) -> Result<super::db::DbConnectionsVisibilityReport, String> {
        let store_state = self.app.state::<Mutex<Store>>();
        let store = store_state.lock().map_err(|e| e.to_string())?;
        super::db::list_db_connections_report_from_store(&store, cfg, None)
    }

    fn db_list_databases<'a>(
        &'a self,
        connection_id: &'a str,
        cfg: &'a McpConfig,
    ) -> BoxFuture<'a, Result<Vec<String>, String>> {
        Box::pin(async move {
            let store_state = self.app.state::<Mutex<Store>>();
            {
                let store = store_state.lock().map_err(|e| e.to_string())?;
                super::db::ensure_db_connection_allowed(&store, connection_id, cfg, None)?;
            }
            crate::sql_client::list_databases_from_store(&store_state, connection_id).await
        })
    }

    fn db_list_tables<'a>(
        &'a self,
        connection_id: &'a str,
        database: Option<String>,
        cfg: &'a McpConfig,
    ) -> BoxFuture<'a, Result<Vec<String>, String>> {
        Box::pin(async move {
            let store_state = self.app.state::<Mutex<Store>>();
            {
                let store = store_state.lock().map_err(|e| e.to_string())?;
                super::db::ensure_db_connection_allowed(&store, connection_id, cfg, None)?;
            }
            crate::sql_client::list_tables_from_store(&store_state, connection_id, database).await
        })
    }

    fn db_describe_table<'a>(
        &'a self,
        connection_id: &'a str,
        table: &'a str,
        database: Option<String>,
        cfg: &'a McpConfig,
    ) -> BoxFuture<'a, Result<Vec<crate::sql_client::SqlTableColumn>, String>> {
        Box::pin(async move {
            let store_state = self.app.state::<Mutex<Store>>();
            {
                let store = store_state.lock().map_err(|e| e.to_string())?;
                super::db::ensure_db_connection_allowed(&store, connection_id, cfg, None)?;
            }
            crate::sql_client::describe_table_from_store(&store_state, connection_id, table, database)
                .await
        })
    }

    fn db_query_readonly<'a>(
        &'a self,
        connection_id: &'a str,
        sql: &'a str,
        database: Option<String>,
        max_rows: usize,
        cfg: &'a McpConfig,
    ) -> BoxFuture<'a, Result<crate::sql_client::SqlQueryResult, String>> {
        Box::pin(async move {
            let store_state = self.app.state::<Mutex<Store>>();
            {
                let store = store_state.lock().map_err(|e| e.to_string())?;
                super::db::ensure_db_connection_allowed(&store, connection_id, cfg, None)?;
            }
            crate::sql_client::execute_readonly_query_from_store(
                &store_state,
                connection_id,
                sql,
                database,
                max_rows,
            )
            .await
        })
    }

    fn db_execute_write<'a>(
        &'a self,
        connection_id: &'a str,
        statements: Vec<String>,
        database: Option<String>,
        transactional: bool,
        max_rows: usize,
        cfg: &'a McpConfig,
    ) -> BoxFuture<'a, Result<crate::sql_client::SqlWriteResult, String>> {
        Box::pin(async move {
            let store_state = self.app.state::<Mutex<Store>>();
            {
                let store = store_state.lock().map_err(|e| e.to_string())?;
                super::db::ensure_db_connection_writable(&store, connection_id, cfg, None)?;
            }
            crate::sql_client::execute_write_statements_from_store(
                &store_state,
                connection_id,
                statements,
                database,
                transactional,
                max_rows,
                cfg.allows_full_access(),
            )
            .await
        })
    }

    fn db_write_preview<'a>(
        &'a self,
        connection_id: &'a str,
        statements: Vec<String>,
        database: Option<String>,
        max_affected_rows: u64,
        cfg: &'a McpConfig,
    ) -> BoxFuture<'a, Result<crate::sql_client::write_safety::SqlWritePreviewReport, String>> {
        Box::pin(async move {
            let store_state = self.app.state::<Mutex<Store>>();
            {
                let store = store_state.lock().map_err(|e| e.to_string())?;
                super::db::ensure_db_connection_writable(&store, connection_id, cfg, None)?;
            }
            crate::sql_client::tx_session::preview_write_statements_from_store(
                &store_state,
                connection_id,
                &statements,
                database,
                max_affected_rows,
                cfg.allows_full_access(),
            )
            .await
        })
    }

    fn db_tx_action<'a>(
        &'a self,
        req: crate::sql_client::tx_session::DbTxActionRequest,
        cfg: &'a McpConfig,
    ) -> BoxFuture<'a, Result<serde_json::Value, String>> {
        Box::pin(async move {
            let store_state = self.app.state::<Mutex<Store>>();
            let resolved_env = if req.action.eq_ignore_ascii_case("begin") {
                let conn_id = req
                    .connection_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| "action=begin 必须提供 connection_id。".to_string())?;
                let store = store_state.lock().map_err(|e| e.to_string())?;
                let info = super::db::ensure_db_connection_writable(&store, conn_id, cfg, None)?;
                Some(info.env)
            } else {
                None
            };
            crate::sql_client::tx_session::handle_db_tx_action(
                &store_state,
                &req,
                resolved_env,
                cfg.allows_full_access(),
            )
            .await
        })
    }

    fn redis_list_databases<'a>(
        &'a self,
        connection_id: &'a str,
        cfg: &'a McpConfig,
    ) -> BoxFuture<'a, Result<Vec<crate::sql_client::redis::RedisDbInfo>, String>> {
        Box::pin(async move {
            let store_state = self.app.state::<Mutex<Store>>();
            {
                let store = store_state.lock().map_err(|e| e.to_string())?;
                super::db::ensure_db_connection_allowed(&store, connection_id, cfg, None)?;
            }
            crate::sql_client::redis_list_databases_from_store(&store_state, connection_id).await
        })
    }

    fn redis_scan_keys<'a>(
        &'a self,
        connection_id: &'a str,
        db: u16,
        cursor: &'a str,
        pattern: &'a str,
        count: u32,
        cfg: &'a McpConfig,
    ) -> BoxFuture<'a, Result<crate::sql_client::redis::RedisScanPage, String>> {
        Box::pin(async move {
            let store_state = self.app.state::<Mutex<Store>>();
            {
                let store = store_state.lock().map_err(|e| e.to_string())?;
                super::db::ensure_db_connection_allowed(&store, connection_id, cfg, None)?;
            }
            crate::sql_client::redis_scan_keys_from_store(
                &store_state,
                connection_id,
                db,
                cursor,
                pattern,
                count,
            )
            .await
        })
    }

    fn redis_get_key<'a>(
        &'a self,
        connection_id: &'a str,
        db: u16,
        key: &'a str,
        cfg: &'a McpConfig,
    ) -> BoxFuture<'a, Result<crate::sql_client::redis::RedisKeyDetail, String>> {
        Box::pin(async move {
            let store_state = self.app.state::<Mutex<Store>>();
            {
                let store = store_state.lock().map_err(|e| e.to_string())?;
                super::db::ensure_db_connection_allowed(&store, connection_id, cfg, None)?;
            }
            crate::sql_client::redis_get_key_from_store(&store_state, connection_id, db, key).await
        })
    }

    fn redis_query_readonly<'a>(
        &'a self,
        connection_id: &'a str,
        db: u16,
        command: &'a str,
        cfg: &'a McpConfig,
    ) -> BoxFuture<'a, Result<crate::sql_client::redis::RedisCommandResult, String>> {
        Box::pin(async move {
            let store_state = self.app.state::<Mutex<Store>>();
            {
                let store = store_state.lock().map_err(|e| e.to_string())?;
                super::db::ensure_db_connection_allowed(&store, connection_id, cfg, None)?;
            }
            crate::sql_client::redis_execute_readonly_command_from_store(
                &store_state,
                connection_id,
                db,
                command,
            )
            .await
        })
    }

    fn redis_execute_write<'a>(
        &'a self,
        connection_id: &'a str,
        db: u16,
        command: &'a str,
        cfg: &'a McpConfig,
    ) -> BoxFuture<'a, Result<crate::sql_client::redis::RedisCommandResult, String>> {
        Box::pin(async move {
            let store_state = self.app.state::<Mutex<Store>>();
            {
                let store = store_state.lock().map_err(|e| e.to_string())?;
                super::db::ensure_db_connection_writable(&store, connection_id, cfg, None)?;
            }
            crate::sql_client::redis_execute_write_command_from_store(
                &store_state,
                connection_id,
                db,
                command,
                cfg.allows_full_access(),
            )
            .await
        })
    }

    fn record_audit(&self, command: &str, reason: &str, action: &str) {
        if let Ok(store) = self.app.state::<Mutex<Store>>().lock() {
            let _ = store.audit_add(0, command, "mcp", reason, action);
        }
    }

    fn on_activity(&self, entry: &McpLogEntry) {
        let _ = self.app.emit("mcp-activity", entry);
    }
}
