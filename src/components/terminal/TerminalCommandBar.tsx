import { useEffect, useMemo, useState } from "react";
import {
  AlertCircle,
  BookmarkPlus,
  Bot,
  CheckCircle2,
  ChevronDown,
  ChevronRight,
  ChevronsDownUp,
  ChevronsUpDown,
  Copy,
  Download,
  Layers,
  Loader2,
  Play,
  Search,
  Terminal,
  X,
} from "lucide-react";
import { outputExcerpt } from "../../lib/outputExcerpt";
import { askAi } from "../../lib/agent/askAi";
import {
  classifyErrorLine,
  formatDuration,
  isErrorBlock,
  type CommandBlock,
  type CommandBlockTracker,
} from "../../lib/commandBlocks";
import { exportTextFileWithFallback } from "../../lib/exportTextFile";
import { useI18nStore, tr } from "../../lib/i18n";
import { ipc } from "../../lib/ipc";
import { defaultLogFilename, formatCommandBlocksLog } from "../../lib/terminalSessionLog";
import { validSnippet, type Snippet } from "../../lib/terminalTools";
import { useSessionStore } from "../../stores/sessions";
import { useToastStore } from "../../stores/toast";
import "../../styles/terminal-m5.css";

interface Props {
  sessionId: string;
  title?: string;
  tracker: CommandBlockTracker;
  connected?: boolean;
  onRunCommand?: (cmd: string, execute: boolean) => void;
}

function buildAskAiPayload(block: CommandBlock, en: boolean) {
  const duration = formatDuration(block.durationMs);
  const metaParts: string[] = [];
  if (block.exitCode !== undefined) {
    metaParts.push(en ? `exit code ${block.exitCode}` : `退出码 ${block.exitCode}`);
  } else if (block.status === "error") {
    metaParts.push(tr(en, "v27.terminal.errorOutputDetected"));
  }
  if (block.cwd) metaParts.push(en ? `cwd ${block.cwd}` : `目录 ${block.cwd}`);
  if (duration) metaParts.push(en ? `duration ${duration}` : `耗时 ${duration}`);

  const metaSuffix = metaParts.length
    ? en
      ? ` (${metaParts.join(", ")})`
      : `（${metaParts.join("，")}）`
    : "";
  const prompt = en
    ? `Analyze the execution result of \`${block.command}\`${metaSuffix}, identify the root cause of any errors, and suggest fixes.`
    : `分析命令 \`${block.command}\`${metaSuffix}的执行结果，定位报错根因并给出处理建议。`;

  const headerLines = [
    `Command: ${block.command}`,
    ...(block.cwd ? [`CWD: ${block.cwd}`] : []),
    ...(block.exitCode !== undefined ? [`Exit Code: ${block.exitCode}`] : []),
    ...(duration ? [`Duration: ${duration}`] : []),
    `Status: ${block.status}`,
    "--- Output ---",
  ];
  const selection = outputExcerpt(`${headerLines.join("\n")}\n${block.output}`, 7500);
  return { prompt, selection };
}

function buildSnippetName(command: string): string {
  const trimmed = command.trim();
  return trimmed.length > 48 ? `${trimmed.slice(0, 47)}…` : trimmed;
}

