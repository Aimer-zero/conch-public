import { useEffect, useMemo, useState, type ReactNode } from "react";
import { ArrowUpRight, RefreshCw } from "lucide-react";
import { ipc } from "../../lib/ipc";
import type {
  KubeEndpoint,
  KubeNodeDevices,
  KubePage,
  KubePod,
  KubePodLink,
  KubePodRef,
  KubeResourceLink,
  KubeScope,
} from "../../lib/kube";
import { KubernetesNodePodTable } from "./KubernetesNodePodTable";
import { KubernetesNamespaceSelect } from "./KubernetesNamespaceSelect";
import { podPhase } from "./KubernetesPodDetails";
import { mergeKubeChanges, useKubernetesWatch } from "./useKubernetesWatch";

const endpointState = {
  ready: { label: "就绪", tone: "text-ok" },
  unready: { label: "未就绪", tone: "text-warn" },
  terminating: { label: "终止中", tone: "text-warn" },
  unknown: { label: "未知", tone: "text-weak" },
};

export function KubernetesNodeDevices({
  scope,
  target,
  onOpen,
}: {
  scope: KubeScope;
  target: KubePodRef;
  onOpen: (link: KubeResourceLink) => void;
}) {
  const [open, setOpen] = useState(false);
  const [revision, refresh] = useState(0);
  const [data, setData] = useState<KubeNodeDevices>();
  const [error, setError] = useState("");
  const { context, profile, connectionId } = scope;
  const { name, uid } = target;
  useEffect(() => {
    if (!open) return;
    let active = true;
    setData(undefined);
    setError("");
    void ipc.kubeNodeDevices({ context, profile, connectionId, namespace: "" }, { name, uid }).then(
      (result) => {
        if (active) setData(result);
      },
      (reason) => {
        if (active) setError(String(reason));
      },
    );
    return () => {
      active = false;
    };
  }, [open, revision, context, profile, connectionId, name, uid]);
  const incomplete = data?.claimsLimited || !!data?.claimsError;
  return (
    <details
      aria-label="节点设备"
      className="mt-5 border-t border-edge pt-3"
      open={open}
      onToggle={(event) => setOpen(event.currentTarget.open)}
    >
      <summary className="cursor-pointer text-sm font-semibold">
        节点设备{data ? ` · ${data.items.length}` : ""}
      </summary>
      {open && (
        <div className="mt-2 space-y-2">
          {!data && !error && (
            <p role="status" className="text-weak">
              正在读取设备切片和占用…
            </p>
          )}
          {error && (
            <p role="alert" className="break-words text-warn">
              {error}
            </p>
          )}
          {data?.poolsUpdating && <p className="text-warn">部分设备池正在更新，清单可能不完整。</p>}
          {data?.slicesLimited && <p className="text-warn">设备清单达到读取上限。</p>}
          {data?.claimsError && (
            <p role="status" className="break-words text-warn">
              无法读取设备声明。{data.claimsError}
            </p>
          )}
          {data?.claimsLimited && <p className="text-warn">设备声明达到读取上限，部分占用无法确认。</p>}
          {data && !data.items.length && !data.slicesLimited && !data.poolsUpdating && (
            <p className="text-weak">当前没有发布给此节点的设备。</p>
          )}
          {(data || error) && (
            <button type="button" className="toolbar-button" onClick={() => refresh((value) => value + 1)}>
              <RefreshCw size={14} aria-hidden="true" />
              刷新节点设备
            </button>
          )}
          <ul className="divide-y divide-edge">
            {data?.items.map((device) => (
              <li key={JSON.stringify([device.driver, device.pool, device.name])} className="space-y-1 py-2">
                <div className="flex flex-wrap items-baseline justify-between gap-x-3">
                  <button
                    type="button"
                    className="kube-resource-link break-all text-left"
                    title={device.slice.name}
                    onClick={() => onOpen(device.slice)}
                  >
                    {device.name}
                  </button>
                  <span className="text-weak">
                    {device.claims.length ? "已分配" : incomplete ? "占用未知" : "未分配"}
                  </span>
                </div>
                <p className="break-all font-mono text-weak">
                  {device.driver} · {device.pool}
                </p>
                {device.description && <p className="break-words">{device.description}</p>}
                {!!device.claims.length && (
                  <ul aria-label="占用声明" className="space-y-1">
                    {device.claims.map((claim) => (
                      <li key={claim.uid}>
                        <button
                          type="button"
                          className="kube-resource-link break-all text-left"
                          onClick={() => onOpen(claim)}
                        >
                          {claim.namespace}/{claim.name}
                        </button>
                      </li>
                    ))}
                  </ul>
                )}
              </li>
            ))}
          </ul>
        </div>
      )}
    </details>
  );
}

