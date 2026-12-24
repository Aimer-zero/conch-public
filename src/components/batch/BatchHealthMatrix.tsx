import { useEffect, useMemo, useState } from "react";
import {
  AlertTriangle,
  Bot,
  CheckCircle2,
  Clock,
  Download,
  ExternalLink,
  Grid3X3,
  Loader2,
  MinusCircle,
  Terminal,
  X,
  XCircle,
} from "lucide-react";
import { comparison, metrics } from "../../lib/batchRecords";
import type { Check, Finding, Inspection, InspectionEvidence, Row } from "../../lib/batchRecords";
import {
  buildReportFilename,
  computeBatchDelta,
  formatBatchReportHtml,
  formatBatchReportMarkdown,
} from "../../lib/batchReport";
import type { BatchDeltaEntry } from "../../lib/batchReport";
import { exportTextFileWithFallback } from "../../lib/exportTextFile";
import { useI18nStore, tr } from "../../lib/i18n";
import { useToastStore } from "../../stores/toast";

const CHECK_TITLE_EN: Record<string, string> = {
  system: "System Info",
  load: "Load & Uptime",
  disk: "Disk Usage",
  memory: "Memory (Linux)",
  docker: "Docker Containers",
};

const ROW_STATE_EN: Record<Row["state"], string> = {
  完成: "Done",
  失败: "Failed",
  中断未知: "Interrupted",
  执行中: "Running",
  排队中: "Queued",
  已停止: "Stopped",
};

const FINDING_STATUS_EN: Record<Finding["status"], string> = {
  正常: "Normal",
  异常: "Abnormal",
  未知: "Unknown",
};

export function formatCheckTitle(check: Check, en: boolean): string {
  return en && CHECK_TITLE_EN[check.id] && /[\u4e00-\u9fff]/.test(check.title)
    ? CHECK_TITLE_EN[check.id]
    : check.title;
}

export function formatRowState(state: Row["state"], en: boolean): string {
  return en ? ROW_STATE_EN[state] : state;
}

export function formatFindingStatus(status: Finding["status"], en: boolean): string {
  return en ? FINDING_STATUS_EN[status] : status;
}

export function formatRowError(error: string | undefined, en: boolean): string | undefined {
  if (!en || !error) return error;
  if (error === "上次任务未记录完成，未自动重试；请人工核查后重跑只读检查") {
    return "Previous task did not record completion and was not auto-retried; please verify manually and rerun read-only checks";
  }
  return error;
}

export function formatMetrics(row: Row, en: boolean): string {
  if (!en) return metrics(row);
  if (row.state !== "完成" || row.result?.truncated) {
    return "Check failed, incomplete, or output truncated; health cannot be determined";
  }
  const text = row.result?.output ?? "";
  if (row.check.id === "memory") {
    const m = text.match(/^Mem:\s+(\d+)\s+(\d+)\s+\d+\s+\d+\s+\d+\s+(\d+)/m);
    if (m && +m[1] > 0) {
      return `Memory total ${m[1]} MiB, used ${m[2]} MiB, available ${m[3]} MiB (${Math.round((+m[3] / +m[1]) * 100)}%)`;
    }
  }
  if (row.check.id === "disk") {
    const values = [...text.matchAll(/\s(\d+)%\s+([^\r\n]+)/g)].map((m) => `${m[2]} ${m[1]}%`);
    if (values.length) return `Disk usage: ${values.join("; ")}`;
  }
  return "Exit code 0 does not guarantee system health; inspect the raw output";
}

export function formatComparison(row: Row, baseline: Inspection | undefined, en: boolean): string {
  if (!en) return comparison(row, baseline);
  const previous = baseline?.rows.find(
    (r) => r.hostId === row.hostId && row.hostId !== undefined && r.check.id === row.check.id,
  );
  if (!previous) return "No historical baseline for this host and check";
  if (
    row.state !== "完成" ||
    previous.state !== "完成" ||
    row.result?.truncated ||
    previous.result?.truncated
  ) {
    return "Current or baseline check failed, incomplete, or truncated; comparison skipped";
  }
  return `${row.result?.output === previous.result?.output ? "Output unchanged" : "Output changed"}; Previous: ${formatMetrics(previous, true)}; Current: ${formatMetrics(row, true)}`;
}

