//! Offline Sanitized Team Workspace Bundle (export / SHA-256 verified dry-run preview /
//! idempotent import) and Compliance Audit Log Export (CSV with formula-injection protection
//! & Markdown report).
//!
//! Security invariants:
//! - NEVER exports passwords, passphrases, private keys, key paths, local hook commands,
//!   credential vault IDs, expect auto-login rules, or webhook secrets.
//! - Signs bundle payload with SHA-256 digest and refuses import on tamper or unknown schema.
//! - Redacts every playbook prompt, job summary, and audit row through `crate::redact`.

use crate::{
    redact::redact_sensitive,
    store::{AuditLogRow, Host, HostInput, OpsPlaybookInput, Store},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{collections::HashSet, sync::Mutex};
use tauri::State;

pub const TEAM_BUNDLE_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamBundleExportOptions {
    pub group_filter: Option<String>,
    #[serde(default = "default_true")]
    pub include_playbooks: bool,
    #[serde(default = "default_true")]
    pub include_jobs: bool,
}

impl Default for TeamBundleExportOptions {
    fn default() -> Self {
        Self {
            group_filter: None,
            include_playbooks: true,
            include_jobs: true,
        }
    }
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SanitizedTeamHost {
    pub alias: String,
    pub host: String,
    pub port: u16,
    pub username: String,
    pub auth_type: String,
    pub group_name: String,
    #[serde(default)]
    pub env: String,
    #[serde(default = "default_protocol")]
    pub protocol: String,
    #[serde(default = "default_true")]
    pub keepalive_enabled: bool,
    #[serde(default = "default_keepalive")]
    pub keepalive_interval_secs: i64,
    #[serde(default = "default_timeout")]
    pub connect_timeout_secs: i64,
    #[serde(default)]
    pub legacy_crypto: bool,
    #[serde(default = "default_mosh")]
    pub mosh_mode: String,
    #[serde(default = "default_transfer")]
    pub file_transfer_mode: String,
}

fn default_protocol() -> String {
    "ssh".into()
}
fn default_keepalive() -> i64 {
    30
}
fn default_timeout() -> i64 {
    15
}
fn default_mosh() -> String {
    "off".into()
}
fn default_transfer() -> String {
    "auto".into()
}

impl From<&Host> for SanitizedTeamHost {
    fn from(h: &Host) -> Self {
        // Strictly whitelist non-secret host metadata. Never include key_path,
        // certificate_path, credential_id, local_cmd_*, proxy_command, or expect_rules.
        Self {
            alias: redact_sensitive(&h.alias),
            host: h.host.trim().to_string(),
            port: h.port,
            username: h.username.trim().to_string(),
            auth_type: h.auth_type.clone(),
            group_name: h.group_name.clone(),
            env: h.env.clone(),
            protocol: h.protocol.clone(),
            keepalive_enabled: h.keepalive_enabled,
            keepalive_interval_secs: h.keepalive_interval_secs,
            connect_timeout_secs: h.connect_timeout_secs,
            legacy_crypto: h.legacy_crypto,
            mosh_mode: h.mosh_mode.clone(),
            file_transfer_mode: h.file_transfer_mode.clone(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SanitizedTeamPlaybook {
    pub title: String,
    pub category: String,
    pub description: String,
    pub prompt: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SanitizedJobTemplate {
    pub name: String,
    pub kind: String,
    pub cron_expr: String,
    pub enabled: bool,
    pub summary: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamBundlePayload {
    pub hosts: Vec<SanitizedTeamHost>,
    #[serde(default)]
    pub playbooks: Vec<SanitizedTeamPlaybook>,
    #[serde(default)]
    pub job_templates: Vec<SanitizedJobTemplate>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamBundleEnvelope {
    pub schema_version: u32,
    pub exported_at: String,
    pub sha256: String,
    pub payload: TeamBundlePayload,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamBundleExportResult {
    pub json: String,
    pub sha256: String,
    pub host_count: usize,
    pub playbook_count: usize,
    pub job_count: usize,
    pub exported_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamBundleImportPreview {
    pub valid: bool,
    pub digest_valid: bool,
    pub schema_version: u32,
    pub exported_at: String,
    pub total_hosts: usize,
    pub new_hosts: usize,
    pub duplicate_hosts: usize,
    pub total_playbooks: usize,
    pub new_playbooks: usize,
    pub duplicate_playbooks: usize,
    pub total_jobs: usize,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamBundleApplyResult {
    pub imported_hosts: usize,
    pub skipped_hosts: usize,
    pub imported_playbooks: usize,
    pub skipped_playbooks: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AuditExportResult {
    pub format: String,
    pub row_count: usize,
    pub content: String,
    pub exported_at: String,
}

fn compute_payload_sha256(payload: &TeamBundlePayload) -> Result<String, String> {
    let bytes = serde_json::to_vec(payload).map_err(|e| format!("序列化团队包失败：{e}"))?;
    let digest = Sha256::digest(&bytes);
    Ok(digest.iter().map(|b| format!("{b:02x}")).collect())
}

fn host_dedup_key(host: &str, port: u16, username: &str) -> (String, u16, String) {
    (
        host.trim().to_ascii_lowercase(),
        port,
        username.trim().to_ascii_lowercase(),
    )
}

pub fn export_bundle_from_store(
    store: &Store,
    opts: &TeamBundleExportOptions,
) -> Result<TeamBundleExportResult, String> {
    let group_filter = opts
        .group_filter
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_ascii_lowercase());

    let hosts: Vec<SanitizedTeamHost> = store
        .host_list()?
        .iter()
        .filter(|h| {
            group_filter
                .as_deref()
                .is_none_or(|g| h.group_name.trim().to_ascii_lowercase() == g)
        })
        .map(SanitizedTeamHost::from)
        .collect();

    let playbooks: Vec<SanitizedTeamPlaybook> = if opts.include_playbooks {
        store
            .ops_playbooks_list()?
            .into_iter()
            .map(|p| SanitizedTeamPlaybook {
                title: redact_sensitive(&p.title),
                category: p.category,
                description: redact_sensitive(&p.description),
                prompt: redact_sensitive(&p.prompt),
            })
            .collect()
    } else {
        Vec::new()
    };

    let job_templates: Vec<SanitizedJobTemplate> = if opts.include_jobs {
        store
            .scheduled_jobs_list()?
            .into_iter()
            .map(|j| SanitizedJobTemplate {
                name: redact_sensitive(&j.name),
                kind: format!("{}/{}", j.target_kind, j.action_kind),
                cron_expr: format!("{}:{}", j.schedule_kind, j.schedule_expr),
                enabled: j.enabled,
                summary: format!("policy={} targets={}", j.notify_policy, j.target_ids.len()),
            })
            .collect()
    } else {
        Vec::new()
    };

    let payload = TeamBundlePayload {
        hosts,
        playbooks,
        job_templates,
    };
    let sha256 = compute_payload_sha256(&payload)?;
    let exported_at = chrono::Utc::now().to_rfc3339();
    let host_count = payload.hosts.len();
    let playbook_count = payload.playbooks.len();
    let job_count = payload.job_templates.len();

    let envelope = TeamBundleEnvelope {
        schema_version: TEAM_BUNDLE_SCHEMA_VERSION,
        exported_at: exported_at.clone(),
        sha256: sha256.clone(),
        payload,
    };
    let json = serde_json::to_string_pretty(&envelope)
        .map_err(|e| format!("编码团队包 JSON 失败：{e}"))?;

    Ok(TeamBundleExportResult {
        json,
        sha256,
        host_count,
        playbook_count,
        job_count,
        exported_at,
    })
}

pub fn preview_bundle_import(
    store: &Store,
    raw_json: &str,
) -> Result<TeamBundleImportPreview, String> {
    let envelope: TeamBundleEnvelope =
        serde_json::from_str(raw_json).map_err(|e| format!("无法解析团队包 JSON：{e}"))?;
    let mut warnings = Vec::new();
    let expected_sha = compute_payload_sha256(&envelope.payload)?;
    let digest_valid = envelope.sha256.trim().eq_ignore_ascii_case(&expected_sha);
    if !digest_valid {
        warnings.push("SHA-256 digest mismatch: bundle payload may have been modified.".into());
    }
    if envelope.schema_version != TEAM_BUNDLE_SCHEMA_VERSION {
        warnings.push(format!(
            "Unsupported bundle schemaVersion={} (expected {}).",
            envelope.schema_version, TEAM_BUNDLE_SCHEMA_VERSION
        ));
    }

    let existing_hosts: HashSet<_> = store
        .host_list()?
        .into_iter()
        .map(|h| host_dedup_key(&h.host, h.port, &h.username))
        .collect();
    let mut seen_hosts = existing_hosts;
    let mut new_hosts = 0usize;
    let mut duplicate_hosts = 0usize;
    for h in &envelope.payload.hosts {
        let key = host_dedup_key(&h.host, h.port, &h.username);
        if key.0.is_empty() || seen_hosts.contains(&key) {
            duplicate_hosts += 1;
        } else {
            seen_hosts.insert(key);
            new_hosts += 1;
        }
    }

    let existing_playbooks: HashSet<String> = store
        .ops_playbooks_list()?
        .into_iter()
        .map(|p| p.title.trim().to_ascii_lowercase())
        .collect();
    let mut seen_pb = existing_playbooks;
    let mut new_playbooks = 0usize;
    let mut duplicate_playbooks = 0usize;
    for p in &envelope.payload.playbooks {
        let key = p.title.trim().to_ascii_lowercase();
        if key.is_empty() || seen_pb.contains(&key) {
            duplicate_playbooks += 1;
        } else {
            seen_pb.insert(key);
            new_playbooks += 1;
        }
    }

    let valid = digest_valid && envelope.schema_version == TEAM_BUNDLE_SCHEMA_VERSION;
    Ok(TeamBundleImportPreview {
        valid,
        digest_valid,
        schema_version: envelope.schema_version,
        exported_at: envelope.exported_at,
        total_hosts: envelope.payload.hosts.len(),
        new_hosts,
        duplicate_hosts,
        total_playbooks: envelope.payload.playbooks.len(),
        new_playbooks,
        duplicate_playbooks,
        total_jobs: envelope.payload.job_templates.len(),
        warnings,
    })
}

pub fn apply_bundle_import(
    store: &Store,
    raw_json: &str,
) -> Result<TeamBundleApplyResult, String> {
    let envelope: TeamBundleEnvelope =
        serde_json::from_str(raw_json).map_err(|e| format!("无法解析团队包 JSON：{e}"))?;
    if envelope.schema_version != TEAM_BUNDLE_SCHEMA_VERSION {
        return Err(format!(
            "不支持的团队包版本：{}",
            envelope.schema_version
        ));
    }
    let expected_sha = compute_payload_sha256(&envelope.payload)?;
    if !envelope.sha256.trim().eq_ignore_ascii_case(&expected_sha) {
        return Err("团队包 SHA-256 校验失败，已拒绝导入（文件可能被篡改）。".into());
    }

    let mut existing_hosts: HashSet<_> = store
        .host_list()?
        .into_iter()
        .map(|h| host_dedup_key(&h.host, h.port, &h.username))
        .collect();
    let mut imported_hosts = 0usize;
    let mut skipped_hosts = 0usize;

    for h in envelope.payload.hosts {
        let key = host_dedup_key(&h.host, h.port, &h.username);
        if key.0.is_empty() || existing_hosts.contains(&key) {
            skipped_hosts += 1;
            continue;
        }
        let input = HostInput {
            alias: if h.alias.trim().is_empty() {
                h.host.clone()
            } else {
                h.alias
            },
            host: h.host,
            port: if h.port == 0 { 22 } else { h.port },
            username: if h.username.trim().is_empty() {
                "root".into()
            } else {
                h.username
            },
            auth_type: h.auth_type,
            group_name: h.group_name,
            env: if h.env.trim().is_empty() {
                None
            } else {
                Some(h.env)
            },
            protocol: h.protocol,
            keepalive_enabled: h.keepalive_enabled,
            keepalive_interval_secs: h.keepalive_interval_secs.clamp(5, 3600),
            connect_timeout_secs: h.connect_timeout_secs.clamp(3, 120),
            legacy_crypto: h.legacy_crypto,
            mosh_mode: h.mosh_mode,
            file_transfer_mode: h.file_transfer_mode,
            ..Default::default()
        };
        store.host_save(input)?;
        existing_hosts.insert(key);
        imported_hosts += 1;
    }

    let mut existing_pb: HashSet<String> = store
        .ops_playbooks_list()?
        .into_iter()
        .map(|p| p.title.trim().to_ascii_lowercase())
        .collect();
    let mut imported_playbooks = 0usize;
    let mut skipped_playbooks = 0usize;

    for p in envelope.payload.playbooks {
        let key = p.title.trim().to_ascii_lowercase();
        if key.is_empty() || p.prompt.trim().is_empty() || existing_pb.contains(&key) {
            skipped_playbooks += 1;
            continue;
        }
        store.ops_playbook_save(&OpsPlaybookInput {
            id: None,
            title: redact_sensitive(&p.title),
            category: p.category,
            description: redact_sensitive(&p.description),
            prompt: redact_sensitive(&p.prompt),
        })?;
        existing_pb.insert(key);
        imported_playbooks += 1;
    }

    let _ = store.audit_add(
        0,
        &format!(
            "team_bundle_import hosts=+{imported_hosts} playbooks=+{imported_playbooks}"
        ),
        "safe",
        "offline_team_bundle",
        "import",
    );

    Ok(TeamBundleApplyResult {
        imported_hosts,
        skipped_hosts,
        imported_playbooks,
        skipped_playbooks,
    })
}

fn csv_escape_cell(raw: &str) -> String {
    let safe = redact_sensitive(raw);
    // Neutralize Excel/Sheets CSV formula injection (=, +, -, @, \t, \r)
    let guarded = match safe.chars().next() {
        Some('=' | '+' | '-' | '@' | '\t' | '\r') => format!("'{safe}"),
        _ => safe,
    };
    let escaped = guarded.replace('"', "\"\"");
    format!("\"{escaped}\"")
}

pub fn format_audit_report(rows: &[AuditLogRow], format: &str) -> AuditExportResult {
    let exported_at = chrono::Utc::now().to_rfc3339();
    let fmt = format.trim().to_ascii_lowercase();
    if fmt == "markdown" || fmt == "md" {
        let mut md = format!(
            "# Conch Compliance Audit Report\n\n- **Exported At**: `{exported_at}`\n- **Total Records**: `{}`\n\n| ID | Time | Session | Level | Action | Command | Reason |\n| ---: | --- | ---: | --- | --- | --- | --- |\n",
            rows.len()
        );
        for r in rows {
            let esc = |s: &str| {
                redact_sensitive(s)
                    .replace('|', "\\|")
                    .replace(['\r', '\n'], " ")
            };
            md.push_str(&format!(
                "| {} | {} | {} | `{}` | {} | `{}` | {} |\n",
                r.id,
                esc(&r.created_at),
                r.session_id,
                esc(&r.level),
                esc(&r.action),
                esc(&r.command),
                esc(&r.reason),
            ));
        }
        AuditExportResult {
            format: "markdown".into(),
            row_count: rows.len(),
            content: md,
            exported_at,
        }
    } else {
        let mut csv = String::from("id,created_at,session_id,level,action,command,reason\n");
        for r in rows {
            csv.push_str(&format!(
                "{},{},{},{},{},{},{}\n",
                r.id,
                csv_escape_cell(&r.created_at),
                r.session_id,
                csv_escape_cell(&r.level),
                csv_escape_cell(&r.action),
                csv_escape_cell(&r.command),
                csv_escape_cell(&r.reason),
            ));
        }
        AuditExportResult {
            format: "csv".into(),
            row_count: rows.len(),
            content: csv,
            exported_at,
        }
    }
}

#[tauri::command]
pub fn team_bundle_export(
    store: State<'_, Mutex<Store>>,
    opts: Option<TeamBundleExportOptions>,
) -> Result<TeamBundleExportResult, String> {
    let s = store.lock().map_err(|e| e.to_string())?;
    export_bundle_from_store(&s, &opts.unwrap_or_default())
}

#[tauri::command]
pub fn team_bundle_preview_import(
    store: State<'_, Mutex<Store>>,
    raw_json: String,
) -> Result<TeamBundleImportPreview, String> {
    let s = store.lock().map_err(|e| e.to_string())?;
    preview_bundle_import(&s, &raw_json)
}

#[tauri::command]
pub fn team_bundle_apply_import(
    store: State<'_, Mutex<Store>>,
    raw_json: String,
) -> Result<TeamBundleApplyResult, String> {
    let s = store.lock().map_err(|e| e.to_string())?;
    apply_bundle_import(&s, &raw_json)
}

#[tauri::command]
pub fn audit_export_report(
    store: State<'_, Mutex<Store>>,
    format: String,
    limit: Option<usize>,
) -> Result<AuditExportResult, String> {
    let s = store.lock().map_err(|e| e.to_string())?;
    let rows = s.audit_recent_rows(limit.unwrap_or(500))?;
    Ok(format_audit_report(&rows, &format))
}
