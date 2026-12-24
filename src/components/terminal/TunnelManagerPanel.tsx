import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  ArrowLeft,
  ArrowRight,
  Cable,
  Check,
  Copy,
  Globe,
  Laptop,
  Loader2,
  Lock,
  Play,
  Plus,
  RefreshCw,
  Server,
  Square,
  Trash2,
  Zap,
} from "lucide-react";
import { ipc } from "../../lib/ipc";
import type { Host, TunnelMode } from "../../lib/types";
import { useSessionStore } from "../../stores/sessions";
import { useToastStore } from "../../stores/toast";
import { Select } from "../Select";
import { useI18nStore, tr } from "../../lib/i18n";

interface TunnelInfo {
  id: string;
  sid: string;
  label: string;
  mode: string;
  localPort: number;
  remoteHost: string;
  remotePort: number;
  activeConns: number;
  totalConns?: number;
  bytesTx?: number;
  bytesRx?: number;
  createdAt: string;
}

function fmtBytes(n = 0): string {
  if (n < 1024) return `${n} B`;
  if (n < 1024 ** 2) return `${(n / 1024).toFixed(1)} KiB`;
  if (n < 1024 ** 3) return `${(n / 1024 ** 2).toFixed(1)} MiB`;
  return `${(n / 1024 ** 3).toFixed(2)} GiB`;
}

interface SavedTunnelConfig {
  id: string;
  hostId: number;
  label: string;
  mode: TunnelMode;
  localPort: number;
  remoteHost: string;
  remotePort: number;
  autoStart: boolean;
  createdAt: string;
}

type RulesFilter = "all" | "active" | "saved";

const QUICK_SERVICES: { label: string; mode: TunnelMode; remotePort: number; localPort: number }[] = [
  { label: "MySQL", mode: "local", remotePort: 3306, localPort: 13306 },
  { label: "PostgreSQL", mode: "local", remotePort: 5432, localPort: 15432 },
  { label: "Redis", mode: "local", remotePort: 6379, localPort: 16379 },
  { label: "k3s API", mode: "local", remotePort: 6443, localPort: 16443 },
  { label: "Webhook (-R)", mode: "remote", remotePort: 18080, localPort: 3000 },
  { label: "SOCKS5", mode: "socks5", remotePort: 0, localPort: 10808 },
];

function TunnelFlowDiagram({
  mode,
  localPort,
  remoteHost,
  remotePort,
  en,
  live,
}: {
  mode: string;
  localPort: number;
  remoteHost: string;
  remotePort: number;
  en: boolean;
  live?: boolean;
}) {
  const isSocks = mode === "socks5" || mode === "dynamic";
  const isRemote = mode === "remote";
  const localPortLabel = localPort ? String(localPort) : tr(en, "hosts.auto");
  const targetHost = remoteHost || "127.0.0.1";

  const accentBorder = isRemote
    ? "border-warn/30 bg-warn/[0.08] text-warn"
    : "border-white/[0.12] bg-white/[0.05] text-neutral-100";
  const lineTone = isRemote ? "text-warn/80" : "text-neutral-400";

  return (
    <div className="flex flex-wrap items-center gap-1.5 pt-0.5 font-mono text-[11px] tabular-nums">
      {isSocks ? (
        <>
          <span
            className={`inline-flex items-center gap-1.5 rounded-lg border px-2 py-1 select-text ${accentBorder}`}
          >
            <Laptop size={11} className="shrink-0 opacity-80" aria-hidden="true" />
            <span className="font-sans text-[10px] opacity-80">{tr(en, "common.local")}</span>
            <span>{`socks5h://127.0.0.1:${localPortLabel}`}</span>
          </span>
          <span aria-hidden="true" className={`inline-flex items-center gap-1 px-0.5 ${lineTone}`}>
            <span className="inline-block w-3 border-t border-dashed border-current opacity-60" />
            <span
              className={`inline-flex items-center gap-0.5 rounded-full border px-1.5 py-0.5 text-[9px] font-semibold tracking-wider uppercase ${live ? "border-ok/35 bg-ok/12 text-ok" : "border-white/[0.1] bg-white/[0.04] text-weak"}`}
            >
              <Lock size={8} />
              SSH
            </span>
            <ArrowRight size={12} className="shrink-0" />
          </span>
          <span className="inline-flex items-center gap-1.5 rounded-lg border border-white/[0.09] bg-white/[0.04] px-2 py-1 text-neutral-200">
            <Globe size={11} className="shrink-0 text-neutral-300" aria-hidden="true" />
            <span className="font-sans text-[11px]">{tr(en, "hosts.dynamicProxy")}</span>
          </span>
        </>
      ) : isRemote ? (
        <>
          <span
            className={`inline-flex items-center gap-1.5 rounded-lg border px-2 py-1 select-text ${accentBorder}`}
          >
            <Server size={11} className="shrink-0 opacity-80" aria-hidden="true" />
            <span>{tr(en, "hosts.remote", { remotePort })}</span>
          </span>
          <span aria-hidden="true" className={`inline-flex items-center gap-1 px-0.5 ${lineTone}`}>
            <ArrowLeft size={11} className="shrink-0 opacity-75" />
            <span
              className={`inline-flex items-center gap-0.5 rounded-full border px-1.5 py-0.5 text-[9px] font-semibold tracking-wider uppercase ${live ? "border-ok/35 bg-ok/12 text-ok" : "border-white/[0.1] bg-white/[0.04] text-weak"}`}
            >
              <Lock size={8} />
              SSH
            </span>
            <ArrowRight size={12} className="shrink-0" />
          </span>
          <span className="inline-flex items-center gap-1.5 rounded-lg border border-white/[0.09] bg-white/[0.04] px-2 py-1 text-neutral-200 select-text">
            <Laptop size={11} className="shrink-0 text-neutral-300" aria-hidden="true" />
            <span className="font-sans text-[10px] text-weak">{tr(en, "common.local")}</span>
            <span>{`${targetHost}:${localPortLabel}`}</span>
          </span>
          <span className="sr-only">{`远端 :${remotePort} → ${targetHost}:${localPortLabel}`}</span>
        </>
      ) : (
        <>
          <span
            className={`inline-flex items-center gap-1.5 rounded-lg border px-2 py-1 select-text ${accentBorder}`}
          >
            <Laptop size={11} className="shrink-0 opacity-80" aria-hidden="true" />
            <span className="font-sans text-[10px] opacity-80">{tr(en, "common.local")}</span>
            <span>{`127.0.0.1:${localPortLabel}`}</span>
          </span>
          <span aria-hidden="true" className={`inline-flex items-center gap-1 px-0.5 ${lineTone}`}>
            <span className="inline-block w-3 border-t border-dashed border-current opacity-60" />
            <span
              className={`inline-flex items-center gap-0.5 rounded-full border px-1.5 py-0.5 text-[9px] font-semibold tracking-wider uppercase ${live ? "border-ok/35 bg-ok/12 text-ok" : "border-white/[0.1] bg-white/[0.04] text-weak"}`}
            >
              <Lock size={8} />
              SSH
            </span>
            <ArrowRight size={12} className="shrink-0" />
          </span>
          <span className="inline-flex items-center gap-1.5 rounded-lg border border-white/[0.09] bg-white/[0.04] px-2 py-1 text-neutral-200 select-text">
            <Server size={11} className="shrink-0 text-neutral-300" aria-hidden="true" />
            <span className="font-sans text-[10px] text-weak">{tr(en, "hosts.remote2")}</span>
            <span>{`${targetHost}:${remotePort}`}</span>
          </span>
        </>
      )}
    </div>
  );
}

