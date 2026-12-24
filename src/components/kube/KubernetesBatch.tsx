import { useState } from "react";
import { createPortal } from "react-dom";
import type { KubeDeployment, KubeDeploymentPreview, KubeScope } from "../../lib/kube";
import { ipc } from "../../lib/ipc";
import { useDialog } from "../../lib/useDialog";

type Item = { target: string; preview?: KubeDeploymentPreview; error?: string; submitted?: boolean };
export function KubernetesBatch({
  rows,
  scope,
  action,
  clusterName,
  onClose,
}: {
  rows: KubeDeployment[];
  scope: KubeScope;
  action: "restart" | "scale";
  clusterName: string;
  onClose: () => void;
}) {
  const [replicas, setReplicas] = useState("");
  const [items, setItems] = useState<Item[]>([]);
  const [stage, setStage] = useState<"edit" | "preview" | "done">("edit");
  const [busy, setBusy] = useState(false);
  const ref = useDialog(onClose, busy);
  const canScale = /^\d+$/.test(replicas) && Number(replicas) <= 2147483647;
  async function prepare() {
    setBusy(true);
    setItems([]);
    const checked: Item[] = [];
    for (const row of rows) {
      const target = `${row.namespace}/${row.name}`;
      try {
        checked.push({
          target,
          preview: await ipc.kubeDeploymentBatchPrepare(
            { ...scope, namespace: row.namespace || scope.namespace },
            { name: row.name, uid: row.uid },
            action === "scale" ? Number(replicas) : undefined,
          ),
        });
      } catch (reason) {
        checked.push({ target, error: String(reason) });
      }
      setItems([...checked]);
    }
    setStage("preview");
    setBusy(false);
  }
  async function commit() {
    setBusy(true);
    const result: Item[] = [];
    for (const item of items) {
      try {
        await ipc.kubeDeploymentCommit(item.preview!.id);
        result.push({ target: item.target, submitted: true });
      } catch (reason) {
        result.push({ target: item.target, error: String(reason) });
      }
      setItems([...result, ...items.slice(result.length)]);
    }
    setStage("done");
    setBusy(false);
  }
  return createPortal(
    <div className="fixed inset-0 z-50 grid place-items-center bg-black/60 p-3">
      <section
        ref={ref}
        role="dialog"
        aria-modal="true"
        aria-label={action === "scale" ? "批量扩缩容" : "批量滚动重启"}
        tabIndex={-1}
        className="flex max-h-[82vh] w-full max-w-xl flex-col overflow-hidden rounded border border-edge bg-panel"
      >
        <header className="break-words border-b border-edge px-4 py-3 font-semibold">
          {action === "scale" ? "批量扩缩容" : "批量滚动重启"} · {clusterName}
        </header>
        <div className="min-h-0 overflow-auto px-4 py-3 text-xs">
          {action === "scale" && stage === "edit" && (
            <label className="mb-2 flex items-center gap-2">
              目标副本
              <input
                className="w-20 rounded border border-edge bg-raised px-2 py-1"
                type="number"
                min="0"
                max="2147483647"
                value={replicas}
                onChange={(event) => setReplicas(event.target.value)}
                disabled={busy}
              />
            </label>
          )}
          <p className="mb-2 text-weak">选中 {rows.length} 个 Deployment · 逐项预览和提交</p>
          <ul className="divide-y divide-edge">
            {(items.length
              ? items
              : rows.map((row) => ({ target: `${row.namespace}/${row.name}` }) as Item)
            ).map((item) => (
              <li key={item.target} className="space-y-1 py-2">
                <p className="break-all font-mono">{item.target}</p>
                {item.submitted && <p className="text-ok">已提交</p>}
                {item.error && <p className="break-words text-danger">{item.error}</p>}
                {item.preview && (
                  <>
                    <p className="text-ok">服务端预览通过</p>
                    {item.preview.notices.map((notice) => (
                      <p className="text-warn" key={notice}>
                        {notice}
                      </p>
                    ))}
                  </>
                )}
              </li>
            ))}
          </ul>
        </div>
        <footer className="flex flex-wrap justify-end gap-2 border-t border-edge px-4 py-2">
          <button className="toolbar-button" disabled={busy} onClick={onClose}>
            {stage === "done" ? "完成" : "关闭"}
          </button>
          {stage === "edit" && (
            <button
              className="toolbar-button text-accent"
              disabled={busy || (action === "scale" && !canScale)}
              onClick={() => void prepare()}
            >
              {busy ? "预览中…" : "预览全部"}
            </button>
          )}
          {stage === "preview" && (
            <button
              className="toolbar-button text-accent"
              disabled={busy || items.some((item) => item.error)}
              onClick={() => void commit()}
            >
              {busy ? "提交中…" : "确认全部提交"}
            </button>
          )}
        </footer>
      </section>
    </div>,
    document.body,
  );
}
