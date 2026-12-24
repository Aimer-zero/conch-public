import { invoke } from "@tauri-apps/api/core";

export const OPEN_AI_OPS_EVENT = "conch:open-ai-ops";

export interface AiOpsPrefill {
  tab?: "service" | "chat" | "triage" | "trace" | "compare" | "topology" | "cost" | "changes";
  group?: string;
  env?: string;
  service?: string;
  symptom?: string;
  hostIds?: number[];
  kubeContexts?: string[];
  dbIds?: string[];
  obsIds?: string[];
  mqIds?: string[];
  httpUrls?: string[];
  planId?: string;
  investigationId?: string;
  autoRun?: boolean;
}

export function openAiOpsWorkbench(prefill: AiOpsPrefill = {}): void {
  window.dispatchEvent(new CustomEvent<AiOpsPrefill>(OPEN_AI_OPS_EVENT, { detail: prefill }));
}

export interface AgentOpsScopeConfig {
  allowedEnvs: string[];
  allowLocalSession: boolean;
  allowCrossHostProdRead: boolean;
}

export interface DeniedTarget {
  assetType: string;
  id: string;
  label: string;
  env: string;
  reason: string;
}

export interface InventoryHostSummary {
  id: number;
  alias: string;
  host: string;
  port: number;
  username: string;
  env: string;
  groupName: string;
  protocol: string;
  connected: boolean;
  activeSid?: string;
}

export interface InventoryGroupSummary {
  name: string;
  authorizedCount: number;
  deniedCount: number;
  connectedCount: number;
  envs: string[];
  hosts: InventoryHostSummary[];
}

export interface InventoryKubeSummary {
  name: string;
  namespace: string;
  env: string;
  source?: string;
}

export interface InventoryDbSummary {
  id: string;
  name: string;
  dbType: string;
  env: string;
  readOnly: boolean;
  mcpAccess: string;
}

export interface InventoryInfraSummary {
  id: string;
  category: string;
  kind: string;
  name: string;
  endpoint: string;
  env: string;
  readOnly: boolean;
}

export interface SystemInventoryReport {
  caller: string;
  allowedEnvs: string[];
  groups: InventoryGroupSummary[];
  totalAuthorizedHosts: number;
  totalDeniedHosts: number;
  kubeContexts: InventoryKubeSummary[];
  deniedKubeCount: number;
  databases: InventoryDbSummary[];
  deniedDbCount: number;
  infra: InventoryInfraSummary[];
  deniedInfraCount: number;
  httpProbes: { id: string; name: string; groupName: string; method: string; url: string; env: string }[];
  gaps: string[];
}

export interface HostTriageFinding {
  severity: "critical" | "warning" | string;
  category: string;
  message: string;
}

export interface HostTriageNode {
  hostId: number;
  alias: string;
  host: string;
  env: string;
  groupName: string;
  status: "critical" | "warning" | "healthy" | "unreachable";
  severityScore: number;
  durationMs: number;
  metrics: {
    hostname?: string;
    load1m?: number;
    cpuCores?: number;
    memUsedPct?: number;
    maxDiskPct?: number;
    maxDiskMount?: string;
    failedServices: string[];
    dockerTotal: number;
    dockerUnhealthy: string[];
    oomEvents: string[];
  };
  findings: HostTriageFinding[];
  error?: string;
}

export interface GroupTriageReport {
  scopeLabel: string;
  elapsedMs: number;
  summary: {
    total: number;
    healthy: number;
    warning: number;
    critical: number;
    unreachable: number;
    denied: number;
  };
  nodes: HostTriageNode[];
  commonPatterns: string[];
  denied: DeniedTarget[];
  unresolved: string[];
  truncatedCount: number;
  gaps: string[];
}

export interface CompareHostHeader {
  key?: string;
  hostId: number;
  alias: string;
  host: string;
  env: string;
  groupName: string;
  reachable: boolean;
  durationMs: number;
}

export interface CompareRow {
  metric: string;
  category: string;
  values: Record<string, string>;
  status: "ok" | "diff" | "critical";
  judgment: string;
}

