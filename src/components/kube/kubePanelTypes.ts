import type { RefObject } from "react";
import {
  Anchor,
  Box,
  Cable,
  Coins,
  Cpu,
  Gauge,
  Database,
  GitBranch,
  Layers3,
  LayoutDashboard,
  Network,
  Puzzle,
  Settings2,
  Shield,
} from "lucide-react";
import { ipc } from "../../lib/ipc";
import { readClusterDisplayName } from "../../lib/kubeClusterPrefs";
import {
  aksCloudNames,
  kubeFluxImageViews,
  kubeFluxNotificationViews,
  kubeFluxSourceViews,
  kubeFluxViews,
} from "../../lib/kube";
import type {
  AksProfile,
  KubeCloudConnection,
  KubeClusterProbe,
  KubeContext,
  KubeContextInventory,
  KubeDeployment,
  KubeDeploymentDetail,
  KubeLogController,
  KubeLogPod,
  KubePod,
  KubePodRef,
  KubeResourceKind,
  KubeScope,
  KubeTrackedRollout,
} from "../../lib/kube";
import type {
  KubeLogArchive,
  KubeLogTransfer,
  KubeNodeShellTransfer,
  KubeSavedToolSource,
  KubeTerminalHandoff,
  KubeWindowReturn,
  KubeWorkspaceLink,
  RolloutTracking,
  SavedCluster,
  SharedLogTime,
  ViewTab as WorkspaceTab,
} from "../../lib/kubeWorkspace";
import { cloudNames } from "./KubernetesCloudConnect";
import type { CrdEcosystemId } from "../../lib/kubeCrdEcosystem";
import type { WorkloadView } from "./KubernetesOverview";
import { isKubeResource, kubeResourceViews } from "./KubernetesResourceTable";
import type { useSharedLogTime } from "./KubernetesSharedLogTime";
import { podToolNames, type PodTool } from "./KubernetesToolDock";
import type { ToolWorkspace } from "./KubernetesToolWorkspace";
import type { PodAction, ResourceAction } from "./KubernetesObjectActions";
import { workloadKinds } from "./KubernetesWorkloads";

export const logControllers: Partial<Record<KubeResourceKind, KubeLogController>> = {
  statefulSets: "statefulSet",
  daemonSets: "daemonSet",
  replicaSets: "replicaSet",
  replicationControllers: "replicationController",
  jobs: "job",
  cronJobs: "cronJob",
};

export const logControllerKinds = Object.values(logControllers);

export const resourceField = "min-w-0 rounded border border-edge bg-raised px-3 py-2 text-xs";

export const podSearchFields = (pod: KubePod) => [
  pod.name,
  pod.namespace,
  pod.node,
  pod.owner,
  pod.phase,
  pod.reason,
  ...pod.containers.flatMap((container) => [container.name, container.reason]),
];

export const deploymentSearchFields = (deployment: KubeDeployment) => [
  deployment.name,
  deployment.namespace,
  deployment.status,
  deployment.reason,
  deployment.message,
];

export type Resource =
  | "overview"
  | "workloads"
  | "argoOverview"
  | "autoscalingOverview"
  | "devicesOverview"
  | "fluxOverview"
  | "cost"
  | "forwards"
  | WorkloadView
  | KubeResourceKind;

export const views = [
  { id: "overview", label: "概览", icon: LayoutDashboard },
  { id: "forwards", label: "端口转发", icon: Cable },
  { id: "cost", label: "成本监控", icon: Coins },
  { id: "workloads", label: "工作负载概览", icon: LayoutDashboard },
  { id: "argoOverview", label: "Argo CD 概览", icon: LayoutDashboard },
  { id: "autoscalingOverview", label: "自动伸缩总览", icon: Gauge },
  { id: "devicesOverview", label: "设备资源总览", icon: Cpu },
  { id: "fluxOverview", label: "Flux 概览", icon: GitBranch },
  { id: "pods", label: "Pods", icon: Box },
  { id: "deployments", label: "Deployments", icon: Layers3 },
] as const;

