use super::*;

pub(super) fn fail_peer_pending_rpcs(peer: &mut ActivePeer, reason: &str) {
    for (_, tx) in peer.pending_rpcs.drain() {
        let _ = tx.send(Err(reason.to_string()));
    }
    peer.pending_approval_id = None;
    if let Some(info) = peer.info.as_mut() {
        info.pending_approval_tool = None;
    }
}

pub(super) fn fail_all_pending_rpcs(inner: &mut AssistInner, reason: &str) {
    for peer in inner.peers.values_mut() {
        fail_peer_pending_rpcs(peer, reason);
    }
    inner.status.pending_approval_tool = None;
}

/// Synchronize `inner.status.nodes` (sorted ascending by `peer_id`) and backward-compatible v1
/// top-level fields (populated from the first connected node) from `inner.peers`.
pub(super) fn sync_status_from_peers(inner: &mut AssistInner) {
    let mut nodes: Vec<RemoteAssistNodeInfo> = inner
        .peers
        .values()
        .filter_map(|p| p.info.clone())
        .collect();
    nodes.sort_by_key(|n| n.peer_id);

    if let Some(first) = nodes.first() {
        inner.status.sas_code = Some(first.sas_code.clone());
        inner.status.hostname = Some(first.hostname.clone());
        inner.status.os = Some(first.os.clone());
        inner.status.arch = Some(first.arch.clone());
        inner.status.probe_version = Some(first.probe_version.clone());
        inner.status.probe_mode = Some(first.probe_mode.clone());
        inner.status.probe_approve_mode = Some(first.probe_approve_mode.clone());
        inner.status.connected_at_ms = Some(first.connected_at_ms);
        inner.status.pending_approval_tool =
            nodes.iter().find_map(|n| n.pending_approval_tool.clone());

        let mut seen = HashSet::new();
        let mut union_tools = Vec::new();
        for node in &nodes {
            for t in &node.tools {
                if seen.insert(t.name.clone()) {
                    union_tools.push(t.clone());
                }
            }
        }
        inner.status.tools = union_tools;
    } else {
        inner.status.sas_code = None;
        inner.status.hostname = None;
        inner.status.os = None;
        inner.status.arch = None;
        inner.status.probe_version = None;
        inner.status.probe_mode = None;
        inner.status.probe_approve_mode = None;
        inner.status.connected_at_ms = None;
        inner.status.tools.clear();
        inner.status.pending_approval_tool = None;
    }

    inner.status.nodes = nodes;
    // 最后一位允许提案的客户离开后，不把本次权限留给下一位客户。
    if inner.status.nodes.is_empty() {
        inner.revoke_external_share();
    } else if inner.status.external_mcp_proposals && !inner.supports_proposals() {
        let control = inner.status.external_mcp_control;
        if inner.grant_external_access(control, false).is_err() {
            inner.revoke_external_share();
        }
    }
}

pub(super) async fn seal_and_send_peer(
    enc_tx: &TokioMutex<ChannelSender>,
    out_tx: &mpsc::Sender<OutgoingControllerFrame>,
    is_mux: bool,
    peer_id: u32,
    env: &AssistEnvelope,
) -> Result<(), String> {
    let plain = serde_json::to_vec(env).map_err(|e| format!("序列化 E2EE 报文失败：{e}"))?;
    // Hold per-peer sender lock across seal + mpsc enqueue to preserve strict monotonic seq order.
    let mut sender = enc_tx.lock().await;
    let sealed = sender.seal(&plain)?;
    let frame = if is_mux {
        OutgoingControllerFrame::MuxBinary {
            peer_id,
            frame: sealed,
        }
    } else {
        OutgoingControllerFrame::RawBinary(sealed)
    };
    out_tx
        .send(frame)
        .await
        .map_err(|_| "发送 Remote Assist 加密帧失败：会话通道已关闭".to_string())
}

pub(super) fn build_controller_auth_envelope(
    identity: &ControllerIdentity,
    code: &str,
    peer_id: u32,
    ctrl_x25519_b64: &str,
    probe_x25519_b64: &str,
    relay_host: &str,
) -> Result<AssistEnvelope, String> {
    let ts_secs = now_unix_secs();
    let transcript = build_handshake_transcript(
        code,
        peer_id,
        ctrl_x25519_b64,
        probe_x25519_b64,
        relay_host,
        ts_secs,
    )?;
    let signature_b64 = identity.sign(&transcript);
    Ok(AssistEnvelope::ControllerAuth {
        pubkey: identity.public_key_encoded(),
        ts_secs,
        signature_b64,
    })
}

