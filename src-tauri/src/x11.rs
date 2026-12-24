//! Native SSH X11 forwarding (`-X` untrusted / `-Y` trusted):
//! - Resolves local `$DISPLAY` (Linux Unix sockets, macOS XQuartz launchd sockets, TCP).
//! - Uses the existing local authority for trusted sessions and X SECURITY authorizations for -X.
//! - Generates a per-session random fake `MIT-MAGIC-COOKIE-1`, verifies incoming X11 channels
//!   in constant time, rewrites the X11 connection setup packet in-flight to the real local
//!   cookie (both big-endian `'B'` and little-endian `'l'`), and bridges bidirectional streams.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const MAX_CONCURRENT_X11_CHANNELS: usize = 64;
const MAX_X11_SETUP_BYTES: usize = 4096;
const X11_SETUP_TIMEOUT: Duration = Duration::from_secs(10);
const X11_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const MIT_MAGIC_COOKIE: &str = "MIT-MAGIC-COOKIE-1";

// Standard X11 .Xauthority address family constants (X11/Xauth.h).
const FAMILY_INTERNET: u16 = 0;
const FAMILY_INTERNET6: u16 = 6;
const FAMILY_LOCAL: u16 = 256;
const FAMILY_WILD: u16 = 65535;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum X11ForwardMode {
    #[default]
    Off,
    Untrusted,
    Trusted,
}

impl X11ForwardMode {
    pub fn from_str_lossy(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "untrusted" | "x" | "yes" | "true" => Self::Untrusted,
            "trusted" | "y" => Self::Trusted,
            _ => Self::Off,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Untrusted => "untrusted",
            Self::Trusted => "trusted",
        }
    }

    pub fn is_enabled(self) -> bool {
        !matches!(self, Self::Off)
    }
}

/// Normalize a persisted or user-supplied `forward_x11` mode into `"off" | "untrusted" | "trusted"`.
pub fn normalize_x11_mode(raw: &str) -> String {
    X11ForwardMode::from_str_lossy(raw).as_str().to_string()
}

