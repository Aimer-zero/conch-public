import { useMemo, useState, type ReactNode } from "react";
import {
  Activity,
  Anchor,
  Bell,
  Clock,
  Columns2,
  Container,
  Cpu,
  Database,
  FileCog,
  FileText,
  Gauge,
  GitBranch,
  GitCommit,
  HardDrive,
  Split,
  KeyRound,
  Layers2,
  Link2,
  ListOrdered,
  Network,
  Package,
  Puzzle,
  Radio,
  Route,
  Send,
  Server,
  Tag,
  Workflow,
  Shield,
  SlidersHorizontal,
  UserRound,
  type LucideIcon,
} from "lucide-react";
import { KubernetesDataTable } from "./KubernetesDataTable";
import { KubeProperty, KubeSection, KubernetesDrawer } from "./KubernetesDrawer";
import { KubernetesCelInspector } from "./KubernetesCelInspector";
import { KubernetesCompareModal, type CompareResourceSnapshot } from "./KubernetesCompareModal";
import type { KubePage, KubeResourceKind, KubeResourceRow, KubeScope } from "../../lib/kube";
import { kubeFluxViews, kubeEventName, recentKubeEvents } from "../../lib/kube";
import { useI18nStore, tr } from "../../lib/i18n";
import { resourceSearchFields, useKubeSearch, type KubeSearchMode } from "../../lib/kubeResourceSearch";
import {
  executeExtensionTarget,
  extractExtensionField,
  getExtensionColumnsForKind,
  getExtensionDetailsSectionsForKind,
  getExtensionRowActionsForKind,
  interpolateExtensionTarget,
  useInstalledExtensions,
} from "../../lib/extensionsRuntime";
import { KubernetesSearchStatus } from "./KubernetesResourceSearch";
import type { useKubernetesNodeUsage } from "./useKubernetesNodeUsage";
import { extractNodeAllocatable } from "./KubeNodeCapacityBars";
import "../../styles/kube-m6.css";

