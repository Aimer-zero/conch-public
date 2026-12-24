mod commit;
mod flux_path;
mod pdb;
mod prepare;
mod transitions;

pub use commit::*;
pub use flux_path::*;
pub use pdb::PdbImpact;
pub use transitions::TrackedRollout;
use prepare::*;
use transitions::*;

use super::{
    aks, context_name, json, list, operations,
    resources::{self, Kind, Row},
    rollout_wire::RolloutWire,
    run_cli, run_cli_input, text, PodRef, Scope, PAGE,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{
        atomic::{AtomicU64, Ordering},
        Mutex,
    },
    time::{Duration, Instant},
};
use tauri::State;
use tokio::sync::oneshot;

pub(super) const LIMIT: usize = 8 * 1024 * 1024;
pub(super) const FLUX_REQUEST: &str = "reconcile.fluxcd.io/requestedAt";
pub(super) const FLUX_RESET: &str = "reconcile.fluxcd.io/resetAt";

pub(super) fn is_flux(kind: Kind) -> bool {
    kind.is_flux_notification_config() || kind.is_reconcilable_flux_source() || matches!(kind, Kind::FluxKustomizations | Kind::FluxHelmReleases | Kind::FluxImageRepositories
        | Kind::FluxImageUpdateAutomations | Kind::FluxReceivers)
}

pub(super) async fn object_path(scope: &Scope, kind: Kind, name: &str) -> Result<String, String> {
    match kind {
        _ if cluster_scoped_object(kind) => (),
        Kind::Pods
        | Kind::Deployments
        | Kind::PersistentVolumeClaims
        | Kind::Services
        | Kind::EndpointSlices
        | Kind::Endpoints
        | Kind::Ingresses
        | Kind::NetworkPolicies
        | Kind::Gateways
        | Kind::HttpRoutes
        | Kind::GrpcRoutes
        | Kind::TcpRoutes
        | Kind::UdpRoutes
        | Kind::TlsRoutes
        | Kind::ListenerSets
        | Kind::BackendTlsPolicies
        | Kind::ReferenceGrants
        | Kind::ConfigMaps
        | Kind::Secrets
        | Kind::PodTemplates
        | Kind::ResourceQuotas
        | Kind::LimitRanges
        | Kind::Leases
        | Kind::ControllerRevisions
        | Kind::VerticalPodAutoscalers
        | Kind::StatefulSets
        | Kind::DaemonSets
        | Kind::ReplicaSets
        | Kind::ReplicationControllers
        | Kind::Jobs
        | Kind::CronJobs
        | Kind::ArgoRollouts
        | Kind::ArgoApplications
        | Kind::ExternalSecrets
        | Kind::KedaScaledObjects
        | Kind::KedaScaledJobs
        | Kind::KedaTriggerAuthentications
        | Kind::HorizontalPodAutoscalers
        | Kind::PodDisruptionBudgets
        | Kind::ServiceAccounts
        | Kind::Roles
        | Kind::RoleBindings
        | Kind::ResourceClaims
        | Kind::ResourceClaimTemplates
            if !scope.namespace.is_empty() => {}
        _ if is_flux(kind) && !scope.namespace.is_empty() => (),
        _ => return Err("请选择受支持的资源和它的实际命名空间。".into()),
    }
    named_resource_path(scope, kind, name).await
}

pub(super) fn cluster_scoped_object(kind: Kind) -> bool {
    matches!(
        kind,
        Kind::Nodes
            | Kind::Namespaces
            | Kind::PersistentVolumes
            | Kind::StorageClasses
            | Kind::GatewayClasses
            | Kind::IngressClasses
            | Kind::ClusterRoles
            | Kind::ClusterRoleBindings
            | Kind::KedaClusterTriggerAuthentications
            | Kind::KarpenterNodePools
            | Kind::KarpenterNodeClasses
            | Kind::KarpenterNodeClaims
            | Kind::DeviceClasses
            | Kind::ResourceSlices
            | Kind::MutatingWebhookConfigurations
            | Kind::ValidatingWebhookConfigurations
            | Kind::ValidatingAdmissionPolicies
            | Kind::ValidatingAdmissionPolicyBindings
            | Kind::MutatingAdmissionPolicies
            | Kind::MutatingAdmissionPolicyBindings
            | Kind::VolumeAttachments
            | Kind::CsiDrivers
            | Kind::CsiNodes
    ) || kind.is_scheduling_class()
}

