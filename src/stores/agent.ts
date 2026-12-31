// Agent store: the React-facing API. The loop itself lives in lib/agent/*:
//   turn.ts     starts a user request (context, provider, task)
//   events.ts   one model round and its streamed events
//   execute.ts  dispatches an approved step and continues the loop
//   persist.ts  durable conversation records
import { create } from "zustand";
import { listen } from "@tauri-apps/api/event";
import { ipc } from "../lib/ipc";
import type { StreamEvent } from "../lib/types";
import type { FeedbackRecord } from "../lib/agentContext";
import { useToastStore } from "./toast";
import {
  attachments,
  ctxs,
  errMsg,
  initialState,
  recipientLabel,
  unlisteners,
  type AgentStore,
  type Kit,
} from "../lib/agent/runtime";
import { installPersistence, rebuildConversation } from "../lib/agent/persist";
import { installEvents } from "../lib/agent/events";
import { installExecution } from "../lib/agent/execute";
import { startTurn } from "../lib/agent/turn";
import { addMemory, loadMemories } from "../lib/agentMemory";

export type { Entry } from "../lib/agentContext";
export type { AgentPhase, AgentState, AgentTab } from "../lib/agent/runtime";
export { flushAgentPersistence } from "../lib/agent/runtime";

function parseProviderModel(provider: string | null | undefined, fallback = "unknown"): string {
  if (!provider) return fallback;
  try {
    return JSON.parse(provider).model ?? fallback;
  } catch {
    return fallback;
  }
}

