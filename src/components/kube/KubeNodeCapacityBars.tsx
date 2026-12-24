import { Cpu, Layers2, MemoryStick, TriangleAlert } from "lucide-react";
import type { KubeNodeAllocation, KubeNodeDetails, KubeResourceAllocation } from "../../lib/kube";
import "../../styles/kube-m6.css";

const GIB = 1024 ** 3;
const MIB = 1024 ** 2;

const BINARY_SUFFIXES: Record<string, number> = {
  Ki: 1024,
  Mi: 1024 ** 2,
  Gi: 1024 ** 3,
  Ti: 1024 ** 4,
  Pi: 1024 ** 5,
  Ei: 1024 ** 6,
};

const DECIMAL_SUFFIXES: Record<string, number> = {
  n: 1e-9,
  u: 1e-6,
  m: 1e-3,
  k: 1e3,
  K: 1e3,
  M: 1e6,
  G: 1e9,
  T: 1e12,
  P: 1e15,
  E: 1e18,
};

/**
 * Parses Kubernetes resource quantities (e.g. "2500m", "4", "8Gi", "2097152Ki", "110") into base units
 * (cores for CPU, bytes for memory, count for pods).
 */
export function parseKubeQuantity(raw: string | undefined | null): number | null {
  if (!raw) return null;
  const trimmed = raw.trim();
  if (!trimmed) return null;
  const match = /^([+-]?\d+(?:\.\d+)?(?:e[+-]?\d+)?)\s*([A-Za-z]*)$/.exec(trimmed);
  if (!match) return null;
  const base = Number(match[1]);
  if (!Number.isFinite(base) || base < 0) return null;
  const suffix = match[2];
  if (!suffix) return base;
  if (suffix in BINARY_SUFFIXES) return base * BINARY_SUFFIXES[suffix];
  if (suffix in DECIMAL_SUFFIXES) return base * DECIMAL_SUFFIXES[suffix];
  return null;
}

export function extractNodeAllocatable(node?: KubeNodeDetails): {
  cpuCores: number | null;
  memoryBytes: number | null;
  pods: number | null;
  podsCapacity: number | null;
} {
  if (!node?.capacity.length) {
    return { cpuCores: null, memoryBytes: null, pods: null, podsCapacity: null };
  }
  const byName = new Map(node.capacity.map((entry) => [entry[0], entry]));
  const cpuEntry = byName.get("cpu");
  const memEntry = byName.get("memory");
  const podEntry = byName.get("pods");
  return {
    cpuCores: parseKubeQuantity(cpuEntry?.[2] || cpuEntry?.[1]),
    memoryBytes: parseKubeQuantity(memEntry?.[2] || memEntry?.[1]),
    pods: parseKubeQuantity(podEntry?.[2] || podEntry?.[1]),
    podsCapacity: parseKubeQuantity(podEntry?.[1]),
  };
}

function formatCpu(cores: number): string {
  if (cores < 1) return `${Math.round(cores * 1000)}m`;
  return `${cores.toLocaleString(undefined, { maximumFractionDigits: 2 })} 核`;
}

function formatMemory(bytes: number): string {
  if (bytes < GIB) return `${Math.round(bytes / MIB)} MiB`;
  return `${(bytes / GIB).toLocaleString(undefined, { maximumFractionDigits: 2 })} GiB`;
}

function pctOf(value: number, denominator: number | null): number | null {
  if (denominator === null || !Number.isFinite(denominator) || denominator <= 0) return null;
  return (value / denominator) * 100;
}

function clampPct(pct: number | null): number {
  if (pct === null || !Number.isFinite(pct) || pct <= 0) return 0;
  return Math.min(100, pct);
}

function formatPct(pct: number | null): string {
  if (pct === null || !Number.isFinite(pct)) return "N/A";
  return `${Math.round(pct)}%`;
}

