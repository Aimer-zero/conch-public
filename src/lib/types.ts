export interface AppMeta {
  name: string;
  version: string;
  os: string;
  build_time: string;
  revision?: string;
  executable: string;
  credential_backend: string;
}
export interface RecentTask {
  sessionId: number;
  kind: "local" | "ssh";
  hostId: number;
  title: string;
  goal: string;
  status: "finished" | "paused";
  updatedAt: string;
  target: string | null;
}

export interface AgentSessionSummary {
  id: number;
  title: string;
  preview: string;
  model: string;
  messageCount: number;
  updatedAt: string;
}

export interface RemoteEntry {
  name: string;
  kind: "directory" | "file" | "link" | "other";
  size: number | null;
  modified: number | null;
}
export interface RemoteDirectory {
  path: string;
  entries: RemoteEntry[];
}
export type TransferDirection = "upload" | "upload-folder" | "download";
export interface TransferProgress {
  transferred: number;
  total: number;
  itemsDone: number;
  itemsTotal: number;
  currentPath: string;
  phase: "queued" | "scanning" | "transferring" | "complete";
}

export type HostEnvTag = "prod" | "staging" | "dev" | "";
export type HostProxyType = "" | "none" | "http" | "socks5" | "command";
export type HostMoshMode = "off" | "auto" | "force";
export type HostForwardX11Mode = "off" | "untrusted" | "trusted";
export type HostFileTransferMode = "auto" | "sftp" | "scp";
export type HostProtocol = "ssh" | "telnet" | "serial" | "vnc" | "rdp";
export type HostBackspaceSequence = "DEL" | "BS";
export type HostSessionLogMode = "disabled" | "printable" | "all";
export type HostTelnetLineEnding = "CRLF" | "LF" | "CR";
export type SshKeyFormat = "openssh" | "pem" | "ppk-v2" | "ppk-v3" | "openssh-cert";
export type TunnelKind = "local" | "remote" | "dynamic";
export type TunnelMode = "local" | "remote" | "socks5";

export interface CertInspection {
  certType: "user" | "host";
  keyId: string;
  serial: number;
  principals: string[];
  validAfter: number;
  validBefore: number;
  isExpired: boolean;
  caFingerprint: string;
}

export interface KeyInspection {
  path: string;
  format: SshKeyFormat;
  algorithm: string;
  fingerprint: string;
  bits: number | null;
  comment: string;
  encrypted: boolean;
  isFido: boolean;
  cert: CertInspection | null;
}

export interface SshHostCa {
  id: string;
  name: string;
  patterns: string;
  publicKey: string;
  fingerprint: string;
  revoked: boolean;
  createdAt: string;
}

export interface SshHostCaInput {
  id?: string;
  name?: string;
  patterns: string;
  publicKey: string;
  revoked?: boolean;
}

export interface KnownHostsCaEntry {
  source: string;
  lineNumber: number;
  marker: "cert-authority" | "revoked";
  patterns: string;
  algorithm: string;
  publicKey: string;
  fingerprint: string;
  comment: string;
}

export interface SftpTransportStatus {
  mode: "sftp" | "scp";
  configured: HostFileTransferMode;
  fallbackReason: string | null;
}

export interface SshFidoTouchEvent {
  sid: string;
  active: boolean;
  keyLabel: string;
  algorithm: string;
}

export interface MoshRoamEvent {
  sid: string;
  localAddr: string;
}

export interface SshKeyInfo {
  name: string;
  path: string;
  pub_path?: string | null;
  key_type: string;
  fingerprint: string;
  has_cert: boolean;
  cert_path?: string | null;
  comment: string;
  format?: SshKeyFormat | string;
  is_fido?: boolean;
  cert?: CertInspection | null;
}

export interface LocalShellProfile {
  id: string;
  name: string;
  shell_path: string;
  args: string[];
  kind: string;
  available: boolean;
}

export interface RecursiveSyncEntry {
  rel_path: string;
  kind: "file" | "dir";
  status: "local_only" | "remote_only" | "changed" | "same";
  local_size?: number | null;
  local_modified?: number | null;
  remote_size?: number | null;
  remote_modified?: number | null;
}

