import { useEffect, useMemo, useRef, useState } from "react";
import {
  AlertTriangle,
  Bot,
  CheckCircle2,
  Clock,
  FileDown,
  GitBranch,
  Pencil,
  Play,
  Plus,
  ShieldAlert,
  Square,
  Trash2,
  X,
  XCircle,
} from "lucide-react";
import { ipc } from "../../lib/ipc";
import type {
  RunbookStep,
  RunbookStepKind,
  StructuredRunbook,
  StructuredRunbookInput,
} from "../../lib/types";
import { batchChat } from "../../lib/batch";
import { exportTextFileWithFallback } from "../../lib/exportTextFile";
import { useI18n } from "../../lib/i18n";
import { useDialog } from "../../lib/useDialog";
import { useToastStore } from "../../stores/toast";
import { Select } from "../Select";
import { ConfirmDialog } from "../ConfirmDialog";
import { RUNBOOK_STEP_KIND_LABEL, RunbookEditorForm } from "./RunbookEditorForm";

const STEP_KIND_LABEL_EN: Record<RunbookStepKind, string> = {
  probe: "Probe (Read-Only)",
  assert: "Assert",
  ai_analyze: "AI Analysis",
  approval: "Approval Gate",
  action: "Action",
  verify: "Verify",
  shell: "Shell Command",
  k8s: "Kubernetes Check",
  docker: "Docker Check",
  mcp: "External MCP Tool",
};

export type StepExecStatus = "pending" | "running" | "awaiting_approval" | "passed" | "failed" | "skipped";

export interface StepRuntimeState {
  status: StepExecStatus;
  output?: string;
  durationMs?: number;
}

const STEP_KIND_BADGE: Record<RunbookStepKind, string> = {
  probe: "border-white/[0.1] bg-white/[0.05] text-neutral-200",
  assert: "border-ok/35 bg-ok/10 text-ok",
  ai_analyze: "border-white/[0.12] bg-white/[0.06] text-neutral-200",
  approval: "border-warn/40 bg-warn/12 text-warn",
  action: "border-danger/40 bg-danger/10 text-danger",
  verify: "border-ok/35 bg-ok/12 text-ok",
  shell: "border-white/[0.1] bg-white/[0.05] text-neutral-200",
  k8s: "border-white/[0.1] bg-white/[0.05] text-neutral-200",
  docker: "border-white/[0.1] bg-white/[0.05] text-neutral-200",
  mcp: "border-white/[0.12] bg-white/[0.06] text-neutral-200",
};

const SEVERITY_OPTIONS = [
  { value: "SEV-1", label: "SEV-1（核心中断）", labelEn: "SEV-1 (Critical Outage)" },
  { value: "SEV-2", label: "SEV-2（严重降级）", labelEn: "SEV-2 (Major Degradation)" },
  { value: "SEV-3", label: "SEV-3（局部异常）", labelEn: "SEV-3 (Minor Issue)" },
  { value: "Info", label: "Info（例行演练）", labelEn: "Info (Routine Drill)" },
];

export function interpolateRunbookVars(template: string, vars: Record<string, string>): string {
  if (!template) return "";
  return template.replace(/\{\{\s*([a-zA-Z0-9_.-]+)\s*\}\}/g, (_match, key: string) =>
    vars[key] !== undefined ? vars[key] : `{{${key}}}`,
  );
}

/** Topological order preserving author order for independent steps; safely appends cycles at end. */
export function sortRunbookStepsDag(steps: RunbookStep[]): RunbookStep[] {
  const byId = new Map(steps.map((s) => [s.id, s]));
  const inDegree = new Map<string, number>();
  const dependents = new Map<string, string[]>();
  for (const s of steps) {
    const validDeps = (s.dependsOn ?? []).filter((d) => d !== s.id && byId.has(d));
    inDegree.set(s.id, validDeps.length);
    for (const d of validDeps) {
      const list = dependents.get(d) ?? [];
      list.push(s.id);
      dependents.set(d, list);
    }
  }
  const queue = steps.filter((s) => (inDegree.get(s.id) ?? 0) === 0).map((s) => s.id);
  const ordered: RunbookStep[] = [];
  const seen = new Set<string>();
  while (queue.length) {
    const id = queue.shift()!;
    if (seen.has(id)) continue;
    seen.add(id);
    const step = byId.get(id);
    if (step) ordered.push(step);
    for (const depId of dependents.get(id) ?? []) {
      const next = (inDegree.get(depId) ?? 1) - 1;
      inDegree.set(depId, next);
      if (next === 0) queue.push(depId);
    }
  }
  for (const s of steps) {
    if (!seen.has(s.id)) ordered.push(s);
  }
  return ordered;
}

