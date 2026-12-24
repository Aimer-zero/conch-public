use super::*;
use crate::kube::{
    json, list,
    resources::Kind,
    rollout_wire::RolloutWire,
    text, PodRef, Scope, PAGE,
};
use serde::Deserialize;
use serde_json::{json, Value};

pub(super) fn flux_transition(kind: Kind, live: &Value, action: Action, stamp: &str) -> Result<(&'static str, &'static str, Value, &'static str), String> {
    if !live["metadata"]["deletionTimestamp"].is_null() {
        return Err("Flux 资源正在终止，请刷新后重试。".into());
    }
    if matches!(kind, Kind::FluxHelmRepositories) && live["spec"]["type"] == "oci" {
        return Err("OCI HelmRepository 保存仓库连接。请通过引用它的 HelmChart 调和 Chart。".into());
    }
    let suspended = live["spec"]["suspend"] == true;
    match action {
        Action::FluxResetRetries if !matches!(kind, Kind::FluxHelmReleases) || !crate::kube::integrations::flux_helm_retries_exhausted(live) =>
            Err("请刷新并核对 HelmRelease 是否已用完重试次数，以及控制器是否支持重置。".into()),
        Action::FluxReconcile if kind.is_flux_notification_config() => Err("Alert 和 Provider 支持暂停和恢复通知。".into()),
        Action::FluxReconcile | Action::FluxResetRetries if !suspended => {
            let status = flux_status(live);
            if status.reconciling || (!status.requested_at.is_empty() && status.requested_at != status.handled_at) {
                return Err("已有调和请求正在等待或运行，请在详情中查看控制器状态。".into());
            }
            let mut annotations = live["metadata"]["annotations"].as_object().cloned().unwrap_or_default();
            annotations.insert(FLUX_REQUEST.into(), json!(stamp));
            let notice = if matches!(action, Action::FluxResetRetries) {
                annotations.insert(FLUX_RESET.into(), json!(stamp));
                "Helm 控制器将清除失败计数，并按当前配置重新尝试安装或升级。请先确认故障原因已处理。"
            } else if kind.is_reconcilable_flux_source() {
                "来源控制器将尝试重新获取并更新 Artifact。"
            } else {
                "控制器会使用当前可用的来源版本执行调和。资源是否恢复取决于调和结果。"
            };
            Ok(("metadata", "annotations", Value::Object(annotations), notice))
        }
        Action::FluxReconcile | Action::FluxResetRetries => Err("Flux 资源已暂停，请先恢复调和。".into()),
        Action::FluxSuspend if !suspended => Ok(("spec", "suspend", json!(true),
            match kind {
                Kind::FluxAlerts => "暂停后，此 Alert 的后续事件将停止投递。已开始的投递可能继续。",
                Kind::FluxProviders => "暂停后，引用此 Provider 的所有 Alert 将停止向该渠道投递。已开始的投递可能继续。",
                _ => "暂停后将停止后续自动调和。已经开始的操作可能继续。",
            })),
        Action::FluxResume if suspended => Ok(("spec", "suspend", json!(false),
            if kind.is_flux_notification_config() { "恢复后，符合规则的新事件可继续投递。" }
            else if kind.is_reconcilable_flux_source() { "恢复后，来源控制器可继续获取并发布 Artifact。" }
            else { "恢复后，控制器可立即应用当前来源版本。" })),
        _ => Err("Flux 资源已处于该状态，请刷新后重试。".into()),
    }
}





pub(super) type RolloutChanges = (&'static str, Vec<(&'static str, Value)>, &'static str);

pub(super) fn rollout_retry_patch(target: &PodRef, version: &str) -> Value {
    json!([
        {"op": "test", "path": "/metadata/uid", "value": target.uid},
        {"op": "test", "path": "/metadata/resourceVersion", "value": version},
        {"op": "test", "path": "/status/abort", "value": true},
        {"op": "replace", "path": "/status/abort", "value": false},
    ])
}

const ROLLOUT_HASH: &str = "rollouts-pod-template-hash";

pub(super) struct StableRollback {
    pub(super) name: String,
    pub(super) uid: String,
    pub(super) hash: String,
    pub(super) template: Value,
    pub(super) ready: u64,
    pub(super) replicas: u64,
}

