import { useEffect, useMemo, useRef, useState } from "react";
import {
  AlertTriangle,
  CheckCircle2,
  Clock,
  GitBranch,
  Globe,
  Hash,
  Loader2,
  Play,
  ShieldCheck,
  Sparkles,
  XCircle,
} from "lucide-react";
import { Select } from "../Select";
import { devOpsIpc, type HttpSavedRequest } from "../../lib/devOpsIpc";
import {
  opsEngineIpc,
  type SystemInventoryReport,
  type TopologyQueryReport,
  type TraceDiagnoseReport,
  type TraceSpanNode,
  type ReleaseAlignmentItem,
} from "../../lib/opsEngineIpc";
import { useI18nStore } from "../../lib/i18n";
import { useToastStore } from "../../stores/toast";
import { errMsg } from "../../lib/error";
import type { ChangeDraftPrefill } from "./AiOpsChangesTab";

interface Props {
  inventory: SystemInventoryReport | null;
  topology: TopologyQueryReport | null;
  initialService?: string;
  autoSampleToken?: number;
  onCreateChangeDraft?: (draft: ChangeDraftPrefill) => void;
  onReportChange?: (report: TraceDiagnoseReport | null) => void;
}

const SAMPLE_SPANS = [
  {
    spanId: "gw-1",
    parentSpanId: null,
    service: "ingress-nginx",
    operation: "POST /api/login",
    layer: "gateway",
    podName: "ingress-nginx-0",
    startOffsetMs: 0,
    durationMs: 800,
    timestamp: "2026-12-09T14:40:00.000Z",
    status: "ok",
    httpStatus: 200,
    evidence: "POST /api/login HTTP/1.1 200 upstream_response_time=0.782s trace_id=tr-login-800ms",
    source: "gateway",
  },
  {
    spanId: "pod-auth",
    parentSpanId: "gw-1",
    service: "auth-service",
    operation: "LoginController.authenticate",
    layer: "pod",
    podName: "auth-service-7f9b8-xk2",
    startOffsetMs: 18,
    durationMs: 782,
    timestamp: "2026-12-09T14:40:00.018Z",
    status: "ok",
    httpStatus: 200,
    evidence: "pod=auth-service-7f9b8-xk2 rs=auth-service-7f9b8 rev=12 thread=http-nio-8080-exec-19",
    source: "k8s-pod",
  },
  {
    spanId: "redis-1",
    parentSpanId: "pod-auth",
    service: "prod-redis",
    operation: "GET session:token:8801",
    layer: "cache",
    host: "192.0.2.30",
    startOffsetMs: 30,
    durationMs: 12,
    timestamp: "2026-12-09T14:40:00.030Z",
    status: "ok",
    evidence: "redis db0 GET session:token:8801 -> miss (12ms)",
    source: "redis",
  },
  {
    spanId: "db-lock",
    parentSpanId: "pod-auth",
    service: "prod-mysql",
    operation: "UPDATE user_sessions SET last_login = NOW() WHERE uid = ?",
    layer: "database",
    host: "192.0.2.30",
    startOffsetMs: 63,
    durationMs: 737,
    timestamp: "2026-12-09T14:40:00.063Z",
    status: "slow",
    sqlStatement: "UPDATE user_sessions SET last_login = NOW() WHERE uid = ? AND tenant_id = ?",
    dbWaitEvent: "InnoDB row lock wait",
    evidence: "trx_id=98231 blocking_trx=98110 table=user_sessions index=PRIMARY lock_wait_ms=737",
    source: "mysql",
  },
];

const SAMPLE_RELEASES = [
  {
    service: "auth-service",
    namespace: "prod",
    revision: "12",
    image: "registry.internal/auth-service:2.8.1",
    replicaSet: "auth-service-7f9b8",
    releasedAt: "2026-12-09T14:28:00.000Z",
  },
];

const SAMPLE_CONCURRENT_DB_ANOMALIES = [
  {
    id: "sample-uncorr-1",
    dbId: "sample-mysql-prod",
    dbName: "prod-mysql",
    dbType: "mysql",
    host: "192.0.2.30",
    waitEvent: "Sending data",
    durationMs: 10420,
    sqlStatement:
      "SELECT tenant_id, COUNT(*) FROM billing_daily_report WHERE day >= '2026-11-01' GROUP BY tenant_id",
    timestamp: "2026-12-09T14:39:50.000Z",
    correlation: "concurrent_uncorrelated",
    reason: "未携带本次请求的 trace_id（tr-login-800ms），已与关键路径根因隔离，仅作同期并发参考。",
    evidence: "processlist_id=44180 user=bi_readonly duration_ms=10420 (no trace_id match)",
  },
];

