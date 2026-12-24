import { useEffect, useId, useState } from "react";
import { createPortal } from "react-dom";
import {
  Bot,
  FileCode,
  Pause,
  Play,
  RefreshCw,
  Scaling,
  ServerCog,
  Trash2,
  TriangleAlert,
  Undo2,
} from "lucide-react";
import { askAiAboutKubeResource } from "../../lib/agent/askAi";
import { useI18nStore, tr } from "../../lib/i18n";
import { ipc } from "../../lib/ipc";
import type {
  KubeArgoStatus,
  KubeDeletionPropagation,
  KubeDeploymentPreview,
  KubeFluxStatus,
  KubeObjectAction,
  KubeObjectKind,
  KubePodRef,
  KubeResourceKind,
  KubeResourceRow,
  KubeRolloutStatus,
  KubeScope,
} from "../../lib/kube";
import { useDialog } from "../../lib/useDialog";
import { useKubernetesYamlGuard } from "../../lib/useKubernetesYamlGuard";
import { textDiff } from "../../lib/textDiff";
import { rolloutObservationLabel, rolloutObservationState, useRolloutRetry } from "./useRolloutRetry";
import { KubernetesYamlDraft } from "./KubernetesYamlDraft";
import { RolloutReviewShare } from "./KubernetesRolloutReview";
import { KubePdbImpactPanel } from "./KubePdbImpactPanel";
import { Select } from "../Select";

export const storageResourceKinds = new Set<KubeResourceKind>([
  "persistentVolumeClaims",
  "persistentVolumes",
  "storageClasses",
]);
export const networkResourceKinds = new Set<KubeResourceKind>([
  "endpointSlices",
  "endpoints",
  "ingressClasses",
  "networkPolicies",
  "gatewayClasses",
  "gateways",
  "httpRoutes",
  "grpcRoutes",
  "tcpRoutes",
  "udpRoutes",
  "tlsRoutes",
  "listenerSets",
  "referenceGrants",
  "backendTlsPolicies",
]);
const editable = new Set<KubeResourceKind>([
  "nodes",
  "namespaces",
  "services",
  "ingresses",
  "volumeAttachments",
  "csiDrivers",
  "configMaps",
  "secrets",
  "externalSecrets",
  "podTemplates",
  "resourceQuotas",
  "limitRanges",
  "leases",
  "controllerRevisions",
  "verticalPodAutoscalers",
  "mutatingWebhookConfigurations",
  "validatingWebhookConfigurations",
  "validatingAdmissionPolicies",
  "validatingAdmissionPolicyBindings",
  "mutatingAdmissionPolicies",
  "mutatingAdmissionPolicyBindings",
  "statefulSets",
  "daemonSets",
  "replicaSets",
  "replicationControllers",
  "jobs",
  "cronJobs",
  "horizontalPodAutoscalers",
  "kedaScaledObjects",
  "kedaScaledJobs",
  "kedaTriggerAuthentications",
  "kedaClusterTriggerAuthentications",
  "karpenterNodePools",
  "karpenterNodeClasses",
  "karpenterNodeClaims",
  "resourceClaims",
  "resourceClaimTemplates",
  "deviceClasses",
  "resourceSlices",
  "serviceAccounts",
  "roles",
  "clusterRoles",
  "roleBindings",
  "clusterRoleBindings",
  "podDisruptionBudgets",
  "priorityClasses",
  "runtimeClasses",
  ...storageResourceKinds,
  ...networkResourceKinds,
]);
const workloadDeletionKinds = new Set<KubeObjectKind>([
  "deployments",
  "statefulSets",
  "daemonSets",
  "replicaSets",
  "replicationControllers",
]);
export const deletableResourceKinds = new Set<KubeObjectKind>([
  "namespaces",
  "persistentVolumeClaims",
  "volumeAttachments",
  "csiDrivers",
  "services",
  "ingresses",
  "configMaps",
  "secrets",
  "externalSecrets",
  "podTemplates",
  "resourceQuotas",
  "limitRanges",
  "leases",
  "controllerRevisions",
  "verticalPodAutoscalers",
  "mutatingWebhookConfigurations",
  "validatingWebhookConfigurations",
  "validatingAdmissionPolicies",
  "validatingAdmissionPolicyBindings",
  "mutatingAdmissionPolicies",
  "mutatingAdmissionPolicyBindings",
  "jobs",
  "cronJobs",
  "horizontalPodAutoscalers",
  "kedaScaledObjects",
  "kedaScaledJobs",
  "kedaTriggerAuthentications",
  "kedaClusterTriggerAuthentications",
  "karpenterNodePools",
  "karpenterNodeClasses",
  "karpenterNodeClaims",
  "resourceClaims",
  "resourceClaimTemplates",
  "deviceClasses",
  "resourceSlices",
  "serviceAccounts",
  "roles",
  "clusterRoles",
  "roleBindings",
  "clusterRoleBindings",
  "podDisruptionBudgets",
  "priorityClasses",
  "runtimeClasses",
  ...workloadDeletionKinds,
  ...networkResourceKinds,
]);
const scalable = new Set<KubeResourceKind>(["statefulSets", "replicaSets", "replicationControllers"]);
const titles = {
  edit: "查看 / 编辑 YAML",
  scheduling: "调整节点调度",
  restart: "重启",
  scale: "扩缩容",
  drain: "驱逐节点 Pod",
  evict: "驱逐 Pod",
  delete: "删除 Pod",
  trigger: "立即运行",
  suspend: "暂停调度",
  resume: "恢复调度",
  karpenterProtect: "保护节点免受自愿中断",
  karpenterUnprotect: "解除节点中断保护",
  kedaPause: "按当前规模暂停",
  kedaPauseAt: "固定副本数并暂停",
  kedaResume: "恢复自动伸缩",
  externalSecretRefresh: "请求立即同步",
  fluxReconcile: "立即调和",
  fluxResetRetries: "重置并重试",
  fluxSuspend: "暂停调和",
  fluxResume: "恢复调和",
  argoSync: "同步应用",
  argoRefresh: "刷新应用",
  argoHardRefresh: "清除缓存并刷新",
  rolloutPause: "暂停发布",
  rolloutResume: "恢复发布",
  rolloutAbort: "中止发布",
  rolloutRetry: "重试发布",
  rolloutRollback: "回退到稳定版本",
  rolloutPromote: "推进发布",
  rolloutPromoteFull: "完整推进",
  rolloutRestart: "重启 Pods",
};
const titlesEn: Record<keyof typeof titles, string> = {
  edit: "View / Edit YAML",
  scheduling: "Toggle Node Scheduling",
  restart: "Restart",
  scale: "Scale",
  drain: "Drain Node Pods",
  evict: "Evict Pod",
  delete: "Delete Pod",
  trigger: "Trigger Now",
  suspend: "Suspend Schedule",
  resume: "Resume Schedule",
  karpenterProtect: "Protect node from voluntary disruption",
  karpenterUnprotect: "Remove node disruption protection",
  kedaPause: "Pause at current scale",
  kedaPauseAt: "Pause at a replica count",
  kedaResume: "Resume autoscaling",
  externalSecretRefresh: "Request secret refresh",
  fluxReconcile: "Reconcile Now",
  fluxResetRetries: "Reset & Retry",
  fluxSuspend: "Suspend Reconciliation",
  fluxResume: "Resume Reconciliation",
  argoSync: "Sync App",
  argoRefresh: "Refresh App",
  argoHardRefresh: "Hard Refresh",
  rolloutPause: "Pause Rollout",
  rolloutResume: "Resume Rollout",
  rolloutAbort: "Abort Rollout",
  rolloutRetry: "Retry Rollout",
  rolloutRollback: "Rollback to Stable",
  rolloutPromote: "Promote Rollout",
  rolloutPromoteFull: "Promote Full",
  rolloutRestart: "Restart Pods",
};
export type PodAction = "edit" | "evict" | "delete";
export type CronJobAction = "trigger" | "suspend" | "resume";
type Mode = keyof typeof titles;
export type RolloutAction =
  | "rolloutPause"
  | "rolloutResume"
  | "rolloutAbort"
  | "rolloutRetry"
  | "rolloutRollback"
  | "rolloutPromote"
  | "rolloutPromoteFull"
  | "rolloutRestart";