export const resourceGroups = [
  {
    id: "autoscaling",
    label: "自动伸缩",
    icon: Gauge,
    children: [
      "horizontalPodAutoscalers",
      "verticalPodAutoscalers",
      "kedaScaledObjects",
      "kedaScaledJobs",
      "kedaTriggerAuthentications",
      "kedaClusterTriggerAuthentications",
      "karpenterNodePools",
      "karpenterNodeClasses",
      "karpenterNodeClaims",
    ],
  },
  {
    id: "config",
    label: "配置",
    icon: Settings2,
    children: [
      "configMaps",
      "secrets",
      "externalSecrets",
      "podTemplates",
      "resourceQuotas",
      "limitRanges",
      "leases",
      "controllerRevisions",
      "priorityClasses",
      "runtimeClasses",
      "mutatingWebhookConfigurations",
      "validatingWebhookConfigurations",
      "validatingAdmissionPolicies",
      "validatingAdmissionPolicyBindings",
      "mutatingAdmissionPolicies",
      "mutatingAdmissionPolicyBindings",
    ],
  },
  {
    id: "network",
    label: "网络",
    icon: Network,
    children: [
      "services",
      "endpointSlices",
      "endpoints",
      "ingresses",
      "ingressClasses",
      "networkPolicies",
      "gatewayClasses",
      "gateways",
      "httpRoutes",
      "grpcRoutes",
      "tcpRoutes",
      "udpRoutes",
      "tlsRoutes",
      "listenerSets",
      "referenceGrants",
      "backendTlsPolicies",
    ],
  },
  {
    id: "storage",
    label: "存储",
    icon: Database,
    children: [
      "persistentVolumeClaims",
      "persistentVolumes",
      "storageClasses",
      "volumeAttachments",
      "csiDrivers",
      "csiNodes",
    ],
  },
  {
    id: "devices",
    label: "设备资源",
    icon: Cpu,
    children: ["resourceClaims", "resourceClaimTemplates", "deviceClasses", "resourceSlices"],
  },
  { id: "helm", label: "Helm", icon: Anchor, children: ["helmCharts", "helmReleases"] },
  {
    id: "rbac",
    label: "访问控制",
    icon: Shield,
    children: ["serviceAccounts", "clusterRoles", "roles", "clusterRoleBindings", "roleBindings"],
  },
  {
    id: "gitops",
    label: "GitOps",
    icon: GitBranch,
    children: [
      "argoApplications",
      "argoApplicationSets",
      "argoProjects",
      "argoRepositories",
      "argoClusters",
      "argoRollouts",
      "argoAnalysisRuns",
      "argoAnalysisTemplates",
      "argoClusterAnalysisTemplates",
      "argoExperiments",
      "fluxKustomizations",
      "fluxHelmReleases",
      ...Object.values(kubeFluxSourceViews),
    ],
  },
  { id: "custom", label: "自定义资源", icon: Puzzle, children: ["customDefinitions"] },
] as const;

export const fluxExtraGroups = [
  { label: "镜像自动化", kinds: Object.values(kubeFluxImageViews) },
  { label: "通知", kinds: Object.values(kubeFluxNotificationViews) },
];

export const commandViews: Resource[] = Array.from(
  new Set<Resource>([
    "pods",
    "deployments",
    "events",
    "namespaces",
    "overview",
    "workloads",
    "argoOverview",
    "fluxOverview",
    "autoscalingOverview",
    "devicesOverview",
    "nodes",
    ...fluxExtraGroups.flatMap((group) => group.kinds),
    ...workloadKinds,
    ...resourceGroups.flatMap((group) => [...group.children]),
    "forwards",
    "vulnerabilityReports",
    "cost",
  ]),
);

