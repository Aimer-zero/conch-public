//! Native zero-dependency POSIX `termios` serial port engine for macOS & Linux.
//! Provides port discovery, baud/bits/parity/stop/flow configuration, live DTR/RTS control,
//! modem status line polling (CTS/DSR/DCD/RI), BREAK signal, binary write, and integration
//! with Conch's `SessionManager` (`SessionEntry::Stream`) flow-control pipeline.

use crate::pty::{SessionManager, StreamSession};
use crate::session_diagnostics::{SessionCodec, SessionDiagnostics};
use base64::Engine;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Emitter, Manager, State};

#[path = "serial_win32.rs"]
#[allow(dead_code)]
mod win32;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SerialPortInfo {
    pub path: String,
    pub name: String,
    pub kind: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SerialConfig {
    pub port_name: String,
    #[serde(default = "default_baud_rate")]
    pub baud_rate: u32,
    #[serde(default = "default_data_bits")]
    pub data_bits: u8,
    #[serde(default = "default_stop_bits")]
    pub stop_bits: u8,
    #[serde(default = "default_none_str")]
    pub parity: String, // "none" | "odd" | "even"
    #[serde(default = "default_none_str")]
    pub flow_control: String, // "none" | "software" | "hardware"
    #[serde(default = "default_true_val")]
    pub dtr: bool,
    #[serde(default = "default_true_val")]
    pub rts: bool,
    #[serde(default = "default_utf8")]
    pub encoding: String,
    #[serde(default)]
    pub expect_rules: String,
}

fn default_baud_rate() -> u32 {
    115_200
}
fn default_data_bits() -> u8 {
    8
}
fn default_stop_bits() -> u8 {
    1
}
fn default_none_str() -> String {
    "none".into()
}
fn default_true_val() -> bool {
    true
}
fn default_utf8() -> String {
    "UTF-8".into()
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SerialModemStatus {
    pub dtr: bool,
    pub rts: bool,
    pub cts: bool,
    pub dsr: bool,
    pub dcd: bool,
    pub ri: bool,
    pub baud_rate: u32,
    pub port_name: String,
}

#[cfg(unix)]
struct ActiveSerial {
    /// Reference-counted RAII descriptor shared with reader/writer tasks so
    /// `close(2)` runs strictly once after every in-flight read/write/ioctl finishes.
    fd: Arc<std::os::fd::OwnedFd>,
    baud_rate: u32,
    port_name: String,
    dtr: bool,
    rts: bool,
}

#[cfg(windows)]
struct ActiveSerial {
    handle: Arc<win32::WinOwnedHandle>,
    baud_rate: u32,
    port_name: String,
    dtr: bool,
    rts: bool,
}

#[cfg(not(any(unix, windows)))]
struct ActiveSerial {
    baud_rate: u32,
    port_name: String,
    dtr: bool,
    rts: bool,
}

#[derive(Default)]
pub struct SerialSessions {
    inner: Mutex<HashMap<String, Arc<Mutex<ActiveSerial>>>>,
}

impl SerialSessions {
    pub fn remove(&self, sid: &str) {
        if let Ok(mut g) = self.inner.lock() {
            g.remove(sid);
        }
    }

    #[cfg(windows)]
    pub(crate) fn insert_windows(
        &self,
        sid: &str,
        handle: Arc<win32::WinOwnedHandle>,
        baud_rate: u32,
        port_name: String,
        dtr: bool,
        rts: bool,
    ) -> Result<(), String> {
        let active = Arc::new(Mutex::new(ActiveSerial {
            handle,
            baud_rate,
            port_name,
            dtr,
            rts,
        }));
        self.inner
            .lock()
            .map_err(|e| e.to_string())?
            .insert(sid.to_string(), active);
        Ok(())
    }
}

#[tauri::command]
pub fn serial_list_ports() -> Result<Vec<SerialPortInfo>, String> {
    let mut ports = Vec::new();
    #[cfg(target_os = "macos")]
    {
        if let Ok(entries) = std::fs::read_dir("/dev") {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if name.starts_with("cu.") {
                    let kind = if name.contains("usb") || name.contains("USB") || name.contains("SLAB") || name.contains("wch") {
                        "USB Serial".into()
                    } else if name.contains("Bluetooth") {
                        "Bluetooth".into()
                    } else {
                        "Serial".into()
                    };
                    ports.push(SerialPortInfo {
                        path: format!("/dev/{name}"),
                        name,
                        kind,
                    });
                }
            }
        }
    }
    #[cfg(target_os = "linux")]
    {
        if let Ok(entries) = std::fs::read_dir("/dev") {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if name.starts_with("ttyUSB") || name.starts_with("ttyACM") || name.starts_with("ttyAMA") || name.starts_with("ttyS") {
                    let kind = if name.starts_with("ttyUSB") || name.starts_with("ttyACM") {
                        "USB Serial".into()
                    } else {
                        "Serial".into()
                    };
                    ports.push(SerialPortInfo {
                        path: format!("/dev/{name}"),
                        name,
                        kind,
                    });
                }
            }
        }
    }
    #[cfg(target_os = "windows")]
    {
        ports.extend(win32::list_ports());
    }
    ports.sort_by(|a, b| {
        let a_usb = a.kind == "USB Serial";
        let b_usb = b.kind == "USB Serial";
        b_usb.cmp(&a_usb).then(a.name.cmp(&b.name))
    });
    Ok(ports)
}

