//! Standalone headless `McpBackend` that operates directly against `conch.db`,
//! OS Keychain, and on-demand multi-hop SSH connections with ZERO desktop GUI required.

use super::{
    backend::{collect_kube_contexts, decode_sftp_slice, resolve_kube_context_env},
    jobs::{exec_local_streaming, JobSink, StreamExecOutcome},
    list_scoped_anomalies_from_store, load_cluster_envs, BoxFuture, McpBackend, McpConfig,
    McpHostInfo, McpKubeContext, McpLogEntry, McpSessionInfo,
};
use crate::{
    agent_policy, kube, monitor,
    pty::ExecResult,
    rules,
    scheduler::ephemeral_ssh,
    ssh::{self, KeyPolicy, SshHandler},
    store::{Host, OpsPlaybookRow, ScheduledRunRow, Store},
};
use russh_sftp::{
    client::RawSftpSession,
    protocol::{FileAttributes, OpenFlags, StatusCode},
};
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio_util::sync::CancellationToken;

struct PooledSshHost {
    handles: Vec<Arc<russh::client::Handle<SshHandler>>>,
    config_fingerprint: String,
    last_used: Instant,
}

/// Deterministic fingerprint of a host's SSH connection chain (all hops + effective credentials +
/// proxy + known host key) so editing username/host/port/auth/jump config in Conch UI immediately
/// invalidates stale pooled connections instead of silently reusing an old SSH account.
pub(crate) fn compute_host_config_fingerprint(store: &Store, host_id: i64) -> Result<String, String> {
    let raw_hops = crate::commands::resolve_host_test_chain_snapshots(store, host_id)?;
    let mut parts = Vec::with_capacity(raw_hops.len());
    for (hop, known) in raw_hops {
        let cred = if hop.credential_id.trim().is_empty() {
            None
        } else {
            store.credential_get(hop.credential_id.trim()).ok().flatten()
        };
        let eff_user = if !hop.username.trim().is_empty() {
            hop.username.trim().to_string()
        } else {
            cred.as_ref()
                .map(|c| c.username.trim().to_string())
                .unwrap_or_default()
        };
        parts.push(serde_json::json!([
            hop.id,
            hop.host,
            hop.port,
            eff_user,
            hop.auth_type,
            hop.key_path,
            hop.certificate_path,
            hop.credential_id,
            cred.as_ref().map(|c| (&c.credential_type, &c.key_path, &c.certificate_path)),
            hop.jump_host_id,
            hop.jump_host_ids,
            hop.proxy_type,
            hop.proxy_host,
            hop.proxy_port,
            hop.proxy_command,
            hop.proxy_username,
            hop.legacy_crypto,
            known,
        ]));
    }
    serde_json::to_string(&parts).map_err(|e| e.to_string())
}

impl PooledSshHost {
    fn target(&self) -> Option<Arc<russh::client::Handle<SshHandler>>> {
        self.handles.last().cloned()
    }

    fn is_alive(&self) -> bool {
        self.handles.iter().all(|h| !h.is_closed())
    }

    async fn disconnect(self) {
        for h in self.handles.into_iter().rev() {
            let _ = tokio::time::timeout(
                Duration::from_secs(2),
                h.disconnect(russh::Disconnect::ByApplication, "", "en"),
            )
            .await;
        }
    }
}

pub struct HeadlessMcpBackend {
    store: Arc<Mutex<Store>>,
    data_dir: PathBuf,
    kube_profiles: kube::aks::Profiles,
    host_allowlist: Vec<String>,
    allow_exec: bool,
    desktop_profile: bool,
    cli_envs_override: Option<Vec<String>>,
    cli_no_local: bool,
    cli_access_level_override: Option<String>,
    pool: tokio::sync::Mutex<HashMap<i64, PooledSshHost>>,
    host_health: Mutex<HashMap<i64, super::SessionHealthRecord>>,
}

impl HeadlessMcpBackend {
    pub fn new(
        store: Store,
        data_dir: PathBuf,
        host_allowlist: Vec<String>,
        allow_exec: bool,
    ) -> Self {
        Self::new_with_overrides(store, data_dir, host_allowlist, allow_exec, None, false, None)
    }

    pub fn new_with_overrides(
        store: Store,
        data_dir: PathBuf,
        host_allowlist: Vec<String>,
        allow_exec: bool,
        cli_envs_override: Option<Vec<String>>,
        cli_no_local: bool,
        cli_access_level_override: Option<String>,
    ) -> Self {
        let normalized_allow: Vec<String> = host_allowlist
            .into_iter()
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .collect();
        Self {
            desktop_profile: std::env::var_os("CONCH_DATA_DIR").is_none()
                && super::cli::default_data_dir().is_ok_and(|dir| dir == data_dir),
            store: Arc::new(Mutex::new(store)),
            kube_profiles: kube::aks::Profiles(data_dir.join("aks")),
            data_dir,
            host_allowlist: normalized_allow,
            allow_exec,
            cli_envs_override,
            cli_no_local,
            cli_access_level_override,
            pool: tokio::sync::Mutex::new(HashMap::new()),
            host_health: Mutex::new(HashMap::new()),
        }
    }

    fn record_host_ok(&self, host_id: i64) {
        if let Ok(mut guard) = self.host_health.lock() {
            guard.entry(host_id).or_default().record_ok();
        }
    }

    fn record_host_error(&self, host_id: i64, err: &str) {
        if let Ok(mut guard) = self.host_health.lock() {
            guard.entry(host_id).or_default().record_error(err);
        }
    }

    async fn invalidate_host(&self, host_id: i64) {
        let stale = {
            let mut guard = self.pool.lock().await;
            guard.remove(&host_id)
        };
        if let Some(conn) = stale {
            tokio::spawn(async move {
                conn.disconnect().await;
            });
        }
    }

    pub async fn shutdown(&self) {
        let drained: Vec<PooledSshHost> = {
            let mut guard = self.pool.lock().await;
            guard.drain().map(|(_, v)| v).collect()
        };
        for conn in drained {
            conn.disconnect().await;
        }
        crate::ops_engine::watch::cancel_all_watches().await;
        crate::sql_client::tx_session::close_all_tx_sessions().await;
        crate::ssh_tunnel::close_all_pooled_tunnels().await;
    }

    fn host_matches_allowlist(&self, host: &Host) -> bool {
        if self.host_allowlist.is_empty() {
            return true;
        }
        let id_str = host.id.to_string();
        let alias_lower = host.alias.trim().to_ascii_lowercase();
        let host_lower = host.host.trim().to_ascii_lowercase();
        self.host_allowlist
            .iter()
            .any(|allowed| allowed == &id_str || allowed == &alias_lower || allowed == &host_lower)
    }

