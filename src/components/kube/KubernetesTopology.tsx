import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  ArrowRight,
  ChevronDown,
  ChevronRight,
  ExternalLink,
  Loader2,
  Network,
  RefreshCw,
  Search,
  Shield,
  Sparkles,
  TriangleAlert,
  X,
} from "lucide-react";
import { askAi, askAiAboutKubeResource } from "../../lib/agent/askAi";
import { errMsg } from "../../lib/error";
import { isStaleKubeTargetError } from "../../lib/kubeStaleError";
import {
  ipc,
  type KubeNamespaceTopology,
  type KubeNamespaceTopologyWarning,
  type KubeTopologyEdge,
  type KubeTopologyNode,
} from "../../lib/ipc";
import type { KubeResourceKind, KubeScope } from "../../lib/kube";
import { useToastStore } from "../../stores/toast";
import "../../styles/kube-m6.css";

const TOPOLOGY_CACHE_TTL_MS = 10_000;
const topologyCache = new Map<string, { data: KubeNamespaceTopology; cachedAt: number }>();

export function clearTopologyCache() {
  topologyCache.clear();
}

const LAYERS: { layer: number; title: string }[] = [
  { layer: 0, title: "Ingress" },
  { layer: 1, title: "Service" },
  { layer: 2, title: "Workload" },
  { layer: 3, title: "Pod" },
  { layer: 4, title: "存储与配置" },
];

const STATUS_DOT: Record<string, string> = {
  healthy: "bg-ok",
  warning: "bg-warn",
  error: "bg-danger",
  neutral: "bg-weak",
};

const RELATION_LABEL: Record<string, string> = {
  routes: "路由至",
  selects: "选中",
  owns: "管理",
  mounts: "挂载",
  uses: "引用",
  allow: "策略放行",
  deny: "策略拒绝",
  ingress: "入站策略",
  egress: "出站策略",
  "applies-to": "作用于",
};

function collectConnectedChain(selectedId: string, edges: KubeTopologyEdge[]): Set<string> {
  const connected = new Set<string>([selectedId]);
  const forward = new Map<string, string[]>();
  const backward = new Map<string, string[]>();
  for (const edge of edges) {
    (forward.get(edge.from) ?? forward.set(edge.from, []).get(edge.from)!).push(edge.to);
    (backward.get(edge.to) ?? backward.set(edge.to, []).get(edge.to)!).push(edge.from);
  }
  const walk = (adj: Map<string, string[]>) => {
    const queue = [selectedId];
    const seen = new Set<string>([selectedId]);
    while (queue.length) {
      const cur = queue.shift()!;
      for (const next of adj.get(cur) ?? []) {
        if (!seen.has(next)) {
          seen.add(next);
          connected.add(next);
          queue.push(next);
        }
      }
    }
  };
  walk(forward);
  walk(backward);
  return connected;
}

function getNodeLinks(
  nodeId: string,
  data: KubeNamespaceTopology | null,
  extraEdges: KubeTopologyEdge[] = [],
) {
  const upstream: { node: KubeTopologyNode; relation: string }[] = [];
  const downstream: { node: KubeTopologyNode; relation: string }[] = [];
  if (!data) return { upstream, downstream };
  const nodeById = new Map(data.nodes.map((n) => [n.id, n]));
  const allEdges = extraEdges.length ? [...data.edges, ...extraEdges] : data.edges;
  for (const edge of allEdges) {
    if (edge.to === nodeId) {
      const src = nodeById.get(edge.from);
      if (src) upstream.push({ node: src, relation: edge.relation });
    }
    if (edge.from === nodeId) {
      const dst = nodeById.get(edge.to);
      if (dst) downstream.push({ node: dst, relation: edge.relation });
    }
  }
  return { upstream, downstream };
}

