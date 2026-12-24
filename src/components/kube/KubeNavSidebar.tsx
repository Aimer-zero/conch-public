import { useI18n } from "../../lib/i18n";
import {
  useEffect,
  useMemo,
  useRef,
  useState,
  type ComponentProps,
  type Dispatch,
  type SetStateAction,
} from "react";
import { resolveClusterAppearance } from "../../lib/clusterAppearance";
import { getExtensionPages, useInstalledExtensions } from "../../lib/extensionsRuntime";
import { KUBE_CLUSTER_PREFS_EVENT, saveClusterDisplayName } from "../../lib/kubeClusterPrefs";
import {
  Activity,
  Boxes,
  Cable,
  ChevronDown,
  ChevronRight,
  Coins,
  Columns2,
  FileClock,
  FileCode,
  GitBranch,
  Home,
  Layers3,
  LayoutDashboard,
  MoreHorizontal,
  Network,
  Package,
  Pencil,
  Plus,
  Puzzle,
  RefreshCw,
  Search,
  Settings2,
  Share2,
  Shield,
  ShieldAlert,
  ShieldCheck,
  Star,
  TerminalSquare,
  Trash2,
  TriangleAlert,
  X,
} from "lucide-react";
import type { KubeCloudConnection, KubeResourceKind } from "../../lib/kube";
import { FEATURED_CRD_ECOSYSTEMS, type CrdEcosystemId } from "../../lib/kubeCrdEcosystem";
import type { KubeGroupLayout } from "../../lib/kubeWorkspace";
import type { ExperimentalFlags } from "../../lib/experimental";
import { matchK3sTunnelMeta } from "../../lib/k3sTunnels";
import { KubeClusterIcon } from "./KubernetesIcons";
import { kubeResourceViews } from "./KubernetesResourceTable";
import { workloadKinds } from "./KubernetesWorkloads";
import {
  clusterDisplayName,
  clusterKey,
  clusterLabel,
  clusterQualifier,
  clusterScope,
  clusterSource,
  fluxExtraGroups,
  resourceField,
  resourceGroups,
  views,
  type Cluster,
  type ClusterProbeState,
  type ClusterTool,
  type Favorite,
  type Resource,
} from "./kubePanelTypes";

export function KubeFavoriteButton({
  item,
  favorites,
  onToggle,
  compact = false,
}: {
  item: Cluster;
  favorites: Favorite[];
  onToggle: (item: Cluster) => void;
  compact?: boolean;
}) {
  const { t } = useI18n();
  const starred = favorites.some((entry) => entry.key === clusterKey(item));
  const label = clusterLabel(item);
  return (
    <button
      type="button"
      className={
        compact
          ? `inline-flex size-6 shrink-0 items-center justify-center rounded transition-colors hover:bg-white/[0.08] ${
              starred ? "text-warn" : "text-weak hover:text-neutral-100"
            }`
          : `toolbar-button shrink-0 ${starred ? "text-accent" : ""}`
      }
      aria-label={t("kube.nav.starClusterAria", { name: label })}
      aria-pressed={starred}
      title={starred ? t("kube.nav.unstarCluster") : t("kube.nav.starCluster")}
      onClick={() => onToggle(item)}
    >
      <Star size={compact ? 12 : 13} fill={starred ? "currentColor" : "none"} aria-hidden="true" />
    </button>
  );
}

const RESOURCE_LABEL_KEY: Partial<Record<KubeResourceKind, string>> = {
  nodes: "kube.nav.res.nodes",
  namespaces: "kube.nav.res.namespaces",
  events: "kube.nav.res.events",
  vulnerabilityReports: "kube.nav.res.vulnerabilityReports",
  customDefinitions: "kube.nav.res.customDefinitions",
  customInstances: "kube.nav.res.customInstances",
  helmReleases: "kube.nav.res.helmReleases",
  helmCharts: "kube.nav.res.helmCharts",
  argoRepositories: "kube.nav.res.argoRepositories",
  argoClusters: "kube.nav.res.argoClusters",
};

const GROUP_LABEL_KEY: Record<string, string> = {
  autoscaling: "kube.nav.group.autoscaling",
  config: "kube.nav.group.config",
  network: "kube.nav.group.network",
  storage: "kube.nav.group.storage",
  devices: "kube.nav.group.devices",
  rbac: "kube.nav.group.access",
  custom: "kube.nav.group.custom",
};

const FLUX_EXTRA_LABEL_KEY: Record<string, string> = {
  镜像自动化: "kube.nav.fluxImage",
  通知: "kube.nav.fluxNotify",
};

export interface KubeNavSidebarProps {
  cluster: Cluster | undefined;
  context: string;
  adding: boolean;
  busy: boolean;
  aksBusy: boolean;
  editing: boolean;
  navigationLocked: boolean;
  pending: string;
  layout: KubeGroupLayout<Resource>;
  orderedGroups: string[];
  navigationGroup: KubeGroupLayout<Resource>["groups"][number] | undefined;
  navigationGroupId: string;
  navigationKey: string;
  navigationResource: Resource;
  navigationUnavailable: boolean;
  navigationPaused: boolean;
  navigationLabel: string;
  needsContextRefresh: boolean;
  compactNavigationOpen: boolean;
  setCompactNavigationOpen: Dispatch<SetStateAction<boolean>>;
  clusterExpanded: boolean;
  setClusterExpanded: Dispatch<SetStateAction<boolean>>;
  clusterTool: ClusterTool;
  setClusterTool: Dispatch<SetStateAction<ClusterTool>>;
  workloadsOpen: boolean;
  setWorkloadsOpen: Dispatch<SetStateAction<boolean>>;
  resourceOpen: Partial<Record<(typeof resourceGroups)[number]["id"], boolean>>;
  setResourceOpen: Dispatch<SetStateAction<Partial<Record<(typeof resourceGroups)[number]["id"], boolean>>>>;
  experimental: ExperimentalFlags;
  allClusters: Cluster[];
  connectedClusters: Cluster[];
  shownClusters: Cluster[];
  localClusters: Cluster[];
  cloudClusters: Cluster[];
  clusterNameCounts: Map<string, number>;
  clusterProbes: Record<string, ClusterProbeState>;
  clusterSearch: string;
  setClusterSearch: (value: string) => void;
  favorites: Favorite[];
  offlineFavorites: string[];
  favoriteNotice: string;
  restoreNotice: string;
  handoffTargetCount: number;
  reviewingIncident: string | undefined;
  reconnectingK3s: boolean;
  currentEksRole: boolean;
  currentEksProfile: string | undefined;
  onHome: () => void;
  onSetAdding: (adding: boolean) => void;
  onOpenMultiCluster: () => void;
  onOpenKeyboardBar: () => void;
  onOpenTeamDirectory: () => void;
  onOpenIncidentInbox: (value: boolean | { id: string }) => void;
  onOpenHandoff: () => void;
  onProbeCluster: (item: Cluster) => void;
  onLoadContexts: () => void;
  onOpenCluster: (item: Cluster, reconnect?: boolean, target?: string) => void;
  onResumeContext: () => void;
  onNavigateResource: (next: Resource, preview?: boolean) => void;
  onResourceNavigation: (
    next: Resource,
  ) => Pick<ComponentProps<"button">, "onClick" | "onKeyDown" | "aria-keyshortcuts">;
  onToggleFavorite: (item: Cluster) => void;
  onSaveFavorites: (next: Favorite[]) => boolean;
  onReconnectK3s: (item: Cluster) => void;
  onSetEksRoleSession: (profile: string) => void;
  onSetCloudRemove: (cloud: KubeCloudConnection) => void;
  onRemoveCluster: (item: Cluster) => void;
  crdEcosystem?: CrdEcosystemId | "all";
  crdEcosystemCounts?: Partial<Record<CrdEcosystemId, number>>;
  onNavigateCrdEcosystem?: (eco: CrdEcosystemId | "all") => void;
}

