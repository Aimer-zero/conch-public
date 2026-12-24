import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { Ellipsis, Clock, Copy, FileJson, Pencil, Play, Plus, Search, Trash2 } from "lucide-react";
import {
  ipc,
  type ScheduledJob,
  type ScheduledJobInput,
  type ScheduledRun,
  type WebhookChannel,
} from "../../lib/ipc";
import type { Host } from "../../lib/types";
import { useI18n, tr } from "../../lib/i18n";
import { useToastStore } from "../../stores/toast";
import { ConfirmDialog } from "../ConfirmDialog";
import { ScheduleJobDialog, type ScheduleJobPrefill } from "./ScheduleJobDialog";
import { SchedulerJobInspector } from "./SchedulerJobInspector";
import { SchedulerRunsTab } from "./SchedulerRunsTab";
import { SchedulerTrendsTab } from "./SchedulerTrendsTab";
import { SchedulerTemplateModal } from "./SchedulerTemplateModal";
import { SchedulerWebhooksTab } from "./SchedulerWebhooksTab";
import { askAi } from "../../lib/agent/askAi";
import { describeSchedule, formatRelativeCountdown } from "../../lib/cronSchedule";
import { hasInvalidatedTargetScope } from "../../lib/schedulerScope";
import { PageHeader } from "../ui/PageHeader";

interface Props {
  hosts: Host[];
  initialPrefill?: ScheduleJobPrefill | null;
  onPrefillConsumed?: () => void;
  onClose: () => void;
}

type TabKey = "jobs" | "trends" | "runs" | "webhooks";

function formatTs(ts: number | null | undefined, en: boolean): string {
  if (!ts) return tr(en, "scheduler.notScheduled");
  try {
    return new Date(ts * 1000).toLocaleString(tr(en, "common.enUs"), {
      month: "2-digit",
      day: "2-digit",
      hour: "2-digit",
      minute: "2-digit",
      second: "2-digit",
    });
  } catch {
    return String(ts);
  }
}

function actionLabel(kind: string, en: boolean): string {
  if (kind === "batch_checks") return tr(en, "scheduler.sshHostChecks");
  if (kind === "kube_health") return tr(en, "scheduler.k8sHealth");
  if (kind === "runbook") return tr(en, "scheduler.dagRunbook");
  if (kind === "ops_system_triage") return tr(en, "aiops.schedActionTitle");
  return tr(en, "scheduler.readOnlyCmd");
}

function actionTint(kind: string): string {
  if (
    kind === "batch_checks" ||
    kind === "kube_health" ||
    kind === "runbook" ||
    kind === "ops_system_triage"
  ) {
    return "border border-edge bg-raised text-neutral-200";
  }
  return "border border-edge bg-bg text-neutral-300";
}

/**
 * The tray-residency switch is a global app preference rather than a scheduler action,
 * so it lives behind a compact `⋯` popover instead of competing with the primary header actions.
 */
function SchedulerOverflowMenu({
  label,
  trayLabel,
  minimizeToTray,
  onTrayToggle,
}: {
  label: string;
  trayLabel: string;
  minimizeToTray: boolean;
  onTrayToggle: (next: boolean) => void;
}) {
  const [open, setOpen] = useState(false);
  const root = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (!open) return;
    const onPointer = (event: PointerEvent) => {
      if (!root.current?.contains(event.target as Node)) setOpen(false);
    };
    const onKey = (event: KeyboardEvent) => {
      if (event.key !== "Escape") return;
      event.preventDefault();
      event.stopPropagation();
      setOpen(false);
    };
    document.addEventListener("pointerdown", onPointer);
    document.addEventListener("keydown", onKey, true);
    return () => {
      document.removeEventListener("pointerdown", onPointer);
      document.removeEventListener("keydown", onKey, true);
    };
  }, [open]);
  return (
    <div ref={root} className="relative">
      <button
        type="button"
        className="ui-icon-btn"
        aria-label={label}
        title={label}
        aria-haspopup="true"
        aria-expanded={open}
        onClick={() => setOpen((value) => !value)}
      >
        <Ellipsis size={15} aria-hidden="true" />
      </button>
      {open && (
        <div className="absolute top-full right-0 z-40 mt-1.5 w-64 rounded-[10px] border border-edge bg-panel p-1.5 shadow-[0_12px_32px_rgba(0,0,0,0.5)]">
          <label className="flex cursor-pointer items-center justify-between gap-3 rounded-md px-2.5 py-2 text-xs text-neutral-200 hover:bg-raised">
            <span>{trayLabel}</span>
            <input
              type="checkbox"
              className="conch-switch conch-switch-ok"
              checked={minimizeToTray}
              onChange={(e) => onTrayToggle(e.target.checked)}
            />
          </label>
        </div>
      )}
    </div>
  );
}

