const PINNED_SESSIONS_KEY = "conch.agent.pinned_sessions.v1";

function sanitizeIds(raw: unknown): number[] {
  if (!Array.isArray(raw)) return [];
  const seen = new Set<number>();
  const ids: number[] = [];
  for (const item of raw) {
    if (typeof item === "number" && Number.isInteger(item) && Number.isFinite(item) && !seen.has(item)) {
      seen.add(item);
      ids.push(item);
    }
  }
  return ids;
}

export function loadPinnedSessionIds(): number[] {
  try {
    const raw = localStorage.getItem(PINNED_SESSIONS_KEY);
    if (!raw) return [];
    return sanitizeIds(JSON.parse(raw));
  } catch {
    return [];
  }
}

function savePinnedSessionIds(ids: number[]): void {
  try {
    localStorage.setItem(PINNED_SESSIONS_KEY, JSON.stringify(ids));
  } catch {
    // Ignore storage quota or private-mode errors
  }
}

export function togglePinnedSessionId(id: number): number[] {
  const current = loadPinnedSessionIds();
  const next = current.includes(id) ? current.filter((item) => item !== id) : [...current, id];
  savePinnedSessionIds(next);
  return next;
}

export function isSessionPinned(ids: number[], id: number): boolean {
  return ids.includes(id);
}

export function sortSessionsWithPins<T extends { id: number }>(sessions: T[], pinnedIds: number[]): T[] {
  if (pinnedIds.length === 0 || sessions.length <= 1) return [...sessions];
  const pinnedSet = new Set(pinnedIds);
  const pinned: T[] = [];
  const unpinned: T[] = [];
  for (const session of sessions) {
    if (pinnedSet.has(session.id)) pinned.push(session);
    else unpinned.push(session);
  }
  return [...pinned, ...unpinned];
}