    fn can_use_jumpserver(&self) -> bool {
        // Web 临时授权无法绑定 --hosts 中的持久化 SSH 主机，限定主机时一律拒绝。
        self.desktop_profile && self.host_allowlist.is_empty()
    }

    fn parse_host_id_from_sid(&self, sid: &str) -> Result<Option<i64>, String> {
        let trimmed = sid.trim();
        if trimmed == "local" {
            return Ok(None);
        }
        if let Some(raw_id) = trimmed.strip_prefix("host:") {
            let id = raw_id
                .trim()
                .parse::<i64>()
                .map_err(|_| format!("无效的主机会话标识：{trimmed}"))?;
            return Ok(Some(id));
        }
        // Also accept unique alias or host address lookup; refuse ambiguous duplicate aliases cleanly.
        let store = self.store.lock().map_err(|e| e.to_string())?;
        let hosts = store.host_list()?;
        let by_alias: Vec<&Host> = hosts
            .iter()
            .filter(|h| h.alias.eq_ignore_ascii_case(trimmed))
            .collect();
        if by_alias.len() == 1 {
            return Ok(Some(by_alias[0].id));
        }
        if by_alias.len() > 1 {
            let cands: Vec<String> = by_alias
                .iter()
                .take(8)
                .map(|h| format!("host:{}（{}@{}:{}）", h.id, h.username, h.host, h.port))
                .collect();
            return Err(format!(
                "存在 {} 台同名主机匹配「{trimmed}」，请改用精确 host:<id> 或 IP 指定目标：{}",
                by_alias.len(),
                cands.join("、")
            ));
        }
        let by_host: Vec<&Host> = hosts
            .iter()
            .filter(|h| h.host.eq_ignore_ascii_case(trimmed))
            .collect();
        if by_host.len() == 1 {
            return Ok(Some(by_host[0].id));
        }
        if by_host.len() > 1 {
            let cands: Vec<String> = by_host
                .iter()
                .take(8)
                .map(|h| format!("host:{}（{} {}@{}:{}）", h.id, h.alias, h.username, h.host, h.port))
                .collect();
            return Err(format!(
                "存在 {} 台主机共享地址「{trimmed}」，请改用精确 host:<id> 指定目标：{}",
                by_host.len(),
                cands.join("、")
            ));
        }
        Err(format!("未找到会话或主机：{trimmed}"))
    }

    fn ensure_host_allowed(&self, host_id: i64, cfg: &McpConfig) -> Result<Host, String> {
        let store = self.store.lock().map_err(|e| e.to_string())?;
        let host = store.host_by_id(host_id)?;
        if !self.host_matches_allowlist(&host) {
            return Err(format!(
                "主机「{}」(id={}) 不在当前无窗口 MCP 允许主机白名单（--hosts）内，已拒绝访问。",
                host.alias, host.id
            ));
        }
        if !cfg.is_env_allowed(&host.env) {
            return Err(format!(
                "主机「{}」所属环境（{}）不在 MCP 允许白名单内，已拒绝访问。",
                host.alias,
                McpConfig::normalize_scope_env(&host.env).to_uppercase()
            ));
        }
        Ok(host)
    }

    fn host_expected_identity(&self, host_id: i64) -> Option<(String, String, u16)> {
        let store = self.store.lock().ok()?;
        let host = store.host_by_id(host_id).ok()?;
        let user = super::effective_host_username(&store, &host);
        Some((user, host.host, host.port))
    }

    async fn find_matching_desktop_ssh_sid(&self, host_id: i64) -> Option<String> {
        let expected = self.host_expected_identity(host_id);
        super::desktop_bridge::find_live_desktop_ssh_sid_for_host(
            &self.data_dir,
            host_id,
            expected.as_ref().map(|(u, _, _)| u.as_str()),
            expected.as_ref().map(|(_, h, _)| h.as_str()),
            expected.as_ref().map(|(_, _, p)| *p),
        )
        .await
    }