export function KubeNavSidebar({
  cluster,
  context,
  adding,
  busy,
  aksBusy,
  editing,
  navigationLocked,
  pending,
  layout,
  orderedGroups,
  navigationGroup,
  navigationGroupId,
  navigationKey,
  navigationResource,
  navigationUnavailable,
  navigationPaused,
  navigationLabel,
  needsContextRefresh,
  compactNavigationOpen,
  setCompactNavigationOpen,
  clusterExpanded,
  setClusterExpanded,
  clusterTool,
  setClusterTool,
  workloadsOpen,
  setWorkloadsOpen,
  resourceOpen,
  setResourceOpen,
  experimental,
  allClusters,
  connectedClusters,
  shownClusters,
  localClusters,
  cloudClusters,
  clusterNameCounts,
  clusterProbes,
  clusterSearch,
  setClusterSearch,
  favorites,
  offlineFavorites,
  favoriteNotice,
  restoreNotice,
  handoffTargetCount,
  reviewingIncident,
  reconnectingK3s,
  currentEksRole,
  currentEksProfile,
  onHome,
  onSetAdding,
  onOpenMultiCluster,
  onOpenKeyboardBar,
  onOpenTeamDirectory,
  onOpenIncidentInbox,
  onOpenHandoff,
  onProbeCluster,
  onLoadContexts,
  onOpenCluster,
  onResumeContext,
  onNavigateResource,
  onResourceNavigation,
  onToggleFavorite,
  onSaveFavorites,
  onReconnectK3s,
  onSetEksRoleSession,
  onSetCloudRemove,
  onRemoveCluster,
  crdEcosystem = "all",
  crdEcosystemCounts,
  onNavigateCrdEcosystem,
}: KubeNavSidebarProps) {
  const { t } = useI18n();
  const installedExtensions = useInstalledExtensions();
  const extensionPages = useMemo(() => getExtensionPages(installedExtensions), [installedExtensions]);
  const [groupTick, setGroupTick] = useState(0);
  const [collapsedGroups, setCollapsedGroups] = useState<Record<string, boolean>>({});
  const [renamingKey, setRenamingKey] = useState<string | null>(null);
  const [renameDraft, setRenameDraft] = useState("");
  const renameCancelledRef = useRef(false);
  const [moreOpen, setMoreOpen] = useState(false);
  const moreMenuRef = useRef<HTMLDivElement>(null);

  function startRename(item: Cluster) {
    renameCancelledRef.current = false;
    setRenamingKey(clusterKey(item));
    setRenameDraft(clusterDisplayName(item));
  }

  function cancelRename() {
    renameCancelledRef.current = true;
    setRenamingKey(null);
    setRenameDraft("");
  }

  function commitRename(item: Cluster) {
    if (renameCancelledRef.current) {
      renameCancelledRef.current = false;
      return;
    }
    const key = clusterKey(item);
    if (renamingKey !== key) return;
    const trimmed = renameDraft.trim();
    saveClusterDisplayName(clusterScope(item, ""), trimmed === item.name ? "" : trimmed);
    setRenamingKey(null);
    setRenameDraft("");
  }
  useEffect(() => {
    if (!moreOpen) return;
    const onDown = (event: MouseEvent) => {
      if (moreMenuRef.current && !moreMenuRef.current.contains(event.target as Node)) {
        setMoreOpen(false);
      }
    };
    window.addEventListener("mousedown", onDown);
    return () => window.removeEventListener("mousedown", onDown);
  }, [moreOpen]);
  useEffect(() => {
    const bump = () => setGroupTick((v) => v + 1);
    window.addEventListener(KUBE_CLUSTER_PREFS_EVENT, bump);
    return () => window.removeEventListener(KUBE_CLUSTER_PREFS_EVENT, bump);
  }, []);
  const customClusterGroups = useMemo(() => {
    void groupTick;
    const named = new Map<string, Cluster[]>();
    const ungrouped: Cluster[] = [];
    for (const item of shownClusters) {
      const group = resolveClusterAppearance(clusterScope(item, ""), item.name).groupName.trim();
      if (group) {
        const list = named.get(group);
        if (list) list.push(item);
        else named.set(group, [item]);
      } else {
        ungrouped.push(item);
      }
    }
    if (named.size === 0) return null;
    const sections = Array.from(named.entries())
      .sort(([a], [b]) => a.localeCompare(b))
      .map(([name, items]) => ({ id: `grp:${name}`, name, items }));
    if (ungrouped.length > 0) {
      sections.push({
        id: "grp:__ungrouped",
        name: t("kube.sidebar.ungrouped"),
        items: ungrouped,
      });
    }
    return sections;
  }, [shownClusters, groupTick, t]);
  function renderResourceButton(id: KubeResourceKind, className = "") {
    const view = kubeResourceViews[id];
    const labelKey = RESOURCE_LABEL_KEY[id];
    const label = labelKey ? t(labelKey) : view.label;
    const active =
      !clusterTool &&
      (id === "customDefinitions"
        ? (navigationResource === "customDefinitions" && crdEcosystem === "all") ||
          navigationResource === "customInstances"
        : navigationResource === id);
    const navHandlers = onResourceNavigation(id);
    return (
      <button
        key={id}
        type="button"
        disabled={aksBusy || navigationLocked}
        title={label}
        aria-current={active ? "page" : undefined}
        className={`kube-tree-action ${className} ${active ? "bg-accent/10 text-accent" : ""}`}
        {...navHandlers}
        onClick={(event) => {
          if (id === "customDefinitions") onNavigateCrdEcosystem?.("all");
          navHandlers.onClick?.(event);
        }}
      >
        <view.icon size={14} aria-hidden="true" />
        <span className="truncate">{label}</span>
      </button>
    );
  }

  function renderCluster(item: Cluster) {
    const key = clusterKey(item);
    const active = key === navigationKey;
    const expanded = active && clusterExpanded && !navigationPaused;
    const displayName = clusterDisplayName(item);
    const renamed = displayName !== item.name;
    const ambiguous = (clusterNameCounts.get(displayName) ?? 0) > 1;
    const qualifier = ambiguous ? clusterQualifier(item) : undefined;
    const probe = clusterProbes[key];
    const overviewView = views[0];
    const appearance = resolveClusterAppearance(clusterScope(item, ""), displayName);
    const isRenaming = renamingKey === key;
    const titlePrefix = renamed
      ? `${displayName} (${item.name}) · ${clusterQualifier(item)}`
      : clusterLabel(item);
    const isFav = favorites.some((fav) => fav.key === key);
    return (
      <div key={key} className="min-w-0">
        <div
          data-kube-cluster-row={key}
          className={`group flex min-h-8 min-w-0 items-center rounded-sm transition-colors ${
            active ? "bg-raised font-medium text-neutral-100" : "text-weak hover:bg-raised/70"
          }`}
        >
          {isRenaming ? (
            <div className="flex min-h-8 min-w-0 flex-1 items-center gap-1 rounded-sm bg-raised px-1.5">
              <KubeClusterIcon
                size={14}
                className={`shrink-0 ${item.profile ? "text-neutral-300" : "text-accent"}`}
              />
              <input
                type="text"
                autoFocus
                maxLength={80}
                aria-label={t("kube.nav.renameClusterAria", { name: displayName })}
                placeholder={item.name}
                value={renameDraft}
                onFocus={(e) => e.currentTarget.select()}
                onChange={(e) => setRenameDraft(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === "Enter") {
                    e.preventDefault();
                    commitRename(item);
                  } else if (e.key === "Escape") {
                    e.preventDefault();
                    cancelRename();
                  }
                }}
                onBlur={() => commitRename(item)}
                className="min-w-0 flex-1 rounded border border-accent/60 bg-bg px-1.5 py-0.5 text-xs text-neutral-100 outline-none"
              />
            </div>
          ) : (
            <button
              type="button"
              aria-expanded={expanded}
              aria-label={qualifier ? `${displayName} · ${qualifier}` : displayName}
              disabled={aksBusy || navigationLocked}
              title={
                probe?.error
                  ? `${titlePrefix} · ${probe.error}`
                  : probe?.version
                    ? `${titlePrefix} · ${probe.version} (${probe.latencyMs}ms)`
                    : titlePrefix
              }
              onClick={() =>
                active && !navigationPaused
                  ? setClusterExpanded((open) => !open)
                  : onOpenCluster(item, navigationUnavailable && active, navigationGroupId)
              }
              onDoubleClick={(e) => {
                e.stopPropagation();
                startRename(item);
              }}
              className="flex min-h-8 min-w-0 flex-1 items-center gap-1.5 overflow-hidden px-1.5 text-left text-xs"
            >
              {expanded ? (
                <ChevronDown size={12} className="shrink-0" aria-hidden="true" />
              ) : (
                <ChevronRight size={12} className="shrink-0" aria-hidden="true" />
              )}
              {appearance.iconDataUrl ? (
                <img
                  src={appearance.iconDataUrl}
                  alt=""
                  aria-hidden="true"
                  className="size-4 shrink-0 rounded-sm object-cover ring-1 ring-white/15"
                />
              ) : (
                <span className="relative inline-flex shrink-0 items-center justify-center">
                  <KubeClusterIcon
                    size={15}
                    className={`shrink-0 ${item.profile ? "text-neutral-300" : "text-accent"}`}
                  />
                  {appearance.color && (
                    <span
                      aria-hidden="true"
                      className="absolute -bottom-0.5 -right-0.5 size-1.5 rounded-full ring-1 ring-sidebar"
                      style={{ backgroundColor: appearance.color }}
                    />
                  )}
                </span>
              )}
              {probe && (
                <i
                  aria-hidden="true"
                  className={`size-1.5 shrink-0 rounded-full ${probe.pending ? "bg-accent animate-pulse" : probe.reachable ? "bg-ok" : "bg-danger"}`}
                />
              )}
              <span className="min-w-0 flex-1 overflow-hidden py-1.5">
                <span className="block truncate">{displayName}</span>
                {(qualifier ||
                  item.cloud ||
                  item.profile ||
                  probe?.version ||
                  (probe && !probe.pending && !probe.reachable)) && (
                  <span className="block truncate text-[10px] font-normal text-weak" aria-hidden="true">
                    {probe?.version
                      ? `${probe.version} · ${probe.latencyMs}ms`
                      : probe && !probe.pending && !probe.reachable
                        ? t("kube.nav.offline")
                        : (qualifier ?? clusterSource(item))}
                  </span>
                )}
              </span>
            </button>
          )}
          {!isRenaming && isFav && (
            <Star
              size={11}
              aria-hidden="true"
              className="pointer-events-none mr-1.5 shrink-0 fill-warn text-warn group-hover:hidden group-focus-within:hidden"
            />
          )}
          {!isRenaming && (
            <div
              data-kube-cluster-actions={key}
              className="pointer-events-none flex max-w-0 shrink-0 items-center overflow-hidden opacity-0 transition-[max-width,opacity] duration-150 group-hover:pointer-events-auto group-hover:max-w-[104px] group-hover:pr-1 group-hover:opacity-100 group-focus-within:pointer-events-auto group-focus-within:max-w-[104px] group-focus-within:pr-1 group-focus-within:opacity-100"
            >
              <button
                type="button"
                className="inline-flex size-6 shrink-0 items-center justify-center rounded text-weak transition-colors hover:bg-white/[0.08] hover:text-neutral-100 disabled:opacity-40"
                disabled={aksBusy || editing}
                aria-label={t("kube.nav.renameClusterAria", { name: displayName })}
                title={t("kube.nav.renameCluster")}
                onClick={() => startRename(item)}
              >
                <Pencil size={12} aria-hidden="true" />
              </button>
              <button
                type="button"
                className="inline-flex size-6 shrink-0 items-center justify-center rounded text-weak transition-colors hover:bg-white/[0.08] hover:text-neutral-100 disabled:opacity-40"
                disabled={probe?.pending}
                aria-label={t("kube.nav.probeClusterAria", { name: clusterLabel(item) })}
                title={
                  probe?.version
                    ? t("kube.nav.reprobe", { version: probe.version, ms: probe.latencyMs })
                    : t("kube.nav.probeCluster")
                }
                onClick={() => onProbeCluster(item)}
              >
                <Activity size={12.5} aria-hidden="true" />
              </button>
              <KubeFavoriteButton item={item} favorites={favorites} onToggle={onToggleFavorite} compact />
              <button
                type="button"
                className="inline-flex size-6 shrink-0 items-center justify-center rounded text-weak transition-colors hover:bg-white/[0.08] hover:text-danger disabled:opacity-40"
                disabled={aksBusy || editing}
                aria-label={t("kube.nav.removeClusterAria", { name: clusterLabel(item) })}
                title={t("kube.nav.removeCluster")}
                onClick={() => onRemoveCluster(item)}
              >
                <Trash2 size={12} aria-hidden="true" />
              </button>
            </div>
          )}
        </div>
        {expanded && (
          <nav
            aria-label={t("kube.nav.workloads")}
            className="my-0.5 ml-3 grid grid-cols-2 gap-px border-l border-accent/40 pl-1 md:grid-cols-1"
          >
            <button
              type="button"
              disabled={aksBusy || navigationLocked}
              aria-current={!clusterTool && navigationResource === "overview" ? "page" : undefined}
              className={`kube-tree-action ${!clusterTool && navigationResource === "overview" ? "bg-accent/10 text-accent" : ""}`}
              {...onResourceNavigation("overview")}
            >
              <overviewView.icon size={14} aria-hidden="true" />
              {t("kube.nav.overview")}
            </button>
            <button
              type="button"
              disabled={aksBusy || navigationLocked}
              aria-current={!clusterTool && navigationResource === "cost" ? "page" : undefined}
              className={`kube-tree-action ${!clusterTool && navigationResource === "cost" ? "bg-accent/10 text-accent" : ""}`}
              {...onResourceNavigation("cost")}
            >
              <Coins size={14} aria-hidden="true" />
              {t("kube.overview.cost")}
            </button>
            <button
              type="button"
              disabled={aksBusy || navigationLocked}
              aria-pressed={clusterTool === "settings"}
              className={`kube-tree-action ${clusterTool === "settings" ? "bg-accent/10 text-accent" : ""}`}
              onClick={() => setClusterTool((cur) => (cur === "settings" ? null : "settings"))}
            >
              <Settings2 size={14} aria-hidden="true" />
              {t("kube.nav.clusterPrefs")}
            </button>
            <button
              type="button"
              disabled={aksBusy || navigationLocked}
              aria-pressed={clusterTool === "access"}
              className={`kube-tree-action ${clusterTool === "access" ? "bg-accent/10 text-accent" : ""}`}
              onClick={() => setClusterTool((cur) => (cur === "access" ? null : "access"))}
            >
              <Shield size={14} aria-hidden="true" />
              {t("kube.nav.accessCheck")}
            </button>
            <button
              type="button"
              disabled={aksBusy || navigationLocked}
              aria-pressed={clusterTool === "topology"}
              className={`kube-tree-action ${clusterTool === "topology" ? "bg-accent/10 text-accent" : ""}`}
              onClick={() => setClusterTool((cur) => (cur === "topology" ? null : "topology"))}
            >
              <Network size={14} aria-hidden="true" />
              {t("kube.nav.topology")}
            </button>
            <button
              type="button"
              disabled={aksBusy || navigationLocked}
              aria-pressed={clusterTool === "netpol"}
              className={`kube-tree-action ${clusterTool === "netpol" ? "bg-accent/10 text-accent" : ""}`}
              onClick={() => setClusterTool((cur) => (cur === "netpol" ? null : "netpol"))}
            >
              <ShieldCheck size={14} aria-hidden="true" />
              {t("netpolSim.navLabel")}
            </button>
            <button
              type="button"
              disabled={aksBusy || navigationLocked}
              aria-pressed={clusterTool === "addons"}
              className={`kube-tree-action ${clusterTool === "addons" ? "bg-accent/10 text-accent" : ""}`}
              onClick={() => setClusterTool((cur) => (cur === "addons" ? null : "addons"))}
            >
              <Package size={14} aria-hidden="true" />
              {t("artifactHub.navLabel")}
            </button>
            <button
              type="button"
              disabled={aksBusy || navigationLocked}
              aria-pressed={clusterTool === "health"}
              className={`kube-tree-action ${clusterTool === "health" ? "bg-accent/10 text-accent" : ""}`}
              onClick={() => setClusterTool((cur) => (cur === "health" ? null : "health"))}
            >
              <Activity size={14} aria-hidden="true" />
              {t("kube.nav.healthAudit")}
            </button>
            <button
              type="button"
              disabled={aksBusy || navigationLocked}
              aria-pressed={clusterTool === "security"}
              className={`kube-tree-action ${clusterTool === "security" ? "bg-accent/10 text-accent" : ""}`}
              onClick={() => setClusterTool((cur) => (cur === "security" ? null : "security"))}
            >
              <ShieldAlert size={14} aria-hidden="true" />
              {t("kube.security.nav")}
            </button>
            <button
              type="button"
              disabled={aksBusy || navigationLocked}
              aria-pressed={clusterTool === "applications"}
              className={`kube-tree-action ${clusterTool === "applications" ? "bg-accent/10 text-accent" : ""}`}
              onClick={() => setClusterTool((cur) => (cur === "applications" ? null : "applications"))}
            >
              <Boxes size={14} aria-hidden="true" />
              {t("kube.apps.nav")}
            </button>
            <button
              type="button"
              disabled={aksBusy || navigationLocked}
              aria-pressed={clusterTool === "share"}
              className={`kube-tree-action ${clusterTool === "share" ? "bg-accent/10 text-accent" : ""}`}
              onClick={() => setClusterTool((cur) => (cur === "share" ? null : "share"))}
            >
              <Share2 size={14} aria-hidden="true" />
              {t("kube.share.nav")}
            </button>
            {extensionPages.map(({ extensionId, extensionName, page }) => {
              const toolId: ClusterTool = `ext:${extensionId}:${page.id}`;
              return (
                <button
                  key={toolId}
                  type="button"
                  disabled={aksBusy || navigationLocked}
                  title={`${page.title} · ${extensionName}`}
                  aria-pressed={clusterTool === toolId}
                  className={`kube-tree-action ${clusterTool === toolId ? "bg-accent/10 text-accent" : ""}`}
                  onClick={() => setClusterTool((cur) => (cur === toolId ? null : toolId))}
                >
                  <Puzzle size={14} aria-hidden="true" />
                  <span className="truncate">{page.title}</span>
                </button>
              );
            })}
            {experimental.k8sMultiCluster && (
              <button
                type="button"
                disabled={aksBusy || navigationLocked}
                aria-pressed={clusterTool === "alerts"}
                className={`kube-tree-action ${clusterTool === "alerts" ? "bg-accent/10 text-accent" : ""}`}
                onClick={() => setClusterTool((cur) => (cur === "alerts" ? null : "alerts"))}
              >
                <TriangleAlert size={14} aria-hidden="true" />
                {t("kube.nav.alertCenter")}
              </button>
            )}
            {experimental.k8sMultiCluster && (
              <button
                type="button"
                disabled={aksBusy || navigationLocked}
                aria-pressed={clusterTool === "diff"}
                className={`kube-tree-action ${clusterTool === "diff" ? "bg-accent/10 text-accent" : ""}`}
                onClick={() => setClusterTool((cur) => (cur === "diff" ? null : "diff"))}
              >
                <Columns2 size={14} aria-hidden="true" />
                {t("kube.nav.clusterDiff")}
              </button>
            )}
            {(() => {
              const meta = matchK3sTunnelMeta(item.sourceId, item.source);
              return meta && meta.useTunnel !== false;
            })() && (
              <button
                type="button"
                disabled={reconnectingK3s || busy}
                className="kube-tree-action text-accent"
                onClick={() => onReconnectK3s(item)}
              >
                <Cable size={14} aria-hidden="true" />
                {reconnectingK3s ? t("kube.nav.reconnectingK3s") : t("kube.nav.reconnectK3s")}
              </button>
            )}
            {currentEksRole && currentEksProfile && (
              <button
                className="kube-tree-action"
                disabled={editing || aksBusy}
                onClick={() => onSetEksRoleSession(currentEksProfile)}
              >
                <Shield size={14} aria-hidden="true" />
                {t("kube.nav.verifyIam")}
              </button>
            )}
            {item.cloud && (
              <button
                className="kube-tree-action"
                disabled={busy}
                onClick={() => onSetCloudRemove(item.cloud!)}
              >
                <Trash2 size={14} />
                {t("kube.nav.removeCloud")}
              </button>
            )}
            {renderResourceButton("nodes")}
            <button
              type="button"
              className="kube-tree-action hidden md:flex"
              aria-expanded={workloadsOpen}
              onClick={() => setWorkloadsOpen((open) => !open)}
            >
              {workloadsOpen ? (
                <ChevronDown size={12} aria-hidden="true" />
              ) : (
                <ChevronRight size={12} aria-hidden="true" />
              )}
              <Boxes size={14} aria-hidden="true" />
              {t("kube.nav.workloads")}
            </button>
            {views
              .filter((view) => view.id === "workloads" || view.id === "pods" || view.id === "deployments")
              .map(({ id, label, icon: Icon }) => (
                <button
                  key={id}
                  type="button"
                  disabled={aksBusy || navigationLocked}
                  aria-current={!clusterTool && navigationResource === id ? "page" : undefined}
                  className={`kube-tree-action md:pl-6 ${workloadsOpen ? "" : "md:hidden"} ${!clusterTool && navigationResource === id ? "bg-accent/10 text-accent" : ""}`}
                  {...onResourceNavigation(id)}
                >
                  <Icon size={14} aria-hidden="true" />
                  <span className="truncate">
                    {id === "workloads" ? t("kube.nav.workloadsOverview") : label}
                  </span>
                </button>
              ))}
            {workloadsOpen && workloadKinds.map((kind) => renderResourceButton(kind, "md:pl-6"))}
            {resourceGroups
              .filter((g) => experimental.k8sGitOps || g.id !== "gitops")
              .map(({ id, label, icon: Icon, children }) => (
                <div key={id} className="col-span-full min-w-0">
                  <button
                    type="button"
                    className="kube-tree-action"
                    aria-expanded={!!resourceOpen[id]}
                    onClick={() => setResourceOpen((previous) => ({ ...previous, [id]: !previous[id] }))}
                  >
                    {resourceOpen[id] ? (
                      <ChevronDown size={12} aria-hidden="true" />
                    ) : (
                      <ChevronRight size={12} aria-hidden="true" />
                    )}
                    <Icon size={14} aria-hidden="true" />
                    {GROUP_LABEL_KEY[id] ? t(GROUP_LABEL_KEY[id]) : label}
                  </button>
                  {resourceOpen[id] && (
                    <div className="ml-3 grid grid-cols-2 border-l border-edge pl-1 md:grid-cols-1">
                      {(id === "autoscaling" || id === "devices") && (
                        <button
                          type="button"
                          className="kube-tree-action"
                          disabled={aksBusy || navigationLocked}
                          aria-current={
                            navigationResource ===
                            (id === "autoscaling" ? "autoscalingOverview" : "devicesOverview")
                              ? "page"
                              : undefined
                          }
                          {...onResourceNavigation(
                            id === "autoscaling" ? "autoscalingOverview" : "devicesOverview",
                          )}
                        >
                          {id === "autoscaling" ? t("kube.overview.autoscaling") : t("kube.overview.devices")}
                        </button>
                      )}
                      {id === "gitops" && (
                        <>
                          <button
                            type="button"
                            className="kube-tree-action"
                            disabled={aksBusy || navigationLocked}
                            aria-current={navigationResource === "argoOverview" ? "page" : undefined}
                            {...onResourceNavigation("argoOverview")}
                          >
                            <LayoutDashboard size={14} aria-hidden="true" />
                            {t("kube.nav.argoOverview")}
                          </button>
                          <button
                            type="button"
                            className="kube-tree-action"
                            disabled={aksBusy || navigationLocked}
                            aria-current={navigationResource === "fluxOverview" ? "page" : undefined}
                            {...onResourceNavigation("fluxOverview")}
                          >
                            <GitBranch size={14} aria-hidden="true" />
                            {t("kube.nav.fluxOverview")}
                          </button>
                        </>
                      )}
                      {children
                        .filter(
                          (child) =>
                            experimental.k8sGitOps ||
                            ![
                              "gatewayClasses",
                              "gateways",
                              "httpRoutes",
                              "grpcRoutes",
                              "tcpRoutes",
                              "udpRoutes",
                              "tlsRoutes",
                              "listenerSets",
                              "referenceGrants",
                              "backendTlsPolicies",
                            ].includes(child),
                        )
                        .map((child) => renderResourceButton(child))}
                      {id === "gitops" &&
                        fluxExtraGroups.map((group) => (
                          <details
                            key={group.label}
                            className="col-span-full min-w-0"
                            open={group.kinds.some((kind) => kind === navigationResource) || undefined}
                          >
                            <summary className="cursor-pointer px-1.5 py-1.5 text-xs text-weak">
                              {FLUX_EXTRA_LABEL_KEY[group.label]
                                ? t(FLUX_EXTRA_LABEL_KEY[group.label])
                                : group.label}
                            </summary>
                            <div className="ml-2 grid grid-cols-2 border-l border-edge pl-1 md:grid-cols-1">
                              {group.kinds.map((kind) => renderResourceButton(kind))}
                            </div>
                          </details>
                        ))}
                      {id === "network" && (
                        <button
                          className="kube-tree-action"
                          disabled={aksBusy || navigationLocked}
                          aria-current={navigationResource === "forwards" ? "page" : undefined}
                          {...onResourceNavigation("forwards")}
                        >
                          <Cable size={14} />
                          {t("kube.nav.portForwards")}
                        </button>
                      )}
                      {id === "rbac" && (
                        <button
                          type="button"
                          className={`kube-tree-action ${clusterTool === "rbac" ? "bg-accent/10 text-accent" : ""}`}
                          disabled={aksBusy || navigationLocked}
                          aria-pressed={clusterTool === "rbac"}
                          onClick={() => setClusterTool((cur) => (cur === "rbac" ? null : "rbac"))}
                        >
                          <Shield size={14} aria-hidden="true" />
                          {t("kube.nav.rbacMatrix")}
                        </button>
                      )}
                      {id === "custom" && (
                        <>
                          {!experimental.k8sGitOps && (
                            <div className="col-span-full mt-1 border-t border-edge/60 pt-1">
                              <span className="block px-1.5 py-0.5 text-[10px] font-medium text-weak">
                                Gateway API
                              </span>
                              <button
                                type="button"
                                disabled={aksBusy || navigationLocked}
                                aria-label="Gateway API · Gateways"
                                title="Gateways (Gateway API)"
                                aria-current={
                                  !clusterTool && navigationResource === "gateways" ? "page" : undefined
                                }
                                className={`kube-tree-action ${!clusterTool && navigationResource === "gateways" ? "bg-accent/10 text-accent" : ""}`}
                                {...onResourceNavigation("gateways")}
                              >
                                <Network size={14} aria-hidden="true" />
                                <span className="truncate">Gateways</span>
                              </button>
                              <button
                                type="button"
                                disabled={aksBusy || navigationLocked}
                                aria-label="Gateway API · HTTPRoutes"
                                title="HTTPRoutes (Gateway API)"
                                aria-current={
                                  !clusterTool && navigationResource === "httpRoutes" ? "page" : undefined
                                }
                                className={`kube-tree-action ${!clusterTool && navigationResource === "httpRoutes" ? "bg-accent/10 text-accent" : ""}`}
                                {...onResourceNavigation("httpRoutes")}
                              >
                                <Network size={14} aria-hidden="true" />
                                <span className="truncate">HTTPRoutes</span>
                              </button>
                            </div>
                          )}
                          <div className="col-span-full mt-1 border-t border-edge/60 pt-1">
                            <span className="flex items-center justify-between px-1.5 py-0.5 text-[10px] font-medium text-weak">
                              <span>{t("kube.nav.crdEcosystem")}</span>
                              {crdEcosystemCounts && (
                                <span className="font-mono text-[9px] text-neutral-500">
                                  {
                                    FEATURED_CRD_ECOSYSTEMS.filter((e) => (crdEcosystemCounts[e.id] ?? 0) > 0)
                                      .length
                                  }
                                  /{FEATURED_CRD_ECOSYSTEMS.length}
                                </span>
                              )}
                            </span>
                            {[...FEATURED_CRD_ECOSYSTEMS]
                              .sort((a, b) => {
                                if (!crdEcosystemCounts) return 0;
                                const ca = crdEcosystemCounts[a.id] ?? 0;
                                const cb = crdEcosystemCounts[b.id] ?? 0;
                                if (ca > 0 !== cb > 0) return cb > 0 ? 1 : -1;
                                return cb - ca;
                              })
                              .map((eco) => {
                                const ecoActive =
                                  !clusterTool &&
                                  navigationResource === "customDefinitions" &&
                                  crdEcosystem === eco.id;
                                const count = crdEcosystemCounts?.[eco.id];
                                const emptyKnown = crdEcosystemCounts !== undefined && count === 0;
                                return (
                                  <button
                                    key={eco.id}
                                    type="button"
                                    disabled={aksBusy || navigationLocked}
                                    aria-label={`${eco.label} CRD`}
                                    title={`${eco.label} (${eco.groups.join(", ")})`}
                                    aria-current={ecoActive ? "page" : undefined}
                                    className={`kube-tree-action ${ecoActive ? "bg-accent/10 text-accent" : ""} ${
                                      emptyKnown && !ecoActive ? "opacity-45 hover:opacity-80" : ""
                                    }`}
                                    onClick={() => {
                                      if (onNavigateCrdEcosystem) {
                                        onNavigateCrdEcosystem(eco.id);
                                      } else {
                                        onNavigateResource("customDefinitions", true);
                                      }
                                    }}
                                  >
                                    <Layers3 size={14} aria-hidden="true" />
                                    <span className="min-w-0 flex-1 truncate">{eco.label}</span>
                                    {count !== undefined && count > 0 && (
                                      <span className="shrink-0 rounded bg-raised px-1 py-0.5 font-mono text-[10px] text-neutral-300 tabular-nums">
                                        {count}
                                      </span>
                                    )}
                                  </button>
                                );
                              })}
                          </div>
                        </>
                      )}
                    </div>
                  )}
                </div>
              ))}
            {renderResourceButton("namespaces")}
            {renderResourceButton("events")}
            {renderResourceButton("vulnerabilityReports")}
          </nav>
        )}
      </div>
    );
  }

  return (
    <aside
      aria-label={t("kube.nav.ariaLabel")}
      className="flex max-h-[39vh] min-h-0 shrink-0 flex-col overflow-hidden border-b border-edge bg-sidebar md:max-h-none md:w-[190px] lg:w-[208px] xl:w-[224px] md:border-b-0 md:border-r"
    >
      <header className="flex h-9 min-w-0 shrink-0 items-center gap-1 border-b border-edge px-1.5">
        <h2 id="kube-heading" className="sr-only">
          {t("kube.nav.ariaLabel")}
        </h2>
        <button
          type="button"
          className="toolbar-button shrink-0 px-1.5"
          aria-pressed={navigationGroupId === "primary" && !cluster && !adding}
          disabled={aksBusy || editing}
          onClick={onHome}
        >
          <Home size={14} aria-hidden="true" />
          {t("kube.nav.clusters")}
        </button>
        {navigationKey && (
          <button
            type="button"
            className="toolbar-button kube-compact-nav-toggle min-w-0"
            aria-label={compactNavigationOpen ? t("kube.nav.collapse") : t("kube.nav.expand")}
            aria-expanded={compactNavigationOpen}
            aria-controls="kube-cluster-tree"
            title={navigationLabel}
            onClick={() => setCompactNavigationOpen((open) => !open)}
          >
            <span className="min-w-0 truncate">{navigationLabel}</span>
            {compactNavigationOpen ? (
              <ChevronDown size={14} className="shrink-0" aria-hidden="true" />
            ) : (
              <ChevronRight size={14} className="shrink-0" aria-hidden="true" />
            )}
          </button>
        )}
        <div className="ml-auto flex shrink-0 items-center gap-0.5">
          {experimental.k8sMultiCluster && (
            <button
              type="button"
              className="toolbar-button"
              title={t("kube.nav.multiCluster")}
              aria-label={t("kube.nav.multiCluster")}
              disabled={busy || editing}
              onClick={onOpenMultiCluster}
            >
              <Layers3 size={14} aria-hidden="true" />
            </button>
          )}
          <button
            type="button"
            className="toolbar-button"
            title={t("kube.nav.reloadSources")}
            aria-label={t("kube.nav.reloadSources")}
            disabled={busy}
            onClick={onLoadContexts}
          >
            <RefreshCw size={14} aria-hidden="true" />
          </button>
          <button
            type="button"
            className="toolbar-button"
            title={t("kube.nav.addCluster")}
            aria-label={t("kube.nav.addCluster")}
            disabled={aksBusy || editing}
            onClick={() => {
              onHome();
              onSetAdding(true);
            }}
          >
            <Plus size={15} aria-hidden="true" />
          </button>
          <div ref={moreMenuRef} className="relative">
            <button
              type="button"
              className="toolbar-button"
              title={t("kube.sidebar.moreTools")}
              aria-label={t("kube.sidebar.moreTools")}
              aria-expanded={moreOpen}
              onClick={() => setMoreOpen((v) => !v)}
            >
              <MoreHorizontal size={14} aria-hidden="true" />
            </button>
            {moreOpen && (
              <div
                role="menu"
                className="absolute right-0 top-full z-40 mt-1 w-44 rounded-lg border border-edge bg-panel p-1 text-xs shadow-xl"
              >
                <button
                  type="button"
                  role="menuitem"
                  disabled={!context || editing}
                  onClick={() => {
                    setMoreOpen(false);
                    onOpenKeyboardBar();
                  }}
                  className="flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-left text-neutral-200 hover:bg-raised disabled:opacity-40"
                >
                  <TerminalSquare size={13} className="shrink-0 text-weak" aria-hidden="true" />
                  <span className="truncate">{t("kube.nav.keyboardJump")}</span>
                </button>
                <button
                  type="button"
                  role="menuitem"
                  disabled={busy || !connectedClusters.length}
                  onClick={() => {
                    setMoreOpen(false);
                    connectedClusters.forEach((item) => onProbeCluster(item));
                  }}
                  className="flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-left text-neutral-200 hover:bg-raised disabled:opacity-40"
                >
                  <Activity size={13} className="shrink-0 text-weak" aria-hidden="true" />
                  <span className="truncate">{t("kube.nav.probeAll")}</span>
                </button>
                {experimental.k8sCollaboration && (
                  <>
                    <button
                      type="button"
                      role="menuitem"
                      disabled={busy || editing}
                      onClick={() => {
                        setMoreOpen(false);
                        onOpenTeamDirectory();
                      }}
                      className="flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-left text-neutral-200 hover:bg-raised disabled:opacity-40"
                    >
                      <Network size={13} className="shrink-0 text-weak" aria-hidden="true" />
                      <span className="truncate">{t("kube.nav.teamDirectory")}</span>
                    </button>
                    <button
                      type="button"
                      role="menuitem"
                      disabled={busy || editing}
                      onClick={() => {
                        setMoreOpen(false);
                        onOpenIncidentInbox(true);
                      }}
                      className="flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-left text-neutral-200 hover:bg-raised disabled:opacity-40"
                    >
                      <FileClock size={13} className="shrink-0 text-weak" aria-hidden="true" />
                      <span className="truncate">{t("kube.nav.teamHandoff")}</span>
                    </button>
                  </>
                )}
              </div>
            )}
          </div>
        </div>
      </header>
      {!!layout.groups.length && (
        <p
          className="border-b border-edge px-3 py-1 text-[11px] text-accent"
          aria-live="polite"
          aria-label={t("kube.nav.targetGroup")}
        >
          {t("kube.nav.navigateTo")}
          {navigationGroupId === "primary"
            ? t("kube.nav.primaryGroup")
            : t("kube.nav.groupN", { n: orderedGroups.indexOf(navigationGroupId) + 1 })}
        </p>
      )}
      {(handoffTargetCount > 0 || reviewingIncident) && (
        <div className="flex flex-wrap items-center gap-1 border-b border-edge px-2 py-1">
          {handoffTargetCount > 0 && (
            <button
              type="button"
              className="toolbar-button"
              aria-label={t("kube.nav.publishHandoff")}
              disabled={busy || editing}
              onClick={onOpenHandoff}
            >
              <FileCode size={14} aria-hidden="true" />
              {t("kube.nav.handoffDraft", { count: handoffTargetCount })}
            </button>
          )}
          {reviewingIncident && (
            <button
              type="button"
              className="toolbar-button"
              disabled={busy || editing}
              onClick={() => onOpenIncidentInbox({ id: reviewingIncident })}
            >
              <FileClock size={14} aria-hidden="true" />
              {t("kube.nav.continueReview")}
            </button>
          )}
        </div>
      )}
      {(connectedClusters.length > 0 || Boolean(clusterSearch)) && (
        <label
          className={`relative mx-2 my-2 items-center md:mb-0 md:flex ${!navigationKey && !adding ? "flex" : "hidden"}`}
        >
          <Search size={13} className="pointer-events-none absolute left-2.5 text-weak" aria-hidden="true" />
          <input
            aria-label={t("kube.nav.searchClusters")}
            type="search"
            className={`${resourceField} w-full pl-8`}
            placeholder={t("kube.nav.searchClusters")}
            value={clusterSearch}
            onChange={(e) => setClusterSearch(e.target.value)}
          />
        </label>
      )}
      <div className="min-h-0 overflow-y-auto">
        {!!favorites.length && (
          <div role="group" aria-label={t("kube.nav.favorites")} className="border-b border-edge px-2 py-2">
            <p className="px-1.5 pb-1 text-[11px] font-medium text-weak">{t("kube.nav.favorites")}</p>
            {favorites.map((favorite) => {
              const item = allClusters.find((candidate) => clusterKey(candidate) === favorite.key);
              const notice = !item
                ? pending
                  ? t("kube.nav.loadingSource")
                  : t("kube.nav.sourceMissing")
                : favorite.connectionId !== item.connectionId
                  ? t("kube.nav.connChanged")
                  : offlineFavorites.includes(favorite.key)
                    ? t("kube.nav.lastConnFailed")
                    : "";
              const label = item ? clusterLabel(item) : favorite.label;
              return (
                <div key={favorite.key} className="flex min-w-0 items-center gap-0.5">
                  <button
                    type="button"
                    className="kube-tree-action min-w-0 flex-1 overflow-hidden"
                    aria-label={`${t("kube.nav.openFavoriteAria", { name: label })}${notice ? ` · ${notice}` : ""}`}
                    title={label}
                    aria-current={navigationKey === favorite.key ? "true" : undefined}
                    disabled={!item || aksBusy}
                    onClick={() => {
                      if (!item) return;
                      if (navigationGroup || navigationKey !== favorite.key || navigationPaused)
                        onOpenCluster(
                          item,
                          navigationUnavailable && navigationKey === favorite.key,
                          navigationGroupId,
                        );
                      else if (needsContextRefresh) onResumeContext();
                      else if (offlineFavorites.includes(favorite.key)) onNavigateResource("overview");
                    }}
                  >
                    <Star size={13} className="shrink-0 text-accent" aria-hidden="true" />
                    <span className="min-w-0 flex-1 overflow-hidden py-1">
                      <span className="block truncate">{label}</span>
                      {notice && <span className="block truncate text-[10px] text-warn">{notice}</span>}
                    </span>
                  </button>
                  <button
                    type="button"
                    className="toolbar-button shrink-0"
                    aria-label={t("kube.nav.unstarClusterAria", { name: label })}
                    title={t("kube.nav.unstarCluster")}
                    onClick={() => onSaveFavorites(favorites.filter((entry) => entry.key !== favorite.key))}
                  >
                    <X size={13} aria-hidden="true" />
                  </button>
                </div>
              );
            })}
          </div>
        )}
        {(favoriteNotice || restoreNotice) && (
          <p role="alert" className="px-2 py-1 text-xs text-warn">
            {favoriteNotice || restoreNotice}
          </p>
        )}
        <div
          id="kube-cluster-tree"
          className={`px-2 py-2 ${!navigationKey || !compactNavigationOpen ? "max-md:hidden" : ""}`}
        >
          {customClusterGroups ? (
            <div className="space-y-2">
              {customClusterGroups.map((group) => {
                const collapsed = Boolean(collapsedGroups[group.id]);
                return (
                  <div key={group.id} role="group" aria-label={group.name}>
                    <button
                      type="button"
                      aria-expanded={!collapsed}
                      className="flex w-full items-center gap-1 rounded px-1.5 py-1 text-left text-[11px] font-medium text-weak hover:bg-raised hover:text-neutral-200"
                      onClick={() => setCollapsedGroups((prev) => ({ ...prev, [group.id]: !prev[group.id] }))}
                    >
                      {collapsed ? (
                        <ChevronRight size={12} className="shrink-0" aria-hidden="true" />
                      ) : (
                        <ChevronDown size={12} className="shrink-0" aria-hidden="true" />
                      )}
                      <span className="min-w-0 flex-1 truncate">{group.name}</span>
                      <span className="font-mono text-[10px] text-neutral-500 tabular-nums">
                        {group.items.length}
                      </span>
                    </button>
                    {!collapsed && <div className="mt-0.5">{group.items.map(renderCluster)}</div>}
                  </div>
                );
              })}
            </div>
          ) : (
            <>
              {!!localClusters.length && (
                <div role="group" aria-label={t("kube.nav.localKubeconfig")}>
                  {!!cloudClusters.length && (
                    <p className="px-1.5 pb-1 text-[11px] font-medium text-weak">
                      {t("kube.nav.localKubeconfig")}
                    </p>
                  )}
                  {localClusters.map(renderCluster)}
                </div>
              )}
              {!!cloudClusters.length && (
                <div
                  role="group"
                  aria-label={t("kube.nav.cloudClusters")}
                  className={localClusters.length ? "mt-2 border-t border-edge pt-2" : undefined}
                >
                  <p className="px-1.5 pb-1 text-[11px] font-medium text-weak">
                    {t("kube.nav.cloudClusters")}
                  </p>
                  {cloudClusters.map(renderCluster)}
                </div>
              )}
            </>
          )}
          {!pending && !shownClusters.length && (
            <p className="px-2 py-1.5 text-xs text-weak">
              {connectedClusters.length ? t("kube.nav.noMatchingClusters") : t("kube.nav.noClustersYet")}
            </p>
          )}
        </div>
      </div>
    </aside>
  );
}