pub(super) async fn named_resource_path(scope: &Scope, kind: Kind, name: &str) -> Result<String, String> {
    PodRef {
        name: name.into(),
        uid: "validation".into(),
    }
    .validate()?;
    if matches!(kind, Kind::KarpenterNodeClasses) {
        return resources::resolve_karpenter_node_class_path(scope, name).await;
    }
    Ok(format!("{}/{}", kind.resolved_route(scope).await?, name))
}

pub(super) async fn current(
    scope: &Scope,
    kind: Kind,
    name: &str,
    uid: Option<&str>,
) -> Result<Value, String> {
    let path = object_path(scope, kind, name).await?;
    read_current(scope, kind, &path, name, uid).await
}

pub(super) async fn read_current(scope: &Scope, kind: Kind, path: &str, name: &str, uid: Option<&str>) -> Result<Value, String> {
    let namespace = if cluster_scoped_object(kind) {
        ""
    } else {
        &scope.namespace
    };
    read_object(scope, path, name, uid, namespace).await
}

pub(super) async fn read_object(
    scope: &Scope,
    path: &str,
    name: &str,
    uid: Option<&str>,
    namespace: &str,
) -> Result<Value, String> {
    let value = json(&scope.get_api(path, LIMIT).await?)?;
    checked_identity(value, name, uid, namespace)
}

pub(super) fn checked_identity(value: Value, name: &str, uid: Option<&str>, namespace: &str) -> Result<Value, String> {
    let meta = &value["metadata"];
    if meta["name"] != name
        || uid.is_some_and(|uid| meta["uid"] != uid)
        || text(&meta["namespace"]) != namespace
    {
        return Err("资源已被替换，请刷新后重试。".into());
    }
    Ok(value)
}



#[tauri::command]
pub async fn kube_find_resource(
    scope: Scope,
    kind: Kind,
    name: String,
    uid: Option<String>,
    profiles: State<'_, aks::Profiles>,
) -> Result<Row, String> {
    let scope = scope.bind(&profiles)?;
    let namespace = match kind {
        Kind::GatewayClasses
        | Kind::IngressClasses
        | Kind::MutatingWebhookConfigurations
        | Kind::ValidatingWebhookConfigurations
        | Kind::ValidatingAdmissionPolicies
        | Kind::ValidatingAdmissionPolicyBindings
        | Kind::MutatingAdmissionPolicies
        | Kind::MutatingAdmissionPolicyBindings
        | Kind::PersistentVolumes
        | Kind::StorageClasses
        | Kind::VolumeAttachments
        | Kind::CsiDrivers
        | Kind::CsiNodes
        | Kind::ArgoClusterAnalysisTemplates
        | Kind::KedaClusterTriggerAuthentications
        | Kind::DeviceClasses
        | Kind::ResourceSlices => "",
        Kind::ArgoApplications
        | Kind::ArgoApplicationSets
        | Kind::ArgoProjects
        | Kind::NetworkPolicies
        | Kind::Gateways
        | Kind::HttpRoutes
        | Kind::GrpcRoutes
        | Kind::TcpRoutes
        | Kind::UdpRoutes
        | Kind::TlsRoutes
        | Kind::ListenerSets
        | Kind::BackendTlsPolicies
        | Kind::ReferenceGrants
        | Kind::ArgoRollouts
        | Kind::ArgoAnalysisRuns
        | Kind::ArgoAnalysisTemplates
        | Kind::ArgoExperiments
        | Kind::KedaTriggerAuthentications
        | Kind::ResourceClaims | Kind::ResourceClaimTemplates
        | Kind::PersistentVolumeClaims | Kind::EndpointSlices | Kind::Endpoints | Kind::Leases if !scope.namespace.is_empty() =>
        {
            &scope.namespace
        }
        _ if kind.flux_group().is_some() && !scope.namespace.is_empty() => &scope.namespace,
        _ => return resources::row(kind, &current(&scope, kind, &name, uid.as_deref()).await?),
    };
    let path = named_resource_path(&scope, kind, &name).await?;
    let value = read_object(&scope, &path, &name, uid.as_deref(), namespace).await?;
    resources::row(kind, &value)
}


