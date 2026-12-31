//! Built-in Remote Assist diagnostic tools for `conch-probe`.
//!
//! Security & performance invariants:
//! - Every text tool output is scrubbed with `conch_assist_proto::redact_text` BEFORE encryption.
//! - Text output size is strictly capped at 64 KiB (`MAX_TOOL_OUTPUT_BYTES`).
//! - External commands are capped at 15s (`DEFAULT_TOOL_TIMEOUT`) and invoked without a shell
//!   wherever possible.
//! - `probe_read_log` uses pure-Rust backwards chunk seeking (64 KiB chunks) for sub-ms `tail`
//!   on multi-GB files and streaming `BufReader` scan for `grep`.
//! - `probe_host_metrics` returns structured JSON (`cpu_pct`, `load_*`, `mem_*`, `uptime_secs`, `disks`).
//! - `probe_net_check` performs concurrent pure-Rust TCP/HTTP/HTTPS reachability checks with
//!   cloud-metadata SSRF protection.
//! - `probe_cluster_ssh_ro` is strictly opt-in (`--ssh-targets`), allowlist-enforced, and
//!   bounded by a concurrency `Semaphore(8)`.

mod host;
mod service_report;
use host::*;
mod database;
mod logs;
use database::*;
mod docker;
mod kubernetes;
mod network;
mod services;
use services::*;
mod ssh;
pub use ssh::validate_cluster_request;
use ssh::*;
mod command;
use command::*;
mod specs;
use specs::*;

pub use database::{exec_redis_readonly, validate_redis_readonly_tokens};
pub use docker::redact_docker_inspect_json;
pub use host::current_hostname;
pub use kubernetes::{compact_kube_list_json, validate_kube_args_no_secrets};
pub use logs::{grep_file_streaming, tail_file_backwards};
pub use network::is_forbidden_metadata_ip;


use conch_assist_proto::{
    redact_text, validate_and_normalize_readonly_sql, DbAliasInfo, ProbeMode, ToolSpec,
    DEFAULT_SQL_MAX_ROWS,
};
use futures_util::future::join_all;
use regex::RegexBuilder;
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    fs::File,
    io::{self, BufRead, BufReader, Read, Seek, SeekFrom},
    net::{IpAddr, Ipv4Addr, Ipv6Addr},
    path::{Path, PathBuf},
    process::Stdio,
    sync::{Arc, OnceLock},
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader as TokioBufReader},
    net::TcpStream,
    process::Command,
    sync::Semaphore,
    time,
};
use tokio_rustls::TlsConnector;
use url::Url;

/// Maximum bytes returned by any single tool call (64 KiB).
pub const MAX_TOOL_OUTPUT_BYTES: usize = 64 * 1024;
/// Hard execution timeout for external commands and DB queries (15s).
pub const DEFAULT_TOOL_TIMEOUT: Duration = Duration::from_secs(15);
const TAIL_CHUNK_BYTES: usize = 64 * 1024;
const MAX_TAIL_LINES: usize = 500;
const MAX_GREP_MATCHES: usize = 200;
const MAX_DB_QUERY_ROWS: usize = 200;
const MAX_NET_CHECK_TARGETS: usize = 24;
const MAX_NET_HTTP_PREVIEW_BYTES: usize = 512;
const MAX_CLUSTER_SSH_CONCURRENCY: usize = 8;
const MAX_CLUSTER_SSH_TARGETS: usize = 32;

/// Sensitive path fragments blocked across log reads and shell commands (aligned with Conch policy).
const SENSITIVE_PATH_FRAGMENTS: &[&str] = &[
    ".ssh/",
    ".aws/",
    ".kube/",
    "kubeconfig",
    "/secrets/",
    "/var/run/secrets/",
    ".docker/config.json",
    "/etc/kubernetes/admin.conf",
    "/etc/rancher/k3s/k3s.yaml",
    "id_rsa",
    "id_ed25519",
    "id_ecdsa",
    "id_dsa",
    "/etc/shadow",
    "/etc/gshadow",
    ".netrc",
    ".pgpass",
    ".my.cnf",
    ".npmrc",
    ".pypirc",
    ".git-credentials",
    "application_default_credentials.json",
    "terraform.tfstate",
    ".vault-token",
];

