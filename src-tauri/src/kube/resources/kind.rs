use super::not_found;
use crate::kube::{json, Scope};
use serde::Deserialize;
use std::{
    collections::HashMap,
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};

const ROUTE_CACHE_TTL: Duration = Duration::from_secs(300);
const MAX_ROUTE_CACHE_ENTRIES: usize = 128;

#[derive(Clone, Hash, PartialEq, Eq)]
struct RouteCacheKey {
    context: String,
    connection_id: Option<String>,
    config_fingerprint: u64,
    group: &'static str,
    resource: &'static str,
}

static RESOLVED_ROUTE_CACHE: OnceLock<Mutex<HashMap<RouteCacheKey, (String, Instant)>>> =
    OnceLock::new();

fn route_cache() -> &'static Mutex<HashMap<RouteCacheKey, (String, Instant)>> {
    RESOLVED_ROUTE_CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

pub(in crate::kube) fn clear_resolved_route_cache() {
    if let Ok(mut guard) = route_cache().lock() {
        guard.clear();
    }
}

#[derive(Clone, Copy, Deserialize, Eq, Hash, PartialEq)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    Pods,
    Deployments,
    Nodes,
    StatefulSets,
    DaemonSets,
    ReplicaSets,
    ReplicationControllers,
    Jobs,
    CronJobs,
    HorizontalPodAutoscalers,
    KedaScaledObjects,
    KedaScaledJobs,
    KedaTriggerAuthentications,
    KedaClusterTriggerAuthentications,
    KarpenterNodePools,
    KarpenterNodeClasses,
    KarpenterNodeClaims,
    VerticalPodAutoscalers,
    PodDisruptionBudgets,
    Services,
    EndpointSlices,
    Endpoints,
    Ingresses,
    IngressClasses,
    PersistentVolumeClaims,
    PersistentVolumes,
    StorageClasses,
    VolumeAttachments,
    CsiDrivers,
    CsiNodes,
    ConfigMaps,
    PodTemplates,
    ResourceQuotas,
    LimitRanges,
    Leases,
    ControllerRevisions,
    PriorityClasses,
    RuntimeClasses,
    MutatingWebhookConfigurations,
    ValidatingWebhookConfigurations,
    ValidatingAdmissionPolicies,
    ValidatingAdmissionPolicyBindings,
    MutatingAdmissionPolicies,
    MutatingAdmissionPolicyBindings,
    Namespaces,
    Events,
    HelmCharts,
    HelmReleases,
    ServiceAccounts,
    Roles,
    ClusterRoles,
    RoleBindings,
    ClusterRoleBindings,
    CustomDefinitions,
    CustomInstances,
    ArgoApplications,
    ArgoApplicationSets,
    ArgoProjects,
    ArgoRepositories,
    ArgoClusters,
    FluxKustomizations,
    FluxHelmReleases,
    FluxGitRepositories,
    FluxOCIRepositories,
    FluxHelmRepositories,
    FluxHelmCharts,
    FluxBuckets,
    FluxExternalArtifacts,
    FluxImageRepositories,
    FluxImagePolicies,
    FluxImageUpdateAutomations,
    FluxAlerts,
    FluxProviders,
    FluxReceivers,
    ExternalSecrets,
    VulnerabilityReports,
    Secrets,
    NetworkPolicies,
    GatewayClasses,
    Gateways,
    HttpRoutes,
    GrpcRoutes,
    TcpRoutes,
    UdpRoutes,
    TlsRoutes,
    ListenerSets,
    ReferenceGrants,
    BackendTlsPolicies,
    ArgoRollouts,
    ArgoAnalysisRuns,
    ArgoAnalysisTemplates,
    ArgoClusterAnalysisTemplates,
    ArgoExperiments,
    ResourceClaims,
    ResourceClaimTemplates,
    DeviceClasses,
    ResourceSlices,
}

pub(in crate::kube) const KARPENTER_NODE_CLASS_PROVIDERS: &[(&str, &[&str], &str, &str)] = &[
    ("karpenter.k8s.aws", &["v1", "v1beta1"], "ec2nodeclasses", "EC2NodeClass"),
    ("karpenter.azure.com", &["v1beta1", "v1alpha2"], "aksnodeclasses", "AKSNodeClass"),
    ("karpenter.k8s.gcp", &["v1alpha1"], "gcenodeclasses", "GCENodeClass"),
    ("karpenter.k8s.alibabacloud", &["v1alpha1"], "ecsnodeclasses", "ECSNodeClass"),
];

