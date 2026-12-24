import type { RefObject } from "react";
import type { Terminal } from "@xterm/xterm";
import { useI18nStore } from "../../lib/i18n";
import { ipc } from "../../lib/ipc";
import { assessPaste } from "../../lib/pasteGuard";
import type { PredictiveEchoState } from "../../lib/predictiveEcho";
import type { placeShellSuggestions } from "../../lib/shellSuggestions";
import { readLastTerminalDirectory } from "../../lib/terminalContext";
import { useSessionStore, type Tab } from "../../stores/sessions";
import { SessionDiagnosticsDialog } from "./SessionDiagnosticsDialog";
import { TerminalHistorySearch } from "./TerminalHistorySearch";
import { TerminalInlineAiBar } from "./TerminalInlineAiBar";
import {
  TerminalContextMenu,
  TerminalPasteConfirmDialog,
  type PendingPasteState,
  type TerminalContextMenuState,
} from "./TerminalOverlays";
import { TerminalReconnectBanner } from "./TerminalReconnectBanner";
import { TerminalSuggestionsPopup, type SuggestionEntry } from "./TerminalSuggestionsPopup";
import type { CursorAnchor } from "./terminalHelpers";

interface Props {
  sessionId: string;
  status: Tab["status"];
  statusRef: RefObject<Tab["status"]>;
  showAgent: boolean;
  agentMode: boolean;
  agentTab?: Tab;
  termRef: RefObject<Terminal | null>;
  echoState: PredictiveEchoState;
  echoFont: { fontFamily: string; fontSize: number };
  cursorAnchor: CursorAnchor;
  contextMenu: TerminalContextMenuState | null;
  onCloseContextMenu: () => void;
  pendingPaste: PendingPasteState | null;
  onChangePendingPaste: (next: PendingPasteState | null) => void;
  suggestionRef: RefObject<HTMLDivElement | null>;
  suggestionsId: string;
  suggestionEntries: SuggestionEntry[];
  suggestionPosition: ReturnType<typeof placeShellSuggestions>;
  command: string | null;
  selected: number;
  onAcceptSuggestion: (value: string) => void;
  draggingOver: boolean;
  uploading: string | null;
  inlineAiOpen: boolean;
  onCloseInlineAi: () => void;
  onRunTerminalCommand: (cmd: string, execute: boolean) => void;
  historySearchOpen: boolean;
  history: string[];
  onCloseHistorySearch: () => void;
  onInputError: (err: string) => void;
  resumeNotice: string;
  reconnectDiagOpen: boolean;
  onOpenReconnectDiag: () => void;
  onCloseReconnectDiag: () => void;
}

