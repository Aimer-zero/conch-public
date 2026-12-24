//! Built-in SSH Key Manager: scan `~/.ssh`, generate Ed25519/RSA-4096 keys,
//! read public keys (never private keys!), and safely deploy public keys to remote `authorized_keys`.

use crate::pty::SessionManager;
use russh::keys::ssh_key::{self, Algorithm, Certificate, HashAlg, LineEnding, PrivateKey, PublicKey};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};
use tauri::State;
use tokio_util::sync::CancellationToken;

const MAX_KEY_FILE_BYTES: u64 = 64 * 1024;

fn default_key_format() -> String {
    "openssh".into()
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SshKeyInfo {
    pub name: String,
    pub path: String,
    pub pub_path: Option<String>,
    pub cert_path: Option<String>,
    pub key_type: String,
    pub algorithm: String,
    pub fingerprint: String,
    pub comment: String,
    pub has_private: bool,
    pub has_public: bool,
    pub has_cert: bool,
    pub encrypted: bool,
    pub bits: Option<usize>,
    #[serde(default = "default_key_format")]
    pub format: String,
    #[serde(default)]
    pub is_fido: bool,
    #[serde(default)]
    pub cert: Option<crate::ssh_pki::CertInspection>,
}

fn dirs_home() -> PathBuf {
    std::env::var("HOME")
        .or_else(|_| std::env::var("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("."))
}

fn default_ssh_dir() -> PathBuf {
    dirs_home().join(".ssh")
}

fn is_skipped_filename(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.starts_with("known_hosts")
        || lower.starts_with("config")
        || lower.starts_with("authorized_keys")
        || matches!(lower.as_str(), "environment" | "rc" | ".ds_store")
        || lower.ends_with(".tmp")
        || lower.ends_with(".bak")
        || lower.ends_with(".old")
        || lower.starts_with('.')
}

fn algorithm_label(alg: &Algorithm) -> String {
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

fn key_bits(pk: &PublicKey) -> Option<usize> {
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

fn read_bounded_text(path: &Path) -> Option<String> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > MAX_KEY_FILE_BYTES {
        return None;
    }
    std::fs::read_to_string(path).ok()
}

pub fn list_keys_in_dir(dir: &Path) -> Result<Vec<SshKeyInfo>, String> {
    if !dir.exists() {
        return Ok(Vec::new());
    }
    let rd = std::fs::read_dir(dir).map_err(|e| format!("读取 SSH 密钥目录失败：{e}"))?;

    #[derive(Default)]
    struct RawSlot {
        priv_path: Option<PathBuf>,
        pub_path: Option<PathBuf>,
        cert_path: Option<PathBuf>,
    }

    let mut slots: BTreeMap<String, RawSlot> = BTreeMap::new();
    for entry in rd.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if is_skipped_filename(&name) {
            continue;
        }
        let path = entry.path();
        let Ok(meta) = std::fs::metadata(&path) else {
            continue;
        };
        if !meta.is_file() || meta.len() > MAX_KEY_FILE_BYTES {
            continue;
        }
        if let Some(stem) = name.strip_suffix("-cert.pub") {
            if !stem.is_empty() {
                slots.entry(stem.to_string()).or_default().cert_path = Some(path);
            }
        } else if let Some(stem) = name.strip_suffix(".pub") {
            if !stem.is_empty() {
                slots.entry(stem.to_string()).or_default().pub_path = Some(path);
            }
        } else {
            slots.entry(name).or_default().priv_path = Some(path);
        }
    }

    let mut out = Vec::new();
    for (stem, slot) in slots {
        let mut parsed_pub: Option<PublicKey> = slot
            .pub_path
            .as_deref()
            .and_then(read_bounded_text)
            .and_then(|txt| PublicKey::from_openssh(txt.trim()).ok());

        let mut parsed_cert: Option<Certificate> = slot
            .cert_path
            .as_deref()
            .and_then(read_bounded_text)
            .and_then(|txt| Certificate::from_openssh(txt.trim()).ok());

        let mut has_private = false;
        let mut encrypted = false;
        let mut priv_comment = String::new();
        let mut format = String::new();

        if let Some(ref pp) = slot.priv_path {
            if let Some(txt) = read_bounded_text(pp) {
                let trimmed = txt.trim_start();
                if trimmed.starts_with("PuTTY-User-Key-File-") {
                    if let Ok(meta) = crate::ssh_pki::parse_ppk_metadata(trimmed) {
                        has_private = true;
                        encrypted = meta.encrypted;
                        priv_comment = meta.comment;
                        format = if meta.version == 2 {
                            "ppk-v2".into()
                        } else {
                            "ppk-v3".into()
                        };
                        if parsed_pub.is_none() {
                            parsed_pub = Some(meta.public_key);
                        }
                    }
                } else if let Ok(sk) = PrivateKey::from_openssh(&txt) {
                    has_private = true;
                    encrypted = sk.is_encrypted();
                    priv_comment = sk.comment().to_string();
                    format = "openssh".into();
                    if parsed_pub.is_none() {
                        parsed_pub = Some(sk.public_key().clone());
                    }
                } else if txt.contains("-----BEGIN ") && txt.contains("PRIVATE KEY-----") {
                    has_private = true;
                    encrypted = txt.contains("ENCRYPTED") || txt.contains("Proc-Type: 4,ENCRYPTED");
                    format = "pem".into();
                    if let Ok(sk) = russh::keys::decode_secret_key(&txt, None) {
                        if parsed_pub.is_none() {
                            parsed_pub = Some(sk.public_key().clone());
                        }
                    }
                }
            }
        }

        if parsed_pub.is_none() && parsed_cert.is_none() && !has_private {
            // Skip unrelated non-key files inside ~/.ssh
            continue;
        }

        if format.is_empty() {
            format = if parsed_pub.is_some() {
                "openssh".into()
            } else if parsed_cert.is_some() {
                "openssh-cert".into()
            } else {
                "openssh".into()
            };
        }

        let cert_meta = parsed_cert.as_ref().map(crate::ssh_pki::inspect_cert);

        let (algorithm, fingerprint, comment, bits, is_fido) = if let Some(pk) = &parsed_pub {
            (
                algorithm_label(&pk.algorithm()),
                pk.fingerprint(HashAlg::Sha256).to_string(),
                if pk.comment().is_empty() {
                    priv_comment
                } else {
                    pk.comment().to_string()
                },
                key_bits(pk),
                crate::ssh_pki::is_sk_algorithm(&pk.algorithm()),
            )
        } else if let Some(cert) = parsed_cert.take() {
            let pk = PublicKey::new(cert.public_key().clone(), cert.comment());
            let info = (
                algorithm_label(&pk.algorithm()),
                pk.fingerprint(HashAlg::Sha256).to_string(),
                cert.comment().to_string(),
                key_bits(&pk),
                crate::ssh_pki::is_sk_algorithm(&pk.algorithm()),
            );
            parsed_cert = Some(cert);
            info
        } else {
            ("unknown".into(), String::new(), priv_comment, None, false)
        };

        let primary_path = slot
            .priv_path
            .as_ref()
            .or(slot.pub_path.as_ref())
            .or(slot.cert_path.as_ref())
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_default();

        let has_pub_file = slot.pub_path.is_some();
        out.push(SshKeyInfo {
            name: stem,
            path: primary_path,
            pub_path: slot.pub_path.map(|p| p.to_string_lossy().to_string()),
            cert_path: parsed_cert
                .is_some()
                .then(|| slot.cert_path.map(|p| p.to_string_lossy().to_string()))
                .flatten(),
            key_type: algorithm.clone(),
            algorithm,
            fingerprint,
            comment,
            has_private,
            has_public: parsed_pub.is_some() && has_pub_file,
            has_cert: parsed_cert.is_some(),
            encrypted,
            bits,
            format,
            is_fido,
            cert: cert_meta,
        });
    }

    Ok(out)
}

fn validate_key_name(name: &str) -> Result<&str, String> {
    let clean = name.trim();
    if clean.is_empty()
        || clean.len() > 128
        || clean.starts_with('.')
        || clean.starts_with('-')
        || clean.contains('/')
        || clean.contains('\\')
        || clean.contains("..")
        || clean.ends_with(".pub")
        || !clean
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
        || is_skipped_filename(clean)
    {
        return Err("密钥文件名无效（仅允许字母、数字、点、下划线和连字符，且不能覆盖系统配置文件）".into());
    }
    Ok(clean)
}

fn write_new_file(path: &Path, content: &[u8], #[allow(unused)] mode: u32) -> Result<(), String> {
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(mode);
    }
    let mut f = opts
        .open(path)
        .map_err(|e| format!("写入文件 {} 失败：{e}", path.display()))?;
    f.write_all(content)
        .map_err(|e| format!("写入密钥数据失败：{e}"))?;
    f.sync_all().ok();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode));
    }
    Ok(())
}

