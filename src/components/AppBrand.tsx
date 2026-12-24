import { ChevronDown } from "lucide-react";
import { useEffect, useRef } from "react";
import { useI18nStore } from "../lib/i18n";
import { ipc } from "../lib/ipc";
import { useToastStore } from "../stores/toast";
import { ConchLogo } from "./ConchLogo";

export function AppBrand({ compact = false }: { compact?: boolean } = {}) {
  const menu = useRef<HTMLButtonElement>(null);
  const t = useI18nStore((s) => s.t);
  const windows = document.documentElement.dataset.platform === "windows";
  useEffect(() => {
    if (!windows) return;
    function openWithKeyboard(event: KeyboardEvent) {
      if (
        event.key !== "F10" ||
        event.defaultPrevented ||
        event.altKey ||
        event.ctrlKey ||
        event.metaKey ||
        event.shiftKey
      )
        return;
      if (
        document.querySelector('[aria-modal="true"]') ||
        (event.target instanceof Element && event.target.closest(".xterm"))
      )
        return;
      event.preventDefault();
      menu.current?.click();
    }
    window.addEventListener("keydown", openWithKeyboard);
    return () => window.removeEventListener("keydown", openWithKeyboard);
  }, [windows]);

  const brand = (
    <>
      <ConchLogo size={compact ? 16 : 18} />
      <span className={compact ? "sr-only" : "text-[13px] font-semibold tracking-tight"}>Conch</span>
    </>
  );
  if (!windows)
    return (
      <span className="flex items-center gap-2 px-1 text-neutral-200" title="Conch">
        {brand}
      </span>
    );
  return (
    <button
      ref={menu}
      type="button"
      className="flex w-fit items-center gap-2 rounded px-2 py-1 text-neutral-100 hover:bg-raised focus-visible:outline-accent"
      aria-haspopup="menu"
      aria-label={t("nav.applicationMenu")}
      title={t("nav.applicationMenu")}
      // Keep the editing control focused for native Cut, Copy and Paste.
      onMouseDown={(event) => {
        if (event.button === 0) event.preventDefault();
      }}
      onClick={(event) => {
        const { left, bottom } = event.currentTarget.getBoundingClientRect();
        void ipc.popupApplicationMenu(left, bottom).catch(() => {
          useToastStore.getState().push("error", t("nav.applicationMenuFailed"));
        });
      }}
    >
      {brand}
      <ChevronDown size={12} className="text-weak" aria-hidden="true" />
    </button>
  );
}
