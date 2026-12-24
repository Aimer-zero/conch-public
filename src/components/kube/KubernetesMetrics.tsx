import { useEffect, useState } from "react";
import { Cpu, Info, MemoryStick, RefreshCw } from "lucide-react";
import { useI18n } from "../../lib/i18n";
import type {
  KubeMetricTarget,
  KubeNodeAllocation,
  KubeNodeDetails,
  KubeNodeMetrics,
  KubeResourceAllocation,
  KubeScope,
  KubeTargetMetrics,
} from "../../lib/kube";
import { isMetricsUnavailableError } from "../../lib/ipcDockerKube";
import { KubernetesMetricHistory } from "./KubernetesMetricHistory";
import { KubeNodeCapacityBars } from "./KubeNodeCapacityBars";
import { ipc } from "../../lib/ipc";

const interval = 30_000;
const historyWindow = 10 * 60_000;
const gibibyte = 1024 ** 3;
type Sample = KubeNodeMetrics | KubeTargetMetrics;

function Usage({
  title,
  icon: Icon,
  samples,
  value,
  unit,
  color,
  expanded,
  allocation,
  divisor = 1,
}: {
  title: string;
  icon: typeof Cpu;
  samples: Sample[];
  value: (sample: Sample) => number;
  unit: string;
  color: string;
  expanded?: boolean;
  allocation?: KubeResourceAllocation;
  divisor?: number;
}) {
  const { t } = useI18n();
  const last = samples[samples.length - 1];
  const end = last ? Date.parse(last.timestamp) : 0;
  const references = allocation
    ? [
        { label: "Requests", value: allocation.requests, color: "text-ok" },
        { label: t("kube.metrics.limitsConfigured"), value: allocation.limits, color: "text-warn" },
        { label: t("kube.metrics.allocatable"), value: allocation.allocatable, color: "text-accent" },
        { label: t("kube.metrics.capacity"), value: allocation.capacity, color: "text-weak" },
      ]
    : [];
  const ceiling =
    Math.max(0.01, ...samples.map(value), ...references.map((item) => (item.value ?? 0) / divisor)) * 1.1;
  const coords = samples.map((sample) => ({
    x: Math.max(0, Math.min(320, 320 - ((end - Date.parse(sample.timestamp)) / historyWindow) * 320)),
    y: 42 - (value(sample) / ceiling) * 38,
  }));
  return (
    <div className="min-w-0 px-4 py-3">
      <p className="flex items-center gap-2 text-xs font-medium">
        <Icon size={15} className={color} aria-hidden="true" />
        {title}
      </p>
      <div className="my-2 flex items-baseline gap-1.5">
        <span className="font-mono text-2xl tabular-nums">
          {last ? value(last).toLocaleString(undefined, { maximumFractionDigits: 3 }) : "—"}
        </span>
        <span className="text-xs text-weak">{unit}</span>
      </div>
      <svg
        className={`${expanded ? "h-28" : "h-11"} w-full`}
        viewBox="0 0 320 44"
        preserveAspectRatio="none"
        aria-hidden="true"
      >
        <path d="M0 8h320M0 25h320M0 42h320" stroke="var(--color-edge)" strokeWidth="1" />
        {references.map(
          (item, index) =>
            item.value !== null && (
              <line
                key={item.label}
                className={item.color}
                x1="0"
                x2="320"
                y1={42 - (item.value / divisor / ceiling) * 38}
                y2={42 - (item.value / divisor / ceiling) * 38}
                stroke="currentColor"
                strokeDasharray={`${index + 2} 3`}
                strokeWidth="1"
                vectorEffect="non-scaling-stroke"
              />
            ),
        )}
        {expanded && coords.length > 1 && (
          <polygon
            className={color}
            fill="currentColor"
            opacity="0.12"
            points={`${coords[0].x},42 ${coords.map(({ x, y }) => `${x},${y}`).join(" ")} ${coords[coords.length - 1].x},42`}
          />
        )}
        {coords.length > 1 && (
          <polyline
            fill="none"
            className={color}
            stroke="currentColor"
            strokeWidth="2"
            vectorEffect="non-scaling-stroke"
            points={coords.map(({ x, y }) => `${x},${y}`).join(" ")}
          />
        )}
        {coords.length === 1 && (
          <circle className={color} cx="317" cy={coords[0].y} r="2" fill="currentColor" />
        )}
      </svg>
      {allocation && (
        <>
          <dl
            className="mt-3 grid grid-cols-2 gap-x-4 gap-y-2 text-xs tabular-nums"
            aria-label={t("kube.metrics.configRef", { title })}
          >
            {references.map((item) => (
              <div
                key={item.label}
                className="flex flex-wrap items-baseline justify-between gap-x-2 gap-y-0.5"
              >
                <dt className={item.color}>{item.label}</dt>
                <dd>
                  {item.value === null
                    ? "—"
                    : `${(item.value / divisor).toLocaleString(undefined, { maximumFractionDigits: 3 })} ${unit}`}
                </dd>
              </div>
            ))}
          </dl>
          {allocation.unlimitedPods > 0 && (
            <p className="mt-2 text-[11px] text-weak">
              {t("kube.metrics.unlimitedPods", { count: allocation.unlimitedPods })}
            </p>
          )}
          {allocation.allocatable !== null && allocation.requests > allocation.allocatable && (
            <p className="mt-2 text-xs text-warn">{t("kube.metrics.requestsExceed")}</p>
          )}
        </>
      )}
    </div>
  );
}

