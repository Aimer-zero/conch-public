import { useEffect, useState } from "react";
import { freshNodeUsage, type KubeNodeUsage, type KubeResourceRow, type KubeScope } from "../../lib/kube";
import { isMetricsUnavailableError, METRICS_UNAVAILABLE_NOTICE } from "../../lib/ipcDockerKube";
import { ipc } from "../../lib/ipc";

export function useKubernetesNodeUsage(scope: KubeScope, enabled: boolean, live: boolean) {
  const { context, profile, connectionId } = scope;
  const key = JSON.stringify([context, profile, connectionId]);
  const [data, setData] = useState<{
    key: string;
    items: Map<string, KubeNodeUsage>;
    error?: string;
    unavailable?: boolean;
  }>();
  const [revision, setRevision] = useState(0);
  const [pending, setPending] = useState(false);
  useEffect(() => {
    if (!enabled) {
      setData(undefined);
      setPending(false);
      return;
    }
    let active = true;
    let timer: ReturnType<typeof setTimeout>;
    async function read() {
      let stopPolling = false;
      setPending(true);
      try {
        const items = await ipc.kubeNodeUsage({ context, profile, connectionId, namespace: "" });
        if (active) setData({ key, items: new Map(items.map((item) => [item.name, item])) });
      } catch (reason) {
        if (active) {
          if (isMetricsUnavailableError(reason)) {
            stopPolling = true;
            setData({ key, items: new Map(), unavailable: true });
          } else {
            setData({ key, items: new Map(), error: String(reason) });
          }
        }
      } finally {
        if (active) {
          setPending(false);
          if (live && !stopPolling) timer = setTimeout(poll, 30_000);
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
  }, [context, profile, connectionId, key, enabled, live, revision]);
  const current = enabled && data?.key === key ? data : undefined;
  return {
    sample: (node: KubeResourceRow) => freshNodeUsage(node, current?.items.get(node.name)),
    notice: pending
      ? "正在读取节点用量…"
      : current?.unavailable
        ? `${METRICS_UNAVAILABLE_NOTICE}（已暂停轮询，可点击刷新重试）`
        : current?.error || `Metrics API · ${live ? "每 30 秒刷新" : "自动刷新已暂停"} · 缺少或过期显示 —`,
    pending,
    refresh: () => setRevision((value) => value + 1),
  };
}
