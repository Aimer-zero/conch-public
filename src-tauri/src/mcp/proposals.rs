//! Opt-in human-approved MCP 2.0 change proposals (`conch_propose_exec`,
//! `conch_propose_kube_rollout`) modeled on `crate::auth::Challenges`.
//!
//! Every proposal fails closed unless `allow_proposals` is explicitly enabled,
//! passes environment scope whitelist + sensitive/deny policy checks (which
//! human approval can never override), captures the live session connection
//! identity BEFORE prompting so reconnects cannot retarget an approval, waits
//! for explicit desktop confirmation with RAII cleanup, and records distinct
//! outcomes in `audit_log`.

use super::{
    tools::{
        check_kube_context_scope, check_session_scope, next_exec_id, redact_and_cap, redacted_excerpt, str_arg,
        ToolOutcome, MAX_OUTPUT_BYTES,
    },
    McpBackend, McpConfig, ServerShared,
};
use crate::{agent_policy, agent_tools, redact::redact_sensitive};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};
use tokio::sync::oneshot;

static PROPOSAL_SEQ: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpProposalEvent {
    pub id: String,
    pub tool: String,
    pub target_label: String,
    pub env: String,
    pub command: String,
    pub diff_preview: String,
    pub risk_level: String,
    pub risk_reason: String,
    pub reason: String,
    pub expires_at_ms: u64,
}

#[derive(Debug, Clone)]
pub struct ProposalDecision {
    pub approved: bool,
    pub note: Option<String>,
}

struct PendingProposal {
    responder: oneshot::Sender<ProposalDecision>,
}

#[derive(Default)]
pub struct PendingProposals {
    pending: Mutex<HashMap<String, PendingProposal>>,
}

impl PendingProposals {
    pub fn insert(
        &self,
        event: McpProposalEvent,
    ) -> Result<oneshot::Receiver<ProposalDecision>, String> {
        let (tx, rx) = oneshot::channel();
        let mut guard = self.pending.lock().map_err(|e| e.to_string())?;
        let id = event.id;
        guard.insert(
            id,
            PendingProposal {
                responder: tx,
            },
        );
        Ok(rx)
    }

    pub fn remove(&self, id: &str) {
        if let Ok(mut guard) = self.pending.lock() {
            guard.remove(id);
        }
    }

    pub fn respond(&self, id: &str, approved: bool, note: Option<String>) -> Result<(), String> {
        let pending = {
            let mut guard = self.pending.lock().map_err(|e| e.to_string())?;
            guard
                .remove(id.trim())
                .ok_or_else(|| "审批提案不存在、已超时或已处理。".to_string())?
        };
        let clean_note = note
            .map(|n| n.trim().chars().take(500).collect::<String>())
            .filter(|n| !n.is_empty());
        pending
            .responder
            .send(ProposalDecision {
                approved,
                note: clean_note,
            })
            .map_err(|_| "审批提案已超时或被取消。".to_string())
    }

    pub fn cancel_all(&self) {
        if let Ok(mut guard) = self.pending.lock() {
            guard.clear();
        }
    }

    pub fn active_count(&self) -> usize {
        self.pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .len()
    }

}

pub(super) struct ProposalGuard {
    proposals: Arc<PendingProposals>,
    backend: Arc<dyn McpBackend>,
    id: String,
}

impl Drop for ProposalGuard {
    fn drop(&mut self) {
        self.proposals.remove(&self.id);
        self.backend.emit_proposal_closed(&self.id);
    }
}

pub(crate) fn is_proposal_tool(name: &str) -> bool {
    matches!(name, "conch_propose_exec" | "conch_propose_kube_rollout")
}