type FluxAction = "fluxReconcile" | "fluxResetRetries" | "fluxSuspend" | "fluxResume";
type ArgoAction = "argoSync" | "argoRefresh" | "argoHardRefresh";
type KedaAction = "kedaPause" | "kedaPauseAt" | "kedaResume";
export type ResourceAction =
  | KedaAction
  | CronJobAction
  | RolloutAction
  | FluxAction
  | ArgoAction
  | "externalSecretRefresh"
  | "delete";
export function isKedaResource(kind: KubeObjectKind) {
  return kind === "kedaScaledObjects" || kind === "kedaScaledJobs";
}

export function kedaActions(kind: KubeResourceKind, row: KubeResourceRow, run: (mode: KedaAction) => void) {
  if (!isKedaResource(kind)) return [];
  const paused = row.columns[0] === "Paused";
  const modes: KedaAction[] = [paused ? "kedaResume" : "kedaPause"];
  if (kind === "kedaScaledObjects") modes.push("kedaPauseAt");
  return modes.map((mode) => ({
    label: actionTitle(kind, mode),
    icon: mode === "kedaResume" ? Play : Pause,
    run: () => run(mode),
  }));
}

export const fluxResourceKinds = new Set<KubeObjectKind>([
  "fluxKustomizations",
  "fluxHelmReleases",
  "fluxImageRepositories",
  "fluxImageUpdateAutomations",
  "fluxReceivers",
  "fluxAlerts",
  "fluxProviders",
  "fluxGitRepositories",
  "fluxOCIRepositories",
  "fluxBuckets",
  "fluxHelmRepositories",
  "fluxHelmCharts",
]);

function fluxNotification(kind: KubeObjectKind) {
  return kind === "fluxAlerts" || kind === "fluxProviders";
}

function actionTitle(kind: KubeObjectKind, mode: Mode, en = useI18nStore.getState().locale === "en") {
  if (fluxNotification(kind)) {
    if (mode === "fluxSuspend") return tr(en, "v27.kube.suspendNotifications");
    if (mode === "fluxResume") return tr(en, "v27.kube.resumeNotifications");
  }
  return (en ? titlesEn : titles)[mode];
}

export function fluxActionModes(kind: KubeResourceKind, row: KubeResourceRow): FluxAction[] {
  if (
    !fluxResourceKinds.has(kind) ||
    (kind === "fluxHelmRepositories" &&
      row.details.some(([key, value]) => key === "仓库类型" && value === "OCI"))
  )
    return [];
  if (row.details.some(([key, value]) => key === "暂停" && value === "是")) return ["fluxResume"];
  const modes: FluxAction[] = [];
  if (
    kind === "fluxHelmReleases" &&
    row.details.some(([key, value]) => key === "发布重试" && value === "次数已用完")
  )
    modes.push("fluxResetRetries");
  if (!fluxNotification(kind)) modes.push("fluxReconcile");
  modes.push("fluxSuspend");
  return modes;
}

export function fluxActions(kind: KubeResourceKind, row: KubeResourceRow, run: (mode: FluxAction) => void) {
  return fluxActionModes(kind, row).map((mode) => ({
    label: actionTitle(kind, mode),
    icon: mode === "fluxSuspend" ? Pause : mode === "fluxResume" ? Play : RefreshCw,
    run: () => run(mode),
  }));
}

export function argoActions(row: KubeResourceRow, run: (mode: ArgoAction) => void) {
  const en = useI18nStore.getState().locale === "en";
  const labelMap = en ? titlesEn : titles;
  const phase = row.details.find(([key]) => key === "同步操作")?.[1];
  return [
    ...(["Running", "Terminating", "Queued"].includes(phase ?? "")
      ? []
      : [{ label: labelMap.argoSync, icon: Play, run: () => run("argoSync") }]),
    { label: labelMap.argoRefresh, icon: RefreshCw, run: () => run("argoRefresh") },
    { label: labelMap.argoHardRefresh, icon: RefreshCw, run: () => run("argoHardRefresh") },
  ];
}

export function cronJobActions(row: KubeResourceRow, run: (mode: CronJobAction) => void) {
  const en = useI18nStore.getState().locale === "en";
  const labelMap = en ? titlesEn : titles;
  const schedule = row.columns[1] === "是" ? "resume" : "suspend";
  return [
    { label: labelMap.trigger, icon: Play, run: () => run("trigger") },
    { label: labelMap[schedule], icon: schedule === "resume" ? Play : Pause, run: () => run(schedule) },
  ];
}

export function canRetryRollout(row: KubeResourceRow) {
  return (
    row.details.some(([label, value]) => label === "已中止" && value === "是") &&
    !row.details.some(([label, value]) => label === "手动暂停" && value === "是")
  );
}

export function canRollbackRollout(row: KubeResourceRow) {
  const stable = row.details.find(([label]) => label === "稳定版本")?.[1];
  const current = row.details.find(([label]) => label === "当前版本")?.[1];
  const paused = row.details.some(([label, value]) => label === "手动暂停" && value === "是");
  return (
    row.columns[1] === "Canary" &&
    !!stable &&
    !!current &&
    stable !== current &&
    !paused &&
    (row.columns[0] === "Progressing" || row.columns[0] === "Paused" || canRetryRollout(row))
  );
}

