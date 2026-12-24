//! Mosh UDP roaming transport bootstrap (native `conch_mosh` and external `mosh-client` PTY).

use super::*;

pub(super) struct MoshOpenCtx<'a> {
    pub app: &'a AppHandle,
    pub sid: &'a str,
    pub host_id: i64,
    pub host: &'a crate::store::Host,
    pub via_sid: Option<&'a str>,
    pub persistent: Option<&'a str>,
    pub trust_scope: &'a str,
    pub file_transfer_mode: &'a str,
    pub mosh_mode: &'a str,
    pub opts_has_proxy: bool,
    pub jump_handles: &'a [Arc<russh::client::Handle<crate::ssh::SshHandler>>],
    pub captured: &'a Arc<Mutex<Option<crate::ssh_pki::CapturedHostKey>>>,
}

pub(super) enum MoshOpenOutcome {
    Opened(crate::commands::OpenStatus),
    FallbackToSsh {
        handle: russh::client::Handle<crate::ssh::SshHandler>,
        remote_forwards: crate::ssh::RemoteForwardRegistry,
    },
}

enum MoshReady {
    Native {
        handle: conch_mosh::MoshHandle,
        events: tokio::sync::mpsc::Receiver<conch_mosh::MoshEvent>,
    },
    ExternalPty {
        client_bin: std::path::PathBuf,
        ip: String,
        ticket: crate::mosh::MoshConnectTicket,
    },
}

