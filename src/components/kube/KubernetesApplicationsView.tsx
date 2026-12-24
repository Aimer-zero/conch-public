import { KubeResourceName } from "./KubernetesDataTable";
import { useCallback, useEffect, useMemo, useState } from "react";
import {
  AlertTriangle,
  Anchor,
  ArrowUpRight,
  Boxes,
  GitBranch,
  Layers3,
  RefreshCw,
  Search,
  Sparkles,
  X,
} from "lucide-react";
import { ipc } from "../../lib/ipc";
import { useI18n } from "../../lib/i18n";
import { errMsg } from "../../lib/error";
import type { KubeResourceKind, KubeScope } from "../../lib/kube";
import { askAiAboutKubeResource } from "../../lib/agent/askAi";

type AppSource = "all" | "helm" | "argo" | "flux" | "workload";

interface UnifiedAppRow {
  id: string;
  name: string;
  namespace: string;
  source: Exclude<AppSource, "all">;
  resourceKind: KubeResourceKind | "deployments";
  uid: string;
  status: string;
  healthy: boolean;
  version: string;
  detail: string;
}

interface Props {
  scope: KubeScope;
  clusterLabel: string;
  onClose: () => void;
  onOpenResource: (target: { resourceKind: string; namespace: string; uid: string; name: string }) => void;
}

interface FailedSource {
  source: string;
  message: string;
}

const SOURCE_LABELS = ["Helm", "Argo CD", "Flux Kustomizations", "Flux HelmReleases", "Deployments"] as const;

