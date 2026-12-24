import { ActionMenu } from "./ui/ActionMenu";
import {
  Activity,
  ChevronDown,
  FileText,
  FolderInput,
  FolderOpen,
  KeyRound,
  LayoutGrid,
  List,
  Pencil,
  Plus,
  Search,
  Star,
  Tag,
  Terminal,
  TerminalSquare,
  Trash2,
  X,
  Zap,
} from "lucide-react";
import { useEffect, useMemo, useRef, useState } from "react";
import { errMsg } from "../lib/error";
import {
  deleteHostMeta,
  formatRelativeTime,
  getFavoriteHostIds,
  getHostLatencyMap,
  getHostRecentMap,
  HOST_META_EVENT,
  markHostConnected,
  setHostLatency,
  setHostsFavorite,
  toggleHostFavorite,
} from "../lib/hostMeta";
import { deleteHostColor, HOST_COLOR_EVENT, setHostColor, type HostColorTag } from "../lib/hostTags";
import { tr, useI18nStore } from "../lib/i18n";
import { ipc } from "../lib/ipc";
import { hostSetEnv } from "../lib/mcpV2Ipc";
import { shellParityIpc } from "../lib/shellParityIpc";
import { CredentialsLibraryModal } from "./CredentialsLibraryModal";
import { NotesModal } from "./NotesPanel";
import {
  getHostEnv,
  HOST_ENV_EVENT,
  HOST_ENV_META,
  setHostEnv,
  syncHostEnvs,
  type HostEnv,
} from "../lib/pasteGuard";
import type { Host, HostInput, LocalShellProfile } from "../lib/types";
import { useSessionStore } from "../stores/sessions";
import { useToastStore } from "../stores/toast";
import { ConchLogo } from "./ConchLogo";
import { ConfirmDialog } from "./ConfirmDialog";
import { HostForm } from "./HostForm";

type Scope = "all" | "favorites" | "recent" | "online";
type ViewMode = "grid" | "list";
type NonEmptyEnv = Exclude<HostEnv, "">;

const VIEW_STORAGE_KEY = "conch.hosts.view2";

const ENV_TITLE_KEY: Record<NonEmptyEnv, string> = {
  prod: "hosts.envProd",
  staging: "hosts.envStaging",
  dev: "hosts.envDev",
};

const ENV_SHORT_KEY: Record<NonEmptyEnv, string> = {
  prod: "hosts.envProdShort",
  staging: "hosts.envStagingShort",
  dev: "hosts.envDevShort",
};

const ENV_BAR_CLASS: Record<NonEmptyEnv, string> = {
  prod: "bg-danger/85",
  staging: "bg-warn/85",
  dev: "bg-neutral-500/80",
};

const ENV_TEXT_CLASS: Record<NonEmptyEnv, string> = {
  prod: "text-danger/90",
  staging: "text-warn/90",
  dev: "text-weak",
};

const ENV_DOT_CLASS: Record<NonEmptyEnv, string> = {
  prod: "bg-danger",
  staging: "bg-warn",
  dev: "bg-neutral-400",
};

const ENV_CHIPS: NonEmptyEnv[] = ["prod", "staging", "dev"];

function readInitialViewMode(): ViewMode {
  try {
    return localStorage.getItem(VIEW_STORAGE_KEY) === "list" ? "list" : "grid";
  } catch {
    return "grid";
  }
}

function hostToInput(h: Host, override?: Partial<HostInput>): HostInput {
  return {
    id: h.id,
    alias: h.alias,
    host: h.host,
    port: h.port,
    username: h.username,
    auth_type: h.auth_type,
    jump_host_id: h.jump_host_id ?? null,
    group_name: h.group_name,
    key_path: h.key_path,
    password: null,
    passphrase: null,
    keepalive_enabled: h.keepalive_enabled,
    keepalive_interval_secs: h.keepalive_interval_secs,
    keepalive_max: h.keepalive_max,
    connect_timeout_secs: h.connect_timeout_secs,
    auth_timeout_secs: h.auth_timeout_secs,
    env: h.env,
    forward_agent: h.forward_agent,
    proxy_type: h.proxy_type,
    proxy_host: h.proxy_host,
    proxy_port: h.proxy_port,
    proxy_command: h.proxy_command,
    proxy_username: h.proxy_username,
    auto_record: h.auto_record,
    legacy_crypto: h.legacy_crypto,
    mosh_mode: h.mosh_mode,
    bastion_single_pty: h.bastion_single_pty,
    certificate_path: h.certificate_path,
    forward_x11: h.forward_x11,
    file_transfer_mode: h.file_transfer_mode,
    encoding: h.encoding,
    backspace_sequence: h.backspace_sequence,
    disable_monitoring: h.disable_monitoring,
    local_cmd_pre_connect: h.local_cmd_pre_connect,
    local_cmd_post_connect: h.local_cmd_post_connect,
    local_cmd_pre_disconnect: h.local_cmd_pre_disconnect,
    session_log_mode: h.session_log_mode,
    session_log_dir: h.session_log_dir,
    session_log_auto_filename: h.session_log_auto_filename,
    jump_host_ids: h.jump_host_ids,
    credential_id: h.credential_id,
    protocol: h.protocol,
    telnet_line_ending: h.telnet_line_ending,
    serial_config: h.serial_config,
    rdp_options: h.rdp_options,
    vnc_options: h.vnc_options,
    expect_rules: h.expect_rules,
    ...override,
  };
}

function hostAddress(h: Host) {
  if (h.protocol === "serial") return h.host;
  if (h.protocol === "telnet") return `${h.host}${h.port !== 23 ? `:${h.port}` : ""}`;
  if (h.protocol === "vnc") return `${h.host}${h.port !== 5900 ? `:${h.port}` : ""}`;
  if (h.protocol === "rdp")
    return `${h.username ? `${h.username}@` : ""}${h.host}${h.port !== 3389 ? `:${h.port}` : ""}`;
  return `${h.username}@${h.host}${h.port !== 22 ? `:${h.port}` : ""}`;
}

