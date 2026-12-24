import { useMemo, useState, type ReactNode } from "react";
import {
  Cable,
  Columns3,
  FileClock,
  FileCode,
  Layers2,
  PanelRightOpen,
  RefreshCw,
  ScrollText,
  TerminalSquare,
  Trash2,
  Undo2,
} from "lucide-react";
import { ipc } from "../../lib/ipc";
import { useI18n } from "../../lib/i18n";
import { clearCrdCustomColumns, getCrdCustomColumns, setCrdCustomColumns } from "../../lib/kubeCrdColumns";
import { KubeCrdColumnsDialog } from "./KubeCrdColumnsDialog";
import {
  filterCrdsByEcosystem,
  summarizeCrdEcosystems,
  type CrdEcosystemId,
} from "../../lib/kubeCrdEcosystem";
import "../../styles/kube-m6.css";
import {
  kubeFluxViews,
  type KubeArgoBatchAction,
  type KubeDeployment,
  type KubeLogController,
  type KubePage,
  type KubePodLink,
  type KubePodRef,
  type KubeResourceKind,
  type KubeResourceLink,
  type KubeResourceRow,
  type KubeScope,
} from "../../lib/kube";
import type { KubeSearchMode } from "../../lib/kubeResourceSearch";
import { isEventSource, type ResourceTarget } from "../../lib/kubeWorkspace";
import { argoBatchActions } from "./KubernetesArgoBatch";
import { KubernetesArgoDiagnostics } from "./KubernetesArgoDiagnostics";
import { KubernetesArgoWeb } from "./KubernetesArgoWeb";
import { KubernetesConfigValues } from "./KubernetesConfigValues";
import { KubernetesControllerRevisions } from "./KubernetesControllerRevisions";
import { KubeProperty } from "./KubernetesDrawer";
import { KubernetesFluxDiagnostics } from "./KubernetesFluxDiagnostics";
import type { FluxOwnerWorkload } from "./KubernetesFluxOwner";
import { KubernetesKedaAuthConsumers } from "./KubernetesKedaAuthConsumers";
import { KubernetesExternalSecretImpact } from "./KubernetesExternalSecretImpact";
import { KubernetesHpaHistory } from "./KubernetesHpaHistory";
import { KubernetesScalingChain } from "./KubernetesScalingChain";
import { KubernetesGatewayRoutes } from "./KubernetesGatewayRoutes";
import { KubernetesHelmDetails } from "./KubernetesHelmDetails";
import { KubernetesHelmInstall } from "./KubernetesHelmInstall";
import { KubeHelmRepoManager } from "./KubeHelmRepoManager";
import {
  KubernetesArgoOwner,
  KubernetesGitOpsChildren,
  KubernetesGitOpsDiff,
  KubernetesGitOpsInventory,
  KubernetesRolloutRevisions,
  KubernetesVulnerabilityDetail,
} from "./KubernetesIntegrations";
import { KubernetesMetricHistory } from "./KubernetesMetricHistory";
import { KubernetesMetrics } from "./KubernetesMetrics";
import { KubernetesNodeConditions, KubernetesNodeDetails } from "./KubernetesNodeDetails";
import {
  KubernetesAnalysisRecovery,
  KubernetesObjectActions,
  argoActions,
  canRollbackRollout,
  canRetryRollout,
  cronJobActions,
  isKedaResource,
  kedaActions,
  deletableResourceKinds,
  fluxActions,
  fluxResourceKinds,
  networkResourceKinds,
  rolloutActions,
  storageResourceKinds,
  type ResourceAction,
} from "./KubernetesObjectActions";
import { KubernetesPortForward } from "./KubernetesPodDetails";
import { KubernetesNodeDevices, KubernetesRelatedResources } from "./KubernetesRelatedResources";
import { KubernetesResourceEvents } from "./KubernetesResourceEvents";
import { KubernetesResourceTable, kubeResourceViews } from "./KubernetesResourceTable";
import { KubernetesRouteGrants } from "./KubernetesRouteGrants";
import { KubernetesRowActions } from "./KubernetesRowActions";
import { KubernetesSecretValues } from "./KubernetesSecretValues";
import { KubernetesServiceGatewayRefs } from "./KubernetesServiceGatewayRefs";
import { KubernetesVolumeAttachments } from "./KubernetesVolumeAttachments";
import type { useKubernetesClaimUsage } from "./useKubernetesClaimUsage";
import type { useKubernetesNodeUsage } from "./useKubernetesNodeUsage";
import {
  clusterKey,
  clusterLabel,
  clusterScope,
  logControllers,
  type Cluster,
  type DockInput,
  type Resource,
  type YamlEditor,
} from "./kubePanelTypes";

