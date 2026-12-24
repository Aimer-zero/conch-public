import { useEffect, useId, useRef, useState } from "react";
import { Cpu, HardDrive, MemoryStick, Network, RefreshCw, RotateCcw, Settings2 } from "lucide-react";
import { useI18n } from "../../lib/i18n";
import { ipc } from "../../lib/ipc";
import { parseKubeServiceAddress } from "../../lib/kube";
import { readClusterPrefs } from "../../lib/kubeClusterPrefs";
import type {
  KubeHistory,
  KubeHistoryRange,
  KubeMetricSource,
  KubeMetricTarget,
  KubeScope,
} from "../../lib/kube";
import { Select } from "../Select";
import { localInput } from "./KubernetesLogHistory";

const ranges: KubeHistoryRange[] = ["15m", "1h", "6h", "24h", "7d", "30d"];
const sourceLabel = (source: KubeMetricSource) => `${source.namespace}/${source.name}:${source.port}`;
const format = (value: number) => value.toLocaleString(undefined, { maximumFractionDigits: 3 });
const time = (value: number, date: boolean) =>
  new Date(value * 1000).toLocaleString(undefined, {
    ...(date && { month: "2-digit", day: "2-digit" }),
    hour: "2-digit",
    minute: "2-digit",
  });
const field = "min-w-0 rounded border border-edge bg-raised px-2 py-1.5 text-xs";
const metricSourceKey = (context: string, profile?: string) =>
  `conch.kube.prometheus.${JSON.stringify([context, profile])}`;

export async function incidentMetricSources(
  scope: KubeScope,
): Promise<(KubeMetricSource & { tenant?: string })[]> {
  let configured = "";
  try {
    configured = localStorage.getItem(metricSourceKey(scope.context, scope.profile)) ?? "";
  } catch {}
  const prefs = readClusterPrefs(scope);
  if (!configured && prefs.metricsServiceAddress) {
    configured = prefs.metricsServiceAddress;
  }
  const selected = parseSource(configured);
  if (selected) {
    return [
      {
        ...selected,
        ...(prefs.metricsPathPrefix?.trim().startsWith("/")
          ? { pathPrefix: prefs.metricsPathPrefix.trim() }
          : {}),
      },
    ];
  }
  const sources = await ipc.kubeMetricSources(scope);
  if (!sources.length)
    throw new Error("此连接未发现可用的 Prometheus / Thanos / Mimir / VictoriaMetrics 服务。");
  return sources;
}

function parseSource(value: string): (KubeMetricSource & { tenant?: string }) | undefined {
  const [serviceNamespace, serviceName, tenant, ...invalid] = value.trim().split("/");
  const source = parseKubeServiceAddress(`${serviceNamespace}/${serviceName ?? ""}`);
  if (!source || invalid.length) return;
  if (
    tenant !== undefined &&
    (!/^\d{1,10}(?::\d{1,10})?$/.test(tenant) || tenant.split(":").some((id) => Number(id) > 0xffffffff))
  )
    return;
  return { ...source, ...(tenant ? { tenant } : {}) };
}

