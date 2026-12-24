import {
  Fragment,
  lazy,
  Suspense,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type ComponentProps,
  type CSSProperties,
} from "react";
import { useStore } from "zustand";
import { ipc } from "../../lib/ipc";
import { useI18n } from "../../lib/i18n";
import {
  consumePendingKubeMcpAction,
  MCP_UI_ACTION_DOM_EVENT,
  type McpUiActionEvent,
} from "../settings/McpUiBridgeListener";
import { kubeNamespacePages } from "../../lib/kube";
import type { KubeDeployment, KubeResourceRow, KubeScope } from "../../lib/kube";
import { kubeGroupOrder, type ResourceTarget, type RolloutTracking } from "../../lib/kubeWorkspace";
import { useExperimentalFeatures } from "../../lib/experimental";
import type { CrdEcosystemId } from "../../lib/kubeCrdEcosystem";
import { useKubeSearch } from "../../lib/kubeResourceSearch";
import { useEksRoleProfile } from "./KubernetesEksRoleSession";
import { KubernetesFluxOwner, useKubernetesFluxOwners, type FluxOwnerWorkload } from "./KubernetesFluxOwner";
import { KubernetesGroupResize } from "./KubernetesGroupResize";
import { deploymentNeedsAttention } from "./KubernetesOverview";
import { podStats } from "../../lib/kube";
import { isKubeResource, kubeResourceViews } from "./KubernetesResourceTable";
import { useSharedLogTime } from "./KubernetesSharedLogTime";
import { KubernetesToolPort, workspaceToolId } from "./KubernetesToolWorkspace";
import { useDockResize } from "../useDockResize";
import { KubeClusterCatalog } from "./KubeClusterCatalog";
import { KubeClusterToolsView } from "./KubeClusterToolsView";
import { KubeConnectionBanner } from "./KubeConnectionBanner";
import { KubeHotbar } from "./KubeHotbar";
import {
  consumePendingKubePaletteAction,
  KUBE_PALETTE_ACTION_EVENT,
  publishKubePaletteSnapshot,
  type KubePaletteAction,
} from "../../lib/kubePaletteBridge";
import {
  CONCH_DEEP_LINK_EVENT,
  consumePendingConchDeepLink,
  mapDeepLinkTypeToKubeView,
  type ConchDeepLinkTarget,
} from "../../lib/deepLinks";
import {
  canGoBack,
  canGoForward,
  createNavHistory,
  pushNavHistory,
  stepNavBack,
  stepNavForward,
  type KubeNavEntry,
} from "../../lib/kubeNavHistory";
import { workspaceToolsIpc } from "../../lib/workspaceToolsIpc";
import { KubernetesQuickJumpModal } from "./KubernetesQuickJumpModal";
import { KubeNavSidebar } from "./KubeNavSidebar";
import { KubeResourceTableView } from "./KubeResourceTableView";
import { KubeScopeToolbar, KubeTabBar } from "./KubeTabBar";
import { KubePodDrawer, KubeWorkloadsTables } from "./KubeWorkloadsTables";

const KubeDialogs = lazy(() => import("./KubeDialogs").then((m) => ({ default: m.KubeDialogs })));
const KubeToolDockBar = lazy(() => import("./KubeToolDockBar").then((m) => ({ default: m.KubeToolDockBar })));
import { createKubePanelInstance, KubePanelProvider, type KubePanelHookContext } from "./kubePanelStore";
import { useKubeClusterActions } from "./useKubeClusterActions";
import { useKubeEffects } from "./useKubeEffects";
import { useKubeGroups } from "./useKubeGroups";
import { useKubeHiddenClusters } from "./useKubeHiddenClusters";
import { useKubeIncidentsAndWindows } from "./useKubeIncidentsAndWindows";
import { useKubeTabs } from "./useKubeTabs";
import { getCachedCrdEcosystemCounts, useKubeWatchAndLoad } from "./useKubeWatchAndLoad";
import { summarizeCrdEcosystems } from "../../lib/kubeCrdEcosystem";
import { KUBE_CLUSTER_PREFS_EVENT } from "../../lib/kubeClusterPrefs";
import {
  aksContext,
  canBatchPod,
  classifyMissingKubeExtension,
  cloudContext,
  clusterDisplayName,
  clusterKey,
  clusterLabel,
  clusterQualifier,
  clusterScope,
  deploymentSearchFields,
  podSearchFields,
  sameConnection,
  teamClusterKey,
  views,
  type Cluster,
  type Dock,
  type KubernetesPanelProps,
  type Resource,
} from "./kubePanelTypes";

