import { useEffect, useState } from "react";
import { ChevronRight, Globe, RefreshCw, Route } from "lucide-react";
import { useI18n } from "../../lib/i18n";
import { openInfraTarget } from "../../lib/infraContextLink";
import { ipc } from "../../lib/ipc";
import type { KubeResourceLink, KubeResourceRow, KubeScope, KubeServiceGatewayRefs } from "../../lib/kube";

export function KubernetesServiceGatewayRefs({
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
  const { t } = useI18n();
  const { context, namespace, profile, connectionId } = scope;
  const { name, uid, resourceVersion } = target;
  const [open, setOpen] = useState(false);
  const [reload, setReload] = useState(0);
  const key = JSON.stringify([context, namespace, profile, connectionId, name, uid, resourceVersion, reload]);
  const [result, setResult] = useState<{ key: string; data?: KubeServiceGatewayRefs[]; error?: string }>();
  const current = result?.key === key ? result : undefined;

  useEffect(() => {
    if (!open) return;
    let cancelled = false;
    void ipc.kubeServiceGatewayRefs({ context, namespace, profile, connectionId }, { name, uid }).then(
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
  }, [key, context, namespace, profile, connectionId, name, uid, open]);

  return (
    <details
      aria-label="关联路由与后端 TLS"
      className="group mt-4 border-t border-edge pt-3"
      onToggle={(event) => setOpen(event.currentTarget.open)}
    >
      <summary className="flex cursor-pointer list-none items-center gap-2 font-semibold [&::-webkit-details-marker]:hidden">
        <ChevronRight size={14} aria-hidden="true" className="group-open:rotate-90" />
        <Route size={14} aria-hidden="true" />
        关联路由与后端 TLS
      </summary>
      <div className="mt-3 space-y-3">
        <div className="flex items-center justify-end gap-1.5">
          <button
            type="button"
            className="toolbar-button"
            disabled={disabled}
            onClick={() => {
              const portMatch = target.columns.join(" ").match(/\b(\d{2,5})(?:\/TCP|\/UDP|:)?/i);
              const port = portMatch ? Number(portMatch[1]) : 80;
              openInfraTarget({
                destination: "infra",
                tab: "http",
                url: `http://${name}.${namespace || "default"}.svc:${port}/`,
                channel: "kube",
                kubeContext: context,
                kubeNamespace: namespace || "default",
                kubeService: name,
                kubePort: port,
              });
            }}
          >
            <Globe size={13} aria-hidden="true" />
            {t("infraLink.openInHttp")}
          </button>
          <button
            type="button"
            className="toolbar-button"
            disabled={!current || disabled}
            onClick={() => setReload((value) => value + 1)}
          >
            <RefreshCw size={13} aria-hidden="true" />
            刷新关联资源
          </button>
        </div>
        {!current && (
          <p role="status" className="text-weak">
            正在查询引用此 Service 的资源…
          </p>
        )}
        {current?.error && (
          <p role="alert" className="break-words text-warn">
            {current.error}
          </p>
        )}
        {current?.data?.map(({ kind, items, limited, error }) => (
          <section key={kind} aria-label={kind} className="space-y-1">
            <h5 className="font-semibold">{kind}</h5>
            {error ? (
              <p className="break-words text-warn">无法读取此类型的资源。{error}</p>
            ) : (
              <>
                {items.length > 0 && (
                  <ul className="divide-y divide-edge">
                    {items.map((item) => (
                      <li
                        key={item.uid}
                        className="flex flex-wrap items-baseline justify-between gap-x-3 gap-y-1 py-2"
                      >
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
                        <span className="min-w-0 break-words text-weak">{item.description.join(" · ")}</span>
                      </li>
                    ))}
                  </ul>
                )}
                {limited ? (
                  <p className="text-warn">已达到读取上限，结果可能不完整。</p>
                ) : (
                  !items.length && <p className="text-weak">未找到引用此 Service 的资源。</p>
                )}
              </>
            )}
          </section>
        ))}
      </div>
    </details>
  );
}
