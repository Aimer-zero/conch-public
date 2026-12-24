import { invoke } from "@tauri-apps/api/core";

export interface ScheduledMetricSnapshot {
  id: number;
  jobId: string;
  targetKey: string;
  targetLabel: string;
  kind: "host" | "kube" | string;
  sampledAt: number;
  diskPct: number | null;
  memPct: number | null;
  loadRatio: number | null;
  kubeScore: number | null;
  status: "ok" | "anomaly" | string;
}

export interface TemplateImportPreviewJob {
  name: string;
  actionKind: string;
  scheduleKind: string;
  scheduleExpr: string;
  targetKind: string;
  matchedTargets: string[];
  unmatchedAliases: string[];
  consecutiveThreshold: number;
  cooldownSecs: number;
}

export interface TemplateImportResult {
  applied: boolean;
  importedCount: number;
  jobs: TemplateImportPreviewJob[];
  warnings: string[];
}

export interface SchedulePreview {
  valid: boolean;
  error: string | null;
  normalizedExpr: string | null;
  timezone: string;
  nextRuns: number[];
}

export const schedulerV2Ipc = {
  schedulerMetricTrends(jobId?: string, days?: number): Promise<ScheduledMetricSnapshot[]> {
    return invoke<ScheduledMetricSnapshot[]>("scheduler_metric_trends", {
      ...(jobId ? { jobId } : {}),
      ...(days !== undefined ? { days } : {}),
    });
  },
  schedulerTemplatesExport(jobIds?: string[]): Promise<string> {
    return invoke<string>("scheduler_templates_export", {
      ...(jobIds && jobIds.length > 0 ? { jobIds } : {}),
    });
  },
  schedulerTemplatesImport(jsonText: string, apply: boolean): Promise<TemplateImportResult> {
    return invoke<TemplateImportResult>("scheduler_templates_import", { jsonText, apply });
  },
  schedulerPreviewSchedule(scheduleKind: string, scheduleExpr: string, count = 5): Promise<SchedulePreview> {
    return invoke<SchedulePreview>("scheduler_preview_schedule", {
      scheduleKind,
      scheduleExpr,
      count,
    });
  },
};

export function schedulerMetricTrends(jobId?: string, days?: number): Promise<ScheduledMetricSnapshot[]> {
  return schedulerV2Ipc.schedulerMetricTrends(jobId, days);
}

export function schedulerTemplatesExport(jobIds?: string[]): Promise<string> {
  return schedulerV2Ipc.schedulerTemplatesExport(jobIds);
}

export function schedulerTemplatesImport(jsonText: string, apply: boolean): Promise<TemplateImportResult> {
  return schedulerV2Ipc.schedulerTemplatesImport(jsonText, apply);
}
