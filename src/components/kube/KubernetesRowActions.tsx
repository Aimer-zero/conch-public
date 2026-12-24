import { useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { Ellipsis, type LucideIcon } from "lucide-react";

interface Action {
  label: string;
  icon: LucideIcon;
  disabled?: boolean;
  run: () => void;
}

export function KubernetesRowActions({
  name,
  actions,
  disabled,
  toolbar,
  contextHost = "tr",
}: {
  name: string;
  actions: Action[];
  disabled?: boolean;
  toolbar?: { icon: LucideIcon; onOpen: () => void };
  contextHost?: string;
}) {
  const [position, setPosition] = useState<{
    left: number;
    top: number;
    upward: boolean;
    maxHeight: number;
  }>();
  const trigger = useRef<HTMLButtonElement>(null);
  const menu = useRef<HTMLDivElement>(null);
  const returnFocus = useRef<HTMLElement | null>(null);
  const width = toolbar ? 268 : 174;
  const title = toolbar ? name : `${name} 的操作`;
  const TriggerIcon = toolbar?.icon ?? Ellipsis;
  const close = (restore = true) => {
    setPosition(undefined);
    if (restore) returnFocus.current?.focus({ preventScroll: true });
  };

  function open(left: number, top: number, bottom: number) {
    const below = window.innerHeight - bottom - 8;
    const above = top - 8;
    const upward = below < actions.length * 32 + 10 && above > below;
    setPosition({
      left: Math.max(8, Math.min(left, window.innerWidth - width - 8)),
      top: upward ? top : bottom,
      upward,
      maxHeight: Math.max(32, upward ? above : below),
    });
  }

  useEffect(() => {
    const row = trigger.current?.closest<HTMLElement>(contextHost);
    if (!row || disabled) return;
    function fromRow(event: MouseEvent | KeyboardEvent) {
      if (
        event instanceof KeyboardEvent &&
        (event.repeat || !(event.key === "ContextMenu" || (event.shiftKey && event.key === "F10")))
      )
        return;
      event.preventDefault();
      const focused = document.activeElement;
      returnFocus.current =
        focused instanceof HTMLElement && row?.contains(focused) ? focused : trigger.current;
      if (event instanceof MouseEvent && (event.clientX || event.clientY)) {
        open(event.clientX, event.clientY - 4, event.clientY + 4);
      } else if (returnFocus.current) {
        const rect = returnFocus.current.getBoundingClientRect();
        open(rect.left, rect.top - 4, rect.bottom + 4);
      }
    }
    row.addEventListener("contextmenu", fromRow);
    row.addEventListener("keydown", fromRow);
    return () => {
      row.removeEventListener("contextmenu", fromRow);
      row.removeEventListener("keydown", fromRow);
    };
  }, [actions.length, disabled, width, contextHost]);

  useEffect(() => {
    if (!position) return;
    menu.current?.querySelector<HTMLElement>("button:not(:disabled)")?.focus();
    const outside = (event: PointerEvent) => {
      const target = event.target as Node;
      if (!menu.current?.contains(target) && !trigger.current?.contains(target)) close(false);
    };
    const moved = (event: Event) => {
      // Unrelated log or input scrolling does not move this menu's anchor.
      if (!(event.target instanceof Node) || event.target.contains(trigger.current)) close(false);
    };
    document.addEventListener("pointerdown", outside);
    window.addEventListener("scroll", moved, true);
    window.addEventListener("resize", moved);
    return () => {
      document.removeEventListener("pointerdown", outside);
      window.removeEventListener("scroll", moved, true);
      window.removeEventListener("resize", moved);
    };
  }, [position]);

  return (
    <>
      <button
        type="button"
        ref={trigger}
        className="toolbar-button shrink-0"
        aria-label={title}
        title={toolbar ? title : "资源操作"}
        aria-haspopup="menu"
        aria-expanded={!!position}
        disabled={disabled}
        onClick={(event) => {
          if (position) {
            close();
            return;
          }
          const rect = event.currentTarget.getBoundingClientRect();
          returnFocus.current = event.currentTarget;
          toolbar?.onOpen();
          open(rect.right - width, rect.top - 4, rect.bottom + 4);
        }}
      >
        <TriggerIcon size={toolbar ? 14 : 16} aria-hidden="true" />
      </button>
      {position &&
        createPortal(
          <div
            ref={menu}
            role="menu"
            aria-label={title}
            className="fixed z-40 overflow-y-auto rounded-md border border-edge bg-sidebar p-1 text-xs shadow-xl"
            style={{
              top: position.top,
              left: position.left,
              width,
              maxHeight: position.maxHeight,
              transform: position.upward ? "translateY(-100%)" : undefined,
            }}
            onKeyDown={(event) => {
              if (event.key === "Escape") {
                event.preventDefault();
                event.stopPropagation();
                close();
                return;
              }
              if (event.key === "Tab") {
                close();
                return;
              }
              if (!["ArrowDown", "ArrowUp", "Home", "End"].includes(event.key)) return;
              event.preventDefault();
              const items = Array.from(
                menu.current?.querySelectorAll<HTMLButtonElement>("button:not(:disabled)") ?? [],
              );
              const current = items.indexOf(document.activeElement as HTMLButtonElement);
              const next =
                event.key === "Home"
                  ? 0
                  : event.key === "End"
                    ? items.length - 1
                    : (current + (event.key === "ArrowDown" ? 1 : -1) + items.length) % items.length;
              items[next]?.focus();
            }}
          >
            {actions.map(({ label, icon: Icon, disabled, run }) => (
              <button
                key={label}
                role="menuitem"
                type="button"
                disabled={disabled}
                className="flex h-8 w-full items-center gap-2 rounded px-2 text-left hover:bg-raised focus-visible:bg-raised disabled:text-weak disabled:opacity-60"
                title={toolbar ? label : undefined}
                onClick={() => {
                  close();
                  run();
                }}
              >
                <Icon size={14} className="shrink-0" aria-hidden="true" />
                <span className="truncate">{label}</span>
              </button>
            ))}
          </div>,
          document.body,
        )}
    </>
  );
}
