//! Native Mosh UDP roaming bootstrapper built on top of Conch's verified `russh` transport.
//!
//! Security & reliability invariants:
//! - Always bootstraps `mosh-server` over Conch's already-authenticated, host-key-verified `russh`
//!   handle (retaining TOFU host-key pinning, OS Keychain auth, MFA/2FA, and `legacy_crypto`).
//! - Uses Conch's built-in pure-Rust `conch-mosh` UDP SSP client by default (zero local install).
//! - Keeps an explicit `CONCH_MOSH_CLIENT` escape hatch for side-by-side benchmarking against
//!   C++ `mosh-client`, never passing `MOSH_KEY` on process argv.
//! - Rejects malformed `MOSH CONNECT` lines (invalid port or non-base64 key).

use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

/// Normalize a persisted per-host Mosh transport mode (`"off" | "auto" | "force"`).
pub fn normalize_mosh_mode(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "auto" => "auto".into(),
        "force" => "force".into(),
        _ => "off".into(),
    }
}

/// Validated `MOSH CONNECT <port> <key>` bootstrap ticket returned by remote `mosh-server`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MoshConnectTicket {
    pub port: u16,
    pub key: String,
}

fn is_valid_mosh_key(key: &str) -> bool {
    // Mosh 128-bit AES-OCB session key encoded as 22 unpadded base64 chars.
    key.len() == 22
        && key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'+' || b == b'/')
}

/// Parse `MOSH CONNECT <port> <key>` from `mosh-server` stdout/stderr output.
pub fn parse_mosh_connect(output: &str) -> Result<MoshConnectTicket, String> {
    for raw_line in output.lines() {
        let line = raw_line.trim();
        let Some(rest) = line.strip_prefix("MOSH CONNECT ") else {
            continue;
        };
        let mut parts = rest.split_whitespace();
        let Some(port_str) = parts.next() else {
            return Err("远端 mosh-server 返回了无效的端口字段".into());
        };
        let Some(key_str) = parts.next() else {
            return Err("远端 mosh-server 缺少会话密钥字段".into());
        };
        if parts.next().is_some() {
            return Err("远端 mosh-server 返回了异常的握手格式".into());
        }
        let port: u16 = port_str
            .parse()
            .ok()
            .filter(|&p| p > 0)
            .ok_or_else(|| format!("远端 mosh-server 返回了非法端口：{port_str}"))?;
        if !is_valid_mosh_key(key_str) {
            return Err("远端 mosh-server 返回了非法的 128-bit 会话密钥".into());
        }
        return Ok(MoshConnectTicket {
            port,
            key: key_str.to_string(),
        });
    }
    if output.contains("__CONCH_MOSH_MISSING__") {
        return Err(
            "远端主机未安装 mosh-server（可在远端安装：apt install mosh 或 yum install mosh）"
                .into(),
        );
    }
    let hint: String = output
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .take(3)
        .collect::<Vec<_>>()
        .join(" | ");
    if hint.is_empty() {
        Err("远端未能启动 mosh-server（未收到 MOSH CONNECT 握手）".into())
    } else {
        Err(format!("远端启动 mosh-server 失败：{hint}"))
    }
}

