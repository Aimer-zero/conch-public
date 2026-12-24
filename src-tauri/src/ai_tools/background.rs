//! Headless Background Ask AI Engine (`askAiForAnswer`).
//!
//! Runs parameterized prompt templates via the user's selected external coding agent CLI
//! in headless/print mode, enforces first-use approval + daily rate quota + timeout caps,
//! validates optional JSON Schema output with 1-time automatic retry on mismatch,
//! streams live stdout chunks to the Status Bar Background AI Processes Monitor,
//! and keeps a 7-day persisted history.

use super::{
    candidate_search_dirs, cli_socket_path, detect_all_tools, load_stored_config,
    render_prompt_template,
};
use crate::notifications::{NotificationRegistry, PushNotificationInput};
use crate::store::Store;
use chrono::{DateTime, Duration as ChronoDuration, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    process::Stdio,
    sync::{Arc, Mutex},
    time::Duration,
};
use tauri::{AppHandle, Emitter, State};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio_util::sync::CancellationToken;

pub const BG_APPROVALS_KEY: &str = "ai.bg.approvals.v1";
pub const BG_QUOTA_KEY: &str = "ai.bg.quota.v1";
pub const BG_JOBS_KEY: &str = "ai.bg.jobs.v1";
pub const DEFAULT_DAILY_LIMIT: usize = 20;
const MAX_STORED_JOBS: usize = 80;
const MAX_OUTPUT_CHARS: usize = 64 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AskAiTemplate {
    pub id: String,
    pub title: String,
    pub description: String,
    pub prompt_template: String,
    pub variables: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub response_schema: Option<Value>,
    pub default_timeout_secs: u64,
    pub built_in: bool,
    /// `"pending" | "always" | "deny"`
    #[serde(default = "default_approval_state")]
    pub approval: String,
}

