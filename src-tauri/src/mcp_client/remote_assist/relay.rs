use super::*;

impl RemoteAssistManager {
    pub async fn local_relay_status(&self) -> RemoteAssistLocalRelayStatus {
        let mut guard = self.local_relay.lock().await;
        if let Some(running) = guard.as_mut() {
            if running.handle.is_finished() {
                *guard = None;
                return RemoteAssistLocalRelayStatus::idle();
            }
            running.status.refresh_lan_urls();
            return running.status.clone();
        }
        RemoteAssistLocalRelayStatus::idle()
    }

    /// Start (or reuse if already running with matching settings) the built-in local/LAN
    /// Remote Assist relay server, locked strictly to this Conch desktop's Ed25519 identity.
    pub async fn local_relay_start(
        &self,
        sink: Option<EventSink>,
        bind_lan: bool,
        port: Option<u16>,
        auth_token: Option<String>,
    ) -> Result<RemoteAssistLocalRelayStatus, String> {
        let identity = self.ensure_identity().await?;
        let allowed_key = *identity.public_key_bytes();

        let clean_token = auth_token
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let auth_token_required = clean_token.is_some();

        let mut guard = self.local_relay.lock().await;
        if let Some(running) = guard.as_mut() {
            if !running.handle.is_finished() {
                let port_matches = match port {
                    None | Some(0) => true,
                    Some(p) => running.status.port == Some(p),
                };
                if running.status.bind_lan == bind_lan
                    && running.status.auth_token_required == auth_token_required
                    && running.auth_token == clean_token
                    && port_matches
                {
                    running.status.refresh_lan_urls();
                    let existing = running.status.clone();
                    drop(guard);
                    if let Some(s) = sink {
                        s.emit_local_relay(&existing);
                    }
                    return Ok(existing);
                }
            }
            if let Some(old) = guard.take() {
                old.handle.abort();
                let _ = time::timeout(Duration::from_millis(200), old.handle).await;
            }
        }

        let host = if bind_lan { "0.0.0.0" } else { "127.0.0.1" };
        let desired_port = port.unwrap_or(8787);

        let first_cfg = RelayConfig {
            bind: format!("{host}:{desired_port}"),
            auth_token: clean_token.clone(),
            allow_controller_keys: vec![allowed_key],
            ..Default::default()
        };
        let (local_addr, handle) = match start_relay(first_cfg).await {
            Ok(started) => started,
            Err(first_err) if port.is_none() => {
                let fallback_cfg = RelayConfig {
                    bind: format!("{host}:0"),
                    auth_token: clean_token.clone(),
                    allow_controller_keys: vec![allowed_key],
                    ..Default::default()
                };
                start_relay(fallback_cfg).await.map_err(|e| {
                    format!("启动内置中继失败（默认端口回退亦失败：{first_err}；{e}）")
                })?
            }
            Err(err) => return Err(format!("启动内置中继失败：{err}")),
        };

        let bound_port = local_addr.port();
        let ws_url = format!("ws://127.0.0.1:{bound_port}");
        let lan_urls = if bind_lan {
            detect_lan_ipv4s()
                .into_iter()
                .map(|ip| format!("ws://{ip}:{bound_port}"))
                .collect()
        } else {
            Vec::new()
        };

        let status = RemoteAssistLocalRelayStatus {
            running: true,
            bind_addr: Some(local_addr.to_string()),
            ws_url: Some(ws_url),
            lan_urls,
            port: Some(bound_port),
            bind_lan,
            controller_locked: true,
            auth_token_required,
        };
        *guard = Some(RunningLocalRelay {
            handle,
            auth_token: clean_token,
            status: status.clone(),
        });
        drop(guard);

        if let Some(s) = sink {
            s.emit_local_relay(&status);
        }
        Ok(status)
    }

    /// Stop the built-in local/LAN Remote Assist relay server if running.
    pub async fn local_relay_stop(&self, sink: Option<EventSink>) -> RemoteAssistLocalRelayStatus {
        let mut guard = self.local_relay.lock().await;
        if let Some(old) = guard.take() {
            old.handle.abort();
            let _ = time::timeout(Duration::from_millis(200), old.handle).await;
        }
        drop(guard);

        let idle = RemoteAssistLocalRelayStatus::idle();
        if let Some(s) = sink {
            s.emit_local_relay(&idle);
        }
        idle
    }
}
