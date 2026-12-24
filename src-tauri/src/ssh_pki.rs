//! Enterprise SSH PKI:
//! - OpenSSH `known_hosts` pattern matcher (`*`, `?`, `!negation`, comma lists, `[host]:port`).
//! - `@cert-authority` & `@revoked` trust store merging `~/.ssh/known_hosts{,2}` with SQLite `ssh_host_cas`.
//! - Host certificate cryptographic verification (`CertType::Host`, validity window, CA signature, principals, revocation).
//! - OpenSSH certificate, FIDO2 (`sk-*`), and PuTTY `.ppk` v2/v3 metadata inspection (works without passphrase).

use base64::Engine;
use russh::keys::ssh_key::{
    self, certificate::CertType, Algorithm, Certificate, HashAlg, PrivateKey, PublicKey,
};
use russh::keys::PublicKeyOrCertificate;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};
use tauri::State;

const MAX_KNOWN_HOSTS_BYTES: u64 = 4 * 1024 * 1024;
const MAX_INSPECT_KEY_BYTES: u64 = 128 * 1024;

pub fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Returns `true` for FIDO2 / U2F security key algorithms (`sk-ssh-ed25519@openssh.com`, `sk-ecdsa-sha2-nistp256@openssh.com`).
pub fn is_sk_algorithm(alg: &Algorithm) -> bool {
    matches!(alg, Algorithm::SkEd25519 | Algorithm::SkEcdsaSha2NistP256)
}

pub fn algorithm_label(alg: &Algorithm) -> String {
    match alg {
        Algorithm::Ed25519 => "ed25519".into(),
        Algorithm::Rsa { .. } => "rsa".into(),
        Algorithm::Ecdsa { .. } => "ecdsa".into(),
        Algorithm::SkEd25519 => "sk-ed25519".into(),
        Algorithm::SkEcdsaSha2NistP256 => "sk-ecdsa".into(),
        Algorithm::Dsa => "dsa".into(),
        other => other.as_str().to_string(),
    }
}

pub fn public_key_bits(pk: &PublicKey) -> Option<usize> {
    match pk.key_data() {
        ssh_key::public::KeyData::Ed25519(_) | ssh_key::public::KeyData::SkEd25519(_) => Some(256),
        ssh_key::public::KeyData::Ecdsa(e) => match e.curve() {
            ssh_key::EcdsaCurve::NistP256 => Some(256),
            ssh_key::EcdsaCurve::NistP384 => Some(384),
            ssh_key::EcdsaCurve::NistP521 => Some(521),
        },
        ssh_key::public::KeyData::SkEcdsaSha2NistP256(_) => Some(256),
        ssh_key::public::KeyData::Rsa(rsa) => {
            let bytes = rsa.n().as_bytes();
            let first_nz = bytes.iter().position(|&b| b != 0)?;
            let sig = &bytes[first_nz..];
            Some((sig.len() - 1) * 8 + (8 - sig[0].leading_zeros() as usize))
        }
        _ => None,
    }
}

/// Format `(host, port)` into the canonical OpenSSH `known_hosts` target string.
pub fn format_known_hosts_target(host: &str, port: u16) -> String {
    let lower = host.trim().to_ascii_lowercase();
    if port == 22 {
        lower
    } else {
        format!("[{lower}]:{port}")
    }
}