export function KubernetesMetrics({
  scope,
  target,
  busy,
  onNodes,
  inspector,
  node,
}: {
  scope: KubeScope;
  target?: KubeMetricTarget;
  busy?: boolean;
  onNodes?: () => void;
  inspector?: boolean;
  node?: KubeNodeDetails;
}) {
  const { context, profile, namespace, connectionId } = scope;
  const [historical, setHistorical] = useState(false);
  const [metric, setMetric] = useState<"cpu" | "memory">("cpu");
  const [sampleState, setSamples] = useState<{ identity: string; items: Sample[] }>();
  const [revision, setRevision] = useState(0);
  const [reading, setReading] = useState(true);
  const [notice, setNotice] = useState("");
  const [metricsUnavailable, setMetricsUnavailable] = useState(false);
  const kind = target?.kind;
  const name = target?.name;
  const uid = target?.uid;
  // Cluster-wide Overview node metrics do not depend on selected namespace; excluding it keeps the 10m chart warm!
  const effectiveNamespace = kind ? namespace : "";
  const identity = JSON.stringify([context, profile, effectiveNamespace, connectionId, kind, name, uid]);
  const samples = sampleState?.identity === identity ? sampleState.items : [];
  const last = samples[samples.length - 1];
  const [nodeAllocation, setNodeAllocation] = useState<{
    identity: string;
    value?: KubeNodeAllocation;
    error?: string;
  }>();
  const allocation = nodeAllocation?.identity === identity ? nodeAllocation : undefined;
  const { t } = useI18n();
  const title =
    kind === "pod"
      ? t("kube.metrics.podUsage")
      : kind === "node"
        ? t("kube.metrics.nodeUsage")
        : t("kube.metrics.nodeMonitor");
  const containers = last && "containers" in last ? last.containers : [];

  useEffect(() => {
    if (historical) return;
    let active = true;
    let timer: number | undefined;
    const requestScope: KubeScope = {
      context,
      namespace: effectiveNamespace,
      ...(profile ? { profile } : {}),
      ...(connectionId ? { connectionId } : {}),
    };
    async function read() {
      let shouldStopPolling = false;
      setReading(true);
      setMetricsUnavailable(false);
      if (kind === "node") setNodeAllocation((prev) => (prev?.identity === identity ? prev : undefined));
      const allocationRequest =
        kind === "node" && name && uid
          ? Promise.resolve()
              .then(() => ipc.kubeNodeAllocation(requestScope, { name, uid }))
              .then(
                (value) => {
                  if (active) setNodeAllocation({ identity, value });
                },
                (reason) => {
                  if (active) setNodeAllocation({ identity, error: String(reason) });
                },
              )
          : Promise.resolve();
      try {
        const sample =
          (kind === "pod" || kind === "node") && name && uid
            ? await ipc.kubeTargetMetrics(requestScope, kind, { name, uid })
            : await ipc.kubeNodeMetrics(requestScope);
        if (!active) return;
        if (!sample || !Number.isFinite(Date.parse(sample.timestamp))) {
          setMetricsUnavailable(true);
          setNotice("");
          shouldStopPolling = true;
          return;
        }
        setNotice("");
        setMetricsUnavailable(false);
        setSamples((state) => {
          const previous = state?.identity === identity ? state.items : [];
          const time = Date.parse(sample.timestamp);
          const newest = previous[previous.length - 1];
          if (newest && time <= Date.parse(newest.timestamp)) return state;
          return {
            identity,
            items: [
              ...previous.filter((item) => Date.parse(item.timestamp) > time - historyWindow),
              sample,
            ].slice(-21),
          };
        });
      } catch (reason) {
        if (!active) return;
        if (isMetricsUnavailableError(reason)) {
          setMetricsUnavailable(true);
          setNotice("");
          shouldStopPolling = true;
        } else {
          setMetricsUnavailable(false);
          setNotice(String(reason));
        }
      } finally {
        await allocationRequest;
        if (active) {
          setReading(false);
          if (!shouldStopPolling) {
            timer = window.setTimeout(poll, interval);
          }
        }
      }
    }
    function poll() {
      if (document.hidden) timer = window.setTimeout(poll, interval);
      else void read();
    }
    void read();
    return () => {
      active = false;
      window.clearTimeout(timer);
    };
  }, [context, profile, effectiveNamespace, connectionId, kind, name, uid, identity, revision, historical]);

  return (
    <section
      aria-label={title}
      className={
        kind ? "kube-object-metrics mb-3 overflow-hidden border-y border-edge" : "border-b border-edge"
      }
    >
      <div className="kube-metric-header flex flex-wrap items-center justify-between gap-x-3 gap-y-1 border-b border-edge px-4 py-2">
        <div className="flex flex-wrap items-center gap-x-3 gap-y-1">
          <h3 className="text-xs font-medium text-neutral-100">{title}</h3>
          {target && (
            <div className="ui-segmented" role="group" aria-label={t("kube.metrics.type")}>
              <button
                type="button"
                className={`toolbar-button rounded-md px-2 py-0.5 text-[11px] ${!historical ? "bg-white/[0.12] font-medium text-white" : "text-weak hover:text-neutral-200"}`}
                aria-pressed={!historical}
                onClick={() => setHistorical(false)}
              >
                {t("kube.metrics.realtime")}
              </button>
              <button
                type="button"
                className={`toolbar-button rounded-md px-2 py-0.5 text-[11px] ${historical ? "bg-white/[0.12] font-medium text-white" : "text-weak hover:text-neutral-200"}`}
                aria-pressed={historical}
                onClick={() => setHistorical(true)}
              >
                {t("kube.metrics.history")}
              </button>
            </div>
          )}
          {onNodes && (
            <button
              type="button"
              className="toolbar-button rounded-md border border-white/[0.08] bg-white/[0.03] px-2.5 py-1 text-neutral-200 hover:bg-white/[0.07]"
              disabled={busy}
              onClick={onNodes}
            >
              {t("kube.metrics.viewNodes")}
            </button>
          )}
        </div>
        {!historical && (
          <button
            type="button"
            aria-label={t("kube.metrics.refresh")}
            title={t("kube.metrics.refresh")}
            className="toolbar-button rounded-md border border-white/[0.08] bg-white/[0.03] px-2.5 py-1 text-neutral-200 hover:bg-white/[0.07]"
            disabled={reading}
            onClick={() => setRevision((value) => value + 1)}
          >
            <RefreshCw size={13} aria-hidden="true" />
            <span className={inspector ? "sr-only" : undefined}>
              {reading ? t("kube.metrics.reading") : t("kube.metrics.refresh")}
            </span>
          </button>
        )}
      </div>
      {historical && target ? (
        <KubernetesMetricHistory key={`${context}/${target.uid}`} scope={scope} target={target} />
      ) : (
        <>
          {inspector && (
            <div
              className="flex items-center gap-1 border-b border-white/[0.06] bg-white/[0.015] px-3 py-1.5"
              role="group"
              aria-label={t("kube.metrics.display")}
            >
              <div className="ui-segmented">
                <button
                  type="button"
                  className={`toolbar-button rounded-md px-2 py-0.5 text-[11px] ${metric === "cpu" ? "bg-white/[0.12] font-medium text-white" : "text-weak hover:text-neutral-200"}`}
                  aria-pressed={metric === "cpu"}
                  onClick={() => setMetric("cpu")}
                >
                  <Cpu size={13} />
                  CPU
                </button>
                <button
                  type="button"
                  className={`toolbar-button rounded-md px-2 py-0.5 text-[11px] ${metric === "memory" ? "bg-white/[0.12] font-medium text-white" : "text-weak hover:text-neutral-200"}`}
                  aria-pressed={metric === "memory"}
                  onClick={() => setMetric("memory")}
                >
                  <MemoryStick size={13} />
                  {t("kube.metrics.memory")}
                </button>
              </div>
              <span className="ml-auto font-mono text-[10px] tracking-wider text-weak uppercase">
                Metrics API
              </span>
            </div>
          )}
          {(!metricsUnavailable || last) && (
            <div className={inspector ? "" : "grid grid-cols-2 divide-x divide-edge"}>
              {(!inspector || metric === "cpu") && (
                <Usage
                  title={t("kube.metrics.cpuUsage")}
                  icon={Cpu}
                  samples={samples}
                  value={(sample) => sample.cpuCores}
                  unit={t("kube.metrics.cpuUnit")}
                  color="text-neutral-200"
                  expanded={inspector}
                  allocation={allocation?.value?.cpu}
                />
              )}
              {(!inspector || metric === "memory") && (
                <Usage
                  title={t("kube.metrics.memWorkingSet")}
                  icon={MemoryStick}
                  samples={samples}
                  value={(sample) => sample.memoryBytes / gibibyte}
                  unit="GiB"
                  color="text-neutral-400"
                  expanded={inspector}
                  allocation={allocation?.value?.memory}
                  divisor={gibibyte}
                />
              )}
            </div>
          )}
          {kind === "node" && allocation?.value?.cpu && allocation?.value?.memory && (
            <KubeNodeCapacityBars
              allocation={allocation.value}
              usage={last ? { cpuCores: last.cpuCores, memoryBytes: last.memoryBytes } : undefined}
              node={node}
            />
          )}
          {kind === "node" && (
            <div className="break-words px-4 pb-2 text-[11px] text-weak" role="status">
              {allocation?.value ? (
                t("kube.metrics.allocSummary", {
                  time: new Date(allocation.value.timestamp).toLocaleTimeString(),
                  pods: allocation.value.pods,
                })
              ) : allocation?.error ? (
                <span className="text-warn">
                  {t("kube.metrics.allocUnavailable", { error: allocation.error })}
                </span>
              ) : (
                t("kube.metrics.loadingAlloc")
              )}
            </div>
          )}
          <div className="flex flex-wrap items-center gap-x-3 gap-y-1.5 px-4 pb-3 text-[11px] text-weak">
            {last && (
              <>
                {("nodes" in last || kind === "pod") && (
                  <span>
                    {"nodes" in last
                      ? t("kube.metrics.reportedNodes", { count: last.nodes })
                      : t("kube.metrics.reportedContainers", { count: containers.length })}
                    {last.skipped ? t("kube.metrics.skippedInvalid", { count: last.skipped }) : ""}
                  </span>
                )}
                <time dateTime={last.timestamp}>
                  {t("kube.metrics.sampleAt", { time: new Date(last.timestamp).toLocaleTimeString() })}
                </time>
                <span>{t("kube.metrics.sampleWindow")}</span>
                {Date.now() - Date.parse(last.timestamp) > 3 * interval && (
                  <span className="text-warn">{t("kube.metrics.staleSample")}</span>
                )}
              </>
            )}
            {metricsUnavailable && (
              <div role="status" className="flex w-full flex-wrap items-center gap-2 pt-2 text-weak">
                <Info size={13} className="shrink-0 text-weak" aria-hidden="true" />
                <span className="min-w-32 flex-1">{t("kube.metrics.unavailableNotice")}</span>
                <button
                  type="button"
                  className="rounded-md border border-white/[0.1] bg-white/[0.05] px-2.5 py-0.5 text-[11px] font-medium text-neutral-200 transition-colors hover:border-white/[0.2] hover:bg-white/[0.1] disabled:opacity-40"
                  disabled={reading}
                  onClick={() => setRevision((value) => value + 1)}
                >
                  {t("kube.metrics.retry")}
                </button>
              </div>
            )}
            {!metricsUnavailable && notice && (
              <p role="status" className="break-words text-warn">
                {last ? t("kube.metrics.showingLastSample") : ""}
                {notice}
              </p>
            )}
            {!last && !notice && !metricsUnavailable && (
              <p role="status">{t("kube.metrics.loadingMetrics")}</p>
            )}
          </div>
          {containers.length > 0 && (
            <div className="overflow-auto border-t border-white/[0.06] text-xs">
              <table className="w-full text-left tabular-nums" aria-label={t("kube.metrics.containerUsage")}>
                <thead className="border-b border-white/[0.06] bg-white/[0.03] text-weak">
                  <tr>
                    <th className="px-3 py-2 font-medium">{t("kube.metrics.container")}</th>
                    <th className="px-2 font-medium">{t("kube.metrics.cpuCores")}</th>
                    <th className="px-2 font-medium">{t("kube.metrics.memGib")}</th>
                  </tr>
                </thead>
                <tbody className="divide-y divide-white/[0.06]">
                  {containers.map((container) => (
                    <tr key={container.name} className="transition-colors hover:bg-white/[0.03]">
                      <td className="break-all px-3 py-2 font-mono text-neutral-200">{container.name}</td>
                      <td className="px-2 font-mono text-neutral-300">
                        {container.cpuCores.toLocaleString(undefined, { maximumFractionDigits: 3 })}
                      </td>
                      <td className="px-2 font-mono text-neutral-300">
                        {(container.memoryBytes / gibibyte).toLocaleString(undefined, {
                          maximumFractionDigits: 3,
                        })}
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          )}
        </>
      )}
    </section>
  );
}
