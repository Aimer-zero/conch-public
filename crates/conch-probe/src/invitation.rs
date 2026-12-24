use crate::{validate_relay_url, ProbeConfig};
use conch_assist_proto::{normalize_pairing_code, ApproveMode, Invitation};

pub fn config(invite: &Invitation, now_ms: u64) -> Result<ProbeConfig, String> {
    let ttl = invite.validate(now_ms)?;
    validate_relay_url(&invite.relay, invite.allow_insecure_ws)?;
    Ok(ProbeConfig {
        code: normalize_pairing_code(&invite.code)?,
        relay_url: invite.relay.clone(),
        ttl,
        trust_keys: vec![invite.trust_key.clone()],
        approve_mode: ApproveMode::Every,
        allow_insecure_ws: invite.allow_insecure_ws,
        allow_log_dirs: invite.log_dirs.iter().map(Into::into).collect(),
        db_env_vars: invite.db_env.clone(),
        ssh_targets: invite.ssh_targets.clone(),
        enable_docker: invite.docker,
        enable_kube: invite.kube,
        label: invite.label.clone(),
        role: invite.role.clone(),
        ..Default::default()
    })
}
