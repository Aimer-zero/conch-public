import { tr } from "../../lib/i18n";
import { useState } from "react";
import { Select } from "../Select";
import type {
  KubeBatchEntry,
  KubeDeploymentPreview,
  KubeObjectResult,
  KubePodLink,
  KubeScope,
} from "../../lib/kube";

type Preview = { id: number | null; items: KubeBatchEntry<KubeDeploymentPreview>[] };
export type ControllerBatchRow<T, A> = {
  target: T;
  kindLabel: string;
  status: string;
  paused: boolean;
  failed: boolean;
  actions?: A[];
};

export function KubernetesControllerBatch<T extends KubePodLink & { version: string }, A extends string>({
  controller,
  title,
  scope,
  candidates,
  actions,
  en,
  disabled,
  prepare,
  commit,
  onRefresh,
}: {
  controller: string;
  title: string;
  scope: KubeScope;
  candidates: ControllerBatchRow<T, A>[];
  actions: [{ value: A; label: string }, ...{ value: A; label: string }[]];
  en: boolean;
  disabled: boolean;
  prepare: (scope: KubeScope, targets: T[], action: A) => Promise<Preview>;
  commit: (id: number) => Promise<KubeBatchEntry<KubeObjectResult>[]>;
  onRefresh: () => void;
}) {
  const [open, setOpen] = useState(false);
  const [selected, setSelected] = useState<string[]>([]);
  const [action, setAction] = useState<A>(actions[0].value);
  const [preview, setPreview] = useState<Preview>();
  const [result, setResult] = useState<KubeBatchEntry<KubeObjectResult>[]>();
  const [error, setError] = useState("");
  const [pending, setPending] = useState(false);
  const targets = candidates
    .filter(
      (row) =>
        selected.includes(row.target.uid) &&
        row.target.version &&
        (!row.actions || row.actions.includes(action)),
    )
    .map((row) => row.target);
  const ready = preview?.items.filter((item) => "Ok" in item.result).length ?? 0;
  async function send() {
    if (disabled || pending || result) return;
    setPending(true);
    setError("");
    try {
      if (preview?.id) setResult(await commit(preview.id));
      else setPreview(await prepare(scope, targets, action));
    } catch (reason) {
      setError(String(reason));
      setPreview(undefined);
    } finally {
      setPending(false);
    }
  }
  function reset() {
    setOpen(false);
    setAction(actions[0].value);
    setSelected([]);
    setPreview(undefined);
    setResult(undefined);
    setError("");
    if (result) onRefresh();
  }
  if (!open)
    return (
      <button
        type="button"
        className="toolbar-button"
        disabled={disabled || !candidates.length}
        onClick={() => setOpen(true)}
      >
        {title}
      </button>
    );
  return (
    <section aria-label={title} className="rounded border border-edge px-3 py-2">
      <div className="flex flex-wrap items-center gap-3">
        <strong>
          {controller} · {tr(en, "kube.batch.title")}
        </strong>
        {!preview && !result && (
          <div className="flex items-center gap-2">
            <span className="text-weak">{tr(en, "kube.batch.action")}</span>
            <Select
              aria-label={tr(en, "kube.batch.action")}
              className="min-w-36"
              value={action}
              disabled={pending || disabled}
              options={actions.map((item) => ({ value: item.value, label: item.label }))}
              onValueChange={(value) => {
                const next = actions.find((item) => item.value === value);
                if (!next) return;
                setAction(next.value);
                setSelected([]);
                setError("");
              }}
            />
          </div>
        )}
        <button type="button" className="toolbar-button ml-auto" disabled={pending} onClick={reset}>
          {result ? tr(en, "kube.batch.done") : tr(en, "kube.batch.close")}
        </button>
      </div>
      {!preview && !result && (
        <>
          <div className="my-2 flex items-center gap-3">
            <span>{selected.length} / 20</span>
            <button
              className="kube-resource-link"
              type="button"
              disabled={pending || disabled}
              onClick={() =>
                setSelected(
                  candidates
                    .filter(
                      (row) =>
                        row.target.version &&
                        (!row.actions || row.actions.includes(action)) &&
                        (action === "resume" ? row.paused : row.failed),
                    )
                    .slice(0, 20)
                    .map((row) => row.target.uid),
                )
              }
            >
              {action === "resume" ? tr(en, "kube.batch.selectPaused") : tr(en, "kube.batch.selectFailed")}
            </button>
          </div>
          <ul className="max-h-48 overflow-auto divide-y divide-edge">
            {candidates.map((row) => (
              <li key={row.target.uid}>
                <label className="flex items-center gap-2 py-1">
                  <input
                    type="checkbox"
                    checked={selected.includes(row.target.uid)}
                    disabled={
                      pending ||
                      disabled ||
                      !row.target.version ||
                      (!!row.actions && !row.actions.includes(action)) ||
                      (!selected.includes(row.target.uid) && selected.length >= 20)
                    }
                    onChange={(e) =>
                      setSelected(
                        e.target.checked
                          ? [...selected, row.target.uid]
                          : selected.filter((uid) => uid !== row.target.uid),
                      )
                    }
                  />
                  <span>
                    {row.target.namespace}/{row.target.name}
                  </span>
                  <span className="text-weak">
                    {row.kindLabel} · {row.status}
                  </span>
                </label>
              </li>
            ))}
          </ul>
        </>
      )}
      {preview && (
        <ul className="my-2 divide-y divide-edge">
          {preview.items.map((item) => {
            const committed = result?.find((r) => r.uid === item.uid)?.result;
            return (
              <li key={item.uid} className="py-1">
                <strong>
                  {item.namespace}/{item.name}
                </strong>
                <span className="ml-2 text-weak">
                  {candidates.find((row) => row.target.uid === item.uid)?.kindLabel}
                </span>
                {"Err" in item.result ? (
                  <p className="text-warn">{item.result.Err}</p>
                ) : committed ? (
                  <p className={"Err" in committed ? "text-warn" : ""}>
                    {"Err" in committed ? committed.Err : committed.Ok.message}
                  </p>
                ) : (
                  <p className="whitespace-pre-wrap">
                    {item.result.Ok.before} → {item.result.Ok.after}
                  </p>
                )}
              </li>
            );
          })}
        </ul>
      )}
      {error && (
        <p role="alert" className="my-1 break-words text-warn">
          {error}
        </p>
      )}
      {!result && (
        <div className="mt-2 flex gap-2">
          {preview && (
            <button
              className="toolbar-button"
              type="button"
              disabled={pending}
              onClick={() => {
                setPreview(undefined);
                setError("");
              }}
            >
              {tr(en, "kube.batch.back")}
            </button>
          )}
          <button
            type="button"
            className="toolbar-button"
            disabled={disabled || pending || (preview ? !ready : !targets.length)}
            onClick={() => void send()}
          >
            {pending
              ? tr(en, "kube.batch.processing")
              : preview
                ? en
                  ? `Confirm ${ready} actions`
                  : `确认提交 ${ready} 项`
                : tr(en, "kube.batch.preview")}
          </button>
        </div>
      )}
    </section>
  );
}
