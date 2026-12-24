//! Agent session persistence, rules, settings, command execution, LLM streaming, and ZModem cancel commands.

use super::{with_store, with_store_read, StoreState};
use crate::pty::SessionManager;
use crate::store::Store;
use serde::Serialize;
use tauri::{Emitter, Manager, State};

/// 本地风险裁决（M3）：custom 暂传空数组，用户自定义规则接线在 M4 设置页。
#[tauri::command(async)]
pub fn rules_test(state: StoreState<'_>, command: String) -> Result<crate::rules::Verdict, String> {
    with_store(state, |s| Ok(crate::rules::assess(&command, &crate::rules::stored_rules(s)?)))
}

/// 设置项读取（无记录返回 null）。
#[tauri::command(async)]
pub fn settings_get<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
    state: StoreState<'_>,
    key: String,
) -> Result<Option<String>, String> {
    with_store_read(&app, state, |s| s.setting_get(&key))
}

/// 设置项写入（UPSERT）。
#[tauri::command(async)]
pub fn settings_set(state: StoreState<'_>, key: String, value: String) -> Result<(), String> {
    crate::preferences::validate_setting(&key, &value)?;
    with_store(state, |s| s.setting_set(&key, &value))
}

#[tauri::command(async)]
pub fn settings_compare_set(state: StoreState<'_>, key: String, expected: Option<String>, value: String) -> Result<(), String> {
    crate::preferences::validate_setting(&key, &value)?;
    with_store(state, |s| s.setting_compare_set(&key, expected.as_deref(), &value))
}

/// 新建 agent 会话，返回自增 id（hostId 为 camelCase：Tauri 2 invoke 参数映射铁律，
/// 前端须传 hostId；Rust 侧保持简报原文的 camelCase 参数名，故豁免 snake_case lint）。
#[allow(non_snake_case)]
#[tauri::command(async)]
pub fn agent_session_create(
    state: StoreState<'_>,
    mgr: tauri::State<'_, SessionManager>,
    sid: String,
    hostId: i64,
    title: String,
    mode: String,
    model: String,
) -> Result<i64, String> {
    let scope = mgr.agent_scope(&sid)?;
    with_store(state, |s| {
        s.agent_session_create(hostId, &title, &mode, &model, &scope)
    })
}

#[tauri::command(async)]
pub fn agent_session_latest(state: StoreState<'_>, mgr: tauri::State<'_, SessionManager>, sid: String, requested:Option<i64>) -> Result<Option<i64>, String> {
    let scope = mgr.agent_scope(&sid)?;
    with_store(state, |s| s.agent_session_resolve(&scope,requested))
}

#[tauri::command(async)]
pub fn agent_sessions_list(
    app: tauri::AppHandle,
    state: StoreState<'_>,
    mgr: tauri::State<'_, SessionManager>,
    sid: String,
) -> Result<Vec<crate::store::AgentSessionSummary>, String> {
    let scope = mgr.agent_scope(&sid)?;
    with_store_read(&app, state, |s| s.agent_sessions_list(&scope))
}

#[allow(non_snake_case)]
#[tauri::command(async)]
pub fn agent_session_delete(
    state: StoreState<'_>,
    mgr: tauri::State<'_, SessionManager>,
    sid: String,
    sessionId: i64,
) -> Result<bool, String> {
    let scope = mgr.agent_scope(&sid)?;
    with_store(state, |s| s.agent_session_delete(&scope, sessionId))
}

#[allow(non_snake_case)]
#[tauri::command(async)]
pub fn agent_session_rename(
    state: StoreState<'_>,
    mgr: tauri::State<'_, SessionManager>,
    sid: String,
    sessionId: i64,
    title: String,
) -> Result<bool, String> {
    let scope = mgr.agent_scope(&sid)?;
    with_store(state, |s| s.agent_session_rename(&scope, sessionId, &title))
}

#[allow(non_snake_case)]
#[tauri::command(async)]
pub fn agent_sessions_search(
    app: tauri::AppHandle,
    state: StoreState<'_>,
    mgr: tauri::State<'_, SessionManager>,
    sid: Option<String>,
    query: String,
    allScopes: Option<bool>,
) -> Result<Vec<crate::store::AgentSessionHit>, String> {
    let scope = if allScopes.unwrap_or(false) {
        None
    } else if let Some(ref s) = sid {
        Some(mgr.agent_scope(s)?)
    } else {
        None
    };
    with_store_read(&app, state, |st| st.agent_sessions_search(scope.as_deref(), &query, 25))
}