pub(super) struct HelloMeta {
    pub(super) probe_version: String,
    pub(super) hostname: String,
    pub(super) os: String,
    pub(super) arch: String,
    pub(super) mode: ProbeMode,
    pub(super) approve_mode: ApproveMode,
    pub(super) tools: Vec<ToolSpec>,
    pub(super) label: String,
    pub(super) role: String,
    pub(super) db_aliases: Vec<DbAliasInfo>,
    pub(super) log_dirs: Vec<String>,
    pub(super) has_docker: bool,
    pub(super) has_kube: bool,
    pub(super) has_ssh_targets: bool,
}

pub(super) fn build_node_info(
    peer_id: u32,
    sas_code: String,
    hello: HelloMeta,
) -> (RemoteAssistNodeInfo, Vec<ToolSpec>) {
    let effective_label = if hello.label.trim().is_empty() {
        hello.hostname.clone()
    } else {
        hello.label.trim().to_string()
    };
    let effective_role = if hello.role.trim().is_empty() {
        "node".to_string()
    } else {
        hello.role.trim().to_string()
    };
    let tool_infos: Vec<RemoteAssistToolInfo> = hello
        .tools
        .iter()
        .map(|t| RemoteAssistToolInfo {
            name: t.name.clone(),
            description: redact_sensitive(&t.description),
            read_only: t.read_only,
        })
        .collect();
    let db_aliases: Vec<RemoteAssistDbAlias> = hello
        .db_aliases
        .into_iter()
        .map(|d| RemoteAssistDbAlias {
            alias: d.alias,
            engine: d.engine,
        })
        .collect();
    let log_dirs: Vec<String> = hello
        .log_dirs
        .into_iter()
        .map(|d| redact_sensitive(&d))
        .collect();

    let service_servers = hello
        .tools
        .iter()
        .find(|tool| tool.read_only && tool.name == "probe_service_report")
        .and_then(|tool| {
            tool.input_schema
                .pointer("/properties/server/enum")?
                .as_array()
        })
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .take(33)
        .filter(|v| !v.is_empty() && v.len() <= 132)
        .map(str::to_owned)
        .collect();
    let info = RemoteAssistNodeInfo {
        peer_id,
        hostname: hello.hostname,
        label: effective_label,
        role: effective_role,
        os: hello.os,
        arch: hello.arch,
        probe_version: hello.probe_version,
        sas_code,
        probe_mode: hello.mode.as_str().to_string(),
        probe_approve_mode: hello.approve_mode.as_str().to_string(),
        tools: tool_infos,
        db_aliases,
        log_dirs,
        has_docker: hello.has_docker,
        has_kube: hello.has_kube,
        has_ssh_targets: hello.has_ssh_targets,
        service_servers,
        call_count: 0,
        last_rtt_ms: None,
        connected_at_ms: now_unix_ms(),
        pending_approval_tool: None,
    };
    (info, hello.tools)
}

pub(super) type CtrlWsStream = WebSocketStream<MaybeTlsStream<TcpStream>>;
pub(super) type CtrlWsSink = futures_util::stream::SplitSink<CtrlWsStream, Message>;
pub(super) type CtrlWsSource = futures_util::stream::SplitStream<CtrlWsStream>;

pub(super) fn spawn_ws_writer(
    mut ws_tx: CtrlWsSink,
    mut out_rx: mpsc::Receiver<OutgoingControllerFrame>,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut ping = time::interval(WS_PING_INTERVAL);
        ping.tick().await;
        loop {
            tokio::select! {
                maybe_item = out_rx.recv() => {
                    match maybe_item {
                        Some(OutgoingControllerFrame::Text(msg)) => {
                            let Ok(json) = serde_json::to_string(&*msg) else {
                                continue;
                            };
                            if ws_tx.send(Message::text(json)).await.is_err() {
                                break;
                            }
                        }
                        Some(OutgoingControllerFrame::MuxBinary { peer_id, frame }) => {
                            let mux = encode_mux_frame(peer_id, &frame);
                            if ws_tx.send(Message::binary(mux)).await.is_err() {
                                break;
                            }
                        }
                        Some(OutgoingControllerFrame::RawBinary(frame)) => {
                            if ws_tx.send(Message::binary(frame)).await.is_err() {
                                break;
                            }
                        }
                        Some(OutgoingControllerFrame::Pong(payload)) => {
                            if ws_tx.send(Message::Pong(payload)).await.is_err() {
                                break;
                            }
                        }
                        None => break,
                    }
                }
                _ = ping.tick() => {
                    if ws_tx.send(Message::Ping(Bytes::new())).await.is_err() {
                        break;
                    }
                }
            }
        }
        let _ = ws_tx.close().await;
    })
}

