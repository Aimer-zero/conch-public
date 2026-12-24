//! Human-approved change plan state machine, incremental crash-recovery persistence,
//! host identity re-verification, canary/batch/retry_failed execution, and partial rollback.

use super::{
    load_plan, now_ms, plan_requires_verification, save_plan, validate_verify_specs,
    verify::verify_change_checks_with_context, BusinessVerifySpec, ChangePlan, ChangeStepLog,
    ChangeVerifyReport, VerifiedPlanTarget,
};
use crate::{
    mcp::jobs::StreamExecOutcome,
    ops_engine::{auth::CallerAuthContext, runner::OpsRuntime},
    pty::{ExecResult, SessionManager},
    redact::redact_sensitive,
    scheduler::ephemeral_ssh,
    ssh,
    store::{Host, Store},
};
use std::{
    collections::HashSet,
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};
use tokio_util::sync::CancellationToken;

static INFLIGHT_PLANS: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();

fn inflight_plans() -> &'static Mutex<HashSet<String>> {
    INFLIGHT_PLANS.get_or_init(|| Mutex::new(HashSet::new()))
}

fn is_plan_inflight(plan_id: &str) -> bool {
    inflight_plans()
        .lock()
        .map(|s| s.contains(plan_id))
        .unwrap_or(false)
}

struct InflightPlanGuard {
    plan_id: String,
}

impl InflightPlanGuard {
    fn acquire(plan_id: &str) -> Result<Self, String> {
        let mut set = inflight_plans().lock().map_err(|e| e.to_string())?;
        if !set.insert(plan_id.to_string()) {
            return Err("该变更计划正在执行中，请等待当前步骤完成后再操作。".into());
        }
        Ok(Self {
            plan_id: plan_id.to_string(),
        })
    }
}

impl Drop for InflightPlanGuard {
    fn drop(&mut self) {
        if let Ok(mut set) = inflight_plans().lock() {
            set.remove(&self.plan_id);
        }
    }
}

/// Separate confirmed-deployed hosts from failed/unconfirmed hosts while remaining backward
/// compatible with pre-2.10.1 persisted plans that only stored `executed_host_ids` + `step_logs`.
pub(crate) fn effective_deploy_hosts(plan: &ChangePlan) -> (Vec<i64>, Vec<i64>) {
    let mut deployed: Vec<i64> = Vec::new();
    let mut failed: Vec<i64> = Vec::new();

    for &id in &plan.failed_deploy_host_ids {
        if !failed.contains(&id) {
            failed.push(id);
        }
    }
    for &id in &plan.deployed_host_ids {
        if !failed.contains(&id) && !deployed.contains(&id) {
            deployed.push(id);
        }
    }

    for &hid in &plan.executed_host_ids {
        if deployed.contains(&hid) || failed.contains(&hid) {
            continue;
        }
        let latest_deploy_log = plan.step_logs.iter().rev().find(|log| {
            log.host_id == hid
                && matches!(log.step.as_str(), "canary" | "batch" | "retry_failed")
        });
        match latest_deploy_log {
            Some(log) if log.ok => deployed.push(hid),
            Some(_) => failed.push(hid),
            None => {
                if matches!(plan.state.as_str(), "paused_failed" | "executing") {
                    failed.push(hid);
                } else {
                    deployed.push(hid);
                }
            }
        }
    }

    (deployed, failed)
}

/// Reconcile persisted plans after an application crash, force-quit, or restart:
/// - Orphaned `"executing"` plans (not actively running in this process) recover to `"paused_failed"`
///   with every unconfirmed touched host recorded in `failed_deploy_host_ids`.
/// - Orphaned `"rolling_back"` plans recover to `"rollback_partial_failed"` or `"rollback_failed"`
///   preserving every host already rolled back cleanly so retries skip recovered nodes.
pub(crate) fn recover_interrupted_plan_state(plan: &mut ChangePlan) -> bool {
    let mut changed = false;
    if !plan.executed_host_ids.is_empty()
        && plan.deployed_host_ids.is_empty()
        && plan.failed_deploy_host_ids.is_empty()
    {
        let (deployed, failed) = effective_deploy_hosts(plan);
        plan.deployed_host_ids = deployed;
        plan.failed_deploy_host_ids = failed;
        changed = true;
    }

    if is_plan_inflight(&plan.id) {
        return changed;
    }

    match plan.state.as_str() {
        "executing" => {
            let (deployed, mut failed) = effective_deploy_hosts(plan);
            for &hid in &plan.executed_host_ids {
                if !deployed.contains(&hid) && !failed.contains(&hid) {
                    failed.push(hid);
                }
            }
            plan.deployed_host_ids = deployed;
            plan.failed_deploy_host_ids = failed;
            plan.state = "paused_failed".into();
            true
        }
        "rolling_back" => {
            let (ok_ids, fail_ids, next_state) = compute_rollback_transition(
                &plan.executed_host_ids,
                &plan.rollback_succeeded_host_ids,
                &[],
            );
            plan.rollback_succeeded_host_ids = ok_ids;
            plan.rollback_failed_host_ids = fail_ids;
            plan.state = next_state.into();
            true
        }
        _ => changed,
    }
}

