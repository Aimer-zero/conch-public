import { useEffect, useRef, useState, type RefObject } from "react";
import { ipc } from "./ipc";
import { readLastTerminalDirectory } from "./terminalContext";
import { useToastStore } from "../stores/toast";

interface Options {
  enabled: boolean;
  sessionId: string;
  fallbackDir?: string;
  containerRef: RefObject<HTMLElement | null>;
}

function insideElement(el: HTMLElement | null, pos?: { x: number; y: number }): boolean {
  if (!el || !pos) return false;
  const rect = el.getBoundingClientRect();
  if (rect.width <= 0 || rect.height <= 0) return false;
  const dpr = window.devicePixelRatio || 1;
  // Tauri v2 DragDropEvent position is reported in physical pixels.
  const lx = pos.x / dpr;
  const ly = pos.y / dpr;
  return lx >= rect.left && lx <= rect.right && ly >= rect.top && ly <= rect.bottom;
}

function normalizeRemoteDir(raw?: string): string {
  const trimmed = raw?.trim();
  if (!trimmed || trimmed === "~") return ".";
  return trimmed;
}

export function useTerminalDragDrop({ enabled, sessionId, fallbackDir, containerRef }: Options) {
  const [draggingOver, setDraggingOver] = useState(false);
  const [uploading, setUploading] = useState<string | null>(null);
  const mountedRef = useRef(true);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  useEffect(() => {
    if (!enabled) {
      setDraggingOver(false);
      return;
    }
    let alive = true;
    let unlisten: (() => void) | undefined;

    void import("@tauri-apps/api/webview")
      .then(({ getCurrentWebview }) =>
        getCurrentWebview().onDragDropEvent(({ payload }) => {
          if (!alive) return;
          if (payload.type === "over" || payload.type === "enter") {
            setDraggingOver(insideElement(containerRef.current, payload.position));
          } else if (payload.type === "leave") {
            setDraggingOver(false);
          } else if (payload.type === "drop") {
            const hit = insideElement(containerRef.current, payload.position);
            setDraggingOver(false);
            if (!hit || !payload.paths?.length) return;
            const rawDir = readLastTerminalDirectory(sessionId)?.path || fallbackDir;
            const targetDir = normalizeRemoteDir(rawDir);
            const displayDir = rawDir?.trim() || "远端主目录";
            const count = payload.paths.length;
            setUploading(`正在上传 ${count} 个文件至 ${displayDir}…`);
            const push = useToastStore.getState().push;
            void ipc
              .sftpTransfer(
                sessionId,
                targetDir,
                null,
                "upload",
                (p) => {
                  if (!mountedRef.current) return;
                  if (p.total > 0) {
                    const pct = Math.min(100, Math.round((p.transferred / p.total) * 100));
                    const base = p.currentPath.split("/").pop() || "";
                    setUploading(`正在上传 ${base} (${pct}%) → ${displayDir}`);
                  }
                },
                false,
                payload.paths,
                null,
                "skip",
              )
              .then((summary) => {
                if (mountedRef.current) setUploading(null);
                push(
                  "success",
                  summary
                    ? `拖拽上传完成（${summary}）→ ${displayDir}`
                    : `已通过 SFTP 上传 ${count} 个文件至 ${displayDir}`,
                );
              })
              .catch((e) => {
                if (mountedRef.current) setUploading(null);
                push("error", `拖拽上传失败：${String(e)}`);
              });
          }
        }),
      )
      .then((fn) => {
        if (!alive) fn();
        else unlisten = fn;
      })
      .catch(() => {});

    return () => {
      alive = false;
      unlisten?.();
    };
  }, [enabled, sessionId, fallbackDir, containerRef]);

  return { draggingOver, uploading };
}
