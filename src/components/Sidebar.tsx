import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { ipc } from "../lib/ipc";
import { errMsg } from "../lib/error";
import type { Host, HostInput, LocalShellProfile } from "../lib/types";
import { useSessionStore } from "../stores/sessions";
import { useToastStore } from "../stores/toast";
import {
  Boxes,
  Cable,
  ChevronDown,
  ChevronRight,
  Clock,
  Copy,
  Database,
  Folder,
  FolderOpen,
  Layers,
  Network,
  PanelLeftClose,
  PanelLeftOpen,
  Play,
  Server,
  Pencil,
  Plus,
  ScanLine,
  Search,
  Settings,
  Sparkles,
  Terminal,
  Trash2,
  X,
  Zap,
} from "lucide-react";
import { HostForm } from "./HostForm";
import { ConfirmDialog } from "./ConfirmDialog";
import { getHostEnv, HOST_ENV_EVENT, HOST_ENV_META, setHostEnv, type HostEnv } from "../lib/pasteGuard";
import {
  deleteHostColor,
  getHostColor,
  HOST_COLOR_EVENT,
  HOST_COLOR_META,
  setHostColor,
  type HostColorTag,
} from "../lib/hostTags";
import { useI18nStore, tr } from "../lib/i18n";
import { openAiOpsWorkbench } from "../lib/opsEngineIpc";
import { readUiPrefs, UI_PREFS_EVENT, writeUiPrefs } from "../lib/uiPrefs";

interface Props {
  libraryVisible?: boolean;
  onLibraryVisible?: (visible: boolean) => void;
  libraryTargetRef?: (node: HTMLDivElement | null) => void;
  hideHostExplorer?: boolean;
  activeTool?:
    | "terminal"
    | "services"
    | "aiops"
    | "batch"
    | "scheduler"
    | "files"
    | "database"
    | "infra"
    | "assist"
    | "settings"
    | "compose";
  navigationLocked?: boolean;
  onShowConnections?: () => void;
  onShowTerminal?: () => void;
  onCreateLocal: () => void;
  onCreateLocalProfile?: (profile: LocalShellProfile) => void;
  onOpenHost: (h: Host) => void;
  onQuickSftpHost?: (h: Host) => void;
  onOpenSettings: () => void;
  onOpenServices?: () => void;
  onOpenAiOps?: () => void;
  onOpenFtp?: () => void;
  onOpenDatabase?: () => void;
  onOpenInfra?: () => void;
  onOpenRemoteAssist?: () => void;
  remoteAssistState?: "idle" | "waiting" | "connected" | "error";
  onOpenBatch?: () => void;
  onOpenScheduler?: () => void;
  schedulerHasAnomaly?: boolean;
  onOpenCompose?: () => void;
  onHostsChange?: (hosts: Host[]) => void;
}

type EnvFilter = "all" | Exclude<HostEnv, "">;

function buildSshCommand(h: Host): string {
  const portPart = h.port && h.port !== 22 ? `-p ${h.port} ` : "";
  return `ssh ${portPart}${h.username}@${h.host}`;
}

