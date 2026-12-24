import {
  AlertTriangle,
  Check,
  ChevronDown,
  ChevronRight,
  Copy,
  LayoutDashboard,
  Loader2,
  Plus,
  ShieldCheck,
  Unplug,
  UserMinus,
} from "lucide-react";
import { useMemo, useState } from "react";
import { errMsg } from "../../../lib/error";
import { useI18n } from "../../../lib/i18n";
import { ipc } from "../../../lib/ipc";
import type { RemoteAssistApproveMode, RemoteAssistStatus } from "../../../lib/types";
import { Select } from "../../Select";
import { resolveClusterNodes } from "../remoteAssistParsers";

import { APPROVE_OPTIONS } from "./assistApprovalOptions";
import type { ProbeNodeRole, ProbeTargetOs } from "./probeCommands";
import { useAssistCopy } from "./useAssistCopy";
import type { ProbeInvitation } from "./useProbeInvitation";
interface Props {
  status: RemoteAssistStatus;
  onStatusChange: (status: RemoteAssistStatus) => void;
  onStartAgent: (status: RemoteAssistStatus) => void;
  onOpenWorkbench?: (status: RemoteAssistStatus) => void;
  invitation: ProbeInvitation;
  formError: string | null;
  setFormError: (error: string | null) => void;
  pendingTool: string | null;
  disconnecting: boolean;
  handleDisconnect: () => Promise<void>;
}
export function AssistConnectedSession({
  status,
  onStatusChange,
  onStartAgent,
  onOpenWorkbench,
  invitation,
  formError,
  setFormError,
  pendingTool,
  disconnecting,
  handleDisconnect,
}: Props) {
  const { t } = useI18n();
  const { copiedKey, handleCopy } = useAssistCopy();
  const clusterNodes = useMemo(() => resolveClusterNodes(status, t("assist.unknownHost")), [status, t]);
  const {
    targetOs,
    setTargetOs,
    nodeRole,
    setNodeRole,
    nodeLabel,
    setNodeLabel,
    osOptions,
    roleOptions,
    probeCommand,
    windowsKitButton,
    kitChoices,
    savedFile,
  } = invitation;
  const [addNodeOpen, setAddNodeOpen] = useState(false);
  const [kickingPeerId, setKickingPeerId] = useState<number | null>(null);

  const [updatingApprove, setUpdatingApprove] = useState(false);
  const handleKickNode = async (peerId: number) => {
    if (typeof ipc.remoteAssistKickNode !== "function" || kickingPeerId !== null) return;
    setFormError(null);
    setKickingPeerId(peerId);
    try {
      const next = await ipc.remoteAssistKickNode(peerId);
      onStatusChange(next);
    } catch (error) {
      setFormError(errMsg(error));
    } finally {
      setKickingPeerId(null);
    }
  };

  const handleLiveApproveChange = async (mode: RemoteAssistApproveMode) => {
    if (updatingApprove || mode === status?.localApproveMode) return;
    setFormError(null);
    setUpdatingApprove(true);
    try {
      const next = await ipc.remoteAssistSetLocalApprove(mode);
      onStatusChange(next);
    } catch (error) {
      setFormError(errMsg(error));
    } finally {
      setUpdatingApprove(false);
    }
  };

  return (
    <div className="min-h-0 flex-1 overflow-y-auto px-6 py-5">
      <div className="mx-auto w-full max-w-3xl space-y-4">
        {/* Cluster Nodes Roster */}
        <div className="space-y-2 rounded-lg border border-edge bg-panel p-4">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div className="flex items-center gap-2">
              <span className="text-[11px] font-medium text-neutral-200">
                {t("assist.clusterNodesLabel", { count: clusterNodes.length })}
              </span>
              {(status.allowMultiProbe === true || clusterNodes.length > 1) && (
                <span className="rounded border border-edge bg-panel px-1.5 py-0.5 text-[10px] text-neutral-300">
                  {t("assist.clusterModeBadge")}
                </span>
              )}
            </div>
            <span className="text-[11px] text-weak">
              {t("assist.callCount", { count: status.callCount })}
            </span>
          </div>

          <div className="divide-y divide-edge rounded-md border border-edge bg-panel">
            {clusterNodes.map((node, idx) => (
              <div
                key={node.peerId}
                data-testid={`remote-assist-node-${node.peerId}`}
                className="flex flex-wrap items-center justify-between gap-2 px-3 py-2"
              >
                <div className="flex min-w-0 flex-wrap items-center gap-2">
                  <span className="h-2 w-2 shrink-0 rounded-full bg-ok" aria-hidden="true" />
                  <span className="truncate font-mono text-xs font-medium text-neutral-100">
                    {node.label || node.hostname}
                  </span>
                  {node.hostname && node.hostname !== node.label && (
                    <span className="truncate font-mono text-[10px] text-weak">{node.hostname}</span>
                  )}
                  <span className="rounded border border-edge bg-bg px-1.5 py-0.5 font-mono text-[10px] text-neutral-300">
                    {node.role || "node"}
                  </span>
                  {(node.os || node.arch) && (
                    <span className="rounded border border-edge bg-bg px-1.5 py-0.5 font-mono text-[10px] text-weak">
                      {[node.os, node.arch].filter(Boolean).join("/")}
                    </span>
                  )}
                  {node.probeVersion && (
                    <span className="font-mono text-[10px] text-weak">v{node.probeVersion}</span>
                  )}
                </div>

                <div className="flex flex-wrap items-center gap-1.5">
                  {node.hasDocker && (
                    <span className="rounded border border-edge bg-bg px-1.5 py-0.5 text-[10px] text-neutral-300">
                      {t("assist.capTagDocker")}
                    </span>
                  )}
                  {node.hasKube && (
                    <span className="rounded border border-edge bg-bg px-1.5 py-0.5 text-[10px] text-neutral-300">
                      {t("assist.capTagKube")}
                    </span>
                  )}
                  {node.dbAliases.length > 0 && (
                    <span className="rounded border border-edge bg-bg px-1.5 py-0.5 text-[10px] text-neutral-300">
                      {t("assist.capTagDb", { count: node.dbAliases.length })}
                    </span>
                  )}
                  {node.logDirs.length > 0 && (
                    <span className="rounded border border-edge bg-bg px-1.5 py-0.5 text-[10px] text-neutral-300">
                      {t("assist.capTagLog")}
                    </span>
                  )}
                  {node.hasSshTargets && (
                    <span className="rounded border border-edge bg-bg px-1.5 py-0.5 text-[10px] text-neutral-300">
                      {t("assist.capTagSsh")}
                    </span>
                  )}
                  {node.lastRttMs != null && (
                    <span className="font-mono text-[10px] text-weak">{node.lastRttMs}ms</span>
                  )}
                  {node.sasCode && (
                    <span
                      data-testid={idx === 0 ? "remote-assist-sas" : `remote-assist-sas-${node.peerId}`}
                      title={t("assist.sasTitle")}
                      className="inline-flex items-center gap-1 rounded-md border border-neutral-500/70 bg-raised px-1.5 py-0.5 font-mono text-[10px] font-medium text-neutral-100"
                    >
                      <ShieldCheck size={11} className="shrink-0 text-neutral-300" aria-hidden="true" />
                      <span>
                        {t("assist.sasLabel")} {node.sasCode}
                      </span>
                    </span>
                  )}
                  {clusterNodes.length > 1 && (
                    <button
                      type="button"
                      disabled={kickingPeerId === node.peerId}
                      onClick={() => void handleKickNode(node.peerId)}
                      title={t("assist.kickNodeTitle")}
                      aria-label={t("assist.kickNodeAria", { label: node.label || node.hostname })}
                      className="rounded-md p-1 text-weak transition-colors hover:bg-danger/10 hover:text-danger disabled:opacity-40"
                    >
                      <UserMinus size={12} aria-hidden="true" />
                    </button>
                  )}
                </div>
              </div>
            ))}
          </div>

          {/* Expandable Add Another Node strip */}
          {(status.allowMultiProbe === true || clusterNodes.length > 1) && status.pairingCode && (
            <div className="rounded-md border border-edge bg-sidebar">
              <button
                type="button"
                onClick={() => setAddNodeOpen((prev) => !prev)}
                className="flex w-full items-center justify-between gap-2 px-3 py-2 text-left text-[11px] font-medium text-neutral-200 transition-colors hover:bg-raised"
              >
                <span className="flex items-center gap-1.5">
                  <Plus size={12} aria-hidden="true" />
                  <span>{t("assist.addMoreNodes")}</span>
                  <span className="font-mono text-[10px] text-weak">{status.pairingCode}</span>
                </span>
                {addNodeOpen ? (
                  <ChevronDown size={13} className="text-weak" aria-hidden="true" />
                ) : (
                  <ChevronRight size={13} className="text-weak" aria-hidden="true" />
                )}
              </button>
              {addNodeOpen && (
                <div className="space-y-2 border-t border-edge p-3">
                  <div className="grid grid-cols-1 gap-2 sm:grid-cols-3">
                    <Select
                      aria-label={t("assist.roleAria")}
                      value={nodeRole}
                      options={roleOptions}
                      onValueChange={(value) => setNodeRole(value as ProbeNodeRole)}
                      className="h-7 text-[11px]"
                    />
                    <input
                      type="text"
                      value={nodeLabel}
                      onChange={(event) => setNodeLabel(event.target.value)}
                      placeholder={t("assist.nodeLabelPlaceholder")}
                      className="h-7 rounded-md border border-edge bg-bg px-2 font-mono text-[11px] text-neutral-100 placeholder:text-neutral-600 focus:border-neutral-400 focus:outline-none"
                    />
                    <Select
                      aria-label={t("assist.targetOsAria")}
                      value={targetOs}
                      options={osOptions}
                      onValueChange={(value) => setTargetOs(value as ProbeTargetOs)}
                      className="h-7 text-[11px]"
                    />
                  </div>
                  {windowsKitButton}
                  {kitChoices}
                  {savedFile}
                  {formError && (
                    <p role="alert" className="text-xs text-danger">
                      {formError}
                    </p>
                  )}
                  <details open={targetOs !== "windows"} className="space-y-2">
                    <summary className="cursor-pointer text-xs text-weak">
                      {t("assist.manualCommand")}
                    </summary>
                    <pre
                      data-testid="remote-assist-add-node-cmd"
                      className="max-h-24 overflow-x-auto overflow-y-auto whitespace-pre-wrap break-words rounded-md border border-edge bg-bg px-2.5 py-2 font-mono text-[11px] leading-relaxed text-neutral-200 select-text"
                    >
                      {probeCommand}
                    </pre>
                  </details>
                  <div className="flex items-center justify-end gap-2">
                    <button
                      type="button"
                      onClick={() => void handleCopy(status.pairingCode ?? "", "code")}
                      className="inline-flex items-center gap-1 rounded-md border border-edge bg-panel px-2.5 py-1 text-[11px] text-neutral-200 transition-colors hover:bg-raised"
                    >
                      {copiedKey === "code" ? (
                        <Check size={12} aria-hidden="true" />
                      ) : (
                        <Copy size={12} aria-hidden="true" />
                      )}
                      <span>{copiedKey === "code" ? t("assist.copied") : t("assist.copyCode")}</span>
                    </button>
                    <button
                      type="button"
                      onClick={() => void handleCopy(probeCommand, "cmd")}
                      className="inline-flex items-center gap-1 rounded-md bg-neutral-100 px-2.5 py-1 text-[11px] font-medium text-bg transition-colors hover:bg-white"
                    >
                      {copiedKey === "cmd" ? (
                        <Check size={12} aria-hidden="true" />
                      ) : (
                        <Copy size={12} aria-hidden="true" />
                      )}
                      <span>{copiedKey === "cmd" ? t("assist.copied") : t("assist.copyCmd")}</span>
                    </button>
                  </div>
                </div>
              )}
            </div>
          )}
        </div>

        {/* Live Approval Mode switcher */}
        <div className="space-y-2 rounded-lg border border-edge bg-sidebar p-3">
          <span className="block text-[11px] font-medium text-neutral-200">
            {t("assist.liveApproveLabel")}
          </span>
          <div
            role="radiogroup"
            aria-label={t("assist.approveModeAria")}
            className="grid grid-cols-3 gap-1.5"
          >
            {APPROVE_OPTIONS.map((opt) => {
              const selected = status.localApproveMode === opt.value;
              return (
                <button
                  key={opt.value}
                  type="button"
                  role="radio"
                  aria-checked={selected}
                  disabled={updatingApprove}
                  onClick={() => void handleLiveApproveChange(opt.value)}
                  className={`rounded-md border px-2.5 py-1.5 text-left transition-colors disabled:opacity-50 ${
                    selected
                      ? "border-neutral-400 bg-raised text-neutral-100"
                      : "border-edge bg-bg text-weak hover:border-neutral-600 hover:text-neutral-200"
                  }`}
                >
                  <span className="block text-xs font-medium">{t(opt.labelKey)}</span>
                </button>
              );
            })}
          </div>
          {status.probeApproveMode === "every" && (
            <div
              role="status"
              className="flex items-start gap-1.5 rounded-md border border-warn/30 bg-warn/10 px-2.5 py-1.5 text-[11px] text-warn"
            >
              <AlertTriangle size={13} className="mt-0.5 shrink-0" aria-hidden="true" />
              <span>{t("assist.probeCeilingNotice")}</span>
            </div>
          )}
        </div>

        {/* Pending approval live bar */}
        {pendingTool && (
          <div
            role="status"
            className="flex items-center gap-2 rounded-lg border border-warn/35 bg-warn/10 px-3 py-2 text-xs text-warn"
          >
            <Loader2 size={13} className="shrink-0 animate-spin" aria-hidden="true" />
            <span>{t("assist.pendingApproval", { tool: pendingTool })}</span>
          </div>
        )}

        {/* Granted tools grid */}
        <div className="space-y-2 rounded-lg border border-edge bg-bg p-3">
          <span className="block text-[11px] font-medium text-neutral-200">
            {t("assist.grantedToolsLabel", { count: status.tools.length })}
          </span>
          {status.tools.length === 0 ? (
            <p className="text-[11px] text-weak">{t("assist.noTools")}</p>
          ) : (
            <div className="grid max-h-40 grid-cols-1 gap-1.5 overflow-y-auto pr-0.5 sm:grid-cols-2">
              {status.tools.map((tool) => (
                <div key={tool.name} className="rounded-md border border-edge bg-panel px-2.5 py-1.5">
                  <div className="flex items-center justify-between gap-2">
                    <span className="truncate font-mono text-[11px] font-medium text-neutral-100">
                      mcp__assist__{tool.name}
                    </span>
                    <span
                      className={`shrink-0 rounded px-1.5 py-0.5 text-[10px] ${
                        tool.readOnly
                          ? "border border-edge bg-bg text-neutral-300"
                          : "border border-warn/30 bg-warn/10 text-warn"
                      }`}
                    >
                      {tool.readOnly ? t("assist.tagReadOnly") : t("assist.tagControlled")}
                    </span>
                  </div>
                  <p className="mt-0.5 line-clamp-2 text-[11px] leading-4 text-weak">{tool.description}</p>
                </div>
              ))}
            </div>
          )}
        </div>

        {formError && (
          <p
            role="alert"
            className="rounded-md border border-danger/35 bg-danger/10 px-3 py-2 text-xs text-danger"
          >
            {formError}
          </p>
        )}

        <div className="flex flex-wrap items-center justify-between gap-2 pt-1">
          <button
            type="button"
            onClick={() => void handleDisconnect()}
            disabled={disconnecting}
            className="inline-flex items-center gap-1.5 rounded-md border border-danger/40 bg-panel px-3 py-1.5 text-xs font-medium text-danger transition-colors hover:bg-danger/10 disabled:opacity-40"
          >
            <Unplug size={13} aria-hidden="true" />
            <span>
              {disconnecting
                ? t("assist.disconnecting")
                : clusterNodes.length > 1
                  ? t("assist.disconnectAll")
                  : t("assist.disconnect")}
            </span>
          </button>
          <div className="flex items-center gap-2">
            <button
              type="button"
              onClick={() => onOpenWorkbench?.(status)}
              className="inline-flex items-center gap-1.5 rounded-md border border-edge bg-panel px-3 py-1.5 text-xs font-medium text-neutral-100 transition-colors hover:bg-raised"
            >
              <LayoutDashboard size={13} aria-hidden="true" />
              <span>{t("assist.openWorkbench")}</span>
            </button>
            <button
              type="button"
              onClick={() => onStartAgent(status)}
              className="inline-flex items-center gap-1.5 rounded-md bg-neutral-100 px-3.5 py-1.5 text-xs font-medium text-bg transition-colors hover:bg-white"
            >
              <span>{t("assist.startAgent")}</span>
            </button>
          </div>
        </div>
      </div>
    </div>
  );
}
