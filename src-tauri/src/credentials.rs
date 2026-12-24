//! Coordinate SQLite metadata and the OS credential store. No plaintext fallback.
use crate::{
    secrets,
    store::{Host, HostInput, Store},
};
use serde::Deserialize;
use std::sync::Mutex;

// SQLite and the OS vault cannot share an atomic transaction. Roll back metadata on
// vault failures and compensate the vault if SQLite commit fails; never report success.
pub(crate) fn save<T>(
    store: &Store,
    update: impl FnOnce() -> Result<(T, Vec<(String, Option<String>)>), String>,
) -> Result<T, String> {
    let tx = store.conn.unchecked_transaction().map_err(|e| e.to_string())?;
    let (result, changes) = update()?;
    let previous = write_secrets(&changes)?;
    if let Err(e) = tx.commit() {
        if restore_secrets(&previous).is_err() {
            return Err(format!("配置提交失败：{e}；凭据回滚也失败，请重新保存该连接的凭据。"));
        }
        return Err(format!("配置提交失败，未保存：{e}"));
    }
    Ok(result)
}

fn write_secret(key: &str, value: &Option<String>) -> Result<(), String> {
    match value {
        Some(value) => secrets::set(key, value),
        None => secrets::delete(key),
    }
}

fn restore_secrets(previous: &[(String, Option<String>)]) -> Result<(), String> {
    let mut failed = false;
    for (key, value) in previous.iter().rev() {
        failed |= write_secret(key, value).is_err();
    }
    if failed { Err("凭据回滚失败，请重新保存连接凭据".into()) } else { Ok(()) }
}

/// Save all credentials together; a failed proxy write must not leave an updated SSH password.
fn write_secrets(changes: &[(String, Option<String>)]) -> Result<Vec<(String, Option<String>)>, String> {
    let previous: Vec<_> = changes.iter().map(|(key, _)| {
        Ok::<_, String>((key.clone(), secrets::get(key)?))
    }).collect::<Result<_, _>>()?;
    for (index, (key, value)) in changes.iter().enumerate() {
        if let Err(error) = write_secret(key, value) {
            restore_secrets(&previous[..index]).map_err(|rollback| format!("{error}；{rollback}"))?;
            return Err(error);
        }
    }
    Ok(previous)
}