/// Pure rollback outcome transition evaluator:
/// - All touched hosts rolled back cleanly -> `"rolled_back"`
/// - Some succeeded, some failed -> `"rollback_partial_failed"` (allowing failed-only retry!)
/// - All attempted hosts failed (none succeeded) -> `"rollback_failed"`
pub(crate) fn compute_rollback_transition(
    touched_host_ids: &[i64],
    prev_succeeded: &[i64],
    attempt_results: &[(i64, bool)],
) -> (Vec<i64>, Vec<i64>, &'static str) {
    let mut succeeded: Vec<i64> = prev_succeeded
        .iter()
        .copied()
        .filter(|id| touched_host_ids.contains(id))
        .collect();
    succeeded.sort_unstable();
    succeeded.dedup();

    for &(hid, ok) in attempt_results {
        if !touched_host_ids.contains(&hid) {
            continue;
        }
        if ok {
            if !succeeded.contains(&hid) {
                succeeded.push(hid);
            }
        } else {
            succeeded.retain(|&x| x != hid);
        }
    }

    let failed: Vec<i64> = touched_host_ids
        .iter()
        .copied()
        .filter(|id| !succeeded.contains(id))
        .collect();

    let next_state = if failed.is_empty() {
        "rolled_back"
    } else if !succeeded.is_empty() {
        "rollback_partial_failed"
    } else {
        "rollback_failed"
    };
    (succeeded, failed, next_state)
}

/// Select the exact host IDs to target for rollback:
/// - On retry after partial/full rollback failure, strictly retry ONLY failed/unrecovered hosts.
/// - On first rollback, target all touched hosts not yet rolled back.
pub(crate) fn select_rollback_host_ids(plan: &ChangePlan) -> Vec<i64> {
    if matches!(
        plan.state.as_str(),
        "rollback_partial_failed" | "rollback_failed"
    ) && !plan.rollback_failed_host_ids.is_empty()
    {
        return plan
            .rollback_failed_host_ids
            .iter()
            .copied()
            .filter(|id| plan.executed_host_ids.contains(id))
            .collect();
    }
    plan.executed_host_ids
        .iter()
        .copied()
        .filter(|id| !plan.rollback_succeeded_host_ids.contains(id))
        .collect()
}

/// Re-verify saved host identity (`host_id` + `host:port` + `env`) immediately before mutating execution.
fn verify_host_identity(store: &Store, target: &VerifiedPlanTarget) -> Result<Host, String> {
    let live = store.host_by_id(target.host_id)?;
    let live_env = CallerAuthContext::normalize_env(&live.env);
    if live.host != target.host || live.port != target.port || live_env != target.env {
        return Err(format!(
            "主机「{}」(id={}) 的地址/端口/环境在计划创建后发生变更（计划 {}:{}/{} vs 当前 {}:{}/{}），已中止执行。",
            target.alias,
            target.host_id,
            target.host,
            target.port,
            target.env,
            live.host,
            live.port,
            live_env
        ));
    }
    Ok(live)
}