export const kubeResourceViews = {
  statefulSets: {
    label: "StatefulSets",
    icon: Database,
    columns: ["就绪", "副本", "镜像"],
    clusterWide: false,
  },
  daemonSets: {
    label: "DaemonSets",
    icon: Server,
    columns: ["就绪", "当前节点", "镜像"],
    clusterWide: false,
  },
  replicaSets: { label: "ReplicaSets", icon: Layers2, columns: ["就绪", "副本", "镜像"], clusterWide: false },
  replicationControllers: {
    label: "ReplicationControllers",
    icon: Layers2,
    columns: ["就绪", "副本", "镜像"],
    clusterWide: false,
  },
  jobs: { label: "Jobs", icon: Workflow, columns: ["完成", "运行中", "失败"], clusterWide: false },
  cronJobs: {
    label: "CronJobs",
    icon: Clock,
    columns: ["调度表达式", "已暂停", "活动任务"],
    clusterWide: false,
  },
  kedaScaledObjects: {
    label: "ScaledObjects",
    icon: Gauge,
    columns: ["状态", "伸缩目标", "触发器"],
    clusterWide: false,
  },
  kedaTriggerAuthentications: {
    label: "TriggerAuthentications",
    icon: Gauge,
    columns: ["认证来源", "ScaledObjects", "ScaledJobs"],
    clusterWide: false,
  },
  kedaClusterTriggerAuthentications: {
    label: "ClusterTriggerAuthentications",
    icon: Gauge,
    columns: ["认证来源", "ScaledObjects", "ScaledJobs"],
    clusterWide: true,
  },
  kedaScaledJobs: {
    label: "ScaledJobs",
    icon: Gauge,
    columns: ["状态", "作业", "触发器"],
    clusterWide: false,
  },
  karpenterNodePools: {
    label: "NodePools",
    icon: Server,
    columns: ["状态", "节点类", "节点数"],
    clusterWide: true,
  },
  karpenterNodeClasses: {
    label: "NodeClasses",
    icon: Server,
    columns: ["状态", "云厂商类型", "镜像 / 网络配置"],
    clusterWide: true,
  },
  karpenterNodeClaims: {
    label: "NodeClaims",
    icon: Server,
    columns: ["状态", "节点池", "节点"],
    clusterWide: true,
  },
  horizontalPodAutoscalers: {
    label: "HPA",
    icon: Gauge,
    columns: ["伸缩目标", "副本范围", "当前副本"],
    clusterWide: false,
  },
  verticalPodAutoscalers: {
    label: "VPA",
    icon: Gauge,
    columns: ["伸缩目标", "更新模式", "资源推荐"],
    clusterWide: false,
  },
  podDisruptionBudgets: {
    label: "PDB",
    icon: Shield,
    columns: ["可驱逐", "当前健康", "期望健康"],
    clusterWide: false,
  },
  nodes: { label: "节点", icon: Server, columns: ["状态", "节点 IP", "角色 / Kubelet"], clusterWide: true },
  endpointSlices: {
    label: "EndpointSlices",
    icon: Split,
    columns: ["Service", "地址类型", "就绪 / 总数"],
    clusterWide: false,
  },
  endpoints: {
    label: "Endpoints",
    icon: Split,
    columns: ["就绪 / 总数", "就绪地址", "端口"],
    clusterWide: false,
  },
  services: {
    label: "Services",
    icon: Network,
    columns: ["类型", "IP（集群 / 外部）", "端口 / NodePort"],
    clusterWide: false,
  },
  ingresses: {
    label: "Ingresses",
    icon: Route,
    columns: ["IngressClass", "主机", "地址"],
    clusterWide: false,
  },
  ingressClasses: {
    label: "IngressClasses",
    icon: Route,
    columns: ["控制器", "默认", "参数引用"],
    clusterWide: true,
  },
  persistentVolumeClaims: {
    label: "PVC",
    icon: FileText,
    columns: ["阶段", "StorageClass", "已绑定容量"],
    clusterWide: false,
  },
  persistentVolumes: {
    label: "PV",
    icon: HardDrive,
    columns: ["阶段", "StorageClass", "容量"],
    clusterWide: true,
  },
  storageClasses: {
    label: "StorageClass",
    icon: Layers2,
    columns: ["Provisioner", "回收策略", "默认"],
    clusterWide: true,
  },
  volumeAttachments: {
    label: "VolumeAttachments",
    icon: Link2,
    columns: ["CSI 驱动", "节点", "状态"],
    clusterWide: true,
  },
  csiDrivers: {
    label: "CSIDrivers",
    icon: HardDrive,
    columns: ["需要挂载", "传入 Pod 信息", "生命周期模式"],
    clusterWide: true,
  },
  csiNodes: { label: "CSINodes", icon: Server, columns: ["驱动数", "CSI 驱动", "拓扑键"], clusterWide: true },
  configMaps: {
    label: "ConfigMaps",
    icon: FileCog,
    columns: ["文本键", "二进制键", "不可变"],
    clusterWide: false,
  },
  podTemplates: {
    label: "PodTemplates",
    icon: Container,
    columns: ["容器数", "主镜像", "创建时间"],
    clusterWide: false,
  },
  resourceQuotas: {
    label: "ResourceQuotas",
    icon: Gauge,
    columns: ["统计项", "已用", "上限"],
    clusterWide: false,
  },
  limitRanges: {
    label: "LimitRanges",
    icon: SlidersHorizontal,
    columns: ["类型", "规则数", "默认请求"],
    clusterWide: false,
  },
  leases: { label: "Leases", icon: Clock, columns: ["持有者", "续约时间", "租期时长"], clusterWide: false },
  controllerRevisions: {
    label: "ControllerRevisions",
    icon: GitCommit,
    columns: ["修订", "所属控制器", "创建时间"],
    clusterWide: false,
  },
  priorityClasses: {
    label: "PriorityClasses",
    icon: ListOrdered,
    columns: ["优先级", "全局默认", "抢占策略"],
    clusterWide: true,
  },
  runtimeClasses: {
    label: "RuntimeClasses",
    icon: Container,
    columns: ["运行时 Handler", "节点选择器", "Pod 额外开销"],
    clusterWide: true,
  },
  mutatingWebhookConfigurations: {
    label: "MutatingWebhooks",
    icon: Shield,
    columns: ["Webhook 数", "失败策略", "目标服务 / 地址"],
    clusterWide: true,
  },
  validatingWebhookConfigurations: {
    label: "ValidatingWebhooks",
    icon: Shield,
    columns: ["Webhook 数", "失败策略", "目标服务 / 地址"],
    clusterWide: true,
  },
  validatingAdmissionPolicies: {
    label: "AdmissionPolicies",
    icon: Shield,
    columns: ["失败策略", "校验数", "规则数"],
    clusterWide: true,
  },
  validatingAdmissionPolicyBindings: {
    label: "PolicyBindings",
    icon: Link2,
    columns: ["绑定策略", "生效动作", "参数引用"],
    clusterWide: true,
  },
  mutatingAdmissionPolicies: {
    label: "MutatingPolicies",
    icon: Shield,
    columns: ["失败策略", "变更数", "规则数"],
    clusterWide: true,
  },
  mutatingAdmissionPolicyBindings: {
    label: "MutatingBindings",
    icon: Link2,
    columns: ["绑定策略", "重入策略", "参数引用"],
    clusterWide: true,
  },
  namespaces: {
    label: "命名空间",
    icon: Layers2,
    columns: ["阶段", "标签数", "创建时间"],
    clusterWide: true,
  },
  events: { label: "事件", icon: Clock, columns: ["类型", "原因", "最后出现"], clusterWide: false },
  helmCharts: {
    label: "Charts",
    icon: Package,
    columns: ["Chart 版本", "应用版本", "描述"],
    clusterWide: true,
  },
  helmReleases: { label: "Releases", icon: Anchor, columns: ["状态", "Chart", "修订"], clusterWide: false },
  serviceAccounts: {
    label: "Service Accounts",
    icon: UserRound,
    columns: ["Secret 引用", "镜像凭据", "自动挂载令牌"],
    clusterWide: false,
  },
  roles: { label: "Roles", icon: KeyRound, columns: ["规则数", "聚合", "创建时间"], clusterWide: false },
  clusterRoles: {
    label: "Cluster Roles",
    icon: Shield,
    columns: ["规则数", "聚合", "创建时间"],
    clusterWide: true,
  },
  roleBindings: {
    label: "Role Bindings",
    icon: Link2,
    columns: ["角色", "角色类型", "绑定对象数"],
    clusterWide: false,
  },
  clusterRoleBindings: {
    label: "Cluster Role Bindings",
    icon: Link2,
    columns: ["角色", "角色类型", "绑定对象数"],
    clusterWide: true,
  },
  argoApplications: {
    label: "Argo CD Applications",
    icon: GitBranch,
    columns: ["同步", "健康", "修订"],
    clusterWide: false,
  },
  argoApplicationSets: {
    label: "ApplicationSets",
    icon: Layers2,
    columns: ["生成器", "生成状态", "项目"],
    clusterWide: false,
  },
  argoProjects: {
    label: "AppProjects",
    icon: Shield,
    columns: ["描述", "源仓库数", "目标数"],
    clusterWide: false,
  },
  argoRepositories: {
    label: "Argo CD 仓库",
    icon: GitCommit,
    columns: ["类型", "仓库地址", "项目"],
    clusterWide: false,
  },
  argoClusters: {
    label: "Argo CD 目标集群",
    icon: Server,
    columns: ["集群名称", "Kubernetes API", "项目"],
    clusterWide: false,
  },
  fluxKustomizations: {
    label: "Flux Kustomizations",
    icon: Workflow,
    columns: ["Ready", "已应用版本", "尝试版本"],
    clusterWide: false,
  },
  fluxHelmReleases: {
    label: "Flux HelmReleases",
    icon: Anchor,
    columns: ["Ready", "已部署 Chart", "尝试版本"],
    clusterWide: false,
  },
  fluxGitRepositories: {
    label: "GitRepositories",
    icon: GitBranch,
    columns: ["Ready", "Artifact 修订", "原因"],
    clusterWide: false,
  },
  fluxOCIRepositories: {
    label: "OCIRepositories",
    icon: Package,
    columns: ["Ready", "Artifact 修订", "原因"],
    clusterWide: false,
  },
  fluxHelmRepositories: {
    label: "HelmRepositories",
    icon: Anchor,
    columns: ["Ready", "Artifact 修订", "原因"],
    clusterWide: false,
  },
  fluxHelmCharts: {
    label: "Flux HelmCharts",
    icon: Package,
    columns: ["Ready", "Artifact 修订", "原因"],
    clusterWide: false,
  },
  fluxBuckets: {
    label: "Buckets",
    icon: Database,
    columns: ["Ready", "Artifact 修订", "原因"],
    clusterWide: false,
  },
  fluxExternalArtifacts: {
    label: "ExternalArtifacts",
    icon: FileText,
    columns: ["Ready", "Artifact 修订", "原因"],
    clusterWide: false,
  },
  fluxImageRepositories: {
    label: "ImageRepositories",
    icon: Package,
    columns: ["Ready", "镜像", "原因"],
    clusterWide: false,
  },
  fluxImagePolicies: {
    label: "ImagePolicies",
    icon: Tag,
    columns: ["Ready", "选中的标签", "原因"],
    clusterWide: false,
  },
  fluxImageUpdateAutomations: {
    label: "ImageUpdateAutomations",
    icon: GitCommit,
    columns: ["Ready", "上次推送提交", "原因"],
    clusterWide: false,
  },
  fluxAlerts: {
    label: "Alerts",
    icon: Bell,
    columns: ["严重级别", "Provider", "事件来源数"],
    clusterWide: false,
  },
  fluxProviders: {
    label: "Providers",
    icon: Send,
    columns: ["类型", "凭据引用", "频道"],
    clusterWide: false,
  },
  fluxReceivers: { label: "Receivers", icon: Radio, columns: ["Ready", "类型", "原因"], clusterWide: false },
  vulnerabilityReports: {
    label: "镜像漏洞",
    icon: Shield,
    columns: ["镜像", "严重", "高危"],
    clusterWide: false,
  },
  externalSecrets: {
    label: "External Secrets",
    icon: KeyRound,
    columns: ["同步状态", "密钥存储", "目标 Secret"],
    clusterWide: false,
  },
  secrets: { label: "Secrets", icon: KeyRound, columns: ["类型", "键数", "创建时间"], clusterWide: false },
  networkPolicies: {
    label: "NetworkPolicies",
    icon: Shield,
    columns: ["策略类型", "标签数", "入站 / 出站"],
    clusterWide: false,
  },
  gatewayClasses: {
    label: "GatewayClasses",
    icon: Network,
    columns: ["控制器", "Accepted", "说明"],
    clusterWide: true,
  },
  gateways: {
    label: "Gateways",
    icon: Network,
    columns: ["Class", "Programmed", "地址"],
    clusterWide: false,
  },
  httpRoutes: {
    label: "HTTPRoutes",
    icon: Network,
    columns: ["主机名", "规则数", "已接入"],
    clusterWide: false,
  },
  grpcRoutes: {
    label: "GRPCRoutes",
    icon: Route,
    columns: ["主机名", "规则数", "已接入"],
    clusterWide: false,
  },
  tcpRoutes: {
    label: "TCPRoutes",
    icon: Route,
    columns: ["后端服务", "规则数", "已接入"],
    clusterWide: false,
  },
  udpRoutes: {
    label: "UDPRoutes",
    icon: Route,
    columns: ["后端服务", "规则数", "已接入"],
    clusterWide: false,
  },
  tlsRoutes: {
    label: "TLSRoutes",
    icon: Route,
    columns: ["主机名", "规则数", "已接入"],
    clusterWide: false,
  },
  listenerSets: {
    label: "ListenerSets",
    icon: Network,
    columns: ["父级 Gateway", "监听器数", "状态"],
    clusterWide: false,
  },
  referenceGrants: {
    label: "ReferenceGrants",
    icon: Shield,
    columns: ["来源命名空间", "目标类型", "目标名称"],
    clusterWide: false,
  },
  backendTlsPolicies: {
    label: "BackendTLSPolicies",
    icon: KeyRound,
    columns: ["目标资源", "SNI", "策略状态"],
    clusterWide: false,
  },
  argoAnalysisRuns: {
    label: "Argo AnalysisRuns",
    icon: Activity,
    columns: ["状态", "指标数", "完成时间"],
    clusterWide: false,
  },
  argoAnalysisTemplates: {
    label: "AnalysisTemplates",
    icon: FileCog,
    columns: ["指标数", "参数数", "引用模板数"],
    clusterWide: false,
  },
  argoClusterAnalysisTemplates: {
    label: "ClusterAnalysisTemplates",
    icon: Layers2,
    columns: ["指标数", "参数数", "引用模板数"],
    clusterWide: true,
  },
  argoExperiments: {
    label: "Argo Experiments",
    icon: Split,
    columns: ["状态", "持续时间", "可用时间"],
    clusterWide: false,
  },
  resourceClaims: {
    label: "ResourceClaims",
    icon: KeyRound,
    columns: ["分配状态", "设备类别", "预留数"],
    clusterWide: false,
  },
  resourceClaimTemplates: {
    label: "ResourceClaimTemplates",
    icon: FileCog,
    columns: ["设备类别", "请求选项", "创建时间"],
    clusterWide: false,
  },
  deviceClasses: {
    label: "DeviceClasses",
    icon: Cpu,
    columns: ["驱动", "选择器数", "扩展资源名"],
    clusterWide: true,
  },
  resourceSlices: {
    label: "ResourceSlices",
    icon: Layers2,
    columns: ["驱动", "设备池", "设备数"],
    clusterWide: true,
  },
  argoRollouts: {
    label: "Argo Rollouts",
    icon: GitBranch,
    columns: ["状态", "策略", "就绪"],
    clusterWide: false,
  },
  customDefinitions: {
    label: "资源定义",
    icon: Puzzle,
    columns: ["API Group", "Kind", "作用域"],
    clusterWide: true,
  },
  customInstances: {
    label: "资源实例",
    icon: Layers2,
    columns: ["阶段", "标签数", "创建时间"],
    clusterWide: false,
  },
} satisfies Record<
  KubeResourceKind,
  { label: string; icon: LucideIcon; columns: [string, string, string]; clusterWide: boolean }
