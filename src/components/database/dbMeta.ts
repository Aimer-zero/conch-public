import type { SqlDbType, SqlTableColumn } from "../../lib/ultimateParityIpc";

export type DbEnv = "local" | "dev" | "staging" | "prod";
export type DbMcpAccess = "inherit" | "readonly" | "readwrite" | "disabled";

export interface DbConnectionMeta {
  env: DbEnv;
  readOnly: boolean;
  mcpAccess: DbMcpAccess;
}

export interface QueryHistoryEntry {
  id: string;
  connId: string;
  connName: string;
  db: string;
  sql: string;
  elapsedMs: number;
  rowCount: number;
  error?: string;
  ts: number;
}

export interface SavedSqlSnippet {
  id: string;
  name: string;
  sql: string;
  dbType?: SqlDbType;
}

const HISTORY_KEY = "conch.db.queryHistory.v1";
const SNIPPETS_KEY = "conch.db.snippets.v1";
const MAX_HISTORY = 60;

export const DB_ENV_STYLE: Record<DbEnv, { short: string; dot: string; badge: string }> = {
  prod: {
    short: "PROD",
    dot: "bg-danger",
    badge: "border-danger/35 bg-danger/10 text-danger",
  },
  staging: {
    short: "STG",
    dot: "bg-warn",
    badge: "border-warn/35 bg-warn/10 text-warn",
  },
  dev: {
    short: "DEV",
    dot: "bg-ok",
    badge: "border-ok/35 bg-ok/10 text-ok",
  },
  local: {
    short: "LOCAL",
    dot: "bg-neutral-400",
    badge: "border-edge bg-raised text-neutral-300",
  },
};

export function parseDbMeta(optionsJson?: string | null): DbConnectionMeta {
  try {
    const raw = optionsJson ? JSON.parse(optionsJson) : {};
    const envRaw = typeof raw?.env === "string" ? raw.env.toLowerCase() : "";
    const env: DbEnv =
      envRaw === "prod" || envRaw === "staging" || envRaw === "dev" || envRaw === "local" ? envRaw : "dev";
    const mcpRaw = typeof raw?.mcpAccess === "string" ? raw.mcpAccess.toLowerCase() : "";
    const mcpAccess: DbMcpAccess =
      mcpRaw === "disabled" || mcpRaw === "readonly" || mcpRaw === "readwrite" || mcpRaw === "inherit"
        ? mcpRaw
        : "inherit";
    const readOnly = typeof raw?.readOnly === "boolean" ? raw.readOnly : env === "prod";
    return { env, readOnly, mcpAccess };
  } catch {
    return { env: "dev", readOnly: false, mcpAccess: "inherit" };
  }
}

export function patchDbMetaJson(
  optionsJson: string | null | undefined,
  patch: Partial<DbConnectionMeta>,
): string {
  let obj: Record<string, unknown> = {};
  try {
    const parsed = optionsJson ? JSON.parse(optionsJson) : {};
    if (parsed && typeof parsed === "object" && !Array.isArray(parsed)) {
      obj = { ...parsed };
    }
  } catch {
    obj = {};
  }
  const merged = { ...parseDbMeta(optionsJson), ...patch };
  obj.env = merged.env;
  obj.readOnly = merged.readOnly;
  obj.mcpAccess = merged.mcpAccess;
  return JSON.stringify(obj);
}

/**
 * Frontend guard matching Rust's read-only SQL classification:
 * rejects mutating DDL/DML and stacked multi-statements when Read-Only Lock is active.
 */
export function isWriteSqlStatement(sql: string): boolean {
  const stripped = sql
    .replace(/\/\*[\s\S]*?\*\//g, " ")
    .replace(/--[^\n]*/g, " ")
    .trim();
  if (!stripped) return false;
  // Block stacked statements (semicolon followed by non-whitespace)
  const withoutStrings = stripped.replace(/'(?:''|[^'])*'/g, "''").replace(/"(?:""|[^"])*"/g, '""');
  const trimmedSemi = withoutStrings.replace(/;+\s*$/, "");
  if (trimmedSemi.includes(";")) return true;
  const firstWord = trimmedSemi.match(/^[a-zA-Z_]+/)?.[0]?.toUpperCase() ?? "";
  if (["SELECT", "SHOW", "DESCRIBE", "DESC", "EXPLAIN", "PRAGMA", "VALUES"].includes(firstWord)) {
    if (firstWord === "PRAGMA" && trimmedSemi.includes("=")) return true;
    return false;
  }
  if (firstWord === "WITH") {
    // Reject writable CTEs (WITH ... INSERT/UPDATE/DELETE/MERGE)
    return /\b(INSERT|UPDATE|DELETE|MERGE|CREATE|ALTER|DROP|TRUNCATE|REPLACE)\b/i.test(trimmedSemi);
  }
  return true;
}

