import type { Dispatch, RefObject, SetStateAction } from "react";
import { ipc } from "../../lib/ipc";
import type {
  AksProfile,
  KubeArgoBatchAction,
  KubeCloudConnection,
  KubeContextInventory,
  KubePodBatchAction,
  KubePodLink,
  KubeResourceKind,
  KubeResourceRow,
  KubeScope,
} from "../../lib/kube";
import type {
  LogComparisonReference,
  ResourceTarget,
  RolloutReviewReference,
  RolloutTracking,
  SharedLogTime,
} from "../../lib/kubeWorkspace";
import { CommandPalette } from "../CommandPalette";
import { ConfirmDialog } from "../ConfirmDialog";
import { KubernetesArgoBatch } from "./KubernetesArgoBatch";
import { KubernetesCreateResource } from "./KubernetesCreateResource";
import { DeploymentActionDialog } from "./KubernetesDeploymentDetails";
import { KubernetesEksRoleSession } from "./KubernetesEksRoleSession";
import {
  IncidentInbox,
  PublishIncident,
  incidentTargetKey,
  type Incident,
  type IncidentDraftTarget,
  type IncidentLogQuery,
  type IncidentLogTarget,
  type IncidentTarget,
} from "./KubernetesIncidentHandoff";
import { KubernetesKeyboardBar } from "./KubernetesKeyboardBar";
import { KubernetesLogComparison } from "./KubernetesLogComparison";
import { KubernetesMultiClusterView } from "./KubernetesMultiClusterView";
import { ObjectDialog } from "./KubernetesObjectActions";
import { KubernetesPodBatch } from "./KubernetesPodBatch";
import { KubernetesRolloutReview } from "./KubernetesRolloutReview";
import {
  KubernetesLogQueryImport,
  KubernetesSharedLogDestination,
  type SharedLogDestination,
} from "./KubernetesSharedLogTime";
import { KubernetesTeamClusters } from "./KubernetesTeamClusters";
import { readLocalIncidentEvidence } from "../readLocalIncidentEvidence";
import {
  clusterKey,
  clusterLabel,
  clusterScope,
  commandViews,
  resourceLabel,
  sameConnection,
  teamClusterKey,
  type Cluster,
  type Favorite,
  type Resource,
  type YamlEditor,
} from "./kubePanelTypes";

