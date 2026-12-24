import { translate } from "../../lib/i18n";
import type { AgentState } from "../../stores/agent";
import type { Entry, SummaryFeedback } from "../../lib/agentContext";
import { UserLine } from "./UserLine";
import { IntentCard } from "./IntentCard";
import { OutputBlock } from "./OutputBlock";
import { SummaryBlock } from "./SummaryBlock";
import { Sparkles, X } from "lucide-react";
import { exportAgentReportMarkdown } from "../../lib/agent/report";
import { exportTextFileWithFallback } from "../../lib/exportTextFile";
import { ipc } from "../../lib/ipc";
import { validSnippet, type Snippet } from "../../lib/terminalTools";
import { useToastStore } from "../../stores/toast";

// byTab 尚未有该 tab（attach 在途）时的稳定占位——避免 zustand 选择器每帧产出新对象
export const EMPTY_AGENT_STATE: AgentState = {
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
  mode: "manual",
};

// ⌘⌫/⌘E 在输入控件内是编辑键（行首删除等），window 审批监听不得劫持
export function isEditableTarget(t: EventTarget | null): boolean {
  return (
    t instanceof HTMLElement && (t.tagName === "INPUT" || t.tagName === "TEXTAREA" || t.isContentEditable)
  );
}

export function formatSessionTime(raw: string): string {
  if (!raw) return "";
  const iso = raw.includes("T") ? raw : raw.replace(" ", "T") + "Z";
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return raw.slice(0, 16);
  const now = new Date();
  const sameDay = d.toDateString() === now.toDateString();
  return sameDay
    ? d.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" })
    : `${d.getMonth() + 1}/${d.getDate()} ${d.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" })}`;
}

export function renderEntry(
  e: Entry,
  host: string,
  onSuggest: (cmd: string) => void,
  terminalPrompt?: string,
  onFeedback?: (value: SummaryFeedback, reason?: string) => void,
  onRunInShell?: (cmd: string) => void,
  onSaveSnippet?: (title: string, cmd: string) => void,
) {
  switch (e.kind) {
    case "error":
      return (
        <div role="alert" className="border-l-2 border-danger px-3 py-2 text-xs select-text">
          <p className="font-medium text-danger">Agent 未能继续</p>
          <p className="mt-1 whitespace-pre-wrap break-words text-neutral-300">{e.text}</p>
          <p className="mt-2 text-weak">已有命令结果保留在上方。检查原因后可补充指令继续。</p>
        </div>
      );
    case "user":
      return (
        <div>
          <UserLine host={host} text={e.text} />
          {e.images?.length ? (
            <div className="mt-1.5 flex flex-wrap gap-2 pl-5">
              {e.images.map((img, idx) => (
                <img
                  key={idx}
                  src={`data:${img.mimeType};base64,${img.dataBase64}`}
                  alt={`用户附图 ${idx + 1}`}
                  className="h-14 w-14 rounded-md border border-edge object-cover"
                />
              ))}
            </div>
          ) : null}
          {e.context?.project && (
            <p className="mt-1 pl-5 text-[11px] text-weak select-text">
              项目 {e.context.project.name} · 用户确认于{" "}
              {new Date(e.context.project.confirmedAt).toLocaleDateString()} ·{" "}
              {e.context.project.needsReverify ? "资料需重新核实" : "本次操作仍需核实现场"}
            </p>
          )}
        </div>
      );
    case "intent":
      return (
        <IntentCard
          title={e.title}
          command={e.command}
          workingDirectory={e.workingDirectory}
          explanation={e.explanation}
          checkpoint={e.checkpoint}
          mcpCall={e.mcpCall}
          level={e.level}
          outcome={e.outcome}
          onRunInShell={onRunInShell && !e.mcpCall ? () => onRunInShell(e.command) : undefined}
          onSaveSnippet={onSaveSnippet && !e.mcpCall ? () => onSaveSnippet(e.title, e.command) : undefined}
        />
      );
    case "output":
      return (
        <div className="space-y-2">
          <OutputBlock
            command={e.command}
            output={e.output}
            code={e.code}
            durationMs={e.durationMs}
            truncated={e.truncated}
            host={host}
            prompt={terminalPrompt}
          />
          {e.images?.map((image, index) => (
            <img
              key={index}
              src={`data:${image.mimeType};base64,${image.dataBase64}`}
              alt={translate("assistDesktop.image")}
              className="max-h-80 max-w-full rounded border border-edge object-contain"
            />
          ))}
        </div>
      );
    case "summary":
      return (
        <div className="space-y-2">
          {e.replay?.reasoning_content?.trim() && (
            <details className="rounded-lg border border-edge/60 bg-raised/40 px-3 py-1.5 text-[11px] text-weak">
              <summary className="cursor-pointer select-none flex items-center gap-1.5 text-neutral-400 hover:text-neutral-200">
                <Sparkles size={11} className="text-accent" />
                <span>查看思考过程（{e.replay.reasoning_content.trim().length} 字）</span>
              </summary>
              <pre className="mt-1.5 max-h-48 overflow-y-auto whitespace-pre-wrap break-words font-sans text-[11px] leading-relaxed text-neutral-400">
                {e.replay.reasoning_content.trim()}
              </pre>
            </details>
          )}
          <SummaryBlock
            text={e.text}
            feedback={e.feedback}
            feedbackReason={e.feedbackReason}
            onFeedback={onFeedback}
            onSuggest={onSuggest}
          />
        </div>
      );
  }
}

