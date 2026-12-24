import { useEffect, useState } from "react";
import { RefreshCw } from "lucide-react";
import { ipc } from "../../lib/ipc";
import { tr, useI18nStore } from "../../lib/i18n";
import type { KubeResourceLink, KubeResourceRow, KubeScope } from "../../lib/kube";

export function KubernetesExternalSecretImpact({
  scope,
  row,
  onOpen,
}: {
  scope: KubeScope;
  row: KubeResourceRow;
  onOpen: (link: KubeResourceLink) => void;
}) {
  const en = useI18nStore((s) => s.locale) === "en";
  const { context, profile, connectionId, namespace } = scope;
  const { name, uid, resourceVersion } = row;
  const [reload, refresh] = useState(0);
  const key = JSON.stringify([context, profile, connectionId, namespace, name, uid, resourceVersion, reload]);
  type Impact = Awaited<ReturnType<typeof ipc.kubeExternalSecretImpact>>;
  const [answer, setAnswer] = useState<{ key: string; result?: Impact; error?: string }>();
  useEffect(() => {
    let active = true;
    void ipc.kubeExternalSecretImpact({ context, profile, connectionId, namespace }, { name, uid }).then(
      (result) => {
        if (active) setAnswer({ key, result });
      },
      (e) => {
        if (active) setAnswer({ key, error: String(e) });
      },
    );
    return () => {
      active = false;
    };
  }, [context, profile, connectionId, namespace, name, uid, key]);
  const current = answer?.key === key ? answer : undefined;
  const data = current?.result;
  const title = tr(en, "kube.externalSecrets.syncConsumers");
  return (
    <section aria-label={title} className="mt-4 space-y-2 border-t border-edge pt-3">
      <header className="flex items-center justify-between gap-2">
        <h4 className="font-semibold">{title}</h4>
        <button
          className="toolbar-button"
          type="button"
          disabled={!current}
          onClick={() => refresh((v) => v + 1)}
        >
          <RefreshCw size={13} />
          {tr(en, "kube.externalSecrets.refresh")}
        </button>
      </header>
      {!current && (
        <p role="status" className="text-weak">
          {tr(en, "kube.externalSecrets.reading")}
        </p>
      )}
      {current?.error && (
        <p role="alert" className="break-words text-warn">
          {current.error}
        </p>
      )}
      {data && (
        <>
          {data.stores.map((store) => (
            <p key={store.kind + "/" + store.name} className={store.ready === false ? "text-warn" : ""}>
              {store.kind}/{store.name} ·{" "}
              {store.ready === null
                ? tr(en, "kube.externalSecrets.unknown")
                : store.ready
                  ? tr(en, "kube.externalSecrets.ready")
                  : tr(en, "kube.externalSecrets.notReady")}{" "}
              {store.detail}
            </p>
          ))}
          <p className={data.exists === false ? "text-warn" : ""}>
            Secret/{data.target} ·{" "}
            {data.exists === true
              ? tr(en, "kube.externalSecrets.present")
              : data.exists === false
                ? tr(en, "kube.externalSecrets.missing")
                : tr(en, "kube.externalSecrets.unknown")}
          </p>
          {data.targetError && <p className="break-words text-warn">{data.targetError}</p>}
          <h5 className="font-medium">{tr(en, "kube.externalSecrets.consumerPods")}</h5>
          {data.podsError ? (
            <p className="break-words text-warn">{data.podsError}</p>
          ) : (
            <>
              {data.pods.map((p) => (
                <button
                  type="button"
                  key={p.uid}
                  className="kube-resource-link block text-left"
                  onClick={() => onOpen({ ...p, kind: "Pod", namespace })}
                >
                  {p.name}
                </button>
              ))}
              {!data.pods.length && <p className="text-weak">{tr(en, "kube.externalSecrets.noPods")}</p>}
              {data.limited && <p className="text-warn">{tr(en, "kube.externalSecrets.partialPods")}</p>}
            </>
          )}
        </>
      )}
    </section>
  );
}
