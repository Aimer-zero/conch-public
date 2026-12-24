use super::*;
use crate::kube::{project_event, text};
use serde_json::Value;

pub(super) type ProjectedRow = ([String; 3], Vec<(&'static str, String)>, bool);

pub(super) fn project_ext(
    kind: Kind,
    value: &Value,
    meta: &Value,
    spec: &Value,
    status: &Value,
    device_links: &mut Option<Vec<Related>>,
) -> Result<ProjectedRow, String> {
    let result = match kind {
        Kind::ConfigMaps
        | Kind::Secrets
        | Kind::ResourceQuotas
        | Kind::LimitRanges
        | Kind::Leases => project_config_and_limits(kind, value, meta, spec, status),

        Kind::MutatingWebhookConfigurations
        | Kind::ValidatingWebhookConfigurations
        | Kind::ValidatingAdmissionPolicies
        | Kind::ValidatingAdmissionPolicyBindings
        | Kind::MutatingAdmissionPolicies
        | Kind::MutatingAdmissionPolicyBindings
        | Kind::NetworkPolicies => project_admission_and_network(kind, value, spec, status),

        Kind::BackendTlsPolicies => project_backend_tls(spec, status, meta["generation"].as_u64()),

        Kind::VolumeAttachments | Kind::CsiDrivers | Kind::CsiNodes => {
            project_storage_csi(kind, meta, spec, status)
        }

        Kind::ControllerRevisions
        | Kind::VerticalPodAutoscalers
        | Kind::PodTemplates
        | Kind::Namespaces
        | Kind::Events
        | Kind::PriorityClasses
        | Kind::RuntimeClasses => project_cluster_and_workloads(kind, value, meta, spec, status),

        Kind::ServiceAccounts
        | Kind::Roles
        | Kind::ClusterRoles
        | Kind::RoleBindings
        | Kind::ClusterRoleBindings
        | Kind::CustomDefinitions
        | Kind::CustomInstances => project_rbac_and_custom(kind, value, meta, spec, status),

        Kind::ArgoApplications
        | Kind::FluxKustomizations
        | Kind::FluxHelmReleases
        | Kind::FluxGitRepositories
        | Kind::FluxOCIRepositories
        | Kind::FluxHelmRepositories
        | Kind::FluxHelmCharts
        | Kind::FluxBuckets
        | Kind::FluxExternalArtifacts
        | Kind::FluxImageRepositories
        | Kind::FluxImagePolicies
        | Kind::FluxImageUpdateAutomations
        | Kind::FluxAlerts
        | Kind::FluxProviders
        | Kind::FluxReceivers
        | Kind::VulnerabilityReports => crate::kube::integrations::project(kind, value),

        Kind::ArgoRepositories | Kind::ArgoClusters => {
            crate::kube::integrations::project_argo_secret(kind, value)?
        }

        Kind::GatewayClasses
        | Kind::Gateways
        | Kind::HttpRoutes
        | Kind::GrpcRoutes
        | Kind::TcpRoutes
        | Kind::UdpRoutes
        | Kind::TlsRoutes
        | Kind::ListenerSets
        | Kind::ReferenceGrants
        | Kind::ArgoRollouts
        | Kind::ArgoAnalysisRuns
        | Kind::ArgoAnalysisTemplates
        | Kind::ArgoClusterAnalysisTemplates
        | Kind::ArgoExperiments => project_delivery(kind, spec, status),

        Kind::ArgoApplicationSets | Kind::ArgoProjects => project_argo_meta(kind, spec, status),

        Kind::ResourceClaims
        | Kind::ResourceClaimTemplates
        | Kind::DeviceClasses
        | Kind::ResourceSlices => {
            let (columns, details, attention, links) =
                project_devices(kind, spec, status, text(&meta["namespace"]));
            *device_links = Some(links);
            (columns, details, attention)
        }

        Kind::HelmCharts | Kind::HelmReleases => return Err("Helm 列表格式无效。".into()),
        _ => unreachable!("handled in project::row"),
    };
    Ok(result)
}

fn project_config_and_limits(
    kind: Kind,
    value: &Value,
    meta: &Value,
    spec: &Value,
    status: &Value,
) -> ProjectedRow {
    match kind {
        Kind::ConfigMaps => (
            [
                entry_count(&value["data"]).to_string(),
                entry_count(&value["binaryData"]).to_string(),
                if value["immutable"] == true { "是" } else { "否" }.into(),
            ],
            vec![
                ("文本键", key_names(&value["data"])),
                ("二进制键", key_names(&value["binaryData"])),
            ],
            false,
        ),
        Kind::Secrets => (
            [
                text(&value["type"]).into(),
                entry_count(&value["data"]).to_string(),
                text(&meta["creationTimestamp"]).into(),
            ],
            vec![
                ("键名", key_names(&value["data"])),
                ("不可变", if value["immutable"] == true { "是" } else { "否" }.into()),
            ],
            false,
        ),
        Kind::ResourceQuotas => (
            [
                entry_count(&status["hard"]).to_string(),
                pairs(&status["used"]),
                pairs(&status["hard"]),
            ],
            vec![
                ("配置上限", pairs(&spec["hard"])),
                ("适用范围", strings(&spec["scopes"])),
            ],
            false,
        ),
        Kind::LimitRanges => {
            let limits: Vec<_> = spec["limits"].as_array().into_iter().flatten().collect();
            let types = limits
                .iter()
                .map(|limit| text(&limit["type"]))
                .collect::<Vec<_>>()
                .join(", ");
            let default_requests = limits
                .iter()
                .map(|limit| pairs(&limit["defaultRequest"]))
                .filter(|value| !value.is_empty())
                .collect::<Vec<_>>()
                .join(" · ");
            let rules = limits
                .iter()
                .map(|limit| {
                    let mut lines = vec![text(&limit["type"]).to_owned()];
                    for (label, field) in [
                        ("最小", "min"),
                        ("最大", "max"),
                        ("默认限制", "default"),
                        ("默认请求", "defaultRequest"),
                        ("限制/请求比", "maxLimitRequestRatio"),
                    ] {
                        let value = pairs(&limit[field]);
                        if !value.is_empty() {
                            lines.push(format!("{label} · {value}"));
                        }
                    }
                    lines.join("\n")
                })
                .collect::<Vec<_>>()
                .join("\n\n");
            (
                [types, limits.len().to_string(), default_requests],
                vec![("规则", rules)],
                false,
            )
        }
        Kind::Leases => {
            let holder = text(&spec["holderIdentity"]);
            let renew = text(&spec["renewTime"]);
            let acquire = text(&spec["acquireTime"]);
            let duration = spec["leaseDurationSeconds"]
                .as_u64()
                .map(|n| format!("{n}s"))
                .unwrap_or_default();
            let transitions = spec["leaseTransitions"]
                .as_u64()
                .map(|n| n.to_string())
                .unwrap_or_default();
            (
                [
                    holder.into(),
                    if renew.is_empty() { acquire.into() } else { renew.into() },
                    duration.clone(),
                ],
                vec![
                    ("持有者", holder.into()),
                    ("获取时间", acquire.into()),
                    ("续约时间", renew.into()),
                    ("租期时长", duration),
                    ("切换次数", transitions),
                ],
                holder.is_empty(),
            )
        }
        _ => unreachable!(),
    }
}

fn project_admission_and_network(
    kind: Kind,
    value: &Value,
    spec: &Value,
    status: &Value,
) -> ProjectedRow {
    match kind {
        Kind::MutatingWebhookConfigurations | Kind::ValidatingWebhookConfigurations => {
            let webhooks: Vec<_> = value["webhooks"].as_array().into_iter().flatten().collect();
            let mut policies = Vec::new();
            let mut targets = Vec::new();
            let mut details_list = Vec::new();
            let mut rules_list = Vec::new();
            for wh in &webhooks {
                let policy = wh["failurePolicy"].as_str().unwrap_or("Fail");
                if !policies.contains(&policy) {
                    policies.push(policy);
                }
                let svc = &wh["clientConfig"]["service"];
                let target = if svc.is_object() && !text(&svc["name"]).is_empty() {
                    let ns = text(&svc["namespace"]);
                    let name = text(&svc["name"]);
                    let port = svc["port"].as_u64().unwrap_or(443);
                    let path = text(&svc["path"]);
                    format!("{ns}/{name}:{port}{path}")
                } else {
                    text(&wh["clientConfig"]["url"]).to_owned()
                };
                if !target.is_empty() && !targets.contains(&target) {
                    targets.push(target.clone());
                }
                let timeout = wh["timeoutSeconds"].as_u64().unwrap_or(10);
                let match_policy = wh["matchPolicy"].as_str().unwrap_or("Equivalent");
                let side_effects = text(&wh["sideEffects"]);
                details_list.push(format!(
                    "{} · failurePolicy={policy} · matchPolicy={match_policy} · sideEffects={side_effects} · timeout={timeout}s",
                    text(&wh["name"])
                ));
                for rule in objects(&wh["rules"]) {
                    let ops = strings(&rule["operations"]);
                    let groups = strings(&rule["apiGroups"]);
                    let versions = strings(&rule["apiVersions"]);
                    let resources = strings(&rule["resources"]);
                    rules_list.push(format!(
                        "{}: [{}] {}/{} ({})",
                        text(&wh["name"]),
                        ops,
                        groups,
                        versions,
                        resources
                    ));
                }
            }
            (
                [
                    webhooks.len().to_string(),
                    policies.join(", "),
                    targets.iter().take(2).cloned().collect::<Vec<_>>().join(", "),
                ],
                vec![
                    ("Webhook 列表", details_list.join("\n")),
                    ("客户端目标", targets.join("\n")),
                    ("匹配规则", rules_list.join("\n")),
                ],
                webhooks.is_empty(),
            )
        }
        Kind::ValidatingAdmissionPolicies => {
            let failure_policy = spec["failurePolicy"].as_str().unwrap_or("Fail");
            let validations = objects(&spec["validations"]).count();
            let audit_annotations = objects(&spec["auditAnnotations"]).count();
            let param_kind = {
                let api = text(&spec["paramKind"]["apiVersion"]);
                let kind_name = text(&spec["paramKind"]["kind"]);
                if kind_name.is_empty() {
                    String::new()
                } else if api.is_empty() {
                    kind_name.into()
                } else {
                    format!("{api}/{kind_name}")
                }
            };
            let rules: Vec<String> = objects(&spec["matchConstraints"]["resourceRules"])
                .map(|rule| {
                    format!(
                        "[{}] {}/{} ({})",
                        strings(&rule["operations"]),
                        strings(&rule["apiGroups"]),
                        strings(&rule["apiVersions"]),
                        strings(&rule["resources"]),
                    )
                })
                .collect();
            let warnings: Vec<String> = objects(&status["typeChecking"]["expressionWarnings"])
                .map(|w| format!("{}: {}", text(&w["fieldRef"]), text(&w["warning"])))
                .collect();
            let mut details = vec![
                ("失败策略", failure_policy.into()),
                ("校验表达式数", validations.to_string()),
                ("审计注解数", audit_annotations.to_string()),
                ("参数类型", param_kind),
                ("匹配规则", rules.join("\n")),
            ];
            if !warnings.is_empty() {
                details.push(("类型检查警告", warnings.join("\n")));
            }
            (
                [
                    failure_policy.into(),
                    validations.to_string(),
                    rules.len().to_string(),
                ],
                details,
                !warnings.is_empty(),
            )
        }
        Kind::ValidatingAdmissionPolicyBindings | Kind::MutatingAdmissionPolicyBindings => {
            let policy = text(&spec["policyName"]);
            let actions = if matches!(kind, Kind::MutatingAdmissionPolicyBindings) {
                spec["reinvocationPolicy"]
                    .as_str()
                    .unwrap_or("Never")
                    .to_string()
            } else {
                strings(&spec["validationActions"])
            };
            let param_ref = {
                let p = &spec["paramRef"];
                let pname = text(&p["name"]);
                let pns = text(&p["namespace"]);
                if !pname.is_empty() {
                    if pns.is_empty() {
                        pname.into()
                    } else {
                        format!("{pns}/{pname}")
                    }
                } else if p["selector"].is_object() {
                    "按标签选择器".into()
                } else {
                    String::new()
                }
            };
            let ns_sel = pairs(&spec["matchResources"]["namespaceSelector"]["matchLabels"]);
            (
                [policy.into(), actions.clone(), param_ref.clone()],
                vec![
                    ("绑定策略", policy.into()),
                    ("生效动作", actions),
                    ("参数引用", param_ref),
                    ("命名空间选择器", ns_sel),
                ],
                policy.is_empty(),
            )
        }
        Kind::MutatingAdmissionPolicies => {
            let failure_policy = spec["failurePolicy"].as_str().unwrap_or("Fail");
            let reinvocation = spec["reinvocationPolicy"].as_str().unwrap_or("Never");
            let mutations = objects(&spec["mutations"]).count();
            let rules: Vec<String> = objects(&spec["matchConstraints"]["resourceRules"])
                .map(|rule| {
                    format!(
                        "[{}] {}/{} ({})",
                        strings(&rule["operations"]),
                        strings(&rule["apiGroups"]),
                        strings(&rule["apiVersions"]),
                        strings(&rule["resources"]),
                    )
                })
                .collect();
            (
                [
                    failure_policy.into(),
                    mutations.to_string(),
                    rules.len().to_string(),
                ],
                vec![
                    ("失败策略", failure_policy.into()),
                    ("重入策略", reinvocation.into()),
                    ("变更表达式数", mutations.to_string()),
                    ("匹配规则", rules.join("\n")),
                ],
                mutations == 0,
            )
        }
        Kind::NetworkPolicies => (
            [
                strings(&spec["policyTypes"]),
                entry_count(&spec["podSelector"]["matchLabels"]).to_string(),
                format!(
                    "{} / {}",
                    objects(&spec["ingress"]).count(),
                    objects(&spec["egress"]).count()
                ),
            ],
            vec![
                ("Pod 标签", pairs(&spec["podSelector"]["matchLabels"])),
                ("Pod 选择器", format!("{}", spec["podSelector"])),
                (
                    "入站规则",
                    serde_json::to_string_pretty(&spec["ingress"]).unwrap_or_default(),
                ),
                (
                    "出站规则",
                    serde_json::to_string_pretty(&spec["egress"]).unwrap_or_default(),
                ),
            ],
            false,
        ),
        _ => unreachable!(),
    }
}

fn project_storage_csi(kind: Kind, meta: &Value, spec: &Value, status: &Value) -> ProjectedRow {
    match kind {
        Kind::VolumeAttachments => {
            let attacher = text(&spec["attacher"]);
            let node = text(&spec["nodeName"]);
            let pv = text(&spec["source"]["persistentVolumeName"]);
            let attached = status["attached"] == true;
            let attach_err = text(&status["attachError"]["message"]);
            let detach_err = text(&status["detachError"]["message"]);
            let state = if !attach_err.is_empty() {
                "挂载失败"
            } else if !detach_err.is_empty() {
                "卸载失败"
            } else if attached {
                "已挂载"
            } else {
                "未挂载"
            };
            let mut details = vec![
                ("CSI 驱动", attacher.into()),
                ("节点", node.into()),
                ("PersistentVolume", pv.into()),
                ("挂载状态", state.into()),
            ];
            if !attach_err.is_empty() {
                details.push(("挂载错误", attach_err.into()));
            }
            if !detach_err.is_empty() {
                details.push(("卸载错误", detach_err.into()));
            }
            (
                [attacher.into(), node.into(), state.into()],
                details,
                !attached || !attach_err.is_empty() || !detach_err.is_empty(),
            )
        }
        Kind::CsiDrivers => {
            let attach_required = spec["attachRequired"].as_bool().unwrap_or(true);
            let pod_info = spec["podInfoOnMount"].as_bool().unwrap_or(false);
            let modes = strings(&spec["volumeLifecycleModes"]);
            let fs_group = text(&spec["fsGroupPolicy"]);
            let selinux = spec["seLinuxMount"].as_bool().unwrap_or(false);
            (
                [
                    if attach_required { "是" } else { "否" }.into(),
                    if pod_info { "是" } else { "否" }.into(),
                    if modes.is_empty() { "Persistent".into() } else { modes.clone() },
                ],
                vec![
                    ("需要挂载 (AttachRequired)", if attach_required { "是" } else { "否" }.into()),
                    ("挂载传入 Pod 信息", if pod_info { "是" } else { "否" }.into()),
                    ("卷生命周期模式", if modes.is_empty() { "Persistent".into() } else { modes }),
                    ("FSGroup 策略", fs_group.into()),
                    ("SELinux 挂载", if selinux { "是" } else { "否" }.into()),
                ],
                false,
            )
        }
        Kind::CsiNodes => {
            let drivers: Vec<_> = objects(&spec["drivers"]).collect();
            let names: Vec<String> = drivers
                .iter()
                .map(|d| text(&d["name"]).to_owned())
                .filter(|s| !s.is_empty())
                .collect();
            let topo: Vec<String> = drivers
                .iter()
                .flat_map(|d| d["topologyKeys"].as_array().into_iter().flatten())
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect();
            let details_lines: Vec<String> = drivers
                .iter()
                .map(|d| {
                    let name = text(&d["name"]);
                    let node_id = text(&d["nodeID"]);
                    let alloc = d["allocatable"]["count"]
                        .as_i64()
                        .map(|n| format!(" · maxVolumes={n}"))
                        .unwrap_or_default();
                    format!("{name} (nodeID={node_id}{alloc})")
                })
                .collect();
            (
                [
                    drivers.len().to_string(),
                    names.iter().take(2).cloned().collect::<Vec<_>>().join(", "),
                    topo.iter().take(2).cloned().collect::<Vec<_>>().join(", "),
                ],
                vec![
                    ("节点", text(&meta["name"]).into()),
                    ("驱动列表", details_lines.join("\n")),
                    ("拓扑键", topo.join(", ")),
                ],
                drivers.is_empty(),
            )
        }
        _ => unreachable!(),
    }
}

fn project_cluster_and_workloads(
    kind: Kind,
    value: &Value,
    meta: &Value,
    spec: &Value,
    status: &Value,
) -> ProjectedRow {
    match kind {
        Kind::ControllerRevisions => {
            let rev = value["revision"].as_i64().map(|n| n.to_string()).unwrap_or_default();
            let owners: Vec<String> = objects(&meta["ownerReferences"])
                .map(|o| format!("{}/{}", text(&o["kind"]), text(&o["name"])))
                .collect();
            let data_keys = key_names(&value["data"]);
            (
                [
                    rev.clone(),
                    owners.join(", "),
                    text(&meta["creationTimestamp"]).into(),
                ],
                vec![
                    ("修订版本", rev),
                    ("所属控制器", owners.join(", ")),
                    ("数据键", data_keys),
                ],
                false,
            )
        }
        Kind::VerticalPodAutoscalers => {
            let target_ref = &spec["targetRef"];
            let target_label = {
                let k = text(&target_ref["kind"]);
                let n = text(&target_ref["name"]);
                if k.is_empty() { n.to_owned() } else { format!("{k}/{n}") }
            };
            let update_mode = spec["updatePolicy"]["updateMode"].as_str().unwrap_or("Auto");
            let recs: Vec<String> = objects(&status["recommendation"]["containerRecommendations"])
                .map(|rec| {
                    let cname = text(&rec["containerName"]);
                    let cpu = text(&rec["target"]["cpu"]);
                    let mem = text(&rec["target"]["memory"]);
                    format!("{cname}: cpu={cpu}, mem={mem}")
                })
                .collect();
            let summary = recs.first().cloned().unwrap_or_else(|| "暂无推荐".into());
            let conds: Vec<String> = objects(&status["conditions"])
                .map(|c| format!("{}={} ({})", text(&c["type"]), text(&c["status"]), text(&c["reason"])))
                .collect();
            let attention = objects(&status["conditions"]).any(|c| {
                let t = text(&c["type"]);
                let s = text(&c["status"]);
                (t == "RecommendationProvided" && s == "False")
                    || (t == "ConfigUnsupported" && s == "True")
            });
            (
                [target_label.clone(), update_mode.into(), summary],
                vec![
                    ("伸缩目标", target_label),
                    ("更新模式", update_mode.into()),
                    ("容器推荐值", recs.join("\n")),
                    ("状态条件", conds.join("\n")),
                ],
                attention,
            )
        }
        Kind::PodTemplates => {
            let containers: Vec<_> = objects(&value["template"]["spec"]["containers"]).collect();
            let imgs: Vec<String> = containers
                .iter()
                .map(|c| text(&c["image"]).to_owned())
                .filter(|s| !s.is_empty())
                .collect();
            let labels = pairs(&value["template"]["metadata"]["labels"]);
            (
                [
                    containers.len().to_string(),
                    imgs.first().cloned().unwrap_or_default(),
                    text(&meta["creationTimestamp"]).into(),
                ],
                vec![("容器镜像", imgs.join(", ")), ("模板标签", labels)],
                false,
            )
        }
        Kind::Namespaces => {
            let phase = text(&status["phase"]);
            (
                [
                    phase.into(),
                    entry_count(&meta["labels"]).to_string(),
                    text(&meta["creationTimestamp"]).into(),
                ],
                vec![
                    ("标签", pairs(&meta["labels"])),
                    ("终结器", strings(&spec["finalizers"])),
                ],
                phase != "Active",
            )
        }
        Kind::Events => {
            let event = project_event(value);
            let involved = &value["involvedObject"];
            let object_name = text(&involved["name"]);
            let object = if object_name.is_empty() {
                String::new()
            } else {
                format!("{}/{object_name}", text(&involved["kind"]))
            };
            let source = value["reportingComponent"]
                .as_str()
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| text(&value["source"]["component"]));
            let warning = event.kind == "Warning";
            (
                [event.kind, event.reason, event.time],
                vec![
                    ("关联资源", object),
                    ("消息", event.message),
                    ("次数", event.count.to_string()),
                    ("来源", source.into()),
                ],
                warning,
            )
        }
        Kind::PriorityClasses => (
            [
                value["value"].as_i64().map(|p| p.to_string()).unwrap_or_default(),
                if value["globalDefault"] == true { "是" } else { "否" }.into(),
                value["preemptionPolicy"]
                    .as_str()
                    .unwrap_or("PreemptLowerPriority")
                    .into(),
            ],
            vec![("说明", text(&value["description"]).into())],
            false,
        ),
        Kind::RuntimeClasses => {
            let selector = pairs(&value["scheduling"]["nodeSelector"]);
            let overhead = pairs(&value["overhead"]["podFixed"]);
            let tolerations = objects(&value["scheduling"]["tolerations"])
                .map(|toleration| {
                    let key = toleration["key"].as_str().unwrap_or_default();
                    let effect = toleration["effect"].as_str().unwrap_or_default();
                    let operator = toleration["operator"].as_str().unwrap_or("Equal");
                    let val = toleration["value"].as_str().unwrap_or_default();
                    let mut fields = vec![
                        if key.is_empty() { "所有键" } else { key }.into(),
                        operator.into(),
                    ];
                    if operator != "Exists" {
                        fields.push(val.into());
                    }
                    fields.push(if effect.is_empty() { "所有效果" } else { effect }.into());
                    if let Some(seconds) = toleration["tolerationSeconds"].as_i64() {
                        fields.push(format!("{seconds}s"));
                    }
                    fields.join(" · ")
                })
                .collect::<Vec<_>>()
                .join("\n");
            (
                [text(&value["handler"]).into(), selector, overhead],
                vec![("容忍规则", tolerations)],
                false,
            )
        }
        _ => unreachable!(),
    }
}

fn project_rbac_and_custom(
    kind: Kind,
    value: &Value,
    meta: &Value,
    spec: &Value,
    status: &Value,
) -> ProjectedRow {
    match kind {
        Kind::ServiceAccounts => (
            [
                objects(&value["secrets"]).count().to_string(),
                objects(&value["imagePullSecrets"]).count().to_string(),
                value["automountServiceAccountToken"]
                    .as_bool()
                    .map_or("继承".into(), |v| v.to_string()),
            ],
            vec![(
                "镜像拉取凭据",
                objects(&value["imagePullSecrets"])
                    .map(|item| text(&item["name"]))
                    .collect::<Vec<_>>()
                    .join(", "),
            )],
            false,
        ),
        Kind::Roles | Kind::ClusterRoles => {
            let rules = objects(&value["rules"])
                .map(|rule| {
                    ["verbs", "apiGroups", "resources", "resourceNames", "nonResourceURLs"]
                        .into_iter()
                        .filter(|key| rule[*key].is_array())
                        .map(|key| format!("{key}  {}", strings(&rule[key])))
                        .collect::<Vec<_>>()
                        .join("\n")
                })
                .collect::<Vec<_>>();
            let aggregated = value["aggregationRule"].is_object();
            (
                [
                    rules.len().to_string(),
                    if aggregated { "是" } else { "否" }.into(),
                    text(&meta["creationTimestamp"]).into(),
                ],
                vec![("权限规则", rules.join("\n\n"))],
                false,
            )
        }
        Kind::RoleBindings | Kind::ClusterRoleBindings => {
            let role = &value["roleRef"];
            let subjects = objects(&value["subjects"])
                .map(|subject| {
                    let namespace = text(&subject["namespace"]);
                    let name = text(&subject["name"]);
                    let kind = text(&subject["kind"]);
                    if namespace.is_empty() {
                        format!("{kind} · {name}")
                    } else {
                        format!("{kind} · {namespace}/{name}")
                    }
                })
                .collect::<Vec<_>>();
            (
                [
                    text(&role["name"]).into(),
                    text(&role["kind"]).into(),
                    subjects.len().to_string(),
                ],
                vec![("绑定对象", subjects.join("\n"))],
                false,
            )
        }
        Kind::CustomDefinitions => (
            [
                text(&spec["group"]).into(),
                text(&spec["names"]["kind"]).into(),
                text(&spec["scope"]).into(),
            ],
            vec![(
                "可用版本",
                objects(&spec["versions"])
                    .filter(|version| version["served"] == true)
                    .map(|version| text(&version["name"]))
                    .collect::<Vec<_>>()
                    .join(", "),
            )],
            false,
        ),
        Kind::CustomInstances => {
            let attention = objects(&status["conditions"]).any(|condition| {
                matches!(
                    text(&condition["type"]),
                    "Ready" | "Synced" | "Accepted" | "Programmed" | "ResolvedRefs" | "Valid"
                ) && text(&condition["status"]) == "False"
            });
            (
                [
                    text(&status["phase"]).into(),
                    entry_count(&meta["labels"]).to_string(),
                    text(&meta["creationTimestamp"]).into(),
                ],
                vec![
                    ("标签", pairs(&meta["labels"])),
                    (
                        "条件",
                        objects(&status["conditions"])
                            .map(|condition| {
                                format!(
                                    "{} · {}  {}",
                                    text(&condition["type"]),
                                    text(&condition["status"]),
                                    text(&condition["reason"])
                                )
                            })
                            .collect::<Vec<_>>()
                            .join("\n"),
                    ),
                ],
                attention,
            )
        }
        _ => unreachable!(),
    }
}

fn project_argo_meta(kind: Kind, spec: &Value, status: &Value) -> ProjectedRow {
    match kind {
        Kind::ArgoApplicationSets => {
            let mut generators: Vec<_> = objects(&spec["generators"])
                .filter_map(Value::as_object)
                .flat_map(|generator| generator.keys())
                .filter(|key| key.as_str() != "selector")
                .map(String::as_str)
                .collect();
            generators.sort_unstable();
            generators.dedup();
            let error = objects(&status["conditions"]).any(|condition| {
                condition["type"] == "ErrorOccurred" && condition["status"] == "True"
            });
            let ready = objects(&status["conditions"]).any(|condition| {
                condition["type"] == "ResourcesUpToDate" && condition["status"] == "True"
            });
            let state = if error {
                "生成失败"
            } else if ready {
                "生成就绪"
            } else {
                "待生成"
            };
            let template = &spec["template"]["spec"];
            let conditions = objects(&status["conditions"])
                .take(40)
                .map(|condition| {
                    let reason = [
                        text(&condition["type"]),
                        text(&condition["status"]),
                        text(&condition["reason"]),
                    ]
                    .join(" · ");
                    let message: String = text(&condition["message"]).chars().take(2000).collect();
                    if message.is_empty() {
                        reason
                    } else {
                        format!("{reason}\n{message}")
                    }
                })
                .collect::<Vec<_>>()
                .join("\n");
            (
                [
                    generators.join(", "),
                    state.into(),
                    text(&template["project"]).into(),
                ],
                vec![
                    ("模板名称", text(&spec["template"]["metadata"]["name"]).into()),
                    (
                        "模板目标命名空间",
                        text(&template["destination"]["namespace"]).into(),
                    ),
                    ("条件", conditions),
                ],
                error,
            )
        }
        Kind::ArgoProjects => {
            let destinations: Vec<_> = objects(&spec["destinations"])
                .map(|item| {
                    let target = item["name"]
                        .as_str()
                        .filter(|name| !name.is_empty())
                        .unwrap_or(text(&item["server"]));
                    format!("{target} / {}", text(&item["namespace"]))
                })
                .collect();
            (
                [
                    text(&spec["description"]).into(),
                    objects(&spec["sourceRepos"]).count().to_string(),
                    destinations.len().to_string(),
                ],
                vec![
                    ("允许的源仓库", strings(&spec["sourceRepos"])),
                    ("允许的目标", destinations.join("\n")),
                    (
                        "Application 来源命名空间",
                        strings(&spec["sourceNamespaces"]),
                    ),
                    (
                        "角色",
                        objects(&spec["roles"])
                            .map(|role| text(&role["name"]))
                            .collect::<Vec<_>>()
                            .join(", "),
                    ),
                ],
                false,
            )
        }
        _ => unreachable!(),
    }
}
