use super::*;
use crate::kube::{aks, json, label, list, text, PodRef, Scope, PAGE};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::HashMap,
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};

const METRICS_CACHE_TTL: Duration = Duration::from_secs(120);
const MAX_METRICS_CACHE_ENTRIES: usize = 32;
pub(super) const METRICS_UNAVAILABLE_MSG: &str =
    "集群未安装或未就绪 Metrics Server，暂无法采集实时 CPU/内存用量。";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum MetricsApiVersion {
    V1Beta1,
    V1,
    Unavailable,
}

#[derive(Clone, Hash, PartialEq, Eq)]
struct MetricsCacheKey {
    context: String,
    connection_id: Option<String>,
    config_fingerprint: u64,
}

static METRICS_API_CACHE: OnceLock<Mutex<HashMap<MetricsCacheKey, (MetricsApiVersion, Instant)>>> =
    OnceLock::new();

fn metrics_cache() -> &'static Mutex<HashMap<MetricsCacheKey, (MetricsApiVersion, Instant)>> {
    METRICS_API_CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

pub(in crate::kube) fn clear_metrics_api_cache() {
    if let Ok(mut guard) = metrics_cache().lock() {
        guard.clear();
    }
}

fn metrics_cache_key(scope: &Scope) -> MetricsCacheKey {
    MetricsCacheKey {
        context: scope.context.clone(),
        connection_id: scope.connection_id.clone(),
        config_fingerprint: scope.config_fingerprint().unwrap_or(0),
    }
}

fn get_cached_metrics_version(key: &MetricsCacheKey) -> Option<MetricsApiVersion> {
    let mut guard = metrics_cache().lock().ok()?;
    if let Some((ver, ts)) = guard.get(key).copied() {
        if ts.elapsed() < METRICS_CACHE_TTL {
            return Some(ver);
        }
        guard.remove(key);
    }
    None
}

fn set_cached_metrics_version(key: MetricsCacheKey, ver: MetricsApiVersion) {
    if let Ok(mut guard) = metrics_cache().lock() {
        if guard.len() >= MAX_METRICS_CACHE_ENTRIES {
            if let Some(oldest) = guard
                .iter()
                .min_by_key(|(_, (_, ts))| *ts)
                .map(|(k, _)| k.clone())
            {
                guard.remove(&oldest);
            }
        }
        guard.insert(key, (ver, Instant::now()));
    }
}