const rolloutField = (item: KubeResourceRow, label: string) =>
  item.details.find(([key]) => key === label)?.[1];

export function KubernetesAnalysisRecovery({
  run,
  scope,
  unavailable,
  onRecover,
}: {
  run: KubeResourceRow;
  scope: KubeScope;
  unavailable: boolean;
  onRecover: (rollout: KubeResourceRow, mode: "rolloutRetry" | "rolloutRollback") => void;
}) {
  const en = useI18nStore((s) => s.locale) === "en";
  const owner = run.related;
  const { context, namespace, profile, connectionId } = scope;
  const [rollout, setRollout] = useState<KubeResourceRow>();
  const [failedRun, setFailedRun] = useState<string>();
  const [error, setError] = useState("");
  const [revision, reload] = useState(0);
  useEffect(() => {
    if (owner?.kind !== "Rollout" || !owner.uid || owner.namespace !== namespace) return;
    let active = true;
    const exact = { context, namespace, profile, connectionId };
    void (async () => {
      const result = await ipc.kubeFindResource(exact, "argoRollouts", owner.name, owner.uid);
      if (!active) return;
      const aborted = Date.parse(rolloutField(result, "中止时间") ?? "");
      const cause = rolloutField(result, "发布消息")?.match(
        /\b(Step-based|Background) analysis phase error\/failed(?::|$)/,
      )?.[1];
      if (
        result.uid === owner.uid &&
        result.columns[1] === "Canary" &&
        canRetryRollout(result) &&
        Number.isFinite(aborted) &&
        cause &&
        !rolloutField(result, "当前步骤分析") &&
        !rolloutField(result, "当前后台分析")
      ) {
        // Argo clears active analysis references after an abort. Its event still names the run.
        const { items, limited, cursor } = await ipc.kubeResources(exact, "events", undefined, owner.uid);
        if (!active) return;
        const type = cause === "Step-based" ? "Step" : "Background";
        const names = new Set(
          items.flatMap((event) => {
            const reported = rolloutField(event, "消息")?.match(
              /^(Step|Background) Analysis Run '([a-z0-9.-]+)' Status New: '(Failed|Error)' Previous: '/,
            );
            return reported?.[1] === type &&
              event.columns[0] === "Warning" &&
              event.columns[1] === `AnalysisRun${reported[3]}` &&
              rolloutField(event, "来源") === "rollouts-controller" &&
              event.related?.uid === owner.uid &&
              event.related.kind === "Rollout" &&
              event.related.name === owner.name &&
              event.related.namespace === namespace &&
              Date.parse(event.columns[2]) === aborted
              ? [reported[2]]
              : [];
          }),
        );
        setFailedRun(!limited && !cursor && names.size === 1 ? [...names][0] : undefined);
      }
      if (active) setRollout(result);
    })().catch((reason) => {
      if (active) setError(String(reason));
    });
    return () => {
      active = false;
    };
  }, [
    context,
    namespace,
    profile,
    connectionId,
    owner?.kind,
    owner?.name,
    owner?.uid,
    owner?.namespace,
    revision,
  ]);
  if (owner?.kind !== "Rollout" || !owner.uid || owner.namespace !== namespace) return null;
  const hash = rolloutField(run, "Pod 模板哈希");
  const current =
    rollout &&
    !!rollout.resourceVersion &&
    rollout.uid === owner.uid &&
    rollout.name === owner.name &&
    rollout.namespace === namespace &&
    (!hash || rolloutField(rollout, "当前版本") === hash) &&
    (rolloutField(rollout, "当前步骤分析") === run.name ||
      rolloutField(rollout, "当前后台分析") === run.name ||
      (!!hash && failedRun === run.name && (run.columns[0] === "Failed" || run.columns[0] === "Error")));
  const retry = current && canRetryRollout(rollout);
  const rollback = current && canRollbackRollout(rollout);
  return (
    <section aria-label={tr(en, "v27.kube.rolloutRecovery")} className="border-b border-edge px-4 py-3">
      <div className="mb-2 flex items-center justify-between gap-2">
        <h4 className="font-semibold">{tr(en, "v27.kube.rolloutRecovery2")}</h4>
        <button
          type="button"
          className="toolbar-button"
          aria-label={tr(en, "v27.kube.recheckRollout")}
          disabled={unavailable || (!rollout && !error)}
          onClick={() => {
            setError("");
            setRollout(undefined);
            setFailedRun(undefined);
            reload((value) => value + 1);
          }}
        >
          <RefreshCw size={14} aria-hidden="true" />
        </button>
      </div>
      {error ? (
        <p role="alert" className="break-words text-warn">
          {en ? `Unable to verify owning Rollout. ${error}` : `无法核对所属 Rollout。${error}`}
        </p>
      ) : !rollout ? (
        <p role="status" className="text-weak">
          {tr(en, "v27.kube.checkingOwningRollout")}
        </p>
      ) : !current ? (
        <p className="text-weak">{tr(en, "v27.kube.thisAnalysisNoLongerBelongs")}</p>
      ) : !retry && !rollback ? (
        <p className="text-weak">
          {en
            ? `No recovery actions available for ${rollout.name}.`
            : `${rollout.name} 当前没有可用的恢复操作。`}
        </p>
      ) : (
        <div className="flex flex-wrap items-center gap-2">
          <span className="min-w-0 break-all text-weak">{rollout.name}</span>
          {retry && (
            <button
              type="button"
              className="toolbar-button bg-accent/15 text-accent"
              disabled={unavailable}
              onClick={() => onRecover(rollout, "rolloutRetry")}
            >
              <RefreshCw size={14} aria-hidden="true" />
              {tr(en, "v27.kube.retryCurrentRollout")}
            </button>
          )}
          {rollback && (
            <button
              type="button"
              className="toolbar-button"
              disabled={unavailable}
              onClick={() => onRecover(rollout, "rolloutRollback")}
            >
              <Undo2 size={14} aria-hidden="true" />
              {tr(en, "v27.kube.rollbackToStable")}
            </button>
          )}
        </div>
      )}
    </section>
  );
}

