import type { StoreApi } from "zustand";
import { diagnostic } from "../../lib/diagnostics";
import { errMsg } from "../../lib/error";
import { ipc } from "../../lib/ipc";
import { jumpServer, jumpServerError, requestJumpServerLogin } from "../../lib/jumpServer";
import { shellParityIpc } from "../../lib/shellParityIpc";
import { useBroadcastStore } from "../../lib/broadcastInput";
import { readLastTerminalDirectory } from "../../lib/terminalContext";
import { readTerminalPrefs } from "../../lib/terminalPrefs";
import { waitForTerminalReady } from "../../lib/terminalReady";
import type { Host } from "../../lib/types";
import { hostIdentity } from "../../lib/workspace";
import { useAgentStore } from "../agent";
import { useToastStore } from "../toast";
import { insertTab, withoutTab } from "./layout";
import { createConnectionRecovery } from "./recovery";
import {
  keepsPersistentTabOnClose,
  type HostkeyPrompt,
  type SessionGet,
  type SessionSet,
  type SessionState,
  type Tab,
} from "./types";
export function createConnectionActions(
  set: SessionSet,
  get: SessionGet,
  store: StoreApi<SessionState>,
  nextId: () => string,
): Pick<
  SessionState,
  | "startPersistent"
  | "disconnectTab"
  | "endPersistent"
  | "cancelReconnect"
  | "reconnectTab"
  | "reconnectTabWithHost"
  | "openLocalTab"
  | "openJumpServerTab"
  | "openSshTab"
  | "cloneSshTab"
  | "closeTab"
  | "resolveHostkey"