fn default_approval_state() -> String {
    "pending".into()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiBackgroundJob {
    pub id: String,
    pub template_id: String,
    pub title: String,
    pub tool_id: String,
    pub tool_name: String,
    #[serde(default)]
    pub cluster_label: Option<String>,
    /// `"running" | "succeeded" | "failed" | "cancelled"`
    pub status: String,
    pub started_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<String>,
    pub attempts: u32,
    pub output_preview: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parsed_json: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunBgAiRequest {
    pub template_id: String,
    #[serde(default)]
    pub variables: HashMap<String, String>,
    #[serde(default)]
    pub tool_id: Option<String>,
    #[serde(default)]
    pub cluster_context: Option<String>,
    #[serde(default)]
    pub cluster_label: Option<String>,
    /// `"check" | "once" | "always"`
    #[serde(default)]
    pub approval_mode: Option<String>,
    #[serde(default)]
    pub timeout_secs: Option<u64>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RunBgAiResponse {
    pub needs_approval: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rendered_prompt: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub template: Option<AskAiTemplate>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub job: Option<AiBackgroundJob>,
    pub daily_used: usize,
    pub daily_limit: usize,
}

#[derive(Clone, Default)]
pub struct BackgroundAiState {
    cancels: Arc<Mutex<HashMap<String, CancellationToken>>>,
    live_jobs: Arc<Mutex<Vec<AiBackgroundJob>>>,
}

impl BackgroundAiState {
    pub fn cancel_job(&self, job_id: &str) -> bool {
        if let Ok(map) = self.cancels.lock() {
            if let Some(tok) = map.get(job_id) {
                tok.cancel();
                return true;
            }
        }
        false
    }

    pub fn cancel_all(&self) {
        if let Ok(mut map) = self.cancels.lock() {
            for (_, tok) in map.drain() {
                tok.cancel();
            }
        }
    }

    pub fn snapshot_jobs(&self, store: &Store) -> Vec<AiBackgroundJob> {
        let mut persisted = load_recent_jobs(store);
        if let Ok(live) = self.live_jobs.lock() {
            for item in live.iter() {
                if let Some(slot) = persisted.iter_mut().find(|j| j.id == item.id) {
                    *slot = item.clone();
                } else {
                    persisted.insert(0, item.clone());
                }
            }
        }
        persisted.sort_by(|a, b| b.started_at.cmp(&a.started_at));
        persisted.truncate(MAX_STORED_JOBS);
        persisted
    }

    fn upsert_live(&self, job: &AiBackgroundJob) {
        if let Ok(mut live) = self.live_jobs.lock() {
            if let Some(slot) = live.iter_mut().find(|j| j.id == job.id) {
                *slot = job.clone();
            } else {
                live.insert(0, job.clone());
            }
            live.truncate(MAX_STORED_JOBS);
        }
    }

    fn remove_live(&self, job_id: &str) {
        if let Ok(mut live) = self.live_jobs.lock() {
            live.retain(|j| j.id != job_id);
        }
    }
}

pub fn builtin_templates(approvals: &HashMap<String, String>) -> Vec<AskAiTemplate> {
    let items = vec![
        AskAiTemplate {
            id: "pod-crash-root-cause".into(),
            title: "Pod Crash Root Cause (JSON)".into(),
            description: "Analyze crashing/unhealthy pod symptoms and return structured root cause, evidence, and remediation.".into(),
            prompt_template: "Analyze Kubernetes Pod {{namespace}}/{{pod}} in cluster {{cluster}}.\nContext:\n{{context}}\n\nReturn ONLY a JSON object with keys: rootCause (string), severity (string: critical|high|medium|low), evidence (string[]), recommendedActions (string[]), kubectlChecks (string[]).".into(),
            variables: vec!["cluster".into(), "namespace".into(), "pod".into(), "context".into()],
            response_schema: Some(json!({
                "type": "object",
                "required": ["rootCause", "severity", "evidence", "recommendedActions"],
                "properties": {
                    "rootCause": { "type": "string" },
                    "severity": { "type": "string" },
                    "evidence": { "type": "array" },
                    "recommendedActions": { "type": "array" },
                    "kubectlChecks": { "type": "array" }
                }
            })),
            default_timeout_secs: 180,
            built_in: true,
            approval: "pending".into(),
        },
        AskAiTemplate {
            id: "rbac-risk-summary".into(),
            title: "RBAC Least-Privilege Audit (JSON)".into(),
            description: "Evaluate overprivileged Roles/ClusterRoles and generate least-privilege recommendations.".into(),
            prompt_template: "Audit RBAC permissions for cluster {{cluster}}:\n{{context}}\n\nReturn ONLY a JSON object with keys: riskLevel (string), overprivilegedBindings (string[]), hardeningSteps (string[]).".into(),
            variables: vec!["cluster".into(), "context".into()],
            response_schema: Some(json!({
                "type": "object",
                "required": ["riskLevel", "overprivilegedBindings", "hardeningSteps"],
                "properties": {
                    "riskLevel": { "type": "string" },
                    "overprivilegedBindings": { "type": "array" },
                    "hardeningSteps": { "type": "array" }
                }
            })),
            default_timeout_secs: 180,
            built_in: true,
            approval: "pending".into(),
        },
        AskAiTemplate {
            id: "yaml-security-review".into(),
            title: "Kubernetes YAML Hardening Review (JSON)".into(),
            description: "Inspect a Kubernetes manifest for security & reliability issues and produce a structured score + findings.".into(),
            prompt_template: "Review this Kubernetes YAML manifest for security, probes, resource limits, and admission compliance:\n```yaml\n{{yaml}}\n```\n\nReturn ONLY a JSON object with keys: score (number 0-100), findings (string[]), patchedHints (string[]).".into(),
            variables: vec!["yaml".into()],
            response_schema: Some(json!({
                "type": "object",
                "required": ["score", "findings", "patchedHints"],
                "properties": {
                    "score": { "type": "number" },
                    "findings": { "type": "array" },
                    "patchedHints": { "type": "array" }
                }
            })),
            default_timeout_secs: 180,
            built_in: true,
            approval: "pending".into(),
        },
        AskAiTemplate {
            id: "freeform-cluster-qa".into(),
            title: "Background Cluster Q&A (Text)".into(),
            description: "Ask the selected external AI CLI a freeform question in the background without blocking your current view.".into(),
            prompt_template: "Cluster: {{cluster}}\nQuestion: {{question}}\nExtra Context:\n{{context}}".into(),
            variables: vec!["cluster".into(), "question".into(), "context".into()],
            response_schema: None,
            default_timeout_secs: 240,
            built_in: true,
            approval: "pending".into(),
        },
    ];
    items
        .into_iter()
        .map(|mut tpl| {
            if let Some(a) = approvals.get(&tpl.id) {
                tpl.approval = a.clone();
            }
            tpl
        })
        .collect()
}

fn load_approvals(store: &Store) -> HashMap<String, String> {
    store
        .setting_get(BG_APPROVALS_KEY)
        .ok()
        .flatten()
        .and_then(|raw| serde_json::from_str::<HashMap<String, String>>(&raw).ok())
        .unwrap_or_default()
}

fn save_approvals(store: &Store, map: &HashMap<String, String>) -> Result<(), String> {
    let raw = serde_json::to_string(map).map_err(|e| e.to_string())?;
    store.setting_set(BG_APPROVALS_KEY, &raw)
}

fn load_quota_timestamps(store: &Store) -> Vec<i64> {
    let cutoff = (Utc::now() - ChronoDuration::hours(24)).timestamp();
    store
        .setting_get(BG_QUOTA_KEY)
        .ok()
        .flatten()
        .and_then(|raw| serde_json::from_str::<Vec<i64>>(&raw).ok())
        .unwrap_or_default()
        .into_iter()
        .filter(|ts| *ts >= cutoff)
        .collect()
}

fn record_quota_call(store: &Store) -> Result<usize, String> {
    let mut stamps = load_quota_timestamps(store);
    stamps.push(Utc::now().timestamp());
    let raw = serde_json::to_string(&stamps).map_err(|e| e.to_string())?;
    store.setting_set(BG_QUOTA_KEY, &raw)?;
    Ok(stamps.len())
}

fn load_recent_jobs(store: &Store) -> Vec<AiBackgroundJob> {
    let cutoff = Utc::now() - ChronoDuration::days(7);
    store
        .setting_get(BG_JOBS_KEY)
        .ok()
        .flatten()
        .and_then(|raw| serde_json::from_str::<Vec<AiBackgroundJob>>(&raw).ok())
        .unwrap_or_default()
        .into_iter()
        .filter(|job| {
            DateTime::parse_from_rfc3339(&job.started_at)
                .map(|dt| dt.with_timezone(&Utc) >= cutoff)
                .unwrap_or(true)
        })
        .collect()
}

fn persist_job(store: &Store, job: &AiBackgroundJob) -> Result<(), String> {
    let mut jobs = load_recent_jobs(store);
    jobs.retain(|j| j.id != job.id);
    jobs.insert(0, job.clone());
    jobs.truncate(MAX_STORED_JOBS);
    let raw = serde_json::to_string(&jobs).map_err(|e| e.to_string())?;
    store.setting_set(BG_JOBS_KEY, &raw)
}

/// Extracts JSON from raw stdout (including ```json fenced blocks) and validates against
/// a subset of JSON Schema (`type: object`, `required`, and property `type` checks).
pub fn extract_and_validate_json(raw: &str, schema: &Value) -> Result<Value, String> {
    let trimmed = raw.trim();
    let candidate = if let Some(start) = trimmed.find("```json") {
        let rest = &trimmed[start + 7..];
        rest.find("```").map(|end| rest[..end].trim()).unwrap_or(trimmed)
    } else if let Some(start) = trimmed.find("```") {
        let rest = &trimmed[start + 3..];
        rest.find("```").map(|end| rest[..end].trim()).unwrap_or(trimmed)
    } else if let (Some(a), Some(b)) = (trimmed.find('{'), trimmed.rfind('}')) {
        if b >= a {
            &trimmed[a..=b]
        } else {
            trimmed
        }
    } else {
        trimmed
    };

    let parsed: Value = serde_json::from_str(candidate)
        .map_err(|e| format!("输出不是合法 JSON：{e}"))?;

    validate_simple_schema(&parsed, schema)?;
    Ok(parsed)
}

pub fn validate_simple_schema(value: &Value, schema: &Value) -> Result<(), String> {
    if let Some(expected_type) = schema.get("type").and_then(Value::as_str) {
        let ok = match expected_type {
            "object" => value.is_object(),
            "array" => value.is_array(),
            "string" => value.is_string(),
            "number" => value.is_number(),
            "integer" => value.is_i64() || value.is_u64(),
            "boolean" => value.is_boolean(),
            _ => true,
        };
        if !ok {
            return Err(format!("根类型不匹配：期望 `{expected_type}`"));
        }
    }
    if let Some(obj) = value.as_object() {
        if let Some(req) = schema.get("required").and_then(Value::as_array) {
            for field in req.iter().filter_map(Value::as_str) {
                if !obj.contains_key(field) {
                    return Err(format!("缺少必填字段 `{field}`"));
                }
            }
        }
        if let Some(props) = schema.get("properties").and_then(Value::as_object) {
            for (key, prop_schema) in props {
                if let Some(val) = obj.get(key) {
                    if let Some(pt) = prop_schema.get("type").and_then(Value::as_str) {
                        let ok = match pt {
                            "string" => val.is_string(),
                            "number" => val.is_number(),
                            "integer" => val.is_i64() || val.is_u64(),
                            "boolean" => val.is_boolean(),
                            "array" => val.is_array(),
                            "object" => val.is_object(),
                            _ => true,
                        };
                        if !ok {
                            return Err(format!("字段 `{key}` 类型不匹配：期望 `{pt}`"));
                        }
                    }
                }
            }
        }
    }
    Ok(())
}

fn new_job_id() -> String {
    let mut buf = [0u8; 6];
    let _ = getrandom::fill(&mut buf);
    let mut s = String::with_capacity(16);
    s.push_str("bg-");
    for b in buf {
        s.push_str(&format!("{b:02x}"));
    }
    s
}

struct HeadlessRunSpec<'a> {
    binary: &'a str,
    headless_args: &'a [String],
    prompt: &'a str,
    cluster_context: Option<&'a str>,
    timeout_secs: u64,
    cancel: &'a CancellationToken,
    job_id: &'a str,
}

async fn run_headless_cli_once(
    spec: &HeadlessRunSpec<'_>,
    app: &AppHandle,
) -> Result<String, String> {
    let HeadlessRunSpec {
        binary,
        headless_args,
        prompt,
        cluster_context,
        timeout_secs,
        cancel,
        job_id,
    } = *spec;
    let mut args = Vec::with_capacity(headless_args.len() + 1);
    let mut substituted = false;
    for arg in headless_args {
        if arg.contains("{prompt}") {
            args.push(arg.replace("{prompt}", prompt));
            substituted = true;
        } else {
            args.push(arg.clone());
        }
    }
    if !substituted {
        args.push(prompt.to_string());
    }

    let mut cmd = tokio::process::Command::new(binary);
    cmd.args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    cmd.env("CONCH_CLI_SOCK", cli_socket_path());
    if let Some(ctx) = cluster_context.filter(|s| !s.trim().is_empty()) {
        cmd.env("CONCH_CLUSTER_ID", ctx);
        cmd.env("CONCH_CONTEXT", ctx);
    }
    if let Ok(path_str) = std::env::join_paths(candidate_search_dirs()).map(|v| v.to_string_lossy().to_string()) {
        cmd.env("PATH", path_str);
    }

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("启动后台 AI CLI `{binary}` 失败：{e}"))?;

    let stdout = child.stdout.take().ok_or("无法捕获后台进程 stdout")?;
    let stderr = child.stderr.take().ok_or("无法捕获后台进程 stderr")?;

    let mut out_reader = BufReader::new(stdout).lines();
    let mut err_reader = BufReader::new(stderr).lines();
    let mut collected = String::new();
    let mut err_collected = String::new();

    let deadline = tokio::time::sleep(Duration::from_secs(timeout_secs.clamp(15, 600)));
    tokio::pin!(deadline);

    let mut out_done = false;
    let mut err_done = false;
    while !out_done || !err_done {
        tokio::select! {
            _ = cancel.cancelled() => {
                let _ = child.kill().await;
                return Err("cancelled".into());
            }
            _ = &mut deadline => {
                let _ = child.kill().await;
                return Err(format!("后台 AI 任务超时（>{timeout_secs}s）"));
            }
            res = out_reader.next_line(), if !out_done => {
                match res {
                    Ok(Some(line)) => {
                        if collected.len() < MAX_OUTPUT_CHARS {
                            collected.push_str(&line);
                            collected.push('\n');
                        }
                        let _ = app.emit("ai-bg-process-chunk", json!({
                            "jobId": job_id,
                            "chunk": format!("{line}\n"),
                        }));
                    }
                    _ => out_done = true,
                }
            }
            res = err_reader.next_line(), if !err_done => {
                match res {
                    Ok(Some(line)) => {
                        if err_collected.len() < 8192 {
                            err_collected.push_str(&line);
                            err_collected.push('\n');
                        }
                    }
                    _ => err_done = true,
                }
            }
        }
    }

    let status = child.wait().await.map_err(|e| e.to_string())?;
    if !status.success() {
        let tail = if err_collected.trim().is_empty() {
            collected.trim().to_string()
        } else {
            err_collected.trim().to_string()
        };
        return Err(format!(
            "后台 AI CLI 退出码 {:?}{}",
            status.code(),
            if tail.is_empty() { String::new() } else { format!("：{tail}") }
        ));
    }
    Ok(collected)
}

#[tauri::command]
pub fn ai_bg_templates_list(store: State<'_, Mutex<Store>>) -> Result<Vec<AskAiTemplate>, String> {
    let s = store.lock().map_err(|e| e.to_string())?;
    let approvals = load_approvals(&s);
    Ok(builtin_templates(&approvals))
}

#[tauri::command]
pub fn ai_bg_approval_set(
    store: State<'_, Mutex<Store>>,
    template_id: String,
    decision: String,
) -> Result<Vec<AskAiTemplate>, String> {
    let normalized = match decision.trim().to_ascii_lowercase().as_str() {
        "always" | "approve" => "always",
        "deny" => "deny",
        _ => "pending",
    };
    let s = store.lock().map_err(|e| e.to_string())?;
    let mut approvals = load_approvals(&s);
    if normalized == "pending" {
        approvals.remove(&template_id);
    } else {
        approvals.insert(template_id, normalized.to_string());
    }
    save_approvals(&s, &approvals)?;
    Ok(builtin_templates(&approvals))
}

#[tauri::command]
pub fn ai_bg_jobs_list(
    store: State<'_, Mutex<Store>>,
    bg: State<'_, BackgroundAiState>,
) -> Result<Vec<AiBackgroundJob>, String> {
    let s = store.lock().map_err(|e| e.to_string())?;
    Ok(bg.snapshot_jobs(&s))
}

#[tauri::command]
pub fn ai_bg_job_cancel(bg: State<'_, BackgroundAiState>, job_id: String) -> bool {
    bg.cancel_job(&job_id)
}

#[tauri::command]
pub fn ai_bg_job_clear(
    app: AppHandle,
    store: State<'_, Mutex<Store>>,
    bg: State<'_, BackgroundAiState>,
) -> Result<(), String> {
    let s = store.lock().map_err(|e| e.to_string())?;
    s.setting_set(BG_JOBS_KEY, "[]")?;
    let remaining = bg.snapshot_jobs(&s);
    let _ = app.emit("ai-bg-process-updated", &remaining);
    Ok(())
}

#[tauri::command]
pub async fn ai_bg_run(
    app: AppHandle,
    store: State<'_, Mutex<Store>>,
    bg: State<'_, BackgroundAiState>,
    notifications: State<'_, NotificationRegistry>,
    req: RunBgAiRequest,
) -> Result<RunBgAiResponse, String> {
    let (template, rendered_prompt, daily_used, tool) = {
        let s = store.lock().map_err(|e| e.to_string())?;
        let mut approvals = load_approvals(&s);
        let tpl = builtin_templates(&approvals)
            .into_iter()
            .find(|t| t.id == req.template_id)
            .ok_or_else(|| format!("未找到后台 AI 模板：{}", req.template_id))?;

        let rendered = render_prompt_template(&tpl.prompt_template, &req.variables);
        let used = load_quota_timestamps(&s).len();

        let mode = req.approval_mode.as_deref().unwrap_or("check");
        if mode == "always" {
            approvals.insert(tpl.id.clone(), "always".into());
            save_approvals(&s, &approvals)?;
        }
        let effective_approval = approvals
            .get(&tpl.id)
            .map(String::as_str)
            .unwrap_or("pending");

        if effective_approval == "deny" && mode == "check" {
            return Err("该后台 AI 模板已被禁止运行，请在设置或审批弹窗中重新授权。".into());
        }
        if effective_approval != "always" && mode != "once" && mode != "always" {
            return Ok(RunBgAiResponse {
                needs_approval: true,
                rendered_prompt: Some(rendered),
                template: Some(tpl),
                job: None,
                daily_used: used,
                daily_limit: DEFAULT_DAILY_LIMIT,
            });
        }
        if used >= DEFAULT_DAILY_LIMIT {
            return Err(format!(
                "已达到 24 小时后台 AI 调用上限（{used}/{DEFAULT_DAILY_LIMIT}），请稍后再试。"
            ));
        }

        let cfg = load_stored_config(&s);
        let tools = detect_all_tools(&cfg);
        let chosen_id = req
            .tool_id
            .clone()
            .filter(|v| !v.trim().is_empty())
            .or_else(|| (!cfg.selected_id.is_empty()).then_some(cfg.selected_id.clone()))
            .or_else(|| tools.iter().find(|t| t.installed && t.supports_headless).map(|t| t.id.clone()));
        let chosen = chosen_id
            .and_then(|id| tools.into_iter().find(|t| t.id == id))
            .ok_or_else(|| "未检测到可用的外部 AI CLI 工具（请先安装 Claude Code / Codex / Gemini 等 CLI）。".to_string())?;
        if !chosen.installed {
            return Err(format!(
                "已选工具 {}（`{}`）未安装，无法执行后台任务。",
                chosen.name, chosen.binary
            ));
        }
        if !chosen.supports_headless {
            return Err(format!("{} 未配置无头模式参数（headlessArgs）。", chosen.name));
        }
        let next_used = record_quota_call(&s)?;
        (tpl, rendered, next_used, chosen)
    };

    let job_id = new_job_id();
    let timeout_secs = req
        .timeout_secs
        .unwrap_or(template.default_timeout_secs)
        .clamp(15, 600);
    let cancel = CancellationToken::new();
    if let Ok(mut map) = bg.cancels.lock() {
        map.insert(job_id.clone(), cancel.clone());
    }

    let initial_job = AiBackgroundJob {
        id: job_id.clone(),
        template_id: template.id.clone(),
        title: template.title.clone(),
        tool_id: tool.id.clone(),
        tool_name: tool.name.clone(),
        cluster_label: req.cluster_label.clone(),
        status: "running".into(),
        started_at: Utc::now().to_rfc3339(),
        finished_at: None,
        attempts: 1,
        output_preview: String::new(),
        parsed_json: None,
        error: None,
    };
    bg.upsert_live(&initial_job);
    if let Ok(s) = store.lock() {
        let _ = app.emit("ai-bg-process-updated", bg.snapshot_jobs(&s));
    }

    let binary = tool.resolved_path.unwrap_or(tool.binary);
    let mut final_job = initial_job.clone();
    let max_attempts: u32 = if template.response_schema.is_some() { 2 } else { 1 };
    let mut prompt_for_attempt = rendered_prompt.clone();

    for attempt in 1..=max_attempts {
        final_job.attempts = attempt;
        match run_headless_cli_once(
            &HeadlessRunSpec {
                binary: &binary,
                headless_args: &tool.headless_args,
                prompt: &prompt_for_attempt,
                cluster_context: req.cluster_context.as_deref(),
                timeout_secs,
                cancel: &cancel,
                job_id: &job_id,
            },
            &app,
        )
        .await
        {
            Ok(raw_output) => {
                final_job.output_preview = raw_output.chars().take(MAX_OUTPUT_CHARS).collect();
                if let Some(schema) = &template.response_schema {
                    match extract_and_validate_json(&raw_output, schema) {
                        Ok(parsed) => {
                            final_job.parsed_json = Some(parsed);
                            final_job.status = "succeeded".into();
                            final_job.error = None;
                            break;
                        }
                        Err(schema_err) if attempt < max_attempts => {
                            prompt_for_attempt = format!(
                                "{rendered_prompt}\n\n[Schema Validation Retry] Your previous response failed JSON Schema validation: {schema_err}. Please reply with ONLY a valid JSON object matching the required fields."
                            );
                            continue;
                        }
                        Err(schema_err) => {
                            final_job.status = "failed".into();
                            final_job.error = Some(schema_err);
                            break;
                        }
                    }
                } else {
                    final_job.status = "succeeded".into();
                    final_job.error = None;
                    break;
                }
            }
            Err(err) => {
                if err == "cancelled" {
                    final_job.status = "cancelled".into();
                    final_job.error = Some("用户已中止后台 AI 任务".into());
                } else {
                    final_job.status = "failed".into();
                    final_job.error = Some(err);
                }
                break;
            }
        }
    }

    final_job.finished_at = Some(Utc::now().to_rfc3339());
    if let Ok(mut map) = bg.cancels.lock() {
        map.remove(&job_id);
    }
    bg.remove_live(&job_id);
    if let Ok(s) = store.lock() {
        let _ = persist_job(&s, &final_job);
        let _ = app.emit("ai-bg-process-updated", bg.snapshot_jobs(&s));
    }

    // Push a structured notification to Conch's Notification Center.
    notifications.push_and_emit(
        &app,
        PushNotificationInput {
            id: Some(format!("bg-{}", final_job.id)),
            kind: match final_job.status.as_str() {
                "succeeded" => "success".into(),
                "cancelled" => "warning".into(),
                _ => "error".into(),
            },
            title: format!("后台 AI：{}", final_job.title),
            message: final_job
                .error
                .clone()
                .unwrap_or_else(|| {
                    final_job
                        .output_preview
                        .lines()
                        .take(3)
                        .collect::<Vec<_>>()
                        .join(" ")
                }),
            source: Some("ask-ai-bg".into()),
            action_link: None,
            action_label: None,
        },
    );

    Ok(RunBgAiResponse {
        needs_approval: false,
        rendered_prompt: None,
        template: None,
        job: Some(final_job),
        daily_used,
        daily_limit: DEFAULT_DAILY_LIMIT,
    })
}
