import { useEffect, useState } from "react";
import { Layers, Sparkles, X } from "lucide-react";
import { useI18n } from "../../lib/i18n";
import { openAiOpsWorkbench } from "../../lib/opsEngineIpc";
import { ipc } from "../../lib/ipc";
import type { Host } from "../../lib/types";
import { HttpWorkbenchView } from "./HttpWorkbenchView";
import { MqConsoleView } from "./MqConsoleView";
import { ObservabilityView } from "./ObservabilityView";
import { RegistryView } from "./RegistryView";

export type InfraHubTab = "http" | "mq" | "obs" | "registry";

interface Props {
  navSeq?: number;
  initialTab?: InfraHubTab;
  initialHttpUrl?: string;
  initialChannel?: "direct" | "ssh" | "kube";
  initialSshHostId?: number | null;
  initialKubeContext?: string;
  initialKubeNamespace?: string;
  initialKubeService?: string;
  initialKubePort?: number;
  onClose?: () => void;
}

export function InfraHubPanel({
  navSeq = 0,
  initialTab = "http",
  initialHttpUrl,
  initialChannel,
  initialSshHostId,
  initialKubeContext,
  initialKubeNamespace,
  initialKubeService,
  initialKubePort,
  onClose,
}: Props) {
  const { t } = useI18n();
  const [tab, setTab] = useState<InfraHubTab>(initialTab);
  const [visitedTabs, setVisitedTabs] = useState<Set<InfraHubTab>>(() => new Set([initialTab]));
  const [sshHosts, setSshHosts] = useState<Host[]>([]);

  const hasHttpTarget = Boolean(
    initialHttpUrl ||
      initialChannel ||
      initialSshHostId ||
      initialKubeContext ||
      initialKubeService ||
      initialKubePort,
  );

  useEffect(() => {
    const nextTab: InfraHubTab = initialTab ?? (hasHttpTarget ? "http" : "http");
    setTab(nextTab);
    setVisitedTabs((prev) => (prev.has(nextTab) ? prev : new Set([...prev, nextTab])));
  }, [
    navSeq,
    initialTab,
    hasHttpTarget,
    initialHttpUrl,
    initialChannel,
    initialSshHostId,
    initialKubeContext,
    initialKubeNamespace,
    initialKubeService,
    initialKubePort,
  ]);

  useEffect(() => {
    const loadHosts = () => {
      void ipc
        .hostList()
        .then((list) => setSshHosts(list.filter((h) => !h.protocol || h.protocol === "ssh")))
        .catch(() => setSshHosts([]));
    };
    loadHosts();
    window.addEventListener("conch-hosts-changed", loadHosts);
    return () => window.removeEventListener("conch-hosts-changed", loadHosts);
  }, []);

  const tabs: { id: InfraHubTab; label: string }[] = [
    { id: "http", label: t("infra.tabHttp") },
    { id: "mq", label: t("infra.tabMq") },
    { id: "obs", label: t("infra.tabObs") },
    { id: "registry", label: t("infra.tabRegistry") },
  ];

  return (
    <div className="ops-workspace flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden bg-bg text-neutral-200">
      <header className="ui-page-header ui-page-header--with-tabs">
        <div className="flex min-w-0 items-center gap-2">
          <Layers size={15} className="shrink-0 text-neutral-300" aria-hidden="true" />
          <span className="ui-page-header-title truncate">{t("infra.title")}</span>
        </div>
        <div className="ui-header-tabs justify-self-center">
          {tabs.map((item) => {
            const activeTab = tab === item.id;
            return (
              <button
                key={item.id}
                type="button"
                aria-pressed={activeTab}
                onClick={() => {
                  setTab(item.id);
                  setVisitedTabs((prev) => (prev.has(item.id) ? prev : new Set([...prev, item.id])));
                }}
                className="ui-header-tab"
              >
                <span>{item.label}</span>
              </button>
            );
          })}
        </div>
        <div className="flex items-center gap-1.5 justify-self-end">
          <button
            type="button"
            aria-label={t("aiops.diagnoseInfra")}
            title={t("aiops.diagnoseInfra")}
            onClick={() => openAiOpsWorkbench({ tab: "triage", autoRun: true })}
            className="ui-btn ui-btn-secondary ui-btn-sm"
          >
            <Sparkles size={12} aria-hidden="true" />
            <span className="hidden lg:inline">{t("aiops.diagnoseInfra")}</span>
          </button>
          {onClose && (
            <button type="button" onClick={onClose} aria-label={t("common.close")} className="ui-icon-btn">
              <X size={14} aria-hidden="true" />
            </button>
          )}
        </div>
      </header>

      <div className="flex min-h-0 flex-1 overflow-hidden">
        {visitedTabs.has("http") && (
          <div
            className={tab === "http" ? "flex min-h-0 min-w-0 flex-1 overflow-hidden" : "hidden"}
            aria-hidden={tab !== "http"}
          >
            <HttpWorkbenchView
              sshHosts={sshHosts}
              navSeq={navSeq}
              initialUrl={initialHttpUrl}
              initialChannel={initialChannel}
              initialSshHostId={initialSshHostId}
              initialKubeContext={initialKubeContext}
              initialKubeNamespace={initialKubeNamespace}
              initialKubeService={initialKubeService}
              initialKubePort={initialKubePort}
            />
          </div>
        )}
        {visitedTabs.has("mq") && (
          <div
            className={tab === "mq" ? "flex min-h-0 min-w-0 flex-1 overflow-hidden" : "hidden"}
            aria-hidden={tab !== "mq"}
          >
            <MqConsoleView sshHosts={sshHosts} />
          </div>
        )}
        {visitedTabs.has("obs") && (
          <div
            className={tab === "obs" ? "flex min-h-0 min-w-0 flex-1 overflow-hidden" : "hidden"}
            aria-hidden={tab !== "obs"}
          >
            <ObservabilityView sshHosts={sshHosts} />
          </div>
        )}
        {visitedTabs.has("registry") && (
          <div
            className={tab === "registry" ? "flex min-h-0 min-w-0 flex-1 overflow-hidden" : "hidden"}
            aria-hidden={tab !== "registry"}
          >
            <RegistryView sshHosts={sshHosts} />
          </div>
        )}
      </div>
    </div>
  );
}
