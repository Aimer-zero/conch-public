import { useEffect, useLayoutEffect, useRef } from "react";
import { listen } from "@tauri-apps/api/event";
import { ipc } from "../../lib/ipc";
import type { KubeCatalogUpdatedEvent } from "../../lib/kube";
import { savedClusterLimit, type ClusterTabs, type KubeWindowReturn } from "../../lib/kubeWorkspace";
import { isEditableTarget } from "../../lib/kubeKeyboard";
import { useToastStore } from "../../stores/toast";
import { workloadKinds } from "./KubernetesWorkloads";
import type { KubePanelHookContext } from "./kubePanelStore";
import {
  clusterKey,
  clusterLabel,
  clusterScope,
  readSources,
  resourceGroups,
  type Cluster,
  type Resource,
  type ViewTab,
} from "./kubePanelTypes";

export interface UseKubeEffectsDeps {
  applySources: (sources: Awaited<ReturnType<typeof readSources>>) => void;
  chooseContext: (
    item: Cluster,
    reconnect?: boolean,
    incomingTabs?: ClusterTabs<Resource>,
    restoring?: boolean,
  ) => void;
  acceptReturn: (request: KubeWindowReturn) => Promise<void>;
  startWindowLog: (snapshot: string) => Promise<void>;
  currentTab: () => ViewTab;
  writeWorkspace: (activeKey: string) => void;
}

