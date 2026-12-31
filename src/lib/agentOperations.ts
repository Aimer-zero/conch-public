import {
  literalWords,
  isNginxConfigTest,
  isNginxReload,
  nginxReloadMatchesTest,
  isHttpHealthCheck,
} from "./inspection";
import type { TaskIntent } from "./agentContext";
import { agentWorkflows } from "./agentWorkflows";
export interface CommandCheck {
  command: string;
  expect: string;
}
export interface OperationPlan {
  impact: string;
  verify: CommandCheck;
  rollback?: { command: string; verify: CommandCheck };
  rollbackUnavailable?: string;
}
export interface CommandCheckpoint {
  stage: "inspect" | "change";
  plan?: OperationPlan;
}
export interface OperationRecord {
  command: string;
  plan: OperationPlan;
  workingDirectory?: string;
  target?: string;
  targetBinding?: string;
  stage:
    | "changing"
    | "verifying"
    | "failed"
    | "verified"
    | "rolling-back"
    | "rollback-verifying"
    | "rolled-back";
  lastCheck?: string;
  rollbackStarted?: boolean;
  nginxConfigTest?: string;
}

export function validateNginxChange(
  command: string,
  plan: OperationPlan,
  previous: OperationRecord | undefined,
  target: Pick<OperationRecord, "target" | "targetBinding" | "workingDirectory">,
): string | undefined {
  if (!isNginxReload(command)) {
    if (!isNginxConfigTest(plan.verify.command))
      throw new Error("Nginx 配置变更必须先独立验证 nginx -t，不能以已有 HTTP 响应代替；变更未执行。");
    return;
  }
  if (!isHttpHealthCheck(plan.verify.command))
    throw new Error("Nginx reload 必须单独验证 HTTP 健康结果，使用有超时和失败状态检查的 curl；变更未执行。");
  const test =
    previous?.stage === "verified"
      ? previous.plan.verify.command
      : previous?.stage === "rolled-back"
        ? previous.plan.rollback?.verify.command
        : undefined;
  if (!test || !isNginxConfigTest(test))
    throw new Error("Nginx reload 前必须先取得本次配置测试成功的记录；变更未执行。");
  if (
    !previous?.targetBinding ||
    previous.target !== target.target ||
    previous.targetBinding !== target.targetBinding ||
    previous.workingDirectory !== target.workingDirectory
  )
    throw new Error("Nginx 配置测试的目标身份或目录已变化，请重新核实和测试；变更未执行。");
  if (!nginxReloadMatchesTest(command, test))
    throw new Error("Nginx reload 与已验证的配置路径、前缀或可执行程序不一致；变更未执行。");
  return test;
}

