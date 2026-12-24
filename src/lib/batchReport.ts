import type { Check, Finding, Inspection, Row } from "./batchRecords";
import { tr } from "./i18n";

export interface BatchDeltaEntry {
  key: string;
  hostName: string;
  checkId: string;
  checkTitle: string;
  kind: "new_anomaly" | "recovered" | "persistent" | "healthy";
}

export interface BatchDeltaSummary {
  hasBaseline: boolean;
  baselineTime?: string;
  newAnomalies: BatchDeltaEntry[];
  recovered: BatchDeltaEntry[];
  persistent: BatchDeltaEntry[];
  byCellKey: Record<string, BatchDeltaEntry["kind"]>;
}

export type CellHealthStatus = "abnormal" | "normal" | "unknown";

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

function localizeCheckTitle(check: Check, en: boolean): string {
  return en && CHECK_TITLE_EN[check.id] && /[\u4e00-\u9fff]/.test(check.title)
    ? CHECK_TITLE_EN[check.id]
    : check.title;
}

function localizeRowError(error: string | undefined, en: boolean): string | undefined {
  if (!en || !error) return error;
  if (error === "上次任务未记录完成，未自动重试；请人工核查后重跑只读检查") {
    return "Previous task did not record completion and was not auto-retried; please verify manually and rerun read-only checks";
  }
  return error;
}

export function batchHostKey(row: Pick<Row, "hostId" | "host">): string {
  return row.hostId !== undefined ? `id:${row.hostId}` : `name:${row.host}`;
}

export function batchCellKey(row: Pick<Row, "hostId" | "host" | "check">): string {
  return `${batchHostKey(row)}::${row.check.id}`;
}

export function classifyRowHealth(row: Row, finding?: Finding): CellHealthStatus {
  if (finding?.status === "异常") return "abnormal";
  if (row.state === "失败") return "abnormal";
  if (row.state !== "完成") return "unknown";
  if (!row.result || row.result.truncated) return "unknown";
  if (row.result.code !== 0) return "abnormal";
  if (finding?.status === "未知") return "unknown";
  if (finding?.status === "正常") return "normal";
  return "normal";
}

function indexFindings(findings?: Finding[]): Map<string, Finding> {
  return new Map<string, Finding>((findings ?? []).map((f) => [f.evidence, f]));
}

export function computeBatchDelta(current: Inspection, baseline?: Inspection): BatchDeltaSummary {
  if (!baseline) {
    return {
      hasBaseline: false,
      newAnomalies: [],
      recovered: [],
      persistent: [],
      byCellKey: {},
    };
  }

  const baseFindings = indexFindings(baseline.findings);
  const baseByKey = new Map<string, { row: Row; status: CellHealthStatus }>();
  const baseByName = new Map<string, { row: Row; status: CellHealthStatus }>();

  baseline.rows.forEach((row, index) => {
    const finding = baseFindings.get(`E${index + 1}`);
    const status = classifyRowHealth(row, finding);
    const record = { row, status };
    baseByKey.set(batchCellKey(row), record);
    baseByName.set(`name:${row.host}::${row.check.id}`, record);
  });

  const currFindings = indexFindings(current.findings);
  const newAnomalies: BatchDeltaEntry[] = [];
  const recovered: BatchDeltaEntry[] = [];
  const persistent: BatchDeltaEntry[] = [];
  const byCellKey: Record<string, BatchDeltaEntry["kind"]> = {};

  current.rows.forEach((row, index) => {
    const key = batchCellKey(row);
    const finding = currFindings.get(`E${index + 1}`);
    const currStatus = classifyRowHealth(row, finding);

    let baseMatch = baseByKey.get(key);
    if (!baseMatch) {
      const nameCandidate = baseByName.get(`name:${row.host}::${row.check.id}`);
      if (nameCandidate && (row.hostId === undefined || nameCandidate.row.hostId === undefined)) {
        baseMatch = nameCandidate;
      }
    }

    if (currStatus === "unknown") return;

    const prevStatus = baseMatch?.status;
    let kind: BatchDeltaEntry["kind"];
    if (currStatus === "abnormal") {
      kind = prevStatus === "abnormal" ? "persistent" : "new_anomaly";
    } else {
      kind = prevStatus === "abnormal" ? "recovered" : "healthy";
    }

    byCellKey[key] = kind;
    const entry: BatchDeltaEntry = {
      key,
      hostName: row.host,
      checkId: row.check.id,
      checkTitle: row.check.title,
      kind,
    };

    if (kind === "new_anomaly") newAnomalies.push(entry);
    else if (kind === "recovered") recovered.push(entry);
    else if (kind === "persistent") persistent.push(entry);
  });

  return {
    hasBaseline: true,
    baselineTime: baseline.createdAt,
    newAnomalies,
    recovered,
    persistent,
    byCellKey,
  };
}

