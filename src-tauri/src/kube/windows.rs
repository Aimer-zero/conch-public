use crate::store::Store;
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use std::{collections::BTreeMap, sync::{atomic::{AtomicBool, AtomicU64, Ordering}, Mutex}, time::Duration};
use tauri::{AppHandle, Emitter, EventTarget, Manager, State, WebviewUrl, WebviewWindow, WebviewWindowBuilder};
use tokio::sync::oneshot;

const PREFIX: &str = "kube-view-";
const SETTINGS_KEY: &str = "kube.nativeWindows.v1";
const CLOSED_WINDOWS_KEY: &str = "kube.closedWindows.v1";
const WINDOW_LAYOUTS_KEY: &str = "kube.windowLayouts.v1";
const MAX_WINDOWS: usize = 6;
const MAX_CLOSED_WINDOWS: usize = 16;
const MAX_LAYOUTS: usize = 12;
const MAX_SNAPSHOT: usize = 128 * 1024;
const MAX_LOG_QUERY_BYTES: usize = 4096;
const LOG_QUERY_SCHEME: &str = "conch://log-query/";

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClosedWindowEntry {
    pub id: String,
    pub title: String,
    pub snapshot: String,
    pub closed_at: String,
    #[serde(default)]
    pub x: Option<i32>,
    #[serde(default)]
    pub y: Option<i32>,
    #[serde(default)]
    pub width: Option<u32>,
    #[serde(default)]
    pub height: Option<u32>,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowLayoutSlot {
    pub title: String,
    pub snapshot: String,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NamedWindowLayout {
    pub name: String,
    pub saved_at: String,
    pub windows: Vec<WindowLayoutSlot>,
}

#[derive(Default)]
pub(crate) struct Windows {
    quitting: AtomicBool,
    restored: AtomicBool,
    next_message: AtomicU64,
    pending_return: Mutex<Option<PendingReturn>>,
    log_time: Mutex<BTreeMap<String, SharedLogTime>>,
}

#[derive(Clone, serde::Serialize)]
pub(crate) struct SharedLogTime {
    id: u64,
    since: String,
    before: String,
    keyword: Option<String>,
    mode: Option<SharedLogMode>,
    target: Option<SharedLogTarget>,
    #[serde(skip_serializing_if = "Option::is_none")]
    filters: Option<SharedLogFilters>,
    #[serde(skip_serializing_if = "Option::is_none")]
    archive: Option<ArchivedLogRef>,
}

#[derive(Clone, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ArchivedLogRef {
    cluster_uid: String,
    uid: String,
}

#[derive(Clone, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SharedLogFilters {
    container: String,
    previous: bool,
}

