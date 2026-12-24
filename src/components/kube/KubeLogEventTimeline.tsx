import { useEffect, useState } from "react";
import { CalendarClock, RefreshCw, TriangleAlert, X } from "lucide-react";
import { ipc } from "../../lib/ipc";
import type { KubeEvent, KubeLogPod, KubePod, KubePodRef, KubeResourceRow, KubeScope } from "../../lib/kube";

export interface CorrelatedKubeEvent {
  id: string;
  time: string;
  type: "Warning" | "Normal" | string;
  reason: string;
  message: string;
  count: number;
  involved?: string;
}

const timelineClock = new Intl.DateTimeFormat([], {
  month: "2-digit",
  day: "2-digit",
  hour: "2-digit",
  minute: "2-digit",
  second: "2-digit",
  hour12: false,
});

function formatEventTime(iso: string) {
  const ms = Date.parse(iso);
  return Number.isFinite(ms) ? timelineClock.format(ms) : iso || "—";
}

function fromPodEvent(ev: KubeEvent, index: number, podName: string): CorrelatedKubeEvent {
  return {
    id: `${ev.time}/${ev.reason}/${index}`,
    time: ev.time,
    type: ev.kind || "Normal",
    reason: ev.reason || "Event",
    message: ev.message || "",
    count: ev.count || 1,
    involved: podName,
  };
}

function fromResourceEvent(row: KubeResourceRow): CorrelatedKubeEvent {
  const details = new Map(row.details);
  const countRaw = Number(details.get("次数") ?? details.get("数量") ?? "1");
  return {
    id: row.uid || `${row.name}/${row.columns[2]}`,
    time: row.columns[2] || "",
    type: row.columns[0] || (row.attention ? "Warning" : "Normal"),
    reason: row.columns[1] || row.name,
    message: details.get("消息") ?? details.get("说明") ?? "",
    count: Number.isFinite(countRaw) && countRaw > 0 ? countRaw : 1,
    involved: row.related ? `${row.related.kind}/${row.related.name}` : undefined,
  };
}

