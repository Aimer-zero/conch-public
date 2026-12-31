import { useMemo, useState, type ReactNode } from "react";
import {
  Boxes,
  Cable,
  FileClock,
  FileCode,
  PanelRightOpen,
  Plug,
  Puzzle,
  ScrollText,
  Sparkles,
  TerminalSquare,
  Trash2,
  TriangleAlert,
} from "lucide-react";
import { ipc } from "../../lib/ipc";
import { askAi, askAiAboutKubeResource } from "../../lib/agent/askAi";
import { errMsg } from "../../lib/error";
import { isStaleKubeTargetError } from "../../lib/kubeStaleError";
import {
  executeExtensionTarget,
  extractExtensionField,
  getExtensionColumnsForKind,
  getExtensionRowActionsForKind,
  interpolateExtensionTarget,
  useInstalledExtensions,
} from "../../lib/extensionsRuntime";
import { useToastStore } from "../../stores/toast";
import type {
  KubeDeployment,
  KubePage,
  KubePod,
  KubePodBatchAction,
  KubePodUsage,
  KubeResourceLink,
  KubeScope,
} from "../../lib/kube";
import type { ResourceTarget } from "../../lib/kubeWorkspace";
import { KubernetesBatch } from "./KubernetesBatch";
import { KubernetesDataTable, KubeResourceName } from "./KubernetesDataTable";
import { KubernetesDeploymentDetails, rollout } from "./KubernetesDeploymentDetails";
import type { FluxOwnerWorkload } from "./KubernetesFluxOwner";
import { podStats } from "../../lib/kube";
import { KubernetesPodDetails, podAge, podPhase, type KubePodView } from "./KubernetesPodDetails";
import { KubernetesSearchStatus } from "./KubernetesResourceSearch";
import { KubernetesRowActions } from "./KubernetesRowActions";
import type { PodAction } from "./KubernetesObjectActions";
import { canBatchPod, type Cluster, type DockInput, type Resource, type YamlEditor } from "./kubePanelTypes";

export interface KubeWorkloadsTablesProps {
  cluster: Cluster | undefined;
  scope: KubeScope;
  activeClusterName: string;
  tabId: string;
  resource: "pods" | "deployments";
  page: KubePage<KubePod> | KubePage<KubeDeployment> | undefined;
  pods: KubePage<KubePod> | undefined;
  deployments: KubePage<KubeDeployment> | undefined;
  visiblePods: KubePod[];
  visibleDeployments: KubeDeployment[];
  workloadSearch: { busy: boolean; error: string };
  attentionOnly: boolean;
  setAttentionOnly: (value: boolean) => void;
  owner: ResourceTarget | undefined;
  namespace: string;
  namespaceSet: string[];
  podNamespace: string;
  podBatchNamespace: string;
  checked: string[];
  setChecked: (uids: string[]) => void;
  batchRows: KubeDeployment[];
  podBatchRows: KubePod[];
  batch: { action: "restart" | "scale"; rows: KubeDeployment[] } | undefined;
  setBatch: (batch: { action: "restart" | "scale"; rows: KubeDeployment[] } | undefined) => void;
  selected: string;
  deployment: KubeDeployment | undefined;
  relatedPod: KubePod | undefined;
  live: boolean;
  busy: boolean;
  editing: boolean;
  contextPaused: boolean;
  showFlux: boolean | undefined;
  hasSharedLogTime: boolean;
  drawerMount: HTMLElement | null;
  freshPodSample: (item: KubePod) => KubePodUsage | undefined;
  fluxOwnerCell: (row: KubeDeployment, workload: FluxOwnerWorkload, location?: string) => ReactNode;
  sharedLogRowActions: (menu: ReactNode, source: DockInput) => ReactNode;
  canDeleteDeployment: (row: KubeDeployment) => boolean;
  onToggleBatchRow: (uid: string) => void;
  onCheckPods: (uids: string[], select: boolean) => void;
  onCloseDeploymentBatch: () => void;
  onSelectDeployment: (uid: string) => void;
  onOpenDock: (input: DockInput) => void;
  onOpenDeploymentView: (item: KubeDeployment, next: "pods" | "events") => void;
  onOpenDeploymentDelete: (item: KubeDeployment) => void;
  onOpenRelatedPodFromDeployment: (item: KubePod) => void;
  onOpenResourceLink: (link: KubeResourceLink) => void;
  onClearSelection: () => void;
  onOpenYaml: (editor: YamlEditor) => void;
  onUpdateDeployment: (next: KubeDeployment, observed?: KubeDeployment) => void;
  onOpenPodBatch: (action: KubePodBatchAction) => void;
  onSelectPod: (item: KubePod, view?: KubePodView) => void;
  onChooseNamespace: (value: string, next?: Resource) => void;
  onOpenPodOwner: (pod: KubePod) => void;
  onOpenPodAction: (row: KubePod, mode: PodAction) => void;
}

