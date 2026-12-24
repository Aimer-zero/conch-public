import { useCallback, useEffect, useMemo, useState } from "react";
import { RefreshCw } from "lucide-react";
import { ipc } from "../../lib/ipc";
import { useI18nStore } from "../../lib/i18n";
import type { KubeClusterPricingEstimate, KubeCostUsage, KubeScope } from "../../lib/kube";
import { Select } from "../Select";
import { incidentMetricSources } from "./KubernetesMetricHistory";

const rate = (input: string) => {
  const n = Number(input);
  return input.trim() && Number.isFinite(n) && n >= 0 ? n : undefined;
};
const money = (n: number) =>
  n.toLocaleString(undefined, { style: "currency", currency: "USD", maximumFractionDigits: 4 });
const fmtRate = (n: number) => Number(n.toFixed(6)).toString();

function savedRates(key: string): [string, string] | null {
  try {
    const parsed = JSON.parse(localStorage.getItem(key) ?? "null");
    if (Array.isArray(parsed) && parsed.length === 2 && parsed.every((v) => typeof v === "string")) {
      return [parsed[0], parsed[1]];
    }
  } catch {
    /* ignore */
  }
  return null;
}

function savedSkuOverrides(key: string): Record<string, string> {
  try {
    const parsed = JSON.parse(localStorage.getItem(key) ?? "null");
    if (parsed && typeof parsed === "object" && !Array.isArray(parsed)) {
      const out: Record<string, string> = {};
      for (const [k, v] of Object.entries(parsed)) {
        if (typeof v === "string" && v.trim() !== "") out[k] = v;
      }
      return out;
    }
  } catch {
    /* ignore */
  }
  return {};
}

const SPOT_DISCOUNT_OPTIONS = [
  { value: "0", label: "0% (On-Demand)" },
  { value: "30", label: "-30%" },
  { value: "50", label: "-50%" },
  { value: "65", label: "-65% (Default)" },
  { value: "75", label: "-75%" },
  { value: "85", label: "-85%" },
];

function effectiveNodeBaseRate(
  node: KubeClusterPricingEstimate["nodes"][number],
  skuOverrides: Record<string, string>,
): { baseHourly: number | null; overridden: boolean } {
  const sku = node.instanceType?.trim();
  if (sku && Object.prototype.hasOwnProperty.call(skuOverrides, sku)) {
    const custom = rate(skuOverrides[sku]);
    if (typeof custom === "number") {
      return { baseHourly: custom, overridden: true };
    }
  }
  return {
    baseHourly: typeof node.onDemandHourlyUsd === "number" ? node.onDemandHourlyUsd : null,
    overridden: false,
  };
}

function computeWeightedRates(
  pricing: KubeClusterPricingEstimate,
  spotDiscountPct: number,
  skuOverrides: Record<string, string>,
): { cpu: number; mem: number } | null {
  const factor = 1 - Math.min(95, Math.max(0, spotDiscountPct)) / 100;
  let totalHourly = 0;
  let totalCpu = 0;
  let totalGib = 0;
  for (const n of pricing.nodes) {
    const { baseHourly } = effectiveNodeBaseRate(n, skuOverrides);
    if (typeof baseHourly === "number" && n.vcpu > 0 && n.gib > 0) {
      totalHourly += n.lifecycle === "spot" ? baseHourly * factor : baseHourly;
      totalCpu += n.vcpu;
      totalGib += n.gib;
    }
  }
  if (totalCpu <= 0 || totalGib <= 0 || totalHourly <= 0) {
    if (typeof pricing.cpuHourlyUsd === "number" && typeof pricing.gibHourlyUsd === "number") {
      return { cpu: pricing.cpuHourlyUsd, mem: pricing.gibHourlyUsd };
    }
    return null;
  }
  return {
    cpu: (totalHourly * 0.65) / totalCpu,
    mem: (totalHourly * 0.35) / totalGib,
  };
}

