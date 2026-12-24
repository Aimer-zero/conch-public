import { Bot, ClipboardCopy, ClipboardPaste, Eraser, ZoomIn, ZoomOut } from "lucide-react";
import { askAi } from "../../lib/agent/askAi";
import { assessPaste, type PasteAssessment } from "../../lib/pasteGuard";
import { readTerminalPrefs, writeTerminalPrefs } from "../../lib/terminalPrefs";
import { useDialog } from "../../lib/useDialog";

export interface TerminalContextMenuState {
  x: number;
  y: number;
  selected: string;
}

export interface PendingPasteState {
  text: string;
  assessment: PasteAssessment;
}

export function TerminalContextMenu({
  menu,
  sessionId,
  onClose,
  onPaste,
  onClear,
}: {
  menu: TerminalContextMenuState;
  sessionId: string;
  onClose: () => void;
  onPaste: (text: string) => void;
  onClear: () => void;
}) {
  return (
    <div
      role="menu"
      aria-label="终端右键菜单"
      onPointerDown={(e) => e.stopPropagation()}
      style={{
        left: Math.min(menu.x, window.innerWidth - 210),
        top: Math.min(menu.y, window.innerHeight - 230),
      }}
      className="fixed z-50 w-52 rounded-lg border border-edge bg-panel py-1 text-xs shadow-2xl"
    >
      <button
        type="button"
        role="menuitem"
        disabled={!menu.selected}
        className="flex w-full items-center gap-2 px-3 py-1.5 text-left hover:bg-raised disabled:opacity-40"
        onClick={() => {
          void navigator.clipboard?.writeText(menu.selected).catch(() => {});
          onClose();
        }}
      >
        <ClipboardCopy size={13} aria-hidden="true" />
        复制选中内容
      </button>
      <button
        type="button"
        role="menuitem"
        className="flex w-full items-center gap-2 px-3 py-1.5 text-left hover:bg-raised"
        onClick={() => {
          void navigator.clipboard
            ?.readText()
            .then((text) => {
              if (text) onPaste(text);
            })
            .catch(() => {});
          onClose();
        }}
      >
        <ClipboardPaste size={13} aria-hidden="true" />
        粘贴
      </button>
      <button
        type="button"
        role="menuitem"
        disabled={!menu.selected}
        className="flex w-full items-center gap-2 px-3 py-1.5 text-left text-accent hover:bg-raised disabled:opacity-40"
        onClick={() => {
          askAi({
            prompt: "分析以下终端输出或报错，定位原因并给出处理建议：",
            selection: menu.selected,
            sessionId,
          });
          onClose();
        }}
      >
        <Bot size={13} aria-hidden="true" />
        发送选中内容给 AI
      </button>
      <div className="my-1 border-t border-edge" />
      <button
        type="button"
        role="menuitem"
        className="flex w-full items-center gap-2 px-3 py-1.5 text-left hover:bg-raised"
        onClick={() => {
          writeTerminalPrefs({ fontSize: readTerminalPrefs().fontSize + 1 });
          onClose();
        }}
      >
        <ZoomIn size={13} aria-hidden="true" />
        放大字号（⌘+）
      </button>
      <button
        type="button"
        role="menuitem"
        className="flex w-full items-center gap-2 px-3 py-1.5 text-left hover:bg-raised"
        onClick={() => {
          writeTerminalPrefs({ fontSize: readTerminalPrefs().fontSize - 1 });
          onClose();
        }}
      >
        <ZoomOut size={13} aria-hidden="true" />
        缩小字号（⌘-）
      </button>
      <button
        type="button"
        role="menuitem"
        className="flex w-full items-center gap-2 px-3 py-1.5 text-left hover:bg-raised"
        onClick={() => {
          onClear();
          onClose();
        }}
      >
        <Eraser size={13} aria-hidden="true" />
        清屏
      </button>
    </div>
  );
}

export function TerminalPasteConfirmDialog({
  pending,
  onChange,
  onCancel,
  onConfirm,
}: {
  pending: PendingPasteState;
  onChange: (next: PendingPasteState) => void;
  onCancel: () => void;
  onConfirm: (text: string) => void;
}) {
  const dialogRef = useDialog(onCancel);
  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/70 p-4 backdrop-blur-sm">
      <div
        ref={dialogRef}
        role="dialog"
        aria-modal="true"
        aria-label="确认粘贴命令"
        tabIndex={-1}
        className="w-full max-w-lg rounded-xl border border-edge bg-panel p-5 text-xs shadow-2xl"
      >
        <h3 className={`text-sm font-semibold ${pending.assessment.dangerous ? "text-danger" : "text-warn"}`}>
          {pending.assessment.dangerous ? "检测到高危命令粘贴" : "确认粘贴多行内容"}
        </h3>
        <ul className="mt-2 space-y-1 text-weak">
          {pending.assessment.reasons.map((reason) => (
            <li key={reason}>• {reason}</li>
          ))}
        </ul>
        <textarea
          aria-label="待粘贴命令内容"
          value={pending.text}
          onChange={(e) => {
            const next = e.currentTarget.value;
            onChange({ text: next, assessment: assessPaste(next) });
          }}
          className="mt-3 max-h-56 min-h-24 w-full rounded-md border border-edge bg-bg p-2.5 font-mono text-xs outline-none focus:border-accent"
        />
        <div className="mt-4 flex justify-end gap-2">
          <button
            type="button"
            className="rounded-md border border-edge px-3 py-1.5 hover:bg-raised"
            onClick={onCancel}
          >
            取消
          </button>
          <button
            type="button"
            className={`rounded-md px-3.5 py-1.5 font-medium transition-colors ${pending.assessment.dangerous ? "bg-danger text-white hover:brightness-110" : "bg-neutral-100 text-bg hover:bg-white"}`}
            onClick={() => onConfirm(pending.text)}
          >
            确认粘贴发送
          </button>
        </div>
      </div>
    </div>
  );
}
