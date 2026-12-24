import type { RemoteAssistNodeCallResult, RemoteAssistNodeInfo, RemoteAssistStatus } from "../../lib/types";

export interface ParsedDiskMetric {
  mount: string;
  totalGb: number;
  usedGb: number;
  pct: number;
}

export interface ParsedHostMetricRow {
  metricsUnavailable?: boolean;
  peerId: number;
  label: string;
  hostname: string;
  role: string;
  ok: boolean;
  error: string | null;
  durationMs: number;
  cpuPct: number | null;
  memPct: number | null;
  memUsedMb: number | null;
  memTotalMb: number | null;
  load1m: number | null;
  load5m: number | null;
  load15m: number | null;
  uptimeSecs: number | null;
  topDisk: ParsedDiskMetric | null;
  severity: "ok" | "warn" | "anomaly" | "error";
}

export interface ParsedHostDetails {
  hostname: string;
  mounts: string;
  topCpu: string;
  topMem: string;
  listeningPorts: string;
  rawFallback: string | null;
}

export interface NetCheckTargetSpec {
  host: string;
  port: number;
  scheme: "tcp" | "http" | "https";
  path?: string;
}

export interface ParsedNetCheckItem {
  host: string;
  port: number;
  scheme: string;
  ok: boolean;
  rttMs: number;
  statusCode?: number;
  preview?: string;
  error?: string;
}

export interface ParsedNetCheckResult {
  checked: number;
  healthy: number;
  results: ParsedNetCheckItem[];
  rawFallback: string | null;
}

export interface ParsedDockerContainer {
  id: string;
  name: string;
  image: string;
  status: string;
  state: string;
  ports: string;
  runningFor: string;
  cpuPct: string;
  memUsage: string;
  memPct: string;
}

export interface ParsedDockerComposeRow {
  name: string;
  status: string;
  configFiles: string;
}

export interface ParsedKubePod {
  name: string;
  namespace: string;
  phase: string;
  ready: string;
  restarts: number;
  node: string;
  podIp: string;
}

export interface ParsedKubeDeployment {
  name: string;
  namespace: string;
  replicas: number;
  readyReplicas: number;
  availableReplicas: number;
  updatedReplicas: number;
}

export interface ParsedKubeNode {
  name: string;
  ready: boolean;
  version: string;
  internalIp: string;
  cpu: string;
  memory: string;
}

export interface ParsedKubeEvent {
  namespace: string;
  type: string;
  reason: string;
  object: string;
  count: number;
  message: string;
  lastTimestamp: string;
}

export interface ParsedDbTable {
  columns: string[];
  rows: string[][];
}

export interface ParsedDbSection {
  title: string;
  table: ParsedDbTable | null;
  raw: string;
}

export interface ParsedDbResult {
  table: ParsedDbTable | null;
  sections: ParsedDbSection[];
  raw: string;
}

export interface ParsedSshTargetResult {
  target: string;
  ok: boolean;
  durationMs: number;
  output: string;
  error: string;
}

export interface ServiceUnitRow {
  manager: string;
  name: string;
  loadState: string;
  activeState: string;
  subState: string;
  description: string;
}

export interface ParsedServicesList {
  managers: string[];
  items: ServiceUnitRow[];
  rawFallback: string | null;
}

export interface ProcessRow {
  pid: number;
  user: string;
  cpuPct: number;
  memPct: number;
  rssMb: number;
  runtime: string;
  name: string;
  command: string;
}

export interface ListeningPortRow {
  proto: string;
  bind: string;
  port: number;
  pid: number | null;
  process: string;
}

export interface JvmProcRow {
  pid: number;
  mainClass: string;
  gcUtil?: string;
}

export interface JvmThreadSummary {
  total: number;
  runnable: number;
  blocked: number;
  waiting: number;
  timedWaiting: number;
  deadlocks: number;
  deadlockLines?: string[];
  error?: string;
}

export interface ParsedJvmSummary {
  available: boolean;
  message?: string;
  pid?: number;
  mainClass?: string;
  gcUtil?: string;
  processes: JvmProcRow[];
  threadSummary?: JvmThreadSummary;
  blockedStack?: string;
}

export interface ParsedOomEvents {
  source?: string;
  count: number;
  events: string[];
  note?: string;
}

