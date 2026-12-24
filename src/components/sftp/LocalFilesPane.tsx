import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  ArrowUp,
  ChevronRight,
  File,
  Folder,
  FolderOpen,
  FolderPlus,
  HardDrive,
  Pencil,
  RefreshCw,
  Search,
  Trash2,
  Upload,
} from "lucide-react";
import { ipc } from "../../lib/ipc";
import { useI18nStore } from "../../lib/i18n";
import { useVirtualRows } from "../../lib/virtualRows";
import { formatBytes } from "./sftpShared";

const localDateFormatters = {
  en: new Intl.DateTimeFormat("en-US", {
    month: "short",
    day: "numeric",
    hour: "2-digit",
    minute: "2-digit",
    hour12: false,
  }),
  zh: new Intl.DateTimeFormat("zh-CN", {
    month: "short",
    day: "numeric",
    hour: "2-digit",
    minute: "2-digit",
    hour12: false,
  }),
} as const;

export interface LocalDirEntry {
  name: string;
  kind: string;
  size: number | null;
  modified: number | null;
}

const btnCls =
  "inline-flex h-7 items-center justify-center gap-1 rounded-md border border-white/[0.09] bg-white/[0.04] px-2 text-[11px] text-neutral-200 transition-colors hover:border-white/[0.18] hover:bg-white/[0.09] hover:text-white disabled:opacity-40 disabled:cursor-not-allowed";
const primaryMini =
  "inline-flex h-7 items-center justify-center gap-1 rounded-md bg-neutral-100 px-2.5 text-[11px] font-medium text-bg transition-colors hover:bg-white disabled:opacity-40 disabled:cursor-not-allowed";
const dangerBtn =
  "inline-flex h-7 items-center justify-center gap-1 rounded-md border border-danger/25 bg-danger/10 px-2 text-[11px] text-danger transition-colors hover:border-danger/45 hover:bg-danger/20 disabled:opacity-40 disabled:cursor-not-allowed";

export function joinLocalPath(dir: string, name: string): string {
  const sep = dir.includes("\\") ? "\\" : "/";
  const base = dir.replace(/[\\/]+$/, "");
  if (!base && sep === "/") return `/${name}`;
  return `${base}${sep}${name}`;
}

export function parentLocalPath(dir: string): string {
  const sep = dir.includes("\\") ? "\\" : "/";
  const trimmed = dir.replace(/[\\/]+$/, "");
  const idx = trimmed.lastIndexOf(sep);
  if (idx <= 0) return sep === "/" ? "/" : `${trimmed}${sep}`;
  return trimmed.slice(0, idx);
}

function splitLocalBreadcrumbs(dir: string): Array<{ label: string; path: string }> {
  if (!dir || dir === ".") return [{ label: ".", path: "." }];
  const winDrive = /^([A-Za-z]:)[\\/]?(.*)$/.exec(dir);
  if (winDrive) {
    const drive = `${winDrive[1]}\\`;
    const rest = winDrive[2].split(/[\\/]+/).filter(Boolean);
    const out = [{ label: drive, path: drive }];
    let acc = winDrive[1];
    for (const seg of rest) {
      acc = `${acc}\\${seg}`;
      out.push({ label: seg, path: acc });
    }
    return out;
  }
  const isAbs = dir.startsWith("/");
  const parts = dir.split("/").filter(Boolean);
  const out: Array<{ label: string; path: string }> = isAbs ? [{ label: "/", path: "/" }] : [];
  let acc = "";
  for (const seg of parts) {
    acc = isAbs ? `${acc}/${seg}` : acc ? `${acc}/${seg}` : seg;
    out.push({ label: seg, path: acc });
  }
  return out.length > 0 ? out : [{ label: "/", path: "/" }];
}

interface Props {
  variant?: "flat" | "card";
  disabled?: boolean;
  refreshSignal?: number;
  onPathChange?: (path: string) => void;
  onSelectionChange?: (paths: string[]) => void;
  onUploadPaths?: (paths: string[]) => void;
  onDropRemoteNames?: (names: string[], targetLocalDir: string) => void;
}

