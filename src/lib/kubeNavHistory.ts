/**
 * Per-Window Back/Forward Navigation History + Cluster-Scoped Dock Tab Persistence.
 */

export interface KubeNavEntry {
  clusterKey: string;
  resource: string;
  namespace?: string;
  clusterTool?: string;
}

export interface KubeNavHistoryState {
  entries: KubeNavEntry[];
  index: number;
}

const MAX_HISTORY = 80;
const CLUSTER_DOCK_TABS_KEY = "conch.kube.clusterDockTabs.v1";

export function createNavHistory(initial?: KubeNavEntry): KubeNavHistoryState {
  return initial ? { entries: [initial], index: 0 } : { entries: [], index: -1 };
}

export function sameNavEntry(a: KubeNavEntry | undefined, b: KubeNavEntry | undefined): boolean {
  if (!a || !b) return false;
  return (
    a.clusterKey === b.clusterKey &&
    a.resource === b.resource &&
    (a.namespace ?? "") === (b.namespace ?? "") &&
    (a.clusterTool ?? "") === (b.clusterTool ?? "")
  );
}

export function pushNavHistory(state: KubeNavHistoryState, next: KubeNavEntry): KubeNavHistoryState {
  if (state.index >= 0 && sameNavEntry(state.entries[state.index], next)) {
    return state;
  }
  const head = state.entries.slice(0, state.index + 1);
  head.push(next);
  const trimmed = head.length > MAX_HISTORY ? head.slice(head.length - MAX_HISTORY) : head;
  return { entries: trimmed, index: trimmed.length - 1 };
}

export function canGoBack(state: KubeNavHistoryState): boolean {
  return state.index > 0;
}

export function canGoForward(state: KubeNavHistoryState): boolean {
  return state.index >= 0 && state.index < state.entries.length - 1;
}

export function stepNavBack(state: KubeNavHistoryState): {
  nextState: KubeNavHistoryState;
  target: KubeNavEntry | null;
} {
  if (!canGoBack(state)) return { nextState: state, target: null };
  const nextIndex = state.index - 1;
  return {
    nextState: { ...state, index: nextIndex },
    target: state.entries[nextIndex] ?? null,
  };
}

export function stepNavForward(state: KubeNavHistoryState): {
  nextState: KubeNavHistoryState;
  target: KubeNavEntry | null;
} {
  if (!canGoForward(state)) return { nextState: state, target: null };
  const nextIndex = state.index + 1;
  return {
    nextState: { ...state, index: nextIndex },
    target: state.entries[nextIndex] ?? null,
  };
}

export interface PersistedClusterDockTab {
  id: string;
  kind: "shell" | "k9s" | "ai-cli" | "yaml-draft";
  title: string;
  namespace?: string;
  sessionId?: string;
  toolId?: string;
  savedAt: string;
}

type DockStoreMap = Record<string, PersistedClusterDockTab[]>;

function readAllClusterDocks(): DockStoreMap {
  try {
    const raw = localStorage.getItem(CLUSTER_DOCK_TABS_KEY);
    if (!raw) return {};
    const parsed = JSON.parse(raw);
    return parsed && typeof parsed === "object" ? parsed : {};
  } catch {
    return {};
  }
}

export function readClusterDockTabs(clusterKey: string): PersistedClusterDockTab[] {
  return readAllClusterDocks()[clusterKey] ?? [];
}

export function saveClusterDockTabs(clusterKey: string, tabs: PersistedClusterDockTab[]): void {
  try {
    const all = readAllClusterDocks();
    all[clusterKey] = tabs.slice(0, 12);
    localStorage.setItem(CLUSTER_DOCK_TABS_KEY, JSON.stringify(all));
  } catch {
    // Ignore storage errors.
  }
}
