import { createContext, useContext, type Dispatch, type RefObject, type SetStateAction } from "react";
import { useStore } from "zustand";
import { createStore, type StoreApi } from "zustand/vanilla";
import type { CrdEcosystemId } from "../../lib/kubeCrdEcosystem";
import type {
  AksProfile,
  KubeArgoBatchAction,
  KubeCloudConnection,
  KubeCloudProvider,
  KubeContextInventory,
  KubeDeployment,
  KubePage,
  KubePod,
  KubePodBatchAction,
  KubePodLink,
  KubeResourceKind,
  KubeResourceRow,
  KubeScope,
} from "../../lib/kube";
import { defaultKubeSearch, type KubeSearchMode } from "../../lib/kubeResourceSearch";
import {
  readKubeWorkspace,
  type KubeGroupLayout,
  type KubeLogTransfer,
  type KubeWorkspaceLink,
  type LogComparisonReference,
  type ResourceTarget,
  type RolloutReviewReference,
  type RolloutTracking,
  type SavedCluster,
} from "../../lib/kubeWorkspace";
import type { IncidentDraftTarget, IncidentLogQuery } from "./KubernetesIncidentHandoff";
import type { KubeOverview } from "./KubernetesOverview";
import type { KubePodView } from "./KubernetesPodDetails";
import type { useSharedLogTime } from "./KubernetesSharedLogTime";
import { createToolWorkspace, type ToolWorkspace } from "./KubernetesToolWorkspace";
import {
  isView,
  readFavorites,
  type Cluster,
  type ClusterProbeState,
  type ClusterTool,
  type Dock,
  type DockInput,
  type DraggedResource,
  type Favorite,
  type KubernetesPanelProps,
  type Resource,
  type ResourceGroup,
  type resourceGroups,
  type ToolTabs,
  type ViewTab,
  type YamlEditor,
} from "./kubePanelTypes";

export type ResourceOpenMap = Partial<Record<(typeof resourceGroups)[number]["id"], boolean>>;

export type DeploymentBatchState = { action: "restart" | "scale"; rows: KubeDeployment[] };

export type PodBatchState = {
  action: KubePodBatchAction;
  rows: KubePodLink[];
  scope: KubeScope;
  tabId: string;
  clusterName: string;
  namespaces: string[];
};

export type ArgoBatchState = {
  action: KubeArgoBatchAction;
  source: "argoApplications" | "argoOverview";
  rows: KubeResourceRow[];
  scope: KubeScope;
  tabId: string;
  clusterName: string;
  namespaces: string[];
};

export type CreateResourceState = {
  scope: KubeScope;
  clusterName: string;
  initialDraft?: string;
  notice?: string;
};

/** 1. Cluster catalog, discovery sources, favorites & connection status */
export interface KubeCatalogState {
  localInventory: KubeContextInventory | undefined;
  clouds: KubeCloudConnection[];
  cloudConnecting: KubeCloudProvider | undefined;
  cloudRemove: KubeCloudConnection | undefined;
  profiles: AksProfile[];
  cluster: Cluster | undefined;
  eksRoleSession: string | undefined;
  connecting: boolean;
  k3sImporting: boolean;
  adding: boolean;
  unlink: { id: string; name: string; folder?: boolean } | undefined;
  aksBusy: boolean;
  remove: AksProfile | undefined;
  clusterSearch: string;
  favorites: Favorite[];
  clusterTool: ClusterTool;
  reconnectingK3s: boolean;
  clusterProbes: Record<string, ClusterProbeState>;
  favoriteNotice: string;
  replaceFavorite: { cluster: Cluster; group: string } | undefined;
  offlineFavorites: string[];
  missingContextKey: string;
  inventoryReady: boolean;
}

