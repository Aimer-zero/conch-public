import { lazy, Suspense, type ReactNode } from "react";
import { LayoutDashboard } from "lucide-react";
import type { KubeArgoBatchAction, KubeResourceLink, KubeResourceRow, KubeScope } from "../../lib/kube";
import type { KubeSearchMode } from "../../lib/kubeResourceSearch";
import { KubernetesOverview, type KubeOverview, type WorkloadView } from "./KubernetesOverview";
import { KubernetesMetrics } from "./KubernetesMetrics";
import { KubernetesWorkloads } from "./KubernetesWorkloads";

const KubernetesAccessCheck = lazy(() =>
  import("./KubernetesAccessCheck").then((m) => ({ default: m.KubernetesAccessCheck })),
);
const KubernetesAlertCenter = lazy(() =>
  import("./KubernetesAlertCenter").then((m) => ({ default: m.KubernetesAlertCenter })),
);
const KubernetesArgoOverview = lazy(() =>
  import("./KubernetesArgoOverview").then((m) => ({ default: m.KubernetesArgoOverview })),
);
const KubernetesClusterDiff = lazy(() =>
  import("./KubernetesClusterDiff").then((m) => ({ default: m.KubernetesClusterDiff })),
);
const KubernetesClusterSettings = lazy(() =>
  import("./KubernetesClusterSettings").then((m) => ({ default: m.KubernetesClusterSettings })),
);
const KubernetesScalingDeviceOverview = lazy(() =>
  import("./KubernetesScalingDeviceOverview").then((m) => ({ default: m.KubernetesScalingDeviceOverview })),
);
const KubernetesFluxOverview = lazy(() =>
  import("./KubernetesFluxOverview").then((m) => ({ default: m.KubernetesFluxOverview })),
);
const KubernetesForwards = lazy(() =>
  import("./KubernetesForwards").then((m) => ({ default: m.KubernetesForwards })),
);
const KubernetesHealthAudit = lazy(() =>
  import("./KubernetesHealthAudit").then((m) => ({ default: m.KubernetesHealthAudit })),
);
const KubernetesSecurityCenter = lazy(() =>
  import("./KubernetesSecurityCenter").then((m) => ({ default: m.KubernetesSecurityCenter })),
);
const KubernetesApplicationsView = lazy(() =>
  import("./KubernetesApplicationsView").then((m) => ({ default: m.KubernetesApplicationsView })),
);
const KubeExtensionPageView = lazy(() =>
  import("./KubeExtensionPageView").then((m) => ({ default: m.KubeExtensionPageView })),
);
const KubePrivateClusterShareView = lazy(() =>
  import("./KubePrivateClusterShareView").then((m) => ({ default: m.KubePrivateClusterShareView })),
);
const KubernetesCost = lazy(() =>
  import("./KubernetesIntegrations").then((m) => ({ default: m.KubernetesCost })),
);
const KubernetesTopology = lazy(() =>
  import("./KubernetesTopology").then((m) => ({ default: m.KubernetesTopology })),
);
const KubeNetPolSimulator = lazy(() =>
  import("./KubeNetPolSimulator").then((m) => ({ default: m.KubeNetPolSimulator })),
);
const KubeArtifactHubView = lazy(() =>
  import("./KubeArtifactHubView").then((m) => ({ default: m.KubeArtifactHubView })),
);
const KubeRbacInspector = lazy(() =>
  import("./KubeRbacInspector").then((m) => ({ default: m.KubeRbacInspector })),
);
import {
  clusterKey,
  clusterScope,
  isView,
  type Cluster,
  type ClusterTool,
  type Favorite,
  type Resource,
} from "./kubePanelTypes";