pub fn proposal_tool_definitions() -> Vec<Value> {
    vec![
        json!({
            "name": "conch_propose_exec",
            "description": "提议在指定已连接会话上执行一条变更命令（需在 Conch 桌面端弹出审批窗口并由用户点击批准后才执行；永远无法绕过敏感路径或禁止规则，重连后原审批自动失效）。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "sid": { "type": "string", "description": "目标会话 ID（来自 conch_list_sessions）" },
                    "command": { "type": "string", "description": "提议执行的精确命令" },
                    "reason": { "type": "string", "description": "为什么需要执行该变更（展示给审批人）" },
                    "timeout_secs": { "type": "integer", "minimum": 1, "maximum": 30, "description": "批准后的命令执行超时秒数（默认 20，上限 30）" }
                },
                "required": ["sid", "command", "reason"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "conch_propose_kube_rollout",
            "description": "提议对 Kubernetes 工作负载执行受控变更（restart / undo / scale），不支持 sudo 与 --all-namespaces；需经 Conch 桌面端人工弹窗批准后才执行。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "context": { "type": "string", "description": "可选：本机 kubeconfig context 名称（未传 sid 时使用）" },
                    "namespace": { "type": "string", "description": "目标命名空间（必填）" },
                    "resource": { "type": "string", "enum": ["deployment", "statefulset", "daemonset"], "description": "工作负载类型" },
                    "name": { "type": "string", "description": "工作负载名称" },
                    "action": { "type": "string", "enum": ["restart", "undo", "scale"], "description": "变更动作" },
                    "replicas": { "type": "integer", "minimum": 0, "maximum": 1000, "description": "仅 action=scale 时必填的目标副本数" },
                    "to_revision": { "type": "integer", "minimum": 1, "maximum": 1000000, "description": "仅 action=undo 可选的目标修订版本" },
                    "sid": { "type": "string", "description": "可选：在指定远端 SSH 会话执行；省略则在本机安全执行 argv" },
                    "runtime": { "type": "string", "enum": ["kubectl", "k3s"], "description": "可选：kubectl 或 k3s" },
                    "reason": { "type": "string", "description": "变更原因（展示给审批人）" }
                },
                "required": ["namespace", "resource", "name", "action", "reason"],
                "additionalProperties": false
            }
        }),
    ]
}

fn next_proposal_id() -> String {
    let ms = now_millis();
    format!("mcp-prop-{ms:x}-{}", PROPOSAL_SEQ.fetch_add(1, Ordering::Relaxed))
}

fn now_millis() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

enum ApprovalOutcome {
    Approved(Option<String>),
    Rejected(Option<String>),
    Timeout,
    Cancelled,
}

/// 弹窗和等待通道必须一起释放，远程协助撤销时同样关闭桌面审批。
pub(super) fn open_desktop_prompt(
    proposals: Arc<PendingProposals>,
    backend: Arc<dyn McpBackend>,
    event: McpProposalEvent,
) -> Result<(ProposalGuard, oneshot::Receiver<ProposalDecision>), String> {
    let rx = proposals.insert(event.clone())?;
    let guard = ProposalGuard { proposals, backend, id: event.id.clone() };
    guard.backend.emit_proposal(&event)?;
    Ok((guard, rx))
}

async fn request_human_approval(
    shared: &ServerShared,
    event: McpProposalEvent,
    wait_secs: u64,
) -> Result<ApprovalOutcome, String> {
    let (_guard, rx) = open_desktop_prompt(shared.proposals.clone(), shared.backend.clone(), event)?;
    match tokio::time::timeout(Duration::from_secs(wait_secs.max(1)), rx).await {
        Ok(Ok(decision)) => {
            if decision.approved {
                Ok(ApprovalOutcome::Approved(decision.note))
            } else {
                Ok(ApprovalOutcome::Rejected(decision.note))
            }
        }
        Ok(Err(_)) => Ok(ApprovalOutcome::Cancelled),
        Err(_) => Ok(ApprovalOutcome::Timeout),
    }
}

fn blocked_outcome(
    shared: &ServerShared,
    tool: &str,
    target: &str,
    audit_cmd: &str,
    reason: &str,
    elapsed: u64,
) -> ToolOutcome {
    shared
        .backend
        .record_audit(audit_cmd, &format!("MCP {tool}: {reason}"), "mcp_proposal_blocked");
    shared.push_log(tool, target, false, elapsed, reason);
    ToolOutcome {
        text: redact_and_cap(reason, 4096),
        is_error: true,
    }
}