async fn exec_approved_mutation_on_host(
    store: &Mutex<Store>,
    mgr: &SessionManager,
    host: &Host,
    command: &str,
    timeout_secs: u64,
) -> Result<ExecResult, String> {
    let started = Instant::now();
    let eff_user = store
        .lock()
        .ok()
        .map(|s| crate::mcp::effective_host_username(&s, host))
        .unwrap_or_else(|| host.username.clone());
    let active_sid = mgr
        .mcp_sessions()
        .unwrap_or_default()
        .into_iter()
        .filter(|m| {
            m.kind == "ssh"
                && m.host_id == host.id
                && m.status != "disconnected"
                && m.matches_saved_host(host, &eff_user)
        })
        .max_by_key(|m| m.health_rank())
        .map(|m| m.sid);
    if let Some(sid) = active_sid {
        let exec_id = crate::mcp::tools::next_exec_id("chg");
        if let Ok(res) = mgr.exec_for_tool(&sid, command, timeout_secs, &exec_id).await {
            return Ok(res);
        }
    }
    let snapshots = {
        let s = store.lock().map_err(|e| e.to_string())?;
        ephemeral_ssh::resolve_unattended_chain_snapshots(&s, host.id)?
    };
    let chain = ephemeral_ssh::hydrate_unattended_chain(snapshots).await?;
    let cmd = command.to_string();
    let cancel = CancellationToken::new();
    let outcome = ephemeral_ssh::with_ephemeral_ssh(
        chain,
        Duration::from_secs(timeout_secs.saturating_add(15)),
        move |handle, _| async move {
            let mut buf = Vec::<u8>::new();
            let stream_res =
                ssh::exec_streaming(&handle, &cmd, timeout_secs, &cancel, |chunk| {
                    if buf.len() < 128 * 1024 {
                        buf.extend_from_slice(chunk);
                    }
                })
                .await;
            let text = String::from_utf8_lossy(&buf).to_string();
            match stream_res {
                StreamExecOutcome::Completed(code) => Ok(ExecResult {
                    output: text,
                    code,
                    duration_ms: started.elapsed().as_millis() as u64,
                    truncated: buf.len() >= 128 * 1024,
                    interrupted: false,
                }),
                StreamExecOutcome::TimedOut => Err(format!("变更命令超时（{timeout_secs}s）")),
                StreamExecOutcome::Cancelled => Err("变更执行已取消".into()),
                StreamExecOutcome::Failed(e) => Err(e),
            }
        },
    )
    .await?;
    Ok(outcome)
}

fn handle_approve_step(
    store: &Mutex<Store>,
    mut plan: ChangePlan,
    confirmation: &str,
) -> Result<ChangePlan, String> {
    if confirmation != "APPROVE_PLAN" {
        return Err("缺少明确审批确认令牌 APPROVE_PLAN".into());
    }
    if plan.state != "pending_approval" {
        return Err(format!("当前状态 {} 不可审批", plan.state));
    }
    plan.state = "approved".into();
    let s = store.lock().map_err(|e| e.to_string())?;
    save_plan(&s, &plan)?;
    let _ = s.audit_add(
        0,
        &plan.command,
        &plan.risk_level,
        &format!("ops:change_plan_approved id={}", plan.id),
        "approved",
    );
    Ok(plan)
}

