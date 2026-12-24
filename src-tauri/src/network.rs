//! Backward-compatible SSH local port-forwarding IPC commands backed by the unified
//! [`crate::tunnels::TunnelManager`].
use crate::{pty::SessionManager, tunnels::TunnelManager};
use serde::Serialize;
use tauri::State;

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TunnelInfo {
    pub id: String,
    pub sid: String,
    pub local_port: u16,
    pub target: String,
    pub target_port: u16,
    pub active: bool,
    pub connections: u64,
    pub last_error: Option<String>,
}

impl From<crate::tunnels::TunnelInfo> for TunnelInfo {
    fn from(info: crate::tunnels::TunnelInfo) -> Self {
        Self {
            id: info.id,
            sid: info.sid,
            local_port: info.local_port,
            target: info.remote_host,
            target_port: info.remote_port,
            active: true,
            connections: info.total_conns,
            last_error: None,
        }
    }
}

fn valid_target(host: &str, port: u16) -> Result<(), String> {
    if host.is_empty()
        || host.len() > 253
        || port == 0
        || !host
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b".-_:".contains(&c))
    {
        return Err("目标须为主机名/IP，端口范围 1–65535".into());
    }
    Ok(())
}

#[tauri::command]
pub async fn tunnel_start(
    mgr: State<'_, SessionManager>,
    tunnels: State<'_, TunnelManager>,
    sid: String,
    local_port: u16,
    target: String,
    target_port: u16,
) -> Result<TunnelInfo, String> {
    valid_target(&target, target_port)?;
    let info = tunnels
        .start_local_forward(&mgr, &sid, "", local_port, &target, target_port)
        .await?;
    Ok(info.into())
}

#[tauri::command]
pub fn tunnel_list(tunnels: State<'_, TunnelManager>, sid: String) -> Result<Vec<TunnelInfo>, String> {
    let mut list: Vec<TunnelInfo> = tunnels
        .list()?
        .into_iter()
        .filter(|t| t.sid == sid && t.mode == "local")
        .map(TunnelInfo::from)
        .collect();
    list.sort_by_key(|t| t.local_port);
    Ok(list)
}

#[tauri::command]
pub async fn tunnel_stop(tunnels: State<'_, TunnelManager>, id: String) -> Result<(), String> {
    tunnels.stop_async(&id).await?;
    Ok(())
}
