//! Enterprise SSH proxy transports: HTTP CONNECT, SOCKS5 (RFC 1928), and opt-in ProxyCommand.
//!
//! Security invariants:
//! - Target hosts and usernames are validated strictly before formatting headers or substituting `%h`/`%r`.
//! - HTTP CONNECT reads headers byte-by-byte until `\r\n\r\n` so zero SSH banner bytes are over-read.
//! - `ProxyCommand` tokenizes via `shell_words::split` BEFORE substituting `%h`/`%p`/`%r` (no `sh -c`
//!   shell injection, `%` forbidden in `argv[0]`, executable existence checked, `kill_on_drop(true)`).

use std::path::Path;
use std::pin::Pin;
use std::process::Stdio;
use std::task::{Context, Poll};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf};
use tokio::net::TcpStream;
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use base64::Engine;

const MAX_HTTP_HEADER_BYTES: usize = 16 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProxyConfig {
    Http { host: String, port: u16, credentials: Option<ProxyCredentials> },
    Socks5 { host: String, port: u16, credentials: Option<ProxyCredentials> },
    Command { template: String },
}

#[derive(Clone, PartialEq, Eq)]
pub struct ProxyCredentials {
    pub username: String,
    pub password: String,
}

impl std::fmt::Debug for ProxyCredentials {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ProxyCredentials([redacted])")
    }
}

impl ProxyCredentials {
    pub fn validate(&self, socks5: bool) -> Result<(), String> {
        if self.username.is_empty() || self.username.len() > 255
            || self.username.chars().any(char::is_control)
            || (!socks5 && self.username.contains(':'))
            || self.password.is_empty() || self.password.len() > if socks5 { 255 } else { 4096 }
        {
            return Err("SSH_PROXY_AUTH_INVALID".into());
        }
        Ok(())
    }
}

pub fn validate_proxy_host(host: &str) -> Result<&str, String> {
    let trimmed = host.trim();
    if trimmed.is_empty()
        || trimmed.len() > 253
        || trimmed
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || matches!(c, '/' | '\\' | '@' | '?' | '#'))
    {
        return Err("代理或目标主机名无效（包含非法或控制字符）".into());
    }
    Ok(trimmed)
}

pub fn validate_proxy_username(username: &str) -> Result<&str, String> {
    let trimmed = username.trim();
    if trimmed.is_empty()
        || trimmed.len() > 128
        || !trimmed
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '@' | '+'))
    {
        return Err("用户名包含无法安全传递给 ProxyCommand 的字符".into());
    }
    Ok(trimmed)
}