export function StreamingReasoningBlock({ reasoning }: { reasoning: string }) {
  return (
    <details open className="mx-4 my-2 rounded-xl border border-edge/60 bg-raised/45 px-3.5 py-2.5 text-xs">
      <summary className="cursor-pointer select-none flex items-center gap-1.5 text-accent">
        <Sparkles size={12} className="animate-pulse" />
        <span>思考过程</span>
      </summary>
      <pre className="mt-2 max-h-48 overflow-y-auto whitespace-pre-wrap break-words font-sans text-[11px] leading-relaxed text-neutral-400">
        {reasoning}
      </pre>
    </details>
  );
}

export function QueuedMessages({
  queued,
  working,
  onSteerQueued,
  onRemoveQueued,
}: {
  queued: string[];
  working: boolean;
  onSteerQueued: (index: number, text: string) => void;
  onRemoveQueued: (index: number) => void;
}) {
  return (
    <div className="space-y-1.5" aria-label="待送达的消息">
      {queued.map((text, i) => (
        <div
          key={i}
          className="flex items-center justify-between gap-2 rounded-lg border border-accent/30 bg-accent/5 px-3 py-1.5 text-xs"
        >
          <p className="min-w-0 flex-1 whitespace-pre-wrap break-words text-neutral-200">
            <span className="mr-1.5 text-accent">›</span>
            {text}
            <span className="ml-2 text-[11px] text-weak">· 待下一步送达</span>
          </p>
          <div className="flex shrink-0 items-center gap-1">
            {working && (
              <button
                type="button"
                onClick={() => onSteerQueued(i, text)}
                className="rounded border border-accent/40 px-1.5 py-0.5 text-[10px] text-accent hover:bg-accent/15"
              >
                立即转向
              </button>
            )}
            <button
              type="button"
              aria-label={`移除待送达消息 ${i + 1}`}
              onClick={() => onRemoveQueued(i)}
              className="rounded p-0.5 text-weak hover:text-neutral-200"
            >
              <X size={12} />
            </button>
          </div>
        </div>
      ))}
    </div>
  );
}

export function MemoryProposalCard({
  pendingMemory,
  onConfirm,
}: {
  pendingMemory: NonNullable<AgentState["pendingMemory"]>;
  onConfirm: (save: boolean) => void;
}) {
  return (
    <div
      role="region"
      aria-label="记忆保存确认"
      className="my-2 rounded-lg border border-accent/40 bg-panel p-3 text-xs space-y-2"
    >
      <div className="flex items-center justify-between gap-2">
        <span className="font-medium text-neutral-100">Agent 提议保存记忆 · {pendingMemory.title}</span>
        <span className="rounded bg-raised px-1.5 py-0.5 text-[11px] text-accent">
          {pendingMemory.kind === "env"
            ? "环境记忆"
            : pendingMemory.kind === "playbook"
              ? "经验流程"
              : "用户偏好"}
        </span>
      </div>
      <p className="whitespace-pre-wrap break-words font-mono text-neutral-300">{pendingMemory.content}</p>
      <div className="flex gap-2">
        <button
          type="button"
          className="inline-flex items-center gap-1.5 rounded-md bg-neutral-100 px-2.5 py-1 text-xs font-medium text-bg transition-colors hover:bg-white"
          onClick={() => onConfirm(true)}
        >
          确认保存
        </button>
        <button type="button" className="toolbar-button" onClick={() => onConfirm(false)}>
          忽略
        </button>
      </div>
    </div>
  );
}

