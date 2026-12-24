import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { useAgentStore, type AgentTab } from "../../stores/agent";
import { useSessionStore } from "../../stores/sessions";
import { IntentCard } from "./IntentCard";
import { SummaryBlock } from "./SummaryBlock";
import { Plus } from "lucide-react";
import { getHostEnv } from "../../lib/pasteGuard";
import { isProductionClusterContext } from "../../lib/kubeClusterPrefs";
import { ipc } from "../../lib/ipc";
import type { ChatImage } from "../../lib/types";
import { useI18nStore, tr } from "../../lib/i18n";
import { useToastStore } from "../../stores/toast";
import {
  AgentTaskProgress,
  EMPTY_AGENT_STATE,
  MemoryProposalCard,
  QueuedMessages,
  StreamingReasoningBlock,
  exportAgentReport,
  isEditableTarget,
  renderEntry,
  saveAgentSnippet,
} from "./AgentEntryRenderer";
import { AgentSessionBar } from "./AgentSessionBar";
import { AgentComposer } from "./AgentComposer";

interface Props {
  tab: AgentTab;
  /** 在终端工作区内显示对话，复用上方会话与模式工具栏。 */
  inline?: boolean;
  inputEnabled?: boolean;
  terminalSelection?: string;
  suggestedPrompt?: string;
  onPromptConsumed?: () => void;
}