export function rolloutActions(row: KubeResourceRow, run: (action: RolloutAction) => void) {
  const en = useI18nStore.getState().locale === "en";
  const labelMap = en ? titlesEn : titles;
  const phase = row.columns[0];
  const field = (name: string) => row.details.find(([key]) => name === key)?.[1];
  const aborted = field("已中止") === "是";
  const paused = field("手动暂停") === "是";
  const updating = !!field("当前版本") && field("当前版本") !== field("稳定版本");
  const actions: RolloutAction[] = [];
  const active = phase === "Progressing" || phase === "Paused";
  if (aborted && !paused) actions.push("rolloutRetry");
  if (canRollbackRollout(row)) actions.push("rolloutRollback");
  if (!aborted && paused) actions.push("rolloutResume");
  if (!aborted && !paused && phase === "Progressing") actions.push("rolloutPause");
  if (!aborted && updating && active) {
    if (!paused) {
      if (phase === "Paused" || field("当前步骤")) actions.push("rolloutPromote");
      actions.push("rolloutPromoteFull");
    }
    actions.push("rolloutAbort");
  }
  actions.push("rolloutRestart");
  return actions.map((action) => ({
    label: labelMap[action],
    icon:
      action === "rolloutRollback"
        ? Undo2
        : action === "rolloutPause"
          ? Pause
          : action === "rolloutAbort" || action === "rolloutPromoteFull"
            ? TriangleAlert
            : action === "rolloutRestart"
              ? RefreshCw
              : Play,
    run: () => run(action),
  }));
}

export function KubernetesObjectActions({
  kind,
  row,
  scope,
  clusterName,
  onEdit,
  onAction,
  onChanged,
  unavailable,
}: {
  kind: KubeResourceKind;
  row: KubeResourceRow;
  scope: KubeScope;
  clusterName: string;
  onEdit: () => void;
  onAction: (mode: ResourceAction) => void;
  onChanged: () => void;
  unavailable: boolean;
}) {
  const en = useI18nStore((s) => s.locale) === "en";
  const [mode, setMode] = useState<Exclude<Mode, "edit">>();
  const flux = fluxResourceKinds.has(kind);
  const argo = kind === "argoApplications";
  return (
    <>
      <button
        type="button"
        className="toolbar-button text-accent"
        onClick={() =>
          askAiAboutKubeResource({ scope, clusterName, kind, name: row.name, namespace: row.namespace })
        }
      >
        <Bot size={14} aria-hidden="true" />
        {tr(en, "v27.kube.askAi")}
      </button>
      {editable.has(kind) && (
        <button className="toolbar-button" onClick={onEdit}>
          <FileCode size={14} />
          YAML
        </button>
      )}
      {kind === "argoRollouts" &&
        rolloutActions(row, onAction).map(({ label, icon: Icon, run }) => (
          <button key={label} className="toolbar-button" disabled={unavailable} onClick={run}>
            <Icon size={14} aria-hidden="true" />
            {label}
          </button>
        ))}
      {flux &&
        fluxActions(kind, row, onAction).map(({ label, icon: Icon, run }) => (
          <button key={label} className="toolbar-button" disabled={unavailable} onClick={run}>
            <Icon size={14} aria-hidden="true" />
            {label}
          </button>
        ))}
      {argo &&
        argoActions(row, onAction).map(({ label, icon: Icon, run }) => (
          <button key={label} className="toolbar-button" disabled={unavailable} onClick={run}>
            <Icon size={14} aria-hidden="true" />
            {label}
          </button>
        ))}
      {kind === "cronJobs" &&
        cronJobActions(row, onAction).map(({ label, icon: Icon, run }) => (
          <button key={label} className="toolbar-button" onClick={run}>
            <Icon size={14} aria-hidden="true" />
            {label}
          </button>
        ))}
      {(kind === "statefulSets" || kind === "daemonSets") && (
        <button className="toolbar-button" onClick={() => setMode("restart")}>
          <RefreshCw size={14} />
          {tr(en, "v27.kube.restart")}
        </button>
      )}
      {scalable.has(kind) && !row.related && (
        <button className="toolbar-button" onClick={() => setMode("scale")}>
          <Scaling size={14} />
          {tr(en, "v27.kube.scale")}
        </button>
      )}
      {deletableResourceKinds.has(kind) && (
        <button
          className="toolbar-button text-danger"
          disabled={unavailable}
          onClick={() => onAction("delete")}
        >
          <Trash2 size={14} aria-hidden="true" />
          {tr(en, "v27.kube.delete")}
        </button>
      )}
      {kind === "nodes" && (
        <>
          {row.node?.karpenterPool && (
            <button
              className="toolbar-button"
              disabled={unavailable}
              onClick={() =>
                setMode(row.node?.disruptionProtected ? "karpenterUnprotect" : "karpenterProtect")
              }
            >
              {actionTitle(
                kind,
                row.node.disruptionProtected ? "karpenterUnprotect" : "karpenterProtect",
                en,
              )}
            </button>
          )}
          <button className="toolbar-button" onClick={() => setMode("scheduling")}>
            <ServerCog size={14} />
            {tr(en, "v27.kube.scheduling")}
          </button>
          <button className="toolbar-button" onClick={() => setMode("drain")}>
            <TriangleAlert size={14} />
            Drain
          </button>
        </>
      )}
      {mode && (
        <ObjectDialog
          mode={mode}
          kind={kind}
          row={row}
          scope={scope}
          clusterName={clusterName}
          onClose={() => setMode(undefined)}
          onChanged={() => {
            setMode(undefined);
            onChanged();
          }}
        />
      )}
    </>
  );
}

