import { useEffect, useRef, type DragEvent, type RefObject } from "react";
import {
  ArrowLeft,
  ArrowRight,
  ClipboardPaste,
  Columns2,
  ExternalLink,
  Home,
  PanelRightOpen,
  Pin,
  Plus,
  RefreshCw,
  Search,
  Sparkles,
  TerminalSquare,
  Trash2,
  TriangleAlert,
  X,
} from "lucide-react";
import type { AksProfile, KubeLogController, KubePage, KubeResourceKind } from "../../lib/kube";
import { useI18nStore, tr } from "../../lib/i18n";
import { openAiOpsWorkbench } from "../../lib/opsEngineIpc";
import { isMacPlatform } from "../../lib/shortcuts";
import type { KubeGroupLayout, ResourceTarget, SavedCluster, SharedLogTime } from "../../lib/kubeWorkspace";
import type { KubeSearchMode } from "../../lib/kubeResourceSearch";
import { AksIcon } from "./KubernetesIcons";
import { KubernetesNamespaceSelect } from "./KubernetesNamespaceSelect";
import { KubernetesResourceSearch } from "./KubernetesResourceSearch";
import { kubeResourceViews } from "./KubernetesResourceTable";
import { KubernetesRowActions } from "./KubernetesRowActions";
import { KubernetesSharedLogTime } from "./KubernetesSharedLogTime";
import { KubernetesToolTab, type ToolWorkspace } from "./KubernetesToolWorkspace";
import { kubeGroupLimit } from "../../lib/kubeWorkspace";
import { Select } from "../Select";
import { resolveClusterAppearance } from "../../lib/clusterAppearance";
import {
  clusterDisplayName,
  clusterScope,
  dockTarget,
  resourceIcon,
  resourceLabel,
  views,
  type Cluster,
  type ClusterTool,
  type Dock,
  type DockInput,
  type DraggedResource,
  type Resource,
  type ViewTab,
} from "./kubePanelTypes";

const kubeResourceLabelsEn: Record<string, string> = {
  overview: "Overview",
  workloads: "Workloads",
  pods: "Pods",
  deployments: "Deployments",
  argoOverview: "Argo CD Overview",
  fluxOverview: "Flux Overview",
  cost: "Cost Monitoring",
  autoscalingOverview: "Autoscaling overview",
  devicesOverview: "Device resources overview",
  forwards: "Port Forwards",
  nodes: "Nodes",
  namespaces: "Namespaces",
  events: "Events",
  argoRepositories: "Argo CD Repositories",
  argoClusters: "Argo CD Clusters",
  vulnerabilityReports: "Image Vulnerabilities",
  customDefinitions: "Resource Definitions",
  customInstances: "Resource Instances",
};

function localizeResourceLabel(id: string, fallback: string, en: boolean) {
  return en ? (kubeResourceLabelsEn[id] ?? fallback) : fallback;
}

export interface KubeTabBarProps {
  cluster: Cluster | undefined;
  pane: boolean;
  detached: boolean;
  connecting: boolean;
  adding: boolean;
  busy: boolean;
  aksBusy: boolean;
  editing: boolean;
  navigationLocked: boolean;
  groupLocked: boolean | undefined;
  contextPaused: boolean;
  transferBlocked: boolean;
  toolTransferBlocked: boolean | undefined;
  canOpenPalette: boolean;
  openingWindow: boolean;
  returningWindow: boolean;
  groupId: string;
  groupIndex: number;
  orderedGroups: string[];
  layout: KubeGroupLayout<Resource>;
  activeContextKey: string;
  tabId: string;
  resource: Resource;
  clusterTool: ClusterTool;
  mainTool: string | undefined;
  mainTools: { id: string }[];
  bottomDocks: Dock[];
  tabConnections: SavedCluster<Resource>[];
  toolWorkspace: ToolWorkspace;
  resourceDrag: RefObject<DraggedResource | undefined>;
  tabConnection: (row: SavedCluster<Resource>) => Cluster | undefined;
  currentTab: () => ViewTab;
  onAcceptResourceDrag: (event: DragEvent, newGroup: boolean) => void;
  onDropResource: (event: DragEvent, newGroup: boolean) => void;
  onShowResources: () => void;
  onActivateConnectionTab: (row: SavedCluster<Resource>, tab: ViewTab) => void;
  onTransferResource: (source: DraggedResource, destination: string, copy?: boolean) => void;
  onOpenGroup: (item: Cluster, tab: ViewTab) => boolean;
  onPinTab: (id: string, key?: string) => void;
  onCloseTab: (id: string, key?: string) => void;
  onTransferTool: (id: string, destination?: string) => void;
  onOpenCompactTools: () => void;
  onOpenPalette: () => void;
  onOpenQuickJump?: () => void;
  onOpenResourceTab: (next: Resource) => void;
  onClosePane: (() => void) | undefined;
  onOpenNativeWindow: () => void;
  onMoveWindowTab: () => void;
  onOpenImportLogQuery: () => void;
}

