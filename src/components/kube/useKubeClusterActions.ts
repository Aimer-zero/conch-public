import { ipc } from "../../lib/ipc";
import type {
  AksProfile,
  KubeArgoBatchAction,
  KubeCloudConnection,
  KubeDeployment,
  KubeDiscoverySource,
  KubePod,
  KubePodBatchAction,
  KubePodRef,
  KubeResourceKind,
  KubeResourceRow,
} from "../../lib/kube";
import { kubeGroupOrder, orderKubeGroups, type ResourceTarget } from "../../lib/kubeWorkspace";
import { useEffect } from "react";
import { matchK3sTunnelMeta, k3sSessionMatches, restoreK3sTunnel, onK3sRestored } from "../../lib/k3sTunnels";
import { useSessionStore } from "../../stores/sessions";
import { useToastStore } from "../../stores/toast";
import type { PodAction, ResourceAction } from "./KubernetesObjectActions";
import { kubeResourceViews } from "./KubernetesResourceTable";
import type { KubePanelHookContext } from "./kubePanelStore";
import {
  aksContext,
  canBatchPod,
  cloudContext,
  clusterKey,
  clusterLabel,
  clusterScope,
  favoritesKey,
  readSources,
  sameConnection,
  type Cluster,
  type Favorite,
  type Resource,
  type YamlEditor,
} from "./kubePanelTypes";

export interface UseKubeClusterActionsDeps {
  writeWorkspace: (activeKey: string) => void;
  home: (remember?: boolean) => void;
  openCluster: (item: Cluster, reconnect?: boolean, target?: string) => void;
  pinTab: (id: string, key?: string) => void;
  loadResource: (next: Resource, target?: ResourceTarget) => void;
  refreshObject: (kind: KubeResourceKind) => void;
}