export interface CompareReport {
  elapsedMs: number;
  hosts: CompareHostHeader[];
  rows: CompareRow[];
  criticalDiffs: number;
  warningDiffs: number;
  denied: DeniedTarget[];
  unresolved: string[];
  gaps: string[];
}

export interface TopologyEdge {
  id: string;
  serviceId: string;
  sourceKind: string;
  sourceId: string;
  sourceLabel: string;
  targetKind: string;
  targetId: string;
  targetLabel: string;
  relation: string;
  sourceOrigin: "manual" | "discovered" | string;
  confirmed: boolean;
  metadata?: Record<string, unknown>;
  updatedAt: number;
}

export interface ServiceTopology {
  id: string;
  name: string;
  env: string;
  description: string;
  owner: string;
  entryUrl: string;
  tags: string[];
  confirmed: boolean;
  updatedAt: number;
  edges: TopologyEdge[];
}

export interface TopologyQueryReport {
  services: ServiceTopology[];
  confirmedCount: number;
  discoveredCount: number;
  deniedCount: number;
  gaps: string[];
}

export interface ServiceTopologyInput {
  id?: string;
  name: string;
  env: string;
  description: string;
  owner: string;
  entryUrl: string;
  tags: string[];
  confirmed: boolean;
  edges: {
    id?: string;
    sourceKind: string;
    sourceId: string;
    sourceLabel: string;
    targetKind: string;
    targetId: string;
    targetLabel: string;
    relation: string;
    sourceOrigin: string;
    confirmed: boolean;
    metadata?: Record<string, unknown>;
  }[];
}

export interface LayerSummaryCounts {
  total: number;
  healthy: number;
  warning: number;
  critical: number;
}

export interface LayerAssetCheck {
  id: string;
  name: string;
  kind: string;
  env: string;
  status: "healthy" | "warning" | "critical" | "error";
  summary: string;
  elapsedMs: number;
}

export interface IncidentTimelineEvent {
  timestamp: string;
  layer: string;
  asset: string;
  severity: string;
  summary: string;
  evidenceRef: string;
}

export interface RootCauseCandidate {
  rank: number;
  title: string;
  confidence: "high" | "medium" | "low";
  category: string;
  affectedAssets: string[];
  evidence: { layer: string; asset: string; detail: string }[];
  nextChecks: string[];
}

export interface TriageScopeSnapshot {
  service?: string;
  group?: string;
  env?: string;
  since?: string;
  hostIds?: number[];
  kubeContexts?: string[];
  dbIds?: string[];
  mqIds?: string[];
  obsIds?: string[];
  httpUrls?: string[];
}

export interface SystemTriageReport {
  incidentId: string;
  title: string;
  scopeLabel: string;
  since?: string;
  requestScope?: TriageScopeSnapshot;
  severity: "critical" | "warning" | "incomplete" | "healthy";
  elapsedMs: number;
  topologyUsed?: {
    serviceId: string;
    serviceName: string;
    confirmed: boolean;
    hostIds: number[];
    hostGroups: string[];
    kubeContexts: string[];
    dbIds: string[];
    mqIds: string[];
    obsIds: string[];
    httpUrls: string[];
    unconfirmedEdgeCount: number;
  };
  overview: {
    hosts: LayerSummaryCounts;
    kubernetes: LayerSummaryCounts;
    databases: LayerSummaryCounts;
    infra: LayerSummaryCounts;
  };
  hosts?: GroupTriageReport;
  kube?: {
    elapsedMs: number;
    totalClusters: number;
    healthy: number;
    warning: number;
    critical: number;
    unreachable: number;
    clusters: {
      context: string;
      env: string;
      status: string;
      totalNodes: number;
      totalPods: number;
      notReadyNodes: { name: string; status: string; conditions: string[] }[];
      unhealthyPods: { namespace: string; name: string; reason: string; restarts: number; ready: string }[];
      warningEvents: { namespace: string; object: string; reason: string; count: number; message: string }[];
      pendingPvcs: string[];
      gaps: string[];
    }[];
    gaps: string[];
  };
  databases: LayerAssetCheck[];
  infra: LayerAssetCheck[];
  rootCauseCandidates: RootCauseCandidate[];
  timeline: IncidentTimelineEvent[];
  denied: DeniedTarget[];
  gaps: string[];
}

