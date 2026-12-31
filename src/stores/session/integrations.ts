import type { StoreApi } from "zustand";
import { ipc } from "../../lib/ipc";
import { useAgentStore } from "../agent";
import type { SessionState } from "./types";

export const CONCH_NETWORK_RESUME_EVENT = "conch-network-resume";

export function installSessionIntegrations(store: StoreApi<SessionState>) {
  async function recoverFailedConnections() {
    await Promise.all(
      store
        .getState()
        .tabs.filter((t) => t.kind === "ssh" && t.status === "failed" && t.networkRecovery && !t.restoreIssue)
        .map((t) => store.getState().reconnectTab(t.id)),
    );
  }

  let roamingRecoveryInFlight = false;
  let pendingRoamingRecovery = false;

  /**
   * Roaming fast-recovery triggered when macOS/OS switches Wi-Fi/VPN (`online`)
   * or resumes from sleep:
   * - Cleans stale backend SQL/SSH/K8s pools & negative caches
   * - Notifies Kubernetes Watches & Connection Banners to drop half-open streams immediately
   * - Coalesces overlapping triggers so an `online` event arriving mid-probe is NEVER dropped
   * - Probes open TCP SSH tabs and fast-recovers failed/reconnecting SSH tabs when online
   */
  async function triggerRoamingFastRecovery() {
    if (roamingRecoveryInFlight) {
      pendingRoamingRecovery = true;
      return;
    }
    roamingRecoveryInFlight = true;
    try {
      do {
        pendingRoamingRecovery = false;
        const isOnline = typeof navigator === "undefined" || navigator.onLine !== false;
        const cleanupPromise =
          typeof ipc.networkResumeCleanup === "function"
            ? ipc.networkResumeCleanup().catch(() => {})
            : Promise.resolve();
        if (typeof window !== "undefined" && isOnline) {
          window.dispatchEvent(new CustomEvent(CONCH_NETWORK_RESUME_EVENT));
        }

        const state = store.getState();
        const toReconnect = isOnline
          ? state.tabs.filter(
              (t) =>
                t.kind === "ssh" &&
                !t.restoreIssue &&
                (t.status === "reconnecting" || (t.status === "failed" && t.networkRecovery)),
            )
          : [];
        const toProbe = state.tabs.filter(
          (t) =>
            t.kind === "ssh" && t.protocol !== "jumpserver" && t.status === "open" && t.transport !== "mosh",
        );
        await Promise.all([
          cleanupPromise,
          ...toReconnect.map((t) => state.reconnectTab(t.id, true).catch(() => {})),
          ...toProbe.map((t) => ipc.sessionCheckLiveness(t.sessionId).catch(() => {})),
        ]);
      } while (pendingRoamingRecovery);
    } finally {
      roamingRecoveryInFlight = false;
    }
  }

  if (typeof window !== "undefined") {
    window.addEventListener("online", () => {
      void triggerRoamingFastRecovery();
    });
    let lastWakeTick = Date.now();
    const wakeTimer = window.setInterval(() => {
      const now = Date.now();
      const elapsed = now - lastWakeTick;
      lastWakeTick = now;
      if (elapsed > 12_000) {
        void triggerRoamingFastRecovery();
      }
    }, 4_000);
    // 支持 unref 的运行时无需等待定时器结束再退出。
    if (typeof (wakeTimer as unknown as { unref?: () => void }).unref === "function") {
      (wakeTimer as unknown as { unref: () => void }).unref();
    }
  }

  const lastSessionReset = new Map<string, number>();
  useAgentStore.subscribe((state) => {
    const tabs = store.getState().tabs;
    const liveIds = new Set(tabs.map((t) => t.id));
    for (const trackedId of lastSessionReset.keys()) {
      if (!liveIds.has(trackedId)) lastSessionReset.delete(trackedId);
    }
    for (const [id, agent] of Object.entries(state.byTab)) {
      const tab = tabs.find((t) => t.id === id);
      if (tab && agent.target && tab.agentTarget !== agent.target.id)
        store.getState().updateTab(id, { agentTarget: agent.target.id });
      const reset = agent.sessionResetCount ?? 0;
      if (reset !== (lastSessionReset.get(id) ?? 0)) {
        lastSessionReset.set(id, reset);
        if (tab?.agentSessionId !== undefined) store.getState().updateTab(id, { agentSessionId: undefined });
      }
      if (agent.dbSessionId && tab && tab.agentSessionId !== agent.dbSessionId)
        store.getState().updateTab(id, { agentSessionId: agent.dbSessionId });
    }
  });

  return { recoverFailedConnections, triggerRoamingFastRecovery };
}