fn format_authority(host: &str, port: u16) -> String {
    if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

/// Connect to `target_host:target_port` via an HTTP/1.1 `CONNECT` proxy.
pub async fn connect_http_proxy(
    proxy_host: &str,
    proxy_port: u16,
    target_host: &str,
    target_port: u16,
    credentials: Option<&ProxyCredentials>,
    timeout: Duration,
) -> Result<TcpStream, String> {
    let proxy_host = validate_proxy_host(proxy_host)?;
    let target_host = validate_proxy_host(target_host)?;
    if proxy_port == 0 || target_port == 0 {
        return Err("代理端口或目标端口不能为 0".into());
    }
    if let Some(credentials) = credentials { credentials.validate(false)?; }
    tokio::time::timeout(timeout, async move {
        let mut stream = TcpStream::connect((proxy_host, proxy_port))
            .await
            .map_err(|e| format!("无法连接 HTTP 代理 {proxy_host}:{proxy_port}：{e}"))?;
        // connect_stream cannot configure the TCP socket hidden behind a proxy.
        if let Err(error) = stream.set_nodelay(true) {
            eprintln!("[conch] TCP_NODELAY unavailable: {error}");
        }
        let authority = format_authority(target_host, target_port);
        let authorization = credentials.map(|c| format!("Proxy-Authorization: Basic {}\r\n",
            base64::engine::general_purpose::STANDARD.encode(format!("{}:{}", c.username, c.password))
        )).unwrap_or_default();
        let req = format!(
            "CONNECT {authority} HTTP/1.1\r\nHost: {authority}\r\nProxy-Connection: Keep-Alive\r\n{authorization}\r\n"
        );
        stream
            .write_all(req.as_bytes())
            .await
            .map_err(|e| format!("发送 HTTP CONNECT 请求失败：{e}"))?;
        stream
            .flush()
            .await
            .map_err(|e| format!("刷新 HTTP CONNECT 请求失败：{e}"))?;

        // Read byte-by-byte until CRLFCRLF so we never consume bytes from the SSH banner that follows.
        let mut header = Vec::with_capacity(256);
        let mut byte = [0u8; 1];
        loop {
            let n = stream
                .read(&mut byte)
                .await
                .map_err(|e| format!("读取 HTTP 代理响应失败：{e}"))?;
            if n == 0 {
                return Err("HTTP 代理在完成握手前关闭了连接".into());
            }
            header.push(byte[0]);
            if header.ends_with(b"\r\n\r\n") {
                break;
            }
            if header.len() >= MAX_HTTP_HEADER_BYTES {
                return Err("HTTP 代理响应头过大（超过 16 KiB）".into());
            }
        }

        let header_str = String::from_utf8_lossy(&header);
        let status_line = header_str
            .lines()
            .next()
            .unwrap_or("")
            .trim_end_matches('\r');
        let mut parts = status_line.split_whitespace();
        let proto = parts.next().unwrap_or("");
        let code_str = parts.next().unwrap_or("");
        let code: u16 = code_str
            .parse()
            .map_err(|_| "HTTP 代理返回无效状态行".to_string())?;
        if code == 407 {
            return Err(if credentials.is_some() { "SSH_PROXY_AUTH_REJECTED" } else { "SSH_PROXY_AUTH_REQUIRED" }.into());
        }
        if !proto.starts_with("HTTP/1.") || !(200..300).contains(&code) {
            return Err(format!("HTTP 代理拒绝 CONNECT 隧道（状态码 {code}）"));
        }
        Ok(stream)
    })
    .await
    .map_err(|_| format!("HTTP 代理握手超时（{}s）", timeout.as_secs()))?
}

/// RFC 1928 CONNECT, optionally authenticated with RFC 1929 username/password.
pub async fn connect_socks5_proxy(
    proxy_host: &str,
    proxy_port: u16,
    target_host: &str,
    target_port: u16,
    credentials: Option<&ProxyCredentials>,
    timeout: Duration,
) -> Result<TcpStream, String> {
    let proxy_host = validate_proxy_host(proxy_host)?;
    let target_host = validate_proxy_host(target_host)?;
    if proxy_port == 0 || target_port == 0 {
        return Err("代理端口或目标端口不能为 0".into());
    }
    if let Some(credentials) = credentials { credentials.validate(true)?; }
    let host_bytes = target_host.as_bytes();
    if host_bytes.is_empty() || host_bytes.len() > 255 {
        return Err("SOCKS5 目标主机名长度超出协议限制（1..=255）".into());
    }
    tokio::time::timeout(timeout, async move {
        let mut stream = TcpStream::connect((proxy_host, proxy_port))
            .await
            .map_err(|e| format!("无法连接 SOCKS5 代理 {proxy_host}:{proxy_port}：{e}"))?;
        if let Err(error) = stream.set_nodelay(true) {
            eprintln!("[conch] TCP_NODELAY unavailable: {error}");
        }

        // Offer only the configured method; never silently downgrade credentialed connections.
        let method = if credentials.is_some() { 0x02 } else { 0x00 };
        stream
            .write_all(&[0x05, 0x01, method])
            .await
            .map_err(|e| format!("发送 SOCKS5 问候失败：{e}"))?;
        let mut greeting_reply = [0u8; 2];
        stream
            .read_exact(&mut greeting_reply)
            .await
            .map_err(|e| format!("读取 SOCKS5 问候响应失败：{e}"))?;
        if greeting_reply[0] != 0x05 {
            return Err(format!(
                "SOCKS5 代理版本不匹配：0x{:02x}",
                greeting_reply[0]
            ));
        }
        if greeting_reply[1] != method {
            return Err(if credentials.is_none() && greeting_reply[1] == 0x02 {
                "SSH_PROXY_AUTH_REQUIRED"
            } else { "SSH_PROXY_AUTH_METHOD_REJECTED" }.into());
        }
        if let Some(credentials) = credentials {
            let mut auth = Vec::with_capacity(3 + credentials.username.len() + credentials.password.len());
            auth.extend_from_slice(&[0x01, credentials.username.len() as u8]);
            auth.extend_from_slice(credentials.username.as_bytes());
            auth.push(credentials.password.len() as u8);
            auth.extend_from_slice(credentials.password.as_bytes());
            stream.write_all(&auth).await.map_err(|e| format!("SOCKS5 代理认证请求失败：{e}"))?;
            let mut result = [0; 2];
            stream.read_exact(&mut result).await.map_err(|e| format!("SOCKS5 代理认证响应失败：{e}"))?;
            if result != [0x01, 0x00] { return Err("SSH_PROXY_AUTH_REJECTED".into()); }
        }

        // 2. CONNECT request with ATYP=0x03 (DOMAINNAME)
        let mut req = Vec::with_capacity(7 + host_bytes.len());
        req.extend_from_slice(&[0x05, 0x01, 0x00, 0x03, host_bytes.len() as u8]);
        req.extend_from_slice(host_bytes);
        req.extend_from_slice(&target_port.to_be_bytes());
        stream
            .write_all(&req)
            .await
            .map_err(|e| format!("发送 SOCKS5 CONNECT 请求失败：{e}"))?;
        stream
            .flush()
            .await
            .map_err(|e| format!("刷新 SOCKS5 CONNECT 请求失败：{e}"))?;

        // 3. Reply header: [VER, REP, RSV, ATYP]
        let mut rep_hdr = [0u8; 4];
        stream
            .read_exact(&mut rep_hdr)
            .await
            .map_err(|e| format!("读取 SOCKS5 响应头失败：{e}"))?;
        if rep_hdr[0] != 0x05 {
            return Err(format!("SOCKS5 响应版本无效：0x{:02x}", rep_hdr[0]));
        }
        if rep_hdr[1] != 0x00 {
            let reason = match rep_hdr[1] {
                0x01 => "通用 SOCKS 服务器故障",
                0x02 => "规则集不允许连接",
                0x03 => "网络不可达",
                0x04 => "目标主机不可达",
                0x05 => "目标拒绝连接",
                0x06 => "TTL 已过期",
                0x07 => "不支持的命令",
                0x08 => "不支持的地址类型",
                _ => "未知错误",
            };
            return Err(format!(
                "SOCKS5 代理连接目标失败（0x{:02x}：{reason}）",
                rep_hdr[1]
            ));
        }

        // Consume exact BND.ADDR + BND.PORT bytes so stream aligns at SSH banner byte 0.
        match rep_hdr[3] {
            0x01 => {
                let mut rest = [0u8; 6];
                stream
                    .read_exact(&mut rest)
                    .await
                    .map_err(|e| format!("读取 SOCKS5 IPv4 绑定地址失败：{e}"))?;
            }
            0x03 => {
                let mut len = [0u8; 1];
                stream
                    .read_exact(&mut len)
                    .await
                    .map_err(|e| format!("读取 SOCKS5 域名长度失败：{e}"))?;
                let mut rest = vec![0u8; len[0] as usize + 2];
                stream
                    .read_exact(&mut rest)
                    .await
                    .map_err(|e| format!("读取 SOCKS5 域名绑定地址失败：{e}"))?;
            }
            0x04 => {
                let mut rest = [0u8; 18];
                stream
                    .read_exact(&mut rest)
                    .await
                    .map_err(|e| format!("读取 SOCKS5 IPv6 绑定地址失败：{e}"))?;
            }
            atyp => {
                return Err(format!("SOCKS5 响应包含无效地址类型：0x{atyp:02x}"));
            }
        }
        Ok(stream)
    })
    .await
    .map_err(|_| format!("SOCKS5 代理握手超时（{}s）", timeout.as_secs()))?
}

/// Duplex `AsyncRead + AsyncWrite` wrapper bridging a `ProxyCommand` subprocess's stdout/stdin.
/// Dropping the stream kills the subprocess via `kill_on_drop(true)`.
pub struct ProxyCommandStream {
    _child: Child,
    stdin: ChildStdin,
    stdout: ChildStdout,
}

impl Unpin for ProxyCommandStream {}

impl AsyncRead for ProxyCommandStream {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.stdout).poll_read(cx, buf)
    }
}