#[cfg(unix)]
fn baud_to_speed(baud: u32) -> Result<libc::speed_t, String> {
    match baud {
        300 => Ok(libc::B300),
        600 => Ok(libc::B600),
        1200 => Ok(libc::B1200),
        2400 => Ok(libc::B2400),
        4800 => Ok(libc::B4800),
        9600 => Ok(libc::B9600),
        19200 => Ok(libc::B19200),
        38400 => Ok(libc::B38400),
        57600 => Ok(libc::B57600),
        115200 => Ok(libc::B115200),
        230400 => Ok(libc::B230400),
        #[cfg(target_os = "linux")]
        460800 => Ok(libc::B460800),
        #[cfg(target_os = "linux")]
        921600 => Ok(libc::B921600),
        #[cfg(target_os = "macos")]
        14400 => Ok(14400),
        #[cfg(target_os = "macos")]
        28800 => Ok(28800),
        #[cfg(target_os = "macos")]
        76800 => Ok(76800),
        #[cfg(target_os = "macos")]
        460800 => Ok(460800),
        #[cfg(target_os = "macos")]
        921600 => Ok(921600),
        other => Err(format!("当前系统不支持的波特率：{other}")),
    }
}

#[cfg(unix)]
fn apply_modem_lines(fd: std::os::unix::io::RawFd, dtr: bool, rts: bool) -> Result<(), String> {
    let mut status: libc::c_int = 0;
    if unsafe { libc::ioctl(fd, libc::TIOCMGET, &mut status) } != 0 {
        return Err(format!("读取串口控制线状态失败：{}", std::io::Error::last_os_error()));
    }
    if dtr {
        status |= libc::TIOCM_DTR;
    } else {
        status &= !libc::TIOCM_DTR;
    }
    if rts {
        status |= libc::TIOCM_RTS;
    } else {
        status &= !libc::TIOCM_RTS;
    }
    if unsafe { libc::ioctl(fd, libc::TIOCMSET, &status) } != 0 {
        return Err(format!("设置 DTR/RTS 失败：{}", std::io::Error::last_os_error()));
    }
    Ok(())
}

