import { tr } from "../../lib/i18n";
import { ipc } from "../../lib/ipc";
import type { KubeKedaBatchAction, KubeKedaBatchTarget, KubeResourceRow, KubeScope } from "../../lib/kube";
import { KubernetesControllerBatch, type ControllerBatchRow } from "./KubernetesControllerBatch";

export function KubernetesKedaBatch({
  scope,
  rows,
  en,
  disabled,
  onRefresh,
}: {
  scope: KubeScope;
  rows: (KubeResourceRow & { section: string })[];
  en: boolean;
  disabled: boolean;
  onRefresh: () => void;
}) {
  const candidates: ControllerBatchRow<KubeKedaBatchTarget, KubeKedaBatchAction>[] = rows.flatMap((row) => {
    if (row.section !== "kedaScaledObjects" && row.section !== "kedaScaledJobs") return [];
    return [
      {
        target: {
          kind: row.section,
          name: row.name,
          namespace: row.namespace,
          uid: row.uid,
          version: row.resourceVersion ?? "",
        },
        kindLabel: row.section === "kedaScaledJobs" ? "ScaledJob" : "ScaledObject",
        status: row.columns[0],
        paused: row.columns[0] === "Paused",
        failed: row.columns[0] === "Failed",
      },
    ];
  });
  return (
    <KubernetesControllerBatch
      controller="KEDA"
      title={tr(en, "kube.keda.batch")}
      scope={scope}
      candidates={candidates}
      actions={[
        { value: "pause", label: tr(en, "kube.keda.pause") },
        { value: "resume", label: tr(en, "kube.keda.resume") },
      ]}
      en={en}
      disabled={disabled}
      onRefresh={onRefresh}
      prepare={ipc.kubeKedaBatchPrepare}
      commit={ipc.kubeKedaBatchCommit}
    />
  );
}
