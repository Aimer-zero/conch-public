import {
  Archive,
  Bot,
  Download,
  Eye,
  File,
  Folder,
  Link,
  PackageOpen,
  Pencil,
  PenLine,
  ScrollText,
  Shield,
  Trash2,
  X,
} from "lucide-react";
import { useI18n } from "../../lib/i18n";
import type { RemoteDirectory, RemoteEntry } from "../../lib/types";
import {
  collapseSftpError,
  formatBytes,
  isArchiveFile,
  sftpActiveToggle,
  sftpBtn,
  sftpDangerBtn,
  sftpPrimaryMini,
} from "./sftpShared";

export interface SftpSelectionBarProps {
  selected: RemoteEntry;
  isFtp: boolean;
  disabled: boolean;
  canDownloadSelected: boolean;
  quickLookEntry: RemoteEntry | null;
  onToggleQuickLook: (entry: RemoteEntry) => void;
  onEdit: (entry: RemoteEntry) => void;
  onTail: (entry: RemoteEntry) => void;
  onDownload: () => void;
  onStartRename: (entry: RemoteEntry) => void;
  onStartChmod: (entry: RemoteEntry) => void;
  onArchive: (entry: RemoteEntry, mode: "pack" | "extract") => void;
  onAskAi: (entry: RemoteEntry) => void;
  onStartDelete: () => void;
  onClearSelection: () => void;
}

export function SftpSelectionBar({
  selected,
  isFtp,
  disabled,
  canDownloadSelected,
  quickLookEntry,
  onToggleQuickLook,
  onEdit,
  onTail,
  onDownload,
  onStartRename,
  onStartChmod,
  onArchive,
  onAskAi,
  onStartDelete,
  onClearSelection,
}: SftpSelectionBarProps) {
  const { t } = useI18n();

  return (
    <div
      role="region"
      aria-label={t("sftp.selectedItemActions")}
      className="flex shrink-0 flex-wrap items-center justify-between gap-2 border-b border-white/[0.1] bg-white/[0.035] px-3 py-1.5 text-[11px]"
    >
      <div className="flex min-w-0 items-center gap-2">
        {selected.kind === "directory" ? (
          <Folder size={13} className="shrink-0 text-neutral-200" aria-hidden="true" />
        ) : selected.kind === "link" ? (
          <Link size={13} className="shrink-0 text-neutral-300" aria-hidden="true" />
        ) : (
          <File size={13} className="shrink-0 text-neutral-300" aria-hidden="true" />
        )}
        <span className="max-w-44 truncate font-mono font-medium text-neutral-100" title={selected.name}>
          {selected.name}
        </span>
        {selected.kind === "file" && selected.size !== null && (
          <span className="rounded-full bg-white/[0.06] px-1.5 py-0.5 font-mono text-[10px] tabular-nums text-weak">
            {formatBytes(selected.size)}
          </span>
        )}
      </div>
      <div className="flex flex-wrap items-center gap-1.5">
        {!isFtp && selected.kind === "file" && (
          <>
            <button
              type="button"
              className={`${sftpBtn} ${quickLookEntry?.name === selected.name ? sftpActiveToggle : ""}`}
              aria-pressed={quickLookEntry?.name === selected.name}
              title={t("sftp.quickLookPreviewSpace")}
              disabled={disabled}
              onClick={() => onToggleQuickLook(selected)}
            >
              <Eye size={11} aria-hidden="true" />
              {t("sftp.quickLook")}
            </button>
            <button type="button" className={sftpBtn} disabled={disabled} onClick={() => onEdit(selected)}>
              <Pencil size={11} aria-hidden="true" />
              {t("common.edit")}
            </button>
            <button
              type="button"
              className={sftpBtn}
              title={t("sftp.readLast200LinesOf")}
              disabled={disabled}
              onClick={() => onTail(selected)}
            >
              <ScrollText size={11} aria-hidden="true" />
              {t("sftp.tail")}
            </button>
          </>
        )}
        <button
          type="button"
          className={sftpBtn}
          disabled={disabled || !canDownloadSelected}
          onClick={onDownload}
        >
          <Download size={11} aria-hidden="true" />
          {t("sftp.download")}
        </button>
        <button type="button" className={sftpBtn} disabled={disabled} onClick={() => onStartRename(selected)}>
          <PenLine size={11} aria-hidden="true" />
          {t("sftp.rename")}
        </button>
        {!isFtp && (
          <button
            type="button"
            className={sftpBtn}
            disabled={disabled}
            onClick={() => onStartChmod(selected)}
          >
            <Shield size={11} aria-hidden="true" />
            {t("sftp.permissions")}
          </button>
        )}
        {!isFtp && (
          <button
            type="button"
            className={sftpBtn}
            title={t("sftp.archiveSelectedEntryAsTar")}
            disabled={disabled}
            onClick={() => onArchive(selected, "pack")}
          >
            <Archive size={11} aria-hidden="true" />
            {t("sftp.archive")}
          </button>
        )}
        {!isFtp && selected.kind === "file" && isArchiveFile(selected.name) && (
          <button
            type="button"
            className={`${sftpBtn} !border-white/[0.16] !bg-white/[0.08] !text-neutral-100`}
            title={t("sftp.extractIntoCurrentDirectory")}
            disabled={disabled}
            onClick={() => onArchive(selected, "extract")}
          >
            <PackageOpen size={11} aria-hidden="true" />
            {t("sftp.extract")}
          </button>
        )}
        {!isFtp && (
          <button
            type="button"
            className={`${sftpBtn} !border-white/[0.14] !text-neutral-100`}
            disabled={disabled}
            onClick={() => onAskAi(selected)}
          >
            <Bot size={11} aria-hidden="true" />
            {t("agent.askAi")}
          </button>
        )}
        <button type="button" className={sftpDangerBtn} disabled={disabled} onClick={onStartDelete}>
          <Trash2 size={11} aria-hidden="true" />
          {t("common.delete")}
        </button>
        <button
          type="button"
          aria-label={t("sftp.clearSelection")}
          title={t("sftp.clearSelection")}
          className="inline-flex h-6 w-6 items-center justify-center rounded-md text-weak transition-colors hover:bg-white/[0.08] hover:text-neutral-100"
          onClick={onClearSelection}
        >
          <X size={12} aria-hidden="true" />
        </button>
      </div>
    </div>
  );
}

