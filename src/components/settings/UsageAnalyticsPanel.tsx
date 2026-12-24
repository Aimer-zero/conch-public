import { useCallback, useEffect, useMemo, useState } from "react";
import {
  AlertTriangle,
  BarChart3,
  Coins,
  Download,
  Layers,
  Plus,
  RefreshCw,
  SlidersHorizontal,
  Trash2,
  Zap,
} from "lucide-react";
import { ipc } from "../../lib/ipc";
import type { LlmUsageSummary } from "../../lib/types";
import { useI18n, tr } from "../../lib/i18n";
import { useToastStore } from "../../stores/toast";
import { exportTextFileWithFallback } from "../../lib/exportTextFile";
import {
  loadCustomPricingOverrides,
  removeCustomModelPricing,
  setCustomModelPricing,
  type ModelPricePer1M,
} from "../../lib/agent/budget";
import { Select } from "../Select";
import { ConfirmDialog } from "../ConfirmDialog";

const BUDGET_STORAGE_KEY = "conch.finops.monthly_budget_usd";

const secondaryBtnCls = "ui-btn ui-btn-secondary";
const primaryBtnCls = "ui-btn ui-btn-primary";

function readBudgetCap(): number {
  try {
    const raw = localStorage.getItem(BUDGET_STORAGE_KEY);
    const n = Number(raw);
    return Number.isFinite(n) && n > 0 ? n : 0;
  } catch {
    return 0;
  }
}

function writeBudgetCap(usd: number): void {
  try {
    if (usd > 0) localStorage.setItem(BUDGET_STORAGE_KEY, String(usd));
    else localStorage.removeItem(BUDGET_STORAGE_KEY);
  } catch {
    /* ignore */
  }
}

function formatCompactTokens(n: number): string {
  const safe = Math.max(0, Math.round(n || 0));
  if (safe >= 1_000_000) return `${(safe / 1_000_000).toFixed(2)}M`;
  if (safe >= 1_000) return `${(safe / 1_000).toFixed(1)}K`;
  return String(safe);
}

function formatUsd(usd: number): string {
  const safe = Math.max(0, Number.isFinite(usd) ? usd : 0);
  if (safe === 0) return "$0.00";
  if (safe < 0.01) return `$${safe.toFixed(4)}`;
  return `$${safe.toFixed(2)}`;
}

function sourceDisplayLabel(source: string, en: boolean): string {
  const s = (source || "").toLowerCase();
  if (s === "agent") return "Agent";
  if (s === "scheduler") return tr(en, "settings.scheduler");
  if (s === "inline_ai" || s === "inline") return tr(en, "settings.inlineAi");
  if (s === "ask_ai" || s === "ask") return "Ask AI";
  return source || tr(en, "settings.other");
}

const EMPTY_SUMMARY: LlmUsageSummary = {
  totalCalls: 0,
  totalInputTokens: 0,
  totalOutputTokens: 0,
  totalCachedTokens: 0,
  totalUsd: 0,
  daily: [],
  byModel: [],
  bySource: [],
};

