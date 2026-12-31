import { listen } from "@tauri-apps/api/event";
import {
  Activity,
  Bot,
  Box,
  Cable,
  Cpu,
  Database,
  FileText,
  Layers,
  Loader2,
  Plus,
  ServerCog,
  ShieldCheck,
  Terminal,
  Unplug,
} from "lucide-react";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { errMsg } from "../../lib/error";
import { useI18n } from "../../lib/i18n";
import { ipc } from "../../lib/ipc";
import type {
  RemoteAssistApprovalNotice,
  RemoteAssistApproveMode,
  RemoteAssistIdentity,
  RemoteAssistNodeInfo,
  RemoteAssistStatus,
} from "../../lib/types";
import { PageHeader } from "../ui/PageHeader";
import { SharedDiagnostics } from "./assist/SharedDiagnostics";
import { AssistClusterPanel } from "./assist/AssistClusterPanel";
import { AssistDatabasePanel } from "./assist/AssistDatabasePanel";
import { AssistDockerPanel } from "./assist/AssistDockerPanel";
import { AssistHostPanel } from "./assist/AssistHostPanel";
import { AssistKubernetesPanel } from "./assist/AssistKubernetesPanel";
import { AssistLogsPanel } from "./assist/AssistLogsPanel";
import { AssistServicesPanel } from "./assist/AssistServicesPanel";
import { assistNodeKey } from "./assist/request";
import { RemoteAssistDesktop } from "./RemoteAssistDesktop";
import { parseHostMetricRow, resolveClusterNodes, type ParsedHostMetricRow } from "./remoteAssistParsers";

export interface RemoteAssistWorkbenchProps {
  status: RemoteAssistStatus;
  onStatusChange: (next: RemoteAssistStatus) => void;
  onClose: () => void;
  onOpenPairing: () => void;
  onAskAi: (prompt: string) => void;
}

type WorkbenchTab = "desktop" | "cluster" | "services" | "docker" | "kube" | "db" | "logs" | "host";
const APPROVE_MODES: Array<{ value: RemoteAssistApproveMode; labelKey: string }> = [
  { value: "none", labelKey: "assist.approve.none" },
  { value: "readonly-auto", labelKey: "assist.approve.readonlyAuto" },
  { value: "every", labelKey: "assist.approve.every" },
];

const WORKBENCH_TABS: Array<{ id: WorkbenchTab; labelKey: string; Icon: typeof Activity }> = [
  { id: "desktop", labelKey: "assistDesktop.tab", Icon: Terminal },
  { id: "cluster", labelKey: "assistWb.tab.cluster", Icon: Activity },
  { id: "services", labelKey: "assistWb.tab.services", Icon: ServerCog },
  { id: "docker", labelKey: "assistWb.tab.docker", Icon: Box },
  { id: "kube", labelKey: "assistWb.tab.kube", Icon: Layers },
  { id: "db", labelKey: "assistWb.tab.db", Icon: Database },
  { id: "logs", labelKey: "assistWb.tab.logs", Icon: FileText },
  { id: "host", labelKey: "assistWb.tab.host", Icon: Cpu },
];

export function RemoteAssistWorkbench(props: RemoteAssistWorkbenchProps) {
  return <AssistWorkbenchSession key={props.status.roomId} {...props} />;
}

