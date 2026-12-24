//! Host CRUD, SSH config import, connectivity test, and OS credential commands.

use super::{with_store, with_store_read, StoreState};
use crate::ssh::{self, AuthCred, KeyPolicy};
use crate::store::{Host, HostInput, Store};
use serde::Serialize;
use std::sync::{Arc, Mutex};

#[tauri::command(async)]
pub fn host_list(app: tauri::AppHandle, state: StoreState<'_>) -> Result<Vec<Host>, String> {
    with_store_read(&app, state, Store::host_list)
}

#[tauri::command]
pub async fn host_save(state: StoreState<'_>, input: HostInput) -> Result<Host, String> {
    crate::credentials::save_host_async(&state, input).await
}

#[tauri::command]
pub async fn host_delete(state: StoreState<'_>, id: i64) -> Result<(), String> {
    crate::credentials::delete_host_async(&state, id).await
}

#[tauri::command]
pub async fn provider_save(state: StoreState<'_>, input: crate::credentials::ProviderInput) -> Result<(), String> {
    crate::credentials::save_provider_async(&state, input).await
}

#[tauri::command]
pub async fn provider_models(
    input: crate::llm_protocols::ProviderModelsInput,
) -> Result<Vec<crate::llm_protocols::ProviderModelOption>, String> {
    crate::llm_protocols::fetch_provider_models(input).await
}

#[tauri::command]
pub async fn credential_check() -> Result<String, String> {
    tokio::task::spawn_blocking(crate::secrets::check)
        .await
        .map_err(|e| e.to_string())?
}

/// HOME 目录：macOS/Linux 用 HOME；Windows 回退 USERPROFILE；都没有退到当前目录。
fn dirs_home() -> std::path::PathBuf {
    std::env::var("HOME")
        .or_else(|_| std::env::var("USERPROFILE"))
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|_| std::path::PathBuf::from("."))
}

#[tauri::command]
pub async fn host_pick_key(window: tauri::WebviewWindow, current_path: Option<String>) -> Result<Option<String>, String> {
    let current = current_path.map(|p| std::path::PathBuf::from(ssh::expand_tilde(&p)));
    let directory = current.as_deref().and_then(|p| p.parent()).filter(|p| p.is_dir())
        .map(|p| p.to_path_buf()).unwrap_or_else(|| {
            let home = dirs_home();
            let ssh = home.join(".ssh");
            if ssh.is_dir() { ssh } else { home }
        });
    // Private keys often have no extension; do not restrict the native picker to PEM files.
    let Some(file) = rfd::AsyncFileDialog::new()
        .set_parent(&window)
        .set_title("选择 SSH 私钥文件")
        .set_directory(directory)
        .pick_file().await else { return Ok(None); };
    let path = file.path();
    if !tokio::fs::metadata(path).await.map_err(|e| format!("无法访问私钥文件：{e}"))?.is_file() {
        return Err("请选择私钥文件，不能选择文件夹".into());
    }
    // Return only the path; private key contents stay in the SSH backend.
    Ok(Some(path.to_str().ok_or("私钥文件路径不是有效 UTF-8")?.to_owned()))
}

