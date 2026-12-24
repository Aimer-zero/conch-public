import {
  useEffect,
  useRef,
  useState,
  type CSSProperties,
  type Dispatch,
  type RefObject,
  type SetStateAction,
} from "react";
import {
  ArrowLeft,
  Columns2,
  ExternalLink,
  FileClock,
  FilePlus2,
  PanelRightOpen,
  Plus,
  TerminalSquare,
  X,
} from "lucide-react";
import { useI18nStore, tr } from "../../lib/i18n";
import type { KubeResourceLink, KubeScope, KubeTrackedRollout } from "../../lib/kube";
import type {
  KubeLogTransfer,
  KubeSavedToolSource,
  LogComparisonReference,
  RolloutTracking,
} from "../../lib/kubeWorkspace";
import { KubernetesAggregateLogs, type PeerLogQuery } from "./KubernetesAggregateLogs";
import type { IncidentDraftTarget, IncidentLogQuery } from "./KubernetesIncidentHandoff";
import { KubernetesLogComparisonSource, KubernetesLogConnectionSwitch } from "./KubernetesLogComparison";
import { KubernetesNodeShell } from "./KubernetesNodeShell";
import { KubernetesRestoredTool } from "./KubernetesRestoredTool";
import { KubernetesReviewLink } from "./KubernetesReviewLink";
import { KubernetesRolloutTracking } from "./KubernetesRolloutTracking";
import { KubernetesToolDock } from "./KubernetesToolDock";
import {
  KubernetesToolSurface,
  KubernetesToolTab,
  workspaceToolId,
  type ToolWorkspace,
} from "./KubernetesToolWorkspace";
import type { useDockResize } from "../useDockResize";
import {
  dockName,
  dockTargetLabel,
  teamClusterKey,
  type Cluster,
  type Dock,
  type PendingDock,
  type ToolTabs,
} from "./kubePanelTypes";

export interface ComparisonHandoff {
  targets: IncidentDraftTarget[];
  query: IncidentLogQuery;
  byScope: (IncidentDraftTarget & { scope: KubeScope })[][];
  key: string;
}

export interface KubeToolDockBarProps {
  docks: Dock[];
  bottomDocks: Dock[];
  dockActive: string;
  dockPinned: string;
  compactOpen: boolean;
  setToolTabs: Dispatch<SetStateAction<ToolTabs>>;
  toolPanel: RefObject<HTMLElement | null>;
  toolResize: ReturnType<typeof useDockResize>;
  activeDockButton: RefObject<HTMLButtonElement | null>;
  toolWorkspace: ToolWorkspace;
  toolState: { tools: { id: string; target?: string }[]; active: Record<string, string> };
  groupId: string;
  orderedGroups: string[];
  pane: boolean;
  detached: boolean;
  visible: boolean;
  busy: boolean;
  editing: boolean;
  contextPaused: boolean;
  returningWindow: boolean;
  openingWindow: boolean;
  toolTransferBlocked: boolean | undefined;
  waitingForSources: boolean;
  comparisonConnections: { value: string; label: string; context: string }[];
  comparisonHandoff: ComparisonHandoff | undefined;
  rolloutTracking: RolloutTracking[];
  logViews: RefObject<Map<string, NonNullable<KubeLogTransfer["view"]>>>;
  nodeViews: RefObject<Map<string, { namespace: string; image: string }>>;
  movedTerminals: RefObject<Set<string>>;
  peerLogQuery: (dock: Dock) => PeerLogQuery | undefined;
  dockConnection: (dock: Dock) => Cluster | undefined;
  dockClusterName: (dock: Dock) => string;
  toolSource: (dock: Dock) => KubeSavedToolSource | undefined;
  rolloutConnectionAvailable: (target: KubeScope) => boolean;
  onTransferTool: (id: string, destination?: string) => void;
  onMoveWindowTab: (dock?: Dock, terminal?: string, destination?: string) => Promise<void>;
  onOpenNativeWindow: (dock?: Dock, terminal?: string) => Promise<void>;
  onCloseDock: (id: string) => void;
  onComparisonReference: (comparison: ComparisonHandoff) => Promise<LogComparisonReference>;
  onSetHandoffLog: (value: { targets: IncidentDraftTarget[]; query: IncidentLogQuery }) => void;
  onResumeTool: (dock: Dock & PendingDock) => Promise<void>;
  onTerminalReceived: (dock: Dock, error?: string) => void;
  onSaveToolView: (dock: Dock) => void;
  onOpenResourceLink: (link: KubeResourceLink, connection?: KubeScope) => void;
  onCheckLogComparison: (dock: Dock, connection: string) => Promise<void>;
  onSwitchLogConnection: (dock: Dock, key: string) => Promise<void>;
  onRecoverRollout: (
    entry: RolloutTracking,
    mode: "rolloutRetry" | "rolloutRollback",
    tracked: KubeTrackedRollout,
  ) => void;
  onRemoveRollout: (id: string) => void;
  activeClusterName?: string;
  onQuickCreateYaml?: () => void;
  onQuickClusterShell?: (kind: "shell" | "k9s") => void;
}