export interface IncidentSnapshotSummary {
  id: string;
  title: string;
  scopeLabel: string;
  serviceId: string;
  severity: string;
  createdAt: string;
  report: SystemTriageReport;
}

export interface MetricSeriesPoint {
  timestamp: number;
  value: number;
}

export interface MetricCompareOutcome {
  metricName: string;
  direction: "lower_is_better" | "higher_is_better" | string;
  windowMins: number;
  canaryQuery: string;
  baselineQuery: string;
  canaryAvg: number;
  baselineAvg: number;
  canaryLatest: number;
  baselineLatest: number;
  absDelta: number;
  relativeDeltaPct?: number | null;
  thresholdSummary: string;
  canarySeries: MetricSeriesPoint[];
  baselineSeries: MetricSeriesPoint[];
  seriesAggregation?: string;
  canarySeriesCount?: number;
  baselineSeriesCount?: number;
  sampleCount?: number;
  observedSecs?: number | null;
  minObservationSecs?: number | null;
  trafficValue?: number | null;
  minTraffic?: number | null;
  status?: "passed" | "failed" | "inconclusive" | string;
  inconclusiveReasons?: string[];
}

export interface BusinessVerifySpec {
  kind: "http" | "command" | "docker" | "metric_compare";
  label: string;
  url?: string;
  expectedStatus?: number;
  maxLatencyMs?: number;
  command?: string;
  containerName?: string;
  expectedContains?: string;
  obsConnectionId?: string;
  promUrl?: string;
  metricName?: string;
  canaryQuery?: string;
  baselineQuery?: string;
  windowMins?: number;
  direction?: "lower_is_better" | "higher_is_better";
  maxRelativeDegradationPct?: number;
  maxAbsDelta?: number;
  minObservationSecs?: number;
  minSamples?: number;
  trafficQuery?: string;
  minTraffic?: number;
  seriesAggregation?: "auto" | "max" | "min" | "avg" | "sum" | "p95";
}

export interface TraceSpanInput {
  spanId?: string;
  parentSpanId?: string | null;
  service: string;
  operation: string;
  layer?: string;
  podName?: string;
  host?: string;
  startOffsetMs?: number;
  durationMs: number;
  timestamp?: string;
  status?: string;
  httpStatus?: number;
  sqlStatement?: string;
  dbWaitEvent?: string;
  errorMessage?: string;
  evidence?: string;
  source?: string;
}

export interface ReleaseEventInput {
  service: string;
  namespace?: string;
  revision?: string;
  image?: string;
  replicaSet?: string;
  releasedAt: string;
}

export interface TraceSpanNode {
  spanId: string;
  parentSpanId?: string;
  depth: number;
  service: string;
  operation: string;
  layer: string;
  podName?: string;
  host?: string;
  startOffsetMs: number;
  durationMs: number;
  selfMs: number;
  sharePct: number;
  isCriticalBottleneck: boolean;
  status: "ok" | "slow" | "error" | string;
  timestamp?: string;
  timeSource: "event_time" | "observed_time" | string;
  httpStatus?: number;
  sqlStatement?: string;
  dbWaitEvent?: string;
  errorMessage?: string;
  evidence?: string;
  source: string;
  correlation?: string;
}

export interface ReleaseAlignmentItem {
  service: string;
  namespace?: string;
  revision?: string;
  image?: string;
  replicaSet?: string;
  releasedAt: string;
  deltaBeforeTraceSecs?: number;
  suspectRecentRelease: boolean;
  summary: string;
}

export interface TraceRootCause {
  rank: number;
  title: string;
  layer: string;
  service: string;
  spanId: string;
  attributionMs: number;
  sharePct: number;
  confidence: "high" | "medium" | "low" | string;
  evidenceSummary: string;
  rawEvidence?: string;
  nextCheck: string;
  correlation?: string;
}

export interface ConcurrentDbAnomaly {
  id: string;
  dbId: string;
  dbName: string;
  dbType: string;
  host: string;
  waitEvent: string;
  durationMs: number;
  sqlStatement?: string;
  timestamp?: string;
  correlation: string;
  reason: string;
  evidence: string;
}

