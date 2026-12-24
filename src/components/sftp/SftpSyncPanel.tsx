import { useEffect, useMemo, useRef, useState } from "react";
import {
  ArrowLeft,
  ArrowLeftRight,
  ArrowRight,
  Check,
  Download,
  Filter,
  FolderOpen,
  Loader2,
  Plus,
  RefreshCw,
  Server,
  Upload,
} from "lucide-react";
import { ipc } from "../../lib/ipc";
import { useI18nStore, tr } from "../../lib/i18n";
import { getHostEnv } from "../../lib/pasteGuard";
import type { Host } from "../../lib/types";
import { useSessionStore } from "../../stores/sessions";
import { useToastStore } from "../../stores/toast";
import { Select } from "../Select";
import { computeDirSyncPlan, type SyncDiffRow, type SyncStatus } from "../../lib/sftpSync";
import { formatBytes } from "./sftpShared";

type SyncMode = "upload" | "download" | "bidirectional";

interface ComparedTarget {
  tabId: string;
  localDir: string;
  remoteDir: string;
  excludes: string;
}

const DEFAULT_EXCLUDES = ".git,node_modules,*.log,.DS_Store";
const EXCLUDE_PRESETS = [".git", "node_modules", "dist", ".DS_Store", "*.log"] as const;

const STATUS_META: Record<SyncStatus, { zh: string; en: string; cls: string }> = {
  local_only: { zh: "仅本地", en: "Local only", cls: "border-accent/35 bg-accent/12 text-blue-200" },
  remote_only: {
    zh: "仅远端",
    en: "Remote only",
    cls: "border-white/[0.12] bg-white/[0.05] text-neutral-300",
  },
  changed: { zh: "有差异", en: "Changed", cls: "border-warn/30 bg-warn/12 text-warn" },
  same: { zh: "一致", en: "Same", cls: "border-white/[0.08] bg-white/[0.04] text-weak" },
};

const ENV_BAR_CLASS: Record<string, string> = {
  prod: "bg-danger/85",
  staging: "bg-warn/85",
  dev: "bg-neutral-500/80",
};

function parseExcludes(raw: string): string[] {
  return raw
    .split(/[,\n]+/)
    .map((s) => s.trim())
    .filter(Boolean);
}

function joinRemote(base: string, rel: string): string {
  const cleanRel = rel.replace(/^\/+/, "");
  if (!cleanRel) return base;
  return `${base.replace(/\/+$/, "")}/${cleanRel}`;
}

function joinLocal(base: string, rel: string): string {
  const sep = base.includes("\\") ? "\\" : "/";
  const normalizedRel = rel.replace(/[\\/]+/g, sep).replace(new RegExp(`^\\${sep}+`), "");
  return `${base.replace(/[\\/]+$/, "")}${sep}${normalizedRel}`;
}

function decideDirection(row: SyncDiffRow, mode: SyncMode): "upload" | "download" | null {
  if (mode === "upload") {
    return row.status === "remote_only" ? null : "upload";
  }
  if (mode === "download") {
    return row.status === "local_only" ? null : "download";
  }
  if (row.status === "local_only") return "upload";
  if (row.status === "remote_only") return "download";
  if (row.status === "changed") {
    if (row.remoteModified != null && row.localModified != null && row.remoteModified > row.localModified) {
      return "download";
    }
    return "upload";
  }
  return "upload";
}

function defaultCheckedForMode(rows: SyncDiffRow[], mode: SyncMode): string[] {
  return rows
    .filter((r) => {
      if (mode === "upload") return r.status === "local_only" || r.status === "changed";
      if (mode === "download") return r.status === "remote_only" || r.status === "changed";
      return r.status === "local_only" || r.status === "remote_only" || r.status === "changed";
    })
    .map((r) => r.name);
}

