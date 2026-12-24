//! Unified Caller Authorization Context and Asset-ID target router shared by
//! Conch's built-in Agent, Global AI Ops Workbench, and external MCP Server.
//!
//! Security invariants:
//! - Models cannot escalate privileges by switching between built-in Agent tools and MCP tools.
//! - Multi-host operations route strictly by saved asset IDs (`host_id` / `group_name` / `alias`
//!   resolved from SQLite `Store`), never by raw arbitrary IP strings or nested `ssh` commands.
//! - Denied or unresolved targets are returned explicitly so both AI and operators see exact gaps.

use crate::{
    mcp::McpConfig,
    store::{Host, Store},
};
use serde::{Deserialize, Serialize};

pub const AGENT_OPS_SCOPE_KEY: &str = "agent.ops.scope.v1";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CallerKind {
    BuiltInAgent,
    ExternalMcp,
}

impl CallerKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::BuiltInAgent => "agent",
            Self::ExternalMcp => "mcp",
        }
    }
}

fn default_agent_allowed_envs() -> Vec<String> {
    vec![
        "dev".into(),
        "staging".into(),
        "prod".into(),
        "untagged".into(),
    ]
}

fn default_true() -> bool {
    true
}

/// Persisted scope policy for Conch's built-in Agent & Global AI Ops Workbench.
/// Operators can restrict extra production environments or local shell access here.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentOpsScopeConfig {
    #[serde(default = "default_agent_allowed_envs")]
    pub allowed_envs: Vec<String>,
    #[serde(default = "default_true")]
    pub allow_local_session: bool,
    /// When set, cross-host read-only access to `prod` hosts requires explicit opt-in in settings.
    #[serde(default = "default_true")]
    pub allow_cross_host_prod_read: bool,
}

impl Default for AgentOpsScopeConfig {
    fn default() -> Self {
        Self {
            allowed_envs: default_agent_allowed_envs(),
            allow_local_session: true,
            allow_cross_host_prod_read: true,
        }
    }
}

impl AgentOpsScopeConfig {
    pub fn normalized(mut self) -> Self {
        let mut clean = Vec::new();
        for env in self.allowed_envs {
            let norm = env.trim().to_ascii_lowercase();
            if matches!(norm.as_str(), "dev" | "staging" | "prod" | "untagged")
                && !clean.contains(&norm)
            {
                clean.push(norm);
            }
        }
        if clean.is_empty() {
            clean.push("dev".into());
            clean.push("staging".into());
            clean.push("untagged".into());
        }
        self.allowed_envs = clean;
        self
    }

    pub fn load(store: &Store) -> Self {
        store
            .setting_get(AGENT_OPS_SCOPE_KEY)
            .ok()
            .flatten()
            .and_then(|raw| serde_json::from_str::<Self>(&raw).ok())
            .map(Self::normalized)
            .unwrap_or_default()
    }

    pub fn save(&self, store: &Store) -> Result<Self, String> {
        let clean = self.clone().normalized();
        let json = serde_json::to_string(&clean).map_err(|e| e.to_string())?;
        store.setting_set(AGENT_OPS_SCOPE_KEY, &json)?;
        Ok(clean)
    }
}

/// Unified permission context passed into every Rust Ops Engine & Infra tool.
#[derive(Debug, Clone)]
pub struct CallerAuthContext {
    pub caller: CallerKind,
    pub allowed_envs: Vec<String>,
    pub allow_local_session: bool,
    pub allow_cross_host_prod_read: bool,
    pub allow_proposals: bool,
    pub host_allowlist: Vec<String>,
}

impl CallerAuthContext {
    pub fn for_agent(store: &Store) -> Self {
        let cfg = AgentOpsScopeConfig::load(store);
        Self {
            caller: CallerKind::BuiltInAgent,
            allowed_envs: cfg.allowed_envs,
            allow_local_session: cfg.allow_local_session,
            allow_cross_host_prod_read: cfg.allow_cross_host_prod_read,
            allow_proposals: true,
            host_allowlist: Vec::new(),
        }
    }

