use super::*;

impl RemoteAssistManager {
    /// Update Conch's local approval policy (`none`, `readonly-auto`, `every`).
    pub async fn set_local_approve_mode(
        &self,
        app: Option<tauri::AppHandle>,
        mode: &str,
    ) -> Result<RemoteAssistStatus, String> {
        let parsed = mode.parse::<ApproveMode>()?;
        let (snapshot, sink) = {
            let mut inner = self.state.lock().map_err(|e| e.to_string())?;
            if app.is_some() {
                inner.sink = EventSink::from_app(app);
            }
            if parsed == ApproveMode::Every {
                // 切回只读免批时，外部 AI 必须由操作员重新授权。
                inner.revoke_external_share();
            }
            inner.local_approve = parsed;
            inner.status.local_approve_mode = parsed.as_str().to_string();
            (inner.status.clone(), inner.sink.clone())
        };
        sink.emit_state(&snapshot);
        Ok(snapshot)
    }

    /// Create a new Remote Assist relay room (multi-probe cluster by default, or single-probe
    /// legacy mode when `allow_multi_probe == false`) and begin waiting for probes to join.
    /// Disconnects any existing active session cleanly first.
    pub async fn create_session(
        &self,
        app: Option<tauri::AppHandle>,
        input: RemoteAssistCreateInput,
    ) -> Result<RemoteAssistStatus, String> {
        let _guard = self.lifecycle_lock.lock().await;

        let parsed_url = validate_assist_relay_url(&input.relay_url, input.allow_insecure_ws)?;
        let relay_host = parsed_url.host_str().unwrap_or("").to_string();
        let local_approve = match input
            .local_approve_mode
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(m) => m.parse::<ApproveMode>()?,
            None => self.state.lock().map_err(|e| e.to_string())?.local_approve,
        };
        let ttl_secs = if input.ttl_secs == 0 {
            DEFAULT_TTL_SECS
        } else {
            input.ttl_secs.min(MAX_TTL_SECS)
        };
        let allow_multi_probe = input.allow_multi_probe;
        let max_peers = input.max_peers.clamp(1, HARD_MAX_PEERS);

        check_relay_dns_ssrf(&parsed_url).await?;
        // Dial our own relay through loopback, but retain the advertised hostname in
        // the signed handshake and invitation so the customer's identity binding agrees.
        let controller_url = {
            let relay = self.local_relay.lock().await;
            relay
                .as_ref()
                .filter(|running| !running.handle.is_finished())
                .and_then(|running| running.status.controller_url(&parsed_url))
                .unwrap_or_else(|| parsed_url.clone())
        };
        let identity = self.ensure_identity().await?;
        let identity_meta = RemoteAssistIdentity {
            public_key: identity.public_key_encoded(),
            fingerprint: identity.fingerprint(),
        };

        // Tear down any previous session cleanly before dialing a new room.
        self.teardown_active_locked(None, false).await;

        ensure_rustls_crypto_provider();
        let ws_max_bytes = MAX_FRAME_BYTES.saturating_add(MUX_HEADER_LEN);
        let ws_cfg = WebSocketConfig::default()
            .write_buffer_size(0)
            .max_message_size(Some(ws_max_bytes))
            .max_frame_size(Some(ws_max_bytes));

        let (mut ws, _) = time::timeout(
            HANDSHAKE_TIMEOUT,
            connect_async_with_config(controller_url.as_str(), Some(ws_cfg), true),
        )
        .await
        .map_err(|_| format!("连接 Remote Assist 中继超时（10s）：{parsed_url}"))?
        .map_err(|e| {
            format!(
                "连接 Remote Assist 中继失败：{}",
                redact_sensitive(&e.to_string())
            )
        })?;

        let keypair = EphemeralKeypair::generate()?;
        let ctrl_pub_b64 = keypair.public_key_b64();
        let auth_ts_secs = now_unix_secs();
        let create_transcript = build_relay_create_transcript(&ctrl_pub_b64, auth_ts_secs);
        let auth_sig_b64 = identity.sign(&create_transcript);

        let auth_token = input
            .auth_token
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let create_msg = RelayMessage::CreateRoom {
            auth_token,
            ttl_secs,
            controller_pubkey_b64: ctrl_pub_b64.clone(),
            allow_multi_probe,
            max_peers: Some(max_peers),
            controller_identity_pub: Some(identity_meta.public_key.clone()),
            auth_ts_secs: Some(auth_ts_secs),
            auth_sig_b64: Some(auth_sig_b64),
        };
        let create_json = serde_json::to_string(&create_msg).map_err(|e| e.to_string())?;
        ws.send(Message::text(create_json))
            .await
            .map_err(|e| format!("发送 CreateRoom 失败：{e}"))?;