export interface SftpDialogsProps {
  connected: boolean;
  disabled: boolean;
  directory: RemoteDirectory | null;
  transferUser?: string;
  drafts: string[];
  identityNotice: string;
  error: string;
  dropped: string[];
  createKind: "file" | "directory" | null;
  createName: string;
  action: "rename" | "delete" | "chmod" | null;
  selected: RemoteEntry | null;
  newName: string;
  chmodMode: string;
  checkedNames: string[];
  batchDeleteConfirm: boolean;
  onOpenDraft: (draftPath: string) => void;
  onDiscardDraft: (draftPath: string) => void;
  onConfirmDropUpload: (paths: string[]) => void;
  onCancelDrop: () => void;
  onCreateNameChange: (name: string) => void;
  onSubmitCreate: () => void;
  onCancelCreate: () => void;
  onNewNameChange: (name: string) => void;
  onChmodModeChange: (mode: string) => void;
  onSubmitAction: () => void;
  onCancelAction: () => void;
  onBatchDownload: () => void;
  onBatchDeleteRequest: () => void;
  onBatchDeleteConfirm: () => void;
  onBatchDeleteCancel: () => void;
  onBatchClear: () => void;
}

export function SftpDialogs({
  connected,
  disabled,
  directory,
  transferUser,
  drafts,
  identityNotice,
  error,
  dropped,
  createKind,
  createName,
  action,
  selected,
  newName,
  chmodMode,
  checkedNames,
  batchDeleteConfirm,
  onOpenDraft,
  onDiscardDraft,
  onConfirmDropUpload,
  onCancelDrop,
  onCreateNameChange,
  onSubmitCreate,
  onCancelCreate,
  onNewNameChange,
  onChmodModeChange,
  onSubmitAction,
  onCancelAction,
  onBatchDownload,
  onBatchDeleteRequest,
  onBatchDeleteConfirm,
  onBatchDeleteCancel,
  onBatchClear,
}: SftpDialogsProps) {
  const { t, en } = useI18n();

  return (
    <>
      {!connected && (
        <p role="alert" className="border-b border-warn/30 bg-warn/10 px-3 py-2 text-warn">
          {t("sftp.connectionLostReconnectBeforeContinu")}
        </p>
      )}
      {drafts.length > 0 && (
        <details className="border-b border-white/[0.07] bg-white/[0.025] px-3 py-2 text-xs text-weak">
          <summary className="cursor-pointer font-medium text-neutral-300">
            {t("sftp.localDrafts", { count: drafts.length })}
          </summary>
          <div className="mt-2 divide-y divide-white/[0.06] rounded-lg border border-white/[0.07] bg-black/25">
            {drafts.map((draftPath) => (
              <div key={draftPath} className="flex items-center gap-2 px-2.5 py-1.5">
                <button
                  className="min-w-0 flex-1 truncate text-left font-mono text-[11px] text-neutral-200 hover:text-white"
                  disabled={disabled}
                  onClick={() => onOpenDraft(draftPath)}
                >
                  {draftPath}
                </button>
                <button className={sftpBtn} disabled={disabled} onClick={() => onDiscardDraft(draftPath)}>
                  {t("sftp.discardDraft")}
                </button>
              </div>
            ))}
          </div>
        </details>
      )}
      {identityNotice && (
        <p className="border-b border-warn/25 bg-warn/10 px-3 py-2 text-warn">{identityNotice}</p>
      )}
      {error && (
        <p role="alert" className="break-words border-b border-danger/30 bg-danger/10 px-3 py-2 text-danger">
          {collapseSftpError(error)}
          {/permission denied|权限不足/i.test(error)
            ? en
              ? `. Active transfer account: ${transferUser ?? "original login"}. Select an authorized user under File Account (requires sudo), connect directly as that user, or run rz in Shell (ZMODEM) as the switched user.`
              : `。当前传输账号：${transferUser ?? "原登录账号"}。请在“文件账号”中选择有权限的用户（需已有 sudo 授权），或用该用户直接连接；也可直接在 Shell 中输入 rz，以当前 Shell 用户（如切换后的账号）上传（ZMODEM）。Shell 切换用户不会改变 SFTP 权限。`
            : t("sftp.refreshOrRetry")}
        </p>
      )}
      {dropped.length > 0 && (
        <div className="space-y-2 border-b border-white/[0.1] bg-white/[0.04] p-3">
          <p className="font-medium text-neutral-100">
            {t("sftp.uploadDroppedItemSTo", { count: dropped.length, path: directory?.path })}
          </p>
          <p className="max-h-20 overflow-auto rounded-lg border border-white/[0.07] bg-black/35 p-2 font-mono text-[11px] break-all text-weak">
            {dropped.join("\n")}
          </p>
          <div className="flex items-center gap-2">
            <button
              className={sftpPrimaryMini}
              disabled={disabled}
              onClick={() => onConfirmDropUpload(dropped)}
            >
              {t("sftp.confirmUpload")}
            </button>
            <button className={sftpBtn} onClick={onCancelDrop}>
              {t("sftp.cancel")}
            </button>
          </div>
        </div>
      )}
      {createKind && directory && (
        <form
          className="flex flex-wrap items-center gap-2 border-b border-white/[0.08] bg-white/[0.03] px-3 py-2.5"
          onSubmit={(e) => {
            e.preventDefault();
            onSubmitCreate();
          }}
        >
          <span className="font-medium text-neutral-200">
            {createKind === "directory" ? t("sftp.newFolder2") : t("sftp.newEmptyFile")}
          </span>
          <input
            autoFocus
            aria-label={createKind === "directory" ? t("sftp.newFolderName") : t("sftp.newFileName")}
            value={createName}
            disabled={disabled}
            onChange={(e) => onCreateNameChange(e.target.value)}
            placeholder={createKind === "directory" ? t("sftp.eGBackups") : t("sftp.eGNotesConf")}
            className="conch-input-glass h-7 min-w-40 flex-1 rounded-md px-2.5 font-mono text-[11px] text-neutral-100"
          />
          <button
            type="submit"
            className={sftpPrimaryMini}
            disabled={
              disabled ||
              !createName.trim() ||
              /[/\\\0]/.test(createName) ||
              [".", ".."].includes(createName.trim())
            }
          >
            {t("sftp.create")}
          </button>
          <button type="button" className={sftpBtn} disabled={disabled} onClick={onCancelCreate}>
            {t("common.cancel")}
          </button>
        </form>
      )}
      {action && selected && (
        <form
          className="space-y-2.5 border-b border-white/[0.08] bg-white/[0.03] p-3"
          onSubmit={(e) => {
            e.preventDefault();
            onSubmitAction();
          }}
        >
          <p className="break-all font-medium text-neutral-200">
            {action === "delete"
              ? t("sftp.deleteThisCannotBeUndone", { name: selected.name })
              : action === "chmod"
                ? t("sftp.changePermissionsForOctalE", { name: selected.name })
                : t("sftp.rename2", { name: selected.name })}
          </p>
          {action === "rename" && (
            <input
              autoFocus
              aria-label={t("sftp.newFilename")}
              value={newName}
              disabled={disabled}
              onChange={(e) => onNewNameChange(e.target.value)}
              className="conch-input-glass h-8 w-full rounded-md px-2.5 font-mono text-xs text-neutral-100"
            />
          )}
          {action === "chmod" && (
            <div className="flex flex-wrap items-center gap-1.5">
              <input
                autoFocus
                aria-label={t("sftp.permissionMode")}
                value={chmodMode}
                disabled={disabled}
                onChange={(e) => onChmodModeChange(e.target.value)}
                placeholder="644"
                className="conch-input-glass h-7 w-28 rounded-md px-2.5 font-mono text-xs text-neutral-100"
              />
              {["644", "755", "600", "700"].map((m) => (
                <button
                  key={m}
                  type="button"
                  disabled={disabled}
                  onClick={() => onChmodModeChange(m)}
                  className={`rounded-md border px-2 py-1 font-mono text-[11px] transition-colors ${chmodMode === m ? "border-white/[0.2] bg-white/[0.11] font-medium text-white" : "border-white/[0.08] bg-white/[0.04] text-weak hover:border-white/[0.18] hover:text-neutral-200"}`}
                >
                  {m}
                </button>
              ))}
            </div>
          )}
          <div className="flex gap-2">
            <button
              className={action === "delete" ? sftpDangerBtn : sftpPrimaryMini}
              type="submit"
              disabled={
                disabled ||
                (action === "rename" &&
                  (!newName || /[/\\\0]/.test(newName) || [".", ".."].includes(newName))) ||
                (action === "chmod" && !/^[0-7]{3,4}$/.test(chmodMode.trim()))
              }
            >
              {action === "delete"
                ? t("common.confirmDelete")
                : action === "chmod"
                  ? t("sftp.applyMode")
                  : t("sftp.confirmRename")}
            </button>
            <button className={sftpBtn} type="button" disabled={disabled} onClick={onCancelAction}>
              {t("common.cancel")}
            </button>
          </div>
        </form>
      )}
      {checkedNames.length > 0 && (
        <div
          role="region"
          aria-label={t("sftp.batchActions")}
          className="flex flex-wrap items-center justify-between gap-2 border-b border-white/[0.1] bg-white/[0.04] px-3 py-1.5 text-[11px]"
        >
          <span className="inline-flex items-center gap-1.5 font-medium text-neutral-100">
            <span aria-hidden="true" className="h-1.5 w-1.5 rounded-full bg-neutral-200" />
            {t("sftp.selected", { count: checkedNames.length })}
          </span>
          <div className="flex flex-wrap items-center gap-1.5">
            <button type="button" disabled={disabled} onClick={onBatchDownload} className={sftpBtn}>
              <Download size={11} aria-hidden="true" />
              {t("sftp.batchDownload")}
            </button>
            {batchDeleteConfirm ? (
              <>
                <span className="text-danger">
                  {t("sftp.deleteTheseItemS", { count: checkedNames.length })}
                </span>
                <button
                  type="button"
                  disabled={disabled}
                  onClick={onBatchDeleteConfirm}
                  className={sftpDangerBtn}
                >
                  {t("sftp.confirmBatchDelete")}
                </button>
                <button type="button" disabled={disabled} onClick={onBatchDeleteCancel} className={sftpBtn}>
                  {t("common.cancel")}
                </button>
              </>
            ) : (
              <button
                type="button"
                disabled={disabled}
                onClick={onBatchDeleteRequest}
                className={sftpDangerBtn}
              >
                {t("sftp.batchDelete")}
              </button>
            )}
            <button type="button" disabled={disabled} onClick={onBatchClear} className={sftpBtn}>
              {t("sftp.clear")}
            </button>
          </div>
        </div>
      )}
    </>
  );
}