const charts = {
  cpu: { title: "CPU 使用量", unit: "核", factor: 1, icon: Cpu, color: "text-neutral-200" },
  memory: { title: "内存使用量", unit: "GiB", factor: 1024 ** 3, icon: MemoryStick, color: "text-accent" },
  networkReceive: {
    title: "网络接收",
    unit: "KiB/s",
    factor: 1024,
    icon: Network,
    color: "text-neutral-200",
  },
  networkTransmit: { title: "网络发送", unit: "KiB/s", factor: 1024, icon: Network, color: "text-accent" },
  diskRead: { title: "磁盘读取", unit: "KiB/s", factor: 1024, icon: HardDrive, color: "text-neutral-200" },
  diskWrite: { title: "磁盘写入", unit: "KiB/s", factor: 1024, icon: HardDrive, color: "text-accent" },
};
const references = [
  { suffix: "Requests", label: "Requests", color: "text-ok", dash: "3 3" },
  { suffix: "Limits", label: "已配置 Limits", color: "text-warn", dash: "6 3" },
  { suffix: "Allocatable", label: "可分配", color: "text-accent", dash: "8 2 2 2" },
  { suffix: "Capacity", label: "总容量", color: "text-weak", dash: "2 3" },
] as const;
export function HistoryChart({
  data,
  kind,
  targetKind,
  sharedCursor,
  onCursorChange,
  zoomWindow,
  onZoomWindow,
}: {
  data: KubeHistory;
  kind: keyof typeof charts;
  targetKind?: KubeMetricTarget["kind"];
  sharedCursor?: number;
  onCursorChange?: (timestamp: number | undefined) => void;
  zoomWindow?: [number, number] | null;
  onZoomWindow?: (window: [number, number] | null) => void;
}) {
  const { t } = useI18n();
  const id = useId();
  const svgRef = useRef<SVGSVGElement>(null);
  const [localCursor, setLocalCursor] = useState<number>();
  const [hidden, setHidden] = useState<string[]>([]);
  const [dragSpan, setDragSpan] = useState<[number, number] | null>(null);
  const baseChart = charts[kind];
  const {
    title,
    unit,
    factor,
    icon: Icon,
    color,
  } = targetKind === "pvc" && kind === "cpu"
    ? {
        title: t("kubeMetrics.pvcUsagePct"),
        unit: "%",
        factor: 1,
        icon: HardDrive,
        color: "text-neutral-200",
      }
    : targetKind === "pvc" && kind === "memory"
      ? {
          title: t("kubeMetrics.pvcUsed"),
          unit: "GiB",
          factor: 1024 ** 3,
          icon: HardDrive,
          color: "text-accent",
        }
      : targetKind === "ingress" && kind === "cpu"
        ? {
            title: t("kubeMetrics.qps"),
            unit: "req/s",
            factor: 1,
            icon: Network,
            color: "text-neutral-200",
          }
        : targetKind === "ingress" && kind === "memory"
          ? {
              title: t("kubeMetrics.err5xx"),
              unit: "err/s",
              factor: 1,
              icon: Network,
              color: "text-warn",
            }
          : baseChart;
  const cursor = sharedCursor !== undefined ? sharedCursor : localCursor;
  const setCursor = (ts: number | undefined) => {
    setLocalCursor(ts);
    onCursorChange?.(ts);
  };

  const viewStart = zoomWindow ? zoomWindow[0] : data.start;
  const viewEnd = zoomWindow ? zoomWindow[1] : data.end;
  const clipSamples = (samples: [number, number][]) =>
    zoomWindow ? samples.filter(([ts]) => ts >= viewStart && ts <= viewEnd) : samples;

  const rawSources = kind === "cpu" ? data.cpuSources : kind === "memory" ? data.memorySources : undefined;
  const sources = rawSources
    ? Object.fromEntries(Object.entries(rawSources).map(([k, arr]) => [k, arr ? clipSamples(arr) : arr]))
    : undefined;

  const lines = [
    {
      key: "usage",
      label: "使用量",
      color,
      dash: undefined as string | undefined,
      samples: clipSamples(data[kind] ?? []),
    },
    ...(kind === "cpu" || kind === "memory"
      ? references.flatMap((ref) => {
          const samples = data.references?.[`${kind}${ref.suffix}`];
          return samples ? [{ ...ref, key: ref.suffix, samples: clipSamples(samples) }] : [];
        })
      : []),
  ];
  const shown = lines.filter((line) => !hidden.includes(line.key));
  const times = [...new Set(lines.flatMap((line) => line.samples.map(([timestamp]) => timestamp)))].sort(
    (a, b) => a - b,
  );
  const nearestTimestamp = (targetTs: number): number | undefined => {
    if (!times.length) return undefined;
    let best = times[0];
    let bestDiff = Math.abs(times[0] - targetTs);
    for (let i = 1; i < times.length; i++) {
      const diff = Math.abs(times[i] - targetTs);
      if (diff < bestDiff) {
        best = times[i];
        bestDiff = diff;
      }
    }
    return best;
  };
  const selected =
    cursor !== undefined
      ? times.includes(cursor)
        ? cursor
        : nearestTimestamp(cursor)
      : times[times.length - 1];
  const selectedValue = lines[0].samples.find(([timestamp]) => timestamp === selected)?.[1];
  const scale =
    Math.max(0.001, ...shown.flatMap((line) => line.samples.map(([, value]) => value / factor))) * 1.12;
  const span = Math.max(1, viewEnd - viewStart);
  const x = (timestamp: number) => ((timestamp - viewStart) * 320) / span;
  const y = (value: number) => 74 - (value * 67) / scale;
  const path = (samples: [number, number][]) =>
    samples
      .map(
        ([timestamp, value], index) =>
          `${index && timestamp - samples[index - 1][0] <= data.step * 1.5 ? "L" : "M"}${x(timestamp)},${y(value / factor)}`,
      )
      .join(" ");
  const areaPath = (samples: [number, number][]) => {
    if (samples.length < 2) return "";
    const firstX = x(samples[0][0]);
    const lastX = x(samples[samples.length - 1][0]);
    return `${path(samples)} L${lastX},74 L${firstX},74 Z`;
  };
  const svgXFromClient = (clientX: number): number | null => {
    const rect = svgRef.current?.getBoundingClientRect();
    if (!rect || rect.width <= 0) return null;
    return Math.max(0, Math.min(320, ((clientX - rect.left) / rect.width) * 320));
  };
  const tsFromSvgX = (sx: number) => viewStart + (sx / 320) * span;
  const selectedSource =
    sources &&
    Object.entries(sources).find(([, samples]) =>
      samples?.some(([timestamp]) => timestamp === selected),
    )?.[0];
  const usageText = selectedValue === undefined ? "—" : `${format(selectedValue / factor)} ${unit}`;
  return (
    <figure className="min-w-0 px-3 py-2">
      <figcaption id={id} className="flex items-center gap-1.5 text-xs">
        <Icon size={14} className={color} />
        {title}
        <span className="ml-auto font-mono tabular-nums text-weak">{usageText}</span>
      </figcaption>
      {times.length ? (
        <>
          <div className="mt-2 grid grid-cols-[auto_minmax(0,1fr)] items-stretch gap-1">
            <div className="flex flex-col justify-between text-right font-mono text-[10px] tabular-nums text-weak">
              <span>{format(scale)}</span>
              <span>0</span>
            </div>
            <svg
              ref={svgRef}
              role="img"
              aria-labelledby={id}
              className="h-20 w-full cursor-crosshair select-none"
              viewBox="0 0 320 76"
              preserveAspectRatio="none"
              onMouseMove={(e) => {
                const sx = svgXFromClient(e.clientX);
                if (sx === null) return;
                const nearest = nearestTimestamp(tsFromSvgX(sx));
                if (nearest !== undefined) setCursor(nearest);
                if (dragSpan) setDragSpan([dragSpan[0], sx]);
              }}
              onMouseDown={(e) => {
                if (!onZoomWindow || e.button !== 0) return;
                const sx = svgXFromClient(e.clientX);
                if (sx !== null) setDragSpan([sx, sx]);
              }}
              onMouseUp={(e) => {
                if (!dragSpan || !onZoomWindow) return;
                const sx = svgXFromClient(e.clientX) ?? dragSpan[1];
                const [a, b] = [Math.min(dragSpan[0], sx), Math.max(dragSpan[0], sx)];
                setDragSpan(null);
                if (b - a >= 14) {
                  const nextStart = Math.round(tsFromSvgX(a));
                  const nextEnd = Math.round(tsFromSvgX(b));
                  if (nextEnd > nextStart) onZoomWindow([nextStart, nextEnd]);
                }
              }}
              onMouseLeave={() => {
                if (dragSpan) setDragSpan(null);
              }}
              onDoubleClick={() => onZoomWindow?.(null)}
            >
              <path d="M0 7h320M0 40h320M0 74h320" fill="none" stroke="var(--color-edge)" />
              {shown.flatMap((line) => {
                const segments =
                  line.key === "usage" && sources
                    ? Object.entries(sources)
                    : ([[line.key, line.samples]] as const);
                return segments.map(([source, samples = []]) => (
                  <g key={`${line.key}-${source}`}>
                    {line.key === "usage" && samples.length > 1 && (
                      <path
                        d={areaPath(samples)}
                        className={line.color}
                        fill="currentColor"
                        fillOpacity="0.1"
                      />
                    )}
                    <path
                      data-series={line.key}
                      data-source={source}
                      d={path(samples)}
                      className={line.color}
                      fill="none"
                      stroke="currentColor"
                      strokeDasharray={source === "cadvisor" && sources ? "4 2" : line.dash}
                      strokeWidth="1.5"
                      vectorEffect="non-scaling-stroke"
                    />
                  </g>
                ));
              })}
              {dragSpan && Math.abs(dragSpan[1] - dragSpan[0]) > 2 && (
                <rect
                  x={Math.min(dragSpan[0], dragSpan[1])}
                  y={4}
                  width={Math.abs(dragSpan[1] - dragSpan[0])}
                  height={70}
                  fill="rgba(59, 130, 246, 0.16)"
                  stroke="rgba(59, 130, 246, 0.55)"
                  strokeWidth="1"
                  vectorEffect="non-scaling-stroke"
                />
              )}
              {selected !== undefined && (
                <path d={`M${x(selected)} 7v67`} stroke="var(--color-weak)" opacity=".55" />
              )}
              {shown.map((line) => {
                const value = line.samples.find(([timestamp]) => timestamp === selected)?.[1];
                return (
                  value !== undefined &&
                  selected !== undefined && (
                    <circle
                      key={line.key}
                      className={line.color}
                      cx={x(selected)}
                      cy={y(value / factor)}
                      r="2.8"
                      fill="currentColor"
                    />
                  )
                );
              })}
            </svg>
          </div>
          <div className="mt-1 flex justify-between gap-2 text-[10px] tabular-nums text-weak">
            <span>{time(viewStart, viewEnd - viewStart >= 86400)}</span>
            <span>{time(viewEnd, viewEnd - viewStart >= 86400)}</span>
          </div>
          <input
            className="mt-1 h-3 w-full accent-accent"
            type="range"
            aria-label={`${title}采样时间`}
            aria-valuetext={
              selected !== undefined ? `${new Date(selected * 1000).toLocaleString()} · ${usageText}` : ""
            }
            min={0}
            max={times.length - 1}
            value={selected === undefined ? 0 : times.indexOf(selected)}
            onChange={(event) => setCursor(times[Number(event.target.value)])}
          />
          {selected !== undefined && (
            <p className="text-[10px] text-weak">{new Date(selected * 1000).toLocaleString()}</p>
          )}
        </>
      ) : (
        <p className="py-5 text-xs text-weak">此时间范围没有样本。</p>
      )}
      <div className="mt-2 flex flex-wrap gap-x-3 gap-y-1" role="group" aria-label={`${title}图例`}>
        {lines.map((line) => {
          const value = line.samples.find(([timestamp]) => timestamp === selected)?.[1];
          return (
            <button
              key={line.key}
              type="button"
              className={`flex min-h-7 items-center gap-1.5 text-[11px] ${line.color}`}
              aria-label={`${title} ${line.label}`}
              aria-pressed={!hidden.includes(line.key)}
              disabled={!line.samples.length}
              aria-describedby={`${id}-${line.key}-value`}
              onClick={() =>
                setHidden((current) =>
                  current.includes(line.key)
                    ? current.filter((key) => key !== line.key)
                    : [...current, line.key],
                )
              }
            >
              <svg aria-hidden="true" className="h-2 w-4" viewBox="0 0 16 4">
                <path
                  d="M0 2h16"
                  stroke="currentColor"
                  strokeDasharray={line.dash}
                  opacity={hidden.includes(line.key) ? 0.25 : 1}
                />
              </svg>
              <span className={hidden.includes(line.key) ? "line-through opacity-60" : ""}>{line.label}</span>
              <span id={`${id}-${line.key}-value`} className="font-mono text-weak">
                {value === undefined ? "—" : `${format(value / factor)} ${unit}`}
              </span>
            </button>
          );
        })}
      </div>
      {lines.length > 1 && (
        <p className="mt-1 text-[10px] text-weak">参照线为历史采集值；— 表示此时没有样本。</p>
      )}
      {sources && (
        <p className="mt-2 text-[11px] text-weak" data-metric-source={selectedSource ?? "missing"}>
          {selectedSource === "nodeExporter"
            ? kind === "cpu"
              ? "node_exporter：非 idle CPU，2 分钟速率。"
              : "node_exporter：总内存 − 可用内存。"
            : selectedSource === "cadvisor"
              ? kind === "cpu"
                ? "cAdvisor：根容器 CPU，2 分钟速率（虚线）。"
                : "cAdvisor：根容器 working set（虚线）。"
              : "此时没有节点使用量样本。"}
          {Object.values(sources).filter((samples) => samples?.length).length > 1 &&
            " 本时段来源有切换，曲线分段显示。"}
        </p>
      )}
      {!sources && (kind === "cpu" || kind === "memory") && (
        <p className="mt-2 text-[11px] text-weak">
          {targetKind === "pvc"
            ? t("kubeMetrics.pvcFootnote")
            : targetKind === "ingress"
              ? t("kubeMetrics.ingressFootnote")
              : kind === "cpu"
                ? "容器 CPU 合计，2 分钟速率。"
                : "容器 working set 合计。"}
        </p>
      )}
    </figure>
  );
}

