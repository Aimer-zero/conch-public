//! Customer-side, short-lived resource grants. SSH diagnostics and change requests
//! require separate opt-ins in the desktop UI; invites cannot grant either.
mod approval;
mod checks;
mod command;
mod exec;
mod sampling;

pub(crate) use approval::validate_proposal;
pub(crate) use exec::{exec_specs, validate_exec};

use super::{now_epoch_ms, McpBackend, TauriMcpBackend};
use crate::store::{DbConnectionRecord, Store};
use conch_assist_proto::{format_key_fingerprint, parse_trust_key, Invitation};
use serde::Serialize;
use std::{
    collections::{HashMap, HashSet},
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};
use tauri::{AppHandle, Manager, State};
use tokio::{sync::oneshot, task::AbortHandle};
use tokio_util::sync::CancellationToken;

const MAX_RESOURCES: usize = 16;
const CHANGED: &str = "资源已变更，请重新检查并授权 / Resource changed. Review access again.";
const BUSY: &str = "请先断开当前共享 / Stop the active share first.";

#[derive(Clone)]
enum Endpoint {
    Ssh { sid: String, identity: Arc<()> },
    Database(Box<DbConnectionRecord>),
}

#[derive(Clone, Serialize)]
struct Resource {
    alias: String,
    name: String,
    engine: String,
    env: String,
    #[serde(skip)]
    endpoint: Endpoint,
}

struct Offer {
    id: u64,
    invitation: Invitation,
    resources: Vec<Resource>,
}

#[derive(Default, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ShareStatus {
    phase: &'static str,
    relay: String,
    fingerprint: String,
    expires_at_ms: u64,
    resources: Vec<Resource>,
    checks: u64,
    allow_commands: bool,
    allow_proposals: bool,
    error: Option<String>,
}

struct Active {
    id: u64,
    revoke: CancellationToken,
    task: AbortHandle,
    checks: Arc<AtomicU64>,
}

impl Drop for Active {
    fn drop(&mut self) {
        self.revoke.cancel();
        self.task.abort();
    }
}

#[derive(Default)]
struct LocalShare {
    revision: u64,
    pending: Option<Offer>,
    active: Option<Active>,
    status: ShareStatus,
}

#[derive(Clone, Default)]
pub(crate) struct ShareState(Arc<Mutex<LocalShare>>);

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Preview {
    id: u64,
    relay: String,
    fingerprint: String,
    expires_at_ms: u64,
    resources: Vec<Resource>,
    excluded_ssh: usize,
    insecure: bool,
    proposals_enabled: bool,
}

fn usable_ssh(s: &super::McpSessionInfo) -> bool {
    s.kind == "ssh"
        && !s.sid.trim().starts_with("host:")
        && s.exec_mode == "ssh_exec"
        && s.has_session
        && !s.config_stale
        // 历史的钥匙串读取失败与当前已建好的 SSH 子通道无关。自检仍走本地只读策略。
        && (s.can_execute != Some(false) || s.execution_status == "auth_required")
}

fn allowed_db(rec: &DbConnectionRecord) -> bool {
    matches!(rec.db_type.as_str(), "mysql" | "redis")
        && crate::sql_client::readonly_guard::parse_db_meta(&rec.options_json).mcp_access
            != "disabled"
}

fn discover(app: &AppHandle) -> Result<(Vec<Resource>, usize), String> {
    let backend = TauriMcpBackend { app: app.clone() };
    // 先固定连接实例，再读取供客户核对的标签，避免同一 sid 在预览期间被重新连接。
    let manager = app.state::<crate::pty::SessionManager>();
    let identities: HashMap<_, _> = manager
        .mcp_sessions()?
        .into_iter()
        .filter(usable_ssh)
        .filter_map(|s| {
            manager
                .connection_identity(&s.sid)
                .ok()
                .map(|id| (s.sid, id))
        })
        .collect();
    let mut resources = Vec::new();
    let mut excluded = 0;
    for s in backend
        .list_sessions()?
        .into_iter()
        .filter(|s| s.kind == "ssh")
    {
        if !usable_ssh(&s) {
            excluded += 1;
            continue;
        }
        let Ok(identity) = backend.capture_connection_identity(&s.sid) else {
            excluded += 1;
            continue;
        };
        if identities
            .get(&s.sid)
            .is_none_or(|prior| !Arc::ptr_eq(prior, &identity))
        {
            excluded += 1;
            continue;
        }
        resources.push(Resource {
            alias: format!("ssh-{}", resources.len() + 1),
            name: s.label,
            engine: "ssh".into(),
            env: s.env,
            endpoint: Endpoint::Ssh {
                sid: s.sid,
                identity,
            },
        });
    }
    let store = app.state::<Mutex<Store>>();
    let connections = store.lock().map_err(|_| CHANGED)?.db_connection_list()?;
    for db in connections.into_iter().filter(allowed_db) {
        resources.push(Resource {
            alias: format!("{}-{}", db.db_type, resources.len() + 1),
            name: db.name.clone(),
            engine: db.db_type.clone(),
            env: db.env_tag.clone(),
            endpoint: Endpoint::Database(Box::new(db)),
        });
    }
    Ok((resources, excluded))
}

