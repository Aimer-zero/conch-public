//! Built-in local MCP 2.0 (Model Context Protocol) server.
//!
//! Binds strictly to `127.0.0.1`, authenticates every `/mcp` request with a
//! 256-bit Bearer token stored in the OS credential vault, enforces environment
//! scope whitelists, read-only inspection rules, opt-in human-approved change
//! proposals, MCP Resources & Prompts, outbound secret redaction, and SQLite audit logging.

pub(crate) mod assist;
pub(crate) mod assist_share;
mod backend;
pub mod cli;
mod commands;
pub(crate) mod db;
pub(crate) mod desktop_bridge;
pub mod headless;
mod helm;
pub mod jobs;
mod jumpserver;
pub(crate) mod kube_ops;
pub mod prom;
pub mod proposals;
mod protocol;
pub mod resources;
pub mod tools;
pub(crate) mod ui_bridge;
pub use commands::*;
pub(crate) use backend::collect_kube_contexts as collect_kube_contexts_public;

use crate::{
    monitor,
    pty::ExecResult,
    rules, secrets,
    store::{OpsPlaybookRow, ScheduledRunRow, Store},
};
use backend::TauriMcpBackend;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, VecDeque},
    future::Future,
    net::SocketAddr,
    pin::Pin,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};
use tauri::{AppHandle, Emitter, Manager};
use tokio::{net::TcpListener, sync::Semaphore};
use tokio_util::sync::CancellationToken;

pub const DEFAULT_PORT: u16 = 38921;
pub const DEFAULT_PROPOSAL_TIMEOUT_SECS: u64 = 120;
pub(super) const MIN_PROPOSAL_TIMEOUT_SECS: u64 = 15;
pub(super) const MAX_PROPOSAL_TIMEOUT_SECS: u64 = 300;
const PORT_FALLBACK_SPAN: u16 = 10;
pub(super) const TOKEN_KEY: &str = "mcp.local.token";
const CONFIG_KEY: &str = "mcp.local.config.v1";
pub(super) const CLUSTER_ENVS_KEY: &str = "kube.cluster_envs.v1";
const MAX_LOGS: usize = 100;
const MAX_CONCURRENT_READS: usize = 12;
const MAX_CONCURRENT_PROPOSALS: usize = 4;

fn default_port() -> u16 {
    DEFAULT_PORT
}

fn default_proposal_timeout_secs() -> u64 {
    DEFAULT_PROPOSAL_TIMEOUT_SECS
}

pub fn default_allowed_envs() -> Vec<String> {
    vec!["dev".into(), "staging".into(), "untagged".into()]
}

fn default_true() -> bool {
    true
}

