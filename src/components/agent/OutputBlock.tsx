import { useMemo, useState } from "react";
import { ArrowDown, ArrowUp, Copy, Search, ShieldCheck, Table2, Terminal } from "lucide-react";
import { UserLine } from "./UserLine";
import {
  classifyCellSeverity,
  parseStructuredOutput,
  stripAnsiCodes,
  type CellSeverity,
} from "../../lib/agent/outputParser";
import { useI18nStore } from "../../lib/i18n";
import { openAiOpsWorkbench } from "../../lib/opsEngineIpc";
import { extractChangePlanCard } from "../../stores/aiOpsChat";
import { useToastStore } from "../../stores/toast";

function fmtDuration(ms: number): string {
  if (!Number.isFinite(ms)) return "耗时未知";
  return ms < 1000 ? `${ms}ms` : `${(ms / 1000).toFixed(1)}s`;
}

const SEVERITY_CLS: Record<CellSeverity, string> = {
  normal: "text-neutral-300",
  ok: "text-ok font-medium",
  warn: "text-warn font-medium",
  danger: "text-danger font-semibold",
};

interface Props {
  command: string;
  output: string;
  /** null = 被信号杀死/远端未报告，按失败呈现 */
  code: number | null;
  durationMs: number;
  truncated: boolean;
  host: string;
  /** 终端内嵌模式复用 xterm 捕获到的真实提示符，避免伪造 user@host。 */
  prompt?: string;
}