function ResourceLayeredRow({
  label,
  icon: Icon,
  iconClass,
  usageBarClass,
  allocation,
  usageValue,
  formatValue,
}: {
  label: string;
  icon: typeof Cpu;
  iconClass: string;
  usageBarClass: string;
  allocation: KubeResourceAllocation;
  usageValue?: number;
  formatValue: (value: number) => string;
}) {
  const denom = allocation.allocatable ?? allocation.capacity;
  const usagePct = usageValue !== undefined ? pctOf(usageValue, denom) : null;
  const reqPct = pctOf(allocation.requests, denom);
  const limPct = pctOf(allocation.limits, denom);

  const reqOvercommit = reqPct !== null && reqPct > 100;
  const limOvercommit = limPct !== null && limPct > 100;

  return (
    <div className="space-y-1.5" data-testid={`capacity-bar-${label}`}>
      <div className="flex flex-wrap items-center justify-between gap-2 text-xs">
        <span className="inline-flex items-center gap-1.5 font-medium text-neutral-100">
          <Icon size={13} className={iconClass} aria-hidden="true" />
          {label}
        </span>
        <div className="flex flex-wrap items-center gap-1.5 text-[11px] tabular-nums">
          {reqOvercommit && (
            <span className="inline-flex items-center gap-0.5 rounded bg-danger/15 px-1.5 py-0.5 font-medium text-danger">
              <TriangleAlert size={10} aria-hidden="true" />
              Requests 超配 {formatPct(reqPct)}
            </span>
          )}
          {limOvercommit && (
            <span className="inline-flex items-center gap-0.5 rounded bg-warn/15 px-1.5 py-0.5 font-medium text-warn">
              <TriangleAlert size={10} aria-hidden="true" />
              Limits 超配 {formatPct(limPct)}
            </span>
          )}
          <span className="text-weak">
            {denom !== null
              ? `${allocation.allocatable !== null ? "可分配" : "总容量"} ${formatValue(denom)}`
              : "可分配未知"}
          </span>
        </div>
      </div>

      <div
        role="progressbar"
        aria-label={`${label} 分配与实时用量`}
        aria-valuemin={0}
        aria-valuemax={100}
        aria-valuenow={Math.round(clampPct(usagePct ?? reqPct))}
        className="kube-cap-track"
      >
        <div
          className={`kube-cap-bar-limits ${limOvercommit ? "kube-cap-bar-overcommit opacity-35" : ""}`}
          style={{ width: `${clampPct(limPct)}%` }}
          title={`Limits: ${formatValue(allocation.limits)} (${formatPct(limPct)})`}
        />
        <div
          className={`kube-cap-bar-requests ${reqOvercommit ? "kube-cap-bar-overcommit opacity-75" : ""}`}
          style={{ width: `${clampPct(reqPct)}%` }}
          title={`Requests: ${formatValue(allocation.requests)} (${formatPct(reqPct)})`}
        />
        {usageValue !== undefined && (
          <div
            className={`kube-cap-bar-usage ${usageBarClass}`}
            style={{ width: `${clampPct(usagePct)}%` }}
            title={`实时用量: ${formatValue(usageValue)} (${formatPct(usagePct)})`}
          />
        )}
      </div>

      <div className="flex flex-wrap items-center gap-x-3 gap-y-0.5 text-[11px] tabular-nums text-weak">
        {usageValue !== undefined && (
          <span>
            实时用量 <strong className="font-medium text-neutral-100">{formatValue(usageValue)}</strong> (
            {formatPct(usagePct)})
          </span>
        )}
        <span className={reqOvercommit ? "text-danger" : "text-ok"}>
          Requests {formatValue(allocation.requests)} ({formatPct(reqPct)})
        </span>
        <span className={limOvercommit ? "text-warn" : undefined}>
          Limits {formatValue(allocation.limits)} ({formatPct(limPct)})
        </span>
      </div>

      {allocation.unlimitedPods > 0 && (
        <p className="flex items-center gap-1 text-[11px] text-warn">
          <TriangleAlert size={11} aria-hidden="true" />
          {allocation.unlimitedPods} 个 Pod 未配置 {label} Limits，实际峰值可能超过合计 Limits。
        </p>
      )}
    </div>
  );
}