export interface KubeResourceTableViewProps {
  kind: KubeResourceKind;
  resourceRows: KubePage<KubeResourceRow>;
  scope: KubeScope;
  context: string;
  profile: string | undefined;
  activeClusterName: string;
  tabId: string;
  namespace: string;
  namespaces: string[];
  namespaceSet: string[];
  namespaceError: string;
  clusterWide: boolean;
  owner: ResourceTarget | undefined;
  query: string;
  searchMode: KubeSearchMode;
  selected: string;
  relatedPod: boolean;
  serviceForward: string;
  setServiceForward: (updater: string | ((value: string) => string)) => void;
  checked: string[];
  setChecked: (uids: string[]) => void;
  argoBatchRows: KubeResourceRow[];
  live: boolean;
  busy: boolean;
  editing: boolean;
  contextPaused: boolean;
  hasSharedLogTime: boolean;
  sharedController: KubeLogController | undefined;
  claimUsage: ReturnType<typeof useKubernetesClaimUsage>;
  nodeUsage: ReturnType<typeof useKubernetesNodeUsage>;
  fluxWorkload: FluxOwnerWorkload | undefined;
  showFlux: boolean | undefined;
  routeGrantRevision: number;
  connectedClusters: Cluster[];
  drawerMount: HTMLElement | null;
  read: <T>(
    label: string,
    load: (active: () => boolean) => Promise<T>,
    apply?: (value: T) => void,
  ) => Promise<void>;
  fluxOwnerCell: (
    row: KubeDeployment | KubeResourceRow,
    workload: FluxOwnerWorkload,
    location?: string,
  ) => ReactNode;
  sharedLogRowActions: (menu: ReactNode, source: DockInput) => ReactNode;
  resourceLogAction: (
    target: KubeResourceLink,
    around?: string,
    connection?: KubeScope,
    compact?: boolean,
  ) => ReactNode;
  eventLogAction: (row: KubeResourceRow) => ReactNode;
  onToggleBatchRow: (uid: string) => void;
  onOpenArgoBatch: (action: KubeArgoBatchAction, rows: KubeResourceRow[]) => void;
  onSelectRow: (uid: string) => void;
  onSelectRowOnly: (uid: string) => void;
  onOpenResourceLink: (link: KubeResourceLink, connection?: KubeScope) => void;
  onOpenObjectAction: (
    kind: KubeResourceKind,
    row: KubeResourceRow,
    mode: ResourceAction,
    analysisRun?: KubePodRef,
  ) => void;
  onOpenResourceTab: (
    next: Resource,
    options?: { target?: ResourceTarget; keepScope?: boolean; inNamespace?: string },
  ) => void;
  onOpenDock: (input: DockInput) => void;
  onOpenYaml: (editor: YamlEditor) => void;
  onRefreshObject: (kind: KubeResourceKind) => void;
  onSetCreateResource: (state: {
    scope: KubeScope;
    clusterName: string;
    initialDraft?: string;
    notice?: string;
  }) => void;
  onOpenRelatedPod: (item: KubePodLink) => void;
  onRefreshNamespaces: () => void;
  onChooseNamespace: (value: string, next?: Resource) => void;
  onLoadResource: (next: Resource, target?: ResourceTarget) => void;
  crdEcosystem?: CrdEcosystemId | "all";
  onChangeCrdEcosystem?: (eco: CrdEcosystemId | "all") => void;
}