impl SharedLogFilters {
    fn validate(&self, mode: Option<SharedLogMode>) -> Result<(), String> {
        if !self.container.is_empty() && !super::label(&self.container) {
            return Err("日志查询的容器名称无效。".into());
        }
        if self.previous && !matches!(mode, Some(SharedLogMode::Retained)) {
            return Err("仅节点保留日志支持查询上一次容器实例。".into());
        }
        Ok(())
    }
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct PortableLogQuery {
    format: String,
    version: u8,
    since: String,
    before: String,
    keyword: Option<String>,
    mode: SharedLogMode,
    target: SharedLogTarget,
    filters: SharedLogFilters,
    archive: Option<ArchivedLogRef>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum SharedLogMode {
    Retained,
    Loki,
}

#[derive(Clone, serde::Deserialize, serde::Serialize)]
pub(crate) struct SharedLogTarget {
    name: String,
    namespace: String,
    #[serde(flatten)]
    kind: SharedLogKind,
}

#[derive(Clone, Copy, serde::Deserialize, serde::Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
enum SharedLogKind {
    Pod,
    Deployment,
    Controller { controller: super::LogController },
}

impl SharedLogTarget {
    fn validate(&self) -> Result<(), String> {
        if !super::label(&self.namespace) {
            return Err("日志查询的命名空间无效。".into());
        }
        super::PodRef { name: self.name.clone(), uid: "validation".into() }.validate()
    }
}

#[derive(serde::Serialize)]
#[serde(untagged)]
pub(crate) enum SharedLogMatch {
    Pod(Box<super::Pod>),
    Workload(super::PodRef),
}

struct PendingReturn {
    id: String,
    origin: String,
    receiver: String,
    terminal: Option<String>,
    opening: bool,
    content: String,
    result: oneshot::Sender<Option<String>>,
}

pub(crate) fn window_token(label: &str) -> Option<&str> {
    label.strip_prefix(PREFIX).filter(|id| id.len() == 12 && id.bytes().all(|byte| byte.is_ascii_hexdigit()))
}

fn load(store: &Store) -> Result<BTreeMap<String, String>, String> {
    store.setting_get(SETTINGS_KEY)?.map_or(Ok(BTreeMap::new()), |data| {
        let mut items: BTreeMap<String, String> = serde_json::from_str(&data).map_err(|error| error.to_string())?;
        items.retain(|label, value| window_token(label).is_some() && value.len() <= MAX_SNAPSHOT);
        Ok(items)
    })
}

fn save(store: &Store, entries: &BTreeMap<String, String>) -> Result<(), String> {
    store.setting_set(SETTINGS_KEY, &serde_json::to_string(entries).map_err(|error| error.to_string())?)
}

fn build(app: &AppHandle, label: &str, visible: bool, focused: bool) -> Result<(), String> {
    let token = window_token(label).ok_or("无效的 Kubernetes 窗口编号。")?;
    let builder = WebviewWindowBuilder::new(app, label, WebviewUrl::App("index.html".into()));
    #[cfg(windows)]
    let builder = builder.theme(Some(tauri::Theme::Dark));
    builder
        // Retained log and terminal tools must keep processing reconnects while the window is hidden.
        .background_throttling(tauri::utils::config::BackgroundThrottlingPolicy::Disabled)
        .initialization_script(format!("window.__CONCH_KUBE_WINDOW__ = '{token}';"))
        .title(format!("Kubernetes · Conch · {}", &token[..6]))
        .inner_size(1100.0, 740.0)
        .min_inner_size(560.0, 460.0)
        .visible(visible)
        .focused(focused)
        .build()
        .map(|_| ())
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub async fn kube_window_open(window: WebviewWindow, id: String, snapshot: String, terminal: Option<String>) -> Result<(), String> {
    let label = format!("{PREFIX}{id}");
    if window_token(&label).is_none() || snapshot.len() > MAX_SNAPSHOT
        || (window.label() != "main" && (terminal.is_none() || window_token(window.label()).is_none())) {
        return Err("Kubernetes 窗口数据超过上限或标识无效。".into());
    }
    let app = window.app_handle();
    let state = app.state::<Mutex<Store>>();
    let windows = app.state::<Windows>();
    let request = if let Some(sid) = terminal {
        let content = terminal_content(app, &sid, window.label())?;
        Some(register_return(&windows, window.label(), &label, content, Some(sid), true)?)
    } else { None };
    let created = (|| {
        {
            let store = state.lock().map_err(|error| error.to_string())?;
            let mut items = load(&store)?;
            if items.len() >= MAX_WINDOWS || items.contains_key(&label) {
                return Err("独立资源窗口已达上限，请关闭一个窗口后重试。".into());
            }
            items.insert(label.clone(), snapshot);
            save(&store, &items)?;
        }
        if let Err(error) = build(app, &label, window.is_visible().unwrap_or(false), window.is_focused().unwrap_or(false)) {
            let store = state.lock().map_err(|error| error.to_string())?;
            let mut items = load(&store)?;
            items.remove(&label);
            save(&store, &items)?;
            return Err(error);
        }
        Ok(())
    })();
    if let Some((id, response)) = request {
        if created.is_err() { clear_return(&windows, &id)?; }
        created?;
        wait_return(&windows, &id, response).await
    } else { created }
}

#[tauri::command]
pub fn kube_window_read(window: WebviewWindow, store: State<'_, Mutex<Store>>, windows: State<'_, Windows>) -> Result<String, String> {
    let store = store.lock().map_err(|error| error.to_string())?;
    let snapshot = load(&store)?.remove(window.label()).ok_or("找不到此 Kubernetes 窗口的布局。")?;
    let pending = windows.pending_return.lock().map_err(|error| error.to_string())?;
    let Some(request) = pending.as_ref().filter(|request| request.receiver == window.label() && request.opening) else {
        return Ok(snapshot);
    };
    let mut snapshot: serde_json::Value = serde_json::from_str(&snapshot).map_err(|error| error.to_string())?;
    snapshot.as_object_mut().ok_or("无效的 Kubernetes 窗口布局。")?
        .insert("terminalRequest".into(), serde_json::json!({ "id": request.id, "content": request.content }));
    Ok(snapshot.to_string())
}

#[tauri::command]
pub fn kube_window_save(window: WebviewWindow, snapshot: String, store: State<'_, Mutex<Store>>) -> Result<(), String> {
    if snapshot.len() > MAX_SNAPSHOT {
        return Err("独立窗口布局过大。".into());
    }
    let store = store.lock().map_err(|error| error.to_string())?;
    let mut items = load(&store)?;
    if let Some(previous) = items.get_mut(window.label()) {
        *previous = snapshot;
        save(&store, &items)?;
    }
    Ok(())
}

fn workspace_label(label: &str) -> bool {
    label == "main" || window_token(label).is_some()
}

fn existing_destination(origin: &str, receiver: &str, terminal: bool, close: bool) -> bool {
    workspace_label(origin) && workspace_label(receiver) && origin != receiver
        && (terminal && !close || window_token(origin).is_some() && receiver == "main" && !terminal)
}

#[derive(serde::Serialize)]
pub(crate) struct WindowDestination {
    label: String,
    workspace: String,
}

#[tauri::command]
pub fn kube_window_destinations(window: WebviewWindow, store: State<'_, Mutex<Store>>) -> Result<Vec<WindowDestination>, String> {
    if !workspace_label(window.label()) { return Err("请在 Kubernetes 工作台中移动终端。".into()); }
    let windows = window.app_handle().webview_windows();
    let snapshots = {
        let store = store.lock().map_err(|error| error.to_string())?;
        load(&store)?
    };
    Ok(snapshots.into_iter().filter_map(|(label, snapshot)| {
        if label == window.label() || !windows.contains_key(&label) { return None; }
        let snapshot: serde_json::Value = serde_json::from_str(&snapshot).ok()?;
        let cluster = snapshot["clusters"].as_array().and_then(|clusters| {
            clusters.iter().find(|entry| entry["key"] == snapshot["activeKey"])
        });
        let workspace = cluster.and_then(|entry| entry["label"].as_str()).unwrap_or_default();
        let namespace = cluster.and_then(|entry| entry["tabs"].as_array()?.iter()
            .find(|tab| tab["id"] == entry["activeId"])?["namespace"].as_str()).unwrap_or_default();
        let workspace = [workspace, namespace].into_iter().filter(|value| !value.is_empty()).collect::<Vec<_>>().join(" / ");
        Some(WindowDestination { label, workspace })
    }).collect())
}

#[tauri::command]
pub async fn kube_window_return(window: WebviewWindow, content: String, close: bool, terminal: Option<String>, destination: Option<String>) -> Result<(), String> {
    let receiver = destination.as_deref().unwrap_or("main");
    if !existing_destination(window.label(), receiver, terminal.is_some(), close) || content.len() > MAX_SNAPSHOT {
        return Err("无效的 Kubernetes 窗口标签。".into());
    }
    let app = window.app_handle();
    let target = app.get_webview_window(receiver).ok_or("目标窗口已关闭，请重新选择。")?;
    let state = app.state::<Windows>();
    let content = match &terminal {
        Some(sid) => terminal_content(app, sid, window.label())?,
        None => content,
    };
    let moving_terminal = terminal.is_some();
    let (id, response) = register_return(&state, window.label(), receiver, content.clone(), terminal, false)?;
    if let Err(error) = app.emit_to(EventTarget::webview_window(receiver), "kube-window-return",
        serde_json::json!({ "id": id, "content": content })) {
        clear_return(&state, &id)?;
        return Err(error.to_string());
    }
    wait_return(&state, &id, response).await?;
    if moving_terminal && window.is_focused().unwrap_or(false) && target.is_visible().unwrap_or(false) {
        let _ = target.set_focus();
    }
    if close { window.close().map_err(|error| error.to_string())?; }
    Ok(())
}

fn terminal_content(app: &AppHandle, sid: &str, owner: &str) -> Result<String, String> {
    let target = app.state::<crate::pty::SessionManager>().kube_terminal_target(sid, owner)?;
    if target.scope.connection_id.is_none() { return Err("无法核对此终端的集群连接。".into()); }
    Ok(serde_json::json!({ "terminal": target, "sid": sid }).to_string())
}

fn register_return(state: &Windows, origin: &str, receiver: &str, content: String, terminal: Option<String>, opening: bool)
    -> Result<(String, oneshot::Receiver<Option<String>>), String> {
    let id = state.next_message.fetch_add(1, Ordering::Relaxed).to_string();
    let (result, response) = oneshot::channel();
    let mut pending = state.pending_return.lock().map_err(|error| error.to_string())?;
    if pending.is_some() { return Err("另一个窗口正在转移标签，请稍后重试。".into()); }
    *pending = Some(PendingReturn { id: id.clone(), origin: origin.into(), receiver: receiver.into(), terminal, opening, content, result });
    Ok((id, response))
}

fn clear_return(state: &Windows, id: &str) -> Result<(), String> {
    let mut pending = state.pending_return.lock().map_err(|error| error.to_string())?;
    if pending.as_ref().is_some_and(|request| request.id == id) { pending.take(); }
    Ok(())
}

async fn wait_return(state: &Windows, id: &str, mut response: oneshot::Receiver<Option<String>>) -> Result<(), String> {
    let received = tokio::time::timeout(Duration::from_secs(15), &mut response).await;
    clear_return(state, id)?;
    match received.ok().and_then(Result::ok).or_else(|| response.try_recv().ok()) {
        Some(None) => Ok(()),
        Some(Some(error)) => Err(error),
        None => Err("目标窗口未接收标签，请重试。".into()),
    }
}

#[tauri::command]
pub fn kube_window_return_pending(window: WebviewWindow, id: String, state: State<'_, Windows>) -> Result<bool, String> {
    let pending = state.pending_return.lock().map_err(|error| error.to_string())?;
    Ok(pending.as_ref().is_some_and(|request| request.id == id && request.receiver == window.label()))
}

#[tauri::command]
pub fn kube_window_return_ack(window: WebviewWindow, id: String, error: Option<String>, state: State<'_, Windows>) -> Result<bool, String> {
    let mut pending = state.pending_return.lock().map_err(|error| error.to_string())?;
    if !pending.as_ref().is_some_and(|request| request.id == id && request.receiver == window.label()
        && (request.terminal.is_none() || error.is_some())) {
        return Ok(false);
    }
    Ok(pending.take().is_some_and(|request| request.result.send(error).is_ok()))
}

#[tauri::command]
pub async fn kube_window_take_terminal(window: WebviewWindow, id: String, state: State<'_, Windows>,
    sessions: State<'_, crate::pty::SessionManager>, profiles: State<'_, super::aks::Profiles>) -> Result<crate::pty::TerminalReplay, String> {
    let target = {
        let pending = state.pending_return.lock().map_err(|error| error.to_string())?;
        let request = pending.as_ref().filter(|request| request.id == id && request.receiver == window.label()).ok_or("终端转移已取消。")?;
        sessions.kube_terminal_target(request.terminal.as_deref().ok_or("无效的终端转移。")?, &request.origin)?
    };
    let scope = target.scope.bind(&profiles)?;
    let fingerprint = scope.preview_config().await?;
    if let Some(node) = &target.node_shell { super::node_shell::verify_transfer(&scope, node, &target.pod).await?; }
    let mut pending = state.pending_return.lock().map_err(|error| error.to_string())?;
    let request = pending.as_ref().filter(|request| request.id == id && request.receiver == window.label()).ok_or("终端转移已取消。")?;
    scope.verify_source(&profiles)?;
    scope.verify_config(fingerprint)?;
    let replay = sessions.move_kube_terminal(request.terminal.as_deref().ok_or("无效的终端转移。")?, &request.origin, window.label())?;
    if let Some(request) = pending.take() { let _ = request.result.send(None); }
    Ok(replay)
}

fn validate_log_time(since: &str, before: &str, mode: Option<SharedLogMode>) -> Result<(), String> {
    let start = super::log_time(since)?;
    let end = super::log_time(before)?;
    let max_days = if matches!(mode, Some(SharedLogMode::Retained)) { 31 } else { 90 };
    if end <= start || end - start > chrono::TimeDelta::days(max_days) {
        return Err(format!("请分享有效的日志时间范围，最长 {max_days} 天。"));
    }
    Ok(())
}

fn log_keyword(keyword: Option<String>) -> Result<Option<String>, String> {
    let trimmed = keyword.as_deref().map(str::trim).filter(|value| !value.is_empty());
    if trimmed.is_some_and(|value| value.encode_utf16().count() > 150 || value.chars().any(char::is_control)) {
        return Err("日志关键词最多 150 个字符，且不能包含控制字符。".into());
    }
    Ok(trimmed.map(str::to_owned))
}

pub(crate) fn portable_log_query(text: &str, id: u64) -> Result<SharedLogTime, String> {
    if text.len() > MAX_LOG_QUERY_BYTES { return Err("日志查询内容过长。".into()); }
    let query: PortableLogQuery = serde_json::from_str(text).map_err(|_| "请粘贴从 Conch 复制的日志查询。")?;
    if query.format != "conch.kubernetes.log-query" || !matches!((query.version, &query.archive, query.mode),
        (1, None, _) | (2, Some(_), SharedLogMode::Loki)) {
        return Err("不支持此日志查询格式或版本。".into());
    }
    validate_log_time(&query.since, &query.before, Some(query.mode))?;
    query.target.validate()?;
    if let Some(archive) = &query.archive {
        for uid in [&archive.cluster_uid, &archive.uid] {
            super::PodRef { name: query.target.name.clone(), uid: uid.clone() }.validate()
                .map_err(|_| "归档实例的集群或资源 UID 无效。")?;
        }
    }
    query.filters.validate(Some(query.mode))?;
    Ok(SharedLogTime { id, since: query.since, before: query.before, keyword: log_keyword(query.keyword)?,
        mode: Some(query.mode), target: Some(query.target), filters: Some(query.filters), archive: query.archive })
}

pub(crate) fn decode_log_query_link(payload: &str) -> Result<String, String> {
    if payload.len() > (MAX_LOG_QUERY_BYTES * 4).div_ceil(3) {
        return Err("日志查询链接过长。".into());
    }
    URL_SAFE_NO_PAD.decode(payload).ok().and_then(|bytes| String::from_utf8(bytes).ok())
        .ok_or_else(|| "日志查询链接无效。".into())
}

#[cfg(target_os = "macos")]
#[derive(Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct RolloutReviewReference {
    version: u8,
    cluster_uid: String,
    namespace: String,
    name: String,
    uid: String,
    generation: u64,
    revision: String,
}

#[cfg(target_os = "macos")]
pub(crate) fn rollout_review_reference(text: &str) -> Option<RolloutReviewReference> {
    let parsed: RolloutReviewReference = serde_json::from_str(text).ok()?;
    if parsed.version != 1 || !super::label(&parsed.namespace) || !super::label(&parsed.revision)
        || !(1..=9_007_199_254_740_991).contains(&parsed.generation) { return None; }
    for uid in [&parsed.uid, &parsed.cluster_uid] {
        super::PodRef { name: parsed.name.clone(), uid: uid.clone() }.validate().ok()?;
    }
    Some(parsed)
}

#[cfg(target_os = "macos")]
#[derive(Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct LogComparisonTarget {
    cluster_uid: String,
    context: String,
    namespace: String,
    name: String,
    uid: String,
    containers: Vec<String>,
}

#[cfg(target_os = "macos")]
#[derive(Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct LogComparisonReference {
    version: u8,
    since: String,
    before: String,
    mode: SharedLogMode,
    keyword: Option<String>,
    previous: bool,
    targets: [LogComparisonTarget; 2],
}

