import { useEffect, useMemo, useState } from "react";
import {
  Activity,
  AlertTriangle,
  Check,
  Database,
  Globe,
  Layers,
  Network,
  Plus,
  Server,
  Trash2,
} from "lucide-react";
import { Select } from "../Select";
import { ConfirmDialog } from "../ConfirmDialog";
import {
  opsEngineIpc,
  type ServiceTopology,
  type SystemInventoryReport,
  type SystemTriageReport,
  type TopologyEdge,
  type TopologyQueryReport,
} from "../../lib/opsEngineIpc";
import { useI18nStore } from "../../lib/i18n";
import { useToastStore } from "../../stores/toast";
import { errMsg } from "../../lib/error";

interface Props {
  inventory: SystemInventoryReport | null;
  topology: TopologyQueryReport | null;
  triageReport?: SystemTriageReport | null;
  openCreateToken?: number;
  onRefresh: () => Promise<void>;
  onTriageService: (serviceName: string) => void;
}

type NodeHealth = "healthy" | "warning" | "critical" | "unknown";

function worstHealth(a: NodeHealth, b: NodeHealth): NodeHealth {
  const rank: Record<NodeHealth, number> = { unknown: 0, healthy: 1, warning: 2, critical: 3 };
  return rank[b] > rank[a] ? b : a;
}

function healthFromStatus(status?: string): NodeHealth {
  if (!status) return "unknown";
  if (status === "critical" || status === "unreachable" || status === "error") return "critical";
  if (status === "warning") return "warning";
  if (status === "healthy") return "healthy";
  return "unknown";
}

function resolveEdgeTargetHealth(edge: TopologyEdge, report?: SystemTriageReport | null): NodeHealth {
  if (!report) return "unknown";
  const kind = edge.targetKind;
  if (kind === "host") {
    const idNum = Number(edge.targetId);
    const node = report.hosts?.nodes.find(
      (n) =>
        (Number.isFinite(idNum) && n.hostId === idNum) ||
        n.alias === edge.targetLabel ||
        edge.targetLabel.includes(n.host),
    );
    return healthFromStatus(node?.status);
  }
  if (kind === "host_group") {
    const nodes = report.hosts?.nodes.filter((n) => n.groupName === edge.targetId) ?? [];
    return nodes.reduce<NodeHealth>((acc, n) => worstHealth(acc, healthFromStatus(n.status)), "unknown");
  }
  if (kind === "kube_cluster") {
    const cluster = report.kube?.clusters.find((c) => c.context === edge.targetId);
    return healthFromStatus(cluster?.status);
  }
  if (kind === "database" || kind === "redis") {
    const db = report.databases.find((d) => d.id === edge.targetId || edge.targetLabel.includes(d.name));
    return healthFromStatus(db?.status);
  }
  if (kind === "mq" || kind === "observability" || kind === "http_probe" || kind === "registry") {
    const inf = report.infra.find(
      (i) => i.id === edge.targetId || edge.targetLabel.includes(i.name) || i.name === edge.targetId,
    );
    return healthFromStatus(inf?.status);
  }
  return "unknown";
}

interface GraphNode {
  key: string;
  label: string;
  sublabel: string;
  column: 0 | 1 | 2;
  health: NodeHealth;
  confirmed: boolean;
  x: number;
  y: number;
}

interface GraphLink {
  id: string;
  from: GraphNode;
  to: GraphNode;
  relation: string;
  health: NodeHealth;
  confirmed: boolean;
}

function truncateVisual(s: string, maxUnits = 22): string {
  let units = 0;
  let out = "";
  for (const ch of s) {
    const w = /[\u2e80-\u9fff\uff00-\uffef]/.test(ch) ? 1.7 : 1;
    if (units + w > maxUnits) return `${out}…`;
    units += w;
    out += ch;
  }
  return out;
}

