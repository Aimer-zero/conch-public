import { useCallback, useEffect, useState } from "react";
import {
  AlertTriangle,
  Boxes,
  CheckCircle2,
  Copy,
  Download,
  HardDrive,
  Layers,
  Server,
  ShieldCheck,
  Terminal,
  Upload,
  X,
} from "lucide-react";
import type { ScheduledJob } from "../../lib/ipc";
import type { ScheduleJobPrefill } from "./ScheduleJobDialog";
import { describeSchedule } from "../../lib/cronSchedule";
import { exportTextFileWithFallback } from "../../lib/exportTextFile";
import { useDialog } from "../../lib/useDialog";
import { schedulerV2Ipc, type TemplateImportResult } from "../../lib/schedulerV2Ipc";
import { useI18n } from "../../lib/i18n";
import { useToastStore } from "../../stores/toast";

interface Props {
  jobs: ScheduledJob[];
  onImported: () => Promise<void> | void;
  onApplyPreset?: (prefill: ScheduleJobPrefill) => void;
  onClose: () => void;
}

type Mode = "export" | "import" | "presets";

const SCENARIO_PRESETS: Array<{
  id: string;
  zh: string;
  en: string;
  descZh: string;
  descEn: string;
  icon: typeof Server;
  prefill: ScheduleJobPrefill;
}> = [
  {
    id: "morning-prod",
    zh: "工作日早高峰主机体检",
    en: "Weekday Morning Host Health",
    descZh: "负载 / 磁盘 / 内存 / Docker 例行体检",
    descEn: "Load, disk, memory & Docker check",
    icon: Server,
    prefill: {
      name: "工作日早高峰主机体检",
      actionKind: "batch_checks",
      targetKind: "ssh_hosts",
      checkIds: ["load", "disk", "memory", "docker"],
      scheduleKind: "cron",
      scheduleExpr: "30 8 * * 1-5",
    },
  },
  {
    id: "disk-guard",
    zh: "磁盘防爆高频守卫",
    en: "Disk Capacity Guard",
    descZh: "高频巡检核心节点磁盘占用",
    descEn: "Frequent disk utilization guard",
    icon: HardDrive,
    prefill: {
      name: "磁盘空间防爆守卫",
      actionKind: "batch_checks",
      targetKind: "ssh_hosts",
      checkIds: ["disk"],
      scheduleKind: "cron",
      scheduleExpr: "*/30 * * * *",
    },
  },
  {
    id: "kube-health",
    zh: "K8s 集群 15 分钟健康巡检",
    en: "K8s 15-Min Health Audit",
    descZh: "只读节点 / Pod 健康评分巡检",
    descEn: "Read-only K8s node & Pod health audit",
    icon: Boxes,
    prefill: {
      name: "K8s 集群健康巡检",
      actionKind: "kube_health",
      targetKind: "kube_contexts",
      scheduleKind: "cron",
      scheduleExpr: "*/15 * * * *",
    },
  },
  {
    id: "nightly-snapshot",
    zh: "每日凌晨系统基线巡检",
    en: "Nightly Baseline Snapshot",
    descZh: "记录全量资源基线用于 7 天趋势对比",
    descEn: "Daily baseline snapshot for 7-day trends",
    icon: Terminal,
    prefill: {
      name: "每日凌晨系统基线巡检",
      actionKind: "batch_checks",
      targetKind: "ssh_hosts",
      checkIds: ["load", "disk", "memory", "docker", "system"],
      scheduleKind: "cron",
      scheduleExpr: "0 2 * * *",
    },
  },
];

