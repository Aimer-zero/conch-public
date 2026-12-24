//! PTY & SSH session lifecycle, I/O, resize, and execution-target commands.

use crate::pty::SessionManager;
use serde::Serialize;
use tauri::{Manager, State};

#[derive(Serialize)]
pub struct OpenAck {
    pub status: String, // "ok" | "hostkey_confirm" | "hostkey_changed"
    pub fingerprint: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub persistent: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub transport: Option<String>,
    #[serde(rename = "singlePty", skip_serializing_if = "Option::is_none")]
    pub single_pty: Option<bool>,
}

/// `SessionManager::open_ssh` 的中间结果，由 `session_open` 映射为 `OpenAck`。
pub enum OpenStatus {
    Ok {
        persistent: Option<String>,
        transport: &'static str,
        single_pty: bool,
    },
    /// 无已知指纹（首次接入），带服务器指纹待确认
    HostKeyConfirm(String),
    /// 已知指纹与服务器不一致（指纹变更告警），带服务器新指纹
    HostKeyChanged(String),
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn session_open(
    updates: State<'_, crate::updater::Updates>,
    app: tauri::AppHandle,
    mgr: State<'_, SessionManager>,
    sid: String,
    kind: String,
    host_id: Option<i64>,
    accept_hostkey: Option<bool>,
    expected_fingerprint: Option<String>,
    via_sid: Option<String>,
    quick: Option<crate::store::HostInput>,
    persistent: Option<String>,
    expected_host: Option<String>,
    auto_tmux: Option<bool>,
    profile_shell: Option<String>,
    profile_args: Option<Vec<String>>,
    cwd: Option<String>,
) -> Result<OpenAck, String> {
    let _gate = updates.connections.try_read().map_err(|_|"正在安装更新，请稍后连接")?;
    match kind.as_str() {
        "local" => {
            tauri::async_runtime::spawn_blocking(move || {
                app.state::<SessionManager>().open_local_with_profile(
                    &app, &sid, profile_shell.as_deref(), profile_args.as_deref(), cwd.as_deref(),
                )
            }).await.map_err(|e| e.to_string())??;
            Ok(OpenAck {
                status: "ok".into(),
                fingerprint: None,
                persistent: None,
                transport: None,
                single_pty: None,
            })
        }
        "ssh" | "telnet" | "serial" => {
            let hid = if quick.is_some() { 0 } else { host_id.ok_or("session requires host_id")? };
            // Check if saved host or quick input uses Telnet or Serial protocol
            let resolved_proto_host: Option<crate::store::Host> = if kind == "telnet" || kind == "serial" {
                if let Some(ref q) = quick {
                    Some(crate::store::Host {
                        alias: q.alias.clone(),
                        host: q.host.clone(),
                        port: q.port,
                        encoding: crate::store::normalize_encoding(&q.encoding),
                        connect_timeout_secs: q.connect_timeout_secs,
                        session_log_mode: crate::store::normalize_session_log_mode(&q.session_log_mode),
                        session_log_dir: q.session_log_dir.clone(),
                        session_log_auto_filename: q.session_log_auto_filename,
                        protocol: kind.clone(),
                        telnet_line_ending: crate::store::normalize_telnet_line_ending(&q.telnet_line_ending),
                        serial_config: q.serial_config.clone(),
                        ..Default::default()
                    })
                } else {
                    let store = app.state::<std::sync::Mutex<crate::store::Store>>();
                    let h = store.lock().map_err(|e| e.to_string())?.host_by_id(hid)?;
                    Some(h)
                }
            } else if quick.is_none() && hid > 0 {
                let store = app.state::<std::sync::Mutex<crate::store::Store>>();
                let h = store.lock().map_err(|e| e.to_string())?.host_by_id(hid)?;
                if h.protocol == "telnet" || h.protocol == "serial" {
                    Some(h)
                } else {
                    None
                }
            } else if let Some(ref q) = quick {
                let p = crate::store::normalize_host_protocol(&q.protocol);
                if p == "telnet" || p == "serial" {
                    Some(crate::store::Host {
                        alias: q.alias.clone(),
                        host: q.host.clone(),
                        port: q.port,
                        encoding: crate::store::normalize_encoding(&q.encoding),
                        connect_timeout_secs: q.connect_timeout_secs,
                        session_log_mode: crate::store::normalize_session_log_mode(&q.session_log_mode),
                        session_log_dir: q.session_log_dir.clone(),
                        session_log_auto_filename: q.session_log_auto_filename,
                        protocol: p,
                        telnet_line_ending: crate::store::normalize_telnet_line_ending(&q.telnet_line_ending),
                        serial_config: q.serial_config.clone(),
                        ..Default::default()
                    })
                } else {
                    None
                }
            } else {
                None
            };

            if let Some(h) = resolved_proto_host {
                if h.protocol == "telnet" {
                    crate::telnet::open_telnet_session(
                        &app,
                        &mgr,
                        &sid,
                        &h.host,
                        if h.port == 0 { 23 } else { h.port },
                        &h.alias,
                        &h.encoding,
                        &h.telnet_line_ending,
                        h.connect_timeout_secs.max(2) as u64,
                        &h.session_log_mode,
                        &h.session_log_dir,
                        h.session_log_auto_filename,
                        &h.expect_rules,
                    )
                    .await?;
                    return Ok(OpenAck {
                        status: "ok".into(),
                        fingerprint: None,
                        persistent: None,
                        transport: Some("telnet".into()),
                        single_pty: None,
                    });
                }
                if h.protocol == "serial" {
                    let mut cfg: crate::serial::SerialConfig = serde_json::from_str(&h.serial_config)
                        .unwrap_or_else(|_| crate::serial::SerialConfig {
                            port_name: h.host.clone(),
                            baud_rate: 115_200,
                            data_bits: 8,
                            stop_bits: 1,
                            parity: "none".into(),
                            flow_control: "none".into(),
                            dtr: true,
                            rts: true,
                            encoding: h.encoding.clone(),
                            expect_rules: h.expect_rules.clone(),
                        });
                    if cfg.port_name.trim().is_empty() {
                        cfg.port_name = h.host.clone();
                    }
                    if cfg.encoding.trim().is_empty() {
                        cfg.encoding = h.encoding.clone();
                    }
                    if cfg.expect_rules.trim().is_empty() {
                        cfg.expect_rules = h.expect_rules.clone();
                    }
                    let serials = app.state::<crate::serial::SerialSessions>();
                    crate::serial::open_serial_session(&app, &mgr, &serials, &sid, cfg).await?;
                    return Ok(OpenAck {
                        status: "ok".into(),
                        fingerprint: None,
                        persistent: None,
                        transport: Some("serial".into()),
                        single_pty: None,
                    });
                }
            }

            match mgr
                .open_ssh_options(&app, &sid, hid, accept_hostkey.unwrap_or(false), expected_fingerprint.as_deref(), via_sid.as_deref(), quick, persistent.as_deref(), expected_host.as_deref(), auto_tmux.unwrap_or(false))
                .await?
            {
                OpenStatus::Ok { persistent: resolved_persistent, transport, single_pty } => Ok(OpenAck {
                    status: "ok".into(),
                    fingerprint: None,
                    persistent: resolved_persistent,
                    transport: Some(transport.into()),
                    single_pty: single_pty.then_some(true),
                }),
                OpenStatus::HostKeyConfirm(fp) => Ok(OpenAck {
                    status: "hostkey_confirm".into(),
                    fingerprint: Some(fp),
                    persistent: None,
                    transport: None,
                    single_pty: None,
                }),
                OpenStatus::HostKeyChanged(fp) => Ok(OpenAck {
                    status: "hostkey_changed".into(),
                    fingerprint: Some(fp),
                    persistent: None,
                    transport: None,
                    single_pty: None,
                }),
            }
        }
        _ => Err(format!("unsupported session kind: {kind}")),
    }
}

#[tauri::command]
pub async fn session_check_liveness(
    app: tauri::AppHandle,
    mgr: State<'_, SessionManager>,
    sid: String,
) -> Result<bool, String> {
    mgr.check_liveness(&app, &sid).await
}

/// Invoked after OS sleep/wake or network changes (`online`): clears stale negative caches
/// and evicts idle pooled SQL/SSH/K8s sockets so reconnections do not hang on half-open pipes.
#[tauri::command]
pub async fn network_resume_cleanup() -> Result<(), String> {
    crate::sql_client::pool::evict_all_idle();
    crate::kube::client_pool::on_network_resume();
    crate::ssh_tunnel::prune_stale_on_resume().await;
    Ok(())
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn session_close(
    app: tauri::AppHandle,
    window: tauri::WebviewWindow,
    editors: State<'_, crate::sftp_editor::DirtyEditors>,
    recordings: State<'_, crate::recording::Recordings>,
    mgr: State<'_, SessionManager>,
    transfers: State<'_, crate::sftp::Transfers>,
    zmodem: State<'_, crate::zmodem::ZmodemSessions>,
    sid: String,
) -> Result<(), String> {
    if mgr.verify_terminal_owner(&sid, window.label()).is_err() { return Ok(()); }
    if editors.contains(&sid) { editors.block_exit(&app); return Err("此连接有未保存的文件，请先保存或在编辑器中放弃修改".into()); }
    app.state::<crate::auth::Challenges>().cancel(&sid);
    recordings.stop(&sid)?;
    if let Some(tm) = app.try_state::<crate::tunnels::TunnelManager>() {
        tm.stop_for_sid(&sid);
    }
    transfers.forget(&sid)?;
    // M4-2：取消进行中的 ZModem 会话（通道断开任务也会自终，双保险）
    zmodem.shutdown(&sid);
    app.state::<crate::agent_policy::Approvals>().forget_session(&sid);
    mgr.close_from(&sid, Some(window.label())).await
}

#[tauri::command]
pub async fn pty_write(
    mgr: State<'_, SessionManager>,
    window: tauri::WebviewWindow,
    zmodem: State<'_, crate::zmodem::ZmodemSessions>,
    sid: String,
    data: String,
) -> Result<(), String> {
    mgr.verify_terminal_owner(&sid, window.label())?;
    // M4-2：ZModem 传输期间终端字节流属于协议——键盘输入静默丢弃（防污染帧序列）
    if zmodem.is_active(&sid) {
        return Ok(());
    }
    mgr.write(&sid, data.as_bytes()).await
}

#[tauri::command]
pub async fn session_directory(mgr: State<'_, SessionManager>, sid: String) -> Result<Option<String>, String> {
    mgr.local_directory(&sid).await
}

#[tauri::command]
pub fn session_execution_target(mgr: State<'_, SessionManager>, targets: State<'_, crate::agent_target::Targets>, sid: String, expected_target: Option<String>) -> Result<String, String> {
    targets.expected(&mgr, &sid, expected_target.as_deref()).map(|target|target.label)
}

#[tauri::command]
pub async fn session_foreground_process(mgr: State<'_, SessionManager>, sid: String) -> Result<Option<String>, String> {
    mgr.foreground_process(&sid).await
}

#[tauri::command]
pub async fn pty_resize(
    recordings: State<'_, crate::recording::Recordings>,
    mgr: State<'_, SessionManager>,
    window: tauri::WebviewWindow,
    sid: String,
    cols: u16,
    rows: u16,
) -> Result<(), String> {
    mgr.verify_terminal_owner(&sid, window.label())?;
    mgr.resize(&sid, cols, rows).await?;
    recordings.resize(&sid, cols, rows);
    Ok(())
}


#[tauri::command]
pub fn pty_ack(mgr:State<'_,SessionManager>,window:tauri::WebviewWindow,sid:String,epoch:u64,end:u64){
    if mgr.verify_terminal_owner(&sid, window.label()).is_ok(){mgr.acknowledge_output(&sid,epoch,end);}
}

#[tauri::command]
pub async fn session_end_persistent(mgr: State<'_, SessionManager>, sid: String, name: String) -> Result<(), String> {
    if mgr.persistent_name(&sid)? != name || !crate::shell_integration::tmux_name(&name) { return Err("无效的持久会话名称".into()); }
    let command = format!("tmux -L conch kill-session -t {}", crate::shell_integration::shell_quote(&format!("={name}")));
    let result = mgr.exec(&sid, &command, 10, &format!("end-{name}")).await?;
    if result.code != Some(0) || result.interrupted { return Err(format!("结束持久会话失败：{}", result.output)); }
    Ok(())
}

#[tauri::command]
pub fn session_project_scope(mgr: State<'_ , SessionManager>, targets: State<'_, crate::agent_target::Targets>, sid:String, expected_target:Option<String>)->Result<String,String>{
    let scope=mgr.project_scope(&sid)?;let target=targets.expected(&mgr,&sid,expected_target.as_deref())?;
    Ok(target.project_scope(&scope))
}

#[tauri::command]
pub fn session_set_encoding(
    mgr: State<'_, SessionManager>,
    sid: String,
    encoding: String,
) -> Result<String, String> {
    mgr.set_encoding(&sid, &encoding)
}

#[tauri::command]
pub fn session_set_follow_shell(
    mgr: State<'_, SessionManager>,
    approvals: State<'_, crate::agent_policy::Approvals>,
    sid: String,
    enabled: bool,
) -> Result<bool, String> {
    let (effective, changed) = mgr.set_follow_interactive_shell(&sid, enabled)?;
    if changed {
        // Switching execution account invalidates any prior pending approvals on this tab.
        approvals.forget_session(&sid);
    }
    Ok(effective)
}

#[tauri::command]
pub fn session_report_shell_user(
    mgr: State<'_, SessionManager>,
    approvals: State<'_, crate::agent_policy::Approvals>,
    mcp_state: State<'_, crate::mcp::McpServerState>,
    sid: String,
    prompt_user: Option<String>,
    same_host_user_switch: Option<bool>,
) -> Result<bool, String> {
    let auto_follow = mcp_state.follow_switched_shell();
    let (effective, flipped) = mgr.sync_shell_prompt_user(
        &sid,
        prompt_user,
        same_host_user_switch.unwrap_or(false),
        auto_follow,
    )?;
    if flipped {
        approvals.forget_session(&sid);
    }
    Ok(effective)
}

#[tauri::command]
pub async fn session_clone_ssh(
    app: tauri::AppHandle,
    mgr: State<'_, SessionManager>,
    source_sid: String,
    new_sid: String,
    cols: Option<u16>,
    rows: Option<u16>,
    initial_cwd: Option<String>,
) -> Result<(), String> {
    mgr.clone_ssh_session(
        &app,
        &source_sid,
        &new_sid,
        cols.unwrap_or(80),
        rows.unwrap_or(24),
        initial_cwd.as_deref(),
    )
    .await
}
