import { useEffect, useRef, useState } from "react";
import {
  Activity,
  ArrowDown,
  ArrowLeftRight,
  ArrowUp,
  Bot,
  ChevronRight,
  Cpu,
  Globe,
  HardDrive,
  Layers,
  MemoryStick,
  Network,
  Pause,
  Play,
  Radio,
  RefreshCw,
  Search,
  Server,
  Skull,
  X,
} from "lucide-react";
import { openInfraTarget } from "../lib/infraContextLink";
import { openIncidentAutopilot } from "../lib/autopilotIpc";
import {
  ipc,
  type DiskMount,
  type FileHandleLimits,
  type HostDetails,
  type ListeningPort,
  type ProcessInfo,
} from "../lib/ipc";
import { shellParityIpc } from "../lib/shellParityIpc";
import { capacity, cpuUsage, utilization, uptimeLabel, type HostSample } from "../lib/hostStatus";
import { rates, bytes, type MonitorSample } from "../lib/monitor";
import { useI18n, tr } from "../lib/i18n";
import type { Tab } from "../stores/sessions";
import { useToastStore } from "../stores/toast";
import { ConchLogo } from "./ConchLogo";
import { HostOpsModal } from "./host/HostOpsModal";
import { SftpLargeFilesModal } from "./sftp/SftpLargeFilesModal";

const MONITOR_POLL_KEY = "conch.monitor.pollMs.v1";
function readSavedPollMs(): number {
  try {
    const raw = Number(localStorage.getItem(MONITOR_POLL_KEY));
    if (raw === 3000 || raw === 5000 || raw === 10_000) return raw;
  } catch {
    /* ignore */
  }
  return 10_000;
}

const POLL_OPTIONS = [
  { ms: 3000, label: "3s" },
  { ms: 5000, label: "5s" },
  { ms: 10_000, label: "10s" },
] as const;

const MAX_HISTORY = 20;

const SPARK_NEUTRAL = "#a1a1aa";
const SPARK_WARN = "#d99b52";
const SPARK_DANGER = "#e56b6f";

type DetailTab = "processes" | "mounts" | "ports";
type ProcessSort = "cpu" | "mem";

function formatEndpoint(address: string, port: number): string {
  const trimmed = address.trim();
  if (!trimmed) return `:${port}`;
  if (trimmed.includes(":") && !trimmed.startsWith("[")) {
    return `[${trimmed}]:${port}`;
  }
  return `${trimmed}:${port}`;
}

function formatFileHandles(
  fh: FileHandleLimits | null | undefined,
): { primary: string; secondary?: string } | null {
  if (!fh) return null;
  const used = typeof fh.used === "number" && Number.isFinite(fh.used) ? fh.used : null;
  const max = typeof fh.max === "number" && Number.isFinite(fh.max) ? fh.max : null;
  const soft = fh.userSoft?.trim() || null;
  const hard = fh.userHard?.trim() || null;
  const hasUsedMax = used !== null || max !== null;
  const hasUlimit = Boolean(soft || hard);
  if (!hasUsedMax && !hasUlimit) return null;
  const usedMaxText = hasUsedMax
    ? `${used !== null ? used.toLocaleString() : "—"} / ${max !== null ? max.toLocaleString() : "—"}`
    : null;
  const ulimitText = hasUlimit ? `ulimit ${soft ?? "—"} / ${hard ?? "—"}` : undefined;
  if (usedMaxText) {
    return { primary: usedMaxText, secondary: ulimitText };
  }
  return { primary: ulimitText! };
}

function MiniSparkline({
  points,
  stroke,
  fillId,
  maxFixed,
}: {
  points: number[];
  stroke: string;
  fillId: string;
  maxFixed?: number;
}) {
  if (points.length < 2) return null;
  const w = 84;
  const h = 20;
  const maxVal = maxFixed ?? Math.max(1, ...points);
  const coords = points.map((v, i) => {
    const x = (i / (points.length - 1)) * w;
    const clamped = Math.max(0, Math.min(maxVal, v));
    const y = h - 2 - (clamped / maxVal) * (h - 4);
    return `${x.toFixed(1)},${y.toFixed(1)}`;
  });
  const area = `0,${h} ${coords.join(" ")} ${w},${h}`;
  return (
    <svg
      width={w}
      height={h}
      viewBox={`0 0 ${w} ${h}`}
      className="shrink-0 overflow-visible"
      aria-hidden="true"
    >
      <defs>
        <linearGradient id={fillId} x1="0" y1="0" x2="0" y2="1">
          <stop offset="0%" stopColor={stroke} stopOpacity="0.24" />
          <stop offset="100%" stopColor={stroke} stopOpacity="0.0" />
        </linearGradient>
      </defs>
      <polygon points={area} fill={`url(#${fillId})`} />
      <polyline
        fill="none"
        stroke={stroke}
        strokeWidth="1.4"
        strokeLinecap="round"
        strokeLinejoin="round"
        vectorEffect="non-scaling-stroke"
        points={coords.join(" ")}
      />
    </svg>
  );
}

function MetricCard({
  label,
  icon,
  value,
  detail,
  warning = false,
  critical = false,
  warningText,
  sparkPoints,
  sparkId,
  extraNote,
}: {
  label: string;
  icon: React.ReactNode;
  value: number | null;
  detail: string;
  warning?: boolean;
  critical?: boolean;
  warningText?: string;
  sparkPoints?: number[];
  sparkId?: string;
  extraNote?: string;
}) {
  const pct = value === null ? null : Math.round(value);
  const sparkStroke = critical ? SPARK_DANGER : warning ? SPARK_WARN : SPARK_NEUTRAL;
  const cardTone = critical
    ? "border-danger/35 bg-danger/[0.06]"
    : warning
      ? "border-warn/30 bg-warn/[0.05]"
      : "border-edge bg-panel";
  const accentText = critical ? "text-danger" : warning ? "text-warn" : "text-neutral-100";
  const iconTone = critical ? "text-danger" : warning ? "text-warn" : "text-weak";
  const barTone = critical ? "bg-danger" : warning ? "bg-warn" : "bg-neutral-300";
  const badgeTone = critical ? "bg-danger/15 text-danger" : "bg-warn/15 text-warn";

  return (
    <div className={`rounded-lg border p-2.5 transition-colors ${cardTone}`}>
      <div className="flex items-center justify-between gap-2">
        <div className="flex items-center gap-1.5 text-[11.5px] font-medium text-neutral-200">
          <span className={iconTone}>{icon}</span>
          <span>{label}</span>
        </div>
        <div className="flex items-center gap-2">
          {sparkPoints && sparkId && (
            <MiniSparkline points={sparkPoints} stroke={sparkStroke} fillId={sparkId} maxFixed={100} />
          )}
          <span className={`font-mono text-sm font-semibold tabular-nums ${accentText}`}>
            {pct === null ? "—" : `${pct}%`}
          </span>
        </div>
      </div>

      <div
        className="mt-2 h-1.5 overflow-hidden rounded-full bg-white/[0.07]"
        data-warning={warning || critical}
        role={pct === null ? undefined : "meter"}
        aria-label={label}
        aria-valuemin={0}
        aria-valuemax={100}
        aria-valuenow={pct === null ? undefined : pct}
      >
        <span
          className={`block h-full rounded-full transition-all duration-300 ${barTone}`}
          style={{ width: `${value ?? 0}%` }}
        />
      </div>

      <div className="mt-1.5 flex items-center justify-between gap-2 text-[10.5px] text-weak">
        <span className="truncate">{detail}</span>
        {(warning || critical) && (
          <span className={`shrink-0 rounded-full px-1.5 py-0.5 text-[10px] font-medium ${badgeTone}`}>
            {warningText ?? "空间偏紧"}
          </span>
        )}
      </div>
      {extraNote && <p className="mt-1 text-[10px] leading-4 text-weak/85">{extraNote}</p>}
    </div>
  );
}