export function useKubeEffects(
  ctx: KubePanelHookContext,
  {
    applySources,
    chooseContext,
    acceptReturn,
    startWindowLog,
    currentTab,
    writeWorkspace,
  }: UseKubeEffectsDeps,
) {
  const { state, runtime, props, derived } = ctx;
  const {
    visible,
    pane,
    windowSnapshot,
    incoming,
    workspaceLink,
    onWorkspaceLinkReceived,
    onPaneState,
    onClosePane,
  } = props;
  const {
    detached,
    allClusters,
    activeContextKey,
    contextUnavailable,
    contextPaused,
    context,
    profile,
    scope,
    toolStateDeps,
    navigationGroupId,
    navigationKey,
    navigationResource,
    canOpenPalette,
    isSplitPane,
    removeDocks,
  } = derived;
  const {
    cluster,
    namespace,
    namespaceSet,
    namespaceRevision,
    resource,
    owner,
    query,
    searchMode,
    selected,
    relatedPod,
    attentionOnly,
    tabs,
    tabId,
    tabRevision,
    pending,
    restorePending,
    setRestorePending,
    inventoryReady,
    setInventoryReady,
    layout,
    rolloutTracking,
    overview,
    setIncidentInbox,
    setRolloutReview,
    setLogComparison,
    setClusterExpanded,
    setWorkloadsOpen,
    setResourceOpen,
    setPending,
    setMissingContextKey,
    setRestoreProblem,
    setLocal,
    setProfiles,
    setClouds,
    setNamespaces,
    setNamespaceError,
    setKeyboardBar,
    setPaletteOpen,
    setCompactNavigationOpen,
    setOfflineFavorites,
  } = state;
  const {
    clusterRef,
    savedTracking,
    savedClusters,
    importingLink,
    acceptedReturn,
    initialLogStarted,
    focusGroup,
    panelRoot,
    workspace,
    requestId,
    inventoryRevision,
  } = runtime;
  const savedWorkspaceActiveKey = runtime.savedWorkspace.activeKey;
  useLayoutEffect(() => {
    if (!visible || !workspaceLink) return;
    if (workspaceLink.kind === "incident") {
      setIncidentInbox({ id: workspaceLink.id });
      onWorkspaceLinkReceived?.();
      return;
    }
    if (workspaceLink.kind === "rolloutReview") {
      setRolloutReview(workspaceLink.reference);
      onWorkspaceLinkReceived?.();
      return;
    }
    if (workspaceLink.kind === "logComparison") {
      setLogComparison(workspaceLink.reference);
      onWorkspaceLinkReceived?.();
      return;
    }
    if (importingLink.current?.link !== workspaceLink) {
      importingLink.current = { link: workspaceLink, request: ipc.kubeImportLogQuery(workspaceLink.text) };
    }
    let current = true;
    void importingLink.current.request
      .catch((reason) => {
        if (current) useToastStore.getState().push("error", String(reason));
      })
      .finally(() => {
        if (!current) return;
        importingLink.current = undefined;
        onWorkspaceLinkReceived?.();
      });
    return () => {
      current = false;
    };
  }, [visible, workspaceLink, onWorkspaceLinkReceived]);

  useEffect(() => {
    setClusterExpanded(true);
    if (["workloads", "pods", "deployments", ...workloadKinds].includes(navigationResource))
      setWorkloadsOpen(true);
    const parent = resourceGroups.find(
      (group) =>
        group.children.some((resKind) => resKind === navigationResource) ||
        (group.id === "network" && navigationResource === "forwards") ||
        (group.id === "autoscaling" && navigationResource === "autoscalingOverview") ||
        (group.id === "devices" && navigationResource === "devicesOverview") ||
        (group.id === "gitops" && ["argoOverview", "fluxOverview"].includes(navigationResource)),
    );
    if (parent) setResourceOpen((previous) => ({ ...previous, [parent.id]: true }));
  }, [navigationGroupId, navigationKey, navigationResource]);

  useLayoutEffect(() => {
    if (contextUnavailable) {
      requestId.current++;
      setPending("");
      setMissingContextKey(activeContextKey);
    }
  }, [contextUnavailable, activeContextKey]);

  useLayoutEffect(() => {
    removeDocks(
      (dock) =>
        dock.tool !== "restore" &&
        !!dock.connectionId &&
        !allClusters.some((item) => {
          const candidate = clusterScope(item, dock.scope.namespace);
          return (
            candidate.context === dock.scope.context &&
            candidate.profile === dock.scope.profile &&
            candidate.connectionId === dock.connectionId
          );
        }),
    );
  }, [allClusters]);

  const configStampRef = useRef<string | undefined>(undefined);

  useEffect(() => {
    if (pane) return;
    let active = true;
    void readSources()
      .then((result) => {
        if (!active) return;
        applySources(result);
      })
      .finally(() => {
        if (active) {
          setPending("");
          setInventoryReady(true);
        }
      });
    return () => {
      active = false;
    };
  }, []);

  useEffect(() => {
    if (pane?.cluster && !clusterRef.current) {
      chooseContext(
        pane.cluster,
        false,
        { tabs: pane.tabs ?? [pane.tab], active: pane.tab, connectionId: pane.cluster.connectionId },
        true,
      );
    }
  }, [pane?.cluster]);

  useEffect(() => {
    if (!restorePending || pending) return;
    const saved = savedClusters.current.get(savedWorkspaceActiveKey);
    setRestorePending(false);
    if (!saved) return;
    const item = allClusters.find((candidate) => clusterKey(candidate) === saved.key);
    if (item && item.connectionId === saved.connectionId) chooseContext(item, false, undefined, true);
    else setRestoreProblem({ key: saved.key, label: saved.label });
  }, [restorePending, pending]);

  useEffect(() => {
    if (!visible || !incoming || !inventoryReady || restorePending || acceptedReturn.current === incoming.id)
      return;
    acceptedReturn.current = incoming.id;
    void acceptReturn(incoming);
  }, [visible, incoming, inventoryReady, restorePending]);

  useEffect(() => {
    if (!windowSnapshot || !inventoryReady || restorePending || initialLogStarted.current) return;
    initialLogStarted.current = true;
    void startWindowLog(windowSnapshot);
  }, [windowSnapshot, inventoryReady, restorePending]);

  useLayoutEffect(() => {
    if (!cluster && pane?.saved) {
      const retained = [...savedClusters.current.values()];
      const sel = retained.find((row) => row.key === pane.saved!.key) ?? retained[0];
      if (sel) onPaneState?.(sel, retained.length > 1 ? retained : []);
      else onClosePane?.();
      return;
    }
    if (!cluster?.connectionId || !tabId) return;
    const active = currentTab();
    const fixed = tabs
      .map((tab) => (tab.id === active.id ? active : tab))
      .filter((tab) => pane || detached || !tab.preview);
    const key = clusterKey(cluster);
    const lastFixed = fixed.find((tab) => tab.id === active.id) ?? fixed[fixed.length - 1];
    if (lastFixed)
      savedClusters.current.set(key, {
        key,
        label: clusterLabel(cluster),
        connectionId: cluster.connectionId,
        tabs: fixed,
        active: lastFixed,
      });
    else savedClusters.current.delete(key);
    const oldest = savedClusters.current.keys().next().value;
    if (savedClusters.current.size > savedClusterLimit && oldest !== undefined)
      savedClusters.current.delete(oldest);
    if (pane) {
      onPaneState?.(
        { key, label: clusterLabel(cluster), connectionId: cluster.connectionId, tabs: fixed, active },
        savedClusters.current.size > 1 ? [...savedClusters.current.values()] : [],
      );
      return;
    }
    writeWorkspace(lastFixed ? key : "");
  }, [
    pane,
    cluster,
    contextUnavailable,
    tabs,
    tabId,
    tabRevision,
    resource,
    namespace,
    namespaceSet,
    owner,
    query,
    searchMode,
    selected,
    attentionOnly,
  ]);

  useLayoutEffect(() => {
    if (pane) return;
    const key = cluster ? clusterKey(cluster) : "";
    writeWorkspace(restorePending ? savedWorkspaceActiveKey : savedClusters.current.has(key) ? key : "");
    if (focusGroup.current) {
      const group = panelRoot.current?.querySelector<HTMLElement>(`[data-group-id="${focusGroup.current}"]`);
      group?.scrollIntoView?.({ block: "nearest", inline: "nearest" });
      const tab = group?.querySelector<HTMLButtonElement>(
        '[data-resource-tab] button[aria-pressed="true"], [data-workspace-tool] button[aria-pressed="true"]',
      );
      if (tab) {
        tab.focus({ preventScroll: true });
        focusGroup.current = undefined;
      }
    }
  }, [layout, ...toolStateDeps]);

  useLayoutEffect(() => {
    if (pane || savedTracking.current === rolloutTracking) return;
    savedTracking.current = rolloutTracking;
    const key = cluster ? clusterKey(cluster) : "";
    writeWorkspace(restorePending ? savedWorkspaceActiveKey : savedClusters.current.has(key) ? key : "");
  }, [rolloutTracking]);

  useEffect(() => {
    if (pane || !visible) return;
    let active = true;
    let timer: ReturnType<typeof setTimeout>;
    async function refreshContexts() {
      try {
        const next = await ipc.kubeConfigStamp();
        if (!active) return;
        if (configStampRef.current === undefined) {
          // Initialize baseline stamp without triggering a redundant mount double-load
          configStampRef.current = next;
        } else if (configStampRef.current !== next) {
          const inventoryAtStart = inventoryRevision.current;
          const sources = await readSources();
          if (active && inventoryAtStart === inventoryRevision.current) {
            const [inventory, aks, cloud] = sources;
            if (inventory.status === "fulfilled") setLocal(inventory.value);
            if (aks.status === "fulfilled") setProfiles(aks.value);
            if (cloud.status === "fulfilled") setClouds(cloud.value ?? []);
            // Always advance stamp once local inventory settles so rejecting optional cloud CLIs never infinite-loop
            configStampRef.current = next;
          }
        }
      } catch {
        /* Keep the last successful inventory until the file is readable again. */
      } finally {
        if (active) timer = setTimeout(() => void refreshContexts(), 6000);
      }
    }
    timer = setTimeout(() => void refreshContexts(), 6000);
    return () => {
      active = false;
      clearTimeout(timer);
    };
  }, [pane, visible]);

  useEffect(() => {
    if (!context || contextPaused) return;
    let active = true;
    setNamespaceError("");
    void ipc.kubeNamespaces({ ...scope, namespace: "" }).then(
      (names) => {
        if (active) setNamespaces(names);
      },
      (reason) => {
        if (active) setNamespaceError(String(reason));
      },
    );
    return () => {
      active = false;
    };
  }, [context, profile, cluster?.connectionId, contextPaused, namespaceRevision]);

  const scrollPositionsRef = useRef<Map<string, number>>(new Map());
  useEffect(() => {
    const el = workspace.current;
    if (!el) return;
    const key = `${context}::${resource}::${namespace}`;
    const saved = scrollPositionsRef.current.get(key) ?? 0;
    el.scrollTo?.(0, saved);
    const onScroll = () => {
      scrollPositionsRef.current.set(key, el.scrollTop);
    };
    el.addEventListener?.("scroll", onScroll, { passive: true });
    return () => {
      scrollPositionsRef.current.set(key, el.scrollTop);
      el.removeEventListener?.("scroll", onScroll);
    };
  }, [context, resource, namespace]);

  useEffect(() => {
    if (!visible || !context) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.metaKey || e.ctrlKey || e.altKey || isEditableTarget(e.target)) return;
      if (e.key === ":") {
        e.preventDefault();
        setKeyboardBar("command");
      } else if (e.key === "/") {
        e.preventDefault();
        setKeyboardBar("filter");
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [visible, context]);

  useEffect(() => {
    if (!canOpenPalette) {
      setPaletteOpen(false);
      return;
    }
    function onKey(event: KeyboardEvent) {
      if (
        event.defaultPrevented ||
        event.isComposing ||
        event.keyCode === 229 ||
        event.altKey ||
        event.shiftKey ||
        !(event.metaKey || event.ctrlKey) ||
        event.key.toLowerCase() !== "k" ||
        document.querySelector('[role="dialog"]')
      )
        return;
      const focused = (event.target instanceof Element ? event.target : document.activeElement)?.closest(
        ".kube-workspace",
      );
      if (focused ? focused !== panelRoot.current : isSplitPane) return;
      event.preventDefault();
      setPaletteOpen(true);
    }
    document.addEventListener("keydown", onKey);
    return () => document.removeEventListener("keydown", onKey);
  }, [canOpenPalette, isSplitPane]);

  useLayoutEffect(() => {
    if ((selected || relatedPod) && window.matchMedia?.("(max-width: 767px)").matches)
      setCompactNavigationOpen(false);
  }, [selected, relatedPod]);

  useEffect(() => {
    if (pane) return;
    let active = true;
    const unlistenPromise = listen<KubeCatalogUpdatedEvent>("kube-catalog-updated", () => {
      if (!active) return;
      void readSources().then((sources) => {
        if (active) applySources(sources);
      });
    }).catch(() => () => {});
    return () => {
      active = false;
      void unlistenPromise.then((fn) => fn()).catch(() => {});
    };
  }, [pane, applySources]);

  useEffect(() => {
    if (!activeContextKey || !overview) return;
    const refused = (result: PromiseSettledResult<unknown>) =>
      result.status === "rejected" &&
      /connection refused|was refused|no route to host|i\/o timeout|context deadline exceeded|unable to connect|无法连接|kubectl 超时/i.test(
        String(result.reason),
      );
    const offline = refused(overview.pods) && refused(overview.deployments);
    setOfflineFavorites((previous) =>
      previous.includes(activeContextKey) === offline
        ? previous
        : offline
          ? [...previous, activeContextKey]
          : previous.filter((key) => key !== activeContextKey),
    );
  }, [activeContextKey, overview]);
}
