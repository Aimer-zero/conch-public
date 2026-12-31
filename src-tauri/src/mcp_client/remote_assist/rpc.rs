use super::*;
use crate::mcp::assist::Action;
use conch_probe::SHARED_PROPOSAL;

const PROPOSAL_TARGET_REQUIRED: &str = "变更提案须指定 cluster_nodes 中的单个 peerId，不支持群发。 / Set node to one explicit peerId from cluster_nodes for a proposal.";

impl AssistInner {
    fn check_external_action(&self, external: Option<(&str, Action)>) -> Result<(), String> {
        let Some((grant, action)) = external else {
            return Ok(());
        };
        if self.external_grant() != Some(grant)
            || (action == Action::ProposeExec && !self.status.external_mcp_proposals)
            || (action.is_control() && !self.status.external_mcp_control)
        {
            return Err("协助授权已变更 / Assistance permission changed".into());
        }
        Ok(())
    }
}

fn proposal_peer_id(selector: Option<&str>) -> Result<u32, String> {
    // 不同客户可能同名，也可能都共享了 ssh-1。只按数字 ID 查找，旧版单节点 ID 可为 0。
    let id = selector.ok_or(PROPOSAL_TARGET_REQUIRED)?;
    id.parse::<u32>()
        .ok()
        .filter(|peer_id| peer_id.to_string() == id)
        .ok_or_else(|| PROPOSAL_TARGET_REQUIRED.into())
}

fn proposal_tool(peer_ids: &[u32]) -> Option<McpRemoteTool> {
    if peer_ids.is_empty() {
        return None;
    }
    // 控制端固定提案协议，不能借用首个客户的参数说明来选择其他客户。
    let spec = crate::mcp::assist_share::exec_specs()
        .into_iter()
        .find(|spec| spec.name == SHARED_PROPOSAL)?;
    let mut schema = spec.input_schema;
    schema["properties"]["node"] = json!({
        "type": "integer", "enum": peer_ids,
        "description": "One exact peerId from cluster_nodes. Use the same peerId for status."
    });
    schema["required"].as_array_mut()?.push(json!("node"));
    Some(McpRemoteTool {
        server_id: REMOTE_ASSIST_SERVER_ID.into(),
        server_name: REMOTE_ASSIST_SERVER_NAME.into(),
        tool_name: spec.name,
        namespaced_name: format!("mcp__assist__{SHARED_PROPOSAL}"),
        description: format!(
            "[Remote Assist] {} {}",
            spec.description, PROPOSAL_TARGET_REQUIRED
        ),
        input_schema: schema,
        read_only_hint: false,
        session_approved: false,
    })
}

fn canonicalize_tool_name(raw: &str) -> &str {
    match raw.trim() {
        "probe_docker_ro" => "probe_docker_readonly",
        "probe_kube_ro" => "probe_kube_readonly",
        "probe_db_query" => "probe_sql_readonly",
        other => other,
    }
}

fn find_node_tool_spec<'a>(specs: &'a [ToolSpec], requested: &str) -> Option<&'a ToolSpec> {
    let clean = requested.trim();
    if clean == SHARED_PROPOSAL {
        return specs
            .iter()
            .find(|s| s.name == SHARED_PROPOSAL && !s.read_only);
    }
    let canonical = canonicalize_tool_name(clean);
    specs.iter().find(|s| {
        s.name == clean || s.name == canonical || canonicalize_tool_name(&s.name) == canonical
    })
}

fn inject_node_schema_property(schema: &Value) -> Value {
    let mut out = schema.clone();
    let Some(obj) = out.as_object_mut() else {
        return json!({
            "type": "object",
            "properties": {
                "node": {
                    "type": "string",
                    "description": "Optional target node label, hostname, peerId, or 'all' for parallel cluster fan-out"
                }
            }
        });
    };
    let props = obj
        .entry("properties".to_string())
        .or_insert_with(|| json!({}));
    if !props.is_object() {
        *props = json!({});
    }
    if let Some(props_map) = props.as_object_mut() {
        props_map.insert(
            "node".to_string(),
            json!({
                "type": "string",
                "description": "Optional target node label, hostname, peerId, or 'all' for parallel cluster fan-out"
            }),
        );
    }
    out
}

fn extract_node_selector(arguments: Value) -> (Option<String>, Value) {
    match arguments {
        Value::Object(mut map) => {
            let selector = match map.remove("node") {
                Some(Value::String(s)) => {
                    let trimmed = s.trim();
                    if trimmed.is_empty() {
                        None
                    } else {
                        Some(trimmed.to_string())
                    }
                }
                Some(Value::Number(n)) => Some(n.to_string()),
                _ => None,
            };
            (selector, Value::Object(map))
        }
        other => (None, other),
    }
}

