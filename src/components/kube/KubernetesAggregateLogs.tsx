import {
  Bot,
  CalendarClock,
  ChevronDown,
  ChevronUp,
  Copy,
  Database,
  Link2,
  RefreshCw,
  ScrollText,
  Search,
  Settings2,
  Share2,
  TriangleAlert,
  X,
} from "lucide-react";
import { useEffect, useId, useLayoutEffect, useMemo, useRef, useState } from "react";
import { askAiAboutKubeResource } from "../../lib/agent/askAi";
import { tr, useI18nStore } from "../../lib/i18n";
import { ipc } from "../../lib/ipc";
import {
  classifyLogSeverity,
  colorForLogSource,
  compileLogMatcher,
  findClosestLogIndex,
  matchesLogQuery,
  type LogSeverity,
} from "../../lib/kubeLogEnhance";
import type { SharedLogTarget } from "../../lib/kubeWorkspace";
import "../../styles/kube-m6.css";
import { Select } from "../Select";
import { KubeLogEventTimeline, type CorrelatedKubeEvent } from "./KubeLogEventTimeline";
import { maxIncidentTargets } from "./KubernetesIncidentHandoff";
import { atLogEnd, KubernetesLogExport, localInput } from "./KubernetesLogHistory";
import {
  KubernetesLogScrollbar,
  KubernetesLogWrap,
  KubernetesTextFindControls,
  useKubernetesLogScroll,
  useKubernetesTextFind,
} from "./KubernetesTextFind";
import {
  type AggregateProps,
  displayLogTime,
  field,
  historyLimit,
  liveLimit,
  type LogSource,
  lokiSourceKey,
  podSource,
  readStorage,
  retainedDays,
  retainedLogResult,
  sourceName,
  unique,
} from "./aggregateLogs/aggregateLogModel";
import { useAggregateLogData } from "./aggregateLogs/useAggregateLogData";
import { useAggregateLogSources } from "./aggregateLogs/useAggregateLogSources";
export {
  incidentLokiSource,
  logRows,
  mergeLogRows,
  type PeerLogQuery,
} from "./aggregateLogs/aggregateLogModel";

const fromMinutes = (minutes: number) => localInput(new Date(Date.now() - minutes * 60_000));

export function KubernetesAggregateLogs(props: AggregateProps) {
  const { profile, context, namespace, connectionId } = props.scope;
  return (
    <AggregateLogs
      key={JSON.stringify([
        profile,
        context,
        namespace,
        connectionId,
        props.expectedClusterUid,
        props.selection ?? props.target.uid,
        props.around,
        props.launchTime?.id,
      ])}
      {...props}
    />
  );
}

