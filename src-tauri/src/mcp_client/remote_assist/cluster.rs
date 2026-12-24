use super::*;

pub(super) struct ClusterSessionArgs {
    pub(super) session_id: u64,
    pub(super) state: Arc<Mutex<AssistInner>>,
    pub(super) ws_rx: CtrlWsSource,
    pub(super) out_tx: mpsc::Sender<OutgoingControllerFrame>,
    pub(super) writer_handle: JoinHandle<()>,
    pub(super) identity: Arc<ControllerIdentity>,
    pub(super) code: String,
    pub(super) relay_host: String,
    pub(super) room_ttl_secs: u64,
    pub(super) cancel_rx: oneshot::Receiver<String>,
}

pub(super) async fn run_cluster_session(args: ClusterSessionArgs) {
    let ClusterSessionArgs {
        session_id,
        state,
        mut ws_rx,
        out_tx,
        writer_handle,
        identity,
        code,
        relay_host,
        room_ttl_secs,
        mut cancel_rx,
    } = args;

    let mut decoders: HashMap<u32, ChannelReceiver> = HashMap::new();
    let mut pending_hello: HashMap<u32, Instant> = HashMap::new();
    let max_mux_bytes = MAX_FRAME_BYTES.saturating_add(MUX_HEADER_LEN);

    let ttl_sleep = time::sleep(Duration::from_secs(room_ttl_secs.max(1)));
    tokio::pin!(ttl_sleep);
    let mut hello_sweep = time::interval(Duration::from_secs(1));
    hello_sweep.tick().await;

    let exit = loop {
        tokio::select! {
            cancel_res = &mut cancel_rx => {
                let reason = cancel_res.unwrap_or_else(|_| "controller_disconnect".to_string());
                send_goodbye_to_remaining_peers(&state, session_id, &out_tx, true, &reason).await;
                let _ = out_tx
                    .send(OutgoingControllerFrame::Text(Box::new(RelayMessage::Close { reason })))
                    .await;
                break SessionExit::Cancelled;
            }
            _ = &mut ttl_sleep => {
                send_goodbye_to_remaining_peers(&state, session_id, &out_tx, true, "ttl_expired").await;
                let _ = out_tx
                    .send(OutgoingControllerFrame::Text(Box::new(RelayMessage::Close {
                        reason: "ttl_expired".to_string(),
                    })))
                    .await;
                break SessionExit::Closed(Some("Remote Assist 集群房间已达有效期（TTL）并自动断开".into()));
            }
            _ = hello_sweep.tick() => {
                let now = Instant::now();
                let expired: Vec<u32> = pending_hello
                    .iter()
                    .filter(|(_, dl)| **dl <= now)
                    .map(|(&pid, _)| pid)
                    .collect();
                for pid in expired {
                    pending_hello.remove(&pid);
                    decoders.remove(&pid);
                    if let Some(enc_tx) = remove_cluster_peer(&state, session_id, pid, "等待远端 Hello 超时") {
                        let _ = seal_and_send_peer(
                            &enc_tx,
                            &out_tx,
                            true,
                            pid,
                            &AssistEnvelope::Goodbye {
                                reason: "hello_timeout".to_string(),
                            },
                        )
                        .await;
                    }
                    let _ = out_tx
                        .send(OutgoingControllerFrame::Text(Box::new(RelayMessage::KickPeer {
                            peer_id: pid,
                        })))
                        .await;
                }
            }
            maybe_msg = ws_rx.next() => {
                let Some(msg_res) = maybe_msg else {
                    break SessionExit::Closed(Some("Remote Assist 中继连接已断开".into()));
                };
                let msg = match msg_res {
                    Ok(m) => m,
                    Err(e) => {
                        break SessionExit::Error(format!("Remote Assist 集群连接读取失败：{e}"));
                    }
                };
                match msg {
                    Message::Text(txt) => {
                        let Ok(relay_msg) = serde_json::from_str::<RelayMessage>(&txt) else {
                            continue;
                        };
                        match relay_msg {
                            RelayMessage::PeerJoining {
                                peer_id,
                                probe_pubkey_b64,
                            } => {
                                let kp = match EphemeralKeypair::generate() {
                                    Ok(k) => k,
                                    Err(_) => {
                                        let _ = out_tx
                                            .send(OutgoingControllerFrame::Text(Box::new(
                                                RelayMessage::KickPeer { peer_id },
                                            )))
                                            .await;
                                        continue;
                                    }
                                };
                                let fresh_ctrl_pub = kp.public_key_b64();
                                let channel = match kp.derive_channel_for_peer(
                                    Role::Controller,
                                    &probe_pubkey_b64,
                                    &code,
                                    Some(peer_id),
                                ) {
                                    Ok(ch) => ch,
                                    Err(_) => {
                                        let _ = out_tx
                                            .send(OutgoingControllerFrame::Text(Box::new(
                                                RelayMessage::KickPeer { peer_id },
                                            )))
                                            .await;
                                        continue;
                                    }
                                };
                                let auth_env = match build_controller_auth_envelope(
                                    &identity,
                                    &code,
                                    peer_id,
                                    &fresh_ctrl_pub,
                                    &probe_pubkey_b64,
                                    &relay_host,
                                ) {
                                    Ok(env) => env,
                                    Err(_) => {
                                        let _ = out_tx
                                            .send(OutgoingControllerFrame::Text(Box::new(
                                                RelayMessage::KickPeer { peer_id },
                                            )))
                                            .await;
                                        continue;
                                    }
                                };

                                if out_tx
                                    .send(OutgoingControllerFrame::Text(Box::new(
                                        RelayMessage::PeerAccept {
                                            peer_id,
                                            controller_pubkey_b64: fresh_ctrl_pub,
                                        },
                                    )))
                                    .await
                                    .is_err()
                                {
                                    break SessionExit::Closed(Some("Remote Assist 中继写入通道已关闭".into()));
                                }

                                let sas_code = channel.sas_code().to_string();
                                let (enc_tx, dec_rx) = channel.split();
                                let enc_tx = Arc::new(TokioMutex::new(enc_tx));

                                if seal_and_send_peer(&enc_tx, &out_tx, true, peer_id, &auth_env)
                                    .await
                                    .is_err()
                                {
                                    break SessionExit::Closed(Some("Remote Assist 中继写入通道已关闭".into()));
                                }

                                decoders.insert(peer_id, dec_rx);
                                pending_hello.insert(peer_id, Instant::now() + HANDSHAKE_TIMEOUT);

                                if let Ok(mut inner) = state.lock() {
                                    if inner.session_id == session_id {
                                        inner.peers.insert(
                                            peer_id,
                                            ActivePeer {
                                                sas_code,
                                                enc_tx,
                                                info: None,
                                                tool_specs: Vec::new(),
                                                pending_rpcs: HashMap::new(),
                                                pending_approval_id: None,
                                            },
                                        );
                                    }
                                }
                            }
                            RelayMessage::PeerLeft { peer_id, reason } => {
                                decoders.remove(&peer_id);
                                pending_hello.remove(&peer_id);
                                let msg = if reason.trim().is_empty() {
                                    "远端探测节点已断开".to_string()
                                } else {
                                    format!("远端探测节点已断开：{}", redact_sensitive(&reason))
                                };
                                let _ = remove_cluster_peer(&state, session_id, peer_id, &msg);
                            }
                            RelayMessage::Ping { ts_ms } => {
                                let _ = out_tx
                                    .send(OutgoingControllerFrame::Text(Box::new(
                                        RelayMessage::Pong { ts_ms },
                                    )))
                                    .await;
                            }
                            RelayMessage::RelayError {
                                code: err_code,
                                message,
                            } => {
                                let detail = format!(
                                    "中继服务器错误（{err_code}）：{}",
                                    redact_sensitive(&message)
                                );
                                if matches!(err_code.as_str(), "room_expired" | "room_destroyed") {
                                    break SessionExit::Closed(Some(detail));
                                }
                                break SessionExit::Error(detail);
                            }
                            RelayMessage::Close { reason } => {
                                let detail = if reason.trim().is_empty() {
                                    None
                                } else {
                                    Some(redact_sensitive(&reason))
                                };
                                break SessionExit::Closed(detail);
                            }
                            _ => {}
                        }
                    }
                    Message::Binary(mux_frame) => {
                        if mux_frame.len() > max_mux_bytes {
                            break SessionExit::Error("收到超出限制的集群复用数据帧".into());
                        }
                        let Ok((peer_id, ciphertext)) = decode_mux_frame(&mux_frame) else {
                            continue;
                        };
                        let Some(dec_rx) = decoders.get_mut(&peer_id) else {
                            continue;
                        };
                        let plain = match dec_rx.open(ciphertext) {
                            Ok(p) => p,
                            Err(_) => {
                                decoders.remove(&peer_id);
                                pending_hello.remove(&peer_id);
                                if let Some(enc_tx) = remove_cluster_peer(
                                    &state,
                                    session_id,
                                    peer_id,
                                    "节点 E2EE 数据帧解密失败",
                                ) {
                                    let _ = seal_and_send_peer(
                                        &enc_tx,
                                        &out_tx,
                                        true,
                                        peer_id,
                                        &AssistEnvelope::Goodbye {
                                            reason: "crypto_error".to_string(),
                                        },
                                    )
                                    .await;
                                }
                                let _ = out_tx
                                    .send(OutgoingControllerFrame::Text(Box::new(
                                        RelayMessage::KickPeer { peer_id },
                                    )))
                                    .await;
                                continue;
                            }
                        };
                        let Ok(env) = serde_json::from_slice::<AssistEnvelope>(&plain) else {
                            continue;
                        };
                        match env {
                            AssistEnvelope::Hello {
                                protocol_version,
                                probe_version,
                                hostname,
                                os,
                                arch,
                                mode,
                                approve_mode,
                                ttl_secs: _,
                                tools,
                                label,
                                role,
                                db_aliases,
                                log_dirs,
                                has_docker,
                                has_kube,
                                has_ssh_targets,
                            } => {
                                pending_hello.remove(&peer_id);
                                if protocol_version != PROTOCOL_VERSION {
                                    decoders.remove(&peer_id);
                                    if let Some(enc_tx) = remove_cluster_peer(
                                        &state,
                                        session_id,
                                        peer_id,
                                        "远端探测节点协议版本不兼容",
                                    ) {
                                        let _ = seal_and_send_peer(
                                            &enc_tx,
                                            &out_tx,
                                            true,
                                            peer_id,
                                            &AssistEnvelope::Goodbye {
                                                reason: "protocol_version_mismatch".to_string(),
                                            },
                                        )
                                        .await;
                                    }
                                    let _ = out_tx
                                        .send(OutgoingControllerFrame::Text(Box::new(
                                            RelayMessage::KickPeer { peer_id },
                                        )))
                                        .await;
                                    continue;
                                }

                                let hello_meta = HelloMeta {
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
                                };
                                let maybe_emit = if let Ok(mut inner) = state.lock() {
                                    if inner.session_id == session_id {
                                        if let Some(peer) = inner.peers.get_mut(&peer_id) {
                                            let sas_code = peer.sas_code.clone();
                                            let (info, specs) =
                                                build_node_info(peer_id, sas_code, hello_meta);
                                            peer.info = Some(info);
                                            peer.tool_specs = specs;
                                            sync_status_from_peers(&mut inner);
                                            inner.status.state = "connected".to_string();
                                            inner.status.last_error = None;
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
                                decoders.remove(&peer_id);
                                pending_hello.remove(&peer_id);
                                let msg = if reason.trim().is_empty() {
                                    "远端探测节点已断开".to_string()
                                } else {
                                    format!("远端探测节点已断开：{}", redact_sensitive(&reason))
                                };
                                let _ = remove_cluster_peer(&state, session_id, peer_id, &msg);
                            }
                            _ => {}
                        }
                    }
                    Message::Ping(p) => {
                        let _ = out_tx.send(OutgoingControllerFrame::Pong(p)).await;
                    }
                    Message::Pong(_) | Message::Frame(_) => {}
                    Message::Close(_) => {
                        break SessionExit::Closed(Some("Remote Assist 中继已关闭连接".into()));
                    }
                }
            }
        }
    };

    drop(out_tx);
    let _ = time::timeout(Duration::from_secs(2), writer_handle).await;
    finish_session_state(&state, session_id, exit);
}
