import { lazy, Suspense, useEffect, useId, useMemo, useRef, useState } from "react";
import { useStore } from "zustand";
import { ArrowLeft, ArrowRight, Folder, X } from "lucide-react";
import { TransferQueue } from "./TransferQueue";
const RemoteEditor = lazy(() => import("./RemoteEditor").then((m) => ({ default: m.RemoteEditor })));
import { LocalFilesPane, joinLocalPath } from "./LocalFilesPane";
import { SftpContextMenu } from "./SftpContextMenu";
import { SftpQuickLook } from "./SftpQuickLook";
import { SftpToolbar } from "./SftpToolbar";
import { SftpDialogs, SftpSelectionBar } from "./SftpDialogs";
import { SftpGrepDrawer } from "./SftpGrepDrawer";
import { SftpFileTable } from "./SftpFileTable";
import { SftpStatusBar } from "./SftpStatusBar";
import { SftpLargeFilesModal } from "./SftpLargeFilesModal";
import { SftpOsc7WizardModal } from "./SftpOsc7WizardModal";
import { createSftpPanelStore } from "./sftpPanelStore";
import { isArchiveFile, joinRemotePath, sftpBtn, sftpPrimaryMini } from "./sftpShared";
import { readLastTerminalDirectory, readShellState } from "../../lib/terminalContext";
import { useDockResize } from "../useDockResize";
import { ipc } from "../../lib/ipc";
import {
  parityV2Ipc,
  type ExternalEditSession,
  type ExternalEditSyncEvent,
  type ExternalEditorKind,
} from "../../lib/parityV2Ipc";
import { shellParityIpc } from "../../lib/shellParityIpc";
import { useToastStore } from "../../stores/toast";
import { translate, useI18n } from "../../lib/i18n";
import { flushEditorDrafts } from "../../lib/editorDrafts";
import { clearSessionTabs, getSessionTabs } from "../../lib/remoteEditorTabs";
import { askAi } from "../../lib/agent/askAi";
import { sortAndFilterEntries, type SftpSortKey } from "../../lib/sftpUtils";
import type { RemoteEntry, SftpTransportStatus, TransferDirection } from "../../lib/types";