export function TerminalOverlaysHost({
  sessionId,
  status,
  statusRef,
  showAgent,
  agentMode,
  agentTab,
  termRef,
  echoState,
  echoFont,
  cursorAnchor,
  contextMenu,
  onCloseContextMenu,
  pendingPaste,
  onChangePendingPaste,
  suggestionRef,
  suggestionsId,
  suggestionEntries,
  suggestionPosition,
  command,
  selected,
  onAcceptSuggestion,
  draggingOver,
  uploading,
  inlineAiOpen,
  onCloseInlineAi,
  onRunTerminalCommand,
  historySearchOpen,
  history,
  onCloseHistorySearch,
  onInputError,
  resumeNotice,
  reconnectDiagOpen,
  onOpenReconnectDiag,
  onCloseReconnectDiag,
}: Props) {
  const en = useI18nStore((s) => s.locale === "en");

  return (
    <>
      {!showAgent && echoState.active && echoState.pending && (
        <span
          data-predictive-echo
          aria-hidden="true"
          className="pointer-events-none absolute z-10 whitespace-pre border-b border-dashed border-neutral-400/70 text-neutral-300/80 select-none"
          style={{
            top: cursorAnchor.top,
            left: cursorAnchor.left,
            height: cursorAnchor.lineHeight,
            lineHeight: `${cursorAnchor.lineHeight}px`,
            fontFamily: echoFont.fontFamily,
            fontSize: `${echoFont.fontSize}px`,
          }}
        >
          {echoState.pending}
        </span>
      )}
      {!showAgent &&
        status === "open" &&
        agentTab?.kind === "ssh" &&
        (agentTab.transport === "mosh" || echoState.active) && (
          <div
            data-transport-badge
            className="pointer-events-none absolute top-2 right-5 z-10 flex items-center gap-1.5 rounded-md border border-edge bg-panel/90 px-2 py-0.5 font-mono text-[10.5px] text-neutral-300 select-none"
          >
            <span
              className={`h-1.5 w-1.5 rounded-full ${
                agentTab.transport === "mosh" ? "bg-ok" : "bg-neutral-400"
              }`}
            />
            <span>
              {agentTab.transport === "mosh"
                ? "Mosh UDP"
                : en
                  ? `Local Echo${echoState.rttMs ? ` · ${echoState.rttMs}ms` : ""}`
                  : `本地回显${echoState.rttMs ? ` · ${echoState.rttMs}ms` : ""}`}
            </span>
          </div>
        )}
      {contextMenu && (
        <TerminalContextMenu
          menu={contextMenu}
          sessionId={sessionId}
          onClose={onCloseContextMenu}
          onClear={() => termRef.current?.clear()}
          onPaste={(text) => {
            if (!termRef.current) return;
            const assessment = assessPaste(text);
            if (assessment.needsConfirm) onChangePendingPaste({ text, assessment });
            else termRef.current.paste(text);
          }}
        />
      )}
      <TerminalSuggestionsPopup
        suggestionRef={suggestionRef}
        suggestionsId={suggestionsId}
        suggestionEntries={suggestionEntries}
        suggestionPosition={suggestionPosition}
        command={command}
        selected={selected}
        onAccept={onAcceptSuggestion}
      />
      {pendingPaste && (
        <TerminalPasteConfirmDialog
          pending={pendingPaste}
          onChange={onChangePendingPaste}
          onCancel={() => {
            onChangePendingPaste(null);
            termRef.current?.focus();
          }}
          onConfirm={(text) => {
            onChangePendingPaste(null);
            if (text) termRef.current?.paste(text);
            termRef.current?.focus();
          }}
        />
      )}
      {draggingOver && (
        <div className="pointer-events-none absolute inset-2 z-30 flex items-center justify-center rounded-xl border-2 border-dashed border-accent bg-bg/85 backdrop-blur-xs">
          <p className="font-mono text-xs font-medium text-accent">
            松手即可通过 SFTP 上传至{" "}
            {readLastTerminalDirectory(sessionId)?.path || agentTab?.sftpPath || "当前目录"}
          </p>
        </div>
      )}
      {uploading && (
        <div
          role="status"
          className="pointer-events-none absolute right-4 bottom-3 z-20 rounded-md border border-accent/40 bg-panel/95 px-3 py-1.5 font-mono text-[11px] text-accent shadow-lg"
        >
          {uploading}
        </div>
      )}
      {inlineAiOpen && !agentMode && (
        <TerminalInlineAiBar
          sessionId={sessionId}
          cwd={readLastTerminalDirectory(sessionId)?.path ?? agentTab?.sftpPath ?? null}
          osHint={agentTab?.kind === "ssh" ? "Linux/POSIX SSH" : navigator.platform || "POSIX"}
          connected={status === "open"}
          onClose={() => {
            onCloseInlineAi();
            termRef.current?.focus();
          }}
          onInsert={(cmd, execute) => {
            onCloseInlineAi();
            onRunTerminalCommand(cmd, execute);
          }}
        />
      )}
      {historySearchOpen && (
        <TerminalHistorySearch
          history={history}
          onClose={() => {
            onCloseHistorySearch();
            termRef.current?.focus();
          }}
          onInsert={(cmd, execute) => {
            onCloseHistorySearch();
            if (statusRef.current === "open") {
              void ipc.ptyWrite(sessionId, execute ? `${cmd}\r` : cmd).catch((err) => {
                onInputError(String(err));
              });
            }
            termRef.current?.focus();
          }}
        />
      )}
      {status === "connecting" && (
        <div className="absolute inset-0 z-10 flex flex-col items-center justify-center gap-3 bg-bg/95 select-none">
          <span className="inline-block h-6 w-6 animate-spin rounded-full border-2 border-edge border-t-accent" />
          <p className="text-sm text-neutral-400">正在建立连接…</p>
          <p className="text-xs text-weak">首次连接会要求确认服务器指纹</p>
        </div>
      )}
      <TerminalReconnectBanner
        status={status}
        persistent={agentTab?.persistent}
        reconnectAttempt={agentTab?.reconnectAttempt}
        maxReconnectAttempts={agentTab?.maxReconnectAttempts}
        restoreIssue={agentTab?.restoreIssue}
        resumeNotice={resumeNotice}
        onRetryNow={() => {
          if (agentTab) void useSessionStore.getState().reconnectTab(agentTab.id, true);
        }}
        onCancelReconnect={() => {
          if (agentTab) useSessionStore.getState().cancelReconnect(agentTab.id);
        }}
        onOpenDiagnostics={agentTab?.kind === "ssh" ? onOpenReconnectDiag : undefined}
      />
      {reconnectDiagOpen && (
        <SessionDiagnosticsDialog
          sessionId={sessionId}
          title={agentTab?.title}
          onClose={onCloseReconnectDiag}
        />
      )}
    </>
  );
}