export interface TraceDiagnoseReport {
  traceId: string;
  status: "ok" | "slow" | "error" | "no_data" | string;
  totalDurationMs: number;
  traceStartTime: string;
  summary: string;
  layerBreakdownMs: Record<string, number>;
  spans: TraceSpanNode[];
  rootCauses: TraceRootCause[];
  concurrentDbAnomalies?: ConcurrentDbAnomaly[];
  releaseAlignments: ReleaseAlignmentItem[];
  timeline: {
    timestamp: string;
    offsetMs: number;
    timeSource: string;
    layer: string;
    asset: string;
    severity: string;
    summary: string;
    spanId?: string;
  }[];
  sourcesUsed: string[];
  gaps: string[];
  elapsedMs: number;
  isSample?: boolean;
}

export interface CostDeltaAttribution {
  totalDeltaUsd: number;
  dedicatedDeltaUsd: number;
  sharedDeltaUsd: number;
  volumeGrowthUsd: number;
  replicaGrowthUsd: number;
  instanceTypeChangeUsd: number;
  idleCapacityDeltaUsd: number;
  primaryDriver: string;
  primaryDriverLabel: string;
}

export interface SharedResourceAllocationItem {
  assetId: string;
  label: string;
  kind: string;
  totalPoolUsd: number;
  prevAllocatedUsd: number;
  currAllocatedUsd: number;
  deltaUsd: number;
  sharePct: number;
  allocationBasis: string;
  dataSource?: "actual" | "configured" | "estimated" | string;
}

export interface WorkloadCostBreakdownItem {
  assetId: string;
  label: string;
  kind: string;
  clusterOrGroup: string;
  prevCostUsd: number;
  currCostUsd: number;
  deltaUsd: number;
  prevReplicas: number;
  currReplicas: number;
  prevInstanceType: string;
  currInstanceType: string;
  prevIdlePct: number;
  currIdlePct: number;
  pricingSource?: "actual" | "configured" | "estimated" | string;
  idleSource?: "actual" | "configured" | "estimated" | string;
  dataSource?: "actual" | "configured" | "estimated" | "mixed" | string;
}

export interface ServiceBusinessCostSummary {
  serviceName: string;
  env: string;
  windowHours: number;
  volumeUnit: string;
  prevVolume: number;
  currVolume: number;
  volumeDeltaPct?: number | null;
  prevDedicatedUsd: number;
  currDedicatedUsd: number;
  prevSharedUsd: number;
  currSharedUsd: number;
  prevTotalUsd: number;
  currTotalUsd: number;
  totalDeltaUsd: number;
  totalDeltaPct?: number | null;
  prevCostPer10kUsd?: number | null;
  currCostPer10kUsd?: number | null;
  unitCostDeltaPct?: number | null;
  verdict: "healthy_growth" | "efficiency_regression" | "optimized" | "stable" | string;
  verdictLabel: string;
  attribution: CostDeltaAttribution;
  workloads: WorkloadCostBreakdownItem[];
  sharedAllocations: SharedResourceAllocationItem[];
  dataSource?: "actual" | "configured" | "estimated" | "mixed" | string;
  volumeSource?: "actual" | "configured" | "estimated" | string;
  estimatedSharePct?: number;
}

export interface CostDataProvenanceSummary {
  actualUsd: number;
  configuredUsd: number;
  estimatedUsd: number;
  actualPct: number;
  configuredPct: number;
  estimatedPct: number;
  hasEstimatedDefaults: boolean;
  defaultAssumptions: string[];
  disclaimer: string;
}

export interface BusinessCostReport {
  windowHours: number;
  totalPrevUsd: number;
  totalCurrUsd: number;
  totalDeltaUsd: number;
  totalDeltaPct?: number | null;
  services: ServiceBusinessCostSummary[];
  provenance?: CostDataProvenanceSummary;
  dataSources: string[];
  gaps: string[];
  elapsedMs: number;
}