/// Validate a strict `forward_x11` setting value (`"" | "off" | "untrusted" | "trusted"`).
pub fn validate_x11_mode(raw: &str) -> Result<&'static str, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "" | "off" => Ok("off"),
        "untrusted" => Ok("untrusted"),
        "trusted" => Ok("trusted"),
        other => Err(format!(
            "无效的 X11 转发模式：{other}（仅支持 off / untrusted / trusted）"
        )),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum X11Transport {
    Unix(PathBuf),
    Tcp { host: String, port: u16 },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct X11DisplayTarget {
    pub transport: X11Transport,
    pub display_number: u32,
    pub screen_number: u32,
    pub display_str: String,
    pub host: Option<String>,
}

fn parse_display_and_screen(spec: &str) -> Result<(u32, u32), String> {
    if spec.is_empty() {
        return Err("DISPLAY 缺少显示编号".into());
    }
    let (disp_s, screen_s) = match spec.split_once('.') {
        Some((d, s)) => (d, Some(s)),
        None => (spec, None),
    };
    let display = disp_s
        .parse::<u32>()
        .map_err(|_| format!("无效的 DISPLAY 显示编号：{spec}"))?;
    let screen = match screen_s {
        Some(s) => s
            .parse::<u32>()
            .map_err(|_| format!("无效的 DISPLAY 屏幕编号：{spec}"))?,
        None => 0,
    };
    Ok((display, screen))
}

/// Parse an X11 `$DISPLAY` value into a local Unix socket or TCP target.
///
/// Supports:
/// - Linux/Unix local sockets: `:0`, `:10.1`, `unix:0`, `unix:0.0`
/// - macOS XQuartz launchd sockets: `/private/tmp/com.apple.launchd.XXXX/org.xquartz:0[.screen]`
/// - Direct Unix socket paths: `/tmp/.X11-unix/X0`
/// - TCP displays: `localhost:0`, `127.0.0.1:10.1`, `[::1]:0.0`
pub fn parse_display(raw: &str) -> Result<X11DisplayTarget, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("DISPLAY 环境变量为空".into());
    }

    // Absolute Unix socket path (e.g., macOS launchd XQuartz socket or direct socket path).
    if trimmed.starts_with('/') {
        if let Some((prefix, after_colon)) = trimmed.rsplit_once(':') {
            let (display_number, screen_number) = parse_display_and_screen(after_colon)?;
            // Strip optional `.screen` from socket path (`org.xquartz:0.1` -> socket `org.xquartz:0`).
            let socket_path = format!("{prefix}:{display_number}");
            return Ok(X11DisplayTarget {
                transport: X11Transport::Unix(PathBuf::from(socket_path)),
                display_number,
                screen_number,
                display_str: display_number.to_string(),
                host: None,
            });
        }
        // Direct path without `:N` (e.g. `/tmp/.X11-unix/X0`).
        let display_number = Path::new(trimmed)
            .file_name()
            .and_then(|f| f.to_str())
            .and_then(|f| f.strip_prefix('X'))
            .and_then(|n| n.parse::<u32>().ok())
            .unwrap_or(0);
        return Ok(X11DisplayTarget {
            transport: X11Transport::Unix(PathBuf::from(trimmed)),
            display_number,
            screen_number: 0,
            display_str: display_number.to_string(),
            host: None,
        });
    }

    // Split `<host>:<display>[.<screen>]`, taking care of bracketed IPv6 `[::1]:0.0`.
    let (host_part, spec_part) = if let Some(rest) = trimmed.strip_prefix('[') {
        let (addr, tail) = rest
            .split_once("]:")
            .ok_or_else(|| format!("无效的 IPv6 DISPLAY 格式：{trimmed}"))?;
        (addr, tail)
    } else {
        trimmed
            .rsplit_once(':')
            .ok_or_else(|| format!("无效的 DISPLAY 格式（缺少冒号）：{trimmed}"))?
    };

    let (display_number, screen_number) = parse_display_and_screen(spec_part)?;

    if host_part.is_empty() || host_part.eq_ignore_ascii_case("unix") {
        let sock = PathBuf::from(format!("/tmp/.X11-unix/X{display_number}"));
        return Ok(X11DisplayTarget {
            transport: X11Transport::Unix(sock),
            display_number,
            screen_number,
            display_str: display_number.to_string(),
            host: None,
        });
    }

    let port = 6000u32
        .checked_add(display_number)
        .and_then(|p| u16::try_from(p).ok())
        .ok_or_else(|| format!("DISPLAY 编号过大，端口超出 65535：{display_number}"))?;

    Ok(X11DisplayTarget {
        transport: X11Transport::Tcp {
            host: host_part.to_string(),
            port,
        },
        display_number,
        screen_number,
        display_str: display_number.to_string(),
        host: Some(host_part.to_string()),
    })
}

#[cfg(target_os = "macos")]
fn probe_macos_xquartz_socket() -> Option<PathBuf> {
    use std::os::unix::fs::FileTypeExt;
    let rd = std::fs::read_dir("/private/tmp").ok()?;
    let mut candidates = Vec::new();
    for entry in rd.flatten() {
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if !name_str.starts_with("com.apple.launchd.") {
            continue;
        }
        for sock_name in ["org.xquartz:0", "org.macosforge.xquartz:0"] {
            let sock = entry.path().join(sock_name);
            if let Ok(meta) = std::fs::metadata(&sock) {
                if meta.file_type().is_socket() {
                    candidates.push(sock);
                }
            }
        }
    }
    candidates.sort();
    candidates.into_iter().next()
}

/// Resolve the local X11 display target from `$DISPLAY` (with automatic macOS XQuartz socket probing).
pub fn resolve_local_display() -> Result<X11DisplayTarget, String> {
    parse_display(&local_display_name()?)
}

fn local_display_name() -> Result<String, String> {
    if let Ok(val) = std::env::var("DISPLAY") {
        if !val.trim().is_empty() {
            return Ok(val);
        }
    }
    #[cfg(target_os = "macos")]
    if let Some(sock) = probe_macos_xquartz_socket() {
        return Ok(sock.to_string_lossy().into_owned());
    }
    Err("未检测到本地 X11 显示服务（DISPLAY 未设置，macOS 请先启动 XQuartz，Linux 请确认 X11/XWayland 正在运行）".into())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XAuthEntry {
    pub family: u16,
    pub address: Vec<u8>,
    pub display_number: String,
    pub auth_name: String,
    pub auth_data: Vec<u8>,
}

fn read_u16_be(buf: &[u8], pos: &mut usize) -> Option<u16> {
    let end = pos.checked_add(2)?;
    let slice = buf.get(*pos..end)?;
    *pos = end;
    Some(u16::from_be_bytes([slice[0], slice[1]]))
}

fn read_len_prefixed_be<'a>(buf: &'a [u8], pos: &mut usize) -> Option<&'a [u8]> {
    let len = read_u16_be(buf, pos)? as usize;
    let end = pos.checked_add(len)?;
    let slice = buf.get(*pos..end)?;
    *pos = end;
    Some(slice)
}

