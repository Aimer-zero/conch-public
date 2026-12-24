import { AlertCircle, CheckCircle2, Info } from "lucide-react";
import { useToastStore } from "../stores/toast";

// 右下角 toast 堆栈：error 红 / success 绿 / info 蓝灰，4s 自灭（见 stores/toast.ts）
export function Toaster() {
  const toasts = useToastStore((s) => s.toasts);
  if (toasts.length === 0) return null;
  return (
    <div className="pointer-events-none fixed bottom-4 right-4 z-[60] flex flex-col gap-2">
      {toasts.map((t) => (
        <div
          key={t.id}
          role="status"
          className={`pointer-events-auto flex w-80 items-start gap-2.5 rounded-lg border bg-panel/95 px-3 py-2.5 text-sm break-all shadow-xl backdrop-blur ${
            t.kind === "error" ? "border-danger/50" : t.kind === "info" ? "border-accent/40" : "border-ok/40"
          }`}
        >
          {t.kind === "error" ? (
            <AlertCircle size={15} className="mt-px shrink-0 text-danger" />
          ) : t.kind === "info" ? (
            <Info size={15} className="mt-px shrink-0 text-accent" />
          ) : (
            <CheckCircle2 size={15} className="mt-px shrink-0 text-ok" />
          )}
          <span className="text-neutral-200">{t.text}</span>
        </div>
      ))}
    </div>
  );
}
