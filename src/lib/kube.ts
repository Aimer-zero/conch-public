export interface KubeScope {
  context: string;
  namespace: string;
  profile?: string;
  connectionId?: string;
}
export interface KubeContext {
  name: string;
  namespace: string;
  source?: string;
  sourceId?: string;
  connectionId?: string;
  duplicateOf?: string;
  server?: string;
}
export interface KubeContextInventory {
  contexts: KubeContext[];
  files: { id: string; name: string }[];
  folders?: { id: string; name: string }[];
  homeDiscovery: boolean;
  errors: string[];
}
export interface AksSubscription {
  id: string;
  name: string;
  tenantId: string;
  tenantName?: string;
}
export const aksCloudNames = {
  public: "Azure 公共云",
  china: "Azure 中国云",
  "us-government": "Azure 美国政府云",
};
export type AksCloud = keyof typeof aksCloudNames;
export interface AksPrincipalIdentity {
  tenantId: string;
  clientId: string;
}
export interface AksCluster {
  name: string;
  resourceGroup: string;
  subscription: string;
  tenant?: string;
  cloud?: AksCloud;
  principal?: string;
}
export interface AksProfile {
  id: string;
  cluster: AksCluster;
  connectionId?: string;
}
export interface KubePodRef {
  name: string;
  uid: string;
}
export interface KubeContainer {
  name: string;
  kind: "app" | "init" | "ephemeral";
  ready: boolean;
  restarts: number | null;
  state: "waiting" | "running" | "terminated" | "unknown";
  reason: string;
  stdin?: boolean;
  tty?: boolean;
}
export interface KubePod extends KubePodRef {
  namespace: string;
  phase: string;
  node: string;
  owner: string;
  containers: KubeContainer[];
  createdAt: string;
  qos: string;
  reason: string;
  ownerUid: string;
  volumeClaims?: { name: string; ephemeral: boolean }[];
  argoTracking?: string;
  argoLabelHint?: string;
}
const podRestartWarning = 5;
const criticalContainerReasons = new Set([
  "CrashLoopBackOff",
  "ImagePullBackOff",
  "ErrImagePull",
  "CreateContainerConfigError",
  "OOMKilled",
]);

export function podStats(pod: KubePod) {
  const app = pod.containers.filter((container) => container.kind === "app");
  const ready = app.filter((container) => container.ready).length;
  const running = pod.phase === "Running" && app.length > 0 && ready === app.length;
  // 列表保留全部容器的历史次数。告警与健康巡检一致，只累计应用容器的重启。
  const restarts = pod.containers.reduce((sum, container) => sum + (container.restarts ?? 0), 0);
  const highRestarts =
    app.reduce((sum, container) => sum + (container.restarts ?? 0), 0) >= podRestartWarning;
  const problems = pod.containers.filter(
    (container) =>
      container.kind !== "ephemeral" &&
      !container.ready &&
      container.reason &&
      container.reason !== "Completed",
  );
  const critical = problems.find((container) => criticalContainerReasons.has(container.reason));
  const reason = critical?.reason || pod.reason || problems[0]?.reason;
  const failed = pod.phase === "Failed" || !!critical || criticalContainerReasons.has(pod.reason);
  const attention = pod.phase !== "Succeeded" && (failed || !running || highRestarts);
  const severity: "normal" | "critical" | "warning" = !attention ? "normal" : failed ? "critical" : "warning";
  return { ready, total: app.length, restarts, running, highRestarts, attention, severity, reason };
}

export interface KubePodInspection {
  properties: [string, string][];
  priorityClass?: string;
  runtimeClass?: string;
  schedulingCondition?: {
    status: string;
    reason: string;
    message: string;
  };
  karpenterNodePool?: string;
  labels?: [string, string][];
  annotations?: string[];
  claims?: string[];
  deviceClaims?: { name: string; claim: string; template: string; containers: string[] }[];
  containers: {
    name: string;
    properties: [string, string][];
    ports: { name: string; port: number; protocol: string }[];
    environment: [string, string][];
  }[];
}
export interface KubePodLink extends KubePodRef {
  namespace: string;
}
export interface KubeVolumeAttachment {
  name: string;
  uid: string;
  node: string;
  driver: string;
  attached: boolean;
  detaching: boolean;
  predatesVolume: boolean;
  attachError: { message: string; time: string } | null;
  detachError: { message: string; time: string } | null;
}
export type KubeVolumeAttachments = KubePage<KubeVolumeAttachment> & { volume: KubePodRef | null };
export interface KubeLogPod extends KubePodLink {
  containers?: string[];
}
export interface KubeEndpoint {
  slice: string;
  sliceUid?: string;
  addresses: string[];
  ports: string;
  node?: string;
  zone?: string;
  serving?: boolean | null;
  state: "ready" | "unready" | "terminating" | "unknown";
  pod: KubePodLink | null;
}
export interface KubeForward {
  id: number;
  localPort: number;
  remotePort: number;
  context: string;
  profile?: string | null;
  connectionId?: string;
  namespace: string;
  target: string;
  uid: string;
  service: boolean;
  active: boolean;
}
export type KubeArgoWebService = { namespace: string; name: string; uid: string; port: number };
export type KubeArgoWeb =
  | { state: "choose"; services: KubeArgoWebService[] }
  | { state: "ready"; url: string };