fn evict_cached_metrics_version(key: &MetricsCacheKey) {
    if let Ok(mut guard) = metrics_cache().lock() {
        guard.remove(key);
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Metrics {
    pub(super) timestamp: String,
    pub(super) cpu_cores: f64,
    pub(super) memory_bytes: f64,
    pub(super) nodes: usize,
    pub(super) skipped: usize,
}

pub(in crate::kube) fn quantity(value: &str) -> Option<f64> {
    let units = [
        ("Ki", 1024_f64),
        ("Mi", 1024_f64.powi(2)),
        ("Gi", 1024_f64.powi(3)),
        ("Ti", 1024_f64.powi(4)),
        ("Pi", 1024_f64.powi(5)),
        ("Ei", 1024_f64.powi(6)),
        ("n", 1e-9),
        ("u", 1e-6),
        ("m", 1e-3),
        ("k", 1e3),
        ("M", 1e6),
        ("G", 1e9),
        ("T", 1e12),
        ("P", 1e15),
        ("E", 1e18),
    ];
    let (number, multiplier) = units
        .iter()
        .find_map(|(unit, multiplier)| value.strip_suffix(unit).map(|number| (number, *multiplier)))
        .unwrap_or((value, 1.0));
    let result = number.parse::<f64>().ok()? * multiplier;
    (result.is_finite() && result >= 0.0).then_some(result)
}

pub(super) fn project_metrics(value: &Value) -> Result<Option<Metrics>, String> {
    let rows = list(value)?;
    let mut seen = HashSet::new();
    let mut output = Metrics {
        timestamp: String::new(),
        cpu_cores: 0.0,
        memory_bytes: 0.0,
        nodes: 0,
        skipped: 0,
    };
    for row in rows {
        let name = text(&row["metadata"]["name"]);
        let timestamp = text(&row["timestamp"]);
        let values =
            quantity(text(&row["usage"]["cpu"])).zip(quantity(text(&row["usage"]["memory"])));
        if let Some((cpu, memory)) =
            values.filter(|_| !name.is_empty() && !timestamp.is_empty() && seen.insert(name))
        {
            output.cpu_cores += cpu;
            output.memory_bytes += memory;
            output.nodes += 1;
            if timestamp > output.timestamp.as_str() {
                output.timestamp = timestamp.into();
            }
        } else {
            output.skipped += 1;
        }
    }
    if !output.cpu_cores.is_finite()
        || !output.memory_bytes.is_finite()
        || (output.nodes == 0 && output.skipped > 0)
    {
        return Err("指标 API 未返回可用的 CPU 和内存样本。".into());
    }
    Ok((output.nodes > 0).then_some(output))
}

pub(super) fn not_found(error: &str) -> bool {
    let error = error.to_ascii_lowercase();
    error.contains("notfound")
        || error.contains("could not find the requested resource")
        || error.contains("(404)")
        || error.contains("404 page not found")
        || error.contains("not found")
}

fn metrics_service_unavailable(error: &str) -> bool {
    let lower = error.to_ascii_lowercase();
    lower.contains("503")
        || lower.contains("serviceunavailable")
        || lower.contains("currently unable to handle the request")
}

fn is_collection_metrics_resource(resource: &str) -> bool {
    resource == "nodes" || resource == "pods" || resource.ends_with("/pods")
}

pub(super) async fn fetch_metrics(scope: &Scope, resource: &str) -> Result<Value, String> {
    let key = metrics_cache_key(scope);
    let is_collection = is_collection_metrics_resource(resource);
    if let Some(cached) = get_cached_metrics_version(&key) {
        match cached {
            MetricsApiVersion::Unavailable => {
                return Err(
                    "Error from server (NotFound): the server could not find the requested resource"
                        .into(),
                );
            }
            MetricsApiVersion::V1Beta1 => {
                match scope
                    .get_api(&format!("/apis/metrics.k8s.io/v1beta1/{resource}"), 4 * 1024 * 1024)
                    .await
                {
                    Ok(data) => return json(&data),
                    Err(err) if is_collection && (not_found(&err) || metrics_service_unavailable(&err)) => {
                        evict_cached_metrics_version(&key);
                    }
                    Err(err) => return Err(err),
                }
            }
            MetricsApiVersion::V1 => {
                match scope
                    .get_api(&format!("/apis/metrics.k8s.io/v1/{resource}"), 4 * 1024 * 1024)
                    .await
                {
                    Ok(data) => return json(&data),
                    Err(err) if is_collection && (not_found(&err) || metrics_service_unavailable(&err)) => {
                        evict_cached_metrics_version(&key);
                    }
                    Err(err) => return Err(err),
                }
            }
        }
    }

    // Standard Kubernetes metrics-server serves v1beta1; probe v1beta1 FIRST to avoid a guaranteed 404.
    let data = match scope
        .get_api(&format!("/apis/metrics.k8s.io/v1beta1/{resource}"), 4 * 1024 * 1024)
        .await
    {
        Ok(data) => {
            set_cached_metrics_version(key, MetricsApiVersion::V1Beta1);
            data
        }
        Err(error) if not_found(&error) => {
            match scope
                .get_api(&format!("/apis/metrics.k8s.io/v1/{resource}"), 4 * 1024 * 1024)
                .await
            {
                Ok(data) => {
                    set_cached_metrics_version(key, MetricsApiVersion::V1);
                    data
                }
                Err(v1_err) => {
                    if is_collection && (not_found(&v1_err) || metrics_service_unavailable(&v1_err)) {
                        set_cached_metrics_version(key, MetricsApiVersion::Unavailable);
                    }
                    return Err(v1_err);
                }
            }
        }
        Err(error) => {
            if metrics_service_unavailable(&error) {
                set_cached_metrics_version(key, MetricsApiVersion::Unavailable);
            }
            return Err(error);
        }
    };
    json(&data)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PodUsage {
    pub(super) name: String,
    pub(super) namespace: String,
    pub(super) timestamp: String,
    pub(super) cpu_cores: f64,
    pub(super) memory_bytes: f64,
}

#[tauri::command]
pub async fn kube_pod_usage(
    scope: Scope,
    profiles: tauri::State<'_, aks::Profiles>,
) -> Result<Vec<PodUsage>, String> {
    let scope = scope.bind(&profiles)?;
    let resource = if scope.namespace.is_empty() {
        "pods".to_owned()
    } else if label(&scope.namespace) {
        format!("namespaces/{}/pods", scope.namespace)
    } else {
        return Err("请选择有效的命名空间。".into());
    };
    let value = fetch_metrics(&scope, &resource)
        .await
        .map_err(metrics_error)?;
    Ok(list(&value)?
        .iter()
        .filter_map(|item| {
            let sample = project_target_metrics(item, &TargetKind::Pod).ok()?;
            let name = text(&item["metadata"]["name"]);
            let namespace = text(&item["metadata"]["namespace"]);
            if name.is_empty()
                || !label(namespace)
                || sample.skipped != 0
                || sample.timestamp.is_empty()
            {
                return None;
            }
            Some(PodUsage {
                name: name.into(),
                namespace: namespace.into(),
                timestamp: sample.timestamp,
                cpu_cores: sample.cpu_cores,
                memory_bytes: sample.memory_bytes,
            })
        })
        .collect())
}

pub(super) async fn read_metrics(scope: Scope) -> Result<Option<Metrics>, String> {
    project_metrics(&fetch_metrics(&scope, "nodes").await?)
}

pub(super) fn metrics_error(error: String) -> String {
    let message = error.to_ascii_lowercase();
    if not_found(&error) || metrics_service_unavailable(&error) {
        METRICS_UNAVAILABLE_MSG.into()
    } else if message.contains("forbidden") {
        "当前账户没有读取此资源指标或详情的权限。".into()
    } else {
        error
    }
}

#[tauri::command]
pub async fn kube_node_metrics(
    scope: Scope,
    profiles: tauri::State<'_, aks::Profiles>,
) -> Result<Option<Metrics>, String> {
    read_metrics(scope.bind(&profiles)?)
        .await
        .map_err(metrics_error)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NodeUsage {
    pub(super) name: String,
    pub(super) timestamp: String,
    pub(super) cpu_cores: f64,
    pub(super) memory_bytes: f64,
}

pub(super) fn project_node_usage(value: &Value) -> Result<Vec<NodeUsage>, String> {
    if crate::kube::continuation(value).is_some() { return Err("节点指标列表不完整，请刷新后重试。".into()); }
    let mut seen = HashSet::new();
    Ok(list(value)?.iter().filter_map(|item| {
        let name = text(&item["metadata"]["name"]);
        let sample = project_target_metrics(item, &TargetKind::Node).ok()?;
        if name.is_empty() || chrono::DateTime::parse_from_rfc3339(&sample.timestamp).is_err() || !seen.insert(name) { return None; }
        Some(NodeUsage { name: name.into(), timestamp: sample.timestamp, cpu_cores: sample.cpu_cores, memory_bytes: sample.memory_bytes })
    }).collect())
}

#[tauri::command]
pub async fn kube_node_usage(scope: Scope, profiles: tauri::State<'_, aks::Profiles>) -> Result<Vec<NodeUsage>, String> {
    project_node_usage(&fetch_metrics(&scope.bind(&profiles)?, "nodes").await.map_err(metrics_error)?)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResourceAllocation {
    pub(super) capacity: Option<f64>,
    pub(super) allocatable: Option<f64>,
    pub(super) requests: f64,
    pub(super) limits: f64,
    pub(super) unlimited_pods: usize,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NodeAllocation {
    pub(super) timestamp: String,
    pub(super) pods: usize,
    pub(super) cpu: ResourceAllocation,
    pub(super) memory: ResourceAllocation,
}

pub(super) fn configured_quantity(value: &Value) -> Result<f64, String> {
    if value.is_null() { return Ok(0.0); }
    quantity(text(value)).ok_or_else(|| "Pod 资源配置包含无效数值，无法汇总。".into())
}

// Compare the current Pod spec, not scheduler reservations during an in-place resize.
pub(super) fn configured_pod_resource(pod: &Value, resource: &str, field: &str) -> Result<(f64, bool), String> {
    let spec = &pod["spec"];
    let containers = spec["containers"].as_array().filter(|items| !items.is_empty()).ok_or("Pod 缺少容器配置，无法汇总。")?;
    let amount = |container: &Value| configured_quantity(&container["resources"][field][resource]);
    let mut total = 0.0;
    let mut unlimited = false;
    for container in containers {
        let value = amount(container)?;
        total += value;
        unlimited |= value == 0.0;
    }
    let mut sidecars = 0.0;
    let mut init_peak: f64 = 0.0;
    for container in objects(&spec["initContainers"]) {
        let value = amount(container)?;
        unlimited |= value == 0.0;
        if container["restartPolicy"] == "Always" {
            total += value;
            sidecars += value;
            init_peak = init_peak.max(sidecars);
        } else { init_peak = init_peak.max(sidecars + value); }
    }
    total = total.max(init_peak);
    if !spec["resources"][field][resource].is_null() {
        total = configured_quantity(&spec["resources"][field][resource])?;
        unlimited = total == 0.0;
    }
    if field == "requests" || total > 0.0 { total += configured_quantity(&spec["overhead"][resource])?; }
    if !total.is_finite() { return Err("Pod 资源配置超过可计算范围。".into()); }
    Ok((total, unlimited))
}

pub(super) fn project_node_allocation(node: &Value, pods: &Value) -> Result<NodeAllocation, String> {
    if crate::kube::continuation(pods).is_some() { return Err("节点 Pod 列表不完整，暂不显示 Requests / Limits 汇总。".into()); }
    let mut seen = HashSet::new();
    let active: Vec<_> = list(pods)?.iter().filter(|pod| {
        pod["spec"]["nodeName"] == node["metadata"]["name"]
            && !matches!(text(&pod["status"]["phase"]), "Succeeded" | "Failed")
    }).collect();
    for pod in &active {
        let uid = text(&pod["metadata"]["uid"]);
        if uid.is_empty() || !seen.insert(uid) { return Err("节点 Pod 列表标识无效，请刷新后重试。".into()); }
    }
    let sum = |resource: &str| -> Result<ResourceAllocation, String> {
        let mut result = ResourceAllocation {
            capacity: quantity(text(&node["status"]["capacity"][resource])),
            allocatable: quantity(text(&node["status"]["allocatable"][resource])),
            requests: 0.0, limits: 0.0, unlimited_pods: 0,
        };
        for pod in &active {
            result.requests += configured_pod_resource(pod, resource, "requests")?.0;
            let (limits, unlimited) = configured_pod_resource(pod, resource, "limits")?;
            result.limits += limits;
            result.unlimited_pods += usize::from(unlimited);
        }
        if !result.requests.is_finite() || !result.limits.is_finite() { return Err("节点资源配置超过可计算范围。".into()); }
        Ok(result)
    };
    Ok(NodeAllocation { timestamp: chrono::Utc::now().to_rfc3339(), pods: active.len(), cpu: sum("cpu")?, memory: sum("memory")? })
}

pub(super) async fn read_node_allocation(scope: Scope, target: PodRef) -> Result<NodeAllocation, String> {
    target.validate()?;
    let path = format!("/api/v1/nodes/{}", target.name);
    let node = json(&scope.get_api(&path, 4 * 1024 * 1024).await?)?;
    require_identity(&node, &target)?;
    let field = crate::kube::url_encode(&format!("spec.nodeName={}", target.name));
    let pods = scope.list_pages(&format!("/api/v1/pods?fieldSelector={field}&limit={PAGE}")).await?;
    let current = json(&scope.get_api(&path, 4 * 1024 * 1024).await?)?;
    require_identity(&current, &target)?;
    project_node_allocation(&current, &pods)
}

#[tauri::command]
pub async fn kube_node_allocation(scope: Scope, target: PodRef, profiles: tauri::State<'_, aks::Profiles>) -> Result<NodeAllocation, String> {
    read_node_allocation(scope.bind(&profiles)?, target).await
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TargetKind {
    Node,
    Pod,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ContainerUsage {
    pub(super) name: String,
    pub(super) cpu_cores: f64,
    pub(super) memory_bytes: f64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TargetMetrics {
    pub(super) timestamp: String,
    pub(super) cpu_cores: f64,
    pub(super) memory_bytes: f64,
    pub(super) skipped: usize,
    pub(super) containers: Vec<ContainerUsage>,
}

pub(super) fn usage(value: &Value) -> Option<(f64, f64)> {
    quantity(text(&value["cpu"])).zip(quantity(text(&value["memory"])))
}

pub(super) fn project_target_metrics(value: &Value, kind: &TargetKind) -> Result<TargetMetrics, String> {
    let timestamp = text(&value["timestamp"]).into();
    let mut result = TargetMetrics {
        timestamp,
        cpu_cores: 0.0,
        memory_bytes: 0.0,
        skipped: 0,
        containers: Vec::new(),
    };
    match kind {
        TargetKind::Node => {
            (result.cpu_cores, result.memory_bytes) =
                usage(&value["usage"]).ok_or("节点指标缺少 CPU 或内存。")?;
        }
        TargetKind::Pod => {
            let mut seen = HashSet::new();
            for item in value["containers"].as_array().into_iter().flatten() {
                let name = text(&item["name"]);
                if let Some((cpu, memory)) =
                    usage(&item["usage"]).filter(|_| !name.is_empty() && seen.insert(name))
                {
                    result.cpu_cores += cpu;
                    result.memory_bytes += memory;
                    result.containers.push(ContainerUsage {
                        name: name.into(),
                        cpu_cores: cpu,
                        memory_bytes: memory,
                    });
                } else {
                    result.skipped += 1;
                }
            }
            if result.containers.is_empty()
                || !result.cpu_cores.is_finite()
                || !result.memory_bytes.is_finite()
            {
                return Err("Pod 指标缺少可用的容器数据。".into());
            }
        }
    }
    Ok(result)
}

pub(super) async fn read_target_metrics(
    scope: Scope,
    kind: TargetKind,
    target: PodRef,
) -> Result<Option<TargetMetrics>, String> {
    use chrono::DateTime;
    target
        .validate()
        .map_err(|_| "节点或 Pod 标识无效。".to_string())?;
    let (core, metric) = match kind {
        TargetKind::Node => (
            format!("/api/v1/nodes/{}", target.name),
            format!("nodes/{}", target.name),
        ),
        TargetKind::Pod => (
            scope.path(&format!("pods/{}", target.name))?,
            format!("namespaces/{}/pods/{}", scope.namespace, target.name),
        ),
    };
    let current = || async {
        let bytes = scope
            .get_api(&core, 4 * 1024 * 1024)
            .await
            .map_err(|error| {
                if not_found(&error) {
                    "资源已不存在，请刷新列表。".into()
                } else {
                    error
                }
            })?;
        json(&bytes)
    };
    let initial = current().await?;
    require_identity(&initial, &target)?;
    let value = match fetch_metrics(&scope, &metric).await {
        Ok(value) => value,
        Err(error) if not_found(&error) => return Ok(None),
        Err(error) => return Err(error),
    };
    if value["metadata"]["name"] != target.name
        || (matches!(kind, TargetKind::Pod) && value["metadata"]["namespace"] != scope.namespace)
    {
        return Err("指标 API 返回了其他资源的数据。".into());
    }
    let sampled =
        DateTime::parse_from_rfc3339(text(&value["timestamp"])).map_err(|_| "指标时间无效。")?;
    let created = DateTime::parse_from_rfc3339(text(&initial["metadata"]["creationTimestamp"]))
        .map_err(|_| "无法核对资源创建时间。")?;
    if sampled < created {
        return Ok(None);
    }
    require_identity(&current().await?, &target)?;
    project_target_metrics(&value, &kind).map(Some)
}

#[tauri::command]
pub async fn kube_target_metrics(
    scope: Scope,
    kind: TargetKind,
    target: PodRef,
    profiles: tauri::State<'_, aks::Profiles>,
) -> Result<Option<TargetMetrics>, String> {
    read_target_metrics(scope.bind(&profiles)?, kind, target)
        .await
        .map_err(metrics_error)
}