export function OutputBlock({ command, output, code, durationMs, truncated, host, prompt }: Props) {
  const t = useI18nStore((s) => s.t);
  const ok = code === 0;
  const structured = useMemo(() => parseStructuredOutput(command, output), [command, output]);
  const planCard = useMemo(
    () => (ok && output ? extractChangePlanCard(command, output) : undefined),
    [ok, command, output],
  );
  const [viewMode, setViewMode] = useState<"raw" | "table">("raw");
  const [tableFilter, setTableFilter] = useState("");
  const [sortCol, setSortCol] = useState<number | null>(null);
  const [sortDir, setSortDir] = useState<"asc" | "desc">("asc");

  const copy = (text = output) => {
    try {
      void navigator.clipboard?.writeText(text);
    } catch {
      /* 剪贴板不可用时静默 */
    }
  };

  const tableRows = useMemo(() => {
    if (!structured || structured.kind !== "table") return [];
    const q = tableFilter.trim().toLowerCase();
    const rows = q
      ? structured.rows.filter((r) => r.some((c) => c.toLowerCase().includes(q)))
      : [...structured.rows];
    if (sortCol !== null) {
      rows.sort((a, b) => {
        const av = a[sortCol] ?? "";
        const bv = b[sortCol] ?? "";
        const an = Number(av.replace(/%$/, ""));
        const bn = Number(bv.replace(/%$/, ""));
        const cmp =
          Number.isFinite(an) && Number.isFinite(bn) && av !== "" && bv !== ""
            ? an - bn
            : av.localeCompare(bv);
        return sortDir === "asc" ? cmp : -cmp;
      });
    }
    return rows;
  }, [structured, tableFilter, sortCol, sortDir]);

  function toggleSort(col: number) {
    if (sortCol === col) setSortDir((d) => (d === "asc" ? "desc" : "asc"));
    else {
      setSortCol(col);
      setSortDir("asc");
    }
  }

  return (
    <div className="group relative rounded-lg border border-edge/70 bg-bg/90 font-mono text-xs">
      <div className={prompt ? "pt-2 text-[13px] leading-relaxed break-all" : "px-3 pt-2.5"}>
        {prompt ? (
          <>
            <span className="whitespace-pre text-neutral-300">{prompt}</span>
            <span className="text-neutral-100">{command}</span>
          </>
        ) : (
          <UserLine host={host} text={command} />
        )}
      </div>

      {planCard && (
        <div
          data-testid="agent-output-plan-card"
          className="mx-3 mt-2 flex flex-wrap items-center justify-between gap-2 rounded-lg border border-warn/35 bg-warn/[0.06] px-3 py-2 font-sans"
        >
          <div className="min-w-0">
            <div className="flex flex-wrap items-center gap-1.5 text-xs font-medium text-neutral-100">
              <ShieldCheck size={13} className="shrink-0 text-warn" />
              <span className="truncate">{planCard.title}</span>
              <span className="rounded border border-edge bg-bg px-1.5 py-0.5 font-mono text-[9.5px] uppercase text-weak">
                {planCard.env}
              </span>
            </div>
            <div className="mt-0.5 flex flex-wrap items-center gap-2 text-[10.5px] text-weak">
              <span>{t("aiops.chatPlanCreated")}</span>
              <span>·</span>
              <span className="font-mono">
                {t("aiops.chatPlanTargets")}: {planCard.targetCount}
              </span>
              {planCard.canaryRequired && (
                <>
                  <span>·</span>
                  <span className="text-warn">{t("aiops.chatPlanCanary")}</span>
                </>
              )}
            </div>
          </div>
          <button
            type="button"
            onClick={() => openAiOpsWorkbench({ tab: "changes", planId: planCard.id })}
            className="inline-flex shrink-0 items-center gap-1.5 rounded-md border border-ok/40 bg-ok/15 px-2.5 py-1 text-[11px] font-medium text-ok transition-colors hover:bg-ok/25"
          >
            <ShieldCheck size={12} />
            <span>{t("aiops.chatOpenPlan")}</span>
          </button>
        </div>
      )}

      {output && viewMode === "table" && structured?.kind === "table" ? (
        <div className="px-3 pb-2.5 pt-2 font-sans">
          <div className="mb-1.5 flex flex-wrap items-center justify-between gap-2">
            <div className="relative min-w-36 max-w-56 flex-1">
              <Search
                size={11}
                className="pointer-events-none absolute left-2 top-1/2 -translate-y-1/2 text-weak"
              />
              <input
                type="search"
                aria-label="筛选命令输出表格"
                value={tableFilter}
                onChange={(e) => setTableFilter(e.target.value)}
                placeholder="筛选表格行…"
                className="h-6 w-full rounded border border-edge bg-panel pl-6 pr-2 text-[11px] text-neutral-200 outline-none focus:border-accent"
              />
            </div>
            <span className="text-[10px] text-weak">
              共 {tableRows.length} / {structured.rows.length} 行
              {structured.anomalyCount > 0 && (
                <span className="ml-1.5 text-warn">· {structured.anomalyCount} 行异常</span>
              )}
            </span>
          </div>
          <div className="max-h-72 overflow-auto rounded border border-edge/80 bg-panel">
            <table className="w-full border-collapse text-left font-mono text-[11px]">
              <thead className="sticky top-0 bg-sidebar text-weak">
                <tr>
                  {structured.headers.map((h, idx) => (
                    <th
                      key={`${h}-${idx}`}
                      className="border-b border-edge px-2.5 py-1.5 font-medium whitespace-nowrap"
                    >
                      <button
                        type="button"
                        onClick={() => toggleSort(idx)}
                        className="inline-flex items-center gap-1 hover:text-neutral-100"
                      >
                        <span>{h}</span>
                        {sortCol === idx &&
                          (sortDir === "asc" ? <ArrowUp size={10} /> : <ArrowDown size={10} />)}
                      </button>
                    </th>
                  ))}
                </tr>
              </thead>
              <tbody className="divide-y divide-edge/50">
                {tableRows.map((row, rIdx) => {
                  const rowHasDanger = row.some((c) => classifyCellSeverity(c) === "danger");
                  const rowHasWarn = !rowHasDanger && row.some((c) => classifyCellSeverity(c) === "warn");
                  return (
                    <tr
                      key={rIdx}
                      className={
                        rowHasDanger
                          ? "bg-danger/5 hover:bg-danger/10"
                          : rowHasWarn
                            ? "bg-warn/5 hover:bg-warn/10"
                            : "hover:bg-raised/60"
                      }
                    >
                      {row.map((cell, cIdx) => (
                        <td
                          key={cIdx}
                          className={`px-2.5 py-1 whitespace-nowrap ${SEVERITY_CLS[classifyCellSeverity(cell)]}`}
                        >
                          <button
                            type="button"
                            title="点击复制单元格"
                            onClick={() => {
                              copy(cell);
                              useToastStore.getState().push("success", `已复制：${cell.slice(0, 40)}`);
                            }}
                            className="text-left hover:underline"
                          >
                            {cell || "—"}
                          </button>
                        </td>
                      ))}
                    </tr>
                  );
                })}
              </tbody>
            </table>
          </div>
        </div>
      ) : output && viewMode === "table" && structured?.kind === "json" ? (
        <pre
          className={`max-h-72 overflow-auto whitespace-pre-wrap pb-2.5 pt-1.5 text-neutral-300 ${prompt ? "" : "px-3"}`}
        >
          {structured.formatted}
        </pre>
      ) : output ? (
        <pre className={`whitespace-pre-wrap pb-2.5 pt-1.5 text-neutral-300 ${prompt ? "" : "px-3"}`}>
          {stripAnsiCodes(output)}
        </pre>
      ) : null}

      <div className="flex flex-wrap items-center justify-between gap-2 border-t border-edge/60 px-3 py-1.5">
        <div className="flex items-center gap-2">
          <span className={ok ? "text-ok" : "text-danger"}>
            {ok ? "✓" : "✗"} exit {code ?? "?"} · {fmtDuration(durationMs)}
          </span>
          {truncated && <span className="text-warn">输出已截断</span>}
        </div>
        {structured && (
          <div className="inline-flex items-center gap-0.5 rounded border border-edge/80 bg-panel p-0.5 font-sans text-[10px]">
            <button
              type="button"
              onClick={() => setViewMode("raw")}
              className={`inline-flex items-center gap-1 rounded px-1.5 py-0.5 ${viewMode === "raw" ? "bg-raised text-white" : "text-weak hover:text-neutral-200"}`}
            >
              <Terminal size={10} />
              原始文本
            </button>
            <button
              type="button"
              onClick={() => setViewMode("table")}
              className={`inline-flex items-center gap-1 rounded px-1.5 py-0.5 ${viewMode === "table" ? "bg-raised text-accent" : "text-weak hover:text-neutral-200"}`}
            >
              <Table2 size={10} />
              {structured.kind === "json" ? "格式化 JSON" : `表格视图 (${structured.rows.length})`}
            </button>
          </div>
        )}
      </div>
      <button
        onClick={() => copy(output)}
        title="复制输出"
        className="absolute right-2 top-2 rounded p-1 text-neutral-600 opacity-0 transition-opacity hover:bg-edge hover:text-neutral-300 focus:opacity-100 group-hover:opacity-100"
      >
        <Copy size={12} />
      </button>
    </div>
  );
}
