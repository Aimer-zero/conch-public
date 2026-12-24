export type CellSeverity = "normal" | "ok" | "warn" | "danger";

export interface ParsedTable {
  kind: "table";
  source: "kubectl" | "docker" | "df" | "ss" | "json" | "generic";
  headers: string[];
  rows: string[][];
  anomalyCount: number;
}

export interface ParsedJson {
  kind: "json";
  formatted: string;
}

export type StructuredOutput = ParsedTable | ParsedJson | null;

const ANSI_RE = /\x1b\[[0-9;]*[A-Za-z]/g;

export function stripAnsiCodes(s: string): string {
  return s.replace(ANSI_RE, "");
}

export function classifyCellSeverity(value: string): CellSeverity {
  const v = value.trim();
  if (!v) return "normal";
  if (
    /(CrashLoopBackOff|OOMKilled|ImagePullBackOff|ErrImagePull|CreateContainerConfigError|Failed|Evicted|NotReady|Unhealthy|Dead|Exited\s*\([1-9]\d*\)|FATAL|PANIC)/i.test(
      v,
    )
  ) {
    return "danger";
  }
  if (/(Pending|Terminating|ContainerCreating|Init:|Warning|Restarting|Degraded|Unknown|Paused)/i.test(v)) {
    return "warn";
  }
  const pct = /^(\d{1,3})%$/.exec(v);
  if (pct) {
    const n = Number(pct[1]);
    if (n >= 95) return "danger";
    if (n >= 85) return "warn";
  }
  if (/^(Running|Ready|Active|Succeeded|Completed|Healthy|Bound|Up\b)/i.test(v)) {
    return "ok";
  }
  return "normal";
}

function detectSource(command: string): ParsedTable["source"] {
  const c = command.trim().toLowerCase();
  if (/\b(kubectl|k3s\s+kubectl)\b/.test(c)) return "kubectl";
  if (/\bdocker\b/.test(c)) return "docker";
  if (/\bdf\b/.test(c)) return "df";
  if (/\b(ss|netstat)\b/.test(c)) return "ss";
  return "generic";
}

function splitByMultiSpace(line: string): string[] {
  return line
    .trim()
    .split(/\s{2,}/)
    .map((s) => s.trim())
    .filter(Boolean);
}

function tryParseJson(clean: string): StructuredOutput {
  const trimmed = clean.trim();
  if (!trimmed || (trimmed[0] !== "{" && trimmed[0] !== "[")) return null;
  if (trimmed.length > 200_000) return null;
  try {
    const parsed = JSON.parse(trimmed);
    if (
      Array.isArray(parsed) &&
      parsed.length > 0 &&
      parsed.every((r) => r && typeof r === "object" && !Array.isArray(r))
    ) {
      const keySet = new Set<string>();
      for (const row of parsed.slice(0, 200)) {
        for (const k of Object.keys(row)) {
          if (keySet.size < 12) keySet.add(k);
        }
      }
      const headers = [...keySet];
      if (headers.length >= 2) {
        const rows = parsed.slice(0, 500).map((row) =>
          headers.map((h) => {
            const v = (row as Record<string, unknown>)[h];
            return v == null ? "" : typeof v === "object" ? JSON.stringify(v) : String(v);
          }),
        );
        let anomalyCount = 0;
        for (const r of rows) {
          if (r.some((c) => ["danger", "warn"].includes(classifyCellSeverity(c)))) anomalyCount++;
        }
        return { kind: "table", source: "json", headers, rows, anomalyCount };
      }
    }
    return { kind: "json", formatted: JSON.stringify(parsed, null, 2) };
  } catch {
    return null;
  }
}

function tryParseTable(command: string, clean: string): ParsedTable | null {
  const lines = clean
    .split(/\r?\n/)
    .map((l) => l.trimEnd())
    .filter((l) => l.trim().length > 0);
  if (lines.length < 2 || lines.length > 1000) return null;

  // Header line typically has 2+ columns separated by >=2 spaces (or whitespace for df/kubectl)
  const headerLine = lines[0];
  let headers = splitByMultiSpace(headerLine);
  let useSingleSpaceFallback = false;
  if (headers.length < 2) {
    const single = headerLine.trim().split(/\s+/);
    if (single.length >= 3 && single.every((h) => /^[A-Za-z0-9_%/-]+$/.test(h))) {
      headers = single;
      useSingleSpaceFallback = true;
    } else {
      return null;
    }
  }
  if (headers.length < 2 || headers.length > 14) return null;

  // Reject prose/log lines that happen to contain double spaces
  const headerLooksTabular = headers.every((h) => h.length <= 32 && !/[.。;；]/.test(h));
  if (!headerLooksTabular) return null;

  const rows: string[][] = [];
  for (let i = 1; i < lines.length; i++) {
    const raw = lines[i];
    const cols = useSingleSpaceFallback ? raw.trim().split(/\s+/) : splitByMultiSpace(raw);
    if (cols.length === 0) continue;
    if (cols.length === headers.length) {
      rows.push(cols);
    } else if (cols.length > headers.length) {
      // Merge extra trailing columns into the last cell (e.g. COMMAND / PORTS / Mounted on)
      const merged = [...cols.slice(0, headers.length - 1), cols.slice(headers.length - 1).join(" ")];
      rows.push(merged);
    } else if (cols.length >= Math.max(2, headers.length - 2)) {
      const padded = [...cols];
      while (padded.length < headers.length) padded.push("");
      rows.push(padded);
    } else {
      // Too inconsistent to be a clean table
      return null;
    }
  }
  if (rows.length === 0) return null;

  let anomalyCount = 0;
  for (const r of rows) {
    if (r.some((c) => ["danger", "warn"].includes(classifyCellSeverity(c)))) anomalyCount++;
  }
  return {
    kind: "table",
    source: detectSource(command),
    headers,
    rows,
    anomalyCount,
  };
}

export function parseStructuredOutput(command: string, rawOutput: string): StructuredOutput {
  if (!rawOutput || rawOutput.length < 10) return null;
  const clean = stripAnsiCodes(rawOutput);
  return tryParseJson(clean) ?? tryParseTable(command, clean);
}
