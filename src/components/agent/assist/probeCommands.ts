import type { RemoteAssistApproveMode } from "../../../lib/types";
export type ProbeTargetOs = "linux" | "macos" | "windows";
export type ProbeNodeRole = "node" | "app" | "db" | "cache" | "gateway" | "k8s" | "bastion";

export interface ProbeJoinCommandOptions {
  os: ProbeTargetOs;
  code: string;
  relayUrl: string;
  approveMode: RemoteAssistApproveMode;
  ttlSecs: number;
  allowLogDirs?: string;
  enableDocker?: boolean;
  enableKube?: boolean;
  allowInsecureWs?: boolean;
  trustKey?: string;
  role?: string;
  label?: string;
  dbEnvVar?: string;
  sshTargets?: string;
  enableDesktop?: boolean;
}

const RELAY_URL_STORAGE_KEY = "conch.remoteAssist.relayUrl";
const CONTROL_CHAR_RE = /[\x00-\x1f\x7f]/;
const SAFE_BARE_ARG_RE = /^[A-Za-z0-9_./:@%+=,-]+$/;

export function formatTtlFlag(ttlSecs: number): string {
  if (ttlSecs === 1800) return "30m";
  if (ttlSecs === 3600) return "60m";
  if (ttlSecs === 7200) return "2h";
  if (ttlSecs >= 3600 && ttlSecs % 3600 === 0) return `${ttlSecs / 3600}h`;
  if (ttlSecs >= 60 && ttlSecs % 60 === 0) return `${ttlSecs / 60}m`;
  return `${Math.max(60, Math.round(ttlSecs))}s`;
}

export function isNonLocalInsecureWs(relayUrl: string): boolean {
  const trimmed = relayUrl.trim();
  if (!/^ws:\/\//i.test(trimmed)) return false;
  try {
    const parsed = new URL(trimmed);
    const host = parsed.hostname.toLowerCase();
    return host !== "localhost" && host !== "127.0.0.1" && host !== "::1" && host !== "[::1]";
  } catch {
    return true;
  }
}

export function isLoopbackRelayUrl(relayUrl: string | null | undefined): boolean {
  const trimmed = (relayUrl ?? "").trim();
  if (!trimmed) return false;
  try {
    const parsed = new URL(trimmed);
    const host = parsed.hostname.toLowerCase();
    return host === "localhost" || host === "127.0.0.1" || host === "::1" || host === "[::1]";
  } catch {
    return false;
  }
}

export function isSavedExternalRelayUrl(relayUrl: string | null | undefined): boolean {
  const trimmed = (relayUrl ?? "").trim();
  if (!/^wss?:\/\//i.test(trimmed)) return false;
  return !isLoopbackRelayUrl(trimmed);
}

export function quoteShellPath(value: string, os: ProbeTargetOs): string {
  if (os === "windows") {
    return `"${value.replace(/["`]/g, (ch) => (ch === '"' ? '\\"' : ""))}"`;
  }
  return `'${value.replace(/'/g, "'\\''")}'`;
}

export function formatShellArg(value: string, os: ProbeTargetOs): string {
  if (SAFE_BARE_ARG_RE.test(value)) return value;
  return quoteShellPath(value, os);
}

/**
 * Pure CLI command builder for `conch-probe join ...`.
 * Sanitizes control characters and shell-quotes paths & arguments safely per target OS.
 */
export function buildProbeJoinCommand(opts: ProbeJoinCommandOptions): string {
  const binary = opts.os === "windows" ? ".\\conch-probe.exe" : "./conch-probe";
  const cleanCode = opts.code.trim().replace(CONTROL_CHAR_RE, "");
  const cleanRelay = opts.relayUrl.trim().replace(CONTROL_CHAR_RE, "");
  const parts: string[] = [
    binary,
    "join",
    formatShellArg(cleanCode || "XXXX-XXXX", opts.os),
    "--relay",
    formatShellArg(cleanRelay || "wss://relay.example.com:8787", opts.os),
  ];
  if (opts.approveMode !== "readonly-auto") parts.push("--approve", opts.approveMode);
  if (opts.ttlSecs !== 1800) parts.push("--ttl", formatTtlFlag(opts.ttlSecs));

  if (opts.trustKey) {
    const cleanKey = opts.trustKey.trim();
    if (cleanKey && !CONTROL_CHAR_RE.test(cleanKey)) {
      parts.push("--trust-key", formatShellArg(cleanKey, opts.os));
    }
  }

  if (opts.role) {
    const cleanRole = opts.role.trim();
    if (cleanRole && cleanRole !== "node" && !CONTROL_CHAR_RE.test(cleanRole)) {
      parts.push("--role", formatShellArg(cleanRole, opts.os));
    }
  }

  if (opts.label) {
    const cleanLabel = opts.label.trim();
    if (cleanLabel && !CONTROL_CHAR_RE.test(cleanLabel)) {
      parts.push("--label", formatShellArg(cleanLabel, opts.os));
    }
  }

  if (opts.allowLogDirs) {
    const dirs = opts.allowLogDirs.split(/[,\r\n]+/);
    for (const rawDir of dirs) {
      const dir = rawDir.trim();
      if (!dir || CONTROL_CHAR_RE.test(dir)) continue;
      parts.push("--allow-log", quoteShellPath(dir, opts.os));
    }
  }

  if (opts.dbEnvVar) {
    const specs = opts.dbEnvVar.split(/[,\r\n]+/);
    for (const rawSpec of specs) {
      const spec = rawSpec.trim();
      if (!spec || CONTROL_CHAR_RE.test(spec)) continue;
      parts.push("--db-env", formatShellArg(spec, opts.os));
    }
  }

  if (opts.enableDesktop) parts.push("--desktop");
  if (opts.enableDocker) {
    parts.push("--docker");
  }
  if (opts.enableKube) {
    parts.push("--kube");
  }
  if (opts.sshTargets) {
    const cleanTargets = opts.sshTargets
      .split(/[,\r\n]+/)
      .map((s) => s.trim())
      .filter((s) => s.length > 0 && !CONTROL_CHAR_RE.test(s))
      .join(",");
    if (cleanTargets) {
      parts.push("--ssh-targets", formatShellArg(cleanTargets, opts.os));
    }
  }
  if (opts.allowInsecureWs && cleanRelay.toLowerCase().startsWith("ws://")) {
    parts.push("--allow-insecure-ws");
  }

  return parts.join(" ");
}

export function readSavedRelayUrl(): string {
  try {
    return window.localStorage.getItem(RELAY_URL_STORAGE_KEY) ?? "";
  } catch {
    return "";
  }
}

export function saveRelayUrl(url: string): void {
  try {
    if (url.trim()) {
      window.localStorage.setItem(RELAY_URL_STORAGE_KEY, url.trim());
    }
  } catch {
    /* ignore storage errors */
  }
}

export function formatRemaining(expiresAtMs: number | null, nowMs: number): string | null {
  if (!expiresAtMs) return null;
  const secs = Math.max(0, Math.floor((expiresAtMs - nowMs) / 1000));
  const mins = Math.floor(secs / 60);
  const remSecs = secs % 60;
  return `${String(mins).padStart(2, "0")}:${String(remSecs).padStart(2, "0")}`;
}
