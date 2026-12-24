import { invoke } from "@tauri-apps/api/core";

export interface CustomAiToolInput {
  id: string;
  name: string;
  binary: string;
  description?: string;
  interactiveArgs?: string[];
  headlessArgs?: string[];
  resumeArgs?: string[];
}

export interface DetectedAiTool {
  id: string;
  name: string;
  binary: string;
  description: string;
  installUrl: string;
  installed: boolean;
  resolvedPath?: string;
  supportsHeadless: boolean;
  supportsResume: boolean;
  custom: boolean;
  interactiveArgs: string[];
  headlessArgs: string[];
  resumeArgs: string[];
}

export interface AiToolSessionRecord {
  sessionId: string;
  toolId: string;
  toolName: string;
  cwd: string;
  clusterContext?: string | null;
  clusterLabel?: string | null;
  namespace?: string | null;
  prompt: string;
  createdAt: string;
  lastResumedAt: string;
}

export interface AiToolsOverview {
  selectedId: string;
  tools: DetectedAiTool[];
  sessions: AiToolSessionRecord[];
  socketPath: string;
}

export interface LaunchAiSessionRequest {
  toolId?: string;
  prompt?: string;
  clusterContext?: string;
  clusterProfile?: string;
  clusterLabel?: string;
  namespace?: string;
  mode?: "pty" | "external";
  sessionId?: string;
  resume?: boolean;
}

export interface LaunchAiSessionResult {
  sessionId: string;
  ptySessionId?: string | null;
  toolId: string;
  toolName: string;
  cwd: string;
  commandPreview: string;
  kubeconfigInjected: boolean;
  skillsCount: number;
}

export interface ClusterShellRequest {
  context: string;
  profile?: string;
  namespace?: string;
  kind?: "shell" | "k9s";
  sid?: string;
}

export interface ClusterShellResult {
  sid: string;
  kind: string;
  context: string;
  kubeconfigInjected: boolean;
}

export interface AskAiTemplate {
  id: string;
  title: string;
  description: string;
  promptTemplate: string;
  variables: string[];
  responseSchema?: Record<string, unknown>;
  defaultTimeoutSecs: number;
  builtIn: boolean;
  approval: "pending" | "always" | "deny";
}

export interface AiBackgroundJob {
  id: string;
  templateId: string;
  title: string;
  toolId: string;
  toolName: string;
  clusterLabel?: string | null;
  status: "running" | "succeeded" | "failed" | "cancelled";
  startedAt: string;
  finishedAt?: string;
  attempts: number;
  outputPreview: string;
  parsedJson?: unknown;
  error?: string;
}

export interface RunBgAiRequest {
  templateId: string;
  variables?: Record<string, string>;
  toolId?: string;
  clusterContext?: string;
  clusterLabel?: string;
  approvalMode?: "check" | "once" | "always";
  timeoutSecs?: number;
}

export interface RunBgAiResponse {
  needsApproval: boolean;
  renderedPrompt?: string;
  template?: AskAiTemplate;
  job?: AiBackgroundJob;
  dailyUsed: number;
  dailyLimit: number;
}

export interface NotificationItem {
  id: string;
  kind: "info" | "success" | "warning" | "error";
  title: string;
  message: string;
  createdAt: string;
  read: boolean;
  source?: string;
  actionLink?: string;
  actionLabel?: string;
}

export interface PushNotificationInput {
  id?: string;
  kind: "info" | "success" | "warning" | "error";
  title: string;
  message?: string;
  source?: string;
  actionLink?: string;
  actionLabel?: string;
}

export interface ClosedWindowEntry {
  id: string;
  title: string;
  snapshot: string;
  closedAt: string;
}

export interface WindowLayoutSlot {
  title: string;
  snapshot: string;
  x: number;
  y: number;
  width: number;
  height: number;
}

export interface NamedWindowLayout {
  name: string;
  savedAt: string;
  windows: WindowLayoutSlot[];
}

export interface ExtensionTableColumn {
  id: string;
  tableKind: string;
  header: string;
  fieldPath: string;
}

export interface ExtensionDetailsField {
  label: string;
  fieldPath: string;
}

export interface ExtensionDetailsSection {
  id: string;
  resourceKind: string;
  title: string;
  fields: ExtensionDetailsField[];
}

export interface ExtensionCommand {
  id: string;
  title: string;
  target: string;
}

export interface ExtensionPage {
  id: string;
  title: string;
  description: string;
  entryHtml: string;
}

export interface ExtensionRowAction {
  id: string;
  resourceKind: string;
  label: string;
  targetTemplate: string;
}

