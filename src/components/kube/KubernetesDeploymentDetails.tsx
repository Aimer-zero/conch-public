import { useEffect, useId, useRef, useState, type ReactNode } from "react";
import { createPortal } from "react-dom";
import {
  Bot,
  Box,
  Clock,
  FileCode,
  History,
  Image,
  Layers3,
  Pause,
  Play,
  RefreshCw,
  Scaling,
  ScrollText,
  Trash2,
  Wrench,
} from "lucide-react";
import { askAiAboutKubeResource } from "../../lib/agent/askAi";
import { useI18n } from "../../lib/i18n";
import { ipc } from "../../lib/ipc";
import type {
  KubeDeployment,
  KubeDeploymentAction,
  KubeDeploymentDetail,
  KubeDeploymentManifest,
  KubeDeploymentPreview,
  KubeDeploymentRevision,
  KubePod,
  KubeResourceLink,
  KubeScope,
} from "../../lib/kube";
import { textDiff } from "../../lib/textDiff";
import { useDialog } from "../../lib/useDialog";
import { useKubernetesYamlGuard } from "../../lib/useKubernetesYamlGuard";
import { KubernetesMetricHistory } from "./KubernetesMetricHistory";
import { KubeProperty, KubeSection, KubernetesDrawer } from "./KubernetesDrawer";
import { KubernetesRelatedResources } from "./KubernetesRelatedResources";
import { Select } from "../Select";
import { KubernetesArgoOwner } from "./KubernetesIntegrations";
import { KubernetesYamlDraft } from "./KubernetesYamlDraft";
import { KubePodEndpointsCard } from "./KubePodEndpointsCard";
import { KubeRemediationModal } from "./KubeRemediationModal";

export const rollout = {
  ready: "已就绪",
  failed: "异常",
  progressing: "滚动更新中",
  paused: "已暂停",
  scaledDown: "已缩至 0",
  terminating: "终止中",
};
const actionNames = {
  edit: "编辑 YAML",
  restart: "重启",
  pause: "暂停 / 恢复发布",
  scale: "扩缩容",
  image: "更新镜像",
  rollback: "回滚",
};
const field = "w-full min-w-0 rounded border border-edge bg-raised px-2.5 py-2";
type Dialog =
  | { kind: "edit" }
  | { kind: "restart" }
  | { kind: "pause"; paused: boolean }
  | { kind: "scale" }
  | { kind: "image" }
  | { kind: "rollback"; revision: number };

