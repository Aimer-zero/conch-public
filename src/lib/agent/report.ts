import { outputExcerpt } from "../outputExcerpt";
import { MAX_TOOL_OUTPUT_CHARS, type Entry } from "../agentContext";
import {
  CHARS_PER_TOKEN_ESTIMATE,
  resolveModelContextCharBudget,
  resolveModelContextWindowTokens,
} from "./budget";

/** Redact private keys, bearer tokens, URL creds, API keys, and sensitive KV/JSON pairs before exporting or copying Markdown reports. */
export function redactExportText(input: string): string {
  if (!input) return input;
  const s = input
    .replace(
      /-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----[\s\S]*?-----END [A-Z0-9 ]*PRIVATE KEY-----/g,
      "[REDACTED:PRIVATE_KEY]",
    )
    .replace(/-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----[\s\S]*/g, "[REDACTED:PRIVATE_KEY]")
    .replace(/(["']?authorization["']?\s*[:=]\s*["']?(?:bearer|basic|token)\s+)[^\s"',;]+/gi, "$1[REDACTED]")
    .replace(/\beyJ[A-Za-z0-9_-]{10,}\.eyJ[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}\b/g, "[REDACTED:JWT]")
    .replace(/\b(?:AKIA|ASIA)[0-9A-Z]{16}\b/g, "[REDACTED:AWS_KEY]")
    .replace(
      /\b(?:sk-(?:proj-|ant-|live-|test-)?[A-Za-z0-9_-]{20,}|(?:ghp|gho|ghu|ghs|ghr|github_pat)_[A-Za-z0-9_]{20,}|glpat-[A-Za-z0-9_-]{20,}|xox[baprs]-[A-Za-z0-9-]{10,})\b/g,
      "[REDACTED:API_KEY]",
    )
    .replace(/([a-zA-Z][a-zA-Z0-9+.-]{1,15}:\/\/[^:/\s@"']{1,64}:)([^@\s/'"]{3,})(@)/g, "$1[REDACTED]$3")
    .replace(
      /(["']?(?:[A-Z0-9_-]*[_-])?(?:password|passwd|secret|api[_-]?key|apikey|access[_-]?token|auth[_-]?token|refresh[_-]?token|private[_-]?key|client[_-]?secret|client-key-data)["']?\s*[:=]\s*")((?:[^"\\]|\\.)+)(")/gi,
      "$1[REDACTED]$3",
    )
    .replace(
      /(["']?(?:[A-Z0-9_-]*[_-])?(?:password|passwd|secret|api[_-]?key|apikey|access[_-]?token|auth[_-]?token|refresh[_-]?token|private[_-]?key|client[_-]?secret|client-key-data)["']?\s*[:=]\s*')((?:[^'\\]|\\.)+)(')/gi,
      "$1[REDACTED]$3",
    )
    .replace(
      /(["']?(?:[A-Z0-9_-]*[_-])?(?:password|passwd|secret|api[_-]?key|apikey|access[_-]?token|auth[_-]?token|refresh[_-]?token|private[_-]?key|client[_-]?secret|client-key-data)["']?\s*[:=]\s*)([^\s"'`,;}\]]{4,})/gi,
      "$1[REDACTED]",
    );
  return s;
}

export interface ContextUsage {
  chars: number;
  maxChars: number;
  percent: number;
  windowTokens: number;
  estimatedTokens: number;
}

export function estimateContextUsage(entries: Entry[], historyStart = 0, model?: string): ContextUsage {
  const active = entries.slice(historyStart);
  let chars = 0;
  for (const e of active) {
    if (e.kind === "output") {
      chars += Math.min(e.output.length, MAX_TOOL_OUTPUT_CHARS) + 180;
    } else if (e.kind === "summary") {
      chars += Math.min(e.text.length, 4000) + 80;
    } else if (e.kind === "user") {
      chars += e.text.length + 120;
    } else if (e.kind === "intent") {
      chars += e.command.length + e.title.length + 120;
    }
  }
  const windowTokens = resolveModelContextWindowTokens(model);
  const maxChars = resolveModelContextCharBudget(model);
  const estimatedTokens = Math.round(chars / CHARS_PER_TOKEN_ESTIMATE);
  const percent = Math.min(100, Math.round((chars / maxChars) * 100));
  return { chars, maxChars, percent, windowTokens, estimatedTokens };
}

export function exportAgentReportMarkdown(
  hostTitle: string,
  entries: Entry[],
  tokens: { input: number; output: number },
): string {
  const firstUser = entries.find((e): e is Extract<Entry, { kind: "user" }> => e.kind === "user");
  const title = firstUser ? firstUser.text.slice(0, 80) : `运维排查报告 · ${hostTitle}`;
  const lines: string[] = [
    `# ${title}`,
    "",
    `- **目标主机**：${hostTitle}`,
    `- **导出时间**：${new Date().toLocaleString()}`,
    `- **记录条数**：${entries.length} · Token：↑${tokens.input} ↓${tokens.output}`,
    "",
    "---",
    "",
  ];

  let step = 0;
  for (const e of entries) {
    switch (e.kind) {
      case "user":
        lines.push(`## 用户指令`, "", e.text, "");
        break;
      case "intent": {
        step += 1;
        const badge =
          e.outcome === "auto"
            ? "自动执行"
            : e.outcome === "approved"
              ? "已同意"
              : e.outcome === "modified"
                ? "已修改"
                : e.outcome === "rejected"
                  ? "已拒绝"
                  : "已拦截";
        lines.push(`### 步骤 ${step}：${e.title}（${badge}）`, "", "```sh", e.command, "```", "");
        break;
      }
      case "output":
        lines.push(
          `**执行结果**：\`exit ${e.code ?? "?"}\` · ${typeof e.durationMs === "number" ? `${e.durationMs}ms` : "耗时未知"}${e.truncated ? "（输出已截断）" : ""}`,
          "",
          "```text",
          outputExcerpt(redactExportText(e.output), 4000),
          "```",
          "",
        );
        break;
      case "summary":
        lines.push(`## 分析与结论`, "", e.text, "");
        break;
      case "error":
        lines.push(`> **异常**：${e.text}`, "");
        break;
    }
  }
  return redactExportText(lines.join("\n").trim()) + "\n";
}
