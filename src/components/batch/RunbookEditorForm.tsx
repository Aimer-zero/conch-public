import { useState } from "react";
import { Plus, Trash2 } from "lucide-react";
import type {
  RunbookInputVar,
  RunbookStep,
  RunbookStepKind,
  StructuredRunbook,
  StructuredRunbookInput,
} from "../../lib/types";
import { Select } from "../Select";

export const RUNBOOK_STEP_KIND_LABEL: Record<RunbookStepKind, string> = {
  probe: "只读探测 (Probe)",
  assert: "断言检查 (Assert)",
  ai_analyze: "AI 根因分析",
  approval: "人工审批门禁 (Approval)",
  action: "执行变更 (Action)",
  verify: "变更验证 (Verify)",
  shell: "Shell 命令",
  k8s: "Kubernetes 检查",
  docker: "Docker 检查",
  mcp: "外部 MCP 工具",
};

const CATEGORY_OPTIONS = [
  { value: "k8s", label: "Kubernetes" },
  { value: "shell", label: "Shell / Linux" },
  { value: "docker", label: "Docker" },
  { value: "incident", label: "故障应急" },
  { value: "custom", label: "自定义" },
];

function emptyStep(idx: number): RunbookStep {
  return {
    id: `step-${idx + 1}`,
    title: "",
    kind: "probe",
    command: "",
    dependsOn: [],
  };
}

interface Props {
  initial: StructuredRunbook | null;
  saving: boolean;
  onSave: (input: StructuredRunbookInput) => Promise<void>;
  onCancel: () => void;
}