#[cfg(target_os = "macos")]
pub(crate) fn log_comparison_reference(text: &str) -> Option<LogComparisonReference> {
    let mut link: LogComparisonReference = serde_json::from_str(text).ok()?;
    if link.version != 1 || link.targets[0].cluster_uid == link.targets[1].cluster_uid
        || link.previous && matches!(link.mode, SharedLogMode::Loki)
        || link.targets.iter().map(|target| target.containers.len()).sum::<usize>() > 8 { return None; }
    validate_log_time(&link.since, &link.before, Some(link.mode)).ok()?;
    link.keyword = log_keyword(link.keyword).ok()?;
    for target in &link.targets {
        if !super::context_name(&target.context) || !super::label(&target.namespace) || target.containers.is_empty()
            || !target.containers.iter().all(|name| super::label(name))
            || target.containers.iter().collect::<std::collections::HashSet<_>>().len() != target.containers.len() { return None; }
        for uid in [&target.uid, &target.cluster_uid] {
            super::PodRef { name: target.name.clone(), uid: uid.clone() }.validate().ok()?;
        }
    }
    Some(link)
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub fn kube_window_share_log_time(window: WebviewWindow, state: State<'_, Windows>, since: String, before: String,
    keyword: Option<String>, mode: Option<SharedLogMode>, target: Option<SharedLogTarget>,
    filters: Option<SharedLogFilters>) -> Result<u32, String> {
    validate_log_time(&since, &before, mode)?;
    if let Some(target) = &target { target.validate()?; }
    if let Some(filters) = &filters { filters.validate(mode)?; }
    let keyword = log_keyword(keyword)?;
    if !workspace_label(window.label()) {
        return Err("请从 Kubernetes 工作台分享时间。".into());
    }
    let app = window.app_handle();
    let (payload, recipients) = {
        let mut inbox = state.log_time.lock().map_err(|error| error.to_string())?;
        let windows = app.webview_windows();
        inbox.retain(|label, _| windows.contains_key(label));
        let recipients: Vec<_> = windows.into_keys().filter(|label| workspace_label(label)).collect();
        let payload = SharedLogTime { id: state.next_message.fetch_add(1, Ordering::Relaxed), since, before, keyword, mode, target, filters, archive: None };
        for label in &recipients {
            inbox.insert(label.clone(), payload.clone());
        }
        (payload, recipients)
    };
    for label in &recipients {
        let _ = app.emit_to(EventTarget::webview_window(label), "kube-log-time-shared", &payload);
    }
    Ok(recipients.len() as u32)
}

#[tauri::command]
pub fn kube_window_import_log_query(window: WebviewWindow, state: State<'_, Windows>, text: String) -> Result<(), String> {
    let label = window.label();
    if !workspace_label(label) { return Err("请在 Kubernetes 工作台中导入日志查询。".into()); }
    let text = text.trim();
    let decoded = text.strip_prefix(LOG_QUERY_SCHEME).map(decode_log_query_link).transpose()?;
    {
        let mut inbox = state.log_time.lock().map_err(|error| error.to_string())?;
        let query = portable_log_query(decoded.as_deref().unwrap_or(text), state.next_message.fetch_add(1, Ordering::Relaxed))?;
        inbox.insert(label.into(), query);
    }
    let _ = window.app_handle().emit_to(EventTarget::webview_window(label), "kube-log-time-shared", ());
    Ok(())
}

#[tauri::command]
pub async fn kube_find_shared_log_target(scope: super::Scope, target: SharedLogTarget,
    profiles: State<'_, super::aks::Profiles>) -> Result<SharedLogMatch, String> {
    target.validate()?;
    if scope.namespace != target.namespace { return Err("请选择查询对应的命名空间。".into()); }
    let scope = scope.bind(&profiles)?;
    let collection = match target.kind {
        SharedLogKind::Pod => super::resources::Kind::Pods.route(&scope)?,
        SharedLogKind::Deployment => scope.path("apps/deployments")?,
        SharedLogKind::Controller { controller } => controller.kind().0.route(&scope)?,
    };
    let path = format!("{collection}/{}", target.name);
    let object = super::object_actions::read_object(&scope, &path, &target.name, None, &scope.namespace).await?;
    if matches!(target.kind, SharedLogKind::Pod) {
        return super::pod(&object).map(|pod| SharedLogMatch::Pod(Box::new(pod)));
    }
    let resource = super::PodRef { name: target.name, uid: super::text(&object["metadata"]["uid"]).into() };
    resource.validate()?;
    Ok(SharedLogMatch::Workload(resource))
}

#[tauri::command]
pub fn kube_window_log_time(window: WebviewWindow, state: State<'_, Windows>, acknowledged: Option<u64>) -> Result<Option<SharedLogTime>, String> {
    let label = window.label();
    if !workspace_label(label) { return Err("请在 Kubernetes 工作台中读取日志查询。".into()); }
    let mut inbox = state.log_time.lock().map_err(|error| error.to_string())?;
    if acknowledged.is_some_and(|id| inbox.get(label).is_some_and(|time| time.id == id)) {
        inbox.remove(label);
    }
    Ok(inbox.get(label).cloned())
}

pub(crate) async fn restore(app: &AppHandle) -> Result<(), String> {
    if app.state::<Windows>().restored.swap(true, Ordering::AcqRel) {
        return Ok(());
    }
    let visible = app.get_webview_window("main").is_some_and(|window| window.is_visible().unwrap_or(false));
    let store = app.state::<Mutex<Store>>();
    let entries = {
        let store = store.lock().map_err(|error| error.to_string())?;
        load(&store)?
    };
    for label in entries.keys().take(MAX_WINDOWS) {
        if let Err(error) = build(app, label, visible, false) {
            eprintln!("[conch] Kubernetes window restore: {error}");
        }
    }
    Ok(())
}

pub(crate) fn quitting(app: &AppHandle) {
    app.state::<Windows>().quitting.store(true, Ordering::Release);
}

pub(crate) fn closed(app: &AppHandle, label: &str) {
    let Some(token) = window_token(label) else { return; };
    let windows = app.state::<Windows>();
    if let Ok(mut inbox) = windows.log_time.lock() { inbox.remove(label); }
    if let Ok(mut pending) = windows.pending_return.lock() {
        if pending.as_ref().is_some_and(|request| request.origin == label || request.receiver == label) {
            pending.take();
        }
    }
    if !windows.quitting.load(Ordering::Acquire) {
        let result = (|| {
            let state = app.state::<Mutex<Store>>();
            let store = state.lock().map_err(|error| error.to_string())?;
            let mut items = load(&store)?;
            if let Some(removed_snapshot) = items.remove(label) {
                save(&store, &items)?;
                // Archive into recently-closed ring buffer for Cmd+Shift+T reopen.
                let mut closed_list = load_closed(&store);
                let title = app
                    .get_webview_window(label)
                    .and_then(|w| w.title().ok())
                    .unwrap_or_else(|| format!("Conch Kubernetes ({token})"));
                closed_list.insert(
                    0,
                    ClosedWindowEntry {
                        id: token.to_string(),
                        title,
                        snapshot: removed_snapshot,
                        closed_at: chrono::Utc::now().to_rfc3339(),
                        x: None,
                        y: None,
                        width: None,
                        height: None,
                    },
                );
                closed_list.truncate(MAX_CLOSED_WINDOWS);
                let _ = save_closed(&store, &closed_list);
            }
            Ok::<_, String>(())
        })();
        if let Err(error) = result {
            eprintln!("[conch] Kubernetes window close: {error}");
        }
    }
    app.state::<super::watch::Watches>().stop_window(&format!("watch-{token}-"));
    app.state::<super::pod_tools::LogStreams>().stop_window(&format!("kube-log-{token}-"));
    let prefix = format!("kube-shell-{token}-");
    let label = label.to_owned();
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        app.state::<crate::pty::SessionManager>().close_kube_window(&label, &prefix).await;
    });
}