export function resolveClusterNodes(
  status: RemoteAssistStatus | null,
  unknownHostLabel: string,
): RemoteAssistNodeInfo[] {
  if (!status) return [];
  if (status.nodes && status.nodes.length > 0) return status.nodes;
  if (status.state !== "connected") return [];
  const tools = status.tools ?? [];
  return [
    {
      peerId: 1,
      hostname: status.hostname || unknownHostLabel,
      label: status.hostname || unknownHostLabel,
      role: "node",
      os: status.os || "",
      arch: status.arch || "",
      probeVersion: status.probeVersion || "",
      sasCode: status.sasCode || "",
      probeMode: status.probeMode || "readonly",
      probeApproveMode: status.probeApproveMode || "readonly-auto",
      tools,
      dbAliases: [],
      logDirs: [],
      hasDocker: tools.some((t) => t.name.includes("docker")),
      hasKube: tools.some((t) => t.name.includes("kube")),
      hasSshTargets: tools.some((t) => t.name.includes("cluster_ssh")),
      callCount: status.callCount,
      lastRttMs: null,
      connectedAtMs: status.connectedAtMs || 0,
      pendingApprovalTool: status.pendingApprovalTool,
    },
  ];
}

export function safeJsonParse(raw: string): unknown {
  try {
    return JSON.parse(raw);
  } catch {
    return null;
  }
}

function asNum(v: unknown): number | null {
  if (typeof v === "number" && Number.isFinite(v)) return v;
  if (typeof v === "string" && v.trim() !== "") {
    const n = Number(v);
    if (Number.isFinite(n)) return n;
  }
  return null;
}

function asStr(v: unknown): string {
  if (v == null) return "";
  if (typeof v === "string") return v;
  if (typeof v === "number" || typeof v === "boolean") return String(v);
  try {
    return JSON.stringify(v);
  } catch {
    return String(v);
  }
}

export function formatUptimeShort(secs: number | null): string {
  if (secs == null || !Number.isFinite(secs) || secs < 0) return "-";
  const days = Math.floor(secs / 86400);
  const hours = Math.floor((secs % 86400) / 3600);
  const mins = Math.floor((secs % 3600) / 60);
  if (days > 0) return `${days}d ${hours}h`;
  if (hours > 0) return `${hours}h ${mins}m`;
  return `${mins}m`;
}

export function parseHostMetricRow(res: RemoteAssistNodeCallResult): ParsedHostMetricRow {
  const base: ParsedHostMetricRow = {
    peerId: res.peerId,
    label: res.label || res.hostname || `#${res.peerId}`,
    hostname: res.hostname || res.label || `#${res.peerId}`,
    role: res.role || "node",
    ok: Boolean(res.ok) && !res.isError,
    error: !res.ok || res.isError ? res.content || "Tool call failed" : null,
    durationMs: res.durationMs ?? 0,
    cpuPct: null,
    memPct: null,
    memUsedMb: null,
    memTotalMb: null,
    load1m: null,
    load5m: null,
    load15m: null,
    uptimeSecs: null,
    topDisk: null,
    severity: !res.ok || res.isError ? "error" : "ok",
  };
  if (!base.ok) return base;

  const parsed = safeJsonParse(res.content);
  if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
    return base;
  }
  const obj = parsed as Record<string, unknown>;
  if (obj.os === "windows" && asNum(obj.mem_total_mb) === 0) {
    return { ...base, ok: false, severity: "error", metricsUnavailable: true };
  }
  const cpuPct = asNum(obj.cpu_pct);
  const memPct = asNum(obj.mem_pct);
  const memUsedMb = asNum(obj.mem_used_mb);
  const memTotalMb = asNum(obj.mem_total_mb);
  const load1m = asNum(obj.load_1m);
  const load5m = asNum(obj.load_5m);
  const load15m = asNum(obj.load_15m);
  const uptimeSecs = asNum(obj.uptime_secs);

  let topDisk: ParsedDiskMetric | null = null;
  if (Array.isArray(obj.disks)) {
    for (const item of obj.disks) {
      if (!item || typeof item !== "object") continue;
      const d = item as Record<string, unknown>;
      const pct = asNum(d.pct);
      if (pct == null) continue;
      if (!topDisk || pct > topDisk.pct) {
        topDisk = {
          mount: asStr(d.mount) || "/",
          totalGb: asNum(d.total_gb) ?? 0,
          usedGb: asNum(d.used_gb) ?? 0,
          pct,
        };
      }
    }
  }

  let severity: ParsedHostMetricRow["severity"] = "ok";
  if (
    (cpuPct != null && cpuPct >= 85) ||
    (memPct != null && memPct >= 85) ||
    (topDisk && topDisk.pct >= 85)
  ) {
    severity = "anomaly";
  } else if (
    (cpuPct != null && cpuPct >= 70) ||
    (memPct != null && memPct >= 70) ||
    (topDisk && topDisk.pct >= 75)
  ) {
    severity = "warn";
  }

  return {
    ...base,
    cpuPct,
    memPct,
    memUsedMb,
    memTotalMb,
    load1m,
    load5m,
    load15m,
    uptimeSecs,
    topDisk,
    severity,
  };
}

