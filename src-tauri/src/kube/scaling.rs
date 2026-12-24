use super::{
    aks, continuation, dns_fragment, label, list,
    object_actions::read_object,
    resources::{objects, Kind},
    text, url_encode, PodRef, Scope, PAGE,
};
use serde::Serialize;
use serde_json::Value;

#[derive(Serialize)]
pub struct Stage {
    stage: &'static str,
    resource: String,
    state: &'static str,
    evidence: Vec<String>,
}

impl Stage {
    fn new(stage: &'static str, resource: String) -> Self {
        Self {
            stage,
            resource,
            state: "observed",
            evidence: Vec::new(),
        }
    }

    fn unknown(stage: &'static str, resource: String, reason: String) -> Self {
        Self {
            stage,
            resource,
            state: "unknown",
            evidence: vec![reason],
        }
    }
}

fn reason(condition: &Value) -> String {
    [text(&condition["reason"]), text(&condition["message"])]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" · ")
}

fn hpa_stage(hpa: &Value) -> Stage {
    let mut stage = Stage::new("HPA", text(&hpa["metadata"]["name"]).into());
    let status = &hpa["status"];
    if let (Some(desired), Some(max)) = (
        status["desiredReplicas"].as_u64(),
        hpa["spec"]["maxReplicas"].as_u64(),
    ) {
        stage
            .evidence
            .push(format!("desiredReplicas={desired} / maxReplicas={max}"));
    }
    if status["observedGeneration"]
        .as_i64()
        .zip(hpa["metadata"]["generation"].as_i64())
        .is_some_and(|(seen, current)| seen < current)
    {
        stage.state = "unknown";
        stage
            .evidence
            .push("status.observedGeneration < metadata.generation".into());
        return stage;
    }
    let mut observed = false;
    for condition in objects(&hpa["status"]["conditions"]) {
        let kind = text(&condition["type"]);
        let status = text(&condition["status"]);
        if matches!(kind, "ScalingActive" | "AbleToScale") {
            observed = true;
            match status {
                "False" => stage.state = "blocked",
                "Unknown" if stage.state != "blocked" => stage.state = "unknown",
                _ => {}
            }
        }
        if kind == "ScalingLimited" && status == "True" && condition["reason"] == "TooManyReplicas"
        {
            stage.state = "blocked";
        }
        stage
            .evidence
            .push(format!("{kind}={status} · {}", reason(condition)));
    }
    if !observed && stage.state != "blocked" {
        stage.state = "unknown";
    }
    stage
}

fn keda_owner(hpa: &Value) -> Option<PodRef> {
    let owner = super::controller(hpa)?;
    (owner["apiVersion"].as_str()?.split_once('/')?.0 == "keda.sh"
        && owner["kind"] == "ScaledObject")
        .then(|| PodRef {
            name: text(&owner["name"]).into(),
            uid: text(&owner["uid"]).into(),
        })
}

async fn keda_stage(scope: &Scope, owner: PodRef) -> Stage {
    let mut stage = Stage::new("KEDA", owner.name.clone());
    let get = async {
        owner.validate()?;
        let path = format!(
            "/apis/keda.sh/v1alpha1/namespaces/{}/scaledobjects/{}",
            scope.namespace, owner.name
        );
        read_object(
            scope,
            &path,
            &owner.name,
            Some(&owner.uid),
            &scope.namespace,
        )
        .await
    };
    match get.await {
        Ok(scaler) => {
            for trigger in objects(&scaler["spec"]["triggers"]) {
                stage
                    .evidence
                    .push(format!("trigger: {}", text(&trigger["type"])));
            }
            let mut ready = false;
            for condition in objects(&scaler["status"]["conditions"]) {
                let kind = text(&condition["type"]);
                let status = text(&condition["status"]);
                if kind == "Ready" && status == "True" {
                    ready = true;
                }
                if (kind == "Ready" && status == "False") || (kind == "Paused" && status == "True")
                {
                    stage.state = "blocked";
                }
                stage
                    .evidence
                    .push(format!("{kind}={status} · {}", text(&condition["reason"])));
            }
            if !ready && stage.state != "blocked" {
                stage.state = "unknown";
            }
        }
        Err(err) => return Stage::unknown("KEDA", owner.name, err),
    }
    stage
}

