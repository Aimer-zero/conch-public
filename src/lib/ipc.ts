import { Channel, invoke } from "@tauri-apps/api/core";
import type {
  ComposeContainer,
  ComposeDeployment,
  ComposeDiscovery,
  ComposeObservation,
  ComposeRelease,
  ComposeSource,
  ComposeTarget,
} from "./compose";
import { ipcAiOps } from "./ipcAiOps";
import { ipcDockerKube } from "./ipcDockerKube";
import { ipcHosts } from "./ipcHosts";
import { ipcSftp } from "./ipcSftp";
import { awaitTerminalWrites, ipcTerminal } from "./ipcTerminal";
import { ipcVault } from "./ipcVault";
import type {
  AksCloud,
  AksCluster,
  AksPrincipalIdentity,
  AksProfile,
  AksSubscription,
  KubeArgoBatchAction,
  KubeArgoBatchTarget,
  KubeArgoDiagnostics,
  KubeArgoStatus,
  KubeArgoWeb,
  KubeBatchEntry,
  KubeCloudCluster,
  KubeCloudConnection,
  KubeCloudProvider,
  KubeCelDryRunResult,
  KubeCelPolicyInspection,
  KubeClusterConnectionState,
  KubeClusterPricingEstimate,
  KubeClusterProbe,
  KubeConfigValues,
  KubeContextInventory,
  KubeControllerRevisionInfo,
  KubeCostAllocation,
  KubeCostBucket,
  KubeCostReport,
  KubeCostGrouping,
  KubeCostSource,
  KubeCostUsage,
  KubeDeployment,
  KubeDeploymentAction,
  KubeDeploymentDetail,
  KubeDeploymentManifest,
  KubeDeploymentPreview,
  KubeDeploymentRevision,
  KubeDiscovery,
  KubeDiscoverySource,
  KubeEksScan,
  KubeEndpoint,
  KubeEvent,
  KubeFluxDiagnostics,
  KubeFluxPathPreview,
  KubeFluxPathProgress,
  KubeFluxBatchAction,
  KubeFluxBatchTarget,
  KubeKedaBatchAction,
  KubeKedaBatchTarget,
  KubeFluxOwnerInventory,
  KubeFluxStatus,
  KubeForward,
  KubeGatewayRouteKind,
  KubeGatewayRoutes,
  KubeScalingStage,
  KubeSecurityCenterReport,
  KubeHpaHistory,
  KubeScalingObservation,
  KubeGitOpsInventory,
  KubeGitOpsResourceRef,
  KubeHistory,
  KubeHistoryRange,
  KubeImageScanResult,
  KubeLogController,
  KubeLogRow,
  KubeLogs,
  KubeLokiQuery,
  KubeMetricSource,
  KubeMetricTarget,
  KubeNodeAllocation,
  KubeNodeDevices,
  KubeNodeMetrics,
  KubeNodeShellPreview,
  KubeNodeShellStatus,
  KubeNodeUsage,
  KubeObjectAction,
  KubeObjectKind,
  KubeObjectResult,
  KubePage,
  KubePod,
  KubePodBatchAction,
  KubePodInspection,
  KubePodLink,
  KubePodRef,
  KubePodUsage,
  KubeResourceKind,
  KubeResourceLink,
  KubeResourceRow,
  KubeRolloutStatus,
  KubeRouteGrants,
  KubeScope,
  KubeSecretValues,
  KubeServiceGatewayRefs,
  KubeTargetMetrics,
  KubeTrackedRollout,
  KubeVolumeAttachments,
  KubeVulnerability,
  KubeWatchMessage,
  KubeWatchResource,
  KubeWatchRow,
} from "./kube";
import type {
  KubeTerminalPacket,
  KubeWorkspaceLink,
  SharedLogMode,
  SharedLogTarget,
  SharedLogTime,
} from "./kubeWorkspace";
import type { DockerAction, DockerKind, DockerRow, HelmAction, HelmRevision } from "./operations";
import type { ExecResult } from "./types";

export type DockerContainerStats = {
  cpuPerc: string;
  memUsage: string;
  memPerc: string;
  netIo: string;
  blockIo: string;
  pids: string;
};

export type DockerContainerInspect = {
  id: string;
  name: string;
  image: string;
  created: string;
  state: string;
  health: string;
  restartPolicy: string;
  restartCount: number;
  platform: string;
  ipAddresses: [string, string][];
  ports: string[];
  mounts: [string, string, string][];
  env: [string, string][];
};

export interface KubeTopologyWarning {
  lastSeen: string;
  reason: string;
  message: string;
  count: number;
}

export interface KubeNamespaceTopologyWarning extends KubeTopologyWarning {
  kind: string;
  name: string;
  namespace: string;
}

export type KubeTopologyNode = {
  id: string;
  kind: string;
  resourceKind: string;
  name: string;
  namespace: string;
  uid: string;
  status: string;
  subtitle: string;
  layer: number;
  warningCount?: number;
  recentWarnings?: KubeTopologyWarning[];
};

export type KubeTopologyEdge = {
  from: string;
  to: string;
  relation: string;
};

export type TopologyEdge = KubeTopologyEdge;

export type KubeNamespaceTopology = {
  namespace: string;
  nodes: KubeTopologyNode[];
  edges: KubeTopologyEdge[];
  truncated: boolean;
  warnings: string[];
  recentWarnings?: KubeNamespaceTopologyWarning[];
  networkPolicyEdges?: KubeTopologyEdge[];
  networkPolicies?: string[];
};

export type KubeHealthFinding = {
  severity: "critical" | "warning" | string;
  category: string;
  resourceKind: string;
  name: string;
  namespace: string;
  uid: string;
  summary: string;
  detail: string;
};

export type KubeHealthCounts = {
  nodesTotal: number;
  nodesUnhealthy: number;
  podsTotal: number;
  podsUnhealthy: number;
  deploymentsTotal: number;
  deploymentsUnhealthy: number;
  pvcsTotal: number;
  pvcsPending: number;
  warningEvents: number;
};

