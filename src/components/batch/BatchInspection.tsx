import { useEffect, useMemo, useRef, useState } from "react";
import {
  Activity,
  AlertCircle,
  AlertTriangle,
  Bot,
  CalendarClock,
  CheckCircle2,
  ChevronDown,
  ChevronRight,
  Crosshair,
  FileDown,
  Filter,
  Play,
  Plug,
  Plus,
  RotateCcw,
  Search,
  Server,
  ShieldCheck,
  Square,
  Terminal,
  Trash2,
  X,
} from "lucide-react";
import { ConfirmDialog } from "../ConfirmDialog";
import { Select } from "../Select";
import { BatchHistory, type BatchHistoryChange } from "./BatchHistory";
import {
  BatchHealthMatrix,
  formatCheckTitle,
  formatComparison,
  formatFindingStatus,
  formatMetrics,
  formatRowError,
  formatRowState,
} from "./BatchHealthMatrix";
import { ipc } from "../../lib/ipc";
import { getHostEnv, HOST_ENV_META } from "../../lib/pasteGuard";
import { batchChat, parseChecks, runQueue } from "../../lib/batch";
import { parseFindings, restore, snapshot } from "../../lib/batchRecords";
import type {
  Check,
  Row,
  Inspection,
  InspectionEvidence,
  HistoryHead,
  Operation,
} from "../../lib/batchRecords";
import { connectHost } from "../../lib/batchConnections";
import { useI18nStore, tr } from "../../lib/i18n";
import { useSessionStore } from "../../stores/sessions";
import { SummaryBlock } from "../agent/SummaryBlock";
import type { Host } from "../../lib/types";
import { formatActionableError } from "../../lib/actionableErrors";
import { errMsg } from "../../lib/error";
import { PageHeader } from "../ui/PageHeader";

export interface BatchSchedulePrefill {
  name?: string;
  actionKind: "batch_checks";
  targetKind: "ssh_hosts";
  targetIds: string[];
  checkIds: string[];
}

// Shared ui-btn variants keep enabled vs disabled states clearly distinguishable across the page.
const btnSecondary = "ui-btn ui-btn-secondary";
const btnPrimary = "ui-btn ui-btn-primary";
const btnLuminous = "ui-btn ui-btn-secondary font-medium";
/** Map a load failure to a user-facing message; programming errors (TypeError…) never surface verbatim. */
function friendlyLoadError(e: unknown, en: boolean): string {
  const actionable = formatActionableError(e);
  if (actionable.category !== "unknown") {
    return tr(en, "batch.failedToLoadPleaseClose", { error: `${actionable.cause} · ${actionable.nextStep}` });
  }
  return tr(en, "batch.loadFailedFriendly");
}
const field =
  "conch-input-glass w-full min-w-0 rounded-lg px-3 py-2 text-xs text-neutral-100 placeholder:text-neutral-500";
const DEFAULT_GOAL_ZH = "检查磁盘、内存和 Docker 容器状态";
const DEFAULT_GOAL_EN = "Check disk usage, memory, and Docker container status";
const GOAL_PRESETS = [
  {
    label: "磁盘与内存巡检",
    labelEn: "Disk & Memory",
    value: "检查磁盘空间、inode 与内存使用情况",
    valueEn: "Check disk space, inode usage, and memory utilization",
  },
  {
    label: "Docker 服务健康",
    labelEn: "Docker Health",
    value: "检查 Docker 容器运行状态、异常重启与资源占用",
    valueEn: "Check Docker container status, unexpected restarts, and resource usage",
  },
  {
    label: "系统负载与网络",
    labelEn: "Load & Network",
    value: "检查 CPU 负载、系统运行时间与网络端口连接状态",
    valueEn: "Check CPU load, system uptime, and network port connections",
  },
] as const;

const STATE_STYLE: Record<Row["state"], [string, string]> = {
  完成: ["border-ok/30 bg-ok/10 text-ok", "bg-ok"],
  失败: ["border-danger/35 bg-danger/10 text-danger", "bg-danger"],
  中断未知: ["border-warn/35 bg-warn/10 text-warn", "bg-warn"],
  执行中: ["border-white/[0.18] bg-white/[0.1] text-neutral-100", "bg-neutral-200 animate-pulse"],
  排队中: ["border-white/[0.08] bg-white/[0.04] text-weak", "bg-neutral-500"],
  已停止: ["border-white/[0.08] bg-white/[0.04] text-weak", "bg-neutral-500"],
};
const findingPillClass = (status: string) =>
  status === "异常"
    ? "border-danger/35 bg-danger/10 text-danger hover:bg-danger/20"
    : status === "未知"
      ? "border-warn/35 bg-warn/10 text-warn hover:bg-warn/20"
      : "border-ok/30 bg-ok/10 text-ok hover:bg-ok/20";

