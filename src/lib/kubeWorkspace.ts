import {
  kubeFluxViews,
  type KubeResourceKind,
  type KubeLogController,
  type KubeLogPod,
  type KubePodRef,
  type KubeRolloutExpectation,
  type KubeScope,
} from "./kube";
import type { KubeSearchMode } from "./kubeResourceSearch";

const eventKinds = [
  "nodes",
  "services",
  "endpoints",
  "ingresses",
  "ingressClasses",
  "volumeAttachments",
  "csiDrivers",
  "csiNodes",
  "configMaps",
  "podTemplates",
  "leases",
  "controllerRevisions",
  "verticalPodAutoscalers",
  "mutatingWebhookConfigurations",
  "validatingWebhookConfigurations",
  "validatingAdmissionPolicies",
  "validatingAdmissionPolicyBindings",
  "statefulSets",
  "daemonSets",
  "replicaSets",
  "replicationControllers",
  "jobs",
  "cronJobs",
  "horizontalPodAutoscalers",
  "externalSecrets",
  "podDisruptionBudgets",
  "persistentVolumeClaims",
  "persistentVolumes",
  "storageClasses",
  "networkPolicies",
  "gateways",
  "httpRoutes",
  "grpcRoutes",
  ...Object.values(kubeFluxViews),
] as const satisfies readonly KubeResourceKind[];
export type EventSourceKind = (typeof eventKinds)[number];
const eventSources = new Set<EventSourceKind>(eventKinds);
export function isEventSource(value: unknown): value is EventSourceKind {
  return typeof value === "string" && eventSources.has(value as EventSourceKind);
}
export type ResourceTarget = KubePodRef & {
  namespace?: string;
  clusterWide?: boolean;
  linked?: true;
  eventSource?: EventSourceKind;
};
export type ViewTab<Resource extends string> = {
  id: string;
  resource: Resource;
  namespace: string;
  owner?: ResourceTarget;
  namespaceSet: string[];
  query: string;
  searchMode?: KubeSearchMode;
  selected: string;
  attentionOnly: boolean;
  preview?: boolean;
  returnTo?: string;
};

export type ClusterTabs<Resource extends string> = {
  tabs: ViewTab<Resource>[];
  active: ViewTab<Resource>;
  connectionId?: string;
};
export type KubeWindowReturn = { id: string; content: string };
export type KubeNodeShellTransfer = { node: KubePodRef; job: KubePodRef; image: string };
export type KubeTerminalMove = {
  sid: string;
  terminal: { scope: KubeScope; pod: KubePodRef; container: string } & (
    | { tool: "shell" | "attach" }
    | { tool: "nodeShell"; nodeShell: KubeNodeShellTransfer }
  );
};
export type KubeTerminalHandoff = { id: string; sid: string; container: string };
export type KubeTerminalPacket = { data: string; epoch: number; end: number };
export function readKubeTerminalMove(content: string): KubeTerminalMove | undefined {
  const value = JSON.parse(content);
  if (!value || typeof value !== "object" || !("terminal" in value)) return;
  const { terminal, sid } = value;
  if (
    !["shell", "attach", "nodeShell"].includes(terminal?.tool) ||
    typeof sid !== "string" ||
    !sid.startsWith("kube-shell-") ||
    ![
      terminal.scope?.context,
      terminal.scope?.connectionId,
      terminal.scope?.namespace,
      terminal.container,
      terminal.pod?.name,
      terminal.pod?.uid,
    ].every((field) => typeof field === "string" && field.length) ||
    (terminal.scope.profile != null && typeof terminal.scope.profile !== "string")
  )
    throw new Error("终端标签数据无效。");
  if (
    terminal.tool === "nodeShell" &&
    (terminal.container !== "shell" ||
      ![
        terminal.nodeShell?.node?.name,
        terminal.nodeShell?.node?.uid,
        terminal.nodeShell?.job?.name,
        terminal.nodeShell?.job?.uid,
        terminal.nodeShell?.image,
      ].every((field) => typeof field === "string" && field.length))
  ) {
    throw new Error("节点终端标签数据无效。");
  }
  return { terminal, sid };
}
export type SharedLogMode = "retained" | "loki";
export type SharedLogTarget = { name: string; namespace: string } & (
  | { kind: "pod" | "deployment" }
  | { kind: "controller"; controller: KubeLogController }
);
export type RolloutReviewReference = KubePodRef & {
  version: 1;
  clusterUid: string;
  namespace: string;
  generation: number;
  revision: string;
};
export type LogComparisonTarget = KubeLogPod & { clusterUid: string; context: string; containers: string[] };
export type LogComparisonReference = {
  version: 1;
  since: string;
  before: string;
  mode: SharedLogMode;
  keyword?: string | null;
  previous: boolean;
  targets: [LogComparisonTarget, LogComparisonTarget];
};
export type KubeWorkspaceLink =
  | { kind: "incident"; id: string }
  | { kind: "logQuery"; text: string }
  | { kind: "rolloutReview"; reference: RolloutReviewReference }
  | { kind: "logComparison"; reference: LogComparisonReference };