#[tauri::command(async)]
pub fn ops_playbooks_list(
    app: tauri::AppHandle,
    state: StoreState<'_>,
) -> Result<Vec<crate::store::OpsPlaybookRow>, String> {
    with_store_read(&app, state, Store::ops_playbooks_list)
}

#[tauri::command(async)]
pub fn ops_playbook_save(
    state: StoreState<'_>,
    input: crate::store::OpsPlaybookInput,
) -> Result<crate::store::OpsPlaybookRow, String> {
    with_store(state, |st| st.ops_playbook_save(&input))
}

#[tauri::command(async)]
pub fn ops_playbook_delete(state: StoreState<'_>, id: String) -> Result<bool, String> {
    with_store(state, |st| st.ops_playbook_delete(&id))
}

#[allow(non_snake_case)]
#[tauri::command(async)]
pub fn ssh_tunnel_config_list(
    app: tauri::AppHandle,
    state: StoreState<'_>,
    hostId: Option<i64>,
) -> Result<Vec<crate::store::SshTunnelConfigRow>, String> {
    with_store_read(&app, state, |st| st.ssh_tunnel_configs_list(hostId))
}

#[tauri::command(async)]
pub fn ssh_tunnel_config_save(
    state: StoreState<'_>,
    input: crate::store::SshTunnelConfigInput,
) -> Result<crate::store::SshTunnelConfigRow, String> {
    with_store(state, |st| st.ssh_tunnel_config_save(&input))
}

#[tauri::command(async)]
pub fn ssh_tunnel_config_delete(state: StoreState<'_>, id: String) -> Result<bool, String> {
    with_store(state, |st| st.ssh_tunnel_config_delete(&id))
}

#[tauri::command(async)]
pub fn agent_recent_tasks(
    app: tauri::AppHandle,
    state: StoreState<'_>,
) -> Result<Vec<crate::store::RecentTask>, String> {
    with_store_read(&app, state, Store::agent_recent_tasks)
}

/// agent_messages 单行的 JSON 形态（Store 层为元组，命令面转结构体以便前端按字段消费）。
#[derive(Serialize)]
pub struct AgentMessageRow {
    pub id: i64,
    pub role: String,
    pub content_json: String,
    pub created_at: String,
}

/// 追加一条 agent 消息（contentJson 为 entry 整体 JSON 序列化；sessionId/contentJson
/// 为 camelCase：Tauri 2 invoke 参数映射铁律，豁免 snake_case lint 同上）。
#[allow(non_snake_case)]
#[tauri::command(async)]
pub fn agent_message_add(
    state: StoreState<'_>,
    sessionId: i64,
    role: String,
    contentJson: String,
) -> Result<i64, String> {
    with_store(state, |s| {
        s.agent_message_add(sessionId, &role, &contentJson)
    })
}

/// 列出某会话全部消息（按 id 升序），供「继续上次会话」重建对话流。
#[allow(non_snake_case)]
#[tauri::command(async)]
pub fn agent_messages_list<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
    state: StoreState<'_>,
    sessionId: i64,
) -> Result<Vec<AgentMessageRow>, String> {
    with_store_read(&app, state, |s| {
        s.agent_messages_list(sessionId).map(|rows| {
            rows.into_iter()
                .map(|(id, role, content_json, created_at)| AgentMessageRow {
                    id,
                    role,
                    content_json,
                    created_at,
                })
                .collect()
        })
    })
}