export type KubeClusterHealthReport = {
  namespace: string;
  score: number;
  counts: KubeHealthCounts;
  findings: KubeHealthFinding[];
  warnings: string[];
};

export interface KubeBackendStatus {
  mode: "auto" | "cli_fallback";
  cachedClients: number;
  nativeRequests: number;
  cliFallbacks: number;
  lastFallbackReason?: string | null;
}

export interface PodDiagnoseContext {
  podName: string;
  namespace: string;
  statusSummary: string;
  restarts: number;
  warningEvents: number;
  prompt: string;
  redactedEvidence: string;
}

export type KubePodDiagnoseContext = PodDiagnoseContext;

export const ipc = {
  popupApplicationMenu: (x: number, y: number) => invoke<void>("popup_application_menu", { x, y }),
  // Kubernetes workspace windows & links
  takeKubernetesLinks: () => invoke<KubeWorkspaceLink[]>("take_kubernetes_links"),
  kubeWindowOpen: async (id: string, snapshot: string, terminal?: string) => {
    if (terminal) await awaitTerminalWrites(terminal);
    return invoke<void>("kube_window_open", { id, snapshot, ...(terminal ? { terminal } : {}) });
  },
  kubeWindowRead: () => invoke<string>("kube_window_read"),
  kubeWindowSave: (snapshot: string) => invoke<void>("kube_window_save", { snapshot }),
  kubeWindowDestinations: () => invoke<{ label: string; workspace: string }[]>("kube_window_destinations"),
  kubeWindowReturn: async (content: string, close: boolean, terminal?: string, destination?: string) => {
    if (terminal) await awaitTerminalWrites(terminal);
    return invoke<void>("kube_window_return", { content, close, terminal, destination });
  },
  kubeWindowReturnPending: (id: string) => invoke<boolean>("kube_window_return_pending", { id }),
  kubeWindowReturnAck: (id: string, error?: string) =>
    invoke<boolean>("kube_window_return_ack", { id, error }),
  kubeWindowTakeTerminal: (id: string) =>
    invoke<KubeTerminalPacket & { clipped: boolean }>("kube_window_take_terminal", { id }),
  kubeShareLogTime: (
    since: string,
    before: string,
    keyword?: string,
    mode?: SharedLogMode,
    target?: SharedLogTarget,
    filters?: SharedLogTime["filters"],
  ) => invoke<number>("kube_window_share_log_time", { since, before, keyword, mode, target, filters }),
  kubeImportLogQuery: (text: string) => invoke<void>("kube_window_import_log_query", { text }),
  kubeFindSharedLogTarget: (scope: KubeScope, target: SharedLogTarget) =>
    invoke<KubePod | KubePodRef>("kube_find_shared_log_target", { scope, target }),
  kubeSharedLogTime: (acknowledged?: number) =>
    invoke<SharedLogTime | null>("kube_window_log_time", { acknowledged }),

  // Docker Compose
  composeList: () => invoke<ComposeDeployment[]>("compose_list"),
  composeDiscover: (sid: string) => invoke<ComposeDiscovery>("compose_discover", { sid }),
  composeAttach: (
    sid: string,
    target: ComposeTarget,
    source: ComposeSource,
    project: string,
    environment: string,
  ) =>
    invoke<{ deployment: ComposeDeployment; containers: ComposeContainer[] }>("compose_attach", {
      sid,
      target,
      source,
      project,
      environment,
    }),
  composeStatus: (sid: string, id: number) => invoke<ComposeContainer[]>("compose_status", { sid, id }),
  composeLogs: (sid: string, id: number, container: string) =>
    invoke<ExecResult>("compose_logs", { sid, id, container }),
  composeRecheck: (sid: string, id: number, checkId: string) =>
    invoke<ExecResult>("compose_recheck", { sid, id, checkId }),
  composeRemove: (id: number) => invoke<void>("compose_remove", { id }),
  composeReleaseHistory: (id: number) => invoke<ComposeRelease[]>("compose_release_history", { id }),
  composeReleaseObserve: (sid: string, id: number, releaseId: number) =>
    invoke<ComposeObservation>("compose_release_observe", { sid, id, releaseId }),
  composeReleasePrepare: (
    sid: string,
    id: number,
    service: string,
    image: string,
    port: number,
    path: string,
  ) => invoke<ComposeRelease>("compose_release_prepare", { sid, id, service, image, port, path }),
  composeReleaseRun: (sid: string, id: number, releaseId: number, confirmation: "确认发布" | "确认恢复") =>
    invoke<ComposeRelease>("compose_release_run", { sid, id, releaseId, confirmation }),

  // Docker
  dockerContexts: () => invoke<string[]>("docker_contexts"),
  dockerInventory: (context: string, kind: DockerKind) =>
    invoke<{ engine: string; items: DockerRow[] }>("docker_inventory", { context, kind }),
  dockerAction: (context: string, expected: string, kind: DockerKind, id: string, action: DockerAction) =>
    invoke<void>("docker_action", { context, expected, kind, id, action }),
  dockerPrune: (context: string, expected: string, kind: DockerKind) =>
    invoke<string>("docker_prune", { context, expected, kind }),
  dockerDiskUsage: (context: string) =>
    invoke<{ resourceType: string; totalCount: string; active: string; size: string; reclaimable: string }[]>(
      "docker_disk_usage",
      { context },
    ),
  dockerBuilderPrune: (context: string, expected: string) =>
    invoke<string>("docker_builder_prune", { context, expected }),
  dockerLogs: (context: string, expected: string, id: string) =>
    invoke<string>("docker_logs", { context, expected, id }),
  dockerShell: (context: string, expected: string, id: string, sid: string) =>
    invoke<void>("docker_shell", { context, expected, id, sid }),
  dockerStats: (context: string, expected: string, id: string) =>
    invoke<DockerContainerStats>("docker_stats", { context, expected, id }),
  dockerInspect: (context: string, expected: string, id: string) =>
    invoke<DockerContainerInspect>("docker_inspect", { context, expected, id }),
  dockerCopyFrom: (context: string, expected: string, id: string, containerPath: string) =>
    invoke<string | null>("docker_copy_from", { context, expected, id, containerPath }),
  dockerCopyTo: (context: string, expected: string, id: string, containerPath: string) =>
    invoke<string | null>("docker_copy_to", { context, expected, id, containerPath }),
  dockerPull: (context: string, expected: string, image: string) =>
    invoke<string>("docker_pull", { context, expected, image }),

  // Kubernetes contexts, Helm, workloads, cloud & observability
  kubeConfigStamp: () => invoke<string>("kube_config_stamp"),
  kubeContexts: () => invoke<KubeContextInventory>("kube_contexts"),
  kubeSetHomeConfigDiscovery: (enabled: boolean) =>
    invoke<KubeContextInventory>("kube_set_home_config_discovery", { enabled }),
  kubeLinkConfig: () => invoke<{ accepted: number; errors: string[] }>("kube_link_config"),
  kubeImportSshK3s: (
    sid: string,
    host: string,
    label?: string,
    useSudo = false,
    useTunnel = false,
    expectedSourceId?: string,
  ) =>
    invoke<{ accepted: number; errors: string[]; tunnelPort?: number; sourceId?: string }>(
      "kube_import_ssh_k3s",
      {
        sid,
        host,
        label: label ?? null,
        useSudo,
        useTunnel,
        ...(expectedSourceId ? { expectedSourceId } : {}),
      },
    ),
  kubeUnlinkConfig: (profile: string) => invoke<void>("kube_unlink_config", { profile }),
  kubeLinkConfigFolder: () => invoke<{ accepted: number; errors: string[] }>("kube_link_config_folder"),
  kubeUnlinkConfigFolder: (profile: string) => invoke<void>("kube_unlink_config_folder", { profile }),
  kubeNamespaces: (scope: KubeScope) => invoke<string[]>("kube_namespaces", { scope }),
  kubeClusterUid: (scope: KubeScope) => invoke<string>("kube_cluster_uid", { scope }),
  kubeClusterProbe: (scope: KubeScope) => invoke<KubeClusterProbe>("kube_cluster_probe", { scope }),
  kubeHelmHistory: (scope: KubeScope, release: string) =>
    invoke<HelmRevision[]>("kube_helm_history", { scope, release }),
  kubeHelmValues: (scope: KubeScope, release: string) =>
    invoke<string>("kube_helm_values", { scope, release }),
  kubeHelmRevisionValues: (scope: KubeScope, release: string, revision: number) =>
    invoke<string>("kube_helm_revision_values", { scope, release, revision }),
  kubeHelmPrepare: (scope: KubeScope, release: string, expected: number, action: HelmAction) =>
    invoke<{ id: number; summary: string }>("kube_helm_prepare", { scope, release, expected, action }),
  kubeHelmCommit: (id: number) => invoke<HelmRevision[]>("kube_helm_commit", { id }),
  kubeResources: (
    scope: KubeScope,
    kind: KubeResourceKind,
    cursor?: string,
    involvedUid?: string,
    templateHash?: string,
  ) =>
    invoke<KubePage<KubeResourceRow>>("kube_resources", {
      scope,
      kind,
      ...(cursor ? { cursor } : {}),
      ...(involvedUid ? { involvedUid } : {}),
      ...(templateHash ? { templateHash } : {}),
    }),
  kubeCustomInstances: (
    scope: KubeScope,
    target: KubePodRef,
    customColumns?: import("./kube").KubeCrdColumnSpec[],
  ) =>
    invoke<KubePage<KubeResourceRow>>("kube_custom_instances", {
      scope,
      target,
      ...(customColumns?.length ? { customColumns } : {}),
    }),
  kubeNodeMetrics: (scope: KubeScope) => invoke<KubeNodeMetrics | null>("kube_node_metrics", { scope }),
  kubeNodeUsage: (scope: KubeScope) => invoke<KubeNodeUsage[]>("kube_node_usage", { scope }),
  kubeNodeAllocation: (scope: KubeScope, target: KubePodRef) =>
    invoke<KubeNodeAllocation>("kube_node_allocation", { scope, target }),
  kubeTargetMetrics: (scope: KubeScope, kind: "node" | "pod", target: KubePodRef) =>
    invoke<KubeTargetMetrics | null>("kube_target_metrics", { scope, kind, target }),
  kubeConfigValues: (scope: KubeScope, target: KubePodRef) =>
    invoke<KubeConfigValues>("kube_config_values", { scope, target }),
  kubeSecretValues: (scope: KubeScope, target: KubePodRef) =>
    invoke<KubeSecretValues>("kube_secret_values", { scope, target }),
  kubeAccessReview: (
    scope: KubeScope,
    verb: string,
    resource: string,
    group?: string,
    subresource?: string,
    name?: string,
  ) =>
    invoke<{ allowed: boolean; denied: boolean; reason: string; evaluationError: string }>(
      "kube_access_review",
      { scope, verb, resource, group, subresource, name },
    ),
  aksProfiles: () => invoke<AksProfile[]>("kube_aks_profiles"),
  aksSubscriptions: (tenant?: string, cloud?: AksCloud, principal?: string) =>
    invoke<AksSubscription[]>("kube_aks_subscriptions", { tenant, cloud, principal }),
  aksClusters: (subscription: string, tenant?: string, cloud?: AksCloud, principal?: string) =>
    invoke<AksCluster[]>("kube_aks_clusters", { subscription, tenant, cloud, principal }),
  aksOpenPrincipal: (cloud: AksCloud, identity: AksPrincipalIdentity, sid: string) =>
    invoke<void>("kube_aks_open_principal", { cloud, identity, sid }),
  aksConfirmPrincipal: (cloud: AksCloud, identity: AksPrincipalIdentity) =>
    invoke<string>("kube_aks_confirm_principal", { cloud, identity }),
  aksImport: (cluster: AksCluster) => invoke<AksProfile>("kube_aks_import", { cluster }),
  aksRemove: (id: string) => invoke<void>("kube_aks_remove", { id }),
  kubePods: (scope: KubeScope, cursor?: string) =>
    invoke<KubePage<KubePod>>("kube_pods", { scope, ...(cursor ? { cursor } : {}) }),
  kubePodDetail: (scope: KubeScope, target: KubePodRef) =>
    invoke<KubePod>("kube_pod_detail", { scope, target }),
  kubeInspectPod: (scope: KubeScope, target: KubePodRef) =>
    invoke<KubePodInspection>("kube_inspect_pod", { scope, target }),
  kubeFindResource: (scope: KubeScope, kind: KubeResourceKind, name: string, uid?: string) =>
    invoke<KubeResourceRow>("kube_find_resource", { scope, kind, name, uid }),
  kubeRouteGrants: (scope: KubeScope, kind: KubeGatewayRouteKind, target: KubePodRef) =>
    invoke<KubeRouteGrants>("kube_route_grants", { scope, kind, target }),
  kubeExternalSecretImpact: (scope: KubeScope, target: KubePodRef) =>
    invoke<{
      stores: { kind: string; name: string; ready: boolean | null; detail: string }[];
      target: string;
      exists: boolean | null;
      targetError: string | null;
      pods: KubePodRef[];
      podsError: string | null;
      limited: boolean;
    }>("kube_external_secret_impact", { scope, target }),
  kubeScalingObservations: (scope: KubeScope, kind: "controllers" | "pendingPods", cursor?: string) =>
    invoke<KubePage<KubeScalingObservation>>("kube_scaling_observations", { scope, kind, cursor }),
  kubeHpaHistory: (
    scope: KubeScope,
    target: KubePodRef,
    range: KubeHistoryRange,
    source: KubeMetricSource,
    tenant?: string,
  ) => invoke<KubeHpaHistory>("kube_hpa_history", { scope, target, range, source, tenant }),
  kubeHpaScalingChain: (scope: KubeScope, target: KubePodRef) =>
    invoke<KubeScalingStage[]>("kube_hpa_scaling_chain", { scope, target }),
  kubeGatewayRoutes: (scope: KubeScope, target: KubePodRef) =>
    invoke<KubeGatewayRoutes[]>("kube_gateway_routes", { scope, target }),
  kubeServiceGatewayRefs: (scope: KubeScope, target: KubePodRef) =>
    invoke<KubeServiceGatewayRefs[]>("kube_service_gateway_refs", { scope, target }),
  kubeObjectDocument: (scope: KubeScope, kind: KubeObjectKind, target: KubePodRef, metadataOnly?: boolean) =>
    invoke<
      KubeDeploymentManifest & {
        blocked: boolean;
        flux?: KubeFluxStatus;
        argo?: KubeArgoStatus;
        rollout?: KubeRolloutStatus;
      }
    >("kube_object_document", { scope, kind, target, ...(metadataOnly ? { metadataOnly } : {}) }),
  kubeControllerRevisions: (scope: KubeScope, kind: "statefulSets" | "daemonSets", target: KubePodRef) =>
    invoke<KubeControllerRevisionInfo[]>("kube_controller_revisions", { scope, kind, target }),
  kubeRolloutReview: (scope: KubeScope, target: KubePodRef, clusterUid: string) =>
    invoke<KubeRolloutStatus>("kube_rollout_review", { scope, target, clusterUid }),
  kubeObjectPrepare: (
    scope: KubeScope,
    kind: KubeObjectKind,
    target: KubePodRef,
    expected: string,
    action: KubeObjectAction,
    tracked?: KubeTrackedRollout,
  ) =>
    invoke<KubeDeploymentPreview>("kube_object_prepare", {
      scope,
      kind,
      target,
      expected,
      action,
      ...(tracked && { tracked }),
    }),
  kubeObjectCommit: (id: number, pruneSelection?: string[]) =>
    invoke<KubeObjectResult>("kube_object_commit", { id, ...(pruneSelection ? { pruneSelection } : {}) }),
  kubeFluxPathPrepare: (
    scope: KubeScope,
    kind: "fluxKustomizations" | "fluxHelmReleases",
    target: KubePodRef,
  ) => invoke<KubeFluxPathPreview>("kube_flux_path_prepare", { scope, kind, target }),
  kubeFluxPathAdvance: (id: number) => invoke<KubeFluxPathProgress>("kube_flux_path_advance", { id }),
  kubeFluxDiagnostics: (scope: KubeScope, kind: KubeResourceKind, target: KubePodRef) =>
    invoke<KubeFluxDiagnostics>("kube_flux_diagnostics", { scope, kind, target }),
  kubeFluxEvents: (scope: KubeScope, cursor?: string) =>
    invoke<KubePage<KubeResourceRow>>("kube_flux_events", { scope, ...(cursor ? { cursor } : {}) }),
  kubeArgoEvents: (scope: KubeScope, cursor?: string) =>
    invoke<KubePage<KubeResourceRow>>("kube_argo_events", { scope, ...(cursor ? { cursor } : {}) }),
  kubeFluxOwnerInventory: (scope: KubeScope, kind: "fluxKustomizations" | "fluxHelmReleases", name: string) =>
    invoke<KubeFluxOwnerInventory | null>("kube_flux_owner_inventory", { scope, kind, name }),
  kubeFluxVerifyOwner: (
    scope: KubeScope,
    target: KubePodRef,
    workload: string,
    owner: KubePodRef,
    ownerNamespace: string,
    ownerKind: "fluxKustomizations" | "fluxHelmReleases",
  ) => invoke<void>("kube_flux_verify_owner", { scope, target, workload, owner, ownerNamespace, ownerKind }),
  kubeFluxBatchPrepare: (scope: KubeScope, targets: KubeFluxBatchTarget[], action: KubeFluxBatchAction) =>
    invoke<{ id: number | null; items: KubeBatchEntry<KubeDeploymentPreview>[] }>("kube_flux_batch_prepare", {
      scope,
      targets,
      action,
    }),
  kubeFluxBatchCommit: (id: number) =>
    invoke<KubeBatchEntry<KubeObjectResult>[]>("kube_flux_batch_commit", { id }),
  kubeKedaBatchPrepare: (scope: KubeScope, targets: KubeKedaBatchTarget[], action: KubeKedaBatchAction) =>
    invoke<{ id: number | null; items: KubeBatchEntry<KubeDeploymentPreview>[] }>("kube_keda_batch_prepare", {
      scope,
      targets,
      action,
    }),
  kubeKedaBatchCommit: (id: number) =>
    invoke<KubeBatchEntry<KubeObjectResult>[]>("kube_keda_batch_commit", { id }),
  kubeArgoBatchPrepare: (scope: KubeScope, targets: KubeArgoBatchTarget[], action: KubeArgoBatchAction) =>
    invoke<{ id: number | null; items: KubeBatchEntry<KubeDeploymentPreview>[] }>("kube_argo_batch_prepare", {
      scope,
      targets,
      action,
    }),
  kubeArgoBatchCommit: (id: number) =>
    invoke<KubeBatchEntry<KubeObjectResult>[]>("kube_argo_batch_commit", { id }),
  kubePodBatchPrepare: (scope: KubeScope, targets: KubePodLink[], action: KubePodBatchAction) =>
    invoke<{ id: number | null; items: KubeBatchEntry<KubeDeploymentPreview>[] }>("kube_pod_batch_prepare", {
      scope,
      targets,
      action,
    }),
  kubePodBatchCommit: (id: number) =>
    invoke<KubeBatchEntry<KubeObjectResult>[]>("kube_pod_batch_commit", { id }),
  kubeCreatePreview: (scope: KubeScope, content: string) =>
    invoke<{ id: number; kind: string; name: string; namespace: string }>("kube_create_preview", {
      scope,
      content,
    }),
  kubeCreateCommit: (id: number) =>
    invoke<{ id: number; kind: string; name: string; namespace: string }>("kube_create_commit", { id }),
  kubeNodeShellPrepare: (scope: KubeScope, target: KubePodRef, image: string) =>
    invoke<KubeNodeShellPreview>("kube_node_shell_prepare", { scope, target, image }),
  kubeNodeShellStart: (id: number, sid: string, channel: Channel<KubeNodeShellStatus>) =>
    invoke<void>("kube_node_shell_start", { id, sid, channel }),
  kubeShell: (
    scope: KubeScope,
    target: KubePodRef,
    container: string,
    sid: string,
    mode: "shell" | "attach" = "shell",
    shell?: string | null,
  ) => invoke<void>("kube_shell", { scope, target, container, sid, mode, ...(shell ? { shell } : {}) }),
  kubePodShellOpen: (
    scope: KubeScope,
    target: KubePodRef,
    container: string,
    sid: string,
    mode: "shell" | "attach" = "shell",
    shell?: string | null,
  ) => invoke<void>("kube_shell", { scope, target, container, sid, mode, ...(shell ? { shell } : {}) }),
  kubeDebugPod: (
    scope: KubeScope,
    target: KubePodRef,
    image: string,
    sid: string,
    targetContainer?: string,
    profile?: string,
  ) => invoke<void>("kube_debug_pod", { scope, target, image, sid, targetContainer, profile }),
  kubeCopyFromPod: (scope: KubeScope, target: KubePodRef, container: string, remotePath: string) =>
    invoke<{ savedPath: string; bytes: number } | null>("kube_copy_from_pod", {
      scope,
      target,
      container,
      remotePath,
    }),
  kubeCopyToPod: (scope: KubeScope, target: KubePodRef, container: string, remotePath: string) =>
    invoke<{ savedPath: string; bytes: number } | null>("kube_copy_to_pod", {
      scope,
      target,
      container,
      remotePath,
    }),
  kubeCloudConnections: () => invoke<KubeCloudConnection[]>("kube_cloud_connections"),
  kubeDiscoveryList: () => invoke<KubeDiscovery[]>("kube_discovery_list"),
  kubeDiscoveryTrack: (source: KubeDiscoverySource, enabled: boolean) =>
    invoke<void>("kube_discovery_track", { source, enabled }),
  kubeDiscoveryRefresh: (source: KubeDiscoverySource) => invoke<void>("kube_discovery_refresh", { source }),
  kubeGkeIdentities: () => invoke<string[]>("kube_gke_identities"),
  kubeCloudAccounts: (provider: KubeCloudProvider, googleAccount?: string) =>
    invoke<string[]>("kube_cloud_accounts", { provider, googleAccount }),
  kubeCloudLogin: (
    provider: KubeCloudProvider | "aks",
    profile?: string,
    tenant?: string,
    cloud?: AksCloud,
  ) =>
    invoke<{ authenticated: boolean; tenantId?: string }>("kube_cloud_login", {
      provider,
      profile,
      tenant,
      cloud,
    }),
  kubeCloudLoginCancel: () => invoke<boolean>("kube_cloud_login_cancel"),
  kubeEksOpenSso: (profile: string, sid: string) => invoke<void>("kube_eks_open_sso", { profile, sid }),
  kubeEksConfirmSso: (profile: string) => invoke<void>("kube_eks_confirm_sso", { profile }),
  kubeEksCreateRole: (role: {
    profile: string;
    sourceProfile: string;
    roleArn: string;
    region: string;
    externalId?: string;
    sessionName?: string;
    mfaSerial?: string;
  }) => invoke<void>("kube_eks_create_role", { role }),
  kubeEksCreateAccessKey: (profile: {
    profile: string;
    region: string;
    accessKeyId: string;
    secretAccessKey: string;
    sessionToken?: string;
  }) => invoke<string>("kube_eks_create_access_key", { profile }),
  kubeEksIsRole: (profile: string) => invoke<boolean>("kube_eks_is_role", { profile }),
  kubeEksOpenRole: (profile: string, sid: string) => invoke<void>("kube_eks_open_role", { profile, sid }),
  kubeEksConfirmRole: (profile: string) => invoke<void>("kube_eks_confirm_role", { profile }),
  kubeEksRegions: (account: string, bootstrapRegion?: string) =>
    invoke<string[]>("kube_eks_regions", { account, bootstrapRegion }),
  kubeEksScan: (account: string, bootstrapRegion?: string) =>
    invoke<KubeEksScan>("kube_eks_scan", { account, bootstrapRegion }),
  kubeCloudDiscover: (
    provider: KubeCloudProvider,
    account: string,
    location: string,
    googleAccount?: string,
  ) => invoke<KubeCloudCluster[]>("kube_cloud_discover", { provider, account, location, googleAccount }),
  kubeCloudImport: (cluster: KubeCloudCluster) =>
    invoke<KubeCloudConnection>("kube_cloud_import", { cluster }),
  kubeCloudRemove: (id: string) => invoke<void>("kube_cloud_remove", { id }),
  kubeGitOpsDiff: (scope: KubeScope, kind: KubeResourceKind, target: KubePodRef, directory?: string) =>
    invoke<string>("kube_gitops_diff", { scope, kind, target, directory }),
  kubeGitOpsInventory: (scope: KubeScope, kind: KubeResourceKind, target: KubePodRef) =>
    invoke<KubeGitOpsInventory>("kube_gitops_inventory", { scope, kind, target }),
  kubeGitOpsManagedUid: (
    scope: KubeScope,
    kind: KubeResourceKind,
    target: KubePodRef,
    resource: KubeGitOpsResourceRef,
  ) => invoke<string>("kube_gitops_managed_uid", { scope, kind, target, resource }),
  kubeArgoOwner: (scope: KubeScope, target: KubePodRef, group: string, kind: string) =>
    invoke<KubeResourceLink | null>("kube_argo_owner", { scope, target, group, kind }),
  kubeVulnerabilities: (scope: KubeScope, target: KubePodRef) =>
    invoke<KubeVulnerability[]>("kube_vulnerabilities", { scope, target }),
  kubeCostNodePricing: (scope: KubeScope, opts?: { refreshAzure?: boolean; spotDiscountPct?: number }) =>
    invoke<KubeClusterPricingEstimate>("kube_cost_node_pricing", {
      scope,
      ...(opts?.refreshAzure ? { refreshAzure: true } : {}),
      ...(typeof opts?.spotDiscountPct === "number" ? { spotDiscountPct: opts.spotDiscountPct } : {}),
    }),
  kubeCostUsage: (scope: KubeScope, source: KubeMetricSource, window: string, tenant?: string) =>
    invoke<KubeCostUsage[]>("kube_cost_usage", { scope, source, window, tenant }),
  kubeCostSources: (scope: KubeScope) => invoke<KubeCostSource[]>("kube_cost_sources", { scope }),
  kubeCostReport: (
    scope: KubeScope,
    source: KubeCostSource,
    window: string,
    includeIdle: boolean,
    grouping: KubeCostGrouping,
  ) => invoke<KubeCostReport>("kube_cost_report", { scope, source, window, includeIdle, grouping }),
  kubeCostHistory: (scope: KubeScope, source: KubeCostSource, window: string, includeIdle: boolean) =>
    invoke<KubeCostBucket[]>("kube_cost_history", { scope, source, window, includeIdle }),
  kubeCostAllocations: (
    scope: KubeScope,
    source: KubeCostSource,
    window: string,
    includeIdle = true,
    grouping: KubeCostGrouping = "namespace",
  ) =>
    invoke<KubeCostAllocation[]>("kube_cost_allocations", { scope, source, window, includeIdle, grouping }),
  kubeMetricSources: (scope: KubeScope) => invoke<KubeMetricSource[]>("kube_metric_sources", { scope }),
  kubeMetricHistory: (
    scope: KubeScope,
    kind: KubeMetricTarget["kind"],
    target: KubePodRef,
    range: KubeHistoryRange,
    source: KubeMetricSource,
    ioOnly?: boolean,
    tenant?: string,
    exact?: { since: string; before: string },
    archiveClusterUid?: string,
    alternateSources?: KubeMetricSource[],
  ) =>
    invoke<KubeHistory>("kube_metric_history", {
      scope,
      kind,
      target,
      range,
      source,
      ioOnly,
      tenant,
      ...(exact && { exact }),
      ...(archiveClusterUid && { archiveClusterUid }),
      ...(alternateSources?.length && { alternateSources }),
    }),
  kubeWatch: <Row = KubeWatchRow>(
    id: string,
    scope: KubeScope,
    resource: KubeWatchResource,
    version: string,
    onEvent: (event: KubeWatchMessage<Row>) => void,
    target?: KubePodRef,
  ) => {
    const channel = new Channel<KubeWatchMessage<Row>>();
    channel.onmessage = onEvent;
    return invoke<void>("kube_watch_start", {
      id,
      scope,
      resource,
      version,
      channel,
      ...(target ? { target } : {}),
    });
  },
  kubeWatchStop: (id: string) => invoke<void>("kube_watch_stop", { id }),
  kubeFollowLogs: (
    scope: KubeScope,
    target: KubePodRef,
    container: string,
    id: string,
    onEvent: (chunk: { data?: string | null; ended: boolean; error?: string | null }) => void,
    since?: string,
    expectedClusterUid?: string,
  ) => {
    const events = new Channel<Parameters<typeof onEvent>[0]>();
    events.onmessage = onEvent;
    return invoke<void>("kube_follow_logs", {
      scope,
      target,
      container,
      id,
      events,
      ...(since ? { since } : {}),
      ...(expectedClusterUid && { expectedClusterUid }),
    });
  },
  kubeStopLogs: (id: string) => invoke<void>("kube_stop_logs", { id }),
  kubeLokiSources: (scope: KubeScope) => invoke<KubeMetricSource[]>("kube_loki_sources", { scope }),
  kubeLokiLogs: (scope: KubeScope, query: KubeLokiQuery) =>
    invoke<{ items: KubeLogRow[]; limited: boolean; olderThan: string | null; blocked: boolean }>(
      "kube_loki_logs",
      { scope, query },
    ),
  kubeNodePods: (scope: KubeScope, target: KubePodRef, cursor?: string) =>
    invoke<KubePage<KubePod>>("kube_node_pods", { scope, target, cursor }),
  kubeClaimPods: (scope: KubeScope, target: KubePodRef, cursor?: string) =>
    invoke<KubePage<KubePod>>("kube_claim_pods", { scope, target, ...(cursor && { cursor }) }),
  kubeVolumeAttachments: (
    scope: KubeScope,
    target: KubePodRef,
    kind: "claim" | "volume",
    next?: { cursor?: string; expectedVolume: KubePodRef },
  ) =>
    invoke<KubeVolumeAttachments>("kube_volume_attachments", {
      scope,
      target,
      kind,
      ...next,
    }),
  kubeNodeDevices: (scope: KubeScope, target: KubePodRef) =>
    invoke<KubeNodeDevices>("kube_node_devices", { scope, target }),
  kubeSliceEndpoints: (scope: KubeScope, target: KubePodRef) =>
    invoke<KubePage<KubeEndpoint>>("kube_slice_endpoints", { scope, target }),
  kubeServiceEndpoints: (scope: KubeScope, target: KubePodRef) =>
    invoke<KubePage<KubeEndpoint>>("kube_service_endpoints", { scope, target }),
  kubePodUsage: (scope: KubeScope) => invoke<KubePodUsage[]>("kube_pod_usage", { scope }),
  kubePortForward: (
    scope: KubeScope,
    target: KubePodRef,
    localPort: number,
    remotePort: number,
    service = false,
    targetKind?: "pod" | "service" | "deployment",
  ) =>
    invoke<KubeForward>("kube_port_forward", {
      scope,
      target,
      localPort,
      remotePort,
      ...(service ? { service } : {}),
      ...(targetKind ? { targetKind } : {}),
    }),
  kubeArgoDiagnostics: (
    scope: KubeScope,
    target: KubePodRef,
    offset?: number,
    version?: string,
    remote?: KubeScope,
  ) =>
    invoke<KubeArgoDiagnostics>("kube_argo_diagnostics", {
      scope,
      target,
      offset,
      version,
      remote,
    }),
  kubeArgoBindAddress: (scope: KubeScope, target: KubePodRef, endpoint: string, remote?: KubeScope) =>
    invoke<void>("kube_argo_bind_address", { scope, target, endpoint, remote }),
  kubeArgoWebUi: (scope: KubeScope, application?: KubePodRef, selectedUid?: string, viaForward = false) =>
    invoke<KubeArgoWeb>("kube_argo_web_ui", { scope, application, selectedUid, viaForward }),
  kubeLogHistory: (
    scope: KubeScope,
    target: KubePodRef,
    container: string,
    previous: boolean,
    window: { since: string; before: string },
    expectedClusterUid?: string,
  ) =>
    invoke<KubeLogs>("kube_log_history", {
      scope,
      target,
      container,
      previous,
      window,
      ...(expectedClusterUid && { expectedClusterUid }),
    }),
  kubeExportLog: (filename: string, content: string) =>
    invoke<boolean>("kube_export_log", { filename, content }),
  kubeExportCsv: (filename: string, content: string) =>
    invoke<boolean>("kube_export_csv", { filename, content }),
  kubeFilterResources: (pattern: string, caseSensitive: boolean, rows: string[][]) =>
    invoke<number[]>("kube_filter_resources", { pattern, caseSensitive, rows }),
  kubePortForwards: () => invoke<KubeForward[]>("kube_port_forwards"),
  kubePortForwardActive: (id: number) => invoke<boolean>("kube_port_forward_active", { id }),
  kubePortForwardStop: (id: number) => invoke<void>("kube_port_forward_stop", { id }),
  kubePortForwardRestart: (id: number, localPort: number, remotePort: number) =>
    invoke<KubeForward>("kube_port_forward_restart", { id, localPort, remotePort }),
  kubePortForwardRemove: (id: number) => invoke<void>("kube_port_forward_remove", { id }),
  kubeDeployments: (scope: KubeScope, cursor?: string) =>
    invoke<KubePage<KubeDeployment>>("kube_deployments", { scope, ...(cursor ? { cursor } : {}) }),
  kubeDeploymentDetail: (scope: KubeScope, target: KubePodRef) =>
    invoke<KubeDeploymentDetail>("kube_deployment_detail", { scope, target }),
  kubeDeploymentYaml: (scope: KubeScope, target: KubePodRef) =>
    invoke<KubeDeploymentManifest>("kube_deployment_yaml", { scope, target }),
  kubeDeploymentRevisions: (scope: KubeScope, target: KubePodRef) =>
    invoke<KubeDeploymentRevision[]>("kube_deployment_revisions", { scope, target }),
  kubeDeploymentBatchPrepare: (scope: KubeScope, target: KubePodRef, replicas?: number) =>
    invoke<KubeDeploymentPreview>("kube_deployment_batch_prepare", { scope, target, replicas }),
  kubeDeploymentPrepare: (
    scope: KubeScope,
    target: KubePodRef,
    expected: string,
    action: KubeDeploymentAction,
  ) => invoke<KubeDeploymentPreview>("kube_deployment_prepare", { scope, target, expected, action }),
  kubeDeploymentCommit: (id: number) => invoke<KubeDeploymentDetail>("kube_deployment_commit", { id }),
  kubeControllerPods: (scope: KubeScope, target: KubePodRef, controller: KubeLogController) =>
    invoke<KubePage<KubePod>>("kube_controller_pods", { scope, target, controller }),
  kubeDeploymentPods: (scope: KubeScope, target: KubePodRef) =>
    invoke<KubePage<KubePod>>("kube_deployment_pods", { scope, target }),
  kubeNamespaceTopology: (scope: KubeScope) =>
    invoke<KubeNamespaceTopology>("kube_namespace_topology", { scope }),
  kubeHealthReport: (scope: KubeScope) => invoke<KubeClusterHealthReport>("kube_health_report", { scope }),
  kubeSecurityCenterReport: (scope: KubeScope) =>
    invoke<KubeSecurityCenterReport>("kube_security_center_report", { scope }),
  kubeSecurityScanImage: (image: string) =>
    invoke<KubeImageScanResult>("kube_security_scan_image", { image }),
  kubeConnectionProbe: (scope: KubeScope) =>
    invoke<KubeClusterConnectionState>("kube_connection_probe", { scope }),
  kubeConnectionHeartbeat: (scope: KubeScope) =>
    invoke<KubeClusterConnectionState>("kube_connection_heartbeat", { scope }),
  kubeCelInspectPolicy: (scope: KubeScope, name: string, mutating?: boolean) =>
    invoke<KubeCelPolicyInspection>("kube_cel_inspect_policy", {
      scope,
      name,
      ...(mutating ? { mutating } : {}),
    }),
  kubeCelDryRunYaml: (scope: KubeScope, yaml: string, namespace?: string) =>
    invoke<KubeCelDryRunResult>("kube_cel_dry_run_yaml", {
      scope,
      yaml,
      ...(namespace ? { namespace } : {}),
    }),
  kubeEvents: (scope: KubeScope, pod: KubePodRef) =>
    invoke<KubePage<KubeEvent>>("kube_events", { scope, pod }),
  kubeLogs: (scope: KubeScope, pod: KubePodRef, container: string, previous: boolean) =>
    invoke<KubeLogs>("kube_logs", { scope, pod, container, previous }),
  kubeBackendModeGet: () => invoke<KubeBackendStatus>("kube_backend_mode_get"),
  kubeBackendModeSet: (mode: "auto" | "cli_fallback") =>
    invoke<KubeBackendStatus>("kube_backend_mode_set", { mode }),
  kubePodDiagnoseContext: (scope: KubeScope, target: KubePodRef, container?: string) =>
    invoke<PodDiagnoseContext>("kube_pod_diagnose_context", {
      scope,
      target,
      ...(container ? { container } : {}),
    }),
  kubeResourceDiagnoseContext: (
    scope: KubeScope,
    params: { kind: string; name: string; uid: string; namespace: string; chainSummary?: string },
  ) =>
    invoke<KubePodDiagnoseContext>("kube_resource_diagnose_context", {
      scope,
      kind: params.kind,
      name: params.name,
      uid: params.uid,
      namespace: params.namespace,
      chainSummary: params.chainSummary,
    }),

  // Modularized domain IPC slices
  ...ipcHosts,
  ...ipcSftp,
  ...ipcTerminal,
  ...ipcDockerKube,
  ...ipcAiOps,
  ...ipcVault,
};

