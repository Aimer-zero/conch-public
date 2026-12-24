// The execution half of the loop: dispatch one approved step, record its result, then
// continue with the next model round — unless the result is unknown or a check failed.
import { ipc } from "../ipc";
import { isInspection, isNginxConfigTest } from "../inspection";
import { readShellState, environmentWarnings } from "../terminalContext";
import { checkPassed, validateNginxChange } from "../agentOperations";
import type { ProposedCommand } from "../types";
import { invokeExternalMcpTool } from "./mcpClientTools";
import { ctxs, errMsg, MAX_STEPS_PER_TURN, type Kit } from "./runtime";

export function installExecution(kit: Kit) {
  const { get, patch } = kit;
  const fail: Kit["failToIdle"] = (tabId, prefix, e) => kit.failToIdle(tabId, prefix, e);
  // If pre-execution checks abort BEFORE dispatching execCommand, flip the trailing intent from
  // approved/auto to blocked with the exact reason so subsequent LLM turns know it never ran.
  const failBeforeExec = (tabId: string, command: string, prefix: string, e: unknown) => {
    const st = get().byTab[tabId];
    if (st?.entries.length) {
      const lastIdx = st.entries.length - 1;
      const last = st.entries[lastIdx];
      if (
        last.kind === "intent" &&
        last.command === command &&
        (last.outcome === "approved" || last.outcome === "auto" || last.outcome === "modified")
      ) {
        const next = [...st.entries];
        next[lastIdx] = {
          ...last,
          outcome: "blocked",
          explanation: `${prefix}${errMsg(e)}`,
        };
        patch(tabId, { entries: next });
      }
    }
    fail(tabId, prefix, e);
  };

  // 审批闭环的执行半环：exec → output 落块 → 护栏判定 → role:tool 回传续跑
  kit.execute = async (tabId, executedCmd, automatic = false) => {
    // 幂等守卫：仅待审批态可进入执行。同一审批决策即使被两条路径触发
    // （如修改框 ⌘↵ 的 modify+approve 竞态），第二条在 phase 已切换后直接返回
    const cur = get().byTab[tabId];
    if (!cur || cur.phase !== "awaiting_approval" || !cur.pendingTool) return;
    patch(tabId, { phase: "executing", pendingTool: null });
    const ctx = ctxs.get(tabId);
    if (!ctx) return;
    ctx.decidingTool = null;
    const tool = cur.pendingTool;
    const turn = ctx.turn;
    const stale = () => ctxs.get(tabId) !== ctx || ctx.turn !== turn;
    if (tool.mcpCall) {
      ctx.requestId = undefined;
      kit.checkpoint(tabId, { currentStep: tool.title });
      await ctx.persistQueue;
      if (stale()) return;
      try {
        // Only explicit human approval sets approved=true; auto-execution passes approved=false so Rust strictly enforces readonly_tools.
        const approved = !automatic;
        const res = await invokeExternalMcpTool(tool.mcpCall, approved);
        if (stale()) return;
        kit.pushEntry(tabId, {
          kind: "output",
          command: executedCmd,
          output: res.output,
          code: res.code,
          durationMs: res.durationMs,
          truncated: res.truncated,
          ...(res.images ? { images: res.images } : {}),
          toolTitle: `${tool.mcpCall.serverName}/${tool.mcpCall.toolName}`,
        });
        if (res.code === 0) ctx.recovering = false;
        kit.checkpoint(tabId, {
          completedCommands: (get().byTab[tabId]?.task?.completedCommands ?? 0) + 1,
          recoveryRequired: !!ctx.recovering,
          ...(cur.task?.workflow && tool.mcpCall.readOnly && res.code === 0 ? { inspected: true } : {}),
        });
        const st = get().byTab[tabId];
        if (!st) return;
        const cmdCount = st.cmdCount + 1;
        const failStreak = res.code === 0 ? 0 : st.failStreak + 1;
        const stepLimit = ctx.maxStepsPerTurn ?? MAX_STEPS_PER_TURN;
        if (cmdCount >= stepLimit) {
          kit.checkpoint(tabId, { status: "paused" });
          patch(tabId, {
            cmdCount,
            failStreak,
            phase: "paused",
            pauseReason: `本次请求已连续执行 ${cmdCount} 步（上限 ${stepLimit}），暂停以免失控。可查看结果后发送“继续”。`,
          });
          return;
        }
        patch(tabId, { cmdCount, failStreak, phase: "thinking" });
        await kit.chat(tabId);
      } catch (e) {
        if (stale()) return;
        // Security gate (unapproved non-readonly tool) must fail closed immediately;
        // runtime tool errors (e.g. scope/arg/connectivity) are fed back to the LLM so it can adapt.
        if (!tool.mcpCall.readOnly && tool.mcpCall.requireApproval && automatic) {
          fail(tabId, "工具执行被拒绝：", e);
          return;
        }
        const errText = `工具返回错误：${errMsg(e)}`;
        kit.pushEntry(tabId, {
          kind: "output",
          command: executedCmd,
          output: errText,
          code: 1,
          durationMs: 0,
          truncated: false,
          toolTitle: `${tool.mcpCall.serverName}/${tool.mcpCall.toolName}`,
        });
        const st = get().byTab[tabId];
        if (!st) return;
        const cmdCount = st.cmdCount + 1;
        const failStreak = st.failStreak + 1;
        const stepLimit = ctx.maxStepsPerTurn ?? MAX_STEPS_PER_TURN;
        if (failStreak >= 3 || cmdCount >= stepLimit) {
          fail(tabId, "工具连续执行失败：", e);
          return;
        }
        patch(tabId, { cmdCount, failStreak, phase: "thinking" });
        await kit.chat(tabId);
      }
      return;
    }
    let review = tool.review;
    if (executedCmd !== tool.command) {
      try {
        review = await ipc.agentPrepare(ctx.sid, executedCmd, tool.workingDirectory, ctx.targetId);
        if (stale()) return;
      } catch (error) {
        if (!stale()) failBeforeExec(tabId, tool.command, "未执行：", error);
        return;
      }
    }
    if (cur.task?.workflow && tool.checkpoint?.stage === "inspect" && executedCmd !== tool.command) {
      try {
        const verdict = await ipc.rulesTest(executedCmd);
        if (stale()) return;
        if (!isInspection(executedCmd, verdict, review)) {
          failBeforeExec(
            tabId,
            tool.command,
            "",
            new Error("检查步骤只能改为只读白名单命令；修改操作需另行制定验证和回滚方案，本条未执行。"),
          );
          return;
        }
      } catch (error) {
        if (!stale()) failBeforeExec(tabId, tool.command, "检查命令裁决失败：", error);
        return;
      }
    }
    if (tool.operationStep && executedCmd !== tool.command) {
      failBeforeExec(
        tabId,
        tool.command,
        "",
        new Error("检查点命令与已确认的验证、回滚方案绑定，修改后需重新制定方案；本条未执行。"),
      );
      return;
    }
    if (cur.task?.workflow && tool.checkpoint?.stage === "change") {
      if (executedCmd !== tool.command) {
        failBeforeExec(
          tabId,
          tool.command,
          "",
          new Error("修改命令后需重新制定验证和回滚方案；本条未执行，请在对话中说明修改后的目标。"),
        );
        return;
      }
      if (!cur.task.inspected || !tool.checkpoint.plan) {
        failBeforeExec(tabId, tool.command, "", new Error("变更前的检查或验证方案不完整，未执行。"));
        return;
      }
      let nginxConfigTest: string | undefined;
      try {
        const plan = tool.checkpoint.plan;
        if (cur.task.workflow === "nginx")
          nginxConfigTest = validateNginxChange(executedCmd, plan, cur.task.operation, {
            target: cur.context?.executionTarget,
            targetBinding: cur.context?.executionScope,
            workingDirectory: tool.workingDirectory,
          });
        for (const check of [plan.verify, ...(plan.rollback ? [plan.rollback.verify] : [])]) {
          const verdict = await ipc.rulesTest(check.command);
          let allowed =
            verdict.level !== "dangerous" &&
            (isInspection(check.command, verdict) || isNginxConfigTest(check.command));
          if (!allowed && verdict.level !== "dangerous") {
            const checkReview = await ipc
              .agentPrepare(ctx.sid, check.command, tool.workingDirectory, ctx.targetId)
              .catch(() => undefined);
            allowed = isInspection(check.command, verdict, checkReview);
          }
          if (!allowed) {
            throw new Error(
              `验证命令不受支持或被规则禁止（${check.command.slice(0, 120)}），请改用单条白名单只读命令重新制定验证及回滚方案；变更未执行。`,
            );
          }
        }
      } catch (error) {
        if (!stale()) failBeforeExec(tabId, tool.command, "变更前检查失败：", error);
        return;
      }
      if (stale()) return;
      kit.checkpoint(tabId, {
        operation: {
          command: executedCmd,
          plan: tool.checkpoint.plan,
          stage: "changing",
          workingDirectory: tool.workingDirectory,
          target: cur.context?.executionTarget,
          targetBinding: cur.context?.executionScope,
          ...(nginxConfigTest ? { nginxConfigTest } : {}),
        },
      });
    }
    if (tool.operationStep === "rollback") {
      const operation = cur.task?.operation;
      if (!operation?.plan.rollback) {
        failBeforeExec(tabId, tool.command, "", new Error("没有可用的回滚方案。"));
        return;
      }
      kit.checkpoint(tabId, { operation: { ...operation, stage: "rolling-back", rollbackStarted: true } });
    }
    const id = crypto.randomUUID();
    ctx.requestId = undefined;
    kit.checkpoint(tabId, { currentStep: tool.title });
    await ctx.persistQueue;
    if (stale()) return;
    if (ctx.restore && ctx.persistFailed) {
      failBeforeExec(
        tabId,
        tool.command,
        "",
        new Error("任务记录保存失败，命令未派发。请检查本机存储并重新打开连接，再核实任务状态后继续。"),
      );
      return;
    }
    if (ctx.recovering && tool.operationStep !== "rollback") {
      try {
        const verdict = await ipc.rulesTest(executedCmd);
        if (stale()) return;
        if (!isInspection(executedCmd, verdict, review)) {
          failBeforeExec(
            tabId,
            tool.command,
            "",
            new Error("恢复任务的第一步必须是只读检查，请先核实上次操作的实际状态。"),
          );
          return;
        }
      } catch (error) {
        if (!stale()) failBeforeExec(tabId, tool.command, "恢复检查失败：", error);
        return;
      }
    }
    try {
      const target = await ipc.sessionExecutionTarget(ctx.sid, ctx.targetId);
      const scope = await ipc.sessionProjectScope(ctx.sid, ctx.targetId);
      if (stale()) return;
      if (
        (cur.context?.executionTarget && target !== cur.context.executionTarget) ||
        (cur.context?.executionScope && scope !== cur.context.executionScope)
      ) {
        failBeforeExec(
          tabId,
          tool.command,
          "",
          new Error("执行目标在提议后发生了变化；本条未执行，请重新核实。"),
        );
        return;
      }
      const foreground =
        ctx.targetId === "host" && ctx.kind === "local" ? await ipc.sessionForegroundProcess(ctx.sid) : null;
      if (stale()) return;
      const warnings = environmentWarnings(
        ctx.targetId === "host" ? readShellState(ctx.sid) : undefined,
        foreground,
      );
      if (warnings.some((warning) => !cur.context?.environmentWarnings?.includes(warning))) {
        failBeforeExec(
          tabId,
          tool.command,
          "",
          new Error("交互 Shell 的身份或环境在提议后发生了变化；本条未执行，请重新发送目标以核实环境。"),
        );
        return;
      }
    } catch (error) {
      if (!stale()) failBeforeExec(tabId, tool.command, "无法核实执行环境：", error);
      return;
    }
    if (stale()) return;
    try {
      if (!review?.ticket || review.blocked)
        throw new Error(review?.blocked ?? "执行审批尚未就绪，请重新提议命令");
    } catch (error) {
      failBeforeExec(tabId, tool.command, "未执行：", error);
      return;
    }
    if (stale()) return;
    const execution = {
      id,
      result: ipc.execCommand(
        ctx.sid,
        executedCmd,
        undefined,
        id,
        automatic,
        get().byTab[tabId]?.dbSessionId,
        tool.workingDirectory,
        review.ticket,
      ),
    };
    ctx.execution = execution;
    try {
      let res: Awaited<typeof execution.result>;
      try {
        res = await execution.result;
      } catch (e) {
        res = {
          output: `命令未能完成：${errMsg(e)}`,
          code: null,
          durationMs: 0,
          truncated: false,
          interrupted: true,
        };
      }
      if (ctxs.get(tabId) !== ctx) return;
      if (ctx.execution === execution) ctx.execution = undefined;
      kit.pushEntry(tabId, {
        kind: "output",
        command: executedCmd,
        output: res.output,
        code: res.code,
        durationMs: res.durationMs,
        truncated: res.truncated,
      });
      if (ctx.turn !== turn) return;
      if (res.interrupted || res.code === null) {
        kit.checkpoint(tabId, { status: "paused", recoveryRequired: true });
        patch(tabId, {
          phase: "paused",
          pauseReason: "命令结果未确认，已暂停。请先核实状态，不能直接重跑修改操作。",
        });
        return;
      }
      if (res.code === 0) ctx.recovering = false;
      const effectiveVerdict =
        cur.verdict ??
        (review?.readOnly || review?.readOnlyTool
          ? { level: "safe" as const, reason: "" }
          : { level: "cautious" as const, reason: "" });
      kit.checkpoint(tabId, {
        completedCommands: (get().byTab[tabId]?.task?.completedCommands ?? 0) + 1,
        recoveryRequired: !!ctx.recovering,
        ...(cur.task?.workflow &&
        !tool.operationStep &&
        tool.checkpoint?.stage !== "change" &&
        isInspection(executedCmd, effectiveVerdict, review) &&
        res.code === 0
          ? { inspected: true }
          : {}),
      });
      const operation = get().byTab[tabId]?.task?.operation;
      if (tool.operationStep && operation) {
        if (tool.operationStep === "rollback" && res.code === 0) {
          await kit.prepareOperationStep(tabId, "rollback-verify");
          return;
        }
        const expected =
          tool.operationStep === "rollback-verify"
            ? operation.plan.rollback?.verify.expect
            : operation.plan.verify.expect;
        const passed = tool.operationStep !== "rollback" && !!expected && checkPassed(res, expected);
        const rolledBack = passed && tool.operationStep === "rollback-verify";
        kit.checkpoint(tabId, {
          operation: {
            ...operation,
            stage: passed ? (rolledBack ? "rolled-back" : "verified") : "failed",
            lastCheck: passed
              ? "预期输出与实际结果匹配"
              : `验证未通过（exit ${res.code}），预期完整行：${expected ?? "回滚命令成功"}`,
          },
          status: passed && !rolledBack ? "running" : "paused",
          recoveryRequired: !passed,
        });
        if (!passed || rolledBack) {
          patch(tabId, {
            phase: "paused",
            pauseReason: rolledBack
              ? "已回滚并验证，原任务尚未完成。"
              : "验证未通过，已暂停后续修改。可检查输出或确认回滚。",
          });
          return;
        }
      } else if (tool.checkpoint?.stage === "change" && operation) {
        if (res.code === 0) {
          await kit.prepareOperationStep(tabId, "verify");
          return;
        }
        kit.checkpoint(tabId, {
          operation: {
            ...operation,
            stage: "failed",
            lastCheck: `变更返回 exit ${res.code}，需要核实实际状态`,
          },
          status: "paused",
          recoveryRequired: true,
        });
        patch(tabId, { phase: "paused", pauseReason: "变更失败，可能已有部分改动。请核实或确认回滚。" });
        return;
      }
      const st = get().byTab[tabId];
      if (!st) return;
      const cmdCount = st.cmdCount + 1;
      // Failures are fed back to the model, which decides how to proceed (like a human
      // operator would); only a runaway number of steps pauses the loop.
      const failStreak = res.code === 0 ? 0 : st.failStreak + 1;
      const stepLimit = ctx.maxStepsPerTurn ?? MAX_STEPS_PER_TURN;
      if (cmdCount >= stepLimit) {
        kit.checkpoint(tabId, { status: "paused" });
        patch(tabId, {
          cmdCount,
          failStreak,
          phase: "paused",
          pauseReason: `本次请求已连续执行 ${cmdCount} 步（上限 ${stepLimit}），暂停以免失控。可查看结果后发送“继续”。`,
        });
        return;
      }
      patch(tabId, { cmdCount, failStreak, phase: "thinking" });
      await kit.chat(tabId);
    } catch (e) {
      if (!stale()) fail(tabId, "结果分析失败（命令输出已保留）：", e);
    }
  };

  kit.executeBatch = async (tabId, calls, replay) => {
    const cur = get().byTab[tabId];
    const ctx = ctxs.get(tabId);
    if (!cur || !ctx || !calls.length) return;
    const turn = ctx.turn;
    const stale = () => ctxs.get(tabId) !== ctx || ctx.turn !== turn;
    ctx.requestId = undefined;
    patch(tabId, { phase: "executing", pendingTool: null, streamText: "" });
    kit.checkpoint(tabId, { currentStep: `并行查询 ${calls.length} 项` });
    await ctx.persistQueue;
    if (stale()) return;
    if (ctx.restore && ctx.persistFailed) {
      fail(tabId, "", new Error("任务记录保存失败，命令未派发。"));
      return;
    }
    try {
      const target = await ipc.sessionExecutionTarget(ctx.sid, ctx.targetId);
      const scope = await ipc.sessionProjectScope(ctx.sid, ctx.targetId);
      if (
        (cur.context?.executionTarget && target !== cur.context.executionTarget) ||
        (cur.context?.executionScope && scope !== cur.context.executionScope)
      ) {
        fail(tabId, "", new Error("执行目标在提议后发生了变化；本批未执行，请重新核实。"));
        return;
      }
    } catch (error) {
      fail(tabId, "无法核实执行环境：", error);
      return;
    }
    if (stale()) return;

    for (let i = 0; i < calls.length; i++) {
      const c = calls[i];
      kit.pushEntry(tabId, {
        kind: "intent",
        title: c.title,
        command: c.command || (c.mcpCall ? `${c.mcpCall.serverName} / ${c.mcpCall.toolName}` : c.title),
        explanation:
          c.explanation + (cur.context?.executionTarget ? `\n执行目标：${cur.context.executionTarget}` : ""),
        ...(i === 0 && replay ? { replay } : {}),
        ...(i > 0 ? { partOfBatch: true } : {}),
        toolCallId: c.id,
        tool: c.tool,
        ...(c.mcpCall ? { mcpCall: c.mcpCall } : {}),
        level: "safe",
        outcome: "auto",
      });
    }

    const dbSessionId = get().byTab[tabId]?.dbSessionId;
    const execIds = calls.map(() => crypto.randomUUID());
    const batchPromise = Promise.all(
      calls.map(async (c, i) => {
        const execId = execIds[i];
        try {
          if (c.mcpCall) {
            const mcpRes = await invokeExternalMcpTool(c.mcpCall, false);
            return {
              output: mcpRes.output,
              code: mcpRes.code,
              durationMs: mcpRes.durationMs,
              truncated: mcpRes.truncated,
              interrupted: false,
            };
          }
          return await ipc.execCommand(
            ctx.sid,
            c.command,
            undefined,
            execId,
            true,
            dbSessionId,
            ctx.cwd ?? undefined,
            c.ticket,
          );
        } catch (e) {
          return {
            output: `命令未能完成：${errMsg(e)}`,
            code: null,
            durationMs: 0,
            truncated: false,
            interrupted: true,
          };
        }
      }),
    );
    const tracked = { ids: execIds, result: batchPromise };
    ctx.batchExecution = tracked;
    const results = await batchPromise;
    if (ctx.batchExecution === tracked) ctx.batchExecution = undefined;
    if (ctxs.get(tabId) !== ctx || ctx.turn !== turn) return;
    for (let i = 0; i < calls.length; i++) {
      const c = calls[i];
      const res = results[i];
      kit.pushEntry(tabId, {
        kind: "output",
        command: c.command,
        output: res.output,
        code: res.code,
        durationMs: res.durationMs,
        truncated: res.truncated,
        toolCallId: c.id,
        toolTitle: c.title,
      });
    }
    const okCount = results.filter((r) => r.code === 0).length;
    const allInterrupted = results.every((r) => r.interrupted || r.code === null);
    if (okCount > 0) ctx.recovering = false;
    kit.checkpoint(tabId, {
      completedCommands: (get().byTab[tabId]?.task?.completedCommands ?? 0) + calls.length,
      recoveryRequired: !!ctx.recovering || allInterrupted,
      ...(cur.task?.workflow && okCount > 0 ? { inspected: true } : {}),
    });
    const st = get().byTab[tabId];
    if (!st) return;
    const cmdCount = st.cmdCount + calls.length;
    const failStreak = okCount > 0 ? 0 : st.failStreak + calls.length;
    if (allInterrupted) {
      kit.checkpoint(tabId, { status: "paused", recoveryRequired: true });
      patch(tabId, {
        cmdCount,
        failStreak,
        phase: "paused",
        pauseReason: "并行查询命令全部超时或被中断，已暂停以待核查结果。",
      });
      return;
    }
    const stepLimit = ctx.maxStepsPerTurn ?? MAX_STEPS_PER_TURN;
    if (cmdCount >= stepLimit) {
      kit.checkpoint(tabId, { status: "paused" });
      patch(tabId, {
        cmdCount,
        failStreak,
        phase: "paused",
        pauseReason: `本次请求已连续执行 ${cmdCount} 步（上限 ${stepLimit}），暂停以免失控。可查看结果后发送“继续”。`,
      });
      return;
    }
    patch(tabId, { cmdCount, failStreak, phase: "thinking" });
    await kit.chat(tabId);
  };

  kit.prepareOperationStep = async (tabId, step) => {
    const st = get().byTab[tabId];
    const ctx = ctxs.get(tabId);
    const op = st?.task?.operation;
    if (!st || !ctx || !op) return;
    const turn = ctx.turn;
    try {
      const target = await ipc.sessionExecutionTarget(ctx.sid, ctx.targetId);
      const scope = await ipc.sessionProjectScope(ctx.sid, ctx.targetId);
      if ((op.target && target !== op.target) || (op.targetBinding && scope !== op.targetBinding))
        throw new Error("执行目标已变化（目标或已验证主机身份不匹配），请重新核实，未派发检查或回滚。");
      const command =
        step === "rollback"
          ? op.plan.rollback?.command
          : step === "rollback-verify"
            ? op.plan.rollback?.verify.command
            : op.plan.verify.command;
      if (!command) throw new Error("当前任务没有完整的回滚方案。");
      const verdict = await ipc.rulesTest(command);
      const review = await ipc.agentPrepare(ctx.sid, command, op.workingDirectory, ctx.targetId);
      if (review.blocked) throw new Error(review.blocked);
      const nginxTest = isNginxConfigTest(command);
      if (
        step !== "rollback" &&
        (verdict.level === "dangerous" || (!isInspection(command, verdict, review) && !nginxTest))
      )
        throw new Error(
          "验证必须使用支持的只读检查或独立 Nginx 配置测试，不能执行脚本或变更；原任务已保留。",
        );
      const shell = ctx.targetId === "host" ? readShellState(ctx.sid) : undefined;
      const foreground =
        ctx.targetId === "host" && ctx.kind === "local" ? await ipc.sessionForegroundProcess(ctx.sid) : null;
      const warnings = environmentWarnings(shell, foreground);
      if (ctxs.get(tabId) !== ctx || ctx.turn !== turn) return;
      const tool: ProposedCommand = {
        review,
        title:
          step === "rollback"
            ? "回滚已记录的变更"
            : step === "rollback-verify"
              ? "验证回滚后的状态"
              : "验证变更结果",
        command,
        workingDirectory: op.workingDirectory,
        operationStep: step,
        explanation:
          (step === "rollback"
            ? "将执行此前记录的回滚命令，随后独立验证；请确认影响范围。"
            : `成功条件：exit 0、输出完整，且包含完整一行 ${JSON.stringify(step === "rollback-verify" ? op.plan.rollback!.verify.expect : op.plan.verify.expect)}。`) +
          (nginxTest
            ? "\nNginx 配置测试会打开配置引用的文件，需人工确认；通过不代表服务已重新加载或业务健康。"
            : "") +
          `\n执行目标：${target}` +
          (op.targetBinding ? "" : "\n旧任务缺少主机身份记录，请人工核实目标后确认。") +
          (warnings.length ? `\n${warnings.join("\n")}` : ""),
      };
      kit.checkpoint(tabId, {
        operation: {
          ...op,
          stage:
            step === "verify" ? "verifying" : step === "rollback-verify" ? "rollback-verifying" : op.stage,
        },
        currentStep: tool.title,
        status: "running",
      });
      patch(tabId, {
        phase: "awaiting_approval",
        pendingTool: tool,
        verdict,
        streamText: "",
        context: {
          ...st.context,
          shell,
          executionTarget: target,
          executionScope: scope,
          environmentWarnings: warnings,
        },
      });
      // Respect the backend's current approval policy; rollback is always a separate decision.
      if (step !== "rollback" && !nginxTest && !!op.targetBinding && review.automatic && !warnings.length) {
        kit.pushEntry(tabId, { kind: "intent", ...tool, level: verdict.level, outcome: "auto" });
        await kit.execute(tabId, command, true);
      }
    } catch (error) {
      if (ctxs.get(tabId) === ctx && ctx.turn === turn) fail(tabId, "检查点未能继续：", error);
    }
  };
}
