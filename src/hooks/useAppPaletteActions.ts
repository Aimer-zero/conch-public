import { useEffect, useMemo, useState, type Dispatch, type SetStateAction } from "react";
import type { PaletteAction } from "../components/CommandPalette";
import type { LibrarySection } from "../components/terminal/CommandLibrary";
import { buildExtensionPaletteActions, useInstalledExtensions } from "../lib/extensionsRuntime";
import { tr, useI18nStore } from "../lib/i18n";
import { openIncidentAutopilot } from "../lib/autopilotIpc";
import { openAiOpsWorkbench } from "../lib/opsEngineIpc";
import {
  dispatchKubePaletteAction,
  getKubePaletteSnapshot,
  KUBE_PALETTE_SNAPSHOT_EVENT,
  type KubePaletteSnapshot,
} from "../lib/kubePaletteBridge";
import { extractTemplateParams } from "../lib/snippetTemplate";
import type { Host } from "../lib/types";
import { useAgentStore } from "../stores/agent";
import { useSessionStore, type Tab } from "../stores/sessions";
import { useToastStore } from "../stores/toast";
import { usePaletteData } from "./usePaletteData";
import type { useWorkspaceCommands } from "./useWorkspaceCommands";
import type { AppOverlay, WorkspacePage } from "./useWorkspaceNavigation";

type PaletteOptions = {
  hosts: Host[];
  paletteOpen: boolean;
  workspaceRevision: number;
  active: Tab | undefined;
  tabs: Tab[];
  focused: boolean;
  canRestoreAgent: boolean;
  commands: Pick<
    ReturnType<typeof useWorkspaceCommands>,
    "split" | "toggleFocus" | "openSaved" | "openRecent"
  >;
  navigation: {
    setPage: Dispatch<SetStateAction<WorkspacePage>>;
    closePage?: () => void;
    openAnyHost?: (host: Host) => void;
    openRemoteAssist: () => void;
    openScheduler: () => void;
    openFiles: () => void;
    openDatabase?: () => void;
    openAiOps?: () => void;
    openCurrentSessionFiles?: () => void;
    openTunnels: () => void;
    openCompose: () => void;
    openBatch: () => void;
    openInfra?: () => void;
    openOverlay: (overlay: AppOverlay) => void;
    openLibrary: (section: LibrarySection) => void;
  };
};

const EMPTY_PALETTE_ACTIONS: PaletteAction[] = [];

