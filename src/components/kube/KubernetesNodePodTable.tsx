import { useEffect, useState, type ReactNode } from "react";
import { RefreshCw } from "lucide-react";
import {
  freshPodUsage,
  podStats,
  type KubePod,
  type KubePodLink,
  type KubePodUsage,
  type KubeScope,
} from "../../lib/kube";
import { ipc } from "../../lib/ipc";
import { KubernetesDataTable } from "./KubernetesDataTable";
import { podPhase } from "./KubernetesPodDetails";

export function KubernetesNodePodTable({
  scope,
  pods,
  live,
  onPod,
  renderPodAction,
}: {
  scope: KubeScope;
  pods: KubePod[];
  live: boolean;
  onPod: (pod: KubePodLink) => void;
  renderPodAction?: (pod: KubePodLink) => ReactNode;
}) {
  const { context, profile, connectionId, namespace } = scope;
  const key = JSON.stringify([context, profile, connectionId, namespace]);
  const [usage, setUsage] = useState<{ key: string; items: Map<string, KubePodUsage>; error?: string }>();
  const [revision, setRevision] = useState(0);
  const [pending, setPending] = useState(true);
  const hasPods = pods.length > 0;
  useEffect(() => {
    if (!hasPods) {
      setUsage({ key, items: new Map() });
      setPending(false);
      return;
    }
    let active = true;
    let timer: ReturnType<typeof setTimeout>;
    async function read() {
      setPending(true);
      try {
        const items = await ipc.kubePodUsage({ context, profile, connectionId, namespace });
        if (active)
          setUsage({ key, items: new Map(items.map((item) => [`${item.namespace}/${item.name}`, item])) });
      } catch (reason) {
        if (active) setUsage({ key, items: new Map(), error: String(reason) });
      } finally {
        if (active) {
          setPending(false);
          if (live) timer = setTimeout(poll, 30_000);
        }
      }
    }
    function poll() {
      if (document.hidden) timer = setTimeout(poll, 30_000);
      else void read();
    }
    void read();
    return () => {
      active = false;
      clearTimeout(timer);
    };
  }, [context, profile, connectionId, namespace, key, revision, live, hasPods]);
  const data = usage?.key === key ? usage : undefined;
  const sample = (pod: KubePod) => freshPodUsage(pod, data?.items.get(`${pod.namespace}/${pod.name}`));
  const reported = pods.filter((pod) => !!sample(pod)).length;
  return (
    <>
      <div className="mb-2 flex flex-wrap items-center justify-between gap-x-3 gap-y-1 text-xs text-weak">
        <p role="status">
          {pending
            ? "正在读取 Pod 用量…"
            : data?.error || `Metrics API · ${reported} / ${pods.length} 个 Pod 有新鲜样本`}
          {!pending && !data?.error && (
            <span> · {live ? "每 30 秒刷新" : "自动刷新已暂停"} · 缺少或过期显示 —</span>
          )}
        </p>
        <button
          type="button"
          className="toolbar-button"
          aria-label="刷新 Pod 用量"
          disabled={pending}
          onClick={() => setRevision((value) => value + 1)}
        >
          <RefreshCw size={13} aria-hidden="true" />
          刷新用量
        </button>
      </div>
      <KubernetesDataTable
        label="节点 Pod 用量"
        items={pods}
        selected=""
        onSelect={onPod}
        rowLabel={(pod) => pod.name}
        nameDescription={(pod) => {
          const stats = podStats(pod);
          return (
            <>
              <span title={pod.namespace}>{pod.namespace}</span> ·{" "}
              <span
                className={
                  stats.severity === "critical"
                    ? "text-danger"
                    : stats.attention
                      ? "text-warn"
                      : pod.phase === "Succeeded"
                        ? "text-weak"
                        : "text-ok"
                }
              >
                {podPhase(pod)}
              </span>
            </>
          );
        }}
        columns={[
          { label: "就绪", numeric: true, sortValue: (pod) => podStats(pod).ready },
          { label: "CPU", minWidth: 76, numeric: true, sortValue: (pod) => sample(pod)?.cpuCores },
          { label: "内存", minWidth: 96, numeric: true, sortValue: (pod) => sample(pod)?.memoryBytes },
        ]}
        values={(pod) => {
          const value = sample(pod),
            stats = podStats(pod);
          const tooltip = value
            ? `采样 ${new Date(value.timestamp).toLocaleString()}`
            : "没有属于当前 Pod 的新鲜指标样本";
          return [
            `${stats.ready}/${stats.total}`,
            <span title={tooltip}>{value ? `${Math.round(value.cpuCores * 1000)}m` : "—"}</span>,
            <span title={tooltip}>{value ? `${Math.round(value.memoryBytes / 1048576)} MiB` : "—"}</span>,
          ];
        }}
        action={renderPodAction}
        empty="当前范围没有调度到此节点的 Pod。"
      />
    </>
  );
}
