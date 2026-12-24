//! Deterministic vault snapshot validation and conflict-aware SQLite merge engine.

use super::{
    list_runbooks_raw, PendingCredentialWrite, VaultConflict, VaultHost, VaultHostRef,
    VaultSnapshot, VaultSyncSummary, SNAPSHOT_SCHEMA_VERSION, SYNC_SETTING_KEYS,
};
use crate::{
    mcp_client::McpClientServerInput,
    store::{Host, OpsPlaybookInput, ScheduledJobInput, SshHostCaInput, SshTunnelConfigInput, Store},
};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet};

const MAX_SETTING_BYTES: usize = 256 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MergeStrategy {
    PreferRemote,
    PreferLocal,
    Preview,
}

impl MergeStrategy {
    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim() {
            "merge" | "merge_prefer_remote" => Ok(Self::PreferRemote),
            "merge_prefer_local" => Ok(Self::PreferLocal),
            "preview" => Ok(Self::Preview),
            other => Err(format!(
                "无效的合并策略「{other}」（仅支持 merge_prefer_remote / merge_prefer_local / preview）。"
            )),
        }
    }

    fn resolution_label(self) -> &'static str {
        match self {
            Self::PreferRemote => "remote",
            Self::PreferLocal => "local",
            Self::Preview => "preview",
        }
    }

    fn prefer_remote(self) -> bool {
        !matches!(self, Self::PreferLocal)
    }
}

pub(crate) fn validate_sync_setting(key: &str, value: &str) -> Result<(), String> {
    if !SYNC_SETTING_KEYS.contains(&key) {
        return Err(format!("保险库包含未允许的设置键「{key}」。"));
    }
    if value.len() > MAX_SETTING_BYTES {
        return Err(format!("设置项「{key}」超出大小限制。"));
    }
    match key {
        "agent.mode" | "agent.restore" | "agent.rules" | "agent.routing.v1" => {
            crate::preferences::validate_setting(key, value)?;
        }
        "terminal.snippets" => {
            let items: Vec<crate::snippets::Snippet> =
                serde_json::from_str(value).map_err(|e| format!("常用命令片段格式无效：{e}"))?;
            crate::snippets::validate(&items)?;
        }
        "agent.policy.v1" => {
            let _: crate::agent_policy::Policies =
                serde_json::from_str(value).map_err(|e| format!("权限策略格式无效：{e}"))?;
        }
        "kube.cluster_envs.v1" => {
            let map: BTreeMap<String, String> =
                serde_json::from_str(value).map_err(|e| format!("集群环境标签格式无效：{e}"))?;
            for env in map.values() {
                crate::store::normalize_env_tag(env)?;
            }
        }
        "mcp.local.config.v1" => {
            let _: crate::mcp::McpConfig =
                serde_json::from_str(value).map_err(|e| format!("本地 MCP 配置格式无效：{e}"))?;
        }
        "terminal.appearance.v1" => {
            let v: Value =
                serde_json::from_str(value).map_err(|e| format!("终端外观配置格式无效：{e}"))?;
            if !v.is_object() {
                return Err("终端外观配置必须是 JSON 对象。".into());
            }
        }
        "recording.redact" | "recording.autoProd" => {
            if !matches!(value, "true" | "false") {
                return Err(format!("录制设置「{key}」必须为 true 或 false。"));
            }
        }
        "ops_playbooks" => {
            let _: Value = serde_json::from_str(value)
                .map_err(|e| format!("ops_playbooks 设置格式无效：{e}"))?;
        }
        _ => {}
    }
    Ok(())
}

fn host_differs(local: &Host, remote: &VaultHost) -> bool {
    local.alias != remote.alias
        || local.host != remote.host
        || local.port != remote.port
        || local.username != remote.username
        || local.auth_type != remote.auth_type
        || local.group_name != remote.group_name
        || local.key_path != remote.key_path
        || local.keepalive_enabled != remote.keepalive_enabled
        || local.keepalive_interval_secs != remote.keepalive_interval_secs
        || local.keepalive_max != remote.keepalive_max
        || local.connect_timeout_secs != remote.connect_timeout_secs
        || local.auth_timeout_secs != remote.auth_timeout_secs
        || local.env != remote.env
        || local.forward_agent != remote.forward_agent
        || local.proxy_type != remote.proxy_type
        || local.proxy_host != remote.proxy_host
        || local.proxy_port != remote.proxy_port
        || local.proxy_command != remote.proxy_command
        || local.proxy_username != remote.proxy_username
        || local.auto_record != remote.auto_record
        || local.legacy_crypto != remote.legacy_crypto
        || crate::mosh::normalize_mosh_mode(&local.mosh_mode)
            != crate::mosh::normalize_mosh_mode(&remote.mosh_mode)
        || local.bastion_single_pty != remote.bastion_single_pty
        || local.certificate_path != remote.certificate_path
        || crate::x11::normalize_x11_mode(&local.forward_x11)
            != crate::x11::normalize_x11_mode(&remote.forward_x11)
        || crate::store::normalize_file_transfer_mode(&local.file_transfer_mode)
            != crate::store::normalize_file_transfer_mode(&remote.file_transfer_mode)
        || crate::store::normalize_encoding(&local.encoding)
            != crate::store::normalize_encoding(&remote.encoding)
        || crate::store::normalize_backspace_sequence(&local.backspace_sequence)
            != crate::store::normalize_backspace_sequence(&remote.backspace_sequence)
        || local.disable_monitoring != remote.disable_monitoring
        || local.local_cmd_pre_connect != remote.local_cmd_pre_connect
        || local.local_cmd_post_connect != remote.local_cmd_post_connect
        || local.local_cmd_pre_disconnect != remote.local_cmd_pre_disconnect
        || crate::store::normalize_session_log_mode(&local.session_log_mode)
            != crate::store::normalize_session_log_mode(&remote.session_log_mode)
        || local.session_log_dir != remote.session_log_dir
        || local.session_log_auto_filename != remote.session_log_auto_filename
        || local.credential_id != remote.credential_id
        || crate::store::normalize_host_protocol(&local.protocol)
            != crate::store::normalize_host_protocol(&remote.protocol)
        || crate::store::normalize_telnet_line_ending(&local.telnet_line_ending)
            != crate::store::normalize_telnet_line_ending(&remote.telnet_line_ending)
        || local.serial_config != remote.serial_config
        || local.rdp_options != remote.rdp_options
        || local.vnc_options != remote.vnc_options
        || local.expect_rules != remote.expect_rules
}

