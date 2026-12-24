import { useEffect, useState } from "react";
import { useI18nStore } from "../../../lib/i18n";
import { ipc } from "../../../lib/ipc";
import type { KubeLogPod, KubeMetricSource, KubePod, KubePodLink } from "../../../lib/kube";

import { type AggregateProps, podSource, sourceName } from "./aggregateLogModel";
interface Input
  extends Pick<AggregateProps, "scope" | "target" | "singlePod" | "selection" | "controller" | "archive"> {
  mode: string;
  connected: boolean;
  revision: number;
  pod: string;
  container: string;
  previous: boolean;
  setSource: React.Dispatch<React.SetStateAction<string>>;
}
export function useAggregateLogSources({
  scope,
  target,
  singlePod,
  selection,
  controller,
  archive,
  mode,
  connected,
  revision,
  pod,
  container,
  previous,
  setSource,
}: Input) {
  const { context, namespace, profile, connectionId } = scope;
  const { name, uid } = target;
  const workload = !singlePod && !archive?.pod && !selection;
  const [pods, setPods] = useState<KubePod[]>([]);
  const [podError, setPodError] = useState("");
  const [podsLimited, setPodsLimited] = useState(false);
  const [reading, setReading] = useState((workload && !archive) || !!selection);
  const [selectionErrors, setSelectionErrors] = useState<Record<string, string>>({});
  const [discovered, setDiscovered] = useState<KubeMetricSource[]>([]);
  const [serviceError, setServiceError] = useState("");
  useEffect(() => {
    if (!workload || archive) return;
    let active = true;
    setReading(true);
    setPodError("");
    let timer: ReturnType<typeof setTimeout>;
    const read = () =>
      void (
        controller
          ? ipc.kubeControllerPods(scope, { name, uid }, controller)
          : ipc.kubeDeploymentPods(scope, { name, uid })
      )
        .then(
          (page) => {
            if (!active) return;
            setPods(page.items);
            setPodsLimited(page.limited);
            setPodError("");
          },
          (reason) => {
            if (active) setPodError(String(reason));
          },
        )
        .finally(() => {
          if (!active) return;
          setReading(false);
          if (mode === "live" && connected) timer = setTimeout(read, 30_000);
        });
    read();
    return () => {
      active = false;
      clearTimeout(timer);
    };
  }, [
    workload,
    archive,
    controller,
    context,
    namespace,
    profile,
    connectionId,
    name,
    uid,
    revision,
    mode,
    connected,
  ]);

  useEffect(() => {
    if (!selection || mode === "loki") return;
    let active = true;
    setReading(true);
    async function read(targets: KubePodLink[]) {
      const resolved: KubePod[] = [];
      const failed: Record<string, string> = {};
      for (let i = 0; active && i < targets.length; i += 4) {
        const batch = targets.slice(i, i + 4);
        const settled = await Promise.allSettled(
          batch.map(({ namespace, name, uid }) =>
            ipc.kubePodDetail({ context, namespace, profile, connectionId }, { name, uid }),
          ),
        );
        settled.forEach((entry, index) => {
          const target = batch[index];
          if (
            entry.status === "fulfilled" &&
            entry.value.uid === target.uid &&
            entry.value.namespace === target.namespace &&
            entry.value.name === target.name
          ) {
            resolved.push(entry.value);
          } else {
            failed[podSource(target.name, target.namespace)] =
              entry.status === "rejected"
                ? String(entry.reason)
                : useI18nStore.getState().locale === "en"
                  ? "Pod identity changed."
                  : "Pod 身份已变化。";
          }
        });
      }
      if (active) {
        setPods(resolved);
        setSelectionErrors(failed);
        setReading(false);
      }
    }
    void read(selection.filter((item) => !item.containers));
    return () => {
      active = false;
    };
  }, [selection, context, profile, connectionId, revision, mode === "loki"]);

  useEffect(() => {
    if (mode !== "loki") return;
    let active = true;
    setServiceError("");
    void ipc.kubeLokiSources(scope).then(
      (items) => {
        if (!active) return;
        setDiscovered(items);
        if (items.length) setSource((current) => current || sourceName(items[0]));
      },
      (reason) => {
        if (active) setServiceError(String(reason));
      },
    );
    return () => {
      active = false;
    };
  }, [mode, context, namespace, profile, connectionId, revision]);

  const currentPods = singlePod ? [singlePod] : pods;
  const scopePods: KubeLogPod[] =
    selection ?? currentPods.map(({ name, uid, namespace }) => ({ name, uid, namespace }));
  const podByUid = new Map(currentPods.map((item) => [item.uid, item]));
  const matchingPods = scopePods.filter(
    (item) => !pod || podSource(item.name, selection ? item.namespace : undefined) === pod,
  );
  const sources = matchingPods.flatMap(({ name, uid, namespace, containers }) => {
    const names =
      containers ??
      podByUid
        .get(uid)
        ?.containers.filter((c) => mode !== "retained" || !previous || c.restarts)
        .map((c) => c.name) ??
      [];
    return names.map((nameOfContainer) => ({
      name,
      uid,
      namespace: selection ? namespace : undefined,
      container: nameOfContainer,
    }));
  });
  const pairs = sources.filter((source) => !container || source.container === container);
  const pairKey = JSON.stringify(
    pairs.sort((a, b) => a.name.localeCompare(b.name) || a.container.localeCompare(b.container)),
  );

  return {
    scopePods,
    currentPods,
    matchingPods,
    pairs,
    pairKey,
    reading,
    podError,
    podsLimited,
    selectionErrors,
    discovered,
    serviceError,
  };
}
