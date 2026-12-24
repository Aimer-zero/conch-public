//! Staged SSH session opening (`open_ssh`, `open_ssh_input`, `open_ssh_options`).
//!
//! Structured as 5 clear stages:
//! 1. `load_ssh_connect_plan` — resolve target host, jump chain snapshots, trust store, and known host
//! 2. `connect_headless_jump_chain` — dial multi-hop jump bastions cleanly with rollback on failure
//! 3. `resolve_target_cred_and_opts` — hydrate saved credentials or prompt interactively
//! 4. `mosh::try_open_mosh_session` — optional Mosh UDP roaming transport (native / external PTY)
//! 5. Interactive SSH PTY open, registration, post-connect hooks, and `reader::spawn_ssh_shell_reader`

use super::{
    mosh::{MoshOpenCtx, MoshOpenOutcome},
    reader::{spawn_ssh_shell_reader, SshShellReaderCtx},
    *,
};

type JumpSnap = (
    crate::store::Host,
    Option<String>,
    Option<crate::store::CredentialRecord>,
    String,
);

struct SshConnectPlan {
    host: crate::store::Host,
    quick_cred: Option<(crate::ssh::AuthCred, crate::ssh::ConnectOpts)>,
    known: Option<String>,
    trust_scope: String,
    trust_store: Arc<crate::ssh_pki::HostTrustStore>,
    reusable_cred: Option<crate::store::CredentialRecord>,
    headless_jump_snaps: Vec<JumpSnap>,
}

impl SessionManager {
    #[allow(clippy::too_many_arguments)]
    fn load_ssh_connect_plan(
        &self,
        app: &AppHandle,
        host_id: i64,
        accept_hostkey: bool,
        via_sid: Option<&str>,
        jump_scope: Option<&str>,
        quick: Option<crate::store::HostInput>,
        expected_host: Option<&str>,
    ) -> Result<SshConnectPlan, String> {
        let store = app.state::<std::sync::Mutex<crate::store::Store>>();
        let g = store.lock().map_err(|e| e.to_string())?;
        let (mut host, quick_cred) = if let Some(input) = quick {
            let (host, cred, opts) = host_and_cred_from_quick(input)?;
            (host, Some((cred, opts)))
        } else {
            let host = g.host_by_id(host_id)?;
            validate_connection_identity(&host, expected_host)?;
            (host, None)
        };
        let explicit_jumps = crate::store::parse_jump_host_ids(&host.jump_host_ids);
        let mut headless_jump_snaps: Vec<JumpSnap> = Vec::new();
        let mut effective_jump_scope = jump_scope.map(str::to_string);
        if via_sid.is_none() && !explicit_jumps.is_empty() {
            let mut prev_scope: Option<String> = None;
            for jid in explicit_jumps {
                let jhost = g.host_by_id(jid)?;
                let jscope = match &prev_scope {
                    Some(p) => format!("via:{p}/{}:{}", jhost.host, jhost.port),
                    None => jhost.host.clone(),
                };
                let jknown = g.known_host_get(&jscope, jhost.port)?;
                let jcred = if !jhost.credential_id.is_empty() {
                    g.credential_get(&jhost.credential_id)?
                } else {
                    None
                };
                prev_scope = Some(format!("{}@{jscope}", jhost.id));
                headless_jump_snaps.push((jhost, jknown, jcred, jscope));
            }
            effective_jump_scope = prev_scope;
        } else if let Some(required) = host.jump_host_id {
            let parent = via_sid.ok_or("此主机要求通过已配置的跳板连接")?;
            let actual = self.ssh_target(parent)?;
            let expected = g.host_by_id(required)?;
            let label = format!(
                "{} ({}@{}:{})",
                expected.alias, expected.username, expected.host, expected.port
            );
            if actual.0 != required || actual.1 != label {
                return Err("当前跳板与已保存的主机配置不匹配，请重新连接跳板".into());
            }
        }
        let trust_scope = effective_jump_scope
            .as_ref()
            .map(|j| format!("via:{j}/{}:{}", host.host, host.port))
            .unwrap_or_else(|| host.host.clone());
        let known = if accept_hostkey {
            None
        } else {
            g.known_host_get(&trust_scope, host.port)?
        };
        let trust_store = Arc::new(crate::ssh_pki::HostTrustStore::load_system_and_store(&g));
        let reusable_cred = if !host.credential_id.is_empty() {
            g.credential_get(&host.credential_id)?
        } else {
            None
        };
        if let Some(ref rec) = reusable_cred {
            if host.username.trim().is_empty() && !rec.username.trim().is_empty() {
                host.username = rec.username.trim().to_string();
            }
        }
        Ok(SshConnectPlan {
            host,
            quick_cred,
            known,
            trust_scope,
            trust_store,
            reusable_cred,
            headless_jump_snaps,
        })
    }

