import { useEffect, useRef, useState } from "react";
import { tr, useI18nStore } from "../../lib/i18n";
import { ipc } from "../../lib/ipc";
import type { KubeResourceLink, KubeScope } from "../../lib/kube";

const scalers = { kedaScaledObjects: "ScaledObject", kedaScaledJobs: "ScaledJob" } as const;
type Kind = keyof typeof scalers;
type Page = { kind: Kind; cursor?: string; done?: boolean; error?: string; matches: KubeResourceLink[] };

export function KubernetesKedaAuthConsumers({
  scope,
  name,
  clusterWide,
  onOpen,
}: {
  scope: KubeScope;
  name: string;
  clusterWide: boolean;
  onOpen: (target: KubeResourceLink) => void;
}) {
  const en = useI18nStore((s) => s.locale) === "en";
  const [pages, setPages] = useState<Page[]>([
    { kind: "kedaScaledObjects", matches: [] },
    { kind: "kedaScaledJobs", matches: [] },
  ]);
  const [started, setStarted] = useState(false);
  const [busy, setBusy] = useState(false);
  const generation = useRef(0);
  useEffect(
    () => () => {
      generation.current++;
    },
    [],
  );
  const title = tr(en, "kube.keda.authConsumers");
  const complete = pages.every((page) => page.done);
  const matches = pages.flatMap((page) => page.matches);

  async function read() {
    const request = ++generation.current;
    setStarted(true);
    setBusy(true);
    const namespace = clusterWide ? "" : scope.namespace;
    const kind = clusterWide ? "ClusterTriggerAuthentication" : "TriggerAuthentication";
    const next = await Promise.all(
      pages.map(async (page): Promise<Page> => {
        if (page.done) return page;
        try {
          const data = await ipc.kubeResources({ ...scope, namespace }, page.kind, page.cursor);
          const links = data.items
            .filter((row) =>
              row.references?.some(
                (ref) => ref.kind === kind && ref.name === name && ref.namespace === namespace,
              ),
            )
            .map((row) => ({
              kind: scalers[page.kind],
              name: row.name,
              namespace: row.namespace,
              uid: row.uid,
            }));
          if (data.limited && (!data.cursor || data.cursor === page.cursor)) {
            return {
              ...page,
              done: true,
              matches: [...page.matches, ...links],
              error: tr(en, "kube.keda.partial"),
            };
          }
          return {
            kind: page.kind,
            cursor: data.cursor,
            done: !data.cursor,
            matches: [...page.matches, ...links],
          };
        } catch (error) {
          return { ...page, error: String(error) };
        }
      }),
    );
    if (generation.current === request) {
      setPages(next);
      setBusy(false);
    }
  }
  return (
    <section aria-label={title} className="mt-4 space-y-2 border-t border-edge pt-3">
      <header className="flex items-center justify-between gap-2">
        <h4 className="font-semibold">{title}</h4>
        {!complete && (
          <button type="button" className="toolbar-button" disabled={busy} onClick={() => void read()}>
            {busy
              ? tr(en, "kube.keda.checking")
              : started
                ? tr(en, "kube.keda.continue")
                : tr(en, "kube.keda.checkReferences")}
          </button>
        )}
      </header>
      {pages.map(
        (page) =>
          page.error && (
            <p key={page.kind} role="alert" className="break-words text-warn">
              {scalers[page.kind]} · {page.error}
            </p>
          ),
      )}
      {complete && matches.length === 0 && pages.every((p) => !p.error) && (
        <p className="text-weak">{tr(en, "kube.keda.noConsumers")}</p>
      )}
      {matches.length > 0 && (
        <ul className="space-y-1">
          {matches.map((target) => (
            <li key={target.kind + "/" + target.uid}>
              <button type="button" className="kube-resource-link break-all" onClick={() => onOpen(target)}>
                {target.kind} · {target.namespace}/{target.name}
              </button>
            </li>
          ))}
        </ul>
      )}
    </section>
  );
}