export function wrapExplainSql(sql: string, dbType: SqlDbType): string {
  const trimmed = sql.trim().replace(/^EXPLAIN(\s+QUERY\s+PLAN|\s+ANALYZE)?\s+/i, "");
  if (!trimmed) return sql;
  if (dbType === "sqlite") return `EXPLAIN QUERY PLAN ${trimmed}`;
  return `EXPLAIN ${trimmed}`;
}

export function buildCreateTablePreview(tableName: string, cols: SqlTableColumn[]): string {
  if (!tableName || cols.length === 0) return "";
  const lines = cols.map((col) => {
    const parts = [`  ${col.name}`, col.dataType || "TEXT"];
    if (!col.nullable) parts.push("NOT NULL");
    if (col.defaultValue !== null && col.defaultValue !== "") {
      parts.push(`DEFAULT ${col.defaultValue}`);
    }
    if (col.primaryKey) parts.push("PRIMARY KEY");
    if (col.extra) parts.push(`/* ${col.extra} */`);
    return parts.join(" ");
  });
  return `CREATE TABLE ${tableName} (\n${lines.join(",\n")}\n);`;
}

export interface DdlColumnDraft {
  name: string;
  dataType: string;
  nullable: boolean;
  primaryKey: boolean;
  defaultValue: string;
}

function quoteIdentForDialect(ident: string, dbType: SqlDbType): string {
  const clean = ident.trim();
  if (!clean) return '""';
  if (dbType === "mysql" || dbType === "clickhouse") {
    return clean
      .split(".")
      .map((part) => `\`${part.replace(/`/g, "``")}\``)
      .join(".");
  }
  return clean
    .split(".")
    .map((part) => `"${part.replace(/"/g, '""')}"`)
    .join(".");
}

