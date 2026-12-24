import { useCallback, useEffect, useMemo, useState } from "react";
import {
  AlertTriangle,
  Bot,
  Check,
  Code2,
  Copy,
  Download,
  File,
  FileArchive,
  FileCode2,
  FileImage,
  FileJson,
  FileText,
  Folder,
  FolderOpen,
  Link,
  Loader2,
  Pencil,
  RefreshCw,
  ScrollText,
  WrapText,
  X,
} from "lucide-react";
import { ipc } from "../../lib/ipc";
import { useI18n, tr, translate } from "../../lib/i18n";
import { askAi } from "../../lib/agent/askAi";
import type { RemoteEntry } from "../../lib/types";
import { formatBytes } from "./sftpShared";

export interface SftpQuickLookProps {
  sid: string;
  entry: RemoteEntry;
  dirPath: string;
  isFtp: boolean;
  disabled: boolean;
  overlay?: boolean;
  onClose: () => void;
  onOpenEditor: (entry: RemoteEntry) => void;
  onDownload: (entry: RemoteEntry) => void;
  onOpenDir?: (entry: RemoteEntry) => void;
}

const QUICK_LOOK_MAX_BYTES = 256 * 1024;
const MAX_RENDER_LINES = 2000;

const BINARY_EXTENSIONS = new Set([
  "png",
  "jpg",
  "jpeg",
  "gif",
  "webp",
  "ico",
  "bmp",
  "tiff",
  "avif",
  "heic",
  "psd",
  "pdf",
  "doc",
  "docx",
  "xls",
  "xlsx",
  "ppt",
  "pptx",
  "zip",
  "gz",
  "tgz",
  "tar",
  "bz2",
  "xz",
  "7z",
  "rar",
  "zst",
  "lz4",
  "wasm",
  "so",
  "dylib",
  "dll",
  "exe",
  "bin",
  "o",
  "a",
  "class",
  "jar",
  "war",
  "pyc",
  "pyo",
  "sqlite",
  "sqlite3",
  "db",
  "parquet",
  "avro",
  "pb",
  "onnx",
  "pt",
  "safetensors",
  "mp3",
  "mp4",
  "mov",
  "avi",
  "mkv",
  "wav",
  "flac",
  "ogg",
  "webm",
  "ttf",
  "otf",
  "woff",
  "woff2",
  "eot",
  "dmg",
  "iso",
  "deb",
  "rpm",
  "pkg",
  "apk",
  "ipa",
  "msi",
]);

const IMAGE_EXTENSIONS = new Set(["png", "jpg", "jpeg", "gif", "webp", "ico", "bmp", "svg", "avif"]);
const ARCHIVE_EXTENSIONS = new Set(["zip", "gz", "tgz", "tar", "bz2", "xz", "7z", "rar", "zst"]);
const CODE_EXTENSIONS = new Set([
  "ts",
  "tsx",
  "js",
  "jsx",
  "mjs",
  "cjs",
  "rs",
  "go",
  "py",
  "rb",
  "php",
  "java",
  "kt",
  "swift",
  "c",
  "cc",
  "cpp",
  "h",
  "hpp",
  "cs",
  "sh",
  "bash",
  "zsh",
  "fish",
  "sql",
  "graphql",
  "proto",
  "html",
  "css",
  "scss",
  "less",
  "vue",
  "svelte",
  "dockerfile",
  "makefile",
  "tf",
  "hcl",
]);
const YAML_EXTENSIONS = new Set(["yml", "yaml"]);
const LOG_EXTENSIONS = new Set(["log", "out", "err"]);

const joinRemote = (dir: string, name: string) => `${dir.replace(/\/$/, "")}/${name}`;

function formatMode(perms: number | null): string {
  if (perms === null) return "—";
  const oct = (perms & 0o7777).toString(8).padStart(4, "0");
  const bits = perms & 0o777;
  const rwx = (shift: number) =>
    `${bits & (4 << shift) ? "r" : "-"}${bits & (2 << shift) ? "w" : "-"}${bits & (1 << shift) ? "x" : "-"}`;
  return `${oct} (${rwx(6)}${rwx(3)}${rwx(0)})`;
}

