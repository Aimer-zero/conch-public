import { invoke } from "@tauri-apps/api/core";
import type { VaultSyncSummary } from "./types";

// ── SQL Client Types ────────────────────────────────────────────────────────

export type SqlDbType = "mysql" | "postgres" | "sqlite" | "clickhouse" | "mongodb" | "redis";
export type DbEnvTag = "" | "dev" | "staging" | "prod";

export interface SqlTableIndex {
  name: string;
  columns: string;
  unique: boolean;
  indexType: string;
}

export interface SqlForeignKey {
  name: string;
  column: string;
  refTable: string;
  refColumn: string;
  onDelete: string;
}

export interface SqlTableDdlInfo {
  table: string;
  ddl: string;
  indexes: SqlTableIndex[];
  foreignKeys: SqlForeignKey[];
  elapsedMs: number;
}

export interface DbaMetricItem {
  label: string;
  value: string;
  status: "ok" | "warn" | "danger" | "neutral" | string;
}

export interface DbaInspectResult {
  section: string;
  dbType: string;
  summary: string;
  metrics: DbaMetricItem[];
  columns: string[];
  rows: (string | null)[][];
  elapsedMs: number;
}

export interface SqlSavedQuery {
  id: string;
  connectionId: string;
  title: string;
  sql: string;
  isFavorite: boolean;
  durationMs: number;
  createdAt: string;
}

export interface SqlSavedQueryInput {
  id?: string | null;
  connectionId: string;
  title?: string;
  sql: string;
  isFavorite?: boolean;
  durationMs?: number;
}

export interface MongoFindResult {
  collection: string;
  documents: Record<string, unknown>[];
  totalCount: number;
  limit: number;
  skip: number;
  elapsedMs: number;
}

export interface MongoCommandResult {
  output: unknown;
  elapsedMs: number;
}

export interface RedisDbInfo {
  index: number;
  label: string;
  keys: number;
  expires: number;
}

export interface RedisKeySummary {
  key: string;
  keyType: string;
  ttl: number;
}

export interface RedisScanPage {
  cursor: string;
  keys: RedisKeySummary[];
  elapsedMs: number;
}

export interface RedisEntryItem {
  field: string;
  value: string;
  score?: number;
}

export interface RedisKeyDetail {
  key: string;
  keyType: string;
  ttl: number;
  size: number;
  memoryBytes: number | null;
  stringValue: string | null;
  entries: RedisEntryItem[];
  truncated: boolean;
  elapsedMs: number;
}

export interface RedisMutationInput {
  key: string;
  keyType: string;
  action?: "set" | "add" | "remove" | "rename";
  value?: string;
  field?: string;
  score?: number;
  ttl?: number;
  newKey?: string;
}

export interface RedisCommandResult {
  output: string;
  elapsedMs: number;
  isError: boolean;
}

export interface DbConnectionRecord {
  id: string;
  name: string;
  dbType: SqlDbType;
  host: string;
  port: number;
  username: string;
  databaseName: string;
  filePath: string;
  sslMode: "disable" | "prefer" | "require";
  sshHostId: number | null;
  optionsJson: string;
  createdAt: string;
  updatedAt: string;
  envTag?: DbEnvTag;
  readOnly?: boolean;
  kubeContext?: string;
  kubeNamespace?: string;
  kubeService?: string;
  kubePort?: number;
}

export interface DbConnectionInput {
  id?: string | null;
  name: string;
  dbType: SqlDbType;
  host: string;
  port: number;
  username: string;
  password?: string | null;
  databaseName: string;
  filePath: string;
  sslMode: "disable" | "prefer" | "require";
  sshHostId?: number | null;
  optionsJson?: string;
  envTag?: DbEnvTag;
  readOnly?: boolean;
  kubeContext?: string;
  kubeNamespace?: string;
  kubeService?: string;
  kubePort?: number;
}

export interface SqlTableColumn {
  name: string;
  dataType: string;
  nullable: boolean;
  primaryKey: boolean;
  defaultValue: string | null;
  extra: string;
}

export interface SqlQueryResult {
  columns: string[];
  rows: (string | null)[][];
  affectedRows: number;
  elapsedMs: number;
  truncated: boolean;
  message: string;
}

