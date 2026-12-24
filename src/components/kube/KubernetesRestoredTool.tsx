import { useState } from "react";
import { Plug, ScrollText } from "lucide-react";
import type { KubeSavedToolSource } from "../../lib/kubeWorkspace";

export function KubernetesRestoredTool({
  source,
  waitingForSources,
  onResume,
}: {
  source: KubeSavedToolSource;
  waitingForSources: boolean;
  onResume: () => Promise<void>;
}) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const log = "log" in source ? source.log : undefined;
  const target = "log" in source ? source.log.target : source.target;
  const label =
    "log" in source
      ? "恢复日志"
      : source.tool === "nodeShell"
        ? "重新检查节点 Shell"
        : `重新连接 ${source.tool === "attach" ? "Attach" : "Shell"}`;
  return (
    <section
      aria-label="待恢复工具"
      aria-busy={waitingForSources || busy}
      className="flex h-full min-h-0 flex-col overflow-auto bg-panel text-xs"
    >
      <header className="flex items-center gap-2 border-b border-edge bg-sidebar px-3 py-2">
        {log ? <ScrollText size={15} aria-hidden="true" /> : <Plug size={15} aria-hidden="true" />}
        <strong className="break-all">{target.name}</strong>
        <span className="ml-auto shrink-0 text-weak">
          {waitingForSources ? "已恢复标签 · 等待来源" : "已恢复标签 · 未连接"}
        </span>
      </header>
      <div className="space-y-3 p-3">
        <p className="break-words text-weak">
          {source.clusterName} / {source.scope.namespace || "集群范围"}
        </p>
        <p>
          {log ? "查询条件已保留，恢复后重新读取日志。" : "应用退出时原终端已结束。重新连接会创建新会话。"}
        </p>
        {!!(log?.view?.container || ("container" in source && source.container)) && (
          <p>容器：{log?.view?.container || ("container" in source && source.container)}</p>
        )}
        {log?.view?.query && <p className="break-all">筛选：{log.view.query}</p>}
        {waitingForSources && (
          <p role="status" className="text-weak">
            正在读取集群来源，完成后可恢复连接。
          </p>
        )}
        {error && (
          <p role="alert" className="break-words text-danger">
            {error}
          </p>
        )}
        <button
          className="toolbar-button border border-edge"
          disabled={busy || waitingForSources}
          onClick={() => {
            setBusy(true);
            setError("");
            void onResume()
              .catch((reason) => setError(String(reason)))
              .finally(() => setBusy(false));
          }}
        >
          {busy ? "正在核对来源…" : label}
        </button>
      </div>
    </section>
  );
}
