use super::*;

pub(super) struct SingleSessionArgs {
    pub(super) session_id: u64,
    pub(super) state: Arc<Mutex<AssistInner>>,
    pub(super) ws: CtrlWsStream,
    pub(super) keypair: EphemeralKeypair,
    pub(super) ctrl_pub_b64: String,
    pub(super) identity: Arc<ControllerIdentity>,
    pub(super) code: String,
    pub(super) relay_host: String,
    pub(super) ttl_secs: u64,
    pub(super) join_expires_in_secs: u64,
    pub(super) cancel_rx: oneshot::Receiver<String>,
}

pub(super) async fn run_single_session(args: SingleSessionArgs) {
    let SingleSessionArgs {
        session_id,
        state,
        mut ws,
        keypair,
        ctrl_pub_b64,
        identity,
        code,
        relay_host,
        ttl_secs,
        join_expires_in_secs,
        mut cancel_rx,
    } = args;

    // 1. Wait for RelayMessage::PeerJoined while keeping the socket alive and responsive.
    let join_deadline = time::sleep(Duration::from_secs(
        join_expires_in_secs.saturating_add(5).max(1),
    ));
    tokio::pin!(join_deadline);
    let mut wait_ping = time::interval(WS_PING_INTERVAL);
    wait_ping.tick().await;

    let (peer_pubkey_b64, joined_peer_id) = loop {
        tokio::select! {
            cancel_res = &mut cancel_rx => {
                let reason = cancel_res.unwrap_or_else(|_| "controller_disconnect".to_string());
                if let Ok(close_json) = serde_json::to_string(&RelayMessage::Close { reason }) {
                    let _ = ws.send(Message::text(close_json)).await;
                }
                let _ = ws.close(None).await;
                finish_session_state(&state, session_id, SessionExit::Cancelled);
                return;
            }
            _ = &mut join_deadline => {
                let _ = ws.close(None).await;
                finish_session_state(
                    &state,
                    session_id,
                    SessionExit::Closed(Some("配对码已过期，等待远端探测节点接入超时".into())),
                );
                return;
            }
            _ = wait_ping.tick() => {
                if ws.send(Message::Ping(Bytes::new())).await.is_err() {
                    finish_session_state(
                        &state,
                        session_id,
                        SessionExit::Closed(Some("等待接入期间与中继服务器连接中断".into())),
                    );
                    return;
                }
            }
            maybe_msg = ws.next() => {
                match maybe_msg {
                    Some(Ok(Message::Text(txt))) => {
                        match serde_json::from_str::<RelayMessage>(&txt) {
                            Ok(RelayMessage::PeerJoined { peer_pubkey_b64, peer_id }) => {
                                break (peer_pubkey_b64, peer_id);
                            }
                            Ok(RelayMessage::RelayError { code: err_code, message }) => {
                                let msg = format!(
                                    "中继服务器错误（{err_code}）：{}",
                                    redact_sensitive(&message)
                                );
                                let exit = if matches!(err_code.as_str(), "room_expired" | "room_destroyed") {
                                    SessionExit::Closed(Some(msg))
                                } else {
                                    SessionExit::Error(msg)
                                };
                                let _ = ws.close(None).await;
                                finish_session_state(&state, session_id, exit);
                                return;
                            }
                            Ok(RelayMessage::Ping { ts_ms }) => {
                                if let Ok(pong) = serde_json::to_string(&RelayMessage::Pong { ts_ms }) {
                                    let _ = ws.send(Message::text(pong)).await;
                                }
                            }
                            Ok(RelayMessage::Close { reason }) => {
                                let detail = if reason.trim().is_empty() {
                                    None
                                } else {
                                    Some(redact_sensitive(&reason))
                                };
                                let _ = ws.close(None).await;
                                finish_session_state(&state, session_id, SessionExit::Closed(detail));
                                return;
                            }
                            _ => {}
                        }
                    }
                    Some(Ok(Message::Ping(p))) => {
                        if ws.send(Message::Pong(p)).await.is_err() {
                            finish_session_state(
                                &state,
                                session_id,
                                SessionExit::Closed(Some("中继连接已关闭".into())),
                            );
                            return;
                        }
                    }
                    Some(Ok(Message::Pong(_))) => {}
                    Some(Ok(Message::Close(_))) | None => {
                        finish_session_state(
                            &state,
                            session_id,
                            SessionExit::Closed(Some("中继服务器关闭了等待房间连接".into())),
                        );
                        return;
                    }
                    Some(Err(e)) => {
                        finish_session_state(
                            &state,
                            session_id,
                            SessionExit::Error(format!("等待接入时连接异常：{e}")),
                        );
                        return;
                    }
                    _ => {}
                }
            }
        }
    };

    let peer_id = joined_peer_id.unwrap_or(0);

    // 2. Derive E2EE channel (X25519 + HKDF-SHA256 + directional AES-256-GCM).
    let channel = match keypair.derive_channel_for_peer(
        Role::Controller,
        &peer_pubkey_b64,
        &code,
        joined_peer_id,
    ) {
        Ok(ch) => ch,
        Err(e) => {
            let _ = ws.close(None).await;
            finish_session_state(
                &state,
                session_id,
                SessionExit::Error(format!("E2EE 密钥协商失败：{e}")),
            );
            return;
        }
    };
    let sas_code = channel.sas_code().to_string();

    // 3. Split full-duplex channel & WS stream; spawn dedicated writer; immediately send ControllerAuth.
    let (enc_tx, mut dec_rx) = channel.split();
    let enc_tx = Arc::new(TokioMutex::new(enc_tx));
    let (ws_tx, mut ws_rx) = ws.split();
    let (out_tx, out_rx) = mpsc::channel::<OutgoingControllerFrame>(64);
    let writer_handle = spawn_ws_writer(ws_tx, out_rx);

    // Register peer + out_tx immediately so disconnect() can send Goodbye even during Hello wait.
    if let Ok(mut inner) = state.lock() {
        if inner.session_id == session_id {
            inner.out_tx = Some(out_tx.clone());
            inner.peers.insert(
                peer_id,
                ActivePeer {
                    sas_code: sas_code.clone(),
                    enc_tx: Arc::clone(&enc_tx),
                    info: None,
                    tool_specs: Vec::new(),
                    pending_rpcs: HashMap::new(),
                    pending_approval_id: None,
                },
            );
        }
    }

    match build_controller_auth_envelope(
        &identity,
        &code,
        peer_id,
        &ctrl_pub_b64,
        &peer_pubkey_b64,
        &relay_host,
    ) {
        Ok(auth_env) => {
            if let Err(e) = seal_and_send_peer(&enc_tx, &out_tx, false, peer_id, &auth_env).await {
                drop(out_tx);
                let _ = time::timeout(Duration::from_secs(2), writer_handle).await;
                finish_session_state(&state, session_id, SessionExit::Error(e));
                return;
            }
        }
        Err(e) => {
            drop(out_tx);
            let _ = time::timeout(Duration::from_secs(2), writer_handle).await;
            finish_session_state(
                &state,
                session_id,
                SessionExit::Error(format!("构造 ControllerAuth 失败：{e}")),
            );
            return;
        }
    }

    // 4. Wait up to 10s for first encrypted frame `AssistEnvelope::Hello`.
    let hello_deadline = time::sleep(HANDSHAKE_TIMEOUT);
    tokio::pin!(hello_deadline);

    let (hello_meta, probe_ttl_secs) = loop {
        tokio::select! {
            cancel_res = &mut cancel_rx => {
                let reason = cancel_res.unwrap_or_else(|_| "controller_disconnect".to_string());
                send_goodbye_to_remaining_peers(&state, session_id, &out_tx, false, &reason).await;
                drop(out_tx);
                let _ = time::timeout(Duration::from_secs(2), writer_handle).await;
                finish_session_state(&state, session_id, SessionExit::Cancelled);
                return;
            }
            _ = &mut hello_deadline => {
                let _ = seal_and_send_peer(
                    &enc_tx,
                    &out_tx,
                    false,
                    peer_id,
                    &AssistEnvelope::Goodbye {
                        reason: "hello_timeout".to_string(),
                    },
                )
                .await;
                drop(out_tx);
                let _ = time::timeout(Duration::from_secs(2), writer_handle).await;
                finish_session_state(
                    &state,
                    session_id,
                    SessionExit::Error("等待远端探测节点发送 E2EE Hello 超时（10s）".into()),
                );
                return;
            }
            maybe_msg = ws_rx.next() => {
                match maybe_msg {
                    Some(Ok(Message::Binary(frame))) => {
                        if frame.len() > MAX_FRAME_BYTES {
                            drop(out_tx);
                            let _ = time::timeout(Duration::from_secs(2), writer_handle).await;
                            finish_session_state(
                                &state,
                                session_id,
                                SessionExit::Error("远端 Hello 帧超出最大限制".into()),
                            );
                            return;
                        }
                        let plain = match dec_rx.open(&frame) {
                            Ok(p) => p,
                            Err(e) => {
                                drop(out_tx);
                                let _ = time::timeout(Duration::from_secs(2), writer_handle).await;
                                finish_session_state(
                                    &state,
                                    session_id,
                                    SessionExit::Error(format!("E2EE Hello 解密验证失败：{e}")),
                                );
                                return;
                            }
                        };
                        match serde_json::from_slice::<AssistEnvelope>(&plain) {
                            Ok(AssistEnvelope::Hello {
                                protocol_version,
                                probe_version,
                                hostname,
                                os,
                                arch,
                                mode,
                                approve_mode,
                                ttl_secs: probe_ttl_secs,
                                tools,
                                label,
                                role,
                                db_aliases,
                                log_dirs,
                                has_docker,
                                has_kube,
                                has_ssh_targets,
                            }) => {
                                if protocol_version != PROTOCOL_VERSION {
                                    let _ = seal_and_send_peer(
                                        &enc_tx,
                                        &out_tx,
                                        false,
                                        peer_id,
                                        &AssistEnvelope::Goodbye {
                                            reason: "protocol_version_mismatch".to_string(),
                                        },
                                    )
                                    .await;
                                    drop(out_tx);
                                    let _ = time::timeout(Duration::from_secs(2), writer_handle).await;
                                    finish_session_state(
                                        &state,
                                        session_id,
                                        SessionExit::Error(format!(
                                            "远端探测节点协议版本不兼容：远端 v{protocol_version}，本地 v{PROTOCOL_VERSION}"
                                        )),
                                    );
                                    return;
                                }
                                break (
                                    HelloMeta {
                                        probe_version,
                                        hostname,
                                        os,
                                        arch,
                                        mode,
                                        approve_mode,
                                        tools,
                                        label,
                                        role,
                                        db_aliases,
                                        log_dirs,
                                        has_docker,
                                        has_kube,
                                        has_ssh_targets,
                                    },
                                    probe_ttl_secs,
                                );
                            }
                            Ok(AssistEnvelope::Goodbye { reason }) => {
                                drop(out_tx);
                                let _ = time::timeout(Duration::from_secs(2), writer_handle).await;
                                finish_session_state(
                                    &state,
                                    session_id,
                                    SessionExit::Closed(Some(format!(
                                        "远端探测节点在握手阶段断开：{}",
                                        redact_sensitive(&reason)
                                    ))),
                                );
                                return;
                            }
                            Ok(_) => {
                                drop(out_tx);
                                let _ = time::timeout(Duration::from_secs(2), writer_handle).await;
                                finish_session_state(
                                    &state,
                                    session_id,
                                    SessionExit::Error("远端首帧并非预期的 Hello 报文".into()),
                                );
                                return;
                            }
                            Err(e) => {
                                drop(out_tx);
                                let _ = time::timeout(Duration::from_secs(2), writer_handle).await;
                                finish_session_state(
                                    &state,
                                    session_id,
                                    SessionExit::Error(format!("解析远端 Hello 报文失败：{e}")),
                                );
                                return;
                            }
                        }
                    }
                    Some(Ok(Message::Ping(p))) => {
                        let _ = out_tx.send(OutgoingControllerFrame::Pong(p)).await;
                    }
                    Some(Ok(Message::Pong(_))) => {}
                    Some(Ok(Message::Close(_))) | None => {
                        drop(out_tx);
                        let _ = time::timeout(Duration::from_secs(2), writer_handle).await;
                        finish_session_state(
                            &state,
                            session_id,
                            SessionExit::Closed(Some("远端在发送 Hello 前关闭了连接".into())),
                        );
                        return;
                    }
                    Some(Err(e)) => {
                        drop(out_tx);
                        let _ = time::timeout(Duration::from_secs(2), writer_handle).await;
                        finish_session_state(
                            &state,
                            session_id,
                            SessionExit::Error(format!("等待 Hello 期间连接异常：{e}")),
                        );
                        return;
                    }
                    _ => {}
                }
            }
        }
    };

    let (node_info, tool_specs) = build_node_info(peer_id, sas_code, hello_meta);
    let connected_at = node_info.connected_at_ms;
    let effective_ttl = if probe_ttl_secs > 0 {
        ttl_secs.min(probe_ttl_secs)
    } else {
        ttl_secs
    };
    let expires_at = connected_at + (effective_ttl as i64).saturating_mul(1000);

    enum ConnectedTransition {
        Connected(Box<RemoteAssistStatus>, EventSink),
        Superseded,
        Poisoned,
    }
    let transition = match state.lock() {
        Err(_) => ConnectedTransition::Poisoned,
        Ok(mut inner) => {
            if inner.session_id != session_id {
                ConnectedTransition::Superseded
            } else {
                if let Some(peer) = inner.peers.get_mut(&peer_id) {
                    peer.info = Some(node_info);
                    peer.tool_specs = tool_specs;
                }
                inner.status.state = "connected".to_string();
                inner.status.ttl_secs = effective_ttl;
                inner.status.expires_at_ms = Some(expires_at);
                inner.status.last_error = None;
                sync_status_from_peers(&mut inner);
                ConnectedTransition::Connected(Box::new(inner.status.clone()), inner.sink.clone())
            }
        }
    };
    match transition {
        ConnectedTransition::Connected(snapshot, sink) => {
            sink.emit_state(&snapshot);
        }
        ConnectedTransition::Superseded => {
            let _ = seal_and_send_peer(
                &enc_tx,
                &out_tx,
                false,
                peer_id,
                &AssistEnvelope::Goodbye {
                    reason: "superseded".to_string(),
                },
            )
            .await;
            drop(out_tx);
            let _ = time::timeout(Duration::from_secs(2), writer_handle).await;
            return;
        }
        ConnectedTransition::Poisoned => {
            drop(out_tx);
            let _ = time::timeout(Duration::from_secs(2), writer_handle).await;
            return;
        }
    }

    // 5. Active full-duplex encrypted read loop until Goodbye, cancel, TTL expiry, or WS close.
    let ttl_sleep = time::sleep(Duration::from_secs(effective_ttl.max(1)));
    tokio::pin!(ttl_sleep);

    let exit = loop {
        tokio::select! {
            cancel_res = &mut cancel_rx => {
                let reason = cancel_res.unwrap_or_else(|_| "controller_disconnect".to_string());
                send_goodbye_to_remaining_peers(&state, session_id, &out_tx, false, &reason).await;
                break SessionExit::Cancelled;
            }
            _ = &mut ttl_sleep => {
                send_goodbye_to_remaining_peers(&state, session_id, &out_tx, false, "ttl_expired").await;
                break SessionExit::Closed(Some("Remote Assist 会话已达有效期（TTL）并自动断开".into()));
            }
            maybe_msg = ws_rx.next() => {
                let Some(msg_res) = maybe_msg else {
                    break SessionExit::Closed(Some("Remote Assist 远端连接已断开".into()));
                };
                let msg = match msg_res {
                    Ok(m) => m,
                    Err(e) => {
                        break SessionExit::Error(format!("Remote Assist 连接读取失败：{e}"));
                    }
                };
                match msg {
                    Message::Binary(frame) => {
                        if frame.len() > MAX_FRAME_BYTES {
                            let _ = seal_and_send_peer(
                                &enc_tx,
                                &out_tx,
                                false,
                                peer_id,
                                &AssistEnvelope::Goodbye {
                                    reason: "oversized_frame".to_string(),
                                },
                            )
                            .await;
                            break SessionExit::Error("收到超出限制的加密数据帧".into());
                        }
                        let plain = match dec_rx.open(&frame) {
                            Ok(p) => p,
                            Err(e) => {
                                let _ = seal_and_send_peer(
                                    &enc_tx,
                                    &out_tx,
                                    false,
                                    peer_id,
                                    &AssistEnvelope::Goodbye {
                                        reason: "crypto_error".to_string(),
                                    },
                                )
                                .await;
                                break SessionExit::Error(format!("E2EE 数据帧解密失败：{e}"));
                            }
                        };
                        let Ok(env) = serde_json::from_slice::<AssistEnvelope>(&plain) else {
                            continue;
                        };
                        match env {
                            AssistEnvelope::RpcResponse { id, result } => {
                                dispatch_rpc_response(&state, session_id, peer_id, id, result);
                            }
                            AssistEnvelope::ApprovalNotice {
                                id,
                                tool,
                                status,
                                detail,
                            } => {
                                dispatch_approval_notice(
                                    &state, session_id, peer_id, id, tool, status, detail,
                                );
                            }
                            AssistEnvelope::Goodbye { reason } => {
                                let detail = if reason.trim().is_empty() {
                                    None
                                } else {
                                    Some(format!(
                                        "远端探测节点已断开：{}",
                                        redact_sensitive(&reason)
                                    ))
                                };
                                break SessionExit::Closed(detail);
                            }
                            _ => {}
                        }
                    }
                    Message::Ping(p) => {
                        let _ = out_tx.send(OutgoingControllerFrame::Pong(p)).await;
                    }
                    Message::Pong(_) => {}
                    Message::Close(_) => {
                        break SessionExit::Closed(Some("Remote Assist 远端已关闭连接".into()));
                    }
                    Message::Text(_) | Message::Frame(_) => {}
                }
            }
        }
    };

    drop(out_tx);
    let _ = time::timeout(Duration::from_secs(2), writer_handle).await;
    finish_session_state(&state, session_id, exit);
}
