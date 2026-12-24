//! Credential-free JSON template export & import for scheduled inspection jobs.
//!
//! Security guarantees:
//! - Export strips job IDs, webhook bindings, runtime timestamps/counters, and maps numeric
//!   SSH host IDs to portable host aliases while redacting all `actionPayload` strings.
//! - Never exports Webhook URLs, Keychain secrets, host IPs, or credentials.
//! - Import enforces a 512 KiB size cap, `deny_unknown_fields`, recursive forbidden-key
//!   rejection, full `validate_job_input` read-only whitelist enforcement, dry-run preview,
//!   and always imports with `webhook_ids: []`.

use super::{cron, now_unix_secs, validate_job_input};
use crate::{
    redact::redact_sensitive,
    store::{ScheduledJobInput, Store},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet};

pub const TEMPLATE_FORMAT: &str = "conch-scheduler-templates";
pub const TEMPLATE_VERSION: u32 = 1;
pub const MAX_TEMPLATE_BYTES: usize = 512 * 1024;
const MAX_TEMPLATE_JOBS: usize = 100;

fn default_true() -> bool {
    true
}
fn default_notify_policy() -> String {
    "on_anomaly".into()
}
fn default_consecutive_threshold() -> i64 {
    1
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct SchedulerTemplateEnvelope {
    pub format: String,
    pub version: u32,
    #[serde(default)]
    pub exported_at: String,
    pub jobs: Vec<SchedulerTemplateJob>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct SchedulerTemplateJob {
    pub name: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    pub schedule_kind: String,
    pub schedule_expr: String,
    #[serde(default = "default_true")]
    pub catch_up_on_wake: bool,
    pub target_kind: String,
    #[serde(default)]
    pub target_aliases: Vec<String>,
    pub action_kind: String,
    #[serde(default)]
    pub action_payload: Value,
    #[serde(default = "default_notify_policy")]
    pub notify_policy: String,
    #[serde(default)]
    pub ai_summary: bool,
    #[serde(default = "default_consecutive_threshold")]
    pub consecutive_threshold: i64,
    #[serde(default)]
    pub cooldown_secs: i64,
    #[serde(default = "default_true")]
    pub notify_on_recovery: bool,
    #[serde(default)]
    pub quiet_hours_start: Option<String>,
    #[serde(default)]
    pub quiet_hours_end: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TemplateImportPreviewJob {
    pub name: String,
    pub action_kind: String,
    pub schedule_kind: String,
    pub schedule_expr: String,
    pub target_kind: String,
    pub matched_targets: Vec<String>,
    pub unmatched_aliases: Vec<String>,
    pub consecutive_threshold: i64,
    pub cooldown_secs: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TemplateImportResult {
    pub applied: bool,
    pub imported_count: usize,
    pub jobs: Vec<TemplateImportPreviewJob>,
    pub warnings: Vec<String>,
}

fn is_forbidden_credential_key(key: &str) -> bool {
    let lower = key.trim().to_ascii_lowercase();
    let compact: String = lower
        .chars()
        .filter(|c| *c != '_' && *c != '-')
        .collect();
    matches!(
        lower.as_str(),
        "password"
            | "passphrase"
            | "webhookurl"
            | "webhook_url"
            | "token"
            | "secret"
            | "apikey"
            | "api_key"
            | "privatekey"
            | "private_key"
            | "accesstoken"
            | "access_token"
            | "authtoken"
            | "auth_token"
            | "authorization"
            | "clientsecret"
            | "client_secret"
    ) || matches!(
        compact.as_str(),
        "password"
            | "passphrase"
            | "webhookurl"
            | "token"
            | "secret"
            | "apikey"
            | "privatekey"
            | "accesstoken"
            | "authtoken"
            | "clientsecret"
    )
}

fn scan_forbidden_keys(val: &Value) -> Result<(), String> {
    match val {
        Value::Object(map) => {
            for (k, v) in map {
                if is_forbidden_credential_key(k) {
                    return Err(format!("模板包含禁止导入的凭据字段「{k}」，已拒绝导入。"));
                }
                scan_forbidden_keys(v)?;
            }
        }
        Value::Array(arr) => {
            for item in arr {
                scan_forbidden_keys(item)?;
            }
        }
        _ => {}
    }
    Ok(())
}

fn redact_json_value(val: &Value) -> Value {
    match val {
        Value::String(s) => Value::String(redact_sensitive(s)),
        Value::Array(arr) => Value::Array(arr.iter().map(redact_json_value).collect()),
        Value::Object(map) => {
            let mut clean = serde_json::Map::new();
            for (k, v) in map {
                if !is_forbidden_credential_key(k) {
                    clean.insert(k.clone(), redact_json_value(v));
                }
            }
            Value::Object(clean)
        }
        other => other.clone(),
    }
}

pub(crate) fn export_templates(
    store: &Store,
    job_ids: Option<&[String]>,
) -> Result<String, String> {
    let all_jobs = store.scheduled_jobs_list()?;
    let hosts = store.host_list()?;
    let host_aliases: HashMap<i64, String> =
        hosts.into_iter().map(|h| (h.id, h.alias)).collect();

    let id_filter: Option<HashSet<&str>> = job_ids
        .filter(|ids| !ids.is_empty())
        .map(|ids| ids.iter().map(String::as_str).collect());

    let mut exported_jobs = Vec::new();
    for job in all_jobs {
        if let Some(ref filter) = id_filter {
            if !filter.contains(job.id.as_str()) {
                continue;
            }
        }
        let target_aliases = match job.target_kind.as_str() {
            "ssh_hosts" => {
                let mut seen = HashSet::new();
                let mut aliases = Vec::new();
                for tid in &job.target_ids {
                    if let Ok(hid) = tid.parse::<i64>() {
                        if let Some(alias) = host_aliases.get(&hid) {
                            if seen.insert(alias.clone()) {
                                aliases.push(alias.clone());
                            }
                        }
                    }
                }
                aliases
            }
            "kube_contexts" => job.target_ids.clone(),
            _ => Vec::new(),
        };

        exported_jobs.push(SchedulerTemplateJob {
            name: job.name,
            enabled: job.enabled,
            schedule_kind: job.schedule_kind,
            schedule_expr: job.schedule_expr,
            catch_up_on_wake: job.catch_up_on_wake,
            target_kind: job.target_kind,
            target_aliases,
            action_kind: job.action_kind,
            action_payload: redact_json_value(&job.action_payload),
            notify_policy: job.notify_policy,
            ai_summary: job.ai_summary,
            consecutive_threshold: job.consecutive_threshold.clamp(1, 20),
            cooldown_secs: job.cooldown_secs.clamp(0, 604_800),
            notify_on_recovery: job.notify_on_recovery,
            quiet_hours_start: job.quiet_hours_start,
            quiet_hours_end: job.quiet_hours_end,
        });
    }

    let envelope = SchedulerTemplateEnvelope {
        format: TEMPLATE_FORMAT.to_string(),
        version: TEMPLATE_VERSION,
        exported_at: chrono::Utc::now().to_rfc3339(),
        jobs: exported_jobs,
    };
    serde_json::to_string_pretty(&envelope).map_err(|e| format!("序列化模板 JSON 失败：{e}"))
}

pub(crate) fn import_templates(
    store: &Store,
    json_text: &str,
    apply: bool,
) -> Result<TemplateImportResult, String> {
    if json_text.len() > MAX_TEMPLATE_BYTES {
        return Err("模板内容超过 512 KiB 大小限制，已拒绝导入。".into());
    }
    let trimmed = json_text.trim();
    if trimmed.is_empty() {
        return Err("模板内容不能为空。".into());
    }

    let raw: Value =
        serde_json::from_str(trimmed).map_err(|e| format!("模板 JSON 解析失败：{e}"))?;
    scan_forbidden_keys(&raw)?;

    let envelope: SchedulerTemplateEnvelope = serde_json::from_value(raw)
        .map_err(|e| format!("模板字段校验失败（仅支持标准无凭据模板结构）：{e}"))?;
    if envelope.format != TEMPLATE_FORMAT {
        return Err(format!(
            "不支持的模板格式「{}」，预期为「{TEMPLATE_FORMAT}」。",
            envelope.format
        ));
    }
    if envelope.version != TEMPLATE_VERSION {
        return Err(format!(
            "不支持的模板版本 {}，当前仅支持版本 {TEMPLATE_VERSION}。",
            envelope.version
        ));
    }
    if envelope.jobs.is_empty() {
        return Err("模板中不包含任何计划任务。".into());
    }
    if envelope.jobs.len() > MAX_TEMPLATE_JOBS {
        return Err(format!(
            "单次最多导入 {MAX_TEMPLATE_JOBS} 条计划任务模板。"
        ));
    }

    let hosts = store.host_list()?;
    let now = now_unix_secs();
    let mut warnings = Vec::new();
    let mut preview_jobs = Vec::with_capacity(envelope.jobs.len());
    let mut prepared: Vec<(ScheduledJobInput, Option<i64>)> =
        Vec::with_capacity(envelope.jobs.len());

    for job in envelope.jobs {
        let mut target_ids = Vec::new();
        let mut matched_targets = Vec::new();
        let mut unmatched_aliases = Vec::new();
        let target_kind = job.target_kind.trim().to_string();
        let had_nonempty_aliases = job
            .target_aliases
            .iter()
            .any(|a| !a.trim().is_empty());

        match target_kind.as_str() {
            "ssh_hosts" => {
                let mut seen_ids = HashSet::new();
                for alias in &job.target_aliases {
                    let clean = alias.trim();
                    if clean.is_empty() {
                        continue;
                    }
                    let matched = hosts.iter().find(|h| h.alias == clean).or_else(|| {
                        let ci: Vec<_> = hosts
                            .iter()
                            .filter(|h| h.alias.eq_ignore_ascii_case(clean))
                            .collect();
                        if ci.len() == 1 {
                            Some(ci[0])
                        } else {
                            None
                        }
                    });
                    if let Some(h) = matched {
                        let id_str = h.id.to_string();
                        if seen_ids.insert(id_str.clone()) {
                            target_ids.push(id_str);
                            matched_targets.push(h.alias.clone());
                        }
                    } else {
                        unmatched_aliases.push(clean.to_string());
                        warnings.push(format!(
                            "任务「{}」引用了本地未找到的主机别名「{}」，导入后请核对目标主机。",
                            job.name.trim(),
                            clean
                        ));
                    }
                }
            }
            "kube_contexts" => {
                for ctx in &job.target_aliases {
                    let clean = ctx.trim();
                    if !clean.is_empty() {
                        target_ids.push(clean.to_string());
                        matched_targets.push(clean.to_string());
                    }
                }
            }
            _ => {}
        }

        let mut effective_enabled = job.enabled;
        if target_kind == "ssh_hosts" && had_nonempty_aliases && target_ids.is_empty() {
            effective_enabled = false;
            warnings.push(format!(
                "任务「{}」指定的目标主机别名在本地均未匹配（0 台），为防止空目标退化为全量 SSH 会话通配执行（含生产环境），已自动禁用该任务；请先重新绑定目标主机后再启用。",
                job.name.trim()
            ));
        }

        let threshold = job.consecutive_threshold.clamp(1, 20);
        let cooldown = job.cooldown_secs.clamp(0, 604_800);
        let input = ScheduledJobInput {
            id: None,
            name: job.name.trim().to_string(),
            enabled: effective_enabled,
            schedule_kind: job.schedule_kind.trim().to_string(),
            schedule_expr: job.schedule_expr.trim().to_string(),
            catch_up_on_wake: job.catch_up_on_wake,
            expires_at: None,
            target_kind,
            target_ids,
            action_kind: job.action_kind.trim().to_string(),
            action_payload: redact_json_value(&job.action_payload),
            notify_policy: job.notify_policy.trim().to_string(),
            ai_summary: job.ai_summary,
            webhook_ids: Vec::new(), // Never import webhook bindings
            consecutive_threshold: threshold,
            cooldown_secs: cooldown,
            notify_on_recovery: job.notify_on_recovery,
            quiet_hours_start: job.quiet_hours_start,
            quiet_hours_end: job.quiet_hours_end,
        };

        validate_job_input(&input)?;
        let next_run = if input.enabled {
            Some(cron::compute_next_run(
                &input.schedule_kind,
                &input.schedule_expr,
                now,
            )?)
        } else {
            None
        };

        preview_jobs.push(TemplateImportPreviewJob {
            name: input.name.clone(),
            action_kind: input.action_kind.clone(),
            schedule_kind: input.schedule_kind.clone(),
            schedule_expr: input.schedule_expr.clone(),
            target_kind: input.target_kind.clone(),
            matched_targets,
            unmatched_aliases,
            consecutive_threshold: threshold,
            cooldown_secs: cooldown,
        });
        prepared.push((input, next_run));
    }

    if apply {
        for (input, next_run) in &prepared {
            store.scheduled_job_save(input, *next_run)?;
        }
        Ok(TemplateImportResult {
            applied: true,
            imported_count: prepared.len(),
            jobs: preview_jobs,
            warnings,
        })
    } else {
        Ok(TemplateImportResult {
            applied: false,
            imported_count: 0,
            jobs: preview_jobs,
            warnings,
        })
    }
}