export interface KubeClusterToolsViewProps {
  cluster: Cluster;
  scope: KubeScope;
  activeClusterName: string;
  clusterTool: ClusterTool;
  resource: Resource;
  contextPaused: boolean;
  busy: boolean;
  editing: boolean;
  tabId: string;
  namespace: string;
  namespaces: string[];
  namespaceSet: string[];
  query: string;
  searchMode: KubeSearchMode;
  selected: string;
  workloadRefresh: number;
  overview: KubeOverview | undefined;
  allClusters: Cluster[];
  connectedClusters: Cluster[];
  favorites: Favorite[];
  drawerMount: HTMLElement | null;
  connectionLabel: (row: { context: string; profile?: string | null }) => string | undefined;
  onSetClusterTool: (tool: ClusterTool) => void;
  onChooseNamespace: (ns: string) => void;
  onOpenResourceTab: (next: Resource, options?: { keepScope?: boolean; inNamespace?: string }) => void;
  onSetSelected: (uid: string) => void;
  onOpenCluster: (item: Cluster) => void;
  onOpenOverviewResult: (view: WorkloadView, uid?: string) => void;
  onOpenResourceLink: (link: KubeResourceLink) => void;
  onEventLogAction: (row: KubeResourceRow) => ReactNode;
  onOpenArgoBatch: (action: KubeArgoBatchAction, rows: KubeResourceRow[]) => void;
}

