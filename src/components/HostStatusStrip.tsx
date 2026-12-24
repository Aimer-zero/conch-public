import { useEffect, useState } from "react";
import { Activity, ArrowDown, ArrowUp, Cpu, HardDrive, MemoryStick, X } from "lucide-react";
import { ipc } from "../lib/ipc";
import { capacity, cpuUsage, utilization, type HostSample } from "../lib/hostStatus";
import { bytes, rates, type MonitorSample } from "../lib/monitor";
import { useI18n } from "../lib/i18n";
import { readTerminalPrefs, TERMINAL_PREFS_EVENT, writeTerminalPrefs } from "../lib/terminalPrefs";
import type { Tab } from "../stores/sessions";

interface Props {
  tab: Tab;
  active: boolean;
  /** Pause strip polling when the full side HostStatusPanel is already open. */
  panelOpen: boolean;
  onOpenPanel: () => void;
}

function MicroBar({
  value,
  warn,
  critical = false,
}: {
  value: number | null;
  warn: boolean;
  critical?: boolean;
}) {
  const fill = critical ? "bg-danger" : warn ? "bg-warn" : "bg-neutral-300/80";
  return (
    <span
      className="hidden h-1 w-8 overflow-hidden rounded-full bg-white/[0.08] sm:inline-block"
      aria-hidden="true"
    >
      <span
        className={`block h-full rounded-full transition-all duration-300 ${fill}`}
        style={{ width: `${value ?? 0}%` }}
      />
    </span>
  );
}