export function KubeWorkloadsTables({
  cluster,
  scope,
  activeClusterName,
  tabId,
  resource,
  page,
  pods,
  deployments,
  visiblePods,
  visibleDeployments,
  workloadSearch,
  attentionOnly,
  setAttentionOnly,
  owner,
  namespace,
  namespaceSet,
  podNamespace,
  podBatchNamespace,
  checked,
  setChecked,
  batchRows,
  podBatchRows,
  batch,
  setBatch,
  selected,
  deployment,
  relatedPod,
  live,
  busy,
  editing,
  contextPaused,
  showFlux,
  hasSharedLogTime,
  drawerMount,
  freshPodSample,
  fluxOwnerCell,
  sharedLogRowActions,
  canDeleteDeployment,
  onToggleBatchRow,
  onCheckPods,
  onCloseDeploymentBatch,
  onSelectDeployment,
  onOpenDock,
  onOpenDeploymentView,
  onOpenDeploymentDelete,
  onOpenRelatedPodFromDeployment,
  onOpenResourceLink,
  onClearSelection,
  onOpenYaml,
  onUpdateDeployment,
  onOpenPodBatch,
  onSelectPod,
  onChooseNamespace,
  onOpenPodOwner,
  onOpenPodAction,
}: KubeWorkloadsTablesProps) {
  const [diagnosingUid, setDiagnosingUid] = useState<string | null>(null);
  const installedExtensions = useInstalledExtensions();
  const deployExtColumns = useMemo(
    () => getExtensionColumnsForKind(installedExtensions, "deployments"),
    [installedExtensions],
  );
  const deployExtActions = useMemo(
    () => getExtensionRowActionsForKind(installedExtensions, "deployments"),
    [installedExtensions],
  );
  const podExtColumns = useMemo(
    () => getExtensionColumnsForKind(installedExtensions, "pods"),
    [installedExtensions],
  );
  const podExtActions = useMemo(
    () => getExtensionRowActionsForKind(installedExtensions, "pods"),
    [installedExtensions],
  );
  const unhealthyCount =
    resource === "pods" && pods ? pods.items.filter((p) => podStats(p).attention).length : 0;

  const hasPodMetrics = resource === "pods" && pods?.items.some((pod) => freshPodSample(pod) != null);
  const workloadFilter = page && (
    <div className="flex flex-wrap items-center mr-auto gap-x-3 gap-y-1 py-1 text-xs">
      <label
        className={`inline-flex cursor-pointer items-center gap-1.5 rounded-full border px-2.5 py-0.5 text-[11px] transition-colors ${
          attentionOnly
            ? "border-warn/60 bg-warn/15 text-warn"
            : "border-edge bg-panel text-weak hover:text-neutral-100"
        }`}
      >
        <input
          type="checkbox"
          aria-label="待关注"
          className="accent-warn"
          checked={attentionOnly}
          onChange={(e) => setAttentionOnly(e.target.checked)}
        />
        <span>仅看异常</span>
        {unhealthyCount > 0 && <span className="font-mono text-[10px]">{unhealthyCount}</span>}
      </label>
      <span className="tabular-nums text-weak">
        显示 {resource === "pods" ? visiblePods.length : visibleDeployments.length} / {page.items.length}
      </span>
      {page.limited && (
        <span className="text-warn">
          仅显示首批结果。{owner ? "关联结果可能不完整。" : "可缩小命名空间范围。"}
        </span>
      )}
    </div>
  );
  return (
    <>
      <KubernetesSearchStatus busy={workloadSearch.busy} error={workloadSearch.error} />
      {resource === "deployments" && deployments && (
        <>
          {!!checked.length && (
            <div className="flex flex-wrap items-center gap-2 border-b border-edge px-4 py-2 text-xs">
              <span>
                {batchRows.length} 项可操作{checked.length === 20 && " · 已到本批上限"}
              </span>
              <button
                className="toolbar-button"
                disabled={busy || !batchRows.length}
                onClick={() => setBatch({ action: "restart", rows: batchRows })}
              >
                批量重启
              </button>
              <button
                className="toolbar-button"
                disabled={busy || !batchRows.length}
                onClick={() => setBatch({ action: "scale", rows: batchRows })}
              >
                批量扩缩容
              </button>
              <button className="toolbar-button" onClick={() => setChecked([])}>
                清空选择
              </button>
            </div>
          )}
          {batch && (
            <KubernetesBatch
              scope={scope}
              clusterName={activeClusterName}
              rows={batch.rows}
              action={batch.action}
              onClose={onCloseDeploymentBatch}
            />
          )}
          <KubernetesDataTable
            label="Deployment 列表"
            toolbar={workloadFilter}
            exportName="deployments.csv"
            items={visibleDeployments}
            selected={selected}
            disabled={busy}
            checked={checked}
            onCheck={owner?.linked ? undefined : onToggleBatchRow}
            wideActions={hasSharedLogTime}
            columns={[
              ...(!namespace || namespaceSet.length ? [{ label: "命名空间", extra: true }] : []),
              { label: "状态" },
              { label: "就绪", numeric: true, sortValue: (row) => row.ready },
              { label: "已更新", extra: true, numeric: true, sortValue: (row) => row.updated },
              { label: "可用", extra: true, numeric: true, sortValue: (row) => row.available },
              ...(showFlux ? [{ label: "Flux" }] : []),
              ...deployExtColumns.map(({ column }) => ({
                label: column.header,
                hideByDefault: column.fieldPath === "attention",
                extra: true,
              })),
            ]}
            rowLabel={(item) =>
              [item.name, !namespace && item.namespace, rollout[item.status], `${item.ready}/${item.desired}`]
                .filter(Boolean)
                .join(" ")
            }
            values={(item) => {
              const extRow = {
                name: item.name,
                namespace: item.namespace,
                uid: item.uid,
                attention: item.status === "failed",
                columns: [rollout[item.status], `${item.ready}/${item.desired}`, String(item.available)] as [
                  string,
                  string,
                  string,
                ],
                details: [
                  ["Replicas", `${item.ready}/${item.desired}`],
                  ["Status", item.status],
                  ["Namespace", item.namespace],
                ] as [string, string][],
              };
              return [
                ...(!namespace || namespaceSet.length ? [item.namespace] : []),
                <span
                  className={
                    item.status === "ready" ? "text-ok" : item.status === "failed" ? "text-danger" : undefined
                  }
                >
                  {rollout[item.status]}
                </span>,
                `${item.ready}/${item.desired}`,
                item.updated,
                item.available,
                ...(showFlux ? [fluxOwnerCell(item, "Deployment")] : []),
                ...deployExtColumns.map(({ extensionName, column }) => (
                  <span key={`${extensionName}:${column.id}`} className="text-neutral-300">
                    {extractExtensionField(extRow, column.fieldPath)}
                  </span>
                )),
              ];
            }}
            empty={
              workloadSearch.busy || workloadSearch.error
                ? ""
                : deployments.items.length
                  ? "没有匹配的 Deployment。"
                  : "当前范围没有 Deployment。"
            }
            onSelect={(item) => onSelectDeployment(item.uid)}
            action={(item) =>
              sharedLogRowActions(
                <KubernetesRowActions
                  name={item.name}
                  disabled={busy}
                  actions={[
                    { label: "查看详情", icon: PanelRightOpen, run: () => onSelectDeployment(item.uid) },
                    {
                      label: "副本日志",
                      icon: ScrollText,
                      run: () =>
                        onOpenDock({
                          workload: item,
                          scope: { ...scope, namespace: item.namespace || namespace },
                          tool: "workloadLogs",
                        }),
                    },
                    { label: "查看关联 Pod", icon: Boxes, run: () => onOpenDeploymentView(item, "pods") },
                    { label: "查看事件", icon: FileClock, run: () => onOpenDeploymentView(item, "events") },
                    {
                      label: "删除",
                      icon: Trash2,
                      disabled: !canDeleteDeployment(item),
                      run: () => onOpenDeploymentDelete(item),
                    },
                    ...deployExtActions.map(({ extensionId, action }) => ({
                      label: action.label,
                      icon: Puzzle,
                      run: () =>
                        executeExtensionTarget(
                          extensionId,
                          interpolateExtensionTarget(action.targetTemplate, {
                            cluster: scope.context,
                            namespace: item.namespace || namespace,
                            name: item.name,
                            kind: "deployments",
                          }),
                        ),
                    })),
                  ]}
                />,
                {
                  tool: "workloadLogs",
                  workload: item,
                  scope: { ...scope, namespace: item.namespace || namespace },
                },
              )
            }
          />
          {deployment && cluster && (
            <KubernetesDeploymentDetails
              key={deployment.uid}
              mount={drawerMount}
              deployment={deployment}
              live={live && !contextPaused}
              hidden={!!relatedPod}
              onPod={onOpenRelatedPodFromDeployment}
              onArgoOwner={onOpenResourceLink}
              fluxOwner={
                deployment.fluxOwners?.length ? fluxOwnerCell(deployment, "Deployment", "detail") : undefined
              }
              scope={{ ...scope, namespace: deployment.namespace || namespace }}
              clusterName={activeClusterName}
              onClose={onClearSelection}
              onEdit={(detail, onResult) =>
                onOpenYaml({
                  type: "deployment",
                  row: deployment,
                  detail,
                  onResult,
                  scope: { ...scope, namespace: deployment.namespace || namespace },
                  clusterName: activeClusterName,
                  tabId,
                })
              }
              onDelete={
                canDeleteDeployment(deployment) ? () => onOpenDeploymentDelete(deployment) : undefined
              }
              onLogs={() =>
                onOpenDock({
                  workload: deployment,
                  scope: { ...scope, namespace: deployment.namespace || namespace },
                  tool: "workloadLogs",
                })
              }
              onPods={() => onOpenDeploymentView(deployment, "pods")}
              onEvents={() => onOpenDeploymentView(deployment, "events")}
              onUpdate={onUpdateDeployment}
            />
          )}
        </>
      )}
      {resource === "pods" && pods && (
        <>
          {!!checked.length && (
            <div className="flex flex-wrap items-center gap-2 border-b border-edge px-4 py-2 text-xs">
              <span className="text-weak">
                当前筛选已选 {podBatchRows.length} 项{podBatchRows.length === 20 && " · 已到本批上限"}
              </span>
              <button
                type="button"
                className="toolbar-button"
                disabled={busy || editing || !podBatchRows.length}
                onClick={() => {
                  const selection = podBatchRows.map(({ uid, name, namespace: podNs }) => ({
                    uid,
                    name,
                    namespace: podNs,
                  }));
                  onOpenDock({
                    tool: "workloadLogs",
                    workload: selection[0],
                    selection,
                    scope: { ...scope, namespace: podBatchNamespace },
                  });
                }}
              >
                <ScrollText size={14} aria-hidden="true" />
                查看所选日志
              </button>
              <button
                type="button"
                className="toolbar-button"
                disabled={busy || editing || !podBatchRows.length}
                onClick={() => onOpenPodBatch("evict")}
              >
                批量驱逐
              </button>
              <button
                type="button"
                className="toolbar-button"
                disabled={busy || editing || !podBatchRows.length}
                onClick={() => onOpenPodBatch("delete")}
              >
                批量删除
              </button>
              <button type="button" className="toolbar-button" onClick={() => setChecked([])}>
                清空选择
              </button>
            </div>
          )}
          <KubernetesDataTable
            label="Pod 列表"
            toolbar={workloadFilter}
            exportName="pods.csv"
            displayName={(pod) => <KubeResourceName name={pod.name} />}
            items={visiblePods}
            selected={selected}
            disabled={busy}
            wideActions={hasSharedLogTime}
            checked={checked}
            canCheck={canBatchPod}
            checkLabel={(row) => `选择 ${row.namespace}/${row.name}`}
            onCheck={owner?.linked ? undefined : (uid) => onCheckPods([uid], !checked.includes(uid))}
            onCheckPage={onCheckPods}
            columns={[
              { label: "状态", className: "kube-pod-status" },
              { label: "容器", numeric: true, sortValue: (row) => podStats(row).ready },
              { label: "重启", numeric: true, minWidth: 72, sortValue: (row) => podStats(row).restarts },
              { label: "命名空间", hideByDefault: !!namespace && !namespaceSet.length, extra: true },
              {
                label: "CPU",
                minWidth: 76,
                hideByDefault: !hasPodMetrics,
                className: "kube-pod-usage",
                extra: true,
                numeric: true,
                sortValue: (row) => freshPodSample(row)?.cpuCores,
              },
              {
                label: "内存",
                minWidth: 96,
                hideByDefault: !hasPodMetrics,
                className: "kube-pod-usage",
                extra: true,
                numeric: true,
                sortValue: (row) => freshPodSample(row)?.memoryBytes,
              },
              { label: "控制器", extra: true, priority: "wide" },
              { label: "节点", className: "kube-pod-node", extra: true, minWidth: 140 },
              { label: "QoS", extra: true, priority: "wide" },
              {
                label: "运行时长",
                minWidth: 98,
                className: "kube-pod-age",
                extra: true,
                numeric: true,
                sortValue: (row) => -Date.parse(row.createdAt),
              },
              ...podExtColumns.map(({ column }) => ({
                label: column.header,
                extra: true,
              })),
            ]}
            rowLabel={(item) =>
              [
                item.name,
                item.namespace,
                item.node,
                podPhase(item),
                `${podStats(item).ready}/${podStats(item).total}`,
              ]
                .filter(Boolean)
                .join(" ")
            }
            values={(item) => {
              const stats = podStats(item);
              const sampled = freshPodSample(item);
              return [
                <span
                  title={podPhase(item)}
                  className={
                    stats.severity === "critical"
                      ? "text-danger"
                      : stats.attention
                        ? "text-warn"
                        : item.phase === "Running"
                          ? "text-ok"
                          : undefined
                  }
                >
                  {podPhase(item)}
                </span>,
                `${stats.ready}/${stats.total}`,
                <span className={stats.highRestarts && stats.attention ? "text-warn" : undefined}>
                  {stats.restarts}
                </span>,
                item.namespace ? (
                  <button
                    className="kube-resource-link"
                    onClick={() => onChooseNamespace(item.namespace, "pods")}
                  >
                    {item.namespace}
                  </button>
                ) : (
                  "—"
                ),
                sampled ? `${Math.round(sampled.cpuCores * 1000)}m` : "—",
                sampled ? `${Math.round(sampled.memoryBytes / 1048576)} MiB` : "—",
                item.ownerUid ? (
                  <button
                    className="kube-resource-link"
                    title={item.owner}
                    onClick={() => onOpenPodOwner(item)}
                  >
                    {item.owner.split("/")[0]}
                  </button>
                ) : (
                  item.owner || "—"
                ),
                item.node ? (
                  <button
                    className="kube-resource-link"
                    title={item.node}
                    onClick={() =>
                      onOpenResourceLink({ kind: "Node", name: item.node, namespace: "", uid: "" })
                    }
                  >
                    {item.node}
                  </button>
                ) : (
                  "—"
                ),
                item.qos || "—",
                podAge(item.createdAt),
                ...podExtColumns.map(({ extensionName, column }) => {
                  const extRow = {
                    name: item.name,
                    namespace: item.namespace,
                    uid: item.uid,
                    attention: stats.attention,
                    columns: [podPhase(item), `${stats.ready}/${stats.total}`, String(stats.restarts)] as [
                      string,
                      string,
                      string,
                    ],
                    details: [
                      ["Node", item.node || ""],
                      ["QoS", item.qos || ""],
                      ["Owner", item.owner || ""],
                      ["Phase", item.phase || ""],
                    ] as [string, string][],
                  };
                  return (
                    <span key={`${extensionName}:${column.id}`} className="text-neutral-300">
                      {extractExtensionField(extRow, column.fieldPath)}
                    </span>
                  );
                }),
              ];
            }}
            empty={
              workloadSearch.busy || workloadSearch.error
                ? ""
                : pods.items.length
                  ? "没有匹配的 Pod。"
                  : owner
                    ? "本次查询未找到属于这个 Deployment 的 Pod。"
                    : "当前范围没有 Pod。"
            }
            onSelect={(item) => onSelectPod(item)}
            action={(item) =>
              sharedLogRowActions(
                <KubernetesRowActions
                  name={item.name}
                  disabled={busy}
                  actions={[
                    { label: "查看详情", icon: PanelRightOpen, run: () => onSelectPod(item) },
                    {
                      label: diagnosingUid === item.uid ? "正在采集证据…" : "AI 根因诊断",
                      icon: Sparkles,
                      disabled: diagnosingUid === item.uid,
                      run: () => {
                        if (diagnosingUid) return;
                        setDiagnosingUid(item.uid);
                        useToastStore.getState().push("success", `正在采集 ${item.name} 状态、事件与日志…`);
                        const targetScope = { ...scope, namespace: item.namespace || podNamespace };
                        void ipc
                          .kubePodDiagnoseContext(targetScope, { name: item.name, uid: item.uid })
                          .then((ctx) =>
                            askAi({
                              kubeScope: { ...scope, namespace: item.namespace || scope.namespace },
                              prompt: ctx.prompt,
                              intent: ctx.redactedEvidence.trim() ? "advice" : "diagnose",
                              selection: ctx.redactedEvidence,
                              autoSend: true,
                            }),
                          )
                          .catch((err) => {
                            if (isStaleKubeTargetError(err)) {
                              useToastStore.getState().push("error", errMsg(err));
                              return;
                            }
                            askAiAboutKubeResource({
                              scope: targetScope,
                              kind: "pod",
                              name: item.name,
                              namespace: targetScope.namespace,
                              status: podPhase(item),
                            });
                          })
                          .finally(() => setDiagnosingUid((cur) => (cur === item.uid ? null : cur)));
                      },
                    },
                    {
                      label: "Shell",
                      icon: TerminalSquare,
                      disabled: !item.containers.some((container) => container.state === "running"),
                      run: () =>
                        onOpenDock({
                          pod: item,
                          scope: { ...scope, namespace: item.namespace || podNamespace },
                          tool: "shell",
                        }),
                    },
                    {
                      label: "Attach",
                      icon: Plug,
                      disabled: !item.containers.some((container) => container.state === "running"),
                      run: () =>
                        onOpenDock({
                          pod: item,
                          scope: { ...scope, namespace: item.namespace || podNamespace },
                          tool: "attach",
                        }),
                    },
                    {
                      label: "聚合日志",
                      icon: ScrollText,
                      run: () =>
                        onOpenDock({
                          pod: item,
                          scope: { ...scope, namespace: item.namespace || podNamespace },
                          tool: "aggregate",
                        }),
                    },
                    {
                      label: "实时日志",
                      icon: ScrollText,
                      disabled: !item.containers.length,
                      run: () =>
                        onOpenDock({
                          pod: item,
                          scope: { ...scope, namespace: item.namespace || podNamespace },
                          tool: "logs",
                        }),
                    },
                    {
                      label: "当前日志",
                      icon: ScrollText,
                      disabled: !item.containers.length,
                      run: () => onSelectPod(item, "current"),
                    },
                    {
                      label: "上一次日志",
                      icon: FileClock,
                      disabled: !item.containers.some((c) => c.restarts),
                      run: () => onSelectPod(item, "previous"),
                    },
                    { label: "查看事件", icon: FileClock, run: () => onSelectPod(item, "events") },
                    { label: "编辑 YAML", icon: FileCode, run: () => onOpenPodAction(item, "edit") },
                    {
                      label: "驱逐 Pod",
                      icon: TriangleAlert,
                      disabled: item.phase === "Terminating",
                      run: () => onOpenPodAction(item, "evict"),
                    },
                    {
                      label: "删除 Pod",
                      icon: Trash2,
                      disabled: item.phase === "Terminating",
                      run: () => onOpenPodAction(item, "delete"),
                    },
                    {
                      label: "端口转发",
                      icon: Cable,
                      disabled: item.phase !== "Running",
                      run: () => onSelectPod(item, "forward"),
                    },
                    ...podExtActions.map(({ extensionId, action }) => ({
                      label: action.label,
                      icon: Puzzle,
                      run: () =>
                        executeExtensionTarget(
                          extensionId,
                          interpolateExtensionTarget(action.targetTemplate, {
                            cluster: scope.context,
                            namespace: item.namespace || podNamespace,
                            name: item.name,
                            kind: "pods",
                          }),
                        ),
                    })),
                  ]}
                />,
                {
                  tool: "aggregate",
                  pod: item,
                  scope: { ...scope, namespace: item.namespace || podNamespace },
                },
              )
            }
          />
        </>
      )}
    </>
  );
}

