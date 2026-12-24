import { useEffect, useState } from "react";
import { AlertTriangle } from "lucide-react";
import {
  setAllExperimentalFlags,
  useExperimentalFeatures,
  type ExperimentalFlags,
} from "../../lib/experimental";
import { useI18nStore, tr } from "../../lib/i18n";
import { ipc, type KubeBackendStatus } from "../../lib/ipc";
import { useToastStore } from "../../stores/toast";
import { Select } from "../Select";
import { SettingRow, SettingsGroup } from "../ui/SettingRow";

interface Item {
  key: keyof ExperimentalFlags;
  zhTitle: string;
  enTitle: string;
  zhDesc: string;
  enDesc: string;
}

const ITEMS: Item[] = [
  {
    key: "k8sGitOps",
    zhTitle: "Kubernetes GitOps 与 Gateway API",
    enTitle: "Kubernetes GitOps & Gateway API",
    zhDesc: "Argo CD 概览、Flux 概览、Gateway API 路由及漏洞报告入口。",
    enDesc: "Argo CD & Flux overviews, Gateway API routes, and vulnerability reports.",
  },
  {
    key: "k8sCloud",
    zhTitle: "云厂商集群登录与发现（AKS / EKS / GKE）",
    enTitle: "Cloud Cluster Login & Discovery (AKS / EKS / GKE)",
    zhDesc: "通过本机云 CLI 登录并接入 AKS、EKS 与 GKE 托管集群。",
    enDesc: "Connect managed AKS, EKS, and GKE clusters via local cloud CLIs.",
  },
  {
    key: "k8sMultiCluster",
    zhTitle: "多集群聚合、告警中心与跨环境对比",
    enTitle: "Multi-cluster View, Alert Center & Cluster Diff",
    zhDesc: "多集群总览、告警中心、跨集群/命名空间漂移比对及定时健康巡检。",
    enDesc: "Multi-cluster summary, Alert Center, drift comparison, and scheduled health audits.",
  },
  {
    key: "k8sCollaboration",
    zhTitle: "团队集群目录与事故交接 / 复查",
    enTitle: "Team Cluster Directory & Incident Handoff",
    zhDesc: "团队集群目录、事故交接草稿与收件箱、发布复查及跨集群日志对比。",
    enDesc: "Team cluster directory, incident handoff drafts/inbox, rollout reviews, and log comparison.",
  },
  {
    key: "filesAdvanced",
    zhTitle: "FTP / FTPS 与 SFTP 目录同步",
    enTitle: "FTP / FTPS & SFTP Directory Sync",
    zhDesc: "在「文件管理」中显示 FTP/FTPS 连接与本地↔远端 SFTP 差异同步。",
    enDesc: "Show FTP/FTPS client and local-to-remote SFTP diff sync under Files.",
  },
  {
    key: "terminalOps",
    zhTitle: "终端录制、排障剧本、批量巡检与 Compose 编辑器",
    enTitle: "Recordings, Playbooks, Batch Ops & Compose Editor",
    zhDesc: "侧栏 AI 批量巡检、顶栏排障剧本、会话终端录制以及 Docker 页面的 Compose YAML 编辑器。",
    enDesc: "Batch inspection, Ops Playbooks, terminal recording, and Docker Compose YAML editor.",
  },
];

