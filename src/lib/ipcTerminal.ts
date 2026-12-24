import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import type { Cast, RecordingInfo, RecordingStatus } from "../components/terminal/RecordingsPanel";
import type { AgentPolicies, AgentPolicy, AgentTarget, CommandReview, EffectivePolicy } from "./agentPolicy";
import type {
  BatchRecord,
  HistoryCursor,
  HistoryHead,
  HistoryPage,
  Inspection,
  Operation,
} from "./batchRecords";
import { diagnostic, recordLatency } from "./diagnostics";
import type {
  AgentMessageRow,
  AgentSessionSummary,
  ExecResult,
  HostInput,
  LlmMsg,
  LocalShellProfile,
  OpenAck,
  RecentTask,
  StreamEvent,
  ToolSpec,
  Verdict,
} from "./types";

// Tauri may dispatch concurrent invokes out of order. Keep each terminal byte
// stream ordered before crossing IPC; different sessions remain independent.
const terminalWrites = new Map<
  string,
  { tail: Promise<void>; closed: boolean; pending: number; error?: Error; closing?: Promise<void> }
>();

function closeTerminalWrites(sid: string) {
  const pending = terminalWrites.get(sid);
  if (pending) pending.closed = true;
  terminalWrites.delete(sid);
}

export function awaitTerminalWrites(sid: string): Promise<void> | undefined {
  return terminalWrites.get(sid)?.tail;
}

function writeTerminal(sid: string, data: string): Promise<void> {
  const began = performance.now();
  let queue = terminalWrites.get(sid);
  if (!queue) {
    queue = { tail: Promise.resolve(), closed: false, pending: 0 };
    terminalWrites.set(sid, queue);
  }
  const current = queue;
  if (current.pending + data.length > 1024 * 1024) {
    current.error = new Error("输入队列超过 1 MiB，已停止发送；请核实终端状态后重新连接");
    diagnostic("input-backlog", current.pending + data.length);
    return Promise.reject(current.error);
  }
  current.pending += data.length;
  const next = current.tail
    .catch(() => {})
    .then(async () => {
      if (current.closing) await current.closing.catch(() => {});
      if (current.closed) throw new Error("session closed");
      if (current.error) throw current.error;
      let timer: ReturnType<typeof setTimeout> | undefined;
      try {
        await Promise.race([
          invoke<void>("pty_write", { sid, data }),
          new Promise<never>((_, reject) => {
            timer = setTimeout(() => reject(new Error("终端写入超时，当前输入是否送达尚未确认")), 10_000);
          }),
        ]);
        recordLatency("terminalWrite", performance.now() - began);
      } catch (error) {
        // A missing character can turn the rest of the queue into a different command.
        // Never replay or continue an uncertain stream, even if the late invoke succeeds.
        current.error = error instanceof Error ? error : new Error(String(error));
        diagnostic("input-failed", current.pending);
        throw current.error;
      } finally {
        clearTimeout(timer);
      }
    });
  current.tail = next;
  const cleanup = () => {
    current.pending -= data.length;
    if (!current.error && !current.closing && current.tail === next && terminalWrites.get(sid) === current)
      terminalWrites.delete(sid);
  };
  void next.then(cleanup, cleanup);
  return next;
}

const historyWrites = new Map<string, Promise<unknown>>();

export function historyRequest<T>(
  sid: string,
  command: string,
  args: Record<string, unknown> = {},
): Promise<T> {
  const next = (historyWrites.get(sid) ?? Promise.resolve())
    .catch(() => {})
    .then(() => invoke<T>(command, { sid, ...args }));
  historyWrites.set(sid, next);
  void next
    .finally(() => {
      if (historyWrites.get(sid) === next) historyWrites.delete(sid);
    })
    .catch(() => {});
  return next;
}

