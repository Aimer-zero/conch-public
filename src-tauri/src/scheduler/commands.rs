//! Tauri IPC commands for the scheduled inspection engine.

use super::{
    cron, execute_job, notify, now_unix_secs, templates, validate_job_input,
    validate_runbook_job_in_store, webhook_extra_secret_key, webhook_secret_key, SchedulerState,
    TrayPrefs, TRAY_MINIMIZE_SETTING_KEY,
};
use crate::{
    secrets,
    store::{
        ScheduledJobInput, ScheduledJobRow, ScheduledMetricSnapshot, ScheduledRunRow, Store,
        WebhookChannelRow,
    },
};
use std::sync::{atomic::Ordering, Mutex};
use tauri::{AppHandle, Manager, State};

#[tauri::command]
pub fn scheduler_jobs_list(state: State<'_, Mutex<Store>>) -> Result<Vec<ScheduledJobRow>, String> {
    let store = state.lock().map_err(|e| e.to_string())?;
    store.scheduled_jobs_list()
}

#[tauri::command]
pub fn scheduler_job_save(
    state: State<'_, Mutex<Store>>,
    input: ScheduledJobInput,
) -> Result<ScheduledJobRow, String> {
    validate_job_input(&input)?;
    let next_run = if input.enabled {
        Some(cron::compute_next_run(
            input.schedule_kind.trim(),
            input.schedule_expr.trim(),
            now_unix_secs(),
        )?)
    } else {
        None
    };
    let store = state.lock().map_err(|e| e.to_string())?;
    if input.action_kind.trim() == "runbook" {
        validate_runbook_job_in_store(&store, &input)?;
    }
    store.scheduled_job_save(&input, next_run)
}

#[tauri::command]
pub fn scheduler_job_delete(state: State<'_, Mutex<Store>>, id: String) -> Result<bool, String> {
    let store = state.lock().map_err(|e| e.to_string())?;
    store.scheduled_job_delete(&id)
}

#[tauri::command]
pub fn scheduler_job_toggle(
    state: State<'_, Mutex<Store>>,
    id: String,
    enabled: bool,
) -> Result<ScheduledJobRow, String> {
    let store = state.lock().map_err(|e| e.to_string())?;
    let job = store
        .scheduled_job_get(&id)?
        .ok_or_else(|| "计划任务不存在。".to_string())?;
    if enabled && super::actions::job_has_invalidated_targets(&job) {
        return Err("原指定巡检目标已删除或失效，请先编辑任务重新选择目标后再启用。".to_string());
    }
    let next_run = if enabled {
        Some(cron::compute_next_run(
            &job.schedule_kind,
            &job.schedule_expr,
            now_unix_secs(),
        )?)
    } else {
        None
    };
    store.scheduled_job_update_state(&id, Some(enabled), None, next_run)?;
    store
        .scheduled_job_get(&id)?
        .ok_or_else(|| "更新计划任务失败。".to_string())
}

#[tauri::command]
pub async fn scheduler_job_run_now(
    app: AppHandle,
    id: String,
) -> Result<ScheduledRunRow, String> {
    let job = {
        let store_state = app.state::<Mutex<Store>>();
        let store = store_state.lock().map_err(|e| e.to_string())?;
        store
            .scheduled_job_get(&id)?
            .ok_or_else(|| "计划任务不存在。".to_string())?
    };
    if super::actions::job_has_invalidated_targets(&job) {
        return Err("原指定巡检目标已删除或失效，无法立即运行，请先编辑任务重新选择目标。".to_string());
    }
    execute_job(&app, job, "manual").await
}

#[tauri::command]
pub fn scheduler_runs_list(
    state: State<'_, Mutex<Store>>,
    job_id: Option<String>,
    limit: Option<usize>,
) -> Result<Vec<ScheduledRunRow>, String> {
    let store = state.lock().map_err(|e| e.to_string())?;
    store.scheduled_runs_list(job_id.as_deref(), limit.unwrap_or(50))
}

#[tauri::command]
pub fn scheduler_runs_clear(
    state: State<'_, Mutex<Store>>,
    job_id: Option<String>,
) -> Result<(), String> {
    let store = state.lock().map_err(|e| e.to_string())?;
    store.scheduled_runs_clear(job_id.as_deref())
}