export function KubernetesPanel(rawProps: KubernetesPanelProps = {}) {
  const {
    pane,
    onClosePane,
    onEditingChange,
    groupDrag,
    groupId = "primary",
    groupOrder,
    groupHandles,
    groupLocked,
    sharedTools,
    windowSnapshot,
    incoming,
    inheritedLogTime,
    onTrackInParent,
    onCrdEcosystemChange,
    visible = true,
  } = rawProps;
  const props = { ...rawProps, groupId, visible };

  const detached = windowSnapshot !== undefined;
  const [instance] = useState(() => createKubePanelInstance({ pane, windowSnapshot, sharedTools, groupId }));
  const { store, runtime } = instance;
  const state = useStore(store);

  const {
    localInventory,
    setLocal,
    clouds,
    setClouds,
    cloudConnecting,
    setCloudConnecting,
    cloudRemove,
    setCloudRemove,
    profiles,
    setProfiles,
    cluster,
    eksRoleSession,
    setEksRoleSession,
    workloadsOpen,
    setWorkloadsOpen,
    resourceOpen,
    setResourceOpen,
    connecting,
    setConnecting,
    k3sImporting,
    setK3sImporting,
    adding,
    setAdding,
    unlink,
    setUnlink,
    aksBusy,
    setAksBusy,
    remove,
    setRemove,
    namespaceSet,
    setNamespaceSet,
    live,
    setLive,
    namespace,
    setNamespace,
    namespaces,
    namespaceError,
    setNamespaceRevision,
    watchSnapshot,
    clusterSearch,
    setClusterSearch,
    paletteOpen,
    setPaletteOpen,
    favorites,
    clusterTool,
    setClusterTool,
    reconnectingK3s,
    clusterProbes,
    favoriteNotice,
    setFavoriteNotice,
    replaceFavorite,
    setReplaceFavorite,
    offlineFavorites,
    clusterExpanded,
    setClusterExpanded,
    compactNavigationOpen,
    setCompactNavigationOpen,
    overview,
    pods,
    setPods,
    deployments,
    setDeployments,
    resourceRows,
    setResourceRows,
    resource,
    crdEcosystem,
    setCrdEcosystemState,
    groupCrdEcosystems,
    setGroupCrdEcosystems,
    keyboardBar,
    setKeyboardBar,
    multiClusterOpen,
    setMultiClusterOpen,
    owner,
    workloadRefresh,
    setWorkloadRefresh,
    serviceForward,
    setServiceForward,
    query,
    setQuery,
    searchMode,
    attentionOnly,
    setAttentionOnly,
    checked,
    setChecked,
    batch,
    setBatch,
    podBatch,
    setPodBatch,
    argoBatch,
    setArgoBatch,
    selected,
    setSelected,
    yaml,
    setYaml,
    importLogQuery,
    setImportLogQuery,
    sharedLogDestination,
    setSharedLogDestination,
    handoff,
    setHandoff,
    handoffTargets,
    setHandoffTargets,
    handoffLog,
    setHandoffLog,
    incidentInbox,
    setIncidentInbox,
    reviewingIncident,
    rolloutReview,
    setRolloutReview,
    logComparison,
    setLogComparison,
    teamDirectory,
    setTeamDirectory,
    createResource,
    setCreateResource,
    routeGrantRevision,
    setRouteGrantRevision,
    groupLocks,
    setGroupLocks,
    toolTabs,
    setToolTabs,
    tabs,
    tabId,
    rolloutTracking,
    setRolloutTracking,
    restoreNotice,
    restoreProblem,
    setRestoreProblem,
    openingWindow,
    returningWindow,
    inventoryReady,
    layout,
    setLayout,
    retiredGroups,
    focusedGroup,
    relatedPod,
    setRelatedPod,
    podRequest,
    setPodRequest,
    pending,
    setPending,
    error,
    setError,
    missingContextKey,
    setSearch,
    clearSelection,
    selectPod,
  } = state;
  const { docks, active: dockActive, pinned: dockPinned, compactOpen } = toolTabs;
  const {
    localTools,
    rememberedNamespaces,
    panelRoot,
    workspace,
    drawerMount,
    latestDocks,
    toolPanel,
    activeDockButton,
    focusSharedDock,
    logViews,
    movedTerminals,
    nodeViews,
    savedClusters,
    groupClusters,
    localDrag,
    localGroups,
    requestId,
    inventoryRevision,
    latestTeamClusters,
    bus,
  } = runtime;

  const toolWorkspace = sharedTools ?? localTools;
  const toolState = useStore(toolWorkspace);
  const mainTool = toolState.active[groupId];
  const mainTools = toolState.tools.filter((tool) => tool.target === groupId);
  function showResources() {
    setClusterTool(null);
    toolWorkspace.setState((prev) => ({ active: { ...prev.active, [groupId]: "" } }));
  }

  const localLogTime = useSharedLogTime(!pane);
  const sharedLogTime = inheritedLogTime ?? localLogTime;
  const local = pane ? pane.inventory : localInventory;
  const setCrdEcosystem = (eco: CrdEcosystemId | "all") => {
    setCrdEcosystemState(eco);
    onCrdEcosystemChange?.(eco);
  };
  const [experimental] = useExperimentalFeatures();
  const splitEditing = Object.values(groupLocks).some(Boolean);
  const editing =
    !!yaml ||
    !!createResource ||
    !!argoBatch ||
    !!podBatch ||
    handoff ||
    !!handoffLog ||
    !!incidentInbox ||
    teamDirectory ||
    importLogQuery ||
    splitEditing;
  const choosingSharedLog =
    sharedLogDestination !== undefined && sharedLogDestination === sharedLogTime.time?.id;
  const navigationLocked =
    editing || choosingSharedLog || !!(batch || replaceFavorite || unlink || cloudRemove || remove);
  useLayoutEffect(() => {
    onEditingChange?.(navigationLocked);
  }, [navigationLocked, onEditingChange]);

  useLayoutEffect(() => {
    if (mainTool)
      setToolTabs((previous) => (previous.compactOpen ? { ...previous, compactOpen: false } : previous));
  }, [mainTool]);
  latestDocks.current = docks;
  const toolResize = useDockResize(toolPanel, visible && docks.length > 0, false, {
    key: "conch.kube.tool-dock-ratio",
    label: "调整 Kubernetes 日志工具区高度",
  });
  useLayoutEffect(() => {
    if (focusSharedDock.current !== dockActive || !activeDockButton.current) return;
    focusSharedDock.current = undefined;
    activeDockButton.current?.focus({ preventScroll: true });
  });
  const navigationGroup = layout.groups.find((group) => group.id === focusedGroup);
  const navigationGroupId = navigationGroup?.id ?? "primary";
  const navigationKey = navigationGroup?.cluster.key ?? (cluster ? clusterKey(cluster) : "");
  const navigationResource = navigationGroup?.cluster.active.resource ?? resource;
  const resourceDrag = groupDrag ?? localDrag;
  const groupRegistry = groupHandles ?? localGroups;
  const orderedGroups = groupOrder ?? kubeGroupOrder(layout);
  const groupIndex = orderedGroups.indexOf(groupId);
  useLayoutEffect(
    () => () => {
      requestId.current++;
    },
    [],
  );
  const scopeContext = cluster ? (cluster.cloud?.id ?? cluster.profile?.id ?? cluster.name) : "";
  const scopeProfile = cluster ? (cluster.cloud?.id ?? cluster.profile?.id ?? cluster.sourceId) : undefined;
  const scopeConnectionId = cluster?.connectionId;
  const scope: KubeScope = useMemo(
    () => ({
      context: scopeContext,
      namespace,
      ...(scopeProfile ? { profile: scopeProfile } : {}),
      ...(scopeConnectionId ? { connectionId: scopeConnectionId } : {}),
    }),
    [scopeContext, namespace, scopeProfile, scopeConnectionId],
  );
  const { context, profile } = scope;
  const pod = pods?.items.find((item) => item.uid === selected);
  const deployment = deployments?.items.find((item) => item.uid === selected);
  const busy = !!pending || aksBusy;
  const page = resource === "pods" ? pods : resource === "deployments" ? deployments : undefined;
  const kind = isKubeResource(resource) ? resource : undefined;
  const fluxWorkload =
    kind === "statefulSets" ? "StatefulSet" : kind === "daemonSets" ? "DaemonSet" : undefined;
  const fluxRows =
    resource === "deployments" ? deployments?.items : fluxWorkload ? resourceRows?.items : undefined;
  const showFlux = fluxRows?.some((row) => !!row.fluxOwners?.length);
  const currentView = kind ? kubeResourceViews[kind] : views.find((view) => view.id === resource)!;
  const clusterWide = Boolean(
    kind && (kubeResourceViews[kind].clusterWide || (kind === "customInstances" && owner?.clusterWide)),
  );
  const yamlInView =
    yaml &&
    yaml.tabId === tabId &&
    yaml.scope.context === context &&
    yaml.scope.profile === scope.profile &&
    (yaml.type === "deployment" || yaml.type === "deploymentDelete"
      ? resource === "deployments" && deployments?.items.some((item) => item.uid === yaml.row.uid)
      : yaml.type === "pod"
        ? relatedPod?.uid === yaml.row.uid ||
          (resource === "pods" && pods?.items.some((item) => item.uid === yaml.row.uid))
        : yaml.analysisRun
          ? kind === "argoAnalysisRuns" &&
            resourceRows?.items.some((item) => item.uid === yaml.analysisRun?.uid && item.attention)
          : kind === yaml.kind && resourceRows?.items.some((item) => item.uid === yaml.row.uid));
  const scopedOwner = resource === "pods" || resource === "events" || owner?.linked ? owner : undefined;
  const lastNamespace = cluster && rememberedNamespaces.current.get(clusterKey(cluster));
  const namespaceOptions = [
    { value: "", label: "全部命名空间" },
    ...Array.from(new Set([cluster?.namespace ?? "", namespace, lastNamespace || "", ...namespaces]))
      .filter(Boolean)
      .sort()
      .map((name) => ({ value: name, label: name })),
  ];
  const podNamespace = owner?.namespace || namespace;
  const clusterFilter = clusterSearch.trim().toLowerCase();
  const matchesCluster = (item: Cluster) =>
    clusterKey(item) === navigationKey ||
    clusterDisplayName(item).toLowerCase().includes(clusterFilter) ||
    item.name.toLowerCase().includes(clusterFilter) ||
    clusterQualifier(item).toLowerCase().includes(clusterFilter);
  const allClusters: Cluster[] = useMemo(
    () =>
      pane?.connections ?? [
        ...(local?.contexts ?? []),
        ...profiles.map(aksContext),
        ...clouds.map(cloudContext),
        ...(pane?.latest && (pane.latest.cloud || pane.latest.profile) ? [pane.latest] : []),
      ],
    [pane?.connections, pane?.latest, local, profiles, clouds],
  );
  const restoreCandidate = allClusters.find((item) => clusterKey(item) === restoreProblem?.key);
  const originalSourceRecovered =
    restoreCandidate &&
    !!restoreCandidate.connectionId &&
    restoreCandidate.connectionId === savedClusters.current.get(clusterKey(restoreCandidate))?.connectionId;
  const activeDefault = local?.contexts.find(
    (item) => item.duplicateOf && clusterKey(item) === navigationKey,
  );
  const { hiddenClusters, hiddenClusterCount, handleRemoveCluster, handleUnhideClusters, hideDialog } =
    useKubeHiddenClusters({
      allClusters,
      local,
      cluster,
      favorites,
      setCloudRemove,
      setRemove,
      setUnlink,
      onSaveFavorites: (next) => bus.saveFavorites(next),
      onHome: () => bus.home(),
    });
  const connectedClusters = allClusters.filter((item) => {
    if (hiddenClusters.includes(clusterKey(item))) return false;
    if (item.duplicateOf) return item === activeDefault;
    return !activeDefault || item.sourceId !== activeDefault.duplicateOf || item.name !== activeDefault.name;
  });
  latestTeamClusters.current = connectedClusters;
  const comparisonConnections = connectedClusters
    .filter((item) => item.connectionId)
    .map((item) => ({
      value: teamClusterKey(item),
      label: clusterLabel(item),
      context: item.name,
    }));
  const activeClusterName = cluster
    ? clusterLabel(connectedClusters.find((item) => clusterKey(item) === clusterKey(cluster)) ?? cluster)
    : scope.context;
  const rolloutConnectionAvailable = (target: KubeScope) =>
    allClusters.some((item) => sameConnection(clusterScope(item, ""), target));
  const clusterNameCounts = new Map<string, number>();
  for (const item of connectedClusters) {
    const dn = clusterDisplayName(item);
    clusterNameCounts.set(dn, (clusterNameCounts.get(dn) ?? 0) + 1);
  }
  const shownClusters = connectedClusters.filter(matchesCluster);
  const localClusters = shownClusters.filter((item) => !item.profile && !item.cloud);
  const cloudClusters = shownClusters.filter((item) => item.profile || item.cloud);
  const activeContextKey = cluster ? clusterKey(cluster) : "";
  const latestContext = allClusters.find((item) => clusterKey(item) === activeContextKey);
  const contextMissing = !!(cluster && !latestContext && (cluster.cloud || cluster.profile || local));
  const contextChanged = !!(
    cluster?.connectionId &&
    latestContext &&
    cluster.connectionId !== latestContext.connectionId
  );
  const contextUnavailable = contextMissing || contextChanged;
  const needsContextRefresh = !!activeContextKey && missingContextKey === activeContextKey;
  const contextPaused = contextUnavailable || needsContextRefresh;
  const bottomDocks = docks.filter(
    (dock) => !toolState.tools.find((tool) => tool.id === workspaceToolId(groupId, dock.id))?.target,
  );
  useLayoutEffect(() => {
    if (
      (!dockActive || bottomDocks.some((dock) => dock.id === dockActive)) &&
      (!dockPinned || bottomDocks.some((dock) => dock.id === dockPinned))
    )
      return;
    setToolTabs((previous) => ({
      ...previous,
      active: bottomDocks.some((dock) => dock.id === previous.active)
        ? previous.active
        : (bottomDocks[0]?.id ?? ""),
      pinned: bottomDocks.some((dock) => dock.id === previous.pinned) ? previous.pinned : "",
    }));
  }, [toolState.tools, dockActive, dockPinned]);
  const toolTransferBlocked = busy || navigationLocked || groupLocked;
  const transferBlocked = toolTransferBlocked || contextPaused;
  const navigationCluster = navigationGroup
    ? allClusters.find((item) => clusterKey(item) === navigationKey)
    : cluster;
  const navigationUnavailable = navigationGroup
    ? !navigationCluster || navigationCluster.connectionId !== navigationGroup.cluster.connectionId
    : contextUnavailable;
  const navigationPaused = navigationGroup ? navigationUnavailable : contextPaused;
  const navigationLabel = navigationGroup?.cluster.label ?? activeClusterName;
  const currentEksProfile =
    navigationCluster?.cloud?.cluster.provider === "eks"
      ? navigationCluster.cloud.cluster.account
      : undefined;
  const currentEksRole = useEksRoleProfile(currentEksProfile);
  const fluxInventories = useKubernetesFluxOwners(
    scope,
    !visible || contextPaused ? undefined : fluxRows,
    live && visible,
    watchSnapshot,
  );
  const canOpenPalette = visible && !!cluster && !contextPaused && !aksBusy && !editing;
  const isSplitPane = !!pane;
  const yamlEditing =
    yaml?.type === "deployment" ||
    (yaml?.type === "object" && !yaml.mode) ||
    (yaml?.type === "pod" && yaml.mode === "edit");
  const yamlUnavailable =
    yaml?.type === "object" && yaml.tracked
      ? !rolloutConnectionAvailable(yaml.scope) && "原集群连接不可用，请重新连接。"
      : contextPaused
        ? `当前集群连接暂停。${yamlEditing ? "可复制当前草稿。" : "请重新连接后重试。"}`
        : !yamlInView;

  const batchRows = deployments?.items.filter((row) => checked.includes(row.uid)) ?? [];
  const argoBatchRows =
    resource === "argoApplications"
      ? (resourceRows?.items.filter((row) => checked.includes(row.uid)) ?? [])
      : [];
  const argoBatchNamespace = namespaceSet.length ? "" : scope.namespace;
  const argoBatchUnavailable =
    !!argoBatch &&
    (contextPaused ||
      resource !== argoBatch.source ||
      tabId !== argoBatch.tabId ||
      scope.context !== argoBatch.scope.context ||
      scope.profile !== argoBatch.scope.profile ||
      scope.connectionId !== argoBatch.scope.connectionId ||
      argoBatchNamespace !== argoBatch.scope.namespace ||
      argoBatch.namespaces !== namespaceSet);
  const podSearch = useKubeSearch(
    resource === "pods" ? pods?.items : undefined,
    query,
    searchMode,
    podSearchFields,
  );
  const deploymentSearch = useKubeSearch(
    resource === "deployments" ? deployments?.items : undefined,
    query,
    searchMode,
    deploymentSearchFields,
  );
  const visiblePods = podSearch.rows.filter((item) => !attentionOnly || podStats(item).attention);
  const podBatchRows = checked.length
    ? visiblePods.filter((row) => checked.includes(row.uid) && canBatchPod(row))
    : [];
  const podBatchNamespace = !owner && namespaceSet.length ? "" : podNamespace;
  const podBatchUnavailable =
    !!podBatch &&
    (contextPaused ||
      resource !== "pods" ||
      tabId !== podBatch.tabId ||
      scope.context !== podBatch.scope.context ||
      scope.profile !== podBatch.scope.profile ||
      scope.connectionId !== podBatch.scope.connectionId ||
      podBatchNamespace !== podBatch.scope.namespace ||
      namespaceSet !== podBatch.namespaces);
  const visibleDeployments = deploymentSearch.rows.filter(
    (item) => !attentionOnly || deploymentNeedsAttention(item),
  );
  const workloadSearch = resource === "pods" ? podSearch : deploymentSearch;

  // 集群工具会复用资源工作区。保留后台列表的错误供切回时查看，不覆盖工具自身的状态。
  const [resourceReadError, setResourceReadError] = useState("");
  async function read<T>(
    label: string,
    load: (active: () => boolean) => Promise<T>,
    apply?: (value: T) => void,
    origin: "panel" | "resource" = "panel",
  ) {
    const request = ++requestId.current;
    const active = () => request === requestId.current;
    setPending(label);
    setError("");
    setResourceReadError("");
    try {
      const result = await load(active);
      if (active()) apply?.(result);
    } catch (reason) {
      if (active()) {
        const message = `${label} 失败：${String(reason)}`;
        if (origin === "resource") setResourceReadError(message);
        setError(message);
      }
    } finally {
      if (active()) setPending("");
    }
  }

  function removeDocks(matches: (dock: Dock) => boolean) {
    for (const dock of docks)
      if (matches(dock)) {
        logViews.current.delete(dock.id);
        nodeViews.current.delete(dock.id);
      }
    setToolTabs((previous) => {
      const remaining = previous.docks.filter((dock) => !matches(dock));
      if (remaining.length === previous.docks.length) return previous;
      const active = remaining.some((dock) => dock.id === previous.active)
        ? previous.active
        : (remaining[remaining.length - 1]?.id ?? "");
      const pinned =
        previous.pinned !== active && remaining.some((dock) => dock.id === previous.pinned)
          ? previous.pinned
          : "";
      return { docks: remaining, active, pinned, compactOpen: !!remaining.length && previous.compactOpen };
    });
  }
  function closeDock(id: string) {
    removeDocks((dock) => dock.id === id);
  }

  const hookCtx: KubePanelHookContext = {
    state,
    runtime,
    props,
    derived: {
      detached,
      groupId,
      toolWorkspace,
      toolStateTools: toolState.tools,
      toolStateDeps: [toolState.tools, toolState.pending, toolState.active],
      mainTool,
      mainTools,
      sharedLogTime,
      local,
      allClusters,
      connectedClusters,
      activeContextKey,
      activeClusterName,
      contextUnavailable,
      needsContextRefresh,
      contextPaused,
      scope,
      context,
      profile,
      pod,
      deployment,
      busy,
      kind,
      clusterWide,
      scopedOwner,
      podNamespace,
      podBatchNamespace,
      argoBatchNamespace,
      visiblePods,
      podBatchRows,
      yamlUnavailable,
      splitEditing,
      editing,
      navigationLocked,
      toolTransferBlocked,
      transferBlocked,
      navigationGroupId,
      navigationKey,
      navigationResource,
      canOpenPalette,
      isSplitPane,
      orderedGroups,
      resourceDrag,
      groupRegistry,
      read,
      showResources,
      removeDocks,
      closeDock,
      setCrdEcosystem,
    },
  };

  const watchAndLoad = useKubeWatchAndLoad({
    ...hookCtx,
    derived: {
      ...hookCtx.derived,
      read: (label, load, apply) => read(label, load, apply, "resource"),
    },
  });
  const {
    loadResource,
    refreshObject,
    loadMore,
    activePage,
    hasMore,
    watchable,
    versions,
    watch,
    claimUsage,
    nodeUsage,
    freshPodSample,
    openOverviewResult,
    openRelatedPod,
    resourceLogAction,
    eventLogAction,
    openResourceLink,
    openPodOwner,
  } = watchAndLoad;

  const {
    currentTab,
    writeWorkspace,
    home,
    resumeContext,
    chooseContext,
    connectGroup,
    openCluster,
    prepareTabReturn,
    groupConnections,
    tabConnection,
    activateTab,
    activateConnectionTab,
    closeTab,
    pinTab,
    openResourceTab,
  } = useKubeTabs(hookCtx, { loadResource });

  const tabConnections = groupConnections();
  const incidents = useKubeIncidentsAndWindows(hookCtx, {
    currentTab,
    prepareTabReturn,
    closeTab,
    openConnections: tabConnections.flatMap((row) => tabConnection(row) ?? []),
  });

  const groups = useKubeGroups(hookCtx, {
    openResourceTab,
    chooseContext,
    groupConnections,
    tabConnection,
    prepareTabReturn,
    dockConnection: incidents.dockConnection,
    activateTab,
    closeTab,
  });

  const actions = useKubeClusterActions(hookCtx, {
    writeWorkspace,
    home,
    openCluster,
    pinTab,
    loadResource,
    refreshObject,
  });

  Object.assign(bus, {
    saveFavorites: actions.saveFavorites,
    home: () => home(),
    openResourceTab,
    openDock: incidents.openDock,
    openGroup: groups.openGroup,
    openNativeWindow: incidents.openNativeWindow,
  });

  useKubeEffects(hookCtx, {
    applySources: actions.applySources,
    chooseContext,
    acceptReturn: incidents.acceptReturn,
    startWindowLog: incidents.startWindowLog,
    currentTab,
    writeWorkspace,
  });

  const { t } = useI18n();
  const [, setPrefsVersion] = useState(0);
  useEffect(() => {
    const bump = () => setPrefsVersion((v) => v + 1);
    window.addEventListener(KUBE_CLUSTER_PREFS_EVENT, bump);
    return () => window.removeEventListener(KUBE_CLUSTER_PREFS_EVENT, bump);
  }, []);
  useEffect(() => {
    if (pane) return;
    const applyMcpAction = (event: McpUiActionEvent) => {
      if (event.action === "kube_disconnect_cluster") {
        home();
        return;
      }
      const matched = allClusters.find(
        (item) =>
          (event.connectionId && item.connectionId === event.connectionId) ||
          (event.context &&
            (item.name === event.context ||
              item.cloud?.id === event.context ||
              item.profile?.id === event.context)),
      );
      if (matched && (!cluster || clusterKey(matched) !== clusterKey(cluster))) {
        openCluster(matched, false);
      }
      if (event.namespace && event.namespace !== namespace) {
        chooseNamespace(event.namespace);
      }
      if (event.action === "kube_propose_yaml" && event.yaml) {
        const targetNs = event.namespace || matched?.namespace || scope.namespace || "default";
        const targetScope: KubeScope = matched
          ? clusterScope(matched, targetNs)
          : { ...scope, context: event.context || scope.context, namespace: targetNs };
        setCreateResource({
          scope: targetScope,
          clusterName: matched ? clusterLabel(matched) : activeClusterName || event.context || "",
          initialDraft: event.yaml,
          notice: event.summary || t("mcp.uiProposeYamlNotice"),
        });
        return;
      }
      if (event.action === "kube_open_view") {
        const rawKind = (event.kind || "").toLowerCase();
        const kindMap: Record<string, Resource> = {
          pod: "pods",
          pods: "pods",
          deployment: "deployments",
          deployments: "deployments",
          service: "services",
          services: "services",
          node: "nodes",
          nodes: "nodes",
          event: "events",
          events: "events",
          ingress: "ingresses",
          ingresses: "ingresses",
          configmap: "configMaps",
          configmaps: "configMaps",
          secret: "secrets",
          secrets: "secrets",
          statefulset: "statefulSets",
          statefulsets: "statefulSets",
          daemonset: "daemonSets",
          daemonsets: "daemonSets",
          job: "jobs",
          jobs: "jobs",
          cronjob: "cronJobs",
          cronjobs: "cronJobs",
        };
        const targetResource = kindMap[rawKind] ?? (isKubeResource(rawKind) ? rawKind : undefined);
        if (targetResource) {
          openResourceTab(targetResource);
        }
        if (event.name) {
          setQuery(event.name);
        }
      }
    };

    const queued = consumePendingKubeMcpAction();
    if (queued) applyMcpAction(queued);

    const listener = (ev: Event) => {
      const detail = (ev as CustomEvent<McpUiActionEvent>).detail;
      if (detail) applyMcpAction(detail);
    };
    window.addEventListener(MCP_UI_ACTION_DOM_EVENT, listener);
    return () => window.removeEventListener(MCP_UI_ACTION_DOM_EVENT, listener);
  }, [
    pane,
    allClusters,
    cluster,
    namespace,
    scope,
    activeClusterName,
    home,
    openCluster,
    chooseNamespace,
    setCreateResource,
    openResourceTab,
    setQuery,
    t,
  ]);

  const [navHistory, setNavHistory] = useState(() => createNavHistory());
  const [navRestoring, setNavRestoring] = useState(false);

  // Record per-window Back/Forward navigation transitions
  useEffect(() => {
    if (!cluster) return;
    if (navRestoring) {
      setNavRestoring(false);
      return;
    }
    const entry: KubeNavEntry = {
      clusterKey: clusterKey(cluster),
      resource,
      namespace,
      clusterTool: clusterTool ?? undefined,
    };
    setNavHistory((prev) => pushNavHistory(prev, entry));
  }, [cluster, resource, namespace, clusterTool, navRestoring]);

  const applyNavHistoryEntry = (entry: KubeNavEntry) => {
    setNavRestoring(true);
    if (!cluster || clusterKey(cluster) !== entry.clusterKey) {
      const targetCluster = allClusters.find((c) => clusterKey(c) === entry.clusterKey);
      if (targetCluster) openCluster(targetCluster, false);
    }
    if (entry.clusterTool) {
      setClusterTool(entry.clusterTool as Parameters<typeof setClusterTool>[0]);
    } else {
      setClusterTool(null);
      openResourceTab(
        entry.resource as Resource,
        entry.namespace ? { inNamespace: entry.namespace } : { keepScope: true },
      );
    }
  };

  const handleGoBack = () => {
    const { nextState, target } = stepNavBack(navHistory);
    if (!target) return;
    setNavHistory(nextState);
    applyNavHistoryEntry(target);
  };

  const handleGoForward = () => {
    const { nextState, target } = stepNavForward(navHistory);
    if (!target) return;
    setNavHistory(nextState);
    applyNavHistoryEntry(target);
  };

  const navShortcutRef = useRef({ navHistory, handleGoBack, handleGoForward, cluster, pane, contextPaused });
  navShortcutRef.current = { navHistory, handleGoBack, handleGoForward, cluster, pane, contextPaused };

  // Cmd+[ / Cmd+] Back/Forward, Cmd+Shift+T Reopen Closed Sub-Window, Mouse Side Buttons 3/4
  useEffect(() => {
    if (!visible) return;
    const onKeyDown = (event: KeyboardEvent) => {
      const mod = event.metaKey || event.ctrlKey;
      if (!mod) return;
      const cur = navShortcutRef.current;
      if (!event.shiftKey && !event.altKey && event.key === "[") {
        if (canGoBack(cur.navHistory)) {
          event.preventDefault();
          cur.handleGoBack();
        }
      } else if (!event.shiftKey && !event.altKey && event.key === "]") {
        if (canGoForward(cur.navHistory)) {
          event.preventDefault();
          cur.handleGoForward();
        }
      } else if (event.shiftKey && !event.altKey && event.key.toLowerCase() === "t") {
        event.preventDefault();
        void workspaceToolsIpc.kubeWindowReopenLast().catch(() => {});
      } else if (
        !event.shiftKey &&
        !event.altKey &&
        event.key.toLowerCase() === "p" &&
        cur.cluster &&
        !cur.pane &&
        !cur.contextPaused
      ) {
        event.preventDefault();
        setQuickJumpOpen((prev) => !prev);
      }
    };
    const onMouseUp = (event: MouseEvent) => {
      const cur = navShortcutRef.current;
      if (event.button === 3 && canGoBack(cur.navHistory)) {
        event.preventDefault();
        cur.handleGoBack();
      } else if (event.button === 4 && canGoForward(cur.navHistory)) {
        event.preventDefault();
        cur.handleGoForward();
      }
    };
    window.addEventListener("keydown", onKeyDown);
    window.addEventListener("mouseup", onMouseUp);
    return () => {
      window.removeEventListener("keydown", onKeyDown);
      window.removeEventListener("mouseup", onMouseUp);
    };
  }, [visible]);

  // Universal conch://app/resource?... and conch://app/view?... deep-link handler
  const [quickJumpOpen, setQuickJumpOpen] = useState(false);
  const pendingDeepLinkRef = useRef<{ resource: string; name: string; namespace?: string } | null>(null);
  useEffect(() => {
    if (pane) return;
    const applyDeepLink = (target: ConchDeepLinkTarget) => {
      if (target.cluster) {
        const needle = target.cluster.trim().toLowerCase();
        const matched = allClusters.find(
          (c) =>
            c.name.toLowerCase() === needle ||
            clusterKey(c).toLowerCase() === needle ||
            c.name.toLowerCase().includes(needle),
        );
        if (matched && (!cluster || clusterKey(cluster) !== clusterKey(matched))) {
          openCluster(matched, false);
        }
      }
      if (target.kind === "view" && target.section) {
        const sec = target.section.trim();
        if (sec === "securityCenter" || sec === "security") {
          setClusterTool("security");
          return;
        }
        if (sec === "applications" || sec === "apps") {
          setClusterTool("applications");
          return;
        }
        if (
          sec === "topology" ||
          sec === "health" ||
          sec === "rbac" ||
          sec === "settings" ||
          sec === "alerts"
        ) {
          setClusterTool(sec);
          return;
        }
        setClusterTool(null);
        const mapped = mapDeepLinkTypeToKubeView(sec);
        openResourceTab(mapped as Resource);
        return;
      }
      if (target.kind === "resource" && target.resourceType) {
        setClusterTool(null);
        const mapped = mapDeepLinkTypeToKubeView(target.resourceType);
        if (target.namespace) {
          chooseNamespace(target.namespace);
          openResourceTab(mapped as Resource, { inNamespace: target.namespace });
        } else {
          openResourceTab(mapped as Resource, { keepScope: true });
        }
        if (target.name) {
          setQuery(target.name);
          pendingDeepLinkRef.current = {
            resource: mapped,
            name: target.name,
            namespace: target.namespace || undefined,
          };
        }
      }
    };

    const queued = consumePendingConchDeepLink();
    if (queued) applyDeepLink(queued);

    const onDeepLink = (ev: Event) => {
      const detail = (ev as CustomEvent<ConchDeepLinkTarget>).detail;
      if (detail) applyDeepLink(detail);
    };
    window.addEventListener(CONCH_DEEP_LINK_EVENT, onDeepLink);
    return () => window.removeEventListener(CONCH_DEEP_LINK_EVENT, onDeepLink);
  }, [pane, allClusters, cluster, openCluster, setClusterTool, chooseNamespace, openResourceTab, setQuery]);

  // Auto-select matching row UID once deep-linked resource list loads so Details Drawer opens directly.
  useEffect(() => {
    const pendingTarget = pendingDeepLinkRef.current;
    if (!pendingTarget || pendingTarget.resource !== resource) return;
    const targetName = pendingTarget.name.toLowerCase();
    const targetNs = pendingTarget.namespace?.toLowerCase();
    const matchItem = <T extends { uid: string; name: string; namespace?: string }>(items?: T[]) =>
      items?.find(
        (item) =>
          item.name.toLowerCase() === targetName &&
          (!targetNs || (item.namespace ?? "").toLowerCase() === targetNs),
      );
    const matched =
      resource === "pods"
        ? matchItem(pods?.items)
        : resource === "deployments"
          ? matchItem(deployments?.items)
          : matchItem(resourceRows?.items);
    if (matched) {
      pendingDeepLinkRef.current = null;
      setSelected(matched.uid);
    }
  }, [resource, pods, deployments, resourceRows, setSelected]);

  // Listen to `conch clusters disconnect <name>` CLI socket event.
  useEffect(() => {
    if (pane) return;
    let unlisten: (() => void) | undefined;
    void import("@tauri-apps/api/event")
      .then(({ listen }) =>
        listen<{ cluster?: string }>("conch-cli-cluster-disconnect", (ev) => {
          const needle = ev.payload?.cluster?.trim().toLowerCase();
          if (!needle || !cluster) return;
          if (
            cluster.name.toLowerCase() === needle ||
            clusterKey(cluster).toLowerCase() === needle ||
            cluster.name.toLowerCase().includes(needle)
          ) {
            home(false);
          }
        }),
      )
      .then((fn) => {
        unlisten = fn;
      })
      .catch(() => {});
    return () => unlisten?.();
  }, [pane, cluster, home]);

  useEffect(() => {
    if (pane) return;
    publishKubePaletteSnapshot({
      clusters: allClusters.map((item) => ({
        key: clusterKey(item),
        label: clusterLabel(item),
        context: item.name,
        connectionId: item.connectionId,
      })),
      activeClusterKey: cluster ? clusterKey(cluster) : undefined,
      namespaces,
    });
  }, [pane, allClusters, cluster, namespaces]);

  useEffect(() => {
    if (pane) return;
    const applyPaletteAction = (action: KubePaletteAction) => {
      if (action.type === "switchCluster") {
        const target = allClusters.find((item) => clusterKey(item) === action.clusterKey);
        if (target) openCluster(target, false);
        return;
      }
      if (action.type === "switchNamespace") {
        chooseNamespace(action.namespace);
        return;
      }
      if (action.type === "openTool") {
        if (!cluster && allClusters[0]) openCluster(allClusters[0], false);
        setClusterTool(action.tool);
        return;
      }
      if (action.type === "openResource") {
        if (!cluster && allClusters[0]) openCluster(allClusters[0], false);
        setClusterTool(null);
        openResourceTab(action.resource);
      }
    };
    const queued = consumePendingKubePaletteAction();
    if (queued) applyPaletteAction(queued);
    const onPalette = (ev: Event) => {
      const detail = (ev as CustomEvent<KubePaletteAction>).detail;
      if (detail) applyPaletteAction(detail);
    };
    window.addEventListener(KUBE_PALETTE_ACTION_EVENT, onPalette);
    return () => window.removeEventListener(KUBE_PALETTE_ACTION_EVENT, onPalette);
  }, [pane, allClusters, cluster, openCluster, chooseNamespace, setClusterTool, openResourceTab]);

  function trackRollout(entry: RolloutTracking) {
    if (onTrackInParent) onTrackInParent(entry);
    else
      setRolloutTracking((previous) => [
        entry,
        ...previous.filter(
          (item) =>
            item.target.uid !== entry.target.uid ||
            item.scope.namespace !== entry.scope.namespace ||
            !sameConnection(item.scope, entry.scope),
        ),
      ]);
  }
  function openDeploymentView(item: KubeDeployment, next: "pods" | "events") {
    openResourceTab(next, {
      target: { name: item.name, uid: item.uid, namespace: item.namespace || namespace },
    });
    pinTab(tabId);
  }
  function returnToObject(target: ResourceTarget) {
    const view = target.eventSource ?? "deployments";
    const previousId = tabs.find((tab) => tab.id === tabId)?.returnTo;
    const parent =
      tabs.find((tab) => tab.id === previousId && tab.resource === view) ??
      tabs.find((tab) => tab.resource === view && tab.selected === target.uid);
    if (!pane && parent) activateTab(parent);
    else
      openResourceTab(view, {
        target: { name: target.name, uid: target.uid, namespace: target.namespace, linked: true },
      });
  }
  function navigateResource(next: Resource, preview = false) {
    if (navigationLocked) return;
    setClusterTool(null);
    try {
      const handle = groupRegistry.current.get(navigationGroupId);
      if (!handle || navigationPaused) throw new Error("当前分组的连接不可用，请先选择或恢复集群连接。");
      handle.navigate(next, preview);
      setFavoriteNotice("");
    } catch (reason) {
      setFavoriteNotice(String(reason));
    }
  }
  function resourceNavigation(
    next: Resource,
  ): Pick<ComponentProps<"button">, "onClick" | "onKeyDown" | "aria-keyshortcuts"> {
    return {
      "aria-keyshortcuts": "Shift+Enter",
      onClick: (event) => navigateResource(next, !event.shiftKey),
      onKeyDown: (event) => {
        if (event.shiftKey && event.key === "Enter") {
          event.preventDefault();
          navigateResource(next);
        }
      },
    };
  }
  function chooseNamespace(value: string, next = resource) {
    if (!cluster || aksBusy) return;
    rememberedNamespaces.current.set(clusterKey(cluster), value);
    setNamespace(value);
    setNamespaceSet([]);
    loadResource(next, next === "customInstances" ? owner : undefined, { ...scope, namespace: value }, []);
  }
  function chooseNamespaceSet(selection: string[]) {
    if (aksBusy) return;
    setNamespaceSet(selection);
    loadResource(resource, resource === "customInstances" ? owner : undefined, scope, selection);
  }
  function fluxOwnerCell(
    row: KubeDeployment | KubeResourceRow,
    workload: FluxOwnerWorkload,
    location = "table",
  ) {
    return (
      <KubernetesFluxOwner
        key={`${tabId}/${row.uid}/${location}`}
        row={row}
        scope={scope}
        workload={workload}
        inventories={fluxInventories}
        disabled={busy || contextPaused || editing}
        onOpen={openResourceLink}
      />
    );
  }

  const comparisonHandoff = incidents.comparedPodLogs();
  const activePod = relatedPod || pod;

  const KUBE_SURFACE_STYLE = useMemo<CSSProperties>(
    () =>
      ({
        // 吸顶表头和浮层共用这两个底色，必须完全遮住下方滚动的内容。
        "--color-sidebar": "#111113",
        "--color-panel": "#151518",
        "--color-raised": "rgba(255, 255, 255, 0.055)",
        "--color-edge": "rgba(255, 255, 255, 0.075)",
      }) as CSSProperties,
    [],
  );

  const [everVisible, setEverVisible] = useState(visible);
  useEffect(() => {
    if (visible) setEverVisible(true);
  }, [visible]);

  const primaryView = (
    <div
      className="kube-resource-group"
      style={{ flexGrow: layout.primary }}
      data-group-id={groupId}
      data-active={!pane && navigationGroupId === "primary"}
    >
      {!!layout.groups.length &&
        groups.groupHeading("primary", "主分组", cluster ? activeClusterName : "集群目录")}
      <div className="flex min-h-0 min-w-0 flex-1 flex-col">
        {everVisible && (
          <>
            {!pane && (
              <KubeHotbar
                visible={visible}
                activeCluster={cluster}
                activeNamespace={namespace}
                allClusters={allClusters}
                favorites={favorites}
                onSelectCluster={(item) => openCluster(item, false)}
                onTogglePin={actions.toggleFavorite}
                canPopOut={Boolean(cluster && !detached)}
                onPopOutWindow={() => void incidents.openNativeWindow()}
                canGoBack={canGoBack(navHistory)}
                canGoForward={canGoForward(navHistory)}
                onGoBack={handleGoBack}
                onGoForward={handleGoForward}
              />
            )}
            <KubeTabBar
              cluster={cluster}
              pane={!!pane}
              detached={detached}
              connecting={connecting}
              adding={adding}
              busy={busy}
              aksBusy={aksBusy}
              editing={editing}
              navigationLocked={navigationLocked}
              groupLocked={groupLocked}
              contextPaused={contextPaused}
              transferBlocked={transferBlocked}
              toolTransferBlocked={toolTransferBlocked}
              canOpenPalette={canOpenPalette}
              openingWindow={openingWindow}
              returningWindow={returningWindow}
              groupId={groupId}
              groupIndex={groupIndex}
              orderedGroups={orderedGroups}
              layout={layout}
              activeContextKey={activeContextKey}
              tabId={tabId}
              resource={resource}
              clusterTool={clusterTool}
              mainTool={mainTool}
              mainTools={mainTools}
              bottomDocks={bottomDocks}
              tabConnections={tabConnections}
              toolWorkspace={toolWorkspace}
              resourceDrag={resourceDrag}
              tabConnection={tabConnection}
              currentTab={currentTab}
              onAcceptResourceDrag={groups.acceptResourceDrag}
              onDropResource={groups.dropResource}
              onShowResources={showResources}
              onActivateConnectionTab={activateConnectionTab}
              onTransferResource={groups.transferResource}
              onOpenGroup={groups.openGroup}
              onPinTab={pinTab}
              onCloseTab={closeTab}
              onTransferTool={groups.transferTool}
              onOpenCompactTools={() => setToolTabs((previous) => ({ ...previous, compactOpen: true }))}
              onOpenPalette={() => setPaletteOpen(true)}
              onOpenQuickJump={!pane ? () => setQuickJumpOpen(true) : undefined}
              onOpenResourceTab={(next) => openResourceTab(next)}
              onClosePane={onClosePane}
              onOpenNativeWindow={() => void incidents.openNativeWindow()}
              onMoveWindowTab={() => void incidents.moveWindowTab()}
              onOpenImportLogQuery={() => setImportLogQuery(true)}
            />
            <KubernetesToolPort workspace={toolWorkspace} group={groupId} />
            <div
              className="kube-resource-content flex min-h-0 min-w-0 flex-1 flex-col"
              style={mainTool ? { display: "none" } : undefined}
            >
              <KubeScopeToolbar
                cluster={cluster}
                pane={!!pane}
                tabId={tabId}
                resource={resource}
                kind={kind}
                currentViewLabel={currentView.label}
                clusterTool={clusterTool}
                clusterWide={clusterWide}
                scopedOwner={scopedOwner}
                owner={owner}
                namespace={namespace}
                namespaceSet={namespaceSet}
                namespaceOptions={namespaceOptions}
                namespaceError={namespaceError}
                live={live}
                setLive={setLive}
                watchable={watchable}
                watch={watch}
                query={query}
                searchMode={searchMode}
                setSearch={setSearch}
                busy={busy}
                aksBusy={aksBusy}
                editing={editing}
                hasOverview={!!overview}
                page={page}
                activeClusterName={activeClusterName}
                contextPaused={contextPaused}
                contextChanged={contextChanged}
                contextMissing={contextMissing}
                contextUnavailable={contextUnavailable}
                latestContext={latestContext}
                sharedLogTime={sharedLogTime}
                matchingLogTarget={incidents.matchingLogTarget}
                sharedTarget={incidents.sharedTarget}
                sharedController={incidents.sharedController}
                sharedLogDisabled={incidents.sharedLogDisabled}
                sharedList={incidents.sharedList}
                sharedHint={incidents.sharedHint}
                hasConnectedClustersWithId={connectedClusters.some((item) => item.connectionId)}
                onQuerySharedLog={incidents.querySharedLog}
                onLoadResource={loadResource}
                onChooseSharedLogDestination={setSharedLogDestination}
                onChooseNamespace={(value) => chooseNamespace(value)}
                onChooseNamespaceSet={chooseNamespaceSet}
                onRefresh={() => {
                  if (!clusterWide && !scopedOwner) setNamespaceRevision((v) => v + 1);
                  loadResource(resource, owner);
                }}
                onOpenCreateResource={() =>
                  cluster &&
                  setCreateResource({
                    scope: {
                      ...scope,
                      namespace: clusterWide || namespaceSet.length ? "" : namespace || cluster.namespace,
                    },
                    clusterName: activeClusterName,
                  })
                }
                onRemoveAks={setRemove}
                onReturnToObject={returnToObject}
                onRefreshNamespaces={() => setNamespaceRevision((v) => v + 1)}
                onOpenClusterReconnect={(item) => openCluster(item, true)}
                onResumeContext={resumeContext}
                onHome={() => home()}
              />
              {!contextPaused && cluster && (
                <KubeConnectionBanner
                  scope={scope}
                  paused={contextPaused}
                  onReconnect={() => openCluster(cluster, true)}
                />
              )}
              {!contextPaused && (
                <div className="kube-resource-workspace relative min-h-0 min-w-0 flex-1 overflow-hidden">
                  <div
                    ref={workspace}
                    className="kube-resource-list h-full min-w-0 flex-1 overflow-auto"
                    aria-label="Kubernetes 工作区"
                  >
                    {!clusterTool && live && watch.issues.length > 0 && (
                      <details className="border-b border-warn/25 bg-warn/[0.07] px-4 py-2 text-xs text-warn backdrop-blur-sm">
                        <summary className="cursor-pointer font-medium">
                          实时监听异常（{watch.issues.length}）
                        </summary>
                        <ul className="mt-1.5 divide-y divide-white/[0.06]">
                          {watch.issues.map(([name, issue]) => (
                            <li key={name} className="break-words py-1.5 first:pt-0 last:pb-0">
                              <p>
                                {name || "集群范围"} · {issue.state === "denied" ? "权限受限" : "正在重连"}
                              </p>
                              {issue.error && <p className="text-weak select-text">{issue.error}</p>}
                            </li>
                          ))}
                        </ul>
                      </details>
                    )}
                    {!clusterTool && activePage?.partial?.length ? (
                      <details className="border-b border-warn/25 bg-warn/[0.07] px-4 py-2 text-xs text-warn backdrop-blur-sm">
                        <summary className="cursor-pointer font-medium">部分命名空间读取失败</summary>
                        <pre className="mt-1 whitespace-pre-wrap font-mono text-[11px]">
                          {activePage.partial.join("\n")}
                        </pre>
                      </details>
                    ) : null}
                    {pending && (
                      <p
                        role="status"
                        className="flex items-center gap-2 border-b border-white/[0.06] bg-white/[0.025] px-4 py-2 text-xs text-weak backdrop-blur-sm"
                      >
                        <span
                          aria-hidden="true"
                          className="h-1.5 w-1.5 shrink-0 animate-pulse rounded-full bg-neutral-300"
                        />
                        {pending}中…
                      </p>
                    )}
                    {error &&
                      (!clusterTool || error !== resourceReadError) &&
                      (() => {
                        const missingExt = classifyMissingKubeExtension(error, resource);
                        if (missingExt) {
                          return (
                            <div
                              role="status"
                              className="mx-4 my-3 flex items-center gap-2 rounded-md border border-edge bg-panel/80 px-3.5 py-2.5 text-xs text-neutral-300"
                            >
                              <span
                                aria-hidden="true"
                                className="size-1.5 shrink-0 rounded-full bg-neutral-400"
                              />
                              <span>
                                {t("kube.crdNotInstalled", {
                                  extension: missingExt.extension,
                                  crd: missingExt.crd,
                                })}
                              </span>
                            </div>
                          );
                        }
                        return (
                          <p
                            role="alert"
                            className="border-b border-danger/25 bg-danger/[0.08] px-4 py-2 whitespace-pre-wrap break-words text-xs text-danger backdrop-blur-sm"
                          >
                            {error}
                          </p>
                        );
                      })()}
                    {!cluster && pane && (
                      <div className="p-4">
                        <p
                          role="status"
                          className="conch-glass-card rounded-lg px-4 py-3 text-xs leading-5 text-weak"
                        >
                          原集群连接不可用或身份已变化。已保留此分组，可继续使用其他连接的资源与工具；原连接恢复后可继续使用。
                        </p>
                      </div>
                    )}
                    <KubeClusterCatalog
                      cluster={cluster}
                      pane={!!pane}
                      restorePending={!inventoryReady}
                      adding={adding}
                      connecting={connecting}
                      cloudConnecting={cloudConnecting}
                      k3sImporting={k3sImporting}
                      busy={busy}
                      editing={editing}
                      pending={pending}
                      local={local}
                      profiles={profiles}
                      clouds={clouds}
                      shownClusters={shownClusters}
                      connectedClusters={connectedClusters}
                      clusterNameCounts={clusterNameCounts}
                      clusterFilter={clusterFilter}
                      favorites={favorites}
                      restoreProblem={restoreProblem}
                      restoreCandidate={restoreCandidate}
                      originalSourceRecovered={originalSourceRecovered}
                      experimental={experimental}
                      onSetAdding={setAdding}
                      onSetAksBusy={setAksBusy}
                      onBackToAdd={actions.backToAdd}
                      onHome={() => home()}
                      onOpenCluster={openCluster}
                      onDismissRestoreProblem={() => {
                        setRestoreProblem(undefined);
                        writeWorkspace("");
                      }}
                      onToggleFavorite={actions.toggleFavorite}
                      onUnlink={setUnlink}
                      onToggleHomeDiscovery={actions.toggleHomeDiscovery}
                      onOpenAksProfile={actions.openAksProfile}
                      onOpenCloudConnection={actions.openCloudConnection}
                      onTrackCloud={actions.trackCloud}
                      onK3sImported={(accepted) => {
                        if (!accepted) return;
                        setK3sImporting(false);
                        setAdding(false);
                        setClusterSearch("");
                        const revision = ++inventoryRevision.current;
                        void ipc
                          .kubeContexts()
                          .then((inv) => {
                            if (revision === inventoryRevision.current) setLocal(inv);
                          })
                          .catch(() => {});
                      }}
                      onLinkConfig={actions.linkConfig}
                      onSetK3sImporting={setK3sImporting}
                      onOpenAks={() => setConnecting(true)}
                      onSetCloudConnecting={setCloudConnecting}
                      onRemoveCluster={handleRemoveCluster}
                      hiddenClusterCount={hiddenClusterCount}
                      onUnhideClusters={handleUnhideClusters}
                    />
                    {cluster && (
                      <KubeClusterToolsView
                        cluster={cluster}
                        scope={scope}
                        activeClusterName={activeClusterName}
                        clusterTool={clusterTool}
                        resource={resource}
                        contextPaused={contextPaused}
                        busy={busy}
                        editing={editing}
                        tabId={tabId}
                        namespace={namespace}
                        namespaces={namespaces}
                        namespaceSet={namespaceSet}
                        query={query}
                        searchMode={searchMode}
                        selected={selected}
                        workloadRefresh={workloadRefresh}
                        overview={overview}
                        allClusters={allClusters}
                        connectedClusters={connectedClusters}
                        favorites={favorites}
                        drawerMount={drawerMount.current}
                        connectionLabel={incidents.connectionLabel}
                        onSetClusterTool={setClusterTool}
                        onChooseNamespace={(ns) => chooseNamespace(ns)}
                        onOpenResourceTab={openResourceTab}
                        onSetSelected={setSelected}
                        onOpenCluster={openCluster}
                        onOpenOverviewResult={openOverviewResult}
                        onOpenResourceLink={openResourceLink}
                        onEventLogAction={eventLogAction}
                        onOpenArgoBatch={actions.openArgoBatch}
                      />
                    )}
                    {!clusterTool && kind && resourceRows && (
                      <KubeResourceTableView
                        kind={kind}
                        resourceRows={resourceRows}
                        scope={scope}
                        context={context}
                        profile={profile}
                        activeClusterName={activeClusterName}
                        tabId={tabId}
                        namespace={namespace}
                        namespaces={namespaces}
                        namespaceSet={namespaceSet}
                        namespaceError={namespaceError}
                        clusterWide={clusterWide}
                        owner={owner}
                        query={query}
                        searchMode={searchMode}
                        selected={selected}
                        relatedPod={!!relatedPod}
                        serviceForward={serviceForward}
                        setServiceForward={setServiceForward}
                        checked={checked}
                        setChecked={setChecked}
                        argoBatchRows={argoBatchRows}
                        live={live}
                        busy={busy}
                        editing={editing}
                        contextPaused={contextPaused}
                        hasSharedLogTime={!!sharedLogTime.time}
                        sharedController={incidents.sharedController}
                        claimUsage={claimUsage}
                        nodeUsage={nodeUsage}
                        fluxWorkload={fluxWorkload}
                        showFlux={showFlux}
                        routeGrantRevision={routeGrantRevision}
                        connectedClusters={connectedClusters}
                        drawerMount={drawerMount.current}
                        read={read}
                        fluxOwnerCell={fluxOwnerCell}
                        sharedLogRowActions={incidents.sharedLogRowActions}
                        resourceLogAction={resourceLogAction}
                        eventLogAction={eventLogAction}
                        onToggleBatchRow={actions.toggleBatchRow}
                        onOpenArgoBatch={actions.openArgoBatch}
                        onSelectRow={(uid) => {
                          if (!busy) {
                            setRelatedPod(undefined);
                            setServiceForward("");
                            setSelected(uid);
                          }
                        }}
                        onSelectRowOnly={(uid) => {
                          setRelatedPod(undefined);
                          setSelected(uid);
                        }}
                        onOpenResourceLink={openResourceLink}
                        onOpenObjectAction={actions.openObjectAction}
                        onOpenResourceTab={openResourceTab}
                        onOpenDock={incidents.openDock}
                        onOpenYaml={actions.openYaml}
                        onRefreshObject={refreshObject}
                        onSetCreateResource={setCreateResource}
                        onOpenRelatedPod={openRelatedPod}
                        onRefreshNamespaces={() => setNamespaceRevision((v) => v + 1)}
                        onChooseNamespace={chooseNamespace}
                        onLoadResource={loadResource}
                        crdEcosystem={crdEcosystem}
                        onChangeCrdEcosystem={setCrdEcosystem}
                      />
                    )}
                    {!clusterTool && (resource === "pods" || resource === "deployments") && (
                      <KubeWorkloadsTables
                        cluster={cluster}
                        scope={scope}
                        activeClusterName={activeClusterName}
                        tabId={tabId}
                        resource={resource}
                        page={page}
                        pods={pods}
                        deployments={deployments}
                        visiblePods={visiblePods}
                        visibleDeployments={visibleDeployments}
                        workloadSearch={workloadSearch}
                        attentionOnly={attentionOnly}
                        setAttentionOnly={setAttentionOnly}
                        owner={owner}
                        namespace={namespace}
                        namespaceSet={namespaceSet}
                        podNamespace={podNamespace}
                        podBatchNamespace={podBatchNamespace}
                        checked={checked}
                        setChecked={setChecked}
                        batchRows={batchRows}
                        podBatchRows={podBatchRows}
                        batch={batch}
                        setBatch={setBatch}
                        selected={selected}
                        deployment={deployment}
                        relatedPod={relatedPod}
                        live={live}
                        busy={busy}
                        editing={editing}
                        contextPaused={contextPaused}
                        showFlux={showFlux}
                        hasSharedLogTime={!!sharedLogTime.time}
                        drawerMount={drawerMount.current}
                        freshPodSample={freshPodSample}
                        fluxOwnerCell={fluxOwnerCell}
                        sharedLogRowActions={incidents.sharedLogRowActions}
                        canDeleteDeployment={actions.canDeleteDeployment}
                        onToggleBatchRow={actions.toggleBatchRow}
                        onCheckPods={actions.checkPods}
                        onCloseDeploymentBatch={() => {
                          setBatch(undefined);
                          setChecked([]);
                          if (!live || !versions)
                            void read(
                              "刷新 Deployments",
                              (active) =>
                                kubeNamespacePages(scope, namespaceSet, ipc.kubeDeployments, undefined, {
                                  active,
                                }),
                              setDeployments,
                            );
                        }}
                        onSelectDeployment={(uid) => {
                          clearSelection();
                          setSelected(uid);
                        }}
                        onOpenDock={incidents.openDock}
                        onOpenDeploymentView={openDeploymentView}
                        onOpenDeploymentDelete={actions.openDeploymentDelete}
                        onOpenRelatedPodFromDeployment={(item) => {
                          setPodRequest(undefined);
                          setRelatedPod(item);
                        }}
                        onOpenResourceLink={openResourceLink}
                        onClearSelection={clearSelection}
                        onOpenYaml={actions.openYaml}
                        onUpdateDeployment={(next, observed) =>
                          setDeployments(
                            (previous) =>
                              previous && {
                                ...previous,
                                items: previous.items.map((item) =>
                                  item.uid === next.uid && (!observed || item === observed) ? next : item,
                                ),
                              },
                          )
                        }
                        onOpenPodBatch={actions.openPodBatch}
                        onSelectPod={selectPod}
                        onChooseNamespace={chooseNamespace}
                        onOpenPodOwner={openPodOwner}
                        onOpenPodAction={actions.openPodAction}
                      />
                    )}
                    {hasMore && (
                      <div className="border-t border-white/[0.06] bg-white/[0.015] px-4 py-3">
                        <button
                          className="inline-flex items-center gap-1.5 rounded-lg border border-white/[0.1] bg-white/[0.04] px-3 py-1.5 text-xs text-neutral-200 transition-colors hover:border-white/[0.18] hover:bg-white/[0.08] disabled:opacity-40"
                          disabled={busy}
                          onClick={() => {
                            if (kind && resourceRows)
                              loadMore(
                                resourceRows,
                                (s, cursor) =>
                                  ipc.kubeResources(
                                    s,
                                    kind,
                                    cursor,
                                    kind === "events" ? owner?.uid : undefined,
                                  ),
                                setResourceRows,
                                clusterWide ? [] : namespaceSet,
                              );
                            else if (resource === "pods" && pods)
                              loadMore(pods, ipc.kubePods, setPods, namespaceSet);
                            else if (resource === "deployments" && deployments)
                              loadMore(deployments, ipc.kubeDeployments, setDeployments, namespaceSet);
                          }}
                        >
                          加载更多
                        </button>
                      </div>
                    )}
                  </div>
                  <div ref={drawerMount} className="kube-detail-host" />
                  {activePod && cluster && (
                    <KubePodDrawer
                      activePod={activePod}
                      cluster={cluster}
                      scope={scope}
                      podNamespace={podNamespace}
                      podRequest={podRequest}
                      relatedPod={relatedPod}
                      hasDeployment={!!deployment}
                      currentViewLabel={currentView.label}
                      drawerMount={drawerMount.current}
                      actionsDisabled={busy || contextPaused || editing}
                      onChooseNamespace={chooseNamespace}
                      onOpenPodOwner={openPodOwner}
                      onOpenResourceLink={openResourceLink}
                      onOpenPodAction={actions.openPodAction}
                      onHandoff={(container, publish) =>
                        incidents.collectIncident(
                          {
                            pod: activePod.name,
                            uid: activePod.uid,
                            namespace: activePod.namespace || podNamespace,
                            container,
                            scope,
                            clusterLabel:
                              Array.from(cluster.name.replace(/[\u0000-\u001f\u007f]/g, " "))
                                .slice(0, 240)
                                .join("")
                                .trim() || "Kubernetes",
                          },
                          publish,
                        )
                      }
                      onOpenDock={incidents.openDock}
                      onClose={relatedPod ? () => setRelatedPod(undefined) : clearSelection}
                    />
                  )}
                </div>
              )}
            </div>
          </>
        )}
        {everVisible && (
          <Suspense fallback={null}>
            <KubeToolDockBar
              docks={docks}
              bottomDocks={bottomDocks}
              dockActive={dockActive}
              dockPinned={dockPinned}
              compactOpen={compactOpen}
              setToolTabs={setToolTabs}
              toolPanel={toolPanel}
              toolResize={toolResize}
              activeDockButton={activeDockButton}
              toolWorkspace={toolWorkspace}
              toolState={toolState}
              groupId={groupId}
              orderedGroups={orderedGroups}
              pane={!!pane}
              detached={detached}
              visible={visible}
              busy={busy}
              editing={editing}
              contextPaused={contextPaused}
              returningWindow={returningWindow}
              openingWindow={openingWindow}
              toolTransferBlocked={toolTransferBlocked}
              waitingForSources={!(pane ? pane.sourcesReady : inventoryReady)}
              comparisonConnections={comparisonConnections}
              comparisonHandoff={comparisonHandoff}
              rolloutTracking={rolloutTracking}
              logViews={logViews}
              nodeViews={nodeViews}
              movedTerminals={movedTerminals}
              peerLogQuery={incidents.peerLogQuery}
              dockConnection={incidents.dockConnection}
              dockClusterName={incidents.dockClusterName}
              toolSource={incidents.toolSource}
              rolloutConnectionAvailable={rolloutConnectionAvailable}
              onTransferTool={groups.transferTool}
              onMoveWindowTab={incidents.moveWindowTab}
              onOpenNativeWindow={incidents.openNativeWindow}
              onCloseDock={closeDock}
              onComparisonReference={incidents.comparisonReference}
              onSetHandoffLog={setHandoffLog}
              onResumeTool={incidents.resumeTool}
              onTerminalReceived={incidents.terminalReceived}
              onSaveToolView={incidents.saveToolView}
              onOpenResourceLink={openResourceLink}
              onCheckLogComparison={incidents.checkLogComparison}
              onSwitchLogConnection={incidents.switchLogConnection}
              onRecoverRollout={({ scope: rScope, target, clusterName }, mode, tracked) =>
                setYaml({
                  type: "object",
                  mode,
                  kind: "argoRollouts",
                  row: target,
                  scope: rScope,
                  clusterName,
                  tabId,
                  tracked,
                })
              }
              onRemoveRollout={(id) =>
                setRolloutTracking((previous) => previous.filter((entry) => entry.id !== id))
              }
              activeClusterName={cluster?.name}
              onQuickCreateYaml={
                cluster
                  ? () =>
                      setCreateResource({
                        scope,
                        clusterName: activeClusterName,
                      })
                  : undefined
              }
              onQuickClusterShell={
                cluster
                  ? (kind) =>
                      window.dispatchEvent(
                        new CustomEvent("conch-kube-open-cluster-shell", { detail: { kind } }),
                      )
                  : undefined
              }
            />
          </Suspense>
        )}
      </div>
    </div>
  );

  return (
    <KubePanelProvider value={instance}>
      <section
        ref={panelRoot}
        hidden={!visible}
        inert={!visible || returningWindow || !!incoming}
        aria-label={pane ? (pane.label ?? "并排资源") : undefined}
        aria-labelledby={pane ? undefined : "kube-heading"}
        style={pane ? undefined : KUBE_SURFACE_STYLE}
        className={`kube-workspace relative ${visible ? "flex" : "hidden"} ${pane ? "bg-transparent" : "conch-surface-canvas"} min-h-0 min-w-0 flex-1 flex-col overflow-hidden md:flex-row`}
      >
        {everVisible && !pane && (
          <KubeNavSidebar
            cluster={cluster}
            context={context}
            adding={adding}
            busy={busy}
            aksBusy={aksBusy}
            editing={editing}
            navigationLocked={navigationLocked}
            pending={pending}
            layout={layout}
            orderedGroups={orderedGroups}
            navigationGroup={navigationGroup}
            navigationGroupId={navigationGroupId}
            navigationKey={navigationKey}
            navigationResource={navigationResource}
            navigationUnavailable={navigationUnavailable}
            navigationPaused={navigationPaused}
            navigationLabel={navigationLabel}
            needsContextRefresh={needsContextRefresh}
            compactNavigationOpen={compactNavigationOpen}
            setCompactNavigationOpen={setCompactNavigationOpen}
            clusterExpanded={clusterExpanded}
            setClusterExpanded={setClusterExpanded}
            clusterTool={clusterTool}
            setClusterTool={setClusterTool}
            workloadsOpen={workloadsOpen}
            setWorkloadsOpen={setWorkloadsOpen}
            resourceOpen={resourceOpen}
            setResourceOpen={setResourceOpen}
            experimental={experimental}
            allClusters={allClusters}
            connectedClusters={connectedClusters}
            shownClusters={shownClusters}
            localClusters={localClusters}
            cloudClusters={cloudClusters}
            clusterNameCounts={clusterNameCounts}
            clusterProbes={clusterProbes}
            clusterSearch={clusterSearch}
            setClusterSearch={setClusterSearch}
            favorites={favorites}
            offlineFavorites={offlineFavorites}
            favoriteNotice={favoriteNotice}
            restoreNotice={restoreNotice}
            handoffTargetCount={handoffTargets.length}
            reviewingIncident={reviewingIncident}
            reconnectingK3s={reconnectingK3s}
            currentEksRole={!!currentEksRole}
            currentEksProfile={currentEksProfile}
            onHome={() => home()}
            onSetAdding={setAdding}
            onOpenMultiCluster={() => setMultiClusterOpen(true)}
            onOpenKeyboardBar={() => setKeyboardBar("command")}
            onOpenTeamDirectory={() => setTeamDirectory(true)}
            onOpenIncidentInbox={setIncidentInbox}
            onOpenHandoff={() => setHandoff(true)}
            onProbeCluster={actions.probeCluster}
            onLoadContexts={actions.loadContexts}
            onOpenCluster={openCluster}
            onResumeContext={resumeContext}
            onNavigateResource={navigateResource}
            onResourceNavigation={resourceNavigation}
            onToggleFavorite={actions.toggleFavorite}
            onSaveFavorites={actions.saveFavorites}
            onReconnectK3s={(item) => void actions.reconnectK3sTunnel(item)}
            onSetEksRoleSession={setEksRoleSession}
            onSetCloudRemove={setCloudRemove}
            onRemoveCluster={handleRemoveCluster}
            crdEcosystem={
              navigationGroupId === "primary"
                ? crdEcosystem
                : (groupCrdEcosystems[navigationGroupId] ?? "all")
            }
            crdEcosystemCounts={
              resource === "customDefinitions" && resourceRows
                ? summarizeCrdEcosystems(resourceRows.items).counts
                : getCachedCrdEcosystemCounts(scope)
            }
            onNavigateCrdEcosystem={(eco) => {
              const handle = groupRegistry.current.get(navigationGroupId);
              if (handle) handle.setCrdEcosystem(eco);
              else setCrdEcosystem(eco);
              setGroupCrdEcosystems((prev) =>
                prev[navigationGroupId] === eco ? prev : { ...prev, [navigationGroupId]: eco },
              );
              const alreadyOnCrds = !clusterTool && navigationResource === "customDefinitions";
              if (eco !== "all" && !alreadyOnCrds) navigateResource("customDefinitions", true);
            }}
          />
        )}
        <div
          className="kube-groups"
          data-grouped={layout.groups.length > 0}
          onPointerDownCapture={(event) => groups.selectNavigationGroup(event.target)}
          onClickCapture={(event) => groups.selectNavigationGroup(event.target)}
          onFocusCapture={(event) => groups.selectNavigationGroup(event.target)}
        >
          {[...kubeGroupOrder(layout), ...retiredGroups.map((group) => group.id)].map((id, index) => {
            const retired = index > layout.groups.length;
            const group = [...layout.groups, ...retiredGroups].find((g) => g.id === id);
            const leftId = orderedGroups[index - 1];
            const size = (key: string) =>
              key === "primary" ? layout.primary : layout.groups.find((g) => g.id === key)!.size;
            const separator = !retired && index > 0 && (
              <KubernetesGroupResize
                index={index}
                left={size(leftId)}
                right={size(id)}
                onResize={(left, right) =>
                  setLayout((previous) => ({
                    ...previous,
                    primary: leftId === "primary" ? left : id === "primary" ? right : previous.primary,
                    groups: previous.groups.map((row) =>
                      row.id === leftId
                        ? { ...row, size: left }
                        : row.id === id
                          ? { ...row, size: right }
                          : row,
                    ),
                  }))
                }
              />
            );
            if (id === "primary")
              return (
                <Fragment key={id}>
                  {separator}
                  {primaryView}
                </Fragment>
              );
            if (!group) return null;
            const latest = allClusters.find((item) => clusterKey(item) === group.cluster.key);
            const original =
              groupClusters.current.get(group.id) ??
              (latest?.connectionId === group.cluster.connectionId ? latest : undefined);
            if (original) groupClusters.current.set(group.id, original);
            return (
              <Fragment key={group.id}>
                {separator}
                <div
                  className="kube-resource-group"
                  style={{ flexGrow: group.size, ...(retired ? { display: "none" } : {}) }}
                  data-group-id={group.id}
                  data-active={!retired && navigationGroupId === group.id}
                >
                  {groups.groupHeading(group.id, `分组 ${index + 1}`, group.cluster.label)}
                  <KubernetesPanel
                    visible={visible}
                    pane={{
                      cluster: original,
                      saved: group.cluster,
                      tab: group.cluster.active,
                      tabs: group.cluster.tabs,
                      clusters: group.clusters,
                      inventory: local,
                      sourcesReady: inventoryReady,
                      latest,
                      connections: allClusters,
                      label: layout.groups.length === 1 ? "并排资源" : `并排资源 ${index + 1}`,
                    }}
                    groupDrag={resourceDrag}
                    onGroupOpen={groups.openGroup}
                    groupId={group.id}
                    groupOrder={orderedGroups}
                    groupHandles={groupRegistry}
                    onGroupTransfer={groups.transferResource}
                    groupLocked={navigationLocked}
                    sharedTools={toolWorkspace}
                    onToolTransfer={groups.transferTool}
                    onPaneState={(state, cl) =>
                      setLayout((previous) => {
                        const existing = previous.groups.find((row) => row.id === group.id);
                        return !existing ||
                          JSON.stringify([existing.cluster, existing.clusters ?? []]) ===
                            JSON.stringify([state, cl])
                          ? previous
                          : {
                              ...previous,
                              groups: previous.groups.map((row) =>
                                row.id === group.id ? { ...row, cluster: state, clusters: cl } : row,
                              ),
                            };
                      })
                    }
                    inheritedLogTime={sharedLogTime}
                    onTrackInParent={trackRollout}
                    onCrdEcosystemChange={(eco) =>
                      setGroupCrdEcosystems((prev) =>
                        prev[group.id] === eco ? prev : { ...prev, [group.id]: eco },
                      )
                    }
                    onEditingChange={(locked) =>
                      setGroupLocks((previous) =>
                        !!previous[group.id] === locked ? previous : { ...previous, [group.id]: locked },
                      )
                    }
                    onClosePane={() => groups.closeGroup(group.id)}
                  />
                </div>
              </Fragment>
            );
          })}
        </div>
        <Suspense fallback={null}>
          <KubeDialogs
            visible={visible}
            cluster={cluster}
            scope={scope}
            activeClusterName={activeClusterName}
            resource={resource}
            owner={owner}
            tabId={tabId}
            namespace={namespace}
            namespaceOptions={namespaceOptions}
            query={query}
            setQuery={setQuery}
            busy={busy}
            aksBusy={aksBusy}
            contextPaused={contextPaused}
            navigationPaused={navigationPaused}
            navigationResource={navigationResource}
            canOpenPalette={canOpenPalette}
            paletteOpen={paletteOpen}
            setPaletteOpen={setPaletteOpen}
            importLogQuery={importLogQuery}
            setImportLogQuery={setImportLogQuery}
            sharedLogTime={sharedLogTime}
            choosingSharedLog={choosingSharedLog}
            sharedLogDestination={sharedLogDestination}
            setSharedLogDestination={setSharedLogDestination}
            sharedHint={incidents.sharedHint}
            handoffLog={handoffLog}
            setHandoffLog={setHandoffLog}
            handoff={handoff}
            setHandoff={setHandoff}
            handoffTargets={handoffTargets}
            setHandoffTargets={setHandoffTargets}
            keyboardBar={keyboardBar}
            setKeyboardBar={setKeyboardBar}
            multiClusterOpen={multiClusterOpen}
            setMultiClusterOpen={setMultiClusterOpen}
            localInventory={localInventory}
            setLocal={setLocal}
            teamDirectory={teamDirectory}
            setTeamDirectory={setTeamDirectory}
            incidentInbox={incidentInbox}
            setIncidentInbox={setIncidentInbox}
            rolloutReview={rolloutReview}
            setRolloutReview={setRolloutReview}
            logComparison={logComparison}
            setLogComparison={setLogComparison}
            comparisonConnections={comparisonConnections}
            allClusters={allClusters}
            connectedClusters={connectedClusters}
            latestTeamClusters={latestTeamClusters}
            yaml={yaml}
            setYaml={setYaml}
            yamlUnavailable={yamlUnavailable}
            argoBatch={argoBatch}
            setArgoBatch={() => setArgoBatch(undefined)}
            argoBatchUnavailable={argoBatchUnavailable}
            podBatch={podBatch}
            setPodBatch={() => setPodBatch(undefined)}
            podBatchUnavailable={podBatchUnavailable}
            createResource={createResource}
            setCreateResource={() => setCreateResource(undefined)}
            replaceFavorite={replaceFavorite}
            setReplaceFavorite={() => setReplaceFavorite(undefined)}
            favorites={favorites}
            unlink={unlink}
            setUnlink={() => setUnlink(undefined)}
            cloudRemove={cloudRemove}
            setCloudRemove={() => setCloudRemove(undefined)}
            eksRoleSession={eksRoleSession}
            setEksRoleSession={() => setEksRoleSession(undefined)}
            currentEksProfile={currentEksProfile}
            remove={remove}
            setRemove={() => setRemove(undefined)}
            setClouds={setClouds}
            setProfiles={setProfiles}
            setChecked={setChecked}
            setAksBusy={setAksBusy}
            setFavoriteNotice={setFavoriteNotice}
            setError={setError}
            inventoryRevision={inventoryRevision}
            requestId={requestId}
            read={read}
            teamTarget={incidents.teamTarget}
            onQuerySharedDestination={incidents.querySharedDestination}
            onOpenResourceTab={openResourceTab}
            onOpenCluster={openCluster}
            onOpenTeamCluster={incidents.openTeamCluster}
            onOpenIncident={incidents.openIncident}
            onOpenIncidentGroup={incidents.openIncidentGroup}
            onOpenIncidentPair={incidents.openIncidentPair}
            onOpenLogComparison={incidents.openLogComparison}
            onFinishObjectAction={actions.finishObjectAction}
            onTrackRollout={trackRollout}
            onFinishPodAction={actions.finishPodAction}
            onBumpWorkloadRefresh={() => setWorkloadRefresh((v) => v + 1)}
            onRefreshObject={refreshObject}
            onLoadResource={loadResource}
            onBumpNamespaceAndRouteRevision={() => {
              setNamespaceRevision((v) => v + 1);
              setRouteGrantRevision((v) => v + 1);
            }}
            onSaveFavorites={actions.saveFavorites}
            onConnectGroup={connectGroup}
            onForgetSource={actions.forgetSource}
            onNavigateResource={navigateResource}
          />
        </Suspense>
        {quickJumpOpen && cluster && !pane && (
          <KubernetesQuickJumpModal
            scope={scope}
            clusterName={activeClusterName}
            allClusters={connectedClusters.map((item) => ({
              clusterKey: clusterKey(item),
              clusterLabel: item.name,
              scope: clusterScope(item, ""),
            }))}
            onClose={() => setQuickJumpOpen(false)}
            onSelect={(hit) => {
              setQuickJumpOpen(false);
              setClusterTool(null);
              const targetResource = hit.resourceKey as Resource;
              if (hit.namespace) {
                chooseNamespace(hit.namespace);
                openResourceTab(targetResource, { inNamespace: hit.namespace });
              } else {
                openResourceTab(targetResource, { keepScope: true });
              }
              pendingDeepLinkRef.current = {
                resource: hit.resourceKey,
                name: hit.name,
                namespace: hit.namespace || undefined,
              };
            }}
            onSelectMultiCluster={(hit) => {
              setQuickJumpOpen(false);
              setClusterTool(null);
              const targetResource = hit.resourceKey as Resource;
              pendingDeepLinkRef.current = {
                resource: hit.resourceKey,
                name: hit.name,
                namespace: hit.namespace || undefined,
              };
              if (hit.clusterKey !== clusterKey(cluster)) {
                const targetCluster = connectedClusters.find((c) => clusterKey(c) === hit.clusterKey);
                if (targetCluster) {
                  openCluster(targetCluster);
                  return;
                }
              }
              if (hit.namespace) {
                chooseNamespace(hit.namespace);
                openResourceTab(targetResource, { inNamespace: hit.namespace });
              } else {
                openResourceTab(targetResource, { keepScope: true });
              }
            }}
          />
        )}
        {hideDialog}
      </section>
    </KubePanelProvider>
  );
}
