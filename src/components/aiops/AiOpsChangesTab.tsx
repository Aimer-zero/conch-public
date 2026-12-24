import { useEffect, useMemo, useState } from "react";
import {
  Activity,
  AlertTriangle,
  CheckCircle2,
  Loader2,
  Play,
  Plus,
  RotateCcw,
  ShieldCheck,
  XCircle,
} from "lucide-react";
import { Select } from "../Select";
import { ConfirmDialog } from "../ConfirmDialog";
import {
  opsEngineIpc,
  type BusinessVerifySpec,
  type ChangePlan,
  type MetricCompareOutcome,
  type SystemInventoryReport,
} from "../../lib/opsEngineIpc";
import { useI18nStore } from "../../lib/i18n";
import { useToastStore } from "../../stores/toast";
import { errMsg } from "../../lib/error";

type VerifyKind = "http" | "docker" | "command" | "metric_compare";

interface MetricDraft {
  source: string;
  promUrl: string;
  metricName: string;
  canaryQuery: string;
  baselineQuery: string;
  direction: "lower_is_better" | "higher_is_better";
  windowMins: string;
  maxPct: string;
  maxAbs: string;
  minObservationSecs: string;
  minSamples: string;
  seriesAggregation: "auto" | "max" | "min" | "avg" | "sum" | "p95";
  trafficQuery: string;
  minTraffic: string;
}

const DEFAULT_METRIC_DRAFT: MetricDraft = {
  source: "__direct__",
  promUrl: "http://127.0.0.1:9090",
  metricName: "login_error_rate",
  canaryQuery:
    'sum(rate(http_requests_total{app="login",track="canary",status=~"5.."}[5m])) / clamp_min(sum(rate(http_requests_total{app="login",track="canary"}[5m])), 1)',
  baselineQuery:
    'sum(rate(http_requests_total{app="login",track="stable",status=~"5.."}[5m])) / clamp_min(sum(rate(http_requests_total{app="login",track="stable"}[5m])), 1)',
  direction: "lower_is_better",
  windowMins: "15",
  maxPct: "50",
  maxAbs: "0.01",
  minObservationSecs: "60",
  minSamples: "2",
  seriesAggregation: "auto",
  trafficQuery: "",
  minTraffic: "",
};

function formatMetricVal(v: number): string {
  if (!Number.isFinite(v)) return "-";
  if (Math.abs(v) >= 100) return v.toFixed(1);
  if (Math.abs(v) >= 1) return v.toFixed(2);
  return v.toFixed(4);
}

function formatShortTime(epochSecs: number): string {
  if (!Number.isFinite(epochSecs) || epochSecs <= 0) return "";
  const d = new Date(epochSecs * 1000);
  const hh = String(d.getHours()).padStart(2, "0");
  const mm = String(d.getMinutes()).padStart(2, "0");
  return `${hh}:${mm}`;
}

function CanaryMetricChart({
  comparison,
  passed,
  status,
  canRollback,
  busyRollback,
  onQuickRollback,
  t,
}: {
  comparison: MetricCompareOutcome;
  passed: boolean;
  status?: string;
  canRollback: boolean;
  busyRollback: boolean;
  onQuickRollback: () => void;
  t: (k: string) => string;
}) {
  const effectiveStatus = status || comparison.status || (passed ? "passed" : "failed");
  const isInconclusive = effectiveStatus === "inconclusive";
  const isPassed = effectiveStatus === "passed";
  const width = 760;
  const height = 132;
  const padL = 48;
  const padR = 14;
  const padT = 12;
  const padB = 22;
  const plotW = width - padL - padR;
  const plotH = height - padT - padB;

  const allPts = [...comparison.canarySeries, ...comparison.baselineSeries];
  const minT = allPts.length > 0 ? Math.min(...allPts.map((p) => p.timestamp)) : 0;
  const maxT = allPts.length > 0 ? Math.max(...allPts.map((p) => p.timestamp)) : 1;
  const spanT = Math.max(maxT - minT, 1);

  const vals = allPts.map((p) => p.value).filter((v) => Number.isFinite(v));
  const rawMin = vals.length > 0 ? Math.min(...vals) : 0;
  const rawMax = vals.length > 0 ? Math.max(...vals) : 1;
  const yMin = rawMin > 0 ? rawMin * 0.9 : rawMin;
  const yMax = rawMax === yMin ? yMin + 1 : rawMax * 1.08;
  const spanY = Math.max(yMax - yMin, 1e-9);

  const toPolyline = (pts: { timestamp: number; value: number }[]) =>
    pts
      .map((p) => {
        const x = padL + ((p.timestamp - minT) / spanT) * plotW;
        const y = padT + plotH - ((p.value - yMin) / spanY) * plotH;
        return `${x.toFixed(1)},${y.toFixed(1)}`;
      })
      .join(" ");

  const canaryLine = toPolyline(comparison.canarySeries);
  const baselineLine = toPolyline(comparison.baselineSeries);
  const canaryColor = isPassed ? "#4cc38a" : isInconclusive ? "#d99b52" : "#e56b6f";
  const deltaText =
    comparison.relativeDeltaPct != null
      ? `${comparison.relativeDeltaPct >= 0 ? "+" : ""}${comparison.relativeDeltaPct.toFixed(1)}%`
      : `${comparison.absDelta >= 0 ? "+" : ""}${formatMetricVal(comparison.absDelta)}`;

  return (
    <div
      data-testid="canary-metric-compare-chart"
      className={`mt-2 rounded-lg border p-2.5 ${
        isPassed
          ? "border-edge bg-panel/70"
          : isInconclusive
            ? "border-warn/35 bg-warn/[0.04]"
            : "border-danger/35 bg-danger/[0.04]"
      }`}
    >
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex flex-wrap items-center gap-3 text-[11px]">
          <span className="inline-flex items-center gap-1.5 font-medium text-neutral-100">
            <Activity
              size={12}
              className={isPassed ? "text-ok" : isInconclusive ? "text-warn" : "text-danger"}
            />
            <span>{comparison.metricName}</span>
            <span className="font-mono text-[10px] text-weak">
              ({comparison.windowMins}m
              {comparison.seriesAggregation ? ` · ${comparison.seriesAggregation}` : ""}
              {typeof comparison.canarySeriesCount === "number" && comparison.canarySeriesCount > 0
                ? ` · ${comparison.canarySeriesCount}s`
                : ""}
              )
            </span>
          </span>
          {isInconclusive && (
            <span className="rounded border border-warn/40 bg-warn/10 px-1.5 py-0.5 text-[10px] text-warn">
              {t("aiops.changesMetricInconclusive")}
            </span>
          )}
          <span className="inline-flex items-center gap-1 font-mono text-[10.5px]">
            <span className="inline-block h-1.5 w-3 rounded-full" style={{ backgroundColor: canaryColor }} />
            <span className="text-weak">{t("aiops.changesMetricCanaryLabel")}:</span>
            <span className={isPassed ? "text-ok" : isInconclusive ? "text-warn" : "text-danger"}>
              {formatMetricVal(comparison.canaryAvg)}
            </span>
          </span>
          <span className="inline-flex items-center gap-1 font-mono text-[10.5px]">
            <span className="inline-block h-0.5 w-3 border-t border-dashed border-neutral-400" />
            <span className="text-weak">{t("aiops.changesMetricBaselineLabel")}:</span>
            <span className="text-neutral-300">{formatMetricVal(comparison.baselineAvg)}</span>
          </span>
          <span className="inline-flex items-center gap-1 font-mono text-[10.5px]">
            <span className="text-weak">{t("aiops.changesMetricDeltaLabel")}:</span>
            <span className={isPassed ? "text-ok" : isInconclusive ? "text-warn" : "text-danger"}>
              {deltaText}
            </span>
          </span>
        </div>
        {!isPassed && !isInconclusive && canRollback && (
          <button
            type="button"
            data-testid="metric-compare-quick-rollback"
            disabled={busyRollback}
            onClick={onQuickRollback}
            className="inline-flex items-center gap-1 rounded-md border border-danger/45 bg-danger/15 px-2 py-0.5 text-[11px] font-medium text-danger hover:bg-danger/25 disabled:opacity-45"
          >
            {busyRollback ? <Loader2 size={11} className="animate-spin" /> : <RotateCcw size={11} />}
            <span>{t("aiops.changesQuickRollback")}</span>
          </button>
        )}
      </div>
      {comparison.inconclusiveReasons && comparison.inconclusiveReasons.length > 0 && (
        <div className="mt-1.5 flex flex-wrap gap-1.5 text-[10.5px] text-warn">
          {comparison.inconclusiveReasons.map((reason, idx) => (
            <span key={idx} className="rounded border border-warn/30 bg-bg/70 px-1.5 py-0.5">
              {reason}
            </span>
          ))}
        </div>
      )}

      {allPts.length >= 2 && (
        <svg
          viewBox={`0 0 ${width} ${height}`}
          className="mt-2 h-28 w-full overflow-visible rounded border border-edge/70 bg-bg"
          role="img"
          aria-label={comparison.metricName}
        >
          {[0, 0.5, 1].map((ratio) => {
            const y = padT + plotH * ratio;
            const labelVal = yMax - spanY * ratio;
            return (
              <g key={ratio}>
                <line x1={padL} y1={y} x2={width - padR} y2={y} stroke="#232328" strokeWidth={1} />
                <text
                  x={padL - 5}
                  y={y + 3}
                  textAnchor="end"
                  fill="#71717a"
                  fontSize="9"
                  fontFamily="ui-monospace, SFMono-Regular, monospace"
                >
                  {formatMetricVal(labelVal)}
                </text>
              </g>
            );
          })}
          {baselineLine && (
            <polyline
              fill="none"
              stroke="#a1a1aa"
              strokeWidth={1.6}
              strokeDasharray="4 3"
              points={baselineLine}
            />
          )}
          {canaryLine && <polyline fill="none" stroke={canaryColor} strokeWidth={2} points={canaryLine} />}
          <text
            x={padL}
            y={height - 4}
            fill="#71717a"
            fontSize="9"
            fontFamily="ui-monospace, SFMono-Regular, monospace"
          >
            {formatShortTime(minT)}
          </text>
          <text
            x={width - padR}
            y={height - 4}
            textAnchor="end"
            fill="#71717a"
            fontSize="9"
            fontFamily="ui-monospace, SFMono-Regular, monospace"
          >
            {formatShortTime(maxT)}
          </text>
        </svg>
      )}
    </div>
  );
}

