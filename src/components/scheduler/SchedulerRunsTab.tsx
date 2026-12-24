import { tr } from "../../lib/i18n";
import { openIncidentAutopilot } from "../../lib/autopilotIpc";
import { Activity, AlertTriangle, Bot, CheckCircle2, ChevronDown, ChevronUp, Trash2 } from "lucide-react";
import type { ScheduledRun } from "../../lib/ipc";

interface RunDetailMeta {
  alertSuppressed: boolean;
  alertSuppressedReason?: string;
  usedEphemeralSsh: boolean;
}

function parseRunMeta(detailJson: string): RunDetailMeta {
  try {
    const parsed = JSON.parse(detailJson) as {
      alertSuppressed?: boolean | string;
      alertSuppressedReason?: string;
      hosts?: Array<{ connection?: string }>;
      results?: Array<{ connection?: string }>;
    };
    const usedEphemeralSsh =
      Boolean(parsed.hosts?.some((h) => h.connection === "ephemeral_ssh")) ||
      Boolean(parsed.results?.some((r) => r.connection === "ephemeral_ssh"));
    return {
      alertSuppressed: Boolean(parsed.alertSuppressed),
      alertSuppressedReason:
        typeof parsed.alertSuppressedReason === "string"
          ? parsed.alertSuppressedReason
          : typeof parsed.alertSuppressed === "string"
            ? parsed.alertSuppressed
            : undefined,
      usedEphemeralSsh,
    };
  } catch {
    return { alertSuppressed: false, usedEphemeralSsh: false };
  }
}

interface Props {
  runs: ScheduledRun[];
  en: boolean;
  expandedRunId: string | null;
  onToggleExpand: (id: string) => void;
  onHandoffToAgent: (run: ScheduledRun) => void;
  onRequestClear: () => void;
  formatTs: (ts: number | null | undefined, en: boolean) => string;
}

export function SchedulerRunsTab({
  runs,
  en,
  expandedRunId,
  onToggleExpand,
  onHandoffToAgent,
  onRequestClear,
  formatTs,
}: Props) {
  return (
    <div className="space-y-4">
      {runs.length > 0 && (
        <div className="flex flex-wrap items-center justify-end gap-2 px-1">
          <button
            type="button"
            onClick={onRequestClear}
            className="inline-flex items-center gap-1 rounded-md border border-danger/30 bg-danger/10 px-2.5 py-1 text-[11px] text-danger transition-colors hover:bg-danger/20"
          >
            <Trash2 size={11} aria-hidden="true" />
            {tr(en, "scheduler.clearHistory2")}
          </button>
        </div>
      )}
      {runs.length === 0 ? (
        <div className="rounded-lg border border-edge bg-panel py-12 text-center text-xs text-weak">
          {tr(en, "scheduler.noExecutionHistoryYet")}
        </div>
      ) : (
        <div className="divide-y divide-edge overflow-hidden rounded-lg border border-edge bg-panel">
          {runs.map((run) => {
            const isBad = run.status === "anomaly" || run.status === "error";
            const expanded = expandedRunId === run.id;
            const meta = parseRunMeta(run.detailJson);
            return (
              <article
                key={run.id}
                className={`px-4 py-3.5 transition-colors ${
                  isBad ? "bg-warn/[0.03] hover:bg-warn/[0.05]" : "hover:bg-white/[0.02]"
                }`}
              >
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <div className="flex flex-wrap items-center gap-2">
                    {isBad ? (
                      <AlertTriangle size={14} className="shrink-0 text-warn" aria-hidden="true" />
                    ) : (
                      <CheckCircle2 size={14} className="shrink-0 text-ok" aria-hidden="true" />
                    )}
                    <span className="text-xs font-semibold text-neutral-100">{run.jobName}</span>
                    <span className="rounded bg-bg px-1.5 py-0.5 font-mono text-[10px] text-weak">
                      {run.triggerKind}
                    </span>
                    {meta.alertSuppressed && (
                      <span className="rounded bg-raised px-1.5 py-0.5 text-[10px] text-neutral-300">
                        {meta.alertSuppressedReason === "cooldown_active"
                          ? tr(en, "scheduler.alertSuppressedCooldown")
                          : meta.alertSuppressedReason === "threshold_not_met"
                            ? tr(en, "scheduler.alertSuppressedThreshold")
                            : meta.alertSuppressedReason === "quiet_hours"
                              ? tr(en, "scheduler.alertSuppressedQuietHours")
                              : tr(en, "scheduler.alertSuppressed")}
                      </span>
                    )}
                    {meta.usedEphemeralSsh && (
                      <span className="rounded bg-raised px-1.5 py-0.5 text-[10px] text-neutral-300">
                        {tr(en, "scheduler.onDemandSsh")}
                      </span>
                    )}
                    <span className="font-mono text-[11px] text-weak tabular-nums">
                      {formatTs(run.startedAt, en)}
                    </span>
                  </div>
                  <div className="flex items-center gap-1.5">
                    {isBad && (
                      <>
                        <button
                          type="button"
                          onClick={() => openIncidentAutopilot({ title: `${run.jobName} · ${run.status}` })}
                          className="inline-flex items-center gap-1 rounded-md border border-edge bg-bg px-2.5 py-1 text-[11px] text-neutral-200 transition-colors hover:border-white/[0.18] hover:bg-raised"
                        >
                          <Activity size={12} aria-hidden="true" />
                          {tr(en, "autopilot.launchBtn")}
                        </button>
                        <button
                          type="button"
                          onClick={() => onHandoffToAgent(run)}
                          className="inline-flex items-center gap-1.5 rounded-md bg-neutral-100 px-2.5 py-1 text-[11px] font-medium text-bg transition-colors hover:bg-white"
                        >
                          <Bot size={12} aria-hidden="true" />
                          {tr(en, "scheduler.investigateWithAi")}
                        </button>
                      </>
                    )}
                    <button
                      type="button"
                      onClick={() => onToggleExpand(run.id)}
                      className="inline-flex items-center gap-1 rounded-md border border-edge bg-bg px-2.5 py-1 text-[11px] text-weak transition-colors hover:border-white/[0.18] hover:bg-raised hover:text-neutral-100"
                    >
                      {expanded ? <ChevronUp size={12} /> : <ChevronDown size={12} />}
                      {expanded ? tr(en, "scheduler.hideJson") : tr(en, "scheduler.details")}
                    </button>
                  </div>
                </div>
                <p className="mt-2 text-xs leading-5 text-neutral-200">{run.summary}</p>
                {run.aiSummaryText && (
                  <div className="mt-2.5 rounded-lg border border-edge bg-bg/70 p-3 text-xs leading-5 text-neutral-200">
                    <div className="mb-1 flex items-center gap-1.5 text-[11px] font-semibold text-neutral-300">
                      <Bot size={12} className="text-neutral-400" aria-hidden="true" />
                      {tr(en, "scheduler.aiAnomalySummary")}
                    </div>
                    {run.aiSummaryText}
                  </div>
                )}
                {expanded && (
                  <pre className="mt-2.5 max-h-64 overflow-auto rounded-lg border border-edge bg-bg p-3 font-mono text-[11px] text-neutral-300 select-text">
                    {run.detailJson}
                  </pre>
                )}
              </article>
            );
          })}
        </div>
      )}
    </div>
  );
}