function text(value: unknown, max: number): value is string {
  return typeof value === "string" && !!value.trim() && value.length <= max && !value.includes("\0");
}
function check(value: unknown): value is CommandCheck {
  const v = value as CommandCheck | undefined;
  return (
    !!v &&
    text(v.command, 12000) &&
    text(v.expect, 1000) &&
    !/[\r\n]/u.test(v.expect) &&
    !/^\s*(?:echo|printf)\b/u.test(v.command) &&
    !constantTemplate(v.command)
  );
}
function constantTemplate(command: string) {
  const words = literalWords(command);
  if (!words) return false;
  if (words[0] === "docker" && words[1] === "inspect") {
    const i = words.findIndex((w) => w === "--format" || w === "-f");
    return i >= 0 && !/\{\{[^}]*\.[A-Za-z]/u.test(words[i + 1] ?? "");
  }
  if (words[0] === "curl") {
    const i = words.findIndex((w) => w === "-w" || w === "--write-out");
    return i >= 0 && !/%\{[a-z_]+\}/u.test(words[i + 1] ?? "");
  }
  return false;
}
export function parseCheckpoint(value: unknown): CommandCheckpoint | undefined {
  if (value == null) return;
  const v = value as CommandCheckpoint;
  if (v.stage === "inspect") return { stage: "inspect" };
  if (v.stage !== "change" || !v.plan || !text(v.plan.impact, 2000) || !check(v.plan.verify))
    throw new Error("变更必须提供影响范围和验证命令、预期输出。");
  const p = v.plan;
  if (
    p.rollback
      ? !text(p.rollback.command, 12000) || !check(p.rollback.verify)
      : !text(p.rollbackUnavailable, 2000)
  )
    throw new Error("变更必须提供回滚命令及回滚验证；无法回滚时须明确说明原因。");
  return {
    stage: "change",
    plan: {
      impact: p.impact,
      verify: { command: p.verify.command, expect: p.verify.expect },
      ...(p.rollback
        ? {
            rollback: {
              command: p.rollback.command,
              verify: { command: p.rollback.verify.command, expect: p.rollback.verify.expect },
            },
          }
        : { rollbackUnavailable: p.rollbackUnavailable }),
    },
  };
}
export function restoreOperation(value: unknown): OperationRecord | undefined {
  const v = value as OperationRecord | undefined;
  try {
    if (
      !v ||
      !text(v.command, 12000) ||
      ![
        "changing",
        "verifying",
        "failed",
        "verified",
        "rolling-back",
        "rollback-verifying",
        "rolled-back",
      ].includes(v.stage)
    )
      return;
    const plan = parseCheckpoint({ stage: "change", plan: v.plan })!.plan!;
    if (v.workingDirectory != null && !text(v.workingDirectory, 4096)) return;
    if (v.target != null && !text(v.target, 4096)) return;
    if (v.targetBinding != null && !text(v.targetBinding, 8192)) return;
    if (v.rollbackStarted != null && typeof v.rollbackStarted !== "boolean") return;
    if (
      v.nginxConfigTest != null &&
      (typeof v.nginxConfigTest !== "string" || !isNginxConfigTest(v.nginxConfigTest))
    )
      return;
    return { ...v, plan };
  } catch {
    return;
  }
}
export function checkPassed(
  result: { code: number | null; output: string; truncated: boolean; interrupted?: boolean },
  expected: string,
): boolean {
  return (
    result.code === 0 &&
    !result.interrupted &&
    !result.truncated &&
    !!expected.trim() &&
    result.output.split(/\r?\n/u).some((line) => line.trim() === expected.trim())
  );
}
interface TaskPlan {
  intent: TaskIntent;
  workflow?: string;
}

/** 入口和模板优先。自由输入只识别本轮请求，后续模型回复和工具输出不能改变用户意图。 */
export function planTask(text: string, chosen?: string, intent?: "diagnose" | "advice"): TaskPlan {
  if (intent === "diagnose" || intent === "advice") return { intent };
  const workflow = agentWorkflows.find((item) => item.id === chosen || (!chosen && item.prompt === text));
  if (workflow) {
    return { workflow: workflow.id, intent: ["logs", "disk"].includes(workflow.id) ? "diagnose" : "change" };
  }
  const request = text.trim();
  const advisory =
    /^(?:请问|请|帮我)?(?:如何|怎么|怎样|解释|告诉我如何|给出?我?(?:一个)?(?:修复|重启|部署)?(?:建议|方案))|^(?:how (?:do|can|should|to)|explain|what (?:is|are)|suggest|recommend|give me (?:a )?plan)\b/iu.test(
      request,
    );
  const diagnose =
    /排查|诊断|检查|查看|查一下|看下|分析|核实|只读|看看|\b(?:inspect|check|diagnose|investigate|troubleshoot|show|read[ -]only)\b/iu.test(
      request,
    );
  const suggestion =
    /(?:建议|方案|步骤|思路|仅说明|不要执行)|\b(?:advice|recommendations?|suggest|plan only|do not execute)\b/iu.test(
      request,
    );
  // 将否定、症状和建议与实际操作分开，保留“检查后重启”等混合请求中的正向指令。
  const actions = request
    .replace(
      /(?:不要|无需|禁止|不|勿)(?:直接|进行|执行|自动)?(?:发布|部署|重启|回滚|修改|修复|删除|变更)/gu,
      "",
    )
    .replace(/(?:一直|反复|频繁|为何|为什么)(?:在|自动)?重启/gu, "")
    .replace(
      /(?:发布|部署|重启|回滚|修改|修复|变更)(?:与延迟趋势|次数|趋势|原因|历史|日志|记录|建议|方案|计划|步骤|策略|失败|异常)/gu,
      "",
    )
    .replace(
      /\b(?:do not|don't|never|without|no)\s+(?:restart|deploy|roll back|modify|delete|fix|change)\w*\b/giu,
      "",
    )
    .replace(/\b(?:suggest|recommend|propose)(?: a)? (?:fix|restart|change)\b/giu, "")
    .replace(
      /\b(?:restart|deployment|rollback|change|fix)\s+(?:counts?|trends?|history|logs?|advice|plan|recommendations?)\b/giu,
      "",
    );
  const change =
    /发布|部署|重启|回滚|修改|修复|变更|\b(?:restart|deploy|rollback|roll back|modify|fix|reload|reboot|delete)\b/iu.test(
      actions,
    );
  if (advisory || /^(?:为什么|why\b)/iu.test(request) || (!diagnose && suggestion && !change))
    return { intent: "advice" };
  if (
    change &&
    !/(?:仅|只)(?:读|诊断|排查|给出|提供)|不要执行|\b(?:read[ -]only|do not execute|plan only)\b/iu.test(
      request,
    )
  )
    return { intent: "change", workflow: "operation" };
  if (diagnose) return { intent: "diagnose" };
  return { intent: suggestion ? "advice" : "chat" };
}

export function workflowFor(text: string, chosen?: string): string | undefined {
  return planTask(text, chosen).workflow;
}

export const OPERATION_PROMPT = `# 运维检查点
本任务启用检查点。第一次先通过检查命令（例如 pwd、ls、docker ps、docker inspect、docker logs 或只读 HTTP 健康检查）检查目标，取得成功结果后才能修改。
propose_command 的 checkpoint.stage 为 inspect 或 change。inspect 只作检查，不得夹带修改。
每次 change 必须给出 plan：impact（影响范围）、verify（command 与 expect，实际状态检查及预期的一整行输出，去掉首尾空白后完全匹配），以及 rollback（command 与 verify）或 rollbackUnavailable（无法回滚的原因）。
验证必须检查真实文件、服务状态或健康端点，禁止用 echo/printf 输出预期文本冒充验证。verify 必须覆盖用户要求的最终条件：要求健康时必须检查健康状态，不能以镜像名或进程运行代替；镜像等中间条件可先检查，但不能取代最终验收条件。回滚必须恢复已核实的旧状态，不能猜备份或版本。
变更后应用会单独执行验证；验证失败暂停，回滚必须由用户明确确认。只有验证通过才能宣称完成。一次只推进一项变更，不要把修改和验证塞进同一个 command。`;
