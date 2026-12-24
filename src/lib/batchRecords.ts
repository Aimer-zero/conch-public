import { outputExcerpt } from "./outputExcerpt";
import type { ExecResult } from "./types";
export type Check = { id: string; title: string; command: string };
export type Row = {
  key: string;
  sid: string;
  hostId?: number;
  host: string;
  check: Check;
  state: "排队中" | "执行中" | "完成" | "失败" | "已停止" | "中断未知";
  result?: ExecResult;
  error?: string;
};
export type Finding = { evidence: string; status: "正常" | "异常" | "未知"; reason: string };
export type Inspection = {
  id: string;
  kind: "inspection";
  title: string;
  createdAt: string;
  rows: Row[];
  summary: string;
  findings?: Finding[];
  baselineId?: string;
  feedback?: "up" | "down";
  feedbackReason?: string;
};
export type InspectionEvidence = {
  recordId: string;
  number: string;
  createdAt: string;
  row: Row;
  finding?: Finding;
};
export type HistoryHead = { id: string; kind: "inspection" | "operation"; title: string; createdAt: string };
export type HistoryCursor = { createdAt: string; id: string };
export type HistoryPage = { records: HistoryHead[]; next: HistoryCursor | null };
export type OperationTarget = { sid: string; hostId: number; label: string };
export type Operation = HistoryHead & {
  kind: "operation";
  command: string;
  service: string;
  action: string;
  targets: OperationTarget[];
  outcomes: { target: OperationTarget; result: ExecResult | null; error: string | null }[];
  state: string;
};
export type BatchRecord = Inspection | Operation;

// Bounded local snapshots; interrupted work is never replayed on load.
export function snapshot(record: Inspection): Inspection {
  return {
    ...record,
    rows: record.rows.map((r) => ({
      ...r,
      result: r.result
        ? {
            ...r.result,
            output: outputExcerpt(r.result.output, 8000),
            truncated: r.result.truncated || r.result.output.length > 8000,
          }
        : undefined,
    })),
  };
}
export function restore(record: Inspection): Inspection {
  return {
    ...record,
    rows: record.rows.map((r) =>
      ["排队中", "执行中"].includes(r.state)
        ? { ...r, state: "中断未知", error: "上次任务未记录完成，未自动重试；请人工核查后重跑只读检查" }
        : r,
    ),
  };
}
export function metrics(row: Row): string {
  if (row.state !== "完成" || row.result?.truncated) return "检查失败、未完成或输出截断，无法判定健康";
  const text = row.result?.output ?? "";
  if (row.check.id === "memory") {
    const m = text.match(/^Mem:\s+(\d+)\s+(\d+)\s+\d+\s+\d+\s+\d+\s+(\d+)/m);
    if (m && +m[1] > 0)
      return `内存总量 ${m[1]} MiB，已用 ${m[2]} MiB，可用 ${m[3]} MiB（${Math.round((+m[3] / +m[1]) * 100)}%）`;
  }
  if (row.check.id === "disk") {
    const values = [...text.matchAll(/\s(\d+)%\s+([^\r\n]+)/g)].map((m) => `${m[2]} ${m[1]}%`);
    if (values.length) return `磁盘使用率：${values.join("；")}`;
  }
  return "命令成功不等于系统健康，请结合原始输出判断";
}
export function comparison(row: Row, baseline?: Inspection): string {
  const previous = baseline?.rows.find(
    (r) => r.hostId === row.hostId && row.hostId !== undefined && r.check.id === row.check.id,
  );
  if (!previous) return "无同主机同检查项的历史基线";
  if (
    row.state !== "完成" ||
    previous.state !== "完成" ||
    row.result?.truncated ||
    previous.result?.truncated
  )
    return "当前或历史检查失败、未完成或已截断，不作健康对比";
  return `${row.result?.output === previous.result?.output ? "输出未变化" : "输出有变化"}；上次：${metrics(previous)}；本次：${metrics(row)}`;
}
export function parseFindings(text: string, rows: Row[]): Finding[] {
  const data: unknown = JSON.parse(
    text
      .trim()
      .replace(/^```(?:json)?\s*/, "")
      .replace(/\s*```$/, ""),
  );
  if (!Array.isArray(data) || data.length !== rows.length) throw new Error("AI 分析缺少逐项证据，请重新生成");
  const seen = new Set<string>();
  return data.map((f) => {
    if (
      !f ||
      typeof f.evidence !== "string" ||
      !/^E\d+$/.test(f.evidence) ||
      seen.has(f.evidence) ||
      !["正常", "异常", "未知"].includes(f.status) ||
      typeof f.reason !== "string" ||
      !f.reason.trim() ||
      f.reason.length > 2000
    )
      throw new Error("AI 分析格式或证据编号无效");
    const row = rows[Number(f.evidence.slice(1)) - 1];
    if (!row) throw new Error("AI 引用了不存在的证据");
    seen.add(f.evidence);
    // An LLM cannot turn a failed/partial observation into a healthy server.
    return {
      evidence: f.evidence,
      status:
        row.state !== "完成" || row.result?.truncated || (row.result?.output.length ?? 0) > 2000
          ? "未知"
          : f.status,
      reason: f.reason,
    };
  });
}
