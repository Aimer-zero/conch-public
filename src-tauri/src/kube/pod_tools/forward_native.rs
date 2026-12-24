//! Native `kube-rs` WebSocket port-forwarding with automatic Pod re-resolution & rebinding
//! for `Service` and `Deployment` targets when backing Pods restart or roll out.

use crate::kube::{
    client_pool::{is_auto_mode, record_native_request, streaming_client_for_ws},
    json, list, text, url_encode, PodRef, Scope,
};
use k8s_openapi::api::core::v1::Pod;
use kube_client::Api;
use serde_json::Value;
use std::{sync::Arc, time::Duration};
use tokio::{net::TcpListener, sync::RwLock, time::timeout};
use tokio_util::sync::CancellationToken;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TargetKind {
    Pod,
    Service,
    Deployment,
}

impl TargetKind {
    pub(super) fn parse(service: bool, target_kind: Option<&str>) -> Result<Self, String> {
        match target_kind.map(str::trim).filter(|s| !s.is_empty()) {
            Some(raw) => match raw.to_ascii_lowercase().as_str() {
                "pod" => Ok(Self::Pod),
                "service" | "svc" => Ok(Self::Service),
                "deployment" | "deploy" => Ok(Self::Deployment),
                _ => Err("不支持的端口转发目标类型（仅支持 pod、service 或 deployment）。".into()),
            },
            None => Ok(if service { Self::Service } else { Self::Pod }),
        }
    }

    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::Pod => "pod",
            Self::Service => "service",
            Self::Deployment => "deployment",
        }
    }

    pub(super) fn is_service(self) -> bool {
        matches!(self, Self::Service)
    }
}

#[derive(Debug, Clone)]
pub(super) struct NativeResolvedTarget {
    pub pod_name: String,
    pub pod_port: u16,
    pub selector: Option<String>,
    pub target_port_name: Option<String>,
}

pub(super) fn label_selector_from_map(map: &serde_json::Map<String, Value>) -> Option<String> {
    if map.is_empty() {
        return None;
    }
    let mut pairs: Vec<String> = map
        .iter()
        .filter_map(|(k, v)| v.as_str().map(|val| format!("{k}={val}")))
        .collect();
    if pairs.is_empty() {
        return None;
    }
    pairs.sort_unstable();
    Some(pairs.join(","))
}

pub(super) fn pick_ready_pod(items: &[Value]) -> Option<(String, &Value)> {
    let mut fallback: Option<(String, &Value)> = None;
    for pod in items {
        if !pod["metadata"]["deletionTimestamp"].is_null() {
            continue;
        }
        if text(&pod["status"]["phase"]) != "Running" {
            continue;
        }
        let name = text(&pod["metadata"]["name"]);
        if name.is_empty() {
            continue;
        }
        let is_ready = pod["status"]["conditions"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|c| text(&c["type"]) == "Ready" && text(&c["status"]) == "True");
        if is_ready {
            return Some((name.to_owned(), pod));
        }
        if fallback.is_none() {
            fallback = Some((name.to_owned(), pod));
        }
    }
    fallback
}

pub(super) fn resolve_named_container_port(pod: &Value, port_name: &str) -> Option<u16> {
    pod["spec"]["containers"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|c| c["ports"].as_array().into_iter().flatten())
        .find(|p| text(&p["name"]) == port_name)
        .and_then(|p| p["containerPort"].as_u64())
        .and_then(|n| u16::try_from(n).ok())
        .filter(|p| *p > 0)
}

async fn resolve_pod_by_selector(
    scope: &Scope,
    selector: &str,
    default_port: u16,
    port_name: Option<&str>,
    fingerprint: Option<u64>,
) -> Result<(String, u16), String> {
    let encoded = url_encode(selector);
    let path = scope.path(&format!("pods?labelSelector={encoded}&limit=50&resourceVersion=0"))?;
    let bytes = scope.raw_api(&path, 4 * 1024 * 1024, None, fingerprint).await?;
    let val = json(&bytes)?;
    let items = list(&val)?;
    let (pod_name, pod_val) =
        pick_ready_pod(items).ok_or_else(|| "未找到与选择器匹配的运行中 Pod。".to_string())?;
    let pod_port = match port_name {
        Some(name) => resolve_named_container_port(pod_val, name).unwrap_or(default_port),
        None => default_port,
    };
    Ok((pod_name, pod_port))
}

pub(super) async fn validate_deployment_target(scope: &Scope, target: &PodRef) -> Result<Value, String> {
    target.validate()?;
    let value = scope.get_json(&format!("apps/deployments/{}", target.name)).await?;
    if value["metadata"]["uid"] != target.uid || value["metadata"]["namespace"] != scope.namespace {
        return Err("Deployment 已被替换。".into());
    }
    if value["spec"]["selector"]["matchLabels"]
        .as_object()
        .is_none_or(|m| m.is_empty())
    {
        return Err("Deployment 缺少 matchLabels Pod 选择器，无法建立端口转发。".into());
    }
    Ok(value)
}