export type {
  ClientImportPreview,
  DiskMount,
  FileHandleLimits,
  GpuInfo,
  HostDetails,
  ImportedHost,
  ListeningPort,
  McpLogEntry,
  McpStatus,
  NetworkSocketStats,
  ProcessInfo,
  ScheduleActionKind,
  ScheduledJob,
  ScheduledJobInput,
  ScheduledJobRow,
  ScheduledRun,
  ScheduleKind,
  ScheduleNotifyPolicy,
  ScheduleTargetKind,
  TrayPrefs,
  WebhookChannel,
  WebhookChannelInput,
  WebhookKind,
} from "./ipcHosts";
export type { KubePdbImpact } from "./kube";
export type {
  CertInspection,
  ChatImage,
  ChatMessage,
  DockerImageLayer,
  DockerRunContainerArgs,
  DockerRuntimeInfo,
  HelmDiffPreview,
  HelmRepo,
  HostFileTransferMode,
  HostForwardX11Mode,
  KeyInspection,
  KnownHostsCaEntry,
  LlmUsageRecordInput,
  LlmUsageSummary,
  McpClientServer,
  McpClientServerInput,
  McpRemoteTool,
  McpToolCallOutput,
  MoshRoamEvent,
  PodFileEntry,
  PostmortemInput,
  Provider,
  ProviderInput,
  ProviderModelOption,
  ProviderModelsInput,
  ProviderProtocol,
  QuickConnectInput,
  RbacPermissionRow,
  RemoteAssistApprovalNotice,
  RemoteAssistApproveMode,
  RemoteAssistCreateInput,
  RemoteAssistDbAlias,
  RemoteAssistIdentity,
  RemoteAssistLocalRelayStatus,
  RemoteAssistNodeCallResult,
  RemoteAssistNodeInfo,
  RemoteAssistStateKind,
  RemoteAssistStatus,
  RemoteAssistToolInfo,
  RunbookInputVar,
  RunbookStep,
  RunbookStepKind,
  SftpTransportStatus,
  SshFidoTouchEvent,
  SshHostCa,
  SshHostCaInput,
  SshKeyFormat,
  StructuredRunbook,
  StructuredRunbookInput,
  UpdateChannel,
  VaultConflict,
  VaultMergeStrategy,
  VaultSyncBackend,
  VaultSyncConfig,
  VaultSyncConfigInput,
  VaultSyncSummary,
} from "./types";