export function SftpSyncPanel({
  hosts = [],
  onConnectHost,
  connectingHostIds = [],
}: {
  hosts?: Host[];
  onConnectHost?: (host: Host) => Promise<string | null>;
  connectingHostIds?: number[];
} = {}) {
  const t = useI18nStore((s) => s.t);
  const en = useI18nStore((s) => s.locale) === "en";
  const tabs = useSessionStore((s) => s.tabs);
  const sshTabs = useMemo(() => tabs.filter((tab) => tab.kind === "ssh" && tab.status === "open"), [tabs]);
  const pushToast = useToastStore((s) => s.push);

  const [selectedTarget, setSelectedTarget] = useState(() => (sshTabs[0] ? `tab:${sshTabs[0].id}` : ""));
  const [localDir, setLocalDir] = useState("");
  const [remoteDir, setRemoteDir] = useState(".");
  const [syncMode, setSyncMode] = useState<SyncMode>("upload");
  const [excludesText, setExcludesText] = useState(DEFAULT_EXCLUDES);
  const [rows, setRows] = useState<SyncDiffRow[]>([]);
  const [truncated, setTruncated] = useState(false);
  const [filter, setFilter] = useState<"all" | SyncStatus>("all");
  const [checked, setChecked] = useState<string[]>([]);
  const [comparedTarget, setComparedTarget] = useState<ComparedTarget | null>(null);
  const [staleNotice, setStaleNotice] = useState("");
  const [busy, setBusy] = useState(false);
  const [syncing, setSyncing] = useState(false);
  const [error, setError] = useState("");
  const compareSeq = useRef(0);

  const targetOptions = useMemo(() => {
    const connectedHostIds = new Set(sshTabs.map((tab) => tab.hostId).filter((id): id is number => !!id));
    const opts: Array<{ value: string; label: string }> = [];
    for (const tab of sshTabs) {
      opts.push({
        value: `tab:${tab.id}`,
        label: hosts.length > 0 ? `${tab.title} (${t("tunnelUi.hostOnline")})` : tab.title,
      });
    }
    for (const h of hosts) {
      if (connectedHostIds.has(h.id)) continue;
      opts.push({
        value: `host:${h.id}`,
        label: `${h.alias || h.host} · ${t("tunnelUi.hostAutoConnect")}`,
      });
    }
    return opts;
  }, [sshTabs, hosts, t]);

  const invalidatePreview = (notice = "") => {
    compareSeq.current += 1;
    setBusy(false);
    setSyncing(false);
    setRows([]);
    setTruncated(false);
    setChecked([]);
    setComparedTarget(null);
    setError("");
    setStaleNotice(notice);
  };

  useEffect(() => {
    if (!targetOptions.some((o) => o.value === selectedTarget)) {
      setSelectedTarget(targetOptions[0]?.value ?? "");
    }
  }, [targetOptions, selectedTarget]);

  useEffect(() => {
    invalidatePreview();
  }, [selectedTarget]);

  const activeTab = useMemo(() => {
    if (!selectedTarget.startsWith("tab:")) return undefined;
    const id = selectedTarget.slice(4);
    return sshTabs.find((tab) => tab.id === id);
  }, [selectedTarget, sshTabs]);

  const selectedOfflineHost = useMemo(() => {
    if (!selectedTarget.startsWith("host:")) return undefined;
    const id = Number(selectedTarget.slice(5));
    return hosts.find((h) => h.id === id);
  }, [selectedTarget, hosts]);

  const activeExcludes = useMemo(() => parseExcludes(excludesText), [excludesText]);

  const toggleExcludePreset = (pattern: string) => {
    const next = activeExcludes.includes(pattern)
      ? activeExcludes.filter((p) => p !== pattern)
      : [...activeExcludes, pattern];
    setExcludesText(next.join(","));
  };

  const handleRemoteDirChange = (next: string) => {
    setRemoteDir(next);
    if (rows.length > 0 || comparedTarget !== null) {
      invalidatePreview(tr(en, "sftp.remoteDirectoryChangedPreviousDiff"));
    } else {
      compareSeq.current += 1;
    }
  };

  const handleModeChange = (nextMode: SyncMode) => {
    setSyncMode(nextMode);
    if (rows.length > 0) {
      setChecked(defaultCheckedForMode(rows, nextMode));
    }
  };

  const targetMatchesPreview = Boolean(
    activeTab &&
      comparedTarget &&
      comparedTarget.tabId === activeTab.id &&
      comparedTarget.localDir === localDir &&
      comparedTarget.remoteDir === remoteDir.trim(),
  );

  async function runCompare(pickedLocal?: string | null, force = false) {
    if (busy && !force) return;
    let resolvedTab = activeTab;
    if (!resolvedTab && selectedOfflineHost && onConnectHost) {
      setBusy(true);
      setError("");
      const openedTabId = await onConnectHost(selectedOfflineHost);
      setBusy(false);
      if (!openedTabId) return;
      resolvedTab = useSessionStore
        .getState()
        .tabs.find((tab) => tab.id === openedTabId && tab.status === "open");
      if (resolvedTab) setSelectedTarget(`tab:${resolvedTab.id}`);
    }
    if (!resolvedTab) return;

    const seq = ++compareSeq.current;
    const targetTabId = resolvedTab.id;
    const requestedRemote = remoteDir.trim() || ".";
    const currentExcludes = excludesText;
    setRows([]);
    setTruncated(false);
    setChecked([]);
    setComparedTarget(null);
    setStaleNotice("");
    setBusy(true);
    setError("");
    try {
      const localSnap = await ipc.localDirList(pickedLocal ?? (localDir || null));
      if (seq !== compareSeq.current) return;
      if (!localSnap) return;
      setLocalDir(localSnap.path);

      let diff: SyncDiffRow[];
      let resolvedRemote = requestedRemote;
      let planTruncated = false;

      if (typeof ipc.sftpSyncCompareRecursive === "function") {
        const plan = await ipc.sftpSyncCompareRecursive(
          resolvedTab.sessionId,
          localSnap.path,
          requestedRemote,
          parseExcludes(currentExcludes),
          6,
        );
        if (seq !== compareSeq.current) return;
        resolvedRemote = plan.remote_dir || requestedRemote;
        planTruncated = !!plan.truncated;
        diff = plan.entries
          .filter((entry) => entry.kind === "file")
          .map((entry) => ({
            name: entry.rel_path,
            status: entry.status,
            localSize: entry.local_size ?? null,
            remoteSize: entry.remote_size ?? null,
            localModified: entry.local_modified ?? null,
            remoteModified: entry.remote_modified ?? null,
          }));
      } else {
        const remoteSnap = await ipc.sftpList(resolvedTab.sessionId, requestedRemote);
        if (seq !== compareSeq.current) return;
        resolvedRemote = remoteSnap.path;
        diff = computeDirSyncPlan(localSnap.entries, remoteSnap.entries);
      }

      setRemoteDir(resolvedRemote);
      setTruncated(planTruncated);
      setRows(diff);
      setChecked(defaultCheckedForMode(diff, syncMode));
      setComparedTarget({
        tabId: targetTabId,
        localDir: localSnap.path,
        remoteDir: resolvedRemote,
        excludes: currentExcludes,
      });
    } catch (e) {
      if (seq !== compareSeq.current) return;
      setError(String(e));
    } finally {
      if (seq === compareSeq.current) setBusy(false);
    }
  }

  const plannedActions = useMemo(() => {
    const uploads: SyncDiffRow[] = [];
    const downloads: SyncDiffRow[] = [];
    for (const row of rows) {
      if (!checked.includes(row.name)) continue;
      const dir = decideDirection(row, syncMode);
      if (dir === "upload") uploads.push(row);
      else if (dir === "download") downloads.push(row);
    }
    return { uploads, downloads };
  }, [rows, checked, syncMode]);

  async function executeSync() {
    if (!activeTab || !checked.length || busy) return;
    if (
      !comparedTarget ||
      comparedTarget.tabId !== activeTab.id ||
      comparedTarget.localDir !== localDir ||
      comparedTarget.remoteDir !== remoteDir.trim()
    ) {
      invalidatePreview(tr(en, "sftp.targetPathsDoNotMatch"));
      pushToast("error", tr(en, "sftp.targetPathsChangedSincePreview"));
      return;
    }
    const { uploads, downloads } = plannedActions;
    if (!uploads.length && !downloads.length) {
      pushToast("error", tr(en, "sftp.noSyncableFilesSelected"));
      return;
    }
    const targetLocal = comparedTarget.localDir;
    const targetRemote = comparedTarget.remoteDir;
    setBusy(true);
    setSyncing(true);
    setError("");
    try {
      if (uploads.length > 0) {
        const groups = new Map<string, string[]>();
        for (const row of uploads) {
          const normalized = row.name.replace(/\\/g, "/").replace(/^\/+/, "");
          const slashIdx = normalized.lastIndexOf("/");
          const remoteSubdir =
            slashIdx > 0 ? joinRemote(targetRemote, normalized.slice(0, slashIdx)) : targetRemote;
          const localFull = joinLocal(targetLocal, normalized);
          groups.set(remoteSubdir, [...(groups.get(remoteSubdir) ?? []), localFull]);
        }
        for (const [remoteDest, localPaths] of groups.entries()) {
          await ipc.sftpTransfer(
            activeTab.sessionId,
            remoteDest,
            null,
            "upload",
            () => {},
            false,
            localPaths,
            null,
            "replace",
          );
        }
      }
      if (downloads.length > 0) {
        for (const row of downloads) {
          const remoteFull = joinRemote(targetRemote, row.name);
          const localFull = joinLocal(targetLocal, row.name);
          await ipc.sftpSyncDownloadFile(activeTab.sessionId, remoteFull, localFull);
        }
      }
      const parts: string[] = [];
      if (uploads.length > 0) parts.push(tr(en, "sftp.uploaded", { count: uploads.length }));
      if (downloads.length > 0) parts.push(tr(en, "sftp.downloaded", { count: downloads.length }));
      pushToast("success", en ? `Sync complete: ${parts.join(", ")}` : `同步完成：已${parts.join("，")}`);
      await runCompare(targetLocal, true);
    } catch (e) {
      setError(String(e));
    } finally {
      setSyncing(false);
      setBusy(false);
    }
  }

  const visible = useMemo(
    () => (filter === "all" ? rows : rows.filter((r) => r.status === filter)),
    [rows, filter],
  );

  const toggle = (name: string) =>
    setChecked((cur) => (cur.includes(name) ? cur.filter((x) => x !== name) : [...cur, name]));

  const sameCount = useMemo(() => rows.filter((r) => r.status === "same").length, [rows]);
  const actionCount = plannedActions.uploads.length + plannedActions.downloads.length;
  const actionLabel =
    syncMode === "upload"
      ? tr(en, "sftp.uploadSelected", { actionCount })
      : syncMode === "download"
        ? tr(en, "sftp.downloadSelected", { actionCount })
        : tr(en, "sftp.runBidirectionalSync", { actionCount });

  const statusLabel = (st: SyncStatus) => (en ? STATUS_META[st].en : STATUS_META[st].zh);
  const canCompare = Boolean(activeTab || (selectedOfflineHost && onConnectHost));
  const hasPreview = rows.length > 0 && targetMatchesPreview;
  const isConnectingSelected = selectedOfflineHost
    ? connectingHostIds.includes(selectedOfflineHost.id)
    : false;

  return (
    <div className="files-canvas flex min-h-0 flex-1 flex-col gap-3 overflow-hidden p-3 text-xs">
      {/* Top Full-Width Endpoint & Filter Workbench Strip */}
      <section
        aria-label={tr(en, "sftp.localAndRemoteDirectoryDiff")}
        className="files-pane-card shrink-0 space-y-3 px-4 py-3.5"
      >
        <div className="grid gap-2.5 lg:grid-cols-[minmax(180px,1fr)_minmax(175px,0.9fr)_minmax(180px,1.1fr)_auto]">
          <label className="block min-w-0">
            <span className="text-[11px] font-medium text-weak">{tr(en, "sftp.targetSshHost")}</span>
            {targetOptions.length > 0 ? (
              <Select
                aria-label={tr(en, "sftp.targetSshHost2")}
                className="mt-1 w-full text-xs"
                value={selectedTarget}
                disabled={busy}
                onValueChange={setSelectedTarget}
                options={targetOptions}
              />
            ) : (
              <div className="mt-1 flex h-[32px] items-center rounded-lg border border-white/[0.08] bg-white/[0.03] px-2.5 text-[11px] text-weak">
                {t("tunnelUi.noHostsHint")}
              </div>
            )}
          </label>

          <label className="block min-w-0">
            <span className="text-[11px] font-medium text-weak">{tr(en, "sftp.syncMode")}</span>
            <Select
              aria-label={tr(en, "sftp.syncMode")}
              className="mt-1 w-full text-xs"
              value={syncMode}
              disabled={busy}
              onValueChange={(v) => handleModeChange(v as SyncMode)}
              options={[
                { value: "upload", label: tr(en, "sftp.localRemoteUpload") },
                { value: "download", label: tr(en, "sftp.remoteLocalDownload") },
                { value: "bidirectional", label: tr(en, "sftp.bidirectionalIncremental") },
              ]}
            />
          </label>

          <label className="block min-w-0">
            <span className="text-[11px] font-medium text-weak">{tr(en, "sftp.remoteDirectory2")}</span>
            <input
              aria-label={tr(en, "sftp.syncRemoteDirectory")}
              value={remoteDir}
              disabled={busy}
              onChange={(e) => handleRemoteDirChange(e.target.value)}
              placeholder="/var/www/app"
              className="conch-input-glass mt-1 h-[32px] w-full rounded-lg px-2.5 font-mono text-xs text-neutral-100 placeholder:text-weak disabled:opacity-50"
            />
          </label>

          <div className="flex items-end gap-2">
            <button
              type="button"
              disabled={busy || !canCompare}
              onClick={() => void runCompare(null)}
              className={`ui-btn h-[32px] whitespace-nowrap ${localDir ? "ui-btn-secondary" : "ui-btn-primary"}`}
            >
              {busy || isConnectingSelected ? (
                <Loader2 size={13} className="animate-spin" aria-hidden="true" />
              ) : (
                <FolderOpen size={13} aria-hidden="true" />
              )}
              {localDir ? tr(en, "sftp.changeLocalFolder") : tr(en, "sftp.pickLocalFolderCompare")}
            </button>
            {localDir && (
              <button
                type="button"
                disabled={busy || !canCompare}
                title={tr(en, "sftp.reCompare")}
                aria-label={tr(en, "sftp.reCompare")}
                onClick={() => void runCompare(localDir)}
                className="ui-btn ui-btn-primary h-[32px] w-[32px] shrink-0 px-0"
              >
                <RefreshCw size={13} className={busy ? "animate-spin" : ""} aria-hidden="true" />
              </button>
            )}
          </div>
        </div>

        <div className="flex flex-wrap items-center gap-2 border-t border-white/[0.06] pt-2.5">
          <div className="relative flex min-w-[200px] flex-1 items-center">
            <Filter
              size={11}
              aria-hidden="true"
              className="pointer-events-none absolute left-2.5 text-weak"
            />
            <input
              aria-label={tr(en, "sftp.excludeRules")}
              value={excludesText}
              disabled={busy}
              onChange={(e) => setExcludesText(e.target.value)}
              placeholder=".git,node_modules,dist,.DS_Store,*.log"
              className="conch-input-glass h-[28px] w-full rounded-lg pr-2.5 pl-7 font-mono text-[11px] text-neutral-200 placeholder:text-weak disabled:opacity-50"
            />
          </div>
          <div className="flex flex-wrap items-center gap-1">
            {EXCLUDE_PRESETS.map((preset) => {
              const enabled = activeExcludes.includes(preset);
              return (
                <button
                  key={preset}
                  type="button"
                  disabled={busy}
                  aria-pressed={enabled}
                  onClick={() => toggleExcludePreset(preset)}
                  className={`inline-flex h-[24px] items-center gap-1 rounded-md border px-2 font-mono text-[10.5px] transition-colors disabled:opacity-40 ${
                    enabled
                      ? "border-accent/40 bg-accent/12 text-blue-200"
                      : "border-white/[0.075] bg-white/[0.03] text-weak hover:border-white/[0.16] hover:text-neutral-200"
                  }`}
                >
                  {enabled ? <Check size={9} aria-hidden="true" /> : <Plus size={9} aria-hidden="true" />}
                  {preset}
                </button>
              );
            })}
          </div>
        </div>

        {localDir && (
          <div className="flex flex-wrap items-center gap-2 border-t border-white/[0.06] pt-2.5 font-mono text-[11px]">
            <div className="flex min-w-0 flex-1 items-center gap-2">
              <span className="shrink-0 rounded-md border border-white/[0.1] bg-white/[0.05] px-1.5 py-0.5 font-sans text-[10px] font-medium text-neutral-200">
                {tr(en, "sftp.local")}
              </span>
              <span className="truncate text-neutral-200 select-text" title={localDir}>
                {localDir}
              </span>
            </div>
            <span
              aria-hidden="true"
              className="flex h-5 w-5 shrink-0 items-center justify-center rounded-full border border-white/[0.1] bg-white/[0.05] text-accent"
            >
              {syncMode === "upload" ? (
                <ArrowRight size={11} />
              ) : syncMode === "download" ? (
                <ArrowLeft size={11} />
              ) : (
                <ArrowLeftRight size={11} />
              )}
            </span>
            <div className="flex min-w-0 flex-1 items-center gap-2">
              <span className="shrink-0 rounded-md border border-white/[0.1] bg-white/[0.05] px-1.5 py-0.5 font-sans text-[10px] font-medium text-neutral-300">
                {tr(en, "sftp.remote")}
              </span>
              <span className="truncate text-neutral-200 select-text" title={remoteDir}>
                {remoteDir}
              </span>
            </div>
          </div>
        )}

        {staleNotice && (
          <p role="status" className="rounded-lg border border-warn/35 bg-warn/10 px-3 py-2 text-warn">
            {staleNotice}
          </p>
        )}
        {error && (
          <p role="alert" className="rounded-lg border border-danger/35 bg-danger/10 px-3 py-2 text-danger">
            {error}
          </p>
        )}
      </section>

      {/* Main Full-Height Diff Table Workspace */}
      <section
        aria-label={tr(en, "sftp.directoryDiffResults")}
        className="files-pane-card flex min-h-0 flex-1 flex-col"
      >
        <div className="flex h-10 shrink-0 flex-wrap items-center justify-between gap-2 border-b border-white/[0.07] px-4">
          <div className="ui-segmented">
            {(["all", "local_only", "changed", "remote_only", "same"] as const).map((st) => (
              <button
                key={st}
                type="button"
                aria-pressed={filter === st}
                onClick={() => setFilter(st)}
                className="ui-segmented-item tabular-nums"
              >
                {st === "all"
                  ? tr(en, "sftp.all", { count: hasPreview ? rows.length : 0 })
                  : `${statusLabel(st)} (${hasPreview ? rows.filter((r) => r.status === st).length : 0})`}
              </button>
            ))}
          </div>

          <div className="flex items-center gap-1.5">
            <button
              type="button"
              disabled={busy || !hasPreview}
              onClick={() => setChecked(defaultCheckedForMode(rows, syncMode))}
              className="ui-btn ui-btn-secondary ui-btn-sm"
            >
              {tr(en, "sftp.selectAllDiffs")}
            </button>
            <button
              type="button"
              disabled={busy || !hasPreview || checked.length === 0}
              onClick={() => setChecked([])}
              className="ui-btn ui-btn-ghost ui-btn-sm"
            >
              {tr(en, "sftp.clearSelection2")}
            </button>
          </div>
        </div>

        {hasPreview ? (
          <div className="min-h-0 flex-1 overflow-auto">
            <table className="w-full text-left font-mono text-[11px]">
              <thead className="sticky top-0 z-10 border-b border-white/[0.07] bg-[#19191d] font-sans text-weak">
                <tr>
                  <th className="w-10 px-4 py-2.5" />
                  <th className="px-3 py-2.5 font-medium">{tr(en, "sftp.relativePath")}</th>
                  <th className="w-24 px-3 py-2.5 font-medium">{tr(en, "sftp.status")}</th>
                  <th className="w-24 px-3 py-2.5 font-medium">{tr(en, "sftp.action")}</th>
                  <th className="w-28 px-3 py-2.5 text-right font-medium">{tr(en, "sftp.localSize")}</th>
                  <th className="w-28 px-4 py-2.5 text-right font-medium">{tr(en, "sftp.remoteSize")}</th>
                </tr>
              </thead>
              <tbody className="divide-y divide-white/[0.05]">
                {visible.map((row) => {
                  const dir = decideDirection(row, syncMode);
                  const selectable = dir !== null;
                  const isChecked = selectable && checked.includes(row.name);
                  return (
                    <tr
                      key={row.name}
                      className={`transition-colors ${isChecked ? "bg-accent/[0.09]" : "hover:bg-white/[0.03]"}`}
                    >
                      <td className="px-4 py-2">
                        <input
                          type="checkbox"
                          disabled={!selectable || busy}
                          checked={isChecked}
                          onChange={() => toggle(row.name)}
                          aria-label={tr(en, "sftp.select2", { name: row.name })}
                        />
                      </td>
                      <td className="px-3 py-2 text-neutral-100">{row.name}</td>
                      <td className="px-3 py-2 font-sans">
                        <span
                          className={`inline-flex items-center rounded-md border px-2 py-0.5 text-[10px] font-medium ${STATUS_META[row.status].cls}`}
                        >
                          {statusLabel(row.status)}
                        </span>
                      </td>
                      <td className="px-3 py-2 font-sans text-[10.5px]">
                        {dir === "upload" ? (
                          <span className="font-medium text-blue-300">{tr(en, "sftp.upload2")}</span>
                        ) : dir === "download" ? (
                          <span className="font-medium text-neutral-200">{tr(en, "sftp.download3")}</span>
                        ) : (
                          <span className="text-weak">—</span>
                        )}
                      </td>
                      <td className="px-3 py-2 text-right tabular-nums text-weak">
                        {formatBytes(row.localSize)}
                      </td>
                      <td className="px-4 py-2 text-right tabular-nums text-weak">
                        {formatBytes(row.remoteSize)}
                      </td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          </div>
        ) : (
          <div className="flex min-h-0 flex-1 flex-col items-center justify-center px-6 py-8 text-center">
            <div className="flex h-11 w-11 items-center justify-center rounded-xl border border-white/[0.08] bg-white/[0.03] text-weak">
              <ArrowLeftRight size={20} aria-hidden="true" />
            </div>
            <p className="mt-3.5 text-[13.5px] font-medium text-neutral-100">
              {t("syncUi.workspaceEmptyTitle")}
            </p>

            {sshTabs.length === 0 && hosts.length > 0 && onConnectHost && (
              <div className="mt-6 w-full max-w-2xl">
                <p className="mb-2.5 text-[11px] font-medium text-weak">{t("syncUi.quickPickHost")}</p>
                <div className="grid gap-2 sm:grid-cols-2 md:grid-cols-3">
                  {hosts.slice(0, 6).map((h) => {
                    const env = getHostEnv(h.id);
                    const isConnecting = connectingHostIds.includes(h.id);
                    return (
                      <button
                        key={h.id}
                        type="button"
                        disabled={busy || isConnecting}
                        onClick={() => {
                          setSelectedTarget(`host:${h.id}`);
                          void onConnectHost(h).then((openedId) => {
                            if (openedId) setSelectedTarget(`tab:${openedId}`);
                          });
                        }}
                        className="relative flex items-center gap-2.5 overflow-hidden rounded-xl border border-white/[0.075] bg-white/[0.025] py-2.5 pr-3 pl-3.5 text-left transition-colors hover:border-accent/45 hover:bg-accent/[0.07] disabled:opacity-50"
                      >
                        {env && (
                          <span aria-hidden="true" className={`hm-card-bar ${ENV_BAR_CLASS[env] ?? ""}`} />
                        )}
                        {isConnecting ? (
                          <Loader2
                            size={13}
                            className="shrink-0 animate-spin text-accent"
                            aria-hidden="true"
                          />
                        ) : (
                          <Server size={13} className="shrink-0 text-weak" aria-hidden="true" />
                        )}
                        <span className="min-w-0 flex-1">
                          <span className="block truncate text-[12px] font-medium text-neutral-100">
                            {h.alias || h.host}
                          </span>
                          <span className="block truncate font-mono text-[10px] text-weak">
                            {isConnecting ? t("syncUi.connectingHost") : `${h.username}@${h.host}`}
                          </span>
                        </span>
                      </button>
                    );
                  })}
                </div>
              </div>
            )}
          </div>
        )}
      </section>

      {/* Bottom Sticky Execution Tray (matches Dual-Pane Files) */}
      <div className="files-transfer-tray flex h-11 shrink-0 items-center justify-between gap-3 px-4 text-xs">
        {hasPreview ? (
          <>
            <div
              role="status"
              aria-label={tr(en, "sftp.dryRunSyncPlanSummary")}
              className="flex min-w-0 flex-wrap items-center gap-2 text-[11px]"
            >
              <span className="font-medium text-neutral-200">{tr(en, "sftp.dryRunPlan")}</span>
              <span className="rounded-md border border-accent/35 bg-accent/12 px-2 py-0.5 font-mono tabular-nums text-blue-200">
                {tr(en, "sftp.upload", { count: plannedActions.uploads.length })}
              </span>
              <span className="rounded-md border border-white/[0.1] bg-white/[0.05] px-2 py-0.5 font-mono tabular-nums text-neutral-200">
                {tr(en, "sftp.download2", { count: plannedActions.downloads.length })}
              </span>
              <span className="rounded-md border border-white/[0.08] bg-white/[0.03] px-2 py-0.5 font-mono tabular-nums text-weak">
                {tr(en, "sftp.same", { sameCount })}
              </span>
              {truncated && (
                <span className="rounded-md border border-warn/30 bg-warn/12 px-2 py-0.5 text-[10px] text-warn">
                  {tr(en, "sftp.truncatedRecursionLimitReached")}
                </span>
              )}
            </div>
            <button
              type="button"
              disabled={busy || !actionCount || !targetMatchesPreview}
              onClick={() => void executeSync()}
              className="ui-btn ui-btn-primary ui-btn-sm shrink-0"
            >
              {syncing ? (
                <Loader2 size={12} className="animate-spin" aria-hidden="true" />
              ) : syncMode === "download" ? (
                <Download size={12} aria-hidden="true" />
              ) : (
                <Upload size={12} aria-hidden="true" />
              )}
              {actionLabel}
            </button>
          </>
        ) : null}
      </div>
    </div>
  );
}
