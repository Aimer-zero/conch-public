import { useEffect, useState } from "react";
import { useI18n } from "../../lib/i18n";
import type { ExternalMcpCallMeta, Verdict } from "../../lib/types";
import { extractCommandDiffPreview } from "../../lib/agent/diffPreview";

export type IntentOutcome = "approved" | "auto" | "rejected" | "modified" | "blocked";

// 状态徽章：已同意/自动执行 绿、已拒绝 红、已修改 蓝
const OUTCOME_BADGE: Record<IntentOutcome, { text: string; cls: string }> = {
  approved: { text: "✓ 已同意", cls: "text-ok" },
  auto: { text: "✓ 自动执行", cls: "text-ok" },
  rejected: { text: "✗ 已拒绝", cls: "text-danger" },
  modified: { text: "✎ 已修改", cls: "text-accent" },
  blocked: { text: "", cls: "text-warn" },
};

function dotCls(level: Verdict["level"] | null): string {
  switch (level) {
    case "safe":
      return "bg-ok";
    case "dangerous":
      return "bg-danger";
    case "cautious":
      return "bg-warn";
    default:
      return "bg-neutral-500 animate-pulse"; // 裁决未回
  }
}

interface Props {
  checkpoint?: import("../../lib/agentOperations").CommandCheckpoint;
  mcpCall?: ExternalMcpCallMeta;
  title: string;
  command: string;
  workingDirectory?: string;
  explanation: string;
  /** 风险等级；null = 裁决仍在途 */
  level: Verdict["level"] | null;
  reason?: string | null;
  /** 历史卡片：已裁决落档的 outcome */
  outcome?: IntentOutcome;
  /** 待审批卡片：phase === awaiting_approval 且 pendingTool 存在 */
  pending?: boolean;
  reviewing?: boolean;
  /** 生产环境写操作需二次确认 */
  requireDoubleConfirm?: boolean;
  modifying?: boolean;
  editValue?: string;
  onEditValue?: (v: string) => void;
  onApprove?: () => void;
  onModifyStart?: () => void;
  onModifySubmit?: () => void;
  onModifyCancel?: () => void;
  onReject?: () => void;
  onRunInShell?: () => void;
  onSaveSnippet?: () => void;
}