pub(super) async fn wait_for_room_created(ws: &mut CtrlWsStream) -> Result<(String, u64), String> {
    time::timeout(HANDSHAKE_TIMEOUT, async {
        loop {
            let next_msg = ws
                .next()
                .await
                .ok_or_else(|| "中继服务器在创建房间前关闭了连接".to_string())?
                .map_err(|e| format!("读取中继响应失败：{e}"))?;

            match next_msg {
                Message::Text(txt) => {
                    let msg: RelayMessage = serde_json::from_str(&txt)
                        .map_err(|e| format!("解析中继控制帧失败：{e}"))?;
                    match msg {
                        RelayMessage::RoomCreated {
                            code,
                            expires_in_secs,
                        } => return Ok((code, expires_in_secs)),
                        RelayMessage::RelayError { code, message } => {
                            return Err(format!(
                                "中继服务器拒绝创建房间（{code}）：{}",
                                redact_sensitive(&message)
                            ));
                        }
                        RelayMessage::Ping { ts_ms } => {
                            if let Ok(pong) = serde_json::to_string(&RelayMessage::Pong { ts_ms }) {
                                let _ = ws.send(Message::text(pong)).await;
                            }
                        }
                        RelayMessage::Close { reason } => {
                            return Err(format!(
                                "中继服务器关闭连接：{}",
                                redact_sensitive(&reason)
                            ));
                        }
                        _ => {}
                    }
                }
                Message::Ping(p) => {
                    let _ = ws.send(Message::Pong(p)).await;
                }
                Message::Pong(_) => {}
                Message::Close(_) => {
                    return Err("中继服务器在创建房间前关闭了连接".to_string());
                }
                _ => {}
            }
        }
    })
    .await
    .map_err(|_| "等待中继服务器返回房间配对码超时（10s）".to_string())?
}

pub(super) enum SessionExit {
    Cancelled,
    Closed(Option<String>),
    Error(String),
}

pub(super) fn finish_session_state(
    state: &Arc<Mutex<AssistInner>>,
    session_id: u64,
    exit: SessionExit,
) {
    let maybe_emit = {
        let Ok(mut inner) = state.lock() else {
            return;
        };
        if inner.session_id != session_id {
            return;
        }
        inner.out_tx = None;
        inner.active = None;
        inner.revoke_external_share();
        match exit {
            SessionExit::Cancelled => {
                fail_all_pending_rpcs(&mut inner, "Remote Assist 会话已主动断开");
                inner.peers.clear();
                inner.status = RemoteAssistStatus::idle(
                    inner.local_approve,
                    inner.controller_identity.as_ref(),
                );
                Some((inner.status.clone(), inner.sink.clone()))
            }
            SessionExit::Closed(reason) => {
                let fail_msg = reason
                    .clone()
                    .unwrap_or_else(|| "Remote Assist 会话已关闭".to_string());
                fail_all_pending_rpcs(&mut inner, &fail_msg);
                inner.peers.clear();
                sync_status_from_peers(&mut inner);
                inner.status.state = "closed".to_string();
                inner.status.last_error = reason;
                Some((inner.status.clone(), inner.sink.clone()))
            }
            SessionExit::Error(err) => {
                fail_all_pending_rpcs(&mut inner, &err);
                inner.peers.clear();
                sync_status_from_peers(&mut inner);
                inner.status.state = "error".to_string();
                inner.status.last_error = Some(err);
                Some((inner.status.clone(), inner.sink.clone()))
            }
        }
    };
    if let Some((snapshot, sink)) = maybe_emit {
        sink.emit_state(&snapshot);
    }
}