export function SchedulerPanel({ hosts, initialPrefill, onPrefillConsumed, onClose }: Props) {
  const { t, en } = useI18n();
  const push = useToastStore((s) => s.push);

  const [tab, setTab] = useState<TabKey>("jobs");
  const [jobs, setJobs] = useState<ScheduledJob[]>([]);
  const [runs, setRuns] = useState<ScheduledRun[]>([]);
  const [webhooks, setWebhooks] = useState<WebhookChannel[]>([]);
  const [kubeContexts, setKubeContexts] = useState<string[]>([]);
  const [minimizeToTray, setMinimizeToTray] = useState(true);
  const [loading, setLoading] = useState(true);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [runningId, setRunningId] = useState<string | null>(null);
  const [editing, setEditing] = useState<ScheduledJob | null>(null);
  const [creating, setCreating] = useState(false);
  const [prefill, setPrefill] = useState<ScheduleJobPrefill | null>(null);
  const [templateModalOpen, setTemplateModalOpen] = useState(false);
  const [saving, setSaving] = useState(false);
  const [expandedRunId, setExpandedRunId] = useState<string | null>(null);
  const [inspectedJobId, setInspectedJobId] = useState<string | null>(null);
  const [jobQuery, setJobQuery] = useState("");
  const [jobFilter, setJobFilter] = useState<"all" | "active" | "paused" | "anomaly">("all");
  const [pendingConfirm, setPendingConfirm] = useState<
    | { kind: "deleteJob"; job: ScheduledJob }
    | { kind: "deleteWebhook"; webhook: WebhookChannel }
    | { kind: "clearRuns" }
    | null
  >(null);

  useEffect(() => {
    if (!initialPrefill) return;
    setPrefill(initialPrefill);
    setEditing(null);
    setCreating(true);
    setTab("jobs");
    onPrefillConsumed?.();
  }, [initialPrefill, onPrefillConsumed]);

  const reload = useCallback(async () => {
    try {
      const [j, r, w, tray] = await Promise.all([
        ipc.schedulerJobsList(),
        ipc.schedulerRunsList(undefined, 80),
        ipc.schedulerWebhooksList(),
        ipc.schedulerTrayPrefsGet(),
      ]);
      setJobs(j ?? []);
      setRuns(r ?? []);
      setWebhooks(w ?? []);
      setMinimizeToTray(tray?.minimizeToTray ?? true);
      setLoadError(null);
    } catch (e) {
      setLoadError(String(e));
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    void reload();
    void ipc
      .kubeContexts?.()
      ?.then?.((inv) => {
        if (inv?.contexts) {
          setKubeContexts(Array.from(new Set(inv.contexts.map((c) => c.name))));
        }
      })
      .catch?.(() => {});
    const sub = listen<ScheduledRun>("scheduler-run-finished", ({ payload }) => {
      if (!payload) return;
      setRuns((prev) => [payload, ...prev.filter((x) => x.id !== payload.id)].slice(0, 80));
      void ipc
        .schedulerJobsList()
        .then((j) => setJobs(j ?? []))
        .catch(() => {});
    });
    void sub.catch?.(() => {});
    return () => {
      void sub.then?.(
        (off) => off(),
        () => {},
      );
    };
  }, [reload]);

  const handleSaveJob = async (input: ScheduledJobInput) => {
    setSaving(true);
    try {
      await ipc.schedulerJobSave(input);
      push("success", t("scheduler.scheduledTaskSaved"));
      setCreating(false);
      setEditing(null);
      setPrefill(null);
      await reload();
    } finally {
      setSaving(false);
    }
  };

  const handleToggle = async (job: ScheduledJob) => {
    if (!job.enabled && hasInvalidatedTargetScope(job)) {
      push("error", t("scheduler.scopeInvalidatedActionHint"));
      setCreating(false);
      setPrefill(null);
      setEditing(job);
      return;
    }
    try {
      const updated = await ipc.schedulerJobToggle(job.id, !job.enabled);
      setJobs((prev) => prev.map((x) => (x.id === job.id ? updated : x)));
    } catch (e) {
      push("error", String(e));
    }
  };

  const handleDeleteJob = async (job: ScheduledJob) => {
    try {
      await ipc.schedulerJobDelete(job.id);
      setJobs((prev) => prev.filter((x) => x.id !== job.id));
      push("success", t("scheduler.deleted", { name: job.name }));
    } catch (e) {
      push("error", String(e));
    }
  };

  const handleRunNow = async (job: ScheduledJob) => {
    if (hasInvalidatedTargetScope(job)) {
      push("error", t("scheduler.scopeInvalidatedActionHint"));
      setCreating(false);
      setPrefill(null);
      setEditing(job);
      return;
    }
    setRunningId(job.id);
    try {
      const row = await ipc.schedulerJobRunNow(job.id);
      setRuns((prev) => [row, ...prev.filter((x) => x.id !== row.id)].slice(0, 80));
      push(
        row.status === "ok" ? "success" : "error",
        t("scheduler.text2", { name: job.name, summary: row.summary }),
      );
    } catch (e) {
      push("error", String(e));
    } finally {
      setRunningId(null);
    }
  };

  const handleTrayToggle = async (next: boolean) => {
    const prev = minimizeToTray;
    setMinimizeToTray(next);
    try {
      await ipc.schedulerTrayPrefsSet(next);
      push(
        "success",
        next ? t("scheduler.closeButtonNowMinimizesConch") : t("scheduler.closeButtonNowExitsConch"),
      );
    } catch (e) {
      setMinimizeToTray(prev);
      push("error", String(e));
    }
  };

  const handleDeleteWebhook = async (ch: WebhookChannel) => {
    try {
      await ipc.schedulerWebhookDelete(ch.id);
      await reload();
      push("success", t("scheduler.removed", { name: ch.name }));
    } catch (err) {
      push("error", String(err));
    }
  };

  const handleClearRuns = async () => {
    try {
      await ipc.schedulerRunsClear();
      setRuns([]);
      push("success", t("scheduler.executionHistoryCleared"));
    } catch (err) {
      push("error", String(err));
    }
  };

  const handoffRunToAgent = (run: ScheduledRun) => {
    let sessionId: string | undefined;
    try {
      const parsed = JSON.parse(run.detailJson) as {
        hosts?: Array<{ sid?: string }>;
        results?: Array<{ sid?: string }>;
      };
      sessionId = parsed.hosts?.[0]?.sid || parsed.results?.[0]?.sid;
    } catch {
      /* ignore */
    }
    const prompt = t("scheduler.investigateThisScheduledInspectionAn", {
      jobName: run.jobName,
      status: run.status,
      summary: run.summary,
    });
    onClose();
    askAi({
      prompt,
      selection: run.detailJson.slice(0, 7000),
      ...(sessionId ? { sessionId } : {}),
    });
  };

  const anomalyCount = runs.filter((r) => r.status === "anomaly" || r.status === "error").length;
  const activeJobCount = jobs.filter((j) => j.enabled).length;

  const runsByJob = useMemo(() => {
    const map = new Map<string, ScheduledRun[]>();
    for (const r of runs) {
      const list = map.get(r.jobId);
      if (list) list.push(r);
      else map.set(r.jobId, [r]);
    }
    return map;
  }, [runs]);

  const earliestNextRun = useMemo(() => {
    let min: number | null = null;
    for (const j of jobs) {
      if (j.enabled && j.nextRunAt) {
        if (min === null || j.nextRunAt < min) min = j.nextRunAt;
      }
    }
    return min;
  }, [jobs]);

  const filteredJobs = useMemo(() => {
    const q = jobQuery.trim().toLowerCase();
    return jobs.filter((job) => {
      if (jobFilter === "active" && !job.enabled) return false;
      if (jobFilter === "paused" && job.enabled) return false;
      if (jobFilter === "anomaly") {
        const latest = runsByJob.get(job.id)?.[0];
        if (!latest || (latest.status !== "anomaly" && latest.status !== "error")) return false;
      }
      if (!q) return true;
      return `${job.name} ${job.scheduleExpr} ${describeSchedule(job.scheduleKind, job.scheduleExpr, en)}`
        .toLowerCase()
        .includes(q);
    });
  }, [jobs, jobQuery, jobFilter, runsByJob, en]);

  const duplicateJob = (job: ScheduledJob) => {
    setEditing(null);
    setPrefill({
      name: `${job.name}${t("scheduler.copy")}`,
      actionKind: job.actionKind,
      targetKind: job.targetKind,
      targetIds: [...job.targetIds],
      checkIds: Array.isArray(job.actionPayload?.checkIds)
        ? (job.actionPayload.checkIds as string[])
        : undefined,
      scheduleKind: job.scheduleKind,
      scheduleExpr: job.scheduleExpr,
    });
    setCreating(true);
  };

  const inspectedJob = inspectedJobId ? (jobs.find((j) => j.id === inspectedJobId) ?? null) : null;
  const inspectedRuns = inspectedJob ? (runsByJob.get(inspectedJob.id) ?? []).slice(0, 6) : [];

  return (
    <section
      aria-label={t("scheduler.scheduledTasksInspectionCenter")}
      className="ops-workspace conch-surface-canvas flex min-h-0 min-w-0 flex-1 flex-col"
    >
      <PageHeader
        title={t("scheduler.scheduledTasksInspections")}
        icon={<Clock size={14} />}
        onBack={onClose}
        backLabel={t("scheduler.backToWorkspace")}
        tabs={
          <div className="ui-header-tabs min-w-0 overflow-x-auto">
            <button
              type="button"
              onClick={() => setTab("jobs")}
              aria-pressed={tab === "jobs"}
              className="ui-header-tab"
            >
              {t("scheduler.tasks", { count: jobs.length })}
            </button>
            <button
              type="button"
              onClick={() => setTab("trends")}
              aria-pressed={tab === "trends"}
              className="ui-header-tab"
            >
              {t("scheduler.n7DayTrends")}
            </button>
            <button
              type="button"
              onClick={() => setTab("runs")}
              aria-pressed={tab === "runs"}
              className="ui-header-tab"
            >
              {t("scheduler.runHistory", { count: runs.length })}
              {anomalyCount > 0 && (
                <span className="rounded-full bg-warn/20 px-1.5 py-0.5 font-mono text-[10px] font-medium text-warn tabular-nums">
                  {anomalyCount}
                </span>
              )}
            </button>
            <button
              type="button"
              onClick={() => setTab("webhooks")}
              aria-pressed={tab === "webhooks"}
              className="ui-header-tab"
            >
              {t("scheduler.webhookChannels2", { count: webhooks.length })}
            </button>
          </div>
        }
        actions={
          <>
            <button
              type="button"
              aria-label={t("scheduler.templates2")}
              title={t("scheduler.templates2")}
              onClick={() => setTemplateModalOpen(true)}
              className="ui-btn ui-btn-secondary"
            >
              <FileJson size={13} aria-hidden="true" />
              <span className="hidden lg:inline">{t("scheduler.templates2")}</span>
            </button>
            {!(tab === "jobs" && !loading && jobs.length === 0) && (
              <button
                type="button"
                onClick={() => {
                  setPrefill(null);
                  setCreating(true);
                }}
                className="ui-btn ui-btn-primary"
              >
                <Plus size={14} aria-hidden="true" />
                {t("scheduler.newTask")}
              </button>
            )}
            <SchedulerOverflowMenu
              label={t("scheduler.moreOptions")}
              trayLabel={t("scheduler.keepRunningInSystemTray")}
              minimizeToTray={minimizeToTray}
              onTrayToggle={(next) => void handleTrayToggle(next)}
            />
          </>
        }
      />

      <div className="min-h-0 flex-1 overflow-y-auto px-4 py-3">
        <div className="mx-auto w-full max-w-[1440px]">
          {loading ? (
            <p className="py-12 text-center text-xs text-weak">{t("scheduler.loadingScheduledTasks")}</p>
          ) : loadError !== null ? (
            <div role="alert" className="flex flex-wrap items-center gap-3 border-b border-edge py-3 text-xs">
              <span className="text-warn">{t("scheduler.loadFailed")}</span>
              <span className="min-w-0 flex-1 break-words font-mono text-weak">{loadError}</span>
              <button
                className="ui-btn ui-btn-secondary ui-btn-sm"
                type="button"
                onClick={() => {
                  setLoading(true);
                  void reload();
                }}
              >
                {t("scheduler.retry")}
              </button>
            </div>
          ) : tab === "jobs" ? (
            jobs.length === 0 ? (
              <div className="mx-auto flex max-w-sm flex-col items-center py-16 text-center">
                <Clock size={22} className="mb-3 text-weak" aria-hidden="true" />
                <p className="text-[13px] font-medium text-neutral-100">
                  {t("scheduler.noScheduledTasksYet")}
                </p>
                <button
                  type="button"
                  onClick={() => {
                    setPrefill(null);
                    setCreating(true);
                  }}
                  className="ui-btn ui-btn-primary mt-4"
                >
                  <Plus size={13} aria-hidden="true" />
                  {t("scheduler.newTask")}
                </button>
              </div>
            ) : (
              <div className="space-y-4">
                <dl className="flex flex-wrap gap-x-6 gap-y-2 border-b border-edge pb-3 text-xs text-weak">
                  <div className="flex items-baseline gap-2">
                    <dt>{t("scheduler.activeTasks")}</dt>
                    <dd className="font-mono tabular-nums text-neutral-200">
                      {activeJobCount} / {jobs.length}
                    </dd>
                  </div>
                  <div className="flex flex-wrap items-baseline gap-2">
                    <dt>{t("scheduler.nextUpcomingRun")}</dt>
                    <dd className="flex flex-wrap items-baseline gap-2 text-neutral-200">
                      {earliestNextRun
                        ? formatRelativeCountdown(earliestNextRun, en)
                        : t("scheduler.noneScheduled")}
                      {earliestNextRun && (
                        <span className="font-mono text-weak">{formatTs(earliestNextRun, en)}</span>
                      )}
                    </dd>
                  </div>
                  <div className="flex items-baseline gap-2">
                    <dt>{t("scheduler.recentAlerts")}</dt>
                    <dd className={anomalyCount > 0 ? "text-warn" : "text-neutral-200"}>
                      {anomalyCount} / {runs.length} {t("scheduler.runs")}
                    </dd>
                  </div>
                </dl>
                {/* Search + Filter Bar */}
                <div className="flex flex-wrap items-center justify-between gap-2.5">
                  <div className="relative min-w-[200px] flex-1 max-w-xs">
                    <Search
                      size={13}
                      className="pointer-events-none absolute top-1/2 left-2.5 -translate-y-1/2 text-weak"
                    />
                    <input
                      value={jobQuery}
                      onChange={(e) => setJobQuery(e.target.value)}
                      aria-label={t("scheduler.searchTasksOrCron")}
                      placeholder={t("scheduler.searchTasksOrCron")}
                      className="conch-input-glass h-8 w-full rounded-md pr-3 pl-8 text-xs text-neutral-100 placeholder:text-weak/75"
                    />
                  </div>
                  <div className="flex flex-wrap items-center gap-0.5 rounded-lg border border-edge bg-bg p-0.5 text-[11px]">
                    {(
                      [
                        { id: "all", zh: "全部", en: "All" },
                        { id: "active", zh: "运行中", en: "Active" },
                        { id: "paused", zh: "已暂停", en: "Paused" },
                        { id: "anomaly", zh: "最近异常", en: "Alerts" },
                      ] as const
                    ).map((f) => (
                      <button
                        key={f.id}
                        type="button"
                        aria-pressed={jobFilter === f.id}
                        onClick={() => setJobFilter(f.id)}
                        className={`rounded-md px-2.5 py-1 transition-colors ${
                          jobFilter === f.id
                            ? "bg-raised font-medium text-neutral-100"
                            : "text-weak hover:text-neutral-200"
                        }`}
                      >
                        {en ? f.en : f.zh}
                      </button>
                    ))}
                  </div>
                </div>

                {/* Master-Detail Layout when inspecting a task */}
                <div
                  className={`grid items-start gap-4 ${inspectedJob ? "lg:grid-cols-[minmax(0,1fr)_360px]" : "grid-cols-1"}`}
                >
                  <div className="min-w-0 divide-y divide-edge border-y border-edge">
                    {filteredJobs.length === 0 ? (
                      <div className="py-10 text-center text-xs text-weak">
                        {t("scheduler.noTasksMatchYourCurrent")}
                      </div>
                    ) : (
                      filteredJobs.map((job) => {
                        const jobRuns = runsByJob.get(job.id) ?? [];
                        const latest = jobRuns[0];
                        const latestBad =
                          latest && (latest.status === "anomaly" || latest.status === "error");
                        const validWebhookCount = job.webhookIds.filter((wid) =>
                          webhooks.some((w) => w.id === wid),
                        ).length;
                        const isInspected = inspectedJobId === job.id;
                        const sparkRuns = jobRuns.slice(0, 7).reverse();
                        const hasMetaPills =
                          job.aiSummary ||
                          (job.consecutiveThreshold ?? 1) > 1 ||
                          (job.cooldownSecs ?? 0) > 0 ||
                          job.notifyOnRecovery ||
                          Boolean(job.quietHoursStart && job.quietHoursEnd) ||
                          (job.targetKind === "ssh_hosts" &&
                            job.targetIds.length > 0 &&
                            job.actionPayload?.onDemandSsh !== false);

                        return (
                          <article
                            key={job.id}
                            className={`flex flex-wrap items-center justify-between gap-2 px-2 py-2.5 transition-colors ${
                              isInspected ? "bg-accent/10" : "hover:bg-white/[0.025]"
                            }`}
                          >
                            <div className="relative min-w-[180px] flex-1 space-y-1.5">
                              {/* Tier 1: Identity + Human Schedule + Health */}
                              <div className="flex flex-wrap items-center gap-2">
                                <span
                                  className={`h-2 w-2 shrink-0 rounded-full ${
                                    job.enabled ? "bg-ok" : "bg-neutral-600"
                                  }`}
                                  aria-hidden="true"
                                />
                                <button
                                  type="button"
                                  aria-expanded={isInspected}
                                  onClick={() => setInspectedJobId(isInspected ? null : job.id)}
                                  className="break-all text-left text-[13px] font-medium text-neutral-100 after:absolute after:inset-0 hover:underline"
                                >
                                  {job.name}
                                </button>
                                <span
                                  className={`rounded px-1.5 py-0.5 text-[10.5px] font-medium ${actionTint(job.actionKind)}`}
                                >
                                  {actionLabel(job.actionKind, en)}
                                </span>
                                <span
                                  title={
                                    job.scheduleKind === "cron"
                                      ? `Cron: ${job.scheduleExpr}`
                                      : `Interval: ${job.scheduleExpr}s`
                                  }
                                  className="inline-flex items-center gap-1.5 rounded bg-bg px-1.5 py-0.5 text-[10.5px] text-neutral-200"
                                >
                                  <span>{describeSchedule(job.scheduleKind, job.scheduleExpr, en)}</span>
                                  {job.scheduleKind === "cron" && (
                                    <code className="font-mono text-[10px] text-weak">
                                      {job.scheduleExpr}
                                    </code>
                                  )}
                                </span>
                                {latest && (
                                  <span
                                    className={`rounded px-1.5 py-0.5 text-[10.5px] font-medium ${
                                      latestBad ? "bg-warn/15 text-warn" : "bg-ok/12 text-ok"
                                    }`}
                                  >
                                    {latestBad ? t("scheduler.lastAlert") : t("scheduler.lastOk")}
                                  </span>
                                )}
                              </div>

                              {/* Tier 2: Quiet capability strip */}
                              {hasMetaPills && (
                                <div className="flex flex-wrap items-center gap-x-2.5 gap-y-1 text-[11px] text-weak">
                                  {job.aiSummary && (
                                    <span className="text-neutral-300">{t("scheduler.aiBrief2")}</span>
                                  )}
                                  {(job.consecutiveThreshold ?? 1) > 1 && (
                                    <span className="font-mono text-neutral-300/85">
                                      {t("scheduler.xToAlert", {
                                        consecutiveThreshold: job.consecutiveThreshold,
                                      })}
                                    </span>
                                  )}
                                  {(job.cooldownSecs ?? 0) > 0 && (
                                    <span className="font-mono">
                                      {t("scheduler.cooldownM", {
                                        value: Math.round((job.cooldownSecs ?? 0) / 60),
                                      })}
                                    </span>
                                  )}
                                  {job.notifyOnRecovery && (
                                    <span className="text-neutral-300">{t("scheduler.recoveryAlert")}</span>
                                  )}
                                  {job.quietHoursStart && job.quietHoursEnd && (
                                    <span className="font-mono">
                                      {t("scheduler.quiet2", {
                                        quietHoursStart: job.quietHoursStart,
                                        quietHoursEnd: job.quietHoursEnd,
                                      })}
                                    </span>
                                  )}
                                  {hasInvalidatedTargetScope(job) && (
                                    <span className="rounded border border-warn/40 bg-warn/10 px-1.5 py-0.5 text-[10px] font-medium text-warn">
                                      {t("scheduler.scopeInvalidatedBadge")}
                                    </span>
                                  )}
                                  {job.targetKind === "ssh_hosts" &&
                                    job.targetIds.length > 0 &&
                                    job.actionPayload?.onDemandSsh !== false && (
                                      <span className="text-neutral-300">{t("scheduler.onDemandSsh")}</span>
                                    )}
                                </div>
                              )}

                              {/* Tier 3: Countdown + Timestamps + Recent 7-run Sparkdots */}
                              <div className="flex flex-wrap items-center gap-x-4 gap-y-1 font-mono text-[11.5px] text-weak tabular-nums">
                                <span className={job.enabled ? "text-neutral-200" : ""}>
                                  {job.enabled ? (
                                    <>
                                      {" "}
                                      {t("scheduler.next")} {formatTs(job.nextRunAt, en)}
                                    </>
                                  ) : (
                                    t("scheduler.pausedLabel")
                                  )}
                                  {job.enabled && job.nextRunAt
                                    ? ` (${formatRelativeCountdown(job.nextRunAt, en)})`
                                    : ""}
                                </span>
                                <span>
                                  {t("scheduler.last")}{" "}
                                  {job.lastRunAt ? formatTs(job.lastRunAt, en) : t("scheduler.notRunYet")}
                                </span>
                                <span>
                                  {t("scheduler.webhooks2")} {validWebhookCount}
                                </span>
                                {sparkRuns.length > 0 && (
                                  <span
                                    className="inline-flex items-center gap-1"
                                    aria-label={t("scheduler.recentRunStatusHistory")}
                                  >
                                    {sparkRuns.map((sr) => (
                                      <span
                                        key={sr.id}
                                        title={`${formatTs(sr.startedAt, en)} · ${sr.summary}`}
                                        className={`h-2 w-2 rounded-full ${
                                          sr.status === "ok"
                                            ? "bg-ok/85"
                                            : sr.status === "anomaly"
                                              ? "bg-warn"
                                              : "bg-danger"
                                        }`}
                                      />
                                    ))}
                                  </span>
                                )}
                              </div>
                            </div>

                            <div className="flex shrink-0 items-center gap-1.5">
                              <button
                                type="button"
                                disabled={runningId === job.id}
                                onClick={() => void handleRunNow(job)}
                                className="inline-flex items-center gap-1.5 rounded-md border border-edge bg-raised px-2.5 py-1 text-[11px] font-medium text-neutral-100 transition-colors hover:border-white/[0.22] hover:bg-white/[0.11] disabled:opacity-50"
                              >
                                <Play size={11} aria-hidden="true" />
                                {runningId === job.id ? t("scheduler.running") : t("scheduler.runNow")}
                              </button>
                              <button
                                type="button"
                                onClick={() => void handleToggle(job)}
                                className="rounded-md border border-edge bg-bg px-2.5 py-1 text-[11px] text-weak transition-colors hover:border-white/[0.18] hover:bg-raised hover:text-neutral-100"
                              >
                                {job.enabled ? t("common.pause") : t("common.enable")}
                              </button>
                              <button
                                type="button"
                                onClick={() => duplicateJob(job)}
                                aria-label={t("scheduler.duplicateTask")}
                                title={t("scheduler.duplicateTask")}
                                className="rounded-md p-1.5 text-weak transition-colors hover:bg-raised hover:text-neutral-100"
                              >
                                <Copy size={13} />
                              </button>
                              <button
                                type="button"
                                onClick={() => {
                                  setCreating(false);
                                  setPrefill(null);
                                  setEditing(job);
                                }}
                                aria-label={t("scheduler.editTask")}
                                title={t("scheduler.editTask")}
                                className="rounded-md p-1.5 text-weak transition-colors hover:bg-raised hover:text-neutral-100"
                              >
                                <Pencil size={13} />
                              </button>
                              <button
                                type="button"
                                onClick={() => setPendingConfirm({ kind: "deleteJob", job })}
                                aria-label={t("scheduler.deleteTask")}
                                title={t("scheduler.deleteTask")}
                                className="rounded-md p-1.5 text-weak transition-colors hover:bg-danger/15 hover:text-danger"
                              >
                                <Trash2 size={13} />
                              </button>
                            </div>
                          </article>
                        );
                      })
                    )}
                  </div>

                  {/* Right Inspector Drawer for Selected Job */}
                  {inspectedJob && (
                    <SchedulerJobInspector
                      job={inspectedJob}
                      runs={inspectedRuns}
                      en={en}
                      formatTs={formatTs}
                      onHandoffToAgent={handoffRunToAgent}
                      onClose={() => setInspectedJobId(null)}
                    />
                  )}
                </div>
              </div>
            )
          ) : tab === "trends" ? (
            <SchedulerTrendsTab jobs={jobs} />
          ) : tab === "runs" ? (
            <SchedulerRunsTab
              runs={runs}
              en={en}
              expandedRunId={expandedRunId}
              onToggleExpand={(id) => setExpandedRunId((prev) => (prev === id ? null : id))}
              onHandoffToAgent={handoffRunToAgent}
              onRequestClear={() => setPendingConfirm({ kind: "clearRuns" })}
              formatTs={formatTs}
            />
          ) : (
            <SchedulerWebhooksTab
              webhooks={webhooks}
              en={en}
              onReload={reload}
              onUpdateWebhooks={setWebhooks}
              onRequestDelete={(webhook) => setPendingConfirm({ kind: "deleteWebhook", webhook })}
            />
          )}
        </div>
      </div>

      {(creating || editing) && (
        <ScheduleJobDialog
          key={editing?.id ?? (prefill ? `prefill-${prefill.name ?? "new"}` : "new")}
          initial={editing}
          prefill={prefill}
          hosts={hosts}
          kubeContexts={kubeContexts}
          webhooks={webhooks}
          saving={saving}
          onSave={handleSaveJob}
          onClose={() => {
            setCreating(false);
            setEditing(null);
            setPrefill(null);
          }}
        />
      )}

      {templateModalOpen && (
        <SchedulerTemplateModal
          jobs={jobs}
          onImported={reload}
          onApplyPreset={(preset) => {
            setTemplateModalOpen(false);
            setEditing(null);
            setPrefill(preset);
            setCreating(true);
          }}
          onClose={() => setTemplateModalOpen(false)}
        />
      )}

      {pendingConfirm && (
        <ConfirmDialog
          title={
            pendingConfirm.kind === "deleteJob"
              ? t("scheduler.deleteScheduledTask")
              : pendingConfirm.kind === "deleteWebhook"
                ? t("scheduler.deleteWebhookChannel")
                : t("scheduler.clearExecutionHistory")
          }
          message={
            pendingConfirm.kind === "deleteJob"
              ? t("scheduler.deleteThisCannotBeUndone", { name: pendingConfirm.job.name })
              : pendingConfirm.kind === "deleteWebhook"
                ? t("scheduler.deleteWebhookChannelAndIts", { name: pendingConfirm.webhook.name })
                : t("scheduler.removeAllRecordedInspectionRuns", { count: runs.length })
          }
          confirmLabel={
            pendingConfirm.kind === "clearRuns" ? t("scheduler.clearHistory") : t("common.delete2")
          }
          cancelLabel={t("common.cancel")}
          onCancel={() => setPendingConfirm(null)}
          onConfirm={() => {
            const action = pendingConfirm;
            setPendingConfirm(null);
            if (action.kind === "deleteJob") void handleDeleteJob(action.job);
            else if (action.kind === "deleteWebhook") void handleDeleteWebhook(action.webhook);
            else void handleClearRuns();
          }}
        />
      )}
    </section>
  );
}
