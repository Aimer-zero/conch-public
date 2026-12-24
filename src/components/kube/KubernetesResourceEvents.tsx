import { useEffect, useMemo, useState } from "react";
import { RefreshCw } from "lucide-react";
import { ipc } from "../../lib/ipc";
import {
  recentKubeEvents,
  type KubePage,
  type KubePodRef,
  type KubeResourceRow,
  type KubeScope,
} from "../../lib/kube";
import { mergeKubeChanges, useKubernetesWatch } from "./useKubernetesWatch";

export function KubernetesResourceEvents({
  scope,
  target,
  live,
  busy,
  onAll,
}: {
  scope: KubeScope;
  target: KubePodRef;
  live: boolean;
  busy: boolean;
  onAll: () => void;
}) {
  const [page, setPage] = useState<KubePage<KubeResourceRow>>();
  const [error, setError] = useState("");
  const [revision, refresh] = useState(0);
  const { context, namespace, profile, connectionId } = scope;
  const { name, uid } = target;
  useEffect(() => {
    let active = true;
    setPage(undefined);
    setError("");
    void ipc.kubeResources(scope, "events", undefined, uid).then(
      (result) => {
        if (active) setPage(result);
      },
      (reason) => {
        if (active) setError(String(reason));
      },
    );
    return () => {
      active = false;
    };
  }, [context, namespace, profile, connectionId, uid, revision]);
  const resource = useMemo(() => ({ objectEvents: { name, uid } }), [name, uid]);
  const watch = useKubernetesWatch(
    scope,
    resource,
    page?.resourceVersion ? { [namespace]: page.resourceVersion } : undefined,
    live && !!page?.resourceVersion && !page.limited,
    JSON.stringify([context, profile, connectionId, namespace, uid]),
    (_, changes) => setPage((previous) => mergeKubeChanges(previous, changes)),
    async (_, isCurrent) => {
      const next = await ipc.kubeResources(scope, "events", undefined, uid);
      if (!next.resourceVersion) throw Error("事件清单缺少资源版本，请刷新后重试。");
      if (isCurrent()) {
        setPage(next);
        setError("");
      }
      return next.resourceVersion;
    },
  );
  const events = recentKubeEvents(page?.items ?? []).slice(0, 5);
  return (
    <section aria-label="关联事件" className="kube-detail-section">
      <div className="mb-2 flex flex-wrap items-center justify-between gap-2">
        <h4 className="text-sm font-semibold">
          关联事件
          {page && (
            <span className="ml-2 font-mono text-xs text-weak">
              {page.items.length}
              {page.limited && "+"}
            </span>
          )}
        </h4>
        <div className="flex items-center gap-1">
          <button
            type="button"
            className="toolbar-button"
            aria-label="刷新关联事件"
            disabled={busy || (!page && !error)}
            onClick={() => refresh((value) => value + 1)}
          >
            <RefreshCw size={14} aria-hidden="true" />
          </button>
          <button type="button" className="toolbar-button" disabled={busy} onClick={onAll}>
            查看全部关联事件
          </button>
        </div>
      </div>
      {error ? (
        <p role="status" className="whitespace-pre-wrap break-words text-warn">
          {error}
        </p>
      ) : !page ? (
        <p role="status" className="text-weak">
          正在读取事件…
        </p>
      ) : !events.length ? (
        <p className="text-weak">未找到仍在集群中保留的关联事件。</p>
      ) : (
        <ul className="divide-y divide-edge">
          {events.map((event) => (
            <li key={event.uid} className="space-y-1 py-2">
              <div className="flex flex-wrap items-baseline gap-x-3 gap-y-1">
                <span className={event.attention ? "text-warn" : "font-medium"}>{event.columns[1]}</span>
                <span className="text-weak">
                  {event.columns[0]} · {event.details.find(([label]) => label === "次数")?.[1] ?? "—"} 次
                </span>
                <time className="ml-auto text-[11px] text-weak" dateTime={event.columns[2]}>
                  {Number.isFinite(Date.parse(event.columns[2]))
                    ? new Date(event.columns[2]).toLocaleString()
                    : "—"}
                </time>
              </div>
              <p className="whitespace-pre-wrap break-words">
                {event.details.find(([label]) => label === "消息")?.[1]}
              </p>
              <p className="break-words text-[11px] text-weak">
                {[event.namespace, event.details.find(([label]) => label === "来源")?.[1]]
                  .filter(Boolean)
                  .join(" · ")}
              </p>
            </li>
          ))}
        </ul>
      )}
      {page?.limited && (
        <p role="status" className="mt-2 text-warn">
          清单尚未读完，以上为已读取的事件。打开全部关联事件可继续加载。
        </p>
      )}
      {watch.issues.length > 0 && (
        <p role="status" title={watch.issues[0][1].error} className="mt-2 text-warn">
          事件实时更新暂不可用，保留已读取事件，可手动刷新。
        </p>
      )}
    </section>
  );
}