function escapeSqlDumpValue(val: string | null, dbType: SqlDbType): string {
  if (val === null) return "NULL";
  if (dbType === "mysql" || dbType === "clickhouse") {
    const escaped = val
      .replace(/\\/g, "\\\\")
      .replace(/'/g, "\\'")
      .replace(/\r/g, "\\r")
      .replace(/\n/g, "\\n");
    return `'${escaped}'`;
  }
  return `'${val.replace(/'/g, "''")}'`;
}

/**
 * Generate a portable dialect-aware SQL INSERT dump script from table or query rows.
 */
export function buildSqlInsertDump(
  tableName: string,
  columns: string[],
  rows: (string | null)[][],
  dbType: SqlDbType,
): string {
  const target = quoteIdentForDialect(tableName.trim() || "exported_rows", dbType);
  const quotedCols = columns.map((c) => quoteIdentForDialect(c, dbType)).join(", ");
  const header = [
    `-- Conch SQL Dump (${dbType.toUpperCase()})`,
    `-- Table: ${tableName || "exported_rows"} | Rows: ${rows.length}`,
    "",
  ];
  const stmts = rows.map((row) => {
    const vals = columns.map((_, idx) => escapeSqlDumpValue(row[idx] ?? null, dbType)).join(", ");
    return `INSERT INTO ${target} (${quotedCols}) VALUES (${vals});`;
  });
  return [...header, ...stmts, ""].join("\n");
}

/**
 * Generate dialect-aware CREATE TABLE DDL for Visual Table Designer.
 */
export function buildCreateTableDdl(
  tableName: string,
  columns: DdlColumnDraft[],
  dbType: SqlDbType,
  clickhouseEngine = "MergeTree()",
): string {
  const validCols = columns.filter((c) => c.name.trim().length > 0);
  if (!tableName.trim() || validCols.length === 0) return "";
  const target = quoteIdentForDialect(tableName, dbType);
  const pkCols = validCols.filter((c) => c.primaryKey).map((c) => quoteIdentForDialect(c.name, dbType));

  const lines = validCols.map((c) => {
    const colName = quoteIdentForDialect(c.name, dbType);
    let colType = c.dataType.trim() || (dbType === "clickhouse" ? "String" : "TEXT");
    if (dbType === "clickhouse" && c.nullable && !/^Nullable\(/i.test(colType)) {
      colType = `Nullable(${colType})`;
    }
    const parts = [`  ${colName}`, colType];
    if (dbType !== "clickhouse" && !c.nullable) parts.push("NOT NULL");
    if (c.defaultValue.trim()) parts.push(`DEFAULT ${c.defaultValue.trim()}`);
    if (pkCols.length === 1 && c.primaryKey && dbType !== "clickhouse") {
      parts.push("PRIMARY KEY");
    }
    return parts.join(" ");
  });

  if (pkCols.length > 1 && dbType !== "clickhouse") {
    lines.push(`  PRIMARY KEY (${pkCols.join(", ")})`);
  }

  if (dbType === "clickhouse") {
    const orderBy = pkCols.length > 0 ? pkCols.join(", ") : quoteIdentForDialect(validCols[0].name, dbType);
    return `CREATE TABLE ${target} (\n${lines.join(",\n")}\n)\nENGINE = ${clickhouseEngine}\nORDER BY (${orderBy});`;
  }
  return `CREATE TABLE ${target} (\n${lines.join(",\n")}\n);`;
}

/**
 * Generate dialect-aware ALTER TABLE ADD COLUMN DDL.
 */
export function buildAddColumnDdl(tableName: string, col: DdlColumnDraft, dbType: SqlDbType): string {
  if (!tableName.trim() || !col.name.trim()) return "";
  const target = quoteIdentForDialect(tableName, dbType);
  const colName = quoteIdentForDialect(col.name, dbType);
  let colType = col.dataType.trim() || (dbType === "clickhouse" ? "String" : "TEXT");
  if (dbType === "clickhouse" && col.nullable && !/^Nullable\(/i.test(colType)) {
    colType = `Nullable(${colType})`;
  }
  const parts = [colName, colType];
  if (dbType !== "clickhouse" && !col.nullable) parts.push("NOT NULL");
  if (col.defaultValue.trim()) parts.push(`DEFAULT ${col.defaultValue.trim()}`);
  return `ALTER TABLE ${target} ADD COLUMN ${parts.join(" ")};`;
}

const READONLY_MONGO_CMDS = new Set([
  "ping",
  "hello",
  "isMaster",
  "buildInfo",
  "serverStatus",
  "listDatabases",
  "listCollections",
  "listIndexes",
  "find",
  "count",
  "distinct",
  "collStats",
  "dbStats",
  "currentOp",
]);
const READONLY_MONGO_MODS = new Set([
  "$db",
  "filter",
  "projection",
  "sort",
  "limit",
  "skip",
  "key",
  "query",
  "nameOnly",
  "authorizedDatabases",
  "scale",
  "inprog",
  "active",
  "maxTimeMS",
]);
const FORBIDDEN_MONGO_OPS = new Set(["$where", "$function", "$accumulator", "$out", "$merge"]);

function hasForbiddenMongoOp(val: unknown): boolean {
  if (Array.isArray(val)) return val.some(hasForbiddenMongoOp);
  if (val && typeof val === "object") {
    for (const [k, v] of Object.entries(val as Record<string, unknown>)) {
      if (FORBIDDEN_MONGO_OPS.has(k.toLowerCase()) || hasForbiddenMongoOp(v)) return true;
    }
  }
  return false;
}

/** Frontend RO lock check mirroring Rust `mongodb::validate_readonly_mongo_command`. */
export function isReadOnlyMongoCommand(cmd: unknown): boolean {
  if (!cmd || typeof cmd !== "object" || Array.isArray(cmd)) return false;
  const keys = Object.keys(cmd as Record<string, unknown>);
  if (keys.length === 0) return false;
  let primary = 0;
  for (const k of keys) {
    if (READONLY_MONGO_CMDS.has(k)) primary += 1;
    else if (!READONLY_MONGO_MODS.has(k)) return false;
  }
  return primary === 1 && !hasForbiddenMongoOp(cmd);
}

export function loadQueryHistory(): QueryHistoryEntry[] {
  try {
    const raw = localStorage.getItem(HISTORY_KEY);
    if (!raw) return [];
    const parsed = JSON.parse(raw);
    return Array.isArray(parsed) ? parsed.slice(0, MAX_HISTORY) : [];
  } catch {
    return [];
  }
}

export function appendQueryHistory(entry: QueryHistoryEntry): QueryHistoryEntry[] {
  const prev = loadQueryHistory();
  const next = [entry, ...prev].slice(0, MAX_HISTORY);
  try {
    localStorage.setItem(HISTORY_KEY, JSON.stringify(next));
  } catch {
    // Ignore storage quota issues.
  }
  return next;
}

export function loadSavedSnippets(): SavedSqlSnippet[] {
  try {
    const raw = localStorage.getItem(SNIPPETS_KEY);
    if (!raw) return [];
    const parsed = JSON.parse(raw);
    return Array.isArray(parsed) ? parsed : [];
  } catch {
    return [];
  }
}

export function saveSqlSnippet(snippet: SavedSqlSnippet): SavedSqlSnippet[] {
  const prev = loadSavedSnippets();
  const next = [snippet, ...prev.filter((s) => s.id !== snippet.id)].slice(0, 40);
  try {
    localStorage.setItem(SNIPPETS_KEY, JSON.stringify(next));
  } catch {
    // Ignore storage quota issues.
  }
  return next;
}

export function deleteSqlSnippet(id: string): SavedSqlSnippet[] {
  const next = loadSavedSnippets().filter((s) => s.id !== id);
  try {
    localStorage.setItem(SNIPPETS_KEY, JSON.stringify(next));
  } catch {
    // Ignore storage quota issues.
  }
  return next;
}
