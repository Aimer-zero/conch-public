import { useEffect, useRef } from "react";

export function visibleDialogs(): Element[] {
  return Array.from(document.querySelectorAll('[role="dialog"]')).filter(
    (el) => !el.closest('[aria-hidden="true"], .hidden, [hidden]'),
  );
}

export function hasVisibleDialog(): boolean {
  return visibleDialogs().length > 0;
}

export function useDialog(onClose: () => void, busy = false) {
  const ref = useRef<HTMLDivElement>(null);
  const close = useRef(onClose);
  close.current = onClose;
  const locked = useRef(busy);
  locked.current = busy;
  useEffect(() => {
    const previous = document.activeElement as HTMLElement | null;
    const root = ref.current;
    const elements = () =>
      Array.from(
        root?.querySelectorAll<HTMLElement>(
          'button:not(:disabled):not([tabindex="-1"]),input:not(:disabled):not([type="hidden"]),textarea:not(:disabled),select:not(:disabled),a[href],summary,[tabindex="0"]',
        ) ?? [],
      ).filter(
        (el) =>
          !el.matches(":disabled") && !el.closest("[hidden]") && el.getAttribute("aria-hidden") !== "true",
      );
    (elements()[0] ?? root)?.focus();
    const key = (event: KeyboardEvent) => {
      if (!root || visibleDialogs().slice(-1)[0] !== root || event.defaultPrevented) return;
      if (event.isComposing || event.keyCode === 229) return;
      if (event.key === "Escape") {
        event.preventDefault();
        event.stopPropagation();
        if (!locked.current) close.current();
      }
      if (event.key === "Tab") {
        const items = elements();
        const index = items.indexOf(document.activeElement as HTMLElement);
        if (!items.length) {
          event.preventDefault();
          root.focus();
          return;
        }
        if (event.shiftKey && index <= 0) {
          event.preventDefault();
          items[items.length - 1]?.focus();
        } else if (!event.shiftKey && (index < 0 || index === items.length - 1)) {
          event.preventDefault();
          items[0].focus();
        }
      }
    };
    // WebKit can move focus to body when an async action disables its button.
    document.addEventListener("keydown", key);
    return () => {
      document.removeEventListener("keydown", key);
      if (previous?.isConnected) previous.focus();
    };
  }, []);
  return ref;
}
