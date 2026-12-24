import { outputExcerpt } from "./outputExcerpt";

// Terminal command block tracker: captures commands and pure ANSI-stripped outputs using
// OSC 133 (133;A/B/C/D;<exitCode>) and OSC 7 (cwd) when available, with a clean fallback
// heuristic for restricted servers without shell integration.

export type CommandBlockStatus = "running" | "success" | "error";
export type OutputLineSeverity = "error" | "warn" | null;
export type Osc133Event = "A" | "B" | "C" | "D";

export interface CommandBlock {
  id: string;
  command: string;
  output: string;
  startedAt: string;
  startedAtMs?: number;
  endedAt?: string;
  durationMs?: number;
  exitCode?: number;
  status: CommandBlockStatus;
  cwd?: string;
  truncated?: boolean;
  errorLineCount?: number;
  oscDriven?: boolean;
}

export interface Osc133Meta {
  command?: string | null;
  cwd?: string | null;
}

interface InternalBlock extends CommandBlock {
  _oscStarted?: boolean;
  _expectEchoStrip?: boolean;
  _echoBuf?: string;
}

const MAX_BLOCKS = 30;
const MAX_OUTPUT_CHARS = 8000;
const MAX_THROTTLED_TAIL_BYTES = 16 * 1024;
const ANSI_RE = /\x1b(?:\[[0-?]*[ -/]*[@-~]|\][^\x07\x1b]*(?:\x07|\x1b\\)|P[\s\S]*?\x1b\\|[@-Z\\-_])/g;
const INPUT_ESC_RE = /\x1b(?:\[[0-?]*[ -/]*[@-~]|O.|[@-Z\\-_])/g;
const INLINE_OSC_RE = /\x1b\](?:133;([ABCD])(?:;([^\x07\x1b]*))?|7;([^\x07\x1b]*))(?:\x07|\x1b\\)/g;
const INCOMPLETE_OSC_TAIL_RE = /\x1b(?:\](?:[^\x07\x1b]{0,255}\x1b?)?)?$/;

const BENIGN_ZERO_RE =
  /\b(?:0\s+(?:errors?|failures?|warnings?)|no\s+(?:errors?|warnings?)|(?:errors?|failed|failures?|warnings?)\s*[:=]\s*0)\b/i;
const ERROR_TOKEN_RE =
  /\b(?:ERROR|FATAL|PANIC|CRITICAL|SEVERE|ERR!|FAIL(?:ED)?|EXCEPTION|TRACEBACK|OOMKilled|CrashLoopBackOff|ImagePullBackOff|ErrImagePull|EACCES|ENOENT|ECONNREFUSED|ECONNRESET|ETIMEDOUT|EADDRINUSE|EPERM|EISDIR|ENOTDIR|ENOSPC|EPIPE)\b/;