export function parseHostDetails(raw: string): ParsedHostDetails {
  const parsed = safeJsonParse(raw);
  if (parsed && typeof parsed === "object" && !Array.isArray(parsed)) {
    const obj = parsed as Record<string, unknown>;
    if ("mounts" in obj || "top_cpu_processes" in obj || "listening_ports" in obj) {
      return {
        hostname: asStr(obj.hostname),
        mounts: asStr(obj.mounts),
        topCpu: asStr(obj.top_cpu_processes),
        topMem: asStr(obj.top_mem_processes),
        listeningPorts: asStr(obj.listening_ports),
        rawFallback: null,
      };
    }
  }
  return {
    hostname: "",
    mounts: "",
    topCpu: "",
    topMem: "",
    listeningPorts: "",
    rawFallback: raw,
  };
}

export function parseNetCheckTargets(input: string): NetCheckTargetSpec[] {
  const tokens = input
    .split(/[,\r\n;]+/)
    .map((s) => s.trim())
    .filter(Boolean);
  const out: NetCheckTargetSpec[] = [];
  for (const token of tokens) {
    if (/^https?:\/\//i.test(token)) {
      try {
        const u = new URL(token);
        const scheme = u.protocol.toLowerCase() === "https:" ? "https" : "http";
        const port = u.port ? Number(u.port) : scheme === "https" ? 443 : 80;
        if (u.hostname && port >= 1 && port <= 65535) {
          out.push({
            host: u.hostname,
            port,
            scheme,
            path: `${u.pathname || "/"}${u.search || ""}`,
          });
        }
      } catch {
        /* ignore malformed entry */
      }
      continue;
    }

    const slashIdx = token.indexOf("/");
    const hostPort = slashIdx >= 0 ? token.slice(0, slashIdx) : token;
    const path = slashIdx >= 0 ? token.slice(slashIdx) : undefined;
    const colonIdx = hostPort.lastIndexOf(":");
    if (colonIdx <= 0) continue;
    const host = hostPort.slice(0, colonIdx).trim();
    const port = Number(hostPort.slice(colonIdx + 1).trim());
    if (!host || !Number.isInteger(port) || port < 1 || port > 65535) continue;
    out.push({
      host,
      port,
      scheme: path ? "http" : "tcp",
      ...(path ? { path } : {}),
    });
  }
  return out;
}

export function parseNetCheckResult(raw: string): ParsedNetCheckResult {
  const parsed = safeJsonParse(raw);
  if (parsed && typeof parsed === "object" && !Array.isArray(parsed)) {
    const obj = parsed as Record<string, unknown>;
    if (Array.isArray(obj.results)) {
      const results: ParsedNetCheckItem[] = obj.results
        .filter((r): r is Record<string, unknown> => Boolean(r && typeof r === "object"))
        .map((r) => ({
          host: asStr(r.host),
          port: asNum(r.port) ?? 0,
          scheme: asStr(r.scheme) || "tcp",
          ok: Boolean(r.ok),
          rttMs: asNum(r.rtt_ms) ?? 0,
          statusCode: asNum(r.status_code) ?? undefined,
          preview: asStr(r.preview) || undefined,
          error: asStr(r.error) || undefined,
        }));
      return {
        checked: asNum(obj.checked) ?? results.length,
        healthy: asNum(obj.healthy) ?? results.filter((r) => r.ok).length,
        results,
        rawFallback: null,
      };
    }
  }
  return { checked: 0, healthy: 0, results: [], rawFallback: raw };
}

