//! Signed updates use a build-time trust root; the UI cannot choose a URL or key.
use futures_util::StreamExt;
use reqwest_updater as reqwest;
use serde::{Deserialize, Serialize};
use std::{
    path::{Path, PathBuf},
    sync::Mutex,
    time::Duration,
};
use tauri::{Emitter, Manager, State};
use tauri_plugin_updater::{Update, UpdaterExt};
use tokio::io::AsyncWriteExt;
use tokio_util::sync::CancellationToken;

#[derive(Default)]
pub struct Updates {
    candidate: tokio::sync::Mutex<Option<Update>>,
    info: Mutex<Info>,
    cancel: Mutex<Option<CancellationToken>>,
    pub connections: tokio::sync::RwLock<()>,
}
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Blocker {
    pub kind: String,
    pub sid: Option<String>,
    pub label: String,
}
pub const UPDATE_CHANNEL_SETTING_KEY: &str = "updater.channel";

fn default_channel() -> String {
    "stable".into()
}

pub fn normalize_channel(raw: &str) -> Result<&'static str, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "stable" => Ok("stable"),
        "beta" => Ok("beta"),
        other => Err(format!(
            "无效的更新通道「{other}」（仅支持 stable 或 beta）。"
        )),
    }
}

pub(crate) fn channel_get_from_store(store: &crate::store::Store) -> Result<String, String> {
    Ok(store
        .setting_get(UPDATE_CHANNEL_SETTING_KEY)?
        .and_then(|v| normalize_channel(&v).ok())
        .unwrap_or("stable")
        .to_string())
}

pub(crate) fn channel_set_in_store(
    store: &crate::store::Store,
    channel: &str,
) -> Result<String, String> {
    let normalized = normalize_channel(channel)?;
    store.setting_set(UPDATE_CHANNEL_SETTING_KEY, normalized)?;
    Ok(normalized.to_string())
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Info {
    pub configured: bool,
    pub install_supported: bool,
    pub install_reason: Option<String>,
    pub current_version: String,
    pub version: Option<String>,
    pub notes: Option<String>,
    pub phase: String,
    pub downloaded: u64,
    pub total: Option<u64>,
    pub blockers: Vec<Blocker>,
    pub error: Option<String>,
    pub auto_check: bool,
    pub last_checked: Option<u64>,
    pub source: Option<String>,
    pub result: Option<String>,
    #[serde(default = "default_channel")]
    pub channel: String,
}
fn parse_https_endpoint(raw: &str) -> Result<reqwest::Url, String> {
    let url = reqwest::Url::parse(raw).map_err(|_| "更新服务地址无效")?;
    if url.scheme() != "https"
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
    {
        return Err("更新服务必须使用无凭据的 HTTPS 地址".into());
    }
    Ok(url)
}
fn configuration(
    endpoint: Option<&str>,
    key: Option<&str>,
) -> Result<Option<(reqwest::Url, String)>, String> {
    match (
        endpoint.filter(|s| !s.is_empty()),
        key.filter(|s| !s.is_empty()),
    ) {
        (None, None) => Ok(None),
        (Some(url), Some(key)) => Ok(Some((parse_https_endpoint(url)?, key.into()))),
        _ => Err("更新服务地址与签名公钥必须同时配置".into()),
    }
}
pub(crate) fn resolve_channel_endpoints(
    primary: &reqwest::Url,
    channel: &str,
    configured_beta: Option<&str>,
) -> Vec<reqwest::Url> {
    if channel != "beta" {
        return vec![primary.clone()];
    }
    let mut endpoints = Vec::with_capacity(2);
    if let Some(beta_raw) = configured_beta.filter(|s| !s.trim().is_empty()) {
        if let Ok(beta_url) = parse_https_endpoint(beta_raw.trim()) {
            endpoints.push(beta_url);
        }
    } else if let Some(prefix) = primary.path().strip_suffix("/latest.json") {
        let mut sibling = primary.clone();
        sibling.set_path(&format!("{prefix}/beta.json"));
        endpoints.push(sibling);
    }
    if !endpoints.iter().any(|u| u == primary) {
        endpoints.push(primary.clone());
    }
    endpoints
}
fn config(app: &tauri::AppHandle) -> Result<Option<(reqwest::Url, String, Option<String>)>, String> {
    if option_env!("CONCH_UPDATE_URL").is_some() || option_env!("CONCH_UPDATE_PUBLIC_KEY").is_some()
    {
        return Ok(configuration(
            option_env!("CONCH_UPDATE_URL"),
            option_env!("CONCH_UPDATE_PUBLIC_KEY"),
        )?
        .map(|(url, key)| (url, key, option_env!("CONCH_UPDATE_BETA_URL").map(str::to_owned))));
    }
    // Development builds must never download the production app.
    if app.config().identifier != "cc.conch.app" {
        return Ok(None);
    }
    let channel: serde_json::Value =
        serde_json::from_str(include_str!("../update-channel.json")).map_err(|e| e.to_string())?;
    Ok(
        configuration(channel["endpoint"].as_str(), channel["publicKey"].as_str())?
            .map(|(url, key)| {
                (
                    url,
                    key,
                    channel["betaEndpoint"].as_str().map(str::to_owned),
                )
            }),
    )
}

fn updater(app: &tauri::AppHandle, channel: &str) -> Result<tauri_plugin_updater::Updater, String> {
    let (endpoint, key, beta_endpoint) = config(app)?.ok_or("此构建未配置签名更新服务")?;
    let endpoints = resolve_channel_endpoints(&endpoint, channel, beta_endpoint.as_deref());
    app.updater_builder()
        .endpoints(endpoints)
        .map_err(|e| e.to_string())?
        .pubkey(key)
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(|e| e.to_string())
}
fn cache(app: &tauri::AppHandle) -> Result<PathBuf, String> {
    Ok(app
        .path()
        .app_data_dir()
        .map_err(|e| e.to_string())?
        .join("updates")
        .join(format!(
            "{}-{}",
            std::env::consts::OS,
            std::env::consts::ARCH
        )))
}
const MAX_UPDATE: u64 = 512 * 1024 * 1024;
fn payload_path(root: &Path, version: &str) -> Result<PathBuf, String> {
    if version.is_empty()
        || version.len() > 80
        || !version
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b".-+".contains(&c))
    {
        return Err("更新版本号无效".into());
    }
    Ok(root.join(format!("{version}.package")))
}
pub(crate) fn private_dir(path: &Path) -> Result<(), String> {
    std::fs::create_dir_all(path).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}