fn load_closed(store: &Store) -> Vec<ClosedWindowEntry> {
    store
        .setting_get(CLOSED_WINDOWS_KEY)
        .ok()
        .flatten()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default()
}

fn save_closed(store: &Store, list: &[ClosedWindowEntry]) -> Result<(), String> {
    let raw = serde_json::to_string(list).map_err(|e| e.to_string())?;
    store.setting_set(CLOSED_WINDOWS_KEY, &raw)
}

fn load_layouts(store: &Store) -> Vec<NamedWindowLayout> {
    store
        .setting_get(WINDOW_LAYOUTS_KEY)
        .ok()
        .flatten()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default()
}

fn save_layouts(store: &Store, list: &[NamedWindowLayout]) -> Result<(), String> {
    let raw = serde_json::to_string(list).map_err(|e| e.to_string())?;
    store.setting_set(WINDOW_LAYOUTS_KEY, &raw)
}

fn new_window_id() -> String {
    let mut buf = [0u8; 6];
    let _ = getrandom::fill(&mut buf);
    let mut s = String::with_capacity(12);
    for b in buf {
        s.push_str(&format!("{b:02x}"));
    }
    s
}

fn apply_clamped_bounds(app: &AppHandle, w: &WebviewWindow, x: i32, y: i32, width: u32, height: u32) {
    let clamped_w = width.clamp(640, 3840);
    let clamped_h = height.clamp(480, 2160);
    let mut clamped_x = x;
    let mut clamped_y = y;
    if let Ok(Some(mon)) = app.primary_monitor() {
        let size = mon.size();
        let pos = mon.position();
        let max_x = pos.x + (size.width as i32).saturating_sub(clamped_w as i32).max(0);
        let max_y = pos.y + (size.height as i32).saturating_sub(clamped_h as i32).max(0);
        clamped_x = clamped_x.clamp(pos.x, max_x);
        clamped_y = clamped_y.clamp(pos.y, max_y);
    }
    let _ = w.set_size(tauri::Size::Physical(tauri::PhysicalSize::new(clamped_w, clamped_h)));
    let _ = w.set_position(tauri::Position::Physical(tauri::PhysicalPosition::new(clamped_x, clamped_y)));
}