export function kubeWorkspaceLinkKey(link: KubeWorkspaceLink) {
  return link.kind === "incident"
    ? link.id
    : link.kind === "logQuery"
      ? link.text
      : JSON.stringify(link.reference);
}

export type SharedLogTime = {
  id: number;
  since: string;
  before: string;
  keyword?: string | null;
  mode?: SharedLogMode | null;
  target?: SharedLogTarget | null;
  filters?: { container: string; previous: boolean };
  archive?: { clusterUid: string; uid: string };
};

export type KubeLogArchive = { clusterUid: string; pod: boolean };

export type KubeLogPreferences = {
  mode: string;
  pod: string;
  container: string;
  query: string;
  connected: boolean;
  follow: boolean;
  previous: boolean;
  from: string;
  to: string;
  exactWindow?: Pick<SharedLogTime, "since" | "before">;
  source: string;
  cluster: string;
  prefixedLabels: boolean;
  searched?: boolean;
};
export type KubeLiveLogPreferences = {
  container: string;
  query: string;
  connected: boolean;
  follow: boolean;
  history: boolean;
};
export type KubeLogTransfer = {
  key: string;
  connectionId: string;
  namespace: string;
  target: KubePodRef;
  tool: "logs" | "aggregate" | "workloadLogs";
  controller?: KubeLogController;
  archive?: KubeLogArchive;
  expectedClusterUid?: string;
  selection?: KubeLogPod[];
  around?: string;
  view?: KubeLogPreferences | KubeLiveLogPreferences;
};
type LogMove = { log: KubeLogTransfer };
export function readKubeLogMove(content: string): LogMove | undefined {
  const parsed = JSON.parse(content);
  if (!parsed || typeof parsed !== "object" || !("log" in parsed)) return;
  const log = parsed.log;
  const controllers = ["statefulSet", "daemonSet", "replicaSet", "replicationController", "job", "cronJob"];
  const selection = log?.selection;
  if (
    !log ||
    !["logs", "aggregate", "workloadLogs"].includes(log.tool) ||
    ![log.key, log.connectionId, log.target?.name, log.target?.uid].every(
      (value) => typeof value === "string" && value.length,
    ) ||
    typeof log.namespace !== "string" ||
    (!log.namespace && selection === undefined) ||
    (selection !== undefined &&
      (log.tool !== "workloadLogs" ||
        log.controller !== undefined ||
        !Array.isArray(selection) ||
        selection.length < 1 ||
        selection.length > 20 ||
        selection.some(
          (item) =>
            !item ||
            ![item.namespace, item.name, item.uid].every(
              (value) => typeof value === "string" && value.length,
            ) ||
            (log.namespace && item.namespace !== log.namespace) ||
            (item.containers !== undefined &&
              (!Array.isArray(item.containers) ||
                !item.containers.length ||
                item.containers.length > 8 ||
                item.containers.some(
                  (name: unknown) =>
                    typeof name !== "string" || !/^[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?$/.test(name),
                ) ||
                new Set(item.containers).size !== item.containers.length)),
        ) ||
        selection.reduce((count, item) => count + (item.containers?.length ?? 0), 0) > 8 ||
        new Set(selection.map((item) => `${item.namespace}/${item.name}`)).size !== selection.length ||
        !selection.some((item) => item.name === log.target.name && item.uid === log.target.uid) ||
        (log.archive !== undefined &&
          (!log.archive?.pod || !log.namespace || selection.length !== 1 || !selection[0].containers)))) ||
    (log.expectedClusterUid !== undefined &&
      (log.tool !== "workloadLogs" ||
        log.archive !== undefined ||
        !log.namespace ||
        typeof log.expectedClusterUid !== "string" ||
        !/^[A-Za-z0-9-]{1,128}$/.test(log.expectedClusterUid) ||
        selection?.length !== 1 ||
        !selection[0].containers)) ||
    (log.controller !== undefined &&
      (log.tool !== "workloadLogs" || !controllers.includes(log.controller))) ||
    (log.archive !== undefined &&
      (log.tool !== "workloadLogs" ||
        !log.archive ||
        typeof log.archive.clusterUid !== "string" ||
        !/^[A-Za-z0-9-]{1,128}$/.test(log.archive.clusterUid) ||
        typeof log.archive.pod !== "boolean" ||
        (log.archive.pod && log.controller !== undefined))) ||
    (log.around !== undefined && (typeof log.around !== "string" || !Number.isFinite(Date.parse(log.around))))
  ) {
    throw new Error("日志标签数据无效。");
  }
  const view = log.view;
  if (
    view !== undefined &&
    (!view ||
      ![view.container, view.query].every((value) => typeof value === "string") ||
      ![view.connected, view.follow].every((value) => typeof value === "boolean") ||
      (log.tool === "logs"
        ? typeof view.history !== "boolean"
        : !["live", "retained", "loki"].includes(view.mode) ||
          ![view.pod, view.from, view.to, view.source, view.cluster].every(
            (value) => typeof value === "string",
          ) ||
          (view.exactWindow !== undefined &&
            (!view.exactWindow ||
              typeof view.exactWindow.since !== "string" ||
              typeof view.exactWindow.before !== "string" ||
              !(Date.parse(view.exactWindow.before) > Date.parse(view.exactWindow.since)))) ||
          ![view.previous, view.prefixedLabels].every((value) => typeof value === "boolean")))
  ) {
    throw new Error("日志筛选数据无效。");
  }
  return { log };
}
export type SavedCluster<Resource extends string> = { key: string; label: string } & ClusterTabs<Resource>;
export type KubeSavedToolSource = { scope: KubeScope; clusterName: string } & (
  | { log: KubeLogTransfer }
  | {
      tool: "shell" | "attach" | "nodeShell";
      key: string;
      target: KubePodRef;
      container: string;
      image?: string;
    }
);
export type KubeSavedTool = {
  id: string;
  origin: string;
  target?: string;
  active: boolean;
  pinned: boolean;
  mainActive: boolean;
  source: KubeSavedToolSource;
};

// Persist reconnect recipes, never terminal sessions, output, credentials or privileged-job approvals.
export function readSavedTools(value: unknown, groups: string[]): KubeSavedTool[] {
  if (!Array.isArray(value)) return [];
  const result: KubeSavedTool[] = [];
  const text = (value: unknown, limit = 1024): value is string =>
    typeof value === "string" &&
    !!value.length &&
    value.length <= limit &&
    !/[\u0000-\u001f\u007f]/.test(value);
  for (const row of value.slice(0, 256)) {
    try {
      const source = row?.source,
        scope = source?.scope;
      if (
        !text(row?.id, 8192) ||
        !groups.includes(row.origin) ||
        (row.target !== undefined && !groups.includes(row.target)) ||
        result.some((item) => item.id === row.id && item.origin === row.origin) ||
        !text(source?.clusterName) ||
        !text(scope?.context) ||
        !text(scope.connectionId) ||
        typeof scope.namespace !== "string" ||
        (scope.namespace && !/^[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?$/.test(scope.namespace)) ||
        (scope.profile !== undefined && !text(scope.profile))
      )
        continue;
      const common = {
        clusterName: source.clusterName,
        scope: {
          context: scope.context,
          profile: scope.profile,
          connectionId: scope.connectionId,
          namespace: scope.namespace,
        },
      };
      let recipe: KubeSavedToolSource;
      if (source.log) {
        const log = readKubeLogMove(JSON.stringify({ log: source.log }))?.log;
        if (!log || log.connectionId !== scope.connectionId || log.namespace !== scope.namespace) continue;
        const view = log.view;
        recipe = {
          ...common,
          log: {
            key: log.key,
            connectionId: log.connectionId,
            namespace: log.namespace,
            target: { name: log.target.name, uid: log.target.uid },
            tool: log.tool,
            controller: log.controller,
            archive: log.archive && { clusterUid: log.archive.clusterUid, pod: log.archive.pod },
            expectedClusterUid: log.expectedClusterUid,
            selection: log.selection?.map(({ name, uid, namespace, containers }) => ({
              name,
              uid,
              namespace,
              containers,
            })),
            around: log.around,
            view: view && {
              container: view.container,
              query: view.query,
              connected: view.connected,
              follow: view.follow,
              ...("history" in view
                ? { history: view.history }
                : {
                    mode: view.mode,
                    pod: view.pod,
                    previous: view.previous,
                    from: view.from,
                    to: view.to,
                    exactWindow: view.exactWindow && {
                      since: view.exactWindow.since,
                      before: view.exactWindow.before,
                    },
                    source: view.source,
                    cluster: view.cluster,
                    prefixedLabels: view.prefixedLabels,
                    searched: view.searched === true,
                  }),
            },
          },
        };
      } else {
        if (
          !["shell", "attach", "nodeShell"].includes(source.tool) ||
          !text(source.key) ||
          !text(source.target?.name, 253) ||
          !text(source.target?.uid, 256) ||
          typeof source.container !== "string" ||
          !/^(?:[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?)?$/.test(source.container) ||
          (source.tool !== "nodeShell" && !scope.namespace) ||
          (source.image !== undefined &&
            (typeof source.image !== "string" ||
              source.image.length > 1024 ||
              /[\u0000-\u001f\u007f]/.test(source.image)))
        )
          continue;
        recipe = {
          ...common,
          tool: source.tool,
          key: source.key,
          target: { name: source.target.name, uid: source.target.uid },
          container: source.container,
          ...(source.tool === "nodeShell" ? { image: source.image } : {}),
        };
      }
      result.push({
        id: row.id,
        origin: row.origin,
        target: row.target,
        active: row.active === true,
        pinned: row.pinned === true,
        mainActive: row.mainActive === true,
        source: recipe,
      });
    } catch {
      /* One invalid tool must not discard the rest of the workspace. */
    }
  }
  return result;
}
export type KubeGroupLayout<Resource extends string> = {
  primary: number;
  primaryIndex?: number;
  groups: {
    id: string;
    size: number;
    cluster: SavedCluster<Resource>;
    clusters?: SavedCluster<Resource>[];
  }[];
};
export const kubeGroupLimit = 8;
export function kubeGroupOrder(layout: KubeGroupLayout<string>): string[] {
  const ids = layout.groups.map((group) => group.id);
  ids.splice(layout.primaryIndex ?? 0, 0, "primary");
  return ids;
}
export function orderKubeGroups<Resource extends string>(
  layout: KubeGroupLayout<Resource>,
  order: string[],
): KubeGroupLayout<Resource> {
  const remaining = new Set(["primary", ...layout.groups.map((group) => group.id)]);
  const ids = [...new Set(order)].filter((id) => remaining.delete(id));
  ids.push(...remaining);
  return {
    ...layout,
    primaryIndex: ids.indexOf("primary"),
    groups: [...layout.groups].sort((a, b) => ids.indexOf(a.id) - ids.indexOf(b.id)),
  };
}
export type RolloutTracking = {
  id: string;
  scope: KubeScope;
  clusterName: string;
  target: KubePodRef;
  expected: KubeRolloutExpectation;
  rollback: boolean;
};
const storageKey = "conch.kube.workspace.v1";
export const savedClusterLimit = 16;
const savedTrackingLimit = 32;

function readTrackedRollouts(value: unknown): RolloutTracking[] {
  if (!Array.isArray(value)) return [];
  const seen = new Set<string>();
  const text = (field: unknown, limit = 256): field is string =>
    typeof field === "string" &&
    !!field.length &&
    field.length <= limit &&
    !/[\u0000-\u001f\u007f]/.test(field);
  return value.slice(0, savedTrackingLimit).flatMap((row) => {
    const { id, scope, clusterName, target, expected, rollback } = row ?? {};
    if (
      !text(id, 64) ||
      seen.has(id) ||
      !text(clusterName, 1024) ||
      typeof rollback !== "boolean" ||
      !text(scope?.context, 1024) ||
      !text(scope.connectionId) ||
      !text(scope.namespace, 63) ||
      (scope.profile !== undefined && !text(scope.profile, 1024)) ||
      !text(target?.name, 253) ||
      !text(target.uid) ||
      !text(expected?.current) ||
      !Number.isSafeInteger(expected.generation) ||
      expected.generation < 1 ||
      (expected.stepAnalysisRun !== undefined && !text(expected.stepAnalysisRun, 253))
    )
      return [];
    seen.add(id);
    return [
      {
        id,
        clusterName,
        rollback,
        scope: {
          context: scope.context,
          namespace: scope.namespace,
          connectionId: scope.connectionId,
          profile: scope.profile,
        },
        target: { name: target.name, uid: target.uid },
        expected: {
          generation: expected.generation,
          current: expected.current,
          stepAnalysisRun: expected.stepAnalysisRun,
        },
      },
    ];
  });
}

export function readKubeWorkspace<Resource extends string>(
  isView: (view: string) => view is Resource,
  snapshot?: string,
): {
  activeKey: string;
  clusters: SavedCluster<Resource>[];
  rollouts: RolloutTracking[];
  layout?: KubeGroupLayout<Resource>;
  tools?: KubeSavedTool[];
} {
  const result: ReturnType<typeof readKubeWorkspace<Resource>> = {
    activeKey: "",
    clusters: [],
    rollouts: [],
  };
  try {
    const saved = JSON.parse(snapshot ?? localStorage.getItem(storageKey) ?? "null");
    if (!saved || !Array.isArray(saved.clusters)) return result;
    result.activeKey = typeof saved.activeKey === "string" ? saved.activeKey : "";
    result.rollouts = readTrackedRollouts(saved.rollouts);
    const namespace = (value: unknown): value is string =>
      typeof value === "string" &&
      (!value || (value.length <= 63 && /^[a-z0-9](?:[a-z0-9-]*[a-z0-9])?$/.test(value)));
    for (const row of saved.clusters.slice(-savedClusterLimit)) {
      if (
        typeof row?.key !== "string" ||
        typeof row.label !== "string" ||
        typeof row.connectionId !== "string" ||
        !row.connectionId ||
        !Array.isArray(row.tabs)
      )
        continue;
      const tabs: ViewTab<Resource>[] = [];
      for (const tab of row.tabs.slice(0, 16)) {
        if (
          typeof tab?.id !== "string" ||
          typeof tab.resource !== "string" ||
          !isView(tab.resource) ||
          !namespace(tab.namespace) ||
          !Array.isArray(tab.namespaceSet) ||
          !tab.namespaceSet.every(namespace) ||
          typeof tab.query !== "string" ||
          tabs.some((existing) => existing.id === tab.id)
        )
          continue;
        const owner = tab.owner;
        if (
          owner &&
          (typeof owner.name !== "string" ||
            typeof owner.uid !== "string" ||
            (owner.namespace !== undefined && !namespace(owner.namespace)))
        )
          continue;
        tabs.push({
          id: tab.id,
          resource: tab.resource,
          namespace: tab.namespace,
          namespaceSet: [...new Set<string>(tab.namespaceSet)].filter(Boolean),
          query: tab.query,
          searchMode: tab.searchMode && {
            caseSensitive: tab.searchMode.caseSensitive === true,
            regex: tab.searchMode.regex === true,
          },
          selected: snapshot !== undefined && typeof tab.selected === "string" ? tab.selected : "",
          attentionOnly: tab.attentionOnly === true,
          owner: owner && {
            name: owner.name,
            uid: owner.uid,
            namespace: owner.namespace,
            clusterWide: owner.clusterWide === true,
            linked: owner.linked === true ? true : undefined,
            eventSource:
              tab.resource === "events" && isEventSource(owner.eventSource) ? owner.eventSource : undefined,
          },
        });
      }
      const active = tabs.find((tab) => tab.id === row.activeId) ?? tabs[tabs.length - 1];
      if (active)
        result.clusters.push({
          key: row.key,
          label: row.label,
          connectionId: row.connectionId,
          active,
          tabs,
        });
    }
    const size = (value: unknown): value is number =>
      typeof value === "number" && Number.isFinite(value) && value > 0 && value <= 100;
    if (size(saved.layout?.primary) && Array.isArray(saved.layout.groups)) {
      const groups: KubeGroupLayout<Resource>["groups"] = [];
      for (const group of saved.layout.groups.slice(0, kubeGroupLimit - 1)) {
        if (
          typeof group?.id !== "string" ||
          !/^[a-zA-Z0-9-]{1,64}$/.test(group.id) ||
          group.id === "primary" ||
          groups.some((row) => row.id === group.id) ||
          !size(group.size)
        )
          continue;
        // Reuse the tab/connection validator without accepting nested layouts.
        const cluster = readKubeWorkspace(isView, JSON.stringify({ clusters: [group.cluster] })).clusters[0];
        if (!cluster) continue;
        const clusters = readKubeWorkspace(
          isView,
          JSON.stringify({ clusters: Array.isArray(group.clusters) ? group.clusters : [] }),
        )
          .clusters.filter((row, index, rows) => rows.findIndex((other) => other.key === row.key) === index)
          .map((row) => (row.key === cluster.key ? cluster : row));
        if (snapshot === undefined)
          for (const row of [cluster, ...clusters]) for (const tab of row.tabs) tab.selected = "";
        groups.push({ id: group.id, size: group.size, cluster, ...(clusters.length ? { clusters } : {}) });
      }
      if (groups.length)
        result.layout = {
          primary: saved.layout.primary,
          groups,
          primaryIndex:
            Number.isInteger(saved.layout.primaryIndex) &&
            saved.layout.primaryIndex >= 0 &&
            saved.layout.primaryIndex <= groups.length
              ? saved.layout.primaryIndex
              : 0,
        };
    }
    const tools = readSavedTools(saved.tools, [
      "primary",
      ...(result.layout?.groups.map((group) => group.id) ?? []),
    ]);
    if (tools.length) result.tools = tools;
  } catch {
    /* A damaged preference leaves the catalog available. */
  }
  return result;
}

export function kubeWorkspaceSnapshot<Resource extends string>(
  activeKey: string,
  clusters: SavedCluster<Resource>[],
  native = false,
  rollouts: RolloutTracking[] = [],
  layout?: KubeGroupLayout<Resource>,
  tools?: KubeSavedTool[],
) {
  const encode = (row: SavedCluster<Resource>) => ({
    key: row.key,
    label: row.label,
    connectionId: row.connectionId,
    activeId: row.active.id,
    tabs: row.tabs.map(
      ({ id, resource, namespace, namespaceSet, query, searchMode, attentionOnly, owner, selected }) => ({
        id,
        resource,
        namespace,
        namespaceSet,
        query,
        searchMode,
        attentionOnly,
        owner,
        selected: native ? selected : undefined,
      }),
    ),
  });
  return JSON.stringify({
    activeKey,
    clusters: clusters.slice(-savedClusterLimit).map(encode),
    ...(tools?.length
      ? { tools: readSavedTools(tools, ["primary", ...(layout?.groups.map((group) => group.id) ?? [])]) }
      : {}),
    ...(layout?.groups.length
      ? {
          layout: {
            primary: layout.primary,
            primaryIndex: layout.primaryIndex ?? 0,
            groups: layout.groups.slice(0, kubeGroupLimit - 1).map((group) => ({
              id: group.id,
              size: group.size,
              cluster: encode(group.cluster),
              ...(group.clusters?.length
                ? {
                    clusters: group.clusters
                      .slice(-savedClusterLimit)
                      .map((row) => encode(row.key === group.cluster.key ? group.cluster : row)),
                  }
                : {}),
            })),
          },
        }
      : {}),
    ...(rollouts.length
      ? {
          rollouts: rollouts
            .slice(0, savedTrackingLimit)
            .map(({ id, scope, clusterName, target, expected, rollback }) => ({
              id,
              clusterName,
              rollback,
              scope: {
                context: scope.context,
                namespace: scope.namespace,
                connectionId: scope.connectionId,
                profile: scope.profile,
              },
              target: { name: target.name, uid: target.uid },
              expected: {
                generation: expected.generation,
                current: expected.current,
                stepAnalysisRun: expected.stepAnalysisRun,
              },
            })),
        }
      : {}),
  });
}

export function saveKubeWorkspace<Resource extends string>(
  activeKey: string,
  clusters: SavedCluster<Resource>[],
  rollouts?: RolloutTracking[],
  layout?: KubeGroupLayout<Resource>,
  tools?: KubeSavedTool[],
) {
  localStorage.setItem(
    storageKey,
    kubeWorkspaceSnapshot(activeKey, clusters, false, rollouts, layout, tools),
  );
}

export function kubeWindowId() {
  return (window as Window & { __CONCH_KUBE_WINDOW__?: string }).__CONCH_KUBE_WINDOW__;
}

export function kubeWindowToolId(prefix: string) {
  const id = kubeWindowId();
  return `${prefix}${id ? `${id}-` : ""}${crypto.randomUUID()}`;
}
