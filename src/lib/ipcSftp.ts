import { Channel, invoke } from "@tauri-apps/api/core";
import { historyRequest } from "./ipcTerminal";
import type {
  EditorDraft,
  RecursiveSyncPlan,
  RemoteDirectory,
  RemoteText,
  SavedTransfer,
  SftpTransportStatus,
  TransferDirection,
  TransferProgress,
  TransferQueueRow,
} from "./types";

export const ipcSftp = {
  // SFTP / FTP browsing & file operations
  sftpUsers: (sid: string) => invoke<{ user: string | null; users: string[] }>("sftp_users", { sid }),
  sftpSetUser: (sid: string, user: string | null) => invoke<void>("sftp_set_user", { sid, user }),
  sftpTransportMode: (sid: string) => invoke<SftpTransportStatus>("sftp_transport_mode", { sid }),
  sftpList: (sid: string, path: string) =>
    invoke<RemoteDirectory>(sid.startsWith("ftp:") ? "ftp_list" : "sftp_list", { sid, path }),
  sftpChange: (sid: string, dir: string, name: string, action: "rename" | "delete", newName: string | null) =>
    invoke<void>(sid.startsWith("ftp:") ? "ftp_change" : "sftp_change", { sid, dir, name, action, newName }),
  sftpCreate: (sid: string, dir: string, name: string, kind: "file" | "directory") =>
    invoke<void>("sftp_create", { sid, dir, name, kind }),
  sftpChmod: (sid: string, path: string, mode: string) => invoke<void>("sftp_chmod", { sid, path, mode }),
  sftpArchive: (sid: string, path: string, action: "pack" | "extract" | "pack_zip", opId?: string) =>
    invoke<string>("sftp_archive", { sid, path, action, ...(opId ? { opId } : {}) }),
  sftpTail: (sid: string, path: string, lines = 200) => invoke<string>("sftp_tail", { sid, path, lines }),
  sftpGrep: (sid: string, dir: string, query: string) =>
    invoke<{ path: string; line: number; text: string }[]>("sftp_grep", { sid, dir, query }),

  // Remote text editing & editor drafts
  sftpReadText: (sid: string, path: string) => invoke<RemoteText>("sftp_read_text", { sid, path }),
  sftpSaveText: (sid: string, expected: RemoteText, text: string) =>
    invoke<{ document: RemoteText; backupPath: string }>("sftp_save_text", { sid, expected, text }),
  editorDraftLoad: (sid: string, path: string, scope?: string) =>
    historyRequest<EditorDraft | null>(sid, "editor_draft_load", {
      path,
      scope: scope ?? null,
    }),
  editorDraftSave: (sid: string, original: RemoteText, text: string) =>
    historyRequest<void>(sid, "editor_draft_save", { original, text }),
  editorDraftDelete: (sid: string, path: string, scope?: string) =>
    historyRequest<void>(sid, "editor_draft_delete", { path, scope: scope ?? null }),
  editorDraftList: (sid: string) => historyRequest<string[]>(sid, "editor_draft_list"),
  editorSetDirty: (sid: string, dirty: boolean) => historyRequest<void>(sid, "editor_set_dirty", { dirty }),

  // Transfers, queue & directory sync
  sftpTransfer: (
    sid: string,
    dir: string,
    name: string | null,
    direction: TransferDirection,
    onProgress: (p: TransferProgress) => void,
    retry = false,
    paths: string[] | null = null,
    jobId: string | null = null,
    conflict: "abort" | "skip" | "replace" = "abort",
  ) => {
    const progress = new Channel<TransferProgress>();
    progress.onmessage = onProgress;
    return invoke<string | null>(sid.startsWith("ftp:") ? "ftp_transfer" : "sftp_transfer", {
      sid,
      dir,
      name,
      direction,
      progress,
      retry,
      paths,
      jobId,
      ...(!sid.startsWith("ftp:") ? { conflict } : {}),
    });
  },
  sftpCancel: (sid: string) => invoke<void>(sid.startsWith("ftp:") ? "ftp_cancel" : "sftp_cancel", { sid }),
  sftpJobs: (sid: string) => invoke<SavedTransfer[]>("sftp_jobs_list", { sid }),
  sftpDiscard: (sid: string, id: string) => invoke<void>("sftp_job_discard", { sid, id }),
  transferQueueList: () => invoke<TransferQueueRow[]>("transfer_queue_list"),
  transferQueueCancel: (id: string) => invoke<void>("transfer_queue_cancel", { id }),
  transferQueueForget: (id: string) => invoke<void>("transfer_queue_forget", { id }),
  sftpSyncCompareRecursive: (
    sid: string,
    localDir: string,
    remoteDir: string,
    excludes: string[],
    maxDepth?: number,
  ) =>
    invoke<RecursiveSyncPlan>("sftp_sync_compare_recursive", {
      sid,
      localDir,
      remoteDir,
      excludes,
      maxDepth: maxDepth ?? 6,
    }),
  sftpSyncDownloadFile: (sid: string, remotePath: string, localPath: string) =>
    invoke<void>("sftp_sync_download_file", { sid, remotePath, localPath }),

  // Local file browser (dual-pane SFTP)
  localDirList: (dir?: string | null) =>
    invoke<{
      path: string;
      entries: { name: string; kind: string; size: number | null; modified: number | null }[];
    } | null>("local_dir_list", { dir: dir ?? null }),
  localMkdir: (path: string) => invoke<void>("local_mkdir", { path }),
  localRename: (from: string, to: string) => invoke<void>("local_rename", { from, to }),
  localDelete: (path: string) => invoke<void>("local_delete", { path }),

  // FTP sessions
  ftpConnect: (
    sid: string,
    config: { host: string; port: number; username: string; tls: boolean },
    password: string,
  ) => invoke<RemoteDirectory>("ftp_connect", { sid, config, password }),
  ftpDisconnect: (sid: string) => invoke<void>("ftp_disconnect", { sid }),
};