pub fn generate_key_in_dir(
    dir: &Path,
    name: &str,
    algorithm: &str,
    comment: &str,
    passphrase: Option<&str>,
) -> Result<SshKeyInfo, String> {
    let clean_name = validate_key_name(name)?;
    let clean_comment = comment.trim();
    if clean_comment.len() > 256 || clean_comment.chars().any(char::is_control) {
        return Err("密钥注释过长或包含非法控制字符".into());
    }
    let alg = algorithm.trim().to_ascii_lowercase();
    if !matches!(alg.as_str(), "ed25519" | "rsa" | "rsa-4096" | "rsa4096") {
        return Err("仅支持生成 ed25519 或 rsa-4096 密钥".into());
    }

    std::fs::create_dir_all(dir).map_err(|e| format!("创建 SSH 目录失败：{e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
    }

    let priv_path = dir.join(clean_name);
    let pub_path = dir.join(format!("{clean_name}.pub"));
    if priv_path.exists() || pub_path.exists() {
        return Err(format!("密钥「{clean_name}」已存在，拒绝覆盖"));
    }

    let pass = passphrase.filter(|p| !p.is_empty());

    if alg == "ed25519" {
        let mut sk = PrivateKey::random(&mut russh::keys::key::safe_rng(), Algorithm::Ed25519)
            .map_err(|e| format!("生成 Ed25519 密钥失败：{e}"))?;
        if !clean_comment.is_empty() {
            sk.set_comment(clean_comment);
        }
        let pub_line = sk
            .public_key()
            .to_openssh()
            .map_err(|e| format!("序列化公钥失败：{e}"))?
            + "\n";
        let final_sk = if let Some(pw) = pass {
            sk.encrypt(&mut russh::keys::key::safe_rng(), pw)
                .map_err(|e| format!("加密私钥失败：{e}"))?
        } else {
            sk
        };
        let priv_pem = final_sk
            .to_openssh(LineEnding::LF)
            .map_err(|e| format!("序列化私钥失败：{e}"))?;

        write_new_file(&priv_path, priv_pem.as_bytes(), 0o600)?;
        if let Err(err) = write_new_file(&pub_path, pub_line.as_bytes(), 0o644) {
            let _ = std::fs::remove_file(&priv_path);
            return Err(err);
        }
    } else {
        // Prefer system ssh-keygen for fast native RSA-4096 generation; fall back to pure Rust if absent.
        let mut cmd = std::process::Command::new("ssh-keygen");
        cmd.args(["-q", "-t", "rsa", "-b", "4096", "-N", pass.unwrap_or(""), "-C", clean_comment, "-f"])
            .arg(&priv_path);
        match cmd.output() {
            Ok(out) if out.status.success() => {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    let _ = std::fs::set_permissions(&priv_path, std::fs::Permissions::from_mode(0o600));
                    let _ = std::fs::set_permissions(&pub_path, std::fs::Permissions::from_mode(0o644));
                }
            }
            _ => {
                let mut sk = PrivateKey::random(
                    &mut russh::keys::key::safe_rng(),
                    Algorithm::Rsa { hash: None },
                )
                .map_err(|e| format!("生成 RSA 密钥失败：{e}"))?;
                if !clean_comment.is_empty() {
                    sk.set_comment(clean_comment);
                }
                let pub_line = sk
                    .public_key()
                    .to_openssh()
                    .map_err(|e| format!("序列化公钥失败：{e}"))?
                    + "\n";
                let final_sk = if let Some(pw) = pass {
                    sk.encrypt(&mut russh::keys::key::safe_rng(), pw)
                        .map_err(|e| format!("加密私钥失败：{e}"))?
                } else {
                    sk
                };
                let priv_pem = final_sk
                    .to_openssh(LineEnding::LF)
                    .map_err(|e| format!("序列化私钥失败：{e}"))?;
                write_new_file(&priv_path, priv_pem.as_bytes(), 0o600)?;
                if let Err(err) = write_new_file(&pub_path, pub_line.as_bytes(), 0o644) {
                    let _ = std::fs::remove_file(&priv_path);
                    return Err(err);
                }
            }
        }
    }

    list_keys_in_dir(dir)?
        .into_iter()
        .find(|k| k.name == clean_name)
        .ok_or_else(|| "密钥已生成但未能重新读取信息".into())
}

