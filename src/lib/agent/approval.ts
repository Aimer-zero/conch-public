import type { Entry } from "../agentContext";
import { isInspection } from "../inspection";
import { getHostEnv } from "../pasteGuard";
import { isProductionClusterContext } from "../kubeClusterPrefs";
import type { ProposedCommand, Verdict } from "../types";
import type { AgentState } from "./runtime";

export function isProductionTarget(hostId: number | undefined, command: string, target?: string) {
  return (
    (!!hostId && getHostEnv(hostId) === "prod") ||
    isProductionClusterContext(command) ||
    isProductionClusterContext(target)
  );
}

export function needsProductionConfirmation(hostId: number | undefined, state: AgentState): boolean {
  const { pendingTool: tool, verdict, context } = state;
  if (!tool || !verdict || !isProductionTarget(hostId, tool.command, context?.executionTarget)) return false;
  if (tool.mcpCall) return !tool.mcpCall.readOnly;
  return !isInspection(tool.command, verdict, tool.review);
}

type Intent = Extract<Entry, { kind: "intent" }>;

/** 历史只记录提案及实际结果。一次性审批票据和策略快照不得进入会话或模型上下文。 */
export function intentEntry(
  tool: ProposedCommand,
  level: Verdict["level"],
  outcome: Intent["outcome"],
  explanation = tool.explanation,
): Intent {
  const { review: _review, operationStep: _step, ...proposal } = tool;
  return { kind: "intent", ...proposal, explanation, level, outcome };
}
