import { lazy, Suspense, useCallback, useEffect, useMemo, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import {
  Activity,
  Bot,
  Check,
  CheckCircle2,
  ChevronDown,
  Clock,
  Copy,
  ExternalLink,
  Play,
  Plus,
  RefreshCw,
  RotateCcw,
  ShieldAlert,
  Sparkles,
  Square,
  TerminalSquare,
  Trash2,
  X,
  XCircle,
} from "lucide-react";
import { useI18n } from "../../lib/i18n";
import { ipc } from "../../lib/ipc";
import {
  workspaceToolsIpc,
  type AiBackgroundJob,
  type AiToolSessionRecord,
  type AiToolsOverview,
  type AskAiTemplate,
  type DetectedAiTool,
  type RunBgAiResponse,
} from "../../lib/workspaceToolsIpc";
import { useToastStore } from "../../stores/toast";
const TerminalView = lazy(() =>
  import("../terminal/TerminalView").then((m) => ({ default: m.TerminalView })),
);

export interface ExternalAiClusterContext {
  context: string;
  profile?: string;
  label: string;
  namespace?: string;
}

export interface EmbeddedAskAiTerminalProps {
  ptySessionId: string;
  toolName: string;
  sessionId: string;
  cwd: string;
  clusterLabel?: string;
  onClose: () => void;
}

/**
 * Embedded Ask AI Terminal (`AskAiTerminal`): mounts a live interactive PTY running the
 * selected external coding agent directly inside Security Center, Overview, or the AI Hub,
 * preserving scrollback while switching sub-tabs.
 */
export function EmbeddedAskAiTerminal({
  ptySessionId,
  toolName,
  sessionId,
  cwd,
  clusterLabel,
  onClose,
}: EmbeddedAskAiTerminalProps) {
  const { t } = useI18n();
  useEffect(() => {
    return () => {
      void ipc.sessionClose(ptySessionId).catch(() => {});
    };
  }, [ptySessionId]);
  return (
    <div className="flex h-[360px] flex-col overflow-hidden rounded-xl border border-edge bg-bg">
      <div className="flex items-center justify-between gap-2 border-b border-edge bg-panel px-3 py-1.5 text-xs">
        <div className="flex min-w-0 items-center gap-2">
          <TerminalSquare size={13} className="shrink-0 text-accent" />
          <span className="truncate font-medium text-neutral-100">{toolName}</span>
          {clusterLabel && (
            <span className="rounded border border-edge bg-bg px-1.5 py-0.5 font-mono text-[10px] text-neutral-300">
              {clusterLabel}
            </span>
          )}
          <span className="truncate font-mono text-[10px] text-weak" title={cwd}>
            {sessionId}
          </span>
        </div>
        <button
          type="button"
          onClick={onClose}
          title={t("common.close")}
          aria-label={t("common.close")}
          className="rounded p-1 text-weak hover:bg-raised hover:text-neutral-100"
        >
          <X size={13} />
        </button>
      </div>
      <div className="min-h-0 flex-1">
        <Suspense fallback={<div className="h-full w-full bg-bg" />}>
          <TerminalView sessionId={ptySessionId} status="open" active workspaceVisible />
        </Suspense>
      </div>
    </div>
  );
}

interface Props {
  cluster?: ExternalAiClusterContext;
  compact?: boolean;
  popoverDirection?: "up" | "down";
  onOpenPtySession?: (result: {
    ptySessionId: string;
    title: string;
    sessionId: string;
    cwd: string;
  }) => void;
}

type HubTab = "launch" | "background" | "processes" | "custom";

export function ExternalAiToolsMenu({
  cluster,
  compact,
  popoverDirection = "down",
  onOpenPtySession,
}: Props) {
  const { t } = useI18n();
  const pushToast = useToastStore((s) => s.push);
  const [menuOpen, setMenuOpen] = useState(false);
  const [hubOpen, setHubOpen] = useState(false);
  const [hubTab, setHubTab] = useState<HubTab>("launch");
  const [overview, setOverview] = useState<AiToolsOverview | null>(null);
  const [templates, setTemplates] = useState<AskAiTemplate[]>([]);
  const [jobs, setJobs] = useState<AiBackgroundJob[]>([]);
  const [liveChunks, setLiveChunks] = useState<Record<string, string>>({});
  const [loading, setLoading] = useState(false);

  // Launch form state
  const [prompt, setPrompt] = useState("");
  const [launching, setLaunching] = useState(false);
  const [embeddedTerminal, setEmbeddedTerminal] = useState<{
    ptySessionId: string;
    toolName: string;
    sessionId: string;
    cwd: string;
  } | null>(null);

  // Background Ask AI state
  const [selectedTemplateId, setSelectedTemplateId] = useState("pod-crash-root-cause");
  const [bgVars, setBgVars] = useState<Record<string, string>>({});
  const [bgRunning, setBgRunning] = useState(false);
  const [approvalGate, setApprovalGate] = useState<{
    template: AskAiTemplate;
    renderedPrompt: string;
    dailyUsed: number;
    dailyLimit: number;
  } | null>(null);
  const [selectedJobId, setSelectedJobId] = useState<string | null>(null);

  // Custom CLI form state
  const [customId, setCustomId] = useState("");
  const [customName, setCustomName] = useState("");
  const [customBinary, setCustomBinary] = useState("");
  const [customHeadless, setCustomHeadless] = useState("-p {prompt}");
  const [customResume, setCustomResume] = useState("--continue");

  const menuRef = useRef<HTMLDivElement>(null);

  const refresh = useCallback(async () => {
    setLoading(true);
    try {
      const [ov, tpls, jobList] = await Promise.all([
        workspaceToolsIpc.aiToolsDetect(),
        workspaceToolsIpc.aiBgTemplatesList(),
        workspaceToolsIpc.aiBgJobsList(),
      ]);
      if (ov && Array.isArray(ov.tools)) setOverview(ov);
      if (Array.isArray(tpls)) setTemplates(tpls);
      if (Array.isArray(jobList)) setJobs(jobList);
    } catch {
      // Non-Tauri test/preview environment fallback
    } finally {
      setLoading(false);
    }
  }, []);

  const hasLoadedRef = useRef(false);
  useEffect(() => {
    if (!open && !hubOpen) return;
    if (hasLoadedRef.current) return;
    hasLoadedRef.current = true;
    void refresh();
  }, [open, hubOpen, refresh]);

  useEffect(() => {
    if (!hubOpen) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") setHubOpen(false);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [hubOpen]);

  useEffect(() => {
    let unlistenJobs: (() => void) | undefined;
    let unlistenChunk: (() => void) | undefined;
    void Promise.resolve()
      .then(() =>
        listen<AiBackgroundJob[]>("ai-bg-process-updated", (ev) => {
          if (Array.isArray(ev.payload)) setJobs(ev.payload);
        }),
      )
      .then((fn) => {
        unlistenJobs = fn;
      })
      .catch(() => {});
    void Promise.resolve()
      .then(() =>
        listen<{ jobId: string; chunk: string }>("ai-bg-process-chunk", (ev) => {
          const { jobId, chunk } = ev.payload ?? {};
          if (!jobId || !chunk) return;
          setLiveChunks((prev) => ({
            ...prev,
            [jobId]: ((prev[jobId] ?? "") + chunk).slice(-32768),
          }));
        }),
      )
      .then((fn) => {
        unlistenChunk = fn;
      })
      .catch(() => {});
    return () => {
      unlistenJobs?.();
      unlistenChunk?.();
    };
  }, []);

  useEffect(() => {
    if (!menuOpen) return;
    const onDown = (e: MouseEvent) => {
      if (menuRef.current && !menuRef.current.contains(e.target as Node)) {
        setMenuOpen(false);
      }
    };
    window.addEventListener("mousedown", onDown);
    return () => window.removeEventListener("mousedown", onDown);
  }, [menuOpen]);

  const installedTools = useMemo(() => (overview?.tools ?? []).filter((tool) => tool.installed), [overview]);
  const uninstalledTools = useMemo(
    () => (overview?.tools ?? []).filter((tool) => !tool.installed),
    [overview],
  );
  const activeTool: DetectedAiTool | undefined = useMemo(
    () => (overview?.tools ?? []).find((tool) => tool.id === overview?.selectedId),
    [overview],
  );
  const runningJobsCount = useMemo(() => jobs.filter((j) => j.status === "running").length, [jobs]);
  const selectedTemplate = useMemo(
    () => templates.find((tpl) => tpl.id === selectedTemplateId) ?? templates[0],
    [templates, selectedTemplateId],
  );
  const selectedJob = useMemo(
    () => jobs.find((j) => j.id === selectedJobId) ?? jobs[0] ?? null,
    [jobs, selectedJobId],
  );

  const handleSelectTool = async (toolId: string) => {
    try {
      await workspaceToolsIpc.aiToolsSelect(toolId);
      setOverview((prev) => (prev ? { ...prev, selectedId: toolId } : prev));
    } catch (e) {
      pushToast("error", String(e));
    }
  };

  const handleLaunch = async (opts: {
    toolId?: string;
    mode?: "pty" | "external";
    sessionId?: string;
    resume?: boolean;
    promptText?: string;
  }) => {
    setLaunching(true);
    try {
      const res = await workspaceToolsIpc.aiToolsLaunchSession({
        toolId: opts.toolId ?? overview?.selectedId,
        prompt: opts.promptText ?? prompt,
        clusterContext: cluster?.context,
        clusterProfile: cluster?.profile,
        clusterLabel: cluster?.label,
        namespace: cluster?.namespace,
        mode: opts.mode ?? "pty",
        sessionId: opts.sessionId,
        resume: opts.resume ?? false,
      });
      if (opts.mode === "external") {
        const fullCmd = `cd ${JSON.stringify(res.cwd)} && ${res.commandPreview}`;
        await navigator.clipboard?.writeText(fullCmd);
        pushToast("success", t("aiTools.copiedExternalCmd", { tool: res.toolName }));
      } else if (res.ptySessionId) {
        if (onOpenPtySession) {
          onOpenPtySession({
            ptySessionId: res.ptySessionId,
            title: `${res.toolName}${cluster ? ` · ${cluster.label}` : ""}`,
            sessionId: res.sessionId,
            cwd: res.cwd,
          });
          setHubOpen(false);
        } else {
          setEmbeddedTerminal({
            ptySessionId: res.ptySessionId,
            toolName: res.toolName,
            sessionId: res.sessionId,
            cwd: res.cwd,
          });
        }
        pushToast(
          "success",
          t("aiTools.sessionLaunched", {
            tool: res.toolName,
            skills: String(res.skillsCount),
          }),
        );
      }
      await refresh();
    } catch (e) {
      pushToast("error", String(e));
    } finally {
      setLaunching(false);
    }
  };

  const handleRunBg = async (approvalMode: "check" | "once" | "always") => {
    if (!selectedTemplate) return;
    setBgRunning(true);
    try {
      const mergedVars: Record<string, string> = {
        cluster: cluster?.label ?? cluster?.context ?? "default",
        namespace: cluster?.namespace ?? "default",
        ...bgVars,
      };
      const res: RunBgAiResponse = await workspaceToolsIpc.aiBgRun({
        templateId: selectedTemplate.id,
        variables: mergedVars,
        toolId: overview?.selectedId,
        clusterContext: cluster?.context,
        clusterLabel: cluster?.label,
        approvalMode,
      });
      if (res.needsApproval && res.template && res.renderedPrompt) {
        setApprovalGate({
          template: res.template,
          renderedPrompt: res.renderedPrompt,
          dailyUsed: res.dailyUsed,
          dailyLimit: res.dailyLimit,
        });
      } else {
        setApprovalGate(null);
        if (res.job) {
          setSelectedJobId(res.job.id);
          setHubTab("processes");
        }
        await refresh();
      }
    } catch (e) {
      pushToast("error", String(e));
    } finally {
      setBgRunning(false);
    }
  };

  const handleSaveCustomTool = async () => {
    if (!customId.trim() || !customName.trim() || !customBinary.trim()) return;
    try {
      const next = await workspaceToolsIpc.aiToolsSaveCustom({
        id: customId.trim(),
        name: customName.trim(),
        binary: customBinary.trim(),
        headlessArgs: customHeadless.trim().split(/\s+/).filter(Boolean),
        resumeArgs: customResume.trim().split(/\s+/).filter(Boolean),
      });
      setOverview(next);
      setCustomId("");
      setCustomName("");
      setCustomBinary("");
      pushToast("success", t("aiTools.customSaved"));
    } catch (e) {
      pushToast("error", String(e));
    }
  };

  const handleDeleteSession = async (rec: AiToolSessionRecord) => {
    try {
      const next = await workspaceToolsIpc.aiToolsSessionDelete(rec.sessionId);
      setOverview((prev) => (prev ? { ...prev, sessions: next } : prev));
    } catch (e) {
      pushToast("error", String(e));
    }
  };

  return (
    <div ref={menuRef} className="relative inline-flex items-center gap-1">
      <button
        type="button"
        onClick={() => setMenuOpen((v) => !v)}
        className={
          popoverDirection === "up"
            ? "statusbar-action"
            : "inline-flex h-6 items-center gap-1 rounded border border-edge bg-panel px-2 text-[10px] text-neutral-200 transition-colors hover:border-white/[0.16] hover:bg-raised"
        }
        title={t("aiTools.menuTitle")}
        aria-expanded={menuOpen}
      >
        <Bot size={popoverDirection === "up" ? 11 : 10} className="text-accent" />
        <span className="max-w-[110px] truncate font-medium">
          {compact ? t("aiTools.shortLabel") : (activeTool?.name ?? t("aiTools.shortLabel"))}
        </span>
        {runningJobsCount > 0 && (
          <span className="inline-flex items-center gap-0.5 rounded-full bg-ok/15 px-1 text-[9px] font-medium text-ok">
            <Activity size={9} className="animate-pulse" />
            {runningJobsCount}
          </span>
        )}
        <ChevronDown size={10} className="text-weak" />
      </button>

      {menuOpen && (
        <div
          className={`absolute right-0 z-50 w-72 overflow-hidden rounded-xl border border-edge bg-panel shadow-2xl ${
            popoverDirection === "up" ? "bottom-full mb-1.5" : "top-full mt-1.5"
          }`}
        >
          <div className="flex items-center justify-between border-b border-edge px-3 py-2">
            <span className="text-[11px] font-semibold uppercase tracking-wide text-weak">
              {t("aiTools.installedSection")}
            </span>
            <button
              type="button"
              onClick={() => void refresh()}
              className="rounded p-1 text-weak hover:bg-raised hover:text-neutral-200"
              title={t("common.refresh")}
            >
              <RefreshCw size={12} className={loading ? "animate-spin" : ""} />
            </button>
          </div>
          <div className="max-h-72 overflow-y-auto py-1">
            {installedTools.length === 0 ? (
              <div className="px-3 py-2 text-xs text-weak">{t("aiTools.noneInstalled")}</div>
            ) : (
              installedTools.map((tool) => (
                <button
                  key={tool.id}
                  type="button"
                  onClick={() => {
                    void handleSelectTool(tool.id);
                    setMenuOpen(false);
                  }}
                  className="flex w-full items-center gap-2 px-3 py-1.5 text-left text-xs hover:bg-raised"
                >
                  <Check size={13} className={tool.id === overview?.selectedId ? "text-ok" : "opacity-0"} />
                  <div className="min-w-0 flex-1">
                    <div className="truncate font-medium text-neutral-100">{tool.name}</div>
                    <div className="truncate font-mono text-[10px] text-weak">{tool.binary}</div>
                  </div>
                  <span className="rounded bg-ok/12 px-1.5 py-0.5 text-[10px] text-ok">
                    {t("aiTools.readyBadge")}
                  </span>
                </button>
              ))
            )}

            {uninstalledTools.length > 0 && (
              <>
                <div className="mt-1 border-t border-edge px-3 py-1.5 text-[10px] font-semibold uppercase tracking-wide text-weak">
                  {t("aiTools.notInstalledSection")}
                </div>
                {uninstalledTools.map((tool) => (
                  <div
                    key={tool.id}
                    className="flex items-center justify-between px-3 py-1.5 text-xs text-weak"
                  >
                    <div className="min-w-0 flex-1 pl-5">
                      <div className="truncate text-neutral-400">{tool.name}</div>
                      <div className="truncate font-mono text-[10px]">{tool.binary}</div>
                    </div>
                    <span className="text-[10px] text-neutral-500">{t("aiTools.notInstalledBadge")}</span>
                  </div>
                ))}
              </>
            )}
          </div>

          <div className="space-y-1 border-t border-edge bg-bg/70 p-2">
            <button
              type="button"
              onClick={() => {
                setMenuOpen(false);
                setHubTab("launch");
                setHubOpen(true);
              }}
              className="flex w-full items-center gap-2 rounded-lg bg-accent/15 px-2.5 py-1.5 text-xs font-medium text-accent hover:bg-accent/25"
            >
              <TerminalSquare size={13} />
              {t("aiTools.openHubLaunch")}
            </button>
            <button
              type="button"
              onClick={() => {
                setMenuOpen(false);
                setHubTab("background");
                setHubOpen(true);
              }}
              className="flex w-full items-center gap-2 rounded-lg px-2.5 py-1.5 text-xs text-neutral-200 hover:bg-raised"
            >
              <Sparkles size={13} className="text-neutral-400" />
              {t("aiTools.openBackgroundTemplates")}
            </button>
            <button
              type="button"
              onClick={() => {
                setMenuOpen(false);
                setHubTab("processes");
                setHubOpen(true);
              }}
              className="flex w-full items-center justify-between rounded-lg px-2.5 py-1.5 text-xs text-neutral-200 hover:bg-raised"
            >
              <span className="inline-flex items-center gap-2">
                <Activity size={13} className="text-neutral-400" />
                {t("aiTools.backgroundProcesses")}
              </span>
              <span className="font-mono text-[11px] text-weak">{jobs.length}</span>
            </button>
          </div>
        </div>
      )}

      {hubOpen && (
        <div
          className="fixed inset-0 z-50 flex items-center justify-center bg-black/70 p-4"
          role="dialog"
          aria-modal="true"
          aria-label={t("aiTools.hubTitle")}
          onClick={(e) => {
            if (e.target === e.currentTarget) setHubOpen(false);
          }}
        >
          <div className="flex max-h-[86vh] w-full max-w-4xl flex-col overflow-hidden rounded-2xl border border-edge bg-sidebar shadow-2xl">
            <div className="flex items-center justify-between border-b border-edge bg-panel px-5 py-3.5">
              <div className="flex items-center gap-2.5">
                <Bot size={16} className="text-accent" />
                <div>
                  <h3 className="text-sm font-semibold text-neutral-100">{t("aiTools.hubTitle")}</h3>
                  <p className="text-[11px] text-weak">
                    {cluster
                      ? t("aiTools.clusterContextHint", { cluster: cluster.label })
                      : t("aiTools.globalContextHint")}
                  </p>
                </div>
              </div>
              <button
                type="button"
                onClick={() => setHubOpen(false)}
                className="rounded-lg p-1.5 text-weak hover:bg-raised hover:text-neutral-100"
                aria-label={t("common.close")}
              >
                <X size={15} />
              </button>
            </div>

            <div className="flex items-center gap-1 border-b border-edge bg-bg px-4 py-2">
              {(
                [
                  ["launch", t("aiTools.tabLaunch")],
                  ["background", t("aiTools.tabBackground")],
                  ["processes", `${t("aiTools.tabProcesses")} (${jobs.length})`],
                  ["custom", t("aiTools.tabCustom")],
                ] as const
              ).map(([id, label]) => (
                <button
                  key={id}
                  type="button"
                  onClick={() => setHubTab(id)}
                  className={`rounded-lg px-3 py-1.5 text-xs font-medium transition-colors ${
                    hubTab === id
                      ? "bg-raised text-neutral-100"
                      : "text-weak hover:bg-panel hover:text-neutral-200"
                  }`}
                >
                  {label}
                </button>
              ))}
              {overview?.socketPath && (
                <span
                  className="ml-auto hidden truncate font-mono text-[10px] text-weak md:inline"
                  title={overview.socketPath}
                >
                  Socket: {overview.socketPath}
                </span>
              )}
            </div>

            <div className="min-h-0 flex-1 overflow-y-auto p-5">
              {hubTab === "launch" && (
                <div className="space-y-4">
                  <div className="grid grid-cols-1 gap-4 md:grid-cols-2">
                    <div className="space-y-3 rounded-xl border border-edge bg-panel p-4">
                      <div className="text-xs font-semibold text-neutral-100">
                        {t("aiTools.launchCardTitle")}
                      </div>
                      <div className="flex flex-wrap gap-1.5">
                        {(overview?.tools ?? []).map((tool) => (
                          <button
                            key={tool.id}
                            type="button"
                            onClick={() => void handleSelectTool(tool.id)}
                            className={`rounded-lg border px-2.5 py-1 text-xs transition-colors ${
                              tool.id === overview?.selectedId
                                ? "border-accent bg-accent/15 text-neutral-100"
                                : "border-edge bg-bg text-neutral-300 hover:border-neutral-600"
                            } ${!tool.installed ? "opacity-55" : ""}`}
                          >
                            <span className="inline-flex items-center gap-1.5">
                              <span>{tool.name}</span>
                              {tool.installed && (
                                <span className="h-1.5 w-1.5 rounded-full bg-ok" aria-hidden="true" />
                              )}
                            </span>
                          </button>
                        ))}
                      </div>
                      <textarea
                        value={prompt}
                        onChange={(e) => setPrompt(e.target.value)}
                        rows={3}
                        placeholder={t("aiTools.promptPlaceholder")}
                        className="w-full rounded-lg border border-edge bg-bg px-3 py-2 text-xs text-neutral-100 placeholder:text-weak focus:border-accent focus:outline-none"
                      />
                      <div className="flex flex-wrap items-center gap-2">
                        <button
                          type="button"
                          disabled={launching || !activeTool?.installed}
                          onClick={() => void handleLaunch({ mode: "pty" })}
                          className="inline-flex items-center gap-1.5 rounded-lg bg-accent px-3 py-1.5 text-xs font-medium text-white hover:opacity-90 disabled:opacity-45"
                        >
                          <Play size={12} />
                          {t("aiTools.launchInConch")}
                        </button>
                        <button
                          type="button"
                          disabled={launching}
                          onClick={() => void handleLaunch({ mode: "external" })}
                          className="inline-flex items-center gap-1.5 rounded-lg border border-edge bg-bg px-3 py-1.5 text-xs text-neutral-200 hover:bg-raised"
                        >
                          <Copy size={12} />
                          {t("aiTools.copyExternalCmd")}
                        </button>
                      </div>
                    </div>

                    <div className="flex flex-col rounded-xl border border-edge bg-panel p-4">
                      <div className="mb-2 flex items-center justify-between">
                        <span className="text-xs font-semibold text-neutral-100">
                          {t("aiTools.savedSessionsTitle")}
                        </span>
                        <span className="font-mono text-[11px] text-weak">
                          {(overview?.sessions ?? []).length}
                        </span>
                      </div>
                      <div className="max-h-56 flex-1 space-y-2 overflow-y-auto pr-1">
                        {(overview?.sessions ?? []).length === 0 ? (
                          <p className="py-6 text-center text-xs text-weak">{t("aiTools.noSavedSessions")}</p>
                        ) : (
                          (overview?.sessions ?? []).map((rec) => (
                            <div
                              key={rec.sessionId}
                              className="flex items-start justify-between gap-2 rounded-lg border border-edge bg-bg p-2.5"
                            >
                              <div className="min-w-0 flex-1">
                                <div className="flex items-center gap-1.5 text-xs font-medium text-neutral-100">
                                  <span>{rec.toolName}</span>
                                  {rec.clusterLabel && (
                                    <span className="rounded bg-raised px-1.5 py-0.5 font-mono text-[10px] text-neutral-300">
                                      {rec.clusterLabel}
                                    </span>
                                  )}
                                </div>
                                <div className="mt-0.5 truncate text-[11px] text-weak">
                                  {rec.prompt || rec.sessionId}
                                </div>
                                <div className="mt-0.5 flex items-center gap-1 font-mono text-[10px] text-neutral-500">
                                  <Clock size={10} />
                                  {new Date(rec.lastResumedAt).toLocaleString()}
                                </div>
                              </div>
                              <div className="flex shrink-0 items-center gap-1">
                                <button
                                  type="button"
                                  onClick={() =>
                                    void handleLaunch({
                                      toolId: rec.toolId,
                                      sessionId: rec.sessionId,
                                      resume: true,
                                    })
                                  }
                                  className="inline-flex items-center gap-1 rounded border border-edge bg-panel px-2 py-1 text-[11px] text-neutral-200 hover:border-accent hover:text-accent"
                                  title={t("aiTools.resumeSession")}
                                >
                                  <RotateCcw size={11} />
                                  {t("aiTools.resumeSession")}
                                </button>
                                <button
                                  type="button"
                                  onClick={() => void handleDeleteSession(rec)}
                                  className="rounded p-1 text-weak hover:bg-raised hover:text-danger"
                                  title={t("common.delete")}
                                >
                                  <Trash2 size={12} />
                                </button>
                              </div>
                            </div>
                          ))
                        )}
                      </div>
                    </div>
                  </div>

                  {embeddedTerminal && (
                    <EmbeddedAskAiTerminal
                      ptySessionId={embeddedTerminal.ptySessionId}
                      toolName={embeddedTerminal.toolName}
                      sessionId={embeddedTerminal.sessionId}
                      cwd={embeddedTerminal.cwd}
                      clusterLabel={cluster?.label}
                      onClose={() => setEmbeddedTerminal(null)}
                    />
                  )}
                </div>
              )}

              {hubTab === "background" && (
                <div className="grid grid-cols-1 gap-4 md:grid-cols-5">
                  <div className="space-y-2 md:col-span-2">
                    {templates.map((tpl) => (
                      <button
                        key={tpl.id}
                        type="button"
                        onClick={() => {
                          setSelectedTemplateId(tpl.id);
                          setApprovalGate(null);
                        }}
                        className={`w-full rounded-xl border p-3 text-left transition-colors ${
                          selectedTemplate?.id === tpl.id
                            ? "border-accent bg-accent/10"
                            : "border-edge bg-panel hover:border-neutral-600"
                        }`}
                      >
                        <div className="flex items-center justify-between gap-2">
                          <span className="text-xs font-semibold text-neutral-100">{tpl.title}</span>
                          <span
                            className={`rounded px-1.5 py-0.5 text-[10px] ${
                              tpl.approval === "always"
                                ? "bg-ok/15 text-ok"
                                : tpl.approval === "deny"
                                  ? "bg-danger/15 text-danger"
                                  : "bg-raised text-weak"
                            }`}
                          >
                            {tpl.approval}
                          </span>
                        </div>
                        <p className="mt-1 text-[11px] text-weak">{tpl.description}</p>
                      </button>
                    ))}
                  </div>

                  <div className="space-y-3 rounded-xl border border-edge bg-panel p-4 md:col-span-3">
                    {selectedTemplate && (
                      <>
                        <div className="flex items-center justify-between">
                          <h4 className="text-xs font-semibold text-neutral-100">{selectedTemplate.title}</h4>
                          {selectedTemplate.responseSchema && (
                            <span className="rounded border border-edge bg-bg px-2 py-0.5 font-mono text-[10px] text-neutral-300">
                              JSON Schema + Auto-Retry
                            </span>
                          )}
                        </div>
                        <div className="space-y-2">
                          {selectedTemplate.variables.map((v) => (
                            <label key={v} className="block space-y-1">
                              <span className="font-mono text-[11px] text-weak">{`{{${v}}}`}</span>
                              {v === "context" || v === "yaml" ? (
                                <textarea
                                  rows={3}
                                  value={bgVars[v] ?? ""}
                                  onChange={(e) => setBgVars((prev) => ({ ...prev, [v]: e.target.value }))}
                                  className="w-full rounded-lg border border-edge bg-bg px-2.5 py-1.5 font-mono text-xs text-neutral-100 focus:border-accent focus:outline-none"
                                />
                              ) : (
                                <input
                                  type="text"
                                  value={
                                    bgVars[v] ??
                                    (v === "cluster"
                                      ? (cluster?.label ?? cluster?.context ?? "")
                                      : v === "namespace"
                                        ? (cluster?.namespace ?? "")
                                        : "")
                                  }
                                  onChange={(e) => setBgVars((prev) => ({ ...prev, [v]: e.target.value }))}
                                  className="w-full rounded-lg border border-edge bg-bg px-2.5 py-1.5 text-xs text-neutral-100 focus:border-accent focus:outline-none"
                                />
                              )}
                            </label>
                          ))}
                        </div>

                        {approvalGate ? (
                          <div className="space-y-2.5 rounded-xl border border-warn/40 bg-warn/10 p-3">
                            <div className="flex items-center gap-2 text-xs font-semibold text-warn">
                              <ShieldAlert size={14} />
                              {t("aiTools.approvalTitle")} ({approvalGate.dailyUsed}/{approvalGate.dailyLimit}
                              )
                            </div>
                            <pre className="max-h-32 overflow-auto rounded border border-edge bg-bg p-2 font-mono text-[11px] text-neutral-300">
                              {approvalGate.renderedPrompt}
                            </pre>
                            <div className="flex flex-wrap gap-2">
                              <button
                                type="button"
                                disabled={bgRunning}
                                onClick={() => void handleRunBg("once")}
                                className="rounded-lg bg-accent px-3 py-1 text-xs font-medium text-white hover:opacity-90"
                              >
                                {t("aiTools.approveOnce")}
                              </button>
                              <button
                                type="button"
                                disabled={bgRunning}
                                onClick={() => void handleRunBg("always")}
                                className="rounded-lg border border-ok/40 bg-ok/15 px-3 py-1 text-xs font-medium text-ok hover:bg-ok/25"
                              >
                                {t("aiTools.approveAlways")}
                              </button>
                              <button
                                type="button"
                                onClick={async () => {
                                  await workspaceToolsIpc.aiBgApprovalSet(approvalGate.template.id, "deny");
                                  setApprovalGate(null);
                                  await refresh();
                                }}
                                className="rounded-lg border border-danger/40 bg-danger/10 px-3 py-1 text-xs text-danger hover:bg-danger/20"
                              >
                                {t("aiTools.denyTemplate")}
                              </button>
                            </div>
                          </div>
                        ) : (
                          <div className="flex items-center justify-between pt-1">
                            <button
                              type="button"
                              disabled={bgRunning}
                              onClick={() => void handleRunBg("check")}
                              className="inline-flex items-center gap-1.5 rounded-lg bg-accent px-3.5 py-1.5 text-xs font-medium text-white hover:opacity-90 disabled:opacity-45"
                            >
                              <Sparkles size={12} />
                              {bgRunning ? t("aiTools.runningBg") : t("aiTools.runBackground")}
                            </button>
                            {selectedTemplate.approval !== "pending" && (
                              <button
                                type="button"
                                onClick={async () => {
                                  await workspaceToolsIpc.aiBgApprovalSet(selectedTemplate.id, "pending");
                                  await refresh();
                                }}
                                className="text-[11px] text-weak hover:text-neutral-200"
                              >
                                {t("aiTools.resetApproval")}
                              </button>
                            )}
                          </div>
                        )}
                      </>
                    )}
                  </div>
                </div>
              )}

              {hubTab === "processes" && (
                <div className="grid grid-cols-1 gap-4 md:grid-cols-5">
                  <div className="space-y-2 md:col-span-2">
                    <div className="flex items-center justify-between">
                      <span className="text-xs font-semibold text-neutral-200">
                        {t("aiTools.sevenDayHistory")}
                      </span>
                      {jobs.length > 0 && (
                        <button
                          type="button"
                          onClick={async () => {
                            await workspaceToolsIpc.aiBgJobClear();
                            await refresh();
                          }}
                          className="text-[11px] text-weak hover:text-danger"
                        >
                          {t("aiTools.clearHistory")}
                        </button>
                      )}
                    </div>
                    {jobs.length === 0 ? (
                      <div className="rounded-xl border border-edge bg-panel p-6 text-center text-xs text-weak">
                        {t("aiTools.noBgJobs")}
                      </div>
                    ) : (
                      jobs.map((job) => (
                        <button
                          key={job.id}
                          type="button"
                          onClick={() => setSelectedJobId(job.id)}
                          className={`w-full rounded-xl border p-3 text-left transition-colors ${
                            selectedJob?.id === job.id
                              ? "border-accent bg-accent/10"
                              : "border-edge bg-panel hover:border-neutral-600"
                          }`}
                        >
                          <div className="flex items-center justify-between gap-2">
                            <span className="truncate text-xs font-medium text-neutral-100">{job.title}</span>
                            {job.status === "running" ? (
                              <Activity size={13} className="shrink-0 animate-pulse text-ok" />
                            ) : job.status === "succeeded" ? (
                              <CheckCircle2 size={13} className="shrink-0 text-ok" />
                            ) : (
                              <XCircle size={13} className="shrink-0 text-danger" />
                            )}
                          </div>
                          <div className="mt-1 flex items-center justify-between text-[10px] text-weak">
                            <span>{job.toolName}</span>
                            <span>{new Date(job.startedAt).toLocaleTimeString()}</span>
                          </div>
                        </button>
                      ))
                    )}
                  </div>

                  <div className="space-y-3 rounded-xl border border-edge bg-panel p-4 md:col-span-3">
                    {selectedJob ? (
                      <>
                        <div className="flex items-center justify-between gap-2">
                          <div>
                            <div className="text-xs font-semibold text-neutral-100">{selectedJob.title}</div>
                            <div className="font-mono text-[10px] text-weak">
                              {selectedJob.toolName} · attempts: {selectedJob.attempts} · {selectedJob.status}
                            </div>
                          </div>
                          {selectedJob.status === "running" && (
                            <button
                              type="button"
                              onClick={() => void workspaceToolsIpc.aiBgJobCancel(selectedJob.id)}
                              className="inline-flex items-center gap-1 rounded-lg border border-danger/40 bg-danger/15 px-2.5 py-1 text-xs text-danger hover:bg-danger/25"
                            >
                              <Square size={11} />
                              {t("aiTools.stopJob")}
                            </button>
                          )}
                        </div>
                        {selectedJob.error && (
                          <div className="rounded-lg border border-danger/30 bg-danger/10 px-3 py-2 text-xs text-danger">
                            {selectedJob.error}
                          </div>
                        )}
                        {selectedJob.parsedJson !== undefined && (
                          <div>
                            <div className="mb-1 text-[11px] font-medium text-ok">Validated JSON Output</div>
                            <pre className="max-h-56 overflow-auto rounded-lg border border-edge bg-bg p-3 font-mono text-[11px] text-neutral-200">
                              {JSON.stringify(selectedJob.parsedJson, null, 2)}
                            </pre>
                          </div>
                        )}
                        <div>
                          <div className="mb-1 text-[11px] font-medium text-weak">
                            {t("aiTools.liveOutput")}
                          </div>
                          <pre className="max-h-60 overflow-auto rounded-lg border border-edge bg-bg p-3 font-mono text-[11px] text-neutral-300">
                            {selectedJob.outputPreview ||
                              liveChunks[selectedJob.id] ||
                              t("aiTools.waitingOutput")}
                          </pre>
                        </div>
                      </>
                    ) : (
                      <div className="py-12 text-center text-xs text-weak">{t("aiTools.selectJobHint")}</div>
                    )}
                  </div>
                </div>
              )}

              {hubTab === "custom" && (
                <div className="grid grid-cols-1 gap-4 md:grid-cols-2">
                  <div className="space-y-3 rounded-xl border border-edge bg-panel p-4">
                    <div className="flex items-center gap-1.5 text-xs font-semibold text-neutral-100">
                      <Plus size={13} />
                      {t("aiTools.addCustomTitle")}
                    </div>
                    <input
                      type="text"
                      placeholder="ID (e.g. my-agent)"
                      value={customId}
                      onChange={(e) => setCustomId(e.target.value)}
                      className="w-full rounded-lg border border-edge bg-bg px-3 py-1.5 text-xs text-neutral-100"
                    />
                    <input
                      type="text"
                      placeholder={t("aiTools.customNamePlaceholder")}
                      value={customName}
                      onChange={(e) => setCustomName(e.target.value)}
                      className="w-full rounded-lg border border-edge bg-bg px-3 py-1.5 text-xs text-neutral-100"
                    />
                    <input
                      type="text"
                      placeholder={t("aiTools.customBinaryPlaceholder")}
                      value={customBinary}
                      onChange={(e) => setCustomBinary(e.target.value)}
                      className="w-full rounded-lg border border-edge bg-bg px-3 py-1.5 font-mono text-xs text-neutral-100"
                    />
                    <input
                      type="text"
                      placeholder="Headless args (e.g. -p {prompt})"
                      value={customHeadless}
                      onChange={(e) => setCustomHeadless(e.target.value)}
                      className="w-full rounded-lg border border-edge bg-bg px-3 py-1.5 font-mono text-xs text-neutral-100"
                    />
                    <input
                      type="text"
                      placeholder="Resume args (e.g. --continue)"
                      value={customResume}
                      onChange={(e) => setCustomResume(e.target.value)}
                      className="w-full rounded-lg border border-edge bg-bg px-3 py-1.5 font-mono text-xs text-neutral-100"
                    />
                    <button
                      type="button"
                      onClick={() => void handleSaveCustomTool()}
                      className="inline-flex items-center gap-1.5 rounded-lg bg-accent px-3 py-1.5 text-xs font-medium text-white hover:opacity-90"
                    >
                      <Plus size={12} />
                      {t("common.save")}
                    </button>
                  </div>

                  <div className="space-y-2 rounded-xl border border-edge bg-panel p-4">
                    <div className="text-xs font-semibold text-neutral-100">
                      {t("aiTools.customListTitle")}
                    </div>
                    {(overview?.tools ?? []).filter((tool) => tool.custom).length === 0 ? (
                      <p className="py-6 text-center text-xs text-weak">{t("aiTools.noCustomTools")}</p>
                    ) : (
                      (overview?.tools ?? [])
                        .filter((tool) => tool.custom)
                        .map((tool) => (
                          <div
                            key={tool.id}
                            className="flex items-center justify-between rounded-lg border border-edge bg-bg p-2.5 text-xs"
                          >
                            <div>
                              <div className="font-medium text-neutral-100">{tool.name}</div>
                              <div className="font-mono text-[10px] text-weak">{tool.binary}</div>
                            </div>
                            <button
                              type="button"
                              onClick={async () => {
                                const next = await workspaceToolsIpc.aiToolsSaveCustom(
                                  { id: tool.id, name: tool.name, binary: tool.binary },
                                  true,
                                );
                                setOverview(next);
                              }}
                              className="rounded p-1 text-weak hover:text-danger"
                              title={t("common.delete")}
                            >
                              <Trash2 size={12} />
                            </button>
                          </div>
                        ))
                    )}
                    <div className="pt-2 text-[11px] text-weak">
                      <a
                        href="https://docs.anthropic.com/en/docs/claude-code"
                        target="_blank"
                        rel="noreferrer"
                        className="inline-flex items-center gap-1 text-accent hover:underline"
                      >
                        <ExternalLink size={11} />
                        {t("aiTools.cliDocsHint")}
                      </a>
                    </div>
                  </div>
                </div>
              )}
            </div>
          </div>
        </div>
      )}
    </div>
  );
}
