import {
  ArrowLeft,
  ArrowUp,
  Columns2,
  FilePlus,
  FileSearch,
  FolderPlus,
  HardDrive,
  RefreshCw,
  Search,
  Upload,
  Wrench,
} from "lucide-react";
import { Select } from "../Select";
import { useI18n } from "../../lib/i18n";
import { readShellState } from "../../lib/terminalContext";
import { SFTP_BOOKMARKS } from "../../lib/sftpUtils";
import type { RemoteDirectory } from "../../lib/types";
import { joinRemotePath, sftpActiveToggle, sftpBtn } from "./sftpShared";

export interface SftpBreadcrumb {
  label: string;
  target: string;
}

export interface SftpToolbarProps {
  sid: string;
  isFtp: boolean;
  isWide: boolean;
  disabled: boolean;
  accountsBusy: boolean;
  directory: RemoteDirectory | null;
  path: string;
  pathHistoryLength: number;
  loginUser?: string;
  fileUser: string | null;
  users: string[];
  conflict: "abort" | "skip" | "replace";
  followShell: boolean;
  dualPane: boolean;
  grepOpen: boolean;
  breadcrumbs: SftpBreadcrumb[];
  filterQuery: string;
  onNavigateBack: () => void;
  onNavigate: (target: string) => void;
  onPathChange: (nextPath: string) => void;
  onRefresh: () => void;
  onSwitchUser: (user: string) => void;
  onConflictChange: (conflict: "abort" | "skip" | "replace") => void;
  onToggleFollowShell: () => void;
  onToggleDualPane: () => void;
  onUploadFiles: () => void;
  onUploadFolder: () => void;
  onStartCreate: (kind: "file" | "directory") => void;
  onToggleGrep: () => void;
  onOpenLargeFiles?: () => void;
  onOpenOsc7Wizard?: () => void;
  onFilterQueryChange: (query: string) => void;
}

