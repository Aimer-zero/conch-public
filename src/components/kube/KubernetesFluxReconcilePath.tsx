import { useEffect, useRef, useState } from "react";
import { ipc } from "../../lib/ipc";
import { tr, useI18nStore } from "../../lib/i18n";
import type { KubeFluxPathPreview, KubeFluxPathProgress, KubePodRef, KubeScope } from "../../lib/kube";

type Phase = "idle" | "previewing" | "review" | "running" | "stopped" | "done" | "failed";
const initialProgress: KubeFluxPathProgress = { ready: 0, submitted: 0, done: false };

export function KubernetesFluxReconcilePath({
  scope,
  kind,
  target,
  disabled,
  onComplete,
}: {
  scope: KubeScope;
  kind: "fluxKustomizations" | "fluxHelmReleases";
  target: KubePodRef;
  disabled: boolean;
  onComplete: () => void;
}) {
  const en = useI18nStore((s) => s.locale) === "en";
  const [phase, setPhase] = useState<Phase>("idle");
  const [preview, setPreview] = useState<KubeFluxPathPreview>();
  const [progress, setProgress] = useState(initialProgress);
  const [error, setError] = useState("");
  const sequence = useRef(0);
  const working = useRef(false);
  const disabledRef = useRef(disabled);
  disabledRef.current = disabled;

  useEffect(
    () => () => {
      sequence.current++;
      working.current = false;
    },
    [],
  );

  function stop() {
    sequence.current++;
    working.current = false;
    setPhase("stopped");
  }

  async function prepare() {
    if (working.current || disabled) return;
    const ticket = ++sequence.current;
    working.current = true;
    setError("");
    setPreview(undefined);
    setProgress(initialProgress);
    setPhase("previewing");
    try {
      const plan = await ipc.kubeFluxPathPrepare(scope, kind, target);
      if (ticket !== sequence.current) return;
      setPreview(plan);
      setPhase("review");
    } catch (reason) {
      if (ticket !== sequence.current) return;
      setError(String(reason));
      setPhase("failed");
    } finally {
      if (ticket === sequence.current) working.current = false;
    }
  }

  async function confirm() {
    if (!preview || phase !== "review" || working.current || disabled) return;
    const ticket = ++sequence.current;
    working.current = true;
    setPhase("running");
    try {
      while (ticket === sequence.current) {
        if (disabledRef.current) {
          stop();
          return;
        }
        const next = await ipc.kubeFluxPathAdvance(preview.id);
        if (ticket !== sequence.current) return;
        setProgress(next);
        if (next.done) {
          setPhase("done");
          onComplete();
          return;
        }
        await new Promise((resolve) => window.setTimeout(resolve, 1500));
      }
    } catch (reason) {
      if (ticket !== sequence.current) return;
      setError(String(reason));
      setPhase("failed");
    } finally {
      if (ticket === sequence.current) working.current = false;
    }
  }

  const title = tr(en, "kube.flux.reconcileWithSource");
  return (
    <section aria-label={title} className="space-y-2">
      {!preview && phase !== "running" && (
        <button
          type="button"
          className="toolbar-button"
          disabled={disabled || phase === "previewing"}
          onClick={() => void prepare()}
        >
          {phase === "previewing" ? tr(en, "kube.flux.checkingSources") : title}
        </button>
      )}
      {preview && (
        <div className="space-y-2 rounded border border-edge px-3 py-2">
          <h5 className="font-semibold">{title}</h5>
          <ol className="divide-y divide-edge" aria-live="polite">
            {preview.steps.map((item, index) => (
              <li key={item.uid} className="py-1">
                <div className="flex flex-wrap justify-between gap-2">
                  <span className="break-all">
                    {item.kind} · {item.namespace}/{item.name}
                  </span>
                  <span className="text-weak">
                    {item.passive
                      ? tr(en, "kube.flux.connectionSettings")
                      : index < progress.ready
                        ? tr(en, "kube.flux.confirmed")
                        : index < progress.submitted
                          ? tr(en, "kube.flux.awaiting")
                          : tr(en, "kube.flux.queued")}
                  </span>
                </div>
                {phase === "review" &&
                  item.notices.map((notice) => (
                    <p key={notice} className="break-words text-weak">
                      {notice}
                    </p>
                  ))}
              </li>
            ))}
          </ol>
          {phase === "review" && (
            <button
              className="toolbar-button"
              type="button"
              disabled={disabled}
              onClick={() => void confirm()}
            >
              {tr(en, "kube.flux.confirmSequence")}
            </button>
          )}
          {phase === "running" && (
            <button className="toolbar-button" type="button" onClick={stop}>
              {tr(en, "kube.flux.stopRemaining")}
            </button>
          )}
          {phase === "stopped" && <p role="status">{tr(en, "kube.flux.stopped")}</p>}
          {phase === "done" && <p role="status">{tr(en, "kube.flux.confirmedAll")}</p>}
          {phase !== "running" && (
            <button
              type="button"
              className="kube-resource-link ml-2"
              onClick={() => {
                setPreview(undefined);
                setError("");
                setPhase("idle");
              }}
            >
              {tr(en, "kube.flux.closeSequence")}
            </button>
          )}
        </div>
      )}
      {error && (
        <p role="alert" className="break-words text-warn">
          {error}
        </p>
      )}
    </section>
  );
}
