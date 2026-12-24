mod connect;
mod mosh;
mod reader;

use super::*;

pub(crate) fn classify_liveness_probe(
    result: Result<Result<(), russh::Error>, tokio::time::error::Elapsed>,
) -> bool {
    match result {
        Ok(Ok(())) => true,
        // Remote SSH server actively replied with SSH_MSG_CHANNEL_OPEN_FAILURE
        // (e.g. MaxSessions 1 exhausted by the interactive shell): transport is ALIVE!
        Ok(Err(russh::Error::ChannelOpenFailure(_))) => true,
        _ => false,
    }
}

pub(super) fn host_and_cred_from_quick(
    input: crate::store::HostInput,
) -> Result<(crate::store::Host, crate::ssh::AuthCred, crate::ssh::ConnectOpts), String> {
    crate::preferences::validate_host(&input)?;
    let cred = match input.auth_type.as_str() {
        "password" => crate::ssh::AuthCred::Password(
            input.password.clone().filter(|v| !v.is_empty()).ok_or("请输入密码")?,
        ),
        "keyboard-interactive" => crate::ssh::AuthCred::KeyboardInteractive,
        "key" => crate::ssh::AuthCred::Key {
            path: input.key_path.clone().filter(|v| !v.is_empty()).ok_or("请输入密钥路径")?,
            passphrase: input.passphrase.clone().filter(|v| !v.is_empty()),
            cert_path: input.certificate_path.clone().filter(|v| !v.trim().is_empty()),
        },
        _ => crate::ssh::AuthCred::Agent,
    };
    let host = crate::store::Host {
        id: 0,
        alias: input.alias,
        host: input.host,
        port: input.port,
        username: input.username,
        auth_type: input.auth_type,
        group_name: String::new(),
        key_path: input.key_path,
        sort_order: 0,
        jump_host_id: input.jump_host_id,
        keepalive_enabled: input.keepalive_enabled,
        keepalive_interval_secs: input.keepalive_interval_secs,
        keepalive_max: input.keepalive_max,
        connect_timeout_secs: input.connect_timeout_secs,
        auth_timeout_secs: input.auth_timeout_secs,
        env: String::new(),
        forward_agent: input.forward_agent,
        proxy_type: input.proxy_type,
        proxy_host: input.proxy_host,
        proxy_port: input.proxy_port,
        proxy_command: input.proxy_command,
        proxy_username: input.proxy_username,
        auto_record: input.auto_record,
        legacy_crypto: input.legacy_crypto,
        mosh_mode: crate::mosh::normalize_mosh_mode(&input.mosh_mode),
        bastion_single_pty: input.bastion_single_pty,
        certificate_path: input.certificate_path,
        forward_x11: crate::x11::normalize_x11_mode(&input.forward_x11),
        file_transfer_mode: crate::store::normalize_file_transfer_mode(&input.file_transfer_mode),
        encoding: crate::store::normalize_encoding(&input.encoding),
        backspace_sequence: crate::store::normalize_backspace_sequence(&input.backspace_sequence),
        disable_monitoring: input.disable_monitoring,
        local_cmd_pre_connect: input.local_cmd_pre_connect,
        local_cmd_post_connect: input.local_cmd_post_connect,
        local_cmd_pre_disconnect: input.local_cmd_pre_disconnect,
        session_log_mode: crate::store::normalize_session_log_mode(&input.session_log_mode),
        session_log_dir: input.session_log_dir,
        session_log_auto_filename: input.session_log_auto_filename,
        jump_host_ids: input.jump_host_ids,
        credential_id: input.credential_id,
        protocol: crate::store::normalize_host_protocol(&input.protocol),
        telnet_line_ending: crate::store::normalize_telnet_line_ending(&input.telnet_line_ending),
        serial_config: input.serial_config,
        rdp_options: input.rdp_options,
        vnc_options: input.vnc_options,
        expect_rules: input.expect_rules,
    };
    let opts = crate::commands::connect_opts_with_proxy_password(&host, input.proxy_password)?;
    Ok((host, cred, opts))
}

pub(super) fn classify_ssh_connect_error(
    accept_hostkey: bool,
    expected_fingerprint: Option<&str>,
    cap: Option<crate::ssh_pki::CapturedHostKey>,
    err: String,
) -> Result<crate::commands::OpenStatus, String> {
    if let Some(ref c) = cap {
        match &c.verdict {
            crate::ssh_pki::HostKeyVerdict::Revoked { reason, .. } => {
                return Err(format!("主机密钥已被吊销（@revoked），已拒绝连接：{reason}"));
            }
            crate::ssh_pki::HostKeyVerdict::InvalidCert { reason, .. } => {
                return Err(format!("主机证书校验失败，已拒绝连接：{reason}"));
            }
            _ => {}
        }
    }
    let captured_fp = cap.as_ref().map(|c| c.fingerprint.clone());
    if accept_hostkey && captured_fp.as_deref().is_some_and(|fp| Some(fp) != expected_fingerprint) {
        return Err("服务器指纹在确认后再次变化，已拒绝连接；请核实后重新打开".into());
    }
    // 仅当 verdict 为 Unknown / Changed 时返回确认流；Trusted* 表示失败另有原因（认证/网络等），透传真实错误。
    if !accept_hostkey {
        if let Some(c) = cap {
            match c.verdict {
                crate::ssh_pki::HostKeyVerdict::Unknown { fingerprint } => {
                    return Ok(crate::commands::OpenStatus::HostKeyConfirm(fingerprint));
                }
                crate::ssh_pki::HostKeyVerdict::Changed { fingerprint, .. } => {
                    return Ok(crate::commands::OpenStatus::HostKeyChanged(fingerprint));
                }
                _ => return Err(err),
            }
        }
    }
    Err(err)
}

