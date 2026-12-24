import { tr } from "../lib/i18n";
import { useEffect, useMemo, useRef, useState, type CSSProperties, type ReactNode } from "react";
import { Columns2, Rows2, Server, SquareSplitHorizontal, Terminal } from "lucide-react";
import {
  clampSplitRatio,
  computeSplitLayout,
  type SplitDirection,
  type SplitHandleRect,
  type SplitNode,
} from "../lib/splitTree";
import type { Host } from "../lib/types";
import type { Tab } from "../stores/sessions";

interface SplitPaneContainerProps {
  tree: SplitNode | null;
  focusedTabId?: string | null;
  tabs: Tab[];
  visibleIds: string[];
  splitDirection?: "columns" | "rows";
  onResize: (splitId: string, ratio: number) => void;
  renderPane: (tab: Tab, meta: { isSplit: boolean; isVisible: boolean; style: CSSProperties }) => ReactNode;
  empty?: ReactNode;
}

export function SplitPaneContainer({
  tree,
  focusedTabId,
  tabs,
  visibleIds,
  splitDirection = "columns",
  onResize,
  renderPane,
  empty,
}: SplitPaneContainerProps) {
  const containerRef = useRef<HTMLDivElement>(null);
  const [draggingId, setDraggingId] = useState<string | null>(null);

  const layout = useMemo(() => {
    if (focusedTabId || !tree) return null;
    return computeSplitLayout(tree);
  }, [focusedTabId, tree]);

  const isSplit = !focusedTabId && visibleIds.length > 1 && !!layout && Object.keys(layout.leaves).length > 1;

  function beginDrag(handle: SplitHandleRect, e: React.PointerEvent<HTMLDivElement>) {
    if (e.button !== 0) return;
    const container = containerRef.current;
    if (!container) return;
    e.preventDefault();
    e.stopPropagation();
    const rect = container.getBoundingClientRect();
    if (rect.width <= 0 || rect.height <= 0) return;
    setDraggingId(handle.id);

    const onMove = (ev: PointerEvent) => {
      if (handle.direction === "horizontal") {
        const parentLeft = rect.left + (handle.parentRect.x / 100) * rect.width;
        const parentWidth = (handle.parentRect.w / 100) * rect.width;
        if (parentWidth <= 0) return;
        const ratio = clampSplitRatio((ev.clientX - parentLeft) / parentWidth);
        onResize(handle.id, ratio);
      } else {
        const parentTop = rect.top + (handle.parentRect.y / 100) * rect.height;
        const parentHeight = (handle.parentRect.h / 100) * rect.height;
        if (parentHeight <= 0) return;
        const ratio = clampSplitRatio((ev.clientY - parentTop) / parentHeight);
        onResize(handle.id, ratio);
      }
    };

    const onEnd = () => {
      setDraggingId(null);
      window.removeEventListener("pointermove", onMove);
      window.removeEventListener("pointerup", onEnd);
      window.removeEventListener("pointercancel", onEnd);
    };

    window.addEventListener("pointermove", onMove);
    window.addEventListener("pointerup", onEnd);
    window.addEventListener("pointercancel", onEnd);
  }

  function handleKeyResize(handle: SplitHandleRect, e: React.KeyboardEvent<HTMLDivElement>) {
    const isH = handle.direction === "horizontal";
    if (e.key === "0") {
      e.preventDefault();
      onResize(handle.id, 0.5);
      return;
    }
    if (e.key === "Home") {
      e.preventDefault();
      onResize(handle.id, 0.15);
      return;
    }
    if (e.key === "End") {
      e.preventDefault();
      onResize(handle.id, 0.85);
      return;
    }
    const delta = isH
      ? e.key === "ArrowLeft"
        ? -0.05
        : e.key === "ArrowRight"
          ? 0.05
          : 0
      : e.key === "ArrowUp"
        ? -0.05
        : e.key === "ArrowDown"
          ? 0.05
          : 0;
    if (delta !== 0) {
      e.preventDefault();
      onResize(handle.id, clampSplitRatio(handle.ratio + delta));
    }
  }

  if (tabs.length === 0) {
    return (
      <div className="min-h-0 flex-1 overflow-hidden rounded-lg border border-edge/80 bg-bg">{empty}</div>
    );
  }

  return (
    <div
      ref={containerRef}
      data-split-container={isSplit ? "true" : "false"}
      className="relative min-h-0 flex-1 overflow-hidden rounded-lg border border-edge/80 bg-bg"
    >
      {tabs.map((tab) => {
        const isVisible = focusedTabId ? tab.id === focusedTabId : visibleIds.includes(tab.id);
        const leafRect = isVisible && isSplit ? layout?.leaves[tab.id] : undefined;
        const legacyThreePaneHint: CSSProperties =
          isVisible && visibleIds.length === 3 && tab.id === visibleIds[2]
            ? splitDirection === "columns"
              ? { gridColumn: "1 / -1" }
              : { gridRow: "1 / -1", gridColumn: "2" }
            : {};

        const style: CSSProperties = !isVisible
          ? {}
          : leafRect
            ? {
                position: "absolute",
                left: `${leafRect.x}%`,
                top: `${leafRect.y}%`,
                width: `${leafRect.w}%`,
                height: `${leafRect.h}%`,
                ...legacyThreePaneHint,
              }
            : {
                position: "absolute",
                inset: 0,
                ...legacyThreePaneHint,
              };

        return renderPane(tab, { isSplit, isVisible, style });
      })}

      {isSplit &&
        layout?.handles.map((handle) => {
          const isH = handle.direction === "horizontal";
          const isDragging = draggingId === handle.id;
          const handleStyle: CSSProperties = isH
            ? {
                position: "absolute",
                left: `calc(${handle.x}% - 3px)`,
                top: `${handle.y}%`,
                width: 6,
                height: `${handle.h}%`,
                zIndex: 25,
                cursor: "col-resize",
                touchAction: "none",
              }
            : {
                position: "absolute",
                left: `${handle.x}%`,
                top: `calc(${handle.y}% - 3px)`,
                width: `${handle.w}%`,
                height: 6,
                zIndex: 25,
                cursor: "row-resize",
                touchAction: "none",
              };

          return (
            <div
              key={handle.id}
              role="separator"
              tabIndex={0}
              aria-label={isH ? "调整左右分屏比例" : "调整上下分屏比例"}
              aria-orientation={isH ? "vertical" : "horizontal"}
              aria-valuemin={15}
              aria-valuemax={85}
              aria-valuenow={Math.round(handle.ratio * 100)}
              title="拖动调整分屏大小 · 双击恢复 50/50"
              style={handleStyle}
              onPointerDown={(e) => beginDrag(handle, e)}
              onDoubleClick={(e) => {
                e.preventDefault();
                e.stopPropagation();
                onResize(handle.id, 0.5);
              }}
              onKeyDown={(e) => handleKeyResize(handle, e)}
              className="group flex items-center justify-center focus-visible:outline-none"
            >
              <span
                aria-hidden="true"
                className={`block transition-colors ${
                  isH ? "h-full w-px group-hover:w-[2px]" : "h-px w-full group-hover:h-[2px]"
                } ${isDragging ? "bg-accent" : "bg-white/[0.12] group-hover:bg-accent/70 group-focus-visible:bg-accent"}`}
              />
            </div>
          );
        })}
    </div>
  );
}

