import { useEffect, useMemo, useState } from "react";
import { ipc } from "../../lib/ipc";
import {
  kubeNamespacePages,
  type KubePage,
  type KubePod,
  type KubeResourceRow,
  type KubeScope,
} from "../../lib/kube";
import {
  mergeKubeChanges,
  replaceWatchNamespace,
  useKubernetesWatch,
  watchVersions,
} from "./useKubernetesWatch";

const claimKey = (namespace: string, name: string) => `${namespace}/${name}`;

async function readPodReferences(scope: KubeScope, active: () => boolean): Promise<KubePage<KubePod>> {
  const first = await ipc.kubePods(scope);
  const items = first.items.filter((pod) => pod.volumeClaims?.length);
  let page = first;
  // shortcut: bound the automatic scan to 20 batches; use narrower namespaces for larger clusters.
  for (let batch = 1; batch < 20 && page.cursor && active(); batch++) {
    const next = await ipc.kubePods(scope, page.cursor);
    if (next.resourceVersion !== first.resourceVersion || next.cursor === page.cursor) {
      throw Error("Pod 分页快照已变化，请刷新后重试。");
    }
    items.push(...next.items.filter((pod) => pod.volumeClaims?.length));
    page = next;
  }
  return { ...page, items };
}

export function useKubernetesClaimUsage(
  scope: KubeScope,
  selection: string[],
  enabled: boolean,
  live: boolean,
  key: string,
) {
  const { context, namespace, profile, connectionId } = scope;
  const [snapshot, setSnapshot] = useState<{ key: string; page?: KubePage<KubePod>; error?: string }>();
  const data = snapshot?.key === key ? snapshot : undefined;
  const page = enabled ? data?.page : undefined;

  useEffect(() => {
    if (!enabled) {
      setSnapshot(undefined);
      return;
    }
    let active = true;
    const selectedScope = { context, namespace, profile, connectionId };
    void kubeNamespacePages(
      selectedScope,
      selection,
      (target) => readPodReferences(target, () => active),
      undefined,
      { active: () => active },
    ).then(
      (page) => {
        if (active) setSnapshot({ key, page });
      },
      (reason) => {
        if (active) setSnapshot({ key, error: String(reason) });
      },
    );
    return () => {
      active = false;
    };
  }, [context, namespace, profile, connectionId, selection, enabled, key]);

  const versions = watchVersions(page, namespace);
  const complete = Object.fromEntries(
    Object.entries(versions ?? {}).filter(
      ([namespace]) =>
        !Object.prototype.hasOwnProperty.call(page?.cursors ?? {}, namespace) &&
        (selection.length || !page?.limited),
    ),
  );
  function updatePage(update: (page: KubePage<KubePod>) => KubePage<KubePod> | undefined) {
    setSnapshot((previous) =>
      previous?.key === key && previous.page ? { ...previous, page: update(previous.page) } : previous,
    );
  }
  const watch = useKubernetesWatch(
    scope,
    "pods",
    complete,
    enabled && live,
    key,
    (_namespace, changes) => {
      const projected = changes.map((change) =>
        (change.item as KubePod | null)?.volumeClaims?.length ? change : { ...change, item: null },
      );
      updatePage((previous) => mergeKubeChanges(previous, projected));
    },
    async (targetNamespace, isCurrent) => {
      const next = await readPodReferences({ ...scope, namespace: targetNamespace }, isCurrent);
      if (next.limited || !next.resourceVersion) throw Error("无法重新核对完整的 Pod 清单。");
      if (isCurrent())
        updatePage((previous) =>
          selection.length
            ? replaceWatchNamespace(previous, next, targetNamespace)
            : { ...next, resourceVersion: previous.resourceVersion },
        );
      return next.resourceVersion;
    },
  );

  const references = useMemo(() => {
    const claims = new Map<string, { direct: Set<string>; ephemeral: Map<string, string> }>();
    for (const pod of page?.items ?? []) {
      for (const reference of pod.volumeClaims ?? []) {
        const key = claimKey(pod.namespace, reference.name);
        let entry = claims.get(key);
        if (!entry) {
          entry = { direct: new Set(), ephemeral: new Map() };
          claims.set(key, entry);
        }
        if (reference.ephemeral) entry.ephemeral.set(pod.uid, pod.name);
        else entry.direct.add(pod.uid);
      }
    }
    return claims;
  }, [page?.items]);

  const count = (row: KubeResourceRow) => {
    if (!Object.prototype.hasOwnProperty.call(complete, selection.length ? row.namespace : namespace))
      return undefined;
    const entry = references.get(claimKey(row.namespace, row.name));
    if (!entry) return 0;
    const owner = row.ephemeralClaimOwner;
    return (
      entry.direct.size +
      Number(!!owner && entry.ephemeral.get(owner.uid) === owner.name && !entry.direct.has(owner.uid))
    );
  };
  const notice = data?.error
    ? { label: "引用 Pod 数量不可用", detail: data.error }
    : page?.partial?.length
      ? { label: "部分命名空间的引用数量不可用", detail: page.partial.join("\n") }
      : page?.limited
        ? { label: "缩小命名空间范围以统计全部 Pod" }
        : watch.issues.length
          ? {
              label: "引用数量显示最近一次读取的结果",
              detail: watch.issues
                .map(([, issue]) => issue.error)
                .filter(Boolean)
                .join("\n"),
            }
          : undefined;
  return { count, notice };
}
