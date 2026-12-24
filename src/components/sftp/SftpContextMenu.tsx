import { useEffect, useLayoutEffect, useRef, useState } from "react";
import {
  Archive,
  Bot,
  Copy,
  Download,
  ExternalLink,
  Eye,
  FolderOpen,
  Link2,
  PackageOpen,
  Pencil,
  PenLine,
  ScrollText,
  Shield,
  Trash2,
  UserCog,
} from "lucide-react";
import { useI18n } from "../../lib/i18n";
import type { ExternalEditorKind } from "../../lib/parityV2Ipc";
import type { RemoteEntry } from "../../lib/types";

export interface SftpContextMenuProps {
  entry: RemoteEntry;
  x: number;
  y: number;
  isFtp: boolean;
  isArchive: boolean;
  disabled: boolean;
  onClose: () => void;
  onOpenDir: (entry: RemoteEntry) => void;
  onQuickLook?: (entry: RemoteEntry) => void;
  onEdit: (entry: RemoteEntry) => void;
  onOpenExternal?: (entry: RemoteEntry, editor: ExternalEditorKind) => void;
  onTail: (entry: RemoteEntry) => void;
  onDownload: (entry: RemoteEntry) => void;
  onRename: (entry: RemoteEntry) => void;
  onChmod: (entry: RemoteEntry) => void;
  onChown?: (entry: RemoteEntry) => void;
  onSymlink?: (entry: RemoteEntry) => void;
  onPack: (entry: RemoteEntry) => void;
  onPackZip?: (entry: RemoteEntry) => void;
  onExtract: (entry: RemoteEntry) => void;
  onCopyPath: (entry: RemoteEntry) => void;
  onAskAi: (entry: RemoteEntry) => void;
  onDelete: (entry: RemoteEntry) => void;
}

const menuItemCls =
  "flex w-full items-center gap-2 rounded-lg px-2.5 py-1.5 text-left text-[11px] text-neutral-200 transition-colors hover:bg-white/[0.08] hover:text-white disabled:opacity-40 disabled:cursor-not-allowed";

