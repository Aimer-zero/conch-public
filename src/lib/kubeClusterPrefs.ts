import type { KubeScope } from "./kube";
import type { HostEnv } from "./pasteGuard";
import { kubeClusterEnvSet } from "./mcpV2Ipc";

export interface KubeClusterPrefs {
  displayName?: string;
  defaultNamespace?: string;
  debugImage?: string;
  debugProfile?: string;
  nodeShellImage?: string;
  production?: boolean;
  env?: HostEnv;
  accentColor?: string;
  iconDataUrl?: string;
  groupName?: string;
  metricsServiceAddress?: string;
  metricsPathPrefix?: string;
}

const STORAGE_KEY = "conch.kube.clusterPrefs.v1";
const HIDDEN_STORAGE_KEY = "conch.kube.hiddenClusters.v1";
export const KUBE_CLUSTER_PREFS_EVENT = "conch-kube-cluster-prefs-changed";

export function readHiddenClusters(): string[] {
  try {
    const raw = localStorage.getItem(HIDDEN_STORAGE_KEY);
    if (!raw) return [];
    const parsed = JSON.parse(raw);
    return Array.isArray(parsed) ? parsed.filter((x): x is string => typeof x === "string") : [];
  } catch {
    return [];
  }
}

export function hideClusterKey(key: string): string[] {
  const cur = readHiddenClusters();
  const next = cur.includes(key) ? cur : [...cur, key];
  try {
    localStorage.setItem(HIDDEN_STORAGE_KEY, JSON.stringify(next));
    window.dispatchEvent(new Event(KUBE_CLUSTER_PREFS_EVENT));
  } catch {
    // Ignore storage errors.
  }
  return next;
}

export function unhideAllClusters(): void {
  try {
    localStorage.removeItem(HIDDEN_STORAGE_KEY);
    window.dispatchEvent(new Event(KUBE_CLUSTER_PREFS_EVENT));
  } catch {
    // Ignore storage errors.
  }
}

export function clusterPrefsKey(scope: Pick<KubeScope, "context" | "profile" | "connectionId">): string {
  return scope.connectionId || `${scope.profile ?? "local"}:${scope.context}`;
}

let cachedRaw: string | null | undefined;
let cachedMap: Record<string, KubeClusterPrefs> = {};

function readAll(): Record<string, KubeClusterPrefs> {
  try {
    const raw = localStorage.getItem(STORAGE_KEY);
    if (raw === cachedRaw) return cachedMap;
    cachedRaw = raw;
    if (!raw) {
      cachedMap = {};
      return cachedMap;
    }
    const parsed = JSON.parse(raw);
    cachedMap = parsed && typeof parsed === "object" ? parsed : {};
    return cachedMap;
  } catch {
    return {};
  }
}

export function readClusterPrefs(
  scope: Pick<KubeScope, "context" | "profile" | "connectionId">,
): KubeClusterPrefs {
  return readAll()[clusterPrefsKey(scope)] ?? {};
}

export function readClusterDisplayName(
  scope: Pick<KubeScope, "context" | "profile" | "connectionId">,
): string {
  const raw = readClusterPrefs(scope).displayName;
  return typeof raw === "string" ? raw.trim() : "";
}

export function saveClusterDisplayName(
  scope: Pick<KubeScope, "context" | "profile" | "connectionId">,
  name: string,
): string {
  const cleaned = name.trim().slice(0, 80);
  saveClusterPrefs(scope, { displayName: cleaned || undefined });
  return cleaned;
}

export function saveClusterPrefs(
  scope: Pick<KubeScope, "context" | "profile" | "connectionId">,
  patch: KubeClusterPrefs,
): void {
  try {
    const all = { ...readAll() };
    const key = clusterPrefsKey(scope);
    all[key] = { ...all[key], ...patch };
    const serialized = JSON.stringify(all);
    localStorage.setItem(STORAGE_KEY, serialized);
    cachedRaw = serialized;
    cachedMap = all;
    window.dispatchEvent(new Event(KUBE_CLUSTER_PREFS_EVENT));
  } catch {
    // Ignore storage quota or private-mode errors.
  }
}

export function clearClusterPrefs(scope: Pick<KubeScope, "context" | "profile" | "connectionId">): void {
  try {
    const all = { ...readAll() };
    delete all[clusterPrefsKey(scope)];
    const serialized = JSON.stringify(all);
    localStorage.setItem(STORAGE_KEY, serialized);
    cachedRaw = serialized;
    cachedMap = all;
    window.dispatchEvent(new Event(KUBE_CLUSTER_PREFS_EVENT));
  } catch {
    // Ignore storage errors.
  }
}

export function resolveClusterPrefEnv(prefs: KubeClusterPrefs | undefined): HostEnv {
  if (!prefs) return "";
  if (prefs.env === "prod" || prefs.env === "staging" || prefs.env === "dev") {
    return prefs.env;
  }
  return prefs.production ? "prod" : "";
}

export function syncClusterEnvToStore(
  scope: Pick<KubeScope, "context" | "profile" | "connectionId">,
  env: HostEnv,
): void {
  const keys = new Set<string>();
  const prefKey = clusterPrefsKey(scope);
  if (prefKey) keys.add(prefKey);
  if (scope.context) keys.add(scope.context);
  for (const key of keys) {
    try {
      void Promise.resolve(kubeClusterEnvSet(key, env)).catch(() => {});
    } catch {
      // Ignore outside Tauri runtime.
    }
  }
}

/** One-time startup sync of saved localStorage cluster env/production flags into SQLite. */
export function syncClusterEnvsToStore(): void {
  const all = readAll();
  for (const [key, prefs] of Object.entries(all)) {
    const env = resolveClusterPrefEnv(prefs);
    if (!env) continue;
    try {
      void Promise.resolve(kubeClusterEnvSet(key, env)).catch(() => {});
    } catch {
      // Ignore outside Tauri runtime.
    }
  }
}

/**
 * Returns true if any cluster marked `production: true` in saved cluster preferences
 * matches the given context/command text (e.g. `--context prod-eks` or cluster name).
 */
export function isProductionClusterContext(text: string | undefined | null): boolean {
  if (!text) return false;
  const all = readAll();
  for (const [key, prefs] of Object.entries(all)) {
    if (!prefs?.production && prefs?.env !== "prod") continue;
    const ctxName = key.includes(":") ? key.slice(key.indexOf(":") + 1) : key;
    if (ctxName && ctxName.length >= 2 && text.includes(ctxName)) return true;
  }
  return false;
}
