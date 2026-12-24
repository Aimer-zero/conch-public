import { useCallback, useEffect, useRef, useState } from "react";
import { Activity, Bot, Pencil, Play, Plus, RefreshCw, Sparkles, Trash2 } from "lucide-react";
import { askAi } from "../../lib/agent/askAi";
import { openAiOpsWorkbench } from "../../lib/opsEngineIpc";
import {
  devOpsIpc,
  type InfraConnection,
  type ObsAlertItem,
  type ObsHealthSummary,
  type ObsIndexInfo,
  type ObsQueryResult,
} from "../../lib/devOpsIpc";
import { useI18n } from "../../lib/i18n";
import type { Host } from "../../lib/types";
import { useToastStore } from "../../stores/toast";
import { ConfirmDialog } from "../ConfirmDialog";
import { Select } from "../Select";
import { InfraConnectionModal, type InfraKindOption } from "./InfraConnectionModal";

const OBS_KINDS: InfraKindOption[] = [
  {
    value: "elasticsearch",
    label: "Elasticsearch / OpenSearch",
    defaultPort: 9200,
    endpointPlaceholder: "http://10.0.0.20:9200",
  },
  {
    value: "prometheus",
    label: "Prometheus",
    defaultPort: 9090,
    endpointPlaceholder: "http://10.0.0.21:9090",
  },
  {
    value: "loki",
    label: "Grafana Loki",
    defaultPort: 3100,
    endpointPlaceholder: "http://10.0.0.22:3100",
  },
];

function Sparkline({ values }: { values: number[] }) {
  if (values.length < 2) return null;
  const min = Math.min(...values);
  const max = Math.max(...values);
  const latest = values[values.length - 1];
  const span = max - min || 1;
  const w = 152;
  const h = 24;
  const coords = values.map((v, i) => ({
    x: (i / (values.length - 1)) * w,
    y: h - ((v - min) / span) * (h - 5) - 2.5,
  }));
  const pts = coords.map((p) => `${p.x.toFixed(1)},${p.y.toFixed(1)}`).join(" ");
  const area = `0,${h} ${pts} ${w},${h}`;
  const last = coords[coords.length - 1];
  return (
    <div className="flex items-center gap-2">
      <svg width={w} height={h} className="shrink-0 overflow-visible" aria-hidden="true">
        <polygon fill="rgba(161, 161, 170, 0.14)" points={area} />
        <polyline fill="none" stroke="#a1a1aa" strokeWidth="1.5" strokeLinejoin="round" points={pts} />
        <circle cx={last.x} cy={last.y} r="2.2" fill="#e4e4e7" />
      </svg>
      <span className="font-mono text-[10px] tabular-nums text-weak">
        {min.toFixed(1)}–{max.toFixed(1)} · <strong className="text-neutral-200">{latest.toFixed(2)}</strong>
      </span>
    </div>
  );
}

interface Props {
  sshHosts: Host[];
}

