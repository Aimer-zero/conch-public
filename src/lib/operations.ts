export type DockerKind = "containers" | "images" | "volumes" | "networks";
export type DockerAction = "start" | "stop" | "restart" | "remove";
export interface DockerRow {
  id: string;
  name: string;
  summary: string;
  detail: string;
  status: string;
}
export interface OpsEntry {
  id: number;
  operation: string;
  target: string;
  outcome: string;
  time: string;
}
export interface HelmRevision {
  revision: number;
  status: string;
  chart: string;
  updated: string;
  description: string;
}
export type HelmAction =
  | { kind: "upgrade" | "install"; chart: string; version: string; values: string }
  | { kind: "rollback"; revision: number }
  | { kind: "uninstall" };