export function HostStatusPanel({
  tab,
  active,
  onClose,
  onAnalyze,
}: {
  tab: Tab;
  active: boolean;
  onClose: () => void;
  onAnalyze: (text: string) => void;
}) {
  const { t, en } = useI18n();
  const [sample, setSample] = useState<HostSample | null>(null);
  const [hostOpsOpen, setHostOpsOpen] = useState(false);
  const [cpu, setCpu] = useState<number | null>(null);
  const [network, setNetwork] = useState<{ rx: number | null; tx: number | null }>({ rx: null, tx: null });
  const [cpuHistory, setCpuHistory] = useState<number[]>([]);
  const [memHistory, setMemHistory] = useState<number[]>([]);
  const [rxHistory, setRxHistory] = useState<number[]>([]);
  const [pollMs, setPollMs] = useState<number>(readSavedPollMs);
  const [paused, setPaused] = useState(false);
  const [killConfirm, setKillConfirm] = useState<{ proc: ProcessInfo; force: boolean } | null>(null);
  const [killingPid, setKillingPid] = useState<number | null>(null);
  const [largeFilesRoot, setLargeFilesRoot] = useState<string | null>(null);
  const [error, setError] = useState("");
  const [loading, setLoading] = useState(false);
  const [foreground, setForeground] = useState(!document.hidden);
  const [detailsOpen, setDetailsOpen] = useState(false);
  const [detailsLiveSync, setDetailsLiveSync] = useState(false);
  const [detailTab, setDetailTab] = useState<DetailTab>("processes");
  const [procSort, setProcSort] = useState<ProcessSort>("cpu");
  const [procFilter, setProcFilter] = useState("");
  const [portFilter, setPortFilter] = useState("");
  const [forwardingPort, setForwardingPort] = useState<number | null>(null);
  const [details, setDetails] = useState<HostDetails | null>(null);
  const [detailsLoading, setDetailsLoading] = useState(false);
  const [detailsError, setDetailsError] = useState("");
  const refreshRef = useRef<() => void>(() => {});
  const pollMsRef = useRef(pollMs);
  pollMsRef.current = pollMs;
  const detailsExecRef = useRef<{ sid: string; id: string } | null>(null);
  const detailsReqTokenRef = useRef(0);
  const connected = tab.status === "open";
  const manual = tab.singlePty === true;

  const abortInflightDetails = () => {
    detailsReqTokenRef.current += 1;
    const inflight = detailsExecRef.current;
    if (inflight) {
      detailsExecRef.current = null;
      void ipc.execAbort(inflight.sid, inflight.id).catch(() => {});
    }
  };

  useEffect(() => {
    abortInflightDetails();
    setDetailsOpen(false);
    setDetailsLiveSync(false);
    setProcFilter("");
    setPortFilter("");
    setDetails(null);
    setDetailsError("");
    setDetailsLoading(false);
    return () => {
      abortInflightDetails();
    };
  }, [tab.sessionId, connected, manual]);

  useEffect(() => {
    if (!detailsOpen || !detailsLiveSync || manual || !connected || !active || !foreground || paused) return;
    const timer = window.setInterval(() => {
      if (!detailsExecRef.current) void fetchDetails();
    }, pollMs);
    return () => window.clearInterval(timer);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [detailsOpen, detailsLiveSync, manual, connected, active, foreground, paused, pollMs, tab.sessionId]);

  useEffect(() => {
    if (!active) {
      abortInflightDetails();
      setDetailsLoading(false);
    }
  }, [active]);

  const fetchDetails = async () => {
    if (!connected || !active || detailsExecRef.current) return;
    const token = ++detailsReqTokenRef.current;
    const execId = crypto.randomUUID();
    const sid = tab.sessionId;
    detailsExecRef.current = { sid, id: execId };
    setDetailsLoading(true);
    setDetailsError("");
    try {
      const next = manual
        ? await ipc.monitorHostDetails(sid, execId, true)
        : await ipc.monitorHostDetails(sid, execId);
      if (detailsReqTokenRef.current !== token) return;
      setDetails(next);
      setDetailsError("");
    } catch (e) {
      if (detailsReqTokenRef.current !== token) return;
      setDetails(null);
      setDetailsError(String(e));
    } finally {
      if (detailsExecRef.current?.id === execId) {
        detailsExecRef.current = null;
      }
      if (detailsReqTokenRef.current === token) {
        setDetailsLoading(false);
      }
    }
  };

  const toggleDetails = () => {
    if (!connected) return;
    const nextOpen = !detailsOpen;
    setDetailsOpen(nextOpen);
    if (nextOpen && !manual && !details && !detailsLoading) {
      void fetchDetails();
    }
  };

  useEffect(() => {
    const changed = () => setForeground(!document.hidden);
    document.addEventListener("visibilitychange", changed);
    return () => document.removeEventListener("visibilitychange", changed);
  }, []);

  useEffect(() => {
    setSample(null);
    setCpu(null);
    setNetwork({ rx: null, tx: null });
    setCpuHistory([]);
    setMemHistory([]);
    setRxHistory([]);
    setError("");
    setLoading(false);
    if (!active || !foreground || !connected || paused) return;
    let disposed = false;
    let previous: MonitorSample | null = null;
    let timer: ReturnType<typeof setTimeout> | undefined;
    let executionId: string | null = null;
    const refresh = async () => {
      if (disposed || executionId) return;
      clearTimeout(timer);
      executionId = crypto.randomUUID();
      setLoading(true);
      try {
        const next = manual
          ? await ipc.monitorSample(tab.sessionId, executionId, true)
          : await ipc.monitorSample(tab.sessionId, executionId);
        if (disposed) return;
        const nextNet = rates(next, previous ?? undefined);
        const nextCpu = cpuUsage(previous, next);
        previous = next;
        setNetwork(nextNet);
        setCpu(nextCpu);
        setSample(next);
        setError("");
        if (nextCpu !== null) {
          setCpuHistory((h) => [...h.slice(-(MAX_HISTORY - 1)), nextCpu]);
        }
        const nextMem = utilization(next.memoryUsed, next.memoryTotal);
        if (nextMem !== null) {
          setMemHistory((h) => [...h.slice(-(MAX_HISTORY - 1)), nextMem]);
        }
        if (nextNet.rx !== null) {
          setRxHistory((h) => [...h.slice(-(MAX_HISTORY - 1)), nextNet.rx!]);
        }
      } catch (e) {
        if (disposed) return;
        // A failed poll must not leave stale values looking like live metrics.
        previous = null;
        setSample(null);
        setCpu(null);
        setNetwork({ rx: null, tx: null });
        setError(String(e));
      } finally {
        executionId = null;
        if (!disposed) {
          setLoading(false);
          if (!manual) timer = setTimeout(() => void refresh(), pollMsRef.current);
        }
      }
    };
    refreshRef.current = () => void refresh();
    if (!manual) void refresh();
    return () => {
      disposed = true;
      clearTimeout(timer);
      refreshRef.current = () => {};
      if (executionId) void ipc.execAbort(tab.sessionId, executionId).catch(() => {});
    };
  }, [tab.sessionId, connected, active, foreground, manual, paused]);

  const memory = utilization(sample?.memoryUsed, sample?.memoryTotal);
  // APFS and reserved blocks make total differ from used + available; match df's capacity semantics.
  const disk = utilization(
    sample?.diskUsed,
    sample?.diskUsed != null && sample.diskAvailable != null ? sample.diskUsed + sample.diskAvailable : null,
  );
  const cpuWarning = cpu !== null && cpu >= 85;
  const cpuCritical = cpu !== null && cpu >= 95;
  const memWarning = memory !== null && memory >= 88;
  const memCritical = memory !== null && memory >= 95;
  const diskWarning = disk !== null && disk >= 85;
  const diskCritical = disk !== null && disk >= 95;

  const loadValues = [sample?.load, sample?.load5, sample?.load15];
  const loadRatio =
    sample?.load != null && sample?.cores && sample.cores > 0 ? sample.load / sample.cores : null;
  const loadBadge =
    loadRatio === null
      ? null
      : loadRatio >= 1.2
        ? { text: t("hosts.highLoad"), cls: "bg-danger/15 text-danger" }
        : loadRatio >= 0.75
          ? { text: t("hosts.busy"), cls: "bg-warn/15 text-warn" }
          : { text: t("hosts.healthy"), cls: "bg-ok/12 text-ok" };

  const analyzeDisk = () =>
    onAnalyze(
      en
        ? `Check disk usage on this host${disk === null ? "" : ` (root disk at ${Math.round(disk)}%)`}. Use read-only commands first to find the largest directories and log files, then propose cleanup steps without deleting anything directly.`
        : `请检查当前主机的磁盘占用${disk === null ? "" : `（系统磁盘使用率 ${Math.round(disk)}%）`}，先用只读命令定位占用最大的目录和日志，再给出清理建议；不要直接删除文件。`,
    );

  const analyzeCpu = () =>
    onAnalyze(
      en
        ? `Investigate CPU & load on this host${cpu === null ? "" : ` (CPU ~${Math.round(cpu)}%)`} using read-only commands (top/ps/uptime) to identify top consumers and root cause.`
        : `请使用只读命令排查当前主机的 CPU 与系统负载${cpu === null ? "" : `（当前 CPU 约 ${Math.round(cpu)}%）`}，定位占用最高的进程并给出原因分析。`,
    );

  const analyzeMem = () =>
    onAnalyze(
      en
        ? `Inspect memory usage on this host${memory === null ? "" : ` (Memory ${Math.round(memory)}%)`} with read-only commands (free/ps) to find top memory processes and check swap/OOM signs.`
        : `请使用只读命令排查当前主机的内存占用${memory === null ? "" : `（内存使用率 ${Math.round(memory)}%）`}，找出占用最高的进程并检查是否存在内存泄漏或 OOM 迹象。`,
    );

  const analyzeNet = () => onAnalyze(t("hosts.checkActiveListeningPortsNetwork"));

  const analyzeProcess = (proc: ProcessInfo) =>
    onAnalyze(
      en
        ? `Investigate process PID ${proc.pid} (${proc.command}, CPU ${proc.cpuPct.toFixed(1)}%, MEM ${proc.memPct.toFixed(1)}%) using read-only commands (ps/lsof/ss/procfs) to inspect its command line, threads, open files, and resource usage without terminating or modifying it.`
        : `请使用只读命令排查进程 PID ${proc.pid}（${proc.command}，CPU ${proc.cpuPct.toFixed(1)}%，内存 ${proc.memPct.toFixed(1)}%），查看完整命令行、线程与资源占用原因；不要终止或修改该进程。`,
    );

  const analyzeMount = (m: DiskMount) =>
    onAnalyze(
      en
        ? `Inspect disk usage on mountpoint ${m.mount} (${Math.round(m.percent)}% used, ${capacity(m.used)} used, ${capacity(m.available)} free, fs ${m.filesystem}). Use read-only commands (du/df/find) to identify the largest directories and files under ${m.mount} and propose cleanup steps without deleting anything directly.`
        : `请排查挂载点 ${m.mount} 的磁盘占用（使用率 ${Math.round(m.percent)}%，已用 ${capacity(m.used)}，可用 ${capacity(m.available)}，文件系统 ${m.filesystem}），先用只读命令定位 ${m.mount} 下占用最大的目录和大文件，再给出清理建议；不要直接删除文件。`,
    );

  const analyzePort = (p: ListeningPort) => {
    const endpoint = formatEndpoint(p.address, p.port);
    const procNote = p.process ? (en ? ` (process ${p.process})` : `（进程 ${p.process}）`) : "";
    onAnalyze(
      en
        ? `Inspect listening port ${p.proto.toUpperCase()} ${endpoint}${procNote} using read-only commands (ss/lsof/ps/systemctl) to verify the owning service, active connections, and binding configuration without changing state.`
        : `请使用只读命令排查监听端口 ${p.proto.toUpperCase()} ${endpoint}${procNote}，查看所属服务、进程详情与连接状态；不要修改配置或重启服务。`,
    );
  };

  const detailMounts = details?.mounts ?? [];
  const detailPorts = details?.listeningPorts ?? [];
  const detailGpus = details?.gpus ?? [];
  const formattedFd = formatFileHandles(details?.fileHandles);
  const detailNetStats = details?.netStats ?? null;
  const activeProcesses = procSort === "cpu" ? (details?.topCpu ?? []) : (details?.topMem ?? []);
  const hasCriticalMount = detailMounts.some((m) => m.percent >= 95);
  const hasWarnMount = detailMounts.some((m) => m.percent >= 85);

  const osDisplay =
    sample?.os === "Darwin"
      ? "macOS"
      : (sample?.os ??
        (manual && connected ? "—" : connected ? t("hosts.detectingOs") : t("hosts.unavailable")));

  return (
    <aside
      className="status-panel flex min-h-0 shrink-0 flex-col border-l border-edge bg-sidebar"
      aria-label={t("hosts.hostStatus")}
    >
      {/* Header */}
      <div className="flex h-9 shrink-0 items-center gap-1 border-b border-white/[0.06] px-2.5">
        <Activity size={13} className="shrink-0 text-neutral-300" aria-hidden="true" />
        <h2 className="mr-auto min-w-0 truncate whitespace-nowrap text-xs font-semibold tracking-tight text-neutral-100">
          {t("hosts.hostStatus")}
        </h2>
        {!manual && (
          <div
            className="flex shrink-0 items-center rounded-md border border-edge bg-bg p-0.5 text-[10px]"
            role="group"
            aria-label={t("hosts.refreshInterval")}
          >
            {POLL_OPTIONS.map((opt) => (
              <button
                key={opt.ms}
                type="button"
                onClick={() => {
                  setPollMs(opt.ms);
                  try {
                    localStorage.setItem(MONITOR_POLL_KEY, String(opt.ms));
                  } catch {
                    /* ignore */
                  }
                }}
                className={`rounded-[4px] px-1 py-0.5 font-mono transition-colors ${
                  pollMs === opt.ms
                    ? "bg-raised font-medium text-neutral-100"
                    : "text-weak hover:text-neutral-200"
                }`}
              >
                {opt.label}
              </button>
            ))}
          </div>
        )}
        {!manual && (
          <button
            type="button"
            title={paused ? t("shellParity.monitorResume") : t("shellParity.monitorPause")}
            aria-label={paused ? t("shellParity.monitorResume") : t("shellParity.monitorPause")}
            aria-pressed={paused}
            onClick={() => setPaused((v) => !v)}
            className={`shrink-0 rounded-md p-1 transition-colors hover:bg-raised ${
              paused ? "text-warn" : "text-weak hover:text-neutral-100"
            }`}
          >
            {paused ? <Play size={13} /> : <Pause size={13} />}
          </button>
        )}
        <button
          type="button"
          title={t("autopilot.title")}
          aria-label={t("autopilot.title")}
          className="shrink-0 rounded-md p-1 text-weak transition-colors hover:bg-raised hover:text-neutral-100 disabled:opacity-40"
          disabled={!connected || !tab.sessionId}
          onClick={() => openIncidentAutopilot({ title: tab.title, sid: tab.sessionId })}
        >
          <Activity size={13} aria-hidden="true" />
        </button>
        <button
          type="button"
          title={manual ? t("hosts.idleShellSample") : t("hosts.refreshHostStatus")}
          aria-label={manual ? t("hosts.idleShellSample") : t("hosts.refreshHostStatus")}
          className="shrink-0 rounded-md p-1 text-weak transition-colors hover:bg-raised hover:text-neutral-100 disabled:opacity-40"
          disabled={loading || (manual && detailsLoading) || !connected || !foreground || !active}
          onClick={() => refreshRef.current()}
        >
          {manual ? (
            <span className="text-[11px]">{t("hosts.idleShellSample")}</span>
          ) : (
            <RefreshCw size={13} className={loading ? "animate-spin text-neutral-200" : ""} />
          )}
        </button>
        <button
          type="button"
          title={t("hosts.collapseHostStatus")}
          aria-label={t("hosts.collapseHostStatus")}
          className="shrink-0 rounded-md p-1 text-weak transition-colors hover:bg-raised hover:text-neutral-100"
          onClick={onClose}
        >
          <X size={14} />
        </button>
      </div>

      {/* Scrollable Telemetry Body */}
      <div className="min-h-0 flex-1 space-y-2.5 overflow-y-auto p-3">
        {/* Host Identity Card */}
        <div className="rounded-lg border border-edge bg-panel p-2.5">
          <div className="flex items-center justify-between gap-2">
            <p className="flex min-w-0 items-center gap-2 text-xs font-semibold text-neutral-100">
              <span className={`h-2 w-2 shrink-0 rounded-full ${connected ? "bg-ok" : "bg-neutral-500"}`} />
              <span className="truncate" title={tab.title}>
                {tab.title}
              </span>
            </p>
            <span className="shrink-0 rounded bg-raised px-1.5 py-0.5 font-mono text-[10px] text-neutral-300">
              {osDisplay}
            </span>
          </div>

          <div className="mt-2 flex flex-wrap items-center gap-x-3 gap-y-1 text-[10.5px] text-weak">
            {sample?.cores != null && (
              <span className="inline-flex items-center gap-1 font-mono text-neutral-300">
                <Server size={10} className="text-weak" aria-hidden="true" />
                {sample.cores} {t("hosts.vcpu")}
              </span>
            )}
            <span>
              {t("hosts.uptime")} {uptimeLabel(sample?.uptime, en)}
            </span>
            <span className={connected ? "text-ok/90" : "text-warn"}>
              {tab.kind === "ssh"
                ? connected
                  ? t("hosts.sshConnected")
                  : t("hosts.disconnected")
                : t("hosts.localSession")}
            </span>
          </div>

          <p className="mt-2 border-t border-edge pt-2 text-[10px] text-weak" role="status">
            {!connected
              ? t("hosts.disconnectedPollingPaused")
              : !foreground || !active
                ? t("hosts.pollingPaused")
                : error
                  ? t("hosts.samplingFailedUnavailable")
                  : sample
                    ? t("hosts.updatedAt", { value: new Date(sample.timestamp).toLocaleTimeString() })
                    : manual && !loading
                      ? t("hosts.waitingForSample")
                      : t("hosts.collectingHostTelemetry")}
          </p>
          {error && (
            <p
              role="alert"
              className="mt-2 rounded-md border border-danger/35 bg-danger/10 p-2 break-words text-[10.5px] leading-4 text-danger"
            >
              {error}
              {tr(en, "v27.hosts.label")}
              {manual ? t("hosts.verifyShellBeforeRetry") : t("hosts.clickRefreshToRetry")}
            </p>
          )}
        </div>

        {/* Resource Metrics with Live Sparklines */}
        <section className="space-y-2">
          <h3 className="px-0.5 text-[10.5px] font-semibold tracking-wider text-weak uppercase">
            {t("hosts.resources")}
          </h3>
          <MetricCard
            label="CPU"
            icon={<Cpu size={13} />}
            value={cpu}
            warning={cpuWarning}
            critical={cpuCritical}
            warningText={t("hosts.highCpu")}
            sparkPoints={cpuHistory}
            sparkId="host-spark-cpu"
            detail={
              !sample
                ? t("hosts.waitingForSample")
                : sample.cpuTotal == null
                  ? t("hosts.cpuSamplingUnavailableOnThis")
                  : cpu === null
                    ? t("hosts.waitingForNextSampleTo")
                    : sample.cores
                      ? t("hosts.coresAvgBetweenSamples", { cores: sample.cores })
                      : t("hosts.avgBetweenSamples")
            }
            extraNote={
              (typeof details?.cpuFreqMhz === "number" && Number.isFinite(details.cpuFreqMhz)) ||
              (typeof details?.cpuTempC === "number" && Number.isFinite(details.cpuTempC))
                ? [
                    typeof details?.cpuFreqMhz === "number" && Number.isFinite(details.cpuFreqMhz)
                      ? `${Math.round(details.cpuFreqMhz)} MHz`
                      : null,
                    typeof details?.cpuTempC === "number" && Number.isFinite(details.cpuTempC)
                      ? `${details.cpuTempC.toFixed(1)} °C`
                      : null,
                  ]
                    .filter(Boolean)
                    .join(" · ")
                : undefined
            }
          />
          <MetricCard
            label={t("hosts.memory")}
            icon={<MemoryStick size={13} />}
            value={memory}
            warning={memWarning}
            critical={memCritical}
            warningText={t("hosts.highMem")}
            sparkPoints={memHistory}
            sparkId="host-spark-mem"
            detail={
              memory === null
                ? t("hosts.unavailable2")
                : `${capacity(sample?.memoryUsed)} / ${capacity(sample?.memoryTotal)}`
            }
          />
          <MetricCard
            label={sample?.os === "Windows" ? t("hosts.systemDisk") : t("hosts.disk")}
            icon={<HardDrive size={13} />}
            value={disk}
            warning={diskWarning}
            critical={diskCritical}
            warningText={t("hosts.lowSpace")}
            detail={
              disk === null
                ? t("hosts.unavailable2")
                : t("hosts.usedFree", {
                    value: capacity(sample?.diskUsed),
                    value2: capacity(sample?.diskAvailable),
                  })
            }
          />
        </section>

        {/* System Load Average (1m / 5m / 15m) */}
        <section className="space-y-1.5">
          <div className="flex items-center justify-between px-0.5">
            <h3 className="text-[10.5px] font-semibold tracking-wider text-weak uppercase">
              {t("hosts.loadAverage")}
            </h3>
            {loadBadge && (
              <span className={`rounded px-1.5 py-0.5 text-[10px] font-medium ${loadBadge.cls}`}>
                {loadBadge.text}
              </span>
            )}
          </div>
          <div className="grid grid-cols-3 gap-1.5">
            {(["1m", "5m", "15m"] as const).map((period, idx) => (
              <div key={period} className="rounded-lg border border-edge bg-panel px-2 py-1.5 text-center">
                <div className="font-mono text-[9.5px] text-weak">{period}</div>
                <div className="mt-0.5 font-mono text-xs font-semibold text-neutral-100 tabular-nums">
                  {loadValues[idx] == null ? "—" : loadValues[idx]!.toFixed(2)}
                </div>
              </div>
            ))}
          </div>
        </section>

        {/* Network Throughput */}
        <section className="space-y-1.5">
          <div className="flex items-center justify-between px-0.5">
            <h3 className="inline-flex items-center gap-1.5 text-[10.5px] font-semibold tracking-wider text-weak uppercase">
              <Network size={11} aria-hidden="true" />
              {t("hosts.networkIO")}
            </h3>
            <MiniSparkline points={rxHistory} stroke={SPARK_NEUTRAL} fillId="host-spark-net" />
          </div>
          <div className="grid grid-cols-2 gap-1.5">
            <div className="rounded-lg border border-edge bg-panel px-2.5 py-2">
              <div className="flex items-center gap-1 text-[10px] text-weak">
                <ArrowDown size={10} className="text-ok/80" aria-hidden="true" />
                <span>{t("hosts.receive")}</span>
              </div>
              <div className="mt-0.5 font-mono text-xs font-semibold text-neutral-100 tabular-nums">
                {network.rx === null ? "—" : `${bytes(network.rx)}/s`}
              </div>
            </div>
            <div className="rounded-lg border border-edge bg-panel px-2.5 py-2">
              <div className="flex items-center gap-1 text-[10px] text-weak">
                <ArrowUp size={10} className="text-neutral-400" aria-hidden="true" />
                <span>{t("hosts.transmit")}</span>
              </div>
              <div className="mt-0.5 font-mono text-xs font-semibold text-neutral-100 tabular-nums">
                {network.tx === null ? "—" : `${bytes(network.tx)}/s`}
              </div>
            </div>
          </div>
        </section>

        {/* Deep Telemetry (On-Demand Drilldown) */}
        <section
          aria-label={tr(en, "v27.hosts.deepTelemetry")}
          className="rounded-lg border border-edge bg-panel"
        >
          <div className="flex items-center justify-between gap-1.5 px-2.5 py-2">
            <button
              type="button"
              aria-expanded={detailsOpen}
              aria-controls="host-deep-telemetry-body"
              disabled={!connected}
              onClick={toggleDetails}
              className="flex min-w-0 flex-1 items-center gap-1.5 text-left text-[11px] font-semibold text-neutral-200 transition-colors hover:text-neutral-100 disabled:cursor-not-allowed disabled:opacity-50"
            >
              <ChevronRight
                size={13}
                className={`shrink-0 text-weak transition-transform duration-150 ${
                  detailsOpen ? "rotate-90 text-neutral-200" : ""
                }`}
                aria-hidden="true"
              />
              <Layers size={12} className="shrink-0 text-neutral-400" aria-hidden="true" />
              <span className="truncate">{tr(en, "v27.hosts.deepTelemetry")}</span>
              {!detailsOpen && (
                <span className="ml-auto shrink-0 rounded bg-raised px-1.5 py-0.5 text-[9.5px] font-normal text-weak">
                  {tr(en, "v27.hosts.onDemand")}
                </span>
              )}
            </button>
            {detailsOpen && !manual && (
              <div className="flex shrink-0 items-center gap-1">
                <button
                  type="button"
                  aria-pressed={detailsLiveSync}
                  disabled={!connected || !active || !foreground}
                  onClick={() => setDetailsLiveSync((v) => !v)}
                  title={t("hosts.liveDetails")}
                  className={`inline-flex items-center gap-1 rounded border px-1.5 py-0.5 text-[10px] transition-colors disabled:opacity-40 ${
                    detailsLiveSync
                      ? "border-ok/40 bg-ok/12 text-ok"
                      : "border-edge bg-bg text-weak hover:text-neutral-200"
                  }`}
                >
                  <Radio size={10} className={detailsLiveSync ? "animate-pulse" : ""} aria-hidden="true" />
                  <span>{t("hosts.liveDetails")}</span>
                </button>
                <button
                  type="button"
                  title={tr(en, "v27.hosts.refreshDeepTelemetry")}
                  aria-label={tr(en, "v27.hosts.refreshDeepTelemetry")}
                  disabled={detailsLoading || !connected || !active || !foreground}
                  onClick={() => void fetchDetails()}
                  className="shrink-0 rounded p-1 text-weak transition-colors hover:bg-raised hover:text-neutral-100 disabled:opacity-40"
                >
                  <RefreshCw size={11} className={detailsLoading ? "animate-spin text-neutral-200" : ""} />
                </button>
              </div>
            )}
          </div>

          {detailsOpen && (
            <div id="host-deep-telemetry-body" className="space-y-2 border-t border-edge px-2.5 pt-2 pb-2.5">
              {manual && (
                <button
                  type="button"
                  disabled={detailsLoading || loading || !connected || !active || !foreground}
                  onClick={() => void fetchDetails()}
                  className="w-full rounded-md border border-edge py-1 text-[11px] text-neutral-300 hover:bg-raised disabled:opacity-40"
                >
                  {t("hosts.idleShellDetails")}
                </button>
              )}
              <div
                role="tablist"
                aria-label={tr(en, "v27.hosts.deepTelemetryViews")}
                className="grid grid-cols-3 gap-0.5 rounded-md border border-edge bg-bg p-0.5 text-[10.5px]"
              >
                <button
                  type="button"
                  role="tab"
                  aria-selected={detailTab === "processes"}
                  onClick={() => setDetailTab("processes")}
                  className={`rounded-[4px] px-1.5 py-1 transition-colors ${
                    detailTab === "processes"
                      ? "bg-raised font-medium text-neutral-100"
                      : "text-weak hover:text-neutral-200"
                  }`}
                >
                  {tr(en, "v27.hosts.processes")}
                </button>
                <button
                  type="button"
                  role="tab"
                  aria-selected={detailTab === "mounts"}
                  onClick={() => setDetailTab("mounts")}
                  className={`inline-flex items-center justify-center gap-1 rounded-[4px] px-1.5 py-1 transition-colors ${
                    detailTab === "mounts"
                      ? "bg-raised font-medium text-neutral-100"
                      : "text-weak hover:text-neutral-200"
                  }`}
                >
                  <span>{tr(en, "v27.hosts.mounts")}</span>
                  {(hasWarnMount || hasCriticalMount) && (
                    <span
                      className={`h-1.5 w-1.5 shrink-0 rounded-full ${
                        hasCriticalMount ? "bg-danger" : "bg-warn"
                      }`}
                      aria-hidden="true"
                    />
                  )}
                </button>
                <button
                  type="button"
                  role="tab"
                  aria-selected={detailTab === "ports"}
                  onClick={() => setDetailTab("ports")}
                  className={`rounded-[4px] px-1.5 py-1 transition-colors ${
                    detailTab === "ports"
                      ? "bg-raised font-medium text-neutral-100"
                      : "text-weak hover:text-neutral-200"
                  }`}
                >
                  {tr(en, "v27.hosts.ports")}
                </button>
              </div>

              {detailsError ? (
                <p
                  role="alert"
                  className="rounded-md border border-danger/35 bg-danger/10 p-2 break-words text-[10.5px] leading-4 text-danger"
                >
                  {detailsError}
                  {manual ? t("hosts.verifyShellBeforeRetry") : tr(en, "v27.hosts.clickRefreshToRetry")}
                </p>
              ) : detailsLoading && !details ? (
                <div
                  role="status"
                  className="flex items-center justify-center gap-2 py-4 text-[11px] text-weak"
                >
                  <RefreshCw size={12} className="animate-spin text-neutral-300" aria-hidden="true" />
                  <span>{tr(en, "v27.hosts.collectingDeepTelemetry")}</span>
                </div>
              ) : details ? (
                <div
                  role="tabpanel"
                  className={`space-y-2 transition-opacity ${detailsLoading ? "opacity-60" : ""}`}
                >
                  {detailTab === "processes" && (
                    <div className="space-y-1.5">
                      <div className="flex items-center justify-end gap-2">
                        <div
                          role="group"
                          aria-label={tr(en, "v27.hosts.sortProcessesBy")}
                          className="inline-flex items-center rounded-md border border-edge bg-bg p-0.5 text-[10px]"
                        >
                          <button
                            type="button"
                            aria-pressed={procSort === "cpu"}
                            onClick={() => setProcSort("cpu")}
                            className={`rounded px-1.5 py-0.5 transition-colors ${
                              procSort === "cpu"
                                ? "bg-raised font-medium text-neutral-100"
                                : "text-weak hover:text-neutral-200"
                            }`}
                          >
                            CPU
                          </button>
                          <button
                            type="button"
                            aria-pressed={procSort === "mem"}
                            onClick={() => setProcSort("mem")}
                            className={`rounded px-1.5 py-0.5 transition-colors ${
                              procSort === "mem"
                                ? "bg-raised font-medium text-neutral-100"
                                : "text-weak hover:text-neutral-200"
                            }`}
                          >
                            {tr(en, "v27.hosts.memory")}
                          </button>
                        </div>
                      </div>

                      {activeProcesses.length === 0 ? (
                        <p className="py-3 text-center text-[10.5px] text-weak">
                          {tr(en, "v27.hosts.noProcessDataAvailable")}
                        </p>
                      ) : (
                        <div className="space-y-1.5">
                          <div className="relative">
                            <Search
                              size={10}
                              className="pointer-events-none absolute left-2 top-1/2 -translate-y-1/2 text-weak"
                              aria-hidden="true"
                            />
                            <input
                              type="search"
                              value={procFilter}
                              onChange={(e) => setProcFilter(e.target.value)}
                              placeholder={t("hosts.filterProcesses")}
                              aria-label={t("hosts.filterProcesses")}
                              className="ui-input w-full py-1 pl-6 pr-2 font-mono text-[10.5px]"
                            />
                          </div>
                          <div className="grid grid-cols-[44px_minmax(0,1fr)_40px_40px] items-center gap-1.5 px-2 font-mono text-[9.5px] text-weak/80 uppercase">
                            <span>PID</span>
                            <span>{tr(en, "v27.hosts.command")}</span>
                            <span className="text-right">CPU</span>
                            <span className="text-right">{tr(en, "v27.hosts.mem")}</span>
                          </div>
                          {activeProcesses
                            .filter((proc) => {
                              const q = procFilter.trim().toLowerCase();
                              if (!q) return true;
                              return proc.command.toLowerCase().includes(q) || String(proc.pid).includes(q);
                            })
                            .map((proc, idx) => {
                              const cpuTone =
                                proc.cpuPct >= 90
                                  ? "text-danger"
                                  : proc.cpuPct >= 70
                                    ? "text-warn"
                                    : procSort === "cpu"
                                      ? "font-medium text-neutral-100"
                                      : "text-weak";
                              const memTone =
                                proc.memPct >= 85
                                  ? "text-danger"
                                  : proc.memPct >= 60
                                    ? "text-warn"
                                    : procSort === "mem"
                                      ? "font-medium text-neutral-100"
                                      : "text-weak";
                              return (
                                <div key={`${procSort}-${proc.pid}-${idx}`}>
                                  <button
                                    type="button"
                                    title={
                                      en
                                        ? `Inspect PID ${proc.pid}: ${proc.command}`
                                        : `只读排查 PID ${proc.pid}：${proc.command}`
                                    }
                                    onClick={() => analyzeProcess(proc)}
                                    className="grid w-full grid-cols-[44px_minmax(0,1fr)_40px_40px] items-center gap-1.5 rounded-md border border-edge/80 bg-bg/60 px-2 py-1.5 text-left transition-colors hover:border-white/[0.16] hover:bg-raised/60"
                                  >
                                    <span className="truncate font-mono text-[10px] text-weak tabular-nums">
                                      {proc.pid}
                                    </span>
                                    <span
                                      className="truncate font-mono text-[10.5px] text-neutral-200"
                                      title={proc.command}
                                    >
                                      {proc.command}
                                    </span>
                                    <span
                                      className={`text-right font-mono text-[10px] tabular-nums ${cpuTone}`}
                                    >
                                      {proc.cpuPct.toFixed(1)}%
                                    </span>
                                    <span
                                      className={`text-right font-mono text-[10px] tabular-nums ${memTone}`}
                                    >
                                      {proc.memPct.toFixed(1)}%
                                    </span>
                                  </button>
                                  {proc.pid > 1 && tab.kind === "ssh" && (
                                    <div className="mt-0.5 flex justify-end gap-1 px-1">
                                      <button
                                        type="button"
                                        disabled={killingPid === proc.pid}
                                        onClick={() => setKillConfirm({ proc, force: false })}
                                        className="rounded border border-edge bg-panel px-1.5 py-0.5 text-[9.5px] text-weak hover:text-warn"
                                      >
                                        TERM
                                      </button>
                                      <button
                                        type="button"
                                        disabled={killingPid === proc.pid}
                                        onClick={() => setKillConfirm({ proc, force: true })}
                                        className="inline-flex items-center gap-0.5 rounded border border-danger/25 bg-danger/10 px-1.5 py-0.5 text-[9.5px] text-danger hover:bg-danger/20"
                                      >
                                        <Skull size={9} aria-hidden="true" />
                                        KILL
                                      </button>
                                    </div>
                                  )}
                                </div>
                              );
                            })}
                        </div>
                      )}
                      {killConfirm && (
                        <div className="rounded-md border border-danger/35 bg-danger/10 p-2 text-[10.5px] text-danger">
                          <p>
                            {t("shellParity.monitorKillConfirm", {
                              pid: String(killConfirm.proc.pid),
                              cmd: killConfirm.proc.command.slice(0, 32),
                              sig: killConfirm.force ? "SIGKILL" : "SIGTERM",
                            })}
                          </p>
                          <div className="mt-1.5 flex justify-end gap-1.5">
                            <button
                              type="button"
                              onClick={() => setKillConfirm(null)}
                              className="rounded border border-edge bg-panel px-2 py-0.5 text-neutral-300"
                            >
                              {t("common.cancel")}
                            </button>
                            <button
                              type="button"
                              disabled={killingPid === killConfirm.proc.pid}
                              onClick={() => {
                                const target = killConfirm;
                                setKillingPid(target.proc.pid);
                                void shellParityIpc
                                  .monitorKillProcess(tab.sessionId, target.proc.pid, target.force)
                                  .then((msg) => {
                                    useToastStore.getState().push("success", msg);
                                    setKillConfirm(null);
                                    void fetchDetails();
                                  })
                                  .catch((e) => useToastStore.getState().push("error", String(e)))
                                  .finally(() => setKillingPid(null));
                              }}
                              className="rounded bg-danger px-2 py-0.5 font-medium text-white"
                            >
                              {killConfirm.force
                                ? t("shellParity.monitorKillSigkill")
                                : t("shellParity.monitorKillSigterm")}
                            </button>
                          </div>
                        </div>
                      )}
                    </div>
                  )}

                  {detailTab === "mounts" && (
                    <div className="space-y-1.5">
                      {tab.kind === "ssh" && (
                        <div className="flex justify-end">
                          <button
                            type="button"
                            onClick={() => setLargeFilesRoot("/")}
                            className="inline-flex items-center gap-1 rounded border border-edge bg-bg px-2 py-0.5 text-[10px] text-neutral-300 hover:bg-raised hover:text-neutral-100"
                          >
                            <HardDrive size={10} />
                            {t("shellParity.sftpLargeFiles")}
                          </button>
                        </div>
                      )}
                      {detailMounts.length === 0 ? (
                        <p className="py-3 text-center text-[10.5px] text-weak">
                          {tr(en, "v27.hosts.noDiskMountsDetected")}
                        </p>
                      ) : (
                        detailMounts.map((m, idx) => {
                          const pct = Math.max(0, Math.min(100, Math.round(m.percent)));
                          const isCritical = m.percent >= 95;
                          const isWarning = m.percent >= 85;
                          const barTone = isCritical ? "bg-danger" : isWarning ? "bg-warn" : "bg-neutral-300";
                          const pctTone = isCritical
                            ? "text-danger"
                            : isWarning
                              ? "text-warn"
                              : "text-neutral-200";
                          const cardContent = (
                            <>
                              <div className="flex items-center justify-between gap-2">
                                <span
                                  className="min-w-0 truncate font-mono text-[11px] font-medium text-neutral-100"
                                  title={`${m.mount} (${m.filesystem})`}
                                >
                                  {m.mount}
                                </span>
                                <div className="flex shrink-0 items-center gap-1.5">
                                  {isWarning && (
                                    <span
                                      className={`rounded-full px-1.5 py-0.5 text-[9.5px] font-medium ${
                                        isCritical ? "bg-danger/15 text-danger" : "bg-warn/15 text-warn"
                                      }`}
                                    >
                                      {isCritical
                                        ? tr(en, "v27.hosts.criticalInspect")
                                        : tr(en, "v27.hosts.tightInspect")}
                                    </span>
                                  )}
                                  <span
                                    className={`font-mono text-[11px] font-semibold tabular-nums ${pctTone}`}
                                  >
                                    {pct}%
                                  </span>
                                </div>
                              </div>
                              <div
                                className="mt-1.5 h-1.5 overflow-hidden rounded-full bg-white/[0.07]"
                                data-warning={isWarning}
                                role="meter"
                                aria-label={m.mount}
                                aria-valuemin={0}
                                aria-valuemax={100}
                                aria-valuenow={pct}
                              >
                                <span
                                  className={`block h-full rounded-full transition-all duration-300 ${barTone}`}
                                  style={{ width: `${pct}%` }}
                                />
                              </div>
                              <div className="mt-1 flex items-center justify-between gap-2 text-[10px] text-weak">
                                <span className="truncate font-mono text-[9.5px] text-weak/85">
                                  {m.filesystem}
                                </span>
                                <span className="shrink-0 font-mono tabular-nums">
                                  {en
                                    ? `${capacity(m.used)} used · ${capacity(m.available)} free`
                                    : `已用 ${capacity(m.used)} · 可用 ${capacity(m.available)}`}
                                </span>
                              </div>
                            </>
                          );

                          if (isWarning) {
                            return (
                              <button
                                key={`${m.mount}-${m.filesystem}-${idx}`}
                                type="button"
                                data-warning="true"
                                title={
                                  en
                                    ? `Inspect large directories under ${m.mount}`
                                    : `只读排查挂载点 ${m.mount} 下的大目录`
                                }
                                onClick={() => analyzeMount(m)}
                                className={`block w-full rounded-md border p-2 text-left transition-colors ${
                                  isCritical
                                    ? "border-danger/35 bg-danger/[0.06] hover:border-danger/55 hover:bg-danger/[0.11]"
                                    : "border-warn/30 bg-warn/[0.05] hover:border-warn/50 hover:bg-warn/[0.1]"
                                }`}
                              >
                                {cardContent}
                              </button>
                            );
                          }

                          return (
                            <div
                              key={`${m.mount}-${m.filesystem}-${idx}`}
                              data-warning="false"
                              className="rounded-md border border-edge/80 bg-bg/60 p-2"
                            >
                              {cardContent}
                            </div>
                          );
                        })
                      )}
                    </div>
                  )}

                  {detailTab === "ports" && (
                    <div className="space-y-1.5">
                      {detailPorts.length === 0 ? (
                        <p className="py-3 text-center text-[10.5px] leading-4 text-weak">
                          {tr(en, "v27.hosts.noListeningPortsReportedMay")}
                        </p>
                      ) : (
                        <>
                          <div className="relative">
                            <Search
                              size={10}
                              className="pointer-events-none absolute left-2 top-1/2 -translate-y-1/2 text-weak"
                              aria-hidden="true"
                            />
                            <input
                              type="search"
                              value={portFilter}
                              onChange={(e) => setPortFilter(e.target.value)}
                              placeholder={t("hosts.filterPorts")}
                              aria-label={t("hosts.filterPorts")}
                              className="ui-input w-full py-1 pl-6 pr-2 font-mono text-[10.5px]"
                            />
                          </div>
                          <div className="space-y-1">
                            {detailPorts
                              .filter((p) => {
                                const q = portFilter.trim().toLowerCase();
                                if (!q) return true;
                                return (
                                  String(p.port).includes(q) ||
                                  p.address.toLowerCase().includes(q) ||
                                  (p.process || "").toLowerCase().includes(q) ||
                                  p.proto.toLowerCase().includes(q)
                                );
                              })
                              .map((p, idx) => {
                                const endpoint = formatEndpoint(p.address, p.port);
                                const isTcp = p.proto.toLowerCase().startsWith("tcp");
                                return (
                                  <div key={`${p.proto}-${p.address}-${p.port}-${idx}`}>
                                    <button
                                      type="button"
                                      title={
                                        en
                                          ? `Inspect ${p.proto.toUpperCase()} ${endpoint}`
                                          : `只读排查 ${p.proto.toUpperCase()} ${endpoint}`
                                      }
                                      onClick={() => analyzePort(p)}
                                      className="flex w-full items-center gap-1.5 rounded-md border border-edge/80 bg-bg/60 px-2 py-1.5 text-left transition-colors hover:border-white/[0.16] hover:bg-raised/60"
                                    >
                                      <span className="shrink-0 rounded bg-raised px-1 py-0.5 font-mono text-[9.5px] text-neutral-300 uppercase">
                                        {p.proto}
                                      </span>
                                      <span className="min-w-0 flex-1 truncate font-mono text-[10.5px] text-neutral-100 tabular-nums">
                                        {endpoint}
                                      </span>
                                      <span
                                        className="max-w-[40%] shrink-0 truncate font-mono text-[10px] text-weak"
                                        title={p.process || undefined}
                                      >
                                        {p.process || tr(en, "v27.hosts.unknown")}
                                      </span>
                                    </button>
                                    {isTcp && tab.kind === "ssh" && (
                                      <div className="mt-0.5 flex justify-end gap-1 px-1">
                                        <button
                                          type="button"
                                          disabled={forwardingPort === p.port}
                                          onClick={() => {
                                            setForwardingPort(p.port);
                                            void ipc
                                              .sshTunnelStart(
                                                tab.sessionId,
                                                `${p.process || "port"}:${p.port}`,
                                                0,
                                                "127.0.0.1",
                                                p.port,
                                              )
                                              .then((info) => {
                                                void navigator.clipboard?.writeText(
                                                  `127.0.0.1:${info.localPort}`,
                                                );
                                                useToastStore.getState().push(
                                                  "success",
                                                  t("hosts.forwardCreated", {
                                                    local: info.localPort,
                                                    remote: p.port,
                                                  }),
                                                );
                                              })
                                              .catch((e) => useToastStore.getState().push("error", String(e)))
                                              .finally(() => setForwardingPort(null));
                                          }}
                                          className="inline-flex items-center gap-0.5 rounded border border-edge bg-panel px-1.5 py-0.5 text-[9.5px] text-weak hover:border-white/25 hover:text-neutral-100 disabled:opacity-40"
                                        >
                                          <ArrowLeftRight size={9} aria-hidden="true" />
                                          {t("hosts.forwardPort")}
                                        </button>
                                        {tab.hostId && (
                                          <button
                                            type="button"
                                            onClick={() =>
                                              openInfraTarget({
                                                destination: "infra",
                                                tab: "http",
                                                url: `http${p.port === 443 || p.port === 8443 ? "s" : ""}://127.0.0.1:${p.port}/`,
                                                channel: "ssh",
                                                sshHostId: tab.hostId ?? null,
                                              })
                                            }
                                            className="inline-flex items-center gap-0.5 rounded border border-edge bg-panel px-1.5 py-0.5 text-[9.5px] text-weak hover:border-white/20 hover:text-neutral-100"
                                          >
                                            <Globe size={9} aria-hidden="true" />
                                            {t("hosts.probePort")}
                                          </button>
                                        )}
                                      </div>
                                    )}
                                  </div>
                                );
                              })}
                          </div>
                        </>
                      )}
                    </div>
                  )}

                  {(detailGpus.length > 0 || formattedFd || detailNetStats) && (
                    <div className="space-y-1.5 border-t border-edge/80 pt-2">
                      {detailGpus.length > 0 && (
                        <div className="space-y-1">
                          <div className="text-[10px] font-semibold uppercase text-weak">
                            {t("shellParity.monitorGpu")}
                          </div>
                          {detailGpus.map((gpu) => (
                            <div
                              key={gpu.index}
                              className="rounded-md border border-edge/80 bg-bg/60 px-2 py-1.5 font-mono text-[10px] text-neutral-200"
                            >
                              <div className="truncate font-medium">
                                GPU {gpu.index}: {gpu.name}
                              </div>
                              <div className="mt-0.5 text-weak">
                                {[
                                  gpu.utilizationPct != null ? `${Math.round(gpu.utilizationPct)}%` : null,
                                  gpu.memoryUsedMb != null && gpu.memoryTotalMb != null
                                    ? `${Math.round(gpu.memoryUsedMb)}/${Math.round(gpu.memoryTotalMb)} MiB`
                                    : null,
                                  gpu.temperatureC != null ? `${Math.round(gpu.temperatureC)}°C` : null,
                                  gpu.powerDrawW != null ? `${gpu.powerDrawW.toFixed(0)}W` : null,
                                ]
                                  .filter(Boolean)
                                  .join(" · ")}
                              </div>
                            </div>
                          ))}
                        </div>
                      )}
                      {formattedFd && (
                        <div className="rounded-md border border-edge/80 bg-bg/60 px-2 py-1.5 text-[10px]">
                          <div className="flex items-center justify-between gap-2">
                            <span className="text-weak">{t("shellParity.monitorFdLimits")}</span>
                            <span className="font-mono tabular-nums text-neutral-200">
                              {formattedFd.primary}
                            </span>
                          </div>
                          {formattedFd.secondary && (
                            <div className="mt-0.5 text-right font-mono text-[9.5px] tabular-nums text-weak">
                              {formattedFd.secondary}
                            </div>
                          )}
                        </div>
                      )}
                      {detailNetStats && (
                        <div className="rounded-md border border-edge/80 bg-bg/60 px-2 py-1.5 text-[10px]">
                          <div className="mb-1 flex items-center justify-between gap-2 text-weak">
                            <span>{t("shellParity.monitorNetStats")}</span>
                            {typeof detailNetStats.total === "number" && detailNetStats.total > 0 && (
                              <span className="font-mono text-[9.5px] tabular-nums">
                                TOTAL {detailNetStats.total.toLocaleString()}
                              </span>
                            )}
                          </div>
                          <div className="grid grid-cols-4 gap-1 text-center font-mono tabular-nums">
                            <div>
                              <div className="text-[9px] text-weak">ESTAB</div>
                              <div className="text-neutral-100">{detailNetStats.established ?? 0}</div>
                            </div>
                            <div>
                              <div className="text-[9px] text-weak">LISTEN</div>
                              <div className="text-neutral-100">{detailNetStats.listen ?? 0}</div>
                            </div>
                            <div>
                              <div className="text-[9px] text-weak">TIME_W</div>
                              <div className="text-neutral-300">{detailNetStats.timeWait ?? 0}</div>
                            </div>
                            <div>
                              <div className="text-[9px] text-weak">UDP</div>
                              <div className="text-neutral-300">{detailNetStats.udp ?? 0}</div>
                            </div>
                          </div>
                        </div>
                      )}
                    </div>
                  )}

                  <div className="flex items-center justify-between border-t border-edge/80 pt-2 text-[9.5px] text-weak/80">
                    <span>
                      {en
                        ? `${detailMounts.length} mounts · ${detailPorts.length} ports`
                        : `${detailMounts.length} 个挂载 · ${detailPorts.length} 个监听端口`}
                    </span>
                    <span className="font-mono tabular-nums">
                      {new Date(details.timestamp).toLocaleTimeString()}
                    </span>
                  </div>
                </div>
              ) : manual ? null : (
                <p className="py-3 text-center text-[10.5px] text-weak">
                  {tr(en, "v27.hosts.clickRefreshToCollectDeep")}
                </p>
              )}
            </div>
          )}
        </section>

        {/* Smart AI Diagnostics */}
        <section className="space-y-2 rounded-lg border border-edge bg-panel p-2.5">
          <div className="flex items-center gap-1.5 text-[11px] font-semibold text-neutral-200">
            <Bot size={12} className="text-neutral-400" aria-hidden="true" />
            <span>{t("hosts.aiReadOnlyDiagnostics")}</span>
          </div>
          {diskWarning && (
            <p className="text-[11px] leading-4 text-warn">{t("hosts.rootDiskUtilizationIsHigh")}</p>
          )}

          <button
            type="button"
            disabled={!sample || !connected}
            onClick={analyzeDisk}
            className={`flex w-full items-center justify-center gap-2 rounded-md border px-3 py-1.5 text-xs font-medium transition-colors disabled:opacity-40 ${
              diskWarning
                ? "border-warn/40 bg-warn/15 text-warn hover:border-warn/55 hover:bg-warn/22"
                : "border-edge bg-raised text-neutral-100 hover:border-white/[0.2] hover:bg-white/[0.1]"
            }`}
          >
            <ConchLogo size={15} />
            {t("hosts.analyzeDiskUsage")}
          </button>

          <div className="grid grid-cols-3 gap-1 pt-0.5">
            <button
              type="button"
              disabled={!sample || !connected}
              onClick={analyzeCpu}
              className="rounded-md border border-edge bg-bg/70 px-1.5 py-1.5 text-[10.5px] text-neutral-300 transition-colors hover:border-white/[0.18] hover:bg-raised hover:text-neutral-100 disabled:opacity-40"
            >
              {t("hosts.topCpu")}
            </button>
            <button
              type="button"
              disabled={!sample || !connected}
              onClick={analyzeMem}
              className="rounded-md border border-edge bg-bg/70 px-1.5 py-1.5 text-[10.5px] text-neutral-300 transition-colors hover:border-white/[0.18] hover:bg-raised hover:text-neutral-100 disabled:opacity-40"
            >
              {t("hosts.topMem")}
            </button>
            <button
              type="button"
              disabled={!sample || !connected}
              onClick={analyzeNet}
              className="rounded-md border border-edge bg-bg/70 px-1.5 py-1.5 text-[10.5px] text-neutral-300 transition-colors hover:border-white/[0.18] hover:bg-raised hover:text-neutral-100 disabled:opacity-40"
            >
              {t("hosts.portsLoad")}
            </button>
          </div>
          <button
            type="button"
            disabled={!connected}
            onClick={() => setHostOpsOpen(true)}
            className="flex w-full items-center justify-center gap-1.5 rounded-md border border-edge bg-bg/80 px-2.5 py-1.5 text-[11px] font-medium text-neutral-200 transition-colors hover:border-white/[0.18] hover:bg-raised hover:text-neutral-100 disabled:opacity-40"
          >
            <Server size={12} className="text-neutral-400" />
            {t("hostOps.title")} · {t("hostOps.tabProxy")} / {t("hostOps.tabTls")}
          </button>
        </section>
      </div>

      {manual && (
        <p className="shrink-0 border-t border-edge px-3 py-2 text-[10px] text-weak">
          {t("hosts.manualShellSampling")}
        </p>
      )}
      {largeFilesRoot && (
        <SftpLargeFilesModal
          sid={tab.sessionId}
          initialPath={largeFilesRoot}
          onClose={() => setLargeFilesRoot(null)}
        />
      )}
      {hostOpsOpen && (
        <HostOpsModal
          sid={tab.sessionId}
          hostId={tab.hostId}
          hostLabel={tab.title}
          onClose={() => setHostOpsOpen(false)}
        />
      )}
    </aside>
  );
}
