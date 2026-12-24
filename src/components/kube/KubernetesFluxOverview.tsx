import { useEffect, useRef, useState } from "react";
import { Activity, ChevronRight } from "lucide-react";
import { runQueue } from "../../lib/batch";
import { tr, useI18nStore } from "../../lib/i18n";
import { ipc } from "../../lib/ipc";
import {
  kubeFluxImageViews,
  kubeFluxNotificationViews,
  kubeFluxSourceViews,
  kubeFluxViews,
  kubeNamespacePages,
  recentKubeEvents,
  type KubeFluxBatchAction,
  type KubeFluxBatchTarget,
  type KubeFluxResourceKind,
  type KubeFluxState,
  type KubePage,
  type KubeResourceKind,
  type KubeResourceLink,
  type KubeResourceRow,
  type KubeScope,
} from "../../lib/kube";
import { resourceSearchFields, useKubeSearch, type KubeSearchMode } from "../../lib/kubeResourceSearch";
import { Select } from "../Select";
import { KubernetesResourceTable, kubeResourceViews } from "./KubernetesResourceTable";
import { KubernetesControllerBatch, type ControllerBatchRow } from "./KubernetesControllerBatch";
import { fluxActionModes } from "./KubernetesObjectActions";
import { KubernetesSearchStatus } from "./KubernetesResourceSearch";

const views = Object.values(kubeFluxViews);
type FluxView = KubeFluxResourceKind;
const groupViews: { name: string; kinds: FluxView[] }[] = [
  { name: "Kustomizations", kinds: ["fluxKustomizations"] },
  { name: "HelmReleases", kinds: ["fluxHelmReleases"] },
  { name: "来源", kinds: Object.values(kubeFluxSourceViews) },
  { name: "镜像自动化", kinds: Object.values(kubeFluxImageViews) },
  { name: "通知", kinds: Object.values(kubeFluxNotificationViews) },
];
const objectKinds = Object.fromEntries(
  Object.entries(kubeFluxViews).map(([kind, view]) => [view, kind]),
) as Record<FluxView, string>;
const reportsHealth = (kind: FluxView) => kind !== "fluxAlerts" && kind !== "fluxProviders";
const states: Record<KubeFluxState, string> = {
  Ready: "就绪",
  Failed: "失败",
  Drifted: "有漂移",
  Suspended: "已暂停",
  Reconciling: "调和中",
  Pending: "等待状态",
};
const attentionStates = ["Failed", "Drifted", "Suspended", "Reconciling", "Pending"] as const;
const summaryStyle = "rounded border border-edge bg-panel px-3 py-2";
const eventFields = (event: KubeResourceRow) => [
  ...resourceSearchFields(event),
  event.related?.kind ?? "",
  event.related?.name ?? "",
];