/// Parse binary `.Xauthority` bytes into structured entries without shelling out to `xauth`.
pub fn parse_xauthority_bytes(raw: &[u8]) -> Vec<XAuthEntry> {
    let mut entries = Vec::new();
    let mut pos = 0usize;
    while pos < raw.len() {
        let Some(family) = read_u16_be(raw, &mut pos) else {
            break;
        };
        let Some(addr) = read_len_prefixed_be(raw, &mut pos) else {
            break;
        };
        let Some(num) = read_len_prefixed_be(raw, &mut pos) else {
            break;
        };
        let Some(name) = read_len_prefixed_be(raw, &mut pos) else {
            break;
        };
        let Some(data) = read_len_prefixed_be(raw, &mut pos) else {
            break;
        };
        entries.push(XAuthEntry {
            family,
            address: addr.to_vec(),
            display_number: String::from_utf8_lossy(num).into_owned(),
            auth_name: String::from_utf8_lossy(name).into_owned(),
            auth_data: data.to_vec(),
        });
    }
    entries
}

fn entry_matches_target(
    entry: &XAuthEntry,
    target: &X11DisplayTarget,
    local_hostname: Option<&str>,
) -> Option<u8> {
    if entry.auth_name != MIT_MAGIC_COOKIE || entry.auth_data.is_empty() {
        return None;
    }
    let display_rank = if entry.display_number == target.display_str {
        2u8
    } else if entry.display_number.is_empty() {
        1u8
    } else {
        return None;
    };

    let addr_rank = match &target.transport {
        X11Transport::Unix(_) => match entry.family {
            FAMILY_LOCAL => {
                let entry_host = String::from_utf8_lossy(&entry.address);
                if local_hostname.is_some_and(|h| entry_host.eq_ignore_ascii_case(h)) {
                    4u8
                } else {
                    2u8
                }
            }
            FAMILY_WILD => 3u8,
            FAMILY_INTERNET if entry.address == [127, 0, 0, 1] => 1u8,
            _ => return None,
        },
        X11Transport::Tcp { host, .. } => {
            if entry.family == FAMILY_WILD {
                2u8
            } else if let Ok(ip) = host.parse::<std::net::IpAddr>() {
                match ip {
                    std::net::IpAddr::V4(v4)
                        if entry.family == FAMILY_INTERNET && entry.address == v4.octets() =>
                    {
                        4u8
                    }
                    std::net::IpAddr::V6(v6)
                        if entry.family == FAMILY_INTERNET6 && entry.address == v6.octets() =>
                    {
                        4u8
                    }
                    std::net::IpAddr::V4(v4)
                        if v4.is_loopback() && entry.family == FAMILY_LOCAL =>
                    {
                        1u8
                    }
                    std::net::IpAddr::V6(v6)
                        if v6.is_loopback() && entry.family == FAMILY_LOCAL =>
                    {
                        1u8
                    }
                    _ => return None,
                }
            } else if host.eq_ignore_ascii_case("localhost") {
                match entry.family {
                    FAMILY_LOCAL => 3u8,
                    FAMILY_INTERNET if entry.address == [127, 0, 0, 1] => 3u8,
                    FAMILY_INTERNET6 if entry.address == [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1] => 3u8,
                    _ => return None,
                }
            } else if entry.family == FAMILY_LOCAL
                && String::from_utf8_lossy(&entry.address).eq_ignore_ascii_case(host)
            {
                3u8
            } else {
                return None;
            }
        }
    };

    Some(display_rank * 10 + addr_rank)
}

