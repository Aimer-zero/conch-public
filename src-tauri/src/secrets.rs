use base64::{engine::general_purpose::STANDARD, Engine};
use keyring::Entry;
use ring::aead::{Aad, LessSafeKey, Nonce, UnboundKey, AES_256_GCM};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
};

/// Historical bundle identifiers whose Keychain entries are migrated on read.
pub const LEGACY_SERVICES: &[&str] = &["cc.conch.app"];

/// Single OS Keychain master key account used to seal all host/DB/infra/LLM secrets in
/// `<app_data_dir>/vault.v1.enc` via AES-256-GCM (eliminates N×Keychain ACL prompts and
/// per-host breakage on macOS while keeping zero plaintext on disk).
pub const VAULT_MASTER_KEY_ACCOUNT: &str = "conch.vault.master_key.v1";
const VAULT_FILENAME: &str = "vault.v1.enc";
const VAULT_LOCK_FILENAME: &str = ".vault.v1.lock";

static SERVICE: OnceLock<String> = OnceLock::new();
static IDENTIFIER: OnceLock<String> = OnceLock::new();
static VAULT_DIR: OnceLock<PathBuf> = OnceLock::new();
static MASTER_KEY_CACHE: Mutex<Option<(String, [u8; 32])>> = Mutex::new(None);
type SecretReadCacheMap = BTreeMap<String, (std::time::Instant, Option<String>)>;

static READ_CACHE: OnceLock<Mutex<SecretReadCacheMap>> = OnceLock::new();

fn read_cache() -> &'static Mutex<SecretReadCacheMap> {
    READ_CACHE.get_or_init(|| Mutex::new(BTreeMap::new()))
}

fn invalidate_read_cache_key(key: &str) {
    if let Ok(mut map) = read_cache().lock() {
        map.remove(key);
    }
}

/// Read a secret with a short-lived in-memory TTL cache to prevent concurrent DB/infra queries
/// from serializing on `ACCESS` lock and OS Keychain IPC (`securityd`). Invalidated automatically
/// on `secrets::set` and `secrets::delete`.
pub fn get_cached(key: &str, ttl: std::time::Duration) -> Result<Option<String>, String> {
    let now = std::time::Instant::now();
    if let Ok(map) = read_cache().lock() {
        if let Some((stored_at, val)) = map.get(key) {
            if now.duration_since(*stored_at) < ttl {
                return Ok(val.clone());
            }
        }
    }
    let fresh = get(key)?;
    if let Ok(mut map) = read_cache().lock() {
        if map.len() >= 128 && !map.contains_key(key) {
            map.retain(|_, (ts, _)| now.duration_since(*ts) < ttl);
        }
        map.insert(key.to_string(), (now, fresh.clone()));
    }
    Ok(fresh)
}

#[allow(dead_code)]
pub fn clear_read_cache() {
    if let Ok(mut map) = read_cache().lock() {
        map.clear();
    }
}
#[cfg(unix)]
static STARTUP_EXE_IDENTITY: OnceLock<(PathBuf, u64, u64)> = OnceLock::new();

fn service_for(identifier: &str) -> String {
    if identifier == "cc.conch.app" {
        "conch".into()
    } else {
        format!("conch.{identifier}")
    }
}

/// Resolve legacy service names eligible for read-through migration.
///
/// Only production identifiers (`cc.conch.app` / `cc.conch.desktop`) read through
/// legacy production services; preview/QA/test identifiers remain strictly isolated.
pub(crate) fn legacy_services_for(identifier: &str, active: &str) -> Vec<String> {
    if !matches!(identifier, "cc.conch.app" | "cc.conch.desktop") {
        return Vec::new();
    }
    let mut out = Vec::new();
    for legacy_id in LEGACY_SERVICES {
        for candidate in [service_for(legacy_id), (*legacy_id).to_string()] {
            if candidate != active && !out.contains(&candidate) {
                out.push(candidate);
            }
        }
    }
    out
}

pub fn service() -> Result<&'static str, String> {
    SERVICE
        .get()
        .map(String::as_str)
        .ok_or_else(|| "凭据命名空间未初始化，已拒绝访问系统凭据".into())
}