export interface ChangePlan {
  id: string;
  title: string;
  reason: string;
  impact: string;
  env: string;
  riskLevel: "safe" | "cautious" | "dangerous";
  riskReason: string;
  state:
    | "pending_approval"
    | "approved"
    | "executing"
    | "executed_unverified"
    | "observing"
    | "canary_verified"
    | "rolling"
    | "completed"
    | "paused_failed"
    | "rolling_back"
    | "rollback_partial_failed"
    | "rollback_failed"
    | "rolled_back";
  command: string;
  preCheckCommand?: string;
  rollbackCommand?: string;
  rollbackUnavailableReason?: string;
  canaryRequired: boolean;
  requiresHumanApproval: boolean;
  targets: {
    hostId: number;
    alias: string;
    host: string;
    port: number;
    env: string;
    groupName: string;
    batchIndex: number;
    isCanary: boolean;
  }[];
  verifySpecs: BusinessVerifySpec[];
  executedHostIds: number[];
  deployedHostIds?: number[];
  failedDeployHostIds?: number[];
  rollbackSucceededHostIds?: number[];
  rollbackFailedHostIds?: number[];
  lastExecutedAtMs?: number | null;
  currentBatch: number;
  stepLogs: {
    step: string;
    timestampMs: number;
    hostId: number;
    alias: string;
    ok: boolean;
    exitCode?: number | null;
    output: string;
  }[];
  lastVerify?: {
    passed: boolean;
    status?: "passed" | "failed" | "inconclusive" | string;
    inconclusiveCount?: number;
    rollbackRecommended: boolean;
    summary: string;
    elapsedMs: number;
    checks: {
      kind: string;
      label: string;
      target: string;
      passed: boolean;
      status?: "passed" | "failed" | "inconclusive" | string;
      durationMs: number;
      detail: string;
      metricComparison?: MetricCompareOutcome | null;
    }[];
  };
  createdAtMs: number;
}

export interface InvestigationEvidence {
  id: string;
  layer: string;
  asset: string;
  summary: string;
  detail?: string;
  timestamp: string;
  confirmed: boolean;
}

export type InvestigationStatus = "active" | "resolved" | "no_change_needed";

export interface InvestigationRecord {
  id: string;
  title: string;
  serviceName: string;
  env: string;
  scopeKind: "object" | "related" | "all" | string;
  scopeLabel: string;
  groupName?: string | null;
  targetHostIds: number[];
  targetKubeContexts: string[];
  targetDbIds: string[];
  targetObsIds?: string[];
  targetMqIds?: string[];
  targetHttpUrls?: string[];
  timeWindow: string;
  origin: string;
  status: InvestigationStatus | string;
  operator?: string;
  triageIncidentId?: string | null;
  traceId?: string | null;
  changePlanId?: string | null;
  confirmedFacts: string[];
  openLeads: string[];
  nextSteps: string[];
  evidence: InvestigationEvidence[];
  createdAtMs: number;
  updatedAtMs: number;
}

export interface InvestigationInput {
  id?: string;
  title: string;
  serviceName?: string;
  env?: string;
  scopeKind?: string;
  scopeLabel?: string;
  groupName?: string | null;
  targetHostIds?: number[];
  targetKubeContexts?: string[];
  targetDbIds?: string[];
  targetObsIds?: string[];
  targetMqIds?: string[];
  targetHttpUrls?: string[];
  timeWindow?: string;
  origin?: string;
  status?: InvestigationStatus;
  operator?: string;
  triageIncidentId?: string | null;
  traceId?: string | null;
  changePlanId?: string | null;
  confirmedFacts?: string[];
  openLeads?: string[];
  nextSteps?: string[];
  evidence?: InvestigationEvidence[];
}

export interface InvestigationHandoffPreview {
  investigationId: string;
  title: string;
  markdown: string;
  redactedItems: number;
  generatedAtMs: number;
}