export interface RecursiveSyncPlan {
  local_dir: string;
  remote_dir: string;
  truncated: boolean;
  entries: RecursiveSyncEntry[];
}

export interface Host {
  id: number;
  alias: string;
  host: string;
  port: number;
  username: string;
  auth_type: string;
  jump_host_id?: number | null;
  group_name: string;
  key_path: string | null;
  sort_order: number;
  // M4-1：连接可靠性选项（keepalive/超时），默认值同 Rust 侧列 DEFAULT
  keepalive_enabled: boolean;
  keepalive_interval_secs: number;
  keepalive_max: number;
  connect_timeout_secs: number;
  auth_timeout_secs: number;
  env?: HostEnvTag;
  forward_agent?: boolean;
  proxy_type?: HostProxyType;
  proxy_host?: string;
  proxy_port?: number;
  proxy_command?: string;
  proxy_username?: string;
  auto_record?: boolean;
  legacy_crypto?: boolean;
  mosh_mode?: HostMoshMode;
  bastion_single_pty?: boolean;
  certificate_path?: string | null;
  forward_x11?: HostForwardX11Mode;
  file_transfer_mode?: HostFileTransferMode;
  // v8: per-host shell options
  encoding?: string;
  backspace_sequence?: "DEL" | "BS";
  disable_monitoring?: boolean;
  local_cmd_pre_connect?: string;
  local_cmd_post_connect?: string;
  local_cmd_pre_disconnect?: string;
  session_log_mode?: "disabled" | "printable" | "all";
  session_log_dir?: string;
  session_log_auto_filename?: boolean;
  jump_host_ids?: string;
  credential_id?: string;
  protocol?: "ssh" | "telnet" | "serial" | "vnc" | "rdp";
  telnet_line_ending?: "CRLF" | "LF" | "CR";
  serial_config?: string;
  // v9: Remote desktop (VNC/RDP) & Bastion Expect auto-login rules
  rdp_options?: string;
  vnc_options?: string;
  expect_rules?: string;
}

export interface HostInput {
  id: number | null;
  alias: string;
  host: string;
  port: number;
  username: string;
  auth_type: string;
  jump_host_id?: number | null;
  group_name: string;
  key_path: string | null;
  password: string | null;
  // 密钥口令（仅 auth_type === "key" 时有意义）：null/空 = 不修改，与 password 同语义
  passphrase: string | null;
  // M4-1：连接可靠性选项（Rust 侧 serde default 同默认值，旧调用方可缺省）
  keepalive_enabled: boolean;
  keepalive_interval_secs: number;
  keepalive_max: number;
  connect_timeout_secs: number;
  auth_timeout_secs: number;
  env?: HostEnvTag;
  forward_agent?: boolean;
  proxy_type?: HostProxyType;
  proxy_host?: string;
  proxy_port?: number;
  proxy_command?: string;
  proxy_username?: string;
  proxy_password?: string | null;
  auto_record?: boolean;
  legacy_crypto?: boolean;
  mosh_mode?: HostMoshMode;
  bastion_single_pty?: boolean;
  certificate_path?: string | null;
  forward_x11?: HostForwardX11Mode;
  file_transfer_mode?: HostFileTransferMode;
  // v8: per-host shell options
  encoding?: string;
  backspace_sequence?: "DEL" | "BS";
  disable_monitoring?: boolean;
  local_cmd_pre_connect?: string;
  local_cmd_post_connect?: string;
  local_cmd_pre_disconnect?: string;
  session_log_mode?: "disabled" | "printable" | "all";
  session_log_dir?: string;
  session_log_auto_filename?: boolean;
  jump_host_ids?: string;
  credential_id?: string;
  protocol?: "ssh" | "telnet" | "serial" | "vnc" | "rdp";
  telnet_line_ending?: "CRLF" | "LF" | "CR";
  serial_config?: string;
  // v9: Remote desktop (VNC/RDP) & Bastion Expect auto-login rules
  rdp_options?: string;
  vnc_options?: string;
  expect_rules?: string;
}

export type QuickConnectInput = HostInput;