export function parseDockerContainers(
  psRaw: string,
  statsRaw?: string,
): {
  items: ParsedDockerContainer[];
  rawFallback: string | null;
} {
  const psParsed = safeJsonParse(psRaw);
  if (!Array.isArray(psParsed)) {
    return { items: [], rawFallback: psRaw };
  }

  const statsMap = new Map<string, { cpuPct: string; memUsage: string; memPct: string }>();
  if (statsRaw) {
    const statsParsed = safeJsonParse(statsRaw);
    if (Array.isArray(statsParsed)) {
      for (const s of statsParsed) {
        if (!s || typeof s !== "object") continue;
        const row = s as Record<string, unknown>;
        const entry = {
          cpuPct: asStr(row.cpu_pct || row.CPUPerc),
          memUsage: asStr(row.mem_usage || row.MemUsage),
          memPct: asStr(row.mem_pct || row.MemPerc),
        };
        const name = asStr(row.name || row.Name).replace(/^\//, "");
        const id = asStr(row.id || row.ID);
        if (name) statsMap.set(name, entry);
        if (id) statsMap.set(id.slice(0, 12), entry);
      }
    }
  }

  const items: ParsedDockerContainer[] = psParsed
    .filter((item): item is Record<string, unknown> => Boolean(item && typeof item === "object"))
    .map((item) => {
      const id = asStr(item.id || item.ID);
      const name = asStr(item.name || item.Names).replace(/^\//, "");
      const st = statsMap.get(name) ?? (id ? statsMap.get(id.slice(0, 12)) : undefined);
      return {
        id,
        name: name || id.slice(0, 12),
        image: asStr(item.image || item.Image),
        status: asStr(item.status || item.Status),
        state: asStr(item.state || item.State),
        ports: asStr(item.ports || item.Ports),
        runningFor: asStr(item.running_for || item.RunningFor),
        cpuPct: st?.cpuPct ?? "-",
        memUsage: st?.memUsage ?? "-",
        memPct: st?.memPct ?? "",
      };
    });

  return { items, rawFallback: null };
}

export function parseDockerCompose(raw: string): {
  items: ParsedDockerComposeRow[];
  rawFallback: string | null;
} {
  const parsed = safeJsonParse(raw);
  if (!Array.isArray(parsed)) {
    return { items: [], rawFallback: raw };
  }
  const items: ParsedDockerComposeRow[] = parsed
    .filter((item): item is Record<string, unknown> => Boolean(item && typeof item === "object"))
    .map((item) => ({
      name: asStr(item.Name || item.name),
      status: asStr(item.Status || item.status),
      configFiles: asStr(item.ConfigFiles || item.configFiles || item.config_files),
    }));
  return { items, rawFallback: null };
}

export function parseKubeNamespaces(raw: string): string[] {
  const parsed = safeJsonParse(raw);
  if (Array.isArray(parsed)) {
    return parsed
      .map((item) => {
        if (typeof item === "string") return item;
        if (item && typeof item === "object") return asStr((item as Record<string, unknown>).name);
        return "";
      })
      .filter(Boolean);
  }
  return [];
}

export function parseKubePods(raw: string): { items: ParsedKubePod[]; rawFallback: string | null } {
  const parsed = safeJsonParse(raw);
  if (!Array.isArray(parsed)) return { items: [], rawFallback: raw };
  return {
    items: parsed
      .filter((r): r is Record<string, unknown> => Boolean(r && typeof r === "object"))
      .map((r) => ({
        name: asStr(r.name),
        namespace: asStr(r.namespace),
        phase: asStr(r.phase),
        ready: asStr(r.ready),
        restarts: asNum(r.restarts) ?? 0,
        node: asStr(r.node),
        podIp: asStr(r.pod_ip),
      })),
    rawFallback: null,
  };
}

export function parseKubeDeployments(raw: string): {
  items: ParsedKubeDeployment[];
  rawFallback: string | null;
} {
  const parsed = safeJsonParse(raw);
  if (!Array.isArray(parsed)) return { items: [], rawFallback: raw };
  return {
    items: parsed
      .filter((r): r is Record<string, unknown> => Boolean(r && typeof r === "object"))
      .map((r) => ({
        name: asStr(r.name),
        namespace: asStr(r.namespace),
        replicas: asNum(r.replicas) ?? 0,
        readyReplicas: asNum(r.ready_replicas) ?? 0,
        availableReplicas: asNum(r.available_replicas) ?? 0,
        updatedReplicas: asNum(r.updated_replicas) ?? 0,
      })),
    rawFallback: null,
  };
}

export function parseKubeNodes(raw: string): { items: ParsedKubeNode[]; rawFallback: string | null } {
  const parsed = safeJsonParse(raw);
  if (!Array.isArray(parsed)) return { items: [], rawFallback: raw };
  return {
    items: parsed
      .filter((r): r is Record<string, unknown> => Boolean(r && typeof r === "object"))
      .map((r) => ({
        name: asStr(r.name),
        ready: Boolean(r.ready),
        version: asStr(r.version),
        internalIp: asStr(r.internal_ip),
        cpu: asStr(r.cpu),
        memory: asStr(r.memory),
      })),
    rawFallback: null,
  };
}

export function parseKubeEvents(raw: string): { items: ParsedKubeEvent[]; rawFallback: string | null } {
  const parsed = safeJsonParse(raw);
  if (!Array.isArray(parsed)) return { items: [], rawFallback: raw };
  const items = parsed
    .filter((r): r is Record<string, unknown> => Boolean(r && typeof r === "object"))
    .map((r) => ({
      namespace: asStr(r.namespace),
      type: asStr(r.type),
      reason: asStr(r.reason),
      object: asStr(r.object),
      count: asNum(r.count) ?? 1,
      message: asStr(r.message),
      lastTimestamp: asStr(r.last_timestamp),
    }));
  // Surface Warning events first
  items.sort((a, b) => {
    const aWarn = a.type.toLowerCase() === "warning" ? 0 : 1;
    const bWarn = b.type.toLowerCase() === "warning" ? 0 : 1;
    return aWarn - bWarn;
  });
  return { items, rawFallback: null };
}

function parseTsvTable(text: string): ParsedDbTable | null {
  const lines = text
    .split(/\r?\n/)
    .map((l) => l.trimEnd())
    .filter((l) => l.length > 0);
  if (lines.length < 1 || !lines[0].includes("\t")) return null;
  const columns = lines[0].split("\t");
  if (columns.length < 2) return null;
  const rows = lines.slice(1).map((line) => {
    const cells = line.split("\t");
    while (cells.length < columns.length) cells.push("");
    return cells.slice(0, columns.length);
  });
  return { columns, rows };
}

function parsePsqlTable(text: string): ParsedDbTable | null {
  const lines = text.split(/\r?\n/).map((l) => l.trimEnd());
  if (lines.length < 3) return null;
  const sepIdx = lines.findIndex((l) => /^[-+]+$/.test(l.replace(/\s+/g, "")));
  if (sepIdx !== 1 || !lines[0].includes("|")) return null;
  const columns = lines[0].split("|").map((c) => c.trim());
  if (columns.length < 2) return null;
  const rows: string[][] = [];
  for (const line of lines.slice(2)) {
    const trimmed = line.trim();
    if (!trimmed || /^\(\d+ rows?\)$/i.test(trimmed)) break;
    if (!line.includes("|")) continue;
    const cells = line.split("|").map((c) => c.trim());
    while (cells.length < columns.length) cells.push("");
    rows.push(cells.slice(0, columns.length));
  }
  return { columns, rows };
}

export function parseDbResult(raw: string): ParsedDbResult {
  const trimmed = raw.trim();
  const parsed = safeJsonParse(trimmed);

  // Shape 1: { columns: string[], rows: unknown[][] }
  if (parsed && typeof parsed === "object" && !Array.isArray(parsed)) {
    const obj = parsed as Record<string, unknown>;
    if (Array.isArray(obj.columns) && Array.isArray(obj.rows)) {
      const columns = obj.columns.map(asStr);
      const rows = obj.rows.map((r) =>
        Array.isArray(r) ? r.map(asStr) : columns.map((col) => asStr((r as Record<string, unknown>)?.[col])),
      );
      return { table: { columns, rows }, sections: [], raw: trimmed };
    }

    // Shape 2: Overview JSON object with named sections (e.g. { server, status } or { server, memory, stats, clients })
    const sectionKeys = Object.keys(obj).filter(
      (k) => !["alias", "engine", "action"].includes(k) && typeof obj[k] === "string",
    );
    if (sectionKeys.length > 0) {
      const sections: ParsedDbSection[] = sectionKeys.map((key) => {
        const text = asStr(obj[key]);
        return {
          title: key,
          table: parseTsvTable(text) ?? parsePsqlTable(text),
          raw: text,
        };
      });
      return { table: null, sections, raw: trimmed };
    }
  }

  // Shape 3: Array of plain objects
  if (
    Array.isArray(parsed) &&
    parsed.length > 0 &&
    parsed.every((r) => r && typeof r === "object" && !Array.isArray(r))
  ) {
    const colSet = new Set<string>();
    for (const item of parsed) {
      for (const k of Object.keys(item as Record<string, unknown>)) colSet.add(k);
    }
    const columns = [...colSet];
    const rows = parsed.map((item) => columns.map((c) => asStr((item as Record<string, unknown>)[c])));
    return { table: { columns, rows }, sections: [], raw: trimmed };
  }

  // Shape 4: TSV (mysql --batch) or psql aligned table
  const tsv = parseTsvTable(trimmed);
  if (tsv) return { table: tsv, sections: [], raw: trimmed };

  const psql = parsePsqlTable(trimmed);
  if (psql) return { table: psql, sections: [], raw: trimmed };

  return { table: null, sections: [], raw: trimmed };
}

export function parseClusterSshResult(raw: string): {
  items: ParsedSshTargetResult[];
  rawFallback: string | null;
} {
  const parsed = safeJsonParse(raw);
  if (parsed && typeof parsed === "object" && !Array.isArray(parsed)) {
    const obj = parsed as Record<string, unknown>;
    if (Array.isArray(obj.results)) {
      const items: ParsedSshTargetResult[] = obj.results
        .filter((r): r is Record<string, unknown> => Boolean(r && typeof r === "object"))
        .map((r) => ({
          target: asStr(r.target),
          ok: Boolean(r.ok),
          durationMs: asNum(r.duration_ms) ?? 0,
          output: asStr(r.output),
          error: asStr(r.error),
        }));
      return { items, rawFallback: null };
    }
  }
  return { items: [], rawFallback: raw };
}

export function parseServicesList(raw: string): ParsedServicesList {
  const parsed = safeJsonParse(raw);
  if (parsed && typeof parsed === "object" && !Array.isArray(parsed)) {
    const obj = parsed as Record<string, unknown>;
    const managers = Array.isArray(obj.managers) ? obj.managers.map(asStr).filter(Boolean) : [];
    if (Array.isArray(obj.items)) {
      const items: ServiceUnitRow[] = obj.items
        .filter((r): r is Record<string, unknown> => Boolean(r && typeof r === "object"))
        .map((r) => ({
          manager: asStr(r.manager) || "systemd",
          name: asStr(r.name),
          loadState: asStr(r.load_state ?? r.loadState),
          activeState: asStr(r.active_state ?? r.activeState),
          subState: asStr(r.sub_state ?? r.subState),
          description: asStr(r.description),
        }))
        .filter((r) => r.name.length > 0);
      return { managers, items, rawFallback: null };
    }
  }
  return { managers: [], items: [], rawFallback: raw || null };
}

export function parseProcessesList(raw: string): ProcessRow[] {
  const parsed = safeJsonParse(raw);
  const arr =
    parsed && typeof parsed === "object" && !Array.isArray(parsed)
      ? (parsed as Record<string, unknown>).items
      : parsed;
  if (!Array.isArray(arr)) return [];
  return arr
    .filter((r): r is Record<string, unknown> => Boolean(r && typeof r === "object"))
    .map((r) => ({
      pid: asNum(r.pid) ?? 0,
      user: asStr(r.user),
      cpuPct: asNum(r.cpu_pct ?? r.cpuPct) ?? 0,
      memPct: asNum(r.mem_pct ?? r.memPct) ?? 0,
      rssMb: asNum(r.rss_mb ?? r.rssMb) ?? 0,
      runtime: asStr(r.runtime) || "system",
      name: asStr(r.name),
      command: asStr(r.command),
    }))
    .filter((r) => r.pid > 0 || r.name.length > 0 || r.command.length > 0);
}

export function parseListeningPorts(raw: string): ListeningPortRow[] {
  const parsed = safeJsonParse(raw);
  const arr =
    parsed && typeof parsed === "object" && !Array.isArray(parsed)
      ? (parsed as Record<string, unknown>).items
      : parsed;
  if (!Array.isArray(arr)) return [];
  return arr
    .filter((r): r is Record<string, unknown> => Boolean(r && typeof r === "object"))
    .map((r) => ({
      proto: asStr(r.proto) || "tcp",
      bind: asStr(r.bind) || "*",
      port: asNum(r.port) ?? 0,
      pid: asNum(r.pid),
      process: asStr(r.process),
    }))
    .filter((r) => r.port > 0);
}

export function parseJvmSummary(raw: string): ParsedJvmSummary {
  const parsed = safeJsonParse(raw);
  if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
    return { available: false, message: raw.trim() || undefined, processes: [] };
  }
  const obj = parsed as Record<string, unknown>;
  const available = Boolean(obj.available);
  const message = asStr(obj.message) || undefined;
  const pid = asNum(obj.pid) ?? undefined;
  const mainClass = asStr(obj.main_class ?? obj.mainClass) || undefined;
  const gcUtil = asStr(obj.gc_util ?? obj.gcutil ?? obj.gcUtil) || undefined;

  const processes: JvmProcRow[] = Array.isArray(obj.processes)
    ? obj.processes
        .filter((p): p is Record<string, unknown> => Boolean(p && typeof p === "object"))
        .map((p) => ({
          pid: asNum(p.pid) ?? 0,
          mainClass: asStr(p.main_class ?? p.mainClass),
          gcUtil: asStr(p.gc_util ?? p.gcutil ?? p.gcUtil) || undefined,
        }))
        .filter((p) => p.pid > 0)
    : [];

  const rawThreads = obj.thread_summary ?? obj.threadSummary ?? obj.threads;
  let threadSummary: JvmThreadSummary | undefined;
  let blockedStack = asStr(obj.blocked_stack ?? obj.blockedStack) || undefined;

  if (rawThreads && typeof rawThreads === "object" && !Array.isArray(rawThreads)) {
    const ts = rawThreads as Record<string, unknown>;
    const runnable = asNum(ts.runnable) ?? 0;
    const blocked = asNum(ts.blocked) ?? 0;
    const waiting = asNum(ts.waiting) ?? 0;
    const timedWaiting = asNum(ts.timed_waiting ?? ts.timedWaiting) ?? 0;
    const deadlockLines = Array.isArray(ts.deadlock_lines)
      ? ts.deadlock_lines.map(asStr).filter(Boolean)
      : undefined;
    const explicitDeadlocks = asNum(ts.deadlocks);
    const deadlocks =
      explicitDeadlocks != null
        ? explicitDeadlocks
        : ts.deadlock_detected
          ? Math.max(1, deadlockLines?.length ? 1 : 1)
          : 0;
    const total = asNum(ts.total) ?? runnable + blocked + waiting + timedWaiting;
    const error = asStr(ts.error) || undefined;
    threadSummary = {
      total,
      runnable,
      blocked,
      waiting,
      timedWaiting,
      deadlocks,
      ...(deadlockLines && deadlockLines.length > 0 ? { deadlockLines } : {}),
      ...(error ? { error } : {}),
    };
    if (!blockedStack) {
      blockedStack = asStr(ts.blocked_and_deadlock_stacks ?? ts.blocked_stack) || undefined;
    }
  }

  return {
    available,
    ...(message ? { message } : {}),
    ...(pid != null ? { pid } : {}),
    ...(mainClass ? { mainClass } : {}),
    ...(gcUtil ? { gcUtil } : {}),
    processes,
    ...(threadSummary ? { threadSummary } : {}),
    ...(blockedStack ? { blockedStack } : {}),
  };
}

export function parseOomEvents(raw: string): ParsedOomEvents {
  const parsed = safeJsonParse(raw);
  if (parsed && typeof parsed === "object" && !Array.isArray(parsed)) {
    const obj = parsed as Record<string, unknown>;
    const events = Array.isArray(obj.events) ? obj.events.map(asStr).filter(Boolean) : [];
    const count = asNum(obj.count) ?? events.length;
    const source = asStr(obj.source) || undefined;
    const note = asStr(obj.note) || undefined;
    return {
      ...(source ? { source } : {}),
      count,
      events,
      ...(note ? { note } : {}),
    };
  }
  return { count: 0, events: [] };
}