/** 2. Navigation sidebar, namespace scope, search & resource tabs */
export interface KubeNavigationState {
  workloadsOpen: boolean;
  resourceOpen: ResourceOpenMap;
  namespaceSet: string[];
  live: boolean;
  namespace: string;
  namespaces: string[];
  namespaceError: string;
  namespaceRevision: number;
  watchSnapshot: number;
  clusterExpanded: boolean;
  compactNavigationOpen: boolean;
  resource: Resource;
  crdEcosystem: CrdEcosystemId | "all";
  groupCrdEcosystems: Record<string, CrdEcosystemId | "all">;
  owner: ResourceTarget | undefined;
  workloadRefresh: number;
  query: string;
  searchMode: KubeSearchMode;
  attentionOnly: boolean;
  tabs: ViewTab[];
  tabId: string;
  tabRevision: number;
}

/** 3. Loaded resource lists, selection & request lifecycle */
export interface KubeDataState {
  overview: KubeOverview | undefined;
  pods: KubePage<KubePod> | undefined;
  deployments: KubePage<KubeDeployment> | undefined;
  resourceRows: KubePage<KubeResourceRow> | undefined;
  checked: string[];
  selected: string;
  relatedPod: KubePod | undefined;
  podRequest: { view: KubePodView } | undefined;
  serviceForward: string;
  pending: string;
  error: string;
}

/** 4. Dialogs, editors, batch modals & cross-feature handoffs */
export interface KubeDialogState {
  paletteOpen: boolean;
  keyboardBar: "command" | "filter" | null;
  multiClusterOpen: boolean;
  batch: DeploymentBatchState | undefined;
  podBatch: PodBatchState | undefined;
  argoBatch: ArgoBatchState | undefined;
  yaml: YamlEditor | undefined;
  importLogQuery: boolean;
  sharedLogDestination: number | undefined;
  handoff: boolean;
  handoffTargets: IncidentDraftTarget[];
  handoffLog: { targets: IncidentDraftTarget[]; query: IncidentLogQuery } | undefined;
  incidentInbox: boolean | { id: string };
  reviewingIncident: string | undefined;
  rolloutReview: RolloutReviewReference | undefined;
  logComparison: LogComparisonReference | undefined;
  teamDirectory: boolean;
  createResource: CreateResourceState | undefined;
  routeGrantRevision: number;
}

/** 5. Tool docks, split groups, restore state & native windows */
export interface KubeWorkspaceSliceState {
  toolTabs: ToolTabs;
  rolloutTracking: RolloutTracking[];
  restorePending: boolean;
  restoreNotice: string;
  restoreProblem: { key: string; label: string } | undefined;
  openingWindow: boolean;
  returningWindow: boolean;
  layout: KubeGroupLayout<Resource>;
  retiredGroups: KubeGroupLayout<Resource>["groups"];
  focusedGroup: string;
  groupLocks: Record<string, boolean>;
}

export type KubePanelData = KubeCatalogState &
  KubeNavigationState &
  KubeDataState &
  KubeDialogState &
  KubeWorkspaceSliceState;