export interface TestResult {
  ok: boolean;
  message: string;
}

export interface OpenAck {
  status: "ok" | "hostkey_confirm" | "hostkey_changed";
  fingerprint: string | null;
  persistent?: string | null;
  transport?: "ssh" | "mosh" | null;
  singlePty?: boolean;
}

// ~/.ssh/config 解析出的单条主机（Rust Option<String> 缺省序列化为 null）
export interface SshHostEntry {
  alias: string;
  host: string;
  port: number;
  username: string | null;
  identity_file: string | null;
}

export interface ImportPreview {
  warnings?: string[];
  entries: SshHostEntry[];
  saved: number;
}

// 本地风险裁决结果（Rust rules::Verdict，level 为 serde 小写枚举）
export interface Verdict {
  level: "safe" | "cautious" | "dangerous";
  reason: string;
}

// Agent 独立执行通道结果（Rust pty::ExecResult；code 为远端/本地进程退出码，
// null = 被信号杀死或远端未报告）
export interface ExecResult {
  output: string;
  code: number | null;
  durationMs: number;
  truncated: boolean;
  interrupted?: boolean;
}

// M3 Task 4：LLM 流式事件（Rust llm::StreamEvent，serde tag=type 小写蛇形）。
// llm://<sid> 事件载荷；done / error 为终止符（error 后不再有事件）
export type StreamEvent =
  | { type: "delta"; text: string }
  | { type: "reasoning_delta"; text: string }
  | { type: "reply"; replay: AssistantReplay }
  | {
      type: "tool_call";
      title: string;
      command: string;
      explanation: string;
      checkpoint?: import("./agentOperations").CommandCheckpoint;
      tool?: ToolSpec;
      invalid?: string;
    }
  | { type: "tool_batch"; calls: BatchToolCall[] }
  | {
      type: "memory_proposal";
      id: string;
      kind: "env" | "playbook" | "preference";
      scope?: string;
      title: string;
      content: string;
      evidence?: string;
    }
  | { type: "usage"; input: number; output: number; cached?: number; cached_tokens?: number }
  | { type: "done" }
  | { type: "error"; message: string };

/** Structured tool call (kubernetes_query, docker_query, …); the command is rendered by the backend. */
export interface ToolSpec {
  name: string;
  arguments: string;
  readOnly: boolean;
}

export interface BatchToolCall {
  id: string;
  title: string;
  command: string;
  explanation: string;
  tool: ToolSpec;
}

export type ProviderProtocol = "openai" | "anthropic" | "gemini" | "azure";

export interface Provider {
  name: string;
  base_url: string;
  model: string;
  protocol?: ProviderProtocol;
  api_version?: string;
  proxy_url?: string;
  prompt_caching?: boolean;
}

export interface ProviderInput extends Provider {
  api_key: string | null;
}

export interface ProviderModelOption {
  id: string;
  label?: string | null;
}

export interface ProviderModelsInput {
  name?: string;
  baseUrl: string;
  apiKey?: string | null;
  protocol?: ProviderProtocol;
  apiVersion?: string;
  proxyUrl?: string;
}

export interface ChatImage {
  mimeType: string;
  dataBase64: string;
  mediaType?: string;
  data?: string;
}

export interface ExternalMcpCallMeta {
  serverId: string;
  serverName: string;
  toolName: string;
  namespacedName: string;
  args: Record<string, unknown>;
  readOnly: boolean;
  requireApproval: boolean;
  sessionApproved?: boolean;
}

// propose_command 的提议载荷（无 risk 字段——本地裁决不信任模型自评）
export interface ProposedCommand {
  tool?: ToolSpec;
  mcpCall?: ExternalMcpCallMeta;
  review?: import("./agentPolicy").CommandReview;
  checkpoint?: import("./agentOperations").CommandCheckpoint;
  operationStep?: "verify" | "rollback" | "rollback-verify";
  replay?: AssistantReplay;
  workingDirectory?: string;
  title: string;
  command: string;
  explanation: string;
}

// role=tool 消息回传的执行结果摘要
export interface ToolOutcome {
  title: string;
  command: string;
  outcome: string;
}