export interface KubePodUsage {
  namespace: string;
  name: string;
  timestamp: string;
  cpuCores: number;
  memoryBytes: number;
}
export function freshPodUsage(pod: KubePod, sample: KubePodUsage | undefined, now = Date.now()) {
  if (!sample || sample.name !== pod.name || sample.namespace !== pod.namespace) return undefined;
  const timestamp = Date.parse(sample.timestamp);
  if (
    timestamp >= Date.parse(pod.createdAt) &&
    timestamp <= now &&
    now - timestamp < 120_000 &&
    Number.isFinite(sample.cpuCores) &&
    sample.cpuCores >= 0 &&
    Number.isFinite(sample.memoryBytes) &&
    sample.memoryBytes >= 0
  )
    return sample;
}

export interface KubeDeployment extends KubePodRef {
  namespace: string;
  version?: string;
  desired: number;
  ready: number;
  updated: number;
  available: number;
  status: "ready" | "failed" | "progressing" | "paused" | "scaledDown" | "terminating";
  reason: string;
  message: string;
  argoTracking?: string;
  argoLabelHint?: string;
  fluxOwners?: KubeFluxOwner[];
}
export interface KubeCrdColumnSpec {
  name: string;
  jsonPath: string;
}
export interface KubePage<T> {
  items: T[];
  limited: boolean;
  cursor?: string;
  cursors?: Record<string, string>;
  partial?: string[];
  resourceVersion?: string;
  versions?: Record<string, string>;
  columnLabels?: string[];
  defaultColumnSpecs?: KubeCrdColumnSpec[];
}
export interface KubeDeploymentDetail {
  deployment: KubeDeployment;
  version: string;
  generation: number;
  observedGeneration: number;
  strategy: string;
  maxSurge: string;
  maxUnavailable: string;
  revision: string;
  images: [string, string][];
  labels: [string, string][];
}
export interface KubeDeploymentManifest {
  version: string;
  content: string;
}
export interface KubeDeploymentRevision {
  revision: number;
  name: string;
  images: [string, string][];
}
export interface KubeControllerRevisionInfo {
  revision: number;
  name: string;
  created: string;
  images: [string, string][];
}
export type KubeDeploymentAction =
  | { kind: "restart" }
  | { kind: "pause"; paused: boolean }
  | { kind: "scale"; replicas: number }
  | { kind: "edit"; content: string }
  | { kind: "image"; container: string; image: string }
  | { kind: "rollback"; revision: number };
export interface KubePdbImpact {
  name: string;
  namespace: string;
  disruptionsAllowed: number;
  currentHealthy: number;
  desiredHealthy: number;
  expectedPods: number;
  matchedPods: number;
  blocked: boolean;
  reason: string;
}
export interface KubeDeploymentPreview {
  id: number;
  before: string;
  after: string;
  notices: string[];
  prune?: { revision: string; choices: { selector: string; label: string }[] };
  rolloutFault?: string;
  rolloutRevision?: string;
  pdbImpacts?: KubePdbImpact[];
}
export type KubeGatewayRouteKind = "httpRoutes" | "grpcRoutes";
export type KubeResourceKind =
  | "nodes"
  | "services"
  | "endpointSlices"
  | "endpoints"
  | "ingresses"
  | "ingressClasses"
  | "persistentVolumeClaims"
  | "persistentVolumes"
  | "storageClasses"
  | "volumeAttachments"
  | "csiDrivers"
  | "csiNodes"
  | "configMaps"
  | "podTemplates"
  | "resourceQuotas"
  | "limitRanges"
  | "leases"
  | "controllerRevisions"
  | "priorityClasses"
  | "runtimeClasses"
  | "mutatingWebhookConfigurations"
  | "validatingWebhookConfigurations"
  | "validatingAdmissionPolicies"
  | "validatingAdmissionPolicyBindings"
  | "mutatingAdmissionPolicies"
  | "mutatingAdmissionPolicyBindings"
  | "namespaces"
  | "events"
  | "helmCharts"
  | "helmReleases"
  | "serviceAccounts"
  | "roles"
  | "clusterRoles"
  | "roleBindings"
  | "clusterRoleBindings"
  | "customDefinitions"
  | "customInstances"
  | "statefulSets"
  | "daemonSets"
  | "replicaSets"
  | "replicationControllers"
  | "jobs"
  | "cronJobs"
  | "horizontalPodAutoscalers"
  | "kedaScaledObjects"
  | "kedaScaledJobs"
  | "kedaTriggerAuthentications"
  | "kedaClusterTriggerAuthentications"
  | "karpenterNodePools"
  | "karpenterNodeClasses"
  | "karpenterNodeClaims"
  | "verticalPodAutoscalers"
  | "podDisruptionBudgets"
  | "argoApplications"
  | "argoApplicationSets"
  | "argoProjects"
  | "argoRepositories"
  | "argoClusters"
  | KubeFluxResourceKind
  | "vulnerabilityReports"
  | "argoAnalysisRuns"
  | "argoAnalysisTemplates"
  | "argoClusterAnalysisTemplates"
  | "argoExperiments"
  | "resourceClaims"
  | "resourceClaimTemplates"
  | "deviceClasses"
  | "resourceSlices"
  | "externalSecrets"
  | "secrets"
  | "networkPolicies"
  | "gatewayClasses"
  | "gateways"
  | KubeGatewayRouteKind
  | "tcpRoutes"
  | "udpRoutes"
  | "tlsRoutes"
  | "listenerSets"
  | "referenceGrants"
  | "backendTlsPolicies"
  | "argoRollouts";