export const resourceKindByApiKind: Record<string, KubeResourceKind> = {
  Node: "nodes",
  Service: "services",
  EndpointSlice: "endpointSlices",
  Endpoints: "endpoints",
  Ingress: "ingresses",
  IngressClass: "ingressClasses",
  ConfigMap: "configMaps",
  PodTemplate: "podTemplates",
  PriorityClass: "priorityClasses",
  RuntimeClass: "runtimeClasses",
  Lease: "leases",
  ControllerRevision: "controllerRevisions",
  MutatingWebhookConfiguration: "mutatingWebhookConfigurations",
  ValidatingWebhookConfiguration: "validatingWebhookConfigurations",
  ValidatingAdmissionPolicy: "validatingAdmissionPolicies",
  ValidatingAdmissionPolicyBinding: "validatingAdmissionPolicyBindings",
  MutatingAdmissionPolicy: "mutatingAdmissionPolicies",
  MutatingAdmissionPolicyBinding: "mutatingAdmissionPolicyBindings",
  PersistentVolumeClaim: "persistentVolumeClaims",
  PersistentVolume: "persistentVolumes",
  StorageClass: "storageClasses",
  VolumeAttachment: "volumeAttachments",
  CSIDriver: "csiDrivers",
  CSINode: "csiNodes",
  NetworkPolicy: "networkPolicies",
  GatewayClass: "gatewayClasses",
  Gateway: "gateways",
  HTTPRoute: "httpRoutes",
  Rollout: "argoRollouts",
  AnalysisRun: "argoAnalysisRuns",
  ArgoApplication: "argoApplications",
  GRPCRoute: "grpcRoutes",
  TCPRoute: "tcpRoutes",
  UDPRoute: "udpRoutes",
  TLSRoute: "tlsRoutes",
  ListenerSet: "listenerSets",
  ReferenceGrant: "referenceGrants",
  BackendTLSPolicy: "backendTlsPolicies",
  ApplicationSet: "argoApplicationSets",
  AppProject: "argoProjects",
  AnalysisTemplate: "argoAnalysisTemplates",
  ClusterAnalysisTemplate: "argoClusterAnalysisTemplates",
  Experiment: "argoExperiments",
  ResourceClaim: "resourceClaims",
  ResourceClaimTemplate: "resourceClaimTemplates",
  DeviceClass: "deviceClasses",
  ExternalSecret: "externalSecrets",
  ResourceSlice: "resourceSlices",
  StatefulSet: "statefulSets",
  DaemonSet: "daemonSets",
  ReplicaSet: "replicaSets",
  ReplicationController: "replicationControllers",
  Job: "jobs",
  CronJob: "cronJobs",
  TriggerAuthentication: "kedaTriggerAuthentications",
  ClusterTriggerAuthentication: "kedaClusterTriggerAuthentications",
  ScaledObject: "kedaScaledObjects",
  ScaledJob: "kedaScaledJobs",
  NodePool: "karpenterNodePools",
  NodeClass: "karpenterNodeClasses",
  KarpenterNodeClass: "karpenterNodeClasses",
  EC2NodeClass: "karpenterNodeClasses",
  AKSNodeClass: "karpenterNodeClasses",
  GCENodeClass: "karpenterNodeClasses",
  ECSNodeClass: "karpenterNodeClasses",
  NodeClaim: "karpenterNodeClaims",
  HorizontalPodAutoscaler: "horizontalPodAutoscalers",
  VerticalPodAutoscaler: "verticalPodAutoscalers",
  PodDisruptionBudget: "podDisruptionBudgets",
  ...kubeFluxViews,
};

export type Cluster = KubeContext & { profile?: AksProfile; cloud?: KubeCloudConnection };

export const clusterKey = (item: Cluster) =>
  item.cloud?.id ??
  (item.profile ? `aks:${item.profile.id}` : JSON.stringify([item.sourceId ?? "local", item.name]));

export const teamClusterKey = (item: Cluster) => JSON.stringify([clusterKey(item), item.connectionId]);

export const clusterScope = (item: Cluster, namespace: string): KubeScope => {
  const cloud = item.cloud?.id ?? item.profile?.id;
  const profile = cloud ?? item.sourceId;
  return {
    context: cloud ?? item.name,
    namespace,
    ...(profile ? { profile } : {}),
    ...(item.connectionId ? { connectionId: item.connectionId } : {}),
  };
};

