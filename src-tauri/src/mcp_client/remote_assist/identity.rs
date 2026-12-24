use super::*;

pub(super) fn detect_lan_ipv4s() -> Vec<String> {
    let mut candidates = Vec::new();
    for interface in if_addrs::get_if_addrs().unwrap_or_default() {
        let IpAddr::V4(ip) = interface.ip() else {
            continue;
        };
        if !interface.is_oper_up()
            || interface.is_p2p()
            || ip.is_loopback()
            || ip.is_unspecified()
            || ip.is_link_local()
            || ip.is_multicast()
            || matches!(ip.octets(), [198, 18 | 19, ..])
        {
            continue;
        }
        candidates.push((!ip.is_private(), interface.index.unwrap_or(u32::MAX), ip));
    }
    candidates.sort_unstable();
    let mut seen = std::collections::HashSet::new();
    candidates
        .into_iter()
        .filter(|(_, _, ip)| seen.insert(*ip))
        .map(|(_, _, ip)| ip.to_string())
        .collect()
}

/// Validate a Remote Assist relay WebSocket URL with TLS-by-default and SSRF protections.
///
/// - Rejects empty strings, lengths > 2048, control characters, and embedded userinfo.
/// - Allows `wss://`; allows plaintext `ws://` ONLY for loopback (`localhost`, `127.0.0.1`, `[::1]`)
///   unless `allow_insecure_ws == true`.
/// - Blocks cloud metadata hostnames and link-local / metadata IP literals.
pub fn validate_assist_relay_url(raw: &str, allow_insecure_ws: bool) -> Result<Url, String> {
    let clean = raw.trim();
    if clean.is_empty() || clean.len() > 2048 || clean.chars().any(char::is_control) {
        return Err("Remote Assist 中继 URL 无效".into());
    }
    let parsed = Url::parse(clean).map_err(|_| "Remote Assist 中继 URL 格式无效".to_string())?;
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err("Remote Assist 中继 URL 不允许包含嵌入式凭据".into());
    }

    let host_str = parsed
        .host_str()
        .filter(|h| !h.is_empty())
        .ok_or_else(|| "Remote Assist 中继 URL 缺少有效主机名".to_string())?;
    let bare_host = host_str.trim_matches(&['[', ']'][..]);
    let lower_host = bare_host.trim_end_matches('.').to_ascii_lowercase();

    if matches!(
        lower_host.as_str(),
        "metadata.google.internal"
            | "metadata.goog"
            | "metadata"
            | "instance-data"
            | "metadata.azure.com"
    ) || lower_host.ends_with(".metadata.google.internal")
        || lower_host.starts_with("169.254.")
    {
        return Err("拒绝访问云元数据地址（SSRF 防护）".into());
    }

    let is_loopback = match parsed.host() {
        Some(Host::Ipv4(v4)) => {
            if is_forbidden_metadata_ip(IpAddr::V4(v4)) {
                return Err("拒绝访问链路本地或云元数据 IP（SSRF 防护）".into());
            }
            v4.is_loopback()
        }
        Some(Host::Ipv6(v6)) => {
            if is_forbidden_metadata_ip(IpAddr::V6(v6)) {
                return Err("拒绝访问链路本地或云元数据 IP（SSRF 防护）".into());
            }
            v6.is_loopback()
        }
        Some(Host::Domain(_)) => {
            if let Ok(ip) = bare_host.parse::<IpAddr>() {
                if is_forbidden_metadata_ip(ip) {
                    return Err("拒绝访问链路本地或云元数据 IP（SSRF 防护）".into());
                }
                ip.is_loopback()
            } else {
                lower_host == "localhost"
            }
        }
        None => return Err("Remote Assist 中继 URL 缺少有效主机名".into()),
    };

    match parsed.scheme() {
        "wss" => Ok(parsed),
        "ws" => {
            if is_loopback || allow_insecure_ws {
                Ok(parsed)
            } else {
                Err(format!(
                    "非本机中继地址「{host_str}」禁止使用明文 ws://，请改用 wss:// 或显式开启允许明文连接"
                ))
            }
        }
        other => Err(format!(
            "不支持的中继协议「{other}」（仅支持 wss:// 或本机 ws://）"
        )),
    }
}

