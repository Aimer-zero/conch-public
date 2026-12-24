import { useCallback, useEffect, useRef, useState } from "react";
import {
  ArrowUp,
  Download,
  File,
  FilePlus,
  Folder,
  FolderPlus,
  PenLine,
  RefreshCw,
  Save,
  Shield,
  Trash2,
  Upload,
  X,
} from "lucide-react";
import { ipc } from "../../lib/ipc";
import { useI18n } from "../../lib/i18n";
import { shellParityIpc, type ContainerFileContent, type ContainerFsEntry } from "../../lib/shellParityIpc";
import { ultimateParityIpc } from "../../lib/ultimateParityIpc";
import { bytes } from "../../lib/monitor";
import { detectConfigLanguage } from "../../lib/syntaxHighlight";
import { RemoteEditorSurface } from "../sftp/RemoteEditorSurface";
import { useToastStore } from "../../stores/toast";

function joinPosix(base: string, name: string): string {
  const clean = base.replace(/\/+$/, "");
  return `${clean || ""}/${name.replace(/^\/+/, "")}`;
}

function parentPosix(path: string): string {
  const clean = path.replace(/\/+$/, "");
  if (!clean || clean === "/") return "/";
  const idx = clean.lastIndexOf("/");
  return idx <= 0 ? "/" : clean.slice(0, idx);
}

function utf8ToBase64(text: string): string {
  const encoded = new TextEncoder().encode(text);
  let bin = "";
  for (let i = 0; i < encoded.length; i++) bin += String.fromCharCode(encoded[i]);
  return btoa(bin);
}

