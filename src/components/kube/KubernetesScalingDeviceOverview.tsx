import { useEffect, useMemo, useState } from "react";
import { runQueue } from "../../lib/batch";
import { tr, useI18nStore } from "../../lib/i18n";
import { ipc } from "../../lib/ipc";
import {
  kubeNamespacePages,
  type KubePage,
  type KubeResourceKind,
  type KubeResourceLink,
  type KubeResourceRow,
  type KubeScope,
} from "../../lib/kube";
import { resourceSearchFields, useKubeSearch, type KubeSearchMode } from "../../lib/kubeResourceSearch";
import { kubeResourceViews } from "./KubernetesResourceTable";
import { KubernetesKedaBatch } from "./KubernetesKedaBatch";
import { KubernetesScalingHealth } from "./KubernetesScalingHealth";
import { KubernetesSearchStatus } from "./KubernetesResourceSearch";

const sections = {
  autoscalingOverview: [
    ["horizontalPodAutoscalers", "HorizontalPodAutoscaler"],
    ["kedaScaledObjects", "ScaledObject"],
    ["kedaScaledJobs", "ScaledJob"],
    ["kedaTriggerAuthentications", "TriggerAuthentication"],
    ["kedaClusterTriggerAuthentications", "ClusterTriggerAuthentication"],
    ["karpenterNodePools", "NodePool"],
    ["karpenterNodeClasses", "NodeClass"],
    ["karpenterNodeClaims", "NodeClaim"],
    ["nodes", "Node"],
  ],
  devicesOverview: [
    ["resourceClaims", "ResourceClaim"],
    ["resourceSlices", "ResourceSlice"],
    ["deviceClasses", "DeviceClass"],
    ["resourceClaimTemplates", "ResourceClaimTemplate"],
    ["nodes", "Node"],
  ],
} as const satisfies Record<string, readonly (readonly [KubeResourceKind, string])[]>;
type Overview = keyof typeof sections;
type SectionKind = (typeof sections)[Overview][number][0];
type Page = { page: KubePage<KubeResourceRow> } | { error: string };
type Item = KubeResourceRow & { section: SectionKind; extendedResource?: string };
const fields = (row: Item) =>
  row.extendedResource
    ? [row.name, ...row.columns]
    : [...resourceSearchFields(row), row.section, row.node?.karpenterPool ?? ""];
function nodeExtendedResources(row: KubeResourceRow): Item[] {
  return (row.node?.capacity ?? []).flatMap(([name, capacity, allocatable]) => {
    if (!name.includes("/") || name.includes("kubernetes.io/") || name.startsWith("requests.")) return [];
    return [{ ...row, section: "nodes", extendedResource: name, columns: [name, capacity, allocatable] }];
  });
}
const columnsEn: Record<SectionKind, readonly string[]> = {
  horizontalPodAutoscalers: ["Target", "Replica range", "Current replicas"],
  kedaScaledObjects: ["State", "Target", "Triggers"],
  kedaTriggerAuthentications: ["Authentication sources", "ScaledObjects", "ScaledJobs"],
  kedaClusterTriggerAuthentications: ["Authentication sources", "ScaledObjects", "ScaledJobs"],
  kedaScaledJobs: ["State", "Target", "Triggers"],
  karpenterNodePools: ["State", "Node class", "Nodes"],
  karpenterNodeClasses: ["State", "Provider class", "Image / Network"],
  karpenterNodeClaims: ["State", "Node pool", "Node"],
  nodes: ["Node pool", "Disruption protection", "Node state"],
  resourceClaims: ["Allocation", "Device class", "Reservations"],
  resourceSlices: ["Driver", "Pool", "Devices"],
  deviceClasses: ["Driver", "Selectors", "Extended resource name"],
  resourceClaimTemplates: ["Device class", "Request alternatives", "Created"],
};