export interface KubeResourceLink extends KubePodLink {
  kind: string;
}
export interface KubeServiceGatewayRefs {
  kind: "HTTPRoute" | "GRPCRoute" | "TCPRoute" | "UDPRoute" | "TLSRoute" | "BackendTLSPolicy";
  items: (KubePodLink & { description: string[] })[];
  limited: boolean;
  error: string | null;
}
export interface KubeScalingObservation extends KubePodLink {
  controller: string;
  state: "ready" | "stopped" | "unknown" | "degraded" | "unschedulable" | "pending";
  message: string;
}
export interface KubeScalingStage {
  stage: "KEDA" | "HPA" | "Workload" | "Pods" | "Nodes" | "Karpenter";
  resource: string;
  state: "observed" | "blocked" | "unknown";
  evidence: string[];
}

export interface KubeGatewayRoutes {
  kind: "HTTPRoute" | "GRPCRoute";
  items: (KubePodLink & {
    section: string;
    port: number | null;
    statuses: {
      controller: string;
      accepted: string;
      resolvedRefs: string;
      reason: string;
      message: string;
    }[];
  })[];
  limited: boolean;
  error: string | null;
}
export interface KubeRouteGrants {
  backends: {
    backend: { namespace: string; group: string; kind: string; name: string };
    grants: KubePodRef[];
    complete: boolean;
    error: string | null;
    apiVersion: string | null;
  }[];
  limited: boolean;
}
export interface KubeNodeDevices {
  items: {
    name: string;
    driver: string;
    pool: string;
    description: string;
    slice: KubeResourceLink;
    claims: KubeResourceLink[];
  }[];
  slicesLimited: boolean;
  poolsUpdating: boolean;
  claimsLimited: boolean;
  claimsError: string | null;
}
export const kubeFluxSourceViews = {
  GitRepository: "fluxGitRepositories",
  OCIRepository: "fluxOCIRepositories",
  HelmRepository: "fluxHelmRepositories",
  HelmChart: "fluxHelmCharts",
  Bucket: "fluxBuckets",
  ExternalArtifact: "fluxExternalArtifacts",
} as const;
export const kubeFluxImageViews = {
  ImageRepository: "fluxImageRepositories",
  ImagePolicy: "fluxImagePolicies",
  ImageUpdateAutomation: "fluxImageUpdateAutomations",
} as const;
export const kubeFluxNotificationViews = {
  Alert: "fluxAlerts",
  Provider: "fluxProviders",
  Receiver: "fluxReceivers",
} as const;
export const kubeFluxViews = {
  Kustomization: "fluxKustomizations",
  HelmRelease: "fluxHelmReleases",
  ...kubeFluxSourceViews,
  ...kubeFluxImageViews,
  ...kubeFluxNotificationViews,
} as const;
export type KubeFluxResourceKind = (typeof kubeFluxViews)[keyof typeof kubeFluxViews];
export interface KubeFluxPathPreview {
  id: number;
  steps: {
    kind: string;
    namespace: string;
    name: string;
    uid: string;
    generation: number;
    passive: boolean;
    notices: string[];
  }[];
}
export interface KubeFluxPathProgress {
  ready: number;
  submitted: number;
  done: boolean;
}
export interface KubeFluxDiagnostics {
  conditions: {
    kind: string;
    status: string;
    reason: string;
    message: string;
    time: string;
    previousGeneration: boolean;
  }[];
  references: (KubeResourceLink & {
    role: string;
    ready: string;
    message: string;
    error: string;
    rule?: string;
  })[];
  referencesLimited: boolean;
}
export interface KubeGitOpsResourceRef {
  group: string;
  version: string;
  kind: string;
  namespace: string;
  name: string;
}
export interface KubeGitOpsResource extends KubeGitOpsResourceRef {
  sync: string;
  health: string;
  message: string;
  hook: boolean;
  prune: boolean;
  canOpen: boolean;
}
export interface KubeGitOpsInventory {
  destination: string;
  local: boolean;
  current: boolean;
  reported: boolean;
  healthInTree: boolean;
  items: KubeGitOpsResource[];
  healthError?: string;
}
export interface KubeArgoEvents {
  items: KubeEvent[];
  limited: boolean;
  error: string;
}
export interface KubeArgoLiveCheck extends KubeGitOpsResourceRef {
  reportedSync: string;
  reportedHealth: string;
  state: "verified" | "missing" | "unverified" | "unavailable" | "notChecked";
  uid: string;
  summary: string;
  events: KubeArgoEvents;
}
export interface KubeArgoDiagnostics {
  version: string;
  sync: string;
  health: string;
  operation: string;
  message: string;
  conditions: [string, string][];
  targetEndpoint: string | null;
  liveScope: KubeScope | null;
  aliasScope: KubeScope | null;
  usesAlias: boolean;
  scopeNotice: string;
  appEvents: KubeArgoEvents;
  reported: boolean;
  total: number;
  items: KubeArgoLiveCheck[];
}
export type KubeFluxState = "Ready" | "Failed" | "Drifted" | "Suspended" | "Reconciling" | "Pending";
export interface KubeFluxOwner {
  kind: "Kustomization" | "HelmRelease";
  namespace: string;
  name: string;
}
export interface KubeFluxOwnerInventory {
  uid: string;
  state: KubeFluxState;
  resources: KubeGitOpsResourceRef[];
}
export interface KubeNodeDetails {
  karpenterPool?: string;
  disruptionProtected?: boolean;
  createdAt?: string;
  conditions: {
    type: string;
    status: string;
    reason: string;
    message: string;
    lastHeartbeatTime: string;
    lastTransitionTime: string;
    health: "healthy" | "warning" | "unknown" | "reported";
  }[];
  addresses: [string, string][];
  taints: [string, string, string, string][];
  capacity: [string, string, string, string, string][];
}
export interface KubeResourceRow {
  node?: KubeNodeDetails;
  uid: string;
  name: string;
  namespace: string;
  columns: [string, string, string];
  details: [string, string][];
  attention: boolean;
  related?: KubeResourceLink;
  references?: KubeResourceLink[];
  resourceVersion?: string;
  argoTracking?: string;
  argoLabelHint?: string;
  fluxState?: KubeFluxState;
  fluxOwners?: KubeFluxOwner[];
  ephemeralClaimOwner?: KubePodRef;
}
export type KubeObjectKind = KubeResourceKind | "pods" | "deployments";
export type KubeDeletionPropagation = "background" | "foreground" | "orphan";
export type KubeObjectAction =
  | { kind: "edit"; content: string }
  | { kind: "scheduling"; blocked: boolean }
  | { kind: "scale"; replicas: number }
  | { kind: "restart" }
  | { kind: "rollback"; revision: number }
  | { kind: "drain" }
  | { kind: "evict" }
  | { kind: "delete"; propagation?: KubeDeletionPropagation }
  | { kind: "trigger"; name: string }
  | { kind: "suspend" }
  | { kind: "resume" }
  | {
      kind:
        | "rolloutPause"
        | "rolloutResume"
        | "rolloutAbort"
        | "rolloutRetry"
        | "rolloutRollback"
        | "rolloutPromote"
        | "rolloutPromoteFull"
        | "rolloutRestart";
    }
  | { kind: "externalSecretRefresh" | "kedaPause" | "kedaResume" | "karpenterProtect" | "karpenterUnprotect" }
  | { kind: "kedaPauseAt"; replicas: number }
  | { kind: "fluxReconcile" | "fluxResetRetries" | "fluxSuspend" | "fluxResume" }
  | { kind: "argoSync"; prune?: boolean }
  | { kind: "argoRefresh" | "argoHardRefresh" };
