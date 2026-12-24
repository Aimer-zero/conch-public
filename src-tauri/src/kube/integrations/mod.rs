mod argo;
mod argo_diag;
pub(crate) mod cost_history;
mod flux;

pub use argo_diag::*;
pub use flux::*;
pub(super) use argo::{project_argo_secret, ArgoPrunePreview, ArgoRequest};
pub(super) use argo_diag::{argo_label_hint, argo_tracking_hint};
pub(super) use flux::{
    argo_event, flux_condition_message, flux_event, flux_helm_retries_exhausted, flux_owner_refs,
    flux_state, project, FluxOwnerRef,
};
use argo::*;

use super::{
    aks, json, label, list, object_actions, resources::Kind, run_cli, run_cli_status, text,
    PodRef, Scope, PAGE,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tauri::State;

pub(super) async fn read_object(scope: &Scope, kind: Kind, target: &PodRef) -> Result<Value, String> {
    target.validate()?;
    if !label(&scope.namespace) {
        return Err("请选择资源的命名空间。".into());
    }
    let path = format!("{}/{}", kind.resolved_route(scope).await?, target.name);
    object_actions::read_object(
        scope,
        &path,
        &target.name,
        Some(&target.uid),
        &scope.namespace,
    )
    .await
}

#[derive(Clone, Deserialize, PartialEq, Eq, Serialize)]
pub struct GitOpsResourceRef {
    #[serde(default)]
    pub(super) group: String,
    #[serde(default)]
    pub(super) version: String,
    pub(super) kind: String,
    #[serde(default)]
    pub(super) namespace: String,
    pub(super) name: String,
}

impl GitOpsResourceRef {
    pub(super) fn detail_path(&self, scope: &Scope) -> Option<Result<String, String>> {
        let kind = match (self.group.as_str(), self.kind.as_str()) {
            ("", "Pod") => Kind::Pods,
            ("", "ConfigMap") => Kind::ConfigMaps,
            ("", "Service") => Kind::Services,
            ("", "Endpoints") => Kind::Endpoints,
            ("", "PersistentVolumeClaim") => Kind::PersistentVolumeClaims,
            ("apps", "Deployment") => {
                return Some(scope.collection_path("/apis/apps/v1", "deployments"))
            }
            ("apps", "StatefulSet") => Kind::StatefulSets,
            ("apps", "DaemonSet") => Kind::DaemonSets,
            ("apps", "ReplicaSet") => Kind::ReplicaSets,
            ("batch", "Job") => Kind::Jobs,
            ("batch", "CronJob") => Kind::CronJobs,
            ("networking.k8s.io", "Ingress") => Kind::Ingresses,
            ("networking.k8s.io", "IngressClass") => Kind::IngressClasses,
            ("networking.k8s.io", "NetworkPolicy") => Kind::NetworkPolicies,
            ("coordination.k8s.io", "Lease") => Kind::Leases,
            ("admissionregistration.k8s.io", "MutatingWebhookConfiguration") => Kind::MutatingWebhookConfigurations,
            ("admissionregistration.k8s.io", "ValidatingWebhookConfiguration") => Kind::ValidatingWebhookConfigurations,
            ("admissionregistration.k8s.io", "ValidatingAdmissionPolicy") => Kind::ValidatingAdmissionPolicies,
            ("admissionregistration.k8s.io", "ValidatingAdmissionPolicyBinding") => Kind::ValidatingAdmissionPolicyBindings,
            ("admissionregistration.k8s.io", "MutatingAdmissionPolicy") => Kind::MutatingAdmissionPolicies,
            ("admissionregistration.k8s.io", "MutatingAdmissionPolicyBinding") => Kind::MutatingAdmissionPolicyBindings,
            ("storage.k8s.io", "VolumeAttachment") => Kind::VolumeAttachments,
            ("storage.k8s.io", "CSIDriver") => Kind::CsiDrivers,
            ("storage.k8s.io", "CSINode") => Kind::CsiNodes,
            ("apps", "ControllerRevision") => Kind::ControllerRevisions,
            ("autoscaling.k8s.io", "VerticalPodAutoscaler") => Kind::VerticalPodAutoscalers,
            ("", "PodTemplate") => Kind::PodTemplates,
            ("argoproj.io", "Rollout") => Kind::ArgoRollouts,
            _ => return None,
        };
        Some(kind.route(scope))
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct GitOpsResource {
    #[serde(flatten)]
    target: GitOpsResourceRef,
    sync: String,
    health: String,
    message: String,
    hook: bool,
    prune: bool,
    can_open: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GitOpsInventory {
    destination: String,
    local: bool,
    current: bool,
    reported: bool,
    health_in_tree: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    health_error: Option<String>,
    items: Vec<GitOpsResource>,
}

#[tauri::command]
pub async fn kube_gitops_inventory(
    scope: Scope,
    kind: Kind,
    target: PodRef,
    profiles: State<'_, aks::Profiles>,
) -> Result<GitOpsInventory, String> {
    if !matches!(kind, Kind::ArgoApplications | Kind::FluxKustomizations | Kind::FluxHelmReleases) {
        return Err("此资源类型没有 GitOps 清单。".into());
    }
    let scope = scope.bind(&profiles)?;
    let object = read_object(&scope, kind, &target).await?;
    let flux = matches!(kind, Kind::FluxKustomizations | Kind::FluxHelmReleases);
    let (local, current) = if flux {
        flux_scope(&object)
    } else {
        argo_destination(&object)
    };
    if flux {
        let resources = flux_inventory(&object);
        let items = resources
            .into_iter()
            .flatten()
            .filter_map(flux_resource)
            .map(|target| GitOpsResource {
                can_open: flux_links_local_inventory(&object)
                    && label(&target.namespace)
                    && target.detail_path(&scope).is_some(),
                target,
                sync: String::new(),
                health: String::new(),
                message: String::new(),
                hook: false,
                prune: false,
            })
            .collect();
        return Ok(GitOpsInventory {
            destination: if local {
                "当前集群".into()
            } else {
                "远程集群".into()
            },
            local,
            current,
            reported: resources.is_some(),
            health_in_tree: false,
            health_error: None,
            items,
        });
    }
    let destination = &object["spec"]["destination"];
    let destination = destination["server"]
        .as_str()
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| text(&destination["name"]))
        .into();
    let uses_tree = object["status"]["resourceHealthSource"] == "appTree";
    let (health_data, health_error) = if uses_tree {
        match argo_application_health(&scope, &object, &target).await {
            Ok(data) => (Some(data), None),
            Err(error) => (None, Some(error)),
        }
    } else {
        (None, None)
    };
    let resources = health_data.as_ref().unwrap_or(&object)["status"]["resources"].as_array();
    let controller_known = label(text(&object["status"]["controllerNamespace"]));
    let items = resources
        .into_iter()
        .flatten()
        .filter_map(|item| {
            let target = argo_resource(item)?;
            let health = text(&item["health"]["status"]);
            let hook = item["hook"] == true;
            let can_open = local
                && current
                && controller_known
                && label(&target.namespace)
                && !hook
                && argo_tracks_resource(item)
                && health != "Missing"
                && target.detail_path(&scope).is_some();
            Some(GitOpsResource {
                target,
                health: health.into(),
                sync: text(&item["status"]).into(),
                message: text(&item["health"]["message"]).chars().take(600).collect(),
                prune: item["requiresPruning"] == true,
                hook,
                can_open,
            })
        })
        .collect();
    Ok(GitOpsInventory {
        destination,
        local,
        current,
        reported: resources.is_some(),
        health_in_tree: uses_tree,
        health_error,
        items,
    })
}

#[tauri::command]
pub async fn kube_gitops_managed_uid(
    scope: Scope,
    kind: Kind,
    target: PodRef,
    resource: GitOpsResourceRef,
    profiles: State<'_, aks::Profiles>,
) -> Result<String, String> {
    if !matches!(kind, Kind::ArgoApplications | Kind::FluxKustomizations | Kind::FluxHelmReleases) {
        return Err("此资源类型没有 GitOps 清单。".into());
    }
    let scope = scope.bind(&profiles)?;
    let object = read_object(&scope, kind, &target).await?;
    let flux = matches!(kind, Kind::FluxKustomizations | Kind::FluxHelmReleases);
    let (local, current) = if flux {
        flux_scope(&object)
    } else {
        argo_destination(&object)
    };
    if !(if flux { flux_links_local_inventory(&object) } else { local && current }) || !label(&resource.namespace) {
        return Err("应用的目标集群或命名空间无法确认。".into());
    }
    let recorded = if flux {
        flux_inventory(&object)
            .into_iter()
            .flatten()
            .any(|item| flux_resource(item).as_ref() == Some(&resource))
    } else {
        argo_inventory_contains(&object, &resource, true, true)
    };
    if !recorded {
        return Err("资源已从 GitOps 清单变更，请刷新后重试。".into());
    }
    let controller = text(&object["status"]["controllerNamespace"]);
    if !flux && !label(controller) {
        return Err("Argo CD 控制器尚未报告管理命名空间。".into());
    }
    PodRef {
        name: resource.name.clone(),
        uid: "validation".into(),
    }
    .validate()?;
    let namespace = resource.namespace.as_str();
    let resource_scope = Scope {
        namespace: namespace.into(),
        ..scope.clone()
    };
    let path = resource
        .detail_path(&resource_scope)
        .ok_or("该资源类型暂不支持打开详情。")??;
    let path = format!("{path}/{}", resource.name);
    let live = object_actions::read_object(&resource_scope, &path, &resource.name, None, namespace)
        .await?;
    if live["kind"] != resource.kind {
        return Err("实时资源种类与清单不一致。".into());
    }
    if flux {
        let expected = if matches!(kind, Kind::FluxHelmReleases) { "HelmRelease" } else { "Kustomization" };
        if !flux_owner_refs(&live).iter().any(|owner| owner.kind == expected
            && owner.name == target.name && owner.namespace == scope.namespace)
        {
            return Err("实时资源的 Flux 归属无法确认，请刷新控制器对象。".into());
        }
    } else {
        let annotations = &live["metadata"]["annotations"];
        let instance = argo_instance(&scope.namespace, controller, &target.name);
        if !argo_verify_tracking(&scope, &object, &resource, &live, controller, &instance,
            tracked_app(annotations, &resource) == Some(instance.as_str())).await?
        {
            return Err("实时资源的 Argo CD 归属无法确认，请刷新应用。".into());
        }
    }
    let uid = text(&live["metadata"]["uid"]);
    if uid.is_empty() {
        return Err("实时资源未返回 UID。".into());
    }
    Ok(uid.into())
}



#[tauri::command]
pub async fn kube_gitops_diff(
    scope: Scope,
    kind: Kind,
    target: PodRef,
    directory: Option<String>,
    profiles: State<'_, aks::Profiles>,
) -> Result<String, String> {
    if !matches!(kind, Kind::ArgoApplications | Kind::FluxKustomizations) {
        return Err("此类型不支持渲染差异。".into());
    }
    let scope = scope.bind(&profiles)?;
    let object = read_object(&scope, kind, &target).await?;
    let identity = scope.tool_config().await?;
    let temp = tempfile::tempdir().map_err(|e| e.to_string())?;
    let config = temp.path().join("config");
    let snapshot = scope.snapshot_config(identity)?;
    let source = scope.command_config(&snapshot);
    let ctx = format!("--context={}", scope.context);
    let data = run_cli(
        "kubectl",
        &[&ctx, "config", "view", "--flatten", "--minify", "--raw"],
        4 * 1024 * 1024,
        12,
        source,
    )
    .await?;
    scope.verify_tool_config(identity)?;
    {
        use std::io::Write;
        let mut file = tempfile::NamedTempFile::new_in(temp.path()).map_err(|e| e.to_string())?;
        file.write_all(&data).map_err(|e| e.to_string())?;
        file.persist(&config).map_err(|e| e.to_string())?;
    }
    let ns = &scope.namespace;
    let path = config.to_str().ok_or("配置文件路径无效。")?;
    let result = match kind {
        Kind::ArgoApplications => {
            if object["metadata"]["namespace"] != *ns {
                return Err("Argo Application 命名空间已变化。".into());
            }
            let appconfig = temp.path().join("argocd");
            run_cli_status(
                "argocd",
                &[
                    "app",
                    "diff",
                    &target.name,
                    "--core",
                    "--kube-context",
                    &scope.context,
                    "--app-namespace",
                    ns,
                    "--controller-name",
                    "argocd-application-controller",
                    "--config",
                    appconfig.to_str().ok_or("配置路径无效。")?,
                ],
                512 * 1024,
                35,
                Some(config.as_os_str()),
                None,
                false,
                true,
            )
            .await?
        }
        Kind::FluxKustomizations => {
            let directory = directory.ok_or("请选择与 Flux spec.path 对应的本地目录。")?;
            let dir = std::path::Path::new(&directory);
            if !dir.is_absolute() || !dir.is_dir() {
                return Err("请选择存在的本地目录。".into());
            }
            run_cli_status(
                "flux",
                &[
                    "diff",
                    "kustomization",
                    &target.name,
                    "--path",
                    &directory,
                    "--namespace",
                    ns,
                    "--context",
                    &scope.context,
                    "--kubeconfig",
                    path,
                    "--timeout=25s",
                ],
                512 * 1024,
                35,
                Some(config.as_os_str()),
                None,
                false,
                true,
            )
            .await?
        }
        _ => unreachable!(),
    };
    Ok(String::from_utf8_lossy(&result).into_owned())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Vulnerability {
    id: String,
    severity: String,
    package: String,
    installed: String,
    fixed: String,
    title: String,
}

#[tauri::command]
pub async fn kube_vulnerabilities(
    scope: Scope,
    target: PodRef,
    profiles: State<'_, aks::Profiles>,
) -> Result<Vec<Vulnerability>, String> {
    let object = read_object(&scope.bind(&profiles)?, Kind::VulnerabilityReports, &target).await?;
    let mut rows: Vec<_> = object["report"]["vulnerabilities"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|value| {
            let id = text(&value["vulnerabilityID"]);
            (!id.is_empty()).then(|| Vulnerability {
                id: id.into(),
                severity: text(&value["severity"]).into(),
                package: text(&value["resource"]).into(),
                installed: text(&value["installedVersion"]).into(),
                fixed: text(&value["fixedVersion"]).into(),
                title: text(&value["title"]).chars().take(450).collect(),
            })
        })
        .collect();
    rows.sort_by_key(|row| match row.severity.as_str() {
        "CRITICAL" => 0,
        "HIGH" => 1,
        "MEDIUM" => 2,
        "LOW" => 3,
        _ => 4,
    });
    Ok(rows)
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CostProvider {
    #[default]
    OpenCost,
    Kubecost,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CostSource {
    #[serde(default)]
    provider: CostProvider,
    namespace: String,
    name: String,
    port: u16,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Allocation {
    pub(super) name: String,
    pub(super) namespace: String,
    pub(super) cpu: Option<f64>,
    pub(super) ram: Option<f64>,
    pub(super) storage: Option<f64>,
    pub(super) network: Option<f64>,
    pub(super) total: f64,
    cpu_resource_minutes: Option<ResourceMinutes>,
    ram_resource_minutes: Option<ResourceMinutes>,
}

// Keep the numerator and denominator so a cluster or a multi-window allocation
// can be combined without averaging percentages from differently sized workloads.
#[derive(Default, Serialize)]
struct ResourceMinutes {
    used: f64,
    requested: f64,
}

impl ResourceMinutes {
    fn add(self, item: &Value, minutes: Option<f64>, usage: &str, request: &str) -> Option<Self> {
        let minutes = minutes?;
        let average = |key: &str| item[key].as_f64().filter(|v| v.is_finite() && *v >= 0.);
        let used = self.used + average(usage)? * minutes;
        let requested = self.requested + average(request)? * minutes;
        (used.is_finite() && requested.is_finite()).then_some(Self { used, requested })
    }
}

fn allocation_minutes(item: &Value) -> Option<f64> {
    if let Some(value) = item.get("minutes") {
        return value.as_f64().filter(|v| v.is_finite() && *v > 0.);
    }
    let timestamp = |key: &str| chrono::DateTime::parse_from_rfc3339(item[key].as_str()?).ok();
    let elapsed = timestamp("end")? - timestamp("start")?;
    (elapsed.num_milliseconds() > 0).then(|| elapsed.num_milliseconds() as f64 / 60_000.)
}

#[derive(Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CostGrouping {
    #[default]
    Namespace,
    Pod,
    Node,
}

impl CostGrouping {
    fn aggregate(self) -> &'static str {
        match self {
            Self::Namespace => "namespace",
            Self::Pod => "namespace,pod",
            Self::Node => "node",
        }
    }
}

#[tauri::command]
pub async fn kube_cost_sources(
    scope: Scope,
    profiles: State<'_, aks::Profiles>,
) -> Result<Vec<CostSource>, String> {
    let scope = scope.bind(&profiles)?;
    let data = scope
        .list_pages(&format!("/api/v1/services?limit={PAGE}"))
        .await?;
    let mut sources: Vec<_> = list(&data)?.iter().filter_map(cost_source).collect();
    sources.sort_by(|a, b| (a.provider != CostProvider::Kubecost, &a.namespace, &a.name)
        .cmp(&(b.provider != CostProvider::Kubecost, &b.namespace, &b.name)));
    Ok(sources)
}

fn cost_source(item: &Value) -> Option<CostSource> {
    let meta = &item["metadata"];
    let name = text(&meta["name"]);
    let namespace = text(&meta["namespace"]);
    if !label(namespace) || !label(name) { return None; }
    let labels = &meta["labels"];
    let app = text(&labels["app.kubernetes.io/name"]);
    let component = text(&labels["app.kubernetes.io/component"]);
    let kubecost = name.ends_with("cost-analyzer") || name.ends_with("kubecost-frontend")
        || matches!(app, "cost-analyzer" | "kubecost-frontend")
        || (app == "kubecost" && component == "frontend");
    let provider = if kubecost { CostProvider::Kubecost }
        else if name.contains("opencost") || app == "opencost" { CostProvider::OpenCost }
        else { return None };
    let default_port = match provider { CostProvider::Kubecost => 9090, CostProvider::OpenCost => 9003 };
    let ports = item["spec"]["ports"].as_array()?;
    let port = ports.iter().filter(|p| p["protocol"].as_str().unwrap_or("TCP") == "TCP")
        .find(|p| p["port"] == default_port)
        .or_else(|| ports.iter().find(|p| p["protocol"].as_str().unwrap_or("TCP") == "TCP"
            && match provider {
                CostProvider::Kubecost => matches!(p["name"].as_str(), Some("http" | "http-ui" | "frontend" | "tcp-model")),
                CostProvider::OpenCost => matches!(p["name"].as_str(), Some("api" | "opencost")),
            }))?;
    let port = u16::try_from(port["port"].as_u64()?).ok().filter(|port| *port > 0)?;
    Some(CostSource { provider, namespace: namespace.into(), name: name.into(), port })
}

#[tauri::command]
pub async fn kube_cost_allocations(
    scope: Scope,
    source: CostSource,
    window: String,
    include_idle: Option<bool>,
    grouping: Option<CostGrouping>,
    profiles: State<'_, aks::Profiles>,
) -> Result<Vec<Allocation>, String> {
    if !["24h", "7d", "30d"].contains(&window.as_str()) {
        return Err("成本服务或查询时段无效。".into());
    }
    let scope = scope.bind(&profiles)?;
    let group = grouping.unwrap_or_default();
    let data = source.read_allocations(&scope, &window, group.aggregate(), include_idle.unwrap_or(true), None).await?;
    allocations(&data, group)
}

impl CostSource {
    async fn read_allocations(&self, scope: &Scope, window: &str, aggregate: &str, idle: bool, step: Option<&str>) -> Result<Value, String> {
        if !label(&self.namespace) || !label(&self.name) || self.port == 0 {
            return Err("成本服务或查询时段无效。".into());
        }
        let (endpoint, idle_param) = match self.provider {
            CostProvider::OpenCost => ("allocation", "includeIdle"),
            CostProvider::Kubecost => ("model/allocation", "idle"),
        };
        let mut path = format!("/api/v1/namespaces/{}/services/{}:{}/proxy/{endpoint}?window={window}&aggregate={}&{idle_param}={idle}&shareIdle=false",
            self.namespace, self.name, self.port, aggregate);
        if let Some(step) = step {
            path.push_str("&step=");
            path.push_str(step);
        }
        let raw = scope.get_api(&path, 8 * 1024 * 1024).await?;
        json(&raw)
    }
}

fn allocations(data: &Value, group: CostGrouping) -> Result<Vec<Allocation>, String> {
    grouped_allocations(data, group, false)
}

fn grouped_allocations(data: &Value, group: CostGrouping, namespace_node: bool) -> Result<Vec<Allocation>, String> {
    let sets = data["data"].as_array().ok_or("成本服务未返回分摊数据。")?;
    let mut rows = std::collections::BTreeMap::new();
    for value in sets {
        let set = value.as_object().ok_or("成本服务返回了无效的时段数据。")?;
        for (key, item) in set {
            let namespace = item["properties"]["namespace"].as_str().filter(|value| !value.is_empty());
            // The provider's allocation key preserves namespaced pods and special groups such as idle.
            let name = match group {
                CostGrouping::Namespace if key.rsplit('/').next() == Some("__idle__") => key,
                CostGrouping::Namespace => namespace.unwrap_or(key),
                CostGrouping::Node if namespace_node => match key.split_once('/') {
                    Some((_, node)) if node != "__idle__" => node,
                    _ => key,
                },
                CostGrouping::Pod | CostGrouping::Node => key,
            };
            let total = item["totalCost"].as_f64().filter(|v| v.is_finite()).ok_or("成本服务缺少有效的总费用。")?;
            let row = rows.entry(name.to_owned()).or_insert_with(|| Allocation {
                name: name.into(),
                namespace: match group {
                    CostGrouping::Namespace => name,
                    CostGrouping::Pod => namespace.unwrap_or(""),
                    CostGrouping::Node => "",
                }.into(),
                cpu: Some(0.),
                ram: Some(0.),
                storage: Some(0.),
                network: Some(0.),
                total: 0.,
                cpu_resource_minutes: Some(ResourceMinutes::default()),
                ram_resource_minutes: Some(ResourceMinutes::default()),
            });
            row.total += total;
            let minutes = allocation_minutes(item);
            row.cpu_resource_minutes = row.cpu_resource_minutes.take().and_then(|sum|
                sum.add(item, minutes, "cpuCoreUsageAverage", "cpuCoreRequestAverage"));
            row.ram_resource_minutes = row.ram_resource_minutes.take().and_then(|sum|
                sum.add(item, minutes, "ramByteUsageAverage", "ramByteRequestAverage"));
            for (sum, key) in [(&mut row.cpu, "cpuCost"), (&mut row.ram, "ramCost"), (&mut row.storage, "pvCost"), (&mut row.network, "networkCost")] {
                *sum = sum.zip(item[key].as_f64()).map(|(previous, value)| previous + value);
            }
        }
    }
    Ok(rows.into_values().collect())
}
