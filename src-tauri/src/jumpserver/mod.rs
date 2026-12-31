//! JumpServer 2.28 Web SSH. Password, HTTP session, bearer and Koko token stay
//! out of the host database, history, workspace snapshots and MCP responses.
mod api;
mod grants;
mod terminal;
mod tls;

use crate::pty::bastion_exec::generate_nonce;
use api::Api;
pub(crate) use grants::{exec_readonly, list_grants, GrantInfo};
use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;
use tauri::{AppHandle, Emitter, WebviewWindow};
use tls::network_error;
use tokio_util::sync::CancellationToken;
use url::Url;

#[derive(Clone, serde::Serialize)]
pub(crate) struct Choice {
    id: String,
    label: String,
}

struct Login {
    api: Arc<Api>,
    origin: Url,
    tls: Arc<rustls::ClientConfig>,
    assets: Vec<Choice>,
    accounts: Option<(String, Vec<Choice>)>,
}

// 登录句柄只供一次选机。关闭弹窗、成功交接或五分钟超时，均释放凭据。
static PENDING: LazyLock<Mutex<HashMap<String, CancellationToken>>> = LazyLock::new(Mutex::default);
static LOGINS: LazyLock<Mutex<HashMap<String, Login>>> = LazyLock::new(Mutex::default);
const LOGIN_LIFETIME: Duration = Duration::from_secs(300);

fn check_window(window: &WebviewWindow) -> Result<(), String> {
    if window.label() != "main" {
        return Err("JMS_SCOPE".into());
    }
    Ok(())
}
fn with_login<T>(
    handle: &str,
    run: impl FnOnce(&mut Login) -> Result<T, String>,
) -> Result<T, String> {
    let mut logins = LOGINS.lock().map_err(|_| "JMS_CLOSED")?;
    run(logins.get_mut(handle).ok_or("JMS_EXPIRED")?)
}

fn choice(items: &[Choice], id: &str) -> Result<String, String> {
    items
        .iter()
        .find(|item| item.id == id)
        .map(|item| item.label.clone())
        .ok_or_else(|| "JMS_PERMISSION".into())
}

// 预览只读取服务端公开证书，不发送账户信息，也不自动信任返回的证书。
#[tauri::command]
pub(super) async fn jumpserver_certificate(
    window: WebviewWindow,
    store: tauri::State<'_, Mutex<crate::store::Store>>,
    gateway: String,
) -> Result<String, String> {
    check_window(&window)?;
    let origin = tls::gateway(&gateway)?;
    let address = format!(
        "{}:{}",
        origin.host().ok_or("JMS_GATEWAY")?,
        origin.port_or_known_default().ok_or("JMS_GATEWAY")?
    );
    let info = tokio::time::timeout(
        Duration::from_secs(15),
        crate::host_ops::inspect_tls_endpoint(&store, &address, None, 7),
    )
    .await
    .map_err(|_| "JMS_TIMEOUT")?
    .map_err(|_| "JMS_NETWORK")?;
    Ok(info.sha256_fingerprint)
}

struct PendingLogin(String);

impl PendingLogin {
    fn start(id: String) -> Result<(Self, CancellationToken), String> {
        let mut pending = PENDING.lock().map_err(|_| "JMS_CLOSED")?;
        if id.is_empty() || id.len() > 80 || pending.len() >= 8 || pending.contains_key(&id) {
            return Err("JMS_BUSY".into());
        }
        let cancel = CancellationToken::new();
        pending.insert(id.clone(), cancel.clone());
        Ok((Self(id), cancel))
    }
}

impl Drop for PendingLogin {
    fn drop(&mut self) {
        if let Ok(mut pending) = PENDING.lock() {
            pending.remove(&self.0);
        }
    }
}

#[tauri::command]
pub(super) fn jumpserver_cancel_login(
    window: WebviewWindow,
    request_id: String,
) -> Result<(), String> {
    check_window(&window)?;
    if let Some(cancel) = PENDING.lock().map_err(|_| "JMS_CLOSED")?.get(&request_id) {
        cancel.cancel();
    }
    Ok(())
}

#[tauri::command]
pub(super) async fn jumpserver_login(
    window: WebviewWindow,
    gateway: String,
    username: String,
    password: String,
    otp: String,
    fingerprint: String,
    request_id: String,
) -> Result<String, String> {
    check_window(&window)?;
    let (request, cancel) = PendingLogin::start(request_id)?;
    let origin = tls::gateway(&gateway)?;
    let tls = tls::config(&fingerprint)?;
    let client = tls::http(&tls)?;
    let api = Api::login(
        client,
        origin.clone(),
        username.trim(),
        &password,
        otp.trim(),
        || {
            let _ = window.emit("jumpserver-approval", &request.0);
        },
        cancel.clone(),
    )
    .await?;
    if cancel.is_cancelled() {
        return Err("JMS_CLOSED".into());
    }
    remember_login(api, origin, tls)
}