export interface KubeDialogsProps {
  visible: boolean;
  cluster: Cluster | undefined;
  scope: KubeScope;
  activeClusterName: string;
  resource: Resource;
  owner: ResourceTarget | undefined;
  tabId: string;
  namespace: string;
  namespaceOptions: { value: string; label: string }[];
  query: string;
  setQuery: (text: string) => void;
  busy: boolean;
  aksBusy: boolean;
  contextPaused: boolean;
  navigationPaused: boolean;
  navigationResource: Resource;
  canOpenPalette: boolean;
  paletteOpen: boolean;
  setPaletteOpen: (open: boolean) => void;
  importLogQuery: boolean;
  setImportLogQuery: (open: boolean) => void;
  sharedLogTime: { time: SharedLogTime | undefined };
  choosingSharedLog: boolean;
  sharedLogDestination: number | undefined;
  setSharedLogDestination: Dispatch<SetStateAction<number | undefined>>;
  sharedHint: SharedLogTime["target"] | undefined;
  handoffLog: { targets: IncidentDraftTarget[]; query: IncidentLogQuery } | undefined;
  setHandoffLog: (value: { targets: IncidentDraftTarget[]; query: IncidentLogQuery } | undefined) => void;
  handoff: boolean;
  setHandoff: (open: boolean) => void;
  handoffTargets: IncidentDraftTarget[];
  setHandoffTargets: Dispatch<SetStateAction<IncidentDraftTarget[]>>;
  keyboardBar: "command" | "filter" | null;
  setKeyboardBar: (mode: "command" | "filter" | null) => void;
  multiClusterOpen: boolean;
  setMultiClusterOpen: (open: boolean) => void;
  localInventory: KubeContextInventory | undefined;
  setLocal: Dispatch<SetStateAction<KubeContextInventory | undefined>>;
  teamDirectory: boolean;
  setTeamDirectory: (open: boolean) => void;
  incidentInbox: boolean | { id: string };
  setIncidentInbox: (value: boolean | { id: string }) => void;
  rolloutReview: RolloutReviewReference | undefined;
  setRolloutReview: (value: RolloutReviewReference | undefined) => void;
  logComparison: LogComparisonReference | undefined;
  setLogComparison: Dispatch<SetStateAction<LogComparisonReference | undefined>>;
  comparisonConnections: { value: string; label: string; context: string }[];
  allClusters: Cluster[];
  connectedClusters: Cluster[];
  latestTeamClusters: RefObject<Cluster[]>;
  yaml: YamlEditor | undefined;
  setYaml: (value: YamlEditor | undefined) => void;
  yamlUnavailable: string | boolean;
  argoBatch:
    | {
        action: KubeArgoBatchAction;
        source: "argoApplications" | "argoOverview";
        rows: KubeResourceRow[];
        scope: KubeScope;
        tabId: string;
        clusterName: string;
        namespaces: string[];
      }
    | undefined;
  setArgoBatch: (value: undefined) => void;
  argoBatchUnavailable: boolean;
  podBatch:
    | {
        action: KubePodBatchAction;
        rows: KubePodLink[];
        scope: KubeScope;
        tabId: string;
        clusterName: string;
        namespaces: string[];
      }
    | undefined;
  setPodBatch: (value: undefined) => void;
  podBatchUnavailable: boolean;
  createResource:
    | { scope: KubeScope; clusterName: string; initialDraft?: string; notice?: string }
    | undefined;
  setCreateResource: (value: undefined) => void;
  replaceFavorite: { cluster: Cluster; group: string } | undefined;
  setReplaceFavorite: (value: undefined) => void;
  favorites: Favorite[];
  unlink: { id: string; name: string; folder?: boolean } | undefined;
  setUnlink: (value: undefined) => void;
  cloudRemove: KubeCloudConnection | undefined;
  setCloudRemove: (value: undefined) => void;
  eksRoleSession: string | undefined;
  setEksRoleSession: (value: undefined) => void;
  currentEksProfile: string | undefined;
  remove: AksProfile | undefined;
  setRemove: (value: undefined) => void;
  setClouds: Dispatch<SetStateAction<KubeCloudConnection[]>>;
  setProfiles: Dispatch<SetStateAction<AksProfile[]>>;
  setChecked: (uids: string[]) => void;
  setAksBusy: (busy: boolean) => void;
  setFavoriteNotice: (notice: string) => void;
  setError: (error: string) => void;
  inventoryRevision: RefObject<number>;
  requestId: RefObject<number>;
  read: <T>(
    label: string,
    load: (active: () => boolean) => Promise<T>,
    apply?: (value: T) => void,
  ) => Promise<void>;
  teamTarget: (key: string) => Cluster;
  onQuerySharedDestination: (first: SharedLogDestination, second?: SharedLogDestination) => Promise<void>;
  onOpenResourceTab: (
    next: Resource,
    options?: { preview?: boolean; keepScope?: boolean; target?: ResourceTarget; afterCommit?: boolean },
  ) => void;
  onOpenCluster: (item: Cluster) => void;
  onOpenTeamCluster: (key: string, namespace: string) => void;
  onOpenIncident: (
    record: Incident,
    source: IncidentTarget,
    key: string,
    view: "logs" | "events",
  ) => Promise<void>;
  onOpenIncidentGroup: (record: Incident, key: string) => Promise<void>;
  onOpenIncidentPair: (
    record: Incident,
    first: IncidentLogTarget,
    second: IncidentLogTarget,
  ) => Promise<void>;
  onOpenLogComparison: (reference: LogComparisonReference, first: string, second: string) => void;
  onFinishObjectAction: (editor: Extract<YamlEditor, { type: "object" }>) => void;
  onTrackRollout: (entry: RolloutTracking) => void;
  onFinishPodAction: (editor: Extract<YamlEditor, { type: "pod" }>) => void;
  onBumpWorkloadRefresh: () => void;
  onRefreshObject: (kind: KubeResourceKind) => void;
  onLoadResource: (next: Resource, target?: ResourceTarget) => void;
  onBumpNamespaceAndRouteRevision: () => void;
  onSaveFavorites: (next: Favorite[]) => boolean;
  onConnectGroup: (item: Cluster, target: string, reconnect: boolean) => void;
  onForgetSource: (id: string, folder?: boolean) => void;
  onNavigateResource: (next: Resource) => void;
}

