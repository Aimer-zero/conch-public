import { Activity, Bot, Loader2, Network, Play, RefreshCw, Terminal } from "lucide-react";
import { useState } from "react";
import { errMsg } from "../../../lib/error";
import { useI18n } from "../../../lib/i18n";
import type { ipc } from "../../../lib/ipc";
import type { RemoteAssistNodeInfo } from "../../../lib/types";
import {
  formatUptimeShort,
  parseClusterSshResult,
  parseNetCheckResult,
  parseNetCheckTargets,
  type ParsedHostMetricRow,
  type ParsedNetCheckResult,
  type ParsedSshTargetResult,
} from "../remoteAssistParsers";

const SSH_PRESETS = ["metrics", "top_procs", "docker_ps", "disk", "ports"] as const;

export function AssistClusterPanel({
  active,
  nodes,
  selectedNode,
  sshNode,
  metricsRows,
  metricsLoading,
  metricsError,
  loadClusterMetrics,
  buildClusterAiPrompt,
  callNode,
  userApproved,
  onAskAi,
  onSelectHost,
}: {
  active: boolean;
  nodes: RemoteAssistNodeInfo[];
  selectedNode: RemoteAssistNodeInfo | null;
  sshNode: RemoteAssistNodeInfo | null;
  metricsRows: ParsedHostMetricRow[];
  metricsLoading: boolean;
  metricsError: string | null;
  loadClusterMetrics: (approved: boolean) => Promise<void>;
  buildClusterAiPrompt: () => string;
  callNode: typeof ipc.remoteAssistCallNode;
  userApproved: boolean;
  onAskAi: (prompt: string) => void;
  onSelectHost: (peerId: number) => void;
}) {
  const { t } = useI18n();
  const [netTargetsInput, setNetTargetsInput] = useState("");
  const [netLoading, setNetLoading] = useState(false);
  const [netError, setNetError] = useState<string | null>(null);
  const [netResult, setNetResult] = useState<ParsedNetCheckResult | null>(null);
  const [sshLoading, setSshLoading] = useState(false);
  const [sshPreset, setSshPreset] = useState<string | null>(null);
  const [sshResults, setSshResults] = useState<ParsedSshTargetResult[]>([]);
  const [sshRawFallback, setSshRawFallback] = useState<string | null>(null);
  const [sshError, setSshError] = useState<string | null>(null);

  // Net check runner
  const handleRunNetCheck = async (event: React.FormEvent) => {
    event.preventDefault();
    const targets = parseNetCheckTargets(netTargetsInput);
    if (targets.length === 0) {
      setNetError(t("assistWb.net.invalidTargets"));
      return;
    }
    const targetPeer = selectedNode?.peerId ?? nodes[0]?.peerId ?? null;
    setNetLoading(true);
    setNetError(null);
    try {
      const res = await callNode(targetPeer, "probe_net_check", { targets }, userApproved);
      if (!res.ok || res.isError) {
        setNetError(res.content || "probe_net_check failed");
      } else {
        setNetResult(parseNetCheckResult(res.content));
      }
    } catch (error) {
      setNetError(errMsg(error));
    } finally {
      setNetLoading(false);
    }
  };

  // SSH fleet preset runner
  const handleRunSshPreset = async (preset: string) => {
    if (!sshNode) return;
    setSshLoading(true);
    setSshPreset(preset);
    setSshError(null);
    try {
      const res = await callNode(sshNode.peerId, "probe_cluster_ssh_ro", { preset }, userApproved);
      if (!res.ok || res.isError) {
        setSshError(res.content || "probe_cluster_ssh_ro failed");
      } else {
        const parsed = parseClusterSshResult(res.content);
        setSshResults(parsed.items);
        setSshRawFallback(parsed.rawFallback);
      }
    } catch (error) {
      setSshError(errMsg(error));
    } finally {
      setSshLoading(false);
    }
  };

  const healthyCount = metricsRows.filter((r) => r.severity === "ok").length;
  const anomalyCount = metricsRows.length - healthyCount;

  if (!active) return null;
  return (
    <div className="min-h-0 flex-1 space-y-4 overflow-y-auto p-4">
      {/* Parallel Cluster Health Matrix */}
      <section className="space-y-2.5 rounded-lg border border-edge bg-panel p-3.5">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div className="flex items-center gap-2">
            <Activity size={14} className="text-neutral-300" aria-hidden="true" />
            <h2 className="text-xs font-medium text-neutral-100">{t("assistWb.cluster.matrixTitle")}</h2>
            {metricsRows.length > 0 && (
              <span className="rounded border border-edge bg-bg px-2 py-0.5 text-[10px] text-weak">
                {t("assistWb.cluster.summary", { ok: healthyCount, anomaly: anomalyCount })}
              </span>
            )}
          </div>
          <div className="flex items-center gap-2">
            <button
              type="button"
              disabled={metricsLoading}
              onClick={() => void loadClusterMetrics(userApproved)}
              className="inline-flex items-center gap-1.5 rounded-md border border-edge bg-bg px-2.5 py-1 text-[11px] text-neutral-200 transition-colors hover:bg-raised disabled:opacity-40"
            >
              <RefreshCw size={12} className={metricsLoading ? "animate-spin" : ""} aria-hidden="true" />
              <span>{t("assistWb.refresh")}</span>
            </button>
            <button
              type="button"
              onClick={() => onAskAi(buildClusterAiPrompt())}
              className="inline-flex items-center gap-1.5 rounded-md bg-neutral-100 px-2.5 py-1 text-[11px] font-medium text-bg transition-colors hover:bg-white"
            >
              <Bot size={12} aria-hidden="true" />
              <span>{t("assistWb.cluster.askAi")}</span>
            </button>
          </div>
        </div>

        {metricsError && (
          <p
            role="alert"
            className="rounded-md border border-danger/35 bg-danger/10 px-3 py-2 text-xs text-danger"
          >
            {metricsError}
          </p>
        )}

        {metricsRows.length === 0 && !metricsLoading ? (
          <p className="rounded-md border border-edge bg-bg px-3 py-6 text-center text-xs text-weak">
            {t("assistWb.cluster.empty")}
          </p>
        ) : (
          <div className="overflow-x-auto rounded-md border border-edge bg-bg">
            <table className="w-full border-collapse text-left text-xs">
              <thead className="border-b border-edge bg-sidebar text-[11px] text-weak">
                <tr>
                  <th className="px-3 py-2 font-medium">{t("assistWb.cluster.colNode")}</th>
                  <th className="px-3 py-2 font-medium">{t("assistWb.cluster.colStatus")}</th>
                  <th className="px-3 py-2 font-medium">{t("assistWb.cluster.colCpu")}</th>
                  <th className="px-3 py-2 font-medium">{t("assistWb.cluster.colMem")}</th>
                  <th className="px-3 py-2 font-medium">{t("assistWb.cluster.colLoad")}</th>
                  <th className="px-3 py-2 font-medium">{t("assistWb.cluster.colDisk")}</th>
                  <th className="px-3 py-2 font-medium">{t("assistWb.cluster.colUptimeRtt")}</th>
                  <th className="px-3 py-2 text-right font-medium">{t("assistWb.cluster.colAction")}</th>
                </tr>
              </thead>
              <tbody className="divide-y divide-edge">
                {metricsRows.map((row) => {
                  const cpuHigh = row.cpuPct != null && row.cpuPct >= 85;
                  const cpuWarn = !cpuHigh && row.cpuPct != null && row.cpuPct >= 70;
                  const memHigh = row.memPct != null && row.memPct >= 85;
                  const memWarn = !memHigh && row.memPct != null && row.memPct >= 70;
                  const diskHigh = row.topDisk != null && row.topDisk.pct >= 85;
                  const statusMeta =
                    row.severity === "error"
                      ? {
                          cls: "border-danger/40 bg-danger/10 text-danger",
                          text: t("assistWb.cluster.statusError"),
                        }
                      : row.severity === "anomaly"
                        ? {
                            cls: "border-danger/40 bg-danger/10 text-danger",
                            text: t("assistWb.cluster.statusAnomaly"),
                          }
                        : row.severity === "warn"
                          ? {
                              cls: "border-warn/40 bg-warn/10 text-warn",
                              text: t("assistWb.cluster.statusWarn"),
                            }
                          : {
                              cls: "border-ok/30 bg-ok/10 text-ok",
                              text: t("assistWb.cluster.statusOk"),
                            };

                  return (
                    <tr
                      key={row.peerId}
                      data-testid={`cluster-metric-row-${row.peerId}`}
                      data-severity={row.severity}
                      className="hover:bg-raised/40"
                    >
                      <td className="px-3 py-2">
                        <div className="flex items-center gap-1.5">
                          <span className="font-mono font-medium text-neutral-100">{row.label}</span>
                          <span className="rounded border border-edge bg-panel px-1 py-0 font-mono text-[10px] text-weak">
                            {row.role}
                          </span>
                        </div>
                        {row.hostname !== row.label && (
                          <span className="font-mono text-[10px] text-weak">{row.hostname}</span>
                        )}
                      </td>
                      <td className="px-3 py-2">
                        <span
                          className={`inline-block rounded border px-1.5 py-0.5 text-[10px] font-medium ${statusMeta.cls}`}
                        >
                          {statusMeta.text}
                        </span>
                      </td>
                      <td className="px-3 py-2 font-mono">
                        {row.cpuPct != null ? (
                          <div className="space-y-1">
                            <span
                              className={
                                cpuHigh
                                  ? "font-semibold text-danger"
                                  : cpuWarn
                                    ? "text-warn"
                                    : "text-neutral-200"
                              }
                            >
                              {row.cpuPct.toFixed(1)}%
                            </span>
                            <div className="h-1 w-20 overflow-hidden rounded bg-raised">
                              <div
                                className={`h-full ${cpuHigh ? "bg-danger" : cpuWarn ? "bg-warn" : "bg-neutral-400"}`}
                                style={{ width: `${Math.min(100, Math.max(0, row.cpuPct))}%` }}
                              />
                            </div>
                          </div>
                        ) : (
                          <span className="text-danger">
                            {row.metricsUnavailable ? t("assistWb.metricsUnavailable") : (row.error ?? "-")}
                          </span>
                        )}
                      </td>
                      <td className="px-3 py-2 font-mono">
                        {row.memPct != null ? (
                          <div>
                            <span
                              className={
                                memHigh
                                  ? "font-semibold text-danger"
                                  : memWarn
                                    ? "text-warn"
                                    : "text-neutral-200"
                              }
                            >
                              {row.memPct.toFixed(1)}%
                            </span>
                            {row.memUsedMb != null && row.memTotalMb != null && (
                              <span className="block text-[10px] text-weak">
                                {row.memUsedMb}/{row.memTotalMb} MB
                              </span>
                            )}
                          </div>
                        ) : (
                          "-"
                        )}
                      </td>
                      <td className="px-3 py-2 font-mono text-[11px] text-neutral-300">
                        {row.load1m != null
                          ? `${row.load1m.toFixed(2)} / ${(row.load5m ?? 0).toFixed(2)} / ${(row.load15m ?? 0).toFixed(2)}`
                          : "-"}
                      </td>
                      <td className="px-3 py-2 font-mono text-[11px]">
                        {row.topDisk ? (
                          <span className={diskHigh ? "font-semibold text-danger" : "text-neutral-300"}>
                            {row.topDisk.mount} ({row.topDisk.pct.toFixed(0)}%)
                          </span>
                        ) : (
                          "-"
                        )}
                      </td>
                      <td className="px-3 py-2 font-mono text-[11px] text-weak">
                        <div>{formatUptimeShort(row.uptimeSecs)}</div>
                        <div>{row.durationMs}ms</div>
                      </td>
                      <td className="px-3 py-2 text-right">
                        <button
                          type="button"
                          onClick={() => {
                            onSelectHost(row.peerId);
                          }}
                          className="rounded-md border border-edge bg-panel px-2 py-1 text-[11px] text-neutral-200 transition-colors hover:bg-raised"
                        >
                          {t("assistWb.cluster.focusNode")}
                        </button>
                      </td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          </div>
        )}
      </section>

      {/* Internal Network & Service Reachability */}
      <section className="space-y-2.5 rounded-lg border border-edge bg-panel p-3.5">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div className="flex items-center gap-2">
            <Network size={14} className="text-neutral-300" aria-hidden="true" />
            <h2 className="text-xs font-medium text-neutral-100">{t("assistWb.net.title")}</h2>
            {netResult && (
              <span className="rounded border border-edge bg-bg px-2 py-0.5 text-[10px] text-weak">
                {t("assistWb.net.summary", {
                  healthy: netResult.healthy,
                  checked: netResult.checked,
                })}
              </span>
            )}
          </div>
        </div>

        <form onSubmit={(e) => void handleRunNetCheck(e)} className="flex flex-wrap items-center gap-2">
          <input
            type="text"
            value={netTargetsInput}
            onChange={(e) => {
              setNetTargetsInput(e.target.value);
              setNetError(null);
            }}
            placeholder={t("assistWb.net.placeholder")}
            className="min-w-[260px] flex-1 rounded-md border border-edge bg-bg px-2.5 py-1.5 font-mono text-xs text-neutral-100 placeholder:text-neutral-600 focus:border-neutral-400 focus:outline-none"
          />
          <button
            type="submit"
            disabled={netLoading}
            className="inline-flex items-center gap-1.5 rounded-md bg-neutral-100 px-3 py-1.5 text-xs font-medium text-bg transition-colors hover:bg-white disabled:opacity-50"
          >
            {netLoading ? (
              <Loader2 size={13} className="animate-spin" aria-hidden="true" />
            ) : (
              <Play size={12} aria-hidden="true" />
            )}
            <span>{t("assistWb.net.run")}</span>
          </button>
        </form>

        {netError && (
          <p
            role="alert"
            className="rounded-md border border-danger/35 bg-danger/10 px-3 py-2 text-xs text-danger"
          >
            {netError}
          </p>
        )}

        {netResult && (
          <div className="overflow-x-auto rounded-md border border-edge bg-bg">
            {netResult.rawFallback ? (
              <pre className="p-3 font-mono text-[11px] text-neutral-200">{netResult.rawFallback}</pre>
            ) : (
              <table className="w-full border-collapse text-left font-mono text-[11px]">
                <thead className="border-b border-edge bg-sidebar text-weak">
                  <tr>
                    <th className="px-3 py-1.5 font-medium">{t("assistWb.net.colTarget")}</th>
                    <th className="px-3 py-1.5 font-medium">{t("assistWb.net.colScheme")}</th>
                    <th className="px-3 py-1.5 font-medium">{t("assistWb.net.colStatus")}</th>
                    <th className="px-3 py-1.5 font-medium">{t("assistWb.net.colRtt")}</th>
                    <th className="px-3 py-1.5 font-medium">{t("assistWb.net.colDetail")}</th>
                  </tr>
                </thead>
                <tbody className="divide-y divide-edge">
                  {netResult.results.map((item, idx) => (
                    <tr key={`${item.host}:${item.port}-${idx}`} className="hover:bg-raised/40">
                      <td className="px-3 py-1.5 text-neutral-100">
                        {item.host}:{item.port}
                      </td>
                      <td className="px-3 py-1.5 uppercase text-weak">{item.scheme}</td>
                      <td className="px-3 py-1.5">
                        <span
                          className={`inline-block rounded border px-1.5 py-0.5 text-[10px] font-medium ${
                            item.ok
                              ? "border-ok/30 bg-ok/10 text-ok"
                              : "border-danger/40 bg-danger/10 text-danger"
                          }`}
                        >
                          {item.ok ? t("assistWb.net.ok") : t("assistWb.net.fail")}
                        </span>
                      </td>
                      <td className="px-3 py-1.5 text-neutral-300">{item.rttMs}ms</td>
                      <td className="max-w-[360px] truncate px-3 py-1.5 text-weak">
                        {item.statusCode ? `HTTP ${item.statusCode} ` : ""}
                        {item.error || item.preview || "-"}
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            )}
          </div>
        )}
      </section>

      {/* SSH Fleet Preset Bar (shown if any/selected node has --ssh-targets) */}
      {sshNode && (
        <section className="space-y-2.5 rounded-lg border border-edge bg-panel p-3.5">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div className="flex items-center gap-2">
              <Terminal size={14} className="text-neutral-300" aria-hidden="true" />
              <h2 className="text-xs font-medium text-neutral-100">{t("assistWb.ssh.title")}</h2>
              <span className="rounded border border-edge bg-bg px-1.5 py-0.5 font-mono text-[10px] text-weak">
                {sshNode.label}
              </span>
            </div>
            <div className="flex flex-wrap items-center gap-1.5">
              {SSH_PRESETS.map((preset) => (
                <button
                  key={preset}
                  type="button"
                  disabled={sshLoading}
                  onClick={() => void handleRunSshPreset(preset)}
                  className={`rounded-md border px-2.5 py-1 text-[11px] transition-colors ${
                    sshPreset === preset
                      ? "border-neutral-400 bg-raised text-neutral-100"
                      : "border-edge bg-bg text-neutral-300 hover:bg-raised"
                  }`}
                >
                  {t(`assistWb.ssh.preset.${preset}`)}
                </button>
              ))}
            </div>
          </div>
          {sshError && (
            <p role="alert" className="rounded-md border border-danger/35 bg-danger/10 px-3 py-2 text-danger">
              {sshError}
            </p>
          )}
          {sshRawFallback && (
            <pre className="max-h-56 overflow-auto rounded-md border border-edge bg-bg p-3 font-mono text-[11px] text-neutral-200">
              {sshRawFallback}
            </pre>
          )}
          {sshResults.length > 0 && (
            <div className="grid grid-cols-1 gap-2 md:grid-cols-2">
              {sshResults.map((item) => (
                <div key={item.target} className="rounded-md border border-edge bg-bg p-2.5">
                  <div className="mb-1.5 flex items-center justify-between gap-2 font-mono text-[11px]">
                    <span className="flex items-center gap-1.5 text-neutral-100">
                      <span
                        className={`h-1.5 w-1.5 rounded-full ${item.ok ? "bg-ok" : "bg-danger"}`}
                        aria-hidden="true"
                      />
                      {item.target}
                    </span>
                    <span className="text-[10px] text-weak">{item.durationMs}ms</span>
                  </div>
                  <pre className="max-h-40 overflow-auto whitespace-pre-wrap break-words font-mono text-[10px] text-neutral-300">
                    {item.ok ? item.output : item.error}
                  </pre>
                </div>
              ))}
            </div>
          )}
        </section>
      )}
    </div>
  );
}
