// Shared Agent runtime types and per-tab state that is not rendered.
//
// The Agent loop runs continuously while the user has a request in flight:
//   send → model → tool call → (approval if needed) → execute → model → … → final reply
// It only stops when the model ends its turn, the user stops it, it needs an approval,
// or a safety guard (unknown result, unverified change, runaway loop) trips.
import type { AgentSessionSummary, AssistantReplay, ExecResult, ProposedCommand, Verdict } from "../types";
import type { Tab } from "../../stores/sessions";
import type { AgentTarget } from "../agentPolicy";
import type { ShellDirectory } from "../terminalContext";
import type { Entry, UserContext, SummaryFeedback, AgentTask, TaskRecord } from "../agentContext";
import type { UnlistenFn } from "@tauri-apps/api/event";

export type AgentPhase = "idle" | "thinking" | "awaiting_approval" | "executing" | "stopping" | "paused";

// AgentView 挂载时传入的 tab 视图（无需 status）
export type AgentTab = Pick<
  Tab,
  "id" | "title" | "sessionId" | "kind" | "hostId" | "agentSessionId" | "agentTarget"
>;

/** Upper bound of tool steps for a single user request; a runaway guard, not a quota. */
export const MAX_STEPS_PER_TURN = 100;
/** Invalid plans / tool arguments the model may correct on its own before pausing. */
export const MAX_PLAN_CORRECTIONS = 4;

export interface AgentState {
  phase: AgentPhase;
  entries: Entry[];
  pendingTool: ProposedCommand | null;
  verdict: Verdict | null;
  tokens: { input: number; output: number; cached?: number };
  failStreak: number;
  cmdCount: number;
  dbSessionId: number | null;
  streamText: string;
  streamReasoning?: string;
  mode: "manual" | "auto";
  context?: UserContext;
  pauseReason?: string;
  task?: AgentTask;
  target?: AgentTarget;
  recipient?: string;
  model?: string;
  recipientPrompt?: { label: string; text: string };
  projectPrompt?: {
    text: string;
    candidates: { id: string; name: string; directory: string; service: string }[];
  };
  /** Messages typed while the Agent is working; delivered at the next model call. */
  queued?: string[];
  pendingMemory?: {
    id: string;
    kind: "env" | "playbook" | "preference";
    scope?: string;
    title: string;
    content: string;
    evidence?: string;
    replay?: AssistantReplay;
  };
  /** Cached list of saved sessions for the current connection scope. */
  sessions?: AgentSessionSummary[];
  /** Incremented on explicit newSession() so sessions.ts clears tab.agentSessionId. */
  sessionResetCount?: number;
  /** Session-scoped backend-enforced read-only command auto-approval toggle. */
  readonlyAuto?: boolean;
  /** Current slice index into entries used for context assembly (advanced by compactSession). */
  historyStart?: number;
  /** True while generating a context compaction summary. */
  compacting?: boolean;
  /** Context usage warning threshold (%) from agent.routing.v1. */
  autoCompactThresholdPct?: number;
  /** Optional per-session estimated USD budget cap (0 = unlimited). */
  maxCostUsd?: number;
}

