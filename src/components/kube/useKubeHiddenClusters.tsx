import { useState } from "react";
import { hideClusterKey, readHiddenClusters, unhideAllClusters } from "../../lib/kubeClusterPrefs";
import type { AksProfile, KubeCloudConnection, KubeContextInventory } from "../../lib/kube";
import { ConfirmDialog } from "../ConfirmDialog";
import { clusterKey, type Cluster, type Favorite } from "./kubePanelTypes";

export function useKubeHiddenClusters({
  allClusters,
  local,
  cluster,
  favorites,
  setCloudRemove,
  setRemove,
  setUnlink,
  onSaveFavorites,
  onHome,
}: {
  allClusters: Cluster[];
  local: KubeContextInventory | undefined;
  cluster: Cluster | undefined;
  favorites: Favorite[];
  setCloudRemove: (value: KubeCloudConnection | undefined) => void;
  setRemove: (value: AksProfile | undefined) => void;
  setUnlink: (value: { id: string; name: string; folder?: boolean } | undefined) => void;
  onSaveFavorites: (next: Favorite[]) => boolean;
  onHome: () => void;
}) {
  const [hiddenClusters, setHiddenClusters] = useState<string[]>(() => readHiddenClusters());
  const [hideConfirm, setHideConfirm] = useState<Cluster | undefined>();
  const hiddenClusterCount = allClusters.filter((item) => hiddenClusters.includes(clusterKey(item))).length;

  const handleRemoveCluster = (item: Cluster) => {
    if (item.cloud) {
      setCloudRemove(item.cloud);
      return;
    }
    if (item.profile) {
      setRemove(item.profile);
      return;
    }
    const linkedFile = item.sourceId ? local?.files.find((f) => f.id === item.sourceId) : undefined;
    if (linkedFile) {
      setUnlink({ id: linkedFile.id, name: linkedFile.name });
      return;
    }
    setHideConfirm(item);
  };

  const handleUnhideClusters = () => {
    unhideAllClusters();
    setHiddenClusters([]);
  };

  const hideDialog = hideConfirm ? (
    <ConfirmDialog
      title={`从列表移除集群 ${hideConfirm.name}？`}
      message={`将从 Conch 集群列表隐藏「${hideConfirm.name}」，不会删除本机 ~/.kube 下的原配置文件；如需找回，可在「集群目录」右上角一键恢复。`}
      confirmLabel="移除"
      onCancel={() => setHideConfirm(undefined)}
      onConfirm={() => {
        const target = hideConfirm;
        const key = clusterKey(target);
        setHideConfirm(undefined);
        setHiddenClusters(hideClusterKey(key));
        if (favorites.some((f) => f.key === key)) {
          onSaveFavorites(favorites.filter((f) => f.key !== key));
        }
        if (cluster && clusterKey(cluster) === key) onHome();
      }}
    />
  ) : null;

  return { hiddenClusters, hiddenClusterCount, handleRemoveCluster, handleUnhideClusters, hideDialog };
}
