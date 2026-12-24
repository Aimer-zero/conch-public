import { useEffect, useRef, useState, type RefObject, type PointerEvent } from "react";
import { clampDockHeight, dockBounds } from "../lib/dockHeight";

const fileDock = { key: "conch.file-panel-ratio", label: "调整文件面板高度" };
function savedRatio(key: string): number | null {
  try {
    const value = Number(localStorage.getItem(key));
    return value >= 0.1 && value <= 0.9 ? value : null;
  } catch {
    return null;
  }
}

export function useDockResize(
  panel: RefObject<HTMLElement | null>,
  enabled: boolean,
  editor: boolean,
  { key, label } = fileDock,
) {
  const ratio = useRef(savedRatio(key));
  const drag = useRef<{ y: number; height: number } | null>(null);
  const [available, setAvailable] = useState(0);
  const [height, setHeight] = useState(0);
  const heightRef = useRef(0);
  const apply = (value: number, space = available) => {
    const next = clampDockHeight(value, space);
    heightRef.current = next;
    setHeight(next);
  };
  const persist = () => {
    if (!available) return;
    ratio.current = heightRef.current / available;
    try {
      localStorage.setItem(key, String(ratio.current));
    } catch {
      /* Private storage may be disabled. */
    }
  };
  useEffect(() => {
    const parent = panel.current?.parentElement;
    if (!enabled || !parent) return;
    const measure = () => {
      const space = parent.getBoundingClientRect().height;
      if (space <= 0) return;
      setAvailable(space);
      apply(
        ratio.current === null
          ? editor
            ? space * 0.65
            : Math.min(320, Math.max(200, window.innerHeight * 0.3))
          : space * ratio.current,
        space,
      );
    };
    measure();
    if (typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(measure);
    observer.observe(parent);
    return () => {
      observer.disconnect();
      drag.current = null;
    };
  }, [enabled, editor, panel]);
  const end = (event: PointerEvent<HTMLDivElement>) => {
    if (!drag.current) return;
    drag.current = null;
    persist();
    if (event.currentTarget.hasPointerCapture(event.pointerId))
      event.currentTarget.releasePointerCapture(event.pointerId);
  };
  return {
    height: available > 0 ? height : undefined,
    separator: {
      role: "separator",
      tabIndex: 0,
      "aria-label": label,
      "aria-orientation": "horizontal" as const,
      "aria-valuemin": Math.round(dockBounds(available).min),
      "aria-valuemax": Math.round(dockBounds(available).max),
      "aria-valuenow": height,
      "aria-valuetext": `${height} 像素`,
      onPointerDown: (event: PointerEvent<HTMLDivElement>) => {
        if (event.button !== 0) return;
        event.preventDefault();
        event.currentTarget.focus();
        drag.current = { y: event.clientY, height: heightRef.current };
        event.currentTarget.setPointerCapture(event.pointerId);
      },
      onPointerMove: (event: PointerEvent<HTMLDivElement>) => {
        if (drag.current) apply(drag.current.height + drag.current.y - event.clientY);
      },
      onPointerUp: end,
      onPointerCancel: (event: PointerEvent<HTMLDivElement>) => {
        if (drag.current) apply(drag.current.height);
        end(event);
      },
      onKeyDown: (event: React.KeyboardEvent<HTMLDivElement>) => {
        if (!["ArrowUp", "ArrowDown", "Home", "End"].includes(event.key)) return;
        event.preventDefault();
        apply(
          event.key === "Home"
            ? dockBounds(available).min
            : event.key === "End"
              ? dockBounds(available).max
              : height + (event.key === "ArrowUp" ? 24 : -24),
        );
        persist();
      },
      onDoubleClick: () => {
        ratio.current = null;
        try {
          localStorage.removeItem(key);
        } catch {}
        apply(Math.min(320, Math.max(200, window.innerHeight * 0.3)));
      },
    },
  };
}
