import { useEffect, useState } from "react";
import { ArrowLeft, Cable, Server } from "lucide-react";
import { useI18n } from "../../lib/i18n";
import { ipc } from "../../lib/ipc";
import { useSessionStore } from "../../stores/sessions";
import type { Host } from "../../lib/types";
import { Select } from "../Select";
import { k3sImportLabel, saveK3sTunnelMeta } from "../../lib/k3sTunnels";

interface Props {
  compact?: boolean;
  onImported: (result: { accepted: number; errors: string[] }) => void;
  onClose?: () => void;
}

export function KubernetesSshK3sImport({ compact = false, onImported, onClose }: Props) {
  const { t } = useI18n();
  const tabs = useSessionStore((s) => s.tabs);
  const sshTabs = tabs.filter((tab) => tab.kind === "ssh" && tab.status === "open");
  const [hosts, setHosts] = useState<Host[]>([]);
  const [selectedTabId, setSelectedTabId] = useState(sshTabs[0]?.id ?? "");
  const [hostAddr, setHostAddr] = useState("");
  const [useSudo, setUseSudo] = useState(false);
  const [useTunnel, setUseTunnel] = useState(true);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");

  useEffect(() => {
    void ipc
      .hostList()
      .then((items) => setHosts(Array.isArray(items) ? items : []))
      .catch(() => {});
  }, []);

  useEffect(() => {
    if (!sshTabs.some((tab) => tab.id === selectedTabId)) {
      setSelectedTabId(sshTabs[0]?.id ?? "");
    }
  }, [sshTabs, selectedTabId]);

  const activeTab = sshTabs.find((tab) => tab.id === selectedTabId);

  useEffect(() => {
    if (!activeTab) return;
    const h = activeTab.quick?.host ?? hosts.find((item) => item.id === activeTab.hostId)?.host ?? "";
    setHostAddr(h);
  }, [activeTab?.id, activeTab?.hostId, activeTab?.quick?.host, hosts]);

  async function runImport() {
    if (!activeTab || (!useTunnel && !hostAddr.trim()) || busy) return;
    setBusy(true);
    setError("");
    try {
      const targetHost = hostAddr.trim() || "127.0.0.1";
      const importLabel = await k3sImportLabel(activeTab.title, activeTab.hostId ?? 0, targetHost);
      const res = await ipc.kubeImportSshK3s(
        activeTab.sessionId,
        targetHost,
        importLabel,
        useSudo,
        useTunnel,
      );
      if (res.accepted) {
        saveK3sTunnelMeta({
          label: activeTab.title,
          importLabel,
          sourceId: res.sourceId,
          hostId: activeTab.hostId ?? 0,
          host: targetHost,
          useSudo,
          useTunnel,
        });
      }
      if (res.errors.length && !res.accepted) {
        setError(res.errors.join(t("settings.text")));
      }
      onImported(res);
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }

  return (
    <div
      className={
        compact
          ? "grid items-center gap-3 px-4 py-3 text-xs @2xl:grid-cols-[minmax(10rem,1fr)_minmax(13rem,1.3fr)_auto]"
          : "mx-auto w-full max-w-xl px-4 py-5 sm:px-6 text-xs"
      }
    >
      {!compact && onClose && (
        <button type="button" className="toolbar-button -ml-2 mb-3" disabled={busy} onClick={onClose}>
          <ArrowLeft size={14} aria-hidden="true" />
          {t("settings.k3sBackToMethods")}
        </button>
      )}
      <div className={compact ? "flex items-center gap-3" : "mb-3 flex items-center gap-2"}>
        {compact ? (
          <Cable
            className="size-8 shrink-0 rounded-md border border-edge bg-sidebar p-[7px] text-neutral-400"
            aria-hidden="true"
          />
        ) : (
          <Server size={15} className="text-accent" aria-hidden="true" />
        )}
        <h3 className={compact ? "text-[13px] font-medium text-neutral-100" : "text-base font-semibold"}>
          {t(compact ? "settings.k3sCompactHeading" : "settings.k3sImportHeading")}
        </h3>
      </div>

      {sshTabs.length === 0 ? (
        <p
          className={
            compact
              ? "text-[11px] leading-5 text-weak @2xl:col-span-2"
              : "rounded-lg border border-edge bg-bg px-3 py-3 text-weak"
          }
        >
          {t("settings.k3sConnectSshFirst")}
        </p>
      ) : (
        <div className={compact ? "contents" : "space-y-3"}>
          <label className="block min-w-0 text-neutral-300">
            <span className={compact ? "text-[11px] text-weak" : undefined}>
              {t("settings.k3sTargetSshSession")}
            </span>
            <Select
              aria-label={t("settings.k3sTargetSshSession")}
              className="mt-1.5 w-full"
              value={selectedTabId}
              disabled={busy}
              onValueChange={setSelectedTabId}
              options={sshTabs.map((tab) => ({ value: tab.id, label: tab.title }))}
            />
          </label>
          <div
            className={
              compact ? "flex flex-wrap gap-x-5 gap-y-2 @2xl:order-1 @2xl:col-span-3 @2xl:pl-11" : "space-y-3"
            }
          >
            <label className="flex items-center gap-2 text-neutral-300">
              <input
                type="checkbox"
                checked={useTunnel}
                disabled={busy}
                onChange={(e) => setUseTunnel(e.target.checked)}
              />
              {t(compact ? "settings.k3sTunnelOption" : "settings.k3sUseTunnel")}
            </label>
            <label className="flex items-center gap-2 text-neutral-300">
              <input
                type="checkbox"
                checked={useSudo}
                disabled={busy}
                onChange={(e) => setUseSudo(e.target.checked)}
              />
              {t(compact ? "settings.k3sSudoOption" : "settings.k3sUseSudo")}
            </label>
          </div>
          {!useTunnel && (
            <label
              className={
                compact
                  ? "block text-neutral-300 @2xl:order-2 @2xl:col-span-3 @2xl:pl-11"
                  : "block text-neutral-300"
              }
            >
              {t("settings.k3sApiServerAddr")}
              <input
                aria-label={t("settings.k3sServerAddrAria")}
                className="mt-1.5 w-full rounded-md border border-edge bg-bg px-3 py-2 font-mono text-xs text-neutral-100"
                value={hostAddr}
                disabled={busy}
                placeholder={t("settings.k3sServerAddrPlaceholder")}
                onChange={(e) => setHostAddr(e.target.value)}
              />
            </label>
          )}
          {error && (
            <p
              role="alert"
              className="@2xl:order-last @2xl:col-span-3 rounded border border-danger/40 bg-danger/10 px-3 py-2 text-danger break-words"
            >
              {error}
            </p>
          )}
          <div className={compact ? "flex flex-wrap gap-2 @2xl:self-end" : "flex justify-end gap-2 pt-1"}>
            {!compact && onClose && (
              <button type="button" disabled={busy} className="toolbar-button" onClick={onClose}>
                {t("common.cancel")}
              </button>
            )}
            <button
              type="button"
              disabled={busy || !activeTab || (!useTunnel && !hostAddr.trim())}
              onClick={() => void runImport()}
              className="rounded-md bg-neutral-100 px-3.5 py-1.5 text-xs font-medium text-bg hover:bg-white disabled:opacity-40"
            >
              {busy ? t("settings.k3sPulling") : t("settings.k3sImportAction")}
            </button>
          </div>
        </div>
      )}
    </div>
  );
}
