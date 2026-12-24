import { useEffect, useRef, useState } from "react";
import {
  Plug,
  ArrowLeft,
  Bot,
  Box,
  FileCode,
  ScrollText,
  TerminalSquare,
  Trash2,
  TriangleAlert,
  Wrench,
} from "lucide-react";
import { askAiAboutKubeResource } from "../../lib/agent/askAi";
import { isStaleKubeTargetError } from "../../lib/kubeStaleError";
import { useI18n } from "../../lib/i18n";
import { ipc } from "../../lib/ipc";
import {
  kubeEventSummary,
  type KubeEvent,
  type KubeForward,
  type KubeLogs,
  type KubePage,
  type KubePod,
  type KubePodInspection,
  type KubePodRef,
  type KubeResourceLink,
  type KubeScope,
} from "../../lib/kube";
import { KubernetesEvidence } from "./KubernetesEvidence";
import { KubernetesPodDebug } from "./KubernetesPodDebug";
import { KubeProperty, KubeSection, KubernetesDrawer } from "./KubernetesDrawer";
import { atLogEnd, KubernetesLogExport, KubernetesLogHistory } from "./KubernetesLogHistory";
import { KubernetesSearchableLog } from "./KubernetesTextFind";
import { KubernetesMetrics } from "./KubernetesMetrics";
import { Select } from "../Select";
import { KubernetesArgoOwner } from "./KubernetesIntegrations";
import { KubeAiDiagnoseButton } from "./KubeAiDiagnoseButton";
import { KubePodFileBrowser } from "./KubePodFileBrowser";
import { KubePodEndpointsCard } from "./KubePodEndpointsCard";
import { KubeRemediationModal } from "./KubeRemediationModal";
import type { PodTool } from "./KubernetesToolDock";
import type { PodAction } from "./KubernetesObjectActions";

const EXEC_SHELL_OPTIONS = [
  { value: "/bin/sh", label: "/bin/sh" },
  { value: "/bin/bash", label: "/bin/bash" },
  { value: "/bin/ash", label: "/bin/ash" },
  { value: "/bin/zsh", label: "/bin/zsh" },
];

const phases: Record<string, string> = {
  Running: "运行中",
  Pending: "等待中",
  Succeeded: "已完成",
  Failed: "失败",
  Terminating: "终止中",
  Unknown: "未知",
  Evicted: "已驱逐",
  CrashLoopBackOff: "反复重启",
  ImagePullBackOff: "拉取镜像失败",
  ErrImagePull: "拉取镜像失败",
};

export function podPhase(pod: KubePod) {
  const waiting = pod.containers.find(
    (item) => item.kind === "app" && item.state === "waiting" && item.reason,
  )?.reason;
  const status = pod.phase === "Terminating" ? pod.phase : pod.reason || waiting || pod.phase;
  return phases[status] ?? (status || "待上报");
}

export function podAge(createdAt: string) {
  const seconds = Math.max(0, Math.floor((Date.now() - Date.parse(createdAt)) / 1000));
  if (!Number.isFinite(seconds)) return "—";
  if (seconds >= 86400) return `${Math.floor(seconds / 86400)}d`;
  if (seconds >= 3600) return `${Math.floor(seconds / 3600)}h`;
  if (seconds >= 60) return `${Math.floor(seconds / 60)}m`;
  return `${seconds}s`;
}

function PodEventTime({ time }: { time: string }) {
  if (!time) return null;
  const date = new Date(time);
  if (!Number.isFinite(date.getTime())) return <span className="text-weak">{time}</span>;
  return (
    <time dateTime={time} title={time} className="whitespace-nowrap text-[11px] text-weak">
      {date.toLocaleString()}
    </time>
  );
}

export type KubePodView =
  | "overview"
  | "events"
  | "current"
  | "previous"
  | "forward"
  | "evidence"
  | "debug"
  | "files";