const SENSITIVE_EXTENSIONS: &[&str] =
    &[".pem", ".key", ".p12", ".pfx", ".jks", ".kdbx", ".keystore"];

const READONLY_EXEC_SIMPLE_BINS: &[&str] = &[
    "uptime", "df", "free", "ps", "ss", "netstat", "lsof", "iostat", "vmstat", "uname", "jps",
    "jstat", "jstack", "hostname", "date", "whoami", "id",
];

const REDIS_ALLOWED_READONLY_CMDS: &[&str] = &["INFO", "SLOWLOG", "LATENCY", "DBSIZE"];

/// Parsed database connection configuration (never exposed with plaintext password).
#[derive(Clone, Debug)]
struct DbTarget {
    alias: String,
    engine: String, // canonical: "mysql" | "postgres" | "redis"
    raw_dsn: String,
}

/// Full v2 configuration options for [`ToolExecutor::with_options`].
#[derive(Clone, Debug, Default)]
pub struct ToolExecutorOptions {
    pub mode: ProbeMode,
    pub label: String,
    pub role: String,
    pub allow_log_dirs: Vec<PathBuf>,
    pub db_dsns: Vec<String>,
    pub db_env_vars: Vec<String>,
    pub db_files: Vec<String>,
    pub enable_docker: bool,
    pub enable_kube: bool,
    pub allow_custom_exec: bool,
    pub ssh_targets: Vec<String>,
    pub enable_desktop: bool,
}

/// Configured executor enforcing capability ceilings for all built-in tools.
#[derive(Clone, Debug)]
pub struct ToolExecutor {
    mode: ProbeMode,
    label: String,
    role: String,
    allow_log_dirs: Vec<PathBuf>,
    db_targets: Vec<DbTarget>,
    enable_docker: bool,
    enable_kube: bool,
    allow_custom_exec: bool,
    ssh_targets: Vec<String>,
    specs: Vec<ToolSpec>,
    shared: Option<Arc<dyn crate::SharedDiagnostics>>,
    pub(crate) desktop: Option<crate::desktop::Desktop>,
    #[cfg(windows)]
    window_share: Option<crate::window_share::Share>,
}

impl ToolExecutor {
    /// Backward-compatible v1 constructor.
    pub fn new(
        mode: ProbeMode,
        allow_log_dirs: Vec<PathBuf>,
        db_dsns: Vec<String>,
        enable_docker: bool,
        enable_kube: bool,
        allow_custom_exec: bool,
    ) -> Result<Self, String> {
        Self::with_options(ToolExecutorOptions {
            mode,
            label: String::new(),
            role: "node".to_string(),
            allow_log_dirs,
            db_dsns,
            db_env_vars: Vec::new(),
            db_files: Vec::new(),
            enable_docker,
            enable_kube,
            allow_custom_exec,
            ssh_targets: Vec::new(),
            enable_desktop: false,
        })
    }

