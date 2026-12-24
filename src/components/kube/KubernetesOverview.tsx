import { useI18n } from "../../lib/i18n";
import { useState } from "react";
import { ArrowUpRight, Bell, CheckCircle2, CircleAlert, Sparkles } from "lucide-react";
import {
  kubeEventSummary,
  recentKubeEvents,
  podStats,
  type KubeDeployment,
  type KubePage,
  type KubeScope,
  type KubePod,
  type KubeResourceLink,
  type KubeResourceRow,
} from "../../lib/kube";
import { KubeResourceName } from "./KubernetesDataTable";
import { podAge } from "./KubernetesPodDetails";
import { askAi } from "../../lib/agent/askAi";

export type WorkloadView = "pods" | "deployments";
type Snapshot<T> = PromiseSettledResult<KubePage<T>>;
export interface KubeOverview {
  pods: Snapshot<KubePod>;
  deployments: Snapshot<KubeDeployment>;
  events?: Snapshot<KubeResourceRow>;
  time: string;
}

export function deploymentNeedsAttention(deployment: KubeDeployment) {
  return deployment.status !== "ready" && deployment.status !== "scaledDown";
}

function WorkloadSummary({
  label,
  primary,
  secondary,
  total,
  onOpen,
}: {
  label: string;
  primary: { value: number; label: string };
  secondary: { value: number; label: string };
  total: number;
  onOpen: () => void;
}) {
  const { t } = useI18n();
  const ready = total ? (primary.value / total) * 100 : 0;
  const neutral = ready + (total ? (secondary.value / total) * 100 : 0);
  return (
    <div className="min-w-0 px-4 py-2.5">
      <div className="flex items-center justify-between gap-2 text-xs">
        <button
          type="button"
          className="flex items-center gap-1.5 font-medium hover:text-accent"
          onClick={onOpen}
        >
          {label}
          <ArrowUpRight size={12} aria-hidden="true" />
        </button>
        <span className="font-mono text-weak tabular-nums" title={t("kube.overview.loaded")}>
          {total}
        </span>
      </div>
      <div
        className="my-2 h-1.5 rounded-sm"
        aria-hidden="true"
        style={{
          background: `linear-gradient(to right, var(--color-ok) ${ready}%, var(--color-accent) ${ready}% ${neutral}%, var(--color-${total ? "warn" : "raised"}) ${neutral}%)`,
        }}
      />
      <dl className="flex flex-wrap gap-x-3 gap-y-1 text-[11px] text-weak">
        {[
          { ...primary, color: "bg-ok" },
          { ...secondary, color: "bg-accent" },
          {
            label: t("kube.overview.notReady"),
            value: total - primary.value - secondary.value,
            color: "bg-warn",
          },
        ].map((item) => (
          <div key={item.label} className="flex items-center gap-1">
            <dt className="flex items-center gap-1">
              <i className={`size-1.5 shrink-0 rounded-full ${item.color}`} aria-hidden="true" />
              {item.label}
            </dt>
            <dd className="font-mono tabular-nums">{item.value}</dd>
          </div>
        ))}
      </dl>
    </div>
  );
}

interface OverviewRow {
  id: string;
  severity: "critical" | "warning" | "normal";
  kind: string;
  name: string;
  objectLabel: string;
  namespace: string;
  message: string;
  age?: string;
  count?: string;
  onOpen?: () => void;
  onDiagnose?: () => void;
}

function eventRow(
  event: KubeResourceRow,
  onLink?: (link: KubeResourceLink) => void,
  onEvents?: () => void,
): OverviewRow {
  const detail = (key: string) => event.details.find(([label]) => label === key)?.[1];
  const { related, columns } = event;
  // 事件名包含事件自身的后缀。优先使用关联对象，兼容旧版返回的“对象”字段。
  const objectLabel =
    (related?.name && (related.kind ? `${related.kind}/${related.name}` : related.name)) ||
    detail("关联资源") ||
    detail("对象") ||
    event.name;
  const age = podAge(columns[2]);
  return {
    id: `ev:${event.uid}`,
    severity: event.attention || columns[0] === "Warning" ? "warning" : "normal",
    kind: columns[1] || columns[0],
    name: related?.name || objectLabel.split("/").pop() || objectLabel,
    objectLabel,
    namespace: related?.namespace || event.namespace,
    message: detail("消息") || "",
    age: age === "—" ? columns[2] || age : age,
    count: detail("次数"),
    onOpen: related && onLink ? () => onLink(related) : onEvents,
  };
}

