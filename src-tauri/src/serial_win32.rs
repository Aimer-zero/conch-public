//! Native zero-dependency Windows Win32 serial engine (`kernel32.dll` FFI).
//! Implements `COM1`..`COM256` enumeration (`QueryDosDeviceW`), `CreateFileW` (`\\.\COMn`),
//! `DCB` baud/bits/parity/stop/flow configuration, `COMMTIMEOUTS` non-busy reads,
//! RAII `Arc<WinOwnedHandle>` lifetime safety, live DTR/RTS/BREAK (`EscapeCommFunction`),
//! modem status lines (`GetCommModemStatus`), and `ExpectRunner` automation.

/// Validate and normalize a Windows serial port identifier into both display form (`COM3`)
/// and Win32 extended device path (`\\.\COM3`, required for `COM10+`).
pub(crate) fn normalize_win_com_port(raw: &str) -> Result<(String, String), String> {
    let trimmed = raw.trim();
    let stripped = trimmed
        .strip_prefix(r"\\.\")
        .or_else(|| trimmed.strip_prefix(r"\\?\"))
        .unwrap_or(trimmed);
    let upper = stripped.to_ascii_uppercase();
    let Some(num_str) = upper.strip_prefix("COM") else {
        return Err("无效的 Windows 串口名（示例：COM3）".into());
    };
    if num_str.is_empty() || !num_str.bytes().all(|b| b.is_ascii_digit()) {
        return Err("无效的 Windows 串口编号（示例：COM3）".into());
    }
    let num: u16 = num_str
        .parse()
        .map_err(|_| "Windows 串口编号超出范围".to_string())?;
    if num == 0 || num > 256 {
        return Err("Windows 串口编号必须位于 COM1–COM256 之间".into());
    }
    let display = format!("COM{num}");
    let device_path = format!(r"\\.\{display}");
    Ok((display, device_path))
}

/// Compute Win32 `DCB.f_bits` bitfield for binary mode, parity, flow control, and initial DTR/RTS.
/// Bit layout per Windows SDK `winbase.h` `DCB`:
/// - bit 0: `fBinary` (always 1)
/// - bit 1: `fParity`
/// - bit 2: `fOutxCtsFlow`
/// - bits 4..5: `fDtrControl` (0=DISABLE, 1=ENABLE)
/// - bit 8: `fOutX`
/// - bit 9: `fInX`
/// - bits 12..13: `fRtsControl` (0=DISABLE, 1=ENABLE, 2=HANDSHAKE)
pub(crate) fn build_win_dcb_flags(parity: &str, flow_control: &str, dtr: bool, rts: bool) -> u32 {
    let mut bits: u32 = 1; // fBinary = 1
    if matches!(parity.trim().to_ascii_lowercase().as_str(), "odd" | "even") {
        bits |= 1 << 1; // fParity
    }
    if dtr {
        bits |= 1 << 4; // DTR_CONTROL_ENABLE
    }
    match flow_control.trim().to_ascii_lowercase().as_str() {
        "software" => {
            bits |= (1 << 8) | (1 << 9); // fOutX | fInX
            if rts {
                bits |= 1 << 12; // RTS_CONTROL_ENABLE
            }
        }
        "hardware" => {
            bits |= 1 << 2; // fOutxCtsFlow
            bits |= 2 << 12; // RTS_CONTROL_HANDSHAKE
        }
        _ => {
            if rts {
                bits |= 1 << 12; // RTS_CONTROL_ENABLE
            }
        }
    }
    bits
}

#[cfg(windows)]
mod imp {
    use super::{build_win_dcb_flags, normalize_win_com_port};
    use crate::pty::{SessionManager, StreamSession};
    use crate::serial::{SerialConfig, SerialModemStatus, SerialPortInfo, SerialSessions};
    use crate::session_diagnostics::{SessionCodec, SessionDiagnostics};
    use base64::Engine;
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use std::sync::{Arc, Mutex};
    use tauri::{AppHandle, Emitter, Manager};

    pub(crate) type Handle = isize;
    const INVALID_HANDLE_VALUE: Handle = -1;
    const GENERIC_READ: u32 = 0x8000_0000;
    const GENERIC_WRITE: u32 = 0x4000_0000;
    const OPEN_EXISTING: u32 = 3;
    const FILE_ATTRIBUTE_NORMAL: u32 = 0x0000_0080;

    const NOPARITY: u8 = 0;
    const ODDPARITY: u8 = 1;
    const EVENPARITY: u8 = 2;
    const ONESTOPBIT: u8 = 0;
    const TWOSTOPBITS: u8 = 2;

    const SETRTS: u32 = 3;
    const CLRRTS: u32 = 4;
    const SETDTR: u32 = 5;
    const CLRDTR: u32 = 6;
    const SETBREAK: u32 = 8;
    const CLRBREAK: u32 = 9;

    const MS_CTS_ON: u32 = 0x0010;
    const MS_DSR_ON: u32 = 0x0020;
    const MS_RING_ON: u32 = 0x0040;
    const MS_RLSD_ON: u32 = 0x0080;

    #[repr(C)]
    struct Dcb {
        dcb_length: u32,
        baud_rate: u32,
        f_bits: u32,
        w_reserved: u16,
        xon_lim: u16,
        xoff_lim: u16,
        byte_size: u8,
        parity: u8,
        stop_bits: u8,
        xon_char: u8,
        xoff_char: u8,
        error_char: u8,
        eof_char: u8,
        evt_char: u8,
        w_reserved1: u16,
    }

    #[repr(C)]
    struct CommTimeouts {
        read_interval_timeout: u32,
        read_total_timeout_multiplier: u32,
        read_total_timeout_constant: u32,
        write_total_timeout_multiplier: u32,
        write_total_timeout_constant: u32,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn QueryDosDeviceW(lp_device_name: *const u16, lp_target_path: *mut u16, ucch_max: u32) -> u32;
        fn CreateFileW(
            lp_file_name: *const u16,
            dw_desired_access: u32,
            dw_share_mode: u32,
            lp_security_attributes: *mut core::ffi::c_void,
            dw_creation_disposition: u32,
            dw_flags_and_attributes: u32,
            h_template_file: Handle,
        ) -> Handle;
        fn CloseHandle(h_object: Handle) -> i32;
        fn GetCommState(h_file: Handle, lp_dcb: *mut Dcb) -> i32;
        fn SetCommState(h_file: Handle, lp_dcb: *const Dcb) -> i32;
        fn SetCommTimeouts(h_file: Handle, lp_comm_timeouts: *const CommTimeouts) -> i32;
        fn EscapeCommFunction(h_file: Handle, dw_func: u32) -> i32;
        fn GetCommModemStatus(h_file: Handle, lp_modem_stat: *mut u32) -> i32;
        fn ReadFile(
            h_file: Handle,
            lp_buffer: *mut u8,
            n_number_of_bytes_to_read: u32,
            lp_number_of_bytes_read: *mut u32,
            lp_overlapped: *mut core::ffi::c_void,
        ) -> i32;
        fn WriteFile(
            h_file: Handle,
            lp_buffer: *const u8,
            n_number_of_bytes_to_write: u32,
            lp_number_of_bytes_written: *mut u32,
            lp_overlapped: *mut core::ffi::c_void,
        ) -> i32;
    }

    /// Reference-counted RAII Win32 HANDLE so `CloseHandle` runs strictly once after
    /// reader thread, writer task, and every modem-control call complete.
    pub(crate) struct WinOwnedHandle(Handle);

    impl WinOwnedHandle {
        pub(crate) fn raw(&self) -> Handle {
            self.0
        }
    }

    impl Drop for WinOwnedHandle {
        fn drop(&mut self) {
            if self.0 != INVALID_HANDLE_VALUE && self.0 != 0 {
                unsafe {
                    CloseHandle(self.0);
                }
            }
        }
    }

    pub(crate) fn list_ports() -> Vec<SerialPortInfo> {
        let mut buf = vec![0u16; 65536];
        let written = unsafe { QueryDosDeviceW(std::ptr::null(), buf.as_mut_ptr(), buf.len() as u32) };
        if written == 0 {
            return Vec::new();
        }
        let mut ports = Vec::new();
        for slice in buf[..written as usize].split(|&c| c == 0) {
            if slice.is_empty() {
                continue;
            }
            let name = String::from_utf16_lossy(slice);
            if let Ok((display, _)) = normalize_win_com_port(&name) {
                ports.push(SerialPortInfo {
                    path: display.clone(),
                    name: display,
                    kind: "Serial".into(),
                });
            }
        }
        ports.sort_by_key(|p| {
            p.name
                .strip_prefix("COM")
                .and_then(|n| n.parse::<u16>().ok())
                .unwrap_or(u16::MAX)
        });
        ports.dedup_by(|a, b| a.name == b.name);
        ports
    }

    pub(crate) fn set_dtr(handle: &WinOwnedHandle, value: bool) -> Result<(), String> {
        let func = if value { SETDTR } else { CLRDTR };
        if unsafe { EscapeCommFunction(handle.raw(), func) } == 0 {
            return Err(format!("设置 DTR 失败：{}", std::io::Error::last_os_error()));
        }
        Ok(())
    }

    pub(crate) fn set_rts(handle: &WinOwnedHandle, value: bool) -> Result<(), String> {
        let func = if value { SETRTS } else { CLRRTS };
        if unsafe { EscapeCommFunction(handle.raw(), func) } == 0 {
            return Err(format!("设置 RTS 失败：{}", std::io::Error::last_os_error()));
        }
        Ok(())
    }

    pub(crate) fn send_break(handle: &WinOwnedHandle) -> Result<(), String> {
        if unsafe { EscapeCommFunction(handle.raw(), SETBREAK) } == 0 {
            return Err(format!("发送 BREAK 失败：{}", std::io::Error::last_os_error()));
        }
        std::thread::sleep(std::time::Duration::from_millis(250));
        let _ = unsafe { EscapeCommFunction(handle.raw(), CLRBREAK) };
        Ok(())
    }

    pub(crate) fn modem_status(
        handle: &WinOwnedHandle,
        dtr: bool,
        rts: bool,
        baud_rate: u32,
        port_name: &str,
    ) -> Result<SerialModemStatus, String> {
        let mut bits: u32 = 0;
        if unsafe { GetCommModemStatus(handle.raw(), &mut bits) } == 0 {
            return Err(format!("读取串口状态失败：{}", std::io::Error::last_os_error()));
        }
        Ok(SerialModemStatus {
            dtr,
            rts,
            cts: (bits & MS_CTS_ON) != 0,
            dsr: (bits & MS_DSR_ON) != 0,
            dcd: (bits & MS_RLSD_ON) != 0,
            ri: (bits & MS_RING_ON) != 0,
            baud_rate,
            port_name: port_name.to_string(),
        })
    }

    pub(crate) async fn open_session(
        app: &AppHandle,
        mgr: &SessionManager,
        serials: &SerialSessions,
        sid: &str,
        cfg: SerialConfig,
    ) -> Result<(), String> {
        let (display_name, device_path) = normalize_win_com_port(&cfg.port_name)?;
        let diag = app.try_state::<SessionDiagnostics>();
        if let Some(d) = diag.as_deref() {
            d.start(sid, &display_name, &display_name);
            d.record(
                sid,
                "info",
                "connect",
                format!("Opening Windows serial {display_name} @ {} baud", cfg.baud_rate),
                None,
            );
        }

        let wide: Vec<u16> = OsStr::new(&device_path)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let raw_handle = unsafe {
            CreateFileW(
                wide.as_ptr(),
                GENERIC_READ | GENERIC_WRITE,
                0,
                std::ptr::null_mut(),
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL,
                0,
            )
        };
        if raw_handle == INVALID_HANDLE_VALUE || raw_handle == 0 {
            let err = format!("打开串口 {display_name} 失败：{}", std::io::Error::last_os_error());
            if let Some(d) = diag.as_deref() {
                d.finish(sid, "failed", Some(err.clone()));
            }
            return Err(err);
        }
        let owned = Arc::new(WinOwnedHandle(raw_handle));

        let configure_res: Result<(), String> = (|| {
            let mut dcb: Dcb = unsafe { std::mem::zeroed() };
            dcb.dcb_length = std::mem::size_of::<Dcb>() as u32;
            if unsafe { GetCommState(owned.raw(), &mut dcb) } == 0 {
                return Err(format!("GetCommState 失败：{}", std::io::Error::last_os_error()));
            }
            dcb.baud_rate = cfg.baud_rate;
            dcb.byte_size = cfg.data_bits.clamp(5, 8);
            dcb.stop_bits = if cfg.stop_bits == 2 { TWOSTOPBITS } else { ONESTOPBIT };
            dcb.parity = match cfg.parity.trim().to_ascii_lowercase().as_str() {
                "odd" => ODDPARITY,
                "even" => EVENPARITY,
                _ => NOPARITY,
            };
            dcb.f_bits = build_win_dcb_flags(&cfg.parity, &cfg.flow_control, cfg.dtr, cfg.rts);
            dcb.xon_char = 0x11;
            dcb.xoff_char = 0x13;
            if unsafe { SetCommState(owned.raw(), &dcb) } == 0 {
                return Err(format!("SetCommState 失败：{}", std::io::Error::last_os_error()));
            }
            let timeouts = CommTimeouts {
                read_interval_timeout: 20,
                read_total_timeout_multiplier: 0,
                read_total_timeout_constant: 100,
                write_total_timeout_multiplier: 0,
                write_total_timeout_constant: 2000,
            };
            if unsafe { SetCommTimeouts(owned.raw(), &timeouts) } == 0 {
                return Err(format!("SetCommTimeouts 失败：{}", std::io::Error::last_os_error()));
            }
            let _ = set_dtr(&owned, cfg.dtr);
            let _ = set_rts(&owned, cfg.rts);
            Ok(())
        })();

        if let Err(e) = configure_res {
            if let Some(d) = diag.as_deref() {
                d.finish(sid, "failed", Some(e.clone()));
            }
            return Err(e);
        }

        let (stdin_tx, mut stdin_rx) = tokio::sync::mpsc::channel::<Vec<u8>>(128);
        let expect_tx = stdin_tx.clone();
        let (close_tx, close_rx) = tokio::sync::oneshot::channel::<()>();
        let identity = Arc::new(());
        let flow = Arc::new(crate::terminal_flow::Flow::default());
        let codec = Arc::new(Mutex::new(SessionCodec::new(&cfg.encoding)));
        let codec_reader = codec.clone();

        serials.insert_windows(sid, Arc::clone(&owned), cfg.baud_rate, display_name.clone(), cfg.dtr, cfg.rts)?;

        let session = StreamSession {
            identity: identity.clone(),
            flow: flow.clone(),
            kind: "serial",
            target_label: format!("Serial ({display_name} @ {})", cfg.baud_rate),
            codec,
            stdin_tx,
            resize_tx: None,
            close_tx: Mutex::new(Some(close_tx)),
        };
        if let Err(boxed) = mgr.insert_stream_session_if_absent(sid.to_string(), session) {
            let (dup, err) = *boxed;
            serials.remove(sid);
            dup.close();
            return Err(err);
        }
        if let Some(d) = diag.as_deref() {
            d.finish(sid, "connected", Some("Windows serial port opened".into()));
        }
        let _ = app.emit(&format!("ready://{sid}"), ());

        let closed_flag = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let closed_writer = closed_flag.clone();
        let closed_reader = closed_flag.clone();
        let handle_writer = Arc::clone(&owned);

        let app_w = app.clone();
        let sid_w = sid.to_string();
        tauri::async_runtime::spawn(async move {
            let mut close_rx = close_rx;
            loop {
                tokio::select! {
                    _ = &mut close_rx => {
                        closed_writer.store(true, std::sync::atomic::Ordering::SeqCst);
                        break;
                    }
                    maybe = stdin_rx.recv() => {
                        let Some(bytes) = maybe else {
                            closed_writer.store(true, std::sync::atomic::Ordering::SeqCst);
                            break;
                        };
                        let h = Arc::clone(&handle_writer);
                        let res = tokio::task::spawn_blocking(move || {
                            let mut offset = 0usize;
                            while offset < bytes.len() {
                                let mut written: u32 = 0;
                                let ok = unsafe {
                                    WriteFile(
                                        h.raw(),
                                        bytes[offset..].as_ptr(),
                                        (bytes.len() - offset).min(u32::MAX as usize) as u32,
                                        &mut written,
                                        std::ptr::null_mut(),
                                    )
                                };
                                if ok == 0 || written == 0 {
                                    return Err(std::io::Error::last_os_error().to_string());
                                }
                                offset += written as usize;
                            }
                            Ok::<(), String>(())
                        })
                        .await;
                        if !matches!(res, Ok(Ok(()))) {
                            let _ = app_w.emit(&format!("serial:error://{sid_w}"), "串口写入失败");
                            closed_writer.store(true, std::sync::atomic::Ordering::SeqCst);
                            break;
                        }
                    }
                }
            }
        });

        let app2 = app.clone();
        let sid2 = sid.to_string();
        let term_event = format!("term://{sid}");
        let exit_event = format!("exit://{sid}");
        let expect_rules_raw = cfg.expect_rules;
        std::thread::spawn(move || {
            let mut buf = [0u8; 4096];
            let mut reason = "closed";
            let mut expect_runner = crate::expect_engine::ExpectRunner::from_json(&expect_rules_raw);
            while !closed_reader.load(std::sync::atomic::Ordering::SeqCst) {
                let mut read_len: u32 = 0;
                let ok = unsafe {
                    ReadFile(
                        owned.raw(),
                        buf.as_mut_ptr(),
                        buf.len() as u32,
                        &mut read_len,
                        std::ptr::null_mut(),
                    )
                };
                if ok == 0 {
                    reason = "disconnected";
                    break;
                }
                if read_len == 0 {
                    continue;
                }
                let slice = &buf[..read_len as usize];
                let decoded = codec_reader
                    .lock()
                    .map(|mut c| c.decode_output(slice))
                    .unwrap_or_else(|_| slice.to_vec());
                let text_lossy = String::from_utf8_lossy(&decoded);
                if let Some(runner) = expect_runner.as_mut() {
                    for action in runner.feed(&text_lossy) {
                        let tx = expect_tx.clone();
                        tauri::async_runtime::spawn(async move {
                            if action.delay_ms > 0 {
                                tokio::time::sleep(std::time::Duration::from_millis(action.delay_ms)).await;
                            }
                            let _ = tx.send(action.payload).await;
                        });
                    }
                }
                if let Some(r) = app2.try_state::<crate::recording::Recordings>() {
                    if let Some(runner) = expect_runner.as_ref() {
                        let redacted = runner.redact_secrets(&text_lossy);
                        r.output(&sid2, redacted.as_bytes());
                    } else {
                        r.output(&sid2, &decoded);
                    }
                }
                if let Some(end) = flow.reserve_blocking(decoded.len()) {
                    let b64 = base64::engine::general_purpose::STANDARD.encode(&decoded);
                    if app2
                        .emit(&term_event, serde_json::json!({"data": b64, "epoch": flow.epoch, "end": end}))
                        .is_err()
                    {
                        break;
                    }
                } else {
                    break;
                }
            }
            closed_reader.store(true, std::sync::atomic::Ordering::SeqCst);
            if let Some(s) = app2.try_state::<SerialSessions>() {
                s.remove(&sid2);
            }
            drop(owned);
            if !app2.state::<SessionManager>().reap_stream(&sid2, &identity) {
                return;
            }
            let _ = app2.emit(&exit_event, serde_json::json!({ "code": Option::<i32>::None, "reason": reason }));
        });

        Ok(())
    }
}

#[cfg(windows)]
pub(crate) use imp::*;