export function KubeTabBar({
  cluster,
  pane,
  detached,
  connecting,
  adding,
  busy,
  aksBusy,
  editing,
  navigationLocked,
  groupLocked,
  contextPaused,
  transferBlocked,
  toolTransferBlocked,
  canOpenPalette,
  openingWindow,
  returningWindow,
  groupId,
  groupIndex,
  orderedGroups,
  layout,
  activeContextKey,
  tabId,
  resource,
  clusterTool,
  mainTool,
  mainTools,
  bottomDocks,
  tabConnections,
  toolWorkspace,
  resourceDrag,
  tabConnection,
  currentTab,
  onAcceptResourceDrag,
  onDropResource,
  onShowResources,
  onActivateConnectionTab,
  onTransferResource,
  onOpenGroup,
  onPinTab,
  onCloseTab,
  onTransferTool,
  onOpenCompactTools,
  onOpenPalette,
  onOpenQuickJump,
  onOpenResourceTab,
  onClosePane,
  onOpenNativeWindow,
  onMoveWindowTab,
  onOpenImportLogQuery,
}: KubeTabBarProps) {
  const en = useI18nStore((s) => s.locale) === "en";
  const tabStripRef = useRef<HTMLDivElement>(null);
  useEffect(() => {
    const strip = tabStripRef.current;
    if (!strip) return;
    const activeEl = strip.querySelector<HTMLElement>('[data-resource-tab][data-active="true"]');
    activeEl?.scrollIntoView?.({ block: "nearest", inline: "nearest" });
  }, [activeContextKey, tabId, mainTool, tabConnections.length]);
  return (
    <div className="flex h-9 shrink-0 items-stretch border-b border-edge bg-sidebar">
      {cluster || pane ? (
        <>
          <div
            ref={tabStripRef}
            className="flex min-w-0 flex-1 items-stretch overflow-x-auto"
            aria-label={tr(en, "v27.kube.resourceTabs")}
            title={tr(en, "v27.kube.dragTabToMoveHold")}
            onDragOver={(event) => onAcceptResourceDrag(event, false)}
            onDrop={(event) => onDropResource(event, false)}
          >
            {tabConnections.flatMap((connection) =>
              connection.tabs.map((tab) => {
                const active = connection.key === activeContextKey && tab.id === tabId;
                const showingResource = active && !mainTool && !clusterTool;
                const connectionItem = tabConnection(connection);
                const unavailable = !connectionItem;
                const target = tab.owner;
                const kindLabel = localizeResourceLabel(tab.resource, resourceLabel(tab.resource), en);
                const TabIcon = resourceIcon(tab.resource);
                const displayed = tab.resource;
                const repeated = connection.tabs.some(
                  (other) => other.id !== tab.id && !other.owner && other.resource === displayed,
                );
                const tabNamespace = tab.namespace;
                const tabSet = tab.namespaceSet;
                const tabScope = tabSet.length
                  ? tabSet.join(", ")
                  : tabNamespace || tr(en, "v27.kube.allNamespaces");
                const resourceTitle = target
                  ? `${kindLabel} / ${target.name} · ${target.namespace || tr(en, "v27.kube.clusterWide")}`
                  : repeated && !target
                    ? `${kindLabel} · ${tabScope}`
                    : kindLabel;
                const label = `${resourceTitle}${tabConnections.length > 1 ? ` · ${connection.label}` : ""}`;
                const source = { group: groupId, cluster: connectionItem!, tab };
                return (
                  <div
                    key={`${connection.key}:${tab.id}`}
                    data-resource-tab
                    data-active={showingResource ? "true" : undefined}
                    data-connection-key={connection.key}
                    draggable={!transferBlocked && !unavailable}
                    onDragStart={(event) => {
                      if (transferBlocked || unavailable) {
                        event.preventDefault();
                        return;
                      }
                      resourceDrag.current = source;
                      event.dataTransfer.setData("application/x-conch-resource", tab.id);
                      event.dataTransfer.effectAllowed = "copyMove";
                    }}
                    onDragEnd={() => {
                      resourceDrag.current = undefined;
                    }}
                    className={`flex max-w-64 shrink-0 items-center border-r border-t border-edge ${showingResource ? "border-t-accent bg-panel" : ""}`}
                  >
                    <button
                      className={`flex min-w-0 items-center gap-1.5 truncate px-2.5 py-1 text-xs ${tab.preview ? "italic" : ""}`}
                      title={`${connection.label} · ${tabScope}${
                        unavailable
                          ? tr(en, "v27.kube.connectionUnavailableOrIdentityChanged")
                          : tab.preview
                            ? tr(en, "v27.kube.preview")
                            : ""
                      }`}
                      aria-label={en ? `Resource tab ${label}` : `资源标签 ${label}`}
                      aria-pressed={showingResource}
                      disabled={aksBusy || navigationLocked || groupLocked || unavailable}
                      onClick={() => {
                        if (active) onShowResources();
                        else onActivateConnectionTab(connection, tab);
                      }}
                      aria-keyshortcuts="Alt+ArrowRight Alt+Shift+ArrowLeft Alt+Shift+ArrowRight"
                      onKeyDown={(event) => {
                        if (!event.altKey || transferBlocked || unavailable) return;
                        if (event.shiftKey && ["ArrowLeft", "ArrowRight"].includes(event.key)) {
                          event.preventDefault();
                          const destination =
                            orderedGroups[groupIndex + (event.key === "ArrowLeft" ? -1 : 1)];
                          if (destination || event.key === "ArrowRight")
                            onTransferResource(source, destination ?? "new");
                        } else if (event.key === "ArrowRight") {
                          event.preventDefault();
                          onOpenGroup(source.cluster, source.tab);
                        }
                      }}
                      onAuxClick={(e) => {
                        if (e.button === 1 && !transferBlocked && !unavailable)
                          onOpenGroup(source.cluster, tab);
                      }}
                    >
                      {unavailable ? (
                        <TriangleAlert size={12} className="shrink-0 text-warn" aria-hidden="true" />
                      ) : (
                        <TabIcon
                          size={13}
                          className={`shrink-0 ${showingResource ? "text-accent" : "text-weak"}`}
                          aria-hidden="true"
                        />
                      )}
                      <span className="truncate">{resourceTitle}</span>
                      {tabConnections.length > 1 &&
                        (() => {
                          const dotColor = connectionItem
                            ? resolveClusterAppearance(clusterScope(connectionItem, ""), connectionItem.name)
                                .color
                            : "";
                          return (
                            <span className="inline-flex max-w-32 shrink-0 items-center gap-1 truncate text-weak">
                              {dotColor && (
                                <span
                                  aria-hidden="true"
                                  className="size-1.5 shrink-0 rounded-full"
                                  style={{ backgroundColor: dotColor }}
                                />
                              )}
                              <span className="truncate">
                                · {connectionItem ? clusterDisplayName(connectionItem) : connection.label}
                              </span>
                            </span>
                          );
                        })()}
                    </button>
                    {tab.preview && (
                      <button
                        type="button"
                        className="toolbar-button shrink-0"
                        aria-label={en ? `Pin preview tab ${label}` : `固定预览标签 ${label}`}
                        title={tr(en, "v27.kube.pinPreviewTab")}
                        disabled={aksBusy}
                        onClick={(event) => {
                          if (event.currentTarget.previousElementSibling instanceof HTMLButtonElement)
                            event.currentTarget.previousElementSibling.focus();
                          onPinTab(tab.id, connection.key);
                        }}
                      >
                        <Pin size={12} aria-hidden="true" />
                      </button>
                    )}
                    <KubernetesRowActions
                      name={en ? `Tab ${label}` : `标签 ${label}`}
                      contextHost="[data-resource-tab]"
                      disabled={transferBlocked || unavailable}
                      actions={[
                        {
                          label: tr(en, "v27.kube.moveToLeftGroup"),
                          icon: ArrowLeft,
                          disabled: groupIndex <= 0,
                          run: () => onTransferResource(source, orderedGroups[groupIndex - 1]),
                        },
                        {
                          label: orderedGroups[groupIndex + 1]
                            ? tr(en, "v27.kube.moveToRightGroup")
                            : tr(en, "v27.kube.moveToNewRightGroup"),
                          icon: ArrowRight,
                          run: () => onTransferResource(source, orderedGroups[groupIndex + 1] ?? "new"),
                        },
                        {
                          label: tr(en, "v27.kube.copyToNewRightGroup"),
                          icon: Columns2,
                          run: () => onOpenGroup(source.cluster, source.tab),
                        },
                      ]}
                    />
                    <button
                      type="button"
                      className="toolbar-button mr-1 shrink-0"
                      aria-label={en ? `Close resource tab ${label}` : `关闭资源标签 ${label}`}
                      disabled={aksBusy || navigationLocked || groupLocked}
                      onClick={() => onCloseTab(tab.id, connection.key)}
                    >
                      <X size={12} />
                    </button>
                  </div>
                );
              }),
            )}
            {mainTools.map((tool) => (
              <KubernetesToolTab
                key={tool.id}
                workspace={toolWorkspace}
                id={tool.id}
                group={groupId}
                groups={orderedGroups}
                disabled={!!toolTransferBlocked}
                onMove={onTransferTool}
                main
              />
            ))}
          </div>
          <div className="flex shrink-0 items-center border-l border-edge bg-sidebar pl-0.5">
            {!!bottomDocks.length && (
              <button
                type="button"
                className="toolbar-button m-0.5 md:hidden"
                aria-label={tr(en, "v27.kube.viewToolTabs")}
                title={tr(en, "v27.kube.viewToolTabs")}
                onClick={onOpenCompactTools}
              >
                <TerminalSquare size={14} aria-hidden="true" />
              </button>
            )}
            {onOpenQuickJump && (
              <button
                type="button"
                className="toolbar-button m-0.5 inline-flex items-center gap-1"
                aria-label={tr(en, "kube.quickJump.title")}
                aria-keyshortcuts="Meta+P Control+P"
                title={tr(en, "kube.quickJump.titleShortcut", {
                  shortcut: isMacPlatform() ? "⌘P" : "Ctrl+P",
                })}
                disabled={!cluster || contextPaused}
                onClick={onOpenQuickJump}
              >
                <Search size={13} aria-hidden="true" />
                <span className="hidden text-[11px] lg:inline">{tr(en, "kube.quickJump.button")}</span>
                <kbd className="ui-kbd hidden xl:inline-flex">{isMacPlatform() ? "⌘P" : "Ctrl+P"}</kbd>
              </button>
            )}
            <button
              type="button"
              className="toolbar-button m-0.5"
              aria-label={tr(en, "v27.kube.jumpToKubernetesResource")}
              aria-keyshortcuts="Meta+K Control+K"
              title={tr(en, "v27.kube.jumpToKubernetesResourceK")}
              disabled={!canOpenPalette}
              onClick={onOpenPalette}
            >
              <Search size={14} aria-hidden="true" />
            </button>
            <button
              className="toolbar-button kube-split-resource m-0.5"
              aria-label={tr(en, "v27.kube.openCurrentResourceSideBy")}
              title={tr(en, "v27.kube.copyToNewRightGroup2")}
              disabled={
                !cluster ||
                busy ||
                contextPaused ||
                editing ||
                (!pane && layout.groups.length >= kubeGroupLimit - 1)
              }
              onDragOver={(event) => onAcceptResourceDrag(event, true)}
              onDrop={(event) => onDropResource(event, true)}
              onClick={() => cluster && onOpenGroup(cluster, currentTab())}
            >
              <Columns2 size={15} />
            </button>
            {pane && (
              <Select
                aria-label={tr(en, "v27.kube.sideBySideResourceType")}
                value={resource}
                className="max-w-36 shrink-0"
                disabled={!cluster || aksBusy || contextPaused || editing}
                options={[
                  ...views.map((view) => ({
                    value: view.id,
                    label: localizeResourceLabel(view.id, view.label, en),
                  })),
                  ...Object.entries(kubeResourceViews)
                    .filter(([key]) => key !== "customInstances")
                    .map(([value, view]) => ({
                      value,
                      label: localizeResourceLabel(value, view.label, en),
                    })),
                ]}
                onValueChange={(value) => onOpenResourceTab(value as Resource)}
              />
            )}
            {onClosePane && (
              <button
                className="toolbar-button shrink-0"
                aria-label={tr(en, "v27.kube.closeSideBySideResource")}
                title={tr(en, "v27.kube.closeThisGroupAndIts")}
                disabled={editing}
                onClick={onClosePane}
              >
                <X size={14} />
              </button>
            )}
            {!pane && !detached && (
              <button
                type="button"
                className="toolbar-button m-0.5 shrink-0"
                aria-label={tr(en, "v27.kube.openCurrentResourceInSeparate")}
                title={tr(en, "v27.kube.openCurrentResourceInSeparate")}
                disabled={busy || contextPaused || editing || openingWindow || !cluster?.connectionId}
                onClick={onOpenNativeWindow}
              >
                <ExternalLink size={15} aria-hidden="true" />
              </button>
            )}
            {!pane && detached && (
              <button
                type="button"
                className="toolbar-button m-0.5 shrink-0"
                aria-label={tr(en, "v27.kube.moveCurrentResourceBackTo")}
                title={tr(en, "v27.kube.moveCurrentResourceBackTo")}
                disabled={busy || contextPaused || editing || returningWindow || !cluster?.connectionId}
                onClick={onMoveWindowTab}
              >
                <PanelRightOpen size={15} aria-hidden="true" />
              </button>
            )}
          </div>
        </>
      ) : (
        <div className="flex min-w-0 flex-1 items-center gap-2 border-r border-t border-edge border-t-accent bg-panel px-3 text-xs">
          {connecting ? (
            <AksIcon size={14} className="shrink-0 text-accent" />
          ) : (
            <Home size={14} className="shrink-0 text-accent" aria-hidden="true" />
          )}
          <span className="shrink-0 font-medium">
            {adding ? tr(en, "v27.kube.addCluster") : tr(en, "v27.kube.clusterDirectory")}
          </span>
        </div>
      )}
      {!cluster &&
        !pane &&
        mainTools.map((tool) => (
          <KubernetesToolTab
            key={tool.id}
            workspace={toolWorkspace}
            id={tool.id}
            group={groupId}
            groups={orderedGroups}
            disabled={!!toolTransferBlocked}
            onMove={onTransferTool}
            main
          />
        ))}
      {!pane && (
        <button
          type="button"
          className="toolbar-button m-0.5 shrink-0"
          disabled={editing}
          title={tr(en, "v27.kube.importLogQuery")}
          aria-label={tr(en, "v27.kube.importLogQuery")}
          onClick={onOpenImportLogQuery}
        >
          <ClipboardPaste size={15} aria-hidden="true" />
        </button>
      )}
    </div>
  );
}

