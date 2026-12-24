import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  Activity,
  AlertTriangle,
  Boxes,
  CheckCircle2,
  Clock,
  Database,
  GitCompare,
  Layers,
  Loader2,
  MessageSquare,
  RefreshCw,
  Search,
  Send,
  Server,
  ShieldCheck,
  SlidersHorizontal,
  Sparkles,
  X,
  XCircle,
} from "lucide-react";
import { Select } from "../Select";
import {
  opsEngineIpc,
  type AgentOpsScopeConfig,
  type AiOpsPrefill,
  type ChangePlan,
  type IncidentSnapshotSummary,
  type InvestigationRecord,
  type SystemInventoryReport,
  type SystemTriageReport,
  type TopologyQueryReport,
  type TriageScopeSnapshot,
} from "../../lib/opsEngineIpc";
import { batchChat } from "../../lib/batch";
import { useI18nStore } from "../../lib/i18n";
import { useToastStore } from "../../stores/toast";
import { errMsg } from "../../lib/error";
import { AiOpsChatTab } from "./AiOpsChatTab";
import { AiOpsTraceTab } from "./AiOpsTraceTab";
import { AiOpsCompareTab } from "./AiOpsCompareTab";
import { AiOpsTopologyTab } from "./AiOpsTopologyTab";
import { AiOpsCostTab } from "./AiOpsCostTab";
import { AiOpsChangesTab, type ChangeDraftPrefill } from "./AiOpsChangesTab";
import { AiOpsServiceHubTab } from "./AiOpsServiceHubTab";
import {
  InvestigationContextBar,
  type ReturnOriginInfo,
  type SnapshotFrozenInfo,
} from "./InvestigationContextBar";
import { useAiOpsChatStore } from "../../stores/aiOpsChat";

interface Props {
  initialPrefill?: AiOpsPrefill | null;
  onPrefillConsumed?: () => void;
  onActiveTabChange?: (tab: WorkbenchTab) => void;
  returnOrigin?: ReturnOriginInfo | null;
  onClose?: () => void;
}

export type WorkbenchTab =
  | "service"
  | "chat"
  | "triage"
  | "trace"
  | "compare"
  | "topology"
  | "cost"
  | "changes";

type TargetFilterState = {
  hostIds?: number[];
  kubeContexts?: string[];
  dbIds?: string[];
  obsIds?: string[];
  mqIds?: string[];
  httpUrls?: string[];
};

function normalizeScopeSignature(
  scopeKey: string,
  envFilter: string,
  targetFilter: TargetFilterState | null,
): string {
  const normArr = <T extends string | number>(arr?: T[]) =>
    arr && arr.length > 0 ? [...arr].map(String).sort().join(",") : "";
  return [
    scopeKey,
    envFilter || "all",
    normArr(targetFilter?.hostIds),
    normArr(targetFilter?.kubeContexts),
    normArr(targetFilter?.dbIds),
    normArr(targetFilter?.obsIds),
    normArr(targetFilter?.mqIds),
    normArr(targetFilter?.httpUrls),
  ].join("|");
}

interface SnapshotScopeResolution {
  kind: "explicit" | "global" | "unresolvable";
  scope: TriageScopeSnapshot;
}

function resolveSnapshotScope(
  report: SystemTriageReport | null | undefined,
  fallbackScopeLabel?: string,
): SnapshotScopeResolution {
  if (report?.requestScope) {
    const rs = report.requestScope;
    const hasExplicitTarget = Boolean(
      rs.service ||
        rs.group ||
        rs.env ||
        rs.hostIds?.length ||
        rs.kubeContexts?.length ||
        rs.dbIds?.length ||
        rs.mqIds?.length ||
        rs.obsIds?.length ||
        rs.httpUrls?.length,
    );
    return {
      kind: hasExplicitTarget ? "explicit" : "global",
      scope: {
        ...rs,
        since: rs.since ?? report.since,
      },
    };
  }
  const out: TriageScopeSnapshot = {};
  if (report?.since) out.since = report.since;
  if (report?.topologyUsed?.serviceName) {
    out.service = report.topologyUsed.serviceName;
    return { kind: "explicit", scope: out };
  }
  const hostGroups = Array.from(
    new Set((report?.hosts?.nodes ?? []).map((n) => n.groupName).filter(Boolean)),
  );
  const label = (report?.scopeLabel || fallbackScopeLabel || "").trim();
  const svcMatch = label.match(/^服务「(.+)」$/) || label.match(/^Service:\s*(.+)$/i);
  if (svcMatch) {
    out.service = svcMatch[1].trim();
    return { kind: "explicit", scope: out };
  }
  const grpMatch =
    label.match(/^(?:主机)?分组「(.+)」$/) ||
    label.match(/^(?:主机)?分组[：:]\s*(.+)$/) ||
    label.match(/^(?:Host\s+)?Group:\s*(.+)$/i);
  if (grpMatch) {
    out.group = grpMatch[1].trim();
    return { kind: "explicit", scope: out };
  }
  const envMatch = label.match(/^环境「(.+)」$/);
  if (envMatch) {
    out.env = envMatch[1].toLowerCase();
    return { kind: "explicit", scope: out };
  }
  // Legacy object-pinned snapshots without structured requestScope cannot safely recover exact IDs;
  // fail closed instead of expanding to a global scan of all authorized resources.
  if (label.startsWith("指定对象") || /^(?:Pinned|Host:|K8s:|DB:|Obs:|MQ:|HTTP:)/i.test(label)) {
    return { kind: "unresolvable", scope: out };
  }
  if (hostGroups.length === 1 && !label.includes("全系统")) {
    out.group = hostGroups[0];
    return { kind: "explicit", scope: out };
  }
  if (label === "全系统已授权资源" || /^All authorized/i.test(label)) {
    return { kind: "global", scope: out };
  }
  return { kind: "unresolvable", scope: out };
}

function buildTargetFilterFromScope(scope: TriageScopeSnapshot | null | undefined): TargetFilterState | null {
  if (!scope) return null;
  const hasAny = Boolean(
    scope.hostIds?.length ||
      scope.kubeContexts?.length ||
      scope.dbIds?.length ||
      scope.obsIds?.length ||
      scope.mqIds?.length ||
      scope.httpUrls?.length,
  );
  if (!hasAny) return null;
  return {
    hostIds: scope.hostIds?.length ? [...scope.hostIds] : undefined,
    kubeContexts: scope.kubeContexts?.length ? [...scope.kubeContexts] : undefined,
    dbIds: scope.dbIds?.length ? [...scope.dbIds] : undefined,
    obsIds: scope.obsIds?.length ? [...scope.obsIds] : undefined,
    mqIds: scope.mqIds?.length ? [...scope.mqIds] : undefined,
    httpUrls: scope.httpUrls?.length ? [...scope.httpUrls] : undefined,
  };
}

function buildInvTargetFilter(inv: InvestigationRecord): TargetFilterState | null {
  const hasAny = Boolean(
    inv.targetHostIds.length ||
      inv.targetKubeContexts.length ||
      inv.targetDbIds.length ||
      inv.targetObsIds?.length ||
      inv.targetMqIds?.length ||
      inv.targetHttpUrls?.length,
  );
  if (!hasAny) return null;
  return {
    hostIds: inv.targetHostIds.length ? [...inv.targetHostIds] : undefined,
    kubeContexts: inv.targetKubeContexts.length ? [...inv.targetKubeContexts] : undefined,
    dbIds: inv.targetDbIds.length ? [...inv.targetDbIds] : undefined,
    obsIds: inv.targetObsIds?.length ? [...inv.targetObsIds] : undefined,
    mqIds: inv.targetMqIds?.length ? [...inv.targetMqIds] : undefined,
    httpUrls: inv.targetHttpUrls?.length ? [...inv.targetHttpUrls] : undefined,
  };
}

function mergeDefinedScope(
  base: TriageScopeSnapshot | undefined,
  overlay: TriageScopeSnapshot | undefined,
): TriageScopeSnapshot {
  const out: TriageScopeSnapshot = { ...(base ?? {}) };
  if (!overlay) return out;
  if (overlay.service) out.service = overlay.service;
  if (overlay.group) out.group = overlay.group;
  if (overlay.env) out.env = overlay.env;
  if (overlay.since) out.since = overlay.since;
  if (overlay.hostIds?.length) out.hostIds = [...overlay.hostIds];
  if (overlay.kubeContexts?.length) out.kubeContexts = [...overlay.kubeContexts];
  if (overlay.dbIds?.length) out.dbIds = [...overlay.dbIds];
  if (overlay.obsIds?.length) out.obsIds = [...overlay.obsIds];
  if (overlay.mqIds?.length) out.mqIds = [...overlay.mqIds];
  if (overlay.httpUrls?.length) out.httpUrls = [...overlay.httpUrls];
  return out;
}

function deriveReportScopeInfo(report: SystemTriageReport | null | undefined, fallbackScopeLabel?: string) {
  const resolution = resolveSnapshotScope(report, fallbackScopeLabel);
  const hostEnvs = new Set(
    [
      ...(report?.hosts?.nodes ?? []).map((n) => n.env),
      ...(report?.kube?.clusters ?? []).map((c) => c.env),
      ...(report?.databases ?? []).map((d) => d.env),
      ...(report?.infra ?? []).map((i) => i.env),
    ]
      .map((e) => e?.trim().toLowerCase())
      .filter((e): e is string => Boolean(e)),
  );
  const derivedScopeKey = resolution.scope.service
    ? `service:${resolution.scope.service}`
    : resolution.scope.group
      ? `group:${resolution.scope.group}`
      : "all";
  const derivedEnv =
    resolution.scope.env?.trim().toLowerCase() || (hostEnvs.size === 1 ? Array.from(hostEnvs)[0] : "all");
  const derivedTarget = buildTargetFilterFromScope(resolution.scope);
  const sig =
    resolution.kind === "unresolvable"
      ? `__unresolvable__:${report?.incidentId || "snapshot"}`
      : normalizeScopeSignature(derivedScopeKey, derivedEnv, derivedTarget);
  return {
    resolution,
    scopeKey: derivedScopeKey,
    env: derivedEnv,
    targetFilter: derivedTarget,
    hostEnvs,
    sig,
  };
}

function isReportAlignedWithScope(
  report: SystemTriageReport | null | undefined,
  reportSigRef: string,
  currentSig: string,
  envFilter: string,
  fallbackScopeLabel?: string,
): boolean {
  if (!report) return false;
  const derived = deriveReportScopeInfo(report, fallbackScopeLabel);
  const effectiveSig = reportSigRef || derived.sig;
  if (!effectiveSig || effectiveSig !== currentSig) return false;
  if (envFilter !== "all") {
    if (derived.env !== "all" && derived.env !== envFilter) return false;
    if (derived.hostEnvs.size > 0 && Array.from(derived.hostEnvs).some((e) => e !== envFilter)) {
      return false;
    }
  }
  return true;
}

