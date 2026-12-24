//! Zero-Knowledge End-to-End Encrypted (E2EE) `.conchvault` envelope cryptography.
//!
//! Uses PBKDF2-HMAC-SHA256 (600,000 iterations by default, OWASP 2023+) and
//! AES-256-GCM authenticated encryption with fixed domain-separated AAD
//! (`conch-e2ee-vault:v1`), backed by `ring` and OS CSPRNG (`getrandom`).

use base64::Engine;
use ring::{
    aead::{Aad, LessSafeKey, Nonce, UnboundKey, AES_256_GCM},
    pbkdf2,
};
use serde::{Deserialize, Serialize};
use std::{
    num::NonZeroU32,
    sync::atomic::{compiler_fence, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

pub const VAULT_FORMAT: &str = "conch-e2ee-vault";
pub const VAULT_VERSION: u32 = 1;
pub const VAULT_KDF: &str = "pbkdf2-hmac-sha256";
pub const VAULT_CIPHER: &str = "aes-256-gcm";
pub const VAULT_AAD: &str = "conch-e2ee-vault:v1";
pub const DEFAULT_PBKDF2_ITERATIONS: u32 = 600_000;
pub const MIN_PASSPHRASE_LEN: usize = 8;
pub const MAX_PASSPHRASE_LEN: usize = 1024;
pub const MAX_VAULT_BYTES: usize = 16 * 1024 * 1024;
pub const SALT_LEN: usize = 32;
pub const NONCE_LEN: usize = 12;
pub const KEY_LEN: usize = 32;
pub(crate) const MIN_PROD_ITERATIONS: u32 = 100_000;
pub(crate) const MIN_ALLOWED_ITERATIONS: u32 = 1_000;
pub(crate) const MAX_ITERATIONS: u32 = 5_000_000;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EncryptedVaultEnvelope {
    pub format: String,
    pub version: u32,
    pub kdf: String,
    pub iterations: u32,
    pub cipher: String,
    pub salt_b64: String,
    pub nonce_b64: String,
    pub aad: String,
    pub ciphertext_b64: String,
    pub device_id: String,
    pub exported_at: u64,
}

pub fn validate_passphrase(passphrase: &str) -> Result<(), String> {
    let len = passphrase.chars().count();
    if len < MIN_PASSPHRASE_LEN {
        return Err(format!(
            "主密码长度至少需要 {MIN_PASSPHRASE_LEN} 位字符（Passphrase must be at least {MIN_PASSPHRASE_LEN} characters）。"
        ));
    }
    if len > MAX_PASSPHRASE_LEN {
        return Err(format!("主密码长度不能超过 {MAX_PASSPHRASE_LEN} 位字符。"));
    }
    Ok(())
}

fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn zeroize(buf: &mut [u8]) {
    buf.fill(0);
    compiler_fence(Ordering::SeqCst);
}

fn derive_key(passphrase: &str, salt: &[u8], iterations: u32) -> Result<[u8; KEY_LEN], String> {
    let iters = NonZeroU32::new(iterations).ok_or_else(|| "KDF 迭代次数无效".to_string())?;
    let mut key = [0u8; KEY_LEN];
    pbkdf2::derive(
        pbkdf2::PBKDF2_HMAC_SHA256,
        iters,
        salt,
        passphrase.as_bytes(),
        &mut key,
    );
    Ok(key)
}

/// Encrypt plaintext bytes into a v1 `.conchvault` envelope using production 600,000 PBKDF2 iterations.
pub fn encrypt_envelope(
    plaintext: &[u8],
    passphrase: &str,
    device_id: &str,
) -> Result<EncryptedVaultEnvelope, String> {
    encrypt_with_iterations(plaintext, passphrase, device_id, DEFAULT_PBKDF2_ITERATIONS)
}

/// Internal testable encryption helper accepting custom PBKDF2 iteration count.
pub(crate) fn encrypt_with_iterations(
    plaintext: &[u8],
    passphrase: &str,
    device_id: &str,
    iterations: u32,
) -> Result<EncryptedVaultEnvelope, String> {
    validate_passphrase(passphrase)?;
    if !(MIN_ALLOWED_ITERATIONS..=MAX_ITERATIONS).contains(&iterations) {
        return Err(format!(
            "PBKDF2 迭代次数超出允许范围（{MIN_ALLOWED_ITERATIONS}–{MAX_ITERATIONS}）。"
        ));
    }
    if plaintext.len() > MAX_VAULT_BYTES {
        return Err("保险库内容超过 16 MiB 大小限制。".into());
    }
    let clean_device = device_id.trim();
    if clean_device.is_empty() || clean_device.len() > 128 || clean_device.chars().any(char::is_control)
    {
        return Err("设备标识无效。".into());
    }

    let mut salt = [0u8; SALT_LEN];
    let mut nonce_bytes = [0u8; NONCE_LEN];
    getrandom::fill(&mut salt).map_err(|e| format!("无法生成随机盐值：{e}"))?;
    getrandom::fill(&mut nonce_bytes).map_err(|e| format!("无法生成随机 Nonce：{e}"))?;

    let mut key = derive_key(passphrase, &salt, iterations)?;
    let unbound = UnboundKey::new(&AES_256_GCM, &key)
        .map_err(|_| "初始化 AES-256-GCM 密钥失败".to_string())?;
    zeroize(&mut key);

    let sealing_key = LessSafeKey::new(unbound);
    let nonce = Nonce::assume_unique_for_key(nonce_bytes);
    let mut in_out = plaintext.to_vec();
    sealing_key
        .seal_in_place_append_tag(nonce, Aad::from(VAULT_AAD.as_bytes()), &mut in_out)
        .map_err(|_| "保险库加密失败".to_string())?;

    let b64 = base64::engine::general_purpose::STANDARD;
    Ok(EncryptedVaultEnvelope {
        format: VAULT_FORMAT.to_string(),
        version: VAULT_VERSION,
        kdf: VAULT_KDF.to_string(),
        iterations,
        cipher: VAULT_CIPHER.to_string(),
        salt_b64: b64.encode(salt),
        nonce_b64: b64.encode(nonce_bytes),
        aad: VAULT_AAD.to_string(),
        ciphertext_b64: b64.encode(&in_out),
        device_id: clean_device.to_string(),
        exported_at: now_unix_secs(),
    })
}

/// Parse `.conchvault` JSON text with strict size and schema enforcement.
pub fn parse_envelope_json(text: &str) -> Result<EncryptedVaultEnvelope, String> {
    if text.len() > MAX_VAULT_BYTES {
        return Err("保险库文件超过 16 MiB 大小限制，已拒绝读取。".into());
    }
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Err("保险库文件为空。".into());
    }
    serde_json::from_str(trimmed).map_err(|e| format!("保险库文件格式无效：{e}"))
}

/// Decrypt and authenticate a `.conchvault` envelope.
///
/// In production builds, rejects KDF downgrade attacks below 100,000 iterations.
pub fn decrypt_envelope(
    envelope: &EncryptedVaultEnvelope,
    passphrase: &str,
) -> Result<Vec<u8>, String> {
    decrypt_envelope_with_min_iterations(envelope, passphrase, MIN_PROD_ITERATIONS)
}

pub(crate) fn decrypt_envelope_with_min_iterations(
    envelope: &EncryptedVaultEnvelope,
    passphrase: &str,
    min_iterations: u32,
) -> Result<Vec<u8>, String> {
    validate_passphrase(passphrase)?;
    if envelope.format != VAULT_FORMAT {
        return Err(format!(
            "不支持的保险库格式「{}」，预期为「{VAULT_FORMAT}」。",
            envelope.format
        ));
    }
    if envelope.version != VAULT_VERSION {
        return Err(format!(
            "不支持的保险库版本 {}，当前仅支持版本 {VAULT_VERSION}。",
            envelope.version
        ));
    }
    if envelope.kdf != VAULT_KDF {
        return Err(format!("不支持的密钥派生算法「{}」。", envelope.kdf));
    }
    if envelope.cipher != VAULT_CIPHER {
        return Err(format!("不支持的加密算法「{}」。", envelope.cipher));
    }
    if envelope.aad != VAULT_AAD {
        return Err("保险库附加认证数据（AAD）不匹配，文件可能已被篡改。".into());
    }
    if envelope.iterations < min_iterations || envelope.iterations > MAX_ITERATIONS {
        return Err(format!(
            "保险库 KDF 迭代次数（{}）不符合安全策略（要求 {min_iterations}–{MAX_ITERATIONS}）。",
            envelope.iterations
        ));
    }

    let b64 = base64::engine::general_purpose::STANDARD;
    let salt = b64
        .decode(envelope.salt_b64.trim())
        .map_err(|_| "保险库盐值编码损坏。".to_string())?;
    if salt.len() != SALT_LEN {
        return Err("保险库盐值长度无效。".into());
    }
    let nonce_vec = b64
        .decode(envelope.nonce_b64.trim())
        .map_err(|_| "保险库 Nonce 编码损坏。".to_string())?;
    if nonce_vec.len() != NONCE_LEN {
        return Err("保险库 Nonce 长度无效。".into());
    }
    let mut nonce_bytes = [0u8; NONCE_LEN];
    nonce_bytes.copy_from_slice(&nonce_vec);

    let mut ciphertext = b64
        .decode(envelope.ciphertext_b64.trim())
        .map_err(|_| "保险库密文编码损坏。".to_string())?;
    if ciphertext.len() < AES_256_GCM.tag_len() {
        return Err("保险库密文不完整或已损坏。".into());
    }

    let mut key = derive_key(passphrase, &salt, envelope.iterations)?;
    let unbound = UnboundKey::new(&AES_256_GCM, &key)
        .map_err(|_| "初始化 AES-256-GCM 解密密钥失败".to_string())?;
    zeroize(&mut key);

    let opening_key = LessSafeKey::new(unbound);
    let nonce = Nonce::assume_unique_for_key(nonce_bytes);
    let plaintext = opening_key
        .open_in_place(nonce, Aad::from(envelope.aad.as_bytes()), &mut ciphertext)
        .map_err(|_| {
            "解密失败：主密码错误或保险库文件已被篡改（Decryption failed: wrong passphrase or tampered vault）。"
                .to_string()
        })?;
    Ok(plaintext.to_vec())
}