fn host_summary(alias: &str, host: &str, port: u16, username: &str, env: &str) -> String {
    if env.is_empty() {
        format!("{alias} ({username}@{host}:{port})")
    } else {
        format!("{alias} ({username}@{host}:{port}, env={env})")
    }
}

fn resolve_host_id(
    hosts: &[Host],
    host_ref: Option<&VaultHostRef>,
    host_alias: Option<&str>,
) -> Option<i64> {
    if let Some(r) = host_ref {
        if let Some(found) = hosts.iter().find(|h| {
            h.alias == r.alias
                && h.host == r.host
                && h.port == r.port
                && h.username == r.username
        }) {
            return Some(found.id);
        }
    }
    let alias = host_alias
        .or_else(|| host_ref.map(|r| r.alias.as_str()))
        .map(str::trim)
        .filter(|s| !s.is_empty())?;
    hosts.iter().find(|h| h.alias == alias).map(|h| h.id)
}

fn summarize_setting(v: &str) -> String {
    let clean = v.replace(['\r', '\n'], " ");
    let mut out: String = clean.chars().take(60).collect();
    if clean.chars().count() > 60 {
        out.push('…');
    }
    out
}

fn validate_snapshot(snapshot: &VaultSnapshot) -> Result<(), String> {
    if snapshot.schema_version != SNAPSHOT_SCHEMA_VERSION {
        return Err(format!(
            "不支持的保险库快照版本 {}，当前仅支持版本 {SNAPSHOT_SCHEMA_VERSION}。",
            snapshot.schema_version
        ));
    }
    if snapshot.hosts.len() > 2000 {
        return Err("保险库主机数量超过 2000 上限。".into());
    }
    for h in &snapshot.hosts {
        crate::preferences::validate_host(&h.to_host_input(None, None))?;
    }
    for rb in &snapshot.structured_runbooks {
        crate::runbooks::validate_runbook_dag(rb)?;
    }
    for (k, v) in &snapshot.settings {
        validate_sync_setting(k, v)?;
    }
    Ok(())
}

/// Pass 1 inserts/updates base host rows; pass 2 links jump chains by ref/alias.
fn merge_hosts(
    store: &Store,
    snapshot: &VaultSnapshot,
    strategy: MergeStrategy,
    summary: &mut VaultSyncSummary,
) -> Result<Vec<Host>, String> {
    let prefer_remote = strategy.prefer_remote();
    let mut local_hosts = store.host_list()?;
    let mut host_entries: Vec<(i64, bool, bool)> = Vec::with_capacity(snapshot.hosts.len());

    for rh in &snapshot.hosts {
        let matched_idx = local_hosts
            .iter()
            .position(|lh| {
                lh.alias == rh.alias
                    && lh.host == rh.host
                    && lh.port == rh.port
                    && lh.username == rh.username
            })
            .or_else(|| local_hosts.iter().position(|lh| lh.alias == rh.alias));

        if let Some(idx) = matched_idx {
            let existing = local_hosts[idx].clone();
            let existing_jump_alias = existing
                .jump_host_id
                .and_then(|jid| local_hosts.iter().find(|h| h.id == jid))
                .map(|j| j.alias.as_str());
            let remote_jump_alias = rh
                .jump_host_alias
                .as_deref()
                .or_else(|| rh.jump_host_ref.as_ref().map(|r| r.alias.as_str()));
            let jump_differs = existing_jump_alias != remote_jump_alias;

            if host_differs(&existing, rh) || jump_differs {
                summary.conflicts.push(VaultConflict {
                    kind: "host".into(),
                    name: rh.alias.clone(),
                    local_summary: host_summary(
                        &existing.alias,
                        &existing.host,
                        existing.port,
                        &existing.username,
                        &existing.env,
                    ),
                    remote_summary: host_summary(
                        &rh.alias,
                        &rh.host,
                        rh.port,
                        &rh.username,
                        &rh.env,
                    ),
                    resolution: strategy.resolution_label().into(),
                });
                if prefer_remote {
                    let saved = store.host_save(rh.to_host_input(Some(existing.id), None))?;
                    local_hosts[idx] = saved.clone();
                    summary.hosts_updated += 1;
                    host_entries.push((saved.id, false, true));
                } else {
                    host_entries.push((existing.id, false, false));
                }
            } else {
                host_entries.push((existing.id, false, false));
            }
        } else {
            let saved = store.host_save(rh.to_host_input(None, None))?;
            let id = saved.id;
            local_hosts.push(saved);
            summary.hosts_added += 1;
            host_entries.push((id, true, true));
        }
    }

    for (idx, rh) in snapshot.hosts.iter().enumerate() {
        let (host_id, is_new, should_apply) = host_entries[idx];
        if !is_new && !should_apply {
            continue;
        }
        let target_jump = if rh.jump_host_ref.is_some() || rh.jump_host_alias.is_some() {
            resolve_host_id(
                &local_hosts,
                rh.jump_host_ref.as_ref(),
                rh.jump_host_alias.as_deref(),
            )
        } else {
            None
        };
        let target_jump_chain: Vec<i64> = rh
            .jump_host_refs
            .iter()
            .filter_map(|r| resolve_host_id(&local_hosts, Some(r), None))
            .filter(|&jid| jid != host_id)
            .collect();
        let jump_ids_str = crate::store::format_jump_host_ids(&target_jump_chain);
        if target_jump.is_some() || !jump_ids_str.is_empty() {
            let saved = store.host_save(rh.to_host_input_with_jumps(
                Some(host_id),
                target_jump,
                jump_ids_str,
            ))?;
            if let Some(slot) = local_hosts.iter_mut().find(|h| h.id == host_id) {
                *slot = saved;
            }
        }
    }

    Ok(local_hosts)
}