export interface ExtensionManifest {
  id: string;
  name: string;
  version: string;
  description: string;
  author: string;
  tableColumns: ExtensionTableColumn[];
  detailsSections: ExtensionDetailsSection[];
  commands: ExtensionCommand[];
  pages?: ExtensionPage[];
  rowActions?: ExtensionRowAction[];
  permissions?: string[];
}

export interface ExtensionCatalogItem {
  manifest: ExtensionManifest;
  category: string;
  installed: boolean;
}

export interface InstalledExtension {
  manifest: ExtensionManifest;
  path: string;
  enabled: boolean;
  crashReason?: string;
}

export interface ExtensionsOverview {
  safeMode: boolean;
  extensionsDir: string;
  extensions: InstalledExtension[];
}

export interface EnterpriseNetworkConfig {
  airGapped: boolean;
  proxyMode: "system" | "none" | "manual" | "pac";
  proxyUrl: string;
  pacUrl: string;
  customCaPaths: string[];
}

export type DistroProviderId =
  | "ack"
  | "tke"
  | "cce"
  | "rancher"
  | "openshift"
  | "talos"
  | "kind"
  | "k3d"
  | "minikube";

export interface DistroProviderStatus {
  id: DistroProviderId;
  name: string;
  nameEn: string;
  category: "china_cloud" | "open_distro";
  cli: string;
  available: boolean;
  needsRegion: boolean;
  supportsPrivateEndpoint: boolean;
  installHint: string;
}

export interface DiscoveredDistroCluster {
  id: string;
  name: string;
  provider: DistroProviderId;
  region: string;
  status: string;
  version: string;
  endpoint: string;
}

export interface CliInstallStatus {
  executablePath: string;
  installedPath?: string | null;
  onPath: boolean;
  recommendedPath: string;
  shellHint: string;
}

export interface ShareSessionInfo {
  id: string;
  clusterLabel: string;
  context: string;
  localUrl: string;
  localPort: number;
  namespaceLock?: string | null;
  allowSecrets: boolean;
  token: string;
  createdAt: number;
  expiresAt: number;
  requestsServed: number;
  requestsBlocked: number;
  ephemeralKubeconfig: string;
  sshTunnelCommand: string;
}

