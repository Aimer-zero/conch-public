import { invoke } from "@tauri-apps/api/core";
import type { KubeScope } from "./kube";

export interface KubeQuickSearchHit {
  uid: string;
  name: string;
  namespace: string;
  resourceKey: string;
  kindLabel: string;
  category: "workloads" | "network" | "config" | "cluster" | string;
  labels: string[];
  createdAt: string;
  score: number;
}

export interface KubeQuickSearchResponse {
  hits: KubeQuickSearchHit[];
  totalIndexed: number;
  totalMatched: number;
  cached: boolean;
  elapsedMs: number;
  skippedKinds: string[];
}

export interface KubeCrdSchemaField {
  key: string;
  fieldType: string;
  description: string;
  enumValues: string[];
  required: boolean;
}

export interface KubeCrdSchemaResponse {
  crdName: string;
  apiVersion: string;
  kind: string;
  /** Map from dotted path (e.g. `spec`, `spec.template`, `spec.rules[]`) to child fields */
  paths: Record<string, KubeCrdSchemaField[]>;
  fieldCount: number;
  cached: boolean;
}

export type ExternalEditorKind = "auto" | "vscode" | "cursor" | "default";

export interface ExternalEditSession {
  editId: string;
  sid: string;
  remotePath: string;
  localPath: string;
  editorCommand: string;
  syncCount: number;
  lastSyncedAt: string | null;
  lastError: string | null;
}

export interface ExternalEditSyncEvent {
  editId: string;
  sid: string;
  remotePath: string;
  status: "synced" | "error" | "stopped";
  message: string;
  syncCount: number;
  timestamp: string;
}

export const parityV2Ipc = {
  kubeQuickSearch: (
    scope: KubeScope,
    opts?: { query?: string; category?: string; limit?: number; refresh?: boolean },
  ) =>
    invoke<KubeQuickSearchResponse>("kube_quick_search", {
      scope,
      query: opts?.query ?? "",
      category: opts?.category ?? "all",
      limit: opts?.limit ?? 60,
      refresh: opts?.refresh ?? false,
    }),

  kubeCrdSchema: (scope: KubeScope, opts: { crdName?: string; apiVersion?: string; kind?: string }) =>
    invoke<KubeCrdSchemaResponse>("kube_crd_schema", {
      scope,
      crdName: opts.crdName ?? null,
      apiVersion: opts.apiVersion ?? null,
      kind: opts.kind ?? null,
    }),

  sftpOpenExternalEditor: (sid: string, path: string, editor: ExternalEditorKind = "auto") =>
    invoke<ExternalEditSession>("sftp_open_external_editor", {
      sid,
      path,
      editor,
    }),

  sftpExternalEditsList: (sid?: string) =>
    invoke<ExternalEditSession[]>("sftp_external_edits_list", {
      sid: sid ?? null,
    }),

  sftpExternalEditStop: (editId: string) => invoke<boolean>("sftp_external_edit_stop", { editId }),
};
