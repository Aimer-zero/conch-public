import type { EditorDraft, RemoteText } from "./types";

export interface EditorTab {
  key: string;
  original: RemoteText;
  draft: string;
  encoding: string;
  crlf: boolean;
  loaded: boolean;
  recovered: EditorDraft | null;
  draftStatus: string;
  preview: boolean;
  busy: boolean;
  error: string;
  notice: string;
  remoteReloaded: boolean;
  discarded: boolean;
}

export interface SessionTabState {
  tabs: EditorTab[];
  activeKey: string | null;
}

export interface CloseTabResult {
  closed: boolean;
  blockedByDirty: boolean;
  remaining: number;
}

const EMPTY_STATE: SessionTabState = Object.freeze({ tabs: [], activeKey: null });

export function makeTabKey(scope: string, path: string): string {
  return `${scope}\0${path}`;
}

export function detectCrlf(text: string): boolean {
  return text.includes("\r\n") && !/(?<!\r)\n/.test(text);
}

export function normalizeTabContent(draft: string, crlf: boolean): string {
  return crlf ? draft.replace(/\r?\n/g, "\r\n") : draft;
}

export function isTabDirty(tab: EditorTab): boolean {
  return normalizeTabContent(tab.draft, tab.crlf) !== tab.original.text;
}

export function basenameOf(path: string): string {
  const cleaned = path.replace(/\/+$/, "");
  if (!cleaned) return "/";
  const idx = cleaned.lastIndexOf("/");
  return idx >= 0 ? cleaned.slice(idx + 1) : cleaned;
}

export function dirnameOf(path: string): string {
  const cleaned = path.replace(/\/+$/, "");
  const idx = cleaned.lastIndexOf("/");
  if (idx <= 0) return "/";
  return cleaned.slice(0, idx);
}

export function createEditorTab(doc: RemoteText): EditorTab {
  return {
    key: makeTabKey(doc.scope, doc.path),
    original: doc,
    draft: doc.text,
    encoding: "UTF-8",
    crlf: detectCrlf(doc.text),
    loaded: false,
    recovered: null,
    draftStatus: "",
    preview: false,
    busy: false,
    error: "",
    notice: "",
    remoteReloaded: false,
    discarded: false,
  };
}

const sessions = new Map<string, SessionTabState>();
const listeners = new Map<string, Set<() => void>>();

function notify(sid: string) {
  const subs = listeners.get(sid);
  if (!subs) return;
  for (const fn of subs) fn();
}

function setState(sid: string, next: SessionTabState) {
  if (next.tabs.length === 0) {
    sessions.delete(sid);
  } else {
    sessions.set(sid, next);
  }
  notify(sid);
}

export function getSessionTabs(sid: string): SessionTabState {
  return sessions.get(sid) ?? EMPTY_STATE;
}

export function subscribeSessionTabs(sid: string, listener: () => void): () => void {
  let subs = listeners.get(sid);
  if (!subs) {
    subs = new Set();
    listeners.set(sid, subs);
  }
  subs.add(listener);
  return () => {
    const current = listeners.get(sid);
    if (!current) return;
    current.delete(listener);
    if (current.size === 0) listeners.delete(sid);
  };
}

/**
 * Open a remote file in the per-`sid` tab list.
 * If already open, switches focus to the existing tab without losing unsaved edits.
 */
export function openTab(sid: string, doc: RemoteText): EditorTab {
  const current = getSessionTabs(sid);
  const key = makeTabKey(doc.scope, doc.path);
  const existing = current.tabs.find((t) => t.key === key);
  if (existing) {
    if (current.activeKey !== key) {
      setState(sid, { tabs: current.tabs, activeKey: key });
    }
    return existing;
  }
  const tab = createEditorTab(doc);
  setState(sid, { tabs: [...current.tabs, tab], activeKey: key });
  return tab;
}

export function setActiveTab(sid: string, key: string): void {
  const current = getSessionTabs(sid);
  if (current.activeKey === key) return;
  if (!current.tabs.some((t) => t.key === key)) return;
  setState(sid, { tabs: current.tabs, activeKey: key });
}

export function updateTab(sid: string, key: string, updater: (tab: EditorTab) => EditorTab): void {
  const current = getSessionTabs(sid);
  const idx = current.tabs.findIndex((t) => t.key === key);
  if (idx < 0) return;
  const prev = current.tabs[idx];
  const updated = updater(prev);
  if (updated === prev) return;
  const nextTabs = current.tabs.slice();
  nextTabs[idx] = updated;
  const nextActiveKey = current.activeKey === key ? updated.key : current.activeKey;
  setState(sid, { tabs: nextTabs, activeKey: nextActiveKey });
}

export function closeTab(sid: string, key: string, opts?: { force?: boolean }): CloseTabResult {
  const current = getSessionTabs(sid);
  const idx = current.tabs.findIndex((t) => t.key === key);
  if (idx < 0) {
    return { closed: false, blockedByDirty: false, remaining: current.tabs.length };
  }
  const target = current.tabs[idx];
  if (!opts?.force && isTabDirty(target)) {
    return { closed: false, blockedByDirty: true, remaining: current.tabs.length };
  }
  const nextTabs = current.tabs.filter((t) => t.key !== key);
  let nextActive = current.activeKey;
  if (nextActive === key) {
    if (nextTabs.length === 0) {
      nextActive = null;
    } else {
      const fallbackIdx = Math.min(idx, nextTabs.length - 1);
      nextActive = nextTabs[fallbackIdx].key;
    }
  }
  setState(sid, { tabs: nextTabs, activeKey: nextActive });
  return { closed: true, blockedByDirty: false, remaining: nextTabs.length };
}

export function getActiveTab(sid: string): EditorTab | null {
  const state = getSessionTabs(sid);
  if (!state.tabs.length) return null;
  return state.tabs.find((t) => t.key === state.activeKey) ?? state.tabs[0];
}

export function hasAnyDirty(sid: string): boolean {
  return getSessionTabs(sid).tabs.some(isTabDirty);
}

export function hasAnyBusy(sid: string): boolean {
  return getSessionTabs(sid).tabs.some((t) => t.busy);
}

export function getDirtyTabs(sid: string): EditorTab[] {
  return getSessionTabs(sid).tabs.filter(isTabDirty);
}

export function clearSessionTabs(sid: string): void {
  if (!sessions.has(sid)) return;
  sessions.delete(sid);
  notify(sid);
}

export function clearAllTabs(): void {
  const keys = [...sessions.keys()];
  sessions.clear();
  for (const sid of keys) notify(sid);
}