export function AgentView({
  tab,
  inline = false,
  inputEnabled = true,
  terminalSelection = "",
  suggestedPrompt,
  onPromptConsumed,
}: Props) {
  const st = useAgentStore((s) => s.byTab[tab.id]) ?? EMPTY_AGENT_STATE;
  const [input, setInput] = useState("");
  const [attachment, setAttachment] = useState("");
  const [images, setImages] = useState<ChatImage[]>([]);
  const [selectedWorkflow, setSelectedWorkflow] = useState<string>();
  const [modifying, setModifying] = useState(false);
  const [editValue, setEditValue] = useState("");
  const [providerCount, setProviderCount] = useState<number | null>(null);
  const locale = useI18nStore((s) => s.locale);
  const scrollRef = useRef<HTMLDivElement>(null);
  const transcriptRef = useRef<HTMLDivElement>(null);
  const inputRef = useRef<HTMLTextAreaElement>(null);
  const consumedPrompt = useRef<string | undefined>(undefined);
  const followTail = useRef(true);
  const returnInputFocus = useRef(false);

  const agent = () => useAgentStore.getState();

  // Auto-size textarea height cleanly up to 6 rows
  useEffect(() => {
    const el = inputRef.current;
    if (!el) return;
    el.style.height = "auto";
    el.style.height = `${Math.min(el.scrollHeight, 136)}px`;
  }, [input]);

  useEffect(() => {
    if (!returnInputFocus.current || st.projectPrompt || st.recipientPrompt) return;
    returnInputFocus.current = false;
    if (
      inputEnabled &&
      useSessionStore.getState().activeId === tab.id &&
      !document.querySelector('[role="dialog"]')
    )
      inputRef.current?.focus({ preventScroll: true });
  }, [st.projectPrompt, st.recipientPrompt, inputEnabled, tab.id]);

  useEffect(() => {
    if (!suggestedPrompt) {
      consumedPrompt.current = undefined;
      return;
    }
    if (consumedPrompt.current === suggestedPrompt) return;
    consumedPrompt.current = suggestedPrompt;
    // Keep an existing draft; the status panel never sends or executes on the user's behalf.
    setInput((current) => (current ? `${current} ${suggestedPrompt}` : suggestedPrompt));
    onPromptConsumed?.();
    if (inputEnabled && !document.querySelector('[role="dialog"]'))
      inputRef.current?.focus({ preventScroll: true });
  }, [suggestedPrompt, onPromptConsumed]);

  // 挂载即 attach（幂等：同 sid 且状态仍在则保留整段对话）
  useEffect(() => {
    void agent().attach(tab.id, tab);
    // ⌘I 切到 Agent 后可直接在终端光标后输入，无需再点一次。
    requestAnimationFrame(() => {
      if (
        inputEnabled &&
        useSessionStore.getState().activeId === tab.id &&
        !document.querySelector('[role="dialog"]')
      )
        inputRef.current?.focus({ preventScroll: true });
    });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [tab.id, tab.sessionId]);

  useEffect(() => {
    let active = true;
    const refreshProviders = () => {
      if (typeof ipc.providerList !== "function") return;
      void Promise.resolve(ipc.providerList())
        .then((items) => {
          if (active && Array.isArray(items)) setProviderCount(items.length);
        })
        .catch(() => {});
    };
    refreshProviders();
    window.addEventListener("focus", refreshProviders);
    return () => {
      active = false;
      window.removeEventListener("focus", refreshProviders);
    };
  }, []);

  // 审批三键：⌘↵ 执行 / ⌘E 行内修改 / ⌘⌫ 拒绝
  // 仅本 tab 激活且 awaiting_approval 时生效（多 tab 各自挂载，避免快捷键串扰）
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.isComposing || e.keyCode === 229) return;
      if (!inputEnabled || document.querySelector('[role="dialog"]')) return;
      if (useSessionStore.getState().activeId !== tab.id) return;
      const s = agent().byTab[tab.id];
      if (!s || s.phase !== "awaiting_approval") return;
      // 事件来源为输入控件时忽略 ⌘⌫/⌘E（macOS 编辑键，用户意图是编辑文本而非裁决）；
      // ⌘↵ 保留——输入行为空时语义即「同意执行」，有草稿时由 composer 自己的 onKeyDown 负责「改向发送」
      const inEditable = isEditableTarget(e.target);
      if (inEditable && e.target !== inputRef.current) return;
      if ((e.metaKey || e.ctrlKey) && e.key === "Enter") {
        if (inEditable && (inputRef.current?.value.trim().length ?? 0) > 0) return;
        const isProdWrite =
          !!s.pendingTool &&
          ((!!tab.hostId && getHostEnv(tab.hostId) === "prod") ||
            isProductionClusterContext(s.pendingTool.command) ||
            isProductionClusterContext(s.context?.executionTarget)) &&
          !s.pendingTool.review?.readOnly &&
          !s.pendingTool.review?.readOnlyTool &&
          s.verdict?.level !== "safe";
        if (isProdWrite) {
          useToastStore
            .getState()
            .push("error", "生产环境写操作需点击按钮完成二次确认，不支持单次 ⌘↵ 直接执行");
          return;
        }
        e.preventDefault();
        void agent().approve(tab.id);
      } else if ((e.metaKey || e.ctrlKey) && (e.key === "e" || e.key === "E")) {
        if (inEditable || !s.pendingTool || s.pendingTool.mcpCall || s.pendingMemory) return;
        e.preventDefault();
        setEditValue(s.pendingTool.command);
        setModifying(true);
      } else if ((e.metaKey || e.ctrlKey) && e.key === "Backspace") {
        if (inEditable) return;
        e.preventDefault();
        void agent().reject(tab.id);
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [tab.id, inputEnabled]);

  // Install once per surface. Content growth must not reinterpret manual scrolling.
  useLayoutEffect(() => {
    const el = scrollRef.current;
    if (!el || !inputEnabled) return;
    let previousTop = el.scrollTop;
    const alignTail = () => {
      if (followTail.current) {
        el.scrollTop = el.scrollHeight;
        previousTop = el.scrollTop;
      }
    };
    const onScroll = () => {
      const top = el.scrollTop;
      if (top < previousTop) followTail.current = false;
      else if (el.scrollHeight - top - el.clientHeight <= 1) followTail.current = true;
      previousTop = top;
    };
    const onWheel = (event: WheelEvent) => {
      if (event.deltaY < 0) followTail.current = false;
    };
    el.addEventListener("scroll", onScroll, { passive: true });
    el.addEventListener("wheel", onWheel, { passive: true });
    const observer = typeof ResizeObserver === "undefined" ? null : new ResizeObserver(alignTail);
    const observeContent = () => {
      observer?.disconnect();
      observer?.observe(el);
      for (const child of el.children) observer?.observe(child);
      alignTail();
    };
    const mutations = new MutationObserver(observeContent);
    mutations.observe(el, { childList: true });
    observeContent();
    return () => {
      el.removeEventListener("scroll", onScroll);
      el.removeEventListener("wheel", onWheel);
      observer?.disconnect();
      mutations.disconnect();
    };
  }, [tab.id, inline, inputEnabled]);

  useLayoutEffect(() => {
    const el = scrollRef.current;
    if (el && inputEnabled && followTail.current) el.scrollTop = el.scrollHeight;
  }, [st.entries.length, st.streamText, st.streamReasoning, st.phase, inputEnabled]);

  // 待审批消失（已决策/停止）后退出行内编辑态
  useEffect(() => {
    if (st.phase !== "awaiting_approval") setModifying(false);
  }, [st.phase]);

  const submit = (interrupt = false) => {
    if (!inputEnabled) return;
    const text = input.trim();
    if (!text && images.length === 0) return;
    if (text.length > 8000) return;
    if (st.phase === "awaiting_approval") {
      if (!text) return;
      // Redirecting during approval rejects the pending proposal.
      followTail.current = true;
      setInput("");
      void agent().steerNow(tab.id, tab, text);
      return;
    }
    if (st.phase === "thinking" || st.phase === "executing") {
      if (!text) return;
      followTail.current = true;
      setInput("");
      if (interrupt) {
        void agent().steerNow(tab.id, tab, text);
      } else {
        // The Agent keeps working; this message is delivered before its next step.
        void agent().send(tab.id, tab, text);
      }
      return;
    }
    if (!["idle", "paused"].includes(st.phase)) return;
    const attachedImages = images;
    followTail.current = true;
    setInput("");
    setAttachment("");
    setImages([]);
    void Promise.resolve(
      agent().send(tab.id, tab, text, {
        ...(attachment ? { selection: attachment } : {}),
        ...(selectedWorkflow ? { workflow: selectedWorkflow } : {}),
        ...(attachedImages.length ? { images: attachedImages } : {}),
      }),
    ).then((sent) => {
      if (sent === false) {
        setInput((current) => current || text);
        setAttachment((current) => current || attachment);
        setImages((current) => (current.length ? current : attachedImages));
        setSelectedWorkflow((current) => current ?? selectedWorkflow);
      }
    });
    setSelectedWorkflow(undefined);
  };

  const submitModify = () => {
    const cmd = editValue.trim();
    if (!cmd) return;
    setModifying(false);
    void agent().modify(tab.id, cmd);
  };

  const suggest = (cmd: string) => {
    setInput(cmd);
    if (inputEnabled && !document.querySelector('[role="dialog"]'))
      inputRef.current?.focus({ preventScroll: true });
  };

  const handleComposerKeyDown = (e: React.KeyboardEvent<HTMLTextAreaElement>) => {
    if (e.nativeEvent.isComposing || e.keyCode === 229) return;
    if (e.key === "Enter" && !e.shiftKey) {
      if ((e.metaKey || e.ctrlKey) && (st.phase === "thinking" || st.phase === "executing") && input.trim()) {
        e.preventDefault();
        submit(true);
        return;
      }
      if ((e.metaKey || e.ctrlKey) && st.phase === "awaiting_approval" && !input.trim()) {
        // Empty composer + ⌘↵ lets window approval shortcut approve the pending command.
        return;
      }
      e.preventDefault();
      submit(false);
    }
  };

  const handleNewSession = () => {
    setInput("");
    setAttachment("");
    setImages([]);
    setSelectedWorkflow(undefined);
    void agent().newSession(tab.id, tab);
    requestAnimationFrame(() => inputRef.current?.focus({ preventScroll: true }));
  };

  const handleRunInShell = (cmd: string) => {
    useSessionStore.getState().setView(tab.id, "shell");
    requestAnimationFrame(() => {
      window.dispatchEvent(
        new CustomEvent("conch-insert-snippet", { detail: { sid: tab.sessionId, command: cmd } }),
      );
    });
  };

  const handleSaveSnippet = (title: string, cmd: string) => saveAgentSnippet(title, cmd);

  const handleExportReport = () => exportAgentReport(tab.title, st.entries, st.tokens);

  const busy = !["idle", "paused"].includes(st.phase);
  const working = st.phase === "thinking" || st.phase === "executing";
  const canSteer = working || st.phase === "awaiting_approval";
  // Input stays enabled during thinking, executing, AND awaiting_approval; only disabled when stopping or choosing prompt.
  const inputDisabled = st.phase === "stopping" || !!st.recipientPrompt || !!st.projectPrompt;
  const placeholder = working
    ? "Agent 工作中，可继续输入补充说明（Enter 排队引导，⌘↵ 立即转向）"
    : "输入自然语言或命令，AI 将智能响应";

  const pendingShow = st.pendingTool !== null && st.phase === "awaiting_approval";
  const prodWritePending =
    pendingShow &&
    !!st.pendingTool &&
    ((!!tab.hostId && getHostEnv(tab.hostId) === "prod") ||
      isProductionClusterContext(st.pendingTool.command) ||
      isProductionClusterContext(st.context?.executionTarget)) &&
    !st.pendingTool.review?.readOnly &&
    !st.pendingTool.review?.readOnlyTool &&
    st.verdict?.level !== "safe";

  const queuedView = st.queued?.length ? (
    <QueuedMessages
      queued={st.queued}
      working={working}
      onSteerQueued={(i, text) => {
        agent().removeQueued(tab.id, i);
        void agent().steerNow(tab.id, tab, text);
      }}
      onRemoveQueued={(i) => agent().removeQueued(tab.id, i)}
    />
  ) : null;

  const streamingReasoningBlock =
    st.phase === "thinking" && st.streamReasoning?.trim() ? (
      <StreamingReasoningBlock reasoning={st.streamReasoning} />
    ) : null;

  const memoryCard =
    st.pendingMemory && st.phase === "awaiting_approval" ? (
      <MemoryProposalCard
        pendingMemory={st.pendingMemory}
        onConfirm={(save) => void agent().confirmMemory(tab.id, save)}
      />
    ) : null;

  const stopControl = busy && (
    <button
      type="button"
      disabled={st.phase === "stopping"}
      onClick={() => void agent().stop(tab.id)}
      className="shrink-0 rounded border border-edge px-2 py-1 text-xs text-neutral-400 hover:bg-raised hover:text-white disabled:opacity-50"
    >
      {st.phase === "stopping" ? "停止中…" : "停止"}
    </button>
  );

  const pendingIntentCard =
    pendingShow && st.pendingTool ? (
      <IntentCard
        pending
        requireDoubleConfirm={prodWritePending}
        title={st.pendingTool.title}
        command={st.pendingTool.command}
        workingDirectory={st.pendingTool.workingDirectory}
        explanation={st.pendingTool.explanation}
        checkpoint={st.pendingTool.checkpoint}
        mcpCall={st.pendingTool.mcpCall}
        level={st.verdict?.level ?? null}
        reason={st.verdict?.reason ?? null}
        modifying={modifying}
        editValue={editValue}
        onEditValue={setEditValue}
        onApprove={() => void agent().approve(tab.id)}
        onModifyStart={() => {
          setEditValue(st.pendingTool?.command ?? "");
          setModifying(true);
        }}
        onModifySubmit={submitModify}
        onModifyCancel={() => setModifying(false)}
        onReject={() => void agent().reject(tab.id)}
      />
    ) : null;

  const composer = (
    <AgentComposer
      tab={tab}
      st={st}
      inline={inline}
      inputRef={inputRef}
      input={input}
      onInputChange={setInput}
      onKeyDown={handleComposerKeyDown}
      onSubmitSteer={() => submit(true)}
      inputDisabled={inputDisabled}
      placeholder={placeholder}
      busy={busy}
      working={working}
      canSteer={canSteer}
      attachment={attachment}
      onAttachmentChange={setAttachment}
      images={images}
      onImagesChange={setImages}
      terminalSelection={terminalSelection}
      onSelectWorkflow={(id, prompt) => {
        setInput((current) => (current ? `${current}\n${prompt}` : prompt));
        setSelectedWorkflow(id);
        inputRef.current?.focus({ preventScroll: true });
      }}
      onCancelProjectPrompt={() => {
        setInput(st.projectPrompt!.text);
        returnInputFocus.current = true;
        void agent().chooseProject(tab.id, null);
      }}
      onCancelRecipientPrompt={() => {
        setInput(st.recipientPrompt!.text);
        returnInputFocus.current = true;
        void agent().chooseProvider(tab.id, null);
      }}
      stopControl={inline ? stopControl : undefined}
    />
  );

  const noProviderBanner =
    providerCount === 0 && st.entries.length === 0 && st.phase === "idle" ? (
      <div
        role="status"
        data-testid="agent-no-provider-banner"
        className="mx-auto my-4 flex max-w-md flex-col items-center gap-2.5 rounded-xl border border-edge bg-panel/80 px-5 py-4 text-center select-none"
      >
        <p className="text-sm font-medium text-neutral-100">{tr(locale, "misc.noAiModelConfiguredYet")}</p>
        <p className="text-xs leading-relaxed text-weak">{tr(locale, "misc.addAnOpenaiCompatibleApi")}</p>
        <button
          type="button"
          onClick={() => window.dispatchEvent(new CustomEvent("conch-open-settings"))}
          className="mt-1 rounded-md border border-accent/50 bg-accent/15 px-3 py-1.5 text-xs font-medium text-accent transition-colors hover:bg-accent/25"
        >
          {tr(locale, "misc.openModelSettings")}
        </button>
      </div>
    ) : null;

  if (inline) {
    const hasFlow =
      st.entries.length > 0 ||
      busy ||
      (inputEnabled && st.phase === "paused") ||
      st.streamText.length > 0 ||
      (st.streamReasoning?.length ?? 0) > 0;

    return (
      <div
        ref={scrollRef}
        style={{ overflowAnchor: "none" }}
        tabIndex={-1}
        className="agent-flow flex h-full min-h-0 flex-col overflow-y-auto bg-bg select-none"
        onMouseDownCapture={(e) => {
          if (
            e.target instanceof HTMLElement &&
            !e.target.closest('input, textarea, button, select, summary, a, [contenteditable="true"]')
          ) {
            e.currentTarget.focus({ preventScroll: true });
          }
        }}
        onKeyDown={(e) => {
          if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "a" && !isEditableTarget(e.target)) {
            e.preventDefault();
            if (transcriptRef.current) window.getSelection()?.selectAllChildren(transcriptRef.current);
          }
        }}
      >
        {inputEnabled && (
          <AgentSessionBar
            tab={tab}
            st={st}
            busy={busy}
            onNewSession={handleNewSession}
            onExportReport={handleExportReport}
          />
        )}
        <div
          ref={transcriptRef}
          data-agent-transcript
          className="mx-auto w-full max-w-[840px] flex-1 px-4 pt-3 pb-4 select-text"
        >
          {noProviderBanner}
          {st.task && st.task.status !== "finished" && (inputEnabled || hasFlow) && (
            <AgentTaskProgress
              task={st.task}
              entries={st.entries}
              inputEnabled={inputEnabled}
              busy={busy}
              onResume={() => void agent().resume(tab.id, tab)}
              onRollback={() => void agent().rollback(tab.id)}
            />
          )}
          {hasFlow && (
            <>
              {st.entries.map((e, i) => (
                <div
                  key={i}
                  data-agent-entry={e.kind}
                  className={
                    e.kind === "intent" || e.kind === "output"
                      ? "relative ml-5 border-l border-edge pl-5 py-2"
                      : "px-4 py-2.5"
                  }
                >
                  {(e.kind === "intent" || e.kind === "output") && (
                    <span
                      className={`absolute -left-[4.5px] top-5 h-2 w-2 rounded-full border border-bg ${e.kind === "intent" ? "bg-accent" : "bg-ok"}`}
                      aria-hidden="true"
                    />
                  )}
                  {e.kind === "user" ? (
                    <div className="rounded-2xl border border-edge bg-panel px-4 py-3 font-mono text-[13px] leading-relaxed break-all shadow-2xs">
                      <div className="mb-1 flex items-center justify-between text-[11px] font-sans text-weak">
                        <span className="inline-flex items-center gap-1.5 font-medium text-accent">
                          ● 运维指令 · {tab.title}
                        </span>
                      </div>
                      <span className="mr-2 text-accent" aria-hidden="true">
                        ›
                      </span>
                      <span className="text-neutral-100 whitespace-pre-wrap">{e.text}</span>
                      {e.images?.length ? (
                        <div className="mt-2 flex flex-wrap gap-2">
                          {e.images.map((img, idx) => (
                            <img
                              key={idx}
                              src={`data:${img.mimeType};base64,${img.dataBase64}`}
                              alt={`附图 ${idx + 1}`}
                              className="h-16 w-16 rounded-lg border border-edge object-cover"
                            />
                          ))}
                        </div>
                      ) : null}
                      {e.context?.selection && (
                        <details className="mt-1.5 text-xs text-weak">
                          <summary className="cursor-pointer">
                            终端选区 · {e.context.selection.length} 字符
                          </summary>
                          <pre className="mt-2 whitespace-pre-wrap break-all">{e.context.selection}</pre>
                        </details>
                      )}
                    </div>
                  ) : (
                    renderEntry(
                      e,
                      tab.title,
                      suggest,
                      `${tab.title}> `,
                      e.kind === "summary"
                        ? (value, reason) => agent().rateSummary(tab.id, i, value, reason)
                        : undefined,
                      handleRunInShell,
                      handleSaveSnippet,
                    )
                  )}
                </div>
              ))}
              {streamingReasoningBlock}
              {st.phase === "thinking" && !st.streamText && !st.streamReasoning && (
                <div className="mx-4 my-2 flex items-center gap-2 rounded-xl border border-edge/60 bg-raised/55 px-4 py-3 text-xs text-accent">
                  <span className="animate-pulse">●</span>
                  <span>正在分析…</span>
                </div>
              )}
              {st.phase === "thinking" && st.streamText && (
                <div className="px-4 py-3">
                  <SummaryBlock text={st.streamText} streaming onSuggest={suggest} />
                </div>
              )}
              {(st.phase === "executing" || st.phase === "stopping") && (
                <div className="flex items-center gap-2 px-4 py-2 text-xs text-warn">
                  <span className="animate-pulse">●</span>
                  <span>{st.phase === "stopping" ? "正在确认命令状态…" : "执行中…"}</span>
                </div>
              )}
              {queuedView && <div className="px-4 py-1.5">{queuedView}</div>}
              {st.phase === "paused" && (
                <div
                  role="status"
                  data-testid="agent-paused-banner"
                  className="mx-4 my-2 flex items-center justify-between gap-3 rounded-xl border border-warn/40 bg-warn/10 p-3 text-xs text-warn"
                >
                  <span className="min-w-0 flex-1 whitespace-pre-wrap break-words">
                    {st.pauseReason ?? "已暂停自动执行，请检查上方命令结果后再继续。"}
                  </span>
                  {inputEnabled && (
                    <div className="flex shrink-0 items-center gap-1.5">
                      {st.task?.operation?.stage === "failed" && st.task.operation.plan.rollback && (
                        <button
                          type="button"
                          onClick={() => void agent().rollback(tab.id)}
                          className="shrink-0 rounded-md border border-danger/50 bg-danger/15 px-2.5 py-1 text-[11px] font-medium text-danger hover:bg-danger/25"
                        >
                          查看回滚方案
                        </button>
                      )}
                      <button
                        type="button"
                        onClick={() =>
                          void agent().send(tab.id, tab, "请根据上方最新命令结果继续排查或给出总结。")
                        }
                        className="shrink-0 rounded-md border border-warn/50 bg-warn/15 px-2.5 py-1 text-[11px] font-medium text-warn hover:bg-warn/25"
                      >
                        继续
                      </button>
                    </div>
                  )}
                </div>
              )}
              {memoryCard && <div className="px-4 py-2">{memoryCard}</div>}
              {pendingIntentCard && (
                <div
                  data-agent-entry="pending-intent"
                  className="relative ml-5 border-l border-edge pl-5 py-3"
                >
                  <span
                    className="absolute -left-[4.5px] top-6 h-2 w-2 rounded-full bg-warn"
                    aria-hidden="true"
                  />
                  {pendingIntentCard}
                </div>
              )}
            </>
          )}
        </div>

        {inputEnabled && composer}
      </div>
    );
  }

  return (
    <div className="flex h-full min-h-0 flex-col bg-bg select-none">
      {/* 顶部状态条：会话切换 + 阶段指示 + token 计数 */}
      <div className="flex h-9 shrink-0 items-center justify-between gap-2 border-b border-edge bg-panel px-4 text-xs">
        <div className="flex min-w-0 items-center gap-2">
          <div className="min-w-0">
            {st.phase === "idle" && <span className="text-neutral-400">Agent 就绪</span>}
            {st.phase === "thinking" && (
              <span className="flex items-center gap-2 text-accent">
                <span className="animate-pulse">●</span>
                <span>思考中…</span>
              </span>
            )}
            {(st.phase === "executing" || st.phase === "stopping") && (
              <span className="flex items-center gap-2 text-warn">
                <span className="animate-pulse">●</span>
                <span>{st.phase === "stopping" ? "正在确认命令状态…" : "执行中…"}</span>
              </span>
            )}
            {st.phase === "awaiting_approval" && <span className="text-warn">● 等待审批</span>}
          </div>
          <button
            type="button"
            disabled={st.phase === "stopping"}
            onClick={handleNewSession}
            aria-label="新建对话"
            className="inline-flex items-center gap-1 rounded border border-edge px-2 py-0.5 text-[11px] text-neutral-300 hover:bg-raised hover:text-white disabled:opacity-50"
          >
            <Plus size={11} />
            <span>新对话</span>
          </button>
        </div>
        {stopControl}
        <span className="shrink-0 font-mono text-weak">
          ↑{st.tokens.input} ↓{st.tokens.output}
        </span>
      </div>

      {/* 对话流 */}
      <div
        ref={scrollRef}
        style={{ overflowAnchor: "none" }}
        className={`min-h-0 flex-1 space-y-4 overflow-y-auto px-6 py-4 select-text ${
          st.entries.length === 0 && st.phase === "idle" ? "flex flex-col" : ""
        }`}
      >
        {st.entries.length === 0 && st.phase === "idle" && (
          <div className="m-auto flex flex-col items-center gap-3 select-none">
            {noProviderBanner ?? (
              <p className="text-sm text-neutral-400">{tr(locale, "misc.enterAQuestionOrCommand")}</p>
            )}
            <button
              onClick={() => void agent().restoreLast(tab.id, tab)}
              className="rounded-md border border-edge px-3 py-1.5 text-xs text-neutral-300 transition-colors hover:bg-raised"
            >
              {tr(locale, "agent.restoreLast")}
            </button>
          </div>
        )}
        {st.entries.map((e, i) => (
          <div key={i}>
            {renderEntry(
              e,
              tab.title,
              suggest,
              undefined,
              e.kind === "summary"
                ? (value, reason) => agent().rateSummary(tab.id, i, value, reason)
                : undefined,
              handleRunInShell,
              handleSaveSnippet,
            )}
          </div>
        ))}
        {streamingReasoningBlock}
        {st.phase === "thinking" && st.streamText && (
          <SummaryBlock text={st.streamText} streaming onSuggest={suggest} />
        )}
        {queuedView}
        {st.phase === "paused" && (
          <div
            role="status"
            data-testid="agent-paused-banner"
            className="flex items-center justify-between gap-2 rounded-lg border border-warn/40 bg-warn/10 p-3 text-xs text-warn"
          >
            <span className="min-w-0 flex-1 whitespace-pre-wrap break-words">
              {st.pauseReason ?? "已暂停自动执行，请检查上方命令结果后输入新指令继续。"}
            </span>
            <button
              type="button"
              onClick={() => void agent().send(tab.id, tab, "请根据上方最新命令结果继续排查或给出总结。")}
              className="shrink-0 rounded border border-warn/50 bg-warn/15 px-2.5 py-1 text-[11px] font-medium hover:bg-warn/25"
            >
              继续
            </button>
          </div>
        )}
        {memoryCard}
        {pendingIntentCard}
      </div>

      {/* 输入行（select-text：抵消根节点 select-none，保证输入框内 ⌘A/拖选可用） */}
      {composer}
    </div>
  );
}
