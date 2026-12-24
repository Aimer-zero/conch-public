import {
  findSiblingTabId,
  normalizeTree,
  removeLeaf,
  replaceLeaf,
  resizeSplit as resizeSplitNode,
  splitLeaf,
  type SplitDirection,
  type SplitNode,
} from "../../lib/splitTree";
import { useToastStore } from "../toast";
import {
  keepsPersistentTabOnClose,
  workspaceId,
  type Placement,
  type SessionGet,
  type SessionSet,
  type SessionState,
  type Tab,
  type WorkspaceLayout,
} from "./types";
export function activate(state: SessionState, id: string | null) {
  const tab = state.tabs.find((t) => t.id === id);
  const layouts = Object.fromEntries(
    Object.entries(state.layouts).filter(([key]) => state.tabs.some((t) => workspaceId(t) === key)),
  );
  if (!tab) return { activeId: null, paneIds: [], layouts, splitDirection: "columns" as const };
  const key = workspaceId(tab);
  const members = state.tabs.filter((t) => workspaceId(t) === key);
  const existing = layouts[key];
  const direction = existing?.direction ?? "columns";
  const memberIds = members.map((t) => t.id);
  const tree =
    members.length > 1
      ? (normalizeTree(existing?.tree, memberIds, direction === "rows" ? "vertical" : "horizontal") ??
        undefined)
      : undefined;
  const layout: WorkspaceLayout = {
    direction,
    focused: members.length === 1 ? false : (existing?.focused ?? false),
    activeId: tab.id,
    ...(tree ? { tree } : {}),
  };
  return {
    activeId: tab.id,
    paneIds: layout.focused ? [tab.id] : memberIds,
    splitDirection: layout.direction,
    layouts: { ...layouts, [key]: layout },
  };
}
export function withoutTab(state: SessionState, id: string) {
  const removed = state.tabs.find((t) => t.id === id);
  const index = state.tabs.findIndex((t) => t.id === id);
  const tabs = state.tabs.filter((t) => t.id !== id);
  const removedKey = removed ? workspaceId(removed) : null;
  const prevLayout = removedKey ? state.layouts[removedKey] : undefined;
  const siblingId = prevLayout?.tree ? findSiblingTabId(prevLayout.tree, id) : null;
  const nextLayouts = { ...state.layouts };
  if (removedKey && prevLayout?.tree) {
    const pruned = removeLeaf(prevLayout.tree, id);
    nextLayouts[removedKey] = pruned ? { ...prevLayout, tree: pruned } : { ...prevLayout, tree: undefined };
  }
  const activeId =
    state.activeId !== id && tabs.some((t) => t.id === state.activeId)
      ? state.activeId
      : ((siblingId && tabs.some((t) => t.id === siblingId) ? siblingId : null) ??
        tabs.find((t) => removed && workspaceId(t) === workspaceId(removed))?.id ??
        tabs[Math.min(index, tabs.length - 1)]?.id ??
        null);
  return { tabs, ...activate({ ...state, tabs, layouts: nextLayouts }, activeId) };
}

// Splits belong to one workspace; a fresh tab always starts a separate workspace.
export async function insertTab(
  tab: Tab,
  placement: Placement,
  set: (patch: Partial<SessionState>) => void,
  get: () => SessionState,
) {
  const state = get();
  const isReplace = typeof placement === "object" && "replaceId" in placement;
  const isExplicitSplit = typeof placement === "object" && "splitDirection" in placement;
  const isSplit = placement === true || isExplicitSplit;
  const replaced = isReplace ? state.tabs.find((t) => t.id === placement.replaceId) : undefined;
  if (isReplace && !replaced) return false;
  const splitTargetId = isExplicitSplit ? (placement.targetTabId ?? state.activeId) : state.activeId;
  const parent = replaced ?? (isSplit ? state.tabs.find((t) => t.id === splitTargetId) : undefined);
  const key = parent ? workspaceId(parent) : tab.id;
  if (isSplit && state.tabs.filter((t) => workspaceId(t) === key).length >= 4) {
    useToastStore.getState().push("error", "最多同时显示四个终端");
    return false;
  }
  const layout = state.layouts[key];
  const prevTree = layout?.tree;
  const index = replaced ? state.tabs.indexOf(replaced) : -1;
  if (replaced) {
    await get().closeTab(replaced.id);
    if (get().tabs.some((t) => t.id === replaced.id)) return false;
  }
  tab.workspaceId = key;
  const tabs = [...get().tabs];
  tabs.splice(index < 0 ? tabs.length : Math.min(index, tabs.length), 0, tab);
  const membersAfter = tabs.filter((t) => workspaceId(t) === key);
  const direction: "columns" | "rows" = isExplicitSplit
    ? placement.splitDirection === "vertical"
      ? "rows"
      : "columns"
    : (layout?.direction ?? (parent ? state.splitDirection : "columns"));
  let nextTree: SplitNode | undefined;
  if (replaced && prevTree && membersAfter.length > 1) {
    nextTree = replaceLeaf(prevTree, replaced.id, tab.id);
  } else if (isSplit && parent && membersAfter.length > 1) {
    const splitDir: SplitDirection = isExplicitSplit
      ? placement.splitDirection
      : direction === "rows"
        ? "vertical"
        : "horizontal";
    const baseTree = normalizeTree(
      layout?.tree,
      membersAfter.filter((t) => t.id !== tab.id).map((t) => t.id),
      splitDir,
    ) ?? { type: "leaf", tabId: parent.id };
    nextTree = splitLeaf(baseTree, parent.id, tab.id, splitDir);
  }
  const layouts = {
    ...get().layouts,
    [key]: {
      direction,
      focused: replaced ? (layout?.focused ?? false) : false,
      activeId: tab.id,
      ...(nextTree ? { tree: nextTree } : {}),
    },
  };
  set({ tabs, ...activate({ ...get(), tabs, layouts }, tab.id) });
  return true;
}

