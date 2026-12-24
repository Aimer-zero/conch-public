import { useState } from "react";
import { ipc } from "../../lib/ipc";
import type { KubeConfigValues, KubePodRef, KubeScope } from "../../lib/kube";

export function KubernetesConfigValues({ scope, target }: { scope: KubeScope; target: KubePodRef }) {
  const [result, setResult] = useState<KubeConfigValues>();
  const [pending, setPending] = useState(false);
  const [error, setError] = useState("");

  async function read() {
    setPending(true);
    setError("");
    try {
      setResult(await ipc.kubeConfigValues(scope, target));
    } catch (reason) {
      setError(String(reason));
    } finally {
      setPending(false);
    }
  }

  return (
    <div className="mt-3 border-t border-edge pt-2">
      <button
        type="button"
        className="toolbar-button"
        disabled={pending}
        onClick={() => (result ? setResult(undefined) : void read())}
      >
        {pending ? "正在读取…" : result ? "收起配置值" : "查看配置值"}
      </button>
      {error && (
        <p role="alert" className="mt-2 break-words text-danger">
          {error}
        </p>
      )}
      {result?.limited && (
        <p role="status" className="mt-2 text-warn">
          配置内容超过预览上限，已截断。
        </p>
      )}
      {result && !result.entries.length && <p className="mt-2 text-weak">没有文本配置值。</p>}
      {result?.entries.map(([key, value]) => (
        <div key={key} className="mt-2 rounded border border-edge">
          <h4 className="break-all border-b border-edge bg-sidebar px-2 py-1.5 font-mono">{key}</h4>
          <pre className="max-h-48 overflow-auto whitespace-pre-wrap break-words px-2 py-1.5 select-text">
            {value || "（空值）"}
          </pre>
        </div>
      ))}
    </div>
  );
}