export function KubernetesApplicationsView({ scope, clusterLabel, onClose, onOpenResource }: Props) {
  const { t } = useI18n();
  const [rows, setRows] = useState<UnifiedAppRow[]>([]);
  const [failedSources, setFailedSources] = useState<FailedSource[]>([]);
  const [loading, setLoading] = useState(true);
  const [sourceFilter, setSourceFilter] = useState<AppSource>("all");
  const [search, setSearch] = useState("");
  const [unhealthyOnly, setUnhealthyOnly] = useState(false);

  const load = useCallback(async () => {
    setLoading(true);
    setFailedSources([]);
    const results = await Promise.allSettled([
      ipc.kubeResources(scope, "helmReleases"),
      ipc.kubeResources(scope, "argoApplications"),
      ipc.kubeResources(scope, "fluxKustomizations"),
      ipc.kubeResources(scope, "fluxHelmReleases"),
      ipc.kubeDeployments(scope),
    ]);

    const failures: FailedSource[] = [];
    results.forEach((r, idx) => {
      if (r.status === "rejected") {
        failures.push({
          source: SOURCE_LABELS[idx],
          message: errMsg(r.reason),
        });
      }
    });

    const merged: UnifiedAppRow[] = [];

    if (results[0].status === "fulfilled") {
      for (const item of results[0].value.items) {
        const st = item.columns[0] || "unknown";
        merged.push({
          id: `helm:${item.namespace}:${item.name}`,
          name: item.name,
          namespace: item.namespace,
          source: "helm",
          resourceKind: "helmReleases",
          uid: item.uid,
          status: st,
          healthy: !item.attention && st.toLowerCase() === "deployed",
          version: item.columns[1] || item.columns[2] || "-",
          detail: item.columns[2] ? `rev ${item.columns[2]}` : "",
        });
      }
    }

    if (results[1].status === "fulfilled") {
      for (const item of results[1].value.items) {
        const sync = item.columns[0] || "-";
        const health = item.columns[1] || "-";
        merged.push({
          id: `argo:${item.namespace}:${item.name}`,
          name: item.name,
          namespace: item.namespace,
          source: "argo",
          resourceKind: "argoApplications",
          uid: item.uid,
          status: `${sync} / ${health}`,
          healthy: !item.attention && health.toLowerCase() === "healthy",
          version: item.columns[2] || "-",
          detail: "Argo CD",
        });
      }
    }

    for (const [idx, kind, label] of [
      [2, "fluxKustomizations", "Flux Kustomization"],
      [3, "fluxHelmReleases", "Flux HelmRelease"],
    ] as const) {
      const r = results[idx];
      if (r.status === "fulfilled") {
        for (const item of r.value.items) {
          const ready = item.columns[0] || "-";
          merged.push({
            id: `${kind}:${item.namespace}:${item.name}`,
            name: item.name,
            namespace: item.namespace,
            source: "flux",
            resourceKind: kind,
            uid: item.uid,
            status: ready,
            healthy: !item.attention && ready.toLowerCase().includes("true"),
            version: item.columns[1] || "-",
            detail: label,
          });
        }
      }
    }

    if (results[4].status === "fulfilled") {
      for (const dep of results[4].value.items) {
        merged.push({
          id: `deploy:${dep.namespace}:${dep.name}`,
          name: dep.name,
          namespace: dep.namespace,
          source: "workload",
          resourceKind: "deployments",
          uid: dep.uid,
          status: `${dep.ready}/${dep.desired} (${dep.status})`,
          healthy: dep.status === "ready" || dep.status === "scaledDown",
          version: dep.version || "-",
          detail: dep.reason || dep.message || "Deployment",
        });
      }
    }

    merged.sort((a, b) => {
      if (a.healthy !== b.healthy) return a.healthy ? 1 : -1;
      return a.name.localeCompare(b.name);
    });
    setRows(merged);
    setFailedSources(failures);
    setLoading(false);
  }, [scope]);

  useEffect(() => {
    void load();
  }, [load]);

  const counts = useMemo(() => {
    const out = { all: rows.length, helm: 0, argo: 0, flux: 0, workload: 0 };
    for (const r of rows) out[r.source] += 1;
    return out;
  }, [rows]);

  const filtered = useMemo(() => {
    const q = search.trim().toLowerCase();
    return rows.filter((r) => {
      if (sourceFilter !== "all" && r.source !== sourceFilter) return false;
      if (unhealthyOnly && r.healthy) return false;
      if (!q) return true;
      return (
        r.name.toLowerCase().includes(q) ||
        r.namespace.toLowerCase().includes(q) ||
        r.version.toLowerCase().includes(q) ||
        r.status.toLowerCase().includes(q)
      );
    });
  }, [rows, sourceFilter, unhealthyOnly, search]);

  const sourceBadge = (source: UnifiedAppRow["source"]) => {
    switch (source) {
      case "helm":
        return (
          <span className="inline-flex items-center gap-1 rounded border border-edge bg-bg px-1.5 py-0.5 text-[10px] text-neutral-200">
            <Anchor size={10} /> Helm
          </span>
        );
      case "argo":
        return (
          <span className="inline-flex items-center gap-1 rounded border border-edge bg-bg px-1.5 py-0.5 text-[10px] text-neutral-200">
            <GitBranch size={10} /> Argo CD
          </span>
        );
      case "flux":
        return (
          <span className="inline-flex items-center gap-1 rounded border border-edge bg-bg px-1.5 py-0.5 text-[10px] text-neutral-200">
            <Layers3 size={10} /> Flux
          </span>
        );
      default:
        return (
          <span className="inline-flex items-center gap-1 rounded border border-edge bg-bg px-1.5 py-0.5 text-[10px] text-weak">
            <Boxes size={10} /> Workload
          </span>
        );
    }
  };

  return (
    <section
      aria-label={t("kube.apps.title")}
      className="flex min-h-0 flex-1 flex-col gap-3 overflow-y-auto p-4 text-xs"
    >
      <header className="flex flex-wrap items-center justify-between gap-2 border-b border-edge pb-3">
        <div className="flex min-w-0 flex-1 items-center gap-2">
          <Boxes size={15} className="shrink-0 text-accent" />
          <h2 className="shrink-0 text-sm font-semibold text-neutral-100">{t("kube.apps.title")}</h2>
          <span className="min-w-0 truncate text-weak" title={clusterLabel}>
            {clusterLabel}
          </span>
        </div>
        <div className="flex shrink-0 items-center gap-1.5">
          <button
            type="button"
            disabled={loading}
            onClick={() => void load()}
            className="ui-btn ui-btn-secondary"
          >
            <RefreshCw size={12} className={loading ? "animate-spin" : ""} />
            {t("common.refresh")}
          </button>
          <button type="button" onClick={onClose} aria-label={t("common.close")} className="ui-icon-btn">
            <X size={14} />
          </button>
        </div>
      </header>

      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="ui-segmented kube-filter-tabs" role="tablist" aria-label={t("kube.apps.colSource")}>
          {(
            [
              ["all", `${t("kube.apps.all")} (${counts.all})`],
              ["helm", `Helm (${counts.helm})`],
              ["argo", `Argo CD (${counts.argo})`],
              ["flux", `Flux (${counts.flux})`],
              ["workload", `Workloads (${counts.workload})`],
            ] as const
          ).map(([id, text]) => (
            <button
              key={id}
              type="button"
              role="tab"
              aria-selected={sourceFilter === id}
              onClick={() => setSourceFilter(id)}
              className="ui-segmented-item"
            >
              {text}
            </button>
          ))}
        </div>

        <div className="flex items-center gap-2">
          <label className="flex cursor-pointer items-center gap-1.5 text-[11px] text-weak">
            <input
              type="checkbox"
              checked={unhealthyOnly}
              onChange={(e) => setUnhealthyOnly(e.target.checked)}
            />
            {t("kube.apps.unhealthyOnly")}
          </label>
          <div className="relative">
            <Search
              size={12}
              className="pointer-events-none absolute left-2.5 top-1/2 -translate-y-1/2 text-weak"
            />
            <input
              type="search"
              value={search}
              onChange={(e) => setSearch(e.target.value)}
              placeholder={t("kube.apps.searchPlaceholder")}
              className="conch-input-glass w-52 rounded-md py-1.5 pl-7 pr-2.5 text-xs text-neutral-100"
            />
          </div>
        </div>
      </div>

      {!loading && failedSources.length > 0 && failedSources.length < SOURCE_LABELS.length && (
        <div
          role="status"
          data-testid="kube-apps-partial-warning"
          className="flex flex-wrap items-center justify-between gap-2 rounded-lg border border-warn/35 bg-warn/[0.06] px-3 py-2 text-[11px] text-warn"
        >
          <div className="flex min-w-0 items-center gap-2">
            <AlertTriangle size={13} className="shrink-0" />
            <span className="truncate">
              {t("kube.apps.partialFailed").replace(
                "{sources}",
                failedSources.map((f) => f.source).join(", "),
              )}
            </span>
          </div>
          <button
            type="button"
            onClick={() => void load()}
            className="shrink-0 rounded border border-warn/40 bg-bg px-2 py-0.5 text-[11px] text-neutral-100 hover:border-warn"
          >
            {t("kube.apps.retry")}
          </button>
        </div>
      )}

      <div className="min-w-0 border-y border-edge">
        {loading && rows.length === 0 ? (
          <div className="py-12 text-center text-weak">{t("kube.apps.loading")}</div>
        ) : failedSources.length === SOURCE_LABELS.length && rows.length === 0 ? (
          <div
            role="alert"
            data-testid="kube-apps-error-state"
            className="flex flex-col items-center justify-center gap-2.5 px-6 py-12 text-center"
          >
            <AlertTriangle size={18} className="text-danger" />
            <div className="text-xs font-medium text-neutral-100">{t("kube.apps.loadFailed")}</div>
            <p className="max-w-md text-[11px] text-weak">{t("kube.apps.loadFailedHint")}</p>
            <ul className="max-w-lg space-y-0.5 text-left font-mono text-[10.5px] text-danger/90">
              {failedSources.slice(0, 5).map((f) => (
                <li key={f.source} className="truncate">
                  {f.source}: {f.message}
                </li>
              ))}
            </ul>
            <button type="button" onClick={() => void load()} className="ui-btn ui-btn-secondary mt-1">
              <RefreshCw size={12} />
              {t("kube.apps.retry")}
            </button>
          </div>
        ) : filtered.length === 0 ? (
          <div className="py-12 text-center text-weak">{t("kube.apps.empty")}</div>
        ) : (
          <div className="overflow-x-auto">
            <table className="kube-apps-table w-full min-w-[362px] table-fixed border-collapse text-left text-xs whitespace-nowrap">
              <colgroup>
                <col />
                <col className="w-[110px]" />
                <col className="w-[17%]" />
                <col className="w-[16%]" />
                <col className="w-[max(112px,19%)]" />
                <col className="w-[70px]" />
              </colgroup>
              <thead className="border-b border-edge bg-sidebar text-[11px] text-weak">
                <tr>
                  <th className="px-3 py-2 font-medium">{t("kube.apps.colName")}</th>
                  <th className="px-3 py-2 font-medium">{t("kube.apps.colSource")}</th>
                  <th className="px-3 py-2 font-medium">{t("kube.apps.colNamespace")}</th>
                  <th className="px-3 py-2 font-medium">{t("kube.apps.colStatus")}</th>
                  <th className="px-3 py-2 font-medium">{t("kube.apps.colVersion")}</th>
                  <th className="px-3 py-2 text-right font-medium">{t("kube.apps.colActions")}</th>
                </tr>
              </thead>
              <tbody className="divide-y divide-edge">
                {filtered.map((row) => (
                  <tr key={row.id} className="hover:bg-bg/50">
                    <td className="px-3 py-2 font-mono font-medium text-neutral-100">
                      <button
                        type="button"
                        onClick={() =>
                          onOpenResource({
                            resourceKind: row.resourceKind,
                            namespace: row.namespace,
                            uid: row.uid,
                            name: row.name,
                          })
                        }
                        title={row.name}
                        className="flex max-w-full items-center gap-1 text-left text-accent hover:underline"
                      >
                        <span className="flex min-w-0">
                          <KubeResourceName name={row.name} />
                        </span>
                        <ArrowUpRight size={11} className="shrink-0" />
                      </button>
                    </td>
                    <td className="px-3 py-2">{sourceBadge(row.source)}</td>
                    <td className="truncate px-3 py-2 font-mono text-neutral-300" title={row.namespace}>
                      {row.namespace || "-"}
                    </td>
                    <td className="px-3 py-2">
                      <span
                        title={row.status}
                        className={`block truncate font-mono text-[11px] ${
                          row.healthy ? "text-ok" : "text-warn"
                        }`}
                      >
                        {row.status}
                      </span>
                    </td>
                    <td
                      className="max-w-[220px] truncate px-3 py-2 font-mono text-[11px] text-weak"
                      title={row.version}
                    >
                      {row.version}
                    </td>
                    <td className="px-3 py-1 text-right">
                      <button
                        type="button"
                        onClick={() =>
                          askAiAboutKubeResource({
                            scope,
                            clusterName: clusterLabel,
                            kind: row.resourceKind,
                            name: row.name,
                            namespace: row.namespace,
                            status: row.status,
                          })
                        }
                        title={t("kube.overview.aiDiagnose")}
                        aria-label={`${t("kube.overview.aiDiagnose")} ${row.name}`}
                        className="ui-icon-btn"
                      >
                        <Sparkles size={11} />
                      </button>
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}
      </div>
    </section>
  );
}