fn merge_tunnels(
    store: &Store,
    snapshot: &VaultSnapshot,
    local_hosts: &[Host],
    strategy: MergeStrategy,
    summary: &mut VaultSyncSummary,
) -> Result<(), String> {
    let prefer_remote = strategy.prefer_remote();
    let mut local_tunnels = store.ssh_tunnel_configs_list(None)?;
    for rt in &snapshot.ssh_tunnels {
        let Some(host_id) =
            resolve_host_id(local_hosts, rt.host_ref.as_ref(), Some(&rt.host_alias))
        else {
            continue;
        };
        let existing = local_tunnels
            .iter()
            .find(|lt| lt.host_id == host_id && lt.label == rt.label)
            .cloned();
        if let Some(lt) = existing {
            let differs = lt.mode != rt.mode
                || lt.local_port != rt.local_port
                || lt.remote_host != rt.remote_host
                || lt.remote_port != rt.remote_port
                || lt.auto_start != rt.auto_start;
            if differs {
                summary.conflicts.push(VaultConflict {
                    kind: "ssh_tunnel".into(),
                    name: format!("{} / {}", rt.host_alias, rt.label),
                    local_summary: format!(
                        "{}:{} -> {}:{}",
                        lt.mode, lt.local_port, lt.remote_host, lt.remote_port
                    ),
                    remote_summary: format!(
                        "{}:{} -> {}:{}",
                        rt.mode, rt.local_port, rt.remote_host, rt.remote_port
                    ),
                    resolution: strategy.resolution_label().into(),
                });
                if prefer_remote {
                    let saved = store.ssh_tunnel_config_save(&SshTunnelConfigInput {
                        id: Some(lt.id.clone()),
                        host_id,
                        label: rt.label.clone(),
                        mode: rt.mode.clone(),
                        local_port: rt.local_port,
                        remote_host: rt.remote_host.clone(),
                        remote_port: rt.remote_port,
                        auto_start: rt.auto_start,
                    })?;
                    if let Some(slot) = local_tunnels.iter_mut().find(|t| t.id == lt.id) {
                        *slot = saved;
                    }
                    summary.tunnels_merged += 1;
                }
            }
        } else {
            let saved = store.ssh_tunnel_config_save(&SshTunnelConfigInput {
                id: None,
                host_id,
                label: rt.label.clone(),
                mode: rt.mode.clone(),
                local_port: rt.local_port,
                remote_host: rt.remote_host.clone(),
                remote_port: rt.remote_port,
                auto_start: rt.auto_start,
            })?;
            local_tunnels.push(saved);
            summary.tunnels_merged += 1;
        }
    }
    Ok(())
}

fn merge_runbooks(
    store: &Store,
    snapshot: &VaultSnapshot,
    strategy: MergeStrategy,
    summary: &mut VaultSyncSummary,
) -> Result<(), String> {
    let prefer_remote = strategy.prefer_remote();
    let local_runbooks = list_runbooks_raw(store)?;
    for rb in &snapshot.structured_runbooks {
        let existing = local_runbooks
            .iter()
            .find(|l| (!rb.id.is_empty() && l.id == rb.id) || l.name == rb.name);
        if let Some(local) = existing {
            let local_val = serde_json::json!([
                &local.name,
                &local.description,
                &local.category,
                &local.inputs,
                &local.steps
            ]);
            let remote_val = serde_json::json!([
                &rb.name,
                &rb.description,
                &rb.category,
                &rb.inputs,
                &rb.steps
            ]);
            if local_val != remote_val {
                summary.conflicts.push(VaultConflict {
                    kind: "runbook".into(),
                    name: rb.name.clone(),
                    local_summary: format!("{} ({} steps)", local.category, local.steps.len()),
                    remote_summary: format!("{} ({} steps)", rb.category, rb.steps.len()),
                    resolution: strategy.resolution_label().into(),
                });
                if prefer_remote {
                    let mut to_save = rb.clone();
                    to_save.id = local.id.clone();
                    crate::runbooks::store_save_runbook(store, to_save)?;
                    summary.runbooks_merged += 1;
                }
            }
        } else {
            crate::runbooks::store_save_runbook(store, rb.clone())?;
            summary.runbooks_merged += 1;
        }
    }
    Ok(())
}