export interface KubePanelSetters {
  setLocal: Dispatch<SetStateAction<KubeContextInventory | undefined>>;
  setClouds: Dispatch<SetStateAction<KubeCloudConnection[]>>;
  setCloudConnecting: Dispatch<SetStateAction<KubeCloudProvider | undefined>>;
  setCloudRemove: Dispatch<SetStateAction<KubeCloudConnection | undefined>>;
  setProfiles: Dispatch<SetStateAction<AksProfile[]>>;
  setCluster: Dispatch<SetStateAction<Cluster | undefined>>;
  setEksRoleSession: Dispatch<SetStateAction<string | undefined>>;
  setWorkloadsOpen: Dispatch<SetStateAction<boolean>>;
  setResourceOpen: Dispatch<SetStateAction<ResourceOpenMap>>;
  setConnecting: Dispatch<SetStateAction<boolean>>;
  setK3sImporting: Dispatch<SetStateAction<boolean>>;
  setAdding: Dispatch<SetStateAction<boolean>>;
  setUnlink: Dispatch<SetStateAction<{ id: string; name: string; folder?: boolean } | undefined>>;
  setAksBusy: Dispatch<SetStateAction<boolean>>;
  setRemove: Dispatch<SetStateAction<AksProfile | undefined>>;
  setNamespaceSet: Dispatch<SetStateAction<string[]>>;
  setLive: Dispatch<SetStateAction<boolean>>;
  setNamespace: Dispatch<SetStateAction<string>>;
  setNamespaces: Dispatch<SetStateAction<string[]>>;
  setNamespaceError: Dispatch<SetStateAction<string>>;
  setNamespaceRevision: Dispatch<SetStateAction<number>>;
  setWatchSnapshot: Dispatch<SetStateAction<number>>;
  setClusterSearch: Dispatch<SetStateAction<string>>;
  setPaletteOpen: Dispatch<SetStateAction<boolean>>;
  setFavorites: Dispatch<SetStateAction<Favorite[]>>;
  setClusterTool: Dispatch<SetStateAction<ClusterTool>>;
  setReconnectingK3s: Dispatch<SetStateAction<boolean>>;
  setClusterProbes: Dispatch<SetStateAction<Record<string, ClusterProbeState>>>;
  setFavoriteNotice: Dispatch<SetStateAction<string>>;
  setReplaceFavorite: Dispatch<SetStateAction<{ cluster: Cluster; group: string } | undefined>>;
  setOfflineFavorites: Dispatch<SetStateAction<string[]>>;
  setClusterExpanded: Dispatch<SetStateAction<boolean>>;
  setCompactNavigationOpen: Dispatch<SetStateAction<boolean>>;
  setOverview: Dispatch<SetStateAction<KubeOverview | undefined>>;
  setPods: Dispatch<SetStateAction<KubePage<KubePod> | undefined>>;
  setDeployments: Dispatch<SetStateAction<KubePage<KubeDeployment> | undefined>>;
  setResourceRows: Dispatch<SetStateAction<KubePage<KubeResourceRow> | undefined>>;
  setResource: Dispatch<SetStateAction<Resource>>;
  setCrdEcosystemState: Dispatch<SetStateAction<CrdEcosystemId | "all">>;
  setGroupCrdEcosystems: Dispatch<SetStateAction<Record<string, CrdEcosystemId | "all">>>;
  setKeyboardBar: Dispatch<SetStateAction<"command" | "filter" | null>>;
  setMultiClusterOpen: Dispatch<SetStateAction<boolean>>;
  setOwner: Dispatch<SetStateAction<ResourceTarget | undefined>>;
  setWorkloadRefresh: Dispatch<SetStateAction<number>>;
  setServiceForward: Dispatch<SetStateAction<string>>;
  setQuery: Dispatch<SetStateAction<string>>;
  setSearchMode: Dispatch<SetStateAction<KubeSearchMode>>;
  setAttentionOnly: Dispatch<SetStateAction<boolean>>;
  setChecked: Dispatch<SetStateAction<string[]>>;
  setBatch: Dispatch<SetStateAction<DeploymentBatchState | undefined>>;
  setPodBatch: Dispatch<SetStateAction<PodBatchState | undefined>>;
  setArgoBatch: Dispatch<SetStateAction<ArgoBatchState | undefined>>;
  setSelected: Dispatch<SetStateAction<string>>;
  setYaml: Dispatch<SetStateAction<YamlEditor | undefined>>;
  setImportLogQuery: Dispatch<SetStateAction<boolean>>;
  setSharedLogDestination: Dispatch<SetStateAction<number | undefined>>;
  setHandoff: Dispatch<SetStateAction<boolean>>;
  setHandoffTargets: Dispatch<SetStateAction<IncidentDraftTarget[]>>;
  setHandoffLog: Dispatch<
    SetStateAction<{ targets: IncidentDraftTarget[]; query: IncidentLogQuery } | undefined>
  >;
  setIncidentInbox: Dispatch<SetStateAction<boolean | { id: string }>>;
  setReviewingIncident: Dispatch<SetStateAction<string | undefined>>;
  setRolloutReview: Dispatch<SetStateAction<RolloutReviewReference | undefined>>;
  setLogComparison: Dispatch<SetStateAction<LogComparisonReference | undefined>>;
  setTeamDirectory: Dispatch<SetStateAction<boolean>>;
  setCreateResource: Dispatch<SetStateAction<CreateResourceState | undefined>>;
  setRouteGrantRevision: Dispatch<SetStateAction<number>>;
  setGroupLocks: Dispatch<SetStateAction<Record<string, boolean>>>;
  setToolTabs: Dispatch<SetStateAction<ToolTabs>>;
  setTabs: Dispatch<SetStateAction<ViewTab[]>>;
  setTabId: Dispatch<SetStateAction<string>>;
  setTabRevision: Dispatch<SetStateAction<number>>;
  setRolloutTracking: Dispatch<SetStateAction<RolloutTracking[]>>;
  setRestorePending: Dispatch<SetStateAction<boolean>>;
  setRestoreNotice: Dispatch<SetStateAction<string>>;
  setRestoreProblem: Dispatch<SetStateAction<{ key: string; label: string } | undefined>>;
  setOpeningWindow: Dispatch<SetStateAction<boolean>>;
  setReturningWindow: Dispatch<SetStateAction<boolean>>;
  setInventoryReady: Dispatch<SetStateAction<boolean>>;
  setLayout: Dispatch<SetStateAction<KubeGroupLayout<Resource>>>;
  setRetiredGroups: Dispatch<SetStateAction<KubeGroupLayout<Resource>["groups"]>>;
  setFocusedGroup: Dispatch<SetStateAction<string>>;
  setRelatedPod: Dispatch<SetStateAction<KubePod | undefined>>;
  setPodRequest: Dispatch<SetStateAction<{ view: KubePodView } | undefined>>;
  setPending: Dispatch<SetStateAction<string>>;
  setError: Dispatch<SetStateAction<string>>;
  setMissingContextKey: Dispatch<SetStateAction<string>>;
  setSearch: (text: string, mode?: KubeSearchMode) => void;
  clearSelection: () => void;
  selectPod: (item: KubePod, view?: KubePodView) => void;
}