> {
  const {
    closing,
    reconnecting,
    exitUnlisteners,
    exitEpochs,
    pauseAgent,
    fail,
    watchExit,
    scheduleAutoTunnels,
    cancelAutoTunnel,
  } = createConnectionRecovery(store);
  return {
    startPersistent: async (id) => {
      const t = get().tabs.find((t) => t.id === id);
      if (!t || t.kind !== "ssh") return;
      try {
        const host = t.quick
          ? ({ ...t.quick, id: 0, sort_order: 0 } as Host)
          : (await ipc.hostList()).find((h) => h.id === t.hostId);
        if (host) await get().openSshTab(host, t.viaSid, t.quick, false, `conch-${crypto.randomUUID()}`);
      } catch (e) {
        useToastStore.getState().push("error", errMsg(e));
      }
    },
    disconnectTab: async (id) => {
      const t = get().tabs.find((t) => t.id === id);
      if (!t) return;
      cancelAutoTunnel(t.sessionId);
      closing.add(t.sessionId);
      if (reconnecting.has(t.sessionId)) diagnostic("reconnect-cancelled", 1);
      reconnecting.get(t.sessionId)?.abort();
      try {
        await pauseAgent(t);
        await ipc.sessionClose(t.sessionId);
        exitUnlisteners.get(t.sessionId)?.();
        exitUnlisteners.delete(t.sessionId);
        const prompts = [get().hostkeyPrompt, ...get().hostkeyQueue].filter(
          (p): p is HostkeyPrompt => !!p && p.sid !== t.sessionId,
        );
        set({
          hostkeyPrompt: prompts[0] ?? null,
          hostkeyQueue: prompts.slice(1),
          tabs: get().tabs.map((x) =>
            x.id === id
              ? {
                  ...x,
                  status: "closed",
                  networkRecovery: false,
                  reconnectAttempt: undefined,
                  maxReconnectAttempts: undefined,
                  followShell: false,
                  shellPromptUser: undefined,
                  shellIdentityChanged: false,
                  resumeDirectory: readLastTerminalDirectory(x.sessionId) ?? x.resumeDirectory,
                }
              : x,
          ),
        });
      } catch (e) {
        if (get().tabs.some((x) => x.id === id && x.status === "reconnecting")) {
          set({
            tabs: get().tabs.map((x) =>
              x.id === id
                ? {
                    ...x,
                    status: "failed" as const,
                    networkRecovery: true,
                    reconnectAttempt: undefined,
                    maxReconnectAttempts: undefined,
                  }
                : x,
            ),
          });
        }
        useToastStore.getState().push("error", errMsg(e));
      } finally {
        closing.delete(t.sessionId);
      }
    },
    endPersistent: async (id) => {
      const t = get().tabs.find((t) => t.id === id);
      if (!t?.persistent || t.status !== "open") return;
      closing.add(t.sessionId);
      try {
        await ipc.sessionEndPersistent(t.sessionId, t.persistent);
        await get().disconnectTab(id);
        set({ tabs: get().tabs.map((x) => (x.id === id ? { ...x, persistent: undefined } : x)) });
      } catch (e) {
        useToastStore.getState().push("error", errMsg(e));
      } finally {
        closing.delete(t.sessionId);
      }
    },
    cancelReconnect: (id) => {
      const t = get().tabs.find((x) => x.id === id);
      if (!t) return;
      if (reconnecting.has(t.sessionId)) {
        diagnostic("reconnect-cancelled", 1);
        reconnecting.get(t.sessionId)?.abort();
        reconnecting.delete(t.sessionId);
      }
      set({
        tabs: get().tabs.map((x) =>
          x.id === id
            ? {
                ...x,
                status: x.status === "reconnecting" ? ("closed" as const) : x.status,
                networkRecovery: false,
                reconnectAttempt: undefined,
                maxReconnectAttempts: undefined,
              }
            : x,
        ),
      });
    },
    reconnectTab: async (id, force = false) => {
      const tab = get().tabs.find((t) => t.id === id);
      if (!tab || closing.has(tab.sessionId)) return;
      if (force && tab.status === "reconnecting") {
        reconnecting.get(tab.sessionId)?.abort();
        reconnecting.delete(tab.sessionId);
      } else if (!["closed", "failed"].includes(tab.status) || reconnecting.has(tab.sessionId)) {
        return;
      }
      if (tab.protocol === "jumpserver") {
        // 每次连接都需要重新登录并选择资产，不能回退到通用 SSH 重连。
        requestJumpServerLogin();
        return;
      }
      if (tab.restoreIssue) {
        useToastStore.getState().push("error", tab.restoreIssue);
        return;
      }
      const sid = tab.sessionId;
      const recovery = new AbortController();
      reconnecting.set(sid, recovery);
      const cancelled = () =>
        recovery.signal.aborted || !get().tabs.some((t) => t.id === id) || closing.has(sid);
      set({
        tabs: get().tabs.map((t) =>
          t.id === id
            ? {
                ...t,
                resumeDirectory: t.resumeDirectory ?? readLastTerminalDirectory(sid),
                restoredPlaceholder: undefined,
                reconnectAttempt: 1,
                maxReconnectAttempts: 1,
                status: "reconnecting" as const,
              }
            : t,
        ),
        lastError: null,
      });
      try {
        await pauseAgent(tab);
        if (cancelled()) return;
        if (tab.viaSid) {
          const parent = get().tabs.find((t) => t.sessionId === tab.viaSid);
          if (!parent) throw new Error("跳板会话已关闭，请先重新连接跳板");
          if (["failed", "closed"].includes(parent.status)) await get().reconnectTab(parent.id);
          if (get().tabs.find((t) => t.id === parent.id)?.status !== "open")
            throw new Error("请等待跳板连接成功后重试");
        }
        await waitForTerminalReady(sid);
        if (cancelled()) return;
        if (!exitUnlisteners.has(sid)) await watchExit(sid, set, get);
        if (cancelled()) {
          exitUnlisteners.get(sid)?.();
          exitUnlisteners.delete(sid);
          return;
        }
        const epoch = exitEpochs.get(sid) ?? 0;
        const autoTmux = tab.kind === "ssh" && !tab.persistent && readTerminalPrefs().autoTmux;
        const ack =
          tab.kind === "local" && tab.localProfile
            ? await ipc.sessionOpenLocal(sid, {
                profileShell: tab.localProfile.shell_path,
                profileArgs: tab.localProfile.args,
              })
            : await ipc.sessionOpen(
                sid,
                tab.kind,
                tab.hostId,
                undefined,
                tab.viaSid,
                undefined,
                tab.quick,
                tab.persistent,
                tab.hostIdentity,
                autoTmux,
              );
        if (cancelled()) {
          await ipc.sessionClose(sid);
          return;
        }
        if (ack.status === "hostkey_confirm" || ack.status === "hostkey_changed") {
          const prompt: HostkeyPrompt = {
            sid,
            hostId: tab.hostId ?? 0,
            viaSid: tab.viaSid,
            quick: tab.quick,
            fingerprint: ack.fingerprint ?? "",
            changed: ack.status === "hostkey_changed",
            hostLabel: tab.title,
            reconnect: true,
          };
          set(
            get().hostkeyPrompt
              ? { hostkeyQueue: [...get().hostkeyQueue, prompt] }
              : { hostkeyPrompt: prompt },
          );
          return;
        }
        if (ack.status !== "ok" || (exitEpochs.get(sid) ?? 0) !== epoch)
          throw new Error("连接建立后立即断开");
        set({
          tabs: get().tabs.map((t) =>
            t.id === id
              ? {
                  ...t,
                  networkRecovery: false,
                  restoredPlaceholder: undefined,
                  reconnectAttempt: undefined,
                  maxReconnectAttempts: undefined,
                  persistent: ack.persistent ?? t.persistent,
                  transport: ack.transport ?? t.transport ?? "ssh",
                  singlePty: ack.singlePty === true,
                  followShell: false,
                  shellPromptUser: undefined,
                  shellIdentityChanged: false,
                  status: "open" as const,
                }
              : t,
          ),
        });
        if (tab.kind === "ssh" && tab.hostId) scheduleAutoTunnels(sid, tab.hostId);
      } catch (e) {
        if (!cancelled()) {
          fail(
            set,
            {
              tabs: get().tabs.map((t) =>
                t.id === id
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
            `重新连接失败：${errMsg(e)}`,
          );
        }
      } finally {
        if (reconnecting.get(sid) === recovery) reconnecting.delete(sid);
      }
    },
    reconnectTabWithHost: async (id, host) => {
      const tab = get().tabs.find((t) => t.id === id);
      if (!tab || tab.kind !== "ssh" || tab.quick || closing.has(tab.sessionId)) return;
      if (tab.status === "open" || tab.status === "connecting" || tab.status === "reconnecting") {
        await get().disconnectTab(id);
      }
      const latest = get().tabs.find((t) => t.id === id);
      if (!latest || !["closed", "failed"].includes(latest.status)) return;
      set({
        tabs: get().tabs.map((x) =>
          x.id === id
            ? {
                ...x,
                title: host.alias,
                hostIdentity: hostIdentity(host),
                restoreIssue: undefined,
                followShell: false,
                shellPromptUser: undefined,
                shellIdentityChanged: false,
              }
            : x,
        ),
      });
      await get().reconnectTab(id, true);
    },
    openLocalTab: async (placement = false, profile) => {
      const sid = crypto.randomUUID();
      const tab: Tab = {
        id: nextId(),
        title: profile?.name || "本地",
        sessionId: sid,
        kind: "local",
        status: "connecting",
        view: "shell",
        ...(profile ? { localProfile: profile } : {}),
      };
      if (!(await insertTab(tab, placement, set, get))) return;
      try {
        // Tauri event 不缓冲：必须等终端输出和 exit 监听都就绪后再启动 PTY。
        await Promise.all([watchExit(sid, set, get), waitForTerminalReady(sid)]);
        if (!get().tabs.some((t) => t.sessionId === sid)) return;
        const ack = profile
          ? await ipc.sessionOpenLocal(sid, { profileShell: profile.shell_path, profileArgs: profile.args })
          : await ipc.sessionOpen(sid, "local");
        if (closing.has(sid) || !get().tabs.some((t) => t.sessionId === sid)) {
          await ipc.sessionClose(sid);
          return;
        }
        if (ack.status !== "ok") throw new Error("unexpected ack");
        set({
          tabs: get().tabs.map((t) =>
            t.sessionId === sid && t.status === "connecting"
              ? { ...t, networkRecovery: false, status: "open" as const }
              : t,
          ),
        });
      } catch (e) {
        exitUnlisteners.get(sid)?.();
        exitUnlisteners.delete(sid);
        if (!get().tabs.some((t) => t.sessionId === sid)) return;
        exitEpochs.delete(sid);
        fail(set, withoutTab(get(), tab.id), errMsg(e));
      }
    },
    openSshTab: async (host, viaSid, quick, placement = false, persistent) => {
      const trimmedChain = (host.jump_host_ids ?? "").trim();
      const hasHeadlessJumpChain = trimmedChain.length > 0 && trimmedChain !== "[]";
      if (!viaSid && !hasHeadlessJumpChain && host.jump_host_id) {
        try {
          const all = await ipc.hostList();
          const chain: Host[] = [];
          const seen = new Set([host.id]);
          let next: number | null | undefined = host.jump_host_id;
          while (next) {
            if (seen.has(next) || seen.size >= 8) throw new Error("跳板配置存在循环或超过 8 层");
            seen.add(next);
            const parent = all.find((h) => h.id === next);
            if (!parent) throw new Error("跳板主机不存在，请编辑连接配置");
            chain.unshift(parent);
            next = parent.jump_host_id;
          }
          let via: string | undefined;
          for (const parent of chain) {
            let tab = get().tabs.find(
              (t) =>
                t.hostId === parent.id &&
                t.viaSid === via &&
                ["open", "connecting", "reconnecting"].includes(t.status),
            );
            if (!tab) {
              await get().openSshTab(parent, via);
              tab = get().tabs.find(
                (t) =>
                  t.hostId === parent.id &&
                  t.viaSid === via &&
                  ["open", "connecting", "reconnecting"].includes(t.status),
              );
            }
            if (!tab) throw new Error(`跳板 ${parent.alias} 连接失败`);
            const sid = tab.sessionId;
            await new Promise<void>((resolve, reject) => {
              let un = () => {};
              const timer = setTimeout(() => {
                un();
                reject(new Error("等待跳板连接超时，请完成指纹确认后重试"));
              }, 120_000);
              const check = () => {
                const current = get().tabs.find((t) => t.sessionId === sid);
                if (current?.status === "connecting" || current?.status === "reconnecting") return;
                clearTimeout(timer);
                un();
                if (current?.status === "open") resolve();
                else reject(new Error(`跳板 ${parent.alias} 已断开或被关闭`));
              };
              un = store.subscribe(check);
              check();
            });
            via = sid;
          }
          await get().openSshTab(host, via, quick, placement, persistent);
        } catch (e) {
          fail(set, {}, errMsg(e));
        }
        return;
      }
      // 仅合并尚未完成的连接（包括指纹确认），已连上的主机允许再开独立会话。
      const existing = get().tabs.find(
        (t) =>
          placement === false &&
          !persistent &&
          !t.persistent &&
          !quick &&
          !t.quick &&
          t.kind === "ssh" &&
          t.hostId === host.id &&
          t.viaSid === viaSid &&
          ["connecting", "reconnecting", "failed", "closed"].includes(t.status),
      );
      if (existing) {
        get().setActive(existing.id);
        if (["failed", "closed"].includes(existing.status)) await get().reconnectTab(existing.id);
        const refreshed = get().tabs.find((t) => t.id === existing.id);
        return refreshed && refreshed.status === "open" ? refreshed.id : null;
      }
      const sid = crypto.randomUUID();
      const proto = host.protocol === "telnet" || host.protocol === "serial" ? host.protocol : "ssh";
      const tab: Tab = {
        id: nextId(),
        title: viaSid ? `${host.alias} ↗` : host.alias,
        sessionId: sid,
        kind: "ssh",
        protocol: proto,
        encoding: host.encoding || "UTF-8",
        backspaceSequence: host.backspace_sequence === "BS" ? "bs" : "del",
        disableMonitoring: Boolean(host.disable_monitoring),
        hostId: quick ? undefined : host.id,
        hostIdentity: quick ? undefined : hostIdentity(host),
        quick,
        viaSid,
        persistent,
        status: "connecting",
        view: "shell",
      };
      if (!(await insertTab(tab, placement, set, get))) return null;
      try {
        await Promise.all([watchExit(sid, set, get), waitForTerminalReady(sid)]);
        if (!get().tabs.some((t) => t.sessionId === sid)) return null;
        const autoTmux = !persistent && readTerminalPrefs().autoTmux;
        const ack = await ipc.sessionOpen(
          sid,
          "ssh",
          host.id,
          undefined,
          viaSid,
          undefined,
          quick,
          persistent,
          quick ? undefined : hostIdentity(host),
          autoTmux,
        );
        if (closing.has(sid) || !get().tabs.some((t) => t.sessionId === sid)) {
          await ipc.sessionClose(sid);
          return null;
        }
        if (ack.status === "hostkey_confirm" || ack.status === "hostkey_changed") {
          const prompt = {
            sid,
            hostId: host.id,
            viaSid,
            quick,
            fingerprint: ack.fingerprint ?? "",
            changed: ack.status === "hostkey_changed",
            hostLabel: `${host.alias} (${host.host}:${host.port})${viaSid ? " · 经 SSH 跳板" : ""}`,
          };
          // Parallel connections must never replace another host's trust decision.
          set(
            get().hostkeyPrompt
              ? { hostkeyQueue: [...get().hostkeyQueue, prompt] }
              : { hostkeyPrompt: prompt },
          );
          return null; // tab 保持 connecting，等用户裁决
        }
        if (ack.status !== "ok") throw new Error(`连接失败（${ack.status}）`);
        set({
          tabs: get().tabs.map((t) =>
            t.sessionId === sid && t.status === "connecting"
              ? {
                  ...t,
                  networkRecovery: false,
                  persistent: ack.persistent ?? t.persistent,
                  transport: ack.transport ?? t.transport ?? "ssh",
                  singlePty: ack.singlePty === true,
                  followShell: false,
                  shellPromptUser: undefined,
                  shellIdentityChanged: false,
                  status: "open" as const,
                }
              : t,
          ),
        });
        if (host.id > 0) scheduleAutoTunnels(sid, host.id);
        return get().tabs.some((t) => t.id === tab.id && t.status === "open") ? tab.id : null;
      } catch (e) {
        exitUnlisteners.get(sid)?.();
        exitUnlisteners.delete(sid);
        if (!get().tabs.some((t) => t.sessionId === sid)) return null;
        fail(
          set,
          { tabs: get().tabs.map((t) => (t.sessionId === sid ? { ...t, status: "failed" as const } : t)) },
          errMsg(e),
        );
        return null;
      }
    },
    openJumpServerTab: async (connection) => {
      const sid = `jms:${crypto.randomUUID()}`;
      // 一次性登录句柄只保留在当前调用内，不进入标签、工作区或主机记录。
      const tab: Tab = {
        id: nextId(),
        sessionId: sid,
        kind: "ssh",
        protocol: "jumpserver",
        title: `${connection.asset.label} · ${connection.account.label}`,
        status: "connecting",
        view: "shell",
        singlePty: true,
        disableMonitoring: true,
      };
      const abandoned = () => closing.has(sid) || !get().tabs.some((t) => t.sessionId === sid);
      let consumed = false;
      try {
        if (!(await insertTab(tab, false, set, get))) return;
        await Promise.all([watchExit(sid, set, get), waitForTerminalReady(sid)]);
        if (abandoned()) return;
        await jumpServer.open(sid, connection);
        consumed = true;
        if (abandoned()) {
          await ipc.sessionClose(sid);
          return;
        }
        set({
          tabs: get().tabs.map((t) =>
            t.sessionId === sid && t.status === "connecting" ? { ...t, status: "open" as const } : t,
          ),
        });
      } catch (error) {
        exitUnlisteners.get(sid)?.();
        exitUnlisteners.delete(sid);
        if (!abandoned()) {
          fail(
            set,
            { tabs: get().tabs.map((t) => (t.sessionId === sid ? { ...t, status: "failed" as const } : t)) },
            jumpServerError(error),
          );
        }
      } finally {
        if (!consumed) await jumpServer.logout(connection.handle);
      }
    },
    cloneSshTab: async (sourceTabId, placement = false) => {
      const source = get().tabs.find((t) => t.id === sourceTabId);
      if (
        !source ||
        source.kind !== "ssh" ||
        source.status !== "open" ||
        (source.protocol && source.protocol !== "ssh")
      ) {
        return;
      }
      const sid = crypto.randomUUID();
      const cwd = readLastTerminalDirectory(source.sessionId)?.path;
      const tab: Tab = {
        id: nextId(),
        title: source.title,
        sessionId: sid,
        kind: "ssh",
        protocol: "ssh",
        encoding: source.encoding || "UTF-8",
        backspaceSequence: source.backspaceSequence || "del",
        disableMonitoring: source.disableMonitoring,
        hostId: source.hostId,
        hostIdentity: source.hostIdentity,
        quick: source.quick,
        viaSid: source.viaSid,
        status: "connecting",
        view: "shell",
      };
      if (!(await insertTab(tab, placement, set, get))) return;
      try {
        await Promise.all([watchExit(sid, set, get), waitForTerminalReady(sid)]);
        if (!get().tabs.some((t) => t.sessionId === sid)) return;
        await shellParityIpc.sessionCloneSsh(source.sessionId, sid, undefined, undefined, cwd);
        if (closing.has(sid) || !get().tabs.some((t) => t.sessionId === sid)) {
          await ipc.sessionClose(sid);
          return;
        }
        set({
          tabs: get().tabs.map((t) =>
            t.sessionId === sid && t.status === "connecting"
              ? { ...t, networkRecovery: false, transport: "ssh", status: "open" as const }
              : t,
          ),
        });
      } catch (e) {
        exitUnlisteners.get(sid)?.();
        exitUnlisteners.delete(sid);
        if (!get().tabs.some((t) => t.sessionId === sid)) return;
        fail(
          set,
          { tabs: get().tabs.map((t) => (t.sessionId === sid ? { ...t, status: "failed" as const } : t)) },
          errMsg(e),
        );
      }
    },
    closeTab: async (id) => {
      const tab = get().tabs.find((t) => t.id === id);
      if (!tab) return;
      if (keepsPersistentTabOnClose(tab)) {
        await get().disconnectTab(id);
        return;
      }
      cancelAutoTunnel(tab.sessionId);
      if (closing.has(tab.sessionId)) return;
      closing.add(tab.sessionId);
      if (reconnecting.has(tab.sessionId)) diagnostic("reconnect-cancelled", 1);
      reconnecting.get(tab.sessionId)?.abort();
      try {
        await ipc.sessionClose(tab.sessionId);
      } catch (e) {
        closing.delete(tab.sessionId);
        if (get().tabs.some((x) => x.id === id && x.status === "reconnecting")) {
          set({
            tabs: get().tabs.map((x) =>
              x.id === id ? { ...x, status: "failed" as const, networkRecovery: true } : x,
            ),
          });
        }
        useToastStore.getState().push("error", `关闭失败：${errMsg(e)}`);
        return;
      }
      exitUnlisteners.get(tab.sessionId)?.();
      exitUnlisteners.delete(tab.sessionId);
      useAgentStore.getState().detach(id);
      useBroadcastStore.getState().clearTabGroup(id);
      const prompts = [get().hostkeyPrompt, ...get().hostkeyQueue].filter(
        (p): p is HostkeyPrompt => !!p && p.sid !== tab.sessionId,
      );
      set({ hostkeyPrompt: prompts[0] ?? null, hostkeyQueue: prompts.slice(1) });
      set(withoutTab(get(), id));
      exitEpochs.delete(tab.sessionId);
      closing.delete(tab.sessionId);
    },
    resolveHostkey: async (accept) => {
      const p = get().hostkeyPrompt;
      if (!p) return;
      set({ hostkeyPrompt: get().hostkeyQueue[0] ?? null, hostkeyQueue: get().hostkeyQueue.slice(1) });
      const sid = p.sid;
      if (
        closing.has(sid) ||
        !get().tabs.some((t) => t.sessionId === sid && ["connecting", "reconnecting"].includes(t.status))
      )
        return;
      if (!accept) {
        exitUnlisteners.get(sid)?.();
        exitUnlisteners.delete(sid);
        const tab = get().tabs.find((t) => t.sessionId === sid);
        exitEpochs.delete(sid);
        if (tab)
          fail(
            set,
            p.reconnect
              ? {
                  tabs: get().tabs.map((t) =>
                    t.id === tab.id ? { ...t, networkRecovery: false, status: "failed" as const } : t,
                  ),
                }
              : withoutTab(get(), tab.id),
            "已拒绝服务器指纹",
          );
        return;
      }
      const recovery = new AbortController();
      reconnecting.set(sid, recovery);
      try {
        const epoch = exitEpochs.get(sid) ?? 0;
        const curTab = get().tabs.find((t) => t.sessionId === p.sid);
        const autoTmux = !curTab?.persistent && readTerminalPrefs().autoTmux;
        const ack = await ipc.sessionOpen(
          sid,
          "ssh",
          p.hostId,
          true,
          p.viaSid,
          p.fingerprint,
          p.quick,
          curTab?.persistent,
          curTab?.hostIdentity,
          autoTmux,
        );
        if (recovery.signal.aborted || closing.has(sid) || !get().tabs.some((t) => t.sessionId === sid)) {
          await ipc.sessionClose(sid);
          return;
        }
        if (ack.status !== "ok") {
          throw new Error(
            `连接被拒绝（${ack.status}）${ack.fingerprint ? `，服务器指纹：${ack.fingerprint}` : ""}`,
          );
        }
        if ((exitEpochs.get(sid) ?? 0) !== epoch) throw new Error("连接建立后立即断开");
        set({
          tabs: get().tabs.map((t) =>
            t.sessionId === sid && ["connecting", "reconnecting"].includes(t.status)
              ? {
                  ...t,
                  networkRecovery: false,
                  restoredPlaceholder: undefined,
                  reconnectAttempt: undefined,
                  maxReconnectAttempts: undefined,
                  persistent: ack.persistent ?? t.persistent,
                  transport: ack.transport ?? t.transport ?? "ssh",
                  singlePty: ack.singlePty === true,
                  followShell: false,
                  shellPromptUser: undefined,
                  shellIdentityChanged: false,
                  status: "open" as const,
                }
              : t,
          ),
        });
        if (p.hostId > 0) scheduleAutoTunnels(sid, p.hostId);
      } catch (e) {
        if (recovery.signal.aborted) return;
        exitUnlisteners.get(sid)?.();
        exitUnlisteners.delete(sid);
        if (!get().tabs.some((t) => t.sessionId === sid)) return;
        fail(
          set,
          {
            tabs: get().tabs.map((t) => (t.sessionId === sid ? { ...t, status: "failed" as const } : t)),
          },
          errMsg(e),
        );
      } finally {
        reconnecting.delete(sid);
      }
    },
  };
}
