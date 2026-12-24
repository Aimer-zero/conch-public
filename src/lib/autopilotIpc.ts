import { invoke } from "@tauri-apps/api/core";
import type { KubeScope } from "./kube";

export interface IncidentAutopilotRequest {
  title?: string;
  sid?: string;
  kubeScope?: KubeScope;
  podName?: string;
  sqlConnectionId?: string;
  sqlDatabase?: string;
  mqConnectionId?: string;
  obsConnectionId?: string;
  httpUrl?: string;
  locale?: string;
}

export interface IncidentLayerResult {
  layer: "host" | "kubernetes" | "database" | "infra" | string;
  label: string;
  status: "ok" | "warn" | "critical" | "skipped" | "error" | string;
  elapsedMs: number;
  summary: string;
  metrics: [string, string][];
  evidence: string;
  error?: string | null;
}

export interface IncidentTimelineEvent {
  timestamp: string;
  layer: string;
  severity: "info" | "warn" | "critical" | string;
  source: string;
  message: string;
}

export interface IncidentFinding {
  layer: string;
  severity: "info" | "warn" | "critical" | string;
  title: string;
  detail: string;
}

export interface IncidentAutopilotReport {
  id: string;
  title: string;
  generatedAt: string;
  totalElapsedMs: number;
  severity: "healthy" | "warning" | "critical" | string;
  healthScore: number;
  layers: IncidentLayerResult[];
  timeline: IncidentTimelineEvent[];
  findings: IncidentFinding[];
  aiPrompt: string;
  markdown: string;
}

export interface TeamBundleExportOptions {
  groupFilter?: string;
  includePlaybooks?: boolean;
  includeJobs?: boolean;
}

export interface TeamBundleExportResult {
  json: string;
  sha256: string;
  hostCount: number;
  playbookCount: number;
  jobCount: number;
  exportedAt: string;
}

export interface TeamBundleImportPreview {
  valid: boolean;
  digestValid: boolean;
  schemaVersion: number;
  exportedAt: string;
  totalHosts: number;
  newHosts: number;
  duplicateHosts: number;
  totalPlaybooks: number;
  newPlaybooks: number;
  duplicatePlaybooks: number;
  totalJobs: number;
  warnings: string[];
}

export interface TeamBundleApplyResult {
  importedHosts: number;
  skippedHosts: number;
  importedPlaybooks: number;
  skippedPlaybooks: number;
}

export interface AuditExportResult {
  format: string;
  rowCount: number;
  content: string;
  exportedAt: string;
}

export const OPEN_INCIDENT_AUTOPILOT_EVENT = "conch-open-incident-autopilot";

export interface IncidentAutopilotPrefill {
  title?: string;
  sid?: string;
  kubeContext?: string;
  kubeNamespace?: string;
  podName?: string;
  sqlConnectionId?: string;
  mqConnectionId?: string;
  obsConnectionId?: string;
  httpUrl?: string;
}

export function openIncidentAutopilot(prefill?: IncidentAutopilotPrefill): void {
  window.dispatchEvent(
    new CustomEvent<IncidentAutopilotPrefill>(OPEN_INCIDENT_AUTOPILOT_EVENT, {
      detail: prefill ?? {},
    }),
  );
}

export const autopilotIpc = {
  collectIncident: (req: IncidentAutopilotRequest) =>
    invoke<IncidentAutopilotReport>("incident_autopilot_collect", { req }),
  exportTeamBundle: (opts: TeamBundleExportOptions = {}) =>
    invoke<TeamBundleExportResult>("team_bundle_export", { opts }),
  previewTeamBundle: (rawJson: string) =>
    invoke<TeamBundleImportPreview>("team_bundle_preview_import", { rawJson }),
  applyTeamBundle: (rawJson: string) =>
    invoke<TeamBundleApplyResult>("team_bundle_apply_import", { rawJson }),
  exportAuditReport: (format: "csv" | "markdown", limit = 500) =>
    invoke<AuditExportResult>("audit_export_report", { format, limit }),
};
