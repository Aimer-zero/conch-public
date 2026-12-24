import { useEffect, useState, type ReactNode } from "react";
import { ipc } from "../../lib/ipc";
import { runQueue } from "../../lib/batch";
import {
  kubeNamespacePages,
  kubeEventName,
  kubeEventSummary,
  recentKubeEvents,
  podStats,
} from "../../lib/kube";
import type { KubePage, KubeResourceLink, KubeResourceRow, KubeScope } from "../../lib/kube";
import { KubernetesDataTable } from "./KubernetesDataTable";
import { kubeResourceViews } from "./KubernetesResourceTable";
import { deploymentNeedsAttention } from "./KubernetesOverview";
import { podAge } from "./KubernetesPodDetails";
import {
  defaultKubeSearch,
  resourceSearchFields,
  useKubeSearch,
  type KubeSearchMode,
} from "../../lib/kubeResourceSearch";
import { KubernetesSearchStatus } from "./KubernetesResourceSearch";

export const workloadKinds = [
  "daemonSets",
  "statefulSets",
  "replicaSets",
  "replicationControllers",
  "jobs",
  "cronJobs",
  "horizontalPodAutoscalers",
  "podDisruptionBudgets",
] as const;
type Target = "pods" | "deployments" | (typeof workloadKinds)[number];
const targets: Target[] = ["pods", "deployments", ...workloadKinds];
interface Summary {
  count: number;
  attention: number;
  limited: boolean;
  partial?: string[];
  error?: string;
}
const workloadLabel = (target: Target) =>
  target === "pods" ? "Pods" : target === "deployments" ? "Deployments" : kubeResourceViews[target].label;

