import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import type { StoreApi } from "zustand";
import { formatActionableError } from "../../lib/actionableErrors";
import { startAutoTunnelsForHost } from "../../lib/autoTunnels";
import { diagnostic } from "../../lib/diagnostics";
import { errMsg } from "../../lib/error";
import { ipc } from "../../lib/ipc";
import { readLastTerminalDirectory } from "../../lib/terminalContext";
import { readTerminalPrefs } from "../../lib/terminalPrefs";
import { useAgentStore } from "../agent";
import { useToastStore } from "../toast";
import type { SessionGet, SessionSet, SessionState, Tab } from "./types";
export const MAX_RECONNECT_ATTEMPTS = 5;
export const RECONNECT_DELAYS_MS = [1000, 2000, 4000, 8000, 15000] as const;

export function computeReconnectDelayMs(attempt: number): number {
  const base = RECONNECT_DELAYS_MS[Math.min(Math.max(attempt - 1, 0), RECONNECT_DELAYS_MS.length - 1)];
  const jitter = Math.floor(Math.random() * base * 0.15);
  return Math.max(250, base - jitter);
}

async function pauseAgent(tab: Tab) {
  const st = useAgentStore.getState().byTab[tab.id];
  // The backend binds read-only auto-approve to the live connection; a reconnect turns it off.
  if (st?.readonlyAuto)
    useAgentStore.setState((s) => ({
      byTab: { ...s.byTab, [tab.id]: { ...s.byTab[tab.id], readonlyAuto: false } },
    }));
  const phase = st?.phase;
  if (phase && !["idle", "paused"].includes(phase)) await useAgentStore.getState().stop(tab.id);
}

// 统一错误出口：lastError（供 store 消费）+ 右下角 toast 即时反馈
function fail(set: SessionSet, patch: Partial<SessionState>, msg: string) {
  const formatted = formatActionableError(msg).formatted;
  set({ ...patch, lastError: formatted });
  useToastStore.getState().push("error", formatted);
}

