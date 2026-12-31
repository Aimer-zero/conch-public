//! Remote proposals only submit a request or read its status. The decision stays on this desktop.
use super::{checks::decode, now_epoch_ms, usable_ssh, Endpoint, Resource, CHANGED};
use crate::{
    agent_policy,
    mcp::{
        effective_host_username, generate_token,
        proposals::{open_desktop_prompt, McpProposalEvent, ProposalDecision},
        tools::redacted_excerpt,
        McpBackend, McpConfig, McpServerState, McpSessionInfo, TauriMcpBackend,
    },
    pty::{ExecResult, SessionManager},
    store::{Host, Store},
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};
use tauri::{AppHandle, Manager};
use tokio::{sync::oneshot, time::Instant};
use tokio_util::sync::CancellationToken;

const BLOCKED: &str = "Local policy blocked this proposal / 本机策略已阻止该提案";
const INVALID: &str = "Invalid command proposal / 变更提案参数无效";
const BUSY: &str = "A proposal is already active / 已有提案正在审批或执行";
const MISSING: &str = "Proposal not found in this share / 当前共享中没有此提案";
const TOOL: &str = crate::mcp::assist::PROPOSE_EXEC;

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum Request {
    Submit {
        alias: String,
        command: String,
        reason: String,
    },
    Status {
        proposal_id: String,
    },
}

impl Request {
    fn parse(params: &Value) -> Result<Self, String> {
        // 提交和查询仅接受各自的字段，控制端不能指定审批结果或更换待审目标。
        let request: Self = decode(params).map_err(|_| INVALID)?;
        let valid = match &request {
            Self::Submit {
                alias,
                command,
                reason,
            } => {
                alias
                    .strip_prefix("ssh-")
                    .and_then(|n| n.parse::<usize>().ok())
                    .is_some_and(|n| n > 0 && *alias == format!("ssh-{n}"))
                    && allowed_command(command)
                    && valid_reason(reason)
            }
            Self::Status { proposal_id } => {
                !proposal_id.trim().is_empty()
                    && proposal_id.chars().count() <= 128
                    && !proposal_id.chars().any(char::is_control)
            }
        };
        if valid {
            Ok(request)
        } else {
            Err(INVALID.into())
        }
    }
}

pub(crate) fn validate_proposal(params: &Value) -> Result<(), String> {
    Request::parse(params).map(|_| ())
}

pub(super) struct Approvals {
    desktop: Arc<TauriMcpBackend>,
    revoke: CancellationToken,
    expires_at_ms: u64,
    latest: Mutex<Option<Arc<Change>>>,
}

impl Drop for Approvals {
    fn drop(&mut self) {
        self.revoke.cancel();
    }
}

struct Change {
    desktop: Arc<TauriMcpBackend>,
    revoke: CancellationToken,
    share_expires_ms: u64,
    proposal_id: String,
    target: Resource,
    command: String,
    progress: Mutex<Progress>,
}

#[derive(Serialize)]
struct Progress {
    status: &'static str,
    expires_at_ms: u64,
    #[serde(flatten)]
    result: Option<Output>,
}

#[derive(Serialize)]
struct Output {
    exit_code: Option<i32>,
    duration_ms: u64,
    truncated: bool,
    output: String,
}

impl Approvals {
    pub(super) fn new(app: AppHandle, revoke: CancellationToken, expires_at_ms: u64) -> Self {
        Self {
            desktop: Arc::new(TauriMcpBackend { app }),
            revoke: revoke.child_token(),
            expires_at_ms,
            latest: Mutex::new(None),
        }
    }

    pub(super) fn request(&self, resources: &[Resource], args: &Value) -> Result<Value, String> {
        if self.revoke.is_cancelled() || now_epoch_ms() >= self.expires_at_ms {
            return Err(CHANGED.into());
        }
        let request = Request::parse(args).inspect_err(|_| {
            self.desktop
                .record_audit(TOOL, INVALID, "mcp_proposal_blocked");
        })?;
        match request {
            Request::Status { proposal_id } => {
                let change = self
                    .latest
                    .lock()
                    .map_err(|_| MISSING)?
                    .as_ref()
                    .filter(|c| c.proposal_id == proposal_id)
                    .cloned()
                    .ok_or(MISSING)?;
                change.snapshot()
            }
            Request::Submit {
                alias,
                command,
                reason,
            } => {
                let result = self.submit(resources, &alias, command, &reason);
                if let Err(error) = &result {
                    // 非法输入可能包含凭据，拒绝时只记录本地错误类别。
                    self.desktop
                        .record_audit(TOOL, error, "mcp_proposal_blocked");
                }
                result
            }
        }
    }

