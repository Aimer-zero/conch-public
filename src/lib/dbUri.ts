import type { SqlDbType } from "./ultimateParityIpc";

export interface ParsedDbUri {
  dbType: SqlDbType;
  host: string;
  port: number;
  username: string;
  password: string;
  databaseName: string;
  filePath: string;
  sslMode: "disable" | "prefer" | "require";
  suggestedName: string;
  warnings?: string[];
}

export const DB_DEFAULT_PORTS: Record<SqlDbType, number> = {
  mysql: 3306,
  postgres: 5432,
  sqlite: 0,
  clickhouse: 8123,
  mongodb: 27017,
  redis: 6379,
};

const SCHEME_TO_DB: Record<string, { dbType: SqlDbType; forceTls?: boolean }> = {
  mysql: { dbType: "mysql" },
  mysql2: { dbType: "mysql" },
  mariadb: { dbType: "mysql" },
  postgres: { dbType: "postgres" },
  postgresql: { dbType: "postgres" },
  pg: { dbType: "postgres" },
  mongodb: { dbType: "mongodb" },
  "mongodb+srv": { dbType: "mongodb", forceTls: true },
  mongo: { dbType: "mongodb" },
  redis: { dbType: "redis" },
  rediss: { dbType: "redis", forceTls: true },
  clickhouse: { dbType: "clickhouse" },
  ch: { dbType: "clickhouse" },
  sqlite: { dbType: "sqlite" },
  sqlite3: { dbType: "sqlite" },
  file: { dbType: "sqlite" },
};

function decodeSafe(value: string): string {
  try {
    return decodeURIComponent(value);
  } catch {
    return value;
  }
}

function credentialValues(authority: string, params: URLSearchParams, names: string[]): string[] {
  const values = new Set<string>();
  if (authority) values.add(decodeSafe(authority));
  for (const [name, value] of params.entries()) {
    if (names.includes(name.toLowerCase())) values.add(value);
  }
  return [...values];
}