#[allow(clippy::too_many_arguments)]
async fn handle_deploy_step<R: OpsRuntime>(
    store: &Mutex<Store>,
    mgr: &SessionManager,
    runtime: &R,
    auth: &CallerAuthContext,
    mut plan: ChangePlan,
    action: &str,
    confirmation: &str,
) -> Result<ChangePlan, String> {
    let expected_token = match action {
        "canary" => "APPROVE_CANARY",
        "batch" => "APPROVE_NEXT_BATCH",
        "retry_failed" => "APPROVE_RETRY_FAILED",
        _ => unreachable!(),
    };
    if confirmation != expected_token {
        return Err(format!("缺少明确人工确认令牌 {expected_token}"));
    }
    let _inflight = InflightPlanGuard::acquire(&plan.id)?;
    let (deployed_ids, failed_ids) = effective_deploy_hosts(&plan);
    let unconfirmed_touched: Vec<i64> = plan
        .executed_host_ids
        .iter()
        .copied()
        .filter(|id| !deployed_ids.contains(id))
        .collect();

    if action == "canary" && plan.state != "approved" {
        return Err("请先审批变更计划再执行首台灰度。".into());
    }
    if action == "batch" {
        if !failed_ids.is_empty() || !unconfirmed_touched.is_empty() {
            return Err(
                "存在部署失败或未确认成功的节点，禁止推进下一批次；请先重试失败节点部署（retry_failed）或执行回滚。"
                    .into(),
            );
        }
        if !matches!(plan.state.as_str(), "canary_verified" | "rolling") {
            return Err(
                "必须先通过首台灰度健康验证（canary_verified），才允许滚动其余批次（当前状态不可推进）。"
                    .into(),
            );
        }
        if plan_requires_verification(&plan.env, plan.targets.len()) {
            let has_passing_verify = plan
                .last_verify
                .as_ref()
                .is_some_and(|v| v.passed && !v.checks.is_empty());
            if !has_passing_verify {
                return Err(
                    "生产环境或多机变更缺少通过的业务健康检查记录，已禁止继续滚动下一批次。"
                        .into(),
                );
            }
        }
    }
    if action == "retry_failed" {
        if !matches!(
            plan.state.as_str(),
            "paused_failed" | "executed_unverified" | "observing"
        ) {
            return Err(format!("当前状态 {} 不可执行失败节点部署重试。", plan.state));
        }
        if failed_ids.is_empty() && unconfirmed_touched.is_empty() {
            return Err("当前没有需要重试的部署失败节点。".into());
        }
    }

    let mut retry_target_ids: Vec<i64> = failed_ids.clone();
    for id in &unconfirmed_touched {
        if !retry_target_ids.contains(id) {
            retry_target_ids.push(*id);
        }
    }

    let (batch_idx, batch_targets): (usize, Vec<VerifiedPlanTarget>) = match action {
        "canary" => (
            0,
            plan.targets
                .iter()
                .filter(|t| t.batch_index == 0)
                .cloned()
                .collect(),
        ),
        "retry_failed" => {
            let targets: Vec<VerifiedPlanTarget> = plan
                .targets
                .iter()
                .filter(|t| retry_target_ids.contains(&t.host_id))
                .cloned()
                .collect();
            let min_b = targets.iter().map(|t| t.batch_index).min().unwrap_or(0);
            (min_b, targets)
        }
        _ => {
            let requested_batch = plan.current_batch.max(1);
            let prior_incomplete = plan
                .targets
                .iter()
                .any(|t| t.batch_index < requested_batch && !deployed_ids.contains(&t.host_id));
            if prior_incomplete {
                return Err(
                    "前置批次仍有未确认部署成功的节点，已禁止跳过前置批次直接滚动后续节点。"
                        .into(),
                );
            }
            let pending_in_batch: Vec<VerifiedPlanTarget> = plan
                .targets
                .iter()
                .filter(|t| t.batch_index == requested_batch && !deployed_ids.contains(&t.host_id))
                .cloned()
                .collect();
            if !pending_in_batch.is_empty() {
                (requested_batch, pending_in_batch)
            } else if let Some(next_b) = plan
                .targets
                .iter()
                .filter(|t| !deployed_ids.contains(&t.host_id))
                .map(|t| t.batch_index)
                .min()
            {
                let targets = plan
                    .targets
                    .iter()
                    .filter(|t| t.batch_index == next_b && !deployed_ids.contains(&t.host_id))
                    .cloned()
                    .collect();
                (next_b, targets)
            } else {
                (requested_batch, Vec::new())
            }
        }
    };

    if batch_targets.is_empty() {
        if failed_ids.is_empty() && unconfirmed_touched.is_empty() {
            plan.deployed_host_ids = deployed_ids;
            plan.failed_deploy_host_ids.clear();
            plan.state = "completed".into();
            let s = store.lock().map_err(|e| e.to_string())?;
            save_plan(&s, &plan)?;
            return Ok(plan);
        }
        return Err("未找到可执行的待部署目标主机，请检查失败节点列表。".into());
    }

    let verified_hosts: Vec<(VerifiedPlanTarget, Host)> = {
        let s = store.lock().map_err(|e| e.to_string())?;
        let mut list = Vec::with_capacity(batch_targets.len());
        for t in &batch_targets {
            let h = verify_host_identity(&s, t)?;
            list.push((t.clone(), h));
        }
        list
    };

    plan.deployed_host_ids = deployed_ids;
    plan.failed_deploy_host_ids = retry_target_ids;
    plan.rollback_succeeded_host_ids.clear();
    plan.rollback_failed_host_ids.clear();
    plan.state = "executing".into();
    {
        let s = store.lock().map_err(|e| e.to_string())?;
        save_plan(&s, &plan)?;
    }

    let mut batch_failed = false;
    for (target, host) in &verified_hosts {
        if !plan.executed_host_ids.contains(&host.id) {
            plan.executed_host_ids.push(host.id);
        }
        plan.deployed_host_ids.retain(|&id| id != host.id);
        if !plan.failed_deploy_host_ids.contains(&host.id) {
            plan.failed_deploy_host_ids.push(host.id);
        }
        {
            let s = store.lock().map_err(|e| e.to_string())?;
            save_plan(&s, &plan)?;
        }

        match exec_approved_mutation_on_host(store, mgr, host, &plan.command, 45).await {
            Ok(exec) => {
                let ok = exec.code.unwrap_or(1) == 0;
                if ok {
                    plan.failed_deploy_host_ids.retain(|&id| id != host.id);
                    if !plan.deployed_host_ids.contains(&host.id) {
                        plan.deployed_host_ids.push(host.id);
                    }
                } else {
                    batch_failed = true;
                }
                plan.step_logs.push(ChangeStepLog {
                    step: action.into(),
                    timestamp_ms: now_ms(),
                    host_id: target.host_id,
                    alias: target.alias.clone(),
                    ok,
                    exit_code: exec.code,
                    output: redact_sensitive(&exec.output),
                });
            }
            Err(e) => {
                batch_failed = true;
                plan.step_logs.push(ChangeStepLog {
                    step: action.into(),
                    timestamp_ms: now_ms(),
                    host_id: target.host_id,
                    alias: target.alias.clone(),
                    ok: false,
                    exit_code: None,
                    output: redact_sensitive(&e),
                });
            }
        }
        plan.last_executed_at_ms = Some(now_ms());
        {
            let s = store.lock().map_err(|e| e.to_string())?;
            save_plan(&s, &plan)?;
        }
    }

    let has_deploy_failures = batch_failed || !plan.failed_deploy_host_ids.is_empty();

    let verify_outcome: Option<(String, usize)> = if has_deploy_failures {
        let failed_aliases: Vec<&str> = plan
            .targets
            .iter()
            .filter(|t| plan.failed_deploy_host_ids.contains(&t.host_id))
            .map(|t| t.alias.as_str())
            .collect();
        plan.last_verify = Some(ChangeVerifyReport {
            plan_id: Some(plan.id.clone()),
            passed: false,
            status: "failed".into(),
            inconclusive_count: 0,
            rollback_recommended: true,
            summary: format!(
                "变更命令在 {} 台节点执行失败（{}），已自动暂停并锁定状态推进；请重试失败节点部署或执行回滚。",
                plan.failed_deploy_host_ids.len(),
                failed_aliases.join(", ")
            ),
            elapsed_ms: 0,
            checks: vec![],
        });
        None
    } else if !plan.verify_specs.is_empty() {
        let ids: Vec<i64> = plan.deployed_host_ids.clone();
        match verify_change_checks_with_context(
            store,
            runtime,
            auth,
            None,
            &ids,
            &plan.verify_specs,
            20,
            plan.last_executed_at_ms,
            CancellationToken::new(),
        )
        .await
        {
            Ok(vrep) => {
                let outcome = (vrep.status.clone(), vrep.checks.len());
                plan.last_verify = Some(vrep);
                Some(outcome)
            }
            Err(e) => {
                plan.state = "executed_unverified".into();
                if let Ok(s) = store.lock() {
                    let _ = save_plan(&s, &plan);
                }
                return Err(e);
            }
        }
    } else {
        if plan_requires_verification(&plan.env, plan.targets.len()) {
            plan.last_verify = Some(ChangeVerifyReport {
                plan_id: Some(plan.id.clone()),
                passed: false,
                status: "inconclusive".into(),
                inconclusive_count: 0,
                rollback_recommended: false,
                summary: "变更命令已执行，但未配置业务/服务健康检查；已停留在「命令已执行，待验证」，须补充并至少通过 1 项健康检查后方可继续滚动。".into(),
                elapsed_ms: 0,
                checks: vec![],
            });
        }
        None
    };

    let remaining_min_batch = plan
        .targets
        .iter()
        .filter(|t| !plan.deployed_host_ids.contains(&t.host_id))
        .map(|t| t.batch_index)
        .min();
    let only_canary_deployed = plan.deployed_host_ids.iter().all(|id| {
        plan.targets
            .iter()
            .any(|t| t.host_id == *id && t.batch_index == 0)
    });

    let (next_state, next_batch): (&'static str, Option<usize>) = if has_deploy_failures {
        ("paused_failed", None)
    } else {
        match verify_outcome.as_ref().map(|(s, c)| (s.as_str(), *c)) {
            Some(("passed", check_count)) if check_count > 0 => match remaining_min_batch {
                None => ("completed", None),
                Some(1) if only_canary_deployed => ("canary_verified", Some(1)),
                Some(nb) => ("rolling", Some(nb)),
            },
            Some(("inconclusive", check_count)) if check_count > 0 => ("observing", None),
            Some(_) => ("paused_failed", None),
            None => {
                if plan_requires_verification(&plan.env, plan.targets.len()) {
                    ("executed_unverified", None)
                } else if remaining_min_batch.is_none() {
                    ("completed", None)
                } else {
                    ("executed_unverified", None)
                }
            }
        }
    };
    plan.state = next_state.into();
    if let Some(nb) = next_batch {
        plan.current_batch = nb;
    }

    let s = store.lock().map_err(|e| e.to_string())?;
    save_plan(&s, &plan)?;
    let _ = s.audit_add(
        0,
        &plan.command,
        &plan.risk_level,
        &format!(
            "ops:change_step action={action} batch={batch_idx} deployed={} failed={} next_state={}",
            plan.deployed_host_ids.len(),
            plan.failed_deploy_host_ids.len(),
            plan.state
        ),
        next_state,
    );
    Ok(plan)
}