export function LocalFilesPane({
  variant = "flat",
  disabled = false,
  refreshSignal = 0,
  onPathChange,
  onSelectionChange,
  onUploadPaths,
  onDropRemoteNames,
}: Props) {
  const t = useI18nStore((s) => s.t);
  const locale = useI18nStore((s) => s.locale);
  const [dirPath, setDirPath] = useState(".");
  const [pathInput, setPathInput] = useState(".");
  const [editingPath, setEditingPath] = useState(false);
  const [entries, setEntries] = useState<LocalDirEntry[]>([]);
  const [filter, setFilter] = useState("");
  const [selected, setSelected] = useState<LocalDirEntry | null>(null);
  const [checkedNames, setCheckedNames] = useState<string[]>([]);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [creatingDir, setCreatingDir] = useState(false);
  const [newDirName, setNewDirName] = useState("");
  const [renaming, setRenaming] = useState(false);
  const [renameValue, setRenameValue] = useState("");
  const [confirmDelete, setConfirmDelete] = useState(false);
  const [dragOver, setDragOver] = useState(false);
  const mounted = useRef(true);
  const crumbBarRef = useRef<HTMLElement>(null);
  const onPathChangeRef = useRef(onPathChange);
  onPathChangeRef.current = onPathChange;
  const onSelectionChangeRef = useRef(onSelectionChange);
  onSelectionChangeRef.current = onSelectionChange;

  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
    };
  }, []);

  const loadDir = useCallback(async (target?: string | null) => {
    if (typeof ipc.localDirList !== "function") return;
    setBusy(true);
    setError("");
    try {
      const snap = await ipc.localDirList(target);
      if (!mounted.current || !snap) return;
      setDirPath(snap.path);
      setPathInput(snap.path);
      const sorted = [...(snap.entries ?? [])].sort((a, b) => {
        if (a.kind === "directory" && b.kind !== "directory") return -1;
        if (a.kind !== "directory" && b.kind === "directory") return 1;
        return a.name.localeCompare(b.name);
      });
      setEntries(sorted);
      setSelected(null);
      setCheckedNames([]);
      setCreatingDir(false);
      setRenaming(false);
      setConfirmDelete(false);
      onPathChangeRef.current?.(snap.path);
    } catch (e) {
      if (mounted.current) setError(String(e));
    } finally {
      if (mounted.current) setBusy(false);
    }
  }, []);

  useEffect(() => {
    void loadDir(".");
  }, [loadDir]);

  useEffect(() => {
    if (refreshSignal > 0 && dirPath) {
      void loadDir(dirPath);
    }
  }, [refreshSignal, dirPath, loadDir]);

  const effectivePaths = useMemo(() => {
    if (checkedNames.length > 0) {
      return checkedNames.map((n) => joinLocalPath(dirPath, n));
    }
    if (selected) return [joinLocalPath(dirPath, selected.name)];
    return [];
  }, [checkedNames, selected, dirPath]);

  useEffect(() => {
    onSelectionChangeRef.current?.(effectivePaths);
  }, [effectivePaths]);

  const filtered = useMemo(() => {
    const q = filter.trim().toLowerCase();
    return q ? entries.filter((e) => e.name.toLowerCase().includes(q)) : entries;
  }, [entries, filter]);

  const checkedSet = useMemo(() => new Set(checkedNames), [checkedNames]);
  const virtual = useVirtualRows(filtered.length, 36, 16, 120);
  const allChecked = filtered.length > 0 && filtered.every((e) => checkedSet.has(e.name));
  const toggleCheck = (name: string) =>
    setCheckedNames((cur) => (cur.includes(name) ? cur.filter((x) => x !== name) : [...cur, name]));

  async function handleMkdir(e: React.FormEvent) {
    e.preventDefault();
    const name = newDirName.trim();
    if (!name || /[/\\\0]/.test(name) || [".", ".."].includes(name)) return;
    setBusy(true);
    setError("");
    try {
      await ipc.localMkdir(joinLocalPath(dirPath, name));
      setCreatingDir(false);
      setNewDirName("");
      await loadDir(dirPath);
    } catch (err) {
      setError(String(err));
      setBusy(false);
    }
  }

  async function handleRename(e: React.FormEvent) {
    e.preventDefault();
    const next = renameValue.trim();
    if (!selected || !next || /[/\\\0]/.test(next) || [".", ".."].includes(next)) return;
    setBusy(true);
    setError("");
    try {
      await ipc.localRename(joinLocalPath(dirPath, selected.name), joinLocalPath(dirPath, next));
      setRenaming(false);
      await loadDir(dirPath);
    } catch (err) {
      setError(String(err));
      setBusy(false);
    }
  }

  async function handleDelete() {
    const targets =
      checkedNames.length > 0
        ? checkedNames.map((n) => joinLocalPath(dirPath, n))
        : selected
          ? [joinLocalPath(dirPath, selected.name)]
          : [];
    if (!targets.length) return;
    setBusy(true);
    setError("");
    try {
      for (const p of targets) {
        await ipc.localDelete(p);
      }
      setConfirmDelete(false);
      await loadDir(dirPath);
    } catch (err) {
      setError(String(err));
      setBusy(false);
    }
  }

  const isDisabled = disabled || busy;

  const formatModified = (ts: number | null) => {
    if (!ts) return "—";
    const num = Number(ts);
    if (!Number.isFinite(num)) return "—";
    const ms = num > 1e12 ? num : num * 1000;
    const d = new Date(ms);
    if (Number.isNaN(d.getTime())) return "—";
    return (locale === "en" ? localDateFormatters.en : localDateFormatters.zh).format(d);
  };

  const breadcrumbs = useMemo(() => splitLocalBreadcrumbs(dirPath), [dirPath]);

  useEffect(() => {
    const bar = crumbBarRef.current;
    if (editingPath || !bar) return;
    // 窗口缩放和双栏重排时也要让当前目录保持可见。
    const revealCurrent = () => {
      bar.scrollLeft = bar.scrollWidth;
    };
    revealCurrent();
    if (typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(revealCurrent);
    observer.observe(bar);
    return () => observer.disconnect();
  }, [dirPath, editingPath]);

  return (
    <section
      aria-label={t("localFs.paneAria")}
      className={`flex min-h-0 min-w-0 flex-1 flex-col text-xs ${
        variant === "card" ? "files-pane-card" : "bg-bg"
      } ${dragOver ? "ring-1 ring-inset ring-ok/50 bg-ok/[0.06]" : ""}`}
      onDragOver={(e) => {
        if (e.dataTransfer.types.includes("application/x-conch-remote-names")) {
          e.preventDefault();
          e.dataTransfer.dropEffect = "copy";
          setDragOver(true);
        }
      }}
      onDragLeave={() => setDragOver(false)}
      onDrop={(e) => {
        setDragOver(false);
        const raw = e.dataTransfer.getData("application/x-conch-remote-names");
        if (!raw || !onDropRemoteNames) return;
        e.preventDefault();
        try {
          const names = JSON.parse(raw) as string[];
          if (Array.isArray(names) && names.length > 0) {
            onDropRemoteNames(names, dirPath);
          }
        } catch {
          /* ignore malformed payload */
        }
      }}
    >
      <div className="flex h-11 shrink-0 items-center justify-between gap-2 border-b border-white/[0.07] px-3.5">
        <div className="flex items-center gap-2">
          <HardDrive size={14} className="shrink-0 text-accent/80" aria-hidden="true" />
          <span className="text-[13px] font-medium text-neutral-100">{t("filesMgr.localPane")}</span>
          <span className="rounded-full border border-white/[0.08] bg-white/[0.04] px-2 py-0.5 text-[10.5px] tabular-nums text-neutral-300">
            {entries.length}
          </span>
        </div>
        <div className="flex items-center gap-1">
          <button
            type="button"
            title={t("localFs.pickFolder")}
            aria-label={t("localFs.pickFolder")}
            disabled={isDisabled}
            onClick={() => void loadDir(null)}
            className="ui-icon-btn ui-icon-btn-sm"
          >
            <FolderOpen size={13} aria-hidden="true" />
          </button>
          <button
            type="button"
            title={t("localFs.newFolder")}
            aria-label={t("localFs.newFolder")}
            disabled={isDisabled}
            onClick={() => {
              setCreatingDir((v) => !v);
              setRenaming(false);
              setConfirmDelete(false);
              setNewDirName("");
            }}
            className="ui-icon-btn ui-icon-btn-sm"
          >
            <FolderPlus size={13} aria-hidden="true" />
          </button>
          <button
            type="button"
            title={t("localFs.rename")}
            aria-label={t("localFs.rename")}
            disabled={isDisabled || !selected}
            onClick={() => {
              if (selected) {
                setRenaming(true);
                setRenameValue(selected.name);
                setCreatingDir(false);
                setConfirmDelete(false);
              }
            }}
            className="ui-icon-btn ui-icon-btn-sm"
          >
            <Pencil size={12} aria-hidden="true" />
          </button>
          <button
            type="button"
            title={t("localFs.delete")}
            aria-label={t("localFs.delete")}
            disabled={isDisabled || (!selected && checkedNames.length === 0)}
            onClick={() => {
              setConfirmDelete(true);
              setCreatingDir(false);
              setRenaming(false);
            }}
            className="ui-icon-btn ui-icon-btn-sm hover:text-danger"
          >
            <Trash2 size={12} aria-hidden="true" />
          </button>
          {onUploadPaths && (
            <button
              type="button"
              disabled={isDisabled || effectivePaths.length === 0}
              onClick={() => onUploadPaths(effectivePaths)}
              className="ui-btn ui-btn-primary ui-btn-sm ml-0.5"
            >
              <Upload size={11} aria-hidden="true" />
              {t("localFs.uploadCount", { count: effectivePaths.length })}
            </button>
          )}
        </div>
      </div>

      <div className="flex shrink-0 items-center gap-1.5 border-b border-white/[0.06] px-3 py-2">
        <button
          type="button"
          aria-label={t("localFs.parentAria")}
          title={t("localFs.parentTitle")}
          disabled={isDisabled}
          onClick={() => void loadDir(parentLocalPath(dirPath))}
          className="ui-icon-btn ui-icon-btn-sm"
        >
          <ArrowUp size={13} aria-hidden="true" />
        </button>

        {editingPath ? (
          <form
            className="flex min-w-0 flex-1 items-center gap-1.5"
            onSubmit={(e) => {
              e.preventDefault();
              setEditingPath(false);
              void loadDir(pathInput);
            }}
          >
            <input
              autoFocus
              aria-label={t("localFs.pathAria")}
              value={pathInput}
              disabled={isDisabled}
              onChange={(e) => setPathInput(e.target.value)}
              onBlur={() => setEditingPath(false)}
              onKeyDown={(e) => {
                if (e.key === "Escape") {
                  setPathInput(dirPath);
                  setEditingPath(false);
                }
              }}
              className="conch-input-glass h-[30px] min-w-0 flex-1 rounded-lg px-2.5 font-mono text-[11.5px] text-neutral-100"
            />
            <button
              type="submit"
              disabled={isDisabled || !pathInput.trim()}
              className="ui-btn ui-btn-secondary ui-btn-sm"
            >
              {t("localFs.go")}
            </button>
          </form>
        ) : (
          <nav
            ref={crumbBarRef}
            aria-label={t("localFs.pathAria")}
            onDoubleClick={() => {
              setPathInput(dirPath);
              setEditingPath(true);
            }}
            className="files-crumb-bar"
          >
            {breadcrumbs.map((seg, idx) => {
              const isLast = idx === breadcrumbs.length - 1;
              return (
                <span key={seg.path} className="inline-flex shrink-0 items-center">
                  {idx > 0 && <ChevronRight size={11} className="mx-0.5 text-weak/60" aria-hidden="true" />}
                  <button
                    type="button"
                    disabled={isDisabled}
                    aria-current={isLast ? "location" : undefined}
                    onClick={() => {
                      if (!isLast) void loadDir(seg.path);
                      else {
                        setPathInput(dirPath);
                        setEditingPath(true);
                      }
                    }}
                    className="files-crumb-btn"
                  >
                    {seg.label === "/" ? t("filesMgr.localPane") : seg.label}
                  </button>
                </span>
              );
            })}
          </nav>
        )}

        <button
          type="button"
          aria-label={t("localFs.refreshAria")}
          title={t("localFs.refreshTitle")}
          disabled={isDisabled}
          onClick={() => void loadDir(dirPath)}
          className="ui-icon-btn ui-icon-btn-sm"
        >
          <RefreshCw size={12} aria-hidden="true" />
        </button>

        <div className="relative hidden w-36 sm:block">
          <Search
            size={12}
            className="pointer-events-none absolute top-1/2 left-2.5 -translate-y-1/2 text-weak"
            aria-hidden="true"
          />
          <input
            type="search"
            aria-label={t("localFs.filterAria")}
            value={filter}
            onChange={(e) => setFilter(e.currentTarget.value)}
            placeholder={t("localFs.filterPlaceholder")}
            className="conch-input-glass h-[30px] w-full rounded-lg pr-2 pl-7 text-[11.5px] text-neutral-100 placeholder:text-weak"
          />
        </div>
      </div>

      {creatingDir && (
        <form
          className="flex shrink-0 items-center gap-1.5 border-b border-edge bg-panel px-2.5 py-2"
          onSubmit={(e) => void handleMkdir(e)}
        >
          <input
            autoFocus
            aria-label={t("localFs.newDirAria")}
            value={newDirName}
            disabled={isDisabled}
            onChange={(e) => setNewDirName(e.target.value)}
            placeholder={t("localFs.newDirPlaceholder")}
            className="conch-input-glass h-7 min-w-0 flex-1 rounded-md px-2.5 font-mono text-[11px] text-neutral-100"
          />
          <button type="submit" disabled={isDisabled || !newDirName.trim()} className={primaryMini}>
            {t("localFs.create")}
          </button>
          <button
            type="button"
            disabled={isDisabled}
            onClick={() => setCreatingDir(false)}
            className={btnCls}
          >
            {t("localFs.cancel")}
          </button>
        </form>
      )}

      {renaming && selected && (
        <form
          className="flex shrink-0 items-center gap-1.5 border-b border-edge bg-panel px-2.5 py-2"
          onSubmit={(e) => void handleRename(e)}
        >
          <input
            autoFocus
            aria-label={t("localFs.renameAria")}
            value={renameValue}
            disabled={isDisabled}
            onChange={(e) => setRenameValue(e.target.value)}
            className="conch-input-glass h-7 min-w-0 flex-1 rounded-md px-2.5 font-mono text-[11px] text-neutral-100"
          />
          <button type="submit" disabled={isDisabled || !renameValue.trim()} className={primaryMini}>
            {t("localFs.confirmRename")}
          </button>
          <button type="button" disabled={isDisabled} onClick={() => setRenaming(false)} className={btnCls}>
            {t("localFs.cancel")}
          </button>
        </form>
      )}

      {confirmDelete && (
        <div
          role="alert"
          className="flex shrink-0 flex-wrap items-center justify-between gap-2 border-b border-danger/30 bg-danger/10 p-2.5 text-danger"
        >
          <span>{t("localFs.confirmDeleteMsg", { count: checkedNames.length || 1 })}</span>
          <div className="flex gap-1.5">
            <button
              type="button"
              disabled={isDisabled}
              onClick={() => void handleDelete()}
              className={dangerBtn}
            >
              {t("localFs.confirmDelete")}
            </button>
            <button
              type="button"
              disabled={isDisabled}
              onClick={() => setConfirmDelete(false)}
              className={btnCls}
            >
              {t("localFs.cancel")}
            </button>
          </div>
        </div>
      )}

      {error && (
        <p role="alert" className="shrink-0 border-b border-danger/30 bg-danger/10 px-2.5 py-2 text-danger">
          {error}
        </p>
      )}

      <div ref={virtual.containerRef} onScroll={virtual.onScroll} className="min-h-0 flex-1 overflow-auto">
        <table className="w-full table-fixed border-collapse text-left">
          <thead
            className={`sticky top-0 z-10 border-b border-white/[0.06] text-[11px] text-weak backdrop-blur-sm ${
              variant === "card" ? "bg-panel/95" : "bg-bg/95"
            }`}
          >
            <tr>
              <th className="w-9 py-2.5 pr-1 pl-3.5">
                <input
                  type="checkbox"
                  aria-label={t("localFs.selectAll")}
                  checked={allChecked}
                  disabled={isDisabled || filtered.length === 0}
                  onChange={() => setCheckedNames(allChecked ? [] : filtered.map((e) => e.name))}
                />
              </th>
              <th className="px-2 py-2.5 font-medium">{t("localFs.colName")}</th>
              <th className="hidden w-32 px-2 py-2.5 font-medium lg:table-cell">
                {t("localFs.colModified")}
              </th>
              <th className="w-24 py-2.5 pr-4 pl-2 text-right font-medium">{t("localFs.colSize")}</th>
            </tr>
          </thead>
          <tbody className="divide-y divide-white/[0.045]">
            {virtual.topSpacerPx > 0 && (
              <tr aria-hidden="true">
                <td colSpan={4} style={{ height: virtual.topSpacerPx, padding: 0 }} />
              </tr>
            )}
            {filtered.slice(virtual.startIndex, virtual.endIndex).map((entry) => {
              const checked = checkedSet.has(entry.name);
              const active = selected?.name === entry.name;
              const fullPath = joinLocalPath(dirPath, entry.name);
              return (
                <tr
                  key={entry.name}
                  draggable={!isDisabled}
                  onDragStart={(e) => {
                    const dragPaths =
                      checked && checkedNames.length > 0
                        ? checkedNames.map((n) => joinLocalPath(dirPath, n))
                        : [fullPath];
                    e.dataTransfer.setData("application/x-conch-local-paths", JSON.stringify(dragPaths));
                    e.dataTransfer.effectAllowed = "copy";
                  }}
                  className={`transition-colors ${
                    active || checked ? "bg-accent/12 text-white" : "hover:bg-white/[0.035]"
                  }`}
                >
                  <td className="pr-1 pl-3.5">
                    <input
                      type="checkbox"
                      aria-label={t("localFs.selectEntry", { name: entry.name })}
                      checked={checked}
                      disabled={isDisabled}
                      onChange={() => toggleCheck(entry.name)}
                    />
                  </td>
                  <td className="px-1">
                    <button
                      type="button"
                      disabled={isDisabled}
                      aria-pressed={active}
                      onClick={() => {
                        setSelected(entry);
                        setRenaming(false);
                        setConfirmDelete(false);
                      }}
                      onDoubleClick={() => {
                        if (entry.kind === "directory") void loadDir(fullPath);
                      }}
                      className="flex w-full items-center gap-2.5 rounded px-1 py-2 text-left text-[12.5px] text-neutral-200 transition-colors hover:text-white"
                    >
                      {entry.kind === "directory" ? (
                        <Folder size={14} className="shrink-0 text-accent/80" aria-hidden="true" />
                      ) : (
                        <File size={13} className="shrink-0 text-weak" aria-hidden="true" />
                      )}
                      <span
                        className={`truncate ${entry.kind === "directory" ? "font-medium text-neutral-100" : ""}`}
                      >
                        {entry.name}
                      </span>
                    </button>
                  </td>
                  <td className="hidden px-2 font-mono text-[11px] tabular-nums text-weak lg:table-cell">
                    {formatModified(entry.modified)}
                  </td>
                  <td className="pr-4 pl-2 text-right font-mono text-[11px] tabular-nums text-weak">
                    {entry.kind === "file" && entry.size !== null ? formatBytes(entry.size) : "—"}
                  </td>
                </tr>
              );
            })}
            {virtual.bottomSpacerPx > 0 && (
              <tr aria-hidden="true">
                <td colSpan={4} style={{ height: virtual.bottomSpacerPx, padding: 0 }} />
              </tr>
            )}
            {!busy && filtered.length === 0 && (
              <tr>
                <td colSpan={4} className="px-3 py-10 text-center text-weak">
                  {t("localFs.empty")}
                </td>
              </tr>
            )}
          </tbody>
        </table>
      </div>
      <div className="flex h-8 shrink-0 items-center justify-between border-t border-white/[0.06] px-3.5 text-[11px] text-weak">
        <span>{t("localFs.itemCount", { count: filtered.length })}</span>
        <span className="truncate pl-3 font-mono text-[10.5px] opacity-75">{dirPath}</span>
      </div>
    </section>
  );
}
