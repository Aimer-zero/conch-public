import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { Activity, RefreshCw, Server, Boxes } from "lucide-react";
import type { ScheduledJob } from "../../lib/ipc";
import { schedulerV2Ipc, type ScheduledMetricSnapshot } from "../../lib/schedulerV2Ipc";
import { useI18nStore, tr } from "../../lib/i18n";
import { useToastStore } from "../../stores/toast";
import { Select } from "../Select";

interface Props {
  jobs: ScheduledJob[];
}

interface SeriesPoint {
  t: number;
  v: number;
}

interface TargetGroup {
  targetKey: string;
  targetLabel: string;
  kind: "host" | "kube" | string;
  snapshots: ScheduledMetricSnapshot[];
}

function formatMetric(v: number, unit: string, decimals = 1): string {
  const rounded = decimals === 0 ? Math.round(v).toString() : v.toFixed(decimals);
  return `${rounded}${unit}`;
}

function MetricSparkline({
  title,
  points,
  unit,
  decimals = 1,
  minBound = 0,
  maxBound,
  invertWarn = false,
  warnThreshold,
  en,
}: {
  title: string;
  points: SeriesPoint[];
  unit: string;
  decimals?: number;
  minBound?: number;
  maxBound?: number;
  invertWarn?: boolean;
  warnThreshold?: number;
  en: boolean;
}) {
  if (points.length === 0) return null;
  const vals = points.map((p) => p.v);
  const latest = vals[vals.length - 1];
  const peak = Math.max(...vals);
  const lowest = Math.min(...vals);
  const baseline = vals.reduce((acc, v) => acc + v, 0) / vals.length;

  const isWarn =
    warnThreshold !== undefined ? (invertWarn ? latest < warnThreshold : latest >= warnThreshold) : false;
  const strokeColor = isWarn ? "#d99b52" : "#a1a1aa";
  const areaColor = isWarn ? "rgba(217, 155, 82, 0.14)" : "rgba(161, 161, 170, 0.14)";

  const W = 220;
  const H = 56;
  const padY = 6;
  const lo = minBound;
  const hi = Math.max(maxBound ?? Math.max(peak * 1.15, 1), lo + 1);

  const toY = (v: number) => {
    const clamped = Math.max(lo, Math.min(hi, v));
    const ratio = (clamped - lo) / (hi - lo);
    return H - padY - ratio * (H - padY * 2);
  };

  const minT = points[0].t;
  const maxT = points[points.length - 1].t;
  const spanT = maxT - minT;
  const coords =
    points.length === 1
      ? [
          { x: 0, y: toY(points[0].v) },
          { x: W, y: toY(points[0].v) },
        ]
      : points.map((p, idx) => ({
          x:
            spanT > 0
              ? Math.max(0, Math.min(W, ((p.t - minT) / spanT) * W))
              : (idx / (points.length - 1)) * W,
          y: toY(p.v),
        }));

  const polyline = coords.map((c) => `${c.x.toFixed(1)},${c.y.toFixed(1)}`).join(" ");
  const area = `0,${H} ${polyline} ${W},${H}`;
  const baselineY = toY(baseline);
  const delta = latest - baseline;
  const deltaSign = delta > 0.05 ? "+" : "";

  return (
    <div className="rounded-lg border border-edge/80 bg-bg/70 p-3">
      <div className="mb-2 flex items-center justify-between gap-2">
        <span className="text-[11px] font-medium text-neutral-300">{title}</span>
        <span
          className={`font-mono text-xs font-semibold tabular-nums ${isWarn ? "text-warn" : "text-neutral-100"}`}
        >
          {formatMetric(latest, unit, decimals)}
        </span>
      </div>
      <svg
        viewBox={`0 0 ${W} ${H}`}
        preserveAspectRatio="none"
        role="img"
        aria-label={`${title} ${formatMetric(latest, unit, decimals)}`}
        className="h-14 w-full overflow-visible"
      >
        <line
          x1="0"
          y1={baselineY.toFixed(1)}
          x2={W}
          y2={baselineY.toFixed(1)}
          stroke="rgba(161, 161, 170, 0.3)"
          strokeWidth="1"
          strokeDasharray="3 3"
          vectorEffect="non-scaling-stroke"
        />
        <polygon points={area} fill={areaColor} />
        <polyline
          fill="none"
          stroke={strokeColor}
          strokeWidth="1.75"
          strokeLinejoin="round"
          strokeLinecap="round"
          vectorEffect="non-scaling-stroke"
          points={polyline}
        />
      </svg>
      <div className="mt-2 flex flex-wrap items-center justify-between gap-2 border-t border-edge/80 pt-2 font-mono text-[10px] text-weak tabular-nums">
        <span>
          {tr(en, "scheduler.latest")}: {formatMetric(latest, unit, decimals)}
        </span>
        <span>
          {invertWarn ? tr(en, "scheduler.min") : tr(en, "scheduler.peak")}:{" "}
          {formatMetric(invertWarn ? lowest : peak, unit, decimals)}
        </span>
        <span>
          {tr(en, "scheduler.baseline")}: {formatMetric(baseline, unit, decimals)} ({deltaSign}
          {formatMetric(delta, unit, decimals)})
        </span>
      </div>
    </div>
  );
}