function AggregateLogs({
  scope,
  target,
  singlePod,
  selection,
  controller,
  clusterName,
  around,
  onClose,
  initialView,
  launchTime,
  archive,
  expectedClusterUid,
  connectionControl,
  peerQuery,
  onView,
  onIncident,
  visible = true,
}: AggregateProps) {
  const en = useI18nStore((s) => s.locale) === "en";
  const modeOptions = useMemo(
    () => [
      { value: "live", label: tr(en, "v27.kube.live") },
      { value: "retained", label: tr(en, "v27.kube.nodeRetained") },
      { value: "loki", label: tr(en, "v27.kube.longTermLoki") },
    ],
    [en],
  );
  const { context, namespace, profile, connectionId } = scope;
  const { name, uid } = target;
  const clusterUid = archive?.clusterUid ?? expectedClusterUid;
  const destination = [
    clusterName ?? context,
    namespace,
    selection && selection.length > 1
      ? en
        ? `${selection.length} Pods`
        : `${selection.length} 个 Pod`
      : name,
  ]
    .filter(Boolean)
    .join(" / ");
  const workload = !singlePod && !archive?.pod && !selection;
  const deployment = workload && !controller;
  const eventTime = around ? Date.parse(around) : NaN;
  const eventWindow = Number.isFinite(eventTime);
  const exactWindow = launchTime ?? initialView?.exactWindow;
  const sharedStart = exactWindow ? new Date(exactWindow.since) : undefined;
  const sharedEnd = exactWindow ? new Date(exactWindow.before) : undefined;
  const sharedFrom = sharedStart ? localInput(sharedStart) : undefined;
  const sharedTo = sharedEnd ? localInput(sharedEnd) : undefined;
  const [mode, setMode] = useState(() => {
    if (archive) return "loki";
    if (!launchTime || !sharedStart || !sharedEnd)
      return initialView?.mode ?? (eventWindow ? "retained" : "live");
    return (
      launchTime.mode ??
      (initialView?.mode === "loki" || +sharedEnd - +sharedStart > retainedDays * 86_400_000
        ? "loki"
        : "retained")
    );
  });
  const [revision, refresh] = useState(0);
  const [pod, setPod] = useState(launchTime?.filters ? "" : (initialView?.pod ?? ""));
  const [container, setContainer] = useState(launchTime?.filters?.container ?? initialView?.container ?? "");
  const [query, setQuery] = useState((launchTime ? launchTime.keyword : initialView?.query) ?? "");
  const [useRegex, setUseRegex] = useState(false);
  const [severityFilter, setSeverityFilter] = useState<"all" | "warn+" | "error">("all");
  const [timelineOpen, setTimelineOpen] = useState(false);
  const [focusedRowIndex, setFocusedRowIndex] = useState<number | null>(null);
  const [issueCursor, setIssueCursor] = useState(-1);
  const [jumpNotice, setJumpNotice] = useState("");
  const [connected, setConnected] = useState(initialView?.connected ?? true);
  const [follow, setFollow] = useState(initialView?.follow ?? true);
  const [previous, setPrevious] = useState(launchTime?.filters?.previous ?? initialView?.previous ?? false);
  const [from, setFrom] = useState(
    () =>
      sharedFrom ??
      initialView?.from ??
      (eventWindow ? localInput(new Date(eventTime - 300_000)) : fromMinutes(60)),
  );
  const [to, setTo] = useState(
    () =>
      sharedTo ??
      initialView?.to ??
      (eventWindow ? localInput(new Date(eventTime + 300_000)) : fromMinutes(0)),
  );
  const [includeKeyword, setIncludeKeyword] = useState(false);
  const [shareStatus, setShareStatus] = useState("");
  const [querySharedTime, setQuerySharedTime] = useState(!!launchTime || !!initialView?.searched);
  const autoSearched = useRef(!!initialView || !!launchTime);
  const [configOpen, setConfigOpen] = useState(false);
  const storageKey = lokiSourceKey(context, profile);
  const [source, setSource] = useState(() => initialView?.source ?? readStorage(storageKey));
  const [cluster, setCluster] = useState(() => initialView?.cluster ?? readStorage(`${storageKey}.cluster`));
  const [prefixedLabels, setPrefixedLabels] = useState(
    () => initialView?.prefixedLabels ?? readStorage(`${storageKey}.labels`) === "prefixed",
  );
  const start = sharedStart && from === sharedFrom ? sharedStart : new Date(from);
  const end = sharedEnd && to === sharedTo ? sharedEnd : new Date(to);
  const output = useRef<HTMLDivElement>(null);
  const rowRefs = useRef(new Map<number, HTMLTableRowElement>());
  const {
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
  } = useAggregateLogSources({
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
  });
  const {
    result: streamResult,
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
  } = useAggregateLogData({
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
    onSearchStart: () => setQuerySharedTime(false),
    onShowPage: () => {
      if (output.current) output.current.scrollTop = 0;
    },
  });
  useLayoutEffect(() => {
    onView?.({
      mode,
      pod,
      container,
      query,
      connected,
      follow,
      previous,
      from,
      to,
      source,
      cluster,
      prefixedLabels,
      searched: searched || querySharedTime,
      ...(exactWindow &&
        end > start && { exactWindow: { since: start.toISOString(), before: end.toISOString() } }),
    });
  }, [
    onView,
    mode,
    pod,
    container,
    query,
    connected,
    follow,
    previous,
    from,
    to,
    source,
    cluster,
    prefixedLabels,
    searched,
    querySharedTime,
    exactWindow,
    sharedFrom,
    sharedTo,
  ]);
  function reset(nextMode: string) {
    resetData();
    setMode(nextMode);
    setPod("");
    setContainer("");
    setFocusedRowIndex(null);
    setIssueCursor(-1);
    setJumpNotice("");
    setQuerySharedTime(false);
  }

  const effectiveRegex = mode !== "loki" && useRegex;
  const filterMatcher = useMemo(
    () => (mode === "loki" ? { regex: null, error: null } : compileLogMatcher(query, effectiveRegex)),
    [mode, query, effectiveRegex],
  );
  const result = useMemo(
    () =>
      mode === "retained" ? retainedLogResult(retainedSources, pod, container, filterMatcher) : streamResult,
    [mode, retainedSources, pod, container, filterMatcher, streamResult],
  );
  const baseRows = useMemo(() => {
    const filtered =
      mode !== "live"
        ? result.items
        : result.items.filter(
            (row) =>
              (!pod || podSource(row.pod, row.namespace) === pod) &&
              (!container || row.container === container) &&
              (filterMatcher.error ? true : matchesLogQuery(row.message, filterMatcher)),
          );
    return filtered.map((row) => ({ row, severity: classifyLogSeverity(row.message) }));
  }, [mode, result.items, pod, container, filterMatcher]);

  const severityCounts = useMemo(() => {
    let error = 0;
    let warn = 0;
    for (const item of baseRows) {
      if (item.severity === "error") error++;
      else if (item.severity === "warn") warn++;
    }
    return { error, warn, total: error + warn };
  }, [baseRows]);

  const shownEntries = useMemo(() => {
    if (severityFilter === "all") return baseRows;
    if (severityFilter === "error") return baseRows.filter((item) => item.severity === "error");
    return baseRows.filter((item) => item.severity === "error" || item.severity === "warn");
  }, [baseRows, severityFilter]);

  const shown = useMemo(() => shownEntries.map((item) => item.row), [shownEntries]);
  const issueIndices = useMemo(
    () =>
      shownEntries.flatMap((entry, idx) =>
        entry.severity === "error" || entry.severity === "warn" ? [idx] : [],
      ),
    [shownEntries],
  );

  function focusRowAt(targetIndex: number, notice = "") {
    setFocusedRowIndex(targetIndex);
    setJumpNotice(notice);
    if (mode === "live") setFollow(false);
    const el = rowRefs.current.get(targetIndex);
    el?.scrollIntoView?.({ block: "center", inline: "nearest" });
  }

  function jumpIssue(step: -1 | 1) {
    if (!issueIndices.length) return;
    const nextPos =
      issueCursor < 0
        ? step === 1
          ? 0
          : issueIndices.length - 1
        : (issueCursor + step + issueIndices.length) % issueIndices.length;
    setIssueCursor(nextPos);
    focusRowAt(issueIndices[nextPos]);
  }

  function jumpToEvent(ev: CorrelatedKubeEvent) {
    const idx = findClosestLogIndex(shown, ev.time);
    if (idx < 0) {
      setJumpNotice(tr(en, "v27.kube.logsAreEmptyCannotJump"));
      return;
    }
    focusRowAt(
      idx,
      en
        ? `Jumped to closest log for "${ev.reason}" (line ${idx + 1})`
        : `已定位至最接近「${ev.reason}」的日志（第 ${idx + 1} 行）`,
    );
  }

  const find = useKubernetesTextFind(useMemo(() => shown.map((row) => row.message).join("\n"), [shown]));
  const scroll = useKubernetesLogScroll(output, shown);
  const outputId = useId();
  useLayoutEffect(() => {
    if (mode === "live" && follow && !query.trim() && !find.open && output.current)
      output.current.scrollTop = output.current.scrollHeight;
  }, [follow, mode, query, result, find.open]);

  const podOptions = unique([
    ...(selection ?? currentPods).map((p) => podSource(p.name, selection ? p.namespace : undefined)),
    ...(mode === "loki" ? seen.pods : []),
    ...(mode === "live" ? result.items.map((row) => podSource(row.pod, row.namespace)) : []),
    pod,
  ]);
  const containers = unique([
    ...currentPods
      .filter((p) => !pod || podSource(p.name, selection ? p.namespace : undefined) === pod)
      .flatMap((p) => p.containers.map((c) => c.name)),
    ...matchingPods.flatMap((item) => item.containers ?? []),
    ...(mode === "loki" ? seen.containers : []),
    ...(mode === "live"
      ? result.items
          .filter((row) => !pod || podSource(row.pod, row.namespace) === pod)
          .map((row) => row.container)
      : []),
    container,
  ]);
  const all = (label: string, values: string[]) => [
    { value: "", label },
    ...values.map((value) => ({ value, label: value })),
  ];
  const incidentContainer =
    container || (singlePod?.containers.length === 1 ? singlePod.containers[0].name : "");
  const archivePage =
    mode === "loki" && !!selection && !container && matchingPods.some((item) => !item.containers);
  // shortcut: Loki discovers container names from the displayed result page, query another page to select older sources.
  const incidentSources: LogSource[] = selection
    ? matchingPods.flatMap((item) => {
        const names =
          mode === "loki"
            ? (item.containers ??
              (container
                ? [container]
                : exactPage
                  ? unique(
                      shown
                        .filter((row) => row.pod === item.name && row.namespace === item.namespace)
                        .map((row) => row.container),
                    )
                  : []))
            : pairs.filter((source) => item.uid === source.uid).map((source) => source.container);
        return names
          .filter((name) => !container || name === container)
          .map((name) => ({ name: item.name, uid: item.uid, namespace: item.namespace, container: name }));
      })
    : incidentContainer &&
        (archive?.pod || singlePod?.containers.some((item) => item.name === incidentContainer))
      ? [{ name, uid, namespace, container: incidentContainer }]
      : [];
  const canShareIncident =
    validWindow &&
    visible &&
    !busy &&
    (!selection || canSearch) &&
    (!archivePage || !!exactPage) &&
    incidentSources.length > 0 &&
    incidentSources.length <= maxIncidentTargets &&
    +end - +start <= retainedDays * 86_400_000;

  async function shareTime(copy?: "text" | "link" | "archive" | "peer") {
    if (selection || !validWindow || (mode !== "retained" && mode !== "loki")) return;
    try {
      const keyword = (copy === "peer" || includeKeyword ? query.trim() : "") || undefined;
      const resource: SharedLogTarget = controller
        ? { kind: "controller", controller, name, namespace }
        : { kind: workload ? "deployment" : "pod", name, namespace };
      const filters = { container, previous: mode === "retained" && previous };
      if (copy === "peer") {
        await peerQuery?.run({
          since: start.toISOString(),
          before: end.toISOString(),
          keyword,
          mode,
          target: resource,
          filters,
        });
        return;
      }
      if (copy) {
        let instance: { clusterUid: string; uid: string } | undefined;
        if (copy === "archive") {
          if (mode !== "loki" || !connectionId) return;
          const clusterUid = await ipc.kubeClusterUid({ ...scope, namespace: "" });
          if (archive && clusterUid !== archive.clusterUid)
            throw new Error(tr(en, "v27.kube.connectionSwitchedPleaseReopenThe"));
          instance = { clusterUid, uid };
        }
        const intent = {
          format: "conch.kubernetes.log-query",
          version: instance ? 2 : 1,
          since: start.toISOString(),
          before: end.toISOString(),
          keyword,
          mode,
          target: resource,
          filters,
          ...(instance && { archive: instance }),
        };
        let text = JSON.stringify(intent, null, copy === "text" ? 2 : undefined);
        if (copy !== "text") {
          const payload = btoa(String.fromCharCode(...new TextEncoder().encode(text)))
            .replace(/\+/g, "-")
            .replace(/\//g, "_")
            .replace(/=+$/, "");
          text = `conch://log-query/${payload}`;
        }
        await navigator.clipboard.writeText(text);
        if (instance) {
          setShareStatus(tr(en, "v27.kube.copiedInstanceArchiveLink"));
          return;
        }
        if (en) {
          const copied = copy === "link" ? "Copied log query link" : "Copied query parameters";
          setShareStatus(
            workload && pod
              ? `${copied}; recipients will query replicas of the target workload.`
              : `${copied}.`,
          );
        } else {
          const copied = copy === "link" ? "已复制日志查询链接" : "已复制查询条件";
          setShareStatus(workload && pod ? `${copied}，接收端会按目标工作负载查询副本。` : `${copied}。`);
        }
        return;
      }
      const sent = await ipc.kubeShareLogTime(
        start.toISOString(),
        end.toISOString(),
        keyword,
        mode,
        resource,
        filters,
      );
      if (keyword && sent) setIncludeKeyword(false);
      setShareStatus(
        sent
          ? en
            ? `${keyword ? "Time range and keyword" : "Time range"} sent to ${sent} ${sent === 1 ? "window" : "windows"}.`
            : `${keyword ? "时间范围和关键词" : "时间范围"}已发送到 ${sent} 个窗口。`
          : tr(en, "v27.kube.noOtherOpenKubernetesWindows"),
      );
    } catch (reason) {
      setShareStatus(String(reason));
    }
  }

  useEffect(() => {
    if (!querySharedTime || !canSearch || busy || mode === "live") return;
    void search();
  }, [querySharedTime, canSearch, busy, mode]);

  useEffect(() => {
    if (!eventWindow || autoSearched.current || mode !== "retained" || !canSearch || busy) return;
    const timer = setTimeout(() => {
      autoSearched.current = true;
      void search();
    }, 0);
    return () => clearTimeout(timer);
  }, [eventWindow, mode, canSearch, busy, pairKey, previous, from, to]);

  const errorEntries = Object.entries(mode === "loki" ? errors : { ...selectionErrors, ...errors });
  const emptyText = busy
    ? tr(en, "v27.kube.queryingLogs")
    : shown.length
      ? ""
      : searched || result.items.length
        ? tr(en, "v27.kube.noMatchingLogs")
        : mode === "live"
          ? reading
            ? tr(en, "v27.kube.loadingRelatedPods")
            : pairs.length
              ? tr(en, "v27.kube.waitingForLogs")
              : tr(en, "v27.kube.noMatchingContainers")
          : tr(en, "v27.kube.chooseATimeRangeAnd");
  let lineOffset = 0;
  return (
    <section
      onKeyDown={find.onKeyDown}
      aria-label={
        selection
          ? tr(en, "v27.kube.selectedPodLogs")
          : controller
            ? tr(en, "v27.kube.controllerLogs")
            : deployment
              ? tr(en, "v27.kube.deploymentLogs")
              : tr(en, "v27.kube.podAggregateLogs")
      }
      className="flex h-full min-h-0 flex-col bg-panel text-xs"
    >
      <header className="flex shrink-0 flex-wrap items-center gap-2 border-b border-edge bg-sidebar px-3 py-1.5">
        <ScrollText size={15} className="shrink-0 text-accent" />
        <span className="min-w-0 flex-1 truncate font-semibold" title={destination}>
          {destination}
        </span>
        {archive ? (
          <span className="text-accent" title={uid}>
            {tr(en, "v27.kube.instanceArchiveLoki")}
          </span>
        ) : (
          <Select
            aria-label={tr(en, "v27.kube.logMode")}
            disabled={!visible}
            value={mode}
            options={modeOptions}
            onValueChange={reset}
          />
        )}
        {mode === "live" && (
          <button type="button" className="toolbar-button" onClick={() => setConnected((value) => !value)}>
            {connected ? tr(en, "v27.kube.pause") : tr(en, "v27.kube.resume")}
          </button>
        )}
        {mode === "loki" && (
          <button
            type="button"
            className="toolbar-button"
            aria-label={tr(en, "v27.kube.configureLoki")}
            title={tr(en, "v27.kube.configureLoki")}
            aria-expanded={configOpen}
            onClick={() => setConfigOpen((value) => !value)}
          >
            <Settings2 size={15} />
          </button>
        )}
        <button
          type="button"
          className="toolbar-button text-accent"
          title={tr(en, "v27.kube.openAgentWithSelectedLogs")}
          onClick={() => {
            const picked = window.getSelection?.()?.toString().trim() ?? "";
            const snippet =
              picked ||
              shown
                .slice(-60)
                .map((r) => `[${r.pod}/${r.container}] ${r.message}`)
                .join("\n");
            askAiAboutKubeResource({
              scope,
              clusterName,
              kind: singlePod ? "pod" : (controller ?? "deployment"),
              name: target.name,
              namespace: scope.namespace,
              selection: snippet.slice(0, 7500) || undefined,
            });
          }}
        >
          <Bot size={14} aria-hidden="true" />
          {tr(en, "v27.kube.askAi")}
        </button>
        <button
          type="button"
          className="toolbar-button"
          aria-label={tr(en, "v27.kube.refreshLogSources")}
          title={tr(en, "v27.kube.refreshLogSources")}
          onClick={() => refresh((value) => value + 1)}
        >
          <RefreshCw size={14} />
        </button>
        {connectionControl}
        <button
          type="button"
          className="toolbar-button"
          aria-label={tr(en, "v27.kube.closeToolPanel")}
          onClick={onClose}
        >
          <X size={14} />
        </button>
      </header>
      <div className="max-h-[55%] shrink-0 overflow-auto border-b border-edge bg-sidebar">
        <form
          className="grid gap-2 px-3 py-2"
          onSubmit={(event) => {
            event.preventDefault();
            if (mode !== "live") void search();
          }}
        >
          <div className="flex flex-wrap items-center gap-2">
            {(selection || workload) && (
              <Select
                aria-label={
                  selection
                    ? tr(en, "v27.kube.selectedPodSource")
                    : controller
                      ? tr(en, "v27.kube.controllerPod")
                      : tr(en, "v27.kube.deploymentReplica")
                }
                disabled={!visible}
                className="max-w-48"
                searchLabel={tr(en, "v27.kube.searchPods")}
                options={all(
                  selection ? tr(en, "v27.kube.allSelectedPods") : tr(en, "v27.kube.allReplicas"),
                  podOptions,
                )}
                value={pod}
                onValueChange={(value) => {
                  setPod(value);
                  setContainer("");
                  setFocusedRowIndex(null);
                  setIssueCursor(-1);
                  setJumpNotice("");
                }}
              />
            )}
            <Select
              aria-label={tr(en, "v27.kube.aggregateLogContainer")}
              disabled={!visible}
              className="max-w-40"
              searchLabel={tr(en, "v27.kube.searchContainers")}
              options={all(tr(en, "v27.kube.allContainers"), containers)}
              value={container}
              onValueChange={(value) => {
                setContainer(value);
                setFocusedRowIndex(null);
                setIssueCursor(-1);
                setJumpNotice("");
              }}
            />
            <div className="flex min-w-0 flex-1 items-center gap-1">
              <input
                className={`${field} w-36 flex-1 ${filterMatcher.error ? "border-danger" : ""}`}
                type="search"
                aria-label={tr(en, "v27.kube.filterAggregateLogs")}
                placeholder={
                  effectiveRegex ? tr(en, "v27.kube.regexFilterLogs") : tr(en, "v27.kube.searchLogContent")
                }
                maxLength={150}
                value={query}
                onChange={(event) => {
                  setQuery(event.target.value);
                  setIncludeKeyword(false);
                  setFocusedRowIndex(null);
                  setIssueCursor(-1);
                }}
              />
              <button
                type="button"
                disabled={mode === "loki"}
                className={`toolbar-button shrink-0 font-mono text-[11px] ${effectiveRegex ? "bg-accent/15 text-accent" : ""}`}
                aria-label={tr(en, "v27.kube.regexFilter")}
                aria-pressed={effectiveRegex}
                title={
                  mode === "loki"
                    ? tr(en, "v27.kube.lokiSupportsLiteralKeywordQueries")
                    : tr(en, "v27.kube.toggleKeywordRegexFilter")
                }
                onClick={() => {
                  setUseRegex((v) => !v);
                  setFocusedRowIndex(null);
                  setIssueCursor(-1);
                }}
              >
                .*
              </button>
            </div>
            {mode === "live" && (
              <label className="flex items-center gap-1.5 text-weak">
                <input
                  type="checkbox"
                  disabled={find.open}
                  checked={follow && !find.open}
                  onChange={(event) => setFollow(event.target.checked)}
                />
                {tr(en, "v27.kube.followTail")}
              </label>
            )}
            {mode === "retained" && (
              <label className="flex items-center gap-1.5 text-weak">
                <input
                  type="checkbox"
                  checked={previous}
                  onChange={(event) => setPrevious(event.target.checked)}
                />
                {tr(en, "v27.kube.previousContainer")}
              </label>
            )}
            <button
              type="button"
              className={`toolbar-button ${timelineOpen ? "bg-accent/15 text-accent" : ""}`}
              aria-pressed={timelineOpen}
              title={tr(en, "v27.kube.correlatedKubernetesEventsTimelineClick")}
              onClick={() => setTimelineOpen((v) => !v)}
            >
              <CalendarClock size={14} aria-hidden="true" />
              {tr(en, "v27.kube.eventsTimeline")}
            </button>
            <KubernetesLogExport
              target={selection ? "selected-pods" : name}
              container="aggregate"
              content={shown
                .map(
                  (row) =>
                    `${row.time} [${podSource(row.pod, row.namespace)}/${row.container || "—"}] ${row.message}`,
                )
                .join("\n")}
            />
          </div>
          {filterMatcher.error && (
            <p role="alert" className="flex items-center gap-1.5 text-[11px] text-danger">
              <TriangleAlert size={12} aria-hidden="true" />
              {en ? `Invalid regex: ${filterMatcher.error}` : `正则表达式无效：${filterMatcher.error}`}
            </p>
          )}
          {mode === "loki" && (
            <div className="flex flex-wrap items-center gap-2 text-weak">
              <Database size={14} aria-hidden="true" />
              {discovered.length > 0 && (
                <Select
                  aria-label={tr(en, "v27.kube.lokiLogService")}
                  disabled={!visible}
                  className="max-w-72"
                  value={source}
                  options={unique([...discovered.map(sourceName), source]).map((value) => ({
                    label: value,
                    value,
                  }))}
                  onValueChange={setSource}
                />
              )}
              {(!discovered.length || configOpen) && (
                <input
                  className={`${field} w-52`}
                  aria-label={tr(en, "v27.kube.lokiServiceAddress")}
                  placeholder={tr(en, "v27.kube.namespaceServicePort")}
                  value={source}
                  onChange={(event) => setSource(event.target.value)}
                />
              )}
              {configOpen && (
                <>
                  <input
                    className={`${field} w-40`}
                    aria-label={tr(en, "v27.kube.lokiClusterLabel")}
                    placeholder={tr(en, "v27.kube.clusterLabelOptional")}
                    value={cluster}
                    onChange={(event) => setCluster(event.target.value)}
                  />
                  <label className="flex items-center gap-1.5">
                    <input
                      type="checkbox"
                      checked={prefixedLabels}
                      onChange={(event) => setPrefixedLabels(event.target.checked)}
                    />
                    {tr(en, "v27.kube.useKubernetesLabels")}
                  </label>
                </>
              )}
              {!discovered.length && (
                <span title={serviceError}>{tr(en, "v27.kube.enterAnExistingLokiService")}</span>
              )}
              {controller && (
                <span title={tr(en, "v27.kube.matchesDeletedReplicasViaCollector")}>
                  {tr(en, "v27.kube.requiresCollectorLabelConchWorkload")}
                </span>
              )}
              {selection && <span>{tr(en, "v27.kube.queriesByOriginalPodUid")}</span>}
            </div>
          )}
          {mode !== "live" && (
            <div className="flex flex-wrap items-center gap-2">
              <Select
                aria-label={tr(en, "v27.kube.logTimePreset")}
                disabled={!visible}
                value=""
                options={[
                  { value: "", label: tr(en, "v27.kube.timeRange") },
                  ...(en
                    ? [
                        [15, "Last 15 minutes"],
                        [60, "Last 1 hour"],
                        [1440, "Last 24 hours"],
                        [10080, "Last 7 days"],
                        [43200, "Last 30 days"],
                      ]
                    : [
                        [15, "最近 15 分钟"],
                        [60, "最近 1 小时"],
                        [1440, "最近 24 小时"],
                        [10080, "最近 7 天"],
                        [43200, "最近 30 天"],
                      ]
                  ).map(([value, label]) => ({ value: String(value), label: String(label) })),
                ]}
                onValueChange={(value) => {
                  if (value) {
                    setFrom(fromMinutes(Number(value)));
                    setTo(fromMinutes(0));
                  }
                }}
              />
              <input
                className={field}
                type="datetime-local"
                aria-label={tr(en, "v27.kube.startTime")}
                step="1"
                value={from}
                onChange={(event) => setFrom(event.target.value)}
                required
              />
              <span className="text-weak">{tr(en, "v27.kube.to")}</span>
              <input
                className={field}
                type="datetime-local"
                aria-label={tr(en, "v27.kube.endTime")}
                step="1"
                value={to}
                onChange={(event) => setTo(event.target.value)}
                required
              />
              <button type="submit" className="toolbar-button text-accent" disabled={busy || !canSearch}>
                <Search size={14} />
                {tr(en, "v27.kube.queryLogs")}
              </button>
              {!archive && !selection && (
                <>
                  {peerQuery && !effectiveRegex && severityFilter === "all" && !pod && (
                    <button
                      type="button"
                      className="toolbar-button"
                      disabled={busy || !validWindow}
                      title={
                        en
                          ? `Find ${namespace}/${name} in ${peerQuery.label} using this time range, keyword and container`
                          : `在 ${peerQuery.label} 查询 ${namespace}/${name}，沿用此时段、关键词和容器`
                      }
                      onClick={() => void shareTime("peer")}
                    >
                      {en ? `Query in ${peerQuery.label}` : `在 ${peerQuery.label} 查询`}
                    </button>
                  )}
                  <button
                    type="button"
                    className="toolbar-button"
                    disabled={!validWindow}
                    title={tr(en, "v27.kube.sendTimeRangeAndResource")}
                    onClick={() => void shareTime()}
                  >
                    <Share2 size={14} aria-hidden="true" />
                    {tr(en, "v27.kube.shareTimeRange")}
                  </button>
                  <button
                    type="button"
                    className="toolbar-button"
                    disabled={!validWindow}
                    title={tr(en, "v27.kube.copyQueryParametersToImport")}
                    onClick={() => void shareTime("text")}
                  >
                    <Copy size={14} aria-hidden="true" />
                    {tr(en, "v27.kube.copyQuery")}
                  </button>
                  <button
                    type="button"
                    className="toolbar-button"
                    disabled={!validWindow}
                    title={tr(en, "v27.kube.copyLogQueryLinkThat")}
                    onClick={() => void shareTime("link")}
                  >
                    <Link2 size={14} aria-hidden="true" />
                    {tr(en, "v27.kube.copyQueryLink")}
                  </button>
                </>
              )}
              {mode === "loki" && connectionId && !selection && (
                <button
                  type="button"
                  className="toolbar-button"
                  disabled={!validWindow}
                  title={tr(en, "v27.kube.queryArchiveByOriginalCluster")}
                  onClick={() => void shareTime("archive")}
                >
                  <Link2 size={14} aria-hidden="true" />
                  {tr(en, "v27.kube.copyArchiveLink")}
                </button>
              )}
              {(singlePod || archive?.pod || selection) && onIncident && (
                <button
                  type="button"
                  className="toolbar-button"
                  disabled={!canShareIncident}
                  title={
                    canShareIncident
                      ? tr(en, "v27.kube.publishTheseLogSourcesTo")
                      : archivePage && !exactPage
                        ? tr(en, "v27.kube.queryLokiLogsFirstBefore")
                        : selection
                          ? en
                            ? `Select 1 to ${maxIncidentTargets} log sources within a 31-day window`
                            : `选择 1 到 ${maxIncidentTargets} 个日志来源，时段最多 31 天`
                          : tr(en, "v27.kube.selectAContainerAndA")
                  }
                  onClick={() =>
                    onIncident(
                      {
                        mode: mode === "loki" ? "loki" : "retained",
                        since: start.toISOString(),
                        before: end.toISOString(),
                        previous: mode === "retained" && previous,
                        keyword: selection || includeKeyword ? query.trim() || undefined : undefined,
                      },
                      incidentSources,
                    )
                  }
                >
                  <Share2 size={14} aria-hidden="true" />
                  {canShareIncident && selection
                    ? archivePage
                      ? en
                        ? `Handoff ${incidentSources.length} Page Sources`
                        : `交接本页 ${incidentSources.length} 项日志来源`
                      : en
                        ? `Handoff ${incidentSources.length} Log Queries`
                        : `交接 ${incidentSources.length} 项日志查询`
                    : selection
                      ? tr(en, "v27.kube.handoffSelectedLogs")
                      : tr(en, "v27.kube.handoffQuery")}
                </button>
              )}
              {!!query.trim() && !selection && (
                <label className="flex items-center gap-1.5 text-weak">
                  <input
                    type="checkbox"
                    checked={includeKeyword}
                    onChange={(event) => setIncludeKeyword(event.target.checked)}
                  />
                  {tr(en, "v27.kube.includeKeyword")}
                </label>
              )}
              {!validWindow && (
                <span className="text-warn">
                  {en
                    ? `Max query window is ${mode === "loki" ? 90 : retainedDays} days. Check start and end times.`
                    : `最多查询 ${mode === "loki" ? 90 : retainedDays} 天，请检查开始和结束时间。`}
                </span>
              )}
            </div>
          )}
        </form>
        <div className="flex flex-wrap items-center gap-x-3 gap-y-1 border-t border-edge px-3 py-1.5 text-weak">
          <KubernetesTextFindControls find={find} label={tr(en, "v27.kube.findInLogs")} />
          <KubernetesLogWrap scroll={scroll} />
          <div
            role="group"
            aria-label={tr(en, "v27.kube.logSeverityFilter")}
            className="flex items-center gap-1"
          >
            <button
              type="button"
              className={`toolbar-button text-[11px] ${severityFilter === "all" ? "bg-accent/15 text-accent" : ""}`}
              aria-pressed={severityFilter === "all"}
              onClick={() => {
                setSeverityFilter("all");
                setFocusedRowIndex(null);
                setIssueCursor(-1);
              }}
            >
              {tr(en, "v27.kube.all")}
            </button>
            <button
              type="button"
              className={`toolbar-button text-[11px] ${severityFilter === "warn+" ? "bg-warn/20 text-warn" : ""}`}
              aria-pressed={severityFilter === "warn+"}
              onClick={() => {
                setSeverityFilter("warn+");
                setFocusedRowIndex(null);
                setIssueCursor(-1);
              }}
            >
              WARN+
              {severityCounts.total > 0 && (
                <span className="ml-0.5 rounded bg-warn/20 px-1 tabular-nums text-warn">
                  {severityCounts.total}
                </span>
              )}
            </button>
            <button
              type="button"
              className={`toolbar-button text-[11px] ${severityFilter === "error" ? "bg-danger/20 text-danger" : ""}`}
              aria-pressed={severityFilter === "error"}
              onClick={() => {
                setSeverityFilter("error");
                setFocusedRowIndex(null);
                setIssueCursor(-1);
              }}
            >
              ERROR
              {severityCounts.error > 0 && (
                <span className="ml-0.5 rounded bg-danger/20 px-1 tabular-nums text-danger">
                  {severityCounts.error}
                </span>
              )}
            </button>
          </div>
          <div
            role="group"
            aria-label={tr(en, "v27.kube.jumpToIssueLogs")}
            className="flex items-center gap-0.5"
          >
            <button
              type="button"
              className="toolbar-button"
              aria-label={tr(en, "v27.kube.previousIssueLog")}
              title={tr(en, "v27.kube.jumpToPreviousErrorWarn")}
              disabled={!issueIndices.length}
              onClick={() => jumpIssue(-1)}
            >
              <ChevronUp size={13} aria-hidden="true" />
            </button>
            <span
              className="px-1 text-[11px] tabular-nums text-weak"
              title={tr(en, "v27.kube.currentIssueLogPosition")}
            >
              {issueIndices.length
                ? `${issueCursor >= 0 ? (issueCursor % issueIndices.length) + 1 : 0}/${issueIndices.length}`
                : "0/0"}
            </span>
            <button
              type="button"
              className="toolbar-button"
              aria-label={tr(en, "v27.kube.nextIssueLog")}
              title={tr(en, "v27.kube.jumpToNextErrorWarn")}
              disabled={!issueIndices.length}
              onClick={() => jumpIssue(1)}
            >
              <ChevronDown size={13} aria-hidden="true" />
            </button>
          </div>
          <span className="tabular-nums">
            {en
              ? `${shown.length} ${shown.length === 1 ? "line" : "lines"}${mode !== "loki" ? ` · ${pairs.length} container ${pairs.length === 1 ? "source" : "sources"}` : ""}`
              : `${shown.length} 行${mode !== "loki" ? ` · ${pairs.length} 个容器来源` : ""}`}
          </span>
          {jumpNotice && (
            <span role="status" className="text-accent">
              {jumpNotice}
            </span>
          )}
          {shareStatus && <span role="status">{shareStatus}</span>}
          {mode === "retained" && <span>{tr(en, "v27.kube.nodeRetainedLocalTimezone")}</span>}
          {eventWindow && (
            <span title={around}>
              {en ? `Event at ${displayLogTime(around!)}` : `事件发生于 ${displayLogTime(around!)}`}
            </span>
          )}
          {mode === "loki" && (
            <span>
              {en
                ? `${appliedSource || "Retained by Loki"} · Local timezone`
                : `${appliedSource || "由 Loki 保留"} · 本机时区`}
            </span>
          )}
          {mode === "loki" && page && lokiPages && (
            <>
              <span className="tabular-nums">
                {en
                  ? `Page ${lokiPages.offset + lokiPages.index + 1}`
                  : `第 ${lokiPages.offset + lokiPages.index + 1} 页`}
              </span>
              <button
                type="button"
                className="toolbar-button"
                onClick={() => void pageLoki(-1)}
                disabled={busy || filtersChanged || !lokiPages?.index}
              >
                {tr(en, "v27.kube.newerLogs")}
              </button>
              <button
                type="button"
                className="toolbar-button"
                onClick={() => void pageLoki(1)}
                disabled={busy || filtersChanged || !page.olderThan}
              >
                {tr(en, "v27.kube.olderLogs")}
              </button>
              {filtersChanged && <span>{tr(en, "v27.kube.filtersChangedQueryAgainTo")}</span>}
              {page.blocked && <span className="text-warn">{tr(en, "v27.kube.logsAtTheSameTimestamp")}</span>}
            </>
          )}
          {result.limited && (
            <span className="text-warn">{tr(en, "v27.kube.localDisplayLimitReachedNarrow")}</span>
          )}
          {mode !== "loki" && (podsLimited || podError) && (
            <span className="text-warn" title={podError}>
              {podError
                ? tr(en, "v27.kube.failedToLoadReplicas")
                : tr(en, "v27.kube.replicaListLimitReached")}
            </span>
          )}
          {mode !== "loki" && pairs.length > (mode === "live" ? liveLimit : historyLimit) && (
            <span className="text-warn">
              {en
                ? `Narrow down by replica or container to ${mode === "live" ? liveLimit : historyLimit} sources.`
                : `请按副本或容器缩小到 ${mode === "live" ? liveLimit : historyLimit} 个来源。`}
            </span>
          )}
          {mode === "retained" && launchTime?.filters && !reading && !podError && !pairs.length && (
            <span className="text-warn">{tr(en, "v27.kube.targetResourceHasNoSources")}</span>
          )}
          {!!failedPairs.length && (
            <button
              type="button"
              className="toolbar-button"
              disabled={busy || !visible}
              onClick={() => void search(true)}
            >
              <RefreshCw size={14} aria-hidden="true" />
              {en
                ? `Retry ${failedPairs.length} failed ${failedPairs.length === 1 ? "source" : "sources"}`
                : `重试 ${failedPairs.length} 项失败来源`}
            </button>
          )}
          {errorEntries.length > 0 && (
            <details className="min-w-0">
              <summary className="cursor-pointer text-warn">
                {en
                  ? `${errorEntries.length} source ${errorEntries.length === 1 ? "notice" : "notices"}`
                  : `${errorEntries.length} 项来源提示`}
              </summary>
              <ul className="mt-1 max-h-24 overflow-auto break-words">
                {errorEntries.map(([key, reason]) => (
                  <li key={key}>
                    {key} · {reason}
                  </li>
                ))}
              </ul>
            </details>
          )}
        </div>
      </div>
      {timelineOpen && (
        <KubeLogEventTimeline
          scope={scope}
          target={target}
          singlePod={singlePod}
          scopePods={scopePods}
          onJump={jumpToEvent}
          onClose={() => setTimelineOpen(false)}
        />
      )}
      <KubernetesLogScrollbar scroll={scroll} controls={outputId} />
      <div
        ref={output}
        id={outputId}
        tabIndex={0}
        aria-label={tr(en, "v27.kube.aggregateLogContent")}
        onScroll={(event) => {
          if (!scroll.wrap) scroll.syncHorizontalScroll();
          if (mode === "live" && !query.trim() && !find.open && event.currentTarget.clientHeight)
            setFollow(atLogEnd(event.currentTarget));
        }}
        className="kube-log-scroll min-h-0 min-w-0 flex-1 overflow-auto overscroll-contain"
      >
        {emptyText && (
          <p className="p-3 text-weak" role="status">
            {emptyText}
          </p>
        )}
        {shown.length > 0 && (
          <table
            className={`kube-aggregate-log-table text-left font-mono ${scroll.wrap ? "w-full table-fixed" : "w-max min-w-full table-auto"}`}
          >
            <colgroup>
              <col className="w-[9.5rem]" />
              <col className={scroll.wrap ? "w-1/4" : "w-56"} />
              <col />
            </colgroup>
            <thead className="sticky top-0 bg-sidebar text-weak">
              <tr>
                <th scope="col">{tr(en, "v27.kube.time")}</th>
                <th scope="col">{tr(en, "v27.kube.podContainer")}</th>
                <th scope="col">{tr(en, "v27.kube.log")}</th>
              </tr>
            </thead>
            <tbody>
              {shownEntries.map(({ row, severity }, index) => {
                const offset = lineOffset;
                lineOffset += row.message.length + 1;
                const podLabel = podSource(row.pod, row.namespace);
                const sourceColor = colorForLogSource(podLabel, row.container);
                const severityClass: Record<LogSeverity, string> = {
                  error: "kube-log-row-error",
                  warn: "kube-log-row-warn",
                  normal: "",
                };
                const rowClass = [
                  severityClass[severity],
                  focusedRowIndex === index ? "kube-log-row-focused" : "",
                ]
                  .filter(Boolean)
                  .join(" ");
                const extraHighlight =
                  query.trim() && !filterMatcher.error ? { query, useRegex: effectiveRegex } : undefined;
                return (
                  <tr
                    key={`${row.time}/${podLabel}/${row.container}/${index}`}
                    ref={(el) => {
                      if (el) rowRefs.current.set(index, el);
                      else rowRefs.current.delete(index);
                    }}
                    data-severity={severity}
                    data-focused={focusedRowIndex === index ? "true" : undefined}
                    className={rowClass || undefined}
                  >
                    <td className="whitespace-nowrap tabular-nums text-weak" title={row.time}>
                      <span className="inline-flex items-center gap-1.5">
                        <time dateTime={row.time}>{displayLogTime(row.time)}</time>
                        {severity === "error" && (
                          <span className="rounded bg-danger/20 px-1 text-[10px] font-semibold text-danger">
                            ERR
                          </span>
                        )}
                        {severity === "warn" && (
                          <span className="rounded bg-warn/20 px-1 text-[10px] font-semibold text-warn">
                            WARN
                          </span>
                        )}
                      </span>
                    </td>
                    <td className="break-all">
                      <div className={`flex items-start gap-1.5 ${scroll.wrap ? "" : "max-w-56"}`}>
                        <span
                          className="mt-1.5 h-2 w-2 shrink-0 rounded-full"
                          aria-hidden="true"
                          style={{ backgroundColor: sourceColor }}
                        />
                        <div className="min-w-0">
                          <span style={{ color: sourceColor }}>{podLabel}</span>
                          {row.container && <span className="text-weak"> / {row.container}</span>}
                          {row.targetUidVerified === false && (
                            <span
                              className="ml-2 whitespace-nowrap text-warn"
                              title={
                                deployment
                                  ? tr(en, "v27.kube.collectorDidNotProvideDeployment")
                                  : tr(en, "v27.kube.collectorDidNotProvidePod")
                              }
                            >
                              {tr(en, "v27.kube.uidUnverified")}
                            </span>
                          )}
                        </div>
                      </div>
                    </td>
                    <td
                      className={`select-text ${scroll.wrap ? "whitespace-pre-wrap [overflow-wrap:anywhere]" : "whitespace-pre"}`}
                    >
                      <span className="kube-log-msg">
                        {find.highlight(row.message, offset, extraHighlight)}
                      </span>
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        )}
      </div>
    </section>
  );
}
