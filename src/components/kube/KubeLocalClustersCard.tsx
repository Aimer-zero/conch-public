import { useCallback, useEffect, useState } from "react";
import { ArrowRight, Box, Play, Plus, RefreshCw, Square, Trash2 } from "lucide-react";
import { useI18n } from "../../lib/i18n";
import { clusterToolsIpc, type LocalDevCluster, type LocalDevOverview } from "../../lib/clusterToolsIpc";
import { Select } from "../Select";

interface KubeLocalClustersCardProps {
  onOpenContext?: (kubeContext: string) => void;
  onClustersChanged?: () => void;
}

export function KubeLocalClustersCard({ onOpenContext, onClustersChanged }: KubeLocalClustersCardProps) {
  const { t } = useI18n();
  const [overview, setOverview] = useState<LocalDevOverview | null>(null);
  const [loading, setLoading] = useState(false);
  const [busyKey, setBusyKey] = useState<string | null>(null);
  const [error, setError] = useState("");
  const [showCreate, setShowCreate] = useState(false);
  const [createProvider, setCreateProvider] = useState("kind");
  const [createName, setCreateName] = useState("dev-local");
  const [createVersion, setCreateVersion] = useState("");

  const load = useCallback(async () => {
    setLoading(true);
    setError("");
    try {
      const data = await clusterToolsIpc.localDevList();
      if (!data || !Array.isArray(data.providers) || !Array.isArray(data.clusters)) {
        setOverview(null);
        return;
      }
      setOverview(data);
      const firstAvail = data.providers.find((p) => p.available);
      if (firstAvail) {
        setCreateProvider((prev) =>
          data.providers.some((p) => p.id === prev && p.available) ? prev : firstAvail.id,
        );
      }
    } catch (err) {
      setError(String(err));
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  const availableProviders = (overview?.providers ?? []).filter((p) => p.available);

  const runAction = async (cluster: LocalDevCluster, action: "start" | "stop" | "delete") => {
    const key = `${cluster.provider}:${cluster.name}:${action}`;
    setBusyKey(key);
    setError("");
    try {
      await clusterToolsIpc.localDevAction(cluster.provider, cluster.name, action);
      await load();
      onClustersChanged?.();
    } catch (err) {
      setError(String(err));
    } finally {
      setBusyKey(null);
    }
  };

  const handleCreate = async () => {
    const trimmed = createName.trim();
    if (!trimmed) return;
    setBusyKey("create");
    setError("");
    try {
      await clusterToolsIpc.localDevCreate(createProvider, trimmed, createVersion.trim() || undefined);
      setShowCreate(false);
      setCreateName("dev-local");
      setCreateVersion("");
      await load();
      onClustersChanged?.();
    } catch (err) {
      setError(String(err));
    } finally {
      setBusyKey(null);
    }
  };

  return (
    <section aria-label={t("localDev.title")} className="mt-5 rounded-md border border-edge bg-panel p-3.5">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex items-center gap-2">
          <Box size={15} className="shrink-0 text-neutral-300" aria-hidden="true" />
          <h4 className="text-xs font-semibold text-neutral-100">{t("localDev.title")}</h4>
        </div>
        <div className="flex items-center gap-1.5">
          {availableProviders.length > 0 && (
            <button
              type="button"
              disabled={busyKey !== null}
              onClick={() => setShowCreate((v) => !v)}
              className="toolbar-button border border-edge bg-raised text-neutral-200 hover:bg-panel"
            >
              <Plus size={12} aria-hidden="true" />
              {t("localDev.createBtn")}
            </button>
          )}
          <button
            type="button"
            disabled={loading || busyKey !== null}
            onClick={() => void load()}
            className="toolbar-button border border-edge text-weak hover:text-neutral-200"
          >
            <RefreshCw size={12} className={loading ? "animate-spin" : ""} aria-hidden="true" />
            {t("localDev.refresh")}
          </button>
        </div>
      </div>

      {/* Detected runtime badges */}
      {overview && (
        <div className="mt-2.5 flex flex-wrap gap-1.5">
          {overview.providers.map((p) => (
            <span
              key={p.id}
              className={`inline-flex items-center gap-1.5 rounded border px-2 py-0.5 text-[10.5px] font-mono ${
                p.available
                  ? "border-edge bg-sidebar text-neutral-200"
                  : "border-edge/50 bg-bg/50 text-weak/60"
              }`}
              title={p.version || p.label}
            >
              <span className={`h-1.5 w-1.5 rounded-full ${p.available ? "bg-ok" : "bg-neutral-700"}`} />
              {p.label}
            </span>
          ))}
        </div>
      )}

      {showCreate && availableProviders.length > 0 && (
        <div className="mt-3 grid gap-2 rounded border border-edge bg-sidebar p-2.5 sm:grid-cols-[140px_minmax(0,1fr)_160px_auto]">
          <div className="min-w-0">
            <span className="mb-1 block text-[10.5px] text-weak">{t("localDev.provider")}</span>
            <Select
              value={createProvider}
              onValueChange={setCreateProvider}
              aria-label={t("localDev.provider")}
              options={availableProviders.map((p) => ({ value: p.id, label: p.label }))}
            />
          </div>
          <label className="min-w-0">
            <span className="mb-1 block text-[10.5px] text-weak">{t("localDev.clusterName")}</span>
            <input
              type="text"
              value={createName}
              onChange={(e) => setCreateName(e.target.value)}
              placeholder="dev-local"
              className="w-full rounded border border-edge bg-bg px-2.5 py-1.5 font-mono text-xs text-neutral-200 outline-none focus:border-neutral-500"
            />
          </label>
          <label className="min-w-0">
            <span className="mb-1 block text-[10.5px] text-weak">{t("localDev.k8sVersion")}</span>
            <input
              type="text"
              value={createVersion}
              onChange={(e) => setCreateVersion(e.target.value)}
              placeholder="v1.31.2"
              className="w-full rounded border border-edge bg-bg px-2.5 py-1.5 font-mono text-xs text-neutral-200 outline-none focus:border-neutral-500"
            />
          </label>
          <div className="flex items-end">
            <button
              type="button"
              disabled={busyKey !== null || !createName.trim()}
              onClick={() => void handleCreate()}
              className="toolbar-button h-8 border border-edge bg-raised px-3 text-neutral-100 hover:bg-panel disabled:opacity-50"
            >
              {busyKey === "create" ? t("localDev.creating") : t("localDev.createBtn")}
            </button>
          </div>
        </div>
      )}

      {error && (
        <p role="alert" className="mt-2 break-words text-[11px] text-danger">
          {error}
        </p>
      )}

      {overview && availableProviders.length === 0 ? (
        <p className="mt-3 text-xs text-weak">{t("localDev.noProviders")}</p>
      ) : overview && overview.clusters.length === 0 ? (
        <p className="mt-3 text-xs text-weak">{t("localDev.noClusters")}</p>
      ) : overview && overview.clusters.length > 0 ? (
        <div className="mt-3 divide-y divide-edge rounded border border-edge bg-sidebar/60">
          {overview.clusters.map((item) => {
            const isRunning = item.status === "running";
            const rowKey = `${item.provider}:${item.name}`;
            return (
              <div
                key={rowKey}
                className="flex flex-wrap items-center justify-between gap-2 px-3 py-2 text-xs"
              >
                <div className="flex min-w-0 items-center gap-2.5">
                  <span
                    className={`h-2 w-2 shrink-0 rounded-full ${isRunning ? "bg-ok" : "bg-neutral-500"}`}
                  />
                  <div className="min-w-0">
                    <div className="flex items-center gap-2">
                      <span className="truncate font-mono font-medium text-neutral-100">{item.name}</span>
                      <span className="rounded border border-edge bg-panel px-1.5 py-0.5 text-[10px] font-mono text-weak">
                        {item.provider}
                      </span>
                      <span className={`text-[10.5px] ${isRunning ? "text-ok" : "text-weak"}`}>
                        {isRunning ? t("localDev.statusRunning") : t("localDev.statusStopped")}
                      </span>
                      {item.k8sVersion && (
                        <span className="font-mono text-[10.5px] text-weak">{item.k8sVersion}</span>
                      )}
                    </div>
                  </div>
                </div>
                <div className="flex items-center gap-1.5">
                  {isRunning && onOpenContext && (
                    <button
                      type="button"
                      disabled={busyKey !== null}
                      onClick={() => onOpenContext(item.kubeContext)}
                      className="toolbar-button border border-edge bg-panel text-neutral-200 hover:bg-raised"
                    >
                      {t("localDev.openCluster")}
                      <ArrowRight size={11} aria-hidden="true" />
                    </button>
                  )}
                  {isRunning ? (
                    <button
                      type="button"
                      disabled={busyKey !== null}
                      onClick={() => void runAction(item, "stop")}
                      className="toolbar-button border border-edge text-weak hover:text-neutral-200"
                    >
                      <Square size={11} aria-hidden="true" />
                      {t("localDev.stop")}
                    </button>
                  ) : (
                    <button
                      type="button"
                      disabled={busyKey !== null}
                      onClick={() => void runAction(item, "start")}
                      className="toolbar-button border border-edge text-ok hover:bg-raised"
                    >
                      <Play size={11} aria-hidden="true" />
                      {t("localDev.start")}
                    </button>
                  )}
                  <button
                    type="button"
                    disabled={busyKey !== null}
                    onClick={() => void runAction(item, "delete")}
                    className="toolbar-button border border-edge text-weak hover:text-danger"
                    aria-label={`${t("localDev.delete")} ${item.name}`}
                  >
                    <Trash2 size={11} aria-hidden="true" />
                    {t("localDev.delete")}
                  </button>
                </div>
              </div>
            );
          })}
        </div>
      ) : null}
    </section>
  );
}