export function KubernetesPodDetails({
  mount,
  pod,
  scope,
  request,
  onClose,
  from,
  onTool,
  onNode,
  onOwner,
  onNamespace,
  onClaim,
  onResource,
  onAction,
  actionsDisabled,
  onArgoOwner,
  onHandoff,
}: {
  mount: HTMLElement | null;
  pod: KubePod;
  scope: KubeScope;
  request?: { view: KubePodView };
  onClose: () => void;
  from?: string;
  onTool: (tool: PodTool, around?: string, shell?: string) => void;
  onNode: () => void;
  onOwner: () => void;
  onNamespace: () => void;
  onClaim: (name: string, namespace: string) => void;
  onResource: (link: KubeResourceLink) => void;
  onAction: (mode: PodAction) => void;
  actionsDisabled: boolean;
  onArgoOwner?: (owner: KubeResourceLink) => void;
  onHandoff?: (container: string, publish: boolean) => void;
}) {
  const { t } = useI18n();
  const [view, setView] = useState<KubePodView>("overview");
  const [remediateOpen, setRemediateOpen] = useState(false);
  const [execShell, setExecShell] = useState("/bin/sh");
  const [container, setContainer] = useState(
    (pod.containers.find((item) => item.kind === "app") ?? pod.containers[0])?.name ?? "",
  );
  const [inspection, setInspection] = useState<KubePodInspection>();
  const [inspectError, setInspectError] = useState("");
  const [forwardPort, setForwardPort] = useState<number>();
  const [events, setEvents] = useState<KubePage<KubeEvent>>();
  const [logs, setLogs] = useState<KubeLogs>();
  const [auto, setAuto] = useState(false);
  const [revision, setRevision] = useState(0);
  const [error, setError] = useState("");
  const { context, namespace, profile, connectionId } = scope;
  const { name, uid } = pod;
  const selected = pod.containers.find((item) => item.name === container);
  const logMode = view === "current" || view === "previous";
  const logArea = useRef<HTMLPreElement>(null);
  const atEnd = useRef(true);
  const appliedRequest = useRef<typeof request>(undefined);

  useEffect(() => {
    let active = true;
    void ipc
      .kubeInspectPod(scope, { name, uid })
      .then((result) => {
        if (active) setInspection(result);
      })
      .catch((reason) => {
        if (active) setInspectError(String(reason));
      });
    return () => {
      active = false;
    };
  }, [context, namespace, profile, connectionId, name, uid]);

  useEffect(() => {
    if (!request || request === appliedRequest.current) return;
    appliedRequest.current = request;
    setView(request.view);
    if (request.view === "previous") {
      setContainer(
        (value) =>
          pod.containers.find((item) => item.name === value && item.restarts)?.name ??
          pod.containers.find((item) => item.restarts)?.name ??
          value,
      );
    }
    setLogs(undefined);
    setAuto(false);
    setError("");
    setRevision((value) => value + 1);
  }, [request, pod.containers]);

  useEffect(() => {
    if (view !== "events" && !logMode) return;
    if (logMode && (!container || (view === "previous" && !selected?.restarts))) return;
    let active = true;
    let timer: ReturnType<typeof setTimeout>;
    const target = { name, uid };
    async function read() {
      try {
        if (view === "events") {
          const result = await ipc.kubeEvents(scope, target);
          if (active) setEvents(result);
        } else {
          const result = await ipc.kubeLogs(scope, target, container, view === "previous");
          if (active) setLogs(result);
        }
        if (active) {
          setError("");
          if (auto && view === "current") timer = setTimeout(() => void read(), 2500);
        }
      } catch (reason) {
        if (active) {
          setError(String(reason));
          setAuto(false);
        }
      }
    }
    void read();
    return () => {
      active = false;
      clearTimeout(timer);
    };
  }, [
    view,
    logMode,
    context,
    namespace,
    profile,
    connectionId,
    name,
    uid,
    container,
    revision,
    auto,
    selected?.restarts,
  ]);

  useEffect(() => {
    if (view !== "overview") return;
    let active = true;
    void ipc.kubeEvents(scope, { name, uid }).then(
      (page) => {
        if (active) setEvents(page);
      },
      (reason) => {
        if (active) setError(String(reason));
      },
    );
    return () => {
      active = false;
    };
  }, [view, context, namespace, profile, connectionId, name, uid]);

  useEffect(() => {
    if (logArea.current && atEnd.current) logArea.current.scrollTop = logArea.current.scrollHeight;
  }, [logs]);

  function change(next: typeof view) {
    if (next !== view) setLogs(undefined);
    setError("");
    setView(next);
    setAuto(false);
    setRevision((value) => value + 1);
  }

  const eventLogs = (time: string) =>
    Number.isFinite(Date.parse(time)) && (
      <button type="button" className="kube-resource-link" onClick={() => onTool("aggregate", time)}>
        查看时段日志
      </button>
    );
  const running = pod.containers.some((item) => item.state === "running");
  return (
    <KubernetesDrawer
      mount={mount}
      label="Pod 详情"
      name={name}
      icon={Box}
      scope={namespace}
      onClose={onClose}
      scrollKey={view}
      quickActions={
        <>
          <button
            type="button"
            className="toolbar-button"
            aria-label="聚合日志"
            title="聚合日志"
            onClick={() => onTool("aggregate")}
          >
            <ScrollText size={16} />
          </button>
          <Select
            aria-label="Exec Shell"
            className="!min-h-7 !px-2 !py-0.5 font-mono text-[11px]"
            value={execShell}
            disabled={!running}
            options={EXEC_SHELL_OPTIONS}
            onValueChange={setExecShell}
          />
          <button
            type="button"
            className="toolbar-button"
            aria-label="Shell"
            title={`Shell (${execShell})`}
            disabled={!running}
            onClick={() => onTool("shell", undefined, execShell)}
          >
            <TerminalSquare size={16} />
          </button>
          <button
            type="button"
            className="toolbar-button"
            aria-label="Attach"
            title="Attach"
            disabled={!running}
            onClick={() => onTool("attach")}
          >
            <Plug size={16} />
          </button>
          <span aria-hidden="true" className="mx-1 h-4 border-l border-edge" />
          <button
            type="button"
            className="toolbar-button"
            aria-label="编辑 YAML"
            title="编辑 YAML"
            disabled={actionsDisabled}
            onClick={() => onAction("edit")}
          >
            <FileCode size={16} />
          </button>
          <button
            type="button"
            className="toolbar-button"
            aria-label="驱逐 Pod"
            title="驱逐 Pod"
            disabled={actionsDisabled || pod.phase === "Terminating"}
            onClick={() => onAction("evict")}
          >
            <TriangleAlert size={16} />
          </button>
          <button
            type="button"
            className="toolbar-button hover:text-danger"
            aria-label="删除 Pod"
            title="删除 Pod"
            disabled={actionsDisabled || pod.phase === "Terminating"}
            onClick={() => onAction("delete")}
          >
            <Trash2 size={16} />
          </button>
        </>
      }
      actions={
        <>
          {from && (
            <button type="button" className="toolbar-button" onClick={onClose}>
              <ArrowLeft size={14} aria-hidden="true" />
              返回 {from}
            </button>
          )}
          <div className="kube-inspector-tabs">
            <button
              type="button"
              className="toolbar-button"
              aria-pressed={view === "overview"}
              onClick={() => change("overview")}
            >
              概览
            </button>
            <button
              type="button"
              className="toolbar-button"
              aria-pressed={view === "events"}
              onClick={() => change("events")}
            >
              查看事件
            </button>
            <button
              type="button"
              className="toolbar-button"
              aria-pressed={view === "current"}
              disabled={!selected}
              onClick={() => change("current")}
            >
              当前日志
            </button>
            <button
              type="button"
              className="toolbar-button"
              aria-pressed={view === "previous"}
              disabled={!pod.containers.some((item) => item.restarts)}
              onClick={() => {
                if (!selected?.restarts)
                  setContainer(pod.containers.find((item) => item.restarts)?.name ?? container);
                change("previous");
              }}
            >
              上一次日志
            </button>
            <button
              type="button"
              className="toolbar-button"
              aria-pressed={view === "forward"}
              disabled={pod.phase !== "Running"}
              onClick={() => {
                setForwardPort(undefined);
                change("forward");
              }}
            >
              端口转发
            </button>
            <button
              type="button"
              className="toolbar-button"
              aria-pressed={view === "files"}
              disabled={pod.phase !== "Running"}
              onClick={() => change("files")}
            >
              文件浏览
            </button>
            <button
              type="button"
              className="toolbar-button"
              aria-pressed={view === "debug"}
              disabled={pod.phase !== "Running"}
              onClick={() => change("debug")}
            >
              调试容器
            </button>
            <button
              type="button"
              className="toolbar-button"
              aria-pressed={view === "evidence"}
              onClick={() => change("evidence")}
            >
              排障证据
            </button>
          </div>
        </>
      }
    >
      {(view === "overview" || logMode || view === "events") && (
        <div className="kube-pod-operations">
          <button
            type="button"
            className="toolbar-button"
            disabled={!pod.containers.length}
            onClick={() => onTool("logs")}
          >
            <ScrollText size={14} aria-hidden="true" />
            实时日志
          </button>
          <KubeAiDiagnoseButton
            compact
            scope={scope}
            pod={pod}
            container={logMode ? container : undefined}
            statusText={podPhase(pod)}
            disabled={isStaleKubeTargetError(error)}
          />
          <button
            type="button"
            className="toolbar-button text-accent disabled:opacity-45"
            disabled={isStaleKubeTargetError(error)}
            title={isStaleKubeTargetError(error) ? error : undefined}
            onClick={() =>
              askAiAboutKubeResource({ scope, kind: "pod", name, namespace, status: podPhase(pod) })
            }
          >
            <Bot size={14} aria-hidden="true" />问 AI
          </button>
          <button
            type="button"
            className="toolbar-button"
            disabled={actionsDisabled}
            onClick={() => setRemediateOpen(true)}
          >
            <Wrench size={14} aria-hidden="true" />
            {t("remediate.btn")}
          </button>
        </div>
      )}
      {view === "overview" && (
        <>
          <KubernetesMetrics inspector scope={scope} target={{ kind: "pod", name, uid }} />
          <KubeSection title="属性">
            <dl>
              <KubeProperty label="状态">
                <span
                  className={
                    pod.phase === "Running" &&
                    pod.containers.filter((item) => item.kind === "app").every((item) => item.ready)
                      ? "text-ok"
                      : "text-warn"
                  }
                >
                  {podPhase(pod)}
                </span>
              </KubeProperty>
              <KubeProperty label="命名空间">
                <button className="kube-resource-link" onClick={onNamespace}>
                  {namespace}
                </button>
              </KubeProperty>
              {pod.owner && (
                <KubeProperty label="控制器">
                  {pod.ownerUid ? (
                    <button className="kube-resource-link" onClick={onOwner}>
                      {pod.owner}
                    </button>
                  ) : (
                    pod.owner
                  )}
                </KubeProperty>
              )}
              {onArgoOwner && (
                <KubernetesArgoOwner scope={scope} target={pod} busy={actionsDisabled} onOpen={onArgoOwner} />
              )}
              <KubeProperty label="节点">
                {pod.node ? (
                  <button className="kube-resource-link" onClick={onNode}>
                    {pod.node}
                  </button>
                ) : (
                  "—"
                )}
              </KubeProperty>
              {inspection?.schedulingCondition &&
                (pod.phase === "Pending" || inspection.schedulingCondition.status === "False") && (
                  <KubeProperty label="调度状态">
                    <div className="space-y-1">
                      <span
                        className={inspection.schedulingCondition.status === "True" ? "text-ok" : "text-warn"}
                      >
                        {inspection.schedulingCondition.reason || inspection.schedulingCondition.status}
                      </span>
                      {inspection.schedulingCondition.message && (
                        <p className="whitespace-pre-wrap break-words text-[11px] leading-relaxed text-neutral-300">
                          {inspection.schedulingCondition.message}
                        </p>
                      )}
                    </div>
                  </KubeProperty>
                )}
              {inspection?.karpenterNodePool && (
                <KubeProperty label="Karpenter NodePool">
                  <button
                    type="button"
                    className="kube-resource-link break-all"
                    disabled={actionsDisabled}
                    onClick={() =>
                      onResource({
                        kind: "NodePool",
                        name: inspection.karpenterNodePool!,
                        namespace: "",
                        uid: "",
                      })
                    }
                  >
                    {inspection.karpenterNodePool}
                  </button>
                </KubeProperty>
              )}
              {inspection?.properties.map(([label, value]) => (
                <KubeProperty key={label} label={label}>
                  {label === "创建时间" && Number.isFinite(Date.parse(value)) ? (
                    <time dateTime={value}>
                      {podAge(value)} · {new Date(value).toLocaleString()}
                    </time>
                  ) : (
                    value
                  )}
                </KubeProperty>
              ))}
              {(
                [
                  ["PriorityClass", inspection?.priorityClass],
                  ["RuntimeClass", inspection?.runtimeClass],
                ] as const
              ).map(
                ([kind, target]) =>
                  target && (
                    <KubeProperty key={kind} label={kind}>
                      <button
                        type="button"
                        className="kube-resource-link break-all"
                        disabled={actionsDisabled}
                        onClick={() => onResource({ kind, name: target, namespace: "", uid: "" })}
                      >
                        {target}
                      </button>
                    </KubeProperty>
                  ),
              )}
              <KubeProperty label="QoS">{pod.qos || "—"}</KubeProperty>
              {!!inspection?.claims?.length && (
                <KubeProperty label="PVC">
                  <ul className="space-y-1">
                    {inspection.claims.map((claim) => (
                      <li key={claim}>
                        <button
                          type="button"
                          className="kube-resource-link break-all"
                          onClick={() => onClaim(claim, namespace)}
                        >
                          {claim}
                        </button>
                      </li>
                    ))}
                  </ul>
                </KubeProperty>
              )}
              {!!inspection?.deviceClaims?.length && (
                <KubeProperty label="设备声明">
                  <ul className="space-y-2">
                    {inspection.deviceClaims.map(({ name, claim, template, containers }) => (
                      <li key={name} className="flex flex-wrap items-baseline gap-x-2 gap-y-1">
                        <span>{name}</span>
                        {claim ? (
                          <button
                            type="button"
                            className="kube-resource-link break-all"
                            onClick={() =>
                              onResource({ kind: "ResourceClaim", name: claim, namespace, uid: "" })
                            }
                          >
                            {claim}
                          </button>
                        ) : (
                          <span className="text-weak">待生成声明</span>
                        )}
                        {template && (
                          <button
                            type="button"
                            className="kube-resource-link break-all"
                            onClick={() =>
                              onResource({
                                kind: "ResourceClaimTemplate",
                                name: template,
                                namespace,
                                uid: "",
                              })
                            }
                          >
                            模板 {template}
                          </button>
                        )}
                        {!!containers.length && (
                          <span className="text-weak">容器 {containers.join(", ")}</span>
                        )}
                      </li>
                    ))}
                  </ul>
                </KubeProperty>
              )}
              {inspection?.labels?.length ? (
                <KubeProperty label="标签">
                  <details>
                    <summary className="cursor-pointer">{inspection.labels.length} 项</summary>
                    <div className="mt-2 flex flex-wrap gap-1">
                      {inspection.labels.map(([key, value]) => (
                        <code key={key} className="rounded bg-raised px-1.5 py-0.5">
                          {key}={value}
                        </code>
                      ))}
                    </div>
                  </details>
                </KubeProperty>
              ) : null}
              {inspection?.annotations?.length ? (
                <KubeProperty label="注解">
                  <details>
                    <summary className="cursor-pointer">{inspection.annotations.length} 项</summary>
                    <ul className="mt-2 space-y-1 font-mono">
                      {inspection.annotations.map((key) => (
                        <li key={key}>{key}</li>
                      ))}
                    </ul>
                  </details>
                </KubeProperty>
              ) : null}
            </dl>
          </KubeSection>
          <KubeSection title={`容器 · ${pod.containers.length}`}>
            {inspectError && <p className="py-2 text-warn">无法读取容器属性。{inspectError}</p>}
            <div className="divide-y divide-edge border-y border-edge">
              {pod.containers.map((item) => {
                const details = inspection?.containers.find((container) => container.name === item.name);
                return (
                  <details
                    key={item.name}
                    open={
                      item.name === (pod.containers.find((c) => c.kind === "app") ?? pod.containers[0])?.name
                    }
                  >
                    <summary className="cursor-pointer py-2.5">
                      <span className="ml-2 font-semibold">{item.name}</span>
                      <span className="ml-3 text-weak">
                        {item.kind === "init" ? "Init · " : item.kind === "ephemeral" ? "临时 · " : ""}
                        <span className={item.ready ? "text-ok" : ""}>
                          {item.ready
                            ? "已就绪"
                            : { running: "运行中", waiting: "等待中", terminated: "已终止", unknown: "未知" }[
                                item.state
                              ]}
                        </span>
                        {" · "}重启 {item.restarts ?? "—"}
                        {item.reason && ` · ${item.reason}`}
                      </span>
                    </summary>
                    {details && (
                      <dl>
                        {details.properties.map(([label, value]) => (
                          <KubeProperty key={label} label={label}>
                            {label === "镜像" || label === "挂载" ? <code>{value}</code> : value}
                          </KubeProperty>
                        ))}
                        {details.ports.length > 0 && (
                          <KubeProperty label="端口">
                            <div className="flex flex-wrap gap-2">
                              {details.ports.map((port) => (
                                <button
                                  key={`${port.protocol}:${port.port}`}
                                  className="toolbar-button text-accent"
                                  disabled={port.protocol !== "TCP" || pod.phase !== "Running"}
                                  onClick={() => {
                                    setForwardPort(port.port);
                                    change("forward");
                                  }}
                                >
                                  {port.name && `${port.name} · `}
                                  {port.port}/{port.protocol}
                                  {port.protocol === "TCP" && " · 转发"}
                                </button>
                              ))}
                            </div>
                          </KubeProperty>
                        )}
                        {details.environment.length > 0 && (
                          <KubeProperty label="环境配置">
                            <details>
                              <summary className="cursor-pointer">
                                {details.environment.length} 项变量 / 引用
                              </summary>
                              <ul className="mt-2 space-y-1">
                                {details.environment.map(([name, kind], index) => (
                                  <li key={index}>
                                    {name} <span className="text-weak">· {kind}</span>
                                  </li>
                                ))}
                              </ul>
                            </details>
                          </KubeProperty>
                        )}
                      </dl>
                    )}
                  </details>
                );
              })}
            </div>
          </KubeSection>
          <KubePodEndpointsCard scope={scope} kind="pod" target={{ name, uid }} />
          <KubeSection title="近期事件">
            {events && !events.items.length && <p className="text-weak">没有保留的 Pod 事件。</p>}
            {!events && !error && (
              <p role="status" className="text-weak">
                正在读取事件…
              </p>
            )}
            {events?.items.slice(0, 3).map((item, index) => (
              <div className="border-t border-edge py-2" key={index}>
                <div className="flex flex-wrap justify-between gap-1">
                  <span className={item.kind === "Warning" ? "text-warn" : ""}>
                    {item.reason || item.kind}
                  </span>
                  <PodEventTime time={item.time} />
                </div>
                <p className="mt-1 break-words text-weak" title={item.message}>
                  {kubeEventSummary(item.message)}
                </p>
                {eventLogs(item.time)}
              </div>
            ))}
            {!!events?.items.length && (
              <button className="kube-resource-link mt-2" onClick={() => change("events")}>
                查看全部事件
              </button>
            )}
          </KubeSection>
        </>
      )}
      {error && (
        <p role="alert" className="mb-3 whitespace-pre-wrap break-words text-danger">
          {error}
        </p>
      )}
      {view === "events" && (
        <section aria-label="Pod 事件">
          <h4 className="sr-only">Pod 事件</h4>
          {!events && !error && (
            <p role="status" className="text-weak">
              正在读取事件…
            </p>
          )}
          {events?.limited && <p className="text-warn">仅显示首批事件。</p>}
          {events && !events.items.length && <p className="text-weak">没有保留的 Pod 事件。</p>}
          <ul className="divide-y divide-edge border-y border-edge">
            {events?.items.map((item, index) => (
              <li key={index} className="break-words py-2">
                <div className="flex flex-wrap items-baseline justify-between gap-1">
                  <span className={item.kind === "Warning" ? "text-warn" : ""}>
                    {item.reason || item.kind || "事件"}
                    {item.count > 1 && ` ×${item.count}`}
                  </span>
                  <PodEventTime time={item.time} />
                </div>
                <p className="mt-1">{item.message}</p>
                {eventLogs(item.time)}
              </li>
            ))}
          </ul>
        </section>
      )}
      {logMode && (
        <section aria-label="容器日志">
          <div className="mb-2 flex flex-wrap items-center gap-1.5">
            <Select
              aria-label="日志容器"
              className="min-w-24 max-w-full flex-1 basis-24"
              value={container}
              options={pod.containers
                .filter((item) => view !== "previous" || item.restarts)
                .map((item) => ({ value: item.name, label: item.name }))}
              onValueChange={(value) => {
                setLogs(undefined);
                setContainer(value);
                setAuto(false);
                setError("");
                atEnd.current = true;
              }}
            />
            <button className="toolbar-button" onClick={() => setRevision((value) => value + 1)}>
              刷新日志
            </button>
            <KubernetesLogExport
              key={`${container}/${view}`}
              content={logs?.text ?? ""}
              target={name}
              container={container}
            />
            {view === "current" && (
              <label className="flex items-center gap-2 text-weak">
                <input
                  type="checkbox"
                  checked={auto}
                  onChange={(event) => {
                    atEnd.current = true;
                    setAuto(event.target.checked);
                  }}
                />
                自动刷新
              </label>
            )}
          </div>
          <p className="mb-2 text-weak">
            {t("kube.pod.logLimit")}
            {auto && ` · ${t("kube.pod.logInterval")}`}
          </p>
          {logs?.limited && (
            <p className="mb-2 text-warn">已达到单次读取上限，可用下方的「按时间回查」读取更早的日志。</p>
          )}
          {logs?.text ? (
            <KubernetesSearchableLog
              ref={logArea}
              text={logs.text}
              aria-label="日志文本"
              tabIndex={0}
              onScroll={(event) => {
                if (event.currentTarget.clientHeight) atEnd.current = atLogEnd(event.currentTarget);
              }}
              className="max-h-[52vh] min-h-20 overflow-auto rounded border border-edge bg-bg p-2.5 font-mono leading-5 select-text"
            />
          ) : (
            <p role="status" className="text-weak">
              {logs ? "本次没有返回日志。" : error ? "可以刷新日志重试。" : "正在读取日志…"}
            </p>
          )}
          {container && (
            <KubernetesLogHistory
              key={`${container}/${view}`}
              scope={scope}
              target={{ name, uid }}
              container={container}
              previous={view === "previous"}
              before={logs?.text.split(" ", 1)[0]}
            />
          )}
        </section>
      )}
      {view === "evidence" && (
        <KubernetesEvidence
          key={`${uid}/${container}`}
          scope={scope}
          pod={pod}
          container={container}
          onHandoff={onHandoff && !actionsDisabled ? () => onHandoff(container, true) : undefined}
          onAddHandoff={onHandoff && !actionsDisabled ? () => onHandoff(container, false) : undefined}
        />
      )}
      <div hidden={view !== "forward"}>
        {view === "forward" && (
          <KubernetesPortForward scope={scope} target={{ name, uid }} initialPort={forwardPort} />
        )}
      </div>
      {view === "files" && <KubePodFileBrowser key={`files-${uid}`} scope={scope} pod={pod} />}
      {view === "debug" && <KubernetesPodDebug key={uid} scope={scope} pod={pod} />}
      {remediateOpen && (
        <KubeRemediationModal
          scope={scope}
          kind="pod"
          target={{ name, uid }}
          onClose={() => setRemediateOpen(false)}
          onApplied={() => setRevision((v) => v + 1)}
        />
      )}
    </KubernetesDrawer>
  );
}