export function Sidebar({
  onCreateLocal,
  onCreateLocalProfile,
  onOpenHost,
  onQuickSftpHost,
  onOpenSettings,
  onOpenServices,
  onOpenAiOps,
  onOpenFtp,
  onOpenDatabase,
  onOpenInfra,
  onOpenRemoteAssist,
  remoteAssistState,
  onOpenBatch,
  onOpenScheduler,
  schedulerHasAnomaly,
  onOpenCompose,
  onHostsChange,
  activeTool,
  navigationLocked,
  onShowConnections,
  onShowTerminal,
  libraryVisible = false,
  onLibraryVisible,
  libraryTargetRef,
  hideHostExplorer = false,
}: Props) {
  const t = useI18nStore((s) => s.t);
  const en = useI18nStore((s) => s.locale) === "en";
  const [railExpanded, setRailExpanded] = useState(() => readUiPrefs().railExpanded);
  useEffect(() => {
    const sync = () => setRailExpanded(readUiPrefs().railExpanded);
    window.addEventListener(UI_PREFS_EVENT, sync);
    return () => window.removeEventListener(UI_PREFS_EVENT, sync);
  }, []);
  const [explorerOpen, setExplorerOpen] = useState(true);
  const [explorerWidth, setExplorerWidth] = useState(() => {
    const saved = Number(localStorage.getItem("conch.sidebar.width"));
    return Number.isFinite(saved) && saved >= 200 && saved <= 420 ? saved : 248;
  });
  const [resizing, setResizing] = useState(false);
  const startResize = (event: React.PointerEvent<HTMLDivElement>) => {
    event.preventDefault();
    const startX = event.clientX;
    const startWidth = explorerWidth;
    let latest = startWidth;
    setResizing(true);
    const onMove = (e: PointerEvent) => {
      latest = Math.min(420, Math.max(200, startWidth + e.clientX - startX));
      setExplorerWidth(latest);
    };
    const onUp = () => {
      setResizing(false);
      localStorage.setItem("conch.sidebar.width", String(Math.round(latest)));
      window.removeEventListener("pointermove", onMove);
      window.removeEventListener("pointerup", onUp);
    };
    window.addEventListener("pointermove", onMove);
    window.addEventListener("pointerup", onUp);
  };
  useEffect(() => {
    if (libraryVisible) setExplorerOpen(true);
  }, [libraryVisible]);
  const showExplorer = libraryVisible
    ? ![
        "settings",
        "services",
        "aiops",
        "compose",
        "files",
        "database",
        "infra",
        "batch",
        "scheduler",
        "assist",
      ].includes(activeTool ?? "")
    : !hideHostExplorer &&
      explorerOpen &&
      ![
        "settings",
        "services",
        "aiops",
        "compose",
        "files",
        "database",
        "infra",
        "batch",
        "scheduler",
        "assist",
      ].includes(activeTool ?? "");
  const selectedTool = activeTool ?? (hideHostExplorer || explorerOpen ? "connections" : "terminal");
  const [collapsed, setCollapsed] = useState<Record<string, boolean>>({});
  const tabs = useSessionStore((s) => s.tabs);
  const activeId = useSessionStore((s) => s.activeId);
  const [hosts, setHosts] = useState<Host[]>([]);
  const [query, setQuery] = useState("");
  const [envFilter, setEnvFilter] = useState<EnvFilter>("all");
  const [creating, setCreating] = useState(false);
  const [editing, setEditing] = useState<Host | null>(null);
  const [deleting, setDeleting] = useState<Host | null>(null);
  const [profileMenuOpen, setProfileMenuOpen] = useState(false);
  const [shellProfiles, setShellProfiles] = useState<LocalShellProfile[] | null>(null);
  const [profilesLoading, setProfilesLoading] = useState(false);
  const profileMenuRef = useRef<HTMLDivElement>(null);
  const [contextMenu, setContextMenu] = useState<{ host: Host; x: number; y: number } | null>(null);
  const contextMenuRef = useRef<HTMLDivElement>(null);
  const [envTick, setEnvTick] = useState(0);
  const pendingEnvRef = useRef<HostEnv | undefined>(undefined);
  const pendingColorRef = useRef<HostColorTag | undefined>(undefined);
  const push = useToastStore((s) => s.push);

  useEffect(() => {
    if (!profileMenuOpen) return;
    let alive = true;
    setProfilesLoading(true);
    void ipc
      .localShellProfiles()
      .then((list) => {
        if (alive) setShellProfiles(Array.isArray(list) ? list : []);
      })
      .catch(() => {
        if (alive) setShellProfiles([]);
      })
      .finally(() => {
        if (alive) setProfilesLoading(false);
      });
    const onPointer = (e: PointerEvent) => {
      if (!profileMenuRef.current?.contains(e.target as Node)) setProfileMenuOpen(false);
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") setProfileMenuOpen(false);
    };
    document.addEventListener("pointerdown", onPointer, true);
    document.addEventListener("keydown", onKey);
    return () => {
      alive = false;
      document.removeEventListener("pointerdown", onPointer, true);
      document.removeEventListener("keydown", onKey);
    };
  }, [profileMenuOpen]);

  useEffect(() => {
    if (!contextMenu) return;
    const onPointer = (e: PointerEvent) => {
      if (!contextMenuRef.current?.contains(e.target as Node)) setContextMenu(null);
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault();
        e.stopPropagation();
        setContextMenu(null);
      }
    };
    const close = () => setContextMenu(null);
    document.addEventListener("pointerdown", onPointer, true);
    document.addEventListener("keydown", onKey, true);
    window.addEventListener("blur", close);
    window.addEventListener("resize", close);
    return () => {
      document.removeEventListener("pointerdown", onPointer, true);
      document.removeEventListener("keydown", onKey, true);
      window.removeEventListener("blur", close);
      window.removeEventListener("resize", close);
    };
  }, [contextMenu]);

  useLayoutEffect(() => {
    if (!contextMenu || !contextMenuRef.current) return;
    const rect = contextMenuRef.current.getBoundingClientRect();
    const margin = 8;
    const clampedX = Math.max(margin, Math.min(contextMenu.x, window.innerWidth - rect.width - margin));
    const clampedY = Math.max(margin, Math.min(contextMenu.y, window.innerHeight - rect.height - margin));
    if (clampedX !== contextMenu.x || clampedY !== contextMenu.y) {
      setContextMenu((prev) => (prev ? { ...prev, x: clampedX, y: clampedY } : null));
    }
  }, [contextMenu]);

  const reload = () =>
    ipc
      .hostList()
      .then((items) => {
        setHosts(items);
        onHostsChange?.(items);
      })
      .catch((e) => push("error", `读取主机失败：${errMsg(e)}`));

  useEffect(() => {
    void reload();
    const changed = () => void reload();
    const envChanged = () => setEnvTick((n) => n + 1);
    window.addEventListener("conch-hosts-changed", changed);
    window.addEventListener(HOST_ENV_EVENT, envChanged);
    window.addEventListener(HOST_COLOR_EVENT, envChanged);
    return () => {
      window.removeEventListener("conch-hosts-changed", changed);
      window.removeEventListener(HOST_ENV_EVENT, envChanged);
      window.removeEventListener(HOST_COLOR_EVENT, envChanged);
    };
  }, []);

  const envCounts = useMemo(() => {
    const counts = { prod: 0, staging: 0, dev: 0 };
    for (const h of hosts) {
      const env = getHostEnv(h.id);
      if (env === "prod" || env === "staging" || env === "dev") counts[env]++;
    }
    return counts;
  }, [hosts, envTick]);
  const hasAnyEnvTag = envCounts.prod + envCounts.staging + envCounts.dev > 0;

  useEffect(() => {
    if (!hasAnyEnvTag && envFilter !== "all") setEnvFilter("all");
  }, [hasAnyEnvTag, envFilter]);

  const isFiltering = !!query.trim() || envFilter !== "all";

  const groups = useMemo(() => {
    const q = query.trim().toLowerCase();
    const filtered = hosts.filter((h) => {
      if (envFilter !== "all" && getHostEnv(h.id) !== envFilter) return false;
      if (!q) return true;
      return (
        h.alias.toLowerCase().includes(q) ||
        h.host.toLowerCase().includes(q) ||
        h.username.toLowerCase().includes(q) ||
        (h.group_name || "").toLowerCase().includes(q)
      );
    });
    const m = new Map<string, Host[]>();
    for (const h of filtered) {
      const k = h.group_name || tr(en, "sidebar.defaultGroup");
      m.set(k, [...(m.get(k) ?? []), h]);
    }
    return [...m.entries()];
  }, [hosts, query, envFilter, envTick, en]);

  // 「测试」：结果以 toast 反馈；HOSTKEY_UNKNOWN 是"待确认指纹"，指向打开终端的确认流
  const testHost = async (h: Host) => {
    try {
      const r = await ipc.hostTest(h.id);
      if (r.ok) {
        push("success", tr(en, "app.connectionTestSucceeded", { alias: h.alias }));
      } else if (r.message.startsWith("HOSTKEY_UNKNOWN:")) {
        push("error", tr(en, "app.firstConnectionRequiresConfirmingHos"));
      } else {
        console.error(`连接测试失败（${h.alias}）：${r.message}`);
        useSessionStore.setState({ lastError: `连接测试失败（${h.alias}）：${r.message}` });
        push("error", `连接测试失败（${h.alias}）：${r.message}`);
      }
    } catch (e) {
      const msg = errMsg(e);
      console.error(`连接测试失败（${h.alias}）：`, e);
      useSessionStore.setState({ lastError: `连接测试失败（${h.alias}）：${msg}` });
      push("error", `连接测试失败（${h.alias}）：${msg}`);
    }
  };

  const copySshCommand = async (h: Host) => {
    const cmd = buildSshCommand(h);
    try {
      if (!navigator.clipboard?.writeText) throw new Error(tr(en, "app.clipboardUnavailable"));
      await navigator.clipboard.writeText(cmd);
      push("success", tr(en, "app.copied", { cmd }));
    } catch (e) {
      push("error", tr(en, "common.copyFailed", { error: errMsg(e) }));
    }
  };

  // 新增/编辑共用保存出口：成功 toast + 关闭表单 + 刷新；失败 toast 且表单保留待修正
  const saveHost = async (input: HostInput) => {
    try {
      const saved = await ipc.hostSave(input);
      if (pendingEnvRef.current !== undefined && saved?.id !== undefined)
        setHostEnv(saved.id, pendingEnvRef.current);
      if (pendingColorRef.current !== undefined && saved?.id !== undefined)
        setHostColor(saved.id, pendingColorRef.current);
      pendingEnvRef.current = undefined;
      pendingColorRef.current = undefined;
      push("success", input.id == null ? tr(en, "app.hostAdded") : tr(en, "app.hostSaved"));
      setCreating(false);
      setEditing(null);
      reload();
    } catch (e) {
      push("error", tr(en, "common.saveFailed", { error: errMsg(e) }));
    }
  };

  const removeHost = async (h: Host) => {
    setDeleting(null);
    try {
      await ipc.hostDelete(h.id);
      deleteHostColor(h.id);
      push("success", tr(en, "app.deleted", { alias: h.alias }));
      reload();
    } catch (e) {
      push("error", tr(en, "common.deleteFailed", { error: errMsg(e) }));
    }
  };

  // hover 动作按钮统一阻断双击冒泡，避免误触发条目的「双击连接」
  const noBubble = { onDoubleClick: (e: React.MouseEvent) => e.stopPropagation() };

  const openHostContextMenu = (e: React.MouseEvent, h: Host) => {
    e.preventDefault();
    e.stopPropagation();
    const menuW = 228;
    const menuH = onQuickSftpHost ? 248 : 216;
    const margin = 8;
    const vw = typeof window !== "undefined" ? window.innerWidth : 1024;
    const vh = typeof window !== "undefined" ? window.innerHeight : 768;
    setContextMenu({
      host: h,
      x: Math.max(margin, Math.min(e.clientX, vw - menuW - margin)),
      y: Math.max(margin, Math.min(e.clientY, vh - menuH - margin)),
    });
  };

  const envFilterItems: Array<{
    id: EnvFilter;
    label: string;
    dotClass?: string;
    activeClass: string;
    count?: number;
  }> = [
    { id: "all", label: tr(en, "common.all"), activeClass: "border-white/20 bg-white/[0.12] text-white" },
    {
      id: "prod",
      label: "PROD",
      dotClass: "bg-danger",
      activeClass: "border-danger/50 bg-danger/20 text-danger",
      count: envCounts.prod,
    },
    {
      id: "staging",
      label: "STG",
      dotClass: "bg-warn",
      activeClass: "border-warn/50 bg-warn/20 text-warn",
      count: envCounts.staging,
    },
    {
      id: "dev",
      label: "DEV",
      dotClass: "bg-neutral-400",
      activeClass: "border-white/25 bg-white/[0.1] text-neutral-100",
      count: envCounts.dev,
    },
  ];

  const ctxHost = contextMenu?.host ?? null;
  const ctxEnv = ctxHost ? getHostEnv(ctxHost.id) : "";
  const ctxEnvMeta = ctxEnv ? HOST_ENV_META[ctxEnv] : null;
  const ctxColor = ctxHost ? getHostColor(ctxHost.id) : "";
  const ctxColorMeta = ctxColor ? HOST_COLOR_META[ctxColor] : null;
  const menuBtnCls =
    "flex w-full items-center gap-2.5 rounded-lg px-2 py-1.5 text-left text-neutral-200 transition-colors hover:bg-white/[0.08] hover:text-white";

  return (
    <div className="flex shrink-0 bg-sidebar">
      <nav
        data-expanded={railExpanded ? "true" : "false"}
        className="activity-rail flex shrink-0 flex-col border-r border-edge/80 py-2.5"
        aria-label={tr(en, "app.primaryNavigation")}
      >
        <button
          className="rail-button"
          title={railExpanded ? undefined : t("nav.connections")}
          aria-label={t("nav.connections")}
          aria-pressed={selectedTool === "connections"}
          aria-expanded={showExplorer}
          disabled={navigationLocked}
          onClick={() => {
            if (!hideHostExplorer) {
              setExplorerOpen(selectedTool === "connections" && !libraryVisible ? !explorerOpen : true);
            }
            onLibraryVisible?.(false);
            onShowConnections?.();
          }}
        >
          <Server size={16} className="shrink-0" aria-hidden="true" />
          <span className="rail-label truncate">{t("shell.railHosts")}</span>
        </button>
        <button
          className="rail-button"
          title={railExpanded ? undefined : t("nav.terminal")}
          aria-label={t("nav.terminal")}
          aria-pressed={selectedTool === "terminal"}
          disabled={navigationLocked}
          onClick={() => {
            setExplorerOpen(false);
            onLibraryVisible?.(false);
            if (onShowTerminal) onShowTerminal();
            else if (!tabs.length) onCreateLocal();
          }}
        >
          <Terminal size={16} className="shrink-0" aria-hidden="true" />
          <span className="rail-label truncate">{t("shell.railTerminal")}</span>
        </button>
        {onOpenFtp && (
          <button
            className="rail-button"
            title={railExpanded ? undefined : tr(en, "app.filesTunnels")}
            aria-label={tr(en, "app.filesTunnels")}
            aria-pressed={selectedTool === "files"}
            disabled={navigationLocked}
            onClick={onOpenFtp}
          >
            <Folder size={16} className="shrink-0" aria-hidden="true" />
            <span className="rail-label truncate">{t("shell.railFiles")}</span>
          </button>
        )}
        <span aria-hidden="true" className="rail-separator" />
        {onOpenCompose && (
          <button
            className="rail-button"
            title={t("app.appsClustersComposeDockerK8s")}
            aria-label={t("nav.apps")}
            aria-pressed={selectedTool === "compose"}
            disabled={navigationLocked}
            onClick={onOpenCompose}
          >
            <Boxes size={16} className="shrink-0" aria-hidden="true" />
            <span className="rail-label truncate">{t("shell.railApps")}</span>
          </button>
        )}
        {onOpenDatabase && (
          <button
            className="rail-button"
            title={railExpanded ? undefined : t("nav.databaseTooltip")}
            aria-label={t("nav.database")}
            aria-pressed={selectedTool === "database"}
            disabled={navigationLocked}
            onClick={onOpenDatabase}
          >
            <Database size={16} className="shrink-0" aria-hidden="true" />
            <span className="rail-label truncate">{t("nav.database")}</span>
          </button>
        )}
        {onOpenInfra && (
          <button
            className="rail-button"
            title={railExpanded ? undefined : t("sidebar.infra")}
            aria-label={t("sidebar.infra")}
            aria-pressed={selectedTool === "infra"}
            disabled={navigationLocked}
            onClick={onOpenInfra}
          >
            <Layers size={16} className="shrink-0" aria-hidden="true" />
            <span className="rail-label truncate">{t("sidebar.infra")}</span>
          </button>
        )}
        <span aria-hidden="true" className="rail-separator" />
        {onOpenServices && (
          <button
            className="rail-button"
            title={railExpanded ? undefined : t("aiops.tabService")}
            aria-label={t("aiops.tabService")}
            aria-pressed={selectedTool === "services"}
            disabled={navigationLocked}
            onClick={onOpenServices}
          >
            <Network size={16} className="shrink-0" aria-hidden="true" />
            <span className="rail-label truncate">{t("aiops.tabService")}</span>
          </button>
        )}
        {onOpenAiOps && (
          <button
            className="rail-button"
            title={t("aiops.railTooltip")}
            aria-label={t("aiops.railTitle")}
            aria-pressed={selectedTool === "aiops"}
            disabled={navigationLocked}
            onClick={onOpenAiOps}
          >
            <Sparkles size={16} className="shrink-0" aria-hidden="true" />
            <span className="rail-label truncate">{t("aiops.railTitle")}</span>
          </button>
        )}
        {onOpenBatch && (
          <button
            className="rail-button"
            title={railExpanded ? undefined : t("nav.batch")}
            aria-label={t("nav.batch")}
            aria-pressed={selectedTool === "batch"}
            disabled={navigationLocked}
            onClick={onOpenBatch}
          >
            <ScanLine size={16} className="shrink-0" aria-hidden="true" />
            <span className="rail-label truncate">{t("shell.railBatch")}</span>
          </button>
        )}
        {onOpenScheduler && (
          <button
            className="rail-button relative"
            title={railExpanded ? undefined : t("nav.scheduler")}
            aria-label={t("nav.scheduler")}
            aria-pressed={selectedTool === "scheduler"}
            disabled={navigationLocked}
            onClick={onOpenScheduler}
          >
            <Clock size={16} className="shrink-0" aria-hidden="true" />
            <span className="rail-label truncate">{t("shell.railScheduler")}</span>
            {schedulerHasAnomaly && <span className="rail-badge-dot bg-warn" aria-hidden="true" />}
          </button>
        )}
        {onOpenRemoteAssist && <span aria-hidden="true" className="rail-separator" />}
        {onOpenRemoteAssist && (
          <button
            className="rail-button relative"
            title={railExpanded ? undefined : tr(en, "assist.railTitle")}
            aria-label={tr(en, "assist.railTitle")}
            aria-pressed={selectedTool === "assist"}
            disabled={navigationLocked}
            onClick={onOpenRemoteAssist}
          >
            <Cable size={16} className="shrink-0" aria-hidden="true" />
            <span className="rail-label truncate">{t("shell.railAssist")}</span>
            {remoteAssistState === "connected" ? (
              <span className="rail-badge-dot bg-ok" aria-hidden="true" />
            ) : remoteAssistState === "waiting" ? (
              <span className="rail-badge-dot bg-warn" aria-hidden="true" />
            ) : remoteAssistState === "error" ? (
              <span className="rail-badge-dot bg-danger" aria-hidden="true" />
            ) : null}
          </button>
        )}

        <div className="rail-footer mt-auto flex flex-col gap-1 border-t border-edge/70 pt-2">
          <button
            className="rail-button"
            title={railExpanded ? undefined : t("nav.settings")}
            aria-label={t("nav.settings")}
            aria-pressed={selectedTool === "settings"}
            disabled={navigationLocked && selectedTool !== "settings"}
            onClick={onOpenSettings}
          >
            <Settings size={16} className="shrink-0" aria-hidden="true" />
            <span className="rail-label truncate">{t("shell.railSettings")}</span>
          </button>
          <button
            type="button"
            className="rail-collapse-btn"
            aria-expanded={railExpanded}
            aria-label={railExpanded ? t("shell.railCollapse") : t("shell.railExpand")}
            title={railExpanded ? undefined : t("shell.railExpand")}
            onClick={() => writeUiPrefs({ railExpanded: !railExpanded })}
          >
            {railExpanded ? (
              <PanelLeftClose size={15} className="shrink-0" aria-hidden="true" />
            ) : (
              <PanelLeftOpen size={15} className="shrink-0" aria-hidden="true" />
            )}
            <span className="rail-label truncate">{t("shell.railCollapse")}</span>
          </button>
        </div>
      </nav>

      <aside
        hidden={!showExplorer}
        style={{ "--host-explorer-width": `${explorerWidth}px` } as React.CSSProperties}
        className={`host-explorer relative min-h-0 shrink-0 flex-col border-r border-edge/70 ${libraryVisible ? "library-explorer" : ""} ${showExplorer ? "flex" : "hidden"}`}
        aria-label={libraryVisible ? tr(en, "app.commandLibrary2") : tr(en, "app.hostConnections")}
      >
        <div className="flex h-11 shrink-0 items-center justify-between gap-2 px-3">
          <div
            className="inline-flex items-center gap-1"
            role="tablist"
            aria-label={tr(en, "app.sidebarSections")}
          >
            <button
              role="tab"
              aria-selected={!libraryVisible}
              className="sidebar-tab rounded-md px-2.5 py-1 text-xs transition-colors"
              onClick={() => onLibraryVisible?.(false)}
            >
              {t("sidebar.connections")}
            </button>
            <button
              role="tab"
              aria-selected={libraryVisible}
              className="sidebar-tab rounded-md px-2.5 py-1 text-xs transition-colors"
              onClick={() => onLibraryVisible?.(true)}
            >
              {t("sidebar.library")}
            </button>
          </div>
          {!libraryVisible && (
            <button
              className="flex h-6 w-6 shrink-0 items-center justify-center rounded-md text-weak transition-colors hover:bg-raised hover:text-neutral-100"
              title={t("sidebar.addHost")}
              aria-label={t("sidebar.addHost")}
              onClick={() => setCreating(true)}
            >
              <Plus size={15} />
            </button>
          )}
        </div>

        {!libraryVisible && (
          <div
            role="separator"
            aria-orientation="vertical"
            aria-label={t("shell.resizeSidebar")}
            title={t("shell.resizeSidebar")}
            data-dragging={resizing ? "true" : undefined}
            className="host-explorer-resizer"
            onPointerDown={startResize}
            onDoubleClick={() => {
              setExplorerWidth(248);
              localStorage.setItem("conch.sidebar.width", "248");
            }}
          />
        )}
        <div
          ref={libraryTargetRef}
          hidden={!libraryVisible}
          data-empty-label={t("hosts.libraryEmptyOpenTerminal")}
          className="library-content min-h-0 flex-1"
        />

        <div hidden={libraryVisible} className="flex min-h-0 flex-1 flex-col">
          {/* Search Input */}
          <div className="relative mx-2.5 mb-2">
            <Search
              size={13}
              className="pointer-events-none absolute left-2.5 top-2 text-weak"
              aria-hidden="true"
            />
            <input
              aria-label={tr(en, "app.searchHosts")}
              placeholder={t("sidebar.searchHost")}
              value={query}
              onChange={(e) => setQuery(e.target.value)}
              className="w-full rounded-lg border border-transparent bg-white/[0.04] py-1.5 pl-8 pr-7 text-xs text-neutral-100 placeholder:text-weak focus:border-edge focus:bg-bg"
            />
            {query && (
              <button
                type="button"
                aria-label={tr(en, "common.clearSearch")}
                onClick={() => setQuery("")}
                className="absolute right-1.5 top-1/2 flex h-4 w-4 -translate-y-1/2 items-center justify-center rounded text-weak hover:bg-white/[0.08] hover:text-neutral-200"
              >
                <X size={11} aria-hidden="true" />
              </button>
            )}
          </div>

          {/* Environment Filter Pills (only shown when >= 1 host has an env tag) */}
          {hasAnyEnvTag && (
            <div
              role="group"
              aria-label={tr(en, "app.filterByEnvironment")}
              className="app-tab-strip mx-2.5 mb-2 flex items-center gap-1 overflow-x-auto"
            >
              {envFilterItems.map((item) => {
                const active = envFilter === item.id;
                const empty = item.count === 0;
                return (
                  <button
                    key={item.id}
                    type="button"
                    aria-pressed={active}
                    onClick={() => setEnvFilter(item.id)}
                    className={`inline-flex shrink-0 items-center gap-1 rounded-md border px-1.5 py-0.5 font-mono text-[10px] font-medium leading-4 transition-colors ${
                      active
                        ? item.activeClass
                        : empty
                          ? "border-transparent bg-white/[0.02] text-weak/55 hover:bg-white/[0.05] hover:text-weak"
                          : "border-white/[0.06] bg-white/[0.03] text-weak hover:border-white/[0.12] hover:bg-white/[0.06] hover:text-neutral-200"
                    }`}
                  >
                    {item.dotClass && (
                      <span
                        aria-hidden="true"
                        className={`h-1.5 w-1.5 shrink-0 rounded-full ${item.dotClass} ${empty && !active ? "opacity-45" : ""}`}
                      />
                    )}
                    <span>{item.label}</span>
                  </button>
                );
              })}
            </div>
          )}

          {/* Local Terminal Launcher */}
          <div ref={profileMenuRef} className="relative mx-2 mb-2 flex items-center gap-0.5">
            <button
              aria-label={t("sidebar.localTerminal")}
              onClick={(e) => {
                if (e.detail <= 1) onCreateLocal();
              }}
              className="flex min-w-0 flex-1 items-center justify-between rounded-lg px-2.5 py-1.5 text-left text-xs text-neutral-200 transition-colors hover:bg-white/[0.05]"
            >
              <span className="flex items-center gap-2">
                <Terminal size={14} className="text-weak" />
                {t("sidebar.localTerminal")}
              </span>
              <span aria-hidden="true" className="font-mono text-[10px] text-weak">
                shell
              </span>
            </button>
            <button
              type="button"
              aria-label={tr(en, "app.selectLocalShellProfile")}
              aria-haspopup="menu"
              aria-expanded={profileMenuOpen}
              title={tr(en, "app.chooseShellProfileZshBash")}
              onClick={() => setProfileMenuOpen((v) => !v)}
              className="flex h-7 w-6 shrink-0 items-center justify-center rounded-lg text-weak transition-colors hover:bg-white/[0.06] hover:text-neutral-100"
            >
              <ChevronDown size={12} aria-hidden="true" />
            </button>
            {profileMenuOpen && (
              <div
                role="menu"
                aria-label={tr(en, "app.localShellProfiles")}
                className="conch-glass-modal absolute left-0 right-0 top-[calc(100%+4px)] z-50 rounded-xl p-1 text-xs"
              >
                {profilesLoading && !shellProfiles ? (
                  <p className="px-2 py-1.5 text-[11px] text-weak">{tr(en, "app.detectingShells")}</p>
                ) : (shellProfiles?.filter((p) => p.available).length ?? 0) === 0 ? (
                  <button
                    type="button"
                    role="menuitem"
                    onClick={() => {
                      setProfileMenuOpen(false);
                      onCreateLocal();
                    }}
                    className="flex w-full items-center justify-between rounded-lg px-2 py-1.5 text-left text-neutral-200 hover:bg-white/[0.08]"
                  >
                    <span>{tr(en, "app.defaultShell")}</span>
                  </button>
                ) : (
                  shellProfiles!
                    .filter((p) => p.available)
                    .map((profile) => (
                      <button
                        key={profile.id}
                        type="button"
                        role="menuitem"
                        onClick={() => {
                          setProfileMenuOpen(false);
                          if (onCreateLocalProfile) onCreateLocalProfile(profile);
                          else void useSessionStore.getState().openLocalTab(false, profile);
                        }}
                        className="flex w-full items-center justify-between gap-2 rounded-lg px-2 py-1.5 text-left text-neutral-200 hover:bg-white/[0.08]"
                      >
                        <span className="truncate font-medium">{profile.name}</span>
                        <span className="shrink-0 font-mono text-[10px] text-weak">{profile.kind}</span>
                      </button>
                    ))
                )}
              </div>
            )}
          </div>

          {/* Saved Hosts List */}
          <nav
            className="min-h-0 flex-1 overflow-y-auto px-2 pb-3"
            aria-label={tr(en, "app.savedHosts")}
            onScroll={() => {
              if (contextMenu) setContextMenu(null);
            }}
          >
            {groups.map(([g, list]) => (
              <div key={g} className="mb-3">
                <div className="group/grp mb-0.5 flex items-center gap-1">
                  <button
                    className="flex min-w-0 flex-1 items-center gap-1.5 px-1.5 py-1 text-left text-[11px] font-medium text-weak hover:text-neutral-200"
                    aria-expanded={!collapsed[g] || isFiltering}
                    onClick={() => setCollapsed((c) => ({ ...c, [g]: !c[g] }))}
                  >
                    {collapsed[g] && !isFiltering ? (
                      <ChevronRight size={11} className="shrink-0" />
                    ) : (
                      <ChevronDown size={11} className="shrink-0" />
                    )}
                    <span className="truncate">{g}</span>
                    <span className="ml-auto shrink-0 font-mono text-[10px] tabular-nums opacity-60">
                      {list.length}
                    </span>
                  </button>
                  <button
                    type="button"
                    title={`${t("aiops.diagnoseGroup")} · ${g}`}
                    aria-label={`${t("aiops.diagnoseGroup")} ${g}`}
                    onClick={(e) => {
                      e.stopPropagation();
                      openAiOpsWorkbench({ group: g, autoRun: true });
                    }}
                    className="shrink-0 rounded p-1 text-weak opacity-0 transition-opacity hover:bg-white/[0.08] hover:text-neutral-100 group-hover/grp:opacity-100 focus:opacity-100"
                  >
                    <Sparkles size={11} aria-hidden="true" />
                  </button>
                </div>
                <div className="space-y-0.5">
                  {(!collapsed[g] || isFiltering) &&
                    list.map((h) => {
                      const openTabs = tabs.filter((t) => t.hostId === h.id);
                      const connected = openTabs.some((t) => t.status === "open");
                      const selected = openTabs.some((t) => t.id === activeId);
                      const env = getHostEnv(h.id);
                      const envMeta = env ? HOST_ENV_META[env] : null;
                      const color = getHostColor(h.id);
                      const colorMeta = color ? HOST_COLOR_META[color] : null;
                      const accentBar = colorMeta?.barClass ?? envMeta?.barClass;
                      const menuOpen = contextMenu?.host.id === h.id;
                      return (
                        <div
                          key={h.id}
                          className={`host-row group relative flex items-center gap-0.5 overflow-hidden rounded-lg hover:bg-white/[0.04] ${menuOpen ? "bg-white/[0.06] ring-1 ring-white/[0.12]" : ""}`}
                          data-active={selected}
                          onDoubleClick={() => onOpenHost(h)}
                          onContextMenu={(e) => openHostContextMenu(e, h)}
                        >
                          {accentBar && (
                            <span
                              aria-hidden="true"
                              className={`pointer-events-none absolute bottom-1.5 left-0 top-1.5 w-[2.5px] rounded-r-full ${accentBar}`}
                            />
                          )}
                          <button
                            className="flex min-w-0 flex-1 items-center gap-2 rounded-lg px-2.5 py-1.5 text-left"
                            title={`${h.username}@${h.host}:${h.port} · ${tr(en, "app.doubleClickToConnect")}`}
                            onClick={() => {
                              const openTab = openTabs.find((t) => t.status === "open");
                              if (openTab) useSessionStore.getState().setActive(openTab.id);
                            }}
                            onKeyDown={(e) => {
                              if (e.key === "Enter") {
                                e.preventDefault();
                                onOpenHost(h);
                              }
                            }}
                          >
                            <span
                              aria-hidden="true"
                              className={`h-1.5 w-1.5 shrink-0 rounded-full ${connected ? "bg-ok" : openTabs.length ? "bg-warn" : "bg-transparent"}`}
                            />
                            <span className="min-w-0 flex-1">
                              <span className="flex items-center gap-1.5 text-xs text-neutral-100">
                                <span className="truncate font-medium">{h.alias}</span>
                                <span className="ml-auto flex shrink-0 items-center gap-1">
                                  {envMeta && (
                                    <span
                                      className={`shrink-0 font-mono text-[9.5px] font-medium tracking-wide ${env === "prod" ? "text-danger/90" : "text-weak"}`}
                                      title={envMeta.title}
                                    >
                                      {envMeta.label}
                                    </span>
                                  )}
                                </span>
                              </span>
                              <span className="block truncate font-mono text-[10px] text-weak">
                                {h.username}@{h.host}
                              </span>
                            </span>
                          </button>
                          <div className="hidden shrink-0 items-center gap-0.5 pr-1 group-hover:flex group-focus-within:flex">
                            <button
                              className="rounded p-1 text-neutral-200 hover:bg-white/[0.1] hover:text-white"
                              {...noBubble}
                              title={`${t("shell.connect")} · Enter`}
                              aria-label={t("shell.connectHost", { alias: h.alias })}
                              onClick={() => onOpenHost(h)}
                            >
                              <Play size={11} aria-hidden="true" />
                            </button>
                            <button
                              className="rounded p-1 text-weak hover:bg-white/[0.1] hover:text-white"
                              {...noBubble}
                              title={tr(en, "common.edit")}
                              aria-label={tr(en, "common.edit")}
                              onClick={() => setEditing(h)}
                            >
                              <Pencil size={11} />
                            </button>
                            <button
                              className="rounded p-1 text-weak hover:bg-white/[0.1] hover:text-white"
                              {...noBubble}
                              title={tr(en, "app.testConnection")}
                              aria-label={tr(en, "app.testConnection")}
                              onClick={() => void testHost(h)}
                            >
                              <Zap size={11} />
                            </button>
                            <button
                              className="rounded p-1 text-weak hover:bg-danger/15 hover:text-danger"
                              {...noBubble}
                              title={tr(en, "common.delete")}
                              aria-label={tr(en, "common.delete")}
                              onClick={() => setDeleting(h)}
                            >
                              <Trash2 size={11} />
                            </button>
                          </div>
                        </div>
                      );
                    })}
                </div>
              </div>
            ))}
            {groups.length === 0 && (
              <div className="px-3 py-6 text-center text-xs leading-6 text-weak">
                <p>{isFiltering ? tr(en, "app.noMatchingHosts") : tr(en, "app.noHostsYetClickAbove")}</p>
                {envFilter !== "all" && (
                  <button
                    type="button"
                    onClick={() => setEnvFilter("all")}
                    className="mt-1.5 rounded-md border border-white/[0.1] bg-white/[0.04] px-2 py-0.5 text-[11px] text-neutral-300 transition-colors hover:bg-white/[0.08] hover:text-white"
                  >
                    {tr(en, "app.showAllEnvironments")}
                  </button>
                )}
              </div>
            )}
          </nav>
        </div>
      </aside>

      {/* Host Right-Click Context Menu */}
      {contextMenu &&
        ctxHost &&
        createPortal(
          <div
            ref={contextMenuRef}
            role="menu"
            aria-label={tr(en, "app.hostActionsFor", { alias: ctxHost.alias })}
            style={{ left: contextMenu.x, top: contextMenu.y }}
            className="conch-glass-modal fixed z-[80] w-[228px] overflow-hidden rounded-xl p-1.5 text-xs"
            onContextMenu={(e) => e.preventDefault()}
          >
            <div className="mb-1 flex items-center gap-2 border-b border-white/[0.06] px-2 pb-1.5 pt-1">
              <span
                aria-hidden="true"
                className={`h-2 w-2 shrink-0 rounded-full ${ctxColorMeta?.swatchClass ?? ctxEnvMeta?.barClass ?? "bg-neutral-500"}`}
              />
              <div className="min-w-0 flex-1">
                <div className="flex items-center gap-1.5">
                  <span className="truncate font-medium text-neutral-100">{ctxHost.alias}</span>
                  {ctxEnvMeta && (
                    <span
                      className={`shrink-0 rounded px-1 py-0.5 font-mono text-[8.5px] font-medium leading-3.5 ${ctxEnvMeta.badgeClass}`}
                    >
                      {ctxEnvMeta.label}
                    </span>
                  )}
                </div>
                <div className="truncate font-mono text-[10px] text-weak">
                  {ctxHost.username}@{ctxHost.host}:{ctxHost.port}
                </div>
              </div>
            </div>
            <button
              type="button"
              role="menuitem"
              onClick={() => {
                setContextMenu(null);
                onOpenHost(ctxHost);
              }}
              className="flex w-full items-center gap-2.5 rounded-lg px-2 py-1.5 text-left text-neutral-100 transition-colors hover:bg-white/[0.08]"
            >
              <Terminal size={13} className="shrink-0 text-ok" aria-hidden="true" />
              <span>{tr(en, "app.connectSshTerminal")}</span>
            </button>
            {onQuickSftpHost && (
              <button
                type="button"
                role="menuitem"
                onClick={() => {
                  setContextMenu(null);
                  onQuickSftpHost(ctxHost);
                }}
                className={menuBtnCls}
              >
                <FolderOpen size={13} className="shrink-0 text-neutral-300" aria-hidden="true" />
                <span>{tr(en, "app.openSftpFiles")}</span>
              </button>
            )}
            <button
              type="button"
              role="menuitem"
              onClick={() => {
                setContextMenu(null);
                openAiOpsWorkbench({
                  tab: "triage",
                  hostIds: [ctxHost.id],
                  env: ctxHost.env || undefined,
                  autoRun: true,
                });
              }}
              className={menuBtnCls}
            >
              <Sparkles size={13} className="shrink-0 text-neutral-300" aria-hidden="true" />
              <span>{t("aiops.diagnoseHost")}</span>
            </button>
            <button
              type="button"
              role="menuitem"
              onClick={() => {
                setContextMenu(null);
                void testHost(ctxHost);
              }}
              className={menuBtnCls}
            >
              <Zap size={13} className="shrink-0 text-warn" aria-hidden="true" />
              <span>{tr(en, "settings.testConnection")}</span>
            </button>
            <button
              type="button"
              role="menuitem"
              onClick={() => {
                setContextMenu(null);
                void copySshCommand(ctxHost);
              }}
              className={menuBtnCls}
            >
              <Copy size={13} className="shrink-0 text-neutral-400" aria-hidden="true" />
              <span className="truncate">{tr(en, "app.copySshUserHost")}</span>
            </button>
            <div className="my-1 border-t border-white/[0.06]" role="separator" />
            <button
              type="button"
              role="menuitem"
              onClick={() => {
                setContextMenu(null);
                setEditing(ctxHost);
              }}
              className={menuBtnCls}
            >
              <Pencil size={13} className="shrink-0 text-neutral-400" aria-hidden="true" />
              <span>{tr(en, "app.editHost")}</span>
            </button>
            <button
              type="button"
              role="menuitem"
              onClick={() => {
                setContextMenu(null);
                setDeleting(ctxHost);
              }}
              className="flex w-full items-center gap-2.5 rounded-lg px-2 py-1.5 text-left text-danger transition-colors hover:bg-danger/15"
            >
              <Trash2 size={13} className="shrink-0" aria-hidden="true" />
              <span>{tr(en, "app.deleteHost")}</span>
            </button>
          </div>,
          document.body,
        )}

      {(creating || editing) && (
        <HostForm
          host={editing ?? undefined}
          onCancel={() => {
            pendingEnvRef.current = undefined;
            pendingColorRef.current = undefined;
            setCreating(false);
            setEditing(null);
          }}
          onEnvSelect={(env) => {
            pendingEnvRef.current = env;
          }}
          onColorSelect={(color) => {
            pendingColorRef.current = color;
          }}
          onSubmit={(input) => saveHost(input)}
        />
      )}
      {deleting && (
        <ConfirmDialog
          title={tr(en, "app.deleteConnection")}
          message={tr(en, "app.deleteThisActionCannotBe", { alias: deleting.alias })}
          confirmLabel={tr(en, "common.delete2")}
          cancelLabel={tr(en, "common.cancel")}
          onConfirm={() => void removeHost(deleting)}
          onCancel={() => setDeleting(null)}
        />
      )}
    </div>
  );
}
