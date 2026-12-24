import { useId } from "react";
import { useI18nStore } from "../lib/i18n";
import { useDialog } from "../lib/useDialog";
interface Props {
  title: string;
  message: string;
  codeBlock?: string;
  confirmLabel?: string;
  cancelLabel?: string;
  danger?: boolean;
  onConfirm: () => void;
  onCancel: () => void;
}

// 破坏性操作确认对话框（骨架同 HostKeyDialog）
export function ConfirmDialog({
  title,
  message,
  codeBlock,
  confirmLabel,
  cancelLabel,
  danger = true,
  onConfirm,
  onCancel,
}: Props) {
  const locale = useI18nStore((s) => s.locale);
  const resolvedConfirm = confirmLabel ?? (locale === "en" ? "Delete" : "确认删除");
  const resolvedCancel = cancelLabel ?? (locale === "en" ? "Cancel" : "取消");
  const ref = useDialog(onCancel),
    titleId = useId(),
    messageId = useId();
  return (
    <div
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/70 backdrop-blur-sm"
      onClick={(e) => {
        if (e.target === e.currentTarget) onCancel();
      }}
    >
      <div
        ref={ref}
        role="dialog"
        aria-modal="true"
        aria-labelledby={titleId}
        aria-describedby={messageId}
        tabIndex={-1}
        className={`${codeBlock ? "w-[min(92vw,540px)]" : "w-[min(92vw,420px)]"} rounded-xl border border-edge bg-panel p-5 text-sm shadow-2xl`}
      >
        <h2 id={titleId} className="mb-3 text-base font-semibold">
          {title}
        </h2>
        <p
          id={messageId}
          className="mb-3 max-h-48 overflow-y-auto whitespace-pre-wrap break-all text-neutral-300"
        >
          {message}
        </p>
        {codeBlock !== undefined && (
          <pre
            data-testid="confirm-dialog-code"
            className="mb-4 max-h-60 overflow-auto whitespace-pre-wrap break-all rounded-lg border border-edge bg-bg/90 p-3 font-mono text-[11px] leading-relaxed text-neutral-200 select-text"
          >
            {codeBlock}
          </pre>
        )}
        <div className="flex justify-end gap-2">
          <button
            type="button"
            onClick={onCancel}
            className="rounded-md border border-edge px-3 py-1.5 hover:bg-raised"
          >
            {resolvedCancel}
          </button>
          <button
            type="button"
            onClick={onConfirm}
            className={`rounded-md px-3.5 py-1.5 font-medium transition-colors ${
              danger ? "bg-danger text-white hover:brightness-110" : "bg-neutral-100 text-bg hover:bg-white"
            }`}
          >
            {resolvedConfirm}
          </button>
        </div>
      </div>
    </div>
  );
}
