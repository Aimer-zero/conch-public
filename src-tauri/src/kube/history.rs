use super::{aks, json, label, list, log_time, text, url_encode, LogWindow, PodRef, Scope};
use chrono::DateTime;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use tauri::State;

#[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum HistoryTarget {
    Node,
    Pod,
    Deployment,
    StatefulSet,
    DaemonSet,
    Pvc,
    Ingress,
}
impl HistoryTarget {
    fn workload(self) -> Option<(&'static str, &'static str)> {
        match self {
            Self::Deployment => Some(("deployments", "Deployment")),
            Self::StatefulSet => Some(("statefulsets", "StatefulSet")),
            Self::DaemonSet => Some(("daemonsets", "DaemonSet")),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Deserialize)]
pub enum Range {
    #[serde(rename = "15m")]
    Minutes15,
    #[serde(rename = "1h")]
    Hour,
    #[serde(rename = "6h")]
    Hours6,
    #[serde(rename = "24h")]
    Day,
    #[serde(rename = "7d")]
    Week,
    #[serde(rename = "30d")]
    Month,
}
impl Range {
    pub(super) fn window(self) -> (i64, i64) {
        match self {
            Self::Minutes15 => (900, 15),
            Self::Hour => (3600, 30),
            Self::Hours6 => (21600, 120),
            Self::Day => (86400, 300),
            Self::Week => (604800, 1800),
            Self::Month => (2592000, 7200),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Source {
    pub(crate) namespace: String,
    pub(crate) name: String,
    pub(crate) port: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) path_prefix: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) provider: Option<String>,
}
impl Source {
    pub(crate) fn valid_path_prefix(prefix: &str) -> bool {
        let p = prefix.trim();
        !p.is_empty()
            && p.len() <= 128
            && p.starts_with('/')
            && !p.contains("..")
            && !p.contains("//")
            && p.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"/_.-:".contains(&b))
    }

    pub(crate) fn valid(&self) -> bool {
        label(&self.namespace)
            && label(&self.name)
            && self.port > 0
            && self
                .path_prefix
                .as_deref()
                .is_none_or(Self::valid_path_prefix)
    }

    pub(crate) fn proxy_endpoint(&self, endpoint: &str) -> String {
        let clean_ep = endpoint.trim_start_matches('/');
        if clean_ep.starts_with("select/") {
            return clean_ep.to_string();
        }
        if let Some(prefix) = self.path_prefix.as_deref().map(str::trim).filter(|p| !p.is_empty()) {
            let trimmed = prefix.trim_matches('/');
            if !trimmed.is_empty() {
                return format!("{trimmed}/{clean_ep}");
            }
        }
        clean_ep.to_string()
    }