pub(crate) fn atomic_json(path: &Path, value: &impl Serialize) -> Result<(), String> {
    use std::io::Write;
    let temp = path.with_extension("pending");
    let mut file = std::fs::File::create(&temp).map_err(|e| e.to_string())?;
    file.write_all(&serde_json::to_vec(value).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;
    file.sync_all().map_err(|e| e.to_string())?;
    std::fs::rename(temp, path).map_err(|e| e.to_string())
}
fn verified_payload(update: &Update, path: &Path) -> Result<Vec<u8>, String> {
    if std::fs::metadata(path).map_err(|e| e.to_string())?.len() > MAX_UPDATE {
        return Err("安装包超过 512 MiB".into());
    }
    let data = std::fs::read(path).map_err(|e| e.to_string())?;
    update
        .verify(&data)
        .map_err(|e| format!("更新签名校验失败，未安装：{e}"))?;
    Ok(data)
}
async fn cached_size(update: &Update, path: &Path) -> Result<u64, String> {
    if !path.exists() {
        return Ok(0);
    }
    let update = update.clone();
    let path = path.to_path_buf();
    tauri::async_runtime::spawn_blocking(move || match verified_payload(&update, &path) {
        Ok(bytes) => Ok(bytes.len() as u64),
        Err(error) => {
            std::fs::remove_file(path).map_err(|e| format!("{error}；清理损坏下载失败：{e}"))?;
            Err(error)
        }
    })
    .await
    .map_err(|e| e.to_string())?
}
fn publish(
    app: &tauri::AppHandle,
    state: &Updates,
    change: impl FnOnce(&mut Info),
) -> Result<Info, String> {
    let mut info = state.info.lock().map_err(|e| e.to_string())?;
    change(&mut info);
    let result = info.clone();
    drop(info);
    let _ = app.emit("update-state", &result);
    Ok(result)
}
fn blockers(app: &tauri::AppHandle) -> Result<Vec<Blocker>, String> {
    let mut result = Vec::new();
    if app.state::<crate::compose::release::Dispatch>().active() {
        result.push(Blocker { kind: "compose".into(), sid: None, label: crate::compose::release::DISPATCH_BUSY.into() });
    }
    for (sid, label) in app.state::<crate::pty::SessionManager>().session_labels()? {
        result.push(Blocker {
            kind: "session".into(),
            sid: Some(sid),
            label: format!("请先断开：{label}"),
        });
    }
    for sid in app.state::<crate::sftp_editor::DirtyEditors>().sessions()? {
        result.push(if sid.starts_with(crate::sftp_editor::KUBE_YAML_EDITOR_PREFIX) {
            Blocker { kind: "editor".into(), sid: None, label: "请先关闭 Kubernetes YAML 编辑器".into() }
        } else {
            Blocker { kind: "editor".into(), sid: Some(sid), label: "请保存远端文件，或保留本机草稿并关闭编辑器".into() }
        });
    }
    for sid in app
        .state::<crate::sftp::Transfers>()
        .active_sessions()?
        .into_iter()
        .chain(app.state::<crate::ftp::FtpTransfers>().active_sessions()?)
    {
        result.push(Blocker {
            kind: "transfer".into(),
            sid: Some(sid),
            label: "请等待传输完成或取消传输".into(),
        });
    }
    if app.state::<crate::ftp::FtpState>().has_sessions() {
        result.push(Blocker {
            kind: "ftp".into(),
            sid: None,
            label: "请先关闭 FTP 连接".into(),
        });
    }
    if !app
        .state::<crate::commands::LlmAborts>()
        .0
        .lock()
        .map_err(|e| e.to_string())?
        .is_empty()
        || app.state::<crate::pty::SessionManager>().has_executions()
    {
        result.push(Blocker {
            kind: "agent".into(),
            sid: None,
            label: "请等待 Agent 完成或停止任务".into(),
        });
    }
    if app.state::<crate::tunnels::TunnelManager>().active_count() > 0 {
        result.push(Blocker {
            kind: "tunnel".into(),
            sid: None,
            label: "请先关闭活跃的 SSH 端口转发隧道".into(),
        });
    }
    if app.state::<crate::kube::pod_tools::Forwards>().active_count() > 0 {
        result.push(Blocker {
            kind: "kube-forward".into(),
            sid: None,
            label: "请先停止活跃的 Kubernetes 端口转发".into(),
        });
    }
    if app.state::<crate::mcp::McpServerState>().active_proposals_count() > 0 {
        result.push(Blocker {
            kind: "mcp-proposal".into(),
            sid: None,
            label: "请先处理待确认的 MCP 变更提案".into(),
        });
    }
    if app.state::<crate::scheduler::SchedulerState>().running_jobs_count() > 0 {
        result.push(Blocker {
            kind: "scheduler".into(),
            sid: None,
            label: "请等待正在执行的后台计划巡检任务完成".into(),
        });
    }
    Ok(result)
}
async fn restore(
    app: &tauri::AppHandle,
    state: &Updates,
    slot: &mut Option<Update>,
) -> Result<(), String> {
    let settings = app.state::<Mutex<crate::store::Store>>();
    let (auto, last, channel) = {
        let store = settings.lock().map_err(|e| e.to_string())?;
        (
            store.setting_get("update.auto")?.as_deref() != Some("false"),
            store
                .setting_get("update.lastCheck")?
                .and_then(|s| s.parse().ok()),
            channel_get_from_store(&store)?,
        )
    };
    let configured = config(app)?;
    let (install_supported, install_reason) = crate::update_install::install_capability();
    let result_path = app
        .path()
        .app_data_dir()
        .map_err(|e| e.to_string())?
        .join("updates/result.json");
    let result = std::fs::metadata(&result_path)
        .ok()
        .filter(|m| m.len() < 16384)
        .and_then(|_| std::fs::read(&result_path).ok())
        .and_then(|b| serde_json::from_slice::<String>(&b).ok());
    publish(app, state, |info| {
        info.configured = configured.is_some();
        info.install_supported = install_supported;
        info.install_reason = install_reason;
        info.current_version = app.package_info().version.to_string();
        info.auto_check = auto;
        info.last_checked = last;
        info.channel = channel.clone();
        info.source = configured
            .as_ref()
            .and_then(|(url, _, _)| url.host_str().map(str::to_owned));
        info.result = result;
        if info.phase.is_empty() {
            info.phase = "idle".into();
        }
    })?;
    if slot.is_none() && configured.is_some() {
        let path = cache(app)?.join("candidate.json");
        if path.exists() {
            let restored = (|| {
                if std::fs::metadata(&path).map_err(|e| e.to_string())?.len() > 1024 * 1024 {
                    return Err("更新缓存信息过大".into());
                }
                let json =
                    serde_json::from_slice(&std::fs::read(&path).map_err(|e| e.to_string())?)
                        .map_err(|e| format!("更新缓存损坏：{e}"))?;
                updater(app, &channel)?
                    .restore_update(json)
                    .map_err(|e| format!("更新缓存无法验证：{e}"))
            })();
            match restored {
                Ok(update) => {
                    *slot = update;
                    if slot.is_none() {
                        std::fs::remove_file(&path).map_err(|e| e.to_string())?;
                    }
                }
                Err(error) => {
                    std::fs::remove_file(path).map_err(|e| e.to_string())?;
                    return Err(error);
                }
            }
            if let Some(update) = slot {
                let path = payload_path(&cache(app)?, &update.version)?;
                let downloaded = cached_size(update, &path).await;
                let size = downloaded.as_ref().copied().unwrap_or(0);
                publish(app, state, |info| {
                    info.version = Some(update.version.clone());
                    info.notes = update.body.clone();
                    info.downloaded = size;
                    info.phase = if size > 0 { "ready" } else { "available" }.into();
                })?;
                downloaded?;
            }
        }
    }
    Ok(())
}
#[tauri::command]
pub async fn update_status(
    app: tauri::AppHandle,
    state: State<'_, Updates>,
) -> Result<Info, String> {
    // Reading progress must not wait behind a slow network request.
    if let Ok(mut slot) = state.candidate.try_lock() {
        if let Err(error) = restore(&app, &state, &mut slot).await {
            publish(&app, &state, |info| info.error = Some(error))?;
        }
    }
    let waiting = blockers(&app)?;
    publish(&app, &state, |info| info.blockers = waiting)
}
#[tauri::command]
pub async fn update_check(
    app: tauri::AppHandle,
    state: State<'_, Updates>,
    automatic: Option<bool>,
) -> Result<Info, String> {
    let mut slot = state.candidate.try_lock().map_err(|_| "更新操作正在进行")?;
    if let Err(error) = restore(&app, &state, &mut slot).await {
        publish(&app, &state, |info| info.error = Some(error))?;
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|e| e.to_string())?
        .as_secs();
    let old = state.info.lock().map_err(|e| e.to_string())?.clone();
    let air_gapped = app
        .state::<Mutex<crate::store::Store>>()
        .lock()
        .map(|s| crate::enterprise::is_air_gapped(&s))
        .unwrap_or(false);
    if air_gapped {
        if automatic == Some(true) {
            return Ok(old);
        }
        return Err("已启用 Air-Gapped 离线隔离模式，已禁止在线检查更新。".into());
    }
    if !old.configured
        || (automatic == Some(true)
            && (!old.auto_check
                || old
                    .last_checked
                    .is_some_and(|last| now.saturating_sub(last) < 86400)))
    {
        return Ok(old);
    }
    app.state::<Mutex<crate::store::Store>>()
        .lock()
        .map_err(|e| e.to_string())?
        .setting_set("update.lastCheck", &now.to_string())?;
    publish(&app, &state, |info| {
        info.phase = "checking".into();
        info.error = None;
        info.last_checked = Some(now);
    })?;
    let result: Result<Info, String> = async {
        match updater(&app, &old.channel)?.check().await {
            Ok(candidate) => {
                let root = cache(&app)?;
                private_dir(&root)?;
                if let Some(update) = &candidate {
                    atomic_json(&root.join("candidate.json"), &update.raw_json)?;
                } else {
                    let _ = std::fs::remove_file(root.join("candidate.json"));
                }
                *slot = candidate;
                let (version, notes, downloaded) = if let Some(update) = slot.as_ref() {
                    let path = payload_path(&root, &update.version)?;
                    let size = cached_size(update, &path).await?;
                    (Some(update.version.clone()), update.body.clone(), size)
                } else {
                    (None, None, 0)
                };
                publish(&app, &state, |info| {
                    info.phase = if downloaded > 0 {
                        "ready"
                    } else if version.is_some() {
                        "available"
                    } else {
                        "current"
                    }
                    .into();
                    info.version = version;
                    info.notes = notes;
                    info.downloaded = downloaded;
                    info.total = (downloaded > 0).then_some(downloaded);
                })
            }
            Err(error) => publish(&app, &state, |info| {
                info.phase = if old.downloaded > 0 {
                    "ready"
                } else {
                    "failed"
                }
                .into();
                info.error = Some(format!("检查更新失败：{error}"));
            }),
        }
    }
    .await;
    match result {
        Ok(info) => Ok(info),
        Err(error) => publish(&app, &state, |info| {
            info.phase = "failed".into();
            info.error = Some(error);
        }),
    }
}
async fn download(
    app: &tauri::AppHandle,
    state: &Updates,
    update: &Update,
    path: &Path,
    cancel: CancellationToken,
) -> Result<(), String> {
    let url = &update.download_url;
    if url.scheme() != "https" || !url.username().is_empty() || url.password().is_some() {
        return Err("安装包地址必须使用 HTTPS 且不能包含凭据".into());
    }
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(600))
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            if attempt.url().scheme() != "https"
                || !attempt.url().username().is_empty()
                || attempt.url().password().is_some()
                || attempt.previous().len() >= 5
            {
                attempt.error("拒绝不安全或过多的更新重定向")
            } else {
                attempt.follow()
            }
        }))
        .build()
        .map_err(|e| e.to_string())?;
    download_payload(&client, update, path, cancel, |count, total, verifying| {
        publish(app, state, |info| {
            info.downloaded = count;
            info.total = total;
            if verifying {
                info.phase = "verifying".into();
            }
        })
        .map(|_| ())
    })
    .await
}
fn download_io_error(error: std::io::Error) -> String {
    if error.kind() == std::io::ErrorKind::StorageFull {
        "下载空间不足，请清理应用数据所在磁盘后重新下载；当前版本未变更".into()
    } else {
        format!("更新下载文件保存失败，请检查磁盘空间和写入权限后重试：{error}")
    }
}
async fn download_payload(
    client: &reqwest::Client,
    update: &Update,
    path: &Path,
    cancel: CancellationToken,
    report: impl Fn(u64, Option<u64>, bool) -> Result<(), String>,
) -> Result<(), String> {
    let url = &update.download_url;
    let part = path.with_extension("part");
    let task = async {
        let response = client
            .get(url.clone())
            .send()
            .await
            .map_err(|e| format!("无法连接更新下载服务，请检查网络后重试：{e}"))?
            .error_for_status()
            .map_err(|e| format!("更新下载服务返回错误，请稍后重试：{e}"))?;
        let total = response.content_length();
        if total.is_some_and(|size| size > MAX_UPDATE) {
            return Err("安装包超过 512 MiB，已停止下载".into());
        }
        report(0, total, false)?;
        let mut file = tokio::fs::File::create(&part)
            .await
            .map_err(download_io_error)?;
        let mut stream = response.bytes_stream();
        let mut count = 0;
        let mut reported = 0;
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|e| format!("下载已中断，请重新下载；当前版本未变更：{e}"))?;
            count += chunk.len() as u64;
            if count > MAX_UPDATE {
                return Err("安装包超过 512 MiB，已停止下载".into());
            }
            file.write_all(&chunk)
                .await
                .map_err(download_io_error)?;
            if count - reported >= 256 * 1024 {
                reported = count;
                report(count, total, false)?;
            }
        }
        file.sync_all().await.map_err(download_io_error)?;
        drop(file);
        report(count, total, true)?;
        let candidate = update.clone();
        let downloaded_path = part.clone();
        tauri::async_runtime::spawn_blocking(move || {
            verified_payload(&candidate, &downloaded_path)
        })
        .await
        .map_err(|e| e.to_string())??;
        std::fs::rename(&part, path).map_err(download_io_error)?;
        Ok(())
    };
    let result = tokio::select! { result=task=>result,_=cancel.cancelled()=>Err("已取消下载，当前版本保留".into()) };
    if result.is_err() {
        let _ = std::fs::remove_file(part);
    }
    result
}
#[tauri::command]
pub async fn update_download(
    app: tauri::AppHandle,
    state: State<'_, Updates>,
    version: String,
) -> Result<Info, String> {
    let mut slot = state.candidate.try_lock().map_err(|_| "更新操作正在进行")?;
    restore(&app, &state, &mut slot).await?;
    let update = slot
        .as_ref()
        .filter(|u| u.version == version)
        .ok_or("待更新版本已变化，请重新检查")?;
    let root = cache(&app)?;
    private_dir(&root)?;
    let path = payload_path(&root, &version)?;
    let cancel = CancellationToken::new();
    *state.cancel.lock().map_err(|e| e.to_string())? = Some(cancel.clone());
    publish(&app, &state, |info| {
        info.phase = "downloading".into();
        info.error = None;
    })?;
    let result = if path.exists() {
        cached_size(update, &path).await.and_then(|size| {
            publish(&app, &state, |info| {
                info.downloaded = size;
                info.total = Some(size);
            })
            .map(|_| ())
        })
    } else {
        download(&app, &state, update, &path, cancel.clone()).await
    };
    *state.cancel.lock().map_err(|e| e.to_string())? = None;
    let waiting = blockers(&app)?;
    match result {
        Ok(()) => publish(&app, &state, |info| {
            info.phase = "ready".into();
            info.blockers = waiting;
        }),
        Err(_) if cancel.is_cancelled() => publish(&app, &state, |info| {
            info.phase = "cancelled".into();
            info.error = None;
            info.downloaded = 0;
        }),
        Err(error) => {
            publish(&app, &state, |info| {
                info.phase = "failed".into();
                info.error = Some(error.clone());
            })?;
            Err(error)
        }
    }
}
#[tauri::command]
pub fn update_cancel(state: State<'_, Updates>) {
    if let Ok(slot) = state.cancel.lock() {
        if let Some(cancel) = slot.as_ref() {
            cancel.cancel();
        }
    }
}