export function ExperimentalSettings() {
  const [flags, update] = useExperimentalFeatures();
  const locale = useI18nStore((s) => s.locale);
  const en = locale === "en";
  const allOn = Object.values(flags).every(Boolean);
  const enabledCount = Object.values(flags).filter(Boolean).length;
  const [kubeStatus, setKubeStatus] = useState<KubeBackendStatus | null>(null);
  const [kubeBusy, setKubeBusy] = useState(false);

  useEffect(() => {
    let alive = true;
    void ipc
      .kubeBackendModeGet?.()
      ?.then?.((st) => {
        if (alive && st) setKubeStatus(st);
      })
      .catch?.(() => {});
    return () => {
      alive = false;
    };
  }, []);

  const changeKubeMode = async (mode: "auto" | "cli_fallback") => {
    setKubeBusy(true);
    try {
      const next = await ipc.kubeBackendModeSet(mode);
      setKubeStatus(next);
    } catch (e) {
      useToastStore.getState().push("error", String(e));
    } finally {
      setKubeBusy(false);
    }
  };

  return (
    <section aria-label={tr(en, "settings.experimentalFeatures")} className="space-y-6 text-xs">
      {/* 1. Kubernetes engine */}
      <SettingsGroup>
        <SettingRow label={tr(en, "settings.kubernetesNativeClientEngineKube")}>
          <Select
            aria-label={tr(en, "settings.kubernetesBackendMode")}
            className="w-64"
            disabled={kubeBusy}
            value={kubeStatus?.mode ?? "auto"}
            onValueChange={(v) => void changeKubeMode(v as "auto" | "cli_fallback")}
            options={[
              {
                value: "auto",
                label: tr(en, "settings.autoKubeRsCliFallback"),
              },
              {
                value: "cli_fallback",
                label: tr(en, "settings.forceKubectlCliOnly"),
              },
            ]}
          />
        </SettingRow>
        {kubeStatus && (
          <div className="ui-setting-row" data-stacked="true">
            <div className="flex flex-wrap items-center gap-6">
              <div className="inline-flex items-baseline gap-2">
                <span className="text-[11px] text-weak">{tr(en, "settings.cachedClients")}</span>
                <span className="font-mono text-xs font-semibold text-neutral-100 tabular-nums">
                  {kubeStatus.cachedClients}
                </span>
              </div>
              <div className="inline-flex items-baseline gap-2">
                <span className="text-[11px] text-weak">{tr(en, "settings.nativeCalls")}</span>
                <span className="font-mono text-xs font-semibold text-neutral-100 tabular-nums">
                  {kubeStatus.nativeRequests}
                </span>
              </div>
              <div className="inline-flex items-baseline gap-2">
                <span className="text-[11px] text-weak">{tr(en, "settings.cliFallbacks")}</span>
                <span className="font-mono text-xs font-semibold text-neutral-200 tabular-nums">
                  {kubeStatus.cliFallbacks}
                </span>
              </div>
            </div>
            {kubeStatus.lastFallbackReason && (
              <p
                className="flex items-center gap-1.5 truncate rounded-md border border-warn/30 bg-warn/10 px-3 py-2 font-mono text-[11px] text-warn"
                title={kubeStatus.lastFallbackReason}
              >
                <AlertTriangle size={12} className="shrink-0" aria-hidden="true" />
                <span className="truncate">
                  {tr(en, "settings.lastCliFallbackReason", {
                    lastFallbackReason: kubeStatus.lastFallbackReason,
                  })}
                </span>
              </p>
            )}
          </div>
        )}
      </SettingsGroup>

      {/* 2. Feature flags */}
      <section className="ui-settings-group">
        <div className="mb-2 flex items-center justify-between gap-3">
          <h3 className="ui-settings-group-title mb-0 flex items-center gap-2">
            {tr(en, "settings.experimentalFeatures")}
            <span className="rounded border border-edge bg-raised px-1.5 py-0.5 font-mono text-[10px] font-normal text-neutral-300 tabular-nums">
              {enabledCount}/{ITEMS.length}
            </span>
          </h3>
          <button
            type="button"
            className="ui-btn ui-btn-secondary ui-btn-sm"
            onClick={() => setAllExperimentalFlags(!allOn)}
          >
            {allOn ? tr(en, "settings.disableAll") : tr(en, "settings.enableAll")}
          </button>
        </div>
        <div className="ui-settings-card">
          {ITEMS.map((item) => (
            <SettingRow
              key={item.key}
              label={en ? item.enTitle : item.zhTitle}
              title={en ? item.enDesc : item.zhDesc}
              htmlFor={`experimental-${item.key}`}
            >
              <input
                id={`experimental-${item.key}`}
                type="checkbox"
                aria-label={en ? item.enTitle : item.zhTitle}
                checked={flags[item.key]}
                onChange={(e) => update({ [item.key]: e.target.checked })}
                className="conch-switch conch-switch-ok shrink-0"
              />
            </SettingRow>
          ))}
        </div>
      </section>
    </section>
  );
}