pub fn configure_scope(identifier: &str) -> Result<(), String> {
    if identifier.is_empty()
        || identifier.len() > 200
        || !identifier
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b".-_".contains(&c))
    {
        return Err("凭据命名空间无效".into());
    }
    let requested = service_for(identifier);
    let active = SERVICE.get_or_init(|| requested.clone());
    let _ = IDENTIFIER.get_or_init(|| identifier.to_string());
    #[cfg(unix)]
    capture_startup_exe_identity();
    if active != &requested {
        return Err("凭据命名空间已初始化，不能切换".into());
    }
    Ok(())
}

/// Bind the app data directory used for the AES-256-GCM encrypted local credential vault
/// (`<dir>/vault.v1.enc`), sealed by the single OS Keychain master key `conch.vault.master_key.v1`.
pub fn configure_vault_dir(dir: &Path) -> Result<(), String> {
    if dir.as_os_str().is_empty() {
        return Err("凭据保险库目录无效".into());
    }
    let _ = VAULT_DIR.get_or_init(|| dir.to_path_buf());
    Ok(())
}

#[cfg(unix)]
fn capture_startup_exe_identity() {
    use std::os::unix::fs::MetadataExt;
    let _ = STARTUP_EXE_IDENTITY.get_or_init(|| {
        let exe = std::env::current_exe().unwrap_or_default();
        let (dev, ino) = std::fs::metadata(&exe)
            .map(|m| (m.dev(), m.ino()))
            .unwrap_or((0, 0));
        (exe, dev, ino)
    });
}

#[cfg(unix)]
fn is_running_stale_upgraded_binary() -> bool {
    use std::os::unix::fs::MetadataExt;
    let Some((exe, start_dev, start_ino)) = STARTUP_EXE_IDENTITY.get() else {
        return false;
    };
    if *start_ino == 0 || exe.as_os_str().is_empty() {
        return false;
    }
    match std::fs::metadata(exe) {
        Ok(cur) => cur.dev() != *start_dev || cur.ino() != *start_ino,
        Err(_) => true,
    }
}

#[cfg(not(unix))]
fn is_running_stale_upgraded_binary() -> bool {
    false
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct EncryptedVaultFile {
    version: u32,
    scope: String,
    entries: BTreeMap<String, String>,
}

fn encrypt_vault_value(
    master_key: &[u8; 32],
    scope: &str,
    key: &str,
    plaintext: &str,
) -> Result<String, String> {
    let mut nonce_bytes = [0u8; 12];
    getrandom::fill(&mut nonce_bytes).map_err(|_| "生成加密随机数失败".to_string())?;
    let unbound = UnboundKey::new(&AES_256_GCM, master_key)
        .map_err(|_| "初始化凭据加密密钥失败".to_string())?;
    let aead = LessSafeKey::new(unbound);
    let aad = format!("conch-vault-v1:{scope}:{key}");
    let mut in_out = plaintext.as_bytes().to_vec();
    aead.seal_in_place_append_tag(
        Nonce::assume_unique_for_key(nonce_bytes),
        Aad::from(aad.as_bytes()),
        &mut in_out,
    )
    .map_err(|_| "凭据加密失败".to_string())?;
    let mut combined = Vec::with_capacity(12 + in_out.len());
    combined.extend_from_slice(&nonce_bytes);
    combined.extend_from_slice(&in_out);
    Ok(STANDARD.encode(combined))
}

fn decrypt_vault_value(
    master_key: &[u8; 32],
    scope: &str,
    key: &str,
    encoded: &str,
) -> Result<String, String> {
    let raw = STANDARD
        .decode(encoded.trim())
        .map_err(|_| "凭据密文解码失败".to_string())?;
    if raw.len() < 12 + 16 {
        return Err("凭据密文长度无效".into());
    }
    let mut nonce_bytes = [0u8; 12];
    nonce_bytes.copy_from_slice(&raw[..12]);
    let mut ciphertext = raw[12..].to_vec();
    let unbound = UnboundKey::new(&AES_256_GCM, master_key)
        .map_err(|_| "初始化凭据解密密钥失败".to_string())?;
    let aead = LessSafeKey::new(unbound);
    let aad = format!("conch-vault-v1:{scope}:{key}");
    let plain = aead
        .open_in_place(
            Nonce::assume_unique_for_key(nonce_bytes),
            Aad::from(aad.as_bytes()),
            &mut ciphertext,
        )
        .map_err(|_| "凭据完整性校验失败（密钥不匹配或密文已损坏）".to_string())?;
    String::from_utf8(plain.to_vec()).map_err(|_| "凭据明文 UTF-8 解码失败".to_string())
}

#[cfg(unix)]
struct VaultFileLock(std::fs::File);

#[cfg(unix)]
impl Drop for VaultFileLock {
    fn drop(&mut self) {
        use std::os::unix::io::AsRawFd;
        // SAFETY: unlocking a file descriptor we own.
        unsafe {
            libc::flock(self.0.as_raw_fd(), libc::LOCK_UN);
        }
    }
}

#[cfg(unix)]
fn acquire_vault_flock(dir: &Path) -> Result<VaultFileLock, String> {
    use std::os::unix::fs::OpenOptionsExt;
    use std::os::unix::io::AsRawFd;
    let _ = std::fs::create_dir_all(dir);
    let lock_path = dir.join(VAULT_LOCK_FILENAME);
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(&lock_path)
        .map_err(|e| format!("无法打开凭据保险库锁文件：{e}"))?;
    // SAFETY: exclusive advisory lock on an open file descriptor owned by `file`.
    let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX) };
    if rc != 0 {
        return Err("无法获取凭据保险库进程锁".into());
    }
    Ok(VaultFileLock(file))
}