export type KubeFluxBatchAction = "reconcile" | "suspend" | "resume";
export type KubeFluxBatchTarget = KubePodLink & { kind: KubeFluxResourceKind; version: string };
export type KubeKedaBatchAction = "pause" | "resume";
export type KubeKedaBatchTarget = KubePodLink & {
  kind: "kedaScaledObjects" | "kedaScaledJobs";
  version: string;
};
export type KubeArgoBatchAction = "sync" | "refresh" | "hardRefresh";
export type KubePodBatchAction = "evict" | "delete";
export type KubeObjectResult = {
  message: string;
  job: KubePodRef | null;
  reconcileRequest?: string;
  argoRequest?: string;
  rolloutRetry?: KubeRolloutStatus;
  rolloutRollback?: KubeRolloutStatus;
};
export interface KubeRolloutStatus {
  resourceVersion?: string;
  generation: number | null;
  observedGeneration: number | null;
  current: string;
  stable: string;
  phase: string;
  aborted: boolean;
  paused?: boolean;
  canary?: boolean;
  message: string;
  readyReplicas?: number;
  updatedReplicas?: number;
  stepAnalysisRun?: string;
}
export type KubeRolloutExpectation = Pick<
  KubeRolloutStatus,
  "resourceVersion" | "generation" | "current" | "stepAnalysisRun"