#[derive(Serialize)]
pub struct Document {
    version: String,
    content: String,
    blocked: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    flux: Option<FluxStatus>,
    #[serde(skip_serializing_if = "Option::is_none")]
    argo: Option<ArgoStatus>,
    #[serde(skip_serializing_if = "Option::is_none")]
    rollout: Option<RolloutStatus>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RolloutStatus {
    pub(super) generation: Option<u64>,
    pub(super) observed_generation: Option<u64>,
    pub(super) current: String,
    pub(super) stable: String,
    pub(super) phase: String,
    pub(super) aborted: bool,
    pub(super) paused: bool,
    pub(super) canary: bool,
    pub(super) message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) ready_replicas: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) updated_replicas: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) step_analysis_run: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) resource_version: Option<String>,
}

pub(super) fn rollout_status(value: &Value) -> RolloutStatus {
    let status = &value["status"];
    let observed = &status["observedGeneration"];
    RolloutStatus {
        generation: value["metadata"]["generation"].as_u64(),
        observed_generation: observed.as_u64().or_else(|| observed.as_str()?.parse().ok()),
        current: text(&status["currentPodHash"]).into(),
        stable: text(&status["stableRS"]).into(),
        phase: text(&status["phase"]).into(),
        aborted: status["abort"] == true,
        paused: value["spec"]["paused"] == true,
        canary: value["spec"]["strategy"]["canary"].is_object(),
        message: text(&status["message"]).chars().take(2000).collect(),
        ready_replicas: status["readyReplicas"].as_u64(),
        updated_replicas: status["updatedReplicas"].as_u64(),
        step_analysis_run: status["canary"]["currentStepAnalysisRunStatus"]["name"].as_str()
            .filter(|name| name.len() <= 253 && name.split('.').all(super::dns_fragment)).map(str::to_owned),
        resource_version: value["metadata"]["resourceVersion"]
            .as_str()
            .filter(|value| super::watch::valid_version(value))
            .map(str::to_owned),
    }
}

#[derive(Serialize)]
pub(super) struct ArgoStatus {
    pub(super) request: String,
    pub(super) queued: String,
    pub(super) phase: String,
    pub(super) message: String,
}

