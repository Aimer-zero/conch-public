import { useCallback, useEffect, useMemo, useState } from "react";
import { ArrowLeft, CheckCircle2, Cloud, Download, Layers, RefreshCw, TerminalSquare } from "lucide-react";
import { useI18n } from "../../lib/i18n";
import {
  workspaceToolsIpc,
  type DiscoveredDistroCluster,
  type DistroProviderId,
  type DistroProviderStatus,
} from "../../lib/workspaceToolsIpc";
import { useToastStore } from "../../stores/toast";

const REGION_PLACEHOLDERS: Partial<Record<DistroProviderId, string>> = {
  ack: "cn-hangzhou",
  tke: "ap-shanghai",
  cce: "cn-north-4",
};

export function KubernetesDistroConnect({
  initialCategory = "china_cloud",
  onClose,
  onImported,
}: {
  initialCategory?: "china_cloud" | "open_distro";
  onClose: () => void;
  onImported: () => void;
}) {
  const { locale, t } = useI18n();
  const en = locale === "en";
  const pushToast = useToastStore((s) => s.push);

  const [category, setCategory] = useState<"china_cloud" | "open_distro">(initialCategory);
  const [providers, setProviders] = useState<DistroProviderStatus[]>([]);
  const [selectedId, setSelectedId] = useState<DistroProviderId>(
    initialCategory === "china_cloud" ? "ack" : "rancher",
  );
  const [region, setRegion] = useState("");
  const [profile, setProfile] = useState("");
  const [privateEndpoint, setPrivateEndpoint] = useState(false);
  const [probing, setProbing] = useState(false);
  const [discovering, setDiscovering] = useState(false);
  const [importingId, setImportingId] = useState<string | null>(null);
  const [clusters, setClusters] = useState<DiscoveredDistroCluster[] | null>(null);
  const [error, setError] = useState("");

  const probe = useCallback(async () => {
    setProbing(true);
    try {
      const list = await workspaceToolsIpc.kubeDistroProbe();
      if (Array.isArray(list)) setProviders(list);
    } catch {
      // Non-Tauri preview
    } finally {
      setProbing(false);
    }
  }, []);

  useEffect(() => {
    void probe();
  }, [probe]);

  const categoryProviders = useMemo(
    () => providers.filter((p) => p.category === category),
    [providers, category],
  );

  useEffect(() => {
    if (categoryProviders.length > 0 && !categoryProviders.some((p) => p.id === selectedId)) {
      const firstAvail = categoryProviders.find((p) => p.available) ?? categoryProviders[0];
      if (firstAvail) setSelectedId(firstAvail.id);
    }
  }, [categoryProviders, selectedId]);

  const activeProvider = providers.find((p) => p.id === selectedId);

  const handleDiscover = async () => {
    setDiscovering(true);
    setError("");
    setClusters(null);
    try {
      const found = await workspaceToolsIpc.kubeDistroDiscover({
        provider: selectedId,
        region: region.trim() || undefined,
        profile: profile.trim() || undefined,
      });
      setClusters(Array.isArray(found) ? found : []);
    } catch (e) {
      setError(String(e));
    } finally {
      setDiscovering(false);
    }
  };

  const handleImport = async (item: DiscoveredDistroCluster) => {
    setImportingId(item.id);
    setError("");
    try {
      const res = await workspaceToolsIpc.kubeDistroImport({
        provider: item.provider,
        clusterId: item.id,
        region: (item.region && item.region !== "local" ? item.region : region.trim()) || undefined,
        profile: profile.trim() || undefined,
        privateEndpoint: activeProvider?.supportsPrivateEndpoint ? privateEndpoint : undefined,
      });
      if (res.accepted > 0) {
        pushToast("success", t("kube.distro.importSuccess", { name: item.name }));
        onImported();
      } else {
        setError(res.errors?.join("；") || t("kube.distro.importEmpty"));
      }
    } catch (e) {
      setError(String(e));
    } finally {
      setImportingId(null);
    }
  };

  return (
    <section
      aria-label={t("kube.distro.title")}
      className="@container mx-auto w-full max-w-2xl space-y-3 px-4 py-4 text-xs"
    >
      <div className="flex items-center justify-between gap-2">
        <button type="button" className="toolbar-button -ml-2" onClick={onClose}>
          <ArrowLeft size={14} aria-hidden="true" />
          {t("kube.distro.back")}
        </button>
        <button type="button" className="toolbar-button" disabled={probing} onClick={() => void probe()}>
          <RefreshCw size={12} className={probing ? "animate-spin" : ""} aria-hidden="true" />
          {t("kube.distro.reprobe")}
        </button>
      </div>

      <h3 className="text-sm font-semibold text-neutral-100">{t("kube.distro.title")}</h3>

      {/* Category Switcher */}
      <div className="ui-segmented w-fit" role="tablist" aria-label={t("kube.distro.title")}>
        <button
          type="button"
          role="tab"
          aria-selected={category === "china_cloud"}
          className="ui-segmented-item inline-flex items-center gap-1.5"
          onClick={() => {
            setCategory("china_cloud");
            setClusters(null);
            setError("");
          }}
        >
          <Cloud size={12} aria-hidden="true" />
          {t("kube.distro.chinaCloudTab")}
        </button>
        <button
          type="button"
          role="tab"
          aria-selected={category === "open_distro"}
          className="ui-segmented-item inline-flex items-center gap-1.5"
          onClick={() => {
            setCategory("open_distro");
            setClusters(null);
            setError("");
          }}
        >
          <Layers size={12} aria-hidden="true" />
          {t("kube.distro.openDistroTab")}
        </button>
      </div>

      {/* Provider Grid */}
      <div className="grid grid-cols-[repeat(auto-fit,minmax(min(100%,154px),1fr))] gap-2">
        {categoryProviders.map((prov) => {
          const active = prov.id === selectedId;
          return (
            <button
              key={prov.id}
              type="button"
              onClick={() => {
                setSelectedId(prov.id);
                setClusters(null);
                setError("");
              }}
              className={`flex flex-col items-start gap-1 rounded-lg border px-3 py-2.5 text-left transition-colors ${
                active
                  ? "border-accent/55 bg-accent/10 text-neutral-100"
                  : "border-edge bg-panel text-neutral-300 hover:bg-raised"
              }`}
            >
              <div className="flex w-full items-center justify-between gap-1">
                <span className="font-medium">{en ? prov.nameEn : prov.name}</span>
                <span
                  className={`h-2 w-2 shrink-0 rounded-full ${prov.available ? "bg-ok" : "bg-neutral-600"}`}
                  title={prov.available ? t("kube.distro.cliReady") : t("kube.distro.cliMissing")}
                />
              </div>
              <span className="font-mono text-[10px] text-weak">
                {prov.cli} · {prov.available ? t("kube.distro.cliReady") : t("kube.distro.cliMissing")}
              </span>
            </button>
          );
        })}
      </div>

      {/* Provider Config & Discovery Form */}
      {activeProvider && (
        <div className="space-y-3 border-t border-edge pt-3">
          {!activeProvider.available && (
            <div className="rounded-lg border border-warn/30 bg-warn/10 px-3 py-2 text-[11px] text-warn">
              <div className="font-medium">
                {t("kube.distro.cliMissingHint", { cli: activeProvider.cli })}
              </div>
              <code className="mt-1 block break-all rounded bg-bg/80 px-2 py-1 font-mono text-[10px] text-neutral-200">
                {activeProvider.installHint}
              </code>
            </div>
          )}

          {(activeProvider.needsRegion || activeProvider.category === "china_cloud") && (
            <div className="grid gap-3 sm:grid-cols-2">
              <label className="grid gap-1">
                <span className="text-[11px] text-neutral-300">
                  {t("kube.distro.regionLabel")}
                  {activeProvider.needsRegion ? " *" : ""}
                </span>
                <input
                  type="text"
                  aria-required={activeProvider.needsRegion}
                  value={region}
                  onChange={(e) => setRegion(e.target.value)}
                  placeholder={REGION_PLACEHOLDERS[activeProvider.id] ?? "cn-hangzhou"}
                  className="rounded-lg border border-edge bg-bg px-2.5 py-1.5 font-mono text-xs text-neutral-100"
                />
              </label>
              <label className="grid gap-1">
                <span className="text-[11px] text-neutral-300">{t("kube.distro.profileLabel")}</span>
                <input
                  type="text"
                  value={profile}
                  onChange={(e) => setProfile(e.target.value)}
                  placeholder={t("kube.distro.defaultProfilePlaceholder")}
                  className="rounded-lg border border-edge bg-bg px-2.5 py-1.5 font-mono text-xs text-neutral-100"
                />
              </label>
            </div>
          )}

          {activeProvider.supportsPrivateEndpoint && (
            <label className="flex w-fit cursor-pointer items-center gap-2 text-[11px] text-neutral-300">
              <input
                type="checkbox"
                checked={privateEndpoint}
                onChange={(e) => setPrivateEndpoint(e.target.checked)}
              />
              {t("kube.distro.privateEndpointLabel")}
            </label>
          )}

          <div className="flex flex-wrap items-center justify-between gap-2 pt-1">
            <span className="inline-flex items-center gap-1.5 text-[11px] text-weak">
              <TerminalSquare size={12} aria-hidden="true" />
              {t("kube.distro.localCliSafeNote")}
            </span>
            <button
              type="button"
              disabled={
                discovering || !activeProvider.available || (activeProvider.needsRegion && !region.trim())
              }
              onClick={() => void handleDiscover()}
              className="inline-flex items-center gap-1.5 rounded-lg bg-accent px-3.5 py-1.5 text-xs font-medium text-white hover:opacity-90 disabled:opacity-45"
            >
              <RefreshCw size={12} className={discovering ? "animate-spin" : ""} aria-hidden="true" />
              {discovering ? t("kube.distro.discovering") : t("kube.distro.discoverAction")}
            </button>
          </div>
        </div>
      )}

      {error && (
        <div role="alert" className="rounded-lg border border-danger/35 bg-danger/10 px-3 py-2 text-danger">
          {error}
        </div>
      )}

      {clusters !== null && (
        <div className="overflow-hidden rounded-xl border border-edge bg-panel">
          <div className="flex items-center justify-between border-b border-edge px-3.5 py-2">
            <span className="font-medium text-neutral-200">{t("kube.distro.resultsTitle")}</span>
            <span className="font-mono text-[10px] text-weak tabular-nums">{clusters.length}</span>
          </div>
          {clusters.length === 0 ? (
            <p className="px-4 py-6 text-center text-weak">{t("kube.distro.emptyResults")}</p>
          ) : (
            <div className="divide-y divide-edge">
              {clusters.map((item) => (
                <div
                  key={`${item.provider}:${item.id}`}
                  className="flex flex-wrap items-center justify-between gap-2 px-3.5 py-2.5"
                >
                  <div className="min-w-0 flex-1">
                    <div className="flex items-center gap-2">
                      <CheckCircle2 size={13} className="shrink-0 text-ok" aria-hidden="true" />
                      <span className="truncate font-medium text-neutral-100">{item.name}</span>
                      {item.version && (
                        <span className="rounded bg-bg px-1.5 py-0.5 font-mono text-[10px] text-weak">
                          {item.version}
                        </span>
                      )}
                    </div>
                    <div className="mt-0.5 flex flex-wrap gap-2 font-mono text-[10px] text-weak">
                      <span>{item.id}</span>
                      {item.region && <span>· {item.region}</span>}
                      {item.status && <span>· {item.status}</span>}
                    </div>
                  </div>
                  <button
                    type="button"
                    disabled={importingId !== null}
                    onClick={() => void handleImport(item)}
                    className="inline-flex items-center gap-1 rounded-md border border-edge bg-bg px-2.5 py-1 text-[11px] font-medium text-neutral-200 hover:bg-raised disabled:opacity-45"
                  >
                    <Download size={12} aria-hidden="true" />
                    {importingId === item.id ? t("kube.distro.importing") : t("kube.distro.importAction")}
                  </button>
                </div>
              ))}
            </div>
          )}
        </div>
      )}
    </section>
  );
}
