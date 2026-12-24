import { invoke } from "@tauri-apps/api/core";
import type { KubePodRef, KubeScope } from "./kube";

export interface DiscoveredEndpoint {
  id: string;
  category: "database" | "mq" | "http" | "obs" | "registry" | string;
  protocol: string;
  sourceKey: string;
  host: string;
  port: number;
  inClusterService?: string | null;
  inClusterNamespace?: string | null;
  sanitizedTarget: string;
  destination: "database" | "infra" | string;
  infraTab?: "http" | "mq" | "obs" | "registry" | null;
}

export interface PodEndpointsReport {
  targetKind: string;
  targetName: string;
  namespace: string;
  endpoints: DiscoveredEndpoint[];
  inspectedConfigmaps: string[];
}

export interface RemediationProposal {
  id: string;
  title: string;
  diagnosis: string;
  risk: "low" | "medium" | "high" | string;
  targetKind: string;
  targetName: string;
  namespace: string;
  patchType: "strategic" | "merge" | string;
  patchJson: string;
  beforeYaml: string;
  afterYaml: string;
  diffPreview: string;
}

export interface RemediationPlan {
  targetKind: string;
  targetName: string;
  namespace: string;
  statusSummary: string;
  proposals: RemediationProposal[];
  aiPrompt: string;
}

export interface RemediationDryRunResult {
  passed: boolean;
  message: string;
  validatedYaml?: string | null;
}

export interface NetPolSimPodItem {
  name: string;
  namespace: string;
  ip: string;
  labels: Record<string, string>;
}

export interface NetPolSimMatchedPolicy {
  name: string;
  namespace: string;
  direction: "egress" | "ingress" | string;
  effect: "allow" | "deny" | string;
  reason: string;
}

export interface NetPolSimRequest {
  sourceKind: "pod" | "cidr";
  sourceNamespace?: string;
  sourcePod?: string;
  sourceIp?: string;
  destNamespace: string;
  destPod: string;
  port: number;
  protocol: "TCP" | "UDP" | "SCTP";
}

export interface NetPolSimResult {
  verdict: "ALLOW" | "DENY_EGRESS" | "DENY_INGRESS" | "DENY_BOTH" | string;
  egressAllowed: boolean;
  ingressAllowed: boolean;
  egressIsolated: boolean;
  ingressIsolated: boolean;
  summary: string;
  policies: NetPolSimMatchedPolicy[];
  suggestedAllowYaml?: string | null;
}

export interface MultiClusterSearchScope {
  clusterKey: string;
  clusterLabel: string;
  scope: KubeScope;
}

export interface MultiClusterSearchHit {
  clusterKey: string;
  clusterLabel: string;
  uid: string;
  name: string;
  namespace: string;
  resourceKey: string;
  kindLabel: string;
  category: string;
  labels: string[];
  createdAt: string;
  score: number;
}

export interface MultiClusterSearchResponse {
  hits: MultiClusterSearchHit[];
  totalClusters: number;
  succeededClusters: number;
  failedClusters: string[];
  totalIndexed: number;
  totalMatched: number;
  elapsedMs: number;
}

export interface ArtifactHubChartItem {
  packageId: string;
  name: string;
  normalizedName: string;
  version: string;
  appVersion: string;
  description: string;
  repoName: string;
  repoUrl: string;
  official: boolean;
  verifiedPublisher: boolean;
  cncf: boolean;
  stars: number;
  securityAlerts: number;
}

export interface ClusterAddonStatus {
  id: string;
  name: string;
  description: string;
  repoName: string;
  repoUrl: string;
  chartRef: string;
  releaseName: string;
  namespace: string;
  installed: boolean;
  detectedReason: string;
}

export const clusterOperationsIpc = {
  podDiscoverEndpoints: (scope: KubeScope, kind: "pod" | "deployment", target: KubePodRef) =>
    invoke<PodEndpointsReport>("kube_pod_discover_endpoints", { scope, kind, target }),

  remediationAnalyze: (scope: KubeScope, kind: "pod" | "deployment", target: KubePodRef) =>
    invoke<RemediationPlan>("kube_remediation_analyze", { scope, kind, target }),

  remediationDryRun: (scope: KubeScope, proposal: RemediationProposal) =>
    invoke<RemediationDryRunResult>("kube_remediation_dry_run", { scope, proposal }),

  remediationApply: (scope: KubeScope, proposal: RemediationProposal) =>
    invoke<string>("kube_remediation_apply", { scope, proposal }),

  netpolSimListPods: (scope: KubeScope) => invoke<NetPolSimPodItem[]>("kube_netpol_sim_list_pods", { scope }),

  netpolSimulate: (scope: KubeScope, request: NetPolSimRequest) =>
    invoke<NetPolSimResult>("kube_netpol_simulate", { scope, request }),

  multiClusterSearch: (
    clusters: MultiClusterSearchScope[],
    query: string,
    category: string,
    limit = 80,
    refresh = false,
  ) =>
    invoke<MultiClusterSearchResponse>("kube_multi_cluster_search", {
      clusters,
      query,
      category,
      limit,
      refresh,
    }),

  artifactHubSearch: (query: string, limit = 24) =>
    invoke<ArtifactHubChartItem[]>("kube_artifacthub_search", { query, limit }),

  clusterAddonsStatus: (scope: KubeScope) =>
    invoke<ClusterAddonStatus[]>("kube_cluster_addons_status", { scope }),

  clusterAddonInstall: (scope: KubeScope, addonId: string, dryRun: boolean) =>
    invoke<string>("kube_cluster_addon_install", { scope, addonId, dryRun }),

  extensionsInstallUrl: (manifestUrl: string) =>
    invoke<import("./workspaceToolsIpc").ExtensionsOverview>("extensions_install_url", { manifestUrl }),
};
