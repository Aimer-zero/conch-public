import { useLayoutEffect, useRef, type ReactNode } from "react";
import { flushSync } from "react-dom";
import { ScrollText } from "lucide-react";
import { ipc } from "../../lib/ipc";
import type { KubeLogController, KubeResourceKind, KubeScope } from "../../lib/kube";
import {
  kubeWorkspaceSnapshot,
  readKubeLogMove,
  readKubeTerminalMove,
  readKubeWorkspace,
  type KubeLogTransfer,
  type KubeSavedToolSource,
  type KubeTerminalMove,
  type KubeWindowReturn,
  type LogComparisonReference,
  type LogComparisonTarget,
  type SharedLogTime,
} from "../../lib/kubeWorkspace";
import { useToastStore } from "../../stores/toast";
import {
  incidentLogGroup,
  incidentTargetKey,
  maxIncidentTargets,
  type Incident,
  type IncidentDraftTarget,
  type IncidentLogQuery,
  type IncidentLogTarget,
  type IncidentTarget,
} from "./KubernetesIncidentHandoff";
import { rememberLogComparisonConnection } from "./KubernetesLogComparison";
import type { PeerLogQuery } from "./KubernetesAggregateLogs";
import type { SharedLogDestination } from "./KubernetesSharedLogTime";
import { placeTool, workspaceToolId } from "./KubernetesToolWorkspace";
import type { ComparisonHandoff } from "./KubeToolDockBar";
import type { KubePanelHookContext } from "./kubePanelStore";
import {
  clusterKey,
  clusterLabel,
  clusterScope,
  dockTarget,
  isView,
  logControllers,
  sameConnection,
  teamClusterKey,
  type Cluster,
  type Dock,
  type DockInput,
  type PendingDock,
  type Resource,
  type ViewTab,
} from "./kubePanelTypes";

export interface UseKubeIncidentsAndWindowsDeps {
  openConnections: Cluster[];
  currentTab: () => ViewTab;
  prepareTabReturn: (item: Cluster, sourceTab: ViewTab, matches?: (tab: ViewTab) => boolean) => () => void;
  closeTab: (id: string, key?: string) => void;
}