export interface KubePodDrawerProps {
  activePod: KubePod;
  cluster: Cluster;
  scope: KubeScope;
  podNamespace: string;
  podRequest: { view: KubePodView } | undefined;
  relatedPod: KubePod | undefined;
  hasDeployment: boolean;
  currentViewLabel: string;
  drawerMount: HTMLElement | null;
  actionsDisabled: boolean;
  onChooseNamespace: (ns: string, next?: Resource) => void;
  onOpenPodOwner: (pod: KubePod) => void;
  onOpenResourceLink: (link: KubeResourceLink) => void;
  onOpenPodAction: (row: KubePod, mode: PodAction) => void;
  onHandoff: (container: string, publish: boolean) => void;
  onOpenDock: (input: DockInput) => void;
  onClose: () => void;
}

export function KubePodDrawer({
  activePod,
  scope,
  podNamespace,
  podRequest,
  relatedPod,
  hasDeployment,
  currentViewLabel,
  drawerMount,
  actionsDisabled,
  onChooseNamespace,
  onOpenPodOwner,
  onOpenResourceLink,
  onOpenPodAction,
  onHandoff,
  onOpenDock,
  onClose,
}: KubePodDrawerProps) {
  return (
    <KubernetesPodDetails
      key={activePod.uid}
      mount={drawerMount}
      pod={activePod}
      scope={{ ...scope, namespace: activePod.namespace || podNamespace }}
      request={podRequest}
      onNamespace={() => onChooseNamespace(activePod.namespace, "pods")}
      onOwner={() => onOpenPodOwner(activePod)}
      onArgoOwner={onOpenResourceLink}
      onNode={() => onOpenResourceLink({ kind: "Node", name: activePod.node, namespace: "", uid: "" })}
      onClaim={(name, ns) =>
        onOpenResourceLink({ kind: "PersistentVolumeClaim", name, namespace: ns, uid: "" })
      }
      onResource={onOpenResourceLink}
      onAction={(mode) => onOpenPodAction(activePod, mode)}
      onHandoff={onHandoff}
      actionsDisabled={actionsDisabled}
      onTool={(tool, around, shell) =>
        onOpenDock({
          pod: activePod,
          scope: { ...scope, namespace: activePod.namespace || podNamespace },
          tool,
          around,
          ...(shell ? { shell } : {}),
        })
      }
      from={relatedPod ? (hasDeployment ? "Deployment" : currentViewLabel) : undefined}
      onClose={onClose}
    />
  );
}