export interface SqlTablePage {
  table: string;
  columns: SqlTableColumn[];
  rows: (string | null)[][];
  totalRows: number;
  limit: number;
  offset: number;
  elapsedMs: number;
}

export interface SqlTestResult {
  ok: boolean;
  version: string;
  elapsedMs: number;
  message: string;
}

// ── VNC & RDP Types ─────────────────────────────────────────────────────────

export interface VncOptions {
  viewOnly?: boolean;
  scalingMode?: "fit" | "actual";
  quality?: number;
  shared?: boolean;
}

export interface VncSessionInfo {
  sessionId: string;
  wsUrl: string;
  token: string;
  host: string;
  port: number;
  viaSshHostId: number | null;
  password: string;
  connectedAt: string;
}

export interface RdpOptions {
  width?: number;
  height?: number;
  fullscreen?: boolean;
  dynamicResize?: boolean;
  ignoreCert?: boolean;
  clipboard?: boolean;
  audio?: boolean;
  domain?: string;
  sharedFolder?: string;
  gateway?: string;
  extraArgs?: string;
}

export interface RdpSessionInfo {
  sessionId: string;
  host: string;
  port: number;
  clientKind: "freerdp" | "macos-app";
  pid: number | null;
  startedAt: string;
}

export interface RdpClientDetection {
  freerdpBin: string | null;
  macosRdpApp: string | null;
}

// ── Expect Auto-Login Types ─────────────────────────────────────────────────

export interface ExpectRule {
  id: string;
  pattern: string;
  isRegex: boolean;
  send: string;
  appendNewline: boolean;
  maskSecret: boolean;
  delayMs: number;
  maxTriggers: number;
  enabled: boolean;
}

// ── Known Hosts Types ───────────────────────────────────────────────────────

export interface KnownHostEntry {
  host: string;
  port: number;
  fingerprint: string;
  keyType: string;
  updatedAt: string;
}

// ── IPC Functions ───────────────────────────────────────────────────────────