pub(super) fn persist_tofu_hostkey(
    app: &AppHandle,
    trust_scope: &str,
    port: u16,
    captured: &Mutex<Option<crate::ssh_pki::CapturedHostKey>>,
) -> Result<(), String> {
    let fp_info = captured
        .lock()
        .unwrap_or_else(|err| err.into_inner())
        .as_ref()
        .map(|c| (c.fingerprint.clone(), c.algorithm.clone()));
    if let Some((fp, key_type)) = fp_info {
        let store = app.state::<std::sync::Mutex<crate::store::Store>>();
        let g = store.lock().map_err(|e| e.to_string())?;
        g.known_host_put_with_type(trust_scope, port, &fp, &key_type)?;
    }
    Ok(())
}

pub(super) fn extract_verified_fingerprint(
    captured: &Mutex<Option<crate::ssh_pki::CapturedHostKey>>,
) -> Result<String, String> {
    let guard = captured.lock().map_err(|e| e.to_string())?;
    guard
        .as_ref()
        .map(|c| c.fingerprint.clone())
        .ok_or_else(|| "缺少已验证的主机指纹".to_string())
}

pub(super) fn build_persistence_scope(trust_scope: &str, host: &crate::store::Host, fingerprint: &str) -> String {
    serde_json::json!([
        "ssh",
        trust_scope,
        host.host,
        host.port,
        host.username,
        fingerprint
    ])
    .to_string()
}

pub(super) async fn disconnect_jump_handles(handles: &[Arc<russh::client::Handle<crate::ssh::SshHandler>>]) {
    for h in handles.iter().rev() {
        let _ = h.disconnect(russh::Disconnect::ByApplication, "", "en").await;
    }
}

pub(super) fn post_connect_setup(app: &AppHandle, sid: &str, host_id: i64, host: &crate::store::Host) {
    let _ = app.emit(&format!("ready://{sid}"), ());
    if host.auto_record {
        if let Some(rec) = app.try_state::<crate::recording::Recordings>() {
            let title = format!("{} ({}@{}:{})", host.alias, host.username, host.host, host.port);
            let _ = rec.start_with_options(sid, &title, 80, 24, false);
        }
    }
    if host_id > 0 {
        let auto_configs = {
            let store = app.state::<std::sync::Mutex<crate::store::Store>>();
            store
                .lock()
                .ok()
                .and_then(|g| g.ssh_tunnel_configs_list(Some(host_id)).ok())
                .unwrap_or_default()
        };
        if auto_configs.iter().any(|c| c.auto_start) {
            let app_t = app.clone();
            let sid_t = sid.to_string();
            tauri::async_runtime::spawn(async move {
                if let Some(tm) = app_t.try_state::<crate::tunnels::TunnelManager>() {
                    let mgr = app_t.state::<SessionManager>();
                    tm.auto_start_for_host(&mgr, auto_configs, &sid_t).await;
                }
            });
        }
    }
}

pub(super) fn cleanup_session_sidecars(app: &AppHandle, sid: &str) {
    if let Some(r) = app.try_state::<crate::recording::Recordings>() {
        let _ = r.stop(sid);
    }
    if let Some(tm) = app.try_state::<crate::tunnels::TunnelManager>() {
        tm.stop_for_sid(sid);
    }
}

impl SessionManager {
    pub(crate) fn insert_ssh_session_if_absent(
        &self,
        sid: String,
        session: SshSession,
    ) -> Result<(), Box<(SshSession, String)>> {
        let mut sessions = match self.sessions.lock() {
            Ok(g) => g,
            Err(e) => return Err(Box::new((session, e.to_string()))),
        };
        if sessions.contains_key(&sid) {
            return Err(Box::new((session, "session already exists".into())));
        }
        let host_id = session.host_id;
        sessions.insert(sid.clone(), SessionEntry::Ssh(session));
        drop(sessions);
        self.record_session_ok(&sid, host_id);
        Ok(())
    }