    /// Full v2 constructor supporting node labels/roles, `--db-env`, `--db-file`, and `--ssh-targets`.
    pub fn with_options(opts: ToolExecutorOptions) -> Result<Self, String> {
        let mut canonical_dirs = Vec::with_capacity(opts.allow_log_dirs.len());
        for dir in opts.allow_log_dirs {
            let canon = std::fs::canonicalize(&dir).map_err(|e| {
                format!(
                    "--allow-log directory '{}' cannot be resolved: {e}",
                    dir.display()
                )
            })?;
            if !canon.is_dir() {
                return Err(format!(
                    "--allow-log path '{}' is not a directory",
                    dir.display()
                ));
            }
            canonical_dirs.push(canon);
        }

        let mut db_targets: Vec<DbTarget> = Vec::new();
        let mut engine_counts: HashMap<String, usize> = HashMap::new();

        for raw in opts.db_dsns {
            let (explicit_alias, dsn_str) = split_inline_alias_dsn(&raw);
            register_db_target(
                explicit_alias,
                &dsn_str,
                &mut db_targets,
                &mut engine_counts,
            )?;
        }

        for spec in opts.db_env_vars {
            let (explicit_alias, env_name) = split_alias_spec(&spec, "--db-env")?;
            let val = std::env::var(&env_name)
                .map_err(|_| format!("--db-env variable '{env_name}' is not set"))?;
            let trimmed = val.trim();
            if trimmed.is_empty() {
                return Err(format!("--db-env variable '{env_name}' is empty"));
            }
            let (final_alias, dsn_str) = if explicit_alias.is_some() {
                (explicit_alias, trimmed.to_string())
            } else {
                split_inline_alias_dsn(trimmed)
            };
            register_db_target(final_alias, &dsn_str, &mut db_targets, &mut engine_counts)?;
        }

        for spec in opts.db_files {
            let (explicit_alias, file_path) = split_alias_spec(&spec, "--db-file")?;
            let content = std::fs::read_to_string(&file_path)
                .map_err(|e| format!("failed to read --db-file '{file_path}': {e}"))?;
            let trimmed = content.trim();
            if trimmed.is_empty() {
                return Err(format!("--db-file '{file_path}' is empty"));
            }
            let (final_alias, dsn_str) = if explicit_alias.is_some() {
                (explicit_alias, trimmed.to_string())
            } else {
                split_inline_alias_dsn(trimmed)
            };
            register_db_target(final_alias, &dsn_str, &mut db_targets, &mut engine_counts)?;
        }

        let mut ssh_targets = Vec::new();
        for raw_target in opts.ssh_targets {
            let t = validate_ssh_target(&raw_target)?;
            if !ssh_targets.contains(&t) {
                ssh_targets.push(t);
            }
        }
        if ssh_targets.len() > MAX_CLUSTER_SSH_TARGETS {
            return Err(format!(
                "too many --ssh-targets: max {MAX_CLUSTER_SSH_TARGETS}, got {}",
                ssh_targets.len()
            ));
        }

        let effective_label = if opts.label.trim().is_empty() {
            current_hostname()
        } else {
            opts.label.trim().to_string()
        };
        let effective_role = if opts.role.trim().is_empty() {
            "node".to_string()
        } else {
            opts.role.trim().to_string()
        };

        // Ceiling enforcement: custom exec is ONLY allowed when BOTH standard mode AND explicit opt-in.
        let effective_custom = opts.mode == ProbeMode::Standard && opts.allow_custom_exec;
        let mut specs = build_tool_specs(
            !canonical_dirs.is_empty(),
            &db_targets,
            opts.enable_docker,
            opts.enable_kube,
            effective_custom,
            &ssh_targets,
        );

        specs.push(ToolSpec { name: "probe_environment".into(), description: "Discover the access computer's system, processes, ports and configured diagnostic capabilities. This is NOT proof of the server behind a bastion; use the desktop session to inspect that server. / 发现接入电脑环境与可用诊断能力。".into(), read_only: true, input_schema:json!({"type":"object","properties":{},"additionalProperties":false}) });
        if opts.enable_desktop {
            specs.extend(crate::desktop::specs());
        }
        Ok(Self {
            desktop: opts.enable_desktop.then(crate::desktop::Desktop::default),
            mode: opts.mode,
            label: effective_label,
            role: effective_role,
            allow_log_dirs: canonical_dirs,
            db_targets,
            enable_docker: opts.enable_docker,
            enable_kube: opts.enable_kube,
            allow_custom_exec: effective_custom,
            ssh_targets,
            specs,
            shared: None,
            #[cfg(windows)]
            window_share: None,
        })
    }

    #[cfg(windows)]
    pub(crate) fn enable_window_share(&mut self, share: crate::window_share::Share) {
        self.specs.push(ToolSpec {
            name: conch_assist_proto::window_snapshot::TOOL.into(),
            description: "Read one current image of the locally selected window or tab. / 读取本机用户选定窗口的当前画面。".into(),
            read_only: true,
            input_schema: json!({"type":"object","properties":{},"additionalProperties":false}),
        });
        self.window_share = Some(share);
    }