export function BatchInspection({
  onClose,
  initialRecordId,
  onDiagnose,
  onSaveAsSchedule,
}: {
  onClose: () => void;
  initialRecordId?: string;
  onDiagnose?: (evidence: InspectionEvidence) => void;
  onSaveAsSchedule?: (prefill: BatchSchedulePrefill) => void;
}) {
  const en = useI18nStore((s) => s.locale === "en");
  const tabs = useSessionStore((s) => s.tabs);
  const [hosts, setHosts] = useState<Host[]>([]);
  const [catalog, setCatalog] = useState<Check[]>([]);
  const [selected, setSelected] = useState<number[]>([]);
  const [query, setQuery] = useState("");
  const [group, setGroup] = useState("");
  const [onlyConnected, setOnlyConnected] = useState(false);
  const [connections, setConnections] = useState<Record<number, string>>({});
  const [checks, setChecks] = useState<string[]>([]);
  const [goal, setGoal] = useState(() => (en ? DEFAULT_GOAL_EN : DEFAULT_GOAL_ZH));
  const [activity, setActivity] = useState("");
  const busy = Boolean(activity);
  const dialogRef = useRef<HTMLDivElement>(null);
  const goalInputRef = useRef<HTMLTextAreaElement>(null);

  useEffect(() => {
    setGoal((cur) =>
      en && cur === DEFAULT_GOAL_ZH
        ? DEFAULT_GOAL_EN
        : !en && cur === DEFAULT_GOAL_EN
          ? DEFAULT_GOAL_ZH
          : cur,
    );
  }, [en]);

  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (
        event.key !== "Escape" ||
        event.defaultPrevented ||
        event.isComposing ||
        event.keyCode === 229 ||
        document.querySelector('[role="dialog"]')
      )
        return;
      event.preventDefault();
      if (!busy) onClose();
    };
    document.addEventListener("keydown", onKey);
    return () => document.removeEventListener("keydown", onKey);
  }, [busy, onClose]);

  const [historyOpen, setHistoryOpen] = useState(false);
  const [inspectionView, setInspectionView] = useState<"plan" | "results">("plan");
  const [onlyIssues, setOnlyIssues] = useState(false);
  const [targetsOpen, setTargetsOpen] = useState(true);
  const reportHeading = useRef<HTMLHeadingElement>(null);
  const focusHistoryResult = useRef(false);

  useEffect(() => {
    const media = window.matchMedia?.("(min-width: 1024px)");
    if (!media) return;
    const update = () => {
      if (media.matches) setTargetsOpen(true);
    };
    update();
    media.addEventListener("change", update);
    return () => media.removeEventListener("change", update);
  }, []);

  const [stopping, setStopping] = useState(false);
  const [record, setRecord] = useState<Inspection | null>(null);
  const current = useRef<Inspection | null>(null);
  const writes = useRef<Promise<void>>(Promise.resolve());
  const [history, setHistory] = useState<HistoryHead[]>([]);
  const [historyVersion, setHistoryVersion] = useState(0);
  const [baseline, setBaseline] = useState<Inspection>();
  const [mode, setMode] = useState<"inspection" | "operation">("inspection");
  const [operation, setOperation] = useState<Operation | null>(null);
  const [historicalOperation, setHistoricalOperation] = useState(false);
  const [action, setAction] = useState("status");
  const [service, setService] = useState("nginx");
  const [confirmation, setConfirmation] = useState("");
  const [error, setError] = useState("");
  // Raw exception text stays available (hover title) without being the primary message.
  const [errorDetail, setErrorDetail] = useState<{ message: string; detail: string } | null>(null);
  const [notice, setNotice] = useState("");
  const [confirmDeleteResult, setConfirmDeleteResult] = useState(false);
  const [ready, setReady] = useState(false);
  const stopped = useRef(false);
  const lock = useRef(false);
  const controller = useRef<AbortController | null>(null);
  const rows = record?.rows ?? [];

  useEffect(() => {
    if (focusHistoryResult.current && !historyOpen && !busy) {
      focusHistoryResult.current = false;
      reportHeading.current?.focus();
    }
  }, [historyOpen, busy, record?.id]);
  useEffect(() => {
    setOnlyIssues(false);
  }, [record?.id]);
  useEffect(() => {
    if (!notice) return;
    const timer = window.setTimeout(() => setNotice(""), 4000);
    return () => window.clearTimeout(timer);
  }, [notice]);

  const targetHosts = hosts.filter((h) => selected.includes(h.id));
  const connected = (hostId: number) =>
    useSessionStore
      .getState()
      .tabs.find((t) => t.kind === "ssh" && t.hostId === hostId && t.status === "open");
  const openHostIds = useMemo(
    () =>
      new Set(
        tabs
          .filter((t) => t.kind === "ssh" && t.status === "open" && t.hostId !== undefined)
          .map((t) => t.hostId!),
      ),
    [tabs],
  );
  const disconnectedCount = targetHosts.filter((host) => !openHostIds.has(host.id)).length;
  function planHint() {
    if (!targetHosts.length) return tr(en, "batch.pickTargets");
    if (targetHosts.length > 20) return tr(en, "batch.pleaseSelect120Servers");
    if (disconnectedCount) return tr(en, "batch.connectTargets", { count: disconnectedCount });
    if (!checks.length) return tr(en, "batch.pickChecks");
    return tr(en, "batch.reviewChecks");
  }
  const visibleHosts = hosts.filter(
    (h) =>
      (!group || h.group_name === group) &&
      (!onlyConnected || openHostIds.has(h.id)) &&
      `${h.alias} ${h.host} ${h.group_name}`.toLowerCase().includes(query.toLowerCase()),
  );
  const toggle = <T,>(values: T[], value: T) =>
    values.includes(value) ? values.filter((v) => v !== value) : [...values, value];
  const refresh = async () => {
    setHistory(await ipc.batchHistoryList());
    setHistoryVersion((v) => v + 1);
  };

  const clearCurrentInspection = () => {
    current.current = null;
    setRecord(null);
    setBaseline(undefined);
    setInspectionView("plan");
    setConfirmDeleteResult(false);
  };

  const clearCurrentOperation = () => {
    setOperation(null);
    setHistoricalOperation(false);
    setConfirmDeleteResult(false);
  };

  const handleHistoryChanged = (change: BatchHistoryChange) => {
    if (change.kind === "delete") {
      if (current.current?.id === change.id) clearCurrentInspection();
      if (baseline?.id === change.id) setBaseline(undefined);
      if (operation?.id === change.id) clearCurrentOperation();
    } else {
      if (!change.recordKind || change.recordKind === "inspection") clearCurrentInspection();
      if (!change.recordKind || change.recordKind === "operation") clearCurrentOperation();
    }
    void ipc
      .batchHistoryList()
      .then((list) => {
        setHistory(list);
        if (list.length === 0 && !busy) {
          if (current.current) clearCurrentInspection();
          if (operation && historicalOperation) clearCurrentOperation();
        }
      })
      .catch(() => {});
  };

  async function deleteCurrentResult() {
    const id = exportId;
    if (!id) return;
    setConfirmDeleteResult(false);
    await ipc.batchHistoryDelete(id);
    if (mode === "inspection" && current.current?.id === id) {
      clearCurrentInspection();
    } else if (mode === "operation" && operation?.id === id) {
      clearCurrentOperation();
    }
    await refresh();
    setNotice(tr(en, "batch.resultDeleted"));
  }

  useEffect(() => {
    let live = true;
    Promise.all([ipc.batchChecks(), ipc.hostList(), ipc.batchHistoryList()])
      .then(async ([c, h, list]) => {
        const recordId = initialRecordId ?? list.find((r) => r.kind === "inspection")?.id;
        const saved = recordId ? await ipc.batchHistoryGet(recordId) : null;
        const savedBaseline = saved?.kind === "inspection" ? await readBaseline(saved) : undefined;
        if (!live) return;
        setBaseline(savedBaseline);
        if (saved?.kind === "inspection" && saved.baselineId && !savedBaseline) {
          setNotice(tr(en, "batch.originalHistoricalBaselineCouldNot"));
        }
        setCatalog(c);
        setHosts(h);
        setHistory(list);
        if (saved?.kind === "inspection") {
          const restored = restore(saved);
          current.current = restored;
          setRecord(restored);
          setInspectionView("results");
          if (initialRecordId) focusHistoryResult.current = true;
        }
        setReady(true);
      })
      .catch((e) => {
        if (!live) return;
        const message = friendlyLoadError(e, en);
        setError(message);
        setErrorDetail({ message, detail: errMsg(e) });
      });
    return () => {
      live = false;
      stopped.current = true;
      controller.current?.abort();
    };
  }, [initialRecordId]);

  async function task(label: string, fn: () => Promise<void>) {
    if (lock.current) return;
    lock.current = true;
    stopped.current = false;
    setActivity(label);
    setStopping(false);
    setError("");
    setNotice("");
    controller.current = new AbortController();
    try {
      await fn();
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      lock.current = false;
      setActivity("");
    }
  }

  async function persist(next: Inspection) {
    current.current = next;
    setRecord(next);
    const bounded = snapshot(next);
    const pending = writes.current.catch(() => {}).then(() => ipc.batchHistorySave(bounded));
    writes.current = pending;
    await pending;
  }

  async function selectHistory(id: string) {
    const saved = await ipc.batchHistoryGet(id);
    const savedBaseline = saved.kind === "inspection" ? await readBaseline(saved) : undefined;
    setBaseline(savedBaseline);
    if (saved.kind === "inspection" && saved.baselineId && !savedBaseline) {
      setNotice(tr(en, "batch.originalHistoricalBaselineCouldNot"));
    }
    if (saved.kind === "inspection") {
      const restored = restore(saved);
      current.current = restored;
      setRecord(restored);
      setMode("inspection");
      setInspectionView("results");
    } else {
      setOperation(saved);
      setHistoricalOperation(true);
      setMode("operation");
    }
    focusHistoryResult.current = true;
    setHistoryOpen(false);
  }

  async function connectSelected() {
    if (!targetHosts.length || targetHosts.length > 20)
      throw new Error(tr(en, "batch.pleaseSelect120Servers"));
    await runQueue(
      targetHosts,
      () => stopped.current,
      async (h) => {
        setConnections((old) => ({
          ...old,
          [h.id]: tr(en, "batch.connectingAwaitingHostKeyVerificatio"),
        }));
        try {
          await connectHost(h, controller.current!.signal);
          setConnections((old) => ({ ...old, [h.id]: tr(en, "status.open") }));
        } catch (e) {
          setConnections((old) => ({ ...old, [h.id]: String(e) }));
        }
      },
    );
  }

  async function plan() {
    setChecks([]);
    const text = await batchChat(
      [
        {
          role: "system",
          content: tr(en, "batch.youAreAReadOnly", { value: JSON.stringify(catalog) }),
        },
        { role: "user", content: goal },
      ],
      controller.current!.signal,
    );
    setChecks(
      parseChecks(
        text,
        catalog.map((c) => c.id),
      ),
    );
  }

  async function execute(retry = false) {
    if (!retry && (!targetHosts.length || targetHosts.length > 20 || !checks.length)) {
      throw new Error(tr(en, "batch.pleaseSelect120Servers2"));
    }
    const jobs: Row[] = retry
      ? rows
          .filter((r) => ["失败", "已停止", "中断未知"].includes(r.state))
          .map((r) => ({
            ...r,
            sid: connected(r.hostId ?? -1)?.sessionId ?? "",
            state: "排队中",
            result: undefined,
            error: undefined,
          }))
      : targetHosts.flatMap((h) =>
          catalog
            .filter((c) => checks.includes(c.id))
            .map((c) => ({
              key: `${h.id}:${c.id}`,
              sid: connected(h.id)?.sessionId ?? "",
              hostId: h.id,
              host: h.alias,
              check: c,
              state: "排队中",
            })),
        );
    if (!jobs.length) return;
    const replacements = new Map(jobs.map((r) => [r.key, r]));
    const next: Inspection =
      retry && current.current
        ? {
            ...current.current,
            rows: current.current.rows.map((r) => replacements.get(r.key) ?? r),
            summary: "",
            findings: undefined,
            feedback: undefined,
            feedbackReason: undefined,
          }
        : {
            id: crypto.randomUUID(),
            kind: "inspection",
            createdAt: new Date().toISOString(),
            title: `${goal} · ${targetHosts.map((h) => h.alias).join(tr(en, "common.text"))}`.slice(0, 1000),
            rows: jobs,
            summary: "",
            baselineId: baseline?.id,
          };
    setInspectionView("results");
    if (window.matchMedia?.("(max-width: 1023px)").matches) setTargetsOpen(false);
    await persist(next);
    const update = async (key: string, patch: Partial<Row>) => {
      if (current.current)
        await persist({
          ...current.current,
          rows: current.current.rows.map((r) => (r.key === key ? { ...r, ...patch } : r)),
        });
    };
    await runQueue(
      jobs,
      () => stopped.current,
      async (row) => {
        try {
          await update(row.key, { state: "执行中" });
          if (
            !row.sid ||
            !useSessionStore
              .getState()
              .tabs.some((t) => t.sessionId === row.sid && t.kind === "ssh" && t.status === "open")
          ) {
            throw new Error(tr(en, "batch.disconnectedOrNotConnectedPlease"));
          }
          if (stopped.current) {
            await update(row.key, { state: "已停止" });
            return;
          }
          const result = await ipc.batchCheck(row.sid, row.check.id);
          await update(row.key, {
            state: result.code === 0 && !result.interrupted ? "完成" : "失败",
            result,
          });
        } catch (e) {
          try {
            await update(row.key, { state: "失败", error: String(e) });
          } catch (saveError) {
            stopped.current = true;
            setError(tr(en, "batch.failedToSaveResultsDispatch", { value: String(saveError) }));
          }
        }
      },
    );
    if (current.current)
      await persist({
        ...current.current,
        rows: current.current.rows.map((r) => (r.state === "排队中" ? { ...r, state: "已停止" } : r)),
      });
    await refresh();
  }

  async function analyze() {
    if (!current.current) return;
    const source = current.current;
    const data = source.rows.map((r, i) => ({
      evidence: `E${i + 1}`,
      server: r.host,
      check: formatCheckTitle(r.check, en),
      state: r.state,
      code: r.result?.code,
      error: r.error,
      output: r.result?.output.slice(0, 2000),
      truncated: r.result?.truncated || (r.result?.output.length ?? 0) > 2000,
      comparison: formatComparison(r, baseline, en),
    }));
    const text = await batchChat(
      [
        {
          role: "system",
          content: tr(en, "batch.youAreAReadOnly2"),
        },
        { role: "user", content: JSON.stringify(data) },
      ],
      controller.current!.signal,
    );
    const findings = parseFindings(text, source.rows);
    await persist({
      ...source,
      findings,
      summary: findings
        .map((f) => `### [${f.evidence}] ${formatFindingStatus(f.status, en)}\n${f.reason}`)
        .join("\n\n"),
      baselineId: baseline?.id,
      feedback: undefined,
      feedbackReason: undefined,
    });
    await refresh();
  }

  const [preparedDraft, setPreparedDraft] = useState<{
    action: string;
    service: string;
    hostIds: number[];
  } | null>(null);

  const operationMatchesDraft = useMemo(() => {
    if (!operation || historicalOperation) return true;
    if (!preparedDraft) return true;
    if (preparedDraft.action !== action || preparedDraft.service !== service.trim()) return false;
    const draftIds = targetHosts.map((h) => h.id).sort((a, b) => a - b);
    if (draftIds.length !== preparedDraft.hostIds.length) return false;
    return draftIds.every((id, idx) => id === preparedDraft.hostIds[idx]);
  }, [operation, historicalOperation, preparedDraft, action, service, targetHosts]);

  useEffect(() => {
    if (operation && !historicalOperation && !operationMatchesDraft) {
      setConfirmation("");
    }
  }, [operation, historicalOperation, operationMatchesDraft]);

  async function prepareOperation() {
    if (!targetHosts.length || targetHosts.length > 20)
      throw new Error(tr(en, "batch.pleaseSelect120Servers"));
    const sids = targetHosts.map((h) => {
      const tab = connected(h.id);
      if (!tab) throw new Error(tr(en, "batch.isNotConnectedPleaseConnect", { alias: h.alias }));
      return tab.sessionId;
    });
    const capturedDraft = {
      action,
      service: service.trim(),
      hostIds: targetHosts.map((h) => h.id).sort((a, b) => a - b),
    };
    setConfirmation("");
    try {
      setOperation(await ipc.batchOpsPrepare(sids, action, service));
      setPreparedDraft(capturedDraft);
      setHistoricalOperation(false);
      await refresh();
    } catch (e) {
      // Failed re-preview MUST invalidate any stale prior plan so it can never be executed by mistake.
      if (!historicalOperation) {
        setOperation(null);
        setPreparedDraft(null);
      }
      throw e;
    }
  }

  async function runOperation(rest: boolean) {
    if (!operation || historicalOperation) return;
    if (!operationMatchesDraft) {
      setConfirmation("");
      throw new Error(tr(en, "batch.planStaleRun"));
    }
    let next = operation;
    const expected = en ? (rest ? "CONTINUE" : "RUN CANARY") : rest ? "继续执行" : "执行首台";
    const backendExpected = rest ? "继续执行" : "执行首台";
    if (confirmation !== expected) throw new Error(tr(en, "batch.pleaseTypeToConfirm", { expected }));
    setConfirmation("");
    try {
      do {
        if (stopped.current) break;
        next = await ipc.batchOpsStep(next.id, next.outcomes.length, backendExpected);
        setOperation(next);
      } while (rest && next.state === "canary_ok" && !stopped.current);
    } catch (e) {
      setHistoricalOperation(true);
      const saved = await ipc.batchHistoryGet(next.id).catch(() => null);
      if (saved?.kind === "operation") setOperation(saved);
      throw e;
    } finally {
      await refresh();
    }
  }

  async function stop() {
    stopped.current = true;
    setStopping(true);
    controller.current?.abort();
    if (mode === "operation" && operation && !historicalOperation) {
      try {
        await ipc.batchOpsStop(operation.id);
      } catch (e) {
        setError(tr(en, "batch.stopRequestFailedFurtherDispatch", { error: String(e) }));
      }
    }
  }

  const jumpToEvidence = (num: number) => {
    setOnlyIssues(false);
    window.requestAnimationFrame(() => {
      const el = document.getElementById(`batch-evidence-${num}`) as HTMLDetailsElement | null;
      if (el) {
        el.open = true;
        el.querySelector("summary")?.focus({ preventScroll: true });
        el.scrollIntoView({ block: "nearest" });
      }
    });
  };

  const openNewInspection = () => {
    setHistoryOpen(false);
    setMode("inspection");
    setInspectionView("plan");
    setError("");
    setNotice("");
    window.requestAnimationFrame(() => goalInputRef.current?.focus());
  };

  const schedulePrefill = useMemo<BatchSchedulePrefill | null>(() => {
    const planTargets = selected.map(String);
    const planChecks = [...checks];
    const recTargets = [
      ...new Set(
        rows
          .map((r) => r.hostId)
          .filter((id): id is number => id !== undefined)
          .map(String),
      ),
    ];
    const recChecks = [...new Set(rows.map((r) => r.check.id))];
    const preferResults = inspectionView === "results" && rows.length > 0;
    const targetIds = preferResults
      ? recTargets.length
        ? recTargets
        : planTargets
      : planTargets.length
        ? planTargets
        : recTargets;
    const checkIds = preferResults
      ? recChecks.length
        ? recChecks
        : planChecks
      : planChecks.length
        ? planChecks
        : recChecks;
    if (!targetIds.length && !checkIds.length) return null;
    const rawName = preferResults ? record?.title || goal.trim() : goal.trim() || record?.title;
    return {
      name: rawName ? rawName.slice(0, 80) : undefined,
      actionKind: "batch_checks",
      targetKind: "ssh_hosts",
      targetIds,
      checkIds,
    };
  }, [selected, checks, rows, inspectionView, record?.title, goal]);

  const exportId = mode === "inspection" ? record?.id : operation?.id;
  const completed = rows.filter((r) => r.state === "完成").length;
  const finished = rows.filter((r) => !["排队中", "执行中"].includes(r.state)).length;
  const failed = rows.filter((r) => ["失败", "已停止", "中断未知"].includes(r.state)).length;
  const progressPct = rows.length ? Math.round((finished / rows.length) * 100) : 0;
  const findingByEv = useMemo(
    () => new Map((record?.findings ?? []).map((f) => [f.evidence, f])),
    [record?.findings],
  );
  const indexedRows = useMemo(
    () => rows.map((row, idx) => ({ row, idx, finding: findingByEv.get(`E${idx + 1}`) })),
    [rows, findingByEv],
  );
  const isIssue = (r: Row, f?: { status: string }) =>
    r.state !== "完成" || Boolean(r.result?.truncated) || (f !== undefined && f.status !== "正常");
  const issueCount = indexedRows.filter(({ row, finding }) => isIssue(row, finding)).length;
  const displayedRows = onlyIssues
    ? indexedRows.filter(({ row, finding }) => isIssue(row, finding))
    : indexedRows;

  return (
    <div
      ref={dialogRef}
      role="region"
      aria-label={tr(en, "batch.aiBatchInspection")}
      tabIndex={-1}
      className="ops-workspace conch-surface-canvas flex min-h-0 min-w-0 flex-1 flex-col text-sm outline-none"
    >
      <PageHeader
        title={tr(en, "batch.workspaceTitle")}
        icon={<Activity size={14} />}
        onBack={onClose}
        backLabel={tr(en, "common.close")}
        backDisabled={busy}
        tabs={
          <nav aria-label={tr(en, "batch.inspectionSections")} className="ui-header-tabs">
            <button
              type="button"
              className="ui-header-tab"
              disabled={busy}
              aria-pressed={!historyOpen && mode === "inspection"}
              onClick={() => {
                setHistoryOpen(false);
                setMode("inspection");
              }}
            >
              {tr(en, "batch.readOnlyInspection")}
            </button>
            <button
              type="button"
              className="ui-header-tab"
              disabled={busy}
              aria-pressed={!historyOpen && mode === "operation"}
              onClick={() => {
                setHistoryOpen(false);
                setMode("operation");
              }}
            >
              {tr(en, "batch.controlledOps")}
            </button>
            <button
              type="button"
              className="ui-header-tab"
              disabled={busy || !ready}
              aria-pressed={historyOpen}
              onClick={() => setHistoryOpen(true)}
            >
              {tr(en, "batch.history")}
            </button>
          </nav>
        }
        actions={
          <button
            type="button"
            disabled={busy || !ready}
            onClick={openNewInspection}
            className={
              !historyOpen && mode === "inspection" && inspectionView === "plan"
                ? "ui-btn ui-btn-secondary"
                : "ui-btn ui-btn-primary"
            }
          >
            <Plus size={13} aria-hidden="true" />
            {tr(en, "batch.newInspection")}
          </button>
        }
      />

      {busy && (
        <div className="flex shrink-0 items-center gap-2 border-b border-white/[0.09] bg-white/[0.04] px-5 py-2 text-xs text-neutral-100 backdrop-blur-md sm:px-6">
          <span
            aria-hidden="true"
            className="h-1.5 w-1.5 shrink-0 animate-pulse rounded-full bg-neutral-200"
          />
          <p role="status">{stopping ? tr(en, "batch.stopRequestedFinishingActiveChecks") : activity}</p>
        </div>
      )}

      {(error || notice) && (
        <div className="flex shrink-0 items-start justify-between gap-3 border-b border-white/[0.07] bg-white/[0.025] px-5 py-2.5 text-xs leading-5 backdrop-blur-md sm:px-6">
          <div className="min-w-0 flex-1 space-y-1">
            {error && (
              <p
                role="alert"
                className="flex items-start gap-2 break-words text-danger"
                title={errorDetail?.message === error ? errorDetail.detail : undefined}
              >
                <AlertCircle size={14} aria-hidden="true" className="mt-0.5 shrink-0" />
                <span className="min-w-0 flex-1">{error}</span>
              </p>
            )}
            {notice && (
              <p role="status" className="flex items-start gap-2 break-words text-ok">
                <CheckCircle2 size={14} aria-hidden="true" className="mt-0.5 shrink-0" />
                <span className="min-w-0 flex-1">{notice}</span>
              </p>
            )}
          </div>
          <button
            type="button"
            aria-label={tr(en, "common.close")}
            onClick={() => {
              setError("");
              setErrorDetail(null);
              setNotice("");
            }}
            className="ui-icon-btn ui-icon-btn-sm shrink-0"
          >
            <X size={13} aria-hidden="true" />
          </button>
        </div>
      )}

      <div className="flex min-h-0 flex-1 flex-col lg:flex-row">
        {!historyOpen && (
          <details
            open={targetsOpen}
            onToggle={(e) => setTargetsOpen(e.currentTarget.open)}
            className="bg-sidebar group max-h-[46vh] shrink-0 overflow-y-auto border-b border-white/[0.08] lg:max-h-none lg:w-72 lg:border-r lg:border-b-0"
          >
            <summary className="flex cursor-pointer list-none items-center gap-2 border-b border-white/[0.06] px-3.5 py-2 text-[11px] font-semibold uppercase tracking-wider text-neutral-300 transition-colors hover:bg-white/[0.03] lg:px-4 lg:py-3 [&::-webkit-details-marker]:hidden">
              <Server size={13} aria-hidden="true" className="text-neutral-400" />
              {(mode === "inspection" && inspectionView === "results") || (mode === "operation" && operation)
                ? tr(en, "batch.targetsForNewTask")
                : tr(en, "batch.targetServers")}
              <span className="ml-auto rounded-full border border-white/[0.12] bg-white/[0.06] px-2 py-0.5 font-mono text-[10px] font-medium tabular-nums text-neutral-200">
                {targetHosts.length} / 20
              </span>
              <ChevronDown
                size={13}
                aria-hidden="true"
                className="text-weak transition-transform group-open:rotate-180"
              />
            </summary>
            <fieldset disabled={busy || !ready} className="min-w-0 space-y-2 p-2.5 lg:space-y-2.5 lg:p-3.5">
              <legend className="sr-only">{tr(en, "batch.selectTargetServers")}</legend>
              <div className="flex flex-wrap items-center gap-1.5 lg:flex-col lg:items-stretch">
                <div className="relative min-w-[160px] flex-1 lg:min-w-0">
                  <Search
                    size={13}
                    aria-hidden="true"
                    className="pointer-events-none absolute top-1/2 left-2.5 -translate-y-1/2 text-weak"
                  />
                  <input
                    aria-label={tr(en, "batch.searchServers")}
                    placeholder={tr(en, "batch.hostAliasAddress")}
                    className={`${field} py-1.5 pl-8 text-xs`}
                    value={query}
                    onChange={(e) => setQuery(e.target.value)}
                  />
                </div>
                <div className="flex min-w-[200px] flex-1 items-center gap-1.5 lg:min-w-0 lg:flex-initial">
                  <Select
                    aria-label={tr(en, "batch.serverGroup")}
                    className="min-w-0 flex-1"
                    value={group}
                    onValueChange={setGroup}
                    disabled={busy || !ready}
                    options={[
                      { value: "", label: tr(en, "batch.allGroups") },
                      ...[...new Set(hosts.map((h) => h.group_name).filter(Boolean))].map((g) => ({
                        value: g,
                        label: g,
                      })),
                    ]}
                  />
                  <button
                    type="button"
                    aria-pressed={onlyConnected}
                    onClick={() => setOnlyConnected((v) => !v)}
                    className={`shrink-0 rounded-lg border px-2 py-1.5 text-[11px] transition-colors ${onlyConnected ? "border-ok/40 bg-ok/15 text-ok" : "border-white/[0.08] bg-white/[0.03] text-weak hover:text-neutral-200"}`}
                  >
                    {tr(en, "batch.online", { size: openHostIds.size })}
                  </button>
                </div>
              </div>
              <div className="flex flex-wrap items-center justify-between gap-1.5 border-b border-white/[0.06] pb-1.5 text-[11px]">
                <button
                  type="button"
                  className="rounded-md px-1.5 py-0.5 text-neutral-200 transition-colors hover:bg-white/[0.08] hover:text-white disabled:opacity-40"
                  onClick={() =>
                    setSelected([...new Set([...selected, ...visibleHosts.map((h) => h.id)])].slice(0, 20))
                  }
                >
                  {tr(en, "batch.selectFilteredMax20")}
                </button>
                <button
                  type="button"
                  className="rounded-md px-1.5 py-0.5 text-weak transition-colors hover:bg-white/[0.06] hover:text-neutral-200 disabled:opacity-40"
                  onClick={() => setSelected([])}
                >
                  {tr(en, "batch.clear")}
                </button>
              </div>
              {!ready && !error && (
                <p className="py-3 text-xs text-weak">{tr(en, "batch.loadingHostsAndCheckCatalog")}</p>
              )}
              {ready && !hosts.length && (
                <p className="rounded-lg border border-dashed border-white/[0.1] bg-white/[0.02] px-3 py-5 text-center text-xs leading-5 text-weak">
                  {tr(en, "batch.noHostsYetAddA")}
                </p>
              )}
              {ready && hosts.length > 0 && !visibleHosts.length && (
                <p className="rounded-lg border border-dashed border-white/[0.08] bg-white/[0.02] py-5 text-center text-xs text-weak">
                  {tr(en, "batch.noMatchingServers")}
                </p>
              )}
              <div className="max-h-56 divide-y divide-edge overflow-y-auto lg:max-h-[calc(100vh-418px)]">
                {visibleHosts.map((h) => {
                  const open = openHostIds.has(h.id);
                  const isChecked = selected.includes(h.id);
                  const env = getHostEnv(h.id);
                  const envMeta = env ? HOST_ENV_META[env] : null;
                  return (
                    <label
                      key={h.id}
                      className={`flex cursor-pointer items-start gap-2.5 px-1 py-2 transition-colors ${isChecked ? "bg-accent/10" : "hover:bg-white/[0.04]"}`}
                    >
                      <input
                        type="checkbox"
                        aria-label={h.alias}
                        className="mt-0.5 shrink-0"
                        checked={isChecked}
                        disabled={!isChecked && selected.length >= 20}
                        onChange={() => setSelected(toggle(selected, h.id))}
                      />
                      <span className="min-w-0 flex-1">
                        <span className="flex flex-wrap items-center justify-between gap-1 text-xs">
                          <span className="flex min-w-0 items-center gap-1.5">
                            <span className="break-all font-medium text-neutral-100">{h.alias}</span>
                            {envMeta && (
                              <span
                                className={`shrink-0 rounded border px-1 py-px font-mono text-[9.5px] font-semibold uppercase leading-tight ${envMeta.badgeClass}`}
                              >
                                {envMeta.label}
                              </span>
                            )}
                          </span>
                          <span
                            className={`inline-flex items-center gap-1 text-[11px] ${open ? "text-ok" : "text-weak"}`}
                          >
                            <span
                              aria-hidden="true"
                              className={`h-1.5 w-1.5 rounded-full ${open ? "bg-ok" : "bg-neutral-500"}`}
                            />
                            {open ? tr(en, "status.open") : tr(en, "batch.offline")}
                          </span>
                        </span>
                        <span className="mt-1 block break-all font-mono text-[11px] text-neutral-400">
                          {h.username}@{h.host}:{h.port}
                        </span>
                        {!open && connections[h.id] && (
                          <span className="mt-1 block break-words text-[11px] text-warn">
                            {connections[h.id]}
                          </span>
                        )}
                      </span>
                    </label>
                  );
                })}
              </div>
              <button
                type="button"
                className={`${btnSecondary} w-full py-2 font-medium`}
                disabled={!targetHosts.length}
                onClick={() =>
                  void task(tr(en, "batch.connectingSelectedServersVerifyHost"), connectSelected)
                }
              >
                <Plug size={13} aria-hidden="true" />
                {tr(en, "batch.connectSelectedServers")}
              </button>
            </fieldset>
          </details>
        )}

        <main className="flex min-h-0 min-w-0 flex-1 flex-col bg-transparent">
          <BatchHistory
            active={historyOpen}
            busy={busy}
            refreshVersion={historyVersion}
            onSelect={(id) => void task(tr(en, "batch.loadingHistoryRecord"), () => selectHistory(id))}
            onChanged={handleHistoryChanged}
          />

          {!historyOpen &&
            (mode === "inspection" ? (
              <>
                <div className="flex shrink-0 flex-wrap items-center justify-between gap-2 border-b border-edge px-4 py-2">
                  <div
                    className="inline-flex items-center gap-1"
                    role="group"
                    aria-label={tr(en, "batch.inspectionView")}
                  >
                    <button
                      type="button"
                      className={`rounded-md px-3 py-1 text-xs transition-colors ${inspectionView === "plan" ? "bg-white/[0.12] font-medium text-white" : "text-weak hover:text-neutral-200"} disabled:opacity-40`}
                      disabled={busy}
                      aria-pressed={inspectionView === "plan"}
                      onClick={() => setInspectionView("plan")}
                    >
                      {tr(en, "batch.checkPlan")}
                    </button>
                    <button
                      type="button"
                      className={`rounded-md px-3 py-1 text-xs transition-colors ${inspectionView === "results" ? "bg-white/[0.12] font-medium text-white" : "text-weak hover:text-neutral-200"} disabled:opacity-40`}
                      disabled={busy || !record}
                      aria-pressed={inspectionView === "results"}
                      onClick={() => setInspectionView("results")}
                    >
                      {tr(en, "batch.results")}
                    </button>
                  </div>
                  <div className="flex flex-wrap items-center gap-2">
                    {inspectionView === "results" && (
                      <span className="text-xs tabular-nums text-weak">
                        {tr(en, "batch.finished", { finished, count: rows.length })}
                      </span>
                    )}
                    {onSaveAsSchedule && schedulePrefill && (
                      <button
                        type="button"
                        className={btnLuminous}
                        disabled={busy}
                        onClick={() => onSaveAsSchedule(schedulePrefill)}
                      >
                        <CalendarClock size={13} aria-hidden="true" />
                        {tr(en, "batch.saveAsScheduledTask")}
                      </button>
                    )}
                    {inspectionView === "results" && record && (
                      <button
                        type="button"
                        className="ui-btn ui-btn-danger"
                        disabled={busy}
                        onClick={() => setConfirmDeleteResult(true)}
                      >
                        <Trash2 size={13} aria-hidden="true" />
                        {tr(en, "batch.deleteResult")}
                      </button>
                    )}
                  </div>
                </div>

                <div className="min-h-0 flex-1 overflow-y-auto px-5 py-4 sm:px-6">
                  {inspectionView === "plan" ? (
                    <section aria-label={tr(en, "batch.checkPlan")} className="mx-auto max-w-4xl space-y-5">
                      <fieldset disabled={busy || !ready} className="min-w-0">
                        <legend className="sr-only">{tr(en, "batch.confirmChecksCommands")}</legend>
                        <div className="flex flex-wrap items-center justify-between gap-2 border-b border-edge pb-2">
                          <h3 className="text-xs font-medium text-neutral-200">
                            {tr(en, "batch.confirmChecksCommands")}
                          </h3>
                          <div className="flex items-center gap-2">
                            {catalog.length > 1 && (
                              <>
                                <button
                                  type="button"
                                  className="rounded-md px-2 py-0.5 text-[11px] text-neutral-200 transition-colors hover:bg-white/[0.08] hover:text-white"
                                  onClick={() => setChecks(catalog.map((c) => c.id))}
                                >
                                  {tr(en, "batch.selectAll")}
                                </button>
                                <button
                                  type="button"
                                  className="rounded-md px-2 py-0.5 text-[11px] text-weak transition-colors hover:bg-white/[0.06] hover:text-neutral-200"
                                  onClick={() => setChecks([])}
                                >
                                  {tr(en, "common.clear")}
                                </button>
                              </>
                            )}
                            <span className="text-xs tabular-nums text-weak">
                              {tr(en, "batch.selected", { count: checks.length, count2: catalog.length })}
                            </span>
                          </div>
                        </div>
                        <div className="divide-y divide-edge border-b border-edge">
                          {catalog.map((c) => {
                            const active = checks.includes(c.id);
                            return (
                              <label
                                key={c.id}
                                className={`flex min-h-10 cursor-pointer items-center gap-3 px-2 py-2 transition-colors ${active ? "bg-accent/10" : "hover:bg-panel"}`}
                              >
                                <input
                                  type="checkbox"
                                  className="shrink-0"
                                  checked={active}
                                  onChange={() => setChecks(toggle(checks, c.id))}
                                />
                                <span className="grid min-w-0 flex-1 grid-cols-[minmax(90px,30%)_1fr] items-center gap-3">
                                  <span className="block text-xs font-medium text-neutral-100">
                                    {formatCheckTitle(c, en)}
                                  </span>
                                  <code className="break-all font-mono text-xs leading-relaxed text-neutral-300">
                                    {c.command}
                                  </code>
                                </span>
                              </label>
                            );
                          })}
                        </div>
                      </fieldset>

                      <div className="space-y-2 rounded-lg border border-edge bg-panel/60 p-3.5">
                        <div className="flex flex-wrap items-center justify-between gap-2">
                          <label
                            htmlFor="batch-inspection-goal"
                            className="text-xs font-medium text-neutral-300"
                          >
                            {tr(en, "batch.inspectionGoal")}
                          </label>
                          <button
                            type="button"
                            className="ui-btn ui-btn-secondary ui-btn-sm"
                            disabled={busy || !ready || !goal.trim()}
                            onClick={() => void task(tr(en, "batch.generatingCheckPlan"), plan)}
                          >
                            {tr(en, "batch.aiGeneratePlan")}
                          </button>
                        </div>
                        <textarea
                          ref={goalInputRef}
                          id="batch-inspection-goal"
                          aria-label={tr(en, "batch.inspectionGoal")}
                          className={`${field} min-h-12 resize-y leading-relaxed`}
                          maxLength={2000}
                          disabled={busy}
                          value={goal}
                          onChange={(e) => setGoal(e.target.value)}
                        />
                        <div className="flex flex-wrap items-center gap-1.5">
                          {GOAL_PRESETS.map((preset) => (
                            <button
                              key={preset.label}
                              type="button"
                              disabled={busy}
                              onClick={() => setGoal(en ? preset.valueEn : preset.value)}
                              className="rounded-md border border-edge bg-bg px-2 py-0.5 text-[11px] text-neutral-300 transition-colors hover:border-white/20 hover:text-white disabled:opacity-40"
                            >
                              {en ? preset.labelEn : preset.label}
                            </button>
                          ))}
                        </div>
                      </div>
                    </section>
                  ) : (
                    <section
                      aria-label={tr(en, "batch.inspectionResults")}
                      className="mx-auto max-w-4xl space-y-5"
                    >
                      <div className="flex flex-wrap items-center justify-between gap-2">
                        <h3
                          ref={reportHeading}
                          tabIndex={-1}
                          className="break-words text-base font-semibold text-neutral-100 outline-none"
                        >
                          {record?.title || tr(en, "batch.inspectionResults")}
                        </h3>
                        <span className="rounded-full border border-white/[0.09] bg-white/[0.04] px-3 py-1 font-mono text-[11px] tabular-nums text-neutral-300">
                          {tr(en, "batch.doneFailedVerify", { completed, failed })}
                        </span>
                      </div>

                      {rows.length > 0 && record && (
                        <>
                          <div className="conch-glass-card space-y-4 rounded-lg p-4">
                            <div className="grid grid-cols-3 divide-x divide-white/[0.07]">
                              <div className="pr-4">
                                <span className="block text-[11px] text-weak">
                                  {tr(en, "batch.totalChecks")}
                                </span>
                                <span className="mt-1 block font-mono text-xl font-semibold tabular-nums text-neutral-100">
                                  {rows.length}
                                </span>
                              </div>
                              <div className="px-4">
                                <span className="block text-[11px] text-weak">
                                  {tr(en, "batch.completed")}
                                </span>
                                <span className="mt-1 block font-mono text-xl font-semibold tabular-nums text-ok">
                                  {completed}
                                </span>
                              </div>
                              <div className="pl-4">
                                <span className="block text-[11px] text-weak">
                                  {tr(en, "batch.failedVerify")}
                                </span>
                                <span
                                  className={`mt-1 block font-mono text-xl font-semibold tabular-nums ${failed > 0 ? "text-warn" : "text-neutral-300"}`}
                                >
                                  {failed}
                                </span>
                              </div>
                            </div>
                            <div className="space-y-1.5">
                              <div className="flex flex-wrap items-center justify-between gap-2 text-xs tabular-nums">
                                <span className="text-neutral-300">
                                  {tr(en, "batch.finished2", { finished, count: rows.length })}
                                </span>
                                <span className="font-mono text-[11px] text-neutral-300">{progressPct}%</span>
                              </div>
                              <progress
                                aria-label={tr(en, "batch.inspectionProgress")}
                                className="block h-1.5 w-full appearance-none overflow-hidden rounded-full bg-white/[0.07] accent-neutral-300 [&::-moz-progress-bar]:rounded-full [&::-moz-progress-bar]:bg-neutral-300 [&::-webkit-progress-bar]:rounded-full [&::-webkit-progress-bar]:bg-white/[0.07] [&::-webkit-progress-value]:rounded-full [&::-webkit-progress-value]:bg-neutral-300 [&::-webkit-progress-value]:transition-all"
                                value={finished}
                                max={rows.length}
                              />
                            </div>
                            <div className="flex flex-wrap items-end justify-between gap-3 border-t border-white/[0.06] pt-4">
                              <label className="min-w-48 flex-1 text-xs font-medium text-neutral-300">
                                {tr(en, "batch.compareBaseline")}
                                <Select
                                  aria-label={tr(en, "batch.historicalBaseline")}
                                  className="mt-1.5 w-full"
                                  disabled={busy}
                                  value={baseline?.id ?? ""}
                                  onValueChange={(id) => {
                                    if (!id) {
                                      setBaseline(undefined);
                                      return;
                                    }
                                    void task(tr(en, "batch.loadingBaseline"), async () => {
                                      const b = await ipc.batchHistoryGet(id);
                                      if (b.kind === "inspection") setBaseline(restore(b));
                                    });
                                  }}
                                  options={[
                                    { value: "", label: tr(en, "batch.noComparison") },
                                    ...history
                                      .filter(
                                        (h) =>
                                          h.kind === "inspection" &&
                                          h.id !== record?.id &&
                                          h.createdAt < (record?.createdAt ?? "~"),
                                      )
                                      .map((h) => ({
                                        value: h.id,
                                        label: `${new Date(h.createdAt).toLocaleString()} · ${h.title}`,
                                      })),
                                  ]}
                                />
                              </label>
                              <div className="flex flex-wrap gap-2">
                                <button
                                  type="button"
                                  className={btnSecondary}
                                  disabled={busy || !failed}
                                  onClick={() =>
                                    void task(tr(en, "batch.retryingUnfinishedChecks"), () => execute(true))
                                  }
                                >
                                  <RotateCcw size={13} aria-hidden="true" />
                                  {tr(en, "batch.retryFailedSkipped")}
                                </button>
                                <button
                                  type="button"
                                  className={btnLuminous}
                                  disabled={busy}
                                  onClick={() => void task(tr(en, "batch.generatingAiSummary"), analyze)}
                                >
                                  <Bot size={13} aria-hidden="true" />
                                  {tr(en, "batch.sendResultsForAiSummary")}
                                </button>
                              </div>
                            </div>
                          </div>

                          <BatchHealthMatrix
                            record={record}
                            baseline={baseline}
                            busy={busy}
                            onDiagnose={onDiagnose}
                            onJumpToEvidence={jumpToEvidence}
                          />

                          <div className="conch-glass-card overflow-hidden rounded-lg">
                            {rows.length > 1 && (
                              <div className="flex flex-wrap items-center justify-between gap-2 border-b border-white/[0.06] bg-white/[0.015] px-4 py-2.5 text-xs">
                                <span className="flex items-center gap-1.5 font-medium text-neutral-300">
                                  <Filter size={12} aria-hidden="true" className="text-weak" />
                                  {tr(en, "batch.evidenceDetails", {
                                    count: displayedRows.length,
                                    count2: rows.length,
                                  })}
                                </span>
                                <div className="flex items-center gap-1.5">
                                  <button
                                    type="button"
                                    aria-pressed={!onlyIssues}
                                    onClick={() => setOnlyIssues(false)}
                                    className={`rounded-md px-2 py-0.5 text-[11px] transition-colors ${!onlyIssues ? "bg-white/[0.12] font-medium text-white" : "text-weak hover:text-neutral-200"}`}
                                  >
                                    {tr(en, "common.all")}
                                  </button>
                                  <button
                                    type="button"
                                    aria-pressed={onlyIssues}
                                    disabled={issueCount === 0}
                                    onClick={() => setOnlyIssues(true)}
                                    className={`rounded-md px-2 py-0.5 text-[11px] transition-colors disabled:opacity-40 ${onlyIssues ? "bg-danger/15 font-medium text-danger" : "text-weak hover:text-neutral-200"}`}
                                  >
                                    {tr(en, "batch.issuesVerify", { issueCount })}
                                  </button>
                                </div>
                              </div>
                            )}
                            <div className="divide-y divide-white/[0.06]">
                              {displayedRows.map(({ row: r, idx: i, finding }) => {
                                const [pillCls, dotCls] = STATE_STYLE[r.state];
                                return (
                                  <details
                                    id={`batch-evidence-${i + 1}`}
                                    key={r.key}
                                    className="group transition-colors open:bg-white/[0.025]"
                                  >
                                    <summary className="flex cursor-pointer list-none items-center gap-2.5 px-4 py-3 text-xs transition-colors hover:bg-white/[0.03] [&::-webkit-details-marker]:hidden">
                                      <ChevronRight
                                        size={13}
                                        aria-hidden="true"
                                        className="shrink-0 text-weak transition-transform group-open:rotate-90"
                                      />
                                      <span className="shrink-0 rounded border border-white/[0.12] bg-white/[0.06] px-1.5 py-0.5 font-mono text-[10px] font-medium text-neutral-200">
                                        [E{i + 1}]
                                      </span>
                                      <span className="flex min-w-0 flex-1 flex-wrap items-center gap-x-2 gap-y-1 break-words text-xs text-neutral-100">
                                        {r.host} · {formatCheckTitle(r.check, en)} ·{" "}
                                        <span
                                          className={`inline-flex items-center gap-1 rounded-full border px-2 py-0.5 text-[10px] font-medium leading-none ${pillCls}`}
                                        >
                                          <span
                                            aria-hidden="true"
                                            className={`h-1.5 w-1.5 rounded-full ${dotCls}`}
                                          />
                                          {formatRowState(r.state, en)}
                                        </span>
                                      </span>
                                      {r.result && (
                                        <span className="shrink-0 font-mono text-[10.5px] tabular-nums text-weak">
                                          {en
                                            ? `Exit ${r.result.code ?? "unknown"}`
                                            : `退出码 ${r.result.code ?? "未知"}`}
                                        </span>
                                      )}
                                    </summary>
                                    <div className="space-y-2.5 border-t border-white/[0.05] bg-black/25 px-4 py-3.5">
                                      <p className="text-xs leading-5 text-weak">{formatMetrics(r, en)}</p>
                                      {baseline && (
                                        <p className="rounded-lg border border-white/[0.1] bg-white/[0.04] px-3 py-1.5 text-xs text-neutral-200">
                                          {formatComparison(r, baseline, en)}
                                        </p>
                                      )}
                                      <pre className="max-h-64 overflow-auto whitespace-pre-wrap break-all rounded-lg border border-white/[0.06] bg-black/35 p-3 font-mono text-[11px] leading-relaxed text-neutral-200">
                                        {formatRowError(r.error, en) ||
                                          r.result?.output ||
                                          tr(en, "batch.noOutput")}
                                      </pre>
                                      {r.result?.truncated && (
                                        <p className="flex items-center gap-1.5 text-xs text-warn">
                                          <AlertTriangle size={13} aria-hidden="true" />
                                          {tr(en, "batch.outputTruncatedCannotConfirmHealthy")}
                                        </p>
                                      )}
                                      {onDiagnose &&
                                        r.hostId !== undefined &&
                                        !["排队中", "执行中", "已停止"].includes(r.state) && (
                                          <div className="pt-0.5">
                                            <button
                                              type="button"
                                              className={btnSecondary}
                                              disabled={busy}
                                              onClick={() =>
                                                onDiagnose({
                                                  recordId: record.id,
                                                  number: `E${i + 1}`,
                                                  createdAt: record.createdAt,
                                                  row: r,
                                                  finding,
                                                })
                                              }
                                            >
                                              <Crosshair size={13} aria-hidden="true" />
                                              {tr(en, "batch.diagnoseService")}
                                            </button>
                                          </div>
                                        )}
                                    </div>
                                  </details>
                                );
                              })}
                            </div>
                          </div>
                        </>
                      )}

                      {!rows.length && !record?.summary && (
                        <div className="conch-glass-card rounded-lg border-dashed py-10 text-center text-xs text-weak">
                          {tr(en, "batch.noInspectionResultsToDisplay")}
                        </div>
                      )}

                      {record?.summary && (
                        <section
                          aria-label={tr(en, "batch.aiSummary")}
                          className="conch-glass-card rounded-lg border-white/[0.12] p-4"
                        >
                          <div className="mb-3.5 flex items-center gap-2 border-b border-white/[0.06] pb-3">
                            <Bot size={14} className="shrink-0 text-weak" aria-hidden="true" />
                            <h4 className="text-xs font-semibold tracking-wider text-neutral-100 uppercase">
                              {tr(en, "batch.aiSummary")}
                            </h4>
                          </div>
                          {record.findings && record.findings.length > 0 && (
                            <div className="mb-4 flex flex-wrap gap-2">
                              {record.findings.map((f) => (
                                <button
                                  key={f.evidence}
                                  type="button"
                                  className={`inline-flex items-center gap-1.5 rounded-lg border px-2.5 py-1 font-mono text-[11px] font-medium transition-colors ${findingPillClass(f.status)}`}
                                  onClick={() => jumpToEvidence(Number(f.evidence.slice(1)))}
                                >
                                  {en
                                    ? `Evidence ${f.evidence} · ${formatFindingStatus(f.status, true)}`
                                    : `查看证据 ${f.evidence} · ${f.status}`}
                                </button>
                              ))}
                            </div>
                          )}
                          <SummaryBlock
                            text={record.summary}
                            feedback={record.feedback}
                            feedbackReason={record.feedbackReason}
                            onFeedback={
                              busy
                                ? undefined
                                : (value, reason) =>
                                    void task(tr(en, "batch.savingFeedback"), async () => {
                                      if (current.current) {
                                        await persist({
                                          ...current.current,
                                          feedback:
                                            reason === undefined && current.current.feedback === value
                                              ? undefined
                                              : value,
                                          feedbackReason: reason ?? current.current.feedbackReason,
                                        });
                                      }
                                    })
                            }
                          />
                        </section>
                      )}
                    </section>
                  )}
                </div>
              </>
            ) : (
              <section
                className="min-h-0 flex-1 overflow-y-auto px-5 py-4 sm:px-6"
                aria-label={tr(en, "batch.controlledOps")}
              >
                <div className="mx-auto max-w-4xl space-y-4">
                  <div className="conch-glass-card space-y-4 rounded-lg p-4">
                    <div className="space-y-2.5">
                      <h3
                        ref={reportHeading}
                        tabIndex={-1}
                        className="flex items-center gap-2 text-xs font-semibold tracking-wider text-neutral-100 uppercase outline-none"
                      >
                        <ShieldCheck size={14} aria-hidden="true" className="text-weak" />
                        {tr(en, "batch.previewStagedRollout")}
                      </h3>
                      <div className="flex items-start gap-2 rounded-lg border border-warn/25 bg-warn/[0.07] px-3 py-2 text-xs text-warn">
                        <AlertTriangle size={14} aria-hidden="true" className="mt-0.5 shrink-0" />
                        <span>{tr(en, "batch.linuxSystemdOnlyRunsOn")}</span>
                      </div>
                    </div>
                    <fieldset disabled={busy} className="grid gap-4 sm:grid-cols-2">
                      <label className="block text-xs font-medium text-neutral-300">
                        {tr(en, "batch.operationTemplate")}
                        <Select
                          aria-label={tr(en, "batch.operationTemplate2")}
                          className="mt-1.5 w-full"
                          value={action}
                          onValueChange={setAction}
                          disabled={busy}
                          options={[
                            {
                              value: "status",
                              label: tr(en, "batch.checkServiceStatusReadOnly"),
                            },
                            {
                              value: "logs",
                              label: tr(en, "batch.viewLast100ServiceLogs"),
                            },
                            {
                              value: "restart",
                              label: tr(en, "batch.restartServiceRisky"),
                            },
                          ]}
                        />
                      </label>
                      <label className="block text-xs font-medium text-neutral-300">
                        {tr(en, "batch.serviceName")}
                        <input
                          aria-label={tr(en, "batch.serviceName")}
                          className={`${field} mt-1.5 font-mono`}
                          maxLength={128}
                          value={service}
                          onChange={(e) => setService(e.target.value)}
                        />
                      </label>
                      <button
                        type="button"
                        className={`${btnLuminous} justify-self-start sm:col-span-2`}
                        disabled={!ready || !targetHosts.length}
                        onClick={() =>
                          void task(tr(en, "batch.generatingOperationPreview"), prepareOperation)
                        }
                      >
                        <Terminal size={13} aria-hidden="true" />
                        {tr(en, "batch.previewNewTaskDryRun")}
                      </button>
                    </fieldset>
                  </div>

                  {operation && (
                    <div className="conch-glass-card space-y-4 rounded-lg p-4">
                      <div className="flex flex-wrap items-start justify-between gap-2 border-b border-white/[0.06] pb-3.5">
                        <h4 className="break-words text-sm font-semibold text-neutral-100">
                          {operation.title}
                        </h4>
                        <div className="flex items-center gap-2">
                          <span className="rounded-full border border-white/[0.12] bg-white/[0.06] px-2.5 py-0.5 font-mono text-[11px] text-neutral-200">
                            {tr(en, "batch.status", { state: operation.state })}
                          </span>
                          {historicalOperation && (
                            <button
                              type="button"
                              className="ui-btn ui-btn-danger ui-btn-sm"
                              disabled={busy}
                              onClick={() => setConfirmDeleteResult(true)}
                            >
                              <Trash2 size={12} aria-hidden="true" />
                              {tr(en, "batch.deleteResult")}
                            </button>
                          )}
                        </div>
                      </div>
                      <div className="space-y-1.5">
                        <span className="text-[11px] font-medium text-weak">
                          {tr(en, "batch.commandPreview")}
                        </span>
                        <pre className="overflow-auto whitespace-pre-wrap break-all rounded-lg border border-white/[0.06] bg-black/35 p-3 font-mono text-xs text-neutral-200">
                          {operation.command}
                        </pre>
                      </div>
                      <div className="space-y-2">
                        <span className="text-[11px] font-medium text-weak">
                          {tr(en, "batch.executionQueueCanaryOrder")}
                        </span>
                        <ol className="flex flex-wrap gap-2 text-xs">
                          {operation.targets.map((t, i) => {
                            const matchedHost =
                              hosts.find((h) => h.id === t.hostId) ??
                              hosts.find(
                                (h) =>
                                  h.alias === t.label ||
                                  t.label.startsWith(`${h.alias} `) ||
                                  `${h.username}@${h.host}` === t.label,
                              );
                            const tEnv = getHostEnv(t.hostId ?? matchedHost?.id);
                            const tEnvMeta = tEnv ? HOST_ENV_META[tEnv] : null;
                            return (
                              <li
                                key={t.sid}
                                className={`inline-flex items-center gap-1.5 rounded-lg border px-2.5 py-1 ${i === 0 ? "border-white/[0.22] bg-white/[0.09] text-white" : "border-white/[0.08] bg-white/[0.03] text-neutral-300"}`}
                              >
                                <span
                                  aria-hidden="true"
                                  className="rounded bg-white/[0.08] px-1 py-0.5 font-mono text-[10px] text-neutral-200"
                                >
                                  {String(i + 1).padStart(2, "0")}
                                </span>
                                {tEnvMeta && (
                                  <span
                                    className={`rounded border px-1 py-px font-mono text-[9.5px] font-semibold uppercase leading-tight ${tEnvMeta.badgeClass}`}
                                  >
                                    {tEnvMeta.label}
                                  </span>
                                )}
                                {t.label}
                                {i === 0 ? tr(en, "batch.canary") : ""}
                              </li>
                            );
                          })}
                        </ol>
                      </div>
                      {historicalOperation ? (
                        <p className="flex items-start gap-2 rounded-lg border border-warn/25 bg-warn/[0.07] px-3 py-2 text-xs leading-5 text-warn">
                          <AlertTriangle size={14} aria-hidden="true" className="mt-0.5 shrink-0" />
                          <span>{tr(en, "batch.historicalOperationsAreReadOnly")}</span>
                        </p>
                      ) : (
                        <div className="space-y-3 border-t border-white/[0.06] pt-4">
                          {!operationMatchesDraft && (
                            <p
                              role="alert"
                              className="flex items-start gap-2 rounded-lg border border-warn/30 bg-warn/10 px-3 py-2 text-xs leading-5 text-warn"
                            >
                              <AlertTriangle size={14} aria-hidden="true" className="mt-0.5 shrink-0" />
                              <span>{tr(en, "batch.planStaleConfirm")}</span>
                            </p>
                          )}
                          <label className="block text-xs font-medium text-neutral-200">
                            {en
                              ? `Type "${operation.outcomes.length === 0 ? "RUN CANARY" : "CONTINUE"}" to confirm`
                              : `输入“${operation.outcomes.length === 0 ? "执行首台" : "继续执行"}”确认`}
                            <input
                              aria-label={tr(en, "batch.operationConfirmationText")}
                              className={`${field} mt-1.5 sm:max-w-80`}
                              disabled={busy || !operationMatchesDraft}
                              value={confirmation}
                              onChange={(e) => setConfirmation(e.target.value)}
                            />
                          </label>
                          <div className="flex flex-wrap items-center gap-2">
                            {operation.state === "ready" && (
                              <button
                                type="button"
                                className={btnPrimary}
                                disabled={
                                  busy || !operationMatchesDraft || confirmation !== tr(en, "batch.runCanary")
                                }
                                onClick={() =>
                                  void task(tr(en, "batch.runningCanaryHost"), () => runOperation(false))
                                }
                              >
                                <Play size={12} aria-hidden="true" />
                                {tr(en, "batch.confirmRunCanary")}
                              </button>
                            )}
                            {operation.state === "canary_ok" && (
                              <button
                                type="button"
                                className={btnPrimary}
                                disabled={
                                  busy || !operationMatchesDraft || confirmation !== tr(en, "batch.continue")
                                }
                                onClick={() =>
                                  void task(tr(en, "batch.runningRemainingHostsSequentiallyPau"), () =>
                                    runOperation(true),
                                  )
                                }
                              >
                                <Play size={12} aria-hidden="true" />
                                {tr(en, "batch.canaryVerifiedRunRemainingHosts")}
                              </button>
                            )}
                          </div>
                          {["paused", "cancelled"].includes(operation.state) && (
                            <p className="flex items-start gap-2 rounded-lg border border-warn/25 bg-warn/[0.07] px-3 py-2 text-xs leading-5 text-warn">
                              <AlertTriangle size={14} aria-hidden="true" className="mt-0.5 shrink-0" />
                              <span>{tr(en, "batch.dispatchStoppedVerifyHostState")}</span>
                            </p>
                          )}
                        </div>
                      )}
                      {operation.outcomes.length > 0 && (
                        <div className="divide-y divide-white/[0.06] border-t border-white/[0.06] pt-2">
                          {operation.outcomes.map((o, i) => {
                            const ok = o.result?.code === 0 && !o.result.interrupted;
                            const oEnv = getHostEnv(o.target.hostId);
                            const oEnvMeta = oEnv ? HOST_ENV_META[oEnv] : null;
                            return (
                              <details key={i} className="group transition-colors">
                                <summary className="flex cursor-pointer list-none items-center gap-2.5 py-2.5 text-xs transition-colors hover:text-white [&::-webkit-details-marker]:hidden">
                                  <ChevronRight
                                    size={13}
                                    aria-hidden="true"
                                    className="shrink-0 text-weak transition-transform group-open:rotate-90"
                                  />
                                  {oEnvMeta && (
                                    <span
                                      className={`shrink-0 rounded border px-1 py-px font-mono text-[9.5px] font-semibold uppercase leading-tight ${oEnvMeta.badgeClass}`}
                                    >
                                      {oEnvMeta.label}
                                    </span>
                                  )}
                                  <span className="min-w-0 flex-1 break-words font-medium text-neutral-100">
                                    {o.target.label}
                                  </span>
                                  <span
                                    className={`inline-flex shrink-0 items-center gap-1 rounded-full border px-2 py-0.5 text-[10px] font-medium leading-none ${ok ? "border-ok/30 bg-ok/10 text-ok" : "border-danger/35 bg-danger/10 text-danger"}`}
                                  >
                                    <span
                                      aria-hidden="true"
                                      className={`h-1.5 w-1.5 rounded-full ${ok ? "bg-ok" : "bg-danger"}`}
                                    />
                                    {ok ? tr(en, "batch.succeeded") : tr(en, "batch.failedUnknown")}
                                  </span>
                                  <span className="shrink-0 font-mono text-[10.5px] tabular-nums text-weak">
                                    {en
                                      ? `Exit ${o.result?.code ?? "unknown"}`
                                      : `退出码 ${o.result?.code ?? "未知"}`}
                                  </span>
                                </summary>
                                <div className="pb-3 pt-1">
                                  <pre className="max-h-64 overflow-auto whitespace-pre-wrap break-all rounded-lg border border-white/[0.06] bg-black/35 p-3 font-mono text-[11px] leading-relaxed text-neutral-200">
                                    {o.error || o.result?.output || tr(en, "batch.noOutput")}
                                  </pre>
                                </div>
                              </details>
                            );
                          })}
                        </div>
                      )}
                    </div>
                  )}
                </div>
              </section>
            ))}
        </main>
      </div>

      <footer className="conch-glass-header flex shrink-0 flex-wrap items-center justify-between gap-3 border-t border-white/[0.08] border-b-0 px-5 py-3 sm:px-6">
        {busy ? (
          <>
            <p className="text-xs text-weak">{tr(en, "batch.noNewTasksWillBe")}</p>
            <button
              type="button"
              className="inline-flex items-center justify-center gap-1.5 rounded-lg border border-warn/35 bg-warn/10 px-3 py-1.5 text-xs font-medium text-warn transition-colors hover:bg-warn/20 disabled:opacity-40"
              disabled={stopping}
              onClick={() => void stop()}
            >
              <Square size={12} aria-hidden="true" />
              {tr(en, "batch.stopRemainingTasks")}
            </button>
          </>
        ) : !historyOpen && mode === "inspection" && inspectionView === "plan" ? (
          <>
            <p role="status" className="text-xs tabular-nums text-weak">
              {!checks.length || !targetHosts.length || disconnectedCount > 0 ? (
                planHint()
              ) : en ? (
                <>
                  Selected <span className="font-mono text-neutral-200">{targetHosts.length}</span> hosts ·{" "}
                  <span className="font-mono text-neutral-200">{checks.length}</span> checks (
                  <span className="font-mono text-neutral-200">{targetHosts.length * checks.length}</span>{" "}
                  read-only checks total)
                </>
              ) : (
                <>
                  已选 <span className="font-mono text-neutral-200">{targetHosts.length}</span> 台 ·{" "}
                  <span className="font-mono text-neutral-200">{checks.length}</span> 项（共{" "}
                  <span className="font-mono text-neutral-200">{targetHosts.length * checks.length}</span>{" "}
                  个只读检查）
                </>
              )}
            </p>
            <button
              type="button"
              className={btnPrimary}
              disabled={!ready || !checks.length || !targetHosts.length}
              onClick={() => void task(tr(en, "batch.runningInspection"), () => execute())}
            >
              <Play size={12} aria-hidden="true" />
              {tr(en, "batch.confirmRunHostsChecks", { count: targetHosts.length, count2: checks.length })}
            </button>
          </>
        ) : (
          <>
            <p className="text-xs text-weak">
              {historyOpen
                ? tr(en, "batch.viewingLocalHistoryRecordsOnly")
                : mode === "inspection"
                  ? tr(en, "batch.resultsAreSavedLocally")
                  : historicalOperation
                    ? tr(en, "batch.historicalOperationsAreReadOnly2")
                    : tr(en, "batch.runsOnCanaryHostFirst")}
            </p>
            {exportId && !historyOpen && (
              <div className="flex flex-wrap gap-2">
                {(["md", "json"] as const).map((format) => (
                  <button
                    key={format}
                    type="button"
                    className={btnSecondary}
                    onClick={() =>
                      void task(tr(en, "batch.exportingReport"), async () => {
                        const path = await ipc.batchHistoryExport(exportId, format);
                        setNotice(
                          path ? tr(en, "common.exported", { path }) : tr(en, "common.exportCancelled"),
                        );
                      })
                    }
                  >
                    <FileDown size={13} aria-hidden="true" />
                    {tr(en, "batch.export", { value: format === "md" ? "Markdown" : "JSON" })}
                  </button>
                ))}
              </div>
            )}
          </>
        )}
      </footer>
      {confirmDeleteResult && exportId && (
        <ConfirmDialog
          title={tr(en, "batch.deleteResultTitle")}
          message={tr(en, "batch.deleteResultMsg", {
            title:
              (mode === "inspection" ? record?.title : operation?.title) || tr(en, "batch.inspectionResults"),
          })}
          confirmLabel={tr(en, "common.confirmDelete")}
          cancelLabel={tr(en, "common.cancel")}
          onCancel={() => setConfirmDeleteResult(false)}
          onConfirm={() => void task(tr(en, "batch.deletingRecord"), deleteCurrentResult)}
        />
      )}
    </div>
  );
}

async function readBaseline(record: Inspection): Promise<Inspection | undefined> {
  if (!record.baselineId || record.baselineId === record.id) return undefined;
  try {
    const saved = await ipc.batchHistoryGet(record.baselineId);
    return saved.kind === "inspection" ? restore(saved) : undefined;
  } catch {
    return undefined;
  }
}
