import { invoke } from "@tauri-apps/api/core";
import type { KubeSecurityCenterReport } from "./kube";

export interface CachedKubectlVersion {
  version: string;
  path: string;
  sizeBytes: number;
}

export interface KubectlVersionsStatus {
  systemVersion?: string | null;
  systemPath: string;
  serverVersion?: string | null;
  activeVersion?: string | null;
  activePath: string;
  activeSource: "managed" | "system" | "missing" | string;
  skewStatus: "ok" | "warn" | "unknown" | string;
  recommendedDownload?: string | null;
  cacheDir: string;
  cachedVersions: CachedKubectlVersion[];
}

export interface HelmChartVersion {
  name: string;
  chartVersion: string;
  appVersion: string;
  description: string;
}

export interface HelmChartDetail {
  chartRef: string;
  version: string;
  appVersion: string;
  description: string;
  readme: string;
  defaultValues: string;
  versions: HelmChartVersion[];
}

export interface LocalDevCluster {
  name: string;
  provider: "kind" | "k3d" | "minikube" | "orbstack" | "colima" | string;
  status: "running" | "stopped" | "unknown" | string;
  k8sVersion: string;
  nodes: number;
  kubeContext: string;
}

export interface LocalDevProviderInfo {
  id: string;
  label: string;
  available: boolean;
  version: string;
}

export interface LocalDevOverview {
  providers: LocalDevProviderInfo[];
  clusters: LocalDevCluster[];
}

export interface RemoteExtensionItem {
  id: string;
  name: string;
  version: string;
  author: string;
  category: string;
  description: string;
  minConchVersion: string;
  compatible: boolean;
  installed: boolean;
  verified: boolean;
  source: "builtin" | "remote" | string;
}

export interface RemoteRegistryResult {
  registryUrl: string;
  fetchedAt: string;
  items: RemoteExtensionItem[];
}

export const clusterToolsIpc = {
  kubectlVersionsStatus: (serverVersion?: string) =>
    invoke<KubectlVersionsStatus>("kube_kubectl_versions_status", {
      serverVersion: serverVersion || null,
    }),
  kubectlDownloadVersion: (version: string, serverVersion?: string) =>
    invoke<KubectlVersionsStatus>("kube_kubectl_download_version", {
      version,
      serverVersion: serverVersion || null,
    }),
  kubectlDeleteVersion: (version: string, serverVersion?: string) =>
    invoke<KubectlVersionsStatus>("kube_kubectl_delete_version", {
      version,
      serverVersion: serverVersion || null,
    }),
  helmChartDetail: (chartRef: string, version?: string) =>
    invoke<HelmChartDetail>("helm_chart_detail", {
      chartRef,
      version: version || null,
    }),
  localDevList: () => invoke<LocalDevOverview>("kube_local_dev_list"),
  localDevAction: (provider: string, name: string, action: "start" | "stop" | "delete") =>
    invoke<string>("kube_local_dev_action", { provider, name, action }),
  localDevCreate: (provider: string, name: string, k8sVersion?: string) =>
    invoke<string>("kube_local_dev_create", {
      provider,
      name,
      k8sVersion: k8sVersion || null,
    }),
  extensionsFetchRegistry: (registryUrl?: string) =>
    invoke<RemoteRegistryResult>("extensions_fetch_registry", {
      registryUrl: registryUrl || null,
    }),
  securityExportSarif: (report: KubeSecurityCenterReport) =>
    invoke<string>("kube_security_export_sarif", { report }),
  securityExportSbom: (report: KubeSecurityCenterReport) =>
    invoke<string>("kube_security_export_sbom", { report }),
  securityExportMarkdown: (report: KubeSecurityCenterReport) =>
    invoke<string>("kube_security_export_markdown", { report }),
};