export const ipcTerminal = {
  // PTY / Local & SSH session lifecycle
  localShellProfiles: () => invoke<LocalShellProfile[]>("local_shell_profiles"),
  // Tauri 2 invoke 顶层参数名用 camelCase，框架自动映射 Rust 侧 snake_case；
  // 传 snake_case 会被静默丢弃（Option 参数收 None）——M2 遗留 bug 的根因
  sessionOpenLocal: (
    sid: string,
    options?: { profileShell?: string; profileArgs?: string[]; cwd?: string },
  ) => {
    closeTerminalWrites(sid);
    return invoke<OpenAck>("session_open_local", {
      sid,
      ...(options?.profileShell !== undefined ? { profileShell: options.profileShell } : {}),
      ...(options?.profileArgs !== undefined ? { profileArgs: options.profileArgs } : {}),
      ...(options?.cwd !== undefined ? { cwd: options.cwd } : {}),
    });
  },
  sessionOpen: (
    sid: string,
    kind: "local" | "ssh",
    hostId?: number,
    acceptHostkey?: boolean,
    viaSid?: string,
    expectedFingerprint?: string,
    quick?: HostInput,
    persistent?: string,
    expectedHost?: string,
    autoTmux?: boolean,
  ) => {
    closeTerminalWrites(sid);
    return invoke<OpenAck>("session_open", {
      sid,
      kind,
      ...(persistent ? { persistent } : {}),
      ...(quick ? { quick } : {}),
      hostId: hostId ?? null,
      acceptHostkey: acceptHostkey ?? null,
      ...(viaSid ? { viaSid } : {}),
      ...(expectedFingerprint ? { expectedFingerprint } : {}),
      ...(expectedHost ? { expectedHost } : {}),
      ...(autoTmux ? { autoTmux } : {}),
    });
  },
  sessionCheckLiveness: (sid: string) => invoke<boolean>("session_check_liveness", { sid }),
  networkResumeCleanup: () => invoke<void>("network_resume_cleanup"),
  sessionClose: async (sid: string) => {
    const queue = terminalWrites.get(sid);
    if (queue?.closing) return queue.closing;
    const close = invoke<void>("session_close", { sid });
    if (!queue) return close;
    queue.closing = close;
    try {
      await close;
      queue.closed = true;
    } finally {
      queue.closing = undefined;
      // An unsaved editor can reject close while an earlier write is still in flight.
      if (terminalWrites.get(sid) === queue && (queue.closed || (!queue.error && !queue.pending)))
        terminalWrites.delete(sid);
    }
  },
  sessionComplete: (sid: string, kind: string, directory: string) =>
    invoke<{ name: string; directory: boolean }[]>("session_complete", { sid, kind, directory }),
  sessionProjectScope: (sid: string, expectedTarget?: string) =>
    invoke<string>("session_project_scope", { sid, ...(expectedTarget ? { expectedTarget } : {}) }),
  sessionEndPersistent: (sid: string, name: string) => invoke<void>("session_end_persistent", { sid, name }),
  sessionDirectory: (sid: string) => invoke<string | null>("session_directory", { sid }),
  sessionSetFollowShell: (sid: string, enabled: boolean) =>
    invoke<boolean>("session_set_follow_shell", { sid, enabled }),
  sessionReportShellUser: (sid: string, promptUser: string | null, sameHostUserSwitch?: boolean) =>
    invoke<boolean>("session_report_shell_user", {
      sid,
      promptUser,
      ...(sameHostUserSwitch !== undefined ? { sameHostUserSwitch } : {}),
    }),
  sessionExecutionTarget: (sid: string, expectedTarget?: string) =>
    invoke<string>("session_execution_target", { sid, ...(expectedTarget ? { expectedTarget } : {}) }),
  sessionForegroundProcess: (sid: string) => invoke<string | null>("session_foreground_process", { sid }),
  sshAuthRespond: (sid: string, id: number, responses: string[] | null) =>
    invoke<void>("ssh_auth_respond", { sid, id, responses }),
  ptyWrite: writeTerminal,
  ptyResize: (sid: string, cols: number, rows: number) => invoke<void>("pty_resize", { sid, cols, rows }),
  ptyAck: (sid: string, epoch: number, end: number) => invoke<void>("pty_ack", { sid, epoch, end }),
  zmodemCancel: (sid: string) => invoke<void>("zmodem_cancel", { sid }),

  // Terminal history
  terminalHistoryList: (sid: string) => historyRequest<string[]>(sid, "terminal_history_list"),
  terminalHistoryAdd: (sid: string, command: string) =>
    historyRequest<void>(sid, "terminal_history_add", { command }),
  terminalHistoryClear: (sid: string) => historyRequest<void>(sid, "terminal_history_clear"),

  // Session recordings
  recordingStart: (sid: string, title: string, cols: number, rows: number, redact?: boolean) =>
    invoke<RecordingStatus>("recording_start", {
      sid,
      title,
      cols,
      rows,
      ...(redact !== undefined ? { redact } : {}),
    }),
  recordingStop: (sid: string) => invoke<RecordingStatus>("recording_stop", { sid }),
  recordingStatus: (sid: string) => invoke<RecordingStatus>("recording_status", { sid }),
  recordingList: () => invoke<RecordingInfo[]>("recording_list"),
  recordingRead: (id: string) => invoke<Cast>("recording_read", { id }),
  recordingDelete: (id: string) => invoke<void>("recording_delete", { id }),
  recordingExport: (id: string) => invoke<string | null>("recording_export", { id }),
  recordingExportRedacted: (id: string) => invoke<string | null>("recording_export_redacted", { id }),

  // Exec channel & batch operations
  // Agent 独立执行通道：timeoutSecs 缺省时传 null（Rust 侧 Option 收 None 后取默认 60s）
  execCommand: (
    sid: string,
    command: string,
    timeoutSecs?: number,
    executionId = crypto.randomUUID(),
    automatic?: boolean,
    sessionId?: number | null,
    workingDirectory?: string,
    approval?: string,
  ) =>
    invoke<ExecResult>("exec_command", {
      sid,
      command,
      timeoutSecs: timeoutSecs ?? null,
      executionId,
      ...(workingDirectory ? { workingDirectory } : {}),
      ...(automatic !== undefined ? { automatic, sessionId: sessionId ?? null } : {}),
      ...(approval ? { approval } : {}),
    }),
  execAbort: (sid: string, executionId: string) => invoke<void>("exec_abort", { sid, executionId }),
  batchCheck: (sid: string, checkId: string) =>
    invoke<ExecResult>("batch_check", { sid, checkId, executionId: crypto.randomUUID() }),
  batchChecks: () => invoke<{ id: string; title: string; command: string }[]>("batch_checks"),
  batchHistorySave: (record: Inspection) => invoke<void>("batch_history_save", { record }),
  batchHistoryList: () => invoke<HistoryHead[]>("batch_history_list"),
  batchHistorySearch: (query: string, kind: string, before: HistoryCursor | null = null) =>
    invoke<HistoryPage>("batch_history_search", { query, kind, before }),
  batchHistoryGet: (id: string) => invoke<BatchRecord>("batch_history_get", { id }),
  batchHistoryDelete: (id: string) => invoke<boolean>("batch_history_delete", { id }),
  batchHistoryClear: (kind: string) => invoke<number>("batch_history_clear", { kind }),
  batchHistoryExport: (id: string, format: "json" | "md") =>
    invoke<string | null>("batch_history_export", { id, format }),
  batchOpsPrepare: (sids: string[], action: string, service: string) =>
    invoke<Operation>("batch_ops_prepare", {
      id: crypto.randomUUID(),
      sids,
      action,
      service,
      createdAt: new Date().toISOString(),
    }),
  batchOpsStep: (id: string, index: number, confirmation: string) =>
    invoke<Operation>("batch_ops_step", { id, index, confirmation }),
  batchOpsStop: (id: string) => invoke<Operation>("batch_ops_stop", { id }),

  // Agent policy, command preparation, session history & LLM streaming
  rulesTest: (command: string) => invoke<Verdict>("rules_test", { command }),
  agentPolicyGet: () => invoke<AgentPolicies>("agent_policy_get"),
  agentPolicyEffective: (sid: string) => invoke<EffectivePolicy>("agent_policy_effective", { sid }),
  agentPolicySave: (
    scope: string,
    policy: AgentPolicy,
    revision: number,
    hostId?: number,
    group?: string,
    sid?: string,
  ) =>
    invoke<AgentPolicies>("agent_policy_save", {
      scope,
      policy,
      revision,
      hostId: hostId ?? null,
      group: group ?? null,
      sid: sid ?? null,
    }),
  agentContainers: (sid: string) => invoke<{ id: string; name: string }[]>("agent_containers", { sid }),
  agentTargetSelect: (sid: string, id: string) => invoke<AgentTarget>("agent_target_select", { sid, id }),
  agentPrepare: (sid: string, command: string, workingDirectory?: string, target = "host", tool?: ToolSpec) =>
    invoke<CommandReview>("agent_prepare", {
      sid,
      command,
      workingDirectory: workingDirectory ?? null,
      target,
      ...(tool ? { tool } : {}),
    }),
  agentSessionCreate: (hostId: number, title: string, mode: string, model: string, sid: string) =>
    invoke<number>("agent_session_create", { hostId, title, mode, model, sid }),
  agentSessionLatest: (sid: string, requested?: number) =>
    invoke<number | null>("agent_session_latest", { sid, ...(requested !== undefined ? { requested } : {}) }),
  agentSessionsList: (sid: string) => invoke<AgentSessionSummary[]>("agent_sessions_list", { sid }),
  agentSessionDelete: (sid: string, sessionId: number) =>
    invoke<boolean>("agent_session_delete", { sid, sessionId }),
  agentSessionRename: (sid: string, sessionId: number, title: string) =>
    invoke<boolean>("agent_session_rename", { sid, sessionId, title }),
  agentSessionsSearch: (sid: string | null, query: string, allScopes = false) =>
    invoke<
      {
        id: number;
        scope: string;
        hostId: number;
        title: string;
        preview: string;
        matchedSnippet: string;
        updatedAt: string;
      }[]
    >("agent_sessions_search", { sid, query, allScopes }),
  agentSessionReadonlyAutoSet: (sid: string, enabled: boolean) =>
    invoke<boolean>("agent_session_readonly_auto_set", { sid, enabled }),
  agentRecentTasks: () => invoke<RecentTask[]>("agent_recent_tasks"),
  // M3 Task 7：会话消息落库/恢复（contentJson 为 Entry 整体 JSON 序列化）
  agentMessageAdd: (sessionId: number, role: string, contentJson: string) =>
    invoke<number>("agent_message_add", { sessionId, role, contentJson }),
  agentMessagesList: (sessionId: number) => invoke<AgentMessageRow[]>("agent_messages_list", { sessionId }),
  agentDbToolCall: (toolName: string, argsJson: string) =>
    invoke<string>("agent_db_tool_call", { toolName, argsJson }),
  agentPromToolCall: (toolName: string, argsJson: string) =>
    invoke<string>("agent_prom_tool_call", { toolName, argsJson }),
  // M3 Task 4：LLM 流式对话——立即返回，事件经 llm://<sid> 推送（llmListen 在 Task 5 接线）
  llmChat: async (
    sid: string,
    messages: LlmMsg[],
    requestId?: string,
    providerBinding?: string | null,
    readOnly = false,
    options?: {
      sessionId?: number | null;
      usageSource?: string;
      extraTools?: {
        name: string;
        description: string;
        parameters: Record<string, unknown>;
        readOnly?: boolean;
      }[];
      onlyExtraTools?: boolean;
    },
  ) =>
    invoke<void>("llm_chat", {
      sid,
      messages,
      requestId: requestId ?? null,
      providerBinding:
        providerBinding === undefined
          ? await invoke<string | null>("settings_get", { key: "provider.default" })
          : providerBinding,
      ...(readOnly ? { readOnly } : {}),
      ...(options?.sessionId != null ? { sessionId: options.sessionId } : {}),
      ...(options?.usageSource ? { usageSource: options.usageSource } : {}),
      ...(options?.extraTools?.length ? { extraTools: options.extraTools } : {}),
      ...(options?.onlyExtraTools ? { onlyExtraTools: true } : {}),
    }),
  llmStream: async (
    sid: string,
    messages: LlmMsg[],
    onEvent: (event: StreamEvent) => void,
    options?: { requestId?: string; providerBinding?: string | null; readOnly?: boolean },
  ): Promise<() => void> => {
    let stopped = false;
    const unlisten = await listen(`llm://${sid}`, (e) => {
      if (stopped) return;
      try {
        const ev = (typeof e.payload === "string" ? JSON.parse(e.payload) : e.payload) as StreamEvent | null;
        if (
          options?.requestId &&
          ev &&
          "requestId" in ev &&
          ev.requestId &&
          ev.requestId !== options.requestId
        ) {
          return;
        }
        if (ev && typeof ev.type === "string") onEvent(ev);
      } catch {
        onEvent({ type: "error", message: "模型响应格式错误" });
      }
    });
    const providerBinding =
      options?.providerBinding === undefined
        ? await invoke<string | null>("settings_get", { key: "provider.default" }).catch(() => null)
        : options.providerBinding;
    try {
      await invoke<void>("llm_chat", {
        sid,
        messages,
        requestId: options?.requestId ?? null,
        providerBinding,
        ...(options?.readOnly ? { readOnly: true } : {}),
      });
    } catch (e) {
      stopped = true;
      unlisten();
      throw e;
    }
    return () => {
      if (stopped) return;
      stopped = true;
      unlisten();
      void invoke<void>("llm_abort", { sid }).catch(() => {});
    };
  },
  llmAbort: (sid: string) => invoke<void>("llm_abort", { sid }),
};
