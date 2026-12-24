/**
 * Non-destructive xterm.js decoration engine:
 * - 19 built-in syntax highlight presets + custom regex rules (hot-reloaded)
 * - CJK / wide-character cell column mapper
 * - Incremental decoration diffing + alternate-screen skip (with `top` exception)
 * - Terminal Rainbow Brackets (`()[]{}` 6-color nesting depth)
 * - Cursor Line Highlight
 * - Pure-HTML Rainbow Brackets helper for SFTP RemoteEditorSurface
 */
import type { IDecoration, IMarker, Terminal } from "@xterm/xterm";

export interface TerminalHighlightRule {
  id: string;
  name: string;
  pattern: string;
  color: string;
  enabled: boolean;
  builtin?: boolean;
}

export const HIGHLIGHT_RULES_STORAGE_KEY = "conch.terminal.highlightRules.v1";
export const HIGHLIGHT_RULES_EVENT = "conch:highlight-rules-changed";
export const RAINBOW_BRACKETS_STORAGE_KEY = "conch.terminal.rainbowBrackets.v1";
export const RAINBOW_BRACKETS_EVENT = "conch:rainbow-brackets-changed";

export const RAINBOW_BRACKET_COLORS = [
  "#e56b6f",
  "#d99b52",
  "#eab308",
  "#4cc38a",
  "#38bdf8",
  "#a78bfa",
] as const;

export const BUILTIN_HIGHLIGHT_RULES: TerminalHighlightRule[] = [
  {
    id: "url",
    name: "URL / URI",
    pattern: "https?:\\/\\/[^\\s\"'<>`\\])]+",
    color: "#60a5fa",
    enabled: true,
    builtin: true,
  },
  {
    id: "ipv4",
    name: "IPv4",
    pattern: "\\b(?:(?:25[0-5]|2[0-4]\\d|1?\\d?\\d)\\.){3}(?:25[0-5]|2[0-4]\\d|1?\\d?\\d)(?:\\/\\d{1,2})?\\b",
    color: "#4cc38a",
    enabled: true,
    builtin: true,
  },
  {
    id: "ipv6",
    name: "IPv6",
    pattern: "\\b(?:[0-9a-fA-F]{1,4}:){2,7}[0-9a-fA-F]{1,4}\\b",
    color: "#2dd4bf",
    enabled: false,
    builtin: true,
  },
  {
    id: "email",
    name: "Email",
    pattern: "\\b[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\\.[A-Za-z]{2,}\\b",
    color: "#a78bfa",
    enabled: false,
    builtin: true,
  },
  {
    id: "iso-date",
    name: "ISO Date",
    pattern: "\\b\\d{4}-\\d{2}-\\d{2}(?:[T ]\\d{2}:\\d{2}:\\d{2}(?:\\.\\d+)?(?:Z|[+-]\\d{2}:?\\d{2})?)?\\b",
    color: "#d99b52",
    enabled: true,
    builtin: true,
  },
  {
    id: "unix-date",
    name: "Unix Date",
    pattern:
      "\\b(?:Mon|Tue|Wed|Thu|Fri|Sat|Sun)\\s+(?:Jan|Feb|Mar|Apr|May|Jun|Jul|Aug|Sep|Oct|Nov|Dec)\\s+\\d{1,2}\\b",
    color: "#eab308",
    enabled: false,
    builtin: true,
  },
  {
    id: "time",
    name: "Time (HH:MM:SS)",
    pattern: "\\b\\d{2}:\\d{2}:\\d{2}(?:\\.\\d{1,6})?\\b",
    color: "#38bdf8",
    enabled: false,
    builtin: true,
  },
  {
    id: "syslog-date",
    name: "Syslog Date",
    pattern: "\\b(?:Jan|Feb|Mar|Apr|May|Jun|Jul|Aug|Sep|Oct|Nov|Dec)\\s+\\d{1,2}\\s+\\d{2}:\\d{2}:\\d{2}\\b",
    color: "#f472b6",
    enabled: false,
    builtin: true,
  },
  {
    id: "uuid",
    name: "UUID",
    pattern: "\\b[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}\\b",
    color: "#fb7185",
    enabled: true,
    builtin: true,
  },
  {
    id: "error",
    name: "Error / Failed",
    pattern: "\\b(?:error|failed|failure|exception|fatal|critical|panic|oomkilled|crashloopbackoff)\\b",
    color: "#e56b6f",
    enabled: true,
    builtin: true,
  },
  {
    id: "warning",
    name: "Warning",
    pattern: "\\b(?:warning|warn|caution|deprecated|timeout)\\b",
    color: "#d99b52",
    enabled: true,
    builtin: true,
  },
  {
    id: "info",
    name: "Info",
    pattern: "\\binfo(?:rmation)?\\b",
    color: "#38bdf8",
    enabled: false,
    builtin: true,
  },
  {
    id: "debug",
    name: "Debug / Trace",
    pattern: "\\b(?:debug|trace|verbose)\\b",
    color: "#94a3b8",
    enabled: false,
    builtin: true,
  },
  {
    id: "success",
    name: "Success / OK",
    pattern: "\\b(?:success|succeeded|ok|passed|done|complete|completed|ready|healthy)\\b",
    color: "#4cc38a",
    enabled: true,
    builtin: true,
  },
  {
    id: "number",
    name: "Number",
    pattern: "\\b\\d+(?:\\.\\d+)?%\\b",
    color: "#38bdf8",
    enabled: false,
    builtin: true,
  },
  {
    id: "filepath",
    name: "File Path",
    pattern: "(?:^|[\\s(=:])\\/(?:[\\w.-]+\\/)*[\\w.-]+",
    color: "#a78bfa",
    enabled: false,
    builtin: true,
  },
  {
    id: "mem-size",
    name: "Memory / Disk Size",
    pattern: "\\b\\d+(?:\\.\\d+)?\\s*(?:Ki?B|Mi?B|Gi?B|Ti?B|Pi?B|KB|MB|GB|TB)\\b",
    color: "#c084fc",
    enabled: true,
    builtin: true,
  },
  {
    id: "table-sep",
    name: "Table Separators",
    pattern: "[+─━═┌┐└┘├┤┬┴┼│┃║]{3,}",
    color: "#71717a",
    enabled: false,
    builtin: true,
  },
  {
    id: "mac-addr",
    name: "MAC Address",
    pattern: "\\b(?:[0-9a-fA-F]{2}:){5}[0-9a-fA-F]{2}\\b",
    color: "#2dd4bf",
    enabled: true,
    builtin: true,
  },
];

