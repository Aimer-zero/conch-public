export interface QueryParamRow {
  key: string;
  value: string;
  enabled: boolean;
}

export interface JsonToken {
  kind: "key" | "string" | "number" | "boolean" | "null" | "punct" | "plain";
  text: string;
}

function rewriteValidJson(trimmed: string, indent: number): string {
  const out: string[] = [];
  const len = trimmed.length;
  let i = 0;
  let depth = 0;

  const isWs = (ch: string) => ch === " " || ch === "\t" || ch === "\r" || ch === "\n";
  const skipWs = (pos: number) => {
    let p = pos;
    while (p < len && isWs(trimmed[p])) p += 1;
    return p;
  };

  while (i < len) {
    const ch = trimmed[i];
    if (isWs(ch)) {
      i += 1;
      continue;
    }
    if (ch === '"') {
      const start = i;
      i += 1;
      while (i < len) {
        const c = trimmed[i];
        if (c === "\\") {
          i += 2;
        } else if (c === '"') {
          i += 1;
          break;
        } else {
          i += 1;
        }
      }
      out.push(trimmed.slice(start, i));
      continue;
    }
    if (ch === "{" || ch === "[") {
      const closeChar = ch === "{" ? "}" : "]";
      const nextIdx = skipWs(i + 1);
      if (nextIdx < len && trimmed[nextIdx] === closeChar) {
        out.push(ch + closeChar);
        i = nextIdx + 1;
        continue;
      }
      depth += 1;
      out.push(indent > 0 ? `${ch}\n${" ".repeat(depth * indent)}` : ch);
      i += 1;
      continue;
    }
    if (ch === "}" || ch === "]") {
      depth = Math.max(0, depth - 1);
      out.push(indent > 0 ? `\n${" ".repeat(depth * indent)}${ch}` : ch);
      i += 1;
      continue;
    }
    if (ch === ",") {
      out.push(indent > 0 ? `,\n${" ".repeat(depth * indent)}` : ",");
      i += 1;
      continue;
    }
    if (ch === ":") {
      out.push(indent > 0 ? ": " : ":");
      i += 1;
      continue;
    }
    // Preserve numbers (including 64-bit Snowflake IDs and high-precision decimals),
    // booleans, and null verbatim without passing through IEEE-754 Number.
    const start = i;
    while (i < len && !isWs(trimmed[i]) && !"{}[],:".includes(trimmed[i])) {
      i += 1;
    }
    out.push(trimmed.slice(start, i));
  }
  return out.join("");
}

export function formatJsonText(raw: string): { ok: true; text: string } | { ok: false; error: string } {
  const trimmed = raw.trim();
  if (!trimmed) return { ok: true, text: "" };
  try {
    JSON.parse(trimmed);
    return { ok: true, text: rewriteValidJson(trimmed, 2) };
  } catch (e) {
    return { ok: false, error: e instanceof Error ? e.message : String(e) };
  }
}

export function minifyJsonText(raw: string): { ok: true; text: string } | { ok: false; error: string } {
  const trimmed = raw.trim();
  if (!trimmed) return { ok: true, text: "" };
  try {
    JSON.parse(trimmed);
    return { ok: true, text: rewriteValidJson(trimmed, 0) };
  } catch (e) {
    return { ok: false, error: e instanceof Error ? e.message : String(e) };
  }
}

export function validateJsonText(raw: string): { valid: true } | { valid: false; error: string } | null {
  const trimmed = raw.trim();
  if (!trimmed) return null;
  try {
    JSON.parse(trimmed);
    return { valid: true };
  } catch (e) {
    return { valid: false, error: e instanceof Error ? e.message : String(e) };
  }
}

export function isLikelyJson(raw: string, contentType = ""): boolean {
  const trimmed = raw.trim();
  if (!trimmed) return false;
  if (contentType.toLowerCase().includes("json")) return true;
  if (
    (trimmed.startsWith("{") && trimmed.endsWith("}")) ||
    (trimmed.startsWith("[") && trimmed.endsWith("]"))
  ) {
    try {
      JSON.parse(trimmed);
      return true;
    } catch {
      return false;
    }
  }
  return false;
}