export function SftpContextMenu({
  entry,
  x,
  y,
  isFtp,
  isArchive,
  disabled,
  onClose,
  onOpenDir,
  onQuickLook,
  onEdit,
  onOpenExternal,
  onTail,
  onDownload,
  onRename,
  onChmod,
  onChown,
  onSymlink,
  onPack,
  onPackZip,
  onExtract,
  onCopyPath,
  onAskAi,
  onDelete,
}: SftpContextMenuProps) {
  const { t } = useI18n();
  const menuRef = useRef<HTMLDivElement>(null);
  const [pos, setPos] = useState({ left: x, top: y });

  useLayoutEffect(() => {
    const el = menuRef.current;
    const width = el?.offsetWidth || 210;
    const height = el?.offsetHeight || 280;
    const left = Math.max(8, Math.min(x, window.innerWidth - width - 8));
    const top = Math.max(8, Math.min(y, window.innerHeight - height - 8));
    setPos({ left, top });
  }, [x, y]);

  useEffect(() => {
    const onPointerDown = (e: MouseEvent) => {
      if (menuRef.current && !menuRef.current.contains(e.target as Node)) {
        onClose();
      }
    };
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault();
        e.stopPropagation();
        onClose();
      }
    };
    const onScroll = () => onClose();
    document.addEventListener("mousedown", onPointerDown, true);
    document.addEventListener("keydown", onKeyDown, true);
    window.addEventListener("resize", onScroll);
    return () => {
      document.removeEventListener("mousedown", onPointerDown, true);
      document.removeEventListener("keydown", onKeyDown, true);
      window.removeEventListener("resize", onScroll);
    };
  }, [onClose]);

  const canDownload = isFtp ? entry.kind === "file" : entry.kind === "file" || entry.kind === "directory";
  const invoke = (fn: () => void) => {
    onClose();
    fn();
  };

  return (
    <div
      ref={menuRef}
      role="menu"
      aria-label={t("sftp.quickActions", { name: entry.name })}
      style={{ left: pos.left, top: pos.top }}
      className="conch-glass-modal fixed z-[80] w-52 rounded-xl p-1.5 text-xs"
      onContextMenu={(e) => e.preventDefault()}
    >
      <div className="mb-1 flex items-center gap-1.5 border-b border-white/[0.07] px-2 pb-1.5 pt-0.5">
        <span className="truncate font-mono text-[10px] font-medium text-neutral-100" title={entry.name}>
          {entry.name}
        </span>
      </div>

      {entry.kind === "directory" && (
        <button
          type="button"
          role="menuitem"
          disabled={disabled}
          className={menuItemCls}
          onClick={() => invoke(() => onOpenDir(entry))}
        >
          <FolderOpen size={12} className="shrink-0 text-neutral-300" aria-hidden="true" />
          <span>{t("sftp.openDirectory")}</span>
        </button>
      )}
      {!isFtp && entry.kind === "file" && (
        <>
          {onQuickLook && (
            <button
              type="button"
              role="menuitem"
              disabled={disabled}
              className={menuItemCls}
              onClick={() => invoke(() => onQuickLook(entry))}
            >
              <Eye size={12} className="shrink-0 text-neutral-300" aria-hidden="true" />
              <span>{t("sftp.quickLook")}</span>
            </button>
          )}
          <button
            type="button"
            role="menuitem"
            disabled={disabled}
            className={menuItemCls}
            onClick={() => invoke(() => onEdit(entry))}
          >
            <Pencil size={12} className="shrink-0 text-neutral-300" aria-hidden="true" />
            <span>{t("sftp.editFile")}</span>
          </button>
          {onOpenExternal && (
            <div className="my-0.5 space-y-0.5 rounded-lg border border-white/[0.06] bg-white/[0.025] p-1">
              <div className="flex items-center gap-1.5 px-1.5 py-0.5 text-[10px] text-weak">
                <ExternalLink size={10} aria-hidden="true" />
                <span className="truncate">{t("sftp.openExternal")}</span>
              </div>
              <div className="grid grid-cols-3 gap-1">
                {(
                  [
                    ["vscode", "VS Code"],
                    ["cursor", "Cursor"],
                    ["default", t("sftp.openExternalAuto").split(" ")[0]],
                  ] as const
                ).map(([kind, label]) => (
                  <button
                    key={kind}
                    type="button"
                    role="menuitem"
                    disabled={disabled}
                    onClick={() => invoke(() => onOpenExternal(entry, kind))}
                    className="rounded-md border border-white/[0.08] bg-bg/70 px-1.5 py-1 text-center text-[10px] text-neutral-200 transition-colors hover:border-accent/45 hover:bg-accent/15 hover:text-white disabled:opacity-40"
                  >
                    {label}
                  </button>
                ))}
              </div>
            </div>
          )}
          <button
            type="button"
            role="menuitem"
            disabled={disabled}
            className={menuItemCls}
            onClick={() => invoke(() => onTail(entry))}
          >
            <ScrollText size={12} className="shrink-0 text-neutral-300" aria-hidden="true" />
            <span>{t("sftp.tailPreview200Lines")}</span>
          </button>
        </>
      )}
      <button
        type="button"
        role="menuitem"
        disabled={disabled || !canDownload}
        className={menuItemCls}
        onClick={() => invoke(() => onDownload(entry))}
      >
        <Download size={12} className="shrink-0 text-neutral-300" aria-hidden="true" />
        <span>{t("sftp.download")}</span>
      </button>

      <div role="separator" className="my-1 border-t border-white/[0.07]" />

      <button
        type="button"
        role="menuitem"
        disabled={disabled}
        className={menuItemCls}
        onClick={() => invoke(() => onRename(entry))}
      >
        <PenLine size={12} className="shrink-0 text-neutral-300" aria-hidden="true" />
        <span>{t("sftp.rename")}</span>
      </button>
      {!isFtp && (
        <>
          <button
            type="button"
            role="menuitem"
            disabled={disabled}
            className={menuItemCls}
            onClick={() => invoke(() => onChmod(entry))}
          >
            <Shield size={12} className="shrink-0 text-neutral-300" aria-hidden="true" />
            <span>{t("sftp.permissionsChmod")}</span>
          </button>
          {onChown && (
            <button
              type="button"
              role="menuitem"
              disabled={disabled}
              className={menuItemCls}
              onClick={() => invoke(() => onChown(entry))}
            >
              <UserCog size={12} className="shrink-0 text-neutral-300" aria-hidden="true" />
              <span>{t("shellParity.sftpChown")}</span>
            </button>
          )}
          {onSymlink && (
            <button
              type="button"
              role="menuitem"
              disabled={disabled}
              className={menuItemCls}
              onClick={() => invoke(() => onSymlink(entry))}
            >
              <Link2 size={12} className="shrink-0 text-neutral-300" aria-hidden="true" />
              <span>{t("shellParity.sftpSymlink")}</span>
            </button>
          )}
          <button
            type="button"
            role="menuitem"
            disabled={disabled}
            className={menuItemCls}
            onClick={() => invoke(() => onPack(entry))}
          >
            <Archive size={12} className="shrink-0 text-neutral-300" aria-hidden="true" />
            <span>{t("sftp.archiveTarGz")}</span>
          </button>
          {onPackZip && (
            <button
              type="button"
              role="menuitem"
              disabled={disabled}
              className={menuItemCls}
              onClick={() => invoke(() => onPackZip(entry))}
            >
              <Archive size={12} className="shrink-0 text-neutral-300" aria-hidden="true" />
              <span>{t("shellParity.sftpPackZip")}</span>
            </button>
          )}
          {entry.kind === "file" && isArchive && (
            <button
              type="button"
              role="menuitem"
              disabled={disabled}
              className={menuItemCls}
              onClick={() => invoke(() => onExtract(entry))}
            >
              <PackageOpen size={12} className="shrink-0 text-neutral-300" aria-hidden="true" />
              <span>{t("sftp.extractHere")}</span>
            </button>
          )}
          <button
            type="button"
            role="menuitem"
            disabled={disabled}
            className={menuItemCls}
            onClick={() => invoke(() => onCopyPath(entry))}
          >
            <Copy size={12} className="shrink-0 text-neutral-300" aria-hidden="true" />
            <span>{t("sftp.copyRemotePath")}</span>
          </button>
          <button
            type="button"
            role="menuitem"
            disabled={disabled}
            className={menuItemCls}
            onClick={() => invoke(() => onAskAi(entry))}
          >
            <Bot size={12} className="shrink-0 text-accent" aria-hidden="true" />
            <span>{t("agent.askAi")}</span>
          </button>
        </>
      )}

      <div role="separator" className="my-1 border-t border-white/[0.07]" />

      <button
        type="button"
        role="menuitem"
        disabled={disabled}
        className="flex w-full items-center gap-2 rounded-lg px-2.5 py-1.5 text-left text-[11px] text-danger transition-colors hover:bg-danger/15 disabled:opacity-40 disabled:cursor-not-allowed"
        onClick={() => invoke(() => onDelete(entry))}
      >
        <Trash2 size={12} className="shrink-0" aria-hidden="true" />
        <span>{t("common.delete")}</span>
      </button>
    </div>
  );
}