    fn submit(
        &self,
        resources: &[Resource],
        alias: &str,
        command: String,
        reason: &str,
    ) -> Result<Value, String> {
        let mut latest = self.latest.lock().map_err(|_| BLOCKED)?;
        if let Some(previous) = latest.as_ref() {
            if matches!(
                previous.progress.lock().map_err(|_| BLOCKED)?.status,
                "pending" | "running"
            ) {
                return Err(BUSY.into());
            }
        }
        let target = resources
            .iter()
            .find(|r| r.alias == alias && r.engine == "ssh")
            .ok_or(INVALID)?;
        let change = self.new_change(target, command)?;
        let initial = change.open(reason)?;
        *latest = Some(change);
        Ok(initial)
    }

    fn new_change(&self, target: &Resource, command: String) -> Result<Arc<Change>, String> {
        // 轮询号与桌面审批号彼此独立，远端永远拿不到本机确认所用的 id。
        let mut nonce = [0u8; 16];
        getrandom::fill(&mut nonce).map_err(|_| BLOCKED)?;
        Ok(Arc::new(Change {
            desktop: self.desktop.clone(),
            revoke: self.revoke.clone(),
            share_expires_ms: self.expires_at_ms,
            proposal_id: format!("assist-{:032x}", u128::from_be_bytes(nonce)),
            target: target.clone(),
            command,
            progress: Mutex::new(Progress {
                status: "pending",
                expires_at_ms: 0,
                result: None,
            }),
        }))
    }
}

fn unsafe_display_char(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

pub(crate) fn valid_reason(reason: &str) -> bool {
    !reason.trim().is_empty()
        && reason.chars().count() <= 500
        && !reason.chars().any(unsafe_display_char)
}

fn literal_name(name: &str, allow_dot: bool) -> bool {
    name.as_bytes()
        .first()
        .is_some_and(u8::is_ascii_alphanumeric)
        && name.bytes().all(|b| {
            b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_') || (allow_dot && b == b'.')
        })
}

pub(crate) fn allowed_command(command: &str) -> bool {
    if command.len() > 128 || !command.is_ascii() {
        return false;
    }
    // 只接受精确的单行字面量，拒绝额外参数、引号、提权、通配符和 shell 语法。
    match command.split(' ').collect::<Vec<_>>().as_slice() {
        ["systemctl", "start" | "stop" | "restart", unit] => {
            literal_name(unit.strip_suffix(".service").unwrap_or(unit), false)
        }
        ["docker", "start" | "stop" | "restart", container] => literal_name(container, true),
        ["ethtool", "-G", iface, "rx", size] => {
            agent_policy::is_safe_interface_name(iface)
                && !size.starts_with('0')
                && size.bytes().all(|b| b.is_ascii_digit())
                && size.parse::<u16>().is_ok_and(|n| (16..=4096).contains(&n))
        }
        _ => false,
    }
}

async fn wait_for_customer(
    decision: oneshot::Receiver<ProposalDecision>,
    revoke: &CancellationToken,
    deadline: Instant,
) -> Result<ProposalDecision, &'static str> {
    if Instant::now() >= deadline {
        return Err("expired");
    }
    tokio::select! {
        biased;
        _ = revoke.cancelled() => Err("cancelled"),
        _ = tokio::time::sleep_until(deadline) => Err("expired"),
        reply = decision => reply.map_err(|_| "cancelled"),
    }
}

// 已保存主机变更或删除后，不允许用旧的环境标签继续执行或读取缓存结果。
pub(super) fn verify_shared_ssh(
    app: &AppHandle,
    target: &Resource,
) -> Result<McpSessionInfo, &'static str> {
    let Endpoint::Ssh { sid, identity } = &target.endpoint else {
        return Err(INVALID);
    };
    let manager = app.state::<SessionManager>();
    let mut session = manager
        .mcp_sessions()
        .map_err(|_| CHANGED)?
        .into_iter()
        .find(|s| s.sid == *sid && s.host_id > 0 && usable_ssh(s))
        .ok_or(CHANGED)?;
    {
        let storage = app.state::<Mutex<Store>>();
        let store = storage.lock().map_err(|_| BLOCKED)?;
        let host = store.host_by_id(session.host_id).map_err(|_| CHANGED)?;
        let username = effective_host_username(&store, &host);
        verify_saved_host(target, &session, &host, &username)?;
        session.env = host.env;
    }
    {
        let mcp = app.state::<McpServerState>();
        let config = mcp.config.lock().map_err(|_| BLOCKED)?;
        if !config.is_env_allowed(&session.env) {
            return Err(BLOCKED);
        }
    }
    if !Arc::ptr_eq(
        identity,
        &manager.connection_identity(sid).map_err(|_| CHANGED)?,
    ) {
        return Err(CHANGED);
    }
    Ok(session)
}