/// Find the best matching `MIT-MAGIC-COOKIE-1` entry for `target` from parsed `.Xauthority` records.
pub fn find_xauth_cookie(
    entries: &[XAuthEntry],
    target: &X11DisplayTarget,
    local_hostname: Option<&str>,
) -> Option<(String, Vec<u8>)> {
    entries
        .iter()
        .filter_map(|e| entry_matches_target(e, target, local_hostname).map(|score| (score, e)))
        .max_by_key(|(score, _)| *score)
        .map(|(_, e)| (e.auth_name.clone(), e.auth_data.clone()))
}

fn current_hostname() -> Option<String> {
    #[cfg(unix)]
    {
        let mut buf = [0u8; 256];
        // SAFETY: `gethostname` writes a NUL-terminated string into `buf` up to `buf.len()` bytes.
        let rc = unsafe { libc::gethostname(buf.as_mut_ptr().cast(), buf.len()) };
        if rc == 0 {
            let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
            let s = String::from_utf8_lossy(&buf[..end]).trim().to_string();
            if !s.is_empty() {
                return Some(s);
            }
        }
    }
    std::env::var("HOSTNAME").ok().filter(|s| !s.is_empty())
}

fn load_local_xauth(target: &X11DisplayTarget) -> Option<(String, Vec<u8>)> {
    let xauth_path = std::env::var_os("XAUTHORITY")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME")
                .or_else(|| std::env::var_os("USERPROFILE"))
                .map(|h| PathBuf::from(h).join(".Xauthority"))
        })?;
    read_display_cookie(&xauth_path, target)
}

fn read_display_cookie(path: &Path, target: &X11DisplayTarget) -> Option<(String, Vec<u8>)> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > 2 * 1024 * 1024 {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    let entries = parse_xauthority_bytes(&bytes);
    let host = current_hostname();
    find_xauth_cookie(&entries, target, host.as_deref())
}

fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn pad4(len: usize) -> usize {
    (4 - (len % 4)) % 4
}

fn read_u16_endian(order: u8, bytes: [u8; 2]) -> Result<u16, String> {
    match order {
        b'B' => Ok(u16::from_be_bytes(bytes)),
        b'l' => Ok(u16::from_le_bytes(bytes)),
        other => Err(format!("无效的 X11 字节序标记：0x{other:02x}")),
    }
}

fn write_u16_endian(order: u8, val: u16) -> Result<[u8; 2], String> {
    match order {
        b'B' => Ok(val.to_be_bytes()),
        b'l' => Ok(val.to_le_bytes()),
        other => Err(format!("无效的 X11 字节序标记：0x{other:02x}")),
    }
}

/// Given the first 12 bytes of an X11 connection setup packet, compute the exact
/// total byte length (including padded auth protocol name and auth data).
pub fn x11_setup_total_len(header: &[u8; 12]) -> Result<usize, String> {
    let order = header[0];
    let name_len = read_u16_endian(order, [header[6], header[7]])? as usize;
    let data_len = read_u16_endian(order, [header[8], header[9]])? as usize;
    let total = 12usize
        .checked_add(name_len)
        .and_then(|v| v.checked_add(pad4(name_len)))
        .and_then(|v| v.checked_add(data_len))
        .and_then(|v| v.checked_add(pad4(data_len)))
        .ok_or_else(|| "X11 握手包长度溢出".to_string())?;
    if total > MAX_X11_SETUP_BYTES {
        return Err(format!("X11 握手包长度过大（{total} > {MAX_X11_SETUP_BYTES}）"));
    }
    Ok(total)
}

