// Deliberately numeric only: never store keys, commands, terminal output or host names.
export type DiagnosticKind =
  | "input-failed"
  | "input-backlog"
  | "output-backlog"
  | "ui-delay"
  | "connection-exit"
  | "reconnect-attempt"
  | "reconnect-ok"
  | "reconnect-cancelled";
export interface Diagnostic {
  at: number;
  kind: DiagnosticKind;
  value: number;
}
const key = "conch.diagnostics.v1";
const kinds: DiagnosticKind[] = [
  "input-failed",
  "input-backlog",
  "output-backlog",
  "ui-delay",
  "connection-exit",
  "reconnect-attempt",
  "reconnect-ok",
  "reconnect-cancelled",
];
let events: Diagnostic[] = [];
let loadedDirty = false;
try {
  const raw = localStorage.getItem(key);
  const data: unknown = JSON.parse(raw ?? "[]");
  if (Array.isArray(data)) {
    events = data
      .filter((e) => e && kinds.includes(e.kind) && Number.isFinite(e.at) && Number.isFinite(e.value))
      .slice(-100)
      .map((e) => ({ at: e.at, kind: e.kind, value: e.value }));
    if (raw !== null && JSON.stringify(events) !== raw) {
      loadedDirty = true;
    }
  } else if (raw !== null) {
    loadedDirty = true;
  }
} catch {
  loadedDirty = true;
  /* Diagnostics must not prevent startup. */
}
let persistTimer: ReturnType<typeof setTimeout> | undefined;
const flushDiagnostics = () => {
  if (persistTimer !== undefined) {
    clearTimeout(persistTimer);
    persistTimer = undefined;
  }
  try {
    localStorage.setItem(key, JSON.stringify(events));
  } catch {
    /* storage full/private mode */
  }
};
if (loadedDirty) {
  flushDiagnostics();
}
if (typeof window !== "undefined") {
  window.addEventListener("pagehide", flushDiagnostics);
}
export function diagnostic(kind: DiagnosticKind, value: number) {
  if (!Number.isFinite(value)) return;
  const last = events[events.length - 1];
  const now = Date.now();
  if (last?.kind === kind && now - last.at < 1000) last.value = Math.max(last.value, value);
  else events.push({ at: now, kind, value });
  events = events.slice(-100);
  if (persistTimer === undefined) {
    persistTimer = setTimeout(flushDiagnostics, 2000);
  }
}
export const readDiagnostics = () => events.map((e) => ({ ...e }));

type LatencyKind = "inputFrame" | "terminalWrite";
const startedAt = Date.now();
const timings = new Map<LatencyKind, { buckets: Uint32Array; count: number; maxMs: number }>();
// Fixed memory; the final bucket includes delays >= 1s. No input content is retained.
export function recordLatency(kind: LatencyKind, milliseconds: number) {
  if (!Number.isFinite(milliseconds) || milliseconds < 0) return;
  let timing = timings.get(kind);
  if (!timing) {
    timing = { buckets: new Uint32Array(1001), count: 0, maxMs: 0 };
    timings.set(kind, timing);
  }
  const value = Math.ceil(milliseconds);
  timing.buckets[Math.min(1000, value)]++;
  timing.count++;
  timing.maxMs = Math.max(timing.maxMs, value);
}
export function readResponsiveness() {
  const summary = (kind: LatencyKind) => {
    const timing = timings.get(kind);
    if (!timing) return { count: 0, p95Ms: 0, maxMs: 0 };
    let sum = 0;
    let p95Ms = 0;
    const target = Math.ceil(timing.count * 0.95);
    while (p95Ms < 1000) {
      sum += timing.buckets[p95Ms];
      if (sum >= target) break;
      p95Ms++;
    }
    return { count: timing.count, p95Ms, maxMs: timing.maxMs };
  };
  return { startedAt, inputFrame: summary("inputFrame"), terminalWrite: summary("terminalWrite") };
}
export function watchResponsiveness() {
  let last = performance.now();
  let visible = !document.hidden;
  let frame: number | undefined;
  const cancelFrame = () => {
    if (frame !== undefined) cancelAnimationFrame(frame);
    frame = undefined;
  };
  const visibility = () => {
    visible = !document.hidden;
    last = performance.now();
    cancelFrame();
  };
  const input = (event: KeyboardEvent) => {
    if (!visible || frame !== undefined || !event.isTrusted) return;
    const now = performance.now();
    // DOM timestamps use the performance clock; older WebKit may use epoch time.
    const at =
      event.timeStamp > performance.timeOrigin ? event.timeStamp - performance.timeOrigin : event.timeStamp;
    const began = at > 0 && at <= now ? at : now;
    frame = requestAnimationFrame(() => {
      frame = undefined;
      recordLatency("inputFrame", performance.now() - began);
    });
  };
  document.addEventListener("visibilitychange", visibility);
  document.addEventListener("keydown", input, true);
  const timer = setInterval(() => {
    const now = performance.now();
    if (visible && now - last > 3000) diagnostic("ui-delay", Math.round(now - last - 1000));
    last = now;
    // Persist aggregate numbers periodically, not synchronously for every key.
    try {
      localStorage.setItem("conch.responsiveness.v1", JSON.stringify(readResponsiveness()));
    } catch {
      /* diagnostic only */
    }
  }, 1000);
  return () => {
    clearInterval(timer);
    cancelFrame();
    document.removeEventListener("visibilitychange", visibility);
    document.removeEventListener("keydown", input, true);
  };
}