const PEM_PRIVATE_KEY_RE =
  /-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----[\s\S]*?-----END [A-Z0-9 ]*PRIVATE KEY-----/g;
const BEARER_TOKEN_RE = /\b(Bearer)\s+(?!\[REDACTED\])([^\s"',;}\])]+)/gi;
const QUOTED_SECRET_KV_RE =
  /(\b[A-Za-z0-9_.-]*(?:password|passwd|api[_-]?key|access[_-]?token|refresh[_-]?token|auth[_-]?token|token|client[_-]?secret|secret)\b["']?\s*[:=]\s*)(["'])(?:\\.|(?!\2)[^\\\r\n])+\2/gi;
const UNQUOTED_SECRET_KV_RE =
  /(\b[A-Za-z0-9_.-]*(?:password|passwd|api[_-]?key|access[_-]?token|refresh[_-]?token|auth[_-]?token|token|client[_-]?secret|secret)\b\s*[:=]\s*)(?!\[REDACTED\])([^\s"',;}\])&]+)/gi;

export function redactReportText(text: string): string {
  if (!text) return text;
  return text
    .replace(PEM_PRIVATE_KEY_RE, "[REDACTED PRIVATE KEY]")
    .replace(BEARER_TOKEN_RE, "$1 [REDACTED]")
    .replace(QUOTED_SECRET_KV_RE, "$1$2[REDACTED]$2")
    .replace(UNQUOTED_SECRET_KV_RE, "$1[REDACTED]");
}

export function escapeHtml(text: string): string {
  return text
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;")
    .replace(/'/g, "&#39;");
}

export function buildReportFilename(record: Inspection, ext: "md" | "html"): string {
  const slug =
    record.title
      .trim()
      .replace(/[^\w\u4e00-\u9fa5.-]+/g, "-")
      .replace(/^-+|-+$/g, "")
      .slice(0, 40) || "inspection";
  const stamp = record.createdAt.replace(/[:.]/g, "-").slice(0, 19) || String(Date.now());
  return `conch-inspection-${slug}-${stamp}.${ext}`;
}

interface MatrixModel {
  hosts: { key: string; alias: string }[];
  checks: Check[];
  cells: Map<
    string,
    {
      row: Row;
      evidenceNum: string;
      finding?: Finding;
      status: CellHealthStatus;
      deltaKind?: BatchDeltaEntry["kind"];
    }
  >;
  counts: { normal: number; unknown: number; abnormal: number };
  delta: BatchDeltaSummary;
}

function buildMatrixModel(record: Inspection, baseline?: Inspection): MatrixModel {
  const delta = computeBatchDelta(record, baseline);
  const findingsByEv = indexFindings(record.findings);
  const hosts: { key: string; alias: string }[] = [];
  const hostSeen = new Set<string>();
  const checks: Check[] = [];
  const checkSeen = new Set<string>();
  const cells = new Map<
    string,
    {
      row: Row;
      evidenceNum: string;
      finding?: Finding;
      status: CellHealthStatus;
      deltaKind?: BatchDeltaEntry["kind"];
    }
  >();
  const counts = { normal: 0, unknown: 0, abnormal: 0 };

  record.rows.forEach((row, index) => {
    const hKey = batchHostKey(row);
    if (!hostSeen.has(hKey)) {
      hostSeen.add(hKey);
      hosts.push({ key: hKey, alias: row.host });
    }
    if (!checkSeen.has(row.check.id)) {
      checkSeen.add(row.check.id);
      checks.push(row.check);
    }
    const evidenceNum = `E${index + 1}`;
    const finding = findingsByEv.get(evidenceNum);
    const status = classifyRowHealth(row, finding);
    if (status === "normal") counts.normal += 1;
    else if (status === "abnormal") counts.abnormal += 1;
    else counts.unknown += 1;

    const cKey = batchCellKey(row);
    cells.set(cKey, {
      row,
      evidenceNum,
      finding,
      status,
      deltaKind: delta.byCellKey[cKey],
    });
  });

  return { hosts, checks, cells, counts, delta };
}

function escapeMdCell(text: string): string {
  return text.replace(/\|/g, "\\|").replace(/\r?\n/g, " ");
}

function formatStatusLabel(status: CellHealthStatus, en: boolean): string {
  if (status === "normal") return tr(en, "v27.batch.healthy");
  if (status === "abnormal") return tr(en, "v27.batch.abnormal");
  return tr(en, "v27.batch.warningUnknown");
}

function formatDeltaShortTag(kind: BatchDeltaEntry["kind"] | undefined, en: boolean): string {
  if (kind === "new_anomaly") return tr(en, "v27.batch.new");
  if (kind === "recovered") return tr(en, "v27.batch.rec");
  if (kind === "persistent") return tr(en, "v27.batch.persist");
  return "";
}

function snippetFence(text: string): string {
  const maxTicks = Math.max(2, ...[...text.matchAll(/`+/g)].map((m) => m[0].length));
  return "`".repeat(maxTicks + 1);
}

export function formatBatchReportMarkdown(
  record: Inspection,
  baseline: Inspection | undefined,
  en: boolean,
): string {
  const model = buildMatrixModel(record, baseline);
  const { hosts, checks, cells, counts, delta } = model;
  const title = redactReportText(record.title || tr(en, "v27.batch.batchInspectionReport"));
  const lines: string[] = [];

  lines.push(`# ${title}`);
  lines.push("");
  lines.push(`> ${tr(en, "v27.batch.sensitiveCredentialsBearerTokensPasswords")}`);
  lines.push("");

  lines.push(`## ${tr(en, "v27.batch.executiveSummary")}`);
  lines.push("");
  lines.push(`- **${tr(en, "v27.batch.timestamp")}**: \`${record.createdAt}\``);
  if (delta.hasBaseline) {
    lines.push(`- **${tr(en, "v27.batch.baseline")}**: \`${delta.baselineTime ?? "-"}\``);
  }
  lines.push(
    `- **${tr(en, "v27.batch.scope")}**: ${
      en
        ? `${hosts.length} hosts × ${checks.length} checks (${record.rows.length} cells)`
        : `${hosts.length} 台主机 × ${checks.length} 项检查（共 ${record.rows.length} 格）`
    }`,
  );
  lines.push(
    `- **${tr(en, "v27.batch.healthBreakdown")}**: ${
      en
        ? `Healthy ${counts.normal} · Warning/Unknown ${counts.unknown} · Abnormal/Failed ${counts.abnormal}`
        : `正常 ${counts.normal} · 告警/未知 ${counts.unknown} · 异常/失败 ${counts.abnormal}`
    }`,
  );

  if (record.summary.trim()) {
    lines.push("");
    lines.push(`### ${tr(en, "v27.batch.aiSummary")}`);
    lines.push("");
    lines.push(redactReportText(record.summary.trim()));
  }

  if (delta.hasBaseline) {
    lines.push("");
    lines.push(`## ${tr(en, "v27.batch.baselineDeltaDiff")}`);
    lines.push("");
    const totalChanges = delta.newAnomalies.length + delta.recovered.length + delta.persistent.length;
    if (totalChanges === 0) {
      lines.push(tr(en, "v27.batch.noStatusRegressionsOrAnomalies"));
    } else {
      lines.push(
        en
          ? `- **+${delta.newAnomalies.length} New Anomalies** · **✓${delta.recovered.length} Recovered** · **↻${delta.persistent.length} Persistent**`
          : `- **+${delta.newAnomalies.length} 新增异常** · **✓${delta.recovered.length} 已恢复** · **↻${delta.persistent.length} 持续异常**`,
      );
      if (delta.newAnomalies.length > 0) {
        lines.push("");
        lines.push(`### ${tr(en, "v27.batch.newAnomalies")}`);
        for (const item of delta.newAnomalies) {
          const checkLabel = localizeCheckTitle(
            { id: item.checkId, title: item.checkTitle, command: "" },
            en,
          );
          lines.push(`- **${item.hostName}** / ${checkLabel} (\`${item.checkId}\`)`);
        }
      }
      if (delta.recovered.length > 0) {
        lines.push("");
        lines.push(`### ${tr(en, "v27.batch.recovered")}`);
        for (const item of delta.recovered) {
          const checkLabel = localizeCheckTitle(
            { id: item.checkId, title: item.checkTitle, command: "" },
            en,
          );
          lines.push(`- **${item.hostName}** / ${checkLabel} (\`${item.checkId}\`)`);
        }
      }
      if (delta.persistent.length > 0) {
        lines.push("");
        lines.push(`### ${tr(en, "v27.batch.persistentAnomalies")}`);
        for (const item of delta.persistent) {
          const checkLabel = localizeCheckTitle(
            { id: item.checkId, title: item.checkTitle, command: "" },
            en,
          );
          lines.push(`- **${item.hostName}** / ${checkLabel} (\`${item.checkId}\`)`);
        }
      }
    }
  }

  lines.push("");
  lines.push(`## ${tr(en, "v27.batch.hostCheckStatusMatrix")}`);
  lines.push("");

  if (hosts.length && checks.length) {
    const headerCells = [
      tr(en, "v27.batch.host"),
      ...checks.map((c) => escapeMdCell(localizeCheckTitle(c, en))),
    ];
    lines.push(`| ${headerCells.join(" | ")} |`);
    lines.push(`| ${headerCells.map(() => "---").join(" | ")} |`);
    for (const h of hosts) {
      const rowCells = [escapeMdCell(h.alias)];
      for (const c of checks) {
        const cell = cells.get(`${h.key}::${c.id}`);
        if (!cell) {
          rowCells.push("-");
          continue;
        }
        const statusText = formatStatusLabel(cell.status, en);
        const tag = formatDeltaShortTag(cell.deltaKind, en);
        rowCells.push(escapeMdCell(`${statusText}${tag ? ` [${tag}]` : ""} (${cell.evidenceNum})`));
      }
      lines.push(`| ${rowCells.join(" | ")} |`);
    }
  } else {
    lines.push(tr(en, "v27.batch.noInspectionRowsRecorded"));
  }

  const issueCells = [...cells.values()].filter((c) => c.status !== "normal");
  lines.push("");
  lines.push(`## ${tr(en, "v27.batch.redactedAbnormalWarningEvidence")}`);
  lines.push("");

  if (issueCells.length === 0) {
    lines.push(tr(en, "v27.batch.allChecksCompletedCleanlyWith"));
  } else {
    for (const cell of issueCells) {
      const checkLabel = localizeCheckTitle(cell.row.check, en);
      const tag = formatDeltaShortTag(cell.deltaKind, en);
      const statusText = formatStatusLabel(cell.status, en);
      const stateText = en ? ROW_STATE_EN[cell.row.state] : cell.row.state;
      lines.push(
        `### [${cell.evidenceNum}] ${cell.row.host} / ${checkLabel} — ${statusText}${tag ? ` [${tag}]` : ""}`,
      );
      lines.push("");
      lines.push(`- **${tr(en, "v27.batch.state")}**: ${stateText}`);
      lines.push(`- **${tr(en, "v27.batch.command")}**: \`${redactReportText(cell.row.check.command)}\``);
      if (cell.row.result) {
        lines.push(
          `- **${tr(en, "v27.batch.execution")}**: ${
            en
              ? `Exit ${cell.row.result.code ?? "unknown"} · ${cell.row.result.durationMs} ms`
              : `退出码 ${cell.row.result.code ?? "未知"} · ${cell.row.result.durationMs} ms`
          }`,
        );
      }
      if (cell.finding) {
        const verdict = en ? FINDING_STATUS_EN[cell.finding.status] : cell.finding.status;
        lines.push(
          `- **${tr(en, "v27.batch.aiVerdict")}** (${verdict}): ${redactReportText(cell.finding.reason)}`,
        );
      }
      const rawSnippet =
        localizeRowError(cell.row.error, en) || cell.row.result?.output || tr(en, "v27.batch.noOutput");
      const redactedSnippet = redactReportText(rawSnippet).slice(0, 2000);
      const fence = snippetFence(redactedSnippet);
      lines.push("");
      lines.push(`${fence}text`);
      lines.push(redactedSnippet);
      lines.push(fence);
      lines.push("");
    }
  }

  return `${lines.join("\n").trimEnd()}\n`;
}

export function formatBatchReportHtml(
  record: Inspection,
  baseline: Inspection | undefined,
  en: boolean,
): string {
  const model = buildMatrixModel(record, baseline);
  const { hosts, checks, cells, counts, delta } = model;
  const rawTitle = redactReportText(record.title || tr(en, "v27.batch.batchInspectionReport"));
  const safeTitle = escapeHtml(rawTitle);
  const safeTime = escapeHtml(record.createdAt);
  const lang = tr(en, "v27.batch.en");

  const deltaTotal = delta.newAnomalies.length + delta.recovered.length + delta.persistent.length;

  const deltaSectionHtml = delta.hasBaseline
    ? `<section class="card">
        <div class="card-head">
          <h2>${escapeHtml(tr(en, "v27.batch.baselineDeltaDiff"))}</h2>
          <span class="mono muted">${escapeHtml(tr(en, "v27.batch.baseline2"))}: ${escapeHtml(delta.baselineTime ?? "-")}</span>
        </div>
        ${
          deltaTotal === 0
            ? `<p class="muted">${escapeHtml(tr(en, "v27.batch.noStatusRegressionsOrAnomalies"))}</p>`
            : `<div class="badge-row">
                ${
                  delta.newAnomalies.length > 0
                    ? `<span class="badge danger">+${delta.newAnomalies.length} ${escapeHtml(
                        en ? (delta.newAnomalies.length === 1 ? "New Anomaly" : "New Anomalies") : "新增异常",
                      )}</span>`
                    : ""
                }
                ${
                  delta.recovered.length > 0
                    ? `<span class="badge ok">✓${delta.recovered.length} ${escapeHtml(
                        tr(en, "v27.batch.recovered"),
                      )}</span>`
                    : ""
                }
                ${
                  delta.persistent.length > 0
                    ? `<span class="badge warn">↻${delta.persistent.length} ${escapeHtml(
                        tr(en, "v27.batch.persistent"),
                      )}</span>`
                    : ""
                }
              </div>
              <ul class="delta-list">
                ${[...delta.newAnomalies, ...delta.recovered, ...delta.persistent]
                  .map((item) => {
                    const cls =
                      item.kind === "new_anomaly" ? "danger" : item.kind === "recovered" ? "ok" : "warn";
                    const tag = formatDeltaShortTag(item.kind, en);
                    const checkLabel = localizeCheckTitle(
                      { id: item.checkId, title: item.checkTitle, command: "" },
                      en,
                    );
                    return `<li><span class="tag ${cls}">${escapeHtml(tag)}</span><strong>${escapeHtml(
                      item.hostName,
                    )}</strong> <span class="muted">/</span> ${escapeHtml(
                      checkLabel,
                    )} <code class="mono muted">${escapeHtml(item.checkId)}</code></li>`;
                  })
                  .join("")}
              </ul>`
        }
      </section>`
    : "";

  const summaryHtml = record.summary.trim()
    ? `<section class="card">
        <div class="card-head"><h2>${escapeHtml(tr(en, "v27.batch.aiSummary"))}</h2></div>
        <p class="summary-text">${escapeHtml(redactReportText(record.summary.trim()))}</p>
      </section>`
    : "";

  const matrixTableHtml =
    hosts.length && checks.length
      ? `<div class="table-wrap">
          <table>
            <thead>
              <tr>
                <th>${escapeHtml(tr(en, "v27.batch.targetHost"))}</th>
                ${checks
                  .map(
                    (c) =>
                      `<th title="${escapeHtml(redactReportText(c.command))}">${escapeHtml(
                        localizeCheckTitle(c, en),
                      )}</th>`,
                  )
                  .join("")}
              </tr>
            </thead>
            <tbody>
              ${hosts
                .map(
                  (h) => `<tr>
                    <th scope="row">${escapeHtml(h.alias)}</th>
                    ${checks
                      .map((c) => {
                        const cell = cells.get(`${h.key}::${c.id}`);
                        if (!cell) return `<td class="cell-empty">—</td>`;
                        const tone =
                          cell.status === "normal" ? "ok" : cell.status === "abnormal" ? "danger" : "warn";
                        const tag = formatDeltaShortTag(cell.deltaKind, en);
                        const deltaCls =
                          cell.deltaKind === "new_anomaly"
                            ? "danger"
                            : cell.deltaKind === "recovered"
                              ? "ok"
                              : "warn";
                        return `<td>
                          <span class="pill ${tone}">
                            ${escapeHtml(formatStatusLabel(cell.status, en))}
                            <span class="mono ev">${escapeHtml(cell.evidenceNum)}</span>
                            ${tag ? `<span class="delta-chip ${deltaCls}">${escapeHtml(tag)}</span>` : ""}
                          </span>
                        </td>`;
                      })
                      .join("")}
                  </tr>`,
                )
                .join("")}
            </tbody>
          </table>
        </div>`
      : `<p class="muted">${escapeHtml(tr(en, "v27.batch.noInspectionRowsRecorded2"))}</p>`;

  const issueCells = [...cells.values()].filter((c) => c.status !== "normal");
  const evidenceHtml =
    issueCells.length === 0
      ? `<p class="muted">${escapeHtml(tr(en, "v27.batch.allChecksCompletedCleanlyWith"))}</p>`
      : issueCells
          .map((cell) => {
            const tone = cell.status === "abnormal" ? "danger" : "warn";
            const checkLabel = localizeCheckTitle(cell.row.check, en);
            const tag = formatDeltaShortTag(cell.deltaKind, en);
            const deltaCls =
              cell.deltaKind === "new_anomaly" ? "danger" : cell.deltaKind === "recovered" ? "ok" : "warn";
            const rawSnippet =
              localizeRowError(cell.row.error, en) || cell.row.result?.output || tr(en, "v27.batch.noOutput");
            const safeSnippet = escapeHtml(redactReportText(rawSnippet).slice(0, 2000));
            const safeCmd = escapeHtml(redactReportText(cell.row.check.command));
            const execMeta = cell.row.result
              ? en
                ? `Exit ${cell.row.result.code ?? "unknown"} · ${cell.row.result.durationMs} ms`
                : `退出码 ${cell.row.result.code ?? "未知"} · ${cell.row.result.durationMs} ms`
              : en
                ? ROW_STATE_EN[cell.row.state]
                : cell.row.state;
            const findingHtml = cell.finding
              ? `<div class="verdict"><strong>${escapeHtml(
                  en
                    ? `AI Verdict (${FINDING_STATUS_EN[cell.finding.status]}): `
                    : `AI 研判（${cell.finding.status}）：`,
                )}</strong>${escapeHtml(redactReportText(cell.finding.reason))}</div>`
              : "";
            return `<article class="evidence-card ${tone}">
              <div class="evidence-head">
                <div class="evidence-title">
                  <span class="mono ev-badge">[${escapeHtml(cell.evidenceNum)}]</span>
                  <strong>${escapeHtml(cell.row.host)}</strong>
                  <span class="muted">/</span>
                  <span>${escapeHtml(checkLabel)}</span>
                  <span class="pill ${tone}">${escapeHtml(formatStatusLabel(cell.status, en))}</span>
                  ${tag ? `<span class="tag ${deltaCls}">${escapeHtml(tag)}</span>` : ""}
                </div>
                <span class="mono muted">${escapeHtml(execMeta)}</span>
              </div>
              <div class="cmd mono">$ ${safeCmd}</div>
              ${findingHtml}
              <pre class="mono">${safeSnippet}</pre>
            </article>`;
          })
          .join("");

  return `<!DOCTYPE html>
<html lang="${lang}">
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width, initial-scale=1">
  <title>${safeTitle}</title>
  <style>
    :root {
      --bg: #0e0e10;
      --sidebar: #111113;
      --panel: #151518;
      --raised: #1d1d21;
      --edge: #232328;
      --text: #f4f4f6;
      --muted: #8a8a93;
      --silver: #a1a1aa;
      --ok: #4cc38a;
      --warn: #d99b52;
      --danger: #e56b6f;
    }
    * { box-sizing: border-box; }
    body {
      margin: 0;
      padding: 28px 20px 48px;
      background: var(--bg);
      color: var(--text);
      font-family: -apple-system, BlinkMacSystemFont, "SF Pro Text", "PingFang SC", "Segoe UI", sans-serif;
      font-size: 13px;
      line-height: 1.55;
    }
    .wrap { max-width: 1120px; margin: 0 auto; display: flex; flex-direction: column; gap: 16px; }
    .mono { font-family: ui-monospace, SFMono-Regular, Menlo, Monaco, Consolas, monospace; }
    .muted { color: var(--muted); }
    .hero {
      background: var(--panel);
      border: 1px solid var(--edge);
      border-radius: 12px;
      padding: 20px 22px;
    }
    .hero-top { display: flex; flex-wrap: wrap; align-items: baseline; justify-content: space-between; gap: 8px; }
    h1 { margin: 0; font-size: 18px; font-weight: 600; letter-spacing: -0.01em; }
    h2 { margin: 0; font-size: 13px; font-weight: 600; color: var(--text); }
    .notice { margin: 8px 0 0; font-size: 11.5px; color: var(--silver); }
    .stats {
      margin-top: 16px;
      display: grid;
      grid-template-columns: repeat(auto-fit, minmax(150px, 1fr));
      gap: 10px;
    }
    .stat {
      background: var(--sidebar);
      border: 1px solid var(--edge);
      border-radius: 8px;
      padding: 10px 12px;
    }
    .stat-label { font-size: 11px; color: var(--muted); }
    .stat-val { margin-top: 4px; font-size: 18px; font-weight: 600; font-variant-numeric: tabular-nums; }
    .stat-val.ok { color: var(--ok); }
    .stat-val.warn { color: var(--warn); }
    .stat-val.danger { color: var(--danger); }
    .card {
      background: var(--panel);
      border: 1px solid var(--edge);
      border-radius: 12px;
      padding: 16px 20px;
    }
    .card-head {
      display: flex;
      flex-wrap: wrap;
      align-items: center;
      justify-content: space-between;
      gap: 8px;
      margin-bottom: 12px;
    }
    .summary-text { margin: 0; white-space: pre-wrap; color: #e4e4e7; }
    .badge-row { display: flex; flex-wrap: wrap; gap: 8px; margin-bottom: 10px; }
    .badge, .pill, .tag {
      display: inline-flex;
      align-items: center;
      gap: 6px;
      border-radius: 6px;
      border: 1px solid var(--edge);
      font-size: 11px;
      font-weight: 500;
      font-variant-numeric: tabular-nums;
    }
    .badge { padding: 3px 9px; }
    .pill { padding: 3px 8px; }
    .tag { padding: 1px 6px; font-size: 10px; font-weight: 600; }
    .ok { color: var(--ok); border-color: rgba(76, 195, 138, 0.32); background: rgba(76, 195, 138, 0.1); }
    .warn { color: var(--warn); border-color: rgba(217, 155, 82, 0.34); background: rgba(217, 155, 82, 0.1); }
    .danger { color: var(--danger); border-color: rgba(229, 107, 111, 0.36); background: rgba(229, 107, 111, 0.11); }
    .delta-list { list-style: none; padding: 0; margin: 0; display: flex; flex-direction: column; gap: 6px; }
    .delta-list li { display: flex; flex-wrap: wrap; align-items: center; gap: 6px; font-size: 12px; }
    .table-wrap { overflow-x: auto; border: 1px solid var(--edge); border-radius: 8px; }
    table { width: 100%; border-collapse: collapse; font-size: 12px; }
    th, td { padding: 8px 10px; border-bottom: 1px solid var(--edge); text-align: left; }
    thead th { background: var(--sidebar); color: var(--silver); font-weight: 500; text-align: center; }
    thead th:first-child, tbody th { text-align: left; background: var(--sidebar); }
    tbody td { text-align: center; }
    tbody tr:last-child th, tbody tr:last-child td { border-bottom: 0; }
    .cell-empty { color: var(--muted); }
    .ev { opacity: 0.72; font-size: 10px; }
    .delta-chip {
      font-size: 9.5px;
      font-weight: 600;
      padding: 0 4px;
      border-radius: 4px;
      border: 1px solid currentColor;
    }
    .evidence-card {
      background: var(--sidebar);
      border: 1px solid var(--edge);
      border-left: 3px solid var(--warn);
      border-radius: 8px;
      padding: 12px 14px;
      margin-bottom: 10px;
    }
    .evidence-card:last-child { margin-bottom: 0; }
    .evidence-card.danger { border-left-color: var(--danger); }
    .evidence-head {
      display: flex;
      flex-wrap: wrap;
      align-items: center;
      justify-content: space-between;
      gap: 8px;
    }
    .evidence-title { display: flex; flex-wrap: wrap; align-items: center; gap: 6px; }
    .ev-badge {
      background: var(--raised);
      border: 1px solid var(--edge);
      border-radius: 4px;
      padding: 1px 5px;
      font-size: 10.5px;
      color: var(--text);
    }
    .cmd { margin-top: 6px; font-size: 11px; color: var(--silver); word-break: break-all; }
    .verdict {
      margin-top: 8px;
      padding: 8px 10px;
      border-radius: 6px;
      background: var(--panel);
      border: 1px solid var(--edge);
      font-size: 12px;
      color: #e4e4e7;
    }
    pre {
      margin: 8px 0 0;
      padding: 10px 12px;
      border-radius: 6px;
      background: var(--bg);
      border: 1px solid var(--edge);
      color: #e4e4e7;
      font-size: 11px;
      line-height: 1.5;
      white-space: pre-wrap;
      word-break: break-all;
      max-height: 320px;
      overflow: auto;
    }
    @media print {
      :root {
        --bg: #ffffff;
        --sidebar: #f7f7f8;
        --panel: #ffffff;
        --raised: #f4f4f5;
        --edge: #d4d4d8;
        --text: #111113;
        --muted: #52525b;
        --silver: #3f3f46;
        --ok: #15803d;
        --warn: #b45309;
        --danger: #b91c1c;
      }
      body { padding: 0; }
      .summary-text, .verdict, pre { color: #18181b; }
      pre { max-height: none; overflow: visible; }
    }
  </style>
</head>
<body>
  <main class="wrap">
    <header class="hero">
      <div class="hero-top">
        <h1>${safeTitle}</h1>
        <span class="mono muted">${safeTime}</span>
      </div>
      <p class="notice">${escapeHtml(tr(en, "v27.batch.redactedShareableReportBearerTokens"))}</p>
      <div class="stats">
        <div class="stat">
          <div class="stat-label">${escapeHtml(tr(en, "v27.batch.hostsChecks"))}</div>
          <div class="stat-val">${hosts.length} × ${checks.length}</div>
        </div>
        <div class="stat">
          <div class="stat-label">${escapeHtml(tr(en, "v27.batch.healthy"))}</div>
          <div class="stat-val ok">${counts.normal}</div>
        </div>
        <div class="stat">
          <div class="stat-label">${escapeHtml(tr(en, "v27.batch.warningUnknown2"))}</div>
          <div class="stat-val warn">${counts.unknown}</div>
        </div>
        <div class="stat">
          <div class="stat-label">${escapeHtml(tr(en, "v27.batch.abnormalFailed"))}</div>
          <div class="stat-val danger">${counts.abnormal}</div>
        </div>
      </div>
    </header>
    ${summaryHtml}
    ${deltaSectionHtml}
    <section class="card">
      <div class="card-head">
        <h2>${escapeHtml(tr(en, "v27.batch.hostCheckStatusMatrix"))}</h2>
        <span class="mono muted">${record.rows.length} ${escapeHtml(tr(en, "v27.batch.cells"))}</span>
      </div>
      ${matrixTableHtml}
    </section>
    <section class="card">
      <div class="card-head">
        <h2>${escapeHtml(tr(en, "v27.batch.redactedAbnormalWarningEvidence2"))}</h2>
        <span class="mono muted">${issueCells.length} ${escapeHtml(tr(en, "v27.batch.items"))}</span>
      </div>
      ${evidenceHtml}
    </section>
  </main>
</body>
</html>
`;
}