export function AiOpsTraceTab({
  inventory,
  topology,
  initialService,
  autoSampleToken = 0,
  onCreateChangeDraft,
  onReportChange,
}: Props) {
  const t = useI18nStore((s) => s.t);
  const [traceId, setTraceId] = useState("");
  const [probeUrl, setProbeUrl] = useState("");
  const [service, setService] = useState(initialService ?? "");
  const [dbId, setDbId] = useState("");
  const [obsId, setObsId] = useState("");
  const [loading, setLoading] = useState(false);
  const [report, setReport] = useState<TraceDiagnoseReport | null>(null);
  const [reportContext, setReportContext] = useState<{ service: string; probeUrl: string } | null>(null);
  const [traceError, setTraceError] = useState<string>("");
  const [selectedSpanId, setSelectedSpanId] = useState<string>("");
  const [savedRequests, setSavedRequests] = useState<HttpSavedRequest[]>([]);

  const urlInputRef = useRef<HTMLInputElement>(null);
  const traceIdInputRef = useRef<HTMLInputElement>(null);
  const prevInitialServiceRef = useRef<string | undefined>(initialService);
  const lastSampleTokenRef = useRef(0);
  const reqSeqRef = useRef(0);

  useEffect(() => {
    let active = true;
    const listFn = devOpsIpc.httpSavedRequestList;
    if (typeof listFn !== "function") return;
    void Promise.resolve(listFn())
      .then((list) => {
        if (!active || !Array.isArray(list)) return;
        setSavedRequests(
          list.filter(
            (r) =>
              r.protocol === "http" &&
              r.method.toUpperCase() === "GET" &&
              (!r.channelKind || r.channelKind === "direct") &&
              Boolean(r.url?.trim()),
          ),
        );
      })
      .catch(() => {});
    return () => {
      active = false;
    };
  }, []);

  useEffect(() => {
    if (initialService !== prevInitialServiceRef.current) {
      prevInitialServiceRef.current = initialService;
      if (initialService) {
        setService(initialService);
      }
    }
  }, [initialService]);

  const obsConnections = useMemo(
    () => (inventory?.infra ?? []).filter((i) => i.category === "observability"),
    [inventory],
  );

  const selectedSpan: TraceSpanNode | null = useMemo(() => {
    if (!report) return null;
    return (
      report.spans.find((s) => s.spanId === selectedSpanId) ??
      report.spans.find((s) => s.spanId === report.rootCauses[0]?.spanId) ??
      report.spans[0] ??
      null
    );
  }, [report, selectedSpanId]);

  const runDiagnose = async (useSample = false, urlOverride?: string) => {
    const seq = ++reqSeqRef.current;
    const capturedService = useSample ? "auth-service" : service;
    const capturedProbeUrl = useSample ? "" : (urlOverride ?? probeUrl).trim();
    setLoading(true);
    setTraceError("");
    setReport(null);
    setReportContext(null);
    setSelectedSpanId("");
    onReportChange?.(null);
    try {
      const res = await opsEngineIpc.traceDiagnose(
        useSample
          ? {
              traceId: "tr-login-800ms",
              service: "auth-service",
              spans: SAMPLE_SPANS,
              releaseEvents: SAMPLE_RELEASES,
              offlineSample: true,
              sampleConcurrentDbAnomalies: SAMPLE_CONCURRENT_DB_ANOMALIES,
            }
          : {
              traceId: traceId.trim() || undefined,
              url: capturedProbeUrl || undefined,
              service: capturedService || undefined,
              dbId: dbId || undefined,
              obsId: obsId || undefined,
            },
      );
      if (reqSeqRef.current !== seq) return;
      const nextReport = useSample ? { ...res, isSample: res.isSample ?? true } : res;
      setReport(nextReport);
      setReportContext({ service: capturedService, probeUrl: capturedProbeUrl });
      onReportChange?.(nextReport);
      setSelectedSpanId(nextReport.rootCauses[0]?.spanId ?? nextReport.spans[0]?.spanId ?? "");
    } catch (e) {
      if (reqSeqRef.current !== seq) return;
      const msg = errMsg(e);
      setReport(null);
      setReportContext(null);
      setSelectedSpanId("");
      setTraceError(msg);
      onReportChange?.(null);
      useToastStore.getState().push("error", msg);
    } finally {
      if (reqSeqRef.current === seq) setLoading(false);
    }
  };

  const runDiagnoseRef = useRef(runDiagnose);
  runDiagnoseRef.current = runDiagnose;
  useEffect(() => {
    if (autoSampleToken > 0 && autoSampleToken !== lastSampleTokenRef.current) {
      lastSampleTokenRef.current = autoSampleToken;
      void runDiagnoseRef.current(true);
    }
  }, [autoSampleToken]);

  const bottleneck = report?.rootCauses[0];
  const bottleneckSpan = report?.spans.find((span) => span.spanId === bottleneck?.spanId);
  const hasNoTraceData = Boolean(report && (report.status === "no_data" || report.spans.length === 0));

  return (
    <div data-testid="aiops-trace-tab" className="flex min-h-0 flex-1 flex-col gap-3 overflow-hidden p-4">
      <div className="space-y-3 rounded-xl border border-edge bg-panel p-3.5">
        {/* Row 1: Clear Labeled Primary Inputs + Actions */}
        <div className="grid grid-cols-1 gap-3 lg:grid-cols-[minmax(0,1.4fr)_minmax(0,1fr)_auto] lg:items-end">
          <div className="min-w-0 space-y-1">
            <div className="flex items-center justify-between gap-2">
              <label
                htmlFor="trace-probe-url"
                className="flex items-center gap-1.5 text-[11px] font-medium text-neutral-300"
              >
                <Globe size={11} className="text-weak" aria-hidden="true" />
                <span>{t("aiops.traceUrlLabel")}</span>
              </label>
              {savedRequests.length > 0 && savedRequests.length <= 2 && (
                <div
                  className="flex min-w-0 items-center gap-1"
                  role="group"
                  aria-label={t("aiops.traceSavedEndpoints")}
                >
                  {savedRequests.map((request) => (
                    <button
                      key={request.id}
                      type="button"
                      onClick={() => {
                        setProbeUrl(request.url);
                        urlInputRef.current?.focus();
                      }}
                      className="h-6 max-w-32 min-w-0 truncate rounded border border-edge bg-bg px-2 text-[10.5px] text-neutral-200 hover:bg-raised"
                      title={request.url}
                    >
                      {request.name || request.url}
                    </button>
                  ))}
                </div>
              )}
              {savedRequests.length > 2 && (
                <div className="w-40 shrink-0">
                  <Select
                    aria-label={t("aiops.tracePickSaved")}
                    value=""
                    onValueChange={(nextUrl) => {
                      if (nextUrl) setProbeUrl(nextUrl);
                    }}
                    className="w-full !h-6 !min-h-0 !py-0 !text-[10.5px]"
                    options={[
                      { value: "", label: t("aiops.tracePickSaved") },
                      ...savedRequests.map((r) => ({
                        value: r.url,
                        label: `${r.method} ${r.name}`,
                      })),
                    ]}
                  />
                </div>
              )}
            </div>
            <input
              ref={urlInputRef}
              id="trace-probe-url"
              aria-label="probe_url"
              value={probeUrl}
              onChange={(e) => setProbeUrl(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "Enter" && !loading) void runDiagnose(false);
              }}
              placeholder={t("aiops.traceUrlPlaceholder")}
              className="ui-input h-9 w-full px-3 font-mono text-xs"
            />
          </div>

          <div className="min-w-0 space-y-1">
            <label
              htmlFor="trace-id-input"
              className="flex items-center gap-1.5 text-[11px] font-medium text-neutral-300"
            >
              <Hash size={11} className="text-weak" aria-hidden="true" />
              <span>{t("aiops.traceIdLabel")}</span>
            </label>
            <input
              ref={traceIdInputRef}
              id="trace-id-input"
              aria-label="trace_id"
              value={traceId}
              onChange={(e) => setTraceId(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "Enter" && !loading) void runDiagnose(false);
              }}
              placeholder={t("aiops.traceIdPlaceholder")}
              className="ui-input h-9 w-full px-3 font-mono text-xs"
            />
          </div>

          <div className="flex shrink-0 items-center gap-2">
            <button
              type="button"
              disabled={loading}
              onClick={() => void runDiagnose(false)}
              className="ui-btn ui-btn-primary !h-9 whitespace-nowrap !px-4"
            >
              {loading ? <Loader2 size={13} className="animate-spin" /> : <Play size={13} />}
              <span>{loading ? t("aiops.traceRunning") : t("aiops.traceRun")}</span>
            </button>
            <button
              type="button"
              disabled={loading}
              onClick={() => void runDiagnose(true)}
              className="ui-btn ui-btn-secondary !h-9 whitespace-nowrap"
            >
              <Sparkles size={12} />
              <span>{t("aiops.traceLoadSample")}</span>
            </button>
          </div>
        </div>

        {/* Row 2: Generous Non-Truncated Optional Scope Selectors */}
        <div className="grid grid-cols-1 gap-2 border-t border-edge/70 pt-2.5 sm:grid-cols-3">
          <Select
            aria-label={t("aiops.scopeServicePrefix")}
            value={service}
            onValueChange={setService}
            className="w-full !h-8 !min-h-0 !py-1 !text-xs"
            options={[
              { value: "", label: `${t("aiops.scopeServicePrefix")}: ${t("aiops.traceNoneOption")}` },
              ...(topology?.services.map((s) => ({ value: s.name, label: s.name })) ?? []),
            ]}
          />
          <Select
            aria-label={t("aiops.traceDbSource")}
            value={dbId}
            onValueChange={setDbId}
            className="w-full !h-8 !min-h-0 !py-1 !text-xs"
            options={[
              { value: "", label: `${t("aiops.layerDb")}: ${t("aiops.traceNoneOption")}` },
              ...(inventory?.databases.map((d) => ({ value: d.id, label: `${d.name} (${d.dbType})` })) ?? []),
            ]}
          />
          <Select
            aria-label={t("aiops.traceObsSource")}
            value={obsId}
            onValueChange={setObsId}
            className="w-full !h-8 !min-h-0 !py-1 !text-xs"
            options={[
              { value: "", label: `${t("aiops.traceObsSource")}: ${t("aiops.traceNoneOption")}` },
              ...obsConnections.map((o) => ({ value: o.id, label: `${o.name} (${o.kind})` })),
            ]}
          />
        </div>
      </div>

      {!report ? (
        traceError ? (
          <div
            role="alert"
            data-testid="trace-error-banner"
            className="flex flex-1 flex-col items-center justify-center gap-2 rounded-xl border border-danger/35 bg-danger/[0.06] p-8 text-xs text-danger"
          >
            <XCircle size={18} />
            <span className="max-w-lg text-center">{traceError}</span>
          </div>
        ) : (
          <div className="flex min-h-0 flex-1 overflow-y-auto rounded-xl border border-edge bg-panel/60 p-6">
            <div className="m-auto flex w-full max-w-2xl flex-col items-center gap-3 text-center">
              <p className="text-xs text-weak">{t("aiops.traceEmpty")}</p>
            </div>
          </div>
        )
      ) : (
        <div className="flex min-h-0 flex-1 flex-col gap-3 overflow-y-auto pr-0.5">
          {/* Top KPI Strip */}
          <div className="grid grid-cols-1 gap-3 md:grid-cols-3">
            <div className="min-w-0 rounded-xl border border-edge bg-panel px-3.5 py-2.5">
              <div className="flex min-w-0 items-center justify-between gap-2 text-[11px] text-weak">
                <span className="flex shrink-0 items-center gap-1.5">
                  <span>{t("aiops.traceTotalDuration")}</span>
                  {report.isSample && (
                    <span
                      data-testid="trace-sample-badge"
                      className="rounded border border-warn/40 bg-warn/10 px-1.5 py-0.5 text-[10px] font-medium text-warn"
                    >
                      {t("aiops.traceSampleBadge")}
                    </span>
                  )}
                </span>
                <span className="min-w-0 truncate font-mono text-[10.5px]" title={report.traceId}>
                  {report.traceId}
                </span>
              </div>
              <div className="mt-1 flex min-w-0 items-baseline gap-2">
                {hasNoTraceData ? (
                  <span
                    data-testid="trace-no-data-status"
                    className="inline-flex shrink-0 items-center gap-1.5 font-mono text-sm font-semibold text-warn"
                  >
                    <AlertTriangle size={14} className="shrink-0" />
                    <span>{t("aiops.traceNoData")}</span>
                  </span>
                ) : (
                  <span
                    data-testid="trace-total-duration"
                    className={`shrink-0 font-mono text-lg font-semibold tabular-nums ${
                      report.status === "error"
                        ? "text-danger"
                        : report.status === "slow"
                          ? "text-warn"
                          : "text-ok"
                    }`}
                  >
                    {report.totalDurationMs.toFixed(0)} ms
                  </span>
                )}
                <span className="min-w-0 truncate font-mono text-[10.5px] text-weak">
                  {report.traceStartTime}
                </span>
              </div>
            </div>

            <div className="min-w-0 rounded-xl border border-edge bg-panel px-3.5 py-2.5">
              <div className="text-[11px] text-weak">{t("aiops.traceTopBottleneck")}</div>
              {bottleneck ? (
                <div className="mt-1">
                  <div className="truncate text-xs font-medium text-neutral-100">
                    {bottleneck.service} · {bottleneck.attributionMs.toFixed(0)} ms (
                    {bottleneck.sharePct.toFixed(1)}%)
                  </div>
                  <div
                    className="truncate font-mono text-[10.5px] text-weak"
                    title={bottleneck.evidenceSummary}
                  >
                    {bottleneckSpan?.dbWaitEvent || bottleneck.evidenceSummary}
                  </div>
                </div>
              ) : (
                <div className="mt-1 text-xs text-weak">—</div>
              )}
            </div>

            <div className="min-w-0 rounded-xl border border-edge bg-panel px-3.5 py-2.5">
              <div className="flex items-center gap-1.5 text-[11px] text-weak">
                <GitBranch size={12} />
                <span>{t("aiops.traceReleaseAlign")}</span>
              </div>
              {report.releaseAlignments[0] ? (
                <div className="mt-1">
                  <div className="flex items-center gap-1.5 text-xs font-medium text-neutral-100">
                    <span className="truncate">
                      {report.releaseAlignments[0].service}
                      {report.releaseAlignments[0].revision
                        ? ` rev#${report.releaseAlignments[0].revision}`
                        : ""}
                    </span>
                    {report.releaseAlignments[0].suspectRecentRelease && (
                      <span className="shrink-0 rounded border border-warn/40 bg-warn/10 px-1.5 py-0.5 text-[10px] text-warn">
                        {t("aiops.traceSuspectRelease")}
                      </span>
                    )}
                  </div>
                  <ReleaseTiming release={report.releaseAlignments[0]} />
                </div>
              ) : (
                <div className="mt-1 text-xs text-weak">—</div>
              )}
            </div>
          </div>

          {/* Waterfall + Evidence Inspector */}
          <div className="grid shrink-0 grid-cols-1 items-start gap-3 lg:grid-cols-[minmax(0,1.45fr)_minmax(260px,1fr)]">
            {hasNoTraceData ? (
              <div
                data-testid="trace-no-data-banner"
                className="flex items-start gap-2 rounded-lg border border-warn/35 bg-warn/[0.06] px-3 py-2.5 text-xs text-warn"
              >
                <AlertTriangle size={14} className="mt-0.5 shrink-0" />
                <div className="space-y-1">
                  <div className="font-medium">{t("aiops.traceNoData")}</div>
                  <p className="text-[11px] text-neutral-300">
                    {report.summary || t("aiops.traceNoDataHint")}
                  </p>
                </div>
              </div>
            ) : (
              <TraceWaterfall
                report={report}
                selectedId={selectedSpan?.spanId}
                onSelect={setSelectedSpanId}
              />
            )}
            <div
              data-testid="trace-evidence-inspector"
              className="flex min-w-0 flex-col self-stretch overflow-hidden rounded-xl border border-edge bg-panel p-3"
            >
              <div className="mb-2 flex items-center justify-between gap-2 text-xs font-medium text-neutral-100">
                <span className="truncate">{t("aiops.traceEvidence")}</span>
                {selectedSpan && (
                  <span className="shrink-0 font-mono text-[10px] uppercase text-weak">
                    {selectedSpan.source}
                  </span>
                )}
              </div>
              {!selectedSpan ? (
                <div className="flex flex-1 items-center justify-center text-xs text-weak">
                  {t("aiops.traceSelectSpan")}
                </div>
              ) : (
                <div className="space-y-2 text-xs">
                  <div className="flex min-w-0 items-center justify-between gap-2">
                    <span
                      className="min-w-0 truncate font-medium text-neutral-100"
                      title={selectedSpan.service}
                    >
                      {selectedSpan.service}
                    </span>
                    <span
                      className={`inline-flex shrink-0 items-center gap-1 font-mono text-[10.5px] ${
                        selectedSpan.status === "error"
                          ? "text-danger"
                          : selectedSpan.status === "slow"
                            ? "text-warn"
                            : "text-ok"
                      }`}
                    >
                      {selectedSpan.status === "error" ? (
                        <XCircle size={12} />
                      ) : selectedSpan.status === "slow" ? (
                        <AlertTriangle size={12} />
                      ) : (
                        <CheckCircle2 size={12} />
                      )}
                      {Number(selectedSpan.durationMs.toFixed(1))} ms
                    </span>
                  </div>
                  <div className="grid grid-cols-2 gap-2 rounded-lg border border-edge bg-bg p-2 font-mono text-[10.5px]">
                    <div>
                      <span className="text-weak">{t("aiops.traceSelfTime")}: </span>
                      <span className="text-neutral-100">{Number(selectedSpan.selfMs.toFixed(1))} ms</span>
                    </div>
                    <div>
                      <span className="text-weak">{t("aiops.traceSharePct")}: </span>
                      <span className="text-neutral-100">{selectedSpan.sharePct.toFixed(1)}%</span>
                    </div>
                    <div>
                      <span className="text-weak">{t("aiops.traceTimeSource")}: </span>
                      <span className="text-neutral-200">
                        {selectedSpan.timeSource === "event_time"
                          ? t("aiops.traceEventTime")
                          : t("aiops.traceObservedTime")}
                      </span>
                    </div>
                    {selectedSpan.podName && (
                      <div className="truncate">
                        <span className="text-weak">Pod: </span>
                        <span className="text-neutral-200">{selectedSpan.podName}</span>
                      </div>
                    )}
                    {selectedSpan.host && (
                      <div className="truncate">
                        <span className="text-weak">Host: </span>
                        <span className="text-neutral-200">{selectedSpan.host}</span>
                      </div>
                    )}
                    {selectedSpan.dbWaitEvent && (
                      <div className="col-span-2 truncate text-warn">Wait: {selectedSpan.dbWaitEvent}</div>
                    )}
                  </div>
                  {selectedSpan.sqlStatement && (
                    <pre className="overflow-x-auto whitespace-pre-wrap wrap-anywhere text-balance rounded-lg border border-edge bg-bg p-2 font-mono text-[10.5px] text-neutral-200">
                      {selectedSpan.sqlStatement}
                    </pre>
                  )}
                  {selectedSpan.evidence && (
                    <pre className="max-h-40 overflow-auto whitespace-pre-wrap wrap-anywhere text-balance rounded-lg border border-edge bg-bg p-2 font-mono text-[10.5px] text-neutral-300">
                      {selectedSpan.evidence}
                    </pre>
                  )}
                </div>
              )}
            </div>
          </div>

          {/* Root Causes Ranked by Latency Attribution */}
          {report.rootCauses.length > 0 && (
            <div className="rounded-xl border border-edge bg-panel p-3">
              <div className="mb-2 flex flex-wrap items-center justify-between gap-2 text-xs font-medium text-neutral-100">
                <div className="flex items-center gap-1.5">
                  <Clock size={13} />
                  <span>{t("aiops.traceRootCauses")}</span>
                </div>
                {onCreateChangeDraft && !report.isSample && (
                  <button
                    type="button"
                    onClick={() => {
                      const top = report.rootCauses[0];
                      const topSpan = report.spans.find((s) => s.spanId === top.spanId);
                      const allHosts = inventory?.groups.flatMap((g) => g.hosts) ?? [];
                      const matchedHost = (() => {
                        if (topSpan?.host) {
                          const byHost = allHosts.filter((h) => h.host === topSpan.host);
                          if (byHost.length === 1) return byHost[0];
                        }
                        if (top.service) {
                          const byAlias = allHosts.filter((h) => h.alias === top.service);
                          if (byAlias.length === 1) return byAlias[0];
                        }
                        return undefined;
                      })();
                      const boundService = reportContext?.service || "";
                      const boundProbeUrl = reportContext?.probeUrl || "";
                      onCreateChangeDraft({
                        title: `${boundService || top.service}: ${top.title}`.slice(0, 96),
                        reason: `Trace ${report.traceId} (${report.totalDurationMs.toFixed(0)}ms): ${top.evidenceSummary}`,
                        impact: top.nextCheck,
                        hostIds: matchedHost ? [matchedHost.id] : undefined,
                        group: undefined,
                        verifyKind: boundProbeUrl ? "http" : undefined,
                        verifyTarget: boundProbeUrl || undefined,
                        nonHostHint: matchedHost ? undefined : t("aiops.changesNonHostWarning"),
                      });
                    }}
                    className="inline-flex items-center gap-1 rounded-md border border-edge bg-bg px-2.5 py-1 text-[11px] font-normal text-neutral-200 hover:border-white/20"
                  >
                    <ShieldCheck size={11} />
                    <span>{t("aiops.actionCreatePlan")}</span>
                  </button>
                )}
              </div>
              <div className="space-y-1.5">
                {report.rootCauses.map((rc) => (
                  <button
                    key={rc.spanId}
                    type="button"
                    onClick={() => setSelectedSpanId(rc.spanId)}
                    className="flex w-full items-start justify-between gap-3 rounded-lg border border-edge bg-bg/70 px-3 py-2 text-left hover:border-white/20"
                  >
                    <div className="min-w-0">
                      <div className="flex items-center gap-2 text-xs font-medium text-neutral-100">
                        <span className="font-mono text-weak">#{rc.rank}</span>
                        <span className="truncate">{rc.title}</span>
                        <span className="shrink-0 rounded border border-ok/35 bg-ok/10 px-1.5 py-0.5 text-[9.5px] font-normal text-ok">
                          {t("aiops.traceCorrelatedBadge")}
                        </span>
                      </div>
                      <div className="mt-0.5 truncate font-mono text-[10.5px] text-weak">
                        {rc.evidenceSummary}
                      </div>
                    </div>
                    <span
                      className={`shrink-0 rounded border px-1.5 py-0.5 font-mono text-[10px] ${
                        rc.confidence === "high"
                          ? "border-danger/40 text-danger"
                          : rc.confidence === "medium"
                            ? "border-warn/40 text-warn"
                            : "border-edge text-weak"
                      }`}
                    >
                      {rc.sharePct.toFixed(1)}%
                    </span>
                  </button>
                ))}
              </div>
            </div>
          )}

          {/* Data Source & Telemetry Gaps (surfaces offline DB / Obs / K8s / HTTP errors honestly) */}
          {report.gaps && report.gaps.length > 0 && (
            <div
              data-testid="trace-gaps-panel"
              className="rounded-xl border border-warn/35 bg-warn/[0.05] p-3"
            >
              <div className="mb-1.5 flex items-center gap-1.5 text-xs font-medium text-warn">
                <AlertTriangle size={13} />
                <span>{t("aiops.traceGapsTitle")}</span>
              </div>
              <ul className="space-y-1 pl-4 text-[11px] text-neutral-300">
                {report.gaps.map((g, idx) => (
                  <li key={idx} className="list-disc">
                    {g}
                  </li>
                ))}
              </ul>
            </div>
          )}

          {/* Concurrent Uncorrelated DB Activity (strictly separated from root cause!) */}
          {report.concurrentDbAnomalies && report.concurrentDbAnomalies.length > 0 && (
            <div
              data-testid="trace-concurrent-db-anomalies"
              className="rounded-xl border border-warn/35 bg-warn/[0.04] p-3"
            >
              <div className="mb-2 flex items-center justify-between gap-2 text-xs font-medium text-warn">
                <span className="inline-flex items-center gap-1.5">
                  <AlertTriangle size={13} />
                  <span>{t("aiops.traceConcurrentDbTitle")}</span>
                </span>
                <span className="font-mono text-[10.5px]">{report.concurrentDbAnomalies.length}</span>
              </div>
              <div className="space-y-1.5">
                {report.concurrentDbAnomalies.map((an) => (
                  <div key={an.id} className="rounded-lg border border-edge bg-bg/80 px-3 py-2 text-xs">
                    <div className="flex items-center justify-between gap-2">
                      <span className="font-medium text-neutral-200">
                        {an.dbName} <span className="font-mono text-[10.5px] text-weak">({an.dbType})</span> ·{" "}
                        {an.waitEvent}
                      </span>
                      <span className="font-mono text-[11px] tabular-nums text-warn">
                        {an.durationMs.toFixed(0)} ms
                      </span>
                    </div>
                    {an.sqlStatement && (
                      <pre className="mt-1 overflow-x-auto whitespace-pre-wrap break-all font-mono text-[10.5px] text-neutral-300">
                        {an.sqlStatement}
                      </pre>
                    )}
                    <div className="mt-1 text-[10.5px] text-weak">{an.reason}</div>
                  </div>
                ))}
              </div>
            </div>
          )}
        </div>
      )}
    </div>
  );
}