/**
 * Lightweight, allocation-safe JSON tokenizer for syntax-colored rendering in JSX
 * without `dangerouslySetInnerHTML` or external parser dependencies.
 */
const JSON_TOKEN_RE =
  /("(?:\\u[a-fA-F0-9]{4}|\\[^u]|[^\\"])*"(?:\s*:)?|\b(?:true|false|null)\b|-?\d+(?:\.\d+)?(?:[eE][+-]?\d+)?|[{}\[\],:])/g;

export function tokenizeJson(text: string): JsonToken[] {
  const tokens: JsonToken[] = [];
  let lastIdx = 0;
  for (const match of text.matchAll(JSON_TOKEN_RE)) {
    const idx = match.index ?? 0;
    if (idx > lastIdx) {
      tokens.push({ kind: "plain", text: text.slice(lastIdx, idx) });
    }
    const raw = match[0];
    if (raw.startsWith('"')) {
      if (raw.endsWith(":")) {
        const colonIdx = raw.lastIndexOf(":");
        tokens.push({ kind: "key", text: raw.slice(0, colonIdx) });
        tokens.push({ kind: "punct", text: raw.slice(colonIdx) });
      } else {
        tokens.push({ kind: "string", text: raw });
      }
    } else if (raw === "true" || raw === "false") {
      tokens.push({ kind: "boolean", text: raw });
    } else if (raw === "null") {
      tokens.push({ kind: "null", text: raw });
    } else if (/^[{}\[\],:]$/.test(raw)) {
      tokens.push({ kind: "punct", text: raw });
    } else {
      tokens.push({ kind: "number", text: raw });
    }
    lastIdx = idx + raw.length;
  }
  if (lastIdx < text.length) {
    tokens.push({ kind: "plain", text: text.slice(lastIdx) });
  }
  return tokens;
}

export function parseUrlQueryParams(url: string): QueryParamRow[] {
  const qIdx = url.indexOf("?");
  if (qIdx < 0) return [];
  const hashIdx = url.indexOf("#", qIdx);
  const queryStr = hashIdx >= 0 ? url.slice(qIdx + 1, hashIdx) : url.slice(qIdx + 1);
  if (!queryStr) return [];
  const rows: QueryParamRow[] = [];
  for (const part of queryStr.split("&")) {
    if (!part) continue;
    const eqIdx = part.indexOf("=");
    const rawKey = eqIdx >= 0 ? part.slice(0, eqIdx) : part;
    const rawVal = eqIdx >= 0 ? part.slice(eqIdx + 1) : "";
    try {
      rows.push({
        key: decodeURIComponent(rawKey.replace(/\+/g, " ")),
        value: decodeURIComponent(rawVal.replace(/\+/g, " ")),
        enabled: true,
      });
    } catch {
      rows.push({ key: rawKey, value: rawVal, enabled: true });
    }
  }
  return rows;
}

export function applyQueryParamsToUrl(url: string, params: QueryParamRow[]): string {
  const hashIdx = url.indexOf("#");
  const hash = hashIdx >= 0 ? url.slice(hashIdx) : "";
  const withoutHash = hashIdx >= 0 ? url.slice(0, hashIdx) : url;
  const qIdx = withoutHash.indexOf("?");
  const base = qIdx >= 0 ? withoutHash.slice(0, qIdx) : withoutHash;

  const active = params.filter((p) => p.enabled && p.key.trim().length > 0);
  if (active.length === 0) return `${base}${hash}`;

  const encoded = active
    .map((p) => `${encodeURIComponent(p.key.trim())}=${encodeURIComponent(p.value)}`)
    .join("&");
  return `${base}?${encoded}${hash}`;
}

export function formatByteSize(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes < 0) return "0 B";
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(2)} MB`;
}