export interface BatchHealthMatrixProps {
  record: Inspection;
  baseline?: Inspection;
  busy: boolean;
  onDiagnose?: (evidence: InspectionEvidence) => void;
  onJumpToEvidence?: (evidenceIndex: number) => void;
}

type CellTone = "ok" | "warn" | "danger" | "running" | "idle";

interface CellEntry {
  row: Row;
  cellKey: string;
  index: number;
  evidenceNum: string;
  finding?: Finding;
  tone: CellTone;
  label: string;
}

function classifyCell(
  row: Row,
  finding: Finding | undefined,
  en: boolean,
): { tone: CellTone; label: string } {
  if (finding) {
    if (finding.status === "异常") return { tone: "danger", label: tr(en, "batch.abnormal") };
    if (row.state === "失败") return { tone: "danger", label: tr(en, "common.failed") };
    if (row.state === "完成" && !row.result?.truncated && row.result && row.result.code !== 0) {
      return { tone: "danger", label: tr(en, "common.failed") };
    }
    if (finding.status === "正常") return { tone: "ok", label: tr(en, "batch.normal") };
    return { tone: "warn", label: tr(en, "batch.unknown") };
  }
  if (row.state === "完成") {
    if (row.result?.truncated) return { tone: "warn", label: tr(en, "batch.truncated") };
    if (row.result && row.result.code !== 0) return { tone: "danger", label: tr(en, "common.failed") };
    return { tone: "ok", label: tr(en, "batch.pass") };
  }
  if (row.state === "失败") return { tone: "danger", label: tr(en, "common.failed") };
  if (row.state === "中断未知") return { tone: "warn", label: tr(en, "batch.verify") };
  if (row.state === "执行中") return { tone: "running", label: tr(en, "batch.running") };
  if (row.state === "已停止") return { tone: "idle", label: tr(en, "batch.stopped") };
  return { tone: "idle", label: tr(en, "batch.queued") };
}

function cellButtonStyle(tone: CellTone, selected: boolean): string {
  const ring = selected ? " ring-1 ring-neutral-300/80" : "";
  if (tone === "ok") {
    return `border-ok/25 bg-ok/[0.08] text-ok hover:border-ok/45 hover:bg-ok/[0.15]${ring}`;
  }
  if (tone === "danger") {
    return `border-danger/35 bg-danger/[0.10] text-danger hover:border-danger/55 hover:bg-danger/[0.18]${ring}`;
  }
  if (tone === "warn") {
    return `border-warn/35 bg-warn/[0.10] text-warn hover:border-warn/55 hover:bg-warn/[0.18]${ring}`;
  }
  if (tone === "running") {
    return `border-neutral-500/45 bg-raised text-neutral-200 hover:border-neutral-400/60${ring}`;
  }
  return `border-edge bg-bg/60 text-weak hover:border-neutral-700 hover:bg-raised hover:text-neutral-200${ring}`;
}

function CellIcon({ tone }: { tone: CellTone }) {
  if (tone === "ok") return <CheckCircle2 size={12} aria-hidden="true" className="shrink-0 text-ok" />;
  if (tone === "danger") return <XCircle size={12} aria-hidden="true" className="shrink-0 text-danger" />;
  if (tone === "warn") return <AlertTriangle size={12} aria-hidden="true" className="shrink-0 text-warn" />;
  if (tone === "running") {
    return <Loader2 size={12} aria-hidden="true" className="shrink-0 animate-spin text-neutral-300" />;
  }
  return <Clock size={12} aria-hidden="true" className="shrink-0 text-neutral-500" />;
}

function hostDotClass(tones: CellTone[]): string {
  if (tones.includes("danger")) return "bg-danger";
  if (tones.includes("warn")) return "bg-warn";
  if (tones.includes("running")) return "bg-neutral-300 animate-pulse";
  if (tones.length > 0 && tones.every((t) => t === "ok")) return "bg-ok";
  return "bg-neutral-500";
}