impl AsyncWrite for ProxyCommandStream {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        Pin::new(&mut self.stdin).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.stdin).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.stdin).poll_shutdown(cx)
    }
}

fn expand_token(token: &str, target_host: &str, target_port: u16, username: &str) -> Result<String, String> {
    let mut out = String::with_capacity(token.len() + 16);
    let mut chars = token.chars();
    let port_str = target_port.to_string();
    while let Some(c) = chars.next() {
        if c == '%' {
            match chars.next() {
                Some('%') => out.push('%'),
                Some('h') => out.push_str(target_host),
                Some('p') => out.push_str(&port_str),
                Some('r') => out.push_str(username),
                Some(other) => {
                    return Err(format!("ProxyCommand 包含不支持的占位符：%{other}"));
                }
                None => return Err("ProxyCommand 包含孤立的 '%' 占位符".into()),
            }
        } else {
            out.push(c);
        }
    }
    Ok(out)
}

pub fn executable_exists(program: &str) -> bool {
    let p = Path::new(program);
    if program.contains('/') || program.contains('\\') {
        return p.is_file();
    }
    let Some(path_var) = std::env::var_os("PATH") else {
        return false;
    };
    for dir in std::env::split_paths(&path_var) {
        let candidate = dir.join(program);
        if candidate.is_file() {
            return true;
        }
        #[cfg(windows)]
        {
            for ext in ["exe", "cmd", "bat"] {
                if dir.join(format!("{program}.{ext}")).is_file() {
                    return true;
                }
            }
        }
    }
    false
}

