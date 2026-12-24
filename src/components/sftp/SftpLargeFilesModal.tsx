import { useState } from "react";
import { Eraser, HardDrive, LoaderCircle, Search, ShieldAlert, Trash2, X } from "lucide-react";
import { useI18n } from "../../lib/i18n";
import { useDialog } from "../../lib/useDialog";
import { shellParityIpc, type LargeFileEntry } from "../../lib/shellParityIpc";
import { bytes } from "../../lib/monitor";
import { useToastStore } from "../../stores/toast";
import { Select } from "../Select";

export function SftpLargeFilesModal({
  sid,
  initialPath = "/",
  onClose,
}: {
  sid: string;
  initialPath?: string;
  onClose: () => void;
}) {
  const { t } = useI18n();
  const dialogRef = useDialog(onClose);
  const [rootPath, setRootPath] = useState(initialPath || "/");
  const [minSizeMb, setMinSizeMb] = useState("50");
  const [entries, setEntries] = useState<LargeFileEntry[]>([]);
  const [scanning, setScanning] = useState(false);
  const [busyPath, setBusyPath] = useState<string | null>(null);
  const [confirming, setConfirming] = useState<{ path: string; action: "truncate" | "delete" } | null>(null);
  const [error, setError] = useState("");

  const handleScan = async (e?: React.FormEvent) => {
    e?.preventDefault();
    setScanning(true);
    setError("");
    try {
      const result = await shellParityIpc.scanLargeFiles(
        sid,
        [rootPath.trim() || "/"],
        Number(minSizeMb) || 50,
        60,
      );
      setEntries(result);
    } catch (err) {
      setError(String(err));
    } finally {
      setScanning(false);
    }
  };

  const handleClean = async (path: string, action: "truncate" | "delete") => {
    setBusyPath(path);
    setError("");
    try {
      const msg = await shellParityIpc.cleanFile(sid, path, action);
      useToastStore.getState().push("success", msg);
      setConfirming(null);
      if (action === "delete") {
        setEntries((prev) => prev.filter((item) => item.path !== path));
      } else {
        setEntries((prev) => prev.map((item) => (item.path === path ? { ...item, sizeBytes: 0 } : item)));
      }
    } catch (err) {
      setError(String(err));
    } finally {
      setBusyPath(null);
    }
  };

  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/75 p-4 backdrop-blur-sm">
      <div
        ref={dialogRef}
        role="dialog"
        aria-modal="true"
        aria-label={t("shellParity.sftpLargeFiles")}
        tabIndex={-1}
        className="flex max-h-[84vh] w-[760px] max-w-full flex-col overflow-hidden rounded-xl border border-edge bg-panel text-xs shadow-2xl"
      >
        <div className="flex items-center justify-between border-b border-edge bg-sidebar px-4 py-3">
          <div className="flex items-center gap-2">
            <HardDrive size={14} className="text-neutral-300" aria-hidden="true" />
            <h2 className="text-sm font-semibold text-neutral-100">{t("shellParity.sftpLargeFiles")}</h2>
          </div>
          <button
            type="button"
            onClick={onClose}
            aria-label={t("common.close")}
            className="rounded-md p-1.5 text-weak hover:bg-raised hover:text-neutral-100"
          >
            <X size={14} />
          </button>
        </div>

        <form
          onSubmit={(e) => void handleScan(e)}
          className="flex flex-wrap items-end gap-2 border-b border-edge bg-bg/70 px-4 py-3"
        >
          <label className="min-w-44 flex-1 space-y-1">
            <span className="text-[11px] text-weak">{t("shellParity.sftpLargeFilesPath")}</span>
            <input
              value={rootPath}
              onChange={(e) => setRootPath(e.target.value)}
              placeholder="/var/log"
              className="conch-input-glass h-8 w-full rounded-md px-2.5 font-mono text-xs"
            />
          </label>
          <label className="w-36 space-y-1">
            <span className="text-[11px] text-weak">{t("shellParity.sftpLargeFilesMinMb")}</span>
            <Select
              aria-label={t("shellParity.sftpLargeFilesMinMb")}
              className="w-full"
              value={minSizeMb}
              onValueChange={setMinSizeMb}
              options={[
                { value: "10", label: "≥ 10 MB" },
                { value: "50", label: "≥ 50 MB" },
                { value: "100", label: "≥ 100 MB" },
                { value: "500", label: "≥ 500 MB" },
                { value: "1024", label: "≥ 1 GB" },
              ]}
            />
          </label>
          <button
            type="submit"
            disabled={scanning}
            className="inline-flex h-8 items-center gap-1.5 rounded-md bg-neutral-100 px-3.5 text-xs font-medium text-bg hover:bg-white disabled:opacity-40"
          >
            {scanning ? <LoaderCircle size={12} className="animate-spin" /> : <Search size={12} />}
            {t("shellParity.sftpLargeFilesScan")}
          </button>
        </form>

        <div className="min-h-0 flex-1 overflow-y-auto p-4">
          {error && (
            <p
              role="alert"
              className="mb-3 rounded-md border border-danger/30 bg-danger/10 p-2.5 text-danger"
            >
              {error}
            </p>
          )}
          {entries.length === 0 && !scanning ? (
            <div className="rounded-lg border border-edge bg-bg py-10 text-center text-weak">
              {t("shellParity.sftpLargeFilesScan")}
            </div>
          ) : (
            <div className="divide-y divide-edge overflow-hidden rounded-lg border border-edge bg-bg">
              {entries.map((entry) => {
                const isConfirm = confirming?.path === entry.path;
                return (
                  <div
                    key={entry.path}
                    className="flex flex-wrap items-center justify-between gap-2 px-3 py-2.5"
                  >
                    <div className="min-w-0 flex-1">
                      <p className="truncate font-mono text-[11.5px] text-neutral-100" title={entry.path}>
                        {entry.path}
                      </p>
                      <div className="mt-0.5 flex items-center gap-2 text-[10.5px] text-weak">
                        <span className="font-mono tabular-nums text-neutral-300">
                          {bytes(entry.sizeBytes)}
                        </span>
                        {entry.protected && (
                          <span className="inline-flex items-center gap-1 rounded border border-warn/35 bg-warn/10 px-1.5 py-0.5 text-[10px] text-warn">
                            <ShieldAlert size={10} />
                            {t("shellParity.sftpLargeFilesProtected")}
                          </span>
                        )}
                      </div>
                    </div>
                    <div className="flex shrink-0 items-center gap-1.5">
                      {isConfirm ? (
                        <>
                          <button
                            type="button"
                            disabled={busyPath === entry.path}
                            onClick={() => void handleClean(entry.path, confirming.action)}
                            className="rounded-md border border-danger/45 bg-danger/20 px-2.5 py-1 text-[11px] font-medium text-danger hover:bg-danger/30"
                          >
                            {confirming.action === "truncate"
                              ? t("shellParity.sftpLargeFilesTruncate")
                              : t("shellParity.sftpLargeFilesDelete")}
                          </button>
                          <button
                            type="button"
                            onClick={() => setConfirming(null)}
                            className="rounded-md border border-edge bg-panel px-2 py-1 text-[11px] text-neutral-300 hover:bg-raised"
                          >
                            {t("common.cancel")}
                          </button>
                        </>
                      ) : (
                        <>
                          <button
                            type="button"
                            disabled={entry.protected || busyPath === entry.path}
                            onClick={() => setConfirming({ path: entry.path, action: "truncate" })}
                            className="inline-flex items-center gap-1 rounded-md border border-edge bg-panel px-2 py-1 text-[11px] text-neutral-200 hover:bg-raised disabled:opacity-35"
                          >
                            <Eraser size={11} />
                            {t("shellParity.sftpLargeFilesTruncate")}
                          </button>
                          <button
                            type="button"
                            disabled={entry.protected || busyPath === entry.path}
                            onClick={() => setConfirming({ path: entry.path, action: "delete" })}
                            className="inline-flex items-center gap-1 rounded-md border border-danger/30 bg-danger/10 px-2 py-1 text-[11px] text-danger hover:bg-danger/20 disabled:opacity-35"
                          >
                            <Trash2 size={11} />
                            {t("shellParity.sftpLargeFilesDelete")}
                          </button>
                        </>
                      )}
                    </div>
                  </div>
                );
              })}
            </div>
          )}
        </div>
      </div>
    </div>
  );
}
