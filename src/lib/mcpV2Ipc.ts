import { invoke } from "@tauri-apps/api/core";
import type { McpStatus } from "./ipc";
import type { HostEnv } from "./pasteGuard";

export type McpAccessLevel = "readonly" | "data_rw" | "full";

export interface McpPolicyPatch {
  accessLevel?: McpAccessLevel;
  allowProposals?: boolean;
  proposalTimeoutSecs?: number;
  allowedEnvs?: string[];
  allowLocalSession?: boolean;
  followSwitchedShell?: boolean;
}

export interface McpStatusV2 extends McpStatus {
  accessLevel?: McpAccessLevel;
  allowProposals?: boolean;
  proposalTimeoutSecs?: number;
  allowedEnvs?: string[];
  allowLocalSession?: boolean;
  followSwitchedShell?: boolean;
}

export interface McpProposalEvent {
  id: string;
  tool: string;
  targetLabel: string;
  env: string;
  command: string;
  diffPreview: string;
  riskLevel: "safe" | "cautious" | "dangerous" | string;
  riskReason: string;
  reason: string;
  expiresAtMs: number;
}

export const DEFAULT_ALLOWED_ENVS = ["dev", "staging", "untagged"] as const;

export function mcpSetPolicy(patch: McpPolicyPatch): Promise<McpStatusV2> {
  return invoke<McpStatusV2>("mcp_set_policy", { patch });
}

export function mcpProposalRespond(id: string, approved: boolean, note?: string | null): Promise<void> {
  return invoke<void>("mcp_proposal_respond", {
    id,
    approved,
    note: note ?? null,
  });
}

export function hostSetEnv(id: number, env: HostEnv): Promise<void> {
  return invoke<void>("host_set_env", { id, env });
}

export function kubeClusterEnvsGet(): Promise<Record<string, HostEnv>> {
  return invoke<Record<string, HostEnv>>("kube_cluster_envs_get");
}

export function kubeClusterEnvSet(key: string, env: HostEnv): Promise<Record<string, HostEnv>> {
  return invoke<Record<string, HostEnv>>("kube_cluster_env_set", { key, env });
}
