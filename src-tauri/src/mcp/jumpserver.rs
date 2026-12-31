//! Ephemeral, read-only JumpServer Web grants. A grant ID identifies one consent
//! on one live terminal. It never resolves to a saved host, alias or local shell.
use super::{
    desktop_bridge,
    tools::{redacted_excerpt, DispatchErr, DispatchOk, MAX_OUTPUT_BYTES},
    McpSessionInfo, ServerShared,
};
use serde_json::{json, Value};

pub(super) const UNAVAILABLE: &str =
    "JumpServer Web grant unavailable or out of scope / JumpServer Web 授权已失效或不在允许范围内";

pub(super) fn reserved_sid(sid: &str) -> bool {
    sid.get(..4)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("jms:"))
}

fn valid_sid(sid: &str) -> bool {
    sid.strip_prefix("jms:")
        .is_some_and(|id| id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit()))
}

pub(super) fn only_web_targets(sids: &[String]) -> bool {
    !sids.is_empty() && sids.iter().all(|s| reserved_sid(s.trim()))
}

pub(super) fn live_grant(session: &McpSessionInfo) -> bool {
    valid_sid(&session.sid)
        && session.kind == "jumpserver"
        && session.connection_mode == "jumpserver_web"
        && session.host_id == 0
        && matches!(session.env.as_str(), "dev" | "staging" | "prod")
        && !session.config_stale
        && session.status == "connected"
        && session.verified
        && session.has_session
        && session.can_execute == Some(true)
}

pub(super) fn desktop_grants() -> Vec<McpSessionInfo> {
    crate::jumpserver::list_grants()
        .into_iter()
        .map(|g: crate::jumpserver::GrantInfo| McpSessionInfo {
            sid: g.sid,
            kind: "jumpserver".into(),
            label: g.label,
            env: g.env,
            exec_mode: "interactive_pty".into(),
            connection_mode: "jumpserver_web".into(),
            status: "connected".into(),
            status_label: super::status_label_for("connected"),
            verified: true,
            has_session: true,
            can_execute: Some(true),
            execution_status: "ready".into(),
            ..Default::default()
        })
        .filter(live_grant)
        .collect()
}

async fn check_grant(shared: &ServerShared, sid: &str, command: &str) -> Result<(), String> {
    if !valid_sid(sid) {
        return Err(UNAVAILABLE.into());
    }
    // PTY 上的控制字符、换行和过长输入可能被当作交互操作或被截断。
    if command.len() > 2048 || command.chars().any(char::is_control) {
        return Err("Use one short command line / 请使用不含控制字符的单行短命令".into());
    }
    let sessions = shared
        .backend
        .list_sessions_detailed(false, vec![sid.into()])
        .await?;
    let cfg = shared.config_snapshot();
    if !sessions
        .iter()
        .any(|s| s.sid == sid && live_grant(s) && cfg.is_session_allowed(s))
    {
        return Err(UNAVAILABLE.into());
    }
    shared.backend.check_readonly_exec(sid, command)
}

async fn run_granted_command(
    shared: &ServerShared,
    sid: &str,
    command: &str,
    timeout: u64,
) -> Result<String, String> {
    if let Some(dir) = shared.backend.desktop_bridge_data_dir() {
        // 桌面端再次校验授权与策略。桥接失败后不得重试或另开连接。
        let desc = desktop_bridge::load_active(dir).ok_or(UNAVAILABLE)?;
        let cfg = shared.config_snapshot();
        return desktop_bridge::call_tool_with_policy(
            &desc,
            "conch_exec_readonly",
            json!({ "sid": sid, "command": command, "timeout_secs": timeout }),
            timeout + 10,
            Some(&cfg.allowed_envs),
            Some("readonly"),
        )
        .await;
    }
    let result = shared
        .backend
        .exec_jumpserver_readonly(sid, command, timeout)
        .await?;
    if result.interrupted {
        return Err(
            "JumpServer command cancelled or timed out / JumpServer 命令已取消或超时".into(),
        );
    }
    let (output, capped) = redacted_excerpt(&result.output, MAX_OUTPUT_BYTES);
    Ok(json!({
        "output": output,
        "truncated": result.truncated || capped,
        "durationMs": result.duration_ms,
        "exitCode": result.code,
        "execMode": "interactive_pty",
    })
    .to_string())
}

pub(super) async fn exec_readonly(
    shared: &ServerShared,
    sid: &str,
    command: &str,
    args: &Value,
) -> Result<DispatchOk, DispatchErr> {
    // 拒绝的输入可能包含明文凭据，不能写进审计日志。
    check_grant(shared, sid, command)
        .await
        .map_err(|reason| (sid.into(), "jumpserver:readonly".into(), true, reason))?;
    let timeout = args
        .get("timeout_secs")
        .and_then(Value::as_u64)
        .unwrap_or(15)
        .clamp(1, 25);
    let audit = crate::redact::redact_sensitive(command);
    match run_granted_command(shared, sid, command, timeout).await {
        Ok(text) => Ok((sid.into(), audit, text)),
        Err(reason) => Err((
            sid.into(),
            audit,
            false,
            crate::redact::redact_sensitive(&reason),
        )),
    }
}
