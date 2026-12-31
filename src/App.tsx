import { ShareIndicator } from "./components/agent/assist/CustomerShare";
import {
  Activity,
  ArrowLeftRight,
  BookOpenCheck,
  Bot,
  Columns2,
  FileClock,
  FolderOpen,
  LayoutGrid,
  Library,
  Maximize2,
  Minimize2,
  Radio,
  RefreshCw,
  Rows2,
  ScrollText,
  Search,
  X,
  Zap,
} from "lucide-react";
import { lazy, Suspense, useCallback, useEffect, useRef, useState } from "react";
import { AppBrand } from "./components/AppBrand";
import { CommandPalette } from "./components/CommandPalette";
import { ConfirmDialog } from "./components/ConfirmDialog";
import { ErrorBoundary } from "./components/ErrorBoundary";
import { HostForm } from "./components/HostForm";
import { JumpServerDialog } from "./components/host/JumpServerDialog";
import { OPEN_JUMP_SERVER_EVENT } from "./lib/jumpServer";
import { HostKeyDialog } from "./components/HostKeyDialog";
import { HostManager } from "./components/HostManager";
import { HostStatusStrip } from "./components/HostStatusStrip";
import { Sidebar } from "./components/Sidebar";
import { SplitPaneContainer, SplitTargetMenu } from "./components/SplitPaneContainer";
import { SshAuthDialog } from "./components/SshAuthDialog";
import { SshFidoTouchBanner } from "./components/SshFidoTouchBanner";
import { TabBar } from "./components/TabBar";
import { Toaster } from "./components/Toaster";
import { WorkspacesDialog } from "./components/WorkspacesDialog";
import { AskAiSessionDialog } from "./components/agent/AskAiSessionDialog";
import type { ScheduleJobPrefill } from "./components/scheduler/ScheduleJobDialog";
import { McpProposalDialog } from "./components/settings/McpProposalDialog";
import { McpUiBridgeListener } from "./components/settings/McpUiBridgeListener";
import { ConchDeepLinkListener } from "./components/ConchDeepLinkListener";
import { ExternalAiToolsMenu } from "./components/agent/ExternalAiToolsMenu";
import { NotificationCenterPopover } from "./components/NotificationCenterPopover";
import { UpdateNotice } from "./components/settings/UpdateControl";
import type { LibrarySection } from "./components/terminal/CommandLibrary";
import { WorkspaceBar } from "./components/terminal/WorkspaceBar";
import { useAppAgentRouting } from "./hooks/useAppAgentRouting";
import { useAppBridgeEvents } from "./hooks/useAppBridgeEvents";
import { useAppPaletteActions } from "./hooks/useAppPaletteActions";
import { useWorkspaceBootstrap } from "./hooks/useWorkspaceBootstrap";
import { useWorkspaceCommands } from "./hooks/useWorkspaceCommands";
import { useWorkspaceNavigation, type WorkspacePage } from "./hooks/useWorkspaceNavigation";
import { countExcludedProdPeers, useBroadcastStore } from "./lib/broadcastInput";
import { useExperimentalFeatures } from "./lib/experimental";
import { focusTerminal } from "./lib/focusTerminal";
import { formatDurationClock } from "./lib/format";
import { tr, useI18nStore } from "./lib/i18n";
import { INFRA_OPEN_TARGET_EVENT, type InfraOpenTarget } from "./lib/infraContextLink";
import { OPEN_AI_OPS_EVENT, type AiOpsPrefill } from "./lib/opsEngineIpc";
import { OPEN_INCIDENT_AUTOPILOT_EVENT, type IncidentAutopilotPrefill } from "./lib/autopilotIpc";
import { getHostEnv } from "./lib/pasteGuard";
import { isSftpCapableHost, isSftpCapableOpenTab } from "./lib/sessionCapabilities";
import { normalizeTree } from "./lib/splitTree";
import { isMacPlatform } from "./lib/shortcuts";
import { readTerminalPrefs, TERMINAL_PREFS_EVENT } from "./lib/terminalPrefs";
import type { Host, RemoteAssistStatus } from "./lib/types";
import { useShallow } from "zustand/react/shallow";
import { useAgentStore } from "./stores/agent";
import { tabConnectedUsername, useSessionStore, workspaceId } from "./stores/sessions";
import "./styles/terminal-m5.css";

const ComposePage = lazy(() =>
  import("./components/docker/ComposePage").then((m) => ({ default: m.ComposePage })),
);
const SettingsPage = lazy(() =>
  import("./components/settings/SettingsPage").then((m) => ({ default: m.SettingsPage })),
);
const SchedulerPanel = lazy(() =>
  import("./components/scheduler/SchedulerPanel").then((m) => ({ default: m.SchedulerPanel })),
);
const BatchInspection = lazy(() =>
  import("./components/batch/BatchInspection").then((m) => ({ default: m.BatchInspection })),
);
const FtpDialog = lazy(() => import("./components/sftp/FtpDialog").then((m) => ({ default: m.FtpDialog })));
const DatabasePanel = lazy(() =>
  import("./components/database/DatabasePanel").then((m) => ({ default: m.DatabasePanel })),
);
const InfraHubPanel = lazy(() =>
  import("./components/infra/InfraHubPanel").then((m) => ({ default: m.InfraHubPanel })),
);
const AiOpsWorkbench = lazy(() =>
  import("./components/aiops/AiOpsWorkbench").then((m) => ({ default: m.AiOpsWorkbench })),
);
const VncViewer = lazy(() => import("./components/vnc/VncViewer").then((m) => ({ default: m.VncViewer })));
const RdpSessionModal = lazy(() =>
  import("./components/rdp/RdpSessionModal").then((m) => ({ default: m.RdpSessionModal })),
);
const OpsPlaybookDialog = lazy(() =>
  import("./components/batch/OpsPlaybookDialog").then((m) => ({ default: m.OpsPlaybookDialog })),
);
const RemoteAssistDialog = lazy(() =>
  import("./components/agent/RemoteAssistDialog").then((m) => ({ default: m.RemoteAssistDialog })),
);
const RemoteAssistWorkbench = lazy(() =>
  import("./components/agent/RemoteAssistWorkbench").then((m) => ({ default: m.RemoteAssistWorkbench })),
);
const TerminalView = lazy(() =>
  import("./components/terminal/TerminalView").then((m) => ({ default: m.TerminalView })),
);
const SftpPanel = lazy(() => import("./components/sftp/SftpPanel").then((m) => ({ default: m.SftpPanel })));
const HostStatusPanel = lazy(() =>
  import("./components/HostStatusPanel").then((m) => ({ default: m.HostStatusPanel })),
);
const IncidentAutopilotModal = lazy(() =>
  import("./components/ops/IncidentAutopilotModal").then((m) => ({ default: m.IncidentAutopilotModal })),
);