fn default_access_level() -> String {
    "readonly".into()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpConfig {
    #[serde(default)]
    pub auto_start: bool,
    #[serde(default = "default_port")]
    pub port: u16,
    /// MCP permission tier: `"readonly"` (default) | `"data_rw"` | `"full"`.
    #[serde(default = "default_access_level")]
    pub access_level: String,
    #[serde(default)]
    pub allow_proposals: bool,
    #[serde(default = "default_proposal_timeout_secs")]
    pub proposal_timeout_secs: u64,
    #[serde(default = "default_allowed_envs")]
    pub allowed_envs: Vec<String>,
    #[serde(default = "default_true")]
    pub allow_local_session: bool,
    /// Automatically follow same-host `su` / `sudo -i` account switches in desktop SSH terminals.
    #[serde(default = "default_true")]
    pub follow_switched_shell: bool,
}

impl Default for McpConfig {
    fn default() -> Self {
        Self {
            auto_start: false,
            port: DEFAULT_PORT,
            access_level: default_access_level(),
            allow_proposals: false,
            proposal_timeout_secs: DEFAULT_PROPOSAL_TIMEOUT_SECS,
            allowed_envs: default_allowed_envs(),
            allow_local_session: true,
            follow_switched_shell: true,
        }
    }
}

impl McpConfig {
    pub fn normalize_access_level(raw: &str) -> &'static str {
        match raw.trim().to_ascii_lowercase().as_str() {
            "data_rw" | "data-rw" | "readwrite" | "read_write" | "rw" => "data_rw",
            "full" | "admin" | "all" => "full",
            _ => "readonly",
        }
    }

    pub fn parse_access_level(raw: &str) -> Result<&'static str, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "readonly" | "read_only" | "read-only" => Ok("readonly"),
            "data_rw" | "data-rw" | "readwrite" | "read_write" => Ok("data_rw"),
            "full" => Ok("full"),
            other => Err(format!(
                "无效的 MCP 权限级别：{other}（仅支持 readonly、data_rw、full）"
            )),
        }
    }

    pub fn access_level_rank(raw: &str) -> u8 {
        match Self::normalize_access_level(raw) {
            "full" => 2,
            "data_rw" => 1,
            _ => 0,
        }
    }

    pub fn normalized_access_level(&self) -> &'static str {
        Self::normalize_access_level(&self.access_level)
    }

    pub fn allows_data_write(&self) -> bool {
        Self::access_level_rank(&self.access_level) >= 1
    }

    pub fn allows_full_access(&self) -> bool {
        Self::access_level_rank(&self.access_level) >= 2
    }

    pub fn normalized(mut self) -> Self {
        if self.port < 1024 {
            self.port = DEFAULT_PORT;
        }
        self.access_level = Self::normalize_access_level(&self.access_level).into();
        self.proposal_timeout_secs = self
            .proposal_timeout_secs
            .clamp(MIN_PROPOSAL_TIMEOUT_SECS, MAX_PROPOSAL_TIMEOUT_SECS);
        let mut clean = Vec::new();
        for env in self.allowed_envs {
            let norm = env.trim().to_ascii_lowercase();
            if matches!(norm.as_str(), "dev" | "staging" | "prod" | "untagged")
                && !clean.contains(&norm)
            {
                clean.push(norm);
            }
        }
        self.allowed_envs = clean;
        self
    }

    pub fn normalize_scope_env(env: &str) -> &'static str {
        match env.trim().to_ascii_lowercase().as_str() {
            "dev" => "dev",
            "staging" => "staging",
            "prod" => "prod",
            _ => "untagged",
        }
    }

    pub fn is_env_allowed(&self, env: &str) -> bool {
        let norm = Self::normalize_scope_env(env);
        self.allowed_envs.iter().any(|e| e == norm)
    }

    pub fn is_session_allowed(&self, session: &McpSessionInfo) -> bool {
        if session.kind == "local" {
            self.allow_local_session
        } else {
            self.is_env_allowed(&session.env)
        }
    }

    pub fn mode(&self) -> &'static str {
        match self.normalized_access_level() {
            "full" => "full",
            "data_rw" => "data_rw",
            _ if self.allow_proposals => "proposals_enabled",
            _ => "readonly",
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpPolicyPatch {
    pub access_level: Option<String>,
    pub allow_proposals: Option<bool>,
    pub proposal_timeout_secs: Option<u64>,
    pub allowed_envs: Option<Vec<String>>,
    pub allow_local_session: Option<bool>,
    pub follow_switched_shell: Option<bool>,
}

pub(crate) fn now_epoch_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

pub(crate) fn now_rfc3339_utc() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

/// If an open SSH transport hasn't communicated within this window, report `"unverified"`
/// unless the caller explicitly requests `probe: true`.
pub(crate) const SESSION_FRESH_WINDOW_MS: u64 = 60_000;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionHealthRecord {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_ok_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error_at: Option<String>,
    #[serde(skip)]
    pub last_ok_ms: Option<u64>,
    #[serde(skip)]
    pub last_error_ms: Option<u64>,
}

impl SessionHealthRecord {
    pub fn record_ok(&mut self) {
        self.last_ok_at = Some(now_rfc3339_utc());
        self.last_ok_ms = Some(now_epoch_ms());
    }

    pub fn record_error(&mut self, err: &str) {
        let redacted = crate::redact::redact_sensitive(err);
        let trimmed: String = redacted.trim().chars().take(360).collect();
        if !trimmed.is_empty() {
            self.last_error = Some(trimmed);
        }
        self.last_error_at = Some(now_rfc3339_utc());
        self.last_error_ms = Some(now_epoch_ms());
    }
}

fn default_session_status() -> String {
    "unverified".into()
}

fn default_session_status_label() -> String {
    "未验证".into()
}

fn default_connection_mode() -> String {
    "desktop_terminal".into()
}

fn default_execution_status() -> String {
    "unverified".into()
}

fn default_exec_mode() -> String {
    "ssh_exec".into()
}

fn is_false(v: &bool) -> bool {
    !*v
}

fn is_zero_u16(v: &u16) -> bool {
    *v == 0
}

pub(crate) fn effective_host_username(store: &crate::store::Store, host: &crate::store::Host) -> String {
    let direct = host.username.trim();
    if !direct.is_empty() {
        return direct.to_string();
    }
    if !host.credential_id.trim().is_empty() {
        if let Ok(Some(rec)) = store.credential_get(&host.credential_id) {
            let from_cred = rec.username.trim();
            if !from_cred.is_empty() {
                return from_cred.to_string();
            }
        }
    }
    String::new()
}

pub(crate) fn status_label_for(status: &str) -> String {
    match status {
        "connected" => "已连接".into(),
        "disconnected" => "已断开".into(),
        "auth_required" => "需系统凭据授权".into(),
        _ => "未验证".into(),
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpSessionInfo {
    pub sid: String,
    pub kind: String,
    pub host_id: i64,
    pub label: String,
    /// Authenticated SSH login username for this session (empty for local sessions).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub username: String,
    /// Authenticated SSH target host address (empty for local sessions).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub host: String,
    /// Authenticated SSH target port (0 for local sessions).
    #[serde(default, skip_serializing_if = "is_zero_u16")]
    pub port: u16,
    /// `"ssh_exec"` (independent SSH exec subchannel) or `"interactive_pty"` (synced interactive terminal shell).
    #[serde(default = "default_exec_mode")]
    pub exec_mode: String,
    /// Last detected prompt username inside the interactive desktop terminal (informational only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shell_prompt_user: Option<String>,
    /// True when a live desktop tab's authenticated login identity no longer matches the saved host config.
    #[serde(default, skip_serializing_if = "is_false")]
    pub config_stale: bool,
    pub persistent: bool,
    #[serde(default)]
    pub env: String,
    /// `"connected" | "disconnected" | "unverified" | "auth_required"`
    #[serde(default = "default_session_status")]
    pub status: String,
    /// `"已连接" | "已断开" | "未验证" | "需系统凭据授权"`
    #[serde(default = "default_session_status_label")]
    pub status_label: String,
    /// Whether the status was verified via live probe or recent communication.
    #[serde(default)]
    pub verified: bool,
    /// Explicitly separates "an open live session exists" from "commands can currently execute".
    #[serde(default)]
    pub has_session: bool,
    /// `Some(true)` = verified executable now; `Some(false)` = blocked/disconnected/auth_required; `None` = unverified.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub can_execute: Option<bool>,
    /// `"ready" | "unverified" | "auth_required" | "disconnected"`
    #[serde(default = "default_execution_status")]
    pub execution_status: String,
    /// Exact blocker & remediation hint when `can_execute == Some(false)`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub execution_blocker: Option<String>,
    /// `"desktop_terminal" | "on_demand_ssh" | "local_terminal" | "on_demand_local" | "jumpserver_web"`
    #[serde(default = "default_connection_mode")]
    pub connection_mode: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_ok_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error_at: Option<String>,
}

impl McpSessionInfo {
    /// Apply liveness and execution-readiness state from transport flags and optional health history.
    pub fn apply_health(
        &mut self,
        transport_alive: Option<bool>,
        health: Option<&SessionHealthRecord>,
        now_ms: u64,
    ) {
        if let Some(h) = health {
            self.last_ok_at = h.last_ok_at.clone();
            self.last_error = h.last_error.clone();
            self.last_error_at = h.last_error_at.clone();
        }
        let ok_ms = health.and_then(|h| h.last_ok_ms);
        let err_ms = health.and_then(|h| h.last_error_ms);
        let err_newer = match (err_ms, ok_ms) {
            (Some(e), Some(o)) => e >= o,
            (Some(_), None) => true,
            _ => false,
        };
        let is_keychain_blocked = err_newer
            && self
                .last_error
                .as_deref()
                .is_some_and(desktop_bridge::is_keychain_error);

        self.has_session = transport_alive.unwrap_or(false)
            || matches!(
                self.connection_mode.as_str(),
                "local_terminal" | "on_demand_local"
            );

        let (status, verified, can_exec, exec_status, blocker) = match transport_alive {
            Some(false) => {
                if self.last_error.is_none() {
                    self.last_error = Some("SSH 传输通道已关闭（网络中断或远端断开）".into());
                }
                (
                    "disconnected",
                    true,
                    Some(false),
                    "disconnected",
                    self.last_error.clone(),
                )
            }
            Some(true) => {
                if is_keychain_blocked {
                    (
                        "auth_required",
                        true,
                        Some(false),
                        "auth_required",
                        self.last_error.clone(),
                    )
                } else if err_newer {
                    (
                        "disconnected",
                        true,
                        Some(false),
                        "disconnected",
                        self.last_error.clone(),
                    )
                } else if ok_ms.is_some_and(|o| now_ms.saturating_sub(o) <= SESSION_FRESH_WINDOW_MS)
                {
                    ("connected", true, Some(true), "ready", None)
                } else {
                    ("unverified", false, None, "unverified", None)
                }
            }
            None => {
                if is_keychain_blocked {
                    (
                        "auth_required",
                        true,
                        Some(false),
                        "auth_required",
                        self.last_error.clone(),
                    )
                } else if err_newer {
                    (
                        "disconnected",
                        true,
                        Some(false),
                        "disconnected",
                        self.last_error.clone(),
                    )
                } else {
                    ("unverified", false, None, "unverified", None)
                }
            }
        };
        self.status = status.into();
        self.status_label = status_label_for(status);
        self.verified = verified;
        self.can_execute = can_exec;
        self.execution_status = exec_status.into();
        self.execution_blocker = blocker;
    }

    /// Check whether this live session's authenticated SSH identity matches a saved host record.
    pub fn matches_saved_host(&self, host: &crate::store::Host, effective_username: &str) -> bool {
        if self.config_stale {
            return false;
        }
        if !self.username.is_empty()
            && !effective_username.is_empty()
            && self.username != effective_username
        {
            return false;
        }
        if !self.host.is_empty()
            && !host.host.is_empty()
            && !self.host.eq_ignore_ascii_case(&host.host)
        {
            return false;
        }
        if self.port > 0 && host.port > 0 && self.port != host.port {
            return false;
        }
        true
    }

    /// Deterministic health precedence when multiple sessions exist for the same `host_id`
    /// (e.g. a user has one stale disconnected tab and one freshly connected tab).
    /// Higher value is healthier: connected > live unverified > on-demand unverified > auth_required > disconnected.
    /// Tabs with stale host config always rank 0; tabs explicitly synced to interactive PTY win ties.
    pub(crate) fn health_rank(&self) -> u8 {
        if self.config_stale {
            return 0;
        }
        let base = match self.status.as_str() {
            "connected" => 16,
            "unverified" if self.has_session => 12,
            "unverified" => 8,
            "auth_required" => 4,
            _ => 0,
        };
        let mode_bonus = u8::from(self.connection_mode == "desktop_terminal") * 2;
        let shell_bonus = u8::from(self.exec_mode == "interactive_pty");
        base + mode_bonus + shell_bonus
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpHostInfo {
    pub id: i64,
    pub sid: String,
    pub alias: String,
    pub host: String,
    pub port: u16,
    pub username: String,
    pub env: String,
    pub group_name: String,
    pub jump_host_id: Option<i64>,
    pub mosh_mode: String,
}

impl McpHostInfo {
    pub fn from_host(h: &crate::store::Host) -> Self {
        Self {
            id: h.id,
            sid: format!("host:{}", h.id),
            alias: h.alias.clone(),
            host: h.host.clone(),
            port: h.port,
            username: h.username.clone(),
            env: h.env.clone(),
            group_name: h.group_name.clone(),
            jump_host_id: h.jump_host_id,
            mosh_mode: h.mosh_mode.clone(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpKubeContext {
    pub name: String,
    pub namespace: String,
    pub source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connection_id: Option<String>,
    #[serde(skip)]
    pub profile: Option<String>,
    #[serde(default)]
    pub env: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpLogEntry {
    pub id: u64,
    pub timestamp_ms: u64,
    pub tool: String,
    pub target: String,
    pub allowed: bool,
    pub duration_ms: u64,
    pub summary: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct McpStatus {
    pub running: bool,
    pub url: Option<String>,
    pub port: u16,
    pub configured_port: u16,
    pub auto_start: bool,
    pub token_configured: bool,
    pub token_preview: Option<String>,
    pub tool_names: Vec<String>,
    pub mode: &'static str,
    pub access_level: String,
    pub allow_proposals: bool,
    pub proposal_timeout_secs: u64,
    pub allowed_envs: Vec<String>,
    pub allow_local_session: bool,
    pub follow_switched_shell: bool,
    pub requests_total: u64,
    pub blocked_total: u64,
    pub last_error: Option<String>,
}

pub(crate) type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

pub(crate) trait McpBackend: Send + Sync + 'static {
    fn remote_assist(&self, _request: Option<assist::Inspection>) -> BoxFuture<'_, Result<String, String>> {
        Box::pin(async { Err("Remote Assist unavailable / 远程协助不可用".into()) })
    }

    fn call_infra_tool<'a>(
        &'a self,
        _name: &'a str,
        _args: serde_json::Value,
        _cfg: McpConfig,
    ) -> BoxFuture<'a, Result<(String, String, String), String>> {
        Box::pin(async { Err("当前 MCP 后端未启用基础设施只读工具。".into()) })
    }

    fn call_ops_tool<'a>(
        &'a self,
        _shared: Arc<ServerShared>,
        _name: &'a str,
        _args: serde_json::Value,
    ) -> BoxFuture<'a, Result<(String, String, String), String>> {
        Box::pin(async { Err("当前 MCP 后端未启用全系统运维工具。".into()) })
    }

    fn list_sessions(&self) -> Result<Vec<McpSessionInfo>, String>;
    fn list_sessions_detailed<'a>(
        &'a self,
        _probe: bool,
        _target_sids: Vec<String>,
    ) -> BoxFuture<'a, Result<Vec<McpSessionInfo>, String>> {
        Box::pin(async move { self.list_sessions() })
    }
    fn current_config(&self, fallback: &McpConfig) -> McpConfig {
        fallback.clone()
    }
    fn list_authorized_hosts(&self, _cfg: &McpConfig) -> Result<Vec<McpHostInfo>, String> {
        Ok(vec![])
    }
    fn allow_non_readonly_jobs(&self) -> bool {
        false
    }
    fn check_readonly_exec(&self, sid: &str, command: &str) -> Result<(), String>;
    /// Web 授权只在桌面端可执行，永不回退到 SSH、本地 shell 或后台任务。
    fn exec_jumpserver_readonly<'a>(
        &'a self,
        _sid: &'a str,
        _command: &'a str,
        _timeout_secs: u64,
    ) -> BoxFuture<'a, Result<ExecResult, String>> {
        Box::pin(async { Err(jumpserver::UNAVAILABLE.into()) })
    }
    fn check_denial_only(&self, sid: &str, command: &str) -> Result<(), String>;
    fn check_host_job_policy(
        &self,
        _host_id: i64,
        _command: &str,
        _cfg: &McpConfig,
    ) -> Result<McpHostInfo, String> {
        Err("当前 MCP 后端不支持按主机直接提交异步任务，请传入已连接会话 sid。".into())
    }
    fn exec_session<'a>(
        &'a self,
        sid: &'a str,
        command: &'a str,
        timeout_secs: u64,
        exec_id: &'a str,
    ) -> BoxFuture<'a, Result<ExecResult, String>>;
    fn exec_streaming_session<'a>(
        &'a self,
        sid: &'a str,
        command: &'a str,
        timeout_secs: u64,
        cancel: CancellationToken,
        sink: jobs::JobSink,
    ) -> BoxFuture<'a, jobs::StreamExecOutcome> {
        Box::pin(async move {
            let exec_id = tools::next_exec_id("job");
            let fut = self.exec_session(sid, command, timeout_secs, &exec_id);
            tokio::select! {
                biased;
                _ = cancel.cancelled() => jobs::StreamExecOutcome::Cancelled,
                res = fut => match res {
                    Ok(out) => {
                        sink.push(out.output.as_bytes());
                        if out.interrupted {
                            jobs::StreamExecOutcome::TimedOut
                        } else {
                            jobs::StreamExecOutcome::Completed(out.code)
                        }
                    }
                    Err(e) => jobs::StreamExecOutcome::Failed(e),
                }
            }
        })
    }
    fn exec_streaming_host<'a>(
        &'a self,
        _host_id: i64,
        _command: &'a str,
        _timeout_secs: u64,
        _cancel: CancellationToken,
        _sink: jobs::JobSink,
    ) -> BoxFuture<'a, jobs::StreamExecOutcome> {
        Box::pin(async {
            jobs::StreamExecOutcome::Failed(
                "当前 MCP 后端不支持按主机 ID 按需连接执行异步任务。".into(),
            )
        })
    }
    fn exec_session_bound<'a>(
        &'a self,
        sid: &'a str,
        command: &'a str,
        timeout_secs: u64,
        exec_id: &'a str,
        _identity: Option<&'a Arc<()>>,
    ) -> BoxFuture<'a, Result<ExecResult, String>> {
        self.exec_session(sid, command, timeout_secs, exec_id)
    }
    fn capture_connection_identity(&self, _sid: &str) -> Result<Arc<()>, String> {
        Ok(Arc::new(()))
    }
    fn exec_local_argv<'a>(
        &'a self,
        argv: &'a [String],
        timeout_secs: u64,
        kubeconfig: Option<std::path::PathBuf>,
    ) -> BoxFuture<'a, Result<(String, Option<i32>), String>> {
        Box::pin(async move {
            tools::run_local_argv(
                argv,
                timeout_secs,
                kubeconfig.as_deref().map(std::path::Path::as_os_str),
            )
            .await
        })
    }
    fn host_metrics<'a>(
        &'a self,
        sid: &'a str,
        exec_id: &'a str,
    ) -> BoxFuture<'a, Result<monitor::Sample, String>>;
    fn helm_metadata(
        &self, scope: crate::kube::Scope, release: Option<String>,
    ) -> BoxFuture<'_, Result<crate::kube::helm::ReleaseMetadata, String>>;
    fn prom_proxy_get(
        &self,
        _scope: crate::kube::Scope,
        _source: Option<crate::kube::history::Source>,
        _tenant: Option<String>,
        _api_path: String,
        _params: Vec<(String, String)>,
    ) -> BoxFuture<'_, Result<(crate::kube::history::Source, serde_json::Value), String>> {
        Box::pin(async { Err("当前 MCP 后端不支持 Prometheus 查询代理。".into()) })
    }
    fn emit_ui_action(&self, _action: &ui_bridge::McpUiActionEvent) -> Result<(), String> {
        Err("桌面 UI 协同操作仅在 Conch 桌面应用中可用（当前为无窗口模式）。".into())
    }
    fn kube_contexts<'a>(&'a self) -> BoxFuture<'a, Vec<McpKubeContext>>;
    fn kube_context_env<'a>(&'a self, _context: &'a str) -> BoxFuture<'a, String> {
        Box::pin(async { String::new() })
    }
    fn resolve_kubeconfig<'a>(&'a self, _context: &'a str) -> BoxFuture<'a, Option<std::path::PathBuf>> {
        Box::pin(async { None })
    }
    fn resolve_kubeconfig_for_target<'a>(
        &'a self,
        context: &'a str,
        _connection_id: Option<&'a str>,
    ) -> BoxFuture<'a, Option<std::path::PathBuf>> {
        self.resolve_kubeconfig(context)
    }
    fn sftp_read_slice<'a>(
        &'a self,
        sid: &'a str,
        path: &'a str,
        max_bytes: usize,
        tail_lines: Option<usize>,
    ) -> BoxFuture<'a, Result<String, String>>;
    fn assess_risk(&self, command: &str) -> (String, String) {
        let v = rules::assess(command, &[]);
        let lvl = match v.level {
            rules::Level::Safe => "safe",
            rules::Level::Cautious => "cautious",
            rules::Level::Dangerous => "dangerous",
        };
        (lvl.into(), v.reason)
    }
    fn emit_proposal(&self, _proposal: &proposals::McpProposalEvent) -> Result<(), String> {
        Err("当前后端不支持桌面审批弹窗，请打开 Conch 桌面端或改用 conch_change_plan 创建变更计划。".into())
    }
    fn emit_proposal_closed(&self, _id: &str) {}
    fn list_scheduler_anomalies<'a>(
        &'a self,
        _limit: usize,
        _cfg: &'a McpConfig,
    ) -> BoxFuture<'a, Result<Vec<ScheduledRunRow>, String>> {
        Box::pin(async { Ok(vec![]) })
    }
    fn list_ops_playbooks(&self) -> Result<Vec<OpsPlaybookRow>, String> {
        Ok(vec![])
    }
    fn list_db_connections(&self, _cfg: &McpConfig) -> Result<Vec<db::McpDbConnectionInfo>, String> {
        Ok(vec![])
    }
    fn list_db_connections_report(
        &self,
        cfg: &McpConfig,
    ) -> Result<db::DbConnectionsVisibilityReport, String> {
        let connections = self.list_db_connections(cfg)?;
        let visible_count = connections.len();
        let status = if visible_count == 0 {
            "unconfigured"
        } else {
            "ok"
        };
        let hint = if visible_count == 0 {
            Some("当前没有可见的数据库连接。请在 Conch「数据库」页面添加只读连接（支持 MySQL/PostgreSQL/MongoDB/ClickHouse/SQLite/Redis），并在生产只读库中将「MCP 访问」设为「仅允许只读 (readonly)」。".into())
        } else {
            None
        };
        Ok(db::DbConnectionsVisibilityReport {
            connections,
            status: status.into(),
            mcp_access_level: cfg.normalized_access_level().into(),
            visible_count,
            configured_total: visible_count,
            filtered_count: 0,
            blocked_by_env_count: 0,
            disabled_count: 0,
            blocked_by_host_allowlist_count: 0,
            allowed_envs: cfg.allowed_envs.clone(),
            hint,
        })
    }
    fn db_list_databases<'a>(
        &'a self,
        _connection_id: &'a str,
        _cfg: &'a McpConfig,
    ) -> BoxFuture<'a, Result<Vec<String>, String>> {
        Box::pin(async { Err("当前 MCP 后端不支持数据库查询。".into()) })
    }
    fn db_list_tables<'a>(
        &'a self,
        _connection_id: &'a str,
        _database: Option<String>,
        _cfg: &'a McpConfig,
    ) -> BoxFuture<'a, Result<Vec<String>, String>> {
        Box::pin(async { Err("当前 MCP 后端不支持数据库查询。".into()) })
    }
    fn db_describe_table<'a>(
        &'a self,
        _connection_id: &'a str,
        _table: &'a str,
        _database: Option<String>,
        _cfg: &'a McpConfig,
    ) -> BoxFuture<'a, Result<Vec<crate::sql_client::SqlTableColumn>, String>> {
        Box::pin(async { Err("当前 MCP 后端不支持数据库查询。".into()) })
    }
    fn db_query_readonly<'a>(
        &'a self,
        _connection_id: &'a str,
        _sql: &'a str,
        _database: Option<String>,
        _max_rows: usize,
        _cfg: &'a McpConfig,
    ) -> BoxFuture<'a, Result<crate::sql_client::SqlQueryResult, String>> {
        Box::pin(async { Err("当前 MCP 后端不支持数据库查询。".into()) })
    }
    fn db_execute_write<'a>(
        &'a self,
        _connection_id: &'a str,
        _statements: Vec<String>,
        _database: Option<String>,
        _transactional: bool,
        _max_rows: usize,
        _cfg: &'a McpConfig,
    ) -> BoxFuture<'a, Result<crate::sql_client::SqlWriteResult, String>> {
        Box::pin(async { Err("当前 MCP 后端不支持数据库写入。".into()) })
    }
    fn db_write_preview<'a>(
        &'a self,
        _connection_id: &'a str,
        _statements: Vec<String>,
        _database: Option<String>,
        _max_affected_rows: u64,
        _cfg: &'a McpConfig,
    ) -> BoxFuture<'a, Result<crate::sql_client::write_safety::SqlWritePreviewReport, String>> {
        Box::pin(async { Err("当前 MCP 后端不支持数据库写入预览。".into()) })
    }
    fn db_tx_action<'a>(
        &'a self,
        _req: crate::sql_client::tx_session::DbTxActionRequest,
        _cfg: &'a McpConfig,
    ) -> BoxFuture<'a, Result<serde_json::Value, String>> {
        Box::pin(async { Err("当前 MCP 后端不支持交互式数据库事务会话。".into()) })
    }
    fn redis_list_databases<'a>(
        &'a self,
        _connection_id: &'a str,
        _cfg: &'a McpConfig,
    ) -> BoxFuture<'a, Result<Vec<crate::sql_client::redis::RedisDbInfo>, String>> {
        Box::pin(async { Err("当前 MCP 后端不支持 Redis 查询。".into()) })
    }
    fn redis_scan_keys<'a>(
        &'a self,
        _connection_id: &'a str,
        _db: u16,
        _cursor: &'a str,
        _pattern: &'a str,
        _count: u32,
        _cfg: &'a McpConfig,
    ) -> BoxFuture<'a, Result<crate::sql_client::redis::RedisScanPage, String>> {
        Box::pin(async { Err("当前 MCP 后端不支持 Redis 查询。".into()) })
    }
    fn redis_get_key<'a>(
        &'a self,
        _connection_id: &'a str,
        _db: u16,
        _key: &'a str,
        _cfg: &'a McpConfig,
    ) -> BoxFuture<'a, Result<crate::sql_client::redis::RedisKeyDetail, String>> {
        Box::pin(async { Err("当前 MCP 后端不支持 Redis 查询。".into()) })
    }
    fn redis_query_readonly<'a>(
        &'a self,
        _connection_id: &'a str,
        _db: u16,
        _command: &'a str,
        _cfg: &'a McpConfig,
    ) -> BoxFuture<'a, Result<crate::sql_client::redis::RedisCommandResult, String>> {
        Box::pin(async { Err("当前 MCP 后端不支持 Redis 查询。".into()) })
    }
    fn redis_execute_write<'a>(
        &'a self,
        _connection_id: &'a str,
        _db: u16,
        _command: &'a str,
        _cfg: &'a McpConfig,
    ) -> BoxFuture<'a, Result<crate::sql_client::redis::RedisCommandResult, String>> {
        Box::pin(async { Err("当前 MCP 后端不支持 Redis 写入。".into()) })
    }
    fn desktop_bridge_data_dir(&self) -> Option<&std::path::Path> {
        None
    }
    fn record_audit(&self, command: &str, reason: &str, action: &str);
    fn on_activity(&self, entry: &McpLogEntry);
}