export function SchedulerTemplateModal({ jobs, onImported, onApplyPreset, onClose }: Props) {
  const { t, en } = useI18n();
  const push = useToastStore((s) => s.push);

  const [mode, setMode] = useState<Mode>("export");
  const [selectedIds, setSelectedIds] = useState<string[]>([]);
  const [exportedJson, setExportedJson] = useState("");
  const [exporting, setExporting] = useState(false);

  const [importText, setImportText] = useState("");
  const [preview, setPreview] = useState<TemplateImportResult | null>(null);
  const [importError, setImportError] = useState<string | null>(null);
  const [importing, setImporting] = useState(false);

  const runExport = useCallback(
    async (ids: string[]) => {
      setExporting(true);
      try {
        const json = await schedulerV2Ipc.schedulerTemplatesExport(ids.length > 0 ? ids : undefined);
        setExportedJson(json);
      } catch (e) {
        push("error", String(e));
      } finally {
        setExporting(false);
      }
    },
    [push],
  );

  useEffect(() => {
    if (mode === "export") {
      void runExport(selectedIds);
    }
  }, [mode, runExport, selectedIds]);

  const dialogRef = useDialog(onClose, importing);

  const toggleJobSelection = (id: string) => {
    setSelectedIds((prev) => (prev.includes(id) ? prev.filter((x) => x !== id) : [...prev, id]));
  };

  const handleCopy = async () => {
    if (!exportedJson) return;
    try {
      await navigator.clipboard.writeText(exportedJson);
      push("success", t("scheduler.templateJsonCopiedToClipboard"));
    } catch {
      push("error", t("scheduler.clipboardCopyUnavailable"));
    }
  };

  const handleDownload = async () => {
    if (!exportedJson) return;
    const res = await exportTextFileWithFallback(
      "conch-scheduler-templates.json",
      exportedJson,
      "application/json;charset=utf-8",
    );
    if (res.status === "saved") {
      push("success", t("scheduler.savedTo", { path: res.path }));
    } else if (res.status === "cancelled") {
      return;
    } else if (res.downloaded || res.copied) {
      push(
        "success",
        en
          ? res.downloaded && res.copied
            ? "Triggered browser download and copied template JSON to clipboard"
            : res.copied
              ? "Copied template JSON to clipboard"
              : "Triggered browser download for template JSON"
          : res.downloaded && res.copied
            ? "已触发浏览器下载并复制模板 JSON 到剪贴板"
            : res.copied
              ? "已复制模板 JSON 到剪贴板"
              : "已触发浏览器下载巡检模板 JSON",
      );
    } else {
      push("error", t("scheduler.failedToExportTemplateJson"));
    }
  };

  const handleFileChange = (e: React.ChangeEvent<HTMLInputElement>) => {
    const file = e.target.files?.[0];
    e.target.value = "";
    if (!file) return;
    const reader = new FileReader();
    reader.onload = () => {
      const text = typeof reader.result === "string" ? reader.result : "";
      setImportText(text);
      setPreview(null);
      setImportError(null);
    };
    reader.readAsText(file);
  };

  const handlePreviewImport = async () => {
    setImportError(null);
    setPreview(null);
    if (!importText.trim()) {
      setImportError(t("scheduler.pasteOrLoadATemplate"));
      return;
    }
    setImporting(true);
    try {
      const res = await schedulerV2Ipc.schedulerTemplatesImport(importText, false);
      setPreview(res);
    } catch (err) {
      setImportError(err instanceof Error ? err.message : String(err));
    } finally {
      setImporting(false);
    }
  };

  const handleConfirmImport = async () => {
    if (!preview) return;
    setImportError(null);
    setImporting(true);
    try {
      const res = await schedulerV2Ipc.schedulerTemplatesImport(importText, true);
      push("success", t("scheduler.importedScheduledTemplateS", { importedCount: res.importedCount }));
      await onImported();
      onClose();
    } catch (err) {
      setImportError(err instanceof Error ? err.message : String(err));
    } finally {
      setImporting(false);
    }
  };

  return (
    <div
      ref={dialogRef}
      role="dialog"
      aria-modal="true"
      aria-label={t("scheduler.schedulerTemplatesExportImport")}
      tabIndex={-1}
      onMouseDown={(e) => {
        if (e.target === e.currentTarget && !importing) onClose();
      }}
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/70 p-4 backdrop-blur-sm"
    >
      <div className="conch-glass-modal flex max-h-[86vh] w-full max-w-2xl flex-col overflow-hidden rounded-xl">
        <div className="flex items-center justify-between border-b border-edge px-5 py-3.5">
          <div className="min-w-0">
            <h2 className="text-[13.5px] font-semibold tracking-tight text-neutral-100">
              {t("scheduler.credentialFreeInspectionTemplates")}
            </h2>
            <p className="mt-0.5 flex items-center gap-1.5 text-[11px] text-weak">
              <ShieldCheck size={12} className="shrink-0 text-ok" aria-hidden="true" />
              {t("scheduler.neverContainsPasswordsPrivateKeys")}
            </p>
          </div>
          <button
            type="button"
            disabled={importing}
            onClick={onClose}
            aria-label={t("common.close")}
            className="rounded-md p-1.5 text-weak transition-colors hover:bg-white/[0.06] hover:text-neutral-100 disabled:opacity-40"
          >
            <X size={15} />
          </button>
        </div>

        <div className="flex shrink-0 items-center border-b border-edge bg-sidebar/60 px-5 py-2 text-xs">
          <div className="inline-flex items-center gap-0.5 rounded-lg border border-edge bg-bg p-0.5">
            <button
              type="button"
              onClick={() => setMode("export")}
              aria-pressed={mode === "export"}
              className={`inline-flex items-center gap-1.5 rounded-md px-2.5 py-1 transition-colors ${
                mode === "export"
                  ? "bg-raised font-medium text-neutral-100"
                  : "text-weak hover:text-neutral-200"
              }`}
            >
              <Download size={12} />
              {t("scheduler.exportJson")}
            </button>
            <button
              type="button"
              onClick={() => setMode("import")}
              aria-pressed={mode === "import"}
              className={`inline-flex items-center gap-1.5 rounded-md px-2.5 py-1 transition-colors ${
                mode === "import"
                  ? "bg-raised font-medium text-neutral-100"
                  : "text-weak hover:text-neutral-200"
              }`}
            >
              <Upload size={12} />
              {t("scheduler.importJson")}
            </button>
            {onApplyPreset && (
              <button
                type="button"
                onClick={() => setMode("presets")}
                aria-pressed={mode === "presets"}
                className={`inline-flex items-center gap-1.5 rounded-md px-2.5 py-1 transition-colors ${
                  mode === "presets"
                    ? "bg-raised font-medium text-neutral-100"
                    : "text-weak hover:text-neutral-200"
                }`}
              >
                <Layers size={12} aria-hidden="true" />
                {t("scheduler.scenarioPresets")}
              </button>
            )}
          </div>
        </div>

        <div className="min-h-0 flex-1 space-y-4 overflow-y-auto px-5 py-4 text-xs">
          {mode === "presets" ? (
            <div className="grid gap-3 sm:grid-cols-2">
              {SCENARIO_PRESETS.map((preset) => {
                const Icon = preset.icon;
                return (
                  <div
                    key={preset.id}
                    className="flex flex-col justify-between gap-3 rounded-lg border border-edge bg-panel p-3.5"
                  >
                    <div className="space-y-2">
                      <div className="flex items-center gap-2">
                        <Icon size={14} className="shrink-0 text-neutral-400" aria-hidden="true" />
                        <span className="text-[12.5px] font-semibold text-neutral-100">
                          {en ? preset.en : preset.zh}
                        </span>
                      </div>
                      <p className="text-[11px] leading-5 text-weak">{en ? preset.descEn : preset.descZh}</p>
                      <div className="flex flex-wrap items-center gap-1.5 text-[10.5px]">
                        <span className="rounded bg-raised px-2 py-0.5 text-neutral-200">
                          {describeSchedule(
                            preset.prefill.scheduleKind ?? "cron",
                            preset.prefill.scheduleExpr ?? "0 8 * * *",
                            en,
                          )}
                        </span>
                        <code className="rounded bg-bg px-1.5 py-0.5 font-mono text-[10px] text-weak">
                          {preset.prefill.scheduleExpr}
                        </code>
                      </div>
                    </div>
                    <button
                      type="button"
                      onClick={() => onApplyPreset?.(preset.prefill)}
                      className="w-full rounded-md bg-neutral-100 px-3 py-1.5 text-xs font-medium text-bg transition-colors hover:bg-white"
                    >
                      {t("scheduler.useTemplate")}
                    </button>
                  </div>
                );
              })}
            </div>
          ) : mode === "export" ? (
            <>
              {jobs.length > 0 && (
                <div>
                  <div className="mb-1.5 text-weak">{t("scheduler.selectTasksToExportEmpty")}</div>
                  <div className="flex flex-wrap gap-1.5">
                    {jobs.map((job) => {
                      const active = selectedIds.includes(job.id);
                      return (
                        <button
                          key={job.id}
                          type="button"
                          onClick={() => toggleJobSelection(job.id)}
                          className={`rounded-md border px-2 py-1 text-[11px] transition-colors ${
                            active
                              ? "border-white/[0.24] bg-raised text-neutral-100"
                              : "border-edge bg-bg text-weak hover:text-neutral-200"
                          }`}
                        >
                          {job.name}
                        </button>
                      );
                    })}
                  </div>
                </div>
              )}

              <div>
                <div className="mb-1.5 flex items-center justify-between text-weak">
                  <span>{t("scheduler.exportedJsonPreview")}</span>
                  {exporting && <span>{t("common.generating")}</span>}
                </div>
                <textarea
                  readOnly
                  rows={12}
                  value={exportedJson}
                  aria-label={t("scheduler.exportedTemplateJson")}
                  className="w-full rounded-md border border-edge bg-bg p-3 font-mono text-[11px] text-neutral-200"
                />
              </div>

              <div className="flex items-center justify-end gap-2">
                <button
                  type="button"
                  disabled={!exportedJson || exporting}
                  onClick={() => void handleCopy()}
                  className="inline-flex items-center gap-1.5 rounded-md border border-edge bg-panel px-3 py-1.5 text-xs text-neutral-200 transition-colors hover:bg-raised disabled:opacity-50"
                >
                  <Copy size={12} />
                  {t("scheduler.copyJson")}
                </button>
                <button
                  type="button"
                  disabled={!exportedJson || exporting}
                  onClick={() => void handleDownload()}
                  className="inline-flex items-center gap-1.5 rounded-md bg-neutral-100 px-3.5 py-1.5 text-xs font-medium text-bg transition-colors hover:bg-white disabled:opacity-50"
                >
                  <Download size={12} />
                  {t("scheduler.downloadJson")}
                </button>
              </div>
            </>
          ) : (
            <>
              <div className="flex flex-wrap items-center justify-between gap-2">
                <label htmlFor="sched-template-import-input" className="text-weak">
                  {t("scheduler.pasteTemplateJsonOrChoose")}
                </label>
                <label className="inline-flex cursor-pointer items-center gap-1.5 rounded-md border border-edge bg-panel px-2.5 py-1 text-[11px] text-neutral-200 transition-colors hover:bg-raised">
                  <Upload size={12} />
                  {t("scheduler.loadJsonFile")}
                  <input
                    type="file"
                    accept=".json,application/json"
                    onChange={handleFileChange}
                    className="hidden"
                  />
                </label>
              </div>

              <textarea
                id="sched-template-import-input"
                rows={8}
                value={importText}
                onChange={(e) => {
                  setImportText(e.target.value);
                  setPreview(null);
                  setImportError(null);
                }}
                placeholder='{"format":"conch-scheduler-templates","version":1,"jobs":[...]}'
                className="w-full rounded-md border border-edge bg-bg p-3 font-mono text-[11px] text-neutral-200 placeholder:text-weak"
              />

              {importError && (
                <p
                  role="alert"
                  className="rounded-md border border-danger/35 bg-danger/10 px-3 py-2 text-xs text-danger"
                >
                  {importError}
                </p>
              )}

              {preview && (
                <div className="space-y-3 rounded-lg border border-edge bg-bg/70 p-3.5">
                  <div className="flex items-center gap-2 text-xs font-medium text-ok">
                    <CheckCircle2 size={14} />
                    {t("scheduler.validatedTaskTemplateSReady", { count: preview.jobs.length })}
                  </div>

                  {preview.warnings.length > 0 && (
                    <div className="space-y-1 rounded-md border border-warn/40 bg-warn/10 p-2.5 text-[11px] text-warn">
                      <div className="flex items-center gap-1 font-medium">
                        <AlertTriangle size={12} />
                        {t("scheduler.unmatchedTargetWarnings")}
                      </div>
                      {preview.warnings.map((w, idx) => (
                        <div key={idx}>{w}</div>
                      ))}
                    </div>
                  )}

                  <div className="space-y-1.5">
                    {preview.jobs.map((job, idx) => (
                      <div
                        key={`${job.name}-${idx}`}
                        className="flex flex-wrap items-center justify-between gap-2 rounded-md border border-edge/70 bg-panel px-3 py-2 text-[11px]"
                      >
                        <div className="flex flex-wrap items-center gap-2">
                          <span className="font-medium text-neutral-100">{job.name}</span>
                          <span className="rounded border border-edge bg-bg px-1.5 py-0.5 font-mono text-[10px] text-neutral-200">
                            {job.scheduleKind === "cron" ? job.scheduleExpr : `every ${job.scheduleExpr}s`}
                          </span>
                          {job.consecutiveThreshold > 1 && (
                            <span className="rounded border border-edge bg-bg px-1.5 py-0.5 text-[10px] text-weak">
                              {t("scheduler.x", { consecutiveThreshold: job.consecutiveThreshold })}
                            </span>
                          )}
                        </div>
                        <div className="text-[10px] text-weak">
                          {job.matchedTargets.length > 0
                            ? `${t("scheduler.matched")}: ${job.matchedTargets.join(", ")}`
                            : job.targetKind === "local"
                              ? t("common.local")
                              : t("scheduler.allConnected")}
                        </div>
                      </div>
                    ))}
                  </div>
                </div>
              )}

              <div className="flex items-center justify-end gap-2">
                <button
                  type="button"
                  disabled={importing || !importText.trim()}
                  onClick={() => void handlePreviewImport()}
                  className="rounded-md border border-edge bg-panel px-3.5 py-1.5 text-xs text-neutral-200 transition-colors hover:bg-raised disabled:opacity-50"
                >
                  {importing && !preview ? t("scheduler.validating") : t("scheduler.validatePreview")}
                </button>
                <button
                  type="button"
                  disabled={importing || !preview}
                  onClick={() => void handleConfirmImport()}
                  className="rounded-md bg-neutral-100 px-3.5 py-1.5 text-xs font-medium text-bg transition-colors hover:bg-white disabled:opacity-50"
                >
                  {importing && preview ? t("scheduler.importing") : t("scheduler.confirmImport")}
                </button>
              </div>
            </>
          )}
        </div>
      </div>
    </div>
  );
}