// LlmChat 消息（Rust llm::LlmMsg；tool_call 重放 assistant 提议、
// tool_response 携带 role=tool 的执行结果，均缺省为 null）
export interface LlmMsg {
  role: "system" | "user" | "assistant" | "tool";
  content: string;
  images?: ChatImage[];
  tool_call?: ProposedCommand | null;
  tool_response?: ToolOutcome | null;
  replay?: AssistantReplay;
  tool_call_id?: string;
}

export type ChatMessage = LlmMsg;

/** Original assistant protocol data; stored for tool continuation, never shown as chat text. */
export interface AssistantReplay {
  content: string;
  reasoning_content?: string;
  tool_call_id?: string;
  tool_call_arguments?: string;
  tool_call_name?: string;
  provider?: string;
  deferred_tool_calls?: { id: string; arguments: string; name?: string }[];
  parallel_batch?: boolean;
}

// agent_messages 单行（Rust AgentMessageRow；content_json 为 Entry 整体 JSON 序列化，
// 恢复时直接 JSON.parse 重建；字段名保持 Rust 侧 snake_case，同 Host 惯例）
export interface AgentMessageRow {
  id: number;
  role: string;
  content_json: string;
  created_at: string;
}

// M4-2：ZModem 传输进度（Rust zmodem::ZmodemProgress；`zmodem://<sid>` 事件载荷，
// serde camelCase）。终止态保留到用户关闭，错误不使用瞬时 toast。
export interface ZmodemProgress {
  direction: "download" | "upload";
  phase: "waiting" | "transferring" | "complete" | "aborted" | "error";
  currentPath: string;
  transferred: number;
  total: number;
  itemsDone: number;
  itemsTotal: number;
  message: string;
}

export interface RemoteText {
  path: string;
  text: string;
  modified: number | null;
  permissions: number | null;
  uid: number | null;
  gid: number | null;
  scope: string;
}
export interface EditorDraft {
  original: RemoteText;
  text: string;
  updated_at: number;
}
export interface SavedTransfer {
  id: string;
  direction: TransferDirection;
  done: number;
  total: number;
  destination: string;
  running: boolean;
}

export interface TransferQueueRow {
  id: string;
  server: string;
  account: string;
  protocol: string;
  direction: "upload" | "download";
  destination: string;
  phase: string;
  transferred: number;
  total: number;
  done: number;
  items: number;
  speed: number;
  error: string | null;
  updatedAt: number;
  sid: string | null;
  active: boolean;
  resumable: boolean;
}

export interface DockerRunContainerArgs {
  context: string;
  image: string;
  name?: string | null;
  ports: string[];
  env: string[];
  volumes: string[];
  restartPolicy?: string | null;
}

export interface DockerImageLayer {
  id: string;
  createdSince?: string;
  createdBy?: string;
  created_since?: string;
  created_by?: string;
  size: string;
  comment?: string;
}

export interface DockerRuntimeInfo {
  runtime: string;
  version?: string;
  serverVersion?: string;
  clientVersion?: string;
  osType?: string;
  architecture?: string;
  is_podman?: boolean;
}

export interface HelmRepo {
  name: string;
  url: string;
}

export interface HelmDiffPreview {
  diff?: string;
  added?: number;
  removed?: number;
  changedResources?: string[];
  live_manifest?: string;
  target_manifest?: string;
  unified_diff?: string;
  summary?: string;
}

export interface PodFileEntry {
  name: string;
  kind: string;
  size: number | null;
  mode: string;
  modified: string;
}

export interface RbacPermissionRow {
  scope: string;
  namespace: string;
  apiGroup?: string;
  api_group?: string;
  resource: string;
  verbs: string[];
  viaRole?: string;
  via_role?: string;
  viaBinding?: string;
  via_binding?: string;
}

// v2.4.0 External MCP Client
export interface McpClientServer {
  id: string;
  name: string;
  transport: "stdio" | "http";
  command: string;
  args: string[];
  envKeys: string[];
  url: string;
  enabled: boolean;
  readonlyTools: string[];
  requireApproval: boolean;
  hasAuthToken: boolean;
}