struct RunningServer {
    port: u16,
    token: String,
    cancel: CancellationToken,
    handle: tauri::async_runtime::JoinHandle<()>,
}

struct RunningBridge {
    data_dir: std::path::PathBuf,
    pid: u32,
    cancel: CancellationToken,
    handle: tauri::async_runtime::JoinHandle<()>,
}

pub(crate) struct ServerShared {
    pub token: String,
    pub config: Arc<Mutex<McpConfig>>,
    pub proposals: Arc<proposals::PendingProposals>,
    pub jobs: Arc<jobs::McpJobManager>,
    pub read_concurrency: Arc<Semaphore>,
    pub proposal_concurrency: Arc<Semaphore>,
    pub requests_total: Arc<AtomicU64>,
    pub blocked_total: Arc<AtomicU64>,
    pub next_log_id: Arc<AtomicU64>,
    pub logs: Arc<Mutex<VecDeque<McpLogEntry>>>,
    pub backend: Arc<dyn McpBackend>,
}

impl ServerShared {
    pub fn config_snapshot(&self) -> McpConfig {
        let base = self
            .config
            .lock()
            .map(|c| c.clone())
            .unwrap_or_default();
        self.backend.current_config(&base)
    }

    pub fn push_log(
        &self,
        tool: &str,
        target: &str,
        allowed: bool,
        duration_ms: u64,
        summary: &str,
    ) {
        self.requests_total.fetch_add(1, Ordering::Relaxed);
        if !allowed {
            self.blocked_total.fetch_add(1, Ordering::Relaxed);
        }
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        let entry = McpLogEntry {
            id: self.next_log_id.fetch_add(1, Ordering::Relaxed),
            timestamp_ms: now,
            tool: tool.to_string(),
            target: target.to_string(),
            allowed,
            duration_ms,
            summary: crate::redact::redact_sensitive(summary)
                .chars()
                .take(240)
                .collect(),
        };
        if let Ok(mut guard) = self.logs.lock() {
            if guard.len() >= MAX_LOGS {
                guard.pop_front();
            }
            guard.push_back(entry.clone());
        }
        self.backend.on_activity(&entry);
    }
}

