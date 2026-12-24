use super::forward_native::{try_start_native_forward, validate_deployment_target, TargetKind};
use crate::kube::{
    aks, cli_command, context_name, label, launch_error, list, resources, text, CliChild, PodRef,
    Scope, PAGE,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::HashMap,
    process::Stdio,
    sync::{
        atomic::{AtomicU64, Ordering},
        Mutex,
    },
    time::Duration,
};
use tauri::State;
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    time::timeout,
};
use tokio_util::{
    sync::CancellationToken,
    task::{task_tracker::TaskTrackerToken, TaskTracker},
};

pub const FORWARD_SETTINGS_KEY: &str = "kubernetes.forwards.v1";

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ForwardInfo {
    pub(super) id: u64,
    pub(super) local_port: u16,
    pub(super) remote_port: u16,
    pub(super) context: String,
    pub(super) profile: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) connection_id: Option<String>,
    pub(super) namespace: String,
    pub(super) target: String,
    pub(super) uid: String,
    pub(super) service: bool,
    #[serde(default)]
    pub(super) active: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) target_kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) native: Option<bool>,
}

pub(super) enum ForwardBackend {
    Cli(CliChild),
    Native {
        cancel: CancellationToken,
        task: tokio::task::JoinHandle<()>,
    },
}

impl ForwardBackend {
    pub(super) fn is_alive(&mut self) -> Result<bool, std::io::Error> {
        match self {
            Self::Cli(process) => Ok(process.child.try_wait()?.is_none()),
            Self::Native { task, .. } => Ok(!task.is_finished()),
        }
    }

    pub(super) async fn kill(&mut self) -> Result<(), std::io::Error> {
        match self {
            Self::Cli(process) => process.kill().await,
            Self::Native { cancel, task } => {
                cancel.cancel();
                task.abort();
                Ok(())
            }
        }
    }

}

pub(super) struct Forward {
    info: ForwardInfo,
    pub(super) backend: ForwardBackend,
    _config_files: Option<tempfile::TempDir>,
    _task: TaskTrackerToken,
}

#[derive(Default)]
pub struct Forwards {
    pub(super) next: AtomicU64,
    pub(super) children: Mutex<HashMap<u64, Forward>>,
    pub(super) argo_ui: tokio::sync::Mutex<()>,
    pub(super) cancel: CancellationToken,
    pub(super) tasks: TaskTracker,
    pub(super) saved: Mutex<HashMap<u64, ForwardInfo>>,
    pub(super) restore_error: Option<String>,
    pub(super) actions: tokio::sync::Mutex<()>,
}

impl Forwards {
    pub(crate) fn restore(store: &crate::store::Store) -> Self {
        let mut result = Self::default();
        let read = (|| {
            let raw = store.setting_get(FORWARD_SETTINGS_KEY)?.unwrap_or_else(|| "[]".into());
            if raw.len() > 1024 * 1024 { return Err("端口转发配置超过 1 MiB。".to_string()); }
            let rows: Vec<ForwardInfo> = serde_json::from_str(&raw).map_err(|error| format!("无法读取已保存的端口转发：{error}"))?;
            let mut saved = HashMap::new();
            for mut row in rows {
                if row.id == 0 || row.id >= 9_007_199_254_740_991 || row.local_port == 0 || row.remote_port == 0
                    || !context_name(&row.context) || !label(&row.namespace)
                    || (PodRef { name: row.target.clone(), uid: row.uid.clone() }).validate().is_err()
                    || saved.contains_key(&row.id) {
                    return Err("已保存的端口转发配置无效。".into());
                }
                // Restoring a workspace never opens listeners or reconnects without a click.
                row.active = false;
                saved.insert(row.id, row);
            }
            Ok(saved)
        })();
        match read {
            Ok(saved) => {
                result.next.store(saved.keys().copied().max().unwrap_or(0), Ordering::Relaxed);
                *result.saved.get_mut().expect("new forward registry") = saved;
            }
            Err(error) => result.restore_error = Some(error),
        }
        result
    }

