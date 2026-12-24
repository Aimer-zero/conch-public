use super::*;
use crate::kube::{
    aks, json, label, list, object_actions, resources::Kind, text, url_encode, PodRef, Scope, PAGE,
};
use crate::store::Store;
use futures_util::{stream, StreamExt};
use serde::Serialize;
use serde_json::Value;
use std::sync::Mutex;
use tauri::State;

pub(super) fn argo_destination(object: &Value) -> (bool, bool) {
    let desired = &object["spec"]["destination"];
    let observed = &object["status"]["sync"]["comparedTo"]["destination"];
    let current = desired.is_object() && desired == observed;
    (
        desired["server"] == "https://kubernetes.default.svc",
        current,
    )
}

pub(super) fn argo_resource(item: &Value) -> Option<GitOpsResourceRef> {
    GitOpsResourceRef::deserialize(item).ok()
}

pub(super) fn tracked_app<'a>(annotations: &'a Value, resource: &GitOpsResourceRef) -> Option<&'a str> {
    let (instance, rest) = annotations["argocd.argoproj.io/tracking-id"]
        .as_str()?
        .split_once(':')?;
    let self_reference = format!(
        "{}/{}:{}/{}",
        resource.group, resource.kind, resource.namespace, resource.name
    );
    (rest == self_reference && !instance.is_empty()).then_some(instance)
}

pub(in crate::kube) fn argo_tracking_hint(value: &Value) -> Option<String> {
    let meta = &value["metadata"];
    let (_, annotation) = meta["annotations"]["argocd.argoproj.io/tracking-id"]
        .as_str()?
        .split_once(':')?;
    let (group_kind, identity) = annotation.split_once(':')?;
    let (group, kind) = group_kind.split_once('/')?;
    let namespace = text(&meta["namespace"]);
    let name = text(&meta["name"]);
    let resource = GitOpsResourceRef {
        group: group.into(),
        kind: kind.into(),
        name: name.into(),
        namespace: namespace.into(),
        version: String::new(),
    };
    (label(namespace)
        && group_kind.len() <= 160
        && identity == format!("{namespace}/{name}")
        && resource.detail_path(&Scope::default()).is_some())
    .then(|| group_kind.to_owned())
}

const ARGO_DEFAULT_LABEL: &str = "app.kubernetes.io/instance";

pub(in crate::kube) fn argo_label_hint(value: &Value, group_kind: &str) -> Option<String> {
    let meta = &value["metadata"];
    let namespace = text(&meta["namespace"]);
    if !label(namespace) || !meta["labels"].as_object().is_some_and(|labels| labels.values().any(|label| argo_instance_parts(text(label)).is_some())) {
        return None;
    }
    Some(group_kind.to_owned())
}

pub(super) fn argo_instance_parts(instance: &str) -> Option<(&str, &str)> {
    let (namespace, name) = instance.split_once('_').unwrap_or(("", instance));
    if (namespace.is_empty() && !instance.contains('_') || label(namespace))
        && name.len() <= 253 && name.split('.').all(crate::kube::dns_fragment)
    {
        Some((namespace, name))
    } else {
        None
    }
}

pub(super) fn argo_instance(namespace: &str, controller: &str, name: &str) -> String {
    if namespace == controller { name.to_owned() } else { format!("{namespace}_{name}") }
}

pub(super) fn argo_inventory_contains(app: &Value, target: &GitOpsResourceRef, compare_version: bool, allow_prune: bool) -> bool {
    app["status"]["resources"].as_array().into_iter().flatten().any(|item| {
        text(&item["group"]) == target.group && item["kind"] == target.kind
            && item["namespace"] == target.namespace && item["name"] == target.name
            && (!compare_version || text(&item["version"]) == target.version)
            && argo_tracks_resource(item) && item["health"]["status"] != "Missing" && item["hook"] != true
            && (allow_prune || item["requiresPruning"] != true)
    })
}

pub(super) fn argo_label_matches(config: &Value, live: &Value, instance: &str) -> bool {
    let settings = &config["data"];
    let key = settings["application.instanceLabelKey"].as_str().filter(|key| !key.is_empty()).unwrap_or(ARGO_DEFAULT_LABEL);
    let installation = text(&live["metadata"]["annotations"]["argocd.argoproj.io/installation-id"]);
    settings["application.resourceTrackingMethod"] == "label" && live["metadata"]["labels"][key] == instance
        && (installation.is_empty() || settings["installationID"] == installation)
}