export const opsEngineIpc = {
  scopeGet: () => invoke<AgentOpsScopeConfig>("ops_engine_scope_get"),
  scopeSave: (config: AgentOpsScopeConfig) =>
    invoke<AgentOpsScopeConfig>("ops_engine_scope_save", { config }),
  inventory: (opts?: { group?: string; env?: string }) =>
    invoke<SystemInventoryReport>("ops_engine_inventory", {
      group: opts?.group || null,
      env: opts?.env || null,
    }),
  groupTriage: (opts?: { group?: string; env?: string; hostIds?: number[]; timeoutSecs?: number }) =>
    invoke<GroupTriageReport>("ops_engine_group_triage", {
      group: opts?.group || null,
      env: opts?.env || null,
      hostIds: opts?.hostIds?.length ? opts.hostIds : null,
      timeoutSecs: opts?.timeoutSecs ?? null,
    }),
  compare: (opts: {
    group?: string;
    hostIds?: number[];
    hostAliases?: string[];
    command?: string;
    timeoutSecs?: number;
  }) =>
    invoke<CompareReport>("ops_engine_compare", {
      group: opts.group || null,
      hostIds: opts.hostIds?.length ? opts.hostIds : null,
      hostAliases: opts.hostAliases?.length ? opts.hostAliases : null,
      command: opts.command?.trim() || null,
      timeoutSecs: opts.timeoutSecs ?? null,
    }),
  systemTriage: (req: {
    service?: string;
    group?: string;
    env?: string;
    symptom?: string;
    since?: string;
    hostIds?: number[];
    kubeContexts?: string[];
    dbIds?: string[];
    mqIds?: string[];
    obsIds?: string[];
    httpUrls?: string[];
    includeUnconfirmedTopology?: boolean;
    timeoutSecs?: number;
  }) =>
    invoke<SystemTriageReport>("ops_engine_system_triage", {
      req: {
        service: req.service || null,
        group: req.group || null,
        env: req.env || null,
        symptom: req.symptom || null,
        ...(req.since?.trim() ? { since: req.since.trim() } : {}),
        hostIds: req.hostIds ?? [],
        kubeContexts: req.kubeContexts ?? [],
        dbIds: req.dbIds ?? [],
        mqIds: req.mqIds ?? [],
        obsIds: req.obsIds ?? [],
        httpUrls: req.httpUrls ?? [],
        includeUnconfirmedTopology: req.includeUnconfirmedTopology ?? true,
        timeoutSecs: req.timeoutSecs ?? 20,
      },
    }),
  incidentsList: (query?: string, limit = 20) =>
    invoke<IncidentSnapshotSummary[]>("ops_engine_incidents_list", {
      query: query?.trim() || null,
      limit,
    }),
  incidentGet: (id: string) => invoke<IncidentSnapshotSummary>("ops_engine_incident_get", { id }),
  topologyList: (includeDiscovered = true) =>
    invoke<TopologyQueryReport>("ops_topology_list", { includeDiscovered }),
  topologySave: (input: ServiceTopologyInput) => invoke<ServiceTopology>("ops_topology_save", { input }),
  topologyDelete: (id: string) => invoke<boolean>("ops_topology_delete", { id }),
  topologyConfirmEdge: (edgeId: string, confirmed: boolean) =>
    invoke<boolean>("ops_topology_confirm_edge", { edgeId, confirmed }),
  changePlanList: (limit = 20) => invoke<ChangePlan[]>("ops_change_plan_list", { limit }),
  changePlanCreate: (input: {
    title: string;
    reason: string;
    impact: string;
    command: string;
    preCheckCommand?: string;
    rollbackCommand?: string;
    rollbackUnavailableReason?: string;
    group?: string;
    hostIds?: number[];
    verifySpecs: BusinessVerifySpec[];
    canaryFirst?: boolean;
  }) =>
    invoke<ChangePlan>("ops_change_plan_create", {
      input: {
        title: input.title,
        reason: input.reason,
        impact: input.impact,
        command: input.command,
        preCheckCommand: input.preCheckCommand || null,
        rollbackCommand: input.rollbackCommand || null,
        rollbackUnavailableReason: input.rollbackUnavailableReason || null,
        group: input.group || null,
        hostIds: input.hostIds ?? [],
        hostAliases: [],
        verifySpecs: input.verifySpecs,
        canaryFirst: input.canaryFirst ?? true,
      },
    }),
  changePlanRunStep: (
    planId: string,
    action: "approve" | "canary" | "batch" | "retry_failed" | "verify" | "rollback",
    confirmation:
      | "APPROVE_PLAN"
      | "APPROVE_CANARY"
      | "APPROVE_NEXT_BATCH"
      | "APPROVE_RETRY_FAILED"
      | "RUN_VERIFY"
      | "APPROVE_ROLLBACK",
    verifySpecs?: BusinessVerifySpec[],
  ) =>
    invoke<ChangePlan>("ops_change_plan_run_step", {
      planId,
      action,
      confirmation,
      ...(verifySpecs && verifySpecs.length > 0 ? { verifySpecs } : {}),
    }),
  traceDiagnose: (req: {
    traceId?: string;
    url?: string;
    service?: string;
    obsId?: string;
    dbId?: string;
    kubeContext?: string;
    kubeNamespace?: string;
    deployments?: string[];
    spans?: TraceSpanInput[];
    releaseEvents?: ReleaseEventInput[];
    timeoutSecs?: number;
    offlineSample?: boolean;
    sampleConcurrentDbAnomalies?: ConcurrentDbAnomaly[];
  }) =>
    invoke<TraceDiagnoseReport>("ops_engine_trace_diagnose", {
      req: {
        traceId: req.traceId?.trim() || null,
        url: req.url?.trim() || null,
        service: req.service?.trim() || null,
        obsId: req.obsId?.trim() || null,
        dbId: req.dbId?.trim() || null,
        kubeContext: req.kubeContext?.trim() || null,
        kubeNamespace: req.kubeNamespace?.trim() || null,
        deployments: req.deployments ?? [],
        spans: req.spans ?? [],
        releaseEvents: req.releaseEvents ?? [],
        timeoutSecs: req.timeoutSecs ?? 15,
        ...(req.offlineSample ? { offlineSample: true } : {}),
        ...(req.offlineSample && req.sampleConcurrentDbAnomalies?.length
          ? { sampleConcurrentDbAnomalies: req.sampleConcurrentDbAnomalies }
          : {}),
      },
    }),
  businessCost: (req?: {
    service?: string;
    env?: string;
    windowHours?: number;
    obsConnectionId?: string;
    promUrl?: string;
    services?: unknown[];
    sharedResources?: unknown[];
  }) =>
    invoke<BusinessCostReport>("ops_engine_business_cost", {
      req: {
        service: req?.service?.trim() || null,
        env: req?.env?.trim() || null,
        windowHours: req?.windowHours ?? 24,
        obsConnectionId: req?.obsConnectionId?.trim() || null,
        promUrl: req?.promUrl?.trim() || null,
        services: req?.services ?? [],
        sharedResources: req?.sharedResources ?? [],
      },
    }),
  investigationList: (limit = 30) => invoke<InvestigationRecord[]>("ops_investigation_list", { limit }),
  investigationSave: (input: InvestigationInput) =>
    invoke<InvestigationRecord>("ops_investigation_save", {
      input: {
        id: input.id || null,
        title: input.title,
        serviceName: input.serviceName ?? "",
        env: input.env ?? "all",
        scopeKind: input.scopeKind ?? "all",
        scopeLabel: input.scopeLabel ?? "",
        groupName: input.groupName ?? null,
        targetHostIds: input.targetHostIds ?? [],
        targetKubeContexts: input.targetKubeContexts ?? [],
        targetDbIds: input.targetDbIds ?? [],
        ...(input.targetObsIds?.length ? { targetObsIds: input.targetObsIds } : {}),
        ...(input.targetMqIds?.length ? { targetMqIds: input.targetMqIds } : {}),
        ...(input.targetHttpUrls?.length ? { targetHttpUrls: input.targetHttpUrls } : {}),
        timeWindow: input.timeWindow ?? "1h",
        origin: input.origin ?? "workbench",
        status: input.status ?? "active",
        ...(input.operator?.trim() ? { operator: input.operator.trim() } : {}),
        triageIncidentId: input.triageIncidentId ?? null,
        traceId: input.traceId ?? null,
        changePlanId: input.changePlanId ?? null,
        confirmedFacts: input.confirmedFacts ?? [],
        openLeads: input.openLeads ?? [],
        nextSteps: input.nextSteps ?? [],
        evidence: input.evidence ?? [],
      },
    }),
  investigationDelete: (id: string) => invoke<boolean>("ops_investigation_delete", { id }),
  investigationHandoff: (id: string) =>
    invoke<InvestigationHandoffPreview>("ops_investigation_handoff", { id }),
};
