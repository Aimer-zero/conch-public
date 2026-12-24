import { create } from "zustand";
import { createConnectionActions } from "./session/connections";
import { installSessionIntegrations } from "./session/integrations";
import { createLayoutActions } from "./session/layout";
import type { SessionState } from "./session/types";
import { createWorkspaceStorage } from "./session/workspaceStorage";
export { CONCH_NETWORK_RESUME_EVENT } from "./session/integrations";
export { computeReconnectDelayMs, MAX_RECONNECT_ATTEMPTS, RECONNECT_DELAYS_MS } from "./session/recovery";
export {
  keepsPersistentTabOnClose,
  tabConnectedUsername,
  workspaceId,
  type HostkeyPrompt,
  type Tab,
} from "./session/types";
let seq = 0;
export const useSessionStore = create<SessionState>((set, get, store) => ({
  tabs: [],
  activeId: null,
  paneIds: [],
  splitDirection: "columns",
  layouts: {},
  lastError: null,
  hostkeyPrompt: null,
  hostkeyQueue: [],
  clearError: () => set({ lastError: null }),
  ...createLayoutActions(set, get),
  ...createConnectionActions(set, get, store, () => `t${++seq}`),
  openWorkspace: (saved) => workspaceStorage.openWorkspace(saved),
  restoreWorkspace: (hosts) => workspaceStorage.restoreWorkspace(hosts),
}));
const workspaceStorage = createWorkspaceStorage(useSessionStore, (tabs) => {
  seq = Math.max(seq, ...tabs.map((t) => Number(t.id.slice(1)) || 0));
});
export const flushWorkspace = workspaceStorage.flushWorkspace;
export const { recoverFailedConnections, triggerRoamingFastRecovery } =
  installSessionIntegrations(useSessionStore);
