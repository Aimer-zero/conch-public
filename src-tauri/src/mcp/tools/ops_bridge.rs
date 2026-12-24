//! Desktop Bridge fast-path & Keychain fallback routing for multi-host read-only Ops Engine tools.

use super::{session_matches_query, DispatchErr, DispatchOk};
use crate::{
    mcp::{McpConfig, ServerShared},
    redact::redact_sensitive,
};
use serde_json::{json, Value};

async fn resolve_bridged_ops_args(
    shared: &ServerShared,
    args: &Value,
) -> Option<(Vec<i64>, Value, Vec<String>)> {
    let cfg = shared.config_snapshot();
    let mut scoped = shared.backend.list_authorized_hosts(&cfg).ok()?;
    let req_ids: Vec<i64> = args
        .get("host_ids")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_i64).collect())
        .unwrap_or_default();
    let req_aliases: Vec<String> = args
        .get("host_aliases")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    let req_group = args
        .get("group")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let req_env = args
        .get("env")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(McpConfig::normalize_scope_env);
    let req_sid = args
        .get("sid")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());

    if !req_ids.is_empty() {
        scoped.retain(|h| req_ids.contains(&h.id));
    } else if !req_aliases.is_empty() {
        scoped.retain(|h| {
            req_aliases.iter().any(|a| {
                h.alias.eq_ignore_ascii_case(a)
                    || h.host.eq_ignore_ascii_case(a)
                    || format!("host:{}", h.id).eq_ignore_ascii_case(a)
            })
        });
    } else if let Some(ref gq) = req_group {
        scoped.retain(|h| {
            let g = h.group_name.trim();
            g.eq_ignore_ascii_case(gq)
                || ((gq.eq_ignore_ascii_case("ungrouped") || gq == "未分组") && g.is_empty())
        });
    } else if let Some(sid) = req_sid {
        let mut anchor_id = sid
            .strip_prefix("host:")
            .and_then(|s| s.parse::<i64>().ok())
            .or_else(|| {
                shared.backend.list_sessions().ok().and_then(|ss| {
                    ss.into_iter()
                        .find(|s| s.sid == sid && s.host_id > 0)
                        .map(|s| s.host_id)
                })
            });
        if anchor_id.is_none() {
            if let Ok(detailed) = shared.backend.list_sessions_detailed(false, vec![]).await {
                anchor_id = detailed
                    .into_iter()
                    .find(|s| (s.sid == sid || session_matches_query(s, sid)) && s.host_id > 0)
                    .map(|s| s.host_id);
            }
        }
        let anchor = scoped.iter().find(|h| {
            anchor_id == Some(h.id)
                || h.alias.eq_ignore_ascii_case(sid)
                || h.host.eq_ignore_ascii_case(sid)
        });
        if let Some(a) = anchor.cloned() {
            if a.group_name.trim().is_empty() {
                scoped.retain(|h| h.id == a.id);
            } else {
                scoped.retain(|h| {
                    h.group_name
                        .trim()
                        .eq_ignore_ascii_case(a.group_name.trim())
                });
            }
        } else {
            scoped.clear();
        }
    }
    if let Some(eq) = req_env {
        scoped.retain(|h| McpConfig::normalize_scope_env(&h.env) == eq);
    }

    if scoped.is_empty() {
        return None;
    }
    let ids: Vec<i64> = scoped.iter().map(|h| h.id).collect();
    let mut bridged_args = args.clone();
    if let Some(obj) = bridged_args.as_object_mut() {
        // Pin exact authorized host_ids and strip host_aliases/sid so `resolve_host_targets`
        // on Desktop Conch cannot union or expand beyond this caller's verified host scope.
        obj.insert("host_ids".into(), json!(ids));
        obj.remove("host_aliases");
        obj.remove("sid");
    }
    Some((ids, bridged_args, cfg.allowed_envs))
}