#[tauri::command]
pub fn scheduler_webhooks_list(
    state: State<'_, Mutex<Store>>,
) -> Result<Vec<WebhookChannelRow>, String> {
    let store = state.lock().map_err(|e| e.to_string())?;
    store.webhook_channels_list()
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn scheduler_webhook_save(
    state: State<'_, Mutex<Store>>,
    id: Option<String>,
    name: String,
    kind: String,
    url: Option<String>,
    enabled: bool,
    custom_template: Option<String>,
    custom_headers: Option<std::collections::BTreeMap<String, String>>,
    extra_config: Option<serde_json::Value>,
    hmac_secret: Option<String>,
    routing_key: Option<String>,
) -> Result<WebhookChannelRow, String> {
    let mut clean_url = url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(notify::validate_webhook_url)
        .transpose()?;
    let clean_secret = routing_key
        .or(hmac_secret)
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);

    let requested_id = id.as_deref().map(str::trim).filter(|s| !s.is_empty());

    let (row, is_new) = {
        let store = state.lock().map_err(|e| e.to_string())?;
        let existing = match requested_id {
            Some(cid) => store.webhook_channel_get(cid)?,
            None => None,
        };
        let is_new = existing.is_none();
        if is_new && clean_url.is_none() {
            if kind == "pagerduty" {
                clean_url = Some("https://events.pagerduty.com/v2/enqueue".to_string());
            } else {
                return Err("新建通知渠道必须提供 Webhook URL。".into());
            }
        }
        let headers_map = custom_headers
            .or_else(|| existing.as_ref().map(|e| e.custom_headers.clone()))
            .unwrap_or_default();
        notify::validate_custom_headers(&headers_map)?;
        let template_str = custom_template
            .or_else(|| existing.as_ref().map(|e| e.custom_template.clone()))
            .unwrap_or_default();
        let extra_val = extra_config
            .or_else(|| existing.as_ref().map(|e| e.extra_config.clone()))
            .unwrap_or_else(|| serde_json::json!({}));
        let saved = store.webhook_channel_save_ext(
            existing.as_ref().map(|e| e.id.as_str()),
            &name,
            &kind,
            enabled,
            &template_str,
            &headers_map,
            &extra_val,
        )?;
        (saved, is_new)
    };
    if let Some(u) = clean_url {
        let key = webhook_secret_key(&row.id);
        let write_res = tokio::task::spawn_blocking(move || secrets::set(&key, &u))
            .await
            .map_err(|e| e.to_string())?;
        if let Err(err) = write_res {
            if is_new {
                if let Ok(store) = state.lock() {
                    let _ = store.webhook_channel_delete(&row.id);
                }
            }
            return Err(err);
        }
    }
    if let Some(sec) = clean_secret {
        let key = webhook_extra_secret_key(&row.id);
        tokio::task::spawn_blocking(move || secrets::set(&key, &sec))
            .await
            .map_err(|e| e.to_string())??;
    }
    Ok(row)
}

#[tauri::command]
pub async fn scheduler_webhook_delete(
    state: State<'_, Mutex<Store>>,
    id: String,
) -> Result<bool, String> {
    let deleted = {
        let store = state.lock().map_err(|e| e.to_string())?;
        store.webhook_channel_delete(&id)?
    };
    let url_key = webhook_secret_key(id.trim());
    let sec_key = webhook_extra_secret_key(id.trim());
    let _ = tokio::task::spawn_blocking(move || {
        let _ = secrets::delete(&url_key);
        let _ = secrets::delete(&sec_key);
    })
    .await;
    Ok(deleted)
}

