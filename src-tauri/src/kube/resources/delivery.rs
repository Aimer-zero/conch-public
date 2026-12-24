use super::*;
use crate::kube::text;
use serde_json::Value;

pub(super) fn rollout_steps(steps: &[Value], current: usize, aborted: bool) -> String {
    steps.iter().enumerate().take(80).map(|(index, step)| {
        let state = if aborted { "发布已中止" } else if index < current { "已完成" } else if index == current { "当前" } else { "待执行" };
        let action = if let Some(weight) = step["setWeight"].as_u64() {
            format!("设定金丝雀权重 {weight}%")
        } else if let Some(pause) = step["pause"].as_object() {
            let duration = pause.get("duration").map(|value| value.as_str().map(str::to_owned).unwrap_or_else(|| value.to_string()));
            duration.map_or_else(|| "等待推进".into(), |duration| format!("暂停 {duration}"))
        } else if step["analysis"].is_object() {
            let templates = objects(&step["analysis"]["templates"]).map(|template| text(&template["templateName"]))
                .filter(|name| !name.is_empty()).collect::<Vec<_>>().join(", ");
            format!("分析 {templates}")
        } else {
            step.as_object().and_then(|object| object.keys().next()).map_or("步骤", String::as_str).into()
        };
        format!("{} · {state} · {action}", index + 1)
    }).collect::<Vec<_>>().join("\n")
}

pub(super) fn analysis_arguments(spec: &Value) -> String {
    objects(&spec["args"]).take(80).map(|arg| {
        let name = text(&arg["name"]);
        let source = if arg["valueFrom"]["secretKeyRef"].is_object() { "Secret 引用" }
            else if arg["valueFrom"].is_object() { "资源引用" }
            else if arg["value"].is_string() { "已设置" } else { "需要传入" };
        format!("{name} · {source}")
    }).collect::<Vec<_>>().join("\n")
}

pub(super) fn analysis_metrics(spec: &Value) -> String {
    objects(&spec["metrics"]).take(80).map(|metric| {
        let mut fields = vec![text(&metric["name"]).to_owned()];
        if let Some(provider) = metric["provider"].as_object() {
            fields.push(provider.keys().cloned().collect::<Vec<_>>().join(", "));
        }
        for (key, label) in [("interval", "间隔"), ("count", "次数"), ("successCondition", "成功条件"),
            ("failureCondition", "失败条件"), ("failureLimit", "失败上限")] {
            let value = &metric[key];
            if value.is_string() || value.is_number() {
                let rendered = value.as_str().map(str::to_owned).unwrap_or_else(|| value.to_string());
                fields.push(format!("{label} {}", rendered.chars().take(512).collect::<String>()));
            }
        }
        fields.join(" · ")
    }).collect::<Vec<_>>().join("\n")
}

pub(super) fn argo_references(kind: Kind, spec: &Value, namespace: &str) -> Vec<Related> {
    let mut references = Vec::new();
    let mut append = |entries: &Value| {
        for entry in objects(entries) {
            let name = text(&entry["templateName"]);
            let cluster = entry["clusterScope"] == true;
            if (!cluster && namespace.is_empty()) || name.len() > 253 || !name.split('.').all(crate::kube::dns_fragment) {
                continue;
            }
            let item = Related { kind: if cluster { "ClusterAnalysisTemplate" } else { "AnalysisTemplate" }.into(),
                name: name.into(), uid: String::new(), namespace: if cluster { "" } else { namespace }.into() };
            if references.len() < 80 && !references.contains(&item) { references.push(item); }
        }
    };
    if matches!(kind, Kind::ArgoRollouts) {
        let canary = &spec["strategy"]["canary"];
        let blue_green = &spec["strategy"]["blueGreen"];
        append(&canary["analysis"]["templates"]);
        append(&blue_green["prePromotionAnalysis"]["templates"]);
        append(&blue_green["postPromotionAnalysis"]["templates"]);
        for step in objects(&canary["steps"]) {
            append(&step["analysis"]["templates"]);
            append(&step["experiment"]["analyses"]);
        }
    } else if matches!(kind, Kind::ArgoExperiments) {
        append(&spec["analyses"]);
    } else if matches!(kind, Kind::ArgoAnalysisTemplates | Kind::ArgoClusterAnalysisTemplates) {
        append(&spec["templates"]);
    }
    references
}