export interface ChangeDraftPrefill {
  title: string;
  reason?: string;
  impact?: string;
  group?: string;
  hostIds?: number[];
  verifyKind?: VerifyKind;
  verifyTarget?: string;
  nonHostHint?: string;
}

interface Props {
  inventory: SystemInventoryReport | null;
  plans: ChangePlan[];
  initialGroup?: string;
  initialPlanId?: string;
  draftPrefill?: ChangeDraftPrefill | null;
  onDraftPrefillConsumed?: () => void;
  onRefresh: () => Promise<void>;
}

export function resolveStepTargets(
  plan: ChangePlan,
  action: "canary" | "batch" | "retry_failed" | "rollback",
): ChangePlan["targets"] {
  const failedIds = new Set(plan.failedDeployHostIds ?? []);
  const deployedIds = new Set<number>(
    (plan.deployedHostIds?.length ?? 0) > 0
      ? (plan.deployedHostIds ?? [])
      : plan.executedHostIds.filter((id) => !failedIds.has(id)),
  );
  if (action === "canary") {
    const batch0 = plan.targets.filter((tg) => tg.batchIndex === 0);
    return batch0.length > 0 ? batch0 : plan.targets.filter((tg) => tg.isCanary);
  }
  if (action === "retry_failed") {
    const retryIds = new Set<number>(failedIds);
    for (const id of plan.executedHostIds) {
      if (!deployedIds.has(id)) retryIds.add(id);
    }
    return plan.targets.filter((tg) => retryIds.has(tg.hostId));
  }
  if (action === "rollback") {
    if (
      (plan.state === "rollback_partial_failed" || plan.state === "rollback_failed") &&
      (plan.rollbackFailedHostIds?.length ?? 0) > 0
    ) {
      const rbFailed = new Set(plan.rollbackFailedHostIds ?? []);
      return plan.targets.filter((tg) => rbFailed.has(tg.hostId));
    }
    const rbSucceeded = new Set(plan.rollbackSucceededHostIds ?? []);
    const pendingRollback = plan.targets.filter(
      (tg) => plan.executedHostIds.includes(tg.hostId) && !rbSucceeded.has(tg.hostId),
    );
    return pendingRollback.length > 0
      ? pendingRollback
      : plan.targets.filter((tg) => plan.executedHostIds.includes(tg.hostId));
  }
  // action === "batch": mirrors backend src-tauri/src/ops_engine/change_plan/state.rs::change_plan_run_step
  const requestedBatch = Math.max(plan.currentBatch ?? 1, 1);
  const pendingInBatch = plan.targets.filter(
    (tg) => tg.batchIndex === requestedBatch && !deployedIds.has(tg.hostId),
  );
  if (pendingInBatch.length > 0) return pendingInBatch;
  const remaining = plan.targets.filter((tg) => !deployedIds.has(tg.hostId));
  if (remaining.length === 0) return [];
  const nextBatch = Math.min(...remaining.map((tg) => tg.batchIndex));
  return remaining.filter((tg) => tg.batchIndex === nextBatch);
}

