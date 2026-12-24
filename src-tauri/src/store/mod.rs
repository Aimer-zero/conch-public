mod agent;
pub mod infra_entities;
mod migrations;
mod reader;
mod scheduler;
pub mod shell_entities;
pub mod usage;
pub use infra_entities::*;
pub use migrations::CURRENT_SCHEMA_VERSION;
pub use reader::StoreReader;
pub use scheduler::*;
pub use shell_entities::*;
pub use usage::*;

use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Host {
    pub id: i64,
    pub alias: String,
    pub host: String,
    pub port: u16,
    pub username: String,
    pub auth_type: String,
    pub group_name: String,
    pub key_path: Option<String>,
    pub sort_order: i64,
    pub jump_host_id: Option<i64>,
    // M4-1：连接可靠性选项（keepalive/超时），默认值与列 DEFAULT 一致
    pub keepalive_enabled: bool,
    pub keepalive_interval_secs: i64,
    pub keepalive_max: i64,
    pub connect_timeout_secs: i64,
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
    // v8: per-host shell fields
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
    pub jump_host_ids: String,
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

impl Default for Host {
    fn default() -> Self {
        Self {
            id: 0,
            alias: String::new(),
            host: String::new(),
            port: 22,
            username: String::new(),
            auth_type: "password".into(),
            group_name: String::new(),
            key_path: None,
            sort_order: 0,
            jump_host_id: None,
            keepalive_enabled: true,
            keepalive_interval_secs: 30,
            keepalive_max: 3,
            connect_timeout_secs: 15,
            auth_timeout_secs: 30,
            env: String::new(),
            forward_agent: false,
            proxy_type: String::new(),
            proxy_host: String::new(),
            proxy_port: 0,
            proxy_command: String::new(),
            proxy_username: String::new(),
            auto_record: false,
            legacy_crypto: false,
            mosh_mode: default_mosh_mode(),
            bastion_single_pty: false,
            certificate_path: None,
            forward_x11: default_forward_x11(),
            file_transfer_mode: default_file_transfer_mode(),
            encoding: default_encoding(),
            backspace_sequence: default_backspace_sequence(),
            disable_monitoring: false,
            local_cmd_pre_connect: String::new(),
            local_cmd_post_connect: String::new(),
            local_cmd_pre_disconnect: String::new(),
            session_log_mode: default_session_log_mode(),
            session_log_dir: String::new(),
            session_log_auto_filename: true,
            jump_host_ids: String::new(),
            credential_id: String::new(),
            protocol: default_host_protocol(),
            telnet_line_ending: default_telnet_line_ending(),
            serial_config: String::new(),
            rdp_options: String::new(),
            vnc_options: String::new(),
            expect_rules: String::new(),
        }
    }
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

fn default_mosh_mode() -> String {
    "off".into()
}

fn default_forward_x11() -> String {
    "off".into()
}

fn default_file_transfer_mode() -> String {
    "auto".into()
}

/// Normalize a persisted or user-supplied `file_transfer_mode` (`"auto" | "sftp" | "scp"`).
pub fn normalize_file_transfer_mode(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "sftp" => "sftp".into(),
        "scp" => "scp".into(),
        _ => "auto".into(),
    }
}

/// Validate a strict `file_transfer_mode` value (`"" | "auto" | "sftp" | "scp"`).
pub fn validate_file_transfer_mode(raw: &str) -> Result<&'static str, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "" | "auto" => Ok("auto"),
        "sftp" => Ok("sftp"),
        "scp" => Ok("scp"),
        other => Err(format!(
            "无效的文件传输模式：{other}（仅支持 auto / sftp / scp）"
        )),
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SshHostCa {
    pub id: String,
    pub name: String,
    pub patterns: String,
    pub public_key: String,
    pub fingerprint: String,
    pub revoked: bool,
    pub created_at: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SshHostCaInput {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub name: String,
    pub patterns: String,
    pub public_key: String,
    #[serde(default)]
    pub revoked: bool,
}

/// Normalize and validate a proxy type (`"" | "none" | "http" | "socks5" | "command"`).
pub fn normalize_proxy_type(raw: &str) -> Result<&'static str, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "" => Ok(""),
        "none" => Ok("none"),
        "http" => Ok("http"),
        "socks5" => Ok("socks5"),
        "command" => Ok("command"),
        other => Err(format!(
            "无效的代理类型：{other}（仅支持 none / http / socks5 / command 或留空）"
        )),
    }
}