function formatMtime(modified: number | null, en: boolean, compact = false): string {
  if (modified === null) return "—";
  const d = new Date(modified * 1000);
  if (Number.isNaN(d.getTime())) return "—";
  return d.toLocaleString(
    tr(en, "common.enUs"),
    compact
      ? { month: "2-digit", day: "2-digit", hour: "2-digit", minute: "2-digit" }
      : {
          year: "numeric",
          month: "2-digit",
          day: "2-digit",
          hour: "2-digit",
          minute: "2-digit",
          second: "2-digit",
        },
  );
}

function fileExtension(name: string): string {
  const lower = name.toLowerCase();
  if (lower.endsWith(".tar.gz") || lower.endsWith(".tar.bz2") || lower.endsWith(".tar.xz")) return "tar";
  const idx = lower.lastIndexOf(".");
  return idx > 0 ? lower.slice(idx + 1) : "";
}

function isLogFile(name: string): boolean {
  const lower = name.toLowerCase();
  const ext = fileExtension(lower);
  if (LOG_EXTENSIONS.has(ext)) return true;
  return /\.log\.\d+$/i.test(lower) || /^(syslog|messages|dmesg|daemon|auth|kern)(\.\d+)?$/i.test(lower);
}

function isJsonFile(name: string): boolean {
  const ext = fileExtension(name);
  return ext === "json" || ext === "geojson" || ext === "har";
}

function isBinaryExtension(name: string): boolean {
  return BINARY_EXTENSIONS.has(fileExtension(name));
}

function hasBinaryControlChars(text: string): boolean {
  if (!text) return false;
  const sampleLen = Math.min(text.length, 16384);
  let suspicious = 0;
  for (let i = 0; i < sampleLen; i++) {
    const code = text.charCodeAt(i);
    if (code === 0) return true;
    if (code < 32 && code !== 9 && code !== 10 && code !== 13 && code !== 12 && code !== 27) {
      suspicious += 1;
    }
  }
  return suspicious > 0 && suspicious / sampleLen > 0.01;
}

function detectBadge(entry: RemoteEntry): string {
  if (entry.kind === "directory") return "DIR";
  if (entry.kind === "link") return "LINK";
  const ext = fileExtension(entry.name);
  if (isJsonFile(entry.name)) return "JSON";
  if (YAML_EXTENSIONS.has(ext)) return "YAML";
  if (isLogFile(entry.name)) return "LOG";
  if (isBinaryExtension(entry.name)) return ext ? ext.toUpperCase() : "BIN";
  if (CODE_EXTENSIONS.has(ext)) return ext.toUpperCase();
  if (ext) return ext.toUpperCase();
  return "TEXT";
}

function renderEntryIcon(entry: RemoteEntry) {
  if (entry.kind === "directory")
    return <Folder size={14} className="shrink-0 text-neutral-200" aria-hidden="true" />;
  if (entry.kind === "link")
    return <Link size={14} className="shrink-0 text-neutral-300" aria-hidden="true" />;
  const ext = fileExtension(entry.name);
  if (isJsonFile(entry.name))
    return <FileJson size={14} className="shrink-0 text-neutral-300" aria-hidden="true" />;
  if (isLogFile(entry.name))
    return <ScrollText size={14} className="shrink-0 text-neutral-300" aria-hidden="true" />;
  if (IMAGE_EXTENSIONS.has(ext))
    return <FileImage size={14} className="shrink-0 text-neutral-300" aria-hidden="true" />;
  if (ARCHIVE_EXTENSIONS.has(ext))
    return <FileArchive size={14} className="shrink-0 text-neutral-300" aria-hidden="true" />;
  if (CODE_EXTENSIONS.has(ext) || YAML_EXTENSIONS.has(ext))
    return <FileCode2 size={14} className="shrink-0 text-neutral-300" aria-hidden="true" />;
  if (
    ext === "txt" ||
    ext === "md" ||
    ext === "conf" ||
    ext === "cfg" ||
    ext === "ini" ||
    ext === "env" ||
    ext === "toml"
  ) {
    return <FileText size={14} className="shrink-0 text-neutral-300" aria-hidden="true" />;
  }
  return <File size={14} className="shrink-0 text-weak" aria-hidden="true" />;
}

