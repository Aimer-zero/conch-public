import { useEffect, useMemo, useRef, useState } from "react";
import { ChevronRight } from "lucide-react";
import { runQueue } from "../../lib/batch";
import { ipc } from "../../lib/ipc";
import {
  kubeNamespacePages,
  recentKubeEvents,
  type KubeArgoBatchAction,
  type KubePage,
  type KubeResourceLink,
  type KubeResourceRow,
  type KubeScope,
} from "../../lib/kube";
import { resourceSearchFields, useKubeSearch, type KubeSearchMode } from "../../lib/kubeResourceSearch";
import { argoBatchActions } from "./KubernetesArgoBatch";
import { KubernetesArgoWeb } from "./KubernetesArgoWeb";
import { KubernetesResourceTable } from "./KubernetesResourceTable";
import { KubernetesSearchStatus } from "./KubernetesResourceSearch";
import { Select } from "../Select";

const views = {
  argoApplications: { label: "Applications", resource: "ArgoApplication" },
  argoRollouts: { label: "Rollouts", resource: "Rollout" },
  argoApplicationSets: { label: "ApplicationSets", resource: "ApplicationSet" },
  argoProjects: { label: "AppProjects", resource: "AppProject" },
};
type View = keyof typeof views;
type IssueView = Exclude<View, "argoProjects">;
type Page = KubePage<KubeResourceRow>;
type Load = { page: Page } | { message: string; unavailable?: boolean };
const kinds = Object.keys(views) as View[];
const issueKinds: IssueView[] = ["argoApplications", "argoRollouts", "argoApplicationSets"];
const items = (result?: Load) => (result && "page" in result ? result.page.items : []);
const statuses = {
  argoApplications: ["Synced", "OutOfSync", "Healthy", "Degraded", "Missing", "Progressing", "Unknown"],
  argoRollouts: ["Healthy", "Degraded", "Paused", "Progressing", "Unknown"],
  argoApplicationSets: ["生成就绪", "生成失败", "待生成"],
  argoProjects: [],
} satisfies Record<View, string[]>;
const critical = new Set(["Degraded", "Missing", "生成失败"]);
const attention = new Set([...critical, "OutOfSync", "Paused", "Progressing", "Unknown", "待生成"]);

function issueState(kind: IssueView, row: KubeResourceRow) {
  const states =
    kind === "argoApplications"
      ? [row.columns[1] || "Unknown", row.columns[0] || "Unknown"]
      : [row.columns[kind === "argoApplicationSets" ? 1 : 0] || "Unknown"];
  return states.find((state) => critical.has(state)) ?? states.find((state) => attention.has(state));
}