/// Normalize and validate an environment tag (`"" | "dev" | "staging" | "prod"`).
pub fn normalize_env_tag(raw: &str) -> Result<&'static str, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "" => Ok(""),
        "dev" => Ok("dev"),
        "staging" => Ok("staging"),
        "prod" => Ok("prod"),
        other => Err(format!(
            "无效的环境标签：{other}（仅支持 dev / staging / prod 或留空）"
        )),
    }
}

#[derive(Serialize)]
#[serde(rename_all="camelCase")]
pub struct RecentTask { pub session_id:i64,pub kind:String,pub host_id:i64,pub title:String,pub goal:String,pub status:String,pub updated_at:String,pub target:Option<String> }

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentSessionSummary {
    pub id: i64,
    pub title: String,
    pub preview: String,
    pub model: String,
    pub message_count: i64,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentSessionHit {
    pub id: i64,
    pub scope: String,
    pub host_id: i64,
    pub title: String,
    pub preview: String,
    pub matched_snippet: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AuditLogRow {
    pub id: i64,
    pub session_id: i64,
    pub command: String,
    pub level: String,
    pub reason: String,
    pub action: String,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpsPlaybookRow {
    pub id: String,
    pub title: String,
    pub category: String,
    pub description: String,
    pub prompt: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpsPlaybookInput {
    #[serde(default)]
    pub id: Option<String>,
    pub title: String,
    #[serde(default)]
    pub category: String,
    #[serde(default)]
    pub description: String,
    pub prompt: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SshTunnelConfigRow {
    pub id: String,
    pub host_id: i64,
    pub label: String,
    pub mode: String,
    pub local_port: u16,
    pub remote_host: String,
    pub remote_port: u16,
    pub auto_start: bool,
    pub created_at: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SshTunnelConfigInput {
    #[serde(default)]
    pub id: Option<String>,
    pub host_id: i64,
    pub label: String,
    #[serde(default)]
    pub mode: String,
    pub local_port: u16,
    #[serde(default)]
    pub remote_host: String,
    #[serde(default)]
    pub remote_port: u16,
    #[serde(default)]
    pub auto_start: bool,
}

#[derive(Clone, Deserialize)]
pub struct HostInput {
    pub id: Option<i64>,
    pub alias: String,
    pub host: String,
    pub port: u16,
    pub username: String,
    pub auth_type: String,
    pub group_name: String,
    // 旧前端 payload 可能没有该字段，缺省为 None
    #[serde(default)]
    pub key_path: Option<String>,
    #[serde(default)]
    pub jump_host_id: Option<i64>,
    pub password: Option<String>,
    // 密钥口令：与 password 同模式——只写 keyring（host.<id>.passphrase），不落 hosts 表，
    // 旧 payload 缺省 None
    #[serde(default)]
    pub passphrase: Option<String>,
    // M4-1：连接可靠性选项；旧前端 payload / 旧测试缺省走 serde 默认（同 key_path 模式）
    #[serde(default = "default_true")]
    pub keepalive_enabled: bool,
    #[serde(default = "default_keepalive_interval_secs")]
    pub keepalive_interval_secs: i64,
    #[serde(default = "default_keepalive_max")]
    pub keepalive_max: i64,
    #[serde(default = "default_connect_timeout_secs")]
    pub connect_timeout_secs: i64,
    #[serde(default = "default_auth_timeout_secs")]
    pub auth_timeout_secs: i64,
    #[serde(default)]
    pub env: Option<String>,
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
    pub proxy_password: Option<String>,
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
    // v8: per-host shell fields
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
    pub jump_host_ids: String,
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

impl Default for HostInput {
    fn default() -> Self {
        Self {
            id: None,
            alias: String::new(),
            host: String::new(),
            port: 22,
            username: String::new(),
            auth_type: "password".into(),
            group_name: String::new(),
            key_path: None,
            jump_host_id: None,
            password: None,
            passphrase: None,
            keepalive_enabled: true,
            keepalive_interval_secs: 30,
            keepalive_max: 3,
            connect_timeout_secs: 15,
            auth_timeout_secs: 30,
            env: None,
            forward_agent: false,
            proxy_type: String::new(),
            proxy_host: String::new(),
            proxy_port: 0,
            proxy_command: String::new(),
            proxy_username: String::new(),
            proxy_password: None,
            auto_record: false,
            legacy_crypto: false,
            mosh_mode: default_mosh_mode(),
            bastion_single_pty: false,
            certificate_path: None,
            forward_x11: default_forward_x11(),
            file_transfer_mode: default_file_transfer_mode(),
            encoding: default_encoding(),
            backspace_sequence: default_backspace_sequence(),
            disable_monitoring: false,
            local_cmd_pre_connect: String::new(),
            local_cmd_post_connect: String::new(),
            local_cmd_pre_disconnect: String::new(),
            session_log_mode: default_session_log_mode(),
            session_log_dir: String::new(),
            session_log_auto_filename: true,
            jump_host_ids: String::new(),
            credential_id: String::new(),
            protocol: default_host_protocol(),
            telnet_line_ending: default_telnet_line_ending(),
            serial_config: String::new(),
            rdp_options: String::new(),
            vnc_options: String::new(),
            expect_rules: String::new(),
        }
    }
}

impl std::fmt::Debug for HostInput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HostInput")
            .field("id", &self.id).field("host", &self.host).field("auth_type", &self.auth_type)
            .field("credentials", &"[redacted]").finish_non_exhaustive()
    }
}

fn default_true() -> bool {
    true
}
fn default_keepalive_interval_secs() -> i64 {
    30
}
fn default_keepalive_max() -> i64 {
    3
}
fn default_connect_timeout_secs() -> i64 {
    15
}
fn default_auth_timeout_secs() -> i64 {
    30
}

pub struct Store {
    // pub：集成测试需要直接访问 conn 做表级断言（见 store_test.rs audit_append_only）
    pub conn: Connection,
}

impl Store {
    pub fn open(path: &std::path::Path) -> Result<Self, String> {
        let conn = Connection::open(path).map_err(|e| e.to_string())?;
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA busy_timeout = 5000;
             PRAGMA foreign_keys = ON;
             PRAGMA cache_size = -8000;
             PRAGMA temp_store = MEMORY;
             PRAGMA mmap_size = 67108864;
             PRAGMA wal_autocheckpoint = 500;",
        )
        .map_err(|e| e.to_string())?;
        #[cfg(unix)]
        if path != std::path::Path::new(":memory:") {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).map_err(|e| e.to_string())?;
        }
        let s = Store { conn };
        s.migrate()?;
        Ok(s)
    }

    pub fn open_reader(
        path: &std::path::Path,
        pool_size: usize,
    ) -> crate::error::AppResult<StoreReader> {
        StoreReader::open(path, pool_size)
    }

    pub fn schema_version(&self) -> Result<u32, String> {
        migrations::schema_version(&self.conn).map_err(Into::into)
    }

    fn migrate(&self) -> Result<(), String> {
        migrations::run_migrations(self).map_err(Into::into)
    }

    const HOST_SELECT_COLS: &'static str = "id,alias,host,port,username,auth_type,group_name,key_path,sort_order,keepalive_enabled,keepalive_interval_secs,keepalive_max,connect_timeout_secs,auth_timeout_secs,jump_host_id,env,forward_agent,proxy_type,proxy_host,proxy_port,proxy_command,auto_record,legacy_crypto,mosh_mode,bastion_single_pty,certificate_path,forward_x11,file_transfer_mode,proxy_username,encoding,backspace_sequence,disable_monitoring,local_cmd_pre_connect,local_cmd_post_connect,local_cmd_pre_disconnect,session_log_mode,session_log_dir,session_log_auto_filename,jump_host_ids,credential_id,protocol,telnet_line_ending,serial_config,rdp_options,vnc_options,expect_rules";

    fn row_to_host(r: &rusqlite::Row) -> rusqlite::Result<Host> {
        let key_path: String = r.get(7)?;
        let cert_path: String = r.get(25)?;
        Ok(Host {
            id: r.get(0)?,
            alias: r.get(1)?,
            host: r.get(2)?,
            port: r.get::<_, i64>(3)? as u16,
            username: r.get(4)?,
            auth_type: r.get(5)?,
            group_name: r.get(6)?,
            key_path: if key_path.is_empty() {
                None
            } else {
                Some(key_path)
            },
            sort_order: r.get(8)?,
            keepalive_enabled: r.get(9)?,
            keepalive_interval_secs: r.get(10)?,
            keepalive_max: r.get(11)?,
            connect_timeout_secs: r.get(12)?,
            auth_timeout_secs: r.get(13)?,
            jump_host_id: r.get(14)?,
            env: r.get(15)?,
            forward_agent: r.get::<_, i64>(16)? != 0,
            proxy_type: r.get(17)?,
            proxy_host: r.get(18)?,
            proxy_port: r.get::<_, i64>(19)?.clamp(0, 65535) as u16,
            proxy_command: r.get(20)?,
            proxy_username: r.get(28)?,
            auto_record: r.get::<_, i64>(21)? != 0,
            legacy_crypto: r.get::<_, i64>(22)? != 0,
            mosh_mode: crate::mosh::normalize_mosh_mode(&r.get::<_, String>(23)?),
            bastion_single_pty: r.get::<_, i64>(24)? != 0,
            certificate_path: if cert_path.is_empty() {
                None
            } else {
                Some(cert_path)
            },
            forward_x11: crate::x11::normalize_x11_mode(&r.get::<_, String>(26)?),
            file_transfer_mode: normalize_file_transfer_mode(&r.get::<_, String>(27)?),
            encoding: normalize_encoding(&r.get::<_, String>(29)?),
            backspace_sequence: normalize_backspace_sequence(&r.get::<_, String>(30)?),
            disable_monitoring: r.get::<_, i64>(31)? != 0,
            local_cmd_pre_connect: r.get(32)?,
            local_cmd_post_connect: r.get(33)?,
            local_cmd_pre_disconnect: r.get(34)?,
            session_log_mode: normalize_session_log_mode(&r.get::<_, String>(35)?),
            session_log_dir: r.get(36)?,
            session_log_auto_filename: r.get::<_, i64>(37)? != 0,
            jump_host_ids: r.get(38)?,
            credential_id: r.get(39)?,
            protocol: normalize_host_protocol(&r.get::<_, String>(40)?),
            telnet_line_ending: normalize_telnet_line_ending(&r.get::<_, String>(41)?),
            serial_config: r.get(42)?,
            rdp_options: r.get(43)?,
            vnc_options: r.get(44)?,
            expect_rules: r.get(45)?,
        })
    }

    pub fn host_list(&self) -> Result<Vec<Host>, String> {
        let sql = format!("SELECT {} FROM hosts ORDER BY sort_order,id", Self::HOST_SELECT_COLS);
        let mut st = self.conn.prepare(&sql).map_err(|e| e.to_string())?;
        let rows = st
            .query_map([], Self::row_to_host)
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())
    }

    pub fn host_save(&self, input: HostInput) -> Result<Host, String> {
        let mut seen = std::collections::HashSet::new();
        if let Some(id) = input.id {
            seen.insert(id);
        }
        let mut next = input.jump_host_id;
        while let Some(id) = next {
            if !seen.insert(id) || seen.len() > 8 {
                return Err("跳板配置存在循环或超过 8 层".into());
            }
            next = self.host_by_id(id)?.jump_host_id;
        }
        let jump_ids_vec = parse_jump_host_ids(&input.jump_host_ids);
        if jump_ids_vec.len() > 8 {
            return Err("跳板配置超过 8 层限制".into());
        }
        for &jid in &jump_ids_vec {
            if input.id == Some(jid) {
                return Err("跳板配置不能引用主机自身".into());
            }
            let _ = self.host_by_id(jid)?;
        }
        let jump_host_ids = format_jump_host_ids(&jump_ids_vec);
        let key_path = input.key_path.unwrap_or_default();
        let certificate_path = input.certificate_path.unwrap_or_default().trim().to_string();
        let normalized_env = input
            .env
            .as_deref()
            .map(normalize_env_tag)
            .transpose()?;
        let proxy_type = normalize_proxy_type(&input.proxy_type)?;
        let proxy_host = input.proxy_host.trim().to_string();
        let proxy_port = input.proxy_port as i64;
        let proxy_command = input.proxy_command.trim().to_string();
        let proxy_username = input.proxy_username.clone();
        let forward_agent = if input.forward_agent { 1i64 } else { 0i64 };
        let auto_record = if input.auto_record { 1i64 } else { 0i64 };
        let legacy_crypto = if input.legacy_crypto { 1i64 } else { 0i64 };
        let mosh_mode = crate::mosh::normalize_mosh_mode(&input.mosh_mode);
        let bastion_single_pty = if input.bastion_single_pty { 1i64 } else { 0i64 };
        let forward_x11 = crate::x11::normalize_x11_mode(&input.forward_x11);
        let file_transfer_mode = normalize_file_transfer_mode(&input.file_transfer_mode);
        let encoding = normalize_encoding(&input.encoding);
        let backspace_sequence = normalize_backspace_sequence(&input.backspace_sequence);
        let disable_monitoring = i64::from(input.disable_monitoring);
        let local_cmd_pre_connect = input.local_cmd_pre_connect.trim().to_string();
        let local_cmd_post_connect = input.local_cmd_post_connect.trim().to_string();
        let local_cmd_pre_disconnect = input.local_cmd_pre_disconnect.trim().to_string();
        let session_log_mode = normalize_session_log_mode(&input.session_log_mode);
        let session_log_dir = input.session_log_dir.trim().to_string();
        let session_log_auto_filename = i64::from(input.session_log_auto_filename);
        let credential_id = input.credential_id.trim().to_string();
        let protocol = normalize_host_protocol(&input.protocol);
        let telnet_line_ending = normalize_telnet_line_ending(&input.telnet_line_ending);
        let serial_config = input.serial_config.trim().to_string();
        let rdp_options = input.rdp_options.trim().to_string();
        let vnc_options = input.vnc_options.trim().to_string();
        let expect_rules = input.expect_rules.trim().to_string();

        match input.id {
            Some(id) => {
                if let Some(env) = normalized_env {
                    self.conn
                        .execute(
                            "UPDATE hosts SET alias=?1,host=?2,port=?3,username=?4,auth_type=?5,group_name=?6,key_path=?7,keepalive_enabled=?8,keepalive_interval_secs=?9,keepalive_max=?10,connect_timeout_secs=?11,auth_timeout_secs=?12,jump_host_id=?14,env=?15,forward_agent=?16,proxy_type=?17,proxy_host=?18,proxy_port=?19,proxy_command=?20,auto_record=?21,legacy_crypto=?22,mosh_mode=?23,bastion_single_pty=?24,certificate_path=?25,forward_x11=?26,file_transfer_mode=?27,proxy_username=?28,encoding=?29,backspace_sequence=?30,disable_monitoring=?31,local_cmd_pre_connect=?32,local_cmd_post_connect=?33,local_cmd_pre_disconnect=?34,session_log_mode=?35,session_log_dir=?36,session_log_auto_filename=?37,jump_host_ids=?38,credential_id=?39,protocol=?40,telnet_line_ending=?41,serial_config=?42,rdp_options=?43,vnc_options=?44,expect_rules=?45 WHERE id=?13",
                            params![input.alias, input.host, input.port, input.username, input.auth_type, input.group_name, key_path, input.keepalive_enabled, input.keepalive_interval_secs, input.keepalive_max, input.connect_timeout_secs, input.auth_timeout_secs, id, input.jump_host_id, env, forward_agent, proxy_type, proxy_host, proxy_port, proxy_command, auto_record, legacy_crypto, mosh_mode, bastion_single_pty, certificate_path, forward_x11, file_transfer_mode, proxy_username, encoding, backspace_sequence, disable_monitoring, local_cmd_pre_connect, local_cmd_post_connect, local_cmd_pre_disconnect, session_log_mode, session_log_dir, session_log_auto_filename, jump_host_ids, credential_id, protocol, telnet_line_ending, serial_config, rdp_options, vnc_options, expect_rules],
                        )
                        .map_err(|e| e.to_string())?;
                } else {
                    self.conn
                        .execute(
                            "UPDATE hosts SET alias=?1,host=?2,port=?3,username=?4,auth_type=?5,group_name=?6,key_path=?7,keepalive_enabled=?8,keepalive_interval_secs=?9,keepalive_max=?10,connect_timeout_secs=?11,auth_timeout_secs=?12,jump_host_id=?14,forward_agent=?15,proxy_type=?16,proxy_host=?17,proxy_port=?18,proxy_command=?19,auto_record=?20,legacy_crypto=?21,mosh_mode=?22,bastion_single_pty=?23,certificate_path=?24,forward_x11=?25,file_transfer_mode=?26,proxy_username=?27,encoding=?28,backspace_sequence=?29,disable_monitoring=?30,local_cmd_pre_connect=?31,local_cmd_post_connect=?32,local_cmd_pre_disconnect=?33,session_log_mode=?34,session_log_dir=?35,session_log_auto_filename=?36,jump_host_ids=?37,credential_id=?38,protocol=?39,telnet_line_ending=?40,serial_config=?41,rdp_options=?42,vnc_options=?43,expect_rules=?44 WHERE id=?13",
                            params![input.alias, input.host, input.port, input.username, input.auth_type, input.group_name, key_path, input.keepalive_enabled, input.keepalive_interval_secs, input.keepalive_max, input.connect_timeout_secs, input.auth_timeout_secs, id, input.jump_host_id, forward_agent, proxy_type, proxy_host, proxy_port, proxy_command, auto_record, legacy_crypto, mosh_mode, bastion_single_pty, certificate_path, forward_x11, file_transfer_mode, proxy_username, encoding, backspace_sequence, disable_monitoring, local_cmd_pre_connect, local_cmd_post_connect, local_cmd_pre_disconnect, session_log_mode, session_log_dir, session_log_auto_filename, jump_host_ids, credential_id, protocol, telnet_line_ending, serial_config, rdp_options, vnc_options, expect_rules],
                        )
                        .map_err(|e| e.to_string())?;
                }
            }
            None => {
                let env = normalized_env.unwrap_or("");
                self.conn
                    .execute(
                        "INSERT INTO hosts(alias,host,port,username,auth_type,group_name,key_path,keepalive_enabled,keepalive_interval_secs,keepalive_max,connect_timeout_secs,auth_timeout_secs,jump_host_id,env,forward_agent,proxy_type,proxy_host,proxy_port,proxy_command,auto_record,legacy_crypto,mosh_mode,bastion_single_pty,certificate_path,forward_x11,file_transfer_mode,proxy_username,encoding,backspace_sequence,disable_monitoring,local_cmd_pre_connect,local_cmd_post_connect,local_cmd_pre_disconnect,session_log_mode,session_log_dir,session_log_auto_filename,jump_host_ids,credential_id,protocol,telnet_line_ending,serial_config,rdp_options,vnc_options,expect_rules) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,?21,?22,?23,?24,?25,?26,?27,?28,?29,?30,?31,?32,?33,?34,?35,?36,?37,?38,?39,?40,?41,?42,?43,?44)",
                        params![input.alias, input.host, input.port, input.username, input.auth_type, input.group_name, key_path, input.keepalive_enabled, input.keepalive_interval_secs, input.keepalive_max, input.connect_timeout_secs, input.auth_timeout_secs, input.jump_host_id, env, forward_agent, proxy_type, proxy_host, proxy_port, proxy_command, auto_record, legacy_crypto, mosh_mode, bastion_single_pty, certificate_path, forward_x11, file_transfer_mode, proxy_username, encoding, backspace_sequence, disable_monitoring, local_cmd_pre_connect, local_cmd_post_connect, local_cmd_pre_disconnect, session_log_mode, session_log_dir, session_log_auto_filename, jump_host_ids, credential_id, protocol, telnet_line_ending, serial_config, rdp_options, vnc_options, expect_rules],
                    )
                    .map_err(|e| e.to_string())?;
            }
        }
        let id = input.id.unwrap_or_else(|| self.conn.last_insert_rowid());
        self.host_by_id(id)
    }

    pub fn host_by_id(&self, id: i64) -> Result<Host, String> {
        let sql = format!("SELECT {} FROM hosts WHERE id=?1", Self::HOST_SELECT_COLS);
        self.conn
            .query_row(&sql, [id], Self::row_to_host)
            .map_err(|e| if matches!(e, rusqlite::Error::QueryReturnedNoRows) {
                format!("host not found: {id}")
            } else {
                e.to_string()
            })
    }

    pub fn host_set_env(&self, id: i64, env: &str) -> Result<(), String> {
        let normalized = normalize_env_tag(env)?;
        let changed = self
            .conn
            .execute("UPDATE hosts SET env=?1 WHERE id=?2", params![normalized, id])
            .map_err(|e| e.to_string())?;
        if changed == 0 {
            return Err(format!("host not found: {id}"));
        }
        Ok(())
    }

    pub fn host_can_delete(&self, id: i64) -> Result<(), String> {
        let used: bool = self
            .conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM hosts WHERE jump_host_id=?1)",
                [id],
                |r| r.get(0),
            )
            .map_err(|e| e.to_string())?;
        if used {
            return Err("其他主机正在使用此跳板，请先修改它们的跳板配置".into());
        }
        let mut st = self
            .conn
            .prepare("SELECT jump_host_ids FROM hosts WHERE jump_host_ids != ''")
            .map_err(|e| e.to_string())?;
        let lists: Vec<String> = st
            .query_map([], |r| r.get(0))
            .map_err(|e| e.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        if lists.iter().any(|raw| parse_jump_host_ids(raw).contains(&id)) {
            return Err("其他主机正在多跳链路中使用此跳板，请先修改它们的跳板配置".into());
        }
        Ok(())
    }

    pub fn host_delete(&self, id: i64) -> Result<(), String> {
        self.host_can_delete(id)?;
        let tx = self.conn.unchecked_transaction().map_err(|e| e.to_string())?;
        tx.execute("DELETE FROM hosts WHERE id=?1", [id])
            .map_err(|e| e.to_string())?;
        tx.execute("DELETE FROM ssh_tunnels WHERE host_id=?1", [id])
            .map_err(|e| e.to_string())?;
        let target_str = id.to_string();
        let jobs: Vec<(String, String, String)> = {
            let mut stmt = tx
                .prepare("SELECT id, target_ids_json, action_payload_json FROM scheduled_jobs WHERE target_kind = 'ssh_hosts'")
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map([], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                    ))
                })
                .map_err(|e| e.to_string())?;
            rows.collect::<Result<Vec<_>, _>>()
                .map_err(|e| e.to_string())?
        };
        for (job_id, raw_targets, raw_payload) in jobs {
            let Ok(mut ids) = serde_json::from_str::<Vec<String>>(&raw_targets) else {
                continue;
            };
            let had_explicit = !ids.is_empty() && !ids.iter().any(|t| t == "*");
            let before_len = ids.len();
            ids.retain(|t| t.trim() != target_str);
            if ids.len() == before_len {
                continue;
            }
            let updated_json = serde_json::to_string(&ids).map_err(|e| e.to_string())?;
            if had_explicit && ids.is_empty() {
                let mut payload = serde_json::from_str::<serde_json::Value>(&raw_payload)
                    .unwrap_or_else(|_| serde_json::json!({}));
                if let Some(obj) = payload.as_object_mut() {
                    obj.insert("targetScopeMode".into(), serde_json::json!("missing"));
                    obj.insert("targetScopeInvalidated".into(), serde_json::json!(true));
                    obj.insert("missingTargetIds".into(), serde_json::json!([target_str]));
                }
                let payload_json = serde_json::to_string(&payload).map_err(|e| e.to_string())?;
                tx.execute(
                    "UPDATE scheduled_jobs SET target_ids_json=?2, action_payload_json=?3, enabled=0, next_run_at=NULL, updated_at=datetime('now') WHERE id=?1",
                    params![job_id, updated_json, payload_json],
                )
                .map_err(|e| e.to_string())?;
            } else {
                tx.execute(
                    "UPDATE scheduled_jobs SET target_ids_json=?2, updated_at=datetime('now') WHERE id=?1",
                    params![job_id, updated_json],
                )
                .map_err(|e| e.to_string())?;
            }
        }
        tx.commit().map_err(|e| e.to_string())?;
        Ok(())
    }

    /// TOFU：读取已知主机指纹（无记录返回 None）。
    pub fn known_host_get(&self, host: &str, port: u16) -> Result<Option<String>, String> {
        self.conn
            .query_row(
                "SELECT fingerprint FROM known_hosts WHERE host=?1 AND port=?2",
                params![host, port],
                |r| r.get(0),
            )
            .map(Some)
            .or_else(|e| match e {
                rusqlite::Error::QueryReturnedNoRows => Ok(None),
                other => Err(other.to_string()),
            })
    }

    /// TOFU：记录/覆盖主机指纹（INSERT OR REPLACE，按 (host, port) 主键）。
    pub fn known_host_put(&self, host: &str, port: u16, fingerprint: &str) -> Result<(), String> {
        self.conn
            .execute(
                "INSERT OR REPLACE INTO known_hosts(host, port, fingerprint) VALUES(?1, ?2, ?3)",
                params![host, port, fingerprint],
            )
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// List configured SSH Host CA / revocation entries (`ssh_host_cas`).
    pub fn host_ca_list(&self) -> Result<Vec<SshHostCa>, String> {
        let mut st = self
            .conn
            .prepare(
                "SELECT id,name,patterns,public_key,fingerprint,revoked,created_at
                 FROM ssh_host_cas ORDER BY created_at DESC, id ASC",
            )
            .map_err(|e| e.to_string())?;
        let rows = st
            .query_map([], |r| {
                Ok(SshHostCa {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    patterns: r.get(2)?,
                    public_key: r.get(3)?,
                    fingerprint: r.get(4)?,
                    revoked: r.get::<_, i64>(5)? != 0,
                    created_at: r.get(6)?,
                })
            })
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())
    }

    /// Insert or update an SSH Host CA / revocation trust entry.
    pub fn host_ca_upsert(&self, input: &SshHostCaInput) -> Result<SshHostCa, String> {
        let name = input.name.trim().to_string();
        if name.len() > 256 || name.chars().any(char::is_control) {
            return Err("CA 名称过长或包含非法控制字符".into());
        }
        let patterns = input.patterns.trim().to_string();
        if patterns.is_empty() || patterns.len() > 1024 || patterns.chars().any(char::is_control) {
            return Err("主机匹配模式不能为空且不能包含控制字符（如 *.prod.internal）".into());
        }
        let raw_key = input.public_key.trim();
        if raw_key.is_empty() || raw_key.len() > 16384 || raw_key.contains(['\n', '\r', '\0']) {
            return Err("CA 公钥必须为单行 OpenSSH 公钥".into());
        }
        let parsed = russh::keys::ssh_key::PublicKey::from_openssh(raw_key)
            .map_err(|e| format!("无效的 OpenSSH 公钥格式：{e}"))?;
        let canonical_key = parsed
            .to_openssh()
            .map_err(|e| format!("序列化 CA 公钥失败：{e}"))?;
        let fingerprint = parsed
            .fingerprint(russh::keys::ssh_key::HashAlg::Sha256)
            .to_string();

        let id = match input.id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(existing_id) => {
                if existing_id.len() > 128 || existing_id.chars().any(char::is_control) {
                    return Err("无效的 CA 记录 ID".into());
                }
                existing_id.to_string()
            }
            None => {
                let mut rnd = [0u8; 8];
                getrandom::fill(&mut rnd).map_err(|e| e.to_string())?;
                let hex: String = rnd.iter().map(|b| format!("{b:02x}")).collect();
                format!("ca-{hex}")
            }
        };
        let revoked_int = i64::from(input.revoked);
        self.conn
            .execute(
                "INSERT INTO ssh_host_cas(id,name,patterns,public_key,fingerprint,revoked)
                 VALUES(?1,?2,?3,?4,?5,?6)
                 ON CONFLICT(id) DO UPDATE SET
                   name=excluded.name,
                   patterns=excluded.patterns,
                   public_key=excluded.public_key,
                   fingerprint=excluded.fingerprint,
                   revoked=excluded.revoked",
                params![id, name, patterns, canonical_key, fingerprint, revoked_int],
            )
            .map_err(|e| e.to_string())?;
        self.conn
            .query_row(
                "SELECT id,name,patterns,public_key,fingerprint,revoked,created_at
                 FROM ssh_host_cas WHERE id=?1",
                [&id],
                |r| {
                    Ok(SshHostCa {
                        id: r.get(0)?,
                        name: r.get(1)?,
                        patterns: r.get(2)?,
                        public_key: r.get(3)?,
                        fingerprint: r.get(4)?,
                        revoked: r.get::<_, i64>(5)? != 0,
                        created_at: r.get(6)?,
                    })
                },
            )
            .map_err(|e| e.to_string())
    }

    /// Delete an SSH Host CA / revocation trust entry by ID.
    pub fn host_ca_delete(&self, id: &str) -> Result<bool, String> {
        let changed = self
            .conn
            .execute("DELETE FROM ssh_host_cas WHERE id=?1", [id])
            .map_err(|e| e.to_string())?;
        Ok(changed > 0)
    }

    /// 读设置项（settings 表已存在；无记录返回 None）。
    pub fn setting_get(&self, key: &str) -> Result<Option<String>, String> {
        self.conn
            .query_row("SELECT value FROM settings WHERE key=?1", [key], |r| {
                r.get(0)
            })
            .map(Some)
            .or_else(|e| match e {
                rusqlite::Error::QueryReturnedNoRows => Ok(None),
                _ => Err(e.to_string()),
            })
    }

    /// 写设置项（UPSERT：同 key 覆盖）。
    pub fn setting_set(&self, key: &str, value: &str) -> Result<(), String> {
        self.conn.execute("INSERT INTO settings(key, value) VALUES(?1, ?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value", [key, value])
            .map(|_| ()).map_err(|e| e.to_string())
    }

    pub fn setting_compare_set(&self, key: &str, expected: Option<&str>, value: &str) -> Result<(), String> {
        let tx = self.conn.unchecked_transaction().map_err(|e| e.to_string())?;
        if self.setting_get(key)?.as_deref() != expected {
            return Err("资料已被其他操作修改，请重新打开后合并；本次未覆盖。".into());
        }
        self.setting_set(key, value)?;
        tx.commit().map_err(|e| e.to_string())
    }
}