pub(super) async fn dispatch_ops_engine_tool(
    shared: &std::sync::Arc<ServerShared>,
    n: &str,
    args: &Value,
) -> Result<DispatchOk, DispatchErr> {
        let is_bridgeable_multihost_readonly = matches!(
            n,
            "conch_group_triage"
                | "conch_compare"
                | "conch_system_triage"
                | "conch_group_exec_readonly"
                | "conch_search_logs"
        );

        // Fast-path: when running headless `conch mcp-serve` and Desktop Conch ALREADY holds
        // at least one live SSH session for our target hosts, route directly to Desktop Bridge
        // FIRST (with pinned `host_ids` + caller's `X-Conch-Scope-Envs`) so we reuse existing
        // Desktop tabs immediately without triggering headless macOS Keychain errors.
        let mut pre_resolved_bridge: Option<(
            crate::mcp::desktop_bridge::DesktopBridgeDescriptor,
            Value,
            Vec<String>,
        )> = None;
        if is_bridgeable_multihost_readonly {
            if let Some(dir) = shared.backend.desktop_bridge_data_dir() {
                if let Some(desc) = crate::mcp::desktop_bridge::load_active(dir) {
                    if let Some((scoped_ids, bridged_args, scope_envs)) =
                        resolve_bridged_ops_args(shared, args).await
                    {
                        let desktop_has_live =
                            crate::mcp::desktop_bridge::list_desktop_sessions(dir, false, &[])
                                .await
                                .is_some_and(|ss| {
                                    ss.iter().any(|s| {
                                        s.kind == "ssh"
                                            && s.connection_mode == "desktop_terminal"
                                            && s.status != "disconnected"
                                            && !s.config_stale
                                            && scoped_ids.contains(&s.host_id)
                                    })
                                });
                        if desktop_has_live {
                            if let Ok(bridged_text) = crate::mcp::desktop_bridge::call_tool_scoped(
                                &desc,
                                n,
                                bridged_args.clone(),
                                70,
                                Some(&scope_envs),
                            )
                            .await
                            {
                                return Ok(("-".into(), n.into(), bridged_text));
                            }
                        }
                        pre_resolved_bridge = Some((desc, bridged_args, scope_envs));
                    }
                }
            }
        }

        let mut out = shared
            .backend
            .call_ops_tool(std::sync::Arc::clone(shared), n, args.clone())
            .await
            .map_err(|e| {
                let blocked = e.contains("白名单") || e.contains("只读") || e.contains("拒绝");
                ("-".into(), n.into(), blocked, e)
            })?;

        // Fallback: if headless execution still hit OS Keychain locks (e.g. hosts without open
        // Desktop tabs where Desktop GUI can authorize Keychain), retry over Desktop Bridge.
        if is_bridgeable_multihost_readonly && crate::mcp::desktop_bridge::is_keychain_error(&out.2)
        {
            let bridge_plan = match pre_resolved_bridge {
                Some(plan) => Some(plan),
                None => match shared
                    .backend
                    .desktop_bridge_data_dir()
                    .and_then(crate::mcp::desktop_bridge::load_active)
                {
                    Some(desc) => resolve_bridged_ops_args(shared, args)
                        .await
                        .map(|(_, bridged_args, scope_envs)| (desc, bridged_args, scope_envs)),
                    None => None,
                },
            };
            if let Some((desc, bridged_args, scope_envs)) = bridge_plan {
                match crate::mcp::desktop_bridge::call_tool_scoped(
                    &desc,
                    n,
                    bridged_args,
                    70,
                    Some(&scope_envs),
                )
                .await
                {
                    Ok(bridged_text) => {
                        out.2 = bridged_text;
                    }
                    Err(bridge_err) => {
                        if let Ok(mut parsed) = serde_json::from_str::<Value>(&out.2) {
                            if let Some(obj) = parsed.as_object_mut() {
                                obj.insert(
                                    "desktopBridgeError".into(),
                                    json!(redact_sensitive(&bridge_err)),
                                );
                                out.2 = serde_json::to_string_pretty(&parsed)
                                    .unwrap_or(out.2);
                            }
                        }
                    }
                }
            }
        }
        Ok(out)
}
