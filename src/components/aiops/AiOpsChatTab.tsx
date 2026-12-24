import { useEffect, useRef, useState } from "react";
import ReactMarkdown from "react-markdown";
import remarkGfm from "remark-gfm";
import {
  Activity,
  AlertTriangle,
  CheckCircle2,
  ChevronDown,
  ChevronRight,
  GitCompare,
  Loader2,
  MessageSquare,
  Plus,
  Send,
  ShieldCheck,
  Sparkles,
  Square,
  Trash2,
  Wrench,
  XCircle,
} from "lucide-react";
import { useI18nStore } from "../../lib/i18n";
import {
  useAiOpsChatStore,
  type AiOpsChatEntry,
  type AiOpsPlanCardMeta,
  type AiOpsTargetFilter,
} from "../../stores/aiOpsChat";
import type { SystemTriageReport } from "../../lib/opsEngineIpc";

interface Props {
  scopeKey: string;
  envFilter: string;
  targetFilter?: AiOpsTargetFilter | null;
  targetFilterBadges?: string[];
  onTriageReport: (report: SystemTriageReport) => void;
  onOpenEvidence: (report?: SystemTriageReport | null) => void;
  onOpenCompare: (hostIds: number[]) => void;
  onOpenChanges: (planId?: string) => void;
  onCreateChangeDraft?: (report?: SystemTriageReport | null) => void;
  onPlanCreated: () => void;
}

function PlanApprovalCard({ plan, onOpen }: { plan: AiOpsPlanCardMeta; onOpen: (planId: string) => void }) {
  const t = useI18nStore((s) => s.t);
  return (
    <div
      data-testid="aiops-chat-plan-card"
      className="mt-2 flex flex-wrap items-center justify-between gap-2.5 rounded-xl border border-warn/35 bg-warn/[0.06] px-3 py-2.5"
    >
      <div className="min-w-0">
        <div className="flex flex-wrap items-center gap-1.5 text-xs font-medium text-neutral-100">
          <ShieldCheck size={13} className="shrink-0 text-warn" />
          <span className="truncate">{plan.title}</span>
          <span className="rounded border border-edge bg-bg px-1.5 py-0.5 font-mono text-[9.5px] uppercase text-weak">
            {plan.env}
          </span>
        </div>
        <div className="mt-0.5 flex flex-wrap items-center gap-2 text-[11px] text-weak">
          <span>{t("aiops.chatPlanCreated")}</span>
          <span>·</span>
          <span className="font-mono">
            {t("aiops.chatPlanTargets")}: {plan.targetCount}
          </span>
          {plan.canaryRequired && (
            <>
              <span>·</span>
              <span className="text-warn">{t("aiops.chatPlanCanary")}</span>
            </>
          )}
        </div>
      </div>
      <button
        type="button"
        onClick={() => onOpen(plan.id)}
        className="inline-flex shrink-0 items-center gap-1.5 rounded-lg border border-ok/40 bg-ok/15 px-3 py-1.5 text-xs font-medium text-ok transition-colors hover:bg-ok/25"
      >
        <ShieldCheck size={12} />
        <span>{t("aiops.chatOpenPlan")}</span>
      </button>
    </div>
  );
}