        let (code, expires_in_secs) = wait_for_room_created(&mut ws).await?;
        let effective_room_ttl = if allow_multi_probe && expires_in_secs > 0 {
            ttl_secs.min(expires_in_secs)
        } else {
            ttl_secs
        };
        let expires_at_ms = if allow_multi_probe {
            now_unix_ms() + (effective_room_ttl as i64).saturating_mul(1000)
        } else {
            now_unix_ms() + (expires_in_secs as i64).saturating_mul(1000)
        };

        let (cancel_tx, cancel_rx) = oneshot::channel::<String>();
        let sink = EventSink::from_app(app);

        enum SessionTransport {
            Cluster {
                ws_rx: CtrlWsSource,
                out_tx: mpsc::Sender<OutgoingControllerFrame>,
                writer_handle: JoinHandle<()>,
            },
            Single(Box<CtrlWsStream>),
        }

        // For cluster rooms, split WS immediately so outbound writer is ready right away.
        let transport = if allow_multi_probe {
            let (ws_tx, ws_rx) = ws.split();
            let (out_tx, out_rx) = mpsc::channel::<OutgoingControllerFrame>(256);
            let writer_handle = spawn_ws_writer(ws_tx, out_rx);
            SessionTransport::Cluster {
                ws_rx,
                out_tx,
                writer_handle,
            }
        } else {
            SessionTransport::Single(Box::new(ws))
        };

        let (session_id, waiting_status) = {
            let mut inner = self.state.lock().map_err(|e| e.to_string())?;
            inner.session_id = inner.session_id.wrapping_add(1).max(1);
            let sid = inner.session_id;
            inner.local_approve = local_approve;
            inner.controller_identity = Some(identity_meta.clone());
            inner.is_mux = allow_multi_probe;
            inner.sink = sink.clone();
            fail_all_pending_rpcs(&mut inner, "已切换为新的 Remote Assist 会话");
            inner.peers.clear();
            inner.out_tx = match &transport {
                SessionTransport::Cluster { out_tx, .. } => Some(out_tx.clone()),
                SessionTransport::Single(_) => None,
            };

            let mut st = RemoteAssistStatus::idle(local_approve, Some(&identity_meta));
            st.room_id = sid;
            st.state = "waiting".to_string();
            st.relay_url = parsed_url.to_string();
            st.pairing_code = Some(code.clone());
            st.ttl_secs = effective_room_ttl;
            st.expires_at_ms = Some(expires_at_ms);
            st.allow_multi_probe = allow_multi_probe;
            st.max_peers = max_peers;
            inner.status = st.clone();
            (sid, st)
        };

        let handle = match transport {
            SessionTransport::Cluster {
                ws_rx,
                out_tx,
                writer_handle,
            } => tokio::spawn(run_cluster_session(ClusterSessionArgs {
                session_id,
                state: Arc::clone(&self.state),
                ws_rx,
                out_tx,
                writer_handle,
                identity,
                code,
                relay_host,
                room_ttl_secs: effective_room_ttl,
                cancel_rx,
            })),
            SessionTransport::Single(ws_boxed) => {
                tokio::spawn(run_single_session(SingleSessionArgs {
                    session_id,
                    state: Arc::clone(&self.state),
                    ws: *ws_boxed,
                    keypair,
                    ctrl_pub_b64,
                    identity,
                    code,
                    relay_host,
                    ttl_secs,
                    join_expires_in_secs: expires_in_secs,
                    cancel_rx,
                }))
            }
        };

        {
            let mut inner = self.state.lock().map_err(|e| e.to_string())?;
            if inner.session_id == session_id {
                inner.active = Some(ActiveHandle {
                    cancel_tx: Some(cancel_tx),
                    task_handle: Some(handle),
                });
            } else {
                let _ = cancel_tx.send("superseded".to_string());
            }
        }