export function KubeResourceTableView({
  kind,
  resourceRows,
  scope,
  context,
  profile,
  activeClusterName,
  tabId,
  namespace,
  namespaces,
  namespaceSet,
  namespaceError,
  clusterWide,
  owner,
  query,
  searchMode,
  selected,
  relatedPod,
  serviceForward,
  setServiceForward,
  checked,
  setChecked,
  argoBatchRows,
  live,
  busy,
  editing,
  contextPaused,
  hasSharedLogTime,
  sharedController,
  claimUsage,
  nodeUsage,
  fluxWorkload,
  showFlux,
  routeGrantRevision,
  connectedClusters,
  drawerMount,
  read,
  fluxOwnerCell,
  sharedLogRowActions,
  resourceLogAction,
  eventLogAction,
  onToggleBatchRow,
  onOpenArgoBatch,
  onSelectRow,
  onSelectRowOnly,
  onOpenResourceLink,
  onOpenObjectAction,
  onOpenResourceTab,
  onOpenDock,
  onOpenYaml,
  onRefreshObject,
  onSetCreateResource,
  onOpenRelatedPod,
  onRefreshNamespaces,
  onChooseNamespace,
  onLoadResource,
  crdEcosystem,
  onChangeCrdEcosystem,
}: KubeResourceTableViewProps) {
  const { t } = useI18n();
  const [localCrdEcosystem, setLocalCrdEcosystem] = useState<CrdEcosystemId | "all">("all");
  const activeCrdEcosystem = crdEcosystem ?? localCrdEcosystem;
  const setActiveCrdEcosystem = onChangeCrdEcosystem ?? setLocalCrdEcosystem;

  const crdSummary = useMemo(
    () => (kind === "customDefinitions" ? summarizeCrdEcosystems(resourceRows.items) : null),
    [kind, resourceRows.items],
  );
  const [crdColumnsOpen, setCrdColumnsOpen] = useState(false);
  const [crdColumnsRev, setCrdColumnsRev] = useState(0);
  const activeCrdColumns = useMemo(
    () => (kind === "customInstances" && owner?.name ? getCrdCustomColumns(owner.name) : []),
    [kind, owner?.name, crdColumnsRev],
  );

  const effectiveResourceRows = useMemo(() => {
    if (kind !== "customDefinitions" || activeCrdEcosystem === "all") return resourceRows;
    return {
      ...resourceRows,
      items: filterCrdsByEcosystem(resourceRows.items, activeCrdEcosystem),
    };
  }, [kind, resourceRows, activeCrdEcosystem]);

  return (
    <>
      {(kind === "helmCharts" || kind === "helmReleases") && (
        <KubeHelmRepoManager onReposChanged={() => onRefreshObject(kind)} />
      )}
      {kind === "customDefinitions" && crdSummary && (
        <div
          role="group"
          aria-label="CRD 生态快捷分组"
          className="flex flex-wrap items-center gap-1.5 border-b border-edge bg-sidebar/60 px-4 py-2 text-xs"
        >
          <button
            type="button"
            aria-pressed={activeCrdEcosystem === "all"}
            onClick={() => setActiveCrdEcosystem("all")}
            className={`kube-crd-pill inline-flex items-center gap-1 rounded-full px-2.5 py-0.5 text-[11px] font-medium ${
              activeCrdEcosystem === "all" ? "kube-crd-pill-active" : ""
            }`}
          >
            全部
            <span className="tabular-nums opacity-80">({crdSummary.total})</span>
          </button>
          {crdSummary.groups.map((group) => (
            <button
              key={group.id}
              type="button"
              aria-pressed={activeCrdEcosystem === group.id}
              onClick={() => setActiveCrdEcosystem(group.id)}
              className={`kube-crd-pill inline-flex items-center gap-1 rounded-full px-2.5 py-0.5 text-[11px] font-medium ${
                activeCrdEcosystem === group.id ? "kube-crd-pill-active" : ""
              }`}
            >
              {group.shortLabel}
              <span className="tabular-nums opacity-80">({group.count})</span>
            </button>
          ))}
        </div>
      )}
      <KubernetesResourceTable
        key={kind}
        drawerMount={drawerMount}
        kind={kind}
        scope={scope}
        page={effectiveResourceRows}
        query={query}
        searchMode={searchMode}
        selected={relatedPod ? "" : selected}
        showNamespace={!clusterWide && (!namespace || !!namespaceSet.length)}
        claimUsage={kind === "persistentVolumeClaims" && !owner ? claimUsage : undefined}
        nodeUsage={kind === "nodes" ? nodeUsage : undefined}
        wideActions={hasSharedLogTime && !!sharedController}
        checked={kind === "argoApplications" ? checked : undefined}
        onCheck={kind === "argoApplications" && !owner?.linked ? onToggleBatchRow : undefined}
        batchToolbar={
          kind === "customInstances" && owner?.name ? (
            <button
              type="button"
              className="toolbar-button ml-auto"
              disabled={busy}
              onClick={() => setCrdColumnsOpen(true)}
            >
              <Columns3 size={13} aria-hidden="true" />
              {activeCrdColumns.length > 0 ? `自定义列 (${activeCrdColumns.length})` : "自定义列"}
            </button>
          ) : kind === "argoApplications" && !!checked.length ? (
            <>
              <p className="text-xs text-weak">
                {argoBatchRows.length} 项已选{checked.length === 20 && " · 已到本批上限"}
              </p>
              {argoBatchActions.map(({ action, label }) => (
                <button
                  key={action}
                  className="toolbar-button"
                  disabled={busy || editing || !argoBatchRows.length}
                  onClick={() => onOpenArgoBatch(action, argoBatchRows)}
                >
                  {label}
                </button>
              ))}
              <button className="toolbar-button" disabled={editing} onClick={() => setChecked([])}>
                取消选择
              </button>
            </>
          ) : undefined
        }
        onSelect={onSelectRow}
        renderBeforeProperties={
          kind === "nodes"
            ? (row) => <KubernetesNodeConditions node={row.node} />
            : kind === "argoApplications"
              ? (row) => (
                  <KubernetesArgoDiagnostics
                    key={row.uid}
                    scope={{ ...scope, namespace: row.namespace }}
                    row={row}
                    connections={connectedClusters
                      .filter((item) => item.connectionId)
                      .map((item) => ({
                        key: clusterKey(item),
                        label: clusterLabel(item),
                        server: item.server,
                        scope: clusterScope(item, ""),
                      }))}
                    disabled={busy || editing || contextPaused}
                    onOpen={onOpenResourceLink}
                    renderLogs={(target, connection, around) =>
                      editing ? null : resourceLogAction(target, around, connection)
                    }
                  />
                )
              : kind === "argoRollouts"
                ? (row) => (
                    <KubernetesGitOpsChildren
                      key={row.uid}
                      scope={{ ...scope, namespace: row.namespace }}
                      row={row}
                      onOpen={onOpenResourceLink}
                      onRetry={
                        !busy && !contextPaused && !editing && canRetryRollout(row)
                          ? () => onOpenObjectAction(kind, row, "rolloutRetry")
                          : undefined
                      }
                      onRollback={
                        !busy && !contextPaused && !editing && canRollbackRollout(row)
                          ? () => onOpenObjectAction(kind, row, "rolloutRollback")
                          : undefined
                      }
                    />
                  )
                : kind === "argoAnalysisRuns"
                  ? (row) =>
                      row.attention && (
                        <KubernetesAnalysisRecovery
                          key={JSON.stringify([scope.connectionId, row.uid, row.resourceVersion])}
                          run={row}
                          scope={{ ...scope, namespace: row.namespace }}
                          unavailable={busy || contextPaused || editing}
                          onRecover={(rolloutTarget, mode) =>
                            onOpenObjectAction("argoRollouts", rolloutTarget, mode, {
                              name: row.name,
                              uid: row.uid,
                            })
                          }
                        />
                      )
                  : isEventSource(kind) && Object.values(kubeFluxViews).some((value) => value === kind)
                    ? (row) => (
                        <KubernetesFluxDiagnostics
                          key={row.uid}
                          scope={{ ...scope, namespace: row.namespace }}
                          kind={kind}
                          row={row}
                          busy={busy || editing}
                          onOpen={onOpenResourceLink}
                          onEvents={() =>
                            onOpenResourceTab("events", {
                              target: {
                                name: row.name,
                                uid: row.uid,
                                namespace: row.namespace,
                                eventSource: kind,
                              },
                            })
                          }
                        />
                      )
                    : undefined
        }
        renderEvents={
          isEventSource(kind) && !Object.values(kubeFluxViews).some((value) => value === kind)
            ? (row) => (
                <KubernetesResourceEvents
                  key={JSON.stringify([context, profile, scope.connectionId, row.namespace, row.uid])}
                  scope={{ ...scope, namespace: kubeResourceViews[kind].clusterWide ? "" : row.namespace }}
                  target={row}
                  live={live && !contextPaused}
                  busy={busy || editing || contextPaused}
                  onAll={() =>
                    onOpenResourceTab("events", {
                      target: { name: row.name, uid: row.uid, namespace: row.namespace, eventSource: kind },
                    })
                  }
                />
              )
            : undefined
        }
        fluxCell={fluxWorkload && showFlux ? (row) => fluxOwnerCell(row, fluxWorkload) : undefined}
        renderProperties={(row) => (
          <>
            <KubernetesArgoOwner
              scope={{ ...scope, namespace: row.namespace }}
              target={row}
              busy={busy || contextPaused || editing}
              onOpen={onOpenResourceLink}
            />
            {fluxWorkload && !!row.fluxOwners?.length && (
              <KubeProperty label="所属 Flux 对象">{fluxOwnerCell(row, fluxWorkload, "detail")}</KubeProperty>
            )}
          </>
        )}
        renderRowActions={
          kind === "externalSecrets" ||
          isKedaResource(kind) ||
          kind === "customDefinitions" ||
          deletableResourceKinds.has(kind) ||
          storageResourceKinds.has(kind) ||
          logControllers[kind] ||
          kind === "argoRollouts" ||
          kind === "argoApplications" ||
          fluxResourceKinds.has(kind)
            ? (row) => {
                if (kind === "customDefinitions") {
                  return (
                    <button
                      type="button"
                      className="toolbar-button text-accent"
                      aria-label={`查看实例 ${row.name}`}
                      title="查看此 CRD 的资源实例"
                      disabled={busy || contextPaused || editing}
                      onClick={() =>
                        onLoadResource("customInstances", {
                          name: row.name,
                          uid: row.uid,
                          clusterWide: row.columns[2] === "Cluster",
                        })
                      }
                    >
                      <Layers2 size={13} aria-hidden="true" />
                      查看实例
                    </button>
                  );
                }
                const menu = (
                  <div className={kind === "argoRollouts" ? "inline-flex items-center gap-1" : "contents"}>
                    {kind === "argoRollouts" && canRetryRollout(row) && (
                      <button
                        type="button"
                        className="toolbar-button text-accent"
                        aria-label={`重试发布 ${row.name}`}
                        disabled={busy || contextPaused || editing}
                        onClick={() => onOpenObjectAction(kind, row, "rolloutRetry")}
                      >
                        <RefreshCw size={13} aria-hidden="true" />
                        重试
                      </button>
                    )}
                    {kind === "argoRollouts" && !canRetryRollout(row) && canRollbackRollout(row) && (
                      <button
                        type="button"
                        className="toolbar-button text-accent"
                        title="回退到稳定版本"
                        aria-label={`回退到稳定版本 ${row.name}`}
                        disabled={busy || contextPaused || editing}
                        onClick={() => onOpenObjectAction(kind, row, "rolloutRollback")}
                      >
                        <Undo2 size={13} aria-hidden="true" />
                        回退
                      </button>
                    )}
                    <KubernetesRowActions
                      name={row.name}
                      disabled={busy || contextPaused}
                      actions={[
                        { label: "查看详情", icon: PanelRightOpen, run: () => onSelectRowOnly(row.uid) },
                        ...kedaActions(kind, row, (mode) => onOpenObjectAction(kind, row, mode)),
                        ...(kind === "externalSecrets"
                          ? [
                              {
                                label: "请求立即同步",
                                icon: RefreshCw,
                                run: () => onOpenObjectAction(kind, row, "externalSecretRefresh"),
                              },
                            ]
                          : []),
                        ...(kind === "cronJobs"
                          ? cronJobActions(row, (mode) => onOpenObjectAction(kind, row, mode))
                          : []),
                        ...(kind === "argoRollouts"
                          ? rolloutActions(row, (mode) => onOpenObjectAction(kind, row, mode))
                          : []),
                        ...(kind === "argoApplications"
                          ? argoActions(row, (mode) => onOpenObjectAction(kind, row, mode))
                          : []),
                        ...(fluxResourceKinds.has(kind)
                          ? fluxActions(kind, row, (mode) => onOpenObjectAction(kind, row, mode))
                          : []),
                        ...(logControllers[kind]
                          ? [
                              {
                                label: "Pod 日志",
                                icon: ScrollText,
                                run: () =>
                                  onOpenDock({
                                    workload: row,
                                    controller: logControllers[kind],
                                    scope: { ...scope, namespace: row.namespace },
                                    tool: "workloadLogs",
                                  }),
                              },
                            ]
                          : []),
                        ...(isKedaResource(kind) ||
                        kind === "externalSecrets" ||
                        kind === "argoRollouts" ||
                        kind === "argoApplications" ||
                        fluxResourceKinds.has(kind)
                          ? []
                          : [
                              {
                                label: "查看 / 编辑 YAML",
                                icon: FileCode,
                                run: () =>
                                  onOpenYaml({
                                    type: "object",
                                    kind,
                                    row,
                                    scope: { ...scope, namespace: row.namespace },
                                    clusterName: activeClusterName,
                                    tabId,
                                  }),
                              },
                            ]),
                        ...(deletableResourceKinds.has(kind)
                          ? [
                              {
                                label: "删除",
                                icon: Trash2,
                                run: () => onOpenObjectAction(kind, row, "delete"),
                              },
                            ]
                          : []),
                      ]}
                    />
                  </div>
                );
                return sharedController
                  ? sharedLogRowActions(menu, {
                      tool: "workloadLogs",
                      controller: sharedController,
                      workload: row,
                      scope: { ...scope, namespace: row.namespace },
                    })
                  : menu;
              }
            : undefined
        }
        renderActions={(row) => {
          const targetScope = {
            ...scope,
            namespace: kubeResourceViews[kind].clusterWide ? "" : row.namespace || namespace,
          };
          return (
            <>
              <KubernetesObjectActions
                key={row.uid}
                kind={kind}
                row={row}
                clusterName={activeClusterName}
                scope={targetScope}
                onEdit={() =>
                  onOpenYaml({
                    type: "object",
                    kind,
                    row,
                    scope: targetScope,
                    clusterName: activeClusterName,
                    tabId,
                  })
                }
                onAction={(mode) => onOpenObjectAction(kind, row, mode)}
                unavailable={busy || contextPaused || editing}
                onChanged={() => onRefreshObject(kind)}
              />
              {kind === "events" && eventLogAction(row)}
              {kind === "nodes" && (
                <button
                  className="toolbar-button"
                  disabled={busy || contextPaused || editing}
                  onClick={() => onOpenDock({ node: row, scope, tool: "nodeShell" })}
                >
                  <TerminalSquare size={14} aria-hidden="true" />
                  节点 Shell
                </button>
              )}
              {logControllers[kind] && (
                <button
                  type="button"
                  className="toolbar-button"
                  disabled={busy || contextPaused}
                  onClick={() =>
                    onOpenDock({
                      workload: row,
                      controller: logControllers[kind],
                      scope: targetScope,
                      tool: "workloadLogs",
                    })
                  }
                >
                  <ScrollText size={14} aria-hidden="true" />
                  Pod 日志
                </button>
              )}
              {isEventSource(kind) && !Object.values(kubeFluxViews).some((value) => value === kind) && (
                <button
                  type="button"
                  className="toolbar-button"
                  disabled={busy || editing || contextPaused}
                  onClick={() =>
                    onOpenResourceTab("events", {
                      target: { name: row.name, uid: row.uid, namespace: row.namespace, eventSource: kind },
                    })
                  }
                >
                  <FileClock size={14} aria-hidden="true" />
                  查看事件
                </button>
              )}
              {kind === "services" && (
                <button
                  className="toolbar-button"
                  onClick={() => setServiceForward((value) => (value ? "" : row.uid))}
                >
                  <Cable size={14} />
                  端口转发
                </button>
              )}
            </>
          );
        }}
        renderMetrics={
          kind === "nodes"
            ? (row) => (
                <KubernetesMetrics
                  inspector
                  key={row.uid}
                  scope={{ ...scope, namespace: "" }}
                  target={{ kind: "node", name: row.name, uid: row.uid }}
                  node={row.node}
                />
              )
            : undefined
        }
        renderDetail={(row) => {
          const referencesLabel =
            kind === "kedaScaledObjects" || kind === "kedaScaledJobs"
              ? "触发器认证"
              : storageResourceKinds.has(kind)
                ? "关联存储资源"
                : networkResourceKinds.has(kind) || kind === "ingresses"
                  ? "关联网络资源"
                  : kind === "leases" ||
                      kind === "controllerRevisions" ||
                      kind === "verticalPodAutoscalers" ||
                      kind === "csiNodes" ||
                      kind === "mutatingWebhookConfigurations" ||
                      kind === "validatingWebhookConfigurations" ||
                      kind === "validatingAdmissionPolicyBindings" ||
                      kind === "volumeAttachments"
                    ? "关联资源"
                    : kind === "resourceClaims" ||
                        kind === "resourceClaimTemplates" ||
                        kind === "resourceSlices"
                      ? "关联设备资源"
                      : "关联分析模板";
          const referenceList = row.references?.length ? (
            <section aria-label={referencesLabel} className="mt-4 space-y-2 border-t border-edge pt-3">
              <h4 className="font-semibold">{referencesLabel}</h4>
              <ul className="divide-y divide-edge">
                {row.references.map((link) => (
                  <li
                    key={`${link.kind}/${link.namespace}/${link.name}`}
                    className="flex flex-wrap items-center justify-between gap-2 py-2"
                  >
                    <button
                      type="button"
                      className="kube-resource-link break-all text-left"
                      onClick={() => onOpenResourceLink(link)}
                    >
                      {link.name}
                    </button>
                    <div className="flex flex-wrap items-center gap-2">
                      <span className="text-weak">
                        {link.kind} · {link.namespace || "集群范围"}
                      </span>
                      {link.kind === "Pod" && resourceLogAction(link)}
                    </div>
                  </li>
                ))}
              </ul>
            </section>
          ) : undefined;
          if (kind === "kedaTriggerAuthentications" || kind === "kedaClusterTriggerAuthentications") {
            return (
              <KubernetesKedaAuthConsumers
                key={JSON.stringify([
                  scope.context,
                  scope.profile,
                  scope.connectionId,
                  kind,
                  row.namespace,
                  row.uid,
                ])}
                scope={{ ...scope, namespace: row.namespace }}
                name={row.name}
                clusterWide={kind === "kedaClusterTriggerAuthentications"}
                onOpen={onOpenResourceLink}
              />
            );
          }
          if (kind === "externalSecrets") {
            return (
              <KubernetesExternalSecretImpact
                scope={{ ...scope, namespace: row.namespace }}
                row={row}
                onOpen={onOpenResourceLink}
              />
            );
          }
          if (kind === "horizontalPodAutoscalers") {
            const targetScope = { ...scope, namespace: row.namespace };
            return (
              <>
                <KubernetesScalingChain scope={targetScope} target={row} />
                <KubernetesHpaHistory
                  key={JSON.stringify([scope.context, scope.profile, scope.connectionId, row.uid])}
                  scope={targetScope}
                  name={row.name}
                  uid={row.uid}
                />
              </>
            );
          }
          if (kind === "gateways") {
            return (
              <>
                {referenceList}
                <KubernetesGatewayRoutes
                  key={row.uid}
                  scope={{ ...scope, namespace: row.namespace }}
                  target={row}
                  disabled={editing || busy}
                  onOpen={onOpenResourceLink}
                />
              </>
            );
          }
          if (kind === "httpRoutes" || kind === "grpcRoutes") {
            return (
              <>
                {referenceList}
                <KubernetesRouteGrants
                  key={row.uid}
                  scope={{ ...scope, namespace: row.namespace }}
                  kind={kind}
                  target={row}
                  revision={routeGrantRevision}
                  disabled={editing || busy}
                  onOpen={onOpenResourceLink}
                  onDraft={(draftNamespace, initialDraft) =>
                    onSetCreateResource({
                      scope: { ...scope, namespace: draftNamespace },
                      clusterName: activeClusterName,
                      initialDraft,
                      notice: `此授权允许来源命名空间内的所有 ${kind === "grpcRoutes" ? "GRPCRoute" : "HTTPRoute"} 引用指定后端。请核对两个命名空间及目标名称。`,
                    })
                  }
                />
              </>
            );
          }
          if (kind === "nodes") {
            return (
              <>
                <KubernetesNodeDetails node={row.node} />
                <KubernetesNodeDevices key={row.uid} scope={scope} target={row} onOpen={onOpenResourceLink} />
                <KubernetesRelatedResources
                  key={JSON.stringify([
                    scope.context,
                    scope.profile,
                    scope.connectionId,
                    scope.namespace,
                    row.uid,
                  ])}
                  kind="node"
                  scope={scope}
                  target={row}
                  onPod={onOpenRelatedPod}
                  live={live && !contextPaused}
                  namespaces={namespaces}
                  namespaceError={namespaceError}
                  onRefreshNamespaces={onRefreshNamespaces}
                  renderPodAction={(pod) =>
                    resourceLogAction({ ...pod, kind: "Pod" }, undefined, scope, true)
                  }
                />
              </>
            );
          }
          if (kind === "persistentVolumeClaims") {
            return (
              <>
                <section className="mt-4 rounded border border-edge" aria-label={t("kubeMetrics.pvcTitle")}>
                  <KubernetesMetricHistory
                    scope={{ ...scope, namespace: row.namespace || namespace }}
                    target={{ kind: "pvc", name: row.name, uid: row.uid }}
                  />
                </section>
                {referenceList}
                <KubernetesVolumeAttachments
                  scope={{ ...scope, namespace: row.namespace }}
                  kind="claim"
                  target={row}
                  boundVolume={row.references?.find((link) => link.kind === "PersistentVolume")?.name}
                  live={live && !contextPaused}
                  onNode={onOpenResourceLink}
                />
                <KubernetesRelatedResources
                  kind="claim"
                  scope={{ ...scope, namespace: row.namespace }}
                  target={row}
                  onPod={onOpenRelatedPod}
                  renderPodAction={(pod) => resourceLogAction({ ...pod, kind: "Pod" })}
                />
              </>
            );
          }
          if (kind === "persistentVolumes") {
            return (
              <>
                {referenceList}
                <KubernetesVolumeAttachments
                  scope={{ ...scope, namespace: "" }}
                  kind="volume"
                  target={row}
                  live={live && !contextPaused}
                  onNode={onOpenResourceLink}
                />
              </>
            );
          }
          if (kind === "statefulSets" || kind === "daemonSets") {
            return (
              <>
                <section className="mt-4 rounded border border-edge" aria-label="工作负载历史曲线">
                  <KubernetesMetricHistory
                    scope={{ ...scope, namespace: row.namespace || namespace }}
                    target={{
                      kind: kind === "statefulSets" ? "statefulset" : "daemonset",
                      name: row.name,
                      uid: row.uid,
                    }}
                  />
                </section>
                <KubernetesControllerRevisions
                  key={`rev/${row.uid}`}
                  scope={{ ...scope, namespace: row.namespace || namespace }}
                  kind={kind}
                  target={{ name: row.name, uid: row.uid }}
                  disabled={busy || editing || contextPaused}
                  onChanged={() => onRefreshObject(kind)}
                />
              </>
            );
          }
          if (kind === "endpointSlices") {
            return (
              <>
                {row.related && (
                  <button
                    className="kube-resource-link mt-4"
                    type="button"
                    onClick={() => onOpenResourceLink(row.related!)}
                  >
                    打开 Service/{row.related.name}
                  </button>
                )}
                <KubernetesRelatedResources
                  kind="slice"
                  scope={{ ...scope, namespace: row.namespace }}
                  target={row}
                  resourceVersion={row.resourceVersion}
                  onPod={onOpenRelatedPod}
                  renderPodAction={(pod) => resourceLogAction({ ...pod, kind: "Pod" })}
                />
              </>
            );
          }
          if (kind === "services") {
            return (
              <>
                {serviceForward === row.uid && (
                  <div className="mt-4">
                    <KubernetesPortForward
                      service
                      scope={{ ...scope, namespace: row.namespace || namespace }}
                      target={{ name: row.name, uid: row.uid }}
                      initialPort={Number(/(\d+)\/TCP/.exec(row.columns[2])?.[1]) || undefined}
                    />
                  </div>
                )}
                <KubernetesServiceGatewayRefs
                  key={row.uid}
                  scope={{ ...scope, namespace: row.namespace }}
                  target={row}
                  disabled={editing || busy}
                  onOpen={onOpenResourceLink}
                />
                <KubernetesRelatedResources
                  key={JSON.stringify([scope.context, scope.connectionId, row.uid])}
                  kind="service"
                  scope={{ ...scope, namespace: row.namespace || namespace }}
                  target={row}
                  onPod={onOpenRelatedPod}
                  onSlice={onOpenResourceLink}
                  live={live && !contextPaused}
                  renderPodAction={(pod) => resourceLogAction({ ...pod, kind: "Pod" })}
                />
              </>
            );
          }
          if (kind === "argoRollouts") {
            const rolloutScope = { ...scope, namespace: row.namespace };
            return (
              <>
                {referenceList}
                <KubernetesGitOpsChildren
                  key={`experiment/${row.uid}`}
                  scope={rolloutScope}
                  row={row}
                  onOpen={onOpenResourceLink}
                  kind="argoExperiments"
                />
                <KubernetesRolloutRevisions
                  key={row.uid}
                  scope={rolloutScope}
                  row={row}
                  onOpen={onOpenResourceLink}
                />
              </>
            );
          }
          if (kind === "argoExperiments") {
            return (
              <>
                {referenceList}
                <KubernetesGitOpsChildren
                  key={row.uid}
                  scope={{ ...scope, namespace: row.namespace }}
                  row={row}
                  onOpen={onOpenResourceLink}
                />
                {row.related && (
                  <button
                    type="button"
                    className="kube-resource-link mt-4"
                    onClick={() => onOpenResourceLink(row.related!)}
                  >
                    打开 {row.related.kind}/{row.related.name}
                  </button>
                )}
              </>
            );
          }
          if (kind === "argoApplicationSets") {
            return (
              <KubernetesGitOpsChildren
                key={row.uid}
                kind="argoApplications"
                scope={{ ...scope, namespace: row.namespace }}
                row={row}
                onOpen={onOpenResourceLink}
              />
            );
          }
          if (kind === "ingresses") {
            return (
              <>
                <section
                  className="mt-4 rounded border border-edge"
                  aria-label={t("kubeMetrics.ingressTitle")}
                >
                  <KubernetesMetricHistory
                    scope={{ ...scope, namespace: row.namespace || namespace }}
                    target={{ kind: "ingress", name: row.name, uid: row.uid }}
                  />
                </section>
                {referenceList}
              </>
            );
          }
          if (referenceList) return referenceList;
          if (kind === "argoApplications" || kind === "fluxKustomizations" || kind === "fluxHelmReleases") {
            const appScope = { ...scope, namespace: row.namespace || namespace };
            return (
              <>
                {kind === "argoApplications" && (
                  <div className="mb-3 flex flex-wrap gap-x-3 gap-y-1">
                    {row.related?.kind === "ApplicationSet" && (
                      <button
                        type="button"
                        className="kube-resource-link break-all text-left"
                        onClick={() => onOpenResourceLink(row.related!)}
                      >
                        上游 ApplicationSet · {row.related.name}
                      </button>
                    )}
                    <button
                      type="button"
                      className="kube-resource-link"
                      disabled={busy || editing}
                      onClick={() => onOpenResourceTab("argoRepositories", { keepScope: true })}
                    >
                      查看仓库配置
                    </button>
                    <button
                      type="button"
                      className="kube-resource-link"
                      disabled={busy || editing}
                      onClick={() => onOpenResourceTab("argoClusters", { keepScope: true })}
                    >
                      查看目标集群
                    </button>
                    <KubernetesArgoWeb
                      key={row.uid}
                      scope={appScope}
                      application={row}
                      disabled={busy || editing || contextPaused}
                    />
                  </div>
                )}
                <KubernetesGitOpsInventory
                  key={row.uid}
                  scope={appScope}
                  kind={kind}
                  row={row}
                  busy={busy}
                  onOpen={(managed) => {
                    if (busy) return;
                    void read(
                      "查找 GitOps 实时资源",
                      () => ipc.kubeGitOpsManagedUid(appScope, kind, row, managed),
                      (uid) =>
                        onOpenResourceLink({
                          kind: managed.kind,
                          name: managed.name,
                          namespace: managed.namespace,
                          uid,
                        }),
                    );
                  }}
                />
                {kind !== "fluxHelmReleases" && (
                  <KubernetesGitOpsDiff key={`diff/${row.uid}`} scope={appScope} kind={kind} row={row} />
                )}
              </>
            );
          }
          if (kind === "vulnerabilityReports")
            return (
              <KubernetesVulnerabilityDetail
                scope={{ ...scope, namespace: row.namespace || namespace }}
                row={row}
              />
            );
          if (kind === "helmCharts")
            return (
              <KubernetesHelmInstall
                scope={scope}
                chart={row}
                namespaces={namespaces}
                onInstalled={(value) => onChooseNamespace(value, "helmReleases")}
              />
            );
          if (kind === "helmReleases")
            return (
              <KubernetesHelmDetails
                key={JSON.stringify([
                  scope.context,
                  scope.profile,
                  scope.connectionId,
                  row.namespace,
                  row.uid,
                ])}
                scope={{ ...scope, namespace: row.namespace || namespace }}
                release={row.name}
                summary={{ revision: Number(row.columns[2]), status: row.columns[0] }}
                onChanged={() => onRefreshObject(kind)}
              />
            );
          if (kind === "configMaps")
            return (
              <KubernetesConfigValues
                key={row.uid}
                scope={{ ...scope, namespace: row.namespace || namespace }}
                target={{ name: row.name, uid: row.uid }}
              />
            );
          if (kind === "secrets")
            return (
              <KubernetesSecretValues
                key={row.uid}
                scope={{ ...scope, namespace: row.namespace || namespace }}
                target={{ name: row.name, uid: row.uid }}
              />
            );
          if (kind === "namespaces")
            return (
              <button
                type="button"
                className="toolbar-button mt-3"
                onClick={() => onOpenResourceTab("pods", { inNamespace: row.name })}
              >
                使用此命名空间
              </button>
            );
          if (kind === "customDefinitions") {
            return (
              <button
                type="button"
                className="toolbar-button mt-3"
                onClick={() =>
                  onLoadResource("customInstances", {
                    name: row.name,
                    uid: row.uid,
                    clusterWide: row.columns[2] === "Cluster",
                  })
                }
              >
                查看资源实例
              </button>
            );
          }
          if (row.related) {
            return (
              <button className="kube-resource-link mt-4" onClick={() => onOpenResourceLink(row.related!)}>
                打开 {row.related.kind}/{row.related.name}
              </button>
            );
          }
          return null;
        }}
      />
      {crdColumnsOpen && kind === "customInstances" && owner?.name && (
        <KubeCrdColumnsDialog
          crdName={owner.name}
          initialColumns={activeCrdColumns}
          defaultColumns={resourceRows.defaultColumnSpecs}
          onSave={(cols) => {
            setCrdCustomColumns(owner.name, cols);
            setCrdColumnsRev((v) => v + 1);
            setCrdColumnsOpen(false);
            onLoadResource("customInstances", owner);
          }}
          onReset={() => {
            clearCrdCustomColumns(owner.name);
            setCrdColumnsRev((v) => v + 1);
            setCrdColumnsOpen(false);
            onLoadResource("customInstances", owner);
          }}
          onClose={() => setCrdColumnsOpen(false)}
        />
      )}
    </>
  );
}
