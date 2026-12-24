use super::*;

impl ToolExecutor {
    pub(super) async fn tool_net_check(&self, args: &Value) -> Result<String, String> {
        let targets = args
            .get("targets")
            .and_then(Value::as_array)
            .ok_or_else(|| "missing required array argument 'targets'".to_string())?;
        if targets.is_empty() {
            return Err("'targets' array must contain at least 1 target".to_string());
        }
        if targets.len() > MAX_NET_CHECK_TARGETS {
            return Err(format!(
                "too many targets: max {MAX_NET_CHECK_TARGETS}, got {}",
                targets.len()
            ));
        }

        let mut specs = Vec::with_capacity(targets.len());
        for (idx, item) in targets.iter().enumerate() {
            let host = item
                .get("host")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| format!("target[{idx}] missing required 'host'"))?;
            if host.len() > 253 || host.chars().any(|c| c.is_whitespace() || c.is_control()) {
                return Err(format!("target[{idx}] has invalid host '{host}'"));
            }
            let port = item
                .get("port")
                .and_then(Value::as_u64)
                .and_then(|p| u16::try_from(p).ok())
                .filter(|&p| p > 0)
                .ok_or_else(|| format!("target[{idx}] missing valid 'port' (1..=65535)"))?;
            let scheme = item
                .get("scheme")
                .and_then(Value::as_str)
                .map(|s| s.trim().to_ascii_lowercase())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "tcp".to_string());
            if !matches!(scheme.as_str(), "tcp" | "http" | "https") {
                return Err(format!(
                    "target[{idx}] invalid scheme '{scheme}' (expected tcp, http, or https)"
                ));
            }
            let path = item
                .get("path")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("/")
                .to_string();
            if !path.starts_with('/')
                || path.len() > 512
                || path
                    .chars()
                    .any(|c| c.is_whitespace() || c.is_control() || c == '\0')
            {
                return Err(format!("target[{idx}] invalid HTTP path '{path}'"));
            }
            let timeout_ms = item
                .get("timeout_ms")
                .and_then(Value::as_u64)
                .unwrap_or(2000)
                .clamp(200, 5000);
            specs.push(NetCheckTarget {
                host: host.to_string(),
                port,
                scheme,
                path,
                timeout: Duration::from_millis(timeout_ms),
            });
        }

        let results = join_all(specs.into_iter().map(run_single_net_check)).await;
        let checked = results.len();
        let healthy = results
            .iter()
            .filter(|r| r.get("ok").and_then(Value::as_bool) == Some(true))
            .count();

        Ok(json!({
            "checked": checked,
            "healthy": healthy,
            "results": results,
        })
        .to_string())
    }
}

struct NetCheckTarget {
    host: String,
    port: u16,
    scheme: String,
    path: String,
    timeout: Duration,
}

fn is_forbidden_metadata_host(host: &str) -> bool {
    let bare = host
        .trim()
        .trim_matches(['[', ']'])
        .trim_end_matches('.')
        .to_ascii_lowercase();
    matches!(
        bare.as_str(),
        "metadata.google.internal"
            | "metadata.goog"
            | "metadata"
            | "instance-data"
            | "metadata.azure.com"
            | "169.254.169.254"
            | "100.100.100.200"
    ) || bare.ends_with(".metadata.google.internal")
        || bare.starts_with("169.254.")
}

/// Reject cloud metadata endpoints (`169.254.169.254`, `100.100.100.200`), link-local ranges
/// (`169.254.0.0/16`, `fe80::/10`), IPv4-mapped metadata addresses, and unspecified addresses.
pub fn is_forbidden_metadata_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_forbidden_metadata_v4(v4),
        IpAddr::V6(v6) => is_forbidden_metadata_v6(v6),
    }
}

fn is_forbidden_metadata_v4(v4: Ipv4Addr) -> bool {
    let o = v4.octets();
    v4.is_link_local()
        || v4.is_unspecified()
        || o == [169, 254, 169, 254]
        || o == [100, 100, 100, 200]
}

fn is_forbidden_metadata_v6(v6: Ipv6Addr) -> bool {
    if v6.is_unspecified() {
        return true;
    }
    let segs = v6.segments();
    // fe80::/10 link-local
    if (segs[0] & 0xffc0) == 0xfe80 {
        return true;
    }
    // IPv4-mapped ::ffff:a.b.c.d
    if let Some(v4) = v6.to_ipv4_mapped() {
        return is_forbidden_metadata_v4(v4);
    }
    false
}

fn shared_tls_connector() -> &'static TlsConnector {
    static CONN: OnceLock<TlsConnector> = OnceLock::new();
    CONN.get_or_init(|| {
        let _ = rustls::crypto::ring::default_provider().install_default();
        let root_store = rustls::RootCertStore {
            roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
        };
        let cfg = rustls::ClientConfig::builder()
            .with_root_certificates(root_store)
            .with_no_client_auth();
        TlsConnector::from(Arc::new(cfg))
    })
}