struct PreparedHostSave {
    input: HostInput,
    credentials: Vec<(&'static str, Option<String>)>,
}

// Bind a saved proxy password to its endpoint/account. Imports and metadata-only
// vault merges must never cause an old password to be sent to a different proxy.
#[derive(serde::Serialize, serde::Deserialize)]
struct SavedProxyPassword {
    proxy_type: String,
    host: String,
    port: u16,
    username: String,
    password: String,
}

pub(crate) fn encode_proxy_password(host: &Host, password: String) -> Result<String, String> {
    serde_json::to_string(&SavedProxyPassword {
        proxy_type: host.proxy_type.clone(), host: host.proxy_host.clone(), port: host.proxy_port,
        username: host.proxy_username.clone(), password,
    }).map_err(|e| e.to_string())
}

pub(crate) fn decode_proxy_password(host: &Host, stored: Option<String>) -> Option<String> {
    let saved: SavedProxyPassword = serde_json::from_str(&stored?).ok()?;
    (saved.proxy_type == host.proxy_type && saved.host == host.proxy_host
        && saved.port == host.proxy_port && saved.username == host.proxy_username)
        .then_some(saved.password)
}

fn host_secret_changes(host: &Host, credentials: Vec<(&str, Option<String>)>) -> Result<Vec<(String, Option<String>)>, String> {
    credentials.into_iter().map(|(suffix, value)| {
        let value = if suffix == "proxy_password" {
            value.map(|password| encode_proxy_password(host, password)).transpose()?
        } else { value };
        Ok((format!("host.{}.{suffix}", host.id), value))
    }).collect()
}

fn prepare_host_input(mut input: HostInput) -> Result<PreparedHostSave, String> {
    crate::preferences::validate_host(&input)?;
    input.proxy_type = crate::store::normalize_proxy_type(&input.proxy_type)?.to_string();
    let has_reusable_cred = !input.credential_id.trim().is_empty();
    if input.auth_type == "key"
        && !has_reusable_cred
        && input.key_path.as_deref().is_none_or(|p| p.trim().is_empty())
    {
        return Err("请选择私钥文件".into());
    }
    // Ignore fields from inactive authentication modes, even for hand-crafted IPC.
    let credential = match input.auth_type.as_str() {
        "password" => input.password.take().map(|v| ("password", v)),
        "key" => input.passphrase.take().map(|v| ("passphrase", v)),
        "agent" | "keyboard-interactive" => None,
        _ => return Err("未知认证方式".into()),
    }
    .filter(|(_, v)| !v.is_empty());
    input.password = None;
    input.passphrase = None;
    let mut credentials: Vec<_> = credential.into_iter().map(|(key, value)| (key, Some(value))).collect();
    if matches!(input.proxy_type.as_str(), "http" | "socks5") && !input.proxy_username.is_empty() {
        if let Some(password) = input.proxy_password.take().filter(|v| !v.is_empty()) {
            credentials.push(("proxy_password", Some(password)));
        }
    } else {
        input.proxy_username.clear();
    }
    input.proxy_password = None;
    Ok(PreparedHostSave { input, credentials })
}

fn prepare_proxy_change(prepared: &mut PreparedHostSave, previous: Option<&Host>) -> Result<(), String> {
    let input = &prepared.input;
    if input.proxy_username.is_empty() {
        if previous.is_some_and(|host| !host.proxy_username.is_empty()) {
            prepared.credentials.push(("proxy_password", None));
        }
    } else if !prepared.credentials.iter().any(|(key, _)| *key == "proxy_password")
        && !previous.is_some_and(|host| host.proxy_type == input.proxy_type
            && host.proxy_host == input.proxy_host.trim() && host.proxy_port == input.proxy_port
            && host.proxy_username == input.proxy_username)
    {
        return Err("SSH_PROXY_AUTH_REQUIRED".into());
    }
    Ok(())
}

pub fn save_host(store: &Store, input: HostInput) -> Result<Host, String> {
    let mut prepared = prepare_host_input(input)?;
    save(store, || {
        let cid = prepared.input.credential_id.trim();
        if !cid.is_empty() && store.credential_get(cid)?.is_none() {
            return Err("关联的凭据库条目不存在".into());
        }
        let previous = prepared.input.id.map(|id| store.host_by_id(id)).transpose()?;
        prepare_proxy_change(&mut prepared, previous.as_ref())?;
        let PreparedHostSave { input, credentials } = prepared;
        let host = store.host_save(input)?;
        let changes = host_secret_changes(&host, credentials)?;
        Ok((host, changes))
    })
}

/// Lock-decoupled async host save: never holds `Mutex<Store>` while calling OS Keychain,
/// and compensates SQLite cleanly if Keychain storage fails.
pub async fn save_host_async(state: &Mutex<Store>, input: HostInput) -> Result<Host, String> {
    let mut prepared = prepare_host_input(input)?;
    let existing_id = prepared.input.id;
    let (saved, previous_host) = {
        let store = state.lock().map_err(|e| e.to_string())?;
        let cid = prepared.input.credential_id.trim();
        if !cid.is_empty() && store.credential_get(cid)?.is_none() {
            return Err("关联的凭据库条目不存在".into());
        }
        let previous = match existing_id {
            Some(id) => Some(store.host_by_id(id)?),
            None => None,
        };
        prepare_proxy_change(&mut prepared, previous.as_ref())?;
        let host = store.host_save(prepared.input)?;
        (host, previous)
    };
    if !prepared.credentials.is_empty() {
        let changes = host_secret_changes(&saved, prepared.credentials)?;
        let write_res = tokio::task::spawn_blocking(move || write_secrets(&changes))
            .await
            .map_err(|e| e.to_string()).and_then(|result| result);
        if let Err(err) = write_res {
            // Do not overwrite a newer save while compensating a failed vault write.
            let restore = (|| -> Result<(), String> {
                let store = state.lock().map_err(|e| e.to_string())?;
                let current = store.host_by_id(saved.id)?;
                if serde_json::to_value(&current).map_err(|e| e.to_string())?
                    != serde_json::to_value(&saved).map_err(|e| e.to_string())? {
                    return Err("SSH_CREDENTIAL_SAVE_CONFLICT".into());
                }
                if let Some(previous) = previous_host {
                    let input: HostInput = serde_json::from_value(
                        serde_json::to_value(previous).map_err(|e| e.to_string())?
                    ).map_err(|e| e.to_string())?;
                    store.host_save(input)?;
                } else {
                    store.conn.execute("DELETE FROM hosts WHERE id=?1", [saved.id]).map_err(|e| e.to_string())?;
                }
                Ok(())
            })();
            if let Err(restore) = restore {
                return Err(format!("SSH_CREDENTIAL_ROLLBACK_FAILED: {err}; {restore}"));
            }
            return Err(err);
        }
    }
    Ok(saved)
}

pub fn delete_host(store: &Store, id: i64) -> Result<(), String> {
    store.host_by_id(id)?;
    store.host_can_delete(id)?;
    // Keep a discoverable row when the vault is locked, so deletion can be retried.
    for suffix in ["password", "passphrase", "proxy_password"] {
        secrets::delete(&format!("host.{id}.{suffix}"))
            .map_err(|e| format!("删除未完成，主机记录保留，请重试；部分凭据可能已清理。{e}"))?;
    }
    store.host_delete(id)
}

/// Lock-decoupled async host delete: validates under a brief `Store` lock, deletes
/// credentials via `spawn_blocking` outside the lock, then removes DB rows.
pub async fn delete_host_async(state: &Mutex<Store>, id: i64) -> Result<(), String> {
    {
        let store = state.lock().map_err(|e| e.to_string())?;
        store.host_by_id(id)?;
        store.host_can_delete(id)?;
    }
    tokio::task::spawn_blocking(move || {
        for suffix in ["password", "passphrase", "proxy_password"] {
            secrets::delete(&format!("host.{id}.{suffix}")).map_err(|e| {
                format!("删除未完成，主机记录保留，请重试；部分凭据可能已清理。{e}")
            })?;
        }
        Ok::<(), String>(())
    })
    .await
    .map_err(|e| e.to_string())??;
    let store = state.lock().map_err(|e| e.to_string())?;
    store.host_delete(id)
}

fn default_protocol() -> String {
    "openai".into()
}
fn default_prompt_caching() -> bool {
    true
}

#[derive(Deserialize)]
pub struct ProviderInput {
    pub name: String,
    pub base_url: String,
    pub model: String,
    pub api_key: Option<String>,
    #[serde(default = "default_protocol")]
    pub protocol: String,
    #[serde(default, alias = "apiVersion")]
    pub api_version: String,
    #[serde(default, alias = "proxyUrl")]
    pub proxy_url: String,
    #[serde(default = "default_prompt_caching", alias = "promptCaching")]
    pub prompt_caching: bool,
}

struct PreparedProviderSave {
    name: String,
    base_url: String,
    model: String,
    protocol: String,
    api_version: String,
    proxy_url: String,
    prompt_caching: bool,
    value: String,
    secret: Option<(String, String)>,
}

fn validate_provider_input(input: ProviderInput) -> Result<PreparedProviderSave, String> {
    let name = input.name.trim().to_owned();
    let model = input.model.trim().to_owned();
    let base_url = input.base_url.trim().to_owned();
    if name.is_empty()
        || name.len() > 128
        || name.chars().any(char::is_control)
        || model.is_empty()
        || model.len() > 256
    {
        return Err("Provider 名称或模型无效".into());
    }
    let url = reqwest::Url::parse(&base_url).map_err(|_| "Base URL 无效")?;
    if !["http", "https"].contains(&url.scheme())
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err("Base URL 必须是 HTTP(S) 地址，不能包含账号、密码、查询参数或片段".into());
    }
    let protocol = crate::llm_protocols::normalize_protocol(&input.protocol)?.to_string();
    let api_version = input.api_version.trim().to_owned();
    if api_version.len() > 64 || api_version.chars().any(|c| c.is_control() || matches!(c, ' ' | '&' | '?' | '#')) {
        return Err("API Version 格式无效".into());
    }
    let proxy_url = crate::llm_protocols::validate_proxy_url(&input.proxy_url)?.unwrap_or_default();
    let prompt_caching = input.prompt_caching;
    let value = serde_json::json!({
        "name": name,
        "base_url": base_url,
        "model": model,
        "protocol": protocol,
        "api_version": api_version,
        "proxy_url": proxy_url,
        "prompt_caching": prompt_caching,
    })
    .to_string();
    let secret = input
        .api_key
        .filter(|v| !v.trim().is_empty())
        .map(|v| (format!("llm.{name}.key"), v.trim().to_owned()));
    Ok(PreparedProviderSave {
        name,
        base_url,
        model,
        protocol,
        api_version,
        proxy_url,
        prompt_caching,
        value,
        secret,
    })
}

