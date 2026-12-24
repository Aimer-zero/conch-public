import { useEffect, useState } from "react";
import { ipc } from "../lib/ipc";
import { useDialog } from "../lib/useDialog";
import {
  parseNamedWorkspaces,
  parseWorkspace,
  workspaceSnapshot,
  type NamedWorkspace,
} from "../lib/workspace";
import { useSessionStore } from "../stores/sessions";

export function WorkspacesDialog({ onClose, onChanged }: { onClose: () => void; onChanged: () => void }) {
  const [items, setItems] = useState<NamedWorkspace[]>([]),
    [name, setName] = useState(""),
    [error, setError] = useState(""),
    [busy, setBusy] = useState(false),
    [loaded, setLoaded] = useState(false);
  const [original, setOriginal] = useState<string | null>(null);
  const ref = useDialog(onClose, busy);
  useEffect(() => {
    let alive = true;
    void Promise.all([ipc.settingsGet("workspaces.v1"), ipc.hostList()])
      .then(([raw, hosts]) => {
        const items = parseNamedWorkspaces(raw, hosts);
        if (alive) {
          setItems(items);
          setOriginal(raw);
          setLoaded(true);
        }
      })
      .catch((e) => {
        if (alive) setError(String(e));
      });
    return () => {
      alive = false;
    };
  }, []);
  async function save(next: NamedWorkspace[]) {
    const value = JSON.stringify(next);
    await ipc.settingsCompareSet("workspaces.v1", original, value);
    setOriginal(value);
    setItems(next);
    onChanged();
  }
  async function action(run: () => Promise<void>) {
    if (busy || !loaded) return;
    setBusy(true);
    setError("");
    try {
      await run();
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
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
        aria-label="命名工作区"
        className="max-h-[85vh] w-[560px] max-w-[95vw] overflow-auto rounded-lg border border-edge bg-panel p-5 text-xs"
      >
        <h2 className="mb-3 text-sm font-medium">命名工作区</h2>
        <form
          className="flex gap-2"
          onSubmit={(e) => {
            e.preventDefault();
            void action(async () => {
              const label = name.trim();
              if (!label || label.length > 80 || /[\x00-\x1f]/.test(label))
                throw Error("请填写 1–80 字的工作区名称。");
              if (items.some((i) => i.name === label)) throw Error("名称已存在，请使用另一个名称。");
              if (items.length >= 20) throw Error("最多保存 20 个工作区，请先移除不用的记录。");
              const state = useSessionStore.getState(),
                snapshot = workspaceSnapshot(state.tabs, state.activeId, state.layouts);
              if (!snapshot.tabs.length) throw Error("当前没有可保存的标签；快速连接请先保存为主机。");
              await save([
                ...items,
                { id: crypto.randomUUID(), name: label, updatedAt: new Date().toISOString(), snapshot },
              ]);
              setName("");
            });
          }}
        >
          <input
            aria-label="工作区名称"
            placeholder="例如 日常运维"
            maxLength={80}
            value={name}
            onChange={(e) => setName(e.target.value)}
            disabled={busy || !loaded}
            className="min-w-0 flex-1 rounded border border-edge bg-bg px-2 py-1.5"
          />
          <button type="submit" disabled={busy || !loaded} className="toolbar-button">
            保存当前
          </button>
        </form>
        {!loaded && !error && (
          <p role="status" className="py-3">
            正在读取…
          </p>
        )}
        {loaded && !items.length && <p className="py-5 text-weak">还没有保存的工作区。</p>}
        {items.map((item) => (
          <div key={item.id} className="flex items-center gap-3 border-b border-edge py-3">
            <div className="min-w-0 flex-1">
              <p className="truncate">{item.name}</p>
              <p className="mt-1 text-weak">
                {item.snapshot.tabs.length} 个窗格 · {new Date(item.updatedAt).toLocaleString()}
              </p>
              {item.snapshot.tabs.some((t) => t.restoreIssue) && (
                <p className="mt-1 text-warn">部分主机或执行目标已失效，打开后可查看。</p>
              )}
            </div>
            <button
              className="toolbar-button"
              disabled={busy}
              onClick={() =>
                void action(async () => {
                  const hosts = await ipc.hostList();
                  const saved = parseWorkspace(JSON.stringify(item.snapshot), hosts);
                  if (!saved) throw Error("无法读取此工作区。");
                  useSessionStore.getState().openWorkspace(saved);
                  onClose();
                })
              }
            >
              打开
            </button>
            <button
              className="toolbar-button"
              disabled={busy}
              aria-label={`移除工作区 ${item.name}`}
              onClick={() => void action(() => save(items.filter((i) => i.id !== item.id)))}
            >
              移除
            </button>
          </div>
        ))}
        {error && (
          <p role="alert" className="mt-3 text-danger">
            {error}
          </p>
        )}
        <div className="mt-4 flex justify-end">
          <button className="toolbar-button" disabled={busy} onClick={onClose}>
            关闭
          </button>
        </div>
      </div>
    </div>
  );
}