export function IntentCard(p: Props) {
  const { t } = useI18n();
  const [prodArmed, setProdArmed] = useState(false);
  useEffect(() => {
    setProdArmed(false);
  }, [p.command, p.pending, p.requireDoubleConfirm]);
  const dangerous = p.level === "dangerous";
  const diffPreview = extractCommandDiffPreview(p.command);
  return (
    <div
      data-testid="intent-card"
      className={`rounded-xl border bg-panel/90 px-4 py-3.5 shadow-xs ${dangerous ? "border-danger/60" : p.pending ? "border-warn/50" : "border-edge"}`}
    >
      <div className="flex flex-wrap items-center gap-2">
        <span className={`h-2 w-2 shrink-0 rounded-full ${dotCls(p.level)}`} />
        <span className="min-w-0 truncate text-[13px] font-medium text-neutral-100">{p.title}</span>
        {p.mcpCall && (
          <span className="shrink-0 rounded-full border border-accent/40 bg-accent/10 px-2 py-0.5 font-mono text-[10px] font-medium text-accent">
            外部 MCP · {p.mcpCall.serverName}/{p.mcpCall.toolName}
          </span>
        )}
        {p.pending && (
          <span className="ml-auto shrink-0 rounded-full bg-warn/15 px-2 py-0.5 text-[10px] font-medium text-warn">
            {p.reviewing ? t("agent.taskReviewing") : "等待确认"}
          </span>
        )}
        {dangerous && (
          <span className="shrink-0 rounded-full border border-danger/40 bg-danger/12 px-2 py-0.5 text-[10px] font-medium text-danger">
            高危
          </span>
        )}
        {!p.pending && p.outcome && (
          <span className={`ml-auto shrink-0 text-xs ${OUTCOME_BADGE[p.outcome].cls}`}>
            {p.outcome === "blocked" ? t("agent.notExecuted") : OUTCOME_BADGE[p.outcome].text}
          </span>
        )}
      </div>

      {dangerous && p.reason && <p className="mt-1.5 text-xs text-danger/90">{p.reason}</p>}

      {p.workingDirectory && (
        <p className="mt-2 break-all font-mono text-[11px] text-weak">执行目录：{p.workingDirectory}</p>
      )}
      <pre className="mt-2.5 overflow-x-auto whitespace-pre-wrap break-all rounded-lg border border-edge bg-bg px-3 py-2 font-mono text-xs text-neutral-100">
        {p.command}
      </pre>
      {diffPreview && (
        <details
          className="mt-2 rounded-lg border border-edge/80 bg-[#0b0b0e] px-3 py-2 text-[11px]"
          open={p.pending}
        >
          <summary className="cursor-pointer font-mono text-neutral-300">
            变更内容预览（
            {diffPreview.kind === "sed"
              ? "替换 Diff"
              : diffPreview.kind === "kubectl-apply"
                ? "K8s Manifest"
                : "写入文件"}{" "}
            · {diffPreview.targetPath}）
          </summary>
          <pre className="mt-1.5 max-h-48 overflow-auto font-mono text-[11px] leading-5">
            {diffPreview.lines.map((line, i) => (
              <div
                key={i}
                className={
                  line.type === "add"
                    ? "bg-ok/10 px-1.5 text-ok"
                    : line.type === "del"
                      ? "bg-danger/10 px-1.5 text-danger"
                      : "px-1.5 text-neutral-300"
                }
              >
                <span className="mr-1.5 select-none opacity-70">
                  {line.type === "add" ? "+" : line.type === "del" ? "-" : " "}
                </span>
                <span>{line.text}</span>
              </div>
            ))}
          </pre>
        </details>
      )}
      <p className="mt-2 text-xs text-neutral-400">{p.explanation}</p>
      {p.checkpoint?.plan && (
        <details
          className="mt-2.5 rounded-lg border border-edge/70 bg-bg/50 px-3 py-2 text-xs text-weak"
          open={p.pending}
        >
          <summary className="cursor-pointer font-medium text-neutral-300">变更验证与回滚方案</summary>
          <p className="mt-2 whitespace-pre-wrap">影响：{p.checkpoint.plan.impact}</p>
          <p className="mt-2">验证命令</p>
          <pre className="whitespace-pre-wrap break-all font-mono">{p.checkpoint.plan.verify.command}</pre>
          <p className="mt-1">
            预期完整行：<code>{p.checkpoint.plan.verify.expect}</code>
          </p>
          {p.checkpoint.plan.rollback ? (
            <>
              <p className="mt-2">回滚命令（另行确认）</p>
              <pre className="whitespace-pre-wrap break-all font-mono">
                {p.checkpoint.plan.rollback.command}
              </pre>
              <p className="mt-1">
                回滚验证：<code>{p.checkpoint.plan.rollback.verify.command}</code> →{" "}
                <code>{p.checkpoint.plan.rollback.verify.expect}</code>
              </p>
            </>
          ) : (
            <p className="mt-2 text-warn">无法回滚：{p.checkpoint.plan.rollbackUnavailable}</p>
          )}
        </details>
      )}

      {p.pending &&
        !p.reviewing &&
        (p.modifying ? (
          <div className="mt-3 flex items-center gap-2">
            <input
              autoFocus
              value={p.editValue ?? ""}
              onChange={(e) => p.onEditValue?.(e.target.value)}
              onKeyDown={(e) => {
                if (e.nativeEvent.isComposing || e.keyCode === 229) return;
                if (e.key === "Enter") {
                  // 任何 Enter（含 ⌘↵）只走 modify 且不冒泡到 window 审批监听，
                  // 否则 ⌘↵ 会同时触发 modify 与 approve，双执行两条命令
                  e.stopPropagation();
                  p.onModifySubmit?.();
                }
                if (e.key === "Escape") p.onModifyCancel?.();
              }}
              className="min-w-0 flex-1 rounded-lg border border-edge bg-raised px-3 py-1.5 font-mono text-xs text-neutral-100"
            />
            <button
              onClick={p.onModifySubmit}
              className="shrink-0 rounded-full bg-neutral-100 px-3.5 py-1.5 text-xs font-medium text-bg hover:bg-white"
            >
              重新提交
            </button>
            <button
              onClick={p.onModifyCancel}
              className="shrink-0 rounded-full border border-edge px-3.5 py-1.5 text-xs text-neutral-400 hover:bg-raised"
            >
              取消
            </button>
          </div>
        ) : (
          <div className="mt-3 space-y-2">
            {p.requireDoubleConfirm && (
              <p role="note" className="text-[11px] font-medium text-danger">
                生产环境写操作保护：需二次确认后才会执行。
              </p>
            )}
            <div className="flex items-center gap-2">
              <button
                onClick={() => {
                  if (p.requireDoubleConfirm && !prodArmed) {
                    setProdArmed(true);
                    return;
                  }
                  setProdArmed(false);
                  p.onApprove?.();
                }}
                className={
                  prodArmed
                    ? "rounded-full bg-danger px-3.5 py-1.5 text-xs font-medium text-white transition-colors hover:brightness-110"
                    : "rounded-full bg-neutral-100 px-3.5 py-1.5 text-xs font-medium text-bg transition-colors hover:bg-white"
                }
              >
                {prodArmed ? "再次确认生产执行" : p.mcpCall ? "批准 MCP 调用 ⌘↵" : "执行 ⌘↵"}
              </button>
              {!p.mcpCall && (
                <button
                  onClick={p.onModifyStart}
                  className="rounded-full border border-edge px-3 py-1.5 text-xs text-weak transition-colors hover:bg-raised hover:text-neutral-200"
                >
                  修改 ⌘E
                </button>
              )}
              <button
                onClick={() => {
                  setProdArmed(false);
                  p.onReject?.();
                }}
                className="rounded-full border border-edge px-3 py-1.5 text-xs text-weak transition-colors hover:border-danger/40 hover:bg-danger/10 hover:text-danger"
              >
                拒绝 ⌘⌫
              </button>
            </div>
          </div>
        ))}
      {!p.pending && (p.onRunInShell || p.onSaveSnippet) && (
        <div className="mt-2 flex items-center justify-end gap-1.5 border-t border-edge/40 pt-1.5 text-[11px] text-weak">
          {p.onRunInShell && (
            <button
              type="button"
              onClick={p.onRunInShell}
              className="rounded px-1.5 py-0.5 hover:bg-raised hover:text-neutral-200"
              title="切换至 Shell 并将此命令填入输入行"
            >
              在 Shell 中重跑
            </button>
          )}
          {p.onSaveSnippet && (
            <button
              type="button"
              onClick={p.onSaveSnippet}
              className="rounded px-1.5 py-0.5 hover:bg-raised hover:text-neutral-200"
              title="保存到常用命令库"
            >
              存为常用命令
            </button>
          )}
        </div>
      )}
    </div>
  );
}
