import { useId, useState } from "react";
import { createPortal } from "react-dom";
import { ipc } from "../../lib/ipc";
import type { KubePodBatchAction, KubePodLink, KubeScope } from "../../lib/kube";
import { useDialog } from "../../lib/useDialog";
import { KubePdbImpactPanel } from "./KubePdbImpactPanel";

export function KubernetesPodBatch({
  action,
  scope,
  rows,
  clusterName,
  unavailable,
  onClose,
  onDone,
}: {
  action: KubePodBatchAction;
  scope: KubeScope;
  rows: KubePodLink[];
  clusterName: string;
  unavailable: boolean;
  onClose: () => void;
  onDone: () => void;
}) {
  const [preview, setPreview] = useState<Awaited<ReturnType<typeof ipc.kubePodBatchPrepare>>>();
  const [results, setResults] = useState<Awaited<ReturnType<typeof ipc.kubePodBatchCommit>>>();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const id = useId();
  const close = () => {
    if (!busy) (results ? onDone : onClose)();
  };
  const ref = useDialog(close, busy);
  const ready = preview?.items.filter((row) => "Ok" in row.result).length ?? 0;
  const accepted = results?.filter((row) => "Ok" in row.result).length ?? 0;
  const title = action === "evict" ? "批量驱逐 Pod" : "批量删除 Pod";

  async function submit() {
    if (busy || unavailable) return;
    setBusy(true);
    setError("");
    try {
      if (preview?.id) setResults(await ipc.kubePodBatchCommit(preview.id));
      else setPreview(await ipc.kubePodBatchPrepare(scope, rows, action));
    } catch (reason) {
      setError(String(reason));
      if (preview?.id) setPreview(undefined);
    } finally {
      setBusy(false);
    }
  }

  return createPortal(
    <div className="fixed inset-0 z-50 grid place-items-center bg-black/60 p-3">
      <div
        ref={ref}
        role="dialog"
        aria-modal="true"
        aria-labelledby={id}
        tabIndex={-1}
        className="flex max-h-[90vh] w-full max-w-xl flex-col overflow-hidden rounded-xl border border-edge bg-panel text-xs shadow-xl"
      >
        <header className="shrink-0 border-b border-edge px-4 py-3">
          <h2 id={id} className="text-sm font-semibold">
            {title}
          </h2>
          <p className="mt-1 break-all text-weak">
            {clusterName} · {rows.length} 个 Pod
          </p>
        </header>
        <div className="min-h-0 overflow-auto p-4">
          <p className={action === "delete" ? "mb-3 text-warn" : "mb-3 text-weak"}>
            {action === "evict"
              ? "Kubernetes 会在每次驱逐时检查 PodDisruptionBudget，预算用尽时剩余驱逐可能被拒绝。"
              : "直接删除会绕过 PodDisruptionBudget。"}
          </p>
          {unavailable && (
            <p role="alert" className="mb-2 text-warn">
              集群或视图已失效，请重新选择 Pod。
            </p>
          )}
          {busy && (
            <p role="status" className="mb-2 text-weak">
              {preview?.id ? "正在提交…" : "正在逐项预览…"}
            </p>
          )}
          {error && (
            <p role="alert" className="mb-2 whitespace-pre-wrap break-words text-danger">
              {error}
            </p>
          )}
          {results && (
            <p role="status" className="mb-3 text-weak">
              API 已接受 {accepted} 项，提交失败 {results.length - accepted} 项，预览未通过{" "}
              {rows.length - results.length} 项。
            </p>
          )}
          <ul className="divide-y divide-edge border-y border-edge">
            {rows.map((row) => {
              const check = preview?.items.find((item) => item.uid === row.uid)?.result;
              const result = results?.find((item) => item.uid === row.uid)?.result;
              return (
                <li key={row.uid} className="space-y-1 py-2" aria-label={`${row.namespace}/${row.name}`}>
                  <p className="break-all font-mono">
                    {row.namespace}/{row.name}
                  </p>
                  {result && "Ok" in result && <p className="text-ok">{result.Ok.message}</p>}
                  {result && "Err" in result && (
                    <p className="whitespace-pre-wrap break-words text-danger">提交失败 · {result.Err}</p>
                  )}
                  {check && "Err" in check && (
                    <p className="whitespace-pre-wrap break-words text-danger">预览未通过 · {check.Err}</p>
                  )}
                  {!results && check && "Ok" in check && (
                    <>
                      <p className="text-ok">服务端预览通过</p>
                      {check.Ok.notices.map((notice) => (
                        <p key={notice} className="break-words text-weak">
                          {notice}
                        </p>
                      ))}
                      {check.Ok.pdbImpacts && check.Ok.pdbImpacts.length > 0 && (
                        <KubePdbImpactPanel impacts={check.Ok.pdbImpacts} compact />
                      )}
                    </>
                  )}
                </li>
              );
            })}
          </ul>
        </div>
        <footer className="flex shrink-0 flex-wrap items-center justify-end gap-2 border-t border-edge bg-sidebar px-4 py-2">
          {results ? (
            <button type="button" className="toolbar-button" onClick={onDone}>
              完成并刷新
            </button>
          ) : (
            <>
              {preview && (
                <span className="mr-auto text-weak">
                  {ready} / {rows.length} 项可提交
                </span>
              )}
              <button type="button" className="toolbar-button" disabled={busy} onClick={close}>
                取消
              </button>
              <button
                type="button"
                className={`toolbar-button ${preview?.id ? "bg-danger/15 text-danger" : "bg-accent/15 text-accent"}`}
                disabled={busy || unavailable}
                onClick={() => void submit()}
              >
                {preview?.id ? `确认提交 ${ready} 项` : preview ? "重新预览" : "预览变更"}
              </button>
            </>
          )}
        </footer>
      </div>
    </div>,
    document.body,
  );
}
