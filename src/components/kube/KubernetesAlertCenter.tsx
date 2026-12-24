import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { AlertTriangle, Bell, BellOff, RefreshCw, ShieldAlert, Sparkles, X } from "lucide-react";
import { ipc } from "../../lib/ipc";
import { kubeEventName, kubeEventSummary, podStats, type KubeScope } from "../../lib/kube";
import { askAi } from "../../lib/agent/askAi";

export interface ClusterAlertItem {
  id: string;
  clusterKey: string;
  clusterLabel: string;
  severity: "critical" | "warning";
  category: "pod" | "node" | "event";
  resourceKind: "pods" | "nodes" | "events";
  namespace: string;
  name: string;
  displayName?: string;
  uid?: string;
  summary: string;
}

const SNOOZE_KEY = "conch.kube.alert.snooze.v1";
const MAX_ALERT_CLUSTERS = 6;

interface AlertScanCoverage {
  scannedClusters: number;
  totalClusters: number;
  uncoveredClusters: string[];
  sourcesOk: number;
  sourcesTotal: number;
  sourceFailures: string[];
}

function readSnoozed(): Record<string, number> {
  try {
    const raw = localStorage.getItem(SNOOZE_KEY);
    if (!raw) return {};
    const parsed = JSON.parse(raw);
    const now = Date.now();
    const clean: Record<string, number> = {};
    if (parsed && typeof parsed === "object") {
      for (const [k, v] of Object.entries(parsed)) {
        if (typeof v === "number" && v > now) clean[k] = v;
      }
    }
    return clean;
  } catch {
    return {};
  }
}

function writeSnoozed(map: Record<string, number>) {
  try {
    localStorage.setItem(SNOOZE_KEY, JSON.stringify(map));
  } catch {
    /* ignore */
  }
}