#[cfg(not(unix))]
struct VaultFileLock;

#[cfg(not(unix))]
fn acquire_vault_flock(dir: &Path) -> Result<VaultFileLock, String> {
    let _ = std::fs::create_dir_all(dir);
    Ok(VaultFileLock)
}

fn load_vault_file(dir: &Path, scope: &str) -> Result<Option<EncryptedVaultFile>, String> {
    let path = dir.join(VAULT_FILENAME);
    let meta = match std::fs::symlink_metadata(&path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("读取凭据保险库元信息失败：{e}")),
    };
    if !meta.file_type().is_file() {
        return Err("拒绝读取非普通文件类型的凭据保险库".into());
    }
    let bytes = std::fs::read(&path).map_err(|e| format!("读取凭据保险库失败：{e}"))?;
    let parsed: EncryptedVaultFile =
        serde_json::from_slice(&bytes).map_err(|e| format!("解析凭据保险库失败：{e}"))?;
    if parsed.version != 1 || parsed.scope != scope {
        return Err("凭据保险库版本或命名空间不匹配".into());
    }
    Ok(Some(parsed))
}

fn save_vault_file_atomic(dir: &Path, vault: &EncryptedVaultFile) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("创建凭据保险库目录失败：{e}"))?;
    let target = dir.join(VAULT_FILENAME);
    if let Ok(meta) = std::fs::symlink_metadata(&target) {
        if !meta.file_type().is_file() {
            return Err("拒绝覆盖非普通文件类型的凭据保险库".into());
        }
    }
    let tmp = dir.join(format!(".{VAULT_FILENAME}.{}.tmp", std::process::id()));
    let payload = serde_json::to_vec(vault).map_err(|e| format!("序列化凭据保险库失败：{e}"))?;
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&tmp)
            .map_err(|e| format!("写入凭据保险库临时文件失败：{e}"))?;
        f.write_all(&payload)
            .map_err(|e| format!("写入凭据保险库临时文件失败：{e}"))?;
        let _ = f.sync_all();
    }
    #[cfg(not(unix))]
    {
        std::fs::write(&tmp, &payload)
            .map_err(|e| format!("写入凭据保险库临时文件失败：{e}"))?;
    }
    std::fs::rename(&tmp, &target).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("原子更新凭据保险库失败：{e}")
    })
}

fn vault_get_with_key(
    dir: &Path,
    scope: &str,
    master_key: &[u8; 32],
    key: &str,
) -> Result<Option<String>, String> {
    let _flock = acquire_vault_flock(dir)?;
    let Some(vault) = load_vault_file(dir, scope)? else {
        return Ok(None);
    };
    let Some(enc) = vault.entries.get(key) else {
        return Ok(None);
    };
    decrypt_vault_value(master_key, scope, key, enc).map(Some)
}