pub(super) async fn argo_tracking_config(scope: &Scope, controller: &str) -> Result<Value, String> {
    object_actions::read_object(scope, &format!("/api/v1/namespaces/{controller}/configmaps/argocd-cm"),
        "argocd-cm", None, controller).await
}

pub(super) async fn argo_verify_tracking(scope: &Scope, app: &Value, resource: &GitOpsResourceRef, live: &Value,
    controller: &str, instance: &str, annotation_applies: bool) -> Result<bool, String> {
    let config = argo_tracking_config(scope, controller).await;
    argo_tracking_matches(config.as_ref(), app, resource, live, instance, annotation_applies)
}

pub(super) fn argo_tracking_matches(config: Result<&Value, &String>, app: &Value, resource: &GitOpsResourceRef, live: &Value,
    instance: &str, annotation_applies: bool) -> Result<bool, String> {
    let installation = live["metadata"]["annotations"]["argocd.argoproj.io/installation-id"].as_str();
    let config = match config {
        Ok(config) => config,
        Err(_) if annotation_applies && installation.is_none() => return Ok(true),
        Err(error) => return Err(error.clone()),
    };
    if config["data"]["application.resourceTrackingMethod"] == "label" {
        return Ok(argo_inventory_contains(app, resource, false, false) && argo_label_matches(config, live, instance));
    }
    Ok(annotation_applies && installation.is_none_or(|id| config["data"]["installationID"] == id))
}


#[derive(Serialize)]
pub struct ArgoOwner {
    pub(super) kind: &'static str,
    pub(super) name: String,
    pub(super) namespace: String,
    pub(super) uid: String,
}

#[tauri::command]
pub async fn kube_argo_owner(
    scope: Scope,
    target: PodRef,
    group: String,
    kind: String,
    profiles: State<'_, aks::Profiles>,
) -> Result<Option<ArgoOwner>, String> {
    target.validate()?;
    let scope = scope.bind(&profiles)?;
    if !label(&scope.namespace) {
        return Err("请选择资源的命名空间。".into());
    }
    let resource = GitOpsResourceRef {
        group,
        kind,
        name: target.name,
        namespace: scope.namespace.clone(),
        version: String::new(),
    };
    let path = resource
        .detail_path(&scope)
        .ok_or("暂不支持查询该资源的 Argo CD 归属。")??;
    let live = object_actions::read_object(
        &scope,
        &format!("{path}/{}", resource.name),
        &resource.name,
        Some(&target.uid),
        &resource.namespace,
    )
    .await?;
    let annotations = &live["metadata"]["annotations"];
    let annotation = tracked_app(annotations, &resource)
        .and_then(argo_instance_parts)
        .map(|(ns, name)| (ns.to_owned(), name.to_owned()));
    let mut options: std::collections::HashSet<(String, String)> = live["metadata"]["labels"]
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(_, value)| argo_instance_parts(text(value)))
        .map(|(ns, name)| (ns.to_owned(), name.to_owned()))
        .collect();
    options.extend(annotation);
    if options.is_empty() {
        return Ok(None);
    }
    if options.len() > 20 {
        return Err("资源的候选归属标签超过 20 项，无法完整核对。".into());
    }
    let mut applications = Vec::new();
    let responses = stream::iter(options.into_iter().map(|(namespace, name)| {
        let lookup = Scope { namespace: namespace.clone(), ..scope.clone() };
        async move {
            let collection = Kind::ArgoApplications.route(&lookup)?;
            if namespace.is_empty() {
                let selector = url_encode(&format!("metadata.name={name}"));
                let list = match lookup.list_pages(&format!("{collection}?limit={PAGE}&fieldSelector={selector}")).await {
                    Ok(value) => value,
                    Err(error) if error.contains("the server could not find the requested resource") => return Ok(Vec::new()),
                    Err(error) => return Err(error),
                };
                if crate::kube::continuation(&list).is_some() {
                    return Err("存在许多同名应用，无法完整核对归属。".into());
                }
                Ok(crate::kube::list(&list)?.iter().filter(|item| item["metadata"]["name"] == name).cloned().collect())
            } else {
                match lookup.get_api(&format!("{collection}/{name}"), 8 * 1024 * 1024).await {
                    Ok(data) => {
                        let value = json(&data)?;
                        if value["metadata"]["namespace"] != namespace || value["metadata"]["name"] != name {
                            return Err("Application 标识已变化。".into());
                        }
                        Ok(vec![value])
                    }
                    Err(error) if error.contains("(NotFound)") => Ok(Vec::new()),
                    Err(error) => Err(error),
                }
            }
        }
    })).buffered(3).collect::<Vec<_>>().await;
    let mut denied = None;
    for result in responses {
        match result {
            Ok(items) => applications.extend(items),
            Err(error) if error.contains("(Forbidden)") => denied = Some(error),
            Err(error) => return Err(error),
        }
    }
    let mut matches = Vec::new();
    for app in &applications {
        let meta = &app["metadata"];
        let ns = text(&meta["namespace"]);
        let name = text(&meta["name"]);
        let controller = text(&app["status"]["controllerNamespace"]);
        if !label(ns)
            || !label(controller)
            || argo_destination(app) != (true, true)
        {
            continue;
        }
        let expected = argo_instance(ns, controller, name);
        let annotation_applies = tracked_app(annotations, &resource) == Some(expected.as_str());
        if !argo_inventory_contains(app, &resource, false, annotation_applies) {
            continue;
        }
        let confirmed = argo_verify_tracking(&scope, app, &resource, &live, controller, &expected, annotation_applies).await?;
        if !confirmed || matches.iter().any(|owner: &ArgoOwner| owner.uid == meta["uid"]) {
            continue;
        }
        let uid = text(&meta["uid"]);
        if !uid.is_empty() {
            matches.push(ArgoOwner {
                kind: "ArgoApplication",
                name: name.into(),
                namespace: ns.into(),
                uid: uid.into(),
            });
        }
    }
    if matches.len() > 1 {
        return Err("发现多个同名 Argo CD 应用，无法唯一确认归属。".into());
    }
    if matches.is_empty() {
        if let Some(error) = denied {
            return Err(error);
        }
    }
    Ok(matches.pop())
}