pub(super) fn remove_cluster_peer(
    state: &Arc<Mutex<AssistInner>>,
    session_id: u64,
    peer_id: u32,
    reason: &str,
) -> Option<Arc<TokioMutex<ChannelSender>>> {
    let (removed_enc, maybe_emit) = {
        let Ok(mut inner) = state.lock() else {
            return None;
        };
        if inner.session_id != session_id {
            return None;
        }
        let mut peer = inner.peers.remove(&peer_id)?;
        let had_info = peer.info.is_some();
        fail_peer_pending_rpcs(&mut peer, reason);
        sync_status_from_peers(&mut inner);
        if inner.status.nodes.is_empty() && inner.status.state == "connected" {
            inner.status.state = "waiting".to_string();
        }
        let emit = if had_info {
            Some((inner.status.clone(), inner.sink.clone()))
        } else {
            None
        };
        (Some(peer.enc_tx), emit)
    };
    if let Some((snapshot, sink)) = maybe_emit {
        sink.emit_state(&snapshot);
    }
    removed_enc
}

pub(super) fn dispatch_rpc_response(
    state: &Arc<Mutex<AssistInner>>,
    session_id: u64,
    peer_id: u32,
    id: String,
    result: ToolCallResult,
) {
    let maybe_emit = if let Ok(mut inner) = state.lock() {
        if inner.session_id == session_id {
            let mut cleared_approval = false;
            if let Some(peer) = inner.peers.get_mut(&peer_id) {
                if let Some(tx) = peer.pending_rpcs.remove(&id) {
                    let _ = tx.send(Ok(result));
                }
                if peer.pending_approval_id.as_deref() == Some(id.as_str()) {
                    peer.pending_approval_id = None;
                    if let Some(info) = peer.info.as_mut() {
                        info.pending_approval_tool = None;
                    }
                    cleared_approval = true;
                }
            }
            if cleared_approval {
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
    if let Some((snapshot, sink)) = maybe_emit {
        sink.emit_state(&snapshot);
    }
}

pub(super) fn dispatch_approval_notice(
    state: &Arc<Mutex<AssistInner>>,
    session_id: u64,
    peer_id: u32,
    id: String,
    tool: String,
    status: String,
    detail: String,
) {
    let maybe_emit = if let Ok(mut inner) = state.lock() {
        if inner.session_id == session_id {
            let mut label = None;
            if let Some(peer) = inner.peers.get_mut(&peer_id) {
                label = peer.info.as_ref().map(|i| i.label.clone());
                if status == "pending" {
                    peer.pending_approval_id = Some(id.clone());
                    if let Some(info) = peer.info.as_mut() {
                        info.pending_approval_tool = Some(tool.clone());
                    }
                } else if peer.pending_approval_id.as_deref() == Some(id.as_str())
                    || peer
                        .info
                        .as_ref()
                        .and_then(|i| i.pending_approval_tool.as_deref())
                        == Some(tool.as_str())
                {
                    peer.pending_approval_id = None;
                    if let Some(info) = peer.info.as_mut() {
                        info.pending_approval_tool = None;
                    }
                }
            }
            sync_status_from_peers(&mut inner);
            let payload = RemoteAssistApprovalPayload {
                id,
                tool,
                status,
                detail: redact_sensitive(&detail),
                peer_id: Some(peer_id),
                label,
            };
            Some((inner.status.clone(), inner.sink.clone(), payload))
        } else {
            None
        }
    } else {
        None
    };
    if let Some((snapshot, sink, payload)) = maybe_emit {
        sink.emit_state(&snapshot);
        sink.emit_approval(&payload);
    }
}

pub(super) async fn send_goodbye_to_remaining_peers(
    state: &Arc<Mutex<AssistInner>>,
    session_id: u64,
    out_tx: &mpsc::Sender<OutgoingControllerFrame>,
    is_mux: bool,
    reason: &str,
) {
    let peers_enc: Vec<(u32, Arc<TokioMutex<ChannelSender>>)> = {
        let Ok(inner) = state.lock() else {
            return;
        };
        if inner.session_id != session_id {
            return;
        }
        inner
            .peers
            .iter()
            .map(|(&pid, p)| (pid, Arc::clone(&p.enc_tx)))
            .collect()
    };
    if peers_enc.is_empty() {
        return;
    }
    let goodbye = AssistEnvelope::Goodbye {
        reason: reason.to_string(),
    };
    let sends = peers_enc
        .iter()
        .map(|(pid, enc_tx)| seal_and_send_peer(enc_tx, out_tx, is_mux, *pid, &goodbye));
    let _ = time::timeout(Duration::from_millis(800), join_all(sends)).await;
}