#[derive(Clone, Copy)]
pub(super) enum StartMode { Start, RestartIfRunning, EnsureRunning }

pub struct McpServerState {
    config: Arc<Mutex<McpConfig>>,
    bridge_config: Arc<Mutex<McpConfig>>,
    proposals: Arc<proposals::PendingProposals>,
    jobs: Arc<jobs::McpJobManager>,
    running: tokio::sync::Mutex<Option<RunningServer>>,
    bridge: tokio::sync::Mutex<Option<RunningBridge>>,
    active_port: AtomicU64,
    last_error: Mutex<Option<String>>,
    requests_total: Arc<AtomicU64>,
    blocked_total: Arc<AtomicU64>,
    next_log_id: Arc<AtomicU64>,
    logs: Arc<Mutex<VecDeque<McpLogEntry>>>,
}

impl Default for McpServerState {
    fn default() -> Self {
        let mut bridge_cfg = McpConfig {
            auto_start: false,
            port: DEFAULT_PORT,
            allow_proposals: false,
            allowed_envs: vec![
                "dev".into(),
                "staging".into(),
                "prod".into(),
                "untagged".into(),
            ],
            allow_local_session: true,
            ..McpConfig::default()
        };
        bridge_cfg = bridge_cfg.normalized();
        Self {
            config: Arc::new(Mutex::new(McpConfig::default())),
            bridge_config: Arc::new(Mutex::new(bridge_cfg)),
            proposals: Arc::new(proposals::PendingProposals::default()),
            jobs: Arc::new(jobs::McpJobManager::default()),
            running: tokio::sync::Mutex::new(None),
            bridge: tokio::sync::Mutex::new(None),
            active_port: AtomicU64::new(0),
            last_error: Mutex::new(None),
            requests_total: Arc::new(AtomicU64::new(0)),
            blocked_total: Arc::new(AtomicU64::new(0)),
            next_log_id: Arc::new(AtomicU64::new(1)),
            logs: Arc::new(Mutex::new(VecDeque::with_capacity(MAX_LOGS))),
        }
    }
}