export type KubePanelStoreState = KubePanelData & KubePanelSetters;
export type KubePanelStore = StoreApi<KubePanelStoreState>;

/** Non-reactive per-instance refs & action bus replacing loose render-time ref patches. */
export interface KubePanelActionBus {
  saveFavorites: (next: Favorite[]) => boolean;
  home: (remember?: boolean) => void;
  openResourceTab: (
    next: Resource,
    options?: { applySnapshot?: () => void; target?: ResourceTarget; keepScope?: boolean },
  ) => void;
  openDock: (input: DockInput) => void;
  openGroup: (item: Cluster, source: ViewTab, after?: string) => boolean;
  openNativeWindow: (
    dock?: undefined,
    terminal?: undefined,
    linked?: { cluster: Cluster; tab: ViewTab },
  ) => Promise<void>;
}

export interface KubePanelRuntime {
  savedWorkspace: ReturnType<typeof readKubeWorkspace<Resource>>;
  localTools: ToolWorkspace;
  windowSave: { tail: Promise<void>; latest: string | undefined };
  clusterRef: RefObject<Cluster | undefined>;
  rememberedNamespaces: RefObject<Map<string, string>>;
  panelRoot: RefObject<HTMLElement | null>;
  workspace: RefObject<HTMLDivElement | null>;
  drawerMount: RefObject<HTMLDivElement | null>;
  importingLink: RefObject<{ link: KubeWorkspaceLink; request: Promise<void> } | undefined>;
  latestDocks: RefObject<Dock[]>;
  toolPanel: RefObject<HTMLElement | null>;
  activeDockButton: RefObject<HTMLButtonElement | null>;
  focusSharedDock: RefObject<string | undefined>;
  logViews: RefObject<Map<string, NonNullable<KubeLogTransfer["view"]>>>;
  movedTerminals: RefObject<Set<string>>;
  nodeViews: RefObject<Map<string, { namespace: string; image: string }>>;
  clusterTabs: RefObject<Map<string, SavedCluster<Resource>>>;
  savedTracking: RefObject<RolloutTracking[]>;
  savedClusters: RefObject<Map<string, SavedCluster<Resource>>>;
  initialLogStarted: RefObject<boolean>;
  acceptedReturn: RefObject<string | undefined>;
  groupClusters: RefObject<Map<string, Cluster>>;
  focusGroup: RefObject<string | undefined>;
  draggingGroup: RefObject<string | undefined>;
  localDrag: RefObject<DraggedResource | undefined>;
  localGroups: RefObject<Map<string, ResourceGroup>>;
  focusReceivedTab: RefObject<boolean>;
  requestId: RefObject<number>;
  inventoryRevision: RefObject<number>;
  latestTeamClusters: RefObject<Cluster[]>;
  bus: KubePanelActionBus;
}