    pub(crate) fn with_shared_diagnostics(mut self, shared: Option<Arc<dyn crate::SharedDiagnostics>>) -> Result<Self, String> {
        if let Some(provider) = shared {
            let specs = provider.tools();
            // 仅允许专用的本机审批入口声明为非只读，禁止把提案伪装成查询。
            let invalid_permission = specs.iter().any(|spec| {
                let expected_read_only = spec.name != crate::SHARED_PROPOSAL;
                spec.read_only != expected_read_only
            });
            if specs.is_empty() || invalid_permission {
                return Err("Invalid shared diagnostic permissions".into());
            }
            self.specs = specs;
            self.shared = Some(provider);
        }
        Ok(self)
    }

    pub fn mode(&self) -> ProbeMode {
        self.mode
    }

    pub fn label(&self) -> &str {
        &self.label
    }

    pub fn role(&self) -> &str {
        &self.role
    }

    pub fn has_docker(&self) -> bool {
        self.enable_docker
    }

    pub fn has_kube(&self) -> bool {
        self.enable_kube
    }

    pub fn has_ssh_targets(&self) -> bool {
        !self.ssh_targets.is_empty() || self.specs.iter().any(|s| s.name == "probe_cluster_ssh_ro")
    }

    pub fn log_dirs(&self) -> Vec<String> {
        self.allow_log_dirs
            .iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect()
    }

    /// Return ONLY alias & engine for each configured database — NEVER DSN/host/credentials!
    pub fn db_aliases(&self) -> Vec<DbAliasInfo> {
        self.db_targets
            .iter()
            .map(|t| DbAliasInfo {
                alias: t.alias.clone(),
                engine: t.engine.clone(),
            })
            .collect()
    }

    pub(crate) fn is_shared_proposal(&self, tool: &str) -> bool {
        self.shared.is_some() && tool == crate::SHARED_PROPOSAL
            && self.specs.iter().any(|s| s.name == tool && !s.read_only)
    }

    pub fn specs(&self) -> &[ToolSpec] {
        &self.specs
    }

    pub fn find_spec(&self, tool: &str) -> Option<&ToolSpec> {
        let canonical = canonical_tool_name(tool);
        self.specs
            .iter()
            .find(|s| s.name == tool || s.name == canonical)
    }