export function KubeClusterToolsView({
  cluster,
  scope,
  activeClusterName,
  clusterTool,
  resource,
  contextPaused,
  busy,
  editing,
  tabId,
  namespace,
  namespaces,
  namespaceSet,
  query,
  searchMode,
  selected,
  workloadRefresh,
  overview,
  allClusters,
  connectedClusters,
  favorites,
  drawerMount,
  connectionLabel,
  onSetClusterTool,
  onChooseNamespace,
  onOpenResourceTab,
  onSetSelected,
  onOpenCluster,
  onOpenOverviewResult,
  onOpenResourceLink,
  onEventLogAction,
  onOpenArgoBatch,
}: KubeClusterToolsViewProps) {
  return (
    <Suspense fallback={null}>
      {!clusterTool && resource === "forwards" && (
        <KubernetesForwards
          key={clusterKey(cluster)}
          scope={scope}
          describe={(row) =>
            connectionLabel(row) ?? (row.profile ? `${row.context} · 来源不可用` : row.context)
          }
        />
      )}
      {!clusterTool && (resource === "autoscalingOverview" || resource === "devicesOverview") && (
        <KubernetesScalingDeviceOverview
          key={JSON.stringify([clusterKey(cluster), resource, namespaceSet, scope.namespace])}
          view={resource}
          disabled={busy || editing}
          scope={scope}
          namespaces={namespaceSet}
          query={query}
          searchMode={searchMode}
          refresh={workloadRefresh}
          onView={(kind) => onOpenResourceTab(kind, { keepScope: true })}
          onOpen={onOpenResourceLink}
        />
      )}
      {!clusterTool && resource === "cost" && <KubernetesCost key={clusterKey(cluster)} scope={scope} />}
      {clusterTool === "settings" && (
        <KubernetesClusterSettings
          key={clusterKey(cluster)}
          scope={scope}
          label={activeClusterName}
          namespaces={namespaces}
          onClose={() => onSetClusterTool(null)}
          onSaved={(defaultNs) => {
            if (defaultNs && defaultNs !== namespace) onChooseNamespace(defaultNs);
          }}
        />
      )}
      {clusterTool === "access" && (
        <KubernetesAccessCheck
          key={`rbac/${clusterKey(cluster)}`}
          scope={scope}
          label={activeClusterName}
          namespaces={namespaces}
          onClose={() => onSetClusterTool(null)}
        />
      )}
      {clusterTool === "rbac" && (
        <KubeRbacInspector
          key={`rbac-matrix/${clusterKey(cluster)}`}
          scope={scope}
          label={activeClusterName}
          namespaces={namespaces}
          onClose={() => onSetClusterTool(null)}
        />
      )}
      {clusterTool === "topology" && (
        <KubernetesTopology
          key={`topo/${clusterKey(cluster)}/${scope.namespace}`}
          scope={scope}
          label={activeClusterName}
          onClose={() => onSetClusterTool(null)}
          onOpenNode={(node) => {
            if (isView(node.resourceKind)) {
              onSetClusterTool(null);
              onOpenResourceTab(
                node.resourceKind,
                node.namespace && node.namespace !== namespace
                  ? { inNamespace: node.namespace }
                  : { keepScope: true },
              );
              if (node.uid) onSetSelected(node.uid);
            }
          }}
        />
      )}
      {clusterTool === "netpol" && (
        <KubeNetPolSimulator
          key={`netpol/${clusterKey(cluster)}/${scope.namespace}`}
          scope={scope}
          clusterLabel={activeClusterName}
          onClose={() => onSetClusterTool(null)}
        />
      )}
      {clusterTool === "addons" && (
        <KubeArtifactHubView
          key={`addons/${clusterKey(cluster)}`}
          scope={scope}
          clusterLabel={activeClusterName}
          onClose={() => onSetClusterTool(null)}
        />
      )}
      {clusterTool === "health" && (
        <KubernetesHealthAudit
          key={`health/${clusterKey(cluster)}/${scope.namespace}`}
          scope={scope}
          label={activeClusterName}
          onClose={() => onSetClusterTool(null)}
          onOpenFinding={(finding) => {
            if (isView(finding.resourceKind)) {
              onSetClusterTool(null);
              onOpenResourceTab(
                finding.resourceKind,
                finding.namespace && finding.namespace !== namespace
                  ? { inNamespace: finding.namespace }
                  : { keepScope: true },
              );
              if (finding.uid) onSetSelected(finding.uid);
            }
          }}
        />
      )}
      {clusterTool === "security" && (
        <KubernetesSecurityCenter
          key={`security/${clusterKey(cluster)}/${scope.namespace}`}
          scope={scope}
          label={activeClusterName}
          onClose={() => onSetClusterTool(null)}
          onOpenResource={(target) => {
            if (isView(target.resourceKind)) {
              onSetClusterTool(null);
              onOpenResourceTab(
                target.resourceKind,
                target.namespace && target.namespace !== namespace
                  ? { inNamespace: target.namespace }
                  : { keepScope: true },
              );
              if (target.uid) onSetSelected(target.uid);
            }
          }}
        />
      )}
      {clusterTool === "applications" && (
        <KubernetesApplicationsView
          key={`applications/${clusterKey(cluster)}/${scope.namespace}`}
          scope={scope}
          clusterLabel={activeClusterName}
          onClose={() => onSetClusterTool(null)}
          onOpenResource={(target) => {
            if (isView(target.resourceKind)) {
              onSetClusterTool(null);
              onOpenResourceTab(
                target.resourceKind,
                target.namespace && target.namespace !== namespace
                  ? { inNamespace: target.namespace }
                  : { keepScope: true },
              );
              if (target.uid) onSetSelected(target.uid);
            }
          }}
        />
      )}
      {clusterTool === "share" && (
        <KubePrivateClusterShareView
          key={`share/${clusterKey(cluster)}`}
          scope={scope}
          clusterLabel={activeClusterName}
          namespaces={namespaces}
          onClose={() => onSetClusterTool(null)}
        />
      )}
      {typeof clusterTool === "string" &&
        clusterTool.startsWith("ext:") &&
        (() => {
          const [, extId = "", pageId = ""] = clusterTool.split(":");
          return (
            <KubeExtensionPageView
              key={`ext/${clusterKey(cluster)}/${extId}/${pageId}`}
              extensionId={extId}
              pageId={pageId}
              clusterName={activeClusterName}
              namespace={namespace}
              scope={scope}
              onClose={() => onSetClusterTool(null)}
            />
          );
        })()}
      {clusterTool === "alerts" && (
        <KubernetesAlertCenter
          key={`alerts/${clusterKey(cluster)}`}
          clusters={[
            { key: clusterKey(cluster), label: activeClusterName, scope: clusterScope(cluster, "") },
            ...connectedClusters
              .filter(
                (item) =>
                  clusterKey(item) !== clusterKey(cluster) &&
                  favorites.some((f) => f.key === clusterKey(item)),
              )
              .map((item) => ({ key: clusterKey(item), label: item.name, scope: clusterScope(item, "") })),
          ]}
          onClose={() => onSetClusterTool(null)}
          onOpenFinding={(item) => {
            onSetClusterTool(null);
            if (item.clusterKey && item.clusterKey !== clusterKey(cluster)) {
              const target = connectedClusters.find((c) => clusterKey(c) === item.clusterKey);
              if (target) {
                onOpenCluster(target);
                return;
              }
            }
            onOpenResourceTab(
              item.resourceKind,
              item.namespace && item.namespace !== namespace
                ? { inNamespace: item.namespace }
                : { keepScope: true },
            );
            if (item.uid) onSetSelected(item.uid);
          }}
        />
      )}
      {clusterTool === "diff" && (
        <KubernetesClusterDiff
          key={`diff/${clusterKey(cluster)}`}
          currentLabel={activeClusterName}
          currentScope={scope}
          clusters={allClusters.map((item) => ({
            key: clusterKey(item),
            label: item.name,
            scope: clusterScope(item, ""),
          }))}
          namespaces={namespaces}
          onClose={() => onSetClusterTool(null)}
        />
      )}
      {!clusterTool &&
        resource === "overview" &&
        (overview ? (
          <KubernetesOverview
            data={overview}
            scope={scope}
            clusterName={activeClusterName}
            onView={onOpenOverviewResult}
            onLink={onOpenResourceLink}
            onEvents={() => onOpenResourceTab("events")}
          />
        ) : (
          !busy && (
            <div className="grid min-h-60 place-content-center justify-items-center gap-3 px-6 text-center">
              <LayoutDashboard size={28} className="text-weak" aria-hidden="true" />
              <h3 className="text-sm font-medium">读取当前命名空间</h3>
            </div>
          )
        ))}
      {!clusterTool &&
        resource === "overview" &&
        (!overview ||
          overview.pods.status === "fulfilled" ||
          overview.deployments.status === "fulfilled") && (
          <KubernetesMetrics
            key={clusterKey(cluster)}
            scope={scope}
            busy={busy}
            onNodes={() => onOpenResourceTab("nodes")}
          />
        )}
      {!clusterTool && resource === "workloads" && (
        <KubernetesWorkloads
          scope={scope}
          query={query}
          searchMode={searchMode}
          refresh={workloadRefresh}
          namespaces={namespaceSet}
          selected={selected}
          onSelect={onSetSelected}
          onView={(target) => onOpenResourceTab(target)}
          onLink={onOpenResourceLink}
          eventLogAction={onEventLogAction}
        />
      )}
      {!clusterTool && !contextPaused && resource === "argoOverview" && (
        <KubernetesArgoOverview
          key={JSON.stringify([tabId, scope, namespaceSet, workloadRefresh])}
          scope={scope}
          namespaces={namespaceSet}
          query={query}
          searchMode={searchMode}
          drawerMount={drawerMount}
          disabled={busy || editing}
          onView={(kind) => onOpenResourceTab(kind, { keepScope: true })}
          onOpen={onOpenResourceLink}
          onBatch={onOpenArgoBatch}
        />
      )}
      {!clusterTool && resource === "fluxOverview" && (
        <KubernetesFluxOverview
          key={tabId}
          disabled={busy || editing}
          scope={scope}
          namespaces={namespaceSet}
          query={query}
          searchMode={searchMode}
          refresh={workloadRefresh}
          drawerMount={drawerMount}
          onView={(kind) => onOpenResourceTab(kind, { keepScope: true })}
          onOpen={onOpenResourceLink}
        />
      )}
    </Suspense>
  );
}