pub(super) async fn argo_application_health(
    scope: &Scope,
    app: &Value,
    target: &PodRef,
) -> Result<Value, String> {
    let controller = text(&app["status"]["controllerNamespace"]);
    if !label(controller) {
        return Err("控制器尚未上报自己的命名空间。".into());
    }
    let fingerprint = scope.tool_config().await?;
    let temp = tempfile::tempdir().map_err(|error| error.to_string())?;
    let config = scoped_argocd_config(scope, fingerprint, &temp, controller).await?;
    let client = temp.path().join("argocd");
    let response = run_cli(
        "argocd",
        &[
            "--core",
            "--kube-context",
            &scope.context,
            "--config",
            client.to_str().ok_or("配置路径无效。")?,
            "app",
            "get",
            &target.name,
            "--app-namespace",
            &scope.namespace,
            "--output",
            "json",
        ],
        8 * 1024 * 1024,
        16,
        Some(config.as_os_str()),
    )
    .await?;
    let result = json(&response)?;
    let meta = &result["metadata"];
    if meta["uid"] != target.uid
        || meta["name"] != target.name
        || meta["namespace"] != scope.namespace
        || meta["resourceVersion"] != app["metadata"]["resourceVersion"]
    {
        return Err("读取资源树时 Application 已更新，请刷新。".into());
    }
    Ok(result)
}

pub(super) fn argo_tracks_resource(item: &Value) -> bool {
    !text(&item["status"]).is_empty() || item["requiresPruning"] == true
}


#[derive(Serialize)]
pub struct ArgoDiagnostics {
    pub(super) version: String,
    pub(super) sync: String,
    pub(super) health: String,
    pub(super) operation: String,
    pub(super) message: String,
    pub(super) conditions: Vec<(String, String)>,
    pub(super) scope_notice: String,
    pub(super) target_endpoint: Option<String>,
    pub(super) alias_scope: Option<Scope>,
    pub(super) uses_alias: bool,
    pub(super) live_scope: Option<Scope>,
    app_events: ArgoEvents,
    pub(super) reported: bool,
    pub(super) total: usize,
    items: Vec<ArgoLiveCheck>,
}

