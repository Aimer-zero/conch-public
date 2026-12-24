import { useEffect, useId, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { ipc } from "../../lib/ipc";
import type {
  KubeArgoBatchAction,
  KubeBatchEntry,
  KubeObjectResult,
  KubeResourceRow,
  KubeScope,
} from "../../lib/kube";
import { useDialog } from "../../lib/useDialog";

export const argoBatchActions: { action: KubeArgoBatchAction; label: string }[] = [
  { action: "sync", label: "批量同步" },
  { action: "refresh", label: "批量刷新" },
  { action: "hardRefresh", label: "批量清除缓存并刷新" },
];

export function KubernetesArgoBatch({
  action,
  scope,
  rows,
  clusterName,
  unavailable,
  onClose,
  onDone,
}: {
  action: KubeArgoBatchAction;
  scope: KubeScope;
  rows: KubeResourceRow[];
  clusterName: string;
  unavailable: boolean;
  onClose: () => void;
  onDone: () => void;
}) {
  const [prune, setPrune] = useState<string[]>([]);
  const [preview, setPreview] = useState<Awaited<ReturnType<typeof ipc.kubeArgoBatchPrepare>>>();
  const [results, setResults] = useState<KubeBatchEntry<KubeObjectResult>[]>();
  const [status, setStatus] = useState<
    Record<string, { label: string; warning?: boolean; message?: string }>
  >({});
  const [pending, setPending] = useState("");
  const [error, setError] = useState("");
  const titleId = useId();
  const close = () => {
    if (!pending) (results ? onDone : onClose)();
  };
  const ref = useDialog(close, !!pending);
  const totalReady = preview?.items.filter((item) => "Ok" in item.result).length ?? 0;
  const destructive = preview?.items.some((item) => "Ok" in item.result && prune.includes(item.uid));
  const scopeContext = scope.context;
  const scopeProfile = scope.profile ?? "";
  const scopeConnectionId = scope.connectionId ?? "";
  const scopeRef = useRef<KubeScope>(scope);
  scopeRef.current = scope;
  const requestSeqRef = useRef(0);

  useEffect(() => {
    if (!results || unavailable) return;
    const seq = ++requestSeqRef.current;
    let stopped = false;
    let timer: ReturnType<typeof setTimeout>;
    const deadline = Date.now() + 45000;
    const requests = results.flatMap((item) =>
      "Ok" in item.result && item.result.Ok.argoRequest
        ? [{ item, request: item.result.Ok.argoRequest }]
        : [],
    );
    async function poll() {
      await Promise.all(
        requests.splice(0).map(async ({ item, request }) => {
          let next: (typeof status)[string];
          try {
            const { argo } = await ipc.kubeObjectDocument(
              { ...scopeRef.current, namespace: item.namespace },
              "argoApplications",
              { name: item.name, uid: item.uid },
              true,
            );
            if (argo?.request === request && ["Succeeded", "Failed", "Error"].includes(argo.phase)) {
              next = {
                label: argo.phase === "Succeeded" ? "控制器执行完成" : "控制器执行失败",
                warning: argo.phase !== "Succeeded",
                message: argo.message,
              };
            } else if (argo?.queued && argo.queued !== request) {
              next = { label: "控制器已收到其他请求", warning: true };
            } else if (Date.now() >= deadline) {
              next = { label: "等待超时，可在应用详情查看", warning: true };
            } else {
              requests.push({ item, request });
              next = { label: argo?.request === request && argo.phase ? argo.phase : "等待控制器处理" };
            }
          } catch (reason) {
            next = { label: "读取控制器状态失败", warning: true, message: String(reason) };
          }
          if (!stopped && seq === requestSeqRef.current)
            setStatus((previous) => ({ ...previous, [item.uid]: next }));
        }),
      );
      if (!stopped && seq === requestSeqRef.current && requests.length) timer = setTimeout(poll, 1000);
    }
    if (requests.length) void poll();
    return () => {
      stopped = true;
      clearTimeout(timer);
    };
  }, [results, scopeContext, scopeProfile, scopeConnectionId, unavailable]);

  async function submit() {
    if (pending || unavailable) return;
    setError("");
    setPending(preview ? "提交应用操作" : "预览应用操作");
    try {
      if (preview?.id) setResults(await ipc.kubeArgoBatchCommit(preview.id));
      else
        setPreview(
          await ipc.kubeArgoBatchPrepare(
            scope,
            rows.map((row) => ({
              name: row.name,
              uid: row.uid,
              namespace: row.namespace,
              version: row.resourceVersion ?? "",
              prune: prune.includes(row.uid),
            })),
            action,
          ),
        );
    } catch (reason) {
      setError(String(reason));
      if (preview) setPreview(undefined);
    } finally {
      setPending("");
    }
  }

  return createPortal(
    <div className="fixed inset-0 z-50 grid place-items-center bg-black/60 p-3">
      <div
        ref={ref}
        role="dialog"
        aria-modal="true"
        aria-labelledby={titleId}
        tabIndex={-1}
        className="flex max-h-[90vh] w-full max-w-4xl flex-col overflow-hidden rounded-xl border border-edge bg-panel text-xs shadow-xl"
      >
        <header className="border-b border-edge px-4 py-3">
          <h2 id={titleId} className="text-sm font-semibold">
            {argoBatchActions.find((item) => item.action === action)?.label} Argo CD 应用
          </h2>
          <p className="mt-1 break-all text-weak">
            {clusterName} · {rows.length} 个应用
          </p>
        </header>
        <div className="min-h-0 overflow-auto p-4">
          {pending && (
            <p role="status" className="mb-3 text-weak">
              正在{pending}…
            </p>
          )}
          {unavailable && (
            <p role="alert" className="mb-3 text-warn">
              集群或视图已切换，请重新选择应用。
            </p>
          )}
          {error && (
            <p role="alert" className="mb-3 whitespace-pre-wrap break-words text-danger">
              {error}
            </p>
          )}
          {action === "sync" && !preview && (
            <p className="mb-3 text-weak">每个应用默认正常同步。勾选 Prune 的应用只清理清单中的资源。</p>
          )}
          <ul className="divide-y divide-edge border-y border-edge">
            {rows.map((row) => {
              const check = preview?.items.find((item) => item.uid === row.uid)?.result;
              const result = results?.find((item) => item.uid === row.uid)?.result;
              const problem =
                result && "Err" in result ? result.Err : check && "Err" in check ? check.Err : "";
              const observed = status[row.uid];
              return (
                <li key={row.uid} className="py-3" aria-label={`${row.namespace}/${row.name}`}>
                  <div className="flex flex-wrap items-center justify-between gap-x-3 gap-y-1">
                    <p className="break-all font-semibold">
                      {row.name} <span className="ml-1 font-normal text-weak">{row.namespace}</span>
                    </p>
                    {action === "sync" && !preview && (
                      <label className="ml-auto inline-flex items-center gap-2">
                        <input
                          type="checkbox"
                          aria-label={`仅清理 ${row.name}`}
                          checked={prune.includes(row.uid)}
                          disabled={!!pending || unavailable}
                          onChange={(event) =>
                            setPrune(
                              event.target.checked
                                ? [...prune, row.uid]
                                : prune.filter((uid) => uid !== row.uid),
                            )
                          }
                        />
                        仅清理（Prune）
                      </label>
                    )}
                    {preview && prune.includes(row.uid) && <span className="text-warn">Prune</span>}
                  </div>
                  {problem && (
                    <p className="mt-1 whitespace-pre-wrap break-words text-danger">
                      {result ? "提交失败" : "未进入提交清单"} · {problem}
                    </p>
                  )}
                  {result && "Ok" in result && (
                    <div className="mt-1" role="status">
                      <p className="text-ok">{result.Ok.message}</p>
                      {observed && (
                        <p className={observed.warning ? "text-warn" : "text-weak"}>{observed.label}</p>
                      )}
                      {observed?.message && (
                        <p className="whitespace-pre-wrap break-words text-weak">{observed.message}</p>
                      )}
                    </div>
                  )}
                  {!results && check && "Ok" in check && (
                    <details className="mt-2" open={prune.includes(row.uid) || undefined}>
                      <summary className="cursor-pointer text-accent">
                        {prune.includes(row.uid)
                          ? "待清理资源"
                          : action === "sync"
                            ? "查看同步差异"
                            : "查看刷新预览"}
                      </summary>
                      {check.Ok.notices.map((notice) => (
                        <p className="mt-1 text-weak" key={notice}>
                          {notice}
                        </p>
                      ))}
                      <pre
                        tabIndex={0}
                        className="mt-2 max-h-52 overflow-auto whitespace-pre-wrap break-words rounded border border-edge bg-bg p-2 font-mono"
                      >
                        {check.Ok.after}
                      </pre>
                    </details>
                  )}
                </li>
              );
            })}
          </ul>
        </div>
        <footer className="flex flex-wrap items-center justify-end gap-2 border-t border-edge bg-sidebar px-4 py-2">
          {results ? (
            <button className="toolbar-button" onClick={onDone}>
              完成并刷新
            </button>
          ) : (
            <>
              {preview && (
                <span className="mr-auto text-weak">
                  {totalReady} / {rows.length} 项可提交
                </span>
              )}
              <button className="toolbar-button" disabled={!!pending} onClick={close}>
                取消
              </button>
              {preview && (
                <button
                  className="toolbar-button"
                  disabled={!!pending}
                  onClick={() => {
                    setPreview(undefined);
                    setError("");
                  }}
                >
                  返回
                </button>
              )}
              <button
                className={`toolbar-button ${destructive ? "bg-danger/15 text-danger" : "bg-accent/15 text-accent"}`}
                disabled={!!pending || unavailable || (!!preview && !preview.id)}
                onClick={() => void submit()}
              >
                {preview ? `确认提交 ${totalReady} 项` : "预览变更"}
              </button>
            </>
          )}
        </footer>
      </div>
    </div>,
    document.body,
  );
}
