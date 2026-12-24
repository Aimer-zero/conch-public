import { useEffect } from "react";
import { listen } from "@tauri-apps/api/event";
import { ipc } from "../../lib/ipc";
import { useI18n } from "../../lib/i18n";
import { useSessionStore } from "../../stores/sessions";
import { useToastStore } from "../../stores/toast";

export interface McpUiActionEvent {
  action:
    | "kube_connect_cluster"
    | "kube_disconnect_cluster"
    | "kube_propose_yaml"
    | "kube_open_view"
    | "terminal_prefill";
  context?: string;
  connectionId?: string;
  namespace?: string;
  kind?: string;
  name?: string;
  view?: "details" | "logs" | "terminal";
  yaml?: string;
  summary?: string;
  sid?: string;
  command?: string;
}

export const MCP_UI_ACTION_DOM_EVENT = "conch:mcp-ui-action";

let pendingKubeAction: McpUiActionEvent | null = null;

export function consumePendingKubeMcpAction(): McpUiActionEvent | null {
  const next = pendingKubeAction;
  pendingKubeAction = null;
  return next;
}

/**
 * Strip any control characters (CR, LF, ESC, NUL, etc.) so prefilling a terminal
 * input line can NEVER trigger command execution automatically.
 */
export function sanitizePrefillCommand(raw: string): string {
  return Array.from(raw)
    .filter((ch) => {
      const code = ch.charCodeAt(0);
      return code >= 0x20 && code !== 0x7f;
    })
    .join("")
    .trim();
}

export function McpUiBridgeListener({
  onOpenKubernetes,
  onOpenTerminal,
}: {
  onOpenKubernetes: () => void;
  onOpenTerminal: () => void;
}) {
  const { t } = useI18n();

  useEffect(() => {
    let active = true;
    const unlistenPromise = listen<McpUiActionEvent>("mcp-ui-action", ({ payload }) => {
      if (!active || !payload?.action) return;
      if (payload.action === "terminal_prefill") {
        const sid = payload.sid?.trim();
        const safeCmd = payload.command ? sanitizePrefillCommand(payload.command) : "";
        if (!sid || !safeCmd) return;
        const store = useSessionStore.getState();
        const tab = store.tabs.find((item) => item.sessionId === sid);
        if (tab) {
          store.setActive(tab.id);
          store.setView(tab.id, "shell");
          onOpenTerminal();
        }
        void ipc.ptyWrite(sid, safeCmd).then(
          () => {
            useToastStore.getState().push("info", `${t("mcp.uiPrefillNotice")}: ${safeCmd}`);
          },
          () => {},
        );
        return;
      }

      pendingKubeAction = payload;
      onOpenKubernetes();
      window.dispatchEvent(new CustomEvent<McpUiActionEvent>(MCP_UI_ACTION_DOM_EVENT, { detail: payload }));
    });

    return () => {
      active = false;
      void unlistenPromise.then((fn) => fn()).catch(() => {});
    };
  }, [onOpenKubernetes, onOpenTerminal, t]);

  return null;
}