export default function App({ onStartupReady }: { onStartupReady?: () => void }) {
  const { tabs, activeId, paneIds, splitDirection, layouts, openLocalTab, hostkeyPrompt, resolveHostkey } =
    useSessionStore(
      useShallow((s) => ({
        tabs: s.tabs,
        activeId: s.activeId,
        paneIds: s.paneIds,
        splitDirection: s.splitDirection,
        layouts: s.layouts,
        openLocalTab: s.openLocalTab,
        hostkeyPrompt: s.hostkeyPrompt,
        resolveHostkey: s.resolveHostkey,
      })),
    );
  const [toolsTargets, setToolsTargets] = useState<Record<string, HTMLDivElement>>({});
  const registerToolsTarget = useCallback((id: string, node: HTMLDivElement | null) => {
    setToolsTargets((previous) => {
      if (previous[id] === node || (!node && !previous[id])) return previous;
      const next = { ...previous };
      if (node) next[id] = node;
      else delete next[id];
      return next;
    });
  }, []);
  const [libraryTarget, setLibraryTarget] = useState<HTMLDivElement | null>(null);
  const [libraryOpen, setLibraryOpen] = useState(false);
  const [librarySection, setLibrarySection] = useState<LibrarySection>("history");
  const {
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
    paletteOpen,
    quickOpen,
    jumpServerOpen,
    playbookOpen,
    workspacesOpen,
    openOverlay,
    closeOverlay,
    closeOverlays,
  } = useWorkspaceNavigation();
  useEffect(() => {
    const open = () => openOverlay("jumpserver");
    window.addEventListener(OPEN_JUMP_SERVER_EVENT, open);
    return () => window.removeEventListener(OPEN_JUMP_SERVER_EVENT, open);
  }, [openOverlay]);
  const [workspaceActive, setWorkspaceActive] = useState(false);
  const [keepFiles, setKeepFiles] = useState(false);
  const [keepDatabase, setKeepDatabase] = useState(false);
  const [keepAiOps, setKeepAiOps] = useState(false);
  const [keepInfra, setKeepInfra] = useState(false);
  useEffect(() => {
    if (ftpOpen) setKeepFiles(true);
  }, [ftpOpen]);
  useEffect(() => {
    if (databaseOpen) setKeepDatabase(true);
  }, [databaseOpen]);
  useEffect(() => {
    if (aiOpsOpen) setKeepAiOps(true);
  }, [aiOpsOpen]);
  useEffect(() => {
    if (infraOpen) setKeepInfra(true);
  }, [infraOpen]);
  const [hosts, setHosts] = useState<Host[]>([]);
  const hostsRef = useRef<Host[]>(hosts);
  hostsRef.current = hosts;
  const [schedulerPrefill, setSchedulerPrefill] = useState<ScheduleJobPrefill | null>(null);
  const [schedulerHasAnomaly, setSchedulerHasAnomaly] = useState(false);
  const [batchRecord, setBatchRecord] = useState<string>();
  const [activeVncHost, setActiveVncHost] = useState<Host | null>(null);
  const [activeRdpHost, setActiveRdpHost] = useState<Host | null>(null);
  const [autopilotPrefill, setAutopilotPrefill] = useState<IncidentAutopilotPrefill | null>(null);
  useEffect(() => {
    const onOpen = (ev: Event) => {
      const detail = (ev as CustomEvent<IncidentAutopilotPrefill>).detail ?? {};
      setAutopilotPrefill(detail);
    };
    window.addEventListener(OPEN_INCIDENT_AUTOPILOT_EVENT, onOpen);
    return () => window.removeEventListener(OPEN_INCIDENT_AUTOPILOT_EVENT, onOpen);
  }, []);
  const openAnyHost = useCallback((h: Host) => {
    if (h.protocol === "vnc") {
      setActiveVncHost(h);
      return;
    }
    if (h.protocol === "rdp") {
      setActiveRdpHost(h);
      return;
    }
    setWorkspaceActive(true);
    void useSessionStore.getState().openSshTab(h);
  }, []);
  useEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | undefined;
    void import("@tauri-apps/api/event")
      .then(({ listen }) =>
        listen<number>("tray-connect-host", ({ payload }) => {
          const target = hostsRef.current.find((h) => h.id === payload);
          if (target) {
            closePage();
            openAnyHost(target);
          }
        }),
      )
      .then((fn) => {
        if (disposed) fn();
        else unlisten = fn;
      })
      .catch(() => {});
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, [openAnyHost]);
  const [ftpInitialTab, setFtpInitialTab] = useState<"sftp" | "ftp" | "tunnels">("sftp");
  const [mcpRunning, setMcpRunning] = useState<{ running: boolean; port: number }>({
    running: false,
    port: 38921,
  });
  const [remoteAssistShowSetup, setRemoteAssistShowSetup] = useState(false);
  const [remoteAssistStatus, setRemoteAssistStatus] = useState<RemoteAssistStatus | null>(null);
  const closePage = () => {
    closeCompose();
    setPage({ kind: "workspace" });
    setRemoteAssistShowSetup(false);
  };
  const openCompose = () => {
    setRemoteAssistShowSetup(false);
    setPage({ kind: "compose" });
  };
  const openBatch = () => {
    closePage();
    setBatchRecord(undefined);
    setPage({ kind: "batch" });
  };
  const openScheduler = () => {
    closePage();
    setSchedulerHasAnomaly(false);
    setPage({ kind: "scheduler" });
  };
  const openFiles = () => {
    closePage();
    setFtpInitialTab("sftp");
    setPage({ kind: "files" });
  };
  const [infraPrefill, setInfraPrefill] = useState<InfraOpenTarget | null>(null);
  const [infraNavSeq, setInfraNavSeq] = useState(0);
  const [aiOpsPrefill, setAiOpsPrefill] = useState<AiOpsPrefill | null>(null);
  const [aiOpsActiveTab, setAiOpsActiveTab] = useState<string>("triage");
  const [aiOpsReturnPage, setAiOpsReturnPage] = useState<WorkspacePage | null>(null);
  const pageRef = useRef<WorkspacePage>(page);
  pageRef.current = page;
  const openServices = () => {
    closePage();
    setAiOpsReturnPage(null);
    setAiOpsActiveTab("service");
    setAiOpsPrefill({ tab: "service" });
    setPage({ kind: "aiops" });
  };
  const openAiOps = () => {
    closePage();
    setAiOpsReturnPage(null);
    if (aiOpsActiveTab === "service") {
      setAiOpsActiveTab("triage");
      setAiOpsPrefill({ tab: "triage" });
    }
    setPage({ kind: "aiops" });
  };
  useEffect(() => {
    const onOpenAiOps = (e: Event) => {
      const detail = (e as CustomEvent<AiOpsPrefill>).detail ?? {};
      if (pageRef.current.kind !== "aiops") {
        setAiOpsReturnPage(pageRef.current);
      }
      closeOverlays();
      setRemoteAssistShowSetup(false);
      if (detail.tab) setAiOpsActiveTab(detail.tab);
      setAiOpsPrefill(detail);
      setPage({ kind: "aiops" });
    };
    window.addEventListener(OPEN_AI_OPS_EVENT, onOpenAiOps);
    return () => window.removeEventListener(OPEN_AI_OPS_EVENT, onOpenAiOps);
  }, [closeOverlays, setPage]);
  const openDatabase = () => {
    closePage();
    setPage({ kind: "database" });
  };
  const openInfra = () => {
    closePage();
    setPage({ kind: "infra" });
  };
  useEffect(() => {
    const onInfraTarget = (e: Event) => {
      const detail = (e as CustomEvent<InfraOpenTarget>).detail;
      if (!detail) return;
      closeOverlays();
      setRemoteAssistShowSetup(false);
      if (detail.destination === "database") {
        setPage({ kind: "database" });
      } else {
        setInfraPrefill(detail);
        setInfraNavSeq((n) => n + 1);
        setPage({ kind: "infra" });
      }
    };
    window.addEventListener(INFRA_OPEN_TARGET_EVENT, onInfraTarget);
    return () => window.removeEventListener(INFRA_OPEN_TARGET_EVENT, onInfraTarget);
  }, [closeOverlays, setPage]);
  const openTunnels = () => {
    closePage();
    setFtpInitialTab("tunnels");
    setPage({ kind: "files" });
  };
  const openRemoteAssist = () => {
    closePage();
    setRemoteAssistShowSetup(false);
    setPage({ kind: "assist" });
  };
  useEffect(() => {
    if (remoteAssistShowSetup && remoteAssistStatus?.state !== "connected") {
      setRemoteAssistShowSetup(false);
    }
  }, [remoteAssistShowSetup, remoteAssistStatus?.state]);
  const [workspaceRevision, setWorkspaceRevision] = useState(0);
  const filesOpen = Object.fromEntries(tabs.map((t) => [t.id, !!t.filesOpen]));
  const [filesEverOpened, setFilesEverOpened] = useState<Record<string, boolean>>({});
  useEffect(() => {
    const openedIds = tabs.filter((t) => t.filesOpen).map((t) => t.id);
    if (!openedIds.length) return;
    setFilesEverOpened((prev) => {
      if (openedIds.every((id) => prev[id])) return prev;
      const next = { ...prev };
      for (const id of openedIds) next[id] = true;
      return next;
    });
  }, [tabs]);
  const setFilesOpen = (update: (old: Record<string, boolean>) => Record<string, boolean>) => {
    const values = update(
      Object.fromEntries(useSessionStore.getState().tabs.map((t) => [t.id, !!t.filesOpen])),
    );
    for (const [id, filesOpen] of Object.entries(values))
      useSessionStore.getState().updateTab(id, { filesOpen });
  };
  useAppBridgeEvents({
    schedulerOpenRef,
    navigationLockedRef,
    returnBlockedRef: returnBlocked,
    setMcpRunning,
    setRemoteAssistStatus,
    setSchedulerHasAnomaly,
    onTrayNavigate: (payload) => {
      closeOverlays();
      setRemoteAssistShowSetup(false);
      setComposeBusy(false);
      setIncident(undefined);
      setKubeLink(undefined);
      if (payload === "scheduler") {
        setPage({ kind: "scheduler" });
        setSchedulerHasAnomaly(false);
      } else if (payload === "database") {
        setPage({ kind: "database" });
      } else if (payload === "new-local") {
        setPage({ kind: "workspace" });
        setWorkspaceActive(true);
        void openLocalTab();
      } else if (payload === "mcp") {
        setPage({ kind: "settings", section: "mcp" });
      }
    },
    onKubeReturn: (payload) => {
      setPage({ kind: "compose" });
      setKubeReturn(payload);
    },
    setIncomingLinks,
    onEditorCloseBlocked: (affectedTabIds) => {
      setFilesOpen((previous) => ({
        ...previous,
        ...Object.fromEntries(affectedTabIds.map((id) => [id, true])),
      }));
      if (affectedTabIds[0]) {
        closePage();
        useSessionStore.getState().setActive(affectedTabIds[0]);
      }
    },
    onOpenModelSettings: () => {
      closePage();
      setPage({ kind: "settings", section: "model" });
    },
  });
  const monitorOpen = Object.fromEntries(tabs.map((t) => [t.id, !!t.monitorOpen]));
  const setMonitorOpen = (update: (old: Record<string, boolean>) => Record<string, boolean>) => {
    for (const [id, opened] of Object.entries(update(monitorOpen)))
      useSessionStore.getState().updateTab(id, { monitorOpen: opened });
  };
  const { workspaceLoad, hostsChanged } = useWorkspaceBootstrap(setHosts, onStartupReady);
  const [restoreBannerDismissed, setRestoreBannerDismissed] = useState(false);
  useEffect(() => {
    if (workspaceLoad && incomingLink) openKubeLink(incomingLink);
  }, [workspaceLoad, incomingLink, openKubeLink]);
  const {
    agentDrafts,
    setAgentDrafts,
    askAiPending,
    setAskAiPending,
    canRestoreAgent,
    dispatchAskAi,
    handleRemoteAssistAskAi,
    handleStartRemoteAssistAgent,
  } = useAppAgentRouting(tabs, activeId, () => {
    closePage();
    setWorkspaceActive(true);
  });
  const active = tabs.find((t) => t.id === activeId);
  const showHostManager = page.kind === "workspace" && (!workspaceActive || tabs.length === 0);
  const showTerminalSessionBar = !workspaceHidden && !showHostManager && !!active;
  const connectedSinceRef = useRef<Record<string, number>>({});
  const [termFontSize, setTermFontSize] = useState(() => readTerminalPrefs().fontSize);

  useEffect(() => {
    const map = connectedSinceRef.current;
    const openIds = new Set<string>();
    for (const tab of tabs) {
      if (tab.status === "open") {
        openIds.add(tab.id);
        if (!map[tab.id]) map[tab.id] = Date.now();
      }
    }
    for (const id of Object.keys(map)) {
      if (!openIds.has(id)) delete map[id];
    }
  }, [tabs]);

  useEffect(() => {
    const syncFont = () => setTermFontSize(readTerminalPrefs().fontSize);
    window.addEventListener(TERMINAL_PREFS_EVENT, syncFont);
    return () => window.removeEventListener(TERMINAL_PREFS_EVENT, syncFont);
  }, []);
  const visible = paneIds.filter((id) => tabs.some((t) => t.id === id));
  if (!visible.length && activeId) visible.push(activeId);
  const members = active ? tabs.filter((t) => workspaceId(t) === workspaceId(active)) : [];
  const activeLayout = active ? layouts[workspaceId(active)] : undefined;
  const focused = !!activeLayout?.focused;
  const activeSplitTree = active
    ? normalizeTree(
        activeLayout?.tree,
        members.map((t) => t.id),
        splitDirection === "rows" ? "vertical" : "horizontal",
      )
    : null;
  useEffect(() => {
    if (activeId) setWorkspaceActive(true);
  }, [activeId]);
  const { hostFor, split, splitWithLocal, splitWithHost, retry, toggleFocus, openSaved, openRecent } =
    useWorkspaceCommands(hosts, workspaceHidden, () => openOverlay("palette"), openDatabase);
  const locale = useI18nStore((s) => s.locale);
  const t = useI18nStore((s) => s.t);
  const en = locale === "en";
  const actions = useAppPaletteActions({
    hosts,
    paletteOpen,
    workspaceRevision,
    active,
    tabs,
    focused,
    canRestoreAgent,
    commands: { split, toggleFocus, openSaved, openRecent },
    navigation: {
      setPage,
      closePage,
      openAnyHost,
      openRemoteAssist,
      openScheduler,
      openFiles,
      openDatabase,
      openAiOps,
      openCurrentSessionFiles: () => {
        const st = useSessionStore.getState();
        const cur = st.tabs.find((x) => x.id === st.activeId);
        if (cur && cur.kind === "ssh" && cur.status === "open") {
          closePage();
          setPage({ kind: "workspace" });
          st.updateTab(cur.id, { filesOpen: true });
        }
      },
      openTunnels,
      openCompose,
      openBatch,
      openInfra,
      openOverlay,
      openLibrary: (section) => {
        setLibrarySection(section);
        setLibraryOpen(true);
      },
    },
  });
  const [experimental] = useExperimentalFeatures();
  const workspaceBroadcast = useBroadcastStore((s) =>
    active ? !!s.byWorkspace[workspaceId(active)] : false,
  );
  const workspaceBroadcastAllowProd = useBroadcastStore((s) =>
    active ? !!s.allowProduction[workspaceId(active)] : false,
  );
  const [broadcastProdConfirmOpen, setBroadcastProdConfirmOpen] = useState(false);
  const toggleWorkspaceBroadcast = () => {
    if (active) useBroadcastStore.getState().toggle(workspaceId(active));
  };
  const toggleBroadcastAllowProd = () => {
    if (!active) return;
    if (workspaceBroadcastAllowProd) {
      useBroadcastStore.getState().setAllowProduction(workspaceId(active), false);
    } else {
      setBroadcastProdConfirmOpen(true);
    }
  };
  const prodBroadcastHostNames = members
    .filter(
      (m) =>
        m.kind === "ssh" &&
        m.status === "open" &&
        m.view === "shell" &&
        m.hostId != null &&
        getHostEnv(m.hostId) === "prod",
    )
    .map((m) => hosts.find((h) => h.id === m.hostId)?.alias ?? m.title);
  const openShellPeers = members.filter((m) => m.status === "open" && m.view === "shell").length;
  const excludedProdPeers = countExcludedProdPeers(
    tabs,
    active,
    workspaceBroadcast,
    workspaceBroadcastAllowProd,
  );
  useEffect(() => {
    if (active && members.length <= 1 && workspaceBroadcast) {
      useBroadcastStore.getState().setEnabled(workspaceId(active), false);
    }
  }, [active, members.length, workspaceBroadcast]);

  const restoredSshTabs = tabs.filter(
    (tab) => tab.kind === "ssh" && tab.restoredPlaceholder && tab.status === "closed" && !tab.restoreIssue,
  );
  const restoredTmuxCount = restoredSshTabs.filter((tab) => !!tab.persistent).length;
  const restoreAllRestoredSsh = () => {
    setRestoreBannerDismissed(true);
    void Promise.all(restoredSshTabs.map((tab) => useSessionStore.getState().reconnectTab(tab.id)));
  };

  return (
    <div className="flex h-full min-h-0 flex-col overflow-hidden bg-bg">
      <header
        data-tauri-drag-region="deep"
        className="app-titlebar flex shrink-0 items-center gap-2 border-b border-edge pr-2"
      >
        <div className="flex min-w-0 flex-1 items-center gap-2">
          <div className="app-titlebar-lead flex shrink-0 items-center">
            <AppBrand compact />
          </div>
          <TabBar
            className="min-w-0 flex-1"
            onActivate={() => {
              if (page.kind !== "workspace" && !navigationLocked) closePage();
              setWorkspaceActive(true);
            }}
            onSelect={focusTerminal}
          />
        </div>
        <div className="flex shrink-0 items-center gap-1">
          <button
            type="button"
            data-tauri-drag-region="false"
            className="app-global-search shrink-0"
            aria-label={t("shell.globalSearchLabel")}
            title={`${t("shell.globalSearchLabel")} · ${isMacPlatform() ? "⌘K" : "Ctrl+K"}`}
            onClick={() => openOverlay("palette")}
          >
            <Search size={13} aria-hidden="true" className="shrink-0" />
            <span className="min-w-0 flex-1 truncate text-left">{t("shell.globalSearch")}</span>
            <kbd className="ui-kbd">{isMacPlatform() ? "⌘K" : "Ctrl+K"}</kbd>
          </button>
          <span aria-hidden="true" className="mx-0.5 h-4 w-px bg-edge" />
          {incomingLink && (
            <button
              className="toolbar-button"
              disabled={navigationLocked}
              onClick={() => openKubeLink(incomingLink)}
            >
              {incomingLink.kind === "logQuery" ? (
                <>
                  <ScrollText size={14} aria-hidden="true" />
                  {tr(en, "app.openLogQuery")}
                </>
              ) : incomingLink.kind === "rolloutReview" ? (
                <>
                  <Activity size={14} aria-hidden="true" />
                  {tr(en, "app.openRolloutReview")}
                </>
              ) : incomingLink.kind === "logComparison" ? (
                <>
                  <ScrollText size={14} aria-hidden="true" />
                  {tr(en, "app.openLogComparison")}
                </>
              ) : (
                <>
                  <FileClock size={14} aria-hidden="true" />
                  {tr(en, "app.openIncidentHandoff")}
                </>
              )}
              {incomingLinks.length > 1 && `（${incomingLinks.length}）`}
            </button>
          )}
          <div
            role="group"
            aria-label={t("shell.layoutTools")}
            className={`flex items-center gap-0.5 ${workspaceHidden ? "hidden" : ""}`}
          >
            {members.length > 1 && (
              <button
                className={`toolbar-button ${workspaceBroadcast ? "border-warn/60 bg-warn/15 text-warn" : ""}`}
                aria-pressed={workspaceBroadcast}
                title={tr(en, "app.mirrorKeyboardInputAcrossConnected")}
                onClick={toggleWorkspaceBroadcast}
              >
                <Radio size={13} aria-hidden="true" />
                <span className="toolbar-label">
                  {workspaceBroadcast ? tr(en, "app.syncing", { openShellPeers }) : t("tabbar.broadcast")}
                </span>
              </button>
            )}
            {members.length > 1 && (
              <button
                className="ui-icon-btn ui-icon-btn-sm"
                aria-pressed={focused}
                aria-label={focused ? t("tabbar.restoreSplit") : t("tabbar.focus")}
                title={focused ? t("tabbar.restoreSplit") : t("tabbar.focus")}
                onClick={toggleFocus}
              >
                {focused ? (
                  <Minimize2 size={13} aria-hidden="true" />
                ) : (
                  <Maximize2 size={13} aria-hidden="true" />
                )}
              </button>
            )}
            <button
              className="ui-icon-btn ui-icon-btn-sm"
              aria-label={t("tabbar.splitRight")}
              title={`${t("tabbar.splitRight")} · ${isMacPlatform() ? "⌘D" : "Ctrl+D"}`}
              disabled={!active || members.length >= 4 || (active.kind === "ssh" && !hostFor(active))}
              onClick={() => split("columns")}
            >
              <Columns2 size={14} aria-hidden="true" />
            </button>
            <button
              className="ui-icon-btn ui-icon-btn-sm"
              aria-label={t("tabbar.splitDown")}
              title={`${t("tabbar.splitDown")} · ${isMacPlatform() ? "⇧⌘D" : "Ctrl+Shift+D"}`}
              disabled={!active || members.length >= 4 || (active.kind === "ssh" && !hostFor(active))}
              onClick={() => split("rows")}
            >
              <Rows2 size={14} aria-hidden="true" />
            </button>
            <SplitTargetMenu
              hosts={hosts}
              disabled={!active || members.length >= 4}
              en={en}
              onSplitLocal={splitWithLocal}
              onSplitHost={splitWithHost}
            />
          </div>
          <span aria-hidden="true" className="mx-1 h-4 w-px bg-edge" />
          <button
            type="button"
            className="ui-icon-btn ui-icon-btn-sm"
            disabled={navigationLocked}
            aria-label={t("nav.localWorkspace")}
            title={`${t("shell.workspaceSwitcher")} · ${t("nav.localWorkspace")}`}
            onClick={() => {
              closePage();
              openOverlay("workspaces");
            }}
          >
            <LayoutGrid size={14} aria-hidden="true" />
          </button>
        </div>
      </header>
      <div className="flex min-h-0 min-w-0 flex-1 overflow-hidden">
        <Sidebar
          libraryVisible={libraryOpen}
          onLibraryVisible={setLibraryOpen}
          libraryTargetRef={setLibraryTarget}
          hideHostExplorer={showHostManager || (page.kind === "workspace" && workspaceActive)}
          activeTool={
            page.kind === "workspace"
              ? showHostManager
                ? undefined
                : "terminal"
              : page.kind === "aiops"
                ? aiOpsActiveTab === "service"
                  ? "services"
                  : "aiops"
                : page.kind
          }
          navigationLocked={navigationLocked}
          onShowConnections={() => {
            closePage();
            setWorkspaceActive(false);
          }}
          onShowTerminal={() => {
            closePage();
            setWorkspaceActive(true);
            if (!tabs.length) void openLocalTab();
            else focusTerminal();
          }}
          onCreateLocal={() => void openLocalTab()}
          onCreateLocalProfile={(profile) => void openLocalTab(false, profile)}
          onOpenHost={openAnyHost}
          onQuickSftpHost={(h) => {
            if (!isSftpCapableHost(h)) return;
            closePage();
            setWorkspaceActive(true);
            void useSessionStore
              .getState()
              .openSshTab(h)
              .then((openedTabId) => {
                if (!openedTabId) return;
                const st = useSessionStore.getState();
                // Bind strictly to the tab opened for host `h`; focus changes during connect
                // MUST NEVER open SFTP on an unrelated active tab (C01).
                const target = st.tabs.find((tab) => tab.id === openedTabId && isSftpCapableOpenTab(tab));
                if (target) st.updateTab(target.id, { filesOpen: true });
              });
          }}
          onOpenFtp={openFiles}
          onOpenServices={openServices}
          onOpenAiOps={openAiOps}
          onOpenDatabase={openDatabase}
          onOpenInfra={openInfra}
          onOpenRemoteAssist={openRemoteAssist}
          remoteAssistState={
            remoteAssistStatus?.state === "connected" ||
            remoteAssistStatus?.state === "waiting" ||
            remoteAssistStatus?.state === "error"
              ? remoteAssistStatus.state
              : "idle"
          }
          onOpenBatch={experimental.terminalOps ? openBatch : undefined}
          onOpenScheduler={openScheduler}
          schedulerHasAnomaly={schedulerHasAnomaly}
          onOpenCompose={openCompose}
          onOpenSettings={() => {
            closeCompose();
            setRemoteAssistShowSetup(false);
            setPage((current) =>
              current.kind === "settings" ? current : { kind: "settings", section: "last" },
            );
          }}
          onHostsChange={hostsChanged}
        />
        <main
          hidden={workspaceHidden}
          className={`${workspaceHidden ? "hidden" : "flex"} min-w-0 flex-1 flex-col bg-bg`}
        >
          {showHostManager && (
            <HostManager
              hosts={hosts}
              onHostsChange={hostsChanged}
              onOpenHost={(h) => {
                openAnyHost(h);
              }}
              onQuickSftpHost={(h) => {
                if (!isSftpCapableHost(h)) return;
                closePage();
                setWorkspaceActive(true);
                void useSessionStore
                  .getState()
                  .openSshTab(h)
                  .then((openedTabId) => {
                    if (!openedTabId) return;
                    const st = useSessionStore.getState();
                    const target = st.tabs.find((tab) => tab.id === openedTabId && isSftpCapableOpenTab(tab));
                    if (target) st.updateTab(target.id, { filesOpen: true });
                  });
              }}
              onOpenLocal={() => void openLocalTab()}
              onOpenLocalProfile={(profile) => void openLocalTab(false, profile)}
              onQuickConnect={() => openOverlay("quick")}
              onImportSsh={() => {
                closeCompose();
                setPage({ kind: "settings", section: "backup" });
              }}
              onAddCluster={openCompose}
              onConfigModel={() => {
                closeCompose();
                setRemoteAssistShowSetup(false);
                setPage({ kind: "settings", section: "model" });
              }}
            />
          )}
          {!showHostManager && !restoreBannerDismissed && restoredSshTabs.length > 0 && (
            <div
              role="status"
              className="conch-restore-bar flex shrink-0 flex-wrap items-center justify-between gap-2 border-b border-edge px-3 py-1.5 text-xs text-neutral-200"
            >
              <span className="flex items-center gap-2">
                <RefreshCw size={12} className="shrink-0 text-accent" aria-hidden="true" />
                {en
                  ? `Restored ${restoredSshTabs.length} disconnected SSH session${restoredSshTabs.length > 1 ? "s" : ""}${restoredTmuxCount > 0 ? ` (${restoredTmuxCount} tmux)` : ""} from your last workspace.`
                  : `已从上次工作区恢复 ${restoredSshTabs.length} 个未连接的 SSH 会话${restoredTmuxCount > 0 ? `（含 ${restoredTmuxCount} 个 tmux 持久会话）` : ""}。`}
              </span>
              <div className="flex items-center gap-1.5">
                <button
                  type="button"
                  className="ui-btn ui-btn-secondary ui-btn-sm border-white/20 bg-white/[0.1] text-neutral-100 hover:border-white/30 hover:bg-white/[0.16]"
                  onClick={restoreAllRestoredSsh}
                >
                  {tr(en, "app.restoreAllSshTmuxSessions")}
                </button>
                <button
                  type="button"
                  aria-label={tr(en, "app.dismissWorkspaceRestoreBanner")}
                  className="rounded p-0.5 text-weak hover:bg-raised hover:text-neutral-100"
                  onClick={() => setRestoreBannerDismissed(true)}
                >
                  <X size={13} aria-hidden="true" />
                </button>
              </div>
            </div>
          )}
          {!showHostManager && members.length > 1 && workspaceBroadcast && (
            <div
              role="status"
              className="flex shrink-0 items-center justify-between gap-2 border-b border-warn/40 bg-warn/10 px-3 py-1.5 text-xs text-warn"
            >
              <span className="flex items-center gap-1.5">
                <Radio size={13} aria-hidden="true" />
                {t("shell.broadcastOn", { count: Math.max(1, openShellPeers - excludedProdPeers) })}
                {excludedProdPeers > 0 && (
                  <strong className="ml-1 text-danger">
                    {t("shell.broadcastExcludedProd", { count: excludedProdPeers })}
                  </strong>
                )}
                {workspaceBroadcastAllowProd && (
                  <strong className="ml-1 text-danger">{t("shell.broadcastIncludesProd")}</strong>
                )}
              </span>
              <div className="flex items-center gap-1.5">
                {(excludedProdPeers > 0 || workspaceBroadcastAllowProd) && (
                  <button
                    type="button"
                    className="ui-btn ui-btn-danger ui-btn-sm"
                    onClick={toggleBroadcastAllowProd}
                  >
                    {workspaceBroadcastAllowProd
                      ? t("shell.broadcastRestoreExclude")
                      : t("shell.broadcastAllowProd")}
                  </button>
                )}
                <button
                  type="button"
                  className="ui-btn ui-btn-sm border-warn/40 text-warn hover:bg-warn/20"
                  onClick={toggleWorkspaceBroadcast}
                >
                  {t("shell.broadcastStop")}
                </button>
              </div>
            </div>
          )}
          <div
            hidden={showHostManager}
            onPointerDown={() => setWorkspaceActive(true)}
            onFocusCapture={() => setWorkspaceActive(true)}
            className={`workspace-canvas min-h-0 flex-1 bg-bg ${showHostManager ? "hidden" : "flex"}`}
          >
            <SplitPaneContainer
              tree={activeSplitTree}
              focusedTabId={focused ? activeId : null}
              tabs={tabs}
              visibleIds={visible}
              splitDirection={splitDirection}
              onResize={(splitId, ratio) => useSessionStore.getState().resizeSplit(splitId, ratio)}
              empty={null}
              renderPane={(t, { isSplit, isVisible, style }) => {
                const isActivePane = t.id === activeId;
                const tabHost = t.quick
                  ? ({ ...t.quick, id: 0, sort_order: 0 } as Host)
                  : hosts.find((h) => h.id === t.hostId);
                return (
                  <div
                    key={t.id}
                    onPointerDownCapture={() => {
                      if (!isActivePane) useSessionStore.getState().setActive(t.id);
                    }}
                    onFocusCapture={() => {
                      if (!isActivePane) useSessionStore.getState().setActive(t.id);
                    }}
                    data-pane={t.id}
                    data-pane-split={isSplit ? "true" : "false"}
                    data-pane-active={isActivePane ? "true" : "false"}
                    style={style}
                    inert={!isVisible}
                    className="session-pane relative flex min-h-0 min-w-0 flex-col overflow-hidden bg-bg"
                  >
                    <div className="pane-split-shell relative flex min-h-0 flex-1">
                      <div className="pane-main-column flex min-h-0 min-w-0 flex-1 flex-col">
                        <WorkspaceBar
                          onToolsTarget={registerToolsTarget}
                          onReconnect={() => void retry(t)}
                          tab={t}
                          host={tabHost}
                          hosts={hosts}
                          filesOpen={!!filesOpen[t.id]}
                          monitorOpen={!!monitorOpen[t.id]}
                          isSplit={isSplit}
                          isActive={isActivePane}
                          onFiles={() =>
                            setFilesOpen((s) => {
                              const next = !s[t.id];
                              if (!next) focusTerminal();
                              return { ...s, [t.id]: next };
                            })
                          }
                          onMonitor={() => setMonitorOpen((s) => ({ ...s, [t.id]: !s[t.id] }))}
                        />
                        {t.restoreIssue && (
                          <p role="status" className="border-b border-edge px-3 py-2 text-xs text-warn">
                            {t.restoreIssue}
                          </p>
                        )}
                        <div className="pane-body relative flex min-h-0 min-w-0 flex-1 flex-col">
                          <div className="min-h-0 flex-1">
                            <Suspense fallback={<div className="h-full w-full bg-bg" />}>
                              <TerminalView
                                loginUser={tabConnectedUsername(t, tabHost)}
                                hostAutoRecord={tabHost?.auto_record}
                                statusTarget={toolsTargets[`status:${t.id}`]}
                                toolsTarget={toolsTargets[t.id]}
                                libraryTarget={libraryTarget}
                                libraryVisible={libraryOpen}
                                librarySection={librarySection}
                                onLibrarySection={setLibrarySection}
                                sessionId={t.sessionId}
                                status={t.status}
                                active={isActivePane}
                                workspaceVisible={isVisible && !workspaceHidden && !showHostManager}
                                agentMode={t.view === "agent" && t.status !== "connecting"}
                                agentTab={t}
                                agentDraft={agentDrafts[t.id]}
                                onAgentDraftConsumed={() =>
                                  setAgentDrafts((s) => {
                                    const next = { ...s };
                                    delete next[t.id];
                                    return next;
                                  })
                                }
                              />
                            </Suspense>
                          </div>
                          {t.kind === "ssh" &&
                            t.view !== "agent" &&
                            !filesOpen[t.id] &&
                            !monitorOpen[t.id] &&
                            !t.disableMonitoring &&
                            !tabHost?.disable_monitoring &&
                            (!t.protocol || t.protocol === "ssh") && (
                              <HostStatusStrip
                                tab={t}
                                active={isVisible && !workspaceHidden}
                                panelOpen={!!monitorOpen[t.id]}
                                onOpenPanel={() => setMonitorOpen((s) => ({ ...s, [t.id]: true }))}
                              />
                            )}
                          {t.kind === "ssh" && (filesOpen[t.id] || filesEverOpened[t.id]) && (
                            <Suspense
                              fallback={
                                filesOpen[t.id] ? (
                                  <div className="flex h-48 items-center justify-center border-t border-edge bg-panel text-xs text-weak">
                                    {tr(en, "common.loading")}
                                  </div>
                                ) : null
                              }
                            >
                              <SftpPanel
                                loginUser={t.quick?.username ?? tabHost?.username}
                                sid={t.sessionId}
                                initialPath={t.sftpPath}
                                onPathChange={(path) =>
                                  useSessionStore.getState().updateTab(t.id, { sftpPath: path })
                                }
                                layout="bottom"
                                visible={!!filesOpen[t.id]}
                                connected={t.status === "open"}
                                onClose={() => {
                                  setFilesOpen((s) => ({ ...s, [t.id]: false }));
                                  focusTerminal();
                                }}
                              />
                            </Suspense>
                          )}
                        </div>
                      </div>
                      {monitorOpen[t.id] && (
                        <ErrorBoundary
                          resetKey={t.id}
                          className="status-panel flex min-h-0 shrink-0 flex-col items-center justify-center border-l border-edge bg-sidebar p-3 text-neutral-200"
                          onClose={() => setMonitorOpen((s) => ({ ...s, [t.id]: false }))}
                        >
                          <Suspense
                            fallback={
                              <aside className="flex w-72 shrink-0 items-center justify-center border-l border-edge bg-sidebar text-xs text-weak">
                                {tr(en, "common.loading")}
                              </aside>
                            }
                          >
                            <HostStatusPanel
                              tab={t}
                              active={isVisible}
                              onClose={() => setMonitorOpen((s) => ({ ...s, [t.id]: false }))}
                              onAnalyze={(text) => {
                                setAgentDrafts((s) => ({ ...s, [t.id]: text }));
                                useSessionStore.getState().setView(t.id, "agent");
                              }}
                            />
                          </Suspense>
                        </ErrorBoundary>
                      )}
                    </div>
                  </div>
                );
              }}
            />
          </div>
        </main>
        {(composeOpen || keepKubernetes) && (
          <ErrorBoundary key="compose">
            <Suspense
              fallback={
                composeOpen ? (
                  <div className="flex flex-1 items-center justify-center bg-bg text-xs text-weak">
                    {tr(en, "common.loading")}
                  </div>
                ) : null
              }
            >
              <ComposePage
                tabs={tabs}
                hosts={hosts}
                activeId={activeId}
                onBusy={setComposeBusy}
                incident={incident}
                visible={composeOpen}
                keepKubernetes={keepKubernetes}
                onOpenKubernetes={rememberKubernetes}
                kubeReturn={kubeReturn}
                onKubeReturnDone={finishKubeReturn}
                kubeLink={kubeLink}
                onKubeLinkReceived={acknowledgeKubeLink}
                onClose={
                  incident
                    ? () => {
                        setBatchRecord(incident.recordId);
                        closeCompose();
                        setPage({ kind: "batch" });
                      }
                    : returnFromCompose
                }
              />
            </Suspense>
          </ErrorBoundary>
        )}
        {settingsSection && (
          <ErrorBoundary key="settings">
            <Suspense
              fallback={
                <div className="flex flex-1 items-center justify-center bg-bg text-xs text-weak">
                  {tr(en, "common.loading")}
                </div>
              }
            >
              <SettingsPage
                onBusy={setSettingsBusy}
                onRevealUpdateBlocker={(blocker) => {
                  if (blocker.kind === "ftp") {
                    setFtpInitialTab("ftp");
                    setPage({ kind: "files" });
                  }
                  const state = useSessionStore.getState();
                  const target =
                    state.tabs.find((t) => t.sessionId === blocker.sid) ??
                    (blocker.kind === "agent"
                      ? state.tabs.find(
                          (t) =>
                            !["idle", "paused"].includes(
                              useAgentStore.getState().byTab[t.id]?.phase ?? "idle",
                            ),
                        )
                      : undefined);
                  if (target) {
                    state.setActive(target.id);
                    if (["editor", "transfer"].includes(blocker.kind))
                      state.updateTab(target.id, { filesOpen: true });
                    if (blocker.kind === "agent") state.setView(target.id, "agent");
                  }
                  closeSettings();
                  requestAnimationFrame(() => {
                    const pane = document.querySelector<HTMLElement>(`[data-pane="${target?.id}"]`);
                    (
                      pane?.querySelector<HTMLElement>(
                        blocker.kind === "editor" ? "[data-remote-editor] textarea" : "button",
                      ) ?? pane
                    )?.focus();
                  });
                }}
                initialSection={settingsSection === "last" ? undefined : settingsSection}
                onClose={closeSettings}
              />
            </Suspense>
          </ErrorBoundary>
        )}
        {batchOpen && (
          <ErrorBoundary key="batch">
            <Suspense
              fallback={
                <div className="flex flex-1 items-center justify-center bg-bg text-xs text-weak">
                  {tr(en, "common.loading")}
                </div>
              }
            >
              <BatchInspection
                initialRecordId={batchRecord}
                onClose={() =>
                  setPage((current) => (current.kind === "batch" ? { kind: "workspace" } : current))
                }
                onSaveAsSchedule={(prefill) => {
                  setSchedulerPrefill(prefill);
                  setPage({ kind: "scheduler" });
                }}
                onDiagnose={(evidence) => {
                  setIncident(evidence);
                  openCompose();
                }}
              />
            </Suspense>
          </ErrorBoundary>
        )}
        {schedulerOpen && (
          <ErrorBoundary key="scheduler">
            <Suspense
              fallback={
                <div className="flex flex-1 items-center justify-center bg-bg text-xs text-weak">
                  {tr(en, "common.loading")}
                </div>
              }
            >
              <SchedulerPanel
                hosts={hosts}
                initialPrefill={schedulerPrefill}
                onPrefillConsumed={() => setSchedulerPrefill(null)}
                onClose={() => {
                  setSchedulerHasAnomaly(false);
                  setPage((current) => (current.kind === "scheduler" ? { kind: "workspace" } : current));
                }}
              />
            </Suspense>
          </ErrorBoundary>
        )}
        {(ftpOpen || keepFiles) && (
          <div className={ftpOpen ? "flex min-h-0 flex-1 overflow-hidden" : "hidden"} aria-hidden={!ftpOpen}>
            <ErrorBoundary key="files">
              <Suspense
                fallback={
                  ftpOpen ? (
                    <div className="flex flex-1 items-center justify-center bg-bg text-xs text-weak">
                      {tr(en, "common.loading")}
                    </div>
                  ) : null
                }
              >
                <FtpDialog
                  hosts={hosts}
                  initialTab={ftpInitialTab}
                  visible={ftpOpen}
                  onOpenHostManager={() => {
                    setPage({ kind: "workspace" });
                    setWorkspaceActive(false);
                  }}
                  onClose={() =>
                    setPage((current) => (current.kind === "files" ? { kind: "workspace" } : current))
                  }
                />
              </Suspense>
            </ErrorBoundary>
          </div>
        )}
        {(databaseOpen || keepDatabase) && (
          <div
            className={databaseOpen ? "flex min-h-0 flex-1 overflow-hidden" : "hidden"}
            aria-hidden={!databaseOpen}
          >
            <ErrorBoundary key="database">
              <Suspense
                fallback={
                  databaseOpen ? (
                    <div className="flex flex-1 items-center justify-center bg-bg text-xs text-weak">
                      {tr(en, "common.loading")}
                    </div>
                  ) : null
                }
              >
                <DatabasePanel
                  onClose={() =>
                    setPage((current) => (current.kind === "database" ? { kind: "workspace" } : current))
                  }
                />
              </Suspense>
            </ErrorBoundary>
          </div>
        )}
        {(aiOpsOpen || keepAiOps) && (
          <div
            className={aiOpsOpen ? "flex min-h-0 flex-1 overflow-hidden" : "hidden"}
            aria-hidden={!aiOpsOpen}
          >
            <ErrorBoundary key="aiops">
              <Suspense
                fallback={
                  aiOpsOpen ? (
                    <div className="flex flex-1 items-center justify-center bg-bg text-xs text-weak">
                      {tr(en, "common.loading")}
                    </div>
                  ) : null
                }
              >
                <AiOpsWorkbench
                  initialPrefill={aiOpsPrefill}
                  onPrefillConsumed={() => setAiOpsPrefill(null)}
                  onActiveTabChange={setAiOpsActiveTab}
                  returnOrigin={
                    aiOpsReturnPage
                      ? {
                          label:
                            aiOpsReturnPage.kind === "compose"
                              ? t("shell.railApps")
                              : aiOpsReturnPage.kind === "database"
                                ? t("nav.database")
                                : aiOpsReturnPage.kind === "infra"
                                  ? t("sidebar.infra")
                                  : aiOpsReturnPage.kind === "scheduler"
                                    ? t("shell.railScheduler")
                                    : aiOpsReturnPage.kind === "files"
                                      ? t("shell.railFiles")
                                      : aiOpsReturnPage.kind === "batch"
                                        ? t("shell.railBatch")
                                        : active?.title || t("shell.railTerminal"),
                          onReturn: () => {
                            const target = aiOpsReturnPage;
                            setAiOpsReturnPage(null);
                            setPage(target);
                          },
                        }
                      : null
                  }
                  onClose={() =>
                    setPage((current) => (current.kind === "aiops" ? { kind: "workspace" } : current))
                  }
                />
              </Suspense>
            </ErrorBoundary>
          </div>
        )}
        {(infraOpen || keepInfra) && (
          <div
            className={infraOpen ? "flex min-h-0 flex-1 overflow-hidden" : "hidden"}
            aria-hidden={!infraOpen}
          >
            <ErrorBoundary key="infra">
              <Suspense
                fallback={
                  infraOpen ? (
                    <div className="flex flex-1 items-center justify-center bg-bg text-xs text-weak">
                      {tr(en, "common.loading")}
                    </div>
                  ) : null
                }
              >
                <InfraHubPanel
                  navSeq={infraNavSeq}
                  initialTab={infraPrefill?.tab}
                  initialHttpUrl={infraPrefill?.url}
                  initialChannel={infraPrefill?.channel}
                  initialSshHostId={infraPrefill?.sshHostId}
                  initialKubeContext={infraPrefill?.kubeContext}
                  initialKubeNamespace={infraPrefill?.kubeNamespace}
                  initialKubeService={infraPrefill?.kubeService}
                  initialKubePort={infraPrefill?.kubePort}
                  onClose={() => {
                    setInfraPrefill(null);
                    setPage((current) => (current.kind === "infra" ? { kind: "workspace" } : current));
                  }}
                />
              </Suspense>
            </ErrorBoundary>
          </div>
        )}
        {activeVncHost && (
          <Suspense fallback={null}>
            <VncViewer host={activeVncHost} onClose={() => setActiveVncHost(null)} />
          </Suspense>
        )}
        {activeRdpHost && (
          <Suspense fallback={null}>
            <RdpSessionModal host={activeRdpHost} onClose={() => setActiveRdpHost(null)} />
          </Suspense>
        )}
        {remoteAssistPageOpen && (
          <ErrorBoundary key="assist">
            <Suspense
              fallback={
                <div className="flex flex-1 items-center justify-center bg-bg text-xs text-weak">
                  {tr(en, "common.loading")}
                </div>
              }
            >
              {remoteAssistStatus?.state === "connected" && !remoteAssistShowSetup ? (
                <RemoteAssistWorkbench
                  status={remoteAssistStatus}
                  onStatusChange={setRemoteAssistStatus}
                  onClose={() => {
                    setRemoteAssistShowSetup(false);
                    setPage((current) => (current.kind === "assist" ? { kind: "workspace" } : current));
                    focusTerminal();
                  }}
                  onOpenPairing={() => setRemoteAssistShowSetup(true)}
                  onAskAi={(prompt) => void handleRemoteAssistAskAi(prompt)}
                />
              ) : (
                <RemoteAssistDialog
                  status={remoteAssistStatus}
                  onStatusChange={setRemoteAssistStatus}
                  onStartAgent={(st) => void handleStartRemoteAssistAgent(st)}
                  directHostLabel={
                    active?.kind === "ssh" && active.status === "open" ? active.title : undefined
                  }
                  onDirectSsh={() => {
                    setRemoteAssistShowSetup(false);
                    setPage((current) => (current.kind === "assist" ? { kind: "workspace" } : current));
                    if (active?.kind === "ssh" && active.status === "open") {
                      useSessionStore.getState().setView(active.id, "agent");
                    } else {
                      openOverlay("quick");
                    }
                  }}
                  onOpenWorkbench={() => setRemoteAssistShowSetup(false)}
                  onClose={() => {
                    setRemoteAssistShowSetup(false);
                    setPage((current) => (current.kind === "assist" ? { kind: "workspace" } : current));
                    focusTerminal();
                  }}
                />
              )}
            </Suspense>
          </ErrorBoundary>
        )}
      </div>
      <footer
        aria-label={t("shell.statusBar")}
        className="app-statusbar flex h-6 shrink-0 items-center gap-2.5 border-t border-edge bg-sidebar px-3 text-[11px] text-weak"
      >
        <span className={`flex shrink-0 items-center gap-1.5 ${active?.status === "open" ? "text-ok" : ""}`}>
          <span
            aria-hidden="true"
            className={`h-1.5 w-1.5 rounded-full ${active?.status === "open" ? "bg-ok" : active ? "bg-warn" : "bg-neutral-600"}`}
          />
          {active
            ? `${active.kind === "ssh" ? "SSH2" : t("status.local")} ${t(`status.${active.status}`)}`
            : t("status.disconnected")}
        </span>
        {showTerminalSessionBar && active ? (
          <>
            {active.status === "open" && (
              <SessionDurationClock tabId={active.id} startedAt={connectedSinceRef.current[active.id]} />
            )}
            <span className="hidden border-l border-edge pl-2.5 font-mono text-[10.5px] md:inline">
              UTF-8
            </span>
            <span className="hidden font-mono text-[10.5px] md:inline">{termFontSize}px</span>
            <span className="hidden items-center gap-0.5 border-l border-edge pl-2 lg:flex">
              <button
                type="button"
                className="statusbar-action"
                aria-pressed={libraryOpen}
                onClick={() => setLibraryOpen((v) => !v)}
              >
                <Library size={11} aria-hidden="true" />
                {t("shell.statusLibrary")}
              </button>
              {active.kind === "ssh" && (
                <button
                  type="button"
                  className="statusbar-action"
                  aria-pressed={!!filesOpen[active.id]}
                  disabled={active.status !== "open" && !filesOpen[active.id]}
                  onClick={() =>
                    setFilesOpen((s) => {
                      const next = !s[active.id];
                      if (!next) focusTerminal();
                      return { ...s, [active.id]: next };
                    })
                  }
                >
                  <FolderOpen size={11} aria-hidden="true" />
                  {t("shell.statusSftp")}
                </button>
              )}
              <button
                type="button"
                className="statusbar-action"
                aria-pressed={!!monitorOpen[active.id]}
                disabled={active.status !== "open" && !monitorOpen[active.id]}
                onClick={() => setMonitorOpen((s) => ({ ...s, [active.id]: !s[active.id] }))}
              >
                <Activity size={11} aria-hidden="true" />
                {t("shell.statusMonitor")}
              </button>
              <button
                type="button"
                className="statusbar-action"
                aria-pressed={active.view === "agent"}
                aria-label={t("shell.statusMode")}
                title={t("shell.statusMode")}
                onClick={() =>
                  useSessionStore.getState().setView(active.id, active.view === "agent" ? "shell" : "agent")
                }
              >
                <Bot size={11} aria-hidden="true" />
                Agent
              </button>
            </span>
          </>
        ) : (
          <span className="hidden items-center gap-3 border-l border-edge pl-3 sm:flex">
            <span>{t("shell.statusHosts", { count: hosts.length })}</span>
            <span>
              {t("shell.statusSessions", { count: tabs.filter((tab) => tab.status === "open").length })}
            </span>
          </span>
        )}
        <ShareIndicator />
        {(remoteAssistStatus?.state === "connected" || remoteAssistStatus?.state === "waiting") && (
          <button
            type="button"
            className="statusbar-action border-l border-edge pl-2.5"
            title={tr(en, "assist.triggerTitle")}
            onClick={openRemoteAssist}
          >
            <span
              aria-hidden="true"
              className={`h-1.5 w-1.5 rounded-full ${remoteAssistStatus.state === "connected" ? "bg-ok" : "bg-warn"}`}
            />
            {remoteAssistStatus.state === "connected"
              ? (remoteAssistStatus.nodes?.length ?? 0) > 1
                ? tr(en, "assist.triggerConnectedCluster", {
                    host: remoteAssistStatus.hostname || tr(en, "assist.unknownHost"),
                    count: remoteAssistStatus.nodes?.length ?? 1,
                  })
                : tr(en, "assist.triggerConnected", {
                    host: remoteAssistStatus.hostname || tr(en, "assist.unknownHost"),
                  })
              : remoteAssistStatus.pairingCode
                ? tr(en, "assist.triggerWaiting", { code: remoteAssistStatus.pairingCode })
                : tr(en, "assist.triggerLabel")}
          </button>
        )}
        <span className="ml-auto flex min-w-0 items-center gap-0.5">
          <button type="button" className="statusbar-action" onClick={() => openOverlay("quick")}>
            <Zap size={11} aria-hidden="true" />
            {t("tabbar.quickConnect")}
          </button>
          <button type="button" className="statusbar-action" onClick={openTunnels}>
            <ArrowLeftRight size={11} aria-hidden="true" />
            {t("tabbar.tunnels")}
          </button>
          {experimental.terminalOps && (
            <button type="button" className="statusbar-action" onClick={() => openOverlay("playbook")}>
              <BookOpenCheck size={11} aria-hidden="true" />
              {t("tabbar.playbooks")}
            </button>
          )}
          <span aria-hidden="true" className="mx-1.5 h-3 w-px bg-edge" />
          <button
            type="button"
            onClick={() => setPage({ kind: "settings", section: "mcp" })}
            title={
              mcpRunning.running
                ? tr(en, "app.localReadOnlyMcpServer", { port: mcpRunning.port })
                : tr(en, "app.openLocalMcpServerSettings")
            }
            className={`statusbar-action ${mcpRunning.running ? "text-ok" : ""}`}
          >
            <span className={`h-1.5 w-1.5 rounded-full ${mcpRunning.running ? "bg-ok" : "bg-neutral-600"}`} />
            <span className="font-mono">{mcpRunning.running ? `MCP :${mcpRunning.port}` : "MCP"}</span>
          </button>
          <ExternalAiToolsMenu compact popoverDirection="up" />
          <NotificationCenterPopover popoverDirection="up" />
          <UpdateNotice onOpen={() => setPage({ kind: "settings", section: "update" })} />
        </span>
      </footer>
      <SshAuthDialog />
      <SshFidoTouchBanner />
      <McpProposalDialog />
      <McpUiBridgeListener onOpenKubernetes={openCompose} onOpenTerminal={closePage} />
      <ConchDeepLinkListener
        onOpenKubernetes={openCompose}
        onOpenScheduler={() => openScheduler()}
        onOpenDatabase={openDatabase}
        onOpenInfra={openInfra}
        onOpenAutopilot={(title) => setAutopilotPrefill({ title })}
      />
      {autopilotPrefill !== null && (
        <Suspense fallback={null}>
          <IncidentAutopilotModal prefill={autopilotPrefill} onClose={() => setAutopilotPrefill(null)} />
        </Suspense>
      )}
      {hostkeyPrompt && (
        <HostKeyDialog
          fingerprint={hostkeyPrompt.fingerprint}
          changed={hostkeyPrompt.changed}
          hostLabel={hostkeyPrompt.hostLabel}
          onAccept={() => void resolveHostkey(true)}
          onReject={() => void resolveHostkey(false)}
        />
      )}
      {playbookOpen && (
        <Suspense fallback={null}>
          <OpsPlaybookDialog sessionId={active?.sessionId} onClose={() => closeOverlay("playbook")} />
        </Suspense>
      )}
      {askAiPending && (
        <AskAiSessionDialog
          pending={askAiPending}
          onNewSession={() => {
            const cur = askAiPending;
            setAskAiPending(null);
            void dispatchAskAi(cur.tabId, cur.request, { mode: "new" });
          }}
          onContinueCurrent={() => {
            const cur = askAiPending;
            setAskAiPending(null);
            void dispatchAskAi(cur.tabId, cur.request, { mode: "current" });
          }}
          onSelectSession={(sessionId) => {
            const cur = askAiPending;
            setAskAiPending(null);
            void dispatchAskAi(cur.tabId, cur.request, { mode: "session", sessionId });
          }}
          onCancel={() => setAskAiPending(null)}
        />
      )}
      {workspacesOpen && (
        <WorkspacesDialog
          onClose={() => closeOverlay("workspaces")}
          onChanged={() => setWorkspaceRevision((n) => n + 1)}
        />
      )}
      {paletteOpen && <CommandPalette actions={actions} onClose={() => closeOverlay("palette")} />}
      {jumpServerOpen && (
        <JumpServerDialog
          onClose={() => closeOverlay("jumpserver")}
          onConnect={(connection) => {
            closeOverlay("jumpserver");
            if (!navigationLocked) closePage();
            void useSessionStore.getState().openJumpServerTab(connection);
          }}
        />
      )}
      {quickOpen && (
        <HostForm
          quick
          onCancel={() => closeOverlay("quick")}
          onSubmit={async (input) => {
            closeOverlay("quick");
            await useSessionStore
              .getState()
              .openSshTab({ ...input, id: 0, sort_order: 0 } as Host, undefined, input);
          }}
        />
      )}
      {broadcastProdConfirmOpen && active && (
        <ConfirmDialog
          title={tr(en, "app.allowBroadcastInputToProd")}
          message={
            en
              ? `Every keystroke will also be sent directly to ${prodBroadcastHostNames.length || excludedProdPeers} production host(s)${prodBroadcastHostNames.length ? ` (${prodBroadcastHostNames.join(", ")})` : ""}. Double-check before executing commands.`
              : `开启后你的键盘输入将实时同步发送到 ${prodBroadcastHostNames.length || excludedProdPeers} 台 PROD 生产主机${prodBroadcastHostNames.length ? `（${prodBroadcastHostNames.join("、")}）` : ""}，请务必谨慎确认。`
          }
          confirmLabel={tr(en, "app.enableProdBroadcast")}
          cancelLabel={tr(en, "app.keepProdProtected")}
          onCancel={() => setBroadcastProdConfirmOpen(false)}
          onConfirm={() => {
            setBroadcastProdConfirmOpen(false);
            useBroadcastStore.getState().setAllowProduction(workspaceId(active), true);
          }}
        />
      )}
      <Toaster />
    </div>
  );
}

/**
 * Isolated 1-second session duration clock so open terminals never force root `<App />` re-renders.
 */
function SessionDurationClock({ tabId, startedAt }: { tabId: string; startedAt: number | undefined }) {
  const fallbackStartRef = useRef<number>(Date.now());
  const [now, setNow] = useState(() => Date.now());

  useEffect(() => {
    fallbackStartRef.current = startedAt ?? Date.now();
    setNow(Date.now());
    const timer = window.setInterval(() => setNow(Date.now()), 1000);
    return () => window.clearInterval(timer);
  }, [tabId, startedAt]);

  const origin = startedAt ?? fallbackStartRef.current;
  return (
    <span className="hidden border-l border-edge pl-2.5 font-mono tabular-nums text-neutral-300 sm:inline">
      {formatDurationClock(Math.max(0, (now - origin) / 1000))}
    </span>
  );
}
