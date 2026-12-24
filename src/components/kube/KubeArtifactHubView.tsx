import { useCallback, useEffect, useState } from "react";
import {
  BadgeCheck,
  CheckCircle2,
  Download,
  FlaskConical,
  Globe,
  Package,
  Plus,
  RefreshCw,
  Search,
  Star,
  X,
} from "lucide-react";
import { useI18n } from "../../lib/i18n";
import { ipc } from "../../lib/ipc";
import type { KubeScope } from "../../lib/kube";
import {
  clusterOperationsIpc,
  type ArtifactHubChartItem,
  type ClusterAddonStatus,
} from "../../lib/clusterOperationsIpc";
import { useToastStore } from "../../stores/toast";

interface KubeArtifactHubViewProps {
  scope: KubeScope;
  clusterLabel: string;
  onClose: () => void;
}

export function KubeArtifactHubView({ scope, clusterLabel, onClose }: KubeArtifactHubViewProps) {
  const { t } = useI18n();
  const pushToast = useToastStore((s) => s.push);

  const [tab, setTab] = useState<"addons" | "search">("addons");
  const [addons, setAddons] = useState<ClusterAddonStatus[]>([]);
  const [loadingAddons, setLoadingAddons] = useState(true);
  const [busyAddonId, setBusyAddonId] = useState<string | null>(null);
  const [dryRunPreview, setDryRunPreview] = useState<{ title: string; output: string } | null>(null);

  const [query, setQuery] = useState("prometheus");
  const [searching, setSearching] = useState(false);
  const [charts, setCharts] = useState<ArtifactHubChartItem[]>([]);
  const [addingRepo, setAddingRepo] = useState<string | null>(null);
  const [error, setError] = useState("");

  const loadAddons = useCallback(async () => {
    setLoadingAddons(true);
    setError("");
    try {
      const list = await clusterOperationsIpc.clusterAddonsStatus(scope);
      setAddons(Array.isArray(list) ? list : []);
    } catch (err) {
      setError(String(err));
    } finally {
      setLoadingAddons(false);
    }
  }, [scope]);

  useEffect(() => {
    void loadAddons();
  }, [loadAddons]);

  const runSearch = async (q = query) => {
    setSearching(true);
    setError("");
    try {
      const list = await clusterOperationsIpc.artifactHubSearch(q, 24);
      setCharts(Array.isArray(list) ? list : []);
    } catch (err) {
      setError(String(err));
    } finally {
      setSearching(false);
    }
  };

  const handleAddonAction = async (addon: ClusterAddonStatus, dryRun: boolean) => {
    setBusyAddonId(`${addon.id}:${dryRun ? "dry" : "install"}`);
    setError("");
    try {
      const output = await clusterOperationsIpc.clusterAddonInstall(scope, addon.id, dryRun);
      if (dryRun) {
        setDryRunPreview({ title: `${addon.name} (${addon.chartRef})`, output });
      } else {
        pushToast("success", `${addon.name} installed`);
        setDryRunPreview(null);
        await loadAddons();
      }
    } catch (err) {
      setError(String(err));
    } finally {
      setBusyAddonId(null);
    }
  };

  const handleAddRepo = async (item: ArtifactHubChartItem) => {
    if (!item.repoName || !item.repoUrl) return;
    setAddingRepo(item.packageId);
    setError("");
    try {
      await ipc.helmRepoAdd(item.repoName, item.repoUrl);
      pushToast("success", `${item.repoName} (${item.repoUrl})`);
    } catch (err) {
      setError(String(err));
    } finally {
      setAddingRepo(null);
    }
  };

  return (
    <section
      aria-label={t("artifactHub.title")}
      className="flex min-h-0 flex-1 flex-col gap-3 p-4 text-xs text-neutral-200"
    >
      <header className="flex items-center justify-between gap-2 border-b border-edge pb-3">
        <div className="flex min-w-0 items-center gap-2">
          <Package size={16} className="shrink-0 text-neutral-200" aria-hidden="true" />
          <h2 className="shrink-0 text-sm font-semibold text-neutral-100">{t("artifactHub.title")}</h2>
          <span className="truncate text-weak" title={clusterLabel}>
            {clusterLabel}
          </span>
        </div>
        <div className="flex shrink-0 items-center gap-1.5">
          <button
            type="button"
            disabled={loadingAddons}
            onClick={() => void loadAddons()}
            className="ui-btn ui-btn-secondary"
          >
            <RefreshCw size={12} className={loadingAddons ? "animate-spin" : ""} aria-hidden="true" />
            {t("common.refresh")}
          </button>
          <button type="button" aria-label={t("common.close")} onClick={onClose} className="ui-icon-btn">
            <X size={14} aria-hidden="true" />
          </button>
        </div>
      </header>

      {/* Tabs */}
      <div role="tablist" aria-label={t("artifactHub.title")} className="ui-segmented w-fit">
        <button
          type="button"
          role="tab"
          aria-selected={tab === "addons"}
          onClick={() => setTab("addons")}
          className="ui-segmented-item"
        >
          {t("artifactHub.tabAddons")}
        </button>
        <button
          type="button"
          role="tab"
          aria-selected={tab === "search"}
          onClick={() => {
            setTab("search");
            if (charts.length === 0 && !searching) void runSearch();
          }}
          className="ui-segmented-item inline-flex items-center gap-1"
        >
          <Globe size={11} aria-hidden="true" />
          {t("artifactHub.tabSearch")}
        </button>
      </div>

      {error && (
        <div role="alert" className="rounded-lg border border-danger/35 bg-danger/10 px-3 py-2 text-danger">
          {error}
        </div>
      )}

      <div className="min-h-0 flex-1 space-y-3 overflow-auto">
        {tab === "addons" ? (
          <>
            <div className="kube-form-grid grid gap-3">
              {addons.map((addon) => (
                <div
                  key={addon.id}
                  className="flex flex-col justify-between gap-2.5 rounded-lg border border-edge bg-panel p-3.5"
                >
                  <div>
                    <div className="flex items-center justify-between gap-2">
                      <span className="font-semibold text-neutral-100">{addon.name}</span>
                      <span
                        className={`inline-flex items-center gap-1 rounded border px-1.5 py-0.5 font-mono text-[10px] ${
                          addon.installed ? "border-ok/40 bg-ok/10 text-ok" : "border-edge bg-bg text-weak"
                        }`}
                      >
                        {addon.installed && <CheckCircle2 size={10} aria-hidden="true" />}
                        {addon.installed ? t("artifactHub.installed") : t("artifactHub.notInstalled")}
                      </span>
                    </div>
                    <p className="mt-1 text-[11px] leading-relaxed text-weak">{addon.description}</p>
                    <div className="mt-1.5 font-mono text-[10px] text-neutral-400">
                      {addon.chartRef} · ns:{addon.namespace}
                    </div>
                  </div>
                  <div className="flex items-center justify-between gap-2 border-t border-edge/60 pt-2">
                    <span className="truncate font-mono text-[10px] text-weak" title={addon.detectedReason}>
                      {addon.detectedReason}
                    </span>
                    <div className="flex shrink-0 items-center gap-1.5">
                      <button
                        type="button"
                        disabled={busyAddonId !== null}
                        onClick={() => void handleAddonAction(addon, true)}
                        className="toolbar-button border border-edge text-neutral-200 hover:bg-raised disabled:opacity-45"
                      >
                        <FlaskConical size={11} aria-hidden="true" />
                        {t("artifactHub.dryRunBtn")}
                      </button>
                      <button
                        type="button"
                        disabled={busyAddonId !== null}
                        onClick={() => void handleAddonAction(addon, false)}
                        className="toolbar-button border border-neutral-300/20 bg-neutral-100 font-semibold text-neutral-950 hover:bg-white disabled:opacity-40"
                      >
                        <Download size={11} aria-hidden="true" />
                        {t("artifactHub.installBtn")}
                      </button>
                    </div>
                  </div>
                </div>
              ))}
            </div>

            {dryRunPreview && (
              <div className="rounded-lg border border-edge bg-panel p-3">
                <div className="mb-2 flex items-center justify-between">
                  <span className="font-semibold text-neutral-100">
                    {t("artifactHub.dryRunResult")} · {dryRunPreview.title}
                  </span>
                  <button
                    type="button"
                    onClick={() => setDryRunPreview(null)}
                    className="ui-icon-btn ui-icon-btn-sm"
                    aria-label={t("common.close")}
                  >
                    <X size={12} aria-hidden="true" />
                  </button>
                </div>
                <pre className="max-h-64 overflow-auto rounded border border-edge bg-bg p-3 font-mono text-[11px] leading-5 text-neutral-300">
                  {dryRunPreview.output}
                </pre>
              </div>
            )}
          </>
        ) : (
          <div className="space-y-3">
            <form
              className="flex flex-wrap gap-2"
              onSubmit={(e) => {
                e.preventDefault();
                void runSearch();
              }}
            >
              <div className="relative min-w-[220px] flex-1">
                <Search
                  size={13}
                  className="pointer-events-none absolute left-2.5 top-1/2 -translate-y-1/2 text-weak"
                  aria-hidden="true"
                />
                <input
                  type="search"
                  value={query}
                  onChange={(e) => setQuery(e.target.value)}
                  placeholder={t("artifactHub.searchPlaceholder")}
                  aria-label={t("artifactHub.searchPlaceholder")}
                  className="w-full rounded-md border border-edge bg-panel py-1.5 pl-8 pr-3 text-xs text-neutral-100 outline-none focus:border-neutral-500"
                />
              </div>
              <button
                type="submit"
                disabled={searching}
                className="inline-flex items-center gap-1.5 rounded-md border border-neutral-300/20 bg-neutral-100 px-3 py-1.5 text-xs font-semibold text-neutral-950 hover:bg-white disabled:opacity-45"
              >
                <Search size={12} aria-hidden="true" />
                {t("artifactHub.searchBtn")}
              </button>
            </form>

            <div className="kube-form-grid grid gap-3">
              {charts.map((item) => (
                <div
                  key={item.packageId || `${item.repoName}/${item.name}`}
                  className="flex flex-col justify-between gap-2 rounded-lg border border-edge bg-panel p-3"
                >
                  <div>
                    <div className="flex items-start justify-between gap-2">
                      <div className="min-w-0">
                        <div className="flex flex-wrap items-center gap-1.5">
                          <span className="truncate font-mono font-semibold text-neutral-100">
                            {item.repoName}/{item.name}
                          </span>
                          {item.official && (
                            <span className="rounded border border-ok/40 bg-ok/10 px-1.5 py-0.5 text-[10px] text-ok">
                              {t("artifactHub.official")}
                            </span>
                          )}
                          {item.verifiedPublisher && (
                            <span className="inline-flex items-center gap-0.5 rounded border border-edge bg-bg px-1.5 py-0.5 text-[10px] text-neutral-200">
                              <BadgeCheck size={10} className="text-ok" aria-hidden="true" />
                              {t("artifactHub.verified")}
                            </span>
                          )}
                          {item.cncf && (
                            <span className="rounded border border-edge bg-bg px-1.5 py-0.5 font-mono text-[10px] text-neutral-300">
                              {t("artifactHub.cncf")}
                            </span>
                          )}
                        </div>
                        <div className="mt-0.5 font-mono text-[10px] text-weak">
                          v{item.version}
                          {item.appVersion ? ` · app ${item.appVersion}` : ""}
                        </div>
                      </div>
                      <span className="inline-flex shrink-0 items-center gap-1 font-mono text-[10.5px] text-weak">
                        <Star size={11} aria-hidden="true" />
                        {item.stars}
                      </span>
                    </div>
                    <p className="mt-1.5 line-clamp-2 text-[11px] leading-4 text-weak">{item.description}</p>
                  </div>
                  <div className="flex items-center justify-between gap-2 border-t border-edge/60 pt-2">
                    <span className="truncate font-mono text-[10px] text-weak" title={item.repoUrl}>
                      {item.repoUrl}
                    </span>
                    <button
                      type="button"
                      disabled={addingRepo === item.packageId || !item.repoUrl}
                      onClick={() => void handleAddRepo(item)}
                      className="toolbar-button shrink-0 border border-edge bg-bg text-neutral-100 hover:bg-raised disabled:opacity-45"
                    >
                      <Plus size={11} aria-hidden="true" />
                      {t("artifactHub.addRepoBtn")}
                    </button>
                  </div>
                </div>
              ))}
            </div>
          </div>
        )}
      </div>
    </section>
  );
}