export interface AgentStore {
  byTab: Record<string, AgentState>;
  selectTarget: (tabId: string, id: string) => Promise<void>;
  chooseProvider: (tabId: string, carry: boolean | null) => Promise<void>;
  chooseProject: (tabId: string, id: string | null) => Promise<void>;
  attach: (tabId: string, tab: AgentTab) => Promise<void>;
  send: (tabId: string, tab: AgentTab, text: string, context?: UserContext) => Promise<void | false>;
  /** Redirect the agent while it is awaiting approval, thinking, or executing. */
  steerNow: (tabId: string, tab: AgentTab, text: string) => Promise<void>;
  /** Remove a pending queued message before it is delivered. */
  removeQueued: (tabId: string, index: number) => void;
  /** Start a fresh empty conversation in this tab (preserving old sessions in DB). */
  newSession: (tabId: string, tab: AgentTab) => Promise<void>;
  /** Fetch saved sessions for this tab's connection scope. */
  listSessions: (tabId: string) => Promise<AgentSessionSummary[]>;
  /** Switch to an existing saved session by DB ID. */
  switchSession: (tabId: string, tab: AgentTab, sessionId: number) => Promise<void>;
  /** Delete a saved session by DB ID (starts fresh if currently active). */
  deleteSession: (tabId: string, tab: AgentTab, sessionId: number) => Promise<void>;
  /** Rename a saved session by DB ID. */
  renameSession: (tabId: string, sessionId: number, title: string) => Promise<void>;
  /** Toggle session-level read-only inspection auto-approval (enforced by Rust backend). */
  setReadonlyAuto: (tabId: string, enabled: boolean) => Promise<void>;
  /** Compact earlier conversation entries into a structured summary checkpoint. */
  compactSession: (tabId: string, tab: AgentTab) => Promise<void>;
  approve: (tabId: string) => Promise<void>;
  confirmMemory: (tabId: string, accept: boolean) => Promise<void>;
  modify: (tabId: string, newCmd: string) => Promise<void>;
  reject: (tabId: string) => Promise<void>;
  stop: (tabId: string) => Promise<void>;
  resume: (tabId: string, tab: AgentTab) => Promise<void>;
  rollback: (tabId: string) => Promise<void>;
  // tab 关闭时的资源回收（监听/ctx/状态；切回 Shell 不调用——幂等 attach 保留对话）
  detach: (tabId: string) => void;
  // 「继续上次会话」：读最近登记会话的消息重建 entries，后续落库续写原会话
  restoreLast: (tabId: string, tab: AgentTab) => Promise<void>;
  // 对已完成总结点赞/点踩；同一评价再次点击即取消，结果会随会话恢复
  rateSummary: (tabId: string, entryIndex: number, value: SummaryFeedback, reason?: string) => void;
}

// 跨 store 的每 tab 运行时上下文（不入 zustand state：非渲染数据）
export interface TabCtx {
  sid: string;
  tab?: AgentTab;
  hostLabel: string;
  hostId: number;
  cwd: string | null;
  targetId: string;
  /** 变更先写检查点，若用户在实际派发前停止则恢复上一个操作。 */
  beforeDispatch?: { operation: AgentTask["operation"] };
  directorySource?: ShellDirectory["source"];
  mode: "manual" | "auto";
  model: string;
  provider: string | null;
  historyStart: number;
  recipientSaved?: boolean;
  pendingProject?: { tab: AgentTab; text: string; context?: UserContext };
  pendingProvider?: { tab: AgentTab; text: string; context?: UserContext; provider: string | null };
  kind: AgentTab["kind"];
  // agent.restore != off 才落库；db 会话延迟到首条消息落库时才创建（ensureDbSession）
  restore: boolean;
  dbReady: Promise<number | null> | null;
  savedSessionId?: number;
  persistQueue: Promise<void>;
  persistFailed?: boolean;
  pendingVerdict: Promise<Verdict> | null;
  decidingTool?: ProposedCommand | null;
  batchPending?: boolean;
  requestId?: string;
  reply?: AssistantReplay;
  turn: number;
  chatPending?: Promise<void>;
  execution?: { id: string; result: Promise<ExecResult> };
  batchExecution?: { ids: string[]; result: Promise<unknown> };
  stopping?: Promise<void>;
  recovering?: boolean;
  planCorrections?: number;
  maxStepsPerTurn?: number;
  autoCompactThresholdPct?: number;
  maxCostUsd?: number;
  fastProvider?: string;
  fallbackProvider?: string;
  fallbackAttempted?: boolean;
  /** Entry length at which automatic pre-flight compaction was last attempted (prevents loops). */
  autoCompactAttemptedAtEntry?: number;
  /** Whether context-overflow error auto-compaction was already attempted on this turn. */
  overflowCompactAttempted?: boolean;
  /** Temporary fallback binding for the in-flight request only (never overwrites ctx.provider). */
  activeFallbackBinding?: { provider: string; model: string };
  /** High-water mark token counters for the current request (prevents Gemini cumulative double-counting). */
  requestUsage?: { input: number; output: number; cached: number };
  memories?: import("../agentMemory").MemoryItem[];
  externalMcpTools?: import("./mcpClientTools").AgentExternalMcpTool[];
}

