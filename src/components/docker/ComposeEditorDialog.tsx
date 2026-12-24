import { useMemo, useState } from "react";
import { createTwoFilesPatch } from "diff";
import { FileCode, Play, X } from "lucide-react";
import { askAi } from "../../lib/agent/askAi";
import { useDialog } from "../../lib/useDialog";

interface Props {
  context: string;
  sessionId?: string;
  initialFile?: string;
  initialContent?: string;
  onClose: () => void;
}

export function ComposeEditorDialog({
  context,
  sessionId,
  initialFile = "compose.yaml",
  initialContent = "",
  onClose,
}: Props) {
  const [filePath, setFilePath] = useState(initialFile);
  const [baseline, setBaseline] = useState(initialContent);
  const [draft, setDraft] = useState(initialContent);
  const [healthUrl, setHealthUrl] = useState("http://127.0.0.1:8080/healthz");
  const [step, setStep] = useState<"edit" | "diff">("edit");
  const ref = useDialog(onClose, false);

  const patch = useMemo(
    () =>
      createTwoFilesPatch(
        filePath || "compose.yaml",
        filePath || "compose.yaml",
        baseline,
        draft,
        "原配置",
        "新配置",
      ),
    [filePath, baseline, draft],
  );
  const changed = draft !== baseline;

  function deployWithAgent() {
    const prompt = [
      `请按以下步骤安全部署 Docker Compose 文件 \`${filePath}\`（context=${context || "default"}）：`,
      `1. 先只读核实目标文件与当前运行的 Compose 服务（docker_query）。`,
      `2. 备份原文件，将下方用户确认的新配置写入 \`${filePath}\` 并执行 \`docker compose -f ${filePath} config -q\` 校验语法（需人工审批）。`,
      `3. 语法通过后再执行 \`docker compose -f ${filePath} up -d\`（需人工审批）。`,
      healthUrl.trim()
        ? `4. 部署后用只读检查验证容器运行状态及健康端点 \`${healthUrl.trim()}\` 返回 2xx；失败则给出回滚方案。`
        : `4. 部署后用 docker_query 验证所有服务运行正常。`,
    ].join("\n");
    const selection = `--- 差异预览 ---\n${patch}\n\n--- 新配置全文 ---\n${draft}`.slice(0, 7500);
    onClose();
    askAi({ prompt, selection, sessionId });
  }

  return (
    <div
      ref={ref}
      role="dialog"
      aria-modal="true"
      aria-label="Compose 编辑与部署"
      tabIndex={-1}
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/60 p-4 text-xs"
    >
      <div className="flex max-h-[85vh] w-full max-w-3xl flex-col rounded-lg border border-edge bg-panel shadow-xl">
        <header className="flex items-center justify-between border-b border-edge px-4 py-3">
          <div className="flex items-center gap-2 font-semibold text-neutral-100">
            <FileCode size={15} className="text-accent" aria-hidden="true" />
            <span>Compose 编辑 · 差异预览 · 部署验证</span>
          </div>
          <button type="button" className="toolbar-button" aria-label="关闭" onClick={onClose}>
            <X size={14} />
          </button>
        </header>

        <div className="min-h-0 flex-1 space-y-3 overflow-y-auto p-4">
          <div className="grid grid-cols-2 gap-3">
            <label className="block">
              Compose 文件路径
              <input
                className="mt-1 w-full rounded border border-edge bg-raised px-2.5 py-1.5 font-mono"
                value={filePath}
                onChange={(e) => setFilePath(e.target.value)}
              />
            </label>
            <label className="block">
              部署后 HTTP 健康检查地址（可选）
              <input
                className="mt-1 w-full rounded border border-edge bg-raised px-2.5 py-1.5 font-mono"
                value={healthUrl}
                onChange={(e) => setHealthUrl(e.target.value)}
                placeholder="http://127.0.0.1:8080/healthz"
              />
            </label>
          </div>

          <div className="flex gap-2">
            <button
              type="button"
              className={`toolbar-button ${step === "edit" ? "bg-accent/15 text-accent" : ""}`}
              onClick={() => setStep("edit")}
            >
              1. 编辑配置
            </button>
            <button
              type="button"
              className={`toolbar-button ${step === "diff" ? "bg-accent/15 text-accent" : ""}`}
              onClick={() => setStep("diff")}
            >
              2. 差异预览
            </button>
            {!baseline && draft && (
              <button type="button" className="toolbar-button ml-auto" onClick={() => setBaseline(draft)}>
                设为基线
              </button>
            )}
          </div>

          {step === "edit" ? (
            <textarea
              aria-label="Compose YAML 内容"
              rows={14}
              className="w-full rounded border border-edge bg-bg p-3 font-mono text-xs leading-5"
              placeholder="粘贴或编辑 docker-compose.yml / compose.yaml 内容…"
              value={draft}
              onChange={(e) => setDraft(e.target.value)}
            />
          ) : (
            <pre
              aria-label="Compose 差异预览"
              className="max-h-80 overflow-auto rounded border border-edge bg-bg p-3 font-mono text-xs leading-5"
            >
              {changed ? patch : "当前没有改动（可先在编辑页点击“设为基线”再修改以查看差异）。"}
            </pre>
          )}
        </div>

        <footer className="flex items-center justify-between border-t border-edge px-4 py-3">
          <span className="text-weak">部署与健康检查将通过 Agent 审批流程执行，每步变更均可核对与回滚。</span>
          <div className="flex gap-2">
            <button type="button" className="toolbar-button" onClick={onClose}>
              取消
            </button>
            <button
              type="button"
              className="inline-flex items-center gap-1.5 rounded-md bg-neutral-100 px-3 py-1 text-xs font-medium text-bg transition-colors hover:bg-white disabled:opacity-40"
              disabled={!draft.trim()}
              onClick={deployWithAgent}
            >
              <Play size={13} aria-hidden="true" />
              预览并交由 Agent 部署验证
            </button>
          </div>
        </footer>
      </div>
    </div>
  );
}