    pub fn for_mcp(cfg: &McpConfig, host_allowlist: Vec<String>) -> Self {
        let norm_cfg = cfg.clone().normalized();
        let allow_prod = norm_cfg.is_env_allowed("prod");
        Self {
            caller: CallerKind::ExternalMcp,
            allowed_envs: norm_cfg.allowed_envs,
            allow_local_session: norm_cfg.allow_local_session,
            allow_cross_host_prod_read: allow_prod,
            allow_proposals: norm_cfg.allow_proposals,
            host_allowlist: host_allowlist
                .into_iter()
                .map(|s| s.trim().to_ascii_lowercase())
                .filter(|s| !s.is_empty())
                .collect(),
        }
    }

    pub fn normalize_env(env: &str) -> &'static str {
        McpConfig::normalize_scope_env(env)
    }

    pub fn is_env_allowed(&self, env: &str) -> bool {
        let norm = Self::normalize_env(env);
        self.allowed_envs.iter().any(|e| e == norm)
    }

    pub fn is_host_allowed(&self, host: &Host) -> bool {
        let norm = Self::normalize_env(&host.env);
        if !self.is_env_allowed(norm) {
            return false;
        }
        if norm == "prod" && !self.allow_cross_host_prod_read {
            return false;
        }
        if !self.host_allowlist.is_empty() {
            let id_str = host.id.to_string();
            let alias = host.alias.trim().to_ascii_lowercase();
            let addr = host.host.trim().to_ascii_lowercase();
            if !self
                .host_allowlist
                .iter()
                .any(|a| a == &id_str || a == &alias || a == &addr)
            {
                return false;
            }
        }
        true
    }

    pub fn is_db_allowed(&self, env: &str, mcp_access: &str) -> bool {
        let mode = mcp_access.trim().to_ascii_lowercase();
        if mode == "disabled" {
            return false;
        }
        if matches!(mode.as_str(), "allow" | "readonly" | "readwrite") {
            return true;
        }
        if env.trim().eq_ignore_ascii_case("local") {
            return self.allow_local_session;
        }
        self.is_env_allowed(env)
    }

    pub fn is_infra_allowed(&self, env: &str) -> bool {
        self.is_env_allowed(env)
    }

    pub fn is_kube_allowed(&self, env: &str) -> bool {
        self.is_env_allowed(env)
    }

    pub fn denial_reason_for_env(&self, label: &str, env: &str) -> String {
        let norm = Self::normalize_env(env).to_uppercase();
        match self.caller {
            CallerKind::ExternalMcp => format!(
                "目标「{label}」所属环境（{norm}）不在 MCP 允许白名单内，已拒绝访问。"
            ),
            CallerKind::BuiltInAgent => format!(
                "目标「{label}」所属环境（{norm}）未对 AI 跨资产策略开放，已拒绝访问（可在设置中调整 AI 运维作用域）。"
            ),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeniedTarget {
    pub asset_type: String,
    pub id: String,
    pub label: String,
    pub env: String,
    pub reason: String,
}

#[derive(Debug, Clone, Default)]
pub struct HostTargetFilter {
    pub group: Option<String>,
    pub host_ids: Vec<i64>,
    pub host_aliases: Vec<String>,
    pub env: Option<String>,
    pub max_hosts: usize,
}

#[derive(Debug, Clone)]
pub struct ResolvedHostTargets {
    pub authorized: Vec<Host>,
    pub denied: Vec<DeniedTarget>,
    pub unresolved: Vec<String>,
    pub truncated_count: usize,
}

/// Resolve hosts strictly from saved SQLite inventory (never arbitrary IPs),
/// splitting authorized targets from explicitly reported denied/unresolved entries.
pub fn resolve_host_targets(
    hosts: &[Host],
    auth: &CallerAuthContext,
    filter: &HostTargetFilter,
) -> ResolvedHostTargets {
    let max_hosts = if filter.max_hosts == 0 {
        20
    } else {
        filter.max_hosts.clamp(1, 50)
    };
    let mut matched: Vec<Host> = Vec::new();
    let mut seen_ids = std::collections::HashSet::new();
    let mut unresolved = Vec::new();

    let has_explicit = !filter.host_ids.is_empty() || !filter.host_aliases.is_empty();

    if has_explicit {
        for &id in &filter.host_ids {
            if let Some(h) = hosts.iter().find(|h| h.id == id) {
                if seen_ids.insert(h.id) {
                    matched.push(h.clone());
                }
            } else {
                unresolved.push(format!("host_id:{id}"));
            }
        }
        for raw in &filter.host_aliases {
            let key = raw.trim();
            if key.is_empty() {
                continue;
            }
            // Match ALL saved hosts with the same alias (real inventories often have duplicate
            // aliases on distinct IPs), then fall back to `host:<id>` or saved host address.
            let mut found_any = false;
            for h in hosts.iter().filter(|h| h.alias.eq_ignore_ascii_case(key)) {
                found_any = true;
                if seen_ids.insert(h.id) {
                    matched.push(h.clone());
                }
            }
            if !found_any {
                if let Some(id) = key.strip_prefix("host:").and_then(|s| s.parse::<i64>().ok()) {
                    if let Some(h) = hosts.iter().find(|h| h.id == id) {
                        found_any = true;
                        if seen_ids.insert(h.id) {
                            matched.push(h.clone());
                        }
                    }
                }
            }
            if !found_any {
                for h in hosts.iter().filter(|h| h.host.eq_ignore_ascii_case(key)) {
                    found_any = true;
                    if seen_ids.insert(h.id) {
                        matched.push(h.clone());
                    }
                }
            }
            if !found_any {
                unresolved.push(key.to_string());
            }
        }
    } else {
        let group_q = filter
            .group
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let env_q = filter
            .env
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(CallerAuthContext::normalize_env);

        for h in hosts {
            // Only SSH/Mosh hosts support remote command diagnostics.
            if !h.protocol.is_empty() && !matches!(h.protocol.as_str(), "ssh" | "mosh") {
                continue;
            }
            if let Some(gq) = group_q {
                let g = h.group_name.trim();
                let matches_group = g.eq_ignore_ascii_case(gq)
                    || (gq.eq_ignore_ascii_case("ungrouped") && g.is_empty())
                    || (gq == "未分组" && g.is_empty());
                if !matches_group {
                    continue;
                }
            }
            if let Some(eq) = env_q {
                if CallerAuthContext::normalize_env(&h.env) != eq {
                    continue;
                }
            }
            if seen_ids.insert(h.id) {
                matched.push(h.clone());
            }
        }
    }

    let mut authorized = Vec::new();
    let mut denied = Vec::new();
    for h in matched {
        if !h.protocol.is_empty() && !matches!(h.protocol.as_str(), "ssh" | "mosh") {
            denied.push(DeniedTarget {
                asset_type: "host".into(),
                id: h.id.to_string(),
                label: h.alias.clone(),
                env: CallerAuthContext::normalize_env(&h.env).into(),
                reason: format!("协议 {} 不支持 SSH 远程只读巡检", h.protocol),
            });
            continue;
        }
        if auth.is_host_allowed(&h) {
            authorized.push(h);
        } else {
            denied.push(DeniedTarget {
                asset_type: "host".into(),
                id: h.id.to_string(),
                label: h.alias.clone(),
                env: CallerAuthContext::normalize_env(&h.env).into(),
                reason: auth.denial_reason_for_env(&h.alias, &h.env),
            });
        }
    }

    let truncated_count = authorized.len().saturating_sub(max_hosts);
    if authorized.len() > max_hosts {
        authorized.truncate(max_hosts);
    }

    ResolvedHostTargets {
        authorized,
        denied,
        unresolved,
        truncated_count,
    }
}