function deltaTooltipText(kind: BatchDeltaEntry["kind"] | undefined, en: boolean): string | null {
  if (kind === "new_anomaly") {
    return tr(en, "v27.batch.newAnomalyVsBaseline");
  }
  if (kind === "recovered") {
    return tr(en, "v27.batch.recoveredFromBaselineAnomaly");
  }
  if (kind === "persistent") {
    return tr(en, "v27.batch.persistentAnomalySinceBaseline");
  }
  return null;
}

function CellDeltaCorner({ kind }: { kind: BatchDeltaEntry["kind"] | undefined }) {
  if (kind === "new_anomaly") {
    return (
      <span
        aria-hidden="true"
        className="pointer-events-none absolute -top-1.5 -right-1 rounded border border-danger/50 bg-panel px-1 py-px font-mono text-[8.5px] font-semibold leading-none tracking-tight text-danger"
      >
        NEW
      </span>
    );
  }
  if (kind === "recovered") {
    return (
      <span
        aria-hidden="true"
        className="pointer-events-none absolute -top-1.5 -right-1 rounded border border-ok/50 bg-panel px-1 py-px font-mono text-[8.5px] font-semibold leading-none text-ok"
      >
        ✓
      </span>
    );
  }
  if (kind === "persistent") {
    return (
      <span
        aria-hidden="true"
        className="pointer-events-none absolute -top-1.5 -right-1 rounded border border-warn/45 bg-panel px-1 py-px font-mono text-[8.5px] font-semibold leading-none text-warn"
      >
        ↻
      </span>
    );
  }
  return null;
}

