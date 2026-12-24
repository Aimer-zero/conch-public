pub mod files;
mod forward;
mod forward_native;
mod shell;

pub use files::*;
pub use forward::*;
pub use shell::*;
pub(super) use shell::terminal_id;

use super::{
    aks, json, list, pods_page, resources, text, url_encode, Page, Pod, PodRef, Scope, PAGE,
};
use serde::Serialize;
use serde_json::Value;
use tauri::State;

pub(super) const READ_LIMIT: usize = 8 * 1024 * 1024;

#[tauri::command]
pub async fn kube_pod_detail(
    scope: Scope,
    target: PodRef,
    profiles: State<'_, aks::Profiles>,
) -> Result<Pod, String> {
    target.current(&scope.bind(&profiles)?).await
}

pub(super) async fn check_node(scope: &Scope, target: &PodRef) -> Result<(), String> {
    target.validate()?;
    let path = format!("/api/v1/nodes/{}", target.name);
    let node = json(&scope.get_api(&path, READ_LIMIT).await?)?;
    if node["metadata"]["uid"] != target.uid {
        return Err("节点已被替换，请刷新节点列表。".into());
    }
    Ok(())
}

async fn node_pods(scope: &Scope, target: &PodRef, cursor: Option<String>) -> Result<Page<Pod>, String> {
    check_node(scope, target).await?;
    let field = url_encode(&format!("spec.nodeName={}", target.name));
    let path = scope.collection_path(
        "/api/v1",
        &format!("pods?fieldSelector={field}&limit={PAGE}"),
    )?;
    let value = scope.list_pages_from(&path, cursor).await?;
    check_node(scope, target).await?;
    pods_page(&value, |item| item["spec"]["nodeName"] == target.name)
}

#[tauri::command]
pub async fn kube_node_pods(
    scope: Scope,
    target: PodRef,
    cursor: Option<String>,
    profiles: State<'_, aks::Profiles>,
) -> Result<Page<Pod>, String> {
    node_pods(&scope.bind(&profiles)?, &target, cursor).await
}

#[derive(Serialize)]
pub(super) struct VolumeClaim {
    name: String,
    ephemeral: bool,
}

pub(super) fn volume_claims(pod: &Value) -> impl Iterator<Item = VolumeClaim> + '_ {
    let pod_name = text(&pod["metadata"]["name"]);
    pod["spec"]["volumes"].as_array().into_iter().flatten().filter_map(move |volume| {
        if let Some(name) = volume["persistentVolumeClaim"]["claimName"].as_str() {
            Some(VolumeClaim { name: name.into(), ephemeral: false })
        } else if volume["ephemeral"]["volumeClaimTemplate"].is_object() {
            Some(VolumeClaim { name: format!("{pod_name}-{}", text(&volume["name"])), ephemeral: true })
        } else {
            None
        }
    })
}

pub(super) fn ephemeral_claim_owner(claim: &Value) -> Option<PodRef> {
    let owner = super::controller(claim)?;
    (owner["kind"] == "Pod" && owner["apiVersion"] == "v1").then(|| PodRef {
        name: text(&owner["name"]).into(), uid: text(&owner["uid"]).into(),
    }).filter(|target| target.validate().is_ok())
}

fn references_claim(pod: &Value, claim: &Value) -> bool {
    let metadata = &claim["metadata"];
    let pod_metadata = &pod["metadata"];
    let owner = ephemeral_claim_owner(claim);
    pod_metadata["namespace"] == metadata["namespace"] && volume_claims(pod).any(|reference|
        metadata["name"] == reference.name && (!reference.ephemeral || owner.as_ref().is_some_and(|owner|
            pod_metadata["name"] == owner.name && pod_metadata["uid"] == owner.uid)))
}