export function createLayoutActions(
  set: SessionSet,
  get: SessionGet,
): Pick<
  SessionState,
  | "updateTab"
  | "setSplitDirection"
  | "resizeSplit"
  | "unsplit"
  | "closeWorkspace"
  | "directoryResumed"
  | "setActive"
  | "setView"
> {
  return {
    updateTab: (id, patch) => {
      const t = get().tabs.find((t) => t.id === id);
      if (
        !t ||
        Object.entries(patch).every(([k, v]) => JSON.stringify(t[k as keyof Tab]) === JSON.stringify(v))
      )
        return;
      set({ tabs: get().tabs.map((t) => (t.id === id ? { ...t, ...patch } : t)) });
    },
    setSplitDirection: (splitDirection) => {
      const state = get(),
        tab = state.tabs.find((t) => t.id === state.activeId);
      set({
        splitDirection,
        ...(tab
          ? {
              layouts: {
                ...state.layouts,
                [workspaceId(tab)]: {
                  ...state.layouts[workspaceId(tab)],
                  activeId: tab.id,
                  focused: state.layouts[workspaceId(tab)]?.focused ?? false,
                  direction: splitDirection,
                },
              },
            }
          : {}),
      });
    },
    resizeSplit: (splitId, ratio) => {
      const state = get(),
        tab = state.tabs.find((t) => t.id === state.activeId);
      if (!tab) return;
      const key = workspaceId(tab);
      const layout = state.layouts[key];
      const members = state.tabs.filter((t) => workspaceId(t) === key).map((t) => t.id);
      const baseTree = normalizeTree(
        layout?.tree,
        members,
        (layout?.direction ?? state.splitDirection) === "rows" ? "vertical" : "horizontal",
      );
      if (!baseTree) return;
      const nextTree = resizeSplitNode(baseTree, splitId, ratio);
      if (nextTree === layout?.tree) return;
      set({
        layouts: {
          ...state.layouts,
          [key]: {
            activeId: layout?.activeId ?? tab.id,
            direction: layout?.direction ?? state.splitDirection,
            focused: layout?.focused ?? false,
            tree: nextTree,
          },
        },
      });
    },
    unsplit: () => {
      const state = get(),
        tab = state.tabs.find((t) => t.id === state.activeId);
      if (!tab) return;
      const key = workspaceId(tab),
        layout = state.layouts[key];
      set(
        activate(
          {
            ...state,
            layouts: {
              ...state.layouts,
              [key]: {
                ...layout,
                activeId: tab.id,
                direction: state.splitDirection,
                focused: !layout?.focused,
              },
            },
          },
          tab.id,
        ),
      );
    },
    closeWorkspace: async (id) => {
      for (const tab of get().tabs.filter((t) => workspaceId(t) === id)) {
        await get().closeTab(tab.id);
        const remaining = get().tabs.find((t) => t.id === tab.id);
        if (remaining && !(keepsPersistentTabOnClose(tab) && remaining.status === "closed")) break;
      }
    },
    directoryResumed: (id) =>
      set({ tabs: get().tabs.map((t) => (t.id === id ? { ...t, resumeDirectory: null } : t)) }),
    setActive: (id) => {
      if (get().tabs.some((t) => t.id === id)) set(activate(get(), id));
    },
    setView: (id, view) => set({ tabs: get().tabs.map((t) => (t.id === id ? { ...t, view } : t)) }),
  };
}