export function KubernetesFluxOverview({
  scope,
  namespaces,
  query,
  searchMode,
  refresh,
  disabled,
  drawerMount,
  onView,
  onOpen,
}: {
  scope: KubeScope;
  namespaces: string[];
  query: string;
  searchMode: KubeSearchMode;
  refresh: number;
  disabled: boolean;
  drawerMount: HTMLElement | null;
  onView: (kind: KubeResourceKind) => void;
  onOpen: (link: KubeResourceLink) => void;
}) {
  const [pages, setPages] = useState<
    Partial<Record<FluxView, { page: KubePage<KubeResourceRow> } | { error: string }>>
  >({});
  const en = useI18nStore((state) => state.locale) === "en";
  const [batchRefresh, setBatchRefresh] = useState(0);
  const [events, setEvents] = useState<KubePage<KubeResourceRow>>();
  const [eventError, setEventError] = useState("");
  const [loadingEvents, setLoadingEvents] = useState(true);
  const [status, setStatus] = useState("");
  const [eventKind, setEventKind] = useState("");
  const [warningOnly, setWarningOnly] = useState(false);
  const [selectedEvent, setSelectedEvent] = useState("");
  const [issueLimit, setIssueLimit] = useState(20);
  const eventRead = useRef({ pending: false });
  const { context, profile, namespace, connectionId } = scope;
  useEffect(() => {
    let active = true;
    setPages({});
    setEvents(undefined);
    setEventError("");
    setLoadingEvents(true);
    setIssueLimit(20);
    const read = { pending: false };
    eventRead.current = read;
    void runQueue<FluxView | "events">(
      ["events", ...views],
      () => !active,
      async (kind) => {
        try {
          const options = { active: () => active, parallel: 1 };
          if (kind === "events") {
            const page = await kubeNamespacePages(scope, namespaces, ipc.kubeFluxEvents, undefined, options);
            if (active) setEvents({ ...page, items: recentKubeEvents(page.items) });
          } else {
            const page = await kubeNamespacePages(
              scope,
              namespaces,
              async (target, cursor) => {
                try {
                  return await ipc.kubeResources(target, kind, cursor);
                } catch (reason) {
                  if (/the server could not find the requested resource/i.test(String(reason)))
                    return { items: [], limited: false };
                  throw reason;
                }
              },
              undefined,
              options,
            );
            if (active) setPages((value) => ({ ...value, [kind]: { page } }));
          }
        } catch (reason) {
          if (!active) return;
          if (kind === "events") setEventError(String(reason));
          else setPages((value) => ({ ...value, [kind]: { error: String(reason) } }));
        } finally {
          if (active && kind === "events") setLoadingEvents(false);
        }
      },
    );
    return () => {
      active = false;
      if (eventRead.current === read) eventRead.current = { pending: false };
    };
  }, [context, profile, namespace, connectionId, refresh, batchRefresh, namespaces]);

  async function loadMoreEvents() {
    const read = eventRead.current;
    if (
      !events ||
      loadingEvents ||
      read.pending ||
      (!events.cursor && !Object.keys(events.cursors ?? {}).length)
    )
      return;
    read.pending = true;
    setLoadingEvents(true);
    setEventError("");
    try {
      const next = await kubeNamespacePages(
        scope,
        namespaces,
        (target, cursor) => ipc.kubeFluxEvents(target, cursor ?? events.cursor),
        events.cursors,
        { active: () => eventRead.current === read, parallel: 1 },
      );
      if (eventRead.current !== read) return;
      const unique = new Map([...events.items, ...next.items].map((row) => [row.uid, row]));
      const partial = [...(events.partial ?? []), ...(next.partial ?? [])];
      setEvents({ ...next, items: recentKubeEvents([...unique.values()]), partial: [...new Set(partial)] });
    } catch (reason) {
      if (eventRead.current === read) setEventError(String(reason));
    } finally {
      read.pending = false;
      if (eventRead.current === read) setLoadingEvents(false);
    }
  }

  const eventResult = useKubeSearch(events?.items, query, searchMode, eventFields);
  const visibleEvents = eventResult.rows.filter(
    (event) => (!warningOnly || event.attention) && (!eventKind || event.related?.kind === eventKind),
  );
  const rows = views.flatMap((kind) => {
    const result = pages[kind];
    return result && "page" in result ? result.page.items.map((row) => ({ ...row, kind })) : [];
  });
  const candidates: ControllerBatchRow<KubeFluxBatchTarget, KubeFluxBatchAction>[] = rows.flatMap((row) => {
    const modes = fluxActionModes(row.kind, row);
    if (!modes.length) return [];
    const actions: KubeFluxBatchAction[] = [];
    if (modes.includes("fluxReconcile")) actions.push("reconcile");
    if (modes.includes("fluxSuspend")) actions.push("suspend");
    if (modes.includes("fluxResume")) actions.push("resume");
    return [
      {
        target: {
          kind: row.kind,
          name: row.name,
          uid: row.uid,
          namespace: row.namespace,
          version: row.resourceVersion ?? "",
        },
        kindLabel: objectKinds[row.kind],
        status: row.fluxState ?? "—",
        paused: actions.includes("resume"),
        failed: row.fluxState === "Failed" || row.fluxState === "Drifted",
        actions,
      },
    ];
  });
  const errors = views.flatMap((kind) => {
    const result = pages[kind];
    if (!result) return [];
    if ("error" in result) return [{ kind, detail: result.error }];
    const issues = result.page.partial ?? [];
    return [
      ...issues.map((detail) => ({ kind, detail })),
      ...(result.page.limited ? [{ kind, detail: "资源数量超过当前读取上限，可打开列表继续分页。" }] : []),
    ];
  });
  const incomplete = !!errors.length;
  const loaded = Object.keys(pages).length === views.length;
  const failures = rows.filter((row) => row.fluxState === "Failed" || row.fluxState === "Drifted").length;
  const suspended = rows.filter((row) => row.fluxState === "Suspended").length;
  const needsAttention = rows.filter((row) => row.fluxState && row.fluxState !== "Ready");
  const issues = needsAttention
    .filter((row) => !status || row.fluxState === status)
    .sort(
      (a, b) =>
        attentionStates.indexOf(a.fluxState as (typeof attentionStates)[number]) -
          attentionStates.indexOf(b.fluxState as (typeof attentionStates)[number]) ||
        a.namespace.localeCompare(b.namespace) ||
        a.name.localeCompare(b.name),
    );
  const message = !loaded
    ? "正在读取 Flux 状态"
    : failures
      ? `${failures} 项失败或漂移`
      : incomplete
        ? "Flux 状态读取不完整"
        : !rows.length
          ? "当前范围没有 Flux 资源"
          : needsAttention.length
            ? "部分资源待关注"
            : rows.some((row) => reportsHealth(row.kind))
              ? "调和资源均已就绪"
              : "已读取 Flux 通知配置";
  const partialEvents = events?.partial ?? [];

  return (
    <div className="@container space-y-3 px-4 py-3 text-xs">
      <section aria-label="Flux 调和概览" className="overflow-hidden rounded border border-edge">
        <div className="flex flex-wrap items-center gap-x-3 gap-y-1 border-b border-edge bg-raised px-3 py-2.5">
          <Activity
            size={16}
            aria-hidden="true"
            className={
              failures || incomplete ? "text-warn" : loaded && rows.length ? "text-accent" : "text-weak"
            }
          />
          <h3 className="text-xs font-semibold" aria-live="polite">
            {message}
          </h3>
          {loaded && rows.length > 0 && (
            <span className="text-weak">
              {rows.length} 项已读取 · {suspended} 项暂停
            </span>
          )}
        </div>
        <div className="grid gap-2 p-3 @min-[530px]:grid-cols-2 @min-[810px]:grid-cols-3">
          {groupViews.map(({ name, kinds }) => {
            const group = rows.filter((row) => kinds.includes(row.kind));
            const ready = group.filter((row) => row.fluxState === "Ready").length;
            const healthTotal = group.filter((row) => reportsHealth(row.kind)).length;
            const configurations = group.length - healthTotal;
            const partial = kinds.some((kind) => errors.some((error) => error.kind === kind));
            const pending = kinds.some((kind) => !pages[kind]);
            const counts = (
              <span className="tabular-nums text-weak">
                {pending
                  ? "读取中…"
                  : [
                      healthTotal || !configurations ? `${ready} / ${healthTotal} 就绪` : "",
                      configurations ? `${configurations} 项配置` : "",
                      partial ? "部分" : "",
                    ]
                      .filter(Boolean)
                      .join(" · ")}
              </span>
            );
            return (
              <div className={summaryStyle} key={name}>
                {kinds.length === 1 ? (
                  <button
                    type="button"
                    className="flex w-full flex-wrap items-center gap-2 text-left"
                    onClick={() => onView(kinds[0])}
                  >
                    <strong className="text-accent">{name}</strong>
                    <span className="ml-auto whitespace-nowrap">{counts}</span>
                    <ChevronRight size={14} aria-hidden="true" />
                  </button>
                ) : (
                  <details>
                    <summary className="cursor-pointer">
                      <strong>{name}</strong> <span className="ml-1">{counts}</span>
                    </summary>
                    <div className="mt-2 flex flex-wrap gap-x-3 gap-y-1">
                      {kinds.map((kind) => (
                        <button
                          type="button"
                          key={kind}
                          className="kube-resource-link"
                          onClick={() => onView(kind)}
                        >
                          {kubeResourceViews[kind].label}
                        </button>
                      ))}
                    </div>
                  </details>
                )}
                <div aria-hidden="true" className="mt-2 h-1 overflow-hidden rounded bg-raised">
                  <span
                    className="block h-full bg-ok"
                    style={{ width: healthTotal ? `${(100 * ready) / healthTotal}%` : "0%" }}
                  />
                </div>
              </div>
            );
          })}
        </div>
        {incomplete && (
          <details className="border-t border-edge px-3 py-2 text-warn">
            <summary className="cursor-pointer">部分资源读取不完整</summary>
            <ul className="mt-2 space-y-1">
              {errors.map(({ kind, detail }, i) => (
                <li key={`${kind}/${i}`} className="break-words">
                  {kubeResourceViews[kind].label} · {detail}
                </li>
              ))}
            </ul>
          </details>
        )}
      </section>
      <KubernetesControllerBatch
        key={JSON.stringify([context, profile, connectionId, namespace, namespaces, refresh, batchRefresh])}
        controller="Flux"
        title={tr(en, "kube.flux.batch")}
        scope={{ ...scope, namespace: namespaces.length > 1 ? "" : namespace }}
        candidates={candidates}
        actions={[
          { value: "reconcile", label: tr(en, "kube.flux.reconcile") },
          { value: "suspend", label: tr(en, "kube.flux.suspend") },
          { value: "resume", label: tr(en, "kube.flux.resume") },
        ]}
        en={en}
        disabled={disabled}
        onRefresh={() => setBatchRefresh((value) => value + 1)}
        prepare={ipc.kubeFluxBatchPrepare}
        commit={ipc.kubeFluxBatchCommit}
      />
      <section aria-label="Flux 待关注资源" className="overflow-hidden rounded border border-edge">
        <div className="flex flex-wrap items-center gap-2 border-b border-edge bg-raised px-3 py-2">
          <h3 className="mr-auto text-sm font-semibold">待关注资源</h3>
          <Select
            aria-label="按调和状态筛选"
            value={status}
            onValueChange={(value) => {
              setStatus(value);
              setIssueLimit(20);
            }}
            options={[
              { value: "", label: "全部待关注" },
              ...attentionStates.map((value) => ({ value, label: states[value] })),
            ]}
          />
        </div>
        {issues.length ? (
          <ul className="divide-y divide-edge">
            {issues.slice(0, issueLimit).map((row) => (
              <li
                key={row.uid}
                className="grid gap-1 px-3 py-2 @min-[620px]:grid-cols-[minmax(12rem,1fr)_minmax(0,2fr)] @min-[620px]:gap-4"
              >
                <div className="min-w-0">
                  <button
                    type="button"
                    className="kube-resource-link break-all text-left"
                    onClick={() =>
                      onOpen({
                        kind: objectKinds[row.kind],
                        namespace: row.namespace,
                        name: row.name,
                        uid: row.uid,
                      })
                    }
                  >
                    {row.name}
                  </button>
                  <p className="break-words text-weak">
                    {objectKinds[row.kind]} · {row.namespace}
                  </p>
                </div>
                <div className="min-w-0">
                  <span
                    className={
                      row.fluxState === "Failed" || row.fluxState === "Drifted"
                        ? "font-medium text-warn"
                        : "font-medium"
                    }
                  >
                    {states[row.fluxState!]}
                  </span>
                  <p
                    className="line-clamp-2 break-words text-weak"
                    title={row.details.find(([label]) => label === "状态详情")?.[1]}
                  >
                    {row.details.find(([label]) => label === "状态详情")?.[1]}
                  </p>
                </div>
              </li>
            ))}
          </ul>
        ) : (
          <p className="px-3 py-2 text-weak">{loaded ? "当前已读取的资源中没有匹配项。" : "正在读取资源…"}</p>
        )}
        {issues.length > issueLimit && (
          <button
            type="button"
            className="toolbar-button m-2"
            onClick={() => setIssueLimit((value) => value + 20)}
          >
            显示更多待关注资源
          </button>
        )}
      </section>
      <section aria-label="Flux 近期活动" className="overflow-hidden rounded border border-edge">
        <div className="flex flex-wrap items-center gap-x-4 gap-y-2 border-b border-edge bg-raised px-3 py-2">
          <h3 className="mr-auto text-sm font-semibold">近期活动</h3>
          <Select
            aria-label="按 Flux 对象类型筛选"
            value={eventKind}
            onValueChange={setEventKind}
            options={[
              { value: "", label: "全部对象类型" },
              ...views.map((kind) => ({ value: objectKinds[kind], label: objectKinds[kind] })),
            ]}
          />
          <label className="flex items-center gap-2 text-weak">
            <input type="checkbox" checked={warningOnly} onChange={(e) => setWarningOnly(e.target.checked)} />
            只看 Flux 告警
          </label>
        </div>
        {eventError && (
          <p role="alert" className="break-words px-3 py-2 text-warn">
            {eventError}
          </p>
        )}
        {partialEvents.length > 0 && (
          <details className="px-3 py-2 text-warn">
            <summary>部分命名空间的事件读取失败</summary>
            <ul>
              {partialEvents.map((error) => (
                <li key={error} className="break-words">
                  {error}
                </li>
              ))}
            </ul>
          </details>
        )}
        {loadingEvents && (
          <p role="status" className="px-3 py-2 text-weak">
            正在读取近期活动…
          </p>
        )}
        {events?.limited && (
          <p className="px-3 py-2 text-warn">当前显示已读取的事件。分页结果合并后按时间排序。</p>
        )}
        {events && (
          <>
            <KubernetesSearchStatus busy={eventResult.busy} error={eventResult.error} />
            <KubernetesResourceTable
              kind="events"
              page={{ ...events, items: visibleEvents, limited: false }}
              query=""
              searchMode={searchMode}
              selected={selectedEvent}
              showNamespace={!namespace || !!namespaces.length}
              drawerMount={drawerMount}
              onSelect={setSelectedEvent}
              renderDetail={(row) =>
                row.related && (
                  <button
                    type="button"
                    className="kube-resource-link mt-2"
                    onClick={() => onOpen(row.related!)}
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
                disabled={loadingEvents}
                onClick={() => void loadMoreEvents()}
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