export function HostManager({
  hosts,
  onHostsChange,
  onOpenHost,
  onQuickSftpHost,
  onOpenLocal,
  onOpenLocalProfile,
  onQuickConnect,
  onImportSsh,
  onAddCluster,
  onConfigModel,
}: {
  hosts: Host[];
  onHostsChange: (hosts: Host[]) => void;
  onOpenHost: (host: Host) => void;
  onQuickSftpHost: (host: Host) => void;
  onOpenLocal: () => void;
  onOpenLocalProfile: (profile: LocalShellProfile) => void;
  onQuickConnect: () => void;
  onImportSsh: () => void;
  onAddCluster: () => void;
  onConfigModel: () => void;
}) {
  const t = useI18nStore((s) => s.t);
  const en = useI18nStore((s) => s.locale) === "en";
  const tabs = useSessionStore((s) => s.tabs);
  const toast = useToastStore((s) => s.push);

  const [scope, setScope] = useState<Scope>("all");
  const [envFilter, setEnvFilter] = useState<HostEnv>("");
  const [query, setQuery] = useState("");
  const [viewMode, setViewMode] = useState<ViewMode>(readInitialViewMode);
  const [collapsedGroups, setCollapsedGroups] = useState<Set<string>>(() => new Set());
  const [focusedId, setFocusedId] = useState<number | null>(null);
  const [selectedIds, setSelectedIds] = useState<Set<number>>(() => new Set());
  const [creating, setCreating] = useState(false);
  const [editing, setEditing] = useState<Host | null>(null);
  const [credentialsOpen, setCredentialsOpen] = useState(false);
  const [notesOpen, setNotesOpen] = useState(false);
  const [pingingId, setPingingId] = useState<number | null>(null);
  const [deleting, setDeleting] = useState<Host | null>(null);
  const [batchDeleting, setBatchDeleting] = useState(false);
  const [moveOpen, setMoveOpen] = useState(false);
  const [moveGroupName, setMoveGroupName] = useState("");
  const [envMenuOpen, setEnvMenuOpen] = useState(false);
  const [metaTick, setMetaTick] = useState(0);
  const [profileMenuOpen, setProfileMenuOpen] = useState(false);
  const [shellProfiles, setShellProfiles] = useState<LocalShellProfile[] | null>(null);
  const profileMenuRef = useRef<HTMLDivElement>(null);
  const listRef = useRef<HTMLDivElement>(null);
  const pendingEnvRef = useRef<HostEnv | undefined>(undefined);
  const pendingColorRef = useRef<HostColorTag | undefined>(undefined);

  const changeViewMode = (mode: ViewMode) => {
    setViewMode(mode);
    try {
      localStorage.setItem(VIEW_STORAGE_KEY, mode);
    } catch {
      /* ignore storage errors */
    }
  };

  useEffect(() => {
    const sync = () => setMetaTick((n) => n + 1);
    window.addEventListener(HOST_META_EVENT, sync);
    window.addEventListener(HOST_ENV_EVENT, sync);
    window.addEventListener(HOST_COLOR_EVENT, sync);
    return () => {
      window.removeEventListener(HOST_META_EVENT, sync);
      window.removeEventListener(HOST_ENV_EVENT, sync);
      window.removeEventListener(HOST_COLOR_EVENT, sync);
    };
  }, []);

  useEffect(() => {
    if (!profileMenuOpen) return;
    if (!shellProfiles) {
      void ipc
        .localShellProfiles()
        .then((list) => setShellProfiles(Array.isArray(list) ? list : []))
        .catch(() => setShellProfiles([]));
    }
    const onPointer = (e: PointerEvent) => {
      if (!profileMenuRef.current?.contains(e.target as Node)) setProfileMenuOpen(false);
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") setProfileMenuOpen(false);
    };
    document.addEventListener("pointerdown", onPointer, true);
    document.addEventListener("keydown", onKey);
    return () => {
      document.removeEventListener("pointerdown", onPointer, true);
      document.removeEventListener("keydown", onKey);
    };
  }, [profileMenuOpen, shellProfiles]);

  // Prune selection when hosts change
  useEffect(() => {
    const valid = new Set(hosts.map((h) => h.id));
    setSelectedIds((prev) => {
      let changed = false;
      const next = new Set<number>();
      for (const id of prev) {
        if (valid.has(id)) next.add(id);
        else changed = true;
      }
      return changed ? next : prev;
    });
  }, [hosts]);

  const connectedHostIds = useMemo(() => {
    const set = new Set<number>();
    for (const tab of tabs) {
      if (tab.kind === "ssh" && tab.status === "open" && typeof tab.hostId === "number") {
        set.add(tab.hostId);
      }
    }
    return set;
  }, [tabs]);

  useEffect(() => {
    for (const id of connectedHostIds) {
      markHostConnected(id);
    }
  }, [connectedHostIds]);

  const favorites = useMemo(() => {
    void metaTick;
    return getFavoriteHostIds();
  }, [metaTick]);
  const recentMap = useMemo(() => {
    void metaTick;
    return getHostRecentMap();
  }, [metaTick]);
  const latencyMap = useMemo(() => {
    void metaTick;
    return getHostLatencyMap();
  }, [metaTick]);

  const defaultGroup = t("sidebar.defaultGroup");

  const filteredHosts = useMemo(() => {
    void metaTick;
    const q = query.trim().toLowerCase();
    const list = hosts.filter((h) => {
      if (scope === "favorites" && !favorites.has(h.id)) return false;
      if (scope === "recent" && !recentMap[String(h.id)]) return false;
      if (scope === "online" && !connectedHostIds.has(h.id)) return false;
      const env = getHostEnv(h.id);
      if (envFilter && env !== envFilter) return false;
      if (q) {
        const hay = `${h.alias} ${h.host} ${h.username} ${h.group_name} ${env}`.toLowerCase();
        if (!hay.includes(q)) return false;
      }
      return true;
    });
    const sorted = [...list];
    if (scope === "recent") {
      sorted.sort((a, b) => (recentMap[String(b.id)] ?? 0) - (recentMap[String(a.id)] ?? 0));
    } else {
      sorted.sort((a, b) => a.sort_order - b.sort_order);
    }
    return sorted;
  }, [hosts, scope, envFilter, query, favorites, recentMap, connectedHostIds, metaTick]);

  /** Group hosts by business group, preserving saved order with default group last. */
  const groups = useMemo(() => {
    const buckets = new Map<
      string,
      { name: string; isDefault: boolean; order: number; latest: number; hosts: Host[] }
    >();
    for (const h of filteredHosts) {
      const trimmed = h.group_name?.trim() || "";
      const isDefault = trimmed.length === 0;
      const name = isDefault ? defaultGroup : trimmed;
      const ts = recentMap[String(h.id)] ?? 0;
      const entry = buckets.get(name);
      if (entry) {
        entry.hosts.push(h);
        if (h.sort_order < entry.order) entry.order = h.sort_order;
        if (ts > entry.latest) entry.latest = ts;
      } else {
        buckets.set(name, { name, isDefault, order: h.sort_order, latest: ts, hosts: [h] });
      }
    }
    const result = [...buckets.values()];
    if (scope === "recent") {
      result.sort((a, b) => b.latest - a.latest || a.name.localeCompare(b.name));
    } else {
      result.sort((a, b) => {
        if (a.isDefault !== b.isDefault) return a.isDefault ? 1 : -1;
        return a.order - b.order || a.name.localeCompare(b.name);
      });
    }
    return result;
  }, [filteredHosts, defaultGroup, recentMap, scope]);

  const orderedHosts = useMemo(
    () => groups.flatMap((g) => (collapsedGroups.has(g.name) ? [] : g.hosts)),
    [groups, collapsedGroups],
  );
  const focusedHost = orderedHosts.find((h) => h.id === focusedId) ?? orderedHosts[0] ?? null;

  const toggleGroup = (name: string) => {
    setCollapsedGroups((prev) => {
      const next = new Set(prev);
      if (next.has(name)) next.delete(name);
      else next.add(name);
      return next;
    });
  };

  const reloadHosts = async () => {
    try {
      const list = await ipc.hostList();
      if (Array.isArray(list)) {
        syncHostEnvs(list);
        onHostsChange(list);
      }
    } catch (e) {
      toast("error", errMsg(e));
    }
  };

  const handleSaveHost = async (input: HostInput) => {
    const saved = await ipc.hostSave(input);
    const savedId = saved?.id ?? input.id ?? undefined;
    const nextEnv =
      pendingEnvRef.current !== undefined
        ? pendingEnvRef.current
        : input.env !== undefined
          ? input.env
          : undefined;
    if (nextEnv !== undefined && savedId !== undefined && savedId !== null) {
      setHostEnv(savedId, nextEnv);
    }
    if (pendingColorRef.current !== undefined && savedId !== undefined && savedId !== null) {
      setHostColor(savedId, pendingColorRef.current);
    }
    pendingEnvRef.current = undefined;
    pendingColorRef.current = undefined;
    setCreating(false);
    setEditing(null);
    await reloadHosts();
  };

  const handleDeleteOne = async (host: Host) => {
    await ipc.hostDelete(host.id);
    deleteHostColor(host.id);
    deleteHostMeta(host.id);
    setDeleting(null);
    await reloadHosts();
  };

  const handleTestHost = async (host: Host) => {
    const start = performance.now();
    try {
      const res = await ipc.hostTest(host.id);
      const ms = performance.now() - start;
      if (res.ok) {
        setHostLatency(host.id, ms);
        toast("success", `${host.alias}: ${res.message}`);
      } else {
        toast("error", `${host.alias}: ${res.message}`);
      }
    } catch (e) {
      toast("error", `${host.alias}: ${errMsg(e)}`);
    }
  };

  const connectAndTrack = (host: Host) => {
    markHostConnected(host.id);
    onOpenHost(host);
  };

  const toggleSelect = (id: number) => {
    setSelectedIds((prev) => {
      const next = new Set(prev);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });
  };

  const selectedHosts = useMemo(() => hosts.filter((h) => selectedIds.has(h.id)), [hosts, selectedIds]);

  const handleBatchConnect = () => {
    for (const h of selectedHosts.slice(0, 8)) {
      connectAndTrack(h);
    }
    setSelectedIds(new Set());
  };

  const handleBatchFavorite = () => {
    const allFav = selectedHosts.every((h) => favorites.has(h.id));
    setHostsFavorite(
      selectedHosts.map((h) => h.id),
      !allFav,
    );
  };

  const handleBatchMoveGroup = async () => {
    const targetGroup = moveGroupName.trim();
    try {
      await Promise.all(selectedHosts.map((h) => ipc.hostSave(hostToInput(h, { group_name: targetGroup }))));
      setMoveOpen(false);
      setMoveGroupName("");
      setSelectedIds(new Set());
      await reloadHosts();
    } catch (e) {
      toast("error", errMsg(e));
    }
  };

  const handleBatchEnv = async (env: HostEnv) => {
    const targets = [...selectedHosts];
    for (const h of targets) {
      setHostEnv(h.id, env);
    }
    setEnvMenuOpen(false);
    try {
      await Promise.all(targets.map((h) => hostSetEnv(h.id, env)));
      await reloadHosts();
    } catch (e) {
      toast("error", errMsg(e));
    }
  };

  const handleBatchDelete = async () => {
    try {
      await Promise.all(
        selectedHosts.map(async (h) => {
          await ipc.hostDelete(h.id);
          deleteHostColor(h.id);
          deleteHostMeta(h.id);
        }),
      );
      setBatchDeleting(false);
      setSelectedIds(new Set());
      await reloadHosts();
    } catch (e) {
      toast("error", errMsg(e));
    }
  };

  const moveFocus = (delta: number) => {
    if (!orderedHosts.length) return;
    const idx = focusedHost ? orderedHosts.findIndex((h) => h.id === focusedHost.id) : -1;
    const next = orderedHosts[Math.max(0, Math.min(orderedHosts.length - 1, idx + delta))];
    setFocusedId(next.id);
    listRef.current?.querySelector<HTMLElement>(`[data-host-id="${next.id}"]`)?.focus();
  };

  const onItemKeyDown = (e: React.KeyboardEvent, h: Host) => {
    if (e.target !== e.currentTarget) return;
    if (e.key === "Enter") {
      e.preventDefault();
      connectAndTrack(h);
    } else if (e.key === "ArrowDown" || e.key === "ArrowRight") {
      e.preventDefault();
      moveFocus(1);
    } else if (e.key === "ArrowUp" || e.key === "ArrowLeft") {
      e.preventDefault();
      moveFocus(-1);
    } else if (e.key === " ") {
      e.preventDefault();
      toggleSelect(h.id);
    }
  };

  const scopes: Array<{ id: Scope; label: string }> = [
    { id: "all", label: t("hosts.filterAll") },
    { id: "favorites", label: t("hosts.favorites") },
    { id: "recent", label: t("hosts.recent") },
    { id: "online", label: t("hosts.online") },
  ];

  const authLabel = (h: Host) =>
    h.protocol === "serial"
      ? "Serial"
      : h.protocol === "telnet"
        ? "Telnet"
        : h.protocol === "vnc"
          ? "VNC"
          : h.protocol === "rdp"
            ? "RDP"
            : h.auth_type === "key"
              ? t("hosts.privateKey")
              : h.auth_type === "agent"
                ? "ssh-agent"
                : t("common.password");

  const jumpAlias = (h: Host) =>
    h.jump_host_id ? (hosts.find((x) => x.id === h.jump_host_id)?.alias ?? `#${h.jump_host_id}`) : null;

  const handlePingHost = async (h: Host) => {
    if (h.protocol === "serial") return;
    setPingingId(h.id);
    try {
      const res = await shellParityIpc.pingHost(h.host, h.port);
      if (res.reachable && typeof res.latencyMs === "number") {
        setHostLatency(h.id, res.latencyMs);
        toast("success", `${h.alias}: ${res.latencyMs}ms (${res.method})`);
      } else {
        toast("error", `${h.alias}: ${res.message}`);
      }
    } catch (e) {
      toast("error", errMsg(e));
    } finally {
      setPingingId((cur) => (cur === h.id ? null : cur));
    }
  };

  const selecting = selectedIds.size > 0;

  return (
    <div className="host-manager relative flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden bg-bg">
      <header className="shrink-0 px-6 pt-5 pb-3.5">
        <div className="flex flex-wrap items-start justify-between gap-3">
          <div className="min-w-0">
            <h1 className="hm-title">{t("hosts.pageTitle")}</h1>
            <p className="mt-1 text-[12px] text-weak">
              {t("hosts.summaryCount", { total: hosts.length, online: connectedHostIds.size })}
            </p>
          </div>
          <div className="flex flex-wrap items-center justify-end gap-2">
            <div ref={profileMenuRef} className="relative flex items-center">
              <button
                type="button"
                onClick={(e) => {
                  if (e.detail <= 1) onOpenLocal();
                }}
                className="ui-btn ui-btn-secondary rounded-r-none"
              >
                <Terminal size={13} aria-hidden="true" />
                {t("sidebar.localTerminal")}
              </button>
              <button
                type="button"
                aria-label={tr(en, "app.selectLocalShellProfile")}
                aria-haspopup="menu"
                aria-expanded={profileMenuOpen}
                onClick={() => setProfileMenuOpen((v) => !v)}
                className="ui-btn ui-btn-secondary -ml-px rounded-l-none px-1.5"
              >
                <ChevronDown size={12} aria-hidden="true" />
              </button>
              {profileMenuOpen && (
                <div
                  role="menu"
                  aria-label={tr(en, "app.localShellProfiles")}
                  className="conch-glass-modal absolute top-[calc(100%+6px)] right-0 z-50 w-56 rounded-xl p-1 text-xs"
                >
                  {!shellProfiles ? (
                    <p className="px-2 py-1.5 text-[11px] text-weak">{tr(en, "app.detectingShells")}</p>
                  ) : shellProfiles.filter((p) => p.available).length === 0 ? (
                    <button
                      type="button"
                      role="menuitem"
                      onClick={() => {
                        setProfileMenuOpen(false);
                        onOpenLocal();
                      }}
                      className="flex w-full items-center justify-between rounded-lg px-2 py-1.5 text-left text-neutral-200 hover:bg-white/[0.08]"
                    >
                      <span>{tr(en, "app.defaultShell")}</span>
                    </button>
                  ) : (
                    shellProfiles
                      .filter((p) => p.available)
                      .map((profile) => (
                        <button
                          key={profile.id}
                          type="button"
                          role="menuitem"
                          onClick={() => {
                            setProfileMenuOpen(false);
                            onOpenLocalProfile(profile);
                          }}
                          className="flex w-full items-center justify-between gap-2 rounded-lg px-2 py-1.5 text-left text-neutral-200 hover:bg-white/[0.08]"
                        >
                          <span className="truncate font-medium">{profile.name}</span>
                          <span className="shrink-0 text-[11px] text-weak">{profile.kind}</span>
                        </button>
                      ))
                  )}
                </div>
              )}
            </div>
            <ActionMenu label={t("common.manage")}>
              <button
                type="button"
                onClick={() => setCredentialsOpen(true)}
                className="ui-btn ui-btn-secondary"
              >
                <KeyRound size={13} aria-hidden="true" />
                {t("shellParity.credentialsTitle")}
              </button>
              <button type="button" onClick={() => setNotesOpen(true)} className="ui-btn ui-btn-secondary">
                <FileText size={13} aria-hidden="true" />
                {t("shellParity.notesNav")}
              </button>
            </ActionMenu>
            <button type="button" onClick={onQuickConnect} className="ui-btn ui-btn-secondary">
              <Zap size={13} aria-hidden="true" />
              {t("tabbar.quickConnect")}
            </button>
            {hosts.length > 0 && (
              <button type="button" onClick={() => setCreating(true)} className="ui-btn ui-btn-primary">
                <Plus size={14} aria-hidden="true" />
                {t("hosts.newHost")}
              </button>
            )}
          </div>
        </div>

        {hosts.length > 0 && (
          <div className="mt-4 flex flex-wrap items-center gap-2">
            <div className="relative w-full max-w-[290px] min-w-[150px] flex-1">
              <Search
                size={13}
                aria-hidden="true"
                className="pointer-events-none absolute top-1/2 left-2.5 -translate-y-1/2 text-weak"
              />
              <input
                type="text"
                aria-label={tr(en, "app.searchHosts")}
                placeholder={t("hosts.searchPlaceholder")}
                value={query}
                onChange={(e) => setQuery(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === "ArrowDown") {
                    e.preventDefault();
                    moveFocus(0);
                  } else if (e.key === "Enter" && orderedHosts.length === 1) {
                    connectAndTrack(orderedHosts[0]);
                  }
                }}
                className="conch-input-glass h-[32px] w-full rounded-lg pr-7 pl-8 text-[12.5px] text-neutral-100 placeholder:text-weak"
              />
              {query && (
                <button
                  type="button"
                  aria-label={tr(en, "common.clearSearch")}
                  onClick={() => setQuery("")}
                  className="absolute top-1/2 right-1.5 flex h-5 w-5 -translate-y-1/2 items-center justify-center rounded text-weak hover:bg-white/[0.08] hover:text-neutral-200"
                >
                  <X size={11} aria-hidden="true" />
                </button>
              )}
            </div>

            <div className="ui-segmented" role="group" aria-label={t("hosts.allHosts")}>
              {scopes.map((s) => (
                <button
                  key={s.id}
                  type="button"
                  aria-pressed={scope === s.id}
                  onClick={() => setScope(s.id)}
                  className="ui-segmented-item"
                >
                  {s.label}
                </button>
              ))}
            </div>

            {hosts.length > 0 && (
              <>
                <div className="flex items-center gap-1.5" role="group" aria-label={t("shell.envFilter")}>
                  {ENV_CHIPS.map((envKey) => (
                    <button
                      key={envKey}
                      type="button"
                      aria-pressed={envFilter === envKey}
                      onClick={() => setEnvFilter((cur) => (cur === envKey ? "" : envKey))}
                      className="hm-env-chip"
                    >
                      <span
                        aria-hidden="true"
                        className={`h-1.5 w-1.5 shrink-0 rounded-full ${ENV_DOT_CLASS[envKey]}`}
                      />
                      {t(ENV_SHORT_KEY[envKey])}
                    </button>
                  ))}
                </div>

                <div className="ui-segmented ml-auto" role="group" aria-label={t("hosts.listLabel")}>
                  <button
                    type="button"
                    aria-label={t("hosts.viewGrid")}
                    title={t("hosts.viewGrid")}
                    aria-pressed={viewMode === "grid"}
                    onClick={() => changeViewMode("grid")}
                    className="ui-segmented-item px-2"
                  >
                    <LayoutGrid size={13} aria-hidden="true" />
                  </button>
                  <button
                    type="button"
                    aria-label={t("hosts.viewTable")}
                    title={t("hosts.viewTable")}
                    aria-pressed={viewMode === "list"}
                    onClick={() => changeViewMode("list")}
                    className="ui-segmented-item px-2"
                  >
                    <List size={13} aria-hidden="true" />
                  </button>
                </div>
              </>
            )}
          </div>
        )}
      </header>

      <div className="min-h-0 flex-1 overflow-y-auto px-6 pb-20">
        {hosts.length === 0 ? (
          <div className="flex h-full flex-col items-center justify-center px-6 pb-16 text-center">
            <ConchLogo size={34} className="text-neutral-300" strokeWidth={1.2} />
            <h2 className="mt-5 text-[20px] font-semibold tracking-[-0.01em] text-neutral-100">
              {t("onboarding.title")}
            </h2>
            <div className="mt-6 flex flex-wrap items-center justify-center gap-2">
              <button
                type="button"
                onClick={() => setCreating(true)}
                className="ui-btn ui-btn-primary ui-btn-lg"
              >
                <Plus size={14} aria-hidden="true" />
                {t("hosts.newHost")}
              </button>
              <button type="button" onClick={onImportSsh} className="ui-btn ui-btn-secondary ui-btn-lg">
                {t("onboarding.importSsh")}
              </button>
              <button type="button" onClick={onOpenLocal} className="ui-btn ui-btn-secondary ui-btn-lg">
                <TerminalSquare size={14} aria-hidden="true" />
                {t("onboarding.openLocal")}
              </button>
            </div>
            <div className="mt-5 flex flex-wrap items-center justify-center gap-1 text-[12px] text-weak">
              <span className="mr-1">{t("shell.homeMore")}</span>
              <button type="button" onClick={onAddCluster} className="ui-btn ui-btn-ghost ui-btn-sm">
                {t("onboarding.addCluster")}
              </button>
              <button type="button" onClick={onConfigModel} className="ui-btn ui-btn-ghost ui-btn-sm">
                {t("onboarding.configModel")}
              </button>
            </div>
          </div>
        ) : filteredHosts.length === 0 ? (
          <div className="flex h-full flex-col items-center justify-center px-6 pb-16 text-center">
            <p className="text-[12.5px] text-weak">{t("hosts.noMatchFilter")}</p>
            <button
              type="button"
              onClick={() => {
                setScope("all");
                setEnvFilter("");
                setQuery("");
              }}
              className="ui-btn ui-btn-secondary mt-3"
            >
              {t("hosts.resetFilters")}
            </button>
          </div>
        ) : (
          <div ref={listRef} role="listbox" aria-label={t("hosts.listLabel")} className="space-y-4 pt-0.5">
            {groups.map((group) => {
              const isCollapsed = collapsedGroups.has(group.name);
              const showGroupHeader = !(groups.length === 1 && group.isDefault);
              const onlineInGroup = group.hosts.reduce(
                (acc, h) => acc + (connectedHostIds.has(h.id) ? 1 : 0),
                0,
              );

              return (
                <section key={group.name} aria-label={group.name}>
                  {showGroupHeader && (
                    <div className="mb-2 flex min-w-0 items-center gap-2.5">
                      <button
                        type="button"
                        aria-expanded={!isCollapsed}
                        onClick={() => toggleGroup(group.name)}
                        className="hm-group-toggle min-w-0"
                      >
                        <ChevronDown
                          size={13}
                          aria-hidden="true"
                          className={`shrink-0 text-weak transition-transform duration-150 ${isCollapsed ? "-rotate-90" : ""}`}
                        />
                        <span className="truncate" title={group.name}>
                          {group.name}
                        </span>
                        <span className="shrink-0 text-[11.5px] font-normal tabular-nums text-weak">
                          {group.hosts.length}
                        </span>
                      </button>
                      {onlineInGroup > 0 && (
                        <span className="inline-flex shrink-0 items-center gap-1.5 rounded-full bg-ok/10 px-2 py-0.5 text-[10.5px] font-medium tabular-nums text-ok">
                          <span aria-hidden="true" className="h-1.5 w-1.5 rounded-full bg-ok" />
                          {onlineInGroup} {t("hosts.filterOnline")}
                        </span>
                      )}
                      <span aria-hidden="true" className="h-px flex-1 bg-white/[0.045]" />
                    </div>
                  )}

                  {!isCollapsed && viewMode === "grid" && (
                    <div className="hm-grid">
                      {group.hosts.map((h) => {
                        const isConnected = connectedHostIds.has(h.id);
                        const isFav = favorites.has(h.id);
                        const isChecked = selectedIds.has(h.id);
                        const isFocused = focusedHost?.id === h.id;
                        const env = getHostEnv(h.id);
                        const recentTs = recentMap[String(h.id)];
                        const latencyMs = latencyMap[String(h.id)];
                        const jump = jumpAlias(h);

                        return (
                          <div
                            key={h.id}
                            role="option"
                            tabIndex={isFocused ? 0 : -1}
                            aria-selected={isFocused}
                            data-host-id={h.id}
                            data-checked={isChecked ? "true" : undefined}
                            title={t("hosts.connectHint")}
                            onClick={() => setFocusedId(h.id)}
                            onDoubleClick={() => connectAndTrack(h)}
                            onKeyDown={(e) => onItemKeyDown(e, h)}
                            className="hm-card group"
                          >
                            {env && (
                              <span aria-hidden="true" className={`hm-card-bar ${ENV_BAR_CLASS[env]}`} />
                            )}

                            <div className="flex min-w-0 items-center gap-1.5">
                              <span className="hm-row-lead">
                                <input
                                  type="checkbox"
                                  aria-label={t("hosts.selectHost", { alias: h.alias })}
                                  checked={isChecked}
                                  onChange={() => toggleSelect(h.id)}
                                  onClick={(e) => e.stopPropagation()}
                                  onDoubleClick={(e) => e.stopPropagation()}
                                  className={`hm-check ${selecting || isChecked ? "is-visible" : ""}`}
                                />
                                <span
                                  aria-hidden="true"
                                  className={`hm-dot ${isConnected ? "is-online" : ""} ${selecting || isChecked ? "is-hidden" : ""}`}
                                />
                              </span>
                              <div className="flex min-w-0 flex-1 items-center gap-1">
                                <span className="truncate text-[13.5px] font-semibold tracking-[-0.005em] text-neutral-100">
                                  {h.alias}
                                </span>
                                <button
                                  type="button"
                                  tabIndex={-1}
                                  aria-label={isFav ? t("hosts.favoriteRemove") : t("hosts.favoriteAdd")}
                                  title={isFav ? t("hosts.favoriteRemove") : t("hosts.favoriteAdd")}
                                  onClick={(e) => {
                                    e.stopPropagation();
                                    toggleHostFavorite(h.id);
                                  }}
                                  onDoubleClick={(e) => e.stopPropagation()}
                                  className={`flex h-5 w-5 shrink-0 items-center justify-center rounded transition-opacity ${
                                    isFav
                                      ? "text-warn opacity-100"
                                      : "text-weak opacity-0 hover:text-neutral-200 group-hover:opacity-100 group-focus-within:opacity-100"
                                  }`}
                                >
                                  <Star
                                    size={11.5}
                                    fill={isFav ? "currentColor" : "none"}
                                    aria-hidden="true"
                                  />
                                </button>
                              </div>
                              {env && (
                                <span className={`shrink-0 text-[11px] font-medium ${ENV_TEXT_CLASS[env]}`}>
                                  {t(ENV_SHORT_KEY[env])}
                                </span>
                              )}
                            </div>

                            <p className="mt-0.5 truncate pl-6 font-mono text-[11.5px] text-weak select-text">
                              {hostAddress(h)}
                            </p>

                            <div className="mt-2.5 flex items-center justify-between gap-2 border-t border-white/[0.05] pt-2">
                              <div className="relative flex min-w-0 flex-1 items-center">
                                <div className="flex min-w-0 items-center gap-1.5 truncate text-[11px] text-weak transition-opacity duration-150 group-hover:opacity-0 group-focus-within:opacity-0">
                                  <span className="shrink-0">{authLabel(h)}</span>
                                  {jump && (
                                    <>
                                      <span aria-hidden="true" className="text-neutral-600">
                                        ·
                                      </span>
                                      <span className="truncate">{jump}</span>
                                    </>
                                  )}
                                  {recentTs && (
                                    <>
                                      <span aria-hidden="true" className="text-neutral-600">
                                        ·
                                      </span>
                                      <span className="shrink-0 tabular-nums">
                                        {formatRelativeTime(recentTs)}
                                      </span>
                                    </>
                                  )}
                                  {latencyMs && (
                                    <>
                                      <span aria-hidden="true" className="text-neutral-600">
                                        ·
                                      </span>
                                      <span className="shrink-0 font-mono tabular-nums text-ok">
                                        {latencyMs}ms
                                      </span>
                                    </>
                                  )}
                                </div>

                                <div className="pointer-events-none absolute inset-y-0 left-0 flex items-center gap-0.5 opacity-0 transition-opacity duration-150 group-hover:pointer-events-auto group-hover:opacity-100 group-focus-within:pointer-events-auto group-focus-within:opacity-100">
                                  {(!h.protocol || h.protocol === "ssh") && (
                                    <button
                                      type="button"
                                      tabIndex={isFocused ? 0 : -1}
                                      aria-label={t("hosts.openSftp")}
                                      title={t("hosts.openSftp")}
                                      onClick={(e) => {
                                        e.stopPropagation();
                                        onQuickSftpHost(h);
                                      }}
                                      onDoubleClick={(e) => e.stopPropagation()}
                                      className="ui-icon-btn ui-icon-btn-sm"
                                    >
                                      <FolderOpen size={12.5} aria-hidden="true" />
                                    </button>
                                  )}
                                  {h.protocol !== "serial" && (
                                    <button
                                      type="button"
                                      tabIndex={isFocused ? 0 : -1}
                                      aria-label={t("shellParity.pingHost")}
                                      title={t("shellParity.pingHost")}
                                      disabled={pingingId === h.id}
                                      onClick={(e) => {
                                        e.stopPropagation();
                                        void handlePingHost(h);
                                      }}
                                      onDoubleClick={(e) => e.stopPropagation()}
                                      className="ui-icon-btn ui-icon-btn-sm"
                                    >
                                      <Activity size={12.5} aria-hidden="true" />
                                    </button>
                                  )}
                                  <button
                                    type="button"
                                    tabIndex={isFocused ? 0 : -1}
                                    aria-label={tr(en, "app.testConnection")}
                                    title={tr(en, "app.testConnection")}
                                    onClick={(e) => {
                                      e.stopPropagation();
                                      void handleTestHost(h);
                                    }}
                                    onDoubleClick={(e) => e.stopPropagation()}
                                    className="ui-icon-btn ui-icon-btn-sm"
                                  >
                                    <Zap size={12.5} aria-hidden="true" />
                                  </button>
                                  <button
                                    type="button"
                                    tabIndex={isFocused ? 0 : -1}
                                    aria-label={tr(en, "common.edit")}
                                    title={tr(en, "common.edit")}
                                    onClick={(e) => {
                                      e.stopPropagation();
                                      setEditing(h);
                                    }}
                                    onDoubleClick={(e) => e.stopPropagation()}
                                    className="ui-icon-btn ui-icon-btn-sm"
                                  >
                                    <Pencil size={12} aria-hidden="true" />
                                  </button>
                                  <button
                                    type="button"
                                    tabIndex={isFocused ? 0 : -1}
                                    aria-label={tr(en, "common.delete")}
                                    title={tr(en, "common.delete")}
                                    onClick={(e) => {
                                      e.stopPropagation();
                                      setDeleting(h);
                                    }}
                                    onDoubleClick={(e) => e.stopPropagation()}
                                    className="ui-icon-btn ui-icon-btn-sm hover:text-danger"
                                  >
                                    <Trash2 size={12} aria-hidden="true" />
                                  </button>
                                </div>
                              </div>

                              <button
                                type="button"
                                tabIndex={isFocused ? 0 : -1}
                                onClick={(e) => {
                                  e.stopPropagation();
                                  connectAndTrack(h);
                                }}
                                onDoubleClick={(e) => e.stopPropagation()}
                                className="hm-card-connect ui-btn ui-btn-secondary ui-btn-sm shrink-0"
                                aria-label={t("shell.connectHost", { alias: h.alias })}
                              >
                                {t("shell.connect")}
                              </button>
                            </div>
                          </div>
                        );
                      })}
                    </div>
                  )}

                  {!isCollapsed && viewMode === "list" && (
                    <div className="hm-list-card divide-y divide-white/[0.05]">
                      {group.hosts.map((h) => {
                        const isConnected = connectedHostIds.has(h.id);
                        const isFav = favorites.has(h.id);
                        const isChecked = selectedIds.has(h.id);
                        const isFocused = focusedHost?.id === h.id;
                        const env = getHostEnv(h.id);
                        const recentTs = recentMap[String(h.id)];

                        return (
                          <div
                            key={h.id}
                            role="option"
                            tabIndex={isFocused ? 0 : -1}
                            aria-selected={isFocused}
                            data-host-id={h.id}
                            data-checked={isChecked ? "true" : undefined}
                            title={t("hosts.connectHint")}
                            onClick={() => setFocusedId(h.id)}
                            onDoubleClick={() => connectAndTrack(h)}
                            onKeyDown={(e) => onItemKeyDown(e, h)}
                            className="hm-list-row group"
                          >
                            {env && (
                              <span aria-hidden="true" className={`hm-card-bar ${ENV_BAR_CLASS[env]}`} />
                            )}
                            <span className="hm-row-lead">
                              <input
                                type="checkbox"
                                aria-label={t("hosts.selectHost", { alias: h.alias })}
                                checked={isChecked}
                                onChange={() => toggleSelect(h.id)}
                                onClick={(e) => e.stopPropagation()}
                                onDoubleClick={(e) => e.stopPropagation()}
                                className={`hm-check ${selecting || isChecked ? "is-visible" : ""}`}
                              />
                              <span
                                aria-hidden="true"
                                className={`hm-dot ${isConnected ? "is-online" : ""} ${selecting || isChecked ? "is-hidden" : ""}`}
                              />
                            </span>

                            <div className="flex min-w-0 items-center gap-1.5">
                              <span className="truncate text-[13px] font-medium text-neutral-100">
                                {h.alias}
                              </span>
                              <button
                                type="button"
                                tabIndex={-1}
                                aria-label={isFav ? t("hosts.favoriteRemove") : t("hosts.favoriteAdd")}
                                title={isFav ? t("hosts.favoriteRemove") : t("hosts.favoriteAdd")}
                                onClick={(e) => {
                                  e.stopPropagation();
                                  toggleHostFavorite(h.id);
                                }}
                                onDoubleClick={(e) => e.stopPropagation()}
                                className={`flex h-5 w-5 shrink-0 items-center justify-center rounded transition-opacity ${
                                  isFav
                                    ? "text-warn opacity-100"
                                    : "text-weak opacity-0 hover:text-neutral-200 group-hover:opacity-100 group-focus-within:opacity-100"
                                }`}
                              >
                                <Star size={11.5} fill={isFav ? "currentColor" : "none"} aria-hidden="true" />
                              </button>
                            </div>

                            <span className="truncate font-mono text-[11.5px] text-weak select-text">
                              {hostAddress(h)}
                            </span>

                            <span className="hm-list-meta flex items-center">
                              {env && (
                                <span className={`text-[11px] font-medium ${ENV_TEXT_CLASS[env]}`}>
                                  {t(ENV_SHORT_KEY[env])}
                                </span>
                              )}
                            </span>

                            <span className="hm-list-meta truncate text-right text-[11.5px] tabular-nums text-weak">
                              {recentTs ? `${authLabel(h)} · ${formatRelativeTime(recentTs)}` : authLabel(h)}
                            </span>

                            <div className="flex shrink-0 items-center justify-end gap-1">
                              <div className="flex items-center gap-0.5 opacity-0 transition-opacity duration-150 group-hover:opacity-100 group-focus-within:opacity-100">
                                {(!h.protocol || h.protocol === "ssh") && (
                                  <button
                                    type="button"
                                    tabIndex={isFocused ? 0 : -1}
                                    aria-label={t("hosts.openSftp")}
                                    title={t("hosts.openSftp")}
                                    onClick={(e) => {
                                      e.stopPropagation();
                                      onQuickSftpHost(h);
                                    }}
                                    onDoubleClick={(e) => e.stopPropagation()}
                                    className="ui-icon-btn ui-icon-btn-sm"
                                  >
                                    <FolderOpen size={12.5} aria-hidden="true" />
                                  </button>
                                )}
                                <button
                                  type="button"
                                  tabIndex={isFocused ? 0 : -1}
                                  aria-label={tr(en, "app.testConnection")}
                                  title={tr(en, "app.testConnection")}
                                  onClick={(e) => {
                                    e.stopPropagation();
                                    void handleTestHost(h);
                                  }}
                                  onDoubleClick={(e) => e.stopPropagation()}
                                  className="ui-icon-btn ui-icon-btn-sm"
                                >
                                  <Zap size={12.5} aria-hidden="true" />
                                </button>
                                <button
                                  type="button"
                                  tabIndex={isFocused ? 0 : -1}
                                  aria-label={tr(en, "common.edit")}
                                  title={tr(en, "common.edit")}
                                  onClick={(e) => {
                                    e.stopPropagation();
                                    setEditing(h);
                                  }}
                                  onDoubleClick={(e) => e.stopPropagation()}
                                  className="ui-icon-btn ui-icon-btn-sm"
                                >
                                  <Pencil size={12} aria-hidden="true" />
                                </button>
                                <button
                                  type="button"
                                  tabIndex={isFocused ? 0 : -1}
                                  aria-label={tr(en, "common.delete")}
                                  title={tr(en, "common.delete")}
                                  onClick={(e) => {
                                    e.stopPropagation();
                                    setDeleting(h);
                                  }}
                                  onDoubleClick={(e) => e.stopPropagation()}
                                  className="ui-icon-btn ui-icon-btn-sm hover:text-danger"
                                >
                                  <Trash2 size={12} aria-hidden="true" />
                                </button>
                              </div>
                              <button
                                type="button"
                                tabIndex={isFocused ? 0 : -1}
                                onClick={(e) => {
                                  e.stopPropagation();
                                  connectAndTrack(h);
                                }}
                                onDoubleClick={(e) => e.stopPropagation()}
                                className="hm-card-connect ui-btn ui-btn-secondary ui-btn-sm"
                                aria-label={t("shell.connectHost", { alias: h.alias })}
                              >
                                {t("shell.connect")}
                              </button>
                            </div>
                          </div>
                        );
                      })}
                    </div>
                  )}
                </section>
              );
            })}
          </div>
        )}
      </div>

      {/* Floating Bottom Batch Action Bar */}
      {selectedIds.size > 0 && (
        <div className="pointer-events-none absolute inset-x-0 bottom-4 z-30 flex justify-center px-4">
          <div
            role="toolbar"
            aria-label={t("hosts.batchSelected", { count: selectedIds.size })}
            className="conch-glass-modal pointer-events-auto relative flex flex-wrap items-center gap-1.5 rounded-xl px-3 py-2 text-xs"
          >
            <span className="px-1.5 font-medium text-neutral-100">
              {t("hosts.batchSelected", { count: selectedIds.size })}
            </span>
            <span aria-hidden="true" className="h-4 w-px bg-edge" />
            <button type="button" onClick={handleBatchConnect} className="ui-btn ui-btn-primary ui-btn-sm">
              {t("hosts.batchConnect")}
            </button>
            <button type="button" onClick={handleBatchFavorite} className="ui-btn ui-btn-ghost ui-btn-sm">
              <Star size={12} aria-hidden="true" />
              {t("hosts.batchFavorite")}
            </button>

            <div className="relative">
              <button
                type="button"
                onClick={() => {
                  setMoveOpen((v) => !v);
                  setEnvMenuOpen(false);
                }}
                className="ui-btn ui-btn-ghost ui-btn-sm"
              >
                <FolderInput size={12} aria-hidden="true" />
                {t("hosts.batchMoveGroup")}
              </button>
              {moveOpen && (
                <div className="conch-glass-modal absolute bottom-[calc(100%+8px)] left-0 w-60 rounded-xl p-2.5 text-xs">
                  <p className="mb-1.5 text-[11px] text-weak">{t("hosts.batchMovePrompt")}</p>
                  <div className="flex gap-1.5">
                    <input
                      type="text"
                      value={moveGroupName}
                      onChange={(e) => setMoveGroupName(e.target.value)}
                      placeholder={t("hosts.batchMovePlaceholder")}
                      onKeyDown={(e) => {
                        if (e.key === "Enter") void handleBatchMoveGroup();
                      }}
                      className="conch-input-glass h-7 min-w-0 flex-1 rounded-md px-2 text-xs text-neutral-100"
                    />
                    <button
                      type="button"
                      onClick={() => void handleBatchMoveGroup()}
                      className="ui-btn ui-btn-primary ui-btn-sm"
                    >
                      {t("hosts.batchApply")}
                    </button>
                  </div>
                </div>
              )}
            </div>

            <div className="relative">
              <button
                type="button"
                onClick={() => {
                  setEnvMenuOpen((v) => !v);
                  setMoveOpen(false);
                }}
                className="ui-btn ui-btn-ghost ui-btn-sm"
              >
                <Tag size={12} aria-hidden="true" />
                {t("hosts.batchSetEnv")}
              </button>
              {envMenuOpen && (
                <div className="conch-glass-modal absolute bottom-[calc(100%+8px)] left-0 w-40 rounded-xl p-1 text-xs">
                  {ENV_CHIPS.map((envKey) => (
                    <button
                      key={envKey}
                      type="button"
                      onClick={() => void handleBatchEnv(envKey)}
                      className="flex w-full items-center gap-2 rounded-lg px-2 py-1.5 text-left text-neutral-200 hover:bg-white/[0.08]"
                    >
                      <span className={`h-2 w-2 rounded-full ${HOST_ENV_META[envKey].barClass}`} />
                      <span>{t(ENV_TITLE_KEY[envKey])}</span>
                    </button>
                  ))}
                  <button
                    type="button"
                    onClick={() => void handleBatchEnv("")}
                    className="flex w-full items-center gap-2 rounded-lg px-2 py-1.5 text-left text-weak hover:bg-white/[0.08] hover:text-neutral-200"
                  >
                    {t("hosts.clearEnv")}
                  </button>
                </div>
              )}
            </div>

            <button
              type="button"
              onClick={() => setBatchDeleting(true)}
              className="ui-btn ui-btn-danger ui-btn-sm"
            >
              <Trash2 size={12} aria-hidden="true" />
              {t("hosts.batchDelete")}
            </button>
            <button
              type="button"
              onClick={() => setSelectedIds(new Set())}
              className="ui-btn ui-btn-ghost ui-btn-sm"
            >
              <X size={12} aria-hidden="true" />
              {t("hosts.batchClear")}
            </button>
          </div>
        </div>
      )}

      {/* Create / Edit Host Modals */}
      {credentialsOpen && <CredentialsLibraryModal onClose={() => setCredentialsOpen(false)} />}
      {notesOpen && <NotesModal hosts={hosts} onClose={() => setNotesOpen(false)} />}
      {creating && (
        <HostForm
          onCancel={() => {
            pendingEnvRef.current = undefined;
            pendingColorRef.current = undefined;
            setCreating(false);
          }}
          onEnvSelect={(env) => {
            pendingEnvRef.current = env;
          }}
          onColorSelect={(color) => {
            pendingColorRef.current = color;
          }}
          onSubmit={handleSaveHost}
        />
      )}
      {editing && (
        <HostForm
          host={editing}
          onCancel={() => {
            pendingEnvRef.current = undefined;
            pendingColorRef.current = undefined;
            setEditing(null);
          }}
          onEnvSelect={(env) => {
            pendingEnvRef.current = env;
          }}
          onColorSelect={(color) => {
            pendingColorRef.current = color;
          }}
          onSubmit={handleSaveHost}
        />
      )}
      {deleting && (
        <ConfirmDialog
          title={tr(en, "app.deleteConnection")}
          message={tr(en, "app.confirmDeleteConnection", {
            alias: deleting.alias,
            username: deleting.username,
            host: deleting.host,
          })}
          confirmLabel={tr(en, "common.confirmDelete")}
          cancelLabel={tr(en, "common.cancel")}
          onCancel={() => setDeleting(null)}
          onConfirm={() => void handleDeleteOne(deleting)}
        />
      )}
      {batchDeleting && (
        <ConfirmDialog
          title={t("hosts.batchDeleteTitle")}
          message={t("hosts.batchDeleteMsg", { count: selectedIds.size })}
          confirmLabel={tr(en, "common.confirmDelete")}
          cancelLabel={tr(en, "common.cancel")}
          onCancel={() => setBatchDeleting(false)}
          onConfirm={() => void handleBatchDelete()}
        />
      )}
    </div>
  );
}