function ToolCallRow({
  entry,
  hidePlanCard,
  onOpenChanges,
}: {
  entry: Extract<AiOpsChatEntry, { kind: "tool" }>;
  hidePlanCard?: boolean;
  onOpenChanges: (planId: string) => void;
}) {
  const t = useI18nStore((s) => s.t);
  const [expanded, setExpanded] = useState(false);

  return (
    <div className="rounded-xl border border-edge bg-panel/75 px-3 py-2">
      <button
        type="button"
        onClick={() => setExpanded((v) => !v)}
        className="flex w-full items-center justify-between gap-2 text-left text-xs"
      >
        <span className="flex min-w-0 items-center gap-2">
          {entry.status === "running" ? (
            <Loader2 size={13} className="shrink-0 animate-spin text-neutral-300" />
          ) : entry.status === "done" ? (
            <CheckCircle2 size={13} className="shrink-0 text-ok" />
          ) : (
            <XCircle size={13} className="shrink-0 text-danger" />
          )}
          <Wrench size={11} className="shrink-0 text-weak" />
          <span className="truncate font-mono text-[11px] text-neutral-200">{entry.toolName}</span>
          <span className="hidden truncate text-[10.5px] text-weak sm:inline">· {entry.serverName}</span>
        </span>
        <span className="flex shrink-0 items-center gap-2 font-mono text-[10.5px] text-weak">
          {entry.status === "running" ? (
            <span>{t("aiops.chatRunningTool")}</span>
          ) : (
            <span>{entry.durationMs}ms</span>
          )}
          {expanded ? <ChevronDown size={12} /> : <ChevronRight size={12} />}
        </span>
      </button>

      {expanded && (
        <div className="mt-2 space-y-2 border-t border-edge/70 pt-2">
          {Object.keys(entry.args ?? {}).length > 0 && (
            <pre className="max-h-28 overflow-auto rounded-lg border border-edge/60 bg-bg p-2 font-mono text-[10.5px] text-weak">
              {JSON.stringify(entry.args, null, 2)}
            </pre>
          )}
          {entry.output && (
            <pre className="max-h-56 overflow-auto whitespace-pre-wrap rounded-lg border border-edge/60 bg-bg p-2.5 font-mono text-[10.5px] text-neutral-300">
              {entry.output}
            </pre>
          )}
        </div>
      )}

      {entry.planCard && !hidePlanCard && <PlanApprovalCard plan={entry.planCard} onOpen={onOpenChanges} />}
    </div>
  );
}

function AssistantMarkdown({ text, streaming }: { text: string; streaming?: boolean }) {
  return (
    <div className="text-[12.5px] leading-relaxed text-neutral-200 [&_blockquote]:border-l-2 [&_blockquote]:border-edge [&_blockquote]:pl-3 [&_blockquote]:text-neutral-400 [&_h1]:mb-1.5 [&_h1]:mt-2 [&_h1]:text-sm [&_h1]:font-semibold [&_h1]:text-neutral-100 [&_h2]:mb-1.5 [&_h2]:mt-2 [&_h2]:text-[13px] [&_h2]:font-semibold [&_h2]:text-neutral-100 [&_h3]:mb-1 [&_h3]:mt-1.5 [&_h3]:text-xs [&_h3]:font-semibold [&_h3]:text-neutral-100 [&_hr]:border-edge [&_li]:my-0.5 [&_ol]:my-1.5 [&_ol]:list-decimal [&_ol]:pl-5 [&_p]:my-1.5 [&_strong]:font-semibold [&_strong]:text-neutral-100 [&_table]:my-2 [&_table]:w-full [&_table]:border-collapse [&_table]:text-[11px] [&_ul]:my-1.5 [&_ul]:list-disc [&_ul]:pl-5">
      <ReactMarkdown
        remarkPlugins={[remarkGfm]}
        components={{
          img() {
            return null;
          },
          pre({ children }) {
            return (
              <pre className="my-2 overflow-x-auto rounded-lg border border-edge bg-bg p-2.5 font-mono text-[11px] text-neutral-300">
                {children}
              </pre>
            );
          },
          code({ className, children }) {
            const s = String(children ?? "").replace(/\n$/, "");
            if (className?.includes("language-")) {
              return <code className="font-mono text-[11px] text-neutral-200">{s}</code>;
            }
            return (
              <code className="rounded bg-white/[0.07] px-1.5 py-0.5 font-mono text-[11px] text-neutral-100">
                {s}
              </code>
            );
          },
          table({ children }) {
            return (
              <div className="my-2 overflow-x-auto">
                <table className="w-full border-collapse text-[11px]">{children}</table>
              </div>
            );
          },
          thead({ children }) {
            return <thead className="bg-bg/80">{children}</thead>;
          },
          th({ children }) {
            return (
              <th className="border border-edge px-2 py-1 text-left font-medium text-neutral-200">
                {children}
              </th>
            );
          },
          td({ children }) {
            return <td className="border border-edge px-2 py-1 align-top text-neutral-300">{children}</td>;
          },
        }}
      >
        {text}
      </ReactMarkdown>
      {streaming && <span className="animate-pulse text-neutral-300">▍</span>}
    </div>
  );
}

