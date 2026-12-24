import type { ReactNode } from "react";
import { tr, useI18nStore } from "../../../lib/i18n";
import { ipc } from "../../../lib/ipc";
import type {
  KubeLogController,
  KubeLogPod,
  KubeLogRow,
  KubeLokiQuery,
  KubeMetricSource,
  KubePod,
  KubePodLink,
  KubePodRef,
  KubeScope,
} from "../../../lib/kube";
import type {
  KubeLogArchive,
  KubeLogPreferences,
  SharedLogTarget,
  SharedLogTime,
} from "../../../lib/kubeWorkspace";
import { matchesLogQuery, type CompiledLogMatcher } from "../../../lib/kubeLogEnhance";
import type { IncidentLogQuery } from "../KubernetesIncidentHandoff";

export const liveLimit = 12;
export const historyLimit = 24;
export const cursorLimit = 48;
export const lineLimit = 2_000;
export const characterLimit = 330_000;
export const podSource = (name: string, namespace?: string) => (namespace ? `${namespace}/${name}` : name);
export const logRowSize = (row: KubeLogRow) =>
  row.time.length + podSource(row.pod, row.namespace).length + row.container.length + row.message.length + 10;
export const logClock = new Intl.DateTimeFormat([], {
  month: "2-digit",
  day: "2-digit",
  hour: "2-digit",
  minute: "2-digit",
  second: "2-digit",
  hour12: false,
});
export function displayLogTime(time: string) {
  const stamp = Date.parse(time);
  return Number.isFinite(stamp) ? logClock.format(stamp) : time;
}
export const field = "min-w-0 rounded border border-edge bg-raised px-2 py-1";
export const unique = (items: string[]) => [...new Set(items)].filter(Boolean).sort();
export const sourceName = (source: KubeMetricSource) => `${source.namespace}/${source.name}:${source.port}`;
export const servicePattern =
  /^([a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?)\/([a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?):([1-9]\d{0,4})$/;
export function service(value: string): KubeMetricSource | undefined {
  const match = value.trim().match(servicePattern);
  if (match && Number(match[3]) > 0 && Number(match[3]) <= 65535) {
    return { namespace: match[1], name: match[2], port: Number(match[3]) };
  }
}

export function logRows(
  text: string,
  pod: string,
  container: string,
  namespace?: string,
  matcher?: CompiledLogMatcher,
): KubeLogRow[] {
  const rows: KubeLogRow[] = [];
  for (const line of text.split("\n")) {
    const space = line.indexOf(" ");
    if (space < 1) continue;
    const message = line.slice(space + 1).replace(/\r$/, "");
    if (matcher?.regex && !matchesLogQuery(message, matcher)) continue;
    const time = line.slice(0, space);
    if (Number.isFinite(Date.parse(time)))
      rows.push({ time, pod, ...(namespace && { namespace }), container, message });
  }
  return rows;
}

export type RetainedSource = {
  name: string;
  namespace?: string;
  container: string;
  text: string;
  limited: boolean;
};

export function retainedLogResult(
  sources: RetainedSource[],
  pod: string,
  container: string,
  matcher: CompiledLogMatcher,
): LogResult {
  let result = empty;
  for (const source of sources) {
    if (
      (pod && podSource(source.name, source.namespace) !== pod) ||
      (container && source.container !== container)
    )
      continue;
    const rows = logRows(source.text, source.name, source.container, source.namespace, matcher);
    const merged = rows.length ? mergeLogRows([...result.items, ...rows]) : result;
    result = { items: merged.items, limited: result.limited || merged.limited || source.limited };
  }
  return result;
}

export function sortTime(row: KubeLogRow) {
  const fraction = (row.time.match(/\.(\d+)/)?.[1] ?? "").padEnd(9, "0");
  return { row, ms: Date.parse(row.time), nanos: Number(fraction.slice(3, 9)) };
}

export function mergeLogRows(items: KubeLogRow[], limit = lineLimit) {
  const ordered = items.map(sortTime).sort((a, b) => a.ms - b.ms || a.nanos - b.nanos);
  let size = 0;
  let start = ordered.length;
  // Keep the visible result within the native export's 1 MiB UTF-8 limit.
  while (start > 0 && ordered.length - start < limit) {
    const { row } = ordered[start - 1];
    size += logRowSize(row);
    if (size > characterLimit) break;
    start--;
  }
  return { items: ordered.slice(start).map((item) => item.row), limited: start > 0 };
}

export type LogResult = { items: KubeLogRow[]; limited: boolean };
export type LokiPage = Awaited<ReturnType<typeof ipc.kubeLokiLogs>>;
export type LokiPosition = { query: KubeLokiQuery; pages: LokiPage[]; index: number; offset: number };
export const historyPages = 8;
export const retainedDays = 31;
export const empty: LogResult = { items: [], limited: false };
export const emptyBatch = () => ({ items: [] as KubeLogRow[], limited: false, size: 0 });
export const readStorage = (key: string) => {
  try {
    return localStorage.getItem(key) ?? "";
  } catch {
    return "";
  }
};
export const lokiSourceKey = (context: string, profile?: string) =>
  `conch.kube.loki.${JSON.stringify([profile, context])}`;

export async function incidentLokiSource(scope: KubeScope) {
  const key = lokiSourceKey(scope.context, scope.profile);
  const source = service(readStorage(key)) ?? (await ipc.kubeLokiSources(scope))[0];
  if (!source) {
    const en = useI18nStore.getState().locale === "en";
    throw new Error(tr(en, "v27.kube.noAvailableLokiServiceFound"));
  }
  return {
    source,
    cluster: readStorage(`${key}.cluster`).trim(),
    prefixedLabels: readStorage(`${key}.labels`) === "prefixed",
  };
}
export type LogSource = KubePodLink & { container: string };
export type LogStreamSource = Omit<LogSource, "namespace"> & { namespace?: string };
export const sourceLabel = ({
  name,
  namespace,
  container,
}: {
  name: string;
  namespace?: string;
  container: string;
}) => `${podSource(name, namespace)} / ${container}`;
export type PeerLogQuery = {
  label: string;
  run: (
    query: Pick<SharedLogTime, "since" | "before" | "keyword" | "filters"> & {
      mode: "retained" | "loki";
      target: SharedLogTarget;
    },
  ) => Promise<void>;
};
export type AggregateProps = {
  scope: KubeScope;
  target: KubePodRef;
  singlePod?: KubePod;
  selection?: KubeLogPod[];
  controller?: KubeLogController;
  clusterName?: string;
  around?: string;
  onClose: () => void;
  visible?: boolean;
  initialView?: KubeLogPreferences;
  launchTime?: SharedLogTime;
  archive?: KubeLogArchive;
  onView?: (view: KubeLogPreferences) => void;
  expectedClusterUid?: string;
  connectionControl?: ReactNode;
  peerQuery?: PeerLogQuery;
  onIncident?: (query: IncidentLogQuery, sources: LogSource[]) => void;
};
export type LiveStream = { stop: () => void; ended: boolean; revision: number };