export function SchedulerTrendsTab({ jobs }: Props) {
  const en = useI18nStore((s) => s.locale === "en");
  const push = useToastStore((s) => s.push);

  const [jobFilter, setJobFilter] = useState<string>("__all__");
  const [days, setDays] = useState<number>(7);
  const [snapshots, setSnapshots] = useState<ScheduledMetricSnapshot[]>([]);
  const [loading, setLoading] = useState(true);
  const reqSeqRef = useRef(0);

  const loadTrends = useCallback(
    async (silent = false) => {
      const seq = ++reqSeqRef.current;
      if (!silent) setLoading(true);
      try {
        const data = await schedulerV2Ipc.schedulerMetricTrends(
          jobFilter === "__all__" ? undefined : jobFilter,
          days,
        );
        if (seq !== reqSeqRef.current) return;
        setSnapshots(data ?? []);
      } catch (e) {
        if (seq !== reqSeqRef.current) return;
        push("error", String(e));
      } finally {
        if (!silent && seq === reqSeqRef.current) setLoading(false);
      }
    },
    [days, jobFilter, push],
  );

  useEffect(() => {
    void loadTrends();
  }, [loadTrends]);

  useEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | null = null;
    void listen("scheduler-run-finished", () => {
      if (!disposed) void loadTrends(true);
    })
      .then((off) => {
        if (disposed) off();
        else unlisten = off;
      })
      .catch(() => {});
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, [loadTrends]);

  const groups = useMemo<
    Array<
      TargetGroup & {
        diskPoints: SeriesPoint[];
        memPoints: SeriesPoint[];
        loadPoints: SeriesPoint[];
        kubePoints: SeriesPoint[];
      }
    >
  >(() => {
    const map = new Map<string, TargetGroup>();
    const sorted = [...snapshots].sort((a, b) => a.sampledAt - b.sampledAt);
    for (const snap of sorted) {
      const existing = map.get(snap.targetKey);
      if (existing) {
        existing.targetLabel = snap.targetLabel;
        existing.snapshots.push(snap);
      } else {
        map.set(snap.targetKey, {
          targetKey: snap.targetKey,
          targetLabel: snap.targetLabel,
          kind: snap.kind,
          snapshots: [snap],
        });
      }
    }
    return Array.from(map.values())
      .map((g) => {
        const diskPoints = g.snapshots
          .filter((s) => typeof s.diskPct === "number" && Number.isFinite(s.diskPct))
          .map((s) => ({ t: s.sampledAt, v: s.diskPct as number }));
        const memPoints = g.snapshots
          .filter((s) => typeof s.memPct === "number" && Number.isFinite(s.memPct))
          .map((s) => ({ t: s.sampledAt, v: s.memPct as number }));
        const loadPoints = g.snapshots
          .filter((s) => typeof s.loadRatio === "number" && Number.isFinite(s.loadRatio))
          .map((s) => ({ t: s.sampledAt, v: s.loadRatio as number }));
        const kubePoints = g.snapshots
          .filter((s) => typeof s.kubeScore === "number" && Number.isFinite(s.kubeScore))
          .map((s) => ({ t: s.sampledAt, v: s.kubeScore as number }));
        return { ...g, diskPoints, memPoints, loadPoints, kubePoints };
      })
      .filter((g) =>
        g.kind === "kube"
          ? g.kubePoints.length > 0
          : g.diskPoints.length > 0 || g.memPoints.length > 0 || g.loadPoints.length > 0,
      );
  }, [snapshots]);

  const jobOptions = useMemo(
    () => [
      { value: "__all__", label: tr(en, "scheduler.allScheduledTasks") },
      ...jobs.map((j) => ({ value: j.id, label: j.name })),
    ],
    [en, jobs],
  );

  return (
    <div className="space-y-4">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div className="flex flex-wrap items-center gap-2.5">
          <div className="w-60">
            <Select
              aria-label={tr(en, "scheduler.filterByTask")}
              className="w-full"
              value={jobFilter}
              onValueChange={setJobFilter}
              options={jobOptions}
            />
          </div>
          <div className="inline-flex rounded-lg border border-edge bg-bg p-0.5 text-[11px]">
            {[1, 3, 7].map((d) => (
              <button
                key={d}
                type="button"
                onClick={() => setDays(d)}
                className={`rounded-md px-2.5 py-1 transition-colors ${
                  days === d ? "bg-raised font-medium text-neutral-100" : "text-weak hover:text-neutral-200"
                }`}
              >
                {tr(en, "scheduler.d", { d })}
              </button>
            ))}
          </div>
        </div>
        <button
          type="button"
          onClick={() => void loadTrends()}
          disabled={loading}
          className="inline-flex items-center gap-1.5 rounded-md border border-edge bg-panel px-3 py-1.5 text-[11px] text-neutral-200 transition-colors hover:border-white/[0.18] hover:bg-raised disabled:opacity-50"
        >
          <RefreshCw size={12} className={loading ? "animate-spin" : ""} aria-hidden="true" />
          {tr(en, "scheduler.refresh")}
        </button>
      </div>

      {loading ? (
        <p className="py-12 text-center text-xs text-weak">{tr(en, "scheduler.loading7DayMetricTrends")}</p>
      ) : groups.length === 0 ? (
        <div className="mx-auto flex max-w-sm flex-col items-center py-16 text-center">
          <Activity size={22} className="mb-3 text-weak" aria-hidden="true" />
          <p className="text-[13px] font-medium text-neutral-100">
            {tr(en, "scheduler.noMetricSnapshotsYet")}
          </p>
        </div>
      ) : (
        <div className="space-y-4">
          {groups.map((g) => {
            const anomalyRuns = g.snapshots.filter((s) => s.status === "anomaly").length;
            const { diskPoints, memPoints, loadPoints, kubePoints } = g;

            return (
              <div key={g.targetKey} className="rounded-lg border border-edge bg-panel p-4">
                <div className="mb-3 flex flex-wrap items-center justify-between gap-2">
                  <div className="flex items-center gap-2">
                    {g.kind === "kube" ? (
                      <Boxes size={14} className="shrink-0 text-neutral-400" aria-hidden="true" />
                    ) : (
                      <Server size={14} className="shrink-0 text-neutral-400" aria-hidden="true" />
                    )}
                    <span className="text-xs font-semibold text-neutral-100">{g.targetLabel}</span>
                    <span className="rounded bg-raised px-1.5 py-0.5 text-[10px] text-weak">
                      {g.kind === "kube" ? tr(en, "scheduler.k8sCluster") : tr(en, "scheduler.sshHost")}
                    </span>
                  </div>
                  <div className="flex items-center gap-2.5 font-mono text-[11px] text-weak tabular-nums">
                    <span>{tr(en, "scheduler.samples", { count: g.snapshots.length })}</span>
                    {anomalyRuns > 0 && (
                      <span className="rounded bg-warn/15 px-1.5 py-0.5 text-[10px] text-warn">
                        {tr(en, "scheduler.anomalies", { anomalyRuns })}
                      </span>
                    )}
                  </div>
                </div>

                {g.kind === "kube" ? (
                  <div className="grid grid-cols-1 gap-3 md:grid-cols-2">
                    <MetricSparkline
                      title={tr(en, "scheduler.k8sHealthScore")}
                      points={kubePoints}
                      unit={tr(en, "scheduler.pts")}
                      decimals={0}
                      minBound={0}
                      maxBound={100}
                      invertWarn
                      warnThreshold={85}
                      en={en}
                    />
                  </div>
                ) : (
                  <div className="grid grid-cols-1 gap-3 md:grid-cols-3">
                    <MetricSparkline
                      title={tr(en, "scheduler.diskUsage")}
                      points={diskPoints}
                      unit="%"
                      decimals={1}
                      minBound={0}
                      maxBound={100}
                      warnThreshold={85}
                      en={en}
                    />
                    <MetricSparkline
                      title={tr(en, "scheduler.memoryUsage")}
                      points={memPoints}
                      unit="%"
                      decimals={1}
                      minBound={0}
                      maxBound={100}
                      warnThreshold={90}
                      en={en}
                    />
                    <MetricSparkline
                      title={tr(en, "scheduler.loadRatio1mCores")}
                      points={loadPoints}
                      unit="x"
                      decimals={2}
                      minBound={0}
                      warnThreshold={2.0}
                      en={en}
                    />
                  </div>
                )}
              </div>
            );
          })}
        </div>
      )}
    </div>
  );
}