export function AiOpsChatTab({
  scopeKey,
  envFilter,
  targetFilter,
  targetFilterBadges,
  onTriageReport,
  onOpenEvidence,
  onOpenCompare,
  onOpenChanges,
  onCreateChangeDraft,
  onPlanCreated,
}: Props) {
  const t = useI18nStore((s) => s.t);
  const {
    loaded,
    sessions,
    activeSessionId,
    running,
    streamText,
    streamReasoning,
    loadSessions,
    createSession,
    selectSession,
    deleteSession,
    updateActiveScope,
    sendMessage,
    stop,
  } = useAiOpsChatStore();

  const [draft, setDraft] = useState("");
  const scrollRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    if (!loaded) void loadSessions();
  }, [loaded, loadSessions]);

  useEffect(() => {
    if (loaded && activeSessionId) {
      updateActiveScope(scopeKey, envFilter, targetFilter, targetFilterBadges);
    }
  }, [loaded, activeSessionId, scopeKey, envFilter, targetFilter, targetFilterBadges, updateActiveScope]);

  const activeSession = sessions.find((s) => s.id === activeSessionId) ?? sessions[0];

  useEffect(() => {
    if (scrollRef.current) {
      scrollRef.current.scrollTop = scrollRef.current.scrollHeight;
    }
  }, [activeSession?.entries.length, streamText, streamReasoning, running]);

  const handleSend = (overrideText?: string) => {
    const content = (overrideText ?? draft).trim();
    if (!content || running) return;
    if (!overrideText) setDraft("");
    void sendMessage(content, {
      scopeKey,
      envFilter,
      targetFilter,
      targetFilterBadges,
      onTriageReport,
      onPlanCreated,
    });
  };

  const starters = [t("aiops.chatStarterHealth"), t("aiops.chatStarterCompare"), t("aiops.chatStarterSlow")];

  return (
    <div className="flex min-h-0 flex-1 overflow-hidden" data-testid="aiops-chat-tab">
      {/* Left Sessions Rail */}
      <aside className="hidden w-64 shrink-0 flex-col border-r border-edge bg-sidebar md:flex">
        <div className="flex items-center justify-between border-b border-edge px-3 py-2.5">
          <span className="flex items-center gap-1.5 text-xs font-medium text-neutral-200">
            <MessageSquare size={13} />
            <span>{t("aiops.chatSessions")}</span>
          </span>
          <button
            type="button"
            disabled={running}
            onClick={() => createSession(scopeKey, envFilter)}
            className="inline-flex items-center gap-1 rounded-md border border-edge bg-panel px-2 py-1 text-[11px] text-neutral-200 transition-colors hover:border-white/20 hover:text-white disabled:opacity-45"
          >
            <Plus size={11} />
            <span>{t("aiops.chatNewSession")}</span>
          </button>
        </div>
        <div className="min-h-0 flex-1 space-y-1 overflow-y-auto p-2">
          {sessions.map((s) => {
            const isActive = s.id === activeSession?.id;
            return (
              <div
                key={s.id}
                className={`group flex items-center gap-1 rounded-lg border px-2.5 py-2 transition-colors ${
                  isActive ? "border-white/20 bg-white/[0.08]" : "border-transparent hover:bg-white/[0.04]"
                }`}
              >
                <button
                  type="button"
                  disabled={running && !isActive}
                  onClick={() => selectSession(s.id)}
                  className="min-w-0 flex-1 text-left"
                >
                  <div className="truncate text-xs font-medium text-neutral-100">
                    {s.title || t("aiops.chatNewSession")}
                  </div>
                  <div className="mt-0.5 flex items-center gap-1.5 font-mono text-[10px] text-weak">
                    <span className="truncate">
                      {s.scopeKey === "all"
                        ? t("aiops.scopeAll")
                        : s.scopeKey.replace(/^(?:group|service):/, "")}
                    </span>
                    <span>·</span>
                    <span className="shrink-0">{s.updatedAt.slice(5, 16).replace("T", " ")}</span>
                  </div>
                </button>
                <button
                  type="button"
                  disabled={running && isActive}
                  aria-label={t("aiops.chatDeleteSession")}
                  onClick={() => deleteSession(s.id)}
                  className="shrink-0 rounded p-1 text-weak opacity-0 transition-opacity hover:bg-bg hover:text-danger group-hover:opacity-100 disabled:opacity-0"
                >
                  <Trash2 size={11} />
                </button>
              </div>
            );
          })}
        </div>
      </aside>

      {/* Main Conversation Stream */}
      <div className="flex min-h-0 flex-1 flex-col bg-bg">
        <div ref={scrollRef} className="min-h-0 flex-1 overflow-y-auto px-5 py-4">
          {!activeSession || (activeSession.entries.length === 0 && !running) ? (
            <div className="mx-auto flex h-full max-w-2xl flex-col items-center justify-center py-8 text-center">
              <span className="flex h-10 w-10 items-center justify-center rounded-xl border border-edge bg-panel text-neutral-200">
                <Sparkles size={18} />
              </span>
              <h2 className="mt-3 text-sm font-medium text-neutral-100">{t("aiops.chatEmptyTitle")}</h2>
              <div className="mt-5 grid w-full grid-cols-1 gap-2 sm:grid-cols-3">
                {starters.map((prompt, idx) => (
                  <button
                    key={idx}
                    type="button"
                    onClick={() => handleSend(prompt)}
                    className="rounded-xl border border-edge bg-panel/80 p-3 text-left text-[11.5px] leading-relaxed text-neutral-300 transition-colors hover:border-white/20 hover:bg-panel hover:text-neutral-100"
                  >
                    {prompt}
                  </button>
                ))}
              </div>
            </div>
          ) : (
            <div className="mx-auto max-w-3xl space-y-3">
              {activeSession.entries.map((entry, idx) => {
                if (entry.kind === "user") {
                  return (
                    <div key={entry.id} className="flex justify-end">
                      <div className="max-w-[85%] rounded-2xl border border-white/15 bg-panel px-3.5 py-2.5 text-xs text-neutral-100">
                        {entry.scopeLabel && (
                          <div className="mb-1 font-mono text-[10px] text-weak">{entry.scopeLabel}</div>
                        )}
                        <div className="whitespace-pre-wrap leading-relaxed">{entry.text}</div>
                      </div>
                    </div>
                  );
                }

                if (entry.kind === "tool") {
                  const shownInLaterAssistant =
                    !!entry.planCard &&
                    activeSession.entries.some(
                      (other) => other.kind === "assistant" && other.planCard?.id === entry.planCard?.id,
                    );
                  return (
                    <ToolCallRow
                      key={entry.id}
                      entry={entry}
                      hidePlanCard={shownInLaterAssistant}
                      onOpenChanges={(planId) => onOpenChanges(planId)}
                    />
                  );
                }

                if (entry.kind === "error") {
                  return (
                    <div
                      key={entry.id}
                      className="flex items-start gap-2 rounded-xl border border-danger/35 bg-danger/[0.08] px-3.5 py-2.5 text-xs text-danger"
                    >
                      <AlertTriangle size={14} className="mt-0.5 shrink-0" />
                      <span className="whitespace-pre-wrap">{entry.text}</span>
                    </div>
                  );
                }

                return (
                  <div key={entry.id} className="rounded-2xl border border-edge bg-panel/90 px-4 py-3">
                    {entry.reasoning && (
                      <details className="mb-2 rounded-lg border border-edge/70 bg-bg/70 px-2.5 py-1.5 text-[11px] text-weak">
                        <summary className="cursor-pointer select-none font-medium text-neutral-400">
                          {t("aiops.chatReasoning")}
                        </summary>
                        <pre className="mt-1.5 whitespace-pre-wrap font-sans text-[11px] leading-relaxed text-weak">
                          {entry.reasoning}
                        </pre>
                      </details>
                    )}

                    <AssistantMarkdown text={entry.text} />

                    {entry.planCard && (
                      <PlanApprovalCard plan={entry.planCard} onOpen={(planId) => onOpenChanges(planId)} />
                    )}

                    {(() => {
                      const entryTriage =
                        entry.triageReport ??
                        (entry.hasTriageEvidence &&
                        idx ===
                          activeSession.entries.reduce(
                            (last, item, i) =>
                              item.kind === "assistant" && item.hasTriageEvidence ? i : last,
                            -1,
                          )
                          ? activeSession.latestTriage
                          : null);
                      const hasBoundEvidence = Boolean(entryTriage);
                      if (
                        !hasBoundEvidence &&
                        !(entry.compareHostIds && entry.compareHostIds.length >= 2) &&
                        !entry.planCard
                      ) {
                        return null;
                      }
                      return (
                        <div className="mt-3 flex flex-wrap items-center gap-2 border-t border-edge/70 pt-2.5">
                          {hasBoundEvidence && (
                            <button
                              type="button"
                              onClick={() => onOpenEvidence(entryTriage)}
                              className="inline-flex items-center gap-1.5 rounded-lg border border-edge bg-bg px-2.5 py-1 text-[11px] text-neutral-200 transition-colors hover:border-white/20 hover:text-white"
                            >
                              <Activity size={11} />
                              <span>{t("aiops.chatViewEvidence")}</span>
                            </button>
                          )}
                          {entry.compareHostIds && entry.compareHostIds.length >= 2 && (
                            <button
                              type="button"
                              onClick={() => onOpenCompare(entry.compareHostIds!)}
                              className="inline-flex items-center gap-1.5 rounded-lg border border-edge bg-bg px-2.5 py-1 text-[11px] text-neutral-200 transition-colors hover:border-white/20 hover:text-white"
                            >
                              <GitCompare size={11} />
                              <span>{t("aiops.chatOpenCompare")}</span>
                            </button>
                          )}
                          {!entry.planCard && hasBoundEvidence && (
                            <button
                              type="button"
                              onClick={() =>
                                onCreateChangeDraft
                                  ? onCreateChangeDraft(entryTriage)
                                  : onOpenChanges(undefined)
                              }
                              className="inline-flex items-center gap-1.5 rounded-lg border border-edge bg-bg px-2.5 py-1 text-[11px] text-neutral-200 transition-colors hover:border-white/20 hover:text-white"
                            >
                              <ShieldCheck size={11} />
                              <span>{t("aiops.actionCreatePlan")}</span>
                            </button>
                          )}
                        </div>
                      );
                    })()}
                  </div>
                );
              })}

              {running && (
                <div className="rounded-2xl border border-edge bg-panel/80 px-4 py-3">
                  {streamReasoning && (
                    <div className="mb-2 rounded-lg border border-edge/60 bg-bg/70 px-2.5 py-1.5 text-[11px] text-weak">
                      <div className="mb-1 font-medium text-neutral-400">{t("aiops.chatReasoning")}</div>
                      <pre className="whitespace-pre-wrap font-sans text-[11px] leading-relaxed text-weak">
                        {streamReasoning}
                      </pre>
                    </div>
                  )}
                  {streamText ? (
                    <AssistantMarkdown text={streamText} streaming />
                  ) : (
                    <div className="flex items-center gap-2 text-xs text-weak">
                      <Loader2 size={13} className="animate-spin text-neutral-300" />
                      <span>{t("aiops.chatThinking")}</span>
                    </div>
                  )}
                </div>
              )}
            </div>
          )}
        </div>

        {/* Bottom Composer */}
        <div className="shrink-0 border-t border-edge bg-sidebar/80 px-5 py-3">
          <form
            onSubmit={(e) => {
              e.preventDefault();
              handleSend();
            }}
            className="mx-auto flex max-w-3xl items-end gap-2 rounded-xl border border-edge bg-panel p-2 focus-within:border-white/25"
          >
            <textarea
              rows={2}
              value={draft}
              onChange={(e) => setDraft(e.target.value)}
              onKeyDown={(e) => {
                if (e.nativeEvent.isComposing || e.keyCode === 229) return;
                if (e.key === "Enter" && !e.shiftKey) {
                  e.preventDefault();
                  handleSend();
                }
              }}
              placeholder={t("aiops.chatInputPlaceholder")}
              className="min-h-[42px] max-h-36 flex-1 resize-none bg-transparent px-2 py-1 text-xs leading-relaxed text-neutral-100 placeholder:text-weak focus:outline-none"
            />
            {running ? (
              <button
                type="button"
                onClick={() => void stop()}
                className="inline-flex h-8 shrink-0 items-center gap-1.5 rounded-lg border border-danger/40 bg-danger/15 px-3 text-xs font-medium text-danger transition-colors hover:bg-danger/25"
              >
                <Square size={11} />
                <span>{t("aiops.chatStop")}</span>
              </button>
            ) : (
              <button
                type="submit"
                disabled={!draft.trim()}
                className="inline-flex h-8 shrink-0 items-center gap-1.5 rounded-lg border border-white/15 bg-white/[0.1] px-3 text-xs font-medium text-white transition-colors hover:bg-white/[0.16] disabled:opacity-40"
              >
                <Send size={12} />
                <span>{t("aiops.chatSend")}</span>
              </button>
            )}
          </form>
        </div>
      </div>
    </div>
  );
}
