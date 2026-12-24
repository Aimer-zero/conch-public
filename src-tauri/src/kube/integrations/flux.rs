use super::*;
use crate::kube::{
    aks, label, object_actions, resources::Kind, text, PodRef, Scope,
};
use futures_util::{stream, StreamExt};
use serde::Serialize;
use serde_json::Value;
use tauri::State;

pub(in crate::kube) fn project(
    kind: Kind,
    value: &Value,
) -> ([String; 3], Vec<(&'static str, String)>, bool) {
    let status = &value["status"];
    let spec = &value["spec"];
    if matches!(kind, Kind::VulnerabilityReports) {
        let report = &value["report"];
        let count = |severity| report["summary"][severity].as_u64().unwrap_or_default();
        return (
            [
                format!(
                    "{}:{}",
                    text(&report["artifact"]["repository"]),
                    text(&report["artifact"]["tag"])
                ),
                count("criticalCount").to_string(),
                count("highCount").to_string(),
            ],
            vec![
                ("扫描器", text(&report["scanner"]["name"]).into()),
                ("更新", text(&report["updateTimestamp"]).into()),
                ("镜像摘要", text(&report["artifact"]["digest"]).into()),
            ],
            count("criticalCount") + count("highCount") > 0,
        );
    }
    if matches!(kind, Kind::ArgoApplications) {
        let sync = text(&status["sync"]["status"]);
        let health = text(&status["health"]["status"]);
        let sources = spec["sources"].as_array().filter(|sources| !sources.is_empty())
            .map(Vec::as_slice).unwrap_or_else(|| std::slice::from_ref(&spec["source"]));
        let repositories = sources.iter().filter_map(|source| argo_public_endpoint(text(&source["repoURL"])))
            .collect::<Vec<_>>().join("\n");
        return (
            [
                sync.into(),
                health.into(),
                text(&status["sync"]["revision"]).into(),
            ],
            vec![
                ("项目", text(&spec["project"]).into()),
                ("源仓库", repositories),
                ("目标集群名", text(&spec["destination"]["name"]).into()),
                ("目标 Kubernetes API", argo_public_endpoint(text(&spec["destination"]["server"])).unwrap_or_default()),
                ("状态详情", status["conditions"].as_array().into_iter().flatten().take(20).map(|condition| {
                    let message: String = text(&condition["message"]).chars().take(1000).collect();
                    format!("{} · {message}", text(&condition["type"]))
                }).collect::<Vec<_>>().join("\n")),
                ("目标版本", text(&spec["source"]["targetRevision"]).into()),
                (
                    "目标命名空间",
                    text(&spec["destination"]["namespace"]).into(),
                ),
                (
                    "同步操作",
                    if !value["operation"].is_null()
                        && status["operationState"]["finishedAt"].is_string()
                    {
                        "Queued"
                    } else {
                        text(&status["operationState"]["phase"])
                    }
                    .into(),
                ),
                (
                    "同步消息",
                    text(&status["operationState"]["message"])
                        .chars()
                        .take(2000)
                        .collect(),
                ),
            ],
            sync == "OutOfSync" || matches!(health, "Degraded" | "Missing"),
        );
    }
    let ready = status["conditions"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|item| item["type"] == "Ready");
    let ready_status = ready.map_or("", |item| text(&item["status"]));
    if kind.flux_group() == Some("source.toolkit.fluxcd.io") {
        let mut details = vec![
            ("暂停", if spec["suspend"] == true { "是" } else { "否" }.into()),
            ("状态详情", ready.map_or("", |item| text(&item["message"])).chars().take(2000).collect()),
            ("Artifact 摘要", text(&status["artifact"]["digest"]).into()),
            ("Artifact 更新时间", text(&status["artifact"]["lastUpdateTime"]).into()),
        ];
        if matches!(kind, Kind::FluxHelmRepositories) {
            details.push(("仓库类型", if spec["type"] == "oci" { "OCI" } else { "HTTP/S" }.into()));
        }
        return (
            [
                ready_status.into(),
                text(&status["artifact"]["revision"]).into(),
                ready.map_or("", |item| text(&item["reason"])).into(),
            ],
            details,
            ready_status == "False",
        );
    }
    if matches!(kind, Kind::FluxImageRepositories | Kind::FluxImagePolicies | Kind::FluxImageUpdateAutomations
        | Kind::FluxAlerts | Kind::FluxProviders | Kind::FluxReceivers)
    {
        let count = |field: &Value| field.as_array().map_or(0, Vec::len).to_string();
        let setting = |field: &Value| text(field).to_owned();
        let reason = || ready.map_or("", |item| text(&item["reason"])).to_owned();
        let (columns, mut details) = match kind {
            Kind::FluxImageRepositories => (
                [ready_status.into(), setting(&spec["image"]), reason()],
                vec![
                    ("扫描间隔", setting(&spec["interval"])),
                    ("上次扫描", setting(&status["lastScanResult"]["scanTime"])),
                    ("可用标签数", status["lastScanResult"]["tagCount"].as_u64().map(|n| n.to_string()).unwrap_or_default()),
                    ("最近扫描的标签", status["lastScanResult"]["latestTags"].as_array().into_iter().flatten()
                        .take(20).filter_map(Value::as_str).collect::<Vec<_>>().join(", ")),
                ],
            ),
            Kind::FluxImagePolicies => (
                [ready_status.into(), setting(&status["latestRef"]["tag"]), reason()],
                vec![
                    ("选中的镜像", setting(&status["latestRef"]["image"])),
                    ("镜像摘要", setting(&status["latestRef"]["digest"])),
                    ("上一个标签", setting(&status["observedPreviousRef"]["tag"])),
                    ("摘要策略", setting(&spec["digestReflectionPolicy"])),
                    ("标签匹配", setting(&spec["filterTags"]["pattern"])),
                ],
            ),
            Kind::FluxImageUpdateAutomations => (
                [ready_status.into(), setting(&status["lastPushCommit"]), reason()],
                vec![
                    ("上次运行", setting(&status["lastAutomationRunTime"])),
                    ("上次推送", setting(&status["lastPushTime"])),
                    ("观察的来源修订", setting(&status["observedSourceRevision"])),
                    ("更新路径", setting(&spec["update"]["path"])),
                    ("推送分支", setting(&spec["git"]["push"]["branch"])),
                ],
            ),
            Kind::FluxAlerts => (
                [setting(&spec["eventSeverity"]), setting(&spec["providerRef"]["name"]), count(&spec["eventSources"])],
                Vec::new(),
            ),
            Kind::FluxProviders => (
                [setting(&spec["type"]), setting(&spec["secretRef"]["name"]), setting(&spec["channel"])],
                Vec::new(),
            ),
            Kind::FluxReceivers => (
                [ready_status.into(), setting(&spec["type"]), reason()],
                vec![("目标规则数", count(&spec["resources"])), ("凭据引用", setting(&spec["secretRef"]["name"])),
                    ("监听事件", spec["events"].as_array().into_iter().flatten().filter_map(Value::as_str).collect::<Vec<_>>().join(", "))],
            ),
            _ => unreachable!(),
        };
        details.push(("暂停", if spec["suspend"] == true { "是" } else { "否" }.into()));
        if let Some(ready) = ready {
            details.push(("状态详情", flux_condition_message(kind, text(&ready["message"]), 2000)));
        }
        return (columns, details, flux_state(kind, value) == Some("Failed"));
    }
    let deployed = status["history"].as_array().into_iter().flatten().find(|item| item["status"] == "deployed");
    let applied = if matches!(kind, Kind::FluxHelmReleases) {
        deployed.map_or(text(&status["lastAppliedRevision"]), |item| text(&item["chartVersion"]))
    } else {
        text(&status["lastAppliedRevision"])
    };
    let attempted = text(&status["lastAttemptedRevision"]);
    let mut details = vec![
        (
            "暂停",
            if spec["suspend"] == true {
                "是"
            } else {
                "否"
            }
            .into(),
        ),
        (
            "状态详情",
            ready
                .map_or("", |item| text(&item["message"]))
                .chars()
                .take(2000)
                .collect(),
        ),
        (
            "手动调和",
            match text(&value["metadata"]["annotations"]["reconcile.fluxcd.io/requestedAt"]) {
                "" => String::new(),
                requested if status["lastHandledReconcileAt"] == requested => {
                    format!("控制器已处理 · {requested}")
                }
                requested => format!("待控制器处理 · {requested}"),
            },
        ),
        (
            "上次尝试的配置摘要",
            text(&status["lastAttemptedConfigDigest"]).into(),
        ),
        (
            "已部署配置摘要",
            deployed.map_or("", |item| text(&item["configDigest"])).into(),
        ),
    ];
    if matches!(kind, Kind::FluxHelmReleases) && flux_helm_retries_exhausted(value) {
        details.push(("发布重试", "次数已用完".into()));
    }
    ([ready_status.into(), applied.into(), attempted.into()], details, ready_status == "False")
}

pub(in crate::kube) fn flux_helm_retries_exhausted(value: &Value) -> bool {
    matches!(text(&value["apiVersion"]), "helm.toolkit.fluxcd.io/v2" | "helm.toolkit.fluxcd.io/v2beta2")
        && value["metadata"]["generation"].is_number()
        && value["status"]["conditions"].as_array().into_iter().flatten().any(|condition|
            condition["type"] == "Stalled" && condition["status"] == "True" && condition["reason"] == "RetriesExceeded"
                && condition["observedGeneration"] == value["metadata"]["generation"])
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct FluxCondition {
    kind: String,
    status: String,
    reason: String,
    message: String,
    time: String,
    previous_generation: bool,
}

#[derive(Serialize)]
pub(super) struct FluxReference {
    pub(super) role: String,
    pub(super) kind: String,
    pub(super) namespace: String,
    pub(super) name: String,
    pub(super) uid: String,
    pub(super) ready: String,
    pub(super) message: String,
    pub(super) error: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub(super) rule: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FluxDiagnostics {
    conditions: Vec<FluxCondition>,
    pub(super) references: Vec<FluxReference>,
    pub(super) references_limited: bool,
}

pub(super) fn flux_references(kind: Kind, value: &Value) -> Vec<(FluxReference, String)> {
    let spec = &value["spec"];
    let namespace = text(&value["metadata"]["namespace"]);
    let mut refs = Vec::new();
    let mut add = |role: &str, resource_kind: &str, ns: &str, name: &str, target: &Value| {
        let ns = if ns.is_empty() { namespace } else { ns };
        if !resource_kind.is_empty() && !name.is_empty() {
            let mut reference = FluxReference { role: role.into(), kind: resource_kind.into(), namespace: ns.into(),
                name: name.into(), uid: String::new(), ready: String::new(), message: String::new(), error: String::new(), rule: String::new() };
            if name == "*" && matches!(role, "事件来源" | "调和目标") {
                let labels = target["matchLabels"].as_object().into_iter().flatten()
                    .map(|(key, value)| format!("{key}={}", text(value))).collect::<Vec<_>>().join(", ");
                reference.rule = if labels.is_empty() { "匹配该类型的资源".into() } else { labels };
                if let Some(filter) = target["filter"].as_str() {
                    reference.rule.push_str(&format!(" · CEL: {filter}"));
                }
                reference.rule = reference.rule.chars().take(500).collect();
            }
            refs.push((reference, text(&target["apiVersion"]).into()));
        }
    };
    if matches!(kind, Kind::FluxHelmReleases) {
        if let Some((ns, name)) = value["status"]["helmChart"].as_str().and_then(|chart| chart.split_once('/')) {
            add("生成的 Chart", "HelmChart", ns, name, &Value::Null);
        }
    }
    let source = if matches!(kind, Kind::FluxHelmReleases) {
        spec.get("chartRef").unwrap_or(&spec["chart"]["spec"]["sourceRef"])
    } else {
        &spec["sourceRef"]
    };
    add("来源", text(&source["kind"]), text(&source["namespace"]), text(&source["name"]), source);
    let dependency_kind = match kind {
        Kind::FluxKustomizations => "Kustomization",
        Kind::FluxHelmReleases => "HelmRelease",
        _ => "",
    };
    for dep in spec["dependsOn"].as_array().into_iter().flatten() {
        add("依赖", dependency_kind, text(&dep["namespace"]), text(&dep["name"]), dep);
    }
    if matches!(kind, Kind::FluxImagePolicies) {
        let repo = &spec["imageRepositoryRef"];
        add("镜像仓库", "ImageRepository", text(&repo["namespace"]), text(&repo["name"]), repo);
    }
    if matches!(kind, Kind::FluxImageUpdateAutomations) {
        if let Some(policies) = value["status"]["observedPolicies"].as_object().filter(|_| flux_state(kind, value) == Some("Ready")) {
            for name in policies.keys() {
                add("已观察的镜像策略", "ImagePolicy", namespace, name, &Value::Null);
            }
        }
    }
    if matches!(kind, Kind::FluxAlerts) {
        add("通知渠道", "Provider", namespace, text(&spec["providerRef"]["name"]), &Value::Null);
    }
    let target_field = match kind {
        Kind::FluxAlerts => Some(("eventSources", "事件来源")),
        Kind::FluxReceivers => Some(("resources", "调和目标")),
        _ => None,
    };
    if let Some((field, role)) = target_field {
        for target in spec[field].as_array().into_iter().flatten() {
            add(role, text(&target["kind"]), text(&target["namespace"]), text(&target["name"]), target);
        }
    }
    refs
}

pub(super) fn flux_kind(kind: &str) -> Option<Kind> {
    Some(match kind {
        "GitRepository" => Kind::FluxGitRepositories,
        "OCIRepository" => Kind::FluxOCIRepositories,
        "HelmRepository" => Kind::FluxHelmRepositories,
        "HelmChart" => Kind::FluxHelmCharts,
        "Bucket" => Kind::FluxBuckets,
        "ExternalArtifact" => Kind::FluxExternalArtifacts,
        "Kustomization" => Kind::FluxKustomizations,
        "HelmRelease" => Kind::FluxHelmReleases,
        "ImageRepository" => Kind::FluxImageRepositories,
        "ImagePolicy" => Kind::FluxImagePolicies,
        "ImageUpdateAutomation" => Kind::FluxImageUpdateAutomations,
        "Alert" => Kind::FluxAlerts,
        "Provider" => Kind::FluxProviders,
        "Receiver" => Kind::FluxReceivers,
        _ => return None,
    })
}

pub(in crate::kube) fn flux_state(kind: Kind, value: &Value) -> Option<&'static str> {
    kind.flux_group()?;
    if value["spec"]["suspend"] == true {
        return Some("Suspended");
    }
    if kind.is_flux_notification_config() {
        return None;
    }
    let current = || value["status"]["conditions"].as_array().into_iter().flatten().filter(|condition|
        !condition["observedGeneration"].is_number() || condition["observedGeneration"] == value["metadata"]["generation"]);
    let has = |kind: &str, status: &str| current().any(|item| item["type"] == kind && item["status"] == status);
    Some(if has("Stalled", "True") || has("Ready", "False") {
        "Failed"
    } else if has("Drifted", "True") {
        "Drifted"
    } else if has("Reconciling", "True") {
        "Reconciling"
    } else if has("Ready", "True") {
        "Ready"
    } else {
        "Pending"
    })
}

pub(in crate::kube) fn flux_event(value: &Value) -> bool {
    let involved = &value["involvedObject"];
    let kind = text(&involved["kind"]);
    let group = text(&involved["apiVersion"]).split_once('/').map(|(group, _)| group);
    group.is_some() && group == flux_kind(kind).and_then(Kind::flux_group)
}

pub(in crate::kube) fn argo_event(value: &Value) -> bool {
    let involved = &value["involvedObject"];
    text(&involved["apiVersion"]).starts_with("argoproj.io/")
        && matches!(text(&involved["kind"]), "Application" | "ApplicationSet" | "AppProject"
            | "Rollout" | "AnalysisRun" | "Experiment")
}


pub(in crate::kube) fn flux_condition_message(kind: Kind, message: &str, limit: usize) -> String {
    if matches!(kind, Kind::FluxReceivers) {
        // The receiver path can authorize an unauthenticated webhook.
        if let Some((prefix, _)) = message.split_once("/hook/") {
            return format!("{prefix}[Webhook 路径已隐藏]").chars().take(limit).collect();
        }
    }
    message.chars().take(limit).collect()
}


#[tauri::command]
pub async fn kube_flux_diagnostics(
    scope: Scope,
    kind: Kind,
    target: PodRef,
    profiles: State<'_, aks::Profiles>,
) -> Result<FluxDiagnostics, String> {
    if kind.flux_group().is_none() {
        return Err("请选择 Flux 资源。".into());
    }
    let scope = scope.bind(&profiles)?;
    let value = read_object(&scope, kind, &target).await?;
    let generation = value["metadata"]["generation"].as_u64();
    let conditions = value["status"]["conditions"].as_array().into_iter().flatten().map(|condition| {
        FluxCondition {
            kind: text(&condition["type"]).into(),
            status: text(&condition["status"]).into(),
            reason: text(&condition["reason"]).into(),
            message: flux_condition_message(kind, text(&condition["message"]), 2000),
            time: text(&condition["lastTransitionTime"]).into(),
            previous_generation: condition["observedGeneration"].as_u64().is_some_and(|observed| Some(observed) != generation),
        }
    }).collect();
    let refs = flux_references(kind, &value);
    let references_limited = refs.len() > 12;
    let references = stream::iter(refs.into_iter().take(12).map(|(mut reference, api_version)| {
        let scope = Scope { namespace: reference.namespace.clone(), ..scope.clone() };
        async move {
            let result = async {
                let kind = flux_kind(&reference.kind).ok_or("暂不支持此 Flux 类型。")?;
                if !api_version.is_empty() && api_version.split_once('/').map(|(group, _)| group) != kind.flux_group() {
                    return Err("Flux 引用的 API 组与资源类型不匹配。".into());
                }
                if !reference.rule.is_empty() {
                    return Ok(None);
                }
                if !label(&reference.namespace) || reference.name.len() > 253 || !reference.name.split('.').all(crate::kube::dns_fragment) {
                    return Err("Flux 引用的标识无效。".into());
                }
                let path = format!("{}/{}", kind.resolved_route(&scope).await?, reference.name);
                let value = object_actions::read_object(&scope, &path, &reference.name, None, &reference.namespace).await?;
                Ok::<_, String>(Some((kind, value)))
            }.await;
            match result {
                Ok(Some((kind, value))) => {
                    reference.uid = text(&value["metadata"]["uid"]).into();
                    let ready = value["status"]["conditions"].as_array().into_iter().flatten().find(|item| item["type"] == "Ready");
                    reference.ready = if value["spec"]["suspend"] == true {
                        "Suspended".into()
                    } else {
                        ready.map_or("", |item| {
                            if item["observedGeneration"].is_number() && item["observedGeneration"] != value["metadata"]["generation"] {
                                "Unknown"
                            } else {
                                text(&item["status"])
                            }
                        }).into()
                    };
                    reference.message = flux_condition_message(kind, ready.map_or("", |item| text(&item["message"])), 500);
                }
                Ok(None) => {}
                Err(error) => reference.error = error.chars().take(350).collect(),
            }
            reference
        }
    })).buffered(4).collect().await;
    Ok(FluxDiagnostics { conditions, references, references_limited })
}



pub(super) fn flux_inventory(object: &Value) -> Option<&Vec<Value>> {
    object["status"]["inventory"]["entries"].as_array()
}

#[derive(Clone, Serialize)]
pub(in crate::kube) struct FluxOwnerRef {
    pub(super) kind: &'static str,
    pub(super) namespace: String,
    pub(super) name: String,
}

pub(in crate::kube) fn flux_owner_refs(value: &Value) -> Vec<FluxOwnerRef> {
    let labels = &value["metadata"]["labels"];
    [("kustomize.toolkit.fluxcd.io", "Kustomization"), ("helm.toolkit.fluxcd.io", "HelmRelease")].into_iter()
        .filter_map(|(group, kind)| {
            let name = text(&labels[format!("{group}/name")]);
            let namespace = text(&labels[format!("{group}/namespace")]);
            (label(namespace) && name.len() <= 63 && name.split('.').all(crate::kube::dns_fragment))
                .then(|| FluxOwnerRef { kind, namespace: namespace.into(), name: name.into() })
        }).collect()
}

#[derive(Serialize)]
pub struct FluxOwnerInventory {
    pub(super) uid: String,
    pub(super) state: &'static str,
    pub(super) resources: Vec<GitOpsResourceRef>,
}

#[tauri::command]
pub async fn kube_flux_owner_inventory(
    scope: Scope,
    kind: Kind,
    name: String,
    profiles: State<'_, aks::Profiles>,
) -> Result<Option<FluxOwnerInventory>, String> {
    if !matches!(kind, Kind::FluxKustomizations | Kind::FluxHelmReleases) || !label(&scope.namespace)
        || name.len() > 63 || !name.split('.').all(crate::kube::dns_fragment) {
        return Err("请选择有效的 Flux 控制器对象。".into());
    }
    let scope = scope.bind(&profiles)?;
    flux_owner_inventory(&scope, kind, &name).await
}

pub(super) async fn flux_owner_inventory(scope: &Scope, kind: Kind, name: &str) -> Result<Option<FluxOwnerInventory>, String> {
    let path = format!("{}/{}", kind.resolved_route(scope).await?, name);
    let app = match object_actions::read_object(scope, &path, name, None, &scope.namespace).await {
        Ok(value) => value,
        Err(error) if error.contains("(NotFound)") => return Ok(None),
        Err(error) => return Err(error),
    };
    let uid = text(&app["metadata"]["uid"]);
    let Some(state) = flux_state(kind, &app) else { return Ok(None); };
    if uid.is_empty() || !flux_links_local_inventory(&app) {
        return Ok(None);
    }
    let resources = flux_inventory(&app).into_iter().flatten().filter_map(flux_resource)
        .filter(|item| item.group == "apps" && matches!(item.kind.as_str(), "Deployment" | "StatefulSet" | "DaemonSet"))
        .collect();
    Ok(Some(FluxOwnerInventory { uid: uid.into(), state, resources }))
}


#[tauri::command]
pub async fn kube_flux_verify_owner(
    scope: Scope,
    target: PodRef,
    workload: String,
    owner: PodRef,
    owner_namespace: String,
    owner_kind: Kind,
    profiles: State<'_, aks::Profiles>,
) -> Result<(), String> {
    target.validate()?;
    owner.validate()?;
    let expected = match owner_kind {
        Kind::FluxKustomizations => "Kustomization",
        Kind::FluxHelmReleases => "HelmRelease",
        _ => return Err("请选择 Flux 控制器对象。".into()),
    };
    if !label(&scope.namespace) || !label(&owner_namespace) {
        return Err("请选择有效的命名空间。".into());
    }
    let scope = scope.bind(&profiles)?;
    let resource = GitOpsResourceRef { group: "apps".into(), version: "v1".into(), kind: workload,
        name: target.name.clone(), namespace: scope.namespace.clone() };
    if !matches!(resource.kind.as_str(), "Deployment" | "StatefulSet" | "DaemonSet") {
        return Err("请选择受支持的工作负载。".into());
    }
    let path = format!("{}/{}", resource.detail_path(&scope).ok_or("工作负载不可用。")??, target.name);
    let live = object_actions::read_object(&scope, &path, &target.name, Some(&target.uid), &scope.namespace).await?;
    let owner_scope = Scope { namespace: owner_namespace.clone(), ..scope };
    let inventory = flux_owner_inventory(&owner_scope, owner_kind, &owner.name).await?;
    if flux_owner_refs(&live).iter().any(|link| link.kind == expected && link.namespace == owner_namespace && link.name == owner.name)
        && inventory.is_some_and(|data| data.uid == owner.uid && data.resources.contains(&resource))
    {
        Ok(())
    } else {
        Err("Flux 归属已变化，请刷新资源列表。".into())
    }
}

pub(super) fn flux_scope(object: &Value) -> (bool, bool) {
    let local = object["spec"]["kubeConfig"].is_null();
    let current = object["metadata"]["generation"]
        .as_u64()
        .is_some_and(|generation| object["status"]["observedGeneration"] == generation);
    (local, current)
}

pub(super) fn flux_links_local_inventory(object: &Value) -> bool {
    let (local, current) = flux_scope(object);
    local && (current || object["spec"]["suspend"] == true) && object["metadata"]["deletionTimestamp"].is_null()
}


pub(super) fn flux_resource(item: &Value) -> Option<GitOpsResourceRef> {
    let mut parts = item["id"].as_str()?.split('_');
    let [namespace, name, group, kind] =
        [parts.next()?, parts.next()?, parts.next()?, parts.next()?];
    if name.is_empty() || kind.is_empty() || parts.next().is_some() {
        return None;
    }
    Some(GitOpsResourceRef {
        namespace: namespace.into(),
        name: name.into(),
        group: group.into(),
        kind: kind.into(),
        version: item["v"].as_str()?.into(),
    })
}