fn parse_invite(text: &str) -> Result<Invitation, String> {
    if text.len() > 8192 {
        return Err("邀请内容过长 / Invitation too long".into());
    }
    let invite: Invitation = serde_json::from_str(text.trim())
        .map_err(|_| "请粘贴控制端复制的 Conch 诊断邀请 / Paste a Conch diagnostic invitation")?;
    invite.validate(now_epoch_ms())?;
    crate::mcp_client::validate_assist_relay_url(&invite.relay, invite.allow_insecure_ws)?;
    Ok(invite)
}

#[tauri::command]
pub(crate) async fn assist_share_preview(
    app: AppHandle,
    state: State<'_, ShareState>,
    invitation: String,
) -> Result<Preview, String> {
    let invite = parse_invite(&invitation)?;
    let fingerprint = format_key_fingerprint(&parse_trust_key(&invite.trust_key)?);
    let (resources, excluded_ssh) = discover(&app)?;
    let mut local = state.0.lock().map_err(|_| CHANGED)?;
    if local.active.is_some() {
        return Err(BUSY.into());
    }
    local.revision += 1;
    let id = local.revision;
    let proposals_enabled = app
        .state::<super::McpServerState>()
        .config
        .lock()
        .map_err(|_| CHANGED)?
        .allow_proposals;
    let preview = Preview {
        proposals_enabled,
        id,
        relay: invite.relay.clone(),
        insecure: invite.relay.trim().to_ascii_lowercase().starts_with("ws:"),
        fingerprint,
        expires_at_ms: invite.expires_at_ms,
        resources: resources.clone(),
        excluded_ssh,
    };
    local.pending = Some(Offer {
        id,
        invitation: invite,
        resources,
    });
    Ok(preview)
}

fn select(resources: &[Resource], aliases: &[String]) -> Result<Vec<Resource>, String> {
    let selected: HashSet<_> = aliases.iter().collect();
    if selected.is_empty() || selected.len() != aliases.len() || aliases.len() > MAX_RESOURCES {
        return Err("请选择 1 至 16 个不同的资源 / Choose 1 to 16 distinct resources".into());
    }
    let permitted: Vec<_> = resources
        .iter()
        .filter(|r| selected.contains(&r.alias))
        .cloned()
        .collect();
    if permitted.len() != selected.len() {
        return Err(CHANGED.into());
    }
    Ok(permitted)
}

#[tauri::command]
pub(crate) async fn assist_share_check(
    app: AppHandle,
    state: State<'_, ShareState>,
    id: u64,
    aliases: Vec<String>,
) -> Result<serde_json::Value, String> {
    let resources = {
        let local = state.0.lock().map_err(|_| CHANGED)?;
        let offer = local
            .pending
            .as_ref()
            .filter(|o| o.id == id)
            .ok_or(CHANGED)?;
        offer.invitation.validate(now_epoch_ms())?;
        select(&offer.resources, &aliases)?
    };
    let diagnostics = checks::Diagnostics::new(
        app,
        resources,
        CancellationToken::new(),
        Arc::new(AtomicU64::new(0)),
    );
    let result = diagnostics.check_access().await;
    // 自检只在客户本地展示连通性，不把命令输出带回界面。
    Ok(serde_json::Value::Array(result["results"].as_array().ok_or(CHANGED)?.iter().map(|r|serde_json::json!({
        "target":r["target"],"ok":r["ok"],"error":r["error"],"durationMs":r["duration_ms"]
    })).collect()))
}

// 自检通过只表示预设可用。额外的命令权限还要求已保存主机并满足当前 MCP 环境范围。
fn validate_command_scope(app: &AppHandle, resources: &[Resource]) -> Result<(), String> {
    let mut ssh = resources.iter().filter(|r| r.engine == "ssh").peekable();
    if ssh.peek().is_none() {
        return Err(CHANGED.into());
    }
    for target in ssh {
        if approval::verify_shared_ssh(app, target).is_err() {
            return Err(format!(
                "{} 仅支持预设检查，请核对已保存的 SSH 连接和 MCP 环境权限。 / Only preset checks are available for {}. Check the saved SSH host and MCP environment scope.",
                target.alias, target.alias
            ));
        }
    }
    Ok(())
}