function OverviewTable({
  rows,
  showNamespace,
  view,
}: {
  rows: OverviewRow[];
  showNamespace: boolean;
  view: "events" | "workloads";
}) {
  const { t } = useI18n();
  const events = view === "events";
  return (
    <div className="overflow-x-auto">
      <table
        className={`w-full table-fixed border-collapse text-left text-xs whitespace-nowrap ${showNamespace ? "min-w-[680px]" : "min-w-[550px]"}`}
      >
        <colgroup>
          <col className="w-[16%]" />
          <col className={showNamespace ? "w-[29%]" : "w-[34%]"} />
          {showNamespace && <col className="w-[14%]" />}
          <col />
          <col className="w-[72px]" />
          <col className="w-14" />
        </colgroup>
        <thead className="border-b border-edge bg-sidebar text-[11px] text-weak [&_th]:h-7 [&_th]:px-2 [&_th]:font-medium [&_th:first-child]:pl-4 [&_th:last-child]:pr-4">
          <tr>
            <th scope="col">{t(events ? "kube.issues.reason" : "kube.issues.colKind")}</th>
            <th scope="col">{t("kube.issues.colObject")}</th>
            {showNamespace && <th scope="col">{t("kube.multi.colNamespace")}</th>}
            <th scope="col">{t(events ? "kube.issues.summary" : "kube.issues.colMessage")}</th>
            <th scope="col" className="text-right">
              {t(events ? "kube.issues.count" : "kube.issues.colSeverity")}
            </th>
            <th scope="col" className="text-right">
              {events ? t("kube.issues.colAge") : <span className="inline-block w-6 text-center">AI</span>}
            </th>
          </tr>
        </thead>
        <tbody className="divide-y divide-edge [&_td]:h-[34px] [&_td]:px-2 [&_td:first-child]:pl-4 [&_td:last-child]:pr-4">
          {rows.map((row) => (
            <tr key={row.id} className="hover:bg-raised">
              <td
                title={row.kind}
                aria-label={
                  events && row.severity === "warning"
                    ? `${t("kube.issues.warning")} · ${row.kind}`
                    : undefined
                }
                className={`truncate font-mono text-[11px] ${events && row.severity === "warning" ? "text-warn" : "text-neutral-300"}`}
              >
                {row.kind}
              </td>
              <td>
                <div
                  className="flex min-w-0 font-mono"
                  title={[row.objectLabel, row.namespace].filter(Boolean).join(" · ")}
                >
                  {row.onOpen ? (
                    <button
                      type="button"
                      aria-label={
                        events
                          ? row.objectLabel
                          : [row.name, row.namespace, row.message].filter(Boolean).join(" · ")
                      }
                      onClick={row.onOpen}
                      className="flex min-w-0 overflow-hidden text-left text-accent hover:underline"
                    >
                      <KubeResourceName name={row.name} />
                    </button>
                  ) : (
                    <KubeResourceName name={row.name} />
                  )}
                </div>
              </td>
              {showNamespace && (
                <td className="truncate text-weak" title={row.namespace}>
                  {row.namespace || "—"}
                </td>
              )}
              <td
                className="truncate text-neutral-300"
                title={row.message}
                aria-label={row.message || undefined}
              >
                {(events ? kubeEventSummary(row.message) : row.message) || "—"}
              </td>
              {events ? (
                <>
                  <td
                    title={row.count}
                    className="truncate text-right font-mono text-[11px] text-weak tabular-nums"
                  >
                    {row.count || "—"}
                  </td>
                  <td
                    className="truncate text-right font-mono text-[11px] text-weak tabular-nums"
                    title={row.age}
                  >
                    {row.age}
                  </td>
                </>
              ) : (
                <>
                  <td className="text-right">
                    <span
                      className={`text-[11px] font-medium ${row.severity === "critical" ? "text-danger" : "text-warn"}`}
                    >
                      {t(row.severity === "critical" ? "kube.issues.critical" : "kube.issues.warning")}
                    </span>
                  </td>
                  <td className="text-right">
                    <button
                      type="button"
                      className="ui-icon-btn align-middle"
                      title={t("kube.overview.aiDiagnose")}
                      aria-label={`${t("kube.overview.aiDiagnose")} ${row.name}`}
                      onClick={row.onDiagnose}
                    >
                      <Sparkles size={12} aria-hidden="true" />
                    </button>
                  </td>
                </>
              )}
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}

export function KubernetesOverview({
  data,
  clusterName,
  scope,
  onView,
  onLink,
  onEvents,
}: {
  data: KubeOverview;
  clusterName?: string;
  scope?: KubeScope;
  onView: (view: WorkloadView, uid?: string) => void;
  onLink?: (link: KubeResourceLink) => void;
  onEvents?: () => void;
}) {
  const { t } = useI18n();
  const [warningOnly, setWarningOnly] = useState(true);
  const pods = data.pods.status === "fulfilled" ? data.pods.value : undefined;
  const deployments = data.deployments.status === "fulfilled" ? data.deployments.value : undefined;
  const eventsPage =
    data.events?.status === "fulfilled" && Array.isArray(data.events.value?.items)
      ? data.events.value
      : undefined;
  const orderedEvents = eventsPage ? recentKubeEvents(eventsPage.items) : [];
  const warningEvents = orderedEvents.filter((item) => item.attention || item.columns[0] === "Warning");
  const recentEvents = (warningOnly ? warningEvents : orderedEvents)
    .slice(0, 15)
    .map((event) => eventRow(event, onLink, onEvents));
  const podRows = pods?.items ?? [];
  const deploymentRows = deployments?.items ?? [];
  const podHealth = podRows.map((pod) => ({ pod, stats: podStats(pod) }));
  const podReady = podHealth.filter(({ stats }) => stats.running).length;
  const podCompleted = podRows.filter((pod) => pod.phase === "Succeeded").length;
  const deploymentReady = deploymentRows.filter((row) => row.status === "ready").length;
  const deploymentScaledDown = deploymentRows.filter((row) => row.status === "scaledDown").length;
  const attention = [
    ...deploymentRows.filter(deploymentNeedsAttention).map((row) => ({
      severity: row.status === "failed" ? ("critical" as const) : ("warning" as const),
      view: "deployments" as const,
      uid: row.uid,
      name: row.name,
      namespace: row.namespace,
      detail:
        row.reason ||
        (row.status === "paused"
          ? t("kube.overview.paused")
          : row.status === "terminating"
            ? t("kube.overview.terminating")
            : t("kube.overview.readyReplicas", { ready: row.ready, desired: row.desired })),
    })),
    ...podHealth
      .filter(({ stats }) => stats.attention)
      .map(({ pod, stats }) => {
        return {
          severity: stats.severity,
          view: "pods" as const,
          uid: pod.uid,
          name: pod.name,
          namespace: pod.namespace,
          detail:
            stats.reason ||
            (stats.running && stats.highRestarts
              ? t("kube.overview.restartsCount", { count: stats.restarts })
              : t("kube.overview.phaseReady", {
                  phase: pod.phase || t("kube.overview.phasePending"),
                  ready: stats.ready,
                  total: stats.total,
                })),
        };
      }),
  ].sort((a, b) => Number(b.severity === "critical") - Number(a.severity === "critical"));
  function diagnoseWorkload(item: (typeof attention)[number]) {
    askAi({
      kubeScope: scope && { ...scope, namespace: item.namespace || scope.namespace },
      sessionMode: "new",
      prompt: `请排查 Kubernetes${clusterName ? ` 集群「${clusterName}」` : ""} 命名空间 ${item.namespace || "default"} 中的异常 ${item.view === "pods" ? "Pod" : "Deployment"}「${item.name}」（当前状态：${item.detail}）。请并行执行 describe、近期 Warning 事件与容器日志（含 --previous）检查，定位根因并给出安全修复建议。`,
    });
  }
  const workloads: OverviewRow[] = attention.slice(0, 20).map((item) => ({
    id: `att:${item.view}:${item.uid}`,
    severity: item.severity,
    kind: item.view === "deployments" ? "Deployment" : "Pod",
    name: item.name,
    objectLabel: item.name,
    namespace: item.namespace,
    message: item.detail,
    onOpen: () => onView(item.view, item.uid),
    onDiagnose: () => diagnoseWorkload(item),
  }));
  // 事件只在近期事件表展示一次。统计按全部已读数据计算，诊断沿用前 8 条样本。
  const issueCount = attention.length + warningEvents.length;
  const showNamespace = [...workloads, ...recentEvents].some(
    (row) => row.namespace && row.namespace !== scope?.namespace,
  );
  function diagnoseIssues() {
    if (!scope) return;
    const sample = [
      ...workloads.slice(0, 8),
      ...warningEvents.slice(0, Math.max(0, 8 - workloads.length)).map((event) => eventRow(event)),
    ];
    const details = sample
      .map(
        (item) =>
          `- [${item.kind}] ${item.namespace ? `${item.namespace}/` : ""}${item.name}: ${item.message}`,
      )
      .join("\n");
    askAi({
      prompt: `排查集群 ${clusterName || scope.context} 当前 ${issueCount} 条 Cluster Issues，总结最高优先级根因并给出修复命令：\n${details}`,
      kubeScope: scope,
    });
  }

  const partial = [...(pods?.partial ?? []), ...(deployments?.partial ?? [])];
  const incomplete = !pods || !deployments || pods.limited || deployments.limited || partial.length > 0;
  // 工作负载可读不代表事件也可读，避免在事件缺失时显示绿色的无告警结论。
  const issuesIncomplete =
    incomplete || !eventsPage || eventsPage.limited || Boolean(eventsPage.partial?.length);
  return (
    <section aria-label={t("kube.overview.workloadsStatus")} className="border-b border-edge">
      <div className="flex flex-wrap items-baseline justify-between gap-x-3 gap-y-1 border-b border-edge px-4 py-2.5">
        <h3 className="text-xs font-medium">{t("kube.overview.workloadsStatus")}</h3>
        <time className="font-mono text-[11px] text-weak">{t("kube.lastRefresh", { time: data.time })}</time>
      </div>
      {!pods && !deployments && (
        <section
          aria-label={t("kube.overview.workloadsFailed")}
          className="border-b border-edge px-4 py-5 text-xs"
        >
          <h4 className="flex items-center gap-2 font-medium text-warn">
            <CircleAlert size={15} aria-hidden="true" />
            {t("kube.overview.workloadsFailed")}
          </h4>
          <p className="mt-2 text-weak">{t("kube.overview.workloadsFailedHint")}</p>
          <details className="mt-2 text-weak">
            <summary className="cursor-pointer">{t("kube.overview.viewErrorDetails")}</summary>
            {Array.from(
              new Set(
                [data.pods, data.deployments].flatMap((result) =>
                  result.status === "rejected" ? [String(result.reason)] : [],
                ),
              ),
            ).map((error) => (
              <p key={error} className="mt-1 break-words select-text">
                {error}
              </p>
            ))}
          </details>
        </section>
      )}
      {(pods || deployments) && (
        <>
          <div className="grid grid-cols-1 divide-y divide-edge border-b border-edge bg-panel sm:grid-cols-2 sm:divide-x sm:divide-y-0">
            {pods ? (
              <WorkloadSummary
                label="Pods"
                total={podRows.length}
                primary={{ value: podReady, label: t("kube.overview.runningReady") }}
                secondary={{ value: podCompleted, label: t("kube.overview.completed") }}
                onOpen={() => onView("pods")}
              />
            ) : (
              <div className="min-w-0 p-4">
                <h4 className="text-xs font-medium">Pods</h4>
                <p role="status" className="mt-3 break-words text-xs text-warn">
                  {data.pods.status === "rejected" && String(data.pods.reason)}
                </p>
              </div>
            )}
            {deployments ? (
              <WorkloadSummary
                label="Deployments"
                total={deploymentRows.length}
                primary={{ value: deploymentReady, label: t("kube.overview.ready") }}
                secondary={{ value: deploymentScaledDown, label: t("kube.overview.scaledDown") }}
                onOpen={() => onView("deployments")}
              />
            ) : (
              <div className="min-w-0 p-4">
                <h4 className="text-xs font-medium">Deployments</h4>
                <p role="status" className="mt-3 break-words text-xs text-warn">
                  {data.deployments.status === "rejected" && String(data.deployments.reason)}
                </p>
              </div>
            )}
          </div>
          {(pods?.limited || deployments?.limited) && (
            <p role="status" className="border-b border-edge px-4 py-2 text-xs text-warn">
              {t("kube.overview.limitedNotice")}
            </p>
          )}
          {partial.length > 0 && (
            <details className="border-b border-edge px-4 py-2 text-xs text-warn">
              <summary className="cursor-pointer">{t("kube.overview.partialNsFailed")}</summary>
              <ul className="mt-1 space-y-1">
                {Array.from(new Set(partial)).map((error) => (
                  <li key={error} className="break-words select-text">
                    {error}
                  </li>
                ))}
              </ul>
            </details>
          )}
          {!attention.length && incomplete && (
            <p role="status" className="px-4 py-3 text-xs text-warn">
              {t("kube.overview.noAttentionPartial")}
            </p>
          )}
          <section aria-label={t("kube.issues.title")} className="border-t border-edge">
            <div className="flex items-center justify-between gap-2 border-b border-edge bg-panel px-4 py-2 text-xs">
              <div className="flex items-center gap-2 font-medium text-neutral-100">
                <CircleAlert
                  size={13}
                  className={issueCount > 0 ? "text-warn" : issuesIncomplete ? "text-weak" : "text-ok"}
                  aria-hidden="true"
                />
                <span>{t("kube.issues.title")}</span>
                <span className="rounded bg-bg px-1.5 py-0.5 font-mono text-[10px] text-weak">
                  {issueCount}
                </span>
              </div>
              {issueCount > 0 && scope && (
                <button
                  type="button"
                  onClick={diagnoseIssues}
                  className="toolbar-button px-2 py-0.5 text-[11px] text-accent"
                >
                  <Sparkles size={11} aria-hidden="true" />
                  {t("kube.issues.triageAll")}
                </button>
              )}
            </div>
            {issueCount === 0 ? (
              issuesIncomplete ? (
                <p className="px-4 py-3 text-xs text-weak">{t("kube.issues.incomplete")}</p>
              ) : (
                <div className="flex items-center gap-2 px-4 py-3 text-xs text-ok">
                  <CheckCircle2 size={13} aria-hidden="true" />
                  <span>{t("kube.issues.healthy")}</span>
                </div>
              )
            ) : workloads.length > 0 ? (
              <OverviewTable rows={workloads} showNamespace={showNamespace} view="workloads" />
            ) : null}
            {(data.events?.status === "rejected" || eventsPage) && (
              <section
                aria-label={t(warningOnly ? "kube.overview.recentEvents" : "kube.overview.eventsTitle")}
                className="border-t border-edge"
              >
                <div className="flex flex-wrap items-center justify-between gap-2 border-b border-edge bg-panel px-4 py-2 text-xs">
                  <div className="flex items-center gap-2 font-medium">
                    <Bell
                      size={14}
                      className={warningEvents.length ? "text-warn" : "text-weak"}
                      aria-hidden="true"
                    />
                    <h3>{t("kube.overview.eventsTitle")}</h3>
                  </div>
                  <div className="flex flex-wrap items-center gap-1.5">
                    {eventsPage && (
                      <>
                        <button
                          type="button"
                          className="toolbar-button"
                          aria-pressed={warningOnly}
                          onClick={() => setWarningOnly(true)}
                        >
                          {t("kube.overview.warningsOnly", { count: warningEvents.length })}
                        </button>
                        <button
                          type="button"
                          className="toolbar-button"
                          aria-pressed={!warningOnly}
                          onClick={() => setWarningOnly(false)}
                        >
                          {t("kube.overview.allEvents", { count: orderedEvents.length })}
                        </button>
                      </>
                    )}
                    {onEvents && (
                      <button
                        type="button"
                        className="ui-icon-btn"
                        aria-label={t("kube.overview.viewAllEvents")}
                        title={t("kube.overview.viewAllEvents")}
                        onClick={onEvents}
                      >
                        <ArrowUpRight size={14} aria-hidden="true" />
                      </button>
                    )}
                  </div>
                </div>
                {data.events?.status === "rejected" ? (
                  <p role="status" className="px-4 py-3 break-words text-xs text-warn">
                    {String(data.events.reason)}
                  </p>
                ) : recentEvents.length > 0 ? (
                  <OverviewTable rows={recentEvents} showNamespace={showNamespace} view="events" />
                ) : null}
              </section>
            )}
          </section>
        </>
      )}
    </section>
  );
}
