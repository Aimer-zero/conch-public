import {
  literalWords,
  isNginxConfigTest,
  isNginxReload,
  nginxReloadMatchesTest,
  isHttpHealthCheck,
} from "./inspection";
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
export function workflowFor(text: string, chosen?: string): string | undefined {
  if (agentWorkflows.some((workflow) => workflow.id === chosen)) return chosen;
  const request = text.replace(/(?:不要|无需|禁止|不)(?:进行|执行)?(?:发布|部署|重启|回滚|修改|修复)/gu, "");
  if (/(?:发布|部署|重启|回滚|修改|修复)/u.test(request)) return "operation";
  return;
}

export const OPERATION_PROMPT = `# 运维检查点
本任务启用检查点。第一次先通过检查命令（例如 pwd、ls、docker ps、docker inspect、docker logs 或只读 HTTP 健康检查）检查目标，取得成功结果后才能修改。
propose_command 的 checkpoint.stage 为 inspect 或 change。inspect 只作检查，不得夹带修改。
每次 change 必须给出 plan：impact（影响范围）、verify（command 与 expect，实际状态检查及预期的一整行输出，去掉首尾空白后完全匹配），以及 rollback（command 与 verify）或 rollbackUnavailable（无法回滚的原因）。
验证必须检查真实文件、服务状态或健康端点，禁止用 echo/printf 输出预期文本冒充验证。verify 必须覆盖用户要求的最终条件：要求健康时必须检查健康状态，不能以镜像名或进程运行代替；镜像等中间条件可先检查，但不能取代最终验收条件。回滚必须恢复已核实的旧状态，不能猜备份或版本。
变更后应用会单独执行验证；验证失败暂停，回滚必须由用户明确确认。只有验证通过才能宣称完成。一次只推进一项变更，不要把修改和验证塞进同一个 command。`;