pub(super) fn rollout_rollback_target(rollout: &Value) -> Result<&str, String> {
    let spec = &rollout["spec"];
    let status = rollout_status(rollout);
    let stable = text(&rollout["status"]["stableRS"]);
    let canary_active = matches!(status.phase.as_str(), "Progressing" | "Paused");
    if !rollout["metadata"]["deletionTimestamp"].is_null() || !spec["strategy"]["canary"].is_object()
        || spec["paused"] == true || (!status.aborted && !canary_active) || !crate::kube::label(stable) || status.current.is_empty()
        || status.current == stable || status.generation.is_none() || status.observed_generation != status.generation
    {
        return Err("请刷新并选择仍有独立稳定版本的进行中或已中止 Canary 发布。".into());
    }
    if !spec["workloadRef"].is_null() || !spec["template"]["spec"].is_object() {
        return Err("这个 Rollout 使用外部工作负载模板。请在原工作负载或 GitOps 来源中恢复。".into());
    }
    if !spec["strategy"]["canary"]["antiAffinity"].is_null() {
        return Err("该发布使用控制器注入的反亲和性，请从原发布清单恢复稳定模板。".into());
    }
    Ok(stable)
}


pub(super) async fn rollout_read(scope: &Scope, path: &str, fingerprint: u64, wire: Option<&RolloutWire>) -> Result<Vec<u8>, String> {
    if let Some(wire) = wire {
        if let Some(response) = wire.request(scope, path, None, fingerprint, LIMIT).await? {
            return Ok(response);
        }
    }
    scope.raw_request("get", path, LIMIT, None, Some(fingerprint)).await
}

pub(super) async fn stable_rollout(scope: &Scope, owner: &str, hash: &str, fingerprint: u64, wire: Option<&RolloutWire>) -> Result<StableRollback, String> {
    let path = scope.path("apps/replicasets")?;
    let query = format!("{path}?labelSelector={ROLLOUT_HASH}%3D{hash}&limit={PAGE}");
    let doc = json(&rollout_read(scope, &query, fingerprint, wire).await?)?;
    if doc["kind"] != "ReplicaSetList" || doc["apiVersion"] != "apps/v1" || !text(&doc["metadata"]["continue"]).is_empty() {
        return Err("稳定 ReplicaSet 查询不完整，请核对发布版本。".into());
    }
    let mut matches = list(&doc)?.iter().filter(|rs| {
        let meta = &rs["metadata"];
        meta["namespace"] == scope.namespace && meta["labels"][ROLLOUT_HASH] == hash
            && meta["deletionTimestamp"].is_null() && crate::kube::controller(rs).is_some_and(|reference|
                reference["apiVersion"] == "argoproj.io/v1alpha1" && reference["kind"] == "Rollout" && reference["uid"] == owner)
    });
    let rs = matches.next().ok_or("找不到此发布拥有的稳定 ReplicaSet。")?;
    if matches.next().is_some() {
        return Err("稳定 ReplicaSet 归属有冲突，请核对发布版本。".into());
    }
    let meta = &rs["metadata"];
    let name = text(&meta["name"]).to_owned();
    let uid = text(&meta["uid"]).to_owned();
    PodRef { name: name.clone(), uid: uid.clone() }.validate()?;
    if !text(&meta["annotations"]["rollout.argoproj.io/ephemeral-metadata"]).is_empty() {
        return Err("稳定 ReplicaSet 有控制器注入的临时标签或注解，请从原发布清单恢复。".into());
    }
    let mut template = rs["spec"]["template"].clone();
    let labels = template["metadata"]["labels"].as_object_mut()
        .ok_or("稳定 ReplicaSet 缺少 Pod 模板标签。")?;
    if labels.remove(ROLLOUT_HASH).as_ref().and_then(Value::as_str) != Some(hash) || !template["spec"].is_object() {
        return Err("稳定 ReplicaSet 的 Pod 模板与版本不一致。".into());
    }
    Ok(StableRollback {
        name, uid, hash: hash.into(), template,
        ready: rs["status"]["readyReplicas"].as_u64().unwrap_or(0),
        replicas: rs["spec"]["replicas"].as_u64().unwrap_or(0),
    })
}

pub(super) async fn preview_rollout_retry(scope: &Scope, target: &PodRef, version: &str, fingerprint: u64, wire: Option<&RolloutWire>) -> Result<Option<(Vec<u8>, Value)>, String> {
    let patch = serde_json::to_vec(&rollout_retry_patch(target, version)).map_err(|e| e.to_string())?;
    match patch_rollout(scope, &target.name, &patch, true, true, fingerprint, wire).await {
        Ok(output) => Ok(Some((patch, json(&output)?))),
        Err(error) if rollout_patch_unavailable(&error) => Ok(None),
        Err(error) => Err(format!("无法按所选版本预览重试。请核对当前发布状态。\n{error}")),
    }
}