function TopologySvgGraph({
  service,
  triageReport,
}: {
  service: ServiceTopology;
  triageReport?: SystemTriageReport | null;
}) {
  const t = useI18nStore((s) => s.t);

  const layout = useMemo(() => {
    const NODE_W = 204;
    const NODE_H = 50;
    const COL_X = [18, 278, 538] as const;
    const ROW_GAP = 64;
    const TOP_PAD = 56;
    const BOT_PAD = 36;

    const col1Map = new Map<string, Omit<GraphNode, "x" | "y">>();
    const col2Map = new Map<string, Omit<GraphNode, "x" | "y">>();

    const isComputeKind = (k: string) =>
      k === "host_group" || k === "host" || k === "kube_cluster" || k === "container" || k === "deployment";

    let serviceHealth: NodeHealth = "unknown";

    for (const edge of service.edges) {
      const targetHealth = resolveEdgeTargetHealth(edge, triageReport);
      serviceHealth = worstHealth(serviceHealth, targetHealth);
      const key = `${edge.targetKind}:${edge.targetId}`;
      const bucket = isComputeKind(edge.targetKind) ? col1Map : col2Map;
      const existing = bucket.get(key);
      if (existing) {
        existing.health = worstHealth(existing.health, targetHealth);
        existing.confirmed = existing.confirmed || edge.confirmed;
      } else {
        bucket.set(key, {
          key,
          label: edge.targetLabel,
          sublabel: `${edge.targetKind} · ${edge.relation}`,
          column: isComputeKind(edge.targetKind) ? 1 : 2,
          health: targetHealth,
          confirmed: edge.confirmed,
        });
      }
    }

    const col1Items = Array.from(col1Map.values()).slice(0, 8);
    const col2Items = Array.from(col2Map.values()).slice(0, 8);
    const maxRows = Math.max(1, col1Items.length, col2Items.length);
    const height = Math.max(220, TOP_PAD + maxRows * ROW_GAP + BOT_PAD);

    const rootNode: GraphNode = {
      key: `service:${service.id}`,
      label: service.name,
      sublabel: `${service.env.toUpperCase()} · ${service.confirmed ? t("aiops.topoConfirmed") : t("aiops.topoCandidate")}`,
      column: 0,
      health: serviceHealth,
      confirmed: service.confirmed,
      x: COL_X[0],
      y: Math.round((TOP_PAD + (height - BOT_PAD) - NODE_H) / 2),
    };

    const placeColumn = (items: Omit<GraphNode, "x" | "y">[], colIdx: 1 | 2): GraphNode[] => {
      if (items.length === 0) return [];
      const totalH = items.length * ROW_GAP - (ROW_GAP - NODE_H);
      const availTop = TOP_PAD;
      const availH = height - TOP_PAD - BOT_PAD;
      const startY = Math.max(availTop, Math.round(availTop + (availH - totalH) / 2));
      return items.map((item, idx) => ({
        ...item,
        x: COL_X[colIdx],
        y: startY + idx * ROW_GAP,
      }));
    };

    const col1Nodes = placeColumn(col1Items, 1);
    const col2Nodes = placeColumn(col2Items, 2);
    const col1Top = col1Nodes.length ? col1Nodes[0].y : TOP_PAD;
    const col1Bottom = col1Nodes.length ? col1Nodes[col1Nodes.length - 1].y + NODE_H : height - BOT_PAD;

    const byKey = new Map<string, GraphNode>();
    byKey.set(rootNode.key, rootNode);
    for (const n of col1Nodes) byKey.set(n.key, n);
    for (const n of col2Nodes) byKey.set(n.key, n);

    const links: GraphLink[] = [];
    const seenLink = new Set<string>();
    for (const edge of service.edges) {
      const targetKey = `${edge.targetKind}:${edge.targetId}`;
      const toNode = byKey.get(targetKey);
      if (!toNode) continue;
      const sourceKey = edge.sourceKind === "service" ? rootNode.key : `${edge.sourceKind}:${edge.sourceId}`;
      const fromNode = byKey.get(sourceKey) ?? rootNode;
      if (fromNode.key === toNode.key) continue;
      const pairKey = `${fromNode.key}->${toNode.key}`;
      if (seenLink.has(pairKey)) continue;
      seenLink.add(pairKey);
      links.push({
        id: edge.id || pairKey,
        from: fromNode,
        to: toNode,
        relation: edge.relation,
        health: worstHealth(fromNode.health === "unknown" ? "unknown" : toNode.health, toNode.health),
        confirmed: edge.confirmed,
      });
    }

    return {
      width: 760,
      height,
      nodeW: NODE_W,
      nodeH: NODE_H,
      col1Top,
      col1Bottom,
      hasCol1: col1Nodes.length > 0,
      nodes: [rootNode, ...col1Nodes, ...col2Nodes],
      links,
      hasFaultPropagation: serviceHealth === "critical" || serviceHealth === "warning",
      serviceHealth,
    };
  }, [service, triageReport]);

  const strokeFor = (health: NodeHealth) => {
    if (health === "critical") return "#e56b6f";
    if (health === "warning") return "#d99b52";
    if (health === "healthy") return "#4cc38a";
    return "#2b2b32";
  };

  const dotFillFor = (health: NodeHealth) => {
    if (health === "critical") return "#e56b6f";
    if (health === "warning") return "#d99b52";
    if (health === "healthy") return "#4cc38a";
    return "#71717a";
  };

  return (
    <div data-testid="aiops-topology-svg-panel" className="rounded-xl border border-edge bg-bg/90 p-3.5">
      <div className="mb-2.5 flex flex-wrap items-center justify-between gap-2">
        <div className="flex items-center gap-2 text-xs font-medium text-neutral-200">
          <Network size={13} className="text-neutral-400" />
          <span>{t("aiops.topoGraphTitle")}</span>
        </div>
        <div className="flex items-center gap-3 text-[10.5px] text-weak">
          <span className="inline-flex items-center gap-1">
            <span className="h-2 w-2 rounded-full bg-ok" />
            {t("aiops.topoGraphHealthy")}
          </span>
          <span className="inline-flex items-center gap-1">
            <span className="h-2 w-2 rounded-full bg-warn" />
            {t("aiops.topoGraphWarn")}
          </span>
          <span className="inline-flex items-center gap-1">
            <span className="h-2 w-2 rounded-full bg-danger" />
            {t("aiops.topoGraphCrit")}
          </span>
        </div>
      </div>

      {layout.hasFaultPropagation && (
        <div
          data-testid="aiops-topology-fault-banner"
          className={`mb-2.5 flex items-center gap-2 rounded-lg border px-2.5 py-1.5 text-[11px] ${
            layout.serviceHealth === "critical"
              ? "border-danger/35 bg-danger/[0.08] text-danger"
              : "border-warn/35 bg-warn/[0.08] text-warn"
          }`}
        >
          <AlertTriangle size={12} className="shrink-0" />
          <span>{t("aiops.topoGraphPropagationAlert")}</span>
        </div>
      )}

      {service.edges.length === 0 ? (
        <p className="py-6 text-center text-xs text-weak">{t("aiops.topoGraphEmpty")}</p>
      ) : (
        <div className="overflow-x-auto">
          <svg
            viewBox={`0 0 ${layout.width} ${layout.height}`}
            className="h-auto w-full min-w-[660px]"
            role="img"
            aria-label={t("aiops.topoGraphTitle")}
          >
            {/* Column Layer Captions */}
            <text x={18} y={20} fill="#71717a" fontSize={10} fontFamily="ui-monospace, monospace">
              {t("aiops.topoGraphLayerEntry")}
            </text>
            <text x={278} y={20} fill="#71717a" fontSize={10} fontFamily="ui-monospace, monospace">
              {t("aiops.topoGraphLayerCompute")}
            </text>
            <text x={538} y={20} fill="#71717a" fontSize={10} fontFamily="ui-monospace, monospace">
              {t("aiops.topoGraphLayerData")}
            </text>

            {/* Dependency & Propagation Links (skip-column edges arch cleanly around Column 2) */}
            {layout.links.map((link, idx) => {
              const x1 = link.from.x + layout.nodeW;
              const y1 = link.from.y + layout.nodeH / 2;
              const x2 = link.to.x;
              const y2 = link.to.y + layout.nodeH / 2;
              const isSkipCol = link.from.column === 0 && link.to.column === 2 && layout.hasCol1;
              let d: string;
              if (isSkipCol) {
                const goTop = y2 <= (layout.col1Top + layout.col1Bottom) / 2;
                const laneOffset = (idx % 3) * 7;
                const railY = goTop
                  ? Math.max(30, layout.col1Top - 16 - laneOffset)
                  : Math.min(layout.height - 10, layout.col1Bottom + 16 + laneOffset);
                d = `M ${x1} ${y1} C ${x1 + 44} ${railY}, ${x2 - 44} ${railY}, ${x2} ${y2}`;
              } else {
                const midX = (x1 + x2) / 2;
                d = `M ${x1} ${y1} C ${midX} ${y1}, ${midX} ${y2}, ${x2} ${y2}`;
              }
              const isFault = link.health === "critical" || link.health === "warning";
              return (
                <path
                  key={link.id}
                  data-fault-edge={isFault ? link.health : undefined}
                  d={d}
                  fill="none"
                  stroke={isFault ? strokeFor(link.health) : "#34343c"}
                  strokeWidth={isFault ? 2 : 1.25}
                  strokeDasharray={!link.confirmed ? "4 3" : undefined}
                  opacity={isFault ? 0.95 : 0.78}
                />
              );
            })}

            {/* Asset Nodes */}
            {layout.nodes.map((node) => {
              const isFault = node.health === "critical" || node.health === "warning";
              return (
                <g key={node.key} data-node-health={node.health}>
                  <rect
                    x={node.x}
                    y={node.y}
                    width={layout.nodeW}
                    height={layout.nodeH}
                    rx={9}
                    fill={
                      node.health === "critical"
                        ? "#1c1315"
                        : node.health === "warning"
                          ? "#1b1711"
                          : "#151518"
                    }
                    stroke={isFault ? strokeFor(node.health) : "#27272e"}
                    strokeWidth={isFault ? 1.5 : 1}
                    strokeDasharray={!node.confirmed ? "3 2" : undefined}
                  />
                  <circle cx={node.x + 14} cy={node.y + 19} r={3.5} fill={dotFillFor(node.health)} />
                  <text x={node.x + 24} y={node.y + 22} fill="#f4f4f5" fontSize={11.5} fontWeight={500}>
                    {truncateVisual(node.label, 20)}
                  </text>
                  <text
                    x={node.x + 14}
                    y={node.y + 39}
                    fill="#8e8e98"
                    fontSize={9.5}
                    fontFamily="ui-monospace, monospace"
                  >
                    {truncateVisual(node.sublabel, 27)}
                  </text>
                </g>
              );
            })}
          </svg>
        </div>
      )}
    </div>
  );
}