export const workspaceToolsIpc = {
  // External AI CLI Tools & Sessions
  aiToolsDetect: () => invoke<AiToolsOverview>("ai_tools_detect"),
  aiToolsSelect: (toolId: string) => invoke<string>("ai_tools_select", { toolId }),
  aiToolsSaveCustom: (tool: CustomAiToolInput, remove?: boolean) =>
    invoke<AiToolsOverview>("ai_tools_save_custom", {
      tool,
      ...(remove !== undefined ? { remove } : {}),
    }),
  aiToolsLaunchSession: (req: LaunchAiSessionRequest) =>
    invoke<LaunchAiSessionResult>("ai_tools_launch_session", { req }),
  aiToolsSessionDelete: (sessionId: string) =>
    invoke<AiToolSessionRecord[]>("ai_tools_session_delete", { sessionId }),
  aiToolsOpenClusterShell: (req: ClusterShellRequest) =>
    invoke<ClusterShellResult>("ai_tools_open_cluster_shell", { req }),

  // Background Structured Ask AI (askAiForAnswer)
  aiBgTemplatesList: () => invoke<AskAiTemplate[]>("ai_bg_templates_list"),
  aiBgApprovalSet: (templateId: string, decision: "always" | "deny" | "pending") =>
    invoke<AskAiTemplate[]>("ai_bg_approval_set", { templateId, decision }),
  aiBgRun: (req: RunBgAiRequest) => invoke<RunBgAiResponse>("ai_bg_run", { req }),
  aiBgJobsList: () => invoke<AiBackgroundJob[]>("ai_bg_jobs_list"),
  aiBgJobCancel: (jobId: string) => invoke<boolean>("ai_bg_job_cancel", { jobId }),
  aiBgJobClear: () => invoke<void>("ai_bg_job_clear"),

  // Structured Notification Center
  notificationsList: () => invoke<NotificationItem[]>("notifications_list"),
  notificationsPush: (input: PushNotificationInput) =>
    invoke<NotificationItem>("notifications_push", { input }),
  notificationsDismiss: (id: string) => invoke<boolean>("notifications_dismiss", { id }),
  notificationsMarkAllRead: () => invoke<void>("notifications_mark_all_read"),
  notificationsClear: () => invoke<number>("notifications_clear"),

  // Sub-Window v2 (Closed history, Rename, Named Layouts)
  kubeWindowClosedList: () => invoke<ClosedWindowEntry[]>("kube_window_closed_list"),
  kubeWindowReopenLast: () => invoke<string | null>("kube_window_reopen_last"),
  kubeWindowRename: (title: string, label?: string) =>
    invoke<void>("kube_window_rename", { title, ...(label ? { label } : {}) }),
  kubeWindowLayoutsList: () => invoke<NamedWindowLayout[]>("kube_window_layouts_list"),
  kubeWindowLayoutSave: (name: string) => invoke<NamedWindowLayout[]>("kube_window_layout_save", { name }),
  kubeWindowLayoutRestore: (name: string) => invoke<number>("kube_window_layout_restore", { name }),
  kubeWindowLayoutDelete: (name: string) =>
    invoke<NamedWindowLayout[]>("kube_window_layout_delete", { name }),

  // Declarative Extensions + Safe Mode + Open Catalog + Sandboxed Pages
  extensionsList: () => invoke<ExtensionsOverview>("extensions_list"),
  extensionsCatalog: () => invoke<ExtensionCatalogItem[]>("extensions_catalog"),
  extensionsInstallCatalogItem: (catalogId: string) =>
    invoke<ExtensionsOverview>("extensions_install_catalog_item", { catalogId }),
  extensionsReadPageHtml: (extensionId: string, pageId: string) =>
    invoke<string>("extensions_read_page_html", { extensionId, pageId }),
  extensionsInstallFolder: (folderPath: string) =>
    invoke<ExtensionsOverview>("extensions_install_folder", { folderPath }),
  extensionsToggle: (extensionId: string, enabled: boolean) =>
    invoke<ExtensionsOverview>("extensions_toggle", { extensionId, enabled }),
  extensionsReportCrash: (extensionId: string, reason: string) =>
    invoke<ExtensionsOverview>("extensions_report_crash", { extensionId, reason }),
  extensionsRemove: (extensionId: string) => invoke<ExtensionsOverview>("extensions_remove", { extensionId }),

  // Enterprise Networking & Air-Gapped Mode
  enterpriseNetworkGet: () => invoke<EnterpriseNetworkConfig>("enterprise_network_get"),
  enterpriseNetworkSave: (config: EnterpriseNetworkConfig) =>
    invoke<EnterpriseNetworkConfig>("enterprise_network_save", { config }),
  enterpriseNetworkAddCa: (path: string) =>
    invoke<EnterpriseNetworkConfig>("enterprise_network_add_ca", { path }),

  // China Cloud & Open-Source K8s Distro Discovery
  kubeDistroProbe: () => invoke<DistroProviderStatus[]>("kube_distro_probe"),
  kubeDistroDiscover: (params: { provider: DistroProviderId; region?: string; profile?: string }) =>
    invoke<DiscoveredDistroCluster[]>("kube_distro_discover", {
      provider: params.provider,
      ...(params.region ? { region: params.region } : {}),
      ...(params.profile ? { profile: params.profile } : {}),
    }),
  kubeDistroImport: (params: {
    provider: DistroProviderId;
    clusterId: string;
    region?: string;
    profile?: string;
    privateEndpoint?: boolean;
  }) =>
    invoke<{ accepted: number; errors: string[]; sourceId?: string }>("kube_distro_import", {
      provider: params.provider,
      clusterId: params.clusterId,
      ...(params.region ? { region: params.region } : {}),
      ...(params.profile ? { profile: params.profile } : {}),
      ...(params.privateEndpoint !== undefined ? { privateEndpoint: params.privateEndpoint } : {}),
    }),

  // Zero-Telemetry Diagnostics Summary & CLI PATH Helper
  diagnosticsSummary: (eventCount?: number) =>
    invoke<string>("diagnostics_summary", eventCount !== undefined ? { eventCount } : {}),
  cliInstallStatus: () => invoke<CliInstallStatus>("cli_install_status"),
  cliInstallSymlink: () => invoke<CliInstallStatus>("cli_install_symlink"),

  // Ephemeral Read-Only Private Cluster Share Bridge
  kubeShareStart: (req: {
    scope: { context: string; namespace: string; profile?: string; connectionId?: string };
    clusterLabel: string;
    namespaceLock?: string;
    ttlMinutes?: number;
    allowSecrets?: boolean;
  }) => invoke<ShareSessionInfo>("kube_share_start", { req }),
  kubeShareList: () => invoke<ShareSessionInfo[]>("kube_share_list"),
  kubeShareStop: (shareId: string) => invoke<boolean>("kube_share_stop", { shareId }),
};