/** Compact live route visualizer inside the right-side builder (uses split spans so test queries on live tunnels stay unambiguous). */
function BuilderRoutePreview({
  mode,
  localPort,
  remoteHost,
  remotePort,
  hostLabel,
  en,
}: {
  mode: TunnelMode;
  localPort: string;
  remoteHost: string;
  remotePort: string;
  hostLabel: string;
  en: boolean;
}) {
  const lp = localPort && localPort !== "0" ? localPort : tr(en, "hosts.auto");
  const rp = remotePort || "3306";
  const rh = remoteHost.trim() || "127.0.0.1";
  const isRemote = mode === "remote";
  const isSocks = mode === "socks5";

  return (
    <div
      aria-hidden="true"
      className="flex flex-wrap items-center justify-between gap-2 rounded-lg border border-white/[0.07] bg-white/[0.025] px-3 py-2.5 font-mono text-[11px] tabular-nums"
    >
      <div className="flex items-center gap-1.5 text-neutral-100">
        {isRemote ? (
          <>
            <Server size={12} className="shrink-0 text-warn" />
            <span className="font-sans text-[10.5px] text-warn">{tr(en, "hosts.remote2")}</span>
            <span>:</span>
            <span>{rp}</span>
          </>
        ) : (
          <>
            <Laptop size={12} className="shrink-0 text-accent" />
            <span className="font-sans text-[10.5px] text-weak">
              {isSocks ? "SOCKS5" : tr(en, "common.local")}
            </span>
            <span>:</span>
            <span>{lp}</span>
          </>
        )}
      </div>

      <div className="flex items-center gap-1 text-weak">
        <span className="inline-block w-3 border-t border-dashed border-white/25" />
        <span className="inline-flex max-w-[120px] items-center gap-1 rounded-full border border-accent/30 bg-accent/10 px-2 py-0.5 font-sans text-[10px] font-medium text-blue-200">
          <Lock size={9} className="shrink-0" />
          <span className="truncate">{hostLabel || "SSH"}</span>
        </span>
        <ArrowRight size={11} className="shrink-0 text-neutral-400" />
      </div>

      <div className="flex items-center gap-1.5 text-neutral-200">
        {isSocks ? (
          <>
            <Globe size={12} className="shrink-0 text-neutral-300" />
            <span className="font-sans text-[10.5px]">{tr(en, "hosts.dynamicProxy")}</span>
          </>
        ) : isRemote ? (
          <>
            <Laptop size={12} className="shrink-0 text-neutral-300" />
            <span>{rh}</span>
            <span>:</span>
            <span>{lp}</span>
          </>
        ) : (
          <>
            <Server size={12} className="shrink-0 text-neutral-300" />
            <span>{rh}</span>
            <span>:</span>
            <span>{rp}</span>
          </>
        )}
      </div>
    </div>
  );
}