#[tauri::command]
pub fn update_channel_get(
    state: State<'_, Mutex<crate::store::Store>>,
) -> Result<String, String> {
    let store = state.lock().map_err(|e| e.to_string())?;
    channel_get_from_store(&store)
}

#[tauri::command]
pub fn update_channel_set(
    app: tauri::AppHandle,
    store_state: State<'_, Mutex<crate::store::Store>>,
    updates: State<'_, Updates>,
    channel: String,
) -> Result<String, String> {
    let saved = {
        let store = store_state.lock().map_err(|e| e.to_string())?;
        channel_set_in_store(&store, &channel)?
    };
    if let Ok(mut slot) = updates.candidate.try_lock() {
        *slot = None;
    }
    let _ = publish(&app, &updates, |info| {
        if info.channel != saved {
            info.channel = saved.clone();
            if matches!(info.phase.as_str(), "available" | "current" | "failed") {
                info.phase = "idle".into();
                info.version = None;
                info.notes = None;
                info.error = None;
            }
        }
    });
    Ok(saved)
}
#[tauri::command]
pub async fn update_install(
    app: tauri::AppHandle,
    state: State<'_, Updates>,
    version: String,
) -> Result<Info, String> {
    let mut slot = state.candidate.try_lock().map_err(|_| "更新操作正在进行")?;
    restore(&app, &state, &mut slot).await?;
    let update = slot
        .as_ref()
        .filter(|u| u.version == version)
        .ok_or("待安装版本已变化，请重新检查")?
        .clone();
    let _exclusive = state
        .connections
        .try_write()
        .map_err(|_| "有连接正在建立，请稍后安装")?;
    let waiting = blockers(&app)?;
    if !waiting.is_empty() {
        return publish(&app, &state, |info| {
            info.phase = "blocked".into();
            info.blockers = waiting;
        });
    }
    let path = payload_path(&cache(&app)?, &version)?;
    publish(&app, &state, |info| {
        info.phase = "installing".into();
        info.error = None;
    })?;
    let application = app.clone();
    let result = tauri::async_runtime::spawn_blocking(move || {
        let bytes = verified_payload(&update, &path)?;
        crate::update_install::install(&application, &update, bytes)
    })
    .await
    .map_err(|e| e.to_string())
    .and_then(|result| result);
    match result {
        Ok(()) => {
            let info = publish(&app, &state, |info| info.phase = "restarting".into())?;
            app.exit(0);
            Ok(info)
        }
        Err(error) => {
            publish(&app, &state, |info| {
                info.phase = "ready".into();
                info.error = Some(error.clone());
            })?;
            Err(error)
        }
    }
}