export const useAgentStore = create<AgentStore>((set, get) => {
  const kit = {
    get,
    set,
    patch: (tabId, p) => {
      const cur = get().byTab[tabId];
      if (!cur) return;
      set({ byTab: { ...get().byTab, [tabId]: { ...cur, ...p } } });
    },
  } as Kit;
  installPersistence(kit);
  installEvents(kit);
  installExecution(kit);
  const { patch } = kit;

  return {
    byTab: {},

    // 挂载：读配置 + 监听 llm://<sid>（同 sid 且状态仍在时幂等，⌘I 切换保活整段对话）。
    // 延迟到首条消息落库，挂载空视图不创建空会话。
    attach: async (tabId, tab) => {
      const pending = attachments.get(tabId);
      if (pending?.sid === tab.sessionId) return pending.promise;
      const existing = ctxs.get(tabId);
      if (existing && existing.sid === tab.sessionId && get().byTab[tabId]) return;
      const loading = { sid: tab.sessionId, promise: Promise.resolve() };
      attachments.set(tabId, loading);
      loading.promise = (async () => {
        // 同一标签重连时立即作废旧会话的在途审批，不等新配置读取完成。
        if (existing && existing.sid !== tab.sessionId) {
          existing.turn++;
          existing.requestId = undefined;
          existing.pendingVerdict = null;
          patch(tabId, { phase: "stopping", pendingTool: null, verdict: null });
        }
        unlisteners.get(tabId)?.();
        unlisteners.delete(tabId);

        // agent.restore 缺省 on：off 时整个会话不落库（无 db 会话、无消息持久化）
        let mode: "manual" | "auto" = "manual";
        let model = "unknown";
        let provider: string | null = null;
        let restore = true;
        try {
          if ((await ipc.agentPolicyEffective(tab.sessionId)).mode !== "confirm") mode = "auto";
          provider = await ipc.settingsGet("provider.default");
          if (provider) model = JSON.parse(provider).model ?? model;
          restore = (await ipc.settingsGet("agent.restore")) !== "off";
        } catch {
          /* 读不到配置按默认值走 */
        }
        if (attachments.get(tabId) !== loading) return;

        ctxs.set(tabId, {
          sid: tab.sessionId,
          tab,
          kind: tab.kind,
          hostLabel: tab.title,
          hostId: tab.hostId ?? 0,
          cwd: null,
          targetId: tab.agentTarget ?? "host",
          mode,
          model,
          provider,
          historyStart: 0,
          restore,
          dbReady: null,
          pendingVerdict: null,
          turn: 0,
          persistQueue: Promise.resolve(),
        });
        const context = ctxs.get(tabId)!;
        // dbSessionId 起 null，延迟到首条消息落库时落定
        const targetId = context.targetId;
        set({
          byTab: {
            ...get().byTab,
            [tabId]: {
              ...initialState(mode),
              model,
              recipient: recipientLabel(provider),
              ...(targetId !== "host"
                ? {
                    target: {
                      id: targetId,
                      label: `Docker ${targetId.slice(0, 12)} · 待重新核实`,
                      user: "",
                      generation: 0,
                    },
                  }
                : {}),
            },
          },
        });
        if (targetId !== "host") {
          try {
            const target = await ipc.agentTargetSelect(tab.sessionId, targetId);
            if (ctxs.get(tabId) === context) patch(tabId, { target });
          } catch (e) {
            if (ctxs.get(tabId) === context)
              patch(tabId, {
                phase: "paused",
                pauseReason: `容器目标未核实：${errMsg(e)}。请重新选择目标。`,
              });
          }
        }
        if (ctxs.get(tabId) !== context) return;

        const un = await listen(`llm://${tab.sessionId}`, (e) => {
          if (ctxs.get(tabId) !== context) return;
          // Tauri 2 listen 回调收到的是已反序列化对象；仅当载荷确实是字符串才 JSON.parse
          let payload: StreamEvent;
          try {
            payload = (typeof e.payload === "string" ? JSON.parse(e.payload) : e.payload) as StreamEvent;
          } catch {
            return;
          }
          kit.routeEvent(tabId, payload);
        });
        // listen 迟到 resolve 期间可能已重挂：仅当 ctx 仍是本次会话才保留监听
        if (ctxs.get(tabId) === context) unlisteners.set(tabId, un);
        else un();
      })();
      try {
        await loading.promise;
      } finally {
        if (attachments.get(tabId) === loading) attachments.delete(tabId);
      }
    },

    selectTarget: async (tabId, id) => {
      const ctx = ctxs.get(tabId),
        st = get().byTab[tabId];
      if (!ctx || !st || !["idle", "paused"].includes(st.phase))
        throw new Error("请先停止当前任务，再切换执行目标");
      patch(tabId, { phase: "thinking" });
      try {
        const target = await ipc.agentTargetSelect(ctx.sid, id);
        if (ctxs.get(tabId) !== ctx) return;
        ctx.targetId = target.id;
        ctx.cwd = null;
        ctx.directorySource = undefined;
        ctx.recovering = false;
        patch(tabId, { target, phase: "idle", context: undefined, task: undefined, pauseReason: undefined });
      } catch (e) {
        if (ctxs.get(tabId) === ctx) patch(tabId, { phase: st.phase });
        throw e;
      }
    },

    chooseProvider: async (tabId, carry) => {
      const ctx = ctxs.get(tabId),
        st = get().byTab[tabId];
      const pending = ctx?.pendingProvider;
      if (!ctx || !st || !pending || !["idle", "paused"].includes(st.phase)) return;
      ctx.pendingProvider = undefined;
      patch(tabId, { recipientPrompt: undefined });
      if (carry === null) return;
      if (!carry) {
        ctx.historyStart = st.entries.length;
        ctx.autoCompactAttemptedAtEntry = undefined;
        ctx.overflowCompactAttempted = false;
        ctx.recovering = false;
        patch(tabId, { task: undefined, historyStart: ctx.historyStart });
      }
      ctx.provider = pending.provider;
      ctx.model = parseProviderModel(pending.provider, ctx.model);
      ctx.recipientSaved = true;
      kit.persistEntry(tabId, { kind: "recipient", provider: ctx.provider, entryStart: ctx.historyStart });
      patch(tabId, { recipient: recipientLabel(ctx.provider), model: ctx.model });
      await get().send(tabId, pending.tab, pending.text, pending.context);
    },

    chooseProject: async (tabId, id) => {
      const ctx = ctxs.get(tabId),
        st = get().byTab[tabId],
        pending = ctx?.pendingProject;
      if (!ctx || !st?.projectPrompt || !pending || !["idle", "paused"].includes(st.phase)) return;
      if (id !== null && !st.projectPrompt.candidates.some((p) => p.id === id)) return;
      ctx.pendingProject = undefined;
      patch(tabId, { projectPrompt: undefined });
      if (id !== null)
        await get().send(tabId, pending.tab, pending.text, { ...pending.context, projectId: id });
    },

    send: (tabId, tab, text, suppliedContext) => startTurn(kit, tabId, tab, text, suppliedContext),

    removeQueued: (tabId, index) => {
      const st = get().byTab[tabId];
      if (!st?.queued?.length) return;
      const next = st.queued.filter((_, i) => i !== index);
      patch(tabId, { queued: next.length ? next : undefined });
    },

    steerNow: async (tabId, tab, text) => {
      const trimmed = text.trim();
      if (!trimmed) return;
      if (trimmed.length > 8000) {
        useToastStore.getState().push("error", "单条指令最多 8000 字符，请缩小范围或使用终端选区附件");
        return;
      }
      if (!ctxs.has(tabId)) await get().attach(tabId, tab);
      const st = get().byTab[tabId];
      const ctx = ctxs.get(tabId);
      if (!st || !ctx || ctx.sid !== tab.sessionId) return;
      const turn = ctx.turn;

      // 1. Waiting for approval: reject/ignore the pending proposal and inject user guidance in one round.
      if (st.phase === "awaiting_approval") {
        if (st.pendingTool) {
          const decided = await kit.commitDecision(tabId, "rejected");
          if (!decided || get().byTab[tabId]?.pendingTool !== decided.tool) return;
          patch(tabId, {
            pendingTool: null,
            verdict: null,
            phase: "thinking",
            streamText: "",
            streamReasoning: "",
          });
          try {
            await ipc.auditReject(ctx.sid, decided.tool.command, get().byTab[tabId]?.dbSessionId);
          } catch {
            /* 审计写入失败不阻断用户引导 */
          }
          if (ctxs.get(tabId) !== ctx || ctx.turn !== turn) return;
          kit.pushEntry(tabId, { kind: "user", text: trimmed });
          await kit.chat(tabId);
          return;
        }
        if (st.pendingMemory) {
          const mem = st.pendingMemory;
          patch(tabId, { pendingMemory: undefined, phase: "thinking", streamText: "", streamReasoning: "" });
          kit.pushEntry(tabId, {
            kind: "intent",
            title: `保存记忆：${mem.title}`,
            command: `memory_propose(${mem.kind})`,
            explanation: mem.content,
            ...(mem.replay ? { replay: mem.replay } : {}),
            level: "safe",
            outcome: "rejected",
          });
          kit.pushEntry(tabId, { kind: "user", text: trimmed });
          await kit.chat(tabId);
          return;
        }
      }

      // 2. Actively thinking or executing: interrupt immediately and send steering instruction.
      if (st.phase === "thinking" || st.phase === "executing") {
        patch(tabId, { queued: undefined });
        await get().stop(tabId);
        if (ctxs.get(tabId) !== ctx) return;
        await get().send(tabId, tab, trimmed);
        return;
      }

      // 3. Idle / paused: send directly.
      await get().send(tabId, tab, trimmed);
    },

    listSessions: async (tabId) => {
      const ctx = ctxs.get(tabId);
      if (!ctx) return [];
      try {
        const rows = await ipc.agentSessionsList(ctx.sid);
        const list = Array.isArray(rows) ? rows : [];
        if (ctxs.get(tabId) === ctx) patch(tabId, { sessions: list });
        return list;
      } catch {
        return get().byTab[tabId]?.sessions ?? [];
      }
    },

    newSession: async (tabId, tab) => {
      if (!ctxs.has(tabId)) await get().attach(tabId, tab);
      const st = get().byTab[tabId];
      const ctx = ctxs.get(tabId);
      if (!st || !ctx) return;
      if (!["idle", "paused"].includes(st.phase)) {
        await get().stop(tabId);
      }
      if (ctxs.get(tabId) !== ctx) return;
      ctx.turn += 1;
      ctx.savedSessionId = undefined;
      ctx.dbReady = null;
      ctx.historyStart = 0;
      ctx.autoCompactAttemptedAtEntry = undefined;
      ctx.overflowCompactAttempted = false;
      ctx.recipientSaved = false;
      ctx.recovering = false;
      ctx.requestId = undefined;
      ctx.reply = undefined;
      ctx.pendingVerdict = null;
      ctx.pendingProvider = undefined;
      ctx.pendingProject = undefined;
      ctx.planCorrections = 0;
      ctx.batchPending = false;
      ctx.decidingTool = null;
      const cur = get().byTab[tabId];
      if (cur?.readonlyAuto) void ipc.agentSessionReadonlyAutoSet(ctx.sid, false).catch(() => {});
      patch(tabId, {
        ...initialState(ctx.mode),
        model: ctx.model,
        readonlyAuto: false,
        historyStart: 0,
        recipient: cur?.recipient ?? recipientLabel(ctx.provider),
        target: cur?.target,
        sessions: cur?.sessions,
        sessionResetCount: (cur?.sessionResetCount ?? 0) + 1,
      });
      void get().listSessions(tabId);
    },

    switchSession: async (tabId, tab, sessionId) => {
      if (!ctxs.has(tabId)) await get().attach(tabId, tab);
      const st = get().byTab[tabId];
      const ctx = ctxs.get(tabId);
      if (!st || !ctx) return;
      if (st.dbSessionId === sessionId && st.entries.length > 0) return;
      if (!["idle", "paused"].includes(st.phase)) {
        await get().stop(tabId);
      }
      if (ctxs.get(tabId) !== ctx) return;
      const turn = ctx.turn + 1;
      ctx.turn = turn;
      try {
        const verifiedId = await ipc.agentSessionLatest(ctx.sid, sessionId);
        if (verifiedId == null) {
          useToastStore.getState().push("error", "未找到该历史会话");
          return;
        }
        const rows = await ipc.agentMessagesList(verifiedId);
        if (ctxs.get(tabId) !== ctx || ctx.turn !== turn) return;
        const lastUser = rows
          .map((row) => {
            try {
              return JSON.parse(row.content_json);
            } catch {
              return null;
            }
          })
          .filter((row) => row?.kind === "user")
          .pop();
        if (
          lastUser?.context?.executionScope &&
          lastUser.context.executionScope !== (await ipc.sessionProjectScope(ctx.sid, ctx.targetId))
        ) {
          throw new Error("对话保存的服务器身份或容器目标与当前连接不同，未载入；请连接原目标后重试。");
        }
        if (ctxs.get(tabId) !== ctx || ctx.turn !== turn) return;
        const rebuilt = rebuildConversation(rows);
        ctx.provider = rebuilt.provider ?? ctx.provider;
        ctx.model = parseProviderModel(ctx.provider, ctx.model);
        ctx.historyStart = rebuilt.historyStart;
        ctx.autoCompactAttemptedAtEntry = undefined;
        ctx.overflowCompactAttempted = false;
        ctx.recipientSaved = rebuilt.recipientSaved;
        ctx.savedSessionId = verifiedId;
        ctx.dbReady = null;
        ctx.recovering = false;
        ctx.requestId = undefined;
        ctx.reply = undefined;
        ctx.pendingVerdict = null;
        ctx.pendingProvider = undefined;
        ctx.pendingProject = undefined;
        ctx.planCorrections = 0;
        ctx.batchPending = false;
        ctx.decidingTool = null;
        let task = rebuilt.task;
        if (task && task.status !== "finished") task = { ...task, status: "paused", recoveryRequired: true };
        const cur = get().byTab[tabId];
        if (cur?.readonlyAuto) void ipc.agentSessionReadonlyAutoSet(ctx.sid, false).catch(() => {});
        patch(tabId, {
          ...initialState(ctx.mode),
          model: ctx.model,
          readonlyAuto: false,
          historyStart: rebuilt.historyStart,
          entries: rebuilt.entries,
          recipient: recipientLabel(ctx.provider),
          dbSessionId: verifiedId,
          target: cur?.target,
          sessions: cur?.sessions,
          ...(task ? { task } : {}),
        });
      } catch (e) {
        useToastStore.getState().push("error", `切换会话失败：${errMsg(e)}`);
      }
    },

    deleteSession: async (tabId, tab, sessionId) => {
      const ctx = ctxs.get(tabId);
      const st = get().byTab[tabId];
      if (!ctx || !st) return;
      try {
        await ipc.agentSessionDelete(ctx.sid, sessionId);
        if (st.dbSessionId === sessionId) {
          await get().newSession(tabId, tab);
        } else {
          await get().listSessions(tabId);
        }
      } catch (e) {
        useToastStore.getState().push("error", `删除会话失败：${errMsg(e)}`);
      }
    },

    renameSession: async (tabId, sessionId, title) => {
      const ctx = ctxs.get(tabId);
      if (!ctx) return;
      try {
        await ipc.agentSessionRename(ctx.sid, sessionId, title.trim());
        await get().listSessions(tabId);
      } catch (e) {
        useToastStore.getState().push("error", `重命名失败：${errMsg(e)}`);
      }
    },

    setReadonlyAuto: async (tabId, enabled) => {
      const ctx = ctxs.get(tabId);
      const st = get().byTab[tabId];
      if (!ctx || !st) return;
      try {
        const applied = await ipc.agentSessionReadonlyAutoSet(ctx.sid, enabled);
        if (ctxs.get(tabId) === ctx) {
          patch(tabId, { readonlyAuto: applied });
          useToastStore
            .getState()
            .push(
              "success",
              applied ? "已开启本会话「只读免审批」（变更与高危命令仍需确认）" : "已关闭本会话「只读免审批」",
            );
        }
      } catch (e) {
        useToastStore.getState().push("error", `切换只读免审批失败：${errMsg(e)}`);
      }
    },

    compactSession: async (tabId, _tab) => {
      await kit.compactContext(tabId, "manual");
    },

    resume: async (tabId, tab) => {
      const st = get().byTab[tabId];
      const ctx = ctxs.get(tabId);
      if (
        !ctx ||
        ctx.sid !== tab.sessionId ||
        !st?.task ||
        st.task.status !== "paused" ||
        !["idle", "paused"].includes(st.phase)
      )
        return;
      if (st.task.operation && !["verified", "rolled-back"].includes(st.task.operation.stage)) {
        await kit.prepareOperationStep(
          tabId,
          st.task.operation.rollbackStarted ||
            ["rolling-back", "rollback-verifying"].includes(st.task.operation.stage)
            ? "rollback-verify"
            : "verify",
        );
        return;
      }
      ctx.recovering = true;
      await get().send(
        tabId,
        tab,
        `继续此前任务。先只读核实当前环境与上次操作的实际状态，再根据结果继续；不要重复执行结果未知的变更。原任务：${st.task.goal.slice(0, 7000)}`,
      );
    },

    rollback: async (tabId) => {
      const st = get().byTab[tabId];
      if (!st || !["idle", "paused"].includes(st.phase) || st.task?.operation?.stage !== "failed") return;
      await kit.prepareOperationStep(tabId, "rollback");
    },

    confirmMemory: async (tabId, accept) => {
      const st = get().byTab[tabId];
      const ctx = ctxs.get(tabId);
      const mem = st?.pendingMemory;
      if (!st || !ctx || !mem || st.phase !== "awaiting_approval") return;
      patch(tabId, { pendingMemory: undefined, phase: "thinking" });
      try {
        if (accept) {
          await addMemory({
            kind: mem.kind,
            scope:
              mem.kind === "preference" ? "global" : mem.scope || st.context?.executionScope || ctx.hostLabel,
            title: mem.title,
            content: mem.content,
            evidence: mem.evidence,
          });
          ctx.memories = await loadMemories().catch(() => ctx.memories ?? []);
          useToastStore.getState().push("success", `已保存记忆：${mem.title}`);
        }
        kit.pushEntry(tabId, {
          kind: "intent",
          title: `保存记忆：${mem.title}`,
          command: `memory_propose(${mem.kind})`,
          explanation: mem.content,
          ...(mem.replay ? { replay: mem.replay } : {}),
          level: "safe",
          outcome: accept ? "approved" : "rejected",
        });
        if (accept) {
          kit.pushEntry(tabId, {
            kind: "output",
            command: `memory_propose(${mem.kind})`,
            output: "用户已确认并保存该记忆。",
            code: 0,
            durationMs: 0,
            truncated: false,
          });
        }
        await kit.chat(tabId);
      } catch (e) {
        kit.failToIdle(tabId, "保存记忆失败：", e);
      }
    },

    approve: async (tabId) => {
      const decided = await kit.commitDecision(tabId, "approved");
      if (!decided) return;
      await kit.execute(tabId, decided.tool, decided.tool.command, "approved");
    },

    modify: async (tabId, newCmd) => {
      const cmd = newCmd.trim();
      if (!cmd) return;
      const decided = await kit.commitDecision(tabId, "modified");
      if (!decided) return;
      await kit.execute(tabId, decided.tool, cmd, "modified");
    },

    reject: async (tabId) => {
      const decided = await kit.commitDecision(tabId, "rejected");
      if (!decided || get().byTab[tabId]?.pendingTool !== decided.tool) return;
      const ctx = ctxs.get(tabId);
      if (!ctx) return;
      ctx.decidingTool = null;
      const turn = ctx.turn;
      patch(tabId, { pendingTool: null, phase: "thinking" });
      try {
        await ipc.auditReject(ctx.sid, decided.tool.command, get().byTab[tabId]?.dbSessionId);
        if (ctxs.get(tabId) !== ctx || ctx.turn !== turn) return;
        await kit.chat(tabId); // windowedHistory 对尾部 rejected intent 合成「用户拒绝」tool 回执
      } catch (e) {
        if (ctxs.get(tabId) === ctx && ctx.turn === turn) kit.failToIdle(tabId, "对话失败：", e);
      }
    },

    stop: async (tabId) => {
      const ctx = ctxs.get(tabId);
      if (!ctx) return;
      if (ctx.stopping) return ctx.stopping;
      if (ctx.beforeDispatch) {
        kit.checkpoint(tabId, ctx.beforeDispatch);
        ctx.beforeDispatch = undefined;
      }
      const execution = ctx.execution;
      const batchExecution = ctx.batchExecution;
      const chatPending = ctx.chatPending;
      ctx.turn += 1;
      ctx.requestId = undefined;
      ctx.pendingVerdict = null;
      ctx.pendingProvider = undefined;
      ctx.pendingProject = undefined;
      ctx.decidingTool = null;
      patch(tabId, {
        recipientPrompt: undefined,
        projectPrompt: undefined,
        pendingMemory: undefined,
        phase: "stopping",
        streamText: "",
        streamReasoning: "",
        pendingTool: null,
      });
      ctx.stopping = (async () => {
        const results = await Promise.allSettled([
          // 等待模型 IPC 注册完成，避免 abort 先到而漏取消迟到请求。
          (async () => {
            await chatPending?.catch(() => {});
            await ipc.llmAbort(ctx.sid);
          })(),
          execution ? ipc.execAbort(ctx.sid, execution.id) : Promise.resolve(),
          ...(batchExecution ? batchExecution.ids.map((id) => ipc.execAbort(ctx.sid, id)) : []),
        ]);
        const failed = results.find((r) => r.status === "rejected");
        if (failed?.status === "rejected") {
          useToastStore.getState().push("error", `停止请求失败，状态未知：${errMsg(failed.reason)}`);
        }
        await execution?.result.catch(() => {});
        await batchExecution?.result.catch(() => {});
        if (ctxs.get(tabId) === ctx) {
          kit.checkpoint(tabId, { status: "paused", recoveryRequired: true });
          patch(tabId, { phase: "idle" });
        }
      })().finally(() => {
        ctx.stopping = undefined;
      });
      return ctx.stopping;
    },

    // tab 关闭路径（sessions.closeTab）调用：llm 监听、ctx、byTab 全清
    detach: (tabId) => {
      attachments.delete(tabId);
      void get().stop(tabId);
      ctxs.delete(tabId);
      unlisteners.get(tabId)?.();
      unlisteners.delete(tabId);
      const rest = { ...get().byTab };
      delete rest[tabId];
      set({ byTab: rest });
    },

    // 按需恢复：读取当前连接范围内的最近非空会话，
    // 并把 dbSessionId 指回原会话——后续消息经 ensureDbSession 直接续写该会话（不再新建）
    restoreLast: async (tabId, tab) => {
      if (!ctxs.has(tabId)) await get().attach(tabId, tab); // 防御：未挂载先挂
      const st = get().byTab[tabId];
      const ctx = ctxs.get(tabId);
      if (!st || !ctx || !["idle", "paused"].includes(st.phase) || st.entries.length) return;
      const turn = ctx.turn;
      const stale = () =>
        ctxs.get(tabId) !== ctx || ctx.turn !== turn || !!get().byTab[tabId]?.entries.length;
      try {
        if (!ctx.restore) {
          useToastStore.getState().push("error", "当前已关闭对话保存与恢复");
          return;
        }
        if (ctx.targetId !== "host") {
          const verified = await ipc.agentTargetSelect(ctx.sid, ctx.targetId);
          if (ctxs.get(tabId) !== ctx || ctx.turn !== turn) return;
          patch(tabId, { target: verified, phase: "idle", pauseReason: undefined });
        }
        const sid = await ipc.agentSessionLatest(ctx.sid, tab.agentSessionId);
        if (sid == null) {
          useToastStore.getState().push("success", "没有可恢复的历史会话");
          return;
        }
        const rows = Number.isFinite(sid) ? await ipc.agentMessagesList(sid) : [];
        if (stale()) return;
        const lastUser = rows
          .map((row) => {
            try {
              return JSON.parse(row.content_json);
            } catch {
              return null;
            }
          })
          .filter((row) => row?.kind === "user")
          .pop();
        if (
          lastUser?.context?.executionScope &&
          lastUser.context.executionScope !== (await ipc.sessionProjectScope(ctx.sid, ctx.targetId))
        )
          throw Error("对话保存的服务器身份或容器目标与当前连接不同，未载入；请连接原目标后重试。");
        if (stale()) return;
        const rebuilt = rebuildConversation(rows);
        ctx.provider = rebuilt.provider ?? ctx.provider;
        ctx.model = parseProviderModel(ctx.provider, ctx.model);
        ctx.historyStart = rebuilt.historyStart;
        ctx.autoCompactAttemptedAtEntry = undefined;
        ctx.overflowCompactAttempted = false;
        ctx.recipientSaved = rebuilt.recipientSaved;
        if (rebuilt.entries.length === 0) {
          useToastStore.getState().push("success", "上次会话没有消息");
          return;
        }
        // 直接 patch 而非 pushEntry：恢复的消息已在库内，不得重复落库
        ctx.savedSessionId = sid;
        let task = rebuilt.task;
        if (task && task.status !== "finished") task = { ...task, status: "paused", recoveryRequired: true };
        patch(tabId, {
          entries: rebuilt.entries,
          historyStart: rebuilt.historyStart,
          model: ctx.model,
          recipient: recipientLabel(ctx.provider),
          dbSessionId: sid,
          ...(task ? { task } : {}),
        });
      } catch (e) {
        useToastStore.getState().push("error", `恢复会话失败：${errMsg(e)}`);
      }
    },

    rateSummary: (tabId, entryIndex, value, reason) => {
      const st = get().byTab[tabId];
      const ctx = ctxs.get(tabId);
      const target = st?.entries[entryIndex];
      if (!st || !ctx || target?.kind !== "summary") return;

      const next = reason === undefined && target.feedback === value ? undefined : value;
      const feedbackReason = reason?.trim().slice(0, 500) ?? target.feedbackReason;
      const entries = [...st.entries];
      if (next) {
        entries[entryIndex] = { ...target, feedback: next, feedbackReason };
      } else {
        const { feedback: _feedback, feedbackReason: _reason, ...withoutFeedback } = target;
        entries[entryIndex] = withoutFeedback;
      }
      patch(tabId, { entries });

      const record: FeedbackRecord = {
        kind: "feedback",
        targetIndex: entryIndex,
        value: next ?? null,
        reason: next ? feedbackReason : undefined,
      };
      ctx.persistQueue = ctx.persistQueue
        .then(() => kit.ensureDbSession(tabId, ctx))
        .then((sid) =>
          sid == null ? undefined : ipc.agentMessageAdd(sid, "feedback", JSON.stringify(record)),
        )
        .then(() => {})
        .catch((e) => useToastStore.getState().push("error", `反馈保存失败，请重试：${errMsg(e)}`));
    },
  };
});