export interface KubeScopeToolbarProps {
  cluster: Cluster | undefined;
  pane: boolean;
  tabId: string;
  resource: Resource;
  kind: KubeResourceKind | undefined;
  currentViewLabel: string;
  clusterTool: ClusterTool;
  clusterWide: boolean;
  scopedOwner: ResourceTarget | undefined;
  owner: ResourceTarget | undefined;
  namespace: string;
  namespaceSet: string[];
  namespaceOptions: { value: string; label: string }[];
  namespaceError: string;
  live: boolean;
  setLive: (live: boolean) => void;
  watchable: boolean | string | undefined;
  watch: { total: number; connected: number; issues: [string, { state: string; error?: string }][] };
  query: string;
  searchMode: KubeSearchMode;
  setSearch: (text: string, mode?: KubeSearchMode) => void;
  busy: boolean;
  aksBusy: boolean;
  editing: boolean;
  hasOverview: boolean;
  page: KubePage<unknown> | undefined;
  activeClusterName: string;
  contextPaused: boolean;
  contextChanged: boolean;
  contextMissing: boolean;
  contextUnavailable: boolean;
  latestContext: Cluster | undefined;
  sharedLogTime: { time: SharedLogTime | undefined; dismiss: (id: number) => void };
  matchingLogTarget: NonNullable<SharedLogTime["target"]> | undefined;
  sharedTarget: DockInput | undefined;
  sharedController: KubeLogController | undefined;
  sharedLogDisabled: boolean;
  sharedList: Resource | undefined;
  sharedHint: SharedLogTime["target"] | undefined;
  hasConnectedClustersWithId: boolean;
  onQuerySharedLog: () => void;
  onLoadResource: (next: Resource, target?: ResourceTarget) => void;
  onChooseSharedLogDestination: (id: number) => void;
  onChooseNamespace: (value: string) => void;
  onChooseNamespaceSet: (selection: string[]) => void;
  onRefresh: () => void;
  onOpenCreateResource: () => void;
  onRemoveAks: (profile: AksProfile) => void;
  onReturnToObject: (target: ResourceTarget) => void;
  onRefreshNamespaces: () => void;
  onOpenClusterReconnect: (item: Cluster) => void;
  onResumeContext: () => void;
  onHome: () => void;
}