export interface KubePanelInstance {
  store: KubePanelStore;
  runtime: KubePanelRuntime;
}

function buildInitialToolTabs(toolWorkspace: ToolWorkspace, groupId: string): ToolTabs {
  const saved = toolWorkspace.getState().pending.filter((item) => item.origin === groupId);
  return {
    docks: saved.map(
      ({ id, source }): Dock => ({
        id,
        tool: "restore",
        restore: source,
        target: "log" in source ? source.log.target : source.target,
        scope: source.scope,
        clusterName: source.clusterName,
        connectionId: source.scope.connectionId,
      }),
    ),
    active:
      saved.find((item) => item.active && !item.target)?.id ?? saved.find((item) => !item.target)?.id ?? "",
    pinned: saved.find((item) => item.pinned && !item.target)?.id ?? "",
    compactOpen: false,
  };
}

export function createKubePanelInstance(
  props: Pick<KubernetesPanelProps, "pane" | "windowSnapshot" | "sharedTools" | "groupId">,
): KubePanelInstance {
  const groupId = props.groupId ?? "primary";
  const savedWorkspace = readKubeWorkspace(isView, props.pane ? '{"clusters":[]}' : props.windowSnapshot);
  const localTools = createToolWorkspace(savedWorkspace.tools);
  const initialToolWorkspace = props.sharedTools ?? localTools;
  const initialToolTabs = buildInitialToolTabs(initialToolWorkspace, groupId);

  const runtime: KubePanelRuntime = {
    savedWorkspace,
    localTools,
    windowSave: { tail: Promise.resolve(), latest: props.windowSnapshot },
    clusterRef: { current: undefined },
    rememberedNamespaces: { current: new Map() },
    panelRoot: { current: null },
    workspace: { current: null },
    drawerMount: { current: null },
    importingLink: { current: undefined },
    latestDocks: { current: initialToolTabs.docks },
    toolPanel: { current: null },
    activeDockButton: { current: null },
    focusSharedDock: { current: undefined },
    logViews: { current: new Map() },
    movedTerminals: { current: new Set() },
    nodeViews: { current: new Map() },
    clusterTabs: { current: new Map() },
    savedTracking: { current: savedWorkspace.rollouts },
    savedClusters: {
      current: new Map(
        [
          ...(props.pane?.clusters ?? savedWorkspace.clusters),
          ...(props.pane?.saved ? [props.pane.saved] : []),
        ].map((item) => [item.key, item]),
      ),
    },
    initialLogStarted: { current: false },
    acceptedReturn: { current: undefined },
    groupClusters: { current: new Map() },
    focusGroup: { current: undefined },
    draggingGroup: { current: undefined },
    localDrag: { current: undefined },
    localGroups: { current: new Map() },
    focusReceivedTab: { current: false },
    requestId: { current: 0 },
    inventoryRevision: { current: 0 },
    latestTeamClusters: { current: [] },
    bus: {
      saveFavorites: () => false,
      home: () => {},
      openResourceTab: () => {},
      openDock: () => {},
      openGroup: () => false,
      openNativeWindow: async () => {},
    },
  };

  const store = createStore<KubePanelStoreState>((set) => {
    function setter<K extends keyof KubePanelData>(key: K): Dispatch<SetStateAction<KubePanelData[K]>> {
      return (value) => {
        set((prev) => {
          const next =
            typeof value === "function"
              ? (value as (prevState: KubePanelData[K]) => KubePanelData[K])(prev[key])
              : value;
          return Object.is(next, prev[key]) ? prev : ({ [key]: next } as Partial<KubePanelStoreState>);
        });
      };
    }

    return {
      // 1. Catalog
      localInventory: undefined,
      clouds: [],
      cloudConnecting: undefined,
      cloudRemove: undefined,
      profiles: [],
      cluster: undefined,
      eksRoleSession: undefined,
      connecting: false,
      k3sImporting: false,
      adding: false,
      unlink: undefined,
      aksBusy: false,
      remove: undefined,
      clusterSearch: "",
      favorites: readFavorites(),
      clusterTool: null,
      reconnectingK3s: false,
      clusterProbes: {},
      favoriteNotice: "",
      replaceFavorite: undefined,
      offlineFavorites: [],
      missingContextKey: "",
      inventoryReady: false,

      // 2. Navigation
      workloadsOpen: true,
      resourceOpen: { network: true },
      namespaceSet: [],
      live: true,
      namespace: "",
      namespaces: [],
      namespaceError: "",
      namespaceRevision: 0,
      watchSnapshot: 0,
      clusterExpanded: true,
      compactNavigationOpen: false,
      resource: "overview",
      crdEcosystem: "all",
      groupCrdEcosystems: {},
      owner: undefined,
      workloadRefresh: 0,
      query: "",
      searchMode: defaultKubeSearch,
      attentionOnly: false,
      tabs: [],
      tabId: "",
      tabRevision: 0,

      // 3. Data
      overview: undefined,
      pods: undefined,
      deployments: undefined,
      resourceRows: undefined,
      checked: [],
      selected: "",
      relatedPod: undefined,
      podRequest: undefined,
      serviceForward: "",
      pending: props.pane ? "" : "读取上下文",
      error: "",

      // 4. Dialogs
      paletteOpen: false,
      keyboardBar: null,
      multiClusterOpen: false,
      batch: undefined,
      podBatch: undefined,
      argoBatch: undefined,
      yaml: undefined,
      importLogQuery: false,
      sharedLogDestination: undefined,
      handoff: false,
      handoffTargets: [],
      handoffLog: undefined,
      incidentInbox: false,
      reviewingIncident: undefined,
      rolloutReview: undefined,
      logComparison: undefined,
      teamDirectory: false,
      createResource: undefined,
      routeGrantRevision: 0,

      // 5. Workspace / Docks / Layout
      toolTabs: initialToolTabs,
      rolloutTracking: savedWorkspace.rollouts,
      restorePending: !!savedWorkspace.activeKey,
      restoreNotice: "",
      restoreProblem: undefined,
      openingWindow: false,
      returningWindow: false,
      layout: savedWorkspace.layout ?? { primary: 1, groups: [] },
      retiredGroups: [],
      focusedGroup: "primary",
      groupLocks: {},

      // Stable React-compatible setters
      setLocal: setter("localInventory"),
      setClouds: setter("clouds"),
      setCloudConnecting: setter("cloudConnecting"),
      setCloudRemove: setter("cloudRemove"),
      setProfiles: setter("profiles"),
      setCluster: setter("cluster"),
      setEksRoleSession: setter("eksRoleSession"),
      setWorkloadsOpen: setter("workloadsOpen"),
      setResourceOpen: setter("resourceOpen"),
      setConnecting: setter("connecting"),
      setK3sImporting: setter("k3sImporting"),
      setAdding: setter("adding"),
      setUnlink: setter("unlink"),
      setAksBusy: setter("aksBusy"),
      setRemove: setter("remove"),
      setNamespaceSet: setter("namespaceSet"),
      setLive: setter("live"),
      setNamespace: setter("namespace"),
      setNamespaces: setter("namespaces"),
      setNamespaceError: setter("namespaceError"),
      setNamespaceRevision: setter("namespaceRevision"),
      setWatchSnapshot: setter("watchSnapshot"),
      setClusterSearch: setter("clusterSearch"),
      setPaletteOpen: setter("paletteOpen"),
      setFavorites: setter("favorites"),
      setClusterTool: setter("clusterTool"),
      setReconnectingK3s: setter("reconnectingK3s"),
      setClusterProbes: setter("clusterProbes"),
      setFavoriteNotice: setter("favoriteNotice"),
      setReplaceFavorite: setter("replaceFavorite"),
      setOfflineFavorites: setter("offlineFavorites"),
      setClusterExpanded: setter("clusterExpanded"),
      setCompactNavigationOpen: setter("compactNavigationOpen"),
      setOverview: setter("overview"),
      setPods: setter("pods"),
      setDeployments: setter("deployments"),
      setResourceRows: setter("resourceRows"),
      setResource: setter("resource"),
      setCrdEcosystemState: setter("crdEcosystem"),
      setGroupCrdEcosystems: setter("groupCrdEcosystems"),
      setKeyboardBar: setter("keyboardBar"),
      setMultiClusterOpen: setter("multiClusterOpen"),
      setOwner: setter("owner"),
      setWorkloadRefresh: setter("workloadRefresh"),
      setServiceForward: setter("serviceForward"),
      setQuery: setter("query"),
      setSearchMode: setter("searchMode"),
      setAttentionOnly: setter("attentionOnly"),
      setChecked: setter("checked"),
      setBatch: setter("batch"),
      setPodBatch: setter("podBatch"),
      setArgoBatch: setter("argoBatch"),
      setSelected: setter("selected"),
      setYaml: setter("yaml"),
      setImportLogQuery: setter("importLogQuery"),
      setSharedLogDestination: setter("sharedLogDestination"),
      setHandoff: setter("handoff"),
      setHandoffTargets: setter("handoffTargets"),
      setHandoffLog: setter("handoffLog"),
      setIncidentInbox: setter("incidentInbox"),
      setReviewingIncident: setter("reviewingIncident"),
      setRolloutReview: setter("rolloutReview"),
      setLogComparison: setter("logComparison"),
      setTeamDirectory: setter("teamDirectory"),
      setCreateResource: setter("createResource"),
      setRouteGrantRevision: setter("routeGrantRevision"),
      setGroupLocks: setter("groupLocks"),
      setToolTabs: setter("toolTabs"),
      setTabs: setter("tabs"),
      setTabId: setter("tabId"),
      setTabRevision: setter("tabRevision"),
      setRolloutTracking: setter("rolloutTracking"),
      setRestorePending: setter("restorePending"),
      setRestoreNotice: setter("restoreNotice"),
      setRestoreProblem: setter("restoreProblem"),
      setOpeningWindow: setter("openingWindow"),
      setReturningWindow: setter("returningWindow"),
      setInventoryReady: setter("inventoryReady"),
      setLayout: setter("layout"),
      setRetiredGroups: setter("retiredGroups"),
      setFocusedGroup: setter("focusedGroup"),
      setRelatedPod: setter("relatedPod"),
      setPodRequest: setter("podRequest"),
      setPending: setter("pending"),
      setError: setter("error"),
      setMissingContextKey: setter("missingContextKey"),

      setSearch: (text, mode = defaultKubeSearch) => set({ query: text, searchMode: mode }),
      clearSelection: () =>
        set((prev) => ({
          selected: "",
          serviceForward: "",
          relatedPod: undefined,
          podRequest: undefined,
          error: "",
          toolTabs: prev.toolTabs.compactOpen ? { ...prev.toolTabs, compactOpen: false } : prev.toolTabs,
        })),
      selectPod: (item, view = "overview") =>
        set((prev) => ({
          selected: item.uid,
          serviceForward: "",
          relatedPod: undefined,
          podRequest: { view },
          error: "",
          toolTabs: prev.toolTabs.compactOpen ? { ...prev.toolTabs, compactOpen: false } : prev.toolTabs,
        })),
    };
  });

  return { store, runtime };
}