    pub(super) fn saved_rows(&self) -> Result<std::sync::MutexGuard<'_, HashMap<u64, ForwardInfo>>, String> {
        if let Some(error) = &self.restore_error { return Err(error.clone()); }
        self.saved.lock().map_err(|error| error.to_string())
    }

    pub(crate) fn active_count(&self) -> usize {
        self.children
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .len()
    }

    pub(super) fn save(&self, store: &crate::store::Store, id: u64, row: Option<ForwardInfo>) -> Result<(), String> {
        let mut current = self.saved_rows()?;
        let mut next = current.clone();
        if let Some(mut row) = row { row.active = false; next.insert(id, row); } else { next.remove(&id); }
        let mut rows: Vec<_> = next.values().collect();
        rows.sort_by_key(|row| row.id);
        let data = serde_json::to_string(&rows).map_err(|error| error.to_string())?;
        if data.len() > 1024 * 1024 { return Err("端口转发配置已满，请移除不用的配置。".into()); }
        store.setting_set(FORWARD_SETTINGS_KEY, &data)?;
        *current = next;
        Ok(())
    }

    pub(in crate::kube) async fn stop_changed_targets(&self, profiles: &aks::Profiles) -> Result<(), String> {
        let active: Vec<_> = {
            let guard = self.children.lock().map_err(|e| e.to_string())?;
            guard
                .values()
                .map(|entry| &entry.info)
                .filter(|forward| forward.connection_id.is_some())
                .cloned()
                .collect()
        };
        let stopped = futures_util::future::join_all(active.into_iter().map(|forward| async move {
            let scope = Scope { context: forward.context, profile: forward.profile,
                connection_id: forward.connection_id, ..Scope::default() };
            // A forward can outlive the directory entry and must check its live source.
            if let Ok(bound) = scope.bind(profiles) {
                if bound.tool_config().await.is_ok() { return Ok(()); }
            }
            stop_forward(forward.id, self).await
        })).await;
        stopped.into_iter().collect()
    }

    pub(crate) async fn shutdown(&self) {
        let children = {
            let mut active = self.children.lock().unwrap_or_else(|e| e.into_inner());
            self.tasks.close();
            self.cancel.cancel();
            std::mem::take(&mut *active)
        };
        futures_util::future::join_all(children.into_values().map(|mut forward| async move {
            let _ = forward.backend.kill().await;
        }))
        .await;
        self.tasks.wait().await;
    }

    pub(in crate::kube) async fn remove_source(
        &self,
        profile: &str,
        remove: impl FnOnce() -> Result<(), String>,
    ) -> Result<(), String> {
        let stopped = {
            let mut active = self.children.lock().map_err(|e| e.to_string())?;
            remove()?;
            active
                .extract_if(|_, entry| entry.info.profile.as_deref() == Some(profile))
                .map(|(_, entry)| entry)
                .collect::<Vec<_>>()
        };
        let mut failure = None;
        for mut entry in stopped {
            if let Err(error) = entry.backend.kill().await {
                failure = Some(format!("连接已移除，停止本地端口转发失败：{error}"));
                let mut active = self.children.lock().map_err(|e| e.to_string())?;
                if !self.cancel.is_cancelled() {
                    active.insert(entry.info.id, entry);
                }
            }
        }
        failure.map_or(Ok(()), Err)
    }
}