export function KubernetesCostEstimate({
  scope,
  window,
  revision,
}: {
  scope: KubeScope;
  window: string;
  revision: number;
}) {
  const t = useI18nStore((s) => s.t);
  const { context, profile, connectionId } = scope;
  const key = `conch.kube.cost.rates.${JSON.stringify([context, profile, connectionId])}`;
  const skuKey = `conch.kube.cost.skuOverrides.${JSON.stringify([context, profile, connectionId])}`;
  const [manualOverride, setManualOverride] = useState<boolean>(() => savedRates(key) !== null);
  const [prices, setPrices] = useState<[string, string]>(() => savedRates(key) ?? ["", ""]);
  const [skuOverrides, setSkuOverrides] = useState<Record<string, string>>(() => savedSkuOverrides(skuKey));
  const [spotDiscount, setSpotDiscount] = useState<string>("65");
  const [pricing, setPricing] = useState<KubeClusterPricingEstimate | null>(null);
  const [refreshingAzure, setRefreshingAzure] = useState(false);
  const [result, setResult] = useState<{ source: string; rows: KubeCostUsage[] }>();
  const [error, setError] = useState("");

  useEffect(() => {
    setManualOverride(savedRates(key) !== null);
    setPrices(savedRates(key) ?? ["", ""]);
    setSkuOverrides(savedSkuOverrides(skuKey));
  }, [key, skuKey]);

  const loadNodePricing = useCallback(
    async (refreshAzure = false) => {
      if (typeof ipc.kubeCostNodePricing !== "function") return;
      if (refreshAzure) setRefreshingAzure(true);
      try {
        const target = { context, profile, connectionId, namespace: "" };
        const est = await ipc.kubeCostNodePricing(target, {
          refreshAzure,
          spotDiscountPct: Number(spotDiscount) || 65,
        });
        if (est && typeof est.matchedNodes === "number") {
          setPricing(est);
        }
      } catch {
        /* non-fatal: cluster may lack node list RBAC or mock omits kubeCostNodePricing */
      } finally {
        if (refreshAzure) setRefreshingAzure(false);
      }
    },
    [context, profile, connectionId, spotDiscount],
  );

  useEffect(() => {
    let active = true;
    const target = { context, profile, connectionId, namespace: "" };
    setPricing(null);
    if (typeof ipc.kubeCostNodePricing === "function") {
      void ipc
        .kubeCostNodePricing(target)
        .then((est) => {
          if (active && est && typeof est.matchedNodes === "number") {
            setPricing(est);
          }
        })
        .catch(() => {});
    }
    return () => {
      active = false;
    };
  }, [context, profile, connectionId, revision]);

  const skuRows = useMemo(() => {
    if (!pricing) return [];
    const grouped = new Map<
      string,
      {
        instanceType: string;
        nodes: number;
        spotNodes: number;
        vcpu: number;
        gib: number;
        catalogHourlyUsd: number | null;
      }
    >();
    for (const n of pricing.nodes) {
      const sku = n.instanceType?.trim();
      if (!sku) continue;
      const prev = grouped.get(sku);
      if (prev) {
        prev.nodes += 1;
        if (n.lifecycle === "spot") prev.spotNodes += 1;
        if (prev.catalogHourlyUsd === null && typeof n.onDemandHourlyUsd === "number") {
          prev.catalogHourlyUsd = n.onDemandHourlyUsd;
        }
      } else {
        grouped.set(sku, {
          instanceType: sku,
          nodes: 1,
          spotNodes: n.lifecycle === "spot" ? 1 : 0,
          vcpu: n.vcpu,
          gib: n.gib,
          catalogHourlyUsd: typeof n.onDemandHourlyUsd === "number" ? n.onDemandHourlyUsd : null,
        });
      }
    }
    return Array.from(grouped.values()).sort(
      (a, b) => b.nodes - a.nodes || a.instanceType.localeCompare(b.instanceType),
    );
  }, [pricing]);

  const activeSkuOverrideCount = useMemo(
    () =>
      skuRows.filter(
        (r) =>
          Object.prototype.hasOwnProperty.call(skuOverrides, r.instanceType) &&
          rate(skuOverrides[r.instanceType]) !== undefined,
      ).length,
    [skuRows, skuOverrides],
  );

  const catalogRates = useMemo(() => {
    if (!pricing || (pricing.matchedNodes <= 0 && activeSkuOverrideCount === 0)) return null;
    return computeWeightedRates(pricing, Number(spotDiscount) || 0, skuOverrides);
  }, [pricing, spotDiscount, skuOverrides, activeSkuOverrideCount]);

  function updateSkuOverride(instanceType: string, value: string) {
    const next = { ...skuOverrides };
    if (value.trim() === "") {
      delete next[instanceType];
    } else {
      next[instanceType] = value;
    }
    setSkuOverrides(next);
    setManualOverride(false);
    try {
      localStorage.removeItem(key);
      if (Object.keys(next).length === 0) {
        localStorage.removeItem(skuKey);
      } else {
        localStorage.setItem(skuKey, JSON.stringify(next));
      }
    } catch {
      /* ignore */
    }
  }

  function clearAllSkuOverrides() {
    setSkuOverrides({});
    setManualOverride(false);
    try {
      localStorage.removeItem(skuKey);
      localStorage.removeItem(key);
    } catch {
      /* ignore */
    }
  }

  useEffect(() => {
    if (!manualOverride && catalogRates) {
      setPrices([fmtRate(catalogRates.cpu), fmtRate(catalogRates.mem)]);
    }
  }, [manualOverride, catalogRates]);

  useEffect(() => {
    let active = true;
    setResult(undefined);
    setError("");
    const target = { context, profile, connectionId, namespace: "" };
    async function read() {
      const sources = await incidentMetricSources(target);
      let lastIssue = "";
      for (const { namespace, name, port, tenant } of sources) {
        if (!active) return;
        try {
          const rows = await ipc.kubeCostUsage(target, { namespace, name, port }, window, tenant);
          if (!active) return;
          if (rows.some((row) => row.cpuHours !== null || row.gibHours !== null)) {
            setResult({ source: `${namespace}/${name}:${port}`, rows });
            return;
          }
        } catch (reason) {
          lastIssue = String(reason);
        }
      }
      throw new Error(lastIssue || "所选时段没有连续的 CPU 或内存样本。");
    }
    void read().catch((reason) => {
      if (active) setError(reason instanceof Error ? reason.message : String(reason));
    });
    return () => {
      active = false;
    };
  }, [context, profile, connectionId, window, revision]);

  function update(index: number, value: string) {
    const next: [string, string] = [...prices];
    next[index] = value;
    setPrices(next);
    setManualOverride(true);
    try {
      localStorage.setItem(key, JSON.stringify(next));
    } catch {
      /* ignore */
    }
  }

  function resetToCatalog() {
    setManualOverride(false);
    try {
      localStorage.removeItem(key);
    } catch {
      /* ignore */
    }
    if (catalogRates) {
      setPrices([fmtRate(catalogRates.cpu), fmtRate(catalogRates.mem)]);
    }
  }

  const [cpu, memory] = prices.map(rate);
  const total = (row: KubeCostUsage) =>
    typeof cpu === "number" && typeof memory === "number" && row.cpuHours !== null && row.gibHours !== null
      ? row.cpuHours * cpu + row.gibHours * memory
      : undefined;
  const hours = (n: number | null) =>
    n === null ? "—" : n.toLocaleString(undefined, { maximumFractionDigits: 3 });

  return (
    <section aria-label={t("kubeCost.estimateTitle")} className="space-y-3 px-4 py-3">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <h4 className="font-semibold">{t("kubeCost.estimateTitle")}</h4>
        {manualOverride && catalogRates && (
          <div className="flex items-center gap-2 text-xs">
            <span className="rounded border border-edge bg-panel px-2 py-0.5 text-[10.5px] text-weak">
              {t("kubeCost.manualOverrideBadge")}
            </span>
            <button
              type="button"
              onClick={resetToCatalog}
              className="rounded border border-edge bg-panel px-2 py-0.5 text-[11px] text-neutral-200 hover:border-white/20"
            >
              {t("kubeCost.resetCatalog")}
            </button>
          </div>
        )}
      </div>

      {pricing && (pricing.matchedNodes > 0 || pricing.nodes.length > 0) && (
        <div
          data-testid="kube-cost-pricing-catalog"
          className="space-y-2 rounded-lg border border-edge bg-panel/80 p-3 text-xs"
        >
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div className="flex flex-wrap items-center gap-2">
              <span className="font-medium text-neutral-100">{t("kubeCost.catalogTitle")}</span>
              <span className="rounded border border-edge bg-bg px-1.5 py-0.5 font-mono text-[10px] uppercase text-neutral-300">
                {pricing.provider}
                {pricing.region ? ` · ${pricing.region}` : ""}
              </span>
              <span className="font-mono text-[10.5px] text-weak">
                {t("kubeCost.catalogMatched")}: {pricing.matchedNodes}/{pricing.totalNodes}
              </span>
              {pricing.spotNodes > 0 && (
                <span className="font-mono text-[10.5px] text-ok">
                  {t("kubeCost.catalogSpot")}: {pricing.spotNodes}
                </span>
              )}
            </div>
            <div className="flex flex-wrap items-center gap-2">
              <span className="font-mono text-[10.5px] text-weak">
                {t("kubeCost.catalogDate")}: {pricing.catalogDate}
              </span>
              {pricing.provider === "azure" && (
                <button
                  type="button"
                  disabled={refreshingAzure}
                  onClick={() => void loadNodePricing(true)}
                  className="inline-flex items-center gap-1 rounded border border-edge bg-bg px-2 py-1 text-[11px] text-neutral-200 hover:border-white/20 disabled:opacity-45"
                >
                  <RefreshCw size={11} className={refreshingAzure ? "animate-spin" : ""} />
                  <span>{refreshingAzure ? t("kubeCost.refreshingAzure") : t("kubeCost.refreshAzure")}</span>
                </button>
              )}
            </div>
          </div>

          <div className="flex flex-wrap items-center justify-between gap-2 text-[11px] text-weak">
            <span>
              {t("kubeCost.catalogSource")}:{" "}
              <span className="font-mono text-neutral-300">{pricing.source}</span>
            </span>
            {pricing.spotNodes > 0 && (
              <div className="flex items-center gap-2">
                <span>{t("kubeCost.spotDiscount")}</span>
                <div className="w-36">
                  <Select
                    aria-label={t("kubeCost.spotDiscount")}
                    value={spotDiscount}
                    onValueChange={(v) => {
                      setSpotDiscount(v);
                      setManualOverride(false);
                    }}
                    options={SPOT_DISCOUNT_OPTIONS}
                    className="!h-7 !py-0.5 !text-[11px]"
                  />
                </div>
              </div>
            )}
          </div>

          {skuRows.length > 0 && (
            <div data-testid="kube-cost-sku-overrides" className="space-y-1.5 border-t border-edge/70 pt-2">
              <div className="flex flex-wrap items-center justify-between gap-2">
                <span className="text-[11px] font-medium text-neutral-200">
                  {t("kubeCost.skuOverridesTitle")}
                </span>
                {activeSkuOverrideCount > 0 && (
                  <div className="flex items-center gap-2">
                    <span className="rounded border border-edge bg-bg px-1.5 py-0.5 font-mono text-[10px] text-neutral-200">
                      {t("kubeCost.skuOverrideCount")}: {activeSkuOverrideCount}
                    </span>
                    <button
                      type="button"
                      onClick={clearAllSkuOverrides}
                      className="rounded border border-edge bg-bg px-2 py-0.5 text-[10.5px] text-neutral-200 hover:border-white/20"
                    >
                      {t("kubeCost.skuResetAll")}
                    </button>
                  </div>
                )}
              </div>
              <div className="overflow-x-auto">
                <table className="w-full text-left font-mono text-[11px] tabular-nums">
                  <thead className="text-weak">
                    <tr>
                      <th className="py-1 pr-2">{t("kubeCost.colInstance")}</th>
                      <th className="py-1 pr-2">{t("kubeCost.skuNodesCount")}</th>
                      <th className="py-1 pr-2">{t("kubeCost.skuCatalogRate")}</th>
                      <th className="py-1 pr-2">{t("kubeCost.skuCustomRate")}</th>
                      <th className="py-1" />
                    </tr>
                  </thead>
                  <tbody>
                    {skuRows.map((row) => {
                      const rawOverride = skuOverrides[row.instanceType] ?? "";
                      const hasOverride = rawOverride.trim() !== "";
                      return (
                        <tr key={row.instanceType} className="border-t border-edge/60 text-neutral-300">
                          <td className="py-1 pr-2 text-neutral-100">
                            {row.instanceType}
                            {row.vcpu > 0 && row.gib > 0 && (
                              <span className="ml-1.5 text-[10px] text-weak">
                                ({row.vcpu}C/{row.gib}G)
                              </span>
                            )}
                          </td>
                          <td className="py-1 pr-2">
                            {row.nodes}
                            {row.spotNodes > 0 && (
                              <span className="ml-1 text-[10px] text-ok">({row.spotNodes} spot)</span>
                            )}
                          </td>
                          <td className="py-1 pr-2 text-weak">
                            {row.catalogHourlyUsd === null ? "—" : money(row.catalogHourlyUsd)}
                          </td>
                          <td className="py-1 pr-2">
                            <input
                              type="number"
                              min="0"
                              step="any"
                              aria-label={`${t("kubeCost.skuCustomRate")} ${row.instanceType}`}
                              placeholder={
                                row.catalogHourlyUsd === null ? "0.00" : fmtRate(row.catalogHourlyUsd)
                              }
                              value={rawOverride}
                              onChange={(e) => updateSkuOverride(row.instanceType, e.target.value)}
                              className={`w-28 rounded border bg-bg px-2 py-0.5 font-mono text-[11px] text-neutral-100 focus:outline-none ${
                                hasOverride ? "border-white/30" : "border-edge focus:border-white/20"
                              }`}
                            />
                          </td>
                          <td className="py-1 text-right">
                            {hasOverride && (
                              <button
                                type="button"
                                onClick={() => updateSkuOverride(row.instanceType, "")}
                                className="rounded border border-edge bg-bg px-1.5 py-0.5 text-[10px] text-neutral-300 hover:border-white/20 hover:text-white"
                              >
                                {t("kubeCost.skuResetOne")}
                              </button>
                            )}
                          </td>
                        </tr>
                      );
                    })}
                  </tbody>
                </table>
              </div>
            </div>
          )}

          {pricing.nodes.length > 0 && (
            <details className="pt-1">
              <summary className="cursor-pointer select-none text-[11px] text-neutral-300 hover:text-white">
                {t("kubeCost.nodeBreakdown")} ({pricing.nodes.length})
              </summary>
              <div className="mt-2 overflow-x-auto">
                <table className="w-full text-left font-mono text-[11px] tabular-nums">
                  <thead className="text-weak">
                    <tr>
                      <th className="py-1 pr-2">{t("kubeCost.colNode")}</th>
                      <th className="py-1 pr-2">{t("kubeCost.colInstance")}</th>
                      <th className="py-1 pr-2">{t("kubeCost.colLifecycle")}</th>
                      <th className="py-1 pr-2">{t("kubeCost.colHourly")}</th>
                      <th className="py-1">{t("kubeCost.colSource")}</th>
                    </tr>
                  </thead>
                  <tbody>
                    {pricing.nodes.map((n) => {
                      const factor = 1 - (Number(spotDiscount) || 0) / 100;
                      const { baseHourly, overridden } = effectiveNodeBaseRate(n, skuOverrides);
                      const eff =
                        typeof baseHourly === "number"
                          ? n.lifecycle === "spot"
                            ? baseHourly * factor
                            : baseHourly
                          : null;
                      return (
                        <tr key={n.node} className="border-t border-edge/60 text-neutral-300">
                          <td className="py-1 pr-2">{n.node}</td>
                          <td className="py-1 pr-2">{n.instanceType || "—"}</td>
                          <td className="py-1 pr-2">{n.lifecycle}</td>
                          <td className="py-1 pr-2">{eff === null ? "—" : money(eff)}</td>
                          <td className="py-1 text-weak">
                            {overridden ? t("kubeCost.skuSourceOverride") : n.source}
                          </td>
                        </tr>
                      );
                    })}
                  </tbody>
                </table>
              </div>
            </details>
          )}
        </div>
      )}

      <div className="flex flex-wrap gap-3">
        {[t("kubeCost.cpuRateLabel"), t("kubeCost.memRateLabel")].map((label, i) => (
          <label key={label} className="flex flex-col gap-1 text-weak">
            {label}
            <input
              type="number"
              min="0"
              step="any"
              className="rounded border border-edge bg-raised px-2 py-1.5"
              value={prices[i]}
              onChange={(e) => update(i, e.target.value)}
            />
          </label>
        ))}
      </div>
      {error && (
        <p role="alert" className="text-warn">
          {error}
        </p>
      )}
      {!result && !error && (
        <p role="status" className="text-weak">
          {t("kubeCost.loadingUsage")}
        </p>
      )}
      {result && (
        <>
          <p className="text-weak">
            {result.source} · {window} · {t("kubeCost.usageSourceHint")}
          </p>
          <table className="w-full text-left tabular-nums">
            <thead>
              <tr>
                {[
                  t("kubeCost.colNamespace"),
                  t("kubeCost.colCpuHours"),
                  t("kubeCost.colGibHours"),
                  t("kubeCost.colCoverage"),
                  t("kubeCost.colEstimate"),
                ].map((s) => (
                  <th key={s} className="py-1">
                    {s}
                  </th>
                ))}
              </tr>
            </thead>
            <tbody>
              {result.rows.map((row) => {
                const cost = total(row);
                return (
                  <tr key={row.namespace} className="border-t border-edge">
                    <td className="py-2">{row.namespace}</td>
                    <td>{hours(row.cpuHours)}</td>
                    <td>{hours(row.gibHours)}</td>
                    <td>
                      {hours(row.cpuSeconds / 3600)} / {hours(row.memorySeconds / 3600)}
                    </td>
                    <td>{cost === undefined ? "—" : money(cost)}</td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        </>
      )}
    </section>
  );
}
