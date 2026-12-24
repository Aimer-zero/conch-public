import { useEffect, useMemo, useRef, useState } from "react";
import {
  ArrowLeft,
  ArrowLeftRight,
  ArrowRight,
  Bookmark,
  BookmarkPlus,
  Folder,
  Globe,
  HardDrive,
  Hash,
  KeyRound,
  Loader2,
  PlugZap,
  Plus,
  Search,
  Server,
  ShieldAlert,
  ShieldCheck,
  Tag,
  Trash2,
  User,
  X,
} from "lucide-react";
import { ipc } from "../../lib/ipc";
import { getHostRecentMap } from "../../lib/hostMeta";
import { getHostEnv } from "../../lib/pasteGuard";
import { isSftpCapableHost, isSftpCapableOpenTab } from "../../lib/sessionCapabilities";
import type { Host } from "../../lib/types";
import { ConfirmDialog } from "../ConfirmDialog";
import { LocalFilesPane } from "./LocalFilesPane";
import { ObjectStoragePanel } from "./ObjectStoragePanel";
import { SftpPanel } from "./SftpPanel";
import { TunnelManagerPanel } from "../terminal/TunnelManagerPanel";
import { SftpSyncPanel } from "./SftpSyncPanel";
import { Select } from "../Select";
import { PageHeader } from "../ui/PageHeader";
import { useSessionStore } from "../../stores/sessions";
import { useToastStore } from "../../stores/toast";
import { hasVisibleDialog } from "../../lib/useDialog";
import { useExperimentalFeatures } from "../../lib/experimental";
import { useI18nStore, tr } from "../../lib/i18n";
import { connectHost } from "../../lib/batchConnections";
import {
  ftpSecretKey,
  loadFtpBookmarks,
  removeFtpBookmark,
  saveFtpBookmarks,
  upsertFtpBookmark,
  type FtpConnectionConfig,
  type FtpSiteBookmark,
} from "../../lib/ftpBookmarks";

const field =
  "conch-input-glass w-full rounded-md py-2 pr-3 pl-8 text-xs text-neutral-100 placeholder:text-weak disabled:opacity-50";
const secondaryBtn = "ui-btn ui-btn-secondary";
const primaryBtn = "ui-btn ui-btn-primary";
const initial: FtpConnectionConfig = { host: "", port: 21, username: "", tls: true };

const ENV_SHORT_KEY: Record<string, string> = {
  prod: "hosts.envProdShort",
  staging: "hosts.envStagingShort",
  dev: "hosts.envDevShort",
};
const ENV_TEXT_CLASS: Record<string, string> = {
  prod: "text-danger/90",
  staging: "text-warn/90",
  dev: "text-weak",
};

type RemoteHostScope = "all" | "prod" | "recent";

type PendingLeave =
  | { kind: "close" }
  | { kind: "disconnect" }
  | { kind: "source"; target: string }
  | { kind: "connectHost"; host: Host };