async fn handle_verify_step<R: OpsRuntime>(
    store: &Mutex<Store>,
    runtime: &R,
    auth: &CallerAuthContext,
    mut plan: ChangePlan,
    confirmation: &str,
    override_verify_specs: Option<Vec<BusinessVerifySpec>>,
) -> Result<ChangePlan, String> {
    if confirmation != "RUN_VERIFY" {
        return Err("缺少明确验证确认令牌 RUN_VERIFY".into());
    }
    if is_plan_inflight(&plan.id) {
        return Err("该变更计划正在执行中，请等待当前步骤完成后再验证。".into());
    }
    if !matches!(
        plan.state.as_str(),
        "executed_unverified"
            | "observing"
            | "paused_failed"
            | "canary_verified"
            | "rolling"
            | "rollback_partial_failed"
            | "rollback_failed"
            | "rolled_back"
    ) {
        return Err(format!("当前状态 {} 不可执行补验。", plan.state));
    }
    if plan.executed_host_ids.is_empty() {
        return Err("尚无已执行变更的主机，请先执行首台灰度。".into());
    }
    let effective_specs = match override_verify_specs {
        Some(specs) if !specs.is_empty() => {
            validate_verify_specs(&specs)?;
            plan.verify_specs = specs.clone();
            specs
        }
        _ => plan.verify_specs.clone(),
    };
    if effective_specs.is_empty() {
        return Err(
            "请至少提供 1 项业务/服务健康检查（http / docker / 只读 command）再执行验证。".into(),
        );
    }
    let is_post_rollback = matches!(
        plan.state.as_str(),
        "rolled_back" | "rollback_partial_failed" | "rollback_failed"
    );
    let (deployed_ids, failed_ids) = effective_deploy_hosts(&plan);
    plan.deployed_host_ids = deployed_ids.clone();
    plan.failed_deploy_host_ids = failed_ids.clone();
    let unconfirmed_ids: Vec<i64> = plan
        .executed_host_ids
        .iter()
        .copied()
        .filter(|id| failed_ids.contains(id) || !deployed_ids.contains(id))
        .collect();
    let has_unconfirmed_deploys = !failed_ids.is_empty() || !unconfirmed_ids.is_empty();

    let mut vrep = verify_change_checks_with_context(
        store,
        runtime,
        auth,
        None,
        &plan.executed_host_ids,
        &effective_specs,
        20,
        if is_post_rollback {
            None
        } else {
            plan.last_executed_at_ms
        },
        CancellationToken::new(),
    )
    .await?;

    // CRITICAL P0 GUARD: If ANY attempted host failed or did not confirm deploy exit=0,
    // health checks may merely be observing the OLD still-healthy service!
    if !is_post_rollback && has_unconfirmed_deploys {
        let mut blocked_ids = failed_ids.clone();
        for id in &unconfirmed_ids {
            if !blocked_ids.contains(id) {
                blocked_ids.push(*id);
            }
        }
        let blocked_aliases: Vec<String> = blocked_ids
            .iter()
            .map(|id| {
                plan.targets
                    .iter()
                    .find(|t| t.host_id == *id)
                    .map(|t| t.alias.clone())
                    .unwrap_or_else(|| format!("host#{id}"))
            })
            .collect();
        let raw_summary = vrep.summary.clone();
        vrep.passed = false;
        vrep.status = "failed".into();
        vrep.rollback_recommended = true;
        vrep.summary = format!(
            "已拦截状态推进：仍有 {} 台节点变更命令执行失败或未确认成功（{}），健康检查通过不能替代部署成功；请先重试失败节点部署（retry_failed）或执行回滚。 | 探活详情：{}",
            blocked_ids.len(),
            blocked_aliases.join(", "),
            raw_summary
        );
        plan.last_verify = Some(vrep);
        plan.state = "paused_failed".into();
    } else {
        let verify_status = vrep.status.clone();
        let verified_ok = vrep.passed && !vrep.checks.is_empty();
        plan.last_verify = Some(vrep);
        if !is_post_rollback {
            if verified_ok {
                let remaining_min_batch = plan
                    .targets
                    .iter()
                    .filter(|t| !deployed_ids.contains(&t.host_id))
                    .map(|t| t.batch_index)
                    .min();
                let only_canary_deployed = deployed_ids.iter().all(|id| {
                    plan.targets
                        .iter()
                        .any(|t| t.host_id == *id && t.batch_index == 0)
                });
                match remaining_min_batch {
                    None => plan.state = "completed".into(),
                    Some(1) if only_canary_deployed => {
                        plan.state = "canary_verified".into();
                        plan.current_batch = 1;
                    }
                    Some(next_b) => {
                        plan.state = "rolling".into();
                        plan.current_batch = next_b;
                    }
                }
            } else if verify_status == "inconclusive" {
                plan.state = "observing".into();
            } else {
                plan.state = "paused_failed".into();
            }
        }
    }

    let effective_verify_status = plan
        .last_verify
        .as_ref()
        .map(|v| v.status.as_str())
        .unwrap_or("failed")
        .to_string();
    let effective_verified_ok = plan
        .last_verify
        .as_ref()
        .is_some_and(|v| v.passed && !v.checks.is_empty());
    let s = store.lock().map_err(|e| e.to_string())?;
    save_plan(&s, &plan)?;
    let _ = s.audit_add(
        0,
        &plan.command,
        &plan.risk_level,
        &format!(
            "ops:change_verify id={} post_rollback={} unconfirmed_deploys={} verify_status={} next_state={}",
            plan.id, is_post_rollback, has_unconfirmed_deploys, effective_verify_status, plan.state
        ),
        if effective_verified_ok {
            "verified"
        } else if effective_verify_status == "inconclusive" {
            "observing"
        } else {
            "paused_failed"
        },
    );
    Ok(plan)
}