    /// True SSH multiplexing clone: opens an independent login shell PTY channel on the
    /// already-authenticated `russh::client::Handle` of `source_sid` without re-authenticating.
    pub async fn clone_ssh_session(
        &self,
        app: &AppHandle,
        source_sid: &str,
        new_sid: &str,
        cols: u16,
        rows: u16,
        initial_cwd: Option<&str>,
    ) -> Result<(), String> {
        let (
            handle,
            remote_forwards,
            host_id,
            login_username,
            login_host,
            login_port,
            target_label,
            trust_scope,
            persistence_scope,
            file_transfer_mode,
            encoding_label,
            jump_handles,
            local_cmd_pre_disconnect,
        ) = {
            let guard = self.sessions.lock().map_err(|e| e.to_string())?;
            if guard.contains_key(new_sid) {
                return Err("目标克隆会话 ID 已存在".into());
            }
            match guard.get(source_sid) {
                Some(SessionEntry::Ssh(s)) => {
                    if s.bastion_single_pty {
                        return Err("单通道堡垒机模式不支持通道复用克隆".into());
                    }
                    let enc = s
                        .codec
                        .lock()
                        .map(|c| c.label().to_string())
                        .unwrap_or_else(|_| "UTF-8".into());
                    (
                        Arc::clone(&s.handle),
                        s.remote_forwards.clone(),
                        s.host_id,
                        s.login_username.clone(),
                        s.login_host.clone(),
                        s.login_port,
                        s.target_label.clone(),
                        s.trust_scope.clone(),
                        s.persistence_scope.clone(),
                        s.file_transfer_mode.clone(),
                        enc,
                        s.jump_handles.clone(),
                        s.local_cmd_pre_disconnect.clone(),
                    )
                }
                _ => return Err("源会话不是已连接的 SSH 会话".into()),
            }
        };

        let ch = handle
            .channel_open_session()
            .await
            .map_err(|e| format!("复用打开 SSH 通道失败：{e}"))?;
        let cols_u32 = cols.max(20) as u32;
        let rows_u32 = rows.max(5) as u32;
        ch.request_pty(false, "xterm-256color", cols_u32, rows_u32, 0, 0, &[])
            .await
            .map_err(|e| format!("克隆会话申请 PTY 失败：{e}"))?;
        ch.request_shell(false)
            .await
            .map_err(|e| format!("克隆会话启动 Shell 失败：{e}"))?;

        let (reader, writer) = ch.split();
        let writer = Arc::new(writer);
        if let Some(cwd) = initial_cwd.map(str::trim).filter(|s| !s.is_empty() && !s.contains(['\n', '\r', '\0'])) {
            let cmd = format!("cd {} && clear\n", crate::shell_integration::shell_quote(cwd));
            let _ = writer.data(cmd.as_bytes()).await;
        }

        let identity = Arc::new(());
        let flow = Arc::new(crate::terminal_flow::Flow::default());
        let codec = Arc::new(Mutex::new(crate::session_diagnostics::SessionCodec::new(&encoding_label)));
        let codec_reader = codec.clone();
        let active_file_transport = Arc::new(Mutex::new(
            crate::sftp::FileTransportState::for_configured(&file_transfer_mode),
        ));
        let bastion_tap: bastion_exec::BastionTap = Arc::new(Mutex::new(None));
        let bastion_tap_reader = bastion_tap.clone();
        let ssh_session = SshSession {
            identity: identity.clone(),
            flow: flow.clone(),
            host_id,
            login_username,
            login_host,
            login_port,
            target_label: target_label.clone(),
            trust_scope,
            persistent: None,
            persistence_scope,
            sftp_user: None,
            file_transfer_mode,
            active_file_transport,
            handle,
            remote_forwards,
            mosh: None,
            writer: Some(writer),
            bastion_single_pty: false,
            follow_interactive_shell: Arc::new(AtomicBool::new(false)),
            follow_shell_manual_override: Arc::new(AtomicBool::new(false)),
            shell_prompt_user: Arc::new(Mutex::new(None)),
            bastion_lock: Arc::new(tokio::sync::Mutex::new(())),
            bastion_tap,
            codec,
            jump_handles,
            local_cmd_pre_disconnect,
        };
        if let Err(boxed) = self.insert_ssh_session_if_absent(new_sid.to_string(), ssh_session) {
            let (dup, err) = *boxed;
            let _ = dup.close().await;
            return Err(err);
        }
        if let Some(d) = app.try_state::<crate::session_diagnostics::SessionDiagnostics>() {
            d.start(new_sid, &target_label, &target_label);
            d.record(new_sid, "info", "clone", format!("Multiplexed clone from {source_sid}"), None);
            d.finish(new_sid, "connected", Some("Multiplexed SSH channel open".into()));
        }
        let _ = app.emit(&format!("ready://{new_sid}"), ());

        let app2 = app.clone();
        let sid2 = new_sid.to_string();
        let term_event = format!("term://{new_sid}");
        let exit_event = format!("exit://{new_sid}");
        tauri::async_runtime::spawn(async move {
            let mut reader = reader;
            let mut code: Option<u32> = None;
            let mut b64_buf = String::with_capacity(24 * 1024);
            loop {
                match reader.wait().await {
                    Some(russh::ChannelMsg::Data { data } | russh::ChannelMsg::ExtendedData { data, .. }) => {
                        let out: std::borrow::Cow<'_, [u8]> = match codec_reader.lock() {
                            Ok(mut c) => match c.decode_output_cow(&data) {
                                std::borrow::Cow::Borrowed(_) => std::borrow::Cow::Borrowed(&data[..]),
                                std::borrow::Cow::Owned(v) => std::borrow::Cow::Owned(v),
                            },
                            Err(_) => std::borrow::Cow::Borrowed(&data[..]),
                        };
                        if let Some(tx) = bastion_tap_reader.lock().ok().and_then(|g| g.clone()) {
                            let _ = tx.send(String::from_utf8_lossy(out.as_ref()).into_owned());
                        }
                        if let Some(r) = app2.try_state::<crate::recording::Recordings>() {
                            r.output(&sid2, out.as_ref());
                        }
                        let mut failed = false;
                        for chunk in out.chunks(16 * 1024) {
                            let Some(end) = flow.reserve(chunk.len()).await else {
                                failed = true;
                                break;
                            };
                            b64_buf.clear();
                            base64::engine::general_purpose::STANDARD.encode_string(chunk, &mut b64_buf);
                            if app2
                                .emit(&term_event, serde_json::json!({"data": b64_buf.as_str(), "epoch": flow.epoch, "end": end}))
                                .is_err()
                            {
                                failed = true;
                                break;
                            }
                        }
                        if failed {
                            break;
                        }
                    }
                    Some(russh::ChannelMsg::ExitStatus { exit_status }) => code = Some(exit_status),
                    None | Some(russh::ChannelMsg::Close) => break,
                    _ => {}
                }
            }
            if !app2.state::<SessionManager>().reap(&sid2, &identity) {
                return;
            }
            let reason = if code.is_some() { "closed" } else { "disconnected" };
            let _ = app2.emit(&exit_event, serde_json::json!({ "code": code, "reason": reason }));
            if let Some(r) = app2.try_state::<crate::recording::Recordings>() {
                let _ = r.stop(&sid2);
            }
        });
        Ok(())
    }

    /// Lightweight SSH transport liveness probe: detects dead/half-open sockets after OS
    /// sleep/wake and triggers clean disconnect so the frontend can immediately reconnect.
    pub async fn check_liveness(&self, app: &AppHandle, sid: &str) -> Result<bool, String> {
        let (handle, identity, bastion_single_pty, is_mosh) = {
            let sessions = self.sessions.lock().map_err(|e| e.to_string())?;
            match sessions.get(sid) {
                None => return Ok(false),
                Some(SessionEntry::Local(_)) | Some(SessionEntry::SshExec(_)) | Some(SessionEntry::KubeWs(_)) | Some(SessionEntry::Stream(_)) => return Ok(true),
                Some(SessionEntry::Ssh(s)) => (
                    s.handle.clone(),
                    s.identity.clone(),
                    s.bastion_single_pty,
                    s.mosh.is_some(),
                ),
            }
        };
        if is_mosh {
            // Mosh UDP SSP manages its own roaming & heartbeats; never reap a roaming Mosh
            // terminal just because the auxiliary SSH TCP connection hiccuped on wake/network switch.
            return Ok(true);
        }
        let alive = if handle.is_closed() {
            false
        } else if bastion_single_pty {
            // Single-PTY bastions may disconnect or log violations when probing a 2nd session channel.
            true
        } else {
            let probe = tokio::time::timeout(
                std::time::Duration::from_secs(4),
                async {
                    let ch = handle.channel_open_session().await?;
                    let _ = ch.close().await;
                    Ok::<(), russh::Error>(())
                },
            )
            .await;
            classify_liveness_probe(probe)
        };
        if !alive && self.reap(sid, &identity) {
            app.state::<crate::zmodem::ZmodemSessions>().shutdown(sid);
            let _ = app.emit(
                &format!("exit://{sid}"),
                serde_json::json!({ "code": Option::<u32>::None, "reason": "disconnected" }),
            );
            if let Some(r) = app.try_state::<crate::recording::Recordings>() {
                let _ = r.stop(sid);
            }
            if let Some(tm) = app.try_state::<crate::tunnels::TunnelManager>() {
                tm.stop_for_sid(sid);
            }
        }
        Ok(alive)
    }


    pub async fn exec_ssh_bound(&self, sid: &str, host_id: i64, label: &str, scope: &str, cmd: &str) -> Result<ExecResult, String> {
        // Bind the verified connection itself; a reconnect must not retarget a pending write.
        enum Target {
            Exec(Arc<russh::client::Handle<crate::ssh::SshHandler>>),
            Bastion(bastion_exec::BastionTarget),
        }
        let target = {
            let sessions = self.sessions.lock().map_err(|e| e.to_string())?;
            match sessions.get(sid) {
                Some(SessionEntry::Ssh(s)) if s.host_id == host_id && s.target_label == label && s.persistence_scope == scope => {
                    if s.bastion_single_pty {
                        let writer = s.writer.clone().ok_or("堡垒机单通道写入句柄不可用")?;
                        Target::Bastion(bastion_exec::BastionTarget {
                            writer,
                            lock: s.bastion_lock.clone(),
                            tap: s.bastion_tap.clone(),
                        })
                    } else {
                        Target::Exec(s.handle.clone())
                    }
                }
                _ => return Err("会话对应主机已变化或已断开，请重新预览任务".into()),
            }
        };
        let cancel = tokio_util::sync::CancellationToken::new();
        match target {
            Target::Bastion(bastion) => bastion_exec::exec_via_single_pty(bastion, cmd, 30, &cancel).await,
            Target::Exec(handle) => {
                let t0 = std::time::Instant::now();
                let (output, code, interrupted, truncated) = crate::ssh::exec_once(&handle, cmd, 30, &cancel).await?;
                Ok(ExecResult { output, code: code.map(|c| c as i32), duration_ms: t0.elapsed().as_millis() as u64, truncated, interrupted })
            }
        }
    }

    fn ssh_scope(&self, sid: &str) -> Result<String, String> {
        match self.sessions.lock().map_err(|e| e.to_string())?.get(sid) {
            Some(SessionEntry::Ssh(s)) => Ok(format!("{}@{}", s.host_id, s.trust_scope)),
            _ => Err("跳板会话已断开，请先连接跳板".into()),
        }
    }

    /// Bind monitoring permission and probe selection to the same live connection.
    pub(crate) fn monitor_target(
        &self, sid: &str, confirmed_single_pty: bool,
    ) -> Result<(Arc<()>, bool), String> {
        let sessions = self.sessions.lock().map_err(|e| e.to_string())?;
        match sessions.get(sid) {
            Some(SessionEntry::Ssh(s)) if s.bastion_single_pty && !confirmed_single_pty =>
                Err("单通道堡垒机仅支持在终端确认空闲后手动采集 (manual sampling at an idle shell required)".into()),
            Some(SessionEntry::Ssh(s)) => Ok((s.identity.clone(), true)),
            Some(SessionEntry::Local(s)) if !s.interactive_only => Ok((s.identity.clone(), false)),
            Some(_) => Err("此终端仅用于交互操作。".into()),
            None => Err("session not found".into()),
        }
    }

    pub fn ssh_handle(
        &self,
        sid: &str,
    ) -> Result<Arc<russh::client::Handle<crate::ssh::SshHandler>>, String> {
        match self.sessions.lock().map_err(|e| e.to_string())?.get(sid) {
            Some(SessionEntry::Ssh(s)) => Ok(s.handle.clone()),
            _ => Err("SFTP 需要已连接的 SSH 会话".into()),
        }
    }

    pub fn abort_exec(&self, sid: &str, execution_id: &str) -> Result<(), String> {
        let sessions = self.sessions.lock().map_err(|e| e.to_string())?;
        if !sessions.contains_key(sid) { return Ok(()); }
        // 取消可能先于执行 IPC 到达；保留令牌直到该执行到达或会话关闭。
        self.executions.lock().map_err(|e| e.to_string())?
            .entry((sid.into(), execution_id.into())).or_default().cancel();
        Ok(())
    }

    pub(super) fn cancel_execs(&self, sid: &str) {
        if let Ok(mut executions) = self.executions.lock() {
            executions.retain(|(session, _), token| {
                if session != sid { return true; }
                token.cancel();
                false
            });
        }
    }

    pub async fn exec(
        &self,
        sid: &str,
        cmd: &str,
        timeout_secs: u64,
        execution_id: &str,
    ) -> Result<ExecResult, String> {
        self.exec_bound_inner(sid, cmd, timeout_secs, execution_id, None, false)
            .await
    }

    /// Tool-oriented execution (AI Agent / MCP): honors both `bastion_single_pty` and an explicit
    /// user-enabled `follow_interactive_shell` toggle on the live SSH tab.
    pub async fn exec_for_tool(
        &self,
        sid: &str,
        cmd: &str,
        timeout_secs: u64,
        execution_id: &str,
    ) -> Result<ExecResult, String> {
        self.exec_bound_inner(sid, cmd, timeout_secs, execution_id, None, true)
            .await
    }

    pub async fn exec_bound(
        &self,
        sid: &str,
        cmd: &str,
        timeout_secs: u64,
        execution_id: &str,
        identity: Option<&Arc<()>>,
    ) -> Result<ExecResult, String> {
        self.exec_bound_inner(sid, cmd, timeout_secs, execution_id, identity, false)
            .await
    }

    pub async fn exec_bound_for_tool(
        &self,
        sid: &str,
        cmd: &str,
        timeout_secs: u64,
        execution_id: &str,
        identity: Option<&Arc<()>>,
    ) -> Result<ExecResult, String> {
        self.exec_bound_inner(sid, cmd, timeout_secs, execution_id, identity, true)
            .await
    }

    /// Streaming tool execution on a live SSH session (`conch_job_submit` / ops engine):
    /// routes through interactive PTY when `bastion_single_pty` or `follow_interactive_shell`
    /// is active, otherwise uses an independent SSH `exec` subchannel.
    pub async fn exec_streaming_for_tool(
        &self,
        sid: &str,
        cmd: &str,
        timeout_secs: u64,
        cancel: &CancellationToken,
        sink: &crate::mcp::jobs::JobSink,
    ) -> crate::mcp::jobs::StreamExecOutcome {
        enum Target {
            SshExec(Arc<russh::client::Handle<crate::ssh::SshHandler>>),
            SshPty(bastion_exec::BastionTarget),
        }
        let target = {
            let Ok(sessions) = self.sessions.lock() else {
                return crate::mcp::jobs::StreamExecOutcome::Failed("无法锁定会话表".into());
            };
            match sessions.get(sid) {
                Some(SessionEntry::Ssh(s))
                    if (s.bastion_single_pty
                        || s.follow_interactive_shell.load(Ordering::Relaxed))
                        && s.writer.is_some() =>
                {
                    let Some(writer) = s.writer.clone() else {
                        return crate::mcp::jobs::StreamExecOutcome::Failed(
                            "交互终端写入句柄不可用".into(),
                        );
                    };
                    Target::SshPty(bastion_exec::BastionTarget {
                        writer,
                        lock: s.bastion_lock.clone(),
                        tap: s.bastion_tap.clone(),
                    })
                }
                Some(SessionEntry::Ssh(s)) => Target::SshExec(s.handle.clone()),
                _ => {
                    return crate::mcp::jobs::StreamExecOutcome::Failed(
                        "会话不存在或不是已连接的 SSH 会话".into(),
                    );
                }
            }
        };
        let host_id = self.session_host_id(sid);
        match target {
            Target::SshExec(handle) => {
                let outcome = crate::ssh::exec_streaming(&handle, cmd, timeout_secs, cancel, |chunk| {
                    sink.push(chunk);
                })
                .await;
                match &outcome {
                    crate::mcp::jobs::StreamExecOutcome::Completed(_) => {
                        self.record_session_ok(sid, host_id);
                    }
                    crate::mcp::jobs::StreamExecOutcome::Failed(err) => {
                        self.record_session_error(sid, host_id, err);
                    }
                    _ => {}
                }
                outcome
            }
            Target::SshPty(bastion) => {
                match bastion_exec::exec_via_single_pty(bastion, cmd, timeout_secs, cancel).await {
                    Ok(res) => {
                        if !res.output.is_empty() {
                            sink.push(res.output.as_bytes());
                        }
                        if cancel.is_cancelled() {
                            crate::mcp::jobs::StreamExecOutcome::Cancelled
                        } else if res.interrupted && res.code.is_none() {
                            if res.output.contains("超时") {
                                crate::mcp::jobs::StreamExecOutcome::TimedOut
                            } else {
                                self.record_session_error(sid, host_id, &res.output);
                                crate::mcp::jobs::StreamExecOutcome::Failed(res.output)
                            }
                        } else {
                            self.record_session_ok(sid, host_id);
                            crate::mcp::jobs::StreamExecOutcome::Completed(res.code)
                        }
                    }
                    Err(err) => {
                        self.record_session_error(sid, host_id, &err);
                        crate::mcp::jobs::StreamExecOutcome::Failed(err)
                    }
                }
            }
        }
    }

    async fn exec_bound_inner(
        &self,
        sid: &str,
        cmd: &str,
        timeout_secs: u64,
        execution_id: &str,
        identity: Option<&Arc<()>>,
        prefer_interactive_shell: bool,
    ) -> Result<ExecResult, String> {
        enum ExecTarget {
            Local,
            SshExec(Arc<russh::client::Handle<crate::ssh::SshHandler>>),
            SshBastion(bastion_exec::BastionTarget),
        }
        let key = (sid.to_string(), execution_id.to_string());
        let (target, cancel) = {
            let sessions = self.sessions.lock().map_err(|e| e.to_string())?;
            let session = sessions.get(sid).ok_or("session not found")?;
            let current = match session {
                SessionEntry::Local(s) => &s.identity,
                SessionEntry::Ssh(s) => &s.identity,
                SessionEntry::SshExec(s) => &s.identity,
                SessionEntry::KubeWs(s) => &s.identity,
                SessionEntry::Stream(s) => &s.identity,
            };
            if identity.is_some_and(|approved|!Arc::ptr_eq(approved,current)){return Err("连接已替换，原审批未派发".into());}
            let target = match session {
                SessionEntry::Local(s) if !s.interactive_only => ExecTarget::Local,
                SessionEntry::Local(_) | SessionEntry::SshExec(_) | SessionEntry::KubeWs(_) | SessionEntry::Stream(_) => return Err("此终端仅用于交互操作。".into()),
                SessionEntry::Ssh(s)
                    if s.bastion_single_pty
                        || (prefer_interactive_shell
                            && s.follow_interactive_shell.load(Ordering::Relaxed)
                            && s.writer.is_some()) =>
                {
                    let writer = s.writer.clone().ok_or("堡垒机单通道写入句柄不可用")?;
                    ExecTarget::SshBastion(bastion_exec::BastionTarget {
                        writer,
                        lock: s.bastion_lock.clone(),
                        tap: s.bastion_tap.clone(),
                    })
                }
                SessionEntry::Ssh(s) => ExecTarget::SshExec(s.handle.clone()),
            };
            let mut executions = self.executions.lock().map_err(|e| e.to_string())?;
            if executions.get(&key).is_some_and(|t| !t.is_cancelled()) {
                return Err("命令正在执行，不能重复提交".into());
            }
            let cancel = executions.entry(key.clone()).or_default().clone();
            (target, cancel)
        };
        // 远程协助可能在等待 SSH 时断开，Future 被丢弃也要释放执行登记。
        struct ExecutionGuard<'a>(&'a SessionManager, (String, String));
        impl Drop for ExecutionGuard<'_> {
            fn drop(&mut self) {
                if let Ok(mut executions) = self.0.executions.lock() {
                    if let Some(token) = executions.remove(&self.1) {
                        token.cancel();
                    }
                }
            }
        }
        let _execution = ExecutionGuard(self, key);
        let t0 = std::time::Instant::now();
        let result = if cancel.is_cancelled() {
            Ok(ExecResult {
                output: "命令已取消（未启动）".into(),
                code: None,
                duration_ms: t0.elapsed().as_millis() as u64,
                truncated: false,
                interrupted: true,
            })
        } else {
            match target {
                ExecTarget::SshBastion(bastion) => {
                    bastion_exec::exec_via_single_pty(bastion, cmd, timeout_secs, &cancel).await
                }
                ExecTarget::SshExec(handle) => {
                    crate::ssh::exec_once(&handle, cmd, timeout_secs, &cancel)
                        .await
                        .map(|(output, code, interrupted, truncated)| ExecResult {
                            output,
                            code: code.map(|v| v as i32),
                            duration_ms: t0.elapsed().as_millis() as u64,
                            truncated,
                            interrupted,
                        })
                }
                ExecTarget::Local => exec_local(cmd, timeout_secs, &cancel).await.map(
                    |(output, code, interrupted, truncated)| ExecResult {
                        output,
                        code,
                        duration_ms: t0.elapsed().as_millis() as u64,
                        truncated,
                        interrupted,
                    },
                ),
            }
        };
        let ssh_host_id = self.session_host_id(sid);
        match &result {
            Ok(_) => self.record_session_ok(sid, ssh_host_id),
            Err(e) => self.record_session_error(sid, ssh_host_id, e),
        }
        result
    }

    /// Open an interactive PTY exec channel (e.g., remote `docker exec -it`) over an
    /// existing authenticated SSH session without disconnecting the parent transport on close.
    pub async fn open_ssh_exec_pty(
        &self,
        app: &AppHandle,
        sid: &str,
        ssh_sid: &str,
        command: &str,
        label: String,
    ) -> Result<(), String> {
        if sid.is_empty() {
            return Err("sid must not be empty".into());
        }
        let handle = {
            let sessions = self.sessions.lock().map_err(|e| e.to_string())?;
            if sessions.contains_key(sid) {
                return Err("session already exists".into());
            }
            match sessions.get(ssh_sid) {
                Some(SessionEntry::Ssh(s)) => s.handle.clone(),
                _ => return Err("未找到已连接的远端 SSH 会话，请先连接目标主机。".into()),
            }
        };
        let channel = handle
            .channel_open_session()
            .await
            .map_err(|e| format!("打开远端容器通道失败：{e}"))?;
        channel
            .request_pty(true, "xterm-256color", 80, 24, 0, 0, &[])
            .await
            .map_err(|e| format!("请求远端容器 PTY 失败：{e}"))?;
        channel
            .exec(true, command)
            .await
            .map_err(|e| format!("启动远端容器终端失败：{e}"))?;

        let (mut reader, writer) = channel.split();
        let writer = Arc::new(writer);
        let identity = Arc::new(());
        let flow = Arc::new(crate::terminal_flow::Flow::default());
        let duplicate = {
            let mut sessions = self.sessions.lock().map_err(|e| e.to_string())?;
            if sessions.contains_key(sid) {
                Some(writer)
            } else {
                sessions.insert(
                    sid.to_string(),
                    SessionEntry::SshExec(SshExecSession {
                        identity: identity.clone(),
                        flow: flow.clone(),
                        label,
                        writer,
                    }),
                );
                None
            }
        };
        if let Some(dup_writer) = duplicate {
            let _ = dup_writer.close().await;
            return Err("session already exists".into());
        }

        let _ = app.emit(&format!("ready://{sid}"), ());
        let app2 = app.clone();
        let sid2 = sid.to_string();
        let term_event = format!("term://{sid}");
        let exit_event = format!("exit://{sid}");
        tauri::async_runtime::spawn(async move {
            let mut code: Option<u32> = None;
            'read: while let Some(msg) = reader.wait().await {
                match msg {
                    russh::ChannelMsg::Data { data }
                    | russh::ChannelMsg::ExtendedData { data, .. } => {
                        for chunk in data.chunks(16 * 1024) {
                            let Some(end) = flow.reserve(chunk.len()).await else {
                                break 'read;
                            };
                            let payload = base64::engine::general_purpose::STANDARD.encode(chunk);
                            if app2
                                .emit(
                                    &term_event,
                                    serde_json::json!({"data": payload, "epoch": flow.epoch, "end": end}),
                                )
                                .is_err()
                            {
                                break 'read;
                            }
                        }
                    }
                    russh::ChannelMsg::ExitStatus { exit_status } => code = Some(exit_status),
                    russh::ChannelMsg::Eof | russh::ChannelMsg::Close => break,
                    _ => {}
                }
            }
            if !app2.state::<SessionManager>().reap(&sid2, &identity) {
                return;
            }
            let reason = if code.is_some() { "closed" } else { "disconnected" };
            let _ = app2.emit(
                &exit_event,
                serde_json::json!({ "code": code, "reason": reason }),
            );
        });
        Ok(())
    }

}