fn resolve_node_selector(nodes: &[RemoteAssistNodeInfo], selector: &str) -> Option<u32> {
    let clean = selector.trim();
    if clean.is_empty() {
        return None;
    }
    if let Some(node) = nodes.iter().find(|n| n.label.eq_ignore_ascii_case(clean)) {
        return Some(node.peer_id);
    }
    if let Ok(pid) = clean.strip_prefix('#').unwrap_or(clean).parse::<u32>() {
        if let Some(node) = nodes.iter().find(|n| n.peer_id == pid) {
            return Some(node.peer_id);
        }
    }
    nodes
        .iter()
        .find(|n| n.hostname.eq_ignore_ascii_case(clean))
        .map(|n| n.peer_id)
}

impl RemoteAssistManager {
    /// Expose connected cluster meta-tools (`cluster_nodes`, `cluster_fanout`) and the
    /// deduplicated union of connected probe tools (`mcp__assist__*`) with optional `node` routing.
    pub async fn list_mcp_tools(&self) -> Vec<McpRemoteTool> {
        let Ok(inner) = self.state.lock() else {
            return Vec::new();
        };
        if inner.status.state != "connected" || inner.status.nodes.is_empty() {
            return Vec::new();
        }
        let local_approve = inner.local_approve;
        let meta_read_only = local_approve != ApproveMode::Every;
        let node_count = inner.status.nodes.len();

        let mut out = Vec::with_capacity(inner.status.tools.len() + 2);
        out.push(McpRemoteTool {
            server_id: REMOTE_ASSIST_SERVER_ID.to_string(),
            server_name: REMOTE_ASSIST_SERVER_NAME.to_string(),
            tool_name: "cluster_nodes".to_string(),
            namespaced_name: "mcp__assist__cluster_nodes".to_string(),
            description: format!(
                "[Remote Assist Cluster: {node_count} node(s)] List all connected Remote Assist probe nodes (peerId, label, hostname, role, os, arch, sasCode, dbAliases, logDirs, capabilities, lastRttMs, tools)."
            ),
            input_schema: json!({
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }),
            read_only_hint: meta_read_only,
            session_approved: false,
        });
        out.push(McpRemoteTool {
            server_id: REMOTE_ASSIST_SERVER_ID.to_string(),
            server_name: REMOTE_ASSIST_SERVER_NAME.to_string(),
            tool_name: "cluster_fanout".to_string(),
            namespaced_name: "mcp__assist__cluster_fanout".to_string(),
            description: format!(
                "[Remote Assist Cluster: {node_count} node(s)] Run a read-only probe tool concurrently across 'all' or selected connected nodes."
            ),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "tool": {
                        "type": "string",
                        "description": "Probe tool name to execute across target nodes"
                    },
                    "arguments": {
                        "type": "object",
                        "description": "Optional JSON arguments forwarded to the probe tool",
                        "default": {}
                    },
                    "nodes": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Optional target node labels, hostnames, or peerIds (omit or ['all'] for all supporting nodes)"
                    }
                },
                "required": ["tool"]
            }),
            read_only_hint: meta_read_only,
            session_approved: false,
        });

        let mut peer_ids: Vec<u32> = inner
            .peers
            .iter()
            .filter_map(|(&pid, p)| p.info.as_ref().map(|_| pid))
            .collect();
        peer_ids.sort_unstable();

        struct AggregatedTool {
            spec: ToolSpec,
            all_read_only: bool,
            node_labels: Vec<String>,
        }
        let mut order: Vec<String> = Vec::new();
        let mut aggregated: HashMap<String, AggregatedTool> = HashMap::new();
        let mut proposal_peers = Vec::new();

        for pid in peer_ids {
            let Some(peer) = inner.peers.get(&pid) else {
                continue;
            };
            let Some(info) = peer.info.as_ref() else {
                continue;
            };
            for spec in &peer.tool_specs {
                if crate::mcp_client::transport::sanitize_ident(&spec.name) == SHARED_PROPOSAL {
                    if spec.name == SHARED_PROPOSAL
                        && !spec.read_only
                        && !proposal_peers.contains(&pid)
                    {
                        proposal_peers.push(pid);
                    }
                    continue;
                }
                // Image results are decoded into multimodal messages by the built-in Agent.
                if let Some(existing) = aggregated.get_mut(&spec.name) {
                    existing.all_read_only &= spec.read_only;
                    if !existing.node_labels.contains(&info.label) {
                        existing.node_labels.push(info.label.clone());
                    }
                } else {
                    order.push(spec.name.clone());
                    aggregated.insert(
                        spec.name.clone(),
                        AggregatedTool {
                            spec: spec.clone(),
                            all_read_only: spec.read_only,
                            node_labels: vec![info.label.clone()],
                        },
                    );
                }
            }
        }

        for name in order {
            let Some(agg) = aggregated.remove(&name) else {
                continue;
            };
            let read_only_hint = match local_approve {
                ApproveMode::None => true,
                ApproveMode::ReadonlyAuto => agg.all_read_only,
                ApproveMode::Every => false,
            };
            let scope_label = agg.node_labels.join(", ");
            out.push(McpRemoteTool {
                server_id: REMOTE_ASSIST_SERVER_ID.to_string(),
                server_name: REMOTE_ASSIST_SERVER_NAME.to_string(),
                tool_name: agg.spec.name.clone(),
                namespaced_name: format!(
                    "mcp__assist__{}",
                    crate::mcp_client::transport::sanitize_ident(&agg.spec.name)
                ),
                description: format!(
                    "[Remote Assist: {scope_label}] {}",
                    redact_sensitive(&agg.spec.description)
                ),
                input_schema: inject_node_schema_property(&agg.spec.input_schema),
                read_only_hint: agg.spec.read_only && read_only_hint,
                session_approved: agg.spec.name == "probe_desktop_action"
                    && inner.status.external_mcp_control
                    && local_approve != ApproveMode::Every,
            });
        }

        out.extend(proposal_tool(&proposal_peers));
        out
    }

    /// Invoke a tool on a specific connected node (or smart-route to the first connected node
    /// supporting `tool_name` when `peer_id` is `None`), enforcing local approval policy,
    /// outbound/inbound redaction, RTT measurement, 75s RPC timeout, and SQLite audit logging.
    pub async fn call_node(
        &self,
        store: &Mutex<Store>,
        peer_id: Option<u32>,
        tool_name: &str,
        arguments: Value,
        approved: bool,
    ) -> Result<RemoteAssistNodeCallResult, String> {
        self.call_node_scoped(store, peer_id, tool_name, arguments, approved, None)
            .await
    }

    pub(super) async fn call_node_scoped(
        &self,
        store: &Mutex<Store>,
        peer_id: Option<u32>,
        tool_name: &str,
        arguments: Value,
        approved: bool,
        external: Option<(&str, Action)>,
    ) -> Result<RemoteAssistNodeCallResult, String> {
        let clean_tool = tool_name.trim();
        if clean_tool.is_empty() || clean_tool.len() > 256 {
            return Err("Remote Assist 工具名称无效".into());
        }
        if clean_tool == SHARED_PROPOSAL {
            if peer_id.is_none() {
                return Err(PROPOSAL_TARGET_REQUIRED.into());
            }
            crate::mcp::assist_share::validate_proposal(&arguments)?;
        }

        let (
            session_id,
            local_approve,
            is_mux,
            out_tx,
            target_peer_id,
            node_label,
            node_hostname,
            node_role,
            enc_tx,
            resolved_tool,
            spec_read_only,
        ) = {
            let inner = self.state.lock().map_err(|e| e.to_string())?;
            if inner.status.state != "connected" || inner.status.nodes.is_empty() {
                return Err("Remote Assist 尚未连接远端探测节点".into());
            }
            inner.check_external_action(external)?;
            let out_tx = inner
                .out_tx
                .clone()
                .ok_or_else(|| "Remote Assist 加密通道不可用".to_string())?;

            let (target_pid, peer, spec) = if let Some(pid) = peer_id {
                let peer = inner
                    .peers
                    .get(&pid)
                    .filter(|p| p.info.is_some())
                    .ok_or_else(|| format!("远端探测节点 #{pid} 未连接"))?;
                let info = peer.info.as_ref().expect("checked is_some");
                let spec = find_node_tool_spec(&peer.tool_specs, clean_tool).ok_or_else(|| {
                    format!(
                        "Remote Assist 工具「{clean_tool}」未在节点「{}」(#{pid}) 启用",
                        info.label
                    )
                })?;
                (pid, peer, spec)
            } else {
                let mut pids: Vec<u32> = inner
                    .peers
                    .iter()
                    .filter_map(|(&pid, p)| p.info.as_ref().map(|_| pid))
                    .collect();
                pids.sort_unstable();
                let mut found = None;
                for pid in pids {
                    if let Some(peer) = inner.peers.get(&pid) {
                        if let Some(spec) = find_node_tool_spec(&peer.tool_specs, clean_tool) {
                            found = Some((pid, peer, spec));
                            break;
                        }
                    }
                }
                found.ok_or_else(|| {
                    format!("Remote Assist 工具「{clean_tool}」未在任何已连接远端节点启用")
                })?
            };

            let info = peer.info.as_ref().expect("checked is_some");
            if let Some((_, action)) = external {
                if matches!(action, Action::ServiceReport | Action::FailedServices)
                    && !info
                        .service_servers
                        .iter()
                        .any(|s| arguments["server"].as_str() == Some(s.as_str()))
                {
                    return Err(
                        "Server is not shared by this access node / 该接入节点未授权此服务器"
                            .into(),
                    );
                }
                if !action.matches_spec(&spec.name, spec.read_only) || !action.supported(info) {
                    return Err(
                        "协助目标未共享此操作 / Assistance target does not share this check".into(),
                    );
                }
            }
            (
                inner.session_id,
                inner.local_approve,
                inner.is_mux,
                out_tx,
                target_pid,
                info.label.clone(),
                info.hostname.clone(),
                info.role.clone(),
                Arc::clone(&peer.enc_tx),
                spec.name.clone(),
                spec.read_only,
            )
        };

        let mut redacted_args = crate::mcp_client::transport::redact_json_strings(&arguments);
        if resolved_tool == "probe_desktop_action" && arguments.get("text").is_some() {
            redacted_args["text"] = json!("[desktop input omitted]");
        }
        let desktop_granted = resolved_tool == "probe_desktop_action"
            && self
                .state
                .lock()
                .map_err(|e| e.to_string())?
                .status
                .external_mcp_control;
        let args_preview: String = serde_json::to_string(&redacted_args)
            .unwrap_or_else(|_| "{}".into())
            .chars()
            .take(500)
            .collect();
        let audit_cmd =
            format!("remote_assist:{node_label}(#{target_peer_id}):{resolved_tool} {args_preview}");
        let audit_reason = format!(
            "remote assist node '{}' ({}, #{}) (local_approve={})",
            node_label,
            node_hostname,
            target_peer_id,
            local_approve.as_str()
        );

        // 专用提案入口已检查控制端 MCP 开关。它只能请求客户审批或查询结果，
        // 不能执行命令，也不能继承桌面控制授权或跳过逐次审批。
        let customer_proposal = matches!(external, Some((_, Action::ProposeExec)));
        let needs_local_approval = match local_approve {
            ApproveMode::None => false,
            ApproveMode::ReadonlyAuto => !spec_read_only && !desktop_granted && !customer_proposal,
            ApproveMode::Every => true,
        };
        if needs_local_approval && !approved {
            if let Ok(s) = store.lock() {
                let _ = s.audit_add(0, &audit_cmd, "denied", &audit_reason, "blocked");
            }
            return Err(format!(
                "Remote Assist 工具「{resolved_tool}」按本地审批策略（{}）必须经人工审批后方可执行",
                local_approve.as_str()
            ));
        }

        let level = if spec_read_only { "safe" } else { "cautious" };
        let req_id = next_req_id(session_id);
        let (resp_tx, resp_rx) = oneshot::channel::<Result<ToolCallResult, String>>();

        let started = Instant::now();
        let rpc_env = AssistEnvelope::RpcRequest {
            id: req_id.clone(),
            tool: resolved_tool.clone(),
            arguments: if resolved_tool.starts_with("probe_desktop_") {
                arguments
            } else {
                redacted_args
            },
        };

        // 等待排队期间可能撤销共享。先获取发送锁和队列容量，再持会话锁复核授权，
        // 从校验到加密入队之间不再等待，撤销后不会发出旧请求或消耗加密序号。
        let queued: Result<Option<String>, String> = async {
            let plain = serde_json::to_vec(&rpc_env).map_err(|e| e.to_string())?;
            let mut sender = enc_tx.lock().await;
            let permit = out_tx
                .reserve()
                .await
                .map_err(|_| "Remote Assist 会话通道已关闭")?;
            let mut inner = self.state.lock().map_err(|e| e.to_string())?;
            if inner.session_id != session_id || inner.status.state != "connected" {
                return Err("Remote Assist 会话已断开".into());
            }
            inner.check_external_action(external)?;
            if inner.local_approve != local_approve
                || (desktop_granted && !inner.status.external_mcp_control)
            {
                return Err("协助授权已变更 / Assistance permission changed".into());
            }
            let Some(peer) = inner.peers.get_mut(&target_peer_id) else {
                return Err(format!("远端探测节点 #{target_peer_id} 已断开"));
            };
            if !Arc::ptr_eq(&peer.enc_tx, &enc_tx) {
                return Err("协助节点连接已变更 / Node connection changed".into());
            }
            let frame = sender.seal(&plain)?;
            peer.pending_rpcs.insert(req_id.clone(), resp_tx);
            permit.send(if is_mux {
                OutgoingControllerFrame::MuxBinary {
                    peer_id: target_peer_id,
                    frame,
                }
            } else {
                OutgoingControllerFrame::RawBinary(frame)
            });
            // 只读调用方可读取证据，不能借此查询需要单独权限的提案结果。
            Ok(inner
                .external_grant()
                .filter(|_| resolved_tool != Action::ProposeExec.tool())
                .map(str::to_owned))
        }
        .await;
        let evidence_grant = queued.inspect_err(|err| {
            if let Ok(s) = store.lock() {
                let _ = s.audit_add(
                    0,
                    &audit_cmd,
                    level,
                    &format!("{audit_reason} · {err}"),
                    "error",
                );
            }
        })?;

        let rpc_res = match time::timeout(RPC_CALL_TIMEOUT, resp_rx).await {
            Ok(Ok(Ok(result))) => Ok(result),
            Ok(Ok(Err(err))) => Err(err),
            Ok(Err(_)) => Err("Remote Assist 会话在等待响应时断开".to_string()),
            Err(_) => {
                self.cleanup_pending_rpc(session_id, target_peer_id, &req_id);
                Err("Remote Assist 工具调用超时（75s）".to_string())
            }
        };

        match rpc_res {
            Ok(result) => {
                let rtt_ms = started.elapsed().as_millis() as u64;
                let content = if !result.is_error && resolved_tool == "probe_desktop_snapshot" {
                    conch_assist_proto::window_snapshot::desktop_snapshot(&result.content)?;
                    result.content
                } else if !result.is_error
                    && resolved_tool == conch_assist_proto::window_snapshot::TOOL
                {
                    conch_assist_proto::window_snapshot::validate_encoded(&result.content)?;
                    result.content
                } else if !result.is_error && external.is_some_and(|(_, action)| action.is_exec()) {
                    if result.content.len() > 64 * 1024 {
                        return Err("SSH response too large / SSH 诊断响应过大".into());
                    }
                    crate::mcp::assist::redact_exec_json(&result.content)?
                } else {
                    redact_sensitive(&result.content)
                };
                let is_error = result.is_error;
                let ok = !is_error;

                let state_update = if let Ok(mut inner) = self.state.lock() {
                    if inner.session_id == session_id {
                        // 请求飞行期间可能断开或重新授权。在持锁写入前核对授权和连接实例，
                        // 避免异步返回的旧结果重新进入已清空的诊断记录。
                        let same_peer = inner
                            .peers
                            .get(&target_peer_id)
                            .is_some_and(|peer| Arc::ptr_eq(&peer.enc_tx, &enc_tx));
                        if same_peer
                            && evidence_grant
                                .as_deref()
                                .is_some_and(|grant| inner.external_grant() == Some(grant))
                        {
                            let image = matches!(
                                resolved_tool.as_str(),
                                "probe_desktop_snapshot" | "probe_window_snapshot"
                            );
                            // 客户可能收窄主机环境授权。保留调用记录，诊断输出只经客户侧复核后实时返回。
                            let live_only = resolved_tool == Action::ExecReadonly.tool()
                                || resolved_tool == Action::ExecJob.tool();
                            let evidence_content = if image {
                                "[image returned live]".to_string()
                            } else if live_only {
                                "[SSH diagnostic returned live]".to_string()
                            } else {
                                content.chars().take(16384).collect()
                            };
                            if inner.evidence.len() >= 100 {
                                inner.evidence.pop_front();
                            }
                            inner.evidence.push_back(json!({
                                "id": req_id, "peer_id": target_peer_id,
                                "access_host": node_hostname, "node_label": node_label,
                                "tool": resolved_tool, "captured_at_ms": now_unix_ms(),
                                "ok": ok, "content": evidence_content,
                                "truncated": !image && !live_only && content.chars().count() > 16384,
                            }));
                        }
                        inner.status.call_count = inner.status.call_count.saturating_add(1);
                        if let Some(peer) = inner.peers.get_mut(&target_peer_id) {
                            if let Some(info) = peer.info.as_mut() {
                                info.call_count = info.call_count.saturating_add(1);
                                info.last_rtt_ms = Some(rtt_ms);
                            }
                        }
                        sync_status_from_peers(&mut inner);
                        Some((inner.status.clone(), inner.sink.clone()))
                    } else {
                        None
                    }
                } else {
                    None
                };
                if let Some((snapshot, sink)) = state_update {
                    sink.emit_state(&snapshot);
                }

                if let Ok(s) = store.lock() {
                    let _ = s.audit_add(
                        0,
                        &audit_cmd,
                        level,
                        &format!(
                            "{audit_reason} · rtt={rtt_ms}ms · approved_by={}",
                            result.approved_by
                        ),
                        if ok { "succeeded" } else { "failed" },
                    );
                }

                Ok(RemoteAssistNodeCallResult {
                    peer_id: target_peer_id,
                    label: node_label,
                    hostname: node_hostname,
                    role: node_role,
                    tool_name: resolved_tool,
                    ok,
                    is_error,
                    content,
                    duration_ms: result.duration_ms,
                    approved_by: result.approved_by,
                })
            }
            Err(err) => {
                if let Ok(s) = store.lock() {
                    let _ = s.audit_add(
                        0,
                        &audit_cmd,
                        level,
                        &format!("{audit_reason} · {err}"),
                        "error",
                    );
                }
                Err(err)
            }
        }
    }

    /// Execute `tool_name` concurrently across all supporting connected nodes (or the specified
    /// `peer_ids`), returning per-node results in ascending `peer_id` order.
    pub async fn fanout_nodes(
        &self,
        store: &Mutex<Store>,
        peer_ids: Option<Vec<u32>>,
        tool_name: &str,
        arguments: Value,
        approved: bool,
    ) -> Result<Vec<RemoteAssistNodeCallResult>, String> {
        let clean_tool = tool_name.trim();
        if clean_tool == SHARED_PROPOSAL {
            return Err(PROPOSAL_TARGET_REQUIRED.into());
        }
        if clean_tool.starts_with("probe_desktop_") || clean_tool == "probe_window_snapshot" {
            return Err(
                "Desktop operations require one selected node / 桌面操作必须选择单个节点".into(),
            );
        }
        if clean_tool.is_empty() || clean_tool.len() > 256 {
            return Err("Remote Assist 工具名称无效".into());
        }

        let (targets, local_approve, any_requires_approval) = {
            let inner = self.state.lock().map_err(|e| e.to_string())?;
            if inner.status.state != "connected" || inner.status.nodes.is_empty() {
                return Err("Remote Assist 尚未连接远端探测节点".into());
            }

            let filter_set: Option<HashSet<u32>> = peer_ids
                .filter(|ids| !ids.is_empty())
                .map(|ids| ids.into_iter().collect());

            let mut selected: Vec<RemoteAssistNodeInfo> = Vec::new();
            let mut needs_approval = false;

            for node in &inner.status.nodes {
                let Some(peer) = inner.peers.get(&node.peer_id) else {
                    continue;
                };
                let spec_opt = find_node_tool_spec(&peer.tool_specs, clean_tool);
                let matched = match &filter_set {
                    None => spec_opt.is_some(),
                    Some(set) => set.contains(&node.peer_id),
                };
                if matched {
                    if let Some(spec) = spec_opt {
                        let req = match inner.local_approve {
                            ApproveMode::None => false,
                            ApproveMode::ReadonlyAuto => !spec.read_only,
                            ApproveMode::Every => true,
                        };
                        if req {
                            needs_approval = true;
                        }
                    } else if inner.local_approve == ApproveMode::Every {
                        needs_approval = true;
                    }
                    selected.push(node.clone());
                }
            }

            if selected.is_empty() {
                return Err(match filter_set {
                    None => format!("当前集群中没有启用工具「{clean_tool}」的已连接节点"),
                    Some(_) => "未找到匹配的目标已连接节点".to_string(),
                });
            }

            (selected, inner.local_approve, needs_approval)
        };

        if any_requires_approval && !approved {
            let redacted_args = crate::mcp_client::transport::redact_json_strings(&arguments);
            let args_preview: String = serde_json::to_string(&redacted_args)
                .unwrap_or_else(|_| "{}".into())
                .chars()
                .take(500)
                .collect();
            let audit_cmd = format!("remote_assist:cluster_fanout:{clean_tool} {args_preview}");
            let audit_reason = format!(
                "remote assist fanout across {} node(s) (local_approve={})",
                targets.len(),
                local_approve.as_str()
            );
            if let Ok(s) = store.lock() {
                let _ = s.audit_add(0, &audit_cmd, "denied", &audit_reason, "blocked");
            }
            return Err(format!(
                "Remote Assist 集群并行工具「{clean_tool}」按本地审批策略（{}）必须经人工审批后方可执行",
                local_approve.as_str()
            ));
        }

        let canonical_name = canonicalize_tool_name(clean_tool).to_string();
        let futs = targets.into_iter().map(|node| {
            let args_clone = arguments.clone();
            let tool_fallback = canonical_name.clone();
            async move {
                match self
                    .call_node(store, Some(node.peer_id), clean_tool, args_clone, approved)
                    .await
                {
                    Ok(res) => res,
                    Err(err) => RemoteAssistNodeCallResult {
                        peer_id: node.peer_id,
                        label: node.label,
                        hostname: node.hostname,
                        role: node.role,
                        tool_name: tool_fallback,
                        ok: false,
                        is_error: true,
                        content: err,
                        duration_ms: 0,
                        approved_by: "error".to_string(),
                    },
                }
            }
        });

        Ok(join_all(futs).await)
    }

    /// MCP tool dispatch entrypoint (`mcp_client_call_tool` when `server_id == "remote-assist"`).
    ///
    /// Supports:
    /// - `cluster_nodes`: structured JSON inventory of all connected nodes.
    /// - `cluster_fanout`: concurrent read-only fan-out across `"all"` or selected nodes.
    /// - Shared command proposals require one explicit peer ID for submission and polling.
    /// - Other probe tools with optional `arguments["node"]` (`"all"`/`"*"` for parallel fan-out,
    ///   specific `peerId`/`label`/`hostname`, or omitted for smart capability routing).
    pub async fn call_tool(
        &self,
        store: &Mutex<Store>,
        tool_name: &str,
        arguments: Value,
        approved: bool,
    ) -> Result<McpToolCallOutput, String> {
        let clean_tool = tool_name.trim();
        if clean_tool.is_empty() || clean_tool.len() > 256 {
            return Err("Remote Assist 工具名称无效".into());
        }

        if clean_tool == "cluster_nodes" {
            let (local_approve, nodes) = {
                let inner = self.state.lock().map_err(|e| e.to_string())?;
                if inner.status.state != "connected" || inner.status.nodes.is_empty() {
                    return Err("Remote Assist 尚未连接远端探测节点".into());
                }
                (inner.local_approve, inner.status.nodes.clone())
            };
            if local_approve == ApproveMode::Every && !approved {
                if let Ok(s) = store.lock() {
                    let _ = s.audit_add(
                        0,
                        "remote_assist:cluster_nodes {}",
                        "denied",
                        "remote assist cluster_nodes (local_approve=every)",
                        "blocked",
                    );
                }
                return Err(
                    "Remote Assist 工具「cluster_nodes」按本地审批策略（every）必须经人工审批后方可执行"
                        .into(),
                );
            }
            let payload: Vec<Value> = nodes
                .iter()
                .map(|n| {
                    json!({
                        "peerId": n.peer_id,
                        "label": n.label,
                        "hostname": n.hostname,
                        "role": n.role,
                        "os": n.os,
                        "arch": n.arch,
                        "sasCode": n.sas_code,
                        "dbAliases": n.db_aliases,
                        "logDirs": n.log_dirs,
                        "hasDocker": n.has_docker,
                        "hasKube": n.has_kube,
                        "hasSshTargets": n.has_ssh_targets,
                        "lastRttMs": n.last_rtt_ms,
                        "tools": n.tools.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(),
                    })
                })
                .collect();
            let content = serde_json::to_string(&payload).map_err(|e| e.to_string())?;
            return Ok(McpToolCallOutput {
                ok: true,
                content,
                is_error: false,
                server_name: REMOTE_ASSIST_SERVER_NAME.to_string(),
                tool_name: "cluster_nodes".to_string(),
            });
        }

        if clean_tool == "cluster_fanout" {
            let target_tool = arguments
                .get("tool")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "cluster_fanout 缺少必需参数 tool".to_string())?;
            if target_tool == SHARED_PROPOSAL {
                return Err(PROPOSAL_TARGET_REQUIRED.into());
            }
            if matches!(target_tool, "cluster_nodes" | "cluster_fanout") {
                return Err(format!(
                    "cluster_fanout 不能递归调用元工具「{target_tool}」"
                ));
            }
            let forwarded_args = arguments
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));

            let raw_selectors: Vec<String> = match arguments.get("nodes") {
                Some(Value::Array(arr)) => arr
                    .iter()
                    .filter_map(|v| match v {
                        Value::String(s) if !s.trim().is_empty() => Some(s.trim().to_string()),
                        Value::Number(n) => Some(n.to_string()),
                        _ => None,
                    })
                    .collect(),
                Some(Value::String(s)) if !s.trim().is_empty() => vec![s.trim().to_string()],
                _ => Vec::new(),
            };

            let (resolved_peer_ids, has_non_readonly) = {
                let inner = self.state.lock().map_err(|e| e.to_string())?;
                if inner.status.state != "connected" || inner.status.nodes.is_empty() {
                    return Err("Remote Assist 尚未连接远端探测节点".into());
                }
                let is_all = raw_selectors.is_empty()
                    || raw_selectors
                        .iter()
                        .any(|s| s.eq_ignore_ascii_case("all") || s == "*");

                let peer_ids = if is_all {
                    None
                } else {
                    let mut ids = Vec::new();
                    for sel in &raw_selectors {
                        let pid = resolve_node_selector(&inner.status.nodes, sel)
                            .ok_or_else(|| format!("cluster_fanout 未找到目标节点「{sel}」"))?;
                        if !ids.contains(&pid) {
                            ids.push(pid);
                        }
                    }
                    Some(ids)
                };

                let mut non_ro = false;
                for node in &inner.status.nodes {
                    if let Some(ids) = &peer_ids {
                        if !ids.contains(&node.peer_id) {
                            continue;
                        }
                    }
                    if let Some(peer) = inner.peers.get(&node.peer_id) {
                        if let Some(spec) = find_node_tool_spec(&peer.tool_specs, target_tool) {
                            if !spec.read_only {
                                non_ro = true;
                            }
                        }
                    }
                }
                (peer_ids, non_ro)
            };

            if has_non_readonly && !approved {
                if let Ok(s) = store.lock() {
                    let _ = s.audit_add(
                        0,
                        &format!("remote_assist:cluster_fanout:{target_tool}"),
                        "denied",
                        "remote assist cluster_fanout non-readonly requires approval",
                        "blocked",
                    );
                }
                return Err(format!(
                    "cluster_fanout 目标工具「{target_tool}」并非只读工具，必须经人工审批后方可执行"
                ));
            }

            let results = self
                .fanout_nodes(
                    store,
                    resolved_peer_ids,
                    target_tool,
                    forwarded_args,
                    approved,
                )
                .await?;
            let succeeded = results.iter().filter(|r| r.ok && !r.is_error).count();
            let failed = results.len().saturating_sub(succeeded);
            let summary = json!({
                "tool": canonicalize_tool_name(target_tool),
                "total": results.len(),
                "succeeded": succeeded,
                "failed": failed,
                "results": results,
            });
            return Ok(McpToolCallOutput {
                ok: failed == 0,
                content: summary.to_string(),
                is_error: failed > 0,
                server_name: REMOTE_ASSIST_SERVER_NAME.to_string(),
                tool_name: "cluster_fanout".to_string(),
            });
        }

        let (node_selector, clean_args) = extract_node_selector(arguments);
        if clean_tool.starts_with("probe_desktop_")
            && node_selector
                .as_deref()
                .is_none_or(|s| s.eq_ignore_ascii_case("all") || s == "*")
        {
            return Err("Choose one desktop node explicitly / 请明确选择一个客户桌面节点".into());
        }

        let peer_id = if clean_tool == SHARED_PROPOSAL {
            Some(proposal_peer_id(node_selector.as_deref())?)
        } else if let Some(sel) = node_selector {
            if sel.eq_ignore_ascii_case("all") || sel == "*" {
                let results = self
                    .fanout_nodes(store, None, clean_tool, clean_args, approved)
                    .await?;
                let any_err = results.iter().any(|r| !r.ok || r.is_error);
                let content = serde_json::to_string(&results).map_err(|e| e.to_string())?;
                return Ok(McpToolCallOutput {
                    ok: !any_err,
                    content,
                    is_error: any_err,
                    server_name: REMOTE_ASSIST_SERVER_NAME.to_string(),
                    tool_name: canonicalize_tool_name(clean_tool).to_string(),
                });
            }

            let matched_peer_id = {
                let inner = self.state.lock().map_err(|e| e.to_string())?;
                if inner.status.state != "connected" || inner.status.nodes.is_empty() {
                    return Err("Remote Assist 尚未连接远端探测节点".into());
                }
                resolve_node_selector(&inner.status.nodes, &sel)
                    .ok_or_else(|| format!("未找到名为「{sel}」的 Remote Assist 远端节点"))?
            };
            Some(matched_peer_id)
        } else {
            None
        };

        let res = self
            .call_node(store, peer_id, clean_tool, clean_args, approved)
            .await?;
        Ok(McpToolCallOutput {
            ok: res.ok,
            content: res.content,
            is_error: res.is_error,
            server_name: REMOTE_ASSIST_SERVER_NAME.to_string(),
            tool_name: res.tool_name,
        })
    }

    fn cleanup_pending_rpc(&self, session_id: u64, peer_id: u32, req_id: &str) {
        let state_update = if let Ok(mut inner) = self.state.lock() {
            if inner.session_id == session_id {
                let mut changed = false;
                if let Some(peer) = inner.peers.get_mut(&peer_id) {
                    peer.pending_rpcs.remove(req_id);
                    if peer.pending_approval_id.as_deref() == Some(req_id) {
                        peer.pending_approval_id = None;
                        if let Some(info) = peer.info.as_mut() {
                            info.pending_approval_tool = None;
                        }
                        changed = true;
                    }
                }
                if changed {
                    sync_status_from_peers(&mut inner);
                    Some((inner.status.clone(), inner.sink.clone()))
                } else {
                    None
                }
            } else {
                None
            }
        } else {
            None
        };
        if let Some((snapshot, sink)) = state_update {
            sink.emit_state(&snapshot);
        }
    }
}