pub(super) async fn check_relay_dns_ssrf(url: &Url) -> Result<(), String> {
    if let (Some(Host::Domain(host)), Some(port)) = (url.host(), url.port_or_known_default()) {
        if let Ok(addrs) = tokio::net::lookup_host((host, port)).await {
            for addr in addrs {
                if is_forbidden_metadata_ip(addr.ip()) {
                    return Err(
                        "Remote Assist 中继主机名解析到受保护的链路本地/元数据地址（SSRF 防护）"
                            .into(),
                    );
                }
            }
        }
    }
    Ok(())
}

fn load_or_create_keychain_identity() -> Result<ControllerIdentity, String> {
    match crate::secrets::get(IDENTITY_SECRET_KEY) {
        Ok(Some(raw_b64)) if !raw_b64.trim().is_empty() => {
            if let Ok(mut pkcs8) = B64.decode(raw_b64.trim()) {
                let parsed = ControllerIdentity::from_pkcs8(&pkcs8);
                scrub_bytes(&mut pkcs8);
                if let Ok(id) = parsed {
                    return Ok(id);
                }
            }
            // Stored entry was invalid/corrupt; regenerate and attempt to persist.
            let (id, mut pkcs8) = ControllerIdentity::generate()?;
            let encoded = B64.encode(&pkcs8);
            scrub_bytes(&mut pkcs8);
            let _ = crate::secrets::set(IDENTITY_SECRET_KEY, &encoded);
            Ok(id)
        }
        Ok(_) => {
            let (id, mut pkcs8) = ControllerIdentity::generate()?;
            let encoded = B64.encode(&pkcs8);
            scrub_bytes(&mut pkcs8);
            if let Err(err) = crate::secrets::set(IDENTITY_SECRET_KEY, &encoded) {
                eprintln!(
                    "[conch] remote_assist keychain store unavailable, falling back to in-memory identity: {err}"
                );
            }
            Ok(id)
        }
        Err(err) => {
            // Headless CI / unconfigured scope / locked Keychain: cleanly fall back to in-memory key.
            eprintln!(
                "[conch] remote_assist keychain read unavailable, falling back to in-memory identity: {err}"
            );
            let (id, mut pkcs8) = ControllerIdentity::generate()?;
            scrub_bytes(&mut pkcs8);
            Ok(id)
        }
    }
}

impl RemoteAssistManager {
    pub(super) async fn ensure_identity(&self) -> Result<Arc<ControllerIdentity>, String> {
        let mut guard = self.identity.lock().await;
        if let Some(id) = guard.as_ref() {
            return Ok(Arc::clone(id));
        }

        let id = if self.use_keychain_identity {
            tokio::task::spawn_blocking(load_or_create_keychain_identity)
                .await
                .map_err(|e| format!("加载 Remote Assist 控制器身份失败：{e}"))??
        } else {
            let (id, mut pkcs8) = ControllerIdentity::generate()?;
            scrub_bytes(&mut pkcs8);
            id
        };

        let arc = Arc::new(id);
        let meta = RemoteAssistIdentity {
            public_key: arc.public_key_encoded(),
            fingerprint: arc.fingerprint(),
        };
        if let Ok(mut inner) = self.state.lock() {
            inner.controller_identity = Some(meta.clone());
            inner.status.controller_public_key = Some(meta.public_key);
            inner.status.controller_fingerprint = Some(meta.fingerprint);
        }
        *guard = Some(Arc::clone(&arc));
        Ok(arc)
    }

    /// Return the controller's persistent Ed25519 public key and SHA-256 fingerprint.
    pub async fn identity(&self) -> Result<RemoteAssistIdentity, String> {
        let id = self.ensure_identity().await?;
        Ok(RemoteAssistIdentity {
            public_key: id.public_key_encoded(),
            fingerprint: id.fingerprint(),
        })
    }
}