fn vault_set_with_key(
    dir: &Path,
    scope: &str,
    master_key: &[u8; 32],
    key: &str,
    plaintext: &str,
) -> Result<(), String> {
    let _flock = acquire_vault_flock(dir)?;
    let mut vault = load_vault_file(dir, scope)?.unwrap_or_else(|| EncryptedVaultFile {
        version: 1,
        scope: scope.to_string(),
        entries: BTreeMap::new(),
    });
    let enc = encrypt_vault_value(master_key, scope, key, plaintext)?;
    vault.entries.insert(key.to_string(), enc);
    save_vault_file_atomic(dir, &vault)
}

fn vault_delete_entry(dir: &Path, scope: &str, key: &str) -> Result<(), String> {
    let _flock = acquire_vault_flock(dir)?;
    let Some(mut vault) = load_vault_file(dir, scope)? else {
        return Ok(());
    };
    if vault.entries.remove(key).is_some() {
        save_vault_file_atomic(dir, &vault)?;
    }
    Ok(())
}

fn decode_master_key_b64(encoded: &str) -> Result<[u8; 32], String> {
    let raw = STANDARD
        .decode(encoded.trim())
        .map_err(|_| "主密钥解码失败".to_string())?;
    if raw.len() != 32 {
        return Err("主密钥长度无效".into());
    }
    let mut out = [0u8; 32];
    out.copy_from_slice(&raw);
    Ok(out)
}

fn load_existing_master_key(active: &str) -> Result<Option<[u8; 32]>, String> {
    if let Ok(cache) = MASTER_KEY_CACHE.lock() {
        if let Some((cached_svc, key)) = cache.as_ref() {
            if cached_svc == active {
                return Ok(Some(*key));
            }
        }
    }
    match entry_for_service(active, VAULT_MASTER_KEY_ACCOUNT)?.get_password() {
        Ok(b64) => {
            let key = decode_master_key_b64(&b64)?;
            if let Ok(mut cache) = MASTER_KEY_CACHE.lock() {
                *cache = Some((active.to_string(), key));
            }
            Ok(Some(key))
        }
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(e) => Err(explain(e)),
    }
}

fn load_or_create_master_key(active: &str) -> Result<[u8; 32], String> {
    if let Some(existing) = load_existing_master_key(active)? {
        return Ok(existing);
    }
    let mut fresh = [0u8; 32];
    getrandom::fill(&mut fresh).map_err(|_| "生成主密钥随机数失败".to_string())?;
    let b64 = STANDARD.encode(fresh);
    entry_for_service(active, VAULT_MASTER_KEY_ACCOUNT)?
        .set_password(&b64)
        .map_err(explain)?;
    if let Ok(mut cache) = MASTER_KEY_CACHE.lock() {
        *cache = Some((active.to_string(), fresh));
    }
    Ok(fresh)
}

// Native credential stores are not reliable under concurrent access to the same entry.
static ACCESS: Mutex<()> = Mutex::new(());

const PREFIX: &str = "conch.";

fn validate_key(key: &str) -> Result<String, String> {
    if key.is_empty() || key.len() > 2000 || key.chars().any(char::is_control) {
        return Err("凭据标识无效".into());
    }
    Ok(format!("{PREFIX}{key}"))
}

fn entry_for_service(svc: &str, user: &str) -> Result<Entry, String> {
    Entry::new(svc, user).map_err(explain)
}

fn entry(key: &str) -> Result<Entry, String> {
    let user = validate_key(key)?;
    entry_for_service(service()?, &user)
}

pub fn set(key: &str, value: &str) -> Result<(), String> {
    invalidate_read_cache_key(key);
    let _guard = ACCESS.lock().map_err(|_| "凭据存储锁不可用，请重启应用")?;
    let user = validate_key(key)?;
    let active = service()?;
    let res = if let Some(dir) = VAULT_DIR.get() {
        let mk = load_or_create_master_key(active)?;
        vault_set_with_key(dir, active, &mk, key, value)
    } else {
        entry_for_service(active, &user)?
            .set_password(value)
            .map_err(explain)
    };
    invalidate_read_cache_key(key);
    res
}

