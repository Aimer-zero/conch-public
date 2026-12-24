import { Activity, RefreshCw, WifiOff, X } from "lucide-react";
import { useI18nStore, tr } from "../../lib/i18n";
import type { Tab } from "../../stores/sessions";
import "../../styles/terminal-m5.css";

interface Props {
  status: Tab["status"];
  persistent?: string;
  reconnectAttempt?: number;
  maxReconnectAttempts?: number;
  restoreIssue?: string;
  resumeNotice?: string;
  onRetryNow: () => void;
  onCancelReconnect: () => void;
  onOpenDiagnostics?: () => void;
}

export function TerminalReconnectBanner({
  status,
  persistent,
  reconnectAttempt,
  maxReconnectAttempts,
  restoreIssue,
  resumeNotice,
  onRetryNow,
  onCancelReconnect,
  onOpenDiagnostics,
}: Props) {
  const en = useI18nStore((s) => s.locale === "en");
  const showStatus = status === "closed" || status === "failed" || status === "reconnecting";
  if (!showStatus && !resumeNotice) return null;

  const tmuxTitle = persistent
    ? en
      ? `Remote tmux session: ${persistent}`
      : `远端 tmux 会话：${persistent}`
    : undefined;
  const tmuxAutoResumeLabel = tr(en, "v27.terminal.tmuxAutoResume");
  const retryNowLabel = tr(en, "v27.terminal.retryNow");
  const cancelLabel = tr(en, "v27.terminal.cancel");

  return (
    <div className="pointer-events-none absolute inset-x-0 top-0 z-10 flex justify-center p-2">
      <div
        role="status"
        aria-live="polite"
        className="conch-reconnect-banner pointer-events-auto flex flex-wrap items-center gap-2 rounded-lg border border-edge px-3 py-1.5 text-xs text-neutral-200"
      >
        {status === "reconnecting" ? (
          <>
            <RefreshCw size={12} className="shrink-0 animate-spin text-warn" aria-hidden="true" />
            <span>
              {reconnectAttempt && maxReconnectAttempts
                ? en
                  ? `Connection lost, reconnecting in place (attempt ${reconnectAttempt}/${maxReconnectAttempts}…)`
                  : `连接已断开，正在原地重连（第 ${reconnectAttempt}/${maxReconnectAttempts} 次重连…）`
                : tr(en, "v27.terminal.connectionLostReconnectingInPlace")}
            </span>
            {persistent && (
              <span
                className="rounded-full border border-ok/35 bg-ok/15 px-1.5 py-0.5 font-mono text-[10px] text-ok"
                title={tmuxTitle}
              >
                {tmuxAutoResumeLabel}
              </span>
            )}
            <button
              type="button"
              className="rounded border border-white/15 bg-white/[0.08] px-2 py-0.5 text-[11px] font-medium text-white transition-colors hover:bg-white/[0.15]"
              onClick={onRetryNow}
            >
              {retryNowLabel}
            </button>
            <button
              type="button"
              className="inline-flex items-center gap-0.5 rounded border border-edge px-2 py-0.5 text-[11px] text-weak transition-colors hover:bg-raised hover:text-neutral-100"
              onClick={onCancelReconnect}
            >
              <X size={11} aria-hidden="true" />
              {cancelLabel}
            </button>
          </>
        ) : status === "failed" ? (
          <>
            <WifiOff size={12} className="shrink-0 text-danger" aria-hidden="true" />
            <span className="text-neutral-300">
              {persistent
                ? tr(en, "v27.terminal.reconnectFailedRemoteTmuxSession")
                : tr(en, "v27.terminal.reconnectFailedOutputPreserved")}
            </span>
            {persistent && (
              <span
                className="rounded-full border border-ok/35 bg-ok/15 px-1.5 py-0.5 font-mono text-[10px] text-ok"
                title={tmuxTitle}
              >
                {tmuxAutoResumeLabel}
              </span>
            )}
            <button
              type="button"
              disabled={!!restoreIssue}
              title={restoreIssue}
              className="rounded border border-white/15 bg-white/[0.08] px-2 py-0.5 text-[11px] font-medium text-white transition-colors hover:bg-white/[0.15] disabled:opacity-40"
              onClick={onRetryNow}
            >
              {retryNowLabel}
            </button>
            {onOpenDiagnostics && (
              <button
                type="button"
                className="inline-flex items-center gap-1 rounded border border-edge bg-panel px-2 py-0.5 text-[11px] text-neutral-300 transition-colors hover:bg-raised hover:text-neutral-100"
                onClick={onOpenDiagnostics}
              >
                <Activity size={11} aria-hidden="true" />
                {tr(en, "diag.viewButton")}
              </button>
            )}
          </>
        ) : status === "closed" ? (
          <>
            <WifiOff size={12} className="shrink-0 text-weak" aria-hidden="true" />
            <span className="text-neutral-300">
              {persistent
                ? tr(en, "v27.terminal.disconnectedRemotePersistentSessionPreserved")
                : tr(en, "v27.terminal.sessionDisconnected")}
            </span>
            {persistent && (
              <span
                className="rounded-full border border-ok/35 bg-ok/15 px-1.5 py-0.5 font-mono text-[10px] text-ok"
                title={tmuxTitle}
              >
                tmux
              </span>
            )}
            <button
              type="button"
              disabled={!!restoreIssue}
              title={restoreIssue}
              className="rounded border border-white/15 bg-white/[0.08] px-2 py-0.5 text-[11px] font-medium text-white transition-colors hover:bg-white/[0.15] disabled:opacity-40"
              onClick={onRetryNow}
            >
              {retryNowLabel}
            </button>
            {onOpenDiagnostics && (
              <button
                type="button"
                className="inline-flex items-center gap-1 rounded border border-edge bg-panel px-2 py-0.5 text-[11px] text-neutral-300 transition-colors hover:bg-raised hover:text-neutral-100"
                onClick={onOpenDiagnostics}
              >
                <Activity size={11} aria-hidden="true" />
                {tr(en, "diag.viewButton")}
              </button>
            )}
          </>
        ) : (
          <span className="text-neutral-300">{resumeNotice}</span>
        )}
      </div>
    </div>
  );
}
