import { useEffect, useId, useState } from "react";
import { createPortal } from "react-dom";
import { X } from "lucide-react";
import { ipc } from "../../lib/ipc";
import type { OpsEntry } from "../../lib/operations";
import { useDialog } from "../../lib/useDialog";

export function OpsActivity({ onClose }: { onClose: () => void }) {
  const heading = useId();
  const ref = useDialog(onClose);
  const [rows, setRows] = useState<OpsEntry[]>();
  const [error, setError] = useState("");
  const [confirm, setConfirm] = useState<number>();
  const [busy, setBusy] = useState(false);
  const [sent, setSent] = useState<number[]>([]);
  useEffect(() => {
    let active = true;
    void ipc.opsActivity().then(
      (data) => {
        if (active) setRows(data);
      },
      (reason) => {
        if (active) setError(String(reason));
      },
    );
    return () => {
      active = false;
    };
  }, []);

  async function publish(id: number) {
    setBusy(true);
    setError("");
    try {
      await ipc.teamPublishOperation(id);
      setSent((items) => [...items, id]);
      setConfirm(undefined);
    } catch (reason) {
      setError(String(reason));
    } finally {
      setBusy(false);
    }
  }

  return createPortal(
    <div className="fixed inset-0 z-50 grid place-items-center bg-black/60 p-3">
      <section
        className="flex max-h-[82vh] w-full max-w-3xl flex-col overflow-hidden rounded-xl border border-edge bg-panel"
        role="dialog"
        aria-modal="true"
        aria-labelledby={heading}
        tabIndex={-1}
        ref={ref}
      >
        <header className="flex shrink-0 items-center justify-between border-b border-edge px-4 py-2">
          <h2 id={heading} className="text-sm font-semibold">
            运维变更记录
          </h2>
          <button className="toolbar-button" aria-label="关闭变更记录" onClick={onClose}>
            <X size={16} />
          </button>
        </header>
        {error && (
          <p role="alert" className="break-words px-4 py-2 text-xs text-danger">
            {error}
          </p>
        )}
        {!rows && !error && (
          <p role="status" className="p-4 text-xs text-weak">
            正在读取记录…
          </p>
        )}
        {rows?.length === 0 && <p className="p-4 text-xs text-weak">还没有变更记录。</p>}
        <ul className="divide-y divide-edge overflow-auto">
          {rows?.map((row) => (
            <li key={row.id} className="px-4 py-2.5 text-xs">
              <div className="flex flex-wrap items-center gap-2">
                <strong>{row.operation}</strong>
                <span className={row.outcome === "ok" ? "text-ok" : "text-warn"}>
                  {row.outcome === "ok" ? "成功" : "失败或待核实"}
                </span>
                <time className="text-weak">{row.time}</time>
                <button
                  className="toolbar-button ml-auto"
                  disabled={busy || sent.includes(row.id)}
                  onClick={() => {
                    setError("");
                    setConfirm(row.id);
                  }}
                >
                  {sent.includes(row.id) ? "已同步" : "同步团队"}
                </button>
              </div>
              <p className="break-all text-weak">{row.target}</p>
              {confirm === row.id && (
                <div className="mt-2 flex flex-wrap items-center gap-2 border-t border-edge pt-2">
                  <span>向已连接的团队发送上方操作、目标与结果。</span>
                  <button className="toolbar-button" disabled={busy} onClick={() => setConfirm(undefined)}>
                    取消
                  </button>
                  <button
                    className="toolbar-button text-accent"
                    disabled={busy}
                    onClick={() => void publish(row.id)}
                  >
                    确认同步
                  </button>
                </div>
              )}
            </li>
          ))}
        </ul>
      </section>
    </div>,
    document.body,
  );
}