async fn run_single_net_check(target: NetCheckTarget) -> Value {
    let started = Instant::now();
    let fail = |err: String| {
        json!({
            "host": target.host,
            "port": target.port,
            "scheme": target.scheme,
            "ok": false,
            "rtt_ms": started.elapsed().as_millis() as u64,
            "error": redact_text(&err),
        })
    };

    if is_forbidden_metadata_host(&target.host) {
        return fail("blocked cloud metadata host (SSRF protection)".to_string());
    }
    let bare_host = target.host.trim_matches(['[', ']']);
    if let Ok(ip) = bare_host.parse::<IpAddr>() {
        if is_forbidden_metadata_ip(ip) {
            return fail("blocked link-local or cloud metadata IP (SSRF protection)".to_string());
        }
    }

    let lookup_res = time::timeout(
        target.timeout,
        tokio::net::lookup_host((bare_host, target.port)),
    )
    .await;
    let addrs: Vec<std::net::SocketAddr> = match lookup_res {
        Ok(Ok(iter)) => iter.collect(),
        Ok(Err(e)) => return fail(format!("DNS lookup failed: {e}")),
        Err(_) => return fail("DNS lookup timed out".to_string()),
    };
    if addrs.is_empty() {
        return fail("DNS returned no addresses".to_string());
    }
    for a in &addrs {
        if is_forbidden_metadata_ip(a.ip()) {
            return fail(
                "DNS resolved to link-local or cloud metadata IP (SSRF protection)".to_string(),
            );
        }
    }

    let connect_addr = addrs[0];
    let remaining = target
        .timeout
        .saturating_sub(started.elapsed())
        .max(Duration::from_millis(50));
    let stream = match time::timeout(remaining, TcpStream::connect(connect_addr)).await {
        Ok(Ok(s)) => s,
        Ok(Err(e)) => return fail(format!("TCP connect failed: {e}")),
        Err(_) => return fail("TCP connect timed out".to_string()),
    };
    let _ = stream.set_nodelay(true);

    if target.scheme == "tcp" {
        return json!({
            "host": target.host,
            "port": target.port,
            "scheme": "tcp",
            "ok": true,
            "rtt_ms": started.elapsed().as_millis() as u64,
        });
    }

    let host_header = if (target.scheme == "http" && target.port == 80)
        || (target.scheme == "https" && target.port == 443)
    {
        target.host.clone()
    } else {
        format!("{}:{}", target.host, target.port)
    };
    let req_bytes = format!(
        "GET {} HTTP/1.1\r\nHost: {}\r\nUser-Agent: conch-probe\r\nAccept: */*\r\nConnection: close\r\n\r\n",
        target.path, host_header
    );

    let remaining = target
        .timeout
        .saturating_sub(started.elapsed())
        .max(Duration::from_millis(50));

    let http_res = if target.scheme == "http" {
        time::timeout(remaining, send_http_probe(stream, req_bytes.as_bytes())).await
    } else {
        let server_name = match rustls::pki_types::ServerName::try_from(bare_host.to_string()) {
            Ok(sn) => sn,
            Err(_) => return fail(format!("invalid TLS SNI server name '{bare_host}'")),
        };
        let connector = shared_tls_connector();
        time::timeout(remaining, async move {
            let tls_stream = connector
                .connect(server_name, stream)
                .await
                .map_err(|e| format!("TLS handshake failed: {e}"))?;
            send_http_probe(tls_stream, req_bytes.as_bytes()).await
        })
        .await
    };

    match http_res {
        Ok(Ok((status_code, preview))) => {
            let ok = (200..400).contains(&status_code);
            json!({
                "host": target.host,
                "port": target.port,
                "scheme": target.scheme,
                "ok": ok,
                "rtt_ms": started.elapsed().as_millis() as u64,
                "status_code": status_code,
                "preview": redact_text(&preview),
            })
        }
        Ok(Err(e)) => fail(e),
        Err(_) => fail("HTTP/HTTPS request timed out".to_string()),
    }
}

async fn send_http_probe<S>(mut stream: S, req_bytes: &[u8]) -> Result<(u16, String), String>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    stream
        .write_all(req_bytes)
        .await
        .map_err(|e| format!("HTTP write failed: {e}"))?;
    let _ = stream.flush().await;

    let mut buf = Vec::with_capacity(4096);
    let mut chunk = [0u8; 1024];
    while buf.len() < 4096 {
        match stream.read(&mut chunk).await {
            Ok(0) => break,
            Ok(n) => {
                let take = n.min(4096 - buf.len());
                buf.extend_from_slice(&chunk[..take]);
            }
            Err(_) if !buf.is_empty() => break,
            Err(e) => return Err(format!("HTTP read failed: {e}")),
        }
    }
    if buf.is_empty() {
        return Err("empty HTTP response".to_string());
    }

    let text = String::from_utf8_lossy(&buf);
    let status_line = text.lines().next().unwrap_or("");
    let status_code = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse::<u16>().ok())
        .ok_or_else(|| format!("malformed HTTP status line: '{status_line}'"))?;

    let body_or_head = text
        .split_once("\r\n\r\n")
        .map(|(_, b)| b)
        .or_else(|| text.split_once("\n\n").map(|(_, b)| b))
        .unwrap_or(&text);
    let preview = truncate_chars(body_or_head.trim(), MAX_NET_HTTP_PREVIEW_BYTES);
    Ok((status_code, preview))
}
