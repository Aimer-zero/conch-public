import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { ScrollText } from "lucide-react";
import { ipc } from "../../lib/ipc";
import { getCrdCustomColumns } from "../../lib/kubeCrdColumns";
import { isMetricsUnavailableError } from "../../lib/ipcDockerKube";
import {
  freshPodUsage,
  kubeNamespacePages,
  type KubeDeployment,
  type KubePage,
  type KubePod,
  type KubePodLink,
  type KubePodRef,
  type KubePodUsage,
  type KubeResourceKind,
  type KubeResourceLink,
  type KubeResourceRow,
  type KubeScope,
  type KubeWatchChange,
  type KubeWatchRow,
} from "../../lib/kube";
import { kubeGroupLimit, type ResourceTarget } from "../../lib/kubeWorkspace";
import { summarizeCrdEcosystems, type CrdEcosystemId } from "../../lib/kubeCrdEcosystem";
import type { WorkloadView } from "./KubernetesOverview";
import { isKubeResource, kubeResourceViews } from "./KubernetesResourceTable";
import { useKubernetesClaimUsage } from "./useKubernetesClaimUsage";
import { useKubernetesNodeUsage } from "./useKubernetesNodeUsage";
import {
  mergeKubeChanges,
  replaceWatchNamespace,
  useKubernetesWatch,
  watchVersions,
} from "./useKubernetesWatch";
import type { KubePanelHookContext } from "./kubePanelStore";
import {
  clusterScope,
  logControllerKinds,
  resourceKindByApiKind,
  sameConnection,
  type Resource,
  type ViewTab,
} from "./kubePanelTypes";

const SWR_TTL_MS = 180_000;
const SWR_MAX_ENTRIES = 32;

interface SwrEntry<T> {
  page: KubePage<T>;
  ts: number;
}

const kubeSwrCache = new Map<string, SwrEntry<unknown>>();
const kubeCrdCountCache = new Map<string, Record<CrdEcosystemId, number>>();

function swrClusterKey(scope: Pick<KubeScope, "connectionId" | "profile" | "context">): string {
  return `${scope.connectionId ?? ""}::${scope.profile ?? ""}::${scope.context}`;
}

function swrPageKey(scope: KubeScope, selection: string[], next: Resource, target?: ResourceTarget): string {
  const nsKey = selection.length ? [...selection].sort().join(",") : scope.namespace;
  return `${swrClusterKey(scope)}::${nsKey}::${next}::${target?.uid ?? ""}`;
}

function swrGet<T>(key: string): KubePage<T> | undefined {
  const entry = kubeSwrCache.get(key);
  if (!entry) return undefined;
  if (Date.now() - entry.ts > SWR_TTL_MS) {
    kubeSwrCache.delete(key);
    return undefined;
  }
  return entry.page as KubePage<T>;
}

function swrSet<T>(key: string, page: KubePage<T>): void {
  if (kubeSwrCache.has(key)) kubeSwrCache.delete(key);
  kubeSwrCache.set(key, { page, ts: Date.now() });
  if (kubeSwrCache.size > SWR_MAX_ENTRIES) {
    const oldest = kubeSwrCache.keys().next().value;
    if (oldest !== undefined) kubeSwrCache.delete(oldest);
  }
}

export function getCachedCrdEcosystemCounts(
  scope: Pick<KubeScope, "connectionId" | "profile" | "context">,
): Record<CrdEcosystemId, number> | undefined {
  if (!scope.context) return undefined;
  return kubeCrdCountCache.get(swrClusterKey(scope));
}