fn verify_saved_host(
    target: &Resource,
    session: &McpSessionInfo,
    host: &Host,
    username: &str,
) -> Result<(), &'static str> {
    if host.env != target.env
        || session.label != target.name
        || session.label.chars().any(unsafe_display_char)
        || session.username.is_empty()
        || session.username != username
        || !session.host.eq_ignore_ascii_case(&host.host)
        || session.port != host.port
    {
        return Err(CHANGED);
    }
    Ok(())
}

fn audit_note(note: &str) -> String {
    let plain: String = note
        .chars()
        .map(|c| if unsafe_display_char(c) { ' ' } else { c })
        .collect();
    crate::redact::redact_sensitive(&conch_assist_proto::redact_text(&plain))
}

impl Change {
    fn open(self: &Arc<Self>, reason: &str) -> Result<Value, String> {
        let event = self.prompt(reason)?;
        let expiry = event.expires_at_ms;
        let deadline =
            Instant::now() + Duration::from_millis(expiry.saturating_sub(now_epoch_ms()));
        self.progress.lock().map_err(|_| BLOCKED)?.expires_at_ms = expiry;
        let initial = self.snapshot()?;
        let proposals = self.desktop.app.state::<McpServerState>().proposals.clone();
        let (guard, decision) =
            open_desktop_prompt(proposals, self.desktop.clone(), event).map_err(|_| BLOCKED)?;
        let change = self.clone();
        tokio::spawn(async move {
            let answer = wait_for_customer(decision, &change.revoke, deadline).await;
            drop(guard);
            let result = match answer {
                Ok(decision) => change.after_decision(decision, expiry, deadline).await,
                Err(status) => Err(status),
            };
            change.finish(result);
        });
        Ok(initial)
    }

    fn snapshot(&self) -> Result<Value, String> {
        let (mut response, has_output) = {
            let state = self.progress.lock().map_err(|_| MISSING)?;
            (json!(&*state), state.result.is_some())
        };
        // 对本次要返回的快照复核，避免检查时仍在执行、序列化时已带上结果。
        if has_output {
            self.authorize()?;
        }
        response["proposal_id"] = json!(self.proposal_id);
        response["alias"] = json!(self.target.alias);
        Ok(response)
    }

