/**
 * Lightweight, zero-dependency virtual scrolling range calculator and React hook
 * for large tabular datasets (SQL result grids, data browsers, logs).
 */
import { useCallback, useEffect, useRef, useState } from "react";

export interface VirtualRange {
  startIndex: number;
  endIndex: number;
  topSpacerPx: number;
  bottomSpacerPx: number;
  virtualized: boolean;
}

export function computeVirtualRange(
  totalCount: number,
  scrollTop: number,
  viewportHeight: number,
  rowHeight: number,
  overscan = 10,
  threshold = 120,
): VirtualRange {
  if (totalCount <= threshold || rowHeight <= 0) {
    return {
      startIndex: 0,
      endIndex: totalCount,
      topSpacerPx: 0,
      bottomSpacerPx: 0,
      virtualized: false,
    };
  }
  const safeHeight = Math.max(rowHeight, viewportHeight);
  const maxScrollTop = Math.max(0, totalCount * rowHeight - safeHeight);
  const safeTop = Math.min(Math.max(0, scrollTop), maxScrollTop);
  const visibleStart = Math.floor(safeTop / rowHeight);
  const visibleCount = Math.ceil(safeHeight / rowHeight);
  const startIndex = Math.max(0, visibleStart - overscan);
  const endIndex = Math.min(totalCount, visibleStart + visibleCount + overscan);
  return {
    startIndex,
    endIndex,
    topSpacerPx: startIndex * rowHeight,
    bottomSpacerPx: Math.max(0, (totalCount - endIndex) * rowHeight),
    virtualized: true,
  };
}

export function useVirtualRows(totalCount: number, rowHeight = 28, overscan = 12, threshold = 120) {
  const containerRef = useRef<HTMLDivElement>(null);
  const [scrollTop, setScrollTop] = useState(0);
  const [viewportHeight, setViewportHeight] = useState(480);
  const rafRef = useRef<number | null>(null);
  const pendingScrollTopRef = useRef(0);

  useEffect(() => {
    const el = containerRef.current;
    if (!el || typeof ResizeObserver === "undefined") return;
    const ro = new ResizeObserver((entries) => {
      const h = entries[0]?.contentRect?.height;
      if (h && h >= 120) setViewportHeight((prev) => (prev === Math.round(h) ? prev : Math.round(h)));
    });
    ro.observe(el);
    return () => ro.disconnect();
  }, []);

  useEffect(() => {
    return () => {
      if (rafRef.current !== null && typeof cancelAnimationFrame !== "undefined") {
        cancelAnimationFrame(rafRef.current);
      }
    };
  }, []);

  const onScroll = useCallback((e: React.UIEvent<HTMLDivElement>) => {
    const nextTop = e.currentTarget.scrollTop;
    pendingScrollTopRef.current = nextTop;
    if (typeof requestAnimationFrame === "undefined") {
      setScrollTop(nextTop);
      return;
    }
    if (rafRef.current !== null) return;
    rafRef.current = requestAnimationFrame(() => {
      rafRef.current = null;
      setScrollTop(pendingScrollTopRef.current);
    });
  }, []);

  const range = computeVirtualRange(totalCount, scrollTop, viewportHeight, rowHeight, overscan, threshold);
  return { containerRef, onScroll, ...range };
}
