// Durable conversation records: lazily created DB session, ordered appends, restore.
import { ipc } from "../ipc";
import { useToastStore } from "../../stores/toast";
import { planTask, restoreOperation } from "../agentOperations";
import type { AgentMessageRow } from "../types";
import type { AgentTask, Entry, FeedbackRecord, TaskRecord } from "../agentContext";
import { ctxs, roleForEntry, type Kit, type Persisted, type RecipientRecord, type TabCtx } from "./runtime";

export function installPersistence(kit: Kit) {
  // 首次写入才创建有目标范围的会话，避免挂载产生空历史。
  kit.ensureDbSession = (tabId: string, ctx: TabCtx): Promise<number | null> => {
    if (ctx.savedSessionId != null) return Promise.resolve(ctx.savedSessionId);
    if (!ctx.restore) return Promise.resolve(null); // agent.restore=off：不落库
    if (!ctx.dbReady) {
      ctx.dbReady = (async () => {
        const sid = await ipc.agentSessionCreate(ctx.hostId, ctx.hostLabel, ctx.mode, ctx.model, ctx.sid);
        ctx.savedSessionId = sid;
        if (ctxs.get(tabId) === ctx) kit.patch(tabId, { dbSessionId: sid });
        return sid;
      })().catch((e) => {
        ctx.dbReady = null; // 失败不缓存：下条消息重试登记
        console.error("Agent 会话登记失败：", e);
        throw e;
      });
    }
    return ctx.dbReady;
  };

  // 消息落库：entry 整体 JSON 序列化为 content_json 存档（恢复时直接 parse 重建）；
  // 顺序写入；失败提示一次，但继续保留当前窗口内的对话。
  kit.persistEntry = (tabId: string, entry: Persisted) => {
    const st = kit.get().byTab[tabId];
    const ctx = ctxs.get(tabId);
    if (!st || !ctx) return; // 未挂载：不落库
    ctx.persistQueue = ctx.persistQueue
      .then(() => kit.ensureDbSession(tabId, ctx))
      .then((sid) =>
        sid == null
          ? undefined // agent.restore=off 或登记失败：不落库
          : ipc.agentMessageAdd(sid, roleForEntry(entry), JSON.stringify(entry)),
      )
      .then(() => {})
      .catch((e) => {
        console.error("Agent 消息落库失败：", e);
        if (!ctx.persistFailed) useToastStore.getState().push("error", "对话保存失败，本轮历史可能无法恢复");
        ctx.persistFailed = true;
      });
  };

  kit.checkpoint = (tabId: string, update: Partial<AgentTask>) => {
    const current = kit.get().byTab[tabId]?.task;
    if (!current) return;
    const task = { ...current, ...update, updatedAt: new Date().toISOString() };
    kit.patch(tabId, { task });
    kit.persistEntry(tabId, { kind: "task", task });
  };

  kit.pushEntry = (tabId: string, entry: Entry) => {
    const cur = kit.get().byTab[tabId];
    if (!cur) return;
    kit.patch(tabId, { entries: [...cur.entries, entry] });
    kit.persistEntry(tabId, entry);
  };
}

export interface Rebuilt {
  entries: Entry[];
  task?: AgentTask;
  provider: string | null;
  historyStart: number;
  recipientSaved: boolean;
}

/** Rebuild visible entries, task progress and model recipient from stored rows. */
export function rebuildConversation(rows: AgentMessageRow[]): Rebuilt {
  const out: Rebuilt = { entries: [], provider: null, historyStart: 0, recipientSaved: false };
  const entries = out.entries;
  for (const row of rows) {
    let parsed: Entry | FeedbackRecord | TaskRecord | RecipientRecord | null = null;
    try {
      parsed = JSON.parse(row.content_json) as Entry | FeedbackRecord | TaskRecord | RecipientRecord;
    } catch {
      /* 跳过损坏记录 */
    }
    if (!parsed || typeof parsed !== "object" || !("kind" in parsed)) continue;
    if (parsed.kind === "recipient") {
      if (
        (typeof parsed.provider === "string" || parsed.provider === null) &&
        Number.isSafeInteger(parsed.entryStart) &&
        parsed.entryStart >= 0 &&
        parsed.entryStart <= entries.length
      ) {
        if (parsed.entryStart > out.historyStart) out.task = undefined;
        out.provider = parsed.provider;
        out.historyStart = parsed.entryStart;
        out.recipientSaved = true;
      }
      continue;
    }
    if (parsed.kind === "task") {
      const t = parsed.task;
      if (
        t &&
        typeof t.id === "string" &&
        typeof t.goal === "string" &&
        ["running", "paused", "finished"].includes(t.status) &&
        Number.isSafeInteger(t.completedCommands) &&
        t.completedCommands >= 0
      ) {
        out.task = {
          ...t,
          // 旧快照只在恢复时补齐一次意图，验收时不再猜测。
          intent: t.intent ?? planTask(t.goal, t.workflow).intent,
          operation: restoreOperation(t.operation),
          entryStart:
            Number.isSafeInteger(t.entryStart) && t.entryStart! >= 0 && t.entryStart! <= entries.length
              ? t.entryStart
              : 0,
        };
      }
      continue;
    }
    if (parsed.kind === "feedback") {
      const target = entries[parsed.targetIndex];
      if (target?.kind === "summary") {
        entries[parsed.targetIndex] = {
          ...target,
          feedback: parsed.value ?? undefined,
          feedbackReason: parsed.reason,
        };
      }
      continue;
    }
    if (["user", "intent", "output", "summary", "error"].includes(parsed.kind)) entries.push(parsed);
  }
  return out;
}
