//! Structured Approvable Change Plans (`conch_change_plan`), Business Health Verification
//! (`conch_verify_change`), Canary Rolling Execution, Auto-Pause, and Approved Rollback.
//!
//! Security guarantees:
//! - Models may ONLY create draft/pending plans and execute read-only verifications.
//! - Actual mutating execution (`run_approved_plan_step`) is gated behind Desktop UI Tauri IPCs
//!   with explicit human confirmation tokens, host-identity re-verification (`host_id`, `host:port`,
//!   and `env`), mandatory canary + business health verification before rolling out remaining nodes,
//!   and automatic pause / rollback restricted strictly to already-touched hosts.

pub(crate) mod metrics;
pub(crate) mod state;
pub(crate) mod verify;

pub use state::run_approved_plan_step;
pub use verify::verify_change_checks;

use super::auth::{resolve_host_targets, CallerAuthContext, HostTargetFilter};
use crate::{agent_policy, rules, store::Store};
use rusqlite::params;
use serde::{Deserialize, Serialize};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VerifiedPlanTarget {
    pub host_id: i64,
    pub alias: String,
    pub host: String,
    pub port: u16,
    pub env: String,
    pub group_name: String,
    pub batch_index: usize,
    pub is_canary: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MetricSeriesPoint {
    pub timestamp: i64,
    pub value: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MetricCompareOutcome {
    pub metric_name: String,
    /// `"lower_is_better"` (error rate / P95 latency) | `"higher_is_better"` (success rate)
    pub direction: String,
    pub window_mins: u64,
    pub canary_query: String,
    pub baseline_query: String,
    pub canary_avg: f64,
    pub baseline_avg: f64,
    pub canary_latest: f64,
    pub baseline_latest: f64,
    pub abs_delta: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub relative_delta_pct: Option<f64>,
    pub threshold_summary: String,
    pub canary_series: Vec<MetricSeriesPoint>,
    pub baseline_series: Vec<MetricSeriesPoint>,
    /// Effective multi-series aggregation rule (`"max" | "min" | "avg" | "sum" | "p95"`).
    #[serde(default)]
    pub series_aggregation: String,
    #[serde(default)]
    pub canary_series_count: usize,
    #[serde(default)]
    pub baseline_series_count: usize,
    #[serde(default)]
    pub sample_count: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observed_secs: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_observation_secs: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub traffic_value: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_traffic: Option<f64>,
    /// `"passed" | "failed" | "inconclusive"`
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub inconclusive_reasons: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BusinessVerifySpec {
    /// `"http" | "command" | "docker" | "metric_compare"`
    pub kind: String,
    #[serde(default)]
    pub label: String,
    /// For `kind="http"`: URL to probe (`GET` only).
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub expected_status: Option<u16>,
    #[serde(default)]
    pub max_latency_ms: Option<u64>,
    /// For `kind="command"`: strictly whitelisted read-only command.
    #[serde(default)]
    pub command: Option<String>,
    /// For `kind="docker"`: container name that must be running/healthy.
    #[serde(default)]
    pub container_name: Option<String>,
    #[serde(default)]
    pub expected_contains: Option<String>,
    /// For `kind="metric_compare"`: saved Prometheus connection ID in Conch Observability.
    #[serde(default)]
    pub obs_connection_id: Option<String>,
    /// For `kind="metric_compare"`: optional direct Prometheus HTTP base URL (e.g. `http://127.0.0.1:9090`).
    #[serde(default)]
    pub prom_url: Option<String>,
    #[serde(default)]
    pub metric_name: Option<String>,
    /// PromQL expression for the canary cohort.
    #[serde(default)]
    pub canary_query: Option<String>,
    /// PromQL expression for the stable/baseline cohort over the same window.
    #[serde(default)]
    pub baseline_query: Option<String>,
    /// Observation window in minutes (default 15, range 1..=120).
    #[serde(default)]
    pub window_mins: Option<u64>,
    /// `"lower_is_better"` (default) or `"higher_is_better"`.
    #[serde(default)]
    pub direction: Option<String>,
    /// Maximum allowed relative degradation percentage (e.g. `20.0` = fail if canary degrades >20% vs baseline).
    #[serde(default)]
    pub max_relative_degradation_pct: Option<f64>,
    /// Optional absolute degradation cap (e.g. `0.02` for +2pp error rate or `100.0` for +100ms P95).
    #[serde(default)]
    pub max_abs_delta: Option<f64>,
    /// Minimum post-release observation seconds before a metric_compare check may pass (default 60s when bound to a freshly executed plan).
    #[serde(default)]
    pub min_observation_secs: Option<u64>,
    /// Minimum post-release valid sample points required in both canary and baseline series (default 2).
    #[serde(default)]
    pub min_samples: Option<usize>,
    /// Optional PromQL query measuring canary traffic/QPS to prevent low-traffic false passes.
    #[serde(default)]
    pub traffic_query: Option<String>,
    /// Minimum required canary traffic value (evaluated over `traffic_query`).
    #[serde(default)]
    pub min_traffic: Option<f64>,
    /// Multi-series aggregation across Prometheus `data.result`: `"auto" | "max" | "min" | "avg" | "sum" | "p95"`.
    #[serde(default)]
    pub series_aggregation: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VerifyCheckOutcome {
    pub kind: String,
    pub label: String,
    pub target: String,
    pub passed: bool,
    /// `"passed" | "failed" | "inconclusive"`
    #[serde(default)]
    pub status: String,
    pub duration_ms: u64,
    pub detail: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metric_comparison: Option<MetricCompareOutcome>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangeVerifyReport {
    pub plan_id: Option<String>,
    pub passed: bool,
    /// `"passed" | "failed" | "inconclusive"`
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub inconclusive_count: usize,
    pub rollback_recommended: bool,
    pub summary: String,
    pub elapsed_ms: u64,
    pub checks: Vec<VerifyCheckOutcome>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangeStepLog {
    pub step: String,
    pub timestamp_ms: u64,
    pub host_id: i64,
    pub alias: String,
    pub ok: bool,
    pub exit_code: Option<i32>,
    pub output: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangePlan {
    pub id: String,
    pub title: String,
    pub reason: String,
    pub impact: String,
    pub env: String,
    pub risk_level: String,
    pub risk_reason: String,
    /// `"pending_approval" | "approved" | "executing" | "executed_unverified" | "observing" | "canary_verified" | "rolling" | "completed" | "paused_failed" | "rolling_back" | "rollback_partial_failed" | "rollback_failed" | "rolled_back"`
    pub state: String,
    pub command: String,
    #[serde(default)]
    pub pre_check_command: Option<String>,
    #[serde(default)]
    pub rollback_command: Option<String>,
    #[serde(default)]
    pub rollback_unavailable_reason: Option<String>,
    pub canary_required: bool,
    pub requires_human_approval: bool,
    pub targets: Vec<VerifiedPlanTarget>,
    pub verify_specs: Vec<BusinessVerifySpec>,
    /// All hosts attempted/touched by this plan (always preserved for rollback coverage).
    pub executed_host_ids: Vec<i64>,
    /// Hosts whose mutation command explicitly exited 0 (confirmed deployed).
    #[serde(default)]
    pub deployed_host_ids: Vec<i64>,
    /// Hosts whose mutation command failed, timed out, or was interrupted before completion.
    #[serde(default)]
    pub failed_deploy_host_ids: Vec<i64>,
    #[serde(default)]
    pub rollback_succeeded_host_ids: Vec<i64>,
    #[serde(default)]
    pub rollback_failed_host_ids: Vec<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_executed_at_ms: Option<u64>,
    pub current_batch: usize,
    pub step_logs: Vec<ChangeStepLog>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_verify: Option<ChangeVerifyReport>,
    pub created_at_ms: u64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateChangePlanInput {
    pub title: String,
    #[serde(default)]
    pub reason: String,
    #[serde(default)]
    pub impact: String,
    pub command: String,
    #[serde(default)]
    pub pre_check_command: Option<String>,
    #[serde(default)]
    pub rollback_command: Option<String>,
    #[serde(default)]
    pub rollback_unavailable_reason: Option<String>,
    #[serde(default)]
    pub group: Option<String>,
    #[serde(default)]
    pub host_ids: Vec<i64>,
    #[serde(default)]
    pub host_aliases: Vec<String>,
    #[serde(default)]
    pub verify_specs: Vec<BusinessVerifySpec>,
    #[serde(default = "default_true")]
    pub canary_first: bool,
}

fn default_true() -> bool {
    true
}

pub(super) fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn new_plan_id() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(1);
    format!("chg-{:x}-{}", now_ms(), SEQ.fetch_add(1, Ordering::Relaxed))
}

pub(crate) fn save_plan(store: &Store, plan: &ChangePlan) -> Result<(), String> {
    let json = serde_json::to_string(plan).map_err(|e| e.to_string())?;
    store
        .conn
        .execute(
            "INSERT INTO ops_change_plans(id, title, env, state, plan_json, updated_at)
             VALUES(?1, ?2, ?3, ?4, ?5, datetime('now'))
             ON CONFLICT(id) DO UPDATE SET
               title=excluded.title,
               env=excluded.env,
               state=excluded.state,
               plan_json=excluded.plan_json,
               updated_at=datetime('now')",
            params![plan.id, plan.title, plan.env, plan.state, json],
        )
        .map_err(|e| e.to_string())?;
    Ok(())
}

pub fn load_plan(store: &Store, id: &str) -> Result<ChangePlan, String> {
    let raw: String = store
        .conn
        .query_row(
            "SELECT plan_json FROM ops_change_plans WHERE id=?1",
            params![id.trim()],
            |r| r.get(0),
        )
        .map_err(|_| format!("未找到变更计划：{id}"))?;
    let mut plan: ChangePlan =
        serde_json::from_str(&raw).map_err(|e| format!("变更计划解析失败：{e}"))?;
    state::recover_interrupted_plan_state(&mut plan);
    Ok(plan)
}

pub fn list_plans(store: &Store, limit: usize) -> Result<Vec<ChangePlan>, String> {
    let mut stmt = store
        .conn
        .prepare("SELECT plan_json FROM ops_change_plans ORDER BY updated_at DESC LIMIT ?1")
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(params![limit.clamp(1, 50) as i64], |r| r.get::<_, String>(0))
        .map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for r in rows {
        let raw = r.map_err(|e| e.to_string())?;
        if let Ok(mut plan) = serde_json::from_str::<ChangePlan>(&raw) {
            state::recover_interrupted_plan_state(&mut plan);
            out.push(plan);
        }
    }
    Ok(out)
}

pub(super) fn is_allowed_readonly_check(cmd: &str) -> bool {
    let trimmed = cmd.trim();
    if trimmed.is_empty() || agent_policy::is_sensitive_command(trimmed) {
        return false;
    }
    if agent_policy::is_session_readonly_inspect(trimmed) {
        return true;
    }
    // Also allow pure `nginx -t` / `sudo -n nginx -t` syntax checks with no shell metacharacters.
    let no_meta = !trimmed
        .chars()
        .any(|c| matches!(c, ';' | '|' | '&' | '>' | '<' | '`' | '$' | '\n'));
    no_meta && matches!(trimmed, "nginx -t" | "sudo -n nginx -t")
}

/// Production or multi-host change plans MUST pass at least one explicit business/service health
/// check before advancing beyond the canary host or reporting completion.
pub(crate) fn plan_requires_verification(env: &str, target_count: usize) -> bool {
    env.eq_ignore_ascii_case("prod") || target_count > 1
}

pub(super) fn validate_verify_specs(specs: &[BusinessVerifySpec]) -> Result<(), String> {
    for spec in specs {
        match spec.kind.as_str() {
            "http" => {
                let url = spec.url.as_deref().map(str::trim).unwrap_or("");
                if !url.starts_with("http://") && !url.starts_with("https://") {
                    return Err(format!("HTTP 验证 URL 无效：{url}"));
                }
            }
            "command" => {
                let cmd = spec.command.as_deref().map(str::trim).unwrap_or("");
                if !is_allowed_readonly_check(cmd) {
                    return Err(format!("验证命令「{cmd}」不在安全只读白名单内。"));
                }
            }
            "docker" => {
                let cname = spec.container_name.as_deref().map(str::trim).unwrap_or("");
                if cname.is_empty()
                    || !cname
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
                {
                    return Err(format!("Docker 容器名无效：{cname}"));
                }
            }
            "metric_compare" => {
                let cq = spec.canary_query.as_deref().map(str::trim).unwrap_or("");
                let bq = spec.baseline_query.as_deref().map(str::trim).unwrap_or("");
                if cq.is_empty() || bq.is_empty() {
                    return Err("业务指标对比（metric_compare）必须同时提供灰度组 canaryQuery 与稳定组 baselineQuery PromQL。".into());
                }
                let has_obs = spec
                    .obs_connection_id
                    .as_deref()
                    .map(str::trim)
                    .is_some_and(|s| !s.is_empty());
                let prom_url = spec.prom_url.as_deref().map(str::trim).unwrap_or("");
                if !has_obs && !prom_url.starts_with("http://") && !prom_url.starts_with("https://") {
                    return Err("业务指标对比必须指定已保存的 Prometheus 连接（obsConnectionId）或合法的 http(s) Prometheus 地址（promUrl）。".into());
                }
                if prom_url.contains("169.254.169.254") || prom_url.contains("metadata.google.internal") {
                    return Err("Prometheus 地址命中云元数据保护规则，已拒绝。".into());
                }
                if let Some(dir) = spec.direction.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                    if !matches!(dir, "lower_is_better" | "higher_is_better") {
                        return Err(format!("metric_compare direction 仅支持 lower_is_better 或 higher_is_better：{dir}"));
                    }
                }
                if let Some(agg) = spec
                    .series_aggregation
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    if !matches!(agg, "auto" | "max" | "min" | "avg" | "sum" | "p95") {
                        return Err(format!(
                            "metric_compare seriesAggregation 仅支持 auto / max / min / avg / sum / p95：{agg}"
                        ));
                    }
                }
            }
            other => {
                return Err(format!(
                    "不支持的验证类型：{other}（支持 http / command / docker / metric_compare）"
                ))
            }
        }
    }
    Ok(())
}

/// Create and persist a strictly validated, human-approvable change plan (NEVER executes mutations).
pub fn create_change_plan(
    store: &Store,
    auth: &CallerAuthContext,
    input: &CreateChangePlanInput,
) -> Result<ChangePlan, String> {
    if auth.caller == super::auth::CallerKind::ExternalMcp && !auth.allow_proposals {
        return Err(
            "当前 MCP 处于只读模式（allow_proposals=false），已拒绝创建变更计划；请在 Conch MCP 设置中开启「允许变更提案」后再试。"
                .into(),
        );
    }
    let title = input.title.trim();
    let command = input.command.trim();
    if title.is_empty() {
        return Err("缺少变更计划标题 title".into());
    }
    if command.is_empty() {
        return Err("缺少待执行变更命令 command".into());
    }
    if agent_policy::is_sensitive_command(command) {
        return Err("变更命令涉及敏感凭据或受保护路径，已拒绝创建计划。".into());
    }
    if let Some(pre) = input
        .pre_check_command
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if !is_allowed_readonly_check(pre) {
            return Err("变更前检查命令 pre_check_command 必须是安全的只读白名单命令。".into());
        }
    }
    if let Some(rb) = input
        .rollback_command
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if agent_policy::is_sensitive_command(rb) {
            return Err("回滚命令涉及敏感凭据或受保护路径，已拒绝创建计划。".into());
        }
    } else if input
        .rollback_unavailable_reason
        .as_deref()
        .map(str::trim)
        .unwrap_or("")
        .is_empty()
    {
        return Err("必须提供回滚命令 rollback_command，或填写无法自动回滚的说明 rollback_unavailable_reason。".into());
    }

    validate_verify_specs(&input.verify_specs)?;

    let has_explicit_group = input
        .group
        .as_deref()
        .map(str::trim)
        .is_some_and(|s| !s.is_empty());
    if !has_explicit_group && input.host_ids.is_empty() && input.host_aliases.is_empty() {
        return Err("必须明确指定目标主机或分组，禁止无目标自动匹配全部主机。".into());
    }

    let hosts = store.host_list()?;
    let filter = HostTargetFilter {
        group: input.group.clone(),
        host_ids: input.host_ids.clone(),
        host_aliases: input.host_aliases.clone(),
        env: None,
        max_hosts: 20,
    };
    let resolved = resolve_host_targets(&hosts, auth, &filter);
    if resolved.authorized.is_empty() {
        return Err(format!(
            "未解析到任何已授权目标主机（被拦截 {} 台，未找到 {} 个）。请通过已保存主机 ID 或分组指定目标。",
            resolved.denied.len(),
            resolved.unresolved.len()
        ));
    }

    for h in &resolved.authorized {
        agent_policy::check_host_denial(store, h.id, command)?;
    }

    let custom_rules = rules::stored_rules(store).unwrap_or_default();
    let verdict = rules::assess(command, &custom_rules);
    let risk_level = match verdict.level {
        rules::Level::Safe => "safe",
        rules::Level::Cautious => "cautious",
        rules::Level::Dangerous => "dangerous",
    };

    let has_prod = resolved
        .authorized
        .iter()
        .any(|h| CallerAuthContext::normalize_env(&h.env) == "prod");
    let canary_required = input.canary_first || has_prod || resolved.authorized.len() > 1;
    let plan_env = if has_prod {
        "prod".to_string()
    } else {
        CallerAuthContext::normalize_env(&resolved.authorized[0].env).to_string()
    };

    if plan_requires_verification(&plan_env, resolved.authorized.len())
        && input.verify_specs.is_empty()
    {
        return Err(
            "生产环境或多机变更计划必须至少配置 1 项业务/服务健康检查（verify_specs：http / docker / 只读 command），禁止无验证直接灰度或滚动。"
                .into(),
        );
    }

    let targets: Vec<VerifiedPlanTarget> = resolved
        .authorized
        .iter()
        .enumerate()
        .map(|(idx, h)| {
            let (batch_index, is_canary) = if canary_required {
                if idx == 0 {
                    (0, true)
                } else {
                    (1 + (idx - 1) / 3, false)
                }
            } else {
                (idx / 3, false)
            };
            VerifiedPlanTarget {
                host_id: h.id,
                alias: h.alias.clone(),
                host: h.host.clone(),
                port: h.port,
                env: CallerAuthContext::normalize_env(&h.env).into(),
                group_name: h.group_name.clone(),
                batch_index,
                is_canary,
            }
        })
        .collect();

    let plan = ChangePlan {
        id: new_plan_id(),
        title: title.into(),
        reason: input.reason.trim().into(),
        impact: input.impact.trim().into(),
        env: plan_env,
        risk_level: risk_level.into(),
        risk_reason: verdict.reason,
        state: "pending_approval".into(),
        command: command.into(),
        pre_check_command: input
            .pre_check_command
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        rollback_command: input
            .rollback_command
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        rollback_unavailable_reason: input
            .rollback_unavailable_reason
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        canary_required,
        requires_human_approval: true,
        targets,
        verify_specs: input.verify_specs.clone(),
        executed_host_ids: Vec::new(),
        deployed_host_ids: Vec::new(),
        failed_deploy_host_ids: Vec::new(),
        rollback_succeeded_host_ids: Vec::new(),
        rollback_failed_host_ids: Vec::new(),
        last_executed_at_ms: None,
        current_batch: 0,
        step_logs: Vec::new(),
        last_verify: None,
        created_at_ms: now_ms(),
    };

    save_plan(store, &plan)?;
    let _ = store.audit_add(
        0,
        command,
        risk_level,
        &format!(
            "ops:change_plan_created id={} targets={} env={}",
            plan.id,
            plan.targets.len(),
            plan.env
        ),
        "pending_approval",
    );
    Ok(plan)
}
