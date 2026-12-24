//! Unified Cross-Module Investigation Sessions (`ops_investigations`).
//!
//! Persists investigation context (service, environment, pinned object targets, time window,
//! confirmed facts, open leads, evidence items, and linked triage/trace/change-plan IDs) in
//! SQLite so troubleshooting state survives tab switches and desktop restarts, and supports
//! redacted Markdown handoff generation before sharing.

use super::{auth::CallerAuthContext, change_plan::ChangePlan};
use crate::{redact::redact_sensitive, store::Store};
use rusqlite::params;
use serde::{Deserialize, Serialize};
use std::time::{SystemTime, UNIX_EPOCH};

fn now_unix_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn rand_hex() -> u32 {
    let mut buf = [0u8; 4];
    getrandom::fill(&mut buf).ok();
    u32::from_le_bytes(buf)
}

fn normalize_status(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "resolved" => "resolved",
        "no_change_needed" => "no_change_needed",
        _ => "active",
    }
}

fn normalize_scope_kind(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "object" => "object",
        "related" => "related",
        _ => "all",
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InvestigationEvidence {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub layer: String,
    #[serde(default)]
    pub asset: String,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub detail: Option<String>,
    #[serde(default)]
    pub timestamp: String,
    #[serde(default)]
    pub confirmed: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InvestigationRecord {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub service_name: String,
    #[serde(default)]
    pub env: String,
    /// `"object"` | `"related"` | `"all"`
    #[serde(default)]
    pub scope_kind: String,
    #[serde(default)]
    pub scope_label: String,
    #[serde(default)]
    pub group_name: Option<String>,
    #[serde(default)]
    pub target_host_ids: Vec<i64>,
    #[serde(default)]
    pub target_kube_contexts: Vec<String>,
    #[serde(default)]
    pub target_db_ids: Vec<String>,
    #[serde(default)]
    pub target_obs_ids: Vec<String>,
    #[serde(default)]
    pub target_mq_ids: Vec<String>,
    #[serde(default)]
    pub target_http_urls: Vec<String>,
    #[serde(default)]
    pub time_window: String,
    #[serde(default)]
    pub origin: String,
    /// `"active"` | `"resolved"` | `"no_change_needed"`
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub operator: String,
    #[serde(default)]
    pub triage_incident_id: Option<String>,
    #[serde(default)]
    pub trace_id: Option<String>,
    #[serde(default)]
    pub change_plan_id: Option<String>,
    #[serde(default)]
    pub confirmed_facts: Vec<String>,
    #[serde(default)]
    pub open_leads: Vec<String>,
    #[serde(default)]
    pub next_steps: Vec<String>,
    #[serde(default)]
    pub evidence: Vec<InvestigationEvidence>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InvestigationInput {
    #[serde(default)]
    pub id: Option<String>,
    pub title: String,
    #[serde(default)]
    pub service_name: String,
    #[serde(default)]
    pub env: String,
    #[serde(default)]
    pub scope_kind: String,
    #[serde(default)]
    pub scope_label: String,
    #[serde(default)]
    pub group_name: Option<String>,
    #[serde(default)]
    pub target_host_ids: Vec<i64>,
    #[serde(default)]
    pub target_kube_contexts: Vec<String>,
    #[serde(default)]
    pub target_db_ids: Vec<String>,
    #[serde(default)]
    pub target_obs_ids: Vec<String>,
    #[serde(default)]
    pub target_mq_ids: Vec<String>,
    #[serde(default)]
    pub target_http_urls: Vec<String>,
    #[serde(default)]
    pub time_window: String,
    #[serde(default)]
    pub origin: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub operator: String,
    #[serde(default)]
    pub triage_incident_id: Option<String>,
    #[serde(default)]
    pub trace_id: Option<String>,
    #[serde(default)]
    pub change_plan_id: Option<String>,
    #[serde(default)]
    pub confirmed_facts: Vec<String>,
    #[serde(default)]
    pub open_leads: Vec<String>,
    #[serde(default)]
    pub next_steps: Vec<String>,
    #[serde(default)]
    pub evidence: Vec<InvestigationEvidence>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InvestigationHandoffPreview {
    pub investigation_id: String,
    pub title: String,
    pub markdown: String,
    pub redacted_items: usize,
    pub generated_at_ms: i64,
}

fn sanitize_lines(items: &[String]) -> Vec<String> {
    items
        .iter()
        .map(|s| redact_sensitive(s.trim()))
        .filter(|s| !s.is_empty())
        .take(30)
        .collect()
}

pub fn list_investigations(store: &Store, limit: usize) -> Result<Vec<InvestigationRecord>, String> {
    let lim = limit.clamp(1, 100) as i64;
    let mut stmt = store
        .conn
        .prepare(
            "SELECT record_json FROM ops_investigations ORDER BY updated_at DESC, created_at DESC LIMIT ?1",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(params![lim], |r| r.get::<_, String>(0))
        .map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for raw in rows.flatten() {
        if let Ok(rec) = serde_json::from_str::<InvestigationRecord>(&raw) {
            out.push(rec);
        }
    }
    Ok(out)
}

pub fn get_investigation(store: &Store, id: &str) -> Result<InvestigationRecord, String> {
    let raw: String = store
        .conn
        .query_row(
            "SELECT record_json FROM ops_investigations WHERE id = ?1",
            params![id.trim()],
            |r| r.get(0),
        )
        .map_err(|e| format!("未找到排障记录「{id}」：{e}"))?;
    serde_json::from_str::<InvestigationRecord>(&raw).map_err(|e| e.to_string())
}

pub fn save_investigation(
    store: &Store,
    input: &InvestigationInput,
) -> Result<InvestigationRecord, String> {
    let clean_title = redact_sensitive(input.title.trim());
    if clean_title.is_empty() {
        return Err("排障记录标题不能为空".into());
    }
    let now = now_unix_ms();
    let id = input
        .id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| format!("inv-{}-{:08x}", now, rand_hex()));

    let existing_created = store
        .conn
        .query_row(
            "SELECT created_at FROM ops_investigations WHERE id = ?1",
            params![id],
            |r| r.get::<_, i64>(0),
        )
        .ok()
        .unwrap_or(now);

    let env_norm = if input.env.trim().eq_ignore_ascii_case("all") || input.env.trim().is_empty() {
        "all".to_string()
    } else {
        CallerAuthContext::normalize_env(&input.env).to_string()
    };

    let status = normalize_status(&input.status).to_string();
    let scope_kind = normalize_scope_kind(&input.scope_kind).to_string();
    let time_window = if input.time_window.trim().is_empty() {
        "1h".to_string()
    } else {
        input.time_window.trim().to_string()
    };

    let evidence: Vec<InvestigationEvidence> = input
        .evidence
        .iter()
        .take(40)
        .enumerate()
        .map(|(idx, ev)| InvestigationEvidence {
            id: if ev.id.trim().is_empty() {
                format!("ev-{idx}")
            } else {
                ev.id.trim().to_string()
            },
            layer: ev.layer.trim().to_string(),
            asset: redact_sensitive(ev.asset.trim()),
            summary: redact_sensitive(ev.summary.trim()),
            detail: ev
                .detail
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(redact_sensitive),
            timestamp: ev.timestamp.trim().to_string(),
            confirmed: ev.confirmed,
        })
        .collect();

    let rec = InvestigationRecord {
        id: id.clone(),
        title: clean_title,
        service_name: input.service_name.trim().to_string(),
        env: env_norm,
        scope_kind,
        scope_label: redact_sensitive(input.scope_label.trim()),
        group_name: input
            .group_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        target_host_ids: input.target_host_ids.clone(),
        target_kube_contexts: input
            .target_kube_contexts
            .iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect(),
        target_db_ids: input
            .target_db_ids
            .iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect(),
        target_obs_ids: input
            .target_obs_ids
            .iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect(),
        target_mq_ids: input
            .target_mq_ids
            .iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect(),
        target_http_urls: input
            .target_http_urls
            .iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect(),
        time_window,
        origin: if input.origin.trim().is_empty() {
            "workbench".into()
        } else {
            input.origin.trim().to_string()
        },
        status,
        operator: {
            let explicit = input.operator.trim();
            if !explicit.is_empty() {
                redact_sensitive(explicit)
            } else {
                std::env::var("USER")
                    .or_else(|_| std::env::var("USERNAME"))
                    .map(|v| redact_sensitive(v.trim()))
                    .unwrap_or_default()
            }
        },
        triage_incident_id: input
            .triage_incident_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        trace_id: input
            .trace_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        change_plan_id: input
            .change_plan_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        confirmed_facts: sanitize_lines(&input.confirmed_facts),
        open_leads: sanitize_lines(&input.open_leads),
        next_steps: sanitize_lines(&input.next_steps),
        evidence,
        created_at_ms: existing_created,
        updated_at_ms: now,
    };

    let json = serde_json::to_string(&rec).map_err(|e| e.to_string())?;
    store
        .conn
        .execute(
            "INSERT INTO ops_investigations(id, title, service_name, env, status, record_json, created_at, updated_at)
             VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
             ON CONFLICT(id) DO UPDATE SET
               title = excluded.title,
               service_name = excluded.service_name,
               env = excluded.env,
               status = excluded.status,
               record_json = excluded.record_json,
               updated_at = excluded.updated_at",
            params![
                rec.id,
                rec.title,
                rec.service_name,
                rec.env,
                rec.status,
                json,
                rec.created_at_ms,
                rec.updated_at_ms,
            ],
        )
        .map_err(|e| e.to_string())?;

    Ok(rec)
}

pub fn delete_investigation(store: &Store, id: &str) -> Result<bool, String> {
    let changed = store
        .conn
        .execute(
            "DELETE FROM ops_investigations WHERE id = ?1",
            params![id.trim()],
        )
        .map_err(|e| e.to_string())?;
    Ok(changed > 0)
}

fn load_linked_plan(store: &Store, plan_id: &str) -> Option<ChangePlan> {
    let raw: String = store
        .conn
        .query_row(
            "SELECT plan_json FROM ops_change_plans WHERE id = ?1",
            params![plan_id],
            |r| r.get(0),
        )
        .ok()?;
    serde_json::from_str::<ChangePlan>(&raw).ok()
}

/// Generate a redacted, human-reviewable Markdown handoff summary for an investigation.
/// Never auto-sends anywhere; operators preview and edit before copying or sharing.
pub fn build_investigation_handoff(
    store: &Store,
    id: &str,
) -> Result<InvestigationHandoffPreview, String> {
    let rec = get_investigation(store, id)?;
    let mut raw_md = String::new();
    raw_md.push_str(&format!("# {}\n\n", rec.title));
    raw_md.push_str(&format!(
        "- **Service**: {}\n- **Environment**: {}\n- **Status**: {}\n- **Operator**: {}\n- **Scope**: {} ({})\n- **Window**: {}\n",
        if rec.service_name.is_empty() { "-" } else { &rec.service_name },
        rec.env.to_uppercase(),
        rec.status,
        if rec.operator.trim().is_empty() { "-" } else { rec.operator.trim() },
        rec.scope_kind,
        if rec.scope_label.is_empty() { "-" } else { &rec.scope_label },
        rec.time_window,
    ));
    if let Some(ref tid) = rec.trace_id {
        raw_md.push_str(&format!("- **Trace ID**: `{tid}`\n"));
    }
    if !rec.target_obs_ids.is_empty() {
        raw_md.push_str(&format!(
            "- **Observability Targets**: {}\n",
            rec.target_obs_ids.join(", ")
        ));
    }
    if !rec.target_mq_ids.is_empty() {
        raw_md.push_str(&format!("- **MQ Targets**: {}\n", rec.target_mq_ids.join(", ")));
    }
    if !rec.target_http_urls.is_empty() {
        raw_md.push_str(&format!(
            "- **HTTP Targets**: {}\n",
            rec.target_http_urls.join(", ")
        ));
    }

    raw_md.push_str("\n## Confirmed Facts\n");
    if rec.confirmed_facts.is_empty() {
        raw_md.push_str("- (none recorded yet)\n");
    } else {
        for f in &rec.confirmed_facts {
            raw_md.push_str(&format!("- {f}\n"));
        }
    }

    raw_md.push_str("\n## Open Leads\n");
    if rec.open_leads.is_empty() {
        raw_md.push_str("- (none)\n");
    } else {
        for l in &rec.open_leads {
            raw_md.push_str(&format!("- {l}\n"));
        }
    }

    if !rec.evidence.is_empty() {
        raw_md.push_str("\n## Evidence\n");
        for ev in rec.evidence.iter().take(15) {
            raw_md.push_str(&format!("- [{} / {}] {}", ev.layer, ev.asset, ev.summary));
            if let Some(ref detail) = ev.detail {
                raw_md.push_str(&format!(" — {detail}"));
            }
            raw_md.push('\n');
        }
    }

    if let Some(ref pid) = rec.change_plan_id {
        raw_md.push_str("\n## Linked Change Plan\n");
        if let Some(plan) = load_linked_plan(store, pid) {
            raw_md.push_str(&format!(
                "- **Plan**: {} (`{}`)\n- **State**: `{}`\n- **Targets**: {} hosts (deployed: {}, failed: {})\n",
                plan.title,
                plan.id,
                plan.state,
                plan.targets.len(),
                plan.deployed_host_ids.len(),
                plan.failed_deploy_host_ids.len(),
            ));
            if let Some(ref v) = plan.last_verify {
                raw_md.push_str(&format!(
                    "- **Last Verification**: {} ({})\n",
                    if v.passed { "PASSED" } else { "FAILED/OBSERVING" },
                    v.summary,
                ));
            }
        } else {
            raw_md.push_str(&format!("- Plan ID: `{pid}`\n"));
        }
    }

    raw_md.push_str("\n## Next Steps\n");
    if rec.next_steps.is_empty() {
        if rec.status == "no_change_needed" {
            raw_md.push_str("- Closed as no change needed; continue routine monitoring.\n");
        } else {
            raw_md.push_str("- Review open leads and confirm remediation or closure.\n");
        }
    } else {
        for step in &rec.next_steps {
            raw_md.push_str(&format!("- {step}\n"));
        }
    }

    let redacted = redact_sensitive(&raw_md);
    let redacted_items = redacted.matches("[REDACTED").count();

    Ok(InvestigationHandoffPreview {
        investigation_id: rec.id,
        title: rec.title,
        markdown: redacted,
        redacted_items,
        generated_at_ms: now_unix_ms(),
    })
}