export function SplitTargetMenu({
  hosts,
  disabled,
  en,
  onSplitLocal,
  onSplitHost,
}: {
  hosts: Host[];
  disabled?: boolean;
  en?: boolean;
  onSplitLocal: (direction: SplitDirection) => void;
  onSplitHost: (host: Host, direction: SplitDirection) => void;
}) {
  const [open, setOpen] = useState(false);
  const [direction, setDirection] = useState<SplitDirection>("horizontal");
  const rootRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (!open) return;
    const onPointer = (e: PointerEvent) => {
      if (!rootRef.current?.contains(e.target as Node)) setOpen(false);
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") setOpen(false);
    };
    document.addEventListener("pointerdown", onPointer, true);
    document.addEventListener("keydown", onKey);
    return () => {
      document.removeEventListener("pointerdown", onPointer, true);
      document.removeEventListener("keydown", onKey);
    };
  }, [open]);

  return (
    <div ref={rootRef} className="relative">
      <button
        type="button"
        disabled={disabled}
        aria-haspopup="menu"
        aria-expanded={open}
        aria-label={tr(en, "app.openHostOrLocalShell")}
        title={tr(en, "app.openAnyHostOrLocal")}
        onClick={() => setOpen((v) => !v)}
        className="ui-icon-btn ui-icon-btn-sm"
      >
        <SquareSplitHorizontal size={14} aria-hidden="true" />
      </button>
      {open && (
        <div
          role="menu"
          aria-label={tr(en, "app.openInSplitPane")}
          className="absolute right-0 top-[calc(100%+5px)] z-50 w-60 max-w-[calc(100vw-24px)] rounded-lg border border-edge bg-panel p-1.5 text-xs shadow-2xl"
        >
          <div className="mb-1.5 flex items-center gap-1 rounded-md border border-edge bg-bg p-0.5 text-[11px]">
            <button
              type="button"
              aria-pressed={direction === "horizontal"}
              onClick={() => setDirection("horizontal")}
              className={`flex flex-1 items-center justify-center gap-1 rounded px-2 py-0.5 ${direction === "horizontal" ? "bg-raised font-medium text-white" : "text-weak hover:text-neutral-200"}`}
            >
              <Columns2 size={11} />
              {tr(en, "app.right")}
            </button>
            <button
              type="button"
              aria-pressed={direction === "vertical"}
              onClick={() => setDirection("vertical")}
              className={`flex flex-1 items-center justify-center gap-1 rounded px-2 py-0.5 ${direction === "vertical" ? "bg-raised font-medium text-white" : "text-weak hover:text-neutral-200"}`}
            >
              <Rows2 size={11} />
              {tr(en, "app.bottom")}
            </button>
          </div>
          <button
            type="button"
            role="menuitem"
            onClick={() => {
              setOpen(false);
              onSplitLocal(direction);
            }}
            className="flex w-full items-center gap-2 rounded px-2 py-1.5 text-left text-neutral-100 hover:bg-raised"
          >
            <Terminal size={12} className="shrink-0 text-weak" />
            <span>{tr(en, "tabbar.newLocal")}</span>
          </button>
          {hosts.length > 0 && <div className="my-1 border-t border-edge" />}
          <div className="max-h-52 overflow-y-auto space-y-0.5">
            {hosts.map((h) => (
              <button
                key={h.id}
                type="button"
                role="menuitem"
                onClick={() => {
                  setOpen(false);
                  onSplitHost(h, direction);
                }}
                className="flex w-full items-center gap-2 rounded px-2 py-1.5 text-left text-neutral-200 hover:bg-raised"
              >
                <Server size={12} className="shrink-0 text-weak" />
                <span className="min-w-0 flex-1 truncate">{h.alias}</span>
                <span className="shrink-0 font-mono text-[10px] text-weak">{h.host}</span>
              </button>
            ))}
          </div>
        </div>
      )}
    </div>
  );
}