function AssistWorkbenchSession({
  status,
  onStatusChange,
  onClose,
  onOpenPairing,
  onAskAi,
}: RemoteAssistWorkbenchProps) {
  const { t } = useI18n();

  const nodes = useMemo(() => resolveClusterNodes(status, t("assist.unknownHost")), [status, t]);

  const allShared =
    nodes.length > 0 &&
    nodes.every((node) => node.tools.some((tool) => tool.name === "probe_shared_resources"));
  const [activeTab, setActiveTab] = useState<WorkbenchTab>(() =>
    nodes.length === 1 && nodes[0].tools.some((tool) => tool.name === "probe_desktop_windows")
      ? "desktop"
      : "cluster",
  );
  const [selectedNodeId, setSelectedNodeId] = useState<number | "all">(() =>
    nodes.length > 1 ? "all" : (nodes[0]?.peerId ?? "all"),
  );
  const [identity, setIdentity] = useState<RemoteAssistIdentity | null>(null);
  const [approvalNotice, setApprovalNotice] = useState<RemoteAssistApprovalNotice | null>(null);
  const [sharingBusy, setSharingBusy] = useState(false);
  const [sharingError, setSharingError] = useState("");
  const [updatingApprove, setUpdatingApprove] = useState(false);
  const [disconnecting, setDisconnecting] = useState(false);
  const [busyTool, setBusyTool] = useState<string | null>(null);

  // Cluster & Net state
  const [metricsRows, setMetricsRows] = useState<ParsedHostMetricRow[]>([]);
  const [metricsLoading, setMetricsLoading] = useState(false);
  const [metricsError, setMetricsError] = useState<string | null>(null);
  const userApproved = status.localApproveMode === "every";
  const externalDisabled =
    sharingBusy || updatingApprove || userApproved || status.state !== "connected" || !status.roomId;
  const proposalsAvailable = nodes.some((node) =>
    node.tools.some((tool) => tool.name === "probe_shared_propose_exec" && tool.readOnly === false),
  );

  // Keep selectedNodeId valid when nodes change
  useEffect(() => {
    if (allShared && (selectedNodeId === "all" || !nodes.some((node) => node.peerId === selectedNodeId))) {
      setSelectedNodeId(nodes[0].peerId);
    } else if (selectedNodeId !== "all" && !nodes.some((n) => n.peerId === selectedNodeId)) {
      setSelectedNodeId(nodes.length > 1 ? "all" : (nodes[0]?.peerId ?? "all"));
    }
  }, [allShared, nodes, selectedNodeId]);

  useEffect(() => {
    let disposed = false;
    if (typeof ipc.remoteAssistIdentity === "function") {
      void ipc
        .remoteAssistIdentity()
        ?.then?.((id) => {
          if (!disposed && id?.publicKey) setIdentity(id);
        })
        .catch?.(() => {});
    }
    const sub = listen<RemoteAssistApprovalNotice>("remote-assist-approval", ({ payload }) => {
      if (!disposed && payload) setApprovalNotice(payload);
    });
    void sub.catch?.(() => {});
    return () => {
      disposed = true;
      void sub.then?.(
        (off) => off(),
        () => {},
      );
    };
  }, []);

  const selectedNode: RemoteAssistNodeInfo | null = useMemo(() => {
    if (selectedNodeId === "all") return null;
    return nodes.find((n) => n.peerId === selectedNodeId) ?? null;
  }, [nodes, selectedNodeId]);
  useEffect(() => {
    if (selectedNode?.tools.some((tool) => tool.name === "probe_shared_resources") && activeTab !== "cluster")
      setActiveTab("cluster");
    if (activeTab === "desktop" && !selectedNode?.tools.some((tool) => tool.name === "probe_desktop_windows"))
      setActiveTab("cluster");
  }, [activeTab, selectedNode]);

  const sharedNode = selectedNode?.tools.some((tool) => tool.name === "probe_shared_resources")
    ? selectedNode
    : null;

  const dockerNode = useMemo(() => {
    if (selectedNode) return selectedNode.hasDocker ? selectedNode : null;
    return nodes.find((n) => n.hasDocker) ?? null;
  }, [nodes, selectedNode]);

  const kubeNode = useMemo(() => {
    if (selectedNode) return selectedNode.hasKube ? selectedNode : null;
    return nodes.find((n) => n.hasKube) ?? null;
  }, [nodes, selectedNode]);

  const dbNode = useMemo(() => {
    if (selectedNode) return selectedNode.dbAliases.length > 0 ? selectedNode : null;
    return nodes.find((n) => n.dbAliases.length > 0) ?? null;
  }, [nodes, selectedNode]);

  const sshNode = useMemo(() => {
    if (selectedNode) return selectedNode.hasSshTargets ? selectedNode : null;
    return nodes.find((n) => n.hasSshTargets) ?? null;
  }, [nodes, selectedNode]);

  const logEligibleNodes = useMemo(() => {
    if (selectedNode) return selectedNode.logDirs.length > 0 ? [selectedNode] : [];
    return nodes.filter((n) => n.logDirs.length > 0);
  }, [nodes, selectedNode]);

  const hostNode = useMemo(() => selectedNode ?? nodes[0] ?? null, [nodes, selectedNode]);
  const servicesNode = hostNode;
  const selectionKey = JSON.stringify([selectedNodeId, nodes.map(assistNodeKey)]);

  const pendingCalls = useRef(new Map<symbol, string>());
  const withBusyTool = useCallback(async <T,>(name: string, run: () => Promise<T>) => {
    const request = Symbol();
    pendingCalls.current.set(request, name);
    setBusyTool(name);
    try {
      return await run();
    } finally {
      pendingCalls.current.delete(request);
      setBusyTool(Array.from(pendingCalls.current.values()).pop() ?? null);
    }
  }, []);
  const callNode = useCallback(
    async (
      peerId: number | null | undefined,
      toolName: string,
      args: Record<string, unknown>,
      approved = false,
    ) => withBusyTool(toolName, () => ipc.remoteAssistCallNode(peerId, toolName, args, approved)),
    [withBusyTool],
  );

  const fanout = useCallback(
    async (
      peerIds: number[] | null | undefined,
      toolName: string,
      args: Record<string, unknown>,
      approved = false,
    ) => withBusyTool(toolName, () => ipc.remoteAssistFanout(peerIds, toolName, args, approved)),
    [withBusyTool],
  );

  const metricsRequest = useRef(0);
  const clusterKey = JSON.stringify(nodes.map(assistNodeKey));

  // Cluster Health Matrix loader
  const loadClusterMetrics = useCallback(
    async (approved: boolean) => {
      if (typeof ipc.remoteAssistFanout !== "function") return;
      const request = ++metricsRequest.current;
      setMetricsLoading(true);
      setMetricsError(null);
      try {
        const res = await fanout(null, "probe_host_metrics", {}, approved);
        if (request === metricsRequest.current) setMetricsRows((res ?? []).map(parseHostMetricRow));
      } catch (error) {
        if (request === metricsRequest.current) setMetricsError(errMsg(error));
      } finally {
        if (request === metricsRequest.current) setMetricsLoading(false);
      }
    },
    [fanout],
  );

  const supportsHostMetrics = nodes.some(
    (n) => n.tools.length === 0 || n.tools.some((tool) => tool.name === "probe_host_metrics"),
  );
  useEffect(() => {
    setMetricsRows([]);
    if (supportsHostMetrics) void loadClusterMetrics(false);
    return () => {
      metricsRequest.current++;
    };
  }, [clusterKey, loadClusterMetrics, supportsHostMetrics]);

  // Header controls
  const handleApproveSwitch = async (mode: RemoteAssistApproveMode) => {
    if (sharingBusy || updatingApprove || mode === status.localApproveMode) return;
    setSharingError("");
    setUpdatingApprove(true);
    try {
      const next = await ipc.remoteAssistSetLocalApprove(mode);
      onStatusChange(next);
    } finally {
      setUpdatingApprove(false);
    }
  };

  const toggleExternalAccess = async (setting: "share" | "control" | "proposals") => {
    if (externalDisabled || !status.roomId) return;
    setSharingBusy(true);
    setSharingError("");
    try {
      const next = await ipc.remoteAssistSetExternalMcp(
        status.roomId,
        setting !== "share" || !status.externalMcpShare,
        setting === "control" ? !status.externalMcpControl : undefined,
        setting === "proposals" ? !status.externalMcpProposals : undefined,
      );
      onStatusChange(next);
    } catch (error) {
      setSharingError(errMsg(error));
    } finally {
      setSharingBusy(false);
    }
  };

  const handleDisconnect = async () => {
    setDisconnecting(true);
    try {
      const next = await ipc.remoteAssistDisconnect();
      onStatusChange(next);
    } finally {
      setDisconnecting(false);
    }
  };

  // Computed metrics anomaly map for node strip pills
  const anomalyByPeer = useMemo(() => {
    const map = new Map<number, ParsedHostMetricRow["severity"]>();
    for (const row of metricsRows) {
      map.set(row.peerId, row.severity);
    }
    return map;
  }, [metricsRows]);

  const rttByPeer = useMemo(() => {
    const map = new Map<number, number>();
    for (const row of metricsRows) {
      if (row.durationMs > 0) map.set(row.peerId, row.durationMs);
    }
    return map;
  }, [metricsRows]);

  const fingerprint = status.controllerFingerprint || identity?.fingerprint || null;
  const anyNodeEveryApprove = nodes.some((n) => n.probeApproveMode === "every");
  const pendingApprovalTool =
    status.pendingApprovalTool ||
    nodes.find((n) => n.pendingApprovalTool)?.pendingApprovalTool ||
    (approvalNotice?.status === "pending" ? approvalNotice.tool : null) ||
    (busyTool && anyNodeEveryApprove ? busyTool : null);

  const buildClusterAiPrompt = () => {
    if (sharedNode) return t("share.prompt", { node: sharedNode.peerId });
    const lines =
      metricsRows.length > 0
        ? metricsRows.map((r) =>
            r.ok
              ? `- ${r.label} (${r.role}, ${r.hostname}): CPU=${r.cpuPct ?? "?"}%, Mem=${r.memPct ?? "?"}% (${r.memUsedMb ?? "?"}/${r.memTotalMb ?? "?"}MB), Load=${r.load1m ?? "?"}/${r.load5m ?? "?"}/${r.load15m ?? "?"}, Disk=${r.topDisk ? `${r.topDisk.mount} ${r.topDisk.pct}%` : "-"}, Severity=${r.severity}`
              : `- ${r.label} (${r.role}): ERROR ${r.error}`,
          )
        : nodes.map((n) => `- ${n.label} (${n.role}, ${n.hostname}, ${n.os}/${n.arch})`);
    return t("assistWb.prompt.cluster", { summary: lines.join("\n") });
  };

  return (
    <div
      data-testid="remote-assist-workbench"
      className="flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden bg-bg text-xs text-neutral-100"
    >
      {/* Top Header Bar (shared PageHeader) */}
      <PageHeader
        className="flex-wrap gap-y-1 py-1 [&>div:first-child]:shrink-0 [&>div:last-child]:max-w-full [&>div:last-child]:overflow-x-auto"
        title={t("assistWb.title")}
        icon={<Cable size={14} />}
        onBack={onClose}
        backLabel={t("assistWb.backToWorkspace")}
        status={
          <span className="flex items-center gap-2">
            {fingerprint && (
              <span
                title={fingerprint}
                className="hidden items-center gap-1 rounded-md border border-edge bg-bg px-2 py-0.5 font-mono text-[10px] text-neutral-300 xl:inline-flex"
              >
                <ShieldCheck size={12} className="shrink-0 text-neutral-300" aria-hidden="true" />
                <span className="max-w-[130px] truncate">{fingerprint}</span>
              </span>
            )}
            <span className="inline-flex shrink-0 items-center gap-1.5 whitespace-nowrap rounded-md border border-ok/30 bg-ok/10 px-2 py-0.5 text-[11px] text-ok">
              <span className="h-1.5 w-1.5 rounded-full bg-ok" aria-hidden="true" />
              <span>{t("assistWb.nodeCount", { count: nodes.length })}</span>
            </span>
          </span>
        }
        actions={
          <>
            {/* Inline approval mode segmented control */}
            <div role="radiogroup" aria-label={t("assist.approveModeAria")} className="ui-segmented">
              {APPROVE_MODES.map((opt) => {
                const selected = status.localApproveMode === opt.value;
                return (
                  <button
                    key={opt.value}
                    type="button"
                    role="radio"
                    aria-checked={selected}
                    data-active={selected}
                    disabled={updatingApprove || sharingBusy}
                    onClick={() => void handleApproveSwitch(opt.value)}
                    className="ui-segmented-item"
                  >
                    {t(opt.labelKey)}
                  </button>
                );
              })}
            </div>

            <button type="button" onClick={onOpenPairing} className="ui-btn ui-btn-secondary">
              <Plus size={13} aria-hidden="true" />
              <span>{t("assistWb.addNode")}</span>
            </button>

            <button
              type="button"
              onClick={() => onAskAi(buildClusterAiPrompt())}
              className="ui-btn ui-btn-primary"
            >
              <Bot size={13} aria-hidden="true" />
              <span>{t(sharedNode ? "share.ask" : "assistWb.askAiCluster")}</span>
            </button>

            <button
              type="button"
              disabled={disconnecting}
              onClick={() => void handleDisconnect()}
              className="ui-btn ui-btn-danger"
            >
              <Unplug size={13} aria-hidden="true" />
              <span>{t("assistWb.disconnect")}</span>
            </button>
          </>
        }
      />

      {/* Live Remote Approval Banner */}
      {pendingApprovalTool && (
        <div
          role="status"
          className="flex shrink-0 items-center gap-2 border-b border-warn/30 bg-warn/10 px-4 py-1.5 text-[11px] text-warn"
        >
          <Loader2 size={12} className="shrink-0 animate-spin" aria-hidden="true" />
          <span>{t("assistWb.waitingRemoteApproval", { tool: pendingApprovalTool })}</span>
        </div>
      )}

      {/* Cluster Node Selector Strip */}
      <div className="flex shrink-0 flex-col gap-1.5 border-b border-edge bg-bg px-4 py-2">
        <div className="flex items-center gap-1.5 overflow-x-auto">
          {!allShared && (
            <button
              type="button"
              onClick={() => setSelectedNodeId("all")}
              className={`inline-flex shrink-0 items-center gap-1.5 rounded-md border px-2.5 py-1 text-[11px] transition-colors ${
                selectedNodeId === "all"
                  ? "border-neutral-400 bg-raised font-medium text-neutral-100"
                  : "border-edge bg-panel text-weak hover:text-neutral-200"
              }`}
            >
              <span>{t("assistWb.allNodes", { count: nodes.length })}</span>
            </button>
          )}

          {nodes.map((node) => {
            const active = selectedNodeId === node.peerId;
            const sev = anomalyByPeer.get(node.peerId);
            const rtt = node.lastRttMs ?? rttByPeer.get(node.peerId) ?? null;
            const dotCls =
              sev === "anomaly" || sev === "error" ? "bg-danger" : sev === "warn" ? "bg-warn" : "bg-ok";
            return (
              <button
                key={node.peerId}
                type="button"
                title={`SAS: ${node.sasCode || "-"} · ${node.hostname} · ${node.os}/${node.arch}`}
                onClick={() => setSelectedNodeId(node.peerId)}
                className={`inline-flex shrink-0 items-center gap-1.5 rounded-md border px-2.5 py-1 text-[11px] transition-colors ${
                  active
                    ? "border-neutral-400 bg-raised font-medium text-neutral-100"
                    : "border-edge bg-panel text-neutral-300 hover:border-neutral-600 hover:text-neutral-100"
                }`}
              >
                <span className={`h-1.5 w-1.5 shrink-0 rounded-full ${dotCls}`} aria-hidden="true" />
                <span className="font-mono">{node.label || node.hostname}</span>
                <span className="rounded border border-edge bg-bg px-1 py-0 text-[10px] text-weak">
                  {node.tools.some((tool) => tool.name === "probe_shared_resources")
                    ? t("share.peer", { id: node.peerId })
                    : node.role || "node"}
                </span>
                {rtt != null && <span className="font-mono text-[10px] text-weak">{rtt}ms</span>}
              </button>
            );
          })}
          <button
            type="button"
            aria-pressed={Boolean(status.externalMcpShare)}
            disabled={externalDisabled}
            onClick={() => void toggleExternalAccess("share")}
            title={t("assistWb.externalHint")}
            className="ml-auto inline-flex shrink-0 items-center gap-1.5 rounded-md border border-edge bg-panel px-2.5 py-1 text-[11px] text-neutral-300 hover:bg-raised aria-pressed:border-ok/40 aria-pressed:text-ok disabled:opacity-50"
          >
            <Bot size={13} aria-hidden="true" />
            {t(
              status.externalMcpControl
                ? "assistDesktop.externalShared"
                : status.externalMcpShare
                  ? "assistWb.externalOn"
                  : "assistWb.externalOff",
            )}
          </button>
          {proposalsAvailable && (
            <button
              type="button"
              aria-pressed={Boolean(status.externalMcpProposals)}
              disabled={externalDisabled || !status.externalMcpShare}
              title={t("assistWb.proposalHint")}
              onClick={() => void toggleExternalAccess("proposals")}
              className="inline-flex shrink-0 items-center gap-1.5 rounded-md border border-edge bg-panel px-2.5 py-1 text-[11px] text-neutral-300 hover:bg-raised aria-pressed:border-warn/40 aria-pressed:text-warn disabled:opacity-50"
            >
              <ShieldCheck size={13} aria-hidden="true" />
              {t(status.externalMcpProposals ? "assistWb.proposalsOn" : "assistWb.proposalsOff")}
            </button>
          )}
          {nodes.some((node) => node.tools.some((tool) => tool.name === "probe_desktop_action")) && (
            <button
              type="button"
              aria-pressed={Boolean(status.externalMcpControl)}
              disabled={externalDisabled}
              title={t("assistDesktop.controlHint")}
              className="inline-flex shrink-0 items-center gap-1.5 rounded-md border border-edge bg-panel px-2.5 py-1 text-[11px] text-neutral-300 hover:bg-raised aria-pressed:border-warn/40 aria-pressed:text-warn disabled:opacity-50"
              onClick={() => void toggleExternalAccess("control")}
            >
              <Bot size={13} />
              {t(status.externalMcpControl ? "assistDesktop.controlOn" : "assistDesktop.controlOff")}
            </button>
          )}
        </div>
        {userApproved && <p className="text-[11px] text-weak">{t("assistWb.externalEvery")}</p>}
        {sharingError && (
          <div role="alert" className="text-xs text-danger">
            {sharingError}
          </div>
        )}

        {/* Single-node quick capability summary */}
        {selectedNode && (
          <div className="flex flex-wrap items-center gap-2 text-[10px] text-weak">
            <span className="font-mono text-neutral-300">{selectedNode.hostname}</span>
            {(selectedNode.os || selectedNode.arch) && (
              <span className="font-mono">
                {[selectedNode.os, selectedNode.arch].filter(Boolean).join("/")}
              </span>
            )}
            {selectedNode.sasCode && <span className="font-mono">SAS {selectedNode.sasCode}</span>}
            {selectedNode.hasDocker && (
              <span className="rounded border border-edge bg-panel px-1.5 py-0.5 text-neutral-300">
                {t("assist.capTagDocker")}
              </span>
            )}
            {selectedNode.hasKube && (
              <span className="rounded border border-edge bg-panel px-1.5 py-0.5 text-neutral-300">
                {t("assist.capTagKube")}
              </span>
            )}
            {selectedNode.dbAliases.length > 0 && (
              <span className="rounded border border-edge bg-panel px-1.5 py-0.5 font-mono text-neutral-300">
                DB: {selectedNode.dbAliases.map((d) => d.alias).join(", ")}
              </span>
            )}
            {selectedNode.logDirs.length > 0 && (
              <span className="rounded border border-edge bg-panel px-1.5 py-0.5 font-mono text-neutral-300">
                Logs: {selectedNode.logDirs.join(", ")}
              </span>
            )}
            {selectedNode.hasSshTargets && (
              <span className="rounded border border-edge bg-panel px-1.5 py-0.5 text-neutral-300">
                {t("assist.capTagSsh")}
              </span>
            )}
          </div>
        )}
      </div>

      {/* 7 Flat Underline Tabs */}
      <div
        role="tablist"
        aria-label={t("assistWb.title")}
        className="flex shrink-0 items-center gap-1 overflow-x-auto border-b border-edge bg-sidebar px-4"
      >
        {WORKBENCH_TABS.filter((tab) =>
          sharedNode
            ? tab.id === "cluster"
            : tab.id !== "desktop" ||
              selectedNode?.tools.some((tool) => tool.name === "probe_desktop_windows"),
        ).map(({ id, labelKey, Icon }) => {
          const active = activeTab === id;
          return (
            <button
              key={id}
              type="button"
              role="tab"
              aria-selected={active}
              onClick={() => setActiveTab(id)}
              className={`inline-flex shrink-0 items-center gap-1.5 border-b-2 px-3 py-2 text-xs transition-colors ${
                active
                  ? "border-neutral-100 font-medium text-neutral-100"
                  : "border-transparent text-weak hover:text-neutral-200"
              }`}
            >
              <Icon size={13} aria-hidden="true" />
              <span>{t(sharedNode ? "share.diagnostics" : labelKey)}</span>
            </button>
          );
        })}
      </div>

      {/* Main Tab Body */}
      <div className="flex min-h-0 flex-1 flex-col overflow-hidden">
        {!sharedNode && activeTab === "desktop" && selectedNode && (
          <RemoteAssistDesktop
            key={assistNodeKey(selectedNode)}
            peerId={selectedNode.peerId}
            onAskAi={onAskAi}
          />
        )}
        {sharedNode && (
          <SharedDiagnostics
            key={assistNodeKey(sharedNode)}
            node={sharedNode}
            call={callNode}
            every={userApproved || sharedNode.probeApproveMode === "every"}
          />
        )}
        {/* TAB 1: CLUSTER & NET */}
        <AssistClusterPanel
          key={"cluster:" + selectionKey}
          active={!sharedNode && activeTab === "cluster"}
          nodes={nodes}
          selectedNode={selectedNode}
          sshNode={sshNode}
          metricsRows={metricsRows}
          metricsLoading={metricsLoading}
          metricsError={metricsError}
          loadClusterMetrics={loadClusterMetrics}
          buildClusterAiPrompt={buildClusterAiPrompt}
          callNode={callNode}
          userApproved={userApproved}
          onAskAi={onAskAi}
          onSelectHost={(peerId) => {
            setSelectedNodeId(peerId);
            setActiveTab("host");
          }}
        />
        {/* TAB 2: SERVICES & PROCESSES (ZERO-DOCKER) */}
        {servicesNode && (
          <AssistServicesPanel
            key={"services:" + assistNodeKey(servicesNode)}
            active={activeTab === "services"}
            callNode={callNode}
            userApproved={userApproved}
            onAskAi={onAskAi}
            servicesNode={servicesNode}
          />
        )}
        {/* TAB 3: DOCKER */}
        <AssistDockerPanel
          key={"docker:" + assistNodeKey(dockerNode)}
          active={activeTab === "docker"}
          callNode={callNode}
          userApproved={userApproved}
          onAskAi={onAskAi}
          dockerNode={dockerNode}
          setActiveTab={setActiveTab}
        />
        {/* TAB 4: KUBERNETES */}
        <AssistKubernetesPanel
          key={"kubernetes:" + assistNodeKey(kubeNode)}
          active={activeTab === "kube"}
          callNode={callNode}
          userApproved={userApproved}
          onAskAi={onAskAi}
          kubeNode={kubeNode}
        />
        {/* TAB 5: MYSQL / DATABASE */}
        <AssistDatabasePanel
          key={"database:" + assistNodeKey(dbNode)}
          active={activeTab === "db"}
          callNode={callNode}
          userApproved={userApproved}
          onAskAi={onAskAi}
          dbNode={dbNode}
        />
        {/* TAB 6: CROSS-NODE LOGS */}
        <AssistLogsPanel
          key={"logs:" + selectionKey}
          active={activeTab === "logs"}
          callNode={callNode}
          userApproved={userApproved}
          onAskAi={onAskAi}
          selectedNode={selectedNode}
          logEligibleNodes={logEligibleNodes}
          fanout={fanout}
        />
        {/* TAB 7: HOST DETAILS */}
        <AssistHostPanel
          key={"host:" + assistNodeKey(hostNode)}
          active={activeTab === "host"}
          callNode={callNode}
          userApproved={userApproved}
          onAskAi={onAskAi}
          hostNode={hostNode}
        />
      </div>
    </div>
  );
}