#[tauri::command]
pub(crate) async fn assist_share_start(
    app: AppHandle,
    state: State<'_, ShareState>,
    id: u64,
    aliases: Vec<String>,
    minutes: u64,
    allow_commands: Option<bool>,
    allow_proposals: Option<bool>,
) -> Result<ShareStatus, String> {
    if !matches!(minutes, 15 | 30 | 60 | 120) {
        return Err("无效授权时长 / Invalid duration".into());
    }
    let mut local = state.0.lock().map_err(|_| CHANGED)?;
    if local.active.is_some() {
        return Err(BUSY.into());
    }
    let offer = local
        .pending
        .as_ref()
        .filter(|o| o.id == id)
        .ok_or(CHANGED)?;
    let resources = select(&offer.resources, &aliases)?;
    offer.invitation.validate(now_epoch_ms())?;
    let allow_commands = allow_commands.unwrap_or(false);
    let allow_proposals = allow_proposals.unwrap_or(false);
    if allow_commands || allow_proposals {
        validate_command_scope(&app, &resources)?;
    }
    if allow_proposals
        && !app
            .state::<super::McpServerState>()
            .config
            .lock()
            .map_err(|_| CHANGED)?
            .allow_proposals
    {
        return Err("Enable MCP change proposals first / 请先在 MCP 设置中开启变更提案".into());
    }
    let mut invite = local.pending.take().ok_or(CHANGED)?.invitation;
    invite.expires_at_ms = invite.expires_at_ms.min(now_epoch_ms() + minutes * 60000);
    let status = ShareStatus {
        phase: "connecting",
        allow_commands,
        allow_proposals,
        relay: invite.relay.clone(),
        fingerprint: format_key_fingerprint(&parse_trust_key(&invite.trust_key)?),
        expires_at_ms: invite.expires_at_ms,
        resources: resources.clone(),
        ..Default::default()
    };
    let revoke = CancellationToken::new();
    let checks = Arc::new(AtomicU64::new(0));
    let approvals = allow_proposals
        .then(|| approval::Approvals::new(app.clone(), revoke.clone(), invite.expires_at_ms));
    let tools = checks::Diagnostics::with_grant(
        app,
        resources,
        revoke.clone(),
        checks.clone(),
        allow_commands,
        approvals,
        invite.expires_at_ms,
    );
    let shared = state.inner().clone();
    let task = tauri::async_runtime::spawn(async move {
        let result = serve(&shared, id, invite, tools).await;
        if let Ok(mut local) = shared.0.lock() {
            if local.active.as_ref().is_some_and(|s| s.id == id) {
                local.status = ShareStatus {
                    phase: "ended",
                    error: result.err(),
                    ..Default::default()
                };
                local.active.take();
            }
        }
    });
    local.active = Some(Active {
        id,
        revoke,
        task: task.inner().abort_handle(),
        checks,
    });
    local.status = status.clone();
    Ok(status)
}

async fn serve(
    state: &ShareState,
    id: u64,
    invite: Invitation,
    tools: Arc<checks::Diagnostics>,
) -> Result<(), String> {
    let url =
        crate::mcp_client::validate_assist_relay_url(&invite.relay, invite.allow_insecure_ws)?;
    let timeout = invite.validate(now_epoch_ms())?;
    let (tx, mut rx) = oneshot::channel();
    let cancel = tools.revoke.clone();
    let run = async {
        crate::mcp_client::remote_assist::check_share_relay(&url).await?;
        conch_probe::run_shared_diagnostics(&invite, tools, cancel.cancelled(), tx).await
    };
    tokio::pin!(run);
    let connection_error = "无法连接中继，请检查地址、配对码及控制端是否在线 / Check the relay address, pairing code and controller.";
    let failure = |e: String| {
        if e.contains("authentication") || e.contains("ControllerAuth") {
            "控制端身份校验失败，请重新获取邀请并核对指纹 / Controller authentication failed. Verify a new invitation.".to_string()
        } else {
            connection_error.to_string()
        }
    };
    let deadline = tokio::time::sleep(timeout);
    tokio::pin!(deadline);
    tokio::select! {
        biased;
        result = &mut run => return result.map_err(failure),
        result = &mut rx => { result.map_err(|_| connection_error)?; },
        _ = tokio::time::sleep(timeout.min(Duration::from_secs(25))) => return Err(connection_error.into()),
    }
    {
        let mut local = state.0.lock().map_err(|_| CHANGED)?;
        if local.active.as_ref().is_none_or(|s| s.id != id) {
            return Err(CHANGED.into());
        }
        local.status.phase = "connected";
    }
    tokio::select! {
        result = &mut run => result.map_err(failure),
        _ = &mut deadline => Ok(()),
    }
}

#[tauri::command]
pub(crate) fn assist_share_status(state: State<'_, ShareState>) -> Result<ShareStatus, String> {
    let local = state.0.lock().map_err(|_| CHANGED)?;
    let mut status = local.status.clone();
    status.checks = local
        .active
        .as_ref()
        .map_or(0, |s| s.checks.load(Ordering::Relaxed));
    if status.phase.is_empty() {
        status.phase = "idle";
    }
    Ok(status)
}

#[tauri::command]
pub(crate) fn assist_share_stop(state: State<'_, ShareState>) -> Result<(), String> {
    let mut local = state.0.lock().map_err(|_| CHANGED)?;
    local.pending = None;
    local.active.take();
    local.status = ShareStatus::default();
    Ok(())
}