export function SftpToolbar({
  sid,
  isFtp,
  isWide,
  disabled,
  accountsBusy,
  directory,
  path,
  pathHistoryLength,
  loginUser,
  fileUser,
  users,
  conflict,
  followShell,
  dualPane,
  grepOpen,
  breadcrumbs,
  filterQuery,
  onNavigateBack,
  onNavigate,
  onPathChange,
  onRefresh,
  onSwitchUser,
  onConflictChange,
  onToggleFollowShell,
  onToggleDualPane,
  onUploadFiles,
  onUploadFolder,
  onStartCreate,
  onToggleGrep,
  onOpenLargeFiles,
  onOpenOsc7Wizard,
  onFilterQueryChange,
}: SftpToolbarProps) {
  const { t, en } = useI18n();

  return (
    <>
      <div className="sftp-toolbar shrink-0 bg-white/[0.02] backdrop-blur-sm">
        <form
          className="sftp-path flex items-center gap-1.5 border-b border-white/[0.06] p-2"
          onSubmit={(e) => {
            e.preventDefault();
            onNavigate(path);
          }}
        >
          <button
            type="button"
            title={t("sftp.back")}
            aria-label={t("sftp.back")}
            className={`${sftpBtn} w-7 px-0`}
            disabled={disabled || pathHistoryLength === 0}
            onClick={onNavigateBack}
          >
            <ArrowLeft size={13} aria-hidden="true" />
          </button>
          <button
            type="button"
            title={t("sftp.parentDirectory")}
            aria-label={t("sftp.parentDirectory")}
            className={`${sftpBtn} w-7 px-0`}
            disabled={disabled || !directory}
            onClick={() => onNavigate(joinRemotePath(directory!.path, ".."))}
          >
            <ArrowUp size={13} aria-hidden="true" />
          </button>
          <input
            aria-label={t("sftp.remoteDirectory")}
            value={path}
            disabled={disabled}
            onChange={(e) => onPathChange(e.target.value)}
            className="conch-input-glass h-7 min-w-0 flex-1 rounded-md px-2.5 font-mono text-[11px] text-neutral-100"
          />
          <button type="submit" className={sftpBtn} disabled={disabled || !path}>
            {t("sftp.go")}
          </button>
          <button
            type="button"
            title={t("common.refresh")}
            aria-label={t("common.refresh")}
            className={`${sftpBtn} w-7 px-0`}
            disabled={disabled}
            onClick={onRefresh}
          >
            <RefreshCw size={12} aria-hidden="true" />
          </button>
        </form>
        <div className="sftp-actions flex flex-wrap items-center gap-1.5 border-b border-white/[0.06] px-2 py-1.5">
          {!isFtp && (
            <Select
              aria-label={t("sftp.fileAccount")}
              className="min-w-28 !min-h-7 !rounded-md !px-2 !py-1 !text-[11px]"
              disabled={disabled || accountsBusy}
              value={fileUser ?? ""}
              onValueChange={onSwitchUser}
              options={[
                {
                  value: "",
                  label: en ? `Account: ${loginUser ?? "Login"}` : `文件账号：${loginUser ?? "登录账号"}`,
                },
                ...[
                  ...new Set([
                    ...users,
                    ...(fileUser ? [fileUser] : []),
                    ...(readShellState(sid)?.promptUser ? [readShellState(sid)!.promptUser!] : []),
                  ]),
                ]
                  .filter((user) => user !== loginUser)
                  .map((user) => ({ value: user, label: t("sftp.sudo", { user }) })),
              ]}
            />
          )}
          {!isFtp && (
            <Select
              aria-label={t("sftp.conflictPolicy")}
              className="min-w-24 !min-h-7 !rounded-md !px-2 !py-1 !text-[11px]"
              disabled={disabled}
              value={conflict}
              onValueChange={(value) => onConflictChange(value as "abort" | "skip" | "replace")}
              options={[
                { value: "abort", label: t("sftp.stopOnConflict") },
                { value: "skip", label: t("sftp.mergeDirsSkipExisting") },
                {
                  value: "replace",
                  label: t("sftp.mergeDirsBackupOverwrite"),
                },
              ]}
            />
          )}
          {!isFtp && (
            <button
              className={`${sftpBtn} ${followShell ? sftpActiveToggle : ""}`}
              aria-pressed={followShell}
              title={t("sftp.autoFollowShellDirectoryChanges")}
              disabled={disabled}
              onClick={onToggleFollowShell}
            >
              {t("sftp.followTerminal")}
            </button>
          )}
          {!isFtp && isWide && (
            <button
              type="button"
              className={`${sftpBtn} ${dualPane ? sftpActiveToggle : ""}`}
              aria-pressed={dualPane}
              title={t("sftp.toggleLocalRemoteDualPane")}
              disabled={disabled}
              onClick={onToggleDualPane}
            >
              <Columns2 size={12} aria-hidden="true" />
              {t("sftp.dualPane")}
            </button>
          )}
          <span aria-hidden="true" className="mx-0.5 hidden h-4 w-px bg-white/[0.08] sm:inline-block" />
          <button
            title={t("sftp.pickOneOrMoreFiles")}
            className={`${sftpBtn} !border-white/[0.18] !bg-white/[0.09] font-medium !text-white hover:!border-white/[0.28] hover:!bg-white/[0.14]`}
            disabled={disabled || !directory}
            onClick={onUploadFiles}
          >
            <Upload size={12} aria-hidden="true" />
            {t("sftp.uploadFiles")}
          </button>
          <button
            className={sftpBtn}
            title={isFtp ? t("sftp.folderTransferIsUnavailableOver") : undefined}
            disabled={disabled || !directory || isFtp}
            onClick={onUploadFolder}
          >
            {t("sftp.uploadFolder")}
          </button>
          {!isFtp && (
            <button
              type="button"
              className={sftpBtn}
              disabled={disabled || !directory}
              onClick={() => onStartCreate("file")}
            >
              <FilePlus size={12} aria-hidden="true" />
              {t("sftp.newFile")}
            </button>
          )}
          {!isFtp && (
            <button
              type="button"
              className={sftpBtn}
              disabled={disabled || !directory}
              onClick={() => onStartCreate("directory")}
            >
              <FolderPlus size={12} aria-hidden="true" />
              {t("sftp.newFolder")}
            </button>
          )}
          {!isFtp && (
            <button
              type="button"
              className={`${sftpBtn} ${grepOpen ? sftpActiveToggle : ""}`}
              aria-pressed={grepOpen}
              disabled={disabled || !directory}
              onClick={onToggleGrep}
            >
              <FileSearch size={12} aria-hidden="true" />
              {t("sftp.searchContent")}
            </button>
          )}
          {!isFtp && onOpenLargeFiles && (
            <button type="button" className={sftpBtn} disabled={disabled} onClick={onOpenLargeFiles}>
              <HardDrive size={12} aria-hidden="true" />
              {t("shellParity.sftpLargeFiles")}
            </button>
          )}
          {!isFtp && onOpenOsc7Wizard && (
            <button
              type="button"
              className={sftpBtn}
              disabled={disabled}
              onClick={onOpenOsc7Wizard}
              title={t("shellParity.sftpOsc7Wizard")}
            >
              <Wrench size={12} aria-hidden="true" />
              OSC 7
            </button>
          )}
        </div>
      </div>
      {breadcrumbs.length > 0 && (
        <nav
          aria-label={t("sftp.pathBreadcrumbs")}
          className="flex shrink-0 flex-wrap items-center gap-0.5 border-b border-white/[0.06] bg-white/[0.015] px-2.5 py-1 font-mono text-[11px] text-weak"
        >
          {breadcrumbs.map((crumb, idx) => (
            <span key={crumb.target} className="inline-flex items-center gap-0.5">
              {idx > 0 && (
                <span aria-hidden="true" className="text-white/20">
                  /
                </span>
              )}
              <button
                type="button"
                disabled={disabled}
                onClick={() => onNavigate(crumb.target)}
                className={`rounded px-1.5 py-0.5 transition-colors hover:bg-white/[0.08] hover:text-white ${idx === breadcrumbs.length - 1 ? "font-medium text-neutral-100" : ""}`}
              >
                {crumb.label}
              </button>
            </span>
          ))}
        </nav>
      )}
      <div
        data-sftp-bookmarks
        className="flex shrink-0 flex-wrap items-center gap-1.5 border-b border-white/[0.06] bg-white/[0.02] px-2.5 py-1.5 text-[11px]"
      >
        {!isFtp &&
          SFTP_BOOKMARKS.map((b) => (
            <button
              key={b.path}
              type="button"
              disabled={disabled}
              className="rounded-md border border-white/[0.07] bg-white/[0.03] px-2 py-0.5 font-mono text-[11px] text-weak transition-colors hover:border-white/[0.18] hover:bg-white/[0.08] hover:text-neutral-100 disabled:opacity-40"
              onClick={() => onNavigate(b.path)}
            >
              {en && b.path === "." ? "Home" : b.label}
            </button>
          ))}
        <div className="relative ml-auto min-w-28 flex-1 sm:max-w-52">
          <Search
            size={11}
            className="pointer-events-none absolute left-2.5 top-1/2 -translate-y-1/2 text-weak"
            aria-hidden="true"
          />
          <input
            type="search"
            aria-label={t("sftp.filterRemoteFiles")}
            value={filterQuery}
            onChange={(e) => onFilterQueryChange(e.currentTarget.value)}
            placeholder={t("sftp.filterFilenames")}
            className="conch-input-glass h-7 w-full rounded-md pl-7 pr-2.5 text-[11px] text-neutral-100 placeholder:text-weak"
          />
        </div>
      </div>
    </>
  );
}