export function TerminalCommandBar({ sessionId, title, tracker, connected = true, onRunCommand }: Props) {
  const en = useI18nStore((s) => s.locale === "en");
  const [blocks, setBlocks] = useState<CommandBlock[]>(() => tracker.list());
  const [drawerOpen, setDrawerOpen] = useState(false);
  const [collapsed, setCollapsed] = useState<Record<string, boolean>>({});
  const [errorsOnly, setErrorsOnly] = useState(false);
  const [query, setQuery] = useState("");
  const [savingSnippetId, setSavingSnippetId] = useState<string | null>(null);
  const [exporting, setExporting] = useState(false);
  const pushToast = useToastStore((s) => s.push);

  useEffect(() => {
    const sync = () => {
      const next = tracker.list();
      setBlocks((prev) => {
        if (!drawerOpen) {
          const prevErr = prev.filter(isErrorBlock).length;
          const nextErr = next.filter(isErrorBlock).length;
          if (
            prev.length === next.length &&
            prev[0]?.id === next[0]?.id &&
            prev[0]?.status === next[0]?.status &&
            prev[0]?.exitCode === next[0]?.exitCode &&
            prevErr === nextErr
          ) {
            return prev;
          }
        }
        return [...next];
      });
    };
    sync();
    return tracker.subscribe(sync);
  }, [tracker, drawerOpen]);

  const errorCount = useMemo(() => blocks.filter(isErrorBlock).length, [blocks]);

  const filteredBlocks = useMemo(() => {
    const q = query.trim().toLowerCase();
    return blocks.filter((b) => {
      if (errorsOnly && !isErrorBlock(b)) return false;
      if (!q) return true;
      return (
        b.command.toLowerCase().includes(q) ||
        b.output.toLowerCase().includes(q) ||
        (b.cwd?.toLowerCase().includes(q) ?? false)
      );
    });
  }, [blocks, errorsOnly, query]);

  const allCollapsed = useMemo(
    () => filteredBlocks.length > 0 && filteredBlocks.every((b) => !!collapsed[b.id]),
    [filteredBlocks, collapsed],
  );

  if (!drawerOpen && blocks.length === 0) return null;

  const toggleAllCollapsed = () => {
    const nextValue = !allCollapsed;
    setCollapsed((prev) => {
      const updated = { ...prev };
      for (const b of filteredBlocks) updated[b.id] = nextValue;
      return updated;
    });
  };

  const copyText = (text: string, label: string) => {
    if (!navigator.clipboard?.writeText) return;
    void navigator.clipboard.writeText(text).then(
      () => pushToast("success", label),
      () => pushToast("error", tr(en, "v27.terminal.failedToCopyToClipboard")),
    );
  };

  const handleSaveSnippet = async (block: CommandBlock) => {
    if (savingSnippetId) return;
    const command = block.command.trim().slice(0, 4096);
    const item: Snippet = {
      id: crypto.randomUUID(),
      name: buildSnippetName(command),
      command,
    };
    if (!validSnippet(item)) {
      pushToast("error", tr(en, "v27.terminal.cannotSaveSnippetCommandIs"));
      return;
    }

    setSavingSnippetId(block.id);
    try {
      const raw = await ipc.settingsGet("terminal.snippets");
      let existing: Snippet[] = [];
      if (raw) {
        try {
          const parsed = JSON.parse(raw);
          if (Array.isArray(parsed)) existing = parsed.filter(validSnippet);
        } catch {
          existing = [];
        }
      }
      const next = [item, ...existing.filter((s) => s.command !== item.command)].slice(0, 100);
      await ipc.snippetsSave(next);
      window.dispatchEvent(new Event("conch-snippets-changed"));
      pushToast("success", en ? `Saved snippet: ${item.name}` : `已存为命令模板：${item.name}`);
    } catch (e) {
      const msg = e instanceof Error ? e.message : String(e);
      pushToast("error", en ? `Failed to save snippet: ${msg}` : `保存命令模板失败：${msg}`);
    } finally {
      setSavingSnippetId(null);
    }
  };

  const handleExportLog = async () => {
    if (exporting || blocks.length === 0) return;
    setExporting(true);
    try {
      const now = new Date();
      const resolvedTitle =
        title?.trim() ||
        useSessionStore
          .getState()
          .tabs.find((t) => t.sessionId === sessionId)
          ?.title?.trim() ||
        sessionId;
      const content = formatCommandBlocksLog(blocks, { title: resolvedTitle, exportedAt: now });
      const filename = defaultLogFilename(resolvedTitle, now);
      const res = await exportTextFileWithFallback(filename, content, "text/plain;charset=utf-8");
      if (res.status === "saved") {
        pushToast("success", en ? `Session log saved to ${res.path}` : `会话日志已保存至 ${res.path}`);
      } else if (res.status === "cancelled") {
        return;
      } else if (res.downloaded || res.copied) {
        pushToast(
          "success",
          res.copied
            ? tr(en, "v27.terminal.redactedSessionLogExportedCopied")
            : tr(en, "v27.terminal.redactedSessionLogDownloadStarted"),
        );
      } else {
        pushToast("error", tr(en, "v27.terminal.failedToExportSessionLog"));
      }
    } catch (e) {
      const msg = e instanceof Error ? e.message : String(e);
      pushToast("error", en ? `Failed to export session log: ${msg}` : `导出会话日志失败：${msg}`);
    } finally {
      setExporting(false);
    }
  };

  const countSummary =
    filteredBlocks.length === blocks.length
      ? `${blocks.length}`
      : `${filteredBlocks.length}/${blocks.length}`;

  return (
    <div
      className={
        drawerOpen
          ? "shrink-0 border-t border-edge bg-panel text-xs"
          : "pointer-events-none relative z-20 h-0 shrink-0 text-xs"
      }
    >
      {drawerOpen && (
        <div
          className="max-h-72 overflow-y-auto border-b border-edge bg-bg/95 p-2 space-y-1.5"
          aria-label={tr(en, "v27.terminal.terminalCommandBlocks")}
        >
          <div className="flex flex-wrap items-center justify-between gap-2 px-1 text-[11px] text-weak">
            <div className="flex items-center gap-2">
              <span className="font-medium text-neutral-300">
                {en ? `Recent Command Blocks (${countSummary})` : `最近命令块（${countSummary}）`}
              </span>
              {!connected && (
                <span className="rounded border border-warn/35 bg-warn/10 px-1.5 py-0.5 text-[10px] text-warn">
                  {tr(en, "v27.terminal.disconnectedReadOnly")}
                </span>
              )}
            </div>
            <div className="flex flex-wrap items-center gap-1.5">
              <div className="relative flex items-center">
                <Search
                  size={11}
                  aria-hidden="true"
                  className="pointer-events-none absolute left-2 text-weak"
                />
                <input
                  type="search"
                  aria-label={tr(en, "v27.terminal.searchCommandBlocks")}
                  placeholder={tr(en, "v27.terminal.searchCommandsOrOutput")}
                  value={query}
                  onChange={(e) => setQuery(e.currentTarget.value)}
                  className="h-6 w-36 rounded border border-edge bg-panel pl-6 pr-2 text-[11px] text-neutral-100 placeholder:text-weak sm:w-44"
                />
              </div>
              <button
                type="button"
                aria-pressed={errorsOnly}
                className={`rounded border px-1.5 py-0.5 text-[11px] transition-colors ${
                  errorsOnly
                    ? "border-danger/50 bg-danger/15 text-danger"
                    : "border-edge bg-panel text-weak hover:text-neutral-200"
                }`}
                onClick={() => setErrorsOnly((v) => !v)}
              >
                {tr(en, "v27.terminal.errorsOnly")}
                {errorCount > 0 ? ` (${errorCount})` : ""}
              </button>
              {filteredBlocks.length > 0 && (
                <button
                  type="button"
                  className="inline-flex items-center gap-1 rounded border border-edge bg-panel px-1.5 py-0.5 text-[11px] text-weak transition-colors hover:text-neutral-200"
                  onClick={toggleAllCollapsed}
                >
                  {allCollapsed ? (
                    <ChevronsUpDown size={11} aria-hidden="true" />
                  ) : (
                    <ChevronsDownUp size={11} aria-hidden="true" />
                  )}
                  {allCollapsed ? tr(en, "v27.terminal.expandAll") : tr(en, "v27.terminal.collapseAll")}
                </button>
              )}
              {blocks.length > 0 && (
                <button
                  type="button"
                  disabled={exporting}
                  title={tr(en, "v27.terminal.exportCapturedCommandBlocksAs")}
                  className="inline-flex items-center gap-1 rounded border border-edge bg-panel px-1.5 py-0.5 text-[11px] text-neutral-300 transition-colors hover:bg-raised hover:text-white disabled:opacity-45"
                  onClick={() => void handleExportLog()}
                >
                  <Download size={11} aria-hidden="true" />
                  {tr(en, "v27.terminal.exportLog")}
                </button>
              )}
              {blocks.length > 0 && (
                <button type="button" className="px-1 hover:text-white" onClick={() => tracker.clear()}>
                  {tr(en, "v27.terminal.clear")}
                </button>
              )}
              <button
                type="button"
                aria-label={tr(en, "v27.terminal.collapseCommandBlocks")}
                className="p-0.5 hover:text-white"
                onClick={() => setDrawerOpen(false)}
              >
                <X size={13} />
              </button>
            </div>
          </div>

          {filteredBlocks.length === 0 ? (
            <p className="px-2 py-3 text-center text-weak">
              {blocks.length === 0
                ? tr(en, "v27.terminal.noCommandBlocksCapturedYet")
                : tr(en, "v27.terminal.noMatchingCommandBlocks")}
            </p>
          ) : (
            filteredBlocks.map((b) => {
              const isCollapsed = !!collapsed[b.id];
              const duration = formatDuration(b.durationMs);
              const hasErr = isErrorBlock(b);
              const outputLines = b.output ? b.output.split("\n") : [];
              const hasOutput = b.output.trim().length > 0;
              return (
                <div
                  key={b.id}
                  data-command-block={b.id}
                  data-block-status={b.status}
                  className={`rounded-lg border bg-panel ${hasErr ? "border-danger/40" : "border-edge"}`}
                >
                  <div className="flex flex-wrap items-center gap-1.5 px-2 py-1.5">
                    <button
                      type="button"
                      className="text-weak hover:text-white"
                      aria-label={
                        isCollapsed
                          ? tr(en, "v27.terminal.expandOutput")
                          : tr(en, "v27.terminal.collapseOutput")
                      }
                      onClick={() => setCollapsed((c) => ({ ...c, [b.id]: !c[b.id] }))}
                    >
                      {isCollapsed ? <ChevronRight size={13} /> : <ChevronDown size={13} />}
                    </button>

                    {b.status === "running" ? (
                      <span className="inline-flex shrink-0 items-center gap-1 rounded bg-warn/15 px-1.5 py-0.5 font-mono text-[10px] text-warn">
                        <Loader2 size={10} className="animate-spin" aria-hidden="true" />
                        {tr(en, "v27.terminal.running")}
                      </span>
                    ) : hasErr ? (
                      <span className="inline-flex shrink-0 items-center gap-1 rounded border border-danger/35 bg-danger/15 px-1.5 py-0.5 font-mono text-[10px] text-danger">
                        <AlertCircle size={10} aria-hidden="true" />
                        {b.exitCode !== undefined ? `exit ${b.exitCode}` : tr(en, "v27.terminal.error")}
                      </span>
                    ) : (
                      <span className="inline-flex shrink-0 items-center gap-1 rounded border border-ok/30 bg-ok/10 px-1.5 py-0.5 font-mono text-[10px] text-ok">
                        <CheckCircle2 size={10} aria-hidden="true" />
                        {b.exitCode !== undefined ? `exit ${b.exitCode}` : tr(en, "v27.terminal.done")}
                      </span>
                    )}

                    {duration && (
                      <span className="shrink-0 rounded bg-white/[0.05] px-1.5 py-0.5 font-mono text-[10px] text-weak">
                        {duration}
                      </span>
                    )}

                    {b.cwd && (
                      <span
                        className="hidden max-w-36 shrink-0 truncate rounded bg-white/[0.04] px-1.5 py-0.5 font-mono text-[10px] text-weak sm:inline-block"
                        title={b.cwd}
                      >
                        {b.cwd}
                      </span>
                    )}

                    <code className="min-w-0 flex-1 truncate font-mono text-neutral-100" title={b.command}>
                      $ {b.command}
                    </code>

                    <div className="flex shrink-0 items-center gap-0.5">
                      <button
                        type="button"
                        className="toolbar-button px-1.5 py-0.5 text-[11px]"
                        disabled={!hasOutput}
                        title={
                          hasOutput
                            ? tr(en, "v27.terminal.copyPureCommandOutputOnly")
                            : tr(en, "v27.terminal.noOutputForThisCommand")
                        }
                        onClick={() => copyText(b.output, tr(en, "v27.terminal.copiedOutput"))}
                      >
                        <Copy size={11} aria-hidden="true" />
                        {tr(en, "v27.terminal.copyOutput")}
                      </button>
                      <button
                        type="button"
                        className="toolbar-button px-1.5 py-0.5 text-[11px]"
                        title={tr(en, "v27.terminal.copyRawCommand")}
                        onClick={() => copyText(b.command, tr(en, "v27.terminal.copiedCommand"))}
                      >
                        <Terminal size={11} aria-hidden="true" />
                        {tr(en, "v27.terminal.copyCommand")}
                      </button>
                      <button
                        type="button"
                        className="toolbar-button px-1.5 py-0.5 text-[11px]"
                        disabled={savingSnippetId !== null}
                        title={tr(en, "v27.terminal.saveThisCommandToThe")}
                        onClick={() => void handleSaveSnippet(b)}
                      >
                        <BookmarkPlus size={11} aria-hidden="true" />
                        {tr(en, "v27.terminal.saveSnippet")}
                      </button>
                      <button
                        type="button"
                        className="toolbar-button px-1.5 py-0.5 text-[11px]"
                        disabled={!connected || !onRunCommand}
                        title={
                          connected && onRunCommand
                            ? tr(en, "v27.terminal.reRunThisCommandIn")
                            : tr(en, "v27.terminal.disconnectedReconnectToReRun")
                        }
                        onClick={() => onRunCommand?.(b.command, true)}
                      >
                        <Play size={11} aria-hidden="true" />
                        {tr(en, "v27.terminal.reRun")}
                      </button>
                      <button
                        type="button"
                        className="toolbar-button px-1.5 py-0.5 text-[11px] text-accent"
                        title={tr(en, "v27.terminal.askAiToAnalyzeThis")}
                        onClick={() => {
                          const { prompt, selection } = buildAskAiPayload(b, en);
                          askAi({ sessionId, prompt, selection });
                        }}
                      >
                        <Bot size={11} aria-hidden="true" />
                        {tr(en, "v27.terminal.askAi")}
                      </button>
                    </div>
                  </div>
                  {!isCollapsed && hasOutput && (
                    <pre className="cmd-block-pre max-h-40 overflow-auto border-t border-edge/60 bg-bg py-1.5 font-mono text-[11px] leading-4 text-weak select-text">
                      {outputLines.map((line, idx) => {
                        const severity = classifyErrorLine(line);
                        const cls =
                          severity === "error"
                            ? "cmd-block-line cmd-block-line-error"
                            : severity === "warn"
                              ? "cmd-block-line cmd-block-line-warn"
                              : "cmd-block-line";
                        return (
                          <span key={idx} className={cls} data-line-severity={severity ?? undefined}>
                            {line || " "}
                          </span>
                        );
                      })}
                      {b.truncated && (
                        <span className="block px-2 pt-1 text-[10px] text-warn">
                          {tr(en, "v27.terminal.outputTruncatedAt8000")}
                        </span>
                      )}
                    </pre>
                  )}
                </div>
              );
            })
          )}
        </div>
      )}

      <div
        className={
          drawerOpen
            ? "flex items-center gap-2 px-3 py-1.5 text-[11px] text-weak"
            : "pointer-events-auto absolute bottom-2 right-2.5 flex items-center gap-1.5 rounded-full border border-white/[0.08] bg-panel/95 px-1.5 py-0.5 text-[11px] text-weak opacity-90 shadow-md transition-opacity hover:opacity-100"
        }
      >
        <button
          type="button"
          className={`flex items-center gap-1.5 rounded-full px-2 py-0.5 transition-colors ${
            drawerOpen ? "bg-white/10 text-white" : "text-weak hover:bg-white/[0.06] hover:text-neutral-200"
          }`}
          onClick={() => setDrawerOpen((v) => !v)}
        >
          <Layers size={11} aria-hidden="true" />
          <span>{en ? `Blocks (${blocks.length})` : `命令块 (${blocks.length})`}</span>
          {errorCount > 0 && (
            <span
              data-command-bar-errors={errorCount}
              className="inline-flex items-center gap-0.5 rounded-full border border-danger/45 bg-danger/20 px-1.5 py-0.5 font-mono text-[10px] font-medium text-danger"
            >
              <AlertCircle size={9} aria-hidden="true" />
              {errorCount}
            </span>
          )}
        </button>
      </div>
    </div>
  );
}