/// Verify the remote X11 client's fake `MIT-MAGIC-COOKIE-1` in constant time and
/// rewrite the connection setup header to use `real_auth` (or empty auth if `None`),
/// preserving byte order (`'B'` or `'l'`) and any trailing pipelined X11 bytes.
pub fn rewrite_x11_setup_packet(
    buf: &[u8],
    expected_fake_cookie: &[u8],
    real_auth: Option<(&str, &[u8])>,
) -> Result<(Vec<u8>, usize), String> {
    if buf.len() < 12 {
        return Err("X11 握手包不完整（不足 12 字节）".into());
    }
    let mut header = [0u8; 12];
    header.copy_from_slice(&buf[..12]);
    let order = header[0];
    let name_len = read_u16_endian(order, [header[6], header[7]])? as usize;
    let data_len = read_u16_endian(order, [header[8], header[9]])? as usize;
    let total = x11_setup_total_len(&header)?;
    if buf.len() < total {
        return Err("X11 握手包数据截断".into());
    }

    let name_start = 12;
    let name_end = name_start + name_len;
    let data_start = name_end + pad4(name_len);
    let data_end = data_start + data_len;

    let incoming_name = &buf[name_start..name_end];
    let incoming_data = &buf[data_start..data_end];

    if incoming_name != MIT_MAGIC_COOKIE.as_bytes() || !ct_eq(incoming_data, expected_fake_cookie) {
        return Err("X11 认证 Cookie 校验失败，已拒绝未授权连接".into());
    }

    let (real_name, real_data) = match real_auth {
        Some((name, data)) => (name.as_bytes(), data),
        None => (&b""[..], &b""[..]),
    };
    let real_name_len = u16::try_from(real_name.len())
        .map_err(|_| "本地 X11 认证协议名过长".to_string())?;
    let real_data_len = u16::try_from(real_data.len())
        .map_err(|_| "本地 X11 认证数据过长".to_string())?;

    let new_name_pad = pad4(real_name.len());
    let new_data_pad = pad4(real_data.len());
    let trailing = &buf[total..];

    let mut out = Vec::with_capacity(
        12 + real_name.len() + new_name_pad + real_data.len() + new_data_pad + trailing.len(),
    );
    out.extend_from_slice(&header[..6]);
    out.extend_from_slice(&write_u16_endian(order, real_name_len)?);
    out.extend_from_slice(&write_u16_endian(order, real_data_len)?);
    out.extend_from_slice(&header[10..12]);
    out.extend_from_slice(real_name);
    out.resize(out.len() + new_name_pad, 0);
    out.extend_from_slice(real_data);
    out.resize(out.len() + new_data_pad, 0);
    out.extend_from_slice(trailing);

    Ok((out, total))
}

/// Per-SSH-connection X11 forwarding state shared between `SshHandler` and shell setup.
#[derive(Clone)]
pub struct X11SessionState {
    pub mode: X11ForwardMode,
    pub target: X11DisplayTarget,
    pub fake_cookie: [u8; 16],
    pub fake_cookie_hex: String,
    pub real_auth: Option<(String, Vec<u8>)>,
    expires_at: Option<std::time::Instant>,
    pub semaphore: Arc<tokio::sync::Semaphore>,
}

impl std::fmt::Debug for X11SessionState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("X11SessionState")
            .field("mode", &self.mode)
            .field("target", &self.target)
            .field("has_real_auth", &self.real_auth.is_some())
            .finish_non_exhaustive()
    }
}

const UNTRUSTED_LIFETIME: Duration = Duration::from_secs(20 * 60);

async fn generate_untrusted_cookie(
    executable: &Path,
    display: &str,
    target: &X11DisplayTarget,
) -> Result<(String, Vec<u8>), String> {
    // A fresh authority file prevents an unsuccessful generation from reusing a trusted cookie.
    let mut builder = tempfile::Builder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(std::fs::Permissions::from_mode(0o700));
    }
    let dir = builder
        .prefix("conch-xauth-")
        .tempdir()
        .map_err(|e| e.to_string())?;
    let authority = dir.path().join("authority");
    let mut cmd = tokio::process::Command::new(executable);
    cmd.arg("-f")
        .arg(&authority)
        .args([
            "generate",
            display,
            MIT_MAGIC_COOKIE,
            "untrusted",
            "timeout",
        ])
        .arg(UNTRUSTED_LIFETIME.as_secs().to_string())
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true);
    let status = tokio::time::timeout(X11_CONNECT_TIMEOUT, cmd.status())
        .await
        .map_err(|_| "xauth timed out".to_string())?
        .map_err(|e| e.to_string())?;
    if !status.success() {
        return Err(format!("xauth generate failed ({status})"));
    }
    read_display_cookie(&authority, target)
        .filter(|(_, data)| data.len() == 16)
        .ok_or_else(|| "xauth returned no matching untrusted cookie".to_string())
}