export function useKubeIncidentsAndWindows(
  ctx: KubePanelHookContext,
  { currentTab, prepareTabReturn, closeTab, openConnections }: UseKubeIncidentsAndWindowsDeps,
) {
  const { state, runtime, props, derived } = ctx;
  const { onReturnDone } = props;
  const {
    groupId,
    activeContextKey,
    activeClusterName,
    scope,
    scopedOwner,
    kind,
    pod,
    deployment,
    allClusters,
    connectedClusters,
    toolWorkspace,
    sharedLogTime,
    busy,
    editing,
    contextPaused,
    read,
    closeDock,
  } = derived;
  const {
    cluster,
    namespace,
    namespaceSet,
    relatedPod,
    setRelatedPod,
    resourceRows,
    selected,
    toolTabs: { docks, active: dockActive, pinned: dockPinned },
    setToolTabs,
    aksBusy,
    openingWindow,
    setOpeningWindow,
    returningWindow,
    setReturningWindow,
    tabs,
    layout,
    handoffTargets,
    setHandoffTargets,
    setHandoff,
    setReviewingIncident,
    setPodRequest,
    setError,
  } = state;
  const {
    latestTeamClusters,
    latestDocks,
    focusSharedDock,
    logViews,
    nodeViews,
    movedTerminals,
    savedClusters,
    clusterTabs,
  } = runtime;
  function insertDock(dock: Dock) {
    const { id } = dock;
    const opened = toolWorkspace.getState().tools.find((tool) => tool.id === workspaceToolId(groupId, id));
    if (opened?.target) placeTool(toolWorkspace, opened.id, opened.target);
    setToolTabs((previous) => ({
      ...previous,
      active: id,
      compactOpen: true,
      pinned: previous.pinned === id ? previous.active : previous.pinned,
      docks: previous.docks.some((item) => item.id === id) ? previous.docks : [...previous.docks, dock],
    }));
  }

  function openDock(input: DockInput) {
    if (!cluster) return;
    const source = sameConnection(scope, input.scope)
      ? cluster
      : allClusters.find((item) => sameConnection(clusterScope(item, ""), input.scope));
    if (!source) {
      setError("日志的集群连接已变化，请重新核对。");
      return;
    }
    const targetKey =
      "selection" in input && input.selection
        ? input.selection.map((row) => row.uid).sort()
        : dockTarget(input).uid;
    const id = JSON.stringify([
      input.scope.context,
      input.scope.profile,
      input.scope.connectionId,
      targetKey,
      input.tool,
      input.around,
    ]);
    if (!docks.some((dock) => dock.id === id) && docks.length >= 8) {
      setError("工具区已打开 8 个标签，请先关闭一个。");
      return;
    }
    insertDock({ ...input, id, clusterName: clusterLabel(source), connectionId: source.connectionId });
  }

  const activeLogDock =
    sharedLogTime.time &&
    docks.find(
      (item) =>
        item.id === dockActive &&
        (item.tool === "aggregate" || (item.tool === "workloadLogs" && !item.archive && !item.selection)),
    );
  const inCurrentScope =
    activeLogDock &&
    sameConnection(activeLogDock.scope, scope) &&
    (namespaceSet.length
      ? namespaceSet.includes(activeLogDock.scope.namespace)
      : !namespace || namespace === activeLogDock.scope.namespace);
  const sharedPod = relatedPod ?? pod;
  const sharedController: KubeLogController | undefined = kind && logControllers[kind];
  const sharedWorkload =
    deployment ?? (sharedController ? resourceRows?.items.find((row) => row.uid === selected) : undefined);
  const sharedTarget: DockInput | undefined =
    sharedLogTime.time && !sharedLogTime.time.archive
      ? sharedPod
        ? { tool: "aggregate", pod: sharedPod, scope: { ...scope, namespace: sharedPod.namespace } }
        : sharedWorkload
          ? {
              tool: "workloadLogs",
              workload: sharedWorkload,
              controller: sharedController || undefined,
              scope: { ...scope, namespace: sharedWorkload.namespace },
            }
          : inCurrentScope && activeLogDock.tool !== "restore"
            ? activeLogDock
            : undefined
      : undefined;
  const sharedLogDisabled = busy || contextPaused || editing || !cluster;
  const sharedHint = sharedLogTime.time?.target;
  const destinationNamespace =
    sharedHint &&
    (scopedOwner?.namespace ||
      (namespaceSet.length === 1
        ? namespaceSet[0]
        : namespaceSet.length > 1
          ? namespaceSet.find((name) => name === sharedHint.namespace)
          : namespace || sharedHint.namespace));
  const matchingLogTarget =
    !sharedLogTime.time?.archive && sharedHint && destinationNamespace
      ? { ...sharedHint, namespace: destinationNamespace }
      : undefined;
  const sharedList: Resource | undefined =
    sharedHint?.kind === "deployment"
      ? "deployments"
      : sharedHint?.kind === "controller"
        ? (Object.keys(logControllers) as KubeResourceKind[]).find(
            (resKind) => logControllers[resKind] === sharedHint.controller,
          )
        : "pods";
  const currentLogMessage = useRef(sharedLogTime.time?.id);
  useLayoutEffect(() => {
    currentLogMessage.current = sharedLogTime.time?.id;
  }, [sharedLogTime.time?.id]);

  function openLogDocks(additions: Dock[], navigate?: () => void) {
    if (new Set([...latestDocks.current, ...additions].map((item) => item.id)).size > 8) {
      throw new Error("工具区最多打开 8 个标签，请先关闭不用的标签。");
    }
    navigate?.();
    const [first, second] = additions;
    focusSharedDock.current = first.id;
    if (second) {
      setToolTabs((previous) => ({
        ...previous,
        active: first.id,
        pinned: second.id,
        compactOpen: true,
        docks: [
          ...previous.docks,
          ...additions.filter((dock) => !previous.docks.some((item) => item.id === dock.id)),
        ],
      }));
    } else insertDock(first);
  }

  function insertSharedLogs(destinations: { source: DockInput; connection: Cluster }[], time: SharedLogTime) {
    const additions: Dock[] = destinations.map(({ source, connection }) => {
      const target = dockTarget(source);
      const id = JSON.stringify([
        "shared",
        time.id,
        source.scope.context,
        source.scope.profile,
        source.scope.connectionId,
        source.scope.namespace,
        target.uid,
      ]);
      const sameSource =
        activeLogDock &&
        dockTarget(activeLogDock).uid === target.uid &&
        sameConnection(activeLogDock.scope, source.scope) &&
        activeLogDock.scope.namespace === source.scope.namespace;
      return {
        ...source,
        around: undefined,
        id,
        launchTime: time,
        clusterName: clusterLabel(connection),
        connectionId: source.scope.connectionId,
        initialView: sameSource ? logViews.current.get(activeLogDock.id) : undefined,
      };
    });
    openLogDocks(additions);
    sharedLogTime.dismiss(time.id);
  }

  function openSharedLog(source: DockInput | undefined) {
    const time = sharedLogTime.time;
    if (
      !time ||
      time.archive ||
      !source?.scope.namespace ||
      !cluster ||
      sharedLogDisabled ||
      !sameConnection(source.scope, scope)
    )
      return;
    try {
      insertSharedLogs([{ source, connection: cluster }], time);
    } catch (reason) {
      setError(reason instanceof Error ? reason.message : String(reason));
    }
  }

  async function findSharedLog(
    targetScope: KubeScope,
    hint: NonNullable<SharedLogTime["target"]>,
  ): Promise<DockInput> {
    const target = await ipc.kubeFindSharedLogTarget(targetScope, {
      ...hint,
      namespace: targetScope.namespace,
    });
    return "containers" in target
      ? { tool: "aggregate", pod: target, scope: targetScope }
      : {
          tool: "workloadLogs",
          workload: target,
          scope: targetScope,
          controller: hint.kind === "controller" ? hint.controller : undefined,
        };
  }

  const openLogConnections = useRef(openConnections);
  openLogConnections.current = openConnections;
  function peerLogQuery(dock: Dock): PeerLogQuery | undefined {
    if (sharedLogDisabled || !dockConnection(dock) || !dock.scope.namespace) return;
    const peers = openConnections.filter(
      (item) => item.connectionId && !sameConnection(clusterScope(item, ""), dock.scope),
    );
    if (peers.length !== 1) return;
    const peer = peers[0];
    const key = teamClusterKey(peer);
    const targetScope = clusterScope(peer, dock.scope.namespace);
    return {
      label: clusterLabel(peer),
      run: (query) =>
        read(
          "查找同名日志资源",
          () => findSharedLog(targetScope, query.target),
          (source) => {
            if (!latestDocks.current.some((item) => item.id === dock.id)) return;
            if (!openLogConnections.current.some((item) => teamClusterKey(item) === key))
              throw new Error("目标集群连接已变化，请重新选择。");
            openLogDocks([
              {
                ...source,
                id: crypto.randomUUID(),
                launchTime: { ...query, id: Date.now() },
                clusterName: clusterLabel(peer),
                connectionId: peer.connectionId,
              },
            ]);
          },
        ),
    };
  }

  function querySharedLog() {
    if (!matchingLogTarget) {
      openSharedLog(sharedTarget);
      return;
    }
    if (sharedLogDisabled) return;
    const messageId = sharedLogTime.time?.id;
    const targetScope = { ...scope, namespace: matchingLogTarget.namespace };
    void read(
      "查找同名日志资源",
      () => findSharedLog(targetScope, matchingLogTarget),
      (target) => {
        if (currentLogMessage.current !== messageId) return;
        openSharedLog(target);
      },
    );
  }

  async function querySharedDestination(first: SharedLogDestination, second?: SharedLogDestination) {
    const time = sharedLogTime.time;
    const hint = time?.target;
    if (!time || !hint) return;
    if (second && (time.archive || first.cluster === second.cluster))
      throw new Error("请选择两个不同的集群连接。");
    const selections = second ? [first, second] : [first];
    const destinations = await Promise.all(
      selections.map(async ({ cluster: key, namespace: ns }) => {
        const connection = latestTeamClusters.current.find((candidate) => teamClusterKey(candidate) === key);
        if (!connection?.connectionId) throw new Error("目标集群连接已变化，请重新选择。");
        const targetScope = clusterScope(connection, ns);
        let source: DockInput;
        if (time.archive) {
          if (ns !== hint.namespace) throw new Error("请选择归档链接中的原命名空间。");
          if ((await ipc.kubeClusterUid({ ...targetScope, namespace: "" })) !== time.archive.clusterUid) {
            throw new Error("请选择此归档链接对应的原集群。");
          }
          source = {
            scope: targetScope,
            tool: "workloadLogs",
            workload: { name: hint.name, uid: time.archive.uid },
            controller: hint.kind === "controller" ? hint.controller : undefined,
            archive: { clusterUid: time.archive.clusterUid, pod: hint.kind === "pod" },
          };
        } else {
          try {
            source = await findSharedLog(targetScope, hint);
          } catch (reason) {
            throw new Error(
              `${clusterLabel(connection)} / ${ns} · ${reason instanceof Error ? reason.message : reason}`,
            );
          }
        }
        return { connection, source };
      }),
    );
    if (currentLogMessage.current !== time.id) return;
    const available = new Set(latestTeamClusters.current.map(teamClusterKey));
    if (selections.some((selection) => !available.has(selection.cluster)))
      throw new Error("目标集群连接已变化，请重新选择。");
    insertSharedLogs(destinations, time);
  }

  function sharedLogRowActions(menu: ReactNode, source: DockInput) {
    if (!sharedLogTime.time || sharedLogTime.time.archive || !source.scope.namespace) return menu;
    const label = `用收到的条件查询 ${dockTarget(source).name} 的日志`;
    return (
      <div className="inline-flex items-center gap-1">
        <button
          type="button"
          className="toolbar-button"
          aria-label={label}
          title={label}
          aria-description={`${activeClusterName} / ${source.scope.namespace}`}
          disabled={sharedLogDisabled}
          onClick={() => openSharedLog(source)}
        >
          <ScrollText size={13} aria-hidden="true" />
          查询
        </button>
        {menu}
      </div>
    );
  }

  function connectionLabel({ context, profile }: { context: string; profile?: string | null }) {
    const item = connectedClusters.find((candidate) => {
      const target = clusterScope(candidate, "");
      return target.context === context && target.profile === (profile ?? undefined);
    });
    if (item) return clusterLabel(item);
  }

  function dockClusterName(dock: Dock) {
    return connectionLabel(dock.scope) ?? dock.clusterName;
  }

  function dockConnection(dock: Dock) {
    return allClusters.find((item) => {
      const candidate = clusterScope(item, dock.scope.namespace);
      return (
        candidate.context === dock.scope.context &&
        candidate.profile === dock.scope.profile &&
        candidate.connectionId === dock.connectionId
      );
    });
  }

  function describeLog(dock: Dock, item: Cluster): KubeLogTransfer {
    if (
      dock.tool === "restore" ||
      dock.tool === "shell" ||
      dock.tool === "attach" ||
      dock.tool === "nodeShell" ||
      !item.connectionId
    ) {
      throw new Error("请从有效的集群日志标签操作。");
    }
    const { name, uid } = dockTarget(dock);
    return {
      key: clusterKey(item),
      connectionId: item.connectionId,
      namespace: dock.scope.namespace,
      target: { name, uid },
      tool: dock.tool,
      around: dock.around,
      view: logViews.current.get(dock.id),
      controller: "controller" in dock ? dock.controller : undefined,
      archive: "archive" in dock ? dock.archive : undefined,
      expectedClusterUid: "expectedClusterUid" in dock ? dock.expectedClusterUid : undefined,
      selection: "selection" in dock ? dock.selection : undefined,
    };
  }

  function toolSource(dock: Dock): KubeSavedToolSource | undefined {
    if (dock.tool === "restore") return dock.restore;
    const item = dockConnection(dock);
    if (!item?.connectionId || ("comparison" in dock && dock.comparison)) return;
    const node = nodeViews.current.get(dock.id);
    const common = {
      scope: node ? { ...dock.scope, namespace: node.namespace } : dock.scope,
      clusterName: dock.clusterName,
    };
    return dock.tool === "shell" || dock.tool === "attach" || dock.tool === "nodeShell"
      ? {
          ...common,
          tool: dock.tool,
          key: clusterKey(item),
          target: dockTarget(dock),
          container:
            logViews.current.get(dock.id)?.container ??
            dock.handoff?.container ??
            dock.initialView?.container ??
            "",
          ...(dock.tool === "nodeShell"
            ? { image: node?.image ?? dock.nodeShell?.image ?? dock.initialImage }
            : {}),
        }
      : { ...common, log: describeLog(dock, item) };
  }

  function saveToolView(dock: Dock) {
    const source = toolSource(dock);
    if (!source) return;
    const id = workspaceToolId(groupId, dock.id);
    toolWorkspace.setState((state) =>
      state.tools.some(
        (tool) =>
          tool.id === id && tool.saved && JSON.stringify(tool.saved.source) !== JSON.stringify(source),
      )
        ? {
            tools: state.tools.map((tool) =>
              tool.id === id && tool.saved ? { ...tool, saved: { ...tool.saved, source } } : tool,
            ),
          }
        : state,
    );
  }

  async function prepareLog(log: KubeLogTransfer): Promise<Dock> {
    const item = allClusters.find(
      (candidate) => clusterKey(candidate) === log.key && candidate.connectionId === log.connectionId,
    );
    if (!item) throw new Error("主机上的集群连接已改变，请重新连接后再打开日志。");
    const targetScope = clusterScope(item, log.namespace);
    const common = {
      scope: targetScope,
      id: crypto.randomUUID(),
      clusterName: clusterLabel(item),
      connectionId: item.connectionId,
      around: log.around,
      initialView: log.view,
    };
    return log.tool === "workloadLogs"
      ? {
          ...common,
          tool: log.tool,
          workload: log.target,
          controller: log.controller,
          archive: log.archive,
          selection: log.selection,
          expectedClusterUid: log.expectedClusterUid,
        }
      : { ...common, tool: log.tool, pod: await ipc.kubePodDetail(targetScope, log.target) };
  }

  async function resumeTool(dock: Dock & PendingDock) {
    const source = dock.restore;
    const key = "log" in source ? source.log.key : source.key;
    const item = dockConnection(dock);
    if (!item || clusterKey(item) !== key)
      throw new Error("原集群连接不可用或身份已变化，请恢复原连接后重试。");
    const targetScope = clusterScope(item, source.scope.namespace);
    let next: Dock;
    if ("log" in source) {
      next = await prepareLog(source.log);
      if (
        "pod" in next &&
        source.log.tool === "logs" &&
        source.log.view?.container &&
        !next.pod.containers.some((container) => container.name === source.log.view!.container)
      ) {
        throw new Error("原日志容器已不存在，未改读其他容器。请从资源列表重新打开。");
      }
      if (
        "pod" in next &&
        (next.pod.uid !== source.log.target.uid ||
          next.pod.name !== source.log.target.name ||
          next.pod.namespace !== targetScope.namespace)
      ) {
        throw new Error("原 Pod 已被替换，未连接同名新资源。请从资源列表重新打开。");
      }
    } else if (source.tool === "nodeShell") {
      next = {
        ...dock,
        tool: "nodeShell",
        node: source.target,
        scope: targetScope,
        initialImage: source.image,
      };
    } else {
      const targetPod = await ipc.kubePodDetail(targetScope, source.target);
      if (
        targetPod.uid !== source.target.uid ||
        targetPod.name !== source.target.name ||
        targetPod.namespace !== targetScope.namespace
      ) {
        throw new Error("原 Pod 已被替换，未连接同名新资源。请从资源列表重新打开。");
      }
      if (
        source.container &&
        !targetPod.containers.some(
          (container) => container.name === source.container && container.state === "running",
        )
      ) {
        throw new Error("原容器已不存在或未运行，未改连其他容器。请从资源列表重新打开。");
      }
      next = {
        ...dock,
        tool: source.tool,
        pod: targetPod,
        scope: targetScope,
        initialView: {
          container: source.container,
          connected: true,
          query: "",
          follow: false,
          history: false,
        },
      };
    }
    if (
      !latestTeamClusters.current.some(
        (candidate) =>
          clusterKey(candidate) === key && sameConnection(clusterScope(candidate, ""), targetScope),
      )
    ) {
      throw new Error("检查期间集群连接已变化，请重试。");
    }
    setToolTabs((previous) => ({
      ...previous,
      docks: previous.docks.map((current) => (current === dock ? { ...next, id: dock.id } : current)),
    }));
  }

  async function resolveIncident(
    record: Incident,
    source: IncidentTarget,
    key: string,
    view: "logs" | "events",
  ) {
    const item = latestTeamClusters.current.find((candidate) => clusterKey(candidate) === key);
    if (!item?.connectionId) throw new Error("找不到可核对的本机集群连接，请刷新集群来源。");
    const { namespace: ns, pod: podName, uid, container } = source;
    const chosen = clusterScope(item, ns);
    if (source.clusterUid && (await ipc.kubeClusterUid({ ...chosen, namespace: "" })) !== source.clusterUid) {
      throw new Error("本机连接的集群与交接记录不一致。");
    }
    const archive = view === "logs" && record.data.logQuery?.mode === "loki" ? source.clusterUid : undefined;
    const target = archive ? undefined : await ipc.kubePodDetail(chosen, { name: podName, uid });
    if (target && (target.uid !== uid || target.name !== podName || target.namespace !== ns))
      throw new Error("本机连接返回的 Pod 与交接记录不一致。");
    if (target && !target.containers.some((entry) => entry.name === container))
      throw new Error("交接记录中的容器已不在原 Pod 中。");
    if (!latestTeamClusters.current.some((candidate) => teamClusterKey(candidate) === teamClusterKey(item))) {
      throw new Error("本机集群连接已变化，请重新选择。");
    }
    return { item, scope: chosen, pod: target, archive };
  }

  function incidentLogTime(record: Incident, container: string): SharedLogTime {
    const { since, before, logQuery } = record.data;
    return {
      id: record.revision,
      since,
      before,
      mode: logQuery?.mode ?? "retained",
      keyword: logQuery?.keyword,
      filters: { container, previous: logQuery?.previous ?? false },
    };
  }

  function incidentLogDock(
    record: Incident,
    source: IncidentTarget,
    destination: Awaited<ReturnType<typeof resolveIncident>>,
  ): Dock {
    const { scope: destScope, pod: destPod, item, archive } = destination;
    const shared = {
      id: JSON.stringify([
        "incident",
        record.id,
        record.revision,
        destScope.context,
        destScope.profile,
        destScope.connectionId,
        source.uid,
        source.container,
      ]),
      scope: destScope,
      clusterName: clusterLabel(item),
      connectionId: item.connectionId,
    };
    const launchTime = incidentLogTime(record, source.container);
    if (destPod) return { ...shared, pod: destPod, tool: "aggregate", launchTime };
    if (!archive) throw new Error("无法核对交接中的 Pod。");
    return {
      ...shared,
      workload: { name: source.pod, uid: source.uid },
      tool: "workloadLogs",
      archive: { pod: true, clusterUid: archive },
      launchTime,
    };
  }

  async function openIncident(
    record: Incident,
    source: IncidentTarget,
    key: string,
    view: "logs" | "events",
  ) {
    const destination = await resolveIncident(record, source, key, view);
    const { item, pod: destPod } = destination;
    const { namespace: ns, uid } = source;
    const tab: ViewTab = {
      id: crypto.randomUUID(),
      resource: "pods",
      namespace: ns,
      namespaceSet: [],
      query: "",
      selected: uid,
      attentionOnly: false,
    };
    const navigate = destPod
      ? prepareTabReturn(
          item,
          tab,
          (previous) =>
            previous.resource === "pods" && previous.selected === uid && previous.namespace === ns,
        )
      : undefined;
    if (view === "logs") openLogDocks([incidentLogDock(record, source, destination)], navigate);
    else navigate?.();
    if (record.kind === "incidentBundle") setReviewingIncident(record.id);
    if (view === "events") {
      setRelatedPod(destPod);
      setPodRequest({ view: "events" });
    }
  }

  async function openIncidentPair(record: Incident, first: IncidentLogTarget, second: IncidentLogTarget) {
    if (!record.data.logQuery || first.cluster === second.cluster)
      throw new Error("请选择两个不同的复查集群。");
    const logs = await Promise.all(
      [first, second].map(async ({ target, cluster: targetCluster }) =>
        incidentLogDock(record, target, await resolveIncident(record, target, targetCluster, "logs")),
      ),
    );
    if (
      logs.some(
        (dock) =>
          !latestTeamClusters.current.some((item) => sameConnection(clusterScope(item, ""), dock.scope)),
      )
    ) {
      throw new Error("本机集群连接已变化，请重新选择。");
    }
    openLogDocks(logs);
    setReviewingIncident(record.id);
  }

  async function openIncidentGroup(record: Incident, key: string) {
    const group = incidentLogGroup(record);
    if (!group) throw new Error("交接中的日志目标已变化，请重新核对。");
    const item = latestTeamClusters.current.find((candidate) => clusterKey(candidate) === key);
    if (!item?.connectionId) throw new Error("找不到可核对的本机集群连接，请刷新集群来源。");
    const targetScope = clusterScope(item, "");
    const connection = teamClusterKey(item);
    if ((await ipc.kubeClusterUid(targetScope)) !== group.clusterUid)
      throw new Error("本机连接的集群与交接记录不一致。");
    if (!latestTeamClusters.current.some((candidate) => teamClusterKey(candidate) === connection)) {
      throw new Error("本机集群连接已变化，请重新选择。");
    }
    const { selection } = group;
    openLogDocks([
      {
        id: JSON.stringify(["incident-group", record.id, record.revision, connection]),
        scope: targetScope,
        connectionId: item.connectionId,
        clusterName: clusterLabel(item),
        tool: "workloadLogs",
        workload: selection[0],
        selection,
        launchTime: incidentLogTime(record, ""),
      },
    ]);
    setReviewingIncident(record.id);
  }

  function comparedPodLogs(): ComparisonHandoff | undefined {
    const active = docks.find((dock) => dock.id === dockActive);
    const paired = docks.find((dock) => dock.id === dockPinned);
    const time = active?.launchTime;
    if (
      !active ||
      !paired ||
      !time ||
      time.target?.kind !== "pod" ||
      time.id !== paired.launchTime?.id ||
      active.tool !== "aggregate" ||
      paired.tool !== "aggregate" ||
      !active.connectionId ||
      !paired.connectionId ||
      sameConnection(active.scope, paired.scope)
    )
      return;
    const previous = time.filters?.previous ?? false;
    const byScope = [active, paired].map((dock) =>
      dock.pod.containers
        .filter(
          (container) =>
            (!time.filters?.container || time.filters.container === container.name) &&
            (!previous || !!container.restarts),
        )
        .map((container) => ({
          namespace: dock.scope.namespace,
          pod: dock.pod.name,
          uid: dock.pod.uid,
          container: container.name,
          scope: dock.scope,
          clusterLabel:
            Array.from(dockClusterName(dock).replace(/[\u0000-\u001f\u007f]/g, " "))
              .slice(0, 240)
              .join("")
              .trim() || "Kubernetes",
        })),
    );
    const targets = byScope.flat();
    if (byScope.some((group) => !group.length) || targets.length > maxIncidentTargets) return;
    const { since, before } = time;
    const mode =
      time.mode ?? (Date.parse(before) - Date.parse(since) > 31 * 86_400_000 ? "loki" : "retained");
    const query: IncidentLogQuery = { since, before, mode, keyword: time.keyword ?? undefined, previous };
    return { targets, query, byScope, key: JSON.stringify([active.id, paired.id]) };
  }

  async function comparisonReference(comparison: ComparisonHandoff): Promise<LogComparisonReference> {
    async function identify(
      group: (IncidentDraftTarget & { scope: KubeScope })[],
    ): Promise<LogComparisonTarget> {
      const { namespace: ns, pod: name, uid, scope: groupScope } = group[0];
      const clusterUid = await ipc.kubeClusterUid({ ...groupScope, namespace: "" });
      if (!latestTeamClusters.current.some((item) => sameConnection(clusterScope(item, ""), groupScope))) {
        throw new Error("本机集群连接已变化，请重新选择。");
      }
      return {
        clusterUid,
        context: groupScope.context,
        name,
        namespace: ns,
        uid,
        containers: group.map((item) => item.container),
      };
    }
    const [first, second] = await Promise.all([
      identify(comparison.byScope[0]),
      identify(comparison.byScope[1]),
    ]);
    if (first.clusterUid === second.clusterUid) throw new Error("这两个连接指向同一个集群。");
    return { version: 1, ...comparison.query, targets: [first, second] };
  }

  function teamTarget(key: string) {
    const item = latestTeamClusters.current.find((candidate) => teamClusterKey(candidate) === key);
    if (!item?.connectionId) throw new Error("本机集群连接已变化，请刷新集群来源。");
    return item;
  }

  async function checkedLogConnection(key: string, ns: string, clusterUid: string, label: string) {
    const item = teamTarget(key);
    const targetScope = clusterScope(item, ns);
    if ((await ipc.kubeClusterUid({ ...targetScope, namespace: "" })) !== clusterUid) {
      throw new Error(`${label}与链接中的集群不一致。`);
    }
    teamTarget(key);
    return { item, scope: targetScope };
  }

  async function checkLogComparison(dock: Dock, key: string) {
    if (dock.tool !== "workloadLogs" || !dock.comparison || !key) return;
    const pendingComp = { ...dock.comparison, key, checking: true, error: undefined };
    const replace = (next: Dock) => {
      setToolTabs((previous) => ({
        ...previous,
        docks: previous.docks.map((current) =>
          current.id === dock.id && current.tool === "workloadLogs" && current.comparison ? next : current,
        ),
      }));
    };
    replace({ ...dock, comparison: pendingComp });
    try {
      const { item, scope: targetScope } = await checkedLogConnection(
        key,
        dock.scope.namespace,
        pendingComp.clusterUid,
        pendingComp.label,
      );
      replace({
        ...dock,
        scope: targetScope,
        clusterName: clusterLabel(item),
        connectionId: item.connectionId,
        comparison: undefined,
      });
      rememberLogComparisonConnection(pendingComp.clusterUid, key);
    } catch (reason) {
      replace({
        ...dock,
        comparison: {
          ...pendingComp,
          checking: false,
          error: reason instanceof Error ? reason.message : String(reason),
        },
      });
    }
  }

  function openLogComparison(reference: LogComparisonReference, first: string, second: string) {
    const keys = [first, second];
    const { since, before, keyword, mode, previous } = reference;
    const launchTime: SharedLogTime = {
      id: Date.now(),
      since,
      before,
      keyword,
      mode,
      filters: { container: "", previous },
    };
    const additions = reference.targets.map(
      ({ name, uid, namespace: ns, containers, clusterUid, context }, index): Dock => {
        const key = keys[index];
        return {
          id: crypto.randomUUID(),
          scope: { context: "", namespace: ns },
          clusterName: context,
          tool: "workloadLogs",
          workload: { name, uid },
          selection: [{ name, uid, namespace: ns, containers }],
          launchTime,
          archive: mode === "loki" ? { pod: true, clusterUid } : undefined,
          expectedClusterUid: mode === "retained" ? clusterUid : undefined,
          comparison: { clusterUid, key, label: index === 0 ? "原集群" : "对比集群", checking: !!key },
        };
      },
    );
    openLogDocks(additions);
    additions.forEach((dock, index) => {
      if (keys[index]) void checkLogComparison(dock, keys[index]);
    });
  }

  async function switchLogConnection(dock: Dock, key: string) {
    if (dock.tool !== "workloadLogs") return;
    const clusterUid = dock.archive?.clusterUid ?? dock.expectedClusterUid;
    if (!clusterUid) return;
    const { item, scope: targetScope } = await checkedLogConnection(
      key,
      dock.scope.namespace,
      clusterUid,
      "所选连接",
    );
    const initialView = logViews.current.get(dock.id);
    setToolTabs((previous) => ({
      ...previous,
      docks: previous.docks.map((current) =>
        current.id === dock.id && sameConnection(current.scope, dock.scope)
          ? {
              ...current,
              scope: targetScope,
              initialView,
              clusterName: clusterLabel(item),
              connectionId: item.connectionId,
            }
          : current,
      ),
    }));
    rememberLogComparisonConnection(clusterUid, key);
  }

  function collectIncident(target: IncidentDraftTarget, publish: boolean) {
    const key = incidentTargetKey(target);
    const alreadyAdded = handoffTargets.some((item) => incidentTargetKey(item) === key);
    if (!alreadyAdded && handoffTargets.length >= maxIncidentTargets) {
      useToastStore.getState().push("error", "交接草稿最多包含 8 项，请先移除一项。");
      return;
    }
    if (!alreadyAdded) setHandoffTargets([...handoffTargets, target]);
    if (publish) setHandoff(true);
    else
      useToastStore.getState().push("success", alreadyAdded ? "该容器已在交接草稿中。" : "已加入交接草稿。");
  }

  function openTeamCluster(key: string, ns: string) {
    const item = teamTarget(key);
    prepareTabReturn(
      item,
      {
        id: crypto.randomUUID(),
        resource: "overview",
        namespace: ns,
        namespaceSet: [],
        query: "",
        selected: "",
        attentionOnly: false,
      },
      (tab) => tab.resource === "overview" && tab.namespace === ns && !tab.namespaceSet.length,
    )();
  }

  async function prepareTerminal(request: KubeWindowReturn, move: KubeTerminalMove): Promise<Dock> {
    const { scope: termScope, pod: termPod, container } = move.terminal;
    const item = allClusters.find((candidate) => {
      const candidateScope = clusterScope(candidate, termScope.namespace);
      return (
        candidateScope.context === termScope.context &&
        candidateScope.profile === (termScope.profile ?? undefined) &&
        candidateScope.connectionId === termScope.connectionId
      );
    });
    if (!item) throw new Error("集群连接已变化，无法接收原终端。");
    const chosen = clusterScope(item, termScope.namespace);
    const target = await ipc.kubePodDetail(chosen, termPod);
    if (!target.containers.some((entry) => entry.name === container && entry.state === "running")) {
      throw new Error("所选容器已结束，无法接收原终端。");
    }
    const common = {
      scope: chosen,
      id: crypto.randomUUID(),
      clusterName: clusterLabel(item),
      connectionId: item.connectionId,
      handoff: { id: request.id, sid: move.sid, container },
    };
    return move.terminal.tool === "nodeShell"
      ? {
          ...common,
          node: move.terminal.nodeShell.node,
          nodeShell: move.terminal.nodeShell,
          tool: "nodeShell",
        }
      : { ...common, pod: target, tool: move.terminal.tool };
  }

  function terminalReceived(dock: Dock, error?: string) {
    if (!dock.handoff) return;
    if (error) {
      void ipc.kubeWindowReturnAck(dock.handoff.id, error).catch(console.error);
      closeDock(dock.id);
      setError(`接收终端失败：${error}`);
    }
    onReturnDone?.(dock.handoff.id);
  }

  async function acceptReturn(request: KubeWindowReturn) {
    let attaching = false;
    try {
      if (editing || aksBusy) throw new Error("请先完成目标窗口上的编辑或集群连接。");
      const terminal = readKubeTerminalMove(request.content);
      if (terminal) {
        if (docks.length >= 8) throw new Error("目标窗口工具区已有 8 个标签，请关闭一个后重试。");
        const dock = await prepareTerminal(request, terminal);
        if (await ipc.kubeWindowReturnPending(request.id)) {
          attaching = true;
          flushSync(() => insertDock(dock));
        }
        return;
      }
      const move = readKubeLogMove(request.content);
      let apply: () => void;
      if (move) {
        if (docks.length >= 8) throw new Error("主窗口工具区已有 8 个标签，请关闭一个后重试。");
        const dock = await prepareLog(move.log);
        apply = () => insertDock(dock);
      } else {
        const saved = readKubeWorkspace(isView, request.content);
        const entry = saved.clusters.find((row) => row.key === saved.activeKey);
        const item =
          entry &&
          allClusters.find(
            (candidate) =>
              clusterKey(candidate) === entry.key && candidate.connectionId === entry.connectionId,
          );
        if (!item || !entry) throw new Error("主窗口找不到此标签的集群连接，请检查集群来源。");
        apply = prepareTabReturn(item, { ...entry.active, preview: false });
      }
      if (await ipc.kubeWindowReturnPending(request.id)) {
        flushSync(apply);
        await ipc.kubeWindowReturnAck(request.id);
      }
    } catch (reason) {
      await ipc.kubeWindowReturnAck(request.id, String(reason)).catch(console.error);
    } finally {
      if (!attaching) onReturnDone?.(request.id);
    }
  }

  async function startWindowLog(snapshot: string) {
    try {
      const request: KubeWindowReturn | undefined = JSON.parse(snapshot).terminalRequest;
      if (request) {
        await acceptReturn(request);
        return;
      }
      const move = readKubeLogMove(snapshot);
      if (move) insertDock(await prepareLog(move.log));
    } catch (reason) {
      setError(`恢复日志标签失败：${String(reason)}`);
    }
  }

  async function moveWindowTab(dock?: Dock, terminal?: string, destination?: string) {
    if (returningWindow || editing || busy) return;
    const item = dock ? dockConnection(dock) : cluster;
    if (!item?.connectionId) return;
    const key = clusterKey(item);
    const tab = { ...currentTab(), preview: false, returnTo: undefined };
    const close =
      !dock &&
      tabs.length === 1 &&
      !layout.groups.length &&
      !docks.length &&
      savedClusters.current.size <= 1 &&
      clusterTabs.current.size <= 1;
    setReturningWindow(true);
    try {
      const content = terminal
        ? ""
        : dock
          ? JSON.stringify({ log: describeLog(dock, item) })
          : kubeWorkspaceSnapshot(
              key,
              [{ key, label: clusterLabel(item), connectionId: item.connectionId, tabs: [tab], active: tab }],
              true,
            );
      await ipc.kubeWindowReturn(content, close, terminal, destination);
      if (dock) {
        if (terminal) movedTerminals.current.add(dock.id);
        closeDock(dock.id);
      } else if (!close) closeTab(tab.id);
    } catch (reason) {
      const message = `${destination && destination !== "main" ? "移动终端失败" : "移回主窗口失败"}：${String(reason)}`;
      if (terminal) throw new Error(message);
      setError(message);
    } finally {
      setReturningWindow(false);
    }
  }

  async function openNativeWindow(
    dock?: Dock,
    terminal?: string,
    linked?: { cluster: Cluster; tab: ViewTab },
  ) {
    if (openingWindow || returningWindow || (!dock && contextPaused) || editing || busy) return;
    const item = linked?.cluster ?? (dock ? dockConnection(dock) : cluster);
    if (!item?.connectionId) return;
    const id = crypto.randomUUID().replace(/-/g, "").slice(0, 12);
    const key = clusterKey(item);
    const tab: ViewTab =
      linked?.tab ??
      (dock && key !== activeContextKey
        ? {
            id: crypto.randomUUID(),
            resource: "pods",
            namespace: dock.scope.namespace,
            namespaceSet: [],
            query: "",
            selected: "",
            attentionOnly: false,
          }
        : { ...currentTab(), preview: false, returnTo: undefined });
    setOpeningWindow(true);
    if (terminal) setReturningWindow(true);
    try {
      const snapshot = kubeWorkspaceSnapshot(
        key,
        [
          {
            key,
            label: clusterLabel(item),
            connectionId: item.connectionId,
            tabs: [tab],
            active: tab,
          },
        ],
        true,
      );
      await ipc.kubeWindowOpen(
        id,
        dock && !terminal
          ? JSON.stringify({ ...JSON.parse(snapshot), log: describeLog(dock, item) })
          : snapshot,
        terminal,
      );
      if (terminal && dock) {
        movedTerminals.current.add(dock.id);
        closeDock(dock.id);
      }
    } catch (reason) {
      const message = `打开独立窗口失败：${String(reason)}`;
      if (terminal) throw new Error(message);
      setError(message);
    } finally {
      setOpeningWindow(false);
      if (terminal) setReturningWindow(false);
    }
  }

  return {
    insertDock,
    openDock,
    sharedController,
    sharedTarget,
    sharedLogDisabled,
    sharedHint,
    matchingLogTarget,
    sharedList,
    querySharedLog,
    querySharedDestination,
    peerLogQuery,
    sharedLogRowActions,
    connectionLabel,
    dockClusterName,
    dockConnection,
    toolSource,
    saveToolView,
    resumeTool,
    openIncident,
    openIncidentPair,
    openIncidentGroup,
    comparedPodLogs,
    comparisonReference,
    openLogComparison,
    checkLogComparison,
    switchLogConnection,
    collectIncident,
    teamTarget,
    openTeamCluster,
    startWindowLog,
    terminalReceived,
    acceptReturn,
    moveWindowTab,
    openNativeWindow,
  };
}