    async fn connect_headless_jump_chain(
        app: &AppHandle,
        sid: &str,
        diag: Option<&crate::session_diagnostics::SessionDiagnostics>,
        trust_store: &Arc<crate::ssh_pki::HostTrustStore>,
        headless_jump_snaps: Vec<JumpSnap>,
        initial_jump: Option<Arc<russh::client::Handle<crate::ssh::SshHandler>>>,
    ) -> Result<
        (
            Option<Arc<russh::client::Handle<crate::ssh::SshHandler>>>,
            Vec<Arc<russh::client::Handle<crate::ssh::SshHandler>>>,
        ),
        String,
    > {
        let mut jump_handles: Vec<Arc<russh::client::Handle<crate::ssh::SshHandler>>> = Vec::new();
        let mut prev_handle = initial_jump;
        for (idx, (mut jhost, jknown, jcred_rec, _jscope)) in
            headless_jump_snaps.into_iter().enumerate()
        {
            if let Some(ref rec) = jcred_rec {
                if jhost.username.trim().is_empty() && !rec.username.trim().is_empty() {
                    jhost.username = rec.username.trim().to_string();
                }
            }
            if let Some(d) = diag {
                d.record(
                    sid,
                    "info",
                    "jump_hop",
                    format!(
                        "Connecting jump hop #{}: {} ({}@{}:{})",
                        idx + 1,
                        jhost.alias,
                        jhost.username,
                        jhost.host,
                        jhost.port
                    ),
                    None,
                );
            }
            let jhost_clone = jhost.clone();
            let jcred_clone = jcred_rec.clone();
            let (jcred, mut jopts) = tokio::task::spawn_blocking(move || {
                let cred =
                    crate::commands::cred_for_host_with_record(&jhost_clone, jcred_clone.as_ref())?;
                let opts = crate::commands::authenticated_connect_opts(&jhost_clone)?;
                Ok::<_, String>((cred, opts))
            })
            .await
            .map_err(|e| e.to_string())??;
            jopts.auth_responder = Some(
                crate::auth::Context {
                    app: app.clone(),
                    sid: sid.into(),
                    label: format!(
                        "跳板 {} ({}@{}:{})",
                        jhost.alias, jhost.username, jhost.host, jhost.port
                    ),
                }
                .responder(),
            );
            let jcap: Arc<Mutex<Option<crate::ssh_pki::CapturedHostKey>>> =
                Arc::new(Mutex::new(None));
            let jpolicy = crate::ssh::KeyPolicy::Check {
                host: jhost.host.clone(),
                port: jhost.port,
                known: jknown,
                trust: Arc::clone(trust_store),
                captured: jcap,
            };
            match crate::ssh::connect_via(
                &jhost.host,
                jhost.port,
                &jhost.username,
                &jcred,
                jpolicy,
                &jopts,
                prev_handle.clone(),
            )
            .await
            {
                Ok(out) => {
                    let h = Arc::new(out.handle);
                    prev_handle = Some(h.clone());
                    jump_handles.push(h);
                }
                Err(e) => {
                    disconnect_jump_handles(&jump_handles).await;
                    let msg = format!("跳板主机「{}」连接失败：{e}", jhost.alias);
                    if let Some(d) = diag {
                        d.record(sid, "error", "jump_hop", msg.clone(), None);
                        d.finish(sid, "failed", Some(msg.clone()));
                    }
                    return Err(msg);
                }
            }
        }
        Ok((prev_handle, jump_handles))
    }