export function KubernetesArgoOverview({
  scope,
  namespaces,
  query,
  searchMode,
  drawerMount,
  disabled,
  onView,
  onOpen,
  onBatch,
}: {
  scope: KubeScope;
  namespaces: string[];
  query: string;
  searchMode: KubeSearchMode;
  drawerMount: HTMLElement | null;
  disabled: boolean;
  onView: (kind: View | "argoRepositories" | "argoClusters") => void;
  onOpen: (link: KubeResourceLink) => void;
  onBatch: (action: KubeArgoBatchAction, rows: KubeResourceRow[]) => void;
}) {
  const [pages, setPages] = useState<Partial<Record<View, Load>>>({});
  const [events, setEvents] = useState<Page>();
  const [eventError, setEventError] = useState("");
  const [loadingEvents, setLoadingEvents] = useState(true);
  const [selectedEvent, selectEvent] = useState("");
  const [issueKind, setIssueKind] = useState("");
  const [issueLimit, setIssueLimit] = useState(20);
  const [checked, setChecked] = useState<string[]>([]);
  const currentRead = useRef<{ active: boolean; paging: boolean } | undefined>(undefined);

  useEffect(() => {
    const request = { active: true, paging: false };
    currentRead.current = request;
    const options = { active: () => request.active, parallel: 1 };
    void runQueue<View | "events">(
      ["argoApplications", "events", ...kinds.slice(1)],
      () => !request.active,
      async (kind) => {
        if (kind === "events") {
          try {
            const page = await kubeNamespacePages(scope, namespaces, ipc.kubeArgoEvents, undefined, options);
            if (request.active) setEvents({ ...page, items: recentKubeEvents(page.items) });
          } catch (reason) {
            if (request.active) setEventError(String(reason));
          } finally {
            if (request.active) setLoadingEvents(false);
          }
          return;
        }
        let result: Load;
        try {
          const page = await kubeNamespacePages(
            scope,
            namespaces,
            (target, cursor) => ipc.kubeResources(target, kind, cursor),
            undefined,
            options,
          );
          result = { page };
        } catch (reason) {
          const message = String(reason);
          result = {
            message,
            unavailable: message
              .split("\n")
              .every((line) => /the server could not find the requested resource/i.test(line)),
          };
        }
        if (request.active) setPages((value) => ({ ...value, [kind]: result }));
      },
    );
    return () => {
      request.active = false;
    };
  }, []);

  async function moreEvents() {
    const request = currentRead.current;
    if (!events || !request?.active || request.paging) return;
    request.paging = true;
    setLoadingEvents(true);
    setEventError("");
    try {
      const next = await kubeNamespacePages(
        scope,
        namespaces,
        (target, cursor) => ipc.kubeArgoEvents(target, cursor ?? events.cursor),
        events.cursors,
        { active: () => request.active, parallel: 1 },
      );
      if (!request.active) return;
      const unique = new Map([...events.items, ...next.items].map((row) => [row.uid, row]));
      setEvents({
        ...next,
        items: recentKubeEvents([...unique.values()]),
        partial: [...new Set([...(events.partial ?? []), ...(next.partial ?? [])])],
      });
    } catch (reason) {
      if (request.active) setEventError(String(reason));
    } finally {
      request.paging = false;
      if (request.active) setLoadingEvents(false);
    }
  }

  const issues = useMemo(
    () =>
      issueKinds
        .flatMap((kind) =>
          items(pages[kind]).flatMap((row) => {
            const state = issueState(kind, row);
            return state ? [{ ...row, kind, state }] : [];
          }),
        )
        .sort(
          (a, b) =>
            Number(critical.has(b.state)) - Number(critical.has(a.state)) ||
            a.namespace.localeCompare(b.namespace) ||
            a.name.localeCompare(b.name),
        ),
    [pages],
  );
  const result = useKubeSearch(issues, query, searchMode, resourceSearchFields);
  const visible = result.rows.filter((row) => !issueKind || row.kind === issueKind);
  const selected = items(pages.argoApplications).filter((row) => checked.includes(row.uid));
  const pending = kinds.some((kind) => !pages[kind]);
  const problems = kinds.flatMap((kind) => {
    const result = pages[kind];
    const label = views[kind].label;
    return !result
      ? []
      : "page" in result
        ? [
            ...(result.page.partial ?? []).map((message) => `${label} · ${message}`),
            ...(result.page.limited ? [`${label} · 只统计已读取的资源，可打开列表继续分页。`] : []),
          ]
        : result.unavailable
          ? []
          : [`${label} · ${result.message}`];
  });

  return (
    <div className="@container space-y-3 px-4 py-3 text-xs">
      <section aria-label="Argo CD 状态概览" className="overflow-hidden rounded border border-edge">
        <div className="flex flex-wrap items-center gap-2 border-b border-edge bg-raised px-3 py-2">
          <h3 className="w-full text-xs font-semibold @min-[510px]:mr-auto @min-[510px]:w-auto">
            同步与发布状态
          </h3>
          <button
            type="button"
            className="kube-resource-link"
            disabled={disabled}
            onClick={() => onView("argoRepositories")}
          >
            仓库配置
          </button>
          <button
            type="button"
            className="kube-resource-link"
            disabled={disabled}
            onClick={() => onView("argoClusters")}
          >
            目标集群
          </button>
          <KubernetesArgoWeb scope={scope} disabled={disabled} />
        </div>
        <div className="grid gap-px bg-edge @min-[400px]:grid-cols-2 @min-[900px]:grid-cols-4">
          {kinds.map((kind) => {
            const rows = items(pages[kind]);
            const result = pages[kind];
            const counts = statuses[kind]
              .map((state) => {
                const count = rows.filter((row) => {
                  if (kind === "argoApplications")
                    return state === "Unknown"
                      ? row.columns.slice(0, 2).some((value) => !value || value === state)
                      : row.columns.slice(0, 2).includes(state);
                  return (row.columns[kind === "argoApplicationSets" ? 1 : 0] || "Unknown") === state;
                }).length;
                return { state, count };
              })
              .filter((stat) => stat.count);
            const healthy = rows.filter((row) =>
              kind === "argoApplications" ? row.columns[1] === "Healthy" : row.columns[0] === "Healthy",
            ).length;
            const total = result
              ? "page" in result
                ? `${rows.length} 项`
                : result.unavailable
                  ? "API 缺失"
                  : "读取失败"
              : "读取中…";
            return (
              <div key={kind} className="min-w-0 bg-panel px-3 py-2">
                <button
                  type="button"
                  className="flex w-full items-center gap-2 text-left"
                  disabled={disabled}
                  aria-label={views[kind].label}
                  aria-description={total}
                  onClick={() => onView(kind)}
                >
                  <span className="min-w-0 flex-1 truncate font-medium text-accent">{views[kind].label}</span>
                  <span className="tabular-nums text-weak">{total}</span>
                  <ChevronRight size={14} aria-hidden="true" className="shrink-0 text-weak" />
                </button>
                {!!counts.length && (
                  <div className="mt-1 flex flex-wrap gap-x-3 gap-y-1 tabular-nums">
                    {counts.map(({ state, count }) => (
                      <span
                        key={state}
                        className={
                          critical.has(state) ? "text-danger" : attention.has(state) ? "text-warn" : "text-ok"
                        }
                      >
                        {state} {count}
                      </span>
                    ))}
                  </div>
                )}
                {!!rows.length && (kind === "argoApplications" || kind === "argoRollouts") && (
                  <div aria-hidden="true" className="mt-2 h-1 overflow-hidden rounded bg-raised">
                    <div className="h-full bg-ok" style={{ width: `${(100 * healthy) / rows.length}%` }} />
                  </div>
                )}
              </div>
            );
          })}
        </div>
        {!!problems.length && (
          <details className="border-t border-edge px-3 py-2 text-warn">
            <summary className="cursor-pointer">资源读取不完整</summary>
            <ul className="space-y-1 pt-2">
              {problems.map((message, index) => (
                <li key={index} className="break-words">
                  {message}
                </li>
              ))}
            </ul>
          </details>
        )}
      </section>
      <section aria-label="Argo CD 待关注" className="overflow-hidden rounded border border-edge">
        <div className="flex flex-wrap items-center gap-2 border-b border-edge bg-raised px-3 py-2">
          <h3 className="mr-auto text-sm font-semibold">待关注资源</h3>
          <Select
            aria-label="待关注资源类型"
            value={issueKind}
            onValueChange={(value) => {
              setIssueKind(value);
              setIssueLimit(20);
            }}
            options={[
              { value: "", label: "全部类型" },
              ...issueKinds.map((kind) => ({ value: kind, label: views[kind].label })),
            ]}
          />
        </div>
        {!!selected.length && (
          <div className="flex flex-wrap items-center gap-2 border-b border-edge px-3 py-2">
            <span className="tabular-nums text-weak">
              已选 {selected.length} 个 Applications{selected.length === 20 && " · 已到本批上限"}
            </span>
            {argoBatchActions.map(({ action, label }) => (
              <button
                key={action}
                type="button"
                className="toolbar-button"
                disabled={disabled}
                onClick={() => onBatch(action, selected)}
              >
                {label}
              </button>
            ))}
            <button
              type="button"
              className="toolbar-button"
              disabled={disabled}
              onClick={() => setChecked([])}
            >
              取消选择
            </button>
          </div>
        )}
        <KubernetesSearchStatus busy={result.busy} error={result.error} />
        {visible.length ? (
          <ul className="divide-y divide-edge">
            {visible.slice(0, issueLimit).map((row) => {
              const message = row.details.find(
                ([key]) => key === "状态详情" || key === "发布消息" || key === "条件" || key === "同步消息",
              )?.[1];
              return (
                <li key={row.uid} className="flex items-start gap-2 px-3 py-2">
                  {row.kind === "argoApplications" && (
                    <input
                      type="checkbox"
                      aria-label={`选择 ${row.namespace}/${row.name}`}
                      className="mt-0.5 shrink-0"
                      checked={checked.includes(row.uid)}
                      disabled={
                        disabled ||
                        !row.resourceVersion ||
                        (checked.length === 20 && !checked.includes(row.uid))
                      }
                      onChange={() =>
                        setChecked((value) =>
                          value.includes(row.uid)
                            ? value.filter((uid) => uid !== row.uid)
                            : value.length < 20
                              ? [...value, row.uid]
                              : value,
                        )
                      }
                    />
                  )}
                  <div className="min-w-0 flex-1">
                    <button
                      type="button"
                      className="kube-resource-link break-all text-left"
                      disabled={disabled}
                      onClick={() =>
                        onOpen({
                          kind: views[row.kind].resource,
                          namespace: row.namespace,
                          name: row.name,
                          uid: row.uid,
                        })
                      }
                    >
                      {row.name}
                    </button>
                    <div className="break-words text-weak">
                      {views[row.kind].label} · {row.namespace}
                    </div>
                    {message && (
                      <p className="line-clamp-2 break-words text-weak" title={message}>
                        {message}
                      </p>
                    )}
                  </div>
                  <span className={critical.has(row.state) ? "shrink-0 text-danger" : "shrink-0 text-warn"}>
                    {row.state}
                  </span>
                </li>
              );
            })}
          </ul>
        ) : (
          <p className="px-3 py-2 text-weak">{pending ? "正在读取资源…" : "已读取的资源中没有匹配项。"}</p>
        )}
        {visible.length > issueLimit && (
          <button
            type="button"
            className="toolbar-button m-2"
            onClick={() => setIssueLimit((value) => value + 20)}
          >
            显示更多待关注资源
          </button>
        )}
      </section>
      <section aria-label="Argo CD 近期活动" className="overflow-hidden rounded border border-edge">
        <h3 className="border-b border-edge bg-raised px-3 py-2 text-sm font-semibold">近期活动</h3>
        {eventError && (
          <p role="alert" className="break-words px-3 py-2 text-warn">
            {eventError}
          </p>
        )}
        {loadingEvents && (
          <p role="status" className="px-3 py-2 text-weak">
            正在读取 Argo CD 事件…
          </p>
        )}
        {!!events?.partial?.length && (
          <details className="px-3 py-2 text-warn">
            <summary>部分命名空间的事件读取失败</summary>
            <ul>
              {events.partial.map((message) => (
                <li key={message} className="break-words">
                  {message}
                </li>
              ))}
            </ul>
          </details>
        )}
        {events && (
          <>
            <KubernetesResourceTable
              kind="events"
              page={events}
              query={query}
              searchMode={searchMode}
              selected={selectedEvent}
              showNamespace={!scope.namespace || !!namespaces.length}
              drawerMount={drawerMount}
              onSelect={selectEvent}
              renderDetail={(row) =>
                row.related && (
                  <button
                    type="button"
                    className="kube-resource-link mt-2"
                    disabled={disabled}
                    onClick={() =>
                      onOpen({
                        ...row.related!,
                        kind: row.related!.kind === "Application" ? "ArgoApplication" : row.related!.kind,
                      })
                    }
                  >
                    打开 {row.related.kind}/{row.related.name}
                  </button>
                )
              }
            />
            {(events.cursor || Object.keys(events.cursors ?? {}).length > 0) && (
              <button
                type="button"
                className="toolbar-button m-2"
                disabled={loadingEvents || disabled}
                onClick={() => void moreEvents()}
              >
                继续读取事件
              </button>
            )}
          </>
        )}
      </section>
    </div>
  );
}