export function UsageAnalyticsPanel() {
  const { t, en } = useI18n();
  const push = useToastStore((s) => s.push);

  const [days, setDays] = useState<number>(30);
  const [summary, setSummary] = useState<LlmUsageSummary>(EMPTY_SUMMARY);
  const [loading, setLoading] = useState(true);
  const [busy, setBusy] = useState(false);
  const [confirmClear, setConfirmClear] = useState(false);

  // Monthly budget cap
  const [budgetCap, setBudgetCap] = useState<number>(readBudgetCap);
  const [budgetDraft, setBudgetDraft] = useState<string>(() => {
    const cap = readBudgetCap();
    return cap > 0 ? String(cap) : "";
  });

  // Custom pricing overrides
  const [overrides, setOverrides] = useState<Record<string, ModelPricePer1M>>(loadCustomPricingOverrides);
  const [priceModel, setPriceModel] = useState("");
  const [priceIn, setPriceIn] = useState("");
  const [priceOut, setPriceOut] = useState("");
  const [priceCached, setPriceCached] = useState("");

  const loadSummary = useCallback(
    async (rangeDays: number) => {
      setLoading(true);
      try {
        const data = await ipc.llmUsageSummary(rangeDays);
        setSummary(data ?? EMPTY_SUMMARY);
      } catch (e) {
        push("error", `${t("settings.failedToLoadLlmUsage")}${e instanceof Error ? e.message : String(e)}`);
      } finally {
        setLoading(false);
      }
    },
    [en, push],
  );

  useEffect(() => {
    void loadSummary(days);
  }, [days, loadSummary]);

  const handleSaveBudget = (e: React.FormEvent) => {
    e.preventDefault();
    const n = Number(budgetDraft.trim());
    const next = Number.isFinite(n) && n > 0 ? Math.round(n * 100) / 100 : 0;
    setBudgetCap(next);
    setBudgetDraft(next > 0 ? String(next) : "");
    writeBudgetCap(next);
    push(
      "success",
      next > 0
        ? t("settings.monthlyBudgetCapSaved", { value: next.toFixed(2) })
        : t("settings.monthlyBudgetCapCleared"),
    );
  };

  const handleExportCsv = async () => {
    if (busy) return;
    setBusy(true);
    try {
      const exported = await ipc.llmUsageExportCsv(days);
      if (exported === null || exported === undefined) return;
      if (!exported.includes("\n") && !exported.includes(",")) {
        push("success", t("settings.savedCsvTo", { exported }));
        return;
      }
      const res = await exportTextFileWithFallback(
        `conch-llm-usage-${days}d.csv`,
        exported,
        "text/csv;charset=utf-8",
      );
      if (res.status === "saved") {
        push("success", t("settings.savedCsvTo2", { path: res.path }));
      } else if (res.status === "fallback" && (res.downloaded || res.copied)) {
        push(
          "success",
          res.copied ? t("settings.csvExportedCopiedToClipboard") : t("settings.csvDownloadStarted"),
        );
      }
    } catch (e) {
      push("error", `${t("settings.csvExportFailed")}${e instanceof Error ? e.message : String(e)}`);
    } finally {
      setBusy(false);
    }
  };

  const handleClear = async () => {
    setBusy(true);
    try {
      await ipc.llmUsageClear();
      setSummary(EMPTY_SUMMARY);
      push("success", t("settings.usageAnalyticsCleared"));
    } catch (e) {
      push("error", `${t("settings.failedToClearUsage")}${e instanceof Error ? e.message : String(e)}`);
    } finally {
      setBusy(false);
    }
  };

  const handleAddOverride = (e: React.FormEvent) => {
    e.preventDefault();
    const key = priceModel.trim();
    const inp = Number(priceIn);
    const out = Number(priceOut);
    const cached = priceCached.trim() ? Number(priceCached) : undefined;
    if (!key || !Number.isFinite(inp) || inp < 0 || !Number.isFinite(out) || out < 0) return;
    const next = setCustomModelPricing(key, {
      input: inp,
      output: out,
      ...(cached !== undefined && Number.isFinite(cached) && cached >= 0 ? { cachedInput: cached } : {}),
    });
    setOverrides(next);
    setPriceModel("");
    setPriceIn("");
    setPriceOut("");
    setPriceCached("");
    push("success", t("settings.savedCustomPriceFor", { key }));
  };

  const budgetExceeded = budgetCap > 0 && summary.totalUsd >= budgetCap;
  const budgetPct = budgetCap > 0 ? Math.min(100, Math.round((summary.totalUsd / budgetCap) * 100)) : 0;

  const cacheHitRatePct = useMemo(() => {
    const denom = Math.max(1, summary.totalInputTokens);
    return summary.totalCachedTokens > 0
      ? Math.min(100, Math.round((summary.totalCachedTokens / denom) * 100))
      : 0;
  }, [summary.totalCachedTokens, summary.totalInputTokens]);

  const maxDailyUsd = useMemo(
    () => Math.max(0.0001, ...summary.daily.map((d) => d.usd || 0)),
    [summary.daily],
  );

  const totalSourceCalls = useMemo(
    () =>
      Math.max(
        1,
        summary.bySource.reduce((acc, row) => acc + (row.calls || 0), 0),
      ),
    [summary.bySource],
  );

  return (
    <div className="space-y-4 text-xs">
      {/* Header, Controls & KPI Overview */}
      <section aria-label={t("settings.usageFinopsOverview")} className="space-y-4 ui-card p-4">
        <div className="flex flex-wrap items-center justify-between gap-3">
          <div className="flex min-w-0 items-center gap-2">
            <Coins size={14} className="shrink-0 text-weak" aria-hidden="true" />
            <h3 className="text-xs font-semibold text-neutral-100">
              {t("settings.llmTokenCostAnalyticsFinops")}
            </h3>
          </div>

          <div className="flex flex-wrap items-center gap-2">
            <Select
              aria-label={t("settings.timeRange")}
              value={String(days)}
              disabled={busy}
              onValueChange={(v) => setDays(Number(v) || 30)}
              options={[
                { value: "7", label: t("settings.last7Days") },
                { value: "30", label: t("settings.last30Days") },
                { value: "90", label: t("settings.last90Days") },
              ]}
            />
            <button
              type="button"
              disabled={loading || busy}
              onClick={() => void loadSummary(days)}
              className={secondaryBtnCls}
            >
              <RefreshCw size={12} className={loading ? "animate-spin" : ""} aria-hidden="true" />
              {t("common.refresh")}
            </button>
            <button
              type="button"
              disabled={busy}
              onClick={() => void handleExportCsv()}
              className={secondaryBtnCls}
            >
              <Download size={12} aria-hidden="true" />
              {t("settings.exportCsv")}
            </button>
            <button
              type="button"
              disabled={busy}
              onClick={() => setConfirmClear(true)}
              className="inline-flex items-center gap-1.5 rounded-md border border-danger/30 bg-danger/10 px-3 py-1.5 text-xs text-danger transition-colors hover:bg-danger/15 disabled:opacity-40"
            >
              <Trash2 size={12} aria-hidden="true" />
              {t("settings.clearStats")}
            </button>
          </div>
        </div>

        {/* Budget warning alert */}
        {budgetExceeded && (
          <div
            role="alert"
            className="flex items-center gap-2 rounded-lg border border-danger/35 bg-danger/12 px-3.5 py-2 text-xs text-danger"
          >
            <AlertTriangle size={14} className="shrink-0" aria-hidden="true" />
            <span>
              {t("settings.monthlyBudgetCapExceededEstimated", {
                value: formatUsd(summary.totalUsd),
                value2: formatUsd(budgetCap),
              })}
            </span>
          </div>
        )}

        {/* KPI Summary Strip (uniform single-line height across all 4 tiles) */}
        <div className="grid gap-3 sm:grid-cols-2 lg:grid-cols-4">
          <div className="flex flex-col justify-between rounded-lg border border-edge bg-bg/60 p-3.5 transition-colors hover:border-white/[0.15]">
            <span className="text-[11px] text-weak">{t("settings.totalCalls")}</span>
            <p className="mt-1.5 whitespace-nowrap font-mono text-base font-semibold leading-6 text-neutral-100 tabular-nums sm:text-[17px]">
              {summary.totalCalls.toLocaleString()}
            </p>
            <span className="mt-1 block text-[10.5px] text-weak">{t("settings.lastDays", { days })}</span>
          </div>

          <div className="flex flex-col justify-between rounded-lg border border-edge bg-bg/60 p-3.5 transition-colors hover:border-white/[0.15]">
            <span className="text-[11px] text-weak">{t("settings.inputOutputTokens")}</span>
            <p
              className="mt-1.5 whitespace-nowrap font-mono text-base font-semibold leading-6 text-neutral-100 tabular-nums sm:text-[17px]"
              title={`${summary.totalInputTokens.toLocaleString()} / ${summary.totalOutputTokens.toLocaleString()}`}
            >
              {formatCompactTokens(summary.totalInputTokens)} /{" "}
              {formatCompactTokens(summary.totalOutputTokens)}
            </p>
            <span className="mt-1 block font-mono text-[10.5px] text-weak">
              {t("settings.total")}{" "}
              {formatCompactTokens(summary.totalInputTokens + summary.totalOutputTokens)}
            </span>
          </div>

          <div className="flex flex-col justify-between rounded-lg border border-edge bg-bg/60 p-3.5 transition-colors hover:border-white/[0.15]">
            <span className="text-[11px] text-weak">{t("settings.promptCacheHits")}</span>
            <p className="mt-1.5 whitespace-nowrap font-mono text-base font-semibold leading-6 text-neutral-100 tabular-nums sm:text-[17px]">
              {formatCompactTokens(summary.totalCachedTokens)}
            </p>
            <span className="mt-1 block font-mono text-[10.5px] text-weak">
              {t("settings.cacheHitRate", { cacheHitRatePct })}
            </span>
          </div>

          <div
            className={`flex flex-col justify-between rounded-lg border p-3.5 transition-colors ${
              budgetExceeded
                ? "border-danger/40 bg-danger/10"
                : "border-edge bg-bg/60 hover:border-white/[0.15]"
            }`}
          >
            <span className="text-[11px] text-weak">{t("settings.estimatedSpendUsd")}</span>
            <p
              className={`mt-1.5 whitespace-nowrap font-mono text-base font-semibold leading-6 tabular-nums sm:text-[17px] ${
                budgetExceeded ? "text-danger" : "text-neutral-100"
              }`}
            >
              {formatUsd(summary.totalUsd)}
            </p>
            <span className="mt-1 block font-mono text-[10.5px] text-weak">
              {budgetCap > 0
                ? t("settings.ofCap", { budgetPct, value: budgetCap.toFixed(2) })
                : t("settings.noBudgetCapSet")}
            </span>
          </div>
        </div>

        {/* Monthly Budget Cap Bar */}
        <form
          onSubmit={handleSaveBudget}
          className="flex flex-wrap items-center justify-between gap-4 border-t border-edge pt-3.5"
        >
          <div className="min-w-0 flex-1 space-y-1.5">
            <div className="flex items-center justify-between gap-2 text-[11.5px]">
              <span className="font-medium text-neutral-200">{t("settings.monthlyBudgetCapUsd")}</span>
              {budgetCap > 0 && (
                <span className={`font-mono tabular-nums ${budgetExceeded ? "text-danger" : "text-weak"}`}>
                  {formatUsd(summary.totalUsd)} / {formatUsd(budgetCap)} ({budgetPct}%)
                </span>
              )}
            </div>
            {budgetCap > 0 && (
              <div className="h-1.5 w-full overflow-hidden rounded-full bg-raised">
                <div
                  className={`h-full rounded-full transition-all ${
                    budgetExceeded ? "bg-danger" : budgetPct >= 80 ? "bg-warn" : "bg-neutral-300"
                  }`}
                  style={{ width: `${budgetPct}%` }}
                />
              </div>
            )}
          </div>
          <div className="flex items-center gap-2">
            <input
              aria-label={t("settings.monthlyBudgetCapUsd2")}
              type="number"
              min={0}
              step="1"
              placeholder={t("settings.eG50")}
              value={budgetDraft}
              onChange={(e) => setBudgetDraft(e.currentTarget.value)}
              className="conch-input-glass w-28 rounded-md px-2.5 py-1.5 font-mono text-xs text-neutral-100 placeholder:text-weak"
            />
            <button type="submit" className={primaryBtnCls}>
              {t("settings.saveCap")}
            </button>
          </div>
        </form>
      </section>

      {/* Daily Spend SVG Bar Chart */}
      <section aria-label={t("settings.dailySpendChart")} className="space-y-3.5 ui-card p-4">
        <div className="flex items-center justify-between gap-2">
          <div className="flex items-center gap-2">
            <BarChart3 size={14} className="shrink-0 text-weak" aria-hidden="true" />
            <h4 className="text-xs font-semibold text-neutral-100">{t("settings.dailyEstimatedSpendUsd")}</h4>
          </div>
          <span className="rounded-md border border-edge bg-bg px-2 py-0.5 font-mono text-[10px] text-weak tabular-nums">
            {summary.daily.length} {t("settings.activeDays")}
          </span>
        </div>

        {loading ? (
          <p className="py-6 text-center text-[11px] text-weak">{t("settings.loadingUsageAnalytics")}</p>
        ) : summary.daily.length === 0 ? (
          <p className="rounded-md border border-dashed border-edge bg-bg/50 py-6 text-center text-[11px] text-weak">
            {t("settings.noRecordedLlmCallsIn")}
          </p>
        ) : (
          <div className="overflow-x-auto rounded-md border border-edge bg-bg p-3">
            <svg
              role="img"
              aria-label={t("settings.dailySpendBarChart")}
              viewBox={`0 0 ${Math.max(360, summary.daily.length * 36)} 148`}
              className="h-40 w-full min-w-[320px]"
            >
              <line
                x1="8"
                y1="114"
                x2={Math.max(352, summary.daily.length * 36 - 8)}
                y2="114"
                stroke="rgba(255,255,255,0.12)"
                strokeWidth="1"
              />
              <line
                x1="8"
                y1="62"
                x2={Math.max(352, summary.daily.length * 36 - 8)}
                y2="62"
                stroke="rgba(255,255,255,0.06)"
                strokeDasharray="3 3"
                strokeWidth="1"
              />
              {summary.daily.map((d, idx) => {
                const dayLabel = d.date ?? d.day ?? "";
                const slot = Math.max(360, summary.daily.length * 36) / summary.daily.length;
                const barW = Math.min(24, Math.max(10, slot - 12));
                const x = idx * slot + (slot - barW) / 2;
                const h = Math.max(4, Math.round(((d.usd || 0) / maxDailyUsd) * 92));
                const y = 114 - h;
                const shortDay = dayLabel.length >= 10 ? dayLabel.slice(5) : dayLabel;
                return (
                  <g key={dayLabel || idx}>
                    <rect
                      x={x}
                      y={y}
                      width={barW}
                      height={h}
                      rx={3}
                      fill={budgetExceeded ? "#e56b6f" : "#a1a1aa"}
                    >
                      <title>{`${dayLabel}: ${formatUsd(d.usd)} (${d.calls} calls)`}</title>
                    </rect>
                    <text
                      x={x + barW / 2}
                      y={132}
                      textAnchor="middle"
                      fontSize="9"
                      fill="#8a8a93"
                      fontFamily="monospace"
                    >
                      {shortDay}
                    </text>
                  </g>
                );
              })}
            </svg>
          </div>
        )}
      </section>

      {/* Breakdown by Model & Source */}
      <div className="grid gap-4 lg:grid-cols-3">
        <section aria-label={t("settings.spendByModel")} className="space-y-3.5 ui-card p-4 lg:col-span-2">
          <div className="flex items-center gap-2">
            <Zap size={14} className="shrink-0 text-weak" aria-hidden="true" />
            <h4 className="text-xs font-semibold text-neutral-100">{t("settings.breakdownByModel")}</h4>
          </div>
          {summary.byModel.length === 0 ? (
            <p className="rounded-md border border-dashed border-edge bg-bg/50 py-6 text-center text-[11px] text-weak">
              {t("settings.noModelUsageData")}
            </p>
          ) : (
            <div className="overflow-x-auto">
              <table className="w-full text-left text-[11.5px]">
                <thead>
                  <tr className="border-b border-edge text-weak">
                    <th className="py-2 pr-3 pl-0 font-medium">{t("settings.modelName")}</th>
                    <th className="px-3 py-2 font-medium">{t("settings.provider")}</th>
                    <th className="whitespace-nowrap px-3 py-2 text-right font-medium">
                      {t("settings.calls")}
                    </th>
                    <th className="whitespace-nowrap px-3 py-2 text-right font-medium">
                      {t("settings.inOut")}
                    </th>
                    <th className="whitespace-nowrap px-3 py-2 text-right font-medium">
                      {t("settings.cached")}
                    </th>
                    <th className="whitespace-nowrap py-2 pr-0 pl-3 text-right font-medium">
                      {t("settings.estUsd")}
                    </th>
                  </tr>
                </thead>
                <tbody className="divide-y divide-edge font-mono">
                  {summary.byModel.map((row) => (
                    <tr
                      key={`${row.providerName}:${row.model}`}
                      className="transition-colors hover:bg-raised/35"
                    >
                      <td className="py-2 pr-3 pl-0 text-neutral-100">{row.model}</td>
                      <td className="px-3 py-2 font-sans text-weak">{row.providerName}</td>
                      <td className="whitespace-nowrap px-3 py-2 text-right tabular-nums text-neutral-200">
                        {row.calls}
                      </td>
                      <td className="whitespace-nowrap px-3 py-2 text-right tabular-nums text-weak">
                        {formatCompactTokens(row.inputTokens)} / {formatCompactTokens(row.outputTokens)}
                      </td>
                      <td className="whitespace-nowrap px-3 py-2 text-right tabular-nums text-neutral-200">
                        {formatCompactTokens(row.cachedTokens)}
                      </td>
                      <td className="whitespace-nowrap py-2 pr-0 pl-3 text-right tabular-nums text-neutral-100">
                        {formatUsd(row.usd)}
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          )}
        </section>

        <section aria-label={t("settings.spendBySource")} className="space-y-3.5 ui-card p-4">
          <div className="flex items-center gap-2">
            <Layers size={14} className="shrink-0 text-weak" aria-hidden="true" />
            <h4 className="text-xs font-semibold text-neutral-100">{t("settings.breakdownBySource")}</h4>
          </div>
          {summary.bySource.length === 0 ? (
            <p className="rounded-md border border-dashed border-edge bg-bg/50 py-6 text-center text-[11px] text-weak">
              {t("settings.noSourceUsageData")}
            </p>
          ) : (
            <ul className="space-y-3 pt-1">
              {summary.bySource.map((row) => {
                const pct = Math.round(((row.calls || 0) / totalSourceCalls) * 100);
                return (
                  <li key={row.source} className="space-y-1.5">
                    <div className="flex items-center justify-between gap-2 text-[11.5px]">
                      <span className="font-medium text-neutral-200">
                        {sourceDisplayLabel(row.source, en)}
                      </span>
                      <span className="font-mono text-weak tabular-nums">
                        {row.calls} · {formatUsd(row.usd)}
                      </span>
                    </div>
                    <div className="h-1.5 overflow-hidden rounded-full bg-raised">
                      <div className="h-full rounded-full bg-neutral-300" style={{ width: `${pct}%` }} />
                    </div>
                  </li>
                );
              })}
            </ul>
          )}
        </section>
      </div>

      {/* Custom Model Price Overrides */}
      <details className="ui-card p-4">
        <summary className="flex cursor-pointer items-center gap-2 text-xs font-semibold text-neutral-100">
          <SlidersHorizontal size={14} className="shrink-0 text-weak" aria-hidden="true" />
          <span>{t("settings.customModelPricingOverridesUsd")}</span>
        </summary>
        <div className="mt-3.5 space-y-3.5 border-t border-edge pt-3.5">
          <form onSubmit={handleAddOverride} className="grid gap-2.5 sm:grid-cols-5">
            <input
              aria-label={t("settings.modelNamePattern")}
              value={priceModel}
              onChange={(e) => setPriceModel(e.currentTarget.value)}
              placeholder="e.g. claude-sonnet-4"
              className="conch-input-glass rounded-md px-2.5 py-1.5 font-mono text-xs text-neutral-100 placeholder:text-weak"
            />
            <input
              aria-label={t("settings.inputUsd1m")}
              type="number"
              step="0.01"
              min={0}
              value={priceIn}
              onChange={(e) => setPriceIn(e.currentTarget.value)}
              placeholder={t("settings.input1m")}
              className="conch-input-glass rounded-md px-2.5 py-1.5 font-mono text-xs text-neutral-100 placeholder:text-weak"
            />
            <input
              aria-label={t("settings.outputUsd1m")}
              type="number"
              step="0.01"
              min={0}
              value={priceOut}
              onChange={(e) => setPriceOut(e.currentTarget.value)}
              placeholder={t("settings.output1m")}
              className="conch-input-glass rounded-md px-2.5 py-1.5 font-mono text-xs text-neutral-100 placeholder:text-weak"
            />
            <input
              aria-label={t("settings.cachedInputUsd1m")}
              type="number"
              step="0.01"
              min={0}
              value={priceCached}
              onChange={(e) => setPriceCached(e.currentTarget.value)}
              placeholder={t("settings.cached1m")}
              className="conch-input-glass rounded-md px-2.5 py-1.5 font-mono text-xs text-neutral-100 placeholder:text-weak"
            />
            <button type="submit" className={primaryBtnCls}>
              <Plus size={12} aria-hidden="true" />
              {t("settings.savePrice")}
            </button>
          </form>

          {Object.keys(overrides).length > 0 && (
            <ul className="divide-y divide-edge border-t border-edge">
              {Object.entries(overrides).map(([pattern, p]) => (
                <li
                  key={pattern}
                  className="flex items-center justify-between gap-2 py-2.5 font-mono text-[11px]"
                >
                  <span className="text-neutral-100">{pattern}</span>
                  <div className="flex items-center gap-3 text-weak">
                    <span>
                      in ${p.input} / out ${p.output}
                      {p.cachedInput !== undefined ? ` / cache $${p.cachedInput}` : ""}
                    </span>
                    <button
                      type="button"
                      aria-label={t("settings.removePrice", { pattern })}
                      onClick={() => setOverrides(removeCustomModelPricing(pattern))}
                      className="rounded-md p-1 text-weak transition-colors hover:bg-danger/10 hover:text-danger"
                    >
                      <Trash2 size={12} aria-hidden="true" />
                    </button>
                  </div>
                </li>
              ))}
            </ul>
          )}
        </div>
      </details>

      {confirmClear && (
        <ConfirmDialog
          title={t("settings.clearAllLlmUsageStats")}
          message={t("settings.thisPermanentlyDeletesAllRecorded")}
          confirmLabel={t("settings.clearAll")}
          cancelLabel={t("common.cancel")}
          onCancel={() => setConfirmClear(false)}
          onConfirm={() => {
            setConfirmClear(false);
            void handleClear();
          }}
        />
      )}
    </div>
  );
}
