import { useCallback, useEffect, useState } from "react";
import { ArrowUpRight, Database, Globe, Layers, Link2, RefreshCw, Server, Workflow } from "lucide-react";
import { useI18n } from "../../lib/i18n";
import { openInfraTarget } from "../../lib/infraContextLink";
import type { KubePodRef, KubeScope } from "../../lib/kube";
import {
  clusterOperationsIpc,
  type DiscoveredEndpoint,
  type PodEndpointsReport,
} from "../../lib/clusterOperationsIpc";

interface KubePodEndpointsCardProps {
  scope: KubeScope;
  kind: "pod" | "deployment";
  target: KubePodRef;
}

function categoryIcon(category: string) {
  switch (category) {
    case "database":
      return Database;
    case "mq":
      return Workflow;
    case "obs":
      return Layers;
    case "registry":
      return Server;
    default:
      return Globe;
  }
}

export function KubePodEndpointsCard({ scope, kind, target }: KubePodEndpointsCardProps) {
  const { t } = useI18n();
  const [report, setReport] = useState<PodEndpointsReport | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState("");

  const load = useCallback(async () => {
    setLoading(true);
    setError("");
    try {
      const data = await clusterOperationsIpc.podDiscoverEndpoints(scope, kind, target);
      if (!data || !Array.isArray(data.endpoints)) {
        setReport(null);
        return;
      }
      setReport(data);
    } catch (err) {
      setError(String(err));
    } finally {
      setLoading(false);
    }
  }, [scope, kind, target]);

  useEffect(() => {
    void load();
  }, [load]);

  const handleJump = (ep: DiscoveredEndpoint) => {
    const useKubeTunnel = Boolean(ep.inClusterService);
    openInfraTarget({
      destination: ep.destination === "database" ? "database" : "infra",
      ...(ep.infraTab ? { tab: ep.infraTab } : {}),
      url: ep.sanitizedTarget,
      channel: useKubeTunnel ? "kube" : "direct",
      ...(useKubeTunnel
        ? {
            kubeContext: scope.context,
            kubeNamespace: ep.inClusterNamespace || scope.namespace || "default",
            kubeService: ep.inClusterService || undefined,
            kubePort: ep.port,
          }
        : {}),
    });
  };

  const jumpLabel = (ep: DiscoveredEndpoint) => {
    if (ep.destination === "database") return t("podDeps.openDb");
    if (ep.infraTab === "mq") return t("podDeps.openMq");
    if (ep.infraTab === "obs") return t("podDeps.openObs");
    if (ep.infraTab === "registry") return t("podDeps.openRegistry");
    return t("podDeps.openHttp");
  };

  return (
    <section
      aria-label={t("podDeps.title")}
      className="mt-4 rounded-md border border-edge bg-panel p-3 text-xs"
    >
      <div className="flex items-center justify-between gap-2">
        <div className="flex items-center gap-1.5">
          <Link2 size={14} className="shrink-0 text-neutral-300" aria-hidden="true" />
          <h4 className="font-semibold text-neutral-100">{t("podDeps.title")}</h4>
        </div>
        <button
          type="button"
          disabled={loading}
          onClick={() => void load()}
          className="toolbar-button border border-edge text-weak hover:text-neutral-200"
        >
          <RefreshCw size={11} className={loading ? "animate-spin" : ""} aria-hidden="true" />
          {t("podDeps.rescan")}
        </button>
      </div>

      {error && (
        <p role="alert" className="mt-2 break-words text-[11px] text-danger">
          {error}
        </p>
      )}

      {!loading && report && report.endpoints.length === 0 && (
        <p className="mt-2.5 text-[11px] text-weak">{t("podDeps.empty")}</p>
      )}

      {report && report.endpoints.length > 0 && (
        <div className="mt-2.5 divide-y divide-edge rounded border border-edge bg-sidebar/70">
          {report.endpoints.map((ep) => {
            const Icon = categoryIcon(ep.category);
            return (
              <div key={ep.id} className="flex flex-wrap items-center justify-between gap-2 px-2.5 py-2">
                <div className="min-w-0 flex-1">
                  <div className="flex flex-wrap items-center gap-1.5">
                    <Icon size={12} className="shrink-0 text-neutral-300" aria-hidden="true" />
                    <span className="rounded border border-edge bg-panel px-1.5 py-0.5 font-mono text-[10px] uppercase text-neutral-200">
                      {ep.protocol}
                    </span>
                    <span
                      className="truncate font-mono text-[11px] font-medium text-neutral-100"
                      title={ep.sanitizedTarget}
                    >
                      {ep.sanitizedTarget}
                    </span>
                    {ep.inClusterService && (
                      <span className="rounded border border-ok/30 bg-ok/10 px-1.5 py-0.5 font-mono text-[10px] text-ok">
                        {t("podDeps.kubeTunnel")}
                      </span>
                    )}
                  </div>
                  <div className="mt-0.5 font-mono text-[10px] text-weak">{ep.sourceKey}</div>
                </div>
                <button
                  type="button"
                  onClick={() => handleJump(ep)}
                  className="toolbar-button shrink-0 border border-edge bg-panel text-neutral-100 hover:bg-raised"
                >
                  {jumpLabel(ep)}
                  <ArrowUpRight size={11} aria-hidden="true" />
                </button>
              </div>
            );
          })}
        </div>
      )}
    </section>
  );
}