const RBAC: &str = "/apis/rbac.authorization.k8s.io/v1";
pub(super) const DEFINITIONS: &str = "/apis/apiextensions.k8s.io/v1/customresourcedefinitions";
pub(in crate::kube) const GATEWAY_GROUP: &str = "gateway.networking.k8s.io";

impl Kind {
    pub(in crate::kube) fn is_scheduling_class(self) -> bool {
        matches!(self, Self::PriorityClasses | Self::RuntimeClasses)
    }

    pub(in crate::kube) fn is_flux_notification_config(self) -> bool {
        matches!(self, Self::FluxAlerts | Self::FluxProviders)
    }

    pub(in crate::kube) fn is_reconcilable_flux_source(self) -> bool {
        matches!(self, Self::FluxGitRepositories | Self::FluxOCIRepositories | Self::FluxBuckets
            | Self::FluxHelmCharts | Self::FluxHelmRepositories)
    }

    pub(in crate::kube) fn gateway_route_type(self) -> Option<&'static str> {
        match self {
            Self::HttpRoutes => Some("HTTPRoute"),
            Self::GrpcRoutes => Some("GRPCRoute"),
            Self::TcpRoutes => Some("TCPRoute"),
            Self::UdpRoutes => Some("UDPRoute"),
            Self::TlsRoutes => Some("TLSRoute"),
            _ => None,
        }
    }

    fn flux_route(self) -> Option<(&'static str, &'static [&'static str], &'static str)> {
        let stable: &[&str] = &["v1", "v1beta2", "v1beta1"];
        Some(match self {
            Self::FluxKustomizations => ("kustomize.toolkit.fluxcd.io", stable, "kustomizations"),
            Self::FluxHelmReleases => ("helm.toolkit.fluxcd.io", &["v2", "v2beta2", "v2beta1"], "helmreleases"),
            Self::FluxGitRepositories => ("source.toolkit.fluxcd.io", stable, "gitrepositories"),
            Self::FluxOCIRepositories => ("source.toolkit.fluxcd.io", &["v1", "v1beta2"], "ocirepositories"),
            Self::FluxHelmRepositories => ("source.toolkit.fluxcd.io", stable, "helmrepositories"),
            Self::FluxHelmCharts => ("source.toolkit.fluxcd.io", stable, "helmcharts"),
            Self::FluxBuckets => ("source.toolkit.fluxcd.io", stable, "buckets"),
            Self::FluxExternalArtifacts => ("source.toolkit.fluxcd.io", &["v1"], "externalartifacts"),
            Self::FluxImageRepositories => ("image.toolkit.fluxcd.io", stable, "imagerepositories"),
            Self::FluxImagePolicies => ("image.toolkit.fluxcd.io", stable, "imagepolicies"),
            Self::FluxImageUpdateAutomations => ("image.toolkit.fluxcd.io", stable, "imageupdateautomations"),
            Self::FluxAlerts => ("notification.toolkit.fluxcd.io", &["v1", "v1beta3", "v1beta2", "v1beta1"], "alerts"),
            Self::FluxProviders => ("notification.toolkit.fluxcd.io", &["v1", "v1beta3", "v1beta2", "v1beta1"], "providers"),
            Self::FluxReceivers => ("notification.toolkit.fluxcd.io", stable, "receivers"),
            _ => return None,
        })
    }

    pub(in crate::kube) fn flux_group(self) -> Option<&'static str> {
        self.flux_route().map(|(group, _, _)| group)
    }

    fn versioned_collection(self, scope: &Scope, api: &str, resource: &str) -> Result<String, String> {
        if matches!(
            self,
            Self::KarpenterNodePools
                | Self::KarpenterNodeClaims
                | Self::KedaClusterTriggerAuthentications
                | Self::MutatingAdmissionPolicies
                | Self::MutatingAdmissionPolicyBindings
        ) {
            Ok(format!("{api}/{resource}"))
        } else {
            scope.collection_path(api, resource)
        }
    }

    fn versioned_route(self) -> Option<(&'static str, &'static [&'static str], &'static str)> {
        match self {
            Self::KedaScaledObjects => Some(("keda.sh", &["v1alpha1"], "scaledobjects")),
            Self::KedaTriggerAuthentications => Some(("keda.sh", &["v1alpha1"], "triggerauthentications")),
            Self::KedaClusterTriggerAuthentications => Some(("keda.sh", &["v1alpha1"], "clustertriggerauthentications")),
            Self::KedaScaledJobs => Some(("keda.sh", &["v1alpha1"], "scaledjobs")),
            Self::KarpenterNodePools => Some(("karpenter.sh", &["v1", "v1beta1"], "nodepools")),
            Self::KarpenterNodeClaims => Some(("karpenter.sh", &["v1", "v1beta1"], "nodeclaims")),
            Self::ExternalSecrets => Some(("external-secrets.io", &["v1", "v1beta1"], "externalsecrets")),
            Self::ReferenceGrants => Some((GATEWAY_GROUP, &["v1", "v1beta1"], "referencegrants")),
            Self::BackendTlsPolicies => Some((GATEWAY_GROUP, &["v1", "v1alpha3"], "backendtlspolicies")),
            Self::TcpRoutes => Some((GATEWAY_GROUP, &["v1alpha2", "v1"], "tcproutes")),
            Self::UdpRoutes => Some((GATEWAY_GROUP, &["v1alpha2", "v1"], "udproutes")),
            Self::TlsRoutes => Some((GATEWAY_GROUP, &["v1alpha2", "v1"], "tlsroutes")),
            Self::ListenerSets => Some(("gateway.networking.x-k8s.io", &["v1alpha1", "v1"], "xlistenersets")),
            Self::MutatingAdmissionPolicies => Some(("admissionregistration.k8s.io", &["v1beta1", "v1alpha1"], "mutatingadmissionpolicies")),
            Self::MutatingAdmissionPolicyBindings => Some(("admissionregistration.k8s.io", &["v1beta1", "v1alpha1"], "mutatingadmissionpolicybindings")),
            _ => self.flux_route(),
        }
    }

    pub(in crate::kube) async fn resolved_route(self, scope: &Scope) -> Result<String, String> {
        let Some((group, versions, resource)) = self.versioned_route().filter(|(_, versions, _)| versions.len() > 1) else {
            return self.route(scope);
        };
        let key = RouteCacheKey {
            context: scope.context.clone(),
            connection_id: scope.connection_id.clone(),
            config_fingerprint: scope.config_fingerprint().unwrap_or(0),
            group,
            resource,
        };
        if let Ok(mut guard) = route_cache().lock() {
            if let Some((api_path, ts)) = guard.get(&key) {
                if ts.elapsed() < ROUTE_CACHE_TTL {
                    let cached_path = api_path.clone();
                    drop(guard);
                    return self.versioned_collection(scope, &cached_path, resource);
                }
                guard.remove(&key);
            }
        }
        let cache_insert = |api_path: String| {
            if let Ok(mut guard) = route_cache().lock() {
                if guard.len() >= MAX_ROUTE_CACHE_ENTRIES {
                    if let Some(oldest) = guard
                        .iter()
                        .min_by_key(|(_, (_, ts))| *ts)
                        .map(|(k, _)| k.clone())
                    {
                        guard.remove(&oldest);
                    }
                }
                guard.insert(key, (api_path, Instant::now()));
            }
        };
        for version in versions {
            let api = format!("{group}/{version}");
            let path = format!("/apis/{api}");
            match scope.get_api(&path, 1024 * 1024).await {
                Ok(data) => {
                    let reported = json(&data)?;
                    if reported["kind"] != "APIResourceList" || reported["groupVersion"] != api {
                        return Err(format!("Kubernetes 返回了无效的 {api} API 发现结果。"));
                    }
                    if reported["resources"].as_array().into_iter().flatten().any(|row|
                        row["name"] == resource
                            && row["namespaced"]
                                == !matches!(
                                    self,
                                    Self::KarpenterNodePools
                                        | Self::KarpenterNodeClaims
                                        | Self::KedaClusterTriggerAuthentications
                                        | Self::MutatingAdmissionPolicies
                                        | Self::MutatingAdmissionPolicyBindings
                                )) {
                        cache_insert(path.clone());
                        return self.versioned_collection(scope, &path, resource);
                    }
                }
                Err(error) if not_found(&error) => continue,
                // A direct request can still be authorized where discovery is restricted.
                Err(error) if error.contains("(Forbidden)") => {
                    let fallback = format!("/apis/{group}/{}", versions[0]);
                    cache_insert(fallback.clone());
                    return self.versioned_collection(scope, &fallback, resource);
                }
                Err(error) => return Err(error),
            }
        }
        let fallback = format!("/apis/{group}/{}", versions[0]);
        cache_insert(fallback.clone());
        self.versioned_collection(scope, &fallback, resource)
    }

    pub(in crate::kube) fn argo_secret_type(self) -> Option<&'static str> {
        match self {
            Self::ArgoRepositories => Some("repository"),
            Self::ArgoClusters => Some("cluster"),
            _ => None,
        }
    }

    pub(in crate::kube) fn argo_secret_query(self) -> String {
        self.argo_secret_type().map(|kind| {
            format!("&labelSelector=argocd.argoproj.io%2Fsecret-type%3D{kind}")
        }).unwrap_or_default()
    }

    pub(in crate::kube) fn route(self, scope: &Scope) -> Result<String, String> {
        let namespaced = |api: &str, resource: &str| scope.collection_path(api, resource);
        if let Some((group, versions, resource)) = self.versioned_route() {
            return self.versioned_collection(scope, &format!("/apis/{group}/{}", versions[0]), resource);
        }
        match self {
            Self::Pods => namespaced("/api/v1", "pods"),
            Self::Deployments => namespaced("/apis/apps/v1", "deployments"),
            Self::StatefulSets => namespaced("/apis/apps/v1", "statefulsets"),
            Self::DaemonSets => namespaced("/apis/apps/v1", "daemonsets"),
            Self::ReplicaSets => namespaced("/apis/apps/v1", "replicasets"),
            Self::ReplicationControllers => namespaced("/api/v1", "replicationcontrollers"),
            Self::Jobs => namespaced("/apis/batch/v1", "jobs"),
            Self::CronJobs => namespaced("/apis/batch/v1", "cronjobs"),
            Self::HorizontalPodAutoscalers => {
                namespaced("/apis/autoscaling/v2", "horizontalpodautoscalers")
            }
            Self::VerticalPodAutoscalers => {
                namespaced("/apis/autoscaling.k8s.io/v1", "verticalpodautoscalers")
            }
            Self::PodDisruptionBudgets => namespaced("/apis/policy/v1", "poddisruptionbudgets"),
            Self::Nodes => Ok("/api/v1/nodes".into()),
            Self::Services => namespaced("/api/v1", "services"),
            Self::EndpointSlices => namespaced("/apis/discovery.k8s.io/v1", "endpointslices"),
            Self::Endpoints => namespaced("/api/v1", "endpoints"),
            Self::Ingresses => namespaced("/apis/networking.k8s.io/v1", "ingresses"),
            Self::IngressClasses => Ok("/apis/networking.k8s.io/v1/ingressclasses".into()),
            Self::PersistentVolumeClaims => namespaced("/api/v1", "persistentvolumeclaims"),
            Self::PersistentVolumes => Ok("/api/v1/persistentvolumes".into()),
            Self::StorageClasses => Ok("/apis/storage.k8s.io/v1/storageclasses".into()),
            Self::VolumeAttachments => Ok("/apis/storage.k8s.io/v1/volumeattachments".into()),
            Self::CsiDrivers => Ok("/apis/storage.k8s.io/v1/csidrivers".into()),
            Self::CsiNodes => Ok("/apis/storage.k8s.io/v1/csinodes".into()),
            Self::Secrets | Self::ArgoRepositories | Self::ArgoClusters => namespaced("/api/v1", "secrets"),
            Self::NetworkPolicies => namespaced("/apis/networking.k8s.io/v1", "networkpolicies"),
            Self::GatewayClasses => Ok("/apis/gateway.networking.k8s.io/v1/gatewayclasses".into()),
            Self::Gateways => namespaced("/apis/gateway.networking.k8s.io/v1", "gateways"),
            Self::HttpRoutes => namespaced("/apis/gateway.networking.k8s.io/v1", "httproutes"),
            Self::GrpcRoutes => namespaced("/apis/gateway.networking.k8s.io/v1", "grpcroutes"),
            Self::ArgoRollouts => namespaced("/apis/argoproj.io/v1alpha1", "rollouts"),
            Self::ArgoAnalysisRuns => namespaced("/apis/argoproj.io/v1alpha1", "analysisruns"),
            Self::ArgoAnalysisTemplates => namespaced("/apis/argoproj.io/v1alpha1", "analysistemplates"),
            Self::ArgoClusterAnalysisTemplates => Ok("/apis/argoproj.io/v1alpha1/clusteranalysistemplates".into()),
            Self::ArgoExperiments => namespaced("/apis/argoproj.io/v1alpha1", "experiments"),
            Self::ResourceClaims => namespaced("/apis/resource.k8s.io/v1", "resourceclaims"),
            Self::ResourceClaimTemplates => namespaced("/apis/resource.k8s.io/v1", "resourceclaimtemplates"),
            Self::DeviceClasses => Ok("/apis/resource.k8s.io/v1/deviceclasses".into()),
            Self::ResourceSlices => Ok("/apis/resource.k8s.io/v1/resourceslices".into()),
            Self::ConfigMaps => namespaced("/api/v1", "configmaps"),
            Self::PodTemplates => namespaced("/api/v1", "podtemplates"),
            Self::ResourceQuotas => namespaced("/api/v1", "resourcequotas"),
            Self::LimitRanges => namespaced("/api/v1", "limitranges"),
            Self::Leases => namespaced("/apis/coordination.k8s.io/v1", "leases"),
            Self::ControllerRevisions => namespaced("/apis/apps/v1", "controllerrevisions"),
            Self::PriorityClasses => Ok("/apis/scheduling.k8s.io/v1/priorityclasses".into()),
            Self::RuntimeClasses => Ok("/apis/node.k8s.io/v1/runtimeclasses".into()),
            Self::MutatingWebhookConfigurations => {
                Ok("/apis/admissionregistration.k8s.io/v1/mutatingwebhookconfigurations".into())
            }
            Self::ValidatingWebhookConfigurations => {
                Ok("/apis/admissionregistration.k8s.io/v1/validatingwebhookconfigurations".into())
            }
            Self::ValidatingAdmissionPolicies => {
                Ok("/apis/admissionregistration.k8s.io/v1/validatingadmissionpolicies".into())
            }
            Self::ValidatingAdmissionPolicyBindings => {
                Ok("/apis/admissionregistration.k8s.io/v1/validatingadmissionpolicybindings".into())
            }
            Self::Namespaces => Ok("/api/v1/namespaces".into()),
            Self::Events => namespaced("/api/v1", "events"),
            Self::ServiceAccounts => namespaced("/api/v1", "serviceaccounts"),
            Self::Roles => namespaced(RBAC, "roles"),
            Self::ClusterRoles => Ok(format!("{RBAC}/clusterroles")),
            Self::RoleBindings => namespaced(RBAC, "rolebindings"),
            Self::ClusterRoleBindings => Ok(format!("{RBAC}/clusterrolebindings")),
            Self::ArgoApplications => namespaced("/apis/argoproj.io/v1alpha1", "applications"),
            Self::ArgoApplicationSets => namespaced("/apis/argoproj.io/v1alpha1", "applicationsets"),
            Self::ArgoProjects => namespaced("/apis/argoproj.io/v1alpha1", "appprojects"),
            Self::VulnerabilityReports => namespaced(
                "/apis/aquasecurity.github.io/v1alpha1",
                "vulnerabilityreports",
            ),
            Self::CustomDefinitions => Ok(DEFINITIONS.into()),
            Self::HelmCharts | Self::HelmReleases | Self::CustomInstances | Self::KarpenterNodeClasses => {
                Err("请选择对应的资源列表。".into())
            }
            Self::KedaScaledObjects | Self::KedaScaledJobs | Self::KedaTriggerAuthentications | Self::KedaClusterTriggerAuthentications | Self::KarpenterNodePools | Self::KarpenterNodeClaims | Self::ExternalSecrets | Self::ReferenceGrants | Self::BackendTlsPolicies | Self::TcpRoutes | Self::UdpRoutes | Self::TlsRoutes | Self::ListenerSets | Self::MutatingAdmissionPolicies | Self::MutatingAdmissionPolicyBindings | Self::FluxKustomizations | Self::FluxHelmReleases | Self::FluxGitRepositories
            | Self::FluxOCIRepositories | Self::FluxHelmRepositories | Self::FluxHelmCharts
            | Self::FluxBuckets | Self::FluxExternalArtifacts | Self::FluxImageRepositories
            | Self::FluxImagePolicies | Self::FluxImageUpdateAutomations | Self::FluxAlerts
            | Self::FluxProviders | Self::FluxReceivers => unreachable!(),
        }
    }
}