export function ObservabilityView({ sshHosts }: Props) {
  const { t } = useI18n();
  const [conns, setConns] = useState<InfraConnection[]>([]);
  const [activeId, setActiveId] = useState<string | null>(null);
  const [modalOpen, setModalOpen] = useState(false);
  const [editing, setEditing] = useState<InfraConnection | null>(null);

  const [subTab, setSubTab] = useState<"query" | "indices" | "alerts">("query");
  const [health, setHealth] = useState<ObsHealthSummary | null>(null);
  const [indices, setIndices] = useState<ObsIndexInfo[]>([]);
  const [alerts, setAlerts] = useState<ObsAlertItem[]>([]);
  const [target, setTarget] = useState("_all");
  const [query, setQuery] = useState("");
  const [rangeMins, setRangeMins] = useState("30");
  const [result, setResult] = useState<ObsQueryResult | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState("");

  const active = conns.find((c) => c.id === activeId) ?? null;

  const loadConns = useCallback(async () => {
    try {
      const list = await devOpsIpc.infraConnectionList("observability");
      setConns(list);
      if (!activeId && list.length > 0) setActiveId(list[0].id);
    } catch {
      setConns([]);
    }
  }, [activeId]);

  useEffect(() => {
    void loadConns();
  }, [loadConns]);

  const reqSeqRef = useRef(0);
  const querySeqRef = useRef(0);
  const pushToast = useToastStore((s) => s.push);
  const [deleteTarget, setDeleteTarget] = useState<InfraConnection | null>(null);

  const refreshActive = useCallback(async (cid: string, kind: string) => {
    const seq = ++reqSeqRef.current;
    setLoading(true);
    setError("");
    try {
      const [h, idx, al] = await Promise.all([
        devOpsIpc.obsHealth(cid),
        devOpsIpc.obsListIndices(cid).catch(() => [] as ObsIndexInfo[]),
        devOpsIpc.obsListAlerts(cid).catch(() => [] as ObsAlertItem[]),
      ]);
      if (reqSeqRef.current !== seq) return;
      setHealth(h);
      setIndices(idx);
      setAlerts(al);
      setQuery((prev) => {
        if (prev.trim()) return prev;
        if (kind === "prometheus") return "up";
        if (kind === "loki") return '{job=~".+"}';
        return "*";
      });
    } catch (e) {
      if (reqSeqRef.current !== seq) return;
      setHealth(null);
      setIndices([]);
      setAlerts([]);
      setError(String(e));
    } finally {
      if (reqSeqRef.current === seq) setLoading(false);
    }
  }, []);

  useEffect(() => {
    // Switching observability connections immediately clears previous source data & invalidates in-flight queries.
    reqSeqRef.current += 1;
    querySeqRef.current += 1;
    setHealth(null);
    setIndices([]);
    setAlerts([]);
    setResult(null);
    setError("");
    setLoading(false);
    if (active) void refreshActive(active.id, active.kind);
  }, [active?.id]);

  async function runQuery() {
    if (!active) return;
    const seq = ++querySeqRef.current;
    setLoading(true);
    setError("");
    setResult(null);
    try {
      const mins = Number(rangeMins);
      const res = await devOpsIpc.obsQuery(
        active.id,
        active.kind === "elasticsearch" || active.kind === "opensearch" ? target.trim() || "_all" : null,
        query,
        Number.isFinite(mins) && mins > 0 ? mins : null,
        50,
      );
      if (querySeqRef.current !== seq) return;
      setResult(res);
    } catch (e) {
      if (querySeqRef.current !== seq) return;
      setResult(null);
      setError(String(e));
    } finally {
      if (querySeqRef.current === seq) setLoading(false);
    }
  }

  function handleAskAi() {
    if (!active) return;
    const summary = JSON.stringify(
      {
        source: active.name,
        kind: active.kind,
        health,
        alerts: alerts.slice(0, 15),
        query,
        items: result?.items.slice(0, 15) ?? [],
      },
      null,
      2,
    );
    askAi({
      prompt: `请分析可观测数据源「${active.name} (${active.kind})」的当前健康状态、活跃告警与查询结果，归纳可能根因与排查建议：`,
      selection: summary.slice(0, 5000),
    });
  }

  return (
    <div className="flex min-h-0 flex-1 overflow-hidden">
      <aside className="flex w-60 shrink-0 flex-col border-r border-edge bg-sidebar">
        <div className="flex h-10 shrink-0 items-center justify-between border-b border-edge px-3">
          <span className="text-xs font-medium text-neutral-100">{t("infra.tabObs")}</span>
          {conns.length > 0 && (
            <button
              type="button"
              title={t("obs.newConn")}
              onClick={() => {
                setEditing(null);
                setModalOpen(true);
              }}
              className="ui-icon-btn ui-icon-btn-sm"
            >
              <Plus size={13} aria-hidden="true" />
            </button>
          )}
        </div>
        <div className="min-h-0 flex-1 space-y-1 overflow-y-auto p-2">
          {conns.map((c) => (
            <div key={c.id} data-active={activeId === c.id} className="ui-sidebar-item group">
              <button
                type="button"
                onClick={() => {
                  if (c.id === activeId) return;
                  setActiveId(c.id);
                  setQuery("");
                }}
                className="flex min-w-0 flex-1 items-center gap-1.5 text-left"
              >
                <span className="shrink-0 rounded border border-edge bg-panel px-1 py-0.5 font-mono text-[9px] uppercase text-weak">
                  {c.kind === "elasticsearch" ? "ES" : c.kind === "prometheus" ? "PROM" : c.kind}
                </span>
                <span className="truncate">{c.name}</span>
                {c.envTag.toLowerCase() === "prod" && (
                  <span className="rounded border border-danger/40 bg-danger/10 px-1 text-[9px] font-medium text-danger">
                    PROD
                  </span>
                )}
              </button>
              <button
                type="button"
                onClick={() => {
                  setEditing(c);
                  setModalOpen(true);
                }}
                className="opacity-0 text-weak transition-opacity hover:text-neutral-100 group-hover:opacity-100"
              >
                <Pencil size={11} aria-hidden="true" />
              </button>
              <button
                type="button"
                aria-label={t("common.delete")}
                onClick={() => setDeleteTarget(c)}
                className="opacity-0 text-weak transition-opacity hover:text-danger group-hover:opacity-100"
              >
                <Trash2 size={11} aria-hidden="true" />
              </button>
            </div>
          ))}
          {conns.length === 0 && <div className="px-2 py-6 text-center text-[11px] text-weak">—</div>}
        </div>
      </aside>

      <div className="flex min-h-0 min-w-0 flex-1 flex-col">
        {!active ? (
          <div className="ui-empty-state">
            <div className="ui-empty-icon">
              <Activity size={20} aria-hidden="true" />
            </div>
            <div className="text-sm font-medium text-neutral-100">{t("infra.tabObs")}</div>
            <button
              type="button"
              onClick={() => {
                setEditing(null);
                setModalOpen(true);
              }}
              className="ui-btn ui-btn-primary mt-1"
            >
              <Plus size={13} aria-hidden="true" />
              {t("obs.newConn")}
            </button>
          </div>
        ) : (
          <>
            {/* Top health & tabs bar */}
            <div className="flex flex-wrap items-center gap-2 border-b border-edge bg-panel px-3.5 py-2 text-xs">
              <div className="ui-segmented">
                {(["query", "indices", "alerts"] as const).map((k) => (
                  <button
                    key={k}
                    type="button"
                    aria-pressed={subTab === k}
                    onClick={() => setSubTab(k)}
                    className="ui-segmented-item"
                  >
                    {k === "query"
                      ? t("obs.query")
                      : k === "indices"
                        ? t("obs.indices")
                        : `${t("obs.alerts")} (${alerts.length})`}
                  </button>
                ))}
              </div>

              {health && (
                <div className="flex items-center gap-2 font-mono text-[11px] tabular-nums">
                  <span
                    className={`rounded border px-1.5 py-0.5 text-[10px] font-medium uppercase ${
                      health.status === "green"
                        ? "border-ok/30 bg-ok/10 text-ok"
                        : health.status === "yellow"
                          ? "border-warn/30 bg-warn/10 text-warn"
                          : "border-danger/30 bg-danger/10 text-danger"
                    }`}
                  >
                    {health.status}
                  </span>
                  {health.stats.map(([k, v]) => (
                    <span key={k} className="text-weak">
                      {k}: <span className="text-neutral-200">{v}</span>
                    </span>
                  ))}
                </div>
              )}

              <div className="ml-auto flex items-center gap-1.5">
                <button type="button" onClick={handleAskAi} className="ui-btn ui-btn-ghost ui-btn-sm">
                  <Bot size={12} aria-hidden="true" />
                  {t("obs.askAi")}
                </button>
                <button
                  type="button"
                  disabled={loading}
                  onClick={() => void refreshActive(active.id, active.kind)}
                  className="ui-btn ui-btn-ghost ui-btn-sm"
                >
                  <RefreshCw size={11} className={loading ? "animate-spin" : ""} aria-hidden="true" />
                  {t("hostOps.refresh")}
                </button>
              </div>
            </div>

            {error && (
              <div className="border-b border-danger/30 bg-danger/10 px-3 py-2 text-xs text-danger">
                {error}
              </div>
            )}

            <div className="flex min-h-0 flex-1 flex-col overflow-auto p-3">
              {subTab === "query" && (
                <div className="flex min-h-0 flex-1 flex-col gap-3">
                  <div className="flex flex-wrap items-center gap-2">
                    {(active.kind === "elasticsearch" || active.kind === "opensearch") && (
                      <input
                        value={target}
                        onChange={(e) => setTarget(e.target.value)}
                        placeholder="_all or index-*"
                        className="w-40 rounded-md border border-edge bg-panel px-2.5 py-1.5 font-mono text-xs text-neutral-100"
                      />
                    )}
                    <input
                      value={query}
                      onChange={(e) => setQuery(e.target.value)}
                      onKeyDown={(e) => {
                        if (e.key === "Enter") void runQuery();
                      }}
                      placeholder={
                        active.kind === "prometheus"
                          ? "rate(http_requests_total[5m])"
                          : active.kind === "loki"
                            ? '{app="api"} |= "error"'
                            : 'level:ERROR or {"query":{"match_all":{}}}'
                      }
                      className="min-w-[240px] flex-1 rounded-md border border-edge bg-panel px-2.5 py-1.5 font-mono text-xs text-neutral-100"
                    />
                    {(active.kind === "prometheus" || active.kind === "loki") && (
                      <Select
                        aria-label="Time range"
                        value={rangeMins}
                        className="w-28"
                        options={[
                          { value: "0", label: "Instant" },
                          { value: "15", label: "15m" },
                          { value: "30", label: "30m" },
                          { value: "60", label: "1h" },
                          { value: "360", label: "6h" },
                        ]}
                        onValueChange={setRangeMins}
                      />
                    )}
                    <button
                      type="button"
                      disabled={loading}
                      onClick={() => void runQuery()}
                      className="ui-btn ui-btn-primary"
                    >
                      <Play size={12} aria-hidden="true" />
                      {t("obs.runQuery")}
                    </button>
                  </div>

                  {result && (
                    <div className="space-y-2">
                      <div className="font-mono text-[11px] text-weak">
                        {result.rawSummary} · {result.elapsedMs}ms
                      </div>
                      {result.items.map((item) => (
                        <div
                          key={item.id}
                          className="rounded-lg border border-edge bg-panel p-2.5 font-mono text-[11px]"
                        >
                          <div className="mb-1 flex items-center justify-between gap-2 text-[10px] text-weak">
                            <span className="truncate text-neutral-300">{item.labels}</span>
                            <div className="flex items-center gap-2">
                              {item.numericValues.length > 1 && <Sparkline values={item.numericValues} />}
                              {item.timestamp && <span>{item.timestamp}</span>}
                            </div>
                          </div>
                          <pre className="whitespace-pre-wrap break-all text-neutral-100">{item.body}</pre>
                        </div>
                      ))}
                    </div>
                  )}
                </div>
              )}

              {subTab === "indices" && (
                <table className="w-full border-collapse text-left text-xs">
                  <thead>
                    <tr className="border-b border-edge text-[11px] text-weak">
                      <th className="py-1.5 pr-3">Name</th>
                      <th className="py-1.5 pr-3">Health</th>
                      <th className="py-1.5 pr-3">Status</th>
                      <th className="py-1.5 pr-3">Docs</th>
                      <th className="py-1.5 pr-3">Size</th>
                      <th className="py-1.5">Shards</th>
                    </tr>
                  </thead>
                  <tbody className="divide-y divide-edge/50 font-mono text-[11px]">
                    {indices.map((idx) => (
                      <tr
                        key={idx.name}
                        onClick={() => {
                          if (active.kind === "elasticsearch" || active.kind === "opensearch") {
                            setTarget(idx.name);
                          } else if (active.kind === "prometheus") {
                            setQuery(idx.name);
                          } else {
                            setQuery(`{${idx.name}=~".+"}`);
                          }
                          setSubTab("query");
                        }}
                        className="cursor-pointer hover:bg-panel/70"
                      >
                        <td className="py-1.5 pr-3 text-neutral-100">{idx.name}</td>
                        <td
                          className={`py-1.5 pr-3 ${
                            idx.health === "green"
                              ? "text-ok"
                              : idx.health === "yellow"
                                ? "text-warn"
                                : "text-danger"
                          }`}
                        >
                          {idx.health}
                        </td>
                        <td className="py-1.5 pr-3 text-weak">{idx.status}</td>
                        <td className="py-1.5 pr-3 text-neutral-300">{idx.docsOrCount}</td>
                        <td className="py-1.5 pr-3 text-neutral-300">{idx.size}</td>
                        <td className="py-1.5 text-weak">{idx.shards}</td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              )}

              {subTab === "alerts" && (
                <div className="space-y-2">
                  {alerts.length === 0 ? (
                    <div className="py-10 text-center text-xs text-weak">0 active alerts</div>
                  ) : (
                    alerts.map((al, i) => (
                      <div
                        key={`${al.name}-${i}`}
                        className="ui-card border-l-2 border-l-danger/70 p-3 text-xs"
                      >
                        <div className="flex flex-wrap items-center gap-2">
                          <span className="rounded border border-danger/40 bg-danger/10 px-1.5 py-0.5 font-mono text-[10px] uppercase text-danger">
                            {al.state}
                          </span>
                          <span className="font-medium text-neutral-100">{al.name}</span>
                          <span className="ml-auto font-mono text-[10px] text-weak">{al.activeAt}</span>
                          {active && (
                            <button
                              type="button"
                              onClick={() =>
                                openAiOpsWorkbench({
                                  tab: "triage",
                                  obsIds: [active.id],
                                  env: active.envTag || undefined,
                                  symptom: `${al.name}${al.summary ? `: ${al.summary}` : ""}`,
                                  autoRun: true,
                                })
                              }
                              className="inline-flex items-center gap-1 rounded border border-edge bg-panel px-2 py-0.5 text-[10.5px] text-neutral-200 hover:border-white/20 hover:text-white"
                            >
                              <Sparkles size={10} />
                              <span>{t("aiops.diagnoseAlert")}</span>
                            </button>
                          )}
                        </div>
                        {al.summary && <p className="mt-1 text-neutral-300">{al.summary}</p>}
                        <div className="mt-1 font-mono text-[10px] text-weak">{al.labels}</div>
                      </div>
                    ))
                  )}
                </div>
              )}
            </div>
          </>
        )}
      </div>

      {modalOpen && (
        <InfraConnectionModal
          category="observability"
          title={t("obs.newConn")}
          kindLabel={t("obs.kind")}
          kinds={OBS_KINDS}
          sshHosts={sshHosts}
          initial={editing}
          onClose={() => setModalOpen(false)}
          onSaved={(saved) => {
            setModalOpen(false);
            setActiveId(saved.id);
            void loadConns();
          }}
        />
      )}

      {deleteTarget && (
        <ConfirmDialog
          title={t("common.delete")}
          message={`${deleteTarget.envTag.toLowerCase() === "prod" ? "[PROD] " : ""}${deleteTarget.name} (${deleteTarget.kind})`}
          confirmLabel={t("common.delete")}
          danger
          onConfirm={() => {
            const target = deleteTarget;
            setDeleteTarget(null);
            void devOpsIpc
              .infraConnectionDelete(target.id)
              .then(() => {
                if (activeId === target.id) setActiveId(null);
                void loadConns();
              })
              .catch((e) => pushToast("error", String(e)));
          }}
          onCancel={() => setDeleteTarget(null)}
        />
      )}
    </div>
  );
}