export function AiOpsChangesTab({
  inventory,
  plans,
  initialGroup,
  initialPlanId,
  draftPrefill,
  onDraftPrefillConsumed,
  onRefresh,
}: Props) {
  const t = useI18nStore((s) => s.t);
  const [selectedId, setSelectedId] = useState<string>(initialPlanId ?? "");
  const [creating, setCreating] = useState(false);

  const [busyAction, setBusyAction] = useState<string | null>(null);
  const [pendingConfirm, setPendingConfirm] = useState<{
    plan: ChangePlan;
    action: "canary" | "batch" | "retry_failed" | "rollback";
    confirmation: "APPROVE_CANARY" | "APPROVE_NEXT_BATCH" | "APPROVE_RETRY_FAILED" | "APPROVE_ROLLBACK";
    title: string;
    message: string;
    command: string;
    confirmLabel: string;
    danger: boolean;
  } | null>(null);

  const requestStepConfirm = (
    plan: ChangePlan,
    action: "canary" | "batch" | "retry_failed" | "rollback",
    confirmation: "APPROVE_CANARY" | "APPROVE_NEXT_BATCH" | "APPROVE_RETRY_FAILED" | "APPROVE_ROLLBACK",
  ) => {
    const isProd = plan.env.toLowerCase() === "prod";
    const envTag = isProd ? `[${t("aiops.changesConfirmProdTag")}]` : `[${plan.env.toUpperCase()}]`;
    const affectedTargets = resolveStepTargets(plan, action);
    const targetSummary =
      affectedTargets.length > 0
        ? `(${affectedTargets.length}/${plan.targets.length}) ${affectedTargets.map((tg) => `${tg.alias} (${tg.host})`).join(", ")}`
        : `0/${plan.targets.length}`;
    const cmdText = action === "rollback" ? plan.rollbackCommand || plan.command : plan.command;
    setPendingConfirm({
      plan,
      action,
      confirmation,
      title: action === "rollback" ? t("aiops.changesConfirmRollbackTitle") : t("aiops.changesConfirmTitle"),
      message: `${envTag} ${plan.title}\n${t("aiops.changesConfirmTargets")}: ${targetSummary}\n${t("aiops.changesConfirmCommand")}:`,
      command: cmdText,
      confirmLabel:
        action === "rollback" ? t("aiops.changesConfirmRollbackBtn") : t("aiops.changesConfirmExecBtn"),
      danger: action === "rollback" || isProd,
    });
  };

  const [title, setTitle] = useState("");
  const [reason, setReason] = useState("");
  const [impact, setImpact] = useState("");
  const [group, setGroup] = useState(initialGroup ?? "");
  const [pinnedHostIds, setPinnedHostIds] = useState<number[]>([]);
  const [nonHostHint, setNonHostHint] = useState("");
  const [command, setCommand] = useState("");
  const [preCheck, setPreCheck] = useState("docker ps");
  const [rollbackCmd, setRollbackCmd] = useState("");
  const [verifyKind, setVerifyKind] = useState<VerifyKind>("docker");
  const [verifyTarget, setVerifyTarget] = useState("");
  const [metricDraft, setMetricDraft] = useState<MetricDraft>(DEFAULT_METRIC_DRAFT);
  const [adhocVerifyKind, setAdhocVerifyKind] = useState<VerifyKind>("http");
  const [adhocVerifyTarget, setAdhocVerifyTarget] = useState("");
  const [adhocMetricDraft, setAdhocMetricDraft] = useState<MetricDraft>(DEFAULT_METRIC_DRAFT);

  useEffect(() => {
    if (initialPlanId) {
      setCreating(false);
      setSelectedId(initialPlanId);
    }
  }, [initialPlanId]);

  useEffect(() => {
    if (!draftPrefill) return;
    setCreating(true);
    setTitle(draftPrefill.title);
    setReason(draftPrefill.reason ?? "");
    setImpact(draftPrefill.impact ?? "");
    setGroup(draftPrefill.group ?? "");
    setPinnedHostIds(draftPrefill.hostIds ?? []);
    setNonHostHint(draftPrefill.nonHostHint ?? "");
    setCommand("");
    setPreCheck("");
    setRollbackCmd("");
    setVerifyKind(draftPrefill.verifyKind ?? "http");
    setVerifyTarget(draftPrefill.verifyTarget ?? "");
    onDraftPrefillConsumed?.();
  }, [draftPrefill, onDraftPrefillConsumed]);

  const promSourceOptions = useMemo(() => {
    const infraProms = (inventory?.infra ?? []).filter(
      (i) =>
        i.kind.toLowerCase().includes("prom") ||
        i.category.toLowerCase().includes("obs") ||
        i.category.toLowerCase().includes("monitor"),
    );
    return [
      ...infraProms.map((i) => ({ value: i.id, label: `${i.name} (${i.env.toUpperCase()})` })),
      { value: "__direct__", label: t("aiops.changesMetricDirectUrl") },
    ];
  }, [inventory, t]);

  const applyMetricPreset = (
    setter: (fn: (prev: MetricDraft) => MetricDraft) => void,
    preset: "error" | "latency" | "success",
  ) => {
    if (preset === "error") {
      setter((prev) => ({
        ...prev,
        metricName: "login_error_rate",
        canaryQuery: DEFAULT_METRIC_DRAFT.canaryQuery,
        baselineQuery: DEFAULT_METRIC_DRAFT.baselineQuery,
        direction: "lower_is_better",
        maxPct: "50",
        maxAbs: "0.01",
      }));
    } else if (preset === "latency") {
      setter((prev) => ({
        ...prev,
        metricName: "p95_latency_ms",
        canaryQuery:
          'histogram_quantile(0.95, sum(rate(http_request_duration_seconds_bucket{track="canary"}[5m])) by (le)) * 1000',
        baselineQuery:
          'histogram_quantile(0.95, sum(rate(http_request_duration_seconds_bucket{track="stable"}[5m])) by (le)) * 1000',
        direction: "lower_is_better",
        maxPct: "25",
        maxAbs: "80",
      }));
    } else {
      setter((prev) => ({
        ...prev,
        metricName: "order_success_rate",
        canaryQuery:
          'sum(rate(orders_total{track="canary",result="ok"}[5m])) / clamp_min(sum(rate(orders_total{track="canary"}[5m])), 1)',
        baselineQuery:
          'sum(rate(orders_total{track="stable",result="ok"}[5m])) / clamp_min(sum(rate(orders_total{track="stable"}[5m])), 1)',
        direction: "higher_is_better",
        maxPct: "5",
        maxAbs: "0.01",
      }));
    }
  };

  const active = plans.find((p) => p.id === selectedId) ?? plans[0];

  const allHosts = useMemo(() => inventory?.groups.flatMap((g) => g.hosts) ?? [], [inventory]);
  const pinnedHosts = useMemo(
    () =>
      pinnedHostIds
        .map((id) => allHosts.find((h) => h.id === id))
        .filter((h): h is NonNullable<typeof h> => Boolean(h)),
    [allHosts, pinnedHostIds],
  );
  const targetHostsForDraft =
    pinnedHostIds.length > 0
      ? pinnedHosts
      : group
        ? (inventory?.groups.find((g) => g.name === group)?.hosts ?? [])
        : [];
  const hasValidTarget = pinnedHostIds.length > 0 || Boolean(group);
  const requiresVerifyForDraft =
    targetHostsForDraft.length > 1 || targetHostsForDraft.some((h) => h.env.toLowerCase() === "prod");

  const isMetricDraftValid = (d: MetricDraft) =>
    Boolean(
      d.canaryQuery.trim() && d.baselineQuery.trim() && (d.source !== "__direct__" || d.promUrl.trim()),
    );

  const buildVerifySpecs = (kind: VerifyKind, targetRaw: string, md: MetricDraft): BusinessVerifySpec[] => {
    if (kind === "metric_compare") {
      if (!isMetricDraftValid(md)) return [];
      const windowMins = Math.max(1, Math.min(240, Number(md.windowMins) || 15));
      const maxPct = Number(md.maxPct);
      const maxAbs = Number(md.maxAbs);
      const minObsSecs = Number(md.minObservationSecs);
      const minSamples = Number(md.minSamples);
      const minTraffic = Number(md.minTraffic);
      return [
        {
          kind: "metric_compare",
          label: md.metricName.trim() || "Canary Metric Compare",
          obsConnectionId: md.source !== "__direct__" ? md.source : undefined,
          promUrl: md.source === "__direct__" ? md.promUrl.trim() : undefined,
          metricName: md.metricName.trim() || "canary_metric",
          canaryQuery: md.canaryQuery.trim(),
          baselineQuery: md.baselineQuery.trim(),
          windowMins,
          direction: md.direction,
          maxRelativeDegradationPct: Number.isFinite(maxPct) && maxPct > 0 ? maxPct : undefined,
          maxAbsDelta: Number.isFinite(maxAbs) && maxAbs > 0 ? maxAbs : undefined,
          minObservationSecs: Number.isFinite(minObsSecs) && minObsSecs >= 0 ? minObsSecs : undefined,
          minSamples: Number.isFinite(minSamples) && minSamples >= 1 ? Math.floor(minSamples) : undefined,
          seriesAggregation: md.seriesAggregation,
          trafficQuery: md.trafficQuery.trim() || undefined,
          minTraffic: Number.isFinite(minTraffic) && minTraffic > 0 ? minTraffic : undefined,
        },
      ];
    }
    const clean = targetRaw.trim();
    if (!clean) return [];
    if (kind === "http") {
      return [
        {
          kind: "http",
          label: "HTTP Health",
          url: clean,
          expectedStatus: 200,
          maxLatencyMs: 2000,
        },
      ];
    }
    if (kind === "docker") {
      return [
        {
          kind: "docker",
          label: `Docker ${clean}`,
          containerName: clean,
        },
      ];
    }
    return [
      {
        kind: "command",
        label: "Read-only Verify",
        command: clean,
      },
    ];
  };

  const draftHasVerify =
    verifyKind === "metric_compare" ? isMetricDraftValid(metricDraft) : Boolean(verifyTarget.trim());
  const adhocHasVerify =
    adhocVerifyKind === "metric_compare"
      ? isMetricDraftValid(adhocMetricDraft)
      : Boolean(adhocVerifyTarget.trim());

  const stateLabel = (state: ChangePlan["state"]) => {
    switch (state) {
      case "pending_approval":
        return t("aiops.statePending");
      case "approved":
        return t("aiops.stateApproved");
      case "executing":
        return t("aiops.stateExecuting");
      case "executed_unverified":
        return t("aiops.stateExecutedUnverified");
      case "observing":
        return t("aiops.stateObserving");
      case "canary_verified":
        return t("aiops.stateCanaryOk");
      case "rolling":
        return t("aiops.stateRolling");
      case "completed":
        return t("aiops.stateCompleted");
      case "paused_failed":
        return t("aiops.statePausedFailed");
      case "rolling_back":
        return t("aiops.stateRollingBack");
      case "rollback_partial_failed":
        return t("aiops.stateRollbackPartialFailed");
      case "rollback_failed":
        return t("aiops.stateRollbackFailed");
      case "rolled_back":
        return t("aiops.stateRolledBack");
    }
  };

  const handleCreate = async () => {
    if (!title.trim() || !command.trim()) return;
    if (!hasValidTarget) {
      useToastStore.getState().push("error", t("aiops.changesTargetRequired"));
      return;
    }
    const specs = buildVerifySpecs(verifyKind, verifyTarget, metricDraft);
    if (requiresVerifyForDraft && specs.length === 0) {
      useToastStore.getState().push("error", t("aiops.changesVerifyRequiredHint"));
      return;
    }
    setBusyAction("create");
    try {
      const created = await opsEngineIpc.changePlanCreate({
        title: title.trim(),
        reason: reason.trim() || t("aiops.changeReasonDefault"),
        impact: impact.trim() || t("aiops.changeImpactDefault"),
        command: command.trim(),
        preCheckCommand: preCheck.trim() || undefined,
        rollbackCommand: rollbackCmd.trim() || undefined,
        rollbackUnavailableReason: rollbackCmd.trim() ? undefined : t("aiops.manualRecoveryFallback"),
        group: pinnedHostIds.length > 0 ? undefined : group || undefined,
        hostIds: pinnedHostIds.length > 0 ? pinnedHostIds : undefined,
        verifySpecs: specs,
        canaryFirst: true,
      });
      setSelectedId(created.id);
      setCreating(false);
      setTitle("");
      setReason("");
      setImpact("");
      setPinnedHostIds([]);
      setNonHostHint("");
      setCommand("");
      setRollbackCmd("");
      setVerifyTarget("");
      await onRefresh();
    } catch (e) {
      useToastStore.getState().push("error", errMsg(e));
    } finally {
      setBusyAction(null);
    }
  };

  const runStep = async (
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
  ) => {
    setBusyAction(action);
    try {
      const updated = await opsEngineIpc.changePlanRunStep(planId, action, confirmation, verifySpecs);
      setSelectedId(updated.id);
      if (action === "verify") setAdhocVerifyTarget("");
      await onRefresh();
    } catch (e) {
      useToastStore.getState().push("error", errMsg(e));
    } finally {
      setBusyAction(null);
    }
  };

  return (
    <div className="flex min-h-0 flex-1 gap-4 overflow-hidden p-4">
      <div className="flex w-76 shrink-0 flex-col rounded-xl border border-edge bg-panel">
        <div className="flex items-center justify-between border-b border-edge px-3 py-2.5">
          <span className="flex items-center gap-1.5 text-xs font-medium text-neutral-100">
            <ShieldCheck size={14} />
            {t("aiops.changesTitle")}
          </span>
          <button
            type="button"
            onClick={() => setCreating((v) => !v)}
            className="inline-flex items-center gap-1 rounded-md border border-edge bg-bg px-2 py-1 text-[11px] text-neutral-200 hover:border-white/20"
          >
            <Plus size={11} />
            <span>{t("aiops.changesNew")}</span>
          </button>
        </div>
        <div className="min-h-0 flex-1 space-y-1 overflow-y-auto p-2">
          {plans.length === 0 ? (
            <div className="px-3 py-4 text-center text-[11px] text-weak">—</div>
          ) : (
            plans.map((p) => (
              <button
                key={p.id}
                type="button"
                onClick={() => {
                  setCreating(false);
                  setSelectedId(p.id);
                }}
                className={`flex w-full flex-col gap-1 rounded-lg border px-2.5 py-2 text-left transition-colors ${
                  active?.id === p.id && !creating
                    ? "border-white/20 bg-white/[0.08]"
                    : "border-transparent hover:bg-white/[0.04]"
                }`}
              >
                <div className="flex items-center justify-between gap-2">
                  <span className="truncate text-xs font-medium text-neutral-100">{p.title}</span>
                  <span
                    className={
                      p.env.toLowerCase() === "prod"
                        ? "shrink-0 rounded border border-danger/40 bg-danger/10 px-1.5 py-0.5 font-mono text-[9.5px] font-medium text-danger"
                        : "shrink-0 font-mono text-[9.5px] text-weak"
                    }
                  >
                    {p.env.toUpperCase()}
                  </span>
                </div>
                <div className="flex items-center justify-between text-[10px]">
                  <span
                    className={
                      p.state === "paused_failed" ||
                      p.state === "rollback_partial_failed" ||
                      p.state === "rollback_failed"
                        ? "text-danger"
                        : p.state === "completed" || p.state === "canary_verified"
                          ? "text-ok"
                          : p.state === "rolled_back"
                            ? "text-neutral-300"
                            : "text-warn"
                    }
                  >
                    {stateLabel(p.state)}
                  </span>
                  <span className="font-mono text-weak">
                    {p.executedHostIds.length}/{p.targets.length}
                  </span>
                </div>
              </button>
            ))
          )}
        </div>
      </div>

      <div className="min-h-0 flex-1 overflow-y-auto rounded-xl border border-edge bg-panel p-4">
        {creating ? (
          <div data-testid="changes-create-form" className="max-w-xl space-y-3">
            <h3 className="text-sm font-medium text-neutral-100">{t("aiops.changesNew")}</h3>
            {nonHostHint && (
              <div
                data-testid="changes-nonhost-warning"
                className="flex items-start gap-2 rounded-lg border border-warn/35 bg-warn/[0.06] px-3 py-2 text-[11px] text-warn"
              >
                <AlertTriangle size={13} className="mt-0.5 shrink-0" />
                <span>{nonHostHint}</span>
              </div>
            )}
            <div className="grid grid-cols-2 gap-3">
              <div>
                <label className="mb-1 block text-[11px] text-weak">{t("aiops.changesPlanTitle")}</label>
                <input
                  aria-label={t("aiops.changesPlanTitle")}
                  value={title}
                  onChange={(e) => setTitle(e.target.value)}
                  className="w-full rounded-lg border border-edge bg-bg px-3 py-1.5 text-xs text-neutral-100 focus:border-white/25 focus:outline-none"
                />
              </div>
              <div>
                <label className="mb-1 block text-[11px] text-weak">{t("aiops.topoBindGroup")}</label>
                <Select
                  aria-label={t("aiops.topoBindGroup")}
                  value={group}
                  onValueChange={(v) => {
                    setGroup(v);
                    setPinnedHostIds([]);
                    setNonHostHint("");
                  }}
                  className="w-full"
                  options={[
                    { value: "", label: t("aiops.changesSelectGroupPlaceholder") },
                    ...(inventory?.groups.map((g) => ({
                      value: g.name,
                      label: `${g.name} (${g.hosts.length})`,
                    })) ?? []),
                  ]}
                />
              </div>
            </div>
            {pinnedHostIds.length > 0 && (
              <div
                data-testid="changes-pinned-hosts"
                className="flex flex-wrap items-center justify-between gap-2 rounded-lg border border-edge bg-bg/80 px-3 py-2 text-[11px]"
              >
                <div className="flex flex-wrap items-center gap-1.5">
                  <span className="text-weak">{t("aiops.changesPinnedHosts")}:</span>
                  {pinnedHosts.length > 0
                    ? pinnedHosts.map((h) => (
                        <span
                          key={h.id}
                          className="rounded border border-edge bg-panel px-1.5 py-0.5 font-mono text-[10.5px] text-neutral-100"
                        >
                          {h.alias} ({h.host})
                        </span>
                      ))
                    : pinnedHostIds.map((id) => (
                        <span
                          key={id}
                          className="rounded border border-edge bg-panel px-1.5 py-0.5 font-mono text-[10.5px] text-neutral-100"
                        >
                          #{id}
                        </span>
                      ))}
                </div>
                <button
                  type="button"
                  onClick={() => setPinnedHostIds([])}
                  className="text-[10.5px] text-weak hover:text-neutral-200"
                >
                  {t("aiops.changesClearPinnedHosts")}
                </button>
              </div>
            )}
            <div className="grid grid-cols-2 gap-3">
              <div>
                <label className="mb-1 block text-[11px] text-weak">{t("aiops.changesReasonLabel")}</label>
                <input
                  aria-label={t("aiops.changesReasonLabel")}
                  value={reason}
                  onChange={(e) => setReason(e.target.value)}
                  className="w-full rounded-lg border border-edge bg-bg px-3 py-1.5 text-xs text-neutral-100 focus:border-white/25 focus:outline-none"
                />
              </div>
              <div>
                <label className="mb-1 block text-[11px] text-weak">{t("aiops.changesImpactLabel")}</label>
                <input
                  aria-label={t("aiops.changesImpactLabel")}
                  value={impact}
                  onChange={(e) => setImpact(e.target.value)}
                  className="w-full rounded-lg border border-edge bg-bg px-3 py-1.5 text-xs text-neutral-100 focus:border-white/25 focus:outline-none"
                />
              </div>
            </div>
            <div>
              <label className="mb-1 block text-[11px] text-weak">{t("aiops.changesCommand")}</label>
              <input
                value={command}
                onChange={(e) => setCommand(e.target.value)}
                placeholder="docker compose -f /srv/app/docker-compose.yml up -d"
                className="w-full rounded-lg border border-edge bg-bg px-3 py-1.5 font-mono text-xs text-neutral-100 focus:border-white/25 focus:outline-none"
              />
            </div>
            <div>
              <label className="mb-1 block text-[11px] text-weak">{t("aiops.changesPreCheck")}</label>
              <input
                value={preCheck}
                onChange={(e) => setPreCheck(e.target.value)}
                className="w-full rounded-lg border border-edge bg-bg px-3 py-1.5 font-mono text-xs text-neutral-100 focus:border-white/25 focus:outline-none"
              />
            </div>
            <div>
              <label className="mb-1 block text-[11px] text-weak">{t("aiops.changesRollback")}</label>
              <input
                value={rollbackCmd}
                onChange={(e) => setRollbackCmd(e.target.value)}
                placeholder="docker compose -f /srv/app/docker-compose.yml restart"
                className="w-full rounded-lg border border-edge bg-bg px-3 py-1.5 font-mono text-xs text-neutral-100 focus:border-white/25 focus:outline-none"
              />
            </div>
            <div className="grid grid-cols-2 gap-3">
              <div>
                <label className="mb-1 block text-[11px] text-weak">{t("aiops.changesVerifyType")}</label>
                <Select
                  aria-label={t("aiops.changesVerifyType")}
                  value={verifyKind}
                  onValueChange={(v) => setVerifyKind(v as VerifyKind)}
                  options={[
                    { value: "docker", label: t("aiops.changesVerifyDocker") },
                    { value: "http", label: t("aiops.changesVerifyHttp") },
                    { value: "command", label: t("aiops.changesVerifyCmd") },
                    { value: "metric_compare", label: t("aiops.changesVerifyMetric") },
                  ]}
                />
              </div>
              {verifyKind !== "metric_compare" ? (
                <div>
                  <label className="mb-1 block text-[11px] text-weak">
                    {t("aiops.changesVerifyTarget")}
                    {requiresVerifyForDraft && <span className="ml-1 text-warn">*</span>}
                  </label>
                  <input
                    value={verifyTarget}
                    onChange={(e) => setVerifyTarget(e.target.value)}
                    placeholder={verifyKind === "http" ? "http://127.0.0.1:8080/health" : "scheduler"}
                    className={`w-full rounded-lg border bg-bg px-3 py-1.5 font-mono text-xs text-neutral-100 focus:outline-none ${
                      requiresVerifyForDraft && !verifyTarget.trim()
                        ? "border-warn/50 focus:border-warn"
                        : "border-edge focus:border-white/25"
                    }`}
                  />
                </div>
              ) : (
                <div>
                  <label className="mb-1 block text-[11px] text-weak">
                    {t("aiops.changesMetricPromSource")}
                  </label>
                  <Select
                    aria-label={t("aiops.changesMetricPromSource")}
                    value={metricDraft.source}
                    onValueChange={(v) => setMetricDraft((prev) => ({ ...prev, source: v }))}
                    options={promSourceOptions}
                  />
                </div>
              )}
            </div>
            {verifyKind === "metric_compare" && (
              <div className="space-y-2.5 rounded-lg border border-edge bg-bg/70 p-3">
                <div className="flex flex-wrap items-center gap-1.5">
                  <button
                    type="button"
                    onClick={() => applyMetricPreset(setMetricDraft, "error")}
                    className="rounded border border-edge bg-panel px-2 py-0.5 text-[11px] text-neutral-200 hover:border-white/20"
                  >
                    {t("aiops.changesMetricPresetError")}
                  </button>
                  <button
                    type="button"
                    onClick={() => applyMetricPreset(setMetricDraft, "latency")}
                    className="rounded border border-edge bg-panel px-2 py-0.5 text-[11px] text-neutral-200 hover:border-white/20"
                  >
                    {t("aiops.changesMetricPresetLatency")}
                  </button>
                  <button
                    type="button"
                    onClick={() => applyMetricPreset(setMetricDraft, "success")}
                    className="rounded border border-edge bg-panel px-2 py-0.5 text-[11px] text-neutral-200 hover:border-white/20"
                  >
                    {t("aiops.changesMetricPresetSuccess")}
                  </button>
                </div>
                <div className="grid grid-cols-2 gap-2.5">
                  {metricDraft.source === "__direct__" && (
                    <div>
                      <label className="mb-1 block text-[10.5px] text-weak">
                        {t("aiops.changesMetricDirectUrl")}
                      </label>
                      <input
                        value={metricDraft.promUrl}
                        onChange={(e) => setMetricDraft((prev) => ({ ...prev, promUrl: e.target.value }))}
                        placeholder="http://127.0.0.1:9090"
                        className="w-full rounded-lg border border-edge bg-bg px-2.5 py-1.5 font-mono text-xs text-neutral-100 focus:border-white/25 focus:outline-none"
                      />
                    </div>
                  )}
                  <div>
                    <label className="mb-1 block text-[10.5px] text-weak">
                      {t("aiops.changesMetricDirection")}
                    </label>
                    <Select
                      aria-label={t("aiops.changesMetricDirection")}
                      value={metricDraft.direction}
                      onValueChange={(v) =>
                        setMetricDraft((prev) => ({
                          ...prev,
                          direction: v as "lower_is_better" | "higher_is_better",
                        }))
                      }
                      options={[
                        { value: "lower_is_better", label: t("aiops.changesMetricLowerBetter") },
                        { value: "higher_is_better", label: t("aiops.changesMetricHigherBetter") },
                      ]}
                    />
                  </div>
                </div>
                <div>
                  <label className="mb-1 block text-[10.5px] text-weak">
                    {t("aiops.changesMetricCanaryPromql")}
                  </label>
                  <input
                    value={metricDraft.canaryQuery}
                    onChange={(e) => setMetricDraft((prev) => ({ ...prev, canaryQuery: e.target.value }))}
                    className="w-full rounded-lg border border-edge bg-bg px-2.5 py-1.5 font-mono text-[11px] text-neutral-100 focus:border-white/25 focus:outline-none"
                  />
                </div>
                <div>
                  <label className="mb-1 block text-[10.5px] text-weak">
                    {t("aiops.changesMetricBaselinePromql")}
                  </label>
                  <input
                    value={metricDraft.baselineQuery}
                    onChange={(e) => setMetricDraft((prev) => ({ ...prev, baselineQuery: e.target.value }))}
                    className="w-full rounded-lg border border-edge bg-bg px-2.5 py-1.5 font-mono text-[11px] text-neutral-100 focus:border-white/25 focus:outline-none"
                  />
                </div>
                <div className="grid grid-cols-3 gap-2">
                  <div>
                    <label className="mb-1 block text-[10.5px] text-weak">
                      {t("aiops.changesMetricWindowMins")}
                    </label>
                    <input
                      type="number"
                      min={1}
                      max={240}
                      value={metricDraft.windowMins}
                      onChange={(e) => setMetricDraft((prev) => ({ ...prev, windowMins: e.target.value }))}
                      className="w-full rounded-lg border border-edge bg-bg px-2.5 py-1 font-mono text-xs text-neutral-100 focus:border-white/25 focus:outline-none"
                    />
                  </div>
                  <div>
                    <label className="mb-1 block text-[10.5px] text-weak">
                      {t("aiops.changesMetricMaxPct")}
                    </label>
                    <input
                      type="number"
                      step="1"
                      value={metricDraft.maxPct}
                      onChange={(e) => setMetricDraft((prev) => ({ ...prev, maxPct: e.target.value }))}
                      className="w-full rounded-lg border border-edge bg-bg px-2.5 py-1 font-mono text-xs text-neutral-100 focus:border-white/25 focus:outline-none"
                    />
                  </div>
                  <div>
                    <label className="mb-1 block text-[10.5px] text-weak">
                      {t("aiops.changesMetricMaxAbs")}
                    </label>
                    <input
                      type="number"
                      step="0.001"
                      value={metricDraft.maxAbs}
                      onChange={(e) => setMetricDraft((prev) => ({ ...prev, maxAbs: e.target.value }))}
                      className="w-full rounded-lg border border-edge bg-bg px-2.5 py-1 font-mono text-xs text-neutral-100 focus:border-white/25 focus:outline-none"
                    />
                  </div>
                </div>
                <div className="grid grid-cols-3 gap-2">
                  <div>
                    <label className="mb-1 block text-[10.5px] text-weak">
                      {t("aiops.changesMetricMinObsSecs")}
                    </label>
                    <input
                      type="number"
                      min={0}
                      max={3600}
                      value={metricDraft.minObservationSecs}
                      onChange={(e) =>
                        setMetricDraft((prev) => ({ ...prev, minObservationSecs: e.target.value }))
                      }
                      className="w-full rounded-lg border border-edge bg-bg px-2.5 py-1 font-mono text-xs text-neutral-100 focus:border-white/25 focus:outline-none"
                    />
                  </div>
                  <div>
                    <label className="mb-1 block text-[10.5px] text-weak">
                      {t("aiops.changesMetricMinSamples")}
                    </label>
                    <input
                      type="number"
                      min={1}
                      max={50}
                      value={metricDraft.minSamples}
                      onChange={(e) => setMetricDraft((prev) => ({ ...prev, minSamples: e.target.value }))}
                      className="w-full rounded-lg border border-edge bg-bg px-2.5 py-1 font-mono text-xs text-neutral-100 focus:border-white/25 focus:outline-none"
                    />
                  </div>
                  <div>
                    <label className="mb-1 block text-[10.5px] text-weak">
                      {t("aiops.changesMetricAggRule")}
                    </label>
                    <Select
                      aria-label={t("aiops.changesMetricAggRule")}
                      value={metricDraft.seriesAggregation}
                      onValueChange={(v) =>
                        setMetricDraft((prev) => ({
                          ...prev,
                          seriesAggregation: v as MetricDraft["seriesAggregation"],
                        }))
                      }
                      className="!h-7 !py-0.5 !text-[11px]"
                      options={[
                        { value: "auto", label: t("aiops.changesMetricAggAuto") },
                        { value: "max", label: t("aiops.changesMetricAggMax") },
                        { value: "min", label: t("aiops.changesMetricAggMin") },
                        { value: "avg", label: t("aiops.changesMetricAggAvg") },
                        { value: "sum", label: t("aiops.changesMetricAggSum") },
                        { value: "p95", label: t("aiops.changesMetricAggP95") },
                      ]}
                    />
                  </div>
                </div>
                <div className="grid grid-cols-[1fr_140px] gap-2">
                  <div>
                    <label className="mb-1 block text-[10.5px] text-weak">
                      {t("aiops.changesMetricTrafficPromql")}
                    </label>
                    <input
                      value={metricDraft.trafficQuery}
                      onChange={(e) => setMetricDraft((prev) => ({ ...prev, trafficQuery: e.target.value }))}
                      placeholder='sum(rate(http_requests_total{track="canary"}[5m]))'
                      className="w-full rounded-lg border border-edge bg-bg px-2.5 py-1 font-mono text-[11px] text-neutral-100 focus:border-white/25 focus:outline-none"
                    />
                  </div>
                  <div>
                    <label className="mb-1 block text-[10.5px] text-weak">
                      {t("aiops.changesMetricMinTraffic")}
                    </label>
                    <input
                      type="number"
                      step="0.5"
                      min={0}
                      value={metricDraft.minTraffic}
                      onChange={(e) => setMetricDraft((prev) => ({ ...prev, minTraffic: e.target.value }))}
                      placeholder="1.0"
                      className="w-full rounded-lg border border-edge bg-bg px-2.5 py-1 font-mono text-xs text-neutral-100 focus:border-white/25 focus:outline-none"
                    />
                  </div>
                </div>
              </div>
            )}
            {!hasValidTarget && !nonHostHint && (
              <div
                data-testid="changes-target-required-hint"
                className="flex items-start gap-2 rounded-lg border border-warn/35 bg-warn/[0.06] px-3 py-2 text-[11px] text-warn"
              >
                <AlertTriangle size={13} className="mt-0.5 shrink-0" />
                <span>{t("aiops.changesTargetRequired")}</span>
              </div>
            )}
            {requiresVerifyForDraft && !draftHasVerify && (
              <div
                data-testid="changes-verify-required-hint"
                className="flex items-start gap-2 rounded-lg border border-warn/35 bg-warn/[0.06] px-3 py-2 text-[11px] text-warn"
              >
                <AlertTriangle size={13} className="mt-0.5 shrink-0" />
                <span>{t("aiops.changesVerifyRequiredHint")}</span>
              </div>
            )}
            <div className="flex items-center gap-2 pt-2">
              <button
                type="button"
                disabled={
                  busyAction === "create" ||
                  !hasValidTarget ||
                  !title.trim() ||
                  !command.trim() ||
                  (requiresVerifyForDraft && !draftHasVerify)
                }
                onClick={() => void handleCreate()}
                className="rounded-lg border border-white/15 bg-white/[0.1] px-3 py-1.5 text-xs font-medium text-neutral-100 hover:bg-white/[0.16] disabled:opacity-45"
              >
                {t("aiops.changesCreate")}
              </button>
              <button
                type="button"
                onClick={() => setCreating(false)}
                className="rounded-lg border border-edge px-3 py-1.5 text-xs text-weak hover:text-neutral-200"
              >
                {t("aiops.cancel")}
              </button>
            </div>
          </div>
        ) : active ? (
          <div className="space-y-4">
            <div className="flex flex-wrap items-start justify-between gap-3 border-b border-edge pb-3">
              <div>
                <div className="flex flex-wrap items-center gap-2">
                  <h3 className="text-sm font-medium text-neutral-100">{active.title}</h3>
                  <span
                    className={
                      active.env.toLowerCase() === "prod"
                        ? "rounded border border-danger/40 bg-danger/10 px-1.5 py-0.5 font-mono text-[10px] font-medium text-danger"
                        : "rounded border border-edge bg-bg px-1.5 py-0.5 font-mono text-[10px] text-weak"
                    }
                  >
                    {active.env.toUpperCase()}
                  </span>
                  <span
                    className={`rounded px-1.5 py-0.5 text-[10px] ${
                      active.state === "paused_failed" ||
                      active.state === "rollback_partial_failed" ||
                      active.state === "rollback_failed"
                        ? "border border-danger/35 bg-danger/10 text-danger"
                        : active.state === "completed" || active.state === "canary_verified"
                          ? "border border-ok/35 bg-ok/10 text-ok"
                          : "border border-warn/35 bg-warn/10 text-warn"
                    }`}
                  >
                    {stateLabel(active.state)}
                  </span>
                </div>
                <p className="mt-1 font-mono text-[11px] text-neutral-300">{active.command}</p>
                {active.rollbackCommand && (
                  <p className="mt-1 font-mono text-[11px] text-weak">
                    {t("aiops.changesRollbackPrefix")}: {active.rollbackCommand}
                  </p>
                )}
              </div>

              <div className="flex flex-wrap items-center gap-2">
                {active.state === "pending_approval" && (
                  <button
                    type="button"
                    disabled={busyAction !== null}
                    onClick={() => void runStep(active.id, "approve", "APPROVE_PLAN")}
                    className="inline-flex items-center gap-1.5 rounded-lg border border-ok/40 bg-ok/15 px-3 py-1.5 text-xs font-medium text-ok hover:bg-ok/25"
                  >
                    <ShieldCheck size={13} />
                    <span>{t("aiops.changesApprove")}</span>
                  </button>
                )}
                {active.state === "approved" && (
                  <button
                    type="button"
                    disabled={busyAction !== null}
                    onClick={() => requestStepConfirm(active, "canary", "APPROVE_CANARY")}
                    className="inline-flex items-center gap-1.5 rounded-lg border border-white/20 bg-white/[0.1] px-3 py-1.5 text-xs font-medium text-white hover:bg-white/[0.16]"
                  >
                    {busyAction === "canary" ? (
                      <Loader2 size={13} className="animate-spin" />
                    ) : (
                      <Play size={13} />
                    )}
                    <span>{t("aiops.changesRunCanary")}</span>
                  </button>
                )}
                {(active.state === "canary_verified" || active.state === "rolling") &&
                  (active.failedDeployHostIds?.length ?? 0) === 0 &&
                  (!(active.env === "prod" || active.targets.length > 1) ||
                    Boolean(active.lastVerify?.passed && active.lastVerify.checks.length > 0)) && (
                    <button
                      type="button"
                      disabled={busyAction !== null}
                      onClick={() => requestStepConfirm(active, "batch", "APPROVE_NEXT_BATCH")}
                      className="inline-flex items-center gap-1.5 rounded-lg border border-white/20 bg-white/[0.1] px-3 py-1.5 text-xs font-medium text-white hover:bg-white/[0.16]"
                    >
                      {busyAction === "batch" ? (
                        <Loader2 size={13} className="animate-spin" />
                      ) : (
                        <Play size={13} />
                      )}
                      <span>{t("aiops.changesRunBatch")}</span>
                    </button>
                  )}
                {(active.failedDeployHostIds?.length ?? 0) > 0 &&
                  (active.state === "paused_failed" ||
                    active.state === "executed_unverified" ||
                    active.state === "observing") && (
                    <button
                      type="button"
                      data-testid="changes-retry-failed-deploy"
                      disabled={busyAction !== null}
                      onClick={() => requestStepConfirm(active, "retry_failed", "APPROVE_RETRY_FAILED")}
                      className="inline-flex items-center gap-1.5 rounded-lg border border-warn/45 bg-warn/15 px-3 py-1.5 text-xs font-medium text-warn hover:bg-warn/25"
                    >
                      {busyAction === "retry_failed" ? (
                        <Loader2 size={13} className="animate-spin" />
                      ) : (
                        <Play size={13} />
                      )}
                      <span>
                        {`${t("aiops.changesRetryFailedDeploy")} (${active.failedDeployHostIds?.length})`}
                      </span>
                    </button>
                  )}
                {active.executedHostIds.length > 0 &&
                  active.verifySpecs.length > 0 &&
                  (active.state === "observing" ||
                    active.state === "paused_failed" ||
                    active.state === "rollback_partial_failed" ||
                    active.state === "rollback_failed" ||
                    active.state === "rolled_back") && (
                    <button
                      type="button"
                      data-testid="changes-reverify-health"
                      disabled={busyAction !== null}
                      onClick={() => void runStep(active.id, "verify", "RUN_VERIFY")}
                      className="inline-flex items-center gap-1.5 rounded-lg border border-ok/40 bg-ok/10 px-3 py-1.5 text-xs font-medium text-ok hover:bg-ok/20"
                    >
                      {busyAction === "verify" ? (
                        <Loader2 size={13} className="animate-spin" />
                      ) : (
                        <ShieldCheck size={13} />
                      )}
                      <span>{t("aiops.changesReverifyHealth")}</span>
                    </button>
                  )}
                {active.executedHostIds.length > 0 &&
                  active.rollbackCommand &&
                  active.state !== "rolled_back" && (
                    <button
                      type="button"
                      data-testid={
                        active.state === "rollback_partial_failed" || active.state === "rollback_failed"
                          ? "changes-retry-failed-rollback"
                          : "changes-rollback-btn"
                      }
                      disabled={busyAction !== null}
                      onClick={() => requestStepConfirm(active, "rollback", "APPROVE_ROLLBACK")}
                      className="inline-flex items-center gap-1.5 rounded-lg border border-danger/40 bg-danger/10 px-3 py-1.5 text-xs font-medium text-danger hover:bg-danger/20"
                    >
                      {busyAction === "rollback" ? (
                        <Loader2 size={13} className="animate-spin" />
                      ) : (
                        <RotateCcw size={13} />
                      )}
                      <span>
                        {(active.state === "rollback_partial_failed" || active.state === "rollback_failed") &&
                        (active.rollbackFailedHostIds?.length ?? 0) > 0
                          ? `${t("aiops.changesRetryFailedRollback")} (${active.rollbackFailedHostIds?.length})`
                          : t("aiops.changesRollbackBtn")}
                      </span>
                    </button>
                  )}
              </div>
            </div>

            {(active.state === "rollback_partial_failed" || active.state === "rollback_failed") && (
              <div
                data-testid="changes-rollback-partial-banner"
                className="flex items-start gap-2 rounded-xl border border-danger/40 bg-danger/[0.06] px-3.5 py-2.5 text-xs text-danger"
              >
                <AlertTriangle size={14} className="mt-0.5 shrink-0" />
                <span>
                  {active.state === "rollback_partial_failed"
                    ? t("aiops.changesRollbackPartialBanner")
                    : t("aiops.changesRollbackFailedBanner")}
                </span>
              </div>
            )}

            {active.state === "observing" && (
              <div
                data-testid="changes-observing-banner"
                className="flex items-start gap-2 rounded-xl border border-warn/40 bg-warn/[0.06] px-3.5 py-2.5 text-xs text-warn"
              >
                <AlertTriangle size={14} className="mt-0.5 shrink-0" />
                <span>{t("aiops.changesObservingBanner")}</span>
              </div>
            )}

            {(active.failedDeployHostIds?.length ?? 0) > 0 && active.state === "paused_failed" && (
              <div
                data-testid="changes-deploy-failed-banner"
                className="flex items-start gap-2 rounded-xl border border-danger/40 bg-danger/[0.06] px-3.5 py-2.5 text-xs text-danger"
              >
                <AlertTriangle size={14} className="mt-0.5 shrink-0" />
                <span>{t("aiops.changesDeployFailedBanner")}</span>
              </div>
            )}

            <div className="grid grid-cols-1 gap-2 sm:grid-cols-2 lg:grid-cols-3">
              {active.targets.map((tg) => {
                const failedDeploy = (active.failedDeployHostIds ?? []).includes(tg.hostId);
                const hasExplicitDeployLists =
                  (active.deployedHostIds?.length ?? 0) > 0 || (active.failedDeployHostIds?.length ?? 0) > 0;
                const deployedOk = hasExplicitDeployLists
                  ? (active.deployedHostIds ?? []).includes(tg.hostId) && !failedDeploy
                  : active.executedHostIds.includes(tg.hostId) && !failedDeploy;
                const rbOk = (active.rollbackSucceededHostIds ?? []).includes(tg.hostId);
                const rbFail = (active.rollbackFailedHostIds ?? []).includes(tg.hostId);
                return (
                  <div
                    key={tg.hostId}
                    className={`flex items-center justify-between rounded-lg border px-3 py-2 text-xs ${
                      rbFail || failedDeploy ? "border-danger/40 bg-danger/[0.05]" : "border-edge bg-bg/80"
                    }`}
                  >
                    <div className="min-w-0">
                      <div className="truncate font-medium text-neutral-200">{tg.alias}</div>
                      <div className="font-mono text-[10px] text-weak">
                        {tg.host}:{tg.port} · {tg.env.toUpperCase()}
                      </div>
                    </div>
                    <div className="flex shrink-0 items-center gap-1">
                      {failedDeploy && !rbOk && (
                        <span className="rounded border border-danger/40 bg-danger/10 px-1.5 py-0.5 text-[10px] text-danger">
                          {t("aiops.hostBadgeDeployFailed")}
                        </span>
                      )}
                      {rbFail && (
                        <span className="rounded border border-danger/40 bg-danger/10 px-1.5 py-0.5 text-[10px] text-danger">
                          {t("aiops.hostBadgeRollbackFailed")}
                        </span>
                      )}
                      {rbOk && (
                        <span className="rounded border border-ok/35 bg-ok/10 px-1.5 py-0.5 text-[10px] text-ok">
                          {t("aiops.hostBadgeRolledBack")}
                        </span>
                      )}
                      <span
                        className={`shrink-0 rounded px-1.5 py-0.5 text-[10px] ${
                          deployedOk
                            ? "border border-ok/30 bg-ok/10 text-ok"
                            : tg.isCanary
                              ? "border border-warn/30 bg-warn/10 text-warn"
                              : "border border-edge text-weak"
                        }`}
                      >
                        {tg.isCanary ? t("aiops.canaryBadge") : `${t("aiops.batchBadge")} ${tg.batchIndex}`}
                      </span>
                    </div>
                  </div>
                );
              })}
            </div>

            {active.state === "executed_unverified" && (
              <div
                data-testid="changes-unverified-gate"
                className="space-y-2.5 rounded-xl border border-warn/40 bg-warn/[0.06] p-3.5"
              >
                <div className="flex items-start gap-2 text-xs text-warn">
                  <AlertTriangle size={14} className="mt-0.5 shrink-0" />
                  <span>{t("aiops.changesUnverifiedBanner")}</span>
                </div>
                <div className="flex flex-wrap items-center gap-2">
                  <div className="w-48">
                    <Select
                      aria-label={t("aiops.changesVerifyType")}
                      value={adhocVerifyKind}
                      onValueChange={(v) => setAdhocVerifyKind(v as VerifyKind)}
                      options={[
                        { value: "http", label: t("aiops.changesVerifyHttp") },
                        { value: "docker", label: t("aiops.changesVerifyDocker") },
                        { value: "command", label: t("aiops.changesVerifyCmd") },
                        { value: "metric_compare", label: t("aiops.changesVerifyMetric") },
                      ]}
                      className="!h-8 !py-1 !text-xs"
                    />
                  </div>
                  {adhocVerifyKind !== "metric_compare" && (
                    <input
                      value={adhocVerifyTarget}
                      onChange={(e) => setAdhocVerifyTarget(e.target.value)}
                      placeholder={adhocVerifyKind === "http" ? "http://127.0.0.1:8080/health" : "scheduler"}
                      className="min-w-[220px] flex-1 rounded-lg border border-edge bg-bg px-3 py-1.5 font-mono text-xs text-neutral-100 focus:border-white/25 focus:outline-none"
                    />
                  )}
                  <button
                    type="button"
                    disabled={busyAction !== null || !adhocHasVerify}
                    onClick={() =>
                      void runStep(
                        active.id,
                        "verify",
                        "RUN_VERIFY",
                        buildVerifySpecs(adhocVerifyKind, adhocVerifyTarget, adhocMetricDraft),
                      )
                    }
                    className="inline-flex items-center gap-1.5 rounded-lg border border-ok/40 bg-ok/15 px-3 py-1.5 text-xs font-medium text-ok hover:bg-ok/25 disabled:opacity-45"
                  >
                    {busyAction === "verify" ? (
                      <Loader2 size={12} className="animate-spin" />
                    ) : (
                      <ShieldCheck size={12} />
                    )}
                    <span>{t("aiops.changesRunVerifyBtn")}</span>
                  </button>
                </div>
                {adhocVerifyKind === "metric_compare" && (
                  <div className="grid grid-cols-1 gap-2 pt-1 sm:grid-cols-2">
                    <input
                      value={adhocMetricDraft.promUrl}
                      onChange={(e) =>
                        setAdhocMetricDraft((prev) => ({
                          ...prev,
                          source: "__direct__",
                          promUrl: e.target.value,
                        }))
                      }
                      placeholder="http://127.0.0.1:9090"
                      className="rounded-lg border border-edge bg-bg px-2.5 py-1 font-mono text-[11px] text-neutral-100 focus:border-white/25 focus:outline-none"
                    />
                    <input
                      value={adhocMetricDraft.metricName}
                      onChange={(e) =>
                        setAdhocMetricDraft((prev) => ({ ...prev, metricName: e.target.value }))
                      }
                      placeholder="login_error_rate"
                      className="rounded-lg border border-edge bg-bg px-2.5 py-1 font-mono text-[11px] text-neutral-100 focus:border-white/25 focus:outline-none"
                    />
                    <input
                      value={adhocMetricDraft.canaryQuery}
                      onChange={(e) =>
                        setAdhocMetricDraft((prev) => ({ ...prev, canaryQuery: e.target.value }))
                      }
                      placeholder={t("aiops.changesMetricCanaryPromql")}
                      className="rounded-lg border border-edge bg-bg px-2.5 py-1 font-mono text-[11px] text-neutral-100 focus:border-white/25 focus:outline-none"
                    />
                    <input
                      value={adhocMetricDraft.baselineQuery}
                      onChange={(e) =>
                        setAdhocMetricDraft((prev) => ({ ...prev, baselineQuery: e.target.value }))
                      }
                      placeholder={t("aiops.changesMetricBaselinePromql")}
                      className="rounded-lg border border-edge bg-bg px-2.5 py-1 font-mono text-[11px] text-neutral-100 focus:border-white/25 focus:outline-none"
                    />
                  </div>
                )}
              </div>
            )}

            {active.lastVerify && (
              <div className="rounded-lg border border-edge bg-bg/80 p-3">
                <div className="flex items-center gap-2 text-xs font-medium">
                  {active.lastVerify.passed ? (
                    <CheckCircle2 size={14} className="text-ok" />
                  ) : active.lastVerify.status === "inconclusive" ? (
                    <AlertTriangle size={14} className="text-warn" />
                  ) : (
                    <AlertTriangle size={14} className="text-danger" />
                  )}
                  <span
                    className={
                      active.lastVerify.passed
                        ? "text-ok"
                        : active.lastVerify.status === "inconclusive"
                          ? "text-warn"
                          : "text-danger"
                    }
                  >
                    {active.lastVerify.summary}
                  </span>
                </div>
                <div className="mt-2 space-y-2">
                  {active.lastVerify.checks.map((c, idx) => (
                    <div key={idx}>
                      <div className="flex items-center justify-between gap-2 font-mono text-[11px] text-neutral-300">
                        <span className="flex min-w-0 items-center gap-1.5">
                          {c.passed ? (
                            <CheckCircle2 size={11} className="shrink-0 text-ok" />
                          ) : c.status === "inconclusive" ? (
                            <AlertTriangle size={11} className="shrink-0 text-warn" />
                          ) : (
                            <XCircle size={11} className="shrink-0 text-danger" />
                          )}
                          <span className="truncate">
                            [{c.kind}] {c.target}
                          </span>
                        </span>
                        <span className="shrink-0 truncate text-weak">{c.detail}</span>
                      </div>
                      {c.metricComparison && (
                        <CanaryMetricChart
                          comparison={c.metricComparison}
                          passed={c.passed}
                          status={c.status}
                          canRollback={Boolean(
                            active.executedHostIds.length > 0 &&
                              active.rollbackCommand &&
                              active.state !== "rolled_back",
                          )}
                          busyRollback={busyAction === "rollback"}
                          onQuickRollback={() => requestStepConfirm(active, "rollback", "APPROVE_ROLLBACK")}
                          t={t}
                        />
                      )}
                    </div>
                  ))}
                </div>
              </div>
            )}
          </div>
        ) : (
          <div className="ui-empty-state flex h-full min-h-[260px] flex-col items-center justify-center gap-3 text-center">
            <ShieldCheck size={20} className="text-neutral-500" />
            <p className="text-xs text-weak">{t("aiops.changesNoPlans")}</p>
            <button
              type="button"
              onClick={() => setCreating(true)}
              className="inline-flex items-center gap-1.5 rounded-lg border border-white/15 bg-white/[0.08] px-3 py-1.5 text-xs font-medium text-neutral-100 hover:bg-white/[0.14]"
            >
              <Plus size={12} />
              <span>{t("aiops.changesNew")}</span>
            </button>
          </div>
        )}
      </div>
      {pendingConfirm && (
        <ConfirmDialog
          title={pendingConfirm.title}
          message={pendingConfirm.message}
          codeBlock={pendingConfirm.command}
          confirmLabel={pendingConfirm.confirmLabel}
          danger={pendingConfirm.danger}
          onCancel={() => setPendingConfirm(null)}
          onConfirm={() => {
            const next = pendingConfirm;
            setPendingConfirm(null);
            void runStep(next.plan.id, next.action, next.confirmation);
          }}
        />
      )}
    </div>
  );
}
