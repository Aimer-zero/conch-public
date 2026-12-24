import { useEffect, useRef } from "react";
import { focusTerminal } from "../lib/focusTerminal";
import { hydrateShortcutsFromSettings, matchesShortcut } from "../lib/shortcuts";
import { ultimateParityIpc } from "../lib/ultimateParityIpc";
import { ipc } from "../lib/ipc";
import type { SplitDirection } from "../lib/splitTree";
import type { Host, RecentTask } from "../lib/types";
import { hostIdentity, parseWorkspace, type NamedWorkspace } from "../lib/workspace";
import { useSessionStore, workspaceId, type Tab } from "../stores/sessions";
import { useToastStore } from "../stores/toast";
export function useWorkspaceCommands(
  hosts: Host[],
  workspaceHidden: boolean,
  openPalette: () => void,
  openDatabase?: () => void,
) {
  const hostsRef = useRef(hosts);
  hostsRef.current = hosts;
  const openPaletteRef = useRef(openPalette);
  openPaletteRef.current = openPalette;
  const openDatabaseRef = useRef(openDatabase);
  openDatabaseRef.current = openDatabase;
  const hostFor = (tab: Tab) =>
    tab.quick
      ? ({ ...tab.quick, id: 0, sort_order: 0 } as Host)
      : hostsRef.current.find((h) => h.id === tab.hostId);
  const split = (direction: "columns" | "rows") => {
    const s = useSessionStore.getState();
    const cur = s.tabs.find((t) => t.id === s.activeId);
    if (!cur || cur.restoreIssue) return;
    if (s.tabs.filter((t) => workspaceId(t) === workspaceId(cur)).length >= 4) return;
    const host = hostFor(cur);
    if (cur.kind === "ssh" && !host) return;
    const treeDir: SplitDirection = direction === "rows" ? "vertical" : "horizontal";
    s.setSplitDirection(direction);
    if (host)
      void s.openSshTab(host, cur.viaSid, cur.quick, { splitDirection: treeDir, targetTabId: cur.id });
    else void s.openLocalTab({ splitDirection: treeDir, targetTabId: cur.id }, cur.localProfile);
  };
  const splitWithLocal = (direction: SplitDirection) => {
    const s = useSessionStore.getState();
    if (!s.activeId) {
      void s.openLocalTab();
      return;
    }
    s.setSplitDirection(direction === "vertical" ? "rows" : "columns");
    void s.openLocalTab({ splitDirection: direction, targetTabId: s.activeId });
  };
  const splitWithHost = (host: Host, direction: SplitDirection) => {
    const s = useSessionStore.getState();
    if (!s.activeId) {
      void s.openSshTab(host);
      return;
    }
    s.setSplitDirection(direction === "vertical" ? "rows" : "columns");
    void s.openSshTab(host, undefined, undefined, { splitDirection: direction, targetTabId: s.activeId });
  };
  const retry = async (tab: Tab) => {
    await useSessionStore.getState().reconnectTab(tab.id);
  };
  const toggleFocus = () => {
    useSessionStore.getState().unsplit();
    focusTerminal();
  };
  const openSaved = async (item: NamedWorkspace) => {
    try {
      const saved = parseWorkspace(JSON.stringify(item.snapshot), await ipc.hostList());
      if (!saved) throw Error("工作区记录无法读取。");
      useSessionStore.getState().openWorkspace(saved);
    } catch (e) {
      useToastStore.getState().push("error", String(e));
    }
  };
  const openRecent = (task: RecentTask) => {
    const host = hosts.find((h) => h.id === task.hostId);
    const tab: Tab = {
      id: "t-recent",
      sessionId: "recent",
      title: host?.alias ?? task.title,
      kind: task.kind,
      hostId: task.kind === "ssh" ? task.hostId : undefined,
      hostIdentity: host ? hostIdentity(host) : undefined,
      view: "agent",
      status: "closed",
      agentSessionId: task.sessionId,
      agentTarget: task.target ?? undefined,
    };
    const saved = parseWorkspace(
      JSON.stringify({ version: 1, tabs: [tab], activeId: tab.id, layouts: {} }),
      hosts,
    );
    try {
      if (!saved) throw Error("任务关联无法读取。");
      useSessionStore.getState().openWorkspace(saved);
    } catch (e) {
      useToastStore.getState().push("error", String(e));
    }
  };
  useEffect(() => {
    void hydrateShortcutsFromSettings();
  }, []);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (
        workspaceHidden ||
        e.isComposing ||
        e.keyCode === 229 ||
        !(e.metaKey || e.ctrlKey || e.altKey) ||
        document.querySelector('[role="dialog"]')
      )
        return;
      if (matchesShortcut(e, "hideToTray")) {
        e.preventDefault();
        void ultimateParityIpc.appHideToTray().catch(() => {});
        return;
      }
      if (matchesShortcut(e, "openDatabase") && openDatabaseRef.current) {
        e.preventDefault();
        openDatabaseRef.current();
        return;
      }
      if (matchesShortcut(e, "commandPalette")) {
        e.preventDefault();
        openPaletteRef.current();
        return;
      }
      if (matchesShortcut(e, "toggleAgent")) {
        e.preventDefault();
        const s = useSessionStore.getState();
        const cur = s.tabs.find((t) => t.id === s.activeId);
        if (cur) s.setView(cur.id, cur.view === "agent" ? "shell" : "agent");
        return;
      }
      if (matchesShortcut(e, "splitDown")) {
        e.preventDefault();
        split("rows");
        return;
      }
      if (matchesShortcut(e, "splitRight")) {
        e.preventDefault();
        split("columns");
        return;
      }
      if (matchesShortcut(e, "newLocalTab")) {
        e.preventDefault();
        void useSessionStore.getState().openLocalTab();
        return;
      }
      if (matchesShortcut(e, "closeTab")) {
        const ae = document.activeElement;
        const inTextInput =
          ae instanceof HTMLInputElement ||
          (ae instanceof HTMLTextAreaElement && !ae.classList.contains("xterm-helper-textarea"));
        if (inTextInput) return;
        const s = useSessionStore.getState();
        if (s.activeId) {
          e.preventDefault();
          void s.closeTab(s.activeId);
        }
        return;
      }
      // ⌘1-⌘9: jump to 1st-9th workspace tab
      if (e.metaKey && !e.ctrlKey && !e.shiftKey && /^[1-9]$/.test(e.key)) {
        const s = useSessionStore.getState();
        const groupIds = [...new Set(s.tabs.map(workspaceId))];
        const targetWs = groupIds[Number(e.key) - 1];
        if (!targetWs) return;
        const targetTab =
          s.tabs.find((t) => t.id === s.layouts[targetWs]?.activeId) ??
          s.tabs.find((t) => workspaceId(t) === targetWs);
        if (targetTab) {
          e.preventDefault();
          s.setActive(targetTab.id);
          focusTerminal();
        }
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [workspaceHidden]);

  return { hostFor, split, splitWithLocal, splitWithHost, retry, toggleFocus, openSaved, openRecent };
}
