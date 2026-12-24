import { useEffect, useState } from "react";
import { Activity, Copy, Download, RefreshCw, X } from "lucide-react";
import { useI18n } from "../../lib/i18n";
import { ipc } from "../../lib/ipc";
import { useDialog } from "../../lib/useDialog";
import { shellParityIpc, type ConnectionDiagnosticReport } from "../../lib/shellParityIpc";
import { useToastStore } from "../../stores/toast";

function reportToMarkdown(report: ConnectionDiagnosticReport, title?: string): string {
  const lines = [
    `# Connection Diagnostics${title ? ` · ${title}` : ""}`,
    "",
    `- **Session ID**: \`${report.id}\``,
    `- **Target**: \`${report.target}\``,
    `- **Outcome**: \`${report.outcome}\``,
    `- **Started**: ${new Date(report.startedAt).toISOString()}`,
    report.endedAt ? `- **Finished**: ${new Date(report.endedAt).toISOString()}` : "",
    report.lastError ? `- **Last Error**: ${report.lastError}` : "",
    "",
    "## Timeline",
    "",
    "| Time | Level | Phase | Message |",
    "| :--- | :--- | :--- | :--- |",
    ...report.events.map(
      (ev) =>
        `| ${new Date(ev.ts).toISOString()} (+${ev.elapsedMs}ms) | ${ev.level} | ${ev.phase} | ${ev.message.replace(/\|/g, "\\|")}${ev.details ? ` (${ev.details.replace(/\n/g, " ")})` : ""} |`,
    ),
  ];
  return lines.filter(Boolean).join("\n");
}

