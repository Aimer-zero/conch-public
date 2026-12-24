export type PermissionMode = "confirm" | "inspect" | "authorized";
export interface ResourcePermission {
  kind: "docker" | "compose" | "systemd";
  directory: string;
  names: string[];
  operations: string[];
}
export interface AgentPolicy {
  mode: PermissionMode | null;
  deny: string[];
  resources: ResourcePermission[];
  binding: string | null;
}
export interface AgentPolicies {
  revision: number;
  global: AgentPolicy;
  groups: Record<string, AgentPolicy>;
  hosts: Record<string, AgentPolicy>;
}
export interface EffectivePolicy {
  revision: number;
  mode: PermissionMode;
  source: string;
  deny: string[];
  resources: ResourcePermission[];
  binding: string;
  requiresReconfirmation: boolean;
}
export interface CommandReview {
  ticket: string | null;
  automatic: boolean;
  blocked: string | null;
  policy: EffectivePolicy;
  target: string;
  readOnlyTool?: boolean;
  /** Backend inspection classification; independent of automatic approval. */
  readOnly?: boolean;
}
export const emptyPolicy = (): AgentPolicy => ({ mode: null, deny: [], resources: [], binding: null });

export interface AgentTarget {
  id: string;
  label: string;
  user: string;
  generation: number;
}
