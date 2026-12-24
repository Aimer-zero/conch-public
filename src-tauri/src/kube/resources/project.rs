use super::*;
use crate::kube::text;
use serde_json::Value;

pub(in crate::kube) fn row(kind: Kind, value: &Value) -> Result<Row, String> {
    let meta = &value["metadata"];
    let spec = &value["spec"];
    let status = &value["status"];
    let name = text(&meta["name"]);
    let uid = text(&meta["uid"]);
    if name.is_empty() || uid.is_empty() {
        return Err("Kubernetes 资源缺少名称或 UID。".into());
    }
    let mut projected_links = None;
    let (columns, mut details, attention) = match kind {
        Kind::Pods => return Err("请选择 Pod 工作负载列表。".into()),
        Kind::Deployments => return Err("请选择 Deployment 工作负载列表。".into()),
        Kind::StatefulSets
        | Kind::DaemonSets
        | Kind::ReplicaSets
        | Kind::ReplicationControllers => {
            let daemon = matches!(kind, Kind::DaemonSets);
            let desired = if daemon {
                status["desiredNumberScheduled"].as_u64()
            } else {
                spec["replicas"].as_u64()
            }
            .unwrap_or(1);
            let ready = status[if daemon {
                "numberReady"
            } else {
                "readyReplicas"
            }]
            .as_u64()
            .unwrap_or(0);
            let current = status[if daemon {
                "currentNumberScheduled"
            } else {
                "replicas"
            }]
            .as_u64()
            .unwrap_or(0);
            let image = objects(&spec["template"]["spec"]["containers"])
                .map(|item| text(&item["image"]))
                .collect::<Vec<_>>()
                .join(", ");
            let owner = crate::kube::controller(value)
                .map(|owner| format!("{}/{}", text(&owner["kind"]), text(&owner["name"])))
                .unwrap_or_default();
            (
                [format!("{ready}/{desired}"), current.to_string(), image],
                vec![
                    ("控制器", owner),
                    ("服务", text(&spec["serviceName"]).into()),
                    ("更新策略", text(&spec["updateStrategy"]["type"]).into()),
                ],
                ready < desired,
            )
        }
        Kind::Jobs => {
            let succeeded = status["succeeded"].as_u64().unwrap_or(0);
            let failed = status["failed"].as_u64().unwrap_or(0);
            let active = status["active"].as_u64().unwrap_or(0);
            (
                [
                    format!("{succeeded}/{}", spec["completions"].as_u64().unwrap_or(1)),
                    active.to_string(),
                    failed.to_string(),
                ],
                vec![
                    ("开始时间", text(&status["startTime"]).into()),
                    ("完成时间", text(&status["completionTime"]).into()),
                    (
                        "已暂停",
                        if spec["suspend"] == true {
                            "是"
                        } else {
                            "否"
                        }
                        .into(),
                    ),
                ],
                failed > 0,
            )
        }
        Kind::CronJobs => (
            [
                text(&spec["schedule"]).into(),
                if spec["suspend"] == true {
                    "是"
                } else {
                    "否"
                }
                .into(),
                objects(&status["active"]).count().to_string(),
            ],
            vec![
                ("时区", text(&spec["timeZone"]).into()),
                ("最近调度", text(&status["lastScheduleTime"]).into()),
                ("并发策略", text(&spec["concurrencyPolicy"]).into()),
            ],
            false,
        ),
        Kind::KedaScaledObjects | Kind::KedaScaledJobs => {
            projected_links = Some(keda_auth::references(spec, text(&meta["namespace"])));
            crate::kube::scaling::controller_row(kind, value)
        }
        Kind::KedaTriggerAuthentications | Kind::KedaClusterTriggerAuthentications => keda_auth::projection(spec, status),
        Kind::KarpenterNodePools => {
            let class_ref = &spec["template"]["spec"]["nodeClassRef"];
            let class_name = text(&class_ref["name"]);
            if !class_name.is_empty() {
                let class_kind = text(&class_ref["kind"]);
                projected_links = Some(vec![Related {
                    kind: if class_kind.is_empty() {
                        "NodeClass".into()
                    } else {
                        class_kind.into()
                    },
                    name: class_name.into(),
                    namespace: String::new(),
                    uid: String::new(),
                }]);
            }
            crate::kube::scaling::controller_row(kind, value)
        }
        Kind::KarpenterNodeClasses => crate::kube::scaling::node_class_row(value),
        Kind::KarpenterNodeClaims => crate::kube::scaling::controller_row(kind, value),
        Kind::ExternalSecrets => crate::kube::external_secrets::projection(value, chrono::Utc::now()),
        Kind::HorizontalPodAutoscalers => {
            let (blocked, conditions) = crate::kube::scaling::hpa_attention(value);
            (
            [
                format!(
                    "{}/{}",
                    text(&spec["scaleTargetRef"]["kind"]),
                    text(&spec["scaleTargetRef"]["name"])
                ),
                format!(
                    "{}–{}",
                    spec["minReplicas"].as_u64().unwrap_or(1),
                    spec["maxReplicas"].as_u64().unwrap_or(0)
                ),
                status["currentReplicas"]
                    .as_u64()
                    .map(|n| n.to_string())
                    .unwrap_or_default(),
            ],
            vec![(
                "期望副本",
                status["desiredReplicas"]
                    .as_u64()
                    .map(|n| n.to_string())
                    .unwrap_or_default(),
            ), ("伸缩状态", conditions)],
            blocked,
        )},
        Kind::PodDisruptionBudgets => {
            let allowed = status["disruptionsAllowed"].as_u64().unwrap_or(0);
            (
                [
                    allowed.to_string(),
                    status["currentHealthy"].as_u64().unwrap_or(0).to_string(),
                    status["desiredHealthy"].as_u64().unwrap_or(0).to_string(),
                ],
                vec![("选择器", pairs(&spec["selector"]["matchLabels"]))],
                allowed == 0,
            )
        }
        Kind::Nodes => {
            let ready = status["conditions"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|condition| condition["type"] == "Ready");
            let ready_value = ready
                .map(|condition| text(&condition["status"]))
                .unwrap_or("");
            let mut states = vec![match ready_value { "True" => "就绪".to_string(), "False" => "未就绪".into(), _ => "未知".into() }];
            let mut attention = ready_value != "True" || spec["unschedulable"] == true;
            if spec["unschedulable"] == true { states.push("禁止调度".into()); }
            for condition in objects(&status["conditions"]) {
                let name = text(&condition["type"]);
                if !matches!(name, "MemoryPressure" | "DiskPressure" | "PIDPressure" | "NetworkUnavailable") { continue; }
                match node_condition_health(name, text(&condition["status"])) {
                    "warning" => { states.push(name.into()); attention = true; }
                    "unknown" => { states.push(format!("{name} 未知")); attention = true; }
                    _ => {}
                }
            }
            let roles = meta["labels"]
                .as_object()
                .into_iter()
                .flat_map(|labels| labels.keys())
                .filter_map(|key| key.strip_prefix("node-role.kubernetes.io/"))
                .collect::<Vec<_>>()
                .join(", ");
            let info = &status["nodeInfo"];
            let internal_ip = objects(&status["addresses"])
                .find(|a| text(&a["type"]) == "InternalIP")
                .or_else(|| objects(&status["addresses"]).find(|a| text(&a["type"]) == "ExternalIP"))
                .map(|a| text(&a["address"]).to_string())
                .unwrap_or_default();
            let kubelet = text(&info["kubeletVersion"]);
            let role_and_ver = if roles.is_empty() {
                kubelet.to_string()
            } else if kubelet.is_empty() {
                roles.clone()
            } else {
                format!("{roles} · {kubelet}")
            };
            (
                [states.join(" · "), internal_ip.clone(), role_and_ver],
                vec![
                    ("节点 IP", internal_ip),
                    ("角色", roles),
                    ("Kubelet", kubelet.into()),
                    ("系统", text(&info["osImage"]).into()),
                    ("内核", text(&info["kernelVersion"]).into()),
                    ("提供商 ID", text(&spec["providerID"]).into()),
                    ("架构", text(&info["architecture"]).into()),
                    ("运行时", text(&info["containerRuntimeVersion"]).into()),
                    (
                        "就绪说明",
                        ready
                            .map(|condition| text(&condition["message"]))
                            .unwrap_or("")
                            .into(),
                    ),
                ],
                attention,
            )
        }
        Kind::EndpointSlices => {
            let endpoints = &value["endpoints"];
            let ready = objects(endpoints).filter(|endpoint| endpoint["conditions"]["ready"] == true
                && endpoint["conditions"]["terminating"] != true).count();
            let total = objects(endpoints).count();
            let service = text(&meta["labels"]["kubernetes.io/service-name"]);
            (
                [service.into(), text(&value["addressType"]).into(), format!("{ready}/{total}")],
                vec![
                    ("管理器", text(&meta["labels"]["endpointslice.kubernetes.io/managed-by"]).into()),
                    ("端口", crate::kube::pod_tools::slice_ports(value)),
                ],
                ready < total,
            )
        }
        Kind::Endpoints => {
            let mut ready_ips = Vec::new();
            let mut not_ready_ips = Vec::new();
            let mut ports = Vec::new();
            for subset in objects(&value["subsets"]) {
                for address in objects(&subset["addresses"]) {
                    let ip = text(&address["ip"]);
                    if !ip.is_empty() {
                        let target = text(&address["targetRef"]["name"]);
                        ready_ips.push(if target.is_empty() { ip.into() } else { format!("{ip} ({target})") });
                    }
                }
                for address in objects(&subset["notReadyAddresses"]) {
                    let ip = text(&address["ip"]);
                    if !ip.is_empty() {
                        let target = text(&address["targetRef"]["name"]);
                        not_ready_ips.push(if target.is_empty() { ip.into() } else { format!("{ip} ({target})") });
                    }
                }
                for port in objects(&subset["ports"]) {
                    if let Some(number) = port["port"].as_u64() {
                        let protocol = port["protocol"].as_str().unwrap_or("TCP");
                        let port_name = text(&port["name"]);
                        let item = if port_name.is_empty() {
                            format!("{number}/{protocol}")
                        } else {
                            format!("{port_name}:{number}/{protocol}")
                        };
                        if !ports.contains(&item) {
                            ports.push(item);
                        }
                    }
                }
            }
            let ready_count = ready_ips.len();
            let total = ready_count + not_ready_ips.len();
            let preview = ready_ips.iter().take(3).cloned().collect::<Vec<_>>().join(", ");
            (
                [format!("{ready_count}/{total}"), preview, ports.join(", ")],
                vec![
                    ("就绪地址", ready_ips.join(", ")),
                    ("未就绪地址", not_ready_ips.join(", ")),
                    ("端口", ports.join(", ")),
                ],
                ready_count == 0 || !not_ready_ips.is_empty(),
            )
        }
        Kind::Services => {
            let ports = spec["ports"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|port| {
                    let number = port["port"].as_u64()?;
                    let protocol = port["protocol"].as_str().unwrap_or("TCP");
                    if let Some(np) = port["nodePort"].as_u64() {
                        Some(format!("{number}:{np}/{protocol}"))
                    } else {
                        Some(format!("{number}/{protocol}"))
                    }
                })
                .collect::<Vec<_>>()
                .join(", ");
            let ext_ips = strings(&spec["externalIPs"]);
            let lb_ips = addresses(&status["loadBalancer"]["ingress"]);
            let external = if !lb_ips.is_empty() { lb_ips.clone() } else { ext_ips.clone() };
            let cluster_ip = text(&spec["clusterIP"]);
            let ip_col = if external.is_empty() {
                cluster_ip.to_string()
            } else if cluster_ip.is_empty() || cluster_ip == "None" {
                format!("外部 {external}")
            } else {
                format!("{cluster_ip} · 外部 {external}")
            };
            let mappings = spec["ports"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|port| {
                    let number = port["port"].as_u64()?;
                    let target = if let Some(value) = port["targetPort"].as_u64() {
                        value.to_string()
                    } else {
                        text(&port["targetPort"]).into()
                    };
                    let node = port["nodePort"]
                        .as_u64()
                        .map(|number| format!(" · NodePort {number}"))
                        .unwrap_or_default();
                    Some(format!("{number} → {target}{node}"))
                })
                .collect::<Vec<_>>()
                .join(", ");
            (
                [
                    text(&spec["type"]).into(),
                    ip_col,
                    ports,
                ],
                vec![
                    ("端口映射", mappings),
                    ("选择器", pairs(&spec["selector"])),
                    ("外部 IP", ext_ips),
                    ("外部名称", text(&spec["externalName"]).into()),
                    (
                        "负载均衡地址",
                        lb_ips,
                    ),
                ],
                false,
            )
        }
        Kind::Ingresses => {
            let rules = spec["rules"].as_array().into_iter().flatten();
            let hosts = rules
                .clone()
                .map(|rule| {
                    rule["host"]
                        .as_str()
                        .filter(|host| !host.is_empty())
                        .unwrap_or("*")
                })
                .collect::<Vec<_>>()
                .join(", ");
            let mut routes = Vec::new();
            for rule in rules {
                let host = rule["host"]
                    .as_str()
                    .filter(|host| !host.is_empty())
                    .unwrap_or("*");
                for path in rule["http"]["paths"].as_array().into_iter().flatten() {
                    let backend = &path["backend"];
                    let service = text(&backend["service"]["name"]);
                    let port = backend["service"]["port"]["number"]
                        .as_u64()
                        .map(|n| n.to_string())
                        .unwrap_or_else(|| text(&backend["service"]["port"]["name"]).into());
                    let target = if service.is_empty() {
                        text(&backend["resource"]["name"]).to_owned()
                    } else {
                        format!("{service}:{port}")
                    };
                    routes.push(format!("{host}{} → {target}", text(&path["path"])));
                }
            }
            let class = spec["ingressClassName"]
                .as_str()
                .or_else(|| meta["annotations"]["kubernetes.io/ingress.class"].as_str())
                .unwrap_or("");
            (
                [
                    class.into(),
                    hosts,
                    addresses(&status["loadBalancer"]["ingress"]),
                ],
                vec![
                    ("路由", routes.join("\n")),
                    (
                        "默认后端",
                        text(&spec["defaultBackend"]["service"]["name"]).into(),
                    ),
                ],
                false,
            )
        }
        Kind::IngressClasses => {
            let controller = text(&spec["controller"]);
            let is_default = meta["annotations"]["ingressclass.kubernetes.io/is-default-class"] == "true";
            let params = &spec["parameters"];
            let param_ref = if params.is_object() && !text(&params["kind"]).is_empty() && !text(&params["name"]).is_empty() {
                format!("{}/{}", text(&params["kind"]), text(&params["name"]))
            } else {
                String::new()
            };
            (
                [
                    controller.into(),
                    if is_default { "是" } else { "否" }.into(),
                    param_ref.clone(),
                ],
                vec![
                    ("控制器", controller.into()),
                    ("默认 IngressClass", if is_default { "是" } else { "否" }.into()),
                    ("参数引用", param_ref),
                    ("参数 API 组", text(&params["apiGroup"]).into()),
                    ("参数范围", text(&params["scope"]).into()),
                    ("参数命名空间", text(&params["namespace"]).into()),
                ],
                false,
            )
        }
        Kind::PersistentVolumeClaims => {
            let phase = text(&status["phase"]);
            (
                [
                    phase.into(),
                    text(&spec["storageClassName"]).into(),
                    text(&status["capacity"]["storage"]).into(),
                ],
                vec![
                    (
                        "请求容量",
                        text(&spec["resources"]["requests"]["storage"]).into(),
                    ),
                    ("绑定卷", text(&spec["volumeName"]).into()),
                    ("访问模式", strings(&spec["accessModes"])),
                    ("卷模式", text(&spec["volumeMode"]).into()),
                ],
                phase != "Bound",
            )
        }
        Kind::PersistentVolumes => {
            let phase = text(&status["phase"]);
            let claim = &spec["claimRef"];
            let claim_name = text(&claim["name"]);
            let claim = if claim_name.is_empty() {
                String::new()
            } else {
                format!("{}/{claim_name}", text(&claim["namespace"]))
            };
            (
                [
                    phase.into(),
                    text(&spec["storageClassName"]).into(),
                    text(&spec["capacity"]["storage"]).into(),
                ],
                vec![
                    ("绑定声明", claim),
                    (
                        "回收策略",
                        text(&spec["persistentVolumeReclaimPolicy"]).into(),
                    ),
                    ("访问模式", strings(&spec["accessModes"])),
                    ("CSI 驱动", text(&spec["csi"]["driver"]).into()),
                ],
                phase == "Failed" || phase == "Released",
            )
        }
        Kind::StorageClasses => {
            let annotations = &meta["annotations"];
            let default = [
                "storageclass.kubernetes.io/is-default-class",
                "storageclass.beta.kubernetes.io/is-default-class",
            ]
            .iter()
            .any(|key| annotations[*key] == "true");
            (
                [
                    text(&value["provisioner"]).into(),
                    text(&value["reclaimPolicy"]).into(),
                    if default {
                        "默认".into()
                    } else {
                        String::new()
                    },
                ],
                vec![
                    ("绑定模式", text(&value["volumeBindingMode"]).into()),
                    (
                        "允许扩容",
                        if value["allowVolumeExpansion"] == true {
                            "是"
                        } else {
                            "否"
                        }
                        .into(),
                    ),
                ],
                false,
            )
        }
        _ => project_ext(kind, value, meta, spec, status, &mut projected_links)?,
    };
    details.push(("命名空间", text(&meta["namespace"]).into()));
    if !matches!(
        kind,
        Kind::Namespaces | Kind::Roles | Kind::ClusterRoles | Kind::CustomInstances
    ) {
        details.push(("创建时间", text(&meta["creationTimestamp"]).into()));
    }
    details.retain(|(_, value)| !value.is_empty());
    if matches!(kind, Kind::ReplicaSets) && crate::kube::owned_by(value, "Rollout").is_some() {
        for (label, value) in [
            ("修订", text(&meta["annotations"]["rollout.argoproj.io/revision"])),
            ("Pod 模板哈希", text(&meta["labels"]["rollouts-pod-template-hash"])),
        ] {
            if !value.is_empty() {
                details.push((label, value.into()));
            }
        }
    }
    if matches!(kind, Kind::ArgoAnalysisRuns) {
        let hash = text(&meta["labels"]["rollouts-pod-template-hash"]);
        if !hash.is_empty() {
            details.push(("Pod 模板哈希", hash.into()));
        }
    }
    let reference = if kind.argo_secret_type().is_some() {
        None
    } else if matches!(kind, Kind::Events) {
        Some(&value["involvedObject"])
    } else if matches!(kind, Kind::EndpointSlices) {
        let service = text(&meta["labels"]["kubernetes.io/service-name"]);
        objects(&meta["ownerReferences"]).find(|owner| owner["kind"] == "Service" && owner["name"] == service)
    } else if matches!(kind, Kind::ArgoApplications) {
        crate::kube::controller(value).filter(|owner| owner["kind"] != "ApplicationSet"
            || text(&owner["apiVersion"]).starts_with("argoproj.io/"))
    } else {
        crate::kube::controller(value)
    };
    let mut related = reference
        .filter(|item| !text(&item["uid"]).is_empty() && !text(&item["name"]).is_empty())
        .map(|item| Related {
            kind: text(&item["kind"]).into(),
            name: text(&item["name"]).into(),
            uid: text(&item["uid"]).into(),
            namespace: item["namespace"]
                .as_str()
                .unwrap_or(text(&meta["namespace"]))
                .into(),
        });
    if matches!(kind, Kind::EndpointSlices) && related.is_none()
        && !objects(&meta["ownerReferences"]).any(|owner| owner["kind"] == "Service")
    {
        let service = text(&meta["labels"]["kubernetes.io/service-name"]);
        if !service.is_empty() && service.len() <= 253 && service.split('.').all(crate::kube::dns_fragment) {
            related = Some(Related { kind: "Service".into(), name: service.into(), uid: String::new(), namespace: text(&meta["namespace"]).into() });
        }
    }
    Ok(Row {
        node: matches!(kind, Kind::Nodes).then(|| node_details(value)),
        related,
        ephemeral_claim_owner: if matches!(kind, Kind::PersistentVolumeClaims) { crate::kube::pod_tools::ephemeral_claim_owner(value) } else { None },
        references: projected_links.unwrap_or_else(|| {
            let mut references = argo_references(kind, spec, text(&meta["namespace"]));
            references.extend(storage_references(kind, spec));
            references.extend(gateway_references(kind, spec, text(&meta["namespace"])));
            references.extend(network_references(kind, value, spec, text(&meta["namespace"])));
            references
        }),
        argo_tracking: kind.argo_secret_type().is_none().then(|| crate::kube::integrations::argo_tracking_hint(value)).flatten(),
        argo_label_hint: match kind {
            Kind::ConfigMaps => Some("/ConfigMap"),
            Kind::Services => Some("/Service"),
            Kind::Endpoints => Some("/Endpoints"),
            Kind::PersistentVolumeClaims => Some("/PersistentVolumeClaim"),
            Kind::StatefulSets => Some("apps/StatefulSet"),
            Kind::DaemonSets => Some("apps/DaemonSet"),
            Kind::ReplicaSets => Some("apps/ReplicaSet"),
            Kind::Jobs => Some("batch/Job"),
            Kind::CronJobs => Some("batch/CronJob"),
            Kind::Ingresses => Some("networking.k8s.io/Ingress"),
            Kind::IngressClasses => Some("networking.k8s.io/IngressClass"),
            Kind::NetworkPolicies => Some("networking.k8s.io/NetworkPolicy"),
            Kind::Leases => Some("coordination.k8s.io/Lease"),
            Kind::MutatingWebhookConfigurations => Some("admissionregistration.k8s.io/MutatingWebhookConfiguration"),
            Kind::ValidatingWebhookConfigurations => Some("admissionregistration.k8s.io/ValidatingWebhookConfiguration"),
            Kind::ValidatingAdmissionPolicies => Some("admissionregistration.k8s.io/ValidatingAdmissionPolicy"),
            Kind::ValidatingAdmissionPolicyBindings => Some("admissionregistration.k8s.io/ValidatingAdmissionPolicyBinding"),
            Kind::MutatingAdmissionPolicies => Some("admissionregistration.k8s.io/MutatingAdmissionPolicy"),
            Kind::MutatingAdmissionPolicyBindings => Some("admissionregistration.k8s.io/MutatingAdmissionPolicyBinding"),
            Kind::VolumeAttachments => Some("storage.k8s.io/VolumeAttachment"),
            Kind::CsiDrivers => Some("storage.k8s.io/CSIDriver"),
            Kind::CsiNodes => Some("storage.k8s.io/CSINode"),
            Kind::ControllerRevisions => Some("apps/ControllerRevision"),
            Kind::VerticalPodAutoscalers => Some("autoscaling.k8s.io/VerticalPodAutoscaler"),
            Kind::PodTemplates => Some("/PodTemplate"),
            Kind::ArgoRollouts => Some("argoproj.io/Rollout"),
            _ => None,
        }.and_then(|group_kind| crate::kube::integrations::argo_label_hint(value, group_kind)),
        flux_state: crate::kube::integrations::flux_state(kind, value),
        flux_owners: if matches!(kind, Kind::StatefulSets | Kind::DaemonSets) {
            crate::kube::integrations::flux_owner_refs(value)
        } else { Vec::new() },
        resource_version: (matches!(kind, Kind::Services | Kind::Gateways | Kind::HttpRoutes | Kind::GrpcRoutes | Kind::TcpRoutes | Kind::UdpRoutes | Kind::TlsRoutes | Kind::ListenerSets | Kind::EndpointSlices | Kind::ArgoApplications | Kind::ArgoApplicationSets
            | Kind::ArgoRollouts | Kind::ArgoExperiments | Kind::KedaScaledObjects | Kind::KedaScaledJobs) || kind.flux_group().is_some())
            .then(|| text(&meta["resourceVersion"]).into()),
        uid: uid.into(),
        name: name.into(),
        namespace: text(&meta["namespace"]).into(),
        columns,
        details,
        attention,
    })
}