export function validateHighlightPattern(pattern: string): string | null {
  if (!pattern.trim()) return "正则表达式不能为空";
  if (pattern.length > 512) return "正则表达式过长";
  try {
    new RegExp(pattern, "gi");
    return null;
  } catch (err) {
    return err instanceof Error ? err.message : String(err);
  }
}

export function loadHighlightRules(): TerminalHighlightRule[] {
  try {
    const raw = localStorage.getItem(HIGHLIGHT_RULES_STORAGE_KEY);
    if (!raw) return BUILTIN_HIGHLIGHT_RULES.map((r) => ({ ...r }));
    const parsed = JSON.parse(raw) as TerminalHighlightRule[];
    if (!Array.isArray(parsed) || parsed.length === 0) {
      return BUILTIN_HIGHLIGHT_RULES.map((r) => ({ ...r }));
    }
    return parsed.filter(
      (r) => r && typeof r.id === "string" && typeof r.pattern === "string" && typeof r.color === "string",
    );
  } catch {
    return BUILTIN_HIGHLIGHT_RULES.map((r) => ({ ...r }));
  }
}

export function saveHighlightRules(rules: TerminalHighlightRule[]): void {
  try {
    localStorage.setItem(HIGHLIGHT_RULES_STORAGE_KEY, JSON.stringify(rules));
  } catch {
    // ignore storage quota errors
  }
  window.dispatchEvent(new CustomEvent(HIGHLIGHT_RULES_EVENT, { detail: rules }));
}

export function loadRainbowBracketsEnabled(): boolean {
  try {
    const raw = localStorage.getItem(RAINBOW_BRACKETS_STORAGE_KEY);
    return raw === null ? false : raw === "true";
  } catch {
    return false;
  }
}

export function saveRainbowBracketsEnabled(enabled: boolean): void {
  try {
    localStorage.setItem(RAINBOW_BRACKETS_STORAGE_KEY, String(enabled));
  } catch {
    // ignore
  }
  window.dispatchEvent(new CustomEvent(RAINBOW_BRACKETS_EVENT, { detail: enabled }));
}

