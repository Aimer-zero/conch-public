import { translate } from "../i18n";
import { isHttpHealthCheck, nginxReloadMatchesTest } from "../inspection";
import type { AgentState } from "./runtime";

interface Acceptance {
  pauseReason?: string;
  recoveryRequired: boolean;
}

/** 模型停止输出只代表本轮结束。仅用已记录的任务要求和执行证据决定是否完成。 */
export function evaluateTask(state: AgentState, reasoningOnly: boolean): Acceptance {
  const { task, entries, failStreak } = state;
  const operation = task?.operation;
  const needsChange = task?.intent === "change" || task?.workflow === "operation";
  const needsInspection = task?.intent === "diagnose" || needsChange || !!task?.workflow;
  if (operation && operation.stage !== "verified")
    return { pauseReason: translate("agent.taskUnverified"), recoveryRequired: true };
  if (needsInspection && !task?.completedCommands)
    return { pauseReason: translate("agent.taskNoEvidence"), recoveryRequired: false };
  if (needsInspection && (!task?.inspected || failStreak > 0))
    return { pauseReason: translate("agent.taskCheckFailed"), recoveryRequired: true };
  if (needsChange && !operation)
    return { pauseReason: translate("agent.taskMissingChange"), recoveryRequired: false };
  if (
    task?.workflow === "nginx" &&
    (!operation?.nginxConfigTest ||
      !nginxReloadMatchesTest(operation.command, operation.nginxConfigTest) ||
      !isHttpHealthCheck(operation.plan.verify.command))
  )
    return { pauseReason: translate("agent.taskNginxIncomplete"), recoveryRequired: false };
  if (reasoningOnly) return { pauseReason: translate("agent.taskReasoningOnly"), recoveryRequired: false };
  if (!state.streamText.trim() && !task?.workflow && entries[entries.length - 1]?.kind === "output")
    return { pauseReason: translate("agent.taskNoAnswer"), recoveryRequired: false };
  return { recoveryRequired: false };
}
