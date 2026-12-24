import { useEffect, useLayoutEffect, type DragEvent, type ReactNode } from "react";
import { ArrowLeft, ArrowRight, Layers3 } from "lucide-react";
import { kubeGroupLimit, kubeGroupOrder, orderKubeGroups, type SavedCluster } from "../../lib/kubeWorkspace";
import { placeTool, workspaceToolId } from "./KubernetesToolWorkspace";
import type { KubePanelHookContext } from "./kubePanelStore";
import {
  clusterKey,
  clusterLabel,
  type Cluster,
  type Dock,
  type DraggedResource,
  type Resource,
  type ViewTab,
} from "./kubePanelTypes";

export interface UseKubeGroupsDeps {
  openResourceTab: (next: Resource, options?: { preview?: boolean }) => void;
  chooseContext: (item: Cluster, reconnect?: boolean) => void;
  groupConnections: () => SavedCluster<Resource>[];
  tabConnection: (row: SavedCluster<Resource>) => Cluster | undefined;
  prepareTabReturn: (item: Cluster, sourceTab: ViewTab) => () => void;
  dockConnection: (dock: Dock) => Cluster | undefined;
  activateTab: (tab: ViewTab) => void;
  closeTab: (id: string, key?: string) => void;
}

export function useKubeGroups(
  ctx: KubePanelHookContext,
  {
    openResourceTab,
    chooseContext,
    groupConnections,
    tabConnection,
    prepareTabReturn,
    dockConnection,
    activateTab,
    closeTab,
  }: UseKubeGroupsDeps,
) {
  const { state, runtime, props, derived } = ctx;
  const pane = !!props.pane;
  const { groupLocked, onGroupOpen, onGroupTransfer, onToolTransfer } = props;
  const {
    groupId,
    orderedGroups,
    resourceDrag,
    groupRegistry,
    toolWorkspace,
    toolStateTools,
    mainTool,
    mainTools,
    activeContextKey,
    allClusters,
    busy,
    navigationLocked,
    contextPaused,
    toolTransferBlocked,
    transferBlocked,
    setCrdEcosystem,
  } = derived;
  const {
    layout,
    setLayout,
    retiredGroups,
    setRetiredGroups,
    focusedGroup,
    setFocusedGroup,
    groupLocks,
    setGroupLocks,
    toolTabs: { docks },
    setToolTabs,
    cluster,
    namespace,
    tabs,
    setTabs,
    tabId,
    setError,
  } = state;
  const {
    groupClusters,
    focusGroup,
    draggingGroup,
    focusReceivedTab,
    panelRoot,
    clusterTabs,
    savedClusters,
  } = runtime;
  useEffect(() => {
    setRetiredGroups((previous) =>
      previous.some((group) => !toolStateTools.some((tool) => tool.origin === group.id))
        ? previous.filter((group) => toolStateTools.some((tool) => tool.origin === group.id))
        : previous,
    );
  }, [toolStateTools]);

  useLayoutEffect(() => {
    groupRegistry.current.set(groupId, {
      navigate: (next, preview) => {
        if (navigationLocked || contextPaused || groupLocked)
          throw new Error("当前分组正在编辑或连接已暂停，请先完成编辑或重新连接。");
        openResourceTab(next, { preview });
      },
      setCrdEcosystem,
      connect: (item, reconnect) => {
        if (navigationLocked) throw new Error("当前分组正在编辑，请先完成编辑。");
        chooseContext(item, reconnect);
      },
      connectionId: (key) =>
        cluster && clusterKey(cluster) === key
          ? cluster.connectionId
          : (clusterTabs.current.get(key)?.connectionId ?? savedClusters.current.get(key)?.connectionId),
      read: (id, key) => {
        const row = groupConnections().find((r) => r.key === key);
        const tab = row?.tabs.find((t) => t.id === id);
        const connection = row && tabConnection(row);
        return !transferBlocked && connection && tab
          ? { group: groupId, cluster: connection, tab }
          : undefined;
      },
      accept: (source) => {
        if (transferBlocked) throw new Error("请先完成目标分组的读取或编辑，再移动标签。");
        if (
          !allClusters.some(
            (item) =>
              clusterKey(item) === clusterKey(source.cluster) &&
              item.connectionId === source.cluster.connectionId,
          )
        ) {
          throw new Error("来源集群连接已变化，请重新读取集群来源。");
        }
        const accept = prepareTabReturn(source.cluster, {
          ...source.tab,
          id: crypto.randomUUID(),
          preview: false,
          returnTo: undefined,
        });
        focusReceivedTab.current = true;
        accept();
      },
      readTool: (id) => {
        if (toolTransferBlocked) return;
        const dock = docks.find((d) => workspaceToolId(groupId, d.id) === id);
        const source = dock && dockConnection(dock);
        return source && dock
          ? {
              group: groupId,
              cluster: source,
              tab: {
                id: crypto.randomUUID(),
                resource: "pods",
                namespace: dock.scope.namespace,
                namespaceSet: [],
                query: "",
                selected: "",
                attentionOnly: false,
              },
            }
          : undefined;
      },
      acceptTool: (id) => {
        if (toolTransferBlocked) throw new Error("请先完成目标分组的读取或编辑，再移动工具。");
        if (!mainTools.some((tool) => tool.id === id) && tabs.length + mainTools.length >= 16)
          throw new Error("目标分组已有 16 个标签，请关闭一个后重试。");
      },
      restoreTool: (id) => {
        const dock = docks.find((d) => workspaceToolId(groupId, d.id) === id);
        if (dock)
          setToolTabs((previous) => ({
            ...previous,
            active: dock.id,
            compactOpen: true,
            pinned: previous.pinned === dock.id ? "" : previous.pinned,
          }));
      },
      remove: (id, key) => {
        if (
          key === activeContextKey &&
          tabs.length === 1 &&
          groupConnections().length === 1 &&
          (docks.length || mainTools.length)
        ) {
          const overviewTab: ViewTab = {
            id: crypto.randomUUID(),
            resource: "overview",
            namespace,
            namespaceSet: [],
            query: "",
            selected: "",
            attentionOnly: false,
          };
          setTabs([overviewTab]);
          activateTab(overviewTab);
          if (mainTool)
            toolWorkspace.setState((state) => ({ active: { ...state.active, [groupId]: mainTool } }));
        } else closeTab(id, key);
      },
    });
  });

  useLayoutEffect(
    () => () => {
      groupRegistry.current.delete(groupId);
    },
    [groupRegistry, groupId],
  );

  useLayoutEffect(() => {
    if (!focusReceivedTab.current || busy) return;
    const tab = panelRoot.current?.querySelector<HTMLButtonElement>(
      '[aria-label="资源标签"] button[aria-pressed="true"]',
    );
    if (tab) {
      tab.focus({ preventScroll: true });
      tab.scrollIntoView?.({ block: "nearest", inline: "nearest" });
      focusReceivedTab.current = false;
    }
  }, [tabId, busy]);

  function openGroup(item: Cluster, source: ViewTab, after = groupId): boolean {
    if (onGroupOpen) return onGroupOpen(item, source, after);
    if (
      navigationLocked ||
      !item.connectionId ||
      !allClusters.some(
        (current) => clusterKey(current) === clusterKey(item) && current.connectionId === item.connectionId,
      )
    )
      return false;
    if (layout.groups.length >= kubeGroupLimit - 1) {
      setError(`最多保留 ${kubeGroupLimit} 个资源分组，请先关闭一个。`);
      return false;
    }
    const id = crypto.randomUUID();
    const tab = { ...source, id: crypto.randomUUID(), preview: false, returnTo: undefined };
    groupClusters.current.set(id, item);
    focusGroup.current = id;
    setLayout((previous) => {
      const order = kubeGroupOrder(previous);
      order.splice(order.indexOf(after) + 1, 0, id);
      return orderKubeGroups(
        {
          ...previous,
          groups: [
            ...previous.groups,
            {
              id,
              size: 1,
              cluster: {
                key: clusterKey(item),
                label: clusterLabel(item),
                connectionId: item.connectionId,
                tabs: [tab],
                active: tab,
              },
            },
          ],
        },
        order,
      );
    });
    return true;
  }

  function transferResource(source: DraggedResource, destination: string, copy = false) {
    if (onGroupTransfer) {
      onGroupTransfer(source, destination, copy);
      return;
    }
    if (navigationLocked || (source.group === destination && !copy)) return;
    try {
      const origin = groupRegistry.current.get(source.group);
      const current = origin?.read(source.tab.id, clusterKey(source.cluster));
      if (
        !current ||
        clusterKey(current.cluster) !== clusterKey(source.cluster) ||
        current.cluster.connectionId !== source.cluster.connectionId
      ) {
        throw new Error("来源标签或连接已变化，请重新拖动或选择标签。");
      }
      if (destination === "new") {
        if (!openGroup(current.cluster, current.tab, source.group)) return;
      } else {
        const target = groupRegistry.current.get(destination);
        if (!target) throw new Error("目标分组已关闭，请重新选择。");
        target.accept(current);
      }
      if (!copy) origin!.remove(current.tab.id, clusterKey(current.cluster));
    } catch (reason) {
      setError(String(reason));
    }
  }

  function transferTool(id: string, destination?: string) {
    if (onToolTransfer) {
      onToolTransfer(id, destination);
      return;
    }
    if (navigationLocked) return;
    try {
      const tool = toolWorkspace.getState().tools.find((t) => t.id === id);
      const origin = tool && groupRegistry.current.get(tool.origin);
      const source = origin?.readTool(id);
      if (!tool || !source) throw new Error("工具来源正在读取、编辑或连接已变化，请稍后重试。");
      if (!destination) {
        const retired = retiredGroups.find((group) => group.id === tool.origin);
        if (retired) {
          if (layout.groups.length >= kubeGroupLimit - 1)
            throw new Error("分组已满，请关闭一个分组后恢复原工具区。");
          setLayout((previous) => ({ ...previous, groups: [...previous.groups, retired] }));
          setRetiredGroups((previous) => previous.filter((group) => group.id !== retired.id));
        }
        origin!.restoreTool(id);
      } else if (destination === "new") {
        if (!openGroup(source.cluster, source.tab, tool.target ?? tool.origin)) return;
        destination = focusGroup.current!;
      } else {
        const target = groupRegistry.current.get(destination);
        if (!target || !orderedGroups.includes(destination)) throw new Error("目标分组已关闭。");
        target.acceptTool(id);
      }
      placeTool(toolWorkspace, id, destination);
    } catch (reason) {
      setError(String(reason));
    }
  }

  function selectNavigationGroup(target: EventTarget) {
    if (pane || !(target instanceof Element)) return;
    const id = target.closest<HTMLElement>("[data-group-id]")?.dataset.groupId;
    if (id && orderedGroups.includes(id)) setFocusedGroup(id);
  }

  function closeGroup(id: string) {
    if (groupLocks[id]) return;
    toolWorkspace.setState((state) => ({
      pending: state.pending.filter((tool) => tool.origin !== id && tool.target !== id),
    }));
    const tools = toolWorkspace.getState().tools;
    for (const tool of tools.filter((tool) => tool.target === id && tool.origin !== id)) tool.close();
    const group = layout.groups.find((row) => row.id === id);
    if (group && tools.some((tool) => tool.origin === id && tool.target && tool.target !== id)) {
      setRetiredGroups((previous) => [...previous, group]);
      for (const tool of tools.filter((tool) => tool.origin === id && (!tool.target || tool.target === id)))
        tool.close();
    }
    groupClusters.current.delete(id);
    if (focusedGroup === id) setFocusedGroup("primary");
    setGroupLocks((previous) => {
      const next = { ...previous };
      delete next[id];
      return next;
    });
    setLayout((previous) =>
      orderKubeGroups(
        { ...previous, groups: previous.groups.filter((row) => row.id !== id) },
        kubeGroupOrder(previous),
      ),
    );
  }

  function moveGroup(id: string, target: string) {
    if (navigationLocked || groupLocked || id === target) return;
    focusGroup.current = id;
    setLayout((previous) => {
      const order = kubeGroupOrder(previous);
      const from = order.indexOf(id),
        to = order.indexOf(target);
      if (from < 0 || to < 0) return previous;
      order.splice(from, 1);
      order.splice(to, 0, id);
      return orderKubeGroups(previous, order);
    });
  }

  function groupHeading(id: string, label: string, title: string, extra?: ReactNode) {
    const index = orderedGroups.indexOf(id);
    return (
      <div
        className="kube-group-heading"
        draggable={!navigationLocked}
        title={`${title} · 拖动调整分组顺序`}
        onDragStart={(event) => {
          if (navigationLocked) {
            event.preventDefault();
            return;
          }
          event.stopPropagation();
          draggingGroup.current = id;
          event.dataTransfer.setData("application/x-conch-group", id);
          event.dataTransfer.effectAllowed = "move";
        }}
        onDragEnd={() => {
          draggingGroup.current = undefined;
        }}
        onDragOver={(event) => {
          if (!draggingGroup.current || navigationLocked) return;
          event.preventDefault();
          event.stopPropagation();
          event.dataTransfer.dropEffect = "move";
        }}
        onDrop={(event) => {
          const source = draggingGroup.current;
          if (!source || navigationLocked) return;
          event.preventDefault();
          event.stopPropagation();
          draggingGroup.current = undefined;
          moveGroup(source, id);
        }}
      >
        <Layers3 size={13} className="shrink-0 text-accent" aria-hidden="true" />
        <span className="min-w-0 flex-1 truncate">
          {label} · {title}
        </span>
        {([-1, 1] as const).map((direction) => (
          <button
            key={direction}
            className="toolbar-button"
            aria-label={direction < 0 ? "分组向左移动" : "分组向右移动"}
            title={direction < 0 ? "分组向左移动" : "分组向右移动"}
            disabled={navigationLocked || !orderedGroups[index + direction]}
            onClick={() => moveGroup(id, orderedGroups[index + direction])}
          >
            {direction < 0 ? <ArrowLeft size={12} /> : <ArrowRight size={12} />}
          </button>
        ))}
        {extra}
      </div>
    );
  }

  function dropResource(event: DragEvent, newGroup: boolean) {
    const tool = toolWorkspace.getState().dragged;
    if (tool && !toolTransferBlocked) {
      event.preventDefault();
      event.stopPropagation();
      transferTool(tool, newGroup ? "new" : groupId);
      toolWorkspace.setState({ dragged: undefined });
      return;
    }
    const dragged = resourceDrag.current;
    if (!dragged || transferBlocked || !cluster) return;
    event.preventDefault();
    event.stopPropagation();
    transferResource(dragged, newGroup ? "new" : groupId, event.altKey);
    resourceDrag.current = undefined;
  }

  function acceptResourceDrag(event: DragEvent, _newGroup: boolean) {
    if (toolWorkspace.getState().dragged && !toolTransferBlocked) {
      event.preventDefault();
      event.stopPropagation();
      event.dataTransfer.dropEffect = "move";
      return;
    }
    const dragged = resourceDrag.current;
    if (!dragged || transferBlocked || !cluster) return;
    event.preventDefault();
    event.stopPropagation();
    event.dataTransfer.dropEffect = event.altKey ? "copy" : "move";
  }

  return {
    openGroup,
    transferResource,
    transferTool,
    selectNavigationGroup,
    closeGroup,
    moveGroup,
    groupHeading,
    dropResource,
    acceptResourceDrag,
  };
}
