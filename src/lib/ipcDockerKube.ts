import { invoke } from "@tauri-apps/api/core";
import type { KubeScope } from "./kube";
import type {
  DockerImageLayer,
  DockerRunContainerArgs,
  DockerRuntimeInfo,
  HelmDiffPreview,
  HelmRepo,
  PodFileEntry,
  RbacPermissionRow,
} from "./types";

const METRICS_UNAVAILABLE_RE =
  /metrics[\s._-]*server|metrics\.k8s\.io|\b404\b|page not found|not found|could not find the requested resource|unavailable|不可用|未安装|未就绪/i;

export function isMetricsUnavailableError(reason: unknown): boolean {
  return METRICS_UNAVAILABLE_RE.test(String(reason ?? ""));
}

export const METRICS_UNAVAILABLE_NOTICE = "集群未安装或未就绪 Metrics Server，暂无法采集实时 CPU/内存用量";

export const ipcDockerKube = {
  dockerLogsFollow: (
    context: string,
    containerId: string,
    tail: number | null,
    timestamps: boolean,
    streamId: string,
  ) =>
    invoke<void>("docker_logs_follow", {
      context,
      containerId,
      tail,
      timestamps,
      streamId,
    }),
  dockerLogsStop: (streamId: string) => invoke<void>("docker_logs_stop", { streamId }),
  dockerExecOpenRemote: (sid: string, sshSid: string, containerId: string, shell?: string | null) =>
    invoke<void>("docker_exec_open_remote", {
      sid,
      sshSid,
      containerId,
      shell: shell ?? null,
    }),
  dockerRunContainer: (args: DockerRunContainerArgs) => invoke<string>("docker_run_container", { ...args }),
  dockerVolumeCreate: (context: string, name: string, driver?: string | null) =>
    invoke<string>("docker_volume_create", {
      context,
      name,
      driver: driver ?? null,
    }),
  dockerNetworkCreate: (context: string, name: string, driver?: string | null, subnet?: string | null) =>
    invoke<string>("docker_network_create", {
      context,
      name,
      driver: driver ?? null,
      subnet: subnet ?? null,
    }),
  dockerNetworkInspect: (context: string, name: string) =>
    invoke<string>("docker_network_inspect", { context, name }),
  dockerImageHistory: (context: string, image: string) =>
    invoke<DockerImageLayer[]>("docker_image_history", { context, image }),
  dockerRuntimeInfo: (context: string) => invoke<DockerRuntimeInfo>("docker_runtime_info", { context }),
  helmRepoList: () => invoke<HelmRepo[]>("helm_repo_list"),
  helmRepoAdd: (name: string, url: string) => invoke<string>("helm_repo_add", { name, url }),
  helmRepoUpdate: () => invoke<string>("helm_repo_update"),
  helmRepoRemove: (name: string) => invoke<string>("helm_repo_remove", { name }),
  helmChartValues: (chart: string, version?: string | null) =>
    invoke<string>("helm_chart_values", { chart, version: version ?? null }),
  helmDiffPreview: (
    scope: KubeScope,
    release: string,
    chart: string,
    valuesYaml: string,
    version?: string | null,
  ) =>
    invoke<HelmDiffPreview>("helm_diff_preview", {
      scope,
      release,
      chart,
      valuesYaml,
      version: version ?? null,
    }),
  kubePodLs: (scope: KubeScope, pod: string, container: string | null, path: string) =>
    invoke<PodFileEntry[]>("kube_pod_ls", { scope, pod, container, path }),
  kubePodReadFile: (
    scope: KubeScope,
    pod: string,
    container: string | null,
    path: string,
    maxBytes?: number,
  ) =>
    invoke<string>("kube_pod_read_file", {
      scope,
      pod,
      container,
      path,
      ...(maxBytes !== undefined ? { maxBytes } : {}),
    }),
  kubeRbacEffective: (
    scope: KubeScope,
    subjectKind: string,
    subjectName: string,
    subjectNamespace?: string | null,
  ) =>
    invoke<RbacPermissionRow[]>("kube_rbac_effective", {
      scope,
      subjectKind,
      subjectName,
      subjectNamespace: subjectNamespace ?? null,
    }),
};
