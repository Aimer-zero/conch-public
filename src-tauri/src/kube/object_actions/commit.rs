use super::*;
use crate::kube::{
    aks, json,
    resources::Kind,
    text, PodRef, Scope,
};
use futures_util::{stream, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    sync::Mutex,
    time::Instant,
};
use tauri::State;

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn kube_object_prepare(
    window: tauri::WebviewWindow,
    scope: Scope,
    kind: Kind,
    target: PodRef,
    expected: String,
    action: Action,
    tracked: Option<TrackedRollout>,
    profiles: State<'_, aks::Profiles>,
    plans: State<'_, Plans>,
) -> Result<Preview, String> {
    let (plan, preview) = prepare(
        scope.bind(&profiles)?,
        kind,
        target,
        Some(&expected),
        action,
        &plans,
        Some(window.label()),
        tracked.as_ref(),
    )
    .await?;
    let mut latest = plans.latest.lock().map_err(|e| e.to_string())?;
    latest.retain(|_, plan| plan.expires > Instant::now());
    latest.insert(window.label().into(), plan);
    Ok(preview)
}
#[tauri::command]
pub async fn kube_object_commit(
    window: tauri::WebviewWindow,
    id: u64,
    prune_selection: Option<Vec<String>>,
    plans: State<'_, Plans>,
    profiles: State<'_, aks::Profiles>,
    store: State<'_, Mutex<crate::store::Store>>,
) -> Result<ActionResult, String> {
    let plan = {
        let mut lock = plans.latest.lock().map_err(|e| e.to_string())?;
        if !lock
            .get(window.label())
            .is_some_and(|plan| plan.id == id && plan.expires > Instant::now())
        {
            return Err("预览已过期，请重新预览。".into());
        }
        lock.remove(window.label()).unwrap()
    };
    commit(plan, &profiles, &store, prune_selection.as_deref()).await
}

