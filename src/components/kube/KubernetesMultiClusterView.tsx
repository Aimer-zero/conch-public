import { useEffect, useMemo, useRef, useState } from "react";
import { ArrowUpRight, Bot, Layers, RefreshCw, Search, TriangleAlert, X } from "lucide-react";
import { KubeResourceName } from "./KubernetesDataTable";
import { podStats } from "../../lib/kube";
import { ipc } from "../../lib/ipc";
import { useI18n } from "../../lib/i18n";
import type { KubeContext, KubePod } from "../../lib/kube";
import { resolveClusterAppearance } from "../../lib/clusterAppearance";
import { askAi, askAiAboutKubeResource } from "../../lib/agent/askAi";
import { useDialog } from "../../lib/useDialog";
import { Select } from "../Select";

type MultiKind = "pods" | "deployments" | "nodes" | "services" | "events";

interface SummaryRow {
  ctx: KubeContext;
  status: "loading" | "ok" | "error";
  totalPods?: number;
  readyPods?: number;
  attentionPods?: number;
  error?: string;
}

interface UnifiedResourceRow {
  id: string;
  ctx: KubeContext;
  clusterColor: string;
  clusterMonogram: string;
  kind: MultiKind;
  uid: string;
  name: string;
  namespace: string;
  status: string;
  detail: string;
  attention: boolean;
}

interface Props {
  contexts: KubeContext[];
  onSelectContext: (ctx: KubeContext, target?: { kind: MultiKind; namespace: string; name: string }) => void;
  onClose: () => void;
}

function isPodHealthy(pod: KubePod): boolean {
  return pod.phase === "Succeeded" || podStats(pod).running;
}

function ctxKey(ctx: KubeContext): string {
  return ctx.connectionId || `${ctx.sourceId ?? "local"}:${ctx.name}`;
}