    /// Execute a registered tool. Text is redacted and capped, images have a separate format and size limit.
    pub async fn execute(&self, tool: &str, args: &Value) -> Result<String, String> {
        if let Some(provider) = &self.shared {
            if !self.specs.iter().any(|s| s.read_only && s.name == tool) && !self.is_shared_proposal(tool) {
                return Err("Tool outside the active resource grant".into());
            }
            return provider.run(tool, args).await;
        }
        if crate::desktop::is_tool(tool) {
            return self
                .desktop
                .as_ref()
                .ok_or("Desktop access not granted / 客户未授权桌面访问")?
                .execute(tool, args)
                .await;
        }
        #[cfg(windows)]
        if tool == conch_assist_proto::window_snapshot::TOOL {
            if !args.as_object().is_some_and(|args| args.is_empty()) {
                return Err("Window queries take no arguments / 窗口查询不接受参数".into());
            }
            return self
                .window_share
                .as_ref()
                .ok_or("窗口未共享 / Window unavailable")?
                .snapshot()
                .await;
        }
        let raw = match canonical_tool_name(tool) {
            "probe_environment" => {
                if !args.as_object().is_some_and(|a| a.is_empty()) {
                    return Err("Expected empty arguments / 不接受参数".into());
                }
                let process_args = json!({"action":"processes"});
                let port_args = json!({"action":"ports"});
                let (metrics, processes, ports) = tokio::join!(
                    self.tool_host_metrics(),
                    self.tool_services_ro(&process_args),
                    self.tool_services_ro(&port_args)
                );
                let section = |result: Result<String, String>| match result {
                    Ok(s) => {
                        json!({"ok":true,"data":serde_json::from_str::<Value>(&s).unwrap_or(json!(s))})
                    }
                    Err(e) => json!({"ok":false,"error":e}),
                };
                Ok(json!({"access_host":current_hostname(),"collected_at":chrono::Utc::now().to_rfc3339(),"scope":"access_computer","system":section(metrics),"processes":section(processes),"ports":section(ports),"docker_enabled":self.enable_docker,"kube_enabled":self.enable_kube,"database_aliases":self.db_aliases(),"log_directories":self.log_dirs(),"ssh_targets":self.ssh_targets,"desktop_enabled":self.desktop.is_some()}).to_string())
            }
            "probe_host_metrics" => self.tool_host_metrics().await,
            "probe_host_details" => self.tool_host_details().await,
            "probe_net_check" => self.tool_net_check(args).await,
            "probe_services_ro" => self.tool_services_ro(args).await,
            "probe_failed_services" => self.failed_services(args).await,
            "probe_service_report" => self.service_report(args).await,
            "probe_read_log" => self.tool_read_log(args).await,
            "probe_sql_readonly" => {
                if self.db_targets.is_empty() {
                    Err("probe_sql_readonly is not enabled (no database configured)".to_string())
                } else {
                    self.tool_sql_readonly(args).await
                }
            }
            "probe_db_inspect" => {
                if self.db_targets.is_empty() {
                    Err("probe_db_inspect is not enabled (no database configured)".to_string())
                } else {
                    self.tool_db_inspect(args).await
                }
            }
            "probe_docker_readonly" => {
                if !self.enable_docker {
                    Err("probe_docker_readonly is not enabled (--docker not passed)".to_string())
                } else {
                    self.tool_docker_readonly(args).await
                }
            }
            "probe_kube_readonly" => {
                if !self.enable_kube {
                    Err("probe_kube_readonly is not enabled (--kube not passed)".to_string())
                } else {
                    self.tool_kube_readonly(args).await
                }
            }
            "probe_cluster_ssh_ro" => {
                if self.ssh_targets.is_empty() {
                    Err(
                        "probe_cluster_ssh_ro is not enabled (--ssh-targets not passed)"
                            .to_string(),
                    )
                } else {
                    self.tool_cluster_ssh_ro(args).await
                }
            }
            "probe_exec_readonly" => self.tool_exec_readonly(args).await,
            "probe_exec_custom" => {
                if !self.allow_custom_exec {
                    Err(
                        "probe_exec_custom is disabled (requires --mode standard --allow-custom-exec)"
                            .to_string(),
                    )
                } else {
                    self.tool_exec_custom(args).await
                }
            }
            other => Err(format!("unknown or disabled tool: {other}")),
        };

        match raw {
            Ok(text) => Ok(cap_and_redact(&text)),
            Err(err) => Err(cap_and_redact(&err)),
        }
    }
}

fn canonical_tool_name(tool: &str) -> &str {
    match tool {
        "probe_docker_ro" => "probe_docker_readonly",
        "probe_kube_ro" => "probe_kube_readonly",
        "probe_db_query" => "probe_sql_readonly",
        other => other,
    }
}

fn require_safe_identifier(raw: Option<&str>, field: &str) -> Result<String, String> {
    let val = raw
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("missing required '{field}'"))?;
    if val.len() > 256 || val.starts_with('-') || val.contains("..") {
        return Err(format!("invalid '{field}': '{val}'"));
    }
    if !val
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | ':' | '/' | ','))
    {
        return Err(format!("unsafe characters in '{field}': '{val}'"));
    }
    Ok(val.to_string())
}

fn require_safe_kube_ident(raw: Option<&str>, field: &str) -> Result<String, String> {
    let val = require_safe_identifier(raw, field)?;
    if is_kube_secret_resource(&val) {
        return Err(
            "access denied: reading Kubernetes Secret resources is explicitly forbidden"
                .to_string(),
        );
    }
    Ok(val)
}

