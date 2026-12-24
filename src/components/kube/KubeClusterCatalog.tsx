import { useEffect, useState } from "react";
import {
  ArrowLeft,
  ArrowRight,
  Cloud,
  FolderSync,
  Layers,
  Monitor,
  Pencil,
  Plus,
  TerminalSquare,
  Trash2,
} from "lucide-react";
import { KUBE_CLUSTER_PREFS_EVENT, saveClusterDisplayName } from "../../lib/kubeClusterPrefs";
import type {
  AksProfile,
  KubeCloudConnection,
  KubeCloudProvider,
  KubeContextInventory,
  KubeDiscoverySource,
} from "../../lib/kube";
import type { ExperimentalFlags } from "../../lib/experimental";
import { KubernetesAksConnect } from "./KubernetesAksConnect";
import { KubernetesCloudConnect, cloudNames } from "./KubernetesCloudConnect";
import { KubernetesCloudDiscovery } from "./KubernetesCloudDiscovery";
import { KubernetesDistroConnect } from "./KubernetesDistroConnect";
import { AksIcon, KubeClusterIcon } from "./KubernetesIcons";
import { KubernetesSshK3sImport } from "./KubernetesSshK3sImport";
import { KubeLocalClustersCard } from "./KubeLocalClustersCard";
import { KubeFavoriteButton } from "./KubeNavSidebar";
import {
  cloudLocation,
  clusterDisplayName,
  clusterKey,
  clusterQualifier,
  clusterScope,
  clusterSource,
  type Cluster,
  type Favorite,
} from "./kubePanelTypes";

export interface KubeClusterCatalogProps {
  cluster: Cluster | undefined;
  pane: boolean;
  adding: boolean;
  connecting: boolean;
  cloudConnecting: KubeCloudProvider | undefined;
  k3sImporting: boolean;
  busy: boolean;
  editing: boolean;
  pending: string;
  local: KubeContextInventory | undefined;
  profiles: AksProfile[];
  clouds: KubeCloudConnection[];
  shownClusters: Cluster[];
  connectedClusters: Cluster[];
  clusterNameCounts: Map<string, number>;
  clusterFilter: string;
  favorites: Favorite[];
  restoreProblem: { key: string; label: string } | undefined;
  restoreCandidate: Cluster | undefined;
  originalSourceRecovered: boolean | undefined;
  experimental: ExperimentalFlags;
  onSetAdding: (adding: boolean) => void;
  onSetAksBusy: (busy: boolean) => void;
  onBackToAdd: () => void;
  onHome: () => void;
  onOpenCluster: (item: Cluster) => void;
  onDismissRestoreProblem: () => void;
  onToggleFavorite: (item: Cluster) => void;
  onUnlink: (item: { id: string; name: string; folder?: boolean }) => void;
  onToggleHomeDiscovery: (enabled: boolean) => void;
  onOpenAksProfile: (profile: AksProfile) => void;
  onOpenCloudConnection: (connection: KubeCloudConnection) => void;
  onTrackCloud: (source: KubeDiscoverySource) => void;
  onK3sImported: (accepted: boolean) => void;
  onLinkConfig: (folder?: boolean) => void;
  onSetK3sImporting: (value: boolean) => void;
  onOpenAks: () => void;
  onSetCloudConnecting: (provider: KubeCloudProvider) => void;
  onRemoveCluster: (item: Cluster) => void;
  hiddenClusterCount?: number;
  onUnhideClusters?: () => void;
  restorePending?: boolean;
}