export function TunnelManagerPanel({
  hosts = [],
  onConnectHost,
  connectingHostIds = [],
}: {
  hosts?: Host[];
  onConnectHost?: (host: Host) => Promise<string | null>;
  connectingHostIds?: number[];
} = {}) {
  const t = useI18nStore((s) => s.t);
  const en = useI18nStore((s) => s.locale) === "en";
  const tabs = useSessionStore((s) => s.tabs);
  const sshTabs = useMemo(() => tabs.filter((tab) => tab.kind === "ssh" && tab.status === "open"), [tabs]);
  const pushToast = useToastStore((s) => s.push);

  const [tunnels, setTunnels] = useState<TunnelInfo[]>([]);
  const [configs, setConfigs] = useState<SavedTunnelConfig[]>([]);
  const [rulesFilter, setRulesFilter] = useState<RulesFilter>("all");
  const [selectedTarget, setSelectedTarget] = useState("");
  const [mode, setMode] = useState<TunnelMode>("local");
  const [label, setLabel] = useState("");
  const [localPort, setLocalPort] = useState("0");
  const [remoteHost, setRemoteHost] = useState("127.0.0.1");
  const [remotePort, setRemotePort] = useState("3306");
  const [autoStart, setAutoStart] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [copiedKey, setCopiedKey] = useState<string | null>(null);
  const copyTimerRef = useRef<number | null>(null);
  const aliveRef = useRef(true);

  useEffect(() => {
    aliveRef.current = true;
    return () => {
      aliveRef.current = false;
      if (copyTimerRef.current !== null) window.clearTimeout(copyTimerRef.current);
    };
  }, []);

  const targetOptions = useMemo(() => {
    const connectedHostIds = new Set(sshTabs.map((tab) => tab.hostId).filter((id): id is number => !!id));
    const opts: Array<{ value: string; label: string }> = [];
    for (const tab of sshTabs) {
      opts.push({
        value: `tab:${tab.id}`,
        label: hosts.length > 0 ? `${tab.title} (${t("tunnelUi.hostOnline")})` : tab.title,
      });
    }
    for (const h of hosts) {
      if (connectedHostIds.has(h.id)) continue;
      opts.push({
        value: `host:${h.id}`,
        label: `${h.alias || h.host} · ${t("tunnelUi.hostAutoConnect")}`,
      });
    }
    return opts;
  }, [sshTabs, hosts, t]);

  useEffect(() => {
    if (!targetOptions.some((o) => o.value === selectedTarget)) {
      setSelectedTarget(targetOptions[0]?.value ?? "");
    }
  }, [targetOptions, selectedTarget]);

  const activeTab = useMemo(() => {
    if (!selectedTarget.startsWith("tab:")) return undefined;
    const id = selectedTarget.slice(4);
    return sshTabs.find((tab) => tab.id === id);
  }, [selectedTarget, sshTabs]);

  const selectedOfflineHost = useMemo(() => {
    if (!selectedTarget.startsWith("host:")) return undefined;
    const id = Number(selectedTarget.slice(5));
    return hosts.find((h) => h.id === id);
  }, [selectedTarget, hosts]);

  const resolvedHostId = activeTab?.hostId ?? selectedOfflineHost?.id ?? 0;
  const selectedHostLabel = activeTab?.title ?? selectedOfflineHost?.alias ?? selectedOfflineHost?.host ?? "";

  const copyAddress = (key: string, text: string) => {
    void navigator.clipboard.writeText(text).then(
      () => {
        if (!aliveRef.current) return;
        setCopiedKey(key);
        if (copyTimerRef.current !== null) window.clearTimeout(copyTimerRef.current);
        copyTimerRef.current = window.setTimeout(() => {
          if (aliveRef.current) setCopiedKey((cur) => (cur === key ? null : cur));
        }, 1800);
        pushToast("success", tr(en, "hosts.copied", { text }));
      },
      (e) => pushToast("error", tr(en, "common.copyFailed", { error: String(e) })),
    );
  };

  const refresh = useCallback(async () => {
    try {
      const [list, saved] = await Promise.all([
        ipc.sshTunnelList(),
        ipc.sshTunnelConfigList(null).catch(() => []),
      ]);
      if (!aliveRef.current) return;
      setTunnels(Array.isArray(list) ? list : []);
      setConfigs(Array.isArray(saved) ? saved : []);
      setError("");
    } catch (e) {
      if (aliveRef.current) setError(String(e));
    }
  }, []);

  useEffect(() => {
    void refresh();
    const timer = window.setInterval(() => {
      if (!document.hidden) void refresh();
    }, 5000);
    const onVisible = () => {
      if (!document.hidden) void refresh();
    };
    document.addEventListener("visibilitychange", onVisible);
    return () => {
      window.clearInterval(timer);
      document.removeEventListener("visibilitychange", onVisible);
    };
  }, [refresh]);

  const tabForConfig = (cfg: { hostId?: number }) =>
    cfg.hostId && cfg.hostId > 0 ? sshTabs.find((tab) => tab.hostId === cfg.hostId) : activeTab;

  async function ensureSessionTab(cfg?: { hostId?: number }) {
    const existing = cfg ? tabForConfig(cfg) : activeTab;
    if (existing) return existing;
    const hostToConnect = cfg?.hostId ? hosts.find((h) => h.id === cfg.hostId) : selectedOfflineHost;
    if (hostToConnect && onConnectHost) {
      const openedTabId = await onConnectHost(hostToConnect);
      if (openedTabId) {
        const opened = useSessionStore
          .getState()
          .tabs.find((tab) => tab.id === openedTabId && tab.status === "open");
        if (opened) {
          setSelectedTarget(`tab:${opened.id}`);
          return opened;
        }
      }
    }
    return undefined;
  }

  async function startTunnel(cfg?: {
    hostId?: number;
    mode: TunnelMode;
    label: string;
    localPort: number;
    remoteHost: string;
    remotePort: number;
  }) {
    if (busy) return;
    const m = cfg ? cfg.mode : mode;
    const lp = cfg ? cfg.localPort : Number(localPort || 0);
    const rp = cfg ? cfg.remotePort : Number(remotePort);
    const rh = (cfg ? cfg.remoteHost : remoteHost).trim() || "127.0.0.1";
    const invalidLocal =
      m === "remote"
        ? !Number.isInteger(lp) || lp < 1 || lp > 65535
        : !Number.isInteger(lp) || lp < 0 || lp > 65535;
    const invalidRemote =
      (m === "local" || m === "remote") && (!Number.isInteger(rp) || rp < 1 || rp > 65535);
    if (invalidLocal || invalidRemote) {
      setError(
        m === "remote" ? tr(en, "hosts.tunnelInvalidRemotePorts") : tr(en, "hosts.tunnelInvalidLocalPorts"),
      );
      return;
    }

    setBusy(true);
    setError("");
    try {
      const targetTab = await ensureSessionTab(cfg);
      if (!targetTab) {
        const msg =
          cfg?.hostId && cfg.hostId > 0
            ? tr(en, "hosts.tunnelBoundHostDisconnected")
            : tr(en, "hosts.tunnelConnectOneHostFirst");
        setError(msg);
        pushToast("error", msg);
        return;
      }
      const lb =
        (cfg ? cfg.label : label).trim() ||
        (m === "socks5"
          ? `${targetTab.title} · SOCKS5`
          : m === "remote"
            ? `${targetTab.title} · -R :${rp}`
            : `${targetTab.title} · ${rh}:${rp}`);
      const info =
        m === "socks5"
          ? await ipc.sshTunnelStartSocks5(targetTab.sessionId, lb, lp)
          : m === "remote"
            ? await ipc.sshTunnelStartRemote(targetTab.sessionId, lb, rp, rh, lp)
            : await ipc.sshTunnelStart(targetTab.sessionId, lb, lp, rh, rp);
      pushToast(
        "success",
        m === "socks5"
          ? `SOCKS5 代理已启动：socks5h://127.0.0.1:${info.localPort}`
          : m === "remote"
            ? `远端转发已启动：远端 :${info.remotePort} → ${info.remoteHost}:${info.localPort}`
            : `隧道已启动：127.0.0.1:${info.localPort} → ${info.remoteHost}:${info.remotePort}`,
      );
      await refresh();
    } catch (e) {
      if (aliveRef.current) setError(String(e));
    } finally {
      if (aliveRef.current) setBusy(false);
    }
  }

  async function stopTunnel(id: string) {
    setBusy(true);
    setError("");
    try {
      await ipc.sshTunnelStop(id);
      await refresh();
      pushToast("success", "已停止端口转发隧道");
    } catch (e) {
      if (aliveRef.current) setError(String(e));
    } finally {
      if (aliveRef.current) setBusy(false);
    }
  }

  async function handleSaveConfig() {
    const lp = Number(localPort || 0);
    const rp = mode === "socks5" ? 0 : Number(remotePort);
    const invalidLocal =
      mode === "remote"
        ? !Number.isInteger(lp) || lp < 1 || lp > 65535
        : !Number.isInteger(lp) || lp < 0 || lp > 65535;
    if (
      invalidLocal ||
      ((mode === "local" || mode === "remote") && (!Number.isInteger(rp) || rp < 1 || rp > 65535))
    ) {
      setError("端口范围无效");
      return;
    }
    setBusy(true);
    setError("");
    try {
      const saved = await ipc.sshTunnelConfigSave({
        hostId: resolvedHostId,
        label:
          label.trim() ||
          (mode === "socks5"
            ? `SOCKS5 :${lp || "auto"}`
            : mode === "remote"
              ? `-R :${rp} → ${lp}`
              : `${remoteHost.trim() || "127.0.0.1"}:${rp}`),
        mode,
        localPort: lp,
        remoteHost: mode === "socks5" ? "" : remoteHost.trim() || "127.0.0.1",
        remotePort: rp,
        autoStart: resolvedHostId > 0 ? autoStart : false,
      });
      await refresh();
      pushToast("success", `已保存隧道配置「${saved.label}」${saved.autoStart ? "（随主机自动拉起）" : ""}`);
    } catch (e) {
      if (aliveRef.current) setError(String(e));
    } finally {
      if (aliveRef.current) setBusy(false);
    }
  }

  async function toggleAutoStart(cfg: SavedTunnelConfig) {
    if (busy) return;
    setBusy(true);
    setError("");
    try {
      await ipc.sshTunnelConfigSave({
        id: cfg.id,
        hostId: cfg.hostId,
        label: cfg.label,
        mode: cfg.mode,
        localPort: cfg.localPort,
        remoteHost: cfg.remoteHost,
        remotePort: cfg.remotePort,
        autoStart: !cfg.autoStart,
      });
      await refresh();
    } catch (e) {
      if (aliveRef.current) setError(String(e));
    } finally {
      if (aliveRef.current) setBusy(false);
    }
  }

  async function deleteConfig(id: string) {
    if (busy) return;
    setBusy(true);
    setError("");
    try {
      await ipc.sshTunnelConfigDelete(id);
      await refresh();
    } catch (e) {
      if (aliveRef.current) setError(String(e));
    } finally {
      if (aliveRef.current) setBusy(false);
    }
  }

  const modeLabel = (m: string) =>
    m === "socks5" || m === "dynamic" ? "SOCKS5 (-D)" : m === "remote" ? "远端转发 (-R)" : "本地转发 (-L)";

  const directionHint =
    mode === "socks5"
      ? tr(en, "hosts.localSocks5DynamicProxy")
      : mode === "remote"
        ? tr(en, "hosts.remoteListenLocalTarget")
        : tr(en, "hosts.localListenRemoteTarget");

  const hostNameById = (hostId: number) => {
    const h = hosts.find((x) => x.id === hostId);
    return h?.alias || h?.host || `#${hostId}`;
  };

  const showActive = rulesFilter === "all" || rulesFilter === "active";
  const showSaved = rulesFilter === "all" || rulesFilter === "saved";
  const isConnectingSelected = selectedOfflineHost
    ? connectingHostIds.includes(selectedOfflineHost.id)
    : false;
  const canStart = Boolean(activeTab || (selectedOfflineHost && onConnectHost));
  const inputCls =
    "conch-input-glass mt-1 h-[32px] w-full rounded-lg px-2.5 text-xs text-neutral-100 placeholder:text-weak disabled:opacity-50";

  return (
    <div className="files-canvas flex min-h-0 flex-1 flex-col gap-3 overflow-hidden p-3 text-xs lg:flex-row">
      {/* Left Main Workbench: Active Tunnels + Saved Forwarding Rules */}
      <section
        aria-label={tr(en, "hosts.activeSshTunnels")}
        className="files-pane-card flex min-h-0 min-w-0 flex-1 flex-col"
      >
        <div className="flex h-11 shrink-0 items-center justify-between gap-2 border-b border-white/[0.07] px-4">
          <div className="flex min-w-0 items-center gap-2">
            <Cable size={14} className="shrink-0 text-accent/90" aria-hidden="true" />
            <span className="truncate text-[13px] font-medium text-neutral-100">
              {t("tunnelUi.rulesTitle")}
            </span>
            {tunnels.length > 0 && (
              <span className="inline-flex items-center gap-1 rounded-full bg-ok/12 px-2 py-0.5 text-[10.5px] font-medium tabular-nums text-ok">
                <span aria-hidden="true" className="h-1.5 w-1.5 rounded-full bg-ok" />
                {t("tunnelUi.runningCount", { count: tunnels.length })}
              </span>
            )}
            <span className="rounded-full border border-white/[0.08] bg-white/[0.04] px-2 py-0.5 text-[10.5px] tabular-nums text-neutral-300">
              {t("tunnelUi.savedCount", { count: configs.length })}
            </span>
          </div>

          <div className="flex shrink-0 items-center gap-2">
            <div className="ui-segmented" role="group" aria-label={t("tunnelUi.rulesTitle")}>
              {(
                [
                  { id: "all", label: t("tunnelUi.filterAll") },
                  { id: "active", label: t("tunnelUi.filterActive") },
                  { id: "saved", label: t("tunnelUi.filterSaved") },
                ] as const
              ).map((item) => (
                <button
                  key={item.id}
                  type="button"
                  aria-pressed={rulesFilter === item.id}
                  onClick={() => setRulesFilter(item.id)}
                  className="ui-segmented-item"
                >
                  {item.label}
                </button>
              ))}
            </div>
            <button
              type="button"
              onClick={() => void refresh()}
              title={tr(en, "common.refresh")}
              aria-label={tr(en, "common.refresh")}
              className="ui-icon-btn ui-icon-btn-sm"
            >
              <RefreshCw size={13} aria-hidden="true" />
            </button>
          </div>
        </div>

        <div className="min-h-0 flex-1 overflow-y-auto p-3.5">
          {tunnels.length === 0 && configs.length === 0 ? (
            <div className="flex h-full flex-col items-center justify-center px-6 py-8 text-center">
              <div className="flex h-11 w-11 items-center justify-center rounded-xl border border-white/[0.08] bg-white/[0.03] text-weak">
                <Cable size={20} aria-hidden="true" />
              </div>
              <p className="mt-3.5 text-[13.5px] font-medium text-neutral-100">{t("tunnelUi.emptyTitle")}</p>

              <div className="mt-6 grid w-full max-w-2xl gap-2.5 text-left sm:grid-cols-3">
                <button
                  type="button"
                  onClick={() => {
                    setMode("local");
                    setLabel("MySQL");
                    setLocalPort("13306");
                    setRemoteHost("127.0.0.1");
                    setRemotePort("3306");
                  }}
                  className="rounded-xl border border-white/[0.07] bg-white/[0.025] p-3 text-left transition-colors hover:border-accent/40 hover:bg-accent/[0.06]"
                >
                  <div className="flex items-center justify-between">
                    <span className="font-mono text-[11px] font-semibold text-blue-300">-L</span>
                    <span className="text-[10.5px] text-weak">{tr(en, "hosts.localForward")}</span>
                  </div>
                  <p className="mt-1.5 text-[11px] leading-relaxed text-weak">
                    {tr(en, "hosts.mapPrivateMysqlRedisOr")}
                  </p>
                </button>
                <button
                  type="button"
                  onClick={() => {
                    setMode("remote");
                    setLabel("Webhook (-R)");
                    setLocalPort("3000");
                    setRemoteHost("127.0.0.1");
                    setRemotePort("18080");
                  }}
                  className="rounded-xl border border-white/[0.07] bg-white/[0.025] p-3 text-left transition-colors hover:border-warn/40 hover:bg-warn/[0.06]"
                >
                  <div className="flex items-center justify-between">
                    <span className="font-mono text-[11px] font-semibold text-warn">-R</span>
                    <span className="text-[10.5px] text-weak">{tr(en, "hosts.remoteForward")}</span>
                  </div>
                  <p className="mt-1.5 text-[11px] leading-relaxed text-weak">
                    {tr(en, "hosts.exposeLocalDevServersOr")}
                  </p>
                </button>
                <button
                  type="button"
                  onClick={() => {
                    setMode("socks5");
                    setLabel("SOCKS5");
                    setLocalPort("10808");
                  }}
                  className="rounded-xl border border-white/[0.07] bg-white/[0.025] p-3 text-left transition-colors hover:border-accent/40 hover:bg-accent/[0.06]"
                >
                  <div className="flex items-center justify-between">
                    <span className="font-mono text-[11px] font-semibold text-neutral-200">-D</span>
                    <span className="text-[10.5px] text-weak">{tr(en, "hosts.dynamicSocks5")}</span>
                  </div>
                  <p className="mt-1.5 text-[11px] leading-relaxed text-weak">
                    {tr(en, "hosts.spinUpAnEncryptedSocks5")}
                  </p>
                </button>
              </div>
            </div>
          ) : (
            <div className="space-y-4">
              {showActive && tunnels.length > 0 && (
                <div className="space-y-2">
                  <div className="flex items-center gap-2 px-1">
                    <span aria-hidden="true" className="h-1.5 w-1.5 rounded-full bg-ok" />
                    <h3 className="text-[11.5px] font-medium text-neutral-300">
                      {tr(en, "hosts.activeTunnels", { count: tunnels.length })}
                    </h3>
                  </div>
                  <div className="space-y-2">
                    {tunnels.map((tun) => {
                      const isSocks = tun.mode === "socks5" || tun.mode === "dynamic";
                      const isRemote = tun.mode === "remote";
                      const localAddress = isSocks
                        ? `socks5://127.0.0.1:${tun.localPort}`
                        : `127.0.0.1:${tun.localPort}`;
                      const addrKey = `${tun.id}:addr`;
                      const envKey = `${tun.id}:env`;
                      const addrCopied = copiedKey === addrKey;
                      const envCopied = copiedKey === envKey;
                      return (
                        <div
                          key={tun.id}
                          className="flex flex-wrap items-center justify-between gap-3 rounded-xl border border-ok/20 bg-white/[0.025] px-4 py-3 transition-colors hover:border-ok/35 hover:bg-white/[0.04]"
                        >
                          <div className="min-w-0 space-y-2">
                            <div className="flex flex-wrap items-center gap-2">
                              <span aria-hidden="true" className="h-2 w-2 shrink-0 rounded-full bg-ok" />
                              <span className="text-[13px] font-medium text-neutral-100">{tun.label}</span>
                              <span
                                className={`rounded-md border px-1.5 py-0.5 font-mono text-[10px] ${
                                  isRemote
                                    ? "border-warn/30 bg-warn/12 text-warn"
                                    : "border-white/[0.1] bg-white/[0.05] text-neutral-300"
                                }`}
                              >
                                {modeLabel(tun.mode)}
                              </span>
                              <span className="font-mono text-[10.5px] tabular-nums text-weak">
                                活跃 {tun.activeConns} · 累计 {tun.totalConns ?? tun.activeConns}
                              </span>
                              {((tun.bytesTx ?? 0) > 0 || (tun.bytesRx ?? 0) > 0) && (
                                <span className="font-mono text-[10.5px] tabular-nums text-neutral-300">
                                  ↑{fmtBytes(tun.bytesTx)} ↓{fmtBytes(tun.bytesRx)}
                                </span>
                              )}
                            </div>
                            <TunnelFlowDiagram
                              mode={tun.mode}
                              localPort={tun.localPort}
                              remoteHost={tun.remoteHost}
                              remotePort={tun.remotePort}
                              en={en}
                              live
                            />
                          </div>
                          <div className="flex flex-wrap items-center gap-1.5">
                            <button
                              type="button"
                              onClick={() => copyAddress(addrKey, localAddress)}
                              title={tr(en, "hosts.copy", { localAddress })}
                              className={`ui-btn ui-btn-secondary ui-btn-sm ${addrCopied ? "border-ok/40 bg-ok/12 text-ok" : ""}`}
                            >
                              {addrCopied ? (
                                <Check size={11} aria-hidden="true" />
                              ) : (
                                <Copy size={11} aria-hidden="true" />
                              )}
                              {addrCopied ? tr(en, "common.copied") : tr(en, "hosts.copyAddress")}
                            </button>
                            {isSocks && (
                              <button
                                type="button"
                                onClick={() =>
                                  copyAddress(envKey, `ALL_PROXY=socks5h://127.0.0.1:${tun.localPort}`)
                                }
                                title="复制 ALL_PROXY 环境变量"
                                className={`ui-btn ui-btn-secondary ui-btn-sm ${envCopied ? "border-ok/40 bg-ok/12 text-ok" : ""}`}
                              >
                                {envCopied ? (
                                  <Check size={11} aria-hidden="true" />
                                ) : (
                                  <Copy size={11} aria-hidden="true" />
                                )}
                                {envCopied ? tr(en, "common.copied") : "ALL_PROXY"}
                              </button>
                            )}
                            <button
                              type="button"
                              disabled={busy}
                              onClick={() => void stopTunnel(tun.id)}
                              className="ui-btn ui-btn-danger ui-btn-sm"
                            >
                              <Square size={11} aria-hidden="true" />
                              停止
                            </button>
                          </div>
                        </div>
                      );
                    })}
                  </div>
                </div>
              )}

              {showSaved && configs.length > 0 && (
                <div className="space-y-2">
                  <div className="flex items-center gap-2 px-1">
                    <h3 className="text-[11.5px] font-medium text-neutral-300">
                      已保存隧道配置（{configs.length}）
                    </h3>
                  </div>
                  <div className="space-y-2">
                    {configs.map((cfg) => {
                      const boundTab = tabForConfig(cfg);
                      const canStartCfg = Boolean(boundTab || (cfg.hostId > 0 && onConnectHost));
                      return (
                        <div
                          key={cfg.id}
                          className="flex flex-wrap items-center justify-between gap-3 rounded-xl border border-white/[0.075] bg-white/[0.025] px-4 py-3 transition-colors hover:border-white/[0.14] hover:bg-white/[0.04]"
                        >
                          <div className="min-w-0 space-y-2">
                            <div className="flex flex-wrap items-center gap-2">
                              <span className="text-[13px] font-medium text-neutral-100">{cfg.label}</span>
                              <span
                                className={`rounded-md border px-1.5 py-0.5 font-mono text-[10px] ${
                                  cfg.mode === "remote"
                                    ? "border-warn/30 bg-warn/12 text-warn"
                                    : "border-white/[0.1] bg-white/[0.05] text-neutral-300"
                                }`}
                              >
                                {modeLabel(cfg.mode)}
                              </span>
                              {cfg.hostId > 0 && (
                                <span
                                  className={`inline-flex items-center gap-1 rounded-md border px-1.5 py-0.5 text-[10px] ${
                                    boundTab
                                      ? "border-ok/25 bg-ok/10 text-ok"
                                      : "border-white/[0.08] bg-white/[0.04] text-weak"
                                  }`}
                                >
                                  <span
                                    aria-hidden="true"
                                    className={`h-1.5 w-1.5 rounded-full ${boundTab ? "bg-ok" : "bg-neutral-500"}`}
                                  />
                                  {boundTab ? boundTab.title : hostNameById(cfg.hostId)}
                                </span>
                              )}
                              {cfg.autoStart && (
                                <span className="inline-flex items-center gap-1 rounded-md border border-white/15 bg-white/[0.08] px-1.5 py-0.5 text-[10px] font-medium text-neutral-200">
                                  <Zap size={9.5} aria-hidden="true" />
                                  {tr(en, "hosts.tunnelAutoStartBadge")}
                                </span>
                              )}
                            </div>
                            <TunnelFlowDiagram
                              mode={cfg.mode}
                              localPort={cfg.localPort}
                              remoteHost={cfg.remoteHost}
                              remotePort={cfg.remotePort}
                              en={en}
                            />
                          </div>
                          <div className="flex items-center gap-1.5">
                            {cfg.hostId > 0 && (
                              <button
                                type="button"
                                disabled={busy}
                                onClick={() => void toggleAutoStart(cfg)}
                                className={`ui-btn ui-btn-secondary ui-btn-sm ${cfg.autoStart ? "border-white/25 bg-white/[0.1] text-white" : ""}`}
                                title={tr(en, "hosts.tunnelAutoStartTooltip")}
                              >
                                <Zap size={11} aria-hidden="true" />
                                {cfg.autoStart
                                  ? tr(en, "hosts.tunnelDisableAuto")
                                  : tr(en, "hosts.tunnelEnableAuto")}
                              </button>
                            )}
                            <button
                              type="button"
                              disabled={busy || !canStartCfg}
                              onClick={() => void startTunnel(cfg)}
                              className="ui-btn ui-btn-primary ui-btn-sm"
                            >
                              <Play size={11} aria-hidden="true" />
                              {tr(en, "hosts.tunnelStart")}
                            </button>
                            <button
                              type="button"
                              disabled={busy}
                              aria-label={tr(en, "hosts.tunnelDeleteConfig", { label: cfg.label })}
                              onClick={() => void deleteConfig(cfg.id)}
                              className="ui-icon-btn ui-icon-btn-sm hover:text-danger"
                            >
                              <Trash2 size={12.5} aria-hidden="true" />
                            </button>
                          </div>
                        </div>
                      );
                    })}
                  </div>
                </div>
              )}

              {((rulesFilter === "active" && tunnels.length === 0) ||
                (rulesFilter === "saved" && configs.length === 0)) && (
                <p className="py-12 text-center text-weak">{tr(en, "hosts.noActiveSshTunnels")}</p>
              )}
            </div>
          )}
        </div>
      </section>

      {/* Right Visual Builder Pane */}
      <section
        aria-label={tr(en, "hosts.newSshPortTunnel")}
        className="files-pane-card flex min-h-0 w-full shrink-0 flex-col lg:w-[396px] xl:w-[424px]"
      >
        <div className="flex h-11 shrink-0 items-center justify-between gap-2 border-b border-white/[0.07] px-4">
          <span className="text-[13px] font-medium text-neutral-100">{t("tunnelUi.builderTitle")}</span>
          <span className="truncate rounded-full border border-white/[0.08] bg-white/[0.04] px-2 py-0.5 font-mono text-[10px] text-neutral-300">
            {directionHint}
          </span>
        </div>

        <form
          className="flex min-h-0 flex-1 flex-col"
          onSubmit={(e) => {
            e.preventDefault();
            void startTunnel();
          }}
        >
          <div className="min-h-0 flex-1 space-y-3.5 overflow-y-auto p-4">
            <div className="space-y-1.5">
              <span className="block text-[10.5px] font-medium text-weak">{t("tunnelUi.livePreview")}</span>
              <BuilderRoutePreview
                mode={mode}
                localPort={localPort}
                remoteHost={remoteHost}
                remotePort={remotePort}
                hostLabel={selectedHostLabel}
                en={en}
              />
            </div>

            <div className="space-y-1.5">
              <span className="block text-[11px] font-medium text-neutral-300">
                {tr(en, "hosts.quickPresets")}
              </span>
              <div className="grid grid-cols-2 gap-1.5">
                {QUICK_SERVICES.map((svc) => {
                  const activePreset =
                    mode === svc.mode &&
                    label === svc.label &&
                    String(svc.localPort) === localPort &&
                    (svc.mode === "socks5" || String(svc.remotePort) === remotePort);
                  const dotCls = svc.mode === "remote" ? "bg-warn" : "bg-accent/80";
                  return (
                    <button
                      key={svc.label}
                      type="button"
                      onClick={() => {
                        setMode(svc.mode);
                        setLabel(svc.label);
                        setLocalPort(String(svc.localPort));
                        setRemoteHost("127.0.0.1");
                        if (svc.mode !== "socks5") setRemotePort(String(svc.remotePort));
                      }}
                      className={`inline-flex items-center gap-1.5 rounded-lg border px-2.5 py-1.5 font-mono text-[11px] transition-colors ${
                        activePreset
                          ? "border-accent/50 bg-accent/14 font-medium text-white"
                          : "border-white/[0.075] bg-white/[0.03] text-neutral-300 hover:border-white/[0.16] hover:bg-white/[0.06] hover:text-white"
                      }`}
                    >
                      <span aria-hidden="true" className={`h-1.5 w-1.5 shrink-0 rounded-full ${dotCls}`} />
                      <span className="truncate">
                        {svc.mode === "socks5"
                          ? `${svc.label} (${svc.localPort})`
                          : `${svc.label} (${svc.remotePort})`}
                      </span>
                    </button>
                  );
                })}
              </div>
            </div>

            <div className="grid gap-3 sm:grid-cols-2">
              <label className="block">
                <span className="text-[11px] font-medium text-neutral-300">{tr(en, "hosts.tunnelKind")}</span>
                <Select
                  aria-label={tr(en, "hosts.tunnelKind")}
                  className="mt-1 w-full text-xs"
                  value={mode}
                  disabled={busy}
                  onValueChange={(next) => {
                    const nextMode = next as TunnelMode;
                    setMode(nextMode);
                    if (nextMode === "socks5" && localPort === "0") setLocalPort("10808");
                    if (nextMode === "remote" && localPort === "0") setLocalPort("3000");
                  }}
                  options={[
                    { value: "local", label: tr(en, "hosts.localForwardL") },
                    { value: "remote", label: tr(en, "hosts.remoteForwardR") },
                    { value: "socks5", label: tr(en, "hosts.dynamicSocks5D") },
                  ]}
                />
              </label>

              <label className="block">
                <span className="text-[11px] font-medium text-neutral-300">名称备注</span>
                <input
                  aria-label="隧道名称"
                  value={label}
                  disabled={busy}
                  onChange={(e) => setLabel(e.target.value)}
                  placeholder={
                    mode === "socks5" ? "内网 SOCKS5" : mode === "remote" ? "如本地 Webhook" : "如 MySQL"
                  }
                  className={inputCls}
                />
              </label>
            </div>

            <label className="block">
              <span className="text-[11px] font-medium text-neutral-300">SSH 通道主机</span>
              {targetOptions.length > 0 ? (
                <Select
                  aria-label="SSH 通道主机"
                  className="mt-1 w-full text-xs"
                  value={selectedTarget}
                  disabled={busy}
                  onValueChange={setSelectedTarget}
                  options={targetOptions}
                />
              ) : (
                <p className="mt-1 rounded-lg border border-white/[0.07] bg-white/[0.025] px-3 py-2 text-[11px] text-weak">
                  {t("tunnelUi.noHostsHint")}
                </p>
              )}
            </label>

            {mode !== "socks5" ? (
              <div className="grid grid-cols-2 gap-3">
                <label className="block">
                  <span className="text-[11px] font-medium text-neutral-300">
                    {mode === "remote" ? "本地目标端口" : "本地端口（0=自动）"}
                  </span>
                  <input
                    aria-label="本地端口"
                    type="number"
                    min={mode === "remote" ? 1 : 0}
                    max={65535}
                    value={localPort}
                    disabled={busy}
                    onChange={(e) => setLocalPort(e.target.value)}
                    className={`${inputCls} font-mono tabular-nums`}
                  />
                </label>
                <label className="block">
                  <span className="text-[11px] font-medium text-neutral-300">
                    {mode === "remote" ? "远端监听端口" : "远端端口"}
                  </span>
                  <input
                    aria-label={mode === "remote" ? "远端监听端口" : "远端端口"}
                    type="number"
                    min={1}
                    max={65535}
                    value={remotePort}
                    disabled={busy}
                    onChange={(e) => setRemotePort(e.target.value)}
                    className={`${inputCls} font-mono tabular-nums`}
                  />
                </label>
                <label className="col-span-2 block">
                  <span className="text-[11px] font-medium text-neutral-300">
                    {mode === "remote" ? "本地目标主机" : "远端主机"}
                  </span>
                  <input
                    aria-label={mode === "remote" ? "本地目标主机" : "远端主机"}
                    value={remoteHost}
                    disabled={busy}
                    onChange={(e) => setRemoteHost(e.target.value)}
                    placeholder="127.0.0.1"
                    className={`${inputCls} font-mono`}
                  />
                </label>
              </div>
            ) : (
              <div className="space-y-2.5">
                <label className="block">
                  <span className="text-[11px] font-medium text-neutral-300">本地端口（0=自动）</span>
                  <input
                    aria-label="本地端口"
                    type="number"
                    min={0}
                    max={65535}
                    value={localPort}
                    disabled={busy}
                    onChange={(e) => setLocalPort(e.target.value)}
                    className={`${inputCls} font-mono tabular-nums`}
                  />
                </label>
                <p className="rounded-lg border border-white/[0.06] bg-white/[0.025] px-3 py-2 text-[11px] text-weak">
                  {tr(en, "hosts.listensOnLocalhost1270")}
                </p>
              </div>
            )}

            <label className="flex cursor-pointer items-center justify-between gap-3 rounded-lg border border-white/[0.06] bg-white/[0.025] px-3 py-2.5 text-[11.5px] text-neutral-200 transition-colors hover:border-white/[0.12]">
              <span>保存时设为「连接该主机自动拉起」</span>
              <input
                type="checkbox"
                className="conch-switch"
                checked={autoStart}
                disabled={busy || resolvedHostId <= 0}
                onChange={(e) => setAutoStart(e.currentTarget.checked)}
              />
            </label>

            {error && (
              <p
                role="alert"
                className="rounded-lg border border-danger/35 bg-danger/10 px-3 py-2 text-danger"
              >
                {error}
              </p>
            )}
          </div>

          <div className="flex shrink-0 items-center justify-between gap-2 border-t border-white/[0.07] bg-white/[0.015] px-4 py-3">
            <button
              type="button"
              disabled={busy}
              onClick={() => void handleSaveConfig()}
              className="ui-btn ui-btn-secondary"
            >
              <Plus size={13} aria-hidden="true" />
              保存配置
            </button>
            <button type="submit" disabled={busy || !canStart} className="ui-btn ui-btn-primary">
              {busy || isConnectingSelected ? (
                <Loader2 size={12} className="animate-spin" aria-hidden="true" />
              ) : (
                <Play size={12} aria-hidden="true" />
              )}
              启动
            </button>
          </div>
        </form>
      </section>
    </div>
  );
}