fn upsert_provider_row(store: &Store, p: &crate::preferences::Profile) -> Result<(), String> {
    store
        .conn
        .execute(
            "INSERT INTO providers(name,base_url,model,protocol,api_version,proxy_url,prompt_caching)
             VALUES(?1,?2,?3,?4,?5,?6,?7)
             ON CONFLICT(name) DO UPDATE SET
               base_url=excluded.base_url,
               model=excluded.model,
               protocol=excluded.protocol,
               api_version=excluded.api_version,
               proxy_url=excluded.proxy_url,
               prompt_caching=excluded.prompt_caching",
            rusqlite::params![
                p.name,
                p.base_url,
                p.model,
                p.protocol,
                p.api_version,
                p.proxy_url,
                i64::from(p.prompt_caching),
            ],
        )
        .map_err(|e| e.to_string())?;
    Ok(())
}

pub fn save_provider(store: &Store, input: ProviderInput) -> Result<(), String> {
    let PreparedProviderSave {
        name,
        base_url,
        model,
        protocol,
        api_version,
        proxy_url,
        prompt_caching,
        value,
        secret,
    } = validate_provider_input(input)?;
    save(store, || {
        let mut profiles = crate::preferences::profiles(store)?;
        profiles.retain(|p| p.name != name);
        let profile = crate::preferences::Profile {
            name: name.clone(),
            base_url: base_url.clone(),
            model: model.clone(),
            protocol: protocol.clone(),
            api_version: api_version.clone(),
            proxy_url: proxy_url.clone(),
            prompt_caching,
        };
        profiles.push(profile.clone());
        if profiles.len() > 50 {
            return Err("最多 50 个模型配置".into());
        }
        upsert_provider_row(store, &profile)?;
        store.setting_set(
            "provider.profiles",
            &serde_json::to_string(&profiles).map_err(|e| e.to_string())?,
        )?;
        store.setting_set("provider.default", &value)?;
        Ok(((), secret.into_iter().map(|(key, value)| (key, Some(value))).collect()))
    })
}