pub(super) fn argo_status(value: &Value) -> ArgoStatus {
    let state = &value["status"]["operationState"];
    let request_id = |operation: &Value| operation["info"].as_array().into_iter().flatten()
        .find(|item| item["name"] == "conch-request").map(|item| text(&item["value"]).to_owned()).unwrap_or_default();
    ArgoStatus {
        request: request_id(&state["operation"]),
        queued: request_id(&value["operation"]),
        phase: text(&state["phase"]).into(),
        message: text(&state["message"]).chars().take(2000).collect(),
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct FluxStatus {
    pub(super) requested_at: String,
    pub(super) handled_at: String,
    pub(super) handled_reset_at: String,
    pub(super) ready: String,
    pub(super) reason: String,
    pub(super) message: String,
    pub(super) reconciling: bool,
    pub(super) suspended: bool,
}

pub(super) fn flux_status(value: &Value) -> FluxStatus {
    let conditions = &value["status"]["conditions"];
    let ready = conditions.as_array().into_iter().flatten().find(|item| item["type"] == "Ready");
    let reconciling = conditions.as_array().into_iter().flatten()
        .any(|item| item["type"] == "Reconciling" && item["status"] == "True");
    let field = |key| ready.map_or("", |item| text(&item[key]));
    FluxStatus {
        requested_at: text(&value["metadata"]["annotations"][FLUX_REQUEST]).into(),
        handled_at: text(&value["status"]["lastHandledReconcileAt"]).into(),
        handled_reset_at: text(&value["status"]["lastHandledResetAt"]).into(),
        ready: field("status").into(),
        reason: field("reason").chars().take(160).collect(),
        message: field("message").chars().take(2000).collect(),
        reconciling,
        suspended: value["spec"]["suspend"] == true,
    }
}

#[tauri::command]
pub async fn kube_object_document(
    scope: Scope,
    kind: Kind,
    target: PodRef,
    metadata_only: Option<bool>,
    profiles: State<'_, aks::Profiles>,
) -> Result<Document, String> {
    target.validate()?;
    let value = current(
        &scope.bind(&profiles)?,
        kind,
        &target.name,
        Some(&target.uid),
    )
    .await?;
    let flux = is_flux(kind).then(|| {
        let mut status = flux_status(&value);
        status.message = super::integrations::flux_condition_message(kind, &status.message, 2000);
        status
    });
    let argo = matches!(kind, Kind::ArgoApplications).then(|| argo_status(&value));
    let rollout = matches!(kind, Kind::ArgoRollouts).then(|| rollout_status(&value));
    Ok(Document {
        version: text(&value["metadata"]["resourceVersion"]).into(),
        blocked: value["spec"]["unschedulable"] == true,
        content: if metadata_only == Some(true) || flux.is_some() || argo.is_some() { String::new() } else { operations::yaml(value)? },
        flux,
        argo,
        rollout,
    })
}

#[tauri::command]
pub async fn kube_rollout_review(
    scope: Scope,
    target: PodRef,
    cluster_uid: String,
    profiles: State<'_, aks::Profiles>,
) -> Result<RolloutStatus, String> {
    target.validate()?;
    PodRef { name: target.name.clone(), uid: cluster_uid.clone() }.validate()?;
    if scope.connection_id.is_none() {
        return Err("请先刷新本机集群连接。".into());
    }
    let scope = scope.bind(&profiles)?;
    let path = object_path(&scope, Kind::ArgoRollouts, &target.name).await?;
    let fingerprint = scope.tool_config().await?;
    if scope.cluster_uid(fingerprint).await? != cluster_uid {
        return Err("所选连接与链接中的集群不一致。".into());
    }
    let value = json(&scope.raw_api(&path, LIMIT, None, fingerprint).await?)?;
    let value = checked_identity(value, &target.name, Some(&target.uid), &scope.namespace)?;
    if value["kind"] != "Rollout" || value["apiVersion"] != "argoproj.io/v1alpha1" {
        return Err("集群未返回 Rollout 状态。".into());
    }
    if scope.cluster_uid(fingerprint).await? != cluster_uid {
        return Err("读取期间集群连接已变化。".into());
    }
    scope.verify_source(&profiles)?;
    scope.verify_tool_config(fingerprint)?;
    Ok(rollout_status(&value))
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Action {
    Edit { content: String },
    Scheduling { blocked: bool },
    Restart,
    Scale { replicas: u32 },
    Rollback { revision: i64 },
    Drain,
    Evict,
    Delete { propagation: Option<DeletionPropagation> },
    Trigger { name: String },
    Suspend,
    Resume,
    ExternalSecretRefresh,
    KedaPause,
    KedaPauseAt { replicas: u32 },
    KedaResume,
    KarpenterProtect,
    KarpenterUnprotect,
    FluxReconcile,
    FluxResetRetries,
    FluxSuspend,
    FluxResume,
    ArgoSync { #[serde(default)] prune: bool },
    ArgoRefresh,
    ArgoHardRefresh,
    RolloutPause,
    RolloutResume,
    RolloutAbort,
    RolloutRetry,
    RolloutRollback,
    RolloutPromote,
    RolloutPromoteFull,
    RolloutRestart,
}

struct Prepared {
    id: u64,
    scope: Scope,
    config_fingerprint: u64,
    kind: Kind,
    target: PodRef,
    path: String,
    version: String,
    data: Option<Vec<u8>>,
    operation: &'static str,
    verb: &'static str,
    affected: Vec<String>,
    rollout_retry: Option<RolloutStatus>,
    rollout_rollback: Option<StableRollback>,
    rollout_wire: Option<RolloutWire>,
    volume_reclaim: Option<VolumeReclaim>,
    expires: Instant,
}
#[derive(Default)]
pub struct Plans {
    id: AtomicU64,
    latest: Mutex<std::collections::HashMap<String, Prepared>>,
    argo_batch: BatchPlans,
    keda_batch: BatchPlans,
    flux_batch: BatchPlans,
    flux_path: flux_path::PathPlans,
    pod_batch: BatchPlans,
    warming: Mutex<std::collections::HashMap<String, WarmingRollouts>>,
}

pub(super) struct WarmingRollouts {
    pub(super) scope: Scope,
    pub(super) fingerprint: u64,
    pub(super) targets: BTreeMap<String, String>,
    pub(super) expires: Instant,
    pub(super) wire: oneshot::Receiver<Result<Option<RolloutWire>, String>>,
}

impl WarmingRollouts {
    pub(super) fn same_connection(&self, scope: &Scope, fingerprint: u64) -> bool {
        self.fingerprint == fingerprint && self.scope.context == scope.context
            && self.scope.profile == scope.profile && self.scope.connection_id == scope.connection_id
            && self.scope.config == scope.config
    }
}

impl Plans {
    pub(crate) fn discard_previews(&self) {
        if let Ok(mut plans) = self.latest.lock() {
            plans.clear();
        }
        if let Ok(mut plans) = self.flux_path.lock() {
            plans.clear();
        }
        if let Ok(mut plans) = self.flux_batch.lock() {
            plans.clear();
        }
        if let Ok(mut plans) = self.keda_batch.lock() {
            plans.clear();
        }
        if let Ok(mut plans) = self.pod_batch.lock() {
            plans.clear();
        }
        if let Ok(mut warming) = self.warming.lock() {
            warming.clear();
        }
    }

    pub(crate) fn discard_warmed_rollouts(&self, window: &str) {
        if let Ok(mut warming) = self.warming.lock() {
            warming.remove(window);
        }
    }

    pub(super) fn warm_rollouts(&self, window: &str, scope: Scope, stopped: impl Iterator<Item = (String, PodRef)>) {
        if !cfg!(unix) {
            return;
        }
        let mut targets = BTreeMap::new();
        let mut replica_paths = BTreeSet::new();
        // Bound the proxy filter while large lists can still use the ordinary operation path.
        for (namespace, target) in stopped.filter(|(ns, target)| super::label(ns) && target.validate().is_ok()).take(32) {
            let mut namespaced = scope.clone();
            namespaced.namespace = namespace;
            let (Ok(rollouts), Ok(replicasets)) = (Kind::ArgoRollouts.route(&namespaced), namespaced.path("apps/replicasets")) else {
                continue;
            };
            targets.insert(format!("{rollouts}/{}", target.name), target.uid);
            replica_paths.insert(replicasets);
        }
        let fingerprint = (!targets.is_empty()).then(|| scope.config_fingerprint().ok()).flatten();
        let Ok(mut slot) = self.warming.lock() else { return; };
        let now = Instant::now();
        slot.retain(|_, warming| warming.expires > now);
        let Some(fingerprint) = fingerprint else {
            slot.remove(window);
            return;
        };
        if slot.get(window).is_some_and(|warming| warming.same_connection(&scope, fingerprint) && warming.targets == targets) {
            return;
        }
        let paths = targets.keys().map(|path| format!("^{}(/status)?$", regex::escape(path)))
            .chain(replica_paths.iter().map(|path| format!("^{}$", regex::escape(path))))
            .collect::<Vec<_>>().join(",");
        let (mut sender, wire) = oneshot::channel();
        slot.insert(window.into(), WarmingRollouts {
            scope: scope.clone(), fingerprint, targets, expires: now + Duration::from_secs(20), wire,
        });
        tokio::spawn(async move {
            let open = async {
                if scope.preview_config().await? != fingerprint {
                    return Ok(None);
                }
                RolloutWire::start_allowed(&scope, &paths, fingerprint).await
            };
            tokio::select! {
                biased;
                _ = sender.closed() => {}
                result = open => { let _ = sender.send(result); }
            }
        });
    }

    fn take_warmed(&self, window: &str, scope: &Scope, path: &str, uid: &str, fingerprint: u64)
        -> Option<oneshot::Receiver<Result<Option<RolloutWire>, String>>>
    {
        let mut slot = self.warming.lock().ok()?;
        let entry = slot.get(window)?;
        if entry.expires > Instant::now() && entry.same_connection(scope, fingerprint)
            && entry.targets.get(path).is_some_and(|known| known == uid)
        {
            return slot.remove(window).map(|warming| warming.wire);
        }
        None
    }
}


type BatchPlans = Mutex<std::collections::HashMap<String, Batch>>;

struct Batch {
    id: u64,
    expires: Instant,
    items: Vec<(BatchTarget, Prepared)>,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ArgoBatchAction {
    Sync,
    Refresh,
    HardRefresh,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BatchTarget {
    #[serde(default)]
    pub(super) kind: Option<Kind>,
    pub(super) name: String,
    pub(super) uid: String,
    pub(super) namespace: String,
    #[serde(default)]
    pub(super) version: String,
    #[serde(default)]
    pub(super) prune: bool,
}

#[derive(Serialize)]
pub struct BatchEntry<T> {
    name: String,
    uid: String,
    namespace: String,
    result: Result<T, String>,
}

impl BatchTarget {
    fn entry<T>(&self, result: Result<T, String>) -> BatchEntry<T> {
        BatchEntry { name: self.name.clone(), uid: self.uid.clone(), namespace: self.namespace.clone(), result }
    }
}

#[derive(Serialize)]
pub struct BatchPreview {
    pub(super) id: Option<u64>,
    pub(super) items: Vec<BatchEntry<Preview>>,
}
#[derive(Serialize)]
pub struct Preview {
    pub(super) id: u64,
    pub(super) before: String,
    pub(super) after: String,
    pub(super) notices: Vec<String>,
    #[serde(rename = "pdbImpacts", default, skip_serializing_if = "Vec::is_empty")]
    pub(super) pdb_impacts: Vec<PdbImpact>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) prune: Option<super::integrations::ArgoPrunePreview>,
    #[serde(rename = "rolloutFault", skip_serializing_if = "Option::is_none")]
    pub(super) rollout_fault: Option<String>,
    #[serde(rename = "rolloutRevision", skip_serializing_if = "Option::is_none")]
    pub(super) rollout_revision: Option<String>,
}

pub(super) async fn drain(scope: &Scope, node: &str, preview: bool, fingerprint: u64) -> Result<String, String> {
    if !context_name(&scope.context) {
        return Err("请选择上下文。".into());
    }
    let context = format!("--context={}", scope.context);
    let timeout_arg = if preview { "--timeout=6s" } else { "--timeout=55s" };
    let mut args = vec![
        context.as_str(),
        "drain",
        node,
        "--ignore-daemonsets",
        timeout_arg,
    ];
    if preview {
        args.push("--dry-run=server");
    }
    let snapshot = scope.snapshot_config(Some(fingerprint))?;
    let data = run_cli(
        "kubectl",
        &args,
        1024 * 1024,
        72,
        scope.command_config(&snapshot),
    )
    .await?;
    Ok(String::from_utf8_lossy(&data).trim().to_owned())
}

pub(super) async fn drain_pods(scope: &Scope, node: &str) -> Result<Vec<Value>, String> {
    let field = super::url_encode(&format!("spec.nodeName={node}"));
    let data = scope
        .list_pages(&format!("/api/v1/pods?fieldSelector={field}&limit={PAGE}"))
        .await?;
    if !text(&data["metadata"]["continue"]).is_empty() {
        return Err("节点 Pod 未完整读取。".into());
    }
    Ok(list(&data)?.to_vec())
}

pub(super) fn pod_ids(pods: &[Value]) -> Vec<String> {
    let mut ids: Vec<_> = pods
        .iter()
        .map(|item| text(&item["metadata"]["uid"]).to_owned())
        .collect();
    ids.sort_unstable();
    ids
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DeletionPropagation {
    Background,
    Foreground,
    Orphan,
}

impl DeletionPropagation {
    fn value(self) -> &'static str {
        match self {
            Self::Background => "Background",
            Self::Foreground => "Foreground",
            Self::Orphan => "Orphan",
        }
    }

    fn notice(self) -> &'static str {
        match self {
            Self::Background => "后台级联删除。从属对象随后由 Kubernetes 清理。",
            Self::Foreground => "前台级联删除。控制器保留在删除中，直到阻塞删除的从属对象清理完成。",
            Self::Orphan => "保留从属资源。现有对象仍可运行，需要另行管理。",
        }
    }
}

pub(super) fn workload_deletion(kind: Kind) -> bool {
    matches!(kind, Kind::Deployments | Kind::StatefulSets | Kind::DaemonSets | Kind::ReplicaSets | Kind::ReplicationControllers)
}

pub(super) fn can_delete(kind: Kind) -> bool {
    workload_deletion(kind) || kind.is_scheduling_class() || matches!(kind, Kind::Pods | Kind::PersistentVolumeClaims | Kind::Services | Kind::Endpoints | Kind::Ingresses | Kind::IngressClasses | Kind::ConfigMaps | Kind::PodTemplates | Kind::Leases | Kind::ControllerRevisions | Kind::VerticalPodAutoscalers | Kind::MutatingWebhookConfigurations | Kind::ValidatingWebhookConfigurations | Kind::ValidatingAdmissionPolicies | Kind::ValidatingAdmissionPolicyBindings | Kind::MutatingAdmissionPolicies | Kind::MutatingAdmissionPolicyBindings | Kind::VolumeAttachments | Kind::CsiDrivers | Kind::Jobs |
        Kind::CronJobs | Kind::HorizontalPodAutoscalers | Kind::PodDisruptionBudgets | Kind::NetworkPolicies | Kind::GatewayClasses | Kind::Gateways | Kind::HttpRoutes | Kind::GrpcRoutes | Kind::TcpRoutes | Kind::UdpRoutes | Kind::TlsRoutes | Kind::ListenerSets | Kind::ReferenceGrants | Kind::BackendTlsPolicies)
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct VolumeReclaim {
    pub(super) name: String,
    pub(super) uid: String,
    pub(super) policy: String,
}

pub(super) fn bound_volume_reclaim(claim: &Value, volume: &Value) -> Option<VolumeReclaim> {
    let claim_meta = &claim["metadata"];
    let reference = &volume["spec"]["claimRef"];
    let meta = &volume["metadata"];
    let name = text(&meta["name"]);
    let uid = text(&meta["uid"]);
    let policy = text(&volume["spec"]["persistentVolumeReclaimPolicy"]);
    if name.is_empty() || uid.is_empty() || meta["name"] != claim["spec"]["volumeName"]
        || ["name", "namespace", "uid"].iter().any(|key| reference[*key].is_null() || reference[*key] != claim_meta[*key])
        || !matches!(policy, "Delete" | "Retain" | "Recycle") {
        return None;
    }
    Some(VolumeReclaim { name: name.into(), uid: uid.into(), policy: policy.into() })
}

pub(super) async fn pvc_volume_reclaim(scope: &Scope, claim: &Value, fingerprint: u64) -> Option<VolumeReclaim> {
    let name = text(&claim["spec"]["volumeName"]);
    let path = named_resource_path(scope, Kind::PersistentVolumes, name).await.ok()?;
    let result = scope.raw_api(&path, LIMIT, None, Some(fingerprint)).await.ok()?;
    bound_volume_reclaim(claim, &json(&result).ok()?)
}