fn merge_scheduled_jobs(
    store: &Store,
    snapshot: &VaultSnapshot,
    local_hosts: &[Host],
    strategy: MergeStrategy,
    summary: &mut VaultSyncSummary,
) -> Result<(), String> {
    let prefer_remote = strategy.prefer_remote();
    let local_jobs = store.scheduled_jobs_list()?;
    let now_i64 = crate::scheduler::now_unix_secs();

    for job in &snapshot.scheduled_jobs {
        let mut target_ids = Vec::new();
        let target_kind = job.target_kind.trim().to_string();
        let had_aliases = job.target_aliases.iter().any(|a| !a.trim().is_empty());
        match target_kind.as_str() {
            "ssh_hosts" => {
                let mut seen = HashSet::new();
                for alias in &job.target_aliases {
                    let clean = alias.trim();
                    if clean.is_empty() {
                        continue;
                    }
                    if let Some(hid) = resolve_host_id(local_hosts, None, Some(clean)) {
                        let s = hid.to_string();
                        if seen.insert(s.clone()) {
                            target_ids.push(s);
                        }
                    }
                }
            }
            "kube_contexts" => {
                for ctx in &job.target_aliases {
                    let clean = ctx.trim();
                    if !clean.is_empty() {
                        target_ids.push(clean.to_string());
                    }
                }
            }
            _ => {}
        }
        let effective_enabled =
            !(target_kind == "ssh_hosts" && had_aliases && target_ids.is_empty()) && job.enabled;
        let existing = local_jobs.iter().find(|j| j.name == job.name.trim());
        let input = ScheduledJobInput {
            id: existing.map(|j| j.id.clone()),
            name: job.name.trim().to_string(),
            enabled: effective_enabled,
            schedule_kind: job.schedule_kind.trim().to_string(),
            schedule_expr: job.schedule_expr.trim().to_string(),
            catch_up_on_wake: job.catch_up_on_wake,
            expires_at: None,
            target_kind,
            target_ids,
            action_kind: job.action_kind.trim().to_string(),
            action_payload: job.action_payload.clone(),
            notify_policy: job.notify_policy.trim().to_string(),
            ai_summary: job.ai_summary,
            webhook_ids: existing.map(|j| j.webhook_ids.clone()).unwrap_or_default(),
            consecutive_threshold: job.consecutive_threshold.clamp(1, 20),
            cooldown_secs: job.cooldown_secs.clamp(0, 604_800),
            notify_on_recovery: job.notify_on_recovery,
            quiet_hours_start: job.quiet_hours_start.clone(),
            quiet_hours_end: job.quiet_hours_end.clone(),
        };
        crate::scheduler::validate_job_input(&input)?;
        let next_run = if input.enabled {
            Some(crate::scheduler::cron::compute_next_run(
                &input.schedule_kind,
                &input.schedule_expr,
                now_i64,
            )?)
        } else {
            None
        };
        if let Some(local) = existing {
            let differs = local.enabled != input.enabled
                || local.schedule_kind != input.schedule_kind
                || local.schedule_expr != input.schedule_expr
                || local.target_kind != input.target_kind
                || local.target_ids != input.target_ids
                || local.action_kind != input.action_kind
                || local.action_payload != input.action_payload
                || local.notify_policy != input.notify_policy;
            if differs {
                summary.conflicts.push(VaultConflict {
                    kind: "scheduled_job".into(),
                    name: input.name.clone(),
                    local_summary: format!("{} ({})", local.schedule_expr, local.action_kind),
                    remote_summary: format!("{} ({})", input.schedule_expr, input.action_kind),
                    resolution: strategy.resolution_label().into(),
                });
                if prefer_remote {
                    store.scheduled_job_save(&input, next_run)?;
                    summary.jobs_merged += 1;
                }
            }
        } else {
            store.scheduled_job_save(&input, next_run)?;
            summary.jobs_merged += 1;
        }
    }
    Ok(())
}

/// Returns a `name -> id` map of all MCP client servers after merging.
fn merge_mcp_servers(
    store: &Store,
    snapshot: &VaultSnapshot,
    strategy: MergeStrategy,
    summary: &mut VaultSyncSummary,
) -> Result<HashMap<String, String>, String> {
    let prefer_remote = strategy.prefer_remote();
    let mut local_mcp = crate::mcp_client::store_list_servers(store)?;
    for srv in &snapshot.mcp_client_servers {
        let existing = local_mcp
            .iter()
            .find(|l| l.id == srv.id || l.name == srv.name)
            .cloned();
        let input = McpClientServerInput {
            id: existing
                .as_ref()
                .map(|e| e.id.clone())
                .or_else(|| Some(srv.id.clone())),
            name: srv.name.clone(),
            transport: srv.transport.clone(),
            command: srv.command.clone(),
            args: srv.args.clone(),
            env_keys: srv.env_keys.clone(),
            url: srv.url.clone(),
            enabled: srv.enabled,
            readonly_tools: srv.readonly_tools.clone(),
            require_approval: srv.require_approval,
            auth_token: None,
            clear_auth_token: false,
        };
        if let Some(local) = existing {
            let differs = local.transport != srv.transport
                || local.command != srv.command
                || local.args != srv.args
                || local.env_keys != srv.env_keys
                || local.url != srv.url
                || local.enabled != srv.enabled
                || local.readonly_tools != srv.readonly_tools
                || local.require_approval != srv.require_approval;
            if differs {
                summary.conflicts.push(VaultConflict {
                    kind: "mcp_server".into(),
                    name: srv.name.clone(),
                    local_summary: format!(
                        "{} {}",
                        local.transport,
                        if local.transport == "http" { &local.url } else { &local.command }
                    ),
                    remote_summary: format!(
                        "{} {}",
                        srv.transport,
                        if srv.transport == "http" { &srv.url } else { &srv.command }
                    ),
                    resolution: strategy.resolution_label().into(),
                });
                if prefer_remote {
                    let saved = crate::mcp_client::store_save_server(store, &input)?;
                    if let Some(slot) = local_mcp.iter_mut().find(|m| m.id == saved.id) {
                        *slot = saved;
                    }
                    summary.settings_merged += 1;
                }
            }
        } else {
            let saved = crate::mcp_client::store_save_server(store, &input)?;
            local_mcp.push(saved);
            summary.settings_merged += 1;
        }
    }
    Ok(local_mcp
        .into_iter()
        .map(|s| (s.name, s.id))
        .collect())
}

