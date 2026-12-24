import { invoke } from "@tauri-apps/api/core";

export interface CredentialRecord {
  id: string;
  name: string;
  credentialType: "password" | "key";
  username: string;
  keyPath: string;
  certificatePath: string;
  syncEnabled: boolean;
  createdAt: string;
  updatedAt: string;
}

export interface CredentialInput {
  id?: string;
  name: string;
  credentialType: "password" | "key";
  username?: string;
  keyPath?: string;
  certificatePath?: string;
  syncEnabled?: boolean;
  password?: string | null;
  passphrase?: string | null;
}

export interface SnippetGroup {
  id: string;
  name: string;
  parentId: string;
  sortOrder: number;
  createdAt: string;
  updatedAt: string;
}

export interface SnippetParamDef {
  name: string;
  label?: string;
  defaultValue?: string;
  description?: string;
}

export interface SnippetItem {
  id: string;
  name: string;
  content: string;
  description: string;
  groupId: string;
  tags: string[];
  params: SnippetParamDef[];
  createdAt: string;
  updatedAt: string;
}

export interface NoteGroup {
  id: string;
  name: string;
  parentId: string;
  sortOrder: number;
  createdAt: string;
  updatedAt: string;
}

export interface NoteRecord {
  id: string;
  title: string;
  content: string;
  plainText: string;
  groupId: string;
  hostId: number | null;
  noteType: "markdown" | "richtext";
  tags: string[];
  createdAt: string;
  updatedAt: string;
}

export interface DiagnosticEvent {
  ts: number;
  elapsedMs: number;
  level: string;
  phase: string;
  message: string;
  details?: string;
}

export interface ConnectionDiagnosticReport {
  version: number;
  id: string;
  target: string;
  label: string;
  startedAt: number;
  endedAt?: number | null;
  durationMs: number;
  outcome: string;
  finalReason?: string | null;
  lastError?: string | null;
  eventCountTotal: number;
  eventsTruncated: boolean;
  truncatedEventCount: number;
  summary: string;
  events: DiagnosticEvent[];
}

export interface PingHostResult {
  host: string;
  reachable: boolean;
  latencyMs: number | null;
  method: string;
  message: string;
}

export interface LargeFileEntry {
  path: string;
  sizeBytes: number;
  protected: boolean;
}

export interface Osc7Diagnosis {
  shell: string;
  rcFile: string;
  installed: boolean;
  summary: string;
}

export interface SerialPortInfo {
  path: string;
  name: string;
  kind: string;
}

export interface SerialConfig {
  portName: string;
  baudRate: number;
  dataBits: number;
  stopBits: number;
  parity: "none" | "odd" | "even";
  flowControl: "none" | "software" | "hardware";
  dtr: boolean;
  rts: boolean;
  encoding: string;
}

export interface SerialModemStatus {
  dtr: boolean;
  rts: boolean;
  cts: boolean;
  dsr: boolean;
  dcd: boolean;
  ri: boolean;
  baudRate: number;
  portName: string;
}

export interface ContainerFsEntry {
  name: string;
  path: string;
  kind: "dir" | "file" | "other";
  size: number;
  mtime: number;
  permissions: string;
}

export interface ContainerFileContent {
  path: string;
  dataBase64: string;
  text: string | null;
  truncated: boolean;
  size: number;
}

export interface WebdavRecordSummary {
  name: string;
  href: string;
  sizeBytes?: number | null;
  lastModified?: string | null;
}

export const SUPPORTED_TERMINAL_ENCODINGS = [
  "UTF-8",
  "GBK",
  "GB2312",
  "GB18030",
  "BIG5",
  "Shift_JIS",
  "EUC-JP",
  "EUC-KR",
  "ISO-8859-1",
] as const;

