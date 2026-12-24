//! Zero-Knowledge End-to-End Encrypted (E2EE) Full-Config Cross-Device Vault Sync.
//!
//! Captures hosts (with jump chains mapped by alias/identity), SSH tunnels, structured
//! DAG runbooks, credential-free scheduled job templates, MCP client server metadata,
//! ops playbooks, provider profiles, and full settings — plus optional Keychain credentials
//! strictly inside AES-256-GCM ciphertext.

pub mod backends;
pub mod crypto;
mod merge;

pub use backends::{
    VaultSyncConfig, VaultSyncConfigInput, VAULT_SYNC_CONFIG_KEY, WEBDAV_PASSWORD_SECRET_KEY,
};
pub use crypto::{EncryptedVaultEnvelope, DEFAULT_PBKDF2_ITERATIONS};
pub use merge::MergeStrategy;

use crate::{
    mcp_client::McpClientServer,
    preferences::Profile,
    runbooks::{RunbookStep, StructuredRunbook},
    scheduler::templates::SchedulerTemplateJob,
    secrets,
    store::{Host, HostInput, OpsPlaybookRow, SshHostCa, Store},
};
use merge::merge_snapshot_into_store;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{BTreeMap, HashMap},
    path::PathBuf,
    sync::Mutex,
    time::{SystemTime, UNIX_EPOCH},
};
use tauri::State;

pub const SNAPSHOT_SCHEMA_VERSION: u32 = 1;

pub const SYNC_SETTING_KEYS: &[&str] = &[
    "agent.mode",
    "agent.restore",
    "agent.rules",
    "terminal.snippets",
    "agent.policy.v1",
    "agent.routing.v1",
    "kube.cluster_envs.v1",
    "mcp.local.config.v1",
    "ops_playbooks",
    "terminal.appearance.v1",
    "recording.redact",
    "recording.autoProd",
    "shortcuts.custom.v1",
    "sftp.transfer_prefs.v1",
];