export function AiOpsWorkbench({
  initialPrefill,
  onPrefillConsumed,
  onActiveTabChange,
  returnOrigin,
}: Props) {
  const t = useI18nStore((s) => s.t);

  const [tab, setTab] = useState<WorkbenchTab>(initialPrefill?.tab ?? "triage");
  useEffect(() => {
    onActiveTabChange?.(tab);
  }, [tab, onActiveTabChange]);
  const [visitedTabs, setVisitedTabs] = useState<Set<WorkbenchTab>>(() => new Set([tab]));
  useEffect(() => {
    setVisitedTabs((prev) => {
      if (prev.has(tab)) return prev;
      const next = new Set(prev);
      next.add(tab);
      return next;
    });
  }, [tab]);
  const [scopeKey, setScopeKey] = useState<string>("all");
  const [envFilter, setEnvFilter] = useState<string>("all");
  const [inventory, setInventory] = useState<SystemInventoryReport | null>(null);
  const [topology, setTopology] = useState<TopologyQueryReport | null>(null);
  const [incidents, setIncidents] = useState<IncidentSnapshotSummary[]>([]);
  const [incidentQuery, setIncidentQuery] = useState("");
  const [plans, setPlans] = useState<ChangePlan[]>([]);
  const [scopePolicy, setScopePolicy] = useState<AgentOpsScopeConfig | null>(null);
  const [policyOpen, setPolicyOpen] = useState(false);

  const [triageReport, setTriageReport] = useState<SystemTriageReport | null>(null);
  const [triaging, setTriaging] = useState(false);
  const [promptInput, setPromptInput] = useState("");
  const [aiAnalysis, setAiAnalysis] = useState("");
  const [aiError, setAiError] = useState("");
  const [aiLoading, setAiLoading] = useState(false);

  const [compareSeedHostIds, setCompareSeedHostIds] = useState<number[] | undefined>(undefined);
  const [compareSeedGroup, setCompareSeedGroup] = useState<string | undefined>(undefined);
  const [selectedPlanId, setSelectedPlanId] = useState<string | undefined>(undefined);
  const [topoCreateToken, setTopoCreateToken] = useState(0);
  const [traceDemoToken, setTraceDemoToken] = useState(0);
  const [targetFilter, setTargetFilter] = useState<TargetFilterState | null>(null);
  const [changeDraftPrefill, setChangeDraftPrefill] = useState<ChangeDraftPrefill | null>(null);
  const [investigations, setInvestigations] = useState<InvestigationRecord[]>([]);
  const [activeInvestigationId, setActiveInvestigationId] = useState<string>(() => {
    try {
      return localStorage.getItem("conch.aiops.activeInvestigationId") ?? "";
    } catch {
      return "";
    }
  });
  const [savingInvestigation, setSavingInvestigation] = useState(false);
  const [timeWindow, setTimeWindow] = useState<string>("1h");
  const [lastTraceId, setLastTraceId] = useState<string>("");
  const [snapshotFrozen, setSnapshotFrozen] = useState<SnapshotFrozenInfo | null>(null);
  const snapshotFrozenRef = useRef<SnapshotFrozenInfo | null>(null);
  snapshotFrozenRef.current = snapshotFrozen;
  const [historyDrawerOpen, setHistoryDrawerOpen] = useState(false);
  const lastLiveTriageRef = useRef<{ report: SystemTriageReport; sig: string } | null>(null);
  const triageScopeSigRef = useRef<string>("");
  const triageRequestSeqRef = useRef<number>(0);
  const historyReqSeqRef = useRef<number>(0);
  const historyTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  useEffect(() => {
    return () => {
      if (historyTimerRef.current) clearTimeout(historyTimerRef.current);
    };
  }, []);
  const restoredInvOnceRef = useRef(false);
  const policyPopoverRef = useRef<HTMLDivElement | null>(null);
  const autoRunConsumedRef = useRef(false);
  const lastConsumedPrefillRef = useRef<AiOpsPrefill | null>(null);

  const activeInvestigation = useMemo(
    () => investigations.find((inv) => inv.id === activeInvestigationId) ?? null,
    [investigations, activeInvestigationId],
  );

  const detachActiveInvestigation = useCallback((clearLinkedArtifacts = true) => {
    restoredInvOnceRef.current = true;
    setActiveInvestigationId("");
    try {
      localStorage.removeItem("conch.aiops.activeInvestigationId");
    } catch {
      /* ignore storage failure */
    }
    if (clearLinkedArtifacts) {
      setLastTraceId("");
      setSelectedPlanId(undefined);
    }
  }, []);

  const transitionScope = useCallback(
    (nextScopeKey: string, nextTargetFilter: TargetFilterState | null, nextEnvFilter?: string) => {
      restoredInvOnceRef.current = true;
      const targetEnv = nextEnvFilter ?? envFilter;
      const prevSig = normalizeScopeSignature(scopeKey, envFilter, targetFilter);
      const nextSig = normalizeScopeSignature(nextScopeKey, targetEnv, nextTargetFilter);
      setScopeKey(nextScopeKey);
      setTargetFilter(nextTargetFilter);
      if (nextEnvFilter !== undefined) setEnvFilter(nextEnvFilter);
      if (prevSig !== nextSig) {
        triageRequestSeqRef.current += 1;
        setTriaging(false);
        setTriageReport(null);
        snapshotFrozenRef.current = null;
        setSnapshotFrozen(null);
        setAiAnalysis("");
        setAiError("");
        triageScopeSigRef.current = "";
        lastLiveTriageRef.current = null;
        if (activeInvestigation) {
          const invScopeKey = activeInvestigation.serviceName
            ? `service:${activeInvestigation.serviceName}`
            : activeInvestigation.groupName
              ? `group:${activeInvestigation.groupName}`
              : "all";
          const invTarget = buildInvTargetFilter(activeInvestigation);
          const invSig = normalizeScopeSignature(invScopeKey, activeInvestigation.env || "all", invTarget);
          if (activeInvestigation.status !== "active" || invSig !== nextSig) {
            detachActiveInvestigation(true);
          }
        }
      }
    },
    [scopeKey, envFilter, targetFilter, activeInvestigation, detachActiveInvestigation],
  );

  const [metadataLoading, setMetadataLoading] = useState(true);
  const [metadataErrors, setMetadataErrors] = useState<{ inventory?: string; topology?: string }>({});

  const loadAllMetadata = useCallback(async () => {
    setMetadataLoading(true);
    const [invRes, topoRes, incRes, planRes, polRes, investigationRes] = await Promise.allSettled([
      opsEngineIpc.inventory(),
      opsEngineIpc.topologyList(true),
      opsEngineIpc.incidentsList(undefined, 20),
      opsEngineIpc.changePlanList(20),
      opsEngineIpc.scopeGet(),
      opsEngineIpc.investigationList(30),
    ]);
    const nextErrors: { inventory?: string; topology?: string } = {};
    if (invRes.status === "fulfilled") setInventory(invRes.value);
    else nextErrors.inventory = String(invRes.reason);
    if (topoRes.status === "fulfilled") setTopology(topoRes.value);
    else nextErrors.topology = String(topoRes.reason);
    if (incRes.status === "fulfilled") setIncidents(incRes.value);
    if (planRes.status === "fulfilled") setPlans(planRes.value);
    if (polRes.status === "fulfilled") setScopePolicy(polRes.value);
    if (investigationRes.status === "fulfilled" && Array.isArray(investigationRes.value)) {
      setInvestigations(investigationRes.value);
    }
    setMetadataErrors(nextErrors);
    setMetadataLoading(false);
  }, []);

  useEffect(() => {
    void loadAllMetadata();
  }, [loadAllMetadata]);

  useEffect(() => {
    if (!policyOpen) return;
    const onPointerDown = (e: PointerEvent) => {
      if (policyPopoverRef.current && !policyPopoverRef.current.contains(e.target as Node)) {
        setPolicyOpen(false);
      }
    };
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") setPolicyOpen(false);
    };
    window.addEventListener("pointerdown", onPointerDown);
    window.addEventListener("keydown", onKeyDown);
    return () => {
      window.removeEventListener("pointerdown", onPointerDown);
      window.removeEventListener("keydown", onKeyDown);
    };
  }, [policyOpen]);

  const parseScope = useCallback((key: string): { group?: string; service?: string } => {
    if (key.startsWith("group:")) return { group: key.slice(6) };
    if (key.startsWith("service:")) return { service: key.slice(8) };
    return {};
  }, []);

  const runSystemTriage = useCallback(
    async (override?: {
      group?: string;
      service?: string;
      env?: string;
      symptom?: string;
      since?: string;
      hostIds?: number[];
      kubeContexts?: string[];
      dbIds?: string[];
      obsIds?: string[];
      mqIds?: string[];
      httpUrls?: string[];
      withAiSummary?: boolean;
    }) => {
      restoredInvOnceRef.current = true;
      const reqSeq = ++triageRequestSeqRef.current;
      setTriaging(true);
      snapshotFrozenRef.current = null;
      setSnapshotFrozen(null);
      setAiAnalysis("");
      setAiError("");
      try {
        const parsed = parseScope(scopeKey);
        const group = override && "group" in override ? override.group : parsed.group;
        const service = override && "service" in override ? override.service : parsed.service;
        const env =
          override && "env" in override ? override.env : envFilter === "all" ? undefined : envFilter;
        const symptom = override?.symptom?.trim() || promptInput.trim() || undefined;
        const since = override && "since" in override ? override.since : timeWindow;
        const hostIds = override && "hostIds" in override ? override.hostIds : targetFilter?.hostIds;
        const kubeContexts =
          override && "kubeContexts" in override ? override.kubeContexts : targetFilter?.kubeContexts;
        const dbIds = override && "dbIds" in override ? override.dbIds : targetFilter?.dbIds;
        const obsIds = override && "obsIds" in override ? override.obsIds : targetFilter?.obsIds;
        const mqIds = override && "mqIds" in override ? override.mqIds : targetFilter?.mqIds;
        const httpUrls = override && "httpUrls" in override ? override.httpUrls : targetFilter?.httpUrls;

        const effectiveScopeKey = service ? `service:${service}` : group ? `group:${group}` : "all";
        const effectiveTarget: TargetFilterState | null =
          hostIds?.length ||
          kubeContexts?.length ||
          dbIds?.length ||
          obsIds?.length ||
          mqIds?.length ||
          httpUrls?.length
            ? {
                hostIds: hostIds?.length ? hostIds : undefined,
                kubeContexts: kubeContexts?.length ? kubeContexts : undefined,
                dbIds: dbIds?.length ? dbIds : undefined,
                obsIds: obsIds?.length ? obsIds : undefined,
                mqIds: mqIds?.length ? mqIds : undefined,
                httpUrls: httpUrls?.length ? httpUrls : undefined,
              }
            : null;
        const effectiveSig = normalizeScopeSignature(effectiveScopeKey, env || "all", effectiveTarget);

        // Detach a closed/resolved or different-scope investigation before recording a fresh triage
        // so saving the new diagnosis never overwrites an older historical investigation.
        if (activeInvestigation) {
          const invScopeKey = activeInvestigation.serviceName
            ? `service:${activeInvestigation.serviceName}`
            : activeInvestigation.groupName
              ? `group:${activeInvestigation.groupName}`
              : "all";
          const invTarget = buildInvTargetFilter(activeInvestigation);
          const invSig = normalizeScopeSignature(invScopeKey, activeInvestigation.env || "all", invTarget);
          if (activeInvestigation.status !== "active" || invSig !== effectiveSig) {
            detachActiveInvestigation(true);
          }
        }

        const rep = await opsEngineIpc.systemTriage({
          group,
          service,
          env,
          symptom,
          since,
          hostIds,
          kubeContexts,
          dbIds,
          obsIds,
          mqIds,
          httpUrls,
          includeUnconfirmedTopology: true,
        });
        // Discard stale late-returning responses if user switched scope, env, investigation,
        // or pinned a frozen historical snapshot while this live request was in flight.
        if (triageRequestSeqRef.current !== reqSeq || snapshotFrozenRef.current) return;
        triageScopeSigRef.current = effectiveSig;
        setTriageReport(rep);
        lastLiveTriageRef.current = { report: rep, sig: effectiveSig };
        const updatedInc = await opsEngineIpc.incidentsList(incidentQuery || undefined, 20).catch(() => null);
        if (triageRequestSeqRef.current !== reqSeq || snapshotFrozenRef.current) return;
        if (updatedInc) setIncidents(updatedInc);

        if (override?.withAiSummary && symptom) {
          setAiLoading(true);
          try {
            const summaryPrompt = JSON.stringify(
              {
                scope: rep.scopeLabel,
                symptom,
                severity: rep.severity,
                overview: rep.overview,
                rootCauseCandidates: rep.rootCauseCandidates.slice(0, 6),
                hostIssues: (rep.hosts?.nodes ?? [])
                  .filter((n) => n.status !== "healthy")
                  .slice(0, 8)
                  .map((n) => ({ alias: n.alias, host: n.host, status: n.status, findings: n.findings })),
                kubeIssues: (rep.kube?.clusters ?? [])
                  .filter((c) => c.status !== "healthy")
                  .slice(0, 5)
                  .map((c) => ({
                    context: c.context,
                    status: c.status,
                    notReadyNodes: c.notReadyNodes.slice(0, 4),
                    badPods: c.unhealthyPods.slice(0, 6),
                    warnings: c.warningEvents.slice(0, 4),
                  })),
                dbIssues: rep.databases
                  .filter((d) => d.status !== "healthy")
                  .slice(0, 6)
                  .map((d) => ({ name: d.name, kind: d.kind, status: d.status, summary: d.summary })),
                infraIssues: rep.infra
                  .filter((i) => i.status !== "healthy")
                  .slice(0, 6)
                  .map((i) => ({ name: i.name, kind: i.kind, status: i.status, summary: i.summary })),
                gaps: rep.gaps,
              },
              null,
              2,
            );
            const answer = await batchChat(
              [
                {
                  role: "system",
                  content: t("aiops.aiSystemPrompt"),
                },
                { role: "user", content: summaryPrompt },
              ],
              new AbortController().signal,
            );
            if (triageRequestSeqRef.current !== reqSeq) return;
            setAiAnalysis(answer.trim());
          } catch (e) {
            if (triageRequestSeqRef.current === reqSeq) setAiError(errMsg(e));
          } finally {
            if (triageRequestSeqRef.current === reqSeq) setAiLoading(false);
          }
        }
      } catch (e) {
        if (triageRequestSeqRef.current === reqSeq) {
          useToastStore.getState().push("error", errMsg(e));
        }
      } finally {
        if (triageRequestSeqRef.current === reqSeq) setTriaging(false);
      }
    },
    [
      scopeKey,
      envFilter,
      promptInput,
      timeWindow,
      incidentQuery,
      parseScope,
      targetFilter,
      activeInvestigation,
      detachActiveInvestigation,
      t,
    ],
  );

  useEffect(() => {
    if (!initialPrefill) {
      autoRunConsumedRef.current = false;
      lastConsumedPrefillRef.current = null;
      return;
    }
    if (lastConsumedPrefillRef.current === initialPrefill) {
      return;
    }
    lastConsumedPrefillRef.current = initialPrefill;
    if (initialPrefill.tab) setTab(initialPrefill.tab);
    if (initialPrefill.group) {
      setScopeKey(`group:${initialPrefill.group}`);
      setCompareSeedGroup(initialPrefill.group);
    } else if (initialPrefill.service) {
      setScopeKey(`service:${initialPrefill.service}`);
    }
    if (initialPrefill.env) setEnvFilter(initialPrefill.env);
    if (initialPrefill.symptom) setPromptInput(initialPrefill.symptom);
    if (initialPrefill.hostIds?.length) setCompareSeedHostIds(initialPrefill.hostIds);

    const hasObjectTargets = Boolean(
      initialPrefill.hostIds?.length ||
        initialPrefill.kubeContexts?.length ||
        initialPrefill.dbIds?.length ||
        initialPrefill.obsIds?.length ||
        initialPrefill.mqIds?.length ||
        initialPrefill.httpUrls?.length,
    );
    if (hasObjectTargets && !initialPrefill.group && !initialPrefill.service) {
      setScopeKey("all");
    }
    if (hasObjectTargets) {
      setTargetFilter({
        hostIds: initialPrefill.hostIds?.length ? [...initialPrefill.hostIds] : undefined,
        kubeContexts: initialPrefill.kubeContexts?.length ? [...initialPrefill.kubeContexts] : undefined,
        dbIds: initialPrefill.dbIds?.length ? [...initialPrefill.dbIds] : undefined,
        obsIds: initialPrefill.obsIds?.length ? [...initialPrefill.obsIds] : undefined,
        mqIds: initialPrefill.mqIds?.length ? [...initialPrefill.mqIds] : undefined,
        httpUrls: initialPrefill.httpUrls?.length ? [...initialPrefill.httpUrls] : undefined,
      });
    } else if (initialPrefill.group || initialPrefill.service) {
      setTargetFilter(null);
    }

    if (initialPrefill.investigationId) {
      setActiveInvestigationId(initialPrefill.investigationId);
    } else if (hasObjectTargets || initialPrefill.group || initialPrefill.service) {
      detachActiveInvestigation(!initialPrefill.planId);
    }
    if (initialPrefill.planId) {
      setSelectedPlanId(initialPrefill.planId);
      void loadAllMetadata();
    }
    if (initialPrefill.autoRun && !autoRunConsumedRef.current) {
      autoRunConsumedRef.current = true;
      void runSystemTriage({
        group: initialPrefill.group,
        service: initialPrefill.service,
        env: initialPrefill.env,
        symptom: initialPrefill.symptom,
        hostIds: initialPrefill.hostIds,
        kubeContexts: initialPrefill.kubeContexts,
        dbIds: initialPrefill.dbIds,
        obsIds: initialPrefill.obsIds,
        mqIds: initialPrefill.mqIds,
        httpUrls: initialPrefill.httpUrls,
      });
    }
    onPrefillConsumed?.();
  }, [initialPrefill, onPrefillConsumed, runSystemTriage, loadAllMetadata, detachActiveInvestigation]);

  const scopeOptions = useMemo(() => {
    const opts = [{ value: "all", label: t("aiops.scopeAll") }];
    for (const g of inventory?.groups ?? []) {
      opts.push({
        value: `group:${g.name}`,
        label: `${t("aiops.scopeGroupPrefix")} · ${g.name} (${g.authorizedCount})`,
      });
    }
    for (const s of topology?.services ?? []) {
      if (s.confirmed) {
        opts.push({
          value: `service:${s.name}`,
          label: `${t("aiops.scopeServicePrefix")} · ${s.name}`,
        });
      }
    }
    return opts;
  }, [inventory, topology, t]);

  const envOptions = useMemo(
    () => [
      { value: "all", label: t("aiops.envAll") },
      { value: "prod", label: "PROD" },
      { value: "staging", label: "STAGING" },
      { value: "dev", label: "DEV" },
      { value: "untagged", label: "UNTAGGED" },
    ],
    [t],
  );

  const togglePolicyEnv = (envName: string) => {
    setScopePolicy((prev) => {
      if (!prev) return prev;
      const exists = prev.allowedEnvs.includes(envName);
      const next = exists ? prev.allowedEnvs.filter((e) => e !== envName) : [...prev.allowedEnvs, envName];
      return { ...prev, allowedEnvs: next.length ? next : prev.allowedEnvs };
    });
  };

  const handleSavePolicy = async () => {
    if (!scopePolicy) return;
    try {
      const saved = await opsEngineIpc.scopeSave(scopePolicy);
      setScopePolicy(saved);
      setPolicyOpen(false);
      useToastStore.getState().push("success", t("aiops.policySaved"));
      await loadAllMetadata();
    } catch (e) {
      useToastStore.getState().push("error", errMsg(e));
    }
  };

  const handleSearchHistory = (q: string) => {
    setIncidentQuery(q);
    if (historyTimerRef.current) clearTimeout(historyTimerRef.current);
    const seq = ++historyReqSeqRef.current;
    historyTimerRef.current = setTimeout(() => {
      void opsEngineIpc
        .incidentsList(q, 20)
        .then((rows) => {
          if (seq === historyReqSeqRef.current) setIncidents(rows);
        })
        .catch(() => {
          /* ignore transient search errors */
        });
    }, 200);
  };

  const overviewCards = [
    {
      key: "hosts",
      label: t("aiops.layerHosts"),
      icon: Server,
      total: triageReport?.overview?.hosts?.total ?? inventory?.totalAuthorizedHosts ?? 0,
      healthy: triageReport?.overview?.hosts?.healthy ?? 0,
      warning: triageReport?.overview?.hosts?.warning ?? 0,
      critical: triageReport?.overview?.hosts?.critical ?? 0,
    },
    {
      key: "kube",
      label: t("aiops.layerKube"),
      icon: Boxes,
      total: triageReport?.overview?.kubernetes?.total ?? inventory?.kubeContexts.length ?? 0,
      healthy: triageReport?.overview?.kubernetes?.healthy ?? 0,
      warning: triageReport?.overview?.kubernetes?.warning ?? 0,
      critical: triageReport?.overview?.kubernetes?.critical ?? 0,
    },
    {
      key: "db",
      label: t("aiops.layerDb"),
      icon: Database,
      total: triageReport?.overview?.databases?.total ?? inventory?.databases.length ?? 0,
      healthy: triageReport?.overview?.databases?.healthy ?? 0,
      warning: triageReport?.overview?.databases?.warning ?? 0,
      critical: triageReport?.overview?.databases?.critical ?? 0,
    },
    {
      key: "infra",
      label: t("aiops.layerInfra"),
      icon: Layers,
      total:
        triageReport?.overview?.infra?.total ??
        (inventory ? inventory.infra.length + inventory.httpProbes.length : 0),
      healthy: triageReport?.overview?.infra?.healthy ?? 0,
      warning: triageReport?.overview?.infra?.warning ?? 0,
      critical: triageReport?.overview?.infra?.critical ?? 0,
    },
  ];

  const navTabs: { id: WorkbenchTab; label: string }[] = [
    { id: "service", label: t("aiops.tabService") },
    { id: "triage", label: t("aiops.tabTriage") },
    { id: "trace", label: t("aiops.tabTrace") },
    { id: "chat", label: t("aiops.chatTab") },
    { id: "compare", label: t("aiops.tabCompare") },
    { id: "topology", label: t("aiops.tabTopology") },
    { id: "cost", label: t("aiops.tabCost") },
    { id: "changes", label: t("aiops.tabChanges") },
  ];

  const currentGroup = scopeKey.startsWith("group:") ? scopeKey.slice(6) : undefined;
  const currentService = scopeKey.startsWith("service:") ? scopeKey.slice(8) : undefined;

  const activeServiceName = useMemo(() => {
    if (currentService) return currentService;
    if (triageReport?.scopeLabel) {
      const matched = topology?.services.find((s) =>
        triageReport.scopeLabel.toLowerCase().includes(s.name.toLowerCase()),
      );
      if (matched) return matched.name;
    }
    return undefined;
  }, [currentService, triageReport, topology]);

  const targetFilterBadges = useMemo(() => {
    if (!targetFilter) return [];
    const out: string[] = [];
    const allHosts = inventory?.groups.flatMap((g) => g.hosts) ?? [];
    for (const hid of targetFilter.hostIds ?? []) {
      const h = allHosts.find((x) => x.id === hid);
      out.push(h ? `Host: ${h.alias}` : `Host #${hid}`);
    }
    for (const ctx of targetFilter.kubeContexts ?? []) {
      out.push(`K8s: ${ctx}`);
    }
    for (const did of targetFilter.dbIds ?? []) {
      const d = inventory?.databases.find((x) => x.id === did);
      out.push(d ? `DB: ${d.name}` : `DB: ${did}`);
    }
    for (const oid of targetFilter.obsIds ?? []) {
      const o = inventory?.infra.find((x) => x.id === oid);
      out.push(o ? `Obs: ${o.name}` : `Obs: ${oid}`);
    }
    for (const mid of targetFilter.mqIds ?? []) {
      const m = inventory?.infra.find((x) => x.id === mid);
      out.push(m ? `MQ: ${m.name}` : `MQ: ${mid}`);
    }
    for (const url of targetFilter.httpUrls ?? []) {
      out.push(`HTTP: ${url}`);
    }
    return out;
  }, [targetFilter, inventory]);

  const openChangeDraftFromTriage = useCallback(
    (sourceReport?: SystemTriageReport | null) => {
      const currentSig = normalizeScopeSignature(scopeKey, envFilter, targetFilter);
      const matchedTopo = activeServiceName
        ? topology?.services.find((s) => s.name.toLowerCase() === activeServiceName.toLowerCase())
        : undefined;

      // Collect hosts & host group directly owned by the active service topology (if any).
      const serviceHostIds: number[] = [];
      let serviceGroup: string | undefined;
      let serviceHasNonHostAssets = false;
      if (matchedTopo) {
        const hostIdSet = new Set<number>();
        for (const edge of matchedTopo.edges) {
          if (edge.targetKind === "host_group") {
            serviceGroup = serviceGroup ?? edge.targetId;
            const g = inventory?.groups.find((x) => x.name === edge.targetId);
            for (const h of g?.hosts ?? []) hostIdSet.add(h.id);
          } else if (edge.targetKind === "host") {
            const hid = Number(edge.targetId);
            if (Number.isFinite(hid)) hostIdSet.add(hid);
          } else {
            serviceHasNonHostAssets = true;
          }
        }
        serviceHostIds.push(...hostIdSet);
      }

      // Reject a cached triageReport or frozen historical snapshot whose scope/env no longer matches
      // the currently selected workspace scope/environment (fail-closed).
      const candidateReport = sourceReport ?? triageReport;
      if (sourceReport) {
        // Explicit historical/chat report: derive targets strictly from sourceReport itself
        // so creating a change draft from message A NEVER inherits workspace/message B's hosts.
        const derived = deriveReportScopeInfo(sourceReport);
        if (envFilter !== "all") {
          const envMismatch =
            (derived.env !== "all" && derived.env !== envFilter) ||
            (derived.hostEnvs.size > 0 && Array.from(derived.hostEnvs).some((e) => e !== envFilter));
          if (envMismatch) {
            useToastStore.getState().push("info", t("aiops.snapshotScopeMismatchChange"));
            return;
          }
        }
        const topCause = sourceReport.rootCauseCandidates[0];
        const scopedHostSet = sourceReport.requestScope?.hostIds?.length
          ? new Set(sourceReport.requestScope.hostIds)
          : null;
        const allReportNodes = (sourceReport.hosts?.nodes ?? []).filter(
          (n) => !scopedHostSet || scopedHostSet.has(n.hostId),
        );
        const abnormalHosts = allReportNodes.filter((n) => n.status !== "healthy");
        const reportHostIds =
          abnormalHosts.length > 0
            ? abnormalHosts.map((n) => n.hostId)
            : allReportNodes.length > 0
              ? allReportNodes.map((n) => n.hostId)
              : (sourceReport.requestScope?.hostIds ?? []);
        const sharedGroups = Array.from(
          new Set(
            (abnormalHosts.length > 0 ? abnormalHosts : allReportNodes)
              .map((n) => n.groupName)
              .filter(Boolean),
          ),
        );
        const reportGroup =
          sourceReport.requestScope?.group ?? (sharedGroups.length === 1 ? sharedGroups[0] : undefined);
        const reportSvcName = sourceReport.requestScope?.service ?? sourceReport.topologyUsed?.serviceName;
        const reportTopo = reportSvcName
          ? topology?.services.find((s) => s.name.toLowerCase() === reportSvcName.toLowerCase())
          : undefined;
        const firstUnhealthyContainer = abnormalHosts
          .flatMap((n) => n.metrics.dockerUnhealthy)
          .map((s) => s.split(/\s+/)[0])
          .find(Boolean);
        const evidenceText = topCause
          ? topCause.evidence
              .slice(0, 3)
              .map((e) => `[${e.asset}] ${e.detail}`)
              .join("; ")
          : sourceReport.scopeLabel;
        const isNonHostOnly =
          reportHostIds.length === 0 &&
          !reportGroup &&
          (topCause?.category === "database" ||
            topCause?.category === "kubernetes" ||
            Boolean(
              sourceReport.requestScope?.dbIds?.length ||
                sourceReport.requestScope?.kubeContexts?.length ||
                sourceReport.requestScope?.obsIds?.length ||
                sourceReport.requestScope?.mqIds?.length ||
                sourceReport.requestScope?.httpUrls?.length,
            ));

        setChangeDraftPrefill({
          title: (topCause?.title || sourceReport.title).slice(0, 96),
          reason: evidenceText || t("aiops.changeReasonDefault"),
          impact: topCause?.nextChecks[0] || t("aiops.changeImpactDefault"),
          group: isNonHostOnly || reportHostIds.length > 0 ? undefined : reportGroup,
          hostIds: reportHostIds.length > 0 ? reportHostIds : undefined,
          verifyKind: firstUnhealthyContainer ? "docker" : reportTopo?.entryUrl ? "http" : undefined,
          verifyTarget: firstUnhealthyContainer || reportTopo?.entryUrl || undefined,
          nonHostHint: isNonHostOnly ? t("aiops.changesNonHostWarning") : undefined,
        });
        setTab("changes");
        return;
      }

      const reportMatchesCurrentScope = (() => {
        if (!candidateReport) return false;
        if (
          !isReportAlignedWithScope(
            candidateReport,
            triageScopeSigRef.current,
            currentSig,
            envFilter,
            snapshotFrozen?.scopeLabel,
          )
        ) {
          return false;
        }
        if (currentService) {
          const repSvc = candidateReport.requestScope?.service ?? candidateReport.topologyUsed?.serviceName;
          if (repSvc && repSvc.toLowerCase() !== currentService.toLowerCase()) return false;
          if (!repSvc && !candidateReport.scopeLabel.toLowerCase().includes(currentService.toLowerCase())) {
            return false;
          }
        }
        if (currentGroup) {
          const singleRepGroup = (() => {
            const gs = Array.from(
              new Set((candidateReport.hosts?.nodes ?? []).map((n) => n.groupName).filter(Boolean)),
            );
            return gs.length === 1 ? gs[0] : undefined;
          })();
          const repGrp = candidateReport.requestScope?.group ?? singleRepGroup;
          if (repGrp && repGrp.toLowerCase() !== currentGroup.toLowerCase()) return false;
        }
        return true;
      })();

      if (!sourceReport && snapshotFrozen && candidateReport && !reportMatchesCurrentScope) {
        useToastStore.getState().push("info", t("aiops.snapshotScopeMismatchChange"));
        return;
      }

      const report = reportMatchesCurrentScope ? candidateReport : null;
      const isNonHostPinnedOnly =
        !targetFilter?.hostIds?.length &&
        !currentGroup &&
        Boolean(
          targetFilter?.dbIds?.length ||
            targetFilter?.kubeContexts?.length ||
            targetFilter?.obsIds?.length ||
            targetFilter?.mqIds?.length ||
            targetFilter?.httpUrls?.length,
        );
      const serviceIsNonHostOnly =
        isNonHostPinnedOnly ||
        (Boolean(matchedTopo) &&
          serviceHostIds.length === 0 &&
          !serviceGroup &&
          serviceHasNonHostAssets &&
          !targetFilter?.hostIds?.length);

      if (!report || serviceIsNonHostOnly) {
        const hasPinnedHosts = Boolean(targetFilter?.hostIds?.length);
        const derivedHostIds = hasPinnedHosts
          ? targetFilter?.hostIds
          : serviceHostIds.length > 0
            ? serviceHostIds
            : undefined;
        const derivedGroup = serviceIsNonHostOnly ? undefined : (currentGroup ?? serviceGroup);
        const nonHost =
          serviceIsNonHostOnly ||
          (!derivedHostIds?.length &&
            !derivedGroup &&
            Boolean(
              targetFilter?.dbIds?.length ||
                targetFilter?.kubeContexts?.length ||
                targetFilter?.obsIds?.length ||
                targetFilter?.mqIds?.length,
            ));
        const topCause = report?.rootCauseCandidates[0];
        setChangeDraftPrefill({
          title: (topCause?.title || currentService || currentGroup || "").slice(0, 96),
          reason: topCause?.title || currentService || currentGroup || undefined,
          group: nonHost ? undefined : derivedGroup,
          hostIds: nonHost ? undefined : derivedHostIds,
          verifyKind: matchedTopo?.entryUrl ? "http" : undefined,
          verifyTarget: matchedTopo?.entryUrl || undefined,
          nonHostHint: nonHost ? t("aiops.changesNonHostWarning") : undefined,
        });
        setTab("changes");
        return;
      }
      const topCause = report.rootCauseCandidates[0];
      const allowedHostSet = serviceHostIds.length > 0 ? new Set(serviceHostIds) : null;
      const abnormalHosts = (report.hosts?.nodes ?? []).filter(
        (n) =>
          n.status !== "healthy" &&
          (!allowedHostSet || allowedHostSet.has(n.hostId)) &&
          (envFilter === "all" || !n.env || n.env.toLowerCase() === envFilter),
      );
      const hostIds =
        abnormalHosts.length > 0
          ? abnormalHosts.map((n) => n.hostId)
          : targetFilter?.hostIds?.length
            ? [...targetFilter.hostIds]
            : serviceHostIds.length > 0
              ? [...serviceHostIds]
              : [];
      const sharedGroups = Array.from(new Set(abnormalHosts.map((n) => n.groupName).filter(Boolean)));
      const firstUnhealthyContainer = abnormalHosts
        .flatMap((n) => n.metrics.dockerUnhealthy)
        .map((s) => s.split(/\s+/)[0])
        .find(Boolean);

      const evidenceText = topCause
        ? topCause.evidence
            .slice(0, 3)
            .map((e) => `[${e.asset}] ${e.detail}`)
            .join("; ")
        : report.scopeLabel;
      const isNonHostOnly =
        hostIds.length === 0 &&
        (topCause?.category === "database" ||
          topCause?.category === "kubernetes" ||
          Boolean(
            targetFilter?.dbIds?.length ||
              targetFilter?.kubeContexts?.length ||
              targetFilter?.obsIds?.length ||
              targetFilter?.mqIds?.length,
          ));

      setChangeDraftPrefill({
        title: (topCause?.title || report.title).slice(0, 96),
        reason: evidenceText || t("aiops.changeReasonDefault"),
        impact: topCause?.nextChecks[0] || t("aiops.changeImpactDefault"),
        group: isNonHostOnly
          ? undefined
          : sharedGroups.length === 1
            ? sharedGroups[0]
            : (currentGroup ?? serviceGroup),
        hostIds: hostIds.length > 0 ? hostIds : undefined,
        verifyKind: firstUnhealthyContainer ? "docker" : matchedTopo?.entryUrl ? "http" : undefined,
        verifyTarget: firstUnhealthyContainer || matchedTopo?.entryUrl || undefined,
        nonHostHint: isNonHostOnly ? t("aiops.changesNonHostWarning") : undefined,
      });
      setTab("changes");
    },
    [
      triageReport,
      snapshotFrozen,
      scopeKey,
      envFilter,
      currentGroup,
      currentService,
      targetFilter,
      activeServiceName,
      topology,
      inventory,
      t,
    ],
  );

  const applyInvestigation = useCallback(
    (invId: string) => {
      if (!invId) {
        detachActiveInvestigation(true);
        setSnapshotFrozen(null);
        return;
      }
      setActiveInvestigationId(invId);
      try {
        localStorage.setItem("conch.aiops.activeInvestigationId", invId);
      } catch {
        /* ignore storage failure */
      }
      const found = investigations.find((x) => x.id === invId);
      if (!found) return;
      const restoreSeq = ++triageRequestSeqRef.current;
      setTriaging(false);
      // Always clear any previous scope's report & frozen snapshot before loading this investigation
      // so records without a linked snapshot never inherit stale host evidence or change targets.
      setTriageReport(null);
      setSnapshotFrozen(null);
      setAiAnalysis("");
      setAiError("");
      triageScopeSigRef.current = "";
      lastLiveTriageRef.current = null;

      const restoredScopeKey = found.serviceName
        ? `service:${found.serviceName}`
        : found.groupName
          ? `group:${found.groupName}`
          : "all";
      const restoredEnv = found.env || "all";
      setScopeKey(restoredScopeKey);
      setEnvFilter(restoredEnv);
      if (found.timeWindow) setTimeWindow(found.timeWindow);
      const restoredTarget = buildInvTargetFilter(found);
      setTargetFilter(restoredTarget);
      const restoredRequestScope: TriageScopeSnapshot = {
        service: found.serviceName || undefined,
        group: found.groupName || undefined,
        env: restoredEnv !== "all" ? restoredEnv : undefined,
        since: found.timeWindow || undefined,
        hostIds: restoredTarget?.hostIds,
        kubeContexts: restoredTarget?.kubeContexts,
        dbIds: restoredTarget?.dbIds,
        obsIds: restoredTarget?.obsIds,
        mqIds: restoredTarget?.mqIds,
        httpUrls: restoredTarget?.httpUrls,
      };
      setLastTraceId(found.traceId ?? "");
      setSelectedPlanId(found.changePlanId ?? undefined);
      const applyLinkedSnapshot = (snap: IncidentSnapshotSummary) => {
        if (!snap.report?.incidentId) return;
        const resolved = resolveSnapshotScope(snap.report, snap.scopeLabel);
        const mergedScope = mergeDefinedScope(
          resolved.kind !== "unresolvable" ? resolved.scope : undefined,
          restoredRequestScope,
        );
        // Backfill pinned object targets (e.g. legacy records saved before targetHttpUrls existed)
        // when the investigation has no explicit targets/group/service of its own.
        const effectiveTarget =
          restoredTarget ??
          (!found.serviceName && !found.groupName && resolved.kind === "explicit"
            ? buildTargetFilterFromScope(resolved.scope)
            : null);
        if (effectiveTarget && !restoredTarget) {
          setTargetFilter(effectiveTarget);
        }
        const finalSig = normalizeScopeSignature(restoredScopeKey, restoredEnv, effectiveTarget);
        triageScopeSigRef.current = finalSig;
        setTriageReport(snap.report);
        setSnapshotFrozen({
          incidentId: snap.id,
          createdAt: snap.createdAt,
          scopeLabel: snap.scopeLabel,
          requestScope: mergedScope,
          scopeResolvable:
            resolved.kind !== "unresolvable" ||
            Boolean(found.serviceName || found.groupName || effectiveTarget),
        });
      };
      if (found.triageIncidentId) {
        const localHit = incidents.find((inc) => inc.id === found.triageIncidentId);
        if (localHit?.report?.incidentId) {
          applyLinkedSnapshot(localHit);
        } else if (typeof opsEngineIpc.incidentGet === "function") {
          void opsEngineIpc
            .incidentGet(found.triageIncidentId)
            .then((snap) => {
              if (triageRequestSeqRef.current !== restoreSeq) return;
              if (snap?.report?.incidentId) {
                applyLinkedSnapshot(snap);
              }
            })
            .catch(() => {});
        }
      }
    },
    [investigations, incidents, detachActiveInvestigation],
  );

  useEffect(() => {
    if (restoredInvOnceRef.current || investigations.length === 0 || !activeInvestigationId) return;
    if (
      initialPrefill?.autoRun ||
      initialPrefill?.group ||
      initialPrefill?.service ||
      initialPrefill?.hostIds?.length ||
      initialPrefill?.dbIds?.length ||
      initialPrefill?.kubeContexts?.length
    ) {
      restoredInvOnceRef.current = true;
      return;
    }
    const found = investigations.find((x) => x.id === activeInvestigationId);
    if (found) {
      restoredInvOnceRef.current = true;
      applyInvestigation(found.id);
    }
  }, [investigations, activeInvestigationId, initialPrefill, applyInvestigation]);

  const handleSaveInvestigation = useCallback(
    async (
      statusOverride?: "active" | "resolved" | "no_change_needed",
      notesPatch?: {
        operator?: string;
        confirmedFacts?: string[];
        openLeads?: string[];
        nextSteps?: string[];
      },
    ) => {
      setSavingInvestigation(true);
      try {
        const scopeKind =
          targetFilterBadges.length > 0 ? "object" : currentService || currentGroup ? "related" : "all";
        const scopeLabel =
          targetFilterBadges.length > 0
            ? targetFilterBadges.join(", ")
            : currentService
              ? `${t("aiops.scopeServicePrefix")}: ${currentService}`
              : currentGroup
                ? `${t("aiops.scopeGroupPrefix")}: ${currentGroup}`
                : t("aiops.scopeAll");
        const currentSig = normalizeScopeSignature(scopeKey, envFilter, targetFilter);
        const reportAligned = isReportAlignedWithScope(
          triageReport,
          triageScopeSigRef.current,
          currentSig,
          envFilter,
          snapshotFrozen?.scopeLabel,
        );
        if (snapshotFrozen && triageReport && !reportAligned) {
          useToastStore.getState().push("info", t("aiops.snapshotScopeMismatchSave"));
          return null;
        }
        const scopedTriageReport = reportAligned ? triageReport : null;
        const isExplicitEdit = Boolean(statusOverride || notesPatch);
        const reuseBase =
          activeInvestigation &&
          (isExplicitEdit ||
            (activeInvestigation.status === "active" &&
              (!scopedTriageReport?.incidentId ||
                !activeInvestigation.triageIncidentId ||
                scopedTriageReport.incidentId === activeInvestigation.triageIncidentId)))
            ? activeInvestigation
            : null;
        const title =
          reuseBase?.title ||
          scopedTriageReport?.title ||
          promptInput.trim() ||
          (activeServiceName
            ? `${activeServiceName} · ${timeWindow}`
            : currentGroup
              ? `${currentGroup} · ${timeWindow}`
              : `${t("aiops.title")} · ${timeWindow}`);
        const confirmedFacts = (scopedTriageReport?.rootCauseCandidates ?? [])
          .filter((c) => c.confidence === "high")
          .map((c) => c.title);
        const openLeads = (scopedTriageReport?.rootCauseCandidates ?? [])
          .filter((c) => c.confidence !== "high")
          .map((c) => c.title);
        const nextSteps = (scopedTriageReport?.rootCauseCandidates ?? [])
          .flatMap((c) => c.nextChecks)
          .slice(0, 6);
        const evidence = (scopedTriageReport?.rootCauseCandidates ?? [])
          .flatMap((c) =>
            c.evidence.slice(0, 3).map((ev, idx) => ({
              id: `ev-${c.rank}-${idx}`,
              layer: ev.layer,
              asset: ev.asset,
              summary: ev.detail,
              timestamp: new Date().toISOString(),
              confirmed: c.confidence === "high",
            })),
          )
          .slice(0, 12);

        const saved = await opsEngineIpc.investigationSave({
          id: reuseBase?.id,
          title,
          serviceName: activeServiceName ?? "",
          env: envFilter,
          scopeKind,
          scopeLabel,
          groupName: currentGroup ?? null,
          targetHostIds: targetFilter?.hostIds ?? [],
          targetKubeContexts: targetFilter?.kubeContexts ?? [],
          targetDbIds: targetFilter?.dbIds ?? [],
          targetObsIds: targetFilter?.obsIds ?? [],
          targetMqIds: targetFilter?.mqIds ?? [],
          targetHttpUrls: targetFilter?.httpUrls ?? [],
          timeWindow,
          origin: tab,
          status:
            statusOverride ?? ((reuseBase?.status as "active" | "resolved" | "no_change_needed") || "active"),
          operator: notesPatch?.operator ?? reuseBase?.operator,
          triageIncidentId: scopedTriageReport?.incidentId ?? reuseBase?.triageIncidentId ?? null,
          traceId: lastTraceId || reuseBase?.traceId || null,
          changePlanId: selectedPlanId ?? reuseBase?.changePlanId ?? null,
          confirmedFacts:
            notesPatch?.confirmedFacts ??
            (confirmedFacts.length > 0 ? confirmedFacts : (reuseBase?.confirmedFacts ?? [])),
          openLeads:
            notesPatch?.openLeads ?? (openLeads.length > 0 ? openLeads : (reuseBase?.openLeads ?? [])),
          nextSteps:
            notesPatch?.nextSteps ?? (nextSteps.length > 0 ? nextSteps : (reuseBase?.nextSteps ?? [])),
          evidence: evidence.length > 0 ? evidence : (reuseBase?.evidence ?? []),
        });
        setActiveInvestigationId(saved.id);
        try {
          localStorage.setItem("conch.aiops.activeInvestigationId", saved.id);
        } catch {
          /* ignore */
        }
        setInvestigations((prev) => [saved, ...prev.filter((x) => x.id !== saved.id)]);
        useToastStore.getState().push("success", t("aiops.invSavedToast"));
        return saved;
      } catch (e) {
        useToastStore.getState().push("error", errMsg(e));
        return null;
      } finally {
        setSavingInvestigation(false);
      }
    },
    [
      activeInvestigation,
      activeServiceName,
      scopeKey,
      currentGroup,
      currentService,
      envFilter,
      lastTraceId,
      promptInput,
      selectedPlanId,
      t,
      tab,
      targetFilter,
      targetFilterBadges,
      timeWindow,
      triageReport,
      snapshotFrozen,
    ],
  );

  const handleOpenHandoff = useCallback(async () => {
    const target = activeInvestigation ?? (await handleSaveInvestigation());
    if (!target) return null;
    try {
      return await opsEngineIpc.investigationHandoff(target.id);
    } catch (e) {
      useToastStore.getState().push("error", errMsg(e));
      return null;
    }
  }, [activeInvestigation, handleSaveInvestigation]);

  // 服务中心已有独立导航。保留嵌入式工作台的页签，以及历史快照的范围提示。
  const visibleTabs = navTabs.filter((item) => !onActiveTabChange || item.id !== "service");
  const servicePage = tab === "service" && !!onActiveTabChange;
  const coverageSummary = (
    <div className="flex flex-wrap gap-x-5 gap-y-1 px-4 py-2.5 text-xs">
      {overviewCards.map((card) => {
        const Icon = card.icon;
        return (
          <div key={card.key} className="flex items-center gap-1.5">
            <div className="flex items-center gap-1 text-weak">
              <Icon size={12} aria-hidden="true" />
              <span>{card.label}</span>
            </div>
            <div className="flex items-baseline gap-1.5">
              <span className="font-mono font-medium tabular-nums text-neutral-100">{card.total}</span>
            </div>
            {triageReport && card.total > 0 && (
              <div className="flex items-center gap-2 font-mono text-[11px]">
                <span className="text-ok">
                  {card.healthy} {t("aiops.healthy")}
                </span>
                {card.warning > 0 && (
                  <span className="text-warn">
                    {card.warning} {t("aiops.warning")}
                  </span>
                )}
                {card.critical > 0 && (
                  <span className="text-danger">
                    {card.critical} {t("aiops.critical")}
                  </span>
                )}
              </div>
            )}
          </div>
        );
      })}
    </div>
  );
  const totalAuthorizedAssets = inventory
    ? (inventory.totalAuthorizedHosts ?? 0) +
      (inventory.kubeContexts?.length ?? 0) +
      (inventory.databases?.length ?? 0) +
      (inventory.infra?.length ?? 0) +
      (inventory.httpProbes?.length ?? 0)
    : null;
  const noAssetsAvailable = totalAuthorizedAssets === 0 && !metadataLoading;
  return (
    <div
      className="ops-workspace flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden bg-bg text-neutral-100"
      data-testid="aiops-workbench"
    >
      {/* Top Bar */}
      <header className="flex min-h-11 shrink-0 flex-wrap items-center justify-between gap-x-2 border-b border-edge bg-sidebar px-3.5">
        <div className="flex min-w-0 items-center gap-2">
          <div className="flex shrink-0 items-center gap-1.5">
            <h1 className="whitespace-nowrap text-sm font-medium leading-tight text-neutral-100">
              {t(servicePage ? "aiops.tabService" : "aiops.title")}
            </h1>
          </div>

          {!servicePage && (
            <>
              <Select
                aria-label={t("aiops.title")}
                value={tab}
                options={visibleTabs.map(({ id, label }) => ({ value: id, label }))}
                onValueChange={(value) => {
                  const selectedTab = visibleTabs.find(({ id }) => id === value);
                  if (selectedTab) setTab(selectedTab.id);
                }}
                className="w-36 !h-8 !min-h-0 !py-1 !text-xs min-[1360px]:!hidden"
              />
              <div className="ui-header-tabs ml-1 hidden min-[1360px]:flex">
                {visibleTabs.map((item) => {
                  const active = tab === item.id;
                  return (
                    <button
                      key={item.id}
                      type="button"
                      data-testid={`aiops-tab-${item.id}`}
                      aria-pressed={active}
                      onClick={() => setTab(item.id)}
                      className="ui-header-tab"
                    >
                      <span>{item.label}</span>
                    </button>
                  );
                })}
              </div>
            </>
          )}
        </div>

        <div ref={policyPopoverRef} className="relative flex flex-wrap items-center gap-1.5 py-1.5">
          <div className="w-36">
            <Select
              aria-label={t("aiops.scopeLabel")}
              value={scopeKey}
              onValueChange={(next) => {
                transitionScope(next, null);
              }}
              options={scopeOptions}
              className="w-full !h-8 !min-h-0 !py-1 !text-xs"
            />
          </div>
          <div className="w-24">
            <Select
              aria-label={t("aiops.envLabel")}
              value={envFilter}
              onValueChange={(nextEnv) => transitionScope(scopeKey, targetFilter, nextEnv)}
              options={envOptions}
              className="w-full !h-8 !min-h-0 !py-1 !text-xs"
            />
          </div>
          <button
            type="button"
            onClick={() => void loadAllMetadata()}
            title={t("aiops.refreshInventory")}
            aria-label={t("aiops.refreshInventory")}
            className="inline-flex h-8 w-8 items-center justify-center rounded-lg border border-edge bg-panel text-weak transition-colors hover:border-white/20 hover:text-neutral-100"
          >
            <RefreshCw size={13} />
          </button>
          <button
            type="button"
            onClick={() => setPolicyOpen((v) => !v)}
            className="inline-flex items-center gap-1.5 rounded-lg border border-edge bg-panel px-2.5 py-1.5 text-xs text-neutral-300 transition-colors hover:border-white/20 hover:text-white"
          >
            <SlidersHorizontal size={12} />
            <span>{t("aiops.scopePolicy")}</span>
          </button>

          {policyOpen && scopePolicy && (
            <div className="absolute right-0 top-[calc(100%+6px)] z-40 w-80 rounded-xl border border-edge bg-panel p-3.5 shadow-2xl">
              <div className="text-xs font-medium text-neutral-100">{t("aiops.scopePolicyTitle")}</div>
              <div className="mt-3 flex flex-wrap gap-1.5">
                {["dev", "staging", "prod", "untagged"].map((ev) => {
                  const on = scopePolicy.allowedEnvs.includes(ev);
                  return (
                    <button
                      key={ev}
                      type="button"
                      onClick={() => togglePolicyEnv(ev)}
                      className={`rounded-md border px-2 py-1 font-mono text-[10px] uppercase transition-colors ${
                        on
                          ? ev === "prod"
                            ? "border-danger/40 bg-danger/15 text-danger"
                            : "border-white/25 bg-white/[0.1] text-white"
                          : "border-edge bg-bg text-weak"
                      }`}
                    >
                      {ev}
                    </button>
                  );
                })}
              </div>
              <label className="mt-3 flex cursor-pointer items-center gap-2 text-xs text-neutral-300">
                <input
                  type="checkbox"
                  checked={scopePolicy.allowCrossHostProdRead}
                  onChange={(e) =>
                    setScopePolicy({ ...scopePolicy, allowCrossHostProdRead: e.target.checked })
                  }
                  className="rounded border-edge bg-bg"
                />
                <span>{t("aiops.allowCrossHostProd")}</span>
              </label>
              <div className="mt-3 flex justify-end gap-2">
                <button
                  type="button"
                  onClick={() => setPolicyOpen(false)}
                  className="rounded-md border border-edge px-2.5 py-1 text-xs text-weak hover:text-neutral-200"
                >
                  {t("aiops.close")}
                </button>
                <button
                  type="button"
                  onClick={() => void handleSavePolicy()}
                  className="rounded-md border border-white/20 bg-white/[0.1] px-2.5 py-1 text-xs font-medium text-white hover:bg-white/[0.16]"
                >
                  {t("aiops.savePolicy")}
                </button>
              </div>
            </div>
          )}
        </div>
      </header>

      {/* Pinned Unified Investigation & Scope Context Bar */}
      {(!servicePage || snapshotFrozen || returnOrigin) && (
        <InvestigationContextBar
          historyOpen={historyDrawerOpen}
          onToggleHistory={tab === "triage" ? () => setHistoryDrawerOpen((open) => !open) : undefined}
          envFilter={envFilter}
          currentService={currentService}
          currentGroup={currentGroup}
          targetFilterBadges={targetFilterBadges}
          timeWindow={timeWindow}
          onTimeWindowChange={setTimeWindow}
          onClearTargetFilter={() => transitionScope(scopeKey, null, envFilter)}
          returnOrigin={returnOrigin}
          snapshotFrozen={snapshotFrozen}
          onRecollectSnapshot={() => {
            const resolved =
              snapshotFrozen?.scopeResolvable === false
                ? { kind: "unresolvable" as const, scope: {} as TriageScopeSnapshot }
                : snapshotFrozen?.requestScope
                  ? { kind: "explicit" as const, scope: snapshotFrozen.requestScope }
                  : resolveSnapshotScope(triageReport, snapshotFrozen?.scopeLabel);
            if (resolved.kind === "unresolvable") {
              useToastStore.getState().push("info", t("aiops.snapshotUnresolvableRecollect"));
              return;
            }
            const snapScope = resolved.scope;
            const nextScopeKey = snapScope.service
              ? `service:${snapScope.service}`
              : snapScope.group
                ? `group:${snapScope.group}`
                : "all";
            const nextEnv = snapScope.env || "all";
            const hasSnapObjects = Boolean(
              snapScope.hostIds?.length ||
                snapScope.kubeContexts?.length ||
                snapScope.dbIds?.length ||
                snapScope.obsIds?.length ||
                snapScope.mqIds?.length ||
                snapScope.httpUrls?.length,
            );
            const nextTarget: TargetFilterState | null = hasSnapObjects
              ? {
                  hostIds: snapScope.hostIds?.length ? [...snapScope.hostIds] : undefined,
                  kubeContexts: snapScope.kubeContexts?.length ? [...snapScope.kubeContexts] : undefined,
                  dbIds: snapScope.dbIds?.length ? [...snapScope.dbIds] : undefined,
                  obsIds: snapScope.obsIds?.length ? [...snapScope.obsIds] : undefined,
                  mqIds: snapScope.mqIds?.length ? [...snapScope.mqIds] : undefined,
                  httpUrls: snapScope.httpUrls?.length ? [...snapScope.httpUrls] : undefined,
                }
              : null;
            setScopeKey(nextScopeKey);
            setEnvFilter(nextEnv);
            setTargetFilter(nextTarget);
            if (snapScope.since) setTimeWindow(snapScope.since);
            void runSystemTriage({
              service: snapScope.service,
              group: snapScope.group,
              env: snapScope.env,
              since: snapScope.since ?? timeWindow,
              hostIds: snapScope.hostIds,
              kubeContexts: snapScope.kubeContexts,
              dbIds: snapScope.dbIds,
              obsIds: snapScope.obsIds,
              mqIds: snapScope.mqIds,
              httpUrls: snapScope.httpUrls,
            });
          }}
          onExitSnapshot={() => {
            const currentSig = normalizeScopeSignature(scopeKey, envFilter, targetFilter);
            setSnapshotFrozen(null);
            if (lastLiveTriageRef.current && lastLiveTriageRef.current.sig === currentSig) {
              triageScopeSigRef.current = currentSig;
              setTriageReport(lastLiveTriageRef.current.report);
            } else {
              triageScopeSigRef.current = "";
              setTriageReport(null);
            }
          }}
          investigations={investigations}
          activeInvestigation={activeInvestigation}
          savingInvestigation={savingInvestigation}
          onSelectInvestigation={applyInvestigation}
          onSaveInvestigation={handleSaveInvestigation}
          onOpenHandoff={handleOpenHandoff}
        />
      )}

      {/* Main Content */}
      {tab === "service" && (
        <AiOpsServiceHubTab
          inventory={inventory}
          topology={topology}
          triageReport={triageReport}
          plans={plans}
          investigations={investigations}
          envFilter={envFilter}
          metadataLoading={metadataLoading}
          metadataErrors={metadataErrors}
          onRetryMetadata={() => void loadAllMetadata()}
          activeServiceName={currentGroup ?? activeServiceName}
          onSelectService={(serviceName, source) => {
            transitionScope(source === "topology" ? `service:${serviceName}` : `group:${serviceName}`, null);
          }}
          onRunTriage={(opts) => {
            const hasObj = Boolean(opts.hostIds?.length || opts.kubeContexts?.length || opts.dbIds?.length);
            // User's explicit environment filter ALWAYS takes precedence over an inferred group env!
            const explicitServiceEnv =
              opts.env && opts.env !== "mixed" && opts.env !== "untagged" ? opts.env : undefined;
            const nextEnv = envFilter !== "all" ? envFilter : (explicitServiceEnv ?? "all");
            if (nextEnv !== envFilter) setEnvFilter(nextEnv);
            if (hasObj) {
              setTargetFilter({
                hostIds: opts.hostIds,
                kubeContexts: opts.kubeContexts,
                dbIds: opts.dbIds,
              });
            } else {
              setTargetFilter(null);
            }
            if (opts.service) setScopeKey(`service:${opts.service}`);
            else if (opts.group) setScopeKey(`group:${opts.group}`);
            else if (hasObj) setScopeKey("all");
            setTab("triage");
            void runSystemTriage({
              service: opts.service,
              group: opts.group,
              env: nextEnv === "all" ? undefined : nextEnv,
              hostIds: opts.hostIds,
              kubeContexts: opts.kubeContexts,
              dbIds: opts.dbIds,
              obsIds: undefined,
              mqIds: undefined,
              httpUrls: undefined,
            });
          }}
          onOpenTrace={(serviceName, source, env) => {
            const explicitServiceEnv = env && env !== "mixed" && env !== "untagged" ? env : undefined;
            const nextEnv = envFilter !== "all" ? envFilter : explicitServiceEnv;
            transitionScope(
              source === "topology" ? `service:${serviceName}` : `group:${serviceName}`,
              null,
              nextEnv,
            );
            setTab("trace");
          }}
          onOpenCompare={(hostIds, group) => {
            setCompareSeedHostIds(hostIds);
            if (group) setCompareSeedGroup(group);
            setTab("compare");
          }}
          onOpenCost={(serviceName, source, env) => {
            const explicitServiceEnv = env && env !== "mixed" && env !== "untagged" ? env : undefined;
            const nextEnv = envFilter !== "all" ? envFilter : explicitServiceEnv;
            transitionScope(
              source === "topology" ? `service:${serviceName}` : `group:${serviceName}`,
              null,
              nextEnv,
            );
            setTab("cost");
          }}
          onOpenTopology={(createNew) => {
            if (createNew) setTopoCreateToken((n) => n + 1);
            setTab("topology");
          }}
          onOpenOfflineDemo={() => {
            setTraceDemoToken((n) => n + 1);
            setTab("trace");
          }}
          onCreateChangeDraft={(draft) => {
            const hasHosts = Boolean(draft.hostIds?.length || draft.group);
            setChangeDraftPrefill({
              title: draft.title,
              group: draft.group,
              hostIds: draft.hostIds,
              reason: draft.reason,
              verifyKind: draft.verifyTarget ? "http" : undefined,
              verifyTarget: draft.verifyTarget,
              nonHostHint: hasHosts ? undefined : t("aiops.changesNonHostWarning"),
            });
            setTab("changes");
          }}
          onResumeInvestigation={(invId) => {
            applyInvestigation(invId);
            setTab("triage");
          }}
        />
      )}

      {tab === "triage" && (
        <div className="flex min-h-0 flex-1 overflow-hidden">
          <div className="flex min-h-0 min-w-0 flex-1 flex-col overflow-y-auto">
            {/* Prompt & Quick Run Bar */}
            <form
              onSubmit={(e) => {
                e.preventDefault();
                if (noAssetsAvailable) return;
                void runSystemTriage({ withAiSummary: !!promptInput.trim() });
              }}
              className="flex flex-wrap items-center gap-2 border-b border-edge px-4 py-2.5"
            >
              <input
                type="text"
                value={promptInput}
                onChange={(e) => setPromptInput(e.target.value)}
                aria-label={t("aiops.askPlaceholder")}
                placeholder={t("aiops.askPlaceholder")}
                className="min-w-[200px] flex-1 rounded-md border border-edge bg-panel px-3 py-1.5 text-xs text-neutral-100 placeholder:text-weak focus:border-accent focus:outline-none"
              />
              <button
                type="button"
                disabled={triaging || noAssetsAvailable}
                onClick={() => void runSystemTriage({ withAiSummary: false })}
                className="ui-btn ui-btn-primary ui-btn-sm"
              >
                {triaging ? <Loader2 size={13} className="animate-spin" /> : <Activity size={13} />}
                <span>{triaging ? t("aiops.runningTriage") : t("aiops.runTriage")}</span>
              </button>
              <button
                type="submit"
                disabled={triaging || aiLoading || noAssetsAvailable}
                className="ui-btn ui-btn-secondary ui-btn-sm"
              >
                {aiLoading ? <Loader2 size={13} className="animate-spin" /> : <Send size={12} />}
                <span>{aiLoading ? t("aiops.askingAi") : t("aiops.askButton")}</span>
              </button>
            </form>

            {!triageReport && coverageSummary}
            {!triageReport ? (
              noAssetsAvailable ? (
                <div className="px-4 py-5">
                  <p className="rounded-lg border border-edge bg-panel px-3.5 py-3 text-xs text-weak">
                    {t("aiops.triageNoAssets")}
                  </p>
                </div>
              ) : null
            ) : (
              <>
                {/* Root Cause Candidates */}
                <section className="border-b border-edge px-4 py-3">
                  <div className="mb-3 flex flex-wrap items-center justify-between gap-2">
                    <h2 className="text-xs font-medium text-neutral-100">
                      {t("aiops.rootCauses")} · {triageReport.scopeLabel}
                    </h2>
                    <div className="flex items-center gap-2">
                      {(triageReport.hosts?.nodes.length ?? 0) >= 2 && (
                        <button
                          type="button"
                          onClick={() => {
                            setCompareSeedHostIds(triageReport.hosts!.nodes.slice(0, 6).map((n) => n.hostId));
                            setTab("compare");
                          }}
                          className="inline-flex items-center gap-1 rounded-md border border-edge bg-bg px-2.5 py-1 text-[11px] text-neutral-200 hover:border-white/20"
                        >
                          <GitCompare size={11} />
                          <span>{t("aiops.actionCompare")}</span>
                        </button>
                      )}
                      <button
                        type="button"
                        onClick={() => openChangeDraftFromTriage(triageReport)}
                        className="inline-flex items-center gap-1 rounded-md border border-edge bg-bg px-2.5 py-1 text-[11px] text-neutral-200 hover:border-white/20"
                      >
                        <ShieldCheck size={11} />
                        <span>{t("aiops.actionCreatePlan")}</span>
                      </button>
                    </div>
                  </div>

                  {triageReport.rootCauseCandidates.length === 0 ? (
                    (() => {
                      const totalChecked =
                        (triageReport.overview?.hosts?.total ?? 0) +
                        (triageReport.overview?.kubernetes?.total ?? 0) +
                        (triageReport.overview?.databases?.total ?? 0) +
                        (triageReport.overview?.infra?.total ?? 0);
                      const hasIncompleteCoverage =
                        triageReport.denied.length > 0 || triageReport.gaps.length > 0 || totalChecked === 0;
                      return hasIncompleteCoverage ? (
                        <div
                          data-testid="triage-incomplete-coverage"
                          className="flex items-center gap-2 rounded-lg border border-warn/30 bg-warn/[0.06] px-3 py-2.5 text-xs text-warn"
                        >
                          <AlertTriangle size={14} className="shrink-0" />
                          <span>{t("aiops.triageIncompleteTitle")}</span>
                        </div>
                      ) : (
                        <div className="flex items-center gap-2 rounded-lg border border-ok/25 bg-ok/[0.06] px-3 py-2.5 text-xs text-ok">
                          <CheckCircle2 size={14} />
                          <span>{t("aiops.noAnomalies")}</span>
                        </div>
                      );
                    })()
                  ) : (
                    <div className="space-y-2.5">
                      {triageReport.rootCauseCandidates.map((cand) => (
                        <div key={cand.rank} className="border-l-2 border-edge pl-3">
                          <div className="flex flex-wrap items-center justify-between gap-2">
                            <span className="flex items-center gap-2 text-xs font-medium text-neutral-100">
                              <span
                                className={`h-2 w-2 rounded-full ${
                                  cand.confidence === "high" ? "bg-danger" : "bg-warn"
                                }`}
                              />
                              <span>
                                #{cand.rank} {cand.title}
                              </span>
                            </span>
                            <span className="rounded border border-edge px-1.5 py-0.5 font-mono text-[10px] uppercase text-weak">
                              {cand.category} · {cand.confidence}
                            </span>
                          </div>
                          <ul className="mt-2 space-y-1 pl-4 text-[11px] text-neutral-300">
                            {cand.evidence.slice(0, 4).map((ev, i) => (
                              <li key={i} className="list-disc">
                                <span className="font-mono text-weak">[{ev.asset}]</span> {ev.detail}
                              </li>
                            ))}
                          </ul>
                        </div>
                      ))}
                    </div>
                  )}
                </section>

                {coverageSummary}
                {aiAnalysis && (
                  <div className="border-b border-edge px-4 py-3">
                    <div className="mb-2 flex items-center gap-1.5 text-xs font-medium text-neutral-100">
                      <Sparkles size={13} />
                      <span>{t("aiops.aiSummaryTitle")}</span>
                    </div>
                    <pre className="whitespace-pre-wrap font-sans text-xs leading-relaxed text-neutral-200">
                      {aiAnalysis}
                    </pre>
                  </div>
                )}

                {aiError && !aiAnalysis && (
                  <div className="flex items-start gap-2 rounded-xl border border-warn/30 bg-warn/[0.06] px-3.5 py-2.5 text-xs text-warn">
                    <AlertTriangle size={14} className="mt-0.5 shrink-0" />
                    <span>
                      {t("aiops.aiSummaryFailed")}
                      {aiError}
                    </span>
                  </div>
                )}

                {/* Multi-Host Health Matrix */}
                {triageReport.hosts && triageReport.hosts.nodes.length > 0 && (
                  <section className="border-y border-edge">
                    <div className="flex items-center justify-between border-b border-edge px-4 py-2.5">
                      <h2 className="text-xs font-medium text-neutral-100">{t("aiops.hostMatrix")}</h2>
                      <span className="font-mono text-[11px] text-weak">
                        {triageReport.hosts.elapsedMs}ms
                      </span>
                    </div>
                    <div className="overflow-x-auto">
                      <table className="w-full border-collapse text-left text-xs">
                        <thead>
                          <tr className="border-b border-edge bg-bg/50 text-[11px] text-weak">
                            <th className="px-4 py-2 font-medium">{t("aiops.colHost")}</th>
                            <th className="px-3 py-2 font-medium">{t("aiops.colEnv")}</th>
                            <th className="px-3 py-2 font-medium">{t("aiops.colCpu")}</th>
                            <th className="px-3 py-2 font-medium">{t("aiops.colMem")}</th>
                            <th className="px-3 py-2 font-medium">{t("aiops.colDisk")}</th>
                            <th className="px-3 py-2 font-medium">{t("aiops.colDocker")}</th>
                            <th className="px-4 py-2 font-medium">{t("aiops.colStatus")}</th>
                          </tr>
                        </thead>
                        <tbody className="divide-y divide-edge/60">
                          {triageReport.hosts.nodes.map((node) => (
                            <tr key={node.hostId} className="hover:bg-white/[0.02]">
                              <td className="px-4 py-2">
                                <div className="font-medium text-neutral-100">{node.alias}</div>
                                <div className="font-mono text-[10px] text-weak">{node.host}</div>
                              </td>
                              <td className="px-3 py-2 font-mono text-[10.5px] uppercase text-weak">
                                {node.env}
                              </td>
                              <td className="px-3 py-2 font-mono text-[11px] tabular-nums text-neutral-300">
                                {node.metrics.load1m != null
                                  ? `${node.metrics.load1m.toFixed(2)} / ${node.metrics.cpuCores ?? "?"}C`
                                  : "-"}
                              </td>
                              <td className="px-3 py-2 font-mono text-[11px] tabular-nums text-neutral-300">
                                {node.metrics.memUsedPct != null ? `${node.metrics.memUsedPct}%` : "-"}
                              </td>
                              <td
                                className={`px-3 py-2 font-mono text-[11px] tabular-nums ${
                                  (node.metrics.maxDiskPct ?? 0) >= 90
                                    ? "text-danger"
                                    : (node.metrics.maxDiskPct ?? 0) >= 80
                                      ? "text-warn"
                                      : "text-neutral-300"
                                }`}
                              >
                                {node.metrics.maxDiskPct != null
                                  ? `${node.metrics.maxDiskPct}% (${node.metrics.maxDiskMount ?? "/"})`
                                  : "-"}
                              </td>
                              <td className="px-3 py-2 font-mono text-[11px] text-neutral-300">
                                {node.metrics.dockerTotal > 0
                                  ? `${node.metrics.dockerTotal}${node.metrics.dockerUnhealthy.length ? ` (${node.metrics.dockerUnhealthy.length}!)` : ""}`
                                  : "-"}
                              </td>
                              <td className="px-4 py-2">
                                <span
                                  className={`inline-flex items-center gap-1 text-[11px] ${
                                    node.status === "critical" || node.status === "unreachable"
                                      ? "text-danger"
                                      : node.status === "warning"
                                        ? "text-warn"
                                        : "text-ok"
                                  }`}
                                >
                                  {node.status === "critical" || node.status === "unreachable" ? (
                                    <XCircle size={12} />
                                  ) : node.status === "warning" ? (
                                    <AlertTriangle size={12} />
                                  ) : (
                                    <CheckCircle2 size={12} />
                                  )}
                                  <span>
                                    {node.status === "unreachable"
                                      ? t("aiops.unreachable")
                                      : node.status === "critical"
                                        ? t("aiops.critical")
                                        : node.status === "warning"
                                          ? t("aiops.warning")
                                          : t("aiops.healthy")}
                                  </span>
                                </span>
                              </td>
                            </tr>
                          ))}
                        </tbody>
                      </table>
                    </div>
                  </section>
                )}

                {/* Explicit Denied Targets */}
                {triageReport.denied.length > 0 && (
                  <section
                    data-testid="triage-denied-section"
                    className="rounded-xl border border-danger/30 bg-danger/[0.05] p-3.5"
                  >
                    <div className="mb-1.5 flex items-center gap-1.5 text-xs font-medium text-danger">
                      <XCircle size={13} />
                      <span>
                        {t("aiops.deniedTitle")} ({triageReport.denied.length})
                      </span>
                    </div>
                    <ul className="space-y-1 pl-4 text-[11px] text-neutral-300">
                      {triageReport.denied.map((d, idx) => (
                        <li key={`${d.assetType}-${d.id}-${idx}`} className="list-disc">
                          <span className="font-mono text-weak">
                            [{d.assetType}/{d.env}]
                          </span>{" "}
                          {d.label}: {d.reason}
                        </li>
                      ))}
                    </ul>
                  </section>
                )}

                {/* Explicit Permission / Telemetry Gaps */}
                {triageReport.gaps.length > 0 && (
                  <section className="rounded-xl border border-warn/30 bg-warn/[0.05] p-3.5">
                    <div className="mb-1.5 flex items-center gap-1.5 text-xs font-medium text-warn">
                      <AlertTriangle size={13} />
                      <span>{t("aiops.gapsTitle")}</span>
                    </div>
                    <ul className="space-y-1 pl-4 text-[11px] text-neutral-300">
                      {triageReport.gaps.map((g, idx) => (
                        <li key={idx} className="list-disc">
                          {g}
                        </li>
                      ))}
                    </ul>
                  </section>
                )}

                {/* Incident Timeline */}
                {triageReport.timeline.length > 0 && (
                  <section className="border-b border-edge px-4 py-3">
                    <h2 className="mb-2.5 flex items-center gap-1.5 text-xs font-medium text-neutral-100">
                      <Clock size={13} />
                      <span>{t("aiops.timelineTitle")}</span>
                    </h2>
                    <div className="space-y-1.5">
                      {triageReport.timeline.slice(0, 12).map((ev, i) => (
                        <div key={i} className="flex items-start gap-2.5 py-1 text-xs">
                          <span
                            className={`mt-1 h-1.5 w-1.5 shrink-0 rounded-full ${
                              ev.severity === "critical" ? "bg-danger" : "bg-warn"
                            }`}
                          />
                          <div className="min-w-0 flex-1">
                            <div className="flex flex-wrap items-center gap-2 font-mono text-[11px] text-weak">
                              <span>{ev.layer.toUpperCase()}</span>
                              <span>·</span>
                              <span className="text-neutral-300">{ev.asset}</span>
                              <span>·</span>
                              <span>{ev.evidenceRef}</span>
                            </div>
                            <div className="mt-0.5 text-neutral-200">{ev.summary}</div>
                          </div>
                        </div>
                      ))}
                    </div>
                  </section>
                )}
              </>
            )}
          </div>

          {/* Right Historical Incidents Rail */}
          <aside
            className={`${
              historyDrawerOpen ? "flex" : "hidden"
            } w-72 shrink-0 flex-col border-l border-edge bg-sidebar`}
          >
            <div className="border-b border-edge p-3">
              <div className="flex items-center justify-between">
                <span className="text-xs font-medium text-neutral-200">{t("aiops.historyTitle")}</span>
                <button
                  type="button"
                  className="ui-icon-btn ui-icon-btn-sm"
                  aria-label={t("common.close")}
                  onClick={() => setHistoryDrawerOpen(false)}
                >
                  <X size={13} aria-hidden="true" />
                </button>
              </div>
              <div className="relative mt-2">
                <Search
                  size={12}
                  className="pointer-events-none absolute left-2.5 top-1/2 -translate-y-1/2 text-weak"
                />
                <input
                  value={incidentQuery}
                  onChange={(e) => void handleSearchHistory(e.target.value)}
                  placeholder={t("aiops.historySearch")}
                  className="w-full rounded-lg border border-edge bg-bg py-1.5 pl-7 pr-2.5 text-[11px] text-neutral-200 placeholder:text-weak focus:border-white/25 focus:outline-none"
                />
              </div>
            </div>
            <div className="min-h-0 flex-1 space-y-1.5 overflow-y-auto p-2.5">
              {incidents.length === 0 ? (
                <p className="p-2 text-[11px] leading-relaxed text-weak">{t("aiops.noHistory")}</p>
              ) : (
                incidents.map((item) => (
                  <div
                    key={item.id}
                    className={`rounded-lg border px-2.5 py-2 transition-colors ${
                      triageReport?.incidentId === item.id
                        ? "border-white/20 bg-white/[0.08]"
                        : "border-transparent hover:bg-white/[0.04]"
                    }`}
                  >
                    <button
                      type="button"
                      onClick={() => {
                        if (item.report && item.report.incidentId) {
                          triageRequestSeqRef.current += 1;
                          setTriaging(false);
                          setAiLoading(false);
                          const derived = deriveReportScopeInfo(item.report, item.scopeLabel);
                          triageScopeSigRef.current = derived.sig;
                          setTriageReport(item.report);
                          const frozenInfo: SnapshotFrozenInfo = {
                            incidentId: item.id,
                            createdAt: item.createdAt,
                            scopeLabel: item.scopeLabel,
                            requestScope:
                              derived.resolution.kind !== "unresolvable"
                                ? derived.resolution.scope
                                : undefined,
                            scopeResolvable: derived.resolution.kind !== "unresolvable",
                          };
                          snapshotFrozenRef.current = frozenInfo;
                          setSnapshotFrozen(frozenInfo);
                        }
                      }}
                      className="flex w-full flex-col gap-1 text-left"
                    >
                      <div className="flex items-center gap-1.5">
                        <span
                          className={`h-1.5 w-1.5 shrink-0 rounded-full ${
                            item.severity === "critical"
                              ? "bg-danger"
                              : item.severity === "warning" || item.severity === "incomplete"
                                ? "bg-warn"
                                : "bg-ok"
                          }`}
                        />
                        <span className="truncate text-xs font-medium text-neutral-200">{item.title}</span>
                      </div>
                      <div className="flex items-center justify-between font-mono text-[10px] text-weak">
                        <span className="truncate">{item.scopeLabel}</span>
                        <span className="shrink-0">{item.createdAt.slice(5, 16).replace("T", " ")}</span>
                      </div>
                    </button>
                    <div className="mt-1.5 flex justify-end">
                      <button
                        type="button"
                        onClick={() => {
                          if (item.report && item.report.incidentId) {
                            triageRequestSeqRef.current += 1;
                            setTriaging(false);
                            setAiLoading(false);
                            const derived = deriveReportScopeInfo(item.report, item.scopeLabel);
                            triageScopeSigRef.current = derived.sig;
                            setTriageReport(item.report);
                            const frozenInfo: SnapshotFrozenInfo = {
                              incidentId: item.id,
                              createdAt: item.createdAt,
                              scopeLabel: item.scopeLabel,
                              requestScope:
                                derived.resolution.kind !== "unresolvable"
                                  ? derived.resolution.scope
                                  : undefined,
                              scopeResolvable: derived.resolution.kind !== "unresolvable",
                            };
                            snapshotFrozenRef.current = frozenInfo;
                            setSnapshotFrozen(frozenInfo);
                          }
                          useAiOpsChatStore.getState().continueFromIncident(item, {
                            scopeKey,
                            envFilter,
                            targetFilter,
                            targetFilterBadges,
                          });
                          setTab("chat");
                        }}
                        className="inline-flex items-center gap-1 rounded border border-edge bg-bg/80 px-2 py-0.5 text-[10px] text-neutral-300 transition-colors hover:border-white/20 hover:text-white"
                      >
                        <MessageSquare size={10} />
                        <span>{t("aiops.chatContinueIncident")}</span>
                      </button>
                    </div>
                  </div>
                ))
              )}
            </div>
          </aside>
        </div>
      )}

      {tab === "chat" && (
        <AiOpsChatTab
          scopeKey={scopeKey}
          envFilter={envFilter}
          targetFilter={targetFilter}
          targetFilterBadges={targetFilterBadges}
          onTriageReport={(rep) => {
            const currentSig = normalizeScopeSignature(scopeKey, envFilter, targetFilter);
            lastLiveTriageRef.current = { report: rep, sig: currentSig };
            // Never overwrite a pinned historical snapshot with an out-of-band live triage report.
            if (!snapshotFrozenRef.current) {
              triageScopeSigRef.current = currentSig;
              setTriageReport(rep);
            }
            void loadAllMetadata();
          }}
          onOpenEvidence={(rep) => {
            if (rep) {
              triageRequestSeqRef.current += 1;
              setTriaging(false);
              setAiLoading(false);
              const derived = deriveReportScopeInfo(rep);
              const currentSig = normalizeScopeSignature(scopeKey, envFilter, targetFilter);
              triageScopeSigRef.current = derived.sig;
              setTriageReport(rep);
              const isOlderThanLive =
                Boolean(lastLiveTriageRef.current?.report?.incidentId) &&
                rep.incidentId !== lastLiveTriageRef.current?.report?.incidentId;
              if (isOlderThanLive || derived.sig !== currentSig) {
                const matchedIncident = incidents.find((i) => i.id === rep.incidentId);
                const frozenInfo: SnapshotFrozenInfo = {
                  incidentId: rep.incidentId || "chat-evidence",
                  createdAt: matchedIncident?.createdAt || new Date().toISOString(),
                  scopeLabel: rep.scopeLabel,
                  requestScope:
                    derived.resolution.kind !== "unresolvable" ? derived.resolution.scope : undefined,
                  scopeResolvable: derived.resolution.kind !== "unresolvable",
                };
                snapshotFrozenRef.current = frozenInfo;
                setSnapshotFrozen(frozenInfo);
              } else {
                snapshotFrozenRef.current = null;
                setSnapshotFrozen(null);
              }
            }
            setTab("triage");
          }}
          onOpenCompare={(ids) => {
            setCompareSeedHostIds(ids);
            setTab("compare");
          }}
          onOpenChanges={(planId) => {
            if (planId) setSelectedPlanId(planId);
            setTab("changes");
            void loadAllMetadata();
          }}
          onCreateChangeDraft={(rep) => openChangeDraftFromTriage(rep)}
          onPlanCreated={() => {
            void loadAllMetadata();
          }}
        />
      )}

      <div
        className={tab === "trace" ? "flex min-h-0 flex-1 flex-col overflow-hidden" : "hidden"}
        aria-hidden={tab !== "trace"}
      >
        <AiOpsTraceTab
          inventory={inventory}
          topology={topology}
          initialService={activeServiceName}
          autoSampleToken={traceDemoToken}
          onReportChange={(rep) => {
            if (rep && !rep.isSample && rep.traceId) {
              setLastTraceId(rep.traceId);
            } else if (!rep) {
              setLastTraceId("");
            }
          }}
          onCreateChangeDraft={(draft) => {
            setChangeDraftPrefill(draft);
            setTab("changes");
          }}
        />
      </div>

      {visitedTabs.has("compare") && (
        <div
          className={tab === "compare" ? "flex min-h-0 flex-1 flex-col overflow-hidden" : "hidden"}
          aria-hidden={tab !== "compare"}
        >
          <AiOpsCompareTab
            inventory={inventory}
            initialHostIds={compareSeedHostIds}
            initialGroup={compareSeedGroup ?? currentGroup}
          />
        </div>
      )}

      {visitedTabs.has("topology") && (
        <div
          className={tab === "topology" ? "flex min-h-0 flex-1 flex-col overflow-hidden" : "hidden"}
          aria-hidden={tab !== "topology"}
        >
          <AiOpsTopologyTab
            inventory={inventory}
            topology={topology}
            triageReport={triageReport}
            openCreateToken={topoCreateToken}
            onRefresh={loadAllMetadata}
            onTriageService={(serviceName) => {
              setTargetFilter(null);
              setScopeKey(`service:${serviceName}`);
              setTab("triage");
              void runSystemTriage({
                service: serviceName,
                hostIds: [],
                kubeContexts: [],
                dbIds: [],
                obsIds: undefined,
                mqIds: undefined,
                httpUrls: undefined,
              });
            }}
          />
        </div>
      )}

      {visitedTabs.has("cost") && (
        <div
          className={tab === "cost" ? "flex min-h-0 flex-1 flex-col overflow-hidden" : "hidden"}
          aria-hidden={tab !== "cost"}
        >
          <AiOpsCostTab inventory={inventory} activeServiceName={activeServiceName} />
        </div>
      )}

      {visitedTabs.has("changes") && (
        <div
          className={tab === "changes" ? "flex min-h-0 flex-1 flex-col overflow-hidden" : "hidden"}
          aria-hidden={tab !== "changes"}
        >
          <AiOpsChangesTab
            inventory={inventory}
            plans={plans}
            initialGroup={currentGroup}
            initialPlanId={selectedPlanId}
            draftPrefill={changeDraftPrefill}
            onDraftPrefillConsumed={() => setChangeDraftPrefill(null)}
            onRefresh={loadAllMetadata}
          />
        </div>
      )}
    </div>
  );
}
