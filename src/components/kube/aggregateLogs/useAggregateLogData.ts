import { useEffect, useRef, useState } from "react";
import { tr, useI18nStore } from "../../../lib/i18n";
import { ipc } from "../../../lib/ipc";

import {
  type AggregateProps,
  empty,
  historyLimit,
  historyPages,
  type LogResult,
  type LogStreamSource,
  type LokiPage,
  type LokiPosition,
  lokiSourceKey,
  podSource,
  retainedDays,
  type RetainedSource,
  service,
  sourceLabel,
  sourceName,
  unique,
} from "./aggregateLogModel";
import { useLiveLogStreams } from "./useLiveLogStreams";
interface Input
  extends Pick<AggregateProps, "scope" | "target" | "controller" | "selection" | "expectedClusterUid"> {
  mode: string;
  connected: boolean;
  revision: number;
  pairs: LogStreamSource[];
  pairKey: string;
  reading: boolean;
  start: Date;
  end: Date;
  previous: boolean;
  source: string;
  cluster: string;
  prefixedLabels: boolean;
  pod: string;
  container: string;
  query: string;
  deployment: boolean;
  clusterUid?: string;
  onSearchStart: () => void;
  onShowPage: () => void;
}
export function useAggregateLogData({
  scope,
  target,
  controller,
  selection,
  expectedClusterUid,
  mode,
  connected,
  revision,
  pairs,
  pairKey,
  reading,
  start,
  end,
  previous,
  source,
  cluster,
  prefixedLabels,
  pod,
  container,
  query,
  deployment,
  clusterUid,
  onSearchStart,
  onShowPage,
}: Input) {
  const { name, uid } = target;
  const storageKey = lokiSourceKey(scope.context, scope.profile);
  const en = useI18nStore((s) => s.locale) === "en";
  const [result, setResult] = useState<LogResult>(empty);
  // Keep the bounded native responses so editing a filter can recover matches outside the display tail.
  const [retainedSources, setRetainedSources] = useState<RetainedSource[]>([]);
  const [seen, setSeen] = useState<{ pods: string[]; containers: string[] }>({ pods: [], containers: [] });
  const [searched, setSearched] = useState(false);
  const [appliedSource, setAppliedSource] = useState("");
  const [lokiPages, setLokiPages] = useState<LokiPosition>();
  const [busy, setBusy] = useState(false);
  const [errors, setErrors] = useState<Record<string, string>>({});
  const [retainedScope, setRetainedScope] = useState<string>();
  const generation = useRef(0);
  useLiveLogStreams({ scope, mode, connected, pairKey, revision, expectedClusterUid, setResult, setErrors });
  const validWindow = end > start && +end - +start <= (mode === "loki" ? 90 : retainedDays) * 86_400_000;
  const selectedService = service(source);
  const canSearch =
    validWindow &&
    (mode === "loki" ? !!selectedService : !!pairs.length && pairs.length <= historyLimit && !reading);
  const retainedKey = JSON.stringify([+start, +end, previous, pairKey]);
  const failedPairs =
    mode === "retained" && canSearch && retainedScope === retainedKey
      ? pairs.filter((item) => Object.prototype.hasOwnProperty.call(errors, sourceLabel(item)))
      : [];
  const applied = lokiPages?.query;
  const exactPage =
    applied &&
    appliedSource === source.trim() &&
    applied.cluster === cluster.trim() &&
    applied.prefixedLabels === prefixedLabels &&
    applied.pod === pod &&
    applied.container === container &&
    applied.keyword === query.trim() &&
    Date.parse(applied.window.since) === +start &&
    Date.parse(applied.window.before) === +end;
  function resetData() {
    generation.current++;
    setResult(empty);
    setRetainedSources([]);
    setLokiPages(undefined);
    setErrors({});
    setBusy(false);
    setSearched(false);
    setAppliedSource("");
    setRetainedScope(undefined);
    setSeen({ pods: [], containers: [] });
  }
  useEffect(
    () => () => {
      generation.current++;
    },
    [],
  );

  async function search(retryFailed = false) {
    if (!canSearch || busy || (retryFailed && !failedPairs.length)) return;
    const request = ++generation.current;
    onSearchStart();
    setBusy(true);
    setSearched(true);
    if (!retryFailed) {
      setResult(empty);
      setRetainedSources([]);
      setErrors({});
      setAppliedSource("");
      setLokiPages(undefined);
      setRetainedScope(undefined);
    }
    const window = { since: start.toISOString(), before: end.toISOString() };
    try {
      if (mode === "loki" && selectedService) {
        const parameters = {
          source: selectedService,
          target: { name, uid },
          deployment,
          controller,
          pod,
          container,
          window,
          cluster: cluster.trim(),
          keyword: query.trim(),
          prefixedLabels,
          ...(selection && { selection }),
          ...(clusterUid && { archiveClusterUid: clusterUid }),
        };
        const data = await ipc.kubeLokiLogs(scope, parameters);
        if (request !== generation.current) return;
        setLokiPages({ query: parameters, pages: [data], index: 0, offset: 0 });
        showLoki(data);
        setAppliedSource(sourceName(selectedService));
        try {
          localStorage.setItem(storageKey, sourceName(selectedService));
          localStorage.setItem(`${storageKey}.cluster`, cluster.trim());
          localStorage.setItem(`${storageKey}.labels`, prefixedLabels ? "prefixed" : "standard");
        } catch {
          /* Query results are available even if WebView storage is unavailable. */
        }
      } else {
        const requested = retryFailed ? failedPairs : pairs;
        const responses = retryFailed ? [...retainedSources] : [];
        const failed: Record<string, string> = {};
        for (let index = 0; index < requested.length && request === generation.current; index += 4) {
          const batch = requested.slice(index, index + 4);
          const settled = await Promise.allSettled(
            batch.map((item) =>
              ipc.kubeLogHistory(
                item.namespace ? { ...scope, namespace: item.namespace } : scope,
                { name: item.name, uid: item.uid },
                item.container,
                previous,
                window,
                expectedClusterUid,
              ),
            ),
          );
          settled.forEach((entry, i) => {
            const item = batch[i];
            if (entry.status === "rejected") {
              failed[sourceLabel(item)] = String(entry.reason);
            } else {
              responses.push({
                name: item.name,
                namespace: item.namespace,
                container: item.container,
                ...entry.value,
              });
            }
          });
        }
        if (request === generation.current) {
          setRetainedSources(responses);
          setErrors(failed);
          setRetainedScope(retainedKey);
        }
      }
    } catch (reason) {
      if (request === generation.current) setErrors({ [tr(en, "v27.kube.query")]: String(reason) });
    } finally {
      if (request === generation.current) setBusy(false);
    }
  }

  function showLoki(data: LokiPage) {
    setSeen((current) => ({
      pods: unique([...current.pods, ...data.items.map((row) => podSource(row.pod, row.namespace))]),
      containers: unique([...current.containers, ...data.items.map((row) => row.container)]),
    }));
    setResult({ items: data.items, limited: false });
    onShowPage();
  }

  const page = lokiPages?.pages[lokiPages.index];
  const filtersChanged =
    !!lokiPages &&
    (source.trim() !== sourceName(lokiPages.query.source) ||
      pod !== lokiPages.query.pod ||
      container !== lokiPages.query.container ||
      query.trim() !== lokiPages.query.keyword ||
      cluster.trim() !== lokiPages.query.cluster ||
      prefixedLabels !== lokiPages.query.prefixedLabels ||
      !validWindow ||
      start.toISOString() !== lokiPages.query.window.since ||
      end.toISOString() !== lokiPages.query.window.before);
  async function pageLoki(move: -1 | 1) {
    if (!lokiPages || !page || busy || filtersChanged) return;
    const index = lokiPages.index + move;
    if (index < 0) return;
    const cached = lokiPages.pages[index];
    setErrors({});
    if (cached) {
      setLokiPages({ ...lokiPages, index });
      showLoki(cached);
      return;
    }
    if (!page.olderThan) return;
    const request = ++generation.current;
    setBusy(true);
    try {
      const older = await ipc.kubeLokiLogs(scope, { ...lokiPages.query, olderThan: page.olderThan });
      if (request !== generation.current) return;
      const pages = [...lokiPages.pages, older];
      const dropped = Math.max(0, pages.length - historyPages);
      setLokiPages({
        ...lokiPages,
        pages: pages.slice(dropped),
        index: pages.length - dropped - 1,
        offset: lokiPages.offset + dropped,
      });
      showLoki(older);
    } catch (reason) {
      if (request === generation.current) setErrors({ [tr(en, "v27.kube.olderPage")]: String(reason) });
    } finally {
      if (request === generation.current) setBusy(false);
    }
  }

  return {
    result,
    retainedSources,
    errors,
    busy,
    searched,
    seen,
    appliedSource,
    lokiPages,
    page,
    filtersChanged,
    pageLoki,
    search,
    resetData,
    validWindow,
    canSearch,
    failedPairs,
    exactPage,
  };
}