export function KubeScopeToolbar({
  cluster,
  pane,
  tabId,
  resource,
  kind,
  currentViewLabel,
  clusterTool,
  clusterWide,
  scopedOwner,
  owner,
  namespace,
  namespaceSet,
  namespaceOptions,
  namespaceError,
  live,
  setLive,
  watchable,
  watch,
  query,
  searchMode,
  setSearch,
  busy,
  aksBusy,
  editing,
  hasOverview,
  page,
  activeClusterName,
  contextPaused,
  contextChanged,
  contextMissing,
  contextUnavailable,
  latestContext,
  sharedLogTime,
  matchingLogTarget,
  sharedTarget,
  sharedController,
  sharedLogDisabled,
  sharedList,
  sharedHint,
  hasConnectedClustersWithId,
  onQuerySharedLog,
  onLoadResource,
  onChooseSharedLogDestination,
  onChooseNamespace,
  onChooseNamespaceSet,
  onRefresh,
  onOpenCreateResource,
  onRemoveAks,
  onReturnToObject,
  onRefreshNamespaces,
  onOpenClusterReconnect,
  onResumeContext,
  onHome,
}: KubeScopeToolbarProps) {
  const en = useI18nStore((s) => s.locale) === "en";
  const viewLabel = localizeResourceLabel(kind ?? resource, currentViewLabel, en);
  return (
    <>
      {sharedLogTime.time &&
        (!pane ||
          matchingLogTarget ||
          sharedTarget ||
          resource === "pods" ||
          resource === "deployments" ||
          sharedController) && (
          <KubernetesSharedLogTime
            time={sharedLogTime.time}
            target={
              cluster && matchingLogTarget
                ? {
                    cluster: activeClusterName,
                    namespace: matchingLogTarget.namespace,
                    name: matchingLogTarget.name,
                  }
                : sharedTarget && {
                    cluster: activeClusterName,
                    namespace: sharedTarget.scope.namespace,
                    name: dockTarget(sharedTarget).name,
                  }
            }
            matching={!!matchingLogTarget}
            disabled={sharedLogDisabled}
            onQuery={onQuerySharedLog}
            onSelect={
              !sharedLogTime.time.archive && cluster && sharedList && resource !== sharedList
                ? () => onLoadResource(sharedList)
                : undefined
            }
            onChooseScope={
              !pane && sharedHint && !editing && hasConnectedClustersWithId
                ? () => onChooseSharedLogDestination(sharedLogTime.time!.id)
                : undefined
            }
            onDismiss={() => sharedLogTime.dismiss(sharedLogTime.time!.id)}
          />
        )}
      {cluster && !contextPaused && !clusterTool && resource !== "cost" && resource !== "forwards" && (
        <div
          role="group"
          aria-label={tr(en, "v27.kube.queryScope")}
          className="kube-query-bar flex shrink-0 flex-wrap items-center gap-2 border-b border-edge bg-panel px-3 py-1.5"
        >
          {clusterWide || scopedOwner ? (
            <span className="max-w-full truncate text-xs text-weak">
              {kind === "helmCharts"
                ? tr(en, "v27.kube.localHelmRepositoryIndex")
                : scopedOwner
                  ? scopedOwner.namespace || namespace
                  : tr(en, "v27.kube.clusterWide")}
            </span>
          ) : (
            <div className="kube-namespace-field flex min-w-0 items-center gap-2 text-xs">
              <span className="kube-namespace-label hidden shrink-0 text-weak sm:inline">
                {tr(en, "v27.kube.namespace")}
              </span>
              <KubernetesNamespaceSelect
                key={tabId}
                namespace={namespace}
                selected={namespaceSet}
                options={namespaceOptions}
                disabled={aksBusy}
                onChange={onChooseNamespace}
                onChangeMultiple={kind === "customInstances" ? undefined : onChooseNamespaceSet}
              />
            </div>
          )}
          {watchable && (
            <label className="flex items-center gap-1.5 text-xs text-weak">
              <input type="checkbox" checked={live} onChange={(event) => setLive(event.target.checked)} />
              {tr(en, "v27.kube.liveUpdates")}
              {live && !!watch.total && (
                <span
                  aria-live="polite"
                  className={watch.connected === watch.total ? "text-ok" : "text-weak"}
                >
                  {watch.total > 1
                    ? en
                      ? `· Watching ${watch.connected}/${watch.total}`
                      : `· 已监听 ${watch.connected}/${watch.total}`
                    : watch.connected
                      ? tr(en, "v27.kube.watching")
                      : watch.issues[0]?.[1].state === "denied"
                        ? tr(en, "v27.kube.accessRestricted")
                        : watch.issues.length
                          ? tr(en, "v27.kube.reconnecting")
                          : tr(en, "v27.kube.waitingForEvents")}
                </span>
              )}
            </label>
          )}
          {resource !== "overview" && (
            <KubernetesResourceSearch
              key={tabId}
              query={query}
              mode={searchMode}
              onSearch={setSearch}
              label={
                resource === "argoOverview"
                  ? tr(en, "v27.kube.searchArgoCd")
                  : resource === "fluxOverview"
                    ? tr(en, "v27.kube.searchFluxActivity")
                    : kind
                      ? en
                        ? `Search ${viewLabel}`
                        : `搜索 ${currentViewLabel}`
                      : tr(en, "v27.kube.searchWorkloads")
              }
              placeholder={
                resource === "argoOverview"
                  ? tr(en, "v27.kube.searchAttentionResourcesAndEvents")
                  : resource === "fluxOverview" || resource === "workloads"
                    ? tr(en, "v27.kube.searchEvents")
                    : kind || resource === "autoscalingOverview" || resource === "devicesOverview"
                      ? tr(en, "v27.kube.searchByNameOrProperty")
                      : tr(en, "v27.kube.searchWorkloads")
              }
            />
          )}
          <button type="button" className="toolbar-button" disabled={busy} onClick={onRefresh}>
            <RefreshCw size={14} aria-hidden="true" />
            {resource === "autoscalingOverview" || resource === "devicesOverview"
              ? tr(en, "kube.overview.refresh")
              : resource === "argoOverview"
                ? tr(en, "v27.kube.refreshArgoCdOverview")
                : resource === "fluxOverview"
                  ? tr(en, "v27.kube.refreshFluxOverview")
                  : resource === "workloads"
                    ? tr(en, "v27.kube.refreshWorkloadsOverview")
                    : resource === "overview"
                      ? hasOverview
                        ? tr(en, "v27.kube.refreshOverview")
                        : tr(en, "v27.kube.loadOverview")
                      : kind
                        ? en
                          ? `Refresh ${viewLabel}`
                          : `刷新 ${currentViewLabel}`
                        : en
                          ? `${page ? "Refresh" : "View"} ${resource === "pods" ? "Pods" : "Deployments"}`
                          : `${page ? "刷新" : "查看"} ${resource === "pods" ? "Pod" : "Deployment"}`}
          </button>
          <button
            title={tr(en, "v27.kube.createFromYaml")}
            aria-label={tr(en, "v27.kube.createFromYaml")}
            type="button"
            className="toolbar-button"
            disabled={busy || editing}
            onClick={onOpenCreateResource}
          >
            <Plus size={14} aria-hidden="true" />
            <span className="kube-secondary-label">{tr(en, "v27.kube.createFromYaml")}</span>
          </button>
          <button
            title={tr(en, "aiops.diagnoseCluster")}
            aria-label={tr(en, "aiops.diagnoseCluster")}
            type="button"
            className="toolbar-button"
            onClick={() => {
              const ctx = clusterScope(cluster, namespace).context;
              openAiOpsWorkbench({
                tab: "triage",
                kubeContexts: ctx ? [ctx] : undefined,
                autoRun: true,
              });
            }}
          >
            <Sparkles size={13} aria-hidden="true" />
            <span className="kube-secondary-label">{tr(en, "aiops.diagnoseCluster")}</span>
          </button>
          {cluster.profile && (
            <button
              type="button"
              className="toolbar-button ml-auto"
              disabled={busy}
              onClick={() => onRemoveAks(cluster.profile!)}
            >
              <Trash2 size={13} aria-hidden="true" />
              {tr(en, "v27.kube.removeAksConnection")}
            </button>
          )}
          {owner && !owner.linked && (
            <button
              type="button"
              className="toolbar-button min-w-0"
              disabled={busy}
              title={owner.name}
              onClick={() =>
                kind === "customInstances" ? onLoadResource("customDefinitions") : onReturnToObject(owner)
              }
            >
              <ArrowLeft size={14} className="shrink-0" aria-hidden="true" />
              {kind === "customInstances"
                ? tr(en, "v27.kube.backToResourceDefinitions")
                : en
                  ? `Back to ${localizeResourceLabel(owner.eventSource ?? "deployments", resourceLabel(owner.eventSource ?? "deployments"), true)}`
                  : `返回 ${resourceLabel(owner.eventSource ?? "deployments")}`}
              <span className="min-w-0 truncate text-weak" aria-hidden="true">
                {owner.name}
              </span>
            </button>
          )}
          {!clusterWide && !scopedOwner && namespaceError && (
            <details className="w-full text-xs text-warn">
              <summary className="cursor-pointer">{tr(en, "v27.kube.unableToLoadNamespaces")}</summary>
              <p className="my-1 text-weak">
                {en
                  ? 'If you know the name, choose "Enter namespace" from the namespace dropdown.'
                  : "知道名称时，可从命名空间下拉框选择「输入命名空间」。"}
              </p>
              <p className="my-1 break-words">{namespaceError}</p>
              <button type="button" className="toolbar-button" onClick={onRefreshNamespaces}>
                {tr(en, "v27.kube.reloadNamespaces")}
              </button>
            </details>
          )}
        </div>
      )}
      {contextPaused && (
        <div
          role="alert"
          className="flex shrink-0 flex-wrap items-center justify-between gap-2 border-b border-edge px-3 py-2 text-xs text-warn"
        >
          <span>
            {contextChanged
              ? tr(en, "v27.kube.theClusterConnectionInKubeconfig")
              : contextMissing
                ? tr(en, "v27.kube.theCurrentContextWasRemoved")
                : tr(en, "v27.kube.theCurrentContextHasRecovered")}
          </span>
          {contextChanged && latestContext && (
            <button
              type="button"
              className="toolbar-button"
              disabled={busy}
              onClick={() => onOpenClusterReconnect(latestContext)}
            >
              {tr(en, "v27.kube.reconnect")}
            </button>
          )}
          {!contextUnavailable && (
            <button type="button" className="toolbar-button" disabled={busy} onClick={onResumeContext}>
              {tr(en, "v27.kube.reloadResources")}
            </button>
          )}
          {contextMissing && !pane && (
            <button type="button" className="toolbar-button" onClick={onHome}>
              {tr(en, "v27.kube.backToClusterDirectory")}
            </button>
          )}
        </div>
      )}
    </>
  );
}
