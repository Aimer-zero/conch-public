use super::*;
use crate::kube::{
    json, list, operations,
    resources::Kind,
    rollout_wire::RolloutWire,
    text, PodRef, Scope, PAGE,
};
use serde_json::{json, Value};
use std::time::{Duration, Instant, SystemTime};

#[allow(clippy::too_many_arguments)]
pub(super) async fn prepare(
    scope: Scope,
    kind: Kind,
    target: PodRef,
    expected: Option<&str>,
    action: Action,
    plans: &Plans,
    window: Option<&str>,
    tracked: Option<&TrackedRollout>,
) -> Result<(Prepared, Preview), String> {
    target.validate()?;
    let config_fingerprint = scope.preview_config().await?;
    let mut path = object_path(&scope, kind, &target.name).await?;
    let retry = matches!(action, Action::RolloutRetry);
    let rollback = matches!(action, Action::RolloutRollback);
    if tracked.is_some() && (!matches!(kind, Kind::ArgoRollouts) || !(retry || rollback)) {
        return Err("跟踪中的发布只支持重试或回退。".into());
    }
    let wire = if (retry || rollback) && matches!(kind, Kind::ArgoRollouts) {
        match window.and_then(|window| plans.take_warmed(window, &scope, &path, &target.uid, config_fingerprint)) {
            Some(warming) => warming.await.unwrap_or(Ok(None))?,
            None => RolloutWire::start(&scope, &path, config_fingerprint).await?,
        }
    } else {
        None
    };
    let retry_version = expected.filter(|version| tracked.is_none() && retry && matches!(kind, Kind::ArgoRollouts) && !version.is_empty());
    let prechecked_retry = if let Some(version) = retry_version {
        preview_rollout_retry(&scope, &target, version, config_fingerprint, wire.as_ref()).await?
    } else {
        None
    };
    let live = if let (Some((_, checked)), Some(version)) = (&prechecked_retry, retry_version) {
        rollout_before_retry(checked, &scope.namespace, &target, version)?
    } else if let Some(wire) = &wire {
        let bytes = rollout_read(&scope, &path, config_fingerprint, Some(wire)).await?;
        checked_identity(json(&bytes)?, &target.name, Some(&target.uid), &scope.namespace)?
    } else {
        read_current(&scope, kind, &path, &target.name, Some(&target.uid)).await?
    };
    let version = text(&live["metadata"]["resourceVersion"]).to_owned();
    if let Some(tracked) = tracked {
        tracked.verify(&rollout_status(&live))?;
    }
    if version.is_empty() || expected.is_some_and(|expected| expected != version && !((retry || rollback) && expected.is_empty())) {
        return Err("资源已更新。请重新读取最新内容并核对后重试。".into());
    }
    let expected = version.as_str();
    if matches!(kind, Kind::Deployments) && !matches!(action, Action::Delete { .. }) {
        return Err("请在 Deployment 操作中修改资源。".into());
    }
    let rollout_retry = retry.then(|| rollout_status(&live));
    let rollout_fault = (retry || rollback).then(|| rollout_status(&live).message).filter(|message| !message.is_empty());
    let mut rollout_revision = rollout_retry.as_ref().filter(|status| !status.current.is_empty()).map(|status| status.current.clone());
    let rollout_action = matches!(action, Action::RolloutPause | Action::RolloutResume | Action::RolloutAbort
        | Action::RolloutRetry | Action::RolloutRollback | Action::RolloutPromote | Action::RolloutPromoteFull | Action::RolloutRestart);
    if matches!(kind, Kind::ArgoRollouts) != rollout_action {
        return Err("请选择支持的资源和操作。".into());
    }
    if matches!(kind, Kind::ExternalSecrets) != matches!(action, Action::ExternalSecretRefresh) {
        return Err("请选择 ExternalSecret 刷新操作。".into());
    }
    let keda_action = matches!(action, Action::KedaPause | Action::KedaPauseAt { .. } | Action::KedaResume);
    if matches!(kind, Kind::KedaScaledObjects | Kind::KedaScaledJobs) != keda_action {
        return Err("请选择 KEDA 伸缩对象与对应操作。".into());
    }
    let flux_action = matches!(action, Action::FluxReconcile | Action::FluxResetRetries | Action::FluxSuspend | Action::FluxResume);
    if is_flux(kind) != flux_action {
        return Err("请选择支持的资源和操作。".into());
    }
    let argo_action = matches!(action, Action::ArgoSync { .. } | Action::ArgoRefresh | Action::ArgoHardRefresh);
    if matches!(kind, Kind::ArgoApplications) != argo_action {
        return Err("请选择支持的资源和操作。".into());
    }
    let operation = match &action {
        Action::Edit { .. } => "edit",
        Action::Scheduling { blocked: true } => "cordon",
        Action::Scheduling { blocked: false } => "uncordon",
        Action::Restart => "restart",
        Action::Scale { .. } => "scale",
        Action::Rollback { .. } => "rollback",
        Action::Drain => "drain",
        Action::Evict => "evict",
        Action::Delete { .. } => "delete",
        Action::Trigger { .. } => "trigger-cronjob",
        Action::Suspend => "suspend-cronjob",
        Action::Resume => "resume-cronjob",
        Action::KedaPause => "pause-keda",
        Action::KedaPauseAt { .. } => "pause-keda-at",
        Action::KedaResume => "resume-keda",
        Action::KarpenterProtect => "protect-karpenter-node",
        Action::KarpenterUnprotect => "unprotect-karpenter-node",
        Action::ExternalSecretRefresh => "refresh-external-secret",
        Action::FluxReconcile => "reconcile-flux",
        Action::FluxResetRetries => "reset-flux-retries",
        Action::FluxSuspend => "suspend-flux",
        Action::FluxResume => "resume-flux",
        Action::ArgoSync { prune: false } => "sync-argo-app",
        Action::ArgoSync { prune: true } => "prune-argo-app",
        Action::ArgoRefresh => "refresh-argo-app",
        Action::ArgoHardRefresh => "hard-refresh-argo-app",
        Action::RolloutPause => "pause-rollout",
        Action::RolloutResume => "resume-rollout",
        Action::RolloutAbort => "abort-rollout",
        Action::RolloutRetry => "retry-rollout",
        Action::RolloutRollback => "rollback-rollout",
        Action::RolloutPromote => "promote-rollout",
        Action::RolloutPromoteFull => "promote-rollout-full",
        Action::RolloutRestart => "restart-rollout",
    };
    let mut verb = match action {
        Action::Evict | Action::Trigger { .. } => "create",
        Action::Delete { .. } => "delete",
        _ => "replace",
    };
    let mut affected = Vec::new();
    let mut notices = Vec::new();
    let mut pdb_impacts = Vec::new();
    let mut prune_preview = None;
    let mut volume_reclaim = None;
    let mut rollout_rollback = None;
    let mut next = live.clone();
    let (data, before, after) = if matches!(action, Action::Drain) {
        if !matches!(kind, Kind::Nodes) {
            return Err("请选择节点。".into());
        }
        let route = format!("/apis/policy/v1/poddisruptionbudgets?limit={PAGE}");
        let budgets = scope.list_pages(&route).await?;
        if !text(&budgets["metadata"]["continue"]).is_empty() {
            return Err("相关 PDB 未完整读取。".into());
        }
        let pods = drain_pods(&scope, &target.name).await?;
        affected = pod_ids(&pods);
        let mut lines = vec![format!("节点 {} 上有 {} 个 Pod", target.name, pods.len())];
        for item in &pods {
            let meta = &item["metadata"];
            lines.push(format!(
                "{}/{}",
                text(&meta["namespace"]),
                text(&meta["name"])
            ));
        }
        let drain_class = pdb::classify_drain_pods(&pods);
        pdb_impacts = pdb::analyze_pdb_impacts_refs(list(&budgets)?, &drain_class.evictable_pods);
        for impact in &pdb_impacts {
            if impact.blocked {
                notices.push(format!(
                    "PDB 阻塞风险 {}/{}：{}",
                    impact.namespace, impact.name, impact.reason
                ));
            } else {
                notices.push(format!(
                    "匹配 PDB {}/{}：{}",
                    impact.namespace, impact.name, impact.reason
                ));
            }
        }
        if drain_class.daemonset_count > 0 {
            notices.push(format!(
                "已自动跳过 {} 个 DaemonSet Pod（--ignore-daemonsets）。",
                drain_class.daemonset_count
            ));
        }
        if !drain_class.standalone_pods.is_empty() {
            let preview_list = drain_class
                .standalone_pods
                .iter()
                .take(5)
                .cloned()
                .collect::<Vec<_>>()
                .join(", ");
            let suffix = if drain_class.standalone_pods.len() > 5 { " 等" } else { "" };
            notices.push(format!(
                "存在 {} 个无上级控制器的独立 Pod（{preview_list}{suffix}），驱逐后不会被自动重建，且默认可能阻止 Drain。",
                drain_class.standalone_pods.len()
            ));
        }
        notices.push("驱逐会遵守 PodDisruptionBudget。DaemonSet Pod 会保留。部分驱逐成功后超时，需要复查节点。".into());
        let preview_output = match drain(&scope, &target.name, true, config_fingerprint).await {
            Ok(out) => out,
            Err(err)
                if err.to_ascii_lowercase().contains("disruption budget")
                    && !pdb_impacts.is_empty() =>
            {
                notices.push(
                    "服务端排空预演触发 PDB 阻塞（部分 Pod 当前可中断配额为 0），详见下方 PDB 影响明细。".into(),
                );
                format!("服务端预演检测到 PodDisruptionBudget 阻塞（实际排空将等待 PDB 恢复配额）：\n{err}")
            }
            Err(err) => return Err(err),
        };
        (None, lines.join("\n"), preview_output)
    } else if matches!(action, Action::Evict | Action::Delete { .. }) {
        let evict = matches!(action, Action::Evict);
        if !can_delete(kind) || (evict && !matches!(kind, Kind::Pods)) || !live["metadata"]["deletionTimestamp"].is_null() {
            return Err("请选择支持该操作且尚未终止的资源。".into());
        }
        if evict { path.push_str("/eviction"); }
        let propagation = match action {
            Action::Delete { propagation } if workload_deletion(kind) => Some(propagation.unwrap_or(DeletionPropagation::Background)),
            Action::Delete { propagation: Some(_) } => return Err("此资源不支持选择从属资源删除方式。".into()),
            _ => None,
        };
        let dry_run = removal_body(&target, &scope.namespace, expected, evict, true, propagation);
        if matches!(kind, Kind::Pods) && evict {
            let pdb_route = format!(
                "/apis/policy/v1/namespaces/{}/poddisruptionbudgets?limit={PAGE}",
                scope.namespace
            );
            match scope.list_pages(&pdb_route).await {
                Ok(budgets) => {
                    if let Ok(items) = list(&budgets) {
                        pdb_impacts =
                            pdb::analyze_pdb_impacts(items, std::slice::from_ref(&live));
                        for impact in &pdb_impacts {
                            if impact.blocked {
                                notices.push(format!(
                                    "PDB 阻塞风险 {}/{}：{}",
                                    impact.namespace, impact.name, impact.reason
                                ));
                            } else {
                                notices.push(format!(
                                    "受 PDB {}/{} 保护：{}",
                                    impact.namespace, impact.name, impact.reason
                                ));
                            }
                        }
                    }
                }
                Err(_) => {
                    notices.push(
                        "无法读取命名空间 PodDisruptionBudget，驱逐仍受服务端 PDB 约束。"
                            .into(),
                    );
                }
            }
        }
        if let Err(err) = scope
            .raw_request(
                verb,
                &format!("{path}?dryRun=All"),
                LIMIT,
                Some(&dry_run),
                Some(config_fingerprint),
            )
            .await
        {
            if evict && !pdb_impacts.is_empty() {
                let blocked_summary = pdb_impacts
                    .iter()
                    .map(|p| format!("{}/{}（{}）", p.namespace, p.name, p.reason))
                    .collect::<Vec<_>>()
                    .join("；");
                return Err(format!("{err}\n命中 PDB：{blocked_summary}"));
            }
            return Err(err);
        }
        let data = removal_body(&target, &scope.namespace, expected, evict, false, propagation);
        let resource = text(&live["kind"]);
        if matches!(kind, Kind::Pods) {
            if crate::kube::controller(&live).is_none() {
                notices.push("此 Pod 没有上级控制器，终止后可能需要手动重建。".into());
            }
            if evict {
                notices.push("驱逐受 PodDisruptionBudget 约束。".into());
            } else {
                notices.push("直接删除不受 PodDisruptionBudget 保护。".into());
            }
        } else if matches!(kind, Kind::PersistentVolumeClaims) {
            notices.push("仍被 Pod 使用的 PVC 可能留在删除中，直到工作负载释放它。".into());
            let volume = text(&live["spec"]["volumeName"]);
            if !volume.is_empty() {
                volume_reclaim = pvc_volume_reclaim(&scope, &live, config_fingerprint).await;
                if let Some(reclaim) = &volume_reclaim {
                    notices.push(format!("绑定卷 {}，回收策略 {}。", reclaim.name, reclaim.policy));
                    notices.push(match reclaim.policy.as_str() {
                        "Retain" => "卷和底层数据将保留，需要另行管理。",
                        "Delete" => "存储驱动可能删除绑定卷和底层数据。",
                        _ => "回收过程可能清除绑定卷中的数据。",
                    }.into());
                } else {
                    notices.push(format!("无法核实绑定卷 {volume} 的回收策略。删除声明可能连带删除卷和数据。"));
                }
            }
        } else if let Some(propagation) = propagation {
            notices.push(propagation.notice().into());
            if let Some(owner) = crate::kube::controller(&live) {
                notices.push(format!("上级 {}/{} 可能重新创建此资源。", text(&owner["kind"]), text(&owner["name"])));
            }
            if matches!(kind, Kind::StatefulSets)
                && live["spec"]["volumeClaimTemplates"].as_array().is_some_and(|templates| !templates.is_empty()) {
                let policy = live["spec"]["persistentVolumeClaimRetentionPolicy"]["whenDeleted"].as_str().unwrap_or("Retain");
                notices.push(format!("删除时的 PVC 保留策略为 {policy}。"));
                if policy == "Delete" && !matches!(propagation, DeletionPropagation::Orphan) {
                    notices.push("级联删除可能移除卷声明。请先核对底层卷的回收策略。".into());
                }
            }
        } else {
            notices.push(match kind {
                Kind::Services => "删除 Service 会影响通过其稳定地址访问的流量。",
                Kind::Endpoints => "删除手动管理的 Endpoints 会中断无选择器 Service 的后端解析；若由 Service 选择器自动维护，控制器可能重新创建。",
                Kind::Ingresses => "删除 Ingress 会撤销此资源定义的入口路由。",
                Kind::IngressClasses => "删除 IngressClass 后，引用此类的 Ingress 可能无法继续由对应控制器调和。",
                Kind::NetworkPolicies => "删除后，所选 Pod 的流量访问将按剩余策略重新判定。",
                Kind::GatewayClasses => "引用此 GatewayClass 的 Gateway 可能无法继续调和。",
                Kind::Gateways => "此 Gateway 的监听器将被移除，关联路由的流量可能中断。",
                Kind::HttpRoutes => "移除此 HTTPRoute 后，请求可能匹配其他路由或无法转发。",
                Kind::GrpcRoutes => "移除此 GRPCRoute 后，客户端调用可能匹配其他路由或无法转发。",
                Kind::ReferenceGrants => "删除授权可能中断正在使用跨命名空间引用的流量。请核对目标和剩余授权。",
                Kind::BackendTlsPolicies => "删除后，Gateway 到目标后端的 TLS 和证书校验将按剩余配置处理，现有请求可能中断。",
                Kind::ConfigMaps => "仍在引用此 ConfigMap 的工作负载可能受影响。",
                Kind::Leases => "删除 Lease 可能触发控制器重新选主或影响节点心跳状态。",
                Kind::MutatingWebhookConfigurations => "删除此准入配置后，匹配的 API 请求将不再经过其变更 Webhook。",
                Kind::ValidatingWebhookConfigurations => "删除此准入配置后，匹配的 API 请求将不再经过其校验 Webhook。",
                Kind::ValidatingAdmissionPolicies => "删除此准入策略后，所有引用它的策略绑定将不再执行该 CEL 校验规则。",
                Kind::ValidatingAdmissionPolicyBindings => "删除此策略绑定后，对应范围的资源请求将不再应用所绑定的准入策略。",
                Kind::VolumeAttachments => "删除此卷挂载记录会移除 CSI 挂载状态对象，请先确认卷已从节点安全卸载。",
                Kind::CsiDrivers => "删除此 CSI 驱动注册会影响依赖该驱动的新卷挂载与生命周期行为。",
                Kind::ControllerRevisions => "删除此控制器修订记录可能导致对应 StatefulSet 或 DaemonSet 失去该历史版本。",
                Kind::VerticalPodAutoscalers => "删除此 VPA 后，对应工作负载将不再接收垂直资源自动推荐或自动调整。",
                Kind::PodTemplates => "删除此 PodTemplate 不会影响已创建的 Pod，但依赖它的控制器模板引用将失效。",
                Kind::Jobs | Kind::CronJobs => "Kubernetes 可能级联清理其管理的 Pod 或 Job。",
                Kind::HorizontalPodAutoscalers => "删除后，此 HPA 将停止更新目标的副本数。",
                Kind::PodDisruptionBudgets => "删除后，此 PDB 将停止保护对应 Pod 的自愿中断。",
                Kind::PriorityClasses | Kind::RuntimeClasses => "删除后，引用此类的新 Pod 将无法通过准入校验。",
                _ => "Kubernetes 会按资源的默认策略处理从属对象。",
            }.into());
        }
        let name = if cluster_scoped_object(kind) { target.name.clone() } else { format!("{}/{}", scope.namespace, target.name) };
        (Some(data), format!("{resource} {name}\nUID {}", target.uid),
            format!("请求{} {resource}", if evict { "驱逐" } else { "删除" }))
    } else if let Action::Trigger { name } = &action {
        if !matches!(kind, Kind::CronJobs) || !live["metadata"]["deletionTimestamp"].is_null() {
            return Err("请选择尚未终止的 CronJob。".into());
        }
        path = Kind::Jobs.route(&scope)?;
        let job = cronjob_run(&live, name)?;
        let data = serde_json::to_vec(&job).map_err(|e| e.to_string())?;
        scope.raw_request(verb, &format!("{path}?dryRun=All&fieldValidation=Strict"), LIMIT, Some(&data), Some(config_fingerprint)).await?;
        notices.push("手动任务会立即创建，可与已有任务同时运行。".into());
        (Some(data), format!("CronJob {}/{}", scope.namespace, target.name), format!("创建 Job {}/{name}", scope.namespace))
    } else if rollback {
        let stable = rollout_rollback_target(&live)?;
        let target_revision = stable_rollout(&scope, &target.uid, stable, config_fingerprint, wire.as_ref()).await?;
        let template = &target_revision.template;
        let patch = serde_json::to_vec(&json!([
            {"op": "test", "path": "/metadata/uid", "value": target.uid},
            {"op": "test", "path": "/metadata/resourceVersion", "value": expected},
            {"op": "replace", "path": "/spec/template", "value": template},
        ])).map_err(|error| error.to_string())?;
        let checked = json(&patch_rollout(&scope, &target.name, &patch, false, true, config_fingerprint, wire.as_ref()).await?)?;
        if checked["metadata"]["uid"] != target.uid || checked["spec"]["template"] != *template {
            return Err("服务端预览改变了目标 Pod 模板，请核对准入规则。".into());
        }
        let before = operations::yaml(live["spec"]["template"].clone())?;
        let after = operations::yaml(checked["spec"]["template"].clone())?;
        notices.push(format!("稳定 ReplicaSet {} · 就绪 {}/{}", target_revision.name, target_revision.ready, target_revision.replicas));
        notices.push("恢复集群中的 Pod 模板。GitOps 后续同步可能重新应用 Git 中的版本。".into());
        rollout_revision = Some(stable.into());
        rollout_rollback = Some(target_revision);
        verb = "patch";
        (Some(patch), before, after)
    } else if rollout_action {
        let (section, changes, notice) = rollout_transition(&live, action)?;
        if section == "status" {
            path.push_str("/status");
        }
        let summary = |object: &Value| changes.iter().map(|(field, _)| {
            format!("{section}.{field} = {}", object[section][*field])
        }).collect::<Vec<_>>().join("\n");
        let patch_preview = if retry_version.is_some() {
            prechecked_retry
        } else if retry {
            preview_rollout_retry(&scope, &target, expected, config_fingerprint, wire.as_ref()).await?
        } else { None };
        let (data, checked) = if let Some(preview) = patch_preview {
            verb = "patch";
            preview
        } else {
            for (field, new) in &changes {
                if new.is_null() {
                    if let Some(fields) = next[section].as_object_mut() {
                        fields.remove(*field);
                    }
                } else {
                    next[section][*field] = new.clone();
                }
            }
            if let Some(meta) = next["metadata"].as_object_mut() {
                meta.remove("managedFields");
            }
            let data = serde_json::to_vec(&next).map_err(|e| e.to_string())?;
            let output = scope.raw_api(&format!("{path}?dryRun=All&fieldValidation=Strict"),
                LIMIT, Some(&data), Some(config_fingerprint)).await?;
            (data, json(&output)?)
        };
        if changes.iter().any(|(field, expected)| checked[section][*field] != *expected) {
            return Err("服务端预览未接受此发布状态变更。".into());
        }
        notices.push(notice.into());
        (Some(data), summary(&live), summary(&checked))
    } else if let Action::ArgoSync { prune } = action {
        let request_id = format!("{}-{}", std::process::id(), chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default());
        let mut request = crate::kube::integrations::ArgoRequest::from_application(&live, request_id, prune)?;
        let revision = request.revision_summary();
        let destination = &live["spec"]["destination"];
        notices.push(format!("目标：{} / {}", destination["server"].as_str().filter(|value| !value.is_empty())
            .unwrap_or_else(|| text(&destination["name"])), text(&destination["namespace"])));
        let after = if prune {
            request.verify_prune(&scope, &target, config_fingerprint, &version, false).await?;
            prune_preview = Some(request.prune_preview());
            if request.uses_prune_api() {
                notices.push("实时对象由已登录的 Argo CD API 核对。提交前会用同一入口再次核对。".into());
            }
            if request.has_cluster_prune_resources() {
                notices.push("清理范围包含集群级资源。请核对目标集群和资源名称。".into());
            }
            notices.push("仅清理清单中的资源。其他变更留待正常同步。Argo CD 仍会校验同步窗口，并遵循资源自身的 Prune 选项。".into());
            format!("同步修订\n{revision}\n\n待清理资源\n{}", request.prune_summary())
        } else {
            let diff = request.run(&scope, &target, config_fingerprint, false).await?;
            notices.push("由 Argo CD 校验同步窗口并执行。此次同步不启用 Prune，仍遵循应用自己的同步选项和 Hook。".into());
            format!("同步修订\n{revision}\n\n{}", if diff.trim().is_empty() { "当前未发现资源差异。" } else { diff.trim() })
        };
        (Some(serde_json::to_vec(&request).map_err(|e| e.to_string())?), "当前应用".into(), after)
    } else if argo_action {
        const REFRESH: &str = "argocd.argoproj.io/refresh";
        if !live["metadata"]["deletionTimestamp"].is_null() || !live["metadata"]["annotations"][REFRESH].is_null() {
            return Err("应用正在终止或已有刷新请求。".into());
        }
        let mode = if matches!(action, Action::ArgoHardRefresh) { "hard" } else { "normal" };
        next["metadata"]["annotations"][REFRESH] = json!(mode);
        if let Some(meta) = next["metadata"].as_object_mut() {
            meta.remove("managedFields");
        }
        let data = serde_json::to_vec(&next).map_err(|e| e.to_string())?;
        let checked = json(&scope.raw_api(&format!("{path}?dryRun=All&fieldValidation=Strict"),
            LIMIT, Some(&data), Some(config_fingerprint)).await?)?;
        if checked["metadata"]["annotations"][REFRESH] != mode
            || checked["status"]["operationState"] != live["status"]["operationState"] {
            return Err("服务端预览未接受此刷新请求。".into());
        }
        notices.push(if mode == "hard" { "重新比较 Git，并清除该应用的清单缓存。" } else { "重新比较 Git 与实时资源。" }.into());
        (Some(data), "等待下一次比较".into(), format!("{REFRESH} = {mode}"))
    } else if keda_action || matches!(action, Action::KarpenterProtect | Action::KarpenterUnprotect) {
        let (annotations, before, after) = if keda_action {
            notices.push("KEDA 控制器将异步处理变更。".into());
            keda_annotation_change(kind, &live, &action)?
        } else {
            notices.push("此设置影响 Karpenter 的自愿中断。节点到期、实例中断、自动修复及人工删除仍可能发生。".into());
            karpenter_protection_change(kind, &live, matches!(action, Action::KarpenterProtect))?
        };
        let patch = serde_json::to_vec(&json!({
            "metadata": {"uid":target.uid,"resourceVersion":version,"annotations":annotations}
        })).map_err(|e| e.to_string())?;
        let response = patch_annotations(&scope, kind, &target.name, &patch, config_fingerprint, true).await?;
        let checked = json(&response)?;
        for (key, value) in annotations.as_object().ok_or("无效的注解变更。")? {
            if &checked["metadata"]["annotations"][key] != value {
                return Err("服务端预检没有保留请求的注解。".into());
            }
        }
        verb = "patch";
        (Some(patch), before, after)
    } else if matches!(action, Action::ExternalSecretRefresh) {
        if !live["metadata"]["deletionTimestamp"].is_null() {
            return Err("此 ExternalSecret 正在删除。".into());
        }
        let nonce = chrono::Utc::now().timestamp_nanos_opt().ok_or("无法生成刷新标识。")?.to_string();
        let patch = serde_json::to_vec(&json!({"metadata":{"uid":target.uid,"resourceVersion":version,"annotations":{"force-sync":nonce}}})).map_err(|e| e.to_string())?;
        let checked = patch_annotations(&scope, kind, &target.name, &patch, config_fingerprint, true).await?;
        if json(&checked)?["metadata"]["annotations"]["force-sync"] != nonce {
            return Err("服务端预检没有保留刷新请求。".into());
        }
        verb = "patch";
        (Some(patch), "当前同步状态保持至控制器处理请求".into(), format!("force-sync={nonce}"))
    } else if flux_action {
        let stamp = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Nanos, true);
        let (section, field, change, notice) = flux_transition(kind, &live, action, &stamp)?;
        next[section][field] = change.clone();
        operations::clean_document(&mut next);
        let data = serde_json::to_vec(&next).map_err(|e| e.to_string())?;
        let checked = json(&scope.raw_api(&format!("{path}?dryRun=All&fieldValidation=Strict"),
            LIMIT, Some(&data), Some(config_fingerprint)).await?)?;
        let changed = &checked[section][field];
        let reset = operation == "reset-flux-retries";
        let accepted = if section == "metadata" {
            changed[FLUX_REQUEST] == stamp && (!reset || changed[FLUX_RESET] == stamp)
        } else {
            *changed == change
        };
        if !accepted {
            return Err("服务端预览未接受此 Flux 变更。".into());
        }
        if !live["spec"]["kubeConfig"].is_null() {
            notices.push("此 Flux 资源配置了远程集群。变更将影响该目标。".into());
        }
        if matches!(kind, Kind::FluxImageUpdateAutomations) && operation != "suspend-flux" {
            notices.push("镜像自动化运行后可能向配置的 Git 分支推送提交。".into());
        }
        notices.push(notice.into());
        let name = if section == "metadata" { FLUX_REQUEST } else { "spec.suspend" };
        let summary = |doc: &Value| {
            let value = &doc[section][field];
            let base = format!("{name} = {}", if section == "metadata" { &value[FLUX_REQUEST] } else { value });
            if reset { format!("{base}\n{FLUX_RESET} = {}", value[FLUX_RESET]) } else { base }
        };
        let (before, after) = (summary(&live), summary(&checked));
        (Some(data), before, after)
    } else {
        let mut previous = None;
        match action {
            Action::Edit { content } => {
                next = operations::parse_edit(&content, &live)?;
                if kind.is_scheduling_class() {
                    notices.push("类的配置用于新建 Pod。现有 Pod 保留创建时的调度配置。".into());
                }
                if matches!(kind, Kind::PersistentVolumeClaims)
                    && next["spec"]["resources"]["requests"]["storage"] != live["spec"]["resources"]["requests"]["storage"] {
                    notices.push("容量变更由存储驱动执行，提交后可查看事件和实际绑定容量。".into());
                }
                if next["spec"] != live["spec"] {
                    match kind {
                        Kind::NetworkPolicies => notices.push("规则变更会影响所选 Pod 的流量访问。请核对入站和出站范围。".into()),
                        Kind::GatewayClasses | Kind::Gateways | Kind::HttpRoutes | Kind::GrpcRoutes => {
                            notices.push("变更由 Gateway 控制器调和。提交后可在详情核对接受状态及后端引用。".into());
                        }
                        Kind::ReferenceGrants => notices.push("授权变更可能影响来源命名空间内同类型的其他资源。请核对来源和目标。".into()),
                        Kind::BackendTlsPolicies => notices.push("请核对后端端口、证书名称与信任来源。证书校验失败可能中断流量。".into()),
                        _ => {}
                    }
                }
            }
            Action::Scheduling { blocked } if matches!(kind, Kind::Nodes) => {
                if (live["spec"]["unschedulable"] == true) == blocked {
                    return Err("节点已经处于该调度状态。".into());
                }
                next["spec"]["unschedulable"] = json!(blocked);
            }
            Action::Suspend | Action::Resume if matches!(kind, Kind::CronJobs) => {
                let suspend = matches!(action, Action::Suspend);
                if !live["metadata"]["deletionTimestamp"].is_null() || (live["spec"]["suspend"] == true) == suspend {
                    return Err("CronJob 已处于该状态或正在终止，请刷新后重试。".into());
                }
                next["spec"]["suspend"] = json!(suspend);
                notices.push(if suspend { "暂停仅影响之后的调度，正在运行的任务会继续。" }
                    else { "恢复调度后，Kubernetes 可能补跑暂停期间错过的任务。" }.into());
            }
            Action::Restart if matches!(kind, Kind::StatefulSets | Kind::DaemonSets) => {
                if live["spec"]["updateStrategy"]["type"] == "OnDelete" {
                    return Err("OnDelete 策略不会自动替换 Pod。请先核对更新策略。".into());
                }
                let stamp = chrono::DateTime::<chrono::Utc>::from(SystemTime::now())
                    .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
                next["spec"]["template"]["metadata"]["annotations"]
                    ["kubectl.kubernetes.io/restartedAt"] = json!(stamp);
            }
            Action::Rollback { revision } if matches!(kind, Kind::StatefulSets | Kind::DaemonSets) => {
                let rev_route = Kind::ControllerRevisions.route(&scope)?;
                let rev_list = json(&scope.get_api(&format!("{rev_route}?limit=500"), 8 * 1024 * 1024).await?)?;
                let matched = rev_list["items"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .find(|item| {
                        item["revision"].as_i64() == Some(revision)
                            && item["metadata"]["ownerReferences"]
                                .as_array()
                                .into_iter()
                                .flatten()
                                .any(|owner| owner["uid"].as_str() == Some(target.uid.as_str()))
                    })
                    .ok_or_else(|| format!("未找到属于当前工作负载的修订版本 #{revision}。"))?;
                apply_controller_rollback(&mut next, matched)?;
                notices.push(format!(
                    "将把 spec.template 回滚至修订 #{revision}（{}）。",
                    matched["metadata"]["name"].as_str().unwrap_or_default()
                ));
            }
            Action::Scale { replicas }
                if matches!(
                    kind,
                    Kind::StatefulSets | Kind::ReplicaSets | Kind::ReplicationControllers
                ) =>
            {
                if replicas > i32::MAX as u32 || crate::kube::controller(&live).is_some() {
                    return Err("副本数无效，或该资源由上级控制器管理。".into());
                }
                if let Some(notice) =
                    operations::hpa_notice(&scope, &target.name, text(&live["kind"])).await?
                {
                    notices.push(notice);
                }
                path.push_str("/scale");
                next = json(&scope.get_api(&path, LIMIT).await?)?;
                if next["metadata"]["resourceVersion"] != expected {
                    return Err("副本数已变化，请刷新。".into());
                }
                previous = next["spec"]["replicas"].as_u64();
                if replicas == 0 {
                    notices.push("缩到 0 会停止运行此工作负载的 Pod。".into());
                }
                next["spec"]["replicas"] = json!(replicas);
            }
            _ => return Err("此资源不支持该操作。".into()),
        }
        if previous.is_none() && next["spec"]["replicas"] != live["spec"]["replicas"] {
            return Err("请使用扩缩容修改副本数。".into());
        }
        operations::clean_document(&mut next);
        let data = serde_json::to_vec(&next).map_err(|e| e.to_string())?;
        let query = if previous.is_some() {
            "dryRun=All"
        } else {
            "dryRun=All&fieldValidation=Strict"
        };
        let checked = json(
            &scope
                .raw_api(
                    &format!("{path}?{query}"),
                    LIMIT,
                    Some(&data),
                    Some(config_fingerprint),
                )
                .await?,
        )?;
        let (before, after) = if let Some(previous) = previous {
            (
                format!("副本数 {previous}"),
                format!("副本数 {}", checked["spec"]["replicas"]),
            )
        } else if matches!(operation, "suspend-cronjob" | "resume-cronjob") {
            let status = |doc: &Value| if doc["spec"]["suspend"] == true { "已暂停" } else { "调度中" };
            (status(&live).into(), status(&checked).into())
        } else {
            (operations::yaml(live)?, operations::yaml(checked)?)
        };
        (Some(data), before, after)
    };
    if before == after {
        return Err("没有可提交的变更。".into());
    }
    scope.verify_config(config_fingerprint)?;
    let id = plans.id.fetch_add(1, Ordering::Relaxed) + 1;
    let plan = Prepared {
        id,
        scope,
        config_fingerprint,
        kind,
        target,
        path,
        version,
        data,
        operation,
        verb,
        affected,
        rollout_retry,
        rollout_rollback,
        rollout_wire: wire.filter(|_| verb == "patch"),
        volume_reclaim,
        expires: Instant::now() + Duration::from_secs(180),
    };
    Ok((plan, Preview {
        id,
        before,
        after,
        notices,
        pdb_impacts,
        prune: prune_preview,
        rollout_fault,
        rollout_revision,
    }))
}
