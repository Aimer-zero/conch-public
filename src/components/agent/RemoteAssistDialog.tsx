import { listen } from "@tauri-apps/api/event";
import { AlertTriangle, Cable, Check, Copy, KeyRound, Loader2, Power, Square, Unplug } from "lucide-react";
import { useEffect, useMemo, useRef, useState } from "react";
import { errMsg } from "../../lib/error";
import { useI18n } from "../../lib/i18n";
import { ipc } from "../../lib/ipc";
import type {
  RemoteAssistApprovalNotice,
  RemoteAssistApproveMode,
  RemoteAssistIdentity,
  RemoteAssistLocalRelayStatus,
  RemoteAssistStatus,
} from "../../lib/types";
import { Select } from "../Select";
import { PageHeader } from "../ui/PageHeader";

import { APPROVE_OPTIONS } from "./assist/assistApprovalOptions";
import { AssistConnectedSession } from "./assist/AssistConnectedSession";
import { AssistProbeOptions } from "./assist/AssistProbeOptions";
import { AssistRelayGuide } from "./assist/AssistSetupGuides";
import type { ProbeNodeRole, ProbeTargetOs } from "./assist/probeCommands";
import {
  formatRemaining,
  formatTtlFlag,
  isNonLocalInsecureWs,
  isSavedExternalRelayUrl,
  readSavedRelayUrl,
  saveRelayUrl,
} from "./assist/probeCommands";
import { CustomerShare } from "./assist/CustomerShare";
import { diagnosticInvite, useCustomerShare } from "./assist/share";
import { useAssistCopy } from "./assist/useAssistCopy";
import { useProbeInvitation } from "./assist/useProbeInvitation";
import { resolveClusterNodes } from "./remoteAssistParsers";
export { buildProbeJoinCommand, formatTtlFlag, isNonLocalInsecureWs } from "./assist/probeCommands";
export type { ProbeJoinCommandOptions, ProbeNodeRole, ProbeTargetOs } from "./assist/probeCommands";

export interface RemoteAssistDialogProps {
  status: RemoteAssistStatus | null;
  onStatusChange: (status: RemoteAssistStatus) => void;
  onStartAgent: (status: RemoteAssistStatus) => void;
  onOpenWorkbench?: (status: RemoteAssistStatus) => void;
  onDirectSsh?: () => void;
  directHostLabel?: string;
  onClose: () => void;
}

const IDLE_DIALOG_TABS = [
  { id: "connect", labelKey: "assist.tab.connect" },
  { id: "customer", labelKey: "share.tab" },
  { id: "relay", labelKey: "assist.tab.relay" },
] as const;