fn is_executable_file(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

fn resolve_external_mosh_client(explicit: Option<&str>) -> Option<PathBuf> {
    let raw = explicit?.trim();
    if raw.is_empty() {
        return None;
    }
    let p = PathBuf::from(raw);
    is_executable_file(&p).then_some(p)
}

/// Locate an external `mosh-client` binary ONLY when `CONCH_MOSH_CLIENT` is explicitly set
/// (escape hatch for side-by-side benchmarking against C++ `mosh-client`).
///
/// By default Conch uses its built-in zero-install native Rust Mosh SSP client (`conch-mosh`).
pub fn find_external_mosh_client() -> Option<PathBuf> {
    let explicit = std::env::var("CONCH_MOSH_CLIENT").ok();
    resolve_external_mosh_client(explicit.as_deref())
}

/// Connect directly to a remote `mosh-server` over UDP using Conch's built-in pure-Rust
/// `conch-mosh` SSP client (AES-128-OCB3 + SRTT retransmission + transparent socket roaming).
pub async fn connect_native_mosh(
    ip: &str,
    ticket: &MoshConnectTicket,
    cols: u16,
    rows: u16,
) -> Result<(conch_mosh::MoshHandle, mpsc::Receiver<conch_mosh::MoshEvent>), String> {
    let trimmed = ip.trim().trim_matches(['[', ']']);
    let ip_addr: IpAddr = trimmed
        .parse()
        .map_err(|e| format!("无效的 Mosh 目标 IP（{trimmed}）：{e}"))?;
    let remote_addr = SocketAddr::new(ip_addr, ticket.port);
    let cfg = conch_mosh::MoshConfig::new(remote_addr, ticket.key.clone(), cols, rows);
    conch_mosh::connect(cfg).await.map_err(|e| {
        format!(
            "内置 Mosh UDP 握手失败（{remote_addr}，请确认防火墙已放行 UDP 60000-61000）：{e}"
        )
    })
}

/// Resolve a hostname to an IP string suitable for native Mosh UDP or `mosh-client <ip> <port>`.
pub async fn resolve_mosh_ip(host: &str) -> Result<String, String> {
    let trimmed = host.trim().trim_matches(['[', ']']);
    if let Ok(ip) = trimmed.parse::<IpAddr>() {
        return Ok(ip.to_string());
    }
    let addrs: Vec<_> = tokio::net::lookup_host((trimmed, 22))
        .await
        .map_err(|e| format!("无法解析 Mosh 目标主机 IP（{trimmed}）：{e}"))?
        .collect();
    // Prefer IPv4 when dual-stack is available because most remote firewalls expose UDP 60000-61000 on IPv4.
    if let Some(v4) = addrs.iter().find(|a| a.is_ipv4()) {
        return Ok(v4.ip().to_string());
    }
    addrs
        .first()
        .map(|a| a.ip().to_string())
        .ok_or_else(|| format!("未解析到 {trimmed} 的可用 IP 地址"))
}

/// Build the remote POSIX command that launches `mosh-server` (optionally attaching a tmux session).
pub(crate) fn remote_bootstrap_command(persistent: Option<&str>) -> Result<String, String> {
    let tail = match persistent {
        Some(name) => {
            if !crate::shell_integration::tmux_name(name) {
                return Err("无效的持久会话名称".into());
            }
            format!(" -- tmux new-session -A -s '{name}'")
        }
        None => String::new(),
    };
    Ok(format!(
        "PATH=\"$PATH:/usr/local/bin:/opt/homebrew/bin:/usr/bin:/bin\"; \
         MS=\"$(command -v mosh-server 2>/dev/null || true)\"; \
         if [ -z \"$MS\" ]; then printf '__CONCH_MOSH_MISSING__\\n'; exit 127; fi; \
         \"$MS\" new -s -c 256 -l LANG=en_US.UTF-8{tail}"
    ))
}

/// Launch `mosh-server` over an already-authenticated `russh` session handle.
pub async fn bootstrap_mosh_server(
    handle: &russh::client::Handle<crate::ssh::SshHandler>,
    persistent: Option<&str>,
) -> Result<MoshConnectTicket, String> {
    let cmd = remote_bootstrap_command(persistent)?;
    let cancel = CancellationToken::new();
    let (output, _code, interrupted, _truncated) =
        crate::ssh::exec_once(handle, &cmd, 12, &cancel).await?;
    if interrupted {
        return Err("远端启动 mosh-server 超时或被中断".into());
    }
    parse_mosh_connect(&output)
}

/// Build a `portable_pty::CommandBuilder` for external `mosh-client` with `MOSH_KEY` strictly in env.
pub fn build_mosh_client_command(
    client_bin: &Path,
    ip: &str,
    ticket: &MoshConnectTicket,
) -> portable_pty::CommandBuilder {
    let mut cmd = portable_pty::CommandBuilder::new(client_bin);
    cmd.args([ip, &ticket.port.to_string()]);
    cmd.env("MOSH_KEY", &ticket.key);
    cmd.env("TERM", "xterm-256color");
    cmd.env("MOSH_TITLE_NOPREFIX", "1");
    #[cfg(target_os = "macos")]
    cmd.env("LC_CTYPE", "UTF-8");
    cmd
}