/// M3 Task 3：Agent 专用独立执行通道（timeoutSecs 为 camelCase：Tauri 2 invoke
/// 顶层参数映射铁律，前端须传 timeoutSecs；豁免 snake_case lint 同上）。
/// 直接 .await SessionManager::exec——async 命令内禁 block_on（M2 铁律）。
#[allow(non_snake_case)]
#[tauri::command(async)]
#[allow(clippy::too_many_arguments)]
pub async fn exec_command(
    approvals: State<'_, crate::agent_policy::Approvals>,
    targets: State<'_, crate::agent_target::Targets>,
    updates: State<'_, crate::updater::Updates>,
    state: StoreState<'_>,
    mgr: State<'_, SessionManager>,
    sid: String,
    command: String,
    timeoutSecs: Option<u64>,
    execution_id: String,
    automatic: Option<bool>,
    session_id: Option<i64>,
    working_directory: Option<String>,
    approval: Option<String>,
) -> Result<crate::pty::ExecResult, String> {
    let _gate = updates.connections.try_read().map_err(|_|"正在安装更新，请稍后执行")?;
    if command.is_empty() || command.len() > 32768 { return Err("命令为空或过长".into()); }
    let auto = automatic.unwrap_or(false);
    let (level, reason, identity, executable) = {
        let s = state.lock().map_err(|e| e.to_string())?;
        let approval = approval.as_deref().ok_or_else(||"缺少一次性执行审批，请重新提议命令".to_string());
        let checked = approval.and_then(|ticket| approvals.consume(&s,&mgr,&targets,ticket,&sid,&command,working_directory.as_deref(),auto));
        let (identity,target) = match checked {
            Ok(value)=>value,
            Err(reason)=>{s.audit_add(session_id.unwrap_or(0),&command,"denied",&reason,"blocked")?;return Err(reason);}
        };
        let script = match working_directory.as_deref() {
            Some(directory)=>crate::exec_context::in_directory(&command,directory,target.id=="host" && cfg!(windows) && mgr.ssh_handle(&sid).is_err())?,
            None=>command.clone(),
        };
        let executable = target.wrap(&script)?;
        let v = crate::rules::assess(&command, &crate::rules::stored_rules(&s)?);
        let level = format!("{:?}", v.level).to_lowercase();
        let reason = format!("{sid} · {execution_id} · {}", v.reason);
        s.audit_add(session_id.unwrap_or(0), &executable, &level, &reason, if auto { "auto-started" } else { "approved-started" })?;
        (level, reason, identity, executable)
    };
    let mut result = mgr.exec_bound_for_tool(&sid, &executable, timeoutSecs.unwrap_or(60).clamp(1,300), &execution_id, Some(&identity)).await;
    let action = match &result {
        Ok(r) if r.interrupted => "interrupted",
        Ok(r) if r.code == Some(0) => "succeeded",
        Ok(_) => "failed",
        Err(_) => "error",
    };
    let s = state.lock().map_err(|e| e.to_string())?;
    // Failure to record completion is surfaced; the pre-execution record stays durable.
    if let Err(error) = s.audit_add(session_id.unwrap_or(0), &executable, &level, &reason, action) {
        match &mut result {
            Ok(r) => r.output.push_str(&format!("\n[审计结果写入失败：{error}；命令已经执行，请勿因此重复执行。]")),
            Err(e) => e.push_str(&format!("；审计结果写入失败：{error}")),
        }
    }
    result
}

#[tauri::command]
pub fn exec_abort(mgr: State<'_, SessionManager>, sid: String, execution_id: String) -> Result<(), String> {
    mgr.abort_exec(&sid, &execution_id)
}

/// 活跃 Llm 流注册表：sid → 取消令牌（llm_abort 消费；流结束由 spawn 尾部按身份
/// 回收——仅删自己的条目，llm_abort 本身只 remove+cancel，天然幂等）。
pub struct LlmAborts(pub std::sync::Mutex<crate::llm::AbortMap>);

impl LlmAborts {
    pub fn cancel_all(&self) {
        let mut map = self.0.lock().unwrap_or_else(|e| e.into_inner());
        for (_, token) in map.drain() {
            token.cancel();
        }
    }
}

