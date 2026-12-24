import { useCallback, useEffect, useState } from "react";
import { emitTo, listen } from "@tauri-apps/api/event";
import { KubernetesPanel } from "./KubernetesPanel";
import { ipc } from "../../lib/ipc";
import { useI18n, translate } from "../../lib/i18n";
import { kubeWindowId, type KubeWindowReturn } from "../../lib/kubeWorkspace";
import { ASK_AI_EVENT, type AskAiRequest } from "../../lib/agent/askAi";

export function KubernetesWindow() {
  const { t } = useI18n();
  const [snapshot, setSnapshot] = useState<string>();
  const [incoming, setIncoming] = useState<KubeWindowReturn>();
  const [error, setError] = useState("");
  const [closeNotice, setCloseNotice] = useState(false);
  const onEditingChange = useCallback((editing: boolean) => {
    if (!editing) setCloseNotice(false);
  }, []);
  useEffect(() => {
    let active = true;
    const subscription = listen<KubeWindowReturn>(
      "kube-window-return",
      ({ payload }) => {
        if (!active) return;
        if (document.querySelector('[role="dialog"][aria-modal="true"]')) {
          void ipc.kubeWindowReturnAck(payload.id, translate("app.kubeWindowBusy")).catch(console.error);
          return;
        }
        setIncoming(payload);
      },
      { target: `kube-view-${kubeWindowId()}` },
    );
    void subscription
      .then(() => ipc.kubeWindowRead())
      .then((value) => {
        if (active) setSnapshot(value);
      })
      .catch((reason) => {
        if (active) setError(String(reason));
      });
    return () => {
      active = false;
      void subscription.then(
        (off) => off(),
        () => {},
      );
    };
  }, []);
  useEffect(() => {
    let active = true;
    let unlisten: (() => void) | undefined;
    const prefix = `kube-yaml-${kubeWindowId()}-`;
    void listen<string[]>("editor-close-blocked", ({ payload }) => {
      if (active && payload.some((id) => id.startsWith(prefix))) setCloseNotice(true);
    })
      .then((dispose) => {
        if (active) unlisten = dispose;
        else dispose();
      })
      .catch(console.error);
    return () => {
      active = false;
      unlisten?.();
    };
  }, []);
  useEffect(() => {
    const forwardAskAi = (event: Event) => {
      const detail = (event as CustomEvent<AskAiRequest>).detail;
      if (detail?.prompt?.trim()) {
        void emitTo("main", "conch-ask-ai-forward", detail).catch(console.error);
      }
    };
    window.addEventListener(ASK_AI_EVENT, forwardAskAi);
    return () => window.removeEventListener(ASK_AI_EVENT, forwardAskAi);
  }, []);
  return (
    <main className="flex h-full min-h-0 flex-col bg-bg text-sm" aria-label={t("app.kubeWindow")}>
      {closeNotice && (
        <div
          role="alert"
          className="flex items-center gap-2 border-b border-edge px-3 py-2 text-xs text-warn"
        >
          {t("app.kubeWindowCloseEditors")}
          <button type="button" className="toolbar-button ml-auto" onClick={() => setCloseNotice(false)}>
            {t("app.kubeWindowDismiss")}
          </button>
        </div>
      )}
      {snapshot !== undefined ? (
        <KubernetesPanel
          windowSnapshot={snapshot}
          onEditingChange={onEditingChange}
          incoming={incoming}
          onReturnDone={(id) => setIncoming((value) => (value?.id === id ? undefined : value))}
        />
      ) : error ? (
        <p role="alert" className="p-4 text-warn">
          {error}
        </p>
      ) : (
        <p role="status" className="p-4 text-weak">
          {t("app.kubeWindowRestoring")}
        </p>
      )}
    </main>
  );
}
