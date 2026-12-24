//! Tauri IPC commands for the local MCP 2.0 server and environment scope tags.

use super::{
    ensure_token_async, generate_token, load_cluster_envs, save_config, McpLogEntry,
    McpPolicyPatch, McpServerState, McpStatus, CLUSTER_ENVS_KEY, MAX_PROPOSAL_TIMEOUT_SECS,
    MIN_PROPOSAL_TIMEOUT_SECS, TOKEN_KEY,
};
use crate::{
    secrets,
    store::{normalize_env_tag, Store},
};
use std::{collections::BTreeMap, sync::Mutex};
use tauri::{AppHandle, Emitter, Manager, State};

#[tauri::command]
pub async fn mcp_status(state: State<'_, McpServerState>) -> Result<McpStatus, String> {
    Ok(state.status_snapshot().await)
}

#[tauri::command]
pub async fn mcp_start(
    app: AppHandle,
    state: State<'_, McpServerState>,
    port: Option<u16>,
    auto_start: Option<bool>,
) -> Result<McpStatus, String> {
    if let Some(enabled) = auto_start {
        let mut cfg = state.config.lock().map_err(|e| e.to_string())?;
        cfg.auto_start = enabled;
        let store_state = app.state::<Mutex<Store>>();
        let store = store_state.lock().map_err(|e| e.to_string())?;
        save_config(&store, &cfg)?;
    }
    state.start_inner(&app, port).await
}

#[tauri::command]
pub async fn mcp_stop(
    app: AppHandle,
    state: State<'_, McpServerState>,
) -> Result<McpStatus, String> {
    state.shutdown().await;
    let status = state.status_snapshot().await;
    let _ = app.emit("mcp-status-changed", &status);
    Ok(status)
}

#[tauri::command]
pub async fn mcp_set_auto_start(
    app: AppHandle,
    state: State<'_, McpServerState>,
    enabled: bool,
) -> Result<McpStatus, String> {
    {
        let mut cfg = state.config.lock().map_err(|e| e.to_string())?;
        cfg.auto_start = enabled;
        let store_state = app.state::<Mutex<Store>>();
        let store = store_state.lock().map_err(|e| e.to_string())?;
        save_config(&store, &cfg)?;
    }
    let status = state.status_snapshot().await;
    let _ = app.emit("mcp-status-changed", &status);
    Ok(status)
}

#[tauri::command]
pub async fn mcp_rotate_token(
    app: AppHandle,
    state: State<'_, McpServerState>,
) -> Result<McpStatus, String> {
    let fresh = generate_token()?;
    tokio::task::spawn_blocking(move || secrets::set(TOKEN_KEY, &fresh))
        .await
        .map_err(|e| e.to_string())??;
    state.start_locked(&app, None, super::StartMode::RestartIfRunning).await
}

#[tauri::command]
pub async fn mcp_reveal_token(state: State<'_, McpServerState>) -> Result<String, String> {
    if let Some(srv) = state.running.lock().await.as_ref() {
        return Ok(srv.token.clone());
    }
    ensure_token_async().await
}

#[tauri::command]
pub fn mcp_logs(state: State<'_, McpServerState>) -> Result<Vec<McpLogEntry>, String> {
    let guard = state.logs.lock().map_err(|e| e.to_string())?;
    Ok(guard.iter().rev().cloned().collect())
}

#[tauri::command]
pub fn mcp_clear_logs(state: State<'_, McpServerState>) -> Result<(), String> {
    state.logs.lock().map_err(|e| e.to_string())?.clear();
    Ok(())
}

#[tauri::command]
pub async fn mcp_set_policy(
    app: AppHandle,
    state: State<'_, McpServerState>,
    patch: McpPolicyPatch,
) -> Result<McpStatus, String> {
    {
        let mut cfg = state.config.lock().map_err(|e| e.to_string())?;
        if let Some(level) = patch.access_level {
            cfg.access_level = super::McpConfig::parse_access_level(&level)?.into();
        }
        if let Some(allow) = patch.allow_proposals {
            cfg.allow_proposals = allow;
        }
        if let Some(secs) = patch.proposal_timeout_secs {
            cfg.proposal_timeout_secs =
                secs.clamp(MIN_PROPOSAL_TIMEOUT_SECS, MAX_PROPOSAL_TIMEOUT_SECS);
        }
        if let Some(envs) = patch.allowed_envs {
            let mut next = Vec::new();
            for raw in envs {
                let norm = raw.trim().to_ascii_lowercase();
                if !matches!(norm.as_str(), "dev" | "staging" | "prod" | "untagged") {
                    return Err(format!("无效的环境作用域：{raw}"));
                }
                if !next.contains(&norm) {
                    next.push(norm);
                }
            }
            cfg.allowed_envs = next;
        }
        if let Some(local) = patch.allow_local_session {
            cfg.allow_local_session = local;
        }
        if let Some(follow) = patch.follow_switched_shell {
            cfg.follow_switched_shell = follow;
        }
        let store_state = app.state::<Mutex<Store>>();
        let store = store_state.lock().map_err(|e| e.to_string())?;
        save_config(&store, &cfg)?;
        state.sync_bridge_config(&cfg);
    }
    let status = state.status_snapshot().await;
    let _ = app.emit("mcp-status-changed", &status);
    Ok(status)
}

#[tauri::command]
pub fn mcp_proposal_respond(
    state: State<'_, McpServerState>,
    id: String,
    approved: bool,
    note: Option<String>,
) -> Result<(), String> {
    state.proposals.respond(&id, approved, note)
}

#[tauri::command]
pub fn host_set_env(
    store: State<'_, Mutex<Store>>,
    id: i64,
    env: String,
) -> Result<(), String> {
    let store = store.lock().map_err(|e| e.to_string())?;
    store.host_set_env(id, &env)
}

#[tauri::command]
pub fn kube_cluster_envs_get(
    store: State<'_, Mutex<Store>>,
) -> Result<BTreeMap<String, String>, String> {
    let store = store.lock().map_err(|e| e.to_string())?;
    Ok(load_cluster_envs(&store))
}

#[tauri::command]
pub fn kube_cluster_env_set(
    store: State<'_, Mutex<Store>>,
    key: String,
    env: String,
) -> Result<BTreeMap<String, String>, String> {
    let clean_key = key.trim();
    if clean_key.is_empty() || clean_key.len() > 512 {
        return Err("无效的集群标识。".into());
    }
    let norm = normalize_env_tag(&env)?;
    let store = store.lock().map_err(|e| e.to_string())?;
    let mut map = load_cluster_envs(&store);
    if norm.is_empty() {
        map.remove(clean_key);
    } else {
        map.insert(clean_key.to_string(), norm.to_string());
    }
    let raw = serde_json::to_string(&map).map_err(|e| e.to_string())?;
    store.setting_set(CLUSTER_ENVS_KEY, &raw)?;
    Ok(map)
}