export function createConnectionRecovery(store: StoreApi<SessionState>) {
  const closing = new Set<string>();
  const reconnecting = new Map<string, AbortController>();
  const exitUnlisteners = new Map<string, UnlistenFn>();
  const exitEpochs = new Map<string, number>();

  const autoTunnelTimers = new Map<string, number>();

  function cancelAutoTunnel(sid: string) {
    const timer = autoTunnelTimers.get(sid);
    if (timer !== undefined) {
      window.clearTimeout(timer);
      autoTunnelTimers.delete(sid);
    }
  }

  function scheduleAutoTunnels(sid: string, hostId?: number) {
    if (!hostId || hostId <= 0) return;
    cancelAutoTunnel(sid);
    const timer = window.setTimeout(() => {
      autoTunnelTimers.delete(sid);
      const alive = store.getState().tabs.some((t) => t.sessionId === sid && t.status === "open");
      if (alive) void startAutoTunnelsForHost(sid, hostId);
    }, 150);
    autoTunnelTimers.set(sid, timer);
  }
  async function watchExit(sid: string, set: SessionSet, get: SessionGet) {
    const un = await listen(`exit://${sid}`, (e) => {
      // Rust 侧 emit 的是 serde_json::json! 对象，Tauri 2 的 listen 回调收到的是
      // 已反序列化的对象（非字符串）；仅当载荷确实是字符串时才 JSON.parse。
      let payload: { code: number | null; reason: string };
      try {
        payload = (typeof e.payload === "string" ? JSON.parse(e.payload) : e.payload) as {
          code: number | null;
          reason: string;
        };
      } catch {
        return;
      }
      const tab = get().tabs.find((t: Tab) => t.sessionId === sid);
      if (!tab || closing.has(sid)) return;
      diagnostic("connection-exit", payload.code ?? -1);
      exitEpochs.set(sid, (exitEpochs.get(sid) ?? 0) + 1);
      void pauseAgent(tab);
      const resumeDirectory = tab.resumeDirectory ?? readLastTerminalDirectory(sid);
      if (tab.kind === "ssh" && tab.protocol !== "jumpserver" && payload.reason === "disconnected") {
        set({
          tabs: get().tabs.map((t: Tab) =>
            t.sessionId === sid
              ? {
                  ...t,
                  resumeDirectory,
                  networkRecovery: true,
                  restoredPlaceholder: undefined,
                  reconnectAttempt: 1,
                  maxReconnectAttempts: MAX_RECONNECT_ATTEMPTS,
                  status: "reconnecting" as const,
                }
              : t,
          ),
        });
        if (!reconnecting.has(sid)) {
          const recovery = new AbortController();
          reconnecting.set(sid, recovery);
          void reconnect(get, set, tab, recovery.signal).finally(() => {
            if (reconnecting.get(sid) === recovery) reconnecting.delete(sid);
          });
        }
      } else {
        set({
          tabs: get().tabs.map((t: Tab) =>
            t.sessionId === sid
              ? {
                  ...t,
                  resumeDirectory,
                  reconnectAttempt: undefined,
                  maxReconnectAttempts: undefined,
                  status: "closed" as const,
                }
              : t,
          ),
        });
      }
    });
    // listen 迟到 resolve 时 tab 可能已被手动关闭：立即释放监听，避免 map 死条目/僵尸监听
    if (get().tabs.some((t: Tab) => t.sessionId === sid)) {
      exitUnlisteners.set(sid, un);
    } else {
      un();
    }
  }

  function backoff(ms: number, signal: AbortSignal) {
    return new Promise<void>((resolve) => {
      if (signal.aborted) {
        resolve();
        return;
      }
      const finish = () => {
        clearTimeout(timer);
        signal.removeEventListener("abort", finish);
        resolve();
      };
      const timer = setTimeout(finish, ms);
      signal.addEventListener("abort", finish, { once: true });
    });
  }

  function waitUntilOnline(signal: AbortSignal) {
    return new Promise<void>((resolve) => {
      if (
        signal.aborted ||
        typeof window === "undefined" ||
        typeof navigator === "undefined" ||
        navigator.onLine !== false
      ) {
        resolve();
        return;
      }
      const finish = () => {
        window.removeEventListener("online", finish);
        signal.removeEventListener("abort", finish);
        resolve();
      };
      window.addEventListener("online", finish, { once: true });
      signal.addEventListener("abort", finish, { once: true });
    });
  }

  async function waitForJumpReady(get: SessionGet, viaSid: string, signal: AbortSignal): Promise<void> {
    const parent = get().tabs.find((t: Tab) => t.sessionId === viaSid);
    if (!parent) throw new Error("跳板会话已关闭，请先重新连接跳板");
    if (parent.status === "open") return;
    if (["failed", "closed"].includes(parent.status)) {
      await get().reconnectTab(parent.id);
      if (get().tabs.find((t: Tab) => t.sessionId === viaSid)?.status === "open") return;
    }
    await new Promise<void>((resolve, reject) => {
      let un = () => {};
      const onAbort = () => {
        clearTimeout(timer);
        un();
        reject(new Error("已取消重连"));
      };
      const timer = setTimeout(() => {
        signal.removeEventListener("abort", onAbort);
        un();
        reject(new Error("等待跳板重连超时"));
      }, 60_000);
      const check = () => {
        if (signal.aborted) {
          onAbort();
          return;
        }
        const cur = get().tabs.find((t: Tab) => t.sessionId === viaSid);
        if (!cur || cur.status === "closed" || cur.status === "failed") {
          clearTimeout(timer);
          signal.removeEventListener("abort", onAbort);
          un();
          reject(new Error(`跳板 ${parent.title} 未能恢复连接`));
        } else if (cur.status === "open") {
          clearTimeout(timer);
          signal.removeEventListener("abort", onAbort);
          un();
          resolve();
        }
      };
      signal.addEventListener("abort", onAbort, { once: true });
      un = store.subscribe(check);
      check();
    });
  }

  async function reconnect(get: SessionGet, _set: SessionSet, tab: Tab, signal: AbortSignal, attempt = 1) {
    const tabGone = () =>
      signal.aborted ||
      closing.has(tab.sessionId) ||
      !get().tabs.some((t: Tab) => t.sessionId === tab.sessionId);
    if (tabGone()) return; // tab 已被移除，中止（防僵尸会话）
    _set({
      tabs: get().tabs.map((t: Tab) =>
        t.sessionId === tab.sessionId
          ? {
              ...t,
              reconnectAttempt: attempt,
              maxReconnectAttempts: MAX_RECONNECT_ATTEMPTS,
              status: "reconnecting" as const,
            }
          : t,
      ),
    });
    await pauseAgent(tab);
    await waitUntilOnline(signal);
    if (tabGone()) return;
    await backoff(computeReconnectDelayMs(attempt), signal);
    if (tabGone()) return; // backoff 期间被手动关闭，中止
    await waitUntilOnline(signal);
    if (tabGone()) return;
    try {
      if (tab.viaSid) {
        await waitForJumpReady(get, tab.viaSid, signal);
        if (tabGone()) return;
      }
      diagnostic("reconnect-attempt", attempt);
      const epoch = exitEpochs.get(tab.sessionId) ?? 0;
      const latestTab = get().tabs.find((t: Tab) => t.sessionId === tab.sessionId) ?? tab;
      const autoTmux = !latestTab.persistent && readTerminalPrefs().autoTmux;
      const ack = await ipc.sessionOpen(
        tab.sessionId,
        "ssh",
        tab.hostId,
        undefined,
        tab.viaSid,
        undefined,
        tab.quick,
        latestTab.persistent,
        tab.hostIdentity,
        autoTmux,
      );
      if (tabGone()) {
        await ipc.sessionClose(tab.sessionId);
        return;
      }
      if (ack.status === "ok") {
        if (get().tabs.find((t: Tab) => t.sessionId === tab.sessionId)?.status === "closed") return;
        if ((exitEpochs.get(tab.sessionId) ?? 0) !== epoch) throw new Error("连接建立后立即断开");
        diagnostic("reconnect-ok", attempt);
        _set({
          tabs: get().tabs.map((t: Tab) =>
            t.sessionId === tab.sessionId
              ? {
                  ...t,
                  networkRecovery: false,
                  restoredPlaceholder: undefined,
                  reconnectAttempt: undefined,
                  maxReconnectAttempts: undefined,
                  persistent: ack.persistent ?? t.persistent,
                  transport: ack.transport ?? t.transport ?? "ssh",
                  singlePty: ack.singlePty === true,
                  status: "open" as const,
                }
              : t,
          ),
        });
        if (tab.hostId) scheduleAutoTunnels(tab.sessionId, tab.hostId);
      } else {
        // 自动重连期间不做完整指纹确认流，直接置失败并提示（用户可重新打开 tab）
        // 终态清理 exit 监听，与 openSshTab 失败路径对称
        exitUnlisteners.get(tab.sessionId)?.();
        exitUnlisteners.delete(tab.sessionId);
        fail(
          _set,
          {
            tabs: get().tabs.map((t: Tab) =>
              t.sessionId === tab.sessionId
                ? {
                    ...t,
                    networkRecovery: false,
                    reconnectAttempt: undefined,
                    maxReconnectAttempts: undefined,
                    status: "failed" as const,
                  }
                : t,
            ),
          },
          `自动重连被拒绝（${ack.status}）${ack.fingerprint ? `，服务器指纹：${ack.fingerprint}` : ""}`,
        );
      }
    } catch (e) {
      if (tabGone()) return;
      if (attempt >= MAX_RECONNECT_ATTEMPTS || /auth|认证|hostkey|指纹|凭据/i.test(errMsg(e))) {
        exitUnlisteners.get(tab.sessionId)?.();
        exitUnlisteners.delete(tab.sessionId);
        fail(
          _set,
          {
            tabs: get().tabs.map((t: Tab) =>
              t.sessionId === tab.sessionId
                ? {
                    ...t,
                    networkRecovery: t.networkRecovery && !/auth|认证|hostkey|指纹|凭据/i.test(errMsg(e)),
                    reconnectAttempt: undefined,
                    maxReconnectAttempts: undefined,
                    status: "failed" as const,
                  }
                : t,
            ),
          },
          `自动重连失败：${errMsg(e)}`,
        );
        return;
      }
      await reconnect(get, _set, tab, signal, attempt + 1);
    }
  }

  return {
    closing,
    reconnecting,
    exitUnlisteners,
    exitEpochs,
    pauseAgent,
    fail,
    watchExit,
    scheduleAutoTunnels,
    cancelAutoTunnel,
  };
}