/// Strictly reads ONLY `.pub` public key files residing inside `ssh_dir` (refuses private keys and path escapes).
pub fn read_public_key_in_dir(ssh_dir: &Path, path: &str) -> Result<String, String> {
    let expanded = crate::ssh::expand_tilde(path.trim());
    if expanded.is_empty() || expanded.chars().any(char::is_control) {
        return Err("公钥路径无效".into());
    }
    let raw_path = PathBuf::from(&expanded);
    let candidate = if raw_path.is_absolute() {
        raw_path
    } else {
        ssh_dir.join(raw_path)
    };
    let file_name = candidate
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or("无效的公钥文件名")?;
    if !file_name.ends_with(".pub") {
        return Err("安全限制：仅允许读取 ~/.ssh 下的 .pub 公钥文件，禁止读取私钥".into());
    }
    let canonical_dir = std::fs::canonicalize(ssh_dir)
        .map_err(|e| format!("无法访问 SSH 密钥目录：{e}"))?;
    let canonical_target = std::fs::canonicalize(&candidate)
        .map_err(|e| format!("无法读取公钥文件：{e}"))?;
    if !canonical_target.starts_with(&canonical_dir) {
        return Err("安全限制：公钥路径必须位于 ~/.ssh 目录内".into());
    }
    let meta = std::fs::metadata(&canonical_target).map_err(|e| e.to_string())?;
    if !meta.is_file() || meta.len() > MAX_KEY_FILE_BYTES {
        return Err("目标不是有效的公钥文件或体积过大".into());
    }
    let content = std::fs::read_to_string(&canonical_target)
        .map_err(|e| format!("读取公钥内容失败：{e}"))?;
    let trimmed = content.trim().to_string();
    if trimmed.contains("PRIVATE KEY") {
        return Err("安全限制：检测到私钥内容，已拒绝读取".into());
    }
    if PublicKey::from_openssh(&trimmed).is_err() && Certificate::from_openssh(&trimmed).is_err() {
        return Err("文件内容不是有效的 OpenSSH 公钥或证书".into());
    }
    Ok(trimmed)
}

