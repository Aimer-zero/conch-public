import { useI18n } from "../../lib/i18n";
import { useEffect, useState } from "react";
import { Download, Search, Timer } from "lucide-react";
import { ipc } from "../../lib/ipc";
import type { KubeLogs, KubePodRef, KubeScope } from "../../lib/kube";
import { KubernetesSearchableLog } from "./KubernetesTextFind";

const halfHour = 30 * 60 * 1000;
const field = "min-w-0 rounded border border-edge bg-raised px-2 py-1 text-xs";

export function atLogEnd(element: HTMLElement) {
  return element.scrollHeight - element.clientHeight - element.scrollTop < 32;
}

export function localInput(date: Date) {
  const local = new Date(date.getTime() - date.getTimezoneOffset() * 60_000);
  return local.toISOString().slice(0, 19);
}

export function KubernetesLogExport({
  content,
  target,
  container,
}: {
  content: string;
  target: string;
  container: string;
}) {
  const { t } = useI18n();
  const [state, setState] = useState("");
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  return (
    <>
      <button
        className="toolbar-button"
        type="button"
        disabled={!content || busy}
        onClick={() => {
          setBusy(true);
          setState("");
          setError("");
          const name = `${target}-${container}`.replace(/[^a-zA-Z0-9._-]/g, "-").slice(0, 180);
          void ipc
            .kubeExportLog(`${name}.log`, content)
            .then(
              (saved) => {
                if (saved) setState(t("kube.logControls.exported"));
              },
              (reason) => setError(String(reason)),
            )
            .finally(() => setBusy(false));
        }}
      >
        <Download size={14} />
        {t("kube.logControls.export")}
      </button>
      {state && (
        <span className="text-ok" role="status">
          {state}
        </span>
      )}
      {error && (
        <span className="break-all text-danger" role="alert">
          {error}
        </span>
      )}
    </>
  );
}

export function KubernetesLogHistory({
  scope,
  target,
  container,
  previous,
  before,
  defaultOpen = false,
}: {
  scope: KubeScope;
  target: KubePodRef;
  container: string;
  previous: boolean;
  before?: string;
  defaultOpen?: boolean;
}) {
  const { t } = useI18n();
  const firstEnd = before && Number.isFinite(Date.parse(before)) ? new Date(before) : new Date();
  const [from, setFrom] = useState(() => localInput(new Date(firstEnd.getTime() - halfHour)));
  const [to, setTo] = useState(() => localInput(firstEnd));
  const [data, setData] = useState<KubeLogs>();
  const [applied, setApplied] = useState<{ start: Date; end: Date }>();
  const [query, setQuery] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [open, setOpen] = useState(defaultOpen);
  const { context, profile, namespace, connectionId } = scope;
  const { name, uid } = target;
  useEffect(() => {
    if (!applied) return;
    let active = true;
    setBusy(true);
    setError("");
    setData(undefined);
    const { start, end } = applied;
    void ipc
      .kubeLogHistory(scope, { name, uid }, container, previous, {
        since: start.toISOString(),
        before: end.toISOString(),
      })
      .then(
        (value) => {
          if (active) setData(value);
        },
        (reason) => {
          if (active) setError(String(reason));
        },
      )
      .finally(() => {
        if (active) setBusy(false);
      });
    return () => {
      active = false;
    };
  }, [context, profile, namespace, connectionId, name, uid, container, previous, applied]);
  const start = new Date(from);
  const end = new Date(to);
  const visible = query.trim()
    ? (data?.text ?? "")
        .split("\n")
        .filter((line) => line.toLowerCase().includes(query.toLowerCase()))
        .join("\n")
    : (data?.text ?? "");
  return (
    <section className="my-2 min-w-0 space-y-2" aria-label={t("kube.logControls.history")}>
      {!defaultOpen && (
        <button
          type="button"
          className="toolbar-button"
          aria-expanded={open}
          onClick={() => {
            if (!open && !applied) {
              const end = before && Number.isFinite(Date.parse(before)) ? new Date(before) : new Date();
              setFrom(localInput(new Date(end.getTime() - halfHour)));
              setTo(localInput(end));
            }
            setOpen((value) => !value);
          }}
        >
          <Timer size={14} />
          {t("kube.logControls.historyToggle")}
        </button>
      )}
      {open && (
        <>
          <form
            className="flex flex-wrap items-end gap-2"
            onSubmit={(event) => {
              event.preventDefault();
              setApplied({ start, end });
            }}
          >
            <label className="grid gap-1 text-weak">
              {t("kube.logControls.start")}
              <input
                className={field}
                type="datetime-local"
                step="1"
                value={from}
                onChange={(event) => setFrom(event.target.value)}
                required
              />
            </label>
            <label className="grid gap-1 text-weak">
              {t("kube.logControls.end")}
              <input
                className={field}
                type="datetime-local"
                step="1"
                value={to}
                onChange={(event) => setTo(event.target.value)}
                required
              />
            </label>
            <button className="toolbar-button text-accent" disabled={busy || !(end > start)}>
              <Search size={14} />
              {t("kube.logControls.query")}
            </button>
            <button
              type="button"
              className="toolbar-button"
              disabled={busy || !(end > start)}
              onClick={() => {
                const edge = applied?.start ?? start;
                const earlier = new Date(edge.getTime() - halfHour);
                setFrom(localInput(earlier));
                setTo(localInput(edge));
                setApplied({ start: earlier, end: edge });
              }}
            >
              {t("kube.logControls.earlier")}
            </button>
          </form>
          <p className="text-weak">{t("kube.logControls.timezone")}</p>
          {busy && (
            <p role="status" className="text-weak">
              {t("kube.logControls.loading")}
            </p>
          )}
          {error && (
            <p role="alert" className="break-words text-danger">
              {error}
            </p>
          )}
          {data?.limited && (
            <p role="status" className="text-warn">
              {t("kube.logControls.limited")}
            </p>
          )}
          {data && (
            <div className="flex flex-wrap gap-2">
              <input
                type="search"
                className={field}
                aria-label={t("kube.logControls.filter")}
                placeholder={t("kube.logControls.filter")}
                value={query}
                onChange={(event) => setQuery(event.target.value)}
              />
              <KubernetesLogExport content={visible} target={name} container={container} />
            </div>
          )}
          {data &&
            (visible ? (
              <KubernetesSearchableLog
                text={visible}
                aria-label={t("kube.logControls.content")}
                tabIndex={0}
                className="max-h-56 overflow-auto rounded border border-edge bg-bg p-2 font-mono select-text"
              />
            ) : (
              <p role="status" className="text-weak">
                {t("kube.logControls.empty")}
              </p>
            ))}
        </>
      )}
    </section>
  );
}
