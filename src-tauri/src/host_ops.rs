//! M3 Host Bare-Metal Operations, Reverse Proxy (Nginx/Caddy/HAProxy) Inspection & Safe Reload,
//! and Pure-Rust X.509 TLS Certificate Chain Inspection (Direct & via SSH Tunnel).

use crate::{
    infra_transport::{self, InfraChannel},
    pty::SessionManager,
    redact::redact_sensitive,
    store::Store,
};
use chrono::{DateTime, NaiveDateTime, Utc};
use rustls::{
    client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    pki_types::{CertificateDer, ServerName, UnixTime},
    ClientConfig, DigitallySignedStruct, Error as TlsError, SignatureScheme,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tauri::State;
use tokio_rustls::TlsConnector;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostServiceItem {
    pub manager: String, // "systemd" | "pm2" | "supervisor" | "launchd"
    pub name: String,
    pub state: String, // "active" | "inactive" | "failed" | ...
    pub sub_state: String,
    pub description: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostCronEntry {
    pub source: String,
    pub schedule: String,
    pub command: String,
    pub next_run: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProxyVhost {
    pub server_names: String,
    pub listen: String,
    pub proxy_pass: String,
    pub ssl_cert: String,
    pub source_file: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostProxySummary {
    pub engine: String, // "nginx" | "caddy" | "haproxy" | "none"
    pub version: String,
    pub config_path: String,
    pub vhosts: Vec<ProxyVhost>,
    pub upstreams: Vec<String>,
    pub raw_excerpt: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostProxyActionResult {
    pub ok: bool,
    pub validated: bool,
    pub reloaded: bool,
    pub output: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TlsCertInfo {
    pub target: String,
    pub subject: String,
    pub issuer: String,
    pub sans: Vec<String>,
    pub not_before: String,
    pub not_after: String,
    pub days_remaining: i64,
    pub expired: bool,
    pub warning: bool,
    pub sha256_fingerprint: String,
    pub chain_length: usize,
    pub protocol_version: String,
    pub elapsed_ms: u64,
}

pub fn validate_service_name(name: &str) -> Result<String, String> {
    let clean = name.trim();
    if clean.is_empty()
        || clean.len() > 160
        || clean.starts_with('-')
        || !clean
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._-@:/".contains(c))
    {
        return Err(format!("服务名称包含非法字符：{clean}"));
    }
    Ok(clean.to_string())
}

pub fn parse_services_output(raw: &str) -> Vec<HostServiceItem> {
    let mut out = Vec::new();
    let mut section = "";
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed == "===SYSTEMD===" {
            section = "systemd";
            continue;
        }
        if trimmed == "===PM2===" {
            section = "pm2";
            continue;
        }
        if trimmed == "===SUPERVISOR===" {
            section = "supervisor";
            continue;
        }
        if trimmed == "===LAUNCHD===" {
            section = "launchd";
            continue;
        }
        if trimmed.is_empty() {
            continue;
        }
        match section {
            "systemd" => {
                let parts: Vec<&str> = trimmed.split_whitespace().collect();
                if parts.len() >= 4 {
                    out.push(HostServiceItem {
                        manager: "systemd".into(),
                        name: parts[0].to_string(),
                        state: parts[2].to_string(),
                        sub_state: parts[3].to_string(),
                        description: parts[4..].join(" "),
                    });
                }
            }
            "pm2" => {
                let parts: Vec<&str> = trimmed.split('\t').collect();
                if parts.len() >= 2 {
                    out.push(HostServiceItem {
                        manager: "pm2".into(),
                        name: parts[0].to_string(),
                        state: parts[1].to_string(),
                        sub_state: parts.get(2).copied().unwrap_or("").to_string(),
                        description: parts.get(3).copied().unwrap_or("pm2 process").to_string(),
                    });
                }
            }
            "supervisor" => {
                let parts: Vec<&str> = trimmed.split_whitespace().collect();
                if parts.len() >= 2 {
                    out.push(HostServiceItem {
                        manager: "supervisor".into(),
                        name: parts[0].to_string(),
                        state: parts[1].to_ascii_lowercase(),
                        sub_state: parts[1].to_string(),
                        description: parts[2..].join(" "),
                    });
                }
            }
            "launchd" => {
                let parts: Vec<&str> = trimmed.split_whitespace().collect();
                if parts.len() >= 3 && parts[0] != "PID" {
                    let running = parts[0] != "-";
                    out.push(HostServiceItem {
                        manager: "launchd".into(),
                        name: parts[2].to_string(),
                        state: if running { "active" } else { "inactive" }.into(),
                        sub_state: if running {
                            format!("pid {}", parts[0])
                        } else {
                            format!("exit {}", parts[1])
                        },
                        description: "macOS launchd".into(),
                    });
                }
            }
            _ => {}
        }
    }
    out.truncate(200);
    out
}

pub fn parse_cron_output(raw: &str) -> Vec<HostCronEntry> {
    let mut out = Vec::new();
    let mut section = "";
    for line in raw.lines() {
        let t = line.trim();
        if t == "===USER_CRON===" {
            section = "user crontab";
            continue;
        }
        if t == "===SYS_CRON===" {
            section = "/etc/crontab";
            continue;
        }
        if t == "===TIMERS===" {
            section = "systemd timer";
            continue;
        }
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        if section == "systemd timer" {
            let cols: Vec<&str> = t.split('\t').collect();
            if cols.len() >= 2 {
                out.push(HostCronEntry {
                    source: section.into(),
                    schedule: cols.get(1).copied().unwrap_or("").to_string(),
                    command: cols[0].to_string(),
                    next_run: cols.get(2).copied().unwrap_or("").to_string(),
                });
            }
            continue;
        }
        if t.contains('=') && !t.starts_with('@') && !t.chars().next().is_some_and(|c| c.is_ascii_digit() || c == '*') {
            continue;
        }
        let parts: Vec<&str> = t.split_whitespace().collect();
        if t.starts_with('@') && parts.len() >= 2 {
            out.push(HostCronEntry {
                source: section.into(),
                schedule: parts[0].to_string(),
                command: parts[1..].join(" "),
                next_run: String::new(),
            });
        } else if parts.len() >= 6 {
            out.push(HostCronEntry {
                source: section.into(),
                schedule: parts[0..5].join(" "),
                command: parts[5..].join(" "),
                next_run: String::new(),
            });
        }
    }
    out.truncate(150);
    out
}

pub fn parse_nginx_summary(raw: &str) -> HostProxySummary {
    let mut engine = "none".to_string();
    let mut version = String::new();
    let mut config_path = String::new();
    let mut config_lines = Vec::new();
    let mut in_dump = false;

    for line in raw.lines() {
        let t = line.trim();
        if let Some(v) = t.strip_prefix("ENGINE=") {
            engine = v.trim().to_string();
        } else if let Some(v) = t.strip_prefix("VERSION=") {
            version = v.trim().to_string();
        } else if let Some(v) = t.strip_prefix("CONFIG=") {
            config_path = v.trim().to_string();
        } else if t == "===DUMP===" {
            in_dump = true;
        } else if in_dump {
            config_lines.push(line);
        }
    }

    let mut vhosts = Vec::new();
    let mut upstreams = Vec::new();
    let mut cur_file = config_path.clone();
    let mut in_server = false;
    let mut depth = 0i32;
    let mut cur_names = Vec::new();
    let mut cur_listen = Vec::new();
    let mut cur_pass = Vec::new();
    let mut cur_cert = String::new();

    for line in &config_lines {
        let t = line.trim();
        if let Some(f) = t.strip_prefix("# configuration file ") {
            cur_file = f.trim_end_matches(':').to_string();
            continue;
        }
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        if t.starts_with("upstream ") {
            if let Some(name) = t.split_whitespace().nth(1) {
                upstreams.push(name.trim_end_matches('{').to_string());
            }
        }
        if t.starts_with("server ") && t.ends_with('{') || t == "server {" {
            in_server = true;
            depth = 1;
            cur_names.clear();
            cur_listen.clear();
            cur_pass.clear();
            cur_cert.clear();
            continue;
        }
        if in_server {
            depth += t.chars().filter(|&c| c == '{').count() as i32;
            depth -= t.chars().filter(|&c| c == '}').count() as i32;
            if let Some(rest) = t.strip_prefix("server_name ") {
                cur_names.push(rest.trim_end_matches(';').trim().to_string());
            } else if let Some(rest) = t.strip_prefix("listen ") {
                cur_listen.push(rest.trim_end_matches(';').trim().to_string());
            } else if let Some(rest) = t.strip_prefix("proxy_pass ") {
                cur_pass.push(rest.trim_end_matches(';').trim().to_string());
            } else if let Some(rest) = t.strip_prefix("ssl_certificate ") {
                cur_cert = rest.trim_end_matches(';').trim().to_string();
            }
            if depth <= 0 {
                in_server = false;
                if !cur_names.is_empty() || !cur_listen.is_empty() {
                    vhosts.push(ProxyVhost {
                        server_names: if cur_names.is_empty() {
                            "_".into()
                        } else {
                            cur_names.join(" ")
                        },
                        listen: cur_listen.join(", "),
                        proxy_pass: cur_pass.join(", "),
                        ssl_cert: cur_cert.clone(),
                        source_file: cur_file.clone(),
                    });
                }
            }
        }
    }

    let raw_excerpt = redact_sensitive(
        &config_lines
            .iter()
            .take(250)
            .copied()
            .collect::<Vec<_>>()
            .join("\n"),
    );

    HostProxySummary {
        engine,
        version,
        config_path,
        vhosts,
        upstreams,
        raw_excerpt,
    }
}

// ── Pure-Rust X.509 DER Minimal Parser + TLS Certificate Capture ────────────

#[derive(Debug)]
struct CertCaptureVerifier {
    provider: Arc<rustls::crypto::CryptoProvider>,
    captured: Arc<Mutex<Vec<Vec<u8>>>>,
}

impl ServerCertVerifier for CertCaptureVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, TlsError> {
        if let Ok(mut guard) = self.captured.lock() {
            guard.clear();
            guard.push(end_entity.as_ref().to_vec());
            for c in intermediates {
                guard.push(c.as_ref().to_vec());
            }
        }
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        rustls::crypto::verify_tls12_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

fn read_der_tlv(data: &[u8]) -> Option<(u8, &[u8], &[u8])> {
    if data.len() < 2 {
        return None;
    }
    let tag = data[0];
    let len_byte = data[1];
    let (len, header_len) = if len_byte & 0x80 == 0 {
        (len_byte as usize, 2usize)
    } else {
        let count = (len_byte & 0x7f) as usize;
        if count == 0 || count > 4 || data.len() < 2 + count {
            return None;
        }
        let mut l = 0usize;
        for &b in &data[2..2 + count] {
            l = (l << 8) | (b as usize);
        }
        (l, 2 + count)
    };
    if data.len() < header_len + len {
        return None;
    }
    Some((tag, &data[header_len..header_len + len], &data[header_len + len..]))
}

fn parse_x509_name(mut seq_body: &[u8]) -> String {
    let mut parts = Vec::new();
    while let Some((tag, set_body, rest)) = read_der_tlv(seq_body) {
        seq_body = rest;
        if tag != 0x31 {
            continue;
        }
        if let Some((0x30, atv, _)) = read_der_tlv(set_body) {
            if let Some((0x06, oid, val_rest)) = read_der_tlv(atv) {
                if let Some((_, val_bytes, _)) = read_der_tlv(val_rest) {
                    let label = match oid {
                        [0x55, 0x04, 0x03] => "CN",
                        [0x55, 0x04, 0x0A] => "O",
                        [0x55, 0x04, 0x0B] => "OU",
                        [0x55, 0x04, 0x06] => "C",
                        _ => continue,
                    };
                    let val = String::from_utf8_lossy(val_bytes).into_owned();
                    parts.push(format!("{label}={val}"));
                }
            }
        }
    }
    parts.join(", ")
}

fn parse_x509_time(tag: u8, bytes: &[u8]) -> Option<DateTime<Utc>> {
    let s = std::str::from_utf8(bytes).ok()?.trim_end_matches('Z');
    if tag == 0x17 && s.len() >= 12 {
        // UTCTime: YYMMDDHHMMSS
        let yy: i32 = s[0..2].parse().ok()?;
        let year = if yy >= 50 { 1900 + yy } else { 2000 + yy };
        let full = format!("{year:04}{}", &s[2..12]);
        let ndt = NaiveDateTime::parse_from_str(&full, "%Y%m%d%H%M%S").ok()?;
        Some(DateTime::from_naive_utc_and_offset(ndt, Utc))
    } else if tag == 0x18 && s.len() >= 14 {
        // GeneralizedTime: YYYYMMDDHHMMSS
        let ndt = NaiveDateTime::parse_from_str(&s[0..14], "%Y%m%d%H%M%S").ok()?;
        Some(DateTime::from_naive_utc_and_offset(ndt, Utc))
    } else {
        None
    }
}

fn parse_x509_sans(ext_bytes: &[u8]) -> Vec<String> {
    let mut sans = Vec::new();
    let Some((0x30, mut list, _)) = read_der_tlv(ext_bytes) else {
        return sans;
    };
    while let Some((0x30, ext, rest)) = read_der_tlv(list) {
        list = rest;
        let Some((0x06, oid, mut after_oid)) = read_der_tlv(ext) else {
            continue;
        };
        if oid != [0x55, 0x1D, 0x11] {
            continue;
        }
        // Optional critical boolean before OCTET STRING
        if let Some((tag, body, rem)) = read_der_tlv(after_oid) {
            let octet = if tag == 0x01 {
                match read_der_tlv(rem) {
                    Some((0x04, b, _)) => b,
                    _ => continue,
                }
            } else if tag == 0x04 {
                body
            } else {
                continue;
            };
            if let Some((0x30, mut names, _)) = read_der_tlv(octet) {
                while let Some((ntag, nbody, nrest)) = read_der_tlv(names) {
                    names = nrest;
                    if ntag == 0x82 {
                        sans.push(String::from_utf8_lossy(nbody).into_owned());
                    } else if ntag == 0x87 && nbody.len() == 4 {
                        sans.push(format!("{}.{}.{}.{}", nbody[0], nbody[1], nbody[2], nbody[3]));
                    }
                }
            }
            let _ = &mut after_oid;
        }
    }
    sans
}

pub type ParsedCertFields = (String, String, Vec<String>, DateTime<Utc>, DateTime<Utc>);

pub fn parse_x509_der(der: &[u8]) -> Result<ParsedCertFields, String> {
    let (0x30, cert_seq, _) = read_der_tlv(der).ok_or("无效的 X.509 DER 证书")? else {
        return Err("X.509 顶层不是 SEQUENCE".into());
    };
    let (0x30, mut tbs, _) = read_der_tlv(cert_seq).ok_or("缺少 TBSCertificate")? else {
        return Err("TBSCertificate 不是 SEQUENCE".into());
    };
    // Optional [0] version
    if let Some((0xA0, _, rest)) = read_der_tlv(tbs) {
        tbs = rest;
    }
    // serialNumber
    let (_, _, rest) = read_der_tlv(tbs).ok_or("缺少 serialNumber")?;
    // signature algorithm
    let (_, _, rest) = read_der_tlv(rest).ok_or("缺少 signature")?;
    // issuer
    let (0x30, issuer_body, rest) = read_der_tlv(rest).ok_or("缺少 issuer")? else {
        return Err("issuer 不是 SEQUENCE".into());
    };
    let issuer = parse_x509_name(issuer_body);
    // validity
    let (0x30, val_body, rest) = read_der_tlv(rest).ok_or("缺少 validity")? else {
        return Err("validity 不是 SEQUENCE".into());
    };
    let (nb_tag, nb_bytes, val_rem) = read_der_tlv(val_body).ok_or("缺少 notBefore")?;
    let (na_tag, na_bytes, _) = read_der_tlv(val_rem).ok_or("缺少 notAfter")?;
    let not_before = parse_x509_time(nb_tag, nb_bytes).ok_or("解析 notBefore 失败")?;
    let not_after = parse_x509_time(na_tag, na_bytes).ok_or("解析 notAfter 失败")?;
    // subject
    let (0x30, subj_body, mut rest) = read_der_tlv(rest).ok_or("缺少 subject")? else {
        return Err("subject 不是 SEQUENCE".into());
    };
    let subject = parse_x509_name(subj_body);
    // subjectPublicKeyInfo + optional fields until [3] extensions
    let mut sans = Vec::new();
    while let Some((tag, body, rem)) = read_der_tlv(rest) {
        rest = rem;
        if tag == 0xA3 {
            sans = parse_x509_sans(body);
            break;
        }
    }
    Ok((subject, issuer, sans, not_before, not_after))
}

pub async fn inspect_tls_endpoint(
    store: &Mutex<Store>,
    raw_target: &str,
    ssh_host_id: Option<i64>,
    warn_days: i64,
) -> Result<TlsCertInfo, String> {
    let started = Instant::now();
    let cleaned = raw_target
        .trim()
        .trim_start_matches("https://")
        .trim_start_matches("http://")
        .split('/')
        .next()
        .unwrap_or("")
        .trim();
    if cleaned.is_empty() {
        return Err("请输入目标域名或 host:port。".into());
    }
    let (host, port) = if let Some((h, p)) = cleaned.rsplit_once(':') {
        let port = p.parse::<u16>().map_err(|_| format!("无效端口：{p}"))?;
        (h.trim_matches(&['[', ']'][..]).to_string(), port)
    } else {
        (cleaned.to_string(), 443u16)
    };
    let channel = if let Some(hid) = ssh_host_id {
        InfraChannel::SshTunnel {
            ssh_host_id: hid,
            target_host: host.clone(),
            target_port: port,
        }
    } else {
        InfraChannel::Direct {
            host: host.clone(),
            port,
        }
    };

    let host_for_sni = host.clone();
    let (certs, proto_ver) = infra_transport::with_tcp_stream(
        store,
        &channel,
        Duration::from_secs(12),
        move |stream| async move {
            let captured = Arc::new(Mutex::new(Vec::<Vec<u8>>::new()));
            let provider = Arc::new(rustls::crypto::ring::default_provider());
            let config = ClientConfig::builder_with_provider(Arc::clone(&provider))
                .with_safe_default_protocol_versions()
                .map_err(|e| format!("初始化 TLS 失败：{e}"))?
                .dangerous()
                .with_custom_certificate_verifier(Arc::new(CertCaptureVerifier {
                    provider,
                    captured: Arc::clone(&captured),
                }))
                .with_no_client_auth();
            let sni = ServerName::try_from(host_for_sni.clone())
                .unwrap_or_else(|_| ServerName::try_from("localhost".to_string()).unwrap());
            let connector = TlsConnector::from(Arc::new(config));
            let tls_stream = connector
                .connect(sni, stream)
                .await
                .map_err(|e| format!("TLS 握手失败：{e}"))?;
            let ver = tls_stream
                .get_ref()
                .1
                .protocol_version()
                .map(|v| format!("{v:?}"))
                .unwrap_or_else(|| "TLS".into());
            let list = captured.lock().map_err(|e| e.to_string())?.clone();
            Ok((list, ver))
        },
    )
    .await?;

    let leaf = certs
        .first()
        .ok_or_else(|| "对端未返回任何 TLS 证书。".to_string())?;
    let (subject, issuer, sans, not_before, not_after) = parse_x509_der(leaf)?;
    let fp_bytes = Sha256::digest(leaf);
    let fingerprint = fp_bytes
        .iter()
        .map(|b| format!("{b:02X}"))
        .collect::<Vec<_>>()
        .join(":");
    let days_remaining = (not_after - Utc::now()).num_days();
    let expired = days_remaining < 0;
    let warning = expired || days_remaining <= warn_days.max(1);

    Ok(TlsCertInfo {
        target: format!("{host}:{port}"),
        subject,
        issuer,
        sans,
        not_before: not_before.to_rfc3339(),
        not_after: not_after.to_rfc3339(),
        days_remaining,
        expired,
        warning,
        sha256_fingerprint: fingerprint,
        chain_length: certs.len(),
        protocol_version: proto_ver,
        elapsed_ms: started.elapsed().as_millis() as u64,
    })
}

// ── Tauri Commands ──────────────────────────────────────────────────────────

#[tauri::command]
pub async fn host_ops_list_services(
    mgr: State<'_, SessionManager>,
    sid: String,
) -> Result<Vec<HostServiceItem>, String> {
    let script = r#"LC_ALL=C; export LC_ALL
if command -v systemctl >/dev/null 2>&1; then
  echo "===SYSTEMD==="
  systemctl list-units --type=service --all --no-pager --no-legend 2>/dev/null | head -n 120
fi
if command -v pm2 >/dev/null 2>&1; then
  echo "===PM2==="
  pm2 jlist 2>/dev/null | python3 -c 'import sys,json
try:
 for a in json.load(sys.stdin):
  env=a.get("pm2_env") or {}
  print(f"{a.get(\"name\",\"\")}\t{env.get(\"status\",\"\")}\tpid {a.get(\"pid\",\"-\")}\trestarts {env.get(\"restart_time\",0)}")
except Exception: pass' 2>/dev/null || true
fi
if command -v supervisorctl >/dev/null 2>&1; then
  echo "===SUPERVISOR==="
  supervisorctl status 2>/dev/null | head -n 60 || true
fi
if [ "$(uname -s)" = "Darwin" ] && command -v launchctl >/dev/null 2>&1; then
  echo "===LAUNCHD==="
  launchctl list 2>/dev/null | head -n 80 || true
fi"#;
    let res = mgr.exec_bound(&sid, script, 12, "host-ops-services", None).await?;
    Ok(parse_services_output(&res.output))
}

#[tauri::command]
pub async fn host_ops_service_logs(
    mgr: State<'_, SessionManager>,
    sid: String,
    manager: String,
    name: String,
    lines: Option<u32>,
) -> Result<String, String> {
    let svc = validate_service_name(&name)?;
    let n = lines.unwrap_or(120).clamp(10, 500);
    let q = crate::agent_tools::quote(&svc);
    let cmd = match manager.trim() {
        "pm2" => format!("pm2 logs {q} --nostream --lines {n} 2>&1"),
        "supervisor" => format!("supervisorctl tail -8000 {q} 2>&1"),
        "launchd" => format!("log show --predicate 'process == {q}' --last 15m 2>&1 | tail -n {n}"),
        _ => format!("journalctl -u {q} -n {n} --no-pager 2>&1"),
    };
    let res = mgr.exec_bound(&sid, &cmd, 12, "host-ops-svc-logs", None).await?;
    Ok(redact_sensitive(&res.output))
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn host_ops_service_action(
    mgr: State<'_, SessionManager>,
    store: State<'_, Mutex<Store>>,
    sid: String,
    manager: String,
    name: String,
    action: String,
    confirm: bool,
) -> Result<String, String> {
    if !confirm {
        return Err("执行服务控制操作必须经过人工确认。".into());
    }
    let svc = validate_service_name(&name)?;
    let act = match action.trim() {
        "start" | "stop" | "restart" | "reload" => action.trim(),
        other => return Err(format!("不支持的服务操作：{other}")),
    };
    let q = crate::agent_tools::quote(&svc);
    let cmd = match manager.trim() {
        "pm2" => format!("pm2 {act} {q} 2>&1"),
        "supervisor" => format!("supervisorctl {act} {q} 2>&1"),
        _ => format!("systemctl {act} {q} 2>&1 || sudo -n systemctl {act} {q} 2>&1"),
    };
    let res = mgr.exec_bound(&sid, &cmd, 20, "host-ops-svc-action", None).await?;
    if let Ok(s) = store.lock() {
        let _ = s.audit_add(0, &cmd, "warn", &format!("host_ops service {act} {svc}"), "approved");
    }
    if res.code != Some(0) {
        return Err(redact_sensitive(res.output.trim()));
    }
    Ok(redact_sensitive(&res.output))
}

#[tauri::command]
pub async fn host_ops_list_cron(
    mgr: State<'_, SessionManager>,
    sid: String,
) -> Result<Vec<HostCronEntry>, String> {
    let script = r#"LC_ALL=C; export LC_ALL
echo "===USER_CRON==="
crontab -l 2>/dev/null || true
echo "===SYS_CRON==="
cat /etc/crontab 2>/dev/null || true
if command -v systemctl >/dev/null 2>&1; then
  echo "===TIMERS==="
  systemctl list-timers --all --no-pager --no-legend 2>/dev/null | awk '{unit=$(NF-1); printf "%s\t%s %s\t%s\n", unit, $1, $2, $3}' | head -n 60 || true
fi"#;
    let res = mgr.exec_bound(&sid, script, 10, "host-ops-cron", None).await?;
    Ok(parse_cron_output(&res.output))
}

#[tauri::command]
pub async fn host_ops_proxy_inspect(
    mgr: State<'_, SessionManager>,
    sid: String,
) -> Result<HostProxySummary, String> {
    let script = r#"LC_ALL=C; export LC_ALL
if command -v nginx >/dev/null 2>&1; then
  echo "ENGINE=nginx"
  echo "VERSION=$(nginx -v 2>&1 | head -n 1)"
  echo "CONFIG=/etc/nginx/nginx.conf"
  echo "===DUMP==="
  (nginx -T 2>/dev/null || cat /etc/nginx/nginx.conf /etc/nginx/conf.d/*.conf /etc/nginx/sites-enabled/* 2>/dev/null) | head -n 500
elif command -v caddy >/dev/null 2>&1; then
  echo "ENGINE=caddy"
  echo "VERSION=$(caddy version 2>&1 | head -n 1)"
  echo "CONFIG=/etc/caddy/Caddyfile"
  echo "===DUMP==="
  cat /etc/caddy/Caddyfile 2>/dev/null | head -n 300 || true
elif command -v haproxy >/dev/null 2>&1; then
  echo "ENGINE=haproxy"
  echo "VERSION=$(haproxy -v 2>&1 | head -n 1)"
  echo "CONFIG=/etc/haproxy/haproxy.cfg"
  echo "===DUMP==="
  cat /etc/haproxy/haproxy.cfg 2>/dev/null | head -n 300 || true
else
  echo "ENGINE=none"
fi"#;
    let res = mgr.exec_bound(&sid, script, 12, "host-ops-proxy", None).await?;
    Ok(parse_nginx_summary(&res.output))
}

#[tauri::command]
pub async fn host_ops_proxy_validate_reload(
    mgr: State<'_, SessionManager>,
    store: State<'_, Mutex<Store>>,
    sid: String,
    engine: String,
    reload: bool,
    confirm: bool,
) -> Result<HostProxyActionResult, String> {
    if reload && !confirm {
        return Err("安全重载反向代理需要人工确认。".into());
    }
    let test_cmd = match engine.trim() {
        "caddy" => "caddy validate --config /etc/caddy/Caddyfile 2>&1",
        "haproxy" => "haproxy -c -f /etc/haproxy/haproxy.cfg 2>&1",
        _ => "nginx -t 2>&1 || sudo -n nginx -t 2>&1",
    };
    let test_res = mgr.exec_bound(&sid, test_cmd, 15, "host-ops-proxy-test", None).await?;
    let validated = test_res.code == Some(0);
    let mut out = redact_sensitive(&test_res.output);
    if !validated || !reload {
        return Ok(HostProxyActionResult {
            ok: validated,
            validated,
            reloaded: false,
            output: out,
        });
    }
    let reload_cmd = match engine.trim() {
        "caddy" => "caddy reload --config /etc/caddy/Caddyfile 2>&1 || sudo -n systemctl reload caddy 2>&1",
        "haproxy" => "systemctl reload haproxy 2>&1 || sudo -n systemctl reload haproxy 2>&1",
        _ => "nginx -s reload 2>&1 || sudo -n nginx -s reload 2>&1",
    };
    let rel_res = mgr.exec_bound(&sid, reload_cmd, 15, "host-ops-proxy-reload", None).await?;
    let reloaded = rel_res.code == Some(0);
    if !rel_res.output.trim().is_empty() {
        out.push('\n');
        out.push_str(&redact_sensitive(&rel_res.output));
    }
    if let Ok(s) = store.lock() {
        let _ = s.audit_add(0, reload_cmd, "warn", &format!("host_ops proxy reload {engine}"), "approved");
    }
    Ok(HostProxyActionResult {
        ok: validated && reloaded,
        validated,
        reloaded,
        output: out,
    })
}

#[tauri::command]
pub async fn tls_inspect_cert(
    store: State<'_, Mutex<Store>>,
    target: String,
    ssh_host_id: Option<i64>,
    warn_days: Option<i64>,
) -> Result<TlsCertInfo, String> {
    inspect_tls_endpoint(&store, &target, ssh_host_id, warn_days.unwrap_or(30)).await
}