interface Props {
  sessionId?: string;
  onClose?: () => void;
  embedded?: boolean;
}

export function RunbookRunnerDialog({ sessionId, onClose, embedded = false }: Props) {
  const { t, en } = useI18n();
  const dialogRef = useDialog(embedded ? () => {} : (onClose ?? (() => {})));
  const pushToast = useToastStore((s) => s.push);

  const [runbooks, setRunbooks] = useState<StructuredRunbook[]>([]);
  const [loading, setLoading] = useState(true);
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [deleteTarget, setDeleteTarget] = useState<StructuredRunbook | null>(null);
  const [editorState, setEditorState] = useState<{ open: boolean; target: StructuredRunbook | null }>({
    open: false,
    target: null,
  });
  const [saving, setSaving] = useState(false);

  // Runtime state
  const [varValues, setVarValues] = useState<Record<string, string>>({});
  const [stepStates, setStepStates] = useState<Record<string, StepRuntimeState>>({});
  const [running, setRunning] = useState(false);
  const [startedAtIso, setStartedAtIso] = useState("");
  const [resolvedAtIso, setResolvedAtIso] = useState("");
  const [severity, setSeverity] = useState("SEV-2");
  const [rootCause, setRootCause] = useState("");
  const [exporting, setExporting] = useState(false);

  const abortRef = useRef<AbortController | null>(null);
  const approvalResolverRef = useRef<((approved: boolean) => void) | null>(null);
  const [pendingApprovalStepId, setPendingApprovalStepId] = useState<string | null>(null);

  const initializedIdRef = useRef<string | null>(null);

  const initVarsForRunbook = (rb: StructuredRunbook | null) => {
    if (!rb) return;
    if (initializedIdRef.current === rb.id) return;
    initializedIdRef.current = rb.id;
    const defaults: Record<string, string> = {};
    for (const v of rb.inputs ?? []) defaults[v.name] = v.defaultValue ?? "";
    setVarValues(defaults);
    setStepStates({});
    setRootCause("");
    setStartedAtIso("");
    setResolvedAtIso("");
    setPendingApprovalStepId(null);
  };

  const loadRunbooks = async () => {
    setLoading(true);
    try {
      const list = await ipc.runbookList();
      const items = Array.isArray(list) ? list : [];
      setRunbooks(items);
      const nextId =
        selectedId && items.some((r) => r.id === selectedId) ? selectedId : (items[0]?.id ?? null);
      setSelectedId(nextId);
      const nextRb = items.find((r) => r.id === nextId) ?? null;
      initVarsForRunbook(nextRb);
    } catch (e) {
      pushToast("error", t("runbooks.failedToLoadStructuredRunbooks", { error: String(e) }));
    } finally {
      setLoading(false);
    }
  };

  useEffect(() => {
    void loadRunbooks();
    return () => {
      abortRef.current?.abort();
      approvalResolverRef.current?.(false);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const selected = useMemo(() => runbooks.find((r) => r.id === selectedId) ?? null, [runbooks, selectedId]);

  const orderedSteps = useMemo(() => (selected ? sortRunbookStepsDag(selected.steps) : []), [selected]);

  useEffect(() => {
    initVarsForRunbook(selected);
  }, [selected]);

  const handleSaveRunbook = async (input: StructuredRunbookInput) => {
    setSaving(true);
    try {
      const saved = await ipc.runbookSave(input);
      await loadRunbooks();
      if (saved?.id) setSelectedId(saved.id);
      setEditorState({ open: false, target: null });
      pushToast("success", input.id ? t("runbooks.runbookUpdated") : t("runbooks.runbookCreated"));
    } catch (err) {
      pushToast("error", t("runbooks.failedToSaveRunbook", { error: String(err) }));
    } finally {
      setSaving(false);
    }
  };

  const handleDeleteRunbook = async (rb: StructuredRunbook) => {
    try {
      await ipc.runbookDelete(rb.id);
      await loadRunbooks();
      pushToast("success", t("runbooks.deletedRunbook", { name: rb.name }));
    } catch (err) {
      pushToast("error", t("runbooks.failedToDeleteRunbook", { error: String(err) }));
    }
  };

  const handleStopRun = () => {
    abortRef.current?.abort();
    if (approvalResolverRef.current) {
      const resolve = approvalResolverRef.current;
      approvalResolverRef.current = null;
      setPendingApprovalStepId(null);
      resolve(false);
    }
    setRunning(false);
  };

  const handleApprovalDecision = (approved: boolean) => {
    const resolve = approvalResolverRef.current;
    approvalResolverRef.current = null;
    setPendingApprovalStepId(null);
    resolve?.(approved);
  };

  const handleRun = async () => {
    if (!selected || running) return;
    for (const v of selected.inputs ?? []) {
      if (v.required && !(varValues[v.name] ?? "").trim()) {
        pushToast("error", t("runbooks.pleaseFillRequiredVariable", { name: v.label || v.name }));
        return;
      }
    }

    const controller = new AbortController();
    abortRef.current = controller;
    setRunning(true);
    setStartedAtIso(new Date().toISOString());
    setResolvedAtIso("");
    const init: Record<string, StepRuntimeState> = {};
    for (const s of orderedSteps) init[s.id] = { status: "pending" };
    setStepStates(init);

    const statusById = new Map<string, StepExecStatus>();
    const outputById = new Map<string, string>();
    let lastOutput = "";

    const updateStep = (id: string, next: StepRuntimeState) => {
      statusById.set(id, next.status);
      if (next.output !== undefined) outputById.set(id, next.output);
      setStepStates((prev) => ({ ...prev, [id]: next }));
    };

    try {
      for (const step of orderedSteps) {
        if (controller.signal.aborted) {
          updateStep(step.id, { status: "skipped", output: t("runbooks.executionAborted") });
          continue;
        }
        const unmetDep = (step.dependsOn ?? []).find((depId) => {
          const st = statusById.get(depId);
          return st && st !== "passed";
        });
        if (unmetDep) {
          updateStep(step.id, {
            status: "skipped",
            output: t("runbooks.skippedPrerequisiteStepDidNot", { unmetDep }),
          });
          continue;
        }

        const t0 = performance.now();
        if (step.kind === "approval") {
          const promptText = interpolateRunbookVars(
            step.prompt || t("runbooks.waitingForHumanVerificationOf"),
            varValues,
          );
          updateStep(step.id, { status: "awaiting_approval", output: promptText });
          setPendingApprovalStepId(step.id);
          const approved = await new Promise<boolean>((resolve) => {
            approvalResolverRef.current = resolve;
          });
          const durationMs = Math.round(performance.now() - t0);
          if (approved && !controller.signal.aborted) {
            updateStep(step.id, {
              status: "passed",
              output: `${promptText}\n${t("runbooks.approvedByHuman")}`,
              durationMs,
            });
          } else {
            updateStep(step.id, {
              status: "failed",
              output: `${promptText}\n${t("runbooks.rejectedByHumanRemainingSteps")}`,
              durationMs,
            });
            controller.abort();
          }
          continue;
        }

        updateStep(step.id, { status: "running" });

        if (
          step.kind === "probe" ||
          step.kind === "action" ||
          step.kind === "verify" ||
          step.kind === "shell" ||
          step.kind === "k8s" ||
          step.kind === "docker"
        ) {
          const cmd = interpolateRunbookVars(step.command || "", varValues).trim();
          if (!cmd) {
            updateStep(step.id, {
              status: "failed",
              output: t("runbooks.noExecutableCommandConfigured"),
            });
            continue;
          }
          try {
            const res = await ipc.execCommand(sessionId || "local", cmd);
            const out = res?.output ?? "";
            lastOutput = out;
            const expectStr = interpolateRunbookVars(
              step.expectContains || step.expectedPattern || "",
              varValues,
            ).trim();
            const expectOk = !expectStr || out.includes(expectStr);
            const passed = res?.code === 0 && expectOk;
            const note = !expectOk ? t("runbooks.assertionFailedOutputDidNot", { expectStr }) : "";
            updateStep(step.id, {
              status: passed ? "passed" : "failed",
              output:
                `${out}${note}`.trim() ||
                (passed ? t("runbooks.commandSucceededExit0") : `exit ${res?.code ?? "?"}`),
              durationMs: res?.durationMs ?? Math.round(performance.now() - t0),
            });
          } catch (err) {
            updateStep(step.id, {
              status: "failed",
              output: t("runbooks.commandExecutionError", {
                value: err instanceof Error ? err.message : String(err),
              }),
              durationMs: Math.round(performance.now() - t0),
            });
          }
          continue;
        }

        if (step.kind === "assert") {
          const expectStr = interpolateRunbookVars(
            step.expectContains || step.expectedPattern || "",
            varValues,
          ).trim();
          let targetText = lastOutput;
          const cmd = interpolateRunbookVars(step.command || "", varValues).trim();
          if (cmd) {
            try {
              const res = await ipc.execCommand(sessionId || "local", cmd);
              targetText = res?.output ?? "";
              lastOutput = targetText;
            } catch (err) {
              updateStep(step.id, {
                status: "failed",
                output: t("runbooks.assertionCommandFailed", {
                  value: err instanceof Error ? err.message : String(err),
                }),
                durationMs: Math.round(performance.now() - t0),
              });
              continue;
            }
          }
          const ok = !expectStr || targetText.includes(expectStr);
          updateStep(step.id, {
            status: ok ? "passed" : "failed",
            output: ok
              ? expectStr
                ? t("runbooks.assertionPassedOutputContains", { expectStr })
                : t("runbooks.assertionPassed")
              : t("runbooks.assertionFailedOutputDidNot2", { expectStr }),
            durationMs: Math.round(performance.now() - t0),
          });
          continue;
        }

        if (step.kind === "ai_analyze") {
          const prompt = interpolateRunbookVars(
            step.prompt || t("runbooks.analyzeTheRootCauseFrom"),
            varValues,
          );
          const evidence = Array.from(outputById.entries())
            .map(([id, text]) => `### ${id}\n${text.slice(0, 2000)}`)
            .join("\n\n");
          try {
            const reply = await batchChat(
              [
                {
                  role: "system",
                  content: t("runbooks.youAreAnSreIncident"),
                },
                {
                  role: "user",
                  content: `${prompt}\n\n${evidence ? `${t("runbooks.previousStepOutputs")}\n${evidence}` : ""}`,
                },
              ],
              controller.signal,
            );
            const clean = reply.trim() || t("runbooks.aiAnalysisCompletedNoText");
            lastOutput = clean;
            setRootCause((prev) => prev || clean.slice(0, 600));
            updateStep(step.id, {
              status: "passed",
              output: clean,
              durationMs: Math.round(performance.now() - t0),
            });
          } catch (err) {
            updateStep(step.id, {
              status: "failed",
              output: t("runbooks.aiAnalysisFailed", {
                value: err instanceof Error ? err.message : String(err),
              }),
              durationMs: Math.round(performance.now() - t0),
            });
          }
        }
      }
    } finally {
      setResolvedAtIso(new Date().toISOString());
      setRunning(false);
      abortRef.current = null;
    }
  };

  const handleExportPostmortem = async () => {
    if (!selected || exporting) return;
    setExporting(true);
    try {
      const stepsPayload = orderedSteps.map((s) => ({
        title: s.title,
        kind: s.kind,
        status: stepStates[s.id]?.status ?? "pending",
        ...(stepStates[s.id]?.output ? { output: stepStates[s.id]?.output } : {}),
      }));
      const passedCount = stepsPayload.filter((s) => s.status === "passed").length;
      const failedCount = stepsPayload.filter((s) => s.status === "failed").length;
      const targetStr = Object.entries(varValues)
        .filter(([, v]) => v.trim())
        .map(([k, v]) => `${k}=${v}`)
        .join(", ");

      const md = await ipc.runbookGeneratePostmortem({
        title: selected.name,
        severity,
        runbookName: selected.name,
        ...(targetStr ? { target: targetStr } : {}),
        startedAt: startedAtIso || new Date().toISOString(),
        resolvedAt: resolvedAtIso || new Date().toISOString(),
        summary: t("runbooks.executedRunbookStepsTotalPassed", {
          name: selected.name,
          count: stepsPayload.length,
          passedCount,
          failedCount,
        }),
        rootCause: rootCause.trim() || selected.description || t("runbooks.rootCauseAnalysisPending"),
        steps: stepsPayload,
        timeline: orderedSteps.map((s) => ({
          stepId: s.id,
          title: s.title,
          status: stepStates[s.id]?.status ?? "pending",
          output: stepStates[s.id]?.output ?? "",
        })),
      });

      const slug = selected.name.replace(/[^\w\u4e00-\u9fa5.-]+/g, "-").slice(0, 40) || "runbook";
      const res = await exportTextFileWithFallback(
        `postmortem-${slug}-${Date.now()}.md`,
        md,
        "text/markdown;charset=utf-8",
      );
      if (res.status === "saved") {
        pushToast("success", t("runbooks.postmortemExportedTo", { path: res.path }));
      } else if (res.status === "fallback" && (res.downloaded || res.copied)) {
        pushToast(
          "success",
          res.copied
            ? t("runbooks.postmortemMarkdownCopiedToClipboard")
            : t("runbooks.postmortemMarkdownDownloadStarted"),
        );
      }
    } catch (err) {
      pushToast("error", t("runbooks.failedToExportPostmortem", { error: String(err) }));
    } finally {
      setExporting(false);
    }
  };

  const statusIcon = (status: StepExecStatus) => {
    switch (status) {
      case "passed":
        return <CheckCircle2 size={13} className="text-ok" />;
      case "failed":
        return <XCircle size={13} className="text-danger" />;
      case "awaiting_approval":
        return <ShieldAlert size={13} className="text-warn" />;
      case "running":
        return <Clock size={13} className="animate-pulse text-neutral-200" />;
      case "skipped":
        return <AlertTriangle size={13} className="text-weak" />;
      default:
        return <span className="h-2 w-2 rounded-full bg-neutral-600" />;
    }
  };

  const statusText = (status: StepExecStatus) => {
    switch (status) {
      case "passed":
        return t("runbooks.passed");
      case "failed":
        return t("common.failed");
      case "awaiting_approval":
        return t("runbooks.awaitingApproval");
      case "running":
        return t("runbooks.running");
      case "skipped":
        return t("runbooks.skipped");
      default:
        return t("runbooks.pending");
    }
  };

  const body = (
    <div className="flex min-h-0 flex-1 flex-col overflow-hidden bg-transparent text-xs sm:flex-row">
      <aside className="conch-glass-rail flex shrink-0 flex-col gap-2.5 border-b border-white/[0.08] p-3.5 sm:w-64 sm:border-r sm:border-b-0">
        <div className="flex items-center justify-between gap-2 border-b border-white/[0.06] pb-2.5">
          <span className="text-[11px] font-semibold tracking-wider text-neutral-300 uppercase">
            {t("runbooks.runbooks")}
          </span>
          <button
            type="button"
            disabled={running}
            onClick={() => setEditorState({ open: true, target: null })}
            className="inline-flex items-center gap-1 rounded-lg border border-white/[0.14] bg-white/[0.07] px-2.5 py-1 text-[11px] font-medium text-neutral-100 transition-colors hover:border-white/[0.24] hover:bg-white/[0.12] hover:text-white disabled:opacity-40"
          >
            <Plus size={11} aria-hidden="true" />
            {t("runbooks.newRunbook")}
          </button>
        </div>

        {loading ? (
          <p className="py-6 text-center text-[11px] text-weak">{t("common.loading")}</p>
        ) : runbooks.length === 0 ? (
          <p className="rounded-lg border border-dashed border-white/[0.1] bg-white/[0.02] px-3 py-6 text-center text-[11px] text-weak">
            {t("runbooks.noStructuredRunbooksYetClick")}
          </p>
        ) : (
          <div className="min-h-0 flex-1 space-y-1 overflow-y-auto pr-0.5">
            {runbooks.map((rb) => {
              const active = rb.id === selectedId && !editorState.open;
              return (
                <div
                  key={rb.id}
                  onClick={() => {
                    if (!running) {
                      setEditorState({ open: false, target: null });
                      setSelectedId(rb.id);
                    }
                  }}
                  className={`group cursor-pointer rounded-lg border p-2.5 transition-colors ${
                    active
                      ? "border-white/[0.2] bg-white/[0.09] text-neutral-100"
                      : "border-transparent bg-transparent text-neutral-300 hover:bg-white/[0.04]"
                  }`}
                >
                  <div className="flex items-center justify-between gap-1.5">
                    <span className="truncate font-medium text-neutral-100">{rb.name}</span>
                    <div className="flex shrink-0 items-center gap-0.5">
                      <button
                        type="button"
                        disabled={running}
                        aria-label={t("runbooks.editRunbook", { name: rb.name })}
                        onClick={(e) => {
                          e.stopPropagation();
                          setEditorState({ open: true, target: rb });
                        }}
                        className="rounded-md p-1 text-weak transition-colors hover:bg-white/[0.07] hover:text-neutral-100"
                      >
                        <Pencil size={11} aria-hidden="true" />
                      </button>
                      <button
                        type="button"
                        disabled={running}
                        aria-label={t("runbooks.deleteRunbook", { name: rb.name })}
                        onClick={(e) => {
                          e.stopPropagation();
                          setDeleteTarget(rb);
                        }}
                        className="rounded-md p-1 text-weak transition-colors hover:bg-danger/10 hover:text-danger"
                      >
                        <Trash2 size={11} aria-hidden="true" />
                      </button>
                    </div>
                  </div>
                  <div className="mt-1.5 flex items-center gap-1.5 text-[10px] text-weak">
                    <span className="rounded border border-white/[0.1] bg-white/[0.05] px-1.5 py-0.5 text-neutral-300">
                      {rb.category}
                    </span>
                    <span className="font-mono tabular-nums">
                      {t("runbooks.steps", { count: rb.steps.length })}
                    </span>
                    {(rb.inputs?.length ?? 0) > 0 && (
                      <span className="font-mono tabular-nums">
                        {t("runbooks.vars", { count: rb.inputs!.length })}
                      </span>
                    )}
                  </div>
                </div>
              );
            })}
          </div>
        )}
      </aside>

      <div className="min-h-0 min-w-0 flex-1 overflow-y-auto p-4">
        {editorState.open ? (
          <RunbookEditorForm
            key={editorState.target?.id ?? "new"}
            initial={editorState.target}
            saving={saving}
            onSave={handleSaveRunbook}
            onCancel={() => setEditorState({ open: false, target: null })}
          />
        ) : !selected ? (
          <div className="flex h-full flex-col items-center justify-center gap-2.5 py-12 text-center">
            <GitBranch size={18} className="text-weak" aria-hidden="true" />
            <p className="text-neutral-200">{t("runbooks.selectARunbookOnThe")}</p>
            <button
              type="button"
              onClick={() => setEditorState({ open: true, target: null })}
              className="mt-1 inline-flex items-center gap-1.5 rounded-md bg-neutral-100 px-3.5 py-1.5 text-xs font-medium text-bg transition-colors hover:bg-white"
            >
              <Plus size={12} aria-hidden="true" /> {t("runbooks.newRunbook")}
            </button>
          </div>
        ) : (
          <div className="space-y-4">
            <div className="flex flex-wrap items-start justify-between gap-3 border-b border-white/[0.07] pb-3.5">
              <div>
                <h3 className="text-sm font-semibold text-neutral-100">{selected.name}</h3>
                {selected.description && (
                  <p className="mt-1 text-[11px] leading-relaxed text-weak">{selected.description}</p>
                )}
              </div>
              <div className="flex flex-wrap items-center gap-2">
                {running ? (
                  <button
                    type="button"
                    onClick={handleStopRun}
                    className="inline-flex items-center gap-1.5 rounded-md border border-danger/40 bg-danger/15 px-3 py-1.5 text-xs font-medium text-danger transition-colors hover:bg-danger/25"
                  >
                    <Square size={12} aria-hidden="true" /> {t("runbooks.stopRun")}
                  </button>
                ) : (
                  <button
                    type="button"
                    onClick={() => void handleRun()}
                    className="inline-flex items-center gap-1.5 rounded-md bg-neutral-100 px-4 py-1.5 text-xs font-medium text-bg transition-colors hover:bg-white"
                  >
                    <Play size={12} aria-hidden="true" /> {t("runbooks.runWorkflow")}
                  </button>
                )}
              </div>
            </div>

            {(selected.inputs?.length ?? 0) > 0 && (
              <div className="conch-glass-card space-y-3 rounded-lg p-4">
                <div className="text-[11px] font-semibold tracking-wider text-neutral-300 uppercase">
                  {t("runbooks.runtimeVariables")}
                </div>
                <div className="grid gap-3 sm:grid-cols-2">
                  {(selected.inputs ?? []).map((v) => (
                    <label key={v.name} className="space-y-1.5">
                      <span className="flex items-center gap-1.5 text-[11px] text-neutral-300">
                        <span>{v.label || v.name}</span>
                        <code className="font-mono text-[10.5px] text-neutral-300">{`{{${v.name}}}`}</code>
                        {v.required && <span className="text-danger">*</span>}
                      </span>
                      <input
                        aria-label={t("runbooks.variable", { name: v.label || v.name })}
                        disabled={running}
                        value={varValues[v.name] ?? ""}
                        onChange={(e) => {
                          const val = e.currentTarget.value;
                          setVarValues((prev) => ({ ...prev, [v.name]: val }));
                        }}
                        placeholder={v.defaultValue || t("common.enter", { name: v.name })}
                        className="conch-input-glass w-full rounded-lg px-2.5 py-1.5 font-mono text-xs text-neutral-100 placeholder:text-neutral-500 disabled:opacity-50"
                      />
                    </label>
                  ))}
                </div>
              </div>
            )}

            <ol
              className="conch-glass-card divide-y divide-white/[0.06] overflow-hidden rounded-lg"
              aria-label={t("runbooks.runbookExecutionSteps")}
            >
              {orderedSteps.map((step, idx) => {
                const state = stepStates[step.id] ?? { status: "pending" as StepExecStatus };
                const interpolatedCmd = step.command ? interpolateRunbookVars(step.command, varValues) : "";
                const isWaitingApproval =
                  state.status === "awaiting_approval" && pendingApprovalStepId === step.id;
                return (
                  <li
                    key={step.id}
                    data-runbook-step={step.id}
                    className={`p-4 transition-colors ${
                      isWaitingApproval
                        ? "bg-warn/[0.06]"
                        : state.status === "failed"
                          ? "bg-danger/[0.05]"
                          : state.status === "passed"
                            ? "bg-ok/[0.025]"
                            : ""
                    }`}
                  >
                    <div className="flex flex-wrap items-center justify-between gap-2">
                      <div className="flex flex-wrap items-center gap-2">
                        {statusIcon(state.status)}
                        <span className="font-mono text-[10.5px] text-weak">#{idx + 1}</span>
                        <span className="font-medium text-neutral-100">{step.title}</span>
                        <span
                          className={`rounded-full border px-2 py-0.5 text-[10px] font-medium ${STEP_KIND_BADGE[step.kind]}`}
                        >
                          {(en ? STEP_KIND_LABEL_EN : RUNBOOK_STEP_KIND_LABEL)[step.kind]}
                        </span>
                        {step.dependsOn && step.dependsOn.length > 0 && (
                          <span className="font-mono text-[10px] text-weak">
                            {t("runbooks.dependsOn", { value: step.dependsOn.join(", ") })}
                          </span>
                        )}
                      </div>
                      <span className="font-mono text-[10.5px] tabular-nums text-weak">
                        {statusText(state.status)}
                        {state.durationMs !== undefined ? ` · ${state.durationMs}ms` : ""}
                      </span>
                    </div>

                    {interpolatedCmd && (
                      <pre className="mt-2.5 overflow-x-auto rounded-lg border border-white/[0.06] bg-black/30 px-3 py-2 font-mono text-[11px] text-neutral-200">
                        $ {interpolatedCmd}
                      </pre>
                    )}

                    {step.kind === "ai_analyze" && step.prompt && (
                      <p className="mt-2 flex items-center gap-1.5 text-[11px] text-neutral-300">
                        <Bot size={12} aria-hidden="true" className="shrink-0 text-neutral-400" />
                        <span>{interpolateRunbookVars(step.prompt, varValues)}</span>
                      </p>
                    )}

                    {isWaitingApproval && (
                      <div
                        role="region"
                        aria-label={t("runbooks.humanApprovalGate")}
                        className="mt-2.5 flex flex-wrap items-center justify-between gap-2.5 rounded-lg border border-warn/35 bg-warn/[0.08] p-3"
                      >
                        <p className="text-xs text-warn">
                          {interpolateRunbookVars(
                            step.prompt || t("runbooks.workflowPausedAtHumanApproval"),
                            varValues,
                          )}
                        </p>
                        <div className="flex items-center gap-2">
                          <button
                            type="button"
                            onClick={() => handleApprovalDecision(true)}
                            className="rounded-lg bg-ok px-3 py-1 text-xs font-medium text-bg transition-colors hover:brightness-110"
                          >
                            {t("runbooks.approveContinue")}
                          </button>
                          <button
                            type="button"
                            onClick={() => handleApprovalDecision(false)}
                            className="rounded-lg border border-danger/40 bg-danger/10 px-3 py-1 text-xs text-danger transition-colors hover:bg-danger/20"
                          >
                            {t("runbooks.rejectAbort")}
                          </button>
                        </div>
                      </div>
                    )}

                    {state.output && !isWaitingApproval && (
                      <pre className="mt-2.5 max-h-40 overflow-auto whitespace-pre-wrap break-all rounded-lg border border-white/[0.06] bg-black/35 p-3 font-mono text-[11px] leading-relaxed text-neutral-300">
                        {state.output}
                      </pre>
                    )}
                  </li>
                );
              })}
            </ol>

            <section
              aria-label={t("runbooks.postmortemExport")}
              className="conch-glass-card space-y-3 rounded-lg p-4"
            >
              <div className="flex flex-wrap items-center justify-between gap-2">
                <span className="font-semibold text-neutral-100">
                  {t("runbooks.incidentPostmortemReport")}
                </span>
                <div className="flex flex-wrap items-center gap-2">
                  <Select
                    aria-label={t("runbooks.incidentSeverity")}
                    className="w-44"
                    value={severity}
                    onValueChange={setSeverity}
                    options={SEVERITY_OPTIONS.map((o) => ({
                      value: o.value,
                      label: en ? o.labelEn : o.label,
                    }))}
                  />
                  <button
                    type="button"
                    disabled={exporting}
                    onClick={() => void handleExportPostmortem()}
                    className="inline-flex items-center gap-1.5 rounded-lg border border-white/[0.14] bg-white/[0.07] px-3 py-1.5 text-xs font-medium text-neutral-100 transition-colors hover:border-white/[0.24] hover:bg-white/[0.12] hover:text-white disabled:opacity-40"
                  >
                    <FileDown size={13} aria-hidden="true" />
                    {exporting ? t("common.generating") : t("runbooks.exportPostmortemMarkdown")}
                  </button>
                </div>
              </div>
              <input
                aria-label={t("runbooks.rootCauseSummary")}
                value={rootCause}
                onChange={(e) => setRootCause(e.currentTarget.value)}
                placeholder={t("runbooks.enterOrRefineRootCause")}
                className="conch-input-glass w-full rounded-lg px-3 py-2 text-xs text-neutral-100 placeholder:text-neutral-500"
              />
            </section>
          </div>
        )}
      </div>

      {deleteTarget && (
        <ConfirmDialog
          title={t("runbooks.deleteStructuredRunbook")}
          message={t("runbooks.deleteThisActionCannotBe", { name: deleteTarget.name })}
          confirmLabel={t("common.delete2")}
          cancelLabel={t("common.cancel")}
          onCancel={() => setDeleteTarget(null)}
          onConfirm={() => {
            const target = deleteTarget;
            setDeleteTarget(null);
            void handleDeleteRunbook(target);
          }}
        />
      )}
    </div>
  );

  if (embedded) return body;

  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/70 p-4 backdrop-blur-md">
      <div
        ref={dialogRef}
        role="dialog"
        aria-modal="true"
        aria-label={t("runbooks.structuredRunbookWorkflow")}
        tabIndex={-1}
        className="conch-glass-modal flex max-h-[88vh] w-full max-w-4xl flex-col overflow-hidden rounded-xl text-xs"
      >
        <header className="conch-glass-header flex shrink-0 items-center justify-between px-4 py-3">
          <div className="flex items-center gap-2">
            <GitBranch size={14} className="shrink-0 text-weak" aria-hidden="true" />
            <h2 className="text-sm font-semibold text-neutral-100">
              {t("runbooks.structuredRunbookWorkflowsPostmortem")}
            </h2>
          </div>
          {onClose && (
            <button
              type="button"
              aria-label={t("runbooks.closeRunbookDialog")}
              onClick={onClose}
              className="toolbar-button"
            >
              <X size={15} aria-hidden="true" />
            </button>
          )}
        </header>
        {body}
      </div>
    </div>
  );
}