export function KubernetesPortForward({
  scope,
  target,
  initialPort,
  service = false,
}: {
  scope: KubeScope;
  target: KubePodRef;
  initialPort?: number;
  service?: boolean;
}) {
  const { t } = useI18n();
  const [local, setLocal] = useState("");
  const [remote, setRemote] = useState(initialPort?.toString() ?? "");
  const [forward, setForward] = useState<KubeForward>();
  const [pending, setPending] = useState(false);
  const [status, setStatus] = useState("");
  const [error, setError] = useState("");
  const [checkError, setCheckError] = useState("");
  const active = useRef(true);
  const lock = useRef(false);

  useEffect(() => {
    active.current = true;
    return () => {
      active.current = false;
    };
  }, []);

  useEffect(() => {
    setCheckError("");
    if (!forward) return;
    const id = forward.id;
    let alive = true;
    let timer: ReturnType<typeof setTimeout>;
    async function check() {
      try {
        const running = await ipc.kubePortForwardActive(id);
        if (!alive) return;
        setCheckError("");
        if (!running) {
          setForward(undefined);
          setStatus("端口转发已结束。");
          return;
        }
      } catch (reason) {
        if (alive) setCheckError(`暂时无法核对端口转发，正在重试。${String(reason)}`);
      }
      if (alive) timer = setTimeout(() => void check(), 1800);
    }
    timer = setTimeout(() => void check(), 1800);
    return () => {
      alive = false;
      clearTimeout(timer);
    };
  }, [forward]);

  useEffect(() => {
    let alive = true;
    void ipc
      .kubePortForwards()
      .then((rows) => {
        if (!alive || lock.current) return;
        const match = rows?.find(
          (row) =>
            row.active &&
            row.context === scope.context &&
            (row.profile ?? undefined) === scope.profile &&
            row.connectionId === scope.connectionId &&
            row.namespace === scope.namespace &&
            row.uid === target.uid &&
            row.service === service &&
            (initialPort === undefined || row.remotePort === initialPort),
        );
        if (match) {
          setForward(match);
          setRemote(String(match.remotePort));
        }
      })
      .catch(() => {});
    return () => {
      alive = false;
    };
  }, [scope.context, scope.profile, scope.connectionId, scope.namespace, target.uid, service, initialPort]);

  const validPort = (value: string) =>
    /^\d{1,5}$/.test(value) && Number(value) >= 1 && Number(value) <= 65535;
  async function toggle() {
    if (lock.current) return;
    lock.current = true;
    setPending(true);
    setError("");
    setStatus("");
    try {
      if (forward) {
        await ipc.kubePortForwardStop(forward.id);
        if (active.current) {
          setForward(undefined);
          setStatus("端口转发已停止。");
        }
      } else {
        const next = await ipc.kubePortForward(scope, target, Number(local) || 0, Number(remote), service);
        if (active.current) setForward(next);
      }
    } catch (reason) {
      if (active.current) setError(String(reason));
    } finally {
      lock.current = false;
      if (active.current) setPending(false);
    }
  }

  return (
    <section aria-label={service ? "Service 端口转发" : "Pod 端口转发"}>
      <div className="mb-3 flex flex-wrap items-center justify-between gap-1">
        <h4 className="font-semibold">端口转发</h4>
        <span className="text-weak">{t("kube.forward.localOnly")}</span>
      </div>
      <div className="grid grid-cols-2 gap-2">
        <label className="min-w-0">
          {service ? "Service 端口" : "Pod 端口"}
          <input
            type="number"
            min={1}
            max={65535}
            value={remote}
            disabled={pending || !!forward}
            className="mt-1 w-full rounded border border-edge bg-raised p-2"
            onChange={(event) => setRemote(event.target.value)}
          />
        </label>
        <label className="min-w-0">
          本机端口
          <input
            type="number"
            min={1}
            max={65535}
            value={local}
            placeholder="自动分配"
            disabled={pending || !!forward}
            className="mt-1 w-full rounded border border-edge bg-raised p-2"
            onChange={(event) => setLocal(event.target.value)}
          />
        </label>
      </div>
      <button
        type="button"
        className="toolbar-button mt-3"
        disabled={pending || (!forward && (!validPort(remote) || (!!local && !validPort(local))))}
        onClick={() => void toggle()}
      >
        {pending ? "处理中…" : forward ? "停止转发" : "开启转发"}
      </button>
      {forward && (
        <p role="status" className="mt-2 font-mono text-ok select-text">
          127.0.0.1:{forward.localPort} → {service ? "Service" : "Pod"}:{remote}
        </p>
      )}
      {status && (
        <p role="status" className="mt-2 text-weak">
          {status}
        </p>
      )}
      {(error || checkError) && (
        <p role="alert" className="mt-2 whitespace-pre-wrap break-words text-danger">
          {error || checkError}
        </p>
      )}
    </section>
  );
}