pub(super) fn rollout_before_retry(checked: &Value, namespace: &str, target: &PodRef, version: &str) -> Result<Value, String> {
    let meta = &checked["metadata"];
    if checked["kind"] != "Rollout" || meta["name"] != target.name || meta["namespace"] != namespace
        || meta["uid"] != target.uid || meta["resourceVersion"] != version || checked["status"]["abort"] != false
    {
        return Err("重试预览与所选发布状态不一致，请刷新后重试。".into());
    }
    // The patch tested abort=true and the exact snapshot before changing only abort.
    let mut before = checked.clone();
    before["status"]["abort"] = json!(true);
    Ok(before)
}

pub(super) fn rollout_patch_unavailable(error: &str) -> bool {
    error.contains("unknown flag: --subresource")
        || (error.contains("Error from server (Forbidden)")
            && error.contains("cannot patch resource \"rollouts/status\" in API group \"argoproj.io\""))
}




pub(super) async fn patch_rollout(scope: &Scope, name: &str, data: &[u8], status: bool, dry_run: bool, fingerprint: u64, wire: Option<&RolloutWire>) -> Result<Vec<u8>, String> {
    if let Some(wire) = wire {
        let prefix = Kind::ArgoRollouts.route(scope)?;
        let suffix = if status { "/status" } else { "" };
        let dry = if dry_run { "?dryRun=All" } else { "" };
        let path = format!("{prefix}/{name}{suffix}{dry}");
        if let Some(response) = wire.request(scope, &path, Some(data), fingerprint, LIMIT).await? {
            return Ok(response);
        }
    }
    let snapshot = scope.snapshot_config(Some(fingerprint))?;
    let context = format!("--context={}", scope.context);
    let namespace = format!("--namespace={}", scope.namespace);
    let patch = format!("--patch={}", std::str::from_utf8(data).map_err(|e| e.to_string())?);
    // A named CLI lookup would also require GET permission on the status subresource.
    let resource = serde_json::to_vec(&json!({
        "apiVersion": "argoproj.io/v1alpha1", "kind": "Rollout",
        "metadata": { "name": name, "namespace": scope.namespace },
    })).map_err(|e| e.to_string())?;
    let mut args = vec![context.as_str(), &namespace, "--request-timeout=8s", "patch", "-f", "-",
        "--type=json", &patch, "-o", "json"];
    if status { args.push("--subresource=status"); }
    if dry_run { args.push("--dry-run=server"); }
    let output = run_cli_input("kubectl", &args, LIMIT, 15, scope.command_config(&snapshot), Some(&resource)).await;
    scope.verify_config(fingerprint)?;
    output
}