    async fn resolve_target_cred_and_opts(
        sid: &str,
        host: &crate::store::Host,
        quick_cred: Option<(crate::ssh::AuthCred, crate::ssh::ConnectOpts)>,
        reusable_cred: Option<&crate::store::CredentialRecord>,
        auth_ctx: &crate::auth::Context,
        diag: Option<&crate::session_diagnostics::SessionDiagnostics>,
        jump_handles: &[Arc<russh::client::Handle<crate::ssh::SshHandler>>],
    ) -> Result<(crate::ssh::AuthCred, crate::ssh::ConnectOpts), String> {
        match quick_cred {
            Some(c) => Ok(c),
            None => {
                let host_for_cred = host.clone();
                let rec_for_cred = reusable_cred.cloned();
                let fetched = tokio::task::spawn_blocking(move || {
                    let cred_res = crate::commands::cred_for_host_with_record(
                        &host_for_cred,
                        rec_for_cred.as_ref(),
                    );
                    let opts = crate::commands::authenticated_connect_opts(&host_for_cred)?;
                    Ok::<_, String>((cred_res, opts))
                })
                .await
                .map_err(|e| e.to_string())??;
                match fetched.0 {
                    Ok(c) => Ok((c, fetched.1)),
                    Err(_) if host.auth_type == "password" && reusable_cred.is_none() => {
                        if let Some(d) = diag {
                            d.record(
                                sid,
                                "info",
                                "auth",
                                "Prompting interactively for SSH password",
                                None,
                            );
                        }
                        let answers = auth_ctx.clone().responder()(
                            "未保存主机密码，请输入登录密码".into(),
                            vec![crate::auth::Prompt {
                                text: format!("Password ({}@{}):", host.username, host.host),
                                echo: false,
                            }],
                        )
                        .await?;
                        let pw = answers.into_iter().next().unwrap_or_default();
                        Ok((crate::ssh::AuthCred::Password(pw), fetched.1))
                    }
                    Err(e) => {
                        disconnect_jump_handles(jump_handles).await;
                        if let Some(d) = diag {
                            d.finish(sid, "failed", Some(e.clone()));
                        }
                        Err(e)
                    }
                }
            }
        }
    }

