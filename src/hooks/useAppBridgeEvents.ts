import { useEffect, type Dispatch, type RefObject, type SetStateAction } from "react";
import { listen } from "@tauri-apps/api/event";
import { ASK_AI_EVENT, type AskAiRequest } from "../lib/agent/askAi";
import { tr, useI18nStore } from "../lib/i18n";
import { ipc } from "../lib/ipc";
import type { MoshRoamEvent, RemoteAssistStatus } from "../lib/types";
import { kubeWorkspaceLinkKey, type KubeWindowReturn, type KubeWorkspaceLink } from "../lib/kubeWorkspace";
import { kubeYamlEditorPrefix } from "../lib/useKubernetesYamlGuard";
import { flushWorkspace, recoverFailedConnections, useSessionStore } from "../stores/sessions";
import { useToastStore } from "../stores/toast";

export interface UseAppBridgeEventsParams {
  schedulerOpenRef: RefObject<boolean>;
  navigationLockedRef: RefObject<boolean>;
  returnBlockedRef: RefObject<boolean>;
  setMcpRunning: Dispatch<SetStateAction<{ running: boolean; port: number }>>;
  setRemoteAssistStatus?: Dispatch<SetStateAction<RemoteAssistStatus | null>>;
  setSchedulerHasAnomaly: Dispatch<SetStateAction<boolean>>;
  onTrayNavigate: (payload: string) => void;
  onKubeReturn: (payload: KubeWindowReturn) => void;
  setIncomingLinks: Dispatch<SetStateAction<KubeWorkspaceLink[]>>;
  onEditorCloseBlocked: (affectedTabIds: string[]) => void;
  onOpenModelSettings: () => void;
}

/**
 * Consolidates root-level Tauri IPC & browser lifecycle event bridges out of App.tsx:
 * MCP status, Remote Assist status, system tray navigation, scheduler anomalies, Ask-AI forwarding,
 * detached Kubernetes window returns/links, dirty-editor exit guards, and network/wake recovery.
 */