export function KubeToolDockBar({
  docks,
  bottomDocks,
  dockActive,
  dockPinned,
  compactOpen,
  setToolTabs,
  toolPanel,
  toolResize,
  activeDockButton,
  toolWorkspace,
  toolState,
  groupId,
  orderedGroups,
  pane,
  detached,
  visible,
  busy,
  editing,
  contextPaused,
  returningWindow,
  openingWindow,
  toolTransferBlocked,
  waitingForSources,
  comparisonConnections,
  comparisonHandoff,
  rolloutTracking,
  logViews,
  nodeViews,
  movedTerminals,
  peerLogQuery,
  dockConnection,
  dockClusterName,
  toolSource,
  rolloutConnectionAvailable,
  onTransferTool,
  onMoveWindowTab,
  onOpenNativeWindow,
  onCloseDock,
  onComparisonReference,
  onSetHandoffLog,
  onResumeTool,
  onTerminalReceived,
  onSaveToolView,
  onOpenResourceLink,
  onCheckLogComparison,
  onSwitchLogConnection,
  onRecoverRollout,
  onRemoveRollout,
  activeClusterName,
  onQuickCreateYaml,
  onQuickClusterShell,
}: KubeToolDockBarProps) {
  const en = useI18nStore((s) => s.locale) === "en";
  const [quickOpen, setQuickOpen] = useState(false);
  const quickRef = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (!quickOpen) return;
    const onDown = (ev: MouseEvent) => {
      if (quickRef.current && !quickRef.current.contains(ev.target as Node)) {
        setQuickOpen(false);
      }
    };
    window.addEventListener("mousedown", onDown);
    return () => window.removeEventListener("mousedown", onDown);
  }, [quickOpen]);

  const hasQuickActions = !pane && !!activeClusterName && (onQuickClusterShell || onQuickCreateYaml);
  const renderQuickMenu = () =>
    hasQuickActions ? (
      <div ref={quickRef} className="relative flex shrink-0 items-center">
        <button
          type="button"
          className="toolbar-button px-1.5 text-[11px]"
          aria-label={tr(en, "kube.dockMenu.label")}
          title={tr(en, "kube.dockMenu.label")}
          aria-expanded={quickOpen}
          disabled={busy || editing || contextPaused}
          onClick={() => setQuickOpen((v) => !v)}
        >
          <Plus size={13} aria-hidden="true" />
        </button>
        {quickOpen && (
          <div
            role="menu"
            className="absolute bottom-full left-0 z-50 mb-1 w-52 rounded-lg border border-edge bg-panel p-1 text-xs shadow-2xl"
          >
            {onQuickClusterShell && (
              <>
                <button
                  type="button"
                  role="menuitem"
                  onClick={() => {
                    setQuickOpen(false);
                    onQuickClusterShell("shell");
                  }}
                  className="flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-left text-neutral-200 hover:bg-raised"
                >
                  <TerminalSquare size={13} className="shrink-0 text-weak" aria-hidden="true" />
                  <span className="truncate">{tr(en, "kube.dockMenu.clusterShell")}</span>
                </button>
                <button
                  type="button"
                  role="menuitem"
                  onClick={() => {
                    setQuickOpen(false);
                    onQuickClusterShell("k9s");
                  }}
                  className="flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-left text-neutral-200 hover:bg-raised"
                >
                  <TerminalSquare size={13} className="shrink-0 text-weak" aria-hidden="true" />
                  <span className="truncate">{tr(en, "kube.dockMenu.k9sTerminal")}</span>
                </button>
              </>
            )}
            {onQuickCreateYaml && (
              <button
                type="button"
                role="menuitem"
                onClick={() => {
                  setQuickOpen(false);
                  onQuickCreateYaml();
                }}
                className="flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-left text-neutral-200 hover:bg-raised"
              >
                <FilePlus2 size={13} className="shrink-0 text-weak" aria-hidden="true" />
                <span className="truncate">{tr(en, "kube.dockMenu.createYaml")}</span>
              </button>
            )}
          </div>
        )}
      </div>
    ) : null;

  return (
    <>
      {!bottomDocks.length && hasQuickActions && (
        <div
          aria-label={tr(en, "kube.dockMenu.label")}
          className="hidden h-7 shrink-0 items-center gap-2 border-t border-edge bg-sidebar px-2 text-[11px] text-weak md:flex"
        >
          {renderQuickMenu()}
          <span className="truncate text-[10px] text-neutral-500" title={activeClusterName}>
            {tr(en, "kube.dockMenu.clusterDockLabel")}
          </span>
        </div>
      )}
      {!!docks.length && (
        <section
          ref={toolPanel}
          data-compact-open={compactOpen && bottomDocks.length > 0}
          style={
            {
              ...(!bottomDocks.length ? { display: "none" } : {}),
              ...(toolResize.height === undefined ? {} : { "--kube-tool-height": `${toolResize.height}px` }),
            } as CSSProperties
          }
          className="kube-tool-tabs flex h-[48%] min-h-56 max-h-[420px] shrink-0 flex-col border-t border-edge bg-bg md:h-[var(--kube-tool-height,36%)] md:min-h-0 md:max-h-none"
          aria-label="工具标签"
        >
          <div
            {...toolResize.separator}
            className="sftp-resizer hidden shrink-0 md:block"
            title="上下拖动调整工具区高度 · 双击恢复默认"
          />
          <div className="flex min-h-8 shrink-0 overflow-x-auto border-b border-edge bg-sidebar">
            <button
              type="button"
              className="toolbar-button shrink-0 md:hidden"
              aria-label="返回资源详情"
              title="返回资源详情"
              onClick={() => setToolTabs((previous) => ({ ...previous, compactOpen: false }))}
            >
              <ArrowLeft size={14} aria-hidden="true" />
            </button>
            {renderQuickMenu()}
            {bottomDocks.map((dock) => (
              <div
                key={dock.id}
                className={`flex shrink-0 items-center border-r border-edge ${dockActive === dock.id ? "bg-raised" : ""}`}
              >
                <KubernetesToolTab
                  workspace={toolWorkspace}
                  id={workspaceToolId(groupId, dock.id)}
                  group={groupId}
                  groups={orderedGroups}
                  selected={dockActive === dock.id}
                  buttonRef={dockActive === dock.id ? activeDockButton : undefined}
                  disabled={!!toolTransferBlocked}
                  onMove={onTransferTool}
                  onSelect={() =>
                    setToolTabs((previous) => ({
                      ...previous,
                      active: dock.id,
                      pinned: dock.id === previous.pinned ? previous.active : previous.pinned,
                    }))
                  }
                />
                {!pane &&
                  dockActive === dock.id &&
                  dock.tool !== "restore" &&
                  dock.tool !== "shell" &&
                  dock.tool !== "attach" &&
                  dock.tool !== "nodeShell" && (
                    <button
                      className="toolbar-button"
                      aria-label={detached ? "移回日志到主窗口" : "在独立窗口打开日志"}
                      title={detached ? "移回日志到主窗口" : "在独立窗口打开日志"}
                      disabled={busy || editing || returningWindow || openingWindow || !dock.connectionId}
                      onClick={() => void (detached ? onMoveWindowTab(dock) : onOpenNativeWindow(dock))}
                    >
                      {detached ? (
                        <PanelRightOpen size={13} aria-hidden="true" />
                      ) : (
                        <ExternalLink size={13} aria-hidden="true" />
                      )}
                    </button>
                  )}
                <button
                  className="toolbar-button"
                  aria-label={`关闭标签 ${dockName(dock)} · ${dockTargetLabel(dock)}`}
                  onClick={() => onCloseDock(dock.id)}
                >
                  <X size={12} />
                </button>
              </div>
            ))}
            {comparisonHandoff && (
              <>
                <KubernetesReviewLink
                  kind="log-comparison"
                  label="原日志对比链接"
                  key={comparisonHandoff.key}
                  disabled={busy || editing}
                  reference={() => onComparisonReference(comparisonHandoff)}
                />
                <button
                  type="button"
                  className="toolbar-button shrink-0"
                  disabled={busy || editing}
                  onClick={() => onSetHandoffLog(comparisonHandoff)}
                >
                  <FileClock size={14} aria-hidden="true" />
                  交接这次对比
                </button>
              </>
            )}
            {bottomDocks.length > 1 && (
              <button
                className="toolbar-button ml-auto"
                aria-label="并排显示工具"
                title="固定当前工具，切换另一个标签即可并排"
                aria-pressed={!!dockPinned}
                onClick={() =>
                  setToolTabs((previous) =>
                    previous.pinned
                      ? { ...previous, pinned: "" }
                      : {
                          ...previous,
                          pinned: previous.active,
                          active: bottomDocks.find((dock) => dock.id !== previous.active)!.id,
                        },
                  )
                }
              >
                <Columns2 size={15} />
              </button>
            )}
          </div>
          <div className="flex min-h-0 flex-1 flex-col md:flex-row">
            {docks.map((dock) => {
              const connection = dockConnection(dock);
              const toolId = workspaceToolId(groupId, dock.id);
              const destination = toolState.tools.find((tool) => tool.id === toolId)?.target;
              const shown = destination
                ? toolState.active[destination] === toolId
                : dock.id === dockActive || dock.id === dockPinned;
              const source = toolSource(dock);
              return (
                <KubernetesToolSurface
                  key={dock.id}
                  workspace={toolWorkspace}
                  id={toolId}
                  origin={groupId}
                  title={`${dockName(dock)} · ${dockTargetLabel(dock)}`}
                  detail={[dockClusterName(dock), dock.scope.namespace, dockTargetLabel(dock)]
                    .filter(Boolean)
                    .join(" / ")}
                  saved={
                    source && {
                      id: dock.id,
                      origin: groupId,
                      active: dock.id === dockActive,
                      pinned: dock.id === dockPinned,
                      mainActive: false,
                      source,
                    }
                  }
                  terminal={
                    dock.tool === "shell" ||
                    dock.tool === "attach" ||
                    dock.tool === "nodeShell" ||
                    (dock.tool === "restore" && !("log" in dock.restore))
                  }
                  active={shown}
                  onClose={() => onCloseDock(dock.id)}
                >
                  {dock.tool === "restore" ? (
                    <KubernetesRestoredTool
                      source={dock.restore}
                      waitingForSources={waitingForSources}
                      onResume={() => onResumeTool(dock)}
                    />
                  ) : "pod" in dock ? (
                    <KubernetesToolDock
                      {...dock}
                      peerQuery={dock.tool === "aggregate" ? peerLogQuery(dock) : undefined}
                      visible={visible && shown}
                      clusterName={dockClusterName(dock)}
                      onClose={() => onCloseDock(dock.id)}
                      onIncident={
                        dock.connectionId
                          ? (query) =>
                              onSetHandoffLog({
                                query,
                                targets: [
                                  {
                                    namespace: dock.scope.namespace,
                                    pod: dock.pod.name,
                                    uid: dock.pod.uid,
                                    container: query.container,
                                    scope: dock.scope,
                                    clusterLabel: dockClusterName(dock),
                                  },
                                ],
                              })
                          : undefined
                      }
                      moving={busy || editing || returningWindow || openingWindow}
                      onMove={
                        !pane && dock.connectionId
                          ? (sid, dest) =>
                              dest === "new"
                                ? onOpenNativeWindow(dock, sid)
                                : onMoveWindowTab(dock, sid, dest)
                          : undefined
                      }
                      onHandoff={(error) => onTerminalReceived(dock, error)}
                      shouldCloseTerminal={() => !movedTerminals.current.delete(dock.id)}
                      onView={(view) => {
                        logViews.current.set(dock.id, view);
                        onSaveToolView(dock);
                      }}
                    />
                  ) : "node" in dock ? (
                    <KubernetesNodeShell
                      scope={dock.scope}
                      target={dock.node}
                      handoff={dock.handoff}
                      nodeShell={dock.nodeShell}
                      initialImage={dock.initialImage}
                      onView={(view) => {
                        nodeViews.current.set(dock.id, view);
                        onSaveToolView(dock);
                      }}
                      onJob={(job) =>
                        onOpenResourceLink(
                          { ...job, kind: "Job" },
                          { ...dock.scope, namespace: job.namespace },
                        )
                      }
                      moving={busy || editing || returningWindow || openingWindow}
                      onMove={
                        !pane && dock.connectionId
                          ? (sid, dest) =>
                              dest === "new"
                                ? onOpenNativeWindow(dock, sid)
                                : onMoveWindowTab(dock, sid, dest)
                          : undefined
                      }
                      onHandoff={(error) => onTerminalReceived(dock, error)}
                      shouldCloseTerminal={() => !movedTerminals.current.delete(dock.id)}
                    />
                  ) : dock.comparison ? (
                    <KubernetesLogComparisonSource
                      name={`${dock.comparison.label} · ${dock.clusterName}`}
                      initialConnection={dock.comparison.key}
                      connections={comparisonConnections}
                      checking={dock.comparison.checking}
                      error={dock.comparison.error}
                      onCheck={(conn) => void onCheckLogComparison(dock, conn)}
                    />
                  ) : (
                    <KubernetesAggregateLogs
                      peerQuery={!dock.archive && !dock.selection ? peerLogQuery(dock) : undefined}
                      visible={visible && shown}
                      scope={dock.scope}
                      target={dock.workload}
                      controller={dock.controller}
                      archive={dock.archive}
                      selection={dock.selection}
                      around={dock.around}
                      clusterName={dockClusterName(dock)}
                      onClose={() => onCloseDock(dock.id)}
                      initialView={
                        dock.initialView && "mode" in dock.initialView ? dock.initialView : undefined
                      }
                      launchTime={
                        dock.initialView && (dock.archive || dock.expectedClusterUid)
                          ? undefined
                          : dock.launchTime
                      }
                      expectedClusterUid={dock.expectedClusterUid}
                      connectionControl={
                        (dock.archive || dock.expectedClusterUid) && (
                          <KubernetesLogConnectionSwitch
                            current={connection && teamClusterKey(connection)}
                            connections={comparisonConnections}
                            onSwitch={(key) => onSwitchLogConnection(dock, key)}
                          />
                        )
                      }
                      onIncident={
                        dock.connectionId && (dock.archive?.pod || dock.selection)
                          ? (query, sources) => {
                              onSetHandoffLog({
                                query,
                                targets: sources.map(({ namespace, name, uid, container }) => ({
                                  namespace,
                                  pod: name,
                                  uid,
                                  container,
                                  scope: { ...dock.scope, namespace },
                                  clusterLabel: dockClusterName(dock),
                                  clusterUid: dock.archive?.clusterUid ?? dock.expectedClusterUid,
                                })),
                              });
                            }
                          : undefined
                      }
                      onView={(view) => {
                        logViews.current.set(dock.id, view);
                        onSaveToolView(dock);
                      }}
                    />
                  )}
                </KubernetesToolSurface>
              );
            })}
          </div>
        </section>
      )}
      {!!rolloutTracking.length && (
        <KubernetesRolloutTracking
          entries={rolloutTracking}
          available={rolloutConnectionAvailable}
          onOpen={
            busy || editing || contextPaused
              ? undefined
              : ({ scope, target }, evidence) =>
                  onOpenResourceLink(
                    evidence ?? { ...target, kind: "Rollout", namespace: scope.namespace },
                    scope,
                  )
          }
          onRecover={busy || editing || contextPaused ? undefined : onRecoverRollout}
          onRemove={onRemoveRollout}
        />
      )}
    </>
  );
}