export function ObjectDialog({
  mode,
  kind,
  row,
  scope,
  clusterName,
  analysisRun,
  tracked,
  unavailable = false,
  onClose,
  onChanged,
  onJob,
  onTrackRollout,
}: {
  mode: Mode;
  kind: KubeObjectKind;
  row: KubePodRef & { resourceVersion?: string };
  scope: KubeScope;
  clusterName: string;
  unavailable?: boolean | string;
  onClose: () => void;
  onChanged: () => void;
  analysisRun?: string;
  tracked?: import("../../lib/kube").KubeTrackedRollout;
  onJob?: (job: KubePodRef) => void;
  onTrackRollout?: (expected: KubeRolloutStatus, rollback: boolean) => void;
}) {
  const en = useI18nStore((s) => s.locale) === "en";
  const [document, setDocument] = useState<Awaited<ReturnType<typeof ipc.kubeObjectDocument>>>();
  const [draft, setDraft] = useState("");
  const [savedDraft, setSavedDraft] = useState("");
  const [replicas, setReplicas] = useState("");
  const [propagation, setPropagation] = useState<KubeDeletionPropagation>("background");
  const [prune, setPrune] = useState(false);
  const [pruneSelection, setPruneSelection] = useState<string[]>([]);
  const [jobName, setJobName] = useState(() =>
    mode === "trigger" ? `${row.name.split(".")[0].slice(0, 46)}-run-${Date.now().toString(36)}` : "",
  );
  const [preview, setPreview] = useState<KubeDeploymentPreview>();
  const [pending, setPending] = useState<"" | "read" | "validate" | "commit">("read");
  const [error, setError] = useState("");
  const [remaining, setRemaining] = useState<number>();
  const [result, setResult] = useState<Awaited<ReturnType<typeof ipc.kubeObjectCommit>>>();
  const [observation, setObservation] = useState<{
    flux?: KubeFluxStatus;
    argo?: KubeArgoStatus;
    error?: string;
    expired?: boolean;
  }>();
  const [discard, setDiscard] = useState(false);
  const titleId = useId();
  const dirty = !!document && draft !== document.content;
  const guard = useKubernetesYamlGuard(mode === "edit" && !!document);
  const close = () => {
    if (!pending) {
      if ((dirty || savedDraft) && !result) setDiscard(true);
      else onClose();
    }
  };
  const ref = useDialog(close, !!pending);
  const { context, namespace, profile, connectionId } = scope;
  const { name, uid, resourceVersion } = row;
  const target = { name, uid };
  const removal = mode === "evict" || mode === "delete";
  const workloadRemoval = mode === "delete" && workloadDeletionKinds.has(kind);
  const pvcRemoval = mode === "delete" && kind === "persistentVolumeClaims";
  const retry = mode === "rolloutRetry";
  const rollback = mode === "rolloutRollback";
  const prepareOnOpen = retry || rollback ? mode : undefined;
  const rollout = kind === "argoRollouts";
  const flux = fluxResourceKinds.has(kind);
  const argo = kind === "argoApplications";
  const title = pvcRemoval
    ? tr(en, "v27.kube.deletePvc")
    : mode === "delete" && kind !== "pods"
      ? kind === "deployments"
        ? tr(en, "v27.kube.deleteDeployment")
        : tr(en, "v27.kube.deleteResource")
      : actionTitle(kind, mode, en);
  const metadataOnly =
    mode === "karpenterProtect" ||
    mode === "karpenterUnprotect" ||
    isKedaResource(kind) ||
    removal ||
    mode === "externalSecretRefresh" ||
    ((kind === "cronJobs" || rollout || flux || argo) && mode !== "edit");
  useEffect(() => {
    let active = true;
    const readDocument = () =>
      ipc.kubeObjectDocument(scope, kind, { name, uid }, metadataOnly).then((value) => {
        if (!active) return;
        setDocument(value);
        setDraft(value.content);
      });
    const readPreview = (kindOfAction: "rolloutRetry" | "rolloutRollback") => {
      setPending("validate");
      return ipc
        .kubeObjectPrepare(
          scope,
          kind,
          { name, uid },
          resourceVersion ?? "",
          { kind: kindOfAction },
          ...(tracked ? [tracked] : []),
        )
        .then((next) => {
          if (active) setPreview(next);
        });
    };
    const request =
      prepareOnOpen && !unavailable
        ? readPreview(prepareOnOpen)
        : tracked
          ? Promise.resolve()
          : readDocument();
    void request
      .catch(async (reason) => {
        if (!active) return;
        setError(String(reason));
        if (prepareOnOpen && !unavailable && !analysisRun && !tracked) await readDocument().catch(() => {});
      })
      .finally(() => {
        if (active) setPending("");
      });
    return () => {
      active = false;
    };
    // Intentionally omit `resourceVersion`: live watch ticks must not wipe the user's YAML draft or desync an open preview.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [
    context,
    namespace,
    profile,
    connectionId,
    kind,
    name,
    uid,
    metadataOnly,
    prepareOnOpen,
    analysisRun,
    tracked,
  ]);

  useEffect(() => {
    if (mode !== "drain" || pending !== "commit") return;
    let active = true;
    let timer: ReturnType<typeof setTimeout>;
    async function poll() {
      try {
        const page = await ipc.kubeNodePods({ ...scope, namespace: "" }, { name, uid });
        if (active) setRemaining(page.limited ? undefined : page.items.length);
      } catch {
        if (active) setRemaining(undefined);
      }
      if (active) timer = setTimeout(poll, 2500);
    }
    setRemaining(undefined);
    void poll();
    return () => {
      active = false;
      clearTimeout(timer);
    };
  }, [mode, pending, context, profile, connectionId, name, uid]);

  const reconcileRequest = result?.reconcileRequest;
  const resetFlux = mode === "fluxResetRetries";
  const argoRequest = result?.argoRequest;
  const trackedRollout = result?.rolloutRollback ?? result?.rolloutRetry;
  const rolloutObservation = useRolloutRetry(
    scope,
    target,
    trackedRollout,
    analysisRun ? typeof unavailable === "string" : !!unavailable,
  );
  useEffect(() => {
    if ((!reconcileRequest && !argoRequest) || unavailable) return;
    let active = true;
    let timer: ReturnType<typeof setTimeout>;
    const deadline = Date.now() + 45000;
    async function poll() {
      try {
        const { flux, argo } = await ipc.kubeObjectDocument(scope, kind, { name, uid }, true);
        if (!active) return;
        const expired = Date.now() >= deadline;
        setObservation({ flux, argo, expired });
        const done = flux
          ? flux.handledAt === reconcileRequest &&
            (!resetFlux || flux.handledResetAt === reconcileRequest) &&
            !flux.reconciling &&
            ["True", "False"].includes(flux.ready)
          : argo?.request === argoRequest && ["Succeeded", "Failed", "Error"].includes(argo?.phase ?? "");
        const superseded = flux
          ? flux.requestedAt && flux.requestedAt !== reconcileRequest
          : argo?.queued && argo.queued !== argoRequest;
        if (!expired && !done && !superseded && !flux?.suspended) timer = setTimeout(poll, 1000);
      } catch (error) {
        if (active) setObservation({ error: String(error) });
      }
    }
    void poll();
    return () => {
      active = false;
      clearTimeout(timer);
    };
  }, [
    reconcileRequest,
    resetFlux,
    argoRequest,
    unavailable,
    context,
    namespace,
    profile,
    connectionId,
    kind,
    name,
    uid,
  ]);

  async function reload() {
    setPending("read");
    setPreview(undefined);
    setError("");
    try {
      const value = await ipc.kubeObjectDocument(scope, kind, target, metadataOnly);
      if (dirty) setSavedDraft(draft);
      setDocument(value);
      setDraft(value.content);
    } catch (reason) {
      setError(String(reason));
    } finally {
      setPending("");
    }
  }

  function action(): KubeObjectAction {
    if (workloadRemoval) return { kind: "delete", propagation };
    if (mode === "edit") return { kind: "edit", content: draft };
    if (mode === "scheduling") return { kind: "scheduling", blocked: !document?.blocked };
    if (mode === "karpenterProtect" || mode === "karpenterUnprotect") return { kind: mode };
    if (mode === "kedaPauseAt") return { kind: "kedaPauseAt", replicas: Number(replicas) };
    if (mode === "scale") return { kind: "scale", replicas: Number(replicas) };
    if (mode === "trigger") return { kind: "trigger", name: jobName };
    if (mode === "argoSync" && prune) return { kind: "argoSync", prune };
    return { kind: mode };
  }

  async function submit() {
    if (pending || (!preview && !document) || unavailable || (preview?.prune && !pruneSelection.length))
      return;
    setPending(preview ? "commit" : "validate");
    setError("");
    try {
      if (preview) {
        const result = await ipc.kubeObjectCommit(preview.id, preview.prune ? pruneSelection : undefined);
        setResult(result);
        setPreview(undefined);
      } else if (document) {
        const next = await ipc.kubeObjectPrepare(scope, kind, target, document.version, action());
        setPruneSelection(next.prune?.choices.map((choice) => choice.selector) ?? []);
        setPreview(next);
      }
    } catch (reason) {
      setError(String(reason));
      if (preview) setPreview(undefined);
    } finally {
      setPending("");
    }
  }

  const diff = preview && textDiff(preview.before, preview.after);
  const rolloutFault = preview?.rolloutFault ?? document?.rollout?.message;
  const valid =
    document &&
    (mode === "edit"
      ? dirty
      : mode === "scale" || mode === "kedaPauseAt"
        ? /^\d+$/.test(replicas) && Number(replicas) <= 2147483647
        : mode === "trigger"
          ? /^[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?$/.test(jobName)
          : true);
  const status = observation?.flux;
  const handled =
    !!status &&
    status.handledAt === reconcileRequest &&
    (!resetFlux || status.handledResetAt === reconcileRequest);
  const superseded = status?.requestedAt && status.requestedAt !== reconcileRequest;
  const argoState = observation?.argo;
  const argoPhase = argoState?.request === argoRequest ? argoState?.phase : undefined;
  const argoFailure = argoPhase === "Error" || argoPhase === "Failed";
  const retryState = trackedRollout && rolloutObservationState(trackedRollout, rolloutObservation);
  const waiting = observation?.expired
    ? tr(en, "v27.kube.timedOutWaitingCheckDetails")
    : tr(en, "v27.kube.waitingForController");
  const observationError = trackedRollout ? rolloutObservation?.error : observation?.error;
  const observationLabel = observationError
    ? tr(en, "v27.kube.failedToReadControllerStatus")
    : retryState
      ? rolloutObservationLabel(retryState, rollback)
      : argoRequest
        ? argoPhase === "Succeeded"
          ? tr(en, "v27.kube.syncSucceeded")
          : argoFailure
            ? tr(en, "v27.kube.syncFailed")
            : argoPhase === "Running" || argoPhase === "Terminating"
              ? en
                ? `Sync status: ${argoPhase}`
                : `同步状态 ${argoPhase}`
              : argoState?.queued && argoState.queued !== argoRequest
                ? tr(en, "v27.kube.controllerReceivedANewerSync")
                : waiting
        : status?.suspended
          ? tr(en, "v27.kube.controllerReconciliationIsSuspended")
          : superseded
            ? tr(en, "v27.kube.controllerReceivedANewerReconcile")
            : handled && !status.reconciling && status.ready === "True"
              ? resetFlux
                ? tr(en, "v27.kube.retryCompleteResourceIsReady")
                : tr(en, "v27.kube.reconciliationCompleteResourceIsReady")
              : handled && !status.reconciling && status.ready === "False"
                ? resetFlux
                  ? tr(en, "v27.kube.retryFailed")
                  : tr(en, "v27.kube.reconciliationFailed")
                : observation?.expired
                  ? waiting
                  : status?.reconciling
                    ? tr(en, "v27.kube.controllerIsReconciling")
                    : waiting;
  const observationDetail =
    observationError ||
    (trackedRollout
      ? rolloutObservation?.reconnecting || rolloutObservation?.rollout?.message
      : handled
        ? status.message
        : argoPhase
          ? argoState?.message
          : "");
  return createPortal(
    <div className="fixed inset-0 z-50 grid place-items-center bg-black/60 p-3">
      <div
        ref={ref}
        role="dialog"
        aria-modal="true"
        aria-labelledby={titleId}
        tabIndex={-1}
        className="flex max-h-[90vh] w-full max-w-4xl flex-col overflow-hidden rounded-xl border border-edge bg-panel text-xs shadow-xl"
      >
        <header className="border-b border-edge px-4 py-3">
          <h2 id={titleId} className="text-sm font-semibold">
            {title}
          </h2>
          <p className="mt-1 break-all text-weak">
            {clusterName} / {namespace || tr(en, "v27.kube.clusterWide")} / {name}
          </p>
          {analysisRun && <p className="mt-1 break-all text-weak">AnalysisRun {analysisRun}</p>}
        </header>
        <div className="min-h-0 overflow-auto p-4">
          {pending && (
            <p role="status" className="mb-2 text-weak">
              {pending === "read"
                ? tr(en, "v27.kube.loadingResource")
                : pending === "validate"
                  ? tr(en, "v27.kube.validatingOnServer")
                  : tr(en, "v27.kube.applyingChanges")}
            </p>
          )}
          {pending === "commit" && mode === "drain" && remaining !== undefined && (
            <p role="status" className="mb-2">
              {en
                ? `${remaining} Pods remaining on node · includes retained DaemonSet Pods`
                : `节点当前 Pod ${remaining} 个 · 包含保留的 DaemonSet Pod`}
            </p>
          )}
          {error && (
            <p role="alert" className="mb-2 whitespace-pre-wrap break-words text-danger">
              {error}
            </p>
          )}
          {error && analysisRun && (
            <p className="mb-2 text-weak">{tr(en, "v27.kube.closeThisDialogAndRecheck")}</p>
          )}
          {error && tracked && (
            <p className="mb-2 text-weak">{tr(en, "v27.kube.closeThisDialogAndRecheck2")}</p>
          )}
          {error &&
            !analysisRun &&
            !tracked &&
            metadataOnly &&
            (!removal || workloadRemoval || pvcRemoval) && (
              <button
                className="toolbar-button mb-2"
                disabled={!!pending || !!unavailable}
                onClick={() => void reload()}
              >
                {tr(en, "v27.kube.loadLatestResource")}
              </button>
            )}
          {guard.error && (
            <p role="alert" className="mb-2 text-danger">
              {guard.error}
            </p>
          )}
          {unavailable && !result && (
            <p role="status" className="mb-2 text-warn">
              {typeof unavailable === "string"
                ? unavailable
                : en
                  ? `The resource was removed from the list. ${mode === "edit" ? "You can copy the current draft." : "Please select a resource again."}`
                  : `原资源已从列表移除。${mode === "edit" ? "可复制当前草稿。" : "请重新选择资源。"}`}
            </p>
          )}
          {prepareOnOpen && !result && rolloutFault && (
            <section
              aria-label={tr(en, "v27.kube.currentRolloutFault")}
              className="mb-4 space-y-2 border-b border-edge pb-3"
            >
              <h3 className="font-semibold">{tr(en, "v27.kube.currentRolloutFault2")}</h3>
              <p className="whitespace-pre-wrap break-words text-warn">{rolloutFault}</p>
            </section>
          )}
          {result ? (
            <div role="status" className="space-y-2 break-words">
              <p className="whitespace-pre-wrap text-ok">{result.message}</p>
              {(reconcileRequest || argoRequest || trackedRollout) && (
                <>
                  <p
                    className={
                      retryState === "healthy"
                        ? "text-ok"
                        : observationError ||
                            retryState === "aborted" ||
                            retryState === "superseded" ||
                            retryState === "reconnecting" ||
                            argoFailure ||
                            (handled && status.ready === "False")
                          ? "text-warn"
                          : "text-weak"
                    }
                  >
                    {observationLabel}
                  </p>
                  {trackedRollout?.current && (
                    <p className="font-mono text-weak">
                      {en
                        ? `Target revision ${trackedRollout.current}`
                        : `目标版本 ${trackedRollout.current}`}
                    </p>
                  )}
                  {observationDetail && <p className="whitespace-pre-wrap text-weak">{observationDetail}</p>}
                  {trackedRollout && (
                    <RolloutReviewShare
                      scope={scope}
                      target={target}
                      expected={trackedRollout}
                      unavailable={analysisRun ? typeof unavailable === "string" : !!unavailable}
                    />
                  )}
                </>
              )}
            </div>
          ) : discard ? (
            <div className="flex gap-2">
              <span className="text-warn">{tr(en, "v27.kube.yamlDraftHasNotBeen")}</span>
              <button className="toolbar-button" onClick={() => setDiscard(false)}>
                {tr(en, "v27.kube.continueEditing")}
              </button>
              <button className="toolbar-button text-danger" onClick={onClose}>
                {tr(en, "v27.kube.discardDraft")}
              </button>
            </div>
          ) : preview && diff ? (
            <>
              <h3 className="mb-2 font-semibold">
                {mode === "argoSync"
                  ? prune
                    ? tr(en, "v27.kube.pruneManifest")
                    : tr(en, "v27.kube.syncDiffPreview")
                  : tr(en, "v27.kube.serverPreview")}
              </h3>
              {preview.rolloutRevision && (
                <p className="mb-2 break-all font-mono text-weak">
                  {en ? `Target revision ${preview.rolloutRevision}` : `目标版本 ${preview.rolloutRevision}`}
                </p>
              )}
              {preview.notices.map((notice, i) => (
                <p key={i} className="mb-1 text-warn">
                  {notice}
                </p>
              ))}
              {preview.pdbImpacts && preview.pdbImpacts.length > 0 && (
                <KubePdbImpactPanel impacts={preview.pdbImpacts} />
              )}
              {preview.prune ? (
                <div className="mt-3 space-y-2">
                  <p className="break-all font-mono text-weak">
                    {en ? `Sync revision ${preview.prune.revision}` : `同步修订 ${preview.prune.revision}`}
                  </p>
                  <fieldset className="space-y-1">
                    <legend className="font-medium">
                      {en
                        ? `Resources to prune · Selected ${pruneSelection.length}/${preview.prune.choices.length}`
                        : `待清理资源 · 已选 ${pruneSelection.length}/${preview.prune.choices.length}`}
                    </legend>
                    <div className="flex flex-wrap gap-2">
                      <button
                        type="button"
                        className="toolbar-button"
                        disabled={
                          !!pending || !!unavailable || pruneSelection.length === preview.prune.choices.length
                        }
                        onClick={() =>
                          setPruneSelection(preview.prune?.choices.map((choice) => choice.selector) ?? [])
                        }
                      >
                        {tr(en, "v27.kube.selectAll")}
                      </button>
                      <button
                        type="button"
                        className="toolbar-button"
                        disabled={!!pending || !!unavailable || !pruneSelection.length}
                        onClick={() => setPruneSelection([])}
                      >
                        {tr(en, "v27.kube.clearSelection")}
                      </button>
                    </div>
                    <div className="divide-y divide-edge rounded border border-edge">
                      {preview.prune.choices.map(({ selector, label }) => (
                        <label key={selector} className="flex items-center gap-2 px-2 py-1.5">
                          <input
                            type="checkbox"
                            checked={pruneSelection.includes(selector)}
                            disabled={!!pending || !!unavailable}
                            onChange={(event) => {
                              const checked = event.target.checked;
                              setPruneSelection((selected) =>
                                checked
                                  ? [...selected, selector]
                                  : selected.filter((value) => value !== selector),
                              );
                            }}
                          />
                          <span className="min-w-0 break-all">{label}</span>
                        </label>
                      ))}
                    </div>
                  </fieldset>
                </div>
              ) : (
                <div className="grid gap-2 sm:grid-cols-2">
                  <pre className="max-h-[48vh] overflow-auto rounded border border-edge bg-bg p-2 text-danger">
                    {diff.before.join("\n") || "—"}
                  </pre>
                  <pre className="max-h-[48vh] overflow-auto rounded border border-edge bg-bg p-2 text-ok">
                    {diff.after.join("\n") || "—"}
                  </pre>
                </div>
              )}
            </>
          ) : mode === "edit" ? (
            <>
              {document && (
                <KubernetesYamlDraft
                  key={document.version}
                  label={tr(en, "v27.kube.resourceYaml")}
                  scope={scope}
                  baseline={document.content}
                  draft={draft}
                  readOnly={!!pending || !!unavailable || !guard.ready}
                  onChange={setDraft}
                />
              )}
              {savedDraft && (
                <details className="mt-2 rounded border border-edge p-2">
                  <summary className="cursor-pointer">{tr(en, "v27.kube.previousUncommittedDraft")}</summary>
                  <pre tabIndex={0} className="mt-2 max-h-48 overflow-auto font-mono select-text">
                    {savedDraft}
                  </pre>
                  <button
                    className="toolbar-button mt-2"
                    disabled={!!pending}
                    onClick={() => {
                      setSavedDraft(dirty ? draft : "");
                      setDraft(savedDraft);
                    }}
                  >
                    {tr(en, "v27.kube.restoreDraft")}
                  </button>
                </details>
              )}
              <button
                className="toolbar-button mt-2"
                disabled={!!pending || !!unavailable}
                onClick={() => void reload()}
              >
                {tr(en, "v27.kube.loadLatestResource")}
              </button>
            </>
          ) : mode === "trigger" ? (
            <>
              <label className="flex items-center gap-3">
                {tr(en, "v27.kube.newJobName")}
                <input
                  className="min-w-0 flex-1 rounded border border-edge bg-raised px-2 py-1.5 font-mono"
                  value={jobName}
                  maxLength={63}
                  onChange={(e) => setJobName(e.target.value)}
                  disabled={!!pending}
                />
              </label>
              <p className="mt-2 text-weak">{tr(en, "v27.kube.createsAOneOffJob")}</p>
            </>
          ) : mode === "suspend" || mode === "resume" ? (
            <p>
              {mode === "suspend"
                ? tr(en, "v27.kube.runningJobsWillContinueAfter")
                : tr(en, "v27.kube.resumingTheScheduleMayRun")}
            </p>
          ) : rollout ? (
            <p>{tr(en, "v27.kube.previewWillShowRolloutStatus")}</p>
          ) : flux ? (
            <p>
              {fluxNotification(kind)
                ? tr(en, "v27.kube.previewWillShowNotificationSuspension")
                : tr(en, "v27.kube.previewWillShowChangesSubmitted")}
            </p>
          ) : argo ? (
            mode === "argoSync" ? (
              <div className="space-y-2">
                <p>
                  {prune
                    ? tr(en, "v27.kube.reviewResourcesToBePruned")
                    : tr(en, "v27.kube.previewDiffsAgainstArgoCd")}
                </p>
                <label className="inline-flex items-center gap-2">
                  <input
                    type="checkbox"
                    checked={prune}
                    onChange={(event) => setPrune(event.target.checked)}
                    disabled={!!pending || !!unavailable}
                  />
                  {tr(en, "v27.kube.pruneResourcesRemovedFromGit")}
                </label>
              </div>
            ) : (
              <p>{tr(en, "v27.kube.requestArgoCdToRe")}</p>
            )
          ) : mode === "scale" || mode === "kedaPauseAt" ? (
            <label>
              {tr(en, "v27.kube.targetReplicas")}
              <input
                type="number"
                min={0}
                className="ml-3 rounded border border-edge bg-raised px-2 py-1"
                value={replicas}
                onChange={(e) => setReplicas(e.target.value)}
              />
            </label>
          ) : mode === "kedaPause" || mode === "kedaResume" ? (
            <p>
              {mode === "kedaPause"
                ? tr(en, "kube.operations.pauseKeda")
                : tr(en, "kube.operations.resumeKeda")}
            </p>
          ) : mode === "karpenterProtect" || mode === "karpenterUnprotect" ? (
            <p>{tr(en, "kube.operations.protectNode")}</p>
          ) : mode === "externalSecretRefresh" ? (
            <p>{tr(en, "kube.operations.refreshSecret")}</p>
          ) : mode === "scheduling" ? (
            <p>
              {en
                ? document?.blocked
                  ? "Confirm to allow scheduling new Pods onto this node."
                  : "Confirm to prevent scheduling new Pods onto this node."
                : `确认后将${document?.blocked ? "恢复" : "禁止"}新 Pod 调度到该节点。`}
            </p>
          ) : mode === "drain" ? (
            <p>{tr(en, "v27.kube.previewWillInspectPodsOn")}</p>
          ) : workloadRemoval ? (
            <div className="flex flex-wrap items-center gap-2">
              <span>{tr(en, "v27.kube.dependentResources")}</span>
              <Select
                aria-label={tr(en, "v27.kube.dependentResources")}
                value={propagation}
                disabled={!!pending || !!unavailable}
                onValueChange={(value) => setPropagation(value as KubeDeletionPropagation)}
                options={[
                  { value: "background", label: tr(en, "v27.kube.backgroundCascadeDelete") },
                  { value: "foreground", label: tr(en, "v27.kube.foregroundCascadeDelete") },
                  { value: "orphan", label: tr(en, "v27.kube.orphanDependents") },
                ]}
              />
            </div>
          ) : removal ? (
            <p>
              {en ? (
                <>
                  Preview will verify the target resource and run a server-side dry run.
                  {kind === "pods" &&
                    (mode === "evict"
                      ? " Eviction respects PodDisruptionBudgets."
                      : " Direct deletion bypasses PodDisruptionBudgets.")}
                </>
              ) : (
                <>
                  预览会核对目标资源并执行服务端试运行。
                  {kind === "pods" &&
                    (mode === "evict"
                      ? "驱逐受 PodDisruptionBudget 约束。"
                      : "直接删除不受 PodDisruptionBudget 保护。")}
                </>
              )}
            </p>
          ) : (
            <p>{tr(en, "v27.kube.replacePodsAccordingToThe")}</p>
          )}
        </div>
        {!discard && (
          <footer className="flex justify-end gap-2 border-t border-edge bg-sidebar px-4 py-2">
            {result ? (
              <>
                {result.job && onJob && (
                  <button
                    className="toolbar-button bg-accent/15 text-accent"
                    disabled={!!unavailable}
                    onClick={() => {
                      if (result.job) onJob(result.job);
                    }}
                  >
                    {tr(en, "v27.kube.viewJob")}
                  </button>
                )}
                {trackedRollout && onTrackRollout && (
                  <button
                    className="toolbar-button bg-accent/15 text-accent"
                    onClick={() => onTrackRollout(trackedRollout, rollback)}
                  >
                    {tr(en, "v27.kube.trackInBackground")}
                  </button>
                )}
                <button className="toolbar-button" onClick={onChanged}>
                  {tr(en, "v27.kube.doneRefresh")}
                </button>
              </>
            ) : (
              <>
                <button className="toolbar-button" disabled={!!pending} onClick={close}>
                  {tr(en, "v27.kube.cancel")}
                </button>
                {preview && !prepareOnOpen && (
                  <button
                    className="toolbar-button"
                    disabled={!!pending}
                    onClick={() => setPreview(undefined)}
                  >
                    {tr(en, "v27.kube.back")}
                  </button>
                )}
                <button
                  className={`toolbar-button ${preview && (prune || removal || rollback || mode === "rolloutAbort" || mode === "rolloutPromoteFull" || mode === "rolloutRestart") ? "bg-danger/15 text-danger" : "bg-accent/15 text-accent"}`}
                  disabled={
                    !!pending ||
                    !!unavailable ||
                    (!preview && !valid) ||
                    (!!preview?.prune && !pruneSelection.length)
                  }
                  onClick={() => void submit()}
                >
                  {preview
                    ? prune
                      ? tr(en, "v27.kube.confirmPrune")
                      : retry
                        ? tr(en, "v27.kube.confirmRetry")
                        : rollback
                          ? tr(en, "v27.kube.confirmRollback")
                          : removal
                            ? en
                              ? `Confirm ${title}`
                              : `确认${title}`
                            : tr(en, "v27.kube.confirmApply")
                    : tr(en, "v27.kube.previewChanges")}
                </button>
              </>
            )}
          </footer>
        )}
      </div>
    </div>,
    window.document.body,
  );
}