/// Validate a single-line OpenSSH public key and build a safely quoted remote `authorized_keys` install script.
pub fn build_deploy_authorized_keys_script(pub_key_line: &str) -> Result<String, String> {
    let trimmed = pub_key_line.trim();
    if trimmed.is_empty()
        || trimmed.len() > 16384
        || trimmed.contains('\n')
        || trimmed.contains('\r')
        || trimmed.contains('\0')
        || trimmed.chars().any(char::is_control)
    {
        return Err("公钥必须为单行且不能包含换行或控制字符".into());
    }
    if trimmed.contains("PRIVATE KEY") {
        return Err("拒绝部署私钥内容".into());
    }
    // Strict OpenSSH public key format verification.
    let parsed = PublicKey::from_openssh(trimmed)
        .map_err(|e| format!("无效的 OpenSSH 公钥格式：{e}"))?;
    // Reject shell metacharacters in the comment portion too for defense-in-depth.
    if parsed
        .comment()
        .to_string()
        .chars()
        .any(|c| matches!(c, '`' | '$' | ';' | '|' | '&' | '<' | '>' | '\'' | '"' | '\\'))
    {
        return Err("公钥注释包含不安全的 Shell 元字符，请先清理注释".into());
    }
    let quoted = crate::shell_integration::shell_quote(trimmed);
    Ok(format!(
        "umask 077 && mkdir -p \"$HOME/.ssh\" && chmod 700 \"$HOME/.ssh\" && \
         touch \"$HOME/.ssh/authorized_keys\" && chmod 600 \"$HOME/.ssh/authorized_keys\" && \
         if grep -qxF -- {quoted} \"$HOME/.ssh/authorized_keys\" 2>/dev/null; then \
           printf 'ALREADY_EXISTS\\n'; \
         else \
           [ -n \"$(tail -c 1 \"$HOME/.ssh/authorized_keys\" 2>/dev/null)\" ] && printf '\\n' >> \"$HOME/.ssh/authorized_keys\"; \
           printf '%s\\n' {quoted} >> \"$HOME/.ssh/authorized_keys\" && chmod 600 \"$HOME/.ssh/authorized_keys\" && printf 'DEPLOYED\\n'; \
         fi"
    ))
}

#[tauri::command]
pub async fn ssh_key_list() -> Result<Vec<SshKeyInfo>, String> {
    tokio::task::spawn_blocking(|| list_keys_in_dir(&default_ssh_dir()))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn ssh_key_generate(
    name: String,
    algorithm: String,
    comment: String,
    passphrase: Option<String>,
) -> Result<SshKeyInfo, String> {
    tokio::task::spawn_blocking(move || {
        generate_key_in_dir(
            &default_ssh_dir(),
            &name,
            &algorithm,
            &comment,
            passphrase.as_deref(),
        )
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn ssh_key_read_public(path: String) -> Result<String, String> {
    tokio::task::spawn_blocking(move || read_public_key_in_dir(&default_ssh_dir(), &path))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn ssh_key_deploy(
    mgr: State<'_, SessionManager>,
    sid: String,
    pub_key_path: String,
) -> Result<String, String> {
    let pub_key = tokio::task::spawn_blocking(move || {
        read_public_key_in_dir(&default_ssh_dir(), &pub_key_path)
    })
    .await
    .map_err(|e| e.to_string())??;
    let script = build_deploy_authorized_keys_script(&pub_key)?;
    let handle = mgr.ssh_handle(&sid)?;
    let (output, code, interrupted, _truncated) =
        crate::ssh::exec_once(&handle, &script, 15, &CancellationToken::new()).await?;
    if interrupted || code != Some(0) {
        return Err(format!("部署公钥失败：{}", output.trim()));
    }
    if output.contains("ALREADY_EXISTS") {
        Ok("already_exists".into())
    } else {
        Ok("deployed".into())
    }
}