    async fn get_or_connect_handle_with_state(
        &self,
        host_id: i64,
    ) -> Result<(Arc<russh::client::Handle<SshHandler>>, bool), String> {
        const IDLE_TTL: Duration = Duration::from_secs(600);
        // Compute current SQLite config fingerprint first (fast, zero Keychain I/O) so editing a
        // host's username/host/port/auth in Conch UI immediately evicts any stale pooled handle.
        let current_fp = {
            let store = self.store.lock().map_err(|e| e.to_string())?;
            compute_host_config_fingerprint(&store, host_id)?
        };
        {
            let mut guard = self.pool.lock().await;
            let expired_ids: Vec<i64> = guard
                .iter()
                .filter(|(&id, entry)| id != host_id && (!entry.is_alive() || entry.last_used.elapsed() > IDLE_TTL))
                .map(|(&id, _)| id)
                .collect();
            for id in expired_ids {
                if let Some(dead) = guard.remove(&id) {
                    tokio::spawn(async move { dead.disconnect().await; });
                }
            }
            if let Some(entry) = guard.get_mut(&host_id) {
                if entry.is_alive() && entry.config_fingerprint == current_fp {
                    entry.last_used = Instant::now();
                    if let Some(target) = entry.target() {
                        return Ok((target, true));
                    }
                }
                if let Some(dead) = guard.remove(&host_id) {
                    tokio::spawn(async move {
                        dead.disconnect().await;
                    });
                }
            }
        }

        let (snapshots, trust_store) = {
            let store = self.store.lock().map_err(|e| e.to_string())?;
            let host = store.host_by_id(host_id)?;
            if !self.host_matches_allowlist(&host) {
                return Err(format!(
                    "主机「{}」(id={}) 不在当前无窗口 MCP 允许主机白名单内。",
                    host.alias, host.id
                ));
            }
            let snaps = ephemeral_ssh::resolve_unattended_chain_snapshots(&store, host_id)?;
            let trust = Arc::new(crate::ssh_pki::HostTrustStore::load_system_and_store(&store));
            (snaps, trust)
        };
        let chain = ephemeral_ssh::hydrate_unattended_chain(snapshots).await?;

        let mut handles: Vec<Arc<russh::client::Handle<SshHandler>>> =
            Vec::with_capacity(chain.len());
        for hop in chain {
            let captured: Arc<Mutex<Option<crate::ssh_pki::CapturedHostKey>>> =
                Arc::new(Mutex::new(None));
            let policy = KeyPolicy::Check {
                host: hop.host.host.clone(),
                port: hop.host.port,
                known: hop.known.clone(),
                trust: Arc::clone(&trust_store),
                captured: captured.clone(),
            };
            let mut opts = ephemeral_ssh::harden_connect_opts(hop.opts);
            // Keep pooled headless connections alive across multi-step diagnostic turns.
            opts.keepalive_interval = Some(Duration::from_secs(30));
            opts.keepalive_max = 3;
            let jump = handles.last().cloned();
            match ssh::connect_via(
                &hop.host.host,
                hop.host.port,
                &hop.host.username,
                &hop.cred,
                policy,
                &opts,
                jump,
            )
            .await
            {
                Ok(out) => handles.push(Arc::new(out.handle)),
                Err(err) => {
                    for h in handles.into_iter().rev() {
                        let _ = tokio::time::timeout(
                            Duration::from_secs(2),
                            h.disconnect(russh::Disconnect::ByApplication, "", "en"),
                        )
                        .await;
                    }
                    let cap = captured.lock().ok().and_then(|g| g.clone());
                    if let Some(crate::ssh_pki::CapturedHostKey {
                        verdict: crate::ssh_pki::HostKeyVerdict::Revoked { reason, .. },
                        ..
                    }) = cap
                    {
                        return Err(format!(
                            "主机「{}」密钥已被吊销（@revoked），无窗口连接已中止：{reason}",
                            hop.host.alias
                        ));
                    }
                    let fp = cap.map(|c| c.fingerprint);
                    let err_msg = if fp.is_some() && fp != hop.known {
                        format!(
                            "主机「{}」指纹已变更或与已信任指纹不匹配，无窗口连接已中止，请先在桌面端核实",
                            hop.host.alias
                        )
                    } else {
                        format!("主机「{}」无窗口 SSH 连接失败：{err}", hop.host.alias)
                    };
                    self.record_host_error(host_id, &err_msg);
                    return Err(err_msg);
                }
            }
        }
        let target = handles
            .last()
            .cloned()
            .ok_or_else(|| "目标主机链路为空".to_string())?;
        let mut guard = self.pool.lock().await;
        // Avoid killing a live concurrent handle inserted while we were dialing (only if config matches).
        if let Some(existing) = guard.get_mut(&host_id) {
            if existing.is_alive() && existing.config_fingerprint == current_fp {
                existing.last_used = Instant::now();
                if let Some(existing_target) = existing.target() {
                    let redundant = PooledSshHost {
                        handles,
                        config_fingerprint: current_fp,
                        last_used: Instant::now(),
                    };
                    tokio::spawn(async move {
                        redundant.disconnect().await;
                    });
                    return Ok((existing_target, true));
                }
            }
        }
        if let Some(prev) = guard.insert(
            host_id,
            PooledSshHost {
                handles,
                config_fingerprint: current_fp,
                last_used: Instant::now(),
            },
        ) {
            tokio::spawn(async move {
                prev.disconnect().await;
            });
        }
        self.record_host_ok(host_id);
        Ok((target, false))
    }

    async fn get_or_connect_handle(
        &self,
        host_id: i64,
    ) -> Result<Arc<russh::client::Handle<SshHandler>>, String> {
        self.get_or_connect_handle_with_state(host_id)
            .await
            .map(|(h, _)| h)
    }
}

