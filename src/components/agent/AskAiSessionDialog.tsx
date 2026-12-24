import { useEffect } from "react";
import { Bot, History, MessageSquarePlus, MessagesSquare, X } from "lucide-react";
import type { AgentSessionSummary } from "../../lib/types";
import type { AskAiRequest } from "../../lib/agent/askAi";

export interface AskAiPending {
  request: AskAiRequest;
  tabId: string;
  tabTitle: string;
  currentPreview: string;
  currentBusy: boolean;
  currentSessionId: number | null;
  sessions: AgentSessionSummary[];
}

interface Props {
  pending: AskAiPending;
  onNewSession: () => void;
  onContinueCurrent: () => void;
  onSelectSession: (sessionId: number) => void;
  onCancel: () => void;
}

export function AskAiSessionDialog({
  pending,
  onNewSession,
  onContinueCurrent,
  onSelectSession,
  onCancel,
}: Props) {
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") onCancel();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onCancel]);

  const otherSessions = pending.sessions.filter((s) => s.id !== pending.currentSessionId);

  return (
    <div
      role="dialog"
      aria-modal="true"
      aria-label="选择 Agent 对话会话"
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/60 p-4 backdrop-blur-xs"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) onCancel();
      }}
    >
      <div className="w-full max-w-lg rounded-2xl border border-edge bg-panel shadow-2xl">
        <div className="flex items-center justify-between border-b border-edge px-5 py-3.5">
          <div className="flex items-center gap-2">
            <Bot size={16} className="text-accent" />
            <h2 className="text-sm font-medium text-neutral-100">选择排查会话 · {pending.tabTitle}</h2>
          </div>
          <button
            type="button"
            aria-label="关闭"
            onClick={onCancel}
            className="rounded-md p-1 text-weak hover:bg-raised hover:text-neutral-200"
          >
            <X size={15} />
          </button>
        </div>

        <div className="space-y-4 p-5">
          <div className="rounded-xl border border-edge/80 bg-bg/70 px-3.5 py-2.5 text-xs">
            <p className="text-[11px] text-weak">即将发送的问题</p>
            <p className="mt-1 line-clamp-3 whitespace-pre-wrap break-words text-neutral-200">
              {pending.request.prompt}
            </p>
            {pending.request.selection && (
              <p className="mt-1 text-[11px] text-accent">
                已附带上下文片段（{pending.request.selection.length} 字符）
              </p>
            )}
          </div>

          <div className="space-y-2">
            <button
              type="button"
              autoFocus
              onClick={onNewSession}
              className="flex w-full items-center justify-between gap-3 rounded-xl border border-accent/60 bg-accent/15 px-4 py-3 text-left transition-colors hover:bg-accent/25"
            >
              <div className="flex items-center gap-3 min-w-0">
                <MessageSquarePlus size={16} className="shrink-0 text-accent" />
                <div className="min-w-0">
                  <p className="text-xs font-medium text-neutral-100">新开独立对话排查（推荐）</p>
                  <p className="mt-0.5 text-[11px] text-weak">
                    保留原对话记录，在全新干净上下文中开始本次排查
                  </p>
                </div>
              </div>
              <span className="shrink-0 rounded bg-accent/20 px-2 py-0.5 text-[10px] font-medium text-accent">
                新建
              </span>
            </button>

            <button
              type="button"
              onClick={onContinueCurrent}
              className="flex w-full items-center justify-between gap-3 rounded-xl border border-edge bg-raised/50 px-4 py-2.5 text-left transition-colors hover:border-accent/40 hover:bg-raised"
            >
              <div className="flex items-center gap-3 min-w-0">
                <MessagesSquare size={15} className="shrink-0 text-neutral-400" />
                <div className="min-w-0">
                  <p className="text-xs font-medium text-neutral-200">
                    追加到当前对话{pending.currentBusy ? "（当前忙碌，将排队送达）" : ""}
                  </p>
                  <p className="mt-0.5 truncate text-[11px] text-weak">{pending.currentPreview}</p>
                </div>
              </div>
            </button>
          </div>

          {otherSessions.length > 0 && (
            <div className="space-y-1.5">
              <div className="flex items-center gap-1.5 text-[11px] text-weak">
                <History size={12} />
                <span>或选择历史会话继续</span>
              </div>
              <div className="max-h-44 space-y-1 overflow-y-auto pr-1">
                {otherSessions.map((s) => (
                  <button
                    key={s.id}
                    type="button"
                    onClick={() => onSelectSession(s.id)}
                    className="flex w-full items-center justify-between gap-2 rounded-lg border border-edge/60 bg-bg/50 px-3 py-2 text-left text-xs transition-colors hover:border-accent/40 hover:bg-raised"
                  >
                    <span className="min-w-0 flex-1 truncate text-neutral-300">
                      {s.preview || s.title || `会话 #${s.id}`}
                    </span>
                    <span className="shrink-0 text-[10px] text-weak">{s.messageCount} 条</span>
                  </button>
                ))}
              </div>
            </div>
          )}
        </div>

        <div className="flex justify-end border-t border-edge px-5 py-3">
          <button
            type="button"
            onClick={onCancel}
            className="rounded-md border border-edge px-3 py-1.5 text-xs text-neutral-300 hover:bg-raised"
          >
            取消
          </button>
        </div>
      </div>
    </div>
  );
}
