import { useCallback, useEffect, useState } from "react";
import { Copy, Lock, RefreshCw, Share2, ShieldCheck, Square, TerminalSquare, X } from "lucide-react";
import { useI18n } from "../../lib/i18n";
import type { KubeScope } from "../../lib/kube";
import { workspaceToolsIpc, type ShareSessionInfo } from "../../lib/workspaceToolsIpc";
import { useToastStore } from "../../stores/toast";
import { Select } from "../Select";

const TTL_OPTIONS = [
  { value: "15", label: "15 min" },
  { value: "30", label: "30 min" },
  { value: "60", label: "1 hour" },
  { value: "120", label: "2 hours" },
  { value: "240", label: "4 hours" },
];

export function KubePrivateClusterShareView({
  scope,
  clusterLabel,
  namespaces,
  onClose,
}: {
  scope: KubeScope;
  clusterLabel: string;
  namespaces: string[];
  onClose: () => void;
}) {
  const { t } = useI18n();
  const pushToast = useToastStore((s) => s.push);

  const [sessions, setSessions] = useState<ShareSessionInfo[]>([]);
  const [namespaceLock, setNamespaceLock] = useState(scope.namespace || "");
  const [ttlMinutes, setTtlMinutes] = useState("30");
  const [allowSecrets, setAllowSecrets] = useState(false);
  const [starting, setStarting] = useState(false);
  const [error, setError] = useState("");

  const refresh = useCallback(async () => {
    try {
      const list = await workspaceToolsIpc.kubeShareList();
      if (Array.isArray(list)) setSessions(list);
    } catch {
      // Non-Tauri preview
    }
  }, []);

  useEffect(() => {
    void refresh();
    const timer = window.setInterval(() => {
      if (!document.hidden) void refresh();
    }, 5000);
    return () => window.clearInterval(timer);
  }, [refresh]);

  const handleStart = async () => {
    setStarting(true);
    setError("");
    try {
      const created = await workspaceToolsIpc.kubeShareStart({
        scope: {
          context: scope.context,
          namespace: scope.namespace,
          profile: scope.profile,
          connectionId: scope.connectionId,
        },
        clusterLabel,
        namespaceLock: namespaceLock.trim() || undefined,
        ttlMinutes: Number.parseInt(ttlMinutes, 10) || 30,
        allowSecrets,
      });
      setSessions((prev) => [created, ...prev.filter((s) => s.id !== created.id)]);
      pushToast("success", t("kube.share.startedNotice"));
    } catch (e) {
      setError(String(e));
    } finally {
      setStarting(false);
    }
  };

  const handleStop = async (shareId: string) => {
    try {
      await workspaceToolsIpc.kubeShareStop(shareId);
      setSessions((prev) => prev.filter((s) => s.id !== shareId));
      pushToast("success", t("kube.share.revokedNotice"));
    } catch (e) {
      pushToast("error", String(e));
    }
  };

  const copyText = (text: string, label: string) => {
    void navigator.clipboard
      ?.writeText(text)
      .then(() => pushToast("success", t("kube.share.copiedNotice", { label })))
      .catch(() => {});
  };

  return (
    <section
      aria-label={t("kube.share.title")}
      className="mx-auto flex min-h-0 w-full max-w-4xl flex-1 flex-col gap-3 overflow-y-auto p-4 text-xs"
    >
      <header className="flex items-center justify-between gap-2 border-b border-edge pb-3">
        <div className="flex min-w-0 flex-1 items-center gap-2">
          <Share2 size={15} className="shrink-0 text-neutral-200" aria-hidden="true" />
          <h3 className="shrink-0 text-sm font-semibold text-neutral-100">{t("kube.share.title")}</h3>
          <span className="truncate text-weak" title={clusterLabel}>
            {clusterLabel}
          </span>
        </div>
        <div className="flex shrink-0 items-center gap-1.5">
          <button
            type="button"
            className="toolbar-button"
            aria-label={t("common.refresh")}
            title={t("common.refresh")}
            onClick={() => void refresh()}
          >
            <RefreshCw size={12} aria-hidden="true" />
          </button>
          <button type="button" className="toolbar-button" aria-label={t("common.close")} onClick={onClose}>
            <X size={14} aria-hidden="true" />
          </button>
        </div>
      </header>

      {/* Start Ephemeral Read-Only Share Form */}
      <div className="space-y-3 border-b border-edge pb-3">
        <div className="flex flex-wrap items-center gap-2 text-[11px] text-ok">
          <ShieldCheck size={13} aria-hidden="true" />
          <span>{t("kube.share.securitySummary")}</span>
        </div>

        <div className="kube-form-grid grid gap-3">
          <label className="grid gap-1">
            <span className="text-[11px] text-neutral-300">{t("kube.share.namespaceLockLabel")}</span>
            <Select
              aria-label={t("kube.share.namespaceLockLabel")}
              value={namespaceLock}
              options={[
                { value: "", label: t("kube.share.allNamespaces") },
                ...namespaces.map((ns) => ({ value: ns, label: ns })),
              ]}
              onValueChange={setNamespaceLock}
            />
          </label>
          <label className="grid gap-1">
            <span className="text-[11px] text-neutral-300">{t("kube.share.ttlLabel")}</span>
            <Select
              aria-label={t("kube.share.ttlLabel")}
              value={ttlMinutes}
              options={TTL_OPTIONS}
              onValueChange={setTtlMinutes}
            />
          </label>
        </div>

        <label
          className={`flex w-fit cursor-pointer items-center gap-2 text-xs ${allowSecrets ? "text-warn" : "text-weak"}`}
        >
          <input type="checkbox" checked={allowSecrets} onChange={(e) => setAllowSecrets(e.target.checked)} />
          {t("kube.share.allowSecretsLabel")}
        </label>

        {error && (
          <p role="alert" className="rounded border border-danger/35 bg-danger/10 px-3 py-2 text-danger">
            {error}
          </p>
        )}

        <div className="flex justify-end">
          <button
            type="button"
            disabled={starting}
            onClick={() => void handleStart()}
            className="ui-btn ui-btn-primary"
          >
            <Lock size={12} aria-hidden="true" />
            {starting ? t("kube.share.starting") : t("kube.share.startAction")}
          </button>
        </div>
      </div>

      {/* Active Share Sessions */}
      <div className="space-y-2.5">
        <div className="flex items-center justify-between">
          <h4 className="font-medium text-neutral-200">{t("kube.share.activeTitle")}</h4>
          <span className="font-mono text-[10px] text-weak tabular-nums">{sessions.length}</span>
        </div>

        {sessions.length === 0 ? (
          <div className="border-t border-edge py-4 text-weak">{t("kube.share.empty")}</div>
        ) : (
          sessions.map((s) => (
            <div key={s.id} className="space-y-3 border-t border-edge py-3">
              <div className="flex flex-wrap items-center justify-between gap-2">
                <div className="flex flex-wrap items-center gap-2">
                  <span className="h-2 w-2 rounded-full bg-ok" />
                  <span className="font-medium text-neutral-100">{s.clusterLabel}</span>
                  <span className="rounded border border-edge bg-bg px-1.5 py-0.5 font-mono text-[10px] text-neutral-300">
                    {s.localUrl}
                  </span>
                  {s.namespaceLock && (
                    <span className="rounded border border-warn/30 bg-warn/10 px-1.5 py-0.5 font-mono text-[10px] text-warn">
                      ns: {s.namespaceLock}
                    </span>
                  )}
                </div>
                <button type="button" onClick={() => void handleStop(s.id)} className="ui-btn ui-btn-danger">
                  <Square size={11} aria-hidden="true" />
                  {t("kube.share.revokeAction")}
                </button>
              </div>

              <div className="flex flex-wrap gap-4 font-mono text-[11px] text-weak tabular-nums">
                <span>
                  {t("kube.share.expiresAt")}: {new Date(s.expiresAt * 1000).toLocaleTimeString()}
                </span>
                <span>
                  {t("kube.share.servedCount")}: {s.requestsServed}
                </span>
                <span>
                  {t("kube.share.blockedCount")}: {s.requestsBlocked}
                </span>
              </div>

              <div className="space-y-2 border-t border-edge pt-2.5">
                <div className="flex items-center justify-between gap-2">
                  <span className="inline-flex items-center gap-1.5 text-[11px] font-medium text-neutral-300">
                    <TerminalSquare size={12} aria-hidden="true" />
                    {t("kube.share.sshTunnelTitle")}
                  </span>
                  <button
                    type="button"
                    className="toolbar-button"
                    onClick={() => copyText(s.sshTunnelCommand, "SSH Tunnel")}
                  >
                    <Copy size={11} aria-hidden="true" />
                    {t("common.copy")}
                  </button>
                </div>
                <pre className="overflow-x-auto rounded-lg border border-edge bg-bg px-3 py-2 font-mono text-[11px] text-neutral-200">
                  {s.sshTunnelCommand}
                </pre>

                <div className="flex items-center justify-between gap-2 pt-1">
                  <span className="text-[11px] font-medium text-neutral-300">
                    {t("kube.share.ephemeralKubeconfigTitle")}
                  </span>
                  <button
                    type="button"
                    className="toolbar-button"
                    onClick={() => copyText(s.ephemeralKubeconfig, "kubeconfig")}
                  >
                    <Copy size={11} aria-hidden="true" />
                    {t("common.copy")}
                  </button>
                </div>
                <pre className="max-h-36 overflow-auto rounded-lg border border-edge bg-bg px-3 py-2 font-mono text-[10px] text-neutral-300">
                  {s.ephemeralKubeconfig}
                </pre>
              </div>
            </div>
          ))
        )}
      </div>
    </section>
  );
}