export function AgentTaskProgress({
  task,
  entries,
  inputEnabled,
  busy,
  onResume,
  onRollback,
}: {
  task: NonNullable<AgentState["task"]>;
  entries: Entry[];
  inputEnabled: boolean;
  busy: boolean;
  onResume: () => void;
  onRollback: () => void;
}) {
  return (
    <details
      className="mx-4 my-2 rounded-xl border border-edge bg-panel/60 p-3 text-xs text-weak"
      aria-label="任务进度"
    >
      <summary className="cursor-pointer">
        {task.status === "paused" ? "任务已暂停" : "任务进行中"} · 已取得 {task.completedCommands} 条命令结果
        {task.currentStep ? ` · ${task.currentStep}` : ""}
      </summary>
      <p className="mt-2 whitespace-pre-wrap break-words">{task.goal}</p>
      {task.operation && (
        <p className="mt-2 whitespace-pre-wrap">
          {task.operation.lastCheck ?? "变更方案已保存，执行后需要独立验证。"}
        </p>
      )}
      <ol className="mt-2 space-y-1">
        {entries
          .slice(task.entryStart ?? 0)
          .filter((e): e is Extract<Entry, { kind: "output" }> => e.kind === "output")
          .slice(-10)
          .map((entry, i) => (
            <li key={i} className="truncate">
              {entry.code === null ? "结果未知" : `exit ${entry.code}`} · {entry.command}
            </li>
          ))}
      </ol>
      {task.status === "paused" && inputEnabled && !busy && (
        <button type="button" className="toolbar-button mt-2 text-accent" onClick={onResume}>
          核实后继续
        </button>
      )}
      {task.operation?.stage === "failed" && task.operation.plan.rollback && inputEnabled && !busy && (
        <button type="button" className="toolbar-button mt-2 ml-2 text-warn" onClick={onRollback}>
          查看回滚方案
        </button>
      )}
    </details>
  );
}

export function saveAgentSnippet(title: string, cmd: string) {
  void (async () => {
    try {
      const raw = await ipc.settingsGet("terminal.snippets");
      const existing: Snippet[] = raw ? JSON.parse(raw) : [];
      const cleanExisting = Array.isArray(existing) ? existing.filter(validSnippet) : [];
      const item: Snippet = {
        id: crypto.randomUUID(),
        name: (title || cmd).trim().slice(0, 40),
        command: cmd.trim().slice(0, 500),
      };
      if (!validSnippet(item)) return;
      await ipc.snippetsSave(
        [item, ...cleanExisting.filter((s) => s.command !== item.command)].slice(0, 100),
      );
      useToastStore.getState().push("success", `已保存到常用命令：${item.name}`);
    } catch (e) {
      useToastStore.getState().push("error", `保存常用命令失败：${String(e)}`);
    }
  })();
}

export function exportAgentReport(title: string, entries: Entry[], tokens: AgentState["tokens"]) {
  if (!entries.length) return;
  const md = exportAgentReportMarkdown(title, entries, tokens);
  const defaultName = `conch-report-${title.replace(/[^\w.-]+/g, "-")}-${Date.now()}.md`;
  void exportTextFileWithFallback(defaultName, md, "text/markdown;charset=utf-8").then((res) => {
    const push = useToastStore.getState().push;
    if (res.status === "saved") {
      push("success", `排障复盘已保存至 ${res.path}`);
    } else if (res.status === "cancelled") {
      return;
    } else if (res.downloaded || res.copied) {
      push(
        "success",
        res.copied ? "排障复盘已导出为 Markdown（已复制到剪贴板）" : "已触发下载排障复盘 Markdown",
      );
    } else {
      push("error", "导出排障复盘失败");
    }
  });
}
