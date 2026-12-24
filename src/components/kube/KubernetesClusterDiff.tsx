import { useCallback, useMemo, useState } from "react";
import { Bot, Columns2, RefreshCw, TriangleAlert, X } from "lucide-react";
import { ipc } from "../../lib/ipc";
import type { KubeScope } from "../../lib/kube";
import { diffConfigMaps, diffDeployments, type ClusterDiffItem } from "../../lib/kubeClusterDiff";
import { askAi } from "../../lib/agent/askAi";
import { Select } from "../Select";

export interface DiffClusterOption {
  key: string;
  label: string;
  scope: KubeScope;
}

const STATUS_BADGE: Record<ClusterDiffItem["status"], { label: string; cls: string }> = {
  changed: { label: "有漂移", cls: "bg-warn/15 text-warn" },
  onlyLeft: { label: "仅左侧", cls: "bg-accent/15 text-accent" },
  onlyRight: { label: "仅右侧", cls: "bg-danger/15 text-danger" },
  same: { label: "一致", cls: "bg-ok/15 text-ok" },
};

export function KubernetesClusterDiff({
  currentLabel,
  currentScope,
  clusters,
  namespaces,
  onClose,
}: {
  currentLabel: string;
  currentScope: KubeScope;
  clusters: DiffClusterOption[];
  namespaces: string[];
  onClose: () => void;
}) {
  const [leftNs, setLeftNs] = useState(currentScope.namespace || "default");
  const [rightKey, setRightKey] = useState(
    clusters.find((c) => c.scope.context !== currentScope.context)?.key ?? clusters[0]?.key ?? "",
  );
  const [rightNs, setRightNs] = useState(currentScope.namespace || "default");
  const [items, setItems] = useState<ClusterDiffItem[] | null>(null);
  const [onlyDrift, setOnlyDrift] = useState(true);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState("");

  const rightCluster = clusters.find((c) => c.key === rightKey);

  const runDiff = useCallback(async () => {
    const targetScope: KubeScope = {
      ...(rightCluster?.scope ?? currentScope),
      namespace: rightNs.trim(),
    };
    const leftScope: KubeScope = { ...currentScope, namespace: leftNs.trim() };
    setLoading(true);
    setError("");
    try {
      const [lDeps, rDeps, lCms, rCms] = await Promise.all([
        ipc.kubeDeployments(leftScope),
        ipc.kubeDeployments(targetScope),
        ipc.kubeResources(leftScope, "configMaps"),
        ipc.kubeResources(targetScope, "configMaps"),
      ]);
      setItems([...diffDeployments(lDeps.items, rDeps.items), ...diffConfigMaps(lCms.items, rCms.items)]);
    } catch (e) {
      setError(String(e));
    } finally {
      setLoading(false);
    }
  }, [currentScope, rightCluster, leftNs, rightNs]);

  const visible = useMemo(
    () => (items ?? []).filter((i) => (!onlyDrift ? true : i.status !== "same")),
    [items, onlyDrift],
  );
  const driftCount = useMemo(() => (items ?? []).filter((i) => i.status !== "same").length, [items]);

  function handleAskAi() {
    if (!items) return;
    const summary = items
      .filter((i) => i.status !== "same")
      .slice(0, 15)
      .map(
        (i) =>
          `- [${i.kind}] ${i.name} (${STATUS_BADGE[i.status].label}): 左侧=${i.leftSummary} | 右侧=${i.rightSummary} | ${i.drifts.join("；")}`,
      )
      .join("\n");
    askAi({
      kubeScope: { ...currentScope, namespace: leftNs },
      prompt: `对比 Kubernetes 环境漂移：源环境 ${currentLabel} (ns=${leftNs || "all"}) vs 目标环境 ${rightCluster?.label ?? currentLabel} (ns=${rightNs || "all"})。\n发现 ${driftCount} 处配置/版本漂移：\n${summary || "当前无漂移。"}\n请分析关键风险并给出可直接 Dry-Run 验证的同步/修复命令或 Patch 方案。`,
    });
  }

  return (
    <section aria-label="跨集群与跨命名空间差异对比" className="border-b border-edge bg-bg px-5 py-4 text-xs">
      <div className="mb-3 flex flex-wrap items-center justify-between gap-2">
        <div className="flex items-center gap-2">
          <Columns2 size={15} className="text-accent" aria-hidden="true" />
          <h3 className="text-sm font-semibold">跨环境差异对比</h3>
          {items && (
            <span className="rounded bg-panel px-2 py-0.5 text-[11px] text-weak">
              共 {items.length} 项 · {driftCount} 处漂移
            </span>
          )}
        </div>
        <div className="flex items-center gap-1.5">
          {items && driftCount > 0 && (
            <button
              type="button"
              className="inline-flex items-center gap-1.5 rounded-md bg-neutral-100 px-3 py-1.5 font-medium text-bg transition-colors hover:bg-white"
              onClick={handleAskAi}
            >
              <Bot size={13} aria-hidden="true" />
              AI 生成同步与修复方案
            </button>
          )}
          <button type="button" className="toolbar-button" aria-label="关闭跨环境对比" onClick={onClose}>
            <X size={14} aria-hidden="true" />
          </button>
        </div>
      </div>

      <div className="kube-compare-form mb-3 grid items-end gap-3 border-b border-edge pb-3">
        <div className="space-y-1">
          <span className="text-[11px] text-weak">源环境：{currentLabel}</span>
          <input
            aria-label="源命名空间"
            list="kube-diff-ns"
            value={leftNs}
            onChange={(e) => setLeftNs(e.currentTarget.value)}
            placeholder="命名空间（如 staging）"
            className="h-7 w-full rounded border border-edge bg-bg px-2 font-mono text-xs outline-none focus:border-accent"
          />
        </div>
        <div className="space-y-1">
          <div className="flex items-center gap-2">
            <span className="shrink-0 text-[11px] text-weak">目标集群</span>
            <Select
              aria-label="目标集群"
              className="min-w-0 flex-1"
              value={rightKey}
              onValueChange={setRightKey}
              options={clusters.map((c) => ({ value: c.key, label: c.label }))}
            />
          </div>
          <input
            aria-label="目标命名空间"
            list="kube-diff-ns"
            value={rightNs}
            onChange={(e) => setRightNs(e.currentTarget.value)}
            placeholder="命名空间（如 prod）"
            className="h-7 w-full rounded border border-edge bg-bg px-2 font-mono text-xs outline-none focus:border-accent"
          />
        </div>
        <div className="flex items-center gap-2">
          <label className="flex cursor-pointer items-center gap-1 text-[11px] text-weak">
            <input
              type="checkbox"
              checked={onlyDrift}
              onChange={(e) => setOnlyDrift(e.currentTarget.checked)}
            />
            仅看漂移
          </label>
          <button
            type="button"
            className="rounded-md bg-neutral-100 px-3 py-1.5 font-medium text-bg transition-colors hover:bg-white disabled:opacity-40"
            disabled={loading}
            onClick={() => void runDiff()}
          >
            <RefreshCw
              size={12}
              className={`mr-1 inline ${loading ? "animate-spin" : ""}`}
              aria-hidden="true"
            />
            开始对比
          </button>
        </div>
        <datalist id="kube-diff-ns">
          {namespaces.map((ns) => (
            <option key={ns} value={ns} />
          ))}
        </datalist>
      </div>

      {error && (
        <div
          role="alert"
          className="mb-2 flex items-center gap-1.5 rounded border border-danger/30 bg-danger/10 px-3 py-2 text-danger"
        >
          <TriangleAlert size={13} aria-hidden="true" />
          <span>对比失败：{error}</span>
        </div>
      )}

      {items &&
        (visible.length === 0 ? (
          <p className="rounded-md border border-edge bg-panel py-5 text-center text-ok">
            {driftCount === 0
              ? "两个环境的 Deployment 与 ConfigMap 完全一致，无漂移。"
              : "当前筛选条件下无匹配项。"}
          </p>
        ) : (
          <div className="overflow-x-auto border-y border-edge">
            <table className="w-full text-left text-[11px]">
              <thead className="border-b border-edge bg-sidebar text-weak">
                <tr>
                  <th className="px-3 py-1.5">资源</th>
                  <th className="px-3 py-1.5">状态</th>
                  <th className="px-3 py-1.5">源环境</th>
                  <th className="px-3 py-1.5">目标环境</th>
                  <th className="px-3 py-1.5">差异说明</th>
                </tr>
              </thead>
              <tbody className="divide-y divide-edge">
                {visible.map((row) => {
                  const badge = STATUS_BADGE[row.status];
                  return (
                    <tr key={`${row.kind}:${row.name}`} className="hover:bg-raised/40">
                      <td className="px-3 py-2 font-mono font-medium">
                        {row.kind}/{row.name}
                      </td>
                      <td className="px-3 py-2">
                        <span className={`rounded px-1.5 py-0.5 text-[10px] font-medium ${badge.cls}`}>
                          {badge.label}
                        </span>
                      </td>
                      <td className="px-3 py-2 font-mono text-weak">{row.leftSummary}</td>
                      <td className="px-3 py-2 font-mono text-weak">{row.rightSummary}</td>
                      <td className="px-3 py-2 text-neutral-100">{row.drifts.join("；") || "—"}</td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          </div>
        ))}
    </section>
  );
}