pub(crate) fn generate_token() -> Result<String, String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|e| format!("无法生成安全随机令牌：{e}"))?;
    let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    Ok(format!("conch_mcp_{hex}"))
}

pub(crate) fn mask_token(token: &str) -> String {
    let tail: String = token
        .chars()
        .rev()
        .take(6)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    format!("conch_mcp_••••••{tail}")
}

pub(crate) fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn load_config(store: &Store) -> McpConfig {
    store
        .setting_get(CONFIG_KEY)
        .ok()
        .flatten()
        .and_then(|raw| serde_json::from_str::<McpConfig>(&raw).ok())
        .map(McpConfig::normalized)
        .unwrap_or_default()
}

pub(super) fn save_config(store: &Store, config: &McpConfig) -> Result<(), String> {
    let raw = serde_json::to_string(config).map_err(|e| e.to_string())?;
    store.setting_set(CONFIG_KEY, &raw)
}

pub(crate) fn load_cluster_envs(store: &Store) -> BTreeMap<String, String> {
    store
        .setting_get(CLUSTER_ENVS_KEY)
        .ok()
        .flatten()
        .and_then(|raw| serde_json::from_str::<BTreeMap<String, String>>(&raw).ok())
        .unwrap_or_default()
}

pub(crate) fn resolve_cluster_env(
    envs: &BTreeMap<String, String>,
    connection_id: &str,
    context_name: &str,
) -> String {
    if !connection_id.is_empty() {
        if let Some(env) = envs.get(connection_id) {
            return env.clone();
        }
    }
    if let Some(env) = envs.get(context_name) {
        return env.clone();
    }
    let suffix = format!(":{context_name}");
    for (k, v) in envs {
        if k.ends_with(&suffix) {
            return v.clone();
        }
    }
    String::new()
}

