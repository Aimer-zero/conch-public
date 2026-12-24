import { useEffect, useRef, useState, type PointerEvent } from "react";

export function KubernetesGroupResize({
  index,
  left,
  right,
  onResize,
}: {
  index: number;
  left: number;
  right: number;
  onResize: (left: number, right: number) => void;
}) {
  const [preview, setPreview] = useState<number>();
  const drag = useRef<{
    pointer: number;
    x: number;
    width: number;
    total: number;
    left: number;
    right: number;
    before: HTMLElement;
    after: HTMLElement;
    next: [number, number];
  } | null>(null);
  function weights(width: number, total: number, weight = left + right): [number, number] {
    if (total <= 0) return [left, right];
    const min = Math.min(320, total / 2);
    const next = (Math.max(min, Math.min(total - min, width)) / total) * weight;
    return [next, weight - next];
  }
  function restore() {
    const start = drag.current;
    if (!start) return;
    start.before.style.flexGrow = String(start.left);
    start.after.style.flexGrow = String(start.right);
    drag.current = null;
  }
  useEffect(() => () => restore(), []);
  function end(event: PointerEvent<HTMLDivElement>, cancel = false) {
    if (drag.current?.pointer !== event.pointerId) return;
    const next = drag.current.next;
    restore();
    setPreview(undefined);
    if (!cancel) onResize(...next);
    if (event.currentTarget.hasPointerCapture(event.pointerId))
      event.currentTarget.releasePointerCapture(event.pointerId);
  }
  return (
    <div
      role="separator"
      tabIndex={0}
      aria-orientation="vertical"
      aria-label={`调整资源分组 ${index} 和 ${index + 1} 的宽度`}
      aria-valuemin={0}
      aria-valuemax={100}
      aria-valuenow={preview ?? Math.round((left / (left + right)) * 100)}
      aria-valuetext={`左侧 ${preview ?? Math.round((left / (left + right)) * 100)}%`}
      title="左右拖动调整分组宽度 · 双击均分 · 方向键微调"
      className="kube-group-resize"
      onPointerDown={(event) => {
        if (event.button !== 0) return;
        const before = event.currentTarget.previousElementSibling as HTMLElement | null;
        const after = event.currentTarget.nextElementSibling as HTMLElement | null;
        const previous = before?.getBoundingClientRect().width ?? 0;
        const next = after?.getBoundingClientRect().width ?? 0;
        if (!before || !after || !previous || !next) return;
        event.preventDefault();
        event.currentTarget.focus({ preventScroll: true });
        drag.current = {
          pointer: event.pointerId,
          x: event.clientX,
          width: previous,
          total: previous + next,
          left,
          right,
          before,
          after,
          next: [left, right],
        };
        event.currentTarget.setPointerCapture(event.pointerId);
      }}
      onPointerMove={(event) => {
        const start = drag.current;
        if (start?.pointer !== event.pointerId) return;
        start.next = weights(start.width + event.clientX - start.x, start.total, start.left + start.right);
        // Preview in the layout; persist once on release instead of queueing native DB writes per pixel.
        start.before.style.flexGrow = String(start.next[0]);
        start.after.style.flexGrow = String(start.next[1]);
        setPreview(Math.round((start.next[0] / (start.left + start.right)) * 100));
      }}
      onPointerUp={(event) => end(event)}
      onPointerCancel={(event) => end(event, true)}
      onLostPointerCapture={() => {
        restore();
        setPreview(undefined);
      }}
      onDoubleClick={() => onResize((left + right) / 2, (left + right) / 2)}
      onKeyDown={(event) => {
        if (!["ArrowLeft", "ArrowRight", "Home", "End"].includes(event.key)) return;
        event.preventDefault();
        const width = event.currentTarget.previousElementSibling?.getBoundingClientRect().width ?? 0;
        const total = width + (event.currentTarget.nextElementSibling?.getBoundingClientRect().width ?? 0);
        onResize(
          ...weights(
            event.key === "Home"
              ? 0
              : event.key === "End"
                ? total
                : width + (event.key === "ArrowLeft" ? -24 : 24),
            total,
          ),
        );
      }}
    />
  );
}
