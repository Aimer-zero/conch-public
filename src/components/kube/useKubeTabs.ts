import { ipc } from "../../lib/ipc";
import type { KubeScope } from "../../lib/kube";
import {
  kubeGroupOrder,
  kubeWorkspaceSnapshot,
  saveKubeWorkspace,
  type ClusterTabs,
  type ResourceTarget,
  type SavedCluster,
} from "../../lib/kubeWorkspace";
import { readClusterPrefs } from "../../lib/kubeClusterPrefs";
import { snapshotToolWorkspace } from "./KubernetesToolWorkspace";
import type { KubePanelHookContext } from "./kubePanelStore";
import {
  clusterKey,
  clusterLabel,
  clusterScope,
  type Cluster,
  type Resource,
  type ViewTab,
} from "./kubePanelTypes";

export interface UseKubeTabsDeps {
  loadResource: (
    next: Resource,
    target?: ResourceTarget,
    nextScope?: KubeScope,
    selection?: string[],
  ) => void;
}

export function useKubeTabs(ctx: KubePanelHookContext, { loadResource }: UseKubeTabsDeps) {
  const { state, runtime, props, derived } = ctx;
  const pane = !!props.pane;
  const { onClosePane } = props;
  const {
    detached,
    groupId,
    allClusters,
    activeContextKey,
    contextUnavailable,
    needsContextRefresh,
    contextPaused,
    scope,
    toolWorkspace,
    mainTool,
    mainTools,
    editing,
    splitEditing,
    navigationLocked,
    showResources,
    groupRegistry,
  } = derived;
  const { groupLocked } = props;
  const {
    cluster,
    setCluster,
    resource,
    setResource,
    namespace,
    setNamespace,
    namespaceSet,
    setNamespaceSet,
    owner,
    setOwner,
    query,
    searchMode,
    selected,
    setSelected,
    attentionOnly,
    setAttentionOnly,
    tabs,
    setTabs,
    tabId,
    setTabId,
    setTabRevision,
    layout,
    setLayout,
    rolloutTracking,
    restorePending,
    restoreNotice,
    setRestoreNotice,
    setRestoreProblem,
    favorites,
    setReplaceFavorite,
    setFavoriteNotice,
    aksBusy,
    setPending,
    setError,
    setChecked,
    setBatch,
    setPodBatch,
    setArgoBatch,
    setMissingContextKey,
    setOverview,
    setPods,
    setDeployments,
    setResourceRows,
    setNamespaces,
    setNamespaceError,
    setNamespaceRevision,
    setConnecting,
    setCloudConnecting,
    setAdding,
    setFocusedGroup,
    setCompactNavigationOpen,
    setClusterExpanded,
    setWorkloadsOpen,
    setResourceOpen,
    setSearch,
    clearSelection,
  } = state;
  const {
    clusterRef,
    clusterTabs,
    savedClusters,
    rememberedNamespaces,
    groupClusters,
    windowSave,
    requestId,
  } = runtime;
  function currentTab(): ViewTab {
    return {
      ...tabs.find((tab) => tab.id === tabId),
      id: tabId,
      resource,
      namespace,
      namespaceSet,
      owner,
      query,
      searchMode,
      selected,
      attentionOnly,
    };
  }

  function clearScope() {
    requestId.current++;
    setPending("");
    setChecked([]);
    setBatch(undefined);
    setPodBatch(undefined);
    setArgoBatch(undefined);
    setNamespaceSet([]);
    setTabs([]);
    setTabId("");
    setMissingContextKey("");
    setOverview(undefined);
    setPods(undefined);
    setDeployments(undefined);
    setResourceRows(undefined);
    setOwner(undefined);
    setSearch("");
    setAttentionOnly(false);
    clearSelection();
  }

  function writeWorkspace(activeKey: string) {
    if (detached) {
      const snapshot = kubeWorkspaceSnapshot(
        activeKey,
        [...savedClusters.current.values()],
        true,
        rolloutTracking,
        layout,
        snapshotToolWorkspace(toolWorkspace, kubeGroupOrder(layout)),
      );
      if (snapshot === windowSave.latest) return;
      windowSave.latest = snapshot;
      windowSave.tail = windowSave.tail
        .then(() => ipc.kubeWindowSave(snapshot))
        .catch((reason) => {
          if (windowSave.latest === snapshot) {
            windowSave.latest = undefined;
            setRestoreNotice(`无法保存独立窗口布局：${String(reason)}`);
          }
        });
      return;
    }
    try {
      saveKubeWorkspace(
        activeKey,
        [...savedClusters.current.values()],
        rolloutTracking,
        layout,
        snapshotToolWorkspace(toolWorkspace, kubeGroupOrder(layout)),
      );
      if (restoreNotice) setRestoreNotice("");
    } catch {
      setRestoreNotice("无法保存 Kubernetes 固定标签，请检查本机存储。");
    }
  }

  function rememberClusterTabs() {
    if (!cluster || !tabId || contextUnavailable) return;
    const key = clusterKey(cluster);
    const active = currentTab();
    clusterTabs.current.set(key, {
      key,
      label: clusterLabel(cluster),
      tabs: tabs.map((tab) => (tab.id === tabId ? active : tab)),
      active,
      connectionId: cluster.connectionId,
    });
    const oldest = clusterTabs.current.keys().next().value;
    if (clusterTabs.current.size > 16 && oldest !== undefined) clusterTabs.current.delete(oldest);
  }

  function home(remember = true) {
    if (editing) return;
    if (!pane) setFocusedGroup("primary");
    showResources();
    if (remember) rememberClusterTabs();
    if (!pane && !restorePending) writeWorkspace("");
    clearScope();
    clusterRef.current = undefined;
    setCluster(undefined);
    setNamespace("");
    setNamespaces([]);
    setNamespaceError("");
    setConnecting(false);
    setCloudConnecting(undefined);
    setAdding(false);
    setResource("overview");
  }

  function resumeContext() {
    setNamespaceRevision((value) => value + 1);
    loadResource(resource, owner);
  }

  function chooseContext(
    item: Cluster,
    reconnect = false,
    incomingTabs?: ClusterTabs<Resource>,
    restoring = false,
  ) {
    if (!restoring && (!pane || cluster)) showResources();
    if (
      !incomingTabs &&
      !reconnect &&
      cluster &&
      clusterKey(cluster) === clusterKey(item) &&
      cluster.connectionId === item.connectionId
    ) {
      if (needsContextRefresh) resumeContext();
      return;
    }
    if (cluster && clusterKey(cluster) !== clusterKey(item)) rememberClusterTabs();
    const key = clusterKey(item);
    const cached = incomingTabs ?? clusterTabs.current.get(key) ?? savedClusters.current.get(key);
    if (reconnect || (cached && cached.connectionId !== item.connectionId)) {
      clusterTabs.current.delete(key);
      rememberedNamespaces.current.delete(key);
      if (savedClusters.current.delete(key)) writeWorkspace("");
    }
    const saved = !reconnect && cached?.connectionId === item.connectionId ? cached : undefined;
    const initialNamespace =
      rememberedNamespaces.current.get(key) ??
      readClusterPrefs(clusterScope(item, "")).defaultNamespace ??
      item.namespace;
    const tab: ViewTab = saved?.active ?? {
      id: crypto.randomUUID(),
      resource: "overview",
      namespace: initialNamespace,
      namespaceSet: [],
      query: "",
      selected: "",
      attentionOnly: false,
    };
    clearScope();
    setConnecting(false);
    setCloudConnecting(undefined);
    setAdding(false);
    setRestoreProblem(undefined);
    clusterRef.current = item;
    setCluster(item);
    setCompactNavigationOpen(false);
    setTabId(tab.id);
    setTabs(saved?.tabs ?? [tab]);
    setClusterExpanded(true);
    setWorkloadsOpen(true);
    setResourceOpen({});
    setNamespaces([]);
    setNamespaceError("");
    setNamespace(tab.namespace);
    setNamespaceSet(tab.namespaceSet);
    loadResource(tab.resource, tab.owner, clusterScope(item, tab.namespace), tab.namespaceSet);
    setSearch(tab.query, tab.searchMode);
    if (!tab.owner?.linked) setSelected(tab.selected);
    setAttentionOnly(tab.attentionOnly);
  }

  function connectGroup(item: Cluster, target: string, reconnect: boolean) {
    try {
      if (
        target !== groupId &&
        (!item.connectionId ||
          !allClusters.some(
            (current) =>
              clusterKey(current) === clusterKey(item) && current.connectionId === item.connectionId,
          ))
      ) {
        throw new Error("集群来源已变化，请重新读取集群来源。");
      }
      if (target === groupId) chooseContext(item, reconnect);
      else {
        const group = layout.groups.find((row) => row.id === target);
        if (!group) throw new Error("目标分组已关闭，请重新选择。");
        const handle = groupRegistry.current.get(target);
        if (handle) handle.connect(item, reconnect);
        else {
          const tab: ViewTab = {
            id: crypto.randomUUID(),
            resource: "overview",
            namespace: item.namespace,
            namespaceSet: [],
            query: "",
            selected: "",
            attentionOnly: false,
          };
          const key = clusterKey(item);
          const retained = [
            ...new Map([...(group.clusters ?? []), group.cluster].map((row) => [row.key, row])).values(),
          ];
          const cached =
            !reconnect && retained.find((row) => row.key === key && row.connectionId === item.connectionId);
          setLayout((previous) => ({
            ...previous,
            groups: previous.groups.map((row) =>
              row.id === target
                ? {
                    ...row,
                    clusters: retained.filter((r) => r.key !== key),
                    cluster: cached || {
                      key,
                      label: clusterLabel(item),
                      connectionId: item.connectionId!,
                      tabs: [tab],
                      active: tab,
                    },
                  }
                : row,
            ),
          }));
        }
        groupClusters.current.set(target, item);
      }
      if (!pane) setFocusedGroup(target);
      setClusterExpanded(true);
      setFavoriteNotice("");
    } catch (reason) {
      setFavoriteNotice(String(reason));
    }
  }

  function openCluster(item: Cluster, reconnect = false, target = groupId) {
    if (editing) return;
    if ((item.profile || item.cloud) && !item.connectionId) {
      setError("无法核对云集群的 kubeconfig。请重新读取集群来源，或重新接入此集群。");
      return;
    }
    const key = clusterKey(item);
    const favorite = favorites.find((entry) => entry.key === key);
    const saved = savedClusters.current.get(key);
    const targetState = layout.groups.find((group) => group.id === target)?.cluster;
    const identity =
      groupRegistry.current.get(target)?.connectionId(key) ??
      (targetState?.key === key ? targetState.connectionId : undefined);
    if (
      (favorite && favorite.connectionId !== item.connectionId) ||
      (saved && saved.connectionId !== item.connectionId) ||
      (identity && identity !== item.connectionId)
    ) {
      setReplaceFavorite({ cluster: item, group: target });
      return;
    }
    connectGroup(item, target, reconnect);
  }

  function prepareTabReturn(item: Cluster, sourceTab: ViewTab, matches?: (tab: ViewTab) => boolean) {
    const key = clusterKey(item);
    const stored = clusterTabs.current.get(key) ?? savedClusters.current.get(key);
    if (stored && stored.connectionId !== item.connectionId)
      throw new Error("目标分组保留了此名称下的原连接标签，请先确认新的集群连接。");
    const here = activeContextKey === key && cluster?.connectionId === item.connectionId;
    const existing = here
      ? tabs.map((tab) => (tab.id === tabId ? currentTab() : tab))
      : stored?.connectionId === item.connectionId
        ? (stored?.tabs ?? [])
        : [];
    const snapshot = (tab: ViewTab) =>
      kubeWorkspaceSnapshot(
        key,
        [{ key, label: "", connectionId: item.connectionId, active: tab, tabs: [tab] }],
        true,
      );
    const incomingSnapshot = snapshot(sourceTab);
    const identical = existing.find(
      matches ?? ((tab) => tab.id === sourceTab.id && snapshot(tab) === incomingSnapshot),
    );
    if (!identical && existing.length >= 16)
      throw new Error("目标分组已有 16 个资源标签，请关闭一个后重试。");
    const tab = identical ?? { ...sourceTab, id: crypto.randomUUID() };
    return () =>
      chooseContext(item, false, {
        tabs: identical ? existing : [...existing, tab],
        active: tab,
        connectionId: item.connectionId,
      });
  }

  function groupConnections(): SavedCluster<Resource>[] {
    const entries = new Map(savedClusters.current);
    for (const [key, row] of clusterTabs.current) entries.set(key, row);
    if (cluster && tabId) {
      const active = currentTab();
      entries.set(clusterKey(cluster), {
        key: clusterKey(cluster),
        label: clusterLabel(cluster),
        connectionId: cluster.connectionId,
        tabs: tabs.map((tab) => (tab.id === tabId ? active : tab)),
        active,
      });
    }
    return [...entries.values()].filter((row) => row.tabs.length);
  }

  function tabConnection(row: SavedCluster<Resource>) {
    return allClusters.find(
      (item) =>
        clusterKey(item) === row.key &&
        item.connectionId === row.connectionId &&
        (row.key === activeContextKey || !!item.connectionId),
    );
  }

  function activateTab(tab: ViewTab, afterCommit = false) {
    if (editing && !afterCommit) return;
    showResources();
    setTabs((previous) => previous.map((item) => (item.id === tabId ? currentTab() : item)));
    setTabId(tab.id);
    setNamespace(tab.namespace);
    setNamespaceSet(tab.namespaceSet);
    if (contextPaused) {
      setResource(tab.resource);
      setOwner(tab.owner);
    } else loadResource(tab.resource, tab.owner, { ...scope, namespace: tab.namespace }, tab.namespaceSet);
    setSearch(tab.query, tab.searchMode);
    if (!tab.owner?.linked) setSelected(tab.selected);
    setAttentionOnly(tab.attentionOnly);
  }

  function activateConnectionTab(row: SavedCluster<Resource>, tab: ViewTab) {
    if (navigationLocked || groupLocked || aksBusy) return;
    if (row.key === activeContextKey && row.connectionId === cluster?.connectionId) {
      activateTab(tab);
      return;
    }
    const item = tabConnection(row);
    if (!item) {
      setError("原标签的集群连接不可用或身份已变化，请恢复原连接后重试。");
      return;
    }
    chooseContext(item, false, { ...row, active: tab });
  }

  function closeTab(id: string, key = activeContextKey) {
    if (navigationLocked || groupLocked) return;
    if (key !== activeContextKey) {
      for (const cache of [clusterTabs.current, savedClusters.current]) {
        const row = cache.get(key);
        if (!row) continue;
        const remaining = row.tabs.filter((tab) => tab.id !== id);
        if (remaining.length)
          cache.set(key, {
            ...row,
            tabs: remaining,
            active: remaining.find((tab) => tab.id === row.active.id) ?? remaining[remaining.length - 1],
          });
        else cache.delete(key);
      }
      setTabRevision((value) => value + 1);
      return;
    }
    const remaining = tabs.filter((tab) => tab.id !== id);
    const others = groupConnections().filter((row) => row.key !== key);
    if (!remaining.length && others.length) {
      const next = others.find((row) => tabConnection(row));
      if (next) {
        chooseContext(tabConnection(next)!, false, next);
        clusterTabs.current.delete(key);
        savedClusters.current.delete(key);
        return;
      }
    }
    if (!remaining.length && (mainTools.length || others.length)) {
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
      toolWorkspace.setState((state) => ({
        active: { ...state.active, [groupId]: mainTool || mainTools[0]?.id || "" },
      }));
      return;
    }
    if (pane && !remaining.length) {
      onClosePane?.();
      return;
    }
    setTabs(remaining);
    if (id !== tabId) return;
    if (remaining.length) {
      requestId.current++;
      setPending("");
      const returnTo = tabs.find((tab) => tab.id === id)?.returnTo;
      activateTab(remaining.find((tab) => tab.id === returnTo) ?? remaining[remaining.length - 1]);
    } else {
      if (cluster) {
        clusterTabs.current.delete(clusterKey(cluster));
        savedClusters.current.delete(clusterKey(cluster));
      }
      home(false);
    }
  }

  function pinTab(id: string, key = activeContextKey) {
    if (key !== activeContextKey) {
      const row = groupConnections().find((r) => r.key === key);
      if (!row) return;
      const next = {
        ...row,
        tabs: row.tabs.map((tab) => (tab.id === id ? { ...tab, preview: false } : tab)),
        active: row.active.id === id ? { ...row.active, preview: false } : row.active,
      };
      clusterTabs.current.set(key, next);
      savedClusters.current.set(key, { ...next, tabs: next.tabs.filter((tab) => !tab.preview) });
      setTabRevision((value) => value + 1);
      return;
    }
    setTabs((previous) =>
      previous.map((tab) => (tab.id === id && tab.preview ? { ...tab, preview: false } : tab)),
    );
  }

  function openResourceTab(
    next: Resource,
    {
      applySnapshot,
      target,
      preview = false,
      keepScope = false,
      inNamespace,
      afterCommit = false,
    }: {
      applySnapshot?: () => void;
      target?: ResourceTarget;
      preview?: boolean;
      keepScope?: boolean;
      inNamespace?: string;
      afterCommit?: boolean;
    } = {},
  ) {
    if (aksBusy || contextPaused || splitEditing || (editing && !afterCommit)) return;
    showResources();
    if (
      next === "argoOverview" &&
      inNamespace === undefined &&
      !target &&
      !applySnapshot &&
      !pane &&
      !tabs.some((tab) => tab.resource === next)
    )
      inNamespace = "";
    const nextNamespace = target?.namespace ?? inNamespace ?? namespace;
    const selection = target || inNamespace !== undefined ? [] : namespaceSet;
    const open =
      applySnapshot ??
      (() => {
        if (target || inNamespace !== undefined) {
          setNamespace(nextNamespace);
          setNamespaceSet(selection);
        }
        loadResource(next, target, { ...scope, namespace: nextNamespace }, selection);
      });
    const known = tabs.find((tab) => {
      const current = tab.id === tabId ? currentTab() : tab;
      if (current.resource !== next) return false;
      if (
        (keepScope || inNamespace !== undefined) &&
        (current.namespace !== nextNamespace ||
          current.namespaceSet.length !== selection.length ||
          current.namespaceSet.some((name) => !selection.includes(name)))
      )
        return false;
      if (!target) return !current.owner;
      const previous = current.owner;
      return (
        previous &&
        previous.linked === target.linked &&
        previous.eventSource === target.eventSource &&
        previous.namespace === target.namespace &&
        previous.name === target.name &&
        (!target.uid || target.uid === previous.uid)
      );
    });
    if (known) {
      if (applySnapshot) {
        setTabs((previous) => previous.map((tab) => (tab.id === tabId ? currentTab() : tab)));
        setTabId(known.id);
        open();
      } else if (known.id !== tabId) {
        if (target?.linked || target?.eventSource)
          setTabs((previous) =>
            previous.map((tab) => (tab.id === known.id ? { ...tab, returnTo: tabId } : tab)),
          );
        activateTab(known, afterCommit);
      } else if (target || inNamespace !== undefined) {
        open();
      }
      if (!preview && known.preview) pinTab(known.id);
      return;
    }
    const replaced = preview ? tabs.find((tab) => tab.preview) : undefined;
    if (!replaced && tabs.length >= 16) {
      setError("已打开 16 个资源标签，请先关闭一个。");
      return;
    }
    const tab: ViewTab = {
      id: crypto.randomUUID(),
      resource: next,
      namespace: nextNamespace,
      namespaceSet: selection,
      owner: target,
      query: "",
      selected: "",
      attentionOnly: false,
      preview,
      returnTo: target?.linked || target?.eventSource ? tabId : undefined,
    };
    setTabs((previous) => {
      const updated = previous.map((item) =>
        item.id === replaced?.id ? tab : item.id === tabId ? currentTab() : item,
      );
      return replaced ? updated : [...updated, tab];
    });
    setTabId(tab.id);
    open();
  }

  return {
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
  };
}