pub(crate) async fn call_proposal_tool(
    shared: &ServerShared,
    name: &str,
    args: &Value,
) -> ToolOutcome {
    // Headless `conch mcp-serve` has no GUI window of its own; enforce local scope & allow_proposals
    // first, then bridge interactive approval popups to the running Conch Desktop process.
    if let Some(dir) = shared.backend.desktop_bridge_data_dir() {
        let started = Instant::now();
        let cfg = shared.config_snapshot();
        if !cfg.allow_proposals {
            return blocked_outcome(
                shared,
                name,
                "-",
                name,
                "受控变更提案未启用（默认只读模式）。请在 Conch「设置 → 本地 MCP 服务」中显式开启「受控变更提案」。",
                started.elapsed().as_millis() as u64,
            );
        }
        if name == "conch_propose_exec" {
            let sid = match str_arg(args, "sid") {
                Ok(v) => v,
                Err(e) => {
                    return blocked_outcome(
                        shared,
                        name,
                        "-",
                        name,
                        &e,
                        started.elapsed().as_millis() as u64,
                    );
                }
            };
            if let Err(e) = check_session_scope(shared, sid) {
                return blocked_outcome(
                    shared,
                    name,
                    sid,
                    name,
                    &e,
                    started.elapsed().as_millis() as u64,
                );
            }
        }
        let Some(desc) = super::desktop_bridge::load_active(dir) else {
            return blocked_outcome(
                shared,
                name,
                "-",
                name,
                "受控弹窗提案需要 Conch 桌面端运行以弹出人工审批窗口；请先启动 Conch 桌面端，或使用 conch_change_plan 创建待审批的变更计划。",
                started.elapsed().as_millis() as u64,
            );
        };
        let timeout_secs = cfg.proposal_timeout_secs.saturating_add(45).max(60);
        return match super::desktop_bridge::call_tool_with_policy(
            &desc,
            name,
            args.clone(),
            timeout_secs,
            Some(&cfg.allowed_envs),
            Some(cfg.normalized_access_level()),
        )
        .await
        {
            Ok(text) => ToolOutcome {
                text,
                is_error: false,
            },
            Err(err) => blocked_outcome(
                shared,
                name,
                "-",
                name,
                &err,
                started.elapsed().as_millis() as u64,
            ),
        };
    }

    match name {
        "conch_propose_exec" => handle_propose_exec(shared, args).await,
        "conch_propose_kube_rollout" => handle_propose_kube_rollout(shared, args).await,
        other => blocked_outcome(
            shared,
            other,
            "-",
            other,
            &format!("未知提案工具：{other}"),
            0,
        ),
    }
}