export function KubernetesRelatedResources({
  kind,
  scope,
  target,
  onPod,
  onSlice,
  resourceVersion,
  live,
  renderPodAction,
  namespaces = [],
  namespaceError,
  onRefreshNamespaces,
}: {
  scope: KubeScope;
  target: KubePodRef;
  onSlice?: (slice: KubeResourceLink) => void;
  resourceVersion?: string;
  live?: boolean;
  renderPodAction?: (pod: KubePodLink) => ReactNode;
  namespaces?: string[];
  namespaceError?: string;
  onRefreshNamespaces?: () => void;
} & (
  | { kind: "node" | "service" | "slice" | "claim"; onPod: (pod: KubePodLink) => void }
  | { kind: "deployment"; onPod: (pod: KubePod) => void }
)) {
  const [endpoints, setEndpoints] = useState<KubePage<KubeEndpoint>>();
  const [pods, setPods] = useState<KubePage<KubePod>>();
  const [error, setError] = useState("");
  const [pending, setPending] = useState(true);
  const [revision, setRevision] = useState(0);
  const [cursor, setCursor] = useState<string>();
  const [podNamespace, setPodNamespace] = useState(scope.namespace);
  const [endpointVersion, setEndpointVersion] = useState<string>();
  const [endpointsChanged, setEndpointsChanged] = useState(false);
  const [podVersion, setPodVersion] = useState<string>();
  const [deploymentPodsChanged, setDeploymentPodsChanged] = useState(false);
  const { context, namespace, profile, connectionId } = scope;
  const { name, uid } = target;

  useEffect(() => {
    let active = true;
    setPending(true);
    setError("");
    const reference = { name, uid };
    async function read() {
      try {
        if (kind === "service" || kind === "slice") {
          const result =
            kind === "service"
              ? await ipc.kubeServiceEndpoints(scope, reference)
              : await ipc.kubeSliceEndpoints(scope, reference);
          if (!Array.isArray(result?.items)) throw Error("Kubernetes 返回了无效的端点列表。");
          if (active) {
            setEndpoints(result);
            if (kind === "service") setEndpointVersion((previous) => previous ?? result.resourceVersion);
          }
        } else {
          const result =
            kind === "deployment"
              ? await ipc.kubeDeploymentPods(scope, reference)
              : kind === "claim"
                ? await ipc.kubeClaimPods(scope, reference, cursor)
                : await ipc.kubeNodePods({ ...scope, namespace: podNamespace }, reference, cursor);
          if (!Array.isArray(result?.items)) throw Error("Kubernetes 返回了无效的 Pod 列表。");
          if (
            kind === "node" &&
            cursor &&
            (result.resourceVersion !== pods?.resourceVersion || result.cursor === cursor)
          ) {
            throw Error("Pod 分页快照已变化，请刷新节点上的 Pod 后重试。");
          }
          if (active && kind === "node") setPodVersion(result.limited ? undefined : result.resourceVersion);
          if (active && kind === "deployment")
            setPodVersion((previous) => previous ?? result.resourceVersion);
          if (active)
            setPods((previous) =>
              cursor && previous ? { ...result, items: [...previous.items, ...result.items] } : result,
            );
        }
      } catch (reason) {
        if (active) {
          setError(String(reason));
          setEndpoints(undefined);
          setEndpointVersion(undefined);
          setPodVersion(undefined);
          if (kind !== "node" || !cursor) setPods(undefined);
        }
      } finally {
        if (active) setPending(false);
      }
    }
    void read();
    return () => {
      active = false;
    };
  }, [
    kind,
    context,
    namespace,
    profile,
    connectionId,
    name,
    uid,
    revision,
    podNamespace,
    resourceVersion,
    cursor,
  ]);

  const endpointWatch = useMemo(
    () => (kind === "service" ? { serviceEndpoints: { name, uid } } : undefined),
    [kind, name, uid],
  );
  const following = !!live && !!endpointWatch && !!endpointVersion;
  const watch = useKubernetesWatch(
    scope,
    endpointWatch,
    endpointVersion ? { [namespace]: endpointVersion } : undefined,
    following,
    JSON.stringify([context, profile, connectionId, namespace, uid]),
    () => setEndpointsChanged(true),
    async (_, isCurrent) => {
      if (pending) throw Error("正在刷新端点。");
      const result = await ipc.kubeServiceEndpoints(scope, { name, uid });
      if (!Array.isArray(result?.items) || !result.resourceVersion)
        throw Error("端点列表缺少可用的资源版本，可手动刷新。");
      if (isCurrent()) {
        setEndpoints(result);
        setError("");
      }
      return result.resourceVersion;
    },
  );
  useEffect(() => {
    if (!following || !endpointsChanged || pending) return;
    setEndpointsChanged(false);
    setRevision((value) => value + 1);
  }, [following, endpointsChanged, pending]);

  const podWatch = useMemo(
    () =>
      kind === "node"
        ? { nodePods: { name, uid } }
        : kind === "deployment"
          ? { deploymentPods: { name, uid } }
          : undefined,
    [kind, name, uid],
  );
  const followingPods = !!live && !!podWatch && !!podVersion;
  const nodeWatch = useKubernetesWatch(
    scope,
    podWatch,
    podVersion ? { [podNamespace]: podVersion } : undefined,
    followingPods,
    JSON.stringify([context, profile, connectionId, podNamespace, uid]),
    (_namespace, changes) => {
      // Selector matches still need the Deployment → ReplicaSet → Pod UID checks.
      if (kind === "deployment") setDeploymentPodsChanged(true);
      else setPods((previous) => mergeKubeChanges(previous, changes));
    },
    async (_, isCurrent) => {
      const page =
        kind === "deployment"
          ? await ipc.kubeDeploymentPods(scope, { name, uid })
          : await ipc.kubeNodePods({ ...scope, namespace: podNamespace }, { name, uid });
      if (!page.resourceVersion) throw Error("Pod 清单缺少资源版本，可手动刷新。");
      if (isCurrent()) {
        setPods(page);
        setError("");
        if (kind === "node" && page.limited) setPodVersion(undefined);
      }
      return page.resourceVersion;
    },
  );
  useEffect(() => {
    if (kind !== "deployment" || !followingPods || !deploymentPodsChanged || pending) return;
    setDeploymentPodsChanged(false);
    setRevision((value) => value + 1);
  }, [kind, followingPods, deploymentPodsChanged, pending]);

  const open = <Pod extends KubePodLink>(pod: Pod, activate: (pod: Pod) => void) => (
    <button
      type="button"
      onClick={() => activate(pod)}
      title={`${pod.namespace}/${pod.name}`}
      className="inline-flex max-w-full items-start gap-1 text-left text-accent hover:underline"
    >
      <span className="break-all">{pod.name}</span>
      <ArrowUpRight size={12} className="mt-0.5 shrink-0" aria-hidden="true" />
    </button>
  );
  const title =
    kind === "deployment"
      ? "关联 Pod"
      : kind === "service"
        ? "后端端点"
        : kind === "slice"
          ? "端点"
          : kind === "claim"
            ? "引用此 PVC 的 Pod"
            : "节点上的 Pod";

  return (
    <section aria-label={title} className="mt-5">
      <header className="mb-2 flex flex-wrap items-center justify-between gap-2 border-b border-edge pb-2">
        <div className="flex items-center gap-2">
          <h4 className="text-sm font-semibold">{title}</h4>
          {pods && <span className="font-mono tabular-nums text-weak">{pods.items.length}</span>}
        </div>
        <div className="flex flex-wrap items-center gap-2">
          {kind === "node" && (
            <div role="group" aria-label="节点 Pod 查询范围">
              <KubernetesNamespaceSelect
                namespace={podNamespace}
                selected={[]}
                options={[
                  { value: "", label: "全部命名空间" },
                  ...[...new Set([...namespaces, namespace, podNamespace].filter(Boolean))]
                    .sort()
                    .map((value) => ({ value, label: value })),
                ]}
                disabled={false}
                onChange={(value) => {
                  if (value === podNamespace) return;
                  setPods(undefined);
                  setPodVersion(undefined);
                  setCursor(undefined);
                  setError("");
                  setPodNamespace(value);
                }}
              />
            </div>
          )}
          <button
            type="button"
            className="toolbar-button"
            aria-label={`刷新${title}`}
            disabled={pending}
            onClick={() => {
              if (kind === "claim" || kind === "node") {
                setCursor(undefined);
                setPods(undefined);
                setPodVersion(undefined);
              }
              if (kind === "deployment") {
                setPodVersion(undefined);
                setDeploymentPodsChanged(false);
              }
              if (kind === "node") onRefreshNamespaces?.();
              if (kind === "service") {
                setEndpointVersion(undefined);
                setEndpointsChanged(false);
              }
              setRevision((value) => value + 1);
            }}
          >
            <RefreshCw size={14} aria-hidden="true" />
          </button>
        </div>
      </header>
      {kind === "node" && namespaceError && (
        <details className="mb-2 text-xs text-warn">
          <summary className="cursor-pointer">命名空间列表暂不可用，仍可查询已选范围</summary>
          <p className="mt-1 break-words">{namespaceError}</p>
        </details>
      )}
      {pending && (
        <p role="status" className="pb-2 text-weak">
          正在读取{title}…
        </p>
      )}
      {error && (
        <p role="alert" className="whitespace-pre-wrap break-words text-warn">
          {error}
        </p>
      )}
      {following && (
        <p
          role="status"
          title={watch.issues[0]?.[1].error}
          className={watch.issues.length ? "pb-2 text-warn" : "pb-2 text-weak"}
        >
          {watch.issues.length
            ? "端点实时更新暂不可用，可手动刷新。"
            : watch.connected
              ? "端点实时更新中"
              : "等待端点变化"}
        </p>
      )}
      {followingPods && (
        <p
          role="status"
          title={nodeWatch.issues[0]?.[1].error}
          className={nodeWatch.issues.length ? "pb-2 text-warn" : "pb-2 text-weak"}
        >
          {nodeWatch.issues.length
            ? "Pod 实时更新暂不可用，可手动刷新。"
            : nodeWatch.connected
              ? "Pod 实时更新中"
              : "等待 Pod 变化"}
        </p>
      )}
      {kind === "node" && pods?.limited && (
        <p className="mb-2 text-warn">
          已加载 {pods.items.length} 个 Pod，还有更多结果。{live && "加载全部后启用实时更新。"}
        </p>
      )}
      {kind !== "node" && (endpoints ?? pods)?.limited && (
        <p className="mb-2 text-warn">{kind === "claim" ? "还有 Pod 待核对。" : "仅显示首批结果。"}</p>
      )}
      {endpoints && !endpoints.items.length && (
        <p className="py-2 text-weak">
          {kind === "slice" ? "此 EndpointSlice 暂无端点。" : "这个 Service 没有上报 EndpointSlice 端点。"}
        </p>
      )}
      {!!endpoints?.items.length && (
        <div
          aria-label="端点状态统计"
          className="flex flex-wrap gap-x-3 gap-y-1 border-b border-edge pb-2 tabular-nums"
        >
          {Object.entries(endpointState).map(([state, { label, tone }]) => {
            const count = endpoints.items.filter((item) => item.state === state).length;
            return state === "ready" || count > 0 ? (
              <span key={state} className={tone}>
                {label} {count}
                {state === "ready" ? ` / ${endpoints.items.length}` : ""}
              </span>
            ) : null;
          })}
        </div>
      )}
      {pods && kind !== "node" && !pods.items.length && (kind !== "claim" || !pods.limited) && (
        <p className="py-2 text-weak">
          {kind === "deployment"
            ? "当前没有属于此 Deployment 的 Pod。"
            : kind === "claim"
              ? "当前没有 Pod 引用此 PVC。"
              : "当前范围没有调度到此节点的 Pod。"}
        </p>
      )}
      {endpoints && (
        <ul className="divide-y divide-edge">
          {endpoints.items.map((item, index) => {
            const topology = [
              item.node,
              item.zone,
              item.serving == null ? "" : item.serving ? "提供服务" : "停止提供服务",
            ]
              .filter(Boolean)
              .join(" · ");
            const slice = item.sliceUid
              ? { kind: "EndpointSlice", uid: item.sliceUid, name: item.slice, namespace }
              : undefined;
            return (
              <li key={`${item.slice}:${index}`} className="grid grid-cols-[minmax(0,1fr)_auto] gap-x-3 py-2">
                <div className="min-w-0">
                  {item.pod && kind !== "deployment" ? (
                    open(item.pod, onPod)
                  ) : (
                    <span className="break-all font-mono">{item.addresses.join(", ") || "—"}</span>
                  )}
                  <p className="mt-1 break-all font-mono text-weak">
                    {[item.pod && item.addresses.join(", "), item.ports].filter(Boolean).join(" · ")}
                  </p>
                </div>
                <div className="flex flex-wrap items-center justify-end gap-1">
                  <span className={endpointState[item.state].tone}>{endpointState[item.state].label}</span>
                  {item.pod && renderPodAction?.(item.pod)}
                </div>
                {topology && <p className="col-span-full mt-1 break-all text-weak">{topology}</p>}
                {kind !== "slice" && (
                  <p className="col-span-full mt-1 break-all text-weak">
                    {slice && onSlice ? (
                      <button type="button" className="kube-resource-link" onClick={() => onSlice(slice)}>
                        {item.slice}
                      </button>
                    ) : (
                      item.slice
                    )}
                  </p>
                )}
              </li>
            );
          })}
        </ul>
      )}
      {pods && kind === "node" && (
        <KubernetesNodePodTable
          key={podNamespace}
          scope={{ ...scope, namespace: podNamespace }}
          pods={pods.items}
          live={!!live}
          onPod={onPod}
          renderPodAction={renderPodAction}
        />
      )}
      {pods && kind !== "node" && (
        <ul className="divide-y divide-edge">
          {pods.items.map((item) => (
            <li key={item.uid} className="grid grid-cols-[minmax(0,1fr)_auto] items-start gap-3 py-2">
              <div>
                {open(item, onPod)}
                <p className="mt-0.5 break-all text-weak">
                  {item.namespace}
                  {kind === "claim" && ` · ${item.node || "未调度"}`}
                </p>
              </div>
              <div className="flex flex-wrap items-center justify-end gap-1">
                <span className={item.phase === "Running" ? "text-ok" : "text-warn"}>{podPhase(item)}</span>
                {renderPodAction?.(item)}
              </div>
            </li>
          ))}
        </ul>
      )}
      {(kind === "claim" || kind === "node") && pods?.cursor && (
        <button
          type="button"
          className="toolbar-button mt-2"
          disabled={pending}
          onClick={() => {
            setCursor(pods.cursor);
            setRevision((value) => value + 1);
          }}
        >
          {kind === "node" ? "加载更多 Pod" : "继续查找 Pod"}
        </button>
      )}
    </section>
  );
}