fn merge_ops_playbooks(
    store: &Store,
    snapshot: &VaultSnapshot,
    strategy: MergeStrategy,
    summary: &mut VaultSyncSummary,
) -> Result<(), String> {
    let prefer_remote = strategy.prefer_remote();
    let local_playbooks = store.ops_playbooks_list()?;
    for pb in &snapshot.ops_playbooks {
        let existing = local_playbooks
            .iter()
            .find(|l| l.id == pb.id || l.title == pb.title);
        if let Some(local) = existing {
            let differs = local.category != pb.category
                || local.description != pb.description
                || local.prompt != pb.prompt;
            if differs {
                summary.conflicts.push(VaultConflict {
                    kind: "ops_playbook".into(),
                    name: pb.title.clone(),
                    local_summary: local.category.clone(),
                    remote_summary: pb.category.clone(),
                    resolution: strategy.resolution_label().into(),
                });
                if prefer_remote {
                    store.ops_playbook_save(&OpsPlaybookInput {
                        id: Some(local.id.clone()),
                        title: pb.title.clone(),
                        category: pb.category.clone(),
                        description: pb.description.clone(),
                        prompt: pb.prompt.clone(),
                    })?;
                    summary.settings_merged += 1;
                }
            }
        } else {
            store.ops_playbook_save(&OpsPlaybookInput {
                id: Some(pb.id.clone()),
                title: pb.title.clone(),
                category: pb.category.clone(),
                description: pb.description.clone(),
                prompt: pb.prompt.clone(),
            })?;
            summary.settings_merged += 1;
        }
    }
    Ok(())
}

fn merge_providers(
    store: &Store,
    snapshot: &VaultSnapshot,
    strategy: MergeStrategy,
    summary: &mut VaultSyncSummary,
) -> Result<(), String> {
    if snapshot.providers.is_empty() {
        return Ok(());
    }
    let prefer_remote = strategy.prefer_remote();
    let mut local_profiles = crate::preferences::profiles(store)?;
    let mut changed_profiles = false;

    for rp in &snapshot.providers {
        if let Some(lp) = local_profiles.iter_mut().find(|p| p.name == rp.name) {
            let differs = lp.base_url != rp.base_url
                || lp.model != rp.model
                || lp.protocol != rp.protocol
                || lp.api_version != rp.api_version
                || lp.proxy_url != rp.proxy_url
                || lp.prompt_caching != rp.prompt_caching;
            if differs {
                summary.conflicts.push(VaultConflict {
                    kind: "provider".into(),
                    name: rp.name.clone(),
                    local_summary: format!("{} ({})", lp.model, lp.base_url),
                    remote_summary: format!("{} ({})", rp.model, rp.base_url),
                    resolution: strategy.resolution_label().into(),
                });
                if prefer_remote {
                    *lp = rp.clone();
                    changed_profiles = true;
                    summary.settings_merged += 1;
                }
            }
        } else if local_profiles.len() < 50 {
            local_profiles.push(rp.clone());
            changed_profiles = true;
            summary.settings_merged += 1;
        }
    }

    if changed_profiles {
        store.setting_set(
            "provider.profiles",
            &serde_json::to_string(&local_profiles).map_err(|e| e.to_string())?,
        )?;
        if store.setting_get("provider.default")?.is_none() {
            if let Some(def_name) = snapshot.default_provider.as_deref() {
                if let Some(p) = local_profiles.iter().find(|p| p.name == def_name) {
                    store.setting_set(
                        "provider.default",
                        &serde_json::to_string(p).map_err(|e| e.to_string())?,
                    )?;
                }
            }
        }
    }
    Ok(())
}