#[tauri::command]
pub async fn kube_claim_pods(
    scope: Scope,
    target: PodRef,
    cursor: Option<String>,
    profiles: State<'_, aks::Profiles>,
) -> Result<Page<Pod>, String> {
    target.validate().map_err(|_| "PVC 标识无效，请刷新 PVC 列表。".to_string())?;
    let scope = scope.bind(&profiles)?;
    if scope.namespace.is_empty() {
        return Err("请选择 PVC 的命名空间。".into());
    }
    let route = resources::Kind::PersistentVolumeClaims.route(&scope)?;
    let path = format!("{route}/{}", target.name);
    let read = || super::object_actions::read_object(&scope, &path, &target.name, Some(&target.uid), &scope.namespace);
    read().await?;
    let pod_path = scope.collection_path("/api/v1", &format!("pods?limit={PAGE}"))?;
    let value = scope.list_pages_from(&pod_path, cursor).await?;
    let claim = read().await?;
    pods_page(&value, |item| references_claim(item, &claim))
}


#[derive(Serialize)]
struct PodLink {
    name: String,
    uid: String,
    namespace: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Endpoint {
    slice: String,
    slice_uid: String,
    addresses: Vec<String>,
    ports: String,
    node: String,
    zone: String,
    serving: Option<bool>,
    state: &'static str,
    pod: Option<PodLink>,
}

pub(super) fn slice_ports(slice: &Value) -> String {
    slice["ports"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|port| {
            Some(format!(
                "{}/{}",
                port["port"].as_u64()?,
                port["protocol"].as_str().unwrap_or("TCP")
            ))
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn slice_endpoints<'a>(
    slice: &'a Value,
    namespace: &'a str,
) -> impl Iterator<Item = Endpoint> + 'a {
    let meta = &slice["metadata"];
    let ports = slice_ports(slice);
    slice["endpoints"]
        .as_array()
        .into_iter()
        .flatten()
        .map(move |endpoint| {
            let reference = &endpoint["targetRef"];
            let reference_namespace = reference["namespace"].as_str().unwrap_or(namespace);
            let pod = PodRef {
                name: text(&reference["name"]).into(),
                uid: text(&reference["uid"]).into(),
            };
            let pod = (reference["kind"] == "Pod"
                && reference_namespace == namespace
                && pod.validate().is_ok())
            .then(|| PodLink {
                name: pod.name,
                uid: pod.uid,
                namespace: reference_namespace.into(),
            });
            let conditions = &endpoint["conditions"];
            Endpoint {
                slice: text(&meta["name"]).into(),
                slice_uid: text(&meta["uid"]).into(),
                addresses: endpoint["addresses"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|v| v.as_str().map(str::to_owned))
                    .collect(),
                ports: ports.clone(),
                node: text(&endpoint["nodeName"]).into(),
                zone: text(&endpoint["zone"]).into(),
                serving: conditions["serving"].as_bool(),
                state: if conditions["terminating"] == true {
                    "terminating"
                } else if conditions["ready"] == true {
                    "ready"
                } else if conditions["ready"] == false {
                    "unready"
                } else {
                    "unknown"
                },
                pod,
            }
        })
}

const MAX_ENDPOINTS: usize = 1000;
pub(super) const ENDPOINT_SERVICE_LABEL: &str = "kubernetes.io/service-name";

pub(super) fn service_endpoint_selector(name: &str) -> String {
    url_encode(&format!("{ENDPOINT_SERVICE_LABEL}={name}"))
}

pub(super) async fn check_endpoint_service(scope: &Scope, target: &PodRef) -> Result<(), String> {
    target.validate()?;
    if scope.namespace.is_empty() {
        return Err("请选择 Service 的命名空间。".into());
    }
    let resource = format!("services/{}", target.name);
    let service = scope.get_json(&resource).await?;
    let meta = &service["metadata"];
    if meta["uid"] != target.uid || meta["name"] != target.name || meta["namespace"] != scope.namespace {
        return Err("Service 已被替换，请刷新列表。".into());
    }
    Ok(())
}

async fn endpoints(scope: &Scope, target: &PodRef) -> Result<Page<Endpoint>, String> {
    check_endpoint_service(scope, target).await?;
    let selector = service_endpoint_selector(&target.name);
    let route = scope.collection_path(
        "/apis/discovery.k8s.io/v1",
        &format!("endpointslices?labelSelector={selector}&limit={PAGE}"),
    )?;
    let value = scope.list_pages(&route).await?;
    let mut items = Vec::new();
    let mut limited = !text(&value["metadata"]["continue"]).is_empty();
    for slice in list(&value)? {
        let meta = &slice["metadata"];
        if meta["labels"][ENDPOINT_SERVICE_LABEL] != target.name
            || meta["namespace"] != scope.namespace
            || meta["ownerReferences"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|owner| owner["kind"] == "Service" && owner["uid"] != target.uid)
        {
            continue;
        }
        let mut endpoints = slice_endpoints(slice, &scope.namespace);
        let remaining = MAX_ENDPOINTS - items.len();
        items.extend(endpoints.by_ref().take(remaining));
        if endpoints.next().is_some() {
            limited = true;
            break;
        }
    }
    check_endpoint_service(scope, target).await?;
    Ok(Page {
        items,
        limited,
        cursor: None,
        resource_version: super::resource_version(&value),
    })
}

#[tauri::command]
pub async fn kube_service_endpoints(
    scope: Scope,
    target: PodRef,
    profiles: State<'_, aks::Profiles>,
) -> Result<Page<Endpoint>, String> {
    endpoints(&scope.bind(&profiles)?, &target).await
}

#[tauri::command]
pub async fn kube_slice_endpoints(
    scope: Scope,
    target: PodRef,
    profiles: State<'_, aks::Profiles>,
) -> Result<Page<Endpoint>, String> {
    target.validate()?;
    let scope = scope.bind(&profiles)?;
    if scope.namespace.is_empty() {
        return Err("请选择 EndpointSlice 的命名空间。".into());
    }
    let route = resources::Kind::EndpointSlices.route(&scope)?;
    let object = super::object_actions::read_object(
        &scope, &format!("{route}/{}", target.name), &target.name, Some(&target.uid), &scope.namespace,
    ).await?;
    let mut endpoints = slice_endpoints(&object, &scope.namespace);
    let items = endpoints.by_ref().take(MAX_ENDPOINTS).collect();
    Ok(Page {
        items,
        limited: endpoints.next().is_some(),
        cursor: None,
        resource_version: None,
    })
}

#[derive(Serialize)]
pub struct PodSchedulingCondition {
    status: String,
    reason: String,
    message: String,
}

#[derive(Serialize)]
pub struct PodInspection {
    properties: Vec<(&'static str, String)>,
    labels: Vec<(String, String)>,
    annotations: Vec<String>,
    claims: Vec<String>,
    #[serde(rename = "priorityClass", skip_serializing_if = "str::is_empty")]
    priority_class: String,
    #[serde(rename = "runtimeClass", skip_serializing_if = "str::is_empty")]
    runtime_class: String,
    #[serde(rename = "schedulingCondition", skip_serializing_if = "Option::is_none")]
    scheduling_condition: Option<PodSchedulingCondition>,
    #[serde(rename = "karpenterNodePool", skip_serializing_if = "str::is_empty")]
    karpenter_node_pool: String,
    #[serde(rename = "deviceClaims", skip_serializing_if = "Vec::is_empty")]
    device_claims: Vec<PodDeviceClaim>,
    containers: Vec<ContainerInspection>,
}
#[derive(Serialize)]
struct PodDeviceClaim {
    name: String,
    claim: String,
    template: String,
    containers: Vec<String>,
}
#[derive(Serialize)]
pub struct ContainerInspection {
    name: String,
    properties: Vec<(&'static str, String)>,
    ports: Vec<ContainerPort>,
    environment: Vec<(String, &'static str)>,
}
#[derive(Serialize)]
pub struct ContainerPort {
    name: String,
    port: u16,
    protocol: String,
}

fn inspect_pod(value: &serde_json::Value) -> PodInspection {
    fn items(value: &serde_json::Value) -> &[serde_json::Value] {
        value.as_array().map(Vec::as_slice).unwrap_or_default()
    }
    let metadata = &value["metadata"];
    let status = &value["status"];
    let spec = &value["spec"];
    let mut properties: Vec<(&'static str, String)> = [
        ("Pod IP", &status["podIP"]),
        ("主机 IP", &status["hostIP"]),
        ("服务账号", &spec["serviceAccountName"]),
        ("创建时间", &metadata["creationTimestamp"]),
        ("重启策略", &spec["restartPolicy"]),
        ("调度器", &spec["schedulerName"]),
        ("抢占策略", &spec["preemptionPolicy"]),
    ]
    .into_iter()
    .filter_map(|(label, value)| {
        value
            .as_str()
            .filter(|v| !v.is_empty())
            .map(|v| (label, v.into()))
    })
    .collect();
    if let Some(priority) = spec["priority"].as_i64() {
        properties.push(("调度优先级", priority.to_string()));
    }
    for (label, key) in [("节点选择器", "nodeSelector"), ("Pod 额外开销", "overhead")] {
        let values = super::resources::pairs(&spec[key]);
        if !values.is_empty() {
            properties.push((label, values));
        }
    }
    let mut containers = Vec::new();
    for (list, states) in [
        ("containers", "containerStatuses"),
        ("initContainers", "initContainerStatuses"),
        ("ephemeralContainers", "ephemeralContainerStatuses"),
    ] {
        for item in items(&spec[list]) {
            let name = text(&item["name"]);
            let mut properties = vec![
                ("镜像", text(&item["image"]).into()),
                ("拉取策略", text(&item["imagePullPolicy"]).into()),
            ];
            if let Some(state) = items(&status[states])
                .iter()
                .find(|state| state["name"] == name)
            {
                let terminated = &state["lastState"]["terminated"];
                if let Some(code) = terminated["exitCode"].as_i64() {
                    properties.push((
                        "上次退出",
                        format!(
                            "{} · 退出码 {code}\n开始 {}\n结束 {}",
                            text(&terminated["reason"]),
                            text(&terminated["startedAt"]),
                            text(&terminated["finishedAt"])
                        ),
                    ));
                }
            }
            let format_pairs = |value: &serde_json::Value| {
                value
                    .as_object()
                    .into_iter()
                    .flatten()
                    .map(|(key, v)| format!("{key}={}", text(v)))
                    .collect::<Vec<_>>()
                    .join(" · ")
            };
            properties.extend([
                (
                    "资源请求",
                    item["resources"]["requests"]
                        .as_object()
                        .filter(|v| !v.is_empty())
                        .map_or_else(
                            || "—".into(),
                            |_| format_pairs(&item["resources"]["requests"]),
                        ),
                ),
                (
                    "资源上限",
                    item["resources"]["limits"]
                        .as_object()
                        .filter(|v| !v.is_empty())
                        .map_or_else(
                            || "—".into(),
                            |_| format_pairs(&item["resources"]["limits"]),
                        ),
                ),
            ]);
            let mounts = items(&item["volumeMounts"])
                .iter()
                .map(|mount| {
                    format!(
                        "{} ← {}{}",
                        text(&mount["mountPath"]),
                        text(&mount["name"]),
                        if mount["readOnly"] == true {
                            "（只读）"
                        } else {
                            ""
                        }
                    )
                })
                .collect::<Vec<_>>()
                .join("\n");
            properties.push(("挂载", mounts));
            for (label, key) in [
                ("存活探针", "livenessProbe"),
                ("就绪探针", "readinessProbe"),
                ("启动探针", "startupProbe"),
            ] {
                let probe = &item[key];
                let port = |action: &str| {
                    probe[action]["port"]
                        .as_str()
                        .map(str::to_owned)
                        .or_else(|| {
                            probe[action]["port"]
                                .as_u64()
                                .map(|value| value.to_string())
                        })
                        .unwrap_or_default()
                };
                let action = if probe["httpGet"].is_object() {
                    format!(
                        "{} :{}{}",
                        probe["httpGet"]["scheme"].as_str().unwrap_or("HTTP"),
                        port("httpGet"),
                        text(&probe["httpGet"]["path"])
                    )
                } else if probe["tcpSocket"].is_object() {
                    format!("TCP :{}", port("tcpSocket"))
                } else if probe["grpc"].is_object() {
                    format!("gRPC :{}", port("grpc"))
                } else if probe["exec"].is_object() {
                    "Exec".into()
                } else {
                    continue;
                };
                let period = probe["periodSeconds"].as_u64().unwrap_or(10);
                let timeout = probe["timeoutSeconds"].as_u64().unwrap_or(1);
                let delay = probe["initialDelaySeconds"].as_u64().unwrap_or_default();
                let success = probe["successThreshold"].as_u64().unwrap_or(1);
                let failure = probe["failureThreshold"].as_u64().unwrap_or(3);
                properties.push((
                    label,
                    format!("{action} · 间隔 {period}s · 超时 {timeout}s · 延迟 {delay}s · 成功 {success} 次 / 失败 {failure} 次"),
                ));
            }
            properties.retain(|(_, value)| !value.is_empty());
            let ports = items(&item["ports"])
                .iter()
                .filter_map(|port| {
                    Some(ContainerPort {
                        name: text(&port["name"]).into(),
                        port: u16::try_from(port["containerPort"].as_u64()?).ok()?,
                        protocol: port["protocol"].as_str().unwrap_or("TCP").into(),
                    })
                })
                .collect();
            let mut environment = items(&item["env"])
                .iter()
                .map(|env| {
                    let source = &env["valueFrom"];
                    let kind = if source["secretKeyRef"].is_object() {
                        "Secret"
                    } else if source["configMapKeyRef"].is_object() {
                        "ConfigMap"
                    } else if source.is_object() {
                        "运行时字段"
                    } else {
                        "容器配置"
                    };
                    (text(&env["name"]).into(), kind)
                })
                .collect::<Vec<_>>();
            for source in items(&item["envFrom"]) {
                for (key, label) in [("configMapRef", "ConfigMap"), ("secretRef", "Secret")] {
                    if let Some(name) = source[key]["name"].as_str() {
                        environment.push((name.into(), label));
                    }
                }
            }
            containers.push(ContainerInspection {
                name: name.into(),
                properties,
                ports,
                environment,
            });
        }
    }
    let mut claims: Vec<_> = items(&spec["volumes"])
        .iter()
        .map(|volume| text(&volume["persistentVolumeClaim"]["claimName"]))
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
        .collect();
    claims.sort_unstable();
    claims.dedup();
    let device_claims = items(&spec["resourceClaims"]).iter().take(128).filter_map(|entry| {
        let name = entry["name"].as_str().filter(|value| !value.is_empty())?;
        let template = text(&entry["resourceClaimTemplateName"]);
        let claim = if template.is_empty() { text(&entry["resourceClaimName"]) } else {
            items(&status["resourceClaimStatuses"]).iter().find(|entry| entry["name"] == name)
                .map_or("", |entry| text(&entry["resourceClaimName"]))
        };
        let containers = ["initContainers", "containers"].into_iter().flat_map(|key| items(&spec[key]))
            .filter(|container| items(&container["resources"]["claims"]).iter().any(|claim| claim["name"] == name))
            .filter_map(|container| container["name"].as_str().map(str::to_owned)).collect();
        Some(PodDeviceClaim { name: name.into(), claim: claim.into(), template: template.into(), containers })
    }).collect();
    let scheduling_condition = items(&status["conditions"])
        .iter()
        .find(|cond| cond["type"].as_str() == Some("PodScheduled"))
        .map(|cond| PodSchedulingCondition {
            status: text(&cond["status"]).into(),
            reason: text(&cond["reason"]).into(),
            message: text(&cond["message"]).into(),
        });
    let karpenter_node_pool = spec["nodeSelector"]["karpenter.sh/nodepool"]
        .as_str()
        .or_else(|| metadata["labels"]["karpenter.sh/nodepool"].as_str())
        .unwrap_or("")
        .to_string();
    PodInspection {
        properties,
        labels: metadata["labels"]
            .as_object()
            .into_iter()
            .flatten()
            .map(|(key, value)| (key.clone(), text(value).into()))
            .collect(),
        annotations: metadata["annotations"]
            .as_object()
            .into_iter()
            .flatten()
            .map(|(k, _)| k.clone())
            .collect(),
        claims,
        priority_class: text(&spec["priorityClassName"]).into(),
        runtime_class: text(&spec["runtimeClassName"]).into(),
        scheduling_condition,
        karpenter_node_pool,
        device_claims,
        containers,
    }
}

#[tauri::command]
pub async fn kube_inspect_pod(
    scope: Scope,
    target: PodRef,
    profiles: State<'_, aks::Profiles>,
) -> Result<PodInspection, String> {
    Ok(inspect_pod(
        &target.current_raw(&scope.bind(&profiles)?).await?,
    ))
}