export interface McpClientServerInput {
  id?: string;
  name: string;
  transport: "stdio" | "http";
  command?: string;
  args?: string[];
  envKeys?: string[];
  env?: Record<string, string>;
  url?: string;
  enabled?: boolean;
  readonlyTools?: string[];
  requireApproval?: boolean;
  authToken?: string | null;
  clearAuthToken?: boolean;
}

export interface McpRemoteTool {
  serverId: string;
  serverName: string;
  toolName: string;
  namespacedName: string;
  description: string;
  inputSchema: Record<string, unknown>;
  readOnlyHint: boolean;
  sessionApproved?: boolean;
}

export interface McpToolCallOutput {
  ok: boolean;
  content: string;
  isError: boolean;
  serverName: string;
  toolName: string;
}

// v2.4.0 Persistent FinOps Usage
export interface LlmUsageRecordInput {
  providerName: string;
  model: string;
  source: string;
  inputTokens: number;
  outputTokens: number;
  cachedTokens?: number;
  estimatedUsd: number;
}

export interface LlmUsageDailyRow {
  day?: string;
  date?: string;
  calls: number;
  inputTokens: number;
  outputTokens: number;
  cachedTokens: number;
  usd: number;
}

export interface LlmUsageModelRow {
  model: string;
  providerName: string;
  calls: number;
  inputTokens: number;
  outputTokens: number;
  cachedTokens: number;
  usd: number;
}

export interface LlmUsageSourceRow {
  source: string;
  calls: number;
  usd: number;
}

export interface LlmUsageSummary {
  totalCalls: number;
  totalInputTokens: number;
  totalOutputTokens: number;
  totalCachedTokens: number;
  totalUsd: number;
  daily: LlmUsageDailyRow[];
  byModel: LlmUsageModelRow[];
  bySource: LlmUsageSourceRow[];
}

// v2.4.0 Structured Runbooks & Postmortem
export type RunbookStepKind =
  | "probe"
  | "assert"
  | "ai_analyze"
  | "approval"
  | "action"
  | "verify"
  | "shell"
  | "k8s"
  | "docker"
  | "mcp";

export interface RunbookStep {
  id: string;
  title: string;
  description?: string;
  kind: RunbookStepKind;
  command?: string;
  prompt?: string;
  expectContains?: string;
  expectedPattern?: string;
  dependsOn?: string[];
  readOnly?: boolean;
  requireApproval?: boolean;
  onFailure?: string;
  mcpServerId?: string;
  mcpToolName?: string;
  mcpArguments?: Record<string, unknown>;
}

export interface RunbookInputVar {
  name: string;
  label?: string;
  defaultValue?: string;
  required?: boolean;
}

export interface StructuredRunbook {
  id: string;
  name: string;
  description: string;
  category: string;
  inputs?: RunbookInputVar[];
  steps: RunbookStep[];
  createdAt?: number;
  updatedAt?: number;
}

export interface StructuredRunbookInput {
  id?: string;
  name: string;
  description: string;
  category: string;
  inputs?: RunbookInputVar[];
  steps: RunbookStep[];
}

export interface PostmortemInput {
  title: string;
  severity: string;
  target?: string;
  runbookName?: string;
  startedAt?: string;
  resolvedAt?: string;
  summary: string;
  rootCause: string;
  steps: Array<{ title: string; kind: string; status: string; output?: string }>;
  timeline?: Array<{ stepId: string; title: string; status: string; timestamp?: string; output: string }>;
  actionsTaken?: string[];
  actionItems?: string[];
  followUps?: string[];
}

// v2.5.0 Zero-Knowledge E2EE Vault & Cross-Device Sync + Update Channels
export type VaultSyncBackend = "none" | "folder" | "git" | "webdav";
export type VaultMergeStrategy = "merge_prefer_remote" | "merge_prefer_local" | "preview";
export type UpdateChannel = "stable" | "beta";