pub(crate) fn read_through_with<R, W>(
    active: &str,
    legacy_services: &[String],
    user: &str,
    mut read: R,
    mut write: W,
) -> Result<Option<String>, String>
where
    R: FnMut(&str, &str) -> Result<Option<String>, String>,
    W: FnMut(&str, &str, &str) -> Result<(), String>,
{
    if let Some(found) = read(active, user)? {
        return Ok(Some(found));
    }
    for legacy in legacy_services {
        if legacy == active {
            continue;
        }
        if let Ok(Some(found)) = read(legacy, user) {
            let _ = write(active, user, &found);
            return Ok(Some(found));
        }
    }
    Ok(None)
}

pub fn get(key: &str) -> Result<Option<String>, String> {
    let _guard = ACCESS.lock().map_err(|_| "凭据存储锁不可用，请重启应用")?;
    let user = validate_key(key)?;
    let active = service()?;
    let legacy = IDENTIFIER
        .get()
        .map(|id| legacy_services_for(id, active))
        .unwrap_or_default();

    let read_legacy = || {
        read_through_with(
            active,
            &legacy,
            &user,
            |svc, u| match entry_for_service(svc, u)?.get_password() {
                Ok(v) => Ok(Some(v)),
                Err(keyring::Error::NoEntry) => Ok(None),
                Err(e) => Err(explain(e)),
            },
            |svc, u, val| entry_for_service(svc, u)?.set_password(val).map_err(explain),
        )
    };

    if let Some(dir) = VAULT_DIR.get() {
        match load_existing_master_key(active) {
            Ok(Some(mk)) => {
                if let Some(found) = vault_get_with_key(dir, active, &mk, key)? {
                    return Ok(Some(found));
                }
                let legacy_found = read_legacy()?;
                if let Some(ref val) = legacy_found {
                    // Auto-migrate legacy per-host Keychain item into the single-master-key
                    // AES-256-GCM vault so future reads never touch per-host Keychain ACLs again.
                    let _ = vault_set_with_key(dir, active, &mk, key, val);
                }
                return Ok(legacy_found);
            }
            Ok(None) => {
                let legacy_found = read_legacy()?;
                if let Some(ref val) = legacy_found {
                    if let Ok(mk) = load_or_create_master_key(active) {
                        let _ = vault_set_with_key(dir, active, &mk, key, val);
                    }
                }
                return Ok(legacy_found);
            }
            Err(mk_err) => {
                // Master key exists in Keychain but this process lacks ACL (e.g. headless mcp-serve
                // after an ad-hoc upgrade). Try legacy entry just in case, otherwise surface the
                // exact single-master-key authorization error.
                if let Ok(Some(val)) = read_legacy() {
                    return Ok(Some(val));
                }
                return Err(mk_err);
            }
        }
    }

    read_legacy()
}

pub fn delete(key: &str) -> Result<(), String> {
    invalidate_read_cache_key(key);
    let _guard = ACCESS.lock().map_err(|_| "凭据存储锁不可用，请重启应用")?;
    let user = validate_key(key)?;
    let active = service()?;
    if let Some(dir) = VAULT_DIR.get() {
        vault_delete_entry(dir, active, key)?;
        // Best-effort cleanup of any legacy per-key Keychain entry without failing delete if
        // the legacy item is absent or locked.
        if let Ok(e) = Entry::new(active, &user) {
            let _ = e.delete_credential();
        }
    } else {
        match entry_for_service(active, &user)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => {}
            Err(e) => return Err(explain(e)),
        }
    }
    if let Some(id) = IDENTIFIER.get() {
        for legacy in legacy_services_for(id, active) {
            if let Ok(e) = Entry::new(&legacy, &user) {
                let _ = e.delete_credential();
            }
        }
    }
    Ok(())
}

pub fn backend() -> &'static str {
    if cfg!(target_os = "macos") {
        "macOS 钥匙串"
    } else if cfg!(target_os = "windows") {
        "Windows 凭据管理器"
    } else {
        "Linux Secret Service"
    }
}

fn explain(error: keyring::Error) -> String {
    explain_for_os(error, cfg!(target_os = "linux"), cfg!(target_os = "windows"))
}