>;

export function isKubeResource(view: string): view is KubeResourceKind {
  return Object.prototype.hasOwnProperty.call(kubeResourceViews, view);
}

const kubeResourceViewsEn: Record<KubeResourceKind, { label?: string; columns: [string, string, string] }> = {
  statefulSets: { columns: ["Ready", "Replicas", "Image"] },
  daemonSets: { columns: ["Ready", "Current Nodes", "Image"] },
  replicaSets: { columns: ["Ready", "Replicas", "Image"] },
  replicationControllers: { columns: ["Ready", "Replicas", "Image"] },
  jobs: { columns: ["Completed", "Running", "Failed"] },
  cronJobs: { columns: ["Schedule", "Suspended", "Active Jobs"] },
  kedaScaledObjects: { columns: ["State", "Target", "Triggers"] },
  kedaTriggerAuthentications: { columns: ["Authentication sources", "ScaledObjects", "ScaledJobs"] },
  kedaClusterTriggerAuthentications: { columns: ["Authentication sources", "ScaledObjects", "ScaledJobs"] },
  kedaScaledJobs: { columns: ["State", "Job", "Triggers"] },
  karpenterNodePools: { columns: ["State", "Node Class", "Nodes"] },
  karpenterNodeClasses: { columns: ["State", "Provider Class", "Image / Network"] },
  karpenterNodeClaims: { columns: ["State", "Node Pool", "Node"] },
  horizontalPodAutoscalers: { columns: ["Scale Target", "Replica Range", "Current Replicas"] },
  verticalPodAutoscalers: { columns: ["Scale Target", "Update Mode", "Recommendations"] },
  podDisruptionBudgets: { columns: ["Allowed Disruptions", "Current Healthy", "Desired Healthy"] },
  nodes: { label: "Nodes", columns: ["Status", "Node IP", "Role / Kubelet"] },
  endpointSlices: { columns: ["Service", "Address Type", "Ready / Total"] },
  endpoints: { columns: ["Ready / Total", "Ready Addresses", "Ports"] },
  services: { columns: ["Type", "IP (Cluster / External)", "Ports / NodePort"] },
  ingresses: { columns: ["IngressClass", "Hosts", "Address"] },
  ingressClasses: { columns: ["Controller", "Default", "Parameters"] },
  persistentVolumeClaims: { columns: ["Phase", "StorageClass", "Bound Capacity"] },
  persistentVolumes: { columns: ["Phase", "StorageClass", "Capacity"] },
  storageClasses: { columns: ["Provisioner", "Reclaim Policy", "Default"] },
  volumeAttachments: { columns: ["CSI Driver", "Node", "Status"] },
  csiDrivers: { columns: ["Attach Required", "Pod Info on Mount", "Lifecycle Modes"] },
  csiNodes: { columns: ["Drivers", "CSI Drivers", "Topology Keys"] },
  configMaps: { columns: ["Data Keys", "Binary Keys", "Immutable"] },
  podTemplates: { columns: ["Containers", "Primary Image", "Created"] },
  resourceQuotas: { columns: ["Resources", "Used", "Hard Limit"] },
  limitRanges: { columns: ["Type", "Rules", "Default Request"] },
  leases: { columns: ["Holder", "Renew Time", "Lease Duration"] },
  controllerRevisions: { columns: ["Revision", "Owner Controller", "Created"] },
  priorityClasses: { columns: ["Priority", "Global Default", "Preemption Policy"] },
  runtimeClasses: { columns: ["Runtime Handler", "Node Selector", "Pod Overhead"] },
  mutatingWebhookConfigurations: { columns: ["Webhooks", "Failure Policy", "Target Service / URL"] },
  validatingWebhookConfigurations: { columns: ["Webhooks", "Failure Policy", "Target Service / URL"] },
  validatingAdmissionPolicies: { columns: ["Failure Policy", "Validations", "Rules"] },
  validatingAdmissionPolicyBindings: { columns: ["Policy Name", "Validation Actions", "Param Ref"] },
  mutatingAdmissionPolicies: { columns: ["Failure Policy", "Mutations", "Rules"] },
  mutatingAdmissionPolicyBindings: { columns: ["Policy Name", "Reinvocation", "Param Ref"] },
  namespaces: { label: "Namespaces", columns: ["Phase", "Labels", "Created"] },
  events: { label: "Events", columns: ["Type", "Reason", "Last Seen"] },
  helmCharts: { columns: ["Chart Version", "App Version", "Description"] },
  helmReleases: { columns: ["Status", "Chart", "Revision"] },
  serviceAccounts: { columns: ["Secrets", "Image Pull Secrets", "Auto-mount Token"] },
  roles: { columns: ["Rules", "Aggregation", "Created"] },
  clusterRoles: { columns: ["Rules", "Aggregation", "Created"] },
  roleBindings: { columns: ["Role", "Role Kind", "Subjects"] },
  clusterRoleBindings: { columns: ["Role", "Role Kind", "Subjects"] },
  argoApplications: { columns: ["Sync", "Health", "Revision"] },
  argoApplicationSets: { columns: ["Generators", "Status", "Project"] },
  argoProjects: { columns: ["Description", "Source Repos", "Destinations"] },
  argoRepositories: { label: "Argo CD Repositories", columns: ["Type", "Repository URL", "Project"] },
  argoClusters: { label: "Argo CD Clusters", columns: ["Cluster Name", "Kubernetes API", "Project"] },
  fluxKustomizations: { columns: ["Ready", "Applied Revision", "Attempted Revision"] },
  fluxHelmReleases: { columns: ["Ready", "Deployed Chart", "Attempted Revision"] },
  fluxGitRepositories: { columns: ["Ready", "Artifact Revision", "Reason"] },
  fluxOCIRepositories: { columns: ["Ready", "Artifact Revision", "Reason"] },
  fluxHelmRepositories: { columns: ["Ready", "Artifact Revision", "Reason"] },
  fluxHelmCharts: { columns: ["Ready", "Artifact Revision", "Reason"] },
  fluxBuckets: { columns: ["Ready", "Artifact Revision", "Reason"] },
  fluxExternalArtifacts: { columns: ["Ready", "Artifact Revision", "Reason"] },
  fluxImageRepositories: { columns: ["Ready", "Image", "Reason"] },
  fluxImagePolicies: { columns: ["Ready", "Selected Tag", "Reason"] },
  fluxImageUpdateAutomations: { columns: ["Ready", "Last Push Commit", "Reason"] },
  fluxAlerts: { columns: ["Severity", "Provider", "Event Sources"] },
  fluxProviders: { columns: ["Type", "Secret Ref", "Channel"] },
  fluxReceivers: { columns: ["Ready", "Type", "Reason"] },
  vulnerabilityReports: { label: "Image Vulnerabilities", columns: ["Image", "Critical", "High"] },
  externalSecrets: { columns: ["Sync state", "Store", "Target Secret"] },
  secrets: { columns: ["Type", "Keys", "Created"] },
  networkPolicies: { columns: ["Policy Types", "Labels", "Ingress / Egress"] },
  gatewayClasses: { columns: ["Controller", "Accepted", "Description"] },
  gateways: { columns: ["Class", "Programmed", "Addresses"] },
  httpRoutes: { columns: ["Hostnames", "Rules", "Attached"] },
  grpcRoutes: { columns: ["Hostnames", "Rules", "Attached"] },
  tcpRoutes: { columns: ["Backends", "Rules", "Attached"] },
  udpRoutes: { columns: ["Backends", "Rules", "Attached"] },
  tlsRoutes: { columns: ["Hostnames", "Rules", "Attached"] },
  listenerSets: { columns: ["Parent Gateway", "Listeners", "Programmed"] },
  referenceGrants: { columns: ["From Namespace", "To Kind", "To Name"] },
  backendTlsPolicies: { columns: ["Target Ref", "SNI", "Policy Status"] },
  argoAnalysisRuns: { columns: ["Status", "Metrics", "Completed"] },
  argoAnalysisTemplates: { columns: ["Metrics", "Args", "Template Refs"] },
  argoClusterAnalysisTemplates: { columns: ["Metrics", "Args", "Template Refs"] },
  argoExperiments: { columns: ["Status", "Duration", "Available At"] },
  resourceClaims: { columns: ["Allocation", "Device Class", "Reservations"] },
  resourceClaimTemplates: { columns: ["Device Class", "Requests", "Created"] },
  deviceClasses: { columns: ["Driver", "Selectors", "Extended Resource"] },
  resourceSlices: { columns: ["Driver", "Pool", "Devices"] },
  argoRollouts: { columns: ["Status", "Strategy", "Ready"] },
  customDefinitions: { label: "Resource Definitions", columns: ["API Group", "Kind", "Scope"] },
  customInstances: { label: "Resource Instances", columns: ["Phase", "Labels", "Created"] },
};

