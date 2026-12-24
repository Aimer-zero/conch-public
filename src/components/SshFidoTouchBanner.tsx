import { useEffect, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { KeyRound } from "lucide-react";
import { useI18n } from "../lib/i18n";
import type { SshFidoTouchEvent } from "../lib/types";

interface ActiveFidoPrompt {
  sid: string;
  keyLabel: string;
  algorithm: string;
}

export function SshFidoTouchBanner() {
  const { t } = useI18n();
  const [prompts, setPrompts] = useState<ActiveFidoPrompt[]>([]);

  useEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | undefined;

    try {
      const sub = listen<SshFidoTouchEvent>("ssh-fido-touch", ({ payload }) => {
        if (disposed || !payload) return;
        setPrompts((prev) => {
          const rest = prev.filter((item) => item.sid !== payload.sid);
          if (!payload.active) {
            return payload.sid === "" ? [] : rest;
          }
          return [
            ...rest,
            {
              sid: payload.sid ?? "",
              keyLabel: payload.keyLabel ?? "",
              algorithm: payload.algorithm ?? "",
            },
          ];
        });
      });
      void sub
        ?.then?.((off) => {
          if (disposed) off();
          else unlisten = off;
        })
        ?.catch?.(() => {});
    } catch {
      // Non-Tauri browser preview environment
    }

    return () => {
      disposed = true;
      unlisten?.();
    };
  }, []);

  const current = prompts[0];
  if (!current) return null;

  const meta = [current.keyLabel, current.algorithm].filter(Boolean).join(" · ");

  return (
    <div className="pointer-events-none fixed left-1/2 top-12 z-[65] -translate-x-1/2 px-4">
      <div
        role="status"
        aria-live="polite"
        data-fido-touch-banner="active"
        className="pointer-events-auto flex max-w-[92vw] items-center gap-2.5 rounded-lg border border-warn/40 bg-panel px-3.5 py-2 text-xs text-neutral-100 shadow-lg"
      >
        <KeyRound size={14} className="shrink-0 text-warn" aria-hidden="true" />
        <span className="font-medium text-neutral-100">{t("app.fidoTouchPrompt")}</span>
        {meta && <span className="truncate font-mono text-[11px] text-neutral-400">{meta}</span>}
      </div>
    </div>
  );
}
