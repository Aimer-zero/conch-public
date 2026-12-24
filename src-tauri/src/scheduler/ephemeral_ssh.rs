//! On-demand short-lived read-only SSH connections for unattended scheduled inspections.
//!
//! Strict fail-closed security invariants:
//! - Never auto-trusts unknown host keys (`known.is_none()` fails immediately).
//! - Rejects `KeyboardInteractive` hops (2FA/OTP cannot run unattended).
//! - Enforces strict `KeyPolicy::Check` on every hop in multi-hop jump chains.
//! - Caps connect/auth timeouts (`<= 12s` / `<= 15s`) and disables keepalive.
//! - Unconditionally disconnects all hop handles in reverse order on success, error, or timeout.

use crate::{
    commands::{self, HostTestHop},
    ssh::{AuthCred, ConnectOpts, SshHandler},
    store::Store,
};
use std::{future::Future, sync::Arc, time::Duration};
use tokio_util::sync::CancellationToken;

pub(crate) const MAX_CONNECT_TIMEOUT_SECS: u64 = 12;
pub(crate) const MAX_AUTH_TIMEOUT_SECS: u64 = 15;

/// Fail-closed pre-flight validation for every hop in an unattended jump chain.
pub(crate) fn validate_unattended_chain(chain: &[HostTestHop]) -> Result<(), String> {
    if chain.is_empty() {
        return Err("目标主机链路为空。".into());
    }
    for hop in chain {
        if hop.known.is_none() {
            return Err(format!(
                "主机「{}」：主机指纹未信任，请先手动连接确认",
                hop.host.alias
            ));
        }
        if matches!(hop.cred, AuthCred::KeyboardInteractive) {
            return Err(format!(
                "主机「{}」：交互式认证主机不支持后台按需连接",
                hop.host.alias
            ));
        }
    }
    Ok(())
}

/// Cap timeouts and disable keepalive for short-lived background inspection sockets.
pub(crate) fn harden_connect_opts(opts: ConnectOpts) -> ConnectOpts {
    ConnectOpts {
        keepalive_interval: None,
        keepalive_max: opts.keepalive_max.max(1),
        connect_timeout: opts
            .connect_timeout
            .clamp(Duration::from_secs(1), Duration::from_secs(MAX_CONNECT_TIMEOUT_SECS)),
        auth_timeout: opts
            .auth_timeout
            .clamp(Duration::from_secs(1), Duration::from_secs(MAX_AUTH_TIMEOUT_SECS)),
        // Unattended inspections never expose the user's local SSH agent or X11 display.
        forward_agent: false,
        forward_x11: crate::x11::X11ForwardMode::Off,
        proxy: opts.proxy,
        legacy_crypto: opts.legacy_crypto,
        fido_notifier: None,
        auth_responder: None,
    }
}

pub(crate) struct UnattendedHopSnapshot {
    pub host: crate::store::Host,
    pub known: Option<String>,
    pub reusable_cred: Option<crate::store::CredentialRecord>,
}

/// Snapshot jump chain + `known_hosts` fingerprints + optional reusable credentials
/// inside a short `Store` lock without touching the OS Keychain.
pub(crate) fn resolve_unattended_chain_snapshots(
    store: &Store,
    host_id: i64,
) -> Result<Vec<UnattendedHopSnapshot>, String> {
    let raw_snapshots = commands::resolve_host_test_chain_snapshots(store, host_id)?;
    if raw_snapshots.is_empty() {
        return Err("目标主机链路为空。".into());
    }
    let mut snapshots = Vec::with_capacity(raw_snapshots.len());
    for (mut host, known) in raw_snapshots {
        if known.is_none() {
            return Err(format!(
                "主机「{}」：主机指纹未信任，请先手动连接确认",
                host.alias
            ));
        }
        if host.auth_type == "keyboard-interactive" {
            return Err(format!(
                "主机「{}」：交互式认证主机不支持后台按需连接",
                host.alias
            ));
        }
        let cid = host.credential_id.trim();
        let reusable_cred = if cid.is_empty() {
            None
        } else {
            store.credential_get(cid)?
        };
        if let Some(ref rec) = reusable_cred {
            if host.username.trim().is_empty() && !rec.username.trim().is_empty() {
                host.username = rec.username.trim().to_string();
            }
        }
        snapshots.push(UnattendedHopSnapshot {
            host,
            known,
            reusable_cred,
        });
    }
    Ok(snapshots)
}

/// Hydrate Keychain credentials for a pre-snapshotted unattended jump chain off the Tokio worker.
pub(crate) async fn hydrate_unattended_chain(
    snapshots: Vec<UnattendedHopSnapshot>,
) -> Result<Vec<HostTestHop>, String> {
    let chain = tokio::task::spawn_blocking(move || {
        let mut chain = Vec::with_capacity(snapshots.len());
        for snap in snapshots {
            let cred =
                commands::cred_for_host_with_record(&snap.host, snap.reusable_cred.as_ref())?;
            let opts = commands::authenticated_connect_opts(&snap.host)?;
            chain.push(HostTestHop {
                host: snap.host,
                known: snap.known,
                cred,
                opts,
            });
        }
        Ok::<Vec<HostTestHop>, String>(chain)
    })
    .await
    .map_err(|e| e.to_string())??;
    validate_unattended_chain(&chain)?;
    Ok(chain)
}

/// Open an ephemeral multi-hop SSH connection, run `work` under `work_deadline`, and
/// unconditionally disconnect every hop handle in reverse order before returning.
pub(crate) async fn with_ephemeral_ssh<T, F, Fut>(
    chain: Vec<HostTestHop>,
    work_deadline: Duration,
    work: F,
) -> Result<T, String>
where
    F: FnOnce(Arc<russh::client::Handle<SshHandler>>, CancellationToken) -> Fut,
    Fut: Future<Output = Result<T, String>>,
{
    let handles = crate::ssh_tunnel::dial_unattended_chain(chain).await?;
    let Some(target) = handles.target() else {
        handles.disconnect_all().await;
        return Err("目标主机链路为空。".into());
    };

    let cancel = CancellationToken::new();
    let result = match tokio::time::timeout(work_deadline, work(target, cancel.clone())).await {
        Ok(res) => res,
        Err(_) => {
            cancel.cancel();
            Err(format!("按需 SSH 巡检超时（>{}s）", work_deadline.as_secs()))
        }
    };

    handles.disconnect_all().await;
    result
}
