//! RDP Remote Desktop launcher & lifecycle monitor supporting FreeRDP (`xfreerdp3` /
//! `xfreerdp` / `sdl-freerdp`) with fast-fail TLS/XQuartz diagnostics, native macOS
//! Windows App `.rdp` fallback, and transparent SSH jump-host tunneling.

use crate::{
    secrets,
    session_diagnostics::SessionDiagnostics,
    ssh_tunnel,
    store::Store,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tauri::{AppHandle, Emitter, State};
use tokio_util::sync::CancellationToken;

#[cfg(target_os = "macos")]
use std::path::Path;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RdpOptions {
    #[serde(default)]
    pub width: Option<u32>,
    #[serde(default)]
    pub height: Option<u32>,
    #[serde(default)]
    pub fullscreen: bool,
    #[serde(default = "default_true")]
    pub dynamic_resize: bool,
    #[serde(default = "default_true")]
    pub ignore_cert: bool,
    #[serde(default = "default_true")]
    pub clipboard: bool,
    #[serde(default)]
    pub audio: bool,
    #[serde(default)]
    pub domain: String,
    #[serde(default)]
    pub shared_folder: String,
    #[serde(default)]
    pub gateway: String,
    #[serde(default)]
    pub extra_args: String,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RdpSessionInfo {
    pub session_id: String,
    pub host: String,
    pub port: u16,
    pub client_kind: String,
    pub pid: Option<u32>,
    pub started_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RdpClientDetection {
    pub freerdp_bin: Option<String>,
    pub macos_rdp_app: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RdpExitEvent {
    pub session_id: String,
    pub exit_code: Option<i32>,
    pub user_cancelled: bool,
    pub fast_fail: bool,
    pub diagnostic: String,
}

struct ActiveRdp {
    info: RdpSessionInfo,
    cancel: CancellationToken,
}

#[derive(Default)]
pub struct RdpManager {
    sessions: Arc<Mutex<HashMap<String, ActiveRdp>>>,
}

impl RdpManager {
    pub fn list(&self) -> Vec<RdpSessionInfo> {
        self.sessions
            .lock()
            .ok()
            .map(|m| m.values().map(|a| a.info.clone()).collect())
            .unwrap_or_default()
    }

    pub fn disconnect(&self, session_id: &str) -> bool {
        let removed = self
            .sessions
            .lock()
            .ok()
            .and_then(|mut m| m.remove(session_id));
        if let Some(active) = removed {
            active.cancel.cancel();
            true
        } else {
            false
        }
    }
}

pub fn detect_freerdp() -> Option<PathBuf> {
    let candidates = ["sdl-freerdp3", "sdl-freerdp", "xfreerdp3", "xfreerdp", "wlfreerdp"];
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).collect())
        .unwrap_or_default();
    for extra in ["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin"] {
        let pb = PathBuf::from(extra);
        if !dirs.contains(&pb) {
            dirs.push(pb);
        }
    }
    for bin in candidates {
        for dir in &dirs {
            let full = dir.join(bin);
            if full.is_file() {
                return Some(full);
            }
        }
    }
    None
}

pub fn detect_macos_rdp_app() -> Option<String> {
    #[cfg(target_os = "macos")]
    {
        for app in [
            "/Applications/Windows App.app",
            "/Applications/Microsoft Remote Desktop.app",
        ] {
            if Path::new(app).exists() {
                return Some(app.to_string());
            }
        }
        None
    }
    #[cfg(not(target_os = "macos"))]
    {
        None
    }
}

pub fn build_freerdp_args(
    host: &str,
    port: u16,
    username: &str,
    opts: &RdpOptions,
) -> Result<Vec<String>, String> {
    let mut args = vec![format!("/v:{host}:{port}")];
    if !username.trim().is_empty() {
        args.push(format!("/u:{}", username.trim()));
    }
    if !opts.domain.trim().is_empty() {
        args.push(format!("/d:{}", opts.domain.trim()));
    }
    if opts.fullscreen {
        args.push("/f".into());
    } else {
        let w = opts.width.unwrap_or(1440).clamp(640, 7680);
        let h = opts.height.unwrap_or(900).clamp(480, 4320);
        args.push(format!("/size:{w}x{h}"));
    }
    if opts.dynamic_resize {
        args.push("/dynamic-resolution".into());
    }
    if opts.ignore_cert {
        args.push("/cert:ignore".into());
    }
    if opts.clipboard {
        args.push("+clipboard".into());
    }
    if opts.audio {
        #[cfg(target_os = "macos")]
        args.push("/sound:sys:coreaudio".into());
        #[cfg(target_os = "windows")]
        args.push("/sound:sys:winmm".into());
        #[cfg(target_os = "linux")]
        args.push("/sound:sys:alsa".into());
    }
    if !opts.gateway.trim().is_empty() && !opts.gateway.chars().any(char::is_control) {
        args.push(format!("/g:{}", opts.gateway.trim()));
    }
    if !opts.shared_folder.trim().is_empty() && !opts.shared_folder.chars().any(char::is_control) {
        args.push(format!("/drive:ConchShare,{}", opts.shared_folder.trim()));
    }
    if !opts.extra_args.trim().is_empty() {
        let parsed = shell_words::split(&opts.extra_args)
            .map_err(|e| format!("RDP 额外参数解析失败：{e}"))?;
        for tok in parsed {
            if tok.contains('\0') || tok.chars().any(char::is_control) {
                return Err("RDP 额外参数包含非法控制字符。".into());
            }
            args.push(tok);
        }
    }
    Ok(args)
}

fn sanitize_rdp_field(raw: &str) -> String {
    raw.trim()
        .chars()
        .filter(|&c| !c.is_control())
        .collect()
}

async fn start_ssh_loopback_forward(
    store: &Mutex<Store>,
    jump_host_id: i64,
    target_host: String,
    target_port: u16,
    cancel: CancellationToken,
) -> Result<u16, String> {
    ssh_tunnel::start_ssh_loopback_forward(store, jump_host_id, target_host, target_port, cancel)
        .await
}

#[tauri::command]
pub fn rdp_detect_clients() -> RdpClientDetection {
    RdpClientDetection {
        freerdp_bin: detect_freerdp().map(|p| p.to_string_lossy().to_string()),
        macos_rdp_app: detect_macos_rdp_app(),
    }
}

#[tauri::command]
pub async fn connect_rdp(
    app: AppHandle,
    store: State<'_, Mutex<Store>>,
    rdp: State<'_, RdpManager>,
    diag: State<'_, SessionDiagnostics>,
    host_id: i64,
    session_id: Option<String>,
) -> Result<RdpSessionInfo, String> {
    let host_rec = {
        let s = store.lock().map_err(|e| e.to_string())?;
        s.host_by_id(host_id)?
    };
    let target_port = if host_rec.port == 0 { 3389 } else { host_rec.port };
    let opts: RdpOptions = if host_rec.rdp_options.trim().is_empty() {
        RdpOptions::default()
    } else {
        serde_json::from_str(&host_rec.rdp_options).unwrap_or_default()
    };
    let sid = session_id
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| format!("rdp-{}-{}", host_id, chrono::Utc::now().timestamp_millis()));

    diag.start(&sid, &format!("rdp://{}:{}", host_rec.host, target_port), &host_rec.alias);
    let password = if !host_rec.credential_id.trim().is_empty() {
        secrets::get(&format!("cred.{}.password", host_rec.credential_id.trim()))?.unwrap_or_default()
    } else {
        secrets::get(&format!("host.{}.password", host_rec.id))?.unwrap_or_default()
    };

    let cancel = CancellationToken::new();
    let (connect_host, connect_port) = if let Some(jid) = host_rec.jump_host_id {
        diag.record(&sid, "info", "tunnel", "正在建立 SSH 隧道转发 RDP 流量…", None);
        match start_ssh_loopback_forward(
            &store,
            jid,
            host_rec.host.clone(),
            target_port,
            cancel.clone(),
        )
        .await
        {
            Ok(lp) => {
                diag.record(
                    &sid,
                    "info",
                    "tunnel",
                    format!("本地 RDP SSH 隧道就绪 (127.0.0.1:{lp})"),
                    None,
                );
                ("127.0.0.1".to_string(), lp)
            }
            Err(err) => {
                diag.record(&sid, "error", "tunnel", &err, None);
                diag.finish(&sid, "failed", Some(err.clone()));
                return Err(err);
            }
        }
    } else {
        (host_rec.host.clone(), target_port)
    };

    if let Some(freerdp_bin) = detect_freerdp() {
        let mut args = build_freerdp_args(&connect_host, connect_port, &host_rec.username, &opts)?;
        let has_password = !password.is_empty();
        if has_password {
            args.push("/from-stdin".into());
        }
        diag.record(
            &sid,
            "info",
            "spawn",
            format!("启动 FreeRDP ({})", freerdp_bin.display()),
            None,
        );
        let mut cmd = tokio::process::Command::new(&freerdp_bin);
        cmd.args(&args)
            .stdin(if has_password {
                std::process::Stdio::piped()
            } else {
                std::process::Stdio::null()
            })
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());

        let mut child = cmd
            .spawn()
            .map_err(|e| format!("启动 FreeRDP 失败（请检查依赖如 XQuartz）：{e}"))?;
        let pid = child.id();

        if has_password {
            if let Some(mut stdin) = child.stdin.take() {
                use tokio::io::AsyncWriteExt;
                let _ = stdin.write_all(format!("{password}\n").as_bytes()).await;
                drop(stdin);
            }
        }

        let info = RdpSessionInfo {
            session_id: sid.clone(),
            host: host_rec.host.clone(),
            port: target_port,
            client_kind: "freerdp".into(),
            pid,
            started_at: chrono::Utc::now().to_rfc3339(),
        };

        rdp.disconnect(&sid);
        {
            let mut map = rdp.sessions.lock().map_err(|e| e.to_string())?;
            map.insert(
                sid.clone(),
                ActiveRdp {
                    info: info.clone(),
                    cancel: cancel.clone(),
                },
            );
        }

        let started_at = Instant::now();
        let cancel_bg = cancel.clone();
        let sid_bg = sid.clone();
        let app_bg = app.clone();
        let sessions_bg = Arc::clone(&rdp.sessions);
        let stderr_pipe = child.stderr.take();
        let stdout_pipe = child.stdout.take();
        tokio::spawn(async move {
            use tokio::io::AsyncReadExt;
            let stderr_task = tokio::spawn(async move {
                let mut buf = Vec::new();
                if let Some(mut pipe) = stderr_pipe {
                    let _ = pipe.read_to_end(&mut buf).await;
                }
                String::from_utf8_lossy(&buf).trim().to_string()
            });
            let _stdout_task = tokio::spawn(async move {
                let mut buf = Vec::new();
                if let Some(mut pipe) = stdout_pipe {
                    let _ = pipe.read_to_end(&mut buf).await;
                }
            });

            let mut killed_by_user = false;
            let status_res = tokio::select! {
                _ = cancel_bg.cancelled() => {
                    killed_by_user = true;
                    let _ = child.kill().await;
                    child.wait().await
                }
                res = child.wait() => res,
            };
            cancel_bg.cancel();
            if let Ok(mut map) = sessions_bg.lock() {
                map.remove(&sid_bg);
            }

            let stderr_txt = stderr_task.await.unwrap_or_default();
            let (code, stderr_txt) = match status_res {
                Ok(status) => (status.code(), stderr_txt),
                Err(e) => (None, e.to_string()),
            };
            let safe_stderr = crate::redact::redact_sensitive(&stderr_txt);
            let fast_fail = !killed_by_user && started_at.elapsed() < Duration::from_secs(2) && code != Some(0);
            let diagnostic = if killed_by_user {
                "__RDP_USER_CANCELLED__".to_string()
            } else if safe_stderr.to_lowercase().contains("tls") || safe_stderr.to_lowercase().contains("cert") {
                format!("FreeRDP TLS 握手或证书校验失败，可尝试开启「忽略自签名证书」：{safe_stderr}")
            } else if fast_fail {
                format!("FreeRDP 启动后立即退出（请检查 FreeRDP 参数/XQuartz/网络连通性）：{safe_stderr}")
            } else {
                safe_stderr
            };

            let _ = app_bg.emit(
                "rdp:process-exit",
                RdpExitEvent {
                    session_id: sid_bg,
                    exit_code: code,
                    user_cancelled: killed_by_user,
                    fast_fail,
                    diagnostic,
                },
            );
        });

        diag.finish(&sid, "connected", Some("FreeRDP launched".into()));
        return Ok(info);
    }

    // Fallback: write a `.rdp` profile and open with native OS RDP app (macOS Windows App / Microsoft Remote Desktop)
    let rdp_dir = std::env::temp_dir().join("conch-rdp");
    std::fs::create_dir_all(&rdp_dir).map_err(|e| e.to_string())?;
    let rdp_file = rdp_dir.join(format!("{sid}.rdp"));
    let safe_host = sanitize_rdp_field(&connect_host);
    let mut profile = format!(
        "full address:s:{safe_host}:{connect_port}\n\
         prompt for credentials:i:1\n\
         authentication level:i:{}\n\
         screen mode id:i:{}\n\
         desktopwidth:i:{}\n\
         desktopheight:i:{}\n\
         dynamic resolution:i:{}\n\
         redirectclipboard:i:{}\n\
         audiomode:i:{}\n",
        if opts.ignore_cert { 0 } else { 2 },
        if opts.fullscreen { 2 } else { 1 },
        opts.width.unwrap_or(1440),
        opts.height.unwrap_or(900),
        if opts.dynamic_resize { 1 } else { 0 },
        if opts.clipboard { 1 } else { 0 },
        if opts.audio { 0 } else { 2 },
    );
    let safe_user = sanitize_rdp_field(&host_rec.username);
    if !safe_user.is_empty() {
        profile.push_str(&format!("username:s:{safe_user}\n"));
    }
    let safe_domain = sanitize_rdp_field(&opts.domain);
    if !safe_domain.is_empty() {
        profile.push_str(&format!("domain:s:{safe_domain}\n"));
    }
    let safe_gw = sanitize_rdp_field(&opts.gateway);
    if !safe_gw.is_empty() {
        profile.push_str(&format!("gatewayhostname:s:{safe_gw}\n"));
    }
    let safe_folder = sanitize_rdp_field(&opts.shared_folder);
    if !safe_folder.is_empty() {
        profile.push_str(&format!("drivestoredirect:s:{safe_folder}\n"));
    }
    std::fs::write(&rdp_file, profile).map_err(|e| format!("写入临时 .rdp 配置文件失败：{e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&rdp_file, std::fs::Permissions::from_mode(0o600));
    }
    // Schedule best-effort cleanup of temp `.rdp` file once the native client has imported it
    let cleanup_path = rdp_file.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(60)).await;
        let _ = tokio::fs::remove_file(cleanup_path).await;
    });

    #[cfg(target_os = "macos")]
    let native_client_kind = {
        let mut cmd = std::process::Command::new("open");
        if let Some(app_path) = detect_macos_rdp_app() {
            cmd.args(["-a", &app_path]);
        }
        cmd.arg(&rdp_file)
            .spawn()
            .map_err(|e| format!("无法调用系统 RDP 应用打开 .rdp 文件：{e}"))?;
        "macos-app"
    };
    #[cfg(target_os = "windows")]
    let native_client_kind = {
        std::process::Command::new("mstsc")
            .arg(&rdp_file)
            .spawn()
            .map_err(|e| format!("启动 mstsc 失败：{e}"))?;
        "mstsc"
    };
    #[cfg(target_os = "linux")]
    let native_client_kind = {
        std::process::Command::new("xdg-open")
            .arg(&rdp_file)
            .spawn()
            .map_err(|e| format!("未检测到 FreeRDP 且无法打开 .rdp 文件：{e}"))?;
        "xdg-open"
    };

    let info = RdpSessionInfo {
        session_id: sid.clone(),
        host: host_rec.host,
        port: target_port,
        client_kind: native_client_kind.into(),
        pid: None,
        started_at: chrono::Utc::now().to_rfc3339(),
    };
    {
        let mut map = rdp.sessions.lock().map_err(|e| e.to_string())?;
        map.insert(
            sid.clone(),
            ActiveRdp {
                info: info.clone(),
                cancel,
            },
        );
    }
    diag.record(&sid, "info", "launch", "已通过系统 RDP 客户端打开会话配置", None);
    diag.finish(&sid, "connected", Some("Native RDP app launched".into()));
    Ok(info)
}

#[tauri::command]
pub fn disconnect_rdp(rdp: State<'_, RdpManager>, session_id: String) -> bool {
    rdp.disconnect(session_id.trim())
}

#[tauri::command]
pub fn rdp_list_sessions(rdp: State<'_, RdpManager>) -> Vec<RdpSessionInfo> {
    rdp.list()
}