/**
 * Build a string-offset → terminal-cell-column mapping so regex match indices align
 * accurately when CJK double-width characters exist on the same line.
 */
export function buildCellColumnMap(line: {
  length: number;
  getCell: (x: number) => { getChars: () => string; getWidth: () => number } | undefined;
}): { text: string; colByIndex: number[]; widthByIndex: number[] } {
  const parts: string[] = [];
  const colByIndex: number[] = [];
  const widthByIndex: number[] = [];
  for (let col = 0; col < line.length; col++) {
    const cell = line.getCell(col);
    if (!cell) continue;
    const width = cell.getWidth();
    if (width === 0) continue; // trailing cell of wide CJK char
    const chars = cell.getChars() || " ";
    parts.push(chars);
    for (let i = 0; i < chars.length; i++) {
      colByIndex.push(col);
      widthByIndex.push(i === 0 ? width : 0);
    }
  }
  return { text: parts.join(""), colByIndex, widthByIndex };
}

function isTopAlternateScreen(term: Terminal): boolean {
  const buf = term.buffer.active;
  let sawTopHeader = false;
  let sawTasks = false;
  const maxLines = Math.min(8, buf.length);
  for (let i = 0; i < maxLines; i++) {
    const line = buf.getLine(buf.viewportY + i)?.translateToString(true) ?? "";
    if (/^top\s+-\s+\d{1,2}:\d{2}(?::\d{2})?\s+up\b/i.test(line)) sawTopHeader = true;
    if (/^(?:Tasks|Threads):\s+\d+/i.test(line)) sawTasks = true;
  }
  return sawTopHeader && sawTasks;
}

export interface TerminalDecorationController {
  refresh: () => void;
  setOptions: (opts: {
    highlightsEnabled: boolean;
    rainbowBrackets: boolean;
    cursorLineHighlight: boolean;
  }) => void;
  setVisible?: (visible: boolean) => void;
  dispose: () => void;
}

/**
 * Attach non-destructive syntax highlights, rainbow brackets, and cursor-line highlight
 * to an xterm.js Terminal instance.
 */