impl McpBackend for HeadlessMcpBackend {
    fn remote_assist(&self, request: Option<super::assist::Inspection>) -> BoxFuture<'_, Result<String, String>> {
        if !self.desktop_profile {
            return Box::pin(async { Err("Use the active desktop profile / 请使用桌面端当前配置目录".into()) });
        }
        if !self.host_allowlist.is_empty() {
            return Box::pin(async { Err("SSH host allowlist excludes assistance nodes / SSH 主机白名单未授权协助节点".into()) });
        }
        super::assist::forward(&self.store, &self.data_dir, request)
    }

    fn call_infra_tool<'a>(
        &'a self,
        name: &'a str,
        args: serde_json::Value,
        cfg: McpConfig,
    ) -> BoxFuture<'a, Result<(String, String, String), String>> {
        Box::pin(async move {
            crate::infra_mcp::execute_infra_tool_scoped(&self.store, name, &args, Some(&cfg)).await
        })
    }

    fn call_ops_tool<'a>(
        &'a self,
        shared: Arc<super::ServerShared>,
        name: &'a str,
        args: serde_json::Value,
    ) -> BoxFuture<'a, Result<(String, String, String), String>> {
        Box::pin(async move {
            struct HeadlessWatchSampler {
                shared: Arc<super::ServerShared>,
                store: Arc<Mutex<Store>>,
            }
            impl crate::ops_engine::watch::WatchBackgroundSampler for HeadlessWatchSampler {
                fn sample_once<'b>(
                    &'b self,
                    cfg: &'b crate::ops_engine::watch::WatchConfig,
                    auth: &'b crate::ops_engine::auth::CallerAuthContext,
                ) -> BoxFuture<'b, Result<crate::ops_engine::watch::WatchSample, String>> {
                    Box::pin(async move {
                        let rt = crate::ops_engine::runner::McpOpsRuntime {
                            shared: Arc::clone(&self.shared),
                        };
                        crate::ops_engine::watch::sample_watch_target(&self.store, &rt, auth, cfg)
                            .await
                    })
                }
            }
            let bg_sampler: Option<Arc<dyn crate::ops_engine::watch::WatchBackgroundSampler>> =
                if name == "conch_watch" {
                    Some(Arc::new(HeadlessWatchSampler {
                        shared: Arc::clone(&shared),
                        store: Arc::clone(&self.store),
                    }))
                } else {
                    None
                };
            crate::ops_engine::call_mcp_tool(
                shared,
                &self.store,
                name,
                &args,
                self.host_allowlist.clone(),
                bg_sampler,
            )
            .await
        })
    }

    fn current_config(&self, fallback: &McpConfig) -> McpConfig {
        let mut cfg = self
            .store
            .lock()
            .map(|store| super::load_config(&store))
            .unwrap_or_else(|_| fallback.clone());
        if let Some(envs) = &self.cli_envs_override {
            cfg.allowed_envs = envs.clone();
        }
        if let Some(level) = &self.cli_access_level_override {
            cfg.access_level = level.clone();
        }
        if self.cli_no_local {
            cfg.allow_local_session = false;
        }
        cfg.normalized()
    }

    fn list_sessions(&self) -> Result<Vec<McpSessionInfo>, String> {
        let store = self.store.lock().map_err(|e| e.to_string())?;
        let hosts = store.host_list()?;
        let health_map = self
            .host_health
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default();
        let pooled_state: HashMap<i64, (bool, String)> = self
            .pool
            .try_lock()
            .map(|guard| {
                guard
                    .iter()
                    .map(|(&id, entry)| (id, (entry.is_alive(), entry.config_fingerprint.clone())))
                    .collect()
            })
            .unwrap_or_default();
        let now_ms = super::now_epoch_ms();
        let mut out = vec![McpSessionInfo {
            sid: "local".into(),
            kind: "local".into(),
            host_id: 0,
            label: "本地终端 (headless)".into(),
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
            connection_mode: "on_demand_local".into(),
            last_ok_at: None,
            last_error: None,
            last_error_at: None,
        }];
        for h in hosts {
            if !self.host_matches_allowlist(&h) {
                continue;
            }
            let eff_user = super::effective_host_username(&store, &h);
            let mut info = McpSessionInfo {
                sid: format!("host:{}", h.id),
                kind: "ssh".into(),
                host_id: h.id,
                label: format!("{} ({}@{}:{})", h.alias, eff_user, h.host, h.port),
                username: eff_user,
                host: h.host.clone(),
                port: h.port,
                exec_mode: "ssh_exec".into(),
                shell_prompt_user: None,
                config_stale: false,
                persistent: false,
                env: h.env,
                status: "unverified".into(),
                status_label: "未验证".into(),
                verified: false,
                has_session: false,
                can_execute: None,
                execution_status: "unverified".into(),
                execution_blocker: None,
                connection_mode: "on_demand_ssh".into(),
                last_ok_at: None,
                last_error: None,
                last_error_at: None,
            };
            let transport_alive = pooled_state.get(&h.id).and_then(|(alive, fp)| {
                let current_fp = compute_host_config_fingerprint(&store, h.id).ok()?;
                if *fp == current_fp {
                    Some(*alive)
                } else {
                    None
                }
            });
            let health = if transport_alive.is_some() || !pooled_state.contains_key(&h.id) {
                health_map.get(&h.id)
            } else {
                None
            };
            info.apply_health(transport_alive, health, now_ms);
            out.push(info);
        }
        Ok(out)
    }

    fn list_sessions_detailed<'a>(
        &'a self,
        probe: bool,
        target_sids: Vec<String>,
    ) -> BoxFuture<'a, Result<Vec<McpSessionInfo>, String>> {
        Box::pin(async move {
            let web_only = super::jumpserver::only_web_targets(&target_sids);
            let mut web_grants = Vec::new();
            if web_only && !self.can_use_jumpserver() {
                return Ok(web_grants);
            }
            // Query Desktop Conch FIRST so live desktop SSH sessions are probed on Desktop Conch
            // and we never trigger redundant headless Keychain dials for hosts already open in GUI!
            let desktop_by_host: HashMap<i64, McpSessionInfo> = if let Some(desktop_sessions) =
                super::desktop_bridge::list_desktop_sessions(&self.data_dir, probe, &target_sids)
                    .await
            {
                let mut map: HashMap<i64, McpSessionInfo> = HashMap::new();
                for ds in desktop_sessions {
                    if self.can_use_jumpserver() && super::jumpserver::live_grant(&ds) {
                        web_grants.push(ds);
                        continue;
                    }
                    if ds.kind == "ssh"
                        && ds.host_id > 0
                        && ds.connection_mode == "desktop_terminal"
                        && !ds.config_stale
                    {
                        map.entry(ds.host_id)
                            .and_modify(|cur| {
                                if ds.health_rank() > cur.health_rank() {
                                    *cur = ds.clone();
                                }
                            })
                            .or_insert(ds);
                    }
                }
                map
            } else {
                HashMap::new()
            };

            if web_only {
                return Ok(web_grants);
            }
            if probe {
                let pooled_targets: Vec<(i64, Arc<russh::client::Handle<SshHandler>>, bool)> = {
                    let guard = self.pool.lock().await;
                    guard
                        .iter()
                        .filter_map(|(&id, entry)| {
                            let sid = format!("host:{id}");
                            if !target_sids.is_empty() && !target_sids.iter().any(|t| t == &sid) {
                                return None;
                            }
                            entry.target().map(|h| (id, h, entry.is_alive()))
                        })
                        .collect()
                };
                let probe_futs = pooled_targets.into_iter().map(|(host_id, handle, is_alive)| async move {
                    if !is_alive {
                        self.invalidate_host(host_id).await;
                        self.record_host_error(host_id, "SSH 传输通道已关闭（网络/VPN 中断）");
                        return;
                    }
                    let res = tokio::time::timeout(Duration::from_secs(3), async {
                        let ch = handle.channel_open_session().await?;
                        let _ = ch.close().await;
                        Ok::<(), russh::Error>(())
                    })
                    .await;
                    if crate::pty::classify_liveness_probe_public(res) {
                        self.record_host_ok(host_id);
                    } else {
                        self.invalidate_host(host_id).await;
                        self.record_host_error(host_id, "SSH 活性探测超时或连接已断开");
                    }
                });
                futures_util::future::join_all(probe_futs).await;

                // If caller explicitly passed target `sids` for unpooled on-demand hosts that do NOT
                // already have a live Desktop session, probe them via on-demand SSH.
                if !target_sids.is_empty() {
                    let cfg = self.current_config(&McpConfig::default());
                    let all_hosts = self
                        .store
                        .lock()
                        .ok()
                        .and_then(|s| s.host_list().ok())
                        .unwrap_or_default();
                    let mut explicit_ids = Vec::new();
                    for raw_s in &target_sids {
                        let q = raw_s.trim();
                        if super::jumpserver::reserved_sid(q) {
                            continue;
                        }
                        let matched_ids: Vec<i64> = if let Ok(Some(hid)) = self.parse_host_id_from_sid(q) {
                            vec![hid]
                        } else {
                            all_hosts
                                .iter()
                                .filter(|h| {
                                    h.alias.eq_ignore_ascii_case(q)
                                        || h.host.eq_ignore_ascii_case(q)
                                })
                                .map(|h| h.id)
                                .collect()
                        };
                        for hid in matched_ids {
                            if desktop_by_host
                                .get(&hid)
                                .is_some_and(|ds| ds.status != "disconnected")
                            {
                                continue;
                            }
                            if self.ensure_host_allowed(hid, &cfg).is_ok() {
                                let already_pooled = self.pool.lock().await.contains_key(&hid);
                                if !already_pooled && !explicit_ids.contains(&hid) {
                                    explicit_ids.push(hid);
                                }
                            }
                        }
                    }
                    let dial_futs = explicit_ids.into_iter().map(|hid| async move {
                        let res = tokio::time::timeout(
                            Duration::from_secs(6),
                            self.get_or_connect_handle_with_state(hid),
                        )
                        .await;
                        match res {
                            Ok(Ok(_)) => self.record_host_ok(hid),
                            Ok(Err(err)) => self.record_host_error(hid, &err),
                            Err(_) => self.record_host_error(hid, "按需 SSH 探测连接超时（6s）"),
                        }
                    });
                    futures_util::future::join_all(dial_futs).await;
                }
            }
            let mut sessions = self.list_sessions()?;
            // Merge live Desktop Conch terminal sessions strictly within our host allowlist,
            // and ONLY when the desktop tab's authenticated identity matches the current host config.
            for item in &mut sessions {
                if item.kind == "ssh" && item.host_id > 0 {
                    if let Some(ds) = desktop_by_host.get(&item.host_id) {
                        let identity_matches = !ds.config_stale
                            && (ds.username.is_empty()
                                || item.username.is_empty()
                                || ds.username == item.username)
                            && (ds.host.is_empty()
                                || item.host.is_empty()
                                || ds.host.eq_ignore_ascii_case(&item.host))
                            && (ds.port == 0 || item.port == 0 || ds.port == item.port);
                        if !identity_matches {
                            continue;
                        }
                        item.connection_mode = "desktop_terminal".into();
                        item.exec_mode = ds.exec_mode.clone();
                        item.shell_prompt_user = ds.shell_prompt_user.clone();
                        item.persistent = ds.persistent;
                        item.has_session = ds.has_session || ds.status != "disconnected";
                        item.status = ds.status.clone();
                        item.status_label = ds.status_label.clone();
                        item.verified = ds.verified;
                        item.can_execute = ds.can_execute;
                        item.execution_status = ds.execution_status.clone();
                        item.execution_blocker = ds.execution_blocker.clone();
                        item.last_ok_at = ds.last_ok_at.clone();
                        item.last_error = ds.last_error.clone();
                        item.last_error_at = ds.last_error_at.clone();
                    }
                }
            }
            sessions.extend(web_grants);
            Ok(sessions)
        })
    }

    fn list_authorized_hosts(&self, cfg: &McpConfig) -> Result<Vec<McpHostInfo>, String> {
        let store = self.store.lock().map_err(|e| e.to_string())?;
        let hosts = store.host_list()?;
        Ok(hosts
            .into_iter()
            .filter(|h| self.host_matches_allowlist(h) && cfg.is_env_allowed(&h.env))
            .map(|h| McpHostInfo::from_host(&h))
            .collect())
    }

    fn allow_non_readonly_jobs(&self) -> bool {
        self.allow_exec || self.current_config(&McpConfig::default()).allows_full_access()
    }

    fn check_readonly_exec(&self, sid: &str, command: &str) -> Result<(), String> {
        let host_id = if super::jumpserver::reserved_sid(sid) {
            if !self.can_use_jumpserver() {
                return Err(super::jumpserver::UNAVAILABLE.into());
            }
            0
        } else {
            self.parse_host_id_from_sid(sid)?.unwrap_or(0)
        };
        if agent_policy::is_sensitive_command(command) {
            return Err("命令涉及敏感凭据或受保护路径，MCP 只读服务已拒绝。".into());
        }
        if !agent_policy::is_session_readonly_inspect(command) {
            return Err("命令不在 Conch 只读白名单内（MCP 只读工具仅允许只读排查命令）。".into());
        }
        let store = self.store.lock().map_err(|e| e.to_string())?;
        agent_policy::check_host_denial(&store, host_id, command)
    }

    fn check_denial_only(&self, sid: &str, command: &str) -> Result<(), String> {
        let host_id = self.parse_host_id_from_sid(sid)?.unwrap_or(0);
        if agent_policy::is_sensitive_command(command) {
            return Err("命令涉及敏感凭据或受保护路径，MCP 服务已拒绝。".into());
        }
        let store = self.store.lock().map_err(|e| e.to_string())?;
        agent_policy::check_host_denial(&store, host_id, command)
    }

    fn check_host_job_policy(
        &self,
        host_id: i64,
        command: &str,
        cfg: &McpConfig,
    ) -> Result<McpHostInfo, String> {
        let host = self.ensure_host_allowed(host_id, cfg)?;
        if agent_policy::is_sensitive_command(command) {
            return Err("命令涉及敏感凭据或受保护路径，MCP 服务已拒绝。".into());
        }
        if !self.allow_exec && !cfg.allows_full_access() && !agent_policy::is_session_readonly_inspect(command) {
            return Err(
                "当前 MCP 处于只读或数据读写模式，仅允许只读排查命令（可在 Conch「设置 → MCP」将权限级别设为「完全访问」，或在无窗口模式传入 --allow-exec）。"
                    .into(),
            );
        }
        let store = self.store.lock().map_err(|e| e.to_string())?;
        agent_policy::check_host_denial(&store, host.id, command)?;
        Ok(McpHostInfo::from_host(&host))
    }

    fn exec_session<'a>(
        &'a self,
        sid: &'a str,
        command: &'a str,
        timeout_secs: u64,
        _exec_id: &'a str,
    ) -> BoxFuture<'a, Result<ExecResult, String>> {
        Box::pin(async move {
            let started = Instant::now();
            match self.parse_host_id_from_sid(sid)? {
                None => {
                    let cancel = CancellationToken::new();
                    let (output, code, interrupted, truncated) =
                        crate::pty::exec_local_for_mcp(command, timeout_secs, &cancel).await?;
                    Ok(ExecResult {
                        output,
                        code,
                        duration_ms: started.elapsed().as_millis() as u64,
                        truncated,
                        interrupted,
                    })
                }
                Some(host_id) => {
                    let cfg = self.current_config(&McpConfig::default());
                    let can_bridge_readonly = agent_policy::is_session_readonly_inspect(command);
                    let can_bridge_full = !can_bridge_readonly && cfg.allows_full_access();
                    if can_bridge_readonly || can_bridge_full {
                        if let Some(live_sid) = self.find_matching_desktop_ssh_sid(host_id).await {
                            let bridged = if can_bridge_readonly {
                                super::desktop_bridge::exec_readonly_via_desktop(
                                    &self.data_dir,
                                    &live_sid,
                                    command,
                                    timeout_secs,
                                )
                                .await
                            } else {
                                super::desktop_bridge::exec_full_via_desktop(
                                    &self.data_dir,
                                    &live_sid,
                                    command,
                                    timeout_secs,
                                    Some(&cfg.allowed_envs),
                                )
                                .await
                            };
                            if let Ok(res) = bridged {
                                self.record_host_ok(host_id);
                                return Ok(res);
                            }
                        }
                    }
                    let (handle, reused) = match self.get_or_connect_handle_with_state(host_id).await
                    {
                        Ok(pair) => pair,
                        Err(err) => {
                            if (can_bridge_readonly || can_bridge_full)
                                && super::desktop_bridge::is_keychain_error(&err)
                                && super::desktop_bridge::load_active(&self.data_dir).is_some()
                            {
                                let bridged = if can_bridge_readonly {
                                    super::desktop_bridge::exec_readonly_via_desktop(
                                        &self.data_dir,
                                        &format!("host:{host_id}"),
                                        command,
                                        timeout_secs,
                                    )
                                    .await
                                } else {
                                    super::desktop_bridge::exec_full_via_desktop(
                                        &self.data_dir,
                                        &format!("host:{host_id}"),
                                        command,
                                        timeout_secs,
                                        Some(&cfg.allowed_envs),
                                    )
                                    .await
                                };
                                match bridged {
                                    Ok(res) => {
                                        self.record_host_ok(host_id);
                                        return Ok(res);
                                    }
                                    Err(bridge_err) => {
                                        let combined = format!("{err}（尝试桌面桥接亦失败：{bridge_err}）");
                                        self.record_host_error(host_id, &combined);
                                        return Err(combined);
                                    }
                                }
                            }
                            self.record_host_error(host_id, &err);
                            return Err(err);
                        }
                    };
                    let cancel = CancellationToken::new();
                    let run = match ssh::exec_once(&handle, command, timeout_secs, &cancel).await {
                        Ok(res) => Ok(res),
                        Err(first_err) => {
                            self.invalidate_host(host_id).await;
                            self.record_host_error(host_id, &first_err);
                            if reused {
                                let fresh = self.get_or_connect_handle(host_id).await?;
                                let retry_cancel = CancellationToken::new();
                                ssh::exec_once(&fresh, command, timeout_secs, &retry_cancel).await
                            } else {
                                Err(first_err)
                            }
                        }
                    };
                    let (output, code, interrupted, truncated) = match run {
                        Ok(r) => {
                            self.record_host_ok(host_id);
                            r
                        }
                        Err(e) => {
                            self.record_host_error(host_id, &e);
                            return Err(e);
                        }
                    };
                    Ok(ExecResult {
                        output,
                        code: code.map(|c| c as i32),
                        duration_ms: started.elapsed().as_millis() as u64,
                        truncated,
                        interrupted,
                    })
                }
            }
        })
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
            match self.parse_host_id_from_sid(sid) {
                Err(e) => StreamExecOutcome::Failed(e),
                Ok(None) => exec_local_streaming(command, timeout_secs, cancel, sink).await,
                Ok(Some(host_id)) => {
                    self.exec_streaming_host(host_id, command, timeout_secs, cancel, sink)
                        .await
                }
            }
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
            let cfg = self.current_config(&McpConfig::default());
            let can_bridge = agent_policy::is_session_readonly_inspect(command) || cfg.allows_full_access();
            let scope_envs = cfg.allowed_envs.clone();
            let access_level = cfg.normalized_access_level();
            // 1. Prefer an already-open live Desktop Conch SSH tab FIRST so background tasks
            //    (`conch_job_submit`) reuse GUI sessions without touching Keychain.
            if can_bridge {
                if let Some(live_sid) = self.find_matching_desktop_ssh_sid(host_id).await {
                    let bridged = super::desktop_bridge::exec_job_via_desktop(
                        &self.data_dir,
                        &live_sid,
                        command,
                        timeout_secs,
                        Some(&scope_envs),
                        Some(access_level),
                        cancel.clone(),
                        sink.clone(),
                    )
                    .await;
                    match bridged {
                        StreamExecOutcome::Completed(code) => {
                            self.record_host_ok(host_id);
                            return StreamExecOutcome::Completed(code);
                        }
                        StreamExecOutcome::TimedOut => return StreamExecOutcome::TimedOut,
                        StreamExecOutcome::Cancelled => return StreamExecOutcome::Cancelled,
                        StreamExecOutcome::Failed(_) => {
                            // Fall through to headless SSH if live tab dropped mid-flight.
                        }
                    }
                }
            }
            let handle = match self.get_or_connect_handle(host_id).await {
                Ok(h) => h,
                Err(e) => {
                    // 2. Fallback: if headless SSH hit OS Keychain locks while Desktop Conch is
                    //    running, forward job execution to Desktop Conch GUI Keychain.
                    if can_bridge
                        && super::desktop_bridge::is_keychain_error(&e)
                        && super::desktop_bridge::load_active(&self.data_dir).is_some()
                    {
                        let bridged = super::desktop_bridge::exec_job_via_desktop(
                            &self.data_dir,
                            &format!("host:{host_id}"),
                            command,
                            timeout_secs,
                            Some(&scope_envs),
                            Some(access_level),
                            cancel,
                            sink,
                        )
                        .await;
                        match bridged {
                            StreamExecOutcome::Completed(code) => {
                                self.record_host_ok(host_id);
                                return StreamExecOutcome::Completed(code);
                            }
                            StreamExecOutcome::TimedOut => return StreamExecOutcome::TimedOut,
                            StreamExecOutcome::Cancelled => return StreamExecOutcome::Cancelled,
                            StreamExecOutcome::Failed(be) => {
                                let combined = format!("{e}（尝试桌面桥接后台任务亦失败：{be}）");
                                self.record_host_error(host_id, &combined);
                                return StreamExecOutcome::Failed(combined);
                            }
                        }
                    }
                    self.record_host_error(host_id, &e);
                    return StreamExecOutcome::Failed(e);
                }
            };
            let outcome = ssh::exec_streaming(&handle, command, timeout_secs, &cancel, |chunk| {
                sink.push(chunk);
            })
            .await;
            match &outcome {
                StreamExecOutcome::Completed(_) => self.record_host_ok(host_id),
                StreamExecOutcome::Failed(err) => self.record_host_error(host_id, err),
                _ => {}
            }
            outcome
        })
    }

    fn host_metrics<'a>(
        &'a self,
        sid: &'a str,
        _exec_id: &'a str,
    ) -> BoxFuture<'a, Result<monitor::Sample, String>> {
        Box::pin(async move {
            match self.parse_host_id_from_sid(sid)? {
                None => Err("无窗口模式仅支持采集远端 SSH 主机指标（请传入 host:<id>）。".into()),
                Some(host_id) => {
                    if let Some(live_sid) = self.find_matching_desktop_ssh_sid(host_id).await {
                        if let Ok(sample) =
                            super::desktop_bridge::host_metrics_via_desktop(&self.data_dir, &live_sid)
                                .await
                        {
                            return Ok(sample);
                        }
                    }
                    let (handle, reused) = match self.get_or_connect_handle_with_state(host_id).await
                    {
                        Ok(pair) => pair,
                        Err(err) => {
                            if super::desktop_bridge::is_keychain_error(&err)
                                && super::desktop_bridge::load_active(&self.data_dir).is_some()
                            {
                                return super::desktop_bridge::host_metrics_via_desktop(
                                    &self.data_dir,
                                    &format!("host:{host_id}"),
                                )
                                .await
                                .map_err(|be| format!("{err}（尝试桌面桥接亦失败：{be}）"));
                            }
                            return Err(err);
                        }
                    };
                    match monitor::sample_ssh_handle(&handle, 10).await {
                        Ok(sample) => Ok(sample),
                        Err(first_err) => {
                            self.invalidate_host(host_id).await;
                            if reused {
                                let fresh = self.get_or_connect_handle(host_id).await?;
                                monitor::sample_ssh_handle(&fresh, 10).await
                            } else {
                                Err(first_err)
                            }
                        }
                    }
                }
            }
        })
    }

    fn helm_metadata(
        &self, scope: kube::Scope, release: Option<String>,
    ) -> BoxFuture<'_, Result<crate::kube::helm::ReleaseMetadata, String>> {
        Box::pin(async move {
            kube::helm::release_metadata(&self.kube_profiles, scope, release.as_deref()).await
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
            kube::history::prom_proxy_get(
                &self.kube_profiles,
                scope,
                source,
                tenant.as_deref(),
                &api_path,
                &params,
            )
            .await
        })
    }

    fn kube_contexts<'a>(&'a self) -> BoxFuture<'a, Vec<McpKubeContext>> {
        Box::pin(async move {
            let envs = self
                .store
                .lock()
                .map(|s| load_cluster_envs(&s))
                .unwrap_or_default();
            collect_kube_contexts(&self.kube_profiles, &envs).await
        })
    }

    fn kube_context_env<'a>(&'a self, context: &'a str) -> BoxFuture<'a, String> {
        Box::pin(async move {
            let envs = self
                .store
                .lock()
                .map(|s| load_cluster_envs(&s))
                .unwrap_or_default();
            resolve_kube_context_env(&self.kube_profiles, &envs, context).await
        })
    }

    fn resolve_kubeconfig<'a>(
        &'a self,
        context: &'a str,
    ) -> BoxFuture<'a, Option<std::path::PathBuf>> {
        self.resolve_kubeconfig_for_target(context, None)
    }

    fn resolve_kubeconfig_for_target<'a>(
        &'a self,
        context: &'a str,
        connection_id: Option<&'a str>,
    ) -> BoxFuture<'a, Option<std::path::PathBuf>> {
        Box::pin(async move {
            let inventory = kube::local::read_inventory(&self.kube_profiles).await;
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
                    return kube::local::config(&self.kube_profiles, &source_id).ok();
                }
                return None;
            }
            if context.starts_with("cloud@") {
                return kube::cloud::config(&self.kube_profiles, context, context).ok();
            }
            self.kube_profiles.config(context, context).ok()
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
            let Some(host_id) = self.parse_host_id_from_sid(sid)? else {
                return Err("SFTP 仅支持远端 SSH 主机（请传入 host:<id>）。".into());
            };
            if let Some(live_sid) = self.find_matching_desktop_ssh_sid(host_id).await {
                if let Ok(content) = super::desktop_bridge::read_file_via_desktop(
                    &self.data_dir,
                    &live_sid,
                    path,
                    max_bytes,
                    tail_lines,
                )
                .await
                {
                    return Ok(content);
                }
            }
            let (handle, reused) = match self.get_or_connect_handle_with_state(host_id).await {
                Ok(pair) => pair,
                Err(err) => {
                    if super::desktop_bridge::is_keychain_error(&err)
                        && super::desktop_bridge::load_active(&self.data_dir).is_some()
                    {
                        return super::desktop_bridge::read_file_via_desktop(
                            &self.data_dir,
                            &format!("host:{host_id}"),
                            path,
                            max_bytes,
                            tail_lines,
                        )
                        .await
                        .map_err(|be| format!("{err}（尝试桌面桥接亦失败：{be}）"));
                    }
                    return Err(err);
                }
            };
            let make_binding = |h: Arc<russh::client::Handle<SshHandler>>| crate::sftp::Binding {
                handle: h,
                scope: format!("headless:host:{host_id}"),
                user: None,
                file_transfer_mode: "auto".into(),
                active_file_transport: Arc::new(std::sync::Mutex::new(
                    crate::sftp::FileTransportState::for_configured("auto"),
                )),
            };
            let channel = match crate::sftp::open_channel(&make_binding(handle)).await {
                Ok(ch) => ch,
                Err(first_err) => {
                    self.invalidate_host(host_id).await;
                    if reused {
                        let fresh = self.get_or_connect_handle(host_id).await?;
                        crate::sftp::open_channel(&make_binding(fresh)).await?
                    } else {
                        return Err(first_err);
                    }
                }
            };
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
            let file_handle = crate::sftp::bounded(s.open(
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
        })
    }

    fn assess_risk(&self, command: &str) -> (String, String) {
        let custom = self
            .store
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

    fn list_scheduler_anomalies<'a>(
        &'a self,
        limit: usize,
        cfg: &'a McpConfig,
    ) -> BoxFuture<'a, Result<Vec<ScheduledRunRow>, String>> {
        Box::pin(async move {
            let contexts = self.kube_contexts().await;
            let store = self.store.lock().map_err(|e| e.to_string())?;
            list_scoped_anomalies_from_store(&store, &contexts, cfg, limit)
        })
    }

    fn list_ops_playbooks(&self) -> Result<Vec<OpsPlaybookRow>, String> {
        let store = self.store.lock().map_err(|e| e.to_string())?;
        store.ops_playbooks_list()
    }

    fn list_db_connections(&self, cfg: &McpConfig) -> Result<Vec<super::db::McpDbConnectionInfo>, String> {
        let store = self.store.lock().map_err(|e| e.to_string())?;
        let filter = |hid: i64| {
            store
                .host_by_id(hid)
                .map(|h| self.host_matches_allowlist(&h))
                .unwrap_or(false)
        };
        super::db::list_allowed_db_connections_from_store(&store, cfg, Some(&filter))
    }

    fn list_db_connections_report(
        &self,
        cfg: &McpConfig,
    ) -> Result<super::db::DbConnectionsVisibilityReport, String> {
        let store = self.store.lock().map_err(|e| e.to_string())?;
        let filter = |hid: i64| {
            store
                .host_by_id(hid)
                .map(|h| self.host_matches_allowlist(&h))
                .unwrap_or(false)
        };
        super::db::list_db_connections_report_from_store(&store, cfg, Some(&filter))
    }

    fn db_list_databases<'a>(
        &'a self,
        connection_id: &'a str,
        cfg: &'a McpConfig,
    ) -> BoxFuture<'a, Result<Vec<String>, String>> {
        Box::pin(async move {
            {
                let store = self.store.lock().map_err(|e| e.to_string())?;
                let filter = |hid: i64| {
                    store
                        .host_by_id(hid)
                        .map(|h| self.host_matches_allowlist(&h))
                        .unwrap_or(false)
                };
                super::db::ensure_db_connection_allowed(&store, connection_id, cfg, Some(&filter))?;
            }
            crate::sql_client::list_databases_from_store(&self.store, connection_id).await
        })
    }

    fn db_list_tables<'a>(
        &'a self,
        connection_id: &'a str,
        database: Option<String>,
        cfg: &'a McpConfig,
    ) -> BoxFuture<'a, Result<Vec<String>, String>> {
        Box::pin(async move {
            {
                let store = self.store.lock().map_err(|e| e.to_string())?;
                let filter = |hid: i64| {
                    store
                        .host_by_id(hid)
                        .map(|h| self.host_matches_allowlist(&h))
                        .unwrap_or(false)
                };
                super::db::ensure_db_connection_allowed(&store, connection_id, cfg, Some(&filter))?;
            }
            crate::sql_client::list_tables_from_store(&self.store, connection_id, database).await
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
            {
                let store = self.store.lock().map_err(|e| e.to_string())?;
                let filter = |hid: i64| {
                    store
                        .host_by_id(hid)
                        .map(|h| self.host_matches_allowlist(&h))
                        .unwrap_or(false)
                };
                super::db::ensure_db_connection_allowed(&store, connection_id, cfg, Some(&filter))?;
            }
            crate::sql_client::describe_table_from_store(&self.store, connection_id, table, database)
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
            {
                let store = self.store.lock().map_err(|e| e.to_string())?;
                let filter = |hid: i64| {
                    store
                        .host_by_id(hid)
                        .map(|h| self.host_matches_allowlist(&h))
                        .unwrap_or(false)
                };
                super::db::ensure_db_connection_allowed(&store, connection_id, cfg, Some(&filter))?;
            }
            crate::sql_client::execute_readonly_query_from_store(
                &self.store,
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
            {
                let store = self.store.lock().map_err(|e| e.to_string())?;
                let filter = |hid: i64| {
                    store
                        .host_by_id(hid)
                        .map(|h| self.host_matches_allowlist(&h))
                        .unwrap_or(false)
                };
                super::db::ensure_db_connection_writable(&store, connection_id, cfg, Some(&filter))?;
            }
            crate::sql_client::execute_write_statements_from_store(
                &self.store,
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
            {
                let store = self.store.lock().map_err(|e| e.to_string())?;
                let filter = |hid: i64| {
                    store
                        .host_by_id(hid)
                        .map(|h| self.host_matches_allowlist(&h))
                        .unwrap_or(false)
                };
                super::db::ensure_db_connection_writable(&store, connection_id, cfg, Some(&filter))?;
            }
            crate::sql_client::tx_session::preview_write_statements_from_store(
                &self.store,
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
            let resolved_env = if req.action.eq_ignore_ascii_case("begin") {
                let conn_id = req
                    .connection_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| "action=begin 必须提供 connection_id。".to_string())?;
                let store = self.store.lock().map_err(|e| e.to_string())?;
                let filter = |hid: i64| {
                    store
                        .host_by_id(hid)
                        .map(|h| self.host_matches_allowlist(&h))
                        .unwrap_or(false)
                };
                let info = super::db::ensure_db_connection_writable(
                    &store,
                    conn_id,
                    cfg,
                    Some(&filter),
                )?;
                Some(info.env)
            } else {
                None
            };
            crate::sql_client::tx_session::handle_db_tx_action(
                &self.store,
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
            {
                let store = self.store.lock().map_err(|e| e.to_string())?;
                let filter = |hid: i64| {
                    store
                        .host_by_id(hid)
                        .map(|h| self.host_matches_allowlist(&h))
                        .unwrap_or(false)
                };
                super::db::ensure_db_connection_allowed(&store, connection_id, cfg, Some(&filter))?;
            }
            crate::sql_client::redis_list_databases_from_store(&self.store, connection_id).await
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
            {
                let store = self.store.lock().map_err(|e| e.to_string())?;
                let filter = |hid: i64| {
                    store
                        .host_by_id(hid)
                        .map(|h| self.host_matches_allowlist(&h))
                        .unwrap_or(false)
                };
                super::db::ensure_db_connection_allowed(&store, connection_id, cfg, Some(&filter))?;
            }
            crate::sql_client::redis_scan_keys_from_store(
                &self.store,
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
            {
                let store = self.store.lock().map_err(|e| e.to_string())?;
                let filter = |hid: i64| {
                    store
                        .host_by_id(hid)
                        .map(|h| self.host_matches_allowlist(&h))
                        .unwrap_or(false)
                };
                super::db::ensure_db_connection_allowed(&store, connection_id, cfg, Some(&filter))?;
            }
            crate::sql_client::redis_get_key_from_store(&self.store, connection_id, db, key).await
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
            {
                let store = self.store.lock().map_err(|e| e.to_string())?;
                let filter = |hid: i64| {
                    store
                        .host_by_id(hid)
                        .map(|h| self.host_matches_allowlist(&h))
                        .unwrap_or(false)
                };
                super::db::ensure_db_connection_allowed(&store, connection_id, cfg, Some(&filter))?;
            }
            crate::sql_client::redis_execute_readonly_command_from_store(
                &self.store,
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
            {
                let store = self.store.lock().map_err(|e| e.to_string())?;
                let filter = |hid: i64| {
                    store
                        .host_by_id(hid)
                        .map(|h| self.host_matches_allowlist(&h))
                        .unwrap_or(false)
                };
                super::db::ensure_db_connection_writable(&store, connection_id, cfg, Some(&filter))?;
            }
            crate::sql_client::redis_execute_write_command_from_store(
                &self.store,
                connection_id,
                db,
                command,
                cfg.allows_full_access(),
            )
            .await
        })
    }

    fn desktop_bridge_data_dir(&self) -> Option<&std::path::Path> {
        Some(&self.data_dir)
    }

    fn record_audit(&self, command: &str, reason: &str, action: &str) {
        if let Ok(store) = self.store.lock() {
            let _ = store.audit_add(0, command, "mcp-headless", reason, action);
        }
    }

    fn on_activity(&self, entry: &McpLogEntry) {
        // Keep stdout strictly reserved for JSON-RPC in stdio mode; log diagnostics to stderr.
        eprintln!(
            "[conch-mcp] tool={} target={} allowed={} duration={}ms",
            entry.tool, entry.target, entry.allowed, entry.duration_ms
        );
    }
}
