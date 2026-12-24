import { tr } from "../../lib/i18n";
import { useEffect, useState } from "react";
import { ipc } from "../../lib/ipc";
import {
  kubeNamespacePages,
  type KubePage,
  type KubeResourceLink,
  type KubeScalingObservation,
  type KubeScope,
} from "../../lib/kube";

type Read = { page: KubePage<KubeScalingObservation> } | { error: string };
const unknown = (read: Read | undefined) =>
  !read || "error" in read || !!(read.page.limited || read.page.partial?.length);
const entries = (read: Read | undefined) => (read && "page" in read ? read.page.items : []);

export function KubernetesScalingHealth({
  scope,
  selection,
  refresh,
  en,
  degraded,
  constrained,
  incomplete,
  onOpen,
}: {
  scope: KubeScope;
  selection: string;
  refresh: number;
  en: boolean;
  degraded: boolean;
  constrained: boolean;
  incomplete: boolean;
  onOpen: (link: KubeResourceLink) => void;
}) {
  const [pods, setPods] = useState<Read>();
  const [operators, setOperators] = useState<Read>();
  const { context, namespace, connectionId, profile } = scope;
  useEffect(() => {
    let active = true;
    setPods(undefined);
    setOperators(undefined);
    const target = { context, namespace, connectionId, profile };
    function update(promise: Promise<KubePage<KubeScalingObservation>>, save: (value: Read) => void) {
      void promise.then(
        (page) => {
          if (active) save({ page });
        },
        (error) => {
          if (active) save({ error: String(error) });
        },
      );
    }
    update(ipc.kubeScalingObservations({ ...target, namespace: "" }, "controllers"), setOperators);
    update(
      kubeNamespacePages(
        target,
        JSON.parse(selection),
        (s, cursor) => ipc.kubeScalingObservations(s, "pendingPods", cursor),
        undefined,
        { active: () => active, parallel: 1 },
      ),
      setPods,
    );
    return () => {
      active = false;
    };
  }, [context, namespace, connectionId, profile, refresh, selection]);
  const waiting = entries(pods);
  const blocked = waiting.filter((p) => p.state === "unschedulable");
  const controllers = entries(operators);
  const partial =
    incomplete || unknown(pods) || unknown(operators) || controllers.some((c) => c.state === "unknown");
  const health =
    degraded || controllers.some((c) => c.state === "degraded" || c.state === "stopped")
      ? tr(en, "kube.scaling.degraded")
      : constrained || blocked.length > 0
        ? tr(en, "kube.scaling.constrained")
        : partial
          ? tr(en, "kube.scaling.incomplete")
          : tr(en, "kube.scaling.healthy");
  const stateNames = en
    ? {
        ready: "Available",
        stopped: "Scaled to zero",
        unknown: "Waiting for status",
        degraded: "Insufficient available replicas",
      }
    : { ready: "可用", stopped: "副本数为零", unknown: "等待读取最新状态", degraded: "可用副本不足" };
  return (
    <section aria-label={tr(en, "kube.scaling.status")} className="rounded border border-edge px-3 py-2">
      <div className="flex flex-wrap items-baseline gap-x-4 gap-y-1">
        <strong>
          {tr(en, "kube.scaling.status")} · {health}
        </strong>
        {pods && "page" in pods && (
          <span>
            {tr(en, "kube.scaling.pendingPods")} {waiting.length}
            {pods.page.limited || pods.page.partial?.length ? "+" : ""} ·{" "}
            {tr(en, "kube.scaling.unschedulable")} {blocked.length}
          </span>
        )}
      </div>
      <div className="mt-2 grid gap-x-4 gap-y-1 sm:grid-cols-2">
        {operators &&
          "page" in operators &&
          ["KEDA", "Karpenter"].map((name) => {
            const found = controllers.filter((c) => c.controller === name);
            return (
              <div key={name}>
                <span className="mr-2 font-medium">{name}</span>
                {found.length ? (
                  found.map((c) => (
                    <button
                      key={c.uid}
                      type="button"
                      className="kube-resource-link mr-2"
                      onClick={() =>
                        onOpen({ kind: "Deployment", name: c.name, namespace: c.namespace, uid: c.uid })
                      }
                    >
                      {c.namespace}/{c.name} · {stateNames[c.state as keyof typeof stateNames] ?? c.state} (
                      {c.message})
                    </button>
                  ))
                ) : (
                  <span className="text-weak">{tr(en, "kube.scaling.noController")}</span>
                )}
              </div>
            );
          })}
      </div>
      {[pods, operators].map((read, i) => {
        const warning =
          read &&
          ("error" in read
            ? read.error
            : read.page.partial?.join(" · ") || (read.page.limited ? tr(en, "kube.scaling.partial") : ""));
        return warning ? (
          <p key={i} className="mt-1 break-words text-warn">
            {i === 0 ? "Pods" : "KEDA / Karpenter"} · {warning}
          </p>
        ) : null;
      })}
      {blocked.length > 0 && (
        <ul className="mt-2 divide-y divide-edge">
          {blocked.slice(0, 8).map((p) => (
            <li key={p.uid} className="py-1">
              <button
                type="button"
                className="kube-resource-link mr-2"
                onClick={() => onOpen({ kind: "Pod", name: p.name, namespace: p.namespace, uid: p.uid })}
              >
                {p.namespace}/{p.name}
              </button>
              <span className="break-words text-warn">{p.message}</span>
            </li>
          ))}
        </ul>
      )}
    </section>
  );
}
