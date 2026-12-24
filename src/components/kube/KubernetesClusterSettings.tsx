import { useI18n } from "../../lib/i18n";
import { useState, type ChangeEvent } from "react";
import { Palette, Settings2, Upload, X } from "lucide-react";
import type { KubeScope } from "../../lib/kube";
import type { HostEnv } from "../../lib/pasteGuard";
import {
  clearClusterPrefs,
  readClusterPrefs,
  resolveClusterPrefEnv,
  saveClusterPrefs,
  syncClusterEnvToStore,
} from "../../lib/kubeClusterPrefs";
import {
  CLUSTER_ACCENT_SWATCHES,
  clusterMonogram,
  isClusterColorsEnabled,
  resolveClusterAppearance,
  setClusterColorsEnabled,
} from "../../lib/clusterAppearance";
import { Select } from "../Select";
import { KubeKubectlVersionCard } from "./KubeKubectlVersionCard";

const debugProfiles = [
  { value: "general", label: "general（通用排障）" },
  { value: "baseline", label: "baseline（基线安全）" },
  { value: "netadmin", label: "netadmin（网络抓包排障）" },
  { value: "restricted", label: "restricted（受限安全）" },
  { value: "sysadmin", label: "sysadmin（系统特权）" },
];

const clusterEnvOptions = [
  { value: "", label: "未标记（默认）" },
  { value: "dev", label: "DEV · 开发环境" },
  { value: "staging", label: "STG · 预发环境" },
  { value: "prod", label: "PROD · 生产环境" },
];