fn scale_path(scope: &Scope, reference: &Value) -> Option<String> {
    let name = reference["name"].as_str()?;
    if !resource_name(name) {
        return None;
    }
    let kind = match (
        reference["apiVersion"].as_str()?,
        reference["kind"].as_str()?,
    ) {
        ("apps/v1", "Deployment") => Kind::Deployments,
        ("apps/v1", "StatefulSet") => Kind::StatefulSets,
        ("apps/v1", "ReplicaSet") => Kind::ReplicaSets,
        ("v1", "ReplicationController") => Kind::ReplicationControllers,
        ("argoproj.io/v1alpha1", "Rollout") => Kind::ArgoRollouts,
        _ => return None,
    };
    Some(format!("{}/{name}/scale", kind.route(scope).ok()?))
}

fn resource_name(value: &str) -> bool {
    !value.is_empty() && value.len() <= 253 && value.split('.').all(dns_fragment)
}

fn pool_status(pool: &Value) -> Stage {
    let mut stage = Stage::new("Karpenter", text(&pool["metadata"]["name"]).into());
    let mut ready = false;
    for condition in objects(&pool["status"]["conditions"]).filter(|c| c["type"] == "Ready") {
        if condition["observedGeneration"]
            .as_i64()
            .zip(pool["metadata"]["generation"].as_i64())
            .is_some_and(|(seen, current)| seen < current)
        {
            stage
                .evidence
                .push("Ready: stale observedGeneration".into());
            continue;
        }
        ready = condition["status"] == "True";
        if condition["status"] == "False" {
            stage.state = "blocked";
        }
        stage.evidence.push(format!(
            "Ready={} · {}",
            text(&condition["status"]),
            reason(condition)
        ));
    }
    for (key, limit) in pool["spec"]["limits"].as_object().into_iter().flatten() {
        let usage = &pool["status"]["resources"][key];
        if usage.is_null() {
            continue;
        }
        let quantity = |v: &Value| {
            v.as_f64()
                .or_else(|| super::resources::quantity(v.as_str()?))
        };
        let display = |v: &Value| {
            v.as_str()
                .map(str::to_owned)
                .unwrap_or_else(|| v.to_string())
        };
        stage
            .evidence
            .push(format!("{key}: {} / {}", display(usage), display(limit)));
        if quantity(usage)
            .zip(quantity(limit))
            .is_some_and(|(used, max)| used >= max)
        {
            stage.state = "blocked";
        }
    }
    if !ready && stage.state != "blocked" {
        stage.state = "unknown";
    }
    stage
}

