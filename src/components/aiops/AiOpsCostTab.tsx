import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { Loader2, RefreshCw, Sparkles } from "lucide-react";
import { Select } from "../Select";
import {
  opsEngineIpc,
  type BusinessCostReport,
  type ServiceBusinessCostSummary,
  type SystemInventoryReport,
} from "../../lib/opsEngineIpc";
import { useI18nStore } from "../../lib/i18n";
import { useToastStore } from "../../stores/toast";
import { errMsg } from "../../lib/error";

interface Props {
  inventory: SystemInventoryReport | null;
  activeServiceName?: string;
}

function getSampleCostPayload(t: (key: string) => string) {
  const orderName = t("aiops.costSampleOrderService");
  const loginName = t("aiops.costSampleLoginService");
  return {
    services: [
      {
        serviceName: orderName,
        env: "prod",
        windowHours: 24,
        volumeUnit: "orders",
        prevVolume: 100000,
        currVolume: 150000,
        workloads: [
          {
            assetId: "eks-prod/orders",
            label: "orders-api (EKS)",
            kind: "kube_workload",
            clusterOrGroup: "eks-prod",
            prevReplicas: 4,
            currReplicas: 6,
            prevInstanceType: "m6i.xlarge",
            currInstanceType: "m6i.xlarge",
            prevUnitHourlyUsd: 0.2,
            currUnitHourlyUsd: 0.2,
            prevIdleRatio: 0.1,
            currIdleRatio: 0.1,
          },
        ],
      },
      {
        serviceName: loginName,
        env: "prod",
        windowHours: 24,
        volumeUnit: "orders",
        prevVolume: 50000,
        currVolume: 50000,
        workloads: [
          {
            assetId: "eks-prod/login",
            label: "login-api (EKS)",
            kind: "kube_workload",
            clusterOrGroup: "eks-prod",
            prevReplicas: 2,
            currReplicas: 4,
            prevInstanceType: "m6i.xlarge",
            currInstanceType: "m6i.2xlarge",
            prevUnitHourlyUsd: 0.2,
            currUnitHourlyUsd: 0.35,
            prevIdleRatio: 0.1,
            currIdleRatio: 0.45,
          },
          {
            assetId: "host:148",
            label: t("aiops.costSampleDedicatedVm"),
            kind: "dedicated_vm",
            clusterOrGroup: t("aiops.costSampleProdGroup"),
            prevReplicas: 1,
            currReplicas: 1,
            prevInstanceType: "ecs.c7.2xlarge",
            currInstanceType: "ecs.c7.2xlarge",
            prevUnitHourlyUsd: 0.25,
            currUnitHourlyUsd: 0.25,
            prevIdleRatio: 0.2,
            currIdleRatio: 0.2,
          },
        ],
      },
    ],
    sharedResources: [
      {
        assetId: "db-mysql-prod",
        label: "prod-mysql-primary",
        kind: "database",
        prevPeriodUsd: 30,
        currPeriodUsd: 30,
        allocationMode: "volume_share",
        consumerServices: [orderName, loginName],
      },
    ],
  };
}

const usd = (n: number) => `$${n.toFixed(2)}`;
const signedUsd = (n: number) => `${n >= 0 ? "+" : "-"}$${Math.abs(n).toFixed(2)}`;

function sourceBadgeMeta(
  source: string | undefined,
  t: (k: string) => string,
): { label: string; cls: string } {
  switch (source) {
    case "actual":
      return {
        label: t("aiops.costSourceActual"),
        cls: "border-ok/35 bg-ok/10 text-ok",
      };
    case "estimated":
      return {
        label: t("aiops.costSourceEstimated"),
        cls: "border-warn/40 bg-warn/10 text-warn",
      };
    case "mixed":
      return {
        label: t("aiops.costSourceMixed"),
        cls: "border-warn/30 bg-bg text-neutral-200",
      };
    default:
      return {
        label: t("aiops.costSourceConfigured"),
        cls: "border-edge bg-bg text-neutral-300",
      };
  }
}