export function KubernetesAlertCenter({
  clusters,
  onOpenFinding,
  onClose,
}: {
  clusters: { key: string; label: string; scope: KubeScope }[];
  onOpenFinding?: (item: ClusterAlertItem) => void;
  onClose: () => void;
}) {
  const [alerts, setAlerts] = useState<ClusterAlertItem[]>([]);
  const [severity, setSeverity] = useState<"all" | "critical" | "warning">("all");
  const [snoozed, setSnoozed] = useState<Record<string, number>>(readSnoozed);
  const [showSnoozed, setShowSnoozed] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [coverage, setCoverage] = useState<AlertScanCoverage | null>(null);
  const [lastUpdated, setLastUpdated] = useState("");
  const clustersRef = useRef(clusters);
  clustersRef.current = clusters;
  const scanEpochRef = useRef(0);
  const clustersSignature = clusters
    .map((c) => `${c.key}:${c.scope.context}:${c.scope.connectionId ?? ""}:${c.scope.profile ?? ""}`)
    .join("|");

  const scan = useCallback(async () => {
    const allClusters = clustersRef.current;
    const targets = allClusters.slice(0, MAX_ALERT_CLUSTERS);
    const uncoveredClusters = allClusters.slice(MAX_ALERT_CLUSTERS).map((c) => c.label);
    const epoch = ++scanEpochRef.current;
    if (!targets.length) {
      setAlerts([]);
      setError("");
      setCoverage(null);
      return;
    }
    setBusy(true);
    setError("");
    try {
      const sourceFailures: string[] = [];
      let sourcesOk = 0;
      const sourcesTotal = targets.length * 3;
      const results = await Promise.allSettled(
        targets.map(async (c) => {
          const out: ClusterAlertItem[] = [];
          const [podsRes, nodesRes, eventsRes] = await Promise.allSettled([
            ipc.kubePods(c.scope),
            ipc.kubeResources(c.scope, "nodes"),
            ipc.kubeResources(c.scope, "events"),
          ]);
          const clusterFailedParts: string[] = [];
          if (podsRes.status === "fulfilled") {
            sourcesOk += 1;
            for (const pod of podsRes.value.items ?? []) {
              const { restarts, reason, ready, total, severity } = podStats(pod);
              if (severity !== "normal") {
                out.push({
                  id: `${c.key}:pod:${pod.namespace}:${pod.name}`,
                  clusterKey: c.key,
                  clusterLabel: c.label,
                  severity,
                  category: "pod",
                  resourceKind: "pods",
                  namespace: pod.namespace,
                  name: pod.name,
                  uid: pod.uid,
                  summary: reason
                    ? `${reason}（重启 ${restarts} 次）`
                    : `${pod.phase || "异常"} · 重启 ${restarts} 次 · 就绪 ${ready}/${total}`,
                });
              }
            }
          } else {
            clusterFailedParts.push(`Pod 失败（${String(podsRes.reason)}）`);
          }
          if (nodesRes.status === "fulfilled") {
            sourcesOk += 1;
            for (const node of nodesRes.value.items ?? []) {
              if (node.attention || /NotReady/i.test(node.columns.join(" "))) {
                out.push({
                  id: `${c.key}:node:${node.name}`,
                  clusterKey: c.key,
                  clusterLabel: c.label,
                  severity: "critical",
                  category: "node",
                  resourceKind: "nodes",
                  namespace: "",
                  name: node.name,
                  uid: node.uid,
                  summary: `节点异常：${node.columns.slice(0, 2).join(" · ")}`,
                });
              }
            }
          } else {
            clusterFailedParts.push(`节点失败（${String(nodesRes.reason)}）`);
          }
          if (eventsRes.status === "fulfilled") {
            sourcesOk += 1;
            for (const ev of (eventsRes.value.items ?? [])
              .filter((e) => e.attention || e.columns[0] === "Warning")
              .slice(0, 20)) {
              const msg = ev.details.find(([k]) => k === "消息")?.[1] ?? ev.columns.slice(1).join(" · ");
              out.push({
                id: `${c.key}:event:${ev.namespace}:${ev.name}`,
                clusterKey: c.key,
                clusterLabel: c.label,
                severity: /(OOM|Failed|BackOff|Unhealthy|Evicted)/i.test(msg) ? "critical" : "warning",
                category: "event",
                resourceKind: "events",
                namespace: ev.namespace,
                name: ev.name,
                displayName: kubeEventName(ev),
                uid: ev.uid,
                summary: msg.slice(0, 180),
              });
            }
          } else {
            clusterFailedParts.push(`事件失败（${String(eventsRes.reason)}）`);
          }
          if (clusterFailedParts.length > 0) {
            sourceFailures.push(`${c.label}: ${clusterFailedParts.join("；")}`);
          }
          return out;
        }),
      );
      if (epoch !== scanEpochRef.current) return;
      const merged: ClusterAlertItem[] = [];
      for (const r of results) {
        if (r.status === "fulfilled") merged.push(...r.value);
      }
      merged.sort((a, b) =>
        a.severity === b.severity
          ? a.clusterLabel.localeCompare(b.clusterLabel)
          : a.severity === "critical"
            ? -1
            : 1,
      );
      setAlerts(merged);
      setCoverage({
        scannedClusters: targets.length,
        totalClusters: allClusters.length,
        uncoveredClusters,
        sourcesOk,
        sourcesTotal,
        sourceFailures,
      });
      if (sourceFailures.length > 0) {
        setError(`告警扫描不完整（${sourcesOk}/${sourcesTotal} 项已读取）：${sourceFailures.join(" | ")}`);
      }
      setLastUpdated(new Date().toLocaleTimeString());
    } catch (e) {
      if (epoch === scanEpochRef.current) setError(String(e));
    } finally {
      if (epoch === scanEpochRef.current) setBusy(false);
    }
  }, [clustersSignature]);

  useEffect(() => {
    void scan();
    return () => {
      scanEpochRef.current += 1;
    };
  }, [scan]);

  function toggleSnooze(id: string) {
    setSnoozed((cur) => {
      const next = { ...cur };
      if (next[id] && next[id] > Date.now()) {
        delete next[id];
      } else {
        next[id] = Date.now() + 30 * 60_000;
      }
      writeSnoozed(next);
      return next;
    });
  }

  const visible = useMemo(() => {
    const now = Date.now();
    return alerts.filter((a) => {
      if (severity !== "all" && a.severity !== severity) return false;
      const isSnoozed = Boolean(snoozed[a.id] && snoozed[a.id] > now);
      if (!showSnoozed && isSnoozed) return false;
      return true;
    });
  }, [alerts, severity, snoozed, showSnoozed]);

  const criticalCount = alerts.filter((a) => a.severity === "critical").length;
  const warningCount = alerts.filter((a) => a.severity === "warning").length;

  return (
    <section aria-label="多集群告警中心" className="min-w-0 text-xs">
      <header className="flex flex-wrap items-center justify-between gap-2 border-b border-edge px-4 py-3">
        <div className="flex flex-wrap items-center gap-2">
          <Bell size={15} className={criticalCount > 0 ? "text-danger" : "text-accent"} aria-hidden="true" />
          <h3 className="text-sm font-semibold text-neutral-100">集群告警中心</h3>
          <span className={`font-mono text-[11px] ${criticalCount ? "text-danger" : "text-weak"}`}>
            严重 {criticalCount}
          </span>
          <span className={`font-mono text-[11px] ${warningCount ? "text-warn" : "text-weak"}`}>
            警告 {warningCount}
          </span>
          {lastUpdated && <span className="font-mono text-[10px] text-weak">更新于 {lastUpdated}</span>}
        </div>
        <div className="flex flex-wrap items-center gap-1.5">
          <div
            role="group"
            aria-label="告警级别筛选"
            className="inline-flex rounded border border-edge bg-bg p-0.5 text-[11px]"
          >
            {(["all", "critical", "warning"] as const).map((lvl) => (
              <button
                key={lvl}
                type="button"
                aria-pressed={severity === lvl}
                onClick={() => setSeverity(lvl)}
                className={`rounded px-2 py-0.5 ${severity === lvl ? "bg-raised text-white font-medium" : "text-weak hover:text-neutral-200"}`}
              >
                {lvl === "all" ? "全部" : lvl === "critical" ? "严重" : "警告"}
              </button>
            ))}
          </div>
          <button
            type="button"
            aria-pressed={showSnoozed}
            onClick={() => setShowSnoozed((v) => !v)}
            className={`toolbar-button text-[11px] ${showSnoozed ? "text-accent" : "text-weak"}`}
          >
            <BellOff size={12} />
            {showSnoozed ? "隐藏已静默" : "显示已静默"}
          </button>
          <button type="button" className="toolbar-button" disabled={busy} onClick={() => void scan()}>
            <RefreshCw size={12} className={busy ? "animate-spin" : ""} />
            {busy ? "扫描中…" : "重新扫描"}
          </button>
          <button type="button" className="toolbar-button" aria-label="关闭告警中心" onClick={onClose}>
            <X size={14} />
          </button>
        </div>
      </header>

      {error && (
        <p role="alert" className="border-b border-danger/30 bg-danger/10 px-4 py-2 text-danger">
          {error}
        </p>
      )}
      {coverage && coverage.uncoveredClusters.length > 0 && (
        <p role="status" className="border-b border-warn/30 bg-warn/10 px-4 py-2 text-[11px] text-warn">
          已扫描 {coverage.scannedClusters}/{coverage.totalClusters} 个集群（上限 {MAX_ALERT_CLUSTERS}
          ），未覆盖：{coverage.uncoveredClusters.join("、")}
        </p>
      )}

      <div className="divide-y divide-edge/70">
        {busy && alerts.length === 0 ? (
          <p className="px-4 py-8 text-center text-weak">
            正在扫描 {Math.min(clusters.length, MAX_ALERT_CLUSTERS)}/{clusters.length} 个集群的 Pod、节点与
            Warning 事件…
          </p>
        ) : visible.length === 0 ? (
          coverage && coverage.sourceFailures.length > 0 ? (
            <p className="px-4 py-8 text-center text-warn">
              {coverage.sourcesOk === 0
                ? "所有告警来源读取失败，无法判定集群状态，请检查连接或权限后重新扫描。"
                : `仅完成 ${coverage.sourcesOk}/${coverage.sourcesTotal} 项来源扫描，已读取来源暂未检出告警，存在失败项无法确认集群完全健康。`}
            </p>
          ) : (
            <p className="px-4 py-8 text-center text-weak">
              当前筛选条件下无活跃异常告警
              {coverage && coverage.uncoveredClusters.length > 0
                ? `（仅覆盖已扫描的 ${coverage.scannedClusters}/${coverage.totalClusters} 个集群）。`
                : "。"}
            </p>
          )
        ) : (
          visible.map((item) => {
            const isSnoozed = Boolean(snoozed[item.id] && snoozed[item.id] > Date.now());
            return (
              <div
                key={item.id}
                className={`kube-alert-row px-4 py-2 hover:bg-raised/40 ${isSnoozed ? "opacity-55" : ""}`}
              >
                <div className="min-w-0 flex-1 space-y-0.5">
                  <div className="flex min-w-0 items-center gap-2">
                    {item.severity === "critical" ? (
                      <ShieldAlert size={13} className="shrink-0 text-danger" aria-hidden="true" />
                    ) : (
                      <AlertTriangle size={13} className="shrink-0 text-warn" aria-hidden="true" />
                    )}
                    <span
                      title={item.clusterLabel}
                      className="w-1/4 max-w-40 shrink-0 truncate text-[11px] text-weak"
                    >
                      {item.clusterLabel}
                    </span>
                    <button
                      type="button"
                      onClick={() => onOpenFinding?.(item)}
                      title={[item.namespace, item.name].filter(Boolean).join("/")}
                      className="min-w-0 truncate font-mono text-accent hover:underline"
                    >
                      {[item.namespace, item.displayName ?? item.name].filter(Boolean).join("/")}
                    </button>
                  </div>
                  <p className="truncate pl-5 text-[11px] text-weak" title={item.summary}>
                    {item.category === "event" ? kubeEventSummary(item.summary) : item.summary}
                  </p>
                </div>
                <div className="flex shrink-0 items-center gap-1.5">
                  <button
                    type="button"
                    className="toolbar-button text-accent"
                    onClick={() =>
                      askAi({
                        kubeScope: clusters.find((cluster) => cluster.key === item.clusterKey)?.scope,
                        sessionMode: "new",
                        prompt: `排查集群「${item.clusterLabel}」告警：${item.category} ${item.namespace ? `${item.namespace}/` : ""}${item.name}（${item.summary}）。请启动跨层 AIOps 根因定位：并行用 \`kubernetes_query\` 检查 describe/事件/容器日志，结合 \`mcp__conch_prom__conch_prom_alerts\` 与 \`mcp__conch_prom__conch_prom_range_query\` 核对资源指标趋势；如日志涉及数据库或缓存异常，进一步调用 \`mcp__conch_db__*\` 只读工具验证并输出可落地的修复方案。`,
                      })
                    }
                  >
                    <Sparkles size={12} />
                    AI 诊断
                  </button>
                  <button
                    type="button"
                    className="toolbar-button text-weak"
                    title={isSnoozed ? "取消静默" : "静默 30 分钟"}
                    onClick={() => toggleSnooze(item.id)}
                  >
                    <BellOff size={12} />
                    {isSnoozed ? "恢复" : "静默"}
                  </button>
                </div>
              </div>
            );
          })
        )}
      </div>
    </section>
  );
}