export const aksContext = (profile: AksProfile): Cluster => ({
  name: profile.cluster.name,
  namespace: "default",
  profile,
  connectionId: profile.connectionId,
});

export const cloudContext = (cloud: KubeCloudConnection): Cluster => ({
  name: cloud.cluster.name,
  namespace: "default",
  cloud,
  connectionId: cloud.connectionId,
});

export const clusterSource = (item: Cluster) =>
  item.source ??
  (item.cloud ? cloudNames[item.cloud.cluster.provider] : item.profile ? "Azure AKS" : "默认 kubeconfig");

export const cloudLocation = (item: Cluster) =>
  item.cloud
    ? [
        item.cloud.cluster.location,
        item.cloud.cluster.account,
        item.cloud.cluster.provider === "gke"
          ? (item.cloud.cluster.googleAccount ?? "gcloud 当前账号")
          : undefined,
      ]
        .filter(Boolean)
        .join(" · ")
    : item.profile
      ? [
          item.profile.cluster.cloud && aksCloudNames[item.profile.cluster.cloud],
          item.profile.cluster.resourceGroup,
          item.profile.cluster.subscription.slice(0, 8),
          item.profile.cluster.principal && `服务主体 ${item.profile.cluster.principal.slice(0, 8)}`,
        ]
          .filter(Boolean)
          .join(" · ")
      : "";

export const clusterQualifier = (item: Cluster) =>
  [clusterSource(item), cloudLocation(item)].filter(Boolean).join(" · ");

export const clusterDisplayName = (item: Cluster): string =>
  readClusterDisplayName(clusterScope(item, "")) || item.name;

export const clusterLabel = (item: Cluster) => `${clusterDisplayName(item)} · ${clusterQualifier(item)}`;

export interface MissingKubeExtensionInfo {
  extension: string;
  crd: string;
}

const MISSING_CRD_PATTERN =
  /the server could not find the requested resource|crds?\s+not\s+installed|no matches for kind|could not find the requested resource/i;

export function classifyMissingKubeExtension(
  error: string,
  resource?: string,
): MissingKubeExtensionInfo | null {
  if (!error || !MISSING_CRD_PATTERN.test(error)) return null;
  const r = resource ?? "";
  if (
    r === "karpenterNodePools" ||
    r === "karpenterNodeClasses" ||
    r === "karpenterNodeClaims" ||
    /karpenter|nodeclass|nodepool|nodeclaim/i.test(error)
  ) {
    const crd =
      r === "karpenterNodeClasses"
        ? "NodeClasses"
        : r === "karpenterNodePools"
          ? "NodePools"
          : r === "karpenterNodeClaims"
            ? "NodeClaims"
            : "Karpenter";
    return { extension: "Karpenter", crd };
  }
  if (
    r === "kedaScaledObjects" ||
    r === "kedaScaledJobs" ||
    r === "kedaTriggerAuthentications" ||
    r === "kedaClusterTriggerAuthentications" ||
    /keda|scaledobject|scaledjob|triggerauthentication/i.test(error)
  ) {
    const crd =
      r === "kedaScaledObjects"
        ? "ScaledObjects"
        : r === "kedaScaledJobs"
          ? "ScaledJobs"
          : r === "kedaTriggerAuthentications"
            ? "TriggerAuthentications"
            : r === "kedaClusterTriggerAuthentications"
              ? "ClusterTriggerAuthentications"
              : "KEDA";
    return { extension: "KEDA", crd };
  }
  if (r === "verticalPodAutoscalers" || /verticalpodautoscaler|\bvpa\b/i.test(error)) {
    return { extension: "VPA", crd: "VerticalPodAutoscalers" };
  }
  if (
    r === "deviceClasses" ||
    r === "resourceClaims" ||
    r === "resourceClaimTemplates" ||
    r === "resourceSlices" ||
    /resource\.k8s\.io|deviceclass|resourceslice/i.test(error)
  ) {
    return { extension: "DRA (Dynamic Resource Allocation)", crd: r || "DRA" };
  }
  if (
    r === "gateways" ||
    r === "httpRoutes" ||
    r === "gatewayClasses" ||
    /gateway\.networking\.k8s\.io/i.test(error)
  ) {
    return { extension: "Gateway API", crd: r || "Gateway" };
  }
  if (r.startsWith("argo") || /argoproj\.io/i.test(error)) {
    return { extension: "Argo", crd: r || "Argo" };
  }
  if (r.startsWith("flux") || /toolkit\.fluxcd\.io/i.test(error)) {
    return { extension: "Flux", crd: r || "Flux" };
  }
  if (r === "vulnerabilityReports" || /aquasecurity\.github\.io|trivy/i.test(error)) {
    return { extension: "Trivy Operator", crd: "VulnerabilityReports" };
  }
  return { extension: "CRD", crd: r || "CRD" };
}