/// Case-insensitive OpenSSH wildcard glob matcher (`*` matches 0+ chars, `?` matches 1 char).
/// Iterative O(N*M) matcher with no backtracking explosion; zero-allocation fast path for ASCII.
pub fn match_pattern(pattern: &str, candidate: &str) -> bool {
    if pattern.is_ascii() && candidate.is_ascii() {
        let p = pattern.as_bytes();
        let s = candidate.as_bytes();
        let (mut pi, mut si) = (0usize, 0usize);
        let (mut star_idx, mut match_idx) = (None::<usize>, 0usize);

        while si < s.len() {
            if pi < p.len() && (p[pi] == b'?' || p[pi].eq_ignore_ascii_case(&s[si])) {
                pi += 1;
                si += 1;
            } else if pi < p.len() && p[pi] == b'*' {
                star_idx = Some(pi);
                match_idx = si;
                pi += 1;
            } else if let Some(star) = star_idx {
                pi = star + 1;
                match_idx += 1;
                si = match_idx;
            } else {
                return false;
            }
        }
        while pi < p.len() && p[pi] == b'*' {
            pi += 1;
        }
        return pi == p.len();
    }

    let p: Vec<char> = pattern.chars().map(|c| c.to_ascii_lowercase()).collect();
    let s: Vec<char> = candidate.chars().map(|c| c.to_ascii_lowercase()).collect();
    let (mut pi, mut si) = (0usize, 0usize);
    let (mut star_idx, mut match_idx) = (None::<usize>, 0usize);

    while si < s.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == s[si]) {
            pi += 1;
            si += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star_idx = Some(pi);
            match_idx = si;
            pi += 1;
        } else if let Some(star) = star_idx {
            pi = star + 1;
            match_idx += 1;
            si = match_idx;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

/// Match an OpenSSH comma-separated `known_hosts` pattern list (`*`, `?`, `!negation`, `[host]:port`)
/// against `(host, port)`.
pub fn match_host_patterns(patterns_csv: &str, host: &str, port: u16) -> bool {
    let host_lower = host.trim().to_ascii_lowercase();
    let bracketed = format!("[{host_lower}]:{port}");
    let default_target = if port == 22 {
        host_lower.as_str()
    } else {
        bracketed.as_str()
    };

    let mut matched_positive = false;
    for raw in patterns_csv.split(',') {
        let token = raw.trim();
        if token.is_empty() {
            continue;
        }
        let (negated, pat) = match token.strip_prefix('!') {
            Some(rest) => (true, rest.trim()),
            None => (false, token),
        };
        if pat.is_empty() {
            continue;
        }
        let target = if pat.starts_with('[') {
            bracketed.as_str()
        } else {
            default_target
        };
        if match_pattern(pat, target) {
            if negated {
                return false;
            }
            matched_positive = true;
        }
    }
    matched_positive
}

/// Match a host certificate principal against the target hostname (case-insensitive,
/// trailing-dot tolerant, supporting OpenSSH wildcard hostnames such as `*.prod.internal`).
pub fn principal_matches_host(principal: &str, host: &str) -> bool {
    let p = principal.trim().trim_end_matches('.');
    let h = host.trim().trim_end_matches('.');
    if p.is_empty() || h.is_empty() {
        return false;
    }
    match_pattern(p, h)
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct KnownHostsCaEntry {
    pub source: String,
    pub line_number: usize,
    pub marker: String, // "cert-authority" | "revoked"
    pub patterns: String,
    pub algorithm: String,
    pub public_key: String,
    pub fingerprint: String,
    pub comment: String,
}

/// Parse `@cert-authority` and `@revoked` entries from an OpenSSH `known_hosts` file body.
pub fn parse_known_hosts_ca_entries(text: &str, source: &str) -> Vec<KnownHostsCaEntry> {
    let mut out = Vec::new();
    for (idx, raw_line) in text.lines().enumerate() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (marker, rest) = if let Some(r) = line.strip_prefix("@cert-authority") {
            if !r.starts_with(char::is_whitespace) {
                continue;
            }
            ("cert-authority", r.trim_start())
        } else if let Some(r) = line.strip_prefix("@revoked") {
            if !r.starts_with(char::is_whitespace) {
                continue;
            }
            ("revoked", r.trim_start())
        } else {
            continue;
        };
        let Some(ws_pos) = rest.find(char::is_whitespace) else {
            continue;
        };
        let patterns = rest[..ws_pos].trim();
        let key_part = rest[ws_pos..].trim();
        if patterns.is_empty() || key_part.is_empty() {
            continue;
        }
        let Ok(pk) = PublicKey::from_openssh(key_part) else {
            continue;
        };
        let canonical_key = pk.to_openssh().unwrap_or_else(|_| key_part.to_string());
        out.push(KnownHostsCaEntry {
            source: source.to_string(),
            line_number: idx + 1,
            marker: marker.to_string(),
            patterns: patterns.to_string(),
            algorithm: algorithm_label(&pk.algorithm()),
            public_key: canonical_key,
            fingerprint: pk.fingerprint(HashAlg::Sha256).to_string(),
            comment: pk.comment().to_string(),
        });
    }
    out
}

fn dirs_home() -> PathBuf {
    std::env::var("HOME")
        .or_else(|_| std::env::var("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("."))
}

pub fn load_known_hosts_cas_from_dir(ssh_dir: &Path) -> Vec<KnownHostsCaEntry> {
    let mut entries = Vec::new();
    for filename in ["known_hosts", "known_hosts2"] {
        let path = ssh_dir.join(filename);
        let Ok(meta) = std::fs::metadata(&path) else {
            continue;
        };
        if !meta.is_file() || meta.len() > MAX_KNOWN_HOSTS_BYTES {
            continue;
        }
        if let Ok(text) = std::fs::read_to_string(&path) {
            let source = path.to_string_lossy().to_string();
            entries.extend(parse_known_hosts_ca_entries(&text, &source));
        }
    }
    entries
}

pub fn load_known_hosts_cas() -> Vec<KnownHostsCaEntry> {
    load_known_hosts_cas_from_dir(&dirs_home().join(".ssh"))
}

#[derive(Debug, Clone)]
pub struct TrustEntry {
    pub patterns: String,
    pub fingerprint: String,
    pub label: String,
}

/// Merged trust anchors (`@cert-authority`) and revocations (`@revoked`) from SQLite + `~/.ssh/known_hosts`.
#[derive(Debug, Clone, Default)]
pub struct HostTrustStore {
    pub cert_authorities: Vec<TrustEntry>,
    pub revoked: Vec<TrustEntry>,
}

impl HostTrustStore {
    pub fn load_from(
        db_cas: &[crate::store::SshHostCa],
        known_hosts_entries: &[KnownHostsCaEntry],
    ) -> Self {
        let mut store = Self::default();
        for ca in db_cas {
            let Ok(pk) = PublicKey::from_openssh(ca.public_key.trim()) else {
                continue;
            };
            let entry = TrustEntry {
                patterns: ca.patterns.clone(),
                fingerprint: pk.fingerprint(HashAlg::Sha256).to_string(),
                label: if ca.name.is_empty() {
                    ca.id.clone()
                } else {
                    ca.name.clone()
                },
            };
            if ca.revoked {
                store.revoked.push(entry);
            } else {
                store.cert_authorities.push(entry);
            }
        }
        for kh in known_hosts_entries {
            let entry = TrustEntry {
                patterns: kh.patterns.clone(),
                fingerprint: kh.fingerprint.clone(),
                label: if kh.comment.is_empty() {
                    format!("{}:{}", kh.source, kh.line_number)
                } else {
                    kh.comment.clone()
                },
            };
            if kh.marker == "revoked" {
                store.revoked.push(entry);
            } else if kh.marker == "cert-authority" {
                store.cert_authorities.push(entry);
            }
        }
        store
    }

    pub fn load_system_and_store(store: &crate::store::Store) -> Self {
        let db_cas = store.host_ca_list().unwrap_or_default();
        let kh = load_known_hosts_cas();
        Self::load_from(&db_cas, &kh)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostKeyVerdict {
    TrustedKnownHost {
        fingerprint: String,
    },
    TrustedByHostCa {
        fingerprint: String,
        ca_fingerprint: String,
        key_id: String,
        valid_before: u64,
    },
    Revoked {
        fingerprint: String,
        reason: String,
    },
    Unknown {
        fingerprint: String,
    },
    Changed {
        fingerprint: String,
        expected: String,
    },
    InvalidCert {
        fingerprint: String,
        reason: String,
    },
}

impl HostKeyVerdict {
    pub fn fingerprint(&self) -> &str {
        match self {
            Self::TrustedKnownHost { fingerprint }
            | Self::TrustedByHostCa { fingerprint, .. }
            | Self::Revoked { fingerprint, .. }
            | Self::Unknown { fingerprint }
            | Self::Changed { fingerprint, .. }
            | Self::InvalidCert { fingerprint, .. } => fingerprint,
        }
    }

    pub fn is_accepted(&self) -> bool {
        matches!(
            self,
            Self::TrustedKnownHost { .. } | Self::TrustedByHostCa { .. }
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CapturedHostKey {
    pub fingerprint: String,
    pub algorithm: String,
    pub verdict: HostKeyVerdict,
}

/// Verify a server's presented public key or OpenSSH host certificate against
/// revocations, Host CAs, and TOFU `known_fp`.
pub fn verify_server_key(
    host: &str,
    port: u16,
    server_key: &PublicKeyOrCertificate,
    known_fp: Option<&str>,
    trust: &HostTrustStore,
) -> HostKeyVerdict {
    verify_server_key_at(host, port, server_key, known_fp, trust, now_unix_secs())
}

pub fn verify_server_key_at(
    host: &str,
    port: u16,
    server_key: &PublicKeyOrCertificate,
    known_fp: Option<&str>,
    trust: &HostTrustStore,
    now_unix: u64,
) -> HostKeyVerdict {
    let host_pk = server_key.public_key();
    let fp = host_pk.fingerprint(HashAlg::Sha256).to_string();

    // 1. Hard-reject if the host public key itself is in `@revoked` for this host/port.
    if let Some(rev) = trust
        .revoked
        .iter()
        .find(|r| r.fingerprint == fp && match_host_patterns(&r.patterns, host, port))
    {
        return HostKeyVerdict::Revoked {
            fingerprint: fp,
            reason: format!("主机密钥命中吊销列表（{}）", rev.label),
        };
    }

    // 2. If server presented an OpenSSH certificate, check signing CA revocation & Host CA trust.
    if let PublicKeyOrCertificate::Certificate(cert) = server_key {
        let ca_fp_obj = cert.signature_key().fingerprint(HashAlg::Sha256);
        let ca_fp = ca_fp_obj.to_string();

        // Hard-reject if signing CA is revoked (either matching this host or wildcard).
        if let Some(rev) = trust
            .revoked
            .iter()
            .find(|r| r.fingerprint == ca_fp && match_host_patterns(&r.patterns, host, port))
        {
            return HostKeyVerdict::Revoked {
                fingerprint: fp,
                reason: format!("主机证书的签发 CA 已被吊销（{}）", rev.label),
            };
        }

        // Look for a matching configured `@cert-authority` for `(host, port)`.
        let matching_ca = trust
            .cert_authorities
            .iter()
            .find(|ca| ca.fingerprint == ca_fp && match_host_patterns(&ca.patterns, host, port));

        if matching_ca.is_some() {
            if cert.cert_type() != CertType::Host {
                return HostKeyVerdict::InvalidCert {
                    fingerprint: fp,
                    reason: "服务器提供的证书不是主机证书（CertType::Host）".into(),
                };
            }
            if !cert.critical_options().is_empty() {
                return HostKeyVerdict::InvalidCert {
                    fingerprint: fp,
                    reason: "主机证书包含不受支持的关键选项（critical options）".into(),
                };
            }
            if cert.validate_at(now_unix, &[ca_fp_obj]).is_err() {
                let reason = if now_unix < cert.valid_after() {
                    "主机证书尚未生效".to_string()
                } else if now_unix >= cert.valid_before() {
                    "主机证书已过期".to_string()
                } else {
                    "主机证书 CA 签名验证失败".to_string()
                };
                return HostKeyVerdict::InvalidCert {
                    fingerprint: fp,
                    reason,
                };
            }
            let principals = cert.valid_principals();
            if !principals.is_empty()
                && !principals.iter().any(|p| principal_matches_host(p, host))
            {
                return HostKeyVerdict::InvalidCert {
                    fingerprint: fp,
                    reason: format!(
                        "主机证书主体（{}）与目标主机 {host} 不匹配",
                        principals.join(", ")
                    ),
                };
            }
            return HostKeyVerdict::TrustedByHostCa {
                fingerprint: fp,
                ca_fingerprint: ca_fp,
                key_id: cert.key_id().to_string(),
                valid_before: cert.valid_before(),
            };
        }
        // No matching CA for this certificate's signing key -> fall through to TOFU on underlying key.
    }

    // 3. Standard TOFU check against persisted known_hosts fingerprint.
    match known_fp {
        Some(expected) if expected == fp => HostKeyVerdict::TrustedKnownHost { fingerprint: fp },
        Some(expected) => HostKeyVerdict::Changed {
            fingerprint: fp,
            expected: expected.to_string(),
        },
        None => HostKeyVerdict::Unknown { fingerprint: fp },
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CertInspection {
    pub cert_type: String, // "user" | "host"
    pub key_id: String,
    pub serial: u64,
    pub principals: Vec<String>,
    pub valid_after: u64,
    pub valid_before: u64,
    pub is_expired: bool,
    pub ca_fingerprint: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct KeyInspection {
    pub path: String,
    pub format: String, // "openssh" | "pem" | "ppk-v2" | "ppk-v3" | "openssh-cert"
    pub algorithm: String,
    pub fingerprint: String,
    pub bits: Option<usize>,
    pub comment: String,
    pub encrypted: bool,
    pub is_fido: bool,
    pub cert: Option<CertInspection>,
}

pub fn inspect_cert(cert: &Certificate) -> CertInspection {
    let now = now_unix_secs();
    let cert_type = match cert.cert_type() {
        CertType::User => "user",
        CertType::Host => "host",
    };
    CertInspection {
        cert_type: cert_type.to_string(),
        key_id: cert.key_id().to_string(),
        serial: cert.serial(),
        principals: cert.valid_principals().to_vec(),
        valid_after: cert.valid_after(),
        valid_before: cert.valid_before(),
        is_expired: now >= cert.valid_before() || now < cert.valid_after(),
        ca_fingerprint: cert.signature_key().fingerprint(HashAlg::Sha256).to_string(),
    }
}

#[derive(Debug, Clone)]
pub struct PpkMetadata {
    pub version: u8, // 2 or 3
    pub algorithm: String,
    pub encrypted: bool,
    pub comment: String,
    pub public_key: PublicKey,
    pub fingerprint: String,
    pub bits: Option<usize>,
}

/// Parse PuTTY `.ppk` v2/v3 header & public key blob directly (works even when encrypted
/// without requiring the user's passphrase).
pub fn parse_ppk_metadata(text: &str) -> Result<PpkMetadata, String> {
    let lines: Vec<&str> = text.lines().map(|l| l.trim_end_matches('\r')).collect();
    let mut idx = 0usize;
    while idx < lines.len() && lines[idx].trim().is_empty() {
        idx += 1;
    }
    let first = *lines.get(idx).ok_or("PPK 文件为空")?;
    let (version, header_alg) = if let Some(alg) = first.strip_prefix("PuTTY-User-Key-File-2:") {
        (2u8, alg.trim())
    } else if let Some(alg) = first.strip_prefix("PuTTY-User-Key-File-3:") {
        (3u8, alg.trim())
    } else {
        return Err("不是有效的 PuTTY PPK v2/v3 密钥文件".into());
    };
    idx += 1;

    let mut encrypted = false;
    let mut comment = String::new();
    let mut pub_b64 = String::new();
    let mut found_public_lines = false;

    while idx < lines.len() {
        let line = lines[idx];
        idx += 1;
        if let Some(enc) = line.strip_prefix("Encryption:") {
            encrypted = !enc.trim().eq_ignore_ascii_case("none");
        } else if let Some(c) = line.strip_prefix("Comment:") {
            comment = c.trim().to_string();
        } else if let Some(n_str) = line.strip_prefix("Public-Lines:") {
            let count: usize = n_str
                .trim()
                .parse()
                .map_err(|_| "PPK Public-Lines 计数无效".to_string())?;
            if count == 0 || count > 256 || idx + count > lines.len() {
                return Err("PPK Public-Lines 数量超出文件范围".into());
            }
            for line_i in &lines[idx..idx + count] {
                pub_b64.push_str(line_i.trim());
            }
            found_public_lines = true;
            break;
        }
    }

    if !found_public_lines || pub_b64.is_empty() {
        return Err("PPK 文件缺少 Public-Lines 公钥段".into());
    }

    let pub_bytes = base64::engine::general_purpose::STANDARD
        .decode(pub_b64.as_bytes())
        .map_err(|e| format!("解码 PPK 公钥 Base64 失败：{e}"))?;
    let mut pk = PublicKey::from_bytes(&pub_bytes)
        .map_err(|e| format!("解析 PPK 公钥字节失败：{e}"))?;
    if !comment.is_empty() {
        pk.set_comment(comment.clone());
    }
    let _ = header_alg;
    let algorithm = algorithm_label(&pk.algorithm());
    let fingerprint = pk.fingerprint(HashAlg::Sha256).to_string();
    let bits = public_key_bits(&pk);

    Ok(PpkMetadata {
        version,
        algorithm,
        encrypted,
        comment,
        public_key: pk,
        fingerprint,
        bits,
    })
}

/// Inspect key/certificate text without decrypting encrypted private keys.
pub fn inspect_key_text(path: &str, text: &str) -> Result<KeyInspection, String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Err("密钥文件为空".into());
    }

    // 1. PuTTY .ppk v2/v3
    if trimmed.starts_with("PuTTY-User-Key-File-") {
        let meta = parse_ppk_metadata(trimmed)?;
        let is_fido = is_sk_algorithm(&meta.public_key.algorithm());
        return Ok(KeyInspection {
            path: path.to_string(),
            format: if meta.version == 2 {
                "ppk-v2".into()
            } else {
                "ppk-v3".into()
            },
            algorithm: meta.algorithm,
            fingerprint: meta.fingerprint,
            bits: meta.bits,
            comment: meta.comment,
            encrypted: meta.encrypted,
            is_fido,
            cert: None,
        });
    }

    // 2. OpenSSH Certificate (`*-cert.pub`)
    if let Ok(cert) = Certificate::from_openssh(trimmed) {
        let pk = PublicKey::new(cert.public_key().clone(), cert.comment());
        return Ok(KeyInspection {
            path: path.to_string(),
            format: "openssh-cert".into(),
            algorithm: algorithm_label(&pk.algorithm()),
            fingerprint: pk.fingerprint(HashAlg::Sha256).to_string(),
            bits: public_key_bits(&pk),
            comment: cert.comment().to_string(),
            encrypted: false,
            is_fido: is_sk_algorithm(&pk.algorithm()),
            cert: Some(inspect_cert(&cert)),
        });
    }

    // 3. OpenSSH Private Key (including encrypted and FIDO2 `sk-*` keys)
    if let Ok(sk) = PrivateKey::from_openssh(trimmed) {
        let pk = sk.public_key();
        let comment = if !sk.comment().is_empty() {
            sk.comment().to_string()
        } else {
            pk.comment().to_string()
        };
        return Ok(KeyInspection {
            path: path.to_string(),
            format: "openssh".into(),
            algorithm: algorithm_label(&pk.algorithm()),
            fingerprint: pk.fingerprint(HashAlg::Sha256).to_string(),
            bits: public_key_bits(pk),
            comment,
            encrypted: sk.is_encrypted(),
            is_fido: is_sk_algorithm(&pk.algorithm()),
            cert: None,
        });
    }

    // 4. OpenSSH Public Key
    if let Ok(pk) = PublicKey::from_openssh(trimmed) {
        return Ok(KeyInspection {
            path: path.to_string(),
            format: "openssh".into(),
            algorithm: algorithm_label(&pk.algorithm()),
            fingerprint: pk.fingerprint(HashAlg::Sha256).to_string(),
            bits: public_key_bits(&pk),
            comment: pk.comment().to_string(),
            encrypted: false,
            is_fido: is_sk_algorithm(&pk.algorithm()),
            cert: None,
        });
    }

    // 5. Legacy PEM / PKCS#1 / PKCS#8 private key
    if trimmed.contains("-----BEGIN ") && trimmed.contains("PRIVATE KEY-----") {
        let encrypted =
            trimmed.contains("ENCRYPTED") || trimmed.contains("Proc-Type: 4,ENCRYPTED");
        let decoded_pk = if !encrypted {
            russh::keys::decode_secret_key(trimmed, None)
                .ok()
                .map(|sk| sk.public_key().clone())
        } else {
            None
        };
        let (algorithm, fingerprint, bits, is_fido) = if let Some(pk) = decoded_pk {
            (
                algorithm_label(&pk.algorithm()),
                pk.fingerprint(HashAlg::Sha256).to_string(),
                public_key_bits(&pk),
                is_sk_algorithm(&pk.algorithm()),
            )
        } else {
            let guessed = if trimmed.contains("RSA PRIVATE KEY") {
                "rsa"
            } else if trimmed.contains("EC PRIVATE KEY") {
                "ecdsa"
            } else if trimmed.contains("DSA PRIVATE KEY") {
                "dsa"
            } else {
                "pem"
            };
            (guessed.to_string(), String::new(), None, false)
        };
        return Ok(KeyInspection {
            path: path.to_string(),
            format: "pem".into(),
            algorithm,
            fingerprint,
            bits,
            comment: String::new(),
            encrypted,
            is_fido,
            cert: None,
        });
    }

    Err("无法识别该文件为 OpenSSH 密钥、证书、PEM 私钥或 PuTTY .ppk 密钥".into())
}

/// Inspect a local key or certificate file by path (expands leading `~`, bounded size).
/// For private key files, automatically attaches sibling `<path>-cert.pub` metadata if present.
pub fn inspect_key_file(path: &str) -> Result<KeyInspection, String> {
    let trimmed = path.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_control) {
        return Err("密钥路径无效".into());
    }
    let expanded = crate::ssh::expand_tilde(trimmed);
    let p = Path::new(&expanded);
    let meta = std::fs::metadata(p).map_err(|e| format!("无法访问密钥文件：{e}"))?;
    if !meta.is_file() {
        return Err("目标路径不是普通文件".into());
    }
    if meta.len() > MAX_INSPECT_KEY_BYTES {
        return Err("密钥文件体积超过限制（128 KB）".into());
    }
    let text = std::fs::read_to_string(p).map_err(|e| format!("读取密钥文件失败：{e}"))?;
    let mut info = inspect_key_text(&expanded, &text)?;

    // If this is a private key without an embedded cert, check for sibling `<path>-cert.pub`.
    if info.cert.is_none() && info.format != "openssh-cert" {
        let sibling = PathBuf::from(format!("{expanded}-cert.pub"));
        if let Ok(sm) = std::fs::metadata(&sibling) {
            if sm.is_file() && sm.len() <= MAX_INSPECT_KEY_BYTES {
                if let Ok(ctext) = std::fs::read_to_string(&sibling) {
                    if let Ok(cert) = Certificate::from_openssh(ctext.trim()) {
                        info.cert = Some(inspect_cert(&cert));
                    }
                }
            }
        }
    }

    Ok(info)
}

#[tauri::command]
pub async fn ssh_key_inspect(path: String) -> Result<KeyInspection, String> {
    tokio::task::spawn_blocking(move || inspect_key_file(&path))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
pub fn ssh_host_ca_list(
    state: State<'_, Mutex<crate::store::Store>>,
) -> Result<Vec<crate::store::SshHostCa>, String> {
    let store = state.lock().map_err(|e| e.to_string())?;
    store.host_ca_list()
}

#[tauri::command]
pub fn ssh_host_ca_upsert(
    state: State<'_, Mutex<crate::store::Store>>,
    input: crate::store::SshHostCaInput,
) -> Result<crate::store::SshHostCa, String> {
    let store = state.lock().map_err(|e| e.to_string())?;
    store.host_ca_upsert(&input)
}

#[tauri::command]
pub fn ssh_host_ca_delete(
    state: State<'_, Mutex<crate::store::Store>>,
    id: String,
) -> Result<(), String> {
    let store = state.lock().map_err(|e| e.to_string())?;
    store.host_ca_delete(&id)?;
    Ok(())
}

#[tauri::command]
pub async fn ssh_known_hosts_cas() -> Result<Vec<KnownHostsCaEntry>, String> {
    tokio::task::spawn_blocking(load_known_hosts_cas)
        .await
        .map_err(|e| e.to_string())
}