pub(super) async fn exec_local(
    cmd: &str,
    timeout_secs: u64,
    cancel: &CancellationToken,
) -> Result<(String, Option<i32>, bool, bool), String> {
    use std::process::Stdio;
    use std::time::Duration;
    let mut command = tokio::process::Command::new(if cfg!(windows) { "powershell.exe" } else { "sh" });
    #[cfg(windows)]
    command.args(["-NoProfile", "-NonInteractive", "-Command"])
        .creation_flags(0x08000000); // CREATE_NO_WINDOW: Agent commands have piped output.
    #[cfg(windows)]
    let cmd = format!("[Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false); $OutputEncoding = [Console]::OutputEncoding; {cmd}");
    #[cfg(unix)]
    command.arg("-c").process_group(0);
    let mut child = command.arg(cmd).stdin(Stdio::null())
        .stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true)
        .spawn().map_err(|e| e.to_string())?;
    let pid = child.id().ok_or("无法获取命令进程 ID")?;
    let mut stdout = child.stdout.take().ok_or("无法读取 stdout")?;
    let mut stderr = child.stderr.take().ok_or("无法读取 stderr")?;
    let mut capture = crate::output::OutputBuffer::default();
    let result = tokio::select! {
        biased;
        _ = cancel.cancelled() => Err("命令已取消".to_string()),
        _ = tokio::time::sleep(Duration::from_secs(timeout_secs)) => Err(format!("命令超时（{timeout_secs}s）")),
        result = async {
            let mut out = [0u8; 8192];
            let mut err = [0u8; 8192];
            let (mut stdout_open, mut stderr_open) = (true, true);
            let mut status = None;
            while stdout_open || stderr_open || status.is_none() {
                tokio::select! {
                    n = stdout.read(&mut out), if stdout_open => {
                        let n = n?;
                        stdout_open = n != 0;
                        capture.push(&out[..n]);
                    }
                    n = stderr.read(&mut err), if stderr_open => {
                        let n = n?;
                        stderr_open = n != 0;
                        capture.push(&err[..n]);
                    }
                    result = child.wait(), if status.is_none() => { status = Some(result?); }
                }
            }
            Ok::<_, std::io::Error>(status.expect("wait completed"))
        } => result.map_err(|e| format!("读取命令结果失败：{e}")),
    };
    match result {
        Ok(status) => {
            let (output, truncated) = capture.finish();
            Ok((output, status.code(), false, truncated))
        }
        Err(reason) => {
            // shortcut: Unix 清理同一进程组，主动 setsid 脱离的进程需另行监督。
            #[cfg(unix)]
            let mut killer = tokio::process::Command::new("/bin/kill");
            #[cfg(unix)]
            killer.args(["-KILL", "--", &format!("-{pid}")]);
            #[cfg(windows)]
            let mut killer = tokio::process::Command::new("taskkill.exe");
            #[cfg(windows)]
            killer.args(["/PID", &pid.to_string(), "/T", "/F"]).creation_flags(0x08000000);
            let killed = tokio::time::timeout(Duration::from_secs(5), killer.kill_on_drop(true).output()).await;
            let confirmed = matches!(&killed, Ok(Ok(output)) if output.status.success());
            // 进程树清理失败也回收直属子进程，但不能声称整棵进程树已停止。
            let _ = child.start_kill();
            let reaped = tokio::time::timeout(Duration::from_secs(5), child.wait()).await;
            if confirmed && matches!(reaped, Ok(Ok(_))) {
                Ok((format!("{reason}；本地命令进程组已终止"), None, true, false))
            } else {
                Ok((format!("{reason}；无法确认全部子进程已终止，状态未知，请检查"), None, true, false))
            }
        }
    }
}