function logLineClass(line: string, isLog: boolean): string {
  if (!isLog) return "text-neutral-200";
  if (/\b(FATAL|PANIC|CRIT|CRITICAL|ERROR|ERR|EXCEPTION|TRACEBACK|SEGFAULT)\b/i.test(line)) {
    return "bg-danger/[0.11] text-danger";
  }
  if (/\b(WARN|WARNING|DEPRECATED)\b/i.test(line)) {
    return "bg-warn/[0.09] text-warn";
  }
  if (/\b(DEBUG|TRACE)\b/i.test(line)) {
    return "text-neutral-400";
  }
  if (/\b(INFO|NOTICE|READY|STARTED|SUCCESS)\b/i.test(line)) {
    return "text-neutral-100";
  }
  return "text-neutral-200";
}

type PreviewState =
  | { status: "loading" }
  | {
      status: "text";
      text: string;
      source: "read" | "tail";
      permissions: number | null;
      modified: number | null;
    }
  | { status: "binary"; reason: "ext" | "content" | "ftp" }
  | { status: "oversized"; size: number }
  | { status: "nonfile" }
  | { status: "error"; message: string };

const miniBtn =
  "inline-flex h-7 items-center justify-center gap-1 rounded-md border border-white/[0.09] bg-white/[0.04] px-2 text-[11px] text-neutral-200 transition-colors hover:border-white/[0.18] hover:bg-white/[0.09] hover:text-white disabled:opacity-40 disabled:cursor-not-allowed";
const primaryBtn =
  "inline-flex h-7 items-center justify-center gap-1 rounded-md bg-neutral-100 px-2.5 text-[11px] font-medium text-bg transition-colors hover:bg-white disabled:opacity-40 disabled:cursor-not-allowed";