fn merge_host_cas(
    store: &Store,
    snapshot: &VaultSnapshot,
    strategy: MergeStrategy,
    summary: &mut VaultSyncSummary,
) -> Result<(), String> {
    if snapshot.ssh_host_cas.is_empty() {
        return Ok(());
    }
    let prefer_remote = strategy.prefer_remote();
    let local_cas = store.host_ca_list()?;
    for rc in &snapshot.ssh_host_cas {
        let existing = local_cas
            .iter()
            .find(|lc| lc.id == rc.id || (lc.fingerprint == rc.fingerprint && lc.patterns == rc.patterns));
        if let Some(lc) = existing {
            let differs = lc.name != rc.name
                || lc.patterns != rc.patterns
                || lc.public_key != rc.public_key
                || lc.revoked != rc.revoked;
            if differs {
                summary.conflicts.push(VaultConflict {
                    kind: "ssh_host_ca".into(),
                    name: if rc.name.is_empty() {
                        rc.patterns.clone()
                    } else {
                        rc.name.clone()
                    },
                    local_summary: format!("{} (revoked={})", lc.patterns, lc.revoked),
                    remote_summary: format!("{} (revoked={})", rc.patterns, rc.revoked),
                    resolution: strategy.resolution_label().into(),
                });
                if prefer_remote {
                    store.host_ca_upsert(&SshHostCaInput {
                        id: Some(lc.id.clone()),
                        name: rc.name.clone(),
                        patterns: rc.patterns.clone(),
                        public_key: rc.public_key.clone(),
                        revoked: rc.revoked,
                    })?;
                    summary.settings_merged += 1;
                }
            }
        } else {
            store.host_ca_upsert(&SshHostCaInput {
                id: Some(rc.id.clone()),
                name: rc.name.clone(),
                patterns: rc.patterns.clone(),
                public_key: rc.public_key.clone(),
                revoked: rc.revoked,
            })?;
            summary.settings_merged += 1;
        }
    }
    Ok(())
}

fn merge_settings(
    store: &Store,
    snapshot: &VaultSnapshot,
    strategy: MergeStrategy,
    summary: &mut VaultSyncSummary,
) -> Result<(), String> {
    let prefer_remote = strategy.prefer_remote();
    for (k, rv) in &snapshot.settings {
        match store.setting_get(k)? {
            Some(lv) if lv == *rv => {}
            Some(lv) => {
                summary.conflicts.push(VaultConflict {
                    kind: "setting".into(),
                    name: k.clone(),
                    local_summary: summarize_setting(&lv),
                    remote_summary: summarize_setting(rv),
                    resolution: strategy.resolution_label().into(),
                });
                if prefer_remote {
                    store.setting_set(k, rv)?;
                    summary.settings_merged += 1;
                }
            }
            None => {
                store.setting_set(k, rv)?;
                summary.settings_merged += 1;
            }
        }
    }
    Ok(())
}

fn collect_pending_credentials(
    snapshot: &VaultSnapshot,
    local_hosts: &[Host],
    mcp_ids_by_name: &HashMap<String, String>,
    prefer_remote: bool,
) -> Result<Vec<PendingCredentialWrite>, String> {
    let mut pending_creds = Vec::new();
    let Some(creds) = &snapshot.credentials else {
        return Ok(pending_creds);
    };
    for hc in &creds.hosts {
        if let Some(hid) = resolve_host_id(local_hosts, Some(&hc.host_ref), None) {
            if let Some(pw) = hc.password.as_deref().filter(|s| !s.is_empty()) {
                pending_creds.push(PendingCredentialWrite {
                    secret_key: format!("host.{hid}.password"),
                    secret_value: pw.to_string(),
                    overwrite_existing: prefer_remote,
                });
            }
            if let Some(pp) = hc.passphrase.as_deref().filter(|s| !s.is_empty()) {
                pending_creds.push(PendingCredentialWrite {
                    secret_key: format!("host.{hid}.passphrase"),
                    secret_value: pp.to_string(),
                    overwrite_existing: prefer_remote,
                });
            }
            if let Some(password) = hc.proxy_password.as_deref().filter(|s| !s.is_empty()) {
                let local = local_hosts.iter().find(|host| host.id == hid);
                let remote = snapshot.hosts.iter().find(|host| host.alias == hc.host_ref.alias
                    && host.host == hc.host_ref.host && host.port == hc.host_ref.port && host.username == hc.host_ref.username);
                if let (Some(local), Some(remote)) = (local, remote) {
                    if matches!(local.proxy_type.as_str(), "http" | "socks5") && !local.proxy_username.is_empty()
                        && local.proxy_type == remote.proxy_type && local.proxy_host == remote.proxy_host
                        && local.proxy_port == remote.proxy_port && local.proxy_username == remote.proxy_username {
                        pending_creds.push(PendingCredentialWrite {
                            secret_key: format!("host.{hid}.proxy_password"),
                            secret_value: crate::credentials::encode_proxy_password(local, password.to_string())?,
                            overwrite_existing: prefer_remote,
                        });
                    }
                }
            }
        }
    }
    for (name, key) in &creds.provider_api_keys {
        if !key.trim().is_empty() {
            pending_creds.push(PendingCredentialWrite {
                secret_key: format!("llm.{name}.key"),
                secret_value: key.clone(),
                overwrite_existing: prefer_remote,
            });
        }
    }
    for (srv_name, token) in &creds.mcp_client_tokens {
        if !token.trim().is_empty() {
            if let Some(srv_id) = mcp_ids_by_name.get(srv_name) {
                pending_creds.push(PendingCredentialWrite {
                    secret_key: crate::mcp_client::token_secret_key(srv_id),
                    secret_value: token.clone(),
                    overwrite_existing: prefer_remote,
                });
            }
        }
    }
    for (cred_id, (pw, pp)) in &creds.reusable_credentials {
        if let Some(pw) = pw.as_deref().filter(|s| !s.is_empty()) {
            pending_creds.push(PendingCredentialWrite {
                secret_key: crate::store::credential_password_key(cred_id),
                secret_value: pw.to_string(),
                overwrite_existing: prefer_remote,
            });
        }
        if let Some(pp) = pp.as_deref().filter(|s| !s.is_empty()) {
            pending_creds.push(PendingCredentialWrite {
                secret_key: crate::store::credential_passphrase_key(cred_id),
                secret_value: pp.to_string(),
                overwrite_existing: prefer_remote,
            });
        }
    }
    Ok(pending_creds)
}