export const ultimateParityIpc = {
  // SQL Database Client
  sqlConnectionList: () => invoke<DbConnectionRecord[]>("sql_connection_list"),
  sqlConnectionSave: (input: DbConnectionInput) =>
    invoke<DbConnectionRecord>("sql_connection_save", { input }),
  sqlConnectionDelete: (id: string) => invoke<boolean>("sql_connection_delete", { id }),
  sqlTestConnection: (connectionId: string) => invoke<SqlTestResult>("sql_test_connection", { connectionId }),
  sqlTestConnectionDraft: (input: DbConnectionInput) =>
    invoke<SqlTestResult>("sql_test_connection_draft", { input }),
  sqlListDatabases: (connectionId: string) => invoke<string[]>("sql_list_databases", { connectionId }),
  sqlListTables: (connectionId: string, database?: string) =>
    invoke<string[]>("sql_list_tables", { connectionId, database: database || null }),
  sqlDescribeTable: (connectionId: string, table: string, database?: string) =>
    invoke<SqlTableColumn[]>("sql_describe_table", {
      connectionId,
      table,
      database: database || null,
    }),
  sqlReadTable: (args: {
    connectionId: string;
    table: string;
    database?: string;
    limit?: number;
    offset?: number;
    orderBy?: string;
    orderDesc?: boolean;
  }) =>
    invoke<SqlTablePage>("sql_read_table", {
      connectionId: args.connectionId,
      table: args.table,
      database: args.database || null,
      limit: args.limit ?? 100,
      offset: args.offset ?? 0,
      orderBy: args.orderBy || null,
      orderDesc: args.orderDesc ?? false,
    }),
  sqlExecuteQuery: (connectionId: string, sql: string, database?: string, allowWrite?: boolean) =>
    invoke<SqlQueryResult>("sql_execute_query", {
      connectionId,
      sql,
      database: database || null,
      ...(allowWrite ? { allowWrite } : {}),
    }),
  sqlInsertRow: (
    connectionId: string,
    table: string,
    values: Record<string, string | null>,
    database?: string,
    allowWrite?: boolean,
  ) =>
    invoke<SqlQueryResult>("sql_insert_row", {
      connectionId,
      table,
      database: database || null,
      values,
      ...(allowWrite ? { allowWrite } : {}),
    }),
  sqlUpdateRow: (
    connectionId: string,
    table: string,
    pkValues: Record<string, string | null>,
    updates: Record<string, string | null>,
    database?: string,
    allowWrite?: boolean,
  ) =>
    invoke<SqlQueryResult>("sql_update_row", {
      connectionId,
      table,
      database: database || null,
      pkValues,
      updates,
      ...(allowWrite ? { allowWrite } : {}),
    }),
  sqlDeleteRow: (
    connectionId: string,
    table: string,
    pkValues: Record<string, string | null>,
    database?: string,
    allowWrite?: boolean,
  ) =>
    invoke<SqlQueryResult>("sql_delete_row", {
      connectionId,
      table,
      database: database || null,
      pkValues,
      ...(allowWrite ? { allowWrite } : {}),
    }),
  sqlTableDdl: (connectionId: string, table: string, database?: string) =>
    invoke<SqlTableDdlInfo>("sql_table_ddl", {
      connectionId,
      table,
      database: database || null,
    }),
  sqlExplainQuery: (
    connectionId: string,
    sql: string,
    database?: string,
    analyze?: boolean,
    allowWrite?: boolean,
  ) =>
    invoke<SqlQueryResult>("sql_explain_query", {
      connectionId,
      sql,
      database: database || null,
      ...(analyze ? { analyze } : {}),
      ...(allowWrite ? { allowWrite } : {}),
    }),
  sqlDbaInspect: (connectionId: string, section: string, database?: string) =>
    invoke<DbaInspectResult>("sql_dba_inspect", {
      connectionId,
      section,
      database: database || null,
    }),
  sqlKillSession: (connectionId: string, pid: number, confirm: boolean) =>
    invoke<string>("sql_kill_session", { connectionId, pid, confirm }),
  sqlSavedQueryList: (connectionId?: string) =>
    invoke<SqlSavedQuery[]>("sql_saved_query_list", { connectionId: connectionId || null }),
  sqlSavedQuerySave: (input: SqlSavedQueryInput) => invoke<SqlSavedQuery>("sql_saved_query_save", { input }),
  sqlSavedQueryDelete: (id: string) => invoke<boolean>("sql_saved_query_delete", { id }),

  // Redis Key-Value Client (Direct / TLS / SSH Tunnel)
  redisListDatabases: (connectionId: string) =>
    invoke<RedisDbInfo[]>("redis_list_databases", { connectionId }),
  redisScanKeys: (connectionId: string, db: number, cursor?: string, pattern?: string, count?: number) =>
    invoke<RedisScanPage>("redis_scan_keys", {
      connectionId,
      db,
      cursor: cursor ?? "0",
      pattern: pattern ?? "*",
      count: count ?? 100,
    }),
  redisGetKey: (connectionId: string, db: number, key: string) =>
    invoke<RedisKeyDetail>("redis_get_key", { connectionId, db, key }),
  redisSetKey: (connectionId: string, db: number, input: RedisMutationInput) =>
    invoke<string>("redis_set_key", { connectionId, db, input }),
  redisDeleteKey: (connectionId: string, db: number, key: string) =>
    invoke<number>("redis_delete_key", { connectionId, db, key }),
  redisSetTtl: (connectionId: string, db: number, key: string, ttlSecs: number) =>
    invoke<boolean>("redis_set_ttl", { connectionId, db, key, ttlSecs }),
  redisExecuteCommand: (connectionId: string, db: number, command: string) =>
    invoke<RedisCommandResult>("redis_execute_command", { connectionId, db, command }),

  // MongoDB Wire-Protocol Client (Direct / TLS / SSH Tunnel)
  mongoFindDocuments: (args: {
    connectionId: string;
    collection: string;
    database?: string;
    filter?: Record<string, unknown>;
    sort?: Record<string, unknown>;
    limit?: number;
    skip?: number;
  }) =>
    invoke<MongoFindResult>("mongo_find", {
      connectionId: args.connectionId,
      collection: args.collection,
      database: args.database || null,
      filter: args.filter ?? {},
      sort: args.sort ?? null,
      limit: args.limit ?? 50,
      skip: args.skip ?? 0,
    }),
  mongoInsertDocument: (
    connectionId: string,
    collection: string,
    document: Record<string, unknown>,
    database?: string,
  ) =>
    invoke<MongoCommandResult>("mongo_insert_document", {
      connectionId,
      collection,
      database: database || null,
      document,
    }),
  mongoUpdateDocument: (
    connectionId: string,
    collection: string,
    filter: Record<string, unknown>,
    update: Record<string, unknown>,
    database?: string,
  ) =>
    invoke<MongoCommandResult>("mongo_update_document", {
      connectionId,
      collection,
      database: database || null,
      filter,
      update,
    }),
  mongoDeleteDocument: (
    connectionId: string,
    collection: string,
    filter: Record<string, unknown>,
    database?: string,
  ) =>
    invoke<MongoCommandResult>("mongo_delete_document", {
      connectionId,
      collection,
      database: database || null,
      filter,
    }),
  mongoRunCommand: (connectionId: string, command: Record<string, unknown>, database?: string) =>
    invoke<MongoCommandResult>("mongo_run_command", {
      connectionId,
      database: database || null,
      command,
    }),

  // VNC & RDP Remote Desktop
  vncSessionCreate: (hostId: number, sessionId?: string) =>
    invoke<VncSessionInfo>("vnc_session_create", { hostId, sessionId: sessionId || null }),
  vncSessionClose: (sessionId: string) => invoke<boolean>("vnc_session_close", { sessionId }),
  vncSessionInfo: (sessionId: string) => invoke<VncSessionInfo | null>("vnc_session_info", { sessionId }),

  rdpDetectClients: () => invoke<RdpClientDetection>("rdp_detect_clients"),
  connectRdp: (hostId: number, sessionId?: string) =>
    invoke<RdpSessionInfo>("connect_rdp", { hostId, sessionId: sessionId || null }),
  disconnectRdp: (sessionId: string) => invoke<boolean>("disconnect_rdp", { sessionId }),
  rdpListSessions: () => invoke<RdpSessionInfo[]>("rdp_list_sessions"),

  // Known Hosts Manager
  knownHostList: () => invoke<KnownHostEntry[]>("known_host_list"),
  knownHostDelete: (host: string, port: number) => invoke<boolean>("known_host_delete", { host, port }),
  knownHostClear: () => invoke<number>("known_host_clear"),

  // WebDAV Multi-Snapshot Restore & Delete
  vaultWebdavPullRecord: (recordName: string, passphrase: string, mode?: string) =>
    invoke<VaultSyncSummary>("vault_webdav_pull_record", {
      recordName,
      passphrase,
      mode: mode ?? "merge",
    }),
  vaultWebdavDeleteRecord: (recordName: string) => invoke<void>("vault_webdav_delete_record", { recordName }),

  // Docker-over-SSH native file picker download/upload
  dockerContainerDownloadWithDialog: (
    context: string,
    engine: string,
    containerId: string,
    remotePath: string,
  ) =>
    invoke<string | null>("docker_container_download_with_dialog", {
      context,
      engine,
      containerId,
      remotePath,
    }),
  dockerContainerUploadWithDialog: (
    context: string,
    engine: string,
    containerId: string,
    remoteDir: string,
  ) =>
    invoke<string | null>("docker_container_upload_with_dialog", {
      context,
      engine,
      containerId,
      remoteDir,
    }),

  // System Tray / Window Control & SFTP Line Mode
  appHideToTray: () => invoke<void>("app_hide_to_tray"),
  showMainWindow: () => invoke<void>("show_main_window"),
  appQuit: () => invoke<void>("app_quit"),
  sftpSetLineMode: (ascii: boolean) => invoke<boolean>("sftp_set_line_mode", { ascii }),
  sftpGetLineMode: () => invoke<boolean>("sftp_get_line_mode"),
  connectionDiagnosticRecord: (sessionId: string, phase: string, status: string, message: string) =>
    invoke<void>("connection_diagnostic_record", { sessionId, phase, status, message }),
  connectionDiagnosticFinish: (sessionId: string, success: boolean, error?: string) =>
    invoke<void>("connection_diagnostic_finish", {
      sessionId,
      success,
      error: error ?? null,
    }),
};
