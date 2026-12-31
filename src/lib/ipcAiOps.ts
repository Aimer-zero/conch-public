import { invoke } from "@tauri-apps/api/core";
import type {
  LlmUsageRecordInput,
  LlmUsageSummary,
  McpClientServer,
  McpClientServerInput,
  McpRemoteTool,
  McpToolCallOutput,
  PostmortemInput,
  RemoteAssistApproveMode,
  RemoteAssistCreateInput,
  RemoteAssistIdentity,
  RemoteAssistLocalRelayStatus,
  RemoteAssistNodeCallResult,
  RemoteAssistStatus,
  RunbookStep,
  StructuredRunbook,
  StructuredRunbookInput,
} from "./types";

function toBackendStep(step: RunbookStep): RunbookStep {
  const backendKind =
    step.kind === "probe" || step.kind === "assert" || step.kind === "action" || step.kind === "verify"
      ? "shell"
      : step.kind;
  const readOnly =
    step.readOnly ??
    (step.kind === "probe" || step.kind === "assert" || step.kind === "verify" || step.kind === "ai_analyze");
  return {
    ...step,
    kind: backendKind,
    command: step.command ?? step.prompt ?? "",
    readOnly,
    requireApproval: step.requireApproval ?? (step.kind === "approval" || step.kind === "action"),
    ...(step.expectContains && !step.expectedPattern ? { expectedPattern: step.expectContains } : {}),
  };
}

export const ipcAiOps = {
  // External MCP Client
  mcpClientList: () => invoke<McpClientServer[]>("mcp_client_list"),
  mcpClientSave: (input: McpClientServerInput) => invoke<McpClientServer>("mcp_client_save", { input }),
  mcpClientDelete: (id: string) => invoke<boolean>("mcp_client_delete", { id }),
  mcpClientDiscover: (id: string) => invoke<McpRemoteTool[]>("mcp_client_discover", { id }),
  mcpClientListAllTools: () => invoke<McpRemoteTool[]>("mcp_client_list_all_tools"),
  mcpClientCallTool: (serverId: string, toolName: string, args: Record<string, unknown>, approved = false) =>
    invoke<McpToolCallOutput>("mcp_client_call_tool", {
      serverId,
      toolName,
      arguments: args,
      approved: Boolean(approved),
    }),

  // Persistent FinOps Usage
  llmUsageRecord: (input: LlmUsageRecordInput) => invoke<void>("llm_usage_record", { input }),
  llmUsageSummary: (days?: number) =>
    invoke<LlmUsageSummary>("llm_usage_summary", {
      ...(days !== undefined ? { days } : {}),
    }),
  llmUsageExportCsv: (days?: number) =>
    invoke<string | null>("llm_usage_export_csv", {
      ...(days !== undefined ? { days } : {}),
    }),
  llmUsageClear: () => invoke<void>("llm_usage_clear"),

  // Structured Runbooks & Postmortem
  runbookList: () => invoke<StructuredRunbook[]>("runbook_list"),
  runbookSave: (input: StructuredRunbookInput) =>
    invoke<StructuredRunbook>("runbook_save", {
      runbook: {
        ...input,
        id: input.id ?? "",
        steps: input.steps.map(toBackendStep),
      },
    }),
  runbookDelete: (id: string) => invoke<void>("runbook_delete", { id }),
  runbookGeneratePostmortem: (input: PostmortemInput) =>
    invoke<string>("runbook_generate_postmortem", { input }),

  // E2EE Remote Assist
  remoteAssistBundledProbes: () =>
    invoke<{ windows: boolean; macos: boolean; linux: boolean }>("remote_assist_bundled_probes"),
  exportWindowsAssistInvitation: (
    invitation: {
      version: number;
      code: string;
      relay: string;
      trustKey: string;
      expiresAtMs: number;
      offerReadonlyAuto?: boolean;
      offerDesktop?: boolean;
      allowInsecureWs: boolean;
      logDirs: string[];
      dbEnv: string[];
      sshTargets: string[];
      docker: boolean;
      kube: boolean;
      label: string;
      role: string;
    } | null,
    targetOs?: "windows" | "macos" | "linux",
  ) =>
    invoke<string | null>("export_windows_assist_invitation", {
      invitation,
      ...(targetOs && targetOs !== "windows" ? { targetOs } : {}),
    }),
  remoteAssistIdentity: () => invoke<RemoteAssistIdentity>("remote_assist_identity"),
  remoteAssistCreate: (input: RemoteAssistCreateInput) =>
    invoke<RemoteAssistStatus>("remote_assist_create", {
      input: {
        relayUrl: input.relayUrl,
        ...(input.authToken ? { authToken: input.authToken } : {}),
        ...(input.ttlSecs !== undefined ? { ttlSecs: input.ttlSecs } : {}),
        ...(input.localApproveMode !== undefined ? { localApproveMode: input.localApproveMode } : {}),
        ...(input.allowInsecureWs ? { allowInsecureWs: true } : {}),
        ...(input.allowMultiProbe !== undefined ? { allowMultiProbe: input.allowMultiProbe } : {}),
        ...(input.maxPeers !== undefined ? { maxPeers: input.maxPeers } : {}),
      },
    }),
  remoteAssistSetExternalMcp: (
    roomId: number,
    enabled: boolean,
    allowControl?: boolean,
    allowProposals?: boolean,
  ) =>
    invoke<RemoteAssistStatus>("remote_assist_set_external_mcp", {
      roomId,
      enabled,
      ...(allowControl !== undefined ? { allowControl } : {}),
      ...(allowProposals !== undefined ? { allowProposals } : {}),
    }),
  remoteAssistStatus: () => invoke<RemoteAssistStatus>("remote_assist_status"),
  remoteAssistSetLocalApprove: (mode: RemoteAssistApproveMode) =>
    invoke<RemoteAssistStatus>("remote_assist_set_local_approve", { mode }),
  remoteAssistCallNode: (
    peerId: number | null | undefined,
    toolName: string,
    args: Record<string, unknown>,
    approved = false,
  ) =>
    invoke<RemoteAssistNodeCallResult>("remote_assist_call_node", {
      ...(peerId != null ? { peerId } : {}),
      toolName,
      arguments: args,
      approved: Boolean(approved),
    }),
  remoteAssistFanout: (
    peerIds: number[] | null | undefined,
    toolName: string,
    args: Record<string, unknown>,
    approved = false,
  ) =>
    invoke<RemoteAssistNodeCallResult[]>("remote_assist_fanout", {
      ...(peerIds?.length ? { peerIds } : {}),
      toolName,
      arguments: args,
      approved: Boolean(approved),
    }),
  remoteAssistKickNode: (peerId: number) => invoke<RemoteAssistStatus>("remote_assist_kick_node", { peerId }),
  remoteAssistDisconnect: () => invoke<RemoteAssistStatus>("remote_assist_disconnect"),
  remoteAssistLocalRelayStatus: () =>
    invoke<RemoteAssistLocalRelayStatus>("remote_assist_local_relay_status"),
  remoteAssistLocalRelayStart: (opts?: {
    bindLan?: boolean;
    port?: number | null;
    authToken?: string | null;
  }) =>
    invoke<RemoteAssistLocalRelayStatus>("remote_assist_local_relay_start", {
      ...(opts?.bindLan !== undefined ? { bindLan: opts.bindLan } : {}),
      ...(opts?.port != null ? { port: opts.port } : {}),
      ...(opts?.authToken ? { authToken: opts.authToken } : {}),
    }),
  remoteAssistLocalRelayStop: () => invoke<RemoteAssistLocalRelayStatus>("remote_assist_local_relay_stop"),
};