export function useKubeWatchAndLoad(ctx: KubePanelHookContext) {
  const { state, runtime, props, derived } = ctx;
  const pane = !!props.pane;
  const {
    allClusters,
    scope,
    context,
    profile,
    podNamespace,
    kind,
    clusterWide,
    busy,
    editing,
    contextPaused,
    contextUnavailable,
    read,
  } = derived;
  const {
    cluster,
    namespace,
    namespaceSet,
    resource,
    setResource,
    owner,
    setOwner,
    overview,
    setOverview,
    pods,
    setPods,
    deployments,
    setDeployments,
    resourceRows,
    setResourceRows,
    live,
    watchSnapshot,
    setWatchSnapshot,
    setWorkloadRefresh,
    setChecked,
    setBatch,
    setSelected,
    setRelatedPod,
    setAttentionOnly,
    setMissingContextKey,
    setPending,
    setError,
    layout,
    setSearch,
    clearSelection,
    selectPod,
  } = state;
  const { requestId, bus } = runtime;
  const [usage, setUsage] = useState<{ key: string; items: Map<string, KubePodUsage> }>();
  const usageKey = JSON.stringify([context, profile, scope.connectionId, podNamespace, namespaceSet]);
  const podSamples = usage?.key === usageKey ? usage.items : undefined;

  function freshPodSample(item: KubePod) {
    return freshPodUsage(item, podSamples?.get(`${item.namespace}/${item.name}`));
  }

  useEffect(() => {
    if (props.visible === false || resource !== "pods" || !context || contextPaused) return;
    let active = true;
    let timer: ReturnType<typeof setTimeout>;
    async function readUsage() {
      let stopPolling = false;
      try {
        const namespacesToRead = !owner && namespaceSet.length ? namespaceSet : [podNamespace];
        const settled = await Promise.allSettled(
          namespacesToRead.map((ns) => ipc.kubePodUsage({ ...scope, namespace: ns })),
        );
        const results = settled.flatMap((result) => (result.status === "fulfilled" ? result.value : []));
        const allUnavailable =
          settled.length > 0 &&
          settled.every((result) => result.status === "rejected" && isMetricsUnavailableError(result.reason));
        if (allUnavailable) stopPolling = true;
        if (active)
          setUsage({
            key: usageKey,
            items: new Map(results.map((item) => [`${item.namespace}/${item.name}`, item])),
          });
      } catch (reason) {
        if (isMetricsUnavailableError(reason)) stopPolling = true;
        if (active) setUsage(undefined);
      } finally {
        if (active && !stopPolling) timer = setTimeout(() => void readUsage(), 30_000);
      }
    }
    void readUsage();
    return () => {
      active = false;
      clearTimeout(timer);
    };
  }, [resource, context, podNamespace, profile, usageKey, namespaceSet, owner, contextPaused, watchSnapshot]);

  function loadOverview(target: KubeScope, namespaces: string[] = []) {
    setOverview(undefined);
    void read(
      "读取概览",
      async (active) => {
        const [podData, deploymentData, eventData] = await Promise.allSettled([
          kubeNamespacePages(target, namespaces, ipc.kubePods, undefined, { active }),
          kubeNamespacePages(target, namespaces, ipc.kubeDeployments, undefined, { active }),
          kubeNamespacePages(target, namespaces, (s) => ipc.kubeResources(s, "events"), undefined, {
            active,
          }),
        ]);
        return {
          pods: podData,
          deployments: deploymentData,
          events: eventData,
          time: new Date().toLocaleTimeString(),
        };
      },
      setOverview,
    );
  }

  function loadResource(
    next: Resource,
    target?: ResourceTarget,
    nextScope = scope,
    selection = namespaceSet,
  ) {
    if (!nextScope.context) return;
    if (!contextUnavailable) setMissingContextKey("");
    requestId.current++;
    setPending("");
    setWatchSnapshot((value) => value + 1);
    setChecked([]);
    setBatch(undefined);
    if (next !== resource || target?.uid !== owner?.uid) {
      setSearch("");
      setAttentionOnly(false);
    }
    clearSelection();
    setResource(next);
    setOwner(target);
    if (target?.linked) {
      const exact = { ...nextScope, namespace: target.namespace ?? nextScope.namespace };
      function selectLinked<T extends KubePodRef>(row: T, apply: (page: KubePage<T>) => void) {
        setOwner({ name: row.name, uid: row.uid, namespace: exact.namespace, linked: true });
        apply({ items: [row], limited: false });
        setSelected(row.uid);
      }
      if (next === "pods") {
        setPods(undefined);
        void read(
          "读取关联 Pod",
          () => ipc.kubePodDetail(exact, { name: target.name, uid: target.uid }),
          (row) => selectLinked(row, setPods),
        );
      } else if (next === "deployments") {
        setDeployments(undefined);
        void read(
          "读取关联 Deployment",
          () => ipc.kubeDeploymentDetail(exact, { name: target.name, uid: target.uid }),
          (result) => selectLinked(result.deployment, setDeployments),
        );
      } else if (isKubeResource(next)) {
        setResourceRows(undefined);
        void read(
          "读取关联资源",
          () => ipc.kubeFindResource(exact, next, target.name, target.uid || undefined),
          (row) => selectLinked(row, setResourceRows),
        );
      }
      return;
    }
    if (next === "overview") {
      loadOverview(nextScope, selection);
    } else if (next === "cost" || next === "forwards") {
      return;
    } else if (
      next === "workloads" ||
      next === "argoOverview" ||
      next === "fluxOverview" ||
      next === "devicesOverview" ||
      next === "autoscalingOverview"
    ) {
      setWorkloadRefresh((value) => value + 1);
    } else if (isKubeResource(next)) {
      const cacheKey = swrPageKey(
        kubeResourceViews[next].clusterWide ? { ...nextScope, namespace: "" } : nextScope,
        kubeResourceViews[next].clusterWide ? [] : selection,
        next,
        target,
      );
      const cached = swrGet<KubeResourceRow>(cacheKey);
      setResourceRows(cached);
      void read(
        `读取 ${kubeResourceViews[next].label}`,
        (active) => {
          if (next === "customInstances" && target) {
            const customCols = getCrdCustomColumns(target.name);
            return customCols.length
              ? ipc.kubeCustomInstances(nextScope, { name: target.name, uid: target.uid }, customCols)
              : ipc.kubeCustomInstances(nextScope, { name: target.name, uid: target.uid });
          }
          if (next === "events" && target) return ipc.kubeResources(nextScope, next, undefined, target.uid);
          return kubeNamespacePages(
            nextScope,
            kubeResourceViews[next].clusterWide ? [] : selection,
            (s, cursor) => ipc.kubeResources(s, next, cursor),
            undefined,
            { active },
          );
        },
        (value) => {
          swrSet(cacheKey, value);
          if (next === "customDefinitions") {
            kubeCrdCountCache.set(swrClusterKey(nextScope), summarizeCrdEcosystems(value.items).counts);
          }
          setResourceRows(value);
        },
      );
    } else if (next === "pods") {
      const cacheKey = swrPageKey(nextScope, selection, next, target);
      const cached = swrGet<KubePod>(cacheKey);
      setPods(cached);
      void read(
        "读取 Pod",
        (active) =>
          target
            ? ipc.kubeDeploymentPods(
                { ...nextScope, namespace: target.namespace || nextScope.namespace },
                { name: target.name, uid: target.uid },
              )
            : kubeNamespacePages(nextScope, selection, ipc.kubePods, undefined, { active }),
        (value) => {
          swrSet(cacheKey, value);
          setPods(value);
        },
      );
    } else {
      const cacheKey = swrPageKey(nextScope, selection, next, target);
      const cached = swrGet<KubeDeployment>(cacheKey);
      setDeployments(cached);
      void read(
        "读取 Deployment",
        (active) => kubeNamespacePages(nextScope, selection, ipc.kubeDeployments, undefined, { active }),
        (value) => {
          swrSet(cacheKey, value);
          setDeployments(value);
          if (owner && value.items.some((item) => item.uid === owner.uid)) setSelected(owner.uid);
        },
      );
    }
  }

  function refreshObject(targetKind: KubeResourceKind) {
    if (owner?.linked) loadResource(targetKind, owner);
    else {
      void read(
        "刷新资源",
        (active) =>
          kubeNamespacePages(
            scope,
            clusterWide ? [] : namespaceSet,
            (s, cursor) => ipc.kubeResources(s, targetKind, cursor),
            undefined,
            { active },
          ),
        setResourceRows,
      );
    }
  }

  const page = resource === "pods" ? pods : resource === "deployments" ? deployments : undefined;
  const activePage = kind ? resourceRows : page;
  const hasMore = activePage && (activePage.cursor || Object.keys(activePage.cursors ?? {}).length > 0);
  const eventWatch = useMemo(
    () =>
      resource === "events" && owner ? { objectEvents: { name: owner.name, uid: owner.uid } } : undefined,
    [resource, owner?.name, owner?.uid],
  );
  const watchable =
    !!eventWatch ||
    (!owner &&
      (resource === "pods" ||
        resource === "deployments" ||
        (kind && !["helmCharts", "helmReleases", "customInstances"].includes(kind) ? kind : undefined)));
  const watchNamespace = clusterWide ? "" : namespace;
  const versions = watchVersions(activePage, watchNamespace);
  const watchKey = JSON.stringify([
    context,
    profile,
    watchNamespace,
    resource,
    namespaceSet,
    owner?.uid,
    watchSnapshot,
  ]);
  const isPanelVisible = props.visible !== false;
  const claimUsage = useKubernetesClaimUsage(
    scope,
    namespaceSet,
    isPanelVisible && kind === "persistentVolumeClaims" && !owner && !contextPaused && !!scope.context,
    live && isPanelVisible,
    JSON.stringify([watchKey, scope.connectionId]),
  );
  const nodeUsage = useKubernetesNodeUsage(
    scope,
    isPanelVisible && kind === "nodes" && !contextPaused && !!scope.context,
    live && isPanelVisible,
  );
  const currentWatch = useRef(watchKey);
  currentWatch.current = watchKey;
  const watchChanges = useRef(new Map<string, { namespace: string; change: KubeWatchChange }>());
  const watchOverflow = useRef(false);
  const listRevision = useRef(0);
  useLayoutEffect(() => {
    watchChanges.current.clear();
    watchOverflow.current = false;
  }, [watchKey, activePage?.resourceVersion, activePage?.versions]);

  function loadMore<T extends KubeWatchRow>(
    currentPage: KubePage<T>,
    request: (s: KubeScope, cursor?: string) => Promise<KubePage<T>>,
    apply: (value: KubePage<T>) => void,
    selection: string[],
  ) {
    if (busy) return;
    const revision = listRevision.current;
    void read(
      "加载后续资源",
      (active) =>
        selection.length
          ? kubeNamespacePages(scope, selection, request, currentPage.cursors, { active })
          : request(scope, currentPage.cursor),
      (next) => {
        if (revision !== listRevision.current) return;
        if (watchOverflow.current) {
          setError("等待期间资源变化较多，请刷新列表后再分页。");
          return;
        }
        const items = new Map([...currentPage.items, ...next.items].map((item) => [item.uid, item]));
        const requested = Object.keys(currentPage.cursors ?? {}).filter((ns) => currentPage.cursors?.[ns]);
        const previousErrors = (currentPage.partial ?? []).filter(
          (err) => !requested.some((ns) => err.startsWith(`${ns} · `)),
        );
        const merged = {
          ...next,
          resourceVersion: currentPage.resourceVersion,
          versions: currentPage.versions,
          partial: [...previousErrors, ...(next.partial ?? [])],
          items: [...items.values()],
        };
        apply(
          mergeKubeChanges(
            merged,
            [...watchChanges.current.values()].map((entry) => entry.change),
          ) ?? merged,
        );
      },
    );
  }

  const watch = useKubernetesWatch(
    scope,
    eventWatch ?? (watchable ? (resource as "pods" | "deployments" | KubeResourceKind) : undefined),
    versions,
    live && isPanelVisible && !contextPaused,
    watchKey,
    (ns, changes) => {
      if (hasMore && !watchOverflow.current) {
        for (const change of changes) {
          if (watchChanges.current.size >= 4000 && !watchChanges.current.has(change.uid)) {
            watchOverflow.current = true;
            break;
          }
          const added = change.added || (!!change.item && watchChanges.current.get(change.uid)?.change.added);
          watchChanges.current.set(change.uid, { namespace: ns, change: { ...change, added } });
        }
      }
      const updates = watchOverflow.current
        ? changes.map((change) => ({ ...change, added: false }))
        : changes;
      if (resource === "pods") setPods((previous) => mergeKubeChanges(previous, updates));
      else if (resource === "deployments") setDeployments((previous) => mergeKubeChanges(previous, updates));
      else setResourceRows((previous) => mergeKubeChanges(previous, updates));
    },
    async (ns, isCurrent) => {
      const target = { ...scope, namespace: ns };
      async function reload<T extends KubeWatchRow>(
        load: () => Promise<KubePage<T>>,
        apply: (update: (p: KubePage<T> | undefined) => KubePage<T> | undefined) => void,
      ) {
        const next = await load();
        if (!next.resourceVersion) throw Error("重新读取后缺少此范围的资源版本。");
        if (isCurrent() && currentWatch.current === watchKey) {
          listRevision.current++;
          if (namespaceSet.length && !clusterWide) {
            for (const [uid, entry] of watchChanges.current) {
              if (entry.namespace === ns) watchChanges.current.delete(uid);
            }
            apply((previous) => replaceWatchNamespace(previous, next, ns));
          } else {
            watchChanges.current.clear();
            watchOverflow.current = false;
            apply((previous) => ({ ...next, resourceVersion: previous?.resourceVersion }));
          }
        }
        return next.resourceVersion;
      }
      if (resource === "pods") return reload(() => ipc.kubePods(target), setPods);
      if (resource === "deployments") return reload(() => ipc.kubeDeployments(target), setDeployments);
      if (kind)
        return reload(
          () => ipc.kubeResources(target, kind, undefined, kind === "events" ? owner?.uid : undefined),
          setResourceRows,
        );
      throw Error("当前资源不支持重新监听。");
    },
  );

  function openOverviewResult(view: WorkloadView, uid?: string) {
    const data = overview;
    if (!data || data[view].status !== "fulfilled") return;
    const applySnapshot = () => {
      requestId.current++;
      setPending("");
      clearSelection();
      setWatchSnapshot((value) => value + 1);
      setChecked([]);
      setSearch("");
      setAttentionOnly(false);
      setOwner(undefined);
      setResource(view);
      if (view === "pods" && data.pods.status === "fulfilled") {
        setPods(data.pods.value);
        const item = data.pods.value.items.find((p) => p.uid === uid);
        if (item) selectPod(item);
      } else if (view === "deployments" && data.deployments.status === "fulfilled") {
        setDeployments(data.deployments.value);
        setSelected(uid ?? "");
      }
    };
    bus.openResourceTab(view, { applySnapshot, keepScope: true });
  }

  function openRelatedPod(item: KubePodLink) {
    if (busy) return;
    void read(
      "读取关联 Pod",
      () => ipc.kubePodDetail({ ...scope, namespace: item.namespace }, { name: item.name, uid: item.uid }),
      setRelatedPod,
    );
  }

  function resourceLogAction(target: KubeResourceLink, around?: string, connection = scope, compact = false) {
    const controller = logControllerKinds.find((value) => value.toLowerCase() === target.kind.toLowerCase());
    if (
      !target.uid ||
      !target.namespace ||
      (target.kind !== "Pod" && target.kind !== "Deployment" && !controller)
    )
      return null;
    const exact = { ...connection, namespace: target.namespace };
    return (
      <button
        type="button"
        className="toolbar-button"
        title={compact ? `${target.name} 的日志` : undefined}
        disabled={busy || contextPaused || editing}
        onClick={() => {
          if (target.kind === "Pod") {
            void read(
              "读取关联 Pod",
              () => ipc.kubePodDetail(exact, { name: target.name, uid: target.uid }),
              (p) => bus.openDock({ scope: exact, pod: p, tool: "aggregate", around }),
            );
          } else {
            bus.openDock({ scope: exact, workload: target, controller, tool: "workloadLogs", around });
          }
        }}
      >
        <ScrollText size={14} aria-hidden="true" />
        <span className={compact ? "sr-only" : undefined}>{around ? "查看时段日志" : "Pod 日志"}</span>
      </button>
    );
  }

  function eventLogAction(row: KubeResourceRow) {
    const target = row.related;
    const around = row.columns[2];
    return target && Number.isFinite(Date.parse(around))
      ? resourceLogAction({ ...target, namespace: target.namespace || row.namespace }, around)
      : null;
  }

  function openResourceLink(link: KubeResourceLink, connection = scope) {
    if (busy || (!cluster && !connection.context)) return;
    const localTarget = !!cluster && sameConnection(connection, scope);
    if (link.kind === "Pod" && localTarget) {
      openRelatedPod(link);
      return;
    }
    const mappedKind = resourceKindByApiKind[link.kind];
    const target = {
      name: link.name,
      uid: link.uid,
      namespace: mappedKind && kubeResourceViews[mappedKind].clusterWide ? "" : link.namespace,
      linked: true,
    } as const;
    if (!localTarget) {
      const destination = allClusters.find((item) => sameConnection(clusterScope(item, ""), connection));
      const view = link.kind === "Deployment" ? "deployments" : link.kind === "Pod" ? "pods" : mappedKind;
      if (!destination?.connectionId || !view || !target.uid) {
        setError("目标集群或资源连接已变化，请重新核对。");
        return;
      }
      const tab: ViewTab = {
        id: crypto.randomUUID(),
        resource: view,
        namespace: target.namespace,
        namespaceSet: [],
        query: "",
        selected: "",
        owner: target,
        attentionOnly: false,
      };
      if (!pane && layout.groups.length < kubeGroupLimit - 1 && window.innerWidth >= 1024)
        bus.openGroup(destination, tab);
      else void bus.openNativeWindow(undefined, undefined, { cluster: destination, tab });
      return;
    }
    if (link.kind === "Deployment" && link.uid) {
      bus.openResourceTab("deployments", { target });
    } else if (mappedKind) {
      bus.openResourceTab(mappedKind, { target });
    } else {
      setError(`暂不支持打开 ${link.kind}/${link.name}。`);
    }
  }

  function openPodOwner(p: KubePod) {
    const [ownerKind, name] = p.owner.split("/", 2);
    if (ownerKind && name && p.ownerUid)
      openResourceLink({ kind: ownerKind, name, uid: p.ownerUid, namespace: p.namespace });
  }

  return {
    freshPodSample,
    loadOverview,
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
    openOverviewResult,
    openRelatedPod,
    resourceLogAction,
    eventLogAction,
    openResourceLink,
    openPodOwner,
  };
}
