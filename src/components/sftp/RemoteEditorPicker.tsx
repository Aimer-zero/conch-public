import { useI18n } from "../../lib/i18n";
import { useEffect, useMemo, useState } from "react";
import { ArrowUp, File, Folder, Search, X } from "lucide-react";
import { ipc } from "../../lib/ipc";
import { dirnameOf } from "../../lib/remoteEditorTabs";
import type { RemoteDirectory } from "../../lib/types";

const button =
  "inline-flex h-7 w-7 items-center justify-center rounded-md border border-white/[0.09] bg-white/[0.04] text-xs text-neutral-200 transition-colors hover:border-white/[0.2] hover:bg-white/[0.09] hover:text-white disabled:opacity-40";

function joinPath(dir: string, name: string): string {
  return dir === "/" ? `/${name}` : `${dir.replace(/\/+$/, "")}/${name}`;
}

interface Props {
  sid: string;
  initialDir: string;
  connected: boolean;
  openPaths: Set<string>;
  onSelectFile: (path: string) => void;
  onClose: () => void;
}

export function RemoteEditorPicker({ sid, initialDir, connected, openPaths, onSelectFile, onClose }: Props) {
  const { t } = useI18n();
  const [dir, setDir] = useState(initialDir);
  const [listing, setListing] = useState<RemoteDirectory | null>(null);
  const [drafts, setDrafts] = useState<string[]>([]);
  const [query, setQuery] = useState("");
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState("");

  useEffect(() => {
    let alive = true;
    async function load() {
      setLoading(true);
      setError("");
      try {
        const listFn = ipc.sftpList;
        const draftFn = ipc.editorDraftList;
        const [dirRes, draftRes] = await Promise.all([
          connected && typeof listFn === "function" ? listFn(sid, dir) : Promise.resolve(null),
          typeof draftFn === "function" ? draftFn(sid).catch(() => []) : Promise.resolve([]),
        ]);
        if (!alive) return;
        if (dirRes) {
          setListing(dirRes);
        }
        setDrafts(Array.isArray(draftRes) ? draftRes : []);
      } catch (e) {
        if (alive) setError(String(e));
      } finally {
        if (alive) setLoading(false);
      }
    }
    void load();
    return () => {
      alive = false;
    };
  }, [sid, dir, connected]);

  const filteredEntries = useMemo(() => {
    const q = query.trim().toLowerCase();
    const entries = listing?.entries ?? [];
    return entries.filter((e) => {
      if (e.kind !== "directory" && e.kind !== "file") return false;
      return !q || e.name.toLowerCase().includes(q);
    });
  }, [listing?.entries, query]);

  const filteredDrafts = useMemo(() => {
    const q = query.trim().toLowerCase();
    return drafts.filter((p) => !q || p.toLowerCase().includes(q));
  }, [drafts, query]);

  const currentDir = listing?.path ?? dir;

  return (
    <div
      className="re-picker conch-glass-header !border-b !border-white/[0.08] !px-3 !py-2.5"
      role="region"
      aria-label={t("editor.openRemote")}
    >
      <div className="flex flex-wrap items-center gap-1.5">
        <button
          type="button"
          className={button}
          aria-label={t("editor.parent")}
          disabled={!connected || loading || currentDir === "/"}
          onClick={() => setDir(dirnameOf(currentDir))}
        >
          <ArrowUp size={12} aria-hidden="true" />
        </button>
        <span
          className="conch-glass-bar flex h-7 min-w-0 flex-1 items-center truncate rounded-md px-2.5 font-mono text-[11px] text-neutral-200"
          title={currentDir}
        >
          <span className="truncate">{currentDir}</span>
        </span>
        <div className="relative w-44">
          <Search
            size={11}
            className="pointer-events-none absolute left-2.5 top-1/2 -translate-y-1/2 text-weak"
            aria-hidden="true"
          />
          <input
            type="search"
            aria-label={t("editor.filterFiles")}
            placeholder={t("editor.filterPlaceholder")}
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            className="conch-input-glass h-7 w-full rounded-md pl-7 pr-2.5 text-[11px] text-neutral-100 placeholder:text-weak"
          />
        </div>
        <button type="button" className={button} aria-label={t("editor.closePicker")} onClick={onClose}>
          <X size={12} aria-hidden="true" />
        </button>
      </div>

      {error && (
        <p
          role="alert"
          className="rounded-lg border border-danger/30 bg-danger/10 px-2.5 py-1.5 text-[11px] text-danger break-all"
        >
          {error}
        </p>
      )}

      <div className="re-picker-list !rounded-xl !border-white/[0.08] !bg-black/35">
        {loading && !listing && <p className="p-2.5 text-[11px] text-weak">{t("editor.loadingDirectory")}</p>}
        {!loading && filteredEntries.length === 0 && filteredDrafts.length === 0 && (
          <p className="p-2.5 text-[11px] text-weak">{t("editor.noFiles")}</p>
        )}

        {filteredDrafts.length > 0 && (
          <div>
            <div className="border-b border-white/[0.06] bg-white/[0.03] px-2.5 py-1 text-[10px] font-medium tracking-wider text-warn/90 uppercase">
              {t("editor.localDrafts")}
            </div>
            {filteredDrafts.map((path) => (
              <button
                key={`draft:${path}`}
                type="button"
                className="re-picker-row transition-colors"
                disabled={!connected}
                onClick={() => onSelectFile(path)}
              >
                <File size={12} className="shrink-0 text-warn" aria-hidden="true" />
                <span className="min-w-0 flex-1 truncate text-neutral-200">{path}</span>
                {openPaths.has(path) && (
                  <span className="rounded-full border border-accent/35 bg-accent/15 px-1.5 py-0.5 font-sans text-[10px] text-accent">
                    {t("editor.opened")}
                  </span>
                )}
              </button>
            ))}
          </div>
        )}

        {filteredEntries.map((entry) => {
          const full = joinPath(currentDir, entry.name);
          const isDir = entry.kind === "directory";
          return (
            <button
              key={full}
              type="button"
              className="re-picker-row transition-colors"
              disabled={!connected}
              onClick={() => {
                if (isDir) setDir(full);
                else onSelectFile(full);
              }}
            >
              {isDir ? (
                <Folder size={12} className="shrink-0 text-neutral-300" aria-hidden="true" />
              ) : (
                <File size={12} className="shrink-0 text-weak" aria-hidden="true" />
              )}
              <span
                className={`min-w-0 flex-1 truncate ${isDir ? "font-medium text-neutral-100" : "text-neutral-200"}`}
              >
                {entry.name}
              </span>
              {!isDir && openPaths.has(full) && (
                <span className="rounded-full border border-accent/35 bg-accent/15 px-1.5 py-0.5 font-sans text-[10px] text-accent">
                  {t("editor.opened")}
                </span>
              )}
            </button>
          );
        })}
      </div>
    </div>
  );
}