export const shellParityIpc = {
  // SSH Session Encoding, Multiplex Clone & Diagnostics
  sessionSetEncoding: (sid: string, encoding: string) =>
    invoke<string>("session_set_encoding", { sid, encoding }),
  sessionCloneSsh: (sourceSid: string, newSid: string, cols?: number, rows?: number, initialCwd?: string) =>
    invoke<void>("session_clone_ssh", {
      sourceSid,
      newSid,
      ...(cols ? { cols } : {}),
      ...(rows ? { rows } : {}),
      ...(initialCwd ? { initialCwd } : {}),
    }),
  sshDiagnosticReport: (sid: string) =>
    invoke<ConnectionDiagnosticReport | null>("ssh_diagnostic_report", { sid }),
  pingHost: (host: string, port?: number) =>
    invoke<PingHostResult>("ping_host", { host, ...(port ? { port } : {}) }),

  // Reusable Credentials Library
  credentialList: () => invoke<CredentialRecord[]>("credential_list"),
  credentialSave: (input: CredentialInput) => invoke<CredentialRecord>("credential_save", { input }),
  credentialDelete: (id: string) => invoke<boolean>("credential_delete", { id }),

  // Hierarchical Multi-Line Snippets
  snippetGroupList: () => invoke<SnippetGroup[]>("snippet_group_list"),
  snippetGroupSave: (input: { id?: string; name: string; parentId?: string; sortOrder?: number }) =>
    invoke<SnippetGroup>("snippet_group_save", { input }),
  snippetGroupDelete: (id: string) => invoke<boolean>("snippet_group_delete", { id }),
  snippetItemList: () => invoke<SnippetItem[]>("snippet_item_list"),
  snippetItemSave: (input: {
    id?: string;
    name: string;
    content: string;
    description?: string;
    groupId?: string;
    tags?: string[];
    params?: SnippetParamDef[];
  }) => invoke<SnippetItem>("snippet_item_save", { input }),
  snippetItemDelete: (id: string) => invoke<boolean>("snippet_item_delete", { id }),

  // Nested Notes
  noteGroupList: () => invoke<NoteGroup[]>("note_group_list"),
  noteGroupSave: (input: { id?: string; name: string; parentId?: string; sortOrder?: number }) =>
    invoke<NoteGroup>("note_group_save", { input }),
  noteGroupDelete: (id: string) => invoke<boolean>("note_group_delete", { id }),
  noteList: (hostId?: number) => invoke<NoteRecord[]>("note_list", hostId != null ? { hostId } : {}),
  noteSave: (input: {
    id?: string;
    title: string;
    content: string;
    plainText?: string;
    groupId?: string;
    hostId?: number | null;
    noteType?: "markdown" | "richtext";
    tags?: string[];
  }) => invoke<NoteRecord>("note_save", { input }),
  noteDelete: (id: string) => invoke<boolean>("note_delete", { id }),

  // SFTP Upgrades (Live Pause/Resume, Transfer Mode, Large Files, Clean, Chown, Symlink, Archive Cancel, OSC 7)
  sftpPause: (id: string) => invoke<boolean>("sftp_pause", { id }),
  sftpResume: (id: string) => invoke<boolean>("sftp_resume", { id }),
  sftpSetTransferMode: (performance: boolean) => invoke<boolean>("sftp_set_transfer_mode", { performance }),
  sftpGetTransferMode: () => invoke<boolean>("sftp_get_transfer_mode"),
  sftpArchiveCancel: (sid: string, opId: string) => invoke<void>("sftp_archive_cancel", { sid, opId }),
  sftpChown: (sid: string, path: string, owner: string) => invoke<void>("sftp_chown", { sid, path, owner }),
  sftpSymlink: (sid: string, target: string, linkPath: string) =>
    invoke<void>("sftp_symlink", { sid, target, linkPath }),
  scanLargeFiles: (sid: string, searchPaths?: string[], minSizeMb?: number, topN?: number) =>
    invoke<LargeFileEntry[]>("scan_large_files", {
      sid,
      ...(searchPaths ? { searchPaths } : {}),
      ...(minSizeMb ? { minSizeMb } : {}),
      ...(topN ? { topN } : {}),
    }),
  cleanFile: (sid: string, filePath: string, action: "truncate" | "delete") =>
    invoke<string>("clean_file", { sid, filePath, action }),
  sftpOsc7Diagnose: (sid: string) => invoke<Osc7Diagnosis>("sftp_osc7_diagnose", { sid }),
  sftpOsc7Install: (sid: string) => invoke<string>("sftp_osc7_install", { sid }),

  // Monitor Kill Process
  monitorKillProcess: (sid: string, pid: number, force = false) =>
    invoke<string>("monitor_kill_process", { sid, pid, force }),

  // Recording Import / Plain Text / GIF Save
  recordingImport: (sourcePath?: string) =>
    invoke<{ id: string; title: string; timestamp: number; bytes: number } | null>(
      "recording_import",
      sourcePath ? { sourcePath } : {},
    ),
  recordingExportText: (id: string) => invoke<string | null>("recording_export_text", { id }),
  recordingExportGifBytes: (id: string, bytes: number[]) =>
    invoke<string | null>("recording_export_gif_bytes", { id, bytes }),

  // WebDAV Test & Records
  vaultWebdavTest: (url?: string, username?: string, password?: string) =>
    invoke<string>("vault_webdav_test", {
      ...(url ? { url } : {}),
      ...(username ? { username } : {}),
      ...(password ? { password } : {}),
    }),
  vaultWebdavList: () => invoke<WebdavRecordSummary[]>("vault_webdav_list"),

  // Serial Terminal
  serialListPorts: () => invoke<SerialPortInfo[]>("serial_list_ports"),
  serialOpen: (sid: string, config: SerialConfig) => invoke<void>("serial_open", { sid, config }),
  serialWriteBinary: (sid: string, bytes: number[]) => invoke<void>("serial_write_binary", { sid, bytes }),
  serialSetDtr: (sid: string, value: boolean) => invoke<void>("serial_set_dtr", { sid, value }),
  serialSetRts: (sid: string, value: boolean) => invoke<void>("serial_set_rts", { sid, value }),
  serialSendBreak: (sid: string) => invoke<void>("serial_send_break", { sid }),
  serialGetStatus: (sid: string) => invoke<SerialModemStatus>("serial_get_status", { sid }),

  // Docker-over-SSH (and Local) Container Filesystem Manager
  dockerContainerListDir: (context: string, container: string, path: string) =>
    invoke<ContainerFsEntry[]>("docker_container_list_dir", { context, container, path }),
  dockerContainerReadFile: (context: string, container: string, path: string, maxBytes?: number) =>
    invoke<ContainerFileContent>("docker_container_read_file", {
      context,
      container,
      path,
      ...(maxBytes ? { maxBytes } : {}),
    }),
  dockerContainerWriteFile: (context: string, container: string, path: string, dataBase64: string) =>
    invoke<void>("docker_container_write_file", { context, container, path, dataBase64 }),
  dockerContainerCreateFile: (context: string, container: string, path: string) =>
    invoke<void>("docker_container_create_file", { context, container, path }),
  dockerContainerMkdir: (context: string, container: string, path: string) =>
    invoke<void>("docker_container_mkdir", { context, container, path }),
  dockerContainerRenamePath: (context: string, container: string, from: string, to: string) =>
    invoke<void>("docker_container_rename_path", { context, container, from, to }),
  dockerContainerRemovePath: (context: string, container: string, path: string) =>
    invoke<void>("docker_container_remove_path", { context, container, path }),
  dockerContainerSetPermissions: (context: string, container: string, path: string, permissions: string) =>
    invoke<void>("docker_container_set_permissions", { context, container, path, permissions }),
  dockerContainerUploadFile: (context: string, container: string, localPath: string, containerPath: string) =>
    invoke<number>("docker_container_upload_file", {
      context,
      container,
      localPath,
      containerPath,
    }),
  dockerContainerDownloadFile: (
    context: string,
    container: string,
    containerPath: string,
    localPath: string,
  ) =>
    invoke<number>("docker_container_download_file", {
      context,
      container,
      containerPath,
      localPath,
    }),
};