function ReleaseTiming({ release }: { release: ReleaseAlignmentItem }) {
  const t = useI18nStore((state) => state.t);
  const delta = release.deltaBeforeTraceSecs;
  let label = release.summary;
  if (delta != null) {
    const seconds = Math.abs(delta);
    const offset =
      seconds < 60
        ? `${seconds} s`
        : seconds < 3600
          ? `${Math.floor(seconds / 60)} min`
          : `${(seconds / 3600).toFixed(1)} h`;
    label = delta >= 0 ? t("aiops.traceReleaseBefore", { offset }) : t("aiops.traceReleaseAfter", { offset });
  }
  return (
    <div className="truncate text-[10.5px] text-weak" title={release.summary}>
      {label}
    </div>
  );
}

const TRACE_COLUMNS =
  "grid grid-cols-[minmax(0,1fr)_64px_64px_54px] items-center gap-x-2 gap-y-1 px-2 @[620px]:grid-cols-[minmax(0,1.15fr)_minmax(0,1fr)_64px_64px_54px]";

function TraceTimeline({
  span,
  childSpans,
  totalMs,
}: {
  span: TraceSpanNode;
  childSpans: TraceSpanNode[];
  totalMs: number;
}) {
  const color =
    span.status === "error" ? "bg-danger" : span.isCriticalBottleneck ? "bg-warn" : "bg-neutral-300";
  // 按真实起止时间绘制，不放大短调用。子调用覆盖区使用同一不透明底色，重叠时也只遮一次。
  const toPercent = (ms: number, duration = totalMs) => `${(ms / duration) * 100}%`;
  return (
    <span
      aria-hidden="true"
      className="relative col-span-full row-start-3 h-2 overflow-hidden rounded-sm bg-bg @[620px]:col-span-1 @[620px]:col-start-2 @[620px]:row-start-1"
    >
      <span
        className={`absolute inset-y-0 overflow-hidden rounded-sm ${color}`}
        style={{ left: toPercent(span.startOffsetMs), width: toPercent(span.durationMs) }}
      >
        {span.durationMs > 0 &&
          childSpans.map((child) => (
            <span
              key={child.spanId}
              className="absolute inset-y-0 border-y-[3px] border-bg bg-neutral-600"
              style={{
                left: toPercent(child.startOffsetMs - span.startOffsetMs, span.durationMs),
                width: toPercent(child.durationMs, span.durationMs),
              }}
            />
          ))}
      </span>
    </span>
  );
}