/// Filter recent scheduler anomaly/error runs against the active MCP environment whitelist.
/// Excludes any run whose associated scheduled job targets a host or kube context in a disallowed
/// environment (e.g. `prod`), or targets local when `allow_local_session` is false.
pub(crate) fn list_scoped_anomalies_from_store(
    store: &Store,
    contexts: &[McpKubeContext],
    cfg: &McpConfig,
    limit: usize,
) -> Result<Vec<ScheduledRunRow>, String> {
    use std::collections::HashMap;

    let cap = limit.clamp(1, 50);
    let scan_cap = (cap * 10).clamp(50, 500) as i64;
    let mut st = store
        .conn
        .prepare(
            "SELECT id,job_id,job_name,trigger_kind,status,summary,detail_json,ai_summary_text,started_at,finished_at
             FROM scheduled_runs WHERE status IN ('anomaly', 'error') ORDER BY started_at DESC LIMIT ?1",
        )
        .map_err(|e| e.to_string())?;
    let rows = st
        .query_map([scan_cap], |r| {
            Ok(ScheduledRunRow {
                id: r.get(0)?,
                job_id: r.get(1)?,
                job_name: r.get(2)?,
                trigger_kind: r.get(3)?,
                status: r.get(4)?,
                summary: r.get(5)?,
                detail_json: r.get(6)?,
                ai_summary_text: r.get(7)?,
                started_at: r.get(8)?,
                finished_at: r.get(9)?,
            })
        })
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;

    let jobs: HashMap<String, crate::store::ScheduledJobRow> = store
        .scheduled_jobs_list()
        .unwrap_or_default()
        .into_iter()
        .map(|j| (j.id.clone(), j))
        .collect();
    let host_envs: HashMap<i64, String> = store
        .host_list()
        .unwrap_or_default()
        .into_iter()
        .map(|h| (h.id, h.env))
        .collect();
    let cluster_envs = load_cluster_envs(store);
    let ctx_envs: HashMap<&str, &str> = contexts
        .iter()
        .map(|c| (c.name.as_str(), c.env.as_str()))
        .collect();

    let mut filtered = Vec::with_capacity(cap);
    for row in rows {
        let allowed = match jobs.get(&row.job_id) {
            Some(job) => match job.target_kind.trim() {
                "local" => cfg.allow_local_session,
                "ssh_hosts" => {
                    if job.target_ids.is_empty() || job.target_ids.iter().any(|t| t == "*") {
                        !host_envs.values().any(|e| !cfg.is_env_allowed(e))
                            && (!host_envs.is_empty() || cfg.is_env_allowed(""))
                    } else {
                        job.target_ids.iter().all(|tid| {
                            let env = tid
                                .trim()
                                .parse::<i64>()
                                .ok()
                                .and_then(|id| host_envs.get(&id))
                                .map(String::as_str)
                                .unwrap_or("");
                            cfg.is_env_allowed(env)
                        })
                    }
                }
                "kube_contexts" => {
                    if job.target_ids.is_empty() || job.target_ids.iter().any(|t| t == "*") {
                        !contexts.iter().any(|c| !cfg.is_env_allowed(&c.env))
                            && !cluster_envs.values().any(|e| !cfg.is_env_allowed(e))
                    } else {
                        job.target_ids.iter().all(|ctx| {
                            let env = ctx_envs
                                .get(ctx.as_str())
                                .map(|s| (*s).to_string())
                                .unwrap_or_else(|| resolve_cluster_env(&cluster_envs, "", ctx));
                            cfg.is_env_allowed(&env)
                        })
                    }
                }
                _ => cfg.is_env_allowed(""),
            },
            None => cfg.is_env_allowed(""),
        };
        if allowed {
            filtered.push(row);
            if filtered.len() >= cap {
                break;
            }
        }
    }
    Ok(filtered)
}