#[tauri::command]
pub fn kube_window_closed_list(store: State<'_, Mutex<Store>>) -> Result<Vec<ClosedWindowEntry>, String> {
    let s = store.lock().map_err(|e| e.to_string())?;
    Ok(load_closed(&s))
}

#[tauri::command]
pub fn kube_window_reopen_last(
    app: AppHandle,
    store: State<'_, Mutex<Store>>,
) -> Result<Option<String>, String> {
    let entry = {
        let s = store.lock().map_err(|e| e.to_string())?;
        let mut closed = load_closed(&s);
        if closed.is_empty() {
            return Ok(None);
        }
        let item = closed.remove(0);
        save_closed(&s, &closed)?;
        item
    };
    let id = new_window_id();
    let label = format!("{PREFIX}{id}");
    {
        let s = store.lock().map_err(|e| e.to_string())?;
        let mut items = load(&s)?;
        if items.len() >= MAX_WINDOWS {
            return Err("独立资源窗口已达上限，请关闭一个窗口后重试。".into());
        }
        items.insert(label.clone(), entry.snapshot.clone());
        save(&s, &items)?;
    }
    build(&app, &label, true, true)?;
    if let Some(w) = app.get_webview_window(&label) {
        let _ = w.set_title(&entry.title);
        if let (Some(x), Some(y), Some(width), Some(height)) =
            (entry.x, entry.y, entry.width, entry.height)
        {
            apply_clamped_bounds(&app, &w, x, y, width, height);
        }
    }
    Ok(Some(label))
}

