//! Test an unsaved SSH form without creating hosts, terminal sessions, or vault entries.
use super::hosts::{
    authenticated_connect_opts, connect_opts_with_proxy_password, cred_for_host_with_record,
    load_host_credential_record, resolve_host_test_chain_snapshots, run_host_test, HostTestHop,
    TestResult,
};
use super::StoreState;
use crate::{
    ssh,
    store::{CredentialRecord, Host, HostInput, Store},
};
use std::sync::{
    atomic::{AtomicU64, Ordering},
    Arc,
};
use tauri::Emitter;

static NEXT_TEST: AtomicU64 = AtomicU64::new(1);

fn draft_host(
    input: &HostInput,
) -> Result<(Host, Option<ssh::AuthCred>, ssh::ConnectOpts), String> {
    crate::preferences::validate_host(input)?;
    let has_reusable_cred = !input.credential_id.trim().is_empty();
    let inline_cred = if has_reusable_cred {
        None
    } else {
        Some(match input.auth_type.as_str() {
            "password" => ssh::AuthCred::Password(
                input
                    .password
                    .clone()
                    .filter(|p| !p.is_empty())
                    .ok_or("请输入密码")?,
            ),
            "key" => ssh::AuthCred::Key {
                path: input
                    .key_path
                    .clone()
                    .filter(|p| !p.trim().is_empty())
                    .ok_or("请选择私钥文件")?,
                passphrase: input.passphrase.clone().filter(|p| !p.is_empty()),
                cert_path: input
                    .certificate_path
                    .clone()
                    .filter(|p| !p.trim().is_empty()),
            },
            "keyboard-interactive" => ssh::AuthCred::KeyboardInteractive,
            _ => ssh::AuthCred::Agent,
        })
    };
    let host = Host {
        id: 0,
        alias: input.alias.clone(),
        host: input.host.clone(),
        port: input.port,
        username: input.username.clone(),
        auth_type: input.auth_type.clone(),
        group_name: String::new(),
        key_path: input.key_path.clone(),
        sort_order: 0,
        jump_host_id: input.jump_host_id,
        keepalive_enabled: input.keepalive_enabled,
        keepalive_interval_secs: input.keepalive_interval_secs,
        keepalive_max: input.keepalive_max,
        connect_timeout_secs: input.connect_timeout_secs,
        auth_timeout_secs: input.auth_timeout_secs,
        env: String::new(),
        forward_agent: input.forward_agent,
        proxy_type: crate::store::normalize_proxy_type(&input.proxy_type)?.into(),
        proxy_host: input.proxy_host.trim().into(),
        proxy_port: input.proxy_port,
        proxy_command: input.proxy_command.clone(),
        proxy_username: input.proxy_username.clone(),
        auto_record: false,
        legacy_crypto: input.legacy_crypto,
        mosh_mode: "off".into(),
        bastion_single_pty: input.bastion_single_pty,
        certificate_path: input.certificate_path.clone(),
        forward_x11: input.forward_x11.clone(),
        file_transfer_mode: input.file_transfer_mode.clone(),
        encoding: crate::store::normalize_encoding(&input.encoding),
        backspace_sequence: crate::store::normalize_backspace_sequence(&input.backspace_sequence),
        disable_monitoring: input.disable_monitoring,
        local_cmd_pre_connect: input.local_cmd_pre_connect.clone(),
        local_cmd_post_connect: input.local_cmd_post_connect.clone(),
        local_cmd_pre_disconnect: input.local_cmd_pre_disconnect.clone(),
        session_log_mode: crate::store::normalize_session_log_mode(&input.session_log_mode),
        session_log_dir: input.session_log_dir.clone(),
        session_log_auto_filename: input.session_log_auto_filename,
        jump_host_ids: input.jump_host_ids.clone(),
        credential_id: input.credential_id.clone(),
        protocol: crate::store::normalize_host_protocol(&input.protocol),
        telnet_line_ending: crate::store::normalize_telnet_line_ending(&input.telnet_line_ending),
        serial_config: input.serial_config.clone(),
        rdp_options: input.rdp_options.clone(),
        vnc_options: input.vnc_options.clone(),
        expect_rules: input.expect_rules.clone(),
    };
    let opts = connect_opts_with_proxy_password(&host, input.proxy_password.clone())?;
    Ok((host, inline_cred, opts))
}

type DraftHopSnapshot = (Host, Option<String>, Option<CredentialRecord>);