export function SftpQuickLook({
  sid,
  entry,
  dirPath,
  isFtp,
  disabled,
  overlay = false,
  onClose,
  onOpenEditor,
  onDownload,
  onOpenDir,
}: SftpQuickLookProps) {
  const { t, en } = useI18n();
  const fullPath = useMemo(() => joinRemote(dirPath, entry.name), [dirPath, entry.name]);
  const [preview, setPreview] = useState<PreviewState>({ status: "loading" });
  const [jsonFormatted, setJsonFormatted] = useState(true);
  const [wrapLines, setWrapLines] = useState(true);
  const [copiedPath, setCopiedPath] = useState(false);
  const [reloadTick, setReloadTick] = useState(0);

  const isLog = useMemo(() => isLogFile(entry.name), [entry.name]);
  const isJson = useMemo(() => isJsonFile(entry.name), [entry.name]);
  const badge = useMemo(() => detectBadge(entry), [entry]);

  const loadTail = useCallback(async () => {
    setPreview({ status: "loading" });
    try {
      const output = await ipc.sftpTail(sid, fullPath, 200);
      if (typeof output !== "string") {
        setPreview({
          status: "error",
          message: t("sftp.tailPreviewIsUnavailable"),
        });
        return;
      }
      if (hasBinaryControlChars(output)) {
        setPreview({ status: "binary", reason: "content" });
        return;
      }
      setPreview({
        status: "text",
        text: output,
        source: "tail",
        permissions: null,
        modified: entry.modified,
      });
    } catch (err) {
      setPreview({ status: "error", message: String(err) });
    }
  }, [sid, fullPath, entry.modified, en]);

  useEffect(() => {
    let cancelled = false;
    setJsonFormatted(true);
    setCopiedPath(false);

    if (entry.kind !== "file") {
      setPreview({ status: "nonfile" });
      return;
    }
    if (isFtp) {
      setPreview({ status: "binary", reason: "ftp" });
      return;
    }
    if (isBinaryExtension(entry.name)) {
      setPreview({ status: "binary", reason: "ext" });
      return;
    }
    if (entry.size !== null && entry.size > QUICK_LOOK_MAX_BYTES) {
      if (isLog && typeof ipc.sftpTail === "function") {
        setPreview({ status: "loading" });
        void ipc.sftpTail(sid, fullPath, 200).then(
          (output) => {
            if (cancelled) return;
            if (typeof output === "string" && !hasBinaryControlChars(output)) {
              setPreview({
                status: "text",
                text: output,
                source: "tail",
                permissions: null,
                modified: entry.modified,
              });
            } else {
              setPreview({ status: "binary", reason: "content" });
            }
          },
          (err) => {
            if (!cancelled) setPreview({ status: "error", message: String(err) });
          },
        );
      } else {
        setPreview({ status: "oversized", size: entry.size });
      }
      return () => {
        cancelled = true;
      };
    }

    setPreview({ status: "loading" });
    void (async () => {
      try {
        const doc =
          typeof ipc.sftpReadText === "function" ? await ipc.sftpReadText(sid, fullPath) : undefined;
        if (cancelled) return;
        if (doc && typeof doc.text === "string") {
          if (hasBinaryControlChars(doc.text)) {
            setPreview({ status: "binary", reason: "content" });
          } else {
            setPreview({
              status: "text",
              text: doc.text,
              source: "read",
              permissions: doc.permissions ?? null,
              modified: doc.modified ?? entry.modified,
            });
          }
          return;
        }
        if (typeof ipc.sftpTail === "function") {
          const tail = await ipc.sftpTail(sid, fullPath, 200);
          if (cancelled) return;
          if (typeof tail === "string") {
            if (hasBinaryControlChars(tail)) {
              setPreview({ status: "binary", reason: "content" });
            } else {
              setPreview({
                status: "text",
                text: tail,
                source: "tail",
                permissions: null,
                modified: entry.modified,
              });
            }
            return;
          }
        }
        setPreview({
          status: "error",
          message: translate("sftp.previewContentUnavailable"),
        });
      } catch (err) {
        if (cancelled) return;
        const msg = String(err);
        if (/二进制|控制字符|UTF-8|binary|utf-?8/i.test(msg)) {
          setPreview({ status: "binary", reason: "content" });
        } else if (/1 MiB|too large|oversize|变大/i.test(msg)) {
          setPreview({ status: "oversized", size: entry.size ?? QUICK_LOOK_MAX_BYTES + 1 });
        } else {
          setPreview({ status: "error", message: msg });
        }
      }
    })();

    return () => {
      cancelled = true;
    };
  }, [sid, fullPath, entry.kind, entry.name, entry.size, entry.modified, isFtp, isLog, reloadTick]);

  const jsonInfo = useMemo(() => {
    if (preview.status !== "text" || !isJson || !preview.text.trim()) {
      return { valid: false, formatted: "" };
    }
    try {
      const parsed = JSON.parse(preview.text);
      return { valid: true, formatted: JSON.stringify(parsed, null, 2) };
    } catch {
      return { valid: false, formatted: "" };
    }
  }, [preview, isJson]);

  const renderedText = useMemo(() => {
    if (preview.status !== "text") return "";
    return jsonInfo.valid && jsonFormatted ? jsonInfo.formatted : preview.text;
  }, [preview, jsonInfo, jsonFormatted]);

  const { lines, truncatedLines } = useMemo(() => {
    if (!renderedText) return { lines: [] as string[], truncatedLines: 0 };
    const normalized = renderedText.replace(/\r\n/g, "\n");
    const all = normalized.endsWith("\n") ? normalized.slice(0, -1).split("\n") : normalized.split("\n");
    if (all.length > MAX_RENDER_LINES) {
      return { lines: all.slice(0, MAX_RENDER_LINES), truncatedLines: all.length - MAX_RENDER_LINES };
    }
    return { lines: all, truncatedLines: 0 };
  }, [renderedText]);

  const resolvedPermissions = preview.status === "text" ? preview.permissions : null;
  const resolvedModified = preview.status === "text" ? preview.modified : entry.modified;
  const canDownload = isFtp ? entry.kind === "file" : entry.kind === "file" || entry.kind === "directory";
  const canEdit = !isFtp && entry.kind === "file" && preview.status !== "binary";

  const copyPath = () => {
    void navigator.clipboard
      ?.writeText(fullPath)
      .then(() => {
        setCopiedPath(true);
        window.setTimeout(() => setCopiedPath(false), 1800);
      })
      .catch(() => {});
  };

  const handleAskAi = () => {
    if (isFtp) return;
    const snippet = preview.status === "text" && renderedText ? renderedText.slice(0, 7500) : undefined;
    const prompt =
      entry.kind === "file"
        ? t("sftp.analyzeRemoteFileIdentifyPotential", { fullPath, value: formatBytes(entry.size) })
        : t("sftp.inspectRemoteDirectoryStructureAnd2", { fullPath });
    askAi({ prompt, selection: snippet, sessionId: sid });
  };

  return (
    <section
      role="region"
      aria-label={t("sftp.quickLookPreview")}
      className={
        overlay
          ? "conch-glass-modal absolute inset-y-0 right-0 z-30 flex w-80 max-w-full flex-col border-l border-edge text-xs shadow-2xl xl:w-96"
          : "flex h-full w-80 shrink-0 flex-col border-l border-edge bg-sidebar text-xs xl:w-96"
      }
      onKeyDown={(e) => {
        if (e.key === "Escape" && !e.nativeEvent.isComposing && e.keyCode !== 229) {
          e.preventDefault();
          e.stopPropagation();
          onClose();
        }
      }}
    >
      <div className="shrink-0 space-y-2 border-b border-white/[0.07] bg-white/[0.025] px-3.5 py-2.5">
        <div className="flex items-center justify-between gap-2">
          <div className="flex min-w-0 items-center gap-2">
            {renderEntryIcon(entry)}
            <span className="truncate font-mono text-xs font-medium text-neutral-100" title={entry.name}>
              {entry.name}
            </span>
            <span className="shrink-0 rounded border border-white/[0.09] bg-white/[0.04] px-1.5 py-0.5 font-mono text-[9px] font-medium text-neutral-300">
              {badge}
            </span>
          </div>
          <button
            type="button"
            aria-label={t("sftp.closeQuickLook")}
            title={t("sftp.closeEsc")}
            onClick={onClose}
            className="inline-flex h-6 w-6 shrink-0 items-center justify-center rounded-md text-weak transition-colors hover:bg-white/[0.08] hover:text-neutral-100"
          >
            <X size={13} aria-hidden="true" />
          </button>
        </div>

        <div className="flex items-center gap-1.5 rounded-md border border-white/[0.07] bg-black/30 px-2 py-1">
          <span
            className="min-w-0 flex-1 truncate font-mono text-[10px] text-neutral-300 select-text"
            title={fullPath}
          >
            {fullPath}
          </span>
          <button
            type="button"
            aria-label={t("sftp.copyPath")}
            title={t("sftp.copyFullRemotePath")}
            onClick={copyPath}
            className="inline-flex h-5 shrink-0 items-center gap-1 rounded px-1.5 text-[10px] text-weak transition-colors hover:bg-white/[0.08] hover:text-white"
          >
            {copiedPath ? (
              <>
                <Check size={10} className="text-ok" aria-hidden="true" />
                <span className="text-ok">{t("common.copied")}</span>
              </>
            ) : (
              <>
                <Copy size={10} aria-hidden="true" />
                <span>{t("sftp.copy")}</span>
              </>
            )}
          </button>
        </div>

        <dl className="conch-glass-bar grid grid-cols-3 gap-1.5 rounded-lg px-2.5 py-1.5 text-[10px]">
          <div className="min-w-0">
            <dt className="text-weak">{t("sftp.size")}</dt>
            <dd className="truncate font-mono text-neutral-200 tabular-nums">{formatBytes(entry.size)}</dd>
          </div>
          <div className="min-w-0">
            <dt className="text-weak">{t("sftp.mode")}</dt>
            <dd
              className="truncate font-mono text-neutral-200 tabular-nums"
              title={formatMode(resolvedPermissions)}
            >
              {formatMode(resolvedPermissions)}
            </dd>
          </div>
          <div className="min-w-0">
            <dt className="text-weak">{t("sftp.modified")}</dt>
            <dd
              className="truncate font-mono text-neutral-200 tabular-nums"
              title={formatMtime(resolvedModified, en)}
            >
              {formatMtime(resolvedModified, en, true)}
            </dd>
          </div>
        </dl>
      </div>

      {preview.status === "text" && (
        <div className="flex shrink-0 flex-wrap items-center justify-between gap-1.5 border-b border-white/[0.06] bg-white/[0.015] px-3 py-1.5 text-[10px]">
          <div className="flex items-center gap-1.5 text-weak">
            <span className="font-mono tabular-nums text-neutral-300">
              {t("sftp.lines", { count: lines.length })}
            </span>
            {preview.source === "tail" && (
              <span className="rounded-full border border-white/[0.12] bg-white/[0.06] px-1.5 py-0.5 text-[9px] text-neutral-200">
                {t("sftp.tail200")}
              </span>
            )}
            {isLog && (
              <span className="rounded-full border border-warn/30 bg-warn/10 px-1.5 py-0.5 text-[9px] text-warn">
                {t("sftp.logHighlights")}
              </span>
            )}
          </div>
          <div className="flex items-center gap-1">
            {jsonInfo.valid && (
              <div
                role="group"
                aria-label={t("sftp.jsonViewMode")}
                className="conch-glass-bar inline-flex items-center rounded-md p-0.5"
              >
                <button
                  type="button"
                  aria-pressed={jsonFormatted}
                  onClick={() => setJsonFormatted(true)}
                  className={`rounded px-1.5 py-0.5 text-[10px] transition-colors ${jsonFormatted ? "bg-white/[0.12] font-medium text-white" : "text-weak hover:text-neutral-200"}`}
                >
                  {t("sftp.formatted")}
                </button>
                <button
                  type="button"
                  aria-pressed={!jsonFormatted}
                  onClick={() => setJsonFormatted(false)}
                  className={`rounded px-1.5 py-0.5 text-[10px] transition-colors ${!jsonFormatted ? "bg-white/[0.12] font-medium text-white" : "text-weak hover:text-neutral-200"}`}
                >
                  {t("sftp.raw")}
                </button>
              </div>
            )}
            <button
              type="button"
              aria-pressed={wrapLines}
              aria-label={t("sftp.toggleLineWrap")}
              title={t("sftp.toggleLineWrap")}
              onClick={() => setWrapLines((v) => !v)}
              className={`inline-flex h-5 w-5 items-center justify-center rounded border transition-colors ${wrapLines ? "border-white/[0.2] bg-white/[0.12] text-white" : "border-white/[0.08] bg-white/[0.03] text-weak hover:text-neutral-200"}`}
            >
              <WrapText size={11} aria-hidden="true" />
            </button>
            <button
              type="button"
              aria-label={t("sftp.reloadPreview")}
              title={t("sftp.reloadPreview")}
              disabled={disabled}
              onClick={() => setReloadTick((n) => n + 1)}
              className="inline-flex h-5 w-5 items-center justify-center rounded border border-white/[0.08] bg-white/[0.03] text-weak transition-colors hover:text-neutral-200 disabled:opacity-40"
            >
              <RefreshCw size={10} aria-hidden="true" />
            </button>
          </div>
        </div>
      )}

      <div className="min-h-0 flex-1 overflow-auto bg-black/30">
        {preview.status === "loading" && (
          <div className="flex h-full min-h-36 flex-col items-center justify-center gap-2 p-4 text-weak">
            <Loader2 size={18} className="animate-spin text-neutral-300" aria-hidden="true" />
            <span>{t("sftp.loadingPreview")}</span>
          </div>
        )}

        {preview.status === "text" &&
          (lines.length === 0 ? (
            <div className="flex h-full min-h-32 flex-col items-center justify-center gap-1.5 p-4 text-center text-weak">
              <FileText size={18} className="text-white/25" aria-hidden="true" />
              <span>{t("sftp.emptyFile0Bytes")}</span>
            </div>
          ) : (
            <div className="min-h-full">
              <pre
                aria-label={t("sftp.fileContentPreview")}
                className={`m-0 p-2 font-mono text-[11px] leading-[1.55] select-text ${wrapLines ? "whitespace-pre-wrap break-all" : "whitespace-pre"}`}
              >
                {lines.map((line, idx) => (
                  <div key={idx} className={`flex rounded-sm px-1 ${logLineClass(line, isLog)}`}>
                    <span
                      aria-hidden="true"
                      className="mr-2.5 w-8 shrink-0 select-none border-r border-white/[0.07] pr-2 text-right text-[10px] tabular-nums text-white/25"
                    >
                      {idx + 1}
                    </span>
                    <span className="min-w-0 flex-1">{line || " "}</span>
                  </div>
                ))}
              </pre>
              {truncatedLines > 0 && (
                <p className="border-t border-white/[0.07] bg-white/[0.02] px-3 py-2 text-center text-[10px] text-weak">
                  {t("sftp.moreLinesOmittedOpenIn", { truncatedLines })}
                </p>
              )}
            </div>
          ))}

        {preview.status === "binary" && (
          <div className="p-3.5">
            <div className="conch-glass-card space-y-3 rounded-lg p-3.5">
              <div className="flex items-start gap-2">
                <span className="mt-0.5 shrink-0">{renderEntryIcon(entry)}</span>
                <div className="min-w-0 space-y-1">
                  <p className="font-medium text-neutral-100">
                    {preview.reason === "ftp"
                      ? t("sftp.metadataOnlyPreviewFtp")
                      : t("sftp.binaryFileMetadataOnly")}
                  </p>
                  <p className="text-[11px] leading-relaxed text-weak">
                    {preview.reason === "ftp"
                      ? t("sftp.inlineTextPreviewIsOnly")
                      : t("sftp.binaryContentIsNotRendered")}
                  </p>
                </div>
              </div>
              <div className="flex flex-wrap items-center gap-2 border-t border-white/[0.07] pt-3">
                <button
                  type="button"
                  className={primaryBtn}
                  disabled={disabled || !canDownload}
                  onClick={() => onDownload(entry)}
                >
                  <Download size={11} aria-hidden="true" />
                  {t("sftp.downloadFile")}
                </button>
              </div>
            </div>
          </div>
        )}

        {preview.status === "oversized" && (
          <div className="p-3.5">
            <div className="conch-glass-card space-y-3 rounded-lg p-3.5">
              <div className="flex items-start gap-2">
                <Code2 size={14} className="mt-0.5 shrink-0 text-warn" aria-hidden="true" />
                <div className="min-w-0 space-y-1">
                  <p className="font-medium text-neutral-100">{t("sftp.largeFile256Kib")}</p>
                  <p className="text-[11px] leading-relaxed text-weak">
                    {t("sftp.thisFileIsQuickLook", { value: formatBytes(preview.size) })}
                  </p>
                </div>
              </div>
              <div className="flex flex-wrap items-center gap-2 border-t border-white/[0.07] pt-3">
                <button
                  type="button"
                  className={primaryBtn}
                  disabled={disabled || !canDownload}
                  onClick={() => onDownload(entry)}
                >
                  <Download size={11} aria-hidden="true" />
                  {t("sftp.download")}
                </button>
                {!isFtp && typeof ipc.sftpTail === "function" && (
                  <button
                    type="button"
                    className={miniBtn}
                    disabled={disabled}
                    onClick={() => void loadTail()}
                  >
                    <ScrollText size={11} aria-hidden="true" />
                    {t("sftp.tailLast200Lines")}
                  </button>
                )}
              </div>
            </div>
          </div>
        )}

        {preview.status === "nonfile" && (
          <div className="p-3.5">
            <div className="conch-glass-card space-y-3 rounded-lg p-3.5">
              <div className="flex items-start gap-2">
                <span className="mt-0.5 shrink-0">{renderEntryIcon(entry)}</span>
                <div className="min-w-0 space-y-1">
                  <p className="font-medium text-neutral-100">
                    {entry.kind === "directory" ? t("sftp.remoteDirectory2") : t("sftp.symbolicLink")}
                  </p>
                  <p className="text-[11px] leading-relaxed text-weak">
                    {entry.kind === "directory"
                      ? t("sftp.openThisDirectoryToBrowse")
                      : t("sftp.symbolicLinksAreShownWith")}
                  </p>
                </div>
              </div>
              {entry.kind === "directory" && onOpenDir && (
                <div className="flex items-center gap-2 border-t border-white/[0.07] pt-3">
                  <button
                    type="button"
                    className={primaryBtn}
                    disabled={disabled}
                    onClick={() => onOpenDir(entry)}
                  >
                    <FolderOpen size={11} aria-hidden="true" />
                    {t("sftp.openDirectory")}
                  </button>
                </div>
              )}
            </div>
          </div>
        )}

        {preview.status === "error" && (
          <div className="p-3.5">
            <div role="alert" className="space-y-3 rounded-lg border border-danger/30 bg-danger/10 p-3.5">
              <div className="flex items-start gap-2 text-danger">
                <AlertTriangle size={14} className="mt-0.5 shrink-0" aria-hidden="true" />
                <p className="min-w-0 break-words text-[11px] leading-relaxed">{preview.message}</p>
              </div>
              <div className="flex flex-wrap items-center gap-2">
                <button
                  type="button"
                  className={miniBtn}
                  disabled={disabled}
                  onClick={() => setReloadTick((n) => n + 1)}
                >
                  <RefreshCw size={11} aria-hidden="true" />
                  {t("sftp.retry")}
                </button>
                <button
                  type="button"
                  className={miniBtn}
                  disabled={disabled || !canDownload}
                  onClick={() => onDownload(entry)}
                >
                  <Download size={11} aria-hidden="true" />
                  {t("sftp.download")}
                </button>
              </div>
            </div>
          </div>
        )}
      </div>

      <footer className="flex shrink-0 flex-wrap items-center gap-1.5 border-t border-white/[0.07] bg-white/[0.025] px-3 py-2.5">
        {!isFtp && entry.kind === "file" && (
          <button
            type="button"
            className={primaryBtn}
            disabled={disabled || !canEdit}
            onClick={() => onOpenEditor(entry)}
          >
            <Pencil size={11} aria-hidden="true" />
            {t("sftp.openInEditor")}
          </button>
        )}
        <button
          type="button"
          className={miniBtn}
          disabled={disabled || !canDownload}
          onClick={() => onDownload(entry)}
        >
          <Download size={11} aria-hidden="true" />
          {t("sftp.download")}
        </button>
        {!isFtp && (
          <button
            type="button"
            className={`${miniBtn} ml-auto !border-white/[0.16] !text-neutral-100 hover:!border-white/[0.26] hover:!bg-white/[0.1]`}
            disabled={disabled}
            onClick={handleAskAi}
          >
            <Bot size={11} aria-hidden="true" />
            {t("sftp.askAi")}
          </button>
        )}
      </footer>
    </section>
  );
}