#[derive(Default, Serialize)]
struct ArgoEvents {
    items: Vec<crate::kube::Event>,
    limited: bool,
    error: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ArgoLiveCheck {
    #[serde(flatten)]
    target: GitOpsResourceRef,
    reported_sync: String,
    reported_health: String,
    state: &'static str,
    uid: String,
    summary: String,
    events: ArgoEvents,
}

async fn argo_diagnostic_events(scope: Scope, target: PodRef) -> ArgoEvents {
    match crate::kube::read_events(scope, target).await {
        Ok(mut page) => {
            let limited = page.limited || page.items.len() > 4;
            page.items.truncate(4);
            ArgoEvents { items: page.items, limited, error: String::new() }
        }
        Err(error) => ArgoEvents { error: error.chars().take(400).collect(), ..ArgoEvents::default() },
    }
}

pub(super) fn argo_live_summary(resource: &GitOpsResourceRef, live: &Value) -> String {
    if resource.kind == "Deployment" {
        if let Ok(deployment) = crate::kube::deployment(live) {
            let state = match deployment.status {
                "failed" => "失败",
                "progressing" => "更新中",
                "paused" => "已暂停",
                "terminating" => "删除中",
                "scaledDown" => "已缩至 0",
                _ => "就绪",
            };
            let mut summary = format!("{state} · 就绪 {}/{} · 可用 {}", deployment.ready, deployment.desired, deployment.available);
            if !deployment.reason.is_empty() {
                summary.push_str(&format!(" · {}", deployment.reason));
            }
            return summary;
        }
    }
    if resource.kind == "Pod" {
        if let Ok(pod) = crate::kube::pod(live) {
            let ready = pod.containers.iter().filter(|container| container.ready).count();
            let mut summary = format!("{} · 就绪容器 {ready}/{}", pod.phase, pod.containers.len());
            let reason = if pod.reason.is_empty() {
                pod.containers.iter().find(|container| !container.reason.is_empty() && !container.ready)
                    .map(|container| container.reason.as_str()).unwrap_or_default()
            } else {
                &pod.reason
            };
            if !reason.is_empty() {
                summary.push_str(&format!(" · {reason}"));
            }
            return summary;
        }
    }
    let status = &live["status"];
    if let (Some(ready), Some(desired)) = match resource.kind.as_str() {
        "StatefulSet" | "ReplicaSet" => (status["readyReplicas"].as_u64().or(Some(0)), live["spec"]["replicas"].as_u64()),
        "DaemonSet" => (status["numberReady"].as_u64().or(Some(0)), status["desiredNumberScheduled"].as_u64()),
        _ => (None, None),
    } {
        return format!("就绪 {ready}/{desired}");
    }
    text(&status["phase"]).chars().take(80).collect()
}


async fn argo_live_check(scope: &Scope, app: &Value, config: Option<&Result<Value, String>>, instance: &str,
    descriptor: &Value, target: GitOpsResourceRef) -> ArgoLiveCheck {
    let mut check = ArgoLiveCheck {
        target, reported_sync: text(&descriptor["status"]).chars().take(60).collect(),
        reported_health: text(&descriptor["health"]["status"]).chars().take(60).collect(),
        state: "notChecked", uid: String::new(), summary: String::new(), events: ArgoEvents::default(),
    };
    let Some(config) = config else { return check };
    let resource = &check.target;
    if !label(&resource.namespace) || descriptor["hook"] == true || !argo_tracks_resource(descriptor)
        || resource.name.len() > 253 || !resource.name.split('.').all(crate::kube::dns_fragment) {
        return check;
    }
    let target_scope = Scope { namespace: resource.namespace.clone(), ..scope.clone() };
    let Some(Ok(path)) = resource.detail_path(&target_scope) else { return check };
    let path = format!("{path}/{}", resource.name);
    let live = match object_actions::read_object(&target_scope, &path, &resource.name, None, &resource.namespace).await {
        Ok(object) if object["kind"] == resource.kind => object,
        Ok(_) => { check.state = "unverified"; return check; }
        Err(error) => {
            check.state = if error.contains("(NotFound)") && !error.contains("could not find the requested resource") {
                "missing"
            } else { "unavailable" };
            if check.state == "unavailable" { check.summary = error.chars().take(400).collect(); }
            return check;
        }
    };
    let annotation = tracked_app(&live["metadata"]["annotations"], resource) == Some(instance);
    match argo_tracking_matches(config.as_ref(), app, resource, &live, instance, annotation) {
        Ok(true) => {}
        Ok(false) => { check.state = "unverified"; return check; }
        Err(error) => {
            check.state = "unavailable";
            check.summary = error.chars().take(400).collect();
            return check;
        }
    }
    let identity = PodRef { name: resource.name.clone(), uid: text(&live["metadata"]["uid"]).into() };
    if identity.validate().is_err() {
        check.state = "unverified";
        return check;
    }
    check.state = "verified";
    check.uid = identity.uid.clone();
    check.summary = argo_live_summary(resource, &live);
    check.events = argo_diagnostic_events(target_scope, identity).await;
    check
}

const ARGO_LOCAL_SERVER: &str = "https://kubernetes.default.svc";
pub(crate) const ARGO_ALIAS_PREFIX: &str = "kube.argo.address.";

#[derive(Serialize, Deserialize)]
struct ArgoAddressBinding {
    scope: Scope,
    cluster_uid: String,
}

pub(super) fn argo_alias_key(scope: &Scope, controller: &str, endpoint: &str) -> Option<String> {
    let identity = scope.connection_id.as_deref()?;
    Some(format!("{ARGO_ALIAS_PREFIX}{}", serde_json::json!([scope.context, scope.profile, identity, controller, endpoint])))
}

pub(super) async fn argo_diagnostic_endpoint(scope: &Scope, app: &Value, controller: &str) -> Result<String, String> {
    let desired = &app["spec"]["destination"];
    let observed = &app["status"]["sync"]["comparedTo"]["destination"];
    if !observed.is_object() || text(&desired["namespace"]) != text(&observed["namespace"]) {
        return Err("控制器尚未确认当前部署目标。".into());
    }
    let name = text(&desired["name"]);
    let server = text(&desired["server"]);
    let observed_name = text(&observed["name"]);
    let observed_server = text(&observed["server"]);
    if !name.is_empty() && !server.is_empty() {
        return Err("Application 同时设置了目标名称和 API 地址。".into());
    }
    let endpoint = if name.is_empty() {
        crate::kube::kube_api_endpoint(server).ok_or("Application 没有可核对的目标 API 地址。")?
    } else {
        if !observed_name.is_empty() && name != observed_name {
            return Err("控制器尚未确认当前部署目标。".into());
        }
        let registry = Scope { namespace: controller.into(), ..scope.clone() };
        let kind = Kind::ArgoClusters;
        let route = format!("{}?limit={PAGE}{}", kind.route(&registry)?, kind.argo_secret_query());
        let secrets = registry.list_pages(&route).await
            .map_err(|_| "无法读取 Argo CD 的已注册集群，不能按名称确认部署目标。")?;
        if crate::kube::continuation(&secrets).is_some() {
            return Err("Argo CD 集群注册列表不完整，无法确认部署目标。".into());
        }
        let mut matches = list(&secrets)?.iter().filter(|secret|
            secret["metadata"]["labels"]["argocd.argoproj.io/secret-type"] == "cluster"
                && argo_secret_field(secret, "name") == name);
        match (matches.next(), matches.next()) {
            (Some(secret), None) => crate::kube::kube_api_endpoint(&argo_secret_field(secret, "server"))
                .ok_or("Argo CD 注册集群的 API 地址无效。")?,
            (None, None) if name == "in-cluster" => {
                let config = argo_tracking_config(scope, controller).await
                    .map_err(|_| "无法确认默认的集群内连接。")?;
                if config["data"]["cluster.inClusterEnabled"] == "false" {
                    return Err("Argo CD 禁用了默认的集群内连接。".into());
                }
                ARGO_LOCAL_SERVER.into()
            }
            _ => return Err("Argo CD 注册列表中没有唯一的同名集群。".into()),
        }
    };
    if !observed_server.is_empty() {
        if crate::kube::kube_api_endpoint(observed_server).as_deref() != Some(&endpoint) || name.is_empty() && !observed_name.is_empty() {
            return Err("控制器尚未确认当前部署目标。".into());
        }
    } else if name.is_empty() || observed_name != name {
        return Err("控制器尚未确认当前部署目标。".into());
    }
    Ok(endpoint)
}

pub(super) async fn bind_argo_destination(scope: Scope, profiles: &aks::Profiles, endpoint: &str, binding_uid: Option<&str>) -> Result<(Scope, Option<u64>), String> {
    if scope.connection_id.is_none() {
        return Err("请重新读取目标集群连接。".into());
    }
    let scope = scope.bind(profiles)?;
    let fingerprint = scope.tool_config().await?;
    if let Some(expected) = binding_uid {
        if scope.cluster_uid(fingerprint).await? != expected {
            return Err("目标集群的 UID 已变化，请检查连接后重新绑定 API 地址。".into());
        }
    } else {
        let snapshot = scope.snapshot_config(fingerprint)?;
        let context = format!("--context={}", scope.context);
        let server = run_cli("kubectl", &["config", "view", "--minify", &context,
            "-o=jsonpath={.clusters[0].cluster.server}"], 16 * 1024, 8, scope.command_config(&snapshot)).await?;
        if crate::kube::kube_api_endpoint(std::str::from_utf8(&server).unwrap_or_default()).as_deref() != Some(endpoint) {
            return Err("所选连接的 Kubernetes API 地址与 Argo CD 部署目标不一致。".into());
        }
    }
    scope.verify_source(profiles)?;
    scope.verify_tool_config(fingerprint)?;
    Ok((scope, fingerprint))
}

#[tauri::command]
pub async fn kube_argo_bind_address(
    scope: Scope, target: PodRef, endpoint: String, remote: Option<Scope>,
    profiles: State<'_, aks::Profiles>, store: State<'_, Mutex<Store>>,
) -> Result<(), String> {
    let scope = scope.bind(&profiles)?;
    let fingerprint = scope.tool_config().await?;
    let app = read_object(&scope, Kind::ArgoApplications, &target).await?;
    let controller = text(&app["status"]["controllerNamespace"]);
    if !label(controller) || endpoint == ARGO_LOCAL_SERVER || argo_diagnostic_endpoint(&scope, &app, controller).await? != endpoint {
        return Err("Application 的部署目标已变化，请重新核对。".into());
    }
    let key = argo_alias_key(&scope, controller, &endpoint).ok_or("请重新读取 Argo CD 所在的集群连接。")?;
    let previous = store.lock().map_err(|e| e.to_string())?.setting_get(&key)?;
    let binding = if let Some(remote) = remote {
        let cluster_uid = crate::kube::kube_cluster_uid(remote.clone(), profiles.clone()).await
            .map_err(|error| format!("无法读取目标集群的 kube-system 命名空间以确认 UID：{error}"))?;
        // Recheck the Application after waiting on the independent destination API.
        let current = read_object(&scope, Kind::ArgoApplications, &target).await?;
        if current["status"]["controllerNamespace"] != controller
            || argo_diagnostic_endpoint(&scope, &current, controller).await? != endpoint {
            return Err("Application 的部署目标已变化，请重新核对。".into());
        }
        Some(ArgoAddressBinding { scope: Scope { namespace: String::new(), ..remote }, cluster_uid })
    } else {
        None
    };
    scope.verify_source(&profiles)?;
    scope.verify_tool_config(fingerprint)?;
    let value = serde_json::to_string(&binding).map_err(|e| e.to_string())?;
    store.lock().map_err(|e| e.to_string())?.setting_compare_set(&key, previous.as_deref(), &value)
}

#[tauri::command]
pub async fn kube_argo_diagnostics(
    scope: Scope,
    target: PodRef,
    offset: Option<usize>,
    version: Option<String>,
    remote: Option<Scope>,
    profiles: State<'_, aks::Profiles>,
    store: State<'_, Mutex<Store>>,
) -> Result<ArgoDiagnostics, String> {
    const CHECKS: usize = 8;
    let scope = scope.bind(&profiles)?;
    let fingerprint = scope.tool_config().await?;
    let app = read_object(&scope, Kind::ArgoApplications, &target).await?;
    let live_version = text(&app["metadata"]["resourceVersion"]);
    let offset = offset.unwrap_or(0);
    if offset > 0 && version.as_deref() != Some(live_version) {
        return Err("Application 已更新，请重新核对。".into());
    }
    let controller = text(&app["status"]["controllerNamespace"]);
    let endpoint = if label(controller) { argo_diagnostic_endpoint(&scope, &app, controller).await }
        else { Err("控制器尚未报告管理命名空间。".into()) };
    scope.verify_source(&profiles)?;
    scope.verify_tool_config(fingerprint)?;
    let alias: Option<ArgoAddressBinding> = match endpoint.as_deref() {
        Ok(server) if server != ARGO_LOCAL_SERVER => match argo_alias_key(&scope, controller, server) {
            Some(key) => store.lock().map_err(|e| e.to_string())?.setting_get(&key)?
                .map(|raw| serde_json::from_str(&raw).map_err(|e| format!("无法读取本机的 Argo CD API 地址绑定：{e}")))
                .transpose()?.flatten(),
            None => None,
        },
        _ => None,
    };
    let uses_alias = remote.is_none() && alias.is_some();
    let mut remote_binding = None;
    let scope_notice = match endpoint.as_deref() {
        Err(reason) => reason.clone(),
        Ok(ARGO_LOCAL_SERVER) => String::new(),
        Ok(server) => match remote.or_else(|| alias.as_ref().map(|binding| binding.scope.clone())) {
            Some(remote) => match bind_argo_destination(remote, &profiles, server,
                alias.as_ref().filter(|_| uses_alias).map(|binding| binding.cluster_uid.as_str())).await {
                Ok(binding) => { remote_binding = Some(binding); String::new() }
                Err(reason) if uses_alias => format!("无法使用已绑定的目标集群：{reason}"),
                Err(reason) => reason,
            },
            None => "选择 API 地址匹配的目标集群连接。".into(),
        },
    };
    let (config, app_events, tree) = tokio::join!(
        async { if scope_notice.is_empty() { Some(argo_tracking_config(&scope, controller).await) } else { None } },
        async { if offset == 0 { argo_diagnostic_events(scope.clone(), target.clone()).await } else { ArgoEvents::default() } },
        async { if app["status"]["resourceHealthSource"] == "appTree" { argo_application_health(&scope, &app, &target).await.ok() } else { None } },
    );
    let status = &app["status"];
    let resources = tree.as_ref().unwrap_or(&app)["status"]["resources"].as_array();
    let mut descriptors: Vec<_> = resources.into_iter().flatten().filter_map(|item| argo_resource(item).map(|resource| (item, resource))).collect();
    descriptors.sort_by_key(|(item, resource)| {
        let attention = matches!(text(&item["health"]["status"]), "Degraded" | "Missing" | "Progressing" | "Unknown")
            || item["status"] == "OutOfSync" || item["requiresPruning"] == true;
        let workload = matches!(resource.kind.as_str(), "Deployment" | "Pod" | "Rollout" | "StatefulSet" | "DaemonSet" | "Job");
        (!attention, !workload)
    });
    let total = descriptors.len();
    let instance = argo_instance(&scope.namespace, controller, &target.name);
    let page: Vec<_> = descriptors.into_iter().skip(offset).take(CHECKS)
        .map(|(item, resource)| (item.clone(), resource)).collect();
    let live_scope = remote_binding.as_ref().map_or(&scope, |(remote, _)| remote);
    let (scope_ref, app_ref, tracking, instance_ref) = (live_scope, &app, config.as_ref(), instance.as_str());
    let items = stream::iter(page)
        .map(|(item, resource)| async move { argo_live_check(scope_ref, app_ref, tracking, instance_ref, &item, resource).await })
        .buffered(4).collect().await;
    scope.verify_source(&profiles)?;
    scope.verify_tool_config(fingerprint)?;
    if let Some((remote, fingerprint)) = &remote_binding {
        remote.verify_source(&profiles)?;
        remote.verify_tool_config(*fingerprint)?;
    }
    Ok(ArgoDiagnostics {
        version: live_version.into(), sync: text(&status["sync"]["status"]).chars().take(60).collect(),
        health: text(&status["health"]["status"]).chars().take(60).collect(),
        operation: text(&status["operationState"]["phase"]).chars().take(60).collect(),
        message: text(&status["operationState"]["message"]).chars().take(600).collect(),
        conditions: status["conditions"].as_array().into_iter().flatten().take(8).map(|condition|
            (text(&condition["type"]).chars().take(80).collect(), text(&condition["message"]).chars().take(600).collect())).collect(),
        target_endpoint: endpoint.ok().filter(|server| server != ARGO_LOCAL_SERVER),
        alias_scope: alias.map(|binding| binding.scope), uses_alias,
        live_scope: scope_notice.is_empty().then(|| live_scope.clone()),
        scope_notice, app_events, reported: resources.is_some(), total, items,
    })
}