export function KubernetesWorkloads({
  scope,
  query,
  searchMode = defaultKubeSearch,
  refresh,
  selected,
  onSelect,
  onView,
  onLink,
  eventLogAction,
  namespaces,
}: {
  scope: KubeScope;
  namespaces: string[];
  query: string;
  refresh: number;
  onView: (target: Target) => void;
  onLink: (link: KubeResourceLink) => void;
  selected: string;
  onSelect: (uid: string) => void;
  searchMode?: KubeSearchMode;
  eventLogAction?: (row: KubeResourceRow) => ReactNode;
}) {
  const [summaries, setSummaries] = useState<Partial<Record<Target, Summary>>>({});
  const [events, setEvents] = useState<KubePage<KubeResourceRow>>();
  const [eventError, setEventError] = useState("");
  const { context, profile, namespace, connectionId } = scope;
  useEffect(() => {
    let active = true;
    setSummaries({});
    setEvents(undefined);
    setEventError("");
    const options = { active: () => active, parallel: 1 };
    async function read(target: Target) {
      try {
        const result =
          target === "pods"
            ? await kubeNamespacePages(scope, namespaces, ipc.kubePods, undefined, options).then((data) => ({
                ...data,
                attention: data.items.filter((pod) => podStats(pod).attention).length,
              }))
            : target === "deployments"
              ? await kubeNamespacePages(scope, namespaces, ipc.kubeDeployments, undefined, options).then(
                  (data) => ({ ...data, attention: data.items.filter(deploymentNeedsAttention).length }),
                )
              : await kubeNamespacePages(
                  scope,
                  namespaces,
                  (scope) => ipc.kubeResources(scope, target),
                  undefined,
                  options,
                ).then((data) => ({ ...data, attention: data.items.filter((row) => row.attention).length }));
        if (active)
          setSummaries((value) => ({
            ...value,
            [target]: {
              count: result.items.length,
              attention: result.attention,
              limited: result.limited,
              partial: result.partial,
            },
          }));
      } catch (error) {
        if (active)
          setSummaries((value) => ({
            ...value,
            [target]: { count: 0, attention: 0, limited: false, error: String(error) },
          }));
      }
    }
    void runQueue<Target | "events">(
      ["events", ...targets],
      () => !active,
      async (target) => {
        if (target !== "events") return read(target);
        try {
          const value = await kubeNamespacePages(
            scope,
            namespaces,
            (scope) => ipc.kubeResources(scope, "events"),
            undefined,
            options,
          );
          if (active) setEvents({ ...value, items: recentKubeEvents(value.items) });
        } catch (error) {
          if (active) setEventError(String(error));
        }
      },
    );
    return () => {
      active = false;
    };
  }, [context, profile, namespace, connectionId, refresh, namespaces]);

  const result = useKubeSearch(events?.items, query, searchMode, resourceSearchFields);
  const rows = result.rows;
  const event = events?.items.find((row) => row.uid === selected);
  const partial = targets.flatMap((target) =>
    (summaries[target]?.partial ?? []).map((error) => `${workloadLabel(target)} · ${error}`),
  );
  partial.push(...(events?.partial ?? []).map((error) => `近期事件 · ${error}`));
  const incompleteEvents = !!(events?.limited || events?.partial?.length);
  const property = (row: KubeResourceRow, key: string) =>
    row.details.find(([label]) => label === key)?.[1] ?? "";
  return (
    <>
      <section
        aria-label="工作负载统计"
        className="kube-form-grid grid gap-x-6 gap-y-2 border-b border-edge bg-panel px-4 py-3"
      >
        {targets.map((target) => {
          const value = summaries[target];
          const label = workloadLabel(target);
          const incomplete = !!(value?.limited || value?.partial?.length);
          return (
            <div
              key={target}
              className="grid min-w-0 grid-cols-[minmax(6rem,1fr)_minmax(0,1fr)] items-center gap-3 text-xs"
            >
              <button
                className="kube-resource-link text-left"
                onClick={() => onView(target)}
                title={value?.error || (incomplete ? "统计基于已读取的结果" : label)}
              >
                {label}{" "}
                <span className="tabular-nums">
                  ({!value || value.error ? "—" : value.count}
                  {incomplete && "+"})
                </span>
              </button>
              {value?.error ? (
                <span className="truncate text-warn" title={value.error}>
                  读取失败
                </span>
              ) : (
                <div
                  aria-label={`待关注 ${value?.attention ?? 0}`}
                  className="flex h-1.5 overflow-hidden rounded bg-raised"
                >
                  {!!value?.count && (
                    <>
                      <span
                        className="bg-warn"
                        style={{ width: `${(100 * value.attention) / value.count}%` }}
                      />
                      <span className="flex-1 bg-ok" />
                    </>
                  )}
                </div>
              )}
            </div>
          );
        })}
      </section>
      {partial.length > 0 && (
        <details className="border-b border-edge px-4 py-2 text-xs text-warn">
          <summary className="cursor-pointer">部分命名空间读取失败</summary>
          <ul className="mt-1 space-y-1">
            {partial.map((error) => (
              <li key={error} className="break-words select-text">
                {error}
              </li>
            ))}
          </ul>
        </details>
      )}
      {eventError && (
        <p role="alert" className="p-3 text-xs text-danger">
          {eventError}
        </p>
      )}
      <header className="flex flex-wrap items-center gap-3 border-b border-edge px-4 py-2 text-xs">
        <h3 className="font-semibold">近期事件</h3>
        <span className="text-weak">
          {events ? `显示 ${rows.length} / ${events.items.length}` : eventError ? "" : "正在读取…"}
        </span>
        {incompleteEvents && <span className="text-warn">仅显示已读取事件</span>}
      </header>
      <KubernetesSearchStatus busy={result.busy} error={result.error} />
      {event && (
        <section aria-label="事件详情" className="border-b border-edge bg-raised px-4 py-2 text-xs">
          <div className="flex justify-between gap-2">
            <strong>{event.columns[1] || event.name}</strong>
            <button className="toolbar-button" onClick={() => onSelect("")}>
              收起
            </button>
          </div>
          <p className="whitespace-pre-wrap break-words">{property(event, "消息")}</p>
          {eventLogAction?.(event)}
        </section>
      )}
      <KubernetesDataTable
        label="工作负载事件"
        exportName="workload-events.csv"
        displayName={kubeEventName}
        items={rows}
        selected={event?.uid ?? ""}
        columns={[
          { label: "类型" },
          { label: "来源", extra: true, hideByDefault: !rows.some((row) => property(row, "来源")) },
          { label: "命名空间", extra: true, hideByDefault: !!scope.namespace && !namespaces.length },
          { label: "关联对象" },
          {
            label: "消息",
            extra: true,
            render: (row) => {
              const message = property(row, "消息");
              return (
                <span title={message} aria-label={message || undefined}>
                  {kubeEventSummary(message) || "—"}
                </span>
              );
            },
          },
          { label: "次数", numeric: true },
          { label: "最后出现", extra: true, sortValue: (row) => -Date.parse(row.columns[2]) },
        ]}
        rowLabel={(row) => [row.name, row.columns[1], row.columns[0]].join(" ")}
        values={(row) => [
          <span className={row.attention ? "text-warn" : undefined}>{row.columns[0]}</span>,
          property(row, "来源"),
          row.namespace,
          row.related ? (
            <button
              className="kube-resource-link"
              title={`${row.related.kind}/${row.related.name}`}
              onClick={() => onLink(row.related!)}
            >
              {row.related.kind}/{row.related.name}
            </button>
          ) : (
            property(row, "关联资源") || "—"
          ),
          property(row, "消息"),
          property(row, "次数"),
          <span title={row.columns[2]}>{podAge(row.columns[2])}</span>,
        ]}
        onSelect={(row) => onSelect(row.uid)}
        empty={events && !result.busy && !result.error ? "当前查询没有匹配事件。" : ""}
      />
    </>
  );
}
