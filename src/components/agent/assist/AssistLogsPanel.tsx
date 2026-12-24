import { Bot, ChevronDown, ChevronRight, Loader2, Search } from "lucide-react";
import { useMemo, useState } from "react";
import { errMsg } from "../../../lib/error";
import { useI18n } from "../../../lib/i18n";
import type { ipc } from "../../../lib/ipc";
import type { RemoteAssistNodeCallResult, RemoteAssistNodeInfo } from "../../../lib/types";
import { Select } from "../../Select";

function escapeRegExp(s: string): string {
  return s.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
}

function renderHighlightedLine(line: string, regex: RegExp | null) {
  if (!regex) return line;
  const parts = line.split(regex);
  if (parts.length <= 1) return line;
  return parts.map((part, i) =>
    i % 2 === 1 ? (
      <mark key={i} className="rounded bg-warn/25 px-0.5 text-neutral-100">
        {part}
      </mark>
    ) : (
      <span key={i}>{part}</span>
    ),
  );
}

export function AssistLogsPanel({
  active,
  callNode,
  userApproved,
  onAskAi,
  selectedNode,
  logEligibleNodes,
  fanout,
}: {
  active: boolean;
  callNode: typeof ipc.remoteAssistCallNode;
  userApproved: boolean;
  onAskAi: (prompt: string) => void;
  selectedNode: RemoteAssistNodeInfo | null;
  logEligibleNodes: RemoteAssistNodeInfo[];
  fanout: typeof ipc.remoteAssistFanout;
}) {
  const { t } = useI18n();
  // Logs state
  const [logPath, setLogPath] = useState("");
  const [logMode, setLogMode] = useState<"tail" | "grep">("tail");
  const [logPattern, setLogPattern] = useState("");
  const [logIgnoreCase, setLogIgnoreCase] = useState(true);
  const [logLines, setLogLines] = useState("200");
  const [logLoading, setLogLoading] = useState(false);
  const [logError, setLogError] = useState<string | null>(null);
  const [logResults, setLogResults] = useState<RemoteAssistNodeCallResult[]>([]);
  const [collapsedLogPeers, setCollapsedLogPeers] = useState<Record<number, boolean>>({});

  // Cross-Node Logs runner
  const handleRunLogs = async (event: React.FormEvent) => {
    event.preventDefault();
    const cleanPath = logPath.trim();
    if (!cleanPath) {
      setLogError(t("assistWb.logs.pathRequired"));
      return;
    }
    if (logMode === "grep" && !logPattern.trim()) {
      setLogError(t("assistWb.logs.patternRequired"));
      return;
    }
    if (logEligibleNodes.length === 0) return;

    const limitNum = Number(logLines) || 200;
    const args: Record<string, unknown> =
      logMode === "tail"
        ? { path: cleanPath, mode: "tail", lines: limitNum }
        : {
            path: cleanPath,
            mode: "grep",
            pattern: logPattern.trim(),
            case_insensitive: logIgnoreCase,
            max_matches: Math.min(limitNum, 200),
          };

    setLogLoading(true);
    setLogError(null);
    try {
      if (selectedNode) {
        const single = await callNode(selectedNode.peerId, "probe_read_log", args, userApproved);
        setLogResults([single]);
      } else {
        const peerIds = logEligibleNodes.map((n) => n.peerId);
        const batch = await fanout(peerIds, "probe_read_log", args, userApproved);
        setLogResults(batch ?? []);
      }
    } catch (error) {
      setLogError(errMsg(error));
    } finally {
      setLogLoading(false);
    }
  };

  const allowedLogDirs = useMemo(() => {
    const set = new Set<string>();
    for (const n of logEligibleNodes) {
      for (const d of n.logDirs) set.add(d);
    }
    return [...set];
  }, [logEligibleNodes]);

  const logLineOptions = useMemo(
    () => [
      { value: "100", label: t("assistWb.logs.linesOption", { count: 100 }) },
      { value: "200", label: t("assistWb.logs.linesOption", { count: 200 }) },
      { value: "500", label: t("assistWb.logs.linesOption", { count: 500 }) },
    ],
    [t],
  );

  const logHighlightRegex = useMemo(() => {
    if (!logPattern.trim()) return null;
    try {
      return new RegExp(`(${escapeRegExp(logPattern)})`, logIgnoreCase ? "gi" : "g");
    } catch {
      return null;
    }
  }, [logPattern, logIgnoreCase]);

  if (!active) return null;
  return (
    <div className="flex min-h-0 flex-1 flex-col overflow-hidden">
      {logEligibleNodes.length === 0 ? (
        <div className="flex flex-1 items-center justify-center p-6">
          <p className="max-w-md rounded-lg border border-edge bg-panel px-4 py-5 text-center text-xs leading-5 text-weak">
            {t("assistWb.logs.empty")}
          </p>
        </div>
      ) : (
        <div className="flex min-h-0 flex-1 flex-col gap-3 overflow-hidden p-4">
          <form
            onSubmit={(e) => void handleRunLogs(e)}
            className="shrink-0 space-y-2.5 rounded-lg border border-edge bg-panel p-3.5"
          >
            <div className="flex flex-wrap items-center justify-between gap-2">
              <span className="rounded border border-edge bg-bg px-2 py-0.5 text-[11px] text-neutral-200">
                {selectedNode
                  ? t("assistWb.logs.scopeSingle", { label: selectedNode.label })
                  : t("assistWb.logs.scopeCluster", { count: logEligibleNodes.length })}
              </span>
              <div className="flex flex-wrap items-center gap-1.5">
                <span className="text-[10px] text-weak">{t("assistWb.logs.allowedDirs")}</span>
                {allowedLogDirs.map((dir) => (
                  <button
                    key={dir}
                    type="button"
                    onClick={() => setLogPath(dir.endsWith("/") ? dir : `${dir}/`)}
                    className="rounded border border-edge bg-bg px-1.5 py-0.5 font-mono text-[10px] text-neutral-300 transition-colors hover:border-neutral-500 hover:text-neutral-100"
                  >
                    {dir}
                  </button>
                ))}
              </div>
            </div>

            <div className="flex flex-wrap items-center gap-2">
              <input
                type="text"
                value={logPath}
                onChange={(e) => {
                  setLogPath(e.target.value);
                  setLogError(null);
                }}
                placeholder={t("assistWb.logs.pathPlaceholder")}
                className="min-w-[220px] flex-1 rounded-md border border-edge bg-bg px-2.5 py-1.5 font-mono text-xs text-neutral-100 placeholder:text-neutral-600 focus:border-neutral-400 focus:outline-none"
              />

              <div className="inline-flex rounded-md border border-edge bg-bg p-0.5">
                <button
                  type="button"
                  onClick={() => setLogMode("tail")}
                  className={`rounded px-2.5 py-1 text-[11px] ${
                    logMode === "tail"
                      ? "bg-raised font-medium text-neutral-100"
                      : "text-weak hover:text-neutral-200"
                  }`}
                >
                  {t("assistWb.logs.modeTail")}
                </button>
                <button
                  type="button"
                  onClick={() => setLogMode("grep")}
                  className={`rounded px-2.5 py-1 text-[11px] ${
                    logMode === "grep"
                      ? "bg-raised font-medium text-neutral-100"
                      : "text-weak hover:text-neutral-200"
                  }`}
                >
                  {t("assistWb.logs.modeGrep")}
                </button>
              </div>

              <div className="w-28">
                <Select
                  aria-label={t("assistWb.logs.linesAria")}
                  value={logLines}
                  options={logLineOptions}
                  onValueChange={setLogLines}
                  className="h-8 text-[11px]"
                />
              </div>
            </div>

            <div className="flex flex-wrap items-center justify-between gap-2">
              <div className="flex min-w-[220px] flex-1 flex-wrap items-center gap-2">
                {logMode === "grep" && (
                  <>
                    <input
                      type="text"
                      value={logPattern}
                      onChange={(e) => {
                        setLogPattern(e.target.value);
                        setLogError(null);
                      }}
                      placeholder={t("assistWb.logs.patternPlaceholder")}
                      className="min-w-[200px] flex-1 rounded-md border border-edge bg-bg px-2.5 py-1.5 font-mono text-xs text-neutral-100 placeholder:text-neutral-600 focus:border-neutral-400 focus:outline-none"
                    />
                    <label className="flex cursor-pointer items-center gap-1.5 text-[11px] text-neutral-300">
                      <input
                        type="checkbox"
                        checked={logIgnoreCase}
                        onChange={(e) => setLogIgnoreCase(e.target.checked)}
                        className="h-3.5 w-3.5 rounded border-edge bg-bg accent-neutral-200"
                      />
                      <span>{t("assistWb.logs.ignoreCase")}</span>
                    </label>
                  </>
                )}
              </div>

              <div className="flex items-center gap-2">
                <button
                  type="submit"
                  disabled={logLoading}
                  className="inline-flex items-center gap-1.5 rounded-md bg-neutral-100 px-3 py-1.5 text-xs font-medium text-bg transition-colors hover:bg-white disabled:opacity-40"
                >
                  {logLoading ? (
                    <Loader2 size={12} className="animate-spin" aria-hidden="true" />
                  ) : (
                    <Search size={12} aria-hidden="true" />
                  )}
                  <span>{t("assistWb.logs.execute")}</span>
                </button>
                {logResults.length > 0 && (
                  <button
                    type="button"
                    onClick={() => {
                      const snippet = logResults
                        .map((r) => `=== ${r.label} (${r.role}) ===\n${r.content.slice(0, 1500)}`)
                        .join("\n\n");
                      onAskAi(
                        t("assistWb.prompt.logs", {
                          path: logPath.trim(),
                          mode: logMode === "grep" ? `grep:${logPattern.trim()}` : "tail",
                          snippet,
                        }),
                      );
                    }}
                    className="inline-flex items-center gap-1.5 rounded-md border border-edge bg-bg px-2.5 py-1.5 text-xs text-neutral-200 transition-colors hover:bg-raised"
                  >
                    <Bot size={13} aria-hidden="true" />
                    <span>{t("assistWb.logs.askAi")}</span>
                  </button>
                )}
              </div>
            </div>
          </form>

          {logError && (
            <p
              role="alert"
              className="shrink-0 rounded-md border border-danger/35 bg-danger/10 px-3 py-2 text-xs text-danger"
            >
              {logError}
            </p>
          )}

          <div className="min-h-0 flex-1 space-y-2.5 overflow-y-auto">
            {logResults.map((res) => {
              const isCollapsed = !!collapsedLogPeers[res.peerId];
              const lines = res.content ? res.content.split(/\r?\n/).filter((l) => l.length > 0) : [];
              const ok = res.ok && !res.isError;
              return (
                <div
                  key={res.peerId}
                  data-testid={`log-node-block-${res.peerId}`}
                  className="rounded-lg border border-edge bg-panel"
                >
                  <button
                    type="button"
                    onClick={() =>
                      setCollapsedLogPeers((prev) => ({ ...prev, [res.peerId]: !prev[res.peerId] }))
                    }
                    className="flex w-full items-center justify-between gap-2 px-3 py-2 text-left hover:bg-raised/40"
                  >
                    <div className="flex items-center gap-2">
                      {isCollapsed ? (
                        <ChevronRight size={13} className="text-weak" aria-hidden="true" />
                      ) : (
                        <ChevronDown size={13} className="text-weak" aria-hidden="true" />
                      )}
                      <span
                        className={`h-1.5 w-1.5 rounded-full ${ok ? "bg-ok" : "bg-danger"}`}
                        aria-hidden="true"
                      />
                      <span className="font-mono text-xs font-medium text-neutral-100">
                        {res.label || res.hostname}
                      </span>
                      <span className="rounded border border-edge bg-bg px-1.5 py-0 font-mono text-[10px] text-weak">
                        {res.role || "node"}
                      </span>
                    </div>
                    <div className="flex items-center gap-2 font-mono text-[10px] text-weak">
                      <span>{t("assistWb.logs.matchCount", { count: lines.length })}</span>
                      <span>{res.durationMs}ms</span>
                    </div>
                  </button>
                  {!isCollapsed && (
                    <div className="max-h-72 overflow-auto border-t border-edge bg-bg px-3 py-2 font-mono text-[11px] leading-relaxed">
                      {!ok ? (
                        <p className="text-danger">{res.content}</p>
                      ) : lines.length === 0 ? (
                        <p className="text-weak">{t("assistWb.noData")}</p>
                      ) : (
                        lines.map((line, i) => (
                          <div key={i} className="whitespace-pre-wrap break-all text-neutral-200">
                            {logMode === "grep" ? renderHighlightedLine(line, logHighlightRegex) : line}
                          </div>
                        ))
                      )}
                    </div>
                  )}
                </div>
              );
            })}
          </div>
        </div>
      )}
    </div>
  );
}
