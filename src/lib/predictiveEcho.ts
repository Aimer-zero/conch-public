export type LocalEchoMode = "auto" | "always" | "off";

export interface PredictiveEchoState {
  pending: string;
  active: boolean;
  rttMs: number | null;
}

export interface PredictiveEchoInputContext {
  enabled: boolean;
  mode: LocalEchoMode;
  isAlternateBuffer: boolean;
  currentLine: string;
  now?: number;
}

interface PendingChar {
  ch: string;
  sentAt: number;
}

const PASSWORD_PROMPT_RE =
  /(?:password|passphrase|passcode|\bpin\b|\botp\b|verification\s*code|\b2fa\b|\bsecret\b|\bsudo\b)[^:\r\n]{0,96}[:：]\s*$/i;
const ANSI_ESCAPE_RE = /\x1b(?:\][^\x07\x1b]*(?:\x07|\x1b\\)|\[[0-?]*[ -/]*[@-~]|[@-Z\\-_])/g;
const AUTO_ENABLE_RTT_MS = 80;
const AUTO_DISABLE_RTT_MS = 45;
const STALL_ACTIVATION_MS = 75;
const MAX_PENDING_CHARS = 64;

export function isSensitiveEchoPrompt(line: string): boolean {
  const trimmed = line.trim();
  if (!trimmed) return false;
  return PASSWORD_PROMPT_RE.test(trimmed);
}

/**
 * Adaptive predictive local echo state machine for standard SSH sessions.
 *
 * Renders predicted characters in a non-invasive ghost overlay (never mutating xterm's
 * VT100 stream), auto-activates on weak links (RTT >= 80ms or echo stall >= 75ms),
 * and strictly suppresses prediction on alternate-screen TUIs and password/OTP prompts.
 */
export class PredictiveEchoEngine {
  private queue: PendingChar[] = [];
  private ewmaRttMs: number | null = null;
  private autoEngaged = false;
  private suppressedUntilNewline = false;

  getState(mode: LocalEchoMode = "auto", now = Date.now()): PredictiveEchoState {
    const pending = this.queue.map((item) => item.ch).join("");
    const stalled = this.queue.length > 0 && now - this.queue[0].sentAt >= STALL_ACTIVATION_MS;
    const active =
      pending.length > 0 &&
      !this.suppressedUntilNewline &&
      (mode === "always" || (mode === "auto" && (this.autoEngaged || stalled)));
    return {
      pending: active ? pending : "",
      active,
      rttMs: this.ewmaRttMs !== null ? Math.round(this.ewmaRttMs) : null,
    };
  }

  hasPending(): boolean {
    return this.queue.length > 0;
  }

  needsOutput(): boolean {
    return this.queue.length > 0 || this.suppressedUntilNewline;
  }

  onInput(data: string, ctx: PredictiveEchoInputContext): PredictiveEchoState {
    const now = ctx.now ?? Date.now();
    if (!ctx.enabled || ctx.mode === "off" || ctx.isAlternateBuffer) {
      this.queue = [];
      return this.getState(ctx.mode, now);
    }

    if (data.includes("\r") || data.includes("\n")) {
      this.queue = [];
      this.suppressedUntilNewline = false;
      return this.getState(ctx.mode, now);
    }

    if (this.suppressedUntilNewline || isSensitiveEchoPrompt(ctx.currentLine)) {
      this.queue = [];
      this.suppressedUntilNewline = true;
      return this.getState(ctx.mode, now);
    }

    // Backspace: pop most recent predicted character.
    if (data === "\x7f" || data === "\b") {
      if (this.queue.length > 0) {
        this.queue.pop();
      }
      return this.getState(ctx.mode, now);
    }

    // Any control byte, escape sequence, or multi-char paste clears predictions immediately.
    if (data.length === 0 || data.length > 8) {
      this.queue = [];
      return this.getState(ctx.mode, now);
    }
    for (let i = 0; i < data.length; i++) {
      const code = data.charCodeAt(i);
      if (code < 0x20 || code === 0x7f) {
        this.queue = [];
        return this.getState(ctx.mode, now);
      }
    }

    for (const ch of data) {
      if (this.queue.length >= MAX_PENDING_CHARS) {
        this.queue.shift();
      }
      this.queue.push({ ch, sentAt: now });
    }
    return this.getState(ctx.mode, now);
  }

  onOutput(rawChunk: string, mode: LocalEchoMode = "auto", now = Date.now()): PredictiveEchoState {
    if (!rawChunk || (this.queue.length === 0 && !this.suppressedUntilNewline)) {
      return this.getState(mode, now);
    }
    const clean = rawChunk.replace(ANSI_ESCAPE_RE, "");
    if (!clean) return this.getState(mode, now);

    if (clean.includes("\r") || clean.includes("\n")) {
      this.suppressedUntilNewline = false;
    }

    if (this.queue.length === 0) {
      return this.getState(mode, now);
    }

    let matched = 0;
    for (const ch of clean) {
      if (this.queue.length === 0) break;
      if (ch === "\b" || ch === "\x7f") {
        // Remote echoed backspace erasure; drop pending queue to let terminal state lead.
        this.queue = [];
        break;
      }
      if (ch === "\r" || ch === "\n") {
        this.queue = [];
        break;
      }
      if (this.queue[0].ch === ch) {
        const confirmed = this.queue.shift()!;
        const sample = Math.max(1, now - confirmed.sentAt);
        this.ewmaRttMs = this.ewmaRttMs === null ? sample : this.ewmaRttMs * 0.7 + sample * 0.3;
        if (this.ewmaRttMs >= AUTO_ENABLE_RTT_MS) {
          this.autoEngaged = true;
        } else if (this.ewmaRttMs <= AUTO_DISABLE_RTT_MS) {
          this.autoEngaged = false;
        }
        matched++;
      } else if (matched === 0 && ch.charCodeAt(0) >= 0x20) {
        // Unexpected non-echo output (e.g. background log or shell prompt overwrite): clear predictions.
        this.queue = [];
        break;
      }
    }

    return this.getState(mode, now);
  }

  reset(): PredictiveEchoState {
    this.queue = [];
    this.ewmaRttMs = null;
    this.autoEngaged = false;
    this.suppressedUntilNewline = false;
    return { pending: "", active: false, rttMs: null };
  }
}