export function useAppBridgeEvents({
  schedulerOpenRef,
  navigationLockedRef,
  returnBlockedRef,
  setMcpRunning,
  setRemoteAssistStatus,
  setSchedulerHasAnomaly,
  onTrayNavigate,
  onKubeReturn,
  setIncomingLinks,
  onEditorCloseBlocked,
  onOpenModelSettings,
}: UseAppBridgeEventsParams) {
  useEffect(() => {
    let disposed = false;
    void ipc
      .mcpStatus?.()
      ?.then?.((s) => {
        if (!disposed && s) setMcpRunning({ running: s.running, port: s.port });
      })
      .catch?.(() => {});
    if (setRemoteAssistStatus) {
      void ipc
        .remoteAssistStatus?.()
        ?.then?.((s) => {
          if (!disposed && s) setRemoteAssistStatus(s);
        })
        .catch?.(() => {});
    }
    const sub = listen<{ running: boolean; port: number }>("mcp-status-changed", ({ payload }) => {
      if (!disposed && payload) setMcpRunning({ running: payload.running, port: payload.port });
    });
    const assistSub = setRemoteAssistStatus
      ? listen<RemoteAssistStatus>("remote-assist-state", ({ payload }) => {
          if (!disposed && payload) setRemoteAssistStatus(payload);
        })
      : null;
    const traySub = listen<string>("tray-navigate", ({ payload }) => {
      if (disposed) return;
      if (navigationLockedRef.current) {
        useToastStore.getState().push("error", "当前有正在进行的操作，请完成后再切换页面。");
        return;
      }
      onTrayNavigate(payload);
    });
    const schedSub = listen<{ status: string }>("scheduler-run-finished", ({ payload }) => {
      if (
        !disposed &&
        !schedulerOpenRef.current &&
        payload &&
        (payload.status === "anomaly" || payload.status === "error")
      ) {
        setSchedulerHasAnomaly(true);
      }
    });
    const askAiForwardSub = listen<AskAiRequest>("conch-ask-ai-forward", ({ payload }) => {
      if (!disposed && payload?.prompt?.trim()) {
        window.dispatchEvent(new CustomEvent<AskAiRequest>(ASK_AI_EVENT, { detail: payload }));
      }
    });
    const moshRoamSub = listen<MoshRoamEvent>("mosh-roam", ({ payload }) => {
      if (disposed || !payload) return;
      const isEn = useI18nStore.getState().locale === "en";
      const text = payload.localAddr?.trim()
        ? tr(isEn, "app.moshRoamedToastWithAddr", { localAddr: payload.localAddr.trim() })
        : tr(isEn, "app.moshRoamedToast");
      useToastStore.getState().info(text);
    });
    void sub.catch?.(() => {});
    void assistSub?.catch?.(() => {});
    void traySub.catch?.(() => {});
    void schedSub.catch?.(() => {});
    void askAiForwardSub.catch?.(() => {});
    void moshRoamSub.catch?.(() => {});
    return () => {
      disposed = true;
      void sub.then?.(
        (off) => off(),
        () => {},
      );
      void assistSub?.then?.(
        (off) => off(),
        () => {},
      );
      void traySub.then?.(
        (off) => off(),
        () => {},
      );
      void schedSub.then?.(
        (off) => off(),
        () => {},
      );
      void askAiForwardSub.then?.(
        (off) => off(),
        () => {},
      );
      void moshRoamSub.then?.(
        (off) => off(),
        () => {},
      );
    };
  }, []);

  useEffect(() => {
    let disposed = false;
    const subscription = listen<KubeWindowReturn>(
      "kube-window-return",
      ({ payload }) => {
        if (disposed) return;
        if (returnBlockedRef.current || document.querySelector('[role="dialog"][aria-modal="true"]')) {
          void ipc
            .kubeWindowReturnAck(payload.id, "主窗口正在处理其他操作，请完成后再移回标签。")
            .catch(console.error);
          return;
        }
        onKubeReturn(payload);
      },
      { target: "main" },
    );
    void subscription.catch(console.error);
    return () => {
      disposed = true;
      void subscription.then(
        (off) => off(),
        () => {},
      );
    };
  }, []);

  useEffect(() => {
    let disposed = false;
    let receiving = Promise.resolve();
    const receive = () => {
      receiving = receiving
        .then(async () => {
          if (disposed) return;
          const links = await ipc.takeKubernetesLinks();
          if (!disposed && Array.isArray(links) && links.length) {
            setIncomingLinks((current) => {
              const next = new Map(current.map((link) => [kubeWorkspaceLinkKey(link), link]));
              for (const link of links) {
                const key = kubeWorkspaceLinkKey(link);
                if (next.size < 32 && !next.has(key)) next.set(key, link);
              }
              return [...next.values()];
            });
          }
        })
        .catch(console.error);
    };
    const subscription = listen("kube-link-available", receive, { target: "main" });
    void subscription.then(receive).catch(console.error);
    return () => {
      disposed = true;
      void subscription.then(
        (off) => off(),
        () => {},
      );
    };
  }, []);

  useEffect(() => {
    let disposed = false;
    let off: (() => void) | undefined;
    void listen<string[]>("editor-close-blocked", (event) => {
      if (event.payload.some((id) => id.startsWith(kubeYamlEditorPrefix))) {
        useToastStore.getState().push("error", "请先关闭 Kubernetes YAML 编辑器。");
        return;
      }
      const affected = useSessionStore
        .getState()
        .tabs.filter((t) => event.payload.includes(t.sessionId))
        .map((t) => t.id);
      onEditorCloseBlocked(affected);
      useToastStore.getState().push("error", "有未保存的文件，请保存到远端，或保留本机草稿后关闭。");
    })
      .then((unlisten) => {
        if (disposed) unlisten();
        else off = unlisten;
      })
      .catch(console.error);
    return () => {
      disposed = true;
      off?.();
    };
  }, []);

  useEffect(() => {
    const event = listen<string>("compose-close-blocked", (event) => {
      useToastStore.getState().push("error", event.payload);
    });
    void event.catch(console.error);
    return () => {
      void event.then(
        (off) => off(),
        () => {},
      );
    };
  }, []);

  useEffect(() => {
    const recover = () => {
      if (document.visibilityState !== "hidden" && navigator.onLine) void recoverFailedConnections();
    };
    const timer = window.setInterval(recover, 15_000);
    window.addEventListener("online", recover);
    window.addEventListener("focus", recover);
    return () => {
      window.clearInterval(timer);
      window.removeEventListener("online", recover);
      window.removeEventListener("focus", recover);
    };
  }, []);

  useEffect(() => {
    let lastTick = Date.now();
    const wakeTimer = window.setInterval(() => {
      const now = Date.now();
      const elapsed = now - lastTick;
      lastTick = now;
      if (elapsed <= 45_000) return;
      const openSsh = useSessionStore.getState().tabs.filter((t) => t.kind === "ssh" && t.status === "open");
      for (const tab of openSsh) {
        void ipc.sessionCheckLiveness(tab.sessionId).catch(() => {});
      }
      if (navigator.onLine) void recoverFailedConnections();
    }, 10_000);
    const onUnload = () => {
      void flushWorkspace().catch(() => {});
    };
    window.addEventListener("beforeunload", onUnload);
    window.addEventListener("pagehide", onUnload);
    return () => {
      window.clearInterval(wakeTimer);
      window.removeEventListener("beforeunload", onUnload);
      window.removeEventListener("pagehide", onUnload);
    };
  }, []);

  useEffect(() => {
    window.addEventListener("conch-open-settings", onOpenModelSettings);
    return () => window.removeEventListener("conch-open-settings", onOpenModelSettings);
  }, []);
}
