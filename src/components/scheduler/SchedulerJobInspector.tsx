import { tr } from "../../lib/i18n";
import { Bot, X } from "lucide-react";
import type { ScheduledJob, ScheduledRun } from "../../lib/ipc";
import { describeSchedule } from "../../lib/cronSchedule";

interface Props {
  job: ScheduledJob;
  runs: ScheduledRun[];
  en: boolean;
  formatTs: (ts: number | null | undefined, en: boolean) => string;
  onHandoffToAgent: (run: ScheduledRun) => void;
  onClose: () => void;
}

export function SchedulerJobInspector({ job, runs, en, formatTs, onHandoffToAgent, onClose }: Props) {
  return (
    <aside
      aria-label={tr(en, "scheduler.taskDetails")}
      className="flex flex-col gap-3 rounded-lg border border-edge bg-panel p-3.5 text-xs"
    >
      <div className="flex items-start justify-between gap-2 border-b border-edge pb-3">
        <div className="min-w-0">
          <div className="truncate text-[13px] font-semibold text-neutral-100">{job.name}</div>
          <div className="mt-0.5 text-[11px] text-neutral-300">
            {describeSchedule(job.scheduleKind, job.scheduleExpr, en)}
          </div>
          {job.scheduleKind === "cron" && (
            <code className="mt-1 inline-block rounded bg-bg px-1.5 py-0.5 font-mono text-[10px] text-weak">
              {job.scheduleExpr}
            </code>
          )}
        </div>
        <button
          type="button"
          onClick={onClose}
          aria-label={tr(en, "scheduler.closeDetails")}
          className="rounded-md p-1 text-weak transition-colors hover:bg-raised hover:text-neutral-100"
        >
          <X size={14} />
        </button>
      </div>

      <div className="space-y-1.5">
        <div className="flex items-center justify-between text-[11px] text-weak">
          <span>{tr(en, "scheduler.recentRuns")}</span>
          <span className="font-mono">{runs.length}</span>
        </div>
        {runs.length === 0 ? (
          <p className="rounded-lg border border-dashed border-edge py-5 text-center text-[11px] text-weak">
            {tr(en, "scheduler.noRunsRecordedYet")}
          </p>
        ) : (
          <div className="divide-y divide-edge rounded-lg border border-edge bg-bg/60">
            {runs.map((run) => {
              const bad = run.status === "anomaly" || run.status === "error";
              return (
                <div key={run.id} className="space-y-1.5 p-2.5">
                  <div className="flex items-center justify-between gap-2 text-[10.5px]">
                    <span className={bad ? "font-medium text-warn" : "font-medium text-ok"}>
                      {bad ? tr(en, "scheduler.alert") : tr(en, "scheduler.ok")}
                    </span>
                    <span className="font-mono text-weak">{formatTs(run.startedAt, en)}</span>
                  </div>
                  <p className="text-[11px] leading-relaxed text-neutral-200">{run.summary}</p>
                  {run.aiSummaryText && (
                    <p className="rounded-md border border-edge bg-panel p-2 text-[10.5px] leading-relaxed text-neutral-200">
                      <Bot size={11} className="mr-1 inline text-neutral-400" aria-hidden="true" />
                      {run.aiSummaryText}
                    </p>
                  )}
                  {bad && (
                    <button
                      type="button"
                      onClick={() => onHandoffToAgent(run)}
                      className="inline-flex items-center gap-1 rounded-md border border-edge bg-raised px-2 py-1 text-[10.5px] text-neutral-100 transition-colors hover:bg-white/[0.12]"
                    >
                      <Bot size={11} />
                      {tr(en, "scheduler.investigateWithAi")}
                    </button>
                  )}
                </div>
              );
            })}
          </div>
        )}
      </div>
    </aside>
  );
}