        sink.emit_state(&waiting_status);
        Ok(waiting_status)
    }

    /// Gracefully disconnect a single node from the active cluster session.
    pub async fn kick_node(
        &self,
        app: Option<tauri::AppHandle>,
        peer_id: u32,
    ) -> Result<RemoteAssistStatus, String> {
        enum KickPlan {
            DisconnectSingle,
            KickCluster {
                is_mux: bool,
                out_tx: Option<mpsc::Sender<OutgoingControllerFrame>>,
                removed_enc_tx: Arc<TokioMutex<ChannelSender>>,
                snapshot: Box<RemoteAssistStatus>,
                sink: EventSink,
            },
        }

        let plan = {
            let mut inner = self.state.lock().map_err(|e| e.to_string())?;
            if app.is_some() {
                inner.sink = EventSink::from_app(app.clone());
            }
            if !inner.is_mux {
                if inner.peers.contains_key(&peer_id) {
                    KickPlan::DisconnectSingle
                } else {
                    return Err(format!("远端探测节点 #{peer_id} 不存在或已断开"));
                }
            } else {
                let Some(mut peer) = inner.peers.remove(&peer_id) else {
                    return Err(format!("远端探测节点 #{peer_id} 不存在或已断开"));
                };
                fail_peer_pending_rpcs(&mut peer, "远端探测节点已被主动移除");
                sync_status_from_peers(&mut inner);
                if inner.status.nodes.is_empty() && inner.status.state == "connected" {
                    inner.status.state = "waiting".to_string();
                }
                KickPlan::KickCluster {
                    is_mux: inner.is_mux,
                    out_tx: inner.out_tx.clone(),
                    removed_enc_tx: peer.enc_tx,
                    snapshot: Box::new(inner.status.clone()),
                    sink: inner.sink.clone(),
                }
            }
        };

        let (is_mux, out_tx, removed_enc_tx, snapshot, sink) = match plan {
            KickPlan::DisconnectSingle => return Ok(self.disconnect(app).await),
            KickPlan::KickCluster {
                is_mux,
                out_tx,
                removed_enc_tx,
                snapshot,
                sink,
            } => (is_mux, out_tx, removed_enc_tx, *snapshot, sink),
        };

        if let Some(tx) = out_tx {
            let goodbye = AssistEnvelope::Goodbye {
                reason: "kicked_by_controller".to_string(),
            };
            let _ = seal_and_send_peer(&removed_enc_tx, &tx, is_mux, peer_id, &goodbye).await;
            // Brief yield so the encrypted Goodbye flushes toward the probe before relay cuts the socket.
            time::sleep(Duration::from_millis(25)).await;
            let _ = tx
                .send(OutgoingControllerFrame::Text(Box::new(
                    RelayMessage::KickPeer { peer_id },
                )))
                .await;
        }

        sink.emit_state(&snapshot);
        Ok(snapshot)
    }

    /// Gracefully disconnect any active session, send encrypted `Goodbye` to all active peers,
    /// and reset to `idle`.
    pub async fn disconnect(&self, app: Option<tauri::AppHandle>) -> RemoteAssistStatus {
        let _guard = self.lifecycle_lock.lock().await;
        self.teardown_active_locked(app, true).await
    }

    /// Return the current status of the built-in local/LAN Remote Assist relay server.
    /// Application exit hook: cleanly close any active Remote Assist session and built-in relay.
    pub async fn shutdown(&self) {
        let _ = self.disconnect(None).await;
        let _ = self.local_relay_stop(None).await;
    }

    async fn teardown_active_locked(
        &self,
        app: Option<tauri::AppHandle>,
        emit_idle: bool,
    ) -> RemoteAssistStatus {
        let (active, out_tx, is_mux, peers_to_goodbye, idle_status, sink) = {
            let mut inner = match self.state.lock() {
                Ok(g) => g,
                Err(_) => return RemoteAssistStatus::idle(ApproveMode::default(), None),
            };
            if app.is_some() {
                inner.sink = EventSink::from_app(app);
            }
            inner.session_id = inner.session_id.wrapping_add(1).max(1);
            let active = inner.active.take();
            let out_tx = inner.out_tx.take();
            let is_mux = inner.is_mux;
            let mut peers_to_goodbye = Vec::with_capacity(inner.peers.len());
            for (peer_id, mut peer) in inner.peers.drain() {
                fail_peer_pending_rpcs(&mut peer, "Remote Assist 会话已断开");
                peers_to_goodbye.push((peer_id, peer.enc_tx));
            }
            inner.revoke_external_share();
            inner.status =
                RemoteAssistStatus::idle(inner.local_approve, inner.controller_identity.as_ref());
            (
                active,
                out_tx,
                is_mux,
                peers_to_goodbye,
                inner.status.clone(),
                inner.sink.clone(),
            )
        };

        if let Some(tx) = out_tx {
            let goodbye = AssistEnvelope::Goodbye {
                reason: "controller_disconnect".to_string(),
            };
            let sends = peers_to_goodbye
                .iter()
                .map(|(pid, enc_tx)| seal_and_send_peer(enc_tx, &tx, is_mux, *pid, &goodbye));
            let _ = time::timeout(Duration::from_millis(800), join_all(sends)).await;
            if is_mux {
                time::sleep(Duration::from_millis(25)).await;
                let _ = tx
                    .send(OutgoingControllerFrame::Text(Box::new(
                        RelayMessage::Close {
                            reason: "controller_disconnect".to_string(),
                        },
                    )))
                    .await;
            }
            drop(tx);
        }

        if let Some(mut handle) = active {
            if let Some(tx) = handle.cancel_tx.take() {
                let _ = tx.send("controller_disconnect".to_string());
            }
            if let Some(mut jh) = handle.task_handle.take() {
                if time::timeout(Duration::from_secs(2), &mut jh)
                    .await
                    .is_err()
                {
                    jh.abort();
                }
            }
        }

        if emit_idle {
            sink.emit_state(&idle_status);
        }
        idle_status
    }
}