    /// M2 Task 5：打开 SSH 交互终端并接入读循环。
    ///
    /// hostkey 流（TOFU）：
    /// - `accept_hostkey=false`：`Check` 策略，已知指纹匹配才放行；
    ///   连接失败且带回指纹时三态分类——
    ///   无记录 → `HostKeyConfirm`（首次接入）；有记录但不同 → `HostKeyChanged`（告警）；
    ///   指纹匹配 → 失败另有原因（认证/网络等），透传真实错误。
    /// - `accept_hostkey=true`：仍用 Check，只接受用户看到并确认的确切指纹，
    ///   连接成功后写入按跳板路径隔离的 known_hosts。
    pub async fn open_ssh(
        &self,
        app: &AppHandle,
        sid: &str,
        host_id: i64,
        accept_hostkey: bool,
        expected_fingerprint: Option<&str>,
        via_sid: Option<&str>,
    ) -> Result<crate::commands::OpenStatus, String> {
        self.open_ssh_input(
            app,
            sid,
            host_id,
            accept_hostkey,
            expected_fingerprint,
            via_sid,
            None,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn open_ssh_input(
        &self,
        app: &AppHandle,
        sid: &str,
        host_id: i64,
        accept_hostkey: bool,
        expected_fingerprint: Option<&str>,
        via_sid: Option<&str>,
        quick: Option<crate::store::HostInput>,
    ) -> Result<crate::commands::OpenStatus, String> {
        self.open_ssh_options(
            app,
            sid,
            host_id,
            accept_hostkey,
            expected_fingerprint,
            via_sid,
            quick,
            None,
            None,
            false,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn open_ssh_options(
        &self,
        app: &AppHandle,
        sid: &str,
        host_id: i64,
        accept_hostkey: bool,
        expected_fingerprint: Option<&str>,
        via_sid: Option<&str>,
        quick: Option<crate::store::HostInput>,
        persistent: Option<&str>,
        expected_host: Option<&str>,
        auto_tmux: bool,
    ) -> Result<crate::commands::OpenStatus, String> {
        if sid.is_empty() {
            return Err("sid must not be empty".into());
        }
        if self
            .sessions
            .lock()
            .map_err(|e| e.to_string())?
            .contains_key(sid)
        {
            return Err("session already exists".into());
        }
        let initial_jump = via_sid.map(|via| self.ssh_handle(via)).transpose()?;
        let jump_scope = via_sid.map(|via| self.ssh_scope(via)).transpose()?;
        if accept_hostkey && expected_fingerprint.is_none() {
            return Err("缺少用户已确认的指纹，请重新连接".into());
        }

        // Stage 1: Load target host, trust store, and jump chain plan
        let SshConnectPlan {
            host,
            quick_cred,
            mut known,
            trust_scope,
            trust_store,
            reusable_cred,
            headless_jump_snaps,
        } = self.load_ssh_connect_plan(
            app,
            host_id,
            accept_hostkey,
            via_sid,
            jump_scope.as_deref(),
            quick,
            expected_host,
        )?;

        let diag = app.try_state::<crate::session_diagnostics::SessionDiagnostics>();
        if let Some(d) = diag.as_deref() {
            d.start(sid, &format!("{}:{}", host.host, host.port), &host.alias);
            d.record(
                sid,
                "info",
                "init",
                format!(
                    "Opening SSH session to {}@{}:{}",
                    host.username, host.host, host.port
                ),
                None,
            );
        }
        if !host.local_cmd_pre_connect.trim().is_empty() {
            if let Err(e) = crate::session_diagnostics::run_local_hook(
                &host.local_cmd_pre_connect,
                "pre_connect",
                sid,
                diag.as_deref(),
            )
            .await
            {
                if let Some(d) = diag.as_deref() {
                    d.finish(sid, "failed", Some(e.clone()));
                }
                return Err(e);
            }
        }

        // Stage 2: Connect multi-hop headless jump chain (if configured)
        let had_headless_jumps = !headless_jump_snaps.is_empty();
        let (jump, jump_handles) = if had_headless_jumps {
            Self::connect_headless_jump_chain(
                app,
                sid,
                diag.as_deref(),
                &trust_store,
                headless_jump_snaps,
                initial_jump,
            )
            .await?
        } else {
            (initial_jump, Vec::new())
        };
        if had_headless_jumps && !accept_hostkey && known.is_none() {
            let store = app.state::<std::sync::Mutex<crate::store::Store>>();
            if let Some(fetched) = store
                .lock()
                .ok()
                .and_then(|g| g.known_host_get(&trust_scope, host.port).ok())
                .flatten()
            {
                known = Some(fetched);
            }
        }

        // Stage 3: Resolve target credentials & dial SSH transport
        let auth_ctx = crate::auth::Context {
            app: app.clone(),
            sid: sid.into(),
            label: format!("{}@{}:{}", host.username, host.host, host.port),
        };
        let (cred, mut opts) = Self::resolve_target_cred_and_opts(
            sid,
            &host,
            quick_cred,
            reusable_cred.as_ref(),
            &auth_ctx,
            diag.as_deref(),
            &jump_handles,
        )
        .await?;

        let captured: Arc<Mutex<Option<crate::ssh_pki::CapturedHostKey>>> =
            Arc::new(Mutex::new(None));
        let policy = crate::ssh::KeyPolicy::Check {
            host: host.host.clone(),
            port: host.port,
            known: if accept_hostkey {
                expected_fingerprint.map(str::to_owned)
            } else {
                known.clone()
            },
            trust: Arc::clone(&trust_store),
            captured: captured.clone(),
        };
        opts.auth_responder = Some(auth_ctx.responder());
        let fido_app = app.clone();
        let fido_sid = sid.to_string();
        opts.fido_notifier = Some(Arc::new(move |mut ev: crate::ssh::FidoTouchEvent| {
            ev.sid = fido_sid.clone();
            let _ = fido_app.emit("ssh-fido-touch", ev);
        }));
        let (handle, remote_forwards, x11_state) =
            match crate::ssh::connect_via(&host.host, host.port, &host.username, &cred, policy, &opts, jump)
                .await
            {
                Ok(out) => (out.handle, out.remote_forwards, out.x11),
                Err(e) => {
                    disconnect_jump_handles(&jump_handles).await;
                    if let Some(d) = app.try_state::<crate::session_diagnostics::SessionDiagnostics>() {
                        d.record(sid, "error", "connect", format!("SSH connect failed: {e}"), None);
                        d.finish(sid, "failed", Some(e.clone()));
                    }
                    let cap = captured.lock().unwrap_or_else(|err| err.into_inner()).clone();
                    return classify_ssh_connect_error(accept_hostkey, expected_fingerprint, cap, e);
                }
            };

        if accept_hostkey {
            if let Err(e) = persist_tofu_hostkey(app, &trust_scope, host.port, &captured) {
                let _ = handle
                    .disconnect(russh::Disconnect::ByApplication, "", "en")
                    .await;
                disconnect_jump_handles(&jump_handles).await;
                return Err(e);
            }
        }

        // Stage 4: Optional Mosh UDP transport bootstrap
        let auto_tmux_name = (persistent.is_none() && auto_tmux)
            .then(|| crate::shell_integration::auto_tmux_session_name(sid));
        let file_transfer_mode = crate::store::normalize_file_transfer_mode(&host.file_transfer_mode);
        let mosh_mode = crate::mosh::normalize_mosh_mode(&host.mosh_mode);
        let (mut handle, remote_forwards) = if !host.bastion_single_pty && mosh_mode != "off" {
            match self
                .try_open_mosh_session(
                    MoshOpenCtx {
                        app,
                        sid,
                        host_id,
                        host: &host,
                        via_sid,
                        persistent,
                        trust_scope: &trust_scope,
                        file_transfer_mode: &file_transfer_mode,
                        mosh_mode: &mosh_mode,
                        opts_has_proxy: opts.proxy.is_some(),
                        jump_handles: &jump_handles,
                        captured: &captured,
                    },
                    handle,
                    remote_forwards,
                )
                .await?
            {
                MoshOpenOutcome::Opened(status) => return Ok(status),
                MoshOpenOutcome::FallbackToSsh {
                    handle: h,
                    remote_forwards: rf,
                } => (h, rf),
            }
        } else {
            (handle, remote_forwards)
        };

        // Stage 5: Open interactive SSH PTY channel, register session, and spawn reader task
        let (channel, resolved_persistent) = if host.bastion_single_pty {
            match crate::ssh::open_shell_with_options(
                &mut handle,
                80,
                24,
                host.forward_agent,
                x11_state.as_ref(),
            )
            .await
            {
                Ok(ch) => (ch, None),
                Err(e) => {
                    let _ = handle
                        .disconnect(russh::Disconnect::ByApplication, "", "en")
                        .await;
                    disconnect_jump_handles(&jump_handles).await;
                    return Err(e);
                }
            }
        } else {
            match crate::ssh::open_shell_configured_with_options(
                &mut handle,
                80,
                24,
                persistent,
                auto_tmux_name.as_deref(),
                host.forward_agent,
                x11_state.as_ref(),
            )
            .await
            {
                Ok(res) => res,
                Err(e) => {
                    let _ = handle
                        .disconnect(russh::Disconnect::ByApplication, "", "en")
                        .await;
                    disconnect_jump_handles(&jump_handles).await;
                    return Err(e);
                }
            }
        };

        let (reader, writer) = channel.split();
        let writer = Arc::new(writer);
        let identity = Arc::new(());
        let flow = Arc::new(crate::terminal_flow::Flow::default());
        let fingerprint = match extract_verified_fingerprint(&captured) {
            Ok(fp) => fp,
            Err(e) => {
                let _ = handle
                    .disconnect(russh::Disconnect::ByApplication, "", "en")
                    .await;
                disconnect_jump_handles(&jump_handles).await;
                return Err(e);
            }
        };
        let persistence_scope = build_persistence_scope(&trust_scope, &host, &fingerprint);
        let bastion_single_pty = host.bastion_single_pty;
        let bastion_tap: bastion_exec::BastionTap = Arc::new(Mutex::new(None));
        let bastion_tap_reader = bastion_tap.clone();
        let active_file_transport = Arc::new(Mutex::new(
            crate::sftp::FileTransportState::for_configured(&file_transfer_mode),
        ));
        let codec = Arc::new(Mutex::new(crate::session_diagnostics::SessionCodec::new(
            &host.encoding,
        )));
        let codec_reader = codec.clone();
        let jump_handles_monitor = jump_handles.clone();
        let default_log_dir = app
            .path()
            .app_data_dir()
            .unwrap_or_else(|_| std::env::temp_dir().join("conch"));
        let session_file_logger = crate::session_diagnostics::SessionFileLogger::open(
            &host.session_log_mode,
            &host.session_log_dir,
            host.session_log_auto_filename,
            &host.alias,
            sid,
            &default_log_dir,
        )
        .ok()
        .flatten();
        if let (Some(d), Some(logger)) = (diag.as_deref(), session_file_logger.as_ref()) {
            d.record(
                sid,
                "info",
                "session_log",
                format!("Streaming session log to {}", logger.path().display()),
                None,
            );
        }

        let ssh_session = SshSession {
            identity: identity.clone(),
            flow: flow.clone(),
            host_id,
            login_username: host.username.clone(),
            login_host: host.host.clone(),
            login_port: host.port,
            persistence_scope,
            sftp_user: None,
            file_transfer_mode,
            active_file_transport,
            trust_scope,
            persistent: resolved_persistent.clone(),
            target_label: format!(
                "{} ({}@{}:{})",
                host.alias, host.username, host.host, host.port
            ),
            handle: Arc::new(handle),
            remote_forwards,
            mosh: None,
            writer: Some(writer.clone()),
            bastion_single_pty,
            follow_interactive_shell: Arc::new(AtomicBool::new(bastion_single_pty)),
            follow_shell_manual_override: Arc::new(AtomicBool::new(false)),
            shell_prompt_user: Arc::new(Mutex::new(None)),
            bastion_lock: Arc::new(tokio::sync::Mutex::new(())),
            bastion_tap,
            codec,
            jump_handles,
            local_cmd_pre_disconnect: host.local_cmd_pre_disconnect.clone(),
        };
        if let Err(boxed) = self.insert_ssh_session_if_absent(sid.to_string(), ssh_session) {
            let (dup, err) = *boxed;
            let _ = dup.close().await;
            return Err(err);
        }
        if let Some(d) = diag.as_deref() {
            d.record(sid, "info", "channel", "Interactive SSH PTY shell ready", None);
            d.finish(sid, "connected", Some("SSH session established".into()));
        }
        post_connect_setup(app, sid, host_id, &host);
        if !host.local_cmd_post_connect.trim().is_empty() {
            let cmd_post = host.local_cmd_post_connect.clone();
            let sid_post = sid.to_string();
            let app_post = app.clone();
            tauri::async_runtime::spawn(async move {
                let d = app_post.try_state::<crate::session_diagnostics::SessionDiagnostics>();
                let _ = crate::session_diagnostics::run_local_hook(
                    &cmd_post,
                    "post_connect",
                    &sid_post,
                    d.as_deref(),
                )
                .await;
            });
        }

        spawn_ssh_shell_reader(SshShellReaderCtx {
            app: app.clone(),
            sid: sid.to_string(),
            reader,
            writer,
            identity,
            flow,
            codec: codec_reader,
            bastion_tap: bastion_tap_reader,
            session_file_logger,
            jump_handles_monitor,
            expect_rules_raw: host.expect_rules.clone(),
        });

        Ok(crate::commands::OpenStatus::Ok {
            persistent: resolved_persistent,
            transport: "ssh",
            single_pty: bastion_single_pty,
        })
    }
}