#[tauri::command]
pub async fn kube_argo_batch_prepare(
    window: tauri::WebviewWindow,
    scope: Scope,
    targets: Vec<BatchTarget>,
    action: ArgoBatchAction,
    profiles: State<'_, aks::Profiles>,
    plans: State<'_, Plans>,
) -> Result<BatchPreview, String> {
    prepare_batch(window.label(), scope, targets, BatchOperation::Argo(action), &profiles, &plans).await
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PodBatchAction {
    Evict,
    Delete,
}

#[tauri::command]
pub async fn kube_pod_batch_prepare(
    window: tauri::WebviewWindow,
    scope: Scope,
    targets: Vec<BatchTarget>,
    action: PodBatchAction,
    profiles: State<'_, aks::Profiles>,
    plans: State<'_, Plans>,
) -> Result<BatchPreview, String> {
    prepare_batch(window.label(), scope, targets, BatchOperation::Pod(action), &profiles, &plans).await
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FluxBatchAction {
    Reconcile,
    Suspend,
    Resume,
}

#[tauri::command]
pub async fn kube_flux_batch_prepare(
    window: tauri::WebviewWindow,
    scope: Scope,
    targets: Vec<BatchTarget>,
    action: FluxBatchAction,
    profiles: State<'_, aks::Profiles>,
    plans: State<'_, Plans>,
) -> Result<BatchPreview, String> {
    prepare_batch(window.label(), scope, targets, BatchOperation::Flux(action), &profiles, &plans).await
}

#[tauri::command]
pub async fn kube_flux_batch_commit(
    window: tauri::WebviewWindow,
    id: u64,
    plans: State<'_, Plans>,
    profiles: State<'_, aks::Profiles>,
    store: State<'_, Mutex<crate::store::Store>>,
) -> Result<Vec<BatchEntry<ActionResult>>, String> {
    commit_batch(window.label(), id, &plans.flux_batch, &profiles, &store).await
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum KedaBatchAction {
    Pause,
    Resume,
}

#[tauri::command]
pub async fn kube_keda_batch_prepare(
    window: tauri::WebviewWindow,
    scope: Scope,
    targets: Vec<BatchTarget>,
    action: KedaBatchAction,
    profiles: State<'_, aks::Profiles>,
    plans: State<'_, Plans>,
) -> Result<BatchPreview, String> {
    prepare_batch(window.label(), scope, targets, BatchOperation::Keda(action), &profiles, &plans).await
}

#[tauri::command]
pub async fn kube_keda_batch_commit(
    window: tauri::WebviewWindow,
    id: u64,
    plans: State<'_, Plans>,
    profiles: State<'_, aks::Profiles>,
    store: State<'_, Mutex<crate::store::Store>>,
) -> Result<Vec<BatchEntry<ActionResult>>, String> {
    commit_batch(window.label(), id, &plans.keda_batch, &profiles, &store).await
}

#[derive(Clone, Copy)]
enum BatchOperation {
    Argo(ArgoBatchAction),
    Pod(PodBatchAction),
    Keda(KedaBatchAction),
    Flux(FluxBatchAction),
}

async fn prepare_batch(
    window: &str, scope: Scope, targets: Vec<BatchTarget>, operation: BatchOperation,
    profiles: &aks::Profiles, plans: &Plans,
) -> Result<BatchPreview, String> {
    let (slot, label) = match operation {
        BatchOperation::Argo(_) => (&plans.argo_batch, "Application"),
        BatchOperation::Pod(_) => (&plans.pod_batch, "Pod"),
        BatchOperation::Flux(_) => (&plans.flux_batch, "Flux 对象"),
        BatchOperation::Keda(_) => (&plans.keda_batch, "KEDA 对象"),
    };
    if targets.is_empty() || targets.len() > 20 {
        return Err(format!("每批可操作 1 到 20 个 {label}。"));
    }
    let mut keys = std::collections::HashSet::new();
    let mut resolved = Vec::with_capacity(targets.len());
    for item in targets {
        let kind = match operation {
            BatchOperation::Argo(_) => Kind::ArgoApplications,
            BatchOperation::Pod(_) => Kind::Pods,
            BatchOperation::Flux(_) => item.kind.filter(|kind| is_flux(*kind)).ok_or("请选择支持的 Flux 对象。")?,
            BatchOperation::Keda(_) => item.kind.filter(|kind| matches!(kind, Kind::KedaScaledObjects | Kind::KedaScaledJobs)).ok_or("请选择支持的 KEDA 对象。")?,
        };
        if !crate::kube::label(&item.namespace)
            || (!scope.namespace.is_empty() && scope.namespace != item.namespace)
            || !keys.insert((kind, item.namespace.clone(), item.name.clone())) {
            return Err(format!("请选择同一查询范围内不同的 {label}。"));
        }
        resolved.push((kind, item));
    }
    let scope = scope.bind(profiles)?;
    let fingerprint = scope.preview_config().await?;
    let id = plans.id.fetch_add(1, Ordering::Relaxed) + 1;
    let checks = stream::iter(resolved.into_iter().map(|(kind, item)| {
        let mut scope = scope.clone();
        scope.namespace = item.namespace.clone();
        async move {
            let (action, version) = match operation {
                BatchOperation::Argo(ArgoBatchAction::Sync) => (Action::ArgoSync { prune: item.prune }, Some(item.version.as_str())),
                BatchOperation::Argo(ArgoBatchAction::Refresh) => (Action::ArgoRefresh, Some(item.version.as_str())),
                BatchOperation::Argo(ArgoBatchAction::HardRefresh) => (Action::ArgoHardRefresh, Some(item.version.as_str())),
                BatchOperation::Flux(action) => (match action {
                    FluxBatchAction::Reconcile => Action::FluxReconcile,
                    FluxBatchAction::Suspend => Action::FluxSuspend,
                    FluxBatchAction::Resume => Action::FluxResume,
                }, Some(item.version.as_str())),
                BatchOperation::Keda(action) => (match action {
                    KedaBatchAction::Pause => Action::KedaPause,
                    KedaBatchAction::Resume => Action::KedaResume,
                }, Some(item.version.as_str())),
                BatchOperation::Pod(PodBatchAction::Evict) => (Action::Evict, None),
                BatchOperation::Pod(PodBatchAction::Delete) => (Action::Delete { propagation: None }, None),
            };
            let target = PodRef { name: item.name.clone(), uid: item.uid.clone() };
            let result = prepare(scope, kind, target, version, action, plans, None, None).await;
            (item, result)
        }
    })).buffered(4).collect::<Vec<_>>().await;
    scope.verify_source(profiles)?;
    scope.verify_config(fingerprint)?;
    if checks.iter().any(|(_, result)| result.as_ref().is_ok_and(|(plan, _)| plan.config_fingerprint != fingerprint)) {
        return Err("预览期间集群配置已变更，请重新选择。".into());
    }
    let mut items = Vec::new();
    let entries = checks.into_iter().map(|(item, result)| match result {
        Ok((plan, preview)) => {
            let entry = item.entry(Ok(preview));
            items.push((item, plan));
            entry
        }
        Err(error) => item.entry(Err(error)),
    }).collect();
    let mut slot = slot.lock().map_err(|e| e.to_string())?;
    slot.retain(|_, batch| batch.expires > Instant::now());
    if slot.get(window).is_some_and(|batch| batch.id > id) {
        return Err("已有更新的批量预览，请重新选择。".into());
    }
    let ready = !items.is_empty();
    if ready {
        slot.insert(window.into(), Batch { id, items, expires: Instant::now() + Duration::from_secs(180) });
    } else {
        slot.remove(window);
    }
    Ok(BatchPreview { id: ready.then_some(id), items: entries })
}

#[tauri::command]
pub async fn kube_argo_batch_commit(
    window: tauri::WebviewWindow,
    id: u64,
    plans: State<'_, Plans>,
    profiles: State<'_, aks::Profiles>,
    store: State<'_, Mutex<crate::store::Store>>,
) -> Result<Vec<BatchEntry<ActionResult>>, String> {
    commit_batch(window.label(), id, &plans.argo_batch, &profiles, &store).await
}

#[tauri::command]
pub async fn kube_pod_batch_commit(
    window: tauri::WebviewWindow,
    id: u64,
    plans: State<'_, Plans>,
    profiles: State<'_, aks::Profiles>,
    store: State<'_, Mutex<crate::store::Store>>,
) -> Result<Vec<BatchEntry<ActionResult>>, String> {
    commit_batch(window.label(), id, &plans.pod_batch, &profiles, &store).await
}

async fn commit_batch(
    window: &str, id: u64, plans: &BatchPlans, profiles: &aks::Profiles, store: &Mutex<crate::store::Store>,
) -> Result<Vec<BatchEntry<ActionResult>>, String> {
    let batch = {
        let mut slot = plans.lock().map_err(|e| e.to_string())?;
        if !slot.get(window).is_some_and(|batch| batch.id == id && batch.expires > Instant::now()) {
            return Err("批量预览已过期，请重新预览。".into());
        }
        slot.remove(window).unwrap()
    };
    // Submit writes in order so disruption budgets and shared ownership are checked after each write.
    let mut results = Vec::with_capacity(batch.items.len());
    for (item, mut plan) in batch.items {
        plan.expires = batch.expires;
        results.push(item.entry(commit(plan, profiles, store, None).await));
    }
    Ok(results)
}

pub(super) async fn commit(plan: Prepared, profiles: &aks::Profiles, store: &Mutex<crate::store::Store>, prune_selection: Option<&[String]>) -> Result<ActionResult, String> {
    if plan.expires <= Instant::now() {
        return Err("预览已过期，请重新预览。".into());
    }
    if prune_selection.is_some() && plan.operation != "prune-argo-app" {
        return Err("此预览不支持选择清理范围。".into());
    }
    plan.scope.verify_source(profiles)?;
    plan.scope.verify_config(plan.config_fingerprint)?;
    let target = &plan.target;
    // Rollout patches check the previewed UID and version atomically on the server.
    if plan.verb != "patch" {
        let current = if is_flux(plan.kind) {
            read_current(&plan.scope, plan.kind, &plan.path, &target.name, Some(&target.uid)).await?
        } else {
            current(&plan.scope, plan.kind, &target.name, Some(&target.uid)).await?
        };
        if current["metadata"]["resourceVersion"] != plan.version {
            return Err("资源已变化，请重新预览。".into());
        }
        if let Some(expected) = &plan.volume_reclaim {
            let actual = pvc_volume_reclaim(&plan.scope, &current, plan.config_fingerprint).await;
            if actual.as_ref() != Some(expected) {
                return Err("绑定卷或回收策略已变化，或暂时无法核实。请重新预览。".into());
            }
        }
    }
    if let Some(stable) = &plan.rollout_rollback {
        let current = stable_rollout(&plan.scope, &target.uid, &stable.hash, plan.config_fingerprint, plan.rollout_wire.as_ref()).await?;
        if current.uid != stable.uid || current.name != stable.name || current.template != stable.template {
            return Err("稳定 ReplicaSet 已变化，请重新预览。".into());
        }
    }
    if plan.data.is_none()
        && pod_ids(&drain_pods(&plan.scope, &plan.target.name).await?) != plan.affected
    {
        return Err("节点上的 Pod 已变化，请重新预览驱逐范围。".into());
    }
    plan.scope.verify_source(profiles)?;
    plan.scope.verify_config(plan.config_fingerprint)?;
    let result = if matches!(plan.operation, "sync-argo-app" | "prune-argo-app") {
        let data = plan.data.ok_or("同步预览已失效。")?;
        let mut request: crate::kube::integrations::ArgoRequest = serde_json::from_slice(&data).map_err(|e| e.to_string())?;
        if plan.operation == "prune-argo-app" {
            if let Some(selection) = prune_selection { request.select_prune(selection)?; }
            request.verify_prune(&plan.scope, &plan.target, plan.config_fingerprint, &plan.version, true).await?;
            let app = self::current(&plan.scope, plan.kind, &plan.target.name, Some(&plan.target.uid)).await?;
            if app["metadata"]["resourceVersion"] != plan.version {
                return Err("资源已变化，请重新预览。".into());
            }
        }
        request.run(&plan.scope, &plan.target, plan.config_fingerprint, true).await.map(|_| ActionResult {
            message: "Argo CD 已接受同步请求。".into(),
            job: None,
            reconcile_request: None,
            argo_request: Some(request.id().into()),
            rollout_retry: None,
            rollout_rollback: None,
        })
    } else if let Some(data) = plan.data {
        let path = if plan.verb == "replace" {
            if plan.path.ends_with("/scale") {
                plan.path.clone()
            } else {
                format!("{}?fieldValidation=Strict", plan.path)
            }
        } else if plan.operation == "trigger-cronjob" {
            format!("{}?fieldValidation=Strict", plan.path)
        } else {
            plan.path.clone()
        };
        let applied = if matches!(plan.operation, "refresh-external-secret" | "pause-keda" | "pause-keda-at" | "resume-keda" | "protect-karpenter-node" | "unprotect-karpenter-node") {
            patch_annotations(&plan.scope, plan.kind, &target.name, &data, plan.config_fingerprint, false).await
        } else if plan.verb == "patch" {
            patch_rollout(&plan.scope, &target.name, &data, plan.rollout_rollback.is_none(), false, plan.config_fingerprint, plan.rollout_wire.as_ref()).await
                .map_err(|error| format!("发布变更提交未获确认，请核对当前发布状态并重新预览。\n{error}"))
        } else {
            plan.scope.raw_request(
                plan.verb,
                &path,
                LIMIT,
                Some(&data),
                Some(plan.config_fingerprint),
            ).await
        };
        applied
            .and_then(|output| {
                let job = if plan.operation == "trigger-cronjob" {
                    json(&output).ok().and_then(|job| {
                        let reference = PodRef { name: text(&job["metadata"]["name"]).into(), uid: text(&job["metadata"]["uid"]).into() };
                        reference.validate().ok().map(|_| reference)
                    })
                } else { None };
                let message = match plan.operation {
                    "evict" => "API 已接受终止请求。请刷新核对原 Pod；控制器可能创建替代副本。".into(),
                    "delete" if matches!(plan.kind, Kind::Pods) => "API 已接受终止请求。请刷新核对原 Pod；控制器可能创建替代副本。".into(),
                    "delete" => "API 已接受删除请求。刷新后可核对资源状态。".into(),
                    "trigger-cronjob" => job.as_ref().map(|job| format!("Job {} 已创建。", job.name))
                        .unwrap_or_else(|| "API 已接受创建请求。请在 Jobs 查看执行结果。".into()),
                    "refresh-external-secret" => "已提交同步请求，可刷新查看控制器处理结果。".into(),
                    "reconcile-flux" => "已提交调和请求。".into(),
                    "reset-flux-retries" => "已提交重置并重试请求。".into(),
                    "suspend-flux" if plan.kind.is_flux_notification_config() => "API 已保存暂停通知设置。".into(),
                    "resume-flux" if plan.kind.is_flux_notification_config() => "API 已保存恢复通知设置。".into(),
                    "refresh-argo-app" | "hard-refresh-argo-app" => "已提交 Argo CD 刷新请求。".into(),
                    "retry-rollout" => "API 已接受重试请求。".into(),
                    "rollback-rollout" => "API 已接受稳定版本回退。".into(),
                    _ => "已提交变更。".into(),
                };
                let reconcile_request = matches!(plan.operation, "reconcile-flux" | "reset-flux-retries").then(|| {
                    json(&output).ok().map(|value| flux_status(&value).requested_at)
                }).flatten().filter(|value| !value.is_empty());
                let rollout_retry = plan.rollout_retry.map(|mut expected| {
                    // A cursor from before the write can replay the failure just cleared by the retry.
                    expected.resource_version = json(&output).ok()
                        .filter(|value| value["metadata"]["uid"] == plan.target.uid)
                        .and_then(|value| rollout_status(&value).resource_version);
                    expected
                });
                let rollout_rollback = plan.rollout_rollback.map(|stable| {
                    let value = json(&output)?;
                    if value["metadata"]["uid"] != target.uid || value["spec"]["template"] != stable.template {
                        return Err("回退已提交，但返回的 Pod 模板与预览不一致，请立即核对当前状态。".into());
                    }
                    let mut expected = rollout_status(&value);
                    expected.current = stable.hash;
                    Ok::<_, String>(expected)
                }).transpose()?;
                Ok(ActionResult { message, job, reconcile_request, argo_request: None, rollout_retry, rollout_rollback })
            })
    } else {
        drain(&plan.scope, &plan.target.name, false, plan.config_fingerprint).await
            .map(|message| ActionResult { message, job: None, reconcile_request: None, argo_request: None, rollout_retry: None, rollout_rollback: None })
    };
    crate::ops_activity::record(
        store,
        "Kubernetes",
        plan.operation,
        &format!("{}/{}", plan.scope.context, plan.path),
        result.is_ok(),
    );
    result
}

#[derive(Serialize)]
pub struct ActionResult {
    message: String,
    job: Option<PodRef>,
    #[serde(rename = "reconcileRequest", skip_serializing_if = "Option::is_none")]
    pub(super) reconcile_request: Option<String>,
    #[serde(rename = "argoRequest", skip_serializing_if = "Option::is_none")]
    argo_request: Option<String>,
    #[serde(rename = "rolloutRetry", skip_serializing_if = "Option::is_none")]
    rollout_retry: Option<RolloutStatus>,
    #[serde(rename = "rolloutRollback", skip_serializing_if = "Option::is_none")]
    rollout_rollback: Option<RolloutStatus>,
}

#[derive(Serialize, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ControllerRevisionInfo {
    pub(super) revision: i64,
    pub(super) name: String,
    pub(super) created: String,
    pub(super) images: Vec<(String, String)>,
}

pub(super) fn extract_controller_revisions(list_val: &Value, owner_uid: &str) -> Vec<ControllerRevisionInfo> {
    let mut rows: Vec<ControllerRevisionInfo> = list_val["items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|item| {
            item["metadata"]["ownerReferences"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|owner| owner["uid"].as_str() == Some(owner_uid))
        })
        .filter_map(|item| {
            let revision = item["revision"].as_i64()?;
            let name = item["metadata"]["name"].as_str().unwrap_or_default().to_owned();
            let created = item["metadata"]["creationTimestamp"].as_str().unwrap_or_default().to_owned();
            let images = item["data"]["spec"]["template"]["spec"]["containers"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|c| {
                    let cname = c["name"].as_str()?;
                    let image = c["image"].as_str().unwrap_or_default();
                    Some((cname.to_owned(), image.to_owned()))
                })
                .collect();
            Some(ControllerRevisionInfo { revision, name, created, images })
        })
        .collect();
    rows.sort_by_key(|revision| std::cmp::Reverse(revision.revision));
    rows
}

pub(super) fn apply_controller_rollback(live: &mut Value, rev_obj: &Value) -> Result<(), String> {
    let template = rev_obj["data"]["spec"]["template"].clone();
    if !template.is_object() {
        return Err("所选 ControllerRevision 不包含有效的 spec.template 快照，无法回滚。".into());
    }
    live["spec"]["template"] = template;
    Ok(())
}

#[tauri::command]
pub async fn kube_controller_revisions(
    scope: Scope,
    kind: Kind,
    target: PodRef,
    profiles: State<'_, aks::Profiles>,
) -> Result<Vec<ControllerRevisionInfo>, String> {
    if !matches!(kind, Kind::StatefulSets | Kind::DaemonSets) {
        return Err("仅支持 StatefulSet 和 DaemonSet 查询历史修订。".into());
    }
    target.validate()?;
    let scope = scope.bind(&profiles)?;
    let rev_route = Kind::ControllerRevisions.route(&scope)?;
    let list_val = json(&scope.get_api(&format!("{rev_route}?limit=500"), 8 * 1024 * 1024).await?)?;
    Ok(extract_controller_revisions(&list_val, &target.uid))
}