    fn has_no_endpoints(&self, error: &str) -> bool {
        let detail = error.trim().strip_prefix("Error from server (ServiceUnavailable): ")
            .or_else(|| error.trim().strip_prefix("Error from server (503): "));
        detail.is_some_and(|message| message == format!("no endpoints available for service \"{}:{}\"", self.name, self.port))
    }
}

fn candidate(service: &Value) -> Option<(u8, Source)> {
    let meta = &service["metadata"];
    let ns = text(&meta["namespace"]);
    let name = text(&meta["name"]);
    let component = text(&meta["labels"]["app.kubernetes.io/name"]);
    let lower = name.to_ascii_lowercase();
    let comp_lower = component.to_ascii_lowercase();

    if ["alertmanager", "exporter", "operator", "adapter", "webhook", "agent"]
        .iter()
        .any(|suffix| lower.ends_with(suffix))
    {
        return None;
    }

    let is_prometheus = lower.contains("prometheus") || comp_lower == "prometheus" || lower == "lens-metrics";
    let is_thanos = lower.contains("thanos-query") || lower.contains("thanos-querier") || comp_lower == "thanos-query";
    let is_mimir = lower.contains("mimir-query-frontend") || lower.contains("mimir-gateway") || lower.contains("cortex-query-frontend");
    let is_vmselect = lower.contains("vmselect") || comp_lower == "vmselect";
    let is_victoria = !is_vmselect
        && ["victoria-metrics", "victoriametrics", "vmsingle"]
            .iter()
            .any(|alias| lower.contains(alias) || comp_lower == *alias);

    if !is_prometheus && !is_thanos && !is_mimir && !is_victoria && !is_vmselect {
        return None;
    }

    let ports = service["spec"]["ports"].as_array()?;
    let http = |port: &&Value| matches!(text(&port["protocol"]), "" | "TCP");
    let preferred_ports: &[u64] = if is_prometheus {
        &[9090]
    } else if is_thanos {
        &[9090, 10902, 9091]
    } else if is_mimir {
        &[8080, 9009, 80]
    } else if is_vmselect {
        &[8481]
    } else {
        &[8428]
    };

    let port = preferred_ports
        .iter()
        .find_map(|p| ports.iter().filter(http).find(|entry| entry["port"] == *p))
        .or_else(|| {
            ports.iter().filter(http).find(|entry| {
                matches!(
                    text(&entry["name"]),
                    "web" | "http" | "http-web" | "http-metrics" | "metrics"
                )
            })
        })?;

    let (provider, path_prefix, rank) = if is_prometheus {
        let r = if name == "prometheus-operated" {
            0
        } else if port["port"] == 9090 {
            1
        } else {
            2
        };
        ("prometheus", None, r)
    } else if is_thanos {
        let prov = if ns == "openshift-monitoring" { "openshift" } else { "thanos" };
        (prov, None, 2)
    } else if is_mimir {
        let prov = if lower.contains("cortex") { "cortex" } else { "mimir" };
        (prov, Some("/prometheus".to_string()), 3)
    } else if is_victoria {
        ("victoria-metrics", None, 3)
    } else {
        ("vmselect", Some("/select/0/prometheus".to_string()), 4)
    };

    let source = Source {
        namespace: ns.into(),
        name: name.into(),
        port: port["port"].as_u64()?.try_into().ok()?,
        path_prefix,
        provider: Some(provider.into()),
    };
    source.valid().then_some((rank, source))
}

pub(super) async fn service_sources(
    scope: &Scope,
    candidate: fn(&Value) -> Option<(u8, Source)>,
) -> Result<Vec<Source>, String> {
    let route = format!("/api/v1/services?limit={}", super::PAGE);
    let mut candidates = match scope.list_pages(&route).await {
        Ok(data) => list(&data)?
            .iter()
            .filter_map(candidate)
            .collect::<Vec<_>>(),
        Err(err) if !scope.namespace.is_empty() => {
            let route =
                scope.collection_path("/api/v1", &format!("services?limit={}", super::PAGE))?;
            match scope.list_pages(&route).await {
                Ok(data) => list(&data)?.iter().filter_map(candidate).collect(),
                Err(_) => return Err(err),
            }
        }
        Err(err) => return Err(err),
    };
    candidates.sort_by(|(a, lhs), (b, rhs)| {
        (a, &lhs.namespace, &lhs.name).cmp(&(b, &rhs.namespace, &rhs.name))
    });
    Ok(candidates.into_iter().map(|(_, source)| source).collect())
}

#[tauri::command]
pub async fn kube_metric_sources(
    scope: Scope,
    profiles: State<'_, aks::Profiles>,
) -> Result<Vec<Source>, String> {
    service_sources(&scope.bind(&profiles)?, candidate).await
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct History {
    start: i64,
    end: i64,
    step: i64,
    cpu: Vec<(i64, f64)>,
    memory: Vec<(i64, f64)>,
    references: BTreeMap<String, Vec<(i64, f64)>>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    diagnostics: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    cpu_sources: Option<BTreeMap<String, Vec<(i64, f64)>>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    memory_sources: Option<BTreeMap<String, Vec<(i64, f64)>>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    archived_pod_uid: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    sampled_service: Option<String>,
    #[serde(rename = "networkReceive")]
    network_receive: Vec<(i64, f64)>,
    #[serde(rename = "networkTransmit")]
    network_transmit: Vec<(i64, f64)>,
    #[serde(rename = "diskRead")]
    disk_read: Vec<(i64, f64)>,
    #[serde(rename = "diskWrite")]
    disk_write: Vec<(i64, f64)>,
}

pub(super) fn series(value: &Value, start: i64, end: i64) -> Result<Vec<(i64, f64)>, String> {
    if value["status"] != "success" || value["data"]["resultType"] != "matrix" {
        return Err("指标服务未返回区间指标。".into());
    }
    let result = value["data"]["result"]
        .as_array()
        .ok_or("指标服务返回了无效序列。")?;
    if result.len() > 1 {
        return Err("指标服务返回了多个目标序列。".into());
    }
    let Some(item) = result.first() else {
        return Ok(Vec::new());
    };
    sample_points(item, start, end)
}

pub(super) fn sample_points(item: &Value, start: i64, end: i64) -> Result<Vec<(i64, f64)>, String> {
    let points = item["values"]
        .as_array()
        .ok_or("指标服务返回了无效样本。")?;
    if points.len() > 400 {
        return Err("样本数超出预期范围。".into());
    }
    let mut data: Vec<_> = points
        .iter()
        .filter_map(|pair| {
            let t = pair[0].as_i64()?;
            let v = pair[1].as_str()?.parse::<f64>().ok()?;
            (t >= start && t <= end && v.is_finite() && v >= 0.0).then_some((t, v))
        })
        .collect();
    data.sort_by_key(|(t, _)| *t);
    data.dedup_by_key(|(t, _)| *t);
    Ok(data)
}

fn expressions(
    kind: HistoryTarget,
    target: &str,
    namespace: &str,
    created: i64,
) -> (String, String) {
    match kind {
        HistoryTarget::Pod
        | HistoryTarget::Deployment
        | HistoryTarget::StatefulSet
        | HistoryTarget::DaemonSet => {
            let labels = format!(r#"namespace="{namespace}",container!="",container!="POD""#);
            let metric = |name: &str, rate: bool| {
                pod_metric(kind, target, namespace, name, &labels, rate, created)
            };
            (
                metric("container_cpu_usage_seconds_total", true),
                metric("container_memory_working_set_bytes", false),
            )
        }
        HistoryTarget::Node => {
            let node = format!(r#"node="{target}""#);
            let uname = format!(r#"node_uname_info{{nodename="{target}"}}"#);
            // Subtracting idle from 1 invents busy CPU before a new collector has a full rate window.
            let cpu = format!(
                r#"max(sum by (instance,job) (rate(node_cpu_seconds_total{{mode!="idle"}}[2m])) and on(instance,job) {uname}) or max(sum by (instance,job) (rate(node_cpu_seconds_total{{mode!="idle",{node}}}[2m])))"#
            );
            let memory = format!(
                r#"max((node_memory_MemTotal_bytes - node_memory_MemAvailable_bytes) and on(instance,job) {uname}) or max(node_memory_MemTotal_bytes{{{node}}} - node_memory_MemAvailable_bytes{{{node}}})"#
            );
            // Keep provenance: a collector appearing mid-window must not look like a load jump.
            let tagged = |primary: String, fallback: String| format!(
                r#"label_replace(({primary}), "conch_series", "nodeExporter", "", "") or label_replace((({fallback}) unless ({primary})), "conch_series", "cadvisor", "", "")"#);
            (tagged(cpu, format!(r#"max(rate(container_cpu_usage_seconds_total{{{node},id="/"}}[2m]))"#)),
             tagged(memory, format!(r#"max(container_memory_working_set_bytes{{{node},id="/"}})"#)))
        }
        HistoryTarget::Pvc => {
            let used_sel = format!(
                r#"kubelet_volume_stats_used_bytes{{namespace="{namespace}",persistentvolumeclaim="{target}"}}"#
            );
            let cap_sel = format!(
                r#"kubelet_volume_stats_capacity_bytes{{namespace="{namespace}",persistentvolumeclaim="{target}"}}"#
            );
            let used = format!("sum({used_sel} and (timestamp({used_sel}) >= {created}))");
            let cap = format!("sum({cap_sel} and (timestamp({cap_sel}) >= {created}))");
            // Primary slot = utilization percentage (0..100), secondary slot = used bytes
            let pct = format!("100 * ({used}) / clamp_min(({cap}), 1)");
            (pct, used)
        }
        HistoryTarget::Ingress => {
            // Primary slot = request rate (QPS), secondary slot = 5xx error rate (/s)
            // Supports both ingress-nginx and Traefik standard Prometheus metrics.
            let qps = format!(
                r#"sum(rate(nginx_ingress_controller_requests{{namespace="{namespace}",ingress="{target}"}}[2m])) or sum(rate(traefik_service_requests_total{{exported_namespace="{namespace}",service=~"{target}.*"}}[2m]))"#
            );
            let err5xx = format!(
                r#"sum(rate(nginx_ingress_controller_requests{{namespace="{namespace}",ingress="{target}",status=~"5.."}}[2m])) or sum(rate(traefik_service_requests_total{{exported_namespace="{namespace}",service=~"{target}.*",code=~"5.."}}[2m]))"#
            );
            (qps, err5xx)
        }
    }
}

fn named_series(value: &Value, keys: &[&str], start: i64, end: i64) -> Result<BTreeMap<String, Vec<(i64, f64)>>, String> {
    if value["status"] != "success" || value["data"]["resultType"] != "matrix" {
        return Err("指标服务未返回区间指标。".into());
    }
    let rows = value["data"]["result"].as_array().ok_or("指标服务返回了无效序列。")?;
    let mut result = BTreeMap::new();
    for row in rows {
        let key = text(&row["metric"]["conch_series"]);
        if !keys.contains(&key) || result.contains_key(key) {
            return Err("指标服务返回了未知或重复的参照序列。".into());
        }
        let data = serde_json::json!({"status":"success","data":{"resultType":"matrix","result":[row]}});
        result.insert(key.to_owned(), series(&data, start, end)?);
    }
    for key in keys { result.entry((*key).to_owned()).or_default(); }
    Ok(result)
}

type UsageSeries = (Vec<(i64, f64)>, BTreeMap<String, Vec<(i64, f64)>>);

fn usage_series(value: &Value, start: i64, end: i64) -> Result<UsageSeries, String> {
    let sources = named_series(value, &["nodeExporter", "cadvisor"], start, end)?;
    let mut points: Vec<_> = sources.values().flatten().copied().collect();
    points.sort_by_key(|(time, _)| *time);
    if points.windows(2).any(|pair| pair[0].0 == pair[1].0) {
        return Err("节点指标来源在同一时间重复，无法核对使用量。".into());
    }
    Ok((points, sources))
}

fn reference_expressions(kind: HistoryTarget, target: &PodRef, namespace: &str, created: i64) -> Vec<(String, String)> {
    if matches!(kind, HistoryTarget::Ingress) {
        return Vec::new();
    }
    if matches!(kind, HistoryTarget::Pvc) {
        let cap_sel = format!(
            r#"kubelet_volume_stats_capacity_bytes{{namespace="{namespace}",persistentvolumeclaim="{}"}}"#,
            target.name
        );
        return vec![(
            "memoryCapacity".to_string(),
            format!("sum({cap_sel} and (timestamp({cap_sel}) >= {created}))"),
        )];
    }
    let mut result = Vec::new();
    for (resource, unit) in [("cpu", "core"), ("memory", "byte")] {
        for (metric, suffix) in [("requests", "Requests"), ("limits", "Limits")] {
            let name = format!("kube_pod_container_resource_{metric}");
            let labels = format!(r#"resource="{resource}",unit="{unit}""#);
            let expr = if matches!(kind, HistoryTarget::Node) {
                let selector = format!(r#"{name}{{{labels},node="{}"}}"#, target.name);
                format!(r#"sum(max by(namespace,pod,uid,container) ({selector} and (timestamp({selector}) >= {created})) and on(namespace,pod,uid) (kube_pod_status_phase{{phase=~"Pending|Running|Unknown"}} == 1))"#)
            } else {
                let uid = if matches!(kind, HistoryTarget::Pod) { format!(r#",uid="{}""#, target.uid) } else { String::new() };
                pod_metric(kind, &target.name, namespace, &name, &format!(r#"{labels},namespace="{namespace}"{uid}"#), false, created)
            };
            result.push((format!("{resource}{suffix}"), expr));
        }
        if matches!(kind, HistoryTarget::Node) {
            for (metric, suffix) in [("allocatable", "Allocatable"), ("capacity", "Capacity")] {
                let selector = format!(r#"kube_node_status_{metric}{{node="{}",resource="{resource}",unit="{unit}"}}"#, target.name);
                result.push((format!("{resource}{suffix}"), format!("max({selector} and (timestamp({selector}) >= {created}))")));
            }
        }
    }
    result
}

fn incident_pod_metric(target: &PodRef, namespace: &str, since: &DateTime<chrono::FixedOffset>, rate: bool) -> String {
    const UID_LABELS: [&str; 3] = ["pod_uid", "kubernetes_pod_uid", "k8s_pod_uid"];
    let uid = &target.uid;
    let escape = |value: &str| serde_json::to_string(value).expect("serialize metric label");
    let cgroup = |plain: &str, systemd: &str| format!(r".*/(pod{plain}|kubepods[^/]*-pod{systemd}\.slice)(/.*)?");
    let original = cgroup(uid, &uid.replace('-', "_"));
    let any_pod = cgroup("[a-zA-Z0-9-]+", "[a-zA-Z0-9_]+");
    let mut scope = format!(r#"namespace="{namespace}",pod="{}",container!="",container!="POD""#, target.name);
    for label in UID_LABELS {
        scope.push_str(&format!(",{label}=~{}", escape(&format!("|{uid}"))));
    }
    let metric = if rate { "container_cpu_usage_seconds_total" } else { "container_memory_working_set_bytes" };
    let sample = |matcher: String| {
        let selector = format!("{metric}{{{scope},{matcher}}}");
        if rate {
            format!("rate({selector}[2m])")
        } else {
            let seconds = since.timestamp();
            let nanos = since.timestamp_subsec_nanos();
            format!("({selector} and (timestamp({selector}) >= {seconds}.{nanos:09}))")
        }
    };
    let mut matched = vec![sample(format!("id=~{}", escape(&original)))];
    for label in UID_LABELS {
        // If the metric also has a recognized Pod cgroup, its UID must agree.
        matched.push(sample(format!(r#"{label}="{uid}",id!~{}"#, escape(&any_pod))));
    }
    format!("sum(max by (namespace,pod,container,interface,device) ({}))", matched.join(" or "))
}

fn pod_metric(
    kind: HistoryTarget,
    target: &str,
    namespace: &str,
    metric: &str,
    labels: &str,
    rate: bool,
    created: i64,
) -> String {
    let extra = if matches!(kind, HistoryTarget::Pod) {
        format!(r#",pod="{target}""#)
    } else {
        String::new()
    };
    let selector = format!("{metric}{{{labels}{extra}}}");
    let sample = if rate {
        format!("rate({selector}[2m])")
    } else {
        format!("({selector} and (timestamp({selector}) >= {created}))")
    };
    let sample = format!("max by (namespace,pod,container,interface,device) ({sample})");
    if let Some(pods) = workload_pods(kind, target, namespace) {
        format!("sum({sample} and on(namespace,pod) ({pods}))")
    } else {
        format!("sum({sample})")
    }
}

fn workload_pods(kind: HistoryTarget, target: &str, namespace: &str) -> Option<String> {
    kind.workload().map(|(_, owner)| {
        if owner == "Deployment" {
            format!(
                r#"label_replace(kube_pod_owner{{namespace="{namespace}",owner_kind="ReplicaSet",owner_is_controller="true"}}, "replicaset", "$1", "owner_name", "(.*)") and on(namespace,replicaset) kube_replicaset_owner{{namespace="{namespace}",owner_kind="Deployment",owner_name="{target}",owner_is_controller="true"}}"#
            )
        } else {
            format!(
                r#"kube_pod_owner{{namespace="{namespace}",owner_kind="{owner}",owner_name="{target}",owner_is_controller="true"}}"#
            )
        }
    })
}

fn history_diagnostics(output: &History, kind: HistoryTarget, io_only: bool, created: i64, last: i64, ownership: Option<bool>) -> Vec<String> {
    let metrics = if io_only {
        vec![("网络接收", &output.network_receive), ("网络发送", &output.network_transmit), ("磁盘读取", &output.disk_read), ("磁盘写入", &output.disk_write)]
    } else if matches!(kind, HistoryTarget::Pvc) {
        vec![("存储使用率", &output.cpu), ("已用容量", &output.memory)]
    } else if matches!(kind, HistoryTarget::Ingress) {
        vec![("请求速率 (QPS)", &output.cpu), ("5xx 错误率", &output.memory)]
    } else {
        vec![("CPU", &output.cpu), ("内存", &output.memory)]
    };
    let missing: Vec<_> = metrics.iter().filter(|(_, samples)| samples.is_empty()).map(|(name, _)| *name).collect();
    if missing.is_empty() { return Vec::new(); }
    if last <= created {
        return vec!["所选时段早于当前资源创建时间，请选择创建后的时段；同名旧资源的数据不会合并到当前资源。".into()];
    }
    if ownership == Some(false) {
        let chain = if matches!(kind, HistoryTarget::Deployment) { "kube_pod_owner → kube_replicaset_owner" } else { "kube_pod_owner" };
        return vec![format!("所选时段未返回此工作负载的 Pod 归属样本（{chain}），无法汇总历史用量。请检查 kube-state-metrics 是否采集该归属链、指标服务是否保留该时段，以及当时是否有所属 Pod。当前副本和当前归属不能代替历史数据。")];
    }
    let mut messages = Vec::new();
    if last <= created + 120 && !matches!(kind, HistoryTarget::Pvc) && (io_only || output.cpu.is_empty()) {
        messages.push("所选时段仍在资源创建后的前两分钟。速率类指标需要完整的两分钟窗口，请将结束时间后移再查询。".into());
        if io_only || !output.memory.is_empty() { return messages; }
    }
    let collector = match kind {
        HistoryTarget::Node => "node_exporter／cAdvisor",
        HistoryTarget::Pvc => "kubelet volume_stats",
        HistoryTarget::Ingress => "ingress-nginx／Traefik",
        _ => "kubelet／cAdvisor",
    };
    let owners = if ownership == Some(true) { "已查到此工作负载的历史 Pod 归属，但" } else { "" };
    let sample_noun = if matches!(kind, HistoryTarget::Pvc | HistoryTarget::Ingress) {
        "样本"
    } else {
        "使用量样本"
    };
    messages.push(format!("{owners}所选时段没有{}{sample_noun}，空缺不代表零。请核对 {collector} 的对应指标采集、所选指标 Service 和数据保留范围，或切换时间范围后刷新。", missing.join("、")));
    messages
}

fn traffic(
    kind: HistoryTarget,
    target: &str,
    namespace: &str,
    created: i64,
    disk: bool,
    read: bool,
) -> String {
    if matches!(kind, HistoryTarget::Node) {
        let metric = match (disk, read) {
            (true, true) => "node_disk_read_bytes_total",
            (true, false) => "node_disk_written_bytes_total",
            (false, true) => "node_network_receive_bytes_total",
            (false, false) => "node_network_transmit_bytes_total",
        };
        let device = if disk {
            r#"device!~"loop.*|ram.*|dm-.*""#
        } else {
            r#"device!="lo""#
        };
        return format!(
            r#"max(sum by(instance,job) (rate({metric}{{{device}}}[2m])) and on(instance,job) node_uname_info{{nodename="{target}"}}) or max(sum by(instance,job) (rate({metric}{{node="{target}",{device}}}[2m])))"#
        );
    }
    let metric = match (disk, read) {
        (true, true) => "container_fs_reads_bytes_total",
        (true, false) => "container_fs_writes_bytes_total",
        (false, true) => "container_network_receive_bytes_total",
        (false, false) => "container_network_transmit_bytes_total",
    };
    let filter = if disk {
        r#"container!="",container!="POD""#
    } else {
        r#"container=~"POD|",interface!="lo""#
    };
    pod_metric(
        kind,
        target,
        namespace,
        metric,
        &format!(r#"namespace="{namespace}",{filter}"#),
        true,
        created,
    )
}

async fn identity(scope: &Scope, kind: HistoryTarget, target: &PodRef) -> Result<Value, String> {
    if matches!(kind, HistoryTarget::Pod) {
        return target.current_raw(scope).await;
    }
    let path = if let Some((resource, _)) = kind.workload() {
        scope.path(&format!("apps/{resource}/{}", target.name))?
    } else if matches!(kind, HistoryTarget::Pvc) {
        scope.path(&format!("persistentvolumeclaims/{}", target.name))?
    } else if matches!(kind, HistoryTarget::Ingress) {
        if !label(&scope.namespace) {
            return Err("请选择有效的命名空间。".into());
        }
        format!(
            "/apis/networking.k8s.io/v1/namespaces/{}/ingresses/{}",
            scope.namespace, target.name
        )
    } else {
        format!("/api/v1/nodes/{}", target.name)
    };
    let value = json(&scope.get_api(&path, 4 * 1024 * 1024).await?)?;
    if value["metadata"]["uid"] != target.uid || value["metadata"]["name"] != target.name {
        return Err("资源已被替换，请刷新列表。".into());
    }
    Ok(value)
}

pub(crate) fn prom_api_endpoint(api_path: &str, tenant: Option<&str>) -> Result<String, String> {
    let clean = api_path.trim_start_matches('/');
    if clean.is_empty()
        || clean.contains("..")
        || clean.contains('?')
        || clean.contains('#')
        || clean.chars().any(char::is_control)
    {
        return Err("无效的 Prometheus API 路径。".into());
    }
    let Some(tenant) = tenant else {
        return Ok(format!("api/v1/{clean}"));
    };
    let mut ids = tenant.split(':');
    let valid = |id: &str| {
        !id.is_empty()
            && id.len() <= 10
            && id.bytes().all(|byte| byte.is_ascii_digit())
            && id.parse::<u32>().is_ok()
    };
    if !ids.next().is_some_and(valid)
        || ids.next().is_some_and(|id| !valid(id))
        || ids.next().is_some()
    {
        return Err("VictoriaMetrics 租户必须为账号 ID 或账号 ID:项目 ID。".into());
    }
    Ok(format!("select/{tenant}/prometheus/api/v1/{clean}"))
}

pub(super) fn range_endpoint(tenant: Option<&str>) -> Result<String, String> {
    prom_api_endpoint("query_range", tenant)
}

pub(crate) async fn prom_proxy_get(
    profiles: &aks::Profiles,
    scope: Scope,
    source: Option<Source>,
    tenant: Option<&str>,
    api_path: &str,
    query_params: &[(String, String)],
) -> Result<(Source, Value), String> {
    let bound = scope.bind(profiles)?;
    let endpoint = prom_api_endpoint(api_path, tenant)?;
    let sources = if let Some(explicit) = source {
        if !explicit.valid() {
            return Err("指定的 Prometheus / VictoriaMetrics Service 无效。".into());
        }
        vec![explicit]
    } else {
        let discovered = service_sources(&bound, candidate).await?;
        if discovered.is_empty() {
            return Err(
                "未在当前集群发现可用的 Prometheus / VictoriaMetrics Service，可显式传入 service（namespace/name/port）。"
                    .into(),
            );
        }
        discovered
    };
    let query_suffix = if query_params.is_empty() {
        String::new()
    } else {
        let encoded = query_params
            .iter()
            .map(|(k, v)| format!("{}={}", url_encode(k), url_encode(v)))
            .collect::<Vec<_>>()
            .join("&");
        format!("?{encoded}")
    };
    let mut last_err = String::new();
    for src in sources {
        let ep = src.proxy_endpoint(&endpoint);
        let path = format!(
            "/api/v1/namespaces/{}/services/{}:{}/proxy/{ep}{query_suffix}",
            src.namespace, src.name, src.port
        );
        match bound.get_api(&path, 512 * 1024).await {
            Ok(raw) => {
                let parsed = json(&raw)?;
                return Ok((src, parsed));
            }
            Err(err) if src.has_no_endpoints(&err) => {
                last_err = err;
                continue;
            }
            Err(err) => return Err(err),
        }
    }
    Err(if last_err.is_empty() {
        "未找到有可用端点的 Prometheus Service。".into()
    } else {
        last_err
    })
}

#[allow(clippy::too_many_arguments)]
async fn history(
    scope: &Scope,
    kind: HistoryTarget,
    target: PodRef,
    range: Range,
    source: &Source,
    tenant: Option<&str>,
    io_only: bool,
    exact: Option<&LogWindow>,
    archive_cluster_uid: Option<&str>,
) -> Result<History, String> {
    target.validate()?;
    if !source.valid() {
        return Err("请选择有效的指标 Service。".into());
    }
    let endpoint = range_endpoint(tenant)?;
    let (start, end, step, query_start, query_end) = if let Some(exact) = exact {
        exact_metric_window(exact)?
    } else {
        let (window, step) = range.window();
        // Keep the most recent sample in range even when the chart uses a multi-hour step.
        let alignment = step.min(60);
        let end = chrono::Utc::now().timestamp().div_euclid(alignment) * alignment;
        (end - window, end, step, end - window, end)
    };
    let incident = if let Some(cluster_uid) = archive_cluster_uid {
        let window = exact.filter(|_| matches!(kind, HistoryTarget::Pod) && !io_only && label(&scope.namespace))
            .ok_or("请指定原 Pod 和交接时间范围来查询历史 CPU / 内存。")?;
        PodRef { name: target.name.clone(), uid: cluster_uid.to_owned() }.validate()?;
        if scope.connection_id.is_none() { return Err("请先刷新本机集群连接。".into()); }
        let fingerprint = scope.tool_config().await?;
        if scope.cluster_uid(fingerprint).await? != cluster_uid {
            return Err("请选择此交接中的原集群。".into());
        }
        Some((cluster_uid, fingerprint, log_time(&window.since)?))
    } else {
        None
    };
    let query_value = |expr: String, after: Option<i64>| {
        let first = after.map_or(query_start, |after| query_start + ((after - query_start).div_euclid(step) + 1).max(0) * step);
        let ep = source.proxy_endpoint(&endpoint);
        let path = format!("/api/v1/namespaces/{}/services/{}:{}/proxy/{ep}?query={}&start={first}&end={query_end}&step={step}",
            source.namespace, source.name, source.port, url_encode(&expr));
        let archive_fingerprint = incident.as_ref().and_then(|(_, fingerprint, _)| *fingerprint);
        async move {
            if first > query_end {
                return Ok::<Value, String>(serde_json::json!({"status":"success","data":{"resultType":"matrix","result":[]}}));
            }
            let data = match archive_fingerprint {
                Some(fingerprint) => scope.raw_api(&path, 512 * 1024, None, Some(fingerprint)).await?,
                None => scope.get_api(&path, 512 * 1024).await?,
            };
            json(&data)
        }
    };
    let query = |expr: String, after: Option<i64>| {
        let value = query_value(expr, after);
        let first = after.map_or(query_start, |after| query_start + ((after - query_start).div_euclid(step) + 1).max(0) * step);
        async move { series(&value.await?, first, query_end) }
    };
    let mut output = History {
        start,
        end,
        step,
        cpu: Vec::new(),
        memory: Vec::new(),
        references: BTreeMap::new(),
        diagnostics: Vec::new(),
        cpu_sources: None,
        memory_sources: None,
        archived_pod_uid: None,
        sampled_service: None,
        network_receive: Vec::new(),
        network_transmit: Vec::new(),
        disk_read: Vec::new(),
        disk_write: Vec::new(),
    };
    if let Some((cluster_uid, fingerprint, since)) = incident.as_ref() {
        let expression = |rate| incident_pod_metric(&target, &scope.namespace, since, rate);
        (output.cpu, output.memory) = tokio::try_join!(
            query(expression(true), None),
            query(expression(false), None)
        )?;
        if scope.cluster_uid(*fingerprint).await? != *cluster_uid {
            return Err("读取期间集群连接已变化。".into());
        }
        scope.verify_tool_config(*fingerprint)?;
        if !output.cpu.is_empty() || !output.memory.is_empty() {
            output.archived_pod_uid = Some(target.uid);
            let mut label = format!("{}/{}:{}", source.namespace, source.name, source.port);
            if let Some(tenant) = tenant { label.push('/'); label.push_str(tenant); }
            output.sampled_service = Some(label);
        }
    } else {
        let current = identity(scope, kind, &target).await?;
        let created = DateTime::parse_from_rfc3339(text(&current["metadata"]["creationTimestamp"]))
            .map_err(|_| "无法核对资源创建时间。")?.timestamp();
        if io_only {
            if matches!(kind, HistoryTarget::Pvc | HistoryTarget::Ingress) {
                return Err("PVC 与 Ingress 指标不支持网络/磁盘 I/O 细分视图。".into());
            }
            let expression = |disk, read| traffic(kind, &target.name, &scope.namespace, created, disk, read);
            (output.network_receive, output.network_transmit, output.disk_read, output.disk_write) = tokio::try_join!(
                query(expression(false, true), Some(created + 120)),
                query(expression(false, false), Some(created + 120)),
                query(expression(true, true), Some(created + 120)),
                query(expression(true, false), Some(created + 120)),
            )?;
        } else {
            let (cpu, memory) = expressions(kind, &target.name, &scope.namespace, created);
            let refs = reference_expressions(kind, &target, &scope.namespace, created);
            let primary_after = if matches!(kind, HistoryTarget::Pvc) { Some(created) } else { Some(created + 120) };
            let primary_min = if matches!(kind, HistoryTarget::Pvc) { query_start.max(created + 1) } else { query_start.max(created + 121) };
            let secondary_after = if matches!(kind, HistoryTarget::Ingress) { Some(created + 120) } else { Some(created) };
            let secondary_min = if matches!(kind, HistoryTarget::Ingress) { query_start.max(created + 121) } else { query_start.max(created + 1) };
            let (cpu, memory, reference_values) = if refs.is_empty() {
                let (c, m) = tokio::try_join!(
                    query_value(cpu, primary_after),
                    query_value(memory, secondary_after)
                )?;
                (c, m, None)
            } else {
                let joined = refs.iter().map(|(key, expr)| format!(r#"label_replace(({expr}), "conch_series", "{key}", "", "")"#)).collect::<Vec<_>>().join(" or ");
                let (c, m, r) = tokio::try_join!(
                    query_value(cpu, primary_after),
                    query_value(memory, secondary_after),
                    query_value(joined, Some(created))
                )?;
                (c, m, Some(r))
            };
            if let Some(ref_val) = reference_values {
                output.references = named_series(&ref_val, &refs.iter().map(|(key, _)| key.as_str()).collect::<Vec<_>>(), query_start.max(created + 1), query_end)?;
            }
            if matches!(kind, HistoryTarget::Node) {
                let (points, sources) = usage_series(&cpu, primary_min, query_end)?;
                output.cpu = points; output.cpu_sources = Some(sources);
                let (points, sources) = usage_series(&memory, secondary_min, query_end)?;
                output.memory = points; output.memory_sources = Some(sources);
            } else {
                output.cpu = series(&cpu, primary_min, query_end)?;
                output.memory = series(&memory, secondary_min, query_end)?;
            }
        }
        let empty = if io_only {
            [&output.network_receive, &output.network_transmit, &output.disk_read, &output.disk_write].iter().all(|samples| samples.is_empty())
        } else { output.cpu.is_empty() && output.memory.is_empty() };
        // Probe the same historical join; present-day Pod membership cannot explain an old empty chart.
        let ownership = if empty && query_end > created + 120 {
            if let Some(pods) = workload_pods(kind, &target.name, &scope.namespace) {
                Some(query(format!("count({pods})"), Some(created)).await?.iter().any(|(_, count)| *count > 0.0))
            } else { None }
        } else { None };
        output.diagnostics = history_diagnostics(&output, kind, io_only, created, query_end, ownership);
        identity(scope, kind, &target).await?;
    }
    Ok(output)
}

fn exact_metric_window(window: &LogWindow) -> Result<(i64, i64, i64, i64, i64), String> {
    let start = log_time(&window.since)?;
    let end = log_time(&window.before)?;
    if start.timestamp() < 0 || end <= start || end - start > chrono::TimeDelta::days(31) {
        return Err("指标时段必须大于零且不超过 31 天。".into());
    }
    let ceil = |value: DateTime<chrono::FixedOffset>| value.timestamp() + i64::from(value.timestamp_subsec_nanos() > 0);
    let first = ceil(start);
    let bound = ceil(end);
    let step = ((bound - first + 398) / 399).max(1);
    Ok((start.timestamp(), bound, step, first, bound - 1))
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn kube_metric_history(
    scope: Scope,
    kind: HistoryTarget,
    target: PodRef,
    range: Range,
    source: Source,
    io_only: Option<bool>,
    tenant: Option<String>,
    exact: Option<LogWindow>,
    archive_cluster_uid: Option<String>,
    alternate_sources: Option<Vec<Source>>,
    profiles: State<'_, aks::Profiles>,
) -> Result<History, String> {
    let scope = scope.bind(&profiles)?;
    let alternates = alternate_sources.filter(|_| archive_cluster_uid.is_some() && tenant.is_none());
    let mut unavailable = None;
    for service in std::iter::once(source).chain(alternates.into_iter().flatten()) {
        let result = history(
            &scope, kind, target.clone(), range, &service, tenant.as_deref(),
            io_only.unwrap_or(false), exact.as_ref(), archive_cluster_uid.as_deref(),
        ).await;
        if archive_cluster_uid.is_none() { return result; }
        scope.verify_source(&profiles)?;
        match result {
            Ok(history) if history.archived_pod_uid.is_some() => return Ok(history),
            Ok(_) => {}
            Err(error) if service.has_no_endpoints(&error) => { unavailable.get_or_insert(error); }
            Err(error) => return Err(error),
        }
    }
    Err(unavailable.unwrap_or_else(|| "指标服务在交接时段没有可核对原 Pod UID 的 CPU 或内存样本。".into()))
}