export function useKubeClusterActions(
  ctx: KubePanelHookContext,
  { writeWorkspace, home, openCluster, pinTab, loadResource, refreshObject }: UseKubeClusterActionsDeps,
) {
  const { state, runtime, props, derived } = ctx;
  const pane = !!props.pane;
  const {
    allClusters,
    scope,
    activeClusterName,
    kind,
    podBatchNamespace,
    argoBatchNamespace,
    visiblePods,
    podBatchRows,
    yamlUnavailable,
    busy,
    editing,
    contextPaused,
    read,
    removeDocks,
  } = derived;
  const {
    resource,
    owner,
    tabId,
    namespace,
    namespaceSet,
    selected,
    setSelected,
    relatedPod,
    setRelatedPod,
    setPods,
    setChecked,
    setPodBatch,
    setArgoBatch,
    setYaml,
    favorites,
    setFavorites,
    setFavoriteNotice,
    setLocal,
    setProfiles,
    setClouds,
    setConnecting,
    setCloudConnecting,
    setK3sImporting,
    setAdding,
    setClusterSearch,
    setError,
    setLayout,
    setClusterProbes,
    reconnectingK3s,
    setReconnectingK3s,
  } = state;
  const { clusterRef, inventoryRevision, clusterTabs, rememberedNamespaces, savedClusters } = runtime;
  function applySources([localResult, aks, cloud]: Awaited<ReturnType<typeof readSources>>) {
    if (localResult.status === "fulfilled") setLocal(localResult.value);
    if (aks.status === "fulfilled") setProfiles(aks.value);
    if (cloud.status === "fulfilled") setClouds(cloud.value ?? []);
    const failures = [localResult, aks, cloud].filter((result) => result.status === "rejected");
    if (failures.length) setError(failures.map((result) => String(result.reason)).join("\n"));
  }

  function loadContexts() {
    const revision = ++inventoryRevision.current;
    void read("读取集群来源", readSources, (sources) => {
      if (revision === inventoryRevision.current) applySources(sources);
    });
  }

  function saveFavorites(next: Favorite[]) {
    try {
      localStorage.setItem(favoritesKey, JSON.stringify(next));
      setFavorites(next);
      setFavoriteNotice("");
      return true;
    } catch {
      setFavoriteNotice("无法保存集群收藏，请重试。");
      return false;
    }
  }

  function toggleFavorite(item: Cluster) {
    const key = clusterKey(item);
    saveFavorites(
      favorites.some((entry) => entry.key === key)
        ? favorites.filter((entry) => entry.key !== key)
        : [...favorites, { key, label: clusterLabel(item), connectionId: item.connectionId }],
    );
  }

  function forgetSource(id: string, folder?: boolean) {
    const matches = (p?: string) => (folder ? !!p?.startsWith(`${id}@`) : p === id);
    const removed = allClusters.filter((item) => matches(clusterScope(item, "").profile));
    for (const item of removed) {
      clusterTabs.current.delete(clusterKey(item));
      rememberedNamespaces.current.delete(clusterKey(item));
      savedClusters.current.delete(clusterKey(item));
    }
    if (!pane) writeWorkspace(clusterRef.current ? clusterKey(clusterRef.current) : "");
    removeDocks((dock) => matches(dock.scope.profile));
    const removedKeys = new Set(removed.map(clusterKey));
    setLayout((previous) =>
      orderKubeGroups(
        { ...previous, groups: previous.groups.filter((group) => !removedKeys.has(group.cluster.key)) },
        kubeGroupOrder(previous),
      ),
    );
    if (clusterRef.current && matches(clusterScope(clusterRef.current, "").profile)) home(false);
  }

  function toggleBatchRow(uid: string) {
    setChecked((previous) =>
      previous.includes(uid)
        ? previous.filter((id) => id !== uid)
        : previous.length < 20
          ? [...previous, uid]
          : previous,
    );
  }

  function checkPods(uids: string[], select: boolean) {
    setChecked((previous) => {
      const sel = visiblePods
        .filter((row) => previous.includes(row.uid) && canBatchPod(row))
        .map((row) => row.uid);
      return select ? [...new Set([...sel, ...uids])].slice(0, 20) : sel.filter((uid) => !uids.includes(uid));
    });
  }

  function openPodBatch(action: KubePodBatchAction) {
    if (busy || editing || contextPaused || !podBatchRows.length) return;
    pinTab(tabId);
    setPodBatch({
      action,
      rows: podBatchRows.map(({ uid, name, namespace: ns }) => ({ uid, name, namespace: ns })),
      scope: { ...scope, namespace: podBatchNamespace },
      tabId,
      clusterName: activeClusterName,
      namespaces: namespaceSet,
    });
  }

  function openArgoBatch(action: KubeArgoBatchAction, rows: KubeResourceRow[]) {
    if (
      busy ||
      editing ||
      contextPaused ||
      !rows.length ||
      (resource !== "argoApplications" && resource !== "argoOverview")
    )
      return;
    pinTab(tabId);
    setArgoBatch({
      action,
      source: resource,
      rows,
      scope: { ...scope, namespace: argoBatchNamespace },
      tabId,
      clusterName: activeClusterName,
      namespaces: namespaceSet,
    });
  }

  function openYaml(editor: YamlEditor) {
    pinTab(editor.tabId);
    setYaml(editor);
  }

  function openObjectAction(
    resKind: KubeResourceKind,
    row: KubeResourceRow,
    mode: ResourceAction,
    analysisRun?: KubePodRef,
  ) {
    if (busy || contextPaused || editing || (!row.namespace && !kubeResourceViews[resKind].clusterWide))
      return;
    openYaml({
      type: "object",
      mode,
      kind: resKind,
      row,
      analysisRun,
      scope: { ...scope, namespace: row.namespace },
      clusterName: activeClusterName,
      tabId,
    });
  }

  function canDeleteDeployment(row: KubeDeployment) {
    return (
      !busy && !contextPaused && !editing && !!(row.namespace || namespace) && row.status !== "terminating"
    );
  }

  function openDeploymentDelete(row: KubeDeployment) {
    if (!canDeleteDeployment(row)) return;
    openYaml({
      type: "deploymentDelete",
      row,
      scope: { ...scope, namespace: row.namespace || namespace },
      clusterName: activeClusterName,
      tabId,
    });
  }

  function finishObjectAction(editor: Extract<YamlEditor, { type: "object" }>) {
    setYaml(undefined);
    if (yamlUnavailable) return;
    if (editor.tracked && (kind !== editor.kind || !sameConnection(scope, editor.scope))) return;
    if (editor.mode !== "delete") {
      refreshObject(editor.analysisRun ? "argoAnalysisRuns" : editor.kind);
      return;
    }
    if (selected === editor.row.uid) setSelected("");
    if (owner?.linked) {
      loadResource(editor.kind);
      return;
    }
    refreshObject(editor.kind);
  }

  function openPodAction(row: KubePod, mode: PodAction) {
    if (
      busy ||
      contextPaused ||
      editing ||
      !row.namespace ||
      (mode !== "edit" && row.phase === "Terminating")
    )
      return;
    openYaml({
      type: "pod",
      mode,
      row,
      scope: { ...scope, namespace: row.namespace },
      clusterName: activeClusterName,
      tabId,
    });
  }

  function finishPodAction(editor: Extract<YamlEditor, { type: "pod" }>) {
    setYaml(undefined);
    if (yamlUnavailable) return;
    if (editor.mode === "edit") {
      void read(
        "刷新 Pod 详情",
        () => ipc.kubePodDetail(editor.scope, { name: editor.row.name, uid: editor.row.uid }),
        (next) => {
          if (relatedPod?.uid === next.uid) setRelatedPod(next);
          else
            setPods(
              (previous) =>
                previous && {
                  ...previous,
                  items: previous.items.map((item) => (item.uid === next.uid ? next : item)),
                },
            );
        },
      );
      return;
    }
    if (relatedPod?.uid === editor.row.uid) setRelatedPod(undefined);
    else if (resource === "pods") loadResource("pods", owner);
  }

  function backToAdd() {
    setConnecting(false);
    setCloudConnecting(undefined);
    setK3sImporting(false);
  }
  function trackCloud(source: KubeDiscoverySource) {
    void read(
      "保存云集群发现范围",
      () => ipc.kubeDiscoveryTrack(source, true),
      () => home(),
    );
  }
  function openAksProfile(p: AksProfile) {
    setProfiles((previous) => [...previous.filter((item) => item.id !== p.id), p]);
    openCluster(aksContext(p));
  }
  function openCloudConnection(connection: KubeCloudConnection) {
    setClouds((previous) => [...previous.filter((item) => item.id !== connection.id), connection]);
    openCluster(cloudContext(connection));
  }

  function linkConfig(folder = false) {
    void read(
      folder ? "同步 kubeconfig 目录" : "接入 kubeconfig",
      async () => {
        const result = await (folder ? ipc.kubeLinkConfigFolder() : ipc.kubeLinkConfig());
        if (!result.accepted) return result;
        const revision = ++inventoryRevision.current;
        try {
          const inventory = await ipc.kubeContexts();
          if (revision === inventoryRevision.current) setLocal(inventory);
        } catch (reason) {
          result.errors.push(`已接入配置，刷新集群目录失败：${String(reason)}`);
        }
        return result;
      },
      (result) => {
        if (result.accepted) {
          setAdding(false);
          setClusterSearch("");
        }
        if (result.errors.length) setError(result.errors.join("\n"));
      },
    );
  }

  function toggleHomeDiscovery(enabled: boolean) {
    const revision = ++inventoryRevision.current;
    void read(
      "更新自动发现",
      () => ipc.kubeSetHomeConfigDiscovery(enabled),
      (inventory) => {
        if (revision === inventoryRevision.current) setLocal(inventory);
      },
    );
  }

  function probeCluster(item: Cluster) {
    const key = clusterKey(item);
    setClusterProbes((prev) => ({ ...prev, [key]: { ...prev[key], pending: true } }));
    void ipc.kubeClusterProbe(clusterScope(item, "")).then(
      (result) => setClusterProbes((prev) => ({ ...prev, [key]: result })),
      (reason) =>
        setClusterProbes((prev) => ({
          ...prev,
          [key]: { reachable: false, version: "", platform: "", latencyMs: 0, error: String(reason) },
        })),
    );
  }

  useEffect(() =>
    onK3sRestored(({ sourceId, inventory }) => {
      ++inventoryRevision.current;
      setLocal(inventory);
      const current = clusterRef.current;
      if (!current || current.sourceId !== sourceId) return;
      const refreshed = inventory.contexts.find((c) => c.sourceId === sourceId && c.name === current.name);
      if (!refreshed) return;
      probeCluster(refreshed);
      if (current.connectionId !== refreshed.connectionId) {
        openCluster(refreshed, true);
      } else {
        state.setNamespaceRevision((v) => v + 1);
        if (!editing) loadResource(resource, owner);
      }
    }),
  );
  async function reconnectK3sTunnel(item: Cluster) {
    const meta = matchK3sTunnelMeta(item.sourceId, item.source);
    if (!meta || meta.useTunnel === false || !item.sourceId || reconnectingK3s) return;
    const sshTab = useSessionStore.getState().tabs.find((tab) => k3sSessionMatches(meta, tab));
    if (!sshTab) {
      useToastStore.getState().push("error", `请先连接 SSH 主机「${meta.label}」，再重连 k3s 隧道`);
      return;
    }
    setReconnectingK3s(true);
    try {
      const res = await restoreK3sTunnel(meta, sshTab.sessionId, item.sourceId);
      useToastStore.getState().push("success", `k3s SSH 隧道已重建（127.0.0.1:${res.tunnelPort ?? "auto"}）`);
    } catch (reason) {
      useToastStore.getState().push("error", `重连 k3s 隧道失败：${String(reason)}`);
    } finally {
      setReconnectingK3s(false);
    }
  }

  return {
    applySources,
    loadContexts,
    saveFavorites,
    toggleFavorite,
    forgetSource,
    toggleBatchRow,
    checkPods,
    openPodBatch,
    openArgoBatch,
    openYaml,
    openObjectAction,
    canDeleteDeployment,
    openDeploymentDelete,
    finishObjectAction,
    openPodAction,
    finishPodAction,
    backToAdd,
    trackCloud,
    openAksProfile,
    openCloudConnection,
    linkConfig,
    toggleHomeDiscovery,
    probeCluster,
    reconnectK3sTunnel,
  };
}