export interface RecipientRecord {
  kind: "recipient";
  provider: string | null;
  entryStart: number;
}
export type Persisted = Entry | TaskRecord | RecipientRecord;

export function recipientLabel(raw: string | null): string {
  try {
    const p = JSON.parse(raw ?? "{}");
    const host = new URL(p.base_url).host;
    return `${p.name ?? p.model} · ${host}`;
  } catch {
    return "未配置的模型服务";
  }
}

export const ctxs = new Map<string, TabCtx>();
export const attachments = new Map<string, { sid: string; promise: Promise<void> }>();
export const unlisteners = new Map<string, UnlistenFn>();

export async function flushAgentPersistence() {
  const pending = [...ctxs.values()];
  await Promise.all(pending.map((ctx) => ctx.persistQueue));
  if (pending.some((ctx) => ctx.restore && ctx.persistFailed))
    throw new Error("对话尚未完整保存，请处理保存错误后再更新");
}

export { errMsg } from "../error";

export function initialState(mode: "manual" | "auto"): AgentState {
  return {
    phase: "idle",
    entries: [],
    pendingTool: null,
    verdict: null,
    tokens: { input: 0, output: 0 },
    failStreak: 0,
    cmdCount: 0,
    dbSessionId: null,
    streamText: "",
    streamReasoning: "",
    mode,
  };
}

// 恢复按 content_json 的 kind 重建，role 仅供检索参考。
export function roleForEntry(e: Persisted): "user" | "assistant" | "tool" {
  switch (e.kind) {
    case "user":
      return "user";
    case "output":
      return "tool";
    default:
      return "assistant";
  }
}

/**
 * The Agent engine: functions shared by the store and the loop modules. Modules fill in
 * their parts at construction, so they can call each other without import cycles.
 */
export interface Kit {
  get: () => AgentStore;
  set: (partial: Partial<AgentStore>) => void;
  patch: (tabId: string, p: Partial<AgentState>) => void;
  ensureDbSession: (tabId: string, ctx: TabCtx) => Promise<number | null>;
  persistEntry: (tabId: string, entry: Persisted) => void;
  checkpoint: (tabId: string, update: Partial<AgentTask>) => void;
  pushEntry: (tabId: string, entry: Entry) => void;
  failToIdle: (tabId: string, prefix: string, e: unknown) => void;
  compactContext: (tabId: string, mode?: "manual" | "auto" | "overflow") => Promise<boolean>;
  chat: (tabId: string, messages?: import("../types").LlmMsg[]) => Promise<void>;
  execute: (
    tabId: string,
    tool: ProposedCommand,
    executedCmd: string,
    outcome: "approved" | "auto" | "modified",
  ) => Promise<void>;
  executeBatch: (
    tabId: string,
    calls: {
      id: string;
      title: string;
      command: string;
      explanation: string;
      tool: import("../types").ToolSpec;
      ticket?: string;
      mcpCall?: import("../types").ExternalMcpCallMeta;
    }[],
    replay?: import("../types").AssistantReplay,
  ) => Promise<void>;
  prepareOperationStep: (tabId: string, step: "verify" | "rollback" | "rollback-verify") => Promise<void>;
  correctPlan: (tabId: string, tool: ProposedCommand, reason: string, level?: Verdict["level"]) => void;
  commitDecision: (
    tabId: string,
    outcome: "approved" | "modified" | "rejected",
  ) => Promise<{ tool: ProposedCommand; level: Verdict["level"] } | null>;
  routeEvent: (tabId: string, ev: import("../types").StreamEvent & { requestId?: string }) => void;
}
