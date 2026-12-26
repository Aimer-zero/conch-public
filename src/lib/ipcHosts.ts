import { invoke } from "@tauri-apps/api/core";
import type { TunnelInfo } from "../components/terminal/NetworkPanel";
import type { UpdateInfo } from "../stores/updates";
import type { Diagnostic } from "./diagnostics";
import { readResponsiveness } from "./diagnostics";
import type { MonitorSample } from "./monitor";
import type { OpsEntry } from "./operations";
import type { AuditRow, BackupPreview, Profile, Rule } from "./preferences";
import type { TeamMember } from "./team";
import type { Snippet } from "./terminalTools";
import type {
  AppMeta,
  Host,
  HostInput,
  ImportPreview,
  KeyInspection,
  KnownHostsCaEntry,
  ProviderInput,
  ProviderModelOption,
  ProviderModelsInput,
  SshHostCa,
  SshHostCaInput,
  SshKeyInfo,
  TestResult,
  TunnelMode,
} from "./types";

export interface ImportedHost {
  alias: string;
  host: string;
  port: number;
  username: string;
  groupName: string;
  keyPath?: string | null;
  sourceClient: string;
}

export interface ClientImportPreview {
  client: string;
  sourcePath: string;
  entries: ImportedHost[];
  warnings: string[];
}

export interface McpStatus {
  toolNames?: string[];
  running: boolean;
  url: string | null;
  port: number;
  configuredPort: number;
  autoStart: boolean;
  tokenConfigured: boolean;
  tokenPreview: string | null;
  mode: string;
  requestsTotal: number;
  blockedTotal: number;
  lastError: string | null;
}

export interface McpLogEntry {
  id: number;
  timestampMs: number;
  tool: string;
  target: string;
  allowed: boolean;
  durationMs: number;
  summary: string;
}

export interface DiskMount {
  mount: string;
  filesystem: string;
  total: number;
  used: number;
  available: number;
  percent: number;
}

export interface ProcessInfo {
  pid: number;
  cpuPct: number;
  memPct: number;
  command: string;
}

export interface ListeningPort {
  proto: string;
  address: string;
  port: number;
  process: string;
}

export interface GpuInfo {
  index: number;
  name: string;
  utilizationPct?: number | null;
  memoryUsedMb?: number | null;
  memoryTotalMb?: number | null;
  temperatureC?: number | null;
  powerDrawW?: number | null;
}

export interface FileHandleLimits {
  used?: number | null;
  max?: number | null;
  userSoft?: string | null;
  userHard?: string | null;
}

export interface NetworkSocketStats {
  established: number;
  listen: number;
  timeWait: number;
  udp: number;
  total: number;
}

export interface HostDetails {
  os: string;
  timestamp: number;
  mounts: DiskMount[];
  topCpu: ProcessInfo[];
  topMem: ProcessInfo[];
  listeningPorts: ListeningPort[];
  gpus?: GpuInfo[];
  cpuFreqMhz?: number | null;
  cpuTempC?: number | null;
  fileHandles?: FileHandleLimits | null;
  netStats?: NetworkSocketStats | null;
}

export type ScheduleKind = "cron" | "interval" | "once";
export type ScheduleTargetKind = "ssh_hosts" | "kube_contexts" | "local";
export type ScheduleActionKind =
  | "batch_checks"
  | "kube_health"
  | "readonly_command"
  | "runbook"
  | "ops_system_triage";
export type ScheduleNotifyPolicy = "on_anomaly" | "always" | "never";
export type WebhookKind =
  | "feishu"
  | "dingtalk"
  | "wecom"
  | "slack"
  | "pagerduty"
  | "discord"
  | "teams"
  | "telegram"
  | "custom"
  | "generic";