/** Shared derived state & callbacks passed to all internal kube hooks instead of 50-77 flat parameters. */
export interface KubePanelDerived {
  detached: boolean;
  groupId: string;
  toolWorkspace: ToolWorkspace;
  toolStateTools: { id: string; origin: string; target?: string; close: () => void }[];
  toolStateDeps: [unknown, unknown, unknown];
  mainTool: string | undefined;
  mainTools: { id: string }[];
  sharedLogTime: ReturnType<typeof useSharedLogTime>;
  local: KubeContextInventory | undefined;
  allClusters: Cluster[];
  connectedClusters: Cluster[];
  activeContextKey: string;
  activeClusterName: string;
  contextUnavailable: boolean;
  needsContextRefresh: boolean;
  contextPaused: boolean;
  scope: KubeScope;
  context: string;
  profile: string | undefined;
  pod: KubePod | undefined;
  deployment: KubeDeployment | undefined;
  busy: boolean;
  kind: KubeResourceKind | undefined;
  clusterWide: boolean;
  scopedOwner: ResourceTarget | undefined;
  podNamespace: string;
  podBatchNamespace: string;
  argoBatchNamespace: string;
  visiblePods: KubePod[];
  podBatchRows: KubePod[];
  yamlUnavailable: string | boolean;
  splitEditing: boolean;
  editing: boolean;
  navigationLocked: boolean;
  toolTransferBlocked: boolean | undefined;
  transferBlocked: boolean;
  navigationGroupId: string;
  navigationKey: string;
  navigationResource: Resource;
  canOpenPalette: boolean;
  isSplitPane: boolean;
  orderedGroups: string[];
  resourceDrag: RefObject<DraggedResource | undefined>;
  groupRegistry: RefObject<Map<string, ResourceGroup>>;
  read: <T>(
    label: string,
    load: (active: () => boolean) => Promise<T>,
    apply?: (value: T) => void,
  ) => Promise<void>;
  showResources: () => void;
  removeDocks: (matches: (dock: Dock) => boolean) => void;
  closeDock: (id: string) => void;
  setCrdEcosystem: (eco: CrdEcosystemId | "all") => void;
}

export interface KubePanelHookContext {
  state: KubePanelStoreState;
  runtime: KubePanelRuntime;
  props: KubernetesPanelProps & { visible: boolean; groupId: string };
  derived: KubePanelDerived;
}

const KubePanelStoreContext = createContext<KubePanelInstance | null>(null);

export const KubePanelProvider = KubePanelStoreContext.Provider;

export function useKubePanelStore<T>(selector: (state: KubePanelStoreState) => T): T {
  const instance = useContext(KubePanelStoreContext);
  if (!instance) {
    throw new Error("useKubePanelStore must be used inside KubePanelProvider");
  }
  return useStore(instance.store, selector);
}
