import { useEffect, useState } from "react";
import { FilePlus, RefreshCw, Shield } from "lucide-react";
import { ipc } from "../../lib/ipc";
import type {
  KubeGatewayRouteKind,
  KubeResourceLink,
  KubeResourceRow,
  KubeRouteGrants,
  KubeScope,
} from "../../lib/kube";

function grantDraft(
  apiVersion: string,
  kind: KubeGatewayRouteKind,
  sourceNamespace: string,
  backend: KubeRouteGrants["backends"][number]["backend"],
) {
  const quote = JSON.stringify;
  const prefix = kind === "grpcRoutes" ? "allow-grpc-" : "allow-";
  const name = `${prefix}${backend.name.slice(0, 63)}-from-${sourceNamespace}`;
  return [
    `apiVersion: ${apiVersion}`,
    "kind: ReferenceGrant",
    "metadata:",
    `  name: ${quote(name)}`,
    `  namespace: ${quote(backend.namespace)}`,
    "spec:",
    "  from:",
    "    - group: gateway.networking.k8s.io",
    `      kind: ${kind === "grpcRoutes" ? "GRPCRoute" : "HTTPRoute"}`,
    `      namespace: ${quote(sourceNamespace)}`,
    "  to:",
    `    - group: ${quote(backend.group)}`,
    `      kind: ${quote(backend.kind)}`,
    `      name: ${quote(backend.name)}`,
  ].join("\n");
}

export function KubernetesRouteGrants({
  scope,
  kind,
  target,
  revision,
  disabled,
  onOpen,
  onDraft,
}: {
  scope: KubeScope;
  kind: KubeGatewayRouteKind;
  target: KubeResourceRow;
  revision: number;
  disabled: boolean;
  onOpen: (resource: KubeResourceLink) => void;
  onDraft: (namespace: string, yaml: string) => void;
}) {
  const { context, namespace, profile, connectionId } = scope;
  const { name, uid, resourceVersion } = target;
  const [reload, setReload] = useState(0);
  const key = JSON.stringify([
    context,
    namespace,
    profile,
    connectionId,
    kind,
    name,
    uid,
    resourceVersion,
    revision,
    reload,
  ]);
  const [result, setResult] = useState<{ key: string; data?: KubeRouteGrants; error?: string }>();
  const current = result?.key === key ? result : undefined;
  useEffect(() => {
    let cancelled = false;
    void ipc.kubeRouteGrants({ context, namespace, profile, connectionId }, kind, { name, uid }).then(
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
  }, [key, context, namespace, profile, connectionId, kind, name, uid]);

  return (
    <section aria-label="跨命名空间后端授权" className="mt-4 space-y-2 border-t border-edge pt-3">
      <header className="flex flex-wrap items-center justify-between gap-2">
        <h4 className="flex items-center gap-2 font-semibold">
          <Shield size={14} aria-hidden="true" />
          跨命名空间后端授权
        </h4>
        <button
          type="button"
          className="toolbar-button"
          onClick={() => setReload((value) => value + 1)}
          disabled={!current || disabled}
        >
          <RefreshCw size={13} aria-hidden="true" />
          刷新授权
        </button>
      </header>
      {!current && (
        <p role="status" className="text-weak">
          正在读取后端所在命名空间的授权…
        </p>
      )}
      {current?.error && (
        <p role="alert" className="break-words text-warn">
          {current.error}
        </p>
      )}
      {current?.data &&
        (current.data.backends.length ? (
          <ul className="divide-y divide-edge">
            {current.data.backends.map(({ backend, grants, complete, error, apiVersion }) => {
              const identity = `${backend.kind} · ${backend.namespace}/${backend.name}`;
              const state = grants.length ? "找到匹配授权" : complete ? "缺少匹配授权" : "无法核实授权";
              return (
                <li key={JSON.stringify(backend)} className="space-y-2 py-2">
                  <div className="flex flex-wrap items-baseline justify-between gap-x-3 gap-y-1">
                    <span className="min-w-0 break-all" title={backend.group || "core"}>
                      {identity}
                    </span>
                    <span className={grants.length ? "text-ok" : "text-warn"}>{state}</span>
                  </div>
                  {grants.length > 0 && (
                    <ul className="flex flex-wrap gap-x-3 gap-y-1">
                      {grants.map((grant) => (
                        <li key={grant.uid}>
                          <button
                            type="button"
                            className="kube-resource-link break-all text-left"
                            disabled={disabled}
                            onClick={() =>
                              onOpen({ ...grant, kind: "ReferenceGrant", namespace: backend.namespace })
                            }
                          >
                            {grant.name}
                          </button>
                        </li>
                      ))}
                    </ul>
                  )}
                  {!complete && <p className="break-words text-weak">{error || "授权列表未完整返回。"}</p>}
                  {complete && !grants.length && apiVersion && backend.name && (
                    <button
                      type="button"
                      className="toolbar-button"
                      disabled={disabled}
                      onClick={() =>
                        onDraft(backend.namespace, grantDraft(apiVersion, kind, namespace, backend))
                      }
                    >
                      <FilePlus size={13} aria-hidden="true" />
                      起草授权
                    </button>
                  )}
                </li>
              );
            })}
          </ul>
        ) : (
          <p className="text-weak">此路由的后端均在当前命名空间，或尚未配置后端。</p>
        ))}
      {current?.data?.limited && (
        <p className="text-warn">后端或目标命名空间超过检查上限。此处展示部分结果。</p>
      )}
    </section>
  );
}
