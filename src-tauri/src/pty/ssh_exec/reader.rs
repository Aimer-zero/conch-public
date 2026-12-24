//! Interactive SSH shell channel reader loop: charset decoding, expect rules, bastion tap,
//! session file logging, recording, ZModem detection/piping, and disconnect diagnostics/reaping.

use super::*;

pub(super) struct SshShellReaderCtx {
    pub app: AppHandle,
    pub sid: String,
    pub reader: russh::ChannelReadHalf,
    pub writer: Arc<russh::ChannelWriteHalf<russh::client::Msg>>,
    pub identity: Arc<()>,
    pub flow: Arc<crate::terminal_flow::Flow>,
    pub codec: Arc<Mutex<crate::session_diagnostics::SessionCodec>>,
    pub bastion_tap: bastion_exec::BastionTap,
    pub session_file_logger: Option<crate::session_diagnostics::SessionFileLogger>,
    pub jump_handles_monitor: Vec<Arc<russh::client::Handle<crate::ssh::SshHandler>>>,
    pub expect_rules_raw: String,
}

pub(super) fn spawn_ssh_shell_reader(ctx: SshShellReaderCtx) {
    let SshShellReaderCtx {
        app: app2,
        sid: sid2,
        mut reader,
        writer: writer_zm,
        identity,
        flow,
        codec: codec_reader,
        bastion_tap: bastion_tap_reader,
        mut session_file_logger,
        jump_handles_monitor,
        expect_rules_raw,
    } = ctx;
    let term_event = format!("term://{sid2}");
    let exit_event = format!("exit://{sid2}");
    let writer_expect = writer_zm.clone();

    tauri::async_runtime::spawn(async move {
        let mut code: Option<u32> = None;
        let mut detector = crate::zmodem::ZmodemDetector::new();
        let mut zpipe: Option<crate::zmodem::ZmodemPipe> = None;
        let mut expect_runner = crate::expect_engine::ExpectRunner::from_json(&expect_rules_raw);
        let mut b64_buf = String::with_capacity(24 * 1024);

        let mut emit_output = async |bytes: &[u8]| -> Result<(), ()> {
            if bytes.is_empty() {
                return Ok(());
            }
            let decoded_cow: std::borrow::Cow<'_, [u8]> = match codec_reader.lock() {
                Ok(mut c) => match c.decode_output_cow(bytes) {
                    std::borrow::Cow::Borrowed(_) => std::borrow::Cow::Borrowed(bytes),
                    std::borrow::Cow::Owned(v) => std::borrow::Cow::Owned(v),
                },
                Err(_) => std::borrow::Cow::Borrowed(bytes),
            };
            let out_bytes: &[u8] = decoded_cow.as_ref();
            let active_tap = bastion_tap_reader.lock().ok().and_then(|g| g.clone());
            let needs_text = expect_runner.is_some() || active_tap.is_some();
            let text_lossy = needs_text.then(|| String::from_utf8_lossy(out_bytes));
            if let (Some(runner), Some(text)) = (expect_runner.as_mut(), text_lossy.as_deref()) {
                for action in runner.feed(text) {
                    let wr = writer_expect.clone();
                    tauri::async_runtime::spawn(async move {
                        if action.delay_ms > 0 {
                            tokio::time::sleep(std::time::Duration::from_millis(action.delay_ms))
                                .await;
                        }
                        let _ = wr.data(&action.payload[..]).await;
                    });
                }
            }
            let redacted_for_log: Option<String> =
                match (expect_runner.as_ref(), text_lossy.as_deref()) {
                    (Some(r), Some(text)) => Some(r.redact_secrets(text)),
                    _ => None,
                };
            let log_bytes: &[u8] = redacted_for_log
                .as_deref()
                .map(str::as_bytes)
                .unwrap_or(out_bytes);
            if let Some(tx) = active_tap {
                let tapped = redacted_for_log
                    .as_deref()
                    .or(text_lossy.as_deref())
                    .unwrap_or_default()
                    .to_string();
                let _ = tx.send(tapped);
            }
            if let Some(logger) = session_file_logger.as_mut() {
                logger.write_chunk(log_bytes);
            }
            if let Some(r) = app2.try_state::<crate::recording::Recordings>() {
                r.output(&sid2, log_bytes);
            }
            #[derive(serde::Serialize, Clone)]
            struct TermPacket<'a> {
                data: &'a str,
                epoch: u64,
                end: u64,
            }
            for chunk in out_bytes.chunks(32 * 1024) {
                let end = flow.reserve(chunk.len()).await.ok_or(())?;
                b64_buf.clear();
                base64::engine::general_purpose::STANDARD.encode_string(chunk, &mut b64_buf);
                app2.emit(
                    &term_event,
                    TermPacket {
                        data: b64_buf.as_str(),
                        epoch: flow.epoch,
                        end,
                    },
                )
                .map_err(|_| ())?;
            }
            Ok(())
        };

        loop {
            match reader.wait().await {
                Some(
                    russh::ChannelMsg::Data { data } | russh::ChannelMsg::ExtendedData { data, .. },
                ) => {
                    if let Some(pipe) = &zpipe {
                        if pipe.active.load(std::sync::atomic::Ordering::Relaxed) {
                            let _ = pipe.tx.send(data.to_vec()).await;
                            continue;
                        }
                        zpipe = None;
                        detector.reset();
                    }
                    let (emit_bytes, trigger) = detector.feed_cow(&data);
                    if emit_output(emit_bytes.as_ref()).await.is_err() {
                        break;
                    }
                    if let Some(t) = trigger {
                        let (tx, rx) = tokio::sync::mpsc::channel::<Vec<u8>>(64);
                        let registered = app2
                            .try_state::<crate::zmodem::ZmodemSessions>()
                            .and_then(|s| s.register(&sid2));
                        if let Some(handle) = registered {
                            let _ = tx.try_send(detector.take_wire());
                            let cleanup_handle = handle.clone();
                            let writer2 = writer_zm.clone();
                            let app3 = app2.clone();
                            let sid3 = sid2.clone();
                            let cancel = handle.cancel.clone();
                            let active = handle.active.clone();
                            tauri::async_runtime::spawn(async move {
                                let event_name = format!("zmodem://{sid3}");
                                let emit = |p: crate::zmodem::ZmodemProgress| {
                                    let _ = app3.emit(&event_name, p);
                                };
                                let _res = match t {
                                    crate::zmodem::Trigger::Download => {
                                        crate::zmodem::run_download(
                                            &*writer2,
                                            rx,
                                            cancel,
                                            crate::zmodem::DownloadSink::Dialog,
                                            emit,
                                        )
                                        .await
                                    }
                                    crate::zmodem::Trigger::Upload => {
                                        crate::zmodem::run_upload(
                                            &*writer2,
                                            rx,
                                            cancel,
                                            crate::zmodem::UploadSource::Dialog,
                                            emit,
                                        )
                                        .await
                                    }
                                };
                                active.store(false, std::sync::atomic::Ordering::Relaxed);
                                if let Some(s) = app3.try_state::<crate::zmodem::ZmodemSessions>() {
                                    s.remove(&sid3, &cleanup_handle);
                                }
                            });
                            zpipe = Some(crate::zmodem::ZmodemPipe {
                                tx,
                                active: handle.active.clone(),
                            });
                        } else {
                            detector.reset();
                        }
                    }
                }
                Some(russh::ChannelMsg::ExitStatus { exit_status }) => code = Some(exit_status),
                end @ (None | Some(russh::ChannelMsg::Eof | russh::ChannelMsg::Close)) => {
                    if emit_output(&detector.finish_output()).await.is_err()
                        || !matches!(end, Some(russh::ChannelMsg::Eof))
                    {
                        break;
                    }
                }
                _ => {}
            }
        }
        if let Ok(mut tap) = bastion_tap_reader.lock() {
            *tap = None;
        }
        if !app2.state::<SessionManager>().reap(&sid2, &identity) {
            return;
        }
        app2.state::<crate::zmodem::ZmodemSessions>().shutdown(&sid2);
        let reason = if code.is_some() {
            "closed"
        } else {
            "disconnected"
        };
        if let Some(d) = app2.try_state::<crate::session_diagnostics::SessionDiagnostics>() {
            if reason == "disconnected" && !jump_handles_monitor.is_empty() {
                let dead_jump = jump_handles_monitor.iter().any(|h| h.is_closed());
                let detail = if dead_jump {
                    "jump_host_lost_during_session"
                } else {
                    "target_channel_closed_jump_hosts_alive"
                };
                d.record(
                    &sid2,
                    "warn",
                    "disconnect",
                    format!("Session disconnected ({detail})"),
                    None,
                );
                d.finish(&sid2, "disconnected", Some(detail.into()));
            } else {
                d.finish(&sid2, reason, code.map(|c| format!("exit status {c}")));
            }
        }
        let _ = app2.emit(
            &exit_event,
            serde_json::json!({ "code": code, "reason": reason }),
        );
        cleanup_session_sidecars(&app2, &sid2);
    });
}