export function KubeLogEventTimeline({
  scope,
  target,
  singlePod,
  scopePods,
  onJump,
  onClose,
}: {
  scope: KubeScope;
  target: KubePodRef;
  singlePod?: KubePod;
  scopePods: KubeLogPod[];
  onJump: (event: CorrelatedKubeEvent) => void;
  onClose: () => void;
}) {
  const [events, setEvents] = useState<CorrelatedKubeEvent[]>([]);
  const [scopedOnly, setScopedOnly] = useState(true);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState("");
  const [revision, setRevision] = useState(0);

  const podKey = scopePods.map((p) => `${p.uid}:${p.name}`).join(",");
  const { context, namespace, profile, connectionId } = scope;

  useEffect(() => {
    let active = true;
    setLoading(true);
    setError("");

    async function load() {
      try {
        if (singlePod) {
          const page = await ipc.kubeEvents(
            {
              context,
              namespace: singlePod.namespace || namespace,
              profile,
              ...(connectionId ? { connectionId } : {}),
            },
            { name: singlePod.name, uid: singlePod.uid },
          );
          if (!active) return;
          const items = page.items
            .map((ev, i) => fromPodEvent(ev, i, singlePod.name))
            .sort((a, b) => (Date.parse(b.time) || 0) - (Date.parse(a.time) || 0));
          setEvents(items);
          setScopedOnly(true);
          return;
        }

        const page = await ipc.kubeResources(
          { context, namespace, profile, ...(connectionId ? { connectionId } : {}) },
          "events",
        );
        if (!active) return;

        const podUids = new Set(scopePods.map((p) => p.uid).filter(Boolean));
        const podNames = new Set(scopePods.map((p) => p.name).filter(Boolean));
        if (target.uid) podUids.add(target.uid);
        if (target.name) podNames.add(target.name);

        const matchedRows = page.items.filter((row) => {
          const rel = row.related;
          if (!rel) return false;
          return (!!rel.uid && podUids.has(rel.uid)) || podNames.has(rel.name);
        });

        const useMatched = matchedRows.length > 0;
        const rows = useMatched ? matchedRows : page.items;
        const normalized = rows
          .map(fromResourceEvent)
          .sort((a, b) => (Date.parse(b.time) || 0) - (Date.parse(a.time) || 0))
          .slice(0, 40);

        setScopedOnly(useMatched);
        setEvents(normalized);
      } catch (reason) {
        if (active) setError(String(reason));
      } finally {
        if (active) setLoading(false);
      }
    }

    void load();
    return () => {
      active = false;
    };
  }, [
    context,
    namespace,
    profile,
    connectionId,
    singlePod?.uid,
    singlePod?.name,
    singlePod?.namespace,
    target.uid,
    target.name,
    podKey,
    revision,
  ]);

  return (
    <section
      aria-label="K8s 事件时间轴"
      className="kube-log-timeline shrink-0 border-b border-edge px-3 py-2 text-xs"
    >
      <div className="mb-1.5 flex flex-wrap items-center justify-between gap-2">
        <div className="flex items-center gap-1.5">
          <CalendarClock size={13} className="text-accent" aria-hidden="true" />
          <span className="font-medium text-neutral-100">事件时间轴</span>
          <span className="text-[11px] text-weak">{scopedOnly ? "关联对象事件" : "命名空间近期事件"}</span>
          {!loading && !error && (
            <span className="rounded bg-raised px-1.5 py-0.5 text-[10px] tabular-nums text-weak">
              {events.length} 条
            </span>
          )}
        </div>
        <div className="flex items-center gap-1">
          <button
            type="button"
            className="toolbar-button"
            aria-label="刷新事件时间轴"
            disabled={loading}
            onClick={() => setRevision((v) => v + 1)}
          >
            <RefreshCw size={12} className={loading ? "animate-spin" : ""} aria-hidden="true" />
          </button>
          <button type="button" className="toolbar-button" aria-label="收起事件时间轴" onClick={onClose}>
            <X size={12} aria-hidden="true" />
          </button>
        </div>
      </div>

      {error ? (
        <p role="alert" className="text-[11px] text-danger">
          读取事件失败：{error}
        </p>
      ) : loading ? (
        <p role="status" className="text-[11px] text-weak">
          正在加载关联 K8s 事件…
        </p>
      ) : events.length === 0 ? (
        <p role="status" className="text-[11px] text-weak">
          当前范围暂无 K8s 事件。
        </p>
      ) : (
        <div className="flex max-h-28 flex-wrap gap-1.5 overflow-y-auto pb-0.5">
          {events.map((ev) => {
            const isWarning = ev.type === "Warning";
            return (
              <button
                key={ev.id}
                type="button"
                onClick={() => onJump(ev)}
                title={`${ev.time} · ${ev.reason}${ev.involved ? ` (${ev.involved})` : ""}\n${ev.message}`}
                className={`kube-log-timeline-item flex max-w-sm items-start gap-1.5 rounded border px-2 py-1 text-left ${
                  isWarning ? "border-warn/40 bg-warn/10" : "border-edge bg-panel/70"
                }`}
              >
                <span
                  className={`mt-0.5 inline-flex shrink-0 items-center gap-0.5 rounded px-1 py-0.5 text-[10px] font-medium ${
                    isWarning ? "bg-warn/20 text-warn" : "bg-raised text-weak"
                  }`}
                >
                  {isWarning && <TriangleAlert size={10} aria-hidden="true" />}
                  {isWarning ? "Warning" : "Normal"}
                </span>
                <span className="min-w-0 flex-1">
                  <span className="flex items-center gap-1.5 text-[11px]">
                    <time dateTime={ev.time} className="shrink-0 font-mono tabular-nums text-weak">
                      {formatEventTime(ev.time)}
                    </time>
                    <span className="truncate font-medium text-neutral-100">{ev.reason}</span>
                    {ev.count > 1 && (
                      <span className="shrink-0 text-[10px] tabular-nums text-weak">×{ev.count}</span>
                    )}
                  </span>
                  {ev.message && (
                    <span className="mt-0.5 block truncate text-[11px] text-weak">{ev.message}</span>
                  )}
                </span>
              </button>
            );
          })}
        </div>
      )}
    </section>
  );
}