/// 发起一轮 Llm 对话：立即返回，流式事件走 `llm://<sid>`（payload 为 serde_json
/// 对象，同 exit:// 惯例）。仅在数据库锁内读取配置快照，钥匙串等待不能占用该锁。
/// Resolve the effective LLM provider JSON for an `llm_chat` call.
/// Allows either `provider.default` (normal turns) or a saved profile explicitly configured as
/// `fastProvider` / `fallbackProvider` in `agent.routing.v1` when `provider_binding` matches it.
pub(crate) fn resolve_llm_provider(
    store: &Store,
    provider_binding: Option<&str>,
) -> Result<String, String> {
    let default_provider = store
        .setting_get("provider.default")?
        .ok_or("请先在设置中配置模型 Provider")?;
    if crate::llm::verify_recipient(&default_provider, provider_binding).is_ok() {
        return Ok(default_provider);
    }
    if let Some(binding) = provider_binding {
        if let Ok(Some(routing_raw)) = store.setting_get("agent.routing.v1") {
            if let Ok(routing) = serde_json::from_str::<serde_json::Value>(&routing_raw) {
                let allowed_names: Vec<&str> = ["fastProvider", "fallbackProvider"]
                    .iter()
                    .filter_map(|k| routing.get(*k).and_then(|v| v.as_str()))
                    .filter(|s| !s.trim().is_empty())
                    .collect();
                if !allowed_names.is_empty() {
                    if let Ok(profiles) = crate::preferences::profiles(store) {
                        for profile in profiles {
                            if allowed_names.contains(&profile.name.as_str()) {
                                let candidate = serde_json::json!({
                                    "name": profile.name, "base_url": profile.base_url, "model": profile.model,
                                    "protocol": profile.protocol, "api_version": profile.api_version,
                                    "proxy_url": profile.proxy_url, "prompt_caching": profile.prompt_caching,
                                })
                                .to_string();
                                if crate::llm::verify_recipient(&candidate, Some(binding)).is_ok() {
                                    return Ok(candidate);
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    crate::llm::verify_recipient(&default_provider, provider_binding)?;
    Ok(default_provider)
}

/// 同 sid 重复调用覆盖即取消旧流（以最新一轮为准，旧流立即 Done 收尾）。
#[tauri::command(async)]
#[allow(clippy::too_many_arguments)]
pub async fn llm_chat(
    updates: State<'_, crate::updater::Updates>,
    app: tauri::AppHandle,
    state: StoreState<'_>,
    aborts: State<'_, LlmAborts>,
    sid: String,
    messages: Vec<crate::llm::LlmMsg>,
    request_id: Option<String>,
    provider_binding: Option<String>,
    read_only: Option<bool>,
    session_id: Option<i64>,
    usage_source: Option<String>,
    extra_tools: Option<Vec<crate::llm::ExtraLlmTool>>,
    only_extra_tools: Option<bool>,
) -> Result<(), String> {
    let _gate = updates.connections.try_read().map_err(|_|"正在安装更新，请稍后开始对话")?;
    let provider = {
        let g = state.lock().map_err(|e| e.to_string())?;
        resolve_llm_provider(&g, provider_binding.as_deref())?
    };
    let token = {
        let mut map = aborts.0.lock().map_err(|e| e.to_string())?;
        crate::llm::register_abort(&mut map, &sid)
    };
    tauri::async_runtime::spawn(async move {
        if let Err(e) = crate::llm::chat(
            &app, &sid, messages, (*token).clone(), request_id.clone(),
            provider, read_only.unwrap_or(false), session_id, usage_source,
            extra_tools.unwrap_or_default(), only_extra_tools.unwrap_or(false),
        ).await {
            let _ = app.emit(
                &format!("llm://{sid}"),
                serde_json::json!({ "type": "error", "message": e, "requestId": request_id }),
            );
        }
        // 按身份回收：仅当注册表里仍是自己（未被更新的流覆盖）时删除，防泄漏；
        // 回收后 llm_abort 对该 sid 为空操作
        if let Some(aborts) = app.try_state::<LlmAborts>() {
            if let Ok(mut map) = aborts.0.lock() {
                crate::llm::reclaim_abort(&mut map, &sid, &token);
            }
        }
    });
    Ok(())
}

/// 中止指定会话的进行中 Llm 流（幂等：无活跃流时为空操作）。
#[tauri::command(async)]
pub async fn llm_abort(aborts: State<'_, LlmAborts>, sid: String) -> Result<(), String> {
    if let Some(t) = aborts.0.lock().map_err(|e| e.to_string())?.remove(&sid) {
        t.cancel();
    }
    Ok(())
}

/// M4-2：取消该会话进行中的 ZModem 传输（幂等：无传输时为空操作）。
#[tauri::command(async)]
pub async fn zmodem_cancel(zmodem: State<'_, crate::zmodem::ZmodemSessions>, sid: String) -> Result<(), String> {
    zmodem.cancel(&sid);
    Ok(())
}
