import { ExternalLink, X } from "lucide-react";
import { useI18n } from "../../lib/i18n";
import type { ExternalEditSession } from "../../lib/parityV2Ipc";
import type { RemoteDirectory, SavedTransfer, TransferDirection, TransferProgress } from "../../lib/types";
import { formatBytes, sftpBtn, sftpDangerBtn, sftpPrimaryMini } from "./sftpShared";

export interface SftpStatusBarProps {
  connected: boolean;
  isFtp: boolean;
  busy: boolean;
  transferActive: boolean;
  cancelRequested: boolean;
  jobs: SavedTransfer[];
  progress: TransferProgress | null;
  notice: string;
  directory: RemoteDirectory | null;
  externalEdits?: ExternalEditSession[];
  onStopExternalEdit?: (editId: string) => void;
  onCancelTransfer: () => void;
  onResumeJob: (direction: TransferDirection, jobId: string) => void;
  onDiscardJob: (jobId: string) => void;
}

export function SftpStatusBar({
  connected,
  isFtp: _isFtp,
  busy,
  transferActive,
  cancelRequested,
  jobs,
  progress,
  notice,
  directory,
  externalEdits = [],
  onStopExternalEdit,
  onCancelTransfer,
  onResumeJob,
  onDiscardJob,
}: SftpStatusBarProps) {
  const { t } = useI18n();

  return (
    <div
      className="max-h-36 shrink-0 space-y-1.5 overflow-auto border-t border-white/[0.07] bg-white/[0.02] px-3.5 py-2 text-[11px] text-weak backdrop-blur-md"
      role="status"
    >
      {transferActive && (
        <button className={sftpDangerBtn} disabled={cancelRequested} onClick={onCancelTransfer}>
          {cancelRequested ? t("common.cancelling") : t("sftp.cancelTransfer")}
        </button>
      )}
      {!busy && jobs.length > 0 && (
        <div className="conch-glass-card overflow-hidden rounded-lg">
          <p className="border-b border-white/[0.06] px-3 py-1.5 text-neutral-300">
            {t("sftp.incompleteTransfersResumableAfterRec")}
          </p>
          <div className="divide-y divide-white/[0.06]">
            {jobs.map((job) => (
              <div key={job.id} className="flex flex-wrap items-center gap-2 px-3 py-2">
                <span
                  className="min-w-0 flex-1 truncate font-mono text-[11px] tabular-nums text-neutral-200"
                  title={job.destination}
                >
                  {job.destination} · {job.done}/{job.total} {t("sftp.items")}
                </span>
                <button
                  className={sftpPrimaryMini}
                  disabled={!connected || job.running}
                  onClick={() => onResumeJob(job.direction, job.id)}
                >
                  {job.running
                    ? t("sftp.transferring")
                    : job.direction === "download"
                      ? t("sftp.resumeDownload")
                      : t("sftp.resumeUpload")}
                </button>
                <button
                  className={sftpBtn}
                  disabled={!connected || job.running}
                  onClick={() => onDiscardJob(job.id)}
                >
                  {t("sftp.dismiss")}
                </button>
              </div>
            ))}
          </div>
        </div>
      )}
      {busy && (
        <p className="text-neutral-300">
          {cancelRequested
            ? t("sftp.stoppingTransferWaitingForResult")
            : progress?.phase === "queued"
              ? t("sftp.queued")
              : progress?.phase === "scanning"
                ? t("sftp.scanningDirectory")
                : progress?.phase === "complete"
                  ? t("sftp.refreshingDirectory")
                  : progress
                    ? t("sftp.transferring2")
                    : t("common.processing")}
        </p>
      )}
      {progress && progress.phase !== "scanning" && (
        <>
          <progress
            aria-label={t("sftp.fileTransferProgress")}
            className="block h-1.5 w-full overflow-hidden rounded-full bg-white/[0.08] accent-neutral-300 [&::-webkit-progress-bar]:rounded-full [&::-webkit-progress-bar]:bg-white/[0.08] [&::-webkit-progress-value]:rounded-full [&::-webkit-progress-value]:bg-neutral-300 [&::-webkit-progress-value]:transition-all"
            max={Math.max(progress.total, 1)}
            value={progress.phase === "complete" ? Math.max(progress.total, 1) : progress.transferred}
          />
          <p className="font-mono text-[10px] tabular-nums text-neutral-300">
            {progress.itemsDone} / {progress.itemsTotal} {t("sftp.items")} ·{" "}
            {formatBytes(progress.transferred)} / {formatBytes(progress.total)}
          </p>
          {progress.currentPath && (
            <p className="truncate font-mono text-[10px] text-weak" title={progress.currentPath}>
              {progress.currentPath}
            </p>
          )}
        </>
      )}
      {notice && <p className="break-all text-ok">{notice}</p>}
      {externalEdits.length > 0 && (
        <div className="flex flex-wrap items-center gap-1.5 rounded-lg border border-accent/25 bg-accent/[0.08] px-2.5 py-1.5 text-[10.5px]">
          <span className="inline-flex items-center gap-1 font-medium text-neutral-100">
            <ExternalLink size={11} aria-hidden="true" />
            {t("sftp.externalSyncActive", { count: externalEdits.length })}
          </span>
          {externalEdits.map((ed) => {
            const base = ed.remotePath.split("/").pop() || ed.remotePath;
            return (
              <span
                key={ed.editId}
                title={`${ed.remotePath} (${ed.editorCommand})`}
                className="inline-flex items-center gap-1.5 rounded-md border border-white/[0.08] bg-bg/80 px-1.5 py-0.5 font-mono text-[10px] text-neutral-200"
              >
                <span className="max-w-[140px] truncate">{base}</span>
                {ed.syncCount > 0 && <span className="text-ok">#{ed.syncCount}</span>}
                {onStopExternalEdit && (
                  <button
                    type="button"
                    aria-label={`${t("sftp.externalSyncStop")} ${base}`}
                    title={t("sftp.externalSyncStop")}
                    onClick={() => onStopExternalEdit(ed.editId)}
                    className="text-weak hover:text-danger"
                  >
                    <X size={10} aria-hidden="true" />
                  </button>
                )}
              </span>
            );
          })}
        </div>
      )}
      <p className="flex flex-wrap items-center justify-between gap-2 text-[10px]">
        <span className="font-mono tabular-nums text-neutral-300">
          {directory ? t("sftp.items2", { count: directory.entries.length }) : t("sftp.notLoadedYet")}
        </span>
      </p>
    </div>
  );
}
