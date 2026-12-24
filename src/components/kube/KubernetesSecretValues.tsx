import { useState } from "react";
import { Check, Copy, Eye, EyeOff } from "lucide-react";
import { ipc } from "../../lib/ipc";
import type { KubePodRef, KubeScope, KubeSecretValues } from "../../lib/kube";

export function KubernetesSecretValues({ scope, target }: { scope: KubeScope; target: KubePodRef }) {
  const [result, setResult] = useState<KubeSecretValues>();
  const [revealed, setRevealed] = useState<Record<string, boolean>>({});
  const [copied, setCopied] = useState("");
  const [pending, setPending] = useState(false);
  const [error, setError] = useState("");

  async function read() {
    setPending(true);
    setError("");
    try {
      setResult(await ipc.kubeSecretValues(scope, target));
      setRevealed({});
    } catch (reason) {
      setError(String(reason));
    } finally {
      setPending(false);
    }
  }

  function collapse() {
    setResult(undefined);
    setRevealed({});
    setCopied("");
  }

  const textEntries = result?.entries.filter((entry) => !entry.binary) ?? [];
  const allRevealed = textEntries.length > 0 && textEntries.every((entry) => revealed[entry.key]);

  function toggleAll() {
    if (!result) return;
    if (allRevealed) {
      setRevealed({});
      return;
    }
    const next: Record<string, boolean> = {};
    for (const entry of textEntries) next[entry.key] = true;
    setRevealed(next);
  }

  async function copy(key: string, value: string) {
    try {
      await navigator.clipboard.writeText(value);
      setCopied(key);
      window.setTimeout(() => setCopied((current) => (current === key ? "" : current)), 1500);
    } catch {
      setError(`无法复制键 ${key} 到剪贴板。`);
    }
  }

  return (
    <div className="mt-3 border-t border-edge pt-2">
      <div className="flex flex-wrap items-center gap-2">
        <button
          type="button"
          className="toolbar-button"
          disabled={pending}
          onClick={() => (result ? collapse() : void read())}
        >
          {pending ? "正在读取…" : result ? "收起键值" : "查看 Secret 键值"}
        </button>
        {result && textEntries.length > 0 && (
          <button type="button" className="toolbar-button" onClick={toggleAll}>
            {allRevealed ? "全部隐藏" : "全部显示"}
          </button>
        )}
      </div>
      {error && (
        <p role="alert" className="mt-2 break-words text-danger">
          {error}
        </p>
      )}
      {result?.limited && (
        <p role="status" className="mt-2 text-warn">
          Secret 内容超过预览上限，已截断。
        </p>
      )}
      {result && !result.entries.length && <p className="mt-2 text-weak">没有数据键。</p>}
      {result?.entries.map((entry) => {
        const open = !!revealed[entry.key];
        return (
          <div key={entry.key} className="mt-2 rounded border border-edge">
            <div className="flex flex-wrap items-center justify-between gap-2 border-b border-edge bg-sidebar px-2 py-1.5">
              <div className="flex min-w-0 items-center gap-2">
                <h4 className="break-all font-mono">{entry.key}</h4>
                <span className="shrink-0 font-mono text-[11px] text-weak tabular-nums">{entry.bytes} B</span>
              </div>
              {!entry.binary && (
                <div className="flex shrink-0 items-center gap-1">
                  <button
                    type="button"
                    className="toolbar-button px-1.5 py-0.5 text-[11px]"
                    aria-label={`${open ? "隐藏" : "显示"} ${entry.key}`}
                    onClick={() => setRevealed((state) => ({ ...state, [entry.key]: !open }))}
                  >
                    {open ? <EyeOff size={12} aria-hidden="true" /> : <Eye size={12} aria-hidden="true" />}
                    <span>{open ? "隐藏" : "显示"}</span>
                  </button>
                  <button
                    type="button"
                    className="toolbar-button px-1.5 py-0.5 text-[11px]"
                    aria-label={`复制 ${entry.key}`}
                    onClick={() => void copy(entry.key, entry.value)}
                  >
                    {copied === entry.key ? (
                      <Check size={12} aria-hidden="true" />
                    ) : (
                      <Copy size={12} aria-hidden="true" />
                    )}
                    <span>{copied === entry.key ? "已复制" : "复制"}</span>
                  </button>
                </div>
              )}
            </div>
            {entry.binary ? (
              <p className="px-2 py-1.5 text-weak">二进制数据（{entry.bytes} 字节），不直接预览明文。</p>
            ) : open ? (
              <pre className="max-h-48 overflow-auto whitespace-pre-wrap break-words px-2 py-1.5 font-mono select-text">
                {entry.value || "（空值）"}
              </pre>
            ) : (
              <p className="px-2 py-1.5 font-mono text-weak">••••••••</p>
            )}
          </div>
        );
      })}
    </div>
  );
}
