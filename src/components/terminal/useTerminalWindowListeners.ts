import { useEffect, type RefObject } from "react";
import type { Terminal } from "@xterm/xterm";
import { isMacPlatform, matchesShortcut } from "../../lib/shortcuts";
import { DEFAULT_TERMINAL_PREFS, readTerminalPrefs, writeTerminalPrefs } from "../../lib/terminalPrefs";

interface Options {
  active: boolean;
  workspaceVisible: boolean;
  agentMode: boolean;
  hasContextMenu: boolean;
  termRef: RefObject<Terminal | null>;
  onToggleInlineAi: () => void;
  onDismissContextMenu: () => void;
}

export function useTerminalWindowListeners({
  active,
  workspaceVisible,
  agentMode,
  hasContextMenu,
  termRef,
  onToggleInlineAi,
  onDismissContextMenu,
}: Options) {
  useEffect(() => {
    if (!active || !workspaceVisible || agentMode) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.isComposing || e.keyCode === 229 || document.querySelector('[role="dialog"]')) return;
      if (matchesShortcut(e, "clearTerminal")) {
        e.preventDefault();
        termRef.current?.clear();
        return;
      }
      const primaryMod = isMacPlatform() ? e.metaKey && !e.ctrlKey : e.metaKey || e.ctrlKey;
      if (!primaryMod || e.altKey) return;
      if (e.shiftKey && e.key.toLowerCase() === "k") {
        e.preventDefault();
        onToggleInlineAi();
        return;
      }
      if (!e.shiftKey && (e.key === "=" || e.key === "+")) {
        e.preventDefault();
        writeTerminalPrefs({ fontSize: readTerminalPrefs().fontSize + 1 });
      } else if (!e.shiftKey && e.key === "-") {
        e.preventDefault();
        writeTerminalPrefs({ fontSize: readTerminalPrefs().fontSize - 1 });
      } else if (!e.shiftKey && e.key === "0") {
        e.preventDefault();
        writeTerminalPrefs({ fontSize: DEFAULT_TERMINAL_PREFS.fontSize });
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [active, workspaceVisible, agentMode, termRef, onToggleInlineAi]);

  useEffect(() => {
    if (!hasContextMenu) return;
    window.addEventListener("pointerdown", onDismissContextMenu);
    window.addEventListener("keydown", onDismissContextMenu);
    return () => {
      window.removeEventListener("pointerdown", onDismissContextMenu);
      window.removeEventListener("keydown", onDismissContextMenu);
    };
  }, [hasContextMenu, onDismissContextMenu]);
}