export function KubeDialogs({
  visible,
  cluster,
  scope,
  activeClusterName,
  resource,
  owner,
  tabId,
  namespace,
  namespaceOptions,
  query,
  setQuery,
  busy,
  aksBusy,
  contextPaused,
  navigationPaused,
  navigationResource,
  canOpenPalette,
  paletteOpen,
  setPaletteOpen,
  importLogQuery,
  setImportLogQuery,
  sharedLogTime,
  choosingSharedLog,
  sharedLogDestination,
  setSharedLogDestination,
  sharedHint,
  handoffLog,
  setHandoffLog,
  handoff,
  setHandoff,
  handoffTargets,
  setHandoffTargets,
  keyboardBar,
  setKeyboardBar,
  multiClusterOpen,
  setMultiClusterOpen,
  localInventory,
  setLocal,
  teamDirectory,
  setTeamDirectory,
  incidentInbox,
  setIncidentInbox,
  rolloutReview,
  setRolloutReview,
  logComparison,
  setLogComparison,
  comparisonConnections,
  allClusters,
  connectedClusters,
  latestTeamClusters,
  yaml,
  setYaml,
  yamlUnavailable,
  argoBatch,
  setArgoBatch,
  argoBatchUnavailable,
  podBatch,
  setPodBatch,
  podBatchUnavailable,
  createResource,
  setCreateResource,
  replaceFavorite,
  setReplaceFavorite,
  favorites,
  unlink,
  setUnlink,
  cloudRemove,
  setCloudRemove,
  eksRoleSession,
  setEksRoleSession,
  currentEksProfile,
  remove,
  setRemove,
  setClouds,
  setProfiles,
  setChecked,
  setAksBusy,
  setFavoriteNotice,
  setError,
  inventoryRevision,
  requestId,
  read,
  teamTarget,
  onQuerySharedDestination,
  onOpenResourceTab,
  onOpenCluster,
  onOpenTeamCluster,
  onOpenIncident,
  onOpenIncidentGroup,
  onOpenIncidentPair,
  onOpenLogComparison,
  onFinishObjectAction,
  onTrackRollout,
  onFinishPodAction,
  onBumpWorkloadRefresh,
  onRefreshObject,
  onLoadResource,
  onBumpNamespaceAndRouteRevision,
  onSaveFavorites,
  onConnectGroup,
  onForgetSource,
  onNavigateResource,
}: KubeDialogsProps) {
  if (!visible) return null;
  return (
    <>
      {importLogQuery && <KubernetesLogQueryImport onClose={() => setImportLogQuery(false)} />}
      {sharedLogTime.time && choosingSharedLog && sharedHint && (
        <KubernetesSharedLogDestination
          key={sharedLogDestination}
          target={sharedHint}
          fixedNamespace={!!sharedLogTime.time.archive}
          initial={cluster?.connectionId ? teamClusterKey(cluster) : undefined}
          clusters={connectedClusters
            .filter((item) => item.connectionId)
            .map((item) => ({
              value: teamClusterKey(item),
              label: clusterLabel(item),
              scope: clusterScope(
                item,
                cluster && sameConnection(clusterScope(item, ""), scope)
                  ? namespace || item.namespace
                  : item.namespace,
              ),
            }))}
          onQuery={onQuerySharedDestination}
          onClose={() =>
            setSharedLogDestination((current) => (current === sharedLogDestination ? undefined : current))
          }
        />
      )}
      {canOpenPalette && paletteOpen && (
        <CommandPalette
          label="跳转 Kubernetes 资源"
          searchLabel="搜索 Kubernetes 资源视图"
          placeholder="搜索 Pods、Deployments、事件、命名空间…"
          onClose={() => setPaletteOpen(false)}
          actions={commandViews.map((res) => ({
            id: `kube-${res}`,
            label: resourceLabel(res),
            keywords:
              res === "services" ? "services service svc 服务" : res === "nodes" ? "nodes node no 节点" : res,
            hint: activeClusterName,
            run: () => onOpenResourceTab(res, { preview: true, keepScope: true }),
          }))}
        />
      )}
      {handoffLog && (
        <PublishIncident
          targets={handoffLog.targets}
          log={handoffLog.query}
          onClose={() => setHandoffLog(undefined)}
        />
      )}
      {handoff && (
        <PublishIncident
          targets={handoffTargets}
          onPublished={() => setHandoffTargets([])}
          onRemove={(target) =>
            setHandoffTargets((previous) =>
              previous.filter((item) => incidentTargetKey(item) !== incidentTargetKey(target)),
            )
          }
          onClose={() => setHandoff(false)}
        />
      )}
      {keyboardBar && (
        <KubernetesKeyboardBar
          mode={keyboardBar}
          initialFilter={query}
          onSelectResource={(next) => {
            onOpenResourceTab(next as Resource, { keepScope: true });
          }}
          onFilterChange={(text) => setQuery(text)}
          onClose={() => setKeyboardBar(null)}
        />
      )}
      {multiClusterOpen && (
        <KubernetesMultiClusterView
          contexts={
            connectedClusters.length > 0
              ? connectedClusters.map((c) => ({
                  name: c.name,
                  namespace: c.namespace || "default",
                  source:
                    c.source ||
                    (c.cloud ? c.cloud.cluster.provider.toUpperCase() : c.profile ? "AKS" : "kubeconfig"),
                  sourceId: c.cloud?.id ?? c.profile?.id ?? c.sourceId ?? "",
                  connectionId: c.connectionId ?? "",
                }))
              : (localInventory?.contexts ?? [])
          }
          onSelectContext={(ctx, target) => {
            const matched = connectedClusters.find(
              (c) =>
                (c.connectionId && c.connectionId === ctx.connectionId) ||
                c.name === ctx.name ||
                (ctx.sourceId && (c.cloud?.id === ctx.sourceId || c.profile?.id === ctx.sourceId)),
            );
            onOpenCluster(matched ?? ctx);
            if (target) {
              onOpenResourceTab(target.kind as Resource, { keepScope: true });
              if (target.name) setQuery(target.name);
            }
          }}
          onClose={() => setMultiClusterOpen(false)}
        />
      )}
      {teamDirectory && (
        <KubernetesTeamClusters
          clusters={connectedClusters
            .filter((item) => !!item.connectionId)
            .map((item) => ({
              value: teamClusterKey(item),
              label: clusterLabel(item),
              namespace: item.namespace,
            }))}
          active={cluster?.connectionId ? teamClusterKey(cluster) : undefined}
          identify={(key) => ipc.kubeClusterUid(clusterScope(teamTarget(key), ""))}
          onOpen={onOpenTeamCluster}
          onClose={() => setTeamDirectory(false)}
        />
      )}
      {incidentInbox && (
        <IncidentInbox
          key={typeof incidentInbox === "object" ? incidentInbox.id : "inbox"}
          clusters={connectedClusters
            .filter((item) => !!item.connectionId)
            .map((item) => ({
              value: clusterKey(item),
              label: clusterLabel(item),
              name: item.name,
              connectionId: item.connectionId,
            }))}
          disabled={busy || aksBusy}
          initialId={typeof incidentInbox === "object" ? incidentInbox.id : undefined}
          onReadLocal={(record, selected) =>
            readLocalIncidentEvidence(record, selected, (key, connectionId, ns) => {
              const item = latestTeamClusters.current.find(
                (candidate) => clusterKey(candidate) === key && candidate.connectionId === connectionId,
              );
              if (!item) throw new Error("本机集群连接已变化，请重新选择。");
              return clusterScope(item, ns);
            })
          }
          onOpen={onOpenIncident}
          onOpenGroup={onOpenIncidentGroup}
          onOpenPair={onOpenIncidentPair}
          onClose={() => setIncidentInbox(false)}
        />
      )}
      {rolloutReview && (
        <KubernetesRolloutReview
          reference={rolloutReview}
          connections={connectedClusters
            .filter((item) => item.connectionId)
            .map((item) => ({
              key: JSON.stringify([clusterKey(item), item.connectionId]),
              label: clusterLabel(item),
              scope: clusterScope(item, ""),
            }))}
          onClose={() => setRolloutReview(undefined)}
        />
      )}
      {logComparison && (
        <KubernetesLogComparison
          key={JSON.stringify(logComparison)}
          reference={logComparison}
          connections={comparisonConnections}
          onOpen={(first, second) => onOpenLogComparison(logComparison, first, second)}
          onClose={() => setLogComparison((current) => (current === logComparison ? undefined : current))}
        />
      )}
      {yaml?.type === "object" && (
        <ObjectDialog
          mode={yaml.mode ?? "edit"}
          kind={yaml.kind}
          row={yaml.row}
          scope={yaml.scope}
          clusterName={yaml.clusterName}
          analysisRun={yaml.analysisRun?.name}
          tracked={yaml.tracked}
          unavailable={yamlUnavailable}
          onClose={() => setYaml(undefined)}
          onChanged={() => onFinishObjectAction(yaml)}
          onTrackRollout={(expected, rollback) => {
            const {
              scope: yamlScope,
              clusterName,
              row: { name, uid },
            } = yaml;
            onTrackRollout({
              id: crypto.randomUUID(),
              scope: yamlScope,
              clusterName,
              target: { name, uid },
              expected,
              rollback,
            });
            onFinishObjectAction(yaml);
          }}
          onJob={(job) => {
            setYaml(undefined);
            if (!yamlUnavailable)
              onOpenResourceTab("jobs", {
                target: { ...job, namespace: yaml.scope.namespace, linked: true },
                afterCommit: true,
              });
          }}
        />
      )}
      {argoBatch && (
        <KubernetesArgoBatch
          {...argoBatch}
          unavailable={argoBatchUnavailable}
          onClose={() => setArgoBatch(undefined)}
          onDone={() => {
            setArgoBatch(undefined);
            setChecked([]);
            if (!argoBatchUnavailable) {
              if (argoBatch.source === "argoOverview") onBumpWorkloadRefresh();
              else onRefreshObject("argoApplications");
            }
          }}
        />
      )}
      {podBatch && (
        <KubernetesPodBatch
          {...podBatch}
          unavailable={podBatchUnavailable}
          onClose={() => setPodBatch(undefined)}
          onDone={() => {
            setPodBatch(undefined);
            setChecked([]);
            if (!podBatchUnavailable) onLoadResource("pods", owner);
          }}
        />
      )}
      {yaml?.type === "pod" && (
        <ObjectDialog
          mode={yaml.mode}
          kind="pods"
          row={yaml.row}
          scope={yaml.scope}
          clusterName={yaml.clusterName}
          unavailable={yamlUnavailable}
          onClose={() => setYaml(undefined)}
          onChanged={() => onFinishPodAction(yaml)}
        />
      )}
      {createResource && (
        <KubernetesCreateResource
          scope={createResource.scope}
          cluster={createResource.clusterName}
          initialDraft={createResource.initialDraft}
          notice={createResource.notice}
          namespaces={namespaceOptions.filter((option) => option.value)}
          unavailable={
            contextPaused ||
            createResource.scope.connectionId !== scope.connectionId ||
            createResource.scope.context !== scope.context ||
            createResource.scope.profile !== scope.profile
          }
          onClose={() => setCreateResource(undefined)}
          onCreated={() => {
            setCreateResource(undefined);
            if (!contextPaused) {
              onBumpNamespaceAndRouteRevision();
              if (!(createResource.initialDraft && (resource === "httpRoutes" || resource === "grpcRoutes")))
                onLoadResource(resource, owner);
            }
          }}
        />
      )}
      {yaml?.type === "deployment" && (
        <DeploymentActionDialog
          mode={{ kind: "edit" }}
          deployment={yaml.row}
          detail={yaml.detail}
          scope={yaml.scope}
          clusterName={yaml.clusterName}
          unavailable={yamlUnavailable}
          onClose={() => setYaml(undefined)}
          onResult={(next) => {
            setYaml(undefined);
            if (!yamlUnavailable) yaml.onResult(next);
          }}
        />
      )}
      {yaml?.type === "deploymentDelete" && (
        <ObjectDialog
          mode="delete"
          kind="deployments"
          row={yaml.row}
          scope={yaml.scope}
          clusterName={yaml.clusterName}
          unavailable={yamlUnavailable}
          onClose={() => setYaml(undefined)}
          onChanged={() => {
            setYaml(undefined);
            if (
              contextPaused ||
              resource !== "deployments" ||
              yaml.tabId !== tabId ||
              yaml.scope.context !== scope.context ||
              yaml.scope.profile !== scope.profile ||
              yaml.scope.connectionId !== scope.connectionId
            )
              return;
            onLoadResource("deployments", owner?.linked ? undefined : owner);
          }}
        />
      )}
      {replaceFavorite && (
        <ConfirmDialog
          title="保存的集群连接已变更"
          message={`请确认 ${clusterLabel(replaceFavorite.cluster)} 的 kubeconfig 指向预期集群，再打开新的连接。原连接的固定标签会清除。`}
          confirmLabel="确认并连接"
          onCancel={() => setReplaceFavorite(undefined)}
          onConfirm={() => {
            const item = allClusters.find(
              (candidate) => clusterKey(candidate) === clusterKey(replaceFavorite.cluster),
            );
            setReplaceFavorite(undefined);
            if (!item || item.connectionId !== replaceFavorite.cluster.connectionId) {
              setFavoriteNotice("集群来源再次变化，请刷新目录后重试。");
              return;
            }
            const next = favorites.map((entry) =>
              entry.key === clusterKey(item)
                ? { key: entry.key, label: clusterLabel(item), connectionId: item.connectionId }
                : entry,
            );
            if (!favorites.some((entry) => entry.key === clusterKey(item)) || onSaveFavorites(next))
              onConnectGroup(item, replaceFavorite.group, true);
          }}
        />
      )}
      {unlink && (
        <ConfirmDialog
          title={unlink.folder ? "停止同步这个 kubeconfig 目录？" : "移除这个 kubeconfig 连接？"}
          message={
            unlink.folder
              ? `停止同步 ${unlink.name}，并关闭该目录连接的工具会话和端口转发。磁盘上的配置会保留。`
              : `从 Conch 移除 ${unlink.name} 的连接，并关闭该连接的工具会话和端口转发。原文件会保留。`
          }
          confirmLabel={unlink.folder ? "停止同步" : "移除连接"}
          onCancel={() => setUnlink(undefined)}
          onConfirm={() => {
            const file = unlink;
            setUnlink(undefined);
            void read("移除 kubeconfig", async () => {
              await (file.folder ? ipc.kubeUnlinkConfigFolder(file.id) : ipc.kubeUnlinkConfig(file.id));
              const revision = ++inventoryRevision.current;
              const matches = (id?: string) =>
                file.folder ? !!id?.startsWith(`${file.id}@`) : id === file.id;
              setLocal(
                (previous) =>
                  previous && {
                    ...previous,
                    contexts: previous.contexts
                      .filter((item) => !matches(item.sourceId))
                      .map((item) =>
                        matches(item.duplicateOf) ? { ...item, duplicateOf: undefined } : item,
                      ),
                    files: previous.files.filter((item) => item.id !== file.id),
                    folders: previous.folders?.filter((item) => item.id !== file.id),
                  },
              );
              onForgetSource(file.id, file.folder);
              const request = requestId.current;
              try {
                const inventory = await ipc.kubeContexts();
                if (revision === inventoryRevision.current) setLocal(inventory);
              } catch (reason) {
                if (request === requestId.current)
                  setError(`连接已移除，刷新集群目录失败：${String(reason)}`);
              }
            });
          }}
        />
      )}
      {cloudRemove && (
        <ConfirmDialog
          title="移除这个云连接？"
          message={`从 Conch 移除 ${cloudRemove.cluster.name} 保存的 kubeconfig，并关闭该来源的工具会话和端口转发。`}
          confirmLabel="移除连接"
          onCancel={() => setCloudRemove(undefined)}
          onConfirm={() => {
            setCloudRemove(undefined);
            void read("移除云连接", async () => {
              await ipc.kubeCloudRemove(cloudRemove.id);
              setClouds((previous) => previous.filter((item) => item.id !== cloudRemove.id));
              onForgetSource(cloudRemove.id);
            });
          }}
        />
      )}
      {eksRoleSession && (
        <KubernetesEksRoleSession
          profile={eksRoleSession}
          onBusy={setAksBusy}
          onClose={() => setEksRoleSession(undefined)}
          onAuthenticated={() => {
            setEksRoleSession(undefined);
            if (currentEksProfile === eksRoleSession && !navigationPaused)
              onNavigateResource(navigationResource);
          }}
        />
      )}
      {remove && (
        <ConfirmDialog
          title="移除这个 AKS 连接？"
          message={`从 Conch 移除 ${remove.cluster.name} 保存的 kubeconfig，并关闭该来源的工具会话和端口转发。`}
          confirmLabel="移除连接"
          onCancel={() => setRemove(undefined)}
          onConfirm={() => {
            setRemove(undefined);
            void read("移除 AKS 连接", async () => {
              await ipc.aksRemove(remove.id);
              setProfiles((previous) => previous.filter((item) => item.id !== remove.id));
              onForgetSource(remove.id);
            });
          }}
        />
      )}
    </>
  );
}