/// Extract ONLY a safe numeric macOS Security framework `OSStatus` (e.g. `-25308` or `-25293`)
/// from a keyring error without ever exposing arbitrary backend error text or credential payloads.
/// Inspects both `Display` and `Debug` (since `security-framework`'s `Error::Debug` contains the
/// numeric `code` even when `Display` only shows localized text) plus known static status phrases.
fn safe_macos_osstatus(error: &keyring::Error) -> Option<i32> {
    let inner: &(dyn std::error::Error + Send + Sync) = match error {
        keyring::Error::NoStorageAccess(e) | keyring::Error::PlatformFailure(e) => e.as_ref(),
        _ => return None,
    };
    for text in [inner.to_string(), format!("{inner:?}")] {
        for token in text.split(|c: char| !(c.is_ascii_digit() || c == '-')) {
            if let Ok(code) = token.parse::<i32>() {
                if code == -128 || (-26000..=-25000).contains(&code) {
                    return Some(code);
                }
            }
        }
        let lower = text.to_ascii_lowercase();
        if lower.contains("interaction is not allowed")
            || lower.contains("errsecinteractionnotallowed")
        {
            return Some(-25308);
        }
        if lower.contains("user canceled")
            || lower.contains("user cancelled")
            || lower.contains("errsecusercanceled")
        {
            return Some(-128);
        }
        if lower.contains("auth failed")
            || lower.contains("authorization failed")
            || lower.contains("auth_denied")
            || lower.contains("passphrase you entered is not correct")
            || lower.contains("errsecauthfailed")
        {
            return Some(-25293);
        }
    }
    None
}

/// Safe local machine hostname (never contains credentials) so Keychain authorization errors tell
/// the operator WHICH Mac needs approval.
fn safe_local_hostname() -> String {
    #[cfg(unix)]
    {
        let mut buf = [0u8; 256];
        // SAFETY: POSIX gethostname writes a NUL-terminated string into `buf` up to `buf.len()`.
        let rc = unsafe { libc::gethostname(buf.as_mut_ptr() as *mut libc::c_char, buf.len()) };
        if rc == 0 {
            let len = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
            if let Ok(s) = std::str::from_utf8(&buf[..len]) {
                let clean = s.trim();
                if !clean.is_empty() {
                    return clean.to_string();
                }
            }
        }
    }
    for key in ["COMPUTERNAME", "HOSTNAME"] {
        if let Ok(v) = std::env::var(key) {
            let clean = v.trim();
            if !clean.is_empty() {
                return clean.to_string();
            }
        }
    }
    "本机".into()
}

/// Safe executable path + process role (`Conch.app` vs headless `conch mcp-serve`) so Keychain
/// authorization instructions name the exact program to authorize in macOS Keychain Access.
pub(crate) fn macos_keychain_remediation_hint() -> String {
    let host = safe_local_hostname();
    let exe = std::env::current_exe()
        .ok()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| "/Applications/Conch.app/Contents/MacOS/conch".into());
    let is_headless_mcp = std::env::args().any(|a| a == "mcp-serve");
    let proc_role = if is_headless_mcp {
        format!("无窗口 MCP 子进程 `{exe}` (mcp-serve)")
    } else {
        format!("桌面程序 `{exe}` (Conch.app)")
    };
    let svc = SERVICE.get().map(String::as_str).unwrap_or("conch");
    let stale_prefix = if is_headless_mcp && is_running_stale_upgraded_binary() {
        "检测到磁盘上的 Conch.app 已升级，当前无窗口 MCP 进程仍在运行升级前的旧二进制，请先在 AI 客户端重连/重启 Conch MCP 服务。"
    } else {
        ""
    };
    format!(
        "{stale_prefix}请在「{host}」这台 Mac 上授权 {proc_role} 访问登录钥匙串（服务名 `{svc}`，统一主密钥 `{VAULT_MASTER_KEY_ACCOUNT}`）：\
         1) 在 Conch 桌面端打开目标主机 SSH 终端并点击「始终允许」（MCP 会自动复用桌面端活会话，并将凭据自动迁移至单主密钥加密保险库）；\
         2) 或打开「钥匙串访问 (Keychain Access) → 登录」，找到 `{svc}` 条目 →「访问控制」允许 `{exe}`；\
         3) 本地开发构建建议运行一次 `scripts/setup-macos-local-signing.sh` 固定本机签名证书，彻底消除每次升级重置钥匙串授权的问题。"
    )
}