/// Parse and validate a `ProxyCommand` template into `(program, args)` with safe `%h`/`%p`/`%r` expansion.
pub fn build_proxy_command_argv(
    template: &str,
    target_host: &str,
    target_port: u16,
    username: &str,
) -> Result<(String, Vec<String>), String> {
    let clean = template.trim();
    if clean.is_empty() || clean.len() > 1024 || clean.chars().any(char::is_control) {
        return Err("ProxyCommand 模板无效（为空、过长或包含控制字符）".into());
    }
    let target_host = validate_proxy_host(target_host)?;
    if target_port == 0 {
        return Err("目标端口不能为 0".into());
    }
    let username = validate_proxy_username(username)?;

    let raw_tokens =
        shell_words::split(clean).map_err(|e| format!("ProxyCommand 引号或转义无效：{e}"))?;
    if raw_tokens.is_empty() {
        return Err("ProxyCommand 不能为空".into());
    }
    let program = raw_tokens[0].clone();
    if program.is_empty() || program.contains('%') {
        return Err("ProxyCommand 可执行文件名不能为空且不能包含占位符".into());
    }
    let mut args = Vec::with_capacity(raw_tokens.len().saturating_sub(1));
    for tok in &raw_tokens[1..] {
        args.push(expand_token(tok, target_host, target_port, username)?);
    }
    Ok((program, args))
}

/// Spawn a validated `ProxyCommand` child process (without `sh -c`) and return its stdio duplex stream.
pub fn spawn_proxy_command(
    template: &str,
    target_host: &str,
    target_port: u16,
    username: &str,
) -> Result<ProxyCommandStream, String> {
    let (program, args) = build_proxy_command_argv(template, target_host, target_port, username)?;
    if !executable_exists(&program) {
        return Err(format!("找不到 ProxyCommand 可执行文件：{program}"));
    }
    let mut cmd = Command::new(&program);
    cmd.args(&args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    #[cfg(windows)]
    cmd.creation_flags(0x08000000);

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("启动 ProxyCommand「{program}」失败：{e}"))?;
    let stdin = child
        .stdin
        .take()
        .ok_or_else(|| "无法打开 ProxyCommand stdin".to_string())?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| "无法打开 ProxyCommand stdout".to_string())?;
    Ok(ProxyCommandStream {
        _child: child,
        stdin,
        stdout,
    })
}
