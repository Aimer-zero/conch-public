import { useEffect, useMemo, useState } from "react";
import {
  Activity,
  AlertTriangle,
  CheckCircle2,
  Clock,
  Copy,
  Database,
  Download,
  FileText,
  Globe,
  Layers,
  Loader2,
  Play,
  Server,
  ShieldAlert,
  Sparkles,
  X,
} from "lucide-react";
import {
  autopilotIpc,
  type IncidentAutopilotPrefill,
  type IncidentAutopilotReport,
  type IncidentLayerResult,
} from "../../lib/autopilotIpc";
import { askAi } from "../../lib/agent/askAi";
import { devOpsIpc, type InfraConnection } from "../../lib/devOpsIpc";
import { useI18n } from "../../lib/i18n";
import { ipc } from "../../lib/ipc";
import type { KubeContext } from "../../lib/kube";
import { ultimateParityIpc, type DbConnectionRecord } from "../../lib/ultimateParityIpc";
import { useSessionStore } from "../../stores/sessions";
import { useToastStore } from "../../stores/toast";
import { Select } from "../Select";

interface Props {
  prefill?: IncidentAutopilotPrefill | null;
  onClose: () => void;
}

type ResultTab = "findings" | "timeline" | "markdown";

function layerStatusStyle(status: string): { badge: string; dot: string; key: string } {
  switch (status) {
    case "ok":
      return { badge: "text-ok bg-ok/10 border-ok/30", dot: "bg-ok", key: "autopilot.statusOk" };
    case "warn":
      return { badge: "text-warn bg-warn/10 border-warn/30", dot: "bg-warn", key: "autopilot.statusWarn" };
    case "critical":
      return {
        badge: "text-danger bg-danger/10 border-danger/30",
        dot: "bg-danger",
        key: "autopilot.statusCritical",
      };
    case "error":
      return {
        badge: "text-danger bg-danger/10 border-danger/30",
        dot: "bg-danger",
        key: "autopilot.statusError",
      };
    default:
      return {
        badge: "text-weak bg-bg border-edge",
        dot: "bg-neutral-500",
        key: "autopilot.statusSkipped",
      };
  }
}

function LayerIcon({ layer }: { layer: string }) {
  switch (layer) {
    case "host":
      return <Server size={13} className="shrink-0 text-neutral-300" aria-hidden="true" />;
    case "kubernetes":
      return <Layers size={13} className="shrink-0 text-neutral-300" aria-hidden="true" />;
    case "database":
      return <Database size={13} className="shrink-0 text-neutral-300" aria-hidden="true" />;
    default:
      return <Globe size={13} className="shrink-0 text-neutral-300" aria-hidden="true" />;
  }
}

