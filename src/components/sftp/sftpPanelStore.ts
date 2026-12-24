import type { Dispatch, SetStateAction } from "react";
import { createStore, type StoreApi } from "zustand/vanilla";
import type { SftpSortDir, SftpSortKey } from "../../lib/sftpUtils";
import type {
  RemoteDirectory,
  RemoteEntry,
  RemoteText,
  SavedTransfer,
  TransferProgress,
} from "../../lib/types";

export interface SftpNavigationSlice {
  view: "files" | "transfers";
  directory: RemoteDirectory | null;
  path: string;
  pathHistory: string[];
  selected: RemoteEntry | null;
  quickLookEntry: RemoteEntry | null;
  contextMenu: { entry: RemoteEntry; x: number; y: number } | null;
  checkedNames: string[];
  dualPane: boolean;
  localDir: string;
  localSelectedPaths: string[];
  localRefreshTick: number;
  remoteDragOver: boolean;
  followShell: boolean;
  filterQuery: string;
  sortKey: SftpSortKey;
  sortDir: SftpSortDir;
  fileUser: string | null;
  users: string[];
  accountsBusy: boolean;
  identityNotice: string;
}

export interface SftpTransferSlice {
  transferActive: boolean;
  cancelRequested: boolean;
  jobs: SavedTransfer[];
  queueSummary: { active: number; failed: number };
  conflict: "abort" | "skip" | "replace";
  dropped: string[];
  progress: TransferProgress | null;
  busy: boolean;
  error: string;
  notice: string;
}

export interface SftpEditorSlice {
  drafts: string[];
  editor: RemoteText | null;
  editorDirty: boolean;
  editorBusy: boolean;
  closePending: boolean;
  savingClose: boolean;
  tailPreview: { name: string; fullPath: string; content: string } | null;
}

export interface SftpDialogSlice {
  batchDeleteConfirm: boolean;
  action: "rename" | "delete" | "chmod" | null;
  newName: string;
  chmodMode: string;
  createKind: "file" | "directory" | null;
  createName: string;
  grepOpen: boolean;
  grepQuery: string;
  grepHits: { path: string; line: number; text: string }[] | null;
}

export type SftpPanelData = SftpNavigationSlice & SftpTransferSlice & SftpEditorSlice & SftpDialogSlice;

export interface SftpPanelActions {
  setView: Dispatch<SetStateAction<"files" | "transfers">>;
  setTransferActive: Dispatch<SetStateAction<boolean>>;
  setCancelRequested: Dispatch<SetStateAction<boolean>>;
  setJobs: Dispatch<SetStateAction<SavedTransfer[]>>;
  setQueueSummary: Dispatch<SetStateAction<{ active: number; failed: number }>>;
  setDrafts: Dispatch<SetStateAction<string[]>>;
  setConflict: Dispatch<SetStateAction<"abort" | "skip" | "replace">>;
  setFileUser: Dispatch<SetStateAction<string | null>>;
  setUsers: Dispatch<SetStateAction<string[]>>;
  setAccountsBusy: Dispatch<SetStateAction<boolean>>;
  setIdentityNotice: Dispatch<SetStateAction<string>>;
  setFollowShell: Dispatch<SetStateAction<boolean>>;
  setEditor: Dispatch<SetStateAction<RemoteText | null>>;
  setEditorDirty: Dispatch<SetStateAction<boolean>>;
  setEditorBusy: Dispatch<SetStateAction<boolean>>;
  setClosePending: Dispatch<SetStateAction<boolean>>;
  setSavingClose: Dispatch<SetStateAction<boolean>>;
  setDropped: Dispatch<SetStateAction<string[]>>;
  setDirectory: Dispatch<SetStateAction<RemoteDirectory | null>>;
  setPath: Dispatch<SetStateAction<string>>;
  setPathHistory: Dispatch<SetStateAction<string[]>>;
  setSelected: Dispatch<SetStateAction<RemoteEntry | null>>;
  setQuickLookEntry: Dispatch<SetStateAction<RemoteEntry | null>>;
  setContextMenu: Dispatch<SetStateAction<{ entry: RemoteEntry; x: number; y: number } | null>>;
  setCheckedNames: Dispatch<SetStateAction<string[]>>;
  setBatchDeleteConfirm: Dispatch<SetStateAction<boolean>>;
  setDualPane: Dispatch<SetStateAction<boolean>>;
  setLocalDir: Dispatch<SetStateAction<string>>;
  setLocalSelectedPaths: Dispatch<SetStateAction<string[]>>;
  setLocalRefreshTick: Dispatch<SetStateAction<number>>;
  setRemoteDragOver: Dispatch<SetStateAction<boolean>>;
  setBusy: Dispatch<SetStateAction<boolean>>;
  setError: Dispatch<SetStateAction<string>>;
  setNotice: Dispatch<SetStateAction<string>>;
  setProgress: Dispatch<SetStateAction<TransferProgress | null>>;
  setAction: Dispatch<SetStateAction<"rename" | "delete" | "chmod" | null>>;
  setNewName: Dispatch<SetStateAction<string>>;
  setChmodMode: Dispatch<SetStateAction<string>>;
  setCreateKind: Dispatch<SetStateAction<"file" | "directory" | null>>;
  setCreateName: Dispatch<SetStateAction<string>>;
  setGrepOpen: Dispatch<SetStateAction<boolean>>;
  setGrepQuery: Dispatch<SetStateAction<string>>;
  setGrepHits: Dispatch<SetStateAction<{ path: string; line: number; text: string }[] | null>>;
  setFilterQuery: Dispatch<SetStateAction<string>>;
  setSortKey: Dispatch<SetStateAction<SftpSortKey>>;
  setSortDir: Dispatch<SetStateAction<SftpSortDir>>;
  setTailPreview: Dispatch<SetStateAction<{ name: string; fullPath: string; content: string } | null>>;
  resetForUserSwitch: (nextUser: string | null) => void;
  applyDirectoryListing: (result: RemoteDirectory) => void;
}