export function KubeClusterCatalog({
  cluster,
  pane,
  adding,
  connecting,
  cloudConnecting,
  k3sImporting,
  busy,
  editing,
  pending,
  local,
  profiles,
  clouds,
  shownClusters,
  connectedClusters,
  clusterNameCounts,
  clusterFilter,
  favorites,
  restoreProblem,
  restoreCandidate,
  originalSourceRecovered,
  experimental,
  onSetAdding,
  onSetAksBusy,
  onBackToAdd,
  onHome,
  onOpenCluster,
  onDismissRestoreProblem,
  onToggleFavorite,
  onUnlink,
  onToggleHomeDiscovery,
  onOpenAksProfile,
  onOpenCloudConnection,
  onTrackCloud,
  onK3sImported,
  onLinkConfig,
  onSetK3sImporting,
  onOpenAks,
  onSetCloudConnecting,
  onRemoveCluster,
  hiddenClusterCount = 0,
  onUnhideClusters,
  restorePending = false,
}: KubeClusterCatalogProps) {
  const [distroCategory, setDistroCategory] = useState<"china_cloud" | "open_distro" | null>(null);
  const [, setPrefsTick] = useState(0);
  const [renamingKey, setRenamingKey] = useState<string | null>(null);
  const [renameDraft, setRenameDraft] = useState("");
  useEffect(() => {
    if (!adding) setDistroCategory(null);
  }, [adding]);
  useEffect(() => {
    const bump = () => setPrefsTick((v) => v + 1);
    window.addEventListener(KUBE_CLUSTER_PREFS_EVENT, bump);
    return () => window.removeEventListener(KUBE_CLUSTER_PREFS_EVENT, bump);
  }, []);

  return (
    <>
      {!cluster && !pane && !adding && (
        <section aria-label="集群目录" className="mx-auto w-full max-w-[1440px] px-4 py-3">
          {(connectedClusters.length > 0 || pending) && (
            <header className="mb-2 flex flex-wrap items-center justify-between gap-2">
              <h3
                className="flex items-center gap-2 text-xs font-medium text-neutral-200"
                aria-label="集群目录"
              >
                Kubeconfig <span className="font-mono text-weak">{shownClusters.length}</span>
              </h3>
              <div className="flex items-center gap-2">
                {hiddenClusterCount > 0 && onUnhideClusters && (
                  <button
                    type="button"
                    disabled={busy}
                    className="toolbar-button border border-edge text-weak hover:text-neutral-200"
                    onClick={onUnhideClusters}
                  >
                    恢复已隐藏 ({hiddenClusterCount})
                  </button>
                )}
                <button
                  type="button"
                  disabled={busy}
                  className="ui-btn ui-btn-primary ui-btn-sm"
                  onClick={() => onSetAdding(true)}
                >
                  <Plus size={14} aria-hidden="true" />
                  添加集群
                </button>
              </div>
            </header>
          )}
          {local?.errors.map((message, index) => (
            <p key={index} role="status" className="mb-2 break-words text-xs text-warn">
              {message}
            </p>
          ))}
          {restoreProblem && (
            <div
              role="status"
              className="mb-2 flex flex-wrap items-center gap-2 border-b border-edge pb-2 text-xs"
            >
              <span className={`break-words ${originalSourceRecovered ? "text-weak" : "text-warn"}`}>
                {restoreProblem.label} ·{" "}
                {originalSourceRecovered
                  ? "原集群来源已恢复"
                  : restoreCandidate
                    ? "连接已变更，固定标签待确认"
                    : "无法恢复固定标签，集群来源不可用"}
              </span>
              {restoreCandidate && (
                <button
                  type="button"
                  className="toolbar-button"
                  onClick={() => onOpenCluster(restoreCandidate)}
                >
                  {originalSourceRecovered ? "恢复固定标签" : "检查并重新连接"}
                </button>
              )}
              <button type="button" className="toolbar-button" onClick={onDismissRestoreProblem}>
                略过此次恢复
              </button>
            </div>
          )}
          {connectedClusters.length === 0 && !pending ? (
            <div className="ui-empty-state my-4 rounded-xl border border-edge bg-panel/50 py-10">
              <div className="ui-empty-icon">
                <KubeClusterIcon size={20} className="text-neutral-300" />
              </div>
              <h3 aria-label="集群目录" className="text-sm font-medium text-neutral-100">
                Kubernetes
              </h3>
              <div className="mt-1 flex flex-wrap items-center justify-center gap-2">
                <button
                  type="button"
                  disabled={busy}
                  className="ui-btn ui-btn-primary"
                  onClick={() => onSetAdding(true)}
                >
                  <Plus size={14} aria-hidden="true" />
                  添加集群
                </button>
                {hiddenClusterCount > 0 && onUnhideClusters && (
                  <button
                    type="button"
                    disabled={busy}
                    className="ui-btn ui-btn-secondary"
                    onClick={onUnhideClusters}
                  >
                    恢复已隐藏 ({hiddenClusterCount})
                  </button>
                )}
              </div>
            </div>
          ) : (
            <div className="divide-y divide-edge border-y border-edge">
              <div
                className="kube-catalog-head gap-2 bg-sidebar py-2 pl-3 pr-[100px] text-xs text-weak"
                aria-hidden="true"
              >
                <span>上下文</span>
                <span>来源</span>
                <span>默认命名空间</span>
              </div>
              {shownClusters.map((item) => {
                const key = clusterKey(item);
                const displayName = clusterDisplayName(item);
                const renamed = displayName !== item.name;
                const isRenaming = renamingKey === key;
                return (
                  <div key={key} className="group flex min-h-10 min-w-0 items-center pr-1 hover:bg-panel">
                    {isRenaming ? (
                      <div className="flex min-w-0 flex-1 items-center gap-2 px-3 py-1.5">
                        <KubeClusterIcon size={15} className="shrink-0 text-accent" />
                        <input
                          type="text"
                          autoFocus
                          maxLength={80}
                          aria-label={`重命名集群 ${displayName}`}
                          placeholder={item.name}
                          value={renameDraft}
                          onFocus={(e) => e.currentTarget.select()}
                          onChange={(e) => setRenameDraft(e.target.value)}
                          onKeyDown={(e) => {
                            if (e.key === "Enter") {
                              e.preventDefault();
                              const trimmed = renameDraft.trim();
                              saveClusterDisplayName(
                                clusterScope(item, ""),
                                trimmed === item.name ? "" : trimmed,
                              );
                              setRenamingKey(null);
                            } else if (e.key === "Escape") {
                              e.preventDefault();
                              setRenamingKey(null);
                            }
                          }}
                          onBlur={() => {
                            if (renamingKey === key) {
                              const trimmed = renameDraft.trim();
                              saveClusterDisplayName(
                                clusterScope(item, ""),
                                trimmed === item.name ? "" : trimmed,
                              );
                              setRenamingKey(null);
                            }
                          }}
                          className="min-w-0 flex-1 rounded border border-accent/60 bg-bg px-2 py-0.5 text-xs text-neutral-100 outline-none"
                        />
                      </div>
                    ) : (
                      <button
                        type="button"
                        disabled={busy}
                        className="kube-catalog-row min-w-0 flex-1 items-center gap-x-2 px-3 py-2 text-left text-xs hover:bg-raised focus-visible:bg-raised"
                        onClick={() => onOpenCluster(item)}
                      >
                        <span
                          className="flex min-w-0 items-center gap-2"
                          title={renamed ? `${displayName} (${item.name})` : item.name}
                        >
                          <KubeClusterIcon size={15} className="shrink-0 text-accent" />
                          <span className="min-w-0 truncate">
                            <span className="block truncate">{displayName}</span>
                            {renamed && (
                              <span className="block truncate font-mono text-[10px] text-weak">
                                {item.name}
                              </span>
                            )}
                          </span>
                        </span>
                        <span className="min-w-0 text-weak" title={clusterQualifier(item)}>
                          <span className="block truncate">{clusterSource(item)}</span>
                          {(item.cloud?.cluster.provider === "gke" ||
                            ((item.cloud || item.profile) &&
                              (clusterNameCounts.get(displayName) ?? 0) > 1)) && (
                            <span className="block truncate text-[10px]">{cloudLocation(item)}</span>
                          )}
                        </span>
                        <span className="flex min-w-0 items-center justify-between gap-1 text-weak">
                          <span className="truncate" title={item.namespace}>
                            {item.namespace}
                          </span>
                          <ArrowRight size={13} className="shrink-0" aria-hidden="true" />
                        </span>
                      </button>
                    )}
                    {!isRenaming && (
                      <button
                        type="button"
                        disabled={busy || editing}
                        className="toolbar-button shrink-0 text-weak hover:text-neutral-100"
                        aria-label={`重命名集群 ${displayName}`}
                        title="重命名集群"
                        onClick={() => {
                          setRenamingKey(key);
                          setRenameDraft(displayName);
                        }}
                      >
                        <Pencil size={12} aria-hidden="true" />
                      </button>
                    )}
                    <KubeFavoriteButton item={item} favorites={favorites} onToggle={onToggleFavorite} />
                    <button
                      type="button"
                      disabled={busy || editing}
                      className="toolbar-button shrink-0 text-weak hover:text-danger"
                      aria-label={`移除集群 ${displayName}`}
                      title="从集群列表移除"
                      onClick={() => onRemoveCluster(item)}
                    >
                      <Trash2 size={13} aria-hidden="true" />
                    </button>
                  </div>
                );
              })}
              {!pending && !shownClusters.length && (
                <p className="px-3 py-4 text-xs text-weak">没有匹配的集群。</p>
              )}
            </div>
          )}
          {!!local?.files.length && (
            <section aria-label="已接入的 kubeconfig 文件" className="mt-5">
              <h4 className="mb-1 text-xs font-medium">已接入的 kubeconfig 文件</h4>
              <ul className="divide-y divide-edge">
                {local.files.map((file) => (
                  <li key={file.id} className="flex items-center justify-between gap-2 py-1 text-xs">
                    <span className="break-all text-weak">{file.name}</span>
                    <button
                      className="toolbar-button"
                      aria-label={`移除 kubeconfig ${file.name}`}
                      disabled={busy}
                      onClick={() => onUnlink(file)}
                    >
                      <Trash2 size={13} aria-hidden="true" />
                      移除
                    </button>
                  </li>
                ))}
              </ul>
            </section>
          )}
          {local && (
            <details
              open={connectedClusters.length > 0}
              className="mt-5 rounded-lg border border-edge bg-panel/40 px-3 py-2"
            >
              <summary className="cursor-pointer text-xs font-medium text-neutral-300">
                已同步的 kubeconfig 目录
              </summary>
              <div className="mt-2">
                <label
                  title="同步主目录下 .kube 第一层配置，停用会断开由此发现的连接"
                  className="flex w-fit items-center gap-2 py-1 text-xs"
                >
                  <input
                    type="checkbox"
                    checked={local.homeDiscovery ?? false}
                    disabled={busy || local.homeDiscovery === undefined}
                    onChange={(event) => onToggleHomeDiscovery(event.currentTarget.checked)}
                  />
                  自动发现 ~/.kube
                </label>
                <ul className="divide-y divide-edge">
                  {local.folders?.map((folder) => (
                    <li key={folder.id} className="flex items-center justify-between gap-2 py-1 text-xs">
                      <span className="flex min-w-0 items-center gap-2 text-weak">
                        <FolderSync size={14} className="shrink-0" aria-hidden="true" />
                        <span className="break-all">{folder.name}</span>
                      </span>
                      <button
                        className="toolbar-button shrink-0"
                        aria-label={`停止同步 ${folder.name}`}
                        disabled={busy}
                        onClick={() => onUnlink({ ...folder, folder: true })}
                      >
                        停止同步
                      </button>
                    </li>
                  ))}
                </ul>
              </div>
            </details>
          )}
          {!restorePending && (
            <KubeLocalClustersCard
              onOpenContext={(kubeContext) => {
                const target = connectedClusters.find((item) => item.name === kubeContext);
                if (target) onOpenCluster(target);
              }}
            />
          )}
          <KubernetesCloudDiscovery
            profiles={profiles}
            connections={clouds}
            filter={clusterFilter}
            disabled={busy || editing}
            onBusy={onSetAksBusy}
            onAks={onOpenAksProfile}
            onCloud={onOpenCloudConnection}
          />
        </section>
      )}
      {adding &&
        (connecting ? (
          <KubernetesAksConnect
            onClose={onBackToAdd}
            onBusy={onSetAksBusy}
            onTrack={busy ? undefined : onTrackCloud}
            onConnect={onOpenAksProfile}
          />
        ) : cloudConnecting ? (
          <KubernetesCloudConnect
            key={cloudConnecting}
            provider={cloudConnecting}
            onClose={onBackToAdd}
            onBusy={onSetAksBusy}
            onTrack={busy ? undefined : onTrackCloud}
            onConnected={onOpenCloudConnection}
          />
        ) : k3sImporting ? (
          <KubernetesSshK3sImport
            onClose={onBackToAdd}
            onImported={(result) => onK3sImported(Boolean(result.accepted))}
          />
        ) : distroCategory ? (
          <KubernetesDistroConnect
            key={distroCategory}
            initialCategory={distroCategory}
            onClose={() => setDistroCategory(null)}
            onImported={() => {
              setDistroCategory(null);
              onK3sImported(true);
            }}
          />
        ) : (
          <section aria-label="添加集群" className="@container mx-auto w-full max-w-2xl p-4">
            <button className="toolbar-button -ml-2 mb-3" disabled={busy} onClick={onHome}>
              <ArrowLeft size={14} aria-hidden="true" />
              返回集群目录
            </button>
            <div className="grid grid-cols-1 gap-x-3 border-t border-edge @min-[492px]:grid-cols-2">
              <button
                type="button"
                disabled={busy}
                className="kube-tree-action min-h-10 rounded-none border-b border-edge px-2"
                onClick={() => onLinkConfig()}
              >
                <Monitor size={15} aria-hidden="true" />
                选择 kubeconfig 文件
                <ArrowRight size={13} className="ml-auto text-weak" aria-hidden="true" />
              </button>
              <button
                type="button"
                disabled={busy}
                className="kube-tree-action min-h-10 rounded-none border-b border-edge px-2"
                onClick={() => onLinkConfig(true)}
              >
                <FolderSync size={15} aria-hidden="true" />
                同步 kubeconfig 目录
                <ArrowRight size={13} className="ml-auto text-weak" aria-hidden="true" />
              </button>
              <button
                type="button"
                disabled={busy}
                className="kube-tree-action min-h-10 rounded-none border-b border-edge px-2"
                onClick={() => onSetK3sImporting(true)}
              >
                <TerminalSquare size={15} aria-hidden="true" />从 SSH 服务器导入 k3s
                <ArrowRight size={13} className="ml-auto text-weak" aria-hidden="true" />
              </button>
              <button
                type="button"
                disabled={busy}
                className="kube-tree-action min-h-10 rounded-none border-b border-edge px-2"
                onClick={() => setDistroCategory("open_distro")}
              >
                <Layers size={15} aria-hidden="true" />
                Rancher / OpenShift / kind / k3d
                <ArrowRight size={13} className="ml-auto text-weak" aria-hidden="true" />
              </button>
              <button
                type="button"
                disabled={busy}
                className="kube-tree-action min-h-10 rounded-none border-b border-edge px-2 @min-[492px]:col-span-2"
                onClick={() => setDistroCategory("china_cloud")}
              >
                <Cloud size={15} aria-hidden="true" />
                国内主流云（阿里云 ACK / 腾讯云 TKE / 华为云 CCE）
                <ArrowRight size={13} className="ml-auto text-weak" aria-hidden="true" />
              </button>
              {experimental.k8sCloud && (
                <div className="col-span-full grid gap-x-3 @min-[492px]:grid-cols-3">
                  <button
                    type="button"
                    disabled={busy}
                    className="kube-tree-action min-h-10 rounded-none border-b border-edge px-2"
                    onClick={onOpenAks}
                  >
                    <AksIcon size={15} />
                    Azure AKS
                    <ArrowRight size={13} className="ml-auto text-weak" aria-hidden="true" />
                  </button>
                  {(["eks", "gke"] as const).map((provider) => (
                    <button
                      key={provider}
                      type="button"
                      disabled={busy}
                      className="kube-tree-action min-h-10 rounded-none border-b border-edge px-2"
                      onClick={() => onSetCloudConnecting(provider)}
                    >
                      <Cloud size={15} aria-hidden="true" />
                      {cloudNames[provider]}
                      <ArrowRight size={13} className="ml-auto text-weak" aria-hidden="true" />
                    </button>
                  ))}
                </div>
              )}
            </div>
            <p className="mt-3 text-xs leading-5 text-weak">
              可以选择多个可信文件，或同步可信目录下第一层的配置。连接时 kubectl 可能会运行配置中的认证插件。
            </p>
          </section>
        ))}
    </>
  );
}
