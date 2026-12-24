import { useEffect, useRef, useState } from "react";
import { ipc } from "../lib/ipc";
import { parseProjects, projectKey, environmentStamp, type ProjectMemory } from "../lib/projects";
import { readLastTerminalDirectory, readShellState, explicitDirectory } from "../lib/terminalContext";
import { useDialog } from "../lib/useDialog";
const field = "mt-1 w-full rounded border border-edge bg-raised px-2 py-1.5";
export function ProjectDialog({
  sid,
  expectedTarget = "host",
  onClose,
}: {
  sid: string;
  expectedTarget?: string;
  onClose: () => void;
}) {
  const [target, setTarget] = useState(""),
    [scope, setScope] = useState(""),
    [items, setItems] = useState<ProjectMemory[]>([]),
    [error, setError] = useState(""),
    [busy, setBusy] = useState(false);
  const [original, setOriginal] = useState<string | null>(null);
  const loadedScope = useRef("");
  const container = scope.startsWith('["container",');
  const empty = (): ProjectMemory => ({
    id: crypto.randomUUID(),
    name: "",
    directory: container ? "" : (readLastTerminalDirectory(sid)?.path ?? ""),
    deployment: "",
    service: "",
    instructions: "",
    confirmedAt: "",
    environment: "",
  });
  const [draft, setDraft] = useState<ProjectMemory>(empty);
  const ref = useDialog(onClose, busy);
  useEffect(() => {
    let alive = true;
    setTarget("");
    setError("");
    void ipc
      .sessionExecutionTarget(sid, expectedTarget)
      .then(async (target) => {
        const scope = await ipc.sessionProjectScope(sid, expectedTarget);
        if (loadedScope.current && scope !== loadedScope.current)
          throw Error("连接目标已变化，当前窗口的草稿已保留；请返回原目标或复制内容后重新打开。");
        if (loadedScope.current === scope) {
          if (alive) setTarget(target);
          return;
        }
        const raw = await ipc.settingsGet(projectKey(scope));
        const items = parseProjects(raw);
        if (alive) {
          const first = !loadedScope.current;
          loadedScope.current = scope;
          setTarget(target);
          setScope(scope);
          setItems(items);
          setOriginal(raw);
          if (first && scope.startsWith('["container",'))
            setDraft((previous) => ({ ...previous, directory: "" }));
        }
      })
      .catch((e) => {
        if (alive) setError(String(e));
      });
    return () => {
      alive = false;
    };
  }, [sid, expectedTarget]);
  async function save(remove = false) {
    if (!target || busy) return;
    if (!remove && (!draft.name.trim() || !explicitDirectory(draft.directory))) {
      setError("请填写项目名称和有效的绝对目录。");
      return;
    }
    setBusy(true);
    setError("");
    try {
      const current = await ipc.sessionProjectScope(sid, expectedTarget);
      if (current !== scope) throw Error("连接目标已变化，请重新打开项目资料。");
      const project = {
        ...draft,
        name: draft.name.trim(),
        confirmedAt: new Date().toISOString(),
        environment: environmentStamp(container ? undefined : readShellState(sid)),
      };
      const next = items.filter((p) => p.id !== draft.id);
      if (!remove) next.push(project);
      if (next.length > 20) throw Error("每个连接目标最多保存 20 个项目。");
      const value = JSON.stringify(next);
      parseProjects(value);
      await ipc.settingsCompareSet(projectKey(scope), original, value);
      setOriginal(value);
      setItems(next);
      setDraft(remove ? empty() : project);
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }
  return (
    <div
      className="fixed inset-0 z-[100] flex items-center justify-center bg-black/50"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget && !busy) onClose();
      }}
    >
      <div
        ref={ref}
        role="dialog"
        aria-modal="true"
        aria-label="项目资料"
        className="max-h-[85vh] w-[560px] max-w-[95vw] overflow-auto rounded-lg border border-edge bg-panel p-5 text-xs"
      >
        <h2 className="text-sm font-medium">项目资料</h2>
        <p className="my-2 text-weak break-all">{target || "正在读取连接…"}</p>
        <div className="mb-4 flex flex-wrap gap-2">
          {items.map((p) => (
            <button
              disabled={busy || !target}
              className="toolbar-button"
              key={p.id}
              onClick={() => setDraft(p)}
            >
              {p.name}
            </button>
          ))}
          <button disabled={busy} className="toolbar-button" onClick={() => setDraft(empty())}>
            新增项目
          </button>
        </div>
        <form
          onSubmit={(e) => {
            e.preventDefault();
            void save();
          }}
          className="space-y-3"
        >
          {(
            [
              ["name", "项目名称"],
              ["directory", "项目目录"],
              ["deployment", "部署方式"],
              ["service", "服务 / 容器名"],
            ] as const
          ).map(([key, label]) => (
            <label className="block" key={key}>
              {label}
              <input
                className={field}
                maxLength={1000}
                value={draft[key]}
                disabled={busy}
                readOnly={!target}
                onChange={(e) => setDraft({ ...draft, [key]: e.target.value })}
              />
            </label>
          ))}
          <label className="block">
            操作说明
            <textarea
              className={field}
              rows={3}
              maxLength={4000}
              value={draft.instructions}
              disabled={busy}
              readOnly={!target}
              onChange={(e) => setDraft({ ...draft, instructions: e.target.value })}
            />
          </label>
          <p className="text-weak">
            保存后作为你确认的项目资料。Agent 每次操作仍会核实现场；请勿填写密码或密钥。
          </p>
          {draft.source && <p className="text-weak break-all">来源：{draft.source}</p>}
          {draft.confirmedAt && (
            <p className="text-weak">上次确认：{new Date(draft.confirmedAt).toLocaleString()}</p>
          )}
          {error && (
            <p role="alert" className="text-danger">
              {error}
            </p>
          )}
          <div className="flex gap-2 justify-end">
            {items.some((p) => p.id === draft.id) && (
              <button
                type="button"
                disabled={busy}
                className="toolbar-button"
                onClick={() => void save(true)}
              >
                移除资料
              </button>
            )}
            <button type="button" disabled={busy} className="toolbar-button" onClick={onClose}>
              关闭
            </button>
            <button disabled={busy || !target} className="toolbar-button" type="submit">
              确认并保存
            </button>
          </div>
        </form>
      </div>
    </div>
  );
}
