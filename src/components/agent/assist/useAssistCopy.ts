import { useEffect, useState } from "react";
import { errMsg } from "../../../lib/error";
import { useI18n } from "../../../lib/i18n";
import { useToastStore } from "../../../stores/toast";

type CopiedKey =
  | "code"
  | "diagnostic"
  | "cmd"
  | "pubkey"
  | "lanUrl"
  | "tunnelCmd"
  | "baremetalCmd"
  | "systemdCmd"
  | "dockerRelay"
  | "caddyfile"
  | "probeBare"
  | "probeDb"
  | "probeCluster"
  | null;

export function useAssistCopy() {
  const { t } = useI18n();
  const [copiedKey, setCopiedKey] = useState<CopiedKey>(null);
  useEffect(() => {
    if (!copiedKey) return;
    const timer = window.setTimeout(() => setCopiedKey(null), 1800);
    return () => window.clearTimeout(timer);
  }, [copiedKey]);

  const handleCopy = async (text: string, key: Exclude<CopiedKey, null>) => {
    const push = useToastStore.getState().push;
    try {
      await navigator.clipboard.writeText(text);
      setCopiedKey(key);
      push("success", t("assist.copySuccess"));
    } catch (error) {
      push("error", t("assist.copyFailed", { error: errMsg(error) }));
    }
  };

  return { copiedKey, handleCopy };
}