export type SftpPanelStoreState = SftpPanelData & SftpPanelActions;
export type SftpPanelStore = StoreApi<SftpPanelStoreState>;

export function createSftpPanelStore(opts: {
  isFtp: boolean;
  initialPath?: string;
  defaultDualPane?: boolean;
}): SftpPanelStore {
  return createStore<SftpPanelStoreState>((set) => {
    function setter<K extends keyof SftpPanelData>(key: K): Dispatch<SetStateAction<SftpPanelData[K]>> {
      return (value) => {
        set((prev) => {
          const next =
            typeof value === "function"
              ? (value as (prevState: SftpPanelData[K]) => SftpPanelData[K])(prev[key])
              : value;
          return Object.is(next, prev[key]) ? prev : ({ [key]: next } as Partial<SftpPanelStoreState>);
        });
      };
    }

    return {
      // Navigation
      view: "files",
      directory: null,
      path: opts.initialPath ?? ".",
      pathHistory: [],
      selected: null,
      quickLookEntry: null,
      contextMenu: null,
      checkedNames: [],
      dualPane: Boolean(opts.defaultDualPane && !opts.isFtp),
      localDir: "",
      localSelectedPaths: [],
      localRefreshTick: 0,
      remoteDragOver: false,
      followShell: !opts.isFtp && !opts.initialPath,
      filterQuery: "",
      sortKey: "name",
      sortDir: "asc",
      fileUser: null,
      users: [],
      accountsBusy: false,
      identityNotice: "",

      // Transfer
      transferActive: false,
      cancelRequested: false,
      jobs: [],
      queueSummary: { active: 0, failed: 0 },
      conflict: "abort",
      dropped: [],
      progress: null,
      busy: false,
      error: "",
      notice: "",

      // Editor
      drafts: [],
      editor: null,
      editorDirty: false,
      editorBusy: false,
      closePending: false,
      savingClose: false,
      tailPreview: null,

      // Dialogs
      batchDeleteConfirm: false,
      action: null,
      newName: "",
      chmodMode: "644",
      createKind: null,
      createName: "",
      grepOpen: false,
      grepQuery: "",
      grepHits: null,

      // Setters
      setView: setter("view"),
      setTransferActive: setter("transferActive"),
      setCancelRequested: setter("cancelRequested"),
      setJobs: setter("jobs"),
      setQueueSummary: setter("queueSummary"),
      setDrafts: setter("drafts"),
      setConflict: setter("conflict"),
      setFileUser: setter("fileUser"),
      setUsers: setter("users"),
      setAccountsBusy: setter("accountsBusy"),
      setIdentityNotice: setter("identityNotice"),
      setFollowShell: setter("followShell"),
      setEditor: setter("editor"),
      setEditorDirty: setter("editorDirty"),
      setEditorBusy: setter("editorBusy"),
      setClosePending: setter("closePending"),
      setSavingClose: setter("savingClose"),
      setDropped: setter("dropped"),
      setDirectory: setter("directory"),
      setPath: setter("path"),
      setPathHistory: setter("pathHistory"),
      setSelected: setter("selected"),
      setQuickLookEntry: setter("quickLookEntry"),
      setContextMenu: setter("contextMenu"),
      setCheckedNames: setter("checkedNames"),
      setBatchDeleteConfirm: setter("batchDeleteConfirm"),
      setDualPane: setter("dualPane"),
      setLocalDir: setter("localDir"),
      setLocalSelectedPaths: setter("localSelectedPaths"),
      setLocalRefreshTick: setter("localRefreshTick"),
      setRemoteDragOver: setter("remoteDragOver"),
      setBusy: setter("busy"),
      setError: setter("error"),
      setNotice: setter("notice"),
      setProgress: setter("progress"),
      setAction: setter("action"),
      setNewName: setter("newName"),
      setChmodMode: setter("chmodMode"),
      setCreateKind: setter("createKind"),
      setCreateName: setter("createName"),
      setGrepOpen: setter("grepOpen"),
      setGrepQuery: setter("grepQuery"),
      setGrepHits: setter("grepHits"),
      setFilterQuery: setter("filterQuery"),
      setSortKey: setter("sortKey"),
      setSortDir: setter("sortDir"),
      setTailPreview: setter("tailPreview"),

      resetForUserSwitch: (nextUser) =>
        set({
          fileUser: nextUser,
          directory: null,
          pathHistory: [],
          selected: null,
          quickLookEntry: null,
          contextMenu: null,
          action: null,
          progress: null,
          jobs: [],
          drafts: [],
        }),

      applyDirectoryListing: (result) =>
        set({
          directory: result,
          path: result.path,
          selected: null,
          quickLookEntry: null,
          contextMenu: null,
          checkedNames: [],
          batchDeleteConfirm: false,
          action: null,
        }),
    };
  });
}