/// Lock-decoupled async provider save: validates and writes OS Keychain outside `Mutex<Store>`
/// with compensating Keychain rollback if SQLite commit fails.
pub async fn save_provider_async(state: &Mutex<Store>, input: ProviderInput) -> Result<(), String> {
    let PreparedProviderSave {
        name,
        base_url,
        model,
        protocol,
        api_version,
        proxy_url,
        prompt_caching,
        value,
        secret,
    } = validate_provider_input(input)?;
    {
        let store = state.lock().map_err(|e| e.to_string())?;
        let mut profiles = crate::preferences::profiles(&store)?;
        profiles.retain(|p| p.name != name);
        if profiles.len() >= 50 {
            return Err("最多 50 个模型配置".into());
        }
    }
    let previous_secret = if let Some((ref key, ref val)) = secret {
        let key_owned = key.clone();
        let val_owned = val.clone();
        tokio::task::spawn_blocking(move || {
            let prev = secrets::get(&key_owned)?;
            secrets::set(&key_owned, &val_owned)?;
            Ok::<Option<String>, String>(prev)
        })
        .await
        .map_err(|e| e.to_string())??
    } else {
        None
    };

    let commit_res = {
        let store = state.lock().map_err(|e| e.to_string())?;
        (|| -> Result<(), String> {
            let tx = store.conn.unchecked_transaction().map_err(|e| e.to_string())?;
            let mut profiles = crate::preferences::profiles(&store)?;
            profiles.retain(|p| p.name != name);
            let profile = crate::preferences::Profile {
                name: name.clone(),
                base_url: base_url.clone(),
                model: model.clone(),
                protocol: protocol.clone(),
                api_version: api_version.clone(),
                proxy_url: proxy_url.clone(),
                prompt_caching,
            };
            profiles.push(profile.clone());
            if profiles.len() > 50 {
                return Err("最多 50 个模型配置".into());
            }
            upsert_provider_row(&store, &profile)?;
            store.setting_set(
                "provider.profiles",
                &serde_json::to_string(&profiles).map_err(|e| e.to_string())?,
            )?;
            store.setting_set("provider.default", &value)?;
            tx.commit().map_err(|e| e.to_string())
        })()
    };

    if let Err(e) = commit_res {
        if let Some((key, _)) = secret {
            let rollback = tokio::task::spawn_blocking(move || match previous_secret {
                Some(v) => secrets::set(&key, &v),
                None => secrets::delete(&key),
            })
            .await
            .map_err(|err| err.to_string())
            .and_then(|r| r);
            if rollback.is_err() {
                return Err(format!(
                    "配置提交失败：{e}；凭据回滚也失败，请重新保存该连接的凭据。"
                ));
            }
        }
        return Err(format!("配置提交失败，未保存：{e}"));
    }
    Ok(())
}

/// Lock-decoupled helper to write a single setting alongside an OS Keychain secret.
pub(crate) async fn save_setting_with_secret_async(
    state: &Mutex<Store>,
    setting_key: String,
    setting_value: String,
    secret_key: String,
    secret_value: String,
) -> Result<(), String> {
    let sk = secret_key.clone();
    let sv = secret_value;
    let previous = tokio::task::spawn_blocking(move || {
        let prev = secrets::get(&sk)?;
        secrets::set(&sk, &sv)?;
        Ok::<Option<String>, String>(prev)
    })
    .await
    .map_err(|e| e.to_string())??;

    let db_res = {
        let store = state.lock().map_err(|e| e.to_string())?;
        store.setting_set(&setting_key, &setting_value)
    };
    if let Err(e) = db_res {
        let rollback = tokio::task::spawn_blocking(move || match previous {
            Some(v) => secrets::set(&secret_key, &v),
            None => secrets::delete(&secret_key),
        })
        .await
        .map_err(|err| err.to_string())
        .and_then(|r| r);
        if rollback.is_err() {
            return Err(format!("配置提交失败：{e}；凭据回滚也失败，请重新保存凭据。"));
        }
        return Err(format!("配置提交失败，未保存：{e}"));
    }
    Ok(())
}