#[tauri::command]
pub fn kube_window_rename(
    app: AppHandle,
    window: WebviewWindow,
    label: Option<String>,
    title: String,
) -> Result<(), String> {
    let trimmed = title.trim();
    if trimmed.is_empty() || trimmed.len() > 120 || trimmed.chars().any(char::is_control) {
        return Err("窗口标题无效（1–120 字符且不能包含控制字符）。".into());
    }
    let target_label = label.unwrap_or_else(|| window.label().to_string());
    if !workspace_label(&target_label) {
        return Err("无权重命名该窗口。".into());
    }
    let target = app
        .get_webview_window(&target_label)
        .ok_or("找不到目标窗口。")?;
    target.set_title(trimmed).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn kube_window_layouts_list(
    store: State<'_, Mutex<Store>>,
) -> Result<Vec<NamedWindowLayout>, String> {
    let s = store.lock().map_err(|e| e.to_string())?;
    Ok(load_layouts(&s))
}

#[tauri::command]
pub fn kube_window_layout_save(
    app: AppHandle,
    store: State<'_, Mutex<Store>>,
    name: String,
) -> Result<Vec<NamedWindowLayout>, String> {
    let clean = name.trim();
    if clean.is_empty() || clean.len() > 64 || clean.chars().any(char::is_control) {
        return Err("布局名称无效（1–64 字符）。".into());
    }
    let s = store.lock().map_err(|e| e.to_string())?;
    let active = load(&s)?;
    let mut slots = Vec::new();
    for (label, snapshot) in &active {
        let Some(w) = app.get_webview_window(label) else {
            continue;
        };
        let title = w.title().unwrap_or_else(|_| "Conch Kubernetes".into());
        let pos = w.outer_position().unwrap_or(tauri::PhysicalPosition::new(80, 80));
        let size = w.outer_size().unwrap_or(tauri::PhysicalSize::new(1180, 780));
        slots.push(WindowLayoutSlot {
            title,
            snapshot: snapshot.clone(),
            x: pos.x,
            y: pos.y,
            width: size.width,
            height: size.height,
        });
    }
    if slots.is_empty() {
        return Err("当前没有打开的独立 Kubernetes 子窗口，请先弹出至少一个子窗口再保存布局。".into());
    }
    let mut layouts = load_layouts(&s);
    layouts.retain(|l| l.name != clean);
    layouts.insert(
        0,
        NamedWindowLayout {
            name: clean.to_string(),
            saved_at: chrono::Utc::now().to_rfc3339(),
            windows: slots,
        },
    );
    layouts.truncate(MAX_LAYOUTS);
    save_layouts(&s, &layouts)?;
    Ok(layouts)
}

#[tauri::command]
pub fn kube_window_layout_restore(
    app: AppHandle,
    store: State<'_, Mutex<Store>>,
    name: String,
) -> Result<usize, String> {
    let layout = {
        let s = store.lock().map_err(|e| e.to_string())?;
        load_layouts(&s)
            .into_iter()
            .find(|l| l.name == name.trim())
            .ok_or_else(|| format!("找不到窗口布局「{}」。", name.trim()))?
    };
    let mut opened = 0usize;
    for slot in layout.windows.into_iter().take(MAX_WINDOWS) {
        let id = new_window_id();
        let label = format!("{PREFIX}{id}");
        {
            let s = store.lock().map_err(|e| e.to_string())?;
            let mut items = load(&s)?;
            if items.len() >= MAX_WINDOWS {
                break;
            }
            items.insert(label.clone(), slot.snapshot.clone());
            save(&s, &items)?;
        }
        if build(&app, &label, true, false).is_ok() {
            if let Some(w) = app.get_webview_window(&label) {
                let _ = w.set_title(&slot.title);
                apply_clamped_bounds(&app, &w, slot.x, slot.y, slot.width, slot.height);
            }
            opened += 1;
        }
    }
    Ok(opened)
}

#[tauri::command]
pub fn kube_window_layout_delete(
    store: State<'_, Mutex<Store>>,
    name: String,
) -> Result<Vec<NamedWindowLayout>, String> {
    let s = store.lock().map_err(|e| e.to_string())?;
    let mut layouts = load_layouts(&s);
    layouts.retain(|l| l.name != name.trim());
    save_layouts(&s, &layouts)?;
    Ok(layouts)
}
