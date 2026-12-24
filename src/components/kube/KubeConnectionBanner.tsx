import { useCallback, useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { CheckCircle2, Loader2, RefreshCw, ShieldAlert, WifiOff } from "lucide-react";
import { ipc } from "../../lib/ipc";
import { useI18n } from "../../lib/i18n";
import type { KubeClusterConnectionState, KubeScope } from "../../lib/kube";
import { CONCH_NETWORK_RESUME_EVENT } from "../../stores/session/integrations";

const HEARTBEAT_INTERVAL_MS = 30_000;

function scopeKey(scope: KubeScope): string {
  return `${scope.connectionId ?? ""}::${scope.profile ?? ""}::${scope.context}::${scope.namespace ?? ""}`;
}

export function KubeConnectionBanner({
  scope,
  paused,
  onReconnect,
}: {
  scope: KubeScope;
  paused?: boolean;
  onReconnect?: () => void;
}) {
  const { t } = useI18n();
  const [state, setState] = useState<KubeClusterConnectionState | null>(null);
  const [probing, setProbing] = useState(false);

  const key = scopeKey(scope);
  const scopeRef = useRef(scope);
  scopeRef.current = scope;
  const scopeEpochRef = useRef(0);
  const resultSeqRef = useRef(0);
  const probeRunSeqRef = useRef(0);
  const probingRef = useRef(false);

  const runProbe = useCallback(async () => {
    const cur = scopeRef.current;
    if (paused || !cur.context || typeof ipc.kubeConnectionProbe !== "function") return;
    const epoch = scopeEpochRef.current;
    const resultSeq = ++resultSeqRef.current;
    const runId = ++probeRunSeqRef.current;
    probingRef.current = true;
    setProbing(true);
    try {
      const next = await ipc.kubeConnectionProbe(cur);
      if (scopeEpochRef.current !== epoch || resultSeqRef.current !== resultSeq) return;
      setState(next);
    } catch {
      // Non-fatal: existing table loaders display detailed errors.
    } finally {
      if (scopeEpochRef.current === epoch && probeRunSeqRef.current === runId) {
        probingRef.current = false;
        setProbing(false);
      }
    }
  }, [paused, key]);

  useEffect(() => {
    // Switching clusters or namespaces invalidates any in-flight probe/heartbeat so an older
    // scope never paints onto the newly selected cluster/namespace.
    const epoch = ++scopeEpochRef.current;
    resultSeqRef.current += 1;
    probeRunSeqRef.current += 1;
    probingRef.current = false;
    setState(null);
    setProbing(false);
    if (paused || !scopeRef.current.context) return;
    let active = true;
    const unlistenPromise = listen<KubeClusterConnectionState>("kube-connection-update", ({ payload }) => {
      if (!active || scopeEpochRef.current !== epoch || payload?.key !== key) return;
      setState(payload);
    }).catch(() => () => {});

    void runProbe();

    const onNetworkResume = () => {
      if (active && !paused && scopeRef.current.context) {
        void runProbe();
      }
    };
    window.addEventListener(CONCH_NETWORK_RESUME_EVENT, onNetworkResume);

    const timer = window.setInterval(() => {
      const cur = scopeRef.current;
      if (
        paused ||
        !cur.context ||
        document.hidden ||
        probingRef.current ||
        typeof ipc.kubeConnectionHeartbeat !== "function"
      ) {
        return;
      }
      const resultSeq = ++resultSeqRef.current;
      void ipc.kubeConnectionHeartbeat(cur).then(
        (next) => {
          if (active && scopeEpochRef.current === epoch && resultSeqRef.current === resultSeq) {
            setState(next);
          }
        },
        () => {},
      );
    }, HEARTBEAT_INTERVAL_MS);

    return () => {
      active = false;
      scopeEpochRef.current += 1;
      resultSeqRef.current += 1;
      probeRunSeqRef.current += 1;
      probingRef.current = false;
      window.removeEventListener(CONCH_NETWORK_RESUME_EVENT, onNetworkResume);
      window.clearInterval(timer);
      void unlistenPromise.then((fn) => fn()).catch(() => {});
    };
  }, [key, paused, runProbe]);

  if (paused || !scope.context || (!state && !probing)) return null;

  const stepLabel = (id: string) => {
    switch (id) {
      case "config":
        return t("kube.conn.stepConfig");
      case "version":
        return t("kube.conn.stepVersion");
      case "rbac":
        return t("kube.conn.stepRbac");
      default:
        return t("kube.conn.stepReady");
    }
  };

  if (probing && (!state || state.phase === "offline")) {
    return (
      <div
        role="status"
        className="flex flex-wrap items-center justify-between gap-2 border-b border-edge bg-panel/70 px-3 py-1.5 text-[11px] text-weak"
      >
        <div className="flex items-center gap-2">
          <Loader2 size={12} className="animate-spin text-accent" aria-hidden="true" />
          <span>{t("kube.conn.probing")}</span>
        </div>
        {state?.steps && state.steps.length > 0 && (
          <div className="flex items-center gap-1.5 font-mono text-[10px]">
            {state.steps.map((s) => (
              <span
                key={s.id}
                className={`rounded border px-1.5 py-0.5 ${
                  s.status === "done"
                    ? "border-ok/30 bg-ok/10 text-ok"
                    : s.status === "running"
                      ? "border-accent/40 bg-accent/10 text-accent"
                      : s.status === "error"
                        ? "border-danger/40 bg-danger/10 text-danger"
                        : "border-edge bg-bg text-weak"
                }`}
              >
                {stepLabel(s.id)}
              </span>
            ))}
          </div>
        )}
      </div>
    );
  }

  if (!state) return null;

  if (state.phase === "accessGranted") {
    const caps = state.capabilities;
    const capFlags = [
      caps.canListPods,
      caps.canListNodes,
      caps.canListNamespaces,
      caps.canListSecrets,
      caps.canCreateExec,
      caps.canListVulnReports,
    ];
    const granted = capFlags.filter(Boolean).length;
    return (
      <div className="flex flex-wrap items-center justify-between gap-2 border-b border-edge bg-sidebar px-3 py-0.5 text-[11px] text-weak">
        <div className="flex min-w-0 flex-wrap items-center gap-x-3 gap-y-1">
          <CheckCircle2 size={12} className="shrink-0 text-ok" aria-hidden="true" />
          <span className="font-medium text-neutral-200">{t("kube.conn.phaseAccessGranted")}</span>
          {state.k8sVersion && (
            <span className="max-w-52 truncate font-mono text-[11px] text-weak" title={state.k8sVersion}>
              {state.k8sVersion}
            </span>
          )}
          {typeof state.latencyMs === "number" && (
            <span className="font-mono text-[10px] tabular-nums text-weak">{state.latencyMs}ms</span>
          )}
          <span className="text-[11px] tabular-nums text-weak">
            {t("kube.conn.capsSummary", { granted, total: capFlags.length })}
          </span>
        </div>
        <button
          type="button"
          onClick={() => void runProbe()}
          disabled={probing}
          className="inline-flex items-center gap-1 rounded px-1.5 py-0.5 text-[10px] text-weak transition-colors hover:bg-raised hover:text-neutral-200"
        >
          <RefreshCw size={10} className={probing ? "animate-spin" : ""} aria-hidden="true" />
          {t("kube.conn.retry")}
        </button>
      </div>
    );
  }

  const isDenied = state.phase === "accessDenied";
  return (
    <div
      role="alert"
      className={`flex flex-wrap items-center justify-between gap-2 border-b px-3 py-2 text-xs ${
        isDenied ? "border-warn/35 bg-warn/10 text-warn" : "border-danger/35 bg-danger/10 text-danger"
      }`}
    >
      <div className="flex min-w-0 items-center gap-2">
        {isDenied ? (
          <ShieldAlert size={14} className="shrink-0" aria-hidden="true" />
        ) : (
          <WifiOff size={14} className="shrink-0" aria-hidden="true" />
        )}
        <span className="font-semibold">
          {isDenied ? t("kube.conn.phaseAccessDenied") : t("kube.conn.phaseOffline")}
        </span>
        {state.error && <span className="truncate text-[11px] opacity-90">{state.error}</span>}
      </div>
      <div className="flex items-center gap-1.5">
        <button
          type="button"
          onClick={() => {
            onReconnect?.();
            void runProbe();
          }}
          disabled={probing}
          className="ui-btn ui-btn-secondary"
        >
          <RefreshCw size={11} className={probing ? "animate-spin" : ""} aria-hidden="true" />
          {t("kube.conn.retry")}
        </button>
      </div>
    </div>
  );
}