async fn handle_rollback_step(
    store: &Mutex<Store>,
    mgr: &SessionManager,
    mut plan: ChangePlan,
    confirmation: &str,
) -> Result<ChangePlan, String> {
    if confirmation != "APPROVE_ROLLBACK" {
        return Err("缺少明确人工回滚确认令牌 APPROVE_ROLLBACK".into());
    }
    let _inflight = InflightPlanGuard::acquire(&plan.id)?;
    let rb_cmd = plan
        .rollback_command
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "该计划未定义可执行回滚命令，请人工介入恢复。".to_string())?
        .to_string();
    if plan.executed_host_ids.is_empty() {
        return Err("尚无已执行过变更的节点，无需回滚。".into());
    }

    let rollback_target_ids = select_rollback_host_ids(&plan);
    if rollback_target_ids.is_empty() {
        return Err("全部已执行节点均已回滚成功，无需重复回滚。".into());
    }
    let touched_targets: Vec<(VerifiedPlanTarget, Host)> = {
        let s = store.lock().map_err(|e| e.to_string())?;
        let mut list = Vec::new();
        for t in &plan.targets {
            if rollback_target_ids.contains(&t.host_id) {
                let h = verify_host_identity(&s, t)?;
                list.push((t.clone(), h));
            }
        }
        list
    };

    plan.state = "rolling_back".into();
    for &hid in &rollback_target_ids {
        if !plan.rollback_succeeded_host_ids.contains(&hid)
            && !plan.rollback_failed_host_ids.contains(&hid)
        {
            plan.rollback_failed_host_ids.push(hid);
        }
    }
    {
        let s = store.lock().map_err(|e| e.to_string())?;
        save_plan(&s, &plan)?;
    }

    let mut attempt_results: Vec<(i64, bool)> = Vec::with_capacity(touched_targets.len());
    for (target, host) in &touched_targets {
        let ok = match exec_approved_mutation_on_host(store, mgr, host, &rb_cmd, 45).await {
            Ok(exec) => {
                let ok = exec.code.unwrap_or(1) == 0;
                plan.step_logs.push(ChangeStepLog {
                    step: "rollback".into(),
                    timestamp_ms: now_ms(),
                    host_id: target.host_id,
                    alias: target.alias.clone(),
                    ok,
                    exit_code: exec.code,
                    output: redact_sensitive(&exec.output),
                });
                ok
            }
            Err(e) => {
                plan.step_logs.push(ChangeStepLog {
                    step: "rollback".into(),
                    timestamp_ms: now_ms(),
                    host_id: target.host_id,
                    alias: target.alias.clone(),
                    ok: false,
                    exit_code: None,
                    output: redact_sensitive(&e),
                });
                false
            }
        };
        attempt_results.push((target.host_id, ok));
        if ok {
            plan.rollback_failed_host_ids
                .retain(|&id| id != target.host_id);
            if !plan.rollback_succeeded_host_ids.contains(&target.host_id) {
                plan.rollback_succeeded_host_ids.push(target.host_id);
            }
        } else {
            plan.rollback_succeeded_host_ids
                .retain(|&id| id != target.host_id);
            if !plan.rollback_failed_host_ids.contains(&target.host_id) {
                plan.rollback_failed_host_ids.push(target.host_id);
            }
        }
        {
            let s = store.lock().map_err(|e| e.to_string())?;
            save_plan(&s, &plan)?;
        }
    }
    let (succeeded_ids, failed_ids, next_state) = compute_rollback_transition(
        &plan.executed_host_ids,
        &plan.rollback_succeeded_host_ids,
        &attempt_results,
    );
    plan.rollback_succeeded_host_ids = succeeded_ids;
    plan.rollback_failed_host_ids = failed_ids;
    plan.state = next_state.into();
    let s = store.lock().map_err(|e| e.to_string())?;
    save_plan(&s, &plan)?;
    let _ = s.audit_add(
        0,
        &rb_cmd,
        "cautious",
        &format!(
            "ops:change_rollback id={} attempted={} succeeded={} failed={}",
            plan.id,
            touched_targets.len(),
            plan.rollback_succeeded_host_ids.len(),
            plan.rollback_failed_host_ids.len()
        ),
        next_state,
    );
    Ok(plan)
}

/// Human-approved execution state machine (Desktop UI IPC ONLY — never directly exposed to LLMs).
pub async fn run_approved_plan_step<R: OpsRuntime>(
    store: &Mutex<Store>,
    mgr: &SessionManager,
    runtime: &R,
    plan_id: &str,
    action: &str,
    confirmation: &str,
    override_verify_specs: Option<Vec<BusinessVerifySpec>>,
) -> Result<ChangePlan, String> {
    let plan = {
        let s = store.lock().map_err(|e| e.to_string())?;
        load_plan(&s, plan_id)?
    };
    let auth = {
        let s = store.lock().map_err(|e| e.to_string())?;
        CallerAuthContext::for_agent(&s)
    };

    match action {
        "approve" => handle_approve_step(store, plan, confirmation),
        "canary" | "batch" | "retry_failed" => {
            handle_deploy_step(store, mgr, runtime, &auth, plan, action, confirmation).await
        }
        "verify" => {
            handle_verify_step(store, runtime, &auth, plan, confirmation, override_verify_specs)
                .await
        }
        "rollback" => handle_rollback_step(store, mgr, plan, confirmation).await,
        other => Err(format!("不支持的计划操作：{other}")),
    }
}