>;
export type KubeTrackedRollout = { generation: number; current: string };
export type KubeArgoBatchTarget = KubePodRef & { namespace: string; version: string; prune: boolean };
export type KubeBatchEntry<T> = KubePodLink & { result: { Ok: T } | { Err: string } };
export interface KubeFluxStatus {
  requestedAt: string;
  handledAt: string;
  handledResetAt?: string;
  ready: string;
  reason: string;
  message: string;
  reconciling: boolean;
  suspended: boolean;
}
export interface KubeArgoStatus {
  request: string;
  queued: string;
  phase: string;
  message: string;
}
export interface KubeNodeMetrics {
  timestamp: string;
  cpuCores: number;
  memoryBytes: number;
  nodes: number;
  skipped: number;
}
export type KubeNodeUsage = Omit<KubePodUsage, "namespace">;
export interface KubeResourceAllocation {
  capacity: number | null;
  allocatable: number | null;
  requests: number;
  limits: number;
  unlimitedPods: number;
}
export interface KubeNodeAllocation {
  timestamp: string;
  pods: number;
  cpu: KubeResourceAllocation;
  memory: KubeResourceAllocation;
}
export function freshNodeUsage(node: KubeResourceRow, sample: KubeNodeUsage | undefined, now = Date.now()) {
  if (!sample || sample.name !== node.name) return undefined;
  const timestamp = Date.parse(sample.timestamp);
  if (
    timestamp >= Date.parse(node.node?.createdAt ?? "") &&
    timestamp <= now &&
    now - timestamp < 120_000 &&
    Number.isFinite(sample.cpuCores) &&
    sample.cpuCores >= 0 &&
    Number.isFinite(sample.memoryBytes) &&
    sample.memoryBytes >= 0
  )
    return sample;
}
export interface KubeMetricTarget extends KubePodRef {
  kind: "node" | "pod" | "deployment" | "statefulset" | "daemonset" | "pvc" | "ingress";
}
export interface KubeTargetMetrics {
  timestamp: string;
  cpuCores: number;
  memoryBytes: number;
  skipped: number;
  containers: { name: string; cpuCores: number; memoryBytes: number }[];
}
export interface KubeConfigValues {
  entries: [string, string][];
  limited: boolean;
}
export interface KubeClusterProbe {
  reachable: boolean;
  version: string;
  platform: string;
  latencyMs: number;
  error: string;
}
export interface KubeSecretEntry {
  key: string;
  value: string;
  binary: boolean;
  bytes: number;
}
export interface KubeSecretValues {
  entries: KubeSecretEntry[];
  limited: boolean;
}
export interface KubeEvent {
  time: string;
  kind: string;
  reason: string;
  message: string;
  count: number;
}
export interface KubeLogs {
  text: string;
  limited: boolean;
}

export async function kubeNamespacePages<T>(
  scope: KubeScope,
  selection: string[],
  load: (scope: KubeScope, cursor?: string) => Promise<KubePage<T>>,
  cursors?: Record<string, string>,
  options?: { active: () => boolean; parallel?: number },
): Promise<KubePage<T>> {
  if (!selection.length) return load(scope);
  const result: KubePage<T> = { items: [], limited: false, cursors: {}, partial: [], versions: {} };
  const targets = cursors ? selection.filter((namespace) => !!cursors[namespace]) : selection;
  let successes = 0;
  const parallel = options?.parallel ?? 4;
  for (let index = 0; index < targets.length && (options?.active() ?? true); index += parallel) {
    const batch = targets.slice(index, index + parallel);
    const pages = await Promise.allSettled(
      batch.map((namespace) => load({ ...scope, namespace }, cursors?.[namespace])),
    );
    pages.forEach((page, i) => {
      const namespace = batch[i];
      if (page.status === "fulfilled") {
        successes++;
        result.items.push(...page.value.items);
        result.limited ||= page.value.limited;
        if (page.value.resourceVersion) result.versions![namespace] = page.value.resourceVersion;
        if (page.value.cursor) result.cursors![namespace] = page.value.cursor;
      } else {
        result.partial!.push(`${namespace} · ${String(page.reason)}`);
        if (cursors?.[namespace]) {
          result.cursors![namespace] = cursors[namespace];
          result.limited = true;
        }
      }
    });
  }
  if (!successes && result.partial!.length) throw Error(result.partial!.join("\n"));
  return result;
}