export function AiOpsCostTab({ inventory, activeServiceName }: Props) {
  const t = useI18nStore((s) => s.t);
  const [windowHours, setWindowHours] = useState("24");
  const [obsId, setObsId] = useState("");
  const [loading, setLoading] = useState(false);
  const [report, setReport] = useState<BusinessCostReport | null>(null);
  const [selectedName, setSelectedName] = useState("");
  const manualSelectionRef = useRef(false);
  const lastActiveServiceRef = useRef<string | undefined>(activeServiceName);
  const loadSeqRef = useRef(0);

  const promSources = useMemo(
    () => (inventory?.infra ?? []).filter((i) => i.category === "observability"),
    [inventory],
  );

  const pickPreferredService = useCallback(
    (services: ServiceBusinessCostSummary[], currentSelection: string, respectManual: boolean) => {
      if (respectManual && currentSelection && services.some((s) => s.serviceName === currentSelection)) {
        return currentSelection;
      }
      if (activeServiceName) {
        const lower = activeServiceName.trim().toLowerCase();
        const matched = services.find((s) => s.serviceName.toLowerCase() === lower);
        // Never silently fall back to another service when the active service has no cost data.
        return matched ? matched.serviceName : "";
      }
      if (currentSelection && services.some((s) => s.serviceName === currentSelection)) {
        return currentSelection;
      }
      return services[0]?.serviceName ?? "";
    },
    [activeServiceName],
  );

  const loadCost = useCallback(
    async (useSample = false) => {
      const seq = ++loadSeqRef.current;
      setLoading(true);
      try {
        const samplePayload = useSample ? getSampleCostPayload(t) : null;
        const res = await opsEngineIpc.businessCost(
          samplePayload
            ? {
                windowHours: Number(windowHours) || 24,
                services: samplePayload.services,
                sharedResources: samplePayload.sharedResources,
              }
            : {
                windowHours: Number(windowHours) || 24,
                obsConnectionId: obsId || undefined,
              },
        );
        if (seq !== loadSeqRef.current) return;
        setReport(res);
        setSelectedName((prev) =>
          pickPreferredService(res?.services ?? [], prev, manualSelectionRef.current),
        );
      } catch (e) {
        if (seq !== loadSeqRef.current) return;
        useToastStore.getState().push("error", errMsg(e));
      } finally {
        if (seq === loadSeqRef.current) setLoading(false);
      }
    },
    [t, windowHours, obsId, pickPreferredService],
  );

  useEffect(() => {
    void loadCost(false);
  }, [loadCost]);

  // Sync only when activeServiceName prop itself changes (never override a user's manual row click).
  useEffect(() => {
    if (activeServiceName !== lastActiveServiceRef.current) {
      lastActiveServiceRef.current = activeServiceName;
      manualSelectionRef.current = false;
      if (report) {
        setSelectedName((prev) => pickPreferredService(report.services, prev, false));
      }
    }
  }, [activeServiceName, report, pickPreferredService]);

  const active: ServiceBusinessCostSummary | null = useMemo(() => {
    if (!report) return null;
    if (!selectedName) return null;
    return report.services.find((s) => s.serviceName === selectedName) ?? null;
  }, [report, selectedName]);

  const regressedCount = (report?.services ?? []).filter((s) => s.verdict === "efficiency_regression").length;

  return (
    <div data-testid="aiops-cost-tab" className="flex min-h-0 flex-1 flex-col gap-3 overflow-hidden p-4">
      <div className="flex flex-wrap items-center justify-between gap-2 rounded-xl border border-edge bg-panel px-3 py-2">
        <div className="flex flex-wrap items-center gap-2">
          <span className="text-xs font-medium text-neutral-100">{t("aiops.costTitle")}</span>
          <div className="w-28">
            <Select
              aria-label="cost-window"
              value={windowHours}
              onValueChange={setWindowHours}
              className="w-full h-8 min-h-0 py-1 text-xs"
              options={[
                { value: "24", label: t("aiops.costWindow24h") },
                { value: "168", label: t("aiops.costWindow7d") },
                { value: "720", label: t("aiops.costWindow30d") },
              ]}
            />
          </div>
          {promSources.length > 0 && (
            <div className="w-52">
              <Select
                aria-label={t("aiops.changesMetricPromSource")}
                value={obsId}
                onValueChange={setObsId}
                className="w-full h-8 min-h-0 py-1 text-xs"
                options={[
                  {
                    value: "",
                    label: `${t("aiops.changesMetricPromSource")}: ${t("aiops.traceNoneOption")}`,
                  },
                  ...promSources.map((p) => ({ value: p.id, label: p.name })),
                ]}
              />
            </div>
          )}
        </div>
        <div className="flex items-center gap-2">
          <button
            type="button"
            disabled={loading}
            onClick={() => void loadCost(false)}
            className="inline-flex items-center gap-1.5 rounded-lg border border-edge bg-bg px-2.5 py-1.5 text-xs text-neutral-200 hover:border-white/20 disabled:opacity-45"
          >
            {loading ? <Loader2 size={12} className="animate-spin" /> : <RefreshCw size={12} />}
            <span>{t("aiops.costRun")}</span>
          </button>
          <button
            type="button"
            disabled={loading}
            onClick={() => void loadCost(true)}
            className="inline-flex items-center gap-1 rounded-lg border border-white/15 bg-white/[0.08] px-2.5 py-1.5 text-xs text-white hover:bg-white/[0.14] disabled:opacity-45"
          >
            <Sparkles size={12} />
            <span>{t("aiops.costLoadSample")}</span>
          </button>
        </div>
      </div>

      {!report || report.services.length === 0 ? (
        <div className="flex flex-1 flex-col items-center justify-center gap-3 rounded-xl border border-edge bg-panel p-8 text-xs text-weak">
          <span>{t("aiops.costEmpty")}</span>
        </div>
      ) : (
        <div className="flex min-h-0 flex-1 flex-col gap-3 overflow-y-auto pr-0.5">
          {/* KPI Strip */}
          <div className="grid grid-cols-2 gap-3 lg:grid-cols-4">
            <div className="rounded-xl border border-edge bg-panel px-3.5 py-2.5">
              <div className="text-[11px] text-weak">{t("aiops.costPrevTotal")}</div>
              <div className="mt-1 font-mono text-base font-semibold tabular-nums text-neutral-200">
                {usd(report.totalPrevUsd)}
              </div>
            </div>
            <div className="rounded-xl border border-edge bg-panel px-3.5 py-2.5">
              <div className="text-[11px] text-weak">{t("aiops.costCurrTotal")}</div>
              <div className="mt-1 font-mono text-base font-semibold tabular-nums text-neutral-100">
                {usd(report.totalCurrUsd)}
              </div>
            </div>
            <div className="rounded-xl border border-edge bg-panel px-3.5 py-2.5">
              <div className="text-[11px] text-weak">{t("aiops.costDeltaTotal")}</div>
              <div
                className={`mt-1 font-mono text-base font-semibold tabular-nums ${
                  report.totalDeltaUsd > 0 ? "text-warn" : "text-ok"
                }`}
              >
                {signedUsd(report.totalDeltaUsd)}
                {typeof report.totalDeltaPct === "number" && (
                  <span className="ml-1.5 text-xs">
                    ({report.totalDeltaPct >= 0 ? "+" : ""}
                    {report.totalDeltaPct.toFixed(1)}%)
                  </span>
                )}
              </div>
            </div>
            <div className="rounded-xl border border-edge bg-panel px-3.5 py-2.5">
              <div className="text-[11px] text-weak">{t("aiops.costRegressed")}</div>
              <div
                className={`mt-1 font-mono text-base font-semibold tabular-nums ${
                  regressedCount > 0 ? "text-danger" : "text-ok"
                }`}
              >
                {regressedCount} / {report.services.length}
              </div>
            </div>
          </div>

          {/* Data Source Provenance & Estimation Transparency Bar */}
          {report.provenance && (
            <div
              data-testid="business-cost-provenance"
              className={`rounded-xl border px-3.5 py-2.5 text-xs ${
                report.provenance.hasEstimatedDefaults
                  ? "border-warn/35 bg-warn/[0.04]"
                  : "border-edge bg-panel"
              }`}
            >
              <div className="flex flex-wrap items-center justify-between gap-2">
                <span className="font-medium text-neutral-100">{t("aiops.costSourceTitle")}</span>
                <div className="flex flex-wrap items-center gap-2 font-mono text-[11px] tabular-nums">
                  <span className="rounded border border-ok/35 bg-ok/10 px-1.5 py-0.5 text-ok">
                    {t("aiops.costSourceActual")}: {report.provenance.actualPct.toFixed(1)}% (
                    {usd(report.provenance.actualUsd)})
                  </span>
                  <span className="rounded border border-edge bg-bg px-1.5 py-0.5 text-neutral-200">
                    {t("aiops.costSourceConfigured")}: {report.provenance.configuredPct.toFixed(1)}% (
                    {usd(report.provenance.configuredUsd)})
                  </span>
                  <span
                    className={`rounded border px-1.5 py-0.5 ${
                      report.provenance.hasEstimatedDefaults
                        ? "border-warn/40 bg-warn/10 text-warn"
                        : "border-edge bg-bg text-weak"
                    }`}
                  >
                    {t("aiops.costSourceEstimated")}: {report.provenance.estimatedPct.toFixed(1)}% (
                    {usd(report.provenance.estimatedUsd)})
                  </span>
                </div>
              </div>
              <p
                className={`mt-1.5 text-[11px] ${
                  report.provenance.hasEstimatedDefaults ? "text-warn" : "text-weak"
                }`}
              >
                {report.provenance.disclaimer}
              </p>
              {report.provenance.defaultAssumptions.length > 0 && (
                <div className="mt-1.5 flex flex-wrap items-center gap-1.5 text-[10.5px]">
                  <span className="text-weak">{t("aiops.costDefaultAssumptionsLabel")}:</span>
                  {report.provenance.defaultAssumptions.map((item, idx) => (
                    <span
                      key={idx}
                      className="rounded border border-warn/30 bg-bg px-1.5 py-0.5 font-mono text-neutral-200"
                    >
                      {item}
                    </span>
                  ))}
                </div>
              )}
            </div>
          )}

          {/* Business Service Table */}
          <div className="rounded-xl border border-edge bg-panel p-3">
            <div className="overflow-x-auto">
              <table className="w-full text-left text-xs tabular-nums">
                <thead className="border-b border-edge text-[11px] text-weak">
                  <tr>
                    <th className="py-1.5 pr-3">{t("aiops.costColService")}</th>
                    <th className="py-1.5 pr-3">{t("aiops.costColSource")}</th>
                    <th className="py-1.5 pr-3">{t("aiops.costColDedicated")}</th>
                    <th className="py-1.5 pr-3">{t("aiops.costColShared")}</th>
                    <th className="py-1.5 pr-3">{t("aiops.costColTotal")}</th>
                    <th className="py-1.5 pr-3">{t("aiops.costColUnit")}</th>
                    <th className="py-1.5 pr-3">{t("aiops.costColUnitDelta")}</th>
                    <th className="py-1.5">{t("aiops.costColVerdict")}</th>
                  </tr>
                </thead>
                <tbody>
                  {report.services.map((s) => {
                    const isSelected = active?.serviceName === s.serviceName;
                    const srcBadge = sourceBadgeMeta(s.dataSource, t);
                    const verdictTone =
                      s.verdict === "efficiency_regression"
                        ? "text-danger"
                        : s.verdict === "healthy_growth" || s.verdict === "optimized"
                          ? "text-ok"
                          : "text-neutral-300";
                    return (
                      <tr
                        key={s.serviceName}
                        onClick={() => {
                          manualSelectionRef.current = true;
                          setSelectedName(s.serviceName);
                        }}
                        className={`cursor-pointer border-t border-edge/60 transition-colors ${
                          isSelected ? "bg-white/[0.07]" : "hover:bg-white/[0.03]"
                        }`}
                      >
                        <td className="py-2 pr-3 font-medium text-neutral-100">
                          {s.serviceName}
                          {s.env && (
                            <span className="ml-1.5 font-mono text-[10px] uppercase text-weak">{s.env}</span>
                          )}
                        </td>
                        <td className="py-2 pr-3">
                          <span
                            className={`inline-block rounded border px-1.5 py-0.5 text-[10px] ${srcBadge.cls}`}
                          >
                            {srcBadge.label}
                          </span>
                        </td>
                        <td className="py-2 pr-3 font-mono text-neutral-200">{usd(s.currDedicatedUsd)}</td>
                        <td className="py-2 pr-3 font-mono text-neutral-300">{usd(s.currSharedUsd)}</td>
                        <td className="py-2 pr-3 font-mono text-neutral-100">
                          {usd(s.currTotalUsd)}
                          <span className="ml-1 text-[10.5px] text-weak">({signedUsd(s.totalDeltaUsd)})</span>
                        </td>
                        <td className="py-2 pr-3 font-mono text-neutral-100">
                          {typeof s.currCostPer10kUsd === "number" ? usd(s.currCostPer10kUsd) : "—"}
                        </td>
                        <td className={`py-2 pr-3 font-mono ${verdictTone}`}>
                          {typeof s.unitCostDeltaPct === "number"
                            ? `${s.unitCostDeltaPct >= 0 ? "+" : ""}${s.unitCostDeltaPct.toFixed(1)}%`
                            : "—"}
                        </td>
                        <td className={`py-2 text-[11px] ${verdictTone}`}>{s.verdictLabel}</td>
                      </tr>
                    );
                  })}
                </tbody>
              </table>
            </div>
          </div>

          {!active && activeServiceName && (
            <div
              data-testid="cost-service-missing-banner"
              className="rounded-xl border border-warn/35 bg-warn/[0.05] px-4 py-3 text-xs"
            >
              <div className="font-medium text-warn">
                {t("aiops.costServiceMissingTitle", { service: activeServiceName })}
              </div>
              <p className="mt-1 text-[11px] text-neutral-300">{t("aiops.costServiceMissingHint")}</p>
            </div>
          )}

          {active && (
            <div className="grid grid-cols-1 gap-3 lg:grid-cols-2">
              {/* 4-Factor Spend Delta Decomposition */}
              <div data-testid="business-cost-drivers" className="rounded-xl border border-edge bg-panel p-3">
                <div className="mb-2.5 flex items-center justify-between text-xs font-medium text-neutral-100">
                  <span>
                    {active.serviceName} · {t("aiops.costDriversTitle")}
                  </span>
                  <span className="font-mono text-[11px] text-weak">
                    {signedUsd(active.attribution.dedicatedDeltaUsd)}
                  </span>
                </div>
                <div className="space-y-2">
                  {[
                    {
                      key: "volume",
                      label: t("aiops.costDriverVolume"),
                      value: active.attribution.volumeGrowthUsd,
                      goodWhenUp: true,
                    },
                    {
                      key: "replica",
                      label: t("aiops.costDriverReplica"),
                      value: active.attribution.replicaGrowthUsd,
                      goodWhenUp: false,
                    },
                    {
                      key: "sku",
                      label: t("aiops.costDriverSku"),
                      value: active.attribution.instanceTypeChangeUsd,
                      goodWhenUp: false,
                    },
                    {
                      key: "idle",
                      label: t("aiops.costDriverIdle"),
                      value: active.attribution.idleCapacityDeltaUsd,
                      goodWhenUp: false,
                    },
                  ].map((item) => {
                    const maxAbs = Math.max(
                      Math.abs(active.attribution.volumeGrowthUsd),
                      Math.abs(active.attribution.replicaGrowthUsd),
                      Math.abs(active.attribution.instanceTypeChangeUsd),
                      Math.abs(active.attribution.idleCapacityDeltaUsd),
                      0.01,
                    );
                    const pct = Math.min(100, (Math.abs(item.value) / maxAbs) * 100);
                    const tone = item.value <= 0 ? "bg-ok" : item.goodWhenUp ? "bg-neutral-300" : "bg-danger";
                    return (
                      <div key={item.key} className="space-y-1">
                        <div className="flex items-center justify-between text-[11px]">
                          <span className="text-neutral-200">{item.label}</span>
                          <span className="font-mono tabular-nums text-neutral-100">
                            {signedUsd(item.value)}
                          </span>
                        </div>
                        <div className="h-1.5 rounded bg-bg">
                          <div className={`h-1.5 rounded ${tone}`} style={{ width: `${pct}%` }} />
                        </div>
                      </div>
                    );
                  })}
                </div>
              </div>

              {/* Shared Resources Allocation Basis */}
              <div data-testid="business-cost-shared" className="rounded-xl border border-edge bg-panel p-3">
                <div className="mb-2 text-xs font-medium text-neutral-100">{t("aiops.costSharedTitle")}</div>
                {active.sharedAllocations.length === 0 ? (
                  <div className="text-xs text-weak">—</div>
                ) : (
                  <div className="db-grid-scroll overflow-x-auto">
                    <table className="w-full text-left font-mono text-[11px] tabular-nums">
                      <thead className="text-weak">
                        <tr>
                          <th className="py-1 pr-2">{t("aiops.costColSharedAsset")}</th>
                          <th className="py-1 pr-2">{t("aiops.costColPool")}</th>
                          <th className="py-1 pr-2">{t("aiops.costColShare")}</th>
                          <th className="py-1">{t("aiops.costColBasis")}</th>
                        </tr>
                      </thead>
                      <tbody>
                        {active.sharedAllocations.map((sh) => {
                          const shBadge = sourceBadgeMeta(sh.dataSource, t);
                          return (
                            <tr key={sh.assetId} className="border-t border-edge/60 text-neutral-200">
                              <td className="py-1.5 pr-2">
                                {sh.label}
                                <span className="ml-1 text-[10px] text-weak">({sh.kind})</span>
                                <span
                                  className={`ml-1.5 inline-block rounded border px-1 py-0.5 font-sans text-[9.5px] ${shBadge.cls}`}
                                >
                                  {shBadge.label}
                                </span>
                              </td>
                              <td className="py-1.5 pr-2">{usd(sh.totalPoolUsd)}</td>
                              <td className="py-1.5 pr-2">
                                {usd(sh.currAllocatedUsd)} ({sh.sharePct.toFixed(1)}%)
                              </td>
                              <td className="py-1.5 font-sans text-[11px] text-weak">{sh.allocationBasis}</td>
                            </tr>
                          );
                        })}
                      </tbody>
                    </table>
                  </div>
                )}
              </div>

              {/* Multi-cluster Workloads & Dedicated VMs */}
              <div className="rounded-xl border border-edge bg-panel p-3 lg:col-span-2">
                <div className="mb-2 text-xs font-medium text-neutral-100">
                  {t("aiops.costWorkloadsTitle")}
                </div>
                <div className="db-grid-scroll overflow-x-auto">
                  <table className="w-full text-left font-mono text-[11px] tabular-nums">
                    <thead className="text-weak">
                      <tr>
                        <th className="py-1 pr-2">{t("aiops.costColAsset")}</th>
                        <th className="py-1 pr-2">{t("aiops.costColSource")}</th>
                        <th className="py-1 pr-2">{t("aiops.costColScope")}</th>
                        <th className="py-1 pr-2">{t("aiops.costColReplicas")}</th>
                        <th className="py-1 pr-2">{t("aiops.costColSku")}</th>
                        <th className="py-1 pr-2">{t("aiops.costColIdle")}</th>
                        <th className="py-1 text-right">{t("aiops.costColSpend")}</th>
                      </tr>
                    </thead>
                    <tbody>
                      {active.workloads.map((w) => {
                        const wBadge = sourceBadgeMeta(w.dataSource ?? w.pricingSource, t);
                        return (
                          <tr key={w.assetId} className="border-t border-edge/60 text-neutral-200">
                            <td className="py-1.5 pr-2">
                              {w.label} <span className="text-[10px] text-weak">({w.kind})</span>
                            </td>
                            <td className="py-1.5 pr-2 font-sans">
                              <span
                                className={`inline-block rounded border px-1.5 py-0.5 text-[9.5px] ${wBadge.cls}`}
                              >
                                {wBadge.label}
                              </span>
                            </td>
                            <td className="py-1.5 pr-2 text-weak">{w.clusterOrGroup}</td>
                            <td className="py-1.5 pr-2">
                              {w.prevReplicas} → {w.currReplicas}
                            </td>
                            <td className="py-1.5 pr-2">
                              {w.prevInstanceType === w.currInstanceType
                                ? w.currInstanceType
                                : `${w.prevInstanceType} → ${w.currInstanceType}`}
                            </td>
                            <td className="py-1.5 pr-2">
                              {w.prevIdlePct.toFixed(0)}% → {w.currIdlePct.toFixed(0)}%
                            </td>
                            <td className="py-1.5 text-right">
                              {usd(w.currCostUsd)}{" "}
                              <span className={w.deltaUsd > 0 ? "text-warn" : "text-ok"}>
                                ({signedUsd(w.deltaUsd)})
                              </span>
                            </td>
                          </tr>
                        );
                      })}
                    </tbody>
                  </table>
                </div>
              </div>
            </div>
          )}
        </div>
      )}
    </div>
  );
}
