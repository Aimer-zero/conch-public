import { useMemo } from "react";
import { File, Folder, Link } from "lucide-react";
import { useI18n } from "../../lib/i18n";
import type { SftpSortDir, SftpSortKey } from "../../lib/sftpUtils";
import type { RemoteDirectory, RemoteEntry } from "../../lib/types";
import { useVirtualRows } from "../../lib/virtualRows";
import { formatBytes, joinRemotePath } from "./sftpShared";

const shortDateFormatter = new Intl.DateTimeFormat(undefined, {
  month: "2-digit",
  day: "2-digit",
  hour: "2-digit",
  minute: "2-digit",
});
const fullDateFormatter = new Intl.DateTimeFormat();

export interface SftpFileTableProps {
  directory: RemoteDirectory | null;
  sortedEntries: RemoteEntry[];
  busy: boolean;
  disabled: boolean;
  isWide: boolean;
  dualActive: boolean;
  remoteDragOver: boolean;
  allRemoteChecked: boolean;
  checkedNames: string[];
  selected: RemoteEntry | null;
  sortKey: SftpSortKey;
  sortDir: SftpSortDir;
  onRemoteDragOverChange: (over: boolean) => void;
  onDropLocalPaths: (paths: string[]) => void;
  onToggleSelectAll: () => void;
  onToggleSort: (key: SftpSortKey) => void;
  onToggleCheck: (name: string) => void;
  onSelectEntry: (entry: RemoteEntry) => void;
  onContextMenuEntry: (entry: RemoteEntry, x: number, y: number) => void;
  onOpenDirectory: (targetPath: string) => void;
  onOpenFile: (entry: RemoteEntry) => void;
}

