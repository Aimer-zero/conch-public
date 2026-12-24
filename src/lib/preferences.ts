import type { ProviderProtocol } from "./types";
export interface Profile {
  name: string;
  base_url: string;
  model: string;
  protocol?: ProviderProtocol;
  api_version?: string;
  proxy_url?: string;
  prompt_caching?: boolean;
}
export interface Rule {
  kind: "confirm" | "deny" | "allow";
  pattern: string;
}
export interface BackupPreview {
  added: number;
  skipped: number;
  preferences: string[];
  hosts: { alias: string; host: string; port: number; username: string }[];
}
export interface AuditRow {
  id: number;
  sessionId: number;
  command: string;
  level: string;
  reason: string;
  action: string;
  createdAt: string;
}