export function SftpPanel({
  sid,
  initialPath,
  onPathChange,
  onDirtyChange,
  discardVersion = 0,
  loginUser,
  visible,
  connected,
  onClose,
  protocol = "SFTP",
  layout = "side",
  defaultDualPane = false,
}: {
  initialPath?: string;
  onPathChange?: (path: string) => void;
  onDirtyChange?: (dirty: boolean) => void;
  discardVersion?: number;
  sid: string;
  loginUser?: string;
  visible: boolean;
  connected: boolean;
  onClose: () => void;
  protocol?: string;
  layout?: "side" | "bottom" | "full";
  defaultDualPane?: boolean;
}) {
  const { t, en } = useI18n();
  const isWide = layout === "bottom" || layout === "full";
  const contentId = useId();
  const isFtp = sid.startsWith("ftp:");
  const [store] = useState(() => createSftpPanelStore({ isFtp, initialPath, defaultDualPane }));
  const {
    view,
    setView,
    transferActive,
    setTransferActive,
    cancelRequested,
    setCancelRequested,
    jobs,
    setJobs,
    queueSummary,
    setQueueSummary,
    drafts,
    setDrafts,
    conflict,
    setConflict,
    fileUser,
    setFileUser,
    users,
    setUsers,
    accountsBusy,
    setAccountsBusy,
    identityNotice,
    setIdentityNotice,
    followShell,
    setFollowShell,
    editor,
    setEditor,
    editorDirty,
    setEditorDirty,
    editorBusy,
    setEditorBusy,
    closePending,
    setClosePending,
    savingClose,
    setSavingClose,
    dropped,
    setDropped,
    directory,
    path,
    setPath,
    pathHistory,
    setPathHistory,
    selected,
    setSelected,
    quickLookEntry,
    setQuickLookEntry,
    contextMenu,
    setContextMenu,
    checkedNames,
    setCheckedNames,
    batchDeleteConfirm,
    setBatchDeleteConfirm,
    dualPane,
    setDualPane,
    localDir,
    setLocalDir,
    localSelectedPaths,
    setLocalSelectedPaths,
    localRefreshTick,
    setLocalRefreshTick,
    remoteDragOver,
    setRemoteDragOver,
    busy,
    setBusy,
    error,
    setError,
    notice,
    setNotice,
    progress,
    setProgress,
    action,
    setAction,
    newName,
    setNewName,
    chmodMode,
    setChmodMode,
    createKind,
    setCreateKind,
    createName,
    setCreateName,
    grepOpen,
    setGrepOpen,
    grepQuery,
    setGrepQuery,
    grepHits,
    setGrepHits,
    filterQuery,
    setFilterQuery,
    sortKey,
    setSortKey,
    sortDir,
    setSortDir,
    tailPreview,
    setTailPreview,
    resetForUserSwitch,
    applyDirectoryListing,
  } = useStore(store);

  const panelRef = useRef<HTMLElement>(null);
  const transferUser = fileUser ?? loginUser;
  const lastShellPath = useRef<string | null>(null);
  const dock = useDockResize(panelRef, visible && layout === "bottom", !!editor);
  const dirtyRef = useRef(false);
  const onDirtyChangeRef = useRef(onDirtyChange);
  onDirtyChangeRef.current = onDirtyChange;

  function setDirty(dirty: boolean) {
    setEditorDirty(dirty);
    if (dirtyRef.current === dirty) return;
    dirtyRef.current = dirty;
    onDirtyChangeRef.current?.(dirty);
    void ipc
      .editorSetDirty(sid, dirty)
      .catch((e) => setError(t("sftp.draftProtectionFailedKeepA", { error: String(e) })));
  }

  const lastDiscardVersionRef = useRef(discardVersion);
  useEffect(() => {
    if (discardVersion === lastDiscardVersionRef.current) return;
    lastDiscardVersionRef.current = discardVersion;
    // Parent confirmed discarding unsaved edits: synchronize RemoteEditor tabs & drafts immediately (C02)
    const openTabs = getSessionTabs(sid).tabs;
    for (const tab of openTabs) {
      const targetPath = tab.original?.path;
      const scope = tab.key.includes("\0") ? tab.key.split("\0")[0] || undefined : undefined;
      if (targetPath && typeof ipc.editorDraftDelete === "function") {
        void ipc.editorDraftDelete(sid, targetPath, scope).catch(() => {});
      }
    }
    clearSessionTabs(sid);
    setClosePending(false);
    setEditor(null);
    setDirty(false);
  }, [discardVersion, sid]);

  useEffect(
    () => () => {
      if (dirtyRef.current) {
        dirtyRef.current = false;
        onDirtyChangeRef.current?.(false);
        void ipc.editorSetDirty(sid, false).catch(() => {});
      }
    },
    [sid],
  );

  const closeChoiceRef = useRef<HTMLButtonElement>(null);
  useEffect(() => {
    if (closePending) closeChoiceRef.current?.focus();
  }, [closePending]);

  function continueEditing() {
    setClosePending(false);
    requestAnimationFrame(() =>
      panelRef.current?.querySelector<HTMLTextAreaElement>("[data-remote-editor] textarea")?.focus(),
    );
  }

  async function keepAndClose() {
    if (savingClose) return;
    setSavingClose(true);
    setError("");
    try {
      await flushEditorDrafts(sid);
      setClosePending(false);
      setEditor(null);
      setDirty(false);
      onClose();
    } catch (e) {
      setError(String(e));
    } finally {
      setSavingClose(false);
    }
  }

  const [largeFilesOpen, setLargeFilesOpen] = useState(false);
  const [osc7Open, setOsc7Open] = useState(false);
  const [archiveOpId, setArchiveOpId] = useState<string | null>(null);
  const [chownTarget, setChownTarget] = useState<{ entry: RemoteEntry; owner: string } | null>(null);
  const [symlinkTarget, setSymlinkTarget] = useState<{ entry: RemoteEntry; linkName: string } | null>(null);

  const currentDirRef = useRef<string | null>(null);
  const breadcrumbs = useMemo(() => {
    const raw = directory?.path;
    if (!raw || !raw.startsWith("/")) return [];
    const segs = raw.split("/").filter(Boolean);
    const items = [{ label: "/", target: "/" }];
    let acc = "";
    for (const seg of segs) {
      acc += `/${seg}`;
      items.push({ label: seg, target: acc });
    }
    return items;
  }, [directory?.path]);

  const sortedEntries = useMemo(
    () => sortAndFilterEntries(directory?.entries ?? [], filterQuery, sortKey, sortDir),
    [directory?.entries, filterQuery, sortKey, sortDir],
  );

  function toggleSort(key: SftpSortKey) {
    if (sortKey === key) setSortDir((d) => (d === "asc" ? "desc" : "asc"));
    else {
      setSortKey(key);
      setSortDir(key === "name" ? "asc" : "desc");
    }
  }

  function previewTail(entry: RemoteEntry) {
    if (!directory || entry.kind !== "file") return;
    const fullPath = joinRemotePath(directory.path, entry.name);
    void run(async () => {
      const output = await ipc.sftpTail(sid, fullPath, 200);
      setTailPreview({
        name: entry.name,
        fullPath,
        content: output || t("sftp.emptyFileOrNoOutput"),
      });
    });
  }

  function askAiForEntry(entry: RemoteEntry) {
    if (!directory || isFtp) return;
    const fullPath = joinRemotePath(directory.path, entry.name);
    if (entry.kind !== "file") {
      askAi({
        prompt: t("sftp.inspectRemoteDirectoryStructureAnd", { fullPath }),
        sessionId: sid,
      });
      return;
    }
    void run(async () => {
      const snippet = await ipc.sftpTail(sid, fullPath, 120).catch(() => "");
      askAi({
        prompt: t("sftp.analyzeRemoteFileLocatePotential", { fullPath }),
        selection: snippet ? snippet.slice(0, 7500) : undefined,
        sessionId: sid,
      });
    });
  }

  function copyEntryPath(entry: RemoteEntry) {
    if (!directory) return;
    const fullPath = joinRemotePath(directory.path, entry.name);
    void navigator.clipboard.writeText(fullPath).then(
      () => setNotice(t("sftp.pathCopied", { fullPath })),
      (e) => setError(t("sftp.failedToCopyPath", { error: String(e) })),
    );
  }

  const lock = useRef(false);
  const connection = useRef({ sid, connected, epoch: 0 });
  if (connection.current.sid !== sid || connection.current.connected !== connected)
    connection.current = { sid, connected, epoch: connection.current.epoch + 1 };
  const refreshQueued = useRef(false);
  const mounted = useRef(true);
  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
    };
  }, []);

  useEffect(() => {
    if (!visible || typeof ipc.transferQueueList !== "function") return;
    let disposed = false;
    let timer: ReturnType<typeof setInterval> | null = null;
    const pollQueue = () => {
      if (disposed || document.hidden) return;
      void ipc
        .transferQueueList()
        .then((items) => {
          if (disposed || !Array.isArray(items)) return;
          let active = 0;
          let failed = 0;
          for (const row of items) {
            if (row.active) active++;
            else if (row.phase !== "complete") failed++;
          }
          setQueueSummary((prev) =>
            prev.active === active && prev.failed === failed ? prev : { active, failed },
          );
        })
        .catch(() => {});
    };
    const stopPolling = () => {
      if (timer !== null) {
        clearInterval(timer);
        timer = null;
      }
    };
    const startPolling = () => {
      if (timer !== null || document.hidden) return;
      timer = setInterval(pollQueue, 3000);
    };
    const onVisibilityChange = () => {
      if (document.hidden) stopPolling();
      else {
        pollQueue();
        startPolling();
      }
    };
    pollQueue();
    startPolling();
    document.addEventListener("visibilitychange", onVisibilityChange);
    return () => {
      disposed = true;
      stopPolling();
      document.removeEventListener("visibilitychange", onVisibilityChange);
    };
  }, [visible, transferActive, view]);

  const [transportStatus, setTransportStatus] = useState<SftpTransportStatus | null>(null);

  useEffect(() => {
    if (!connected || isFtp) {
      setFileUser(null);
      setTransportStatus(null);
    } else {
      setTransportStatus(null);
    }
  }, [sid, connected, isFtp]);

  useEffect(() => {
    if (!visible || !connected || isFtp) return;
    let stale = false;
    setAccountsBusy(true);
    void ipc
      .sftpUsers(sid)
      .then((accounts) => {
        if (!stale) {
          setFileUser(accounts.user);
          setUsers(accounts.users);
        }
      })
      .catch((e) => {
        if (!stale) setError(translate("sftp.failedToLoadFileAccounts", { error: String(e) }));
      })
      .finally(() => {
        if (!stale) setAccountsBusy(false);
      });
    return () => {
      stale = true;
    };
  }, [sid, visible, connected, isFtp]);

  function switchUser(user: string) {
    const epoch = connection.current.epoch;
    void run(async () => {
      const next = user || null;
      await ipc.sftpSetUser(sid, next);
      if (!mounted.current || epoch !== connection.current.epoch) return;
      resetForUserSwitch(next);
      currentDirRef.current = null;
      lastShellPath.current = null;
      await refresh(".");
      await refreshJobs();
      setNotice(
        en
          ? `File account switched to ${next ?? loginUser ?? "login account"}`
          : `文件账号已切换为 ${next ?? loginUser ?? "登录账号"}`,
      );
    });
  }

  async function refreshTransportMode(epoch: number) {
    if (isFtp || typeof ipc.sftpTransportMode !== "function") return;
    try {
      const status = await ipc.sftpTransportMode(sid);
      if (mounted.current && epoch === connection.current.epoch) {
        setTransportStatus(status ?? null);
      }
    } catch {
      // Degrade silently if session closed or transport status is unavailable
    }
  }

  async function refresh(target: string, recordHistory = false, popHistoryOnSuccess = false) {
    const epoch = connection.current.epoch;
    const prevPath = currentDirRef.current;
    const result = await ipc.sftpList(sid, target);
    if (!mounted.current || epoch !== connection.current.epoch) return;
    if (popHistoryOnSuccess) {
      setPathHistory((hist) => hist.slice(0, -1));
    } else if (recordHistory && prevPath && prevPath !== result.path) {
      setPathHistory((hist) => [...hist.slice(-19), prevPath]);
    }
    currentDirRef.current = result.path;
    applyDirectoryListing(result);
    onPathChange?.(result.path);
    void refreshTransportMode(epoch);
  }

  async function run(job: () => Promise<void>) {
    if (lock.current || !connected) return;
    lock.current = true;
    setBusy(true);
    setError("");
    setNotice("");
    setProgress(null);
    try {
      await job();
    } catch (e) {
      if (mounted.current) setError(String(e));
    } finally {
      lock.current = false;
      if (mounted.current) setBusy(false);
    }
  }

  async function refreshJobs() {
    if (!isFtp) {
      const epoch = connection.current.epoch;
      const [saved, nextDrafts] = await Promise.all([ipc.sftpJobs(sid), ipc.editorDraftList(sid)]);
      if (mounted.current && epoch === connection.current.epoch) {
        setJobs(saved ?? []);
        setDrafts(nextDrafts ?? []);
      }
    }
  }

  function shellPath() {
    const cwd = readLastTerminalDirectory(sid);
    return cwd?.shell === "posix" ? cwd.path : null;
  }

  function navigate(target: string, recordHistory = true) {
    setFollowShell(false);
    void run(() => refresh(target, recordHistory));
  }

  function navigateBack() {
    if (!pathHistory.length) return;
    const prev = pathHistory[pathHistory.length - 1];
    // Pop history ONLY after target directory loads cleanly (C03)
    setFollowShell(false);
    void run(() => refresh(prev, false, true));
  }

  const [externalEdits, setExternalEdits] = useState<ExternalEditSession[]>([]);

  useEffect(() => {
    if (isFtp || !visible || !connected) return;
    let active = true;
    const reload = () => {
      void parityV2Ipc
        .sftpExternalEditsList(sid)
        .then((list) => {
          if (active && Array.isArray(list)) setExternalEdits(list);
        })
        .catch(() => {});
    };
    reload();
    let unlisten: (() => void) | undefined;
    void import("@tauri-apps/api/event")
      .then(({ listen }) =>
        listen<ExternalEditSyncEvent>("sftp-external-sync", (ev) => {
          if (!active || ev.payload?.sid !== sid) return;
          reload();
          if (ev.payload.status === "synced") {
            const base = ev.payload.remotePath.split("/").pop() || ev.payload.remotePath;
            useToastStore
              .getState()
              .push("success", t("sftp.externalSyncUploaded", { path: base, count: ev.payload.syncCount }));
          } else if (ev.payload.status === "error") {
            useToastStore.getState().push("error", ev.payload.message);
          }
        }),
      )
      .then((fn) => {
        if (active) unlisten = fn;
        else fn();
      })
      .catch(() => {});
    return () => {
      active = false;
      unlisten?.();
    };
  }, [isFtp, visible, connected, sid, t]);

  async function openExternal(entry: RemoteEntry, editorKind: ExternalEditorKind) {
    if (isFtp || entry.kind !== "file" || !directory) return;
    await run(async () => {
      const remotePath = joinRemotePath(directory.path, entry.name);
      const session = await parityV2Ipc.sftpOpenExternalEditor(sid, remotePath, editorKind);
      if (mounted.current) {
        setExternalEdits((prev) => [session, ...prev.filter((item) => item.editId !== session.editId)]);
        const msg = t("sftp.externalSyncStarted", { editor: session.editorCommand });
        setNotice(msg);
        useToastStore.getState().push("success", msg);
      }
    });
  }

  async function stopExternalEdit(editId: string) {
    try {
      await parityV2Ipc.sftpExternalEditStop(editId);
      setExternalEdits((prev) => prev.filter((item) => item.editId !== editId));
    } catch (e) {
      useToastStore.getState().push("error", String(e));
    }
  }

  async function edit(entry: RemoteEntry) {
    if (isFtp || entry.kind !== "file" || !directory) return;
    await run(async () => {
      const document = await ipc.sftpReadText(sid, joinRemotePath(directory.path, entry.name));
      if (mounted.current) {
        setQuickLookEntry(null);
        setEditor(document);
        setDirty(false);
      }
    });
  }

  function closePanel() {
    if (editorBusy) return;
    if (editorDirty) setClosePending(true);
    else onClose();
  }

  useEffect(() => {
    if (visible && connected) refreshQueued.current = true;
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [visible, connected, sid, view]);

  useEffect(() => {
    if (!visible || !connected || view !== "files" || editor || action || dropped.length) return;
    const sync = () => {
      const shell = readShellState(sid);
      const changed =
        shell?.identityChanged ||
        shell?.invocationHint ||
        (transferUser && shell?.promptUser && transferUser !== shell.promptUser);
      setIdentityNotice(
        !isFtp && changed
          ? en
            ? `SFTP uses ${fileUser ? "file" : "login"} account ${transferUser ?? "(original)"}; Shell ${shell?.promptUser ? `now shows ${shell.promptUser}` : "context changed"}, so Follow Terminal is paused. Choose a target user under File Account (requires sudo) or connect directly as that user.`
            : `SFTP 使用${fileUser ? "文件" : "登录"}账号 ${transferUser ?? "（原连接）"}；Shell ${shell?.promptUser ? `当前显示 ${shell.promptUser}` : "环境已切换"}，已暂停目录跟随。可在“文件账号”中选择目标用户（需已有 sudo 授权），或用该用户直接连接。`
          : "",
      );
      if (lock.current) return;
      const current = followShell && !isFtp && !changed ? shellPath() : null;
      if (refreshQueued.current) {
        refreshQueued.current = false;
        lastShellPath.current = current;
        void run(async () => {
          await refresh(current ?? directory?.path ?? initialPath ?? ".");
          await refreshJobs();
        });
        return;
      }
      if (!current || current === lastShellPath.current) return;
      lastShellPath.current = current;
      void run(() => refresh(current));
    };
    sync();
    if (!followShell || isFtp) return;
    const timer = window.setInterval(() => {
      if (!document.hidden) sync();
    }, 1500);
    return () => window.clearInterval(timer);
  }, [
    sid,
    visible,
    connected,
    view,
    followShell,
    isFtp,
    editor,
    action,
    dropped.length,
    busy,
    loginUser,
    fileUser,
    en,
  ]);

  const transfer = (
    direction: TransferDirection,
    retry = false,
    paths: string[] | null = null,
    jobId: string | null = null,
    explicitName?: string | null,
  ) =>
    run(async () => {
      if (!directory) return;
      let result: string | null;
      setTransferActive(true);
      setCancelRequested(false);
      setDropped([]);
      const targetName = explicitName !== undefined ? explicitName : (selected?.name ?? null);
      try {
        result = await ipc.sftpTransfer(
          sid,
          directory.path,
          targetName,
          direction,
          (p) => {
            if (mounted.current) setProgress(p);
          },
          retry,
          paths,
          jobId,
          conflict,
        );
      } catch (e) {
        await refresh(directory.path).catch(() => {});
        throw e;
      } finally {
        setTransferActive(false);
        setCancelRequested(false);
        await refreshJobs().catch((e) => {
          if (mounted.current) setError(t("sftp.failedToRefreshTransferHistory", { error: String(e) }));
        });
      }
      if (result === null) {
        setNotice(t("sftp.fileSelectionCancelled"));
        return;
      }
      setNotice(
        en
          ? `${direction === "download" ? "Download" : "Upload"} complete: ${result}`
          : `${direction === "download" ? "下载" : "上传"}完成：${result}`,
      );
      await refresh(directory.path);
    });

  useEffect(() => {
    if (!visible || !connected || isFtp) return;
    let disposed = false;
    let unlisten: (() => void) | undefined;
    void import("@tauri-apps/api/webview")
      .then(({ getCurrentWebview }) =>
        getCurrentWebview().onDragDropEvent(({ payload }) => {
          if (payload.type !== "drop" || lock.current) return;
          const rect = panelRef.current?.getBoundingClientRect();
          const x = payload.position.x / window.devicePixelRatio;
          const y = payload.position.y / window.devicePixelRatio;
          if (
            rect &&
            rect.width > 0 &&
            x >= rect.left &&
            x <= rect.right &&
            y >= rect.top &&
            y <= rect.bottom
          )
            setDropped(payload.paths);
        }),
      )
      .then((un) => {
        if (disposed) un();
        else unlisten = un;
      })
      .catch(() => {});
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, [sid, visible, connected, isFtp]);

  const cancel = async () => {
    if (cancelRequested) return;
    setCancelRequested(true);
    try {
      await ipc.sftpCancel(sid);
    } catch (e) {
      setCancelRequested(false);
      setError(String(e));
    }
  };

  const change = () =>
    run(async () => {
      if (!directory || !selected || !action) return;
      if (action === "chmod") {
        await ipc.sftpChmod(sid, joinRemotePath(directory.path, selected.name), chmodMode.trim());
        setNotice(t("sftp.permissionsUpdatedTo", { value: chmodMode.trim() }));
        await refresh(directory.path);
        return;
      }
      await ipc.sftpChange(sid, directory.path, selected.name, action, action === "rename" ? newName : null);
      setNotice(action === "delete" ? t("sftp.deleted") : t("sftp.renamed"));
      await refresh(directory.path);
    });

  const archiveEntry = (entry: RemoteEntry, mode: "pack" | "extract" | "pack_zip") =>
    run(async () => {
      if (!directory) return;
      const opId = crypto.randomUUID();
      setArchiveOpId(opId);
      try {
        const msg = await ipc.sftpArchive(sid, joinRemotePath(directory.path, entry.name), mode, opId);
        setNotice(msg || (mode === "extract" ? t("sftp.extracted") : t("sftp.archivedAsTarGz")));
        await refresh(directory.path);
      } finally {
        setArchiveOpId(null);
      }
    });

  const submitChown = () =>
    run(async () => {
      if (!directory || !chownTarget || !chownTarget.owner.trim()) return;
      await shellParityIpc.sftpChown(
        sid,
        joinRemotePath(directory.path, chownTarget.entry.name),
        chownTarget.owner.trim(),
      );
      setChownTarget(null);
      setNotice(t("shellParity.sftpChown"));
      await refresh(directory.path);
    });

  const submitSymlink = () =>
    run(async () => {
      if (!directory || !symlinkTarget || !symlinkTarget.linkName.trim()) return;
      const target = joinRemotePath(directory.path, symlinkTarget.entry.name);
      const linkPath = symlinkTarget.linkName.trim().startsWith("/")
        ? symlinkTarget.linkName.trim()
        : joinRemotePath(directory.path, symlinkTarget.linkName.trim());
      await shellParityIpc.sftpSymlink(sid, target, linkPath);
      setSymlinkTarget(null);
      setNotice(t("shellParity.sftpSymlink"));
      await refresh(directory.path);
    });

  const submitCreate = () =>
    run(async () => {
      if (!directory || !createKind || !createName.trim()) return;
      const targetName = createName.trim();
      await ipc.sftpCreate(sid, directory.path, targetName, createKind);
      setCreateKind(null);
      setCreateName("");
      setNotice(
        createKind === "directory"
          ? t("sftp.folderCreated", { targetName })
          : t("sftp.fileCreated", { targetName }),
      );
      await refresh(directory.path);
    });

  const submitGrep = () =>
    run(async () => {
      if (!directory || !grepQuery.trim()) return;
      const hits = await ipc.sftpGrep(sid, directory.path, grepQuery.trim());
      setGrepHits(Array.isArray(hits) ? hits : []);
    });

  const toggleCheck = (name: string) =>
    setCheckedNames((cur) => (cur.includes(name) ? cur.filter((x) => x !== name) : [...cur, name]));

  const downloadNamesToLocal = (names: string[], targetLocalDir: string) =>
    run(async () => {
      if (!directory || !names.length || !targetLocalDir) return;
      const files = directory.entries.filter((e) => names.includes(e.name) && e.kind === "file");
      if (!files.length) {
        setError(t("sftp.dualPaneDirectDownloadSupports"));
        return;
      }
      for (const f of files) {
        await ipc.sftpSyncDownloadFile(
          sid,
          joinRemotePath(directory.path, f.name),
          joinLocalPath(targetLocalDir, f.name),
        );
      }
      setLocalRefreshTick((n) => n + 1);
      setNotice(t("sftp.downloadedFileSTo", { count: files.length, targetLocalDir }));
    });

  const batchDownloadChecked = () => {
    if (!directory || !checkedNames.length) return;
    if (dualPane && localDir && typeof ipc.sftpSyncDownloadFile === "function") {
      void downloadNamesToLocal(checkedNames, localDir);
      return;
    }
    void run(async () => {
      let done = 0;
      for (const name of checkedNames) {
        const entry = directory.entries.find((e) => e.name === name);
        if (!entry || !(isFtp ? ["file"] : ["file", "directory"]).includes(entry.kind)) continue;
        const res = await ipc.sftpTransfer(
          sid,
          directory.path,
          entry.name,
          "download",
          (p) => {
            if (mounted.current) setProgress(p);
          },
          false,
          null,
          null,
          conflict,
        );
        if (res === null) break;
        done += 1;
      }
      if (done > 0) setNotice(t("sftp.batchDownloadCompleteItemS", { done }));
      await refresh(directory.path);
    });
  };

  const batchDeleteChecked = () =>
    run(async () => {
      if (!directory || !checkedNames.length) return;
      const targets = [...checkedNames];
      for (const name of targets) {
        await ipc.sftpChange(sid, directory.path, name, "delete", null);
      }
      setBatchDeleteConfirm(false);
      setNotice(t("sftp.batchDeletedItemS", { count: targets.length }));
      await refresh(directory.path);
    });

  const disabled = busy || !connected || accountsBusy;
  const dualActive = dualPane && isWide && !isFtp;
  const allRemoteChecked =
    sortedEntries.length > 0 && sortedEntries.every((e) => checkedNames.includes(e.name));
  const remoteTransferTargets = checkedNames.length > 0 ? checkedNames : selected ? [selected.name] : [];
  const activeTransferCount = Math.max(
    queueSummary.active,
    transferActive ? 1 : 0,
    jobs.filter((j) => j.running).length,
  );
  const failedTransferCount = queueSummary.failed || jobs.filter((j) => !j.running).length;
  const transferBadgeCount = activeTransferCount + failedTransferCount;
  const canDownloadSelected = Boolean(
    selected && (isFtp ? ["file"] : ["file", "directory"]).includes(selected.kind),
  );

  return (
    <aside
      style={{
        ...(!visible ? { display: "none" } : {}),
        ...(layout === "bottom" && dock.height !== undefined
          ? { height: dock.height, minHeight: 0, maxHeight: "none" }
          : {}),
      }}
      ref={panelRef}
      aria-label={t("sftp.fileManager", { protocol })}
      className={`flex max-w-full flex-col text-xs ${layout === "bottom" ? "sftp-dock shrink-0 w-full bg-sidebar/95 backdrop-blur-md" : layout === "full" ? "sftp-full min-h-0 flex-1 w-full bg-transparent" : "h-full shrink-0 w-[360px] border-l border-white/[0.08] bg-sidebar/95 backdrop-blur-md"}`}
      onKeyDown={(e) => {
        if (e.nativeEvent.isComposing || e.keyCode === 229 || e.defaultPrevented) return;
        if (
          e.key === " " &&
          !editor &&
          !isFtp &&
          !disabled &&
          selected?.kind === "file" &&
          !action &&
          !createKind &&
          !contextMenu &&
          !e.metaKey &&
          !e.ctrlKey &&
          !e.altKey
        ) {
          const target = e.target as HTMLElement | null;
          const tag = target?.tagName;
          const isEditable =
            tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT" || Boolean(target?.isContentEditable);
          const inOtherControl =
            Boolean(
              target?.closest(
                "button, a, [role='button'], [role='menuitem'], [role='combobox'], [role='option'], [role='tab']",
              ),
            ) && !target?.closest("[data-sftp-entry-btn]");
          if (!isEditable && !inOtherControl) {
            e.preventDefault();
            e.stopPropagation();
            setQuickLookEntry((cur) => (cur?.name === selected.name ? null : selected));
          }
          return;
        }
        if (e.key !== "Escape") return;
        if (contextMenu) {
          e.preventDefault();
          e.stopPropagation();
          setContextMenu(null);
        } else if (createKind) {
          e.preventDefault();
          e.stopPropagation();
          setCreateKind(null);
        } else if (action) {
          e.preventDefault();
          e.stopPropagation();
          setAction(null);
        } else if (grepOpen) {
          e.preventDefault();
          e.stopPropagation();
          setGrepOpen(false);
          setGrepHits(null);
        } else if (tailPreview) {
          e.preventDefault();
          e.stopPropagation();
          setTailPreview(null);
        } else if (quickLookEntry) {
          e.preventDefault();
          e.stopPropagation();
          setQuickLookEntry(null);
        } else if (dropped.length > 0) {
          e.preventDefault();
          e.stopPropagation();
          setDropped([]);
        }
      }}
    >
      {layout === "bottom" && (
        <div
          {...dock.separator}
          className="sftp-resizer shrink-0"
          title={t("sftp.dragToResizeDoubleClick")}
        />
      )}
      <div className="flex h-10 shrink-0 items-center justify-between border-b border-white/[0.07] bg-white/[0.025] px-3.5 backdrop-blur-md">
        <div
          className="flex h-full items-center gap-5"
          role="tablist"
          aria-label={t("sftp.filePanelTabs")}
          onKeyDown={(e) => {
            if (e.nativeEvent.isComposing || !["ArrowLeft", "ArrowRight", "Home", "End"].includes(e.key))
              return;
            e.preventDefault();
            const next =
              e.key === "Home"
                ? "files"
                : e.key === "End"
                  ? "transfers"
                  : view === "files"
                    ? "transfers"
                    : "files";
            setView(next);
            if (next === "files") refreshQueued.current = true;
            e.currentTarget.querySelector<HTMLButtonElement>(`[data-view="${next}"]`)?.focus();
          }}
        >
          <button
            role="tab"
            data-view="files"
            aria-controls={`${contentId}-files`}
            tabIndex={view === "files" ? 0 : -1}
            aria-selected={view === "files"}
            className={`flex h-full items-center gap-2 border-b-2 text-xs transition-colors ${view === "files" ? "border-neutral-100 font-medium text-white" : "border-transparent text-weak hover:text-neutral-200"}`}
            onClick={() => {
              setView("files");
              refreshQueued.current = true;
            }}
          >
            <Folder size={13} aria-hidden="true" />
            {protocol} {t("sftp.files")}
          </button>
          <button
            role="tab"
            data-view="transfers"
            aria-controls={`${contentId}-transfers`}
            tabIndex={view === "transfers" ? 0 : -1}
            aria-selected={view === "transfers"}
            aria-label={t("sftp.transfers")}
            title={
              transferBadgeCount > 0
                ? t("sftp.activeFailedIncomplete", { activeTransferCount, failedTransferCount })
                : t("sftp.transfers")
            }
            className={`flex h-full items-center gap-1.5 border-b-2 text-xs transition-colors ${view === "transfers" ? "border-neutral-100 font-medium text-white" : "border-transparent text-weak hover:text-neutral-200"}`}
            onClick={() => setView("transfers")}
          >
            <span>{t("sftp.transfers")}</span>
            {transferBadgeCount > 0 && (
              <span
                aria-hidden="true"
                data-transfer-badge={activeTransferCount > 0 ? "active" : "failed"}
                className={`rounded-full border px-1.5 font-mono text-[10px] leading-4 tabular-nums ${
                  activeTransferCount > 0
                    ? "border-white/[0.18] bg-white/[0.1] text-neutral-100"
                    : "border-warn/35 bg-warn/15 text-warn"
                }`}
              >
                {transferBadgeCount}
              </span>
            )}
          </button>
        </div>
        <div className="flex shrink-0 items-center gap-2">
          {!isFtp && transportStatus?.mode === "scp" && (
            <span
              data-sftp-transport="scp"
              title={
                transportStatus.fallbackReason
                  ? t("sftp.scpModeTooltipWithReason", { reason: transportStatus.fallbackReason })
                  : t("sftp.scpModeTooltip")
              }
              className="inline-flex shrink-0 items-center rounded border border-warn/35 bg-warn/12 px-1.5 py-0.5 font-mono text-[10px] font-medium text-warn"
            >
              {t("sftp.scpModeBadge")}
            </span>
          )}
          {layout !== "full" && (
            <button
              title={t("sftp.hideFilePanel")}
              aria-label={t("sftp.hideFilePanel")}
              onClick={closePanel}
              className="inline-flex h-7 w-7 items-center justify-center rounded-md text-weak transition-colors hover:bg-white/[0.08] hover:text-neutral-100"
            >
              <X size={14} aria-hidden="true" />
            </button>
          )}
        </div>
      </div>
      {view === "transfers" && (
        <div
          role="tabpanel"
          aria-label={t("sftp.transfers")}
          id={`${contentId}-transfers`}
          className="flex min-h-0 flex-1 flex-col"
        >
          <TransferQueue />
        </div>
      )}
      <div
        role="tabpanel"
        aria-label={t("sftp.files2", { protocol })}
        id={`${contentId}-files`}
        className="flex min-h-0 flex-1 flex-col"
        style={view === "transfers" ? { display: "none" } : undefined}
      >
        {closePending && (
          <div
            role="group"
            aria-label={t("sftp.handleUnsavedChanges")}
            className="flex flex-wrap items-center gap-2 border-b border-warn/30 bg-warn/10 px-3 py-2 text-warn"
          >
            {t("sftp.changesAreNotYetSaved")}
            <button
              ref={closeChoiceRef}
              className={sftpPrimaryMini}
              disabled={savingClose}
              onClick={() => void keepAndClose()}
            >
              {savingClose ? t("sftp.savingDraft") : t("sftp.keepLocalDraftHide")}
            </button>
            <button className={sftpBtn} disabled={savingClose} onClick={continueEditing}>
              {t("sftp.continueEditing")}
            </button>
          </div>
        )}
        {editor && error && (
          <p
            role="alert"
            className="break-all border-b border-danger/30 bg-danger/10 p-3 text-danger select-text"
          >
            {error}
          </p>
        )}
        {editor ? (
          <Suspense
            fallback={
              <div className="flex min-h-0 flex-1 items-center justify-center bg-bg text-xs text-weak">
                {t("common.loading")}
              </div>
            }
          >
            <RemoteEditor
              suspended={closePending}
              sid={sid}
              initial={editor}
              connected={connected}
              onDirty={setDirty}
              onBusy={setEditorBusy}
              onClose={() => {
                setEditor(null);
                setDirty(false);
                void run(() => refresh(directory?.path ?? "."));
              }}
            />
          </Suspense>
        ) : (
          <>
            <SftpToolbar
              sid={sid}
              isFtp={isFtp}
              isWide={isWide}
              disabled={disabled}
              accountsBusy={accountsBusy}
              directory={directory}
              path={path}
              pathHistoryLength={pathHistory.length}
              loginUser={loginUser}
              fileUser={fileUser}
              users={users}
              conflict={conflict}
              followShell={followShell}
              dualPane={dualPane}
              grepOpen={grepOpen}
              breadcrumbs={breadcrumbs}
              filterQuery={filterQuery}
              onNavigateBack={navigateBack}
              onNavigate={(target) => navigate(target)}
              onPathChange={(nextPath) => {
                setFollowShell(false);
                setPath(nextPath);
              }}
              onRefresh={() => void run(() => refresh(directory?.path ?? path))}
              onSwitchUser={switchUser}
              onConflictChange={setConflict}
              onToggleFollowShell={() => {
                lastShellPath.current = null;
                setFollowShell(!followShell);
              }}
              onToggleDualPane={() => setDualPane((v) => !v)}
              onUploadFiles={() => void transfer("upload")}
              onUploadFolder={() => void transfer("upload-folder")}
              onStartCreate={(kind) => {
                setAction(null);
                setCreateKind(kind);
                setCreateName("");
              }}
              onToggleGrep={() => {
                setGrepOpen((v) => !v);
                setGrepHits(null);
              }}
              onOpenLargeFiles={() => setLargeFilesOpen(true)}
              onOpenOsc7Wizard={() => setOsc7Open(true)}
              onFilterQueryChange={setFilterQuery}
            />
            {archiveOpId && (
              <div className="flex items-center justify-between gap-2 border-b border-edge bg-panel px-3 py-1.5 text-[11px] text-neutral-200">
                <span>{t("sftp.archiveTarGz")}…</span>
                <button
                  type="button"
                  onClick={() => void shellParityIpc.sftpArchiveCancel(sid, archiveOpId).catch(() => {})}
                  className={sftpBtn}
                >
                  {t("common.cancel")}
                </button>
              </div>
            )}
            {chownTarget && (
              <form
                onSubmit={(e) => {
                  e.preventDefault();
                  void submitChown();
                }}
                className="flex flex-wrap items-center gap-2 border-b border-edge bg-panel px-3 py-2 text-xs"
              >
                <span className="font-medium text-neutral-200">
                  {t("shellParity.sftpChown")}: {chownTarget.entry.name}
                </span>
                <input
                  autoFocus
                  value={chownTarget.owner}
                  onChange={(e) => setChownTarget({ ...chownTarget, owner: e.target.value })}
                  placeholder={t("shellParity.sftpChownPlaceholder")}
                  className="conch-input-glass h-7 min-w-44 flex-1 rounded px-2 font-mono text-xs"
                />
                <button type="submit" className={sftpPrimaryMini}>
                  {t("hosts.save")}
                </button>
                <button type="button" onClick={() => setChownTarget(null)} className={sftpBtn}>
                  {t("common.cancel")}
                </button>
              </form>
            )}
            {symlinkTarget && (
              <form
                onSubmit={(e) => {
                  e.preventDefault();
                  void submitSymlink();
                }}
                className="flex flex-wrap items-center gap-2 border-b border-edge bg-panel px-3 py-2 text-xs"
              >
                <span className="font-medium text-neutral-200">
                  {t("shellParity.sftpSymlink")} → {symlinkTarget.entry.name}
                </span>
                <input
                  autoFocus
                  value={symlinkTarget.linkName}
                  onChange={(e) => setSymlinkTarget({ ...symlinkTarget, linkName: e.target.value })}
                  placeholder={t("shellParity.sftpSymlinkTarget")}
                  className="conch-input-glass h-7 min-w-44 flex-1 rounded px-2 font-mono text-xs"
                />
                <button type="submit" className={sftpPrimaryMini}>
                  {t("hosts.save")}
                </button>
                <button type="button" onClick={() => setSymlinkTarget(null)} className={sftpBtn}>
                  {t("common.cancel")}
                </button>
              </form>
            )}
            {selected && (
              <SftpSelectionBar
                selected={selected}
                isFtp={isFtp}
                disabled={disabled}
                canDownloadSelected={canDownloadSelected}
                quickLookEntry={quickLookEntry}
                onToggleQuickLook={(entry) =>
                  setQuickLookEntry((cur) => (cur?.name === entry.name ? null : entry))
                }
                onEdit={(entry) => void edit(entry)}
                onTail={previewTail}
                onDownload={() => void transfer("download")}
                onStartRename={(entry) => {
                  setAction("rename");
                  setNewName(entry.name);
                }}
                onStartChmod={(entry) => {
                  setAction("chmod");
                  setChmodMode(entry.kind === "directory" ? "755" : "644");
                }}
                onArchive={(entry, mode) => void archiveEntry(entry, mode)}
                onAskAi={askAiForEntry}
                onStartDelete={() => setAction("delete")}
                onClearSelection={() => {
                  setSelected(null);
                  setAction(null);
                  setQuickLookEntry(null);
                }}
              />
            )}
            <SftpDialogs
              connected={connected}
              disabled={disabled}
              directory={directory}
              transferUser={transferUser}
              drafts={drafts}
              identityNotice={identityNotice}
              error={error}
              dropped={dropped}
              createKind={createKind}
              createName={createName}
              action={action}
              selected={selected}
              newName={newName}
              chmodMode={chmodMode}
              checkedNames={checkedNames}
              batchDeleteConfirm={batchDeleteConfirm}
              onOpenDraft={(draftPath) =>
                void run(async () => {
                  setEditor(await ipc.sftpReadText(sid, draftPath));
                  setDirty(false);
                })
              }
              onDiscardDraft={(draftPath) =>
                void run(async () => {
                  await ipc.editorDraftDelete(sid, draftPath);
                  await refreshJobs();
                })
              }
              onConfirmDropUpload={(paths) => void transfer("upload", false, paths)}
              onCancelDrop={() => setDropped([])}
              onCreateNameChange={setCreateName}
              onSubmitCreate={() => void submitCreate()}
              onCancelCreate={() => setCreateKind(null)}
              onNewNameChange={setNewName}
              onChmodModeChange={setChmodMode}
              onSubmitAction={() => void change()}
              onCancelAction={() => setAction(null)}
              onBatchDownload={batchDownloadChecked}
              onBatchDeleteRequest={() => setBatchDeleteConfirm(true)}
              onBatchDeleteConfirm={() => void batchDeleteChecked()}
              onBatchDeleteCancel={() => setBatchDeleteConfirm(false)}
              onBatchClear={() => {
                setCheckedNames([]);
                setBatchDeleteConfirm(false);
              }}
            />
            <SftpGrepDrawer
              sid={sid}
              disabled={disabled}
              directory={directory}
              grepOpen={grepOpen}
              grepQuery={grepQuery}
              grepHits={grepHits}
              tailPreview={tailPreview}
              onGrepQueryChange={setGrepQuery}
              onSubmitGrep={() => void submitGrep()}
              onCloseGrep={() => {
                setGrepOpen(false);
                setGrepHits(null);
              }}
              onOpenHit={(hitPath) =>
                void run(async () => {
                  const doc = await ipc.sftpReadText(sid, hitPath);
                  if (mounted.current) {
                    setEditor(doc);
                    setDirty(false);
                  }
                })
              }
              onCloseTail={() => setTailPreview(null)}
            />
            <div className="relative flex min-h-0 flex-1 overflow-hidden">
              <div
                className={`min-h-0 min-w-0 flex-1 ${dualActive ? "grid grid-cols-1 md:grid-cols-[minmax(0,1fr)_auto_minmax(0,1fr)] overflow-hidden" : "flex flex-col overflow-hidden"}`}
              >
                {dualActive && (
                  <>
                    <LocalFilesPane
                      disabled={disabled}
                      refreshSignal={localRefreshTick}
                      onPathChange={setLocalDir}
                      onSelectionChange={setLocalSelectedPaths}
                      onUploadPaths={(paths) => void transfer("upload", false, paths)}
                      onDropRemoteNames={(names, targetDir) => void downloadNamesToLocal(names, targetDir)}
                    />
                    <div
                      aria-label={t("sftp.dualPaneTransferControls")}
                      className="flex shrink-0 flex-row items-center justify-center gap-2 border-y border-white/[0.08] bg-white/[0.025] px-1.5 py-2 backdrop-blur-md md:w-11 md:flex-col md:border-x md:border-y-0"
                    >
                      <button
                        type="button"
                        aria-label={t("sftp.uploadSelectedLocalFilesTo")}
                        title={t("sftp.uploadSelectedLocalItemsTo")}
                        disabled={disabled || !directory || localSelectedPaths.length === 0}
                        onClick={() => void transfer("upload", false, localSelectedPaths)}
                        className="flex h-8 w-8 items-center justify-center rounded-lg border border-white/[0.14] bg-white/[0.06] text-neutral-100 transition-colors hover:border-white/[0.26] hover:bg-white/[0.12] hover:text-white disabled:opacity-35 disabled:cursor-not-allowed"
                      >
                        <ArrowRight size={14} aria-hidden="true" />
                      </button>
                      <button
                        type="button"
                        aria-label={t("sftp.downloadSelectedRemoteFilesTo")}
                        title={t("sftp.downloadSelectedRemoteFilesTo2")}
                        disabled={disabled || !directory || !localDir || remoteTransferTargets.length === 0}
                        onClick={() => void downloadNamesToLocal(remoteTransferTargets, localDir)}
                        className="flex h-8 w-8 items-center justify-center rounded-lg border border-white/[0.14] bg-white/[0.06] text-neutral-100 transition-colors hover:border-white/[0.26] hover:bg-white/[0.12] hover:text-white disabled:opacity-35 disabled:cursor-not-allowed"
                      >
                        <ArrowLeft size={14} aria-hidden="true" />
                      </button>
                    </div>
                  </>
                )}
                <SftpFileTable
                  directory={directory}
                  sortedEntries={sortedEntries}
                  busy={busy}
                  disabled={disabled}
                  isWide={isWide}
                  dualActive={dualActive}
                  remoteDragOver={remoteDragOver}
                  allRemoteChecked={allRemoteChecked}
                  checkedNames={checkedNames}
                  selected={selected}
                  sortKey={sortKey}
                  sortDir={sortDir}
                  onRemoteDragOverChange={setRemoteDragOver}
                  onDropLocalPaths={(paths) => void transfer("upload", false, paths)}
                  onToggleSelectAll={() =>
                    setCheckedNames(allRemoteChecked ? [] : sortedEntries.map((e) => e.name))
                  }
                  onToggleSort={toggleSort}
                  onToggleCheck={toggleCheck}
                  onSelectEntry={(entry) => {
                    setSelected(entry);
                    setAction(null);
                    setContextMenu(null);
                    if (quickLookEntry) setQuickLookEntry(entry.kind === "file" && !isFtp ? entry : null);
                  }}
                  onContextMenuEntry={(entry, x, y) => {
                    setSelected(entry);
                    setAction(null);
                    setContextMenu({ entry, x, y });
                  }}
                  onOpenDirectory={(targetPath) => navigate(targetPath)}
                  onOpenFile={(entry) => void edit(entry)}
                />
              </div>
              {quickLookEntry && directory && (
                <SftpQuickLook
                  sid={sid}
                  entry={quickLookEntry}
                  dirPath={directory.path}
                  isFtp={isFtp}
                  disabled={disabled}
                  overlay={!isWide}
                  onClose={() => setQuickLookEntry(null)}
                  onOpenEditor={(entry) => void edit(entry)}
                  onDownload={(entry) => void transfer("download", false, null, null, entry.name)}
                  onOpenDir={(entry) => navigate(joinRemotePath(directory.path, entry.name))}
                />
              )}
            </div>
            {contextMenu && directory && (
              <SftpContextMenu
                entry={contextMenu.entry}
                x={contextMenu.x}
                y={contextMenu.y}
                isFtp={isFtp}
                isArchive={isArchiveFile(contextMenu.entry.name)}
                disabled={disabled}
                onClose={() => setContextMenu(null)}
                onOpenDir={(entry) => navigate(joinRemotePath(directory.path, entry.name))}
                onQuickLook={(entry) => {
                  setSelected(entry);
                  setQuickLookEntry(entry);
                }}
                onEdit={(entry) => void edit(entry)}
                onOpenExternal={(entry, editorKind) => void openExternal(entry, editorKind)}
                onTail={(entry) => previewTail(entry)}
                onDownload={(entry) => void transfer("download", false, null, null, entry.name)}
                onRename={(entry) => {
                  setSelected(entry);
                  setAction("rename");
                  setNewName(entry.name);
                }}
                onChmod={(entry) => {
                  setSelected(entry);
                  setAction("chmod");
                  setChmodMode(entry.kind === "directory" ? "755" : "644");
                }}
                onChown={(entry) => setChownTarget({ entry, owner: "" })}
                onSymlink={(entry) => setSymlinkTarget({ entry, linkName: `${entry.name}.link` })}
                onPack={(entry) => void archiveEntry(entry, "pack")}
                onPackZip={(entry) => void archiveEntry(entry, "pack_zip")}
                onExtract={(entry) => void archiveEntry(entry, "extract")}
                onCopyPath={(entry) => copyEntryPath(entry)}
                onAskAi={(entry) => askAiForEntry(entry)}
                onDelete={(entry) => {
                  setSelected(entry);
                  setAction("delete");
                }}
              />
            )}
            {largeFilesOpen && (
              <SftpLargeFilesModal
                sid={sid}
                initialPath={directory?.path || "/"}
                onClose={() => setLargeFilesOpen(false)}
              />
            )}
            {osc7Open && <SftpOsc7WizardModal sid={sid} onClose={() => setOsc7Open(false)} />}
            <SftpStatusBar
              connected={connected}
              isFtp={isFtp}
              busy={busy}
              transferActive={transferActive}
              cancelRequested={cancelRequested}
              jobs={jobs}
              progress={progress}
              notice={notice}
              directory={directory}
              externalEdits={externalEdits}
              onStopExternalEdit={(editId) => void stopExternalEdit(editId)}
              onCancelTransfer={() => void cancel()}
              onResumeJob={(direction, jobId) => void transfer(direction, true, null, jobId)}
              onDiscardJob={(jobId) =>
                void run(async () => {
                  await ipc.sftpDiscard(sid, jobId);
                  await refreshJobs();
                  setNotice(t("sftp.recordRemovedCompletedFilesAnd"));
                })
              }
            />
          </>
        )}
      </div>
    </aside>
  );
}
