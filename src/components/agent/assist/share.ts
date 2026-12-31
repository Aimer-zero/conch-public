import { invoke } from "@tauri-apps/api/core";
import { useCallback, useEffect, useRef, useState } from "react";
import { errMsg } from "../../../lib/error";
import type { RemoteAssistStatus } from "../../../lib/types";
import { isLoopbackRelayUrl } from "./probeCommands";

export interface SharedResource {
  alias: string;
  engine: "ssh" | "mysql" | "redis";
  name: string;
  env: string;
}
interface Access {
  fingerprint: string;
  relay: string;
  expiresAtMs: number;
  resources: SharedResource[];
}
export interface Preview extends Access {
  id: number;
  excludedSsh: number;
  proposalsEnabled: boolean;
  insecure: boolean;
}
interface ShareStatus extends Access {
  phase: "idle" | "connecting" | "connected" | "ended";
  checks: number;
  allowCommands: boolean;
  allowProposals: boolean;
  error?: string;
}
export interface AccessCheck {
  target: string;
  ok: boolean;
  durationMs: number;
  error?: string;
}

export function diagnosticInvite(status: RemoteAssistStatus) {
  const { controllerPublicKey, expiresAtMs, pairingCode, relayUrl } = status;
  if (!controllerPublicKey || !expiresAtMs || !pairingCode || !relayUrl || isLoopbackRelayUrl(relayUrl))
    return "";
  // 只复制本次配对信息。客户从自己的连接列表选择资源。
  return JSON.stringify({
    version: 1,
    code: pairingCode,
    relay: relayUrl,
    trustKey: controllerPublicKey,
    expiresAtMs,
    allowInsecureWs: relayUrl.startsWith("ws:"),
    logDirs: [],
    dbEnv: [],
    sshTargets: [],
    docker: false,
    kube: false,
    label: "Conch",
    role: "shared-resources",
  });
}

const changed = "conch-assist-share-changed";
const refreshAll = () => window.dispatchEvent(new Event(changed));

export const share = {
  preview: (invitation: string) => invoke<Preview>("assist_share_preview", { invitation }),
  check: (id: number, aliases: string[]) => invoke<AccessCheck[]>("assist_share_check", { id, aliases }),
  async start(id: number, aliases: string[], minutes: number, allowCommands = false, allowProposals = false) {
    await invoke("assist_share_start", { id, aliases, minutes, allowCommands, allowProposals });
    refreshAll();
  },
};

export function useCustomerShare() {
  const [status, setStatus] = useState<ShareStatus | null>(null);
  const [error, setError] = useState("");
  const sequence = useRef(0);
  const active = status?.phase === "connecting" || status?.phase === "connected";
  const refresh = useCallback(async () => {
    const request = ++sequence.current;
    try {
      const current = await invoke<ShareStatus>("assist_share_status");
      if (request === sequence.current && current) {
        setStatus(current);
        setError("");
      }
    } catch (e) {
      if (request === sequence.current) setError(errMsg(e));
    }
  }, []);
  useEffect(() => {
    void refresh();
    window.addEventListener(changed, refresh);
    const timer = active ? window.setInterval(refresh, 1500) : undefined;
    return () => {
      ++sequence.current;
      window.removeEventListener(changed, refresh);
      window.clearInterval(timer);
    };
  }, [active, refresh]);
  const stop = async () => {
    try {
      await invoke("assist_share_stop");
      refreshAll();
    } catch (e) {
      setError(errMsg(e));
    }
  };
  return { status, active, stop, error };
}