export type KubeHistoryRange = "15m" | "1h" | "6h" | "24h" | "7d" | "30d";
const sourcePattern =
  /^([a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?)\/([a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?):([1-9]\d{0,4})$/;
export function parseKubeServiceAddress(value: string): KubeMetricSource | undefined {
  const match = sourcePattern.exec(value.trim());
  if (!match || Number(match[3]) > 65535) return;
  return { namespace: match[1], name: match[2], port: Number(match[3]) };
}

export interface KubeCostSource extends KubeMetricSource {
  provider?: "opencost" | "kubecost";
}

export interface KubeMetricSource {
  namespace: string;
  name: string;
  port: number;
  pathPrefix?: string;
  provider?: string;
}
export interface KubeLogRow {
  time: string;
  namespace?: string;
  pod: string;
  container: string;
  message: string;
  targetUidVerified?: boolean;
}

function kubeTimestamp(time: string) {
  const ms = Date.parse(time);
  if (!Number.isFinite(ms)) return;
  const fraction = (time.match(/\.(\d+)/)?.[1] ?? "").padEnd(9, "0");
  return { time, ms, nanos: Number(fraction.slice(3, 9)) };
}

type LogTime = NonNullable<ReturnType<typeof kubeTimestamp>>;
export type KubeLogCursor = { latest?: LogTime; messages: Map<string, number> };
const compareLogTimes = (a: LogTime, b: LogTime) => a.ms - b.ms || a.nanos - b.nanos;

// 只压缩格式明确的常见事件。完整消息保留给悬停、读屏和诊断。
export function kubeEventSummary(message: string) {
  const http = /^(Readiness|Liveness|Startup) probe failed: HTTP probe failed with statuscode: (\d{3})$/.exec(
    message,
  );
  if (http) return `${http[1]} · HTTP ${http[2]}`;
  const tcp = /^(Readiness|Liveness|Startup) probe failed: .*dial tcp (\S+): connect: (.+)$/.exec(message);
  if (tcp) return `${tcp[3]} · ${tcp[1]} · ${tcp[2]}`;
  const condition = /^The node had condition: \[([^\]]+)\]\.?$/.exec(message);
  return condition?.[1] || message;
}

// 仅省略与关联对象同名的事件后缀。详情、检索与导出沿用原始事件名。
export function kubeEventName(event: KubeResourceRow) {
  const object = event.related?.name;
  return object &&
    event.name.startsWith(object + ".") &&
    /^[0-9a-f]{12,20}$/i.test(event.name.slice(object.length + 1))
    ? object
    : event.name;
}

export function recentKubeEvents(rows: KubeResourceRow[]) {
  return rows
    .map((row) => ({ row, time: kubeTimestamp(row.columns[2]) }))
    .sort((a, b) => {
      if (a.time && b.time) return compareLogTimes(b.time, a.time) || a.row.name.localeCompare(b.row.name);
      return Number(!!b.time) - Number(!!a.time) || a.row.name.localeCompare(b.row.name);
    })
    .map(({ row }) => row);
}

export function kubeLogRetryDelay(error: string, failures: number): number | undefined {
  if (
    /unexpected eof|connection (?:reset|refused)|broken pipe|i\/o timeout|deadline exceeded|stream error/i.test(
      error,
    )
  ) {
    return 1000 * 2 ** Math.min(failures, 4);
  }
}

export function resumeKubeLogs(cursor: KubeLogCursor) {
  const boundary = cursor.latest;
  const replay = new Map(cursor.messages);
  let catchingUp = !!boundary;
  return {
    since: boundary?.time,
    get catchingUp() {
      return catchingUp;
    },
    accept(time: string, message: string) {
      const parsed = kubeTimestamp(time);
      if (!parsed) return true;
      if (catchingUp && boundary) {
        const difference = compareLogTimes(parsed, boundary);
        if (difference < 0) return false;
        if (difference > 0) {
          catchingUp = false;
          replay.clear();
        } else {
          const count = replay.get(message) ?? 0;
          if (count) {
            replay.set(message, count - 1);
            return false;
          }
        }
      }
      const difference = cursor.latest ? compareLogTimes(parsed, cursor.latest) : 1;
      if (difference < 0) return true;
      if (difference > 0) {
        cursor.latest = parsed;
        cursor.messages.clear();
      }
      // shortcut: bound exact replay tracking for unusually large lines or shared timestamps.
      if (message.length <= 4096 && (cursor.messages.size < 100 || cursor.messages.has(message))) {
        cursor.messages.set(message, (cursor.messages.get(message) ?? 0) + 1);
      }
      return true;
    },
  };
}

export type KubeLogController =
  | "statefulSet"
  | "daemonSet"
  | "replicaSet"
  | "replicationController"
  | "job"
  | "cronJob";

export interface KubeLokiQuery {
  source: KubeMetricSource;
  target: KubePodRef;
  deployment: boolean;
  controller?: KubeLogController;
  window: { since: string; before: string };
  pod: string;
  container: string;
  cluster: string;
  keyword: string;
  prefixedLabels: boolean;
  olderThan?: string;
  archiveClusterUid?: string;
  selection?: KubeLogPod[];
}
export type KubeHistoryReference = `${"cpu" | "memory"}${"Requests" | "Limits" | "Allocatable" | "Capacity"}`;
export type KubeHistorySources = Partial<Record<"nodeExporter" | "cadvisor", [number, number][]>>;
export interface KubeHpaHistory {
  start: number;
  end: number;
  step: number;
  series: Partial<Record<"current" | "desired" | "min" | "max", [number, number][]>>;
}

export interface KubeHistory {
  start: number;
  end: number;
  step: number;
  cpu: [number, number][];
  memory: [number, number][];
  references?: Partial<Record<KubeHistoryReference, [number, number][]>>;
  diagnostics?: string[];
  cpuSources?: KubeHistorySources;
  memorySources?: KubeHistorySources;
  archivedPodUid?: string;
  sampledService?: string;
  networkReceive?: [number, number][];
  networkTransmit?: [number, number][];
  diskRead?: [number, number][];
  diskWrite?: [number, number][];
}
export type KubeWatchResource =
  | KubeResourceKind
  | "pods"
  | "deployments"
  | { volumeAttachment: KubePodRef }
  | { serviceEndpoints: KubePodRef }
  | { nodePods: KubePodRef }
  | { deploymentPods: KubePodRef }
  | { objectEvents: KubePodRef };
export type KubeWatchRow = KubePod | KubeDeployment | KubeResourceRow;
export type KubeWatchChange<Row = KubeWatchRow> = { uid: string; item: Row | null; added?: boolean };
export type KubeWatchMessage<Row = KubeWatchRow> =
  | { type: "connected" }
  | { type: "batch"; version: string; changes: KubeWatchChange<Row>[] }
  | { type: "end"; version: string; expired: boolean; denied: boolean; error: string | null };

export type KubeCloudProvider = "eks" | "gke";
export interface KubeCloudCluster {
  provider: KubeCloudProvider;
  account: string;
  location: string;
  name: string;
  googleAccount?: string;
}
export interface KubeCloudConnection {
  id: string;
  cluster: KubeCloudCluster;
  connectionId?: string;
}
export interface KubeEksScan {
  clusters: KubeCloudCluster[];
  failedRegions: string[];
}
export type KubeDiscoverySource =
  | { provider: "aks"; subscription: string; tenant?: string; cloud?: AksCloud; principal?: string }
  | { provider: "eks"; account: string; region?: string; bootstrapRegion?: string }
  | { provider: "gke"; project: string; googleAccount?: string };
export interface KubeDiscovery {
  source: KubeDiscoverySource;
  clusters: (AksCluster | KubeCloudCluster)[];
  checkedAt: number | null;
  refreshing: boolean;
  error: string | null;
  failedRegions?: string[];
}
export function kubeDiscoveryKey(source: KubeDiscoverySource) {
  if (source.provider === "aks")
    return JSON.stringify(
      source.principal
        ? [source.provider, source.subscription, source.tenant, source.cloud, source.principal]
        : [source.provider, source.subscription, source.tenant, source.cloud],
    );
  if (source.provider === "gke")
    return JSON.stringify([source.provider, source.project, source.googleAccount]);
  return JSON.stringify([source.provider, source.account, source.region, source.bootstrapRegion]);
}
export interface KubeVulnerability {
  id: string;
  severity: string;
  package: string;
  installed: string;
  fixed: string;
  title: string;
}
export interface KubeCostUsage {
  namespace: string;
  cpuHours: number | null;
  cpuSeconds: number;
  gibHours: number | null;
  memorySeconds: number;
}

export interface KubeNodePricingRow {
  node: string;
  provider: string;
  region: string;
  instanceType: string;
  lifecycle: "on-demand" | "spot" | string;
  vcpu: number;
  gib: number;
  onDemandHourlyUsd: number | null;
  effectiveHourlyUsd: number | null;
  source: string;
}

export interface KubeClusterPricingEstimate {
  provider: string;
  region: string;
  catalogDate: string;
  source: string;
  liveRefreshed: boolean;
  totalNodes: number;
  matchedNodes: number;
  spotNodes: number;
  defaultSpotDiscountPct: number;
  totalVcpu: number;
  totalGib: number;
  cpuHourlyUsd: number | null;
  gibHourlyUsd: number | null;
  onDemandCpuHourlyUsd: number | null;
  onDemandGibHourlyUsd: number | null;
  nodes: KubeNodePricingRow[];
  warnings: string[];
}

export type KubeCostGrouping = "namespace" | "pod" | "node";

export interface KubeResourceMinutes {
  used: number;
  requested: number;
}

export interface KubeCostBucket {
  start: number;
  end: number;
  costs: Record<string, number> | null;
}

export interface KubeCostReport {
  rows: KubeCostAllocation[];
  buckets: KubeCostBucket[];
}

export interface KubeCostAllocation {
  name: string;
  namespace: string;
  cpu: number | null;
  ram: number | null;
  storage: number | null;
  network: number | null;
  total: number;
  cpuResourceMinutes?: KubeResourceMinutes | null;
  ramResourceMinutes?: KubeResourceMinutes | null;
}

export interface KubeNodeShellPreview {
  id: number;
  name: string;
  manifest: string;
}
export interface KubeNodeShellStatus {
  phase: "starting" | "connected" | "cleaning" | "closed" | "cleanupFailed";
  message: string;
  name: string;
  uid: string;
  namespace: string;
}

export interface KubeSecuritySeverityCounts {
  critical: number;
  high: number;
  medium: number;
  low: number;
  unknown: number;
}

export interface KubeAffectedWorkload {
  kind: string;
  resourceKind: string;
  name: string;
  namespace: string;
  uid: string;
}

export interface KubeCveFinding {
  cveId: string;
  severity: string;
  score?: number;
  packageName: string;
  installedVersion: string;
  fixedVersion: string;
  title: string;
  image: string;
  namespace: string;
  reportName: string;
  affectedWorkloads: KubeAffectedWorkload[];
}

export interface KubeSecurityImageSummary {
  image: string;
  namespace: string;
  source: string;
  counts: KubeSecuritySeverityCounts;
  affectedWorkloads: KubeAffectedWorkload[];
  findings: KubeCveFinding[];
}

export interface KubeComplianceFinding {
  id: string;
  severity: string;
  category: string;
  ruleCode: string;
  resourceKind: string;
  name: string;
  namespace: string;
  uid: string;
  summary: string;
  remediation: string;
}

export interface KubeCombinedRoleSummary {
  id: string;
  kind: "Role" | "ClusterRole";
  resourceKind: "roles" | "clusterRoles";
  name: string;
  namespace: string;
  uid: string;
  ruleCount: number;
  subjectCount: number;
  subjects: string[];
  riskLevel: "critical" | "high" | "medium" | "low";
  riskFlags: string[];
}

export interface KubeSecurityCenterReport {
  namespace: string;
  score: number;
  trivyOperatorDetected: boolean;
  localScanners: string[];
  cveCounts: KubeSecuritySeverityCounts;
  auditCounts: KubeSecuritySeverityCounts;
  images: KubeSecurityImageSummary[];
  cves: KubeCveFinding[];
  compliance: KubeComplianceFinding[];
  combinedRoles?: KubeCombinedRoleSummary[];
  warnings: string[];
}

export interface KubeImageScanResult {
  image: string;
  scanner: string;
  cached: boolean;
  counts: KubeSecuritySeverityCounts;
  findings: KubeCveFinding[];
}

export type KubeConnectionPhase = "offline" | "accessDenied" | "accessGranted";

export interface KubeConnectionStep {
  id: string;
  status: "pending" | "running" | "done" | "error";
  detail?: string;
}

export interface KubeCapabilitySnapshot {
  canListPods: boolean;
  canListNodes: boolean;
  canListNamespaces: boolean;
  canListSecrets: boolean;
  canCreateExec: boolean;
  canListVulnReports: boolean;
}

export interface KubeClusterConnectionState {
  key: string;
  context: string;
  phase: KubeConnectionPhase;
  steps: KubeConnectionStep[];
  k8sVersion?: string;
  latencyMs?: number;
  capabilities: KubeCapabilitySnapshot;
  error?: string;
  errorKind?: string;
  checkedAtMs: number;
}

export interface KubeCatalogUpdatedEvent {
  reason: string;
  changedPaths: string[];
}

export interface KubeCelLintDiagnostic {
  severity: "error" | "warning" | string;
  message: string;
}

export interface KubeCelVariableItem {
  name: string;
  expression: string;
  referencedRoots: string[];
  diagnostics: KubeCelLintDiagnostic[];
}

export interface KubeCelConditionItem {
  name: string;
  expression: string;
  referencedRoots: string[];
  diagnostics: KubeCelLintDiagnostic[];
}

export interface KubeCelValidationItem {
  expression: string;
  message: string;
  messageExpression: string;
  reason: string;
  referencedRoots: string[];
  diagnostics: KubeCelLintDiagnostic[];
}

export interface KubeCelPolicyInspection {
  name: string;
  failurePolicy: string;
  paramKind?: string;
  resourceRules: string[];
  variables: KubeCelVariableItem[];
  matchConditions: KubeCelConditionItem[];
  validations: KubeCelValidationItem[];
  errorCount: number;
  warningCount: number;
}

export interface KubeCelDryRunResult {
  admitted: boolean;
  kind: string;
  name: string;
  namespace: string;
  message: string;
}