function TraceWaterfall({
  report,
  selectedId,
  onSelect,
}: {
  report: TraceDiagnoseReport;
  selectedId?: string;
  onSelect: (id: string) => void;
}) {
  const t = useI18nStore((state) => state.t);
  const childrenByParent = useMemo(() => {
    const groups = new Map<string, TraceSpanNode[]>();
    for (const span of report.spans) {
      if (!span.parentSpanId) continue;
      const group = groups.get(span.parentSpanId);
      if (group) group.push(span);
      else groups.set(span.parentSpanId, [span]);
    }
    return groups;
  }, [report.spans]);
  const totalMs = report.totalDurationMs > 0 ? report.totalDurationMs : 1;
  return (
    <div
      className="@container min-w-0 rounded-xl border border-edge bg-panel p-3"
      data-testid="trace-waterfall"
    >
      <div className="max-h-[28rem] overflow-y-auto">
        <div
          className={`${TRACE_COLUMNS} sticky top-0 z-10 border border-transparent bg-panel pb-2 text-right text-[11px] text-weak`}
        >
          <div className="flex min-w-0 items-center gap-2 text-left">
            <span className="text-xs font-medium text-neutral-100">{t("aiops.traceWaterfall")}</span>
            <span className="hidden rounded bg-bg px-1.5 font-mono @[420px]:inline">
              {report.spans.length}
            </span>
          </div>
          <div className="hidden justify-between font-mono text-[10px] @[620px]:flex">
            <span>0 ms</span>
            <span>{report.totalDurationMs.toFixed(0)} ms</span>
          </div>
          <span>{t("aiops.traceElapsed")}</span>
          <span>{t("aiops.traceSelfTime")}</span>
          <span>{t("aiops.traceSelfShare")}</span>
        </div>
        <div className="divide-y divide-edge">
          {report.spans.map((span) => {
            const active = selectedId === span.spanId;
            return (
              <button
                key={span.spanId}
                type="button"
                data-testid={`trace-span-${span.spanId}`}
                aria-pressed={active}
                onClick={() => onSelect(span.spanId)}
                className={`${TRACE_COLUMNS} w-full border-x border-transparent py-2.5 text-left transition-colors ${
                  active ? "bg-white/[0.07]" : "hover:bg-white/[0.03]"
                }`}
              >
                <span className="flex min-w-0 items-center gap-2">
                  <span
                    className="hidden w-16 shrink-0 truncate rounded border border-edge bg-bg px-1 py-0.5 text-center font-mono text-[9.5px] uppercase text-weak @[470px]:block"
                    title={span.layer}
                  >
                    {span.layer}
                  </span>
                  <span className="truncate text-xs font-medium text-neutral-100" title={span.service}>
                    {span.service}
                  </span>
                </span>
                <TraceTimeline
                  span={span}
                  childSpans={childrenByParent.get(span.spanId) ?? []}
                  totalMs={totalMs}
                />
                <span className="text-right font-mono text-[11px] tabular-nums text-neutral-300">
                  {span.durationMs.toFixed(0)} ms
                </span>
                <span
                  className={`text-right font-mono text-[11px] tabular-nums ${span.isCriticalBottleneck ? "text-warn" : "text-neutral-100"}`}
                >
                  {span.selfMs.toFixed(0)} ms
                </span>
                <span
                  className={`text-right font-mono text-[11px] tabular-nums ${span.isCriticalBottleneck ? "text-warn" : "text-weak"}`}
                >
                  {span.sharePct.toFixed(1)}%
                </span>
                <span
                  className="col-span-full row-start-2 truncate font-mono text-[10.5px] text-weak @[470px]:pl-[72px]"
                  title={span.operation}
                >
                  {span.operation}
                </span>
              </button>
            );
          })}
        </div>
      </div>
    </div>
  );
}