const ERROR_PHRASE_RE =
  /(?:\b(?:error|fatal|panic|critical|traceback|exception)\s*[:!\[]|command not found|permission denied|no such file or directory|cannot access|cannot open|operation not permitted|segmentation fault|connection refused|connection timed out|name or service not known|syntax error|exited with (?:code|status)\s+[1-9]|failed to\b|unable to\b|access denied|not authorized|unauthorized|forbidden)/i;
const WARN_TOKEN_RE = /\b(?:WARN|WARNING|DEPRECATED)\b/;
const WARN_PHRASE_RE = /\b(?:warn|warning|deprecated)\s*[:!\[]/i;

const TRAILING_PROMPT_RE =
  /^(?:\([^()]{1,64}\)\s+)?(?:\[?[\w.-]+@[\w.-]+[:\s][^\n]{0,256}[$#%❯➜>] ?|PS [A-Za-z]:\\[^\n]{0,256}> ?)$/;

export function stripAnsi(text: string): string {
  let out = text.includes("\x1b") ? text.replace(ANSI_RE, "") : text;
  if (out.includes("\r")) out = out.replace(/\r\n/g, "\n").replace(/\r/g, "");
  return out;
}

export function classifyErrorLine(line: string): OutputLineSeverity {
  const trimmed = line.trim();
  if (!trimmed || BENIGN_ZERO_RE.test(trimmed)) return null;
  if (ERROR_TOKEN_RE.test(trimmed) || ERROR_PHRASE_RE.test(trimmed)) return "error";
  if (WARN_TOKEN_RE.test(trimmed) || WARN_PHRASE_RE.test(trimmed)) return "warn";
  return null;
}

export function isErrorBlock(block: CommandBlock): boolean {
  return (
    block.status === "error" ||
    (block.exitCode !== undefined && block.exitCode !== 0) ||
    (block.errorLineCount ?? 0) > 0
  );
}

export function formatDuration(durationMs?: number): string | null {
  if (durationMs === undefined || !Number.isFinite(durationMs) || durationMs < 0) return null;
  if (durationMs < 1000) return `${Math.round(durationMs)}ms`;
  const secs = durationMs / 1000;
  if (secs < 60) return `${secs.toFixed(secs < 10 ? 1 : 0)}s`;
  const mins = Math.floor(secs / 60);
  const remSecs = Math.round(secs % 60);
  return remSecs > 0 ? `${mins}m ${remSecs}s` : `${mins}m`;
}

function decodeOsc7Path(data: string): string | null {
  if (!data || data.length > 16384) return null;
  const match = data.match(/^file:\/\/[^/?#@:\s]*(\/[^?#]*)$/u);
  if (!match) return null;
  try {
    const decoded = decodeURIComponent(match[1]);
    return /[\x00-\x1f\x7f-\x9f]/u.test(decoded) ? null : decoded;
  } catch {
    return null;
  }
}

function countErrorLines(text: string): number {
  if (!text) return 0;
  let count = 0;
  for (const line of text.split("\n")) {
    if (classifyErrorLine(line) === "error") count++;
  }
  return count;
}

function stripTrailingPromptHeuristic(output: string): string {
  if (!output) return output;
  const lines = output.split("\n");
  while (lines.length > 0 && lines[lines.length - 1] === "") lines.pop();
  if (lines.length > 0 && TRAILING_PROMPT_RE.test(lines[lines.length - 1].trimEnd())) {
    lines.pop();
  }
  return lines.join("\n");
}

function toPublicBlock(b: InternalBlock): CommandBlock {
  return {
    id: b.id,
    command: b.command,
    output: b.output,
    startedAt: b.startedAt,
    startedAtMs: b.startedAtMs,
    endedAt: b.endedAt,
    durationMs: b.durationMs,
    exitCode: b.exitCode,
    status: b.status,
    cwd: b.cwd,
    truncated: b.truncated,
    errorLineCount: b.status === "running" ? countErrorLines(b.output) : b.errorLineCount,
    oscDriven: b.oscDriven,
  };
}

export class CommandBlockTracker {
  private blocks: InternalBlock[] = [];
  private inputBuf = "";
  private listeners = new Set<() => void>();
  private outputTimer: ReturnType<typeof setTimeout> | undefined;
  private oscSeen = false;
  private phase: "idle" | "prompt" | "input" | "running" = "idle";
  private currentCwd: string | null = null;
  private lastSubmittedCommand: string | null = null;
  private oscTail = "";
  private lastFinalizedId: string | null = null;
  private throttledTailChunks: Uint8Array[] = [];
  private throttledTailBytes = 0;

  subscribe(fn: () => void): () => void {
    this.listeners.add(fn);
    return () => this.listeners.delete(fn);
  }

  private emit() {
    for (const fn of this.listeners) fn();
  }

  private scheduleOutputEmit() {
    if (this.outputTimer !== undefined) return;
    this.outputTimer = setTimeout(() => {
      this.outputTimer = undefined;
      this.emit();
    }, 150);
  }

  dispose() {
    if (this.outputTimer !== undefined) {
      clearTimeout(this.outputTimer);
      this.outputTimer = undefined;
    }
    this.listeners.clear();
  }

  list(): CommandBlock[] {
    return this.blocks.map(toPublicBlock);
  }

  /** Record current working directory from OSC 7 or shell directory tracker. */
  onOsc7(cwd: string | null) {
    if (cwd) this.currentCwd = cwd;
  }

  /** Enrich missing cwd or placeholder command metadata without driving OSC 133 state transitions. */
  enrichPromptMeta(meta: Osc133Meta) {
    if (meta.cwd && !this.currentCwd) this.currentCwd = meta.cwd;
    const head = this.blocks[0];
    if (!head || head.status !== "running") return;
    let changed = false;
    const trimmed = meta.command?.trim() ?? "";
    if (trimmed && !trimmed.startsWith("#") && (!head.command || head.command === "(command)")) {
      head.command = trimmed;
      changed = true;
    }
    if (meta.cwd && !head.cwd) {
      head.cwd = meta.cwd;
      changed = true;
    }
    if (changed) this.emit();
  }

  /** Reset transient stream/transport parser state across PTY reconnects without losing completed blocks. */
  resetTransport() {
    if (this.outputTimer !== undefined) {
      clearTimeout(this.outputTimer);
      this.outputTimer = undefined;
    }
    this.oscTail = "";
    this.inputBuf = "";
    this.lastSubmittedCommand = null;
    this.phase = "idle";
    this.oscSeen = false;
    const head = this.blocks[0];
    if (head && head.status === "running") {
      this.finalizeBlock(head, undefined, !!head._oscStarted);
    }
  }

  /** Record the exact submitted command resolved from xterm prompt line (e.g. history / Tab completion). */
  noteSubmittedCommand(command: string | null | undefined, cwd?: string | null) {
    if (cwd) this.currentCwd = cwd;
    const trimmed = command?.trim() ?? "";
    if (!trimmed || trimmed.startsWith("#")) return;
    this.lastSubmittedCommand = trimmed;
    const head = this.blocks[0];
    if (head && head.status === "running" && Date.now() - (head.startedAtMs ?? 0) < 1500) {
      if (head.command !== trimmed) {
        head.command = trimmed;
        if (this.currentCwd && !head.cwd) head.cwd = this.currentCwd;
        this.emit();
      }
      return;
    }
    // User executed a command via Up-Arrow/history without typing printable chars into inputBuf.
    this.startBlock(trimmed, false);
  }

  private clearThrottledTail() {
    this.throttledTailChunks = [];
    this.throttledTailBytes = 0;
  }

  /** Retain only the newest bounded raw byte tail when high-throughput sampling skips immediate decode. */
  noteThrottledBytes(bytes: Uint8Array) {
    if (!bytes.length || !this.hasRunningBlock()) return;
    if (bytes.length >= MAX_THROTTLED_TAIL_BYTES) {
      const slice = bytes.slice(bytes.length - MAX_THROTTLED_TAIL_BYTES);
      this.throttledTailChunks = [slice];
      this.throttledTailBytes = slice.length;
      return;
    }
    this.throttledTailChunks.push(bytes);
    this.throttledTailBytes += bytes.length;
    while (this.throttledTailBytes > MAX_THROTTLED_TAIL_BYTES && this.throttledTailChunks.length > 1) {
      const dropped = this.throttledTailChunks.shift()!;
      this.throttledTailBytes -= dropped.length;
    }
  }

  /** Decode and append any buffered trailing raw bytes before sampling, OSC boundaries, or finalization. */
  flushThrottledTail() {
    if (this.throttledTailChunks.length === 0) return;
    const chunks = this.throttledTailChunks;
    const total = this.throttledTailBytes;
    this.clearThrottledTail();
    const merged = new Uint8Array(total);
    let offset = 0;
    for (const chunk of chunks) {
      merged.set(chunk, offset);
      offset += chunk.length;
    }
    const decoded = new TextDecoder("utf-8", { fatal: false }).decode(merged);
    if (decoded) {
      this.appendOutputSegment(decoded);
    }
  }

  /** Whether a command block is actively running and could accumulate output. */
  hasRunningBlock(): boolean {
    const head = this.blocks[0];
    if (!head || head.status !== "running") return false;
    if (this.oscSeen && this.phase !== "running") return false;
    return true;
  }

  private startBlock(command: string, oscStarted: boolean, cwd?: string | null) {
    if (cwd) this.currentCwd = cwd;
    // In fallback mode (no OSC 133), finalize any previous still-running block cleanly.
    const prev = this.blocks[0];
    if (prev && prev.status === "running") {
      this.finalizeBlock(prev, undefined, false);
    }
    this.clearThrottledTail();
    const now = Date.now();
    const block: InternalBlock = {
      id: crypto.randomUUID(),
      command,
      output: "",
      startedAt: new Date(now).toISOString(),
      startedAtMs: now,
      status: "running",
      cwd: this.currentCwd ?? undefined,
      errorLineCount: 0,
      oscDriven: oscStarted || this.oscSeen,
      _oscStarted: oscStarted,
      _expectEchoStrip: !oscStarted,
      _echoBuf: "",
    };
    this.blocks = [block, ...this.blocks].slice(0, MAX_BLOCKS);
    this.phase = "running";
    this.emit();
  }

  private finalizeBlock(block: InternalBlock, exitCode?: number, fromOsc = true) {
    if (this.blocks[0]?.id === block.id) {
      this.flushThrottledTail();
    }
    const now = Date.now();
    if (!fromOsc) {
      block.output = stripTrailingPromptHeuristic(block.output);
    } else if (block.output.endsWith("\n")) {
      block.output = block.output.slice(0, -1);
    }
    block.errorLineCount = countErrorLines(block.output);
    if (exitCode !== undefined && Number.isInteger(exitCode) && exitCode >= 0 && exitCode <= 255) {
      block.exitCode = exitCode;
      block.status = exitCode === 0 ? "success" : "error";
    } else {
      block.status = (block.errorLineCount ?? 0) > 0 ? "error" : "success";
    }
    block.endedAt = new Date(now).toISOString();
    block.durationMs = Math.max(0, now - (block.startedAtMs ?? now));
    if (fromOsc) block.oscDriven = true;
    block._expectEchoStrip = false;
    block._echoBuf = undefined;
    this.lastFinalizedId = block.id;
    this.emit();
  }

  /** Feed OSC 133 shell integration lifecycle markers (133;A/B/C/D;<exitCode>). */
  onOsc133(event: Osc133Event, exitCode?: number, meta?: Osc133Meta) {
    this.oscSeen = true;
    if (meta?.cwd) this.currentCwd = meta.cwd;
    const head = this.blocks[0];

    if (event === "A") {
      if (head && head.status === "running") {
        this.finalizeBlock(head, undefined, true);
      }
      this.phase = "prompt";
      return;
    }

    if (event === "B") {
      this.phase = "input";
      return;
    }

    if (event === "C") {
      const resolvedCmd = meta?.command?.trim() || this.lastSubmittedCommand?.trim() || "";
      if (head && head.status === "running") {
        if (!head._oscStarted) {
          // Transition the block opened on Enter into exact OSC 133;C pure-output capture.
          this.clearThrottledTail();
          head._oscStarted = true;
          head.oscDriven = true;
          head._expectEchoStrip = false;
          head._echoBuf = undefined;
          head.output = "";
          head.truncated = false;
          head.errorLineCount = 0;
          head.startedAtMs = Date.now();
          if (resolvedCmd && !resolvedCmd.startsWith("#")) head.command = resolvedCmd;
          if (this.currentCwd) head.cwd = this.currentCwd;
          this.phase = "running";
          this.emit();
        } else {
          // Duplicate C callback (e.g. xterm parser firing after inline stream parse):
          // only enrich command/cwd metadata without wiping captured output.
          let changed = false;
          if (
            resolvedCmd &&
            !resolvedCmd.startsWith("#") &&
            (!head.command || head.command === "(command)")
          ) {
            head.command = resolvedCmd;
            changed = true;
          }
          if (this.currentCwd && !head.cwd) {
            head.cwd = this.currentCwd;
            changed = true;
          }
          if (changed) this.emit();
        }
        return;
      }
      if (resolvedCmd && !resolvedCmd.startsWith("#")) {
        this.lastSubmittedCommand = null;
        this.startBlock(resolvedCmd, true, meta?.cwd);
      } else {
        this.phase = "running";
      }
      return;
    }

    if (event === "D") {
      if (head && head.status === "running") {
        this.finalizeBlock(head, exitCode, true);
      } else if (
        head &&
        head.id === this.lastFinalizedId &&
        head.exitCode === undefined &&
        exitCode !== undefined &&
        Number.isInteger(exitCode) &&
        exitCode >= 0 &&
        exitCode <= 255
      ) {
        head.exitCode = exitCode;
        head.status = exitCode === 0 ? "success" : "error";
        this.emit();
      }
      this.phase = "idle";
      this.lastSubmittedCommand = null;
    }
  }

  /** Feed raw user keystrokes from xterm onData. */
  onInput(raw: string) {
    const cleaned = raw.includes("\x1b") ? raw.replace(INPUT_ESC_RE, "") : raw;
    for (const ch of cleaned) {
      if (ch === "\r" || ch === "\n") {
        const cmd = this.inputBuf.trim();
        this.inputBuf = "";
        if (cmd && !cmd.startsWith("#")) {
          this.lastSubmittedCommand = cmd;
          this.startBlock(cmd, false);
        }
      } else if (ch === "\x7f" || ch === "\b") {
        this.inputBuf = this.inputBuf.slice(0, -1);
      } else if (ch === "\x03" || ch === "\x15") {
        this.inputBuf = "";
      } else if (ch >= " ") {
        if (this.inputBuf.length < 1024) this.inputBuf += ch;
      }
    }
  }

  private lastTruncatedSampleAt = 0;

  /** Whether a running command block or partial OSC tail requires decoded PTY output. */
  isTrackingOutput(): boolean {
    if (this.oscTail.length > 0) return true;
    const head = this.blocks[0];
    if (!head || head.status !== "running") return false;
    if (this.oscSeen && this.phase !== "running") return false;
    // Once a command's captured excerpt is already full/truncated during a high-throughput flood,
    // sample only once per 250ms instead of UTF-8 decoding and regex-stripping every 4–8 KiB chunk.
    if (head.truncated) {
      const now = Date.now();
      if (now - this.lastTruncatedSampleAt < 250) return false;
      this.lastTruncatedSampleAt = now;
    }
    return true;
  }

  private appendOutputSegment(raw: string) {
    if (!raw) return;
    if (this.oscSeen && this.phase !== "running") return;
    const head = this.blocks[0];
    if (!head || head.status !== "running") return;

    // When output is already truncated, only keep the newest tail slice (avoid stripping middle megabytes).
    if (head.truncated && raw.length > MAX_OUTPUT_CHARS) {
      const tailClean = stripAnsi(raw.slice(-MAX_OUTPUT_CHARS));
      if (!tailClean) return;
      head.output = outputExcerpt(head.output + tailClean, MAX_OUTPUT_CHARS);
      this.scheduleOutputEmit();
      return;
    }

    // Bound ANSI processing for a large burst while sampling both ends of that burst.
    const window = MAX_OUTPUT_CHARS * 4;
    const truncatedInput = raw.length > 2 * window;
    let clean = truncatedInput
      ? stripAnsi(raw.slice(0, window)) + "\n…\n" + stripAnsi(raw.slice(-window))
      : stripAnsi(raw);
    if (!clean) return;

    // Separate echoed command text from pure output when OSC 133;C has not framed stdout.
    if (head._expectEchoStrip && !truncatedInput) {
      const candidate = (head._echoBuf ?? "") + clean;
      const nlIdx = candidate.indexOf("\n");
      if (nlIdx === -1) {
        if (candidate.length <= head.command.length + 128) {
          head._echoBuf = candidate;
          if (candidate.trim() === head.command) return;
          // Might still be partial output on a single-line command without newline;
          // fall through if it cannot match the echoed command prefix.
          if (head.command.startsWith(candidate.trim())) return;
        }
        head._expectEchoStrip = false;
        head._echoBuf = undefined;
        clean = candidate;
      } else {
        const firstLine = candidate.slice(0, nlIdx).trim();
        const rest = candidate.slice(nlIdx + 1);
        head._expectEchoStrip = false;
        head._echoBuf = undefined;
        const looksLikeEcho =
          firstLine === head.command ||
          (firstLine.endsWith(head.command) &&
            /[$#%❯➜>]\s*$/.test(firstLine.slice(0, firstLine.length - head.command.length)));
        clean = looksLikeEcho ? rest : candidate;
        if (!clean) return;
      }
    }

    const combined = head.output + clean;
    if (combined.length > MAX_OUTPUT_CHARS) {
      head.output = outputExcerpt(combined, MAX_OUTPUT_CHARS);
      head.truncated = true;
    } else {
      head.output = combined;
      if (truncatedInput) head.truncated = true;
    }
    this.scheduleOutputEmit();
  }

  /** Feed decoded PTY output text (parses inline OSC 133/7 boundaries in stream order). */
  onOutput(raw: string) {
    if (!raw) return;
    if (this.throttledTailChunks.length > 0) {
      this.flushThrottledTail();
    }
    // Fast path for large plain/ANSI bursts with no OSC 133/7 markers and no pending OSC tail.
    if (!this.oscTail && !raw.includes("\x1b]")) {
      this.appendOutputSegment(raw);
      return;
    }

    let text = this.oscTail ? this.oscTail + raw : raw;
    this.oscTail = "";

    // Hold a trailing partial OSC sequence across chunk boundaries.
    const tailMatch = text.match(INCOMPLETE_OSC_TAIL_RE);
    if (tailMatch && tailMatch[0].length > 0 && tailMatch[0].length <= 256) {
      // Only buffer if it could plausibly be an OSC 133 or OSC 7 prefix.
      const tail = tailMatch[0];
      if (tail === "\x1b" || tail === "\x1b]" || tail.startsWith("\x1b]1") || tail.startsWith("\x1b]7")) {
        this.oscTail = tail;
        text = text.slice(0, text.length - tail.length);
      }
    }

    INLINE_OSC_RE.lastIndex = 0;
    let lastIndex = 0;
    for (let match = INLINE_OSC_RE.exec(text); match !== null; match = INLINE_OSC_RE.exec(text)) {
      if (match.index > lastIndex) {
        this.appendOutputSegment(text.slice(lastIndex, match.index));
      }
      const osc133Event = match[1] as Osc133Event | undefined;
      const osc133Params = match[2];
      const osc7Data = match[3];
      if (osc133Event) {
        let parsedCode: number | undefined;
        if (osc133Event === "D" && osc133Params !== undefined) {
          const firstParam = osc133Params.split(";", 1)[0];
          if (/^\d{1,3}$/.test(firstParam)) {
            const n = Number(firstParam);
            if (n >= 0 && n <= 255) parsedCode = n;
          }
        }
        this.onOsc133(osc133Event, parsedCode);
      } else if (osc7Data !== undefined) {
        const path = decodeOsc7Path(osc7Data);
        if (path) this.onOsc7(path);
      }
      lastIndex = INLINE_OSC_RE.lastIndex;
    }

    if (lastIndex < text.length) {
      this.appendOutputSegment(text.slice(lastIndex));
    }
  }

  clear() {
    this.clearThrottledTail();
    this.blocks = [];
    this.lastFinalizedId = null;
    this.emit();
  }
}