export function KubernetesResourceTable({
  kind,
  scope,
  page,
  query,
  searchMode,
  selected,
  showNamespace,
  drawerMount,
  onSelect,
  renderDetail,
  renderActions,
  renderRowActions,
  renderMetrics,
  renderProperties,
  renderBeforeProperties,
  renderEvents,
  checked,
  onCheck,
  batchToolbar,
  fluxCell,
  wideActions,
  claimUsage,
  nodeUsage,
}: {
  drawerMount: HTMLElement | null;
  kind: KubeResourceKind;
  scope?: KubeScope;
  page: KubePage<KubeResourceRow>;
  query: string;
  searchMode: KubeSearchMode;
  selected: string;
  showNamespace: boolean;
  onSelect: (uid: string) => void;
  renderDetail: (row: KubeResourceRow) => ReactNode;
  renderActions?: (row: KubeResourceRow) => ReactNode;
  renderRowActions?: (row: KubeResourceRow) => ReactNode;
  wideActions?: boolean;
  renderMetrics?: (row: KubeResourceRow) => ReactNode;
  renderProperties?: (row: KubeResourceRow) => ReactNode;
  renderBeforeProperties?: (row: KubeResourceRow) => ReactNode;
  renderEvents?: (row: KubeResourceRow) => ReactNode;
  checked?: string[];
  onCheck?: (uid: string) => void;
  batchToolbar?: ReactNode;
  fluxCell?: (row: KubeResourceRow) => ReactNode;
  claimUsage?: {
    count: (row: KubeResourceRow) => number | undefined;
    notice?: { label: string; detail?: string };
  };
  nodeUsage?: ReturnType<typeof useKubernetesNodeUsage>;
}) {
  const en = useI18nStore((s) => s.locale) === "en";
  const installedExtensions = useInstalledExtensions();
  const extColumns = useMemo(
    () => getExtensionColumnsForKind(installedExtensions, kind),
    [installedExtensions, kind],
  );
  const extSections = useMemo(
    () => getExtensionDetailsSectionsForKind(installedExtensions, kind),
    [installedExtensions, kind],
  );
  const extRowActions = useMemo(
    () => getExtensionRowActionsForKind(installedExtensions, kind),
    [installedExtensions, kind],
  );
  const [warningOnly, setWarningOnly] = useState(false);
  const [pinnedCompare, setPinnedCompare] = useState<CompareResourceSnapshot | null>(null);
  const [comparePair, setComparePair] = useState<[CompareResourceSnapshot, CompareResourceSnapshot] | null>(
    null,
  );
  const view = kubeResourceViews[kind];
  const viewEn = kubeResourceViewsEn[kind];
  const viewLabel = en ? (viewEn.label ?? view.label) : view.label;
  const columnLabels =
    page.columnLabels?.length === 3 ? page.columnLabels : en ? viewEn.columns : view.columns;
  const flux = Object.values(kubeFluxViews).some((value) => value === kind);
  const ordered = useMemo(
    () => (kind === "events" ? recentKubeEvents(page.items) : page.items),
    [kind, page.items],
  );
  const result = useKubeSearch(ordered, query, searchMode, resourceSearchFields);
  const visible = result.rows.filter(
    (item) =>
      !warningOnly ||
      item.attention ||
      (flux && item.details.some(([key, value]) => key === "暂停" && value === "是")),
  );
  const detail = page.items.find((item) => item.uid === selected);
  const properties = detail
    ? new Map<string, string>([
        ...columnLabels.map((label, index): [string, string] => [label, detail.columns[index] || "—"]),
        ...detail.details,
      ])
    : undefined;

  const toolbar = (
    <div className="mr-auto flex min-w-0 flex-wrap items-center gap-x-3 gap-y-1 py-1">
      {(kind === "events" || kind === "nodes" || flux) && (
        <label className="flex items-center gap-2 text-xs text-weak">
          <input type="checkbox" checked={warningOnly} onChange={(e) => setWarningOnly(e.target.checked)} />
          {flux
            ? tr(en, "v27.kube.failedSuspendedOnly")
            : kind === "nodes"
              ? tr(en, "v27.kube.needsAttention")
              : tr(en, "v27.kube.warningsOnly")}
        </label>
      )}
      <p className="text-xs text-weak tabular-nums">
        {en
          ? `Showing ${visible.length} / ${page.items.length}`
          : `显示 ${visible.length} / ${page.items.length}`}
      </p>
      {page.limited && (
        <p role="status" className="text-xs text-warn">
          {en ? `Showing first ${page.items.length} items.` : `仅显示首批 ${page.items.length} 条。`}
        </p>
      )}
      {claimUsage?.notice && (
        <p role="status" className="text-xs text-warn" title={claimUsage.notice.detail}>
          {claimUsage.notice.label}
        </p>
      )}
      {nodeUsage && (
        <>
          <p role="status" className="text-xs text-weak">
            {nodeUsage.notice}
          </p>
          <button
            type="button"
            className="toolbar-button"
            disabled={nodeUsage.pending}
            onClick={nodeUsage.refresh}
          >
            {tr(en, "v27.kube.refreshNodeUsage")}
          </button>
        </>
      )}
      {batchToolbar}
    </div>
  );
  const propertyList = detail && (
    <dl>
      {Array.from(properties ?? [], ([label, value]) => (
        <KubeProperty key={label} label={label}>
          {value}
        </KubeProperty>
      ))}
      {renderProperties?.(detail)}
    </dl>
  );
  return (
    <section className="pb-4" aria-label={en ? `${viewLabel} resources` : `${view.label} 资源`}>
      <KubernetesSearchStatus busy={result.busy} error={result.error} />
      <div className="min-w-0">
        <KubernetesDataTable
          label={en ? `${viewLabel} list` : `${view.label} 列表`}
          exportName={`${kind}.csv`}
          toolbar={toolbar}
          displayName={kind === "events" ? kubeEventName : undefined}
          items={visible}
          selected={selected}
          columns={[
            ...(showNamespace ? [{ label: tr(en, "v27.kube.namespace") }] : []),
            ...(nodeUsage
              ? [
                  {
                    label: "CPU",
                    className: "kube-column-metric w-32 min-w-[116px]",
                    sortValue: (row: KubeResourceRow) => nodeUsage.sample(row)?.cpuCores,
                  },
                  {
                    label: tr(en, "v27.kube.memory"),
                    className: "kube-column-metric w-32 min-w-[116px]",
                    sortValue: (row: KubeResourceRow) => nodeUsage.sample(row)?.memoryBytes,
                  },
                ]
              : []),
            ...columnLabels.map((label, index) =>
              kind === "priorityClasses" && index === 0
                ? { label, numeric: true, sortValue: (row: KubeResourceRow) => Number(row.columns[0]) }
                : { label, extra: index > 0 },
            ),
            ...(claimUsage
              ? [{ label: tr(en, "v27.kube.usedByPods"), numeric: true, sortValue: claimUsage.count }]
              : []),
            ...(fluxCell ? [{ label: "Flux" }] : []),
            ...extColumns.map(({ column }) => ({
              label: column.header,
              extra: true,
            })),
          ]}
          rowLabel={(item) =>
            [item.name, showNamespace && item.namespace, ...item.columns].filter(Boolean).join(" ")
          }
          values={(item) => [
            ...(showNamespace ? [item.namespace] : []),
            ...(nodeUsage
              ? (["cpuCores", "memoryBytes"] as const).map((key) => {
                  const sample = nodeUsage.sample(item);
                  const alloc = extractNodeAllocatable(item.node);
                  const total = key === "cpuCores" ? alloc.cpuCores : alloc.memoryBytes;
                  const used = sample ? sample[key] : undefined;
                  const pct =
                    used !== undefined && total !== null && total > 0
                      ? Math.round((used / total) * 100)
                      : null;
                  const barWidth = pct !== null ? Math.min(100, Math.max(0, pct)) : 0;
                  const barColor =
                    pct !== null && pct >= 90
                      ? "bg-danger"
                      : pct !== null && pct >= 70
                        ? "bg-warn"
                        : key === "cpuCores"
                          ? "bg-neutral-300"
                          : "bg-neutral-400";
                  const label = sample
                    ? key === "cpuCores"
                      ? `${Math.round(sample.cpuCores * 1000)}m`
                      : `${Math.round(sample.memoryBytes / 1048576)} MiB`
                    : "—";
                  const tooltip = sample
                    ? en
                      ? `Sampled ${new Date(sample.timestamp).toLocaleString()}${pct !== null ? ` · Usage ${pct}%` : ""}`
                      : `采样 ${new Date(sample.timestamp).toLocaleString()}${pct !== null ? ` · 使用率 ${pct}%` : ""}`
                    : tr(en, "v27.kube.noFreshMetricSamplesFor");
                  return (
                    <div className="inline-flex flex-col items-end gap-0.5 tabular-nums" title={tooltip}>
                      <span className="inline-flex items-baseline gap-1">
                        <span>{label}</span>
                        {pct !== null && (
                          <span
                            className={`text-[10px] ${pct >= 90 ? "text-danger" : pct >= 70 ? "text-warn" : "text-weak"}`}
                          >
                            {pct}%
                          </span>
                        )}
                      </span>
                      {pct !== null && (
                        <div className="kube-node-inline-track" aria-hidden="true">
                          <div
                            className={`kube-node-inline-fill ${barColor}`}
                            style={{ width: `${barWidth}%` }}
                          />
                        </div>
                      )}
                    </div>
                  );
                })
              : []),
            ...item.columns.map((value, index) => (
              <span className={item.attention && index === 0 ? "text-warn" : undefined} title={value}>
                {value || "—"}
              </span>
            )),
            ...(claimUsage ? [claimUsage.count(item) ?? "—"] : []),
            ...(fluxCell ? [fluxCell(item)] : []),
            ...extColumns.map(({ extensionName, column }) => {
              const extracted = extractExtensionField(item, column.fieldPath);
              return (
                <span
                  key={`${extensionName}:${column.id}`}
                  className="text-neutral-300"
                  title={`${extensionName} · ${column.fieldPath}: ${extracted}`}
                >
                  {extracted}
                </span>
              );
            }),
          ]}
          empty={
            result.busy || result.error
              ? ""
              : page.items.length
                ? tr(en, "v27.kube.noMatchingResources")
                : kind === "helmCharts"
                  ? tr(en, "v27.kube.noChartsAvailableInThe")
                  : tr(en, "v27.kube.noResourcesInTheCurrent")
          }
          onSelect={(item) => onSelect(item.uid)}
          action={renderRowActions}
          wideActions={wideActions || kind === "argoRollouts"}
          checked={checked}
          onCheck={onCheck}
        />
        {detail && (
          <KubernetesDrawer
            key={detail.uid}
            initiallyExpanded={kind === "helmReleases" || kind === "helmCharts"}
            mount={drawerMount}
            label={en ? `${viewLabel} details` : `${view.label} 详情`}
            name={detail.name}
            icon={view.icon}
            scope={detail.namespace || undefined}
            actions={
              <div className="flex flex-wrap items-center gap-1">
                {renderActions?.(detail)}
                {extRowActions.map(({ extensionId, extensionName, action }) => (
                  <button
                    key={`ext-act-${extensionId}-${action.id}`}
                    type="button"
                    title={`${extensionName} · ${action.label}`}
                    onClick={() => {
                      const target = interpolateExtensionTarget(action.targetTemplate, {
                        cluster: scope?.context ?? "",
                        namespace: detail.namespace ?? "",
                        name: detail.name,
                        kind,
                      });
                      executeExtensionTarget(extensionId, target);
                    }}
                    className="toolbar-button"
                  >
                    <Puzzle size={12} aria-hidden="true" />
                    {action.label}
                  </button>
                ))}
                {pinnedCompare && pinnedCompare.row.uid !== detail.uid ? (
                  <button
                    type="button"
                    onClick={() =>
                      setComparePair([
                        pinnedCompare,
                        {
                          kindLabel: viewLabel,
                          row: detail,
                          columnTitles: [columnLabels[0] ?? "", columnLabels[1] ?? "", columnLabels[2] ?? ""],
                        },
                      ])
                    }
                    className="toolbar-button text-accent"
                  >
                    <Columns2 size={12} aria-hidden="true" />
                    {tr(en, "kube.compare.compareWith", { name: pinnedCompare.row.name })}
                  </button>
                ) : (
                  <button
                    type="button"
                    onClick={() =>
                      setPinnedCompare((cur) =>
                        cur?.row.uid === detail.uid
                          ? null
                          : {
                              kindLabel: viewLabel,
                              row: detail,
                              columnTitles: [
                                columnLabels[0] ?? "",
                                columnLabels[1] ?? "",
                                columnLabels[2] ?? "",
                              ],
                            },
                      )
                    }
                    className={`toolbar-button ${pinnedCompare?.row.uid === detail.uid ? "text-accent" : ""}`}
                  >
                    <Columns2 size={12} aria-hidden="true" />
                    {pinnedCompare?.row.uid === detail.uid
                      ? tr(en, "kube.compare.clearPin")
                      : tr(en, "kube.compare.pin")}
                  </button>
                )}
              </div>
            }
            onClose={() => onSelect("")}
          >
            {renderMetrics && (
              <KubeSection title={tr(en, "v27.kube.metrics")}>{renderMetrics(detail)}</KubeSection>
            )}
            {renderBeforeProperties?.(detail)}
            {kind === "helmReleases" ? (
              <details className="border-b border-edge pb-2">
                <summary className="cursor-pointer font-medium">{tr(en, "v27.kube.properties")}</summary>
                {propertyList}
              </details>
            ) : (
              <KubeSection title={tr(en, "v27.kube.properties")}>{propertyList}</KubeSection>
            )}
            {renderDetail(detail)}
            {extSections.map(({ extensionId, extensionName, section }) => (
              <KubeSection
                key={`ext-${extensionId}-${section.id}`}
                title={`${section.title} · ${extensionName}`}
              >
                <dl>
                  {section.fields.map((field) => (
                    <KubeProperty key={`${field.label}:${field.fieldPath}`} label={field.label}>
                      {extractExtensionField(detail, field.fieldPath)}
                    </KubeProperty>
                  ))}
                </dl>
              </KubeSection>
            ))}
            {(kind === "validatingAdmissionPolicies" || kind === "mutatingAdmissionPolicies") && scope && (
              <KubernetesCelInspector
                scope={scope}
                policyName={detail.name}
                mutating={kind === "mutatingAdmissionPolicies"}
              />
            )}
            {renderEvents?.(detail)}
          </KubernetesDrawer>
        )}
        {comparePair && (
          <KubernetesCompareModal
            left={comparePair[0]}
            right={comparePair[1]}
            onClose={() => setComparePair(null)}
          />
        )}
      </div>
    </section>
  );
}
