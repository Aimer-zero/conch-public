export type LogSeverity = "error" | "warn" | "normal";

export const LOG_SOURCE_PALETTE = [
  "#38bdf8", // sky
  "#34d399", // emerald
  "#a78bfa", // violet
  "#fbbf24", // amber
  "#fb7185", // rose
  "#60a5fa", // blue
  "#2dd4bf", // teal
  "#f472b6", // pink
  "#fb923c", // orange
  "#a3e635", // lime
  "#c084fc", // purple
  "#22d3ee", // cyan
] as const;

/**
 * Deterministic per-(pod, container) high-contrast color for dark UI.
 */
export function colorForLogSource(pod: string, container: string): string {
  const key = `${pod}\0${container}`;
  // FNV-1a 32-bit hash for well-distributed deterministic palette mapping
  let hash = 0x811c9dc5;
  for (let i = 0; i < key.length; i++) {
    hash ^= key.charCodeAt(i);
    hash = Math.imul(hash, 0x01000193);
  }
  const index = (hash >>> 0) % LOG_SOURCE_PALETTE.length;
  return LOG_SOURCE_PALETTE[index];
}

const ERROR_TOKEN_RE =
  /\b(?:ERROR|FATAL|PANIC|CRITICAL|SEVERE|OOMKilled)\b|\b(?:[A-Z][A-Za-z0-9_]*Exception|Exception|Traceback)\b|\b(?:level|lvl|severity)["']?\s*[:=]\s*["']?(?:err|error|fatal|panic|crit|critical)["']?\b|\b(?:panic|fatal|error)\s*:|\[(?:err|error|fatal|panic|crit)\]/;

const ERROR_STRUCTURED_I_RE =
  /\b(?:level|lvl|severity)["']?\s*[:=]\s*["']?(?:err|error|fatal|panic|crit|critical)["']?\b|\b(?:panic|fatal|error)\s*:|\[(?:err|error|fatal|panic|crit)\]/i;

const WARN_UPPER_OR_STRUCTURED_RE =
  /\b(?:WARN|WARNING)\b|\b(?:level|lvl|severity)["']?\s*[:=]\s*["']?(?:warn|warning)["']?\b|\bwarn(?:ing)?\s*:|\[(?:warn|warning|wrn)\]/;

/**
 * Classifies a log line into "error" | "warn" | "normal".
 * Matches ERROR/FATAL/PANIC/Exception/Traceback (and structured level=error) before WARN/WARNING.
 */
export function classifyLogSeverity(text: string): LogSeverity {
  if (!text) return "normal";
  if (ERROR_TOKEN_RE.test(text) || ERROR_STRUCTURED_I_RE.test(text)) {
    return "error";
  }
  if (WARN_UPPER_OR_STRUCTURED_RE.test(text)) {
    return "warn";
  }
  // Check case-insensitive structured / prefixed warning forms without matching plain prose "warning"
  if (
    /\b(?:level|lvl|severity)["']?\s*[:=]\s*["']?(?:warn|warning)["']?\b|\bwarn(?:ing)?\s*:|\[(?:warn|warning|wrn)\]/i.test(
      text,
    )
  ) {
    return "warn";
  }
  return "normal";
}

export interface CompiledLogMatcher {
  regex: RegExp | null;
  error: string | null;
}

const MAX_HIGHLIGHT_MATCHES = 200;

export function escapeRegexLiteral(value: string): string {
  return value.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
}

export function compileLogMatcher(query: string, useRegex: boolean): CompiledLogMatcher {
  const trimmed = query.trim();
  if (!trimmed) return { regex: null, error: null };
  if (!useRegex) {
    return { regex: new RegExp(escapeRegexLiteral(trimmed), "gi"), error: null };
  }
  try {
    return { regex: new RegExp(query, "gi"), error: null };
  } catch (err) {
    return {
      regex: null,
      error: err instanceof Error ? err.message : String(err),
    };
  }
}

export function matchesLogQuery(text: string, matcher: CompiledLogMatcher): boolean {
  if (!matcher.regex) return true;
  matcher.regex.lastIndex = 0;
  return matcher.regex.test(text);
}

export interface HighlightSpan {
  start: number;
  end: number;
  active?: boolean;
}

export interface HighlightSegment {
  text: string;
  match: boolean;
  active: boolean;
  start: number;
  end: number;
}