export interface ScheduledJob {
  id: string;
  name: string;
  enabled: boolean;
  scheduleKind: ScheduleKind;
  scheduleExpr: string;
  catchUpOnWake: boolean;
  expiresAt: number | null;
  targetKind: ScheduleTargetKind;
  targetIds: string[];
  actionKind: ScheduleActionKind;
  actionPayload: Record<string, unknown>;
  notifyPolicy: ScheduleNotifyPolicy;
  aiSummary: boolean;
  webhookIds: string[];
  consecutiveThreshold?: number;
  cooldownSecs?: number;
  consecutiveAnomalies?: number;
  lastAlertAt?: number | null;
  notifyOnRecovery?: boolean;
  quietHoursStart?: string | null;
  quietHoursEnd?: string | null;
  lastRunAt: number | null;
  nextRunAt: number | null;
  createdAt: string;
  updatedAt: string;
}

export type ScheduledJobRow = ScheduledJob;

export interface ScheduledJobInput {
  id?: string;
  name: string;
  enabled: boolean;
  scheduleKind: ScheduleKind;
  scheduleExpr: string;
  catchUpOnWake: boolean;
  expiresAt?: number | null;
  targetKind: ScheduleTargetKind;
  targetIds: string[];
  actionKind: ScheduleActionKind;
  actionPayload: Record<string, unknown>;
  notifyPolicy: ScheduleNotifyPolicy;
  aiSummary: boolean;
  webhookIds: string[];
  consecutiveThreshold?: number;
  cooldownSecs?: number;
  notifyOnRecovery?: boolean;
  quietHoursStart?: string | null;
  quietHoursEnd?: string | null;
}

export interface ScheduledRun {
  id: string;
  jobId: string;
  jobName: string;
  triggerKind: "schedule" | "manual" | "wake_catchup" | string;
  status: "ok" | "anomaly" | "error" | string;
  summary: string;
  detailJson: string;
  aiSummaryText: string | null;
  startedAt: number;
  finishedAt: number;
}

export interface WebhookChannel {
  id: string;
  name: string;
  kind: WebhookKind;
  enabled: boolean;
  createdAt: string;
  customTemplate?: string;
  customHeaders?: Record<string, string>;
  extraConfig?: Record<string, string>;
}

export interface WebhookChannelInput {
  id?: string;
  name: string;
  kind: WebhookKind;
  url?: string;
  enabled: boolean;
  customTemplate?: string;
  customHeaders?: Record<string, string>;
  extraConfig?: Record<string, string>;
  hmacSecret?: string;
  routingKey?: string;
}

export interface TrayPrefs {
  minimizeToTray: boolean;
}

type SshTunnelEntry = {
  id: string;
  sid: string;
  label: string;
  mode: string;
  localPort: number;
  remoteHost: string;
  remotePort: number;
  activeConns: number;
  totalConns?: number;
  bytesTx?: number;
  bytesRx?: number;
  createdAt: string;
};

type SshTunnelConfig = {
  id: string;
  hostId: number;
  label: string;
  mode: TunnelMode;
  localPort: number;
  remoteHost: string;
  remotePort: number;
  autoStart: boolean;
  createdAt: string;
};

type OpsPlaybookRow = {
  id: string;
  title: string;
  category: string;
  description: string;
  prompt: string;
  updatedAt: string;
};

