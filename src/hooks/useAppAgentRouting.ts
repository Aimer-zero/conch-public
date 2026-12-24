import { useEffect, useRef, useState } from "react";
import type { AskAiPending } from "../components/agent/AskAiSessionDialog";
import { ASK_AI_EVENT, type AskAiRequest } from "../lib/agent/askAi";
import { ipc } from "../lib/ipc";
import { matchK3sTunnelMeta, k3sSessionMatches } from "../lib/k3sTunnels";
import { translate } from "../lib/i18n";
import { focusTerminal } from "../lib/focusTerminal";
import { tr, useI18nStore } from "../lib/i18n";
import type { RemoteAssistStatus } from "../lib/types";
import { useAgentStore } from "../stores/agent";
import { useSessionStore, type Tab } from "../stores/sessions";
import { useToastStore } from "../stores/toast";
export function useAppAgentRouting(tabs: Tab[], activeId: string | null, openWorkspace: () => void) {
  const openWorkspaceRef = useRef(openWorkspace);
  openWorkspaceRef.current = openWorkspace;
  useEffect(() => {
    for (const tab of tabs)
      if (
        tab.status === "open" &&
        tab.agentSessionId &&
        !useAgentStore.getState().byTab[tab.id]?.entries.length
      ) {
        void useAgentStore.getState().restoreLast(tab.id, tab);
      }
  }, [tabs.map((t) => `${t.id}:${t.status}:${t.agentSessionId}`).join("|")]);
  const [agentDrafts, setAgentDrafts] = useState<Record<string, string>>({});
  const [askAiPending, setAskAiPending] = useState<AskAiPending | null>(null);
  const canRestoreAgent = useAgentStore((s) => {
    const state = s.byTab[activeId ?? ""];
    return state?.phase === "idle" && state.entries.length === 0;
  });

  const dispatchAskAi = async (
    targetId: string,
    req: AskAiRequest,
    choice: { mode: "new" | "current" } | { mode: "session"; sessionId: number },
  ) => {
    const target = useSessionStore.getState().tabs.find((t) => t.id === targetId);
    if (!target || target.status !== "open" || (req.sessionId && target.sessionId !== req.sessionId)) {
      useToastStore.getState().push("error", translate("app.agentSshDisconnected"));
      return;
    }
    openWorkspaceRef.current();
    useSessionStore.getState().setActive(target.id);
    useSessionStore.getState().setView(target.id, "agent");
    await useAgentStore.getState().attach(target.id, target);
    if (choice.mode === "new") {
      await useAgentStore.getState().newSession(target.id, target);
    } else if (choice.mode === "session") {
      await useAgentStore.getState().switchSession(target.id, target, choice.sessionId);
    }
    if (
      req.kubeScope &&
      useAgentStore.getState().byTab[target.id]?.target?.id &&
      useAgentStore.getState().byTab[target.id]?.target?.id !== "host"
    ) {
      try {
        await useAgentStore.getState().selectTarget(target.id, "host");
      } catch (error) {
        useToastStore.getState().push("error", String(error));
        return;
      }
    }
    const latest = useSessionStore.getState().tabs.find((t) => t.id === targetId);
    if (!latest || latest.status !== "open" || latest.sessionId !== target.sessionId) {
      useToastStore.getState().push("error", translate("app.agentSshDisconnected"));
      return;
    }
    const ctx = req.selection ? { selection: req.selection } : undefined;
    if (req.autoSend === false) {
      const draftWithSelection =
        req.selection && req.selection !== "(no response yet)"
          ? `${req.prompt}\n\n---\n${req.selection}`
          : req.prompt;
      setAgentDrafts((s) => ({ ...s, [target.id]: draftWithSelection }));
      return;
    }
    await useAgentStore.getState().send(target.id, target, req.prompt, ctx);
  };
  useEffect(() => {
    const onAsk = (event: Event) => {
      let req = (event as CustomEvent<AskAiRequest>).detail;
      if (!req?.prompt?.trim()) return;
      void (async () => {
        const scope = req.kubeScope;
        if (scope) {
          let origin = matchK3sTunnelMeta(scope.profile);
          if (!origin && scope.profile?.startsWith("local@") && !scope.profile.startsWith("local@dir@")) {
            try {
              const inventory = await ipc.kubeContexts();
              const file = inventory.files.find((f) => f.id === scope.profile);
              origin = matchK3sTunnelMeta(scope.profile, file?.name);
              if (
                !file ||
                (!origin &&
                  file.name
                    .split(/[/\\]/)
                    .some((part) => part === "k3s-kubeconfigs" || /^k3s-.*\.yaml$/.test(part)))
              ) {
                useToastStore.getState().push("error", translate("app.agentKubeOriginMissing"));
                return;
              }
            } catch {
              useToastStore.getState().push("error", translate("app.agentKubeOriginMissing"));
              return;
            }
          }
          if (origin) {
            const current = useSessionStore.getState();
            const matches = current.tabs.filter((t) => k3sSessionMatches(origin!, t));
            const remote = matches.find((t) => t.id === current.activeId) ?? matches[0];
            if (!remote || (req.sessionId && req.sessionId !== remote.sessionId)) {
              useToastStore.getState().push("error", translate("app.agentSshDisconnected"));
              return;
            }
            req = {
              ...req,
              sessionId: remote.sessionId,
              prompt: `${req.prompt}\n${translate("app.agentKubeSshScope", { host: origin.label, context: scope.context, sudo: String(origin.useSudo), namespace: scope.namespace || "default" })}`,
            };
          } else {
            req = {
              ...req,
              prompt: `${req.prompt}\n${translate("app.agentKubeLocalScope", { context: scope.context, namespace: scope.namespace || "default", profile: scope.profile || "default" })}`,
            };
          }
        }
        const sess = useSessionStore.getState();
        let target = req.sessionId
          ? sess.tabs.find((t) => t.sessionId === req.sessionId && t.status === "open")
          : (sess.tabs.find(
              (t) =>
                t.kind === "local" &&
                t.status === "open" &&
                ["idle", "paused", undefined].includes(useAgentStore.getState().byTab[t.id]?.phase),
            ) ?? sess.tabs.find((t) => t.kind === "local" && t.status === "open"));
        if (req.sessionId && !target) {
          useToastStore.getState().push("error", translate("app.agentSshDisconnected"));
          return;
        }
        if (!target) {
          openWorkspaceRef.current();
          await sess.openLocalTab(false);
          const after = useSessionStore.getState();
          target =
            after.tabs.find((t) => t.id === after.activeId && t.kind === "local" && t.status === "open") ??
            after.tabs.find((t) => t.kind === "local" && t.status === "open");
        }
        if (!target || target.status !== "open" || (req.sessionId && target.sessionId !== req.sessionId)) {
          useToastStore.getState().push("error", translate("app.agentSshDisconnected"));
          return;
        }
        await useAgentStore.getState().attach(target.id, target);
        const st = useAgentStore.getState().byTab[target.id];
        const hasExisting = !!st && (st.entries.length > 0 || !["idle", "paused"].includes(st.phase));
        if (req.sessionMode === "new") {
          await dispatchAskAi(target.id, req, { mode: "new" });
          return;
        }
        if (req.sessionMode === "current" || !hasExisting) {
          await dispatchAskAi(target.id, req, { mode: "current" });
          return;
        }
        const sessions = await useAgentStore.getState().listSessions(target.id);
        const firstUser = st.entries.find((e) => e.kind === "user");
        const currentPreview =
          firstUser && firstUser.kind === "user"
            ? firstUser.text.slice(0, 80)
            : st.dbSessionId
              ? `会话 #${st.dbSessionId}`
              : "当前进行中的对话";
        setAskAiPending({
          request: req,
          tabId: target.id,
          tabTitle: target.title,
          currentPreview,
          currentBusy: !["idle", "paused"].includes(st.phase),
          currentSessionId: st.dbSessionId,
          sessions,
        });
      })();
    };
    window.addEventListener(ASK_AI_EVENT, onAsk);
    return () => window.removeEventListener(ASK_AI_EVENT, onAsk);
  }, []);
  const activateAssistAgent = async () => {
    openWorkspace();
    const sess = useSessionStore.getState();
    let target =
      sess.tabs.find((tab) => tab.id === sess.activeId && tab.status === "open") ??
      sess.tabs.find((tab) => tab.status === "open");
    if (!target) {
      await sess.openLocalTab(false);
      const after = useSessionStore.getState();
      target = after.tabs.find((tab) => tab.id === after.activeId) ?? after.tabs[after.tabs.length - 1];
    }
    if (target) {
      useSessionStore.getState().setActive(target.id);
      useSessionStore.getState().setView(target.id, "agent");
    }
    requestAnimationFrame(() => focusTerminal());
    return target;
  };
  const handleRemoteAssistAskAi = async (prompt: string) => {
    const target = await activateAssistAgent();
    if (target) setAgentDrafts((prev) => ({ ...prev, [target.id]: prompt }));
  };
  const handleStartRemoteAssistAgent = async (status: RemoteAssistStatus) => {
    await activateAssistAgent();
    const isEn = useI18nStore.getState().locale === "en";
    useToastStore.getState().push(
      "success",
      tr(isEn, "assist.connectedToast", {
        host: status.hostname || tr(isEn, "assist.unknownHost"),
        count: status.tools.length,
      }),
    );
  };
  return {
    agentDrafts,
    setAgentDrafts,
    askAiPending,
    setAskAiPending,
    canRestoreAgent,
    dispatchAskAi,
    handleRemoteAssistAskAi,
    handleStartRemoteAssistAgent,
  };
}