async fn handle_propose_exec(shared: &ServerShared, args: &Value) -> ToolOutcome {
    let tool = "conch_propose_exec";
    let started = Instant::now();
    let cfg = shared.config_snapshot();
    if !cfg.allow_proposals {
        return blocked_outcome(
            shared,
            tool,
            "-",
            tool,
            "受控变更提案未启用（默认只读模式）。请在 Conch「设置 → 本地 MCP 服务」中显式开启「受控变更提案」。",
            started.elapsed().as_millis() as u64,
        );
    }
    let sid = match str_arg(args, "sid") {
        Ok(v) => v,
        Err(e) => return blocked_outcome(shared, tool, "-", tool, &e, started.elapsed().as_millis() as u64),
    };
    let command = match str_arg(args, "command") {
        Ok(v) => v,
        Err(e) => return blocked_outcome(shared, tool, sid, tool, &e, started.elapsed().as_millis() as u64),
    };
    if command.len() > 8192 {
        return blocked_outcome(shared, tool, sid, tool, "命令过长（上限 8192 字节）。", started.elapsed().as_millis() as u64);
    }
    let reason = match str_arg(args, "reason") {
        Ok(v) => v,
        Err(e) => return blocked_outcome(shared, tool, sid, command, &e, started.elapsed().as_millis() as u64),
    };
    let session = match check_session_scope(shared, sid) {
        Ok(s) => s,
        Err(e) => return blocked_outcome(shared, tool, sid, command, &e, started.elapsed().as_millis() as u64),
    };
    if agent_policy::is_sensitive_command(command) {
        return blocked_outcome(
            shared,
            tool,
            sid,
            command,
            "命令涉及敏感凭据或受保护路径，禁止通过 MCP 提案执行（人工审批不可覆盖）。",
            started.elapsed().as_millis() as u64,
        );
    }
    let resolved_sid = session.sid.as_str();
    if let Err(deny_reason) = shared.backend.check_denial_only(resolved_sid, command) {
        return blocked_outcome(
            shared,
            tool,
            resolved_sid,
            command,
            &deny_reason,
            started.elapsed().as_millis() as u64,
        );
    }

    // Capture verified connection identity BEFORE prompting user so a reconnect cannot retarget.
    let identity = match shared.backend.capture_connection_identity(resolved_sid) {
        Ok(id) => id,
        Err(e) => {
            return blocked_outcome(
                shared,
                tool,
                resolved_sid,
                command,
                &e,
                started.elapsed().as_millis() as u64,
            );
        }
    };

    let (mut risk_level, mut risk_reason) = shared.backend.assess_risk(command);
    let display_env = if session.kind == "local" {
        "local".to_string()
    } else {
        session.env.clone()
    };
    if display_env == "prod" && risk_level != "dangerous" {
        risk_level = "dangerous".into();
        risk_reason = format!("生产环境（PROD）变更 · {risk_reason}");
    }

    let wait_secs = cfg.proposal_timeout_secs.max(1);
    let event = McpProposalEvent {
        id: next_proposal_id(),
        tool: tool.into(),
        target_label: session.label.clone(),
        env: display_env,
        command: command.into(),
        diff_preview: format!("目标会话：{}\n执行命令：{command}", session.label),
        risk_level,
        risk_reason,
        reason: redact_sensitive(reason).chars().take(600).collect(),
        expires_at_ms: now_millis().saturating_add(wait_secs.saturating_mul(1000)),
    };

    match request_human_approval(shared, event, wait_secs).await {
        Ok(ApprovalOutcome::Approved(note)) => {
            // Re-verify live policy and denial rules after approval before dispatching.
            if !shared.config_snapshot().allow_proposals {
                return blocked_outcome(
                    shared,
                    tool,
                    sid,
                    command,
                    "受控变更提案在审批期间已关闭，未执行命令。",
                    started.elapsed().as_millis() as u64,
                );
            }
            if let Err(e) = check_session_scope(shared, resolved_sid) {
                return blocked_outcome(shared, tool, resolved_sid, command, &e, started.elapsed().as_millis() as u64);
            }
            if let Err(e) = shared.backend.check_denial_only(resolved_sid, command) {
                return blocked_outcome(shared, tool, resolved_sid, command, &e, started.elapsed().as_millis() as u64);
            }
            let exec_timeout = args
                .get("timeout_secs")
                .and_then(Value::as_u64)
                .unwrap_or(20)
                .clamp(1, 30);
            let exec_id = next_exec_id("propose");
            // Independent post-approval execution budget so human approval wait never eats into command time.
            let exec_budget = Duration::from_secs(exec_timeout + 5);
            let exec_outcome = tokio::time::timeout(
                exec_budget,
                shared.backend.exec_session_bound(
                    resolved_sid,
                    command,
                    exec_timeout,
                    &exec_id,
                    Some(&identity),
                ),
            )
            .await
            .unwrap_or_else(|_| Err(format!("批准后命令执行超时（{}s）。", exec_budget.as_secs())));
            match exec_outcome
            {
                Ok(res) => {
                    let elapsed = started.elapsed().as_millis() as u64;
                    let audit_reason = match &note {
                        Some(n) => format!("MCP 变更提案已批准（{reason}；备注：{n}）"),
                        None => format!("MCP 变更提案已批准（{reason}）"),
                    };
                    shared
                        .backend
                        .record_audit(command, &audit_reason, "mcp_proposal_approved");
                    shared.push_log(tool, sid, true, elapsed, &format!("[已批准] {command}"));
                    let (output, capped) = redacted_excerpt(&res.output, MAX_OUTPUT_BYTES);
                    let payload = json!({
                        "approved": true,
                        "target": session.label,
                        "decisionNote": note,
                        "exitCode": res.code,
                        "durationMs": res.duration_ms,
                        "truncated": res.truncated || capped,
                        "output": output,
                    });
                    ToolOutcome {
                        text: redact_sensitive(&serde_json::to_string_pretty(&payload).unwrap_or_default()),
                        is_error: false,
                    }
                }
                Err(err) => {
                    let elapsed = started.elapsed().as_millis() as u64;
                    shared.backend.record_audit(
                        command,
                        &format!("MCP 变更提案批准后执行失败：{err}"),
                        "mcp_proposal_blocked",
                    );
                    shared.push_log(tool, sid, false, elapsed, &err);
                    ToolOutcome {
                        text: redact_and_cap(&err, 4096),
                        is_error: true,
                    }
                }
            }
        }
        Ok(ApprovalOutcome::Rejected(note)) => {
            let elapsed = started.elapsed().as_millis() as u64;
            let msg = match &note {
                Some(n) => format!("用户拒绝了变更提案：{n}"),
                None => "用户拒绝了变更提案，命令未执行。".into(),
            };
            shared
                .backend
                .record_audit(command, &msg, "mcp_proposal_rejected");
            shared.push_log(tool, sid, false, elapsed, &msg);
            ToolOutcome {
                text: redact_and_cap(&msg, 2048),
                is_error: true,
            }
        }
        Ok(ApprovalOutcome::Timeout) | Ok(ApprovalOutcome::Cancelled) => {
            let elapsed = started.elapsed().as_millis() as u64;
            let msg = format!("变更提案审批超时（{wait_secs} 秒内未获批准），已自动拒绝。");
            shared
                .backend
                .record_audit(command, &msg, "mcp_proposal_timeout");
            shared.push_log(tool, sid, false, elapsed, &msg);
            ToolOutcome {
                text: msg,
                is_error: true,
            }
        }
        Err(err) => blocked_outcome(
            shared,
            tool,
            sid,
            command,
            &format!("无法发起桌面审批弹窗：{err}"),
            started.elapsed().as_millis() as u64,
        ),
    }
}