export const readSources = () =>
  Promise.allSettled([ipc.kubeContexts(), ipc.aksProfiles(), ipc.kubeCloudConnections()]);

export type Favorite = { key: string; label: string; connectionId?: string };

export const favoritesKey = "conch.kube.favorites.v1";

export function readFavorites(): Favorite[] {
  try {
    const saved: unknown = JSON.parse(localStorage.getItem(favoritesKey) ?? "[]");
    if (Array.isArray(saved)) {
      return saved.filter(
        (item): item is Favorite =>
          typeof item?.key === "string" &&
          typeof item.label === "string" &&
          (item.connectionId === undefined || typeof item.connectionId === "string"),
      );
    }
  } catch {
    /* An unreadable preference can be recreated. */
  }
  return [];
}

export type DockInput = { scope: KubeScope; around?: string } & (
  | { pod: KubePod; tool: PodTool; shell?: string }
  | { node: KubePodRef; tool: "nodeShell"; nodeShell?: KubeNodeShellTransfer; initialImage?: string }
  | {
      workload: KubePodRef;
      controller?: KubeLogController;
      tool: "workloadLogs";
      archive?: KubeLogArchive;
      selection?: KubeLogPod[];
      expectedClusterUid?: string;
      comparison?: { clusterUid: string; key: string; label: string; checking: boolean; error?: string };
    }
);

export type PendingDock = {
  tool: "restore";
  restore: KubeSavedToolSource;
  target: KubePodRef;
  scope: KubeScope;
  around?: string;
};

export type Dock = (DockInput | PendingDock) & {
  id: string;
  clusterName: string;
  connectionId?: string;
  initialView?: KubeLogTransfer["view"];
  launchTime?: SharedLogTime;
  handoff?: KubeTerminalHandoff;
};

export type ToolTabs = { docks: Dock[]; active: string; pinned: string; compactOpen: boolean };

export const dockTarget = (dock: DockInput | PendingDock) =>
  "pod" in dock ? dock.pod : "node" in dock ? dock.node : "restore" in dock ? dock.target : dock.workload;

export const dockTargetLabel = (dock: DockInput | PendingDock) =>
  "selection" in dock && dock.selection && dock.selection.length > 1
    ? `${dock.selection.length} 个 Pod`
    : dockTarget(dock).name;

export const sameConnection = (first: KubeScope, second: KubeScope) =>
  first.context === second.context &&
  first.profile === second.profile &&
  first.connectionId === second.connectionId;

export function dockName(dock: DockInput | PendingDock): string {
  if (dock.tool === "restore") {
    const source = dock.restore;
    return "log" in source
      ? source.log.tool === "logs"
        ? "实时日志"
        : "聚合日志"
      : source.tool === "nodeShell"
        ? "节点 Shell"
        : podToolNames[source.tool];
  }
  if (dock.tool === "nodeShell") return "节点 Shell";
  if ("archive" in dock && dock.archive) return "实例归档";
  if ("selection" in dock && dock.selection) return "聚合日志";
  if (dock.around) return `时段日志 ${new Date(dock.around).toLocaleTimeString()}`;
  if ("pod" in dock) return podToolNames[dock.tool];
  return dock.controller ? "Pod 日志" : "副本日志";
}

export type ViewTab = WorkspaceTab<Resource>;

