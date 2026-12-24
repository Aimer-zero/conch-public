import { useLayoutEffect, useRef, useState } from "react";
import { ipc } from "../../lib/ipc";
import { kubeWindowToolId } from "../../lib/kubeWorkspace";
import type { KubePage, KubeScope, KubeWatchChange, KubeWatchResource, KubeWatchRow } from "../../lib/kube";
import { CONCH_NETWORK_RESUME_EVENT } from "../../stores/session/integrations";

type Connection = { state: "connecting" | "live" | "retrying" | "denied"; error?: string };
type WatchCursor = { version: string; expired?: boolean };
export function useKubernetesWatch(
  scope: KubeScope,
  resource: KubeWatchResource | undefined,
  versions: Record<string, string> | undefined,
  enabled: boolean,
  scopeKey: string,
  apply: (namespace: string, changes: KubeWatchChange[]) => void,
  reload: (namespace: string, isCurrent: () => boolean) => Promise<string>,
) {
  const handle = useRef({ apply, reload });
  handle.current = { apply, reload };
  const [connections, setConnections] = useState<Record<string, Connection>>({});
  const { context, profile, connectionId } = scope;
  const versionKey = JSON.stringify(versions ?? {});
  const cursorKey = JSON.stringify([scopeKey, versionKey]);
  const cursors = useRef<{ key: string; namespaces: Record<string, WatchCursor> } | undefined>(undefined);
  useLayoutEffect(() => {
    setConnections({});
    if (cursors.current?.key !== cursorKey) {
      const initial: Record<string, string> = JSON.parse(versionKey);
      cursors.current = {
        key: cursorKey,
        namespaces: Object.fromEntries(Object.entries(initial).map(([name, version]) => [name, { version }])),
      };
    }
    if (!enabled || !resource || !context) return;
    const kind = resource;
    let active = true;
    const dispose = Object.entries(cursors.current.namespaces).map(([namespace, cursor]) => {
      let id: string | undefined;
      let timer: ReturnType<typeof setTimeout> | undefined;
      let failures = 0;
      let denied = false;
      let generation = 0;
      const status = (value: Connection) => {
        if (active) setConnections((previous) => ({ ...previous, [namespace]: value }));
      };
      const stopCurrent = () => {
        clearTimeout(timer);
        timer = undefined;
        const prev = id;
        id = undefined;
        if (prev) void ipc.kubeWatchStop(prev).catch(() => {});
      };
      const reloadAndStart = (gen: number) => {
        const isCurrent = () => active && !denied && gen === generation;
        void handle.current.reload(namespace, isCurrent).then(
          (next) => {
            if (!isCurrent()) return;
            cursor.version = next;
            cursor.expired = false;
            start(gen);
          },
          (reason) => {
            if (!isCurrent()) return;
            retry(String(reason));
          },
        );
      };
      function retry(error?: string) {
        if (!active || denied) return;
        const gen = ++generation;
        stopCurrent();
        status({ state: "retrying", error });
        const delay = error ? Math.min(16_000, 1000 * 2 ** Math.min(failures++, 4)) : 350;
        timer = setTimeout(() => {
          if (!active || denied || gen !== generation) return;
          if (cursor.expired) {
            reloadAndStart(gen);
            return;
          }
          start(gen);
        }, delay);
      }
      function start(expectedGen?: number) {
        if (!active || denied) return;
        const gen = expectedGen !== undefined ? expectedGen : ++generation;
        if (gen !== generation) return;
        stopCurrent();
        const key = kubeWindowToolId("watch-");
        const startedAt = Date.now();
        id = key;
        setConnections((previous) => ({
          ...previous,
          [namespace]: { state: "connecting", error: previous[namespace]?.error },
        }));
        void ipc
          .kubeWatch(
            key,
            { context, profile, namespace, ...(connectionId ? { connectionId } : {}) },
            kind,
            cursor.version,
            (event) => {
              if (!active || denied || gen !== generation || id !== key) return;
              if (event.type === "connected") {
                failures = 0;
                status({ state: "live" });
              }
              if (event.type === "batch") {
                failures = 0;
                cursor.version = event.version;
                if (event.changes.length) handle.current.apply(namespace, event.changes);
              }
              if (event.type === "end") {
                id = undefined;
                cursor.version = event.version;
                cursor.expired = event.expired;
                if (event.denied) {
                  denied = true;
                  status({ state: "denied", error: event.error ?? undefined });
                }
                // Normal server timeouts must not wait on throttled background WebView timers.
                else if (!event.error && !event.expired && Date.now() - startedAt >= 1000) start();
                else retry(event.error ?? undefined);
              }
            },
          )
          .then(
            () => {
              if (!active || denied || gen !== generation || id !== key) {
                void ipc.kubeWatchStop(key).catch(() => {});
              }
            },
            (reason) => {
              if (active && !denied && gen === generation && id === key) {
                id = undefined;
                retry(String(reason));
              }
            },
          );
      }
      const onNetworkResume = () => {
        if (!active || denied) return;
        const gen = ++generation;
        stopCurrent();
        failures = 0;
        if (cursor.expired) {
          reloadAndStart(gen);
        } else {
          start(gen);
        }
      };
      if (typeof window !== "undefined") {
        window.addEventListener(CONCH_NETWORK_RESUME_EVENT, onNetworkResume);
      }
      if (cursor.expired) retry();
      else start();
      return () => {
        generation += 1;
        stopCurrent();
        if (typeof window !== "undefined") {
          window.removeEventListener(CONCH_NETWORK_RESUME_EVENT, onNetworkResume);
        }
      };
    });
    return () => {
      active = false;
      dispose.forEach((stop) => stop());
    };
  }, [context, profile, connectionId, resource, enabled, versionKey, cursorKey]);

  const states = Object.values(connections);
  const issues = Object.entries(connections).filter(
    ([, connection]) => connection.error || connection.state === "denied" || connection.state === "retrying",
  );
  return { connected: states.filter((value) => value.state === "live").length, total: states.length, issues };
}