pub(super) fn rollout_transition(live: &Value, action: Action) -> Result<RolloutChanges, String> {
    let paused = live["spec"]["paused"] == true;
    let aborted = live["status"]["abort"] == true;
    let phase = text(&live["status"]["phase"]);
    let updating = !text(&live["status"]["currentPodHash"]).is_empty()
        && live["status"]["currentPodHash"] != live["status"]["stableRS"];
    if !live["metadata"]["deletionTimestamp"].is_null() {
        return Err("Rollout 正在终止，请刷新后重试。".into());
    }
    let one = |section, field, value, notice| Ok((section, vec![(field, value)], notice));
    match action {
        Action::RolloutPause if !aborted && !paused && phase == "Progressing" =>
            one("spec", "paused", json!(true), "发布保持在当前步骤，现有副本继续运行。"),
        Action::RolloutResume if !aborted && paused =>
            one("spec", "paused", json!(false), "解除手动暂停，控制器仍会执行剩余步骤与分析。"),
        Action::RolloutAbort if !aborted && updating && matches!(phase, "Progressing" | "Paused") =>
            one("status", "abort", json!(true), "控制器将停止金丝雀发布并恢复稳定版本流量，发布模板仍保留本次修改。"),
        Action::RolloutRetry if aborted && !paused =>
            one("status", "abort", json!(false), "重试当前发布前，请确认分析失败原因已处理。"),
        Action::RolloutPromote if !aborted && !paused && updating && matches!(phase, "Paused" | "Progressing") => {
            let status = &live["status"];
            let steps = live["spec"]["strategy"]["canary"]["steps"].as_array().map_or(0, Vec::len);
            let index = status["currentStepIndex"].as_u64().unwrap_or(0);
            let controller_paused = status["pauseConditions"].as_array().is_some_and(|items| !items.is_empty());
            let inconclusive = controller_paused && status["controllerPause"] == true
                && status["canary"]["currentStepAnalysisRunStatus"]["status"] == "Inconclusive";
            let mut changes = vec![("pauseConditions", Value::Null)];
            if inconclusive || !controller_paused {
                if index >= steps as u64 {
                    return Err("当前没有可推进的步骤。".into());
                }
                changes.push(("currentStepIndex", json!(index + 1)));
                if inconclusive {
                    changes.push(("controllerPause", json!(false)));
                }
            }
            Ok(("status", changes, "发布将继续。当前分析步骤可能被跳过，剩余步骤仍由控制器执行。"))
        }
        Action::RolloutPromoteFull if !aborted && !paused && updating
            && live["status"]["promoteFull"] != true && matches!(phase, "Paused" | "Progressing") =>
            one("status", "promoteFull", json!(true), "将跳过剩余暂停和分析，并将新修订推进为稳定版本。"),
        Action::RolloutRestart => {
            let stamp = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
            let notice = if live["spec"]["replicas"].as_u64().unwrap_or(1) == 1 {
                "控制器会依次重建 Pod。单副本工作负载在重启时可能短暂中断。"
            } else {
                "控制器会依次重建 Pod，保留当前发布版本。"
            };
            one("spec", "restartAt", json!(stamp), notice)
        }
        _ => Err("当前发布状态不允许该操作，请重新读取。".into()),
    }
}



pub(super) fn cronjob_run(cron: &Value, name: &str) -> Result<Value, String> {
    if name.len() > 63 || !crate::kube::dns_fragment(name) {
        return Err("Job 名称最多 63 字符，只能使用小写字母、数字和连字符，首尾须为字母或数字。".into());
    }
    let template = &cron["spec"]["jobTemplate"];
    if !template["spec"].is_object() {
        return Err("CronJob 缺少可运行的 Job 模板。".into());
    }
    let mut annotations = template["metadata"]["annotations"]
        .as_object()
        .cloned()
        .unwrap_or_default();
    annotations.insert("cronjob.kubernetes.io/instantiate".into(), json!("manual"));
    let meta = &cron["metadata"];
    Ok(json!({ "apiVersion": "batch/v1", "kind": "Job",
        "metadata": { "name": name, "namespace": meta["namespace"],
            "annotations": annotations, "labels": template["metadata"]["labels"],
            "ownerReferences": [{ "apiVersion": "batch/v1", "kind": "CronJob", "name": meta["name"],
                "uid": meta["uid"], "controller": true }] },
        "spec": template["spec"] }))
}


pub(super) fn removal_body(target: &PodRef, namespace: &str, version: &str, evict: bool, dry_run: bool, propagation: Option<DeletionPropagation>) -> Vec<u8> {
    let mut options = json!({ "apiVersion": "v1", "kind": "DeleteOptions",
        "preconditions": { "uid": target.uid, "resourceVersion": version } });
    // Kubernetes uses DeleteOptions.dryRun for a DELETE request with a body.
    if dry_run { options["dryRun"] = json!(["All"]); }
    if let Some(propagation) = propagation { options["propagationPolicy"] = json!(propagation.value()); }
    let body = if evict {
        json!({ "apiVersion": "policy/v1", "kind": "Eviction",
            "metadata": { "name": target.name, "namespace": namespace }, "deleteOptions": options
        })
    } else {
        options
    };
    body.to_string().into_bytes()
}




#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TrackedRollout {
    pub(super) generation: u64,
    pub(super) current: String,
}

impl TrackedRollout {
    pub(super) fn verify(&self, live: &RolloutStatus) -> Result<(), String> {
        if self.generation == 0 || self.current.is_empty() || live.current != self.current
            || live.generation != Some(self.generation) || live.observed_generation != Some(self.generation)
            || !live.aborted || live.paused {
            return Err("跟踪的发布已变更或不再处于中止状态。请回到发布跟踪重新核对。".into());
        }
        Ok(())
    }
}