export interface VaultSyncConfig {
  backend: VaultSyncBackend;
  folderPath: string;
  gitRepoPath: string;
  gitBranch: string;
  webdavUrl: string;
  webdavUsername: string;
  hasWebdavPassword: boolean;
  includeCredentials: boolean;
  lastSyncAt: number | null;
  lastSyncStatus: string;
  lastDeviceId: string;
}

export interface VaultSyncConfigInput {
  backend: VaultSyncBackend;
  folderPath?: string;
  gitRepoPath?: string;
  gitBranch?: string;
  webdavUrl?: string;
  webdavUsername?: string;
  webdavPassword?: string | null;
  includeCredentials?: boolean;
}

export interface VaultConflict {
  kind: string;
  name: string;
  localSummary: string;
  remoteSummary: string;
  resolution: string;
}

export interface VaultSyncSummary {
  hostsAdded: number;
  hostsUpdated: number;
  tunnelsMerged: number;
  runbooksMerged: number;
  jobsMerged: number;
  settingsMerged: number;
  credentialsRestored: number;
  conflicts: VaultConflict[];
  message: string;
}

// v2.8.0 E2EE Remote Assist (Relay + Probe)
export type RemoteAssistApproveMode = "none" | "readonly-auto" | "every";
export type RemoteAssistStateKind = "idle" | "connecting" | "waiting" | "connected" | "closed" | "error";

export interface RemoteAssistToolInfo {
  name: string;
  description: string;
  readOnly: boolean;
}

export interface RemoteAssistIdentity {
  publicKey: string;
  fingerprint: string;
}

export interface RemoteAssistDbAlias {
  alias: string;
  engine: string;
}

export interface RemoteAssistNodeInfo {
  serviceServers?: string[];
  peerId: number;
  hostname: string;
  label: string;
  role: string;
  os: string;
  arch: string;
  probeVersion: string;
  sasCode: string;
  probeMode: "readonly" | "standard";
  probeApproveMode: RemoteAssistApproveMode;
  tools: RemoteAssistToolInfo[];
  dbAliases: RemoteAssistDbAlias[];
  logDirs: string[];
  hasDocker: boolean;
  hasKube: boolean;
  hasSshTargets: boolean;
  callCount: number;
  lastRttMs: number | null;
  connectedAtMs: number;
  pendingApprovalTool: string | null;
}

export interface RemoteAssistNodeCallResult {
  peerId: number;
  label: string;
  hostname: string;
  role: string;
  toolName: string;
  ok: boolean;
  isError: boolean;
  content: string;
  durationMs: number;
  approvedBy: string;
}

export interface RemoteAssistStatus {
  roomId?: number;
  externalMcpShare?: string | null;
  externalMcpControl?: boolean;
  externalMcpProposals?: boolean;
  state: RemoteAssistStateKind;
  relayUrl: string;
  pairingCode: string | null;
  sasCode: string | null;
  hostname: string | null;
  os: string | null;
  arch: string | null;
  probeVersion: string | null;
  probeMode: "readonly" | "standard" | null;
  probeApproveMode: RemoteAssistApproveMode | null;
  localApproveMode: RemoteAssistApproveMode;
  ttlSecs: number;
  expiresAtMs: number | null;
  connectedAtMs: number | null;
  tools: RemoteAssistToolInfo[];
  callCount: number;
  lastError: string | null;
  pendingApprovalTool: string | null;
  allowMultiProbe?: boolean;
  maxPeers?: number;
  controllerPublicKey?: string | null;
  controllerFingerprint?: string | null;
  nodes?: RemoteAssistNodeInfo[];
}

export interface RemoteAssistCreateInput {
  relayUrl: string;
  authToken?: string | null;
  ttlSecs?: number;
  localApproveMode?: RemoteAssistApproveMode;
  allowInsecureWs?: boolean;
  allowMultiProbe?: boolean;
  maxPeers?: number;
}

export interface RemoteAssistApprovalNotice {
  id: string;
  tool: string;
  status: string;
  detail: string;
}

export interface RemoteAssistLocalRelayStatus {
  running: boolean;
  bindAddr: string | null;
  wsUrl: string | null;
  lanUrls: string[];
  port: number | null;
  bindLan: boolean;
  controllerLocked: boolean;
  authTokenRequired: boolean;
}