export function IncidentAutopilotModal({ prefill, onClose }: Props) {
  const { t, locale } = useI18n();
  const pushToast = useToastStore((s) => s.push);
  const tabs = useSessionStore((s) => s.tabs);
  const activeTabId = useSessionStore((s) => s.activeId);

  const openTabs = useMemo(() => tabs.filter((tb) => tb.sessionId), [tabs]);
  const defaultSid = useMemo(() => {
    if (prefill?.sid) return prefill.sid;
    const active = tabs.find((tb) => tb.id === activeTabId);
    return active?.sessionId ?? openTabs[0]?.sessionId ?? "";
  }, [prefill?.sid, tabs, activeTabId, openTabs]);

  const [title, setTitle] = useState(prefill?.title ?? "");
  const [sid, setSid] = useState(defaultSid);
  const [kubeContext, setKubeContext] = useState(prefill?.kubeContext ?? "");
  const [kubeNamespace, setKubeNamespace] = useState(prefill?.kubeNamespace ?? "default");
  const [podName, setPodName] = useState(prefill?.podName ?? "");
  const [sqlConnectionId, setSqlConnectionId] = useState(prefill?.sqlConnectionId ?? "");
  const [mqConnectionId, setMqConnectionId] = useState(prefill?.mqConnectionId ?? "");
  const [obsConnectionId, setObsConnectionId] = useState(prefill?.obsConnectionId ?? "");
  const [httpUrl, setHttpUrl] = useState(prefill?.httpUrl ?? "");

  const [kubeContexts, setKubeContexts] = useState<KubeContext[]>([]);
  const [dbConns, setDbConns] = useState<DbConnectionRecord[]>([]);
  const [infraConns, setInfraConns] = useState<InfraConnection[]>([]);

  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [report, setReport] = useState<IncidentAutopilotReport | null>(null);
  const [activeTab, setActiveTab] = useState<ResultTab>("findings");

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") onClose();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose]);

  useEffect(() => {
    let alive = true;
    void Promise.allSettled([
      ipc.kubeContexts(),
      ultimateParityIpc.sqlConnectionList(),
      devOpsIpc.infraConnectionList(),
    ]).then(([kubeRes, dbRes, infraRes]) => {
      if (!alive) return;
      if (kubeRes.status === "fulfilled" && kubeRes.value?.contexts) {
        setKubeContexts(kubeRes.value.contexts);
      }
      if (dbRes.status === "fulfilled" && Array.isArray(dbRes.value)) {
        setDbConns(dbRes.value);
      }
      if (infraRes.status === "fulfilled" && Array.isArray(infraRes.value)) {
        setInfraConns(infraRes.value);
      }
    });
    return () => {
      alive = false;
    };
  }, []);

  const mqConns = useMemo(() => infraConns.filter((c) => c.category === "mq"), [infraConns]);
  const obsConns = useMemo(
    () => infraConns.filter((c) => c.category === "observability" || c.category === "obs"),
    [infraConns],
  );

  const hasScope = Boolean(
    sid || kubeContext || sqlConnectionId || mqConnectionId || obsConnectionId || httpUrl.trim(),
  );

  async function runCollect() {
    if (!hasScope || busy) return;
    setBusy(true);
    setError("");
    try {
      const selectedCtx = kubeContexts.find((c) => c.name === kubeContext);
      const res = await autopilotIpc.collectIncident({
        title: title.trim() || undefined,
        sid: sid || undefined,
        kubeScope: kubeContext
          ? {
              context: kubeContext,
              namespace: kubeNamespace.trim() || selectedCtx?.namespace || "default",
              profile: selectedCtx?.sourceId,
              connectionId: selectedCtx?.connectionId,
            }
          : undefined,
        podName: podName.trim() || undefined,
        sqlConnectionId: sqlConnectionId || undefined,
        mqConnectionId: mqConnectionId || undefined,
        obsConnectionId: obsConnectionId || undefined,
        httpUrl: httpUrl.trim() || undefined,
        locale,
      });
      setReport(res);
      setActiveTab(res.findings.length > 0 ? "findings" : "timeline");
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(false);
    }
  }

  function handleSendToAi() {
    if (!report) return;
    const selectedCtx = kubeContexts.find((c) => c.name === kubeContext);
    askAi({
      prompt: report.aiPrompt,
      kubeScope: kubeContext
        ? {
            context: kubeContext,
            namespace: kubeNamespace.trim() || selectedCtx?.namespace || "default",
            profile: selectedCtx?.sourceId,
            connectionId: selectedCtx?.connectionId,
          }
        : undefined,
    });
    onClose();
  }

  async function handleCopyMarkdown() {
    if (!report) return;
    try {
      await navigator.clipboard.writeText(report.markdown);
      pushToast("success", t("autopilot.copied"));
    } catch {
      pushToast("error", t("common.copyFailed"));
    }
  }

  async function handleExportMarkdown() {
    if (!report) return;
    try {
      const saved = await ipc.exportTextFile(`conch-postmortem-${report.id}.md`, report.markdown);
      if (saved) {
        pushToast("success", t("autopilot.exported", { path: saved }));
      }
    } catch (err) {
      pushToast("error", err instanceof Error ? err.message : String(err));
    }
  }

  const hostOptions = [
    { value: "", label: t("autopilot.noneSelected") },
    ...openTabs.map((tb) => ({
      value: tb.sessionId,
      label: `${tb.title} (${tb.kind === "ssh" ? "SSH" : "Local"})`,
    })),
  ];
  const kubeOptions = [
    { value: "", label: t("autopilot.noneSelected") },
    ...kubeContexts.map((c) => ({
      value: c.name,
      label: c.namespace ? `${c.name} (${c.namespace})` : c.name,
    })),
  ];
  const dbOptions = [
    { value: "", label: t("autopilot.noneSelected") },
    ...dbConns.map((c) => ({
      value: c.id,
      label: `${c.name} (${c.dbType})`,
    })),
  ];
  const mqOptions = [
    { value: "", label: t("autopilot.noneSelected") },
    ...mqConns.map((c) => ({
      value: c.id,
      label: `${c.name} (${c.kind})`,
    })),
  ];
  const obsOptions = [
    { value: "", label: t("autopilot.noneSelected") },
    ...obsConns.map((c) => ({
      value: c.id,
      label: `${c.name} (${c.kind})`,
    })),
  ];

  const scoreTone = !report
    ? "text-neutral-300"
    : report.healthScore >= 90
      ? "text-ok"
      : report.healthScore >= 60
        ? "text-warn"
        : "text-danger";

  return (
    <div
      role="dialog"
      aria-modal="true"
      aria-label={t("autopilot.title")}
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/75 p-4 backdrop-blur-xs"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) onClose();
      }}
    >
      <div className="flex h-[min(86vh,760px)] w-[min(94vw,1160px)] flex-col overflow-hidden rounded-xl border border-edge bg-bg text-neutral-100 shadow-2xl">
        {/* Header */}
        <header className="flex shrink-0 items-center justify-between gap-3 border-b border-edge bg-sidebar px-4 py-3">
          <div className="flex min-w-0 items-center gap-2.5">
            <div className="flex size-8 shrink-0 items-center justify-center rounded-lg border border-edge bg-panel text-neutral-200">
              <Activity size={16} aria-hidden="true" />
            </div>
            <h2 className="min-w-0 truncate text-sm font-semibold text-neutral-100">
              {t("autopilot.title")}
            </h2>
          </div>
          <button
            type="button"
            onClick={onClose}
            aria-label={t("common.close")}
            className="rounded-md p-1.5 text-weak transition-colors hover:bg-raised hover:text-neutral-100"
          >
            <X size={15} aria-hidden="true" />
          </button>
        </header>

        {/* Main 2-column body */}
        <div className="grid min-h-0 flex-1 grid-cols-1 overflow-hidden md:grid-cols-[310px_minmax(0,1fr)]">
          {/* Left scope panel */}
          <aside className="flex min-h-0 flex-col gap-3 overflow-y-auto border-b border-edge bg-sidebar/70 p-4 md:border-b-0 md:border-r">
            <h3 className="text-[11px] font-semibold uppercase tracking-wider text-weak">
              {t("autopilot.scopeHeading")}
            </h3>

            <label className="grid gap-1 text-xs">
              <span className="text-weak">{t("autopilot.incidentTitle")}</span>
              <input
                type="text"
                value={title}
                onChange={(e) => setTitle(e.target.value)}
                placeholder={t("autopilot.incidentTitlePlaceholder")}
                className="rounded-md border border-edge bg-panel px-2.5 py-1.5 text-xs text-neutral-100 placeholder:text-neutral-500 focus:border-neutral-400 focus:outline-none"
              />
            </label>

            <div className="grid gap-1 text-xs">
              <span className="text-weak">{t("autopilot.layerHost")}</span>
              <Select
                aria-label={t("autopilot.layerHost")}
                value={sid}
                options={hostOptions}
                onValueChange={setSid}
              />
            </div>

            <div className="grid gap-1.5 rounded-lg border border-edge/80 bg-panel/60 p-2.5 text-xs">
              <span className="text-weak">{t("autopilot.layerKube")}</span>
              <Select
                aria-label={t("autopilot.layerKube")}
                value={kubeContext}
                options={kubeOptions}
                onValueChange={setKubeContext}
              />
              {kubeContext && (
                <div className="grid grid-cols-2 gap-1.5 pt-1">
                  <input
                    type="text"
                    aria-label={t("autopilot.kubeNamespace")}
                    placeholder={t("autopilot.kubeNamespace")}
                    value={kubeNamespace}
                    onChange={(e) => setKubeNamespace(e.target.value)}
                    className="rounded border border-edge bg-bg px-2 py-1 font-mono text-[11px] text-neutral-200 focus:border-neutral-400 focus:outline-none"
                  />
                  <input
                    type="text"
                    aria-label={t("autopilot.kubePod")}
                    placeholder={t("autopilot.kubePod")}
                    value={podName}
                    onChange={(e) => setPodName(e.target.value)}
                    className="rounded border border-edge bg-bg px-2 py-1 font-mono text-[11px] text-neutral-200 focus:border-neutral-400 focus:outline-none"
                  />
                </div>
              )}
            </div>

            <div className="grid gap-1 text-xs">
              <span className="text-weak">{t("autopilot.layerDb")}</span>
              <Select
                aria-label={t("autopilot.layerDb")}
                value={sqlConnectionId}
                options={dbOptions}
                onValueChange={setSqlConnectionId}
              />
            </div>

            <div className="grid gap-2 rounded-lg border border-edge/80 bg-panel/60 p-2.5 text-xs">
              <div className="grid gap-1">
                <span className="text-weak">{t("autopilot.layerMq")}</span>
                <Select
                  aria-label={t("autopilot.layerMq")}
                  value={mqConnectionId}
                  options={mqOptions}
                  onValueChange={setMqConnectionId}
                />
              </div>
              <div className="grid gap-1">
                <span className="text-weak">{t("autopilot.layerObs")}</span>
                <Select
                  aria-label={t("autopilot.layerObs")}
                  value={obsConnectionId}
                  options={obsOptions}
                  onValueChange={setObsConnectionId}
                />
              </div>
              <label className="grid gap-1">
                <span className="text-weak">{t("autopilot.layerHttp")}</span>
                <input
                  type="url"
                  value={httpUrl}
                  onChange={(e) => setHttpUrl(e.target.value)}
                  placeholder="https://api.example.com/healthz"
                  className="rounded border border-edge bg-bg px-2 py-1 font-mono text-[11px] text-neutral-200 placeholder:text-neutral-500 focus:border-neutral-400 focus:outline-none"
                />
              </label>
            </div>

            <button
              type="button"
              disabled={!hasScope || busy}
              onClick={() => void runCollect()}
              className="mt-auto flex items-center justify-center gap-2 rounded-lg border border-neutral-300/20 bg-neutral-100 px-3 py-2 text-xs font-semibold text-neutral-950 transition-colors hover:bg-white disabled:cursor-not-allowed disabled:opacity-40"
            >
              {busy ? (
                <>
                  <Loader2 size={14} className="animate-spin" aria-hidden="true" />
                  {t("autopilot.collecting")}
                </>
              ) : (
                <>
                  <Play size={13} aria-hidden="true" />
                  {t("autopilot.collectBtn")}
                </>
              )}
            </button>
          </aside>

          {/* Right evidence & timeline workspace */}
          <main className="flex min-h-0 flex-col overflow-hidden bg-bg">
            {error && (
              <div
                role="alert"
                className="mx-4 mt-3 flex items-center gap-2 rounded-lg border border-danger/30 bg-danger/10 px-3 py-2 text-xs text-danger"
              >
                <ShieldAlert size={14} className="shrink-0" aria-hidden="true" />
                <span className="break-words">{error}</span>
              </div>
            )}

            {!report ? (
              <div className="flex flex-1 flex-col items-center justify-center gap-3 p-8 text-center">
                <div className="flex size-12 items-center justify-center rounded-xl border border-edge bg-panel text-neutral-400">
                  <Activity size={22} aria-hidden="true" />
                </div>
                <p className="max-w-md text-xs leading-relaxed text-weak">{t("autopilot.emptyHint")}</p>
              </div>
            ) : (
              <div className="flex min-h-0 flex-1 flex-col overflow-hidden">
                {/* Summary banner */}
                <div className="flex shrink-0 flex-wrap items-center justify-between gap-3 border-b border-edge bg-panel/60 px-4 py-3">
                  <div className="flex items-center gap-3">
                    <div className="flex items-baseline gap-1.5 rounded-lg border border-edge bg-bg px-3 py-1.5">
                      <span className="text-[10px] uppercase tracking-wider text-weak">
                        {t("autopilot.healthScore")}
                      </span>
                      <span className={`font-mono text-lg font-bold tabular-nums ${scoreTone}`}>
                        {report.healthScore}
                      </span>
                      <span className="font-mono text-[10px] text-weak">/100</span>
                    </div>
                    <div className="min-w-0">
                      <div className="flex items-center gap-2">
                        <span className="truncate text-xs font-semibold text-neutral-100">
                          {report.title}
                        </span>
                        <span className="rounded border border-edge bg-bg px-1.5 py-0.5 font-mono text-[10px] text-weak">
                          {t("autopilot.elapsed", { ms: report.totalElapsedMs })}
                        </span>
                      </div>
                      <p className="font-mono text-[10px] text-weak">{report.id}</p>
                    </div>
                  </div>
                  <div className="flex flex-wrap items-center gap-1.5">
                    <button
                      type="button"
                      onClick={handleSendToAi}
                      className="flex items-center gap-1.5 rounded-md border border-neutral-300/20 bg-neutral-100 px-2.5 py-1.5 text-xs font-semibold text-neutral-950 transition-colors hover:bg-white"
                    >
                      <Sparkles size={13} aria-hidden="true" />
                      {t("autopilot.sendToAi")}
                    </button>
                    <button
                      type="button"
                      onClick={() => void handleCopyMarkdown()}
                      className="toolbar-button"
                    >
                      <Copy size={13} aria-hidden="true" />
                      {t("autopilot.copyMd")}
                    </button>
                    <button
                      type="button"
                      onClick={() => void handleExportMarkdown()}
                      className="toolbar-button"
                    >
                      <Download size={13} aria-hidden="true" />
                      {t("autopilot.exportMd")}
                    </button>
                  </div>
                </div>

                {/* 4-Layer Cards */}
                <div className="grid shrink-0 grid-cols-2 gap-2.5 border-b border-edge p-4 lg:grid-cols-4">
                  {report.layers.map((layer: IncidentLayerResult) => {
                    const st = layerStatusStyle(layer.status);
                    return (
                      <div
                        key={layer.layer}
                        className="flex min-w-0 flex-col gap-1.5 rounded-lg border border-edge bg-panel p-2.5"
                      >
                        <div className="flex items-center justify-between gap-1.5">
                          <span className="flex min-w-0 items-center gap-1.5 text-xs font-medium text-neutral-200">
                            <LayerIcon layer={layer.layer} />
                            <span className="truncate">{layer.label}</span>
                          </span>
                          <span
                            className={`shrink-0 rounded border px-1.5 py-0.5 text-[10px] font-medium ${st.badge}`}
                          >
                            {t(st.key)}
                          </span>
                        </div>
                        <p className="line-clamp-2 text-[11px] leading-snug text-weak" title={layer.summary}>
                          {layer.summary}
                        </p>
                        {layer.metrics.length > 0 && (
                          <div className="mt-auto flex flex-wrap gap-1 pt-1">
                            {layer.metrics.slice(0, 3).map(([k, v]) => (
                              <span
                                key={k}
                                className="rounded bg-bg px-1.5 py-0.5 font-mono text-[10px] text-neutral-300"
                              >
                                {k}: {v}
                              </span>
                            ))}
                          </div>
                        )}
                      </div>
                    );
                  })}
                </div>

                {/* Lower Tabbed View */}
                <div className="flex shrink-0 items-center gap-1 border-b border-edge bg-sidebar/50 px-4 py-1.5 text-xs">
                  <button
                    type="button"
                    onClick={() => setActiveTab("findings")}
                    className={`flex items-center gap-1.5 rounded-md px-2.5 py-1 transition-colors ${
                      activeTab === "findings"
                        ? "bg-panel font-medium text-neutral-100"
                        : "text-weak hover:text-neutral-200"
                    }`}
                  >
                    <AlertTriangle size={12} aria-hidden="true" />
                    {t("autopilot.tabFindings", { count: report.findings.length })}
                  </button>
                  <button
                    type="button"
                    onClick={() => setActiveTab("timeline")}
                    className={`flex items-center gap-1.5 rounded-md px-2.5 py-1 transition-colors ${
                      activeTab === "timeline"
                        ? "bg-panel font-medium text-neutral-100"
                        : "text-weak hover:text-neutral-200"
                    }`}
                  >
                    <Clock size={12} aria-hidden="true" />
                    {t("autopilot.tabTimeline", { count: report.timeline.length })}
                  </button>
                  <button
                    type="button"
                    onClick={() => setActiveTab("markdown")}
                    className={`flex items-center gap-1.5 rounded-md px-2.5 py-1 transition-colors ${
                      activeTab === "markdown"
                        ? "bg-panel font-medium text-neutral-100"
                        : "text-weak hover:text-neutral-200"
                    }`}
                  >
                    <FileText size={12} aria-hidden="true" />
                    {t("autopilot.tabMarkdown")}
                  </button>
                </div>

                <div className="min-h-0 flex-1 overflow-y-auto p-4">
                  {activeTab === "findings" && (
                    <div className="space-y-2">
                      {report.findings.length === 0 ? (
                        <div className="flex items-center gap-2 rounded-lg border border-edge bg-panel px-3 py-2.5 text-xs text-ok">
                          <CheckCircle2 size={14} aria-hidden="true" />
                          <span>{t("autopilot.noFindings")}</span>
                        </div>
                      ) : (
                        report.findings.map((f, i) => (
                          <div
                            key={`${f.layer}-${i}`}
                            className="flex items-start gap-2.5 rounded-lg border border-edge bg-panel px-3 py-2.5 text-xs"
                          >
                            <span
                              className={`mt-0.5 shrink-0 rounded px-1.5 py-0.5 font-mono text-[10px] uppercase ${
                                f.severity === "critical"
                                  ? "bg-danger/15 text-danger"
                                  : "bg-warn/15 text-warn"
                              }`}
                            >
                              {f.severity}
                            </span>
                            <div className="min-w-0 flex-1">
                              <p className="font-medium text-neutral-100">{f.title}</p>
                              <p className="mt-0.5 break-words text-[11px] text-weak">{f.detail}</p>
                            </div>
                            <span className="shrink-0 font-mono text-[10px] uppercase text-weak">
                              {f.layer}
                            </span>
                          </div>
                        ))
                      )}
                      {report.layers.some((l) => l.evidence.trim()) && (
                        <details className="mt-3 rounded-lg border border-edge bg-panel">
                          <summary className="cursor-pointer px-3 py-2 text-xs text-weak hover:text-neutral-200">
                            {t("autopilot.rawEvidence")}
                          </summary>
                          <div className="space-y-3 border-t border-edge p-3">
                            {report.layers
                              .filter((l) => l.evidence.trim())
                              .map((l) => (
                                <div key={l.layer}>
                                  <p className="mb-1 text-[11px] font-medium text-neutral-300">{l.label}</p>
                                  <pre className="max-h-44 overflow-auto rounded border border-edge bg-bg p-2 font-mono text-[11px] leading-relaxed text-neutral-300">
                                    {l.evidence}
                                  </pre>
                                </div>
                              ))}
                          </div>
                        </details>
                      )}
                    </div>
                  )}

                  {activeTab === "timeline" && (
                    <div className="space-y-1.5">
                      {report.timeline.length === 0 ? (
                        <p className="text-xs text-weak">{t("autopilot.noTimeline")}</p>
                      ) : (
                        report.timeline.map((ev, i) => (
                          <div
                            key={`${ev.timestamp}-${i}`}
                            className="flex flex-wrap items-baseline gap-2 rounded-md border border-edge/80 bg-panel px-3 py-2 text-xs"
                          >
                            <span className="shrink-0 font-mono text-[10px] text-weak tabular-nums">
                              {ev.timestamp}
                            </span>
                            <span className="shrink-0 rounded bg-bg px-1.5 py-0.5 font-mono text-[10px] uppercase text-neutral-300">
                              {ev.layer}
                            </span>
                            <span className="shrink-0 font-mono text-[11px] text-neutral-200">
                              {ev.source}
                            </span>
                            <span className="min-w-0 flex-1 break-words text-weak">{ev.message}</span>
                          </div>
                        ))
                      )}
                    </div>
                  )}

                  {activeTab === "markdown" && (
                    <pre className="whitespace-pre-wrap break-words rounded-lg border border-edge bg-panel p-3 font-mono text-[11px] leading-relaxed text-neutral-200">
                      {report.markdown}
                    </pre>
                  )}
                </div>
              </div>
            )}
          </main>
        </div>
      </div>
    </div>
  );
}