export function findRegexMatches(
  text: string,
  regex: RegExp,
  limit = MAX_HIGHLIGHT_MATCHES,
): HighlightSpan[] {
  const flags = regex.flags.includes("g") ? regex.flags : `${regex.flags}g`;
  const re = new RegExp(regex.source, flags);
  const spans: HighlightSpan[] = [];
  for (let match = re.exec(text); match !== null && spans.length < limit; match = re.exec(text)) {
    const start = match.index;
    const end = start + match[0].length;
    if (end > start) {
      spans.push({ start, end });
    } else {
      // Prevent infinite loop on zero-length matches such as `^` or `.*`
      re.lastIndex = start + 1;
      if (re.lastIndex > text.length) break;
    }
  }
  return spans;
}

/**
 * Splits `text` into non-overlapping segments for safe inline JSX highlighting (no dangerouslySetInnerHTML).
 * Optional `activeRange` marks a specific [start, end) range as active (e.g. current Ctrl+F match).
 */
export function splitHighlightSegments(
  text: string,
  query: string,
  useRegex: boolean,
  activeRange?: { start: number; end: number },
): HighlightSegment[] {
  if (!text) return [];
  const compiled = compileLogMatcher(query, useRegex);
  if (!compiled.regex) {
    if (
      activeRange &&
      activeRange.start >= 0 &&
      activeRange.end > activeRange.start &&
      activeRange.end <= text.length
    ) {
      return sliceSpans(text, [{ start: activeRange.start, end: activeRange.end, active: true }]);
    }
    return [{ text, match: false, active: false, start: 0, end: text.length }];
  }
  const spans = findRegexMatches(text, compiled.regex);
  if (
    activeRange &&
    activeRange.start >= 0 &&
    activeRange.end > activeRange.start &&
    activeRange.end <= text.length
  ) {
    let tagged = false;
    for (const span of spans) {
      if (span.start === activeRange.start && span.end === activeRange.end) {
        span.active = true;
        tagged = true;
        break;
      }
    }
    if (!tagged) {
      spans.push({ start: activeRange.start, end: activeRange.end, active: true });
    }
  }
  return sliceSpans(text, spans);
}

/**
 * Merges an arbitrary set of highlight spans into non-overlapping ordered segments covering `text`.
 * Active spans take priority over regular spans when overlapping.
 */
export function sliceSpans(text: string, rawSpans: readonly HighlightSpan[]): HighlightSegment[] {
  if (!text) return [];
  const valid = rawSpans
    .map((s) => ({
      start: Math.max(0, Math.min(text.length, s.start)),
      end: Math.max(0, Math.min(text.length, s.end)),
      active: Boolean(s.active),
    }))
    .filter((s) => s.end > s.start);

  if (!valid.length) {
    return [{ text, match: false, active: false, start: 0, end: text.length }];
  }

  // Collect boundary points to cleanly handle overlaps without losing active priority
  const points = new Set<number>([0, text.length]);
  for (const s of valid) {
    points.add(s.start);
    points.add(s.end);
  }
  const sorted = [...points].sort((a, b) => a - b);
  const segments: HighlightSegment[] = [];

  for (let i = 0; i < sorted.length - 1; i++) {
    const start = sorted[i];
    const end = sorted[i + 1];
    if (end <= start) continue;
    let match = false;
    let active = false;
    for (const s of valid) {
      if (s.start <= start && s.end >= end) {
        match = true;
        if (s.active) active = true;
      }
    }
    const prev = segments[segments.length - 1];
    if (prev && prev.match === match && prev.active === active && prev.end === start) {
      prev.end = end;
      prev.text += text.slice(start, end);
    } else {
      segments.push({ text: text.slice(start, end), match, active, start, end });
    }
  }
  return segments;
}

/**
 * Finds the index of the log row whose timestamp is closest to `isoTime`.
 * Returns -1 if `isoTime` is invalid or no row has a parseable timestamp.
 */
export function findClosestLogIndex(rows: readonly { time: string }[], isoTime: string): number {
  const target = Date.parse(isoTime);
  if (!Number.isFinite(target) || rows.length === 0) return -1;

  let bestIndex = -1;
  let bestDiff = Number.POSITIVE_INFINITY;

  for (let i = 0; i < rows.length; i++) {
    const stamp = Date.parse(rows[i].time);
    if (!Number.isFinite(stamp)) continue;
    const diff = Math.abs(stamp - target);
    if (diff < bestDiff) {
      bestDiff = diff;
      bestIndex = i;
      if (diff === 0) break;
    }
  }
  return bestIndex;
}