export function useAppPaletteActions({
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
    openCurrentSessionFiles,
    openTunnels,
    openCompose,
    openBatch,
    openInfra,
    openOverlay,
    openLibrary,
  },
}: PaletteOptions) {
  const { namedWorkspaces, snippets, recentTasks, services } = usePaletteData(
    paletteOpen,
    workspaceRevision,
    hosts,
  );
  const installedExtensions = useInstalledExtensions();
  const [kubeSnapshot, setKubeSnapshot] = useState<KubePaletteSnapshot>(() => getKubePaletteSnapshot());
  useEffect(() => {
    if (!paletteOpen) return;
    const sync = () => setKubeSnapshot(getKubePaletteSnapshot());
    sync();
    window.addEventListener(KUBE_PALETTE_SNAPSHOT_EVENT, sync);
    return () => window.removeEventListener(KUBE_PALETTE_SNAPSHOT_EVENT, sync);
  }, [paletteOpen]);
  const en = useI18nStore((s) => s.locale) === "en";
  const t = useI18nStore((s) => s.t);
  return useMemo<PaletteAction[]>(() => {
    if (!paletteOpen) return EMPTY_PALETTE_ACTIONS;
    return [
      {
        id: "local",
        label: tr(en, "tabbar.newLocal"),
        run: () => {
          closePage?.();
          void useSessionStore.getState().openLocalTab();
        },
      },
      ...(openDatabase
        ? [
            {
              id: "database",
              label: t("nav.database"),
              run: openDatabase,
            },
          ]
        : []),
      ...(openAiOps
        ? [
            {
              id: "aiops",
              label: t("aiops.railTitle"),
              run: openAiOps,
            },
          ]
        : []),
      {
        id: "quick",
        label: tr(en, "app.quickSshConnect"),
        hint: tr(en, "app.withoutSavingHost"),
        run: () => openOverlay("quick"),
      },
      {
        id: "remote-assist",
        label: tr(en, "assist.paletteLabel"),
        hint: tr(en, "assist.paletteHint"),
        run: openRemoteAssist,
      },
      {
        id: "playbook",
        label: tr(en, "app.aiPlaybooks"),
        hint: tr(en, "app.standardTroubleshootingPrompts"),
        run: () => openOverlay("playbook"),
      },
      {
        id: "incident-autopilot",
        label: tr(en, "autopilot.paletteLabel"),
        hint: tr(en, "autopilot.paletteHint"),
        run: () => openIncidentAutopilot({ sid: active?.sessionId }),
      },
      { id: "columns", label: t("tabbar.splitRight"), run: () => split("columns") },
      { id: "rows", label: t("tabbar.splitDown"), run: () => split("rows") },
      {
        id: "unsplit",
        label: focused ? t("tabbar.restoreSplit") : t("tabbar.focus"),
        hint: tr(en, "app.keepOtherPanes"),
        run: toggleFocus,
      },
      {
        id: "history",
        label: tr(en, "app.searchCommandHistory"),
        hint: tr(en, "app.libraryCurrentHost"),
        run: () => {
          openLibrary("history");
        },
      },
      {
        id: "snippets",
        label: tr(en, "app.commandSnippets"),
        hint: tr(en, "app.libraryAllHosts"),
        run: () => {
          openLibrary("snippets");
        },
      },
      {
        id: "settings",
        label: tr(en, "app.settingsModelProviders"),
        run: () => setPage({ kind: "settings", section: "model" }),
      },
      {
        id: "mcp",
        label: tr(en, "app.mcpIntegrationsServerClient"),
        hint: tr(en, "app.connectClaudeCodeCursorOr"),
        run: () => setPage({ kind: "settings", section: "mcp" }),
      },
      {
        id: "settings-sync",
        label: tr(en, "app.encryptedVaultSyncConchvault"),
        hint: tr(en, "app.settingsE2eeSync"),
        run: () => setPage({ kind: "settings", section: "sync" }),
      },
      {
        id: "settings-usage",
        label: tr(en, "app.llmUsageCostAnalytics"),
        hint: tr(en, "app.settingsFinops"),
        run: () => setPage({ kind: "settings", section: "usage" }),
      },
      {
        id: "shortcuts",
        label: tr(en, "settings.shortcuts"),
        hint: tr(en, "app.settingsAbout"),
        run: () => setPage({ kind: "settings", section: "about" }),
      },
      {
        id: "language",
        label: tr(en, "app.switchUiLanguageEnglish"),
        run: () => useI18nStore.getState().setLocale(en ? "zh" : "en"),
      },
      {
        id: "service-hub",
        label: tr(en, "aiops.tabService"),
        hint: tr(en, "aiops.title"),
        keywords: "service workspace aiops triage hub",
        run: () => openAiOpsWorkbench({ tab: "service" }),
      },
      ...services.map((svc) => ({
        id: `service-${svc.id}`,
        label: `${tr(en, "aiops.tabService")} · ${svc.name}`,
        hint: `${svc.env.toUpperCase()} · ${svc.edges.length} ${tr(en, "aiops.serviceBoundAssets")}`,
        keywords: `service aiops triage ${svc.name} ${svc.env} ${svc.tags.join(" ")}`,
        run: () =>
          openAiOpsWorkbench({
            tab: "service",
            service: svc.name,
            env: svc.env || undefined,
          }),
      })),
      {
        id: "scheduler",
        label: tr(en, "app.scheduledTasksCronInspections"),
        hint: tr(en, "app.manageRecurringChecksWebhooks"),
        run: openScheduler,
      },
      ...(active && active.kind === "ssh" && active.status === "open" && openCurrentSessionFiles
        ? [
            {
              id: "current-host-files",
              label: tr(en, "app.currentHostFiles"),
              hint: `${active.title} · ${tr(en, "app.currentHostFilesHint")}`,
              keywords: "sftp files current host drawer",
              run: openCurrentSessionFiles,
            },
          ]
        : []),
      {
        id: "files",
        label: tr(en, "app.filesWorkspaceSftpFtpSync"),
        hint: tr(en, "app.browseRemoteFilesBookmarks"),
        run: openFiles,
      },
      {
        id: "tunnels",
        label: tr(en, "app.sshPortTunnels"),
        hint: tr(en, "app.forwardMysqlRedisK3sLocally"),
        run: openTunnels,
      },
      {
        id: "compose",
        label: tr(en, "app.appsClustersComposeDockerK8s"),
        run: openCompose,
      },
      ...(openInfra
        ? [
            {
              id: "infra",
              label: t("infra.title"),
              hint: `${t("infra.tabHttp")} · ${t("infra.tabMq")} · ${t("infra.tabObs")} · ${t("infra.tabRegistry")}`,
              keywords:
                "http grpc ws websocket curl kafka rabbitmq nats elasticsearch prometheus loki etcd nacos consul infra",
              run: openInfra,
            },
          ]
        : []),
      {
        id: "kube-security-center",
        label: tr(en, "kube.palette.openSecurity"),
        keywords: "k8s kubernetes cve trivy security rbac compliance",
        run: () => {
          openCompose();
          dispatchKubePaletteAction({ type: "openTool", tool: "security" });
        },
      },
      {
        id: "kube-cost",
        label: tr(en, "kube.palette.openCost"),
        keywords: "k8s kubernetes kubecost cost efficiency finops",
        run: () => {
          openCompose();
          dispatchKubePaletteAction({ type: "openResource", resource: "cost" });
        },
      },
      {
        id: "kube-autoscaling",
        label: tr(en, "kube.palette.openAutoscaling"),
        keywords: "k8s kubernetes hpa keda karpenter autoscaling",
        run: () => {
          openCompose();
          dispatchKubePaletteAction({ type: "openResource", resource: "autoscalingOverview" });
        },
      },
      {
        id: "kube-cel-policies",
        label: tr(en, "kube.palette.openPolicies"),
        keywords: "k8s kubernetes cel validatingadmissionpolicy admission",
        run: () => {
          openCompose();
          dispatchKubePaletteAction({ type: "openResource", resource: "validatingAdmissionPolicies" });
        },
      },
      ...kubeSnapshot.clusters.map((cluster) => ({
        id: `kube-cluster-${cluster.key}`,
        label: tr(en, "kube.palette.switchCluster", { name: cluster.label }),
        hint: cluster.context,
        keywords: `k8s cluster ${cluster.label} ${cluster.context}`,
        run: () => {
          openCompose();
          dispatchKubePaletteAction({ type: "switchCluster", clusterKey: cluster.key });
        },
      })),
      ...kubeSnapshot.namespaces.slice(0, 24).map((ns) => ({
        id: `kube-ns-${ns}`,
        label: tr(en, "kube.palette.switchNamespace", { name: ns }),
        keywords: `k8s namespace ns ${ns}`,
        run: () => {
          openCompose();
          dispatchKubePaletteAction({ type: "switchNamespace", namespace: ns });
        },
      })),
      { id: "workspaces", label: tr(en, "app.workspaces"), run: () => openOverlay("workspaces") },
      ...namedWorkspaces.map((w) => ({
        id: `workspace-${w.id}`,
        label: `${tr(en, "app.workspace")} · ${w.name}`,
        hint: tr(en, "app.panes", { count: w.snapshot.tabs.length }),
        run: () => void openSaved(w),
      })),
      ...snippets.map((s) => ({
        id: `snippet-${s.id}`,
        label: `${tr(en, "app.insertSnippet")} · ${s.name}`,
        hint: s.command,
        run: () => {
          const state = useSessionStore.getState(),
            tab = state.tabs.find((t) => t.id === state.activeId);
          if (!tab || tab.status !== "open" || tab.view !== "shell") {
            useToastStore.getState().push("error", tr(en, "app.openAConnectedShellFirst"));
            return;
          }
          if (extractTemplateParams(s.command).length > 0) {
            openLibrary("snippets");
            requestAnimationFrame(() => {
              window.dispatchEvent(
                new CustomEvent("conch-open-snippet-params", { detail: { sid: tab.sessionId, snippet: s } }),
              );
            });
          } else {
            window.dispatchEvent(
              new CustomEvent("conch-insert-snippet", { detail: { sid: tab.sessionId, command: s.command } }),
            );
          }
        },
      })),
      ...recentTasks.map((task) => ({
        id: `task-${task.sessionId}`,
        label: `${tr(en, "app.recentTask")} · ${task.goal}`,
        hint: `${task.title} · ${task.status === "finished" ? tr(en, "app.finished") : tr(en, "app.paused")}`,
        run: () => openRecent(task),
      })),
      ...(active?.status === "open"
        ? [
            {
              id: "agent-new",
              label: tr(en, "app.newAgentChat"),
              hint: tr(en, "app.currentHost"),
              run: () => {
                closePage?.();
                useSessionStore.getState().setView(active.id, "agent");
                void useAgentStore.getState().newSession(active.id, active);
              },
            },
          ]
        : []),
      ...(active?.view === "agent" && active.status === "open" && canRestoreAgent
        ? [
            {
              id: "agent-restore",
              label: tr(en, "app.resumeLastAgentSession"),
              hint: tr(en, "app.currentHost"),
              run: () => {
                void useAgentStore.getState().restoreLast(active.id, active);
              },
            },
          ]
        : []),
      { id: "batch", label: t("nav.batch"), run: openBatch },
      ...tabs.map((t) => ({
        id: t.id,
        label: `${tr(en, "app.switchTab")} · ${t.title}`,
        hint: t.kind,
        run: () => {
          closePage?.();
          useSessionStore.getState().setActive(t.id);
        },
      })),
      ...hosts.map((h) => ({
        id: `host-${h.id}`,
        label: `${tr(en, "common.connect")} · ${h.alias}`,
        hint: `${h.username}@${h.host}`,
        run: () => {
          closePage?.();
          if (openAnyHost) openAnyHost(h);
          else void useSessionStore.getState().openSshTab(h);
        },
      })),
      ...buildExtensionPaletteActions(installedExtensions, tr(en, "extensions.paletteGroup")),
    ];
  }, [
    paletteOpen,
    en,
    t,
    hosts,
    active,
    tabs,
    focused,
    canRestoreAgent,
    split,
    toggleFocus,
    openSaved,
    openRecent,
    setPage,
    openRemoteAssist,
    openScheduler,
    openFiles,
    openCurrentSessionFiles,
    openTunnels,
    openCompose,
    openBatch,
    openInfra,
    openOverlay,
    openLibrary,
    kubeSnapshot,
    namedWorkspaces,
    snippets,
    recentTasks,
    services,
    installedExtensions,
  ]);
}