export function attachTerminalDecorations(
  term: Terminal,
  initial: {
    highlightsEnabled: boolean;
    rainbowBrackets: boolean;
    cursorLineHighlight: boolean;
  },
): TerminalDecorationController {
  let opts = { ...initial };
  let compiledRules: { id: string; color: string; regex: RegExp }[] = [];
  const activeDecos = new Map<string, { marker: IMarker; deco: IDecoration }>();
  type CachedMatch = { id: string; color: string; startIdx: number; endIdx: number };
  const lineMatchCache = new Map<string, CachedMatch[]>();
  const MAX_LINE_CACHE = 256;
  const ASCII_PRINTABLE_RE = /^[\x20-\x7e]*$/;
  let cursorMarker: IMarker | null = null;
  let cursorDeco: IDecoration | null = null;
  let lastCursorKey = "";
  let timer: number | null = null;
  let disposed = false;

  const compile = () => {
    const rules = loadHighlightRules();
    compiledRules = [];
    lineMatchCache.clear();
    for (const r of rules) {
      if (!r.enabled || !r.pattern.trim()) continue;
      try {
        compiledRules.push({ id: r.id, color: r.color, regex: new RegExp(r.pattern, "gi") });
      } catch {
        // skip invalid user regex
      }
    }
  };

  const matchRuleSpans = (text: string): CachedMatch[] => {
    const cached = lineMatchCache.get(text);
    if (cached) return cached;
    const matches: CachedMatch[] = [];
    for (const rule of compiledRules) {
      rule.regex.lastIndex = 0;
      let m = rule.regex.exec(text);
      let guard = 0;
      while (m !== null && guard++ < 64) {
        if (!m[0]) {
          rule.regex.lastIndex++;
          m = rule.regex.exec(text);
          continue;
        }
        matches.push({
          id: rule.id,
          color: rule.color,
          startIdx: m.index,
          endIdx: m.index + m[0].length - 1,
        });
        m = rule.regex.exec(text);
      }
    }
    if (lineMatchCache.size >= MAX_LINE_CACHE) {
      const oldest = lineMatchCache.keys().next().value;
      if (oldest !== undefined) lineMatchCache.delete(oldest);
    }
    lineMatchCache.set(text, matches);
    return matches;
  };

  const clearAllRuleDecos = () => {
    for (const item of activeDecos.values()) {
      item.deco.dispose();
      item.marker.dispose();
    }
    activeDecos.clear();
  };

  const clearCursorDeco = () => {
    cursorDeco?.dispose();
    cursorMarker?.dispose();
    cursorDeco = null;
    cursorMarker = null;
    lastCursorKey = "";
  };

  const isLightThemeBackground = (): boolean => {
    const bg = term.options?.theme?.background?.trim();
    if (!bg || !bg.startsWith("#") || bg.length < 7) return false;
    const r = parseInt(bg.slice(1, 3), 16);
    const g = parseInt(bg.slice(3, 5), 16);
    const b = parseInt(bg.slice(5, 7), 16);
    if (Number.isNaN(r) || Number.isNaN(g) || Number.isNaN(b)) return false;
    return (0.299 * r + 0.587 * g + 0.114 * b) / 255 > 0.55;
  };

  const sanitizeHex6 = (color: string): string => {
    const trimmed = color.trim();
    if (/^#[0-9a-fA-F]{8}$/.test(trimmed)) return trimmed.slice(0, 7);
    if (/^#[0-9a-fA-F]{6}$/.test(trimmed)) return trimmed;
    return "#a1a1aa";
  };

  let cursorRaf: number | undefined;
  let externallyVisible = true;

  const isTerminalHidden = () => {
    if (!externallyVisible) return true;
    if (typeof document !== "undefined" && document.hidden) return true;
    return false;
  };

  const updateCursorLine = () => {
    if (disposed || isTerminalHidden()) return;
    if (!opts.cursorLineHighlight || term.buffer.active.type === "alternate") {
      clearCursorDeco();
      return;
    }
    if (typeof term.registerMarker !== "function" || typeof term.registerDecoration !== "function") return;
    const buf = term.buffer.active;
    const cursorRow = buf.baseY + buf.cursorY;
    const themeBg = term.options?.theme?.background ?? "";
    const nextCursorKey = `${cursorRow}:${term.cols}:${themeBg}`;
    if (cursorDeco && cursorMarker && !cursorMarker.isDisposed && nextCursorKey === lastCursorKey) {
      return;
    }
    clearCursorDeco();
    const marker = term.registerMarker(0);
    if (!marker) return;
    let deco: IDecoration | undefined;
    try {
      // IMPORTANT: Never pass an 8-digit #rrggbbaa hex to xterm's `backgroundColor` option —
      // xterm's DOM renderer bit-shifts away the alpha byte (rgba >> 8 & 0xffffff), turning
      // "#ffffff0d" into solid opaque "#ffffff" white and forcing text contrast gray-out!
      // Instead, style the bottom-layer decoration DOM element via `onRender` with true rgba.
      deco = term.registerDecoration({
        marker,
        x: 0,
        width: term.cols,
        height: 1,
        layer: "bottom",
      });
    } catch {
      marker.dispose();
      return;
    }
    if (!deco) {
      marker.dispose();
      return;
    }
    const bgRgba = isLightThemeBackground() ? "rgba(0, 0, 0, 0.045)" : "rgba(255, 255, 255, 0.038)";
    deco.onRender?.((el) => {
      el.style.pointerEvents = "none";
      el.style.backgroundColor = bgRgba;
      el.style.borderRadius = "2px";
    });
    cursorMarker = marker;
    cursorDeco = deco;
    lastCursorKey = nextCursorKey;
  };

  const scheduleCursorLine = () => {
    if (disposed || cursorRaf !== undefined) return;
    if (typeof requestAnimationFrame === "function") {
      cursorRaf = requestAnimationFrame(() => {
        cursorRaf = undefined;
        updateCursorLine();
      });
    } else {
      updateCursorLine();
    }
  };

  const applyDecorations = () => {
    if (disposed || isTerminalHidden()) return;
    if (typeof term.registerMarker !== "function" || typeof term.registerDecoration !== "function") return;
    const buf = term.buffer.active;
    const inAlt = buf.type === "alternate";
    if (inAlt && !isTopAlternateScreen(term)) {
      clearAllRuleDecos();
      return;
    }
    if (!opts.highlightsEnabled && !opts.rainbowBrackets) {
      clearAllRuleDecos();
      return;
    }

    const startRow = Math.max(0, buf.viewportY);
    const endRow = Math.min(buf.length - 1, buf.viewportY + Math.max(1, term.rows) - 1);
    const cursorAbsRow = buf.baseY + buf.cursorY;
    const desired = new Map<string, { line: number; x: number; width: number; color: string }>();
    const MAX_DECOS = 300;

    let bracketDepth = 0;
    for (let row = startRow; row <= endRow && desired.size < MAX_DECOS; row++) {
      const line = buf.getLine(row);
      if (!line) continue;
      // Reset bracket nesting per logical line so unmatched `1)` log bullets don't poison subsequent lines
      if (!line.isWrapped) bracketDepth = 0;
      let text: string;
      let colByIndex: number[] | null = null;
      let widthByIndex: number[] | null = null;
      const fastRaw = typeof line.translateToString === "function" ? line.translateToString(true) : null;
      if (fastRaw !== null) {
        if (!fastRaw.trim() || fastRaw.length > 2000) continue;
        if (ASCII_PRINTABLE_RE.test(fastRaw)) {
          text = fastRaw;
        } else {
          const mapped = buildCellColumnMap(line);
          text = mapped.text;
          colByIndex = mapped.colByIndex;
          widthByIndex = mapped.widthByIndex;
          if (!text.trim() || text.length > 2000) continue;
        }
      } else {
        const mapped = buildCellColumnMap(line);
        text = mapped.text;
        colByIndex = mapped.colByIndex;
        widthByIndex = mapped.widthByIndex;
        if (!text.trim() || text.length > 2000) continue;
      }

      if (opts.highlightsEnabled && compiledRules.length > 0) {
        const spans = matchRuleSpans(text);
        for (let sIdx = 0; sIdx < spans.length && desired.size < MAX_DECOS; sIdx++) {
          const span = spans[sIdx];
          const x = colByIndex ? colByIndex[span.startIdx] : span.startIdx;
          const endCol = colByIndex ? colByIndex[span.endIdx] : span.endIdx;
          if (x === undefined || endCol === undefined) continue;
          const tailWidth = widthByIndex ? widthByIndex[span.endIdx] || 1 : 1;
          const width = Math.max(1, endCol - x + tailWidth);
          const key = `${row}:${x}:${width}:${span.id}:${span.color}`;
          if (!desired.has(key)) {
            desired.set(key, { line: row, x, width, color: span.color });
          }
        }
      }

      if (opts.rainbowBrackets && !inAlt) {
        for (let i = 0; i < text.length && desired.size < MAX_DECOS; i++) {
          const ch = text[i];
          if (ch === "(" || ch === "[" || ch === "{") {
            const color = RAINBOW_BRACKET_COLORS[bracketDepth % RAINBOW_BRACKET_COLORS.length];
            bracketDepth++;
            const x = colByIndex ? colByIndex[i] : i;
            if (x !== undefined) {
              const key = `${row}:${x}:1:rb:${color}`;
              desired.set(key, { line: row, x, width: 1, color });
            }
          } else if (ch === ")" || ch === "]" || ch === "}") {
            bracketDepth = Math.max(0, bracketDepth - 1);
            const color = RAINBOW_BRACKET_COLORS[bracketDepth % RAINBOW_BRACKET_COLORS.length];
            const x = colByIndex ? colByIndex[i] : i;
            if (x !== undefined) {
              const key = `${row}:${x}:1:rb:${color}`;
              desired.set(key, { line: row, x, width: 1, color });
            }
          }
        }
      }
    }

    // Incremental diff: dispose stale decorations
    for (const [key, entry] of activeDecos) {
      if (!desired.has(key)) {
        entry.deco.dispose();
        entry.marker.dispose();
        activeDecos.delete(key);
      }
    }
    // Create only newly added decorations
    for (const [key, spec] of desired) {
      if (activeDecos.has(key)) continue;
      const marker = term.registerMarker(spec.line - cursorAbsRow);
      if (!marker) continue;
      let deco: IDecoration | undefined;
      try {
        // Use layer: "bottom" so xterm's selection highlight remains visible over highlighted tokens
        deco = term.registerDecoration({
          marker,
          x: spec.x,
          width: spec.width,
          foregroundColor: sanitizeHex6(spec.color),
          layer: "bottom",
        });
      } catch {
        marker.dispose();
        break;
      }
      if (!deco) {
        marker.dispose();
        continue;
      }
      activeDecos.set(key, { marker, deco });
    }
  };

  const schedule = () => {
    if (disposed) return;
    if (timer !== null) window.clearTimeout(timer);
    timer = window.setTimeout(() => {
      timer = null;
      applyDecorations();
    }, 180);
  };

  compile();
  const d1 =
    typeof term.onWriteParsed === "function"
      ? term.onWriteParsed(() => {
          schedule();
          scheduleCursorLine();
        })
      : { dispose: () => {} };
  const d2 =
    typeof term.onCursorMove === "function"
      ? term.onCursorMove(() => scheduleCursorLine())
      : { dispose: () => {} };
  const d3 =
    typeof term.onResize === "function"
      ? term.onResize(() => {
          schedule();
          scheduleCursorLine();
        })
      : { dispose: () => {} };
  const d4 =
    typeof term.onScroll === "function"
      ? term.onScroll(() => {
          schedule();
        })
      : { dispose: () => {} };
  const onRulesEvent = () => {
    compile();
    clearAllRuleDecos();
    applyDecorations();
  };
  const onRainbowEvent = (e: Event) => {
    const enabled = (e as CustomEvent<boolean>).detail;
    opts.rainbowBrackets = Boolean(enabled);
    clearAllRuleDecos();
    applyDecorations();
  };
  window.addEventListener(HIGHLIGHT_RULES_EVENT, onRulesEvent);
  window.addEventListener(RAINBOW_BRACKETS_EVENT, onRainbowEvent);
  schedule();
  updateCursorLine();

  return {
    refresh: () => {
      compile();
      clearAllRuleDecos();
      applyDecorations();
      updateCursorLine();
    },
    setOptions: (next) => {
      opts = { ...next };
      clearAllRuleDecos();
      applyDecorations();
      updateCursorLine();
    },
    setVisible: (visible: boolean) => {
      if (externallyVisible === visible) return;
      externallyVisible = visible;
      if (!visible) {
        if (timer !== null) {
          window.clearTimeout(timer);
          timer = null;
        }
        if (cursorRaf !== undefined && typeof cancelAnimationFrame === "function") {
          cancelAnimationFrame(cursorRaf);
          cursorRaf = undefined;
        }
        clearAllRuleDecos();
        clearCursorDeco();
      } else {
        schedule();
        scheduleCursorLine();
      }
    },
    dispose: () => {
      disposed = true;
      if (timer !== null) window.clearTimeout(timer);
      if (cursorRaf !== undefined && typeof cancelAnimationFrame === "function") {
        cancelAnimationFrame(cursorRaf);
        cursorRaf = undefined;
      }
      d1.dispose();
      d2.dispose();
      d3.dispose();
      d4.dispose();
      window.removeEventListener(HIGHLIGHT_RULES_EVENT, onRulesEvent);
      window.removeEventListener(RAINBOW_BRACKETS_EVENT, onRainbowEvent);
      clearAllRuleDecos();
      clearCursorDeco();
    },
  };
}

/**
 * Apply rainbow-bracket colorization to plain text tokens for code editors (`RemoteEditorSurface`),
 * safely ignoring HTML tags already emitted by `highlightLine`.
 */
export function applyRainbowBracketsToHtml(html: string): string {
  let depth = 0;
  let inTag = false;
  let inEntity = false;
  let out = "";
  for (let i = 0; i < html.length; i++) {
    const ch = html[i];
    if (ch === "<") {
      inTag = true;
      out += ch;
      continue;
    }
    if (ch === ">") {
      inTag = false;
      out += ch;
      continue;
    }
    if (inTag) {
      out += ch;
      continue;
    }
    if (ch === "&") {
      inEntity = true;
      out += ch;
      continue;
    }
    if (inEntity) {
      if (ch === ";") inEntity = false;
      out += ch;
      continue;
    }
    if (ch === "(" || ch === "[" || ch === "{") {
      const color = RAINBOW_BRACKET_COLORS[depth % RAINBOW_BRACKET_COLORS.length];
      depth++;
      out += `<span style="color:${color}">${ch}</span>`;
    } else if (ch === ")" || ch === "]" || ch === "}") {
      depth = Math.max(0, depth - 1);
      const color = RAINBOW_BRACKET_COLORS[depth % RAINBOW_BRACKET_COLORS.length];
      out += `<span style="color:${color}">${ch}</span>`;
    } else {
      out += ch;
    }
  }
  return out;
}