export function RunbookEditorForm({ initial, saving, onSave, onCancel }: Props) {
  const [name, setName] = useState(initial?.name ?? "");
  const [description, setDescription] = useState(initial?.description ?? "");
  const [category, setCategory] = useState(initial?.category || "k8s");
  const [inputs, setInputs] = useState<RunbookInputVar[]>(() =>
    initial
      ? (initial.inputs ?? []).map((i) => ({ ...i }))
      : [{ name: "namespace", label: "命名空间", defaultValue: "default", required: true }],
  );
  const [steps, setSteps] = useState<RunbookStep[]>(() =>
    initial
      ? initial.steps.map((s) => ({
          ...s,
          expectContains: s.expectContains ?? s.expectedPattern ?? "",
          dependsOn: [...(s.dependsOn ?? [])],
        }))
      : [
          {
            id: "probe-1",
            title: "采集运行状态",
            kind: "probe",
            command: "kubectl get pods -n {{namespace}}",
            dependsOn: [],
          },
          {
            id: "approval-1",
            title: "人工确认变更",
            kind: "approval",
            prompt: "请核实探测结果后批准继续执行",
            dependsOn: ["probe-1"],
          },
        ],
  );
  const [error, setError] = useState<string | null>(null);

  const handleSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    setError(null);
    if (saving || !name.trim()) return;
    const baseSteps = steps
      .filter((s) => s.title.trim())
      .map((s, idx) => ({
        ...s,
        id: s.id.trim() || `step-${idx + 1}`,
        title: s.title.trim(),
      }));
    const validIds = new Set(baseSteps.map((s) => s.id));
    const cleanSteps = baseSteps.map((s) => {
      const cleanedDeps = (s.dependsOn ?? []).filter((d) => d !== s.id && validIds.has(d));
      const pattern = (s.expectContains ?? s.expectedPattern ?? "").trim();
      return {
        ...(s.description ? { description: s.description } : {}),
        ...(s.mcpServerId ? { mcpServerId: s.mcpServerId } : {}),
        ...(s.mcpToolName ? { mcpToolName: s.mcpToolName } : {}),
        ...(s.mcpArguments !== undefined ? { mcpArguments: s.mcpArguments } : {}),
        ...(s.readOnly !== undefined ? { readOnly: s.readOnly } : {}),
        ...(s.requireApproval !== undefined ? { requireApproval: s.requireApproval } : {}),
        ...(s.onFailure ? { onFailure: s.onFailure } : {}),
        id: s.id,
        title: s.title,
        kind: s.kind,
        ...(s.command?.trim() ? { command: s.command.trim() } : {}),
        ...(s.prompt?.trim() ? { prompt: s.prompt.trim() } : {}),
        ...(pattern ? { expectContains: pattern, expectedPattern: pattern } : {}),
        ...(cleanedDeps.length ? { dependsOn: cleanedDeps } : {}),
      };
    });
    if (!cleanSteps.length) {
      setError("请至少添加一个有效步骤");
      return;
    }
    const cleanInputs = inputs
      .filter((i) => i.name.trim())
      .map((i) => ({
        name: i.name.trim(),
        ...(i.label?.trim() ? { label: i.label.trim() } : {}),
        ...(i.defaultValue !== undefined ? { defaultValue: i.defaultValue } : {}),
        ...(i.required !== undefined ? { required: i.required } : {}),
      }));
    await onSave({
      ...(initial?.id ? { id: initial.id } : {}),
      name: name.trim(),
      description: description.trim(),
      category,
      inputs: cleanInputs,
      steps: cleanSteps,
    });
  };

  const fieldClass =
    "conch-input-glass w-full min-w-0 rounded-lg px-2.5 py-1.5 text-xs text-neutral-100 placeholder:text-neutral-500";
  const compactFieldClass =
    "conch-input-glass min-w-0 rounded-lg px-2.5 py-1.5 text-[11px] text-neutral-100 placeholder:text-neutral-500";
  const secondaryBtn =
    "inline-flex items-center justify-center gap-1 rounded-lg border border-white/[0.1] bg-white/[0.04] px-2.5 py-1 text-[11px] text-neutral-200 transition-colors hover:border-white/[0.18] hover:bg-white/[0.09] disabled:opacity-40";

  return (
    <form onSubmit={(e) => void handleSubmit(e)} className="space-y-5">
      <div className="flex items-center justify-between border-b border-white/[0.07] pb-3.5">
        <div className="flex items-center gap-2">
          <span aria-hidden="true" className="h-2 w-2 rounded-full bg-neutral-300" />
          <h3 className="text-xs font-semibold tracking-wide text-neutral-100">
            {initial ? "编辑结构化 Runbook" : "新建结构化 Runbook"}
          </h3>
        </div>
        <button
          type="button"
          onClick={onCancel}
          className="rounded-md px-2 py-1 text-xs text-weak transition-colors hover:bg-white/[0.06] hover:text-neutral-100"
        >
          返回执行视图
        </button>
      </div>

      <div className="space-y-2.5">
        <div className="grid gap-2.5 sm:grid-cols-2">
          <input
            aria-label="Runbook 名称"
            required
            value={name}
            onChange={(e) => setName(e.currentTarget.value)}
            placeholder="例如：K8s CrashLoopBackOff 标准排障"
            className={fieldClass}
          />
          <Select
            aria-label="Runbook 分类"
            className="w-full"
            value={category}
            onValueChange={setCategory}
            options={CATEGORY_OPTIONS}
          />
        </div>
        <input
          aria-label="Runbook 描述"
          value={description}
          onChange={(e) => setDescription(e.currentTarget.value)}
          placeholder="简述适用故障场景与目标"
          className={fieldClass}
        />
      </div>

      {/* Inputs editor */}
      <div className="space-y-2.5 border-t border-white/[0.07] pt-4">
        <div className="flex items-center justify-between gap-2">
          <span className="text-xs font-medium text-neutral-200">
            运行时变量（模板中使用 &#123;&#123;name&#125;&#125;）
          </span>
          <button
            type="button"
            onClick={() => setInputs([...inputs, { name: "", label: "", defaultValue: "", required: false }])}
            className={secondaryBtn}
          >
            <Plus size={11} aria-hidden="true" /> 添加变量
          </button>
        </div>
        {inputs.map((v, i) => (
          <div key={i} className="grid grid-cols-12 items-center gap-1.5">
            <input
              aria-label={`变量 ${i + 1} 键名`}
              value={v.name}
              onChange={(e) => {
                const val = e.currentTarget.value;
                setInputs((prev) => prev.map((x, idx) => (idx === i ? { ...x, name: val } : x)));
              }}
              placeholder="pod"
              className={`${compactFieldClass} col-span-3 px-2 font-mono`}
            />
            <input
              aria-label={`变量 ${i + 1} 显示名`}
              value={v.label ?? ""}
              onChange={(e) => {
                const val = e.currentTarget.value;
                setInputs((prev) => prev.map((x, idx) => (idx === i ? { ...x, label: val } : x)));
              }}
              placeholder="Pod 名称"
              className={`${compactFieldClass} col-span-4 px-2`}
            />
            <input
              aria-label={`变量 ${i + 1} 默认值`}
              value={v.defaultValue ?? ""}
              onChange={(e) => {
                const val = e.currentTarget.value;
                setInputs((prev) => prev.map((x, idx) => (idx === i ? { ...x, defaultValue: val } : x)));
              }}
              placeholder="默认值"
              className={`${compactFieldClass} col-span-3 px-2 font-mono`}
            />
            <label className="col-span-1 flex items-center justify-center" title="必填">
              <input
                type="checkbox"
                checked={Boolean(v.required)}
                onChange={(e) => {
                  const checked = e.currentTarget.checked;
                  setInputs((prev) => prev.map((x, idx) => (idx === i ? { ...x, required: checked } : x)));
                }}
              />
            </label>
            <button
              type="button"
              aria-label={`移除变量 ${i + 1}`}
              onClick={() => setInputs((prev) => prev.filter((_, idx) => idx !== i))}
              className="col-span-1 inline-flex items-center justify-center rounded p-1 text-weak transition-colors hover:bg-danger/10 hover:text-danger"
            >
              <Trash2 size={12} aria-hidden="true" />
            </button>
          </div>
        ))}
      </div>

      {/* Steps editor */}
      <div className="space-y-3 border-t border-white/[0.07] pt-4">
        <div className="flex items-center justify-between gap-2">
          <span className="text-xs font-medium text-neutral-200">DAG 执行步骤</span>
          <button
            type="button"
            onClick={() => setSteps((prev) => [...prev, emptyStep(prev.length)])}
            className={secondaryBtn}
          >
            <Plus size={11} aria-hidden="true" /> 添加步骤
          </button>
        </div>
        <div className="conch-glass-card divide-y divide-white/[0.06] overflow-hidden rounded-lg">
          {steps.map((step, i) => (
            <div key={i} className="space-y-2.5 p-3.5">
              <div className="grid gap-2 sm:grid-cols-3">
                <input
                  aria-label={`步骤 ${i + 1} ID`}
                  value={step.id}
                  onChange={(e) => {
                    const val = e.currentTarget.value;
                    setSteps((prev) => {
                      const oldId = prev[i]?.id;
                      return prev.map((x, idx) => {
                        if (idx === i) return { ...x, id: val };
                        if (oldId && x.dependsOn?.includes(oldId)) {
                          return {
                            ...x,
                            dependsOn: x.dependsOn.map((d) => (d === oldId ? val : d)),
                          };
                        }
                        return x;
                      });
                    });
                  }}
                  placeholder="step-1"
                  className={`${compactFieldClass} font-mono`}
                />
                <input
                  aria-label={`步骤 ${i + 1} 标题`}
                  required
                  value={step.title}
                  onChange={(e) => {
                    const val = e.currentTarget.value;
                    setSteps((prev) => prev.map((x, idx) => (idx === i ? { ...x, title: val } : x)));
                  }}
                  placeholder="步骤标题"
                  className={compactFieldClass}
                />
                <div className="flex items-center gap-1.5">
                  <Select
                    aria-label={`步骤 ${i + 1} 类型`}
                    className="w-full min-w-0 flex-1"
                    value={step.kind}
                    onValueChange={(v) =>
                      setSteps((prev) =>
                        prev.map((x, idx) => (idx === i ? { ...x, kind: v as RunbookStepKind } : x)),
                      )
                    }
                    options={(Object.keys(RUNBOOK_STEP_KIND_LABEL) as RunbookStepKind[]).map((k) => ({
                      value: k,
                      label: RUNBOOK_STEP_KIND_LABEL[k],
                    }))}
                  />
                  {steps.length > 1 && (
                    <button
                      type="button"
                      aria-label={`删除步骤 ${i + 1}`}
                      onClick={() =>
                        setSteps((prev) => {
                          const removedId = prev[i]?.id;
                          return prev
                            .filter((_, idx) => idx !== i)
                            .map((x) =>
                              removedId && x.dependsOn?.includes(removedId)
                                ? { ...x, dependsOn: x.dependsOn.filter((d) => d !== removedId) }
                                : x,
                            );
                        })
                      }
                      className="shrink-0 rounded-md p-1.5 text-weak transition-colors hover:bg-danger/10 hover:text-danger"
                    >
                      <Trash2 size={12} aria-hidden="true" />
                    </button>
                  )}
                </div>
              </div>
              {(step.kind === "probe" ||
                step.kind === "assert" ||
                step.kind === "action" ||
                step.kind === "verify" ||
                step.kind === "shell" ||
                step.kind === "k8s" ||
                step.kind === "docker") && (
                <input
                  aria-label={`步骤 ${i + 1} 命令`}
                  value={step.command ?? ""}
                  onChange={(e) => {
                    const val = e.currentTarget.value;
                    setSteps((prev) => prev.map((x, idx) => (idx === i ? { ...x, command: val } : x)));
                  }}
                  placeholder="命令模板，如 kubectl describe pod {{pod}} -n {{namespace}}"
                  className={`${compactFieldClass} w-full font-mono`}
                />
              )}
              {(step.kind === "assert" || step.kind === "verify") && (
                <input
                  aria-label={`步骤 ${i + 1} 期望包含文本`}
                  value={step.expectContains ?? ""}
                  onChange={(e) => {
                    const val = e.currentTarget.value;
                    setSteps((prev) => prev.map((x, idx) => (idx === i ? { ...x, expectContains: val } : x)));
                  }}
                  placeholder="期望输出包含的子串（例如 Running）"
                  className={`${compactFieldClass} w-full font-mono`}
                />
              )}
              {(step.kind === "ai_analyze" || step.kind === "approval") && (
                <textarea
                  aria-label={`步骤 ${i + 1} 提示词或审批说明`}
                  rows={2}
                  value={step.prompt ?? ""}
                  onChange={(e) => {
                    const val = e.currentTarget.value;
                    setSteps((prev) => prev.map((x, idx) => (idx === i ? { ...x, prompt: val } : x)));
                  }}
                  placeholder={
                    step.kind === "approval" ? "人工审批提示说明..." : "输入给 AI 的根因分析提示词..."
                  }
                  className={`${compactFieldClass} w-full`}
                />
              )}
              {i > 0 && (
                <div className="flex flex-wrap items-center gap-1.5 pt-0.5 text-[10.5px] text-weak">
                  <span>依赖步骤：</span>
                  {steps.slice(0, i).map((prev) => {
                    const checked = (step.dependsOn ?? []).includes(prev.id);
                    return (
                      <button
                        key={prev.id}
                        type="button"
                        onClick={() => {
                          const cur = step.dependsOn ?? [];
                          const next = checked ? cur.filter((x) => x !== prev.id) : [...cur, prev.id];
                          setSteps((all) => all.map((x, idx) => (idx === i ? { ...x, dependsOn: next } : x)));
                        }}
                        className={`rounded-md border px-2 py-0.5 font-mono transition-colors ${
                          checked
                            ? "border-white/[0.24] bg-white/[0.12] text-white"
                            : "border-white/[0.08] bg-white/[0.03] text-weak hover:border-white/[0.16] hover:text-neutral-200"
                        }`}
                      >
                        {prev.id}
                      </button>
                    );
                  })}
                </div>
              )}
            </div>
          ))}
        </div>
      </div>

      {error && (
        <p
          role="alert"
          className="rounded-lg border border-danger/35 bg-danger/10 px-3 py-2 text-xs text-danger"
        >
          {error}
        </p>
      )}

      <div className="flex justify-end gap-2 border-t border-white/[0.07] pt-3.5">
        <button
          type="button"
          onClick={onCancel}
          className="inline-flex items-center justify-center gap-1.5 rounded-md border border-white/[0.1] bg-white/[0.04] px-3 py-1.5 text-xs text-neutral-200 transition-colors hover:border-white/[0.18] hover:bg-white/[0.09]"
        >
          取消
        </button>
        <button
          type="submit"
          disabled={saving}
          className="inline-flex items-center justify-center gap-1.5 rounded-md bg-neutral-100 px-4 py-1.5 text-xs font-medium text-bg transition-colors hover:bg-white disabled:opacity-40"
        >
          {saving ? "保存中…" : "保存 Runbook"}
        </button>
      </div>
    </form>
  );
}
