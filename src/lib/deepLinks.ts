/**
 * Universal `conch://` Deep-Link Protocol parser, builder, and UI dispatcher.
 *
 * Supported formats:
 * - `conch://app/resource?cluster=<id>&type=<plural>&namespace=<ns>&name=<name>`
 * - `conch://app/view?cluster=<id>&section=<section>`
 */

export const CONCH_DEEP_LINK_EVENT = "conch-universal-deep-link";

export interface ConchDeepLinkTarget {
  kind: "resource" | "view";
  cluster?: string;
  resourceType?: string;
  namespace?: string;
  name?: string;
  section?: string;
}

const PLURAL_TO_CONCH_VIEW: Record<string, string> = {
  pod: "pods",
  pods: "pods",
  po: "pods",
  deployment: "deployments",
  deployments: "deployments",
  deploy: "deployments",
  statefulset: "statefulSets",
  statefulsets: "statefulSets",
  sts: "statefulSets",
  daemonset: "daemonSets",
  daemonsets: "daemonSets",
  ds: "daemonSets",
  replicaset: "replicaSets",
  replicasets: "replicaSets",
  job: "jobs",
  jobs: "jobs",
  cronjob: "cronJobs",
  cronjobs: "cronJobs",
  node: "nodes",
  nodes: "nodes",
  no: "nodes",
  namespace: "namespaces",
  namespaces: "namespaces",
  ns: "namespaces",
  service: "services",
  services: "services",
  svc: "services",
  endpointslice: "endpointSlices",
  endpointslices: "endpointSlices",
  endpoints: "endpoints",
  ingress: "ingresses",
  ingresses: "ingresses",
  ing: "ingresses",
  networkpolicy: "networkPolicies",
  networkpolicies: "networkPolicies",
  configmap: "configMaps",
  configmaps: "configMaps",
  cm: "configMaps",
  secret: "secrets",
  secrets: "secrets",
  pvc: "persistentVolumeClaims",
  persistentvolumeclaim: "persistentVolumeClaims",
  persistentvolumeclaims: "persistentVolumeClaims",
  pv: "persistentVolumes",
  persistentvolume: "persistentVolumes",
  persistentvolumes: "persistentVolumes",
  storageclass: "storageClasses",
  storageclasses: "storageClasses",
  event: "events",
  events: "events",
  hpa: "horizontalPodAutoscalers",
  horizontalpodautoscaler: "horizontalPodAutoscalers",
  horizontalpodautoscalers: "horizontalPodAutoscalers",
  pdb: "podDisruptionBudgets",
  poddisruptionbudget: "podDisruptionBudgets",
  poddisruptionbudgets: "podDisruptionBudgets",
  serviceaccount: "serviceAccounts",
  serviceaccounts: "serviceAccounts",
  role: "roles",
  roles: "roles",
  clusterrole: "clusterRoles",
  clusterroles: "clusterRoles",
  rolebinding: "roleBindings",
  rolebindings: "roleBindings",
  clusterrolebinding: "clusterRoleBindings",
  clusterrolebindings: "clusterRoleBindings",
  gateway: "gateways",
  gateways: "gateways",
  httproute: "httpRoutes",
  httproutes: "httpRoutes",
  grpcroute: "grpcRoutes",
  grpcroutes: "grpcRoutes",
  tcproute: "tcpRoutes",
  tcproutes: "tcpRoutes",
  udproute: "udpRoutes",
  udproutes: "udpRoutes",
  tlsroute: "tlsRoutes",
  tlsroutes: "tlsRoutes",
  listenerset: "listenerSets",
  listenersets: "listenerSets",
  validatingadmissionpolicy: "validatingAdmissionPolicies",
  validatingadmissionpolicies: "validatingAdmissionPolicies",
  mutatingadmissionpolicy: "mutatingAdmissionPolicies",
  mutatingadmissionpolicies: "mutatingAdmissionPolicies",
  helmrelease: "helmReleases",
  helmreleases: "helmReleases",
  crd: "customDefinitions",
  customresourcedefinitions: "customDefinitions",
};

export function mapDeepLinkTypeToKubeView(rawType: string): string {
  const key = rawType.trim().toLowerCase();
  return PLURAL_TO_CONCH_VIEW[key] ?? rawType.trim();
}

export function buildKubeResourceDeepLink(params: {
  cluster: string;
  type: string;
  namespace?: string;
  name: string;
}): string {
  const q = new URLSearchParams();
  q.set("cluster", params.cluster);
  q.set("type", params.type.toLowerCase());
  if (params.namespace && params.namespace.trim()) {
    q.set("namespace", params.namespace.trim());
  }
  q.set("name", params.name);
  return `conch://app/resource?${q.toString()}`;
}

export function buildKubeViewDeepLink(params: { cluster?: string; section: string; name?: string }): string {
  const q = new URLSearchParams();
  if (params.cluster && params.cluster.trim()) {
    q.set("cluster", params.cluster.trim());
  }
  q.set("section", params.section);
  if (params.name && params.name.trim()) {
    q.set("name", params.name.trim());
  }
  return `conch://app/view?${q.toString()}`;
}

export function buildSchedulerDeepLink(jobId?: string): string {
  const q = new URLSearchParams();
  q.set("section", "scheduler");
  if (jobId && jobId.trim()) q.set("jobId", jobId.trim());
  return `conch://app/view?${q.toString()}`;
}

export function buildAutopilotDeepLink(title?: string): string {
  const q = new URLSearchParams();
  q.set("section", "autopilot");
  if (title && title.trim()) q.set("name", title.trim());
  return `conch://app/view?${q.toString()}`;
}

export function parseConchDeepLink(href: string | undefined | null): ConchDeepLinkTarget | null {
  if (!href || !href.startsWith("conch://")) return null;
  try {
    const url = new URL(href);
    if (url.protocol !== "conch:" || url.hostname !== "app") return null;
    if (url.pathname === "/resource") {
      const cluster = url.searchParams.get("cluster")?.trim() ?? "";
      const resourceType = (url.searchParams.get("type") ?? url.searchParams.get("kind") ?? "").trim();
      const name = url.searchParams.get("name")?.trim() ?? "";
      const namespace = url.searchParams.get("namespace")?.trim() || undefined;
      if (!cluster || !resourceType || !name) return null;
      return { kind: "resource", cluster, resourceType, namespace, name };
    }
    if (url.pathname === "/view") {
      const section = url.searchParams.get("section")?.trim() ?? "";
      const cluster = url.searchParams.get("cluster")?.trim() || undefined;
      const name = (url.searchParams.get("name") ?? url.searchParams.get("jobId"))?.trim() || undefined;
      if (!section) return null;
      return { kind: "view", cluster, section, name };
    }
  } catch {
    return null;
  }
  return null;
}

let pendingDeepLink: ConchDeepLinkTarget | null = null;

export function dispatchConchDeepLink(target: ConchDeepLinkTarget): void {
  pendingDeepLink = target;
  window.dispatchEvent(new CustomEvent<ConchDeepLinkTarget>(CONCH_DEEP_LINK_EVENT, { detail: target }));
}

export function consumePendingConchDeepLink(): ConchDeepLinkTarget | null {
  const next = pendingDeepLink;
  pendingDeepLink = null;
  return next;
}
