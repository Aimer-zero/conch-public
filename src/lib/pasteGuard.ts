import { hostSetEnv } from "./mcpV2Ipc";

export interface PasteAssessment {
  needsConfirm: boolean;
  dangerous: boolean;
  lineCount: number;
  reasons: string[];
}

const DANGEROUS_PATTERNS: { pattern: RegExp; label: string }[] = [
  { pattern: /\brm\s+-[a-zA-Z]*[rf][a-zA-Z]*\b/, label: "rm 递归/强制删除" },
  { pattern: /\bmkfs(?:\.[a-z0-9]+)?\b/, label: "mkfs 格式化磁盘" },
  { pattern: /\bdd\s+if=/, label: "dd 底层写入" },
  { pattern: /\b(?:shutdown|reboot|poweroff|halt|init\s+0)\b/, label: "关机/重启指令" },
  { pattern: /\b(?:DROP\s+(?:DATABASE|TABLE|SCHEMA)|TRUNCATE\s+TABLE)\b/i, label: "高危 SQL 删除" },
  { pattern: /\bkubectl\s+delete\b/, label: "kubectl delete 删除资源" },
  { pattern: /\bdocker\s+system\s+prune\s+-a\b/, label: "docker 全量清理" },
  { pattern: /\bchmod\s+-R\s+777\s+\//, label: "根目录权限修改" },
];

export function assessPaste(text: string): PasteAssessment {
  if (!text) return { needsConfirm: false, dangerous: false, lineCount: 0, reasons: [] };
  const normalized = text.replace(/\r\n/g, "\n").replace(/\r/g, "\n");
  const lines = normalized.split("\n");
  const nonEmptyLines = lines.filter((l) => l.trim().length > 0);
  const lineCount = Math.max(nonEmptyLines.length, lines.length);
  const reasons: string[] = [];
  let dangerous = false;

  for (const { pattern, label } of DANGEROUS_PATTERNS) {
    if (pattern.test(normalized)) {
      dangerous = true;
      reasons.push(`命中高危命令：${label}`);
    }
  }

  const hasNewline = normalized.includes("\n");
  if (nonEmptyLines.length >= 2) {
    reasons.push(`包含 ${nonEmptyLines.length} 行命令，直接粘贴将逐行执行`);
  } else if (hasNewline && dangerous) {
    reasons.push("末尾含换行符，粘贴后会立即执行");
  }

  return {
    needsConfirm: dangerous || nonEmptyLines.length >= 2,
    dangerous,
    lineCount,
    reasons,
  };
}

export type HostEnv = "prod" | "staging" | "dev" | "";

const HOST_ENV_KEY = "conch.host.env.v1";
export const HOST_ENV_EVENT = "conch-host-env-changed";

export const HOST_ENV_META: Record<
  Exclude<HostEnv, "">,
  { label: string; title: string; badgeClass: string; barClass: string }
> = {
  prod: {
    label: "PROD",
    title: "生产环境",
    badgeClass: "bg-danger/20 text-danger border border-danger/40",
    barClass: "bg-danger",
  },
  staging: {
    label: "STG",
    title: "预发环境",
    badgeClass: "bg-warn/20 text-warn border border-warn/40",
    barClass: "bg-warn",
  },
  dev: {
    label: "DEV",
    title: "开发环境",
    badgeClass: "bg-white/[0.08] text-neutral-200 border border-white/15",
    barClass: "bg-neutral-400",
  },
};

let cachedEnvRaw: string | null | undefined;
let cachedEnvMap: Record<string, HostEnv> = {};

function readMap(): Record<string, HostEnv> {
  try {
    const raw = localStorage.getItem(HOST_ENV_KEY);
    if (raw === cachedEnvRaw) return cachedEnvMap;
    if (!raw) {
      cachedEnvRaw = raw;
      cachedEnvMap = {};
      return cachedEnvMap;
    }
    const parsed = JSON.parse(raw);
    cachedEnvRaw = raw;
    cachedEnvMap = parsed && typeof parsed === "object" ? parsed : {};
    return cachedEnvMap;
  } catch {
    return {};
  }
}

/**
 * Only return the environment explicitly maintained by the user for this host.
 * Never auto-guess from alias/group names to avoid misleading PROD/DEV badges.
 */
export function getHostEnv(hostId: number | undefined): HostEnv {
  if (hostId === undefined) return "";
  const map = readMap();
  const val = map[String(hostId)];
  return val === "prod" || val === "staging" || val === "dev" ? val : "";
}

function isValidHostEnv(val: unknown): val is HostEnv {
  return val === "prod" || val === "staging" || val === "dev" || val === "";
}

function persistHostEnvSilently(hostId: number, env: HostEnv): void {
  if (!Number.isInteger(hostId) || hostId <= 0) return;
  try {
    void Promise.resolve(hostSetEnv(hostId, env)).catch(() => {});
  } catch {
    // 浏览器预览时没有桌面运行时，保留本地环境选择。
  }
}

export function setHostEnv(hostId: number, env: HostEnv): void {
  const map = { ...readMap() };
  map[String(hostId)] = env;
  try {
    const serialized = JSON.stringify(map);
    localStorage.setItem(HOST_ENV_KEY, serialized);
    cachedEnvRaw = serialized;
    cachedEnvMap = map;
  } catch {
    cachedEnvRaw = undefined;
    /* ignore */
  }
  window.dispatchEvent(new Event(HOST_ENV_EVENT));
  persistHostEnvSilently(hostId, env);
}

/**
 * Reconcile persisted SQLite `hosts.env` with localStorage cache:
 * - Hydrates localStorage from SQLite when SQLite has an explicit env tag.
 * - One-time migrates pre-v1.7 localStorage env tags up to SQLite when DB is empty.
 */
export function syncHostEnvs(hosts: readonly { id: number; env?: HostEnv }[]): void {
  if (!hosts.length) return;
  const map = { ...readMap() };
  let changed = false;
  for (const h of hosts) {
    const key = String(h.id);
    const dbEnv: HostEnv = isValidHostEnv(h.env) ? h.env : "";
    const localEnv: HostEnv = isValidHostEnv(map[key]) ? map[key] : "";
    if (dbEnv && dbEnv !== localEnv) {
      map[key] = dbEnv;
      changed = true;
    } else if (!dbEnv && localEnv) {
      persistHostEnvSilently(h.id, localEnv);
    }
  }
  if (changed) {
    try {
      const serialized = JSON.stringify(map);
      localStorage.setItem(HOST_ENV_KEY, serialized);
      cachedEnvRaw = serialized;
      cachedEnvMap = map;
    } catch {
      cachedEnvRaw = undefined;
      /* ignore */
    }
    window.dispatchEvent(new Event(HOST_ENV_EVENT));
  }
}

export function nextHostEnv(current: HostEnv): HostEnv {
  const order: HostEnv[] = ["", "prod", "staging", "dev"];
  return order[(order.indexOf(current) + 1) % order.length];
}