export type YamlEditor = { tabId: string; scope: KubeScope; clusterName: string } & (
  | {
      type: "deployment";
      row: KubeDeployment;
      detail?: KubeDeploymentDetail;
      onResult: (next: KubeDeploymentDetail) => void;
    }
  | { type: "deploymentDelete"; row: KubeDeployment }
  | {
      type: "object";
      mode?: ResourceAction;
      kind: KubeResourceKind;
      row: KubePodRef & { resourceVersion?: string };
      analysisRun?: KubePodRef;
      tracked?: KubeTrackedRollout;
    }
  | { type: "pod"; mode: PodAction; row: KubePod }
);

export function resourceLabel(resource: Resource) {
  return isKubeResource(resource)
    ? kubeResourceViews[resource].label
    : views.find((view) => view.id === resource)!.label;
}

export function resourceIcon(resource: Resource) {
  return isKubeResource(resource)
    ? kubeResourceViews[resource].icon
    : (views.find((view) => view.id === resource)?.icon ?? Box);
}

export function isView(view: string): view is Resource {
  return isKubeResource(view) || views.some((candidate) => candidate.id === view);
}

export const canBatchPod = (pod: KubePod) => !!pod.namespace && pod.phase !== "Terminating";

export type DraggedResource = { cluster: Cluster; tab: ViewTab; group: string };

export type ResourceGroup = {
  navigate: (resource: Resource, preview: boolean) => void;
  setCrdEcosystem: (eco: CrdEcosystemId | "all") => void;
  connect: (cluster: Cluster, reconnect: boolean) => void;
  connectionId: (key: string) => string | undefined;
  read: (id: string, key: string) => DraggedResource | undefined;
  accept: (source: DraggedResource) => void;
  remove: (id: string, key: string) => void;
  readTool: (id: string) => DraggedResource | undefined;
  acceptTool: (id: string) => void;
  restoreTool: (id: string) => void;
};

export type ClusterTool =
  | "settings"
  | "access"
  | "rbac"
  | "topology"
  | "netpol"
  | "addons"
  | "health"
  | "security"
  | "applications"
  | "diff"
  | "alerts"
  | "share"
  | `ext:${string}:${string}`
  | null;

export type ClusterProbeState =
  | (KubeClusterProbe & { pending?: boolean })
  | {
      pending: true;
      reachable?: boolean;
      version?: string;
      latencyMs?: number;
      error?: string;
    };

export interface KubernetesPanelProps {
  pane?: {
    cluster?: Cluster;
    saved?: SavedCluster<Resource>;
    tab: ViewTab;
    tabs?: ViewTab[];
    clusters?: SavedCluster<Resource>[];
    label?: string;
    inventory?: KubeContextInventory;
    sourcesReady: boolean;
    latest?: Cluster;
    connections?: Cluster[];
  };
  onClosePane?: () => void;
  onEditingChange?: (editing: boolean) => void;
  windowSnapshot?: string;
  onPaneState?: (state: SavedCluster<Resource>, clusters: SavedCluster<Resource>[]) => void;
  onGroupOpen?: (cluster: Cluster, tab: ViewTab, after?: string) => boolean;
  groupDrag?: RefObject<DraggedResource | undefined>;
  groupId?: string;
  groupOrder?: string[];
  groupHandles?: RefObject<Map<string, ResourceGroup>>;
  groupLocked?: boolean;
  onGroupTransfer?: (source: DraggedResource, destination: string, copy?: boolean) => void;
  sharedTools?: ToolWorkspace;
  onToolTransfer?: (id: string, target?: string) => void;
  incoming?: KubeWindowReturn;
  onReturnDone?: (id: string) => void;
  workspaceLink?: KubeWorkspaceLink;
  onWorkspaceLinkReceived?: () => void;
  inheritedLogTime?: ReturnType<typeof useSharedLogTime>;
  onTrackInParent?: (entry: RolloutTracking) => void;
  onCrdEcosystemChange?: (eco: CrdEcosystemId | "all") => void;
  visible?: boolean;
}
