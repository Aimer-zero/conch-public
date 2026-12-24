import { useEffect, useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { Maximize2, Minimize2, X, type LucideIcon } from "lucide-react";

export function KubernetesDrawer({
  mount,
  label,
  name,
  scope,
  icon: Icon,
  quickActions,
  actions,
  hidden,
  onClose,
  children,
  scrollKey,
  initiallyExpanded = false,
}: {
  mount: HTMLElement | null;
  label: string;
  name: string;
  scope?: string;
  icon?: LucideIcon;
  quickActions?: ReactNode;
  actions?: ReactNode;
  hidden?: boolean;
  onClose: () => void;
  children: ReactNode;
  scrollKey?: string;
  initiallyExpanded?: boolean;
}) {
  const [expanded, setExpanded] = useState(initiallyExpanded);
  const [dragging, setDragging] = useState(false);
  const scroll = useRef<HTMLDivElement>(null);
  const close = useRef<HTMLButtonElement>(null);
  const returnFocus = useRef<HTMLElement | null>(null);
  const start = useRef<{ pointer: number; x: number; width: number } | null>(null);
  useEffect(() => {
    if (!returnFocus.current) returnFocus.current = document.activeElement as HTMLElement | null;
    if (!hidden && !scroll.current?.parentElement?.contains(document.activeElement))
      close.current?.focus({ preventScroll: true });
  }, [mount, hidden]);
  useLayoutEffect(() => {
    if (scroll.current) scroll.current.scrollTop = 0;
  }, [name, scrollKey]);
  const dismiss = () => {
    returnFocus.current?.focus({ preventScroll: true });
    onClose();
  };
  function setWidth(width?: number) {
    const style = (mount ?? scroll.current?.parentElement)?.style;
    if (width === undefined) style?.removeProperty("--kube-detail-width");
    else style?.setProperty("--kube-detail-width", `${width}px`);
  }

  const body = (
    <section
      aria-label={label}
      hidden={hidden}
      data-expanded={expanded}
      className={`kube-inspector pointer-events-auto relative z-10 h-full min-w-0 flex-col border-l border-edge bg-panel text-xs shadow-xl ${hidden ? "hidden" : "flex"}`}
      onKeyDown={(event) => {
        if (
          event.key !== "Escape" ||
          event.nativeEvent.isComposing ||
          event.defaultPrevented ||
          (event.target as HTMLElement).closest('[role="dialog"]')
        )
          return;
        event.stopPropagation();
        dismiss();
      }}
    >
      <div
        role="separator"
        aria-orientation="vertical"
        tabIndex={0}
        aria-label="调整详情宽度"
        title="左右拖动调整详情宽度 · 双击恢复默认"
        data-dragging={dragging ? "true" : undefined}
        className="kube-drawer-resize absolute inset-y-0 -left-[3px] z-20 hidden w-[6px] cursor-col-resize touch-none"
        onPointerDown={(event) => {
          if (event.button !== 0 || start.current) return;
          event.preventDefault();
          event.currentTarget.focus({ preventScroll: true });
          start.current = {
            pointer: event.pointerId,
            x: event.clientX,
            width: event.currentTarget.parentElement!.getBoundingClientRect().width,
          };
          setDragging(true);
          event.currentTarget.setPointerCapture(event.pointerId);
        }}
        onPointerMove={(event) => {
          const drag = start.current;
          if (drag?.pointer === event.pointerId) setWidth(drag.width + drag.x - event.clientX);
        }}
        onPointerUp={() => {
          start.current = null;
          setDragging(false);
        }}
        onPointerCancel={() => {
          start.current = null;
          setDragging(false);
        }}
        onLostPointerCapture={() => {
          start.current = null;
          setDragging(false);
        }}
        onDoubleClick={() => setWidth(undefined)}
        onKeyDown={(event) => {
          if (!["ArrowLeft", "ArrowRight"].includes(event.key)) return;
          event.preventDefault();
          const current = event.currentTarget.parentElement!.getBoundingClientRect().width;
          setWidth(current + (event.key === "ArrowLeft" ? 32 : -32));
        }}
      />
      <header className="kube-inspector-head shrink-0 border-b border-edge bg-sidebar">
        <div className="flex min-h-12 items-center justify-between gap-2 px-3 py-1.5">
          <div className="flex min-w-0 items-center gap-2">
            {Icon && <Icon size={16} className="shrink-0 text-accent" aria-hidden="true" />}
            <div className="min-w-0">
              <h3
                className="line-clamp-2 font-mono text-xs font-semibold [overflow-wrap:anywhere]"
                title={name}
              >
                {name}
              </h3>
              <p className="truncate text-[11px] text-weak" title={scope}>
                {label}
                {scope && ` · ${scope}`}
              </p>
            </div>
          </div>
          <div className="flex shrink-0 items-center gap-0.5">
            <button
              type="button"
              className="toolbar-button kube-drawer-expand shrink-0"
              aria-label={expanded ? "还原详情宽度" : "放大详情"}
              title={expanded ? "还原详情宽度" : "放大详情"}
              onClick={() => setExpanded((value) => !value)}
            >
              {expanded ? (
                <Minimize2 size={16} aria-hidden="true" />
              ) : (
                <Maximize2 size={16} aria-hidden="true" />
              )}
            </button>
            <button
              ref={close}
              type="button"
              className="toolbar-button shrink-0"
              aria-label="关闭详情"
              title="关闭详情"
              onClick={dismiss}
            >
              <X size={16} aria-hidden="true" />
            </button>
          </div>
        </div>
        {quickActions && <div className="kube-inspector-tools">{quickActions}</div>}
        {actions && <div className="kube-inspector-actions">{actions}</div>}
      </header>
      <div ref={scroll} className="kube-inspector-body min-h-0 flex-1 overflow-auto overscroll-contain p-3">
        {children}
      </div>
    </section>
  );
  return mount ? createPortal(body, mount) : body;
}

export function KubeProperty({ label, children }: { label: string; children: ReactNode }) {
  return (
    <div className="kube-property">
      <dt className="text-weak">{label}</dt>
      <dd className="min-w-0 whitespace-pre-wrap break-words select-text">{children}</dd>
    </div>
  );
}

export function KubeSection({ title, children }: { title: string; children: ReactNode }) {
  return (
    <section className="kube-detail-section">
      <h4 className="mb-1.5 text-xs font-semibold">{title}</h4>
      {children}
    </section>
  );
}
