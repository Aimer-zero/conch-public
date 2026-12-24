import { formatDuration, type CommandBlock } from "./commandBlocks";

export interface SessionLogMeta {
  title?: string;
  exportedAt?: Date;
}

const SECRET_KEY_PATTERN =
  "(?:aws[_-]?secret[a-z0-9_-]*|(?:[a-z0-9_-]*[_-])?(?:password|passwd|secret|api[_-]?key|apikey|token|private[_-]?key|client[_-]?secret|client-key-data))";

const DOUBLE_QUOTED_SECRET_RE = new RegExp(
  `(["']?${SECRET_KEY_PATTERN}["']?[^\\S\\r\\n]*[:=][^\\S\\r\\n]*")(?!\\[REDACTED)((?:[^"\\\\]|\\\\.)+)(")`,
  "gi",
);
const SINGLE_QUOTED_SECRET_RE = new RegExp(
  `(["']?${SECRET_KEY_PATTERN}["']?[^\\S\\r\\n]*[:=][^\\S\\r\\n]*')(?!\\[REDACTED)((?:[^'\\\\]|\\\\.)+)(')`,
  "gi",
);
const UNQUOTED_SECRET_RE = new RegExp(
  `(["']?${SECRET_KEY_PATTERN}["']?[^\\S\\r\\n]*[:=][^\\S\\r\\n]*)(?!\\[REDACTED)([^\\s"'\`,;}\\]&]+)`,
  "gi",
);
const CLI_FLAG_SECRET_RE =
  /(--(?:password|passwd|token|api[-_]?key|secret)\s+)(?!-|\[REDACTED)([^\s"'`,;}\]]+)/gi;

/**
 * Redacts private keys, Bearer tokens, JWTs, AWS keys, URL credentials, API keys,
 * and sensitive key-value pairs so exported terminal transcripts are safe to share.
 */
export function redactTerminalLog(input: string): string {
  if (!input) return input;
  return input
    .replace(
      /-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----[\s\S]*?-----END [A-Z0-9 ]*PRIVATE KEY-----/g,
      "[REDACTED:PRIVATE_KEY]",
    )
    .replace(/-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----[\s\S]*/g, "[REDACTED:PRIVATE_KEY]")
    .replace(
      /(["']?authorization["']?[^\S\r\n]*[:=][^\S\r\n]*["']?(?:bearer|basic|token)\s+)(?!\[REDACTED)[^\s"',;]+/gi,
      "$1[REDACTED]",
    )
    .replace(/\b(Bearer\s+)(?!\[REDACTED)[A-Za-z0-9._~+/=-]{6,}/gi, "$1[REDACTED]")
    .replace(/\beyJ[A-Za-z0-9_-]{10,}\.eyJ[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}\b/g, "[REDACTED:JWT]")
    .replace(/\b(?:AKIA|ASIA)[0-9A-Z]{16}\b/g, "[REDACTED:AWS_KEY]")
    .replace(
      /\b(?:sk-(?:proj-|ant-|live-|test-)?[A-Za-z0-9_-]{16,}|(?:ghp|gho|ghu|ghs|ghr|github_pat)_[A-Za-z0-9_]{16,}|glpat-[A-Za-z0-9_-]{16,}|xox[baprs]-[A-Za-z0-9-]{10,})\b/g,
      "[REDACTED:API_KEY]",
    )
    .replace(
      /([a-zA-Z][a-zA-Z0-9+.-]{1,15}:\/\/[^:/\s@"']{1,64}:)(?!\[REDACTED)([^@\s/'"]+)(@)/g,
      "$1[REDACTED]$3",
    )
    .replace(DOUBLE_QUOTED_SECRET_RE, "$1[REDACTED]$3")
    .replace(SINGLE_QUOTED_SECRET_RE, "$1[REDACTED]$3")
    .replace(UNQUOTED_SECRET_RE, "$1[REDACTED]")
    .replace(CLI_FLAG_SECRET_RE, "$1[REDACTED]");
}

function blockTimestampMs(block: CommandBlock): number {
  if (typeof block.startedAtMs === "number" && Number.isFinite(block.startedAtMs)) {
    return block.startedAtMs;
  }
  const parsed = Date.parse(block.startedAt);
  return Number.isFinite(parsed) ? parsed : 0;
}

function formatBlockTimestamp(block: CommandBlock): string {
  if (block.startedAt?.trim()) return block.startedAt.trim();
  if (typeof block.startedAtMs === "number" && Number.isFinite(block.startedAtMs)) {
    return new Date(block.startedAtMs).toISOString();
  }
  return "unknown";
}

function sanitizeHeaderTitle(title?: string): string {
  const cleaned = title?.replace(/[\r\n]+/g, " ").trim();
  return cleaned ? redactTerminalLog(cleaned) : "terminal";
}

function slugifyTitle(title?: string): string {
  if (!title) return "session";
  const slug = title
    .trim()
    .toLowerCase()
    .replace(/[^a-z0-9_-]+/g, "-")
    .replace(/^[-_]+|[-_]+$/g, "")
    .replace(/-{2,}/g, "-")
    .slice(0, 48)
    .replace(/[-_]+$/, "");
  return slug || "session";
}

/**
 * Formats captured terminal command blocks chronologically (oldest -> newest)
 * into a clean, redacted plain-text `.log` transcript.
 */
export function formatCommandBlocksLog(blocks: CommandBlock[], meta: SessionLogMeta = {}): string {
  const exportedAt =
    meta.exportedAt && !Number.isNaN(meta.exportedAt.getTime()) ? meta.exportedAt : new Date();
  // `CommandBlockTracker.list()` stores newest-first; reversing before sorting
  // preserves chronological order even when consecutive blocks share a millisecond.
  const chronological = [...blocks].reverse().sort((a, b) => blockTimestampMs(a) - blockTimestampMs(b));

  const lines: string[] = [
    "# Conch Terminal Session Log",
    `# Session: ${sanitizeHeaderTitle(meta.title)}`,
    `# Exported: ${exportedAt.toISOString()}`,
    `# Blocks: ${chronological.length}`,
    "# Redaction: Secrets and private keys automatically redacted",
  ];

  if (chronological.length === 0) {
    lines.push("", "(no command blocks captured)");
    return `${lines.join("\n")}\n`;
  }

  for (let i = 0; i < chronological.length; i++) {
    const block = chronological[i];
    const metaParts: string[] = [`[#${i + 1}] ${formatBlockTimestamp(block)}`];
    if (block.cwd) metaParts.push(`cwd: ${redactTerminalLog(block.cwd)}`);
    if (block.exitCode !== undefined) {
      metaParts.push(`exit: ${block.exitCode}`);
    } else {
      metaParts.push(`status: ${block.status}`);
    }
    const duration = formatDuration(block.durationMs);
    if (duration) metaParts.push(`duration: ${duration}`);

    lines.push(
      "",
      "================================================================================",
      metaParts.join(" | "),
      `$ ${redactTerminalLog(block.command)}`,
    );

    if (block.output) {
      lines.push(redactTerminalLog(block.output));
    }
    if (block.truncated) {
      lines.push("[output truncated]");
    }
  }

  return `${lines.join("\n")}\n`;
}

/**
 * Generates a safe default filename such as `conch-terminal-prod-api-20260515-0905.log`.
 */
export function defaultLogFilename(title?: string, now: Date = new Date()): string {
  const safeDate = Number.isNaN(now.getTime()) ? new Date() : now;
  const pad = (n: number) => String(n).padStart(2, "0");
  const stamp = `${safeDate.getFullYear()}${pad(safeDate.getMonth() + 1)}${pad(safeDate.getDate())}-${pad(safeDate.getHours())}${pad(safeDate.getMinutes())}`;
  return `conch-terminal-${slugifyTitle(title)}-${stamp}.log`;
}