export function BatchHealthMatrix({
  record,
  baseline,
  busy,
  onDiagnose,
  onJumpToEvidence,
}: BatchHealthMatrixProps) {
  const en = useI18nStore((s) => s.locale === "en");
  const [selectedKey, setSelectedKey] = useState<string | null>(null);
  const [exportingFormat, setExportingFormat] = useState<"md" | "html" | null>(null);

  useEffect(() => {
    setSelectedKey(null);
  }, [record.id]);

  const delta = useMemo(() => computeBatchDelta(record, baseline), [record, baseline]);

  const { hosts, checks, cellMap, counts } = useMemo(() => {
    const hostList: { key: string; hostId?: number; alias: string; tones: CellTone[] }[] = [];
    const hostIdx = new Map<string, number>();
    const checkList: Check[] = [];
    const checkSet = new Set<string>();
    const map = new Map<string, CellEntry>();
    const findingByEv = new Map<string, Finding>((record.findings ?? []).map((f) => [f.evidence, f]));

    const summaryCounts = { ok: 0, warn: 0, danger: 0, pending: 0 };

    record.rows.forEach((row, index) => {
      const hKey = row.hostId !== undefined ? `id:${row.hostId}` : `name:${row.host}`;
      let hPos = hostIdx.get(hKey);
      if (hPos === undefined) {
        hPos = hostList.length;
        hostIdx.set(hKey, hPos);
        hostList.push({ key: hKey, hostId: row.hostId, alias: row.host, tones: [] });
      }
      if (!checkSet.has(row.check.id)) {
        checkSet.add(row.check.id);
        checkList.push(row.check);
      }
      const evidenceNum = `E${index + 1}`;
      const finding = findingByEv.get(evidenceNum);
      const { tone, label } = classifyCell(row, finding, en);
      hostList[hPos].tones.push(tone);

      if (tone === "ok") summaryCounts.ok += 1;
      else if (tone === "danger") summaryCounts.danger += 1;
      else if (tone === "warn") summaryCounts.warn += 1;
      else summaryCounts.pending += 1;

      const cellKey = `${hKey}::${row.check.id}`;
      map.set(cellKey, {
        row,
        cellKey,
        index,
        evidenceNum,
        finding,
        tone,
        label,
      });
    });

    return { hosts: hostList, checks: checkList, cellMap: map, counts: summaryCounts };
  }, [record.rows, record.findings, en]);

  const activeCell = useMemo(() => {
    if (!selectedKey) return null;
    for (const entry of cellMap.values()) {
      if (entry.row.key === selectedKey) return entry;
    }
    return null;
  }, [cellMap, selectedKey]);

  if (!hosts.length || !checks.length) return null;

  const hasDeltaChanges =
    delta.hasBaseline &&
    (delta.newAnomalies.length > 0 || delta.recovered.length > 0 || delta.persistent.length > 0);

  const canDiagnoseActive =
    Boolean(activeCell && onDiagnose && activeCell.row.hostId !== undefined) &&
    !["排队中", "执行中", "已停止"].includes(activeCell?.row.state ?? "");

  async function handleExport(format: "md" | "html") {
    if (exportingFormat) return;
    setExportingFormat(format);
    const pushToast = useToastStore.getState().push;
    const formatLabel = format === "md" ? "Markdown" : "HTML";
    try {
      const content =
        format === "md"
          ? formatBatchReportMarkdown(record, baseline, en)
          : formatBatchReportHtml(record, baseline, en);
      const filename = buildReportFilename(record, format);
      const mimeType = format === "md" ? "text/markdown;charset=utf-8" : "text/html;charset=utf-8";
      const res = await exportTextFileWithFallback(filename, content, mimeType);
      if (res.status === "saved") {
        pushToast(
          "success",
          en
            ? `Saved redacted ${formatLabel} report to ${res.path}`
            : `已保存脱敏 ${formatLabel} 报告至 ${res.path}`,
        );
      } else if (res.status === "cancelled") {
        return;
      } else if (res.downloaded || res.copied) {
        pushToast(
          "success",
          en
            ? res.copied
              ? `Exported redacted ${formatLabel} report (copied to clipboard)`
              : `Exported redacted ${formatLabel} report (download started)`
            : res.copied
              ? `已导出脱敏 ${formatLabel} 报告（已复制到剪贴板）`
              : `已开始下载脱敏 ${formatLabel} 报告`,
        );
      } else {
        pushToast("error", en ? `Failed to export ${formatLabel} report` : `导出 ${formatLabel} 报告失败`);
      }
    } catch (err) {
      pushToast(
        "error",
        en
          ? `Failed to export ${formatLabel} report: ${String(err)}`
          : `导出 ${formatLabel} 报告失败：${String(err)}`,
      );
    } finally {
      setExportingFormat(null);
    }
  }

  const activeDeltaKind = activeCell ? delta.byCellKey[activeCell.cellKey] : undefined;
  const activeDeltaLabel = deltaTooltipText(activeDeltaKind, en);

  return (
    <section
      aria-label={tr(en, "batch.hostInspectionHealthMatrix")}
      className="overflow-hidden rounded-lg border border-edge bg-panel"
    >
      <div className="flex flex-wrap items-center justify-between gap-2.5 border-b border-edge px-4 py-3">
        <div>
          <h4 className="flex items-center gap-1.5 text-xs font-semibold text-neutral-100">
            <Grid3X3 size={13} className="shrink-0 text-weak" aria-hidden="true" />
            {tr(en, "batch.hostCheckHealthHeatmap")}
          </h4>
          <p className="mt-0.5 text-[11px] text-weak">
            {tr(en, "batch.hostsChecksClickAnyCell", { count: hosts.length, count2: checks.length })}
          </p>
        </div>

        <div className="flex flex-wrap items-center gap-2 text-[11px] tabular-nums">
          <span className="inline-flex items-center gap-1.5 rounded-full border border-ok/30 bg-ok/10 px-2.5 py-0.5 text-ok">
            <span aria-hidden="true" className="h-1.5 w-1.5 rounded-full bg-ok" />
            {tr(en, "batch.normal2", { ok: counts.ok })}
          </span>
          <span className="inline-flex items-center gap-1.5 rounded-full border border-warn/30 bg-warn/10 px-2.5 py-0.5 text-warn">
            <span aria-hidden="true" className="h-1.5 w-1.5 rounded-full bg-warn" />
            {tr(en, "batch.warnUnknown", { warn: counts.warn })}
          </span>
          <span className="inline-flex items-center gap-1.5 rounded-full border border-danger/30 bg-danger/10 px-2.5 py-0.5 text-danger">
            <span aria-hidden="true" className="h-1.5 w-1.5 rounded-full bg-danger" />
            {tr(en, "batch.issueFailed", { danger: counts.danger })}
          </span>

          <span aria-hidden="true" className="mx-0.5 hidden h-3.5 w-px bg-edge sm:inline-block" />

          <button
            type="button"
            disabled={exportingFormat !== null}
            aria-label={tr(en, "v27.batch.exportRedactedMarkdownReport")}
            title={tr(en, "v27.batch.exportRedactedMarkdownReport")}
            onClick={() => void handleExport("md")}
            className="inline-flex items-center gap-1 rounded-md border border-edge bg-raised px-2 py-1 text-[11px] font-medium text-neutral-200 transition-colors hover:border-neutral-600 hover:bg-neutral-800 hover:text-neutral-100 disabled:opacity-45"
          >
            <Download size={11} aria-hidden="true" className="shrink-0 text-neutral-400" />
            <span>Markdown</span>
          </button>
          <button
            type="button"
            disabled={exportingFormat !== null}
            aria-label={tr(en, "v27.batch.exportRedactedHtmlReport")}
            title={tr(en, "v27.batch.exportRedactedHtmlReport")}
            onClick={() => void handleExport("html")}
            className="inline-flex items-center gap-1 rounded-md border border-edge bg-raised px-2 py-1 text-[11px] font-medium text-neutral-200 transition-colors hover:border-neutral-600 hover:bg-neutral-800 hover:text-neutral-100 disabled:opacity-45"
          >
            <Download size={11} aria-hidden="true" className="shrink-0 text-neutral-400" />
            <span>HTML</span>
          </button>
        </div>
      </div>

      {hasDeltaChanges && (
        <div
          data-testid="batch-delta-strip"
          aria-label={tr(en, "v27.batch.baselineDeltaSummary")}
          className="flex flex-wrap items-center justify-between gap-2 border-b border-edge bg-sidebar px-4 py-2 text-[11px] tabular-nums"
        >
          <div className="flex items-center gap-2 text-weak">
            <span className="font-medium text-neutral-300">{tr(en, "v27.batch.baselineDelta")}</span>
            {delta.baselineTime && (
              <span className="font-mono text-[10.5px] text-neutral-500">{delta.baselineTime}</span>
            )}
          </div>
          <div className="flex flex-wrap items-center gap-2">
            {delta.newAnomalies.length > 0 && (
              <span className="inline-flex items-center rounded border border-danger/30 bg-danger/10 px-2 py-0.5 font-medium text-danger">
                +{delta.newAnomalies.length}{" "}
                {en ? (delta.newAnomalies.length === 1 ? "New Anomaly" : "New Anomalies") : "新增异常"}
              </span>
            )}
            {delta.recovered.length > 0 && (
              <span className="inline-flex items-center rounded border border-ok/30 bg-ok/10 px-2 py-0.5 font-medium text-ok">
                ✓{delta.recovered.length} {tr(en, "v27.batch.recovered")}
              </span>
            )}
            {delta.persistent.length > 0 && (
              <span className="inline-flex items-center rounded border border-warn/30 bg-warn/10 px-2 py-0.5 font-medium text-warn">
                ↻{delta.persistent.length} {tr(en, "v27.batch.persistent")}
              </span>
            )}
          </div>
        </div>
      )}

      <div className="overflow-x-auto">
        <table className="w-full border-collapse text-left text-xs">
          <thead>
            <tr className="border-b border-edge bg-sidebar">
              <th
                scope="col"
                className="sticky left-0 z-10 min-w-36 border-r border-edge bg-sidebar/95 px-4 py-2.5 text-[11px] font-medium text-weak backdrop-blur-md"
              >
                {tr(en, "batch.targetHost")}
              </th>
              {checks.map((c) => (
                <th
                  key={c.id}
                  scope="col"
                  title={c.command}
                  className="min-w-28 px-2.5 py-2.5 text-center text-[11px] font-medium text-neutral-300"
                >
                  <span className="block truncate">{formatCheckTitle(c, en)}</span>
                </th>
              ))}
            </tr>
          </thead>
          <tbody className="divide-y divide-edge">
            {hosts.map((h) => (
              <tr key={h.key} className="transition-colors hover:bg-raised/40">
                <th
                  scope="row"
                  className="sticky left-0 z-10 border-r border-edge bg-sidebar/95 px-4 py-2.5 font-medium text-neutral-100 backdrop-blur-md"
                >
                  <span className="flex items-center gap-2">
                    <span
                      aria-hidden="true"
                      className={`h-2 w-2 shrink-0 rounded-full ${hostDotClass(h.tones)}`}
                    />
                    <span className="truncate" title={h.alias}>
                      {h.alias}
                    </span>
                  </span>
                </th>
                {checks.map((c) => {
                  const cellKey = `${h.key}::${c.id}`;
                  const entry = cellMap.get(cellKey);
                  if (!entry) {
                    return (
                      <td key={c.id} className="px-2 py-2 text-center text-neutral-600">
                        <MinusCircle size={12} aria-hidden="true" className="mx-auto opacity-50" />
                      </td>
                    );
                  }
                  const isSelected = selectedKey === entry.row.key;
                  const title = formatCheckTitle(c, en);
                  const cellDelta = delta.byCellKey[cellKey];
                  const deltaNote = deltaTooltipText(cellDelta, en);
                  const baseAria = en
                    ? `${h.alias} / ${title}: ${entry.label}`
                    : `${h.alias} / ${c.title}：${entry.label}`;
                  const fullLabel = deltaNote
                    ? en
                      ? `${baseAria} (${deltaNote})`
                      : `${baseAria}（${deltaNote}）`
                    : baseAria;

                  return (
                    <td key={c.id} className="px-2 py-2">
                      <button
                        type="button"
                        aria-pressed={isSelected}
                        aria-label={fullLabel}
                        title={fullLabel}
                        onClick={() =>
                          setSelectedKey((cur) => (cur === entry.row.key ? null : entry.row.key))
                        }
                        className={`relative flex w-full items-center justify-center gap-1.5 rounded-lg border px-2 py-1.5 text-[11px] font-medium transition-all ${cellButtonStyle(entry.tone, isSelected)}`}
                      >
                        <CellDeltaCorner kind={cellDelta} />
                        <CellIcon tone={entry.tone} />
                        <span className="truncate">{entry.label}</span>
                        <span className="hidden font-mono text-[9.5px] opacity-70 sm:inline">
                          {entry.evidenceNum}
                        </span>
                      </button>
                    </td>
                  );
                })}
              </tr>
            ))}
          </tbody>
        </table>
      </div>

      {activeCell && (
        <div
          aria-label={tr(en, "batch.cellEvidenceInspector")}
          className="relative border-t border-edge bg-bg/95 px-4 py-3.5"
        >
          <div className="flex flex-wrap items-start justify-between gap-3">
            <div className="min-w-0 flex-1 space-y-1">
              <div className="flex flex-wrap items-center gap-2">
                <span className="rounded border border-edge bg-raised px-1.5 py-0.5 font-mono text-[10px] font-semibold text-neutral-200">
                  [{activeCell.evidenceNum}]
                </span>
                <span className="text-xs font-semibold text-neutral-100">{activeCell.row.host}</span>
                <span className="text-weak">/</span>
                <span className="text-xs font-medium text-neutral-200">
                  {formatCheckTitle(activeCell.row.check, en)}
                </span>
                <span
                  className={`inline-flex items-center gap-1 rounded-full border px-2 py-0.5 text-[10px] font-medium ${cellButtonStyle(activeCell.tone, false)}`}
                >
                  <CellIcon tone={activeCell.tone} />
                  {activeCell.label}
                </span>
                {activeDeltaLabel && (
                  <span
                    className={`inline-flex items-center rounded border px-1.5 py-0.5 text-[10px] font-medium ${
                      activeDeltaKind === "new_anomaly"
                        ? "border-danger/35 bg-danger/10 text-danger"
                        : activeDeltaKind === "recovered"
                          ? "border-ok/35 bg-ok/10 text-ok"
                          : "border-warn/35 bg-warn/10 text-warn"
                    }`}
                  >
                    {activeDeltaLabel}
                  </span>
                )}
                {activeCell.row.result && (
                  <span className="font-mono text-[10.5px] tabular-nums text-weak">
                    {en
                      ? `Exit ${activeCell.row.result.code ?? "unknown"} · ${activeCell.row.result.durationMs} ms`
                      : `退出码 ${activeCell.row.result.code ?? "未知"} · ${activeCell.row.result.durationMs} ms`}
                  </span>
                )}
              </div>
              <div className="flex items-center gap-1.5 font-mono text-[11px] text-neutral-400">
                <Terminal size={11} aria-hidden="true" className="shrink-0" />
                <code className="truncate">{activeCell.row.check.command}</code>
              </div>
            </div>
            <button
              type="button"
              aria-label={tr(en, "batch.collapseEvidenceInspector")}
              onClick={() => setSelectedKey(null)}
              className="rounded-md p-1 text-weak transition-colors hover:bg-raised hover:text-neutral-100"
            >
              <X size={13} aria-hidden="true" />
            </button>
          </div>

          {activeCell.finding && (
            <div className="mt-3 rounded-lg border border-edge bg-panel px-3.5 py-2.5 text-xs leading-relaxed text-neutral-200">
              <span
                className={`mr-1.5 font-semibold ${
                  activeCell.finding.status === "异常"
                    ? "text-danger"
                    : activeCell.finding.status === "正常"
                      ? "text-ok"
                      : "text-warn"
                }`}
              >
                {en
                  ? `AI Verdict (${formatFindingStatus(activeCell.finding.status, true)}): `
                  : `AI 研判（${activeCell.finding.status}）：`}
              </span>
              {activeCell.finding.reason}
            </div>
          )}

          <p className="mt-2.5 text-xs leading-5 text-weak">{formatMetrics(activeCell.row, en)}</p>

          {baseline && (
            <p className="mt-2 rounded-lg border border-edge bg-panel px-3 py-1.5 text-xs text-neutral-300">
              {formatComparison(activeCell.row, baseline, en)}
            </p>
          )}

          <pre className="mt-2.5 max-h-56 overflow-auto whitespace-pre-wrap break-all rounded-lg border border-edge bg-sidebar p-3 font-mono text-[11px] leading-relaxed text-neutral-200 select-text">
            {formatRowError(activeCell.row.error, en) ||
              activeCell.row.result?.output ||
              tr(en, "batch.noOutput")}
          </pre>

          {activeCell.row.result?.truncated && (
            <p className="mt-2 flex items-center gap-1.5 text-xs text-warn">
              <AlertTriangle size={13} aria-hidden="true" />
              {tr(en, "batch.outputTruncatedCannotConfirmHealthy")}
            </p>
          )}

          <div className="mt-3 flex flex-wrap items-center justify-end gap-2">
            {onJumpToEvidence && (
              <button
                type="button"
                onClick={() => onJumpToEvidence(activeCell.index + 1)}
                className="inline-flex items-center gap-1.5 rounded-lg border border-edge bg-raised px-3 py-1.5 text-xs text-neutral-200 transition-colors hover:border-neutral-600 hover:bg-neutral-800"
              >
                <ExternalLink size={12} aria-hidden="true" />
                {tr(en, "batch.jumpToEvidence")}
              </button>
            )}
            {canDiagnoseActive && onDiagnose && (
              <button
                type="button"
                disabled={busy}
                onClick={() =>
                  onDiagnose({
                    recordId: record.id,
                    number: activeCell.evidenceNum,
                    createdAt: record.createdAt,
                    row: activeCell.row,
                    finding: activeCell.finding,
                  })
                }
                className="inline-flex items-center gap-1.5 rounded-lg border border-neutral-600 bg-raised px-3 py-1.5 text-xs font-medium text-neutral-100 transition-colors hover:border-neutral-400 hover:bg-neutral-800 disabled:opacity-40"
              >
                <Bot size={13} aria-hidden="true" />
                {tr(en, "batch.diagnoseWithAgent")}
              </button>
            )}
          </div>
        </div>
      )}
    </section>
  );
}
