import { useCallback, useEffect, useMemo, useState } from "react";
import {
  AlertTriangle,
  BadgeCheck,
  CheckCircle2,
  Download,
  FolderPlus,
  Globe,
  GlobeLock,
  Plus,
  Puzzle,
  RefreshCw,
  Search,
  ShieldCheck,
  Sparkles,
  Trash2,
  WifiOff,
} from "lucide-react";
import { useI18n } from "../../lib/i18n";
import { notifyExtensionsChanged } from "../../lib/extensionsRuntime";
import {
  clusterToolsIpc,
  type RemoteExtensionItem,
  type RemoteRegistryResult,
} from "../../lib/clusterToolsIpc";
import { clusterOperationsIpc } from "../../lib/clusterOperationsIpc";
import {
  workspaceToolsIpc,
  type EnterpriseNetworkConfig,
  type ExtensionCatalogItem,
  type ExtensionsOverview,
} from "../../lib/workspaceToolsIpc";
import { useToastStore } from "../../stores/toast";
import { Select } from "../Select";

export function EnterpriseExtensionsSection() {
  const { t } = useI18n();
  const pushToast = useToastStore((s) => s.push);
  const [net, setNet] = useState<EnterpriseNetworkConfig>({
    airGapped: false,
    proxyMode: "system",
    proxyUrl: "",
    pacUrl: "",
    customCaPaths: [],
  });
  const [caDraft, setCaDraft] = useState("");
  const [savingNet, setSavingNet] = useState(false);

  const [extOverview, setExtOverview] = useState<ExtensionsOverview | null>(null);
  const [catalog, setCatalog] = useState<ExtensionCatalogItem[]>([]);
  const [extTab, setExtTab] = useState<"installed" | "marketplace">("installed");
  const [registryUrl, setRegistryUrl] = useState("");
  const [registryData, setRegistryData] = useState<RemoteRegistryResult | null>(null);
  const [syncingRegistry, setSyncingRegistry] = useState(false);
  const [marketSearch, setMarketSearch] = useState("");
  const [marketCategory, setMarketCategory] = useState("all");
  const [installingId, setInstallingId] = useState<string | null>(null);
  const [folderDraft, setFolderDraft] = useState("");
  const [urlDraft, setUrlDraft] = useState("");
  const [installingUrl, setInstallingUrl] = useState(false);
  const [loadingExt, setLoadingExt] = useState(false);

  const loadRegistry = useCallback(
    async (customUrl?: string) => {
      setSyncingRegistry(true);
      try {
        const res = await clusterToolsIpc.extensionsFetchRegistry(
          (customUrl ?? registryUrl).trim() || undefined,
        );
        if (res && Array.isArray(res.items)) {
          setRegistryData(res);
        }
      } catch (e) {
        pushToast("error", String(e));
      } finally {
        setSyncingRegistry(false);
      }
    },
    [pushToast, registryUrl],
  );

  const loadAll = useCallback(async () => {
    setLoadingExt(true);
    try {
      const [cfg, ext, cat, reg] = await Promise.all([
        workspaceToolsIpc.enterpriseNetworkGet(),
        workspaceToolsIpc.extensionsList(),
        workspaceToolsIpc.extensionsCatalog().catch(() => []),
        clusterToolsIpc.extensionsFetchRegistry().catch(() => null),
      ]);
      if (cfg && typeof cfg === "object") {
        setNet({
          airGapped: Boolean(cfg.airGapped),
          proxyMode: cfg.proxyMode || "system",
          proxyUrl: cfg.proxyUrl || "",
          pacUrl: cfg.pacUrl || "",
          customCaPaths: Array.isArray(cfg.customCaPaths) ? cfg.customCaPaths : [],
        });
      }
      if (ext && Array.isArray(ext.extensions)) {
        setExtOverview(ext);
        notifyExtensionsChanged(ext);
      }
      if (Array.isArray(cat)) setCatalog(cat);
      if (reg && Array.isArray(reg.items)) setRegistryData(reg);
    } catch {
      // Non-Tauri test runtime
    } finally {
      setLoadingExt(false);
    }
  }, []);

  const marketItems: RemoteExtensionItem[] = useMemo(() => {
    if (registryData && registryData.items.length > 0) return registryData.items;
    return catalog.map((c) => ({
      id: c.manifest.id,
      name: c.manifest.name,
      version: c.manifest.version,
      author: c.manifest.author || "Conch Open Catalog",
      category: c.category,
      description: c.manifest.description,
      minConchVersion: "2.5.0",
      compatible: true,
      installed: c.installed,
      verified: true,
      source: "builtin",
    }));
  }, [registryData, catalog]);

  const marketCategories = useMemo(() => {
    const set = new Set<string>();
    for (const item of marketItems) {
      if (item.category) set.add(item.category);
    }
    return ["all", ...Array.from(set)];
  }, [marketItems]);

  const filteredMarketItems = useMemo(() => {
    const q = marketSearch.trim().toLowerCase();
    return marketItems.filter((item) => {
      if (marketCategory !== "all" && item.category !== marketCategory) return false;
      if (!q) return true;
      return (
        item.name.toLowerCase().includes(q) ||
        item.description.toLowerCase().includes(q) ||
        item.category.toLowerCase().includes(q) ||
        item.author.toLowerCase().includes(q)
      );
    });
  }, [marketItems, marketCategory, marketSearch]);

  useEffect(() => {
    void loadAll();
  }, [loadAll]);

  const handleSaveNetwork = async (nextCfg: EnterpriseNetworkConfig = net) => {
    setSavingNet(true);
    try {
      const saved = await workspaceToolsIpc.enterpriseNetworkSave(nextCfg);
      setNet(saved);
      pushToast("success", t("enterprise.savedNotice"));
    } catch (e) {
      pushToast("error", String(e));
    } finally {
      setSavingNet(false);
    }
  };

  const handleAddCa = async () => {
    if (!caDraft.trim()) return;
    try {
      const saved = await workspaceToolsIpc.enterpriseNetworkAddCa(caDraft.trim());
      setNet((prev) => ({ ...prev, customCaPaths: saved.customCaPaths }));
      setCaDraft("");
      pushToast("success", t("enterprise.caAdded"));
    } catch (e) {
      pushToast("error", String(e));
    }
  };

  const handleRemoveCa = async (path: string) => {
    const nextCfg = {
      ...net,
      customCaPaths: net.customCaPaths.filter((p) => p !== path),
    };
    await handleSaveNetwork(nextCfg);
  };

  const handleInstallCatalog = async (catalogId: string) => {
    setInstallingId(catalogId);
    try {
      const next = await workspaceToolsIpc.extensionsInstallCatalogItem(catalogId);
      setExtOverview(next);
      notifyExtensionsChanged(next);
      setCatalog((prev) =>
        prev.map((item) => (item.manifest.id === catalogId ? { ...item, installed: true } : item)),
      );
      setRegistryData((prev) =>
        prev
          ? {
              ...prev,
              items: prev.items.map((item) => (item.id === catalogId ? { ...item, installed: true } : item)),
            }
          : prev,
      );
      pushToast("success", t("extensions.installedNotice"));
    } catch (e) {
      pushToast("error", String(e));
    } finally {
      setInstallingId(null);
    }
  };

  const handleInstallFolder = async () => {
    if (!folderDraft.trim()) return;
    try {
      const next = await workspaceToolsIpc.extensionsInstallFolder(folderDraft.trim());
      setExtOverview(next);
      notifyExtensionsChanged(next);
      setFolderDraft("");
      pushToast("success", t("extensions.installedNotice"));
    } catch (e) {
      pushToast("error", String(e));
    }
  };

  const handleInstallUrl = async () => {
    if (!urlDraft.trim()) return;
    setInstallingUrl(true);
    try {
      const next = await clusterOperationsIpc.extensionsInstallUrl(urlDraft.trim());
      setExtOverview(next);
      notifyExtensionsChanged(next);
      setUrlDraft("");
      pushToast("success", t("extensions.installedNotice"));
    } catch (e) {
      pushToast("error", String(e));
    } finally {
      setInstallingUrl(false);
    }
  };

  return (
    <div className="space-y-6 text-xs">
      {/* Enterprise Networking & Air-Gapped Isolation */}
      <section className="space-y-4 rounded-xl border border-edge bg-panel p-4">
        <div className="flex items-center justify-between gap-2 border-b border-edge pb-2.5">
          <div className="flex items-center gap-2">
            <GlobeLock size={15} className="text-accent" />
            <h3 className="text-sm font-semibold text-neutral-100">{t("enterprise.networkTitle")}</h3>
          </div>
          {net.airGapped && (
            <span className="inline-flex items-center gap-1 rounded-full border border-warn/40 bg-warn/12 px-2.5 py-0.5 text-[11px] font-medium text-warn">
              <WifiOff size={11} />
              Air-Gapped
            </span>
          )}
        </div>

        <label
          title={t("enterprise.airGappedDesc")}
          className="flex cursor-pointer items-center gap-2.5 rounded-lg border border-edge bg-bg/70 px-3 py-2.5"
        >
          <input
            type="checkbox"
            checked={net.airGapped}
            onChange={(e) => setNet((prev) => ({ ...prev, airGapped: e.target.checked }))}
          />
          <span className="font-medium text-neutral-100">{t("enterprise.airGappedLabel")}</span>
        </label>

        <div className="grid gap-3 sm:grid-cols-2">
          <label className="grid gap-1">
            <span className="text-neutral-300">{t("enterprise.proxyModeLabel")}</span>
            <Select
              aria-label={t("enterprise.proxyModeLabel")}
              value={net.proxyMode}
              options={[
                { value: "system", label: t("enterprise.proxySystem") },
                { value: "none", label: t("enterprise.proxyNone") },
                { value: "manual", label: t("enterprise.proxyManual") },
                { value: "pac", label: t("enterprise.proxyPac") },
              ]}
              onValueChange={(v) =>
                setNet((prev) => ({
                  ...prev,
                  proxyMode: v as EnterpriseNetworkConfig["proxyMode"],
                }))
              }
            />
          </label>

          {net.proxyMode === "manual" && (
            <label className="grid gap-1">
              <span className="text-neutral-300">{t("enterprise.proxyUrlLabel")}</span>
              <input
                type="text"
                value={net.proxyUrl}
                onChange={(e) => setNet((prev) => ({ ...prev, proxyUrl: e.target.value }))}
                placeholder="http://127.0.0.1:7890"
                className="rounded-lg border border-edge bg-bg px-2.5 py-1.5 font-mono text-xs text-neutral-100"
              />
            </label>
          )}

          {net.proxyMode === "pac" && (
            <label className="grid gap-1">
              <span className="text-neutral-300">{t("enterprise.pacUrlLabel")}</span>
              <input
                type="text"
                value={net.pacUrl}
                onChange={(e) => setNet((prev) => ({ ...prev, pacUrl: e.target.value }))}
                placeholder="https://corp.internal/proxy.pac"
                className="rounded-lg border border-edge bg-bg px-2.5 py-1.5 font-mono text-xs text-neutral-100"
              />
            </label>
          )}
        </div>

        {/* Custom CA Trust Store */}
        <div className="space-y-2 border-t border-edge pt-3">
          <div
            className="flex items-center gap-1.5 font-medium text-neutral-200"
            title={t("enterprise.customCaDesc")}
          >
            <ShieldCheck size={13} className="text-ok" />
            <span>{t("enterprise.customCaTitle")}</span>
          </div>
          <div className="flex gap-2">
            <input
              type="text"
              value={caDraft}
              onChange={(e) => setCaDraft(e.target.value)}
              placeholder="/etc/ssl/certs/corp-root-ca.pem"
              className="min-w-0 flex-1 rounded-lg border border-edge bg-bg px-2.5 py-1.5 font-mono text-xs text-neutral-100"
            />
            <button
              type="button"
              onClick={() => void handleAddCa()}
              className="inline-flex items-center gap-1 rounded-lg border border-edge bg-bg px-3 py-1.5 text-neutral-200 hover:bg-raised"
            >
              <Plus size={12} />
              {t("enterprise.addCa")}
            </button>
          </div>
          {net.customCaPaths.length > 0 && (
            <ul className="divide-y divide-edge rounded-lg border border-edge bg-bg">
              {net.customCaPaths.map((caPath) => (
                <li
                  key={caPath}
                  className="flex items-center justify-between gap-2 px-3 py-1.5 font-mono text-[11px]"
                >
                  <span className="truncate text-neutral-200">{caPath}</span>
                  <button
                    type="button"
                    onClick={() => void handleRemoveCa(caPath)}
                    className="rounded p-1 text-weak hover:text-danger"
                    aria-label={t("common.delete")}
                  >
                    <Trash2 size={12} />
                  </button>
                </li>
              ))}
            </ul>
          )}
        </div>

        <div className="flex justify-end pt-1">
          <button
            type="button"
            disabled={savingNet}
            onClick={() => void handleSaveNetwork()}
            className="rounded-lg bg-accent px-3.5 py-1.5 text-xs font-medium text-white hover:opacity-90 disabled:opacity-45"
          >
            {t("common.save")}
          </button>
        </div>
      </section>

      {/* Lightweight Declarative UI Extensions & Safe Mode */}
      <section className="space-y-4 rounded-xl border border-edge bg-panel p-4">
        <div className="flex flex-wrap items-center justify-between gap-2 border-b border-edge pb-2.5">
          <div className="flex items-center gap-2">
            <Puzzle size={15} className="text-accent" />
            <h3 className="text-sm font-semibold text-neutral-100">{t("extensions.title")}</h3>
          </div>
          <div className="flex items-center gap-2">
            {extOverview?.safeMode && (
              <span className="inline-flex items-center gap-1 rounded-full border border-warn/40 bg-warn/12 px-2 py-0.5 text-[11px] text-warn">
                <AlertTriangle size={11} />
                Safe Mode
              </span>
            )}
            <button
              type="button"
              onClick={() => void loadAll()}
              className="toolbar-button"
              title={t("common.refresh")}
            >
              <RefreshCw size={12} className={loadingExt ? "animate-spin" : ""} />
              {t("common.refresh")}
            </button>
          </div>
        </div>

        {/* Sub-tabs: Installed vs Remote Marketplace & Registry */}
        <div
          role="tablist"
          aria-label={t("extensions.title")}
          className="flex items-center gap-1 border-b border-edge pb-2"
        >
          <button
            type="button"
            role="tab"
            aria-selected={extTab === "installed"}
            onClick={() => setExtTab("installed")}
            className={`rounded-md px-2.5 py-1 text-[11px] font-medium transition-colors ${
              extTab === "installed" ? "bg-raised text-neutral-100" : "text-weak hover:text-neutral-200"
            }`}
          >
            {t("marketplace.tabInstalled")} ({extOverview?.extensions.length ?? 0})
          </button>
          <button
            type="button"
            role="tab"
            aria-selected={extTab === "marketplace"}
            onClick={() => setExtTab("marketplace")}
            className={`inline-flex items-center gap-1 rounded-md px-2.5 py-1 text-[11px] font-medium transition-colors ${
              extTab === "marketplace" ? "bg-raised text-neutral-100" : "text-weak hover:text-neutral-200"
            }`}
          >
            <Globe size={11} aria-hidden="true" />
            {t("marketplace.tabRegistry")} ({marketItems.length})
          </button>
        </div>

        {extTab === "marketplace" ? (
          <div className="space-y-3">
            {/* Enterprise Registry URL Bar */}
            <div className="flex flex-wrap items-center gap-2">
              <input
                type="text"
                value={registryUrl}
                onChange={(e) => setRegistryUrl(e.target.value)}
                placeholder={t("marketplace.registryUrl")}
                aria-label={t("marketplace.registryUrl")}
                className="min-w-[220px] flex-1 rounded-lg border border-edge bg-bg px-2.5 py-1.5 font-mono text-xs text-neutral-100 outline-none focus:border-neutral-500"
              />
              <button
                type="button"
                disabled={syncingRegistry}
                onClick={() => void loadRegistry()}
                className="inline-flex items-center gap-1.5 rounded-lg border border-edge bg-raised px-3 py-1.5 text-xs font-medium text-neutral-100 hover:bg-panel disabled:opacity-50"
              >
                <RefreshCw size={12} className={syncingRegistry ? "animate-spin" : ""} aria-hidden="true" />
                {t("marketplace.syncBtn")}
              </button>
            </div>

            {/* Search & Category Filter */}
            <div className="flex flex-wrap items-center gap-2">
              <div className="relative min-w-[200px] flex-1">
                <Search
                  size={12}
                  className="pointer-events-none absolute left-2.5 top-1/2 -translate-y-1/2 text-weak"
                  aria-hidden="true"
                />
                <input
                  type="text"
                  value={marketSearch}
                  onChange={(e) => setMarketSearch(e.target.value)}
                  placeholder={t("marketplace.searchPlaceholder")}
                  aria-label={t("marketplace.searchPlaceholder")}
                  className="w-full rounded-lg border border-edge bg-bg py-1.5 pl-7 pr-2.5 text-xs text-neutral-100 outline-none focus:border-neutral-500"
                />
              </div>
              <div className="flex flex-wrap gap-1">
                {marketCategories.map((cat) => (
                  <button
                    key={cat}
                    type="button"
                    onClick={() => setMarketCategory(cat)}
                    className={`rounded-md border px-2 py-1 text-[10.5px] transition-colors ${
                      marketCategory === cat
                        ? "border-neutral-500 bg-raised text-neutral-100"
                        : "border-edge bg-bg text-weak hover:text-neutral-200"
                    }`}
                  >
                    {cat === "all" ? t("marketplace.catAll") : cat}
                  </button>
                ))}
              </div>
            </div>

            {registryData?.registryUrl && (
              <div className="font-mono text-[10.5px] text-weak">{registryData.registryUrl}</div>
            )}

            <div className="grid gap-2.5 sm:grid-cols-2">
              {filteredMarketItems.map((item) => (
                <div
                  key={item.id}
                  className="flex flex-col justify-between gap-2.5 rounded-lg border border-edge bg-bg p-3"
                >
                  <div>
                    <div className="flex items-start justify-between gap-2">
                      <div className="min-w-0">
                        <div className="flex items-center gap-1.5">
                          <span className="truncate font-medium text-neutral-100">{item.name}</span>
                          {item.verified && (
                            <span
                              className="inline-flex items-center gap-0.5 rounded bg-panel px-1.5 py-0.5 text-[10px] text-ok"
                              title={t("marketplace.verified")}
                            >
                              <BadgeCheck size={10} aria-hidden="true" />
                              {t("marketplace.verified")}
                            </span>
                          )}
                        </div>
                        <div className="mt-0.5 font-mono text-[10px] text-weak">
                          v{item.version} · {item.author}
                        </div>
                      </div>
                      <span className="shrink-0 rounded border border-edge bg-panel px-1.5 py-0.5 font-mono text-[10px] text-weak">
                        {item.category}
                      </span>
                    </div>
                    <p className="mt-1.5 text-[11px] leading-4 text-weak">{item.description}</p>
                  </div>
                  <div className="flex items-center justify-between gap-2 border-t border-edge/60 pt-2">
                    <span className={`text-[10.5px] ${item.compatible ? "text-weak" : "text-warn"}`}>
                      {item.compatible
                        ? t("marketplace.compatible")
                        : t("marketplace.incompatible", { min: item.minConchVersion })}
                    </span>
                    {item.installed ? (
                      <span className="inline-flex items-center gap-1 text-[11px] text-ok">
                        <CheckCircle2 size={11} aria-hidden="true" />
                        {t("marketplace.installedBadge")}
                      </span>
                    ) : (
                      <button
                        type="button"
                        disabled={installingId !== null || !item.compatible}
                        onClick={() => void handleInstallCatalog(item.id)}
                        className="inline-flex items-center gap-1 rounded-md border border-edge bg-panel px-2.5 py-1 text-[11px] font-medium text-neutral-200 hover:bg-raised disabled:opacity-45"
                      >
                        <Download size={11} aria-hidden="true" />
                        {t("marketplace.installBtn")}
                      </button>
                    )}
                  </div>
                </div>
              ))}
            </div>
          </div>
        ) : (
          <>
            {extOverview?.extensionsDir && (
              <div className="rounded-lg border border-edge bg-bg/70 px-3 py-2 font-mono text-[11px] text-weak">
                {t("extensions.dirLabel")}:{" "}
                <span className="text-neutral-200">{extOverview.extensionsDir}</span>
                <span className="ml-3 text-neutral-500">(--safe-mode)</span>
              </div>
            )}

            <div className="flex gap-2">
              <input
                type="text"
                value={folderDraft}
                onChange={(e) => setFolderDraft(e.target.value)}
                placeholder={t("extensions.folderPlaceholder")}
                className="min-w-0 flex-1 rounded-lg border border-edge bg-bg px-2.5 py-1.5 font-mono text-xs text-neutral-100"
              />
              <button
                type="button"
                onClick={() => void handleInstallFolder()}
                className="inline-flex items-center gap-1.5 rounded-lg bg-accent px-3 py-1.5 text-xs font-medium text-white hover:opacity-90"
              >
                <FolderPlus size={12} />
                {t("extensions.installFolder")}
              </button>
            </div>

            <div className="flex gap-2">
              <input
                type="text"
                value={urlDraft}
                onChange={(e) => setUrlDraft(e.target.value)}
                placeholder={t("extBridge.urlPlaceholder")}
                aria-label={t("extBridge.urlPlaceholder")}
                className="min-w-0 flex-1 rounded-lg border border-edge bg-bg px-2.5 py-1.5 font-mono text-xs text-neutral-100"
              />
              <button
                type="button"
                disabled={installingUrl || !urlDraft.trim()}
                onClick={() => void handleInstallUrl()}
                className="inline-flex items-center gap-1.5 rounded-lg border border-edge bg-raised px-3 py-1.5 text-xs font-medium text-neutral-100 hover:bg-panel disabled:opacity-45"
              >
                <Globe size={12} aria-hidden="true" />
                {t("extBridge.installUrlBtn")}
              </button>
            </div>

            {(extOverview?.extensions ?? []).length === 0 ? (
              <div className="rounded-lg border border-edge bg-bg/50 px-4 py-6 text-center text-weak">
                {t("extensions.empty")}
              </div>
            ) : (
              <div className="divide-y divide-edge rounded-lg border border-edge bg-bg">
                {(extOverview?.extensions ?? []).map((ext) => (
                  <div
                    key={ext.manifest.id}
                    className="flex flex-wrap items-center justify-between gap-2 px-3 py-2.5"
                  >
                    <div className="min-w-0 flex-1">
                      <div className="flex items-center gap-2">
                        <span className="font-medium text-neutral-100">{ext.manifest.name}</span>
                        <span className="rounded bg-panel px-1.5 py-0.5 font-mono text-[10px] text-weak">
                          v{ext.manifest.version}
                        </span>
                        {ext.enabled ? (
                          <span className="inline-flex items-center gap-0.5 text-[10px] text-ok">
                            <CheckCircle2 size={10} /> {t("extensions.enabled")}
                          </span>
                        ) : (
                          <span className="text-[10px] text-weak">{t("extensions.disabled")}</span>
                        )}
                      </div>
                      {ext.manifest.description && (
                        <p className="mt-0.5 text-[11px] text-weak">{ext.manifest.description}</p>
                      )}
                      <div className="mt-1 flex flex-wrap gap-2 font-mono text-[10px] text-neutral-400">
                        <span>columns: {ext.manifest.tableColumns.length}</span>
                        <span>sections: {ext.manifest.detailsSections.length}</span>
                        <span>pages: {ext.manifest.pages?.length ?? 0}</span>
                        <span>actions: {ext.manifest.rowActions?.length ?? 0}</span>
                        <span>commands: {ext.manifest.commands.length}</span>
                      </div>
                      {ext.crashReason && (
                        <div className="mt-1 text-[11px] text-danger">Auto-disabled: {ext.crashReason}</div>
                      )}
                    </div>
                    <div className="flex items-center gap-2">
                      <button
                        type="button"
                        disabled={extOverview?.safeMode}
                        onClick={async () => {
                          const next = await workspaceToolsIpc.extensionsToggle(
                            ext.manifest.id,
                            !ext.enabled,
                          );
                          setExtOverview(next);
                          notifyExtensionsChanged(next);
                        }}
                        className="rounded border border-edge bg-panel px-2.5 py-1 text-[11px] text-neutral-200 hover:bg-raised disabled:opacity-45"
                      >
                        {ext.enabled ? t("extensions.disable") : t("extensions.enable")}
                      </button>
                      <button
                        type="button"
                        onClick={async () => {
                          const next = await workspaceToolsIpc.extensionsRemove(ext.manifest.id);
                          setExtOverview(next);
                          notifyExtensionsChanged(next);
                          setCatalog((prev) =>
                            prev.map((item) =>
                              item.manifest.id === ext.manifest.id ? { ...item, installed: false } : item,
                            ),
                          );
                        }}
                        className="rounded p-1 text-weak hover:text-danger"
                        aria-label={t("common.delete")}
                      >
                        <Trash2 size={12} />
                      </button>
                    </div>
                  </div>
                ))}
              </div>
            )}

            {/* Built-In Open Extension Catalog */}
            {catalog.length > 0 && (
              <div className="space-y-2.5 border-t border-edge pt-4">
                <div className="flex items-center justify-between gap-2">
                  <div className="flex items-center gap-1.5 font-medium text-neutral-200">
                    <Sparkles size={13} className="text-neutral-300" aria-hidden="true" />
                    <span>{t("extensions.catalogTitle")}</span>
                  </div>
                </div>
                <div className="grid gap-2.5 sm:grid-cols-2">
                  {catalog.map((item) => {
                    const m = item.manifest;
                    return (
                      <div
                        key={m.id}
                        className="flex flex-col justify-between gap-2 rounded-lg border border-edge bg-bg p-3"
                      >
                        <div>
                          <div className="flex items-center justify-between gap-2">
                            <span className="font-medium text-neutral-100">{m.name}</span>
                            <span className="rounded border border-edge bg-panel px-1.5 py-0.5 font-mono text-[10px] text-weak">
                              {item.category}
                            </span>
                          </div>
                          <p className="mt-1 text-[11px] leading-4 text-weak">{m.description}</p>
                        </div>
                        <div className="flex items-center justify-between gap-2 pt-1">
                          <span className="font-mono text-[10px] text-neutral-400">
                            {[
                              (m.pages?.length ?? 0) > 0 ? `${m.pages?.length}p` : null,
                              m.tableColumns.length > 0 ? `${m.tableColumns.length}c` : null,
                              (m.rowActions?.length ?? 0) > 0 ? `${m.rowActions?.length}a` : null,
                              m.commands.length > 0 ? `${m.commands.length}cmd` : null,
                            ]
                              .filter(Boolean)
                              .join(" · ")}
                          </span>
                          {item.installed ? (
                            <span className="inline-flex items-center gap-1 text-[11px] text-ok">
                              <CheckCircle2 size={11} aria-hidden="true" />
                              {t("extensions.installedBadge")}
                            </span>
                          ) : (
                            <button
                              type="button"
                              disabled={installingId !== null}
                              onClick={() => void handleInstallCatalog(m.id)}
                              className="inline-flex items-center gap-1 rounded-md border border-edge bg-panel px-2.5 py-1 text-[11px] font-medium text-neutral-200 hover:bg-raised disabled:opacity-45"
                            >
                              <Download size={11} aria-hidden="true" />
                              {t("extensions.installAction")}
                            </button>
                          )}
                        </div>
                      </div>
                    );
                  })}
                </div>
              </div>
            )}
          </>
        )}
      </section>
    </div>
  );
}