async fn resolve_target_for_native(
    scope: &Scope,
    target: &PodRef,
    kind: TargetKind,
    remote_port: u16,
    fingerprint: Option<u64>,
) -> Result<NativeResolvedTarget, String> {
    match kind {
        TargetKind::Pod => Ok(NativeResolvedTarget {
            pod_name: target.name.clone(),
            pod_port: remote_port,
            selector: None,
            target_port_name: None,
        }),
        TargetKind::Service => {
            let svc = scope.get_json(&format!("services/{}", target.name)).await?;
            let selector = svc["spec"]["selector"]
                .as_object()
                .and_then(label_selector_from_map)
                .ok_or("Service 缺少 Pod 选择器。")?;
            let matched_port = svc["spec"]["ports"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|p| p["port"] == remote_port && p["protocol"].as_str().unwrap_or("TCP") == "TCP");
            let (default_port, port_name) = match matched_port.map(|p| &p["targetPort"]) {
                Some(Value::Number(n)) => (
                    n.as_u64()
                        .and_then(|v| u16::try_from(v).ok())
                        .filter(|p| *p > 0)
                        .unwrap_or(remote_port),
                    None,
                ),
                Some(Value::String(name)) if !name.is_empty() => (remote_port, Some(name.clone())),
                _ => (remote_port, None),
            };
            let (pod_name, pod_port) = resolve_pod_by_selector(
                scope,
                &selector,
                default_port,
                port_name.as_deref(),
                fingerprint,
            )
            .await?;
            Ok(NativeResolvedTarget {
                pod_name,
                pod_port,
                selector: Some(selector),
                target_port_name: port_name,
            })
        }
        TargetKind::Deployment => {
            let dep = validate_deployment_target(scope, target).await?;
            let selector = dep["spec"]["selector"]["matchLabels"]
                .as_object()
                .and_then(label_selector_from_map)
                .ok_or("Deployment 缺少 matchLabels Pod 选择器。")?;
            let (pod_name, pod_port) =
                resolve_pod_by_selector(scope, &selector, remote_port, None, fingerprint).await?;
            Ok(NativeResolvedTarget {
                pod_name,
                pod_port,
                selector: Some(selector),
                target_port_name: None,
            })
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn try_start_native_forward(
    scope: Scope,
    target: PodRef,
    kind: TargetKind,
    local_port: u16,
    remote_port: u16,
    config_fingerprint: Option<u64>,
    global_cancel: CancellationToken,
) -> Result<(u16, CancellationToken, tokio::task::JoinHandle<()>), String> {
    if !is_auto_mode() {
        return Err("cli_fallback mode".into());
    }
    let client = streaming_client_for_ws(&scope, scope.config_os(), config_fingerprint).await?;
    let resolved =
        resolve_target_for_native(&scope, &target, kind, remote_port, config_fingerprint).await?;

    let api: Api<Pod> = Api::namespaced(client, &scope.namespace);
    // Probe one WebSocket portforward handshake upfront so unsupported proxies/clusters fall back cleanly.
    let probe = timeout(
        Duration::from_secs(8),
        api.portforward(&resolved.pod_name, &[resolved.pod_port]),
    )
    .await
    .map_err(|_| "kube-rs 端口转发探活超时。".to_string())?
    .map_err(|e| format!("kube-rs 端口转发探活失败：{e}"))?;
    probe.abort();
    record_native_request();

    let listener = TcpListener::bind(("127.0.0.1", local_port))
        .await
        .map_err(|e| format!("绑定本地端口 127.0.0.1:{local_port} 失败：{e}"))?;
    let bound_port = listener
        .local_addr()
        .map_err(|e| e.to_string())?
        .port();

    let local_cancel = CancellationToken::new();
    let task_cancel = local_cancel.clone();
    let active_target = Arc::new(RwLock::new((resolved.pod_name, resolved.pod_port)));
    let selector = resolved.selector;
    let target_port_name = resolved.target_port_name;

    let handle = tokio::spawn(async move {
        loop {
            let accept = tokio::select! {
                biased;
                _ = task_cancel.cancelled() => break,
                _ = global_cancel.cancelled() => break,
                res = listener.accept() => res,
            };
            let Ok((mut tcp, _)) = accept else {
                break;
            };
            let api = api.clone();
            let scope = scope.clone();
            let active_target = active_target.clone();
            let selector = selector.clone();
            let target_port_name = target_port_name.clone();
            let conn_cancel = task_cancel.clone();
            let g_cancel = global_cancel.clone();

            tokio::spawn(async move {
                let (pod_name, pod_port) = active_target.read().await.clone();
                let mut pf_res = api.portforward(&pod_name, &[pod_port]).await;
                let mut actual_port = pod_port;

                // Automatic rebind on Deployment/Service Pod restart or rolling update.
                if pf_res.is_err() {
                    if let Some(sel) = selector.as_deref() {
                        if let Ok((fresh_pod, fresh_port)) = resolve_pod_by_selector(
                            &scope,
                            sel,
                            remote_port,
                            target_port_name.as_deref(),
                            config_fingerprint,
                        )
                        .await
                        {
                            *active_target.write().await = (fresh_pod.clone(), fresh_port);
                            actual_port = fresh_port;
                            pf_res = api.portforward(&fresh_pod, &[fresh_port]).await;
                        }
                    }
                }

                let Ok(mut pf) = pf_res else {
                    return;
                };
                let Some(mut upstream) = pf.take_stream(actual_port) else {
                    pf.abort();
                    return;
                };
                tokio::select! {
                    biased;
                    _ = conn_cancel.cancelled() => {}
                    _ = g_cancel.cancelled() => {}
                    _ = tokio::io::copy_bidirectional(&mut tcp, &mut upstream) => {}
                }
                pf.abort();
            });
        }
    });

    Ok((bound_port, local_cancel, handle))
}