export function KubernetesDeploymentDetails({
  mount,
  deployment,
  scope,
  clusterName,
  hidden,
  live = true,
  onClose,
  onPod,
  onPods,
  onEvents,
  onLogs,
  onUpdate,
  onEdit,
  onDelete,
  onArgoOwner,
  fluxOwner,
}: {
  mount: HTMLElement | null;
  deployment: KubeDeployment;
  scope: KubeScope;
  clusterName: string;
  hidden?: boolean;
  live?: boolean;
  onClose: () => void;
  onPod: (pod: KubePod) => void;
  onPods: () => void;
  onEvents: () => void;
  onLogs: () => void;
  onUpdate: (deployment: KubeDeployment, observed?: KubeDeployment) => void;
  onArgoOwner?: (owner: KubeResourceLink) => void;
  fluxOwner?: ReactNode;
  onEdit: (detail: KubeDeploymentDetail | undefined, onResult: (next: KubeDeploymentDetail) => void) => void;
  onDelete?: () => void;
}) {
  const { t } = useI18n();
  const [historyOpen, setHistoryOpen] = useState(false);
  const [remediateOpen, setRemediateOpen] = useState(false);
  const [detail, setDetail] = useState<KubeDeploymentDetail>();
  const [error, setError] = useState("");
  const [history, setHistory] = useState<KubeDeploymentRevision[]>();
  const [historyError, setHistoryError] = useState("");
  const [historyPending, setHistoryPending] = useState(false);
  const [mode, setMode] = useState<Exclude<Dialog, { kind: "edit" }>>();
  const [revision, setRevision] = useState(0);
  const [submitted, setSubmitted] = useState(false);
  const { uid, name } = deployment;
  const { context, namespace, profile, connectionId } = scope;
  const target = { uid, name };
  const row = deployment;
  const update = useRef(onUpdate);
  update.current = onUpdate;
  const currentRow = useRef(row);
  currentRow.current = row;

  useEffect(() => {
    let active = true;
    let timer: ReturnType<typeof setTimeout>;
    async function load() {
      try {
        const observed = currentRow.current;
        const next = await ipc.kubeDeploymentDetail(scope, { name, uid });
        if (!active) return;
        setDetail(next);
        setError("");
        update.current(next.deployment, observed);
        const status = currentRow.current === observed ? next.deployment.status : currentRow.current.status;
        if (status === "progressing" || currentRow.current !== observed)
          timer = setTimeout(() => void load(), 2500);
      } catch (reason) {
        if (active) setError(String(reason));
      }
    }
    void load();
    return () => {
      active = false;
      clearTimeout(timer);
    };
  }, [context, namespace, profile, connectionId, name, uid, row.version, revision]);

  async function loadHistory() {
    setHistoryPending(true);
    setHistoryError("");
    try {
      setHistory(await ipc.kubeDeploymentRevisions(scope, target));
    } catch (reason) {
      setHistoryError(String(reason));
    } finally {
      setHistoryPending(false);
    }
  }

  const enabled =
    !!detail && (!row.version || detail.version === row.version) && !error && row.status !== "terminating";
  const rolloutAllowed = enabled && row.status !== "paused";
  function applyResult(next: KubeDeploymentDetail) {
    setMode(undefined);
    setDetail(next);
    setSubmitted(true);
    setHistory(undefined);
    setRevision((value) => value + 1);
    onUpdate(next.deployment);
  }
  return (
    <>
      <KubernetesDrawer
        mount={mount}
        label="Deployment 详情"
        name={row.name}
        icon={Layers3}
        scope={`${clusterName} / ${namespace}`}
        hidden={hidden}
        onClose={onClose}
        actions={
          <>
            <button
              type="button"
              className="toolbar-button text-accent"
              onClick={() =>
                askAiAboutKubeResource({
                  scope,
                  clusterName,
                  kind: "deployment",
                  name: row.name,
                  namespace: row.namespace,
                  status: rollout[row.status],
                  extra: row.reason ? `${row.reason}: ${row.message}` : undefined,
                })
              }
            >
              <Bot size={14} aria-hidden="true" />问 AI
            </button>
            <button
              type="button"
              className="toolbar-button"
              disabled={!enabled}
              onClick={() => setRemediateOpen(true)}
            >
              <Wrench size={14} aria-hidden="true" />
              {t("remediate.btn")}
            </button>
            <button className="toolbar-button" onClick={onLogs}>
              <ScrollText size={14} />
              副本日志
            </button>
            <button className="toolbar-button" onClick={() => onEdit(detail, applyResult)}>
              <FileCode size={14} aria-hidden="true" />
              YAML
            </button>
            <button
              className="toolbar-button"
              disabled={!rolloutAllowed}
              onClick={() => setMode({ kind: "restart" })}
            >
              <RefreshCw size={14} aria-hidden="true" />
              重启
            </button>
            <button
              className="toolbar-button"
              disabled={!enabled}
              onClick={() => setMode({ kind: "pause", paused: row.status !== "paused" })}
            >
              {row.status === "paused" ? (
                <Play size={14} aria-hidden="true" />
              ) : (
                <Pause size={14} aria-hidden="true" />
              )}
              {row.status === "paused" ? "恢复发布" : "暂停发布"}
            </button>
            <button className="toolbar-button" disabled={!enabled} onClick={() => setMode({ kind: "scale" })}>
              <Scaling size={14} aria-hidden="true" />
              扩缩容
            </button>
            <button
              className="toolbar-button"
              disabled={!rolloutAllowed || !detail?.images.length}
              onClick={() => setMode({ kind: "image" })}
            >
              <Image size={14} aria-hidden="true" />
              更新镜像
            </button>
            <button className="toolbar-button" disabled={historyPending} onClick={() => void loadHistory()}>
              <History size={14} aria-hidden="true" />
              {historyPending ? "读取历史…" : "修订历史"}
            </button>
            <button className="toolbar-button text-danger" disabled={!onDelete} onClick={onDelete}>
              <Trash2 size={14} aria-hidden="true" />
              删除
            </button>
          </>
        }
      >
        <details
          className="mb-3 border-b border-edge"
          onToggle={(event) => setHistoryOpen(event.currentTarget.open)}
        >
          <summary className="cursor-pointer py-2 text-weak">指标 · 工作负载历史曲线</summary>
          {historyOpen && (
            <KubernetesMetricHistory scope={scope} target={{ ...target, kind: "deployment" }} />
          )}
        </details>
        <div className="mb-3 flex flex-wrap items-center justify-between gap-2">
          <span
            role="status"
            className={
              row.status === "failed" ? "text-danger" : row.status === "ready" ? "text-ok" : "text-weak"
            }
          >
            {submitted && "变更已提交 · "}
            {rollout[row.status]}
          </span>
          <button
            className="toolbar-button"
            onClick={() => setRevision((value) => value + 1)}
            aria-label="刷新 Deployment 详情"
          >
            <RefreshCw size={14} aria-hidden="true" />
            刷新
          </button>
        </div>
        {error && (
          <p role="alert" className="mb-3 whitespace-pre-wrap break-words text-warn">
            读取最新状态失败。{error}
          </p>
        )}
        {!detail && !error && (
          <p role="status" className="mb-3 text-weak">
            正在读取 Deployment 属性…
          </p>
        )}
        {row.status === "paused" && (
          <p className="mb-3 text-warn">发布已暂停，可通过 YAML 恢复后继续滚动操作。</p>
        )}
        {row.reason && (
          <p role="alert" className="mb-3 whitespace-pre-wrap break-words text-warn">
            {row.reason} · {row.message}
          </p>
        )}
        <dl className="grid grid-cols-4 divide-x divide-edge border-y border-edge bg-sidebar tabular-nums">
          {(
            [
              ["期望", row.desired],
              ["已更新", row.updated],
              ["就绪", row.ready],
              ["可用", row.available],
            ] as const
          ).map(([label, count]) => (
            <div key={label} className="min-w-0 px-2 py-2.5 text-center">
              <dt className="text-weak">{label}</dt>
              <dd className="mt-1 font-mono text-base">{count}</dd>
            </div>
          ))}
        </dl>
        <KubernetesRelatedResources
          kind="deployment"
          scope={scope}
          target={target}
          live={live && !hidden}
          resourceVersion={row.version ?? detail?.version}
          onPod={onPod}
        />
        {detail && (
          <>
            <div className="mt-4">
              <KubeSection title="属性">
                <dl>
                  {(
                    [
                      ["策略", detail.strategy],
                      [
                        "最大新增 / 不可用",
                        [detail.maxSurge, detail.maxUnavailable].filter(Boolean).join(" / "),
                      ],
                      ["当前修订", detail.revision],
                      ["控制器已观察 / 当前代次", `${detail.observedGeneration} / ${detail.generation}`],
                    ] as const
                  ).map(([label, value]) => (
                    <KubeProperty key={label} label={label}>
                      {value || "—"}
                    </KubeProperty>
                  ))}
                  {detail.labels.length > 0 && (
                    <KubeProperty label="标签">
                      <div className="flex flex-wrap gap-1">
                        {detail.labels.map(([key, value]) => (
                          <code key={key} className="rounded bg-raised px-1.5 py-0.5">
                            {key}={value}
                          </code>
                        ))}
                      </div>
                    </KubeProperty>
                  )}
                  {onArgoOwner && (
                    <KubernetesArgoOwner scope={scope} target={row} busy={!!hidden} onOpen={onArgoOwner} />
                  )}
                  {fluxOwner && <KubeProperty label="所属 Flux 对象">{fluxOwner}</KubeProperty>}
                </dl>
              </KubeSection>
            </div>
            <h4 className="mb-2 mt-5 font-semibold">容器镜像</h4>
            <ul className="divide-y divide-edge rounded border border-edge">
              {detail.images.map(([container, image]) => (
                <li
                  key={container}
                  className="grid grid-cols-[minmax(0,1fr)_minmax(0,2fr)] gap-2 px-3 py-2 font-mono"
                >
                  <span className="break-all">{container}</span>
                  <span className="break-all text-weak">{image}</span>
                </li>
              ))}
            </ul>
          </>
        )}
        <KubePodEndpointsCard scope={scope} kind="deployment" target={target} />
        <div className="mb-3 mt-5 flex items-center justify-between gap-2 border-b border-edge pb-2">
          <h4 className="font-semibold">关联资源</h4>
          <div className="flex flex-wrap justify-end gap-1">
            <button className="toolbar-button" onClick={onPods}>
              <Box size={14} aria-hidden="true" />
              查看关联 Pod
            </button>
            <button className="toolbar-button" onClick={onEvents}>
              <Clock size={14} aria-hidden="true" />
              查看事件
            </button>
          </div>
        </div>
        {historyError && (
          <p role="alert" className="mb-3 break-words text-warn">
            {historyError}
          </p>
        )}
        {history && (
          <section aria-label="Deployment 修订历史" className="mt-5">
            <h4 className="mb-2 font-semibold">修订历史</h4>
            {history.length === 0 && <p className="text-weak">没有保留的 ReplicaSet 修订。</p>}
            <ul className="divide-y divide-edge rounded border border-edge">
              {history.map((entry) => (
                <li key={entry.name} className="flex items-start justify-between gap-2 px-3 py-2.5">
                  <div className="min-w-0">
                    <p>
                      修订 {entry.revision}
                      {String(entry.revision) === detail?.revision && " · 当前"}
                    </p>
                    <p className="mt-1 break-all font-mono text-weak">
                      {entry.images.map(([container, image]) => `${container}: ${image}`).join(" · ")}
                    </p>
                  </div>
                  <button
                    className="toolbar-button shrink-0"
                    disabled={!rolloutAllowed || String(entry.revision) === detail?.revision}
                    onClick={() => setMode({ kind: "rollback", revision: entry.revision })}
                  >
                    回滚到 {entry.revision}
                  </button>
                </li>
              ))}
            </ul>
          </section>
        )}
      </KubernetesDrawer>
      {mode && (
        <DeploymentActionDialog
          mode={mode}
          scope={scope}
          clusterName={clusterName}
          deployment={row}
          detail={detail}
          onClose={() => setMode(undefined)}
          onResult={applyResult}
        />
      )}
      {remediateOpen && (
        <KubeRemediationModal
          scope={scope}
          kind="deployment"
          target={target}
          onClose={() => setRemediateOpen(false)}
          onApplied={() => setRevision((v) => v + 1)}
        />
      )}
    </>
  );
}

