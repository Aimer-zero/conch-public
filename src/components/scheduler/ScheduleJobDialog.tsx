import { useEffect, useMemo, useRef, useState } from "react";
import { ChevronLeft, ChevronRight, ShieldCheck, X } from "lucide-react";
import { ScheduleTimeBuilder } from "./ScheduleTimeBuilder";
import { SchedulePreviewRail } from "./SchedulePreviewRail";
import { ScheduleNotifyTab } from "./ScheduleNotifyTab";
import { ScheduleScopeTab } from "./ScheduleScopeTab";
import { useDialog } from "../../lib/useDialog";
import { previewScheduleLocal, type LocalSchedulePreview } from "../../lib/cronSchedule";
import { resolveInitialTargetScope, type TargetScopeMode } from "../../lib/schedulerScope";
import { schedulerV2Ipc } from "../../lib/schedulerV2Ipc";
import { ipc } from "../../lib/ipc";
import type {
  ScheduleActionKind,
  ScheduleKind,
  ScheduleNotifyPolicy,
  ScheduleTargetKind,
  ScheduledJob,
  ScheduledJobInput,
  WebhookChannel,
} from "../../lib/ipc";
import type { Host, StructuredRunbook } from "../../lib/types";
import { useI18n } from "../../lib/i18n";

export interface ScheduleJobPrefill {
  name?: string;
  actionKind?: ScheduleActionKind;
  targetKind?: ScheduleTargetKind;
  targetIds?: string[];
  checkIds?: string[];
  scheduleKind?: ScheduleKind;
  scheduleExpr?: string;
}

interface Props {
  initial?: ScheduledJob | null;
  prefill?: ScheduleJobPrefill | null;
  hosts: Host[];
  kubeContexts: string[];
  webhooks: WebhookChannel[];
  saving: boolean;
  onSave: (input: ScheduledJobInput) => Promise<void>;
  onClose: () => void;
}

type ModalTab = "schedule" | "scope" | "notify";

const fieldCls =
  "conch-input-glass h-8 w-full rounded-md px-2.5 text-xs text-neutral-100 placeholder:text-weak/75 disabled:opacity-50";

function parseClampedInt(raw: string, fallback: number, min: number, max: number): number {
  const n = Number.parseInt(raw.trim(), 10);
  if (!Number.isFinite(n)) return fallback;
  return Math.max(min, Math.min(max, n));
}