fn is_kube_secret_resource(resource: &str) -> bool {
    for part in resource.split(',') {
        let trimmed = part.trim().to_ascii_lowercase();
        for seg in trimmed.split(['/', '.']) {
            if matches!(seg, "secret" | "secrets") {
                return true;
            }
        }
    }
    false
}

fn is_sensitive_path(raw: &str) -> bool {
    let lower = raw.replace('\\', "/").to_ascii_lowercase();
    if SENSITIVE_PATH_FRAGMENTS
        .iter()
        .any(|frag| lower.contains(frag))
    {
        return true;
    }
    if SENSITIVE_EXTENSIONS.iter().any(|ext| lower.ends_with(ext)) {
        return true;
    }
    if let Some(name) = Path::new(&lower).file_name().and_then(|s| s.to_str()) {
        if name == ".env" || name.starts_with(".env.") {
            return true;
        }
    }
    false
}

fn check_custom_command_denylist(command: &str) -> Option<&'static str> {
    let lower = command.replace('\\', "/").to_ascii_lowercase();
    for frag in SENSITIVE_PATH_FRAGMENTS {
        if lower.contains(frag) {
            return Some("command references sensitive credential/key path");
        }
    }
    if lower.contains(".env")
        && (lower.ends_with(".env")
            || lower.contains("/.env")
            || lower.contains(" .env")
            || lower.contains(".env."))
    {
        return Some("command references .env secrets file");
    }
    for ext in SENSITIVE_EXTENSIONS {
        if lower.contains(ext) {
            return Some("command references private key/certificate store");
        }
    }

    let catastrophic = [
        ("rm -rf /", "catastrophic root deletion"),
        ("rm -fr /", "catastrophic root deletion"),
        ("rm -rf /*", "catastrophic root deletion"),
        ("mkfs", "filesystem formatting blocked"),
        ("dd if=", "raw disk dd blocked"),
        (":(){:|:&};:", "fork bomb blocked"),
        ("shutdown", "system shutdown blocked"),
        ("reboot", "system reboot blocked"),
        ("poweroff", "system poweroff blocked"),
        ("halt", "system halt blocked"),
        ("init 0", "runlevel 0 blocked"),
        ("init 6", "runlevel 6 blocked"),
        ("chmod -r 777 /", "recursive root chmod blocked"),
        ("> /dev/sd", "raw block device overwrite blocked"),
        (">/dev/sd", "raw block device overwrite blocked"),
        ("kubectl delete", "destructive kubectl delete blocked"),
        ("docker system prune", "destructive docker prune blocked"),
        ("docker rm -f", "destructive docker rm blocked"),
    ];
    for (pat, reason) in catastrophic {
        if lower.contains(pat) {
            return Some(reason);
        }
    }
    if (lower.contains("curl ") || lower.contains("wget "))
        && (lower.contains("| sh")
            || lower.contains("|sh")
            || lower.contains("| bash")
            || lower.contains("|bash"))
    {
        return Some("remote script pipe execution blocked");
    }
    None
}

fn cap_and_redact(text: &str) -> String {
    let redacted = redact_text(text);
    if redacted.len() <= MAX_TOOL_OUTPUT_BYTES {
        return redacted;
    }
    excerpt(
        &redacted,
        MAX_TOOL_OUTPUT_BYTES,
        "\n...[truncated at 64 KiB]...\n",
    )
}

fn excerpt(text: &str, budget: usize, marker: &str) -> String {
    if text.len() <= budget {
        return text.to_owned();
    }
    let room = budget - marker.len();
    let head = text.floor_char_boundary(room / 2);
    let tail = text.ceil_char_boundary(text.len() - room.div_ceil(2));
    format!("{}{marker}{}", &text[..head], &text[tail..])
}

fn truncate_chars(s: &str, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s.to_string();
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    s[..end].to_string()
}

fn first_n_lines(s: &str, n: usize) -> String {
    s.lines().take(n).collect::<Vec<_>>().join("\n")
}
