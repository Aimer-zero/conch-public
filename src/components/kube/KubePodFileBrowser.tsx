import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { ArrowUp, Copy, Download, FileText, Folder, FolderOpen, Link2, RefreshCw } from "lucide-react";
import { ipc, type PodFileEntry } from "../../lib/ipc";
import { formatBytes } from "../../lib/format";
import type { KubePod, KubeScope } from "../../lib/kube";
import { detectConfigLanguage, tokenizeConfigLine } from "../../lib/syntaxHighlight";
import { useToastStore } from "../../stores/toast";
import { Select } from "../Select";

function joinPodPath(base: string, name: string): string {
  const cleanBase = base.endsWith("/") ? base : `${base}/`;
  return `${cleanBase}${name}`.replace(/\/+/g, "/");
}

function parentPodPath(path: string): string {
  const trimmed = path.replace(/\/+$/, "");
  if (!trimmed || trimmed === "/") return "/";
  const idx = trimmed.lastIndexOf("/");
  return idx <= 0 ? "/" : trimmed.slice(0, idx);
}

export function KubePodFileBrowser({ scope, pod }: { scope: KubeScope; pod: KubePod }) {
  const runningContainers = useMemo(
    () => pod.containers.filter((c) => c.state === "running"),
    [pod.containers],
  );
  const [container, setContainer] = useState(
    (runningContainers.find((c) => c.kind === "app") ?? runningContainers[0])?.name ?? "",
  );
  const [path, setPath] = useState("/");
  const [pathInput, setPathInput] = useState("/");
  const [entries, setEntries] = useState<PodFileEntry[]>([]);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState("");
  const [previewFile, setPreviewFile] = useState<{ path: string; name: string; content: string } | null>(
    null,
  );
  const [readingFile, setReadingFile] = useState(false);
  const [fileError, setFileError] = useState("");
  const [downloading, setDownloading] = useState(false);

  const scopeRef = useRef(scope);
  scopeRef.current = scope;
  const scopeKey = JSON.stringify([
    scope.context,
    scope.namespace,
    scope.profile ?? "",
    scope.connectionId ?? "",
  ]);
  const lsSeqRef = useRef(0);
  const readSeqRef = useRef(0);
  const mountedRef = useRef(true);
  const pushToast = useToastStore((s) => s.push);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  const loadDir = useCallback(
    async (targetPath: string) => {
      if (!container) return;
      const seq = ++lsSeqRef.current;
      setLoading(true);
      setError("");
      try {
        const list = await ipc.kubePodLs(scopeRef.current, pod.name, container || null, targetPath);
        if (!mountedRef.current || seq !== lsSeqRef.current) return;
        const sorted = [...(Array.isArray(list) ? list : [])].sort((a, b) => {
          const aDir = a.kind === "dir" || a.kind === "directory";
          const bDir = b.kind === "dir" || b.kind === "directory";
          if (aDir !== bDir) return aDir ? -1 : 1;
          return a.name.localeCompare(b.name);
        });
        setEntries(sorted);
        setPath(targetPath);
        setPathInput(targetPath);
      } catch (reason) {
        if (mountedRef.current && seq === lsSeqRef.current) setError(String(reason));
      } finally {
        if (mountedRef.current && seq === lsSeqRef.current) setLoading(false);
      }
    },
    [scopeKey, pod.name, container],
  );

  useEffect(() => {
    setPreviewFile(null);
    setFileError("");
    void loadDir("/");
  }, [loadDir]);

  async function openEntry(entry: PodFileEntry) {
    const fullPath = joinPodPath(path, entry.name);
    if (entry.kind === "dir" || entry.kind === "directory") {
      setPreviewFile(null);
      setFileError("");
      void loadDir(fullPath);
      return;
    }
    const seq = ++readSeqRef.current;
    setReadingFile(true);
    setFileError("");
    try {
      const content = await ipc.kubePodReadFile(
        scopeRef.current,
        pod.name,
        container || null,
        fullPath,
        65536,
      );
      if (!mountedRef.current || seq !== readSeqRef.current) return;
      setPreviewFile({ path: fullPath, name: entry.name, content });
    } catch (reason) {
      if (mountedRef.current && seq === readSeqRef.current) setFileError(String(reason));
    } finally {
      if (mountedRef.current && seq === readSeqRef.current) setReadingFile(false);
    }
  }

  async function handleDownload() {
    if (!previewFile || downloading) return;
    setDownloading(true);
    try {
      const saved = await ipc.exportTextFile(previewFile.name, previewFile.content);
      if (saved) pushToast("success", `文件已保存到 ${saved}`);
    } catch (reason) {
      pushToast("error", `下载失败：${String(reason)}`);
    } finally {
      setDownloading(false);
    }
  }

  const breadcrumbs = useMemo(() => {
    const parts = path.split("/").filter(Boolean);
    const acc: { label: string; fullPath: string }[] = [{ label: "/", fullPath: "/" }];
    let cur = "";
    for (const part of parts) {
      cur += `/${part}`;
      acc.push({ label: part, fullPath: cur });
    }
    return acc;
  }, [path]);

  const previewLines = useMemo(() => {
    if (!previewFile) return null;
    const lang = detectConfigLanguage(previewFile.name);
    return previewFile.content.split("\n").map((line) => tokenizeConfigLine(line, lang));
  }, [previewFile]);

  if (!runningContainers.length) {
    return (
      <section
        aria-label="Pod 文件浏览"
        className="rounded border border-edge bg-panel p-4 text-xs text-weak"
      >
        当前 Pod 没有运行中的容器，无法浏览容器文件系统。
      </section>
    );
  }

  return (
    <section aria-label="Pod 文件浏览" className="space-y-3 text-xs">
      <div className="flex flex-wrap items-center gap-2">
        <Select
          aria-label="文件浏览容器"
          value={container}
          options={runningContainers.map((c) => ({ value: c.name, label: c.name }))}
          onValueChange={(value) => {
            setContainer(value);
            setPreviewFile(null);
          }}
        />
        <button
          type="button"
          className="toolbar-button"
          disabled={loading || path === "/"}
          aria-label="返回上级目录"
          onClick={() => void loadDir(parentPodPath(path))}
        >
          <ArrowUp size={13} aria-hidden="true" />
          上级
        </button>
        <form
          className="flex min-w-44 flex-1 items-center gap-1"
          onSubmit={(e) => {
            e.preventDefault();
            const next = pathInput.trim() || "/";
            void loadDir(next.startsWith("/") ? next : `/${next}`);
          }}
        >
          <input
            aria-label="容器目录路径"
            value={pathInput}
            onChange={(e) => setPathInput(e.currentTarget.value)}
            className="h-7 min-w-0 flex-1 rounded border border-edge bg-raised px-2 font-mono text-xs outline-none focus:border-accent"
          />
          <button type="submit" className="toolbar-button" disabled={loading}>
            前往
          </button>
        </form>
        <button
          type="button"
          className="toolbar-button"
          disabled={loading}
          aria-label="刷新目录"
          onClick={() => void loadDir(path)}
        >
          <RefreshCw size={13} className={loading ? "animate-spin" : ""} aria-hidden="true" />
          刷新
        </button>
      </div>

      <nav
        aria-label="目录面包屑"
        className="flex flex-wrap items-center gap-1 rounded border border-edge bg-sidebar px-2.5 py-1.5 font-mono text-[11px]"
      >
        <FolderOpen size={12} className="shrink-0 text-accent" aria-hidden="true" />
        {breadcrumbs.map((crumb, idx) => (
          <span key={crumb.fullPath} className="inline-flex items-center gap-1">
            {idx > 0 && <span className="text-weak">/</span>}
            <button
              type="button"
              className={`rounded px-1 py-0.5 hover:bg-raised ${idx === breadcrumbs.length - 1 ? "font-semibold text-neutral-100" : "text-weak hover:text-neutral-200"}`}
              onClick={() => void loadDir(crumb.fullPath)}
            >
              {crumb.label}
            </button>
          </span>
        ))}
      </nav>

      {error && (
        <p role="alert" className="break-words text-danger">
          {error}
        </p>
      )}

      <div className="max-h-64 overflow-auto rounded border border-edge bg-panel">
        {loading && !entries.length ? (
          <p role="status" className="p-4 text-center text-weak">
            正在读取目录 {path}…
          </p>
        ) : entries.length === 0 ? (
          <p className="p-4 text-center text-weak">空目录。</p>
        ) : (
          <table className="w-full border-collapse text-left font-mono text-[11px]">
            <thead className="sticky top-0 border-b border-edge bg-sidebar text-weak">
              <tr>
                <th className="px-2.5 py-1.5 font-normal">名称</th>
                <th className="px-2 py-1.5 font-normal">权限</th>
                <th className="px-2 py-1.5 text-right font-normal">大小</th>
                <th className="px-2.5 py-1.5 text-right font-normal">修改时间</th>
              </tr>
            </thead>
            <tbody className="divide-y divide-edge/60">
              {entries.map((entry) => {
                const isDir = entry.kind === "dir" || entry.kind === "directory";
                const isLink = entry.kind === "link" || entry.kind === "symlink";
                const fullPath = joinPodPath(path, entry.name);
                const active = previewFile?.path === fullPath;
                return (
                  <tr
                    key={`${entry.kind}/${entry.name}`}
                    className={`cursor-pointer hover:bg-raised/70 ${active ? "bg-accent/10" : ""}`}
                    onClick={() => void openEntry(entry)}
                  >
                    <td className="px-2.5 py-1.5">
                      <button
                        type="button"
                        className="inline-flex items-center gap-1.5 text-left text-neutral-100"
                        onClick={(e) => {
                          e.stopPropagation();
                          void openEntry(entry);
                        }}
                      >
                        {isDir ? (
                          <Folder size={13} className="shrink-0 text-neutral-300" aria-hidden="true" />
                        ) : isLink ? (
                          <Link2 size={13} className="shrink-0 text-neutral-400" aria-hidden="true" />
                        ) : (
                          <FileText size={13} className="shrink-0 text-weak" aria-hidden="true" />
                        )}
                        <span className="break-all">
                          {entry.name}
                          {isDir ? "/" : ""}
                        </span>
                      </button>
                    </td>
                    <td className="px-2 py-1.5 text-weak">{entry.mode || "—"}</td>
                    <td className="px-2 py-1.5 text-right tabular-nums text-weak">
                      {isDir ? "—" : formatBytes(entry.size)}
                    </td>
                    <td className="px-2.5 py-1.5 text-right text-weak">{entry.modified || "—"}</td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        )}
      </div>

      {readingFile && (
        <p role="status" className="text-weak">
          正在读取文件内容（已自动脱敏）…
        </p>
      )}
      {fileError && (
        <p role="alert" className="break-words text-danger">
          {fileError}
        </p>
      )}

      {previewFile && (
        <section aria-label="容器文件内容预览" className="rounded border border-edge bg-bg">
          <div className="flex flex-wrap items-center justify-between gap-2 border-b border-edge bg-sidebar px-3 py-1.5">
            <span
              className="min-w-0 truncate font-mono text-[11px] font-medium text-neutral-100"
              title={previewFile.path}
            >
              {previewFile.path}
            </span>
            <div className="flex items-center gap-1">
              <button
                type="button"
                className="toolbar-button"
                onClick={() =>
                  void navigator.clipboard.writeText(previewFile.content).then(
                    () => pushToast("success", "文件内容已复制"),
                    (err) => pushToast("error", String(err)),
                  )
                }
              >
                <Copy size={12} aria-hidden="true" />
                复制
              </button>
              <button
                type="button"
                className="toolbar-button text-accent"
                disabled={downloading}
                onClick={() => void handleDownload()}
              >
                <Download size={12} aria-hidden="true" />
                {downloading ? "保存中…" : "下载"}
              </button>
            </div>
          </div>
          <pre className="max-h-64 overflow-auto p-2.5 font-mono text-[11px] leading-5 select-text">
            {previewLines?.map((tokens, idx) => (
              <div key={idx} className="whitespace-pre">
                <span className="mr-3 inline-block w-7 select-none text-right tabular-nums text-neutral-600">
                  {idx + 1}
                </span>
                {tokens.map((tok, tIdx) => (
                  <span key={tIdx} className={tok.cls || undefined}>
                    {tok.text}
                  </span>
                ))}
              </div>
            ))}
          </pre>
        </section>
      )}
    </section>
  );
}