pub(super) fn announced_port(line: &str, remote: u16) -> Option<u16> {
    let (local, target) = line
        .strip_prefix("Forwarding from 127.0.0.1:")?
        .split_once(" -> ")?;
    (target
        .parse::<u16>()
        .ok()
        .is_some_and(|port| port > 0 && (remote == 0 || port == remote)))
    .then(|| local.parse::<u16>().ok())
    .flatten()
    .filter(|port| *port > 0)
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn start_forward(
    scope: Scope,
    target: PodRef,
    local_port: u16,
    remote_port: u16,
    forwards: &Forwards,
    service: bool,
    profiles: &aks::Profiles,
    reuse_id: Option<u64>,
) -> Result<ForwardInfo, String> {
    start_forward_with_kind(
        scope,
        target,
        local_port,
        remote_port,
        forwards,
        service,
        None,
        profiles,
        reuse_id,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn start_forward_with_kind(
    scope: Scope,
    target: PodRef,
    local_port: u16,
    remote_port: u16,
    forwards: &Forwards,
    service: bool,
    target_kind: Option<&str>,
    profiles: &aks::Profiles,
    reuse_id: Option<u64>,
) -> Result<ForwardInfo, String> {
    if remote_port == 0 || !context_name(&scope.context) {
        return Err("请选择上下文和有效的目标端口。".into());
    }
    let kind = TargetKind::parse(service, target_kind)?;
    let task = {
        let _active = forwards.children.lock().map_err(|e| e.to_string())?;
        if forwards.cancel.is_cancelled() {
            return Err("Conch 正在退出。".into());
        }
        forwards.tasks.token()
    };
    async fn service_port(scope: &Scope, target: &PodRef, port: u16) -> Result<(), String> {
        target.validate()?;
        let value = scope.get_json(&format!("services/{}", target.name)).await?;
        if value["metadata"]["uid"] != target.uid
            || value["metadata"]["namespace"] != scope.namespace
        {
            return Err("Service 已被替换。".into());
        }
        if value["spec"]["selector"]
            .as_object()
            .is_none_or(|selector| selector.is_empty())
            || !value["spec"]["ports"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|p| p["port"] == port && p["protocol"].as_str().unwrap_or("TCP") == "TCP")
        {
            return Err("请选择带 Pod 选择器的 Service 上已声明的 TCP 端口。".into());
        }
        Ok(())
    }
    let config_fingerprint = tokio::select! {
        biased;
        _ = forwards.cancel.cancelled() => return Err("Conch 正在退出。".into()),
        result = async {
            let fingerprint = scope.tool_config().await?;
            match kind {
                TargetKind::Service => service_port(&scope, &target, remote_port).await?,
                TargetKind::Deployment => {
                    validate_deployment_target(&scope, &target).await?;
                }
                TargetKind::Pod => {
                    if target.current(&scope).await?.phase != "Running" {
                        return Err("Pod 需要处于 Running 状态才能转发端口。".into());
                    }
                }
            }
            Ok::<_, String>(fingerprint)
        } => result?,
    };

    // Native kube-rs WebSocket port-forward fast path (with Deployment/Service auto-rebind),
    // falling back cleanly to `kubectl port-forward` if native WS forwarding is unavailable.
    if crate::kube::client_pool::is_auto_mode() {
        let native_attempt = tokio::select! {
            biased;
            _ = forwards.cancel.cancelled() => Err("Conch 正在退出。".into()),
            res = try_start_native_forward(
                scope.clone(),
                target.clone(),
                kind,
                local_port,
                remote_port,
                config_fingerprint,
                forwards.cancel.clone(),
            ) => res,
        };
        if let Ok((port, cancel, handle)) = native_attempt {
            let info = ForwardInfo {
                id: reuse_id.unwrap_or_else(|| forwards.next.fetch_add(1, Ordering::Relaxed) + 1),
                local_port: port,
                remote_port,
                context: scope.context.clone(),
                profile: scope.profile.clone(),
                connection_id: scope.connection_id.clone(),
                namespace: scope.namespace.clone(),
                target: target.name,
                uid: target.uid,
                service: kind.is_service(),
                active: true,
                target_kind: Some(kind.as_str().into()),
                native: Some(true),
            };
            let mut pending = Some(Forward {
                info: info.clone(),
                backend: ForwardBackend::Native {
                    cancel,
                    task: handle,
                },
                _config_files: None,
                _task: task,
            });
            let saved = (|| {
                let mut active = forwards.children.lock().map_err(|e| e.to_string())?;
                if forwards.cancel.is_cancelled() {
                    return Err("Conch 正在退出。".into());
                }
                scope.verify_source(profiles)?;
                scope.verify_tool_config(config_fingerprint)?;
                active.retain(|_, entry| entry.backend.is_alive().unwrap_or(false));
                if active.contains_key(&info.id) {
                    return Err("此端口转发已在运行。".into());
                }
                if active.len() >= 24 {
                    return Err("最多同时开启 24 条转发，请停止不用的转发。".into());
                }
                active.insert(info.id, pending.take().expect("pending native forward"));
                Ok::<_, String>(())
            })();
            if let Err(error) = saved {
                if let Some(mut forward) = pending {
                    let _ = forward.backend.kill().await;
                }
                return Err(error);
            }
            return Ok(info);
        } else if forwards.cancel.is_cancelled() {
            return Err("Conch 正在退出。".into());
        } else {
            crate::kube::client_pool::record_cli_fallback();
        }
    }

    let snapshot = scope.snapshot_config(config_fingerprint)?;
    let context = format!("--context={}", scope.context);
    let namespace = format!("--namespace={}", scope.namespace);
    let resource = format!("{}/{}", kind.as_str(), target.name);
    let port = format!(
        "{}:{remote_port}",
        if local_port == 0 {
            String::new()
        } else {
            local_port.to_string()
        }
    );
    let config = scope.command_config(&snapshot);
    let mut command = cli_command("kubectl", config)?;
    let mut process = CliChild::spawn_forward(command.args([
            &context,
            &namespace,
            "port-forward",
            "--address=127.0.0.1",
            "--pod-running-timeout=8s",
            &resource,
            &port,
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped()))
        .map_err(|error| launch_error("kubectl", error))?;
    let mut output = BufReader::new(process.child.stdout.take().expect("piped stdout")).lines();
    let mut errors = BufReader::new(process.child.stderr.take().expect("piped stderr")).lines();
    let mut last_error = String::new();
    let mut errors_open = true;
    let announce = timeout(Duration::from_secs(12), async {
        loop {
            tokio::select! {
                biased;
                line = errors.next_line(), if errors_open => match line.map_err(|e| e.to_string())? {
                    Some(line) => last_error = line.chars().take(800).collect(),
                    None => errors_open = false,
                },
                line = output.next_line() => match line.map_err(|e| e.to_string())? {
                    Some(line) => if let Some(port) = announced_port(&line, if kind.is_service() {0} else {remote_port}) {
                        return Ok(port);
                    },
                    None => return Err(if last_error.is_empty() { "端口转发未能启动。".into() } else { last_error.clone() }),
                },
            }
        }
    });
    let ready = async {
        let port = announce
            .await
            .map_err(|_| "等待端口转发超时，请检查 Pod 和端口权限。".to_string())??;
        if local_port != 0 && local_port != port {
            return Err("kubectl 返回了意外的本地端口。".into());
        }
        match kind {
            TargetKind::Service => service_port(&scope, &target, remote_port).await?,
            TargetKind::Deployment => {
                validate_deployment_target(&scope, &target).await?;
            }
            TargetKind::Pod => {
                target.current(&scope).await?;
            }
        }
        Ok(port)
    };
    let port = tokio::select! {
        biased;
        _ = forwards.cancel.cancelled() => Err("Conch 正在退出。".into()),
        result = ready => result,
    };
    let port = match port {
        Ok(port) => port,
        Err(error) => {
            let _ = process.kill().await;
            return Err(error);
        }
    };
    let info = ForwardInfo {
        id: reuse_id.unwrap_or_else(|| forwards.next.fetch_add(1, Ordering::Relaxed) + 1),
        local_port: port,
        remote_port,
        context: scope.context.clone(),
        profile: scope.profile.clone(),
        connection_id: scope.connection_id.clone(),
        namespace: scope.namespace.clone(),
        target: target.name,
        uid: target.uid,
        service: kind.is_service(),
        active: true,
        target_kind: Some(kind.as_str().into()),
        native: Some(false),
    };
    let mut pending = Some(Forward {
        info: info.clone(),
        backend: ForwardBackend::Cli(process),
        _config_files: snapshot.map(|snapshot| snapshot.directory),
        _task: task,
    });
    let saved = (|| {
        let mut active = forwards.children.lock().map_err(|e| e.to_string())?;
        if forwards.cancel.is_cancelled() {
            return Err("Conch 正在退出。".into());
        }
        // A source can be removed while kubectl is opening the connection.
        scope.verify_source(profiles)?;
        scope.verify_tool_config(config_fingerprint)?;
        active.retain(|_, entry| entry.backend.is_alive().unwrap_or(false));
        if active.contains_key(&info.id) { return Err("此端口转发已在运行。".into()); }
        if active.len() >= 24 {
            return Err("最多同时开启 24 条转发，请停止不用的转发。".into());
        }
        if !pending
            .as_mut()
            .expect("pending forward")
            .backend
            .is_alive()
            .map_err(|e| e.to_string())?
        {
            return Err("端口转发已退出，请重试。".into());
        }
        active.insert(info.id, pending.take().expect("pending forward"));
        Ok::<_, String>(())
    })();
    if let Err(error) = saved {
        if let Some(mut forward) = pending {
            let _ = forward.backend.kill().await;
        }
        return Err(error);
    }
    tokio::spawn(async move { while let Ok(Some(_)) = output.next_line().await {} });
    tokio::spawn(async move { while let Ok(Some(_)) = errors.next_line().await {} });
    Ok(info)
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn kube_port_forward(
    scope: Scope,
    target: PodRef,
    local_port: u16,
    remote_port: u16,
    service: Option<bool>,
    target_kind: Option<String>,
    profiles: State<'_, aks::Profiles>,
    forwards: State<'_, Forwards>,
    store: State<'_, Mutex<crate::store::Store>>,
) -> Result<ForwardInfo, String> {
    let _action = forwards.actions.lock().await;
    drop(forwards.saved_rows()?);
    let info = start_forward_with_kind(
        scope.bind(&profiles)?,
        target,
        local_port,
        remote_port,
        &forwards,
        service.unwrap_or(false),
        target_kind.as_deref(),
        &profiles,
        None,
    )
    .await?;
    persist_forward(&forwards, &store, info).await
}

async fn persist_forward(forwards: &Forwards, store: &Mutex<crate::store::Store>, info: ForwardInfo) -> Result<ForwardInfo, String> {
    let saved = store.lock().map_err(|error| error.to_string())
        .and_then(|store| forwards.save(&store, info.id, Some(info.clone())));
    if let Err(error) = saved {
        stop_forward(info.id, forwards).await.map_err(|stop| format!("保存配置失败：{error}；停止转发失败：{stop}"))?;
        return Err(error);
    }
    Ok(info)
}

#[tauri::command]
pub async fn kube_port_forward_restart(
    id: u64, local_port: u16, remote_port: u16,
    profiles: State<'_, aks::Profiles>, forwards: State<'_, Forwards>, store: State<'_, Mutex<crate::store::Store>>,
) -> Result<ForwardInfo, String> {
    let _action = forwards.actions.lock().await;
    if kube_port_forward_active(id, forwards.clone())? { return Err("请先停止此端口转发。".into()); }
    let row = forwards.saved_rows()?.get(&id).cloned().ok_or("端口转发配置已被移除。")?;
    let scope = Scope { context: row.context, profile: row.profile, connection_id: row.connection_id,
        namespace: row.namespace, ..Scope::default() }.bind(&profiles)?;
    let info = start_forward_with_kind(
        scope,
        PodRef { name: row.target, uid: row.uid },
        local_port,
        remote_port,
        &forwards,
        row.service,
        row.target_kind.as_deref(),
        &profiles,
        Some(id),
    )
    .await?;
    persist_forward(&forwards, &store, info).await
}

#[tauri::command]
pub async fn kube_port_forward_remove(id: u64, forwards: State<'_, Forwards>, store: State<'_, Mutex<crate::store::Store>>) -> Result<(), String> {
    let _action = forwards.actions.lock().await;
    if kube_port_forward_active(id, forwards.clone())? { return Err("请先停止此端口转发，再移除配置。".into()); }
    let store = store.lock().map_err(|error| error.to_string())?;
    forwards.save(&store, id, None)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ArgoUiService {
    pub(super) namespace: String,
    pub(super) name: String,
    pub(super) uid: String,
    pub(super) port: u16,
}

pub(super) fn argo_ui_service(value: &Value) -> Option<ArgoUiService> {
    let metadata = &value["metadata"];
    let spec = &value["spec"];
    let namespace = text(&metadata["namespace"]);
    let target = PodRef { name: text(&metadata["name"]).into(), uid: text(&metadata["uid"]).into() };
    if !label(namespace) || target.validate().is_err() || !metadata["deletionTimestamp"].is_null()
        || metadata["labels"]["app.kubernetes.io/name"] != "argocd-server"
        || spec["selector"].as_object().is_none_or(|selector| selector.is_empty())
    {
        return None;
    }
    let port = spec["ports"].as_array()?.iter().filter_map(|port| {
        if port["protocol"].as_str().unwrap_or("TCP") != "TCP" {
            return None;
        }
        let number: u16 = port["port"].as_u64()?.try_into().ok()?;
        let priority = match (text(&port["name"]), number) {
            ("https", _) => 0,
            (_, 443) => 1,
            ("http", _) => 2,
            (_, 80) => 3,
            _ => return None,
        };
        (number != 0).then_some((priority, number))
    }).min()?.1;
    Some(ArgoUiService { namespace: namespace.into(), name: target.name, uid: target.uid, port })
}

async fn argo_ui_services(scope: &Scope, namespace: &str) -> Result<Vec<ArgoUiService>, String> {
    let target = Scope { namespace: namespace.to_owned(), ..scope.clone() };
    let path = target.collection_path("/api/v1", "services")?;
    let page = target.list_pages(&format!("{path}?limit={PAGE}&labelSelector=app.kubernetes.io%2Fname%3Dargocd-server")).await?;
    if !text(&page["metadata"]["continue"]).is_empty() {
        return Err("Argo CD 服务列表未能读完，请缩小命名空间范围。".into());
    }
    let mut services: Vec<_> = list(&page)?.iter().filter_map(argo_ui_service).collect();
    services.sort_by(|a, b| (&a.namespace, &a.name).cmp(&(&b.namespace, &b.name)));
    Ok(services)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase", tag = "state")]
pub enum ArgoUi {
    Choose { services: Vec<ArgoUiService> },
    Ready { url: String },
}

pub(super) fn argo_root_path(params: &Value) -> Result<&str, String> {
    let path = text(&params["data"]["server.rootpath"]).trim_end_matches('/');
    if !path.is_empty() && (path.len() > 512 || !path.starts_with('/') || !path[1..].split('/').all(|segment| {
        !matches!(segment, "" | "." | "..") && segment.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"-._~".contains(&byte))
    })) {
        return Err("Argo CD 的 server.rootpath 无效。".into());
    }
    Ok(path)
}

pub(super) fn configured_argo_ui(config: &Value, route: &str) -> Option<String> {
    let base = text(&config["data"]["url"]).trim();
    let (scheme, address) = base.split_once("://")?;
    if !scheme.eq_ignore_ascii_case("https") || base.len() > 2048
        || base.chars().any(|c| c.is_whitespace() || c.is_control()) || base.contains('\\')
        || address.starts_with('/')
    {
        return None;
    }
    let mut url = reqwest::Url::parse(base).ok()?;
    if url.host().is_none() || !url.username().is_empty() || url.password().is_some()
        || url.query().is_some() || url.fragment().is_some()
    {
        return None;
    }
    url.path_segments_mut().ok()?.pop_if_empty().extend(route.split('/'));
    Some(url.into())
}

async fn argo_ui_origin(port: u16, root: &str) -> Result<String, String> {
    // Only probe this loopback forward. Browser certificate validation is independent.
    let client = reqwest::Client::builder().no_proxy().redirect(reqwest::redirect::Policy::none())
        .danger_accept_invalid_certs(true).timeout(Duration::from_secs(2)).build()
        .map_err(|error| error.to_string())?;
    // Argo CD redirects HTTP in TLS mode. A TLS handshake against its HTTP-only listener can close kubectl's forward.
    for protocol in ["http", "https"] {
        let origin = format!("{protocol}://127.0.0.1:{port}{root}");
        if client.get(format!("{origin}/api/version")).send().await.is_ok_and(|response| {
            response.status().is_success() && response.headers().get(reqwest::header::CONTENT_TYPE)
                .and_then(|value| value.to_str().ok()).is_some_and(|value| value.starts_with("application/json"))
        }) {
            return Ok(origin);
        }
    }
    Err("已连接转发，但无法访问 Argo CD 的版本接口。请核对服务端口和 server.rootpath。".into())
}

#[tauri::command]
pub async fn kube_argo_web_ui(
    scope: Scope,
    application: Option<PodRef>,
    selected_uid: Option<String>,
    via_forward: Option<bool>,
    profiles: State<'_, aks::Profiles>,
    forwards: State<'_, Forwards>,
) -> Result<ArgoUi, String> {
    let scope = scope.bind(&profiles)?;
    let fingerprint = scope.tool_config().await?;
    let object = match application.as_ref() {
        Some(target) => crate::kube::integrations::read_object(&scope, resources::Kind::ArgoApplications, target).await?,
        None => Value::Null,
    };
    let controller = text(&object["status"]["controllerNamespace"]);
    let preferred = if label(controller) { controller } else { &scope.namespace };
    let mut services = argo_ui_services(&scope, preferred).await?;
    if services.is_empty() && !preferred.is_empty() && !label(controller) {
        services = argo_ui_services(&scope, "").await?;
    }
    let service = if let Some(uid) = selected_uid {
        services.into_iter().find(|service| service.uid == uid)
            .ok_or("选中的 Argo CD 服务已变化，请重新选择。")?
    } else {
        match services.len() {
            0 => return Err("未找到可转发的 Argo CD Web 服务。请检查 Service 标签、命名空间和读取权限。".into()),
            1 => services.pop().expect("one Argo CD service"),
            _ => return Ok(ArgoUi::Choose { services }),
        }
    };
    let service_scope = Scope { namespace: service.namespace.clone(), ..scope.clone() };
    let path = match application {
        Some(target) if scope.namespace != service.namespace => format!("applications/{}/{}", scope.namespace, target.name),
        Some(target) => format!("applications/{}", target.name),
        None => "applications".into(),
    };
    if !via_forward.unwrap_or(false) {
        if let Some(url) = service_scope.get_json("configmaps/argocd-cm").await.ok()
            .and_then(|config| configured_argo_ui(&config, &path))
        {
            service_scope.verify_source(&profiles)?;
            service_scope.verify_tool_config(fingerprint)?;
            return Ok(ArgoUi::Ready { url });
        }
    }
    let params = service_scope.get_json("configmaps/argocd-cmd-params-cm").await.unwrap_or(Value::Null);
    let root = argo_root_path(&params)?;

    let _opening = forwards.argo_ui.lock().await;
    service_scope.verify_source(&profiles)?;
    service_scope.verify_tool_config(fingerprint)?;
    let reusable = kube_port_forwards(forwards.clone())?.into_iter().find(|entry| {
        entry.active && entry.context == scope.context && entry.profile == scope.profile && entry.connection_id == scope.connection_id
            && entry.namespace == service.namespace && entry.target == service.name && entry.uid == service.uid
            && entry.service && entry.remote_port == service.port
    });
    let reused = reusable.is_some();
    let forward = match reusable {
        Some(entry) => entry,
        None => start_forward(service_scope.clone(), PodRef { name: service.name, uid: service.uid },
            0, service.port, &forwards, true, &profiles, None).await?,
    };
    let ready = async {
        let origin = argo_ui_origin(forward.local_port, root).await?;
        service_scope.verify_source(&profiles)?;
        service_scope.verify_tool_config(fingerprint)?;
        Ok(ArgoUi::Ready { url: format!("{origin}/{path}") })
    }.await;
    if ready.is_err() && !reused {
        stop_forward(forward.id, &forwards).await?;
    }
    ready
}

#[tauri::command]
pub fn kube_port_forward_active(id: u64, forwards: State<'_, Forwards>) -> Result<bool, String> {
    let mut active = forwards.children.lock().map_err(|e| e.to_string())?;
    if let Some(entry) = active.get_mut(&id) {
        if entry.backend.is_alive().map_err(|e| e.to_string())? {
            return Ok(true);
        }
        active.remove(&id);
    }
    Ok(false)
}

#[tauri::command]
pub fn kube_port_forwards(forwards: State<'_, Forwards>) -> Result<Vec<ForwardInfo>, String> {
    let mut active = forwards.children.lock().map_err(|e| e.to_string())?;
    active.retain(|_, entry| entry.backend.is_alive().unwrap_or(false));
    let mut merged = forwards.saved_rows()?.clone();
    merged.extend(active.values().map(|entry| (entry.info.id, entry.info.clone())));
    let mut rows: Vec<_> = merged.into_values().collect();
    rows.sort_by_key(|row| row.id);
    Ok(rows)
}

pub(super) async fn stop_forward(id: u64, forwards: &Forwards) -> Result<(), String> {
    let child = forwards
        .children
        .lock()
        .map_err(|e| e.to_string())?
        .remove(&id);
    if let Some(mut entry) = child {
        if let Err(error) = entry.backend.kill().await {
            let mut active = forwards.children.lock().map_err(|e| e.to_string())?;
            if !forwards.cancel.is_cancelled() {
                active.insert(id, entry);
            }
            return Err(error.to_string());
        }
    }
    Ok(())
}

#[tauri::command]
pub async fn kube_port_forward_stop(id: u64, forwards: State<'_, Forwards>, store: State<'_, Mutex<crate::store::Store>>) -> Result<(), String> {
    let _action = forwards.actions.lock().await;
    let info = forwards.children.lock().map_err(|error| error.to_string())?.get(&id).map(|entry| entry.info.clone());
    // Argo's automatically opened forward becomes a saved configuration when explicitly stopped.
    let saved = info.map(|info| store.lock().map_err(|error| error.to_string())
        .and_then(|store| forwards.save(&store, id, Some(info)))).transpose();
    stop_forward(id, &forwards).await?;
    saved.map_err(|error| format!("转发已停止，但无法保留配置：{error}"))?;
    Ok(())
}