async fn handle_propose_kube_rollout(shared: &ServerShared, args: &Value) -> ToolOutcome {
    let tool = "conch_propose_kube_rollout";
    let started = Instant::now();
    let cfg = shared.config_snapshot();
    if !cfg.allow_proposals {
        return blocked_outcome(
            shared,
            tool,
            "kube",
            tool,
            "受控变更提案未启用（默认只读模式）。请在 Conch「设置 → 本地 MCP 服务」中显式开启「受控变更提案」。",
            started.elapsed().as_millis() as u64,
        );
    }
    if args.get("sudo").and_then(Value::as_bool).unwrap_or(false) {
        return blocked_outcome(shared, tool, "kube", "kube_rollout(sudo)", "MCP 受控变更不支持 sudo。", started.elapsed().as_millis() as u64);
    }
    if args.get("all_namespaces").and_then(Value::as_bool).unwrap_or(false) {
        return blocked_outcome(shared, tool, "kube", "kube_rollout(all_namespaces)", "MCP 受控变更禁止跨命名空间（--all-namespaces）。", started.elapsed().as_millis() as u64);
    }
    let namespace = match str_arg(args, "namespace") {
        Ok(v) => v,
        Err(e) => return blocked_outcome(shared, tool, "kube", tool, &e, started.elapsed().as_millis() as u64),
    };
    let resource = match str_arg(args, "resource") {
        Ok(v) => v,
        Err(e) => return blocked_outcome(shared, tool, "kube", tool, &e, started.elapsed().as_millis() as u64),
    };
    let name = match str_arg(args, "name") {
        Ok(v) => v,
        Err(e) => return blocked_outcome(shared, tool, "kube", tool, &e, started.elapsed().as_millis() as u64),
    };
    let action = match str_arg(args, "action") {
        Ok(v) => v,
        Err(e) => return blocked_outcome(shared, tool, "kube", tool, &e, started.elapsed().as_millis() as u64),
    };
    let reason = match str_arg(args, "reason") {
        Ok(v) => v,
        Err(e) => return blocked_outcome(shared, tool, "kube", tool, &e, started.elapsed().as_millis() as u64),
    };
    let verb = match action {
        "restart" => "rollout_restart",
        "undo" => "rollout_undo",
        "scale" => "scale",
        other => {
            return blocked_outcome(
                shared,
                tool,
                "kube",
                tool,
                &format!("不支持的 K8s 变更动作：{other}（仅支持 restart / undo / scale）"),
                started.elapsed().as_millis() as u64,
            );
        }
    };

    let mut render_spec = json!({
        "verb": verb,
        "namespace": namespace,
        "resource": resource,
        "name": name,
    });
    if let Some(ctx) = args.get("context").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) {
        render_spec["context"] = json!(ctx);
    }
    if let Some(rt) = args.get("runtime").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) {
        render_spec["runtime"] = json!(rt);
    }
    if let Some(rep) = args.get("replicas") {
        render_spec["replicas"] = rep.clone();
    }
    if let Some(rev) = args.get("to_revision") {
        render_spec["to_revision"] = rev.clone();
    }

    let argv = match agent_tools::render_kube_change_argv(&render_spec.to_string()) {
        Ok(v) => v,
        Err(e) => return blocked_outcome(shared, tool, "kube", tool, &e, started.elapsed().as_millis() as u64),
    };
    let command = agent_tools::join_argv(&argv);

    let sid_opt = args
        .get("sid")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let ctx_opt = args
        .get("context")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let (target_key, target_label, env, bound_identity, check_kube_scope) = if let Some(sid) = sid_opt {
        let session = match check_session_scope(shared, sid) {
            Ok(s) => s,
            Err(e) => return blocked_outcome(shared, tool, sid, &command, &e, started.elapsed().as_millis() as u64),
        };
        let is_local = session.kind == "local";
        let need_kube_scope = ctx_opt.is_some() || is_local;
        let kube_env = if need_kube_scope {
            match check_kube_context_scope(shared, ctx_opt).await {
                Ok((_, env)) => Some(env),
                Err(e) => return blocked_outcome(shared, tool, sid, &command, &e, started.elapsed().as_millis() as u64),
            }
        } else {
            None
        };
        if let Err(e) = shared.backend.check_denial_only(sid, &command) {
            return blocked_outcome(shared, tool, sid, &command, &e, started.elapsed().as_millis() as u64);
        }
        let identity = match shared.backend.capture_connection_identity(sid) {
            Ok(id) => id,
            Err(e) => return blocked_outcome(shared, tool, sid, &command, &e, started.elapsed().as_millis() as u64),
        };
        let env = if is_local {
            kube_env.unwrap_or_default()
        } else if session.env == "prod" || kube_env.as_deref() == Some("prod") {
            "prod".to_string()
        } else {
            kube_env
                .filter(|e| !e.is_empty())
                .unwrap_or_else(|| session.env.clone())
        };
        (
            sid.to_string(),
            format!("{} · {namespace}/{resource}/{name}", session.label),
            env,
            Some(identity),
            need_kube_scope,
        )
    } else {
        let (ctx_label, env) = match check_kube_context_scope(shared, ctx_opt).await {
            Ok(pair) => pair,
            Err(e) => return blocked_outcome(shared, tool, "kube", &command, &e, started.elapsed().as_millis() as u64),
        };
        (
            format!("kube:{ctx_label}"),
            format!("k8s:{ctx_label} · {namespace}/{resource}/{name}"),
            env,
            None,
            true,
        )
    };

    let diff_preview = match action {
        "restart" => format!("动作：滚动重启工作负载\nNamespace: {namespace}\nWorkload: {resource}/{name}\nCommand: {command}"),
        "undo" => {
            let rev = args
                .get("to_revision")
                .and_then(Value::as_u64)
                .map(|r| format!("revision {r}"))
                .unwrap_or_else(|| "上一个修订版本".into());
            format!("动作：回滚工作负载至 {rev}\nNamespace: {namespace}\nWorkload: {resource}/{name}\nCommand: {command}")
        }
        "scale" => {
            let rep = args.get("replicas").and_then(Value::as_u64).unwrap_or(0);
            format!("动作：调整副本数 -> {rep}\nNamespace: {namespace}\nWorkload: {resource}/{name}\nCommand: {command}")
        }
        _ => command.clone(),
    };

    let is_zero_scale = action == "scale" && args.get("replicas").and_then(Value::as_u64) == Some(0);
    let (risk_level, risk_reason) = if env == "prod" {
        ("dangerous".to_string(), format!("生产集群（PROD）工作负载变更 · {action}"))
    } else if is_zero_scale {
        ("dangerous".to_string(), "副本数将缩容至 0（可能导致服务中断）".to_string())
    } else {
        ("cautious".to_string(), format!("Kubernetes 工作负载变更（{}）需要人工确认", McpConfig::normalize_scope_env(&env).to_uppercase()))
    };

    let wait_secs = cfg.proposal_timeout_secs.max(1);
    let event = McpProposalEvent {
        id: next_proposal_id(),
        tool: tool.into(),
        target_label: target_label.clone(),
        env,
        command: command.clone(),
        diff_preview,
        risk_level,
        risk_reason,
        reason: redact_sensitive(reason).chars().take(600).collect(),
        expires_at_ms: now_millis().saturating_add(wait_secs.saturating_mul(1000)),
    };

    match request_human_approval(shared, event, wait_secs).await {
        Ok(ApprovalOutcome::Approved(note)) => {
            if !shared.config_snapshot().allow_proposals {
                return blocked_outcome(shared, tool, &target_key, &command, "受控变更提案在审批期间已关闭，未执行变更。", started.elapsed().as_millis() as u64);
            }
            let exec_res = if let Some(sid) = sid_opt {
                if let Err(e) = check_session_scope(shared, sid) {
                    return blocked_outcome(shared, tool, sid, &command, &e, started.elapsed().as_millis() as u64);
                }
                if check_kube_scope {
                    if let Err(e) = check_kube_context_scope(shared, ctx_opt).await {
                        return blocked_outcome(shared, tool, sid, &command, &e, started.elapsed().as_millis() as u64);
                    }
                }
                if let Err(e) = shared.backend.check_denial_only(sid, &command) {
                    return blocked_outcome(shared, tool, sid, &command, &e, started.elapsed().as_millis() as u64);
                }
                let exec_id = next_exec_id("propose-kube");
                tokio::time::timeout(
                    Duration::from_secs(35),
                    shared
                        .backend
                        .exec_session_bound(sid, &command, 30, &exec_id, bound_identity.as_ref()),
                )
                .await
                .unwrap_or_else(|_| Err("批准后 Kubernetes 变更执行超时（35s）。".into()))
                .map(|r| (r.output, r.code))
            } else {
                if let Err(e) = check_kube_context_scope(shared, ctx_opt).await {
                    return blocked_outcome(shared, tool, &target_key, &command, &e, started.elapsed().as_millis() as u64);
                }
                let resolved_kc = match ctx_opt {
                    Some(ctx) => shared.backend.resolve_kubeconfig(ctx).await,
                    None => None,
                };
                tokio::time::timeout(
                    Duration::from_secs(35),
                    shared
                        .backend
                        .exec_local_argv(&argv, 30, resolved_kc),
                )
                .await
                .unwrap_or_else(|_| Err("批准后 Kubernetes 变更执行超时（35s）。".into()))
            };
            match exec_res {
                Ok((output, exit_code)) => {
                    let elapsed = started.elapsed().as_millis() as u64;
                    let audit_reason = match &note {
                        Some(n) => format!("MCP K8s 变更提案已批准（{reason}；备注：{n}）"),
                        None => format!("MCP K8s 变更提案已批准（{reason}）"),
                    };
                    shared
                        .backend
                        .record_audit(&command, &audit_reason, "mcp_proposal_approved");
                    shared.push_log(tool, &target_key, true, elapsed, &format!("[已批准] {command}"));
                    let payload = json!({
                        "approved": true,
                        "target": target_label,
                        "decisionNote": note,
                        "command": command,
                        "exitCode": exit_code,
                        "output": redact_and_cap(&output, MAX_OUTPUT_BYTES),
                    });
                    ToolOutcome {
                        text: redact_sensitive(&serde_json::to_string_pretty(&payload).unwrap_or_default()),
                        is_error: false,
                    }
                }
                Err(err) => {
                    let elapsed = started.elapsed().as_millis() as u64;
                    shared.backend.record_audit(&command, &format!("MCP K8s 变更执行失败：{err}"), "mcp_proposal_blocked");
                    shared.push_log(tool, &target_key, false, elapsed, &err);
                    ToolOutcome {
                        text: redact_and_cap(&err, 4096),
                        is_error: true,
                    }
                }
            }
        }
        Ok(ApprovalOutcome::Rejected(note)) => {
            let elapsed = started.elapsed().as_millis() as u64;
            let msg = match &note {
                Some(n) => format!("用户拒绝了 K8s 变更提案：{n}"),
                None => "用户拒绝了 K8s 变更提案，变更未执行。".into(),
            };
            shared.backend.record_audit(&command, &msg, "mcp_proposal_rejected");
            shared.push_log(tool, &target_key, false, elapsed, &msg);
            ToolOutcome {
                text: redact_and_cap(&msg, 2048),
                is_error: true,
            }
        }
        Ok(ApprovalOutcome::Timeout) | Ok(ApprovalOutcome::Cancelled) => {
            let elapsed = started.elapsed().as_millis() as u64;
            let msg = format!("K8s 变更提案审批超时（{wait_secs} 秒内未获批准），已自动拒绝。");
            shared.backend.record_audit(&command, &msg, "mcp_proposal_timeout");
            shared.push_log(tool, &target_key, false, elapsed, &msg);
            ToolOutcome {
                text: msg,
                is_error: true,
            }
        }
        Err(err) => blocked_outcome(
            shared,
            tool,
            &target_key,
            &command,
            &format!("无法发起桌面审批弹窗：{err}"),
            started.elapsed().as_millis() as u64,
        ),
    }
}