export function HostStatusStrip({ tab, active, panelOpen, onOpenPanel }: Props) {
  const { t } = useI18n();
  const [enabled, setEnabled] = useState(() => readTerminalPrefs().hostStatusStrip);
  const [sample, setSample] = useState<HostSample | null>(null);
  const [cpu, setCpu] = useState<number | null>(null);
  const [net, setNet] = useState<{ rx: number | null; tx: number | null }>({ rx: null, tx: null });
  const [foreground, setForeground] = useState(!document.hidden);

  useEffect(() => {
    const syncPrefs = () => setEnabled(readTerminalPrefs().hostStatusStrip);
    const onVis = () => setForeground(!document.hidden);
    window.addEventListener(TERMINAL_PREFS_EVENT, syncPrefs);
    document.addEventListener("visibilitychange", onVis);
    return () => {
      window.removeEventListener(TERMINAL_PREFS_EVENT, syncPrefs);
      document.removeEventListener("visibilitychange", onVis);
    };
  }, []);

  const connected = tab.status === "open" && tab.kind === "ssh";
  const shouldPoll = enabled && connected && !tab.singlePty && active && foreground && !panelOpen;

  useEffect(() => {
    if (!connected || tab.singlePty) {
      setSample(null);
      setCpu(null);
      setNet({ rx: null, tx: null });
    }
  }, [connected, tab.sessionId, tab.singlePty]);

  useEffect(() => {
    if (!shouldPoll) return;
    let disposed = false;
    let previous: MonitorSample | null = null;
    let timer: ReturnType<typeof setTimeout> | undefined;
    let execId: string | null = null;

    const poll = async () => {
      if (disposed || execId) return;
      execId = crypto.randomUUID();
      try {
        const next = await ipc.monitorSample(tab.sessionId, execId);
        if (disposed) return;
        setNet(rates(next, previous ?? undefined));
        setCpu(cpuUsage(previous, next));
        previous = next;
        setSample(next);
      } catch {
        if (!disposed) {
          previous = null;
          setSample(null);
          setCpu(null);
          setNet({ rx: null, tx: null });
        }
      } finally {
        execId = null;
        if (!disposed) timer = setTimeout(() => void poll(), 10_000);
      }
    };
    void poll();
    return () => {
      disposed = true;
      clearTimeout(timer);
      if (execId) void ipc.execAbort(tab.sessionId, execId).catch(() => {});
    };
  }, [tab.sessionId, shouldPoll]);

  if (!enabled || !connected) return null;

  const memPct = utilization(sample?.memoryUsed, sample?.memoryTotal);
  const diskPct = utilization(
    sample?.diskUsed,
    sample?.diskUsed != null && sample.diskAvailable != null ? sample.diskUsed + sample.diskAvailable : null,
  );
  const cpuWarn = cpu !== null && cpu >= 85;
  const cpuCrit = cpu !== null && cpu >= 95;
  const diskWarn = diskPct !== null && diskPct >= 85;
  const diskCrit = diskPct !== null && diskPct >= 95;
  const memWarn = memPct !== null && memPct >= 88;
  const memCrit = memPct !== null && memPct >= 95;

  const stateText = (crit: boolean, warn: boolean) =>
    crit ? "text-danger" : warn ? "text-warn" : "text-neutral-200";
  const stateIcon = (crit: boolean, warn: boolean) =>
    crit ? "text-danger" : warn ? "text-warn" : "text-weak";

  return (
    <div
      data-host-status-strip
      className="flex h-7 shrink-0 items-center gap-3 overflow-x-auto border-t border-edge bg-sidebar px-3 font-mono text-[10.5px] text-weak select-none"
    >
      <button
        type="button"
        onClick={onOpenPanel}
        title={t("hosts.expandFullHostStatusPanel")}
        className="flex min-w-0 items-center gap-3.5 transition-colors hover:text-neutral-100"
      >
        {tab.singlePty ? (
          <span>{t("hosts.manualHostStatus")}</span>
        ) : (
          <>
            <span className="inline-flex shrink-0 items-center gap-1.5">
              <Cpu size={11} className={stateIcon(cpuCrit, cpuWarn)} aria-hidden="true" />
              <span>CPU</span>
              <MicroBar value={cpu} warn={cpuWarn} critical={cpuCrit} />
              <strong className={`font-medium tabular-nums ${stateText(cpuCrit, cpuWarn)}`}>
                {cpu === null ? "—" : `${Math.round(cpu)}%`}
              </strong>
            </span>

            <span className="inline-flex shrink-0 items-center gap-1.5">
              <MemoryStick size={11} className={stateIcon(memCrit, memWarn)} aria-hidden="true" />
              <span>MEM</span>
              <MicroBar value={memPct} warn={memWarn} critical={memCrit} />
              <strong className={`font-medium tabular-nums ${stateText(memCrit, memWarn)}`}>
                {memPct === null
                  ? "—"
                  : `${capacity(sample?.memoryUsed)}/${capacity(sample?.memoryTotal)} (${Math.round(memPct)}%)`}
              </strong>
            </span>

            <span className="inline-flex shrink-0 items-center gap-1.5">
              <HardDrive size={11} className={stateIcon(diskCrit, diskWarn)} aria-hidden="true" />
              <span>DISK</span>
              <MicroBar value={diskPct} warn={diskWarn} critical={diskCrit} />
              <strong className={`font-medium tabular-nums ${stateText(diskCrit, diskWarn)}`}>
                {diskPct === null ? "—" : `${Math.round(diskPct)}%`}
              </strong>
            </span>

            <span className="hidden shrink-0 items-center gap-2 border-l border-edge pl-3 sm:inline-flex">
              <span className="inline-flex items-center gap-0.5 tabular-nums text-neutral-300">
                <ArrowDown size={10} className="text-ok/80" aria-hidden="true" />
                {net.rx === null ? "—" : `${bytes(net.rx)}/s`}
              </span>
              <span className="inline-flex items-center gap-0.5 tabular-nums text-neutral-300">
                <ArrowUp size={10} className="text-neutral-400" aria-hidden="true" />
                {net.tx === null ? "—" : `${bytes(net.tx)}/s`}
              </span>
            </span>

            {sample?.load != null && (
              <span className="hidden shrink-0 items-center gap-1 border-l border-edge pl-3 md:inline-flex">
                <Activity size={11} className="text-weak" aria-hidden="true" />
                <span className="text-neutral-300">load {sample.load.toFixed(2)}</span>
              </span>
            )}
          </>
        )}
      </button>

      <button
        type="button"
        aria-label={t("hosts.hideBottomHostMonitorStrip")}
        title={t("hosts.hideStatusStripReEnable")}
        onClick={() => writeTerminalPrefs({ hostStatusStrip: false })}
        className="ml-auto shrink-0 rounded p-0.5 text-weak transition-colors hover:bg-raised hover:text-neutral-200"
      >
        <X size={11} />
      </button>
    </div>
  );
}
