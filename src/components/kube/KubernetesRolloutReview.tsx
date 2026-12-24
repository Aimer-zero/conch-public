import { useState } from "react";
import { createPortal } from "react-dom";
import { ipc } from "../../lib/ipc";
import { useDialog } from "../../lib/useDialog";
import type { KubePodRef, KubeRolloutExpectation, KubeRolloutStatus, KubeScope } from "../../lib/kube";
import type { RolloutReviewReference } from "../../lib/kubeWorkspace";
import { KubernetesReviewLink } from "./KubernetesReviewLink";
import { Select } from "../Select";
import { rolloutObservationLabel, rolloutRetryState } from "./useRolloutRetry";

export function RolloutReviewShare({
  scope,
  target,
  expected,
  unavailable,
}: {
  scope: KubeScope;
  target: KubePodRef;
  expected: KubeRolloutExpectation;
  unavailable: boolean;
}) {
  const { generation, current } = expected;
  if (!scope.connectionId || !Number.isSafeInteger(generation) || !generation || generation < 1 || !current)
    return null;
  return (
    <KubernetesReviewLink
      kind="rollout-review"
      label="发布复查链接"
      disabled={unavailable}
      key={JSON.stringify([scope, target.uid, generation, current])}
      reference={async (): Promise<RolloutReviewReference> => ({
        version: 1,
        clusterUid: await ipc.kubeClusterUid({ ...scope, namespace: "" }),
        namespace: scope.namespace,
        name: target.name,
        uid: target.uid,
        generation,
        revision: current,
      })}
    />
  );
}

export function KubernetesRolloutReview({
  reference,
  connections,
  onClose,
}: {
  reference: RolloutReviewReference;
  connections: { key: string; label: string; scope: KubeScope }[];
  onClose: () => void;
}) {
  const [selected, setSelected] = useState("");
  const [busy, setBusy] = useState(false);
  const [result, setResult] = useState<{ key: string; live?: KubeRolloutStatus; error?: string }>();
  const dialog = useDialog(onClose, busy);
  const connection =
    connections.find((item) => item.key === selected) ??
    (!selected && connections.length === 1 ? connections[0] : undefined);
  const { name, uid, namespace, generation, revision, clusterUid } = reference;
  const reviewed = result?.key === connection?.key ? result : undefined;
  const live = reviewed?.live;
  const state = live && rolloutRetryState({ generation, current: revision }, live);
  async function verify() {
    if (!connection || busy) return;
    const { key, scope } = connection;
    setResult(undefined);
    setBusy(true);
    try {
      const live = await ipc.kubeRolloutReview({ ...scope, namespace }, { name, uid }, clusterUid);
      setResult({ key, live });
    } catch (reason) {
      setResult({ key, error: String(reason) });
    } finally {
      setBusy(false);
    }
  }
  return createPortal(
    <div className="fixed inset-0 z-50 grid place-items-center bg-black/60 p-3">
      <div
        ref={dialog}
        role="dialog"
        aria-modal="true"
        aria-label="发布恢复复查"
        tabIndex={-1}
        className="flex max-h-[90vh] w-full max-w-xl flex-col overflow-hidden rounded-xl border border-edge bg-panel text-xs shadow-xl"
      >
        <header className="border-b border-edge px-4 py-3">
          <h2 className="text-sm font-semibold">发布恢复复查</h2>
        </header>
        <div className="min-h-0 space-y-3 overflow-auto px-4 py-3">
          <p className="break-all font-medium">
            {namespace} / {name}
          </p>
          <p className="break-all font-mono text-weak">
            目标世代 {generation} · 目标版本 {revision}
          </p>
          <Select
            aria-label="发布复查集群"
            searchLabel="搜索本机集群"
            className="max-w-full"
            disabled={busy}
            options={[
              { value: "", label: "选择本机集群" },
              ...connections.map(({ key, label }) => ({ value: key, label })),
            ]}
            value={connection?.key ?? ""}
            onValueChange={(key) => {
              setSelected(key);
              setResult(undefined);
            }}
          />
          {!connections.length && <p className="text-weak">请先在 Kubernetes 工作台连接原集群。</p>}
          {busy && (
            <p role="status" className="text-weak">
              正在核对集群与 Rollout…
            </p>
          )}
          {reviewed?.error && (
            <p role="alert" className="whitespace-pre-wrap break-words text-warn">
              {reviewed.error}
            </p>
          )}
          {live && state && (
            <div role="status" className="space-y-1 border-t border-edge pt-2">
              <p className={state === "healthy" ? "text-ok" : "text-warn"}>
                {state === "healthy"
                  ? "目标版本已稳定"
                  : state === "aborted"
                    ? "目标发布已中止"
                    : rolloutObservationLabel(state, false)}
              </p>
              <p className="break-all font-mono text-weak">
                当前世代 {live.generation ?? "—"} · 当前版本 {live.current || "—"} · 稳定版本{" "}
                {live.stable || "—"}
              </p>
              {live.readyReplicas !== undefined && <p className="text-weak">就绪 Pod {live.readyReplicas}</p>}
            </div>
          )}
        </div>
        <footer className="flex justify-end gap-2 border-t border-edge bg-sidebar px-4 py-2">
          <button type="button" className="toolbar-button" disabled={busy} onClick={onClose}>
            关闭
          </button>
          <button
            type="button"
            className="toolbar-button bg-accent/15 text-accent"
            disabled={!connection || busy}
            onClick={() => void verify()}
          >
            核对恢复
          </button>
        </footer>
      </div>
    </div>,
    document.body,
  );
}