export function DeploymentActionDialog({
  mode,
  scope,
  clusterName,
  deployment,
  detail,
  unavailable = false,
  onClose,
  onResult,
}: {
  mode: Dialog;
  scope: KubeScope;
  clusterName: string;
  deployment: KubeDeployment;
  detail?: KubeDeploymentDetail;
  unavailable?: boolean | string;
  onClose: () => void;
  onResult: (detail: KubeDeploymentDetail) => void;
}) {
  const [manifest, setManifest] = useState<KubeDeploymentManifest>();
  const [draft, setDraft] = useState("");
  const [savedDraft, setSavedDraft] = useState("");
  const [replicas, setReplicas] = useState(String(deployment.desired));
  const [container, setContainer] = useState(detail?.images[0]?.[0] ?? "");
  const [image, setImage] = useState(detail?.images[0]?.[1] ?? "");
  const [preview, setPreview] = useState<KubeDeploymentPreview>();
  const [pending, setPending] = useState(mode.kind === "edit" ? "读取 YAML" : "");
  const [error, setError] = useState("");
  const [discard, setDiscard] = useState(false);
  const titleId = useId();
  const statusId = useId();
  const dirty = !!manifest && draft !== manifest.content;
  const guard = useKubernetesYamlGuard(mode.kind === "edit" && !!manifest);
  const close = () => {
    if (!pending) {
      if (dirty || savedDraft) setDiscard(true);
      else onClose();
    }
  };
  const dialog = useDialog(close, !!pending);
  const { context, namespace, profile, connectionId } = scope;
  const { uid, name } = deployment;
  const target = { uid, name };
  const lock = useRef(false);
  const startedVersion = useRef(detail?.version ?? "");

  useEffect(() => {
    if (mode.kind !== "edit") return;
    let active = true;
    void ipc
      .kubeDeploymentYaml(scope, { name, uid })
      .then((value) => {
        if (active) {
          setManifest(value);
          setDraft(value.content);
        }
      })
      .catch((reason) => {
        if (active) setError(String(reason));
      })
      .finally(() => {
        if (active) setPending("");
      });
    return () => {
      active = false;
    };
  }, [mode.kind, context, namespace, profile, connectionId, name, uid]);

  async function reload() {
    setPending("读取 YAML");
    setError("");
    setPreview(undefined);
    try {
      const value = await ipc.kubeDeploymentYaml(scope, target);
      if (dirty) setSavedDraft(draft);
      setManifest(value);
      setDraft(value.content);
    } catch (reason) {
      setError(String(reason));
    } finally {
      setPending("");
    }
  }

  function action(): KubeDeploymentAction {
    switch (mode.kind) {
      case "edit":
        return { kind: "edit", content: draft };
      case "scale":
        return { kind: "scale", replicas: Number(replicas) };
      case "image":
        return { kind: "image", container, image: image.trim() };
      default:
        return mode;
    }
  }

  async function submit(commit: boolean) {
    if (lock.current || unavailable) return;
    lock.current = true;
    setPending(commit ? "提交变更" : "校验变更");
    setError("");
    try {
      if (commit && preview) {
        onResult(await ipc.kubeDeploymentCommit(preview.id));
      } else {
        setPreview(
          await ipc.kubeDeploymentPrepare(
            scope,
            target,
            manifest?.version ?? startedVersion.current,
            action(),
          ),
        );
      }
    } catch (reason) {
      setError(String(reason));
      if (commit) setPreview(undefined);
    } finally {
      lock.current = false;
      setPending("");
    }
  }

  const valid =
    mode.kind === "edit"
      ? dirty
      : mode.kind === "scale"
        ? /^\d+$/.test(replicas) && Number(replicas) <= 2147483647 && Number(replicas) !== deployment.desired
        : mode.kind === "image"
          ? !!image.trim() && image.trim() !== detail?.images.find((item) => item[0] === container)?.[1]
          : true;
  const diff = preview && textDiff(preview.before, preview.after);
  return createPortal(
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/60 p-3">
      <div
        ref={dialog}
        role="dialog"
        aria-modal="true"
        aria-labelledby={titleId}
        aria-describedby={statusId}
        tabIndex={-1}
        className="flex max-h-[92vh] w-full max-w-4xl flex-col overflow-hidden rounded-xl border border-edge bg-panel text-sm shadow-2xl"
      >
        <header className="shrink-0 border-b border-edge px-4 py-3">
          <h2 id={titleId} className="font-semibold">
            {actionNames[mode.kind]}
          </h2>
          <p id={statusId} className="mt-1 break-all text-xs text-weak">
            {clusterName} / {namespace} / {name}
          </p>
        </header>
        <div className="min-h-0 overflow-auto p-4 text-xs">
          {pending && (
            <p role="status" className="mb-3 text-weak">
              正在{pending}…
            </p>
          )}
          {error && (
            <p role="alert" className="mb-3 whitespace-pre-wrap break-words text-danger select-text">
              {error}
            </p>
          )}
          {guard.error && (
            <p role="alert" className="mb-3 text-danger">
              {guard.error}
            </p>
          )}
          {unavailable && (
            <p role="status" className="mb-3 text-warn">
              {typeof unavailable === "string" ? unavailable : "原资源已从列表移除。可复制当前草稿。"}
            </p>
          )}
          {discard ? (
            <div className="flex flex-wrap items-center gap-2">
              <span className="text-warn">草稿尚未提交。</span>
              <button className="toolbar-button" onClick={() => setDiscard(false)}>
                继续编辑
              </button>
              <button className="toolbar-button text-danger" onClick={onClose}>
                放弃草稿
              </button>
            </div>
          ) : preview && diff ? (
            <>
              <h3 className="mb-2 font-medium">服务端校验通过 · 变更差异</h3>
              {preview.notices.map((notice) => (
                <p key={notice} className="mb-2 text-warn">
                  {notice}
                </p>
              ))}
              <p className="mb-2 text-weak">从第 {diff.start} 行起</p>
              <div className="grid gap-2 sm:grid-cols-2">
                <div className="min-w-0 rounded border border-edge bg-bg p-2">
                  <h4 className="mb-2 text-weak">修改前</h4>
                  <pre className="max-h-[50vh] overflow-auto font-mono text-danger select-text">
                    {diff.before.map((line) => `− ${line}`).join("\n") || "（无）"}
                  </pre>
                </div>
                <div className="min-w-0 rounded border border-edge bg-bg p-2">
                  <h4 className="mb-2 text-weak">修改后</h4>
                  <pre className="max-h-[50vh] overflow-auto font-mono text-ok select-text">
                    {diff.after.map((line) => `+ ${line}`).join("\n") || "（无）"}
                  </pre>
                </div>
              </div>
            </>
          ) : mode.kind === "edit" ? (
            <>
              {manifest && (
                <KubernetesYamlDraft
                  key={manifest.version}
                  label="Deployment YAML"
                  baseline={manifest.content}
                  draft={draft}
                  readOnly={!!pending || !!unavailable || !guard.ready}
                  onChange={setDraft}
                />
              )}
              {savedDraft && (
                <details className="mt-2 rounded border border-edge p-2">
                  <summary className="cursor-pointer">上次未提交的草稿</summary>
                  <pre tabIndex={0} className="mt-2 max-h-52 overflow-auto font-mono select-text">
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
                    恢复草稿
                  </button>
                </details>
              )}
              <button
                className="toolbar-button mt-2"
                disabled={!!pending || !!unavailable}
                onClick={() => void reload()}
              >
                读取集群最新 YAML
              </button>
            </>
          ) : mode.kind === "scale" ? (
            <label className="block max-w-64">
              <span className="mb-2 block">目标副本数 · 当前 {deployment.desired}</span>
              <input
                className={field}
                type="number"
                min={0}
                max={2147483647}
                step={1}
                value={replicas}
                disabled={!!pending}
                onChange={(event) => setReplicas(event.target.value)}
              />
              {replicas === "0" && (
                <span className="mt-2 block text-warn">缩到 0 将停止运行此 Deployment 的 Pod。</span>
              )}
            </label>
          ) : mode.kind === "image" ? (
            <div className="grid max-w-xl gap-3">
              <Select
                aria-label="容器"
                value={container}
                disabled={!!pending}
                options={detail?.images.map(([value]) => ({ value, label: value })) ?? []}
                onValueChange={(value) => {
                  setContainer(value);
                  setImage(detail?.images.find((item) => item[0] === value)?.[1] ?? "");
                }}
              />
              <label>
                <span className="mb-2 block">新镜像</span>
                <input
                  className={`${field} font-mono`}
                  value={image}
                  disabled={!!pending}
                  spellCheck={false}
                  onChange={(event) => setImage(event.target.value)}
                />
              </label>
            </div>
          ) : (
            <p className="leading-6">
              {mode.kind === "restart"
                ? "更新 Pod 模板的重启时间，控制器会按当前发布策略替换 Pod。"
                : mode.kind === "pause"
                  ? mode.paused
                    ? "将 spec.paused 设为 true，暂停后续滚动更新。"
                    : "移除 spec.paused，恢复待执行的滚动更新。"
                  : `把 Pod 模板恢复到修订 ${mode.revision}，保留当前副本数和发布策略。`}
            </p>
          )}
        </div>
        {!discard && (
          <footer className="flex shrink-0 flex-wrap justify-end gap-2 border-t border-edge bg-sidebar px-4 py-3 text-xs">
            <button className="toolbar-button" disabled={!!pending} onClick={close}>
              取消
            </button>
            {preview && (
              <button className="toolbar-button" disabled={!!pending} onClick={() => setPreview(undefined)}>
                返回
              </button>
            )}
            <button
              className="rounded border border-accent/40 bg-accent/15 px-3 py-1.5 text-accent hover:bg-accent/25 disabled:opacity-40"
              disabled={!!pending || !!unavailable || (!preview && !valid)}
              onClick={() => void submit(!!preview)}
            >
              {preview ? "确认提交" : "预览变更"}
            </button>
          </footer>
        )}
      </div>
    </div>,
    document.body,
  );
}
