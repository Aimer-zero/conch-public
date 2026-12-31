import { useCallback, useRef, useState } from "react";
import type { InspectionEvidence } from "../lib/batchRecords";
import { focusTerminal } from "../lib/focusTerminal";
import { kubeWorkspaceLinkKey, type KubeWindowReturn, type KubeWorkspaceLink } from "../lib/kubeWorkspace";

export type WorkspacePage =
  | {
      kind:
        | "workspace"
        | "aiops"
        | "compose"
        | "files"
        | "database"
        | "infra"
        | "batch"
        | "scheduler"
        | "assist";
    }
  | {
      kind: "settings";
      section: "last" | "model" | "mcp" | "update" | "backup" | "sync" | "usage" | "about" | "experimental";
    };

export type AppOverlay = "palette" | "quick" | "jumpserver" | "playbook" | "workspaces";

export function useWorkspaceNavigation() {
  const [page, setPage] = useState<WorkspacePage>({ kind: "workspace" });
  const settingsSection = page.kind === "settings" ? page.section : null;
  const aiOpsOpen = page.kind === "aiops";
  const composeOpen = page.kind === "compose";
  const ftpOpen = page.kind === "files";
  const databaseOpen = page.kind === "database";
  const infraOpen = page.kind === "infra";
  const batchOpen = page.kind === "batch";
  const schedulerOpen = page.kind === "scheduler";
  const remoteAssistPageOpen = page.kind === "assist";
  const [settingsBusy, setSettingsBusy] = useState(false);
  const [keepKubernetes, setKeepKubernetes] = useState(false);
  const rememberKubernetes = useCallback(() => setKeepKubernetes(true), []);
  const [composeBusy, setComposeBusy] = useState(false);
  const [kubeReturn, setKubeReturn] = useState<KubeWindowReturn>();
  const [incomingLinks, setIncomingLinks] = useState<KubeWorkspaceLink[]>([]);
  const incomingLink = incomingLinks[0];
  const [kubeLink, setKubeLink] = useState<KubeWorkspaceLink>();
  const [incident, setIncident] = useState<InspectionEvidence>();
  const settingsOpen = settingsSection !== null;
  const workspaceHidden = page.kind !== "workspace";
  const navigationLocked =
    !!kubeReturn || !!kubeLink || (settingsOpen && settingsBusy) || (composeOpen && composeBusy);
  const navigationLockedRef = useRef(false);
  navigationLockedRef.current = navigationLocked;
  const returnBlocked = useRef(false);
  returnBlocked.current =
    navigationLocked ||
    !!incident ||
    aiOpsOpen ||
    batchOpen ||
    ftpOpen ||
    databaseOpen ||
    infraOpen ||
    schedulerOpen ||
    remoteAssistPageOpen;
  const finishKubeReturn = useCallback(
    (id: string) => setKubeReturn((value) => (value?.id === id ? undefined : value)),
    [],
  );
  const openKubeLink = useCallback((link: KubeWorkspaceLink) => {
    if (returnBlocked.current || document.querySelector('[role="dialog"][aria-modal="true"]')) return;
    returnBlocked.current = true;
    setIncomingLinks((current) =>
      current.filter((pending) => kubeWorkspaceLinkKey(pending) !== kubeWorkspaceLinkKey(link)),
    );
    setPage({ kind: "compose" });
    setKubeLink(link);
  }, []);
  const acknowledgeKubeLink = useCallback(() => setKubeLink(undefined), []);
  const closeSettings = useCallback(
    () => setPage((current) => (current.kind === "settings" ? { kind: "workspace" } : current)),
    [],
  );
  const closeCompose = useCallback(() => {
    setPage((current) => (current.kind === "compose" ? { kind: "workspace" } : current));
    setComposeBusy(false);
    setIncident(undefined);
    setKubeLink(undefined);
  }, []);
  const returnFromCompose = useCallback(() => {
    closeCompose();
    focusTerminal();
  }, [closeCompose]);
  const schedulerOpenRef = useRef(false);
  schedulerOpenRef.current = schedulerOpen;
  const [overlay, setOverlay] = useState<AppOverlay | null>(null);
  const openOverlay = useCallback((next: AppOverlay) => setOverlay(next), []);
  const closeOverlay = useCallback((current: AppOverlay) => {
    setOverlay((open) => (open === current ? null : open));
  }, []);
  const closeOverlays = useCallback(() => setOverlay(null), []);
  return {
    page,
    setPage,
    settingsSection,
    aiOpsOpen,
    composeOpen,
    ftpOpen,
    databaseOpen,
    infraOpen,
    batchOpen,
    schedulerOpen,
    remoteAssistPageOpen,
    settingsOpen,
    workspaceHidden,
    navigationLocked,
    schedulerOpenRef,
    navigationLockedRef,
    returnBlocked,
    setSettingsBusy,
    keepKubernetes,
    rememberKubernetes,
    setComposeBusy,
    kubeReturn,
    setKubeReturn,
    incomingLinks,
    setIncomingLinks,
    incomingLink,
    kubeLink,
    setKubeLink,
    incident,
    setIncident,
    finishKubeReturn,
    openKubeLink,
    acknowledgeKubeLink,
    closeSettings,
    closeCompose,
    returnFromCompose,
    paletteOpen: overlay === "palette",
    quickOpen: overlay === "quick",
    jumpServerOpen: overlay === "jumpserver",
    playbookOpen: overlay === "playbook",
    workspacesOpen: overlay === "workspaces",
    openOverlay,
    closeOverlay,
    closeOverlays,
  };
}
