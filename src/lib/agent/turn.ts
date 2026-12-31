// Starting a user request: verify the target and provider, gather environment context,
// record the task, then hand the first model round to the loop.
import { ipc } from "../ipc";
import { useToastStore } from "../../stores/toast";
import { loadProjects, selectProject, projectCandidates, projectContext } from "../projects";
import { loadMemories } from "../agentMemory";
import {
  readTerminalDirectory,
  readShellState,
  explicitDirectory,
  terminalSelection,
  environmentWarnings,
} from "../terminalContext";
import { translate } from "../i18n";
import { planTask } from "../agentOperations";
import { userMessage, type AgentTask, type Entry, type UserContext } from "../agentContext";
import { assembleMsgs } from "./events";
import { parseRoutingConfig } from "./budget";
import { estimateContextUsage } from "./report";
import { loadExternalMcpTools } from "./mcpClientTools";
import { ctxs, recipientLabel, type AgentTab, type Kit } from "./runtime";

export async function startTurn(
  kit: Kit,
  tabId: string,
  tab: AgentTab,
  text: string,
  suppliedContext?: UserContext,
): Promise<void | false> {
  const { get, patch } = kit;
  const images = suppliedContext?.images?.length ? suppliedContext.images : undefined;
  let trimmed = text.trim();
  if (!trimmed && !images) return;
  if (!trimmed && images) trimmed = "请分析附带的截图并给出排查建议。";
  if (trimmed.length > 8000) {
    useToastStore.getState().push("error", "单条指令最多 8000 字符，请缩小范围或使用终端选区附件");
    return;
  }
  if (!ctxs.has(tabId)) await get().attach(tabId, tab); // 防御：未挂载先挂
  const st = get().byTab[tabId];
  const ctx = ctxs.get(tabId);
  if (
    !ctx ||
    ctx.sid !== tab.sessionId ||
    ctx.kind !== tab.kind ||
    ctx.hostId !== (tab.hostId ?? 0) ||
    (suppliedContext?.intent && ctx.targetId !== "host")
  ) {
    useToastStore.getState().push("error", translate("agent.taskChanged"));
    return false;
  }
  if (!st || st.recipientPrompt || st.projectPrompt) return;
  if (st.phase === "awaiting_approval") {
    useToastStore.getState().push("error", "请先处理待审批的命令");
    return;
  }
  if (st.phase === "thinking" || st.phase === "executing") {
    if (suppliedContext?.intent || suppliedContext?.workflow) {
      useToastStore.getState().push("error", translate("agent.taskBusy"));
      return false;
    }
    // Like a chat with a working colleague: the message is delivered at the next step.
    patch(tabId, { queued: [...(st.queued ?? []), trimmed] });
    return;
  }
  if (st.phase === "stopping") {
    useToastStore.getState().push("error", "正在停止，请稍候");
    return;
  }
  if (st.queued?.length) {
    trimmed = [...st.queued, trimmed].join("\n\n").slice(0, 8000);
    patch(tabId, { queued: undefined });
  }
  // 命令计数仅记录当前对话轮次，不限制后续提议。
  patch(tabId, { cmdCount: 0 });
  // 组装须用 push 前的 entries 快照，否则当轮 user 消息会重复出现两次
  const before = get().byTab[tabId];
  if (!before) return;
  const previous = before.task;
  const continuing =
    previous &&
    (ctx.recovering ||
      (previous.operation && !["verified", "rolled-back"].includes(previous.operation.stage)));
  if (continuing && suppliedContext?.intent) {
    useToastStore.getState().push("error", translate("agent.taskBusy"));
    return false;
  }
  const kubeScope = continuing ? previous.kubeScope : suppliedContext?.kubeScope;
  ctx.tab = tab;
  ctx.planCorrections = 0;
  const override = suppliedContext?.directory && explicitDirectory(suppliedContext.directory.path);
  if (suppliedContext?.directory && (!override || (tab.kind === "ssh" && override.shell !== "posix"))) {
    useToastStore.getState().push("error", "工作目录无效：请填写目标主机的绝对路径或 ~/ 路径");
    return;
  }
  const directory = ctx.targetId === "host" ? override || readTerminalDirectory(ctx.sid) : override;
  ctx.cwd = directory && (tab.kind === "local" || directory.shell === "posix") ? directory.path : null;
  ctx.directorySource = directory?.source;
  const context: UserContext = {
    ...(kubeScope ? { kubeScope } : {}),
    ...(ctx.cwd && directory ? { directory: { ...directory } } : {}),
    ...(suppliedContext?.selection ? { selection: terminalSelection(suppliedContext.selection) } : {}),
    ...(ctx.targetId === "host" && readShellState(ctx.sid) ? { shell: readShellState(ctx.sid) } : {}),
  };
  ctx.turn += 1;
  ctx.requestId = undefined;
  const turn = ctx.turn;
  const stale = () => ctxs.get(tabId) !== ctx || ctx.turn !== turn;
  patch(tabId, { phase: "thinking", failStreak: 0, pauseReason: undefined, context });
  try {
    if (ctx.targetId !== "host") {
      const verified = await ipc.agentTargetSelect(ctx.sid, ctx.targetId);
      if (stale()) return;
      if (verified.id !== ctx.targetId) throw new Error(translate("agent.taskChanged"));
      patch(tabId, { target: verified });
    }
    const [mode, provider, restore, routingRaw, localPath, target, foreground, memories, externalMcpTools] =
      await Promise.all([
        ipc.agentPolicyEffective(ctx.sid).then((policy) => (policy.mode === "confirm" ? "manual" : "auto")),
        ipc.settingsGet("provider.default"),
        ipc.settingsGet("agent.restore"),
        ipc.settingsGet("agent.routing.v1").catch(() => null),
        ctx.targetId === "host" && tab.kind === "local" && !override
          ? ipc.sessionDirectory(ctx.sid).catch(() => null)
          : Promise.resolve(null),
        ipc.sessionExecutionTarget(ctx.sid, ctx.targetId),
        ctx.targetId === "host" && tab.kind === "local"
          ? ipc.sessionForegroundProcess(ctx.sid)
          : Promise.resolve(null),
        loadMemories().catch(() => []),
        loadExternalMcpTools().catch(() => []),
      ]);
    if (stale()) return;
    const routing = parseRoutingConfig(routingRaw);
    ctx.maxStepsPerTurn = routing.maxStepsPerTurn;
    ctx.autoCompactThresholdPct = routing.autoCompactThresholdPct;
    ctx.maxCostUsd = routing.maxCostUsd;
    ctx.fastProvider = routing.fastProvider;
    ctx.fallbackProvider = routing.fallbackProvider;
    ctx.fallbackAttempted = false;
    ctx.overflowCompactAttempted = false;
    ctx.memories = memories;
    ctx.externalMcpTools = externalMcpTools;
    patch(tabId, {
      autoCompactThresholdPct: routing.autoCompactThresholdPct,
      maxCostUsd: routing.maxCostUsd,
    });
    if (before.entries.length && (provider ?? null) !== ctx.provider) {
      ctx.pendingProvider = { tab, text: trimmed, context: suppliedContext, provider: provider ?? null };
      patch(tabId, {
        phase: "paused",
        recipientPrompt: { label: recipientLabel(provider ?? null), text: trimmed },
        pauseReason: undefined,
      });
      return;
    }
    ctx.provider = provider ?? null;
    if (!ctx.recipientSaved) {
      ctx.recipientSaved = true;
      kit.persistEntry(tabId, { kind: "recipient", provider: ctx.provider, entryStart: ctx.historyStart });
    }
    patch(tabId, { recipient: recipientLabel(ctx.provider) });
    if (!target) throw new Error(translate("agent.taskChanged"));
    context.executionTarget = target;
    const scope = await ipc.sessionProjectScope(ctx.sid, ctx.targetId);
    if (stale()) return;
    const expected = continuing ? previous.binding : undefined;
    if (
      !scope ||
      (expected &&
        (expected.targetId !== ctx.targetId ||
          expected.executionTarget !== target ||
          expected.executionScope !== scope))
    )
      throw new Error(translate("agent.taskChanged"));
    context.executionScope = scope;
    const projects = await loadProjects(scope);
    if (stale()) return;
    const candidates = projectCandidates(projects, trimmed, ctx.cwd ?? undefined);
    const project = suppliedContext?.projectId
      ? projects.find((p) => p.id === suppliedContext.projectId)
      : selectProject(projects, trimmed, ctx.cwd ?? undefined);
    if (suppliedContext?.projectId && !project) throw new Error("所选项目资料已变化，请重新选择项目。");
    if (!project && candidates.length > 1) {
      ctx.pendingProject = { tab, text: trimmed, context: suppliedContext };
      patch(tabId, {
        phase: "paused",
        projectPrompt: {
          text: trimmed,
          candidates: candidates.map(({ id, name, directory, service }) => ({
            id,
            name,
            directory,
            service,
          })),
        },
      });
      return;
    }
    if (project) {
      context.project = projectContext(project, context.shell);
    } else if (projects.length)
      context.projects = projects.map((p) => ({ name: p.name, directory: p.directory }));
    if (foreground) context.foregroundProcess = foreground;
    const warnings = environmentWarnings(context.shell, foreground);
    if (warnings.length) context.environmentWarnings = warnings;
    const localDirectory = localPath && explicitDirectory(localPath);
    if (localDirectory) {
      ctx.cwd = localDirectory.path;
      ctx.directorySource = "process";
      context.directory = { ...localDirectory, source: "process" };
      patch(tabId, { context });
    }
    if (
      ctx.targetId === "host" &&
      !override &&
      (foreground ||
        context.shell?.identityChanged ||
        context.shell?.invocationHint ||
        context.shell?.environment?.container)
    ) {
      ctx.cwd = null;
      ctx.directorySource = undefined;
      delete context.directory;
    }
    if (context.project && !override && !context.environmentWarnings?.length) {
      const dir = explicitDirectory(context.project.directory);
      if (dir) {
        ctx.cwd = dir.path;
        ctx.directorySource = "manual";
        context.directory = dir;
      }
    }
    patch(tabId, { context });
    ctx.mode = mode === "auto" ? "auto" : "manual";
    ctx.restore = restore !== "off";
    if (provider) {
      try {
        ctx.model = JSON.parse(provider).model ?? "unknown";
      } catch {
        ctx.model = "unknown";
      }
    }
    patch(tabId, { mode: ctx.mode, model: ctx.model });
  } catch (e) {
    if (!stale()) kit.failToIdle(tabId, "读取 Agent 配置失败：", e);
    return false;
  }
  // Persist task progress independently of rendered messages, preserving old conversations.
  const now = new Date().toISOString();
  const binding = {
    targetId: ctx.targetId,
    executionTarget: context.executionTarget,
    executionScope: context.executionScope,
  };
  const task: AgentTask = continuing
    ? { ...previous, binding, status: "running", updatedAt: now }
    : {
        binding,
        ...(kubeScope ? { kubeScope } : {}),
        id: crypto.randomUUID(),
        goal: trimmed,
        status: "running",
        startedAt: now,
        updatedAt: now,
        completedCommands: 0,
        entryStart: before.entries.length,
        ...planTask(trimmed, suppliedContext?.workflow, suppliedContext?.intent),
      };
  if (ctx.recovering || context.project?.needsReverify) task.inspected = false;
  patch(tabId, { task, phase: "thinking", streamText: "", streamReasoning: "", pendingTool: null });
  kit.persistEntry(tabId, { kind: "task", task });
  const entry: Extract<Entry, { kind: "user" }> = {
    kind: "user",
    text: trimmed,
    ...(images ? { images } : {}),
    ...(Object.keys(context).length ? { context } : {}),
  };
  const compactThreshold = ctx.autoCompactThresholdPct ?? 85;
  const activeBefore = before.entries.slice(ctx.historyStart);
  const projectedUsage = estimateContextUsage([...before.entries, entry], ctx.historyStart, ctx.model);
  let fallbackOpts: { budget: number; maxChars: number } | undefined;
  if (
    activeBefore.length >= 3 &&
    projectedUsage.percent >= compactThreshold &&
    ctx.autoCompactAttemptedAtEntry !== before.entries.length &&
    !before.compacting
  ) {
    const compacted = await kit.compactContext(tabId, "auto");
    if (ctxs.get(tabId) !== ctx || ctx.turn !== turn) return;
    if (!compacted) {
      const currentCount = get().byTab[tabId]?.entries.length ?? before.entries.length;
      ctx.autoCompactAttemptedAtEntry = currentCount + 1;
      fallbackOpts = { budget: 40, maxChars: Math.round(projectedUsage.maxChars * 1.6) };
    }
  }
  const latest = get().byTab[tabId];
  if (!latest) return;
  const msgs = assembleMsgs(ctx, { ...latest, task }, fallbackOpts);
  msgs.push(userMessage(entry));
  kit.pushEntry(tabId, entry);
  await kit.chat(tabId, msgs);
}
