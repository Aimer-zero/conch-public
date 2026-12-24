import { useEffect, useState } from "react";
import { RefreshCw } from "lucide-react";
import { KubernetesFluxReconcilePath } from "./KubernetesFluxReconcilePath";
import { ipc } from "../../lib/ipc";
import {
  recentKubeEvents,
  type KubeFluxDiagnostics,
  type KubePage,
  type KubeResourceKind,
  type KubeResourceLink,
  type KubeResourceRow,
  type KubeScope,
} from "../../lib/kube";

export function KubernetesFluxDiagnostics({
  scope,
  kind,
  row,
  onOpen,
  onEvents,
  busy,
}: {
  scope: KubeScope;
  kind: KubeResourceKind;
  row: KubeResourceRow;
  busy: boolean;
  onOpen: (resource: KubeResourceLink) => void;
  onEvents: () => void;
}) {
  const { context, namespace, profile, connectionId } = scope;
  const { name, uid, resourceVersion } = row;
  const [diagnostics, setDiagnostics] = useState<KubeFluxDiagnostics>();
  const [events, setEvents] = useState<KubePage<KubeResourceRow>>();
  const [errors, setErrors] = useState<{ diagnostics?: string; events?: string }>({});
  const [refresh, setRefresh] = useState(0);
  useEffect(() => {
    let active = true;
    setErrors({});
    void ipc.kubeFluxDiagnostics(scope, kind, { name, uid }).then(
      (data) => {
        if (active) setDiagnostics(data);
      },
      (error) => {
        if (active) {
          setDiagnostics(undefined);
          setErrors((previous) => ({ ...previous, diagnostics: String(error) }));
        }
      },
    );
    void ipc.kubeResources(scope, "events", undefined, uid).then(
      (data) => {
        if (active) setEvents(data);
      },
      (error) => {
        if (active) {
          setEvents(undefined);
          setErrors((previous) => ({ ...previous, events: String(error) }));
        }
      },
    );
    return () => {
      active = false;
    };
  }, [context, namespace, profile, connectionId, kind, name, uid, resourceVersion, refresh]);
  const latestEvents = recentKubeEvents(events?.items ?? []).slice(0, 5);
  const configuration = kind === "fluxAlerts" || kind === "fluxProviders";
  return (
    <section
      aria-label={configuration ? "Flux 通知配置" : "Flux 调和诊断"}
      className="mb-4 space-y-3 border-b border-edge pb-4"
    >
      <div className="flex items-center justify-between gap-2">
        <h4 className="text-sm font-semibold">{configuration ? "通知配置" : "调和诊断"}</h4>
        <button
          type="button"
          className="toolbar-button"
          aria-label="刷新 Flux 诊断"
          title="刷新 Flux 诊断"
          onClick={() => setRefresh((value) => value + 1)}
        >
          <RefreshCw size={14} aria-hidden="true" />
        </button>
      </div>
      {(kind === "fluxKustomizations" || kind === "fluxHelmReleases") && (
        <KubernetesFluxReconcilePath
          key={JSON.stringify([context, namespace, profile, connectionId, kind, uid])}
          scope={scope}
          kind={kind}
          target={{ name, uid }}
          disabled={busy}
          onComplete={() => setRefresh((value) => value + 1)}
        />
      )}
      {errors.diagnostics ? (
        <p role="status" className="break-words text-warn">
          {errors.diagnostics}
        </p>
      ) : !diagnostics ? (
        <p role="status" className="text-weak">
          {configuration ? "正在读取通知配置…" : "正在读取控制器条件…"}
        </p>
      ) : (
        <>
          {diagnostics.conditions.length ? (
            <ul aria-label="控制器条件" className="divide-y divide-edge border-y border-edge">
              {diagnostics.conditions.map((condition) => (
                <li key={condition.kind} className="space-y-1 py-2">
                  <div className="flex flex-wrap items-baseline gap-x-2">
                    <span className="font-semibold">{condition.kind}</span>
                    <span
                      className={
                        (condition.status === "False" && condition.kind === "Ready") ||
                        (condition.status === "True" && ["Stalled", "Drifted"].includes(condition.kind))
                          ? "text-warn"
                          : "text-weak"
                      }
                    >
                      {condition.status}
                    </span>
                    <span className="break-words text-weak">{condition.reason}</span>
                    {condition.previousGeneration && <span className="text-weak">来自早一版配置</span>}
                    {condition.time && (
                      <time className="ml-auto text-weak" dateTime={condition.time}>
                        {new Date(condition.time).toLocaleString()}
                      </time>
                    )}
                  </div>
                  {condition.message && (
                    <p className="whitespace-pre-wrap break-words">{condition.message}</p>
                  )}
                </li>
              ))}
            </ul>
          ) : (
            !configuration && <p className="text-weak">控制器尚未报告条件。</p>
          )}
          {!!diagnostics.references.length && (
            <div>
              <h5 className="mb-1 font-semibold">关联资源</h5>
              <ul className="divide-y divide-edge">
                {diagnostics.references.map((ref, index) => (
                  <li key={`${ref.kind}/${ref.namespace}/${ref.name}/${index}`} className="grid gap-1 py-2">
                    <div className="flex flex-wrap items-baseline gap-x-2">
                      <span className="text-weak">
                        {ref.role} · {ref.kind}
                      </span>
                      {ref.uid ? (
                        <button
                          type="button"
                          className="kube-resource-link min-w-0 break-all text-left"
                          disabled={busy}
                          onClick={() => onOpen(ref)}
                        >
                          {ref.namespace}/{ref.name}
                        </button>
                      ) : (
                        <span className="break-all">
                          {ref.namespace}/{ref.name}
                        </span>
                      )}
                      {ref.ready && (
                        <span className={ref.ready === "False" ? "text-warn" : "text-weak"}>
                          {ref.ready === "True"
                            ? "就绪"
                            : ref.ready === "False"
                              ? "未就绪"
                              : ref.ready === "Suspended"
                                ? "已暂停"
                                : "状态未定"}
                        </span>
                      )}
                    </div>
                    {(ref.error || ref.rule || ref.message) && (
                      <p className={`break-words ${ref.error ? "text-warn" : "text-weak"}`}>
                        {ref.error || ref.rule || ref.message}
                      </p>
                    )}
                  </li>
                ))}
              </ul>
              {diagnostics.referencesLimited && <p className="text-weak">显示前 12 项关联资源。</p>}
            </div>
          )}
        </>
      )}
      <div>
        <div className="mb-1 flex items-center justify-between gap-2">
          <h5 className="font-semibold">近期控制器事件</h5>
          <button type="button" className="toolbar-button" onClick={onEvents} disabled={busy}>
            查看全部关联事件
          </button>
        </div>
        {errors.events ? (
          <p role="status" className="break-words text-warn">
            {errors.events}
          </p>
        ) : latestEvents.length ? (
          <ul className="divide-y divide-edge">
            {latestEvents.map((event) => (
              <li key={event.uid} className="space-y-1 py-2">
                <div className="flex flex-wrap items-baseline gap-x-2">
                  <span className={event.attention ? "text-warn" : "font-medium"}>{event.columns[1]}</span>
                  {event.columns[2] && (
                    <time className="ml-auto text-weak" dateTime={event.columns[2]}>
                      {new Date(event.columns[2]).toLocaleString()}
                    </time>
                  )}
                </div>
                <p className="break-words text-weak">
                  {event.details.find(([label]) => label === "消息")?.[1]}
                </p>
              </li>
            ))}
          </ul>
        ) : (
          <p className="text-weak">{events ? "未找到仍在集群中保留的关联事件。" : "正在读取事件…"}</p>
        )}
      </div>
    </section>
  );
}
