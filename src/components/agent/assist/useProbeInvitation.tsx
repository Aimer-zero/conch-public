import { Download } from "lucide-react";
import { useEffect, useMemo, useState } from "react";
import { errMsg } from "../../../lib/error";
import { useI18n } from "../../../lib/i18n";
import { ipc } from "../../../lib/ipc";
import type {
  RemoteAssistApproveMode,
  RemoteAssistLocalRelayStatus,
  RemoteAssistStatus,
} from "../../../lib/types";

import {
  buildProbeJoinCommand,
  isLoopbackRelayUrl,
  isNonLocalInsecureWs,
  type ProbeNodeRole,
  type ProbeTargetOs,
} from "./probeCommands";

const HELPER_EXPORT_OSES: readonly ProbeTargetOs[] = ["windows", "macos", "linux"];

const SAVE_HELPER_KEY: Record<ProbeTargetOs, string> = {
  windows: "assist.saveHelper",
  macos: "assist.saveHelperMacos",
  linux: "assist.saveHelperLinux",
};

const SAVE_KIT_KEY: Record<ProbeTargetOs, string> = {
  windows: "assist.saveKit",
  macos: "assist.saveKitMacos",
  linux: "assist.saveKitLinux",
};
interface InvitationInput {
  status: RemoteAssistStatus | null;
  onStatusChange: (status: RemoteAssistStatus) => void;
  localRelay: RemoteAssistLocalRelayStatus | null;
  relayUrl: string;
  localApproveMode: RemoteAssistApproveMode;
  ttlSecs: number;
  allowMultiProbe: boolean;
  controllerPublicKey: string | null;
  onLocalRelayChange: (relay: RemoteAssistLocalRelayStatus) => void;
  setFormError: (error: string | null) => void;
}
export function useProbeInvitation({
  status,
  onStatusChange,
  localRelay,
  relayUrl,
  localApproveMode,
  ttlSecs,
  allowMultiProbe,
  controllerPublicKey,
  onLocalRelayChange,
  setFormError,
}: InvitationInput) {
  const { t } = useI18n();
  const effectiveState = status?.state ?? "idle";
  const [targetOs, setTargetOs] = useState<ProbeTargetOs>("windows");
  const [nodeRole, setNodeRole] = useState<ProbeNodeRole>("node");
  const [nodeLabel, setNodeLabel] = useState("");
  const [logDirs, setLogDirs] = useState("");
  const [dbEnvVar, setDbEnvVar] = useState("");
  const [sshTargets, setSshTargets] = useState("");
  const [enableDocker, setEnableDocker] = useState(false);
  const [enableKube, setEnableKube] = useState(false);
  const [exportingKit, setExportingKit] = useState(false);
  const [kitPath, setKitPath] = useState<string | null>(null);
  const [kitChoicesOpen, setKitChoicesOpen] = useState(false);
  useEffect(() => {
    setKitPath(null);
    setKitChoicesOpen(false);
  }, [status?.pairingCode, targetOs]);
  const osOptions = useMemo(
    () => [
      { value: "linux", label: t("assist.os.linux") },
      { value: "macos", label: t("assist.os.macos") },
      { value: "windows", label: t("assist.os.windows") },
    ],
    [t],
  );

  const roleOptions = useMemo(
    () => [
      { value: "node", label: t("assist.role.node") },
      { value: "app", label: t("assist.role.app") },
      { value: "db", label: t("assist.role.db") },
      { value: "cache", label: t("assist.role.cache") },
      { value: "gateway", label: t("assist.role.gateway") },
      { value: "k8s", label: t("assist.role.k8s") },
      { value: "bastion", label: t("assist.role.bastion") },
    ],
    [t],
  );

  // The relay hostname is signed in the handshake. The customer and controller must use the same address.
  const effectiveProbeRelayUrl = status?.relayUrl || localRelay?.wsUrl || relayUrl || "";
  const probeNeedsWsOptIn = isNonLocalInsecureWs(effectiveProbeRelayUrl);
  const localOnlyInvite = !effectiveProbeRelayUrl || isLoopbackRelayUrl(effectiveProbeRelayUrl);

  const probeCommand = useMemo(
    () =>
      buildProbeJoinCommand({
        os: targetOs,
        code: status?.pairingCode ?? "XXXX-XXXX",
        relayUrl: effectiveProbeRelayUrl,
        approveMode: status?.localApproveMode ?? localApproveMode,
        ttlSecs: status?.ttlSecs || ttlSecs,
        allowLogDirs: logDirs,
        enableDocker,
        enableKube,
        allowInsecureWs: probeNeedsWsOptIn,
        trustKey: controllerPublicKey ?? undefined,
        role: allowMultiProbe ? nodeRole : "node",
        label: allowMultiProbe ? nodeLabel : "",
        dbEnvVar,
        sshTargets,
        enableDesktop: true,
      }),
    [
      targetOs,
      status?.pairingCode,
      effectiveProbeRelayUrl,
      status?.localApproveMode,
      status?.ttlSecs,
      localApproveMode,
      ttlSecs,
      logDirs,
      enableDocker,
      enableKube,
      probeNeedsWsOptIn,
      controllerPublicKey,
      allowMultiProbe,
      nodeRole,
      nodeLabel,
      dbEnvVar,
      sshTargets,
    ],
  );

  const exportKit = async (kind: "invitation" | "lan" | "helper", osOverride?: ProbeTargetOs) => {
    if (exportingKit) return;
    const exportOs = osOverride ?? targetOs;
    setExportingKit(true);
    setFormError(null);
    setKitPath(null);
    const entries = (text: string) =>
      text
        .split(/[,\r\n]+/)
        .map((v) => v.trim())
        .filter(Boolean);
    try {
      if (kind === "helper") {
        setKitPath(
          exportOs === "windows"
            ? await ipc.exportWindowsAssistInvitation(null)
            : await ipc.exportWindowsAssistInvitation(null, exportOs),
        );
        return;
      }
      let room = status;
      if (kind === "lan") {
        const current = await ipc.remoteAssistStatus();
        if (current.state !== "waiting" || current.pairingCode !== room?.pairingCode) {
          onStatusChange(current);
          throw new Error(t("assist.inviteChanged"));
        }
        const lan = await ipc.remoteAssistLocalRelayStart({ bindLan: true });
        onLocalRelayChange(lan);
        const address = lan.lanUrls[0];
        if (!address) throw new Error(t("assist.noLanAddress"));
        room = await ipc.remoteAssistCreate({
          relayUrl: address,
          allowInsecureWs: true,
          ttlSecs: current.ttlSecs,
          localApproveMode: current.localApproveMode,
          allowMultiProbe: current.allowMultiProbe ?? false,
        });
        onStatusChange(room);
      }
      const key = room?.controllerPublicKey || controllerPublicKey;
      if (
        !room?.pairingCode ||
        !room.expiresAtMs ||
        !key ||
        !room.relayUrl ||
        isLoopbackRelayUrl(room.relayUrl)
      ) {
        throw new Error(t("assist.inviteIncomplete"));
      }
      const payload = {
        offerDesktop: exportOs !== "linux",
        version: 1,
        code: room.pairingCode,
        expiresAtMs: room.expiresAtMs,
        relay: room.relayUrl,
        ...(room.localApproveMode === "readonly-auto" ? { offerReadonlyAuto: true } : {}),
        trustKey: key,
        allowInsecureWs: isNonLocalInsecureWs(room.relayUrl),
        logDirs: entries(logDirs),
        dbEnv: entries(dbEnvVar),
        sshTargets: entries(sshTargets),
        docker: enableDocker,
        kube: enableKube,
        role: allowMultiProbe ? nodeRole : "node",
        label: allowMultiProbe ? nodeLabel : "",
      };
      const path =
        exportOs === "windows"
          ? await ipc.exportWindowsAssistInvitation(payload)
          : await ipc.exportWindowsAssistInvitation(payload, exportOs);
      setKitPath(path);
    } catch (error) {
      setFormError(errMsg(error));
    } finally {
      setExportingKit(false);
    }
  };

  const renderHelperButton = (os: ProbeTargetOs) => (
    <button
      key={os}
      type="button"
      onClick={() => void exportKit("helper", os)}
      disabled={exportingKit}
      className="ui-btn ui-btn-secondary"
    >
      <Download size={12} className="shrink-0 text-weak" aria-hidden="true" />
      <span>{t(SAVE_HELPER_KEY[os])}</span>
    </button>
  );
  const helperButton = renderHelperButton(targetOs);
  const helperButtons = HELPER_EXPORT_OSES.map((os) => renderHelperButton(os));
  const savedFile = kitPath && (
    <p role="status" className="break-all text-xs text-neutral-200">
      {t("assist.kitSaved", { path: kitPath })}
    </p>
  );
  const windowsKitButton = (
    <button
      type="button"
      disabled={exportingKit}
      onClick={() => (localOnlyInvite ? setKitChoicesOpen(true) : void exportKit("invitation"))}
      className="ui-btn ui-btn-primary"
    >
      {t(SAVE_KIT_KEY[targetOs])}
    </button>
  );
  const kitChoices = localOnlyInvite && kitChoicesOpen && (
    <div className="space-y-2 rounded-md border border-edge bg-sidebar p-3">
      <p className="text-xs leading-5 text-neutral-300">{t("assist.kitLoopback")}</p>
      <div className="flex flex-wrap gap-2">
        {effectiveState === "waiting" && (
          <button
            type="button"
            disabled={exportingKit}
            className="rounded-md border border-edge bg-panel px-3 py-1.5 text-xs text-neutral-200 hover:bg-raised"
            onClick={() => void exportKit("lan")}
          >
            {t("assist.lanAndSave")}
          </button>
        )}
        {helperButton}
      </div>
    </div>
  );

  const advancedSummaryChips = useMemo(() => {
    const chips: string[] = [t(`assist.os.${targetOs}`)];
    if (allowMultiProbe && nodeRole !== "node") chips.push(nodeRole);
    if (allowMultiProbe && nodeLabel.trim()) chips.push(nodeLabel.trim());
    if (logDirs.trim()) chips.push(t("assist.capTagLog"));
    if (enableDocker) chips.push(t("assist.capTagDocker"));
    if (enableKube) chips.push(t("assist.capTagKube"));
    if (dbEnvVar.trim()) chips.push("DB");
    if (sshTargets.trim()) chips.push(t("assist.capTagSsh"));
    return chips;
  }, [
    targetOs,
    allowMultiProbe,
    nodeRole,
    nodeLabel,
    logDirs,
    enableDocker,
    enableKube,
    dbEnvVar,
    sshTargets,
    t,
  ]);

  return {
    targetOs,
    setTargetOs,
    nodeRole,
    setNodeRole,
    nodeLabel,
    setNodeLabel,
    logDirs,
    setLogDirs,
    dbEnvVar,
    setDbEnvVar,
    sshTargets,
    setSshTargets,
    enableDocker,
    setEnableDocker,
    enableKube,
    setEnableKube,
    osOptions,
    roleOptions,
    probeCommand,
    advancedSummaryChips,
    windowsKitButton,
    kitChoices,
    savedFile,
    helperButton,
    helperButtons,
  };
}
export type ProbeInvitation = ReturnType<typeof useProbeInvitation>;