export function FtpDialog({
  onClose,
  onOpenHostManager,
  initialTab = "ftp",
  hosts: propHosts,
  visible = true,
}: {
  onClose: () => void;
  onOpenHostManager?: () => void;
  initialTab?: "sftp" | "ftp" | "tunnels" | "s3";
  hosts?: Host[];
  visible?: boolean;
}) {
  const [experimental] = useExperimentalFeatures();
  const t = useI18nStore((s) => s.t);
  const en = useI18nStore((s) => s.locale) === "en";
  const tabs = useSessionStore((s) => s.tabs);
  const sshTabs = useMemo(() => tabs.filter(isSftpCapableOpenTab), [tabs]);
  const resolveDefaultSource = (tab: "sftp" | "ftp" | "tunnels" | "s3") => {
    if (tab === "sftp") return sshTabs[0]?.id ?? "sftp";
    if (!experimental.filesAdvanced && tab === "ftp") return sshTabs[0]?.id ?? "sftp";
    return tab;
  };
  const [source, setSource] = useState<string>(() => resolveDefaultSource(initialTab));
  const [loadedHosts, setLoadedHosts] = useState<Host[]>([]);
  const [pickedHostId, setPickedHostId] = useState<string>("");
  const [hostScope, setHostScope] = useState<RemoteHostScope>("all");
  const [hostQuery, setHostQuery] = useState("");
  const [hostSearchOpen, setHostSearchOpen] = useState(false);
  const hostSearchTriggerRef = useRef<HTMLButtonElement>(null);
  const [sftpDirty, setSftpDirty] = useState(false);
  const [discardVersion, setDiscardVersion] = useState(0);
  const [pendingLeave, setPendingLeave] = useState<PendingLeave | null>(null);
  const [connectingHostIds, setConnectingHostIds] = useState<number[]>([]);
  const mountedRef = useRef(true);
  const connectControllersRef = useRef<Map<number, AbortController>>(new Map());

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      for (const ctrl of connectControllersRef.current.values()) ctrl.abort();
      connectControllersRef.current.clear();
    };
  }, []);

  useEffect(() => {
    setSource(resolveDefaultSource(initialTab));
  }, [initialTab, experimental.filesAdvanced]);

  useEffect(() => {
    if (propHosts !== undefined || typeof ipc.hostList !== "function") return;
    let alive = true;
    void ipc
      .hostList()
      .then((items) => {
        if (alive && Array.isArray(items)) setLoadedHosts(items);
      })
      .catch(() => {});
    return () => {
      alive = false;
    };
  }, [propHosts]);

  const hosts = useMemo(() => (propHosts ?? loadedHosts).filter(isSftpCapableHost), [propHosts, loadedHosts]);
  const recentHostMap = useMemo(() => getHostRecentMap(), []);
  const filteredRemoteHosts = useMemo(() => {
    const q = hostQuery.trim().toLowerCase();
    const list = hosts.filter((h) => {
      if (hostScope === "prod" && getHostEnv(h.id) !== "prod") return false;
      if (hostScope === "recent" && !recentHostMap[String(h.id)]) return false;
      if (q) {
        const hay = `${h.alias} ${h.host} ${h.username} ${h.group_name}`.toLowerCase();
        if (!hay.includes(q)) return false;
      }
      return true;
    });
    if (hostScope === "recent") {
      return [...list].sort(
        (a, b) => (recentHostMap[String(b.id)] ?? 0) - (recentHostMap[String(a.id)] ?? 0),
      );
    }
    return list;
  }, [hosts, hostScope, hostQuery, recentHostMap]);

  const [config, setConfig] = useState<FtpConnectionConfig>(initial);
  const [siteName, setSiteName] = useState("");
  const [bookmarks, setBookmarks] = useState<FtpSiteBookmark[]>([]);
  const [bookmarkQuery, setBookmarkQuery] = useState("");
  const [activeBookmarkId, setActiveBookmarkId] = useState<string | null>(null);
  const [bookmarkBusy, setBookmarkBusy] = useState(false);
  const [password, setPassword] = useState("");
  const [remember, setRemember] = useState(false);
  const [plainApproved, setPlainApproved] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [connected, setConnected] = useState(false);
  const connectedRef = useRef(false);
  connectedRef.current = connected;
  const [sid] = useState(() => `ftp:${crypto.randomUUID()}`);

  useEffect(() => {
    return () => {
      if (connectedRef.current) {
        void Promise.resolve(ipc.sftpCancel?.(sid)).catch(() => {});
        void Promise.resolve(ipc.ftpDisconnect?.(sid)).catch(() => {});
      }
    };
  }, [sid]);

  useEffect(() => {
    let alive = true;
    void ipc
      .settingsGet("ftp.last")
      .then((s) => {
        if (!alive || !s) return;
        const c = JSON.parse(s);
        if (
          typeof c.host === "string" &&
          typeof c.username === "string" &&
          typeof c.port === "number" &&
          typeof c.tls === "boolean"
        ) {
          setConfig({ host: c.host, port: c.port, username: c.username, tls: c.tls });
        }
      })
      .catch(() => {});
    void loadFtpBookmarks()
      .then((items) => {
        if (alive) setBookmarks(items);
      })
      .catch(() => {});
    return () => {
      alive = false;
    };
  }, []);

  useEffect(() => {
    if (
      source !== "sftp" &&
      source !== "ftp" &&
      source !== "tunnels" &&
      source !== "s3" &&
      source !== "sync" &&
      !sshTabs.some((tab) => tab.id === source)
    ) {
      setSource("sftp");
      setSftpDirty(false);
    } else if (!experimental.filesAdvanced && (source === "ftp" || source === "sync")) {
      setSource(sshTabs[0]?.id ?? "sftp");
      setSftpDirty(false);
    }
  }, [source, sshTabs, experimental.filesAdvanced]);

  useEffect(() => {
    if (hosts.length > 0 && !hosts.some((h) => String(h.id) === pickedHostId)) {
      setPickedHostId(String(hosts[0].id));
    }
  }, [hosts, pickedHostId]);

  const disconnectFtpNow = async () => {
    if (busy) return;
    try {
      await ipc.sftpCancel(sid);
      await ipc.ftpDisconnect(sid);
      setConnected(false);
      setSftpDirty(false);
    } catch (e) {
      setError(String(e));
    }
  };

  const closeNow = async () => {
    if (busy) return;
    try {
      if (connected) {
        await ipc.sftpCancel(sid);
        await ipc.ftpDisconnect(sid);
        setConnected(false);
      }
      setSftpDirty(false);
      onClose();
    } catch (e) {
      setError(String(e));
    }
  };

  const connectHostInPlace = async (host: Host): Promise<string | null> => {
    const existing = useSessionStore
      .getState()
      .tabs.find((tab) => tab.kind === "ssh" && tab.hostId === host.id && tab.status === "open");
    if (existing) return existing.id;
    if (connectControllersRef.current.has(host.id)) return null;
    const controller = new AbortController();
    connectControllersRef.current.set(host.id, controller);
    setConnectingHostIds((prev) => (prev.includes(host.id) ? prev : [...prev, host.id]));
    try {
      await connectHost(host, controller.signal);
      if (!mountedRef.current) return null;
      const opened = useSessionStore
        .getState()
        .tabs.find((tab) => tab.kind === "ssh" && tab.hostId === host.id && tab.status === "open");
      return opened?.id ?? null;
    } catch (e) {
      if (!mountedRef.current || controller.signal.aborted) return null;
      const detail = e instanceof Error ? e.message : String(e);
      const label = host.alias || host.host;
      useToastStore.getState().push("error", tr(en, "sftp.failedToConnect", { label, detail }));
      return null;
    } finally {
      connectControllersRef.current.delete(host.id);
      if (mountedRef.current) {
        setConnectingHostIds((prev) => prev.filter((id) => id !== host.id));
      }
    }
  };

  const connectSavedHostNow = async (host: Host) => {
    const openedId = await connectHostInPlace(host);
    if (openedId && mountedRef.current) setSource(openedId);
  };

  const requestClose = () => {
    if (busy) return;
    if (sftpDirty) {
      setPendingLeave({ kind: "close" });
      return;
    }
    void closeNow();
  };

  const requestDisconnectFtp = () => {
    if (busy) return;
    if (sftpDirty) {
      setPendingLeave({ kind: "disconnect" });
      return;
    }
    void disconnectFtpNow();
  };

  const requestSwitchSource = (target: string) => {
    if (target === source) return;
    if (sftpDirty) {
      setPendingLeave({ kind: "source", target });
      return;
    }
    setSource(target);
  };

  const requestConnectSavedHost = (host: Host) => {
    if (sftpDirty) {
      setPendingLeave({ kind: "connectHost", host });
      return;
    }
    void connectSavedHostNow(host);
  };

  const confirmPendingLeave = () => {
    const action = pendingLeave;
    setPendingLeave(null);
    setSftpDirty(false);
    setDiscardVersion((v) => v + 1);
    if (!action) return;
    if (action.kind === "close") void closeNow();
    else if (action.kind === "disconnect") void disconnectFtpNow();
    else if (action.kind === "connectHost") void connectSavedHostNow(action.host);
    else setSource(action.target);
  };

  const requestCloseRef = useRef(requestClose);
  requestCloseRef.current = requestClose;

  useEffect(() => {
    if (!visible) return;
    const onKey = (e: KeyboardEvent) => {
      const target = e.target instanceof HTMLElement ? e.target : null;
      const inEditable = Boolean(
        target &&
          (target.tagName === "INPUT" ||
            target.tagName === "TEXTAREA" ||
            target.tagName === "SELECT" ||
            target.isContentEditable ||
            target.closest(".xterm")),
      );
      if (
        e.key === "Escape" &&
        !busy &&
        !inEditable &&
        !e.defaultPrevented &&
        !e.isComposing &&
        !hasVisibleDialog()
      ) {
        e.preventDefault();
        requestCloseRef.current();
      }
    };
    document.addEventListener("keydown", onKey);
    return () => document.removeEventListener("keydown", onKey);
  }, [busy, visible]);

  const handleSaveBookmark = async () => {
    if (busy || bookmarkBusy || !config.host.trim()) return;
    setBookmarkBusy(true);
    setError("");
    try {
      const normalized: FtpConnectionConfig = {
        host: config.host.trim(),
        port: Number(config.port) || 21,
        username: config.username,
        tls: config.tls,
      };
      const { list, saved } = upsertFtpBookmark(bookmarks, {
        id: activeBookmarkId,
        name: siteName,
        config: normalized,
      });
      const persisted = await saveFtpBookmarks(list);
      // Passwords are NEVER stored in settings; only persisted in OS keychain when explicitly enabled.
      if (remember && password && typeof ipc.secretSet === "function") {
        await ipc.secretSet(ftpSecretKey(normalized), password);
      }
      setBookmarks(persisted);
      setActiveBookmarkId(saved.id);
      setSiteName(saved.name);
      useToastStore.getState().push("success", tr(en, "sftp.savedFtpSite", { name: saved.name }));
    } catch (e) {
      setError(String(e));
    } finally {
      setBookmarkBusy(false);
    }
  };

  const handleSelectBookmark = (bm: FtpSiteBookmark) => {
    if (busy) return;
    setConfig({ host: bm.host, port: bm.port, username: bm.username, tls: bm.tls });
    setSiteName(bm.name);
    setActiveBookmarkId(bm.id);
    setPassword("");
    setPlainApproved(false);
    setError("");
  };

  const handleDeleteBookmark = async (bm: FtpSiteBookmark) => {
    if (busy || bookmarkBusy) return;
    setBookmarkBusy(true);
    try {
      const next = await saveFtpBookmarks(removeFtpBookmark(bookmarks, bm.id));
      setBookmarks(next);
      if (activeBookmarkId === bm.id) {
        setActiveBookmarkId(null);
      }
      useToastStore.getState().push("success", tr(en, "sftp.removedSite", { name: bm.name }));
    } catch (e) {
      setError(String(e));
    } finally {
      setBookmarkBusy(false);
    }
  };

  const connect = async () => {
    if (busy) return;
    setBusy(true);
    setError("");
    const key = ftpSecretKey(config);
    try {
      const secret = password || (await ipc.secretGet(key)) || "";
      await ipc.ftpConnect(sid, config, secret);
      // Configuration persists; passwords only enter the OS credential store with explicit consent.
      try {
        await ipc.settingsSet("ftp.last", JSON.stringify(config));
        if (remember && password) await ipc.secretSet(key, password);
      } catch (e) {
        setError(tr(en, "sftp.connectedButFailedToSave", { error: String(e) }));
      }
      setPassword("");
      setConnected(true);
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  };

  const activeSsh =
    source !== "sftp" && source !== "ftp" && source !== "tunnels" && source !== "sync"
      ? sshTabs.find((tab) => tab.id === source)
      : undefined;
  const activeLoginUser = activeSsh
    ? (activeSsh.quick?.username ?? hosts.find((h) => h.id === activeSsh.hostId)?.username)
    : undefined;
  const isDualMode = source === "sftp" || Boolean(activeSsh);

  const pickedHost = hosts.find((h) => String(h.id) === pickedHostId) ?? hosts[0];
  const hostSelectOptions = useMemo(
    () =>
      hosts.map((h) => {
        const isOpen = sshTabs.some((tab) => tab.hostId === h.id);
        return {
          value: String(h.id),
          label: `${isOpen ? "● " : ""}${h.alias || h.host} · ${h.username}@${h.host}`,
        };
      }),
    [hosts, sshTabs],
  );

  const statusLabel =
    source === "tunnels"
      ? t("files.tunnels")
      : source === "sync"
        ? t("files.sync")
        : activeSsh
          ? `SFTP · ${activeSsh.title}`
          : source === "sftp"
            ? t("filesMgr.dualTab")
            : connected
              ? config.tls
                ? `FTPS · ${config.host}`
                : `FTP · ${config.host}`
              : "FTP / FTPS";
  const statusLive = Boolean(activeSsh || (source === "ftp" && connected));

  return (
    <main
      aria-label={tr(en, "sftp.filesTunnels")}
      className="ops-workspace conch-surface-canvas flex min-h-0 min-w-0 flex-1 flex-col text-sm"
    >
      <PageHeader
        title={t("files.title")}
        icon={<Folder size={14} />}
        onBack={requestClose}
        backLabel={t("settings.back")}
        backDisabled={busy}
        status={
          statusLive ? (
            <span className="inline-flex min-w-0 items-center gap-1.5 rounded-full border border-ok/30 bg-ok/10 px-2.5 py-0.5 font-mono text-[10.5px] text-ok">
              <span aria-hidden="true" className="h-1.5 w-1.5 shrink-0 rounded-full bg-ok" />
              <span className="truncate">{statusLabel}</span>
            </span>
          ) : undefined
        }
        tabs={
          <div className="ui-header-tabs files-source-tabs" role="group" aria-label={t("files.sources")}>
            <button
              type="button"
              aria-pressed={isDualMode}
              onClick={() => requestSwitchSource(sshTabs[0]?.id ?? "sftp")}
              className="ui-header-tab"
            >
              <span>{t("filesMgr.dualTab")}</span>
            </button>
            {experimental.filesAdvanced && (
              <button
                type="button"
                aria-pressed={source === "ftp"}
                onClick={() => requestSwitchSource("ftp")}
                className="ui-header-tab"
              >
                <span>{t("files.ftp")}</span>
                {connected && <span aria-hidden="true" className="h-1.5 w-1.5 shrink-0 rounded-full bg-ok" />}
              </button>
            )}
            <button
              type="button"
              aria-pressed={source === "tunnels"}
              onClick={() => requestSwitchSource("tunnels")}
              className="ui-header-tab"
            >
              <span>{t("files.tunnels")}</span>
            </button>
            <button
              type="button"
              aria-pressed={source === "s3"}
              onClick={() => requestSwitchSource("s3")}
              className="ui-header-tab"
            >
              <span>S3 / MinIO</span>
            </button>
            {experimental.filesAdvanced && (
              <button
                type="button"
                aria-pressed={source === "sync"}
                onClick={() => requestSwitchSource("sync")}
                className="ui-header-tab"
              >
                <span>{t("files.sync")}</span>
              </button>
            )}
          </div>
        }
        actions={
          <div className="flex min-w-0 items-center gap-1.5">
            {sshTabs.length === 1 && (
              <button
                type="button"
                aria-pressed={source === sshTabs[0].id}
                onClick={() => requestSwitchSource(sshTabs[0].id)}
                className={`ui-btn ui-btn-sm ${source === sshTabs[0].id ? "ui-btn-secondary text-white" : "ui-btn-ghost"}`}
              >
                <span aria-hidden="true" className="h-1.5 w-1.5 shrink-0 rounded-full bg-ok" />
                <span className="max-w-[110px] truncate">{sshTabs[0].title}</span>
              </button>
            )}
            {sshTabs.length > 1 && (
              <div className="w-[148px] shrink-0">
                <Select
                  aria-label={t("files.sources")}
                  value={sshTabs.some((tab) => tab.id === source) ? source : sshTabs[0].id}
                  onValueChange={(next) => requestSwitchSource(next)}
                  options={sshTabs.map((tab) => ({ value: tab.id, label: tab.title }))}
                  className="!h-7 !py-0.5 !text-[11px]"
                />
              </div>
            )}
            {source === "ftp" && connected && (
              <button
                type="button"
                disabled={busy}
                onClick={requestDisconnectFtp}
                className="ui-btn ui-btn-secondary"
              >
                {tr(en, "sftp.disconnectFtp")}
              </button>
            )}
          </div>
        }
      />

      <div className="flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden">
        {source === "s3" ? (
          <ObjectStoragePanel sshHosts={hosts.filter((h) => !h.protocol || h.protocol === "ssh")} />
        ) : source === "tunnels" ? (
          <TunnelManagerPanel
            hosts={hosts}
            onConnectHost={connectHostInPlace}
            connectingHostIds={connectingHostIds}
          />
        ) : source === "sync" ? (
          <SftpSyncPanel
            hosts={hosts}
            onConnectHost={connectHostInPlace}
            connectingHostIds={connectingHostIds}
          />
        ) : activeSsh ? (
          <div className="flex min-h-0 flex-1 flex-col">
            {hosts.length > 0 && (
              <div className="flex shrink-0 flex-wrap items-center justify-end gap-2 border-b border-edge bg-sidebar/40 px-3 py-1.5 text-xs">
                <div className="flex items-center gap-1.5">
                  <Select
                    aria-label={t("filesMgr.selectHostPlaceholder")}
                    value={pickedHostId}
                    onValueChange={setPickedHostId}
                    options={hostSelectOptions}
                    className="h-7 min-w-[210px] text-xs"
                  />
                  <button
                    type="button"
                    disabled={!pickedHost || connectingHostIds.includes(pickedHost.id)}
                    onClick={() => pickedHost && requestConnectSavedHost(pickedHost)}
                    className="ui-btn ui-btn-secondary ui-btn-sm"
                  >
                    {pickedHost && connectingHostIds.includes(pickedHost.id) ? (
                      <Loader2 size={11} className="animate-spin" aria-hidden="true" />
                    ) : (
                      <PlugZap size={11} aria-hidden="true" />
                    )}
                    {t("filesMgr.switchHost")}
                  </button>
                </div>
              </div>
            )}
            <SftpPanel
              key={activeSsh.sessionId}
              sid={activeSsh.sessionId}
              loginUser={activeLoginUser}
              initialPath={activeSsh.sftpPath}
              onPathChange={(path) => useSessionStore.getState().updateTab(activeSsh.id, { sftpPath: path })}
              onDirtyChange={setSftpDirty}
              discardVersion={discardVersion}
              layout="full"
              defaultDualPane
              visible
              connected={activeSsh.status === "open"}
              onClose={requestClose}
            />
          </div>
        ) : source === "sftp" ? (
          <div className="files-canvas flex min-h-0 flex-1 flex-col overflow-hidden">
            <div className="grid min-h-0 flex-1 grid-cols-1 grid-rows-2 overflow-hidden lg:grid-cols-2 lg:grid-rows-1 files-dual-grid">
              <LocalFilesPane variant="card" />

              <section
                aria-label={t("filesMgr.remotePane")}
                className="files-pane-card flex min-h-0 min-w-0 flex-1 flex-col text-xs"
              >
                <div className="flex h-11 shrink-0 items-center justify-between gap-2 border-b border-white/[0.07] px-3.5">
                  <div className="flex items-center gap-2">
                    <Server size={14} className="shrink-0 text-accent/80" aria-hidden="true" />
                    <span className="text-[13px] font-medium text-neutral-100">
                      {t("filesMgr.remotePane")}
                    </span>
                    <span className="rounded-full border border-white/[0.08] bg-white/[0.04] px-2 py-0.5 text-[10.5px] tabular-nums text-neutral-300">
                      {filteredRemoteHosts.length}
                    </span>
                  </div>

                  <div className="flex items-center gap-1.5">
                    {hostSearchOpen ? (
                      <div className="relative w-40">
                        <Search
                          size={12}
                          className="pointer-events-none absolute top-1/2 left-2.5 -translate-y-1/2 text-weak"
                          aria-hidden="true"
                        />
                        <input
                          autoFocus
                          type="text"
                          value={hostQuery}
                          onChange={(e) => setHostQuery(e.target.value)}
                          onKeyDown={(e) => {
                            if (e.key === "Escape") {
                              e.stopPropagation();
                              setHostQuery("");
                              setHostSearchOpen(false);
                              requestAnimationFrame(() => hostSearchTriggerRef.current?.focus());
                            }
                          }}
                          placeholder={t("filesMgr.searchHostsPlaceholder")}
                          aria-label={t("filesMgr.searchHostsPlaceholder")}
                          className="conch-input-glass h-7 w-full rounded-lg pr-6 pl-7 text-[11.5px] text-neutral-100 placeholder:text-weak"
                        />
                        <button
                          type="button"
                          aria-label={tr(en, "common.clearSearch")}
                          onClick={() => {
                            setHostQuery("");
                            setHostSearchOpen(false);
                            requestAnimationFrame(() => hostSearchTriggerRef.current?.focus());
                          }}
                          className="absolute top-1/2 right-1 flex h-5 w-5 -translate-y-1/2 items-center justify-center rounded text-weak hover:text-white"
                        >
                          <X size={11} aria-hidden="true" />
                        </button>
                      </div>
                    ) : (
                      <button
                        ref={hostSearchTriggerRef}
                        type="button"
                        aria-label={t("filesMgr.searchHostsPlaceholder")}
                        title={t("filesMgr.searchHostsPlaceholder")}
                        onClick={() => setHostSearchOpen(true)}
                        className="ui-icon-btn ui-icon-btn-sm"
                      >
                        <Search size={13} aria-hidden="true" />
                      </button>
                    )}
                  </div>
                </div>

                <div className="flex shrink-0 items-center justify-between gap-2 border-b border-white/[0.06] px-3.5 py-2">
                  <div className="ui-segmented" role="group" aria-label={t("filesMgr.remotePane")}>
                    {(
                      [
                        { id: "all", label: t("filesMgr.filterAllHosts") },
                        { id: "prod", label: t("filesMgr.filterProdHosts") },
                        { id: "recent", label: t("filesMgr.filterRecentHosts") },
                      ] as const
                    ).map((item) => (
                      <button
                        key={item.id}
                        type="button"
                        aria-pressed={hostScope === item.id}
                        onClick={() => setHostScope(item.id)}
                        className="ui-segmented-item"
                      >
                        {item.label}
                      </button>
                    ))}
                  </div>
                </div>

                <div
                  className="min-h-0 flex-1 overflow-y-auto"
                  role="group"
                  aria-label={tr(en, "sftp.savedHostsForOneClick")}
                >
                  {hosts.length === 0 ? (
                    <div className="flex h-full flex-col items-center justify-center gap-3 px-4 text-center">
                      <Server size={22} className="text-weak/70" aria-hidden="true" />
                      <p className="text-xs text-weak">{t("filesMgr.noSavedHosts")}</p>
                      {onOpenHostManager && (
                        <button
                          type="button"
                          onClick={onOpenHostManager}
                          className="ui-btn ui-btn-primary ui-btn-sm"
                        >
                          <Plus size={12} aria-hidden="true" />
                          {t("hosts.newHost")}
                        </button>
                      )}
                    </div>
                  ) : filteredRemoteHosts.length === 0 ? (
                    <div className="flex h-full flex-col items-center justify-center px-4 text-center">
                      <p className="text-xs text-weak">{t("filesMgr.noMatchingHosts")}</p>
                    </div>
                  ) : (
                    <div>
                      {filteredRemoteHosts.map((h, idx) => {
                        const isConnecting = connectingHostIds.includes(h.id);
                        const isOpen = sshTabs.some((tab) => tab.hostId === h.id);
                        const isSelected =
                          String(h.id) === pickedHostId ||
                          (!filteredRemoteHosts.some((x) => String(x.id) === pickedHostId) && idx === 0);
                        const env = getHostEnv(h.id);
                        const hostTitle = h.alias || h.host;
                        // Preserve trailing host identifier (e.g. -01, -prod-2) on narrow viewports
                        const tailLen = hostTitle.length > 14 ? 6 : 0;
                        const headTitle = tailLen ? hostTitle.slice(0, -tailLen) : hostTitle;
                        const tailTitle = tailLen ? hostTitle.slice(-tailLen) : "";
                        return (
                          <div key={h.id} data-active={isSelected} className="files-host-row group">
                            <button
                              type="button"
                              aria-pressed={isSelected}
                              title={hostTitle}
                              onClick={() => setPickedHostId(String(h.id))}
                              onDoubleClick={() => requestConnectSavedHost(h)}
                              className="flex min-w-0 flex-1 items-center gap-3 py-1 text-left"
                            >
                              <span aria-hidden="true" className={`hm-dot ${isOpen ? "is-online" : ""}`} />
                              <div className="min-w-0 flex-1">
                                <div className="flex min-w-0 items-baseline text-[13px] font-medium text-neutral-100">
                                  <span className="min-w-0 truncate">{headTitle}</span>
                                  {tailTitle && <span className="shrink-0">{tailTitle}</span>}
                                </div>
                                <div className="mt-0.5 truncate font-mono text-[11px] text-weak">
                                  {isConnecting
                                    ? tr(en, "sftp.connecting")
                                    : `${h.username}@${h.host}${h.port !== 22 ? `:${h.port}` : ""}`}
                                </div>
                              </div>
                              {env && (
                                <span
                                  className={`shrink-0 text-[11px] font-medium ${ENV_TEXT_CLASS[env] ?? "text-weak"}`}
                                >
                                  {t(ENV_SHORT_KEY[env])}
                                </span>
                              )}
                            </button>
                            <button
                              type="button"
                              aria-label={`${t("shell.connect")} ${hostTitle}`}
                              disabled={isConnecting}
                              onClick={() => {
                                setPickedHostId(String(h.id));
                                requestConnectSavedHost(h);
                              }}
                              className={`ui-btn ui-btn-sm shrink-0 ${
                                isSelected
                                  ? "ui-btn-primary"
                                  : "ui-btn-secondary opacity-0 transition-opacity group-hover:opacity-100 focus:opacity-100"
                              }`}
                            >
                              {isConnecting ? (
                                <Loader2 size={11} className="animate-spin" aria-hidden="true" />
                              ) : null}
                              {t("shell.connect")}
                            </button>
                          </div>
                        );
                      })}
                    </div>
                  )}
                </div>
              </section>
            </div>

            {/* Unified Bottom Transfer Tray */}
            <div className="files-transfer-tray flex h-11 shrink-0 items-center justify-between gap-3 px-4 text-xs">
              <div className="flex min-w-0 items-center gap-2.5">
                <ArrowLeftRight size={14} className="shrink-0 text-weak" aria-hidden="true" />
                <span className="shrink-0 font-medium text-neutral-200">{t("filesMgr.trayTitle")}</span>
              </div>
              <div className="flex shrink-0 items-center gap-2">
                <button
                  type="button"
                  disabled
                  aria-label={tr(en, "sftp.uploadSelectedLocalFilesTo")}
                  className="ui-btn ui-btn-secondary ui-btn-sm"
                >
                  <span>{t("filesMgr.trayUpload")}</span>
                  <ArrowRight size={12} aria-hidden="true" />
                </button>
                <button
                  type="button"
                  disabled
                  aria-label={tr(en, "sftp.downloadSelectedRemoteFilesTo")}
                  className="ui-btn ui-btn-secondary ui-btn-sm"
                >
                  <ArrowLeft size={12} aria-hidden="true" />
                  <span>{t("filesMgr.trayDownload")}</span>
                </button>
              </div>
            </div>
          </div>
        ) : connected ? (
          <div className="flex min-h-0 flex-1 flex-col">
            <SftpPanel
              sid={sid}
              layout="full"
              visible
              connected
              protocol={config.tls ? "FTPS (TLS)" : tr(en, "sftp.ftpPlain")}
              onDirtyChange={setSftpDirty}
              onClose={requestClose}
            />
          </div>
        ) : (
          <div className="files-canvas flex min-h-0 flex-1 flex-col gap-3 overflow-hidden p-3 text-xs lg:flex-row">
            {/* Left Saved FTP/FTPS Sites Rail */}
            <section
              aria-label={tr(en, "sftp.savedFtpSites")}
              className="files-pane-card flex min-h-0 w-full shrink-0 flex-col lg:w-[320px] xl:w-[350px]"
            >
              <div className="flex h-11 shrink-0 items-center justify-between gap-2 border-b border-white/[0.07] px-3.5">
                <div className="flex items-center gap-2">
                  <Bookmark size={14} className="shrink-0 text-accent/90" aria-hidden="true" />
                  <span className="text-[13px] font-medium text-neutral-100">
                    {tr(en, "sftp.savedSites")}
                  </span>
                  <span className="rounded-full border border-white/[0.08] bg-white/[0.04] px-2 py-0.5 text-[10.5px] tabular-nums text-neutral-300">
                    {bookmarks.length}
                  </span>
                </div>
                <button
                  type="button"
                  disabled={busy}
                  onClick={() => {
                    setActiveBookmarkId(null);
                    setSiteName("");
                    setConfig(initial);
                    setPassword("");
                    setPlainApproved(false);
                    setError("");
                  }}
                  className="ui-btn ui-btn-secondary ui-btn-sm"
                >
                  <Plus size={12} aria-hidden="true" />
                  {t("ftpUi.newSite")}
                </button>
              </div>

              {bookmarks.length > 0 && (
                <div className="shrink-0 border-b border-white/[0.06] px-3 py-2">
                  <div className="relative flex items-center">
                    <Search
                      size={12}
                      aria-hidden="true"
                      className="pointer-events-none absolute left-2.5 text-weak"
                    />
                    <input
                      type="text"
                      value={bookmarkQuery}
                      onChange={(e) => setBookmarkQuery(e.target.value)}
                      placeholder={t("ftpUi.searchPlaceholder")}
                      className="conch-input-glass h-[28px] w-full rounded-lg pr-2.5 pl-7 text-[11.5px] text-neutral-100 placeholder:text-weak"
                    />
                  </div>
                </div>
              )}

              <div className="min-h-0 flex-1 overflow-y-auto p-3">
                {bookmarks.length === 0 ? (
                  <div className="flex h-full flex-col items-center justify-center px-4 py-8 text-center">
                    <div className="flex h-10 w-10 items-center justify-center rounded-xl border border-white/[0.08] bg-white/[0.03] text-weak">
                      <Bookmark size={18} aria-hidden="true" />
                    </div>
                    <p className="mt-3 text-[12.5px] font-medium text-neutral-200">
                      {tr(en, "sftp.savedSites")}
                    </p>
                  </div>
                ) : (
                  <div className="space-y-1.5">
                    {bookmarks
                      .filter((bm) => {
                        const q = bookmarkQuery.trim().toLowerCase();
                        if (!q) return true;
                        return `${bm.name} ${bm.host} ${bm.username}`.toLowerCase().includes(q);
                      })
                      .map((bm) => {
                        const isActive =
                          activeBookmarkId === bm.id ||
                          (config.host === bm.host &&
                            config.port === bm.port &&
                            config.username === bm.username &&
                            config.tls === bm.tls);
                        return (
                          <div key={bm.id} data-active={isActive} className="files-host-row group">
                            <button
                              type="button"
                              aria-pressed={isActive}
                              className="flex min-w-0 flex-1 items-center gap-2 py-1 text-left"
                              onClick={() => handleSelectBookmark(bm)}
                            >
                              {bm.tls ? (
                                <ShieldCheck size={14} className="shrink-0 text-ok" aria-hidden="true" />
                              ) : (
                                <ShieldAlert size={14} className="shrink-0 text-warn" aria-hidden="true" />
                              )}
                              <div className="min-w-0 flex-1">
                                <div className="truncate text-[12.5px] font-medium text-neutral-100">
                                  {bm.name}
                                </div>
                                <div className="mt-0.5 truncate font-mono text-[10.5px] text-weak">
                                  {bm.username ? `${bm.username}@` : ""}
                                  {bm.host}:{bm.port}
                                </div>
                              </div>
                              <span
                                className={`shrink-0 font-mono text-[10px] font-medium ${bm.tls ? "text-ok/90" : "text-warn/90"}`}
                              >
                                {bm.tls ? "FTPS" : "FTP"}
                              </span>
                            </button>
                            <button
                              type="button"
                              disabled={busy || bookmarkBusy}
                              aria-label={tr(en, "sftp.deleteSite", { name: bm.name })}
                              title={tr(en, "sftp.deleteSavedSite")}
                              onClick={(e) => {
                                e.stopPropagation();
                                void handleDeleteBookmark(bm);
                              }}
                              className="ui-icon-btn ui-icon-btn-sm opacity-0 transition-opacity hover:text-danger group-hover:opacity-100 focus:opacity-100"
                            >
                              <Trash2 size={12} aria-hidden="true" />
                            </button>
                          </div>
                        );
                      })}
                  </div>
                )}
              </div>
            </section>

            {/* Right Full-Height Site Connection Configuration Pane */}
            <form
              className="files-pane-card flex min-h-0 min-w-0 flex-1 flex-col"
              onSubmit={(e) => {
                e.preventDefault();
                void connect();
              }}
            >
              <div className="flex h-11 shrink-0 items-center justify-between gap-3 border-b border-white/[0.07] px-5">
                <div className="flex min-w-0 items-center gap-2">
                  {config.tls ? (
                    <ShieldCheck size={14} className="shrink-0 text-accent/90" aria-hidden="true" />
                  ) : (
                    <HardDrive size={14} className="shrink-0 text-warn" aria-hidden="true" />
                  )}
                  <span className="truncate text-[13px] font-medium text-neutral-100">
                    {siteName.trim() || tr(en, "sftp.ftpFtpsConnection")}
                  </span>
                </div>
                <span
                  className={`inline-flex shrink-0 items-center gap-1.5 rounded-full border px-2.5 py-0.5 text-[10.5px] font-medium ${config.tls ? "border-ok/30 bg-ok/10 text-ok" : "border-warn/30 bg-warn/15 text-warn"}`}
                >
                  <span
                    aria-hidden="true"
                    className={`h-1.5 w-1.5 rounded-full ${config.tls ? "bg-ok" : "bg-warn"}`}
                  />
                  {config.tls ? tr(en, "sftp.tlsEncrypted") : tr(en, "sftp.plaintext")}
                </span>
              </div>

              <div className="min-h-0 flex-1 overflow-y-auto px-6 py-5">
                <div className="max-w-2xl space-y-5">
                  {error && (
                    <p
                      role="alert"
                      className="rounded-lg border border-danger/35 bg-danger/10 px-3 py-2 text-xs break-words text-danger"
                    >
                      {error}
                    </p>
                  )}

                  <div className="grid gap-4 sm:grid-cols-2">
                    <label className="block text-xs text-neutral-200">
                      <span className="mb-1.5 block text-[11px] font-medium text-neutral-300">
                        {tr(en, "sftp.protocol")}
                      </span>
                      <Select
                        aria-label={tr(en, "sftp.protocol")}
                        className="w-full"
                        value={config.tls ? "ftps" : "ftp"}
                        disabled={busy}
                        onValueChange={(value) => {
                          setConfig({ ...config, tls: value === "ftps" });
                          setPlainApproved(false);
                        }}
                        options={[
                          {
                            value: "ftps",
                            label: tr(en, "sftp.ftpsExplicitTlsRecommended"),
                          },
                          { value: "ftp", label: tr(en, "sftp.ftpPlaintext") },
                        ]}
                      />
                    </label>
                    <label className="block text-xs text-neutral-200">
                      <span className="mb-1.5 block text-[11px] font-medium text-neutral-300">
                        {tr(en, "sftp.siteNameOptional")}
                      </span>
                      <div className="relative flex items-center">
                        <Tag
                          size={13}
                          className="pointer-events-none absolute left-2.5 text-weak"
                          aria-hidden="true"
                        />
                        <input
                          className={field}
                          disabled={busy}
                          value={siteName}
                          placeholder={tr(en, "sftp.eGProdAssetsCdn")}
                          onChange={(e) => setSiteName(e.target.value)}
                        />
                      </div>
                    </label>
                  </div>

                  <div className="grid gap-4 sm:grid-cols-[minmax(0,3fr)_minmax(110px,1fr)]">
                    <label className="block text-xs text-neutral-200">
                      <span className="mb-1.5 block text-[11px] font-medium text-neutral-300">
                        {tr(en, "common.host")}
                      </span>
                      <div className="relative flex items-center">
                        <Globe
                          size={13}
                          className="pointer-events-none absolute left-2.5 text-weak"
                          aria-hidden="true"
                        />
                        <input
                          className={`${field} font-mono`}
                          required
                          disabled={busy}
                          value={config.host}
                          placeholder="files.example.com"
                          onChange={(e) => setConfig({ ...config, host: e.target.value.trim() })}
                        />
                      </div>
                    </label>
                    <label className="block text-xs text-neutral-200">
                      <span className="mb-1.5 block text-[11px] font-medium text-neutral-300">
                        {tr(en, "common.port")}
                      </span>
                      <div className="relative flex items-center">
                        <Hash
                          size={13}
                          className="pointer-events-none absolute left-2.5 text-weak"
                          aria-hidden="true"
                        />
                        <input
                          className={`${field} font-mono tabular-nums`}
                          required
                          disabled={busy}
                          type="number"
                          min="1"
                          max="65535"
                          value={config.port}
                          onChange={(e) => setConfig({ ...config, port: Number(e.target.value) })}
                        />
                      </div>
                    </label>
                  </div>

                  <div className="grid gap-4 sm:grid-cols-2">
                    <label className="block text-xs text-neutral-200">
                      <span className="mb-1.5 block text-[11px] font-medium text-neutral-300">
                        {tr(en, "sftp.username")}
                      </span>
                      <div className="relative flex items-center">
                        <User
                          size={13}
                          className="pointer-events-none absolute left-2.5 text-weak"
                          aria-hidden="true"
                        />
                        <input
                          className={field}
                          required
                          disabled={busy}
                          value={config.username}
                          onChange={(e) => setConfig({ ...config, username: e.target.value })}
                        />
                      </div>
                    </label>
                    <label className="block text-xs text-neutral-200">
                      <span className="mb-1.5 block text-[11px] font-medium text-neutral-300">
                        {tr(en, "common.password")}
                      </span>
                      <div className="relative flex items-center">
                        <KeyRound
                          size={13}
                          className="pointer-events-none absolute left-2.5 text-weak"
                          aria-hidden="true"
                        />
                        <input
                          className={field}
                          type="password"
                          autoComplete="off"
                          disabled={busy}
                          value={password}
                          placeholder={tr(en, "sftp.leaveBlankToUseSaved")}
                          onChange={(e) => setPassword(e.target.value)}
                        />
                      </div>
                    </label>
                  </div>

                  <div className="space-y-2.5 pt-1">
                    <label className="flex cursor-pointer items-center justify-between gap-3 rounded-lg border border-white/[0.07] bg-white/[0.025] px-3.5 py-2.5 text-xs text-neutral-200 transition-colors hover:border-white/[0.14]">
                      <span>{tr(en, "sftp.savePasswordToOsKeychain")}</span>
                      <input
                        type="checkbox"
                        className="conch-switch"
                        checked={remember}
                        disabled={busy}
                        onChange={(e) => setRemember(e.target.checked)}
                      />
                    </label>
                    {!config.tls && (
                      <label className="flex cursor-pointer items-center justify-between gap-3 rounded-lg border border-warn/30 bg-warn/10 px-3.5 py-2.5 text-xs text-warn transition-colors hover:border-warn/45">
                        <span className="flex items-center gap-2">
                          <ShieldAlert size={14} className="shrink-0" aria-hidden="true" />
                          <span>{tr(en, "sftp.iUnderstandFtpTransmitsPasswords")}</span>
                        </span>
                        <input
                          type="checkbox"
                          className="conch-switch conch-switch-warn"
                          checked={plainApproved}
                          disabled={busy}
                          onChange={(e) => setPlainApproved(e.target.checked)}
                        />
                      </label>
                    )}
                  </div>
                </div>
              </div>

              <div className="flex shrink-0 flex-wrap items-center justify-between gap-2.5 border-t border-white/[0.07] bg-white/[0.015] px-6 py-3">
                <button
                  type="button"
                  disabled={busy || bookmarkBusy || !config.host.trim()}
                  onClick={() => void handleSaveBookmark()}
                  className={secondaryBtn}
                >
                  <BookmarkPlus size={13} aria-hidden="true" />
                  {tr(en, "sftp.saveSite")}
                </button>
                <div className="flex items-center gap-2">
                  <button
                    type="button"
                    disabled={busy}
                    className="ui-btn ui-btn-ghost"
                    onClick={requestClose}
                  >
                    {tr(en, "common.cancel")}
                  </button>
                  <button disabled={busy || (!config.tls && !plainApproved)} className={primaryBtn}>
                    {busy ? tr(en, "sftp.connecting2") : tr(en, "common.connect")}
                  </button>
                </div>
              </div>
            </form>
          </div>
        )}
      </div>
      {pendingLeave && (
        <ConfirmDialog
          title={tr(en, "sftp.unsavedRemoteEdits")}
          message={tr(en, "sftp.leavingNowWillCloseThe")}
          confirmLabel={tr(en, "sftp.discardLeave")}
          onConfirm={confirmPendingLeave}
          onCancel={() => setPendingLeave(null)}
        />
      )}
    </main>
  );
}
