import { useCallback, useEffect, useRef, useState } from "react";
import { ipc } from "../lib/ipc";
import { restoreK3sForSession } from "../lib/k3sTunnels";
import { syncClusterEnvsToStore } from "../lib/kubeClusterPrefs";
import { syncHostEnvs } from "../lib/pasteGuard";
import type { Host } from "../lib/types";
import { useSessionStore } from "../stores/sessions";
import { useToastStore } from "../stores/toast";
export function useWorkspaceBootstrap(setHosts: (hosts: Host[]) => void, onStartupReady?: () => void) {
  useEffect(
    () =>
      useSessionStore.subscribe((next, before) => {
        if (next.tabs === before.tabs) return;
        for (const tab of next.tabs) {
          if (tab.kind !== "ssh" || tab.status !== "open") continue;
          if (before.tabs.some((old) => old.sessionId === tab.sessionId && old.status === "open")) continue;
          void restoreK3sForSession(tab).catch((reason) =>
            useToastStore.getState().push("error", String(reason)),
          );
        }
      }),
    [],
  );

  const startupAcknowledged = useRef(false);
  const [workspaceLoad, setWorkspaceLoad] = useState(0);
  const clusterEnvsSyncedRef = useRef(false);
  useEffect(() => {
    if (clusterEnvsSyncedRef.current) return;
    clusterEnvsSyncedRef.current = true;
    syncClusterEnvsToStore();
  }, []);
  const hostsChanged = useCallback((hosts: Host[]) => {
    setHosts(hosts);
    syncHostEnvs(hosts);
    void useSessionStore
      .getState()
      .restoreWorkspace(hosts)
      .then(() => {
        if (!startupAcknowledged.current) setWorkspaceLoad((load) => load + 1);
      })
      .catch((error) => console.error("启动数据加载未完成", error));
  }, []);
  useEffect(() => {
    if (!workspaceLoad || startupAcknowledged.current) return;
    startupAcknowledged.current = true;
    // The workspace is mounted; WebKit may suspend animation frames in the background.
    void ipc
      .uiReady()
      .then(() => onStartupReady?.())
      .catch((error) => {
        startupAcknowledged.current = false;
        console.error("启动确认失败", error);
      });
  }, [workspaceLoad, onStartupReady]);
  return { workspaceLoad, hostsChanged };
}