pub(crate) fn explain_for_os(error: keyring::Error, is_linux: bool, is_windows: bool) -> String {
    if is_linux
        && matches!(
            error,
            keyring::Error::NoStorageAccess(_) | keyring::Error::PlatformFailure(_)
        )
    {
        // Never include backend payloads: some providers return credential attributes/bytes.
        return "Linux Secret Service：D-Bus 凭据服务不可用或尚未解锁（Secret Service unavailable/locked）。请在桌面会话中安装并启动 GNOME Keyring（`gnome-keyring-daemon --start --components=secrets`）或 KDE KWallet，并确认 `org.freedesktop.secrets` D-Bus 服务已解锁。Please install, start, and unlock GNOME Keyring or KWallet so the D-Bus Secret Service is available. 不会改用明文保存。".into();
    }
    let macos_code = if !is_linux && !is_windows {
        safe_macos_osstatus(&error)
    } else {
        None
    };
    let reason = if macos_code == Some(-25308) {
        "访问未获授权（无窗口后台进程无法弹出 macOS 钥匙串授权框，常见于临时签名换包后 CDHash 变更）"
    } else if macos_code == Some(-25293) {
        "钥匙串认证或访问被拒绝"
    } else if macos_code == Some(-128) {
        "用户取消了钥匙串授权"
    } else {
        match error {
            keyring::Error::NoStorageAccess(_) => "存储被锁定或访问未获授权",
            keyring::Error::NoEntry => "凭据不存在",
            keyring::Error::BadEncoding(_) => "凭据编码无效，请重新保存",
            keyring::Error::TooLong(_, _) => "凭据超过系统长度限制",
            keyring::Error::Invalid(_, _) => "凭据参数无效",
            keyring::Error::Ambiguous(_) => "存在重复凭据，请在系统凭据管理工具中检查",
            _ => "系统凭据服务不可用",
        }
    };
    let backend_name = if is_linux {
        "Linux Secret Service"
    } else if is_windows {
        "Windows 凭据管理器"
    } else {
        "macOS 钥匙串"
    };
    let code_suffix = match macos_code {
        Some(-25308) => "（OSStatus -25308 / errSecInteractionNotAllowed）".to_string(),
        Some(-25293) => "（OSStatus -25293 / errSecAuthFailed）".to_string(),
        Some(-128) => "（OSStatus -128 / errSecUserCanceled）".to_string(),
        Some(c) => format!("（OSStatus {c}）"),
        None => String::new(),
    };
    // Never include backend payloads: some providers return credential attributes/bytes.
    let hint = if is_linux {
        "请在桌面登录会话中启用并解锁 Secret Service（如 GNOME Keyring / KWallet）。".to_string()
    } else if is_windows {
        "请使用保存凭据时的 Windows 用户，并检查凭据管理器或系统策略。".to_string()
    } else {
        macos_keychain_remediation_hint()
    };
    format!("{backend_name}：{reason}{code_suffix}。{hint} 不会改用明文保存。")
}

/// Opt-in diagnostic: tests raw OS Keychain write/read/delete using a uniquely named synthetic item,
/// never touching user credentials or the encrypted credential vault.
pub fn check() -> Result<String, String> {
    let _guard = ACCESS.lock().map_err(|_| "凭据存储锁不可用，请重启应用")?;
    let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| "系统时间无效")?.as_nanos();
    let key = format!("diagnostic.{}.{nonce}", std::process::id());
    let value = "Conch credential storage probe（非账号密码）";
    let e = entry(&key)?;
    e.set_password(value).map_err(explain)?;
    let result = match e.get_password() {
        Ok(saved) if saved == value => Ok(()),
        Ok(_) => Err("凭据写入后读取不一致".into()),
        Err(err) => Err(explain(err)),
    };
    match e.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => {}
        Err(err) => return Err(format!("自检临时项清理失败：{}", explain(err))),
    }
    result?;
    match e.get_password() {
        Err(keyring::Error::NoEntry) => {}
        Ok(_) => return Err("自检临时项删除验证失败".into()),
        Err(err) => return Err(explain(err)),
    }
    Ok(format!("{}：写入、读取、删除验证通过；未读取或修改已有账号密码。", backend()))
}