fn remember_login(api: Api, origin: Url, tls: Arc<rustls::ClientConfig>) -> Result<String, String> {
    let handle = generate_nonce().map_err(|_| "JMS_CLOSED")?;
    let login = Login {
        api: Arc::new(api),
        origin,
        tls,
        assets: vec![],
        accounts: None,
    };
    {
        let mut logins = LOGINS.lock().map_err(|_| "JMS_CLOSED")?;
        if logins.len() >= 16 {
            return Err("JMS_BUSY".into());
        }
        logins.insert(handle.clone(), login);
    }
    let expiry_handle = handle.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(LOGIN_LIFETIME).await;
        if let Ok(mut logins) = LOGINS.lock() {
            logins.remove(&expiry_handle);
        }
    });
    Ok(handle)
}

#[tauri::command]
pub(super) fn jumpserver_logout(window: WebviewWindow, handle: String) -> Result<(), String> {
    check_window(&window)?;
    LOGINS.lock().map_err(|_| "JMS_CLOSED")?.remove(&handle);
    Ok(())
}

#[tauri::command]
pub(super) fn jumpserver_organizations(
    window: WebviewWindow,
    handle: String,
) -> Result<Vec<Choice>, String> {
    check_window(&window)?;
    with_login(&handle, |login| Ok(login.api.organizations()))
}

#[tauri::command]
pub(super) async fn jumpserver_assets(
    window: WebviewWindow,
    handle: String,
    search: String,
    org_id: String,
) -> Result<Vec<Choice>, String> {
    check_window(&window)?;
    let api = with_login(&handle, |login| {
        // 切换组织或重新搜索后，不允许复用上一批资产的系统用户。
        let orgs = login.api.organizations();
        let org = if org_id.is_empty() {
            orgs.first().map(|o| o.id.as_str())
        } else {
            Some(org_id.as_str())
        };
        if let Some(org) = org {
            login.api = Arc::new(login.api.with_org(org)?);
        }
        login.assets.clear();
        login.accounts = None;
        Ok(login.api.clone())
    })?;
    let assets = api.assets(search.trim()).await?;
    with_login(&handle, |login| {
        if !Arc::ptr_eq(&api, &login.api) {
            return Err("JMS_EXPIRED".into());
        }
        login.assets = assets.clone();
        Ok(assets)
    })
}

#[tauri::command]
pub(super) async fn jumpserver_accounts(
    window: WebviewWindow,
    handle: String,
    asset_id: String,
) -> Result<Vec<Choice>, String> {
    check_window(&window)?;
    let api = with_login(&handle, |login| {
        choice(&login.assets, &asset_id)?;
        Ok(login.api.clone())
    })?;
    let accounts = api.accounts(&asset_id).await?;
    with_login(&handle, |login| {
        if !Arc::ptr_eq(&api, &login.api) {
            return Err("JMS_EXPIRED".into());
        }
        choice(&login.assets, &asset_id)?;
        login.accounts = Some((asset_id, accounts.clone()));
        Ok(accounts)
    })
}

struct Target {
    asset_id: String,
    account_id: String,
    label: String,
}

impl Login {
    fn target(&self, asset_id: String, account_id: String) -> Result<Target, String> {
        let asset = choice(&self.assets, &asset_id)?;
        let (_, accounts) = self
            .accounts
            .as_ref()
            .filter(|(asset, _)| asset == &asset_id)
            .ok_or("JMS_PERMISSION")?;
        let account = choice(accounts, &account_id)?;
        let label = format!(
            "{account} @ {asset} · {}",
            self.origin.origin().ascii_serialization()
        );
        Ok(Target {
            asset_id,
            account_id,
            label,
        })
    }
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub(super) async fn jumpserver_open(
    app: AppHandle,
    window: WebviewWindow,
    handle: String,
    asset_id: String,
    account_id: String,
    sid: String,
    cols: u16,
    rows: u16,
) -> Result<(), String> {
    check_window(&window)?;
    if !sid
        .strip_prefix("jms:")
        .is_some_and(|id| id.len() == 36 && id.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-'))
    {
        return Err("JMS_SCOPE".into());
    }
    let login = LOGINS
        .lock()
        .map_err(|_| "JMS_CLOSED")?
        .remove(&handle)
        .ok_or("JMS_EXPIRED")?;
    let target = login.target(asset_id, account_id)?;
    let token = login
        .api
        .connection_token(&target.asset_id, &target.account_id)
        .await?;
    let (socket, channel) = terminal::connect(&login.origin, login.tls, &token, cols, rows).await?;
    terminal::start(app, sid, target, socket, channel)
}

#[tauri::command]
pub(super) fn jumpserver_grant(
    window: WebviewWindow,
    sid: String,
    env: Option<String>,
) -> Result<(), String> {
    check_window(&window)?;
    grants::set_grant(&sid, env)
}