export function KubernetesMetricHistory({ scope, target }: { scope: KubeScope; target: KubeMetricTarget }) {
  const { t } = useI18n();
  const { context, namespace, profile, connectionId } = scope;
  const { kind, name, uid } = target;
  const key = metricSourceKey(context, profile);
  const [sources, setSources] = useState<KubeMetricSource[]>();
  const [chosen, setChosen] = useState(() => localStorage.getItem(key) ?? "");
  const [range, setRange] = useState<KubeHistoryRange | "custom">("1h");
  const [exact, setExact] = useState<{ since: string; before: string }>();
  const [from, setFrom] = useState("");
  const [to, setTo] = useState("");
  const [ioOnly, setIoOnly] = useState(false);
  const [custom, setCustom] = useState(false);
  const [draft, setDraft] = useState(chosen);
  const [discoveryError, setDiscoveryError] = useState("");
  const [result, setResult] = useState<KubeHistory>();
  const [sharedCursor, setSharedCursor] = useState<number>();
  const [zoomWindow, setZoomWindow] = useState<[number, number] | null>(null);
  const [error, setError] = useState("");
  const [reading, setReading] = useState(false);
  const [revision, refresh] = useState(0);
  const sourceId = chosen || (sources?.length ? sourceLabel(sources[0]) : "");

  const supportsIo = kind !== "pvc" && kind !== "ingress";
  const effectiveIoOnly = supportsIo && ioOnly;

  useEffect(() => {
    setZoomWindow(null);
    setSharedCursor(undefined);
  }, [result]);

  useEffect(() => {
    if (!supportsIo && ioOnly) setIoOnly(false);
  }, [supportsIo, ioOnly]);
  useEffect(() => {
    let active = true;
    void ipc.kubeMetricSources(scope).then(
      (items) => {
        if (active) setSources(items ?? []);
      },
      (reason) => {
        if (active) {
          setSources([]);
          setDiscoveryError(String(reason));
        }
      },
    );
    return () => {
      active = false;
    };
  }, [context, namespace, profile, connectionId]);

  useEffect(() => {
    const parsed = parseSource(sourceId);
    setResult(undefined);
    setError("");
    setReading(false);
    if (!parsed || (range === "custom" && !exact)) return;
    const { tenant, ...source } = parsed;
    let active = true;
    let timer: ReturnType<typeof setTimeout>;
    async function read() {
      setReading(true);
      setError("");
      try {
        const result = await ipc.kubeMetricHistory(
          scope,
          kind,
          { name, uid },
          range === "custom" ? "1h" : range,
          source,
          effectiveIoOnly,
          tenant,
          range === "custom" ? exact : undefined,
        );
        if (active) setResult(result);
      } catch (reason) {
        if (active) {
          setResult(undefined);
          setError(String(reason));
        }
      } finally {
        if (active) {
          setReading(false);
          if (range !== "custom") timer = setTimeout(() => void read(), 60_000);
        }
      }
    }
    void read();
    return () => {
      active = false;
      clearTimeout(timer);
    };
  }, [
    context,
    namespace,
    profile,
    connectionId,
    kind,
    name,
    uid,
    range,
    exact,
    sourceId,
    revision,
    effectiveIoOnly,
  ]);

  const start = new Date(from);
  const end = new Date(to);
  const timeError =
    !Number.isFinite(start.getTime()) || !Number.isFinite(end.getTime())
      ? "请选择开始和结束时间。"
      : start.getTime() < 0
        ? "开始时间不能早于 1970 年 1 月 1 日。"
        : end <= start
          ? "结束时间必须晚于开始时间。"
          : end.getTime() - start.getTime() > 31 * 86400_000
            ? "每次最多查询 31 天。"
            : "";
  const changedTime =
    exact && (start.getTime() !== Date.parse(exact.since) || end.getTime() !== Date.parse(exact.before));

  function choose(value: string) {
    setChosen(value);
    if (value) localStorage.setItem(key, value);
    else localStorage.removeItem(key);
  }
  const options = [
    { value: "", label: "自动发现" },
    ...(sources ?? []).map((source) => {
      const value = sourceLabel(source);
      return { value, label: value };
    }),
  ];
  if (chosen && !options.some((item) => item.value === chosen))
    options.push({ value: chosen, label: chosen });

  return (
    <div className="text-xs">
      <div className="flex flex-wrap items-center gap-1.5 border-b border-edge px-3 py-2">
        {supportsIo ? (
          <div className="flex gap-1" role="group" aria-label="历史指标组">
            <button
              type="button"
              className="toolbar-button"
              aria-pressed={!ioOnly}
              onClick={() => setIoOnly(false)}
            >
              CPU / 内存
            </button>
            <button
              type="button"
              className="toolbar-button"
              aria-pressed={ioOnly}
              onClick={() => setIoOnly(true)}
            >
              网络 / 磁盘
            </button>
          </div>
        ) : (
          <span className="rounded border border-edge bg-panel px-2 py-1 text-[11px] font-medium text-neutral-200">
            {kind === "pvc" ? t("kubeMetrics.pvcTitle") : t("kubeMetrics.ingressTitle")}
          </span>
        )}
        <Select
          value={range}
          options={[
            ...ranges.map((value) => ({ value, label: value })),
            { value: "custom", label: "自定义时间" },
          ]}
          onValueChange={(value) => {
            if (value === "custom") {
              const end = result ? new Date(result.end * 1000) : new Date();
              setFrom(
                localInput(result ? new Date(result.start * 1000) : new Date(end.getTime() - 3600_000)),
              );
              setTo(localInput(end));
            }
            setExact(undefined);
            setRange(value as KubeHistoryRange | "custom");
          }}
          aria-label="历史时间范围"
        />
        <Select
          value={chosen}
          options={options}
          onValueChange={choose}
          aria-label="历史指标来源"
          className="max-w-full sm:max-w-56"
        />
        <button
          type="button"
          className="toolbar-button"
          aria-expanded={custom}
          onClick={() => {
            setDraft(sourceId);
            setCustom((value) => !value);
          }}
        >
          <Settings2 size={13} />
          指定 Service
        </button>
        <button
          type="button"
          className="toolbar-button"
          aria-label="刷新历史指标"
          disabled={reading || !sourceId || (range === "custom" && !exact)}
          onClick={() => refresh((value) => value + 1)}
        >
          <RefreshCw size={13} />
        </button>
      </div>
      {range === "custom" && (
        <form
          aria-label="自定义历史时间"
          className="flex flex-wrap items-end gap-2 border-b border-edge px-3 py-2"
          onSubmit={(event) => {
            event.preventDefault();
            if (!timeError && !reading && sourceId)
              setExact({ since: start.toISOString(), before: end.toISOString() });
          }}
        >
          <label className="grid min-w-0 flex-[1_1_14rem] gap-1 text-weak">
            开始时间
            <input
              className={`${field} w-full`}
              type="datetime-local"
              step="1"
              value={from}
              onChange={(event) => setFrom(event.target.value)}
              required
            />
          </label>
          <label className="grid min-w-0 flex-[1_1_14rem] gap-1 text-weak">
            结束时间
            <input
              className={`${field} w-full`}
              type="datetime-local"
              step="1"
              value={to}
              onChange={(event) => setTo(event.target.value)}
              required
            />
          </label>
          <button className="toolbar-button text-accent" disabled={reading || !sourceId || !!timeError}>
            查询时段
          </button>
          <p className="w-full text-weak">时间使用本机时区，包含开始、不含结束。固定时段不会自动向后移动。</p>
          {timeError ? (
            <p role="status" className="w-full text-warn">
              {timeError}
            </p>
          ) : (
            changedTime && (
              <p role="status" className="w-full text-weak">
                时间已修改，点击查询后更新曲线。
              </p>
            )
          )}
        </form>
      )}
      {custom && (
        <form
          className="flex flex-wrap gap-2 border-b border-edge px-3 py-2"
          onSubmit={(event) => {
            event.preventDefault();
            const source = parseSource(draft);
            if (source) {
              choose(draft.trim());
              setCustom(false);
            }
          }}
        >
          <input
            className={field}
            aria-label="指标 Service"
            placeholder="namespace/service:port"
            value={draft}
            onChange={(event) => setDraft(event.target.value)}
          />
          <button className="toolbar-button" disabled={!parseSource(draft)}>
            应用
          </button>
          <p className="w-full text-weak">VictoriaMetrics 集群版示例 monitor/vmselect:8481/12:7。</p>
        </form>
      )}
      {sourceId && <p className="break-all border-b border-edge px-3 py-1.5 text-weak">{sourceId}</p>}
      {range === "custom" && exact && (
        <p className="break-words border-b border-edge px-3 py-1.5 text-weak" aria-label="已应用历史时段">
          已应用：{new Date(exact.since).toLocaleString()} 至 {new Date(exact.before).toLocaleString()}
          （不含结束）
        </p>
      )}
      {result?.references && Object.keys(result.references).length > 0 && (
        <p className="border-b border-edge px-3 py-1.5 text-weak">
          Requests／Limits 为 kube-state-metrics 采集的普通容器配置合计，不含 init 容器、Pod 开销或 Pod
          级配置；未完整设置 Limits 时，合计不代表实际用量上限。
        </p>
      )}
      {error && (
        <p role="status" className="break-words px-3 py-2 text-warn">
          {error}
        </p>
      )}
      {!!result?.diagnostics?.length && (
        <section aria-label="历史采样诊断" className="border-b border-edge px-3 py-2">
          <p className="mb-1 font-medium text-warn">历史采样诊断</p>
          <ul className="space-y-1 break-words text-weak">
            {result.diagnostics.map((message) => (
              <li key={message}>{message}</li>
            ))}
          </ul>
        </section>
      )}
      {!result && !error && (
        <p role="status" className="px-3 py-3 text-weak">
          {range === "custom" && !exact
            ? "选择起止时间后查询历史指标。"
            : sourceId
              ? "正在读取历史样本…"
              : sources
                ? discoveryError
                  ? "无法自动发现指标服务，请指定集群内的 Service。"
                  : "未发现指标 Service，可以手动指定来源。"
                : "正在查找指标服务…"}
        </p>
      )}
      {result && (
        <>
          <div className="flex items-center justify-between gap-2 border-b border-edge bg-sidebar/60 px-3 py-1 text-[10.5px] text-weak">
            <span>{t("kube.metrics.dragZoomHint")}</span>
            {zoomWindow && (
              <button
                type="button"
                onClick={() => setZoomWindow(null)}
                className="inline-flex items-center gap-1 rounded border border-edge bg-panel px-2 py-0.5 text-[10.5px] text-neutral-200 hover:bg-raised"
              >
                <RotateCcw size={10} aria-hidden="true" />
                {t("kube.metrics.resetZoom")}
              </button>
            )}
          </div>
          <div className="grid divide-y divide-edge sm:grid-cols-2 sm:divide-x sm:divide-y-0">
            {(effectiveIoOnly
              ? (["networkReceive", "networkTransmit", "diskRead", "diskWrite"] as const)
              : (["cpu", "memory"] as const)
            ).map((chartKind) => (
              <HistoryChart
                key={chartKind}
                data={result}
                kind={chartKind}
                targetKind={kind}
                sharedCursor={sharedCursor}
                onCursorChange={setSharedCursor}
                zoomWindow={zoomWindow}
                onZoomWindow={setZoomWindow}
              />
            ))}
          </div>
        </>
      )}
    </div>
  );
}
