import { useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { ipc } from "../../lib/ipc";
import type { ZmodemProgress } from "../../lib/types";

export function useZmodem(sid: string, connected: boolean) {
  const [progress, setProgress] = useState<ZmodemProgress | null>(null);
  const active = useRef(false);
  useEffect(() => {
    let disposed = false;
    active.current = false;
    setProgress(null);
    const subscription = listen<ZmodemProgress>(`zmodem://${sid}`, ({ payload }) => {
      if (disposed) return;
      active.current = payload.phase === "waiting" || payload.phase === "transferring";
      setProgress(payload);
    });
    void subscription.catch(() => {});
    return () => {
      disposed = true;
      active.current = false;
      void subscription.then((off) => off()).catch(() => {});
    };
  }, [sid]);
  useEffect(() => {
    if (connected || !active.current) return;
    active.current = false;
    setProgress((p) => p && { ...p, phase: "error", message: "连接已断开，请重新连接后重试传输" });
  }, [connected]);
  return {
    progress,
    active,
    dismiss: () => {
      if (!active.current) setProgress(null);
    },
  };
}

export function ZmodemStatus({
  sid,
  progress: p,
  onDismiss,
}: {
  sid: string;
  progress: ZmodemProgress;
  onDismiss: () => void;
}) {
  const [error, setError] = useState("");
  useEffect(() => setError(""), [p.phase]);
  const active = p.phase === "waiting" || p.phase === "transferring";
  const label =
    p.phase === "waiting"
      ? p.message
      : p.phase === "complete"
        ? `已完成 ${p.itemsDone} 项`
        : p.phase === "aborted"
          ? "已取消"
          : p.phase === "error"
            ? `失败：${p.message}`
            : `${p.currentPath.split(/[\\/]/).pop()} · ${(p.transferred / 1048576).toFixed(1)} / ${(p.total / 1048576).toFixed(1)} MiB`;
  return (
    <div
      role={p.phase === "error" ? "alert" : "status"}
      className={`shrink-0 border-b border-edge bg-panel px-3 py-2 text-xs ${p.phase === "error" ? "text-danger" : "text-weak"}`}
    >
      <div className="flex items-center gap-3">
        <span className="min-w-0 flex-1 break-words">
          ZModem {p.direction === "upload" ? "上传" : "下载"} · {label}
          {active && " · 传输期间暂停终端输入"}
          {error && ` · ${error}`}
        </span>
        <button
          className="shrink-0 rounded border border-edge px-2 py-1 hover:bg-raised"
          onClick={() =>
            active ? void ipc.zmodemCancel(sid).catch((e) => setError(String(e))) : onDismiss()
          }
        >
          {active ? "取消传输" : "关闭传输提示"}
        </button>
      </div>
      {p.phase === "transferring" && (
        <progress
          aria-label="ZModem 传输进度"
          className="mt-2 h-1 w-full accent-accent"
          max={Math.max(p.total, 1)}
          value={p.transferred}
        />
      )}
    </div>
  );
}