impl X11SessionState {
    /// Prepare X11 forwarding for a session. Returns `Ok(None)` when `mode == Off`.
    pub async fn prepare(mode: X11ForwardMode) -> Result<Option<Self>, String> {
        if !mode.is_enabled() {
            return Ok(None);
        }
        let display = tokio::task::spawn_blocking(local_display_name)
            .await
            .map_err(|e| e.to_string())??;
        let target = parse_display(&display)?;
        let (real_auth, expires_at) = if mode == X11ForwardMode::Untrusted {
            let executable =
                if cfg!(target_os = "macos") && Path::new("/opt/X11/bin/xauth").is_file() {
                    Path::new("/opt/X11/bin/xauth")
                } else {
                    Path::new("xauth")
                };
            let deadline = std::time::Instant::now() + UNTRUSTED_LIFETIME;
            (
                Some(generate_untrusted_cookie(executable, &display, &target).await?),
                Some(deadline),
            )
        } else {
            let trusted_target = target.clone();
            let cookie = tokio::task::spawn_blocking(move || load_local_xauth(&trusted_target))
                .await
                .map_err(|e| e.to_string())?;
            (cookie, None)
        };
        let mut fake_cookie = [0u8; 16];
        getrandom::fill(&mut fake_cookie)
            .map_err(|e| format!("生成 X11 会话随机 Cookie 失败：{e}"))?;
        let fake_cookie_hex: String = fake_cookie.iter().map(|b| format!("{b:02x}")).collect();
        Ok(Some(Self {
            mode,
            target,
            fake_cookie,
            fake_cookie_hex,
            real_auth,
            expires_at,
            semaphore: Arc::new(tokio::sync::Semaphore::new(MAX_CONCURRENT_X11_CHANNELS)),
        }))
    }
}

/// Handle an incoming `x11` channel opened by the remote SSH server.
pub async fn handle_incoming_x11_channel(
    state: X11SessionState,
    channel: russh::Channel<russh::client::Msg>,
    reply: russh::client::ChannelOpenHandle,
) {
    if state.expires_at.is_some_and(|deadline| std::time::Instant::now() >= deadline) {
        reply
            .reject(russh::ChannelOpenFailure::AdministrativelyProhibited)
            .await;
        return;
    }
    let Ok(permit) = state.semaphore.clone().try_acquire_owned() else {
        reply
            .reject(russh::ChannelOpenFailure::ResourceShortage)
            .await;
        return;
    };
    reply.accept().await;
    tokio::spawn(async move {
        let _permit = permit;
        let mut ch_stream = channel.into_stream();
        let mut header = [0u8; 12];
        let header_ok = tokio::time::timeout(X11_SETUP_TIMEOUT, ch_stream.read_exact(&mut header))
            .await
            .ok()
            .and_then(Result::ok)
            .is_some();
        if !header_ok {
            return;
        }
        let Ok(total_len) = x11_setup_total_len(&header) else {
            return;
        };
        let mut packet = vec![0u8; total_len];
        packet[..12].copy_from_slice(&header);
        if total_len > 12 {
            let rest_ok = tokio::time::timeout(
                X11_SETUP_TIMEOUT,
                ch_stream.read_exact(&mut packet[12..]),
            )
            .await
            .ok()
            .and_then(Result::ok)
            .is_some();
            if !rest_ok {
                return;
            }
        }
        let real_ref = state
            .real_auth
            .as_ref()
            .map(|(n, d)| (n.as_str(), d.as_slice()));
        let Ok((rewritten, _)) =
            rewrite_x11_setup_packet(&packet, &state.fake_cookie, real_ref)
        else {
            return;
        };

        match &state.target.transport {
            X11Transport::Unix(sock_path) => {
                #[cfg(unix)]
                {
                    let Ok(Ok(mut local)) = tokio::time::timeout(
                        X11_CONNECT_TIMEOUT,
                        tokio::net::UnixStream::connect(sock_path),
                    )
                    .await
                    else {
                        return;
                    };
                    if local.write_all(&rewritten).await.is_err() {
                        return;
                    }
                    let _ = tokio::io::copy_bidirectional(&mut ch_stream, &mut local).await;
                }
                #[cfg(not(unix))]
                {
                    let _ = sock_path;
                }
            }
            X11Transport::Tcp { host, port } => {
                let Ok(Ok(mut local)) = tokio::time::timeout(
                    X11_CONNECT_TIMEOUT,
                    tokio::net::TcpStream::connect((host.as_str(), *port)),
                )
                .await
                else {
                    return;
                };
                if local.write_all(&rewritten).await.is_err() {
                    return;
                }
                let _ = tokio::io::copy_bidirectional(&mut ch_stream, &mut local).await;
            }
        }
    });
}
