import { getLocale, translate } from "./i18n";

/**
 * Local per-host metadata (favorites, last connected timestamp, last measured latency)
 * stored in localStorage and broadcast via custom events so HostManager and Sidebar stay in sync.
 */
const FAVORITES_KEY = "conch.host.favorites.v1";
const RECENT_KEY = "conch.host.recent.v1";
const LATENCY_KEY = "conch.host.latency.v1";
export const HOST_META_EVENT = "conch-host-meta-changed";

function notify(): void {
  window.dispatchEvent(new Event(HOST_META_EVENT));
}

function readIdSet(key: string): Set<number> {
  try {
    const raw = localStorage.getItem(key);
    if (!raw) return new Set();
    const parsed = JSON.parse(raw);
    if (!Array.isArray(parsed)) return new Set();
    return new Set(parsed.filter((n): n is number => typeof n === "number" && Number.isFinite(n)));
  } catch {
    return new Set();
  }
}

function writeIdSet(key: string, set: Set<number>): void {
  try {
    localStorage.setItem(key, JSON.stringify([...set]));
  } catch {
    /* quota/private mode */
  }
  notify();
}

function readNumMap(key: string): Record<string, number> {
  try {
    const raw = localStorage.getItem(key);
    if (!raw) return {};
    const parsed = JSON.parse(raw);
    if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) return {};
    const out: Record<string, number> = {};
    for (const [k, v] of Object.entries(parsed)) {
      if (typeof v === "number" && Number.isFinite(v)) out[k] = v;
    }
    return out;
  } catch {
    return {};
  }
}

function writeNumMap(key: string, map: Record<string, number>): void {
  try {
    localStorage.setItem(key, JSON.stringify(map));
  } catch {
    /* quota/private mode */
  }
  notify();
}

export function getFavoriteHostIds(): Set<number> {
  return readIdSet(FAVORITES_KEY);
}

export function isHostFavorite(hostId: number): boolean {
  return readIdSet(FAVORITES_KEY).has(hostId);
}

export function toggleHostFavorite(hostId: number): boolean {
  const set = readIdSet(FAVORITES_KEY);
  const next = !set.has(hostId);
  if (next) set.add(hostId);
  else set.delete(hostId);
  writeIdSet(FAVORITES_KEY, set);
  return next;
}

export function setHostsFavorite(hostIds: readonly number[], favorite: boolean): void {
  const set = readIdSet(FAVORITES_KEY);
  for (const id of hostIds) {
    if (favorite) set.add(id);
    else set.delete(id);
  }
  writeIdSet(FAVORITES_KEY, set);
}

export function getHostRecentMap(): Record<string, number> {
  return readNumMap(RECENT_KEY);
}

export function markHostConnected(hostId: number, at = Date.now()): void {
  if (!Number.isFinite(hostId) || hostId <= 0) return;
  const map = readNumMap(RECENT_KEY);
  map[String(hostId)] = at;
  writeNumMap(RECENT_KEY, map);
}

export function getHostLatencyMap(): Record<string, number> {
  return readNumMap(LATENCY_KEY);
}

export function setHostLatency(hostId: number, ms: number): void {
  if (!Number.isFinite(hostId) || hostId <= 0 || !Number.isFinite(ms)) return;
  const map = readNumMap(LATENCY_KEY);
  map[String(hostId)] = Math.max(1, Math.round(ms));
  writeNumMap(LATENCY_KEY, map);
}

export function deleteHostMeta(hostId: number): void {
  const fav = readIdSet(FAVORITES_KEY);
  const recent = readNumMap(RECENT_KEY);
  const latency = readNumMap(LATENCY_KEY);
  let changed = false;
  if (fav.delete(hostId)) {
    changed = true;
    try {
      localStorage.setItem(FAVORITES_KEY, JSON.stringify([...fav]));
    } catch {
      /* ignore */
    }
  }
  if (String(hostId) in recent) {
    changed = true;
    delete recent[String(hostId)];
    try {
      localStorage.setItem(RECENT_KEY, JSON.stringify(recent));
    } catch {
      /* ignore */
    }
  }
  if (String(hostId) in latency) {
    changed = true;
    delete latency[String(hostId)];
    try {
      localStorage.setItem(LATENCY_KEY, JSON.stringify(latency));
    } catch {
      /* ignore */
    }
  }
  if (changed) notify();
}

export function formatRelativeTime(timestamp: number | undefined, now = Date.now()): string {
  if (!timestamp || !Number.isFinite(timestamp)) return "—";
  const locale = getLocale();
  const diffSec = Math.max(0, Math.floor((now - timestamp) / 1000));
  if (diffSec < 60) return translate("hosts.timeJustNow", undefined, locale);
  const diffMin = Math.floor(diffSec / 60);
  if (diffMin < 60) return translate("hosts.timeMinutesAgo", { count: diffMin }, locale);
  const diffHr = Math.floor(diffMin / 60);
  if (diffHr < 24) return translate("hosts.timeHoursAgo", { count: diffHr }, locale);
  const diffDay = Math.floor(diffHr / 24);
  if (diffDay < 30) return translate("hosts.timeDaysAgo", { count: diffDay }, locale);
  return new Date(timestamp).toLocaleDateString(locale === "en" ? "en-US" : "zh-CN", {
    month: "short",
    day: "numeric",
  });
}