export function SessionDiagnosticsDialog({
  sessionId,
  title,
  onClose,
}: {
  sessionId: string;
  hostId?: number;
  title?: string;
  onClose: () => void;
}) {
  const { t } = useI18n();
  const dialogRef = useDialog(onClose);
  const [report, setReport] = useState<ConnectionDiagnosticReport | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState("");

  const load = async () => {
    setLoading(true);
    setError("");
    try {
      const data = await shellParityIpc.sshDiagnosticReport(sessionId);
      setReport(data);
    } catch (e) {
      setError(String(e));
    } finally {
      setLoading(false);
    }
  };

  useEffect(() => {
    void load();
  }, [sessionId]);

  const handleCopy = async () => {
    if (!report) return;
    try {
      await navigator.clipboard.writeText(JSON.stringify(report, null, 2));
      useToastStore.getState().push("success", t("shellParity.diagnosticsExportJson"));
    } catch (e) {
      useToastStore.getState().push("error", String(e));
    }
  };

  const handleExport = async (fmt: "json" | "md") => {
    if (!report) return;
    const filename = `conch-diag-${report.id}.${fmt}`;
    const content = fmt === "json" ? JSON.stringify(report, null, 2) : reportToMarkdown(report, title);
    try {
      const saved = await ipc.exportTextFile(filename, content);
      if (saved) useToastStore.getState().push("success", filename);
    } catch (e) {
      useToastStore.getState().push("error", String(e));
    }
  };

  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/75 p-4 backdrop-blur-sm">
      <div
        ref={dialogRef}
        role="dialog"
        aria-modal="true"
        aria-label={t("shellParity.diagnosticsTitle")}
        tabIndex={-1}
        className="flex max-h-[82vh] w-[760px] max-w-full flex-col overflow-hidden rounded-xl border border-edge bg-panel text-xs shadow-2xl"
      >
        <div className="flex items-center justify-between border-b border-edge bg-sidebar px-4 py-3">
          <div className="flex items-center gap-2">
            <Activity size={14} className="text-neutral-300" aria-hidden="true" />
            <h2 className="text-sm font-semibold text-neutral-100">
              {t("shellParity.diagnosticsTitle")}
              {title ? ` · ${title}` : ""}
            </h2>
          </div>
          <div className="flex items-center gap-1.5">
            <button
              type="button"
              onClick={() => void load()}
              className="inline-flex items-center gap-1 rounded-md border border-edge bg-bg px-2.5 py-1 text-xs text-neutral-300 hover:bg-raised hover:text-neutral-100"
            >
              <RefreshCw size={12} aria-hidden="true" />
              {t("hosts.refresh")}
            </button>
            <button
              type="button"
              disabled={!report}
              onClick={() => void handleCopy()}
              className="inline-flex items-center gap-1 rounded-md border border-edge bg-bg px-2.5 py-1 text-xs text-neutral-200 hover:bg-raised disabled:opacity-40"
            >
              <Copy size={12} aria-hidden="true" />
              {t("common.copy")}
            </button>
            <button
              type="button"
              disabled={!report}
              onClick={() => void handleExport("json")}
              className="inline-flex items-center gap-1 rounded-md border border-edge bg-bg px-2.5 py-1 text-xs text-neutral-200 hover:bg-raised disabled:opacity-40"
            >
              <Download size={12} aria-hidden="true" />
              {t("diag.exportJson")}
            </button>
            <button
              type="button"
              disabled={!report}
              onClick={() => void handleExport("md")}
              className="inline-flex items-center gap-1 rounded-md border border-edge bg-bg px-2.5 py-1 text-xs text-neutral-200 hover:bg-raised disabled:opacity-40"
            >
              <Download size={12} aria-hidden="true" />
              {t("diag.exportMd")}
            </button>
            <button
              type="button"
              onClick={onClose}
              aria-label={t("common.close")}
              className="rounded-md p-1.5 text-weak hover:bg-raised hover:text-neutral-100"
            >
              <X size={14} />
            </button>
          </div>
        </div>

        <div className="min-h-0 flex-1 overflow-y-auto p-4 space-y-3">
          {loading ? (
            <p className="text-weak">{t("common.loading")}</p>
          ) : error ? (
            <p role="alert" className="rounded-md border border-danger/30 bg-danger/10 p-3 text-danger">
              {error}
            </p>
          ) : !report ? (
            <p className="rounded-md border border-edge bg-bg p-4 text-center text-weak">
              {t("shellParity.diagnosticsEmpty")}
            </p>
          ) : (
            <>
              <div className="grid grid-cols-2 gap-2 rounded-lg border border-edge bg-bg p-3 sm:grid-cols-4">
                <div>
                  <div className="text-[10px] uppercase tracking-wide text-weak">Target</div>
                  <div className="mt-0.5 truncate font-mono text-neutral-100" title={report.target}>
                    {report.target || report.label}
                  </div>
                </div>
                <div>
                  <div className="text-[10px] uppercase tracking-wide text-weak">Outcome</div>
                  <div
                    className={`mt-0.5 font-mono font-medium ${
                      report.outcome === "connected" || report.outcome === "ok"
                        ? "text-ok"
                        : report.outcome === "failed" || report.outcome === "error"
                          ? "text-danger"
                          : "text-neutral-200"
                    }`}
                  >
                    {report.outcome}
                  </div>
                </div>
                <div>
                  <div className="text-[10px] uppercase tracking-wide text-weak">Duration</div>
                  <div className="mt-0.5 font-mono tabular-nums text-neutral-200">{report.durationMs} ms</div>
                </div>
                <div>
                  <div className="text-[10px] uppercase tracking-wide text-weak">Events</div>
                  <div className="mt-0.5 font-mono tabular-nums text-neutral-200">
                    {report.eventCountTotal}
                  </div>
                </div>
              </div>

              {report.lastError && (
                <div className="rounded-md border border-danger/30 bg-danger/10 px-3 py-2 font-mono text-[11px] text-danger">
                  {report.lastError}
                </div>
              )}

              <div className="overflow-hidden rounded-lg border border-edge bg-bg">
                <table className="w-full border-collapse text-left font-mono text-[11px]">
                  <thead className="border-b border-edge bg-sidebar text-[10px] uppercase text-weak">
                    <tr>
                      <th className="px-3 py-2">Elapsed</th>
                      <th className="px-3 py-2">Level</th>
                      <th className="px-3 py-2">Phase</th>
                      <th className="px-3 py-2">Message</th>
                    </tr>
                  </thead>
                  <tbody className="divide-y divide-edge/60">
                    {report.events.map((ev, i) => (
                      <tr key={`${ev.ts}-${i}`} className="hover:bg-white/[0.02]">
                        <td className="whitespace-nowrap px-3 py-1.5 tabular-nums text-weak">
                          +{ev.elapsedMs}ms
                        </td>
                        <td
                          className={`whitespace-nowrap px-3 py-1.5 ${
                            ev.level === "error"
                              ? "text-danger"
                              : ev.level === "warn"
                                ? "text-warn"
                                : "text-neutral-300"
                          }`}
                        >
                          {ev.level}
                        </td>
                        <td className="whitespace-nowrap px-3 py-1.5 text-neutral-200">{ev.phase}</td>
                        <td className="px-3 py-1.5 text-neutral-300">
                          <div>{ev.message}</div>
                          {ev.details && <div className="mt-0.5 text-[10px] text-weak">{ev.details}</div>}
                        </td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            </>
          )}
        </div>
      </div>
    </div>
  );
}