type IdleDialogTab = (typeof IDLE_DIALOG_TABS)[number]["id"];
type RelaySetupSubTab = "serverless" | "baremetal" | "docker";
type RelayMode = "builtin" | "external";
export function RemoteAssistDialog({
  status,
  onStatusChange,
  onStartAgent,
  onOpenWorkbench,
  onDirectSsh,
  directHostLabel,
  onClose,
}: RemoteAssistDialogProps) {
  const { t } = useI18n();
  const { copiedKey, handleCopy } = useAssistCopy();

  const [relaySetupTab, setRelaySetupTab] = useState<RelaySetupSubTab>("serverless");
  const [dialogTab, setDialogTab] = useState<IdleDialogTab>("connect");
  const customer = useCustomerShare();
  useEffect(() => {
    if (customer.active) setDialogTab("customer");
  }, [customer.active]);
  const [relayMode, setRelayMode] = useState<RelayMode>(() => {
    const saved = readSavedRelayUrl();
    if (isSavedExternalRelayUrl(saved)) return "external";
    return "builtin";
  });
  const userPickedRelayModeRef = useRef(false);

  const [localRelay, setLocalRelay] = useState<RemoteAssistLocalRelayStatus | null>(null);
  const [bindLan, setBindLan] = useState(false);
  const [relayBusy, setRelayBusy] = useState(false);

  const [relayUrl, setRelayUrl] = useState<string>(() => {
    const saved = readSavedRelayUrl();
    if (saved) return saved;
    if (status?.relayUrl && isSavedExternalRelayUrl(status.relayUrl)) return status.relayUrl;
    return "";
  });
  const [authToken, setAuthToken] = useState("");
  const [ttlSecs, setTtlSecs] = useState<number>(() => status?.ttlSecs || 3600);
  const [localApproveMode, setLocalApproveMode] = useState<RemoteAssistApproveMode>(
    () => status?.localApproveMode ?? "readonly-auto",
  );
  const [allowMultiProbe, setAllowMultiProbe] = useState<boolean>(() =>
    Boolean(status?.pairingCode && status.allowMultiProbe),
  );
  const [allowInsecureWs, setAllowInsecureWs] = useState(false);

  const [identity, setIdentity] = useState<RemoteAssistIdentity | null>(null);
  const [submitting, setSubmitting] = useState(false);
  const [disconnecting, setDisconnecting] = useState(false);
  const [formError, setFormError] = useState<string | null>(null);
  const [nowMs, setNowMs] = useState(() => Date.now());
  const [approvalNotice, setApprovalNotice] = useState<RemoteAssistApprovalNotice | null>(null);

  const effectiveState = status?.state ?? "idle";
  const needsInsecureConfirm = useMemo(() => isNonLocalInsecureWs(relayUrl), [relayUrl]);
  const controllerPublicKey = status?.controllerPublicKey || identity?.publicKey || null;
  const controllerFingerprint = status?.controllerFingerprint || identity?.fingerprint || null;

  useEffect(() => {
    if (status?.localApproveMode) {
      setLocalApproveMode(status.localApproveMode);
    }
  }, [status?.localApproveMode]);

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
    if (!status && typeof ipc.remoteAssistStatus === "function") {
      void ipc
        .remoteAssistStatus()
        ?.then?.((fresh) => {
          if (!disposed && fresh) onStatusChange(fresh);
        })
        .catch?.(() => {});
    }
    if (typeof ipc.remoteAssistLocalRelayStatus === "function") {
      void ipc
        .remoteAssistLocalRelayStatus()
        ?.then?.((st) => {
          if (!disposed && st) {
            setLocalRelay(st);
            setBindLan(Boolean(st.bindLan));
            if (st.running && !userPickedRelayModeRef.current) {
              setRelayMode("builtin");
            }
          }
        })
        .catch?.(() => {});
    }
    const approvalSub = listen<RemoteAssistApprovalNotice>("remote-assist-approval", ({ payload }) => {
      if (!disposed && payload) setApprovalNotice(payload);
    });
    const localRelaySub = listen<RemoteAssistLocalRelayStatus>("remote-assist-local-relay", ({ payload }) => {
      if (!disposed && payload) {
        setLocalRelay(payload);
        setBindLan(Boolean(payload.bindLan));
      }
    });
    void approvalSub.catch?.(() => {});
    void localRelaySub.catch?.(() => {});
    return () => {
      disposed = true;
      void approvalSub.then?.(
        (off) => off(),
        () => {},
      );
      void localRelaySub.then?.(
        (off) => off(),
        () => {},
      );
    };
  }, []);

  useEffect(() => {
    if (effectiveState !== "waiting" || !status?.expiresAtMs) return;
    setNowMs(Date.now());
    const timer = window.setInterval(() => setNowMs(Date.now()), 1000);
    return () => window.clearInterval(timer);
  }, [effectiveState, status?.expiresAtMs]);

  useEffect(() => {
    if (relayMode !== "builtin" || !localRelay?.running || !localRelay.bindLan || relayBusy || submitting)
      return;
    let disposed = false;
    const refresh = async () => {
      try {
        const fresh = await ipc.remoteAssistLocalRelayStatus();
        if (!disposed && fresh) setLocalRelay(fresh);
      } catch {
        /* Preserve the last status while IPC is temporarily unavailable. */
      }
    };
    const timer = window.setInterval(() => void refresh(), 5000);
    window.addEventListener("online", refresh);
    window.addEventListener("focus", refresh);
    return () => {
      disposed = true;
      window.clearInterval(timer);
      window.removeEventListener("online", refresh);
      window.removeEventListener("focus", refresh);
    };
  }, [relayMode, localRelay?.running, localRelay?.bindLan, relayBusy, submitting]);

  const invitation = useProbeInvitation({
    status,
    onStatusChange,
    localRelay,
    relayUrl,
    localApproveMode,
    ttlSecs,
    allowMultiProbe,
    controllerPublicKey,
    onLocalRelayChange: (relay) => {
      setLocalRelay(relay);
      setBindLan(relay.bindLan);
    },
    setFormError,
  });
  const {
    targetOs,
    setTargetOs,
    nodeRole,
    setNodeRole,
    osOptions,
    roleOptions,
    probeCommand,
    windowsKitButton,
    kitChoices,
    savedFile,
    helperButtons,
  } = invitation;
  const kitTitleKey =
    targetOs === "windows"
      ? "assist.windowsKitTitle"
      : targetOs === "macos"
        ? "assist.macosKitTitle"
        : "assist.linuxKitTitle";
  const kitStep2Key =
    targetOs === "windows"
      ? "assist.kitStep2"
      : targetOs === "macos"
        ? "assist.macosKitStep2"
        : "assist.linuxKitStep2";
  const clusterNodes = useMemo(() => resolveClusterNodes(status, t("assist.unknownHost")), [status, t]);

  const handleStartLocalRelay = async (lanOverride?: boolean) => {
    if (typeof ipc.remoteAssistLocalRelayStart !== "function") return null;
    setFormError(null);
    setRelayBusy(true);
    try {
      const next = await ipc.remoteAssistLocalRelayStart({
        bindLan: lanOverride !== undefined ? lanOverride : bindLan,
      });
      setLocalRelay(next);
      setBindLan(Boolean(next.bindLan));
      return next;
    } catch (error) {
      setFormError(errMsg(error));
      return null;
    } finally {
      setRelayBusy(false);
    }
  };

  const handleStopLocalRelay = async () => {
    if (typeof ipc.remoteAssistLocalRelayStop !== "function") return;
    setFormError(null);
    setRelayBusy(true);
    try {
      const next = await ipc.remoteAssistLocalRelayStop();
      setLocalRelay(next);
    } catch (error) {
      setFormError(errMsg(error));
    } finally {
      setRelayBusy(false);
    }
  };

  const handleToggleBindLan = async (checked: boolean) => {
    setBindLan(checked);
    if (localRelay?.running) {
      await handleStartLocalRelay(checked);
    }
  };

  const handleCreate = async (event: React.FormEvent) => {
    event.preventDefault();
    setFormError(null);

    if (relayMode === "builtin") {
      setSubmitting(true);
      try {
        if (typeof ipc.remoteAssistLocalRelayStart !== "function") {
          setFormError(t("assist.relayUrlRequired"));
          return;
        }
        // Reuse the listener while refreshing addresses after Wi-Fi / hotspot changes.
        const activeRelay = await ipc.remoteAssistLocalRelayStart({ bindLan });
        setLocalRelay(activeRelay);
        setBindLan(Boolean(activeRelay.bindLan));
        const targetWsUrl = activeRelay.bindLan ? activeRelay.lanUrls[0] : activeRelay.wsUrl;
        if (!targetWsUrl) throw new Error(t("assist.noLanAddress"));
        const next = await ipc.remoteAssistCreate({
          relayUrl: targetWsUrl,
          authToken: null,
          ttlSecs,
          localApproveMode,
          allowInsecureWs: isNonLocalInsecureWs(targetWsUrl),
          allowMultiProbe,
        });
        onStatusChange(next);
      } catch (error) {
        setFormError(errMsg(error));
      } finally {
        setSubmitting(false);
      }
      return;
    }

    const trimmed = relayUrl.trim();
    if (!trimmed || !/^wss?:\/\//i.test(trimmed)) {
      setFormError(t("assist.relayUrlRequired"));
      return;
    }
    if (needsInsecureConfirm && !allowInsecureWs) {
      setFormError(t("assist.insecureWsRequired"));
      return;
    }
    setSubmitting(true);
    saveRelayUrl(trimmed);
    try {
      const next = await ipc.remoteAssistCreate({
        relayUrl: trimmed,
        authToken: authToken.trim() || null,
        ttlSecs,
        localApproveMode,
        allowInsecureWs: needsInsecureConfirm ? allowInsecureWs : false,
        allowMultiProbe,
      });
      onStatusChange(next);
    } catch (error) {
      setFormError(errMsg(error));
    } finally {
      setSubmitting(false);
    }
  };

  const handleDisconnect = async () => {
    setFormError(null);
    setDisconnecting(true);
    try {
      const next = await ipc.remoteAssistDisconnect();
      setApprovalNotice(null);
      onStatusChange(next);
    } catch (error) {
      setFormError(errMsg(error));
    } finally {
      setDisconnecting(false);
    }
  };

  const statusPill = (() => {
    if (customer.active) {
      const connected = customer.status?.phase === "connected";
      return {
        dot: connected ? "bg-ok" : "bg-warn",
        cls: connected ? "border-ok/30 bg-ok/10 text-ok" : "border-warn/30 bg-warn/10 text-warn",
        label: t(
          connected
            ? customer.status?.allowProposals
              ? "share.reviewing"
              : "share.readOnly"
            : "assist.statusConnecting",
        ),
      };
    }
    if (effectiveState === "connected") {
      return {
        dot: "bg-ok",
        cls: "border-ok/30 bg-ok/10 text-ok",
        label: t("assist.statusConnected", { host: status?.hostname || t("assist.unknownHost") }),
      };
    }
    if (effectiveState === "waiting" || effectiveState === "connecting") {
      return {
        dot: "bg-warn",
        cls: "border-warn/30 bg-warn/10 text-warn",
        label: effectiveState === "connecting" ? t("assist.statusConnecting") : t("assist.statusWaiting"),
      };
    }
    if (effectiveState === "error") {
      return {
        dot: "bg-danger",
        cls: "border-danger/30 bg-danger/10 text-danger",
        label: t("assist.statusError"),
      };
    }
    return {
      dot: "bg-neutral-500",
      cls: "border-edge bg-bg text-weak",
      label: effectiveState === "closed" ? t("assist.statusClosed") : t("assist.statusIdle"),
    };
  })();

  const displayedError = formError || (effectiveState !== "connected" ? status?.lastError : null);
  const remaining = formatRemaining(status?.expiresAtMs ?? null, nowMs);
  const pendingTool =
    status?.pendingApprovalTool || (approvalNotice?.status === "pending" ? approvalNotice.tool : null);

  const renderBuiltinRelayControls = () => (
    <div data-testid="builtin-relay-panel" className="mt-2 space-y-2 border-l-2 border-edge py-1 pl-4">
      <div className="flex flex-wrap items-center gap-x-5 gap-y-2">
        <label className="flex cursor-pointer items-center gap-2 text-[11.5px] text-neutral-200">
          <input
            type="checkbox"
            checked={bindLan}
            disabled={relayBusy}
            onChange={(event) => void handleToggleBindLan(event.target.checked)}
            className="conch-switch"
          />
          <span>{t("assist.builtinLanToggle")}</span>
        </label>
        <div className="ml-auto flex min-w-0 items-center gap-2">
          {localRelay?.running && localRelay.wsUrl && (
            <span className="truncate font-mono text-[11px] text-neutral-100">
              {t("assist.builtinRunning", { url: localRelay.wsUrl })}
            </span>
          )}
          <button
            type="button"
            disabled={relayBusy}
            onClick={() => void (localRelay?.running ? handleStopLocalRelay() : handleStartLocalRelay())}
            className="ui-btn ui-btn-secondary ui-btn-sm shrink-0"
          >
            {relayBusy ? (
              <Loader2 size={11} className="animate-spin" aria-hidden="true" />
            ) : localRelay?.running ? (
              <Square size={11} aria-hidden="true" />
            ) : (
              <Power size={11} aria-hidden="true" />
            )}
            <span>
              {localRelay?.running
                ? t(relayBusy ? "assist.builtinStopping" : "assist.builtinStop")
                : t(relayBusy ? "assist.builtinStarting" : "assist.builtinStart")}
            </span>
          </button>
        </div>
      </div>
      {localRelay?.running && localRelay.bindLan && localRelay.lanUrls.length > 0 && (
        <div className="flex flex-wrap items-center gap-1.5 border-t border-edge/70 pt-2.5">
          <span className="text-[10.5px] text-weak">{t("assist.builtinLanUrlsLabel")}</span>
          {localRelay.lanUrls.map((lanUrl) => (
            <button
              key={lanUrl}
              type="button"
              onClick={() => void handleCopy(lanUrl, "lanUrl")}
              className="ui-btn ui-btn-secondary ui-btn-sm font-mono text-[10.5px]"
            >
              <span>{lanUrl}</span>
              {copiedKey === "lanUrl" ? (
                <Check size={10} className="text-ok" aria-hidden="true" />
              ) : (
                <Copy size={10} className="text-weak" aria-hidden="true" />
              )}
            </button>
          ))}
        </div>
      )}
    </div>
  );

  const controllerIdentity =
    controllerFingerprint || controllerPublicKey ? (
      <div className="flex min-w-0 items-center gap-1.5">
        <KeyRound size={12} className="shrink-0 text-neutral-400" aria-hidden="true" />
        {controllerFingerprint && (
          <span
            data-testid="remote-assist-fingerprint"
            title={t("assist.identityHint")}
            className="max-w-[190px] truncate rounded border border-edge bg-bg px-1.5 py-0.5 font-mono text-[10px] text-neutral-300"
          >
            {controllerFingerprint}
          </span>
        )}
        {controllerPublicKey && (
          <button
            type="button"
            onClick={() => void handleCopy(controllerPublicKey, "pubkey")}
            className="inline-flex shrink-0 items-center gap-1 rounded-md border border-edge bg-panel px-2 py-1 text-[11px] text-neutral-200 transition-colors hover:bg-raised"
          >
            {copiedKey === "pubkey" ? (
              <Check size={11} aria-hidden="true" />
            ) : (
              <Copy size={11} aria-hidden="true" />
            )}
            <span>{copiedKey === "pubkey" ? t("assist.identityCopied") : t("assist.identityCopy")}</span>
          </button>
        )}
      </div>
    ) : null;

  const showSetupTabs = !status || (effectiveState !== "waiting" && effectiveState !== "connected");

  return (
    <main
      data-testid="remote-assist-page"
      aria-label={t("assist.dialogAria")}
      className="ops-workspace flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden bg-bg text-xs text-neutral-100"
    >
      {/* Top Workspace Header (shared PageHeader, matches RemoteAssistWorkbench & SettingsPage) */}
      <PageHeader
        title={t("assist.title")}
        icon={<Cable size={14} />}
        onBack={() => {
          if (effectiveState === "connected" && status && onOpenWorkbench) {
            onOpenWorkbench(status);
          } else {
            onClose();
          }
        }}
        backLabel={t("assistWb.backToWorkspace")}
        status={
          <span
            className={`inline-flex shrink-0 items-center gap-1.5 rounded-full border px-2.5 py-0.5 text-[11px] ${statusPill.cls}`}
          >
            <span className={`h-1.5 w-1.5 rounded-full ${statusPill.dot}`} aria-hidden="true" />
            <span className="max-w-[200px] truncate">{statusPill.label}</span>
          </span>
        }
        tabs={
          showSetupTabs ? (
            <div role="tablist" aria-label={t("assist.tabsAria")} className="ui-header-tabs">
              {IDLE_DIALOG_TABS.map(({ id, labelKey }) => {
                const active = dialogTab === id;
                return (
                  <button
                    key={id}
                    type="button"
                    role="tab"
                    aria-selected={active}
                    disabled={customer.active && id !== "customer"}
                    onClick={() => setDialogTab(id)}
                    className="ui-header-tab"
                  >
                    <span>{t(labelKey)}</span>
                  </button>
                );
              })}
            </div>
          ) : undefined
        }
        actions={showSetupTabs || dialogTab === "customer" ? undefined : controllerIdentity}
      />

      {/* Body */}
      {effectiveState === "waiting" && status ? (
        <div className="min-h-0 flex-1 overflow-y-auto px-6 py-5">
          <div className="mx-auto w-full max-w-3xl space-y-4">
            {/* Pairing code card */}
            <div className="flex flex-wrap items-center justify-between gap-3 rounded-lg border border-edge bg-panel px-4 py-3.5">
              <div className="space-y-1">
                <div className="flex items-center gap-2">
                  <span className="text-[11px] text-weak">{t("assist.pairingCodeLabel")}</span>
                  {(status.allowMultiProbe === true || clusterNodes.length > 1) && (
                    <span className="rounded border border-edge bg-panel px-1.5 py-0.5 text-[10px] text-neutral-300">
                      {t("assist.clusterModeBadge")}
                    </span>
                  )}
                </div>
                <div
                  data-testid="remote-assist-pairing-code"
                  className="select-all font-mono text-2xl font-semibold tracking-[0.22em] text-neutral-100"
                >
                  {status.pairingCode ?? "----"}
                </div>
                <span className="block text-[11px] text-weak">
                  {remaining
                    ? t("assist.expiresIn", { remaining })
                    : t("assist.ttlNote", { ttl: formatTtlFlag(status.ttlSecs) })}
                </span>
              </div>
              <button
                type="button"
                onClick={() => void handleCopy(status.pairingCode ?? "", "code")}
                disabled={!status.pairingCode}
                className="inline-flex items-center gap-1.5 rounded-md border border-edge bg-panel px-3 py-1.5 text-xs font-medium text-neutral-100 transition-colors hover:bg-raised disabled:opacity-40"
              >
                {copiedKey === "code" ? (
                  <Check size={13} aria-hidden="true" />
                ) : (
                  <Copy size={13} aria-hidden="true" />
                )}
                <span>{copiedKey === "code" ? t("assist.copied") : t("assist.copyCode")}</span>
              </button>
            </div>

            <section className="flex flex-wrap items-center justify-between gap-3 border-y border-edge py-4">
              <div className="min-w-56 flex-1">
                <h2 className="text-[13px] font-semibold">{t("share.inviteTitle")}</h2>
                {!diagnosticInvite(status) && (
                  <p className="mt-1 leading-5 text-weak">{t("share.needRelay")}</p>
                )}
              </div>
              {diagnosticInvite(status) && (
                <button
                  type="button"
                  onClick={() => void handleCopy(diagnosticInvite(status), "diagnostic")}
                  className="rounded-md bg-neutral-100 px-3 py-2 font-medium text-neutral-950"
                >
                  {t(copiedKey === "diagnostic" ? "assist.copied" : "share.copy")}
                </button>
              )}
            </section>
            {/* Standalone CLI and Windows helper */}
            <div className="space-y-3 rounded-lg border border-edge bg-panel p-4">
              <div className="space-y-1.5 border-b border-edge pb-3">
                <h3 className="text-xs font-medium text-neutral-100">{t(kitTitleKey)}</h3>
                <p className="text-[11px] leading-5 text-neutral-300">{t(kitStep2Key)}</p>
              </div>

              <div className="flex flex-wrap items-center justify-between gap-2">
                <div className="flex flex-wrap items-center gap-2">
                  <span className="text-xs font-medium text-neutral-200">
                    {t(targetOs === "windows" ? "assist.targetOsLabel" : "assist.joinCmdLabel")}
                  </span>
                </div>
                <div className="flex flex-wrap items-center gap-2">
                  {allowMultiProbe && (
                    <div className="w-36">
                      <Select
                        aria-label={t("assist.roleAria")}
                        value={nodeRole}
                        options={roleOptions}
                        onValueChange={(value) => setNodeRole(value as ProbeNodeRole)}
                        className="h-7 text-[11px]"
                      />
                    </div>
                  )}
                  <div className="w-28">
                    <Select
                      aria-label={t("assist.targetOsAria")}
                      value={targetOs}
                      options={osOptions}
                      onValueChange={(value) => setTargetOs(value as ProbeTargetOs)}
                      className="h-7 text-[11px]"
                    />
                  </div>
                  {windowsKitButton}
                </div>
              </div>
              {kitChoices}
              {savedFile}
              <details key={targetOs} open={targetOs !== "windows"} className="space-y-2">
                <summary className="cursor-pointer text-xs text-weak">{t("assist.manualCommand")}</summary>
                <button
                  type="button"
                  onClick={() => void handleCopy(probeCommand, "cmd")}
                  className="inline-flex items-center gap-1.5 rounded-md bg-neutral-100 px-3 py-1.5 text-xs font-medium text-bg transition-colors hover:bg-white"
                >
                  {copiedKey === "cmd" ? (
                    <Check size={13} aria-hidden="true" />
                  ) : (
                    <Copy size={13} aria-hidden="true" />
                  )}
                  <span>{copiedKey === "cmd" ? t("assist.copied") : t("assist.copyCmd")}</span>
                </button>
                <pre
                  data-testid="remote-assist-join-cmd"
                  title={controllerPublicKey && targetOs !== "windows" ? t("assist.trustKeyNote") : undefined}
                  className="max-h-28 overflow-x-auto overflow-y-auto whitespace-pre-wrap break-words rounded-md border border-edge bg-bg px-3 py-2 font-mono text-[11px] leading-relaxed text-neutral-200 select-text"
                >
                  {probeCommand}
                </pre>
              </details>
            </div>

            {/* Waiting live status */}
            <div
              role="status"
              className="flex items-center gap-2 rounded-lg border border-edge bg-bg px-3 py-2 text-xs text-neutral-300"
            >
              <Loader2 size={13} className="shrink-0 animate-spin text-warn" aria-hidden="true" />
              <span>{t("assist.waitingBanner")}</span>
            </div>

            {displayedError && (
              <p
                role="alert"
                className="rounded-md border border-danger/35 bg-danger/10 px-3 py-2 text-xs text-danger"
              >
                {displayedError}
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
                <span>{disconnecting ? t("assist.disconnecting") : t("assist.cancelSession")}</span>
              </button>
            </div>
          </div>
        </div>
      ) : effectiveState === "connected" && status ? (
        <AssistConnectedSession
          status={status}
          onStatusChange={onStatusChange}
          onStartAgent={onStartAgent}
          onOpenWorkbench={onOpenWorkbench}
          invitation={invitation}
          formError={formError}
          setFormError={setFormError}
          pendingTool={pendingTool}
          disconnecting={disconnecting}
          handleDisconnect={handleDisconnect}
        />
      ) : dialogTab === "customer" ? (
        <CustomerShare session={customer} />
      ) : (
        <form onSubmit={(event) => void handleCreate(event)} className="flex min-h-0 flex-1 flex-col">
          {/* TAB 1: CONNECT (Balanced 2-column Conch Workbench with Sticky Primary CTA) */}
          {dialogTab === "connect" && (
            <div className="flex min-h-0 flex-1 flex-col overflow-hidden">
              <div className="flex min-h-0 flex-1 flex-col overflow-y-auto lg:flex-row lg:overflow-hidden">
                {/* Left: Session Setup */}
                <div className="min-w-0 flex-1 px-5 pt-4 pb-5 xl:px-8 lg:overflow-y-auto">
                  <div className="w-full max-w-[760px]">
                    <div className="divide-y divide-edge">
                      <section className="pb-4">
                        <h2 className="mb-2 text-[13px] font-semibold text-neutral-100">
                          {t("assist.stepRelay")}
                        </h2>
                        <div
                          role="radiogroup"
                          aria-label={t("assist.stepRelay")}
                          className="flex flex-wrap gap-x-5"
                        >
                          {(["builtin", "external"] as const).map((mode) => (
                            <label key={mode} className="assist-option">
                              <input
                                type="radio"
                                name="relayMode"
                                value={mode}
                                checked={relayMode === mode}
                                onChange={() => {
                                  setRelayMode(mode);
                                  userPickedRelayModeRef.current = true;
                                  setFormError(null);
                                }}
                              />
                              <span>
                                {t(
                                  mode === "builtin" ? "assist.modeBuiltinTitle" : "assist.modeExternalTitle",
                                )}
                              </span>
                            </label>
                          ))}
                        </div>
                        {relayMode === "builtin" ? (
                          renderBuiltinRelayControls()
                        ) : (
                          <div className="mt-2 space-y-2 border-l-2 border-edge pl-4 py-1.5">
                            <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
                              <label className="block space-y-1.5">
                                <span className="block text-[11.5px] font-medium text-neutral-200">
                                  {t("assist.relayUrlLabel")}
                                </span>
                                <input
                                  type="text"
                                  value={relayUrl}
                                  onChange={(event) => {
                                    setRelayUrl(event.target.value);
                                    setFormError(null);
                                  }}
                                  placeholder={t("assist.relayUrlPlaceholder")}
                                  className="conch-input-glass h-8 w-full rounded-md px-2.5 font-mono text-xs text-neutral-100 placeholder:text-neutral-600 focus:border-white/25 focus:outline-none"
                                />
                              </label>

                              <label className="block space-y-1.5">
                                <span className="block text-[11.5px] font-medium text-neutral-200">
                                  {t("assist.authTokenLabel")}
                                </span>
                                <input
                                  type="password"
                                  autoComplete="off"
                                  value={authToken}
                                  onChange={(event) => setAuthToken(event.target.value)}
                                  placeholder={t("assist.authTokenPlaceholder")}
                                  className="conch-input-glass h-8 w-full rounded-md px-2.5 font-mono text-xs text-neutral-100 placeholder:text-neutral-600 focus:border-white/25 focus:outline-none"
                                />
                              </label>
                            </div>

                            {needsInsecureConfirm && (
                              <div className="space-y-2 rounded-lg border border-warn/35 bg-warn/10 p-2.5 text-[11px] text-warn">
                                <div className="flex items-start gap-1.5">
                                  <AlertTriangle size={13} className="mt-0.5 shrink-0" aria-hidden="true" />
                                  <span>{t("assist.insecureWsWarn")}</span>
                                </div>
                                <label className="flex cursor-pointer items-center gap-2 text-neutral-200">
                                  <input
                                    type="checkbox"
                                    checked={allowInsecureWs}
                                    onChange={(event) => {
                                      setAllowInsecureWs(event.target.checked);
                                      setFormError(null);
                                    }}
                                    className="conch-switch conch-switch-warn"
                                  />
                                  <span>{t("assist.allowInsecureWs")}</span>
                                </label>
                              </div>
                            )}

                            <div className="flex justify-end">
                              <button
                                type="button"
                                onClick={() => {
                                  setDialogTab("relay");
                                  setRelaySetupTab("baremetal");
                                }}
                                className="ui-btn ui-btn-ghost ui-btn-sm"
                              >
                                {t("assist.externalGuideLink")}
                              </button>
                            </div>
                          </div>
                        )}
                      </section>
                      <section className="py-4">
                        <h2 className="mb-2 text-[13px] font-semibold text-neutral-100">
                          {t("assist.stepSession")}
                        </h2>
                        <div
                          role="radiogroup"
                          aria-label={t("assist.approveModeAria")}
                          className="flex flex-wrap gap-x-5"
                        >
                          {APPROVE_OPTIONS.map((opt) => (
                            <label key={opt.value} className="assist-option">
                              <input
                                type="radio"
                                name="approval"
                                value={opt.value}
                                checked={localApproveMode === opt.value}
                                onChange={() => setLocalApproveMode(opt.value)}
                              />
                              <span
                                className={
                                  opt.value === "none" && localApproveMode === "none"
                                    ? "text-warn"
                                    : undefined
                                }
                              >
                                {t(opt.labelKey)}
                              </span>
                            </label>
                          ))}
                        </div>
                      </section>
                      <div className="py-3">
                        <AssistProbeOptions
                          invitation={invitation}
                          ttlSecs={ttlSecs}
                          setTtlSecs={setTtlSecs}
                          allowMultiProbe={allowMultiProbe}
                          setAllowMultiProbe={setAllowMultiProbe}
                        />
                      </div>
                    </div>
                  </div>
                </div>

                {/* Right: the same inspector column used on the host page */}
                <aside className="hm-inspector shrink-0 border-t border-white/[0.08] lg:w-[308px] lg:overflow-y-auto lg:border-t-0 lg:border-l">
                  <section className="px-5 pt-6 pb-5">
                    <h3 className="text-[12.5px] font-medium text-neutral-200">
                      {t("assistUi.quickPanelTitle")}
                    </h3>
                    {onDirectSsh && (
                      <div className="mt-3">
                        <button
                          type="button"
                          onClick={onDirectSsh}
                          className="ui-btn ui-btn-secondary w-full justify-center"
                        >
                          {directHostLabel
                            ? t("assist.openHostAgent", { host: directHostLabel })
                            : t("assist.connectSsh")}
                        </button>
                      </div>
                    )}
                    <details className="mt-3">
                      <summary className="cursor-pointer text-xs text-weak hover:text-neutral-100">
                        {t("assist.helperDownloads")}
                      </summary>
                      <div className="mt-2 flex flex-col gap-1.5 [&>button]:w-full [&>button]:justify-center">
                        {helperButtons}
                      </div>
                    </details>
                    {savedFile}
                  </section>

                  {(controllerFingerprint || controllerPublicKey) && (
                    <section className="border-t border-edge px-5 py-5">
                      <h3 className="text-[12.5px] font-medium text-neutral-200">
                        {t("assistUi.identityTitle")}
                      </h3>
                      {controllerFingerprint && (
                        <p
                          data-testid="remote-assist-fingerprint"
                          title={t("assist.identityHint")}
                          className="mt-3 flex items-center gap-2 font-mono text-[11.5px] break-all text-neutral-300 select-text"
                        >
                          <KeyRound size={12} className="shrink-0 text-weak" aria-hidden="true" />
                          {controllerFingerprint}
                        </p>
                      )}
                      {controllerPublicKey && (
                        <button
                          type="button"
                          onClick={() => void handleCopy(controllerPublicKey, "pubkey")}
                          className="ui-btn ui-btn-secondary ui-btn-sm mt-3 w-full justify-center"
                        >
                          {copiedKey === "pubkey" ? (
                            <Check size={11} className="text-ok" aria-hidden="true" />
                          ) : (
                            <Copy size={11} aria-hidden="true" />
                          )}
                          <span>
                            {copiedKey === "pubkey" ? t("assist.identityCopied") : t("assist.identityCopy")}
                          </span>
                        </button>
                      )}
                    </section>
                  )}
                </aside>
              </div>
              {/* Sticky Footer: Pairing Code CTA always reachable even on 760x520 */}
              <div className="flex shrink-0 flex-wrap items-center justify-between gap-2 border-t border-edge bg-sidebar px-5 py-2.5 xl:px-8">
                <div className="min-w-0 flex-1">
                  {displayedError && (
                    <p
                      role="alert"
                      className="rounded-md border border-danger/35 bg-danger/10 px-3 py-1.5 text-xs text-danger"
                    >
                      {displayedError}
                    </p>
                  )}
                </div>
                <button
                  type="submit"
                  disabled={submitting || relayBusy || effectiveState === "connecting"}
                  className="ui-btn ui-btn-primary shrink-0"
                >
                  {(submitting || effectiveState === "connecting") && (
                    <Loader2 size={13} className="animate-spin" aria-hidden="true" />
                  )}
                  <span>
                    {submitting || effectiveState === "connecting"
                      ? t("assist.creating")
                      : t("assist.createCta")}
                  </span>
                </button>
              </div>
            </div>
          )}

          {/* TAB 2: RELAY SETUP (Zero-Docker First) */}
          {dialogTab === "relay" && (
            <AssistRelayGuide
              relaySetupTab={relaySetupTab}
              setRelaySetupTab={setRelaySetupTab}
              controllerPublicKey={controllerPublicKey}
              localPort={localRelay?.port ?? 8787}
              controllerIdentity={controllerIdentity}
              relayControl={renderBuiltinRelayControls()}
              displayedError={displayedError}
              onBack={() => setDialogTab("connect")}
            />
          )}
        </form>
      )}
    </main>
  );
}