export function AiOpsTopologyTab({
  inventory,
  topology,
  triageReport,
  openCreateToken = 0,
  onRefresh,
  onTriageService,
}: Props) {
  const t = useI18nStore((s) => s.t);
  const [selectedId, setSelectedId] = useState<string>("");
  const [creating, setCreating] = useState(openCreateToken > 0);
  useEffect(() => {
    if (openCreateToken > 0) setCreating(true);
  }, [openCreateToken]);
  const [name, setName] = useState("");
  const [env, setEnv] = useState("prod");
  const [desc, setDesc] = useState("");
  const [entryUrl, setEntryUrl] = useState("");
  const [bindGroup, setBindGroup] = useState("");
  const [bindKube, setBindKube] = useState("");
  const [bindDb, setBindDb] = useState("");
  const [bindInfra, setBindInfra] = useState("");
  const [selectedHostIds, setSelectedHostIds] = useState<number[]>([]);
  const [saving, setSaving] = useState(false);
  const [deletingTopo, setDeletingTopo] = useState<ServiceTopology | null>(null);

  const services = topology?.services ?? [];
  const active: ServiceTopology | undefined = services.find((s) => s.id === selectedId) ?? services[0];

  const allHosts = useMemo(() => (inventory?.groups ?? []).flatMap((g) => g.hosts), [inventory]);

  const toggleHostId = (id: number) => {
    setSelectedHostIds((prev) => (prev.includes(id) ? prev.filter((x) => x !== id) : [...prev, id]));
  };

  const handleSave = async () => {
    if (!name.trim()) return;
    setSaving(true);
    try {
      const edges: {
        sourceKind: string;
        sourceId: string;
        sourceLabel: string;
        targetKind: string;
        targetId: string;
        targetLabel: string;
        relation: string;
        sourceOrigin: string;
        confirmed: boolean;
        metadata?: Record<string, unknown>;
      }[] = [];
      const seenHosts = new Set<number>();

      if (bindGroup) {
        const grp = inventory?.groups.find((g) => g.name === bindGroup);
        edges.push({
          sourceKind: "service",
          sourceId: name.trim(),
          sourceLabel: name.trim(),
          targetKind: "host_group",
          targetId: bindGroup,
          targetLabel: bindGroup,
          relation: "runs_on",
          sourceOrigin: "manual",
          confirmed: true,
        });
        for (const h of grp?.hosts ?? []) {
          seenHosts.add(h.id);
          const isBackup = /备|backup|standby|slave/i.test(h.alias);
          edges.push({
            sourceKind: "host_group",
            sourceId: bindGroup,
            sourceLabel: bindGroup,
            targetKind: "host",
            targetId: String(h.id),
            targetLabel: `${h.alias} (${h.host})`,
            relation: isBackup ? "backup_of" : "runs_on",
            sourceOrigin: "manual",
            confirmed: true,
          });
        }
      }

      for (const hid of selectedHostIds) {
        if (seenHosts.has(hid)) continue;
        const h = allHosts.find((x) => x.id === hid);
        if (!h) continue;
        const isBackup = /备|backup|standby|slave/i.test(h.alias);
        edges.push({
          sourceKind: "service",
          sourceId: name.trim(),
          sourceLabel: name.trim(),
          targetKind: "host",
          targetId: String(h.id),
          targetLabel: `${h.alias} (${h.host})`,
          relation: isBackup ? "backup_of" : "runs_on",
          sourceOrigin: "manual",
          confirmed: true,
        });
      }

      if (bindKube) {
        edges.push({
          sourceKind: "service",
          sourceId: name.trim(),
          sourceLabel: name.trim(),
          targetKind: "kube_cluster",
          targetId: bindKube,
          targetLabel: `K8s: ${bindKube}`,
          relation: "runs_on",
          sourceOrigin: "manual",
          confirmed: true,
        });
      }
      if (bindDb) {
        const db = inventory?.databases.find((d) => d.id === bindDb);
        edges.push({
          sourceKind: "service",
          sourceId: name.trim(),
          sourceLabel: name.trim(),
          targetKind: db?.dbType === "redis" ? "redis" : "database",
          targetId: bindDb,
          targetLabel: db ? `${db.name} (${db.dbType})` : bindDb,
          relation: "depends_on",
          sourceOrigin: "manual",
          confirmed: true,
        });
      }
      if (bindInfra) {
        const inf = inventory?.infra.find((i) => i.id === bindInfra);
        const kind =
          inf?.category === "mq"
            ? "mq"
            : inf?.category === "observability" || inf?.category === "obs"
              ? "observability"
              : inf?.category === "storage"
                ? "storage"
                : "registry";
        edges.push({
          sourceKind: "service",
          sourceId: name.trim(),
          sourceLabel: name.trim(),
          targetKind: kind,
          targetId: bindInfra,
          targetLabel: inf ? `${inf.name} (${inf.kind})` : bindInfra,
          relation: kind === "observability" ? "monitored_by" : "depends_on",
          sourceOrigin: "manual",
          confirmed: true,
        });
      }
      if (entryUrl.trim()) {
        edges.push({
          sourceKind: "service",
          sourceId: name.trim(),
          sourceLabel: name.trim(),
          targetKind: "http_probe",
          targetId: entryUrl.trim(),
          targetLabel: entryUrl.trim(),
          relation: "probed_by",
          sourceOrigin: "manual",
          confirmed: true,
          metadata: { url: entryUrl.trim(), method: "GET" },
        });
      }

      const saved = await opsEngineIpc.topologySave({
        name: name.trim(),
        env,
        description: desc.trim(),
        owner: "",
        entryUrl: entryUrl.trim(),
        tags: [],
        confirmed: true,
        edges,
      });
      setSelectedId(saved.id);
      setCreating(false);
      setName("");
      setDesc("");
      setEntryUrl("");
      setBindGroup("");
      setBindKube("");
      setBindDb("");
      setBindInfra("");
      setSelectedHostIds([]);
      useToastStore.getState().push("success", t("aiops.topoSaved"));
      await onRefresh();
    } catch (e) {
      useToastStore.getState().push("error", errMsg(e));
    } finally {
      setSaving(false);
    }
  };

  const handleConfirmCandidate = async (svc: ServiceTopology) => {
    try {
      const saved = await opsEngineIpc.topologySave({
        id: svc.id.startsWith("auto-") ? undefined : svc.id,
        name: svc.name,
        env: svc.env,
        description: svc.description,
        owner: svc.owner,
        entryUrl: svc.entryUrl,
        tags: svc.tags.filter((x) => x !== "auto-discovered"),
        confirmed: true,
        edges: svc.edges.map((e) => ({
          sourceKind: e.sourceKind,
          sourceId: e.sourceId,
          sourceLabel: e.sourceLabel,
          targetKind: e.targetKind,
          targetId: e.targetId,
          targetLabel: e.targetLabel,
          relation: e.relation,
          sourceOrigin: e.sourceOrigin,
          confirmed: true,
          metadata: e.metadata,
        })),
      });
      setSelectedId(saved.id);
      useToastStore.getState().push("success", t("aiops.topoSaved"));
      await onRefresh();
    } catch (e) {
      useToastStore.getState().push("error", errMsg(e));
    }
  };

  const handleToggleEdge = async (edgeId: string, next: boolean) => {
    try {
      await opsEngineIpc.topologyConfirmEdge(edgeId, next);
      await onRefresh();
    } catch (e) {
      useToastStore.getState().push("error", errMsg(e));
    }
  };

  const handleDelete = async (id: string) => {
    try {
      await opsEngineIpc.topologyDelete(id);
      setSelectedId("");
      await onRefresh();
    } catch (e) {
      useToastStore.getState().push("error", errMsg(e));
    }
  };

  const iconForKind = (kind: string) => {
    if (kind === "host" || kind === "host_group") return <Server size={12} className="text-neutral-300" />;
    if (kind === "database" || kind === "redis") return <Database size={12} className="text-neutral-300" />;
    if (kind === "http_probe") return <Globe size={12} className="text-neutral-300" />;
    return <Layers size={12} className="text-neutral-300" />;
  };

  return (
    <div className="flex min-h-0 flex-1 gap-4 overflow-hidden p-4">
      <div className="flex w-72 shrink-0 flex-col rounded-xl border border-edge bg-panel">
        <div className="flex items-center justify-between border-b border-edge px-3 py-2.5">
          <span className="flex items-center gap-1.5 text-xs font-medium text-neutral-100">
            <Network size={14} />
            {t("aiops.topoTitle")}
          </span>
          <button
            type="button"
            onClick={() => setCreating((v) => !v)}
            className="inline-flex items-center gap-1 rounded-md border border-edge bg-bg px-2 py-1 text-[11px] text-neutral-200 hover:border-white/20"
          >
            <Plus size={11} />
            <span>{t("aiops.topoNew")}</span>
          </button>
        </div>
        <div className="min-h-0 flex-1 space-y-1 overflow-y-auto p-2">
          {services.length === 0 ? (
            <div className="px-3 py-4 text-center text-[11px] text-weak">—</div>
          ) : (
            services.map((svc) => (
              <button
                key={svc.id}
                type="button"
                onClick={() => {
                  setCreating(false);
                  setSelectedId(svc.id);
                }}
                className={`flex w-full flex-col gap-1 rounded-lg border px-2.5 py-2 text-left transition-colors ${
                  active?.id === svc.id && !creating
                    ? "border-white/20 bg-white/[0.08]"
                    : "border-transparent hover:bg-white/[0.04]"
                }`}
              >
                <div className="flex items-center justify-between gap-2">
                  <span className="truncate text-xs font-medium text-neutral-100">{svc.name}</span>
                  <span
                    className={`shrink-0 rounded px-1.5 py-0.5 text-[9.5px] ${
                      svc.confirmed
                        ? "border border-ok/30 bg-ok/10 text-ok"
                        : "border border-warn/30 bg-warn/10 text-warn"
                    }`}
                  >
                    {svc.confirmed ? t("aiops.topoConfirmed") : t("aiops.topoCandidate")}
                  </span>
                </div>
                <div className="flex items-center gap-2 font-mono text-[10px] text-weak">
                  <span>{svc.env.toUpperCase()}</span>
                  <span>·</span>
                  <span>
                    {svc.edges.length} {t("aiops.edgesUnit")}
                  </span>
                  {svc.tags.includes("project-memory") && (
                    <>
                      <span>·</span>
                      <span className="truncate text-neutral-400">{t("aiops.topoFromProjectMemory")}</span>
                    </>
                  )}
                </div>
              </button>
            ))
          )}
        </div>
      </div>

      <div className="min-h-0 flex-1 overflow-y-auto rounded-xl border border-edge bg-panel p-4">
        {creating ? (
          <div className="max-w-2xl space-y-3">
            <h3 className="text-sm font-medium text-neutral-100">{t("aiops.topoNew")}</h3>
            <div className="grid grid-cols-2 gap-3">
              <div>
                <label className="mb-1 block text-[11px] text-weak">{t("aiops.topoName")}</label>
                <input
                  value={name}
                  onChange={(e) => setName(e.target.value)}
                  placeholder={t("aiops.topoNamePlaceholder")}
                  className="w-full rounded-lg border border-edge bg-bg px-3 py-1.5 text-xs text-neutral-100 focus:border-white/25 focus:outline-none"
                />
              </div>
              <div>
                <label className="mb-1 block text-[11px] text-weak">{t("aiops.envLabel")}</label>
                <Select
                  aria-label={t("aiops.envLabel")}
                  value={env}
                  onValueChange={setEnv}
                  className="w-full"
                  options={[
                    { value: "prod", label: "PROD" },
                    { value: "staging", label: "STAGING" },
                    { value: "dev", label: "DEV" },
                    { value: "untagged", label: "UNTAGGED" },
                  ]}
                />
              </div>
            </div>
            <div>
              <label className="mb-1 block text-[11px] text-weak">{t("aiops.topoDesc")}</label>
              <input
                value={desc}
                onChange={(e) => setDesc(e.target.value)}
                className="w-full rounded-lg border border-edge bg-bg px-3 py-1.5 text-xs text-neutral-100 focus:border-white/25 focus:outline-none"
              />
            </div>
            <div>
              <label className="mb-1 block text-[11px] text-weak">{t("aiops.topoEntryUrl")}</label>
              <input
                value={entryUrl}
                onChange={(e) => setEntryUrl(e.target.value)}
                placeholder="https://api.example.com/health"
                className="w-full rounded-lg border border-edge bg-bg px-3 py-1.5 font-mono text-xs text-neutral-100 focus:border-white/25 focus:outline-none"
              />
            </div>
            <div className="grid grid-cols-2 gap-3">
              <div>
                <label className="mb-1 block text-[11px] text-weak">{t("aiops.topoBindGroup")}</label>
                <Select
                  aria-label={t("aiops.topoBindGroup")}
                  value={bindGroup}
                  onValueChange={setBindGroup}
                  className="w-full"
                  options={[
                    { value: "", label: t("aiops.topoNone") },
                    ...(inventory?.groups.map((g) => ({
                      value: g.name,
                      label: `${g.name} (${g.hosts.length})`,
                    })) ?? []),
                  ]}
                />
              </div>
              <div>
                <label className="mb-1 block text-[11px] text-weak">{t("aiops.topoBindKube")}</label>
                <Select
                  aria-label={t("aiops.topoBindKube")}
                  value={bindKube}
                  onValueChange={setBindKube}
                  className="w-full"
                  options={[
                    { value: "", label: t("aiops.topoNone") },
                    ...(inventory?.kubeContexts.map((k) => ({ value: k.name, label: k.name })) ?? []),
                  ]}
                />
              </div>
              <div>
                <label className="mb-1 block text-[11px] text-weak">{t("aiops.topoBindDb")}</label>
                <Select
                  aria-label={t("aiops.topoBindDb")}
                  value={bindDb}
                  onValueChange={setBindDb}
                  className="w-full"
                  options={[
                    { value: "", label: t("aiops.topoNone") },
                    ...(inventory?.databases.map((d) => ({
                      value: d.id,
                      label: `${d.name} (${d.dbType})`,
                    })) ?? []),
                  ]}
                />
              </div>
              <div>
                <label className="mb-1 block text-[11px] text-weak">{t("aiops.topoBindInfra")}</label>
                <Select
                  aria-label={t("aiops.topoBindInfra")}
                  value={bindInfra}
                  onValueChange={setBindInfra}
                  className="w-full"
                  options={[
                    { value: "", label: t("aiops.topoNone") },
                    ...(inventory?.infra.map((i) => ({ value: i.id, label: `${i.name} (${i.kind})` })) ?? []),
                  ]}
                />
              </div>
            </div>
            {allHosts.length > 0 && (
              <div>
                <label className="mb-1.5 block text-[11px] text-weak">{t("aiops.topoBindHosts")}</label>
                <div className="flex max-h-28 flex-wrap gap-1.5 overflow-y-auto rounded-lg border border-edge bg-bg/70 p-2">
                  {allHosts.map((h) => {
                    const checked = selectedHostIds.includes(h.id);
                    return (
                      <button
                        key={h.id}
                        type="button"
                        onClick={() => toggleHostId(h.id)}
                        className={`rounded-md border px-2 py-1 text-[11px] transition-colors ${
                          checked
                            ? "border-white/30 bg-white/[0.12] text-white"
                            : "border-edge bg-panel text-weak hover:text-neutral-200"
                        }`}
                      >
                        {h.alias} <span className="font-mono text-[10px] opacity-70">{h.host}</span>
                      </button>
                    );
                  })}
                </div>
              </div>
            )}
            <div className="flex items-center gap-2 pt-2">
              <button
                type="button"
                disabled={saving || !name.trim()}
                onClick={() => void handleSave()}
                className="rounded-lg border border-white/15 bg-white/[0.1] px-3 py-1.5 text-xs font-medium text-neutral-100 hover:bg-white/[0.16] disabled:opacity-45"
              >
                {t("aiops.topoSave")}
              </button>
              <button
                type="button"
                onClick={() => setCreating(false)}
                className="rounded-lg border border-edge px-3 py-1.5 text-xs text-weak hover:text-neutral-200"
              >
                {t("aiops.cancel")}
              </button>
            </div>
          </div>
        ) : active ? (
          <div className="space-y-4">
            <div className="flex flex-wrap items-start justify-between gap-3 border-b border-edge pb-3">
              <div>
                <div className="flex flex-wrap items-center gap-2">
                  <h3 className="text-sm font-medium text-neutral-100">{active.name}</h3>
                  <span className="rounded border border-edge bg-bg px-1.5 py-0.5 font-mono text-[10px] text-weak">
                    {active.env.toUpperCase()}
                  </span>
                  <span
                    className={`rounded px-1.5 py-0.5 text-[10px] ${
                      active.confirmed
                        ? "border border-ok/30 bg-ok/10 text-ok"
                        : "border border-warn/30 bg-warn/10 text-warn"
                    }`}
                  >
                    {active.confirmed ? t("aiops.topoConfirmed") : t("aiops.topoCandidate")}
                  </span>
                  {active.tags.includes("project-memory") && (
                    <span className="rounded border border-edge bg-bg px-1.5 py-0.5 text-[10px] text-neutral-300">
                      {t("aiops.topoFromProjectMemory")}
                    </span>
                  )}
                </div>
                {active.description && <p className="mt-1 text-xs text-weak">{active.description}</p>}
              </div>
              <div className="flex items-center gap-2">
                {!active.confirmed && (
                  <button
                    type="button"
                    onClick={() => void handleConfirmCandidate(active)}
                    className="inline-flex items-center gap-1 rounded-lg border border-ok/35 bg-ok/10 px-2.5 py-1 text-xs text-ok hover:bg-ok/20"
                  >
                    <Check size={12} />
                    <span>{t("aiops.topoConfirmEdge")}</span>
                  </button>
                )}
                <button
                  type="button"
                  onClick={() => onTriageService(active.name)}
                  className="inline-flex items-center gap-1 rounded-lg border border-white/15 bg-white/[0.08] px-2.5 py-1 text-xs text-neutral-100 hover:bg-white/[0.14]"
                >
                  <Activity size={12} />
                  <span>{t("aiops.topoTriageService")}</span>
                </button>
                {!active.id.startsWith("auto-") && (
                  <button
                    type="button"
                    onClick={() => setDeletingTopo(active)}
                    aria-label={t("aiops.topoDelete")}
                    className="rounded-lg border border-edge p-1.5 text-weak hover:border-danger/40 hover:text-danger"
                  >
                    <Trash2 size={12} />
                  </button>
                )}
              </div>
            </div>

            <TopologySvgGraph service={active} triageReport={triageReport} />

            <div className="grid grid-cols-1 gap-2 md:grid-cols-2">
              {active.edges.map((edge) => {
                const h = resolveEdgeTargetHealth(edge, triageReport);
                return (
                  <div
                    key={edge.id}
                    className={`flex items-center justify-between gap-2 rounded-lg border px-3 py-2.5 ${
                      h === "critical"
                        ? "border-danger/35 bg-danger/[0.05]"
                        : h === "warning"
                          ? "border-warn/35 bg-warn/[0.05]"
                          : "border-edge bg-bg/80"
                    }`}
                  >
                    <div className="min-w-0">
                      <div className="flex items-center gap-1.5 text-xs text-neutral-200">
                        {iconForKind(edge.targetKind)}
                        <span className="truncate font-medium">{edge.targetLabel}</span>
                      </div>
                      <div className="mt-0.5 flex items-center gap-1.5 font-mono text-[10px] text-weak">
                        <span>{edge.sourceLabel}</span>
                        <span>→ {edge.relation} →</span>
                        <span>{edge.targetKind}</span>
                      </div>
                    </div>
                    {!active.id.startsWith("auto-") && (
                      <button
                        type="button"
                        onClick={() => void handleToggleEdge(edge.id, !edge.confirmed)}
                        className={`shrink-0 rounded border px-2 py-0.5 text-[10px] transition-colors ${
                          edge.confirmed
                            ? "border-ok/30 bg-ok/10 text-ok hover:bg-ok/20"
                            : "border-edge text-weak hover:border-white/20 hover:text-neutral-200"
                        }`}
                      >
                        {edge.confirmed ? t("aiops.topoConfirmed") : t("aiops.topoConfirmEdge")}
                      </button>
                    )}
                  </div>
                );
              })}
            </div>
          </div>
        ) : (
          <div className="ui-empty-state flex h-full min-h-[260px] flex-col items-center justify-center gap-3 text-center">
            <Network size={20} className="text-neutral-500" />
            <p className="text-xs text-weak">{t("aiops.topoEmpty")}</p>
            <button
              type="button"
              onClick={() => setCreating(true)}
              className="inline-flex items-center gap-1.5 rounded-lg border border-white/15 bg-white/[0.08] px-3 py-1.5 text-xs font-medium text-neutral-100 hover:bg-white/[0.14]"
            >
              <Plus size={12} />
              <span>{t("aiops.topoNew")}</span>
            </button>
          </div>
        )}
      </div>
      {deletingTopo && (
        <ConfirmDialog
          title={t("aiops.topoDelete")}
          message={`${t("aiops.topoDelete")}「${deletingTopo.name}」？`}
          confirmLabel={t("aiops.topoDelete")}
          cancelLabel={t("aiops.cancel")}
          onCancel={() => setDeletingTopo(null)}
          onConfirm={() => {
            const id = deletingTopo.id;
            setDeletingTopo(null);
            void handleDelete(id);
          }}
        />
      )}
    </div>
  );
}
