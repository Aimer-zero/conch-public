import { useId, useState } from "react";
import { tr } from "../../lib/i18n";
import { AlertCircle, Bell, ChevronDown, CalendarClock, CheckCircle2, Globe, Server } from "lucide-react";
import type {
  ScheduleActionKind,
  ScheduleKind,
  ScheduleNotifyPolicy,
  ScheduleTargetKind,
} from "../../lib/ipc";
import { describeSchedule, formatPreviewTimestamp, type LocalSchedulePreview } from "../../lib/cronSchedule";
import type { TargetScopeMode } from "../../lib/schedulerScope";

interface Props {
  en: boolean;
  scheduleKind: ScheduleKind;
  scheduleExpr: string;
  preview: LocalSchedulePreview;
  actionKind: ScheduleActionKind;
  targetKind: ScheduleTargetKind;
  targetScopeMode?: TargetScopeMode;
  selectedTargetCount: number;
  checkCount: number;
  onDemandSsh: boolean;
  notifyPolicy: ScheduleNotifyPolicy;
  aiSummary: boolean;
  webhookCount: number;
  consecutiveThreshold: number;
  cooldownMins: number;
  quietHoursLabel: string | null;
}

export function SchedulePreviewRail({
  en,
  scheduleKind,
  scheduleExpr,
  preview,
  actionKind,
  targetKind,
  targetScopeMode = "all_active",
  selectedTargetCount,
  checkCount,
  onDemandSsh,
  notifyPolicy,
  aiSummary,
  webhookCount,
  consecutiveThreshold,
  cooldownMins,
  quietHoursLabel,
}: Props) {
  const [expanded, setExpanded] = useState(false);
  const detailsId = useId();
  const humanDesc = describeSchedule(scheduleKind, scheduleExpr, en);
  const actionText =
    actionKind === "batch_checks"
      ? tr(en, "scheduler.sshChecks", { checkCount })
      : actionKind === "kube_health"
        ? tr(en, "scheduler.k8sClusterHealth")
        : actionKind === "runbook"
          ? tr(en, "scheduler.readOnlyDagRunbook")
          : actionKind === "ops_system_triage"
            ? tr(en, "aiops.schedActionTitle")
            : tr(en, "scheduler.readOnlyCommand");

  const targetText =
    targetKind === "local"
      ? tr(en, "scheduler.localMachine")
      : targetScopeMode === "missing"
        ? tr(en, "scheduler.scopeInvalidatedBadge")
        : targetKind === "kube_contexts"
          ? selectedTargetCount > 0
            ? tr(en, "scheduler.clusterS", { selectedTargetCount })
            : targetScopeMode === "specific"
              ? tr(en, "scheduler.noClustersSelected")
              : tr(en, "scheduler.allLocalClusters")
          : selectedTargetCount > 0
            ? en
              ? `${selectedTargetCount} host(s)${onDemandSsh ? " · on-demand" : ""}`
              : `已选 ${selectedTargetCount} 台${onDemandSsh ? " · 按需直连" : ""}`
            : targetScopeMode === "specific"
              ? tr(en, "scheduler.noHostsSelected")
              : tr(en, "scheduler.allConnectedSsh");

  const notifyText =
    notifyPolicy === "never"
      ? tr(en, "scheduler.silentLogOnly2")
      : notifyPolicy === "always"
        ? tr(en, "scheduler.alwaysNotify2")
        : tr(en, "scheduler.onAnomalyError");

  return (
    <aside
      aria-label={tr(en, "scheduler.schedulePreview")}
      className="min-h-0 overflow-hidden border-t border-edge bg-sidebar/70 lg:border-t-0 lg:border-l"
    >
      <button
        type="button"
        className="flex w-full items-center gap-2 px-5 py-2.5 text-xs lg:hidden"
        aria-expanded={expanded}
        aria-controls={detailsId}
        onClick={() => setExpanded((open) => !open)}
      >
        <CalendarClock size={14} className="shrink-0 text-weak" aria-hidden="true" />
        <span className={preview.valid ? "truncate" : "truncate text-danger"}>
          {preview.valid ? humanDesc : preview.error}
        </span>
        {preview.valid && preview.nextRuns.length > 0 && (
          <span className="shrink-0 text-weak">
            {formatPreviewTimestamp(preview.nextRuns[0], en).relative}
          </span>
        )}
        <span className="min-w-0 truncate border-l border-edge pl-3 text-neutral-200" title={targetText}>
          {targetText}
        </span>
        <span className="ml-auto shrink-0">{tr(en, "scheduler.schedulePreview")}</span>
        <ChevronDown size={14} aria-hidden="true" className={expanded ? "rotate-180" : ""} />
      </button>
      <div
        id={detailsId}
        className={`${expanded ? "flex" : "hidden"} max-h-[32vh] flex-col justify-between gap-4 overflow-y-auto p-4 lg:flex lg:h-full lg:max-h-full`}
      >
        <div className="space-y-4">
          {/* Human summary card */}
          <div className="space-y-2">
            <div className="flex items-center justify-between gap-2">
              <span className="inline-flex items-center gap-1.5 text-[10.5px] font-semibold tracking-wider text-neutral-300 uppercase">
                <CalendarClock size={12} className="text-neutral-400" aria-hidden="true" />
                {tr(en, "scheduler.scheduleSummary")}
              </span>
              <span className="inline-flex items-center gap-1 rounded bg-raised px-1.5 py-0.5 font-mono text-[10px] text-weak">
                <Globe size={9.5} aria-hidden="true" />
                {preview.timezone}
              </span>
            </div>

            <div
              className={`rounded-lg border p-2.5 ${
                preview.valid ? "border-edge bg-panel" : "border-danger/35 bg-danger/[0.08]"
              }`}
            >
              <div className="flex items-start gap-2">
                {preview.valid ? (
                  <CheckCircle2 size={14} className="mt-0.5 shrink-0 text-ok" aria-hidden="true" />
                ) : (
                  <AlertCircle size={14} className="mt-0.5 shrink-0 text-danger" aria-hidden="true" />
                )}
                <div className="min-w-0 flex-1">
                  <p
                    className={`text-xs font-medium leading-snug ${preview.valid ? "text-neutral-100" : "text-danger"}`}
                  >
                    {preview.valid ? humanDesc : preview.error}
                  </p>
                  {preview.valid && (
                    <p className="mt-1 font-mono text-[10.5px] text-weak">
                      {scheduleKind === "cron"
                        ? `cron · ${preview.normalizedExpr ?? scheduleExpr}`
                        : scheduleKind === "once"
                          ? tr(en, "scheduler.oneShotAutoDisable")
                          : `interval · ${scheduleExpr}s`}
                    </p>
                  )}
                </div>
              </div>
            </div>
          </div>

          {/* Next 5 executions */}
          <div className="space-y-2">
            <div className="flex items-center justify-between">
              <span className="text-[11px] font-medium text-neutral-300">
                {scheduleKind === "once"
                  ? tr(en, "scheduler.scheduledExecution")
                  : tr(en, "scheduler.next5Executions")}
              </span>
              {preview.valid && preview.nextRuns.length > 0 && (
                <span className="text-[10px] text-neutral-300">
                  {formatPreviewTimestamp(preview.nextRuns[0], en).relative}
                </span>
              )}
            </div>

            {preview.valid && preview.nextRuns.length > 0 ? (
              <ol className="divide-y divide-edge rounded-lg border border-edge bg-bg/70">
                {preview.nextRuns.slice(0, 5).map((ts, i) => {
                  const fmt = formatPreviewTimestamp(ts, en);
                  return (
                    <li
                      key={`${ts}-${i}`}
                      className="flex items-center justify-between gap-2 px-3 py-1.5 text-[11px]"
                    >
                      <span className="flex items-center gap-2 text-neutral-300">
                        <span
                          className={`inline-flex h-4 w-4 items-center justify-center rounded-full font-mono text-[9.5px] ${
                            i === 0 ? "bg-raised font-semibold text-neutral-100" : "bg-white/[0.05] text-weak"
                          }`}
                        >
                          {i + 1}
                        </span>
                        <span>{fmt.dateLabel}</span>
                      </span>
                      <span
                        className={`font-mono tabular-nums ${i === 0 ? "font-semibold text-neutral-100" : "text-neutral-300"}`}
                      >
                        {fmt.timeLabel}
                      </span>
                    </li>
                  );
                })}
              </ol>
            ) : (
              <div className="rounded-lg border border-dashed border-edge px-3 py-4 text-center text-[11px] text-weak">
                {tr(en, "scheduler.enterAValidScheduleTo")}
              </div>
            )}
          </div>
        </div>

        {/* Compact live configuration digest */}
        <div className="space-y-2 border-t border-edge pt-3 text-[11px]">
          <div className="flex items-start gap-2 text-neutral-300">
            <Server size={12} className="mt-0.5 shrink-0 text-neutral-400" aria-hidden="true" />
            <div className="min-w-0">
              <div className="truncate font-medium text-neutral-200">{actionText}</div>
              <div className="truncate text-[10.5px] text-weak">{targetText}</div>
            </div>
          </div>
          <div className="flex items-start gap-2 text-neutral-300">
            <Bell size={12} className="mt-0.5 shrink-0 text-neutral-400" aria-hidden="true" />
            <div className="min-w-0">
              <div className="truncate font-medium text-neutral-200">
                {notifyText}
                {aiSummary ? tr(en, "scheduler.aiBrief") : ""}
              </div>
              <div className="truncate text-[10.5px] text-weak">
                {[
                  consecutiveThreshold > 1
                    ? tr(en, "scheduler.xConsecutive", { consecutiveThreshold })
                    : null,
                  cooldownMins > 0 ? tr(en, "scheduler.mCooldown", { cooldownMins }) : null,
                  quietHoursLabel ? tr(en, "scheduler.quiet", { quietHoursLabel }) : null,
                  webhookCount > 0 ? tr(en, "scheduler.webhookS", { webhookCount }) : null,
                ]
                  .filter(Boolean)
                  .join(" · ") || tr(en, "scheduler.defaultNoisePolicy")}
              </div>
            </div>
          </div>
        </div>
      </div>
    </aside>
  );
}