export function KubernetesMultiClusterView({ contexts, onSelectContext, onClose }: Props) {
  const { t } = useI18n();
  const [tab, setTab] = useState<"table" | "summary">("table");
  const [resourceKind, setResourceKind] = useState<MultiKind>("pods");
  const [selectedKeys, setSelectedKeys] = useState<string[]>(() => contexts.slice(0, 6).map(ctxKey));
  const [search, setSearch] = useState("");
  const [attentionOnly, setAttentionOnly] = useState(false);
  const [summaryRows, setSummaryRows] = useState<SummaryRow[]>([]);
  const [tableRows, setTableRows] = useState<UnifiedResourceRow[]>([]);
  const [clusterErrors, setClusterErrors] = useState<Record<string, string>>({});
  const [loadingTable, setLoadingTable] = useState(false);
  const [tick, setTick] = useState(0);
  const [autoRefreshSec, setAutoRefreshSec] = useState<number>(0);
  const ref = useDialog(onClose, false);
  const requestSeqRef = useRef(0);

  useEffect(() => {
    if (!autoRefreshSec) return;
    const timer = window.setInterval(() => {
      if (!document.hidden) setTick((t) => t + 1);
    }, autoRefreshSec * 1000);
    return () => window.clearInterval(timer);
  }, [autoRefreshSec]);

  const selectedContexts = useMemo(
    () => contexts.filter((c) => selectedKeys.includes(ctxKey(c))),
    [contexts, selectedKeys],
  );

  useEffect(() => {
    let active = true;
    const seq = ++requestSeqRef.current;
    setSummaryRows(contexts.map((ctx) => ({ ctx, status: "loading" })));

    const concurrency = Math.min(3, contexts.length);
    let cursor = 0;

    async function worker() {
      while (active && seq === requestSeqRef.current) {
        const idx = cursor++;
        if (idx >= contexts.length) break;
        const ctx = contexts[idx];
        try {
          const page = await ipc.kubePods({
            context: ctx.name,
            namespace: "",
            profile: ctx.sourceId || undefined,
            connectionId: ctx.connectionId,
          });
          if (!active || seq !== requestSeqRef.current) return;
          const totalPods = page.items.length;
          const readyPods = page.items.filter(isPodHealthy).length;
          const attentionPods = totalPods - readyPods;
          setSummaryRows((prev) =>
            prev.map((r) =>
              ctxKey(r.ctx) === ctxKey(ctx) ? { ...r, status: "ok", totalPods, readyPods, attentionPods } : r,
            ),
          );
        } catch (e) {
          if (!active || seq !== requestSeqRef.current) return;
          setSummaryRows((prev) =>
            prev.map((r) =>
              ctxKey(r.ctx) === ctxKey(ctx) ? { ...r, status: "error", error: String(e) } : r,
            ),
          );
        }
      }
    }

    if (concurrency > 0) {
      void Promise.all(Array.from({ length: concurrency }, () => worker()));
    }
    return () => {
      active = false;
    };
  }, [contexts, tick]);

  // Unified Multi-Cluster Live Resource Table loader (`table-of-several-clusters`)
  useEffect(() => {
    if (tab !== "table") return;
    let active = true;
    setLoadingTable(true);
    setClusterErrors({});

    async function loadUnified() {
      const collected: UnifiedResourceRow[] = [];
      const errors: Record<string, string> = {};

      await Promise.all(
        selectedContexts.map(async (ctx) => {
          const scope = {
            context: ctx.name,
            namespace: "",
            profile: ctx.sourceId || undefined,
            connectionId: ctx.connectionId,
          };
          const appearance = resolveClusterAppearance(scope, ctx.name);
          try {
            if (resourceKind === "pods") {
              const page = await ipc.kubePods(scope);
              for (const pod of page.items) {
                const { ready, total, restarts, attention, reason } = podStats(pod);
                collected.push({
                  id: `${ctxKey(ctx)}:pod:${pod.uid || pod.name}`,
                  ctx,
                  clusterColor: appearance.color,
                  clusterMonogram: appearance.monogram,
                  kind: "pods",
                  uid: pod.uid,
                  name: pod.name,
                  namespace: pod.namespace,
                  status: `${pod.phase} (${ready}/${total})`,
                  detail:
                    reason ||
                    (restarts > 0 ? t("kube.multi.restarts", { count: restarts }) : pod.node || "-"),
                  attention,
                });
              }
            } else if (resourceKind === "deployments") {
              const page = await ipc.kubeDeployments(scope);
              for (const dep of page.items) {
                const attention = dep.status !== "ready" && dep.status !== "scaledDown";
                collected.push({
                  id: `${ctxKey(ctx)}:deploy:${dep.uid || dep.name}`,
                  ctx,
                  clusterColor: appearance.color,
                  clusterMonogram: appearance.monogram,
                  kind: "deployments",
                  uid: dep.uid,
                  name: dep.name,
                  namespace: dep.namespace,
                  status: `${dep.ready}/${dep.desired} · ${dep.status}`,
                  detail: dep.reason || dep.message || dep.version || "-",
                  attention,
                });
              }
            } else {
              const page = await ipc.kubeResources(scope, resourceKind);
              for (const row of page.items) {
                collected.push({
                  id: `${ctxKey(ctx)}:${resourceKind}:${row.uid || row.name}`,
                  ctx,
                  clusterColor: appearance.color,
                  clusterMonogram: appearance.monogram,
                  kind: resourceKind,
                  uid: row.uid,
                  name: row.name,
                  namespace: row.namespace,
                  status: row.columns[0] || "-",
                  detail: [row.columns[1], row.columns[2]].filter(Boolean).join(" · "),
                  attention: Boolean(row.attention),
                });
              }
            }
          } catch (e) {
            errors[ctx.name] = String(e);
          }
        }),
      );

      if (!active) return;
      collected.sort((a, b) => {
        if (a.attention !== b.attention) return a.attention ? -1 : 1;
        return a.ctx.name.localeCompare(b.ctx.name) || a.name.localeCompare(b.name);
      });
      setTableRows(collected);
      setClusterErrors(errors);
      setLoadingTable(false);
    }

    void loadUnified();
    return () => {
      active = false;
    };
  }, [tab, resourceKind, selectedContexts, tick]);

  const filteredTableRows = useMemo(() => {
    const q = search.trim().toLowerCase();
    return tableRows.filter((row) => {
      if (attentionOnly && !row.attention) return false;
      if (!q) return true;
      return (
        row.name.toLowerCase().includes(q) ||
        row.namespace.toLowerCase().includes(q) ||
        row.ctx.name.toLowerCase().includes(q) ||
        row.status.toLowerCase().includes(q) ||
        row.detail.toLowerCase().includes(q)
      );
    });
  }, [tableRows, attentionOnly, search]);

  const totals = summaryRows.reduce(
    (acc, r) => {
      if (r.status === "ok") {
        acc.ok += 1;
        acc.totalPods += r.totalPods ?? 0;
        acc.readyPods += r.readyPods ?? 0;
        acc.attentionPods += r.attentionPods ?? 0;
      } else if (r.status === "error") {
        acc.err += 1;
      }
      return acc;
    },
    { ok: 0, err: 0, totalPods: 0, readyPods: 0, attentionPods: 0 },
  );

  const toggleCluster = (key: string) => {
    setSelectedKeys((prev) => (prev.includes(key) ? prev.filter((k) => k !== key) : [...prev, key]));
  };

  return (
    <div
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/70 p-4"
      role="dialog"
      aria-modal="true"
      aria-label={t("kube.multi.title")}
    >
      <div
        ref={ref}
        className="flex max-h-[88vh] w-full max-w-5xl flex-col overflow-hidden rounded-lg border border-edge bg-panel shadow-2xl"
      >
        <div className="flex flex-wrap items-center justify-between gap-2 border-b border-edge px-4 py-3">
          <div className="flex min-w-0 flex-wrap items-center gap-2">
            <Layers size={15} className="text-accent" aria-hidden="true" />
            <h3 className="text-sm font-semibold text-neutral-100">{t("kube.multi.title")}</h3>
            <div className="ui-segmented ml-2" role="tablist">
              <button
                type="button"
                role="tab"
                aria-selected={tab === "table"}
                onClick={() => setTab("table")}
                className="ui-segmented-item"
              >
                {t("kube.multi.tabLiveTable")} ({tableRows.length})
              </button>
              <button
                type="button"
                role="tab"
                aria-selected={tab === "summary"}
                onClick={() => setTab("summary")}
                className="ui-segmented-item"
              >
                {t("kube.multi.tabSummary")} ({contexts.length})
              </button>
            </div>
          </div>
          <div className="flex items-center gap-1.5">
            <Select
              aria-label={t("kube.multi.auto")}
              className="w-24"
              value={String(autoRefreshSec)}
              options={[
                { value: "0", label: t("kube.multi.manual") },
                { value: "10", label: "10s" },
                { value: "30", label: "30s" },
              ]}
              onValueChange={(v) => setAutoRefreshSec(Number(v) || 0)}
            />
            <button type="button" className="toolbar-button" onClick={() => setTick((v) => v + 1)}>
              <RefreshCw size={12} className={loadingTable ? "animate-spin" : ""} />
              {t("common.refresh")}
            </button>
            <button type="button" className="toolbar-button" aria-label={t("common.close")} onClick={onClose}>
              <X size={14} />
            </button>
          </div>
        </div>

        {tab === "table" ? (
          <div className="flex min-h-0 flex-1 flex-col gap-3 overflow-hidden p-4 text-xs">
            <div className="flex flex-wrap items-center gap-2">
              <Select
                aria-label={t("kube.multi.resourceKind")}
                value={resourceKind}
                options={[
                  { value: "pods", label: "Pods" },
                  { value: "deployments", label: "Deployments" },
                  { value: "nodes", label: "Nodes" },
                  { value: "services", label: "Services" },
                  { value: "events", label: "Events" },
                ]}
                onValueChange={(v) => setResourceKind(v as MultiKind)}
              />
              <div className="relative min-w-0 max-w-full">
                <Search
                  size={12}
                  className="pointer-events-none absolute left-2.5 top-1/2 -translate-y-1/2 text-weak"
                />
                <input
                  type="search"
                  value={search}
                  onChange={(e) => setSearch(e.target.value)}
                  aria-label={t("kube.multi.searchPlaceholder")}
                  placeholder={t("kube.multi.searchPlaceholder")}
                  className="conch-input-glass w-60 max-w-full rounded-md py-1.5 pl-7 pr-2.5 text-xs text-neutral-100"
                />
              </div>
              <label className="flex cursor-pointer items-center gap-1.5 text-[11px] text-weak">
                <input
                  type="checkbox"
                  checked={attentionOnly}
                  onChange={(e) => setAttentionOnly(e.target.checked)}
                />
                {t("kube.multi.attentionOnly")}
              </label>
            </div>

            <div className="flex max-h-24 shrink-0 flex-wrap items-center gap-1.5 overflow-y-auto">
              {contexts.map((ctx) => {
                const key = ctxKey(ctx);
                const active = selectedKeys.includes(key);
                const app = resolveClusterAppearance(
                  { context: ctx.name, profile: ctx.sourceId, connectionId: ctx.connectionId },
                  ctx.name,
                );
                return (
                  <button
                    key={key}
                    type="button"
                    aria-pressed={active}
                    title={ctx.name}
                    onClick={() => toggleCluster(key)}
                    className={`inline-flex items-center gap-1.5 rounded border px-2.5 py-1 text-[11px] transition-colors ${
                      active
                        ? "border-accent/60 bg-raised text-neutral-100"
                        : "border-edge bg-bg text-weak hover:text-neutral-300"
                    }`}
                  >
                    <span
                      className="size-2 rounded-full"
                      style={{ backgroundColor: app.color || "#9ea4b0" }}
                    />
                    <span className="max-w-[140px] truncate">{ctx.name}</span>
                  </button>
                );
              })}
            </div>

            {Object.keys(clusterErrors).length > 0 && (
              <div className="flex flex-wrap items-center gap-2 rounded-lg border border-warn/30 bg-warn/10 px-3 py-1.5 text-[11px] text-warn">
                <TriangleAlert size={13} />
                {Object.entries(clusterErrors)
                  .slice(0, 3)
                  .map(([name, err]) => (
                    <span key={name} className="truncate">
                      {name}: {err}
                    </span>
                  ))}
              </div>
            )}

            <div className="min-h-0 flex-1 overflow-auto border-y border-edge bg-bg">
              {loadingTable && tableRows.length === 0 ? (
                <div className="py-12 text-center text-weak">{t("kube.multi.loading")}</div>
              ) : filteredTableRows.length === 0 ? (
                <div className="py-12 text-center text-weak">{t("kube.multi.emptyRows")}</div>
              ) : (
                <table className="w-full min-w-[790px] table-fixed border-separate border-spacing-0 text-left text-xs whitespace-nowrap">
                  <colgroup>
                    <col className="w-[17%]" />
                    <col />
                    <col className="w-[16%]" />
                    <col className="w-[144px]" />
                    <col className="w-[15%]" />
                    <col className="w-[80px]" />
                  </colgroup>
                  <thead className="sticky top-0 z-10 border-b border-edge bg-panel text-[11px] text-weak">
                    <tr>
                      <th className="px-3 py-2 font-medium">{t("kube.multi.colCluster")}</th>
                      <th className="px-3 py-2 font-medium">{t("kube.multi.colName")}</th>
                      <th className="px-3 py-2 font-medium">{t("kube.multi.colNamespace")}</th>
                      <th className="px-3 py-2 font-medium">{t("kube.multi.colStatus")}</th>
                      <th className="px-3 py-2 font-medium">{t("kube.multi.colDetail")}</th>
                      <th className="px-3 py-2 text-right font-medium">{t("kube.multi.colActions")}</th>
                    </tr>
                  </thead>
                  <tbody className="[&_td]:border-b [&_td]:border-edge">
                    {filteredTableRows.slice(0, 500).map((row) => (
                      <tr key={row.id} className="hover:bg-panel/60">
                        <td className="px-3 py-2">
                          <span className="flex min-w-0 items-center gap-1.5 text-[11px] text-neutral-300">
                            <span
                              className="size-2 shrink-0 rounded-full"
                              style={{ backgroundColor: row.clusterColor || "#9ea4b0" }}
                            />
                            <span className="truncate" title={row.ctx.name}>
                              {row.ctx.name}
                            </span>
                          </span>
                        </td>
                        <td className="px-3 py-2 font-mono font-medium text-neutral-100">
                          <button
                            type="button"
                            onClick={() => {
                              onSelectContext(row.ctx, {
                                kind: row.kind,
                                namespace: row.namespace,
                                name: row.name,
                              });
                              onClose();
                            }}
                            title={row.name}
                            aria-label={row.name}
                            className="flex max-w-full items-center text-left text-accent hover:underline"
                          >
                            <KubeResourceName name={row.name} />
                            <ArrowUpRight className="ml-1 shrink-0" size={11} />
                          </button>
                        </td>
                        <td className="truncate px-3 py-2 font-mono text-neutral-300" title={row.namespace}>
                          {row.namespace || "—"}
                        </td>
                        <td className="px-3 py-2">
                          <span
                            title={row.status}
                            className={`block truncate font-mono text-[11px] ${
                              row.attention ? "text-warn" : "text-neutral-300"
                            }`}
                          >
                            {row.status}
                          </span>
                        </td>
                        <td
                          className="max-w-[220px] truncate px-3 py-2 font-mono text-[11px] text-weak"
                          title={row.detail}
                        >
                          {row.detail}
                        </td>
                        <td className="px-3 py-2 text-right">
                          <button
                            type="button"
                            onClick={() =>
                              askAiAboutKubeResource({
                                scope: {
                                  context: row.ctx.name,
                                  namespace: row.namespace,
                                  profile: row.ctx.sourceId,
                                  connectionId: row.ctx.connectionId,
                                },
                                clusterName: row.ctx.name,
                                kind: row.kind,
                                name: row.name,
                                namespace: row.namespace,
                                status: row.status,
                              })
                            }
                            className="inline-flex items-center gap-1 rounded border border-edge bg-panel px-2 py-0.5 text-[11px] text-neutral-200 hover:border-accent hover:text-accent"
                          >
                            <Bot size={11} />
                            AI
                          </button>
                        </td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              )}
            </div>
          </div>
        ) : (
          <div className="min-h-0 flex-1 overflow-y-auto p-4">
            <div className="mb-3 grid grid-cols-2 divide-x divide-edge border-y border-edge bg-sidebar text-xs sm:grid-cols-4">
              <div className="px-3 py-2">
                <div className="text-[10px] text-weak">{t("kube.multi.healthyClusters")}</div>
                <div className="mt-1 font-mono text-lg font-semibold text-ok">{totals.ok}</div>
              </div>
              <div className="px-3 py-2">
                <div className="text-[10px] text-weak">{t("kube.multi.totalPods")}</div>
                <div className="mt-1 font-mono text-lg font-semibold text-neutral-100">
                  {totals.totalPods}
                </div>
              </div>
              <div className="px-3 py-2">
                <div className="text-[10px] text-weak">{t("kube.multi.readyPods")}</div>
                <div className="mt-1 font-mono text-lg font-semibold text-ok">{totals.readyPods}</div>
              </div>
              <div className="px-3 py-2">
                <div className="text-[10px] text-weak">{t("kube.multi.attentionPods")}</div>
                <div className="mt-1 font-mono text-lg font-semibold text-warn">{totals.attentionPods}</div>
              </div>
            </div>

            <div className="divide-y divide-edge border-y border-edge bg-bg">
              {summaryRows.map((row) => {
                const app = resolveClusterAppearance(
                  { context: row.ctx.name, profile: row.ctx.sourceId, connectionId: row.ctx.connectionId },
                  row.ctx.name,
                );
                return (
                  <div
                    key={ctxKey(row.ctx)}
                    className="flex flex-wrap items-center justify-between gap-2 px-3 py-2.5 text-xs"
                  >
                    <button
                      type="button"
                      onClick={() => {
                        onSelectContext(row.ctx);
                        onClose();
                      }}
                      className="flex min-w-0 max-w-full items-center gap-2 font-mono font-medium text-neutral-100 hover:text-accent"
                    >
                      <span
                        className="flex size-6 items-center justify-center rounded-md text-[10px] font-semibold text-bg"
                        style={{ backgroundColor: app.color || "#9ea4b0" }}
                      >
                        {app.monogram}
                      </span>
                      <span className="truncate" title={row.ctx.name}>
                        {row.ctx.name}
                      </span>
                      {app.groupName && (
                        <span className="rounded border border-edge bg-panel px-1.5 py-0.5 text-[10px] text-weak">
                          {app.groupName}
                        </span>
                      )}
                    </button>
                    <div className="flex min-w-0 flex-wrap items-center gap-3">
                      {row.status === "loading" && (
                        <span className="text-weak">{t("kube.multi.loading")}</span>
                      )}
                      {row.status === "ok" && (
                        <>
                          <span className="font-mono text-ok">
                            {row.readyPods}/{row.totalPods} {t("kube.multi.readyPods")}
                          </span>
                          {(row.attentionPods ?? 0) > 0 && (
                            <span className="font-mono text-warn">
                              {t("kube.multi.attentionPods")} {row.attentionPods}
                            </span>
                          )}
                          {(row.attentionPods ?? 0) > 0 && (
                            <button
                              type="button"
                              onClick={() => {
                                askAi({
                                  prompt: `集群 ${row.ctx.name} 当前有 ${row.attentionPods} 个异常 Pod，请排查并定位根因。`,
                                  kubeScope: {
                                    context: row.ctx.name,
                                    namespace: "",
                                    profile: row.ctx.sourceId,
                                    connectionId: row.ctx.connectionId,
                                  },
                                });
                                onClose();
                              }}
                              className="inline-flex items-center gap-1 rounded border border-edge bg-panel px-2 py-0.5 text-[11px] text-accent hover:bg-raised"
                            >
                              <Bot size={11} /> Ask AI
                            </button>
                          )}
                        </>
                      )}
                      {row.status === "error" && (
                        <span className="max-w-xs truncate text-danger" title={row.error}>
                          {row.error}
                        </span>
                      )}
                    </div>
                  </div>
                );
              })}
            </div>
          </div>
        )}
      </div>
    </div>
  );
}