fn default_true() -> bool {
    true
}
fn default_keepalive_interval() -> i64 {
    30
}
fn default_keepalive_max() -> i64 {
    3
}
fn default_connect_timeout() -> i64 {
    15
}
fn default_auth_timeout() -> i64 {
    30
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VaultHostRef {
    pub alias: String,
    pub host: String,
    pub port: u16,
    pub username: String,
}

impl VaultHostRef {
    fn from_host(h: &Host) -> Self {
        Self {
            alias: h.alias.clone(),
            host: h.host.clone(),
            port: h.port,
            username: h.username.clone(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VaultHost {
    pub alias: String,
    pub host: String,
    pub port: u16,
    pub username: String,
    pub auth_type: String,
    #[serde(default)]
    pub group_name: String,
    #[serde(default)]
    pub key_path: Option<String>,
    #[serde(default)]
    pub jump_host_alias: Option<String>,
    #[serde(default)]
    pub jump_host_ref: Option<VaultHostRef>,
    #[serde(default = "default_true")]
    pub keepalive_enabled: bool,
    #[serde(default = "default_keepalive_interval")]
    pub keepalive_interval_secs: i64,
    #[serde(default = "default_keepalive_max")]
    pub keepalive_max: i64,
    #[serde(default = "default_connect_timeout")]
    pub connect_timeout_secs: i64,
    #[serde(default = "default_auth_timeout")]
    pub auth_timeout_secs: i64,
    #[serde(default)]
    pub env: String,
    #[serde(default)]
    pub forward_agent: bool,
    #[serde(default)]
    pub proxy_type: String,
    #[serde(default)]
    pub proxy_host: String,
    #[serde(default)]
    pub proxy_port: u16,
    #[serde(default)]
    pub proxy_command: String,
    #[serde(default)]
    pub proxy_username: String,
    #[serde(default)]
    pub auto_record: bool,
    #[serde(default)]
    pub legacy_crypto: bool,
    #[serde(default = "default_mosh_mode")]
    pub mosh_mode: String,
    #[serde(default)]
    pub bastion_single_pty: bool,
    #[serde(default)]
    pub certificate_path: Option<String>,
    #[serde(default = "default_forward_x11")]
    pub forward_x11: String,
    #[serde(default = "default_file_transfer_mode")]
    pub file_transfer_mode: String,
    #[serde(default = "default_encoding")]
    pub encoding: String,
    #[serde(default = "default_backspace_sequence")]
    pub backspace_sequence: String,
    #[serde(default)]
    pub disable_monitoring: bool,
    #[serde(default)]
    pub local_cmd_pre_connect: String,
    #[serde(default)]
    pub local_cmd_post_connect: String,
    #[serde(default)]
    pub local_cmd_pre_disconnect: String,
    #[serde(default = "default_session_log_mode")]
    pub session_log_mode: String,
    #[serde(default)]
    pub session_log_dir: String,
    #[serde(default = "default_true")]
    pub session_log_auto_filename: bool,
    #[serde(default)]
    pub jump_host_refs: Vec<VaultHostRef>,
    #[serde(default)]
    pub credential_id: String,
    #[serde(default = "default_host_protocol")]
    pub protocol: String,
    #[serde(default = "default_telnet_line_ending")]
    pub telnet_line_ending: String,
    #[serde(default)]
    pub serial_config: String,
    #[serde(default)]
    pub rdp_options: String,
    #[serde(default)]
    pub vnc_options: String,
    #[serde(default)]
    pub expect_rules: String,
}

fn default_mosh_mode() -> String {
    "off".into()
}

fn default_forward_x11() -> String {
    "off".into()
}

fn default_file_transfer_mode() -> String {
    "auto".into()
}

fn default_encoding() -> String {
    "UTF-8".into()
}

fn default_backspace_sequence() -> String {
    "DEL".into()
}

fn default_session_log_mode() -> String {
    "disabled".into()
}

fn default_host_protocol() -> String {
    "ssh".into()
}

fn default_telnet_line_ending() -> String {
    "CRLF".into()
}

impl VaultHost {
    pub(crate) fn to_host_input(&self, id: Option<i64>, jump_host_id: Option<i64>) -> HostInput {
        self.to_host_input_with_jumps(id, jump_host_id, String::new())
    }

    pub(crate) fn to_host_input_with_jumps(
        &self,
        id: Option<i64>,
        jump_host_id: Option<i64>,
        jump_host_ids: String,
    ) -> HostInput {
        HostInput {
            id,
            alias: self.alias.clone(),
            host: self.host.clone(),
            port: self.port,
            username: self.username.clone(),
            auth_type: self.auth_type.clone(),
            group_name: self.group_name.clone(),
            key_path: self.key_path.clone(),
            jump_host_id,
            password: None,
            passphrase: None,
            keepalive_enabled: self.keepalive_enabled,
            keepalive_interval_secs: self.keepalive_interval_secs,
            keepalive_max: self.keepalive_max,
            connect_timeout_secs: self.connect_timeout_secs,
            auth_timeout_secs: self.auth_timeout_secs,
            env: Some(self.env.clone()),
            forward_agent: self.forward_agent,
            proxy_type: self.proxy_type.clone(),
            proxy_host: self.proxy_host.clone(),
            proxy_port: self.proxy_port,
            proxy_command: self.proxy_command.clone(),
            proxy_username: self.proxy_username.clone(),
            proxy_password: None,
            auto_record: self.auto_record,
            legacy_crypto: self.legacy_crypto,
            mosh_mode: crate::mosh::normalize_mosh_mode(&self.mosh_mode),
            bastion_single_pty: self.bastion_single_pty,
            certificate_path: self.certificate_path.clone(),
            forward_x11: crate::x11::normalize_x11_mode(&self.forward_x11),
            file_transfer_mode: crate::store::normalize_file_transfer_mode(&self.file_transfer_mode),
            encoding: crate::store::normalize_encoding(&self.encoding),
            backspace_sequence: crate::store::normalize_backspace_sequence(&self.backspace_sequence),
            disable_monitoring: self.disable_monitoring,
            local_cmd_pre_connect: self.local_cmd_pre_connect.clone(),
            local_cmd_post_connect: self.local_cmd_post_connect.clone(),
            local_cmd_pre_disconnect: self.local_cmd_pre_disconnect.clone(),
            session_log_mode: crate::store::normalize_session_log_mode(&self.session_log_mode),
            session_log_dir: self.session_log_dir.clone(),
            session_log_auto_filename: self.session_log_auto_filename,
            jump_host_ids,
            credential_id: self.credential_id.clone(),
            protocol: crate::store::normalize_host_protocol(&self.protocol),
            telnet_line_ending: crate::store::normalize_telnet_line_ending(&self.telnet_line_ending),
            serial_config: self.serial_config.clone(),
            rdp_options: self.rdp_options.clone(),
            vnc_options: self.vnc_options.clone(),
            expect_rules: self.expect_rules.clone(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VaultSshTunnel {
    pub host_alias: String,
    #[serde(default)]
    pub host_ref: Option<VaultHostRef>,
    pub label: String,
    pub mode: String,
    pub local_port: u16,
    #[serde(default)]
    pub remote_host: String,
    #[serde(default)]
    pub remote_port: u16,
    #[serde(default)]
    pub auto_start: bool,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VaultHostCredential {
    pub host_ref: VaultHostRef,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub password: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub passphrase: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proxy_password: Option<String>,
}

impl std::fmt::Debug for VaultHostCredential {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VaultHostCredential").field("host_ref", &self.host_ref)
            .field("credentials", &"[redacted]").finish()
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VaultCredentials {
    #[serde(default)]
    pub hosts: Vec<VaultHostCredential>,
    #[serde(default)]
    pub provider_api_keys: BTreeMap<String, String>,
    #[serde(default)]
    pub mcp_client_tokens: BTreeMap<String, String>,
    #[serde(default)]
    pub reusable_credentials: BTreeMap<String, (Option<String>, Option<String>)>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VaultSnapshot {
    pub schema_version: u32,
    pub exported_at: u64,
    pub device_id: String,
    #[serde(default)]
    pub hosts: Vec<VaultHost>,
    #[serde(default)]
    pub ssh_tunnels: Vec<VaultSshTunnel>,
    #[serde(default)]
    pub ssh_host_cas: Vec<SshHostCa>,
    #[serde(default)]
    pub structured_runbooks: Vec<StructuredRunbook>,
    #[serde(default)]
    pub scheduled_jobs: Vec<SchedulerTemplateJob>,
    #[serde(default)]
    pub mcp_client_servers: Vec<McpClientServer>,
    #[serde(default)]
    pub ops_playbooks: Vec<OpsPlaybookRow>,
    #[serde(default)]
    pub providers: Vec<Profile>,
    #[serde(default)]
    pub default_provider: Option<String>,
    #[serde(default)]
    pub settings: BTreeMap<String, String>,
    #[serde(default)]
    pub credential_records: Vec<crate::store::CredentialRecord>,
    #[serde(default)]
    pub snippet_groups: Vec<crate::store::SnippetGroup>,
    #[serde(default)]
    pub snippet_items: Vec<crate::store::SnippetItem>,
    #[serde(default)]
    pub note_groups: Vec<crate::store::NoteGroup>,
    #[serde(default)]
    pub notes: Vec<crate::store::NoteRecord>,
    #[serde(default)]
    pub db_connections: Vec<crate::store::DbConnectionRecord>,
    #[serde(default)]
    pub sql_saved_queries: Vec<crate::store::SqlSavedQuery>,
    #[serde(default)]
    pub object_storage_connections: Vec<crate::store::ObjectStorageConnection>,
    #[serde(default)]
    pub http_saved_requests: Vec<crate::store::HttpSavedRequest>,
    #[serde(default)]
    pub infra_connections: Vec<crate::store::InfraConnection>,
    #[serde(default)]
    pub known_hosts: Vec<crate::store::KnownHostEntry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credentials: Option<VaultCredentials>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct VaultConflict {
    pub kind: String,
    pub name: String,
    pub local_summary: String,
    pub remote_summary: String,
    pub resolution: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VaultSyncSummary {
    pub hosts_added: usize,
    pub hosts_updated: usize,
    pub tunnels_merged: usize,
    pub runbooks_merged: usize,
    pub jobs_merged: usize,
    pub settings_merged: usize,
    pub credentials_restored: usize,
    pub conflicts: Vec<VaultConflict>,
    pub message: String,
}

pub(crate) struct CredentialLookupPlan {
    pub hosts: Vec<Host>,
    pub provider_names: Vec<String>,
    pub mcp_servers: Vec<(String, String)>,
    pub reusable_creds: Vec<crate::store::CredentialRecord>,
}

#[derive(Debug, Clone)]
pub(crate) struct PendingCredentialWrite {
    pub secret_key: String,
    pub secret_value: String,
    pub overwrite_existing: bool,
}

fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub(crate) fn list_runbooks_raw(store: &Store) -> Result<Vec<StructuredRunbook>, String> {
    let mut st = store
        .conn
        .prepare(
            "SELECT id,name,description,category,definition_json,created_at,updated_at
             FROM structured_runbooks ORDER BY updated_at DESC, id ASC",
        )
        .map_err(|e| e.to_string())?;
    let rows = st
        .query_map([], |r| {
            let def_raw: String = r.get(4)?;
            let (steps, inputs): (Vec<RunbookStep>, Vec<Value>) =
                match serde_json::from_str::<Value>(&def_raw) {
                    Ok(Value::Array(arr)) => (
                        serde_json::from_value(Value::Array(arr)).unwrap_or_default(),
                        Vec::new(),
                    ),
                    Ok(Value::Object(obj)) => (
                        obj.get("steps")
                            .cloned()
                            .and_then(|v| serde_json::from_value(v).ok())
                            .unwrap_or_default(),
                        obj.get("inputs")
                            .and_then(Value::as_array)
                            .cloned()
                            .unwrap_or_default(),
                    ),
                    _ => (Vec::new(), Vec::new()),
                };
            Ok(StructuredRunbook {
                id: r.get(0)?,
                name: r.get(1)?,
                description: r.get(2)?,
                category: r.get(3)?,
                inputs,
                steps,
                created_at: r.get(5)?,
                updated_at: r.get(6)?,
            })
        })
        .map_err(|e| e.to_string())?;
    rows.collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())
}

pub(crate) fn build_snapshot_from_store(
    store: &Store,
    device_id: &str,
) -> Result<(VaultSnapshot, CredentialLookupPlan), String> {
    let local_hosts = store.host_list()?;
    let id_map: HashMap<i64, &Host> = local_hosts.iter().map(|h| (h.id, h)).collect();

    let hosts: Vec<VaultHost> = local_hosts
        .iter()
        .map(|h| {
            let jump_host = h.jump_host_id.and_then(|jid| id_map.get(&jid).copied());
            let jump_host_refs: Vec<VaultHostRef> = crate::store::parse_jump_host_ids(&h.jump_host_ids)
                .into_iter()
                .filter_map(|jid| id_map.get(&jid).copied().map(VaultHostRef::from_host))
                .collect();
            VaultHost {
                alias: h.alias.clone(),
                host: h.host.clone(),
                port: h.port,
                username: h.username.clone(),
                auth_type: h.auth_type.clone(),
                group_name: h.group_name.clone(),
                key_path: h.key_path.clone(),
                jump_host_alias: jump_host.map(|j| j.alias.clone()),
                jump_host_ref: jump_host.map(VaultHostRef::from_host),
                keepalive_enabled: h.keepalive_enabled,
                keepalive_interval_secs: h.keepalive_interval_secs,
                keepalive_max: h.keepalive_max,
                connect_timeout_secs: h.connect_timeout_secs,
                auth_timeout_secs: h.auth_timeout_secs,
                env: h.env.clone(),
                forward_agent: h.forward_agent,
                proxy_type: h.proxy_type.clone(),
                proxy_host: h.proxy_host.clone(),
                proxy_port: h.proxy_port,
                proxy_command: h.proxy_command.clone(),
                proxy_username: h.proxy_username.clone(),
                auto_record: h.auto_record,
                legacy_crypto: h.legacy_crypto,
                mosh_mode: crate::mosh::normalize_mosh_mode(&h.mosh_mode),
                bastion_single_pty: h.bastion_single_pty,
                certificate_path: h.certificate_path.clone(),
                forward_x11: crate::x11::normalize_x11_mode(&h.forward_x11),
                file_transfer_mode: crate::store::normalize_file_transfer_mode(&h.file_transfer_mode),
                encoding: crate::store::normalize_encoding(&h.encoding),
                backspace_sequence: crate::store::normalize_backspace_sequence(&h.backspace_sequence),
                disable_monitoring: h.disable_monitoring,
                local_cmd_pre_connect: h.local_cmd_pre_connect.clone(),
                local_cmd_post_connect: h.local_cmd_post_connect.clone(),
                local_cmd_pre_disconnect: h.local_cmd_pre_disconnect.clone(),
                session_log_mode: crate::store::normalize_session_log_mode(&h.session_log_mode),
                session_log_dir: h.session_log_dir.clone(),
                session_log_auto_filename: h.session_log_auto_filename,
                jump_host_refs,
                credential_id: h.credential_id.clone(),
                protocol: crate::store::normalize_host_protocol(&h.protocol),
                telnet_line_ending: crate::store::normalize_telnet_line_ending(&h.telnet_line_ending),
                serial_config: h.serial_config.clone(),
                rdp_options: h.rdp_options.clone(),
                vnc_options: h.vnc_options.clone(),
                expect_rules: h.expect_rules.clone(),
            }
        })
        .collect();

    let ssh_host_cas = store.host_ca_list()?;

    let ssh_tunnels: Vec<VaultSshTunnel> = store
        .ssh_tunnel_configs_list(None)?
        .into_iter()
        .filter_map(|t| {
            let h = id_map.get(&t.host_id)?;
            Some(VaultSshTunnel {
                host_alias: h.alias.clone(),
                host_ref: Some(VaultHostRef::from_host(h)),
                label: t.label,
                mode: t.mode,
                local_port: t.local_port,
                remote_host: t.remote_host,
                remote_port: t.remote_port,
                auto_start: t.auto_start,
            })
        })
        .collect();

    let structured_runbooks = list_runbooks_raw(store)?;
    let templates_json = crate::scheduler::templates::export_templates(store, None)?;
    let template_env: crate::scheduler::templates::SchedulerTemplateEnvelope =
        serde_json::from_str(&templates_json).map_err(|e| e.to_string())?;
    let scheduled_jobs = template_env.jobs;

    let mcp_client_servers = crate::mcp_client::store_list_servers(store)?
        .into_iter()
        .map(|mut srv| {
            srv.has_auth_token = false;
            srv
        })
        .collect::<Vec<_>>();
    let ops_playbooks = store.ops_playbooks_list()?;
    let providers = crate::preferences::profiles(store)?;
    let default_provider = store
        .setting_get("provider.default")?
        .and_then(|raw| serde_json::from_str::<Profile>(&raw).ok())
        .map(|p| p.name);

    let mut settings = BTreeMap::new();
    for key in SYNC_SETTING_KEYS {
        if let Some(val) = store.setting_get(key)? {
            settings.insert((*key).to_string(), val);
        }
    }

    let credential_records = store
        .credential_list()?
        .into_iter()
        .filter(|c| c.sync_enabled)
        .collect::<Vec<_>>();
    let snippet_groups = store.snippet_group_list()?;
    let snippet_items = store.snippet_item_list()?;
    let note_groups = store.note_group_list()?;
    let notes = store.note_list(None)?;
    let db_connections = store.db_connection_list()?;
    let sql_saved_queries = store
        .sql_saved_query_list(None)?
        .into_iter()
        .filter(|q| q.is_favorite)
        .collect::<Vec<_>>();
    let object_storage_connections = store.object_storage_list()?;
    let http_saved_requests = store.http_saved_request_list()?;
    let infra_connections = store.infra_connection_list(None)?;
    let known_hosts = store.known_host_list()?;

    let plan = CredentialLookupPlan {
        hosts: local_hosts,
        provider_names: providers.iter().map(|p| p.name.clone()).collect(),
        mcp_servers: mcp_client_servers
            .iter()
            .map(|s| (s.id.clone(), s.name.clone()))
            .collect(),
        reusable_creds: credential_records.clone(),
    };

    let snapshot = VaultSnapshot {
        schema_version: SNAPSHOT_SCHEMA_VERSION,
        exported_at: now_unix_secs(),
        device_id: device_id.to_string(),
        hosts,
        ssh_tunnels,
        ssh_host_cas,
        structured_runbooks,
        scheduled_jobs,
        mcp_client_servers,
        ops_playbooks,
        providers,
        default_provider,
        settings,
        credential_records,
        snippet_groups,
        snippet_items,
        note_groups,
        notes,
        db_connections,
        sql_saved_queries,
        object_storage_connections,
        http_saved_requests,
        infra_connections,
        known_hosts,
        credentials: None,
    };
    Ok((snapshot, plan))
}

pub(crate) fn read_credentials_with<F>(
    plan: &CredentialLookupPlan,
    mut reader: F,
) -> Result<VaultCredentials, String>
where
    F: FnMut(&str) -> Result<Option<String>, String>,
{
    let mut creds = VaultCredentials::default();
    for host in &plan.hosts {
        let host_id = host.id;
        let auth_type = host.auth_type.as_str();
        let password = if auth_type == "password" {
            reader(&format!("host.{host_id}.password"))?.filter(|s| !s.is_empty())
        } else {
            None
        };
        let passphrase = if auth_type == "key" {
            reader(&format!("host.{host_id}.passphrase"))?.filter(|s| !s.is_empty())
        } else {
            None
        };
        let proxy_password = if !host.proxy_username.is_empty() && matches!(host.proxy_type.as_str(), "http" | "socks5") {
            crate::credentials::decode_proxy_password(host, reader(&format!("host.{host_id}.proxy_password"))?).filter(|s| !s.is_empty())
        } else { None };
        if password.is_some() || passphrase.is_some() || proxy_password.is_some() {
            creds.hosts.push(VaultHostCredential {
                host_ref: VaultHostRef::from_host(host),
                password,
                passphrase,
                proxy_password,
            });
        }
    }
    for name in &plan.provider_names {
        if let Some(key) = reader(&format!("llm.{name}.key"))?.filter(|s| !s.trim().is_empty()) {
            creds.provider_api_keys.insert(name.clone(), key);
        }
    }
    for (id, name) in &plan.mcp_servers {
        let secret_key = crate::mcp_client::token_secret_key(id);
        if let Some(tok) = reader(&secret_key)?.filter(|s| !s.trim().is_empty()) {
            creds.mcp_client_tokens.insert(name.clone(), tok);
        }
    }
    for cred in &plan.reusable_creds {
        let pw = reader(&crate::store::credential_password_key(&cred.id))?.filter(|s| !s.is_empty());
        let pp = reader(&crate::store::credential_passphrase_key(&cred.id))?.filter(|s| !s.is_empty());
        if pw.is_some() || pp.is_some() {
            creds.reusable_credentials.insert(cred.id.clone(), (pw, pp));
        }
    }
    Ok(creds)
}

async fn collect_credentials_async(plan: CredentialLookupPlan) -> Result<VaultCredentials, String> {
    tokio::task::spawn_blocking(move || read_credentials_with(&plan, secrets::get))
        .await
        .map_err(|e| e.to_string())?
}

pub(crate) fn apply_pending_credentials_with<G, S>(
    writes: &[PendingCredentialWrite],
    mut getter: G,
    mut setter: S,
) -> Result<usize, String>
where
    G: FnMut(&str) -> Result<Option<String>, String>,
    S: FnMut(&str, &str) -> Result<(), String>,
{
    let mut count = 0usize;
    for item in writes {
        if !item.overwrite_existing && getter(&item.secret_key)?.is_some() {
            continue;
        }
        setter(&item.secret_key, &item.secret_value)?;
        count += 1;
    }
    Ok(count)
}

async fn apply_pending_credentials_async(
    writes: Vec<PendingCredentialWrite>,
) -> Result<usize, String> {
    if writes.is_empty() {
        return Ok(0);
    }
    tokio::task::spawn_blocking(move || {
        apply_pending_credentials_with(&writes, secrets::get, secrets::set)
    })
    .await
    .map_err(|e| e.to_string())?
}

async fn has_webdav_password_async() -> bool {
    tokio::task::spawn_blocking(|| {
        secrets::get(WEBDAV_PASSWORD_SECRET_KEY)
            .ok()
            .flatten()
            .is_some_and(|s| !s.is_empty())
    })
    .await
    .unwrap_or(false)
}

async fn load_webdav_password_async() -> Result<Option<String>, String> {
    tokio::task::spawn_blocking(|| secrets::get(WEBDAV_PASSWORD_SECRET_KEY))
        .await
        .map_err(|e| e.to_string())?
}

async fn build_encrypted_vault_json(
    state: &Mutex<Store>,
    passphrase: &str,
    include_credentials: bool,
) -> Result<(String, String, VaultSyncSummary), String> {
    crypto::validate_passphrase(passphrase)?;
    let (mut snapshot, plan, device_id) = {
        let store = state.lock().map_err(|e| e.to_string())?;
        let device_id = backends::ensure_device_id(&store)?;
        let (snap, plan) = build_snapshot_from_store(&store, &device_id)?;
        (snap, plan, device_id)
    };
    if include_credentials {
        let creds = collect_credentials_async(plan).await?;
        snapshot.credentials = Some(creds);
    }
    let summary = VaultSyncSummary {
        hosts_added: snapshot.hosts.len(),
        hosts_updated: 0,
        tunnels_merged: snapshot.ssh_tunnels.len(),
        runbooks_merged: snapshot.structured_runbooks.len(),
        jobs_merged: snapshot.scheduled_jobs.len(),
        settings_merged: snapshot.settings.len()
            + snapshot.ops_playbooks.len()
            + snapshot.mcp_client_servers.len()
            + snapshot.ssh_host_cas.len(),
        credentials_restored: snapshot.credentials.as_ref().map_or(0, |c| {
            c.hosts.len() + c.provider_api_keys.len() + c.mcp_client_tokens.len()
        }),
        conflicts: Vec::new(),
        message: "已加密生成保险库快照。".into(),
    };
    let plaintext = serde_json::to_vec(&snapshot).map_err(|e| e.to_string())?;
    let pass_owned = passphrase.to_string();
    let dev_owned = device_id.clone();
    let envelope = tokio::task::spawn_blocking(move || {
        crypto::encrypt_envelope(&plaintext, &pass_owned, &dev_owned)
    })
    .await
    .map_err(|e| e.to_string())??;
    let json = serde_json::to_string_pretty(&envelope).map_err(|e| e.to_string())?;
    Ok((json, device_id, summary))
}

async fn decrypt_and_merge_vault(
    state: &Mutex<Store>,
    vault_json: &str,
    passphrase: &str,
    merge_strategy: &str,
) -> Result<(VaultSyncSummary, String), String> {
    let strategy = MergeStrategy::parse(merge_strategy)?;
    let envelope = crypto::parse_envelope_json(vault_json)?;
    let remote_device_id = envelope.device_id.clone();
    let pass_owned = passphrase.to_string();
    let plaintext = tokio::task::spawn_blocking(move || {
        crypto::decrypt_envelope(&envelope, &pass_owned)
    })
    .await
    .map_err(|e| e.to_string())??;
    let snapshot: VaultSnapshot =
        serde_json::from_slice(&plaintext).map_err(|e| format!("保险库内容解析失败：{e}"))?;

    let (mut summary, pending_creds) = {
        let store = state.lock().map_err(|e| e.to_string())?;
        merge_snapshot_into_store(&store, &snapshot, strategy)?
    };
    if strategy != MergeStrategy::Preview {
        let restored = apply_pending_credentials_async(pending_creds).await?;
        summary.credentials_restored = restored;
    }
    Ok((summary, remote_device_id))
}

#[tauri::command]
pub async fn vault_sync_config_get(
    state: State<'_, Mutex<Store>>,
) -> Result<VaultSyncConfig, String> {
    let stored = {
        let store = state.lock().map_err(|e| e.to_string())?;
        backends::load_stored_config(&store)?
    };
    let has_pw = has_webdav_password_async().await;
    Ok(stored.into_public(has_pw))
}

#[tauri::command]
pub async fn vault_sync_config_save(
    state: State<'_, Mutex<Store>>,
    input: VaultSyncConfigInput,
) -> Result<VaultSyncConfig, String> {
    let existing = {
        let store = state.lock().map_err(|e| e.to_string())?;
        backends::load_stored_config(&store)?
    };
    let next = backends::validate_config_input(&input, &existing)?;

    if input.clear_webdav_password {
        tokio::task::spawn_blocking(|| secrets::delete(WEBDAV_PASSWORD_SECRET_KEY))
            .await
            .map_err(|e| e.to_string())??;
    } else if let Some(pw) = input.webdav_password.filter(|s| !s.is_empty()) {
        tokio::task::spawn_blocking(move || secrets::set(WEBDAV_PASSWORD_SECRET_KEY, &pw))
            .await
            .map_err(|e| e.to_string())??;
    }

    {
        let store = state.lock().map_err(|e| e.to_string())?;
        backends::save_stored_config(&store, &next)?;
    }
    let has_pw = has_webdav_password_async().await;
    Ok(next.into_public(has_pw))
}

#[tauri::command]
pub async fn vault_export_encrypted(
    state: State<'_, Mutex<Store>>,
    passphrase: String,
    include_credentials: bool,
) -> Result<Option<String>, String> {
    let (json, _device_id, _summary) =
        build_encrypted_vault_json(&state, &passphrase, include_credentials).await?;
    let Some(file) = rfd::AsyncFileDialog::new()
        .set_file_name(backends::VAULT_FILENAME)
        .add_filter("Conch Encrypted Vault", &["conchvault"])
        .save_file()
        .await
    else {
        return Ok(None);
    };
    let path = file.path().to_path_buf();
    tokio::task::spawn_blocking(move || backends::atomic_write_vault(&path, &json))
        .await
        .map_err(|e| e.to_string())??;
    Ok(Some(file.path().display().to_string()))
}

#[tauri::command]
pub async fn vault_import_encrypted(
    state: State<'_, Mutex<Store>>,
    passphrase: String,
    merge_strategy: String,
) -> Result<VaultSyncSummary, String> {
    let _ = MergeStrategy::parse(&merge_strategy)?;
    crypto::validate_passphrase(&passphrase)?;
    let Some(file) = rfd::AsyncFileDialog::new()
        .add_filter("Conch Encrypted Vault", &["conchvault", "json"])
        .pick_file()
        .await
    else {
        return Ok(VaultSyncSummary {
            message: "已取消选择保险库文件。".into(),
            ..Default::default()
        });
    };
    let path = file.path().to_path_buf();
    let content = tokio::task::spawn_blocking(move || backends::read_vault_file(&path))
        .await
        .map_err(|e| e.to_string())??;
    let (summary, _remote_dev) =
        decrypt_and_merge_vault(&state, &content, &passphrase, &merge_strategy).await?;
    Ok(summary)
}

#[tauri::command]
pub async fn vault_sync_push(
    state: State<'_, Mutex<Store>>,
    passphrase: String,
) -> Result<VaultSyncSummary, String> {
    let mut cfg = {
        let store = state.lock().map_err(|e| e.to_string())?;
        backends::load_stored_config(&store)?
    };
    if cfg.backend == "none" {
        return Err("请先配置同步后端（文件夹、Git 或 WebDAV）。".into());
    }
    let (json, device_id, mut summary) =
        build_encrypted_vault_json(&state, &passphrase, cfg.include_credentials).await?;

    let status_msg = match cfg.backend.as_str() {
        "folder" => {
            let dir = PathBuf::from(&cfg.folder_path);
            let target = tokio::task::spawn_blocking(move || backends::folder_push(&dir, &json))
                .await
                .map_err(|e| e.to_string())??;
            format!("已加密同步至目录：{}", target.display())
        }
        "git" => {
            let repo = PathBuf::from(&cfg.git_repo_path);
            let branch = cfg.git_branch.clone();
            tokio::task::spawn_blocking(move || backends::git_push(&repo, &branch, &json))
                .await
                .map_err(|e| e.to_string())??
        }
        "webdav" => {
            let pw = load_webdav_password_async().await?;
            backends::webdav_push(&cfg.webdav_url, &cfg.webdav_username, pw.as_deref(), &json)
                .await?;
            "已加密推送至 WebDAV 远端保险库。".into()
        }
        other => return Err(format!("不支持的同步后端：{other}")),
    };

    cfg.last_sync_at = Some(now_unix_secs());
    cfg.last_sync_status = Some(status_msg.clone());
    cfg.last_device_id = Some(device_id);
    {
        let store = state.lock().map_err(|e| e.to_string())?;
        backends::save_stored_config(&store, &cfg)?;
    }
    summary.message = status_msg;
    Ok(summary)
}

#[tauri::command]
pub async fn vault_sync_pull(
    state: State<'_, Mutex<Store>>,
    passphrase: String,
    merge_strategy: String,
) -> Result<VaultSyncSummary, String> {
    let strategy = MergeStrategy::parse(&merge_strategy)?;
    crypto::validate_passphrase(&passphrase)?;
    let mut cfg = {
        let store = state.lock().map_err(|e| e.to_string())?;
        backends::load_stored_config(&store)?
    };
    if cfg.backend == "none" {
        return Err("请先配置同步后端（文件夹、Git 或 WebDAV）。".into());
    }
    let vault_json = match cfg.backend.as_str() {
        "folder" => {
            let dir = PathBuf::from(&cfg.folder_path);
            tokio::task::spawn_blocking(move || backends::folder_pull(&dir))
                .await
                .map_err(|e| e.to_string())??
        }
        "git" => {
            let repo = PathBuf::from(&cfg.git_repo_path);
            let branch = cfg.git_branch.clone();
            tokio::task::spawn_blocking(move || backends::git_pull(&repo, &branch))
                .await
                .map_err(|e| e.to_string())??
        }
        "webdav" => {
            let pw = load_webdav_password_async().await?;
            backends::webdav_pull(&cfg.webdav_url, &cfg.webdav_username, pw.as_deref()).await?
        }
        other => return Err(format!("不支持的同步后端：{other}")),
    };

    let (summary, remote_device_id) =
        decrypt_and_merge_vault(&state, &vault_json, &passphrase, &merge_strategy).await?;

    if strategy != MergeStrategy::Preview {
        cfg.last_sync_at = Some(now_unix_secs());
        cfg.last_sync_status = Some(summary.message.clone());
        cfg.last_device_id = Some(remote_device_id);
        let store = state.lock().map_err(|e| e.to_string())?;
        backends::save_stored_config(&store, &cfg)?;
    }
    Ok(summary)
}

#[tauri::command]
pub async fn vault_webdav_test(
    state: State<'_, Mutex<Store>>,
    url: Option<String>,
    username: Option<String>,
    password: Option<String>,
) -> Result<String, String> {
    let cfg = {
        let store = state.lock().map_err(|e| e.to_string())?;
        backends::load_stored_config(&store)?
    };
    let effective_url = url
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(cfg.webdav_url);
    let effective_user = username.unwrap_or(cfg.webdav_username);
    let effective_pw = match password.filter(|s| !s.is_empty()) {
        Some(p) => Some(p),
        None => load_webdav_password_async().await?,
    };
    backends::webdav_test_connection(&effective_url, &effective_user, effective_pw.as_deref()).await
}

#[tauri::command]
pub async fn vault_webdav_list(
    state: State<'_, Mutex<Store>>,
) -> Result<Vec<backends::WebdavRecordSummary>, String> {
    let cfg = {
        let store = state.lock().map_err(|e| e.to_string())?;
        backends::load_stored_config(&store)?
    };
    if cfg.webdav_url.trim().is_empty() {
        return Ok(Vec::new());
    }
    let pw = load_webdav_password_async().await?;
    backends::webdav_list_records(&cfg.webdav_url, &cfg.webdav_username, pw.as_deref()).await
}

#[tauri::command]
pub async fn vault_webdav_pull_record(
    state: State<'_, Mutex<Store>>,
    record_name: String,
    passphrase: String,
    mode: Option<String>,
) -> Result<VaultSyncSummary, String> {
    let mode_str = mode.as_deref().unwrap_or("merge_prefer_remote");
    let strategy = MergeStrategy::parse(mode_str)?;
    crypto::validate_passphrase(&passphrase)?;
    let mut cfg = {
        let store = state.lock().map_err(|e| e.to_string())?;
        backends::load_stored_config(&store)?
    };
    let pw = load_webdav_password_async().await?;
    let target_url = backends::resolve_webdav_record_url(&cfg.webdav_url, &record_name)?;
    let vault_json =
        backends::webdav_pull(target_url.as_str(), &cfg.webdav_username, pw.as_deref()).await?;
    let (summary, remote_device_id) =
        decrypt_and_merge_vault(&state, &vault_json, &passphrase, mode_str).await?;
    if strategy != MergeStrategy::Preview {
        cfg.last_sync_at = Some(now_unix_secs());
        cfg.last_sync_status = Some(summary.message.clone());
        cfg.last_device_id = Some(remote_device_id);
        let store = state.lock().map_err(|e| e.to_string())?;
        backends::save_stored_config(&store, &cfg)?;
    }
    Ok(summary)
}

#[tauri::command]
pub async fn vault_webdav_delete_record(
    state: State<'_, Mutex<Store>>,
    record_name: String,
) -> Result<(), String> {
    let cfg = {
        let store = state.lock().map_err(|e| e.to_string())?;
        backends::load_stored_config(&store)?
    };
    let pw = load_webdav_password_async().await?;
    backends::webdav_delete_record(
        &cfg.webdav_url,
        &record_name,
        &cfg.webdav_username,
        pw.as_deref(),
    )
    .await
}