export function KubernetesScalingDeviceOverview({
  view,
  scope,
  namespaces,
  query,
  searchMode,
  refresh,
  disabled = false,
  onView,
  onOpen,
}: {
  view: Overview;
  scope: KubeScope;
  namespaces: string[];
  query: string;
  searchMode: KubeSearchMode;
  refresh: number;
  disabled?: boolean;
  onView: (kind: KubeResourceKind) => void;
  onOpen: (link: KubeResourceLink) => void;
}) {
  const en = useI18nStore((s) => s.locale) === "en";
  const [revision, setRevision] = useState(0);
  const [showAllExtended, setShowAllExtended] = useState(false);
  const [pages, setPages] = useState<Partial<Record<SectionKind, Page>>>({});
  const { context, namespace, profile, connectionId } = scope;
  const selection = JSON.stringify(namespaces);
  useEffect(() => {
    let active = true;
    setPages({});
    const target = { context, namespace, profile, connectionId };
    const selected: string[] = JSON.parse(selection);
    void runQueue<SectionKind>(
      sections[view].map(([kind]) => kind),
      () => !active,
      async (kind) => {
        try {
          const load = (s: KubeScope, cursor?: string) => ipc.kubeResources(s, kind, cursor);
          const page = kubeResourceViews[kind].clusterWide
            ? await load({ ...target, namespace: "" })
            : await kubeNamespacePages(target, selected, load, undefined, {
                active: () => active,
                parallel: 1,
              });
          if (active) setPages((prev) => ({ ...prev, [kind]: { page } }));
        } catch (error) {
          if (active) setPages((prev) => ({ ...prev, [kind]: { error: String(error) } }));
        }
      },
    );
    return () => {
      active = false;
    };
  }, [context, namespace, profile, connectionId, selection, view, refresh, revision]);
  const items = useMemo(
    () =>
      sections[view]
        .flatMap(([section]) => {
          const result = pages[section];
          if (!result || !("page" in result)) return [];
          if (section === "nodes" && view === "devicesOverview")
            return result.page.items.flatMap(nodeExtendedResources);
          return result.page.items
            .filter((row) => section !== "nodes" || !!row.node?.karpenterPool)
            .map((row): Item => ({ ...row, section }));
        })
        .sort((a, b) => Number(b.attention) - Number(a.attention) || a.name.localeCompare(b.name)),
    [pages, view],
  );
  const matches = useKubeSearch(items, query, searchMode, fields);
  const title =
    view === "autoscalingOverview" ? tr(en, "kube.overview.autoscaling") : tr(en, "kube.overview.devices");
  return (
    <section aria-label={title} className="space-y-2 px-4 py-3 text-xs">
      <h3 className="text-sm font-semibold">{title}</h3>
      {view === "autoscalingOverview" && (
        <KubernetesScalingHealth
          scope={scope}
          selection={selection}
          refresh={refresh}
          en={en}
          onOpen={onOpen}
          degraded={items.some(
            (row) =>
              row.columns[0] === "Failed" ||
              (row.section === "horizontalPodAutoscalers" &&
                row.attention &&
                row.details.some(([, v]) => /Failed|Error/i.test(v))),
          )}
          constrained={items.some(
            (row) =>
              row.columns[0] === "Constrained" ||
              (row.section === "horizontalPodAutoscalers" && row.attention),
          )}
          incomplete={
            sections[view].some(([k]) => {
              const result = pages[k];
              if (!result) return true;
              if ("error" in result)
                return !/the server could not find the requested resource|not found.*(resource type|requested resource)/i.test(
                  result.error,
                );
              return result.page.limited || !!result.page.partial?.length;
            }) || items.some((row) => row.columns[0] === "Unknown")
          }
        />
      )}
      {view === "autoscalingOverview" && (
        <KubernetesKedaBatch
          key={JSON.stringify([context, profile, connectionId, selection, namespace, refresh])}
          scope={{ ...scope, namespace: namespaces.length > 1 ? "" : namespace }}
          rows={items}
          en={en}
          disabled={disabled}
          onRefresh={() => setRevision((current) => current + 1)}
        />
      )}
      <KubernetesSearchStatus busy={matches.busy} error={matches.error} />
      {sections[view].map(([kind, apiKind]) => {
        const result = pages[kind];
        const page = result && "page" in result ? result.page : undefined;
        const rows = matches.rows.filter((row) => row.section === kind);
        const extended = kind === "nodes" && view === "devicesOverview";
        let columns: readonly string[] = en ? columnsEn[kind] : kubeResourceViews[kind].columns;
        let name = kubeResourceViews[kind].label;
        if (extended) {
          name = tr(en, "kube.overview.nodeResources");
          columns = en
            ? ["Extended resource", "Capacity", "Allocatable"]
            : ["扩展资源名", "总容量", "可调度容量"];
        } else if (kind === "nodes") {
          name = tr(en, "kube.overview.karpenterNodes");
          if (!en) columns = ["节点池", "自愿中断保护", "节点状态"];
        }
        const limited = !!(page?.limited || page?.partial?.length);
        return (
          <section key={kind} aria-label={name} className="min-w-0 border-b border-edge">
            <header className="flex flex-wrap items-center gap-2 border-b border-edge bg-panel px-3 py-2">
              <h4 className="mr-auto min-w-0 truncate font-medium" title={name}>
                {name}
              </h4>
              {page && (
                <span className="text-weak">
                  {tr(en, "kube.overview.matched", { count: `${rows.length}${limited ? "+" : ""}` })}
                </span>
              )}
              <button
                type="button"
                className="kube-resource-link"
                aria-label={en ? `Open ${name} list` : `打开 ${name} 列表`}
                onClick={() => onView(kind)}
              >
                {tr(en, "kube.overview.viewList")}
              </button>
            </header>
            {!result && <p className="px-3 py-2 text-weak">{tr(en, "common.loading2")}</p>}
            {result && "error" in result && <p className="break-words px-3 py-2 text-warn">{result.error}</p>}
            {limited && (
              <p className="break-words px-3 py-1.5 text-warn">
                {page?.partial?.join(" · ") || tr(en, "kube.overview.partial")}
              </p>
            )}
            {page && rows.length === 0 && (
              <p className="px-3 py-2 text-weak">{tr(en, "kube.overview.noMatches")}</p>
            )}
            {rows.length > 0 && (
              <div className="overflow-x-auto">
                <table className="w-full min-w-[580px] table-fixed text-left">
                  <thead className="bg-sidebar text-weak [&_th:first-child]:w-[34%]">
                    <tr>
                      {[
                        extended ? tr(en, "kube.overview.node") : tr(en, "kube.overview.name"),
                        ...columns,
                      ].map((c) => (
                        <th key={c} className="px-3 py-1.5 font-medium">
                          {c}
                        </th>
                      ))}
                    </tr>
                  </thead>
                  <tbody>
                    {(extended && showAllExtended ? rows : rows.slice(0, 8)).map((row) => (
                      <tr
                        key={row.extendedResource ? row.uid + "/" + row.extendedResource : row.uid}
                        className="border-t border-edge"
                      >
                        <td className="px-3 py-1.5">
                          <button
                            type="button"
                            className="kube-resource-link text-left"
                            title={[row.namespace, row.name].filter(Boolean).join("/")}
                            onClick={() =>
                              onOpen({
                                kind: apiKind,
                                uid: row.uid,
                                name: row.name,
                                namespace: row.namespace,
                              })
                            }
                          >
                            {row.namespace && <span className="text-weak">{row.namespace}/</span>}
                            {row.name}
                          </button>
                          {row.attention && (
                            <span className="ml-2 text-warn">{tr(en, "v27.kube.needsAttention")}</span>
                          )}
                        </td>
                        {(kind === "nodes" && !extended
                          ? [
                              row.node?.karpenterPool,
                              row.node?.disruptionProtected
                                ? tr(en, "kube.overview.protected")
                                : tr(en, "kube.overview.unprotected"),
                              row.columns[0],
                            ]
                          : row.columns
                        ).map((value, index) => (
                          <td key={index} className="truncate px-3 py-1.5" title={value}>
                            {value || "—"}
                          </td>
                        ))}
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            )}
            {rows.length > 8 && (
              <button
                type="button"
                className="kube-resource-link m-2"
                onClick={() => (extended ? setShowAllExtended((value) => !value) : onView(kind))}
              >
                {extended && showAllExtended
                  ? tr(en, "kube.overview.showFewer")
                  : tr(en, "kube.overview.viewAll")}
              </button>
            )}
          </section>
        );
      })}
    </section>
  );
}
