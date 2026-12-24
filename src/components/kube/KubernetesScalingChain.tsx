import { useEffect, useState } from "react";
import { RefreshCw } from "lucide-react";
import { tr, useI18nStore } from "../../lib/i18n";
import { ipc } from "../../lib/ipc";
import type { KubeResourceRow, KubeScalingStage, KubeScope } from "../../lib/kube";

export function KubernetesScalingChain({ scope, target }: { scope: KubeScope; target: KubeResourceRow }) {
  const en = useI18nStore((s) => s.locale) === "en";
  const { context, namespace, profile, connectionId } = scope;
  const { name, uid, resourceVersion } = target;
  const [reload, setReload] = useState(0);
  const key = JSON.stringify([context, namespace, profile, connectionId, name, uid, resourceVersion, reload]);
  const [result, setResult] = useState<{ key: string; stages?: KubeScalingStage[]; error?: string }>();
  const current = result?.key === key ? result : undefined;
  useEffect(() => {
    let active = true;
    void ipc.kubeHpaScalingChain({ context, namespace, profile, connectionId }, { name, uid }).then(
      (stages) => {
        if (active) setResult({ key, stages });
      },
      (error) => {
        if (active) setResult({ key, error: String(error) });
      },
    );
    return () => {
      active = false;
    };
  }, [context, namespace, profile, connectionId, name, uid, key]);

  const title = tr(en, "kube.scaling.chain");
  return (
    <section aria-label={title} className="mt-4 space-y-2 border-t border-edge pt-3">
      <header className="flex items-center justify-between gap-2">
        <h4 className="font-semibold">{title}</h4>
        <button
          type="button"
          className="toolbar-button"
          disabled={!current}
          onClick={() => setReload((n) => n + 1)}
        >
          <RefreshCw size={13} aria-hidden="true" />
          {tr(en, "common.refresh")}
        </button>
      </header>
      {!current && (
        <p role="status" className="text-weak">
          {tr(en, "kube.scaling.reading")}
        </p>
      )}
      {current?.error && (
        <p role="alert" className="break-words text-warn">
          {current.error}
        </p>
      )}
      {current?.stages && (
        <ol className="divide-y divide-edge">
          {current.stages.map((item) => (
            <li key={JSON.stringify([item.stage, item.resource])} className="space-y-1 py-2">
              <div className="flex flex-wrap items-baseline justify-between gap-2">
                <span className="break-all font-medium">
                  {item.stage} · {item.resource}
                </span>
                {item.state === "blocked" && (
                  <strong className="text-warn">{tr(en, "kube.scaling.blocked")}</strong>
                )}
                {item.state === "unknown" && (
                  <span className="text-weak">{tr(en, "kube.scaling.incompleteEvidence")}</span>
                )}
              </div>
              {item.evidence.map((line, index) => (
                <p key={index} className="break-words text-weak">
                  {line}
                </p>
              ))}
            </li>
          ))}
        </ol>
      )}
    </section>
  );
}