fn ensure_token() -> Result<String, String> {
    if let Some(existing) = secrets::get(TOKEN_KEY)? {
        if existing.len() >= 32 {
            return Ok(existing);
        }
    }
    let fresh = generate_token()?;
    secrets::set(TOKEN_KEY, &fresh)?;
    Ok(fresh)
}

pub(super) async fn ensure_token_async() -> Result<String, String> {
    tokio::task::spawn_blocking(ensure_token)
        .await
        .map_err(|e| e.to_string())?
}

async fn bind_loopback(preferred_port: u16) -> Result<(TcpListener, u16), String> {
    let base = preferred_port.max(1024);
    let mut last_err = None;
    for offset in 0..PORT_FALLBACK_SPAN {
        let Some(candidate) = base.checked_add(offset) else {
            break;
        };
        let addr = SocketAddr::from(([127, 0, 0, 1], candidate));
        match TcpListener::bind(addr).await {
            Ok(listener) => {
                let actual = listener
                    .local_addr()
                    .map(|a| a.port())
                    .unwrap_or(candidate);
                return Ok((listener, actual));
            }
            Err(err) => last_err = Some(err),
        }
    }
    Err(format!(
        "无法在 127.0.0.1:{base}..{} 监听本地 MCP 服务：{}",
        base.saturating_add(PORT_FALLBACK_SPAN - 1),
        last_err
            .map(|e| e.to_string())
            .unwrap_or_else(|| "端口不可用".into())
    ))
}

impl McpServerState {
    pub fn follow_switched_shell(&self) -> bool {
        self.config
            .lock()
            .map(|c| c.follow_switched_shell)
            .unwrap_or(true)
    }

    pub(super) fn sync_bridge_config(&self, cfg: &McpConfig) {
        if let Ok(mut b) = self.bridge_config.lock() {
            b.access_level = cfg.normalized_access_level().into();
            b.allow_proposals = cfg.allow_proposals;
            b.proposal_timeout_secs = cfg.proposal_timeout_secs;
            b.follow_switched_shell = cfg.follow_switched_shell;
        }
    }

    pub fn init_from_store(&self, app: AppHandle) {
        let config = app
            .state::<Mutex<Store>>()
            .lock()
            .map(|s| load_config(&s))
            .unwrap_or_default();
        let should_auto_start = config.auto_start;
        self.sync_bridge_config(&config);
        if let Ok(mut guard) = self.config.lock() {
            *guard = config;
        }
        if should_auto_start {
            let app_auto = app.clone();
            tauri::async_runtime::spawn(async move {
                let state = app_auto.state::<McpServerState>();
                if let Err(err) = state.start_inner(&app_auto, None).await {
                    eprintln!("[conch] mcp auto-start failed: {err}");
                }
            });
        }
        // Always start the internal ephemeral loopback TLS bridge so local `conch mcp-serve`
        // processes can reuse live Desktop SSH sessions & interactive Keychain auth even when
        // the external HTTP MCP listener is disabled.
        let app_bridge = app;
        tauri::async_runtime::spawn(async move {
            let state = app_bridge.state::<McpServerState>();
            if let Err(err) = state.start_desktop_bridge(&app_bridge).await {
                eprintln!("[conch] desktop mcp bridge start failed: {err}");
            }
        });
    }

