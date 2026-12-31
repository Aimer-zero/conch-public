import { useEffect, useRef, useState } from "react";
import { Loader2, Sparkles } from "lucide-react";
import { ipc } from "../../lib/ipc";
import type { KubePod, KubeScope } from "../../lib/kube";
import { askAi, askAiAboutKubeResource } from "../../lib/agent/askAi";
import { errMsg } from "../../lib/error";
import { isStaleKubeTargetError } from "../../lib/kubeStaleError";
import { useI18n } from "../../lib/i18n";
import { useToastStore } from "../../stores/toast";

interface Props {
  scope: KubeScope;
  pod: KubePod;
  container?: string;
  statusText?: string;
  disabled?: boolean;
  compact?: boolean;
  className?: string;
}

export function KubeAiDiagnoseButton({
  scope,
  pod,
  container,
  statusText,
  disabled = false,
  compact = false,
  className = "",
}: Props) {
  const { t } = useI18n();
  const [busy, setBusy] = useState(false);
  const mountedRef = useRef(true);
  const activeUidRef = useRef(pod.uid);
  activeUidRef.current = pod.uid;

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  const handleDiagnose = async () => {
    if (busy || disabled) return;
    const startUid = pod.uid;
    setBusy(true);
    try {
      const ctx = await ipc.kubePodDiagnoseContext(
        { ...scope, namespace: pod.namespace || scope.namespace },
        { name: pod.name, uid: startUid },
        container,
      );
      if (!mountedRef.current || activeUidRef.current !== startUid) return;
      askAi({
        kubeScope: { ...scope, namespace: pod.namespace || scope.namespace },
        prompt: ctx.prompt,
        intent: ctx.redactedEvidence.trim() ? "advice" : "diagnose",
        selection: ctx.redactedEvidence,
        autoSend: true,
      });
    } catch (err) {
      if (!mountedRef.current || activeUidRef.current !== startUid) return;
      if (isStaleKubeTargetError(err)) {
        useToastStore.getState().push("error", errMsg(err));
        return;
      }
      askAiAboutKubeResource({
        scope: { ...scope, namespace: pod.namespace || scope.namespace },
        kind: "pod",
        name: pod.name,
        namespace: pod.namespace || scope.namespace,
        status: statusText || pod.reason || pod.phase,
      });
    } finally {
      if (mountedRef.current) setBusy(false);
    }
  };

  return (
    <button
      type="button"
      disabled={busy || disabled}
      onClick={() => void handleDiagnose()}
      title={t("kube.collectPodStatusWarningEvents")}
      className={`toolbar-button border border-accent/40 bg-accent/10 text-accent hover:bg-accent/20 disabled:opacity-50 ${className}`}
    >
      {busy ? (
        <Loader2 size={13} className="animate-spin" aria-hidden="true" />
      ) : (
        <Sparkles size={13} aria-hidden="true" />
      )}
      <span>
        {busy ? t("kube.collecting") : compact ? t("kube.diagnose") : t("kube.aiRootCauseDiagnosis")}
      </span>
    </button>
  );
}
