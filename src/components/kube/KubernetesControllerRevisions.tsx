import { useEffect, useState } from "react";
import { RotateCcw } from "lucide-react";
import { ipc } from "../../lib/ipc";
import type {
  KubeControllerRevisionInfo,
  KubeDeploymentPreview,
  KubePodRef,
  KubeScope,
} from "../../lib/kube";

export function KubernetesControllerRevisions({
  scope,
  kind,
  target,
  disabled,
  onChanged,
}: {
  scope: KubeScope;
  kind: "statefulSets" | "daemonSets";
  target: KubePodRef;
  disabled?: boolean;
  onChanged?: () => void;
}) {
  const [revisions, setRevisions] = useState<KubeControllerRevisionInfo[]>();
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState("");
  const [preview, setPreview] = useState<{ revision: number; data: KubeDeploymentPreview }>();
  const [busy, setBusy] = useState(false);
  const [notice, setNotice] = useState("");

  useEffect(() => {
    let active = true;
    setLoading(true);
    setError("");
    setPreview(undefined);
    setNotice("");
    void ipc
      .kubeControllerRevisions(scope, kind, target)
      .then(
        (rows) => {
          if (active) setRevisions(rows);
        },
        (reason) => {
          if (active) setError(String(reason));
        },
      )
      .finally(() => {
        if (active) setLoading(false);
      });
    return () => {
      active = false;
    };
  }, [scope.context, scope.namespace, scope.profile, scope.connectionId, kind, target.name, target.uid]);

  async function prepareRollback(revision: number) {
    setBusy(true);
    setError("");
    setNotice("");
    try {
      const doc = await ipc.kubeObjectDocument(scope, kind, target, true);
      const data = await ipc.kubeObjectPrepare(scope, kind, target, doc.version, {
        kind: "rollback",
        revision,
      });
      setPreview({ revision, data });
    } catch (reason) {
      setError(String(reason));
    } finally {
      setBusy(false);
    }
  }

  async function confirmRollback() {
    if (!preview) return;
    setBusy(true);
    setError("");
    try {
      const result = await ipc.kubeObjectCommit(preview.data.id);
      setNotice(result.message || `已回滚至修订 #${preview.revision}。`);
      setPreview(undefined);
      onChanged?.();
    } catch (reason) {
      setError(String(reason));
    } finally {
      setBusy(false);
    }
  }

  const latestRevision = revisions?.[0]?.revision;

  return (
    <section aria-label="历史修订与回滚" className="mt-3 border-t border-edge pt-3 text-xs">
      <h4 className="font-medium">历史修订（ControllerRevisions）</h4>
      {loading && (
        <p role="status" className="mt-2 text-weak">
          正在读取修订历史…
        </p>
      )}
      {error && (
        <p role="alert" className="mt-2 break-words text-danger">
          {error}
        </p>
      )}
      {notice && (
        <p role="status" className="mt-2 text-ok">
          {notice}
        </p>
      )}
      {revisions && !revisions.length && <p className="mt-2 text-weak">暂无可回滚的历史修订记录。</p>}
      {revisions && revisions.length > 0 && (
        <ul className="mt-2 divide-y divide-edge rounded border border-edge">
          {revisions.map((rev) => (
            <li key={rev.name} className="flex flex-wrap items-center justify-between gap-2 px-2.5 py-2">
              <div className="min-w-0">
                <div className="flex items-center gap-2">
                  <span className="font-mono font-medium">#{rev.revision}</span>
                  <span className="truncate font-mono text-weak">{rev.name}</span>
                  {rev.revision === latestRevision && (
                    <span className="rounded bg-ok/15 px-1.5 py-0.5 text-[10px] text-ok">当前</span>
                  )}
                </div>
                {rev.images.length > 0 && (
                  <p className="mt-0.5 truncate font-mono text-[11px] text-weak">
                    {rev.images.map(([c, img]) => `${c}=${img}`).join(" · ")}
                  </p>
                )}
              </div>
              {rev.revision !== latestRevision && (
                <button
                  type="button"
                  className="toolbar-button shrink-0 px-2 py-1 text-[11px]"
                  disabled={disabled || busy}
                  onClick={() => void prepareRollback(rev.revision)}
                >
                  <RotateCcw size={12} aria-hidden="true" />
                  回滚到 #{rev.revision}
                </button>
              )}
            </li>
          ))}
        </ul>
      )}
      {preview && (
        <div className="mt-3 space-y-2 rounded border border-accent/40 bg-panel p-2.5">
          <p className="font-medium text-accent">服务端试运行通过：准备回滚至修订 #{preview.revision}</p>
          {preview.data.notices?.map((item, idx) => (
            <p key={idx} className="text-weak">
              {item}
            </p>
          ))}
          <div className="flex items-center gap-2">
            <button
              type="button"
              className="toolbar-button text-accent"
              disabled={busy}
              onClick={() => void confirmRollback()}
            >
              {busy ? "正在提交…" : `确认回滚到 #${preview.revision}`}
            </button>
            <button
              type="button"
              className="toolbar-button"
              disabled={busy}
              onClick={() => setPreview(undefined)}
            >
              取消
            </button>
          </div>
        </div>
      )}
    </section>
  );
}
