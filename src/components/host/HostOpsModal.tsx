import { useCallback, useEffect, useState } from "react";
import {
  Bot,
  CalendarClock,
  Clock,
  FileText,
  GlobeLock,
  Play,
  RefreshCw,
  RotateCw,
  Server,
  ShieldCheck,
  Square,
  X,
} from "lucide-react";
import { askAi } from "../../lib/agent/askAi";
import {
  devOpsIpc,
  type HostCronEntry,
  type HostProxyActionResult,
  type HostProxySummary,
  type HostServiceItem,
  type TlsCertInfo,
} from "../../lib/devOpsIpc";
import { useI18n } from "../../lib/i18n";
import { ipc } from "../../lib/ipc";
import { useDialog } from "../../lib/useDialog";
import { useToastStore } from "../../stores/toast";
import { ConfirmDialog } from "../ConfirmDialog";

interface Props {
  sid: string;
  hostId?: number;
  hostLabel: string;
  onClose: () => void;
}

type TabId = "services" | "cron" | "proxy" | "tls";

export function HostOpsModal({ sid, hostId, hostLabel, onClose }: Props) {
  const { t } = useI18n();
  const dialogRef = useDialog(onClose);
  const pushToast = useToastStore((s) => s.push);

  const [tab, setTab] = useState<TabId>("services");
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState("");

  // Services
  const [services, setServices] = useState<HostServiceItem[]>([]);
  const [svcFilter, setSvcFilter] = useState("");
  const [selectedLogs, setSelectedLogs] = useState<{ name: string; content: string } | null>(null);
  const [pendingAction, setPendingAction] = useState<{
    svc: HostServiceItem;
    action: "start" | "stop" | "restart" | "reload";
  } | null>(null);

  // Cron
  const [crons, setCrons] = useState<HostCronEntry[]>([]);

  // Proxy
  const [proxy, setProxy] = useState<HostProxySummary | null>(null);
  const [proxyOutput, setProxyOutput] = useState<HostProxyActionResult | null>(null);
  const [confirmReload, setConfirmReload] = useState(false);

  // TLS
  const [tlsTarget, setTlsTarget] = useState("example.com:443");
  const [tlsViaSsh, setTlsViaSsh] = useState(Boolean(hostId));
  const [tlsResult, setTlsResult] = useState<TlsCertInfo | null>(null);

  const refreshTab = useCallback(
    async (active: TabId) => {
      if (active === "tls") return;
      setLoading(true);
      setError("");
      try {
        if (active === "services") {
          setServices(await devOpsIpc.hostOpsListServices(sid));
        } else if (active === "cron") {
          setCrons(await devOpsIpc.hostOpsListCron(sid));
        } else if (active === "proxy") {
          setProxy(await devOpsIpc.hostOpsProxyInspect(sid));
        }
      } catch (e) {
        setError(String(e));
      } finally {
        setLoading(false);
      }
    },
    [sid],
  );

  useEffect(() => {
    void refreshTab(tab);
  }, [tab, refreshTab]);

  async function viewLogs(svc: HostServiceItem) {
    setLoading(true);
    try {
      const content = await devOpsIpc.hostOpsServiceLogs(sid, svc.manager, svc.name, 150);
      setSelectedLogs({ name: svc.name, content });
    } catch (e) {
      pushToast("error", String(e));
    } finally {
      setLoading(false);
    }
  }

  async function runServiceAction() {
    if (!pendingAction) return;
    const { svc, action } = pendingAction;
    setPendingAction(null);
    setLoading(true);
    try {
      await devOpsIpc.hostOpsServiceAction(sid, svc.manager, svc.name, action, true);
      pushToast("success", `${svc.name}: ${action} OK`);
      void refreshTab("services");
    } catch (e) {
      pushToast("error", String(e));
    } finally {
      setLoading(false);
    }
  }

  async function runProxyValidate(reload: boolean) {
    if (!proxy || proxy.engine === "none") return;
    setLoading(true);
    setError("");
    try {
      const res = await devOpsIpc.hostOpsProxyValidateReload(sid, proxy.engine, reload, reload);
      setProxyOutput(res);
      pushToast(
        res.ok ? "success" : "error",
        res.reloaded ? "Reload OK" : res.validated ? "Config Valid" : "Validation Failed",
      );
    } catch (e) {
      setError(String(e));
    } finally {
      setLoading(false);
    }
  }

  async function inspectTls() {
    if (!tlsTarget.trim()) return;
    setLoading(true);
    setError("");
    try {
      const info = await devOpsIpc.tlsInspectCert(tlsTarget.trim(), tlsViaSsh && hostId ? hostId : null, 30);
      setTlsResult(info);
    } catch (e) {
      setError(String(e));
    } finally {
      setLoading(false);
    }
  }

  async function scheduleTlsPatrol() {
    if (!tlsResult) return;
    try {
      const safeTarget = tlsResult.target.replace(/[^a-zA-Z0-9.:-]/g, "");
      const connectTarget = safeTarget.includes(":") ? safeTarget : `${safeTarget}:443`;
      const sniHost = connectTarget.split(":")[0];
      await ipc.schedulerJobSave({
        name: `TLS Expiry · ${connectTarget}`,
        enabled: true,
        scheduleKind: "cron",
        scheduleExpr: "0 9 * * *",
        catchUpOnWake: false,
        targetKind: hostId ? "ssh_hosts" : "local",
        targetIds: hostId ? [String(hostId)] : [],
        actionKind: "readonly_command",
        actionPayload: {
          command: `openssl s_client -servername ${sniHost} -connect ${connectTarget} </dev/null 2>/dev/null | openssl x509 -noout -dates -checkend 2592000`,
        },
        notifyPolicy: "on_anomaly",
        webhookIds: [],
        aiSummary: true,
        consecutiveThreshold: 1,
        cooldownSecs: 43200,
        notifyOnRecovery: true,
      });
      pushToast("success", `Scheduled daily TLS patrol for ${connectTarget}`);
    } catch (e) {
      pushToast("error", String(e));
    }
  }

  const filteredServices = services.filter((s) => {
    const q = svcFilter.trim().toLowerCase();
    if (!q) return true;
    return (
      s.name.toLowerCase().includes(q) || s.description.toLowerCase().includes(q) || s.manager.includes(q)
    );
  });

  return (
    <div
      className="fixed inset-0 z-50 grid place-items-center bg-black/70 p-4"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) onClose();
      }}
    >
      <div
        ref={dialogRef}
        role="dialog"
        aria-modal="true"
        aria-label={t("hostOps.title")}
        tabIndex={-1}
        className="flex h-[82vh] w-full max-w-5xl flex-col overflow-hidden rounded-xl border border-edge bg-bg text-xs text-neutral-200 shadow-2xl outline-none"
      >
        <header className="ui-page-header ui-page-header--with-tabs">
          <div className="flex min-w-0 items-center gap-2">
            <Server size={14} className="shrink-0 text-neutral-300" aria-hidden="true" />
            <span className="ui-page-header-title truncate">{t("hostOps.title")}</span>
            <span className="truncate rounded border border-edge bg-panel px-1.5 py-0.5 font-mono text-[10px] text-weak">
              {hostLabel}
            </span>
          </div>
          <div className="ui-header-tabs justify-self-center">
            {(
              [
                ["services", t("hostOps.tabServices")],
                ["cron", t("hostOps.tabCron")],
                ["proxy", t("hostOps.tabProxy")],
                ["tls", t("hostOps.tabTls")],
              ] as const
            ).map(([id, label]) => (
              <button
                key={id}
                type="button"
                aria-pressed={tab === id}
                onClick={() => setTab(id)}
                className="ui-header-tab"
              >
                {label}
              </button>
            ))}
          </div>
          <div className="flex items-center gap-1.5 justify-self-end">
            {tab !== "tls" && (
              <button
                type="button"
                disabled={loading}
                onClick={() => void refreshTab(tab)}
                className="toolbar-button text-[11px]"
              >
                <RefreshCw size={11} className={loading ? "animate-spin" : ""} />
                {t("hostOps.refresh")}
              </button>
            )}
            <button type="button" onClick={onClose} aria-label={t("common.close")} className="toolbar-button">
              <X size={14} />
            </button>
          </div>
        </header>

        {error && (
          <div className="border-b border-danger/30 bg-danger/10 px-4 py-2 text-xs text-danger">{error}</div>
        )}

        <div className="flex min-h-0 flex-1 overflow-hidden">
          {tab === "services" && (
            <div className="flex min-h-0 flex-1 overflow-hidden">
              <div className="flex min-h-0 flex-1 flex-col">
                <div className="border-b border-edge bg-panel px-3 py-2">
                  <input
                    value={svcFilter}
                    onChange={(e) => setSvcFilter(e.target.value)}
                    placeholder="Filter systemd / pm2 / supervisor / launchd..."
                    className="w-full rounded-md border border-edge bg-bg px-2.5 py-1 text-xs text-neutral-100"
                  />
                </div>
                <div className="min-h-0 flex-1 overflow-auto">
                  {filteredServices.length === 0 ? (
                    <div className="flex h-full items-center justify-center text-weak">
                      {loading ? t("db.running") : t("hostOps.noServices")}
                    </div>
                  ) : (
                    <table className="w-full border-collapse text-left font-mono text-[11px]">
                      <thead className="sticky top-0 bg-sidebar text-weak">
                        <tr>
                          <th className="border-b border-edge px-3 py-1.5">Service</th>
                          <th className="border-b border-edge px-2 py-1.5">Mgr</th>
                          <th className="border-b border-edge px-2 py-1.5">State</th>
                          <th className="border-b border-edge px-2 py-1.5">Description</th>
                          <th className="border-b border-edge px-3 py-1.5 text-right">Actions</th>
                        </tr>
                      </thead>
                      <tbody>
                        {filteredServices.map((svc) => (
                          <tr
                            key={`${svc.manager}-${svc.name}`}
                            className="border-b border-edge/50 hover:bg-panel/60"
                          >
                            <td className="px-3 py-1.5 text-neutral-100">{svc.name}</td>
                            <td className="px-2 py-1.5 text-weak">{svc.manager}</td>
                            <td className="px-2 py-1.5">
                              <span
                                className={`rounded border px-1.5 py-0.5 text-[10px] ${
                                  svc.state === "active" || svc.state === "online" || svc.state === "running"
                                    ? "border-ok/30 bg-ok/10 text-ok"
                                    : svc.state === "failed"
                                      ? "border-danger/30 bg-danger/10 text-danger"
                                      : "border-edge bg-panel text-weak"
                                }`}
                              >
                                {svc.state}
                                {svc.subState ? ` (${svc.subState})` : ""}
                              </span>
                            </td>
                            <td className="max-w-xs truncate px-2 py-1.5 text-weak">{svc.description}</td>
                            <td className="px-3 py-1.5 text-right">
                              <div className="inline-flex items-center gap-1">
                                <button
                                  type="button"
                                  onClick={() => void viewLogs(svc)}
                                  className="rounded border border-edge px-1.5 py-0.5 text-[10px] text-neutral-300 hover:bg-raised"
                                >
                                  <FileText size={10} className="mr-0.5 inline" />
                                  {t("hostOps.logs")}
                                </button>
                                <button
                                  type="button"
                                  title={t("hostOps.restart")}
                                  onClick={() => setPendingAction({ svc, action: "restart" })}
                                  className="rounded border border-edge p-1 text-weak hover:bg-raised hover:text-neutral-100"
                                >
                                  <RotateCw size={10} />
                                </button>
                                <button
                                  type="button"
                                  title={t("hostOps.start")}
                                  onClick={() => setPendingAction({ svc, action: "start" })}
                                  className="rounded border border-edge p-1 text-weak hover:bg-raised hover:text-ok"
                                >
                                  <Play size={10} />
                                </button>
                                <button
                                  type="button"
                                  title={t("hostOps.stop")}
                                  onClick={() => setPendingAction({ svc, action: "stop" })}
                                  className="rounded border border-edge p-1 text-weak hover:bg-raised hover:text-danger"
                                >
                                  <Square size={10} />
                                </button>
                              </div>
                            </td>
                          </tr>
                        ))}
                      </tbody>
                    </table>
                  )}
                </div>
              </div>
              {selectedLogs && (
                <aside className="flex w-96 shrink-0 flex-col border-l border-edge bg-sidebar">
                  <div className="flex items-center justify-between border-b border-edge px-3 py-2">
                    <span className="truncate font-mono text-[11px] font-medium text-neutral-100">
                      {selectedLogs.name}
                    </span>
                    <div className="flex items-center gap-1">
                      <button
                        type="button"
                        onClick={() =>
                          askAi({
                            sessionId: sid,
                            prompt: `请排查主机 ${hostLabel} 上服务 ${selectedLogs.name} 的近期日志并给出只读根因分析：`,
                            selection: selectedLogs.content.slice(-4000),
                          })
                        }
                        className="toolbar-button text-[10px]"
                      >
                        <Bot size={10} />
                        AI
                      </button>
                      <button
                        type="button"
                        onClick={() => setSelectedLogs(null)}
                        className="text-weak hover:text-neutral-100"
                      >
                        <X size={12} />
                      </button>
                    </div>
                  </div>
                  <pre className="min-h-0 flex-1 overflow-auto p-2.5 font-mono text-[10.5px] leading-relaxed text-neutral-300">
                    {selectedLogs.content || "(empty)"}
                  </pre>
                </aside>
              )}
            </div>
          )}

          {tab === "cron" && (
            <div className="min-h-0 flex-1 overflow-auto p-4">
              {crons.length === 0 ? (
                <div className="flex h-full items-center justify-center gap-2 text-weak">
                  <Clock size={14} />
                  {loading ? t("db.running") : t("hostOps.cronEmpty")}
                </div>
              ) : (
                <table className="w-full border-collapse text-left font-mono text-[11px]">
                  <thead className="border-b border-edge text-weak">
                    <tr>
                      <th className="px-2.5 py-2">Source</th>
                      <th className="px-2.5 py-2">Schedule</th>
                      <th className="px-2.5 py-2">Command / Unit</th>
                      <th className="px-2.5 py-2">Next</th>
                    </tr>
                  </thead>
                  <tbody>
                    {crons.map((c, i) => (
                      <tr key={i} className="border-b border-edge/50 hover:bg-panel/60">
                        <td className="px-2.5 py-1.5 text-weak">{c.source}</td>
                        <td className="px-2.5 py-1.5 text-neutral-100">{c.schedule}</td>
                        <td className="px-2.5 py-1.5 text-neutral-200">{c.command}</td>
                        <td className="px-2.5 py-1.5 text-weak">{c.nextRun || "—"}</td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              )}
            </div>
          )}

          {tab === "proxy" && (
            <div className="flex min-h-0 flex-1 flex-col overflow-auto p-4 space-y-4">
              {!proxy || proxy.engine === "none" ? (
                <div className="flex h-full items-center justify-center text-weak">
                  {loading ? t("db.running") : t("hostOps.proxyEmpty")}
                </div>
              ) : (
                <>
                  <div className="flex flex-wrap items-center justify-between gap-2 rounded-lg border border-edge bg-panel p-3">
                    <div>
                      <div className="font-mono text-xs font-semibold uppercase text-neutral-100">
                        {proxy.engine} · {proxy.version}
                      </div>
                      <div className="font-mono text-[11px] text-weak">{proxy.configPath}</div>
                    </div>
                    <div className="flex items-center gap-2">
                      <button
                        type="button"
                        disabled={loading}
                        onClick={() => void runProxyValidate(false)}
                        className="toolbar-button text-xs"
                      >
                        <ShieldCheck size={12} />
                        {t("hostOps.proxyValidate")}
                      </button>
                      <button
                        type="button"
                        disabled={loading}
                        onClick={() => setConfirmReload(true)}
                        className="flex items-center gap-1 rounded-md border border-edge bg-raised px-2.5 py-1 text-xs font-medium text-neutral-100 hover:bg-neutral-700/60"
                      >
                        <RotateCw size={12} />
                        {t("hostOps.proxyReload")}
                      </button>
                    </div>
                  </div>

                  {proxyOutput && (
                    <pre
                      className={`max-h-40 overflow-auto rounded-lg border p-3 font-mono text-[11px] ${
                        proxyOutput.ok
                          ? "border-ok/30 bg-ok/5 text-ok"
                          : "border-danger/30 bg-danger/10 text-danger"
                      }`}
                    >
                      {proxyOutput.output || (proxyOutput.ok ? "OK" : "FAILED")}
                    </pre>
                  )}

                  {proxy.upstreams.length > 0 && (
                    <div className="flex flex-wrap items-center gap-1.5 text-[11px]">
                      <span className="text-weak">Upstreams:</span>
                      {proxy.upstreams.map((u) => (
                        <span
                          key={u}
                          className="rounded border border-edge bg-panel px-2 py-0.5 font-mono text-neutral-200"
                        >
                          {u}
                        </span>
                      ))}
                    </div>
                  )}

                  {proxy.vhosts.length > 0 && (
                    <table className="w-full border-collapse text-left font-mono text-[11px]">
                      <thead className="border-b border-edge text-weak">
                        <tr>
                          <th className="px-2.5 py-1.5">Server Name</th>
                          <th className="px-2.5 py-1.5">Listen</th>
                          <th className="px-2.5 py-1.5">Proxy Pass</th>
                          <th className="px-2.5 py-1.5">SSL Cert</th>
                        </tr>
                      </thead>
                      <tbody>
                        {proxy.vhosts.map((v, idx) => (
                          <tr key={idx} className="border-b border-edge/50">
                            <td className="px-2.5 py-1.5 text-neutral-100">{v.serverNames}</td>
                            <td className="px-2.5 py-1.5 text-neutral-300">{v.listen || "—"}</td>
                            <td className="px-2.5 py-1.5 text-weak">{v.proxyPass || "—"}</td>
                            <td className="px-2.5 py-1.5 text-weak">{v.sslCert || "—"}</td>
                          </tr>
                        ))}
                      </tbody>
                    </table>
                  )}
                </>
              )}
            </div>
          )}

          {tab === "tls" && (
            <div className="flex min-h-0 flex-1 flex-col gap-4 overflow-auto p-4">
              <div className="flex flex-wrap items-center gap-2 rounded-lg border border-edge bg-panel p-3">
                <GlobeLock size={14} className="text-neutral-300" />
                <input
                  value={tlsTarget}
                  onChange={(e) => setTlsTarget(e.target.value)}
                  onKeyDown={(e) => {
                    if (e.key === "Enter") void inspectTls();
                  }}
                  placeholder={t("hostOps.tlsTarget")}
                  className="min-w-[220px] flex-1 rounded-md border border-edge bg-bg px-2.5 py-1.5 font-mono text-xs text-neutral-100"
                />
                {hostId && (
                  <label className="flex items-center gap-1.5 text-xs text-neutral-300">
                    <input
                      type="checkbox"
                      checked={tlsViaSsh}
                      onChange={(e) => setTlsViaSsh(e.target.checked)}
                      className="accent-neutral-200"
                    />
                    {t("hostOps.tlsViaSsh")}
                  </label>
                )}
                <button
                  type="button"
                  disabled={loading}
                  onClick={() => void inspectTls()}
                  className="rounded-md border border-edge bg-raised px-3 py-1.5 text-xs font-medium text-neutral-100 hover:bg-neutral-700/60"
                >
                  {t("hostOps.tlsCheck")}
                </button>
              </div>

              {tlsResult && (
                <div className="space-y-3 rounded-lg border border-edge bg-panel p-4">
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <div className="flex items-center gap-2">
                      <span className="font-mono text-sm font-semibold text-neutral-100">
                        {tlsResult.target}
                      </span>
                      <span
                        className={`rounded border px-2 py-0.5 font-mono text-[11px] ${
                          tlsResult.expired
                            ? "border-danger/30 bg-danger/10 text-danger"
                            : tlsResult.warning
                              ? "border-warn/30 bg-warn/10 text-warn"
                              : "border-ok/30 bg-ok/10 text-ok"
                        }`}
                      >
                        {tlsResult.expired
                          ? t("hostOps.tlsExpired")
                          : t("hostOps.tlsDaysLeft", { days: tlsResult.daysRemaining })}
                      </span>
                      <span className="font-mono text-[10px] text-weak">
                        {tlsResult.protocolVersion} · Chain({tlsResult.chainLength}) · {tlsResult.elapsedMs}ms
                      </span>
                    </div>
                    <button
                      type="button"
                      onClick={() => void scheduleTlsPatrol()}
                      className="toolbar-button text-xs"
                    >
                      <CalendarClock size={12} />
                      {t("hostOps.tlsSchedule")}
                    </button>
                  </div>
                  <div className="grid grid-cols-1 gap-2 font-mono text-[11px] sm:grid-cols-2">
                    <div className="rounded border border-edge bg-bg p-2.5">
                      <div className="text-[10px] text-weak">Subject</div>
                      <div className="mt-0.5 break-all text-neutral-100">{tlsResult.subject || "—"}</div>
                    </div>
                    <div className="rounded border border-edge bg-bg p-2.5">
                      <div className="text-[10px] text-weak">Issuer</div>
                      <div className="mt-0.5 break-all text-neutral-100">{tlsResult.issuer || "—"}</div>
                    </div>
                    <div className="rounded border border-edge bg-bg p-2.5">
                      <div className="text-[10px] text-weak">Valid From</div>
                      <div className="mt-0.5 text-neutral-200">{tlsResult.notBefore}</div>
                    </div>
                    <div className="rounded border border-edge bg-bg p-2.5">
                      <div className="text-[10px] text-weak">Expires At</div>
                      <div className="mt-0.5 text-neutral-200">{tlsResult.notAfter}</div>
                    </div>
                  </div>
                  {tlsResult.sans.length > 0 && (
                    <div className="rounded border border-edge bg-bg p-2.5">
                      <div className="mb-1 text-[10px] text-weak">SANs ({tlsResult.sans.length})</div>
                      <div className="flex flex-wrap gap-1">
                        {tlsResult.sans.map((san) => (
                          <span
                            key={san}
                            className="rounded border border-edge bg-panel px-1.5 py-0.5 font-mono text-[10px] text-neutral-200"
                          >
                            {san}
                          </span>
                        ))}
                      </div>
                    </div>
                  )}
                  <div className="rounded border border-edge bg-bg p-2.5 font-mono text-[10px] text-weak break-all">
                    SHA-256: {tlsResult.sha256Fingerprint}
                  </div>
                </div>
              )}
            </div>
          )}
        </div>
      </div>

      {pendingAction && (
        <ConfirmDialog
          title={t("hostOps.title")}
          message={t("hostOps.serviceActionConfirm", {
            name: pendingAction.svc.name,
            action: pendingAction.action,
          })}
          confirmLabel={pendingAction.action.toUpperCase()}
          onConfirm={() => void runServiceAction()}
          onCancel={() => setPendingAction(null)}
        />
      )}

      {confirmReload && proxy && (
        <ConfirmDialog
          title={t("hostOps.proxyReload")}
          message={`Validate (${proxy.engine}) and safely reload configuration on ${hostLabel}?`}
          confirmLabel={t("hostOps.proxyReload")}
          onConfirm={() => {
            setConfirmReload(false);
            void runProxyValidate(true);
          }}
          onCancel={() => setConfirmReload(false)}
        />
      )}
    </div>
  );
}