function extractExplicitPort(rest: string): number | null {
  const authorityEnd = rest.search(/[/?#]/);
  const authority = authorityEnd >= 0 ? rest.slice(0, authorityEnd) : rest;
  const atIdx = authority.lastIndexOf("@");
  const hostPort = atIdx >= 0 ? authority.slice(atIdx + 1) : authority;
  if (!hostPort) return null;
  if (hostPort.startsWith("[")) {
    const bracketEnd = hostPort.indexOf("]");
    if (bracketEnd >= 0 && hostPort[bracketEnd + 1] === ":") {
      const rawPort = hostPort.slice(bracketEnd + 2);
      if (/^\d+$/.test(rawPort)) {
        const p = Number(rawPort);
        if (Number.isInteger(p) && p > 0 && p <= 65535) return p;
      }
    }
    return null;
  }
  const colonIdx = hostPort.lastIndexOf(":");
  if (colonIdx >= 0) {
    const rawPort = hostPort.slice(colonIdx + 1);
    if (/^\d+$/.test(rawPort)) {
      const p = Number(rawPort);
      if (Number.isInteger(p) && p > 0 && p <= 65535) return p;
    }
  }
  return null;
}

/**
 * Parses common database connection strings (including JDBC URLs such as
 * `jdbc:mysql://...` or `jdbc:postgresql://...`) into form fields.
 */
export function parseDatabaseUri(rawInput: string): ParsedDbUri | null {
  const trimmed = rawInput.trim();
  if (!trimmed) return null;

  const normalized = trimmed.replace(/^jdbc:/i, "");
  const schemeMatch = normalized.match(/^([a-zA-Z][a-zA-Z0-9+.-]*):\/\//);
  if (!schemeMatch) return null;

  const scheme = schemeMatch[1].toLowerCase();
  const mapping = SCHEME_TO_DB[scheme];
  if (!mapping) return null;

  if (mapping.dbType === "sqlite") {
    const rawPath = normalized.slice(schemeMatch[0].length).split("?")[0];
    const filePath = decodeSafe(rawPath);
    if (!filePath) return null;
    const baseName = filePath.split(/[\\/]/).filter(Boolean).pop() ?? "sqlite";
    return {
      dbType: "sqlite",
      host: "127.0.0.1",
      port: 0,
      username: "",
      password: "",
      databaseName: "",
      filePath,
      sslMode: "disable",
      suggestedName: baseName.replace(/\.(db|sqlite3?|s3db)$/i, "") || "sqlite",
    };
  }

  const rest = normalized.slice(schemeMatch[0].length);
  const explicitPort = extractExplicitPort(rest);

  // Replace non-standard schemes with http:// so WHATWG URL parses user/pass/host/port/path/query reliably.
  // Explicit ports (including :80 and :443) are extracted beforehand so WHATWG default-port stripping never drops them.
  let parsed: URL;
  try {
    parsed = new URL(`http://${rest}`);
  } catch {
    return null;
  }

  const host = parsed.hostname;
  if (!host) return null;

  const port =
    explicitPort ??
    (parsed.port
      ? Number(parsed.port) || DB_DEFAULT_PORTS[mapping.dbType]
      : DB_DEFAULT_PORTS[mapping.dbType]);
  const usernames = credentialValues(parsed.username, parsed.searchParams, ["user", "username"]);
  const passwords = credentialValues(parsed.password, parsed.searchParams, ["password", "passwd", "pwd"]);
  const warnings: string[] = [];
  if (usernames.length > 1) warnings.push("username");
  if (passwords.length > 1) warnings.push("password");
  const username = usernames[0] ?? "";
  const password = passwords[0] ?? "";
  const rawDb = decodeSafe(parsed.pathname.replace(/^\/+/, ""));
  const databaseName =
    mapping.dbType === "redis" && /^\d+$/.test(rawDb)
      ? `db${rawDb}`
      : rawDb || (mapping.dbType === "mongodb" ? "admin" : mapping.dbType === "clickhouse" ? "default" : "");

  const sslParam = (
    parsed.searchParams.get("sslmode") ??
    parsed.searchParams.get("ssl-mode") ??
    parsed.searchParams.get("ssl") ??
    parsed.searchParams.get("tls") ??
    parsed.searchParams.get("useSSL") ??
    ""
  ).toLowerCase();

  let sslMode: "disable" | "prefer" | "require" = mapping.forceTls
    ? "require"
    : mapping.dbType === "mysql" || mapping.dbType === "postgres"
      ? "prefer"
      : "disable";

  if (sslParam === "disable" || sslParam === "false" || sslParam === "0" || sslParam === "off") {
    sslMode = "disable";
  } else if (
    sslParam === "require" ||
    sslParam === "verify-ca" ||
    sslParam === "verify-full" ||
    sslParam === "true" ||
    sslParam === "1"
  ) {
    sslMode = "require";
  } else if (sslParam === "prefer") {
    sslMode = "prefer";
  }

  const suggestedName = databaseName ? `${databaseName}@${host}` : `${mapping.dbType}-${host}`;

  return {
    dbType: mapping.dbType,
    host,
    port,
    username,
    password,
    databaseName,
    filePath: "",
    sslMode,
    suggestedName,
    ...(warnings.length > 0 ? { warnings } : {}),
  };
}

export function buildDatabaseUriPreview(opts: {
  dbType: SqlDbType;
  host: string;
  port: number;
  username: string;
  hasPassword: boolean;
  databaseName: string;
  filePath: string;
  sslMode: "disable" | "prefer" | "require";
}): string {
  if (opts.dbType === "sqlite") {
    return `sqlite://${opts.filePath.trim() || "/path/to/database.db"}`;
  }
  const scheme =
    opts.dbType === "redis" && opts.sslMode === "require"
      ? "rediss"
      : opts.dbType === "postgres"
        ? "postgresql"
        : opts.dbType;
  const user = opts.username.trim();
  const auth = user ? `${user}${opts.hasPassword ? ":••••" : ""}@` : opts.hasPassword ? ":••••@" : "";
  const host = opts.host.trim() || "127.0.0.1";
  const port = opts.port || DB_DEFAULT_PORTS[opts.dbType];
  const db = opts.databaseName.trim();
  const path = db ? `/${db}` : "";
  const query =
    (opts.dbType === "mysql" || opts.dbType === "postgres") && opts.sslMode !== "prefer"
      ? `?sslmode=${opts.sslMode}`
      : "";
  return `${scheme}://${auth}${host}:${port}${path}${query}`;
}
