use super::*;
use rusqlite::params;
use std::sync::atomic::{AtomicU64, Ordering};

fn next_sched_id(prefix: &str) -> String {
    static SEQ: AtomicU64 = AtomicU64::new(1);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    format!("{prefix}-{now:x}-{}", SEQ.fetch_add(1, Ordering::Relaxed))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScheduledJobRow {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    pub schedule_kind: String,
    pub schedule_expr: String,
    pub catch_up_on_wake: bool,
    pub expires_at: Option<i64>,
    pub target_kind: String,
    pub target_ids: Vec<String>,
    pub action_kind: String,
    pub action_payload: serde_json::Value,
    pub notify_policy: String,
    pub ai_summary: bool,
    pub webhook_ids: Vec<String>,
    #[serde(default = "default_consecutive_threshold")]
    pub consecutive_threshold: i64,
    #[serde(default)]
    pub cooldown_secs: i64,
    #[serde(default)]
    pub consecutive_anomalies: i64,
    #[serde(default)]
    pub last_alert_at: Option<i64>,
    #[serde(default = "default_true_flag")]
    pub notify_on_recovery: bool,
    #[serde(default)]
    pub quiet_hours_start: Option<String>,
    #[serde(default)]
    pub quiet_hours_end: Option<String>,
    pub last_run_at: Option<i64>,
    pub next_run_at: Option<i64>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScheduledJobInput {
    #[serde(default)]
    pub id: Option<String>,
    pub name: String,
    #[serde(default = "default_true_flag")]
    pub enabled: bool,
    pub schedule_kind: String,
    pub schedule_expr: String,
    #[serde(default = "default_true_flag")]
    pub catch_up_on_wake: bool,
    #[serde(default)]
    pub expires_at: Option<i64>,
    pub target_kind: String,
    #[serde(default)]
    pub target_ids: Vec<String>,
    pub action_kind: String,
    #[serde(default)]
    pub action_payload: serde_json::Value,
    #[serde(default = "default_notify_policy")]
    pub notify_policy: String,
    #[serde(default)]
    pub ai_summary: bool,
    #[serde(default)]
    pub webhook_ids: Vec<String>,
    #[serde(default = "default_consecutive_threshold")]
    pub consecutive_threshold: i64,
    #[serde(default)]
    pub cooldown_secs: i64,
    #[serde(default = "default_true_flag")]
    pub notify_on_recovery: bool,
    #[serde(default)]
    pub quiet_hours_start: Option<String>,
    #[serde(default)]
    pub quiet_hours_end: Option<String>,
}

fn default_true_flag() -> bool {
    true
}
fn default_notify_policy() -> String {
    "on_anomaly".into()
}
fn default_consecutive_threshold() -> i64 {
    1
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScheduledMetricSnapshot {
    pub id: i64,
    pub job_id: String,
    pub target_key: String,
    pub target_label: String,
    pub kind: String,
    pub sampled_at: i64,
    pub disk_pct: Option<f64>,
    pub mem_pct: Option<f64>,
    pub load_ratio: Option<f64>,
    pub kube_score: Option<i64>,
    pub status: String,
}

#[derive(Debug, Clone)]
pub struct NewMetricSnapshot {
    pub job_id: String,
    pub target_key: String,
    pub target_label: String,
    pub kind: String,
    pub sampled_at: i64,
    pub disk_pct: Option<f64>,
    pub mem_pct: Option<f64>,
    pub load_ratio: Option<f64>,
    pub kube_score: Option<i64>,
    pub status: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScheduledRunRow {
    pub id: String,
    pub job_id: String,
    pub job_name: String,
    pub trigger_kind: String,
    pub status: String,
    pub summary: String,
    pub detail_json: String,
    pub ai_summary_text: Option<String>,
    pub started_at: i64,
    pub finished_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WebhookChannelRow {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub enabled: bool,
    pub created_at: String,
    #[serde(default)]
    pub custom_template: String,
    #[serde(default)]
    pub custom_headers: std::collections::BTreeMap<String, String>,
    #[serde(default)]
    pub extra_config: serde_json::Value,
}

impl Store {
    pub fn ensure_scheduler_v2_schema(&self) -> Result<(), String> {
        for (col, def) in [
            ("consecutive_threshold", "INTEGER NOT NULL DEFAULT 1"),
            ("cooldown_secs", "INTEGER NOT NULL DEFAULT 0"),
            ("consecutive_anomalies", "INTEGER NOT NULL DEFAULT 0"),
            ("last_alert_at", "INTEGER"),
            ("notify_on_recovery", "INTEGER NOT NULL DEFAULT 1"),
            ("quiet_hours_start", "TEXT"),
            ("quiet_hours_end", "TEXT"),
        ] {
            let has: bool = self
                .conn
                .prepare("SELECT 1 FROM pragma_table_info('scheduled_jobs') WHERE name=?1")
                .map_err(|e| e.to_string())?
                .exists([col])
                .map_err(|e| e.to_string())?;
            if !has {
                self.conn
                    .execute(
                        &format!("ALTER TABLE scheduled_jobs ADD COLUMN {col} {def}"),
                        [],
                    )
                    .map_err(|e| e.to_string())?;
            }
        }
        for (col, def) in [
            ("custom_template", "TEXT NOT NULL DEFAULT ''"),
            ("custom_headers_json", "TEXT NOT NULL DEFAULT '{}'"),
            ("extra_config_json", "TEXT NOT NULL DEFAULT '{}'"),
        ] {
            let has: bool = self
                .conn
                .prepare("SELECT 1 FROM pragma_table_info('webhook_channels') WHERE name=?1")
                .map_err(|e| e.to_string())?
                .exists([col])
                .map_err(|e| e.to_string())?;
            if !has {
                self.conn
                    .execute(
                        &format!("ALTER TABLE webhook_channels ADD COLUMN {col} {def}"),
                        [],
                    )
                    .map_err(|e| e.to_string())?;
            }
        }
        self.conn
            .execute_batch(
                "CREATE TABLE IF NOT EXISTS scheduled_metric_snapshots(
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    job_id TEXT NOT NULL,
                    target_key TEXT NOT NULL,
                    target_label TEXT NOT NULL,
                    kind TEXT NOT NULL,
                    sampled_at INTEGER NOT NULL,
                    disk_pct REAL,
                    mem_pct REAL,
                    load_ratio REAL,
                    kube_score INTEGER,
                    status TEXT NOT NULL DEFAULT 'ok'
                );
                CREATE INDEX IF NOT EXISTS sched_metrics_job_time
                    ON scheduled_metric_snapshots(job_id, sampled_at DESC);
                CREATE INDEX IF NOT EXISTS sched_metrics_target_time
                    ON scheduled_metric_snapshots(target_key, sampled_at DESC);
                CREATE INDEX IF NOT EXISTS sched_metrics_sampled_at
                    ON scheduled_metric_snapshots(sampled_at DESC);",
            )
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    fn row_to_job(r: &rusqlite::Row<'_>) -> rusqlite::Result<ScheduledJobRow> {
        let target_raw: String = r.get(8)?;
        let payload_raw: String = r.get(10)?;
        let webhooks_raw: String = r.get(13)?;
        Ok(ScheduledJobRow {
            id: r.get(0)?,
            name: r.get(1)?,
            enabled: r.get::<_, i64>(2)? != 0,
            schedule_kind: r.get(3)?,
            schedule_expr: r.get(4)?,
            catch_up_on_wake: r.get::<_, i64>(5)? != 0,
            expires_at: r.get(6)?,
            target_kind: r.get(7)?,
            target_ids: serde_json::from_str(&target_raw).unwrap_or_default(),
            action_kind: r.get(9)?,
            action_payload: serde_json::from_str(&payload_raw).unwrap_or_else(|_| serde_json::json!({})),
            notify_policy: r.get(11)?,
            ai_summary: r.get::<_, i64>(12)? != 0,
            webhook_ids: serde_json::from_str(&webhooks_raw).unwrap_or_default(),
            last_run_at: r.get(14)?,
            next_run_at: r.get(15)?,
            created_at: r.get(16)?,
            updated_at: r.get(17)?,
            consecutive_threshold: r.get::<_, i64>(18)?.clamp(1, 20),
            cooldown_secs: r.get::<_, i64>(19)?.clamp(0, 604_800),
            consecutive_anomalies: r.get::<_, i64>(20)?.max(0),
            last_alert_at: r.get(21)?,
            notify_on_recovery: r.get::<_, i64>(22)? != 0,
            quiet_hours_start: r.get(23)?,
            quiet_hours_end: r.get(24)?,
        })
    }

    pub fn scheduled_jobs_list(&self) -> Result<Vec<ScheduledJobRow>, String> {
        let mut st = self
            .conn
            .prepare(
                "SELECT id,name,enabled,schedule_kind,schedule_expr,catch_up_on_wake,expires_at,
                        target_kind,target_ids_json,action_kind,action_payload_json,notify_policy,
                        ai_summary,webhook_ids_json,last_run_at,next_run_at,created_at,updated_at,
                        consecutive_threshold,cooldown_secs,consecutive_anomalies,last_alert_at,
                        notify_on_recovery,quiet_hours_start,quiet_hours_end
                 FROM scheduled_jobs ORDER BY created_at DESC, id DESC",
            )
            .map_err(|e| e.to_string())?;
        let rows = st.query_map([], Self::row_to_job).map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())
    }

    pub fn scheduled_job_get(&self, id: &str) -> Result<Option<ScheduledJobRow>, String> {
        use rusqlite::OptionalExtension;
        self.conn
            .query_row(
                "SELECT id,name,enabled,schedule_kind,schedule_expr,catch_up_on_wake,expires_at,
                        target_kind,target_ids_json,action_kind,action_payload_json,notify_policy,
                        ai_summary,webhook_ids_json,last_run_at,next_run_at,created_at,updated_at,
                        consecutive_threshold,cooldown_secs,consecutive_anomalies,last_alert_at,
                        notify_on_recovery,quiet_hours_start,quiet_hours_end
                 FROM scheduled_jobs WHERE id=?1",
                [id],
                Self::row_to_job,
            )
            .optional()
            .map_err(|e| e.to_string())
    }

    pub fn scheduled_last_run_status(&self, job_id: &str) -> Result<Option<String>, String> {
        use rusqlite::OptionalExtension;
        self.conn
            .query_row(
                "SELECT status FROM scheduled_runs WHERE job_id=?1 ORDER BY started_at DESC LIMIT 1",
                [job_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| e.to_string())
    }

    pub fn scheduled_job_save(
        &self,
        input: &ScheduledJobInput,
        next_run_at: Option<i64>,
    ) -> Result<ScheduledJobRow, String> {
        let name: String = input.name.trim().chars().take(120).collect();
        if name.is_empty() {
            return Err("计划任务名称不能为空。".into());
        }
        let id = input
            .id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty() && s.len() <= 80)
            .map(str::to_owned)
            .unwrap_or_else(|| next_sched_id("job"));
        let target_ids_json = serde_json::to_string(&input.target_ids).map_err(|e| e.to_string())?;
        let action_payload_json = serde_json::to_string(&input.action_payload).map_err(|e| e.to_string())?;
        let webhook_ids_json = serde_json::to_string(&input.webhook_ids).map_err(|e| e.to_string())?;
        let threshold = input.consecutive_threshold.clamp(1, 20);
        let cooldown = input.cooldown_secs.clamp(0, 604_800);
        let q_start = input
            .quiet_hours_start
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let q_end = input
            .quiet_hours_end
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);

        self.conn
            .execute(
                "INSERT INTO scheduled_jobs(
                    id,name,enabled,schedule_kind,schedule_expr,catch_up_on_wake,expires_at,
                    target_kind,target_ids_json,action_kind,action_payload_json,notify_policy,
                    ai_summary,webhook_ids_json,next_run_at,consecutive_threshold,cooldown_secs,
                    notify_on_recovery,quiet_hours_start,quiet_hours_end,updated_at
                 ) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,datetime('now'))
                 ON CONFLICT(id) DO UPDATE SET
                    name=excluded.name,
                    enabled=excluded.enabled,
                    schedule_kind=excluded.schedule_kind,
                    schedule_expr=excluded.schedule_expr,
                    catch_up_on_wake=excluded.catch_up_on_wake,
                    expires_at=excluded.expires_at,
                    target_kind=excluded.target_kind,
                    target_ids_json=excluded.target_ids_json,
                    action_kind=excluded.action_kind,
                    action_payload_json=excluded.action_payload_json,
                    notify_policy=excluded.notify_policy,
                    ai_summary=excluded.ai_summary,
                    webhook_ids_json=excluded.webhook_ids_json,
                    next_run_at=excluded.next_run_at,
                    consecutive_threshold=excluded.consecutive_threshold,
                    cooldown_secs=excluded.cooldown_secs,
                    notify_on_recovery=excluded.notify_on_recovery,
                    quiet_hours_start=excluded.quiet_hours_start,
                    quiet_hours_end=excluded.quiet_hours_end,
                    updated_at=datetime('now')",
                params![
                    id,
                    name,
                    i64::from(input.enabled),
                    input.schedule_kind.trim(),
                    input.schedule_expr.trim(),
                    i64::from(input.catch_up_on_wake),
                    input.expires_at,
                    input.target_kind.trim(),
                    target_ids_json,
                    input.action_kind.trim(),
                    action_payload_json,
                    input.notify_policy.trim(),
                    i64::from(input.ai_summary),
                    webhook_ids_json,
                    next_run_at,
                    threshold,
                    cooldown,
                    i64::from(input.notify_on_recovery),
                    q_start,
                    q_end,
                ],
            )
            .map_err(|e| e.to_string())?;
        self.scheduled_job_get(&id)?
            .ok_or_else(|| "保存计划任务后未能读取记录".into())
    }

    pub fn scheduled_job_delete(&self, id: &str) -> Result<bool, String> {
        let trimmed = id.trim();
        let changed = self
            .conn
            .execute("DELETE FROM scheduled_jobs WHERE id=?1", [trimmed])
            .map_err(|e| e.to_string())?;
        if changed > 0 {
            let _ = self
                .conn
                .execute("DELETE FROM scheduled_metric_snapshots WHERE job_id=?1", [trimmed]);
        }
        Ok(changed > 0)
    }

    pub fn scheduled_job_update_alert_state(
        &self,
        id: &str,
        consecutive_anomalies: i64,
        last_alert_at: Option<i64>,
    ) -> Result<(), String> {
        self.conn
            .execute(
                "UPDATE scheduled_jobs
                 SET consecutive_anomalies=?2, last_alert_at=?3, updated_at=datetime('now')
                 WHERE id=?1",
                params![id, consecutive_anomalies.max(0), last_alert_at],
            )
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn scheduled_metric_snapshot_add(
        &self,
        snap: &NewMetricSnapshot,
    ) -> Result<ScheduledMetricSnapshot, String> {
        self.conn
            .execute(
                "INSERT INTO scheduled_metric_snapshots(
                    job_id,target_key,target_label,kind,sampled_at,
                    disk_pct,mem_pct,load_ratio,kube_score,status
                 ) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
                params![
                    snap.job_id,
                    snap.target_key,
                    snap.target_label,
                    snap.kind,
                    snap.sampled_at,
                    snap.disk_pct,
                    snap.mem_pct,
                    snap.load_ratio,
                    snap.kube_score,
                    snap.status,
                ],
            )
            .map_err(|e| e.to_string())?;
        let id = self.conn.last_insert_rowid();
        let prune_cutoff = snap.sampled_at.saturating_sub(7 * 86_400);
        let _ = self.conn.execute(
            "DELETE FROM scheduled_metric_snapshots WHERE sampled_at < ?1",
            [prune_cutoff],
        );
        Ok(ScheduledMetricSnapshot {
            id,
            job_id: snap.job_id.clone(),
            target_key: snap.target_key.clone(),
            target_label: snap.target_label.clone(),
            kind: snap.kind.clone(),
            sampled_at: snap.sampled_at,
            disk_pct: snap.disk_pct,
            mem_pct: snap.mem_pct,
            load_ratio: snap.load_ratio,
            kube_score: snap.kube_score,
            status: snap.status.clone(),
        })
    }

    pub fn scheduled_metric_snapshots_list(
        &self,
        job_id: Option<&str>,
        days: i64,
        limit: usize,
    ) -> Result<Vec<ScheduledMetricSnapshot>, String> {
        let clamped_days = days.clamp(1, 7);
        let cap = limit.clamp(1, 2000) as i64;
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        let cutoff = now.saturating_sub(clamped_days * 86_400);
        let map_row = |r: &rusqlite::Row<'_>| {
            Ok(ScheduledMetricSnapshot {
                id: r.get(0)?,
                job_id: r.get(1)?,
                target_key: r.get(2)?,
                target_label: r.get(3)?,
                kind: r.get(4)?,
                sampled_at: r.get(5)?,
                disk_pct: r.get(6)?,
                mem_pct: r.get(7)?,
                load_ratio: r.get(8)?,
                kube_score: r.get(9)?,
                status: r.get(10)?,
            })
        };
        let mut out = if let Some(jid) = job_id.filter(|s| !s.trim().is_empty()) {
            let mut st = self
                .conn
                .prepare(
                    "SELECT id,job_id,target_key,target_label,kind,sampled_at,
                            disk_pct,mem_pct,load_ratio,kube_score,status
                     FROM scheduled_metric_snapshots
                     WHERE job_id=?1 AND sampled_at>=?2
                     ORDER BY sampled_at DESC, id DESC LIMIT ?3",
                )
                .map_err(|e| e.to_string())?;
            let rows = st
                .query_map(params![jid.trim(), cutoff, cap], map_row)
                .map_err(|e| e.to_string())?;
            rows.collect::<Result<Vec<_>, _>>()
                .map_err(|e| e.to_string())?
        } else {
            let mut st = self
                .conn
                .prepare(
                    "SELECT id,job_id,target_key,target_label,kind,sampled_at,
                            disk_pct,mem_pct,load_ratio,kube_score,status
                     FROM scheduled_metric_snapshots
                     WHERE sampled_at>=?1
                     ORDER BY sampled_at DESC, id DESC LIMIT ?2",
                )
                .map_err(|e| e.to_string())?;
            let rows = st
                .query_map(params![cutoff, cap], map_row)
                .map_err(|e| e.to_string())?;
            rows.collect::<Result<Vec<_>, _>>()
                .map_err(|e| e.to_string())?
        };
        out.reverse();
        Ok(out)
    }

    pub fn scheduled_job_update_state(
        &self,
        id: &str,
        enabled: Option<bool>,
        last_run_at: Option<i64>,
        next_run_at: Option<i64>,
    ) -> Result<(), String> {
        if let Some(en) = enabled {
            self.conn
                .execute(
                    "UPDATE scheduled_jobs SET enabled=?2, next_run_at=?3, updated_at=datetime('now') WHERE id=?1",
                    params![id, i64::from(en), next_run_at],
                )
                .map_err(|e| e.to_string())?;
        } else {
            self.conn
                .execute(
                    "UPDATE scheduled_jobs SET last_run_at=COALESCE(?2, last_run_at), next_run_at=?3, updated_at=datetime('now') WHERE id=?1",
                    params![id, last_run_at, next_run_at],
                )
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn scheduled_run_insert(
        &self,
        job_id: &str,
        job_name: &str,
        trigger_kind: &str,
        status: &str,
        summary: &str,
        detail_json: &str,
        ai_summary_text: Option<&str>,
        started_at: i64,
        finished_at: i64,
    ) -> Result<ScheduledRunRow, String> {
        let id = next_sched_id("run");
        let safe_summary = crate::redact::redact_sensitive(summary);
        let safe_detail = crate::redact::redact_sensitive(detail_json);
        let safe_ai = ai_summary_text.map(crate::redact::redact_sensitive);
        self.conn
            .execute(
                "INSERT INTO scheduled_runs(id,job_id,job_name,trigger_kind,status,summary,detail_json,ai_summary_text,started_at,finished_at)
                 VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
                params![
                    id,
                    job_id,
                    job_name,
                    trigger_kind,
                    status,
                    safe_summary,
                    safe_detail,
                    safe_ai,
                    started_at,
                    finished_at
                ],
            )
            .map_err(|e| e.to_string())?;
        // Keep last 500 run records to bound DB growth.
        let _ = self.conn.execute(
            "DELETE FROM scheduled_runs WHERE id NOT IN (SELECT id FROM scheduled_runs ORDER BY started_at DESC LIMIT 500)",
            [],
        );
        Ok(ScheduledRunRow {
            id,
            job_id: job_id.to_string(),
            job_name: job_name.to_string(),
            trigger_kind: trigger_kind.to_string(),
            status: status.to_string(),
            summary: safe_summary,
            detail_json: safe_detail,
            ai_summary_text: safe_ai,
            started_at,
            finished_at,
        })
    }

    pub fn scheduled_runs_list(
        &self,
        job_id: Option<&str>,
        limit: usize,
    ) -> Result<Vec<ScheduledRunRow>, String> {
        let cap = limit.clamp(1, 200) as i64;
        let map_row = |r: &rusqlite::Row<'_>| {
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
        };
        if let Some(jid) = job_id.filter(|s| !s.trim().is_empty()) {
            let mut st = self
                .conn
                .prepare(
                    "SELECT id,job_id,job_name,trigger_kind,status,summary,detail_json,ai_summary_text,started_at,finished_at
                     FROM scheduled_runs WHERE job_id=?1 ORDER BY started_at DESC LIMIT ?2",
                )
                .map_err(|e| e.to_string())?;
            let rows = st.query_map(params![jid, cap], map_row).map_err(|e| e.to_string())?;
            rows.collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())
        } else {
            let mut st = self
                .conn
                .prepare(
                    "SELECT id,job_id,job_name,trigger_kind,status,summary,detail_json,ai_summary_text,started_at,finished_at
                     FROM scheduled_runs ORDER BY started_at DESC LIMIT ?1",
                )
                .map_err(|e| e.to_string())?;
            let rows = st.query_map([cap], map_row).map_err(|e| e.to_string())?;
            rows.collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())
        }
    }

    pub fn scheduled_runs_clear(&self, job_id: Option<&str>) -> Result<(), String> {
        if let Some(jid) = job_id.filter(|s| !s.trim().is_empty()) {
            self.conn
                .execute("DELETE FROM scheduled_runs WHERE job_id=?1", [jid])
                .map_err(|e| e.to_string())?;
        } else {
            self.conn
                .execute("DELETE FROM scheduled_runs", [])
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    fn row_to_webhook(r: &rusqlite::Row<'_>) -> rusqlite::Result<WebhookChannelRow> {
        let headers_raw: String = r.get(6)?;
        let extra_raw: String = r.get(7)?;
        Ok(WebhookChannelRow {
            id: r.get(0)?,
            name: r.get(1)?,
            kind: r.get(2)?,
            enabled: r.get::<_, i64>(3)? != 0,
            created_at: r.get(4)?,
            custom_template: r.get(5)?,
            custom_headers: serde_json::from_str(&headers_raw).unwrap_or_default(),
            extra_config: serde_json::from_str(&extra_raw).unwrap_or_else(|_| serde_json::json!({})),
        })
    }

    pub fn webhook_channels_list(&self) -> Result<Vec<WebhookChannelRow>, String> {
        let mut st = self
            .conn
            .prepare(
                "SELECT id,name,kind,enabled,created_at,custom_template,custom_headers_json,extra_config_json
                 FROM webhook_channels ORDER BY created_at DESC, id DESC",
            )
            .map_err(|e| e.to_string())?;
        let rows = st
            .query_map([], Self::row_to_webhook)
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())
    }

    pub fn webhook_channel_get(&self, id: &str) -> Result<Option<WebhookChannelRow>, String> {
        use rusqlite::OptionalExtension;
        self.conn
            .query_row(
                "SELECT id,name,kind,enabled,created_at,custom_template,custom_headers_json,extra_config_json
                 FROM webhook_channels WHERE id=?1",
                [id],
                Self::row_to_webhook,
            )
            .optional()
            .map_err(|e| e.to_string())
    }

    pub fn webhook_channel_save(
        &self,
        id: Option<&str>,
        name: &str,
        kind: &str,
        enabled: bool,
    ) -> Result<WebhookChannelRow, String> {
        self.webhook_channel_save_ext(
            id,
            name,
            kind,
            enabled,
            "",
            &std::collections::BTreeMap::new(),
            &serde_json::json!({}),
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn webhook_channel_save_ext(
        &self,
        id: Option<&str>,
        name: &str,
        kind: &str,
        enabled: bool,
        custom_template: &str,
        custom_headers: &std::collections::BTreeMap<String, String>,
        extra_config: &serde_json::Value,
    ) -> Result<WebhookChannelRow, String> {
        let clean_name: String = name.trim().chars().take(80).collect();
        if clean_name.is_empty() {
            return Err("通知渠道名称不能为空。".into());
        }
        if !matches!(
            kind,
            "feishu"
                | "dingtalk"
                | "wecom"
                | "slack"
                | "pagerduty"
                | "discord"
                | "teams"
                | "telegram"
                | "custom"
                | "generic"
        ) {
            return Err("不支持的 Webhook 类型。".into());
        }
        if custom_template.len() > 16_384 {
            return Err("自定义模板超过 16 KiB 限制。".into());
        }
        let cid = id
            .map(str::trim)
            .filter(|s| !s.is_empty() && s.len() <= 80)
            .map(str::to_owned)
            .unwrap_or_else(|| next_sched_id("wh"));
        let headers_json = serde_json::to_string(custom_headers).map_err(|e| e.to_string())?;
        let extra_json = serde_json::to_string(extra_config).map_err(|e| e.to_string())?;
        self.conn
            .execute(
                "INSERT INTO webhook_channels(id,name,kind,enabled,custom_template,custom_headers_json,extra_config_json)
                 VALUES(?1,?2,?3,?4,?5,?6,?7)
                 ON CONFLICT(id) DO UPDATE SET
                   name=excluded.name,
                   kind=excluded.kind,
                   enabled=excluded.enabled,
                   custom_template=excluded.custom_template,
                   custom_headers_json=excluded.custom_headers_json,
                   extra_config_json=excluded.extra_config_json",
                params![
                    cid,
                    clean_name,
                    kind,
                    i64::from(enabled),
                    custom_template,
                    headers_json,
                    extra_json,
                ],
            )
            .map_err(|e| e.to_string())?;
        self.conn
            .query_row(
                "SELECT id,name,kind,enabled,created_at,custom_template,custom_headers_json,extra_config_json
                 FROM webhook_channels WHERE id=?1",
                [&cid],
                Self::row_to_webhook,
            )
            .map_err(|e| e.to_string())
    }

    pub fn webhook_channel_delete(&self, id: &str) -> Result<bool, String> {
        let target = id.trim();
        let changed = self
            .conn
            .execute("DELETE FROM webhook_channels WHERE id=?1", [target])
            .map_err(|e| e.to_string())?;
        if changed > 0 {
            if let Ok(jobs) = self.scheduled_jobs_list() {
                for job in jobs {
                    if job.webhook_ids.iter().any(|w| w == target) {
                        let filtered: Vec<String> = job
                            .webhook_ids
                            .into_iter()
                            .filter(|w| w != target)
                            .collect();
                        if let Ok(json_str) = serde_json::to_string(&filtered) {
                            let _ = self.conn.execute(
                                "UPDATE scheduled_jobs SET webhook_ids_json=?2, updated_at=datetime('now') WHERE id=?1",
                                params![job.id, json_str],
                            );
                        }
                    }
                }
            }
        }
        Ok(changed > 0)
    }
}