    fn prompt(&self, reason: &str) -> Result<McpProposalEvent, &'static str> {
        let (target_label, timeout) = self.authorize()?;
        self.audit("mcp_proposal_pending", None)?;
        let expires_at_ms = self
            .share_expires_ms
            .min(now_epoch_ms().saturating_add(timeout.saturating_mul(1000)));
        let (_, risk) = self.desktop.assess_risk(&self.command);
        let env = McpConfig::normalize_scope_env(&self.target.env);
        let reason = conch_assist_proto::redact_text(reason);
        Ok(McpProposalEvent {
            id: generate_token().map_err(|_| BLOCKED)?,
            tool: TOOL.into(),
            target_label: target_label.clone(),
            env: env.into(),
            command: self.command.clone(),
            diff_preview: format!(
                "远程协助 / Remote Assist · {} · {env}\n{target_label}\n批准后仅执行一次，脱敏结果将返回远端。\nRuns once. Redacted output will be shared.",
                self.target.alias
            ),
            risk_level: "dangerous".into(),
            risk_reason: format!("远程变更 / Remote change · {risk}"),
            reason: crate::redact::redact_sensitive(&reason),
            expires_at_ms,
        })
    }

    fn check_grant(&self) -> Result<u64, &'static str> {
        if self.revoke.is_cancelled() || now_epoch_ms() >= self.share_expires_ms {
            return Err(CHANGED);
        }
        let mcp = self.desktop.app.state::<McpServerState>();
        let config = mcp.config.lock().map_err(|_| BLOCKED)?;
        if !config.allow_proposals || !config.is_env_allowed(&self.target.env) {
            return Err(BLOCKED);
        }
        Ok(config.proposal_timeout_secs)
    }

    // 待审批、批准后派发和返回结果都走相同的实时校验，轮询不会重复写审批审计。
    fn authorize(&self) -> Result<(String, u64), &'static str> {
        self.check_grant()?;
        if agent_policy::is_sensitive_command(&self.command)
            || conch_assist_proto::redact_text(&self.command) != self.command
        {
            return Err(BLOCKED);
        }
        let session = verify_shared_ssh(&self.desktop.app, &self.target)?;
        self.desktop
            .check_denial_only(&session.sid, &self.command)
            .map_err(|_| BLOCKED)?;
        Ok((session.label, self.check_grant()?))
    }

    fn audit(&self, action: &str, note: Option<&str>) -> Result<(), &'static str> {
        let mut reason = format!(
            "{TOOL} · {} · {} · {} · {}",
            self.proposal_id, self.target.alias, self.target.name, self.target.env
        );
        if let Some(note) = note {
            reason.push_str(" · ");
            reason.push_str(&audit_note(note));
        }
        let storage = self.desktop.app.state::<Mutex<Store>>();
        let store = storage.lock().map_err(|_| BLOCKED)?;
        store
            .audit_add(0, &self.command, "mcp", &reason, action)
            .map_err(|_| BLOCKED)
    }

    async fn after_decision(
        &self,
        decision: ProposalDecision,
        expiry: u64,
        deadline: Instant,
    ) -> Result<ExecResult, &'static str> {
        // 备注只进入客户本地的决定审计，不加入远程进度和执行结果。
        let action = if decision.approved {
            "mcp_proposal_approved"
        } else {
            "mcp_proposal_rejected"
        };
        self.audit(action, decision.note.as_deref())
            .map_err(|_| "blocked")?;
        if !decision.approved {
            return Err("rejected");
        }
        self.execute(expiry, deadline).await
    }

    async fn execute(&self, expiry: u64, deadline: Instant) -> Result<ExecResult, &'static str> {
        let Endpoint::Ssh { sid, identity } = &self.target.endpoint else {
            return Err("blocked");
        };
        self.authorize().map_err(|_| "blocked")?;
        let manager = self.desktop.app.state::<SessionManager>();
        let id = generate_token().map_err(|_| "blocked")?;
        let now = now_epoch_ms();
        if now >= expiry || Instant::now() >= deadline {
            return Err("expired");
        }
        if self.revoke.is_cancelled() {
            return Err("cancelled");
        }
        self.progress.lock().map_err(|_| "blocked")?.status = "running";
        // 使用授权时的独立 SSH 子通道，不跟随交互终端的 su 或其他账户切换。
        let run = manager.exec_bound(sid, &self.command, 20, &id, Some(identity));
        tokio::pin!(run);
        let stopped = tokio::select! {
            biased;
            _ = self.revoke.cancelled() => "cancelled",
            _ = tokio::time::sleep(Duration::from_millis(self.share_expires_ms.saturating_sub(now))) => "expired",
            result = &mut run => return result.map_err(|_| "failed"),
        };
        // 取消后继续驱动 SSH 的关闭流程。已发送的命令可能生效，绝不自动重试。
        let _ = manager.abort_exec(sid, &id);
        let _ = tokio::time::timeout(Duration::from_secs(3), run).await;
        Err(stopped)
    }

    fn finish(&self, result: Result<ExecResult, &'static str>) {
        let (status, output) = match result {
            Err(status) => (status, None),
            Ok(result) => {
                let success = !result.interrupted && result.code == Some(0);
                (
                    if success { "succeeded" } else { "failed" },
                    Some(redact_output(result)),
                )
            }
        };
        if status != "rejected" {
            let _ = self.audit(&format!("mcp_proposal_{status}"), None);
        }
        if let Ok(mut progress) = self.progress.lock() {
            progress.status = status;
            progress.result = output;
        }
    }
}

fn redact_output(result: ExecResult) -> Output {
    let plain: String = result
        .output
        .chars()
        .filter(|c| !unsafe_display_char(*c) || matches!(*c, '\n' | '\t'))
        .collect();
    let safe = conch_assist_proto::redact_text(&plain);
    let (output, capped) = redacted_excerpt(&safe, 4096);
    Output {
        exit_code: result.code,
        duration_ms: result.duration_ms,
        truncated: result.truncated || capped,
        output,
    }
}