    async fn start_desktop_bridge(&self, app: &AppHandle) -> Result<(), String> {
        let mut guard = self.bridge.lock().await;
        if guard.is_some() {
            return Ok(());
        }
        let data_dir = app.path().app_data_dir().map_err(|e| e.to_string())?;
        let listener = TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0)))
            .await
            .map_err(|e| format!("无法监听桌面桥接端口：{e}"))?;
        let port = listener
            .local_addr()
            .map_err(|e| e.to_string())?
            .port();
        let (tls, cert_der_base64) = desktop_bridge::create_ephemeral_tls()?;
        let token = generate_token()?;
        let pid = std::process::id();
        let desc = desktop_bridge::DesktopBridgeDescriptor {
            pid,
            port,
            cert_der_base64,
            token: token.clone(),
            started_at_ms: now_epoch_ms(),
        };
        desktop_bridge::write_descriptor_atomic(&data_dir, &desc)?;

        let cancel = CancellationToken::new();
        // The internal loopback bridge (`0600` owner-only, pinned ephemeral TLS, 256-bit token)
        // mirrors Desktop's configured `access_level` live and only receives calls AFTER the
        // local `conch mcp-serve` caller has already enforced its own `--envs` / `--hosts` /
        // `mcp.config` scope and narrowed via `X-Conch-Scope-Envs` + `X-Conch-Access-Level`.
        if let Ok(mut b) = self.bridge_config.lock() {
            b.port = port;
            if let Ok(cfg) = self.config.lock() {
                b.access_level = cfg.normalized_access_level().into();
                b.allow_proposals = cfg.allow_proposals;
                b.proposal_timeout_secs = cfg.proposal_timeout_secs;
                b.follow_switched_shell = cfg.follow_switched_shell;
            }
        }
        let shared = Arc::new(ServerShared {
            token,
            config: self.bridge_config.clone(),
            proposals: self.proposals.clone(),
            jobs: self.jobs.clone(),
            read_concurrency: Arc::new(Semaphore::new(MAX_CONCURRENT_READS)),
            proposal_concurrency: Arc::new(Semaphore::new(MAX_CONCURRENT_PROPOSALS)),
            requests_total: self.requests_total.clone(),
            blocked_total: self.blocked_total.clone(),
            next_log_id: self.next_log_id.clone(),
            logs: self.logs.clone(),
            backend: Arc::new(TauriMcpBackend { app: app.clone() }),
        });
        let cancel_clone = cancel.clone();
        let handle = tauri::async_runtime::spawn(async move {
            protocol::serve_loop_with_tls(listener, shared, cancel_clone, Some(tls)).await;
        });
        *guard = Some(RunningBridge {
            data_dir,
            pid,
            cancel,
            handle,
        });
        Ok(())
    }

    pub(crate) async fn ensure_assist_server(&self, app: &AppHandle) -> Result<(), String> {
        if !self.config.lock().map_err(|e| e.to_string())?.is_env_allowed("untagged") {
            return Err("本地 MCP 环境策略未允许无标签节点。 / Local MCP policy excludes untagged nodes.".into());
        }
        self.start_locked(app, None, StartMode::EnsureRunning).await.map(|_| ())
    }

    pub fn active_proposals_count(&self) -> usize {
        self.proposals.active_count()
    }

    pub async fn shutdown(&self) {
        self.proposals.cancel_all();
        self.jobs.cancel_all();
        crate::ops_engine::watch::cancel_all_watches().await;
        let running = self.running.lock().await.take();
        self.active_port.store(0, Ordering::Relaxed);
        if let Some(srv) = running {
            srv.cancel.cancel();
            let _ = tokio::time::timeout(Duration::from_secs(2), srv.handle).await;
        }
        let bridge = self.bridge.lock().await.take();
        if let Some(b) = bridge {
            b.cancel.cancel();
            desktop_bridge::remove_descriptor_if_owned(&b.data_dir, b.pid);
            let _ = tokio::time::timeout(Duration::from_secs(2), b.handle).await;
        }
    }

    pub(super) async fn start_inner(&self, app: &AppHandle, port_override: Option<u16>) -> Result<McpStatus, String> {
        self.start_locked(app, port_override, StartMode::Start).await
    }

    pub(super) async fn start_locked(
        &self,
        app: &AppHandle,
        port_override: Option<u16>,
        mode: StartMode,
    ) -> Result<McpStatus, String> {
        let mut guard = self.running.lock().await;
        if matches!((mode, guard.is_some()),
            (StartMode::RestartIfRunning, false) | (StartMode::EnsureRunning, true)) {
            drop(guard);
            let status = self.status_snapshot().await;
            let _ = app.emit("mcp-status-changed", &status);
            return Ok(status);
        }
        if let Some(p) = port_override {
            if p < 1024 {
                return Err("端口必须为 1024–65535 之间的非特权端口。".into());
            }
        }
        let had_prev = guard.is_some();
        if let Some(prev) = guard.take() {
            prev.cancel.cancel();
            let _ = tokio::time::timeout(Duration::from_secs(2), prev.handle).await;
            self.active_port.store(0, Ordering::Relaxed);
        }
        let configured_port = {
            let mut cfg = self.config.lock().map_err(|e| e.to_string())?;
            if let Some(p) = port_override {
                cfg.port = p;
                if let Ok(store) = app.state::<Mutex<Store>>().lock() {
                    let _ = save_config(&store, &cfg);
                }
            }
            cfg.port
        };

        let token = match ensure_token_async().await {
            Ok(t) => t,
            Err(err) => {
                if let Ok(mut e) = self.last_error.lock() {
                    *e = Some(err.clone());
                }
                drop(guard);
                if had_prev {
                    let st = self.status_snapshot().await;
                    let _ = app.emit("mcp-status-changed", &st);
                }
                return Err(err);
            }
        };

        let (listener, actual_port) = match bind_loopback(configured_port).await {
            Ok(pair) => pair,
            Err(err) => {
                if let Ok(mut e) = self.last_error.lock() {
                    *e = Some(err.clone());
                }
                drop(guard);
                if had_prev {
                    let st = self.status_snapshot().await;
                    let _ = app.emit("mcp-status-changed", &st);
                }
                return Err(err);
            }
        };

        let (tls, endpoint) = assist::desktop_transport(actual_port, &token)?;
        app.state::<Mutex<Store>>().lock().map_err(|e| e.to_string())?
            .setting_set(assist::ENDPOINT_KEY, &endpoint)?;
        let cancel = CancellationToken::new();
        let shared = Arc::new(ServerShared {
            token: token.clone(),
            config: self.config.clone(),
            proposals: self.proposals.clone(),
            jobs: self.jobs.clone(),
            read_concurrency: Arc::new(Semaphore::new(MAX_CONCURRENT_READS)),
            proposal_concurrency: Arc::new(Semaphore::new(MAX_CONCURRENT_PROPOSALS)),
            requests_total: self.requests_total.clone(),
            blocked_total: self.blocked_total.clone(),
            next_log_id: self.next_log_id.clone(),
            logs: self.logs.clone(),
            backend: Arc::new(TauriMcpBackend { app: app.clone() }),
        });

        let cancel_clone = cancel.clone();
        let handle = tauri::async_runtime::spawn(async move {
            protocol::serve_loop_with_tls(listener, shared, cancel_clone, Some(tls)).await;
        });

        self.active_port.store(actual_port as u64, Ordering::Relaxed);
        if let Ok(mut e) = self.last_error.lock() {
            *e = None;
        }
        *guard = Some(RunningServer {
            port: actual_port,
            token,
            cancel,
            handle,
        });
        drop(guard);
        let status = self.status_snapshot().await;
        let _ = app.emit("mcp-status-changed", &status);
        Ok(status)
    }

    pub async fn status_snapshot(&self) -> McpStatus {
        let cfg = self
            .config
            .lock()
            .map(|c| c.clone())
            .unwrap_or_default();
        let running_info = {
            let guard = self.running.lock().await;
            guard
                .as_ref()
                .map(|srv| (srv.port, mask_token(&srv.token)))
        };
        let (running, port, token_preview, token_configured) = match running_info {
            Some((port, preview)) => (true, port, Some(preview), true),
            None => {
                let stored = tokio::task::spawn_blocking(|| secrets::get(TOKEN_KEY).ok().flatten())
                    .await
                    .ok()
                    .flatten();
                (
                    false,
                    cfg.port,
                    stored.as_deref().map(mask_token),
                    stored.is_some(),
                )
            }
        };
        let last_error = self.last_error.lock().ok().and_then(|e| e.clone());
        McpStatus {
            running,
            url: running.then(|| format!("http://127.0.0.1:{port}/mcp")),
            port,
            configured_port: cfg.port,
            auto_start: cfg.auto_start,
            token_configured,
            token_preview,
            tool_names: tools::tool_names_for_config(&cfg),
            mode: cfg.mode(),
            access_level: cfg.normalized_access_level().into(),
            allow_proposals: cfg.allow_proposals,
            proposal_timeout_secs: cfg.proposal_timeout_secs,
            allowed_envs: cfg.allowed_envs,
            allow_local_session: cfg.allow_local_session,
            follow_switched_shell: cfg.follow_switched_shell,
            requests_total: self.requests_total.load(Ordering::Relaxed),
            blocked_total: self.blocked_total.load(Ordering::Relaxed),
            last_error,
        }
    }
}
