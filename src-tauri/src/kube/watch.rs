use super::{
    aks, cli_command, context_name, deployment, json, launch_error, object_actions, pod, pod_tools, read_cap,
    resources, streams::Streams, text, url_encode, volume_attachments::ATTACHMENTS_PATH, CliChild, PodRef, Scope,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::HashMap,
    process::Stdio,
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};
use tauri::{ipc::Channel, State};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};
use tokio::sync::broadcast;
use tokio_util::sync::CancellationToken;

#[derive(Clone, Deserialize)]
#[serde(untagged)]
pub enum Resource {
    Workload(Workload),
    Other(resources::Kind),
    VolumeAttachments(VolumeAttachmentWatch),
    ServiceEndpoints(ServiceEndpointWatch),
    NodePods(NodePodWatch),
    DeploymentPods(DeploymentPodWatch),
    ObjectEvents(ObjectEventWatch),
    #[serde(skip)]
    RolloutStatus,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VolumeAttachmentWatch {
    volume_attachment: PodRef,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ServiceEndpointWatch {
    service_endpoints: PodRef,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NodePodWatch {
    node_pods: PodRef,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DeploymentPodWatch {
    deployment_pods: PodRef,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ObjectEventWatch {
    object_events: PodRef,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Workload {
    Pods,
    Deployments,
}

impl Resource {
    fn route(&self, scope: &Scope) -> Result<String, String> {
        match self {
            Self::Workload(Workload::Pods) | Self::NodePods(_) | Self::DeploymentPods(_) => scope.collection_path("/api/v1", "pods"),
            Self::Workload(Workload::Deployments) => {
                scope.collection_path("/apis/apps/v1", "deployments")
            }
            Self::Other(kind) => kind.route(scope),
            Self::VolumeAttachments(_) => Ok(ATTACHMENTS_PATH.into()),
            Self::ServiceEndpoints(_) => resources::Kind::EndpointSlices.route(scope),
            Self::ObjectEvents(_) => resources::Kind::Events.route(scope),
            Self::RolloutStatus => resources::Kind::ArgoRollouts.route(scope),
        }
    }

    fn project(&self, value: &Value) -> Result<Option<Value>, String> {
        let result = match self {
            Self::Workload(Workload::Pods) | Self::NodePods(_) => serde_json::to_value(pod(value)?),
            Self::Workload(Workload::Deployments) => serde_json::to_value(deployment(value)?),
            Self::Other(kind) => serde_json::to_value(resources::row(*kind, value)?),
            Self::ObjectEvents(_) => serde_json::to_value(resources::row(resources::Kind::Events, value)?),
            Self::VolumeAttachments(_) | Self::ServiceEndpoints(_) | Self::DeploymentPods(_) => return Ok(None),
            Self::RolloutStatus => serde_json::to_value(object_actions::rollout_status(value)),
        };
        result.map(Some).map_err(|e| e.to_string())
    }
}

const NORMAL_FLUSH_MS: u64 = 200;
const BURST_FLUSH_MS: u64 = 500;
const BURST_EVENT_THRESHOLD: usize = 32;
const SHARED_BROADCAST_CAP: usize = 128;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct WatchHubKey {
    context: String,
    connection_id: Option<String>,
    profile: Option<String>,
    route_key: String,
}

impl WatchHubKey {
    fn from_watch(scope: &Scope, path: &str) -> Self {
        // Strip the ephemeral resourceVersion parameter so concurrent panes watching the
        // same cluster/namespace/kind share one upstream HTTP/2 API Server watch stream.
        let route_key = path
            .split('&')
            .filter(|part| !part.starts_with("resourceVersion="))
            .collect::<Vec<_>>()
            .join("&");
        Self {
            context: scope.context.clone(),
            connection_id: scope.connection_id.clone(),
            profile: scope.profile.clone(),
            route_key,
        }
    }
}

struct SharedWatchEntry {
    tx: broadcast::Sender<Message>,
    subscribers: Arc<AtomicUsize>,
    connected: Arc<AtomicBool>,
    upstream_cancel: CancellationToken,
}

#[derive(Clone, Default)]
pub(crate) struct SharedWatchHub {
    entries: Arc<Mutex<HashMap<WatchHubKey, SharedWatchEntry>>>,
}

pub(crate) struct WatchSubscriptionGuard {
    hub: SharedWatchHub,
    key: WatchHubKey,
    subscribers: Arc<AtomicUsize>,
    upstream_cancel: CancellationToken,
}

impl Drop for WatchSubscriptionGuard {
    fn drop(&mut self) {
        let remaining = self.subscribers.fetch_sub(1, Ordering::AcqRel).saturating_sub(1);
        if remaining == 0 {
            self.upstream_cancel.cancel();
            if let Ok(mut map) = self.hub.entries.lock() {
                let remove = map
                    .get(&self.key)
                    .is_some_and(|entry| Arc::ptr_eq(&entry.subscribers, &self.subscribers));
                if remove {
                    map.remove(&self.key);
                }
            }
        }
    }
}

pub(crate) enum WatchRole {
    Leader {
        tx: broadcast::Sender<Message>,
        connected: Arc<AtomicBool>,
        upstream_cancel: CancellationToken,
        guard: WatchSubscriptionGuard,
    },
    Follower {
        rx: broadcast::Receiver<Message>,
        connected: Arc<AtomicBool>,
        guard: WatchSubscriptionGuard,
    },
}

impl SharedWatchHub {
    pub(crate) fn join_or_lead(&self, key: WatchHubKey) -> WatchRole {
        let mut map = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(existing) = map.get(&key) {
            if !existing.upstream_cancel.is_cancelled()
                && existing.subscribers.load(Ordering::Acquire) > 0
            {
                existing.subscribers.fetch_add(1, Ordering::AcqRel);
                let rx = existing.tx.subscribe();
                let connected = existing.connected.clone();
                let guard = WatchSubscriptionGuard {
                    hub: self.clone(),
                    key,
                    subscribers: existing.subscribers.clone(),
                    upstream_cancel: existing.upstream_cancel.clone(),
                };
                return WatchRole::Follower {
                    rx,
                    connected,
                    guard,
                };
            }
        }
        let (tx, _rx) = broadcast::channel(SHARED_BROADCAST_CAP);
        let subscribers = Arc::new(AtomicUsize::new(1));
        let connected = Arc::new(AtomicBool::new(false));
        let upstream_cancel = CancellationToken::new();
        map.insert(
            key.clone(),
            SharedWatchEntry {
                tx: tx.clone(),
                subscribers: subscribers.clone(),
                connected: connected.clone(),
                upstream_cancel: upstream_cancel.clone(),
            },
        );
        let guard = WatchSubscriptionGuard {
            hub: self.clone(),
            key,
            subscribers,
            upstream_cancel: upstream_cancel.clone(),
        };
        WatchRole::Leader {
            tx,
            connected,
            upstream_cancel,
            guard,
        }
    }

    fn clear_entry(&self, key: &WatchHubKey, subscribers: &Arc<AtomicUsize>) {
        if let Ok(mut map) = self.entries.lock() {
            let matches = map
                .get(key)
                .is_some_and(|entry| Arc::ptr_eq(&entry.subscribers, subscribers));
            if matches {
                map.remove(key);
            }
        }
    }

    pub(crate) fn shutdown(&self) {
        if let Ok(mut map) = self.entries.lock() {
            for (_, entry) in map.drain() {
                entry.upstream_cancel.cancel();
            }
        }
    }
}

/// Adaptive coalescing buffer that deduplicates rapid MODIFIED events per UID and
/// widens the flush window from 200ms to 500ms during large-cluster event bursts.
pub(crate) struct BatchCoalescer {
    changes: HashMap<String, Change>,
    bytes: usize,
    events_in_window: usize,
    burst_mode: bool,
}

impl BatchCoalescer {
    pub(crate) fn new() -> Self {
        Self {
            changes: HashMap::new(),
            bytes: 0,
            events_in_window: 0,
            burst_mode: false,
        }
    }

    pub(crate) fn push(&mut self, mut change: Change, raw_bytes: usize) {
        self.bytes += raw_bytes;
        self.events_in_window += 1;
        if self.events_in_window >= BURST_EVENT_THRESHOLD {
            self.burst_mode = true;
        }
        if change.item.is_some() {
            change.added |= self
                .changes
                .get(&change.uid)
                .is_some_and(|prior| prior.added);
        } else {
            change.added = false;
        }
        self.changes.insert(change.uid.clone(), change);
    }

    pub(crate) fn should_flush_immediately(&self, immediate_resource: bool) -> bool {
        immediate_resource || self.changes.len() >= 64 || self.bytes >= 1024 * 1024
    }

    pub(crate) fn flush_interval(&self) -> Duration {
        if self.burst_mode {
            Duration::from_millis(BURST_FLUSH_MS)
        } else {
            Duration::from_millis(NORMAL_FLUSH_MS)
        }
    }

    pub(crate) fn drain(&mut self) -> Vec<Change> {
        self.burst_mode = self.events_in_window >= BURST_EVENT_THRESHOLD;
        self.events_in_window = 0;
        self.bytes = 0;
        self.changes.drain().map(|(_, v)| v).collect()
    }
}

#[derive(Clone, Default)]
pub struct Watches {
    streams: Streams,
    hub: SharedWatchHub,
}

impl Watches {
    pub(crate) fn stop_window(&self, prefix: &str) {
        self.streams.stop_window(prefix);
    }

    pub(crate) async fn shutdown(&self) {
        self.hub.shutdown();
        self.streams.shutdown().await;
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Change {
    uid: String,
    item: Option<Value>,
    added: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum Message {
    Connected,
    Batch {
        changes: Vec<Change>,
        version: String,
    },
    End {
        version: String,
        expired: bool,
        denied: bool,
        error: Option<String>,
    },
}

pub(super) fn valid_version(value: &str) -> bool {
    !value.is_empty() && value.len() <= 256 && !value.chars().any(char::is_control)
}

fn watch_error_status(error: Option<&str>) -> (bool, bool) {
    let lower = error.unwrap_or("").to_ascii_lowercase();
    let expired = lower.starts_with("watch 410 ·") || lower.starts_with("error from server (expired):")
        || lower.starts_with("error from server (gone):") || lower.contains("too old resource version");
    let denied = lower.starts_with("watch 403 ·") || lower.starts_with("watch 401 ·")
        || lower.starts_with("error from server (forbidden):") || lower.starts_with("error from server (unauthorized):")
        || lower.starts_with("error: you must be logged in to the server");
    (expired, denied)
}

fn decode(kind: &Resource, event: &Value, version: &mut String) -> Result<Option<Change>, String> {
    let event_type = text(&event["type"]);
    let object = &event["object"];
    if event_type == "ERROR" {
        return Err(format!(
            "Watch {} · {}",
            object["code"],
            text(&object["message"])
                .chars()
                .take(400)
                .collect::<String>()
        ));
    }
    let next = text(&object["metadata"]["resourceVersion"]);
    if !valid_version(next) {
        return Err("Watch 缺少资源版本。".into());
    }
    let item = match event_type {
        "BOOKMARK" => {
            *version = next.into();
            return Ok(None);
        }
        "DELETED" => None,
        "ADDED" | "MODIFIED" => kind.project(object)?,
        _ => return Err("Watch 返回了未知事件。".into()),
    };
    let uid = text(&object["metadata"]["uid"]);
    if uid.is_empty() || uid.len() > 128 {
        return Err("Watch 缺少资源标识。".into());
    }
    *version = next.into();
    if let Resource::VolumeAttachments(watch) = kind {
        if object["spec"]["source"]["persistentVolumeName"] != watch.volume_attachment.name {
            return Ok(None);
        }
    }
    if let Resource::ServiceEndpoints(watch) = kind {
        if object["metadata"]["labels"][pod_tools::ENDPOINT_SERVICE_LABEL] != watch.service_endpoints.name {
            return Ok(None);
        }
    }
    if let Resource::NodePods(watch) = kind {
        if object["spec"]["nodeName"] != watch.node_pods.name {
            return Ok(None);
        }
    }
    if let Resource::ObjectEvents(watch) = kind {
        if object["involvedObject"]["uid"] != watch.object_events.uid {
            return Ok(None);
        }
    }
    Ok(Some(Change {
        uid: uid.into(),
        item,
        added: event_type == "ADDED",
    }))
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn kube_watch_start(
    id: String,
    scope: Scope,
    resource: Resource,
    version: String,
    target: Option<PodRef>,
    channel: Channel<Message>,
    profiles: State<'_, aks::Profiles>,
    watches: State<'_, Watches>,
) -> Result<(), String> {
    if !id.starts_with("watch-")
        || id.len() > 64
        || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        || !context_name(&scope.context)
        || !valid_version(&version)
    {
        return Err("实时订阅标识无效。".into());
    }
    let scope = scope.bind(&profiles)?;
    let resource = if let Some(target) = &target {
        if !matches!(resource, Resource::Other(resources::Kind::ArgoRollouts))
            || scope.namespace.is_empty()
            || target.validate().is_err()
        {
            return Err("请选择有效命名空间中的 Rollout 继续跟踪。".into());
        }
        Resource::RolloutStatus
    } else {
        resource
    };
    if let Resource::VolumeAttachments(watch) = &resource {
        let volume = &watch.volume_attachment;
        volume.validate().map_err(|_| "PV 标识无效，请刷新后重试。".to_owned())?;
        object_actions::read_object(&scope, &format!("/api/v1/persistentvolumes/{}", volume.name),
            &volume.name, Some(&volume.uid), "").await?;
    }
    if let Resource::ServiceEndpoints(watch) = &resource {
        pod_tools::check_endpoint_service(&scope, &watch.service_endpoints).await?;
    }
    if let Resource::NodePods(watch) = &resource {
        pod_tools::check_node(&scope, &watch.node_pods).await?;
    }
    if let Resource::ObjectEvents(watch) = &resource {
        watch.object_events.validate().map_err(|_| "事件对象标识无效，请刷新后重试。".to_owned())?;
    }
    let route = match &resource {
        Resource::Other(kind) => kind.resolved_route(&scope).await?,
        _ => resource.route(&scope)?,
    };
    let mut path = format!(
        "{route}?watch=true&allowWatchBookmarks=true&timeoutSeconds=70&resourceVersion={}",
        url_encode(&version)
    );
    if let Resource::Other(kind) = &resource {
        path.push_str(&kind.argo_secret_query());
    }
    if let Resource::ServiceEndpoints(watch) = &resource {
        path.push_str("&labelSelector=");
        path.push_str(&pod_tools::service_endpoint_selector(&watch.service_endpoints.name));
    }
    if let Resource::NodePods(watch) = &resource {
        path.push_str("&fieldSelector=spec.nodeName%3D");
        path.push_str(&url_encode(&watch.node_pods.name));
    }
    if let Resource::DeploymentPods(watch) = &resource {
        let selector = super::read_deployment_selector(&scope, &watch.deployment_pods).await?
            .ok_or("Deployment 缺少有效的 Pod 选择器，请刷新后重试。")?;
        path.push_str("&labelSelector=");
        path.push_str(&selector);
    }
    if let Resource::ObjectEvents(watch) = &resource {
        path.push_str("&fieldSelector=involvedObject.uid%3D");
        path.push_str(&url_encode(&watch.object_events.uid));
    }
    if let Some(target) = target {
        path.push_str("&fieldSelector=metadata.name%3D");
        path.push_str(&url_encode(&target.name));
    }
    let stream = watches.streams.register(id, 64, "实时订阅已存在或达到上限。")?;
    let shareable = !matches!(resource, Resource::RolloutStatus);
    if !shareable {
        tokio::spawn(async move {
            let mut version = version;
            let sink = WatchSink::Direct(&channel);
            let result = run(
                scope,
                resource,
                &path,
                &sink,
                &mut version,
                &stream.cancel,
            )
            .await;
            let cancelled = stream.cancel.is_cancelled();
            drop(stream);
            if !cancelled {
                let error = result.err();
                let (expired, denied) = watch_error_status(error.as_deref());
                let _ = channel.send(Message::End {
                    version,
                    expired,
                    denied,
                    error,
                });
            }
        });
        return Ok(());
    }

    let hub = watches.hub.clone();
    let hub_key = WatchHubKey::from_watch(&scope, &path);
    match hub.join_or_lead(hub_key.clone()) {
        WatchRole::Leader {
            tx,
            connected,
            upstream_cancel,
            guard,
        } => {
            let rx = tx.subscribe();
            let hub_cleanup = hub.clone();
            let key_cleanup = hub_key;
            let subscribers_ref = guard.subscribers.clone();
            let tx_upstream = tx.clone();
            let connected_upstream = connected.clone();
            let cancel_upstream = upstream_cancel.clone();
            let initial_version = version.clone();
            tokio::spawn(async move {
                let mut upstream_version = initial_version;
                let sink = WatchSink::Shared(&tx_upstream, &connected_upstream);
                let result = run(
                    scope,
                    resource,
                    &path,
                    &sink,
                    &mut upstream_version,
                    &cancel_upstream,
                )
                .await;
                hub_cleanup.clear_entry(&key_cleanup, &subscribers_ref);
                if !cancel_upstream.is_cancelled() {
                    let error = result.err();
                    let (expired, denied) = watch_error_status(error.as_deref());
                    let _ = tx_upstream.send(Message::End {
                        version: upstream_version,
                        expired,
                        denied,
                        error,
                    });
                }
            });
            tokio::spawn(async move {
                forward_shared_watch(rx, connected, channel, stream, guard, version).await;
            });
        }
        WatchRole::Follower {
            rx,
            connected,
            guard,
        } => {
            tokio::spawn(async move {
                forward_shared_watch(rx, connected, channel, stream, guard, version).await;
            });
        }
    }
    Ok(())
}

async fn forward_shared_watch(
    mut rx: broadcast::Receiver<Message>,
    connected: Arc<AtomicBool>,
    channel: Channel<Message>,
    stream: super::streams::Stream,
    guard: WatchSubscriptionGuard,
    mut last_version: String,
) {
    let mut sent_connected = false;
    if connected.load(Ordering::Acquire) {
        if channel.send(Message::Connected).is_err() {
            drop(guard);
            drop(stream);
            return;
        }
        sent_connected = true;
    }
    loop {
        tokio::select! {
            biased;
            _ = stream.cancel.cancelled() => break,
            recv = rx.recv() => match recv {
                Ok(Message::Connected) => {
                    if !sent_connected {
                        sent_connected = true;
                        if channel.send(Message::Connected).is_err() {
                            break;
                        }
                    }
                }
                Ok(Message::Batch { changes, version }) => {
                    last_version = version.clone();
                    if channel.send(Message::Batch { changes, version }).is_err() {
                        break;
                    }
                }
                Ok(end @ Message::End { .. }) => {
                    let _ = channel.send(end);
                    break;
                }
                Err(broadcast::error::RecvError::Lagged(_)) => {
                    let _ = channel.send(Message::End {
                        version: last_version,
                        expired: true,
                        denied: false,
                        error: Some("Watch 410 · 实时事件洪峰超出订阅缓冲，正在自动重建同步。".into()),
                    });
                    break;
                }
                Err(broadcast::error::RecvError::Closed) => break,
            }
        }
    }
    drop(guard);
    drop(stream);
}

/// Direct message sink for watch NDJSON streams, avoiding JSON serialize -> deserialize -> serialize
/// roundtrips when fanning out through `SharedWatchHub`.
enum WatchSink<'a> {
    #[allow(dead_code)]
    Direct(&'a Channel<Message>),
    Shared(&'a broadcast::Sender<Message>, &'a AtomicBool),
}

impl WatchSink<'_> {
    fn send(&self, msg: Message) -> Result<(), String> {
        match self {
            WatchSink::Direct(ch) => ch.send(msg).map_err(|e| e.to_string()),
            WatchSink::Shared(tx, connected) => {
                if matches!(msg, Message::Connected) {
                    connected.store(true, Ordering::Release);
                }
                let _ = tx.send(msg);
                Ok(())
            }
        }
    }
}

async fn read_watch_ndjson<R: tokio::io::AsyncBufRead + Unpin>(
    output: &mut R,
    resource: &Resource,
    channel: &WatchSink<'_>,
    version: &mut String,
) -> Result<(), String> {
    let mut connected = false;
    let mut line = Vec::new();
    let mut cursor = version.clone();
    let mut coalescer = BatchCoalescer::new();
    let mut stream_err: Option<String> = None;
    let immediate_resource = matches!(resource, Resource::RolloutStatus);
    let mut flush_deadline = tokio::time::Instant::now() + coalescer.flush_interval();
    loop {
        let mut bounded = (&mut *output).take((8 * 1024 * 1024 + 1 - line.len()) as u64);
        let flush = tokio::select! {
            n = bounded.read_until(b'\n', &mut line) => {
                let n = match n {
                    Ok(n) => n,
                    Err(e) => {
                        stream_err = Some(e.to_string());
                        break;
                    }
                };
                if line.len() > 8 * 1024 * 1024 {
                    stream_err = Some("Watch 410 · 单条事件超出大小限制，需要重新读取。".into());
                    break;
                }
                // A transport break can leave an incomplete JSON record on the stream.
                if n == 0 || line.last() != Some(&b'\n') {
                    if !line.iter().all(|b| b.is_ascii_whitespace()) {
                        stream_err = Some("Watch 连接中断，收到不完整的事件帧。".into());
                    }
                    break;
                }
                if !line.iter().all(|b| b.is_ascii_whitespace()) {
                    let raw_len = line.len();
                    let event = match json(&line) {
                        Ok(ev) => ev,
                        Err(e) => {
                            stream_err = Some(format!("Watch 410 · {e}"));
                            break;
                        }
                    };
                    match decode(resource, &event, &mut cursor) {
                        Ok(Some(change)) => {
                            coalescer.push(change, raw_len);
                        }
                        Ok(None) => {}
                        Err(e) => {
                            stream_err = Some(e);
                            break;
                        }
                    }
                    if !connected {
                        channel.send(Message::Connected)?;
                        connected = true;
                    }
                }
                line.clear();
                coalescer.should_flush_immediately(immediate_resource)
            }
            _ = tokio::time::sleep_until(flush_deadline) => {
                flush_deadline = tokio::time::Instant::now() + coalescer.flush_interval();
                true
            }
        };
        if flush && cursor != *version {
            channel.send(Message::Batch {
                changes: coalescer.drain(),
                version: cursor.clone(),
            })?;
            *version = cursor.clone();
            flush_deadline = tokio::time::Instant::now() + coalescer.flush_interval();
        }
    }
    if cursor != *version {
        channel.send(Message::Batch {
            changes: coalescer.drain(),
            version: cursor.clone(),
        })?;
        *version = cursor;
    }
    if let Some(err) = stream_err {
        return Err(err);
    }
    Ok(())
}

async fn run(
    scope: Scope,
    resource: Resource,
    path: &str,
    channel: &WatchSink<'_>,
    version: &mut String,
    cancel: &CancellationToken,
) -> Result<(), String> {
    if cancel.is_cancelled() {
        return Ok(());
    }
    let config_fingerprint = tokio::select! {
        biased;
        _ = cancel.cancelled() => return Ok(()),
        result = scope.tool_config() => result?,
    };
    scope.verify_tool_config(config_fingerprint)?;

    // Hybrid kube-rs fast path: stream watch directly over HTTP/2 without spawning a persistent kubectl child
    // or materializing a temporary kubeconfig snapshot on disk.
    if super::client_pool::is_auto_mode() {
        let open_res = tokio::select! {
            biased;
            _ = cancel.cancelled() => return Ok(()),
            res = super::client_pool::open_stream(&scope, scope.config_os(), path, config_fingerprint) => res,
        };
        match open_res {
            Ok(resp) => {
                let status = resp.status();
                if status.is_success() {
                    use futures_util::TryStreamExt;
                    let data_stream = http_body_util::BodyDataStream::new(resp.into_body())
                        .map_err(|e| std::io::Error::other(e.to_string()));
                    let mut reader = BufReader::new(tokio_util::io::StreamReader::new(data_stream));
                    let wait = tokio::time::timeout(
                        Duration::from_secs(85),
                        read_watch_ndjson(&mut reader, &resource, channel, version),
                    );
                    let outcome = tokio::select! {
                        biased;
                        _ = cancel.cancelled() => return Ok(()),
                        res = wait => res,
                    };
                    return outcome.map_err(|_| "Watch 连接超时。".to_string())?;
                } else {
                    use http_body_util::BodyExt;
                    let mut body = resp.into_body();
                    let mut err_buf = Vec::new();
                    let collect = tokio::time::timeout(Duration::from_secs(5), async {
                        while let Some(Ok(frame)) = body.frame().await {
                            if let Some(chunk) = frame.data_ref() {
                                let take = (16 * 1024usize).saturating_sub(err_buf.len());
                                err_buf.extend_from_slice(&chunk[..chunk.len().min(take)]);
                                if err_buf.len() >= 16 * 1024 {
                                    break;
                                }
                            }
                        }
                    });
                    tokio::select! {
                        biased;
                        _ = cancel.cancelled() => return Ok(()),
                        _ = collect => {}
                    }
                    let detail: String = String::from_utf8_lossy(&err_buf)
                        .trim()
                        .chars()
                        .take(400)
                        .collect();
                    return Err(format!("Watch {} · {detail}", status.as_u16()));
                }
            }
            Err(_) => {
                if cancel.is_cancelled() {
                    return Ok(());
                }
                super::client_pool::record_cli_fallback();
            }
        }
    }

    if cancel.is_cancelled() {
        return Ok(());
    }
    let snapshot = scope.snapshot_config(config_fingerprint)?;
    let config = scope.command_config(&snapshot);
    let mut process = CliChild::spawn(cli_command("kubectl", config)?
        .args([
            format!("--context={}", scope.context),
            "--request-timeout=80s".into(),
            "get".into(),
            format!("--raw={path}"),
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped()))
        .map_err(|e| launch_error("kubectl", e))?;
    let mut output = BufReader::new(process.child.stdout.take().expect("watch stdout"));
    let stderr = process.child.stderr.take().expect("watch stderr");
    let read = read_watch_ndjson(&mut output, &resource, channel, version);
    let wait = tokio::time::timeout(Duration::from_secs(85), async {
        let ((), errors) = tokio::try_join!(read, async {
            read_cap(stderr, 16 * 1024).await.map_err(|e| e.to_string())
        })?;
        let status = process.child.wait().await.map_err(|e| e.to_string())?;
        Ok::<_, String>((status, errors))
    });
    let result = tokio::select! {
        biased;
        _ = cancel.cancelled() => None,
        result = wait => Some(result),
    };
    let _ = process.kill().await;
    let Some(result) = result else {
        return Ok(());
    };
    let (status, errors) = result.map_err(|_| "Watch 连接超时。".to_string())??;
    if status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&errors)
            .trim()
            .chars()
            .take(600)
            .collect())
    }
}

#[tauri::command]
pub fn kube_watch_stop(id: String, watches: State<'_, Watches>) -> Result<(), String> {
    watches.streams.stop(&id)
}