#[tauri::command]
pub async fn scheduler_webhook_test(
    state: State<'_, Mutex<Store>>,
    id: String,
) -> Result<String, String> {
    let channel = {
        let store = state.lock().map_err(|e| e.to_string())?;
        store
            .webhook_channels_list()?
            .into_iter()
            .find(|c| c.id == id.trim())
            .ok_or_else(|| "通知渠道不存在。".to_string())?
    };
    let url_key = webhook_secret_key(&channel.id);
    let sec_key = webhook_extra_secret_key(&channel.id);
    let (url, sec) = tokio::task::spawn_blocking(move || {
        let url = secrets::get(&url_key)?;
        let sec = secrets::get(&sec_key).ok().flatten();
        Ok::<(Option<String>, Option<String>), String>((url, sec))
    })
    .await
    .map_err(|e| e.to_string())??;
    let url = url
        .ok_or_else(|| "未在系统凭据存储中找到该 Webhook 的地址，请重新保存。".to_string())?;
    notify::send_webhook_v2(
        &channel.kind,
        &url,
        "test",
        "Webhook 连通性测试",
        "ok",
        "这是一条来自 Conch 计划任务中心的测试消息，通道工作正常。",
        None,
        &channel.custom_template,
        &channel.custom_headers,
        &channel.extra_config,
        sec.as_deref(),
    )
    .await?;
    Ok(format!("已向「{}」发送测试通知。", channel.name))
}

#[tauri::command]
pub fn scheduler_tray_prefs_get(state: State<'_, SchedulerState>) -> TrayPrefs {
    TrayPrefs {
        minimize_to_tray: state.minimize_to_tray(),
    }
}

#[tauri::command]
pub fn scheduler_tray_prefs_set(
    store_state: State<'_, Mutex<Store>>,
    sched_state: State<'_, SchedulerState>,
    minimize_to_tray: bool,
) -> Result<TrayPrefs, String> {
    let store = store_state.lock().map_err(|e| e.to_string())?;
    store.setting_set(
        TRAY_MINIMIZE_SETTING_KEY,
        if minimize_to_tray { "true" } else { "false" },
    )?;
    sched_state
        .minimize_to_tray
        .store(minimize_to_tray, Ordering::Relaxed);
    Ok(TrayPrefs { minimize_to_tray })
}

#[tauri::command]
pub fn scheduler_metric_trends(
    store: State<'_, Mutex<Store>>,
    job_id: Option<String>,
    days: Option<i64>,
) -> Result<Vec<ScheduledMetricSnapshot>, String> {
    let guard = store.lock().map_err(|e| e.to_string())?;
    guard.scheduled_metric_snapshots_list(job_id.as_deref(), days.unwrap_or(7), 1000)
}

#[tauri::command]
pub fn scheduler_templates_export(
    store: State<'_, Mutex<Store>>,
    job_ids: Option<Vec<String>>,
) -> Result<String, String> {
    let guard = store.lock().map_err(|e| e.to_string())?;
    templates::export_templates(&guard, job_ids.as_deref())
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SchedulePreview {
    pub valid: bool,
    pub error: Option<String>,
    pub normalized_expr: Option<String>,
    pub timezone: String,
    pub next_runs: Vec<i64>,
}

#[tauri::command]
pub fn scheduler_preview_schedule(
    schedule_kind: String,
    schedule_expr: String,
    count: Option<usize>,
) -> SchedulePreview {
    let tz = cron::local_timezone_label();
    let kind = schedule_kind.trim();
    let expr = schedule_expr.trim();
    let n = count.unwrap_or(5).clamp(1, 20);
    match cron::compute_next_runs(kind, expr, now_unix_secs(), n) {
        Ok(runs) => SchedulePreview {
            valid: true,
            error: None,
            normalized_expr: Some(if kind == "cron" {
                cron::expand_cron_macro(expr).to_string()
            } else if kind == "once" {
                runs.first()
                    .copied()
                    .map(cron::format_once_local_iso)
                    .unwrap_or_else(|| expr.to_string())
            } else {
                expr.to_string()
            }),
            timezone: tz,
            next_runs: runs,
        },
        Err(err) => SchedulePreview {
            valid: false,
            error: Some(err),
            normalized_expr: None,
            timezone: tz,
            next_runs: Vec::new(),
        },
    }
}

#[tauri::command]
pub fn scheduler_templates_import(
    store: State<'_, Mutex<Store>>,
    json_text: String,
    apply: bool,
) -> Result<templates::TemplateImportResult, String> {
    let guard = store.lock().map_err(|e| e.to_string())?;
    templates::import_templates(&guard, &json_text, apply)
}