impl SessionManager {
    pub(super) async fn try_open_mosh_session(
        &self,
        ctx: MoshOpenCtx<'_>,
        handle: russh::client::Handle<crate::ssh::SshHandler>,
        remote_forwards: crate::ssh::RemoteForwardRegistry,
    ) -> Result<MoshOpenOutcome, String> {
        let mosh_attempt: Result<MoshReady, String> = async {
            if ctx.via_sid.is_some() || !ctx.jump_handles.is_empty() || ctx.opts_has_proxy {
                return Err(
                    "Mosh UDP 漫游不支持经由跳板机或 TCP 代理转发，请改用直连主机或切换为自动模式"
                        .into(),
                );
            }
            let ip = crate::mosh::resolve_mosh_ip(&ctx.host.host).await?;
            let ticket = crate::mosh::bootstrap_mosh_server(&handle, ctx.persistent).await?;
            if let Some(client_bin) = crate::mosh::find_external_mosh_client() {
                Ok(MoshReady::ExternalPty {
                    client_bin,
                    ip,
                    ticket,
                })
            } else {
                let (mosh_handle, events) =
                    crate::mosh::connect_native_mosh(&ip, &ticket, 80, 24).await?;
                Ok(MoshReady::Native {
                    handle: mosh_handle,
                    events,
                })
            }
        }
        .await;

        match mosh_attempt {
            Ok(MoshReady::Native {
                handle: mosh_handle,
                mut events,
            }) => {
                let fingerprint = match extract_verified_fingerprint(ctx.captured) {
                    Ok(fp) => fp,
                    Err(e) => {
                        mosh_handle.close();
                        let _ = handle
                            .disconnect(russh::Disconnect::ByApplication, "", "en")
                            .await;
                        disconnect_jump_handles(ctx.jump_handles).await;
                        return Err(e);
                    }
                };
                let identity = Arc::new(());
                let flow = Arc::new(crate::terminal_flow::Flow::default());
                let persistence_scope =
                    build_persistence_scope(ctx.trust_scope, ctx.host, &fingerprint);
                let resolved_persistent = ctx.persistent.map(str::to_owned);
                let active_file_transport = Arc::new(Mutex::new(
                    crate::sftp::FileTransportState::for_configured(ctx.file_transfer_mode),
                ));
                let ssh_session = SshSession {
                    identity: identity.clone(),
                    flow: flow.clone(),
                    host_id: ctx.host_id,
                    login_username: ctx.host.username.clone(),
                    login_host: ctx.host.host.clone(),
                    login_port: ctx.host.port,
                    persistence_scope,
                    sftp_user: None,
                    file_transfer_mode: ctx.file_transfer_mode.to_string(),
                    active_file_transport,
                    trust_scope: ctx.trust_scope.to_string(),
                    persistent: resolved_persistent.clone(),
                    target_label: format!(
                        "{} ({}@{}:{})",
                        ctx.host.alias, ctx.host.username, ctx.host.host, ctx.host.port
                    ),
                    handle: Arc::new(handle),
                    remote_forwards,
                    mosh: Some(MoshTransport::Native(mosh_handle)),
                    writer: None,
                    bastion_single_pty: false,
                    follow_interactive_shell: Arc::new(AtomicBool::new(false)),
                    follow_shell_manual_override: Arc::new(AtomicBool::new(false)),
                    shell_prompt_user: Arc::new(Mutex::new(None)),
                    bastion_lock: Arc::new(tokio::sync::Mutex::new(())),
                    bastion_tap: Arc::new(Mutex::new(None)),
                    codec: Arc::new(Mutex::new(
                        crate::session_diagnostics::SessionCodec::new(&ctx.host.encoding),
                    )),
                    jump_handles: Vec::new(),
                    local_cmd_pre_disconnect: ctx.host.local_cmd_pre_disconnect.clone(),
                };
                if let Err(boxed) =
                    self.insert_ssh_session_if_absent(ctx.sid.to_string(), ssh_session)
                {
                    let (dup, err) = *boxed;
                    let _ = dup.close().await;
                    return Err(err);
                }
                post_connect_setup(ctx.app, ctx.sid, ctx.host_id, ctx.host);
                let app2 = ctx.app.clone();
                let sid2 = ctx.sid.to_string();
                let term_event = format!("term://{}", ctx.sid);
                let exit_event = format!("exit://{}", ctx.sid);
                tauri::async_runtime::spawn(async move {
                    let mut close_reason = "closed";
                    'read: while let Some(ev) = events.recv().await {
                        match ev {
                            conch_mosh::MoshEvent::Output(bytes) => {
                                if bytes.is_empty() {
                                    continue;
                                }
                                if let Some(r) =
                                    app2.try_state::<crate::recording::Recordings>()
                                {
                                    r.output(&sid2, &bytes);
                                }
                                for chunk in bytes.chunks(16 * 1024) {
                                    let Some(end) = flow.reserve(chunk.len()).await else {
                                        break 'read;
                                    };
                                    let payload =
                                        base64::engine::general_purpose::STANDARD.encode(chunk);
                                    if app2
                                        .emit(
                                            &term_event,
                                            serde_json::json!({
                                                "data": payload,
                                                "epoch": flow.epoch,
                                                "end": end
                                            }),
                                        )
                                        .is_err()
                                    {
                                        break 'read;
                                    }
                                }
                            }
                            conch_mosh::MoshEvent::Roamed { local_addr } => {
                                let _ = app2.emit(
                                    "mosh-roam",
                                    serde_json::json!({
                                        "sid": sid2,
                                        "localAddr": local_addr
                                    }),
                                );
                            }
                            conch_mosh::MoshEvent::Resized { .. }
                            | conch_mosh::MoshEvent::EchoAck(_) => {}
                            conch_mosh::MoshEvent::Closed(reason) => {
                                close_reason = if matches!(
                                    reason.as_str(),
                                    "closed by client" | "closed by server"
                                ) {
                                    "closed"
                                } else {
                                    "disconnected"
                                };
                                break;
                            }
                        }
                    }
                    if !app2.state::<SessionManager>().reap(&sid2, &identity) {
                        return;
                    }
                    let _ = app2.emit(
                        &exit_event,
                        serde_json::json!({
                            "code": Option::<u32>::None,
                            "reason": close_reason
                        }),
                    );
                    cleanup_session_sidecars(&app2, &sid2);
                });
                Ok(MoshOpenOutcome::Opened(crate::commands::OpenStatus::Ok {
                    persistent: resolved_persistent,
                    transport: "mosh",
                    single_pty: false,
                }))
            }
            Ok(MoshReady::ExternalPty {
                client_bin,
                ip,
                ticket,
            }) => {
                let fingerprint = match extract_verified_fingerprint(ctx.captured) {
                    Ok(fp) => fp,
                    Err(e) => {
                        let _ = handle
                            .disconnect(russh::Disconnect::ByApplication, "", "en")
                            .await;
                        disconnect_jump_handles(ctx.jump_handles).await;
                        return Err(e);
                    }
                };
                let cmd = crate::mosh::build_mosh_client_command(&client_bin, &ip, &ticket);
                let pty_res = tauri::async_runtime::spawn_blocking(move || {
                    let pair = open_local_pty(PtySize {
                        rows: 24,
                        cols: 80,
                        pixel_width: 0,
                        pixel_height: 0,
                    })?;
                    let reader = pair.master.try_clone_reader().map_err(|e| e.to_string())?;
                    let writer = pair.master.take_writer().map_err(|e| e.to_string())?;
                    let child = pair.slave.spawn_command(cmd).map_err(|e| e.to_string())?;
                    drop(pair.slave);
                    Ok::<_, String>((pair.master, reader, writer, child))
                })
                .await
                .map_err(|e| e.to_string())?;
                match pty_res {
                    Ok((master, mut reader, writer, child)) => {
                        let identity = Arc::new(());
                        let flow = Arc::new(crate::terminal_flow::Flow::default());
                        let persistence_scope =
                            build_persistence_scope(ctx.trust_scope, ctx.host, &fingerprint);
                        let resolved_persistent = ctx.persistent.map(str::to_owned);
                        let active_file_transport = Arc::new(Mutex::new(
                            crate::sftp::FileTransportState::for_configured(ctx.file_transfer_mode),
                        ));
                        let ssh_session = SshSession {
                            identity: identity.clone(),
                            flow: flow.clone(),
                            host_id: ctx.host_id,
                            login_username: ctx.host.username.clone(),
                            login_host: ctx.host.host.clone(),
                            login_port: ctx.host.port,
                            persistence_scope,
                            sftp_user: None,
                            file_transfer_mode: ctx.file_transfer_mode.to_string(),
                            active_file_transport,
                            trust_scope: ctx.trust_scope.to_string(),
                            persistent: resolved_persistent.clone(),
                            target_label: format!(
                                "{} ({}@{}:{})",
                                ctx.host.alias, ctx.host.username, ctx.host.host, ctx.host.port
                            ),
                            handle: Arc::new(handle),
                            remote_forwards,
                            mosh: Some(MoshTransport::ExternalPty {
                                master: Arc::new(Mutex::new(master)),
                                writer: Arc::new(tokio::sync::Mutex::new(writer)),
                                child: Mutex::new(child),
                            }),
                            writer: None,
                            bastion_single_pty: false,
                            follow_interactive_shell: Arc::new(AtomicBool::new(false)),
                            follow_shell_manual_override: Arc::new(AtomicBool::new(false)),
                            shell_prompt_user: Arc::new(Mutex::new(None)),
                            bastion_lock: Arc::new(tokio::sync::Mutex::new(())),
                            bastion_tap: Arc::new(Mutex::new(None)),
                            codec: Arc::new(Mutex::new(
                                crate::session_diagnostics::SessionCodec::new(&ctx.host.encoding),
                            )),
                            jump_handles: Vec::new(),
                            local_cmd_pre_disconnect: ctx.host.local_cmd_pre_disconnect.clone(),
                        };
                        if let Err(boxed) =
                            self.insert_ssh_session_if_absent(ctx.sid.to_string(), ssh_session)
                        {
                            let (dup, err) = *boxed;
                            let _ = dup.close().await;
                            return Err(err);
                        }
                        post_connect_setup(ctx.app, ctx.sid, ctx.host_id, ctx.host);
                        let app2 = ctx.app.clone();
                        let sid2 = ctx.sid.to_string();
                        let term_event = format!("term://{}", ctx.sid);
                        let exit_event = format!("exit://{}", ctx.sid);
                        std::thread::spawn(move || {
                            let mut buf = [0u8; 16 * 1024];
                            let mut payload = String::with_capacity(24 * 1024);
                            loop {
                                match reader.read(&mut buf) {
                                    Ok(0) | Err(_) => break,
                                    Ok(n) => {
                                        if let Some(r) =
                                            app2.try_state::<crate::recording::Recordings>()
                                        {
                                            r.output(&sid2, &buf[..n]);
                                        }
                                        let Some(end) = flow.reserve_blocking(n) else {
                                            break;
                                        };
                                        payload.clear();
                                        base64::engine::general_purpose::STANDARD
                                            .encode_string(&buf[..n], &mut payload);
                                        if app2
                                            .emit(
                                                &term_event,
                                                serde_json::json!({
                                                    "data": payload.as_str(),
                                                    "epoch": flow.epoch,
                                                    "end": end
                                                }),
                                            )
                                            .is_err()
                                        {
                                            break;
                                        }
                                    }
                                }
                            }
                            if !app2.state::<SessionManager>().reap(&sid2, &identity) {
                                return;
                            }
                            let _ = app2.emit(
                                &exit_event,
                                serde_json::json!({
                                    "code": Option::<u32>::None,
                                    "reason": "closed"
                                }),
                            );
                            cleanup_session_sidecars(&app2, &sid2);
                        });
                        Ok(MoshOpenOutcome::Opened(crate::commands::OpenStatus::Ok {
                            persistent: resolved_persistent,
                            transport: "mosh",
                            single_pty: false,
                        }))
                    }
                    Err(e) if ctx.mosh_mode == "force" => {
                        let _ = handle
                            .disconnect(russh::Disconnect::ByApplication, "", "en")
                            .await;
                        disconnect_jump_handles(ctx.jump_handles).await;
                        Err(format!("启动本地 mosh-client 失败：{e}"))
                    }
                    Err(e) => {
                        eprintln!("[conch] Mosh auto PTY spawn fallback to SSH: {e}");
                        Ok(MoshOpenOutcome::FallbackToSsh {
                            handle,
                            remote_forwards,
                        })
                    }
                }
            }
            Err(err) if ctx.mosh_mode == "force" => {
                let _ = handle
                    .disconnect(russh::Disconnect::ByApplication, "", "en")
                    .await;
                disconnect_jump_handles(ctx.jump_handles).await;
                Err(format!("Mosh 强制模式不可用：{err}"))
            }
            Err(err) => {
                eprintln!("[conch] Mosh auto fallback to SSH: {err}");
                Ok(MoshOpenOutcome::FallbackToSsh {
                    handle,
                    remote_forwards,
                })
            }
        }
    }
}
