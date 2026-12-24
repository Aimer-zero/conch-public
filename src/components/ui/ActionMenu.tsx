import { useId, useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { ChevronDown } from "lucide-react";

interface ActionMenuProps {
  label: string;
  children: ReactNode;
}

// 复用现有按钮的禁用条件与确认流程，浮层放在可滚动工具栏之外。
export function ActionMenu({ label, children }: ActionMenuProps) {
  const id = useId();
  const trigger = useRef<HTMLButtonElement>(null);
  const panel = useRef<HTMLDivElement>(null);
  const [open, setOpen] = useState(false);

  useLayoutEffect(() => {
    const anchor = trigger.current;
    const popup = panel.current;
    if (!open || !anchor || !popup) return;
    function position() {
      if (!anchor || !popup) return;
      const rect = anchor.getBoundingClientRect();
      const width = popup.offsetWidth;
      const height = popup.offsetHeight;
      const top =
        rect.bottom + 5 + height <= window.innerHeight - 8 ? rect.bottom + 5 : rect.top - height - 5;
      popup.style.top = Math.max(8, top) + "px";
      popup.style.left = Math.max(8, Math.min(rect.right - width, window.innerWidth - width - 8)) + "px";
    }
    function dismiss(event: Event) {
      if (event.target instanceof Node && !anchor?.contains(event.target) && !popup?.contains(event.target))
        setOpen(false);
    }
    function onKey(event: KeyboardEvent) {
      if (event.key === "Escape") {
        event.preventDefault();
        event.stopPropagation();
        setOpen(false);
        anchor?.focus();
      }
    }
    position();
    (popup.querySelector<HTMLButtonElement>("button:enabled") ?? popup).focus();
    document.addEventListener("pointerdown", dismiss, true);
    document.addEventListener("focusin", dismiss, true);
    window.addEventListener("keydown", onKey, true);
    window.addEventListener("resize", position);
    window.addEventListener("scroll", position, true);
    return () => {
      document.removeEventListener("pointerdown", dismiss, true);
      document.removeEventListener("focusin", dismiss, true);
      window.removeEventListener("keydown", onKey, true);
      window.removeEventListener("resize", position);
      window.removeEventListener("scroll", position, true);
    };
  }, [open]);
  return (
    <>
      <button
        ref={trigger}
        type="button"
        aria-expanded={open}
        aria-controls={open ? id : undefined}
        className="ui-btn ui-btn-secondary ui-btn-sm"
        onClick={() => setOpen(!open)}
      >
        {label}
        <ChevronDown size={12} aria-hidden="true" />
      </button>
      {open &&
        createPortal(
          <div
            id={id}
            ref={panel}
            role="group"
            aria-label={label}
            tabIndex={-1}
            className="ui-action-panel fixed z-[100] flex max-h-[70vh] min-w-36 flex-col gap-1 overflow-auto rounded-lg border border-edge bg-panel p-1 shadow-xl"
            onClick={(event) => {
              if (event.target instanceof Element && event.target.closest("button:enabled")) {
                setOpen(false);
                trigger.current?.focus();
              }
            }}
          >
            {children}
          </div>,
          document.body,
        )}
    </>
  );
}