export interface KubeNodeCapacityBarsProps {
  allocation: KubeNodeAllocation;
  usage?: { cpuCores: number; memoryBytes: number };
  node?: KubeNodeDetails;
  podAllocatable?: number | null;
}

export function KubeNodeCapacityBars({ allocation, usage, node, podAllocatable }: KubeNodeCapacityBarsProps) {
  if (!allocation?.cpu || !allocation?.memory) return null;
  const parsed = extractNodeAllocatable(node);
  const resolvedPodAlloc = podAllocatable !== undefined ? podAllocatable : parsed.pods;
  const podPct = pctOf(allocation.pods, resolvedPodAlloc);
  const podOver = podPct !== null && podPct > 100;
  const podNearFull = podPct !== null && podPct >= 85;

  return (
    <section aria-label="节点容量与资源配额进度" className="space-y-3 border-t border-edge px-4 py-3 text-xs">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <h4 className="font-medium text-neutral-100">容量与 Requests / Limits 分布</h4>
        <div className="flex flex-wrap items-center gap-2.5 text-[10px] text-weak">
          <span className="inline-flex items-center gap-1">
            <span className="h-2 w-2 rounded-full bg-neutral-300" aria-hidden="true" />
            实时用量
          </span>
          <span className="inline-flex items-center gap-1">
            <span className="h-2 w-2 rounded-full bg-ok/75" aria-hidden="true" />
            Requests
          </span>
          <span className="inline-flex items-center gap-1">
            <span className="h-2 w-2 rounded-full bg-warn/70" aria-hidden="true" />
            Limits
          </span>
        </div>
      </div>

      <ResourceLayeredRow
        label="CPU"
        icon={Cpu}
        iconClass="text-neutral-300"
        usageBarClass=""
        allocation={allocation.cpu}
        usageValue={usage?.cpuCores}
        formatValue={formatCpu}
      />

      <ResourceLayeredRow
        label="内存"
        icon={MemoryStick}
        iconClass="text-neutral-400"
        usageBarClass="kube-cap-bar-usage-mem"
        allocation={allocation.memory}
        usageValue={usage?.memoryBytes}
        formatValue={formatMemory}
      />

      <div className="space-y-1.5" data-testid="capacity-bar-Pods">
        <div className="flex flex-wrap items-center justify-between gap-2 text-xs">
          <span className="inline-flex items-center gap-1.5 font-medium text-neutral-100">
            <Layers2 size={13} className="text-ok" aria-hidden="true" />
            Pod 容量
          </span>
          <div className="flex items-center gap-1.5 text-[11px] tabular-nums">
            {podOver && (
              <span className="inline-flex items-center gap-0.5 rounded bg-danger/15 px-1.5 py-0.5 font-medium text-danger">
                <TriangleAlert size={10} aria-hidden="true" />
                Pod 容量超配 {formatPct(podPct)}
              </span>
            )}
            <span className={podNearFull && !podOver ? "text-warn" : "text-weak"}>
              {resolvedPodAlloc !== null
                ? `${allocation.pods} / ${Math.round(resolvedPodAlloc)} Pods (${formatPct(podPct)})`
                : `已运行 ${allocation.pods} 个 Pod`}
            </span>
          </div>
        </div>
        <div
          role="progressbar"
          aria-label="Pod 容量占比"
          aria-valuemin={0}
          aria-valuemax={100}
          aria-valuenow={Math.round(clampPct(podPct))}
          className="kube-cap-track"
        >
          <div
            className={
              podOver
                ? "kube-cap-bar-requests kube-cap-bar-overcommit"
                : podNearFull
                  ? "kube-cap-bar-requests bg-warn"
                  : "kube-cap-bar-requests"
            }
            style={{ width: `${clampPct(podPct)}%` }}
          />
        </div>
      </div>
    </section>
  );
}