export function watchVersions(
  page: Pick<KubePage<unknown>, "versions" | "resourceVersion"> | undefined,
  namespace: string,
) {
  return page?.versions ?? (page?.resourceVersion ? { [namespace]: page.resourceVersion } : undefined);
}

export function replaceWatchNamespace<T extends KubeWatchRow>(
  page: KubePage<T> | undefined,
  next: KubePage<T>,
  namespace: string,
): KubePage<T> | undefined {
  if (!page) return page;
  const cursors = { ...page.cursors };
  if (next.cursor) cursors[namespace] = next.cursor;
  else delete cursors[namespace];
  return {
    ...page,
    cursors,
    limited: next.limited || Object.keys(cursors).length > 0,
    partial: (page.partial ?? []).filter((error) => !error.startsWith(`${namespace} · `)),
    items: [...page.items.filter((row) => row.namespace !== namespace), ...next.items].sort((a, b) =>
      a.name.localeCompare(b.name),
    ),
  };
}

const kubeNameCollator = new Intl.Collator(undefined);

export function mergeKubeChanges<T extends KubeWatchRow>(
  page: KubePage<T> | undefined,
  changes: KubeWatchChange[],
) {
  if (!page || changes.length === 0) return page;
  let needsSort = false;
  let mutated = false;
  const indexByUid = new Map<string, number>();
  page.items.forEach((row, idx) => indexByUid.set(row.uid, idx));
  const next = page.items.slice();
  const deletedUids = new Set<string>();

  for (const { uid, item, added } of changes) {
    const existingIdx = indexByUid.get(uid);
    if (!item) {
      if (existingIdx !== undefined) {
        deletedUids.add(uid);
        mutated = true;
      }
      continue;
    }
    const row = item as T;
    if (existingIdx !== undefined && !deletedUids.has(uid)) {
      if (next[existingIdx].name !== row.name) needsSort = true;
      next[existingIdx] = row;
      mutated = true;
    } else if (added || !page.limited) {
      deletedUids.delete(uid);
      indexByUid.set(uid, next.length);
      next.push(row);
      needsSort = true;
      mutated = true;
    }
  }
  if (!mutated) return page;
  const compacted = deletedUids.size > 0 ? next.filter((row) => !deletedUids.has(row.uid)) : next;
  if (needsSort) compacted.sort((a, b) => kubeNameCollator.compare(a.name, b.name));
  return { ...page, items: compacted };
}