fn merge_shell_entities(
    store: &Store,
    snapshot: &VaultSnapshot,
    strategy: MergeStrategy,
    summary: &mut VaultSyncSummary,
) -> Result<(), String> {
    let prefer_remote = strategy.prefer_remote();
    let local_creds = store.credential_list()?;
    for c in &snapshot.credential_records {
        let existing = local_creds.iter().find(|l| l.id == c.id);
        if existing.is_none() || prefer_remote {
            store.credential_save(&crate::store::CredentialInput {
                id: Some(c.id.clone()),
                name: c.name.clone(),
                credential_type: c.credential_type.clone(),
                username: c.username.clone(),
                key_path: c.key_path.clone(),
                certificate_path: c.certificate_path.clone(),
                sync_enabled: c.sync_enabled,
                password: None,
                passphrase: None,
            })?;
            summary.settings_merged += 1;
        }
    }
    let local_sg = store.snippet_group_list()?;
    for sg in &snapshot.snippet_groups {
        if !local_sg.iter().any(|l| l.id == sg.id) || prefer_remote {
            store.snippet_group_save(&crate::store::SnippetGroupInput {
                id: Some(sg.id.clone()),
                name: sg.name.clone(),
                parent_id: sg.parent_id.clone(),
                sort_order: sg.sort_order,
            })?;
            summary.settings_merged += 1;
        }
    }
    let local_si = store.snippet_item_list()?;
    for si in &snapshot.snippet_items {
        if !local_si.iter().any(|l| l.id == si.id) || prefer_remote {
            store.snippet_item_save(&crate::store::SnippetItemInput {
                id: Some(si.id.clone()),
                name: si.name.clone(),
                content: si.content.clone(),
                description: si.description.clone(),
                group_id: si.group_id.clone(),
                tags: si.tags.clone(),
                params: si.params.clone(),
            })?;
            summary.settings_merged += 1;
        }
    }
    let local_ng = store.note_group_list()?;
    for ng in &snapshot.note_groups {
        if !local_ng.iter().any(|l| l.id == ng.id) || prefer_remote {
            store.note_group_save(&crate::store::NoteGroupInput {
                id: Some(ng.id.clone()),
                name: ng.name.clone(),
                parent_id: ng.parent_id.clone(),
                sort_order: ng.sort_order,
            })?;
            summary.settings_merged += 1;
        }
    }
    let local_notes = store.note_list(None)?;
    for n in &snapshot.notes {
        if !local_notes.iter().any(|l| l.id == n.id) || prefer_remote {
            store.note_save(&crate::store::NoteInput {
                id: Some(n.id.clone()),
                title: n.title.clone(),
                content: n.content.clone(),
                plain_text: n.plain_text.clone(),
                group_id: n.group_id.clone(),
                host_id: None,
                note_type: n.note_type.clone(),
                tags: n.tags.clone(),
            })?;
            summary.settings_merged += 1;
        }
    }
    let local_dbs = store.db_connection_list()?;
    for db in &snapshot.db_connections {
        if !local_dbs.iter().any(|l| l.id == db.id) || prefer_remote {
            store.db_connection_save(&crate::store::DbConnectionInput {
                id: Some(db.id.clone()),
                name: db.name.clone(),
                db_type: db.db_type.clone(),
                host: db.host.clone(),
                port: db.port,
                username: db.username.clone(),
                password: None,
                database_name: db.database_name.clone(),
                file_path: db.file_path.clone(),
                ssl_mode: db.ssl_mode.clone(),
                ssh_host_id: None,
                options_json: db.options_json.clone(),
                env_tag: db.env_tag.clone(),
                read_only: db.read_only,
                kube_context: db.kube_context.clone(),
                kube_namespace: db.kube_namespace.clone(),
                kube_service: db.kube_service.clone(),
                kube_port: db.kube_port,
            })?;
            summary.settings_merged += 1;
        }
    }
    let local_queries = store.sql_saved_query_list(None)?;
    for q in &snapshot.sql_saved_queries {
        if !local_queries.iter().any(|l| l.id == q.id) || prefer_remote {
            store.sql_saved_query_save(&crate::store::SqlSavedQueryInput {
                id: Some(q.id.clone()),
                connection_id: q.connection_id.clone(),
                title: q.title.clone(),
                sql: q.sql.clone(),
                is_favorite: q.is_favorite,
                duration_ms: q.duration_ms,
            })?;
            summary.settings_merged += 1;
        }
    }
    let local_s3 = store.object_storage_list()?;
    for s3 in &snapshot.object_storage_connections {
        if !local_s3.iter().any(|l| l.id == s3.id) || prefer_remote {
            store.object_storage_save(&crate::store::ObjectStorageConnectionInput {
                id: Some(s3.id.clone()),
                name: s3.name.clone(),
                provider: s3.provider.clone(),
                endpoint: s3.endpoint.clone(),
                region: s3.region.clone(),
                bucket: s3.bucket.clone(),
                access_key: s3.access_key.clone(),
                secret_key: None,
                path_style: s3.path_style,
                ssl_mode: s3.ssl_mode.clone(),
                ssh_host_id: None,
                env_tag: s3.env_tag.clone(),
                options_json: s3.options_json.clone(),
            })?;
            summary.settings_merged += 1;
        }
    }
    let local_reqs = store.http_saved_request_list()?;
    for req in &snapshot.http_saved_requests {
        if !local_reqs.iter().any(|l| l.id == req.id) || prefer_remote {
            store.http_saved_request_save(&crate::store::HttpSavedRequestInput {
                id: Some(req.id.clone()),
                group_name: req.group_name.clone(),
                name: req.name.clone(),
                protocol: req.protocol.clone(),
                method: req.method.clone(),
                url: req.url.clone(),
                headers_json: req.headers_json.clone(),
                body: req.body.clone(),
                auth_type: req.auth_type.clone(),
                auth_secret: None,
                channel_kind: req.channel_kind.clone(),
                ssh_host_id: None,
                kube_context: req.kube_context.clone(),
                kube_namespace: req.kube_namespace.clone(),
                kube_service: req.kube_service.clone(),
                kube_port: req.kube_port,
                env_tag: req.env_tag.clone(),
                options_json: req.options_json.clone(),
            })?;
            summary.settings_merged += 1;
        }
    }
    let local_infra = store.infra_connection_list(None)?;
    for inf in &snapshot.infra_connections {
        if !local_infra.iter().any(|l| l.id == inf.id) || prefer_remote {
            store.infra_connection_save(&crate::store::InfraConnectionInput {
                id: Some(inf.id.clone()),
                category: inf.category.clone(),
                kind: inf.kind.clone(),
                name: inf.name.clone(),
                endpoint: inf.endpoint.clone(),
                port: inf.port,
                username: inf.username.clone(),
                secret: None,
                namespace: inf.namespace.clone(),
                ssl_mode: inf.ssl_mode.clone(),
                channel_kind: inf.channel_kind.clone(),
                ssh_host_id: None,
                kube_context: inf.kube_context.clone(),
                kube_namespace: inf.kube_namespace.clone(),
                kube_service: inf.kube_service.clone(),
                kube_port: inf.kube_port,
                env_tag: inf.env_tag.clone(),
                read_only: inf.read_only,
                options_json: inf.options_json.clone(),
            })?;
            summary.settings_merged += 1;
        }
    }
    let local_kh = store.known_host_list()?;
    for kh in &snapshot.known_hosts {
        let exists = local_kh
            .iter()
            .any(|l| l.host == kh.host && l.port == kh.port);
        if !exists || prefer_remote {
            store.known_host_put_with_type(&kh.host, kh.port, &kh.fingerprint, &kh.key_type)?;
            summary.settings_merged += 1;
        }
    }
    Ok(())
}

