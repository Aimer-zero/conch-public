import { useEffect, useState } from "react";
import { RefreshCw, Route } from "lucide-react";
import { ipc } from "../../lib/ipc";
import type { KubeGatewayRoutes, KubeResourceLink, KubeResourceRow, KubeScope } from "../../lib/kube";

export function KubernetesGatewayRoutes({
  scope,
  target,
  disabled,
  onOpen,
}: {
  scope: KubeScope;
  target: KubeResourceRow;
  disabled: boolean;
  onOpen: (link: KubeResourceLink) => void;
}) {
  const { context, namespace, profile, connectionId } = scope;
  const { name, uid, resourceVersion } = target;
  const [reload, setReload] = useState(0);
  const key = JSON.stringify([context, namespace, profile, connectionId, name, uid, resourceVersion, reload]);
  const [result, setResult] = useState<{ key: string; data?: KubeGatewayRoutes[]; error?: string }>();
  const current = result?.key === key ? result : undefined;

  useEffect(() => {
    let cancelled = false;
    void ipc.kubeGatewayRoutes({ context, namespace, profile, connectionId }, { name, uid }).then(
      (data) => {
        if (!cancelled) setResult({ key, data });
      },
      (error) => {
        if (!cancelled) setResult({ key, error: String(error) });
      },
    );
    return () => {
      cancelled = true;
    };
  }, [key, context, namespace, profile, connectionId, name, uid]);

  return (
    <section aria-label="Gateway 路由" className="mt-4 space-y-3 border-t border-edge pt-3">
      <header className="flex flex-wrap items-center justify-between gap-2">
        <h4 className="flex items-center gap-2 font-semibold">
          <Route size={14} aria-hidden="true" />
          Gateway 路由
        </h4>
        <button
          type="button"
          className="toolbar-button"
          onClick={() => setReload((value) => value + 1)}
          disabled={!current || disabled}
        >
          <RefreshCw size={13} aria-hidden="true" />
          刷新路由
        </button>
      </header>
      {!current && (
        <p role="status" className="text-weak">
          正在读取引用此 Gateway 的路由…
        </p>
      )}
      {current?.error && (
        <p role="alert" className="break-words text-warn">
          {current.error}
        </p>
      )}
      {current?.data?.map(({ kind, items, limited, error }) => (
        <div key={kind} className="space-y-1">
          <h5 className="font-semibold">{kind}</h5>
          {error ? (
            <p className="break-words text-warn">无法读取此类型的路由。{error}</p>
          ) : (
            <>
              {items.length > 0 && (
                <ul className="divide-y divide-edge">
                  {items.map((item) => (
                    <li key={JSON.stringify([item.uid, item.section, item.port])} className="space-y-1 py-2">
                      <div className="flex flex-wrap items-baseline justify-between gap-x-3 gap-y-1">
                        <button
                          type="button"
                          className="kube-resource-link min-w-0 break-all text-left"
                          disabled={disabled}
                          onClick={() =>
                            onOpen({ kind, name: item.name, namespace: item.namespace, uid: item.uid })
                          }
                        >
                          {item.namespace}/{item.name}
                        </button>
                        <span className="text-weak">
                          {[item.section, item.port].filter(Boolean).join(" · ") || "由 Gateway 选择监听器"}
                        </span>
                      </div>
                      {item.statuses.length ? (
                        item.statuses.map((status) => (
                          <div key={status.controller} className="space-y-1">
                            <div className="flex flex-wrap items-baseline gap-x-3 gap-y-1">
                              <span
                                className={
                                  status.accepted === "True"
                                    ? "text-ok"
                                    : status.accepted === "False"
                                      ? "text-warn"
                                      : "text-weak"
                                }
                              >
                                {status.accepted === "True"
                                  ? "已接入"
                                  : status.accepted === "False"
                                    ? "接入被拒绝"
                                    : "尚未确认接入"}
                              </span>
                              {status.resolvedRefs === "False" && (
                                <span className="text-warn">引用解析失败</span>
                              )}
                              <span className="break-all text-weak">{status.controller}</span>
                            </div>
                            {status.reason && (
                              <p className="break-words text-warn">
                                {status.reason}
                                {status.message && ` · ${status.message}`}
                              </p>
                            )}
                          </div>
                        ))
                      ) : (
                        <p className="text-weak">等待当前版本的控制器状态</p>
                      )}
                    </li>
                  ))}
                </ul>
              )}
              {limited ? (
                <p className="text-warn">路由列表达到读取上限，结果可能不完整。</p>
              ) : (
                !items.length && <p className="text-weak">没有引用此 Gateway 的路由。</p>
              )}
            </>
          )}
        </div>
      ))}
    </section>
  );
}