fn draft_chain(
    store: &Store,
    host: Host,
    expected_fingerprint: Option<String>,
) -> Result<Vec<DraftHopSnapshot>, String> {
    let explicit_jumps = crate::store::parse_jump_host_ids(&host.jump_host_ids);
    let mut raw_snapshots: Vec<(Host, Option<String>)> = if !explicit_jumps.is_empty() {
        if explicit_jumps.len() >= 8 {
            return Err("跳板链超过最大 8 层限制".into());
        }
        let mut hops = Vec::with_capacity(explicit_jumps.len());
        let mut prev_scope: Option<String> = None;
        for jid in explicit_jumps {
            let hop = store.host_by_id(jid)?;
            let scope = prev_scope
                .as_ref()
                .map(|s| format!("via:{s}/{}:{}", hop.host, hop.port))
                .unwrap_or_else(|| hop.host.clone());
            let known = store.known_host_get(&scope, hop.port)?;
            prev_scope = Some(format!("{}@{scope}", hop.id));
            hops.push((hop, known));
        }
        hops
    } else {
        host.jump_host_id
            .map(|id| resolve_host_test_chain_snapshots(store, id))
            .transpose()?
            .unwrap_or_default()
    };
    if raw_snapshots.len() >= 8 {
        return Err("跳板链超过最大 8 层限制".into());
    }
    let mut previous_scope: Option<String> = None;
    for (hop, _) in &raw_snapshots {
        let scope = previous_scope
            .map(|s| format!("via:{s}/{}:{}", hop.host, hop.port))
            .unwrap_or_else(|| hop.host.clone());
        previous_scope = Some(format!("{}@{scope}", hop.id));
    }
    let scope = previous_scope
        .map(|s| format!("via:{s}/{}:{}", host.host, host.port))
        .unwrap_or_else(|| host.host.clone());
    // A one-test confirmation never overrides existing trust, revoked keys, or CA checks.
    let known = store
        .known_host_get(&scope, host.port)?
        .or(expected_fingerprint);
    raw_snapshots.push((host, known));
    let mut snapshots = Vec::with_capacity(raw_snapshots.len());
    for (hop, hop_known) in raw_snapshots {
        let reusable = load_host_credential_record(store, &hop)?;
        snapshots.push((hop, hop_known, reusable));
    }
    Ok(snapshots)
}

#[tauri::command]
pub async fn host_test_draft(
    app: tauri::AppHandle,
    state: StoreState<'_>,
    input: HostInput,
    expected_fingerprint: Option<String>,
) -> Result<TestResult, String> {
    let (host, inline_cred, opts) = draft_host(&input)?;
    let (snapshots, trust) = {
        let store = state.lock().map_err(|e| e.to_string())?;
        let snapshots = draft_chain(&store, host, expected_fingerprint)?;
        (
            snapshots,
            Arc::new(crate::ssh_pki::HostTrustStore::load_system_and_store(
                &store,
            )),
        )
    };
    let mut chain = tokio::task::spawn_blocking(move || {
        let last = snapshots.len() - 1;
        let mut draft = Some((inline_cred, opts));
        snapshots
            .into_iter()
            .enumerate()
            .map(|(i, (host, known, reusable))| {
                let (cred, opts) = if i == last {
                    let (maybe_inline, draft_opts) = draft.take().expect("one draft target");
                    let resolved_cred = match maybe_inline {
                        Some(c) => c,
                        None => cred_for_host_with_record(&host, reusable.as_ref())?,
                    };
                    (resolved_cred, draft_opts)
                } else {
                    (
                        cred_for_host_with_record(&host, reusable.as_ref())?,
                        authenticated_connect_opts(&host)?,
                    )
                };
                Ok(HostTestHop {
                    host,
                    known,
                    cred,
                    opts,
                })
            })
            .collect::<Result<Vec<_>, String>>()
    })
    .await
    .map_err(|e| e.to_string())??;
    let sid = format!("host-test-{}", NEXT_TEST.fetch_add(1, Ordering::Relaxed));
    for hop in &mut chain {
        // Connectivity/authentication only: do not expose forwarded agents or local X11.
        hop.opts.forward_agent = false;
        hop.opts.forward_x11 = crate::x11::X11ForwardMode::Off;
        hop.opts.auth_responder = Some(
            crate::auth::Context {
                app: app.clone(),
                sid: sid.clone(),
                label: format!("{}@{}:{}", hop.host.username, hop.host.host, hop.host.port),
            }
            .responder(),
        );
        let fido_app = app.clone();
        let fido_sid = sid.clone();
        hop.opts.fido_notifier = Some(Arc::new(move |mut event| {
            event.sid = fido_sid.clone();
            let _ = fido_app.emit("ssh-fido-touch", event);
        }));
    }
    run_host_test(chain, trust).await
}