function buildChainSummary(
  node: KubeTopologyNode,
  data: KubeNamespaceTopology | null,
  extraEdges: KubeTopologyEdge[] = [],
): string {
  const { upstream, downstream } = getNodeLinks(node.id, data, extraEdges);
  const upText = upstream.length
    ? upstream
        .map((u) => `${u.node.kind}/${u.node.name}(${RELATION_LABEL[u.relation] ?? u.relation})`)
        .join("、")
    : "无";
  const downText = downstream.length
    ? downstream
        .map((d) => `${RELATION_LABEL[d.relation] ?? d.relation} ${d.node.kind}/${d.node.name}`)
        .join("、")
    : "无";
  const warnText = node.recentWarnings?.length
    ? `；近期 Warning(${node.recentWarnings.length}): ${node.recentWarnings
        .slice(0, 3)
        .map((w) => `${w.reason}: ${w.message}`)
        .join(" | ")}`
    : "";
  return `拓扑链路 — 上游(${upstream.length}): ${upText} → 当前: ${node.kind}/${node.name} (${node.subtitle || node.status}) → 下游(${downstream.length}): ${downText}${warnText}`;
}

export function KubernetesTopology({
  scope,
  label,
  onClose,
  onOpenNode,
}: {
  scope: KubeScope;
  label: string;
  onClose: () => void;
  onOpenNode?: (node: KubeTopologyNode) => void;
}) {
  const scopeContext = scope.context;
  const scopeNamespace = scope.namespace;
  const scopeProfile = scope.profile ?? "";
  const scopeConnectionId = scope.connectionId ?? "";
  const scopeKey = JSON.stringify([scopeContext, scopeNamespace, scopeProfile, scopeConnectionId]);
  const scopeRef = useRef<KubeScope>(scope);
  scopeRef.current = scope;

  const [data, setData] = useState<KubeNamespaceTopology | null>(() => {
    const cached = topologyCache.get(scopeKey);
    return cached && Date.now() - cached.cachedAt < TOPOLOGY_CACHE_TTL_MS ? cached.data : null;
  });
  const [loading, setLoading] = useState<boolean>(() => {
    const cached = topologyCache.get(scopeKey);
    return !(cached && Date.now() - cached.cachedAt < TOPOLOGY_CACHE_TTL_MS);
  });
  const [error, setError] = useState("");
  const [search, setSearch] = useState("");
  const [onlyIssues, setOnlyIssues] = useState(false);
  const [showNetworkPolicies, setShowNetworkPolicies] = useState(false);
  const [selectedId, setSelectedId] = useState<string>("");
  const [warningsOpen, setWarningsOpen] = useState(true);
  const [diagnosingId, setDiagnosingId] = useState<string>("");
  const mountedRef = useRef(true);
  const requestSeqRef = useRef(0);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  const load = useCallback(
    async (forceRefresh = false) => {
      const cached = !forceRefresh ? topologyCache.get(scopeKey) : undefined;
      if (cached && Date.now() - cached.cachedAt < TOPOLOGY_CACHE_TTL_MS) {
        setData(cached.data);
        setError("");
        setLoading(false);
        setSelectedId((prev) => (cached.data.nodes.some((n) => n.id === prev) ? prev : ""));
        return;
      }

      const seq = ++requestSeqRef.current;
      setLoading(true);
      setError("");
      try {
        const res = await ipc.kubeNamespaceTopology(scopeRef.current);
        if (!mountedRef.current || seq !== requestSeqRef.current) return;
        topologyCache.set(scopeKey, { data: res, cachedAt: Date.now() });
        setData(res);
        setSelectedId((prev) => (res.nodes.some((n) => n.id === prev) ? prev : ""));
      } catch (e) {
        if (mountedRef.current && seq === requestSeqRef.current) setError(String(e));
      } finally {
        if (mountedRef.current && seq === requestSeqRef.current) setLoading(false);
      }
    },
    [scopeKey],
  );

  useEffect(() => {
    void load(false);
  }, [load]);

  const networkPolicies = data?.networkPolicies ?? [];
  const networkPolicyEdges = data?.networkPolicyEdges ?? [];
  const hasNetworkPolicyData = networkPolicies.length > 0 || networkPolicyEdges.length > 0;
  const activePolicyEdges = showNetworkPolicies ? networkPolicyEdges : [];

  const activeEdges = useMemo(
    () => (data ? (activePolicyEdges.length ? [...data.edges, ...activePolicyEdges] : data.edges) : []),
    [data, activePolicyEdges],
  );

  const highlighted = useMemo(() => {
    if (!data || !selectedId) return null;
    return collectConnectedChain(selectedId, activeEdges);
  }, [data, selectedId, activeEdges]);

  const filteredNodes = useMemo(() => {
    if (!data) return [];
    const q = search.trim().toLowerCase();
    return data.nodes.filter((node) => {
      if (onlyIssues && node.status !== "error" && node.status !== "warning" && !(node.warningCount ?? 0))
        return false;
      if (q && !`${node.name} ${node.kind} ${node.namespace} ${node.subtitle}`.toLowerCase().includes(q))
        return false;
      return true;
    });
  }, [data, search, onlyIssues]);

  const byLayer = useMemo(() => {
    const map = new Map<number, KubeTopologyNode[]>();
    for (const l of LAYERS) map.set(l.layer, []);
    for (const node of filteredNodes) {
      map.get(node.layer)?.push(node);
    }
    return map;
  }, [filteredNodes]);

  const nodeLabelById = useMemo(() => {
    const map = new Map<string, string>();
    for (const n of data?.nodes ?? []) {
      map.set(n.id, `${n.kind}/${n.name}`);
    }
    return map;
  }, [data]);

  const selectedNode = useMemo(
    () => data?.nodes.find((n) => n.id === selectedId) ?? null,
    [data, selectedId],
  );

  const selectedLinks = useMemo(
    () =>
      selectedNode
        ? getNodeLinks(selectedNode.id, data, activePolicyEdges)
        : { upstream: [], downstream: [] },
    [data, selectedNode, activePolicyEdges],
  );

  const issueCount = useMemo(
    () => (data?.nodes ?? []).filter((n) => n.status === "error" || n.status === "warning").length,
    [data],
  );

  const namespaceWarnings = data?.recentWarnings ?? [];

  const handleSelectWarningNode = (warning: KubeNamespaceTopologyWarning) => {
    if (!data) return;
    const match =
      data.nodes.find(
        (n) =>
          n.kind.toLowerCase() === warning.kind.toLowerCase() &&
          n.name === warning.name &&
          (!warning.namespace || n.namespace === warning.namespace),
      ) ?? data.nodes.find((n) => n.name === warning.name);
    if (!match) {
      useToastStore.getState().info(`节点 ${warning.kind}/${warning.name} 未出现在当前拓扑视图中`);
      return;
    }
    if (search.trim()) setSearch("");
    if (onlyIssues && match.status !== "error" && match.status !== "warning" && !(match.warningCount ?? 0)) {
      setOnlyIssues(false);
    }
    setSelectedId(match.id);
  };

  const handleDiagnoseNode = async (node: KubeTopologyNode) => {
    if (diagnosingId) return;
    setDiagnosingId(node.id);
    const currentScope = scopeRef.current;
    const nodeNamespace = node.namespace || currentScope.namespace;
    const targetScope: KubeScope = { ...currentScope, namespace: nodeNamespace };
    const chainSummary = buildChainSummary(node, data, activePolicyEdges);
    try {
      const ctx = await ipc.kubeResourceDiagnoseContext(targetScope, {
        kind: node.kind,
        name: node.name,
        uid: node.uid,
        namespace: nodeNamespace,
        chainSummary,
      });
      if (!mountedRef.current) return;
      askAi({
        kubeScope: targetScope,
        prompt: ctx.prompt,
        intent: ctx.redactedEvidence.trim() ? "advice" : "diagnose",
        selection: ctx.redactedEvidence,
        autoSend: true,
      });
      useToastStore.getState().push("success", `已采集 ${node.kind}/${node.name} 根因上下文并发送至 AI`);
    } catch (err) {
      if (!mountedRef.current) return;
      if (isStaleKubeTargetError(err)) {
        useToastStore.getState().push("error", errMsg(err));
        return;
      }
      askAiAboutKubeResource({
        scope: targetScope,
        clusterName: label,
        kind: node.kind,
        name: node.name,
        namespace: nodeNamespace,
        status: node.subtitle || node.status,
        extra: chainSummary,
      });
      useToastStore
        .getState()
        .push("error", `深度诊断采集失败，已降级打开 AI 排查 ${node.kind}/${node.name}`);
    } finally {
      if (mountedRef.current) setDiagnosingId("");
    }
  };

  return (
    <section aria-label="资源链路拓扑" className="border-b border-edge bg-panel px-4 py-3 text-xs">
      <div className="mb-2.5 flex flex-wrap items-center justify-between gap-2">
        <div className="flex min-w-0 flex-1 flex-wrap items-center gap-2">
          <Network size={15} className="shrink-0 text-accent" aria-hidden="true" />
          <h3 className="shrink-0 text-sm font-semibold">资源链路拓扑</h3>
          <span className="min-w-0 max-w-[260px] truncate text-weak" title={label}>
            {label} · {scopeNamespace || "全部命名空间"}
          </span>
          {data && (
            <span className="shrink-0 rounded bg-bg px-1.5 py-0.5 text-[11px] text-weak">
              {data.nodes.length} 节点 · {data.edges.length} 关联
            </span>
          )}
          {issueCount > 0 && (
            <span className="shrink-0 rounded bg-warn/15 px-1.5 py-0.5 text-[11px] text-warn">
              {issueCount} 异常
            </span>
          )}
        </div>
        <div className="flex flex-wrap items-center gap-1.5">
          <div className="relative">
            <Search
              size={12}
              className="pointer-events-none absolute left-2 top-1/2 -translate-y-1/2 text-weak"
              aria-hidden="true"
            />
            <input
              type="search"
              value={search}
              onChange={(e) => setSearch(e.currentTarget.value)}
              placeholder="筛选资源名或状态..."
              aria-label="筛选拓扑资源"
              className="h-7 w-44 rounded border border-edge bg-bg pl-6 pr-2 text-xs outline-none focus:border-accent"
            />
          </div>
          <label className="flex cursor-pointer items-center gap-1 rounded border border-edge bg-bg px-2 py-1 text-[11px]">
            <input
              type="checkbox"
              checked={onlyIssues}
              onChange={(e) => setOnlyIssues(e.currentTarget.checked)}
            />
            仅看异常
          </label>
          {hasNetworkPolicyData && (
            <button
              type="button"
              aria-pressed={showNetworkPolicies}
              aria-label="NetworkPolicy 策略叠加"
              onClick={() => setShowNetworkPolicies((v) => !v)}
              className={`inline-flex items-center gap-1 rounded border px-2 py-1 text-[11px] transition ${
                showNetworkPolicies
                  ? "border-accent/50 bg-accent/15 text-accent"
                  : "border-edge bg-bg text-weak hover:text-neutral-200"
              }`}
            >
              <Shield size={11} aria-hidden="true" />
              NetworkPolicy ({networkPolicies.length || networkPolicyEdges.length})
            </button>
          )}
          <button type="button" className="toolbar-button" disabled={loading} onClick={() => void load(true)}>
            <RefreshCw size={13} className={loading ? "animate-spin" : ""} aria-hidden="true" />
            刷新
          </button>
          <button type="button" className="toolbar-button" aria-label="关闭资源链路拓扑" onClick={onClose}>
            <X size={14} aria-hidden="true" />
          </button>
        </div>
      </div>

      {error && (
        <div
          role="alert"
          className="mb-2 flex items-center gap-1.5 rounded border border-danger/30 bg-danger/10 px-2.5 py-1.5 text-danger"
        >
          <TriangleAlert size={13} aria-hidden="true" />
          <span>读取拓扑失败：{error}</span>
        </div>
      )}

      {data?.truncated && (
        <p className="mb-2 text-[11px] text-warn">
          当前命名空间 Pod 数量超过 120 个，拓扑视图已截取前 120 个 Pod 以保持流畅。
        </p>
      )}

      {!!data?.warnings.length && (
        <p className="mb-2 text-[11px] text-weak">
          部分资源类型受权限限制未加载：{data.warnings.slice(0, 3).join("；")}
        </p>
      )}

      {showNetworkPolicies && hasNetworkPolicyData && (
        <div
          role="region"
          aria-label="NetworkPolicy 策略叠加"
          className="mb-2.5 space-y-1.5 rounded border border-accent/30 bg-accent/5 px-3 py-2 text-[11px]"
        >
          <div className="flex flex-wrap items-center gap-1.5">
            <Shield size={12} className="text-accent" aria-hidden="true" />
            <span className="font-medium text-accent">生效中的 NetworkPolicy ({networkPolicies.length})</span>
            {networkPolicies.map((policy) => (
              <span
                key={policy}
                className="rounded border border-accent/30 bg-panel px-1.5 py-0.5 font-mono text-[10px] text-neutral-100"
              >
                {policy}
              </span>
            ))}
          </div>
          {networkPolicyEdges.length > 0 && (
            <ul className="max-h-24 space-y-1 overflow-y-auto border-t border-accent/20 pt-1.5">
              {networkPolicyEdges.map((edge, idx) => (
                <li
                  key={`${edge.from}->${edge.to}/${edge.relation}/${idx}`}
                  className="flex flex-wrap items-center gap-1.5 font-mono text-[10px]"
                >
                  <span className="text-neutral-200">{nodeLabelById.get(edge.from) ?? edge.from}</span>
                  <span
                    className={`rounded px-1 py-0.5 ${edge.relation === "deny" ? "bg-danger/15 text-danger" : "bg-accent/15 text-accent"}`}
                  >
                    {RELATION_LABEL[edge.relation] ?? edge.relation}
                  </span>
                  <ArrowRight size={10} className="text-weak" aria-hidden="true" />
                  <span className="text-neutral-200">{nodeLabelById.get(edge.to) ?? edge.to}</span>
                </li>
              ))}
            </ul>
          )}
        </div>
      )}

      {namespaceWarnings.length > 0 && (
        <div className="mb-2.5 rounded border border-warn/30 bg-warn/5">
          <button
            type="button"
            aria-expanded={warningsOpen}
            onClick={() => setWarningsOpen((v) => !v)}
            className="flex w-full items-center gap-1.5 px-2.5 py-1.5 text-left text-[11px] font-medium text-warn hover:bg-warn/10"
          >
            {warningsOpen ? (
              <ChevronDown size={12} aria-hidden="true" />
            ) : (
              <ChevronRight size={12} aria-hidden="true" />
            )}
            <TriangleAlert size={12} aria-hidden="true" />
            近期 Warning 事件 ({namespaceWarnings.length})
          </button>
          {warningsOpen && (
            <ul
              aria-label="命名空间近期 Warning 事件"
              className="max-h-28 divide-y divide-edge/60 overflow-y-auto border-t border-warn/20 px-2 py-1"
            >
              {namespaceWarnings.map((w, idx) => (
                <li key={`${w.kind}/${w.namespace}/${w.name}/${w.reason}/${idx}`}>
                  <button
                    type="button"
                    onClick={() => handleSelectWarningNode(w)}
                    className="flex w-full flex-wrap items-center gap-x-2 gap-y-0.5 rounded px-1.5 py-1 text-left text-[11px] hover:bg-raised/80"
                  >
                    <span className="shrink-0 rounded bg-warn/20 px-1 py-0.5 font-medium text-warn">
                      {w.reason}
                    </span>
                    <span className="shrink-0 font-mono text-neutral-100">
                      {w.kind}/{w.name}
                    </span>
                    {w.count > 1 && (
                      <span className="shrink-0 text-[10px] tabular-nums text-weak">×{w.count}</span>
                    )}
                    <span className="min-w-0 flex-1 truncate text-weak" title={w.message}>
                      {w.message}
                    </span>
                    {w.lastSeen && (
                      <span className="shrink-0 font-mono text-[10px] text-weak">{w.lastSeen}</span>
                    )}
                  </button>
                </li>
              ))}
            </ul>
          )}
        </div>
      )}

      {loading && !data ? (
        <div className="py-6 text-center text-weak">
          正在构建 Ingress → Service → Workload → Pod → 存储链路…
        </div>
      ) : (
        <div className="grid grid-cols-1 gap-2 sm:grid-cols-2 lg:grid-cols-5">
          {LAYERS.map(({ layer, title }) => {
            const items = byLayer.get(layer) ?? [];
            return (
              <div key={layer} className="flex min-w-0 flex-col rounded border border-edge bg-bg/60">
                <div className="flex items-center justify-between border-b border-edge px-2.5 py-1.5">
                  <span className="min-w-0 font-medium text-neutral-100">{title}</span>
                  <span className="rounded bg-panel px-1.5 py-0.5 text-[10px] text-weak">{items.length}</span>
                </div>
                <div className="max-h-56 space-y-1 overflow-y-auto p-1.5">
                  {items.length === 0 ? (
                    <div className="py-4 text-center text-[11px] text-weak">无节点</div>
                  ) : (
                    items.map((node) => {
                      const isSelected = node.id === selectedId;
                      const isLinked = highlighted ? highlighted.has(node.id) : true;
                      const warnCount = node.warningCount ?? 0;
                      const unhealthy = node.status === "error" || node.status === "warning" || warnCount > 0;
                      const isDiagnosing = diagnosingId === node.id;
                      const hasPolicyHit =
                        showNetworkPolicies &&
                        networkPolicyEdges.some((e) => e.from === node.id || e.to === node.id);
                      return (
                        <div
                          key={node.id}
                          className={`flex items-stretch rounded border transition ${
                            isSelected
                              ? "border-accent bg-accent/10"
                              : hasPolicyHit
                                ? "border-accent/50 bg-panel hover:border-accent"
                                : isLinked
                                  ? "border-edge bg-panel hover:border-accent/50"
                                  : "border-edge/50 bg-panel/40 opacity-40"
                          }`}
                        >
                          <button
                            type="button"
                            onClick={() => setSelectedId((prev) => (prev === node.id ? "" : node.id))}
                            className="min-w-0 flex-1 px-2 py-1.5 text-left"
                          >
                            <div className="flex items-center gap-1.5">
                              <span
                                className={`h-2 w-2 shrink-0 rounded-full ${STATUS_DOT[node.status] ?? "bg-weak"}`}
                              />
                              <span className="truncate font-medium text-neutral-100" title={node.name}>
                                {node.name}
                              </span>
                              {hasPolicyHit && (
                                <Shield
                                  size={10}
                                  className="shrink-0 text-accent"
                                  aria-label="受 NetworkPolicy 约束"
                                />
                              )}
                              {warnCount > 0 && (
                                <span
                                  className="kube-topo-warn-badge ml-auto inline-flex shrink-0 items-center gap-0.5 rounded px-1 py-0.5 text-[10px] font-medium tabular-nums"
                                  title={`近期有 ${warnCount} 条 Warning 事件`}
                                  aria-label={`${warnCount} 条告警`}
                                >
                                  <TriangleAlert size={9} aria-hidden="true" />
                                  {warnCount}
                                </span>
                              )}
                            </div>
                            <div className="mt-0.5 flex items-center justify-between gap-1 text-[10px] text-weak">
                              <span className="truncate" title={node.subtitle}>
                                {node.subtitle || node.kind}
                              </span>
                              {!scopeNamespace && node.namespace && (
                                <span className="shrink-0 rounded bg-bg px-1">{node.namespace}</span>
                              )}
                            </div>
                          </button>
                          {unhealthy && (
                            <button
                              type="button"
                              disabled={!!diagnosingId}
                              aria-label={`AI 诊断 ${node.name}`}
                              title="一键 AI 根因诊断"
                              onClick={() => void handleDiagnoseNode(node)}
                              className="flex shrink-0 items-center border-l border-edge/60 px-1.5 text-accent hover:bg-accent/15 disabled:opacity-50"
                            >
                              {isDiagnosing ? (
                                <Loader2 size={12} className="animate-spin" aria-hidden="true" />
                              ) : (
                                <Sparkles size={12} aria-hidden="true" />
                              )}
                            </button>
                          )}
                        </div>
                      );
                    })
                  )}
                </div>
              </div>
            );
          })}
        </div>
      )}

      {selectedNode && (
        <div className="mt-2.5 space-y-2 rounded border border-accent/30 bg-accent/5 px-3 py-2">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div className="min-w-0 space-y-1">
              <div className="flex flex-wrap items-center gap-2">
                <span className="rounded bg-accent/15 px-1.5 py-0.5 font-medium text-accent">
                  {selectedNode.kind}
                </span>
                <span className="font-semibold text-neutral-100">{selectedNode.name}</span>
                <span className="text-weak">
                  {selectedNode.namespace} · {selectedNode.subtitle}
                </span>
                {(selectedNode.warningCount ?? 0) > 0 && (
                  <span className="kube-topo-warn-badge inline-flex items-center gap-0.5 rounded px-1.5 py-0.5 text-[10px] font-medium tabular-nums">
                    <TriangleAlert size={10} aria-hidden="true" />
                    {selectedNode.warningCount} 条 Warning
                  </span>
                )}
              </div>
              <div className="flex flex-wrap items-center gap-3 text-[11px] text-weak">
                <span>
                  上游 ({selectedLinks.upstream.length})：
                  {selectedLinks.upstream.length
                    ? selectedLinks.upstream
                        .map(
                          (u) =>
                            `${u.node.kind}/${u.node.name} (${RELATION_LABEL[u.relation] ?? u.relation})`,
                        )
                        .join("、")
                    : "无"}
                </span>
                <ArrowRight size={11} aria-hidden="true" />
                <span>
                  下游 ({selectedLinks.downstream.length})：
                  {selectedLinks.downstream.length
                    ? selectedLinks.downstream
                        .map(
                          (d) => `${RELATION_LABEL[d.relation] ?? d.relation} ${d.node.kind}/${d.node.name}`,
                        )
                        .join("、")
                    : "无"}
                </span>
              </div>
            </div>
            <div className="flex flex-wrap items-center gap-1.5">
              <button
                type="button"
                disabled={!!diagnosingId}
                className="toolbar-button border border-accent/40 bg-accent/15 text-accent hover:bg-accent/25 disabled:opacity-50"
                onClick={() => void handleDiagnoseNode(selectedNode)}
              >
                {diagnosingId === selectedNode.id ? (
                  <Loader2 size={13} className="animate-spin" aria-hidden="true" />
                ) : (
                  <Sparkles size={13} aria-hidden="true" />
                )}
                {diagnosingId === selectedNode.id ? "采集中…" : "AI 根因诊断"}
              </button>
              {onOpenNode && (
                <button
                  type="button"
                  className="toolbar-button text-accent"
                  onClick={() => onOpenNode(selectedNode)}
                >
                  <ExternalLink size={13} aria-hidden="true" />
                  跳转查看资源
                </button>
              )}
            </div>
          </div>

          {!!selectedNode.recentWarnings?.length && (
            <div className="border-t border-edge/60 pt-2">
              <p className="mb-1 flex items-center gap-1 text-[11px] font-medium text-warn">
                <TriangleAlert size={11} aria-hidden="true" />
                该节点近期 Warning 事件
              </p>
              <ul
                aria-label="选中节点近期 Warning 事件"
                className="max-h-24 space-y-1 overflow-y-auto text-[11px]"
              >
                {selectedNode.recentWarnings.map((w, idx) => (
                  <li
                    key={`${w.reason}/${w.lastSeen}/${idx}`}
                    className="flex flex-wrap items-baseline gap-x-2 gap-y-0.5 rounded bg-panel/70 px-2 py-1"
                  >
                    <span className="shrink-0 font-medium text-warn">{w.reason}</span>
                    {w.count > 1 && (
                      <span className="shrink-0 text-[10px] tabular-nums text-weak">×{w.count}</span>
                    )}
                    <span className="min-w-0 flex-1 break-words text-weak">{w.message}</span>
                    {w.lastSeen && (
                      <span className="shrink-0 font-mono text-[10px] text-weak">{w.lastSeen}</span>
                    )}
                  </li>
                ))}
              </ul>
            </div>
          )}
        </div>
      )}
    </section>
  );
}

export type TopologyResourceTarget = KubeResourceKind | "pods" | "deployments";