export function KubernetesClusterSettings({
  scope,
  label,
  namespaces,
  onClose,
  onSaved,
}: {
  scope: KubeScope;
  label: string;
  namespaces: string[];
  onClose: () => void;
  onSaved?: (defaultNamespace: string) => void;
}) {
  const initial = readClusterPrefs(scope);
  const { t } = useI18n();
  const [displayName, setDisplayName] = useState(initial.displayName ?? "");
  const [defaultNamespace, setDefaultNamespace] = useState(initial.defaultNamespace ?? "");
  const [debugImage, setDebugImage] = useState(initial.debugImage ?? "busybox:1.36");
  const [debugProfile, setDebugProfile] = useState(initial.debugProfile ?? "general");
  const [nodeShellImage, setNodeShellImage] = useState(
    initial.nodeShellImage ?? "docker.io/library/alpine:3.22",
  );
  const [clusterEnv, setClusterEnv] = useState<HostEnv>(() => resolveClusterPrefEnv(initial));
  const [production, setProduction] = useState(Boolean(initial.production || initial.env === "prod"));
  const [accentColor, setAccentColor] = useState(initial.accentColor ?? "");
  const [iconDataUrl, setIconDataUrl] = useState(initial.iconDataUrl ?? "");
  const [groupName, setGroupName] = useState(initial.groupName ?? "");
  const [metricsServiceAddress, setMetricsServiceAddress] = useState(initial.metricsServiceAddress ?? "");
  const [metricsPathPrefix, setMetricsPathPrefix] = useState(initial.metricsPathPrefix ?? "");
  const [globalColors, setGlobalColors] = useState(() => isClusterColorsEnabled());
  const [savedNotice, setSavedNotice] = useState("");

  function handleIconUpload(e: ChangeEvent<HTMLInputElement>) {
    const file = e.target.files?.[0];
    if (!file) return;
    if (file.size > 64 * 1024) {
      setSavedNotice("图标文件不能超过 64 KB。");
      return;
    }
    const reader = new FileReader();
    reader.onload = () => {
      if (typeof reader.result === "string" && reader.result.startsWith("data:image/")) {
        setIconDataUrl(reader.result);
      }
    };
    reader.readAsDataURL(file);
  }

  function handleEnvChange(next: string) {
    const typed = (next === "dev" || next === "staging" || next === "prod" ? next : "") as HostEnv;
    setClusterEnv(typed);
    setProduction(typed === "prod");
  }

  function handleProductionChange(checked: boolean) {
    setProduction(checked);
    if (checked) {
      setClusterEnv("prod");
    } else if (clusterEnv === "prod") {
      setClusterEnv("");
    }
  }

  function save() {
    const effectiveEnv: HostEnv = production ? "prod" : clusterEnv;
    saveClusterPrefs(scope, {
      displayName: displayName.trim().slice(0, 80) || undefined,
      defaultNamespace: defaultNamespace.trim() || undefined,
      debugImage: debugImage.trim() || undefined,
      debugProfile: debugProfile || undefined,
      nodeShellImage: nodeShellImage.trim() || undefined,
      production: effectiveEnv === "prod",
      env: effectiveEnv || undefined,
      accentColor: accentColor || undefined,
      iconDataUrl: iconDataUrl || undefined,
      groupName: groupName.trim() || undefined,
      metricsServiceAddress: metricsServiceAddress.trim() || undefined,
      metricsPathPrefix: metricsPathPrefix.trim() || undefined,
    });
    setClusterColorsEnabled(globalColors);
    syncClusterEnvToStore(scope, effectiveEnv);
    setSavedNotice("已保存当前集群偏好设置。");
    onSaved?.(defaultNamespace.trim());
  }

  function reset() {
    clearClusterPrefs(scope);
    syncClusterEnvToStore(scope, "");
    setDisplayName("");
    setDefaultNamespace("");
    setDebugImage("busybox:1.36");
    setDebugProfile("general");
    setNodeShellImage("docker.io/library/alpine:3.22");
    setClusterEnv("");
    setProduction(false);
    setAccentColor("");
    setIconDataUrl("");
    setGroupName("");
    setMetricsServiceAddress("");
    setMetricsPathPrefix("");
    setSavedNotice("已恢复该集群的默认偏好。");
  }

  const previewTitle = displayName.trim() || label;
  const previewAppearance = resolveClusterAppearance(scope, previewTitle);
  const effectivePreviewColor = accentColor || previewAppearance.color || "#9ea4b0";

  return (
    <section aria-label="集群偏好设置" className="min-w-0 p-4 text-xs">
      <div className="flex items-center justify-between gap-2 border-b border-edge pb-2">
        <div className="flex min-w-0 flex-1 items-center gap-2 font-medium">
          <Settings2 size={14} className="shrink-0" aria-hidden="true" />
          <h3 className="truncate" title={previewTitle}>
            集群偏好设置 <span className="ml-2 font-normal text-weak">{previewTitle}</span>
          </h3>
        </div>
        <button
          type="button"
          className="toolbar-button shrink-0"
          aria-label="关闭集群偏好设置"
          onClick={onClose}
        >
          <X size={14} aria-hidden="true" />
        </button>
      </div>
      <div className="mt-3 grid grid-cols-[repeat(auto-fit,minmax(min(100%,224px),1fr))] gap-3">
        <label className="col-span-full grid gap-1">
          <span>集群显示名称</span>
          <input
            aria-label="集群显示名称"
            placeholder={scope.context}
            maxLength={80}
            className="min-w-0 rounded border border-edge bg-raised px-2 py-1.5"
            value={displayName}
            onChange={(e) => setDisplayName(e.target.value)}
          />
        </label>
        <label className="grid gap-1">
          <span>默认命名空间</span>
          <Select
            aria-label="默认命名空间"
            value={defaultNamespace}
            options={[
              { value: "", label: "跟随 kubeconfig / 全部" },
              ...namespaces.map((ns) => ({ value: ns, label: ns })),
            ]}
            onValueChange={setDefaultNamespace}
          />
        </label>
        <label className="grid gap-1">
          <span>{t("kube.prefs.podPolicy")}</span>
          <Select
            aria-label="Pod 调试默认安全策略"
            value={debugProfile}
            options={debugProfiles}
            onValueChange={setDebugProfile}
          />
        </label>
        <label className="grid gap-1">
          <span>Pod 调试默认镜像</span>
          <input
            aria-label="Pod 调试默认镜像"
            className="min-w-0 rounded border border-edge bg-raised px-2 py-1.5 font-mono"
            value={debugImage}
            onChange={(e) => setDebugImage(e.target.value)}
          />
        </label>
        <label className="grid gap-1">
          <span>节点 Shell 默认镜像</span>
          <input
            aria-label="节点 Shell 默认镜像"
            className="min-w-0 rounded border border-edge bg-raised px-2 py-1.5 font-mono"
            value={nodeShellImage}
            onChange={(e) => setNodeShellImage(e.target.value)}
          />
        </label>
        <label className="grid gap-1">
          <span>{t("kube.prefs.envTag")}</span>
          <Select
            aria-label="集群环境标签"
            value={clusterEnv}
            options={clusterEnvOptions}
            onValueChange={handleEnvChange}
          />
        </label>
        <label className="grid gap-1">
          <span>集群分组</span>
          <input
            aria-label="集群分组"
            placeholder="例如：Production / Staging / Edge-K3s"
            className="min-w-0 rounded border border-edge bg-raised px-2 py-1.5"
            value={groupName}
            onChange={(e) => setGroupName(e.target.value)}
          />
        </label>
        <label className="grid gap-1">
          <span>{t("kube.prefs.metricsAddress")}</span>
          <input
            aria-label="指标服务地址"
            placeholder="monitoring/prometheus-operated:9090"
            className="min-w-0 rounded border border-edge bg-raised px-2 py-1.5 font-mono"
            value={metricsServiceAddress}
            onChange={(e) => setMetricsServiceAddress(e.target.value)}
          />
        </label>
        <label className="grid gap-1">
          <span>指标代理路径前缀</span>
          <input
            aria-label="指标路径前缀"
            placeholder="例如：/prometheus 或 /select/0/prometheus"
            className="min-w-0 rounded border border-edge bg-raised px-2 py-1.5 font-mono"
            value={metricsPathPrefix}
            onChange={(e) => setMetricsPathPrefix(e.target.value)}
          />
        </label>
        <div className="col-span-full space-y-2 rounded-lg border border-edge bg-bg/60 p-3">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <span className="inline-flex items-center gap-1.5 font-medium text-neutral-200">
              <Palette size={13} aria-hidden="true" />
              集群外观
            </span>
            <label className="flex cursor-pointer items-center gap-1.5 text-[11px] text-weak">
              <input
                type="checkbox"
                checked={globalColors}
                onChange={(e) => setGlobalColors(e.target.checked)}
              />
              全局按颜色区分集群
            </label>
          </div>
          <div className="flex flex-wrap items-center gap-3">
            <div className="flex items-center gap-2">
              {iconDataUrl ? (
                <img
                  src={iconDataUrl}
                  alt={label}
                  className="size-8 rounded-lg border border-edge object-cover"
                />
              ) : (
                <span
                  className="flex size-8 items-center justify-center rounded-lg text-xs font-semibold text-bg"
                  style={{ backgroundColor: effectivePreviewColor }}
                >
                  {clusterMonogram(label)}
                </span>
              )}
              <label className="toolbar-button cursor-pointer">
                <Upload size={11} />
                上传图标
                <input
                  type="file"
                  accept="image/png,image/jpeg,image/webp,image/svg+xml"
                  className="hidden"
                  onChange={handleIconUpload}
                />
              </label>
              {iconDataUrl && (
                <button
                  type="button"
                  onClick={() => setIconDataUrl("")}
                  className="text-[11px] text-weak hover:text-danger"
                >
                  清除图标
                </button>
              )}
            </div>
            <div className="flex flex-wrap items-center gap-1.5">
              <button
                type="button"
                onClick={() => setAccentColor("")}
                className={`rounded border px-2 py-0.5 text-[11px] ${
                  accentColor === ""
                    ? "border-accent bg-accent/15 text-neutral-100"
                    : "border-edge bg-panel text-weak"
                }`}
              >
                自动
              </button>
              {CLUSTER_ACCENT_SWATCHES.map((swatch) => (
                <button
                  key={swatch.id}
                  type="button"
                  title={swatch.label}
                  aria-label={swatch.label}
                  onClick={() => setAccentColor(swatch.hex)}
                  className={`size-5 rounded-full border-2 transition-transform ${
                    accentColor === swatch.hex
                      ? "scale-110 border-white"
                      : "border-transparent hover:scale-105"
                  }`}
                  style={{ backgroundColor: swatch.hex }}
                />
              ))}
            </div>
          </div>
        </div>
        <label
          title="顶部显示 PROD 红标，Helm 变更等高危操作要求输入目标名二次确认，且默认排除在 MCP 白名单外"
          className="col-span-full flex cursor-pointer items-center gap-2 rounded border border-danger/30 bg-danger/5 px-3 py-2 text-xs"
        >
          <input
            type="checkbox"
            checked={production}
            onChange={(e) => handleProductionChange(e.currentTarget.checked)}
            className="accent-danger"
          />
          <span>标记为生产集群（PROD 红标 · 高危二次确认 · 默认排除 MCP）</span>
        </label>
        <KubeKubectlVersionCard />
      </div>
      <div className="mt-3 flex flex-wrap items-center gap-2">
        <button type="button" className="toolbar-button text-accent" onClick={save}>
          保存集群偏好
        </button>
        <button type="button" className="toolbar-button" onClick={reset}>
          恢复默认
        </button>
        {savedNotice && (
          <span role="status" className="text-ok">
            {savedNotice}
          </span>
        )}
      </div>
    </section>
  );
}