export function DockerContainerFiles({
  context,
  engine = "docker",
  containerId,
}: {
  context: string;
  engine?: string;
  containerId: string;
}) {
  const { t } = useI18n();
  const uploadInputRef = useRef<HTMLInputElement>(null);
  const [cwd, setCwd] = useState("/");
  const [entries, setEntries] = useState<ContainerFsEntry[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState("");
  const [editor, setEditor] = useState<{
    file: ContainerFileContent;
    draft: string;
    saving: boolean;
  } | null>(null);
  const [findOpen, setFindOpen] = useState(false);
  const [findQuery, setFindQuery] = useState("");
  const [findCase, setFindCase] = useState(false);
  const [findIdx, setFindIdx] = useState(0);
  const contentRef = useRef<HTMLTextAreaElement>(null);
  const findInputRef = useRef<HTMLInputElement>(null);

  const [inlinePrompt, setInlinePrompt] = useState<
    | { kind: "new-file" | "new-dir"; value: string }
    | { kind: "rename"; entry: ContainerFsEntry; value: string }
    | { kind: "chmod"; entry: ContainerFsEntry; value: string }
    | null
  >(null);

  const loadDir = useCallback(
    async (targetPath: string) => {
      setLoading(true);
      setError("");
      try {
        const list = await shellParityIpc.dockerContainerListDir(context, containerId, targetPath);
        setCwd(targetPath);
        setEntries(list);
      } catch (e) {
        setError(String(e));
      } finally {
        setLoading(false);
      }
    },
    [context, containerId],
  );

  useEffect(() => {
    void loadDir("/");
  }, [loadDir]);

  const openFile = async (entry: ContainerFsEntry) => {
    setError("");
    try {
      const content = await shellParityIpc.dockerContainerReadFile(context, containerId, entry.path);
      if (content.text === null) {
        useToastStore.getState().push("info", `${entry.name}: binary (${bytes(content.size)})`);
        return;
      }
      setEditor({ file: content, draft: content.text, saving: false });
    } catch (e) {
      setError(String(e));
    }
  };

  const saveEditor = async () => {
    if (!editor || editor.file.truncated) return;
    setEditor((cur) => (cur ? { ...cur, saving: true } : cur));
    try {
      await shellParityIpc.dockerContainerWriteFile(
        context,
        containerId,
        editor.file.path,
        utf8ToBase64(editor.draft),
      );
      useToastStore.getState().push("success", t("shellParity.dockerFilesSaved", { path: editor.file.path }));
      setEditor(null);
      await loadDir(cwd);
    } catch (e) {
      setError(String(e));
      setEditor((cur) => (cur ? { ...cur, saving: false } : cur));
    }
  };

  const handleUploadDialog = async () => {
    try {
      const uploaded = await ultimateParityIpc.dockerContainerUploadWithDialog(
        context,
        engine,
        containerId,
        cwd,
      );
      if (uploaded) {
        useToastStore.getState().push("success", uploaded);
        await loadDir(cwd);
      }
    } catch (e) {
      setError(String(e));
    }
  };

  const handleUploadFile = async (file: File) => {
    try {
      const buf = new Uint8Array(await file.arrayBuffer());
      const chunks: string[] = [];
      for (let i = 0; i < buf.length; i += 0x8000) {
        chunks.push(String.fromCharCode(...buf.subarray(i, i + 0x8000)));
      }
      const b64 = btoa(chunks.join(""));
      const dst = joinPosix(cwd, file.name);
      await shellParityIpc.dockerContainerWriteFile(context, containerId, dst, b64);
      useToastStore.getState().push("success", dst);
      await loadDir(cwd);
    } catch (e) {
      setError(String(e));
    }
  };

  const handleDownload = async (entry: ContainerFsEntry) => {
    try {
      const saved = context.startsWith("ssh:")
        ? await ultimateParityIpc.dockerContainerDownloadWithDialog(context, engine, containerId, entry.path)
        : await ipc.dockerCopyFrom(context, engine, containerId, entry.path);
      if (saved) useToastStore.getState().push("success", saved);
    } catch (e) {
      setError(String(e));
    }
  };

  const submitPrompt = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!inlinePrompt || !inlinePrompt.value.trim()) return;
    setError("");
    try {
      if (inlinePrompt.kind === "new-file") {
        await shellParityIpc.dockerContainerCreateFile(
          context,
          containerId,
          joinPosix(cwd, inlinePrompt.value.trim()),
        );
      } else if (inlinePrompt.kind === "new-dir") {
        await shellParityIpc.dockerContainerMkdir(
          context,
          containerId,
          joinPosix(cwd, inlinePrompt.value.trim()),
        );
      } else if (inlinePrompt.kind === "rename") {
        const nextPath = joinPosix(parentPosix(inlinePrompt.entry.path), inlinePrompt.value.trim());
        await shellParityIpc.dockerContainerRenamePath(
          context,
          containerId,
          inlinePrompt.entry.path,
          nextPath,
        );
      } else if (inlinePrompt.kind === "chmod") {
        await shellParityIpc.dockerContainerSetPermissions(
          context,
          containerId,
          inlinePrompt.entry.path,
          inlinePrompt.value.trim(),
        );
      }
      setInlinePrompt(null);
      await loadDir(cwd);
    } catch (err) {
      setError(String(err));
    }
  };

  const handleDelete = async (entry: ContainerFsEntry) => {
    setError("");
    try {
      await shellParityIpc.dockerContainerRemovePath(context, containerId, entry.path);
      await loadDir(cwd);
    } catch (err) {
      setError(String(err));
    }
  };

  if (editor) {
    const lang = detectConfigLanguage(editor.file.path);
    return (
      <div className="flex h-[360px] flex-col overflow-hidden rounded-lg border border-edge bg-panel">
        <div className="flex items-center justify-between gap-2 border-b border-edge bg-sidebar px-3 py-2">
          <span
            className="min-w-0 flex-1 truncate font-mono text-[11px] text-neutral-100"
            title={editor.file.path}
          >
            {editor.file.path}
          </span>
          <div className="flex shrink-0 items-center gap-1.5">
            <button
              type="button"
              disabled={editor.saving || editor.file.truncated}
              onClick={() => void saveEditor()}
              className="inline-flex items-center gap-1 rounded-md bg-neutral-100 px-2.5 py-1 text-[11px] font-medium text-bg hover:bg-white disabled:opacity-40"
            >
              <Save size={11} />
              {editor.saving ? t("common.saving") : t("hosts.save")}
            </button>
            <button
              type="button"
              onClick={() => setEditor(null)}
              className="rounded p-1 text-weak hover:bg-raised hover:text-neutral-100"
            >
              <X size={13} />
            </button>
          </div>
        </div>
        {editor.file.truncated && (
          <p className="border-b border-warn/30 bg-warn/10 px-3 py-1.5 text-[11px] text-warn">
            {t("shellParity.dockerFilesTruncated")}
          </p>
        )}
        <div className="min-h-0 flex-1 overflow-hidden">
          <RemoteEditorSurface
            draft={editor.draft}
            lang={lang}
            highlightEnabled
            readOnly={editor.file.truncated}
            findOpen={findOpen}
            findQuery={findQuery}
            findCase={findCase}
            findIdx={findIdx}
            contentRef={contentRef}
            findInputRef={findInputRef}
            onChangeDraft={(next) => setEditor((cur) => (cur ? { ...cur, draft: next } : cur))}
            onFindQueryChange={setFindQuery}
            onFindCaseToggle={() => setFindCase((v) => !v)}
            onFindIdxChange={setFindIdx}
            onFindClose={() => setFindOpen(false)}
          />
        </div>
      </div>
    );
  }

  return (
    <div className="space-y-2">
      <div className="flex flex-wrap items-center gap-1.5 rounded-md border border-edge bg-panel px-2.5 py-2">
        <button
          type="button"
          disabled={loading || cwd === "/"}
          onClick={() => void loadDir(parentPosix(cwd))}
          className="toolbar-button"
        >
          <ArrowUp size={12} />
        </button>
        <input
          value={cwd}
          onChange={(e) => setCwd(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter") {
              e.preventDefault();
              void loadDir(cwd || "/");
            }
          }}
          className="conch-input-glass h-7 min-w-44 flex-1 rounded px-2 font-mono text-[11px]"
        />
        <button type="button" className="toolbar-button" onClick={() => void loadDir(cwd)}>
          <RefreshCw size={12} className={loading ? "animate-spin" : ""} />
        </button>
        <button
          type="button"
          className="toolbar-button"
          onClick={() => setInlinePrompt({ kind: "new-file", value: "" })}
        >
          <FilePlus size={12} />
          {t("shellParity.dockerFilesNewFile")}
        </button>
        <button
          type="button"
          className="toolbar-button"
          onClick={() => setInlinePrompt({ kind: "new-dir", value: "" })}
        >
          <FolderPlus size={12} />
          {t("shellParity.dockerFilesNewDir")}
        </button>
        <input
          ref={uploadInputRef}
          type="file"
          className="hidden"
          onChange={(e) => {
            const f = e.target.files?.[0];
            e.target.value = "";
            if (f) void handleUploadFile(f);
          }}
        />
        <button type="button" className="toolbar-button" onClick={() => void handleUploadDialog()}>
          <Upload size={12} />
          {t("shellParity.dockerFilesUpload")}
        </button>
      </div>

      {inlinePrompt && (
        <form
          onSubmit={(e) => void submitPrompt(e)}
          className="flex items-center gap-2 rounded-md border border-edge bg-panel px-3 py-2"
        >
          <input
            autoFocus
            value={inlinePrompt.value}
            onChange={(e) => setInlinePrompt({ ...inlinePrompt, value: e.target.value })}
            placeholder={
              inlinePrompt.kind === "chmod"
                ? "644 / 755"
                : inlinePrompt.kind === "new-dir"
                  ? "folder-name"
                  : "filename"
            }
            className="conch-input-glass h-7 flex-1 rounded px-2 font-mono text-xs"
          />
          <button
            type="submit"
            className="rounded-md bg-neutral-100 px-3 py-1 text-[11px] font-medium text-bg hover:bg-white"
          >
            {t("hosts.save")}
          </button>
          <button
            type="button"
            onClick={() => setInlinePrompt(null)}
            className="rounded-md border border-edge px-2.5 py-1 text-[11px] text-neutral-300 hover:bg-raised"
          >
            {t("common.cancel")}
          </button>
        </form>
      )}

      {error && (
        <p role="alert" className="rounded-md border border-danger/30 bg-danger/10 px-3 py-2 text-danger">
          {error}
        </p>
      )}

      <div className="max-h-72 overflow-y-auto rounded-md border border-edge bg-panel">
        {loading && entries.length === 0 ? (
          <p className="py-6 text-center text-weak">{t("common.loading")}</p>
        ) : (
          <table className="w-full border-collapse text-left text-[11px]">
            <thead className="sticky top-0 border-b border-edge bg-sidebar text-[10px] uppercase text-weak">
              <tr>
                <th className="px-3 py-1.5">{t("settings.name")}</th>
                <th className="px-2 py-1.5">Perm</th>
                <th className="px-2 py-1.5 text-right">Size</th>
                <th className="px-3 py-1.5 text-right" />
              </tr>
            </thead>
            <tbody className="divide-y divide-edge/60">
              {entries.map((entry) => (
                <tr key={entry.path} className="hover:bg-white/[0.025]">
                  <td className="px-3 py-1.5">
                    <button
                      type="button"
                      onClick={() => (entry.kind === "dir" ? void loadDir(entry.path) : void openFile(entry))}
                      className="inline-flex items-center gap-1.5 font-mono text-neutral-100 hover:underline"
                    >
                      {entry.kind === "dir" ? (
                        <Folder size={12} className="shrink-0 text-neutral-400" />
                      ) : (
                        <File size={12} className="shrink-0 text-weak" />
                      )}
                      <span>{entry.name}</span>
                    </button>
                  </td>
                  <td className="px-2 py-1.5 font-mono text-weak">{entry.permissions}</td>
                  <td className="px-2 py-1.5 text-right font-mono tabular-nums text-weak">
                    {entry.kind === "dir" ? "—" : bytes(entry.size)}
                  </td>
                  <td className="px-3 py-1.5 text-right">
                    <div className="inline-flex items-center gap-1">
                      {entry.kind === "file" && (
                        <button
                          type="button"
                          title={t("shellParity.dockerFilesDownload")}
                          onClick={() => void handleDownload(entry)}
                          className="rounded p-1 text-weak hover:bg-raised hover:text-neutral-100"
                        >
                          <Download size={11} />
                        </button>
                      )}
                      <button
                        type="button"
                        title={t("shellParity.dockerFilesRename")}
                        onClick={() => setInlinePrompt({ kind: "rename", entry, value: entry.name })}
                        className="rounded p-1 text-weak hover:bg-raised hover:text-neutral-100"
                      >
                        <PenLine size={11} />
                      </button>
                      <button
                        type="button"
                        title={t("shellParity.dockerFilesChmod")}
                        onClick={() =>
                          setInlinePrompt({
                            kind: "chmod",
                            entry,
                            value: entry.kind === "dir" ? "755" : "644",
                          })
                        }
                        className="rounded p-1 text-weak hover:bg-raised hover:text-neutral-100"
                      >
                        <Shield size={11} />
                      </button>
                      <button
                        type="button"
                        title={t("shellParity.dockerFilesDelete")}
                        onClick={() => void handleDelete(entry)}
                        className="rounded p-1 text-weak hover:bg-raised hover:text-danger"
                      >
                        <Trash2 size={11} />
                      </button>
                    </div>
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        )}
      </div>
    </div>
  );
}