pub(super) async fn patch_annotations(
    scope: &Scope,
    kind: Kind,
    name: &str,
    patch: &[u8],
    fingerprint: u64,
    dry_run: bool,
) -> Result<Vec<u8>, String> {
    let resource = match kind {
        Kind::Nodes => "nodes",
        Kind::ExternalSecrets => "externalsecrets.external-secrets.io",
        Kind::KedaScaledObjects => "scaledobjects.keda.sh",
        Kind::KedaScaledJobs => "scaledjobs.keda.sh",
        _ => return Err("该资源不支持此注解操作。".into()),
    };
    let snapshot = scope.snapshot_config(Some(fingerprint))?;
    let context = format!("--context={}", scope.context);
    let namespace = format!("--namespace={}", scope.namespace);
    let payload = std::str::from_utf8(patch).map_err(|e| e.to_string())?;
    let mut args = vec![
        context.as_str(),
        "--request-timeout=8s",
        "patch",
        resource,
        name,
        "--type=merge",
        "-p",
        payload,
        "-o",
        "json",
    ];
    if !matches!(kind, Kind::Nodes) { args.push(namespace.as_str()); }
    if dry_run {
        args.push("--dry-run=server");
    }
    let result = run_cli_input(
        "kubectl",
        &args,
        2 * 1024 * 1024,
        15,
        scope.command_config(&snapshot),
        None,
    )
    .await;
    scope.verify_config(fingerprint)?;
    result
}

pub(super) fn karpenter_protection_change(kind: Kind, live: &Value, protect: bool) -> Result<(Value, String, String), String> {
    const KEY: &str = "karpenter.sh/do-not-disrupt";
    let meta = &live["metadata"];
    if !matches!(kind, Kind::Nodes) || !meta["deletionTimestamp"].is_null() ||
        meta["labels"]["karpenter.sh/nodepool"].as_str().unwrap_or_default().is_empty() {
        return Err("该节点未归属 Karpenter 节点池或正在终止。".into());
    }
    let was_protected = meta["annotations"][KEY] == "true";
    if protect == was_protected {
        return Err("节点已经处于所选保护状态，请刷新。".into());
    }
    let change = if protect { json!("true") } else { Value::Null };
    let before = format!("{KEY} = {}", if was_protected { "true" } else { "未启用" });
    let after = format!("{KEY} = {}", if protect { "true" } else { "移除" });
    Ok((json!({(KEY): change}), before, after))
}

pub(super) fn keda_annotation_change(
    kind: Kind,
    live: &Value,
    action: &Action,
) -> Result<(Value, String, String), String> {
    const PAUSED: &str = "autoscaling.keda.sh/paused";
    const REPLICAS: &str = "autoscaling.keda.sh/paused-replicas";
    if !matches!(kind, Kind::KedaScaledObjects | Kind::KedaScaledJobs)
        || !live["metadata"]["deletionTimestamp"].is_null()
    {
        return Err("请选择有效的 KEDA 对象。".into());
    }
    let annotations = &live["metadata"]["annotations"];
    let object = matches!(kind, Kind::KedaScaledObjects);
    let fixed = if object {
        annotations[REPLICAS].as_str()
    } else {
        None
    };
    let paused = annotations[PAUSED]
        .as_str()
        .is_some_and(|s| s.eq_ignore_ascii_case("true"));
    let before = if let Some(n) = fixed {
        format!("固定在 {n} 个副本")
    } else if paused {
        "已暂停".into()
    } else {
        "无暂停注解".into()
    };
    let (mut change, after) = match action {
        Action::KedaPause => (json!({(PAUSED):"true"}), "按当前规模暂停".into()),
        Action::KedaPauseAt { replicas } if object && *replicas <= i32::MAX as u32 => (
            json!({(PAUSED):null,(REPLICAS):replicas.to_string()}),
            format!("固定在 {replicas} 个副本并暂停"),
        ),
        Action::KedaResume => (json!({(PAUSED):null}), "解除暂停，按触发器调节".into()),
        _ => return Err("固定副本数仅适用于 ScaledObject，范围为 0 到 2147483647。".into()),
    };
    if object && !matches!(action, Action::KedaPauseAt { .. }) {
        change[REPLICAS] = Value::Null;
    }
    if change
        .as_object()
        .is_some_and(|keys| keys.iter().all(|(k, v)| &annotations[k] == v))
    {
        return Err("该伸缩对象已处于所选设置。".into());
    }
    Ok((change, before, after))
}
