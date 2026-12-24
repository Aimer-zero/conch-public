import type { StoreApi } from "zustand";
import { errMsg } from "../../lib/error";
import { ipc } from "../../lib/ipc";
import { readTerminalPrefs } from "../../lib/terminalPrefs";
import { freshWorkspace, parseWorkspace, workspaceSnapshot } from "../../lib/workspace";
import { createWorkspacePersistence } from "../../lib/workspacePersistence";
import { useToastStore } from "../toast";
import { activate } from "./layout";
import type { SessionState, Tab } from "./types";
export function createWorkspaceStorage(store: StoreApi<SessionState>, reserveIds: (tabs: Tab[]) => void) {
  const get = store.getState,
    set = store.setState;
  let workspaceLoaded = false,
    workspaceReady = false,
    workspaceSaveBlocked = false;
  let workspaceInit: Promise<void> | undefined;
  const workspacePersistence = createWorkspacePersistence(
    (data) => ipc.settingsSet("workspace.v1", data),
    (error) => useToastStore.getState().push("error", `工作区保存失败：${String(error)}`),
  );
  async function flushWorkspace() {
    if (workspaceSaveBlocked) return;
    if (!workspaceReady) throw new Error("工作区尚未完成加载，请稍后更新");
    const state = store.getState();
    await workspacePersistence.flush(() =>
      JSON.stringify(workspaceSnapshot(state.tabs, state.activeId, state.layouts)),
    );
  }
  store.subscribe((state) => {
    if (!workspaceReady || workspaceSaveBlocked) return;
    workspacePersistence.schedule(() =>
      JSON.stringify(workspaceSnapshot(state.tabs, state.activeId, state.layouts)),
    );
  });

  const actions: Pick<SessionState, "openWorkspace" | "restoreWorkspace"> = {
    openWorkspace: (saved) => {
      const restored = freshWorkspace(saved);
      if (get().tabs.length + restored.tabs.length > 64)
        throw Error("最多保留 64 个窗格，请先关闭部分工作区。");
      const tabs = [...get().tabs, ...restored.tabs],
        layouts = { ...get().layouts, ...restored.layouts };
      set({ tabs, ...activate({ ...get(), tabs, layouts }, restored.activeId) });
    },
    restoreWorkspace: async (hosts) => {
      if (workspaceLoaded) return workspaceInit;
      workspaceLoaded = true;
      workspaceInit = (async () => {
        try {
          const prefs = readTerminalPrefs();
          if (!prefs.restoreWorkspaceOnStart) {
            workspaceReady = true;
            return;
          }
          const raw = await ipc.settingsGet("workspace.v1");
          const saved = parseWorkspace(raw, hosts);
          if (raw != null && !saved) {
            workspaceSaveBlocked = true;
            useToastStore
              .getState()
              .push("error", "自动工作区记录无法读取，原记录已保留。可手动保存为命名工作区。");
            return;
          }
          if (saved && get().tabs.length === 0) {
            reserveIds(saved.tabs);
            set({
              tabs: saved.tabs,
              ...activate({ ...get(), tabs: saved.tabs, layouts: saved.layouts }, saved.activeId),
            });
          }
          workspaceReady = true;
          // Local shells need no network or credentials; restart restored panes after listeners mount.
          await Promise.all(
            get()
              .tabs.filter((t) => t.kind === "local" && t.status === "closed")
              .map((t) => get().reconnectTab(t.id)),
          );
          // Opt-in: auto-reconnect restored tmux persistent SSH sessions on startup.
          if (prefs.autoReconnectTmuxOnStart) {
            await Promise.all(
              get()
                .tabs.filter(
                  (t) => t.kind === "ssh" && !!t.persistent && !t.restoreIssue && t.status === "closed",
                )
                .map((t) => get().reconnectTab(t.id)),
            );
          }
        } catch (e) {
          workspaceLoaded = false;
          useToastStore.getState().push("error", `工作区恢复失败：${errMsg(e)}`);
          throw e;
        }
      })();
      return workspaceInit;
    },
  };
  return { ...actions, flushWorkspace };
}