export function ScheduleJobDialog({
  initial,
  prefill,
  hosts,
  kubeContexts,
  webhooks,
  saving,
  onSave,
  onClose,
}: Props) {
  const { t, en } = useI18n();
  const payload = initial?.actionPayload ?? {};

  const validHostIdSet = new Set(hosts.map((h) => String(h.id)));
  const validCtxSet = new Set(kubeContexts);
  const validWhSet = new Set(webhooks.map((w) => w.id));

  const initAction: ScheduleActionKind = initial?.actionKind ?? prefill?.actionKind ?? "batch_checks";
  const initTarget: ScheduleTargetKind =
    initial?.targetKind ??
    prefill?.targetKind ??
    (initAction === "kube_health" ? "kube_contexts" : "ssh_hosts");
  const rawInitTargets = initial?.targetIds ?? prefill?.targetIds ?? [];
  const resolvedInitScope = resolveInitialTargetScope({
    targetKind: initTarget,
    rawTargetIds: rawInitTargets,
    availableIds: initTarget === "kube_contexts" ? validCtxSet : validHostIdSet,
    actionPayload: initial?.actionPayload,
    isPrefill: Boolean(prefill && !initial),
  });

  const [activeTab, setActiveTab] = useState<ModalTab>(
    resolvedInitScope.mode === "missing" ? "scope" : "schedule",
  );
  const [name, setName] = useState(initial?.name ?? prefill?.name ?? "");
  const [scheduleKind, setScheduleKind] = useState<ScheduleKind>(
    initial?.scheduleKind ?? prefill?.scheduleKind ?? "interval",
  );
  const [scheduleExpr, setScheduleExpr] = useState(initial?.scheduleExpr ?? prefill?.scheduleExpr ?? "1800");
  const [catchUpOnWake, setCatchUpOnWake] = useState(initial?.catchUpOnWake ?? true);
  const [actionKind, setActionKind] = useState<ScheduleActionKind>(initAction);
  const [targetKind, setTargetKind] = useState<ScheduleTargetKind>(initTarget);
  const [targetScopeMode, setTargetScopeMode] = useState<TargetScopeMode>(resolvedInitScope.mode);
  const [missingTargetIds, setMissingTargetIds] = useState<string[]>(resolvedInitScope.missingIds);
  const [targetIds, setTargetIds] = useState<string[]>(resolvedInitScope.validIds);
  const savedScopeByKindRef = useRef<
    Partial<Record<ScheduleTargetKind, { mode: TargetScopeMode; targetIds: string[]; missingIds: string[] }>>
  >(
    initTarget !== "local"
      ? {
          [initTarget]: {
            mode: resolvedInitScope.mode,
            targetIds: resolvedInitScope.validIds,
            missingIds: resolvedInitScope.missingIds,
          },
        }
      : {},
  );
  const [checkIds, setCheckIds] = useState<string[]>(
    Array.isArray(payload.checkIds)
      ? (payload.checkIds as string[])
      : prefill?.checkIds?.length
        ? prefill.checkIds
        : ["load", "disk", "memory"],
  );
  const [diskWarnDraft, setDiskWarnDraft] = useState(String(payload.diskWarnPct ?? 85));
  const [memWarnDraft, setMemWarnDraft] = useState(String(payload.memWarnPct ?? 90));
  const [kubeNamespace, setKubeNamespace] = useState(String(payload.namespace ?? ""));
  const [scoreThresholdDraft, setScoreThresholdDraft] = useState(String(payload.scoreThreshold ?? 85));
  const [command, setCommand] = useState(String(payload.command ?? "df -h"));
  const [expectContains, setExpectContains] = useState(String(payload.expectContains ?? ""));
  const [forbidContains, setForbidContains] = useState(String(payload.forbidContains ?? ""));
  const [runbookId, setRunbookId] = useState(String(payload.runbookId ?? ""));
  const [runbooks, setRunbooks] = useState<StructuredRunbook[]>([]);
  const [opsGroup, setOpsGroup] = useState(String(payload.group ?? ""));
  const [opsService, setOpsService] = useState(String(payload.service ?? ""));
  const [opsEnv, setOpsEnv] = useState(String(payload.env ?? ""));
  const [opsSymptom, setOpsSymptom] = useState(String(payload.symptom ?? ""));
  const [notifyPolicy, setNotifyPolicy] = useState<ScheduleNotifyPolicy>(
    initial?.notifyPolicy ?? "on_anomaly",
  );
  const [aiSummary, setAiSummary] = useState(initial?.aiSummary ?? false);
  const [consecutiveThresholdDraft, setConsecutiveThresholdDraft] = useState(
    String(initial?.consecutiveThreshold ?? 1),
  );
  const [cooldownMinsDraft, setCooldownMinsDraft] = useState(
    String(Math.round((initial?.cooldownSecs ?? 0) / 60)),
  );
  const [notifyOnRecovery, setNotifyOnRecovery] = useState(initial?.notifyOnRecovery ?? false);
  const [quietHoursStart, setQuietHoursStart] = useState(initial?.quietHoursStart ?? "");
  const [quietHoursEnd, setQuietHoursEnd] = useState(initial?.quietHoursEnd ?? "");
  const [onDemandSsh, setOnDemandSsh] = useState(
    typeof payload.onDemandSsh === "boolean" ? payload.onDemandSsh : true,
  );
  const [webhookIds, setWebhookIds] = useState<string[]>(
    (initial?.webhookIds ?? []).filter((id) => validWhSet.has(id)),
  );
  const [error, setError] = useState<string | null>(null);
  const [backendPreview, setBackendPreview] = useState<LocalSchedulePreview | null>(null);
  const dialogRef = useDialog(onClose, saving);

  // Instant 0ms local preview + authoritative Rust cron engine reconciliation when available
  const localPreview = useMemo(
    () => previewScheduleLocal(scheduleKind, scheduleExpr, 5, en),
    [scheduleKind, scheduleExpr, en],
  );

  useEffect(() => {
    setBackendPreview(null);
    if (typeof schedulerV2Ipc.schedulerPreviewSchedule !== "function") return;
    let alive = true;
    const timer = setTimeout(() => {
      void schedulerV2Ipc
        .schedulerPreviewSchedule(scheduleKind, scheduleExpr, 5)
        .then((res) => {
          if (!alive || !res || typeof res.valid !== "boolean") return;
          setBackendPreview({
            valid: res.valid,
            error: res.error,
            fieldError: localPreview.fieldError,
            normalizedExpr: res.normalizedExpr,
            timezone: res.timezone || localPreview.timezone,
            nextRuns: Array.isArray(res.nextRuns) ? res.nextRuns : [],
          });
        })
        .catch(() => {});
    }, 120);
    return () => {
      alive = false;
      clearTimeout(timer);
    };
  }, [scheduleKind, scheduleExpr, localPreview.fieldError, localPreview.timezone]);

  const effectivePreview = backendPreview ?? localPreview;

  useEffect(() => {
    if (actionKind !== "runbook" || typeof ipc.runbookList !== "function") return;
    let alive = true;
    void ipc
      .runbookList()
      .then((list) => {
        if (!alive || !Array.isArray(list)) return;
        setRunbooks(list);
        if (!runbookId && list.length > 0) setRunbookId(list[0].id);
      })
      .catch(() => {});
    return () => {
      alive = false;
    };
  }, [actionKind, runbookId]);

  const saveScopeDraft = (
    kind: ScheduleTargetKind,
    mode: TargetScopeMode,
    ids: string[],
    missing: string[],
  ) => {
    if (kind === "local") return;
    savedScopeByKindRef.current[kind] = {
      mode,
      targetIds: [...ids],
      missingIds: [...missing],
    };
  };

  const restoreOrInitScopeForKind = (nextKind: ScheduleTargetKind) => {
    if (nextKind === "local") {
      setTargetIds([]);
      setMissingTargetIds([]);
      setTargetScopeMode("all_active");
      return;
    }
    const saved = savedScopeByKindRef.current[nextKind];
    if (saved) {
      setTargetScopeMode(saved.mode);
      setTargetIds([...saved.targetIds]);
      setMissingTargetIds([...saved.missingIds]);
    } else {
      setTargetIds([]);
      setMissingTargetIds([]);
      setTargetScopeMode("all_active");
    }
  };

  const switchAction = (next: ScheduleActionKind) => {
    saveScopeDraft(targetKind, targetScopeMode, targetIds, missingTargetIds);
    setActionKind(next);
    setError(null);
    const nextKind: ScheduleTargetKind =
      next === "kube_health"
        ? "kube_contexts"
        : next === "batch_checks" || next === "ops_system_triage"
          ? "ssh_hosts"
          : targetKind === "kube_contexts"
            ? "ssh_hosts"
            : targetKind;
    if (nextKind !== targetKind) {
      setTargetKind(nextKind);
      restoreOrInitScopeForKind(nextKind);
    }
  };

  const switchReadonlyTarget = (next: ScheduleTargetKind) => {
    saveScopeDraft(targetKind, targetScopeMode, targetIds, missingTargetIds);
    setTargetKind(next);
    setError(null);
    restoreOrInitScopeForKind(next);
  };

  const handleTargetScopeModeChange = (nextMode: TargetScopeMode) => {
    setTargetScopeMode(nextMode);
    setError(null);
    if (nextMode === "all_active") {
      setTargetIds([]);
      setMissingTargetIds([]);
      saveScopeDraft(targetKind, "all_active", [], []);
    } else {
      saveScopeDraft(targetKind, nextMode, targetIds, missingTargetIds);
    }
  };

  const handleTargetIdsChange = (nextIds: string[]) => {
    setTargetIds(nextIds);
    setError(null);
    if (nextIds.length > 0) {
      setTargetScopeMode("specific");
      setMissingTargetIds([]);
      saveScopeDraft(targetKind, "specific", nextIds, []);
    } else if (targetScopeMode === "specific") {
      setTargetScopeMode("specific");
      saveScopeDraft(targetKind, "specific", [], missingTargetIds);
    } else {
      saveScopeDraft(targetKind, targetScopeMode, [], missingTargetIds);
    }
  };

  const toggleItem = (list: string[], id: string, setter: (v: string[]) => void) => {
    setter(list.includes(id) ? list.filter((x) => x !== id) : [...list, id]);
  };

  const handleSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    setError(null);
    if (!name.trim()) {
      setActiveTab("schedule");
      setError(t("scheduler.jobNameIsRequired"));
      return;
    }
    if (!effectivePreview.valid) {
      setActiveTab("schedule");
      setError(effectivePreview.error ?? t("scheduler.invalidSchedule"));
      return;
    }
    if (actionKind === "readonly_command" && !command.trim()) {
      setActiveTab("scope");
      setError(t("scheduler.readOnlyCommandIsRequired"));
      return;
    }
    if (actionKind === "runbook" && !runbookId.trim()) {
      setActiveTab("scope");
      setError(t("scheduler.pleaseSelectARunbookTo"));
      return;
    }
    if (targetKind !== "local" && actionKind !== "ops_system_triage") {
      if (targetScopeMode === "missing") {
        setActiveTab("scope");
        setError(t("scheduler.scopeMissingSaveError"));
        return;
      }
      if (targetScopeMode === "specific" && targetIds.length === 0) {
        setActiveTab("scope");
        setError(t("scheduler.scopeSpecificEmptyError"));
        return;
      }
    }

    const diskWarnPct = parseClampedInt(diskWarnDraft, 85, 10, 99);
    const memWarnPct = parseClampedInt(memWarnDraft, 90, 10, 99);
    const scoreThreshold = parseClampedInt(scoreThresholdDraft, 85, 1, 100);
    const consecutiveThreshold = parseClampedInt(consecutiveThresholdDraft, 1, 1, 20);
    const cooldownSecs = parseClampedInt(cooldownMinsDraft, 0, 0, 10080) * 60;
    const qStart = quietHoursStart.trim();
    const qEnd = quietHoursEnd.trim();
    const hhmm = /^([01]\d|2[0-3]):[0-5]\d$/;
    if ((qStart && !qEnd) || (!qStart && qEnd)) {
      setActiveTab("notify");
      setError(t("scheduler.pleaseProvideBothQuietHours"));
      return;
    }
    if (qStart && (!hhmm.test(qStart) || !hhmm.test(qEnd))) {
      setActiveTab("notify");
      setError(t("scheduler.quietHoursMustBeIn"));
      return;
    }

    const effectiveTargetIds = targetKind === "local" || targetScopeMode === "all_active" ? [] : targetIds;
    const effectiveOnDemandSsh = effectiveTargetIds.length > 0 && onDemandSsh;
    const persistedScopeFields =
      targetKind === "local" || actionKind === "ops_system_triage"
        ? {}
        : {
            targetScopeMode: effectiveTargetIds.length > 0 ? "specific" : "all_active",
            targetScopeInvalidated: false,
          };

    const actionPayload: Record<string, unknown> =
      actionKind === "batch_checks"
        ? {
            checkIds: checkIds.length ? checkIds : ["load", "disk"],
            diskWarnPct,
            memWarnPct,
            onDemandSsh: effectiveOnDemandSsh,
            ...persistedScopeFields,
          }
        : actionKind === "kube_health"
          ? { namespace: kubeNamespace.trim(), scoreThreshold, ...persistedScopeFields }
          : actionKind === "runbook"
            ? {
                runbookId: runbookId.trim(),
                ...(targetKind === "ssh_hosts" ? { onDemandSsh: effectiveOnDemandSsh } : {}),
                ...persistedScopeFields,
              }
            : actionKind === "ops_system_triage"
              ? {
                  ...(opsGroup.trim() ? { group: opsGroup.trim() } : {}),
                  ...(opsService.trim() ? { service: opsService.trim() } : {}),
                  ...(opsEnv.trim() ? { env: opsEnv.trim() } : {}),
                  ...(opsSymptom.trim() ? { symptom: opsSymptom.trim() } : {}),
                  includeUnconfirmedTopology: true,
                }
              : {
                  command: command.trim(),
                  ...(targetKind === "ssh_hosts" ? { onDemandSsh: effectiveOnDemandSsh } : {}),
                  ...(expectContains.trim() ? { expectContains: expectContains.trim() } : {}),
                  ...(forbidContains.trim() ? { forbidContains: forbidContains.trim() } : {}),
                  ...persistedScopeFields,
                };

    try {
      await onSave({
        ...(initial?.id ? { id: initial.id } : {}),
        name: name.trim(),
        enabled: initial?.enabled ?? true,
        scheduleKind,
        scheduleExpr: scheduleExpr.trim(),
        catchUpOnWake,
        targetKind,
        targetIds: effectiveTargetIds,
        actionKind,
        actionPayload,
        notifyPolicy,
        aiSummary,
        webhookIds,
        consecutiveThreshold,
        cooldownSecs,
        notifyOnRecovery,
        quietHoursStart: qStart || null,
        quietHoursEnd: qEnd || null,
      });
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    }
  };

  function checkCountLabel() {
    if (en) return targetIds.length ? `${targetIds.length} · ${checkIds.length}` : String(checkIds.length);
    return `${targetIds.length > 0 ? `${targetIds.length}台·` : ""}${checkIds.length}项`;
  }
  const tabItems: { id: ModalTab; step: string; zh: string; en: string; badge?: string }[] = [
    {
      id: "schedule",
      step: "1",
      zh: "时间与类型",
      en: "Schedule & Type",
      badge: effectivePreview.valid ? undefined : "!",
    },
    {
      id: "scope",
      step: "2",
      zh: "目标与内容",
      en: "Targets & Checks",
      badge:
        targetScopeMode === "missing"
          ? "!"
          : actionKind === "batch_checks"
            ? checkCountLabel()
            : targetIds.length > 0
              ? `${targetIds.length}`
              : undefined,
    },
    {
      id: "notify",
      step: "3",
      zh: "通知与降噪",
      en: "Alerts & Noise",
      badge: webhookIds.length > 0 ? `${webhookIds.length}` : undefined,
    },
  ];

  const inspectionTypes: {
    id: ScheduleActionKind;
    zh: string;
    en: string;
    subZh: string;
    subEn: string;
  }[] = [
    {
      id: "batch_checks",
      zh: "SSH 主机批量巡检",
      en: "SSH Host Checks",
      subZh: "负载、磁盘、内存、Docker",
      subEn: "Load, disk, memory, Docker",
    },
    {
      id: "kube_health",
      zh: "K8s 集群健康体检",
      en: "K8s Health Audit",
      subZh: "节点、Pod 与健康评分",
      subEn: "Nodes, Pods & health score",
    },
    {
      id: "readonly_command",
      zh: "自定义只读命令",
      en: "Read-Only Command",
      subZh: "白名单校验与关键字断言",
      subEn: "Whitelisted shell assertions",
    },
    {
      id: "runbook",
      zh: "只读 DAG Runbook",
      en: "Read-Only Runbook",
      subZh: "按拓扑顺序跑多步骤剧本",
      subEn: "Multi-step DAG read-only checks",
    },
    {
      id: "ops_system_triage",
      zh: t("aiops.schedActionTitle"),
      en: t("aiops.schedActionTitle"),
      subZh: t("aiops.schedActionSub"),
      subEn: t("aiops.schedActionSub"),
    },
  ];

  const tabOrder: ModalTab[] = ["schedule", "scope", "notify"];
  const tabIndex = tabOrder.indexOf(activeTab);

  return (
    <div
      ref={dialogRef}
      role="dialog"
      aria-modal="true"
      aria-label={initial ? t("scheduler.editScheduledJob") : t("scheduler.newScheduledJob")}
      tabIndex={-1}
      onMouseDown={(e) => {
        if (e.target === e.currentTarget && !saving) onClose();
      }}
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/75 p-4 backdrop-blur-sm"
    >
      <form
        onSubmit={(e) => void handleSubmit(e)}
        className="conch-glass-modal relative flex max-h-[92vh] w-full max-w-4xl flex-col overflow-hidden rounded-xl"
      >
        {/* Top Header + Inline 3-Step Navigation */}
        <div className="relative flex shrink-0 items-center justify-between gap-2 border-b border-edge px-3 py-3 lg:px-5">
          <div className="min-w-0">
            <h2 className="text-[13.5px] font-semibold tracking-tight text-neutral-100">
              {initial ? t("scheduler.editScheduledTask") : t("scheduler.newScheduledTask")}
            </h2>
            <p className="mt-0.5 flex items-center gap-1 text-[10.5px] text-weak">
              <ShieldCheck size={11} className="shrink-0 text-neutral-400" aria-hidden="true" />
              <span>{t("scheduler.readOnlyRedactedAuditedLocally")}</span>
            </p>
          </div>

          {/* 3-Tab Step Switcher */}
          <div
            role="tablist"
            aria-label={t("scheduler.taskConfigurationSteps")}
            className="flex shrink-0 items-center gap-0.5 rounded-lg border border-edge bg-bg p-0.5"
          >
            {tabItems.map((tab) => {
              const active = activeTab === tab.id;
              return (
                <button
                  key={tab.id}
                  type="button"
                  role="tab"
                  aria-selected={active}
                  onClick={() => setActiveTab(tab.id)}
                  className={`inline-flex items-center gap-1 rounded-md px-1.5 py-1 text-[11px] transition-colors lg:gap-1.5 lg:px-2.5 ${
                    active
                      ? "bg-raised font-medium text-neutral-100"
                      : "text-weak hover:bg-white/[0.04] hover:text-neutral-200"
                  }`}
                >
                  <span
                    className={`inline-flex h-4 w-4 items-center justify-center rounded-full font-mono text-[10px] ${
                      tab.badge === "!"
                        ? "bg-danger/25 text-danger"
                        : active
                          ? "bg-white/[0.16] font-semibold text-neutral-100"
                          : "bg-white/[0.06] text-weak"
                    }`}
                  >
                    {tab.step}
                  </span>
                  <span>{en ? tab.en : tab.zh}</span>
                  {tab.badge && tab.badge !== "!" && (
                    <span className="rounded bg-white/[0.08] px-1 py-0.5 font-mono text-[9.5px] text-neutral-300">
                      {tab.badge}
                    </span>
                  )}
                </button>
              );
            })}
          </div>

          <button
            type="button"
            disabled={saving}
            onClick={onClose}
            aria-label={t("common.close")}
            className="shrink-0 rounded-md p-1.5 text-weak transition-colors hover:bg-white/[0.06] hover:text-neutral-100 disabled:opacity-40"
          >
            <X size={15} />
          </button>
        </div>

        {/* 2-Column Body: Spacious Zero-Scroll Editor Left + Live Preview Rail Right */}
        <div className="relative grid min-h-0 flex-1 grid-cols-1 grid-rows-[minmax(0,1fr)_auto] overflow-hidden lg:grid-cols-[minmax(0,1fr)_276px] lg:grid-rows-1">
          <div className="min-h-0 overflow-y-auto px-4 py-3 text-xs lg:px-5 lg:py-4">
            {/* TAB 1: Schedule & Type */}
            {activeTab === "schedule" && (
              <div className="grid min-w-0 gap-4 min-[690px]:max-lg:grid-cols-[minmax(0,2fr)_minmax(0,3fr)] min-[690px]:max-lg:gap-3">
                <div className="min-w-0 min-[690px]:max-lg:col-span-2">
                  <label
                    htmlFor="sched-job-name"
                    className="mb-1.5 block text-[11px] font-medium text-neutral-300"
                  >
                    {t("scheduler.taskName")}
                  </label>
                  <input
                    id="sched-job-name"
                    autoFocus
                    value={name}
                    onChange={(e) => setName(e.target.value)}
                    placeholder={t("scheduler.eGMorningProductionHealth")}
                    className={fieldCls}
                  />
                </div>

                <div className="min-w-0 space-y-1.5 min-[690px]:max-lg:row-span-2">
                  <span className="block text-[11px] font-medium text-neutral-300">
                    {t("scheduler.inspectionType")}
                  </span>
                  <div
                    className="divide-y divide-edge border-y border-edge"
                    role="radiogroup"
                    aria-label={t("scheduler.inspectionType")}
                  >
                    {inspectionTypes.map((type) => (
                      <label
                        key={type.id}
                        title={en ? type.subEn : type.subZh}
                        className="flex min-h-8 cursor-pointer items-center gap-2 px-1 py-1 text-xs hover:bg-panel"
                      >
                        <input
                          type="radio"
                          name="inspectionType"
                          value={type.id}
                          className="accent-accent"
                          checked={actionKind === type.id}
                          onChange={() => switchAction(type.id)}
                        />
                        <span className="text-neutral-100">{en ? type.en : type.zh}</span>
                      </label>
                    ))}
                  </div>
                </div>
                <div className="space-y-1.5">
                  <span className="block text-[11px] font-medium text-neutral-300">
                    {t("scheduler.executionSchedule")}
                  </span>
                  <ScheduleTimeBuilder
                    scheduleKind={scheduleKind}
                    scheduleExpr={scheduleExpr}
                    en={en}
                    fieldError={localPreview.fieldError}
                    errorText={effectivePreview.valid ? null : effectivePreview.error}
                    onChange={(k, expr) => {
                      setScheduleKind(k);
                      setScheduleExpr(expr);
                    }}
                  />
                </div>

                <label className="flex cursor-pointer items-center justify-between gap-3 rounded-lg border border-edge bg-panel px-3 py-2 text-[11px] text-neutral-300">
                  <span>{t("scheduler.coalesceMissedRunsAfterSleep")}</span>
                  <input
                    type="checkbox"
                    className="conch-switch shrink-0"
                    checked={catchUpOnWake}
                    onChange={(e) => setCatchUpOnWake(e.target.checked)}
                  />
                </label>
              </div>
            )}

            {/* TAB 2: Targets & Inspection Content */}
            {activeTab === "scope" && (
              <ScheduleScopeTab
                en={en}
                actionKind={actionKind}
                targetKind={targetKind}
                onTargetKindChange={switchReadonlyTarget}
                targetScopeMode={targetScopeMode}
                onTargetScopeModeChange={handleTargetScopeModeChange}
                missingTargetIds={missingTargetIds}
                hosts={hosts}
                kubeContexts={kubeContexts}
                targetIds={targetIds}
                onTargetIdsChange={handleTargetIdsChange}
                onDemandSsh={onDemandSsh}
                onDemandSshChange={setOnDemandSsh}
                checkIds={checkIds}
                onToggleCheck={(id) => toggleItem(checkIds, id, setCheckIds)}
                diskWarnDraft={diskWarnDraft}
                onDiskWarnChange={setDiskWarnDraft}
                memWarnDraft={memWarnDraft}
                onMemWarnChange={setMemWarnDraft}
                kubeNamespace={kubeNamespace}
                onKubeNamespaceChange={setKubeNamespace}
                scoreThresholdDraft={scoreThresholdDraft}
                onScoreThresholdChange={setScoreThresholdDraft}
                command={command}
                onCommandChange={setCommand}
                expectContains={expectContains}
                onExpectContainsChange={setExpectContains}
                forbidContains={forbidContains}
                onForbidContainsChange={setForbidContains}
                runbooks={runbooks}
                runbookId={runbookId}
                onRunbookIdChange={setRunbookId}
                opsGroup={opsGroup}
                onOpsGroupChange={setOpsGroup}
                opsService={opsService}
                onOpsServiceChange={setOpsService}
                opsEnv={opsEnv}
                onOpsEnvChange={setOpsEnv}
                opsSymptom={opsSymptom}
                onOpsSymptomChange={setOpsSymptom}
              />
            )}

            {/* TAB 3: Notifications & Alert Noise Control */}
            {activeTab === "notify" && (
              <ScheduleNotifyTab
                en={en}
                notifyPolicy={notifyPolicy}
                onNotifyPolicyChange={setNotifyPolicy}
                aiSummary={aiSummary}
                onAiSummaryChange={setAiSummary}
                consecutiveThresholdDraft={consecutiveThresholdDraft}
                onConsecutiveChange={setConsecutiveThresholdDraft}
                cooldownMinsDraft={cooldownMinsDraft}
                onCooldownChange={setCooldownMinsDraft}
                quietHoursStart={quietHoursStart}
                onQuietStartChange={setQuietHoursStart}
                quietHoursEnd={quietHoursEnd}
                onQuietEndChange={setQuietHoursEnd}
                notifyOnRecovery={notifyOnRecovery}
                onNotifyOnRecoveryChange={setNotifyOnRecovery}
                webhooks={webhooks}
                webhookIds={webhookIds}
                onToggleWebhook={(id) => toggleItem(webhookIds, id, setWebhookIds)}
              />
            )}

            {error && (
              <div className="mt-4">
                <p
                  role="alert"
                  className="rounded-lg border border-danger/35 bg-danger/10 px-3 py-2 text-xs text-danger"
                >
                  {error}
                </p>
              </div>
            )}
          </div>

          {/* 窄窗只显示摘要，完整预览按需展开，避免挤掉编辑表单。 */}
          <SchedulePreviewRail
            en={en}
            scheduleKind={scheduleKind}
            scheduleExpr={scheduleExpr}
            preview={effectivePreview}
            actionKind={actionKind}
            targetKind={targetKind}
            targetScopeMode={targetScopeMode}
            selectedTargetCount={targetIds.length}
            checkCount={checkIds.length}
            onDemandSsh={onDemandSsh}
            notifyPolicy={notifyPolicy}
            aiSummary={aiSummary}
            webhookCount={webhookIds.length}
            consecutiveThreshold={parseClampedInt(consecutiveThresholdDraft, 1, 1, 20)}
            cooldownMins={parseClampedInt(cooldownMinsDraft, 0, 0, 10080)}
            quietHoursLabel={
              quietHoursStart.trim() && quietHoursEnd.trim()
                ? `${quietHoursStart.trim()}–${quietHoursEnd.trim()}`
                : null
            }
          />
        </div>

        {/* Footer */}
        <div className="relative flex shrink-0 items-center justify-between gap-3 border-t border-edge bg-sidebar/80 px-5 py-3">
          <div className="flex items-center gap-2">
            {tabIndex > 0 && (
              <button
                type="button"
                onClick={() => setActiveTab(tabOrder[tabIndex - 1])}
                className="ui-btn ui-btn-secondary"
              >
                <ChevronLeft size={13} aria-hidden="true" />
                {t("scheduler.previous")}
              </button>
            )}
          </div>

          <div className="flex items-center gap-2">
            <button type="button" disabled={saving} onClick={onClose} className="ui-btn ui-btn-secondary">
              {t("common.cancel")}
            </button>
            <button
              type="submit"
              title={tabIndex < tabOrder.length - 1 ? t("scheduler.saveCurrent") : undefined}
              disabled={saving || !effectivePreview.valid}
              className={
                tabIndex === tabOrder.length - 1 ? "ui-btn ui-btn-primary" : "ui-btn ui-btn-secondary"
              }
            >
              {saving ? t("common.saving") : t("scheduler.saveTask")}
            </button>
            {tabIndex < tabOrder.length - 1 && (
              <button
                type="button"
                onClick={() => setActiveTab(tabOrder[tabIndex + 1])}
                className="ui-btn ui-btn-primary"
              >
                {t("scheduler.nextStep")}
                <ChevronRight size={13} aria-hidden="true" />
              </button>
            )}
          </div>
        </div>
      </form>
    </div>
  );
}