/// Deterministic snapshot merge inside a SQLite transaction.
///
/// In `MergeStrategy::Preview`, computes exact counts and conflicts, then drops the
/// transaction without committing so the database is never mutated.
pub(crate) fn merge_snapshot_into_store(
    store: &Store,
    snapshot: &VaultSnapshot,
    strategy: MergeStrategy,
) -> Result<(VaultSyncSummary, Vec<PendingCredentialWrite>), String> {
    validate_snapshot(snapshot)?;

    let tx = store
        .conn
        .unchecked_transaction()
        .map_err(|e| e.to_string())?;
    let mut summary = VaultSyncSummary::default();

    let local_hosts = merge_hosts(store, snapshot, strategy, &mut summary)?;
    merge_tunnels(store, snapshot, &local_hosts, strategy, &mut summary)?;
    merge_host_cas(store, snapshot, strategy, &mut summary)?;
    merge_runbooks(store, snapshot, strategy, &mut summary)?;
    merge_scheduled_jobs(store, snapshot, &local_hosts, strategy, &mut summary)?;
    let mcp_ids = merge_mcp_servers(store, snapshot, strategy, &mut summary)?;
    merge_ops_playbooks(store, snapshot, strategy, &mut summary)?;
    merge_providers(store, snapshot, strategy, &mut summary)?;
    merge_settings(store, snapshot, strategy, &mut summary)?;
    merge_shell_entities(store, snapshot, strategy, &mut summary)?;

    let pending_creds =
        collect_pending_credentials(snapshot, &local_hosts, &mcp_ids, strategy.prefer_remote())?;

    if strategy == MergeStrategy::Preview {
        summary.credentials_restored = pending_creds.len();
        summary.message = format!(
            "预览完成（未修改本地数据）：新增主机 {}，更新主机 {}，隧道 {}，Runbook {}，计划任务 {}，设置 {}，冲突 {}。",
            summary.hosts_added,
            summary.hosts_updated,
            summary.tunnels_merged,
            summary.runbooks_merged,
            summary.jobs_merged,
            summary.settings_merged,
            summary.conflicts.len()
        );
        return Ok((summary, Vec::new()));
    }

    tx.commit().map_err(|e| e.to_string())?;
    summary.message = format!(
        "同步合并完成：新增主机 {}，更新主机 {}，隧道 {}，Runbook {}，计划任务 {}，设置 {}。",
        summary.hosts_added,
        summary.hosts_updated,
        summary.tunnels_merged,
        summary.runbooks_merged,
        summary.jobs_merged,
        summary.settings_merged
    );
    Ok((summary, pending_creds))
}