export function SftpFileTable({
  directory,
  sortedEntries,
  busy,
  disabled,
  isWide,
  dualActive,
  remoteDragOver,
  allRemoteChecked,
  checkedNames,
  selected,
  sortKey,
  sortDir,
  onRemoteDragOverChange,
  onDropLocalPaths,
  onToggleSelectAll,
  onToggleSort,
  onToggleCheck,
  onSelectEntry,
  onContextMenuEntry,
  onOpenDirectory,
  onOpenFile,
}: SftpFileTableProps) {
  const { t } = useI18n();
  const checkedSet = useMemo(() => new Set(checkedNames), [checkedNames]);
  const virtual = useVirtualRows(sortedEntries.length, 32, 16, 120);
  const colSpan = isWide ? 4 : 3;

  return (
    <div
      ref={virtual.containerRef}
      onScroll={virtual.onScroll}
      className={`min-h-0 flex-1 overflow-auto bg-black/20 ${remoteDragOver ? "ring-1 ring-inset ring-white/35 bg-white/[0.04]" : ""}`}
      onDragOver={(e) => {
        if (e.dataTransfer.types.includes("application/x-conch-local-paths")) {
          e.preventDefault();
          e.dataTransfer.dropEffect = "copy";
          onRemoteDragOverChange(true);
        }
      }}
      onDragLeave={() => onRemoteDragOverChange(false)}
      onDrop={(e) => {
        onRemoteDragOverChange(false);
        const raw = e.dataTransfer.getData("application/x-conch-local-paths");
        if (!raw || disabled || !directory) return;
        e.preventDefault();
        try {
          const paths = JSON.parse(raw) as string[];
          if (Array.isArray(paths) && paths.length > 0) {
            onDropLocalPaths(paths);
          }
        } catch {
          /* ignore */
        }
      }}
    >
      {busy && !directory && <p className="p-4 text-weak">{t("sftp.loadingDirectory")}</p>}
      {!busy && directory?.entries.length === 0 && (
        <p className="p-6 text-center text-weak">{t("sftp.thisDirectoryIsEmpty")}</p>
      )}
      <table className="w-full table-fixed text-left">
        <thead className="sticky top-0 z-10 bg-sidebar/95 text-[11px] text-weak backdrop-blur-md">
          <tr>
            <th className="w-8 px-2.5 py-2">
              <input
                type="checkbox"
                aria-label={t("sftp.selectAllRemoteFiles")}
                checked={allRemoteChecked}
                disabled={disabled || sortedEntries.length === 0}
                onChange={onToggleSelectAll}
              />
            </th>
            <th className="px-3 py-2 font-medium">
              <button
                type="button"
                className="transition-colors hover:text-neutral-100"
                onClick={() => onToggleSort("name")}
              >
                {t("settings.name")}
                {sortKey === "name" ? (sortDir === "asc" ? " ↑" : " ↓") : ""}
              </button>
            </th>
            <th className="w-24 px-2.5 py-2 text-right font-medium">
              <button
                type="button"
                className="transition-colors hover:text-neutral-100"
                onClick={() => onToggleSort("size")}
              >
                {t("sftp.size")}
                {sortKey === "size" ? (sortDir === "asc" ? " ↑" : " ↓") : ""}
              </button>
            </th>
            {isWide && (
              <th className="w-36 px-3 py-2 text-right font-medium">
                <button
                  type="button"
                  className="transition-colors hover:text-neutral-100"
                  onClick={() => onToggleSort("modified")}
                >
                  {t("sftp.modified")}
                  {sortKey === "modified" ? (sortDir === "asc" ? " ↑" : " ↓") : ""}
                </button>
              </th>
            )}
          </tr>
        </thead>
        <tbody>
          {virtual.topSpacerPx > 0 && (
            <tr aria-hidden="true">
              <td colSpan={colSpan} style={{ height: virtual.topSpacerPx, padding: 0 }} />
            </tr>
          )}
          {sortedEntries.slice(virtual.startIndex, virtual.endIndex).map((entry) => {
            const isChecked = checkedSet.has(entry.name);
            const isSelected = selected?.name === entry.name;
            const rawMs = entry.modified != null ? Number(entry.modified) * 1000 : Number.NaN;
            const modDate = Number.isFinite(rawMs) ? new Date(rawMs) : null;
            const validModDate = modDate && !Number.isNaN(modDate.getTime()) ? modDate : null;
            return (
              <tr
                key={entry.name}
                draggable={dualActive && !disabled}
                onDragStart={(e) => {
                  const names = isChecked && checkedNames.length > 0 ? checkedNames : [entry.name];
                  e.dataTransfer.setData("application/x-conch-remote-names", JSON.stringify(names));
                  e.dataTransfer.effectAllowed = "copy";
                }}
                onContextMenu={(e) => {
                  if (disabled) return;
                  e.preventDefault();
                  e.stopPropagation();
                  onContextMenuEntry(entry, e.clientX, e.clientY);
                }}
                className={`transition-colors ${isSelected || isChecked ? "bg-white/[0.07]" : "hover:bg-white/[0.035]"}`}
              >
                <td className="px-2.5">
                  <input
                    type="checkbox"
                    aria-label={t("sftp.select", { name: entry.name })}
                    checked={isChecked}
                    disabled={disabled}
                    onClick={(e) => e.stopPropagation()}
                    onChange={() => onToggleCheck(entry.name)}
                  />
                </td>
                <td className="px-2">
                  <button
                    data-sftp-entry-btn=""
                    disabled={disabled}
                    aria-pressed={isSelected}
                    title={`${entry.name}${entry.modified && validModDate ? ` · ${fullDateFormatter.format(validModDate)}` : ""}`}
                    className="flex w-full items-center gap-2 rounded px-1 py-1.5 text-left text-neutral-200 transition-colors hover:text-white focus-visible:outline focus-visible:outline-accent"
                    onClick={() => onSelectEntry(entry)}
                    onDoubleClick={() => {
                      if (entry.kind === "directory")
                        onOpenDirectory(joinRemotePath(directory!.path, entry.name));
                      else onOpenFile(entry);
                    }}
                    onKeyDown={(e) => {
                      if (e.key === "Enter") {
                        e.preventDefault();
                        if (entry.kind === "directory")
                          onOpenDirectory(joinRemotePath(directory!.path, entry.name));
                        else onOpenFile(entry);
                      }
                    }}
                  >
                    {entry.kind === "directory" ? (
                      <Folder size={14} className="shrink-0 text-neutral-200" aria-hidden="true" />
                    ) : entry.kind === "link" ? (
                      <Link size={14} className="shrink-0 text-neutral-400" aria-hidden="true" />
                    ) : (
                      <File size={14} className="shrink-0 text-weak" aria-hidden="true" />
                    )}
                    <span
                      className={`truncate ${entry.kind === "directory" ? "font-medium text-neutral-100" : ""}`}
                    >
                      {entry.name}
                    </span>
                  </button>
                </td>
                <td className="px-2.5 text-right font-mono text-[11px] tabular-nums text-weak">
                  {entry.kind === "file" && entry.size !== null ? formatBytes(entry.size) : "—"}
                </td>
                {isWide && (
                  <td className="px-3 text-right font-mono text-[10px] tabular-nums text-weak">
                    {validModDate == null ? "—" : shortDateFormatter.format(validModDate)}
                  </td>
                )}
              </tr>
            );
          })}
          {virtual.bottomSpacerPx > 0 && (
            <tr aria-hidden="true">
              <td colSpan={colSpan} style={{ height: virtual.bottomSpacerPx, padding: 0 }} />
            </tr>
          )}
        </tbody>
      </table>
    </div>
  );
}