#[cfg(unix)]
pub async fn open_serial_session(
    app: &AppHandle,
    mgr: &SessionManager,
    serials: &SerialSessions,
    sid: &str,
    cfg: SerialConfig,
) -> Result<(), String> {
    use std::ffi::CString;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::io::RawFd;

    let clean_path = cfg.port_name.trim().to_string();
    if clean_path.is_empty() || !clean_path.starts_with("/dev/") || clean_path.contains("..") {
        return Err("无效的串口设备路径（必须位于 /dev/ 下）".into());
    }
    let speed = baud_to_speed(cfg.baud_rate)?;
    let c_path = CString::new(clean_path.as_str()).map_err(|_| "串口路径包含空字节".to_string())?;
    let diag = app.try_state::<SessionDiagnostics>();
    if let Some(d) = diag.as_deref() {
        d.start(sid, &clean_path, &clean_path);
        d.record(sid, "info", "connect", format!("Opening serial {} @ {} baud", clean_path, cfg.baud_rate), None);
    }

    let raw_fd: RawFd = unsafe { libc::open(c_path.as_ptr(), libc::O_RDWR | libc::O_NOCTTY | libc::O_NONBLOCK) };
    if raw_fd < 0 {
        let err = format!("打开串口 {clean_path} 失败：{}", std::io::Error::last_os_error());
        if let Some(d) = diag.as_deref() {
            d.finish(sid, "failed", Some(err.clone()));
        }
        return Err(err);
    }
    // Transfer immediate RAII ownership so every error path and task teardown closes cleanly
    // without use-after-close / FD-reuse races.
    let owned_fd = Arc::new(unsafe { OwnedFd::from_raw_fd(raw_fd) });
    let fd = owned_fd.as_raw_fd();

    let configure_res: Result<(), String> = (|| {
        let mut tio = std::mem::MaybeUninit::<libc::termios>::zeroed();
        if unsafe { libc::tcgetattr(fd, tio.as_mut_ptr()) } != 0 {
            return Err(format!("tcgetattr 失败：{}", std::io::Error::last_os_error()));
        }
        let mut tio = unsafe { tio.assume_init() };
        unsafe {
            libc::cfmakeraw(&mut tio);
            libc::cfsetispeed(&mut tio, speed);
            libc::cfsetospeed(&mut tio, speed);
        }
        tio.c_cflag &= !libc::CSIZE;
        tio.c_cflag |= match cfg.data_bits {
            5 => libc::CS5,
            6 => libc::CS6,
            7 => libc::CS7,
            _ => libc::CS8,
        };
        if cfg.stop_bits == 2 {
            tio.c_cflag |= libc::CSTOPB;
        } else {
            tio.c_cflag &= !libc::CSTOPB;
        }
        match cfg.parity.trim().to_ascii_lowercase().as_str() {
            "odd" => {
                tio.c_cflag |= libc::PARENB | libc::PARODD;
            }
            "even" => {
                tio.c_cflag |= libc::PARENB;
                tio.c_cflag &= !libc::PARODD;
            }
            _ => {
                tio.c_cflag &= !(libc::PARENB | libc::PARODD);
            }
        }
        match cfg.flow_control.trim().to_ascii_lowercase().as_str() {
            "software" => {
                tio.c_iflag |= libc::IXON | libc::IXOFF;
                tio.c_cflag &= !libc::CRTSCTS;
            }
            "hardware" => {
                tio.c_iflag &= !(libc::IXON | libc::IXOFF);
                tio.c_cflag |= libc::CRTSCTS;
            }
            _ => {
                tio.c_iflag &= !(libc::IXON | libc::IXOFF);
                tio.c_cflag &= !libc::CRTSCTS;
            }
        }
        tio.c_cflag |= libc::CLOCAL | libc::CREAD;
        tio.c_cc[libc::VMIN] = 0;
        tio.c_cc[libc::VTIME] = 1; // 100ms read timeout
        if unsafe { libc::tcsetattr(fd, libc::TCSANOW, &tio) } != 0 {
            return Err(format!("tcsetattr 失败：{}", std::io::Error::last_os_error()));
        }
        // Switch back to blocking mode with VTIME=1 so read thread sleeps cleanly without busy spin
        let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
        if flags >= 0 {
            unsafe { libc::fcntl(fd, libc::F_SETFL, flags & !libc::O_NONBLOCK) };
        }
        let _ = apply_modem_lines(fd, cfg.dtr, cfg.rts);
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

    let active_arc = Arc::new(Mutex::new(ActiveSerial {
        fd: Arc::clone(&owned_fd),
        baud_rate: cfg.baud_rate,
        port_name: clean_path.clone(),
        dtr: cfg.dtr,
        rts: cfg.rts,
    }));
    serials
        .inner
        .lock()
        .map_err(|e| e.to_string())?
        .insert(sid.to_string(), active_arc.clone());

    let session = StreamSession {
        identity: identity.clone(),
        flow: flow.clone(),
        kind: "serial",
        target_label: format!("Serial ({clean_path} @ {})", cfg.baud_rate),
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
        d.finish(sid, "connected", Some("Serial port opened".into()));
    }
    let _ = app.emit(&format!("ready://{sid}"), ());

    let closed_flag = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let closed_writer = closed_flag.clone();
    let closed_reader = closed_flag.clone();
    let fd_writer = Arc::clone(&owned_fd);

    // Writer task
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
                    let fd_call = Arc::clone(&fd_writer);
                    let res = tokio::task::spawn_blocking(move || {
                        let raw = fd_call.as_raw_fd();
                        let mut written = 0usize;
                        while written < bytes.len() {
                            let n = unsafe {
                                libc::write(
                                    raw,
                                    bytes[written..].as_ptr() as *const libc::c_void,
                                    bytes.len() - written,
                                )
                            };
                            if n <= 0 {
                                return Err(std::io::Error::last_os_error().to_string());
                            }
                            written += n as usize;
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

    // Blocking reader thread
    let app2 = app.clone();
    let sid2 = sid.to_string();
    let term_event = format!("term://{sid}");
    let exit_event = format!("exit://{sid}");
    let expect_rules_raw = cfg.expect_rules;
    std::thread::spawn(move || {
        let mut buf = [0u8; 4096];
        let mut reason = "closed";
        let mut expect_runner = crate::expect_engine::ExpectRunner::from_json(&expect_rules_raw);
        let raw_read_fd = owned_fd.as_raw_fd();
        while !closed_reader.load(std::sync::atomic::Ordering::SeqCst) {
            let n = unsafe { libc::read(raw_read_fd, buf.as_mut_ptr() as *mut libc::c_void, buf.len()) };
            if n < 0 {
                let err = std::io::Error::last_os_error();
                if err.kind() == std::io::ErrorKind::Interrupted || err.kind() == std::io::ErrorKind::WouldBlock {
                    continue;
                }
                reason = "disconnected";
                break;
            }
            if n == 0 {
                continue;
            }
            let slice = &buf[..n as usize];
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
        drop(owned_fd);
        if !app2.state::<SessionManager>().reap_stream(&sid2, &identity) {
            return;
        }
        let _ = app2.emit(&exit_event, serde_json::json!({ "code": Option::<i32>::None, "reason": reason }));
    });

    Ok(())
}

#[cfg(windows)]
pub async fn open_serial_session(
    app: &AppHandle,
    mgr: &SessionManager,
    serials: &SerialSessions,
    sid: &str,
    cfg: SerialConfig,
) -> Result<(), String> {
    win32::open_session(app, mgr, serials, sid, cfg).await
}

#[cfg(not(any(unix, windows)))]
pub async fn open_serial_session(
    _app: &AppHandle,
    _mgr: &SessionManager,
    _serials: &SerialSessions,
    _sid: &str,
    _cfg: SerialConfig,
) -> Result<(), String> {
    Err("当前平台暂不支持原生串口会话".into())
}

#[tauri::command]
pub async fn serial_open(
    app: AppHandle,
    mgr: State<'_, SessionManager>,
    serials: State<'_, SerialSessions>,
    sid: String,
    config: SerialConfig,
) -> Result<(), String> {
    open_serial_session(&app, &mgr, &serials, &sid, config).await
}

#[tauri::command]
pub async fn serial_write_binary(
    mgr: State<'_, SessionManager>,
    sid: String,
    bytes: Vec<u8>,
) -> Result<(), String> {
    mgr.write(&sid, &bytes).await
}

#[tauri::command]
pub fn serial_set_dtr(
    serials: State<'_, SerialSessions>,
    sid: String,
    value: bool,
) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::fd::AsRawFd;
        let entry = serials
            .inner
            .lock()
            .map_err(|e| e.to_string())?
            .get(&sid)
            .cloned()
            .ok_or("串口会话不存在")?;
        let mut active = entry.lock().map_err(|e| e.to_string())?;
        apply_modem_lines(active.fd.as_raw_fd(), value, active.rts)?;
        active.dtr = value;
        Ok(())
    }
    #[cfg(windows)]
    {
        let entry = serials
            .inner
            .lock()
            .map_err(|e| e.to_string())?
            .get(&sid)
            .cloned()
            .ok_or("串口会话不存在")?;
        let mut active = entry.lock().map_err(|e| e.to_string())?;
        win32::set_dtr(&active.handle, value)?;
        active.dtr = value;
        Ok(())
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (serials, sid, value);
        Err("当前平台不支持 DTR 控制".into())
    }
}

#[tauri::command]
pub fn serial_set_rts(
    serials: State<'_, SerialSessions>,
    sid: String,
    value: bool,
) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::fd::AsRawFd;
        let entry = serials
            .inner
            .lock()
            .map_err(|e| e.to_string())?
            .get(&sid)
            .cloned()
            .ok_or("串口会话不存在")?;
        let mut active = entry.lock().map_err(|e| e.to_string())?;
        apply_modem_lines(active.fd.as_raw_fd(), active.dtr, value)?;
        active.rts = value;
        Ok(())
    }
    #[cfg(windows)]
    {
        let entry = serials
            .inner
            .lock()
            .map_err(|e| e.to_string())?
            .get(&sid)
            .cloned()
            .ok_or("串口会话不存在")?;
        let mut active = entry.lock().map_err(|e| e.to_string())?;
        win32::set_rts(&active.handle, value)?;
        active.rts = value;
        Ok(())
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (serials, sid, value);
        Err("当前平台不支持 RTS 控制".into())
    }
}

#[tauri::command]
pub fn serial_send_break(serials: State<'_, SerialSessions>, sid: String) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::fd::AsRawFd;
        let entry = serials
            .inner
            .lock()
            .map_err(|e| e.to_string())?
            .get(&sid)
            .cloned()
            .ok_or("串口会话不存在")?;
        let active = entry.lock().map_err(|e| e.to_string())?;
        if unsafe { libc::tcsendbreak(active.fd.as_raw_fd(), 0) } != 0 {
            return Err(format!("发送 BREAK 失败：{}", std::io::Error::last_os_error()));
        }
        Ok(())
    }
    #[cfg(windows)]
    {
        let entry = serials
            .inner
            .lock()
            .map_err(|e| e.to_string())?
            .get(&sid)
            .cloned()
            .ok_or("串口会话不存在")?;
        let active = entry.lock().map_err(|e| e.to_string())?;
        win32::send_break(&active.handle)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (serials, sid);
        Err("当前平台不支持 BREAK 信号".into())
    }
}

#[tauri::command]
pub fn serial_get_status(
    serials: State<'_, SerialSessions>,
    sid: String,
) -> Result<SerialModemStatus, String> {
    #[cfg(unix)]
    {
        use std::os::fd::AsRawFd;
        let entry = serials
            .inner
            .lock()
            .map_err(|e| e.to_string())?
            .get(&sid)
            .cloned()
            .ok_or("串口会话不存在")?;
        let active = entry.lock().map_err(|e| e.to_string())?;
        let mut bits: libc::c_int = 0;
        if unsafe { libc::ioctl(active.fd.as_raw_fd(), libc::TIOCMGET, &mut bits) } != 0 {
            return Err(format!("读取串口状态失败：{}", std::io::Error::last_os_error()));
        }
        Ok(SerialModemStatus {
            dtr: (bits & libc::TIOCM_DTR) != 0,
            rts: (bits & libc::TIOCM_RTS) != 0,
            cts: (bits & libc::TIOCM_CTS) != 0,
            dsr: (bits & libc::TIOCM_DSR) != 0,
            dcd: (bits & libc::TIOCM_CAR) != 0,
            ri: (bits & libc::TIOCM_RNG) != 0,
            baud_rate: active.baud_rate,
            port_name: active.port_name.clone(),
        })
    }
    #[cfg(windows)]
    {
        let entry = serials
            .inner
            .lock()
            .map_err(|e| e.to_string())?
            .get(&sid)
            .cloned()
            .ok_or("串口会话不存在")?;
        let active = entry.lock().map_err(|e| e.to_string())?;
        win32::modem_status(&active.handle, active.dtr, active.rts, active.baud_rate, &active.port_name)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (serials, sid);
        Ok(SerialModemStatus::default())
    }
}