/// ~/.ssh/config 两段式导入：dry_run=true 只解析返回预览；false 落库（group_name="导入"）。
/// 同步 fn + `#[tauri::command(async)]`：单次小文件读取，无需 async（同 host_save 先例）。
#[tauri::command(async)]
pub fn import_ssh_config(
    state: StoreState<'_>,
    dry_run: Option<bool>,
    expected_digest: Option<String>,
) -> Result<serde_json::Value, String> {
    use sha2::{Digest, Sha256};
    let path = dirs_home().join(".ssh").join("config");
    let text =
        std::fs::read_to_string(&path).map_err(|e| format!("读取 {} 失败：{e}", path.display()))?;
    let digest: String = Sha256::digest(text.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let (entries, warnings) = crate::sshconfig::parse_file_with_warnings(&path)?;
    let dry = dry_run.unwrap_or(true);
    if !dry {
        if let Some(expected) = expected_digest.as_deref() {
            if !expected.is_empty() && expected != digest {
                return Err("~/.ssh/config 自预览后已发生变化，请重新预览后再导入".into());
            }
        }
    }
    let mut saved = 0;
    if !dry {
        // 单次锁内循环落库（State 不可 Copy，不能每轮传入 with_store）
        with_store(state, |s| {
            let tx = s.conn.unchecked_transaction().map_err(|e| e.to_string())?;
            let mut pending: Vec<_> = entries.iter().collect();
            let mut imported = std::collections::HashMap::new();
            while !pending.is_empty() {
                let before = pending.len();
                let mut rest = Vec::new();
                for e in pending {
                    let mut jump = None;
                    let mut jump_ids_str = String::new();
                    if e.proxy_jumps.len() > 1 {
                        let mut resolved = Vec::with_capacity(e.proxy_jumps.len());
                        let mut ready = true;
                        for alias in &e.proxy_jumps {
                            if let Some(id) = imported.get(alias) {
                                resolved.push(*id);
                            } else {
                                ready = false;
                                break;
                            }
                        }
                        if !ready {
                            rest.push(e);
                            continue;
                        }
                        jump_ids_str = crate::store::format_jump_host_ids(&resolved);
                    } else if let Some(alias) = &e.proxy_jump {
                        match imported.get(alias) {
                            Some(id) => jump = Some(*id),
                            None => {
                                rest.push(e);
                                continue;
                            }
                        }
                    }
                    let (proxy_type, proxy_command) = match &e.proxy_command {
                        Some(cmd) => ("command".to_string(), cmd.clone()),
                        None => (String::new(), String::new()),
                    };
                    let h = s.host_save(crate::store::HostInput {
                        id: None, alias: e.alias.clone(), host: e.host.clone(), port: e.port,
                        username: e.username.clone().unwrap_or_else(|| std::env::var("USER").or_else(|_|std::env::var("USERNAME")).unwrap_or_else(|_|"root".into())),
                        auth_type: if e.identity_file.is_some() { "key".into() } else { "agent".into() },
                        group_name: "导入".into(), key_path: e.identity_file.clone(), password: None, passphrase: None, jump_host_id: jump,
                        keepalive_enabled: e.keepalive_interval != Some(0), keepalive_interval_secs: e.keepalive_interval.filter(|v| *v>0).unwrap_or(30),
                        keepalive_max:e.keepalive_max.filter(|v| *v>0).unwrap_or(3), connect_timeout_secs:e.connect_timeout.filter(|v| *v>0).unwrap_or(15), auth_timeout_secs:30,
                        env: None, forward_agent: e.forward_agent.unwrap_or(false), proxy_type, proxy_host: String::new(), proxy_port: 0, proxy_command, proxy_username: String::new(), proxy_password: None, auto_record: false, legacy_crypto: false, mosh_mode: "off".into(), bastion_single_pty: false,
                        certificate_path: e.certificate_file.clone(),
                        forward_x11: e.forward_x11.clone().unwrap_or_else(|| "off".into()),
                        file_transfer_mode: "auto".into(),
                        jump_host_ids: jump_ids_str,
                        ..Default::default()
                    })?;
                    imported.insert(e.alias.clone(), h.id); saved += 1;
                }
                if rest.len() == before { return Err("跳板配置有循环，本次导入已撤销".into()); }
                pending = rest;
            }
            tx.commit().map_err(|e|e.to_string())?;
            Ok(())
        })?;
    }
    Ok(serde_json::json!({ "entries": entries, "saved": saved, "warnings": warnings, "digest": digest }))
}

/// 按已快照的 Host 记录装配 SSH 认证凭据（不持有 `Mutex<Store>`，可在 `spawn_blocking` 中调用）。
#[allow(dead_code)]
pub fn cred_for_host(host: &Host) -> Result<AuthCred, String> {
    cred_for_host_with_record(host, None)
}

/// Resolve SSH credentials for a host, preferring a linked reusable `CredentialRecord` when present.
pub fn cred_for_host_with_record(
    host: &Host,
    reusable: Option<&crate::store::CredentialRecord>,
) -> Result<AuthCred, String> {
    if let Some(rec) = reusable {
        return match rec.credential_type.as_str() {
            "password" => {
                let pw = crate::secrets::get(&crate::store::credential_password_key(&rec.id))?
                    .ok_or("关联凭据未保存密码，请在凭据库中补填")?;
                Ok(AuthCred::Password(pw))
            }
            "key" => {
                let path = rec.key_path.trim().to_string();
                if path.is_empty() {
                    return Err("关联凭据未配置私钥路径".into());
                }
                let passphrase =
                    crate::secrets::get(&crate::store::credential_passphrase_key(&rec.id))?;
                let cert_path = if rec.certificate_path.trim().is_empty() {
                    host.certificate_path.clone()
                } else {
                    Some(rec.certificate_path.trim().to_string())
                };
                Ok(AuthCred::Key {
                    path,
                    passphrase,
                    cert_path,
                })
            }
            other => Err(format!("未知凭据类型：{other}")),
        };
    }
    let id = host.id;
    match host.auth_type.as_str() {
        "password" => {
            let pw = crate::secrets::get(&format!("host.{id}.password"))?
                .ok_or("未保存密码，请编辑连接补填")?;
            Ok(AuthCred::Password(pw))
        }
        "key" => {
            let path = host.key_path.clone().unwrap_or_default();
            if path.is_empty() {
                return Err("未配置密钥路径".into());
            }
            let passphrase = crate::secrets::get(&format!("host.{id}.passphrase"))?;
            Ok(AuthCred::Key {
                path,
                passphrase,
                cert_path: host.certificate_path.clone(),
            })
        }
        "agent" => Ok(AuthCred::Agent),
        "keyboard-interactive" => Ok(AuthCred::KeyboardInteractive),
        other => Err(format!("未知认证方式：{other}")),
    }
}

/// M4-1：Host → SSH 连接选项装配（host_test 与 open_ssh 复用，同 cred_for_host 模式）。
/// 禁用 keepalive → interval=None（russh 侧不发探测）；各值下限 1s，防旧库/手改出 0。
pub fn connect_opts(h: &Host) -> ssh::ConnectOpts {
    let proxy = match h.proxy_type.trim().to_ascii_lowercase().as_str() {
        "http" if !h.proxy_host.trim().is_empty() && h.proxy_port > 0 => {
            Some(crate::ssh_proxy::ProxyConfig::Http { host: h.proxy_host.trim().to_string(), port: h.proxy_port, credentials: None })
        }
        "socks5" if !h.proxy_host.trim().is_empty() && h.proxy_port > 0 => {
            Some(crate::ssh_proxy::ProxyConfig::Socks5 { host: h.proxy_host.trim().to_string(), port: h.proxy_port, credentials: None })
        }
        "command" if !h.proxy_command.trim().is_empty() => {
            Some(crate::ssh_proxy::ProxyConfig::Command { template: h.proxy_command.trim().to_string() })
        }
        _ => None,
    };
    ssh::ConnectOpts {
        keepalive_interval: if h.keepalive_enabled {
            Some(std::time::Duration::from_secs(h.keepalive_interval_secs.max(1) as u64))
        } else { None },
        keepalive_max: h.keepalive_max.max(1) as usize,
        connect_timeout: std::time::Duration::from_secs(h.connect_timeout_secs.max(1) as u64),
        auth_timeout: std::time::Duration::from_secs(h.auth_timeout_secs.max(1) as u64),
        forward_agent: h.forward_agent,
        forward_x11: crate::x11::X11ForwardMode::from_str_lossy(&h.forward_x11),
        proxy,
        legacy_crypto: h.legacy_crypto,
        fido_notifier: None,
        auth_responder: None,
    }
}

#[derive(Serialize)]
pub struct TestResult {
    pub ok: bool,
    pub message: String,
}

/// Attach proxy credentials separately from serializable host metadata.
pub(crate) fn connect_opts_with_proxy_password(h: &Host, password: Option<String>) -> Result<ssh::ConnectOpts, String> {
    let mut opts = connect_opts(h);
    let socks5 = matches!(opts.proxy, Some(crate::ssh_proxy::ProxyConfig::Socks5 { .. }));
    if !h.proxy_username.is_empty() {
        match opts.proxy.as_mut() {
            Some(crate::ssh_proxy::ProxyConfig::Http { credentials, .. })
            | Some(crate::ssh_proxy::ProxyConfig::Socks5 { credentials, .. }) => {
                let value = crate::ssh_proxy::ProxyCredentials {
                    username: h.proxy_username.clone(),
                    password: password.filter(|v| !v.is_empty()).ok_or("SSH_PROXY_AUTH_REQUIRED")?,
                };
                value.validate(socks5)?;
                *credentials = Some(value);
            }
            _ => {}
        }
    }
    Ok(opts)
}

/// Call off the async worker and outside Store locks: OS vault access may block.
pub(crate) fn authenticated_connect_opts(h: &Host) -> Result<ssh::ConnectOpts, String> {
    let password = if !h.proxy_username.is_empty() && matches!(h.proxy_type.as_str(), "http" | "socks5") {
        crate::credentials::decode_proxy_password(h, crate::secrets::get(&format!("host.{}.proxy_password", h.id))?)
    } else { None };
    connect_opts_with_proxy_password(h, password)
}

/// 连接探测：TOFU 语义 —— 无已知指纹且握手捕获到新指纹时，
/// 返回 `HOSTKEY_UNKNOWN:<fp>` 交由前端确认（确认后的保存由 open_ssh 在 Task 5 接入）。
///
/// 注：这里必须是 `async fn` 直接 `.await`（而非计划书草稿的同步 fn +
/// `tauri::async_runtime::block_on`）——`#[tauri::command(async)]` 的同步命令体
/// 在 tokio 任务内被轮询执行，其中再调 `block_on` 会触发
/// "Cannot start a runtime from within a runtime" panic（已实验验证）。
#[derive(Clone)]
pub(crate) struct HostTestHop {
    pub(crate) host: Host,
    pub(crate) known: Option<String>,
    pub(crate) cred: AuthCred,
    pub(crate) opts: ssh::ConnectOpts,
}

pub(crate) fn resolve_host_test_chain_snapshots(
    guard: &Store,
    id: i64,
) -> Result<Vec<(Host, Option<String>)>, String> {
    const MAX_HOPS: usize = 8;
    let target = guard.host_by_id(id)?;
    let explicit_jumps = crate::store::parse_jump_host_ids(&target.jump_host_ids);
    let raw_hosts = if !explicit_jumps.is_empty() {
        if explicit_jumps.len() >= MAX_HOPS {
            return Err("跳板链超过最大 8 层限制".into());
        }
        let mut hops = Vec::with_capacity(explicit_jumps.len() + 1);
        for jid in explicit_jumps {
            if jid == id {
                return Err("跳板主机配置存在循环引用，请检查跳板链".into());
            }
            hops.push(guard.host_by_id(jid)?);
        }
        hops.push(target);
        hops
    } else {
        let mut visited = std::collections::HashSet::new();
        let mut chain = Vec::new();
        let mut current = target;
        loop {
            if !visited.insert(current.id) {
                return Err("跳板主机配置存在循环引用，请检查跳板链".into());
            }
            if chain.len() >= MAX_HOPS {
                return Err("跳板链超过最大 8 层限制".into());
            }
            let next_jump = current.jump_host_id;
            chain.push(current);
            match next_jump {
                Some(jump_id) => current = guard.host_by_id(jump_id)?,
                None => break,
            }
        }
        chain.reverse();
        chain
    };
    let mut prev_ssh_scope: Option<String> = None;
    let mut snapshots = Vec::with_capacity(raw_hosts.len());
    for host in raw_hosts {
        let trust_scope = match &prev_ssh_scope {
            Some(j) => format!("via:{j}/{}:{}", host.host, host.port),
            None => host.host.clone(),
        };
        let known = guard.known_host_get(&trust_scope, host.port)?;
        prev_ssh_scope = Some(format!("{}@{}", host.id, trust_scope));
        snapshots.push((host, known));
    }
    Ok(snapshots)
}

pub(crate) fn load_host_credential_record(
    guard: &Store,
    host: &Host,
) -> Result<Option<crate::store::CredentialRecord>, String> {
    let cid = host.credential_id.trim();
    if cid.is_empty() {
        return Ok(None);
    }
    guard
        .credential_get(cid)?
        .map(Some)
        .ok_or_else(|| "关联的凭据库条目不存在".into())
}

#[tauri::command]
pub async fn host_test(state: StoreState<'_>, id: i64) -> Result<TestResult, String> {
    // Snapshot SQLite rows + linked reusable credentials + Host CA trust store under a brief lock,
    // then fetch OS Keychain credentials off the Tokio worker.
    let (snapshots, trust_store) = {
        let guard = state.lock().map_err(|e| e.to_string())?;
        let snaps = resolve_host_test_chain_snapshots(&guard, id)?;
        let mut with_creds = Vec::with_capacity(snaps.len());
        for (host, known) in snaps {
            let reusable = load_host_credential_record(&guard, &host)?;
            with_creds.push((host, known, reusable));
        }
        let trust = Arc::new(crate::ssh_pki::HostTrustStore::load_system_and_store(&guard));
        (with_creds, trust)
    };
    let chain = tokio::task::spawn_blocking(move || {
        let mut chain = Vec::with_capacity(snapshots.len());
        for (host, known, reusable) in snapshots {
            let cred = cred_for_host_with_record(&host, reusable.as_ref())?;
            let opts = authenticated_connect_opts(&host)?;
            chain.push(HostTestHop { host, known, cred, opts });
        }
        Ok::<Vec<HostTestHop>, String>(chain)
    })
    .await
    .map_err(|e| e.to_string())??;
    run_host_test(chain, trust_store).await
}

pub(crate) async fn run_host_test(
    chain: Vec<HostTestHop>,
    trust_store: Arc<crate::ssh_pki::HostTrustStore>,
) -> Result<TestResult, String> {
    let total = chain.len();
    let mut handles: Vec<Arc<russh::client::Handle<ssh::SshHandler>>> = Vec::with_capacity(total);
    let mut final_result: Option<TestResult> = None;

    for (idx, hop) in chain.into_iter().enumerate() {
        let is_target = idx + 1 == total;
        let captured: Arc<Mutex<Option<crate::ssh_pki::CapturedHostKey>>> =
            Arc::new(Mutex::new(None));
        let policy = KeyPolicy::Check {
            host: hop.host.host.clone(),
            port: hop.host.port,
            known: hop.known.clone(),
            trust: Arc::clone(&trust_store),
            captured: captured.clone(),
        };
        let opts = hop.opts;
        let jump = handles.last().cloned();
        match ssh::connect_via(
            &hop.host.host,
            hop.host.port,
            &hop.host.username,
            &hop.cred,
            policy,
            &opts,
            jump,
        )
        .await
        {
            Ok(out) => {
                handles.push(Arc::new(out.handle));
            }
            Err(e) => {
                let cap = captured.lock().ok().and_then(|g| g.clone());
                if is_target {
                    match cap.as_ref().map(|c| &c.verdict) {
                        Some(crate::ssh_pki::HostKeyVerdict::Revoked { reason, .. }) => {
                            final_result = Some(TestResult {
                                ok: false,
                                message: format!("主机密钥已被吊销（@revoked），已拒绝连接：{reason}"),
                            });
                        }
                        Some(crate::ssh_pki::HostKeyVerdict::InvalidCert { reason, .. }) => {
                            final_result = Some(TestResult {
                                ok: false,
                                message: format!("主机证书校验失败：{reason}"),
                            });
                        }
                        Some(crate::ssh_pki::HostKeyVerdict::Unknown { fingerprint }) => {
                            final_result = Some(TestResult {
                                ok: false,
                                message: format!("HOSTKEY_UNKNOWN:{fingerprint}"),
                            });
                        }
                        _ => {
                            final_result = Some(TestResult {
                                ok: false,
                                message: e,
                            });
                        }
                    }
                } else {
                    let msg = match cap.as_ref().map(|c| &c.verdict) {
                        Some(crate::ssh_pki::HostKeyVerdict::Revoked { reason, .. }) => format!(
                            "跳板主机「{}」密钥已被吊销（@revoked）：{reason}",
                            hop.host.alias
                        ),
                        Some(crate::ssh_pki::HostKeyVerdict::InvalidCert { reason, .. }) => format!(
                            "跳板主机「{}」主机证书校验失败：{reason}",
                            hop.host.alias
                        ),
                        Some(crate::ssh_pki::HostKeyVerdict::Unknown { .. }) => format!(
                            "跳板主机「{}」指纹尚未信任，请先单独连接跳板确认指纹",
                            hop.host.alias
                        ),
                        _ => format!("跳板主机「{}」连接失败：{e}", hop.host.alias),
                    };
                    final_result = Some(TestResult {
                        ok: false,
                        message: msg,
                    });
                }
                break;
            }
        }
    }

    for h in handles.into_iter().rev() {
        let _ = h.disconnect(russh::Disconnect::ByApplication, "", "en").await;
    }

    Ok(final_result.unwrap_or_else(|| TestResult {
        ok: true,
        message: if total > 1 {
            format!("经 {} 级跳板连接与认证成功", total - 1)
        } else {
            "连接与认证成功".into()
        },
    }))
}

pub(super) fn validate_frontend_secret_key(key: &str) -> Result<(), String> {
    // Only FTP dialog credentials are managed via raw secret_* IPC; SSH/LLM/team secrets stay backend-only.
    if !key.starts_with("ftp.") {
        return Err("禁止通过通用凭据接口访问受保护密钥".into());
    }
    Ok(())
}

#[tauri::command]
pub async fn secret_set(key: String, value: String) -> Result<(), String> {
    validate_frontend_secret_key(&key)?;
    tokio::task::spawn_blocking(move || crate::secrets::set(&key, &value))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn secret_get(key: String) -> Result<Option<String>, String> {
    validate_frontend_secret_key(&key)?;
    tokio::task::spawn_blocking(move || crate::secrets::get(&key))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn secret_delete(key: String) -> Result<(), String> {
    validate_frontend_secret_key(&key)?;
    tokio::task::spawn_blocking(move || crate::secrets::delete(&key))
        .await
        .map_err(|e| e.to_string())?
}
