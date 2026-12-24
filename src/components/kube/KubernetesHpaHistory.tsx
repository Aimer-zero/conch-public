import { useEffect, useState } from "react";
import { RefreshCw } from "lucide-react";
import { useI18n } from "../../lib/i18n";
import { ipc } from "../../lib/ipc";
import type { KubeHistoryRange, KubeHpaHistory, KubeScope } from "../../lib/kube";
import { Select } from "../Select";
import { incidentMetricSources } from "./KubernetesMetricHistory";

const metrics = [
  { key: "current", color: "text-neutral-200" },
  { key: "desired", color: "text-accent" },
  { key: "min", color: "text-ok", dash: "3 3" },
  { key: "max", color: "text-warn", dash: "6 3" },
] as const;
const ranges = ["15m", "1h", "6h", "24h", "7d", "30d"].map((value) => ({ value, label: value }));
type Read = { key: string; data?: KubeHpaHistory; source?: string; error?: string };

function Replicas({ data }: { data: KubeHpaHistory }) {
  const { t, locale } = useI18n();
  const [point, setPoint] = useState<number>();
  const all = Object.values(data.series).flat();
  const times = [...new Set(all.map(([timestamp]) => timestamp))].sort((a, b) => a - b);
  const index = point === undefined ? times.length - 1 : Math.min(times.length - 1, point);
  const stamp = (time: number) =>
    new Date(time * 1000).toLocaleString(locale, {
      month: "short",
      day: "numeric",
      hour: "2-digit",
      minute: "2-digit",
    });
  if (!times.length) return <p className="text-weak">{t("kube.hpaHistory.empty")}</p>;
  const max = Math.max(1, ...all.map(([, count]) => count));
  const x = (time: number) => ((time - data.start) * 320) / Math.max(1, data.end - data.start);
  const y = (replicas: number) => 60 - (56 * replicas) / max;
  return (
    <>
      <svg viewBox="0 0 320 64" preserveAspectRatio="none" className="h-20 w-full" aria-hidden="true">
        <path d="M0 4H320M0 32H320M0 60H320" stroke="var(--color-edge)" fill="none" />
        {metrics.map((metric) => {
          const points = data.series[metric.key] ?? [];
          const path = points
            .map(([ts, count], i) =>
              i && ts - points[i - 1][0] <= data.step ? `H${x(ts)}V${y(count)}` : `M${x(ts)},${y(count)}`,
            )
            .join(" ");
          return (
            <g key={metric.key} className={metric.color}>
              <path
                d={path}
                fill="none"
                stroke="currentColor"
                strokeWidth="1.5"
                strokeDasharray={"dash" in metric ? metric.dash : undefined}
              />
              {points
                .filter(
                  ([ts], i) =>
                    (i === 0 || ts - points[i - 1][0] > data.step) &&
                    (i === points.length - 1 || points[i + 1][0] - ts > data.step),
                )
                .map(([ts, count]) => (
                  <circle key={ts} cx={x(ts)} cy={y(count)} r="1.5" fill="currentColor" />
                ))}
            </g>
          );
        })}
        <path d={`M${x(times[index])} 0V64`} stroke="var(--color-weak)" strokeDasharray="2 2" />
      </svg>
      <div className="flex justify-between text-xs text-weak">
        <time>{stamp(data.start)}</time>
        <time>{stamp(data.end)}</time>
      </div>
      <label className="flex items-center gap-2">
        <input
          type="range"
          min={0}
          max={times.length - 1}
          value={index}
          aria-label={t("kube.hpaHistory.sample")}
          aria-valuetext={stamp(times[index])}
          onChange={(event) => setPoint(Number(event.target.value))}
          className="min-w-0 flex-1"
        />
        <time className="text-xs tabular-nums">{stamp(times[index])}</time>
      </label>
      <dl className="flex flex-wrap gap-x-4 gap-y-1">
        {metrics.map(({ key, color }) => (
          <div key={key} className="flex gap-1.5">
            <dt className={color}>{t(`kube.hpaHistory.${key}`)}</dt>
            <dd className="font-mono tabular-nums">
              {data.series[key]?.find(([ts]) => ts === times[index])?.[1] ?? "—"}
            </dd>
          </div>
        ))}
      </dl>
    </>
  );
}

export function KubernetesHpaHistory({ scope, name, uid }: { scope: KubeScope; name: string; uid: string }) {
  const { t } = useI18n();
  const [open, setOpen] = useState(false);
  const [range, setRange] = useState<KubeHistoryRange>("1h");
  const [reload, setReload] = useState(0);
  const [result, setResult] = useState<Read>();
  const { context, namespace, profile, connectionId } = scope;
  const key = JSON.stringify([context, namespace, profile, connectionId, name, uid, range, reload]);
  const current = result?.key === key ? result : undefined;
  useEffect(() => {
    if (!open) return;
    let alive = true;
    const target = { context, namespace, profile, connectionId };
    async function read() {
      const sources = await incidentMetricSources(target);
      let empty: Read | undefined;
      const errors: string[] = [];
      for (const { tenant, ...source } of sources) {
        if (!alive) return;
        const address = `${source.namespace}/${source.name}:${source.port}${tenant ? "/" + tenant : ""}`;
        try {
          const data = await ipc.kubeHpaHistory(target, { name, uid }, range, source, tenant);
          if (!alive) return;
          const next = { key, data, source: address };
          if (Object.values(data.series).some((samples) => samples.length)) {
            setResult(next);
            return;
          }
          empty ??= next;
        } catch (reason) {
          errors.push(address + " · " + String(reason));
        }
      }
      if (alive) setResult({ ...empty, key, error: errors.join("\n") || undefined });
    }
    void read().catch((reason: unknown) => {
      if (alive) setResult({ key, error: String(reason) });
    });
    return () => {
      alive = false;
    };
  }, [open, context, namespace, profile, connectionId, name, uid, range, key]);
  return (
    <details
      className="mt-4 space-y-2 border-t border-edge pt-3"
      onToggle={(event) => setOpen(event.currentTarget.open)}
    >
      <summary className="cursor-pointer font-semibold">{t("kube.hpaHistory.title")}</summary>
      {open && (
        <>
          <div className="flex flex-wrap items-center gap-2">
            <Select
              aria-label={t("kube.hpaHistory.range")}
              value={range}
              options={ranges}
              onValueChange={(value) => setRange(value as KubeHistoryRange)}
            />
            <button
              type="button"
              className="toolbar-button"
              disabled={!current}
              onClick={() => setReload((n) => n + 1)}
            >
              <RefreshCw size={13} aria-hidden="true" />
              {t("common.refresh")}
            </button>
            {current?.source && <span className="break-all text-xs text-weak">{current.source}</span>}
          </div>
          {!current && (
            <p role="status" className="text-weak">
              {t("common.loading2")}
            </p>
          )}
          {current?.data && <Replicas key={key} data={current.data} />}
          {current?.error && (
            <p role="alert" className="whitespace-pre-wrap break-words text-warn">
              {current.error}
            </p>
          )}
        </>
      )}
    </details>
  );
}