export const ipcHosts = {
  // Team collaboration
  teamStatus: () => invoke<{ url: string; customCa: boolean } | null>("team_status"),
  teamConnect: (url: string, token: string, caPem?: string) =>
    invoke<TeamMember>("team_connect", { url, token, caPem }),
  teamDisconnect: () => invoke<void>("team_disconnect"),
  teamRequest: <T>(method: string, path: string, body: unknown = null) =>
    invoke<T>("team_request", { method, path, body }),
  teamIncidentHistories: <T>(
    incident: string,
    revision: number,
    targets: { target: number; shared: string; kind?: "archive" | "logs" | "metrics"; grantId?: string }[],
    combinedHistory?: boolean,
    retained?: boolean,
    batchHistory?: boolean,
  ) =>
    invoke<T>("team_incident_histories", {
      incident,
      revision,
      targets,
      ...(combinedHistory ? { combinedHistory } : {}),
      ...(retained ? { retained } : {}),
      ...(batchHistory ? { batchHistory } : {}),
    }),
  teamImport: (id: string, sid?: string, expectedTarget?: string) =>
    invoke<{ message: string; hostId?: number }>("team_import", {
      id,
      sid: sid ?? null,
      expectedTarget: expectedTarget ?? null,
    }),
  teamPublishOperation: (id: number) => invoke<void>("team_publish_operation", { id }),

  // App lifecycle, meta, updates, settings & diagnostics
  uiReady: () => invoke<void>("ui_ready"),
  appMeta: () => invoke<AppMeta>("app_meta"),
  updateStatus: () => invoke<UpdateInfo>("update_status"),
  updateCheck: (automatic = false) => invoke<UpdateInfo>("update_check", { automatic }),
  updateDownload: (version: string) => invoke<UpdateInfo>("update_download", { version }),
  updateCancel: () => invoke<void>("update_cancel"),
  updateInstall: (version: string) => invoke<UpdateInfo>("update_install", { version }),
  diagnosticsExport: (events: Diagnostic[]) =>
    invoke<string | null>("diagnostics_export", { events, responsiveness: readResponsiveness() }),
  exportTextFile: (defaultName: string, content: string) =>
    invoke<string | null>("export_text_file", { defaultName, content }),
  settingsGet: (key: string) => invoke<string | null>("settings_get", { key }),
  settingsSet: (key: string, value: string) => invoke<void>("settings_set", { key, value }),
  settingsCompareSet: (key: string, expected: string | null, value: string) =>
    invoke<void>("settings_compare_set", { key, expected, value }),

  // Host CRUD & SSH/client import
  hostList: () => invoke<Host[]>("host_list"),
  hostSave: (input: HostInput) => invoke<Host>("host_save", { input }),
  hostPickKey: (currentPath: string | null) => invoke<string | null>("host_pick_key", { currentPath }),
  hostDelete: (id: number) => invoke<void>("host_delete", { id }),
  hostTest: (id: number) => invoke<TestResult>("host_test", { id }),
  hostTestDraft: (input: HostInput, expectedFingerprint?: string) =>
    invoke<TestResult>("host_test_draft", { input, ...(expectedFingerprint ? { expectedFingerprint } : {}) }),
  importSshConfig: (dryRun: boolean, expectedDigest?: string) =>
    invoke<ImportPreview & { digest?: string }>("import_ssh_config", {
      dryRun,
      ...(expectedDigest ? { expectedDigest } : {}),
    }),
  importClientPick: (client: "xshell" | "finalshell" | "termius" | "tabby", pickFolder?: boolean) =>
    invoke<ClientImportPreview | null>("import_client_pick", {
      client,
      ...(pickFolder !== undefined ? { pickFolder } : {}),
    }),
  importClientCommit: (entries: ImportedHost[]) =>
    invoke<{ saved: number; skipped: number }>("import_client_commit", { entries }),

  // Credentials, secrets & SSH keys
  credentialCheck: () => invoke<string>("credential_check"),
  secretSet: (key: string, value: string) => invoke<void>("secret_set", { key, value }),
  secretGet: (key: string) => invoke<string | null>("secret_get", { key }),
  secretDelete: (key: string) => invoke<void>("secret_delete", { key }),
  sshKeyList: () => invoke<SshKeyInfo[]>("ssh_key_list"),
  sshKeyGenerate: (
    name: string,
    algorithm: "ed25519" | "rsa4096",
    comment: string,
    passphrase?: string | null,
  ) => invoke<SshKeyInfo>("ssh_key_generate", { name, algorithm, comment, passphrase: passphrase ?? null }),
  sshKeyReadPublic: (path: string) => invoke<string>("ssh_key_read_public", { path }),
  sshKeyDeploy: (sid: string, pubKeyPath: string) => invoke<string>("ssh_key_deploy", { sid, pubKeyPath }),
  sshKeyInspect: (path: string) => invoke<KeyInspection>("ssh_key_inspect", { path }),
  sshHostCaList: () => invoke<SshHostCa[]>("ssh_host_ca_list"),
  sshHostCaUpsert: (input: SshHostCaInput) => invoke<SshHostCa>("ssh_host_ca_upsert", { input }),
  sshHostCaDelete: (id: string) => invoke<void>("ssh_host_ca_delete", { id }),
  sshKnownHostsCas: () => invoke<KnownHostsCaEntry[]>("ssh_known_hosts_cas"),

  // Tunnels & saved tunnel configs
  tunnelStart: (sid: string, localPort: number, target: string, targetPort: number) =>
    invoke<TunnelInfo>("tunnel_start", { sid, localPort, target, targetPort }),
  tunnelList: (sid: string) => invoke<TunnelInfo[]>("tunnel_list", { sid }),
  tunnelStop: (id: string) => invoke<void>("tunnel_stop", { id }),
  sshTunnelStart: (sid: string, label: string, localPort: number, remoteHost: string, remotePort: number) =>
    invoke<SshTunnelEntry>("ssh_tunnel_start", { sid, label, localPort, remoteHost, remotePort }),
  sshTunnelStartRemote: (
    sid: string,
    label: string,
    remotePort: number,
    localHost: string,
    localPort: number,
  ) => invoke<SshTunnelEntry>("ssh_tunnel_start_remote", { sid, label, remotePort, localHost, localPort }),
  sshTunnelStartSocks5: (sid: string, label: string, localPort: number) =>
    invoke<SshTunnelEntry>("ssh_tunnel_start_socks5", { sid, label, localPort }),
  sshTunnelStop: (id: string) => invoke<boolean>("ssh_tunnel_stop", { id }),
  sshTunnelList: () => invoke<SshTunnelEntry[]>("ssh_tunnel_list"),
  sshTunnelConfigList: (hostId?: number | null) =>
    invoke<SshTunnelConfig[]>("ssh_tunnel_config_list", { hostId: hostId ?? null }),
  sshTunnelConfigSave: (input: {
    id?: string;
    hostId: number;
    label: string;
    mode: TunnelMode;
    localPort: number;
    remoteHost: string;
    remotePort: number;
    autoStart: boolean;
  }) => invoke<SshTunnelConfig>("ssh_tunnel_config_save", { input }),
  sshTunnelConfigDelete: (id: string) => invoke<boolean>("ssh_tunnel_config_delete", { id }),

  // Snippets, host monitoring, providers, backup, audit & ops playbooks
  snippetsSave: (items: Snippet[]) => invoke<void>("snippets_save", { items }),
  monitorSample: (sid: string, executionId: string, confirmedSinglePty?: boolean) =>
    invoke<MonitorSample>("monitor_sample", {
      sid,
      executionId,
      ...(confirmedSinglePty && { confirmedSinglePty }),
    }),
  monitorHostDetails: (sid: string, executionId: string, confirmedSinglePty?: boolean) =>
    invoke<HostDetails>("monitor_host_details", {
      sid,
      executionId,
      ...(confirmedSinglePty && { confirmedSinglePty }),
    }),
  providerList: () => invoke<Profile[]>("provider_list"),
  providerActivate: (name: string) => invoke<void>("provider_activate", { name }),
  providerDelete: (name: string) => invoke<void>("provider_delete", { name }),
  providerSave: (input: ProviderInput) => invoke<void>("provider_save", { input }),
  providerModels: (input: ProviderModelsInput) => invoke<ProviderModelOption[]>("provider_models", { input }),
  agentPreferencesSave: (mode: string, restore: boolean, rules: Rule[]) =>
    invoke<void>("agent_preferences_save", { mode, restore, rules }),
  backupExport: () => invoke<string | null>("backup_export"),
  backupImport: (text: string, apply: boolean) => invoke<BackupPreview>("backup_import", { text, apply }),
  auditList: (query: string, before?: number) =>
    invoke<AuditRow[]>("audit_list", { query, before: before ?? null }),
  auditQuery: (page: number, pageSize: number, query: string, level: string) =>
    invoke<{ items: AuditRow[]; total: number; page: number; pageSize: number }>("audit_query", {
      page,
      pageSize,
      query,
      level,
    }),
  auditDelete: (id: number) => invoke<boolean>("audit_delete", { id }),
  auditClear: (query: string, level: string) => invoke<number>("audit_clear", { query, level }),
  auditReject: (sid: string, command: string, sessionId?: number | null) =>
    invoke<void>("audit_reject", { sid, command, sessionId: sessionId ?? null }),
  opsActivity: () => invoke<OpsEntry[]>("ops_activity_list"),
  opsPlaybooksList: () => invoke<OpsPlaybookRow[]>("ops_playbooks_list"),
  opsPlaybookSave: (input: {
    id?: string;
    title: string;
    category: string;
    description: string;
    prompt: string;
  }) => invoke<OpsPlaybookRow>("ops_playbook_save", { input }),
  opsPlaybookDelete: (id: string) => invoke<boolean>("ops_playbook_delete", { id }),

  // Local MCP server
  mcpStatus: () => invoke<McpStatus>("mcp_status"),
  mcpStart: (port?: number, autoStart?: boolean) =>
    invoke<McpStatus>("mcp_start", {
      ...(port !== undefined ? { port } : {}),
      ...(autoStart !== undefined ? { autoStart } : {}),
    }),
  mcpStop: () => invoke<McpStatus>("mcp_stop"),
  mcpSetAutoStart: (enabled: boolean) => invoke<McpStatus>("mcp_set_auto_start", { enabled }),
  mcpRotateToken: () => invoke<McpStatus>("mcp_rotate_token"),
  mcpRevealToken: () => invoke<string>("mcp_reveal_token"),
  mcpLogs: () => invoke<McpLogEntry[]>("mcp_logs"),
  mcpClearLogs: () => invoke<void>("mcp_clear_logs"),

  // Scheduler, webhooks & tray preferences
  schedulerJobsList: () => invoke<ScheduledJob[]>("scheduler_jobs_list"),
  schedulerJobSave: (input: ScheduledJobInput) => invoke<ScheduledJob>("scheduler_job_save", { input }),
  schedulerJobDelete: (id: string) => invoke<boolean>("scheduler_job_delete", { id }),
  schedulerJobToggle: (id: string, enabled: boolean) =>
    invoke<ScheduledJob>("scheduler_job_toggle", { id, enabled }),
  schedulerJobRunNow: (id: string) => invoke<ScheduledRun>("scheduler_job_run_now", { id }),
  schedulerRunsList: (jobId?: string, limit?: number) =>
    invoke<ScheduledRun[]>("scheduler_runs_list", {
      ...(jobId ? { jobId } : {}),
      ...(limit !== undefined ? { limit } : {}),
    }),
  schedulerRunsClear: (jobId?: string) =>
    invoke<void>("scheduler_runs_clear", { ...(jobId ? { jobId } : {}) }),
  schedulerWebhooksList: () => invoke<WebhookChannel[]>("scheduler_webhooks_list"),
  schedulerWebhookSave: (input: WebhookChannelInput) =>
    invoke<WebhookChannel>("scheduler_webhook_save", input as unknown as Record<string, unknown>),
  schedulerWebhookDelete: (id: string) => invoke<boolean>("scheduler_webhook_delete", { id }),
  schedulerWebhookTest: (id: string) => invoke<string>("scheduler_webhook_test", { id }),
  schedulerTrayPrefsGet: () => invoke<TrayPrefs>("scheduler_tray_prefs_get"),
  schedulerTrayPrefsSet: (minimizeToTray: boolean) =>
    invoke<TrayPrefs>("scheduler_tray_prefs_set", { minimizeToTray }),
};