pub(super) fn project_delivery(
    kind: Kind,
    spec: &Value,
    status: &Value,
) -> ([String; 3], Vec<(&'static str, String)>, bool) {
    let conditions = |source: &Value| {
        objects(&source["conditions"])
            .map(|value| {
                format!(
                    "{} · {} · {}",
                    text(&value["type"]),
                    text(&value["status"]),
                    text(&value["reason"])
                )
            })
            .collect::<Vec<_>>()
            .join("\n")
    };
    let cond = |name| {
        objects(&status["conditions"])
            .find(|value| value["type"] == name)
            .map_or("", |value| text(&value["status"]))
    };
    let pretty = |value: &Value| {
        if value.is_null() {
            String::new()
        } else {
            serde_json::to_string_pretty(value).unwrap_or_default()
        }
    };
    match kind {
        Kind::GatewayClasses => (
            [
                text(&spec["controllerName"]).into(),
                cond("Accepted").into(),
                text(&spec["description"]).into(),
            ],
            vec![("条件", conditions(status))],
            cond("Accepted") == "False",
        ),
        Kind::Gateways => (
            [
                text(&spec["gatewayClassName"]).into(),
                cond("Programmed").into(),
                objects(&status["addresses"])
                    .map(|row| text(&row["value"]))
                    .collect::<Vec<_>>()
                    .join(", "),
            ],
            vec![
                ("条件", conditions(status)),
                ("监听器", pretty(&spec["listeners"])),
                ("监听器状态", pretty(&status["listeners"])),
            ],
            cond("Accepted") == "False" || cond("Programmed") == "False",
        ),
        Kind::HttpRoutes | Kind::GrpcRoutes | Kind::TcpRoutes | Kind::UdpRoutes | Kind::TlsRoutes => {
            let parents: Vec<_> = objects(&status["parents"]).collect();
            let accepted = |parent: &&Value| {
                objects(&parent["conditions"])
                    .any(|item| item["type"] == "Accepted" && item["status"] == "True")
            };
            let attached = parents.iter().copied().filter(accepted).count();
            let warning = parents.iter().any(|parent| {
                objects(&parent["conditions"]).any(|item| {
                    (item["type"] == "Accepted" || item["type"] == "ResolvedRefs")
                        && item["status"] == "False"
                })
            });
            let mut details = vec![
                ("父级引用", pretty(&spec["parentRefs"])),
                ("父级状态", pretty(&status["parents"])),
                ("路由规则", pretty(&spec["rules"])),
            ];
            if matches!(kind, Kind::GrpcRoutes) {
                let methods: std::collections::BTreeSet<_> = objects(&spec["rules"])
                    .flat_map(|rule| objects(&rule["matches"]))
                    .filter_map(|entry| entry.get("method"))
                    .map(|method| format!("{}/{}", method["service"].as_str().unwrap_or("*"),
                        method["method"].as_str().unwrap_or("*")))
                    .collect();
                if !methods.is_empty() {
                    details.insert(0, ("gRPC 方法", methods.into_iter().collect::<Vec<_>>().join("\n")));
                }
            }
            let first_col = if matches!(kind, Kind::TcpRoutes | Kind::UdpRoutes) {
                let backends: Vec<String> = objects(&spec["rules"])
                    .flat_map(|rule| objects(&rule["backendRefs"]))
                    .map(|b| {
                        let name = text(&b["name"]);
                        match b["port"].as_u64() {
                            Some(port) => format!("{name}:{port}"),
                            None => name.to_string(),
                        }
                    })
                    .filter(|s| !s.is_empty())
                    .take(3)
                    .collect();
                backends.join(", ")
            } else {
                strings(&spec["hostnames"])
            };
            (
                [
                    first_col,
                    objects(&spec["rules"]).count().to_string(),
                    format!("{attached}/{}", parents.len()),
                ],
                details,
                warning,
            )
        }
        Kind::ListenerSets => {
            let parent = text(&spec["parentRef"]["name"]);
            let listeners = objects(&spec["listeners"]).count();
            (
                [
                    parent.into(),
                    listeners.to_string(),
                    cond("Programmed").into(),
                ],
                vec![
                    ("父级 Gateway", pretty(&spec["parentRef"])),
                    ("监听器", pretty(&spec["listeners"])),
                    ("状态条件", conditions(status)),
                ],
                cond("Accepted") == "False" || cond("Programmed") == "False",
            )
        }
        Kind::ReferenceGrants => {
            let source = |entry: &Value| format!("{}/{} · {}", text(&entry["group"]), text(&entry["kind"]), text(&entry["namespace"]));
            let target = |entry: &Value| format!("{}/{} · {}", entry["group"].as_str().filter(|group| !group.is_empty()).unwrap_or("core"),
                text(&entry["kind"]), entry["name"].as_str().unwrap_or("全部名称"));
            let summarize = |field: &str, key: &str| {
                let values: std::collections::BTreeSet<_> = objects(&spec[field]).filter_map(|entry| entry[key].as_str()).collect();
                values.into_iter().collect::<Vec<_>>().join(", ")
            };
            let targets = if objects(&spec["to"]).any(|entry| entry["name"].is_null()) {
                let named = summarize("to", "name");
                if named.is_empty() { "包含任意名称".into() } else { format!("{named}；包含任意名称") }
            } else {
                summarize("to", "name")
            };
            (
                [summarize("from", "namespace"), summarize("to", "kind"), targets],
                vec![
                    ("允许引用的来源", objects(&spec["from"]).map(source).collect::<Vec<_>>().join("\n")),
                    ("允许被引用的目标", objects(&spec["to"]).map(target).collect::<Vec<_>>().join("\n")),
                ],
                false,
            )
        }
        Kind::ArgoRollouts => {
            let phase = text(&status["phase"]);
            let strategy = if spec["strategy"]["canary"].is_object() {
                "Canary"
            } else if spec["strategy"]["blueGreen"].is_object() {
                "BlueGreen"
            } else {
                ""
            };
            let steps = spec["strategy"]["canary"]["steps"].as_array().map_or(&[][..], Vec::as_slice);
            let step = status["currentStepIndex"].as_u64().and_then(|index| usize::try_from(index).ok());
            let configured = step.and_then(|current| {
                if status["abort"] == true { return Some(0); }
                if current >= steps.len() && !steps.is_empty() { return Some(100); }
                steps.iter().take(current.saturating_add(1)).filter_map(|step| step["setWeight"].as_u64()).next_back()
            });
            let actual = status["canary"]["weights"]["canary"]["weight"].as_u64();
            let ready = status["readyReplicas"].as_u64().unwrap_or(0);
            let desired = spec["replicas"].as_u64().unwrap_or(1);
            (
                [phase.into(), strategy.into(), format!("{ready}/{desired}")],
                vec![
                    ("条件", conditions(status)),
                    ("当前步骤", step.filter(|_| !steps.is_empty()).map(|index| format!("{}/{}", index.min(steps.len()), steps.len())).unwrap_or_default()),
                    ("设定权重", configured.map(|weight| format!("{weight}%")).unwrap_or_default()),
                    ("实际流量权重", actual.map(|weight| format!("{weight}%")).unwrap_or_default()),
                    ("发布步骤", step.map(|index| rollout_steps(steps, index, status["abort"] == true)).unwrap_or_default()),
                    ("步骤范围", if steps.len() > 80 { "显示前 80 个步骤。".into() } else { String::new() }),
                    ("稳定版本", text(&status["stableRS"]).into()),
                    ("当前版本", text(&status["currentPodHash"]).into()),
                    ("当前步骤分析", text(&status["canary"]["currentStepAnalysisRunStatus"]["name"]).into()),
                    ("当前后台分析", text(&status["canary"]["currentBackgroundAnalysisRunStatus"]["name"]).into()),
                    ("活动版本", text(&status["blueGreen"]["activeSelector"]).into()),
                    ("预览版本", text(&status["blueGreen"]["previewSelector"]).into()),
                    ("暂停原因", pretty(&status["pauseConditions"])),
                    ("发布消息", text(&status["message"]).into()),
                    ("手动暂停", if spec["paused"] == true { "是".into() } else { String::new() }),
                    ("已中止", if status["abort"] == true { "是".into() } else { String::new() }),
                    ("中止时间", text(&status["abortedAt"]).into()),
                ],
                matches!(phase, "Degraded" | "Paused") || ready < desired,
            )
        }
        Kind::ArgoAnalysisRuns => {
            let phase = text(&status["phase"]);
            let failed_measurement = phase == "Running" && objects(&status["metricResults"]).any(|metric| {
                metric["measurements"].as_array().and_then(|items| items.last())
                    .is_some_and(|last| matches!(text(&last["phase"]), "Failed" | "Error" | "Inconclusive"))
            });
            let metrics = objects(&status["metricResults"]).take(40).map(|metric| {
                let last = metric["measurements"].as_array().and_then(|items| items.last());
                let fields = [
                    text(&metric["name"]),
                    text(&metric["phase"]),
                    last.map_or("", |item| text(&item["value"])),
                    last.map_or("", |item| text(&item["finishedAt"])),
                    text(&metric["message"]),
                    last.map_or("", |item| text(&item["message"])),
                ];
                fields.into_iter().filter(|value| !value.is_empty())
                    .map(|value| value.chars().take(700).collect::<String>())
                    .collect::<Vec<_>>().join(" · ")
            }).collect::<Vec<_>>().join("\n");
            (
                [phase.into(), objects(&status["metricResults"]).count().to_string(), text(&status["completedAt"]).into()],
                vec![
                    ("消息", text(&status["message"]).chars().take(2000).collect()),
                    ("开始时间", text(&status["startedAt"]).into()),
                    ("最近一次测量", metrics),
                    ("参数", analysis_arguments(spec)),
                    ("测量范围", if objects(&status["metricResults"]).count() > 40 { "显示前 40 项指标。".into() } else { String::new() }),
                ],
                matches!(phase, "Failed" | "Error" | "Inconclusive") || failed_measurement,
            )
        }
        Kind::ArgoAnalysisTemplates | Kind::ArgoClusterAnalysisTemplates => (
            [objects(&spec["metrics"]).count().to_string(), objects(&spec["args"]).count().to_string(),
                objects(&spec["templates"]).count().to_string()],
            vec![("指标规则", analysis_metrics(spec)), ("参数", analysis_arguments(spec))],
            false,
        ),
        Kind::ArgoExperiments => {
            let phase = text(&status["phase"]);
            let templates = objects(&status["templateStatuses"]).take(80).map(|item| format!("{} · {} · 就绪 {}/{} · {}",
                text(&item["name"]), text(&item["status"]), item["readyReplicas"].as_u64().unwrap_or(0),
                item["replicas"].as_u64().unwrap_or(0), text(&item["message"]).chars().take(360).collect::<String>()))
                .collect::<Vec<_>>().join("\n");
            (
                [phase.into(), text(&spec["duration"]).into(), text(&status["availableAt"]).into()],
                vec![("实验消息", text(&status["message"]).chars().take(2000).collect()), ("副本状态", templates)],
                matches!(phase, "Failed" | "Error" | "Inconclusive"),
            )
        }
        _ => unreachable!(),
    }
}


pub(super) fn storage_references(kind: Kind, spec: &Value) -> Vec<Related> {
    if !matches!(kind, Kind::PersistentVolumes | Kind::PersistentVolumeClaims) {
        return Vec::new();
    }
    let mut links = Vec::new();
    let volume = text(&spec["volumeName"]);
    if matches!(kind, Kind::PersistentVolumeClaims) && !volume.is_empty() {
        links.push(Related { kind: "PersistentVolume".into(), name: volume.into(), uid: String::new(), namespace: String::new() });
    }
    let claim = &spec["claimRef"];
    if matches!(kind, Kind::PersistentVolumes)
        && ["name", "namespace", "uid"].iter().all(|key| !text(&claim[*key]).is_empty()) {
        links.push(Related { kind: "PersistentVolumeClaim".into(), name: text(&claim["name"]).into(),
            uid: text(&claim["uid"]).into(), namespace: text(&claim["namespace"]).into() });
    }
    let class = text(&spec["storageClassName"]);
    if !class.is_empty() {
        links.push(Related { kind: "StorageClass".into(), name: class.into(), uid: String::new(), namespace: String::new() });
    }
    links
}

pub(super) fn gateway_references(kind: Kind, spec: &Value, namespace: &str) -> Vec<Related> {
    let mut links = Vec::new();
    let mut add = |kind: &str, name: &str, namespace: &str| {
        if name.len() <= 253 && name.split('.').all(|part| part.len() <= 63 && crate::kube::dns_fragment(part))
            && (namespace.is_empty() || crate::kube::label(namespace)) {
            let target = Related { kind: kind.into(), name: name.into(), namespace: namespace.into(), uid: String::new() };
            if links.len() < 128 && !links.contains(&target) {
                links.push(target);
            }
        }
    };
    match kind {
        Kind::Gateways => add("GatewayClass", text(&spec["gatewayClassName"]), ""),
        Kind::HttpRoutes | Kind::GrpcRoutes | Kind::TcpRoutes | Kind::UdpRoutes | Kind::TlsRoutes => {
            for parent in objects(&spec["parentRefs"]) {
                let target_namespace = parent["namespace"].as_str().unwrap_or(namespace);
                match (parent["group"].as_str().unwrap_or(GATEWAY_GROUP), parent["kind"].as_str().unwrap_or("Gateway")) {
                    (GATEWAY_GROUP, "Gateway") => add("Gateway", text(&parent["name"]), target_namespace),
                    ("", "Service") => add("Service", text(&parent["name"]), target_namespace),
                    _ => {}
                }
            }
            for backend in crate::kube::route_grants::route_backends(spec) {
                if text(&backend["group"]).is_empty() && backend["kind"].as_str().unwrap_or("Service") == "Service" {
                    add("Service", text(&backend["name"]), backend["namespace"].as_str().unwrap_or(namespace));
                }
            }
        }
        Kind::ReferenceGrants => {
            for target in objects(&spec["to"]) {
                if target["group"] == "" && target["kind"] == "Service" {
                    add("Service", text(&target["name"]), namespace);
                }
            }
        }
        Kind::BackendTlsPolicies => {
            for target in objects(&spec["targetRefs"]) {
                if target["group"] == "" && target["kind"] == "Service" {
                    add("Service", text(&target["name"]), namespace);
                }
            }
            for ca in objects(&spec["validation"]["caCertificateRefs"]) {
                if ca["group"] == "" && ca["kind"] == "ConfigMap" {
                    add("ConfigMap", text(&ca["name"]), namespace);
                }
            }
        }
        _ => {}
    }
    links
}

pub(super) fn network_references(kind: Kind, value: &Value, spec: &Value, namespace: &str) -> Vec<Related> {
    let mut links: Vec<Related> = Vec::new();
    let mut add = |kind: &str, name: &str, namespace: &str, uid: &str| {
        if !name.is_empty()
            && name.len() <= 253
            && name.split('.').all(|part| part.len() <= 63 && crate::kube::dns_fragment(part))
            && (namespace.is_empty() || crate::kube::label(namespace))
        {
            let target = Related {
                kind: kind.into(),
                name: name.into(),
                namespace: namespace.into(),
                uid: uid.into(),
            };
            if links.len() < 128 && !links.iter().any(|item| item.kind == target.kind && item.name == target.name && item.namespace == target.namespace) {
                links.push(target);
            }
        }
    };
    match kind {
        Kind::Ingresses => {
            let class = spec["ingressClassName"]
                .as_str()
                .or_else(|| value["metadata"]["annotations"]["kubernetes.io/ingress.class"].as_str())
                .unwrap_or("");
            add("IngressClass", class, "", "");
            add("Service", text(&spec["defaultBackend"]["service"]["name"]), namespace, "");
            for rule in objects(&spec["rules"]) {
                for path in objects(&rule["http"]["paths"]) {
                    add("Service", text(&path["backend"]["service"]["name"]), namespace, "");
                }
            }
        }
        Kind::Endpoints => {
            add("Service", text(&value["metadata"]["name"]), namespace, "");
            for subset in objects(&value["subsets"]) {
                for key in ["addresses", "notReadyAddresses"] {
                    for address in objects(&subset[key]) {
                        let target_ref = &address["targetRef"];
                        if target_ref["kind"] == "Pod" {
                            let pod_ns = target_ref["namespace"].as_str().filter(|s| !s.is_empty()).unwrap_or(namespace);
                            add("Pod", text(&target_ref["name"]), pod_ns, text(&target_ref["uid"]));
                        }
                        add("Node", text(&address["nodeName"]), "", "");
                    }
                }
            }
        }
        Kind::Leases => {
            for owner in objects(&value["metadata"]["ownerReferences"]) {
                match owner["kind"].as_str() {
                    Some("Node") => add("Node", text(&owner["name"]), "", text(&owner["uid"])),
                    Some("Pod") => add("Pod", text(&owner["name"]), namespace, text(&owner["uid"])),
                    _ => {}
                }
            }
            if namespace == "kube-node-lease" {
                add("Node", text(&value["metadata"]["name"]), "", "");
            }
        }
        Kind::MutatingWebhookConfigurations | Kind::ValidatingWebhookConfigurations => {
            for wh in objects(&value["webhooks"]) {
                let svc = &wh["clientConfig"]["service"];
                let svc_ns = text(&svc["namespace"]);
                let svc_name = text(&svc["name"]);
                if !svc_ns.is_empty() && !svc_name.is_empty() {
                    add("Service", svc_name, svc_ns, "");
                }
            }
        }
        Kind::VolumeAttachments => {
            let node = text(&value["spec"]["nodeName"]);
            if !node.is_empty() {
                add("Node", node, "", "");
            }
            let pv = text(&value["spec"]["source"]["persistentVolumeName"]);
            if !pv.is_empty() {
                add("PersistentVolume", pv, "", "");
            }
        }
        Kind::ValidatingAdmissionPolicyBindings => {
            let policy = text(&value["spec"]["policyName"]);
            if !policy.is_empty() {
                add("ValidatingAdmissionPolicy", policy, "", "");
            }
        }
        Kind::CsiNodes => {
            let node = text(&value["metadata"]["name"]);
            if !node.is_empty() {
                add("Node", node, "", "");
            }
        }
        Kind::ControllerRevisions => {
            for owner in objects(&value["metadata"]["ownerReferences"]) {
                let owner_kind = text(&owner["kind"]);
                let owner_name = text(&owner["name"]);
                let owner_uid = text(&owner["uid"]);
                if !owner_kind.is_empty() && !owner_name.is_empty() {
                    add(owner_kind, owner_name, namespace, owner_uid);
                }
            }
        }
        Kind::VerticalPodAutoscalers => {
            let target_ref = &value["spec"]["targetRef"];
            let target_kind = text(&target_ref["kind"]);
            let target_name = text(&target_ref["name"]);
            if !target_kind.is_empty() && !target_name.is_empty() {
                add(target_kind, target_name, namespace, "");
            }
        }
        _ => {}
    }
    links
}

pub(super) fn project_backend_tls(spec: &Value, status: &Value, generation: Option<u64>) -> ([String; 3], Vec<(&'static str, String)>, bool) {
    let validation = &spec["validation"];
    let targets = objects(&spec["targetRefs"]).map(|target| {
        let name = text(&target["name"]);
        let section = text(&target["sectionName"]);
        if section.is_empty() { name.to_owned() } else { format!("{name}/{section}") }
    }).collect::<Vec<_>>().join(", ");
    let mut accepted = false;
    let mut rejected = false;
    let mut controls = Vec::new();
    for ancestor in objects(&status["ancestors"]) {
        for condition in objects(&ancestor["conditions"])
            .filter(|condition| generation.is_some() && condition["observedGeneration"].as_u64() == generation)
        {
            rejected |= condition["status"] == "False";
            accepted |= condition["type"] == "Accepted" && condition["status"] == "True";
            let parent = &ancestor["ancestorRef"];
            controls.push(format!("{}/{} · {} · {} {} · {}\n{}", text(&parent["namespace"]), text(&parent["name"]),
                text(&ancestor["controllerName"]), text(&condition["type"]), text(&condition["status"]),
                text(&condition["reason"]), text(&condition["message"])));
        }
    }
    let state = match (accepted, rejected) {
        (true, true) => "部分状态异常",
        (false, true) => "有异常",
        (true, false) => "已接受",
        (false, false) => "等待控制器",
    };
    let trust = if let Some(source) = validation["wellKnownCACertificates"].as_str() {
        source.into()
    } else {
        objects(&validation["caCertificateRefs"]).map(|ca| {
            format!("{}/{}", text(&ca["kind"]), text(&ca["name"]))
        }).collect::<Vec<_>>().join("\n")
    };
    let mut details = vec![
        ("信任来源", trust),
        ("控制器状态", controls.join("\n\n")),
    ];
    if !validation["subjectAltNames"].is_null() {
        details.push(("证书匹配名称", serde_json::to_string_pretty(&validation["subjectAltNames"]).unwrap_or_default()));
    }
    if !spec["options"].is_null() {
        details.push(("扩展选项", serde_json::to_string_pretty(&spec["options"]).unwrap_or_default()));
    }
    ([targets, text(&validation["hostname"]).into(), state.into()], details, rejected)
}