pub(super) fn controller_row(
    kind: Kind,
    value: &Value,
) -> ([String; 3], Vec<(&'static str, String)>, bool) {
    let status = &value["status"];
    let spec = &value["spec"];
    let meta = &value["metadata"];
    let annotations = &meta["annotations"];
    let conditions = objects(&status["conditions"]).collect::<Vec<_>>();
    let ready = conditions
        .iter()
        .find(|c| c["type"] == "Ready")
        .map(|c| text(&c["status"]));
    let reasons = conditions
        .iter()
        .map(|c| {
            format!(
                "{}={} · {}",
                text(&c["type"]),
                text(&c["status"]),
                reason(c)
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    let mut details = vec![("控制器状态", reasons)];
    let mut attention = ready != Some("True");
    let mut state = match ready {
        Some("True") => "Ready",
        Some("False") => "Failed",
        _ => "Unknown",
    };
    let (target, extra) = match kind {
        Kind::KedaScaledObjects | Kind::KedaScaledJobs => {
            let paused_at = annotations["autoscaling.keda.sh/paused-replicas"].as_str();
            let paused = annotations["autoscaling.keda.sh/paused"] == "true"
                || paused_at.is_some()
                || conditions
                    .iter()
                    .any(|c| c["type"] == "Paused" && c["status"] == "True");
            if paused {
                state = "Paused";
                attention = true;
            }
            if let Some(replicas) = paused_at {
                details.push(("暂停副本数", replicas.into()));
            }
            details.push(("HPA", text(&status["hpaName"]).into()));
            let target = if matches!(kind, Kind::KedaScaledJobs) {
                "Job".into()
            } else {
                let r = &spec["scaleTargetRef"];
                format!(
                    "{}/{}",
                    r["kind"].as_str().unwrap_or("Deployment"),
                    text(&r["name"])
                )
            };
            let triggers = objects(&spec["triggers"])
                .map(|t| text(&t["type"]))
                .collect::<Vec<_>>()
                .join(", ");
            (target, triggers)
        }
        Kind::KarpenterNodePools => {
            let summary = pool_status(value);
            if summary.state == "blocked" {
                state = "Constrained";
                attention = true;
            }
            details.push(("池容量", summary.evidence.join("\n")));
            let class = &spec["template"]["spec"]["nodeClassRef"];
            (
                format!("{}/{}", text(&class["kind"]), text(&class["name"])),
                status["resources"]["nodes"]
                    .as_str()
                    .map(str::to_owned)
                    .or_else(|| status["resources"]["nodes"].as_i64().map(|n| n.to_string()))
                    .unwrap_or_default(),
            )
        }
        Kind::KarpenterNodeClaims => (
            text(&meta["labels"]["karpenter.sh/nodepool"]).into(),
            text(&status["nodeName"]).into(),
        ),
        _ => unreachable!(),
    };
    ([state.into(), target, extra], details, attention)
}

/// Projects a Karpenter provider NodeClass (`EC2NodeClass` / `AKSNodeClass` / `GCENodeClass` / `ECSNodeClass`)
/// into Conch's 3-column table row + rich readiness/selector details so operators diagnosing Pending Pods
/// immediately see why a NodePool's underlying NodeClass is not ready (e.g. `SubnetsReady=False`, `AMIsReady=False`).
pub(super) fn node_class_row(value: &Value) -> ([String; 3], Vec<(&'static str, String)>, bool) {
    let spec = &value["spec"];
    let status = &value["status"];
    let api_version = text(&value["apiVersion"]);
    let provider_kind = {
        let k = text(&value["kind"]);
        if !k.is_empty() {
            k
        } else if api_version.starts_with("karpenter.k8s.aws") {
            "EC2NodeClass"
        } else if api_version.starts_with("karpenter.azure.com") {
            "AKSNodeClass"
        } else if api_version.starts_with("karpenter.k8s.gcp") {
            "GCENodeClass"
        } else if api_version.starts_with("karpenter.k8s.alibabacloud") {
            "ECSNodeClass"
        } else {
            "NodeClass"
        }
    };

    let conditions: Vec<_> = objects(&status["conditions"]).collect();
    let ready = conditions
        .iter()
        .find(|c| c["type"] == "Ready")
        .map(|c| text(&c["status"]));
    let any_failed = conditions.iter().any(|c| text(&c["status"]) == "False");
    let state = match (ready, any_failed) {
        (Some("True"), false) => "Ready",
        (Some("False"), _) | (_, true) => "Failed",
        _ => "Unknown",
    };
    let attention = state != "Ready";

    let cond_lines = conditions
        .iter()
        .map(|c| format!("{}={} · {}", text(&c["type"]), text(&c["status"]), reason(c)))
        .collect::<Vec<_>>()
        .join("\n");

    let mut summary_parts = Vec::new();
    let role = text(&spec["role"]);
    let inst_profile = text(&spec["instanceProfile"]);
    let svc_acct = text(&spec["serviceAccount"]);
    let ami_family = text(&spec["amiFamily"]);
    let img_family = text(&spec["imageFamily"]);
    let vnet = text(&spec["vnetSubnetID"]);

    if !ami_family.is_empty() {
        summary_parts.push(format!("amiFamily={ami_family}"));
    } else if !img_family.is_empty() {
        summary_parts.push(format!("imageFamily={img_family}"));
    }
    if !role.is_empty() {
        summary_parts.push(format!("role={role}"));
    } else if !inst_profile.is_empty() {
        summary_parts.push(format!("profile={inst_profile}"));
    } else if !svc_acct.is_empty() {
        summary_parts.push(format!("sa={svc_acct}"));
    }
    if !vnet.is_empty() {
        summary_parts.push(format!("vnet={vnet}"));
    }
    let subnets_cnt = objects(&status["subnets"]).count();
    let sg_cnt = objects(&status["securityGroups"]).count();
    let vsw_cnt = objects(&status["vSwitches"]).count();
    let ami_cnt = objects(&status["amis"]).count();
    let img_cnt = objects(&status["images"]).count();
    if subnets_cnt > 0 {
        summary_parts.push(format!("subnets={subnets_cnt} sg={sg_cnt}"));
    } else if vsw_cnt > 0 {
        summary_parts.push(format!("vSwitches={vsw_cnt} sg={sg_cnt}"));
    } else if sg_cnt > 0 {
        summary_parts.push(format!("sg={sg_cnt}"));
    }
    if summary_parts.is_empty() {
        summary_parts.push(api_version.into());
    }

    let mut details = vec![
        ("API 版本", api_version.into()),
        ("就绪条件", cond_lines),
    ];
    let resolved_net = if subnets_cnt > 0 {
        objects(&status["subnets"])
            .map(|s| format!("{} ({})", text(&s["id"]), text(&s["zone"])))
            .collect::<Vec<_>>()
            .join(", ")
    } else if vsw_cnt > 0 {
        objects(&status["vSwitches"])
            .map(|s| format!("{} ({})", text(&s["id"]), text(&s["zone"])))
            .collect::<Vec<_>>()
            .join(", ")
    } else if !vnet.is_empty() {
        vnet.into()
    } else {
        let terms = objects(&spec["subnetSelectorTerms"])
            .chain(objects(&spec["vSwitchSelectorTerms"]))
            .map(|t| t.to_string())
            .collect::<Vec<_>>()
            .join("; ");
        terms
    };
    if !resolved_net.is_empty() {
        details.push(("网络 / 子网", resolved_net));
    }

    let resolved_sec = if sg_cnt > 0 {
        objects(&status["securityGroups"])
            .map(|s| text(&s["id"]).to_string())
            .collect::<Vec<_>>()
            .join(", ")
    } else if !role.is_empty() || !inst_profile.is_empty() || !svc_acct.is_empty() {
        [role, inst_profile, svc_acct]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" · ")
    } else {
        String::new()
    };
    if !resolved_sec.is_empty() {
        details.push(("安全组 / 身份", resolved_sec));
    }

    let resolved_imgs = if ami_cnt > 0 {
        objects(&status["amis"])
            .take(5)
            .map(|a| format!("{} ({})", text(&a["id"]), text(&a["name"])))
            .collect::<Vec<_>>()
            .join("\n")
    } else if img_cnt > 0 {
        objects(&status["images"])
            .take(5)
            .map(|a| format!("{} ({})", text(&a["id"]), text(&a["name"])))
            .collect::<Vec<_>>()
            .join("\n")
    } else if !ami_family.is_empty() {
        ami_family.into()
    } else if !img_family.is_empty() {
        img_family.into()
    } else {
        String::new()
    };
    if !resolved_imgs.is_empty() {
        details.push(("节点镜像", resolved_imgs));
    }

    ([state.into(), provider_kind.into(), summary_parts.join(" · ")], details, attention)
}

pub(super) fn hpa_attention(value: &Value) -> (bool, String) {
    let stage = hpa_stage(value);
    (stage.state == "blocked", stage.evidence.join("\n"))
}

async fn node_pool_stages(
    scope: &Scope,
    nodes: std::collections::BTreeSet<String>,
    mut pools: std::collections::BTreeSet<String>,
) -> Vec<Stage> {
    // Pod nodeSelectors give a pool even before scheduling. Assigned nodes identify their actual pool.
    const LIMIT: usize = 12;
    let mut stages = Vec::new();
    if !nodes.is_empty() {
        let mut stage = Stage::new("Nodes", nodes.len().to_string());
        let node_count = nodes.len();
        let reads = nodes.into_iter().take(LIMIT).map(|node| async move {
            if !resource_name(&node) {
                return Err("Invalid node name".to_owned());
            }
            read_object(scope, &format!("/api/v1/nodes/{node}"), &node, None, "").await
        });
        use futures_util::StreamExt;
        let mut results = futures_util::stream::iter(reads).buffered(4);
        while let Some(result) = results.next().await {
            match result {
                Ok(node) => {
                    let name = text(&node["metadata"]["name"]);
                    let pool = text(&node["metadata"]["labels"]["karpenter.sh/nodepool"]);
                    if resource_name(pool) {
                        pools.insert(pool.to_owned());
                        stage.evidence.push(format!("{name} → {pool}"));
                    } else {
                        stage.evidence.push(name.into());
                    }
                }
                Err(error) => {
                    stage.state = "unknown";
                    stage.evidence.push(error);
                }
            }
        }
        if node_count > LIMIT {
            stage.state = "unknown";
            stage
                .evidence
                .push(format!("{} / {} nodes", LIMIT, node_count));
        }
        stages.push(stage);
    }
    let pool_count = pools.len();
    let mut referenced_classes: std::collections::BTreeSet<(String, String)> =
        std::collections::BTreeSet::new();
    let reads = pools.into_iter().take(LIMIT).map(|pool| async move {
        let prefix = match Kind::KarpenterNodePools.resolved_route(scope).await {
            Ok(path) => path,
            Err(e) => return (Stage::unknown("Karpenter", pool, e), None),
        };
        let path = format!("{prefix}/{pool}");
        match read_object(scope, &path, &pool, None, "").await {
            Ok(value) => {
                let nc = &value["spec"]["template"]["spec"]["nodeClassRef"];
                let nc_name = text(&nc["name"]);
                let nc_ref = if resource_name(nc_name) {
                    Some((text(&nc["kind"]).to_string(), nc_name.to_string()))
                } else {
                    None
                };
                (pool_status(&value), nc_ref)
            }
            Err(error) => (Stage::unknown("Karpenter", pool, error), None),
        }
    });
    use futures_util::StreamExt;
    let mut results = futures_util::stream::iter(reads).buffered(4);
    while let Some((stage, nc_ref)) = results.next().await {
        stages.push(stage);
        if let Some(pair) = nc_ref {
            referenced_classes.insert(pair);
        }
    }
    // Follow NodePool -> provider NodeClass readiness directly so Pending Pod triage pinpoints
    // SubnetsReady=False / AMIsReady=False without forcing the user to search raw CRDs.
    for (nc_kind, nc_name) in referenced_classes.into_iter().take(LIMIT) {
        let label = if nc_kind.is_empty() {
            nc_name.clone()
        } else {
            format!("{nc_kind}/{nc_name}")
        };
        match super::resources::resolve_karpenter_node_class_path(scope, &nc_name).await {
            Ok(path) => match read_object(scope, &path, &nc_name, None, "").await {
                Ok(val) => {
                    let (cols, details, attn) = node_class_row(&val);
                    let mut st = Stage::new("NodeClass", label);
                    st.state = if cols[0] == "Ready" {
                        "healthy"
                    } else if cols[0] == "Failed" {
                        "blocked"
                    } else {
                        "unknown"
                    };
                    if let Some((_, conds)) = details.iter().find(|(k, _)| *k == "就绪条件") {
                        for line in conds.lines().filter(|l| !l.trim().is_empty()).take(5) {
                            st.evidence.push(line.to_string());
                        }
                    }
                    if st.evidence.is_empty() && attn {
                        st.evidence.push(format!("状态：{}", cols[0]));
                    }
                    stages.push(st);
                }
                Err(err) => stages.push(Stage::unknown("NodeClass", label, err)),
            },
            Err(err) => stages.push(Stage::unknown("NodeClass", label, err)),
        }
    }
    if pool_count > LIMIT {
        stages.push(Stage::unknown(
            "Karpenter",
            String::new(),
            format!("{} / {} NodePools", LIMIT, pool_count),
        ));
    }
    stages
}

async fn workload_stages(scope: &Scope, reference: &Value) -> Vec<Stage> {
    let resource = format!("{}/{}", text(&reference["kind"]), text(&reference["name"]));
    let Some(path) = scale_path(scope, reference) else {
        return vec![Stage::unknown(
            "Workload",
            resource,
            "Unsupported scale target".into(),
        )];
    };
    let scale = match read_object(
        scope,
        &path,
        text(&reference["name"]),
        None,
        &scope.namespace,
    )
    .await
    {
        Ok(scale) => scale,
        Err(err) => return vec![Stage::unknown("Workload", resource, err)],
    };
    let mut workload = Stage::new("Workload", resource);
    if let (Some(desired), Some(current)) = (
        scale["spec"]["replicas"].as_i64(),
        scale["status"]["replicas"].as_i64(),
    ) {
        workload.evidence.push(format!(
            "spec.replicas={desired} / status.replicas={current}"
        ));
    }
    let mut stages = vec![workload];
    let selector = text(&scale["status"]["selector"]);
    if selector.is_empty() {
        stages.push(Stage::unknown(
            "Pods",
            String::new(),
            "scale.status.selector unavailable".into(),
        ));
        return stages;
    }
    let path = format!(
        "/api/v1/namespaces/{}/pods?limit={PAGE}&labelSelector={}",
        scope.namespace,
        url_encode(selector)
    );
    let page = scope.list_pages(&path).await;
    match page.as_ref().map_err(Clone::clone).and_then(list) {
        Err(err) => stages.push(Stage::unknown("Pods", String::new(), err)),
        Ok(pods) => {
            let mut stage = Stage::new("Pods", format!("{}", pods.len()));
            let mut nodes = std::collections::BTreeSet::new();
            let mut pools = std::collections::BTreeSet::new();
            for pod in pods {
                let pool = text(&pod["spec"]["nodeSelector"]["karpenter.sh/nodepool"]);
                if resource_name(pool) {
                    pools.insert(pool.into());
                }
                let node = text(&pod["spec"]["nodeName"]);
                if !node.is_empty() {
                    nodes.insert(node.to_owned());
                }
                for condition in objects(&pod["status"]["conditions"])
                    .filter(|c| c["type"] == "PodScheduled" && c["status"] == "False")
                {
                    stage.state = "blocked";
                    if stage.evidence.len() < 20 {
                        stage.evidence.push(format!(
                            "{} · {}",
                            text(&pod["metadata"]["name"]),
                            reason(condition)
                        ));
                    }
                }
            }
            if page.as_ref().ok().and_then(continuation).is_some() {
                stage.evidence.push("Partial pod list".into());
                if stage.state != "blocked" {
                    stage.state = "unknown";
                }
            }
            stages.push(stage);
            stages.extend(node_pool_stages(scope, nodes, pools).await);
        }
    }
    stages
}

#[derive(Clone, Copy, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ObservationKind {
    Controllers,
    PendingPods,
}

#[derive(Serialize)]
pub struct Observation {
    name: String,
    namespace: String,
    uid: String,
    controller: String,
    state: &'static str,
    message: String,
}

fn observation(kind: ObservationKind, value: &Value) -> Option<Observation> {
    let meta = &value["metadata"];
    let status = &value["status"];
    if !meta["deletionTimestamp"].is_null() {
        return None;
    }
    let (controller, state, message) = match kind {
        ObservationKind::Controllers => {
            let component = match meta["labels"]["app.kubernetes.io/name"].as_str()? {
                "keda-operator" => "KEDA",
                "karpenter" => "Karpenter",
                _ => return None,
            };
            let desired = value["spec"]["replicas"].as_u64().unwrap_or(1);
            let available = status["availableReplicas"].as_u64().unwrap_or(0);
            let state = if desired == 0 {
                "stopped"
            } else if status["observedGeneration"].as_i64().is_none()
                || meta["generation"].as_i64() != status["observedGeneration"].as_i64()
            {
                "unknown"
            } else if available >= desired {
                "ready"
            } else {
                "degraded"
            };
            (component.into(), state, format!("{available} / {desired}"))
        }
        ObservationKind::PendingPods => {
            if status["phase"] != "Pending" {
                return None;
            }
            let scheduled = objects(&status["conditions"]).find(|c| c["type"] == "PodScheduled");
            let blocked =
                scheduled.is_some_and(|c| c["status"] == "False" && c["reason"] == "Unschedulable");
            (
                String::new(),
                if blocked { "unschedulable" } else { "pending" },
                scheduled.map(reason).unwrap_or_default(),
            )
        }
    };
    Some(Observation {
        name: meta["name"].as_str()?.into(),
        namespace: meta["namespace"].as_str()?.into(),
        uid: meta["uid"].as_str()?.into(),
        controller,
        state,
        message,
    })
}

#[tauri::command]
pub async fn kube_scaling_observations(
    scope: Scope,
    kind: ObservationKind,
    cursor: Option<String>,
    profiles: tauri::State<'_, aks::Profiles>,
) -> Result<super::Page<Observation>, String> {
    let scope = scope.bind(&profiles)?;
    let (path, selector, value) = match kind {
        ObservationKind::Controllers => (
            "/apis/apps/v1/deployments".to_owned(),
            "labelSelector",
            "app.kubernetes.io/name in (keda-operator,karpenter)",
        ),
        ObservationKind::PendingPods => (
            scope.collection_path("/api/v1", "pods")?,
            "fieldSelector",
            "status.phase=Pending",
        ),
    };
    let list_path = format!("{path}?limit={PAGE}&{selector}={}", url_encode(value));
    let response = scope.list_pages_from(&list_path, cursor).await?;
    scope.verify_source(&profiles)?;
    let items = list(&response)?
        .iter()
        .filter_map(|item| observation(kind, item))
        .collect();
    let cursor = continuation(&response);
    Ok(super::Page {
        items,
        limited: cursor.is_some(),
        cursor,
        resource_version: super::resource_version(&response),
    })
}

#[tauri::command]
pub async fn kube_hpa_scaling_chain(
    scope: Scope,
    target: PodRef,
    profiles: tauri::State<'_, aks::Profiles>,
) -> Result<Vec<Stage>, String> {
    target.validate()?;
    let scope = scope.bind(&profiles)?;
    if !label(&scope.namespace) {
        return Err("请选择 HPA 所在的命名空间。".into());
    }
    let fingerprint = scope.tool_config().await?;
    let path = format!(
        "{}/{}",
        Kind::HorizontalPodAutoscalers.route(&scope)?,
        target.name
    );
    let hpa = read_object(
        &scope,
        &path,
        &target.name,
        Some(&target.uid),
        &scope.namespace,
    )
    .await?;
    let (scaler, workloads) = tokio::join!(
        async {
            match keda_owner(&hpa) {
                Some(owner) => Some(keda_stage(&scope, owner).await),
                None => None,
            }
        },
        workload_stages(&scope, &hpa["spec"]["scaleTargetRef"]),
    );
    scope.verify_source(&profiles)?;
    scope.verify_tool_config(fingerprint)?;
    let mut stages: Vec<_> = scaler.into_iter().collect();
    stages.push(hpa_stage(&hpa));
    stages.extend(workloads);
    Ok(stages)
}
