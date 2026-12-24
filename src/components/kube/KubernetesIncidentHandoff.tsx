import { useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { ClipboardCopy, FileClock, RefreshCw } from "lucide-react";
import { ipc } from "../../lib/ipc";
import { useDialog } from "../../lib/useDialog";
import { localInput } from "./KubernetesLogHistory";
import { KubernetesSearchableLog } from "./KubernetesTextFind";
import { Select } from "../Select";
import { HistoryChart } from "./KubernetesMetricHistory";
import { KubernetesIncidentReviews, type IncidentReviewPage } from "./KubernetesIncidentReviews";
import type { KubeHistory, KubeLogPod, KubeScope } from "../../lib/kube";
import type { SharedLogMode } from "../../lib/kubeWorkspace";

export type IncidentTarget = {
  namespace: string;
  pod: string;
  uid: string;
  container: string;
  clusterLabel?: string;
  clusterUid?: string;
};
export type IncidentDraftTarget = IncidentTarget & { scope?: KubeScope };
type SavedLogQuery = { mode: SharedLogMode; keyword?: string; previous: boolean };
type IncidentRange = { since: string; before: string; notes: string; logQuery?: SavedLogQuery };
export type IncidentLogQuery = Pick<IncidentRange, "since" | "before"> & SavedLogQuery;
export type IncidentLogSelection = IncidentLogQuery & { container: string };
export type IncidentLogTarget = { target: IncidentTarget; cluster: string };
export type LocalIncidentTarget = IncidentLogTarget & { connectionId: string; kind?: HistorySource };
type TemporaryCluster = {
  id: string;
  name: string;
  namespace: string;
  clusterUid?: string;
  grantId?: string;
  expires: number;
  archive?: boolean;
  metrics?: boolean;
};
type IncidentWithAccess = Incident & {
  reviewAccess?: {
    items: TemporaryCluster[];
    combinedHistory?: boolean;
    retainedHistory?: boolean;
    batchHistory?: boolean;
  };
  reviewReceipts?: IncidentReviewPage;
};
type IncidentLogs = { text: string; limited: boolean };
type HistorySource = "archive" | "logs" | "metrics";
type HistoryErrors = Partial<Record<HistorySource, string>>;
type IncidentHistory = {
  archive?: IncidentLogs;
  logs?: IncidentLogs;
  metrics?: KubeHistory;
  errors?: HistoryErrors;
};
export type LocalIncidentHistory = { data?: IncidentHistory; error?: string };
type HistoryRequest = { target: number; shared: string; kind?: HistorySource };
type HistoryResult = { target: number; data?: IncidentHistory; error?: string; authorized?: boolean };
type TemporaryEvidence =
  | { kind: "details"; data: { phase: string; node: string; created: string } }
  | {
      kind: "events";
      data: { items: { type: string; reason: string; message: string; time: string }[]; limited: boolean };
    }
  | { kind: "logs" | "archive"; data: IncidentLogs }
  | { kind: "metrics"; data: KubeHistory };
type Evidence = {
  reviews: TemporaryEvidence[];
  authorization?: string;
  local?: { cluster: string; connectionId: string };
  error?: string;
  historyErrors?: HistoryErrors;
  retryHistory?: boolean;
};
export type Incident = { id: string; name: string; revision: number; updated: number } & (
  | { kind: "incident"; data: IncidentTarget & IncidentRange }
  | { kind: "incidentBundle"; data: { targets: IncidentTarget[] } & IncidentRange }
);
export const incidentTargetKey = (target: IncidentTarget) => JSON.stringify([target.uid, target.container]);
export const maxIncidentTargets = 8;
const incidentTargets = (record: Incident) =>
  record.kind === "incidentBundle" ? record.data.targets : [record.data];
export function incidentLogGroup(record: Incident) {
  if (record.kind !== "incidentBundle" || !record.data.logQuery) return;
  const { targets } = record.data;
  if (targets.length < 2 || targets.length > maxIncidentTargets) return;
  const { clusterUid } = targets[0];
  if (!clusterUid) return;
  const pods = new Map<string, KubeLogPod & { containers: string[] }>();
  for (const { namespace, pod, uid, container, clusterUid: cluster } of targets) {
    if (cluster !== clusterUid || !container) return;
    const key = `${namespace}/${pod}`;
    const entry = pods.get(key);
    if (!entry) pods.set(key, { namespace, name: pod, uid, containers: [container] });
    else {
      if (entry.uid !== uid || entry.containers.includes(container)) return;
      entry.containers.push(container);
    }
  }
  return { targets, clusterUid, selection: [...pods.values()] };
}
const field = "mt-1 w-full min-w-0 rounded border border-edge bg-bg px-2.5 py-1.5 text-xs";
const reference = (id: string) => `conch://incident/${id}`;
const reviewedConnectionKey = (uid: string) => `conch.kube.incident.connection.${uid}`;
const incidentAccess = (id: string) => `/v1/incident-access/${id}`;
const historyNames = { archive: "Loki 历史日志", logs: "节点保留日志", metrics: "CPU / 内存历史" };
const historySources: HistorySource[] = ["archive", "logs", "metrics"];

// shortcut: legacy servers supply an expiry but no grant ID, upgrade the server to distinguish same-second reissues.
const authorizationKey = (grant: TemporaryCluster) =>
  JSON.stringify([
    grant.id,
    grant.namespace,
    grant.clusterUid,
    grant.grantId ?? grant.expires,
    !!grant.archive,
    !!grant.metrics,
  ]);

function reviewHistory(request: HistoryRequest, result?: HistoryResult, previous?: Evidence): Evidence {
  const { kind } = request;
  const data = result?.data;
  if (!data && (!kind || result?.authorized !== true)) {
    return {
      reviews: [],
      error: result?.error ?? "未收到复查结果。",
      retryHistory: result?.authorized !== false,
    };
  }
  const reviews = kind ? (previous?.reviews ?? []).filter((review) => review.kind !== kind) : [];
  const historyErrors = kind ? { ...previous?.historyErrors } : {};
  if (kind) delete historyErrors[kind];
  if (data?.archive) reviews.push({ kind: "archive", data: data.archive });
  if (data?.logs) reviews.push({ kind: "logs", data: data.logs });
  if (data?.metrics) reviews.push({ kind: "metrics", data: data.metrics });
  if (!data && kind) historyErrors[kind] = result?.error ?? "未收到复查结果。";
  return { reviews, historyErrors: { ...historyErrors, ...data?.errors } };
}

async function readIncident(id: string, includeAccess = false) {
  const current = await ipc.teamRequest<IncidentWithAccess>(
    "GET",
    `/v1/resources/${id}${includeAccess ? "?openIncident=1" : ""}`,
  );
  if (current.kind !== "incident" && current.kind !== "incidentBundle")
    throw new Error("这个编号属于其他团队资料。");
  return current;
}

export function PublishIncident({
  targets,
  log,
  onRemove,
  onPublished,
  onClose,
}: {
  targets: IncidentDraftTarget[];
  log?: IncidentLogQuery;
  onRemove?: (target: IncidentTarget) => void;
  onPublished?: () => void;
  onClose: () => void;
}) {
  const [name, setName] = useState(() => (targets[0] ? `Pod ${targets[0].pod}` : "").slice(0, 80));
  const [notes, setNotes] = useState("");
  const [since, setSince] = useState(() => localInput(new Date(log?.since ?? Date.now() - 30 * 60_000)));
  const [before, setBefore] = useState(() => localInput(new Date(log?.before ?? Date.now())));
  const [keyword, setKeyword] = useState(log?.keyword ?? "");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [saved, setSaved] = useState<Incident>();
  const [copied, setCopied] = useState(false);
  const request = useRef<{ payload: string; id: string } | undefined>(undefined);
  const dialog = useDialog(onClose, busy);
  const start = new Date(log && since === localInput(new Date(log.since)) ? log.since : since);
  const end = new Date(log && before === localInput(new Date(log.before)) ? log.before : before);
  const valid = end > start && +end - +start <= 31 * 86_400_000;

  async function publish() {
    if (!valid || busy || saved || !name.trim() || !targets.length) return;
    const range = {
      since: start.toISOString(),
      before: end.toISOString(),
      notes: notes.trim(),
      ...(log && {
        logQuery: { mode: log.mode, previous: log.previous, keyword: keyword.trim() || undefined },
      }),
    };
    setBusy(true);
    setError("");
    try {
      const capability =
        log || targets.some((target) => target.scope)
          ? await ipc.teamRequest<{
              incidentClusterUid?: boolean;
              incidentLogQuery?: boolean;
              incidentBundleLogQuery?: boolean;
            }>("GET", "/v1/me")
          : undefined;
      if (
        log &&
        (!capability?.incidentClusterUid ||
          !(targets.length === 1 ? capability.incidentLogQuery : capability.incidentBundleLogQuery))
      ) {
        throw new Error("请升级团队服务后发布此日志查询。");
      }
      const clusterUids = new Map<string, Promise<string | undefined>>();
      const entries = await Promise.all(
        targets.map(async ({ scope, clusterUid: expectedCluster, ...target }) => {
          let clusterUid: string | undefined;
          if (capability?.incidentClusterUid && scope) {
            const key = JSON.stringify([scope.context, scope.profile, scope.connectionId]);
            const lookup =
              clusterUids.get(key) ?? ipc.kubeClusterUid({ ...scope, namespace: "" }).catch(() => undefined);
            clusterUids.set(key, lookup);
            clusterUid = await lookup;
          }
          if (log && !clusterUid) throw new Error("无法核对来源集群，请刷新连接后重试。");
          if (expectedCluster && clusterUid !== expectedCluster)
            throw new Error("本机连接的集群与原归档不一致。");
          return { ...target, clusterUid };
        }),
      );
      const [{ namespace, pod, uid, container, clusterUid }] = entries;
      const body =
        targets.length === 1
          ? {
              kind: "incident",
              name: name.trim(),
              data: { namespace, pod, uid, container, clusterUid, ...range },
            }
          : { kind: "incidentBundle", name: name.trim(), data: { targets: entries, ...range } };
      const payload = JSON.stringify(body);
      if (request.current?.payload !== payload)
        request.current = { payload, id: crypto.randomUUID().replace(/-/g, "") };
      setSaved(await ipc.teamRequest<Incident>("POST", "/v1/resources", { ...body, id: request.current.id }));
      onPublished?.();
    } catch (reason) {
      setError(String(reason));
    } finally {
      setBusy(false);
    }
  }

  return createPortal(
    <div className="fixed inset-0 z-50 grid place-items-center bg-black/60 p-3">
      <div
        ref={dialog}
        role="dialog"
        aria-modal="true"
        aria-label="交接给团队"
        tabIndex={-1}
        className="flex max-h-[90vh] w-full max-w-xl flex-col overflow-hidden rounded-xl border border-edge bg-panel text-xs shadow-xl"
      >
        <form
          className="flex min-h-0 flex-col"
          onSubmit={(event) => {
            event.preventDefault();
            void publish();
          }}
        >
          <header className="border-b border-edge px-4 py-3">
            <h2 className="text-sm font-semibold">交接给团队</h2>
          </header>
          <div className="min-h-0 space-y-3 overflow-auto p-4">
            {error && (
              <p role="alert" className="break-words text-danger">
                {error}
              </p>
            )}
            {saved ? (
              <>
                <p role="status" className="text-ok">
                  {copied ? "交接链接已复制。" : "团队交接已发布。"}
                </p>
                <label className="block">
                  交接链接
                  <input className={field} value={reference(saved.id)} readOnly />
                </label>
              </>
            ) : (
              <>
                <ul
                  aria-label="交接目标"
                  className="max-h-40 divide-y divide-edge overflow-y-auto rounded border border-edge"
                >
                  {targets.map((target) => (
                    <li key={incidentTargetKey(target)} className="flex items-start gap-2 p-2">
                      <div className="min-w-0 flex-1 break-words">
                        <div className="font-medium">
                          {target.namespace} / {target.pod} / {target.container}
                        </div>
                        {target.clusterLabel && <div className="mt-1 text-weak">{target.clusterLabel}</div>}
                      </div>
                      {onRemove && (
                        <button
                          type="button"
                          className="toolbar-button"
                          aria-label={`移除 ${target.pod} / ${target.container}`}
                          disabled={busy}
                          onClick={() => onRemove(target)}
                        >
                          移除
                        </button>
                      )}
                    </li>
                  ))}
                  {!targets.length && <li className="p-2 text-weak">请从 Pod 排障证据添加复查目标。</li>}
                </ul>
                <label className="block">
                  事故标题
                  <input
                    className={field}
                    required
                    maxLength={80}
                    value={name}
                    disabled={busy}
                    onChange={(e) => setName(e.target.value)}
                  />
                </label>
                <div className="grid gap-3 sm:grid-cols-2">
                  <label className="block min-w-0">
                    开始时间
                    <input
                      className={field}
                      type="datetime-local"
                      step="1"
                      value={since}
                      disabled={busy}
                      onChange={(e) => setSince(e.target.value)}
                    />
                  </label>
                  <label className="block min-w-0">
                    结束时间
                    <input
                      className={field}
                      type="datetime-local"
                      step="1"
                      value={before}
                      disabled={busy}
                      onChange={(e) => setBefore(e.target.value)}
                    />
                  </label>
                </div>
                {!valid && <p className="text-warn">请选择有效的时间范围，最长 31 天。</p>}
                {log && (
                  <div className="space-y-1">
                    <p className="text-weak">
                      {log.mode === "loki" ? "Loki 历史日志" : "节点保留日志"}
                      {log.previous && " · 上一次容器实例"}
                    </p>
                    <label className="block">
                      日志关键词
                      <input
                        className={field}
                        type="search"
                        maxLength={150}
                        value={keyword}
                        disabled={busy}
                        onChange={(event) => setKeyword(event.target.value)}
                      />
                    </label>
                  </div>
                )}
                <label className="block">
                  交接备注
                  <textarea
                    className={field}
                    rows={4}
                    maxLength={4000}
                    value={notes}
                    disabled={busy}
                    onChange={(e) => setNotes(e.target.value)}
                    placeholder="已确认的现象、待复查的问题"
                  />
                </label>
                <p className="leading-5 text-weak">
                  团队成员可读取资源标识、时间范围和备注{log && "，以及已填写的日志关键词"}
                  。接班人可使用自己的集群连接或临时授权读取日志。
                </p>
              </>
            )}
          </div>
          <footer className="flex justify-end gap-2 border-t border-edge bg-sidebar px-4 py-2">
            <button className="toolbar-button" type="button" disabled={busy} onClick={onClose}>
              {saved ? "完成" : "取消"}
            </button>
            {saved ? (
              <button
                className="toolbar-button text-accent"
                type="button"
                onClick={() =>
                  void navigator.clipboard.writeText(reference(saved.id)).then(
                    () => setCopied(true),
                    (reason) => setError(String(reason)),
                  )
                }
              >
                <ClipboardCopy size={14} aria-hidden="true" />
                复制交接链接
              </button>
            ) : (
              <button
                type="submit"
                className="toolbar-button bg-accent/15 text-accent"
                disabled={busy || !valid || !name.trim() || !targets.length}
              >
                {busy ? "正在发布…" : "发布给团队"}
              </button>
            )}
          </footer>
        </form>
      </div>
    </div>,
    document.body,
  );
}

export function IncidentInbox({
  clusters,
  disabled,
  initialId,
  onOpen,
  onOpenGroup,
  onOpenPair,
  onReadLocal,
  onClose,
}: {
  clusters: { value: string; label: string; name: string; connectionId?: string }[];
  disabled: boolean;
  initialId?: string;
  onOpen: (
    record: Incident,
    target: IncidentTarget,
    cluster: string,
    view: "logs" | "events",
  ) => Promise<void>;
  onClose: () => void;
  onOpenPair?: (record: Incident, first: IncidentLogTarget, second: IncidentLogTarget) => Promise<void>;
  onOpenGroup?: (record: Incident, cluster: string) => Promise<void>;
  onReadLocal?: (record: Incident, selected: LocalIncidentTarget[]) => Promise<LocalIncidentHistory[]>;
}) {
  const [records, setRecords] = useState<Incident[]>();
  const [next, setNext] = useState<number | null>(null);
  const [record, setRecord] = useState<IncidentWithAccess>();
  const [input, setInput] = useState(initialId ? reference(initialId) : "");
  const [selections, setSelections] = useState<Record<string, string>>({});
  const [busy, setBusy] = useState(!!initialId);
  const [error, setError] = useState("");
  const [readOnly, setReadOnly] = useState(true);
  const [revoke, setRevoke] = useState(false);
  const [accessRefresh, setAccessRefresh] = useState(0);
  const [access, setAccess] = useState<{ key: string; items: TemporaryCluster[]; error?: string }>();
  const [evidence, setEvidence] = useState<Record<string, Evidence>>({});
  const [batchStatus, setBatchStatus] = useState<{ message: string; grants: string[] }>();
  const [readingHistory, setReadingHistory] = useState(false);
  const dialog = useDialog(onClose, busy);
  const id = /^(?:conch:\/\/incident\/|conch:incident:)?([0-9a-f]{32})$/.exec(input.trim())?.[1];
  const path = (id: string) => `/v1/resources/${id}`;
  const recordId = record?.id;
  const accessKey = `${recordId}:${record?.revision}:${accessRefresh}`;
  const temporary = access?.key === accessKey ? access : undefined;
  const accessLoaded = !!temporary;
  const watchEvidence = Object.values(evidence).some((item) => item.reviews.length > 0);
  const authorizations = new Set(temporary?.items.map(authorizationKey));
  function currentEvidence(target: IncidentTarget) {
    const result = evidence[incidentTargetKey(target)];
    if (result?.local) {
      const { cluster, connectionId } = result.local;
      return localChoice(target) === cluster &&
        clusters.some((item) => item.value === cluster && item.connectionId === connectionId)
        ? result
        : undefined;
    }
    if (result && (!result.authorization || authorizations.has(result.authorization))) return result;
  }
  const targets = record ? incidentTargets(record) : [];
  const logMode = record?.data.logQuery?.mode;
  const retained = logMode === "retained";
  function localChoice(target: IncidentTarget) {
    const choice = selections[incidentTargetKey(target)];
    if (choice !== undefined) return choice;
    if (target.clusterUid) {
      const sibling = targets.find(
        (item) => item.clusterUid === target.clusterUid && selections[incidentTargetKey(item)],
      );
      if (sibling) return selections[incidentTargetKey(sibling)];
    }
    return defaultCluster(target);
  }
  function defaultCluster(target: IncidentTarget) {
    if (target.clusterUid) {
      try {
        const saved = localStorage.getItem(reviewedConnectionKey(target.clusterUid));
        const remembered =
          saved &&
          clusters.find(
            (item) => item.connectionId && saved === JSON.stringify([item.value, item.connectionId]),
          );
        if (remembered) return remembered.value;
      } catch {
        // Storage may be unavailable in a restricted desktop webview.
      }
    }
    const matches = clusters.filter(
      (item) => item.name === target.clusterLabel || item.label === target.clusterLabel,
    );
    if (matches.length === 1) return matches[0].value;
    return clusters.length === 1 ? clusters[0].value : "";
  }
  const localGroup = record && onOpenGroup ? incidentLogGroup(record) : undefined;
  const groupKey = `group:${record?.id}`;
  const firstChoice = localGroup ? localChoice(localGroup.targets[0]) : "";
  const groupCluster =
    selections[groupKey] ??
    (localGroup?.targets.every((target) => localChoice(target) === firstChoice) ? firstChoice : "");
  const localPair =
    !localGroup && targets.length === 2 && logMode && onOpenPair
      ? targets.map((target) => ({ target, cluster: localChoice(target) }))
      : undefined;
  function localTargets(items: IncidentTarget[], choose: (target: IncidentTarget) => string) {
    return items.flatMap((target) => {
      const cluster = choose(target);
      const connectionId = clusters.find((item) => item.value === cluster)?.connectionId;
      return target.clusterUid && connectionId ? [{ target, cluster, connectionId }] : [];
    });
  }
  const localSelected = onReadLocal && logMode ? localTargets(targets, localChoice) : [];
  function eligibleGrants(target: IncidentTarget) {
    return (temporary?.items ?? []).filter(
      (item) =>
        item.namespace === target.namespace && (!target.clusterUid || item.clusterUid === target.clusterUid),
    );
  }
  function selectedGrant(target: IncidentTarget, grants: TemporaryCluster[], allowLegacyDefault: boolean) {
    const choice = selections[`shared:${incidentTargetKey(target)}`];
    if (choice !== undefined) return grants.find((item) => item.id === choice);
    if ((target.clusterUid || allowLegacyDefault) && grants.length === 1) return grants[0];
  }
  const batch = targets.flatMap<HistoryRequest>((target, index) => {
    const scope = selectedGrant(target, eligibleGrants(target), false);
    if (!scope || (!scope.archive && !retained)) return [];
    if (scope.metrics) return [{ target: index, shared: scope.id }];
    const kind: HistorySource = retained ? "logs" : "archive";
    return logMode ? [{ target: index, shared: scope.id, kind }] : [];
  });
  const retries = batch.flatMap((request) => {
    const previous = currentEvidence(targets[request.target]);
    if (previous?.local) return [];
    const failed = historySources.filter((kind) => previous?.historyErrors?.[kind]);
    return previous?.retryHistory || failed.length === 2
      ? [request]
      : failed.map((kind) => ({ ...request, kind }));
  });
  useEffect(() => {
    if (!initialId) return;
    let active = true;
    queueMicrotask(() => {
      if (!active) return;
      void readIncident(initialId, true)
        .then((value) => {
          if (!active) return;
          if (value.reviewAccess)
            setAccess({ key: `${value.id}:${value.revision}:0`, items: value.reviewAccess.items });
          setRecord(value);
        })
        .catch((reason) => {
          if (active) setError(String(reason));
        })
        .finally(() => {
          if (active) setBusy(false);
        });
    });
    return () => {
      active = false;
    };
  }, [initialId]);
  useEffect(() => {
    if (!recordId) return;
    let active = true;
    let checking = false;
    async function checkAccess(id: string) {
      if (checking) return;
      checking = true;
      let items: TemporaryCluster[] = [];
      let error: string | undefined;
      try {
        ({ items } = await ipc.teamRequest<{ items: TemporaryCluster[] }>("GET", incidentAccess(id)));
      } catch (reason) {
        error = String(reason);
      } finally {
        checking = false;
      }
      if (!active) return;
      const valid = new Set(items.map(authorizationKey));
      setAccess({ key: accessKey, items, error });
      if (watchEvidence) {
        setEvidence((previous) => {
          const remaining = Object.entries(previous).filter(
            ([, result]) => !result.authorization || valid.has(result.authorization),
          );
          return remaining.length === Object.keys(previous).length ? previous : Object.fromEntries(remaining);
        });
      }
    }
    if (!watchEvidence && !accessLoaded) void checkAccess(recordId);
    const timer = watchEvidence ? window.setInterval(() => void checkAccess(recordId), 5_000) : undefined;
    return () => {
      active = false;
      window.clearInterval(timer);
    };
  }, [recordId, accessKey, accessLoaded, watchEvidence]);
  async function selectRecord(id: string, reviewOnOpen = false) {
    setRecord(undefined);
    const refresh = accessRefresh + 1;
    setAccessRefresh(refresh);
    setSelections({});
    setRevoke(false);
    setEvidence({});
    setBatchStatus(undefined);
    const current = await readIncident(id, true);
    if (current.reviewAccess)
      setAccess({ key: `${current.id}:${current.revision}:${refresh}`, items: current.reviewAccess.items });
    setRecord(current);
    if (reviewOnOpen && onReadLocal && !disabled && current.data.logQuery) {
      const items = incidentTargets(current);
      const selected = localTargets(items, defaultCluster);
      if (selected.length && selected.length === items.length) await reviewLocal(current, selected);
      else setError("请选择复查集群，再读取这份交接的日志和指标。");
    }
  }
  async function run(action: () => Promise<void>) {
    setBusy(true);
    setError("");
    try {
      await action();
    } catch (reason) {
      setError(String(reason));
    } finally {
      setBusy(false);
    }
  }
  async function list(after?: number) {
    const [me, result] = await Promise.all([
      ipc.teamRequest<{ role: string }>("GET", "/v1/me"),
      ipc.teamRequest<{ items: Incident[]; next: number | null }>(
        "GET",
        `/v1/resources?kind=incidentReview${after ? `&after=${after}` : ""}`,
      ),
    ]);
    setReadOnly(me.role === "viewer");
    setRecords((previous) => (after ? [...(previous ?? []), ...result.items] : result.items));
    setNext(result.next);
  }
  function refreshAccess() {
    setSelections((previous) =>
      Object.fromEntries(Object.entries(previous).filter(([key]) => !key.startsWith("shared:"))),
    );
    setEvidence((previous) => Object.fromEntries(Object.entries(previous).filter(([, item]) => item.local)));
    setBatchStatus(undefined);
    setAccessRefresh((value) => value + 1);
  }

  async function reopen(current: Incident) {
    const latest = await readIncident(current.id);
    if (latest.revision === current.revision) return latest;
    setRecord(latest);
    setSelections({});
    setEvidence({});
    setBatchStatus(undefined);
    throw new Error("交接内容已更新，请核对后重新打开。");
  }

  function fetchLocal(current: Incident, selected: LocalIncidentTarget[]) {
    return run(async () => reviewLocal(await reopen(current), selected));
  }

  async function reviewLocal(current: Incident, selected: LocalIncidentTarget[]) {
    if (!onReadLocal) return;
    setReadingHistory(true);
    try {
      const results = await onReadLocal(current, selected);
      await reopen(current);
      selected.forEach(({ target, cluster, connectionId }, index) => {
        const data = results[index]?.data;
        if (!target.clusterUid || !(data?.logs || data?.archive || data?.metrics)) return;
        try {
          localStorage.setItem(
            reviewedConnectionKey(target.clusterUid),
            JSON.stringify([cluster, connectionId]),
          );
        } catch {
          // Showing verified evidence does not depend on saving the choice.
        }
      });
      setEvidence((previous) => ({
        ...previous,
        ...Object.fromEntries(
          selected.map(({ target, cluster, connectionId, kind }, index) => {
            const result = results[index];
            const key = incidentTargetKey(target);
            const prior = previous[key]?.local;
            const entry = reviewHistory(
              { target: index, shared: "", kind },
              { target: index, ...result },
              prior?.cluster === cluster && prior.connectionId === connectionId ? previous[key] : undefined,
            );
            return [key, { ...entry, local: { cluster, connectionId } }];
          }),
        ),
      }));
    } finally {
      setReadingHistory(false);
    }
  }

  function retryLocalSource(current: Incident, selection: LocalIncidentTarget, kind: HistorySource) {
    const { target, cluster, connectionId } = selection;
    const affected =
      kind === "metrics"
        ? localSelected.filter(
            (item) =>
              item.cluster === cluster &&
              item.connectionId === connectionId &&
              item.target.clusterUid === target.clusterUid &&
              item.target.namespace === target.namespace &&
              item.target.pod === target.pod &&
              item.target.uid === target.uid &&
              currentEvidence(item.target)?.historyErrors?.metrics,
          )
        : [selection];
    return fetchLocal(
      current,
      affected.map((item) => ({ ...item, kind })),
    );
  }

  function fetchEvidence(
    record: Incident,
    target: IncidentTarget,
    source: TemporaryCluster,
    kind: TemporaryEvidence["kind"],
  ) {
    return run(async () => {
      setBatchStatus(undefined);
      const route = incidentAccess(record.id);
      const args = {
        kind,
        shared: source.id,
        target: incidentTargets(record).indexOf(target),
        revision: record.revision,
      };
      const key = incidentTargetKey(target);
      const authorization = authorizationKey(source);
      const setReviews = (reviews: TemporaryEvidence[]) =>
        setEvidence((previous) => ({ ...previous, [key]: { reviews, authorization } }));
      setReviews([]);
      const show = (review: TemporaryEvidence) => setReviews([review]);
      if (kind === "details") show({ kind, data: await ipc.teamRequest("POST", route, args) });
      if (kind === "events") show({ kind, data: await ipc.teamRequest("POST", route, args) });
      if (kind === "logs" || kind === "archive")
        show({ kind, data: await ipc.teamRequest("POST", route, args) });
      if (kind === "metrics") show({ kind, data: await ipc.teamRequest("POST", route, args) });
    });
  }

  function fetchHistories(current: IncidentWithAccess, requests: HistoryRequest[], summarize = true) {
    return run(async () => {
      setBatchStatus(undefined);
      setReadingHistory(true);
      try {
        const grants = new Map(temporary?.items.map((item) => [item.id, item]));
        const pinned = requests.map((request) => {
          const grantId = grants.get(request.shared)?.grantId;
          return grantId ? { ...request, grantId } : request;
        });
        const retained = current.data.logQuery?.mode === "retained";
        const combined = retained
          ? current.reviewAccess?.retainedHistory
          : current.reviewAccess?.combinedHistory;
        const results = await ipc.teamIncidentHistories<HistoryResult[]>(
          current.id,
          current.revision,
          pinned,
          combined,
          retained,
          current.reviewAccess?.batchHistory,
        );
        const byTarget = new Map(results.map((result) => [result.target, result]));
        setEvidence((previous) => ({
          ...previous,
          ...Object.fromEntries(
            requests.map((request) => {
              const key = incidentTargetKey(targets[request.target]);
              const grant = grants.get(request.shared);
              const authorization = grant && authorizationKey(grant);
              const prior = previous[key]?.authorization === authorization ? previous[key] : undefined;
              const result = reviewHistory(request, byTarget.get(request.target), prior);
              return [key, { ...result, authorization }];
            }),
          ),
        }));
        if (summarize) {
          const complete = requests.filter(({ target }) => {
            const data = byTarget.get(target)?.data;
            return data && !historySources.some((kind) => data.errors?.[kind]);
          }).length;
          setBatchStatus({
            message: `已完成 ${complete} / ${requests.length} 项复查。`,
            grants: requests.flatMap(({ shared }) => {
              const grant = grants.get(shared);
              return grant ? [authorizationKey(grant)] : [];
            }),
          });
        }
      } catch (reason) {
        setEvidence((previous) =>
          Object.fromEntries(Object.entries(previous).filter(([, item]) => item.local)),
        );
        throw reason;
      } finally {
        setReadingHistory(false);
      }
    });
  }
  return createPortal(
    <div className="fixed inset-0 z-50 grid place-items-center bg-black/60 p-3">
      <div
        ref={dialog}
        role="dialog"
        aria-modal="true"
        aria-label="团队事故交接"
        tabIndex={-1}
        className="flex max-h-[90vh] w-full max-w-2xl flex-col overflow-hidden rounded-xl border border-edge bg-panel text-xs shadow-xl"
      >
        <header className="flex items-center gap-2 border-b border-edge px-4 py-3">
          <FileClock size={16} className="text-accent" aria-hidden="true" />
          <h2 className="text-sm font-semibold">团队事故交接</h2>
        </header>
        <div className="min-h-0 space-y-3 overflow-auto p-4">
          {error && (
            <p role="alert" className="break-words text-danger">
              {error}
            </p>
          )}
          <form
            className="flex flex-wrap items-end gap-2"
            onSubmit={(event) => {
              event.preventDefault();
              if (id) void run(() => selectRecord(id));
            }}
          >
            <label className="min-w-0 flex-1 basis-56">
              交接链接或编号
              <input
                className={field}
                maxLength={64}
                value={input}
                disabled={busy}
                onChange={(e) => setInput(e.target.value)}
              />
            </label>
            <button className="toolbar-button" disabled={busy || !id}>
              读取交接
            </button>
            {onReadLocal && id && id !== recordId && clusters.some((item) => item.connectionId) && (
              <button
                type="button"
                className="toolbar-button"
                disabled={busy || disabled}
                onClick={() => void run(() => selectRecord(id, true))}
              >
                读取并用本机连接复查
              </button>
            )}
            <button
              className="toolbar-button"
              type="button"
              disabled={busy}
              onClick={() => void run(() => list())}
            >
              <RefreshCw size={13} aria-hidden="true" />
              读取团队交接列表
            </button>
          </form>
          {records && (
            <div className="max-h-40 divide-y divide-edge overflow-auto rounded border border-edge">
              {records.length ? (
                records.map((item) => (
                  <button
                    key={item.id}
                    type="button"
                    className="flex w-full gap-2 px-3 py-2 text-left hover:bg-raised"
                    disabled={busy}
                    onClick={() => void run(() => selectRecord(item.id))}
                  >
                    <span className="min-w-0 flex-1 break-all font-medium">{item.name}</span>
                    <span className="max-w-[50%] truncate text-weak">
                      {item.kind === "incident"
                        ? `${item.data.namespace} / ${item.data.pod}`
                        : `${item.data.targets.length} 项复查目标`}
                    </span>
                  </button>
                ))
              ) : (
                <p className="px-3 py-2 text-weak">团队暂无交接。</p>
              )}
              {next !== null && (
                <button
                  type="button"
                  className="toolbar-button"
                  disabled={busy}
                  onClick={() => void run(() => list(next))}
                >
                  加载更多
                </button>
              )}
            </div>
          )}
          {record && (
            <section aria-label="交接内容" className="space-y-2 border-t border-edge pt-3">
              <h3 className="break-all text-sm font-medium">{record.name}</h3>
              <p className="text-weak">
                {new Date(record.data.since).toLocaleString()} 至{" "}
                {new Date(record.data.before).toLocaleString()}
              </p>
              {record.data.logQuery && (
                <p className="break-words text-weak">
                  {record.data.logQuery.mode === "loki" ? "Loki 历史日志" : "节点保留日志"}
                  {record.data.logQuery.previous ? " · 上一次容器实例" : ""}
                  {record.data.logQuery.keyword && (
                    <>
                      {" "}
                      · 包含 <code>{record.data.logQuery.keyword}</code>
                    </>
                  )}
                </p>
              )}
              {record.data.notes && (
                <p className="whitespace-pre-wrap break-words rounded border border-edge bg-bg p-2">
                  {record.data.notes}
                </p>
              )}
              <div className="flex flex-wrap items-center gap-2">
                <button
                  type="button"
                  className="toolbar-button"
                  disabled={busy || !temporary}
                  onClick={refreshAccess}
                >
                  <RefreshCw size={13} aria-hidden="true" />
                  刷新临时授权
                </button>
                {record.kind === "incidentBundle" && !!batch.length && (
                  <button
                    type="button"
                    className="toolbar-button bg-accent/15 text-accent"
                    disabled={busy}
                    onClick={() => void fetchHistories(record, batch)}
                  >
                    批量复查 {batch.length} 项历史日志{batch.some((item) => !item.kind) && "和指标"}
                  </button>
                )}
                {!!localSelected.length && (
                  <button
                    type="button"
                    className="toolbar-button bg-accent/15 text-accent"
                    disabled={busy || disabled}
                    onClick={() => void fetchLocal(record, localSelected)}
                  >
                    用本机连接复查 {localSelected.length} 项日志和指标
                  </button>
                )}
                {localGroup && clusters.length > 0 && onOpenGroup && (
                  <>
                    {clusters.length > 1 && (
                      <Select
                        aria-label="聚合复查连接"
                        searchLabel="搜索集群连接"
                        className="max-w-60"
                        options={[{ value: "", label: "选择集群连接" }, ...clusters]}
                        value={groupCluster}
                        disabled={busy || disabled}
                        onValueChange={(value) =>
                          setSelections((previous) => ({ ...previous, [groupKey]: value }))
                        }
                      />
                    )}
                    <button
                      type="button"
                      className="toolbar-button bg-accent/15 text-accent"
                      disabled={
                        busy || disabled || !clusters.some((cluster) => cluster.value === groupCluster)
                      }
                      onClick={() =>
                        void run(async () => {
                          await onOpenGroup(await reopen(record), groupCluster);
                          onClose();
                        })
                      }
                    >
                      聚合打开 {localGroup.targets.length} 项日志
                    </button>
                  </>
                )}
                {localPair && clusters.length > 1 && onOpenPair && (
                  <button
                    type="button"
                    className="toolbar-button bg-accent/15 text-accent"
                    disabled={
                      busy ||
                      disabled ||
                      localPair[0].cluster === localPair[1].cluster ||
                      localPair.some((item) => !clusters.some((cluster) => cluster.value === item.cluster))
                    }
                    onClick={() =>
                      void run(async () => {
                        await onOpenPair(await reopen(record), localPair[0], localPair[1]);
                        onClose();
                      })
                    }
                  >
                    并排打开两个集群日志
                  </button>
                )}
                {record.kind === "incidentBundle" && !!retries.length && (
                  <button
                    type="button"
                    className="toolbar-button"
                    disabled={busy}
                    onClick={() => void fetchHistories(record, retries)}
                  >
                    重试 {retries.length} 项未完成的复查
                  </button>
                )}
                {readingHistory && (
                  <p role="status" className="text-weak">
                    正在复查历史数据…
                  </p>
                )}
                {batchStatus?.grants.every((grant) => authorizations.has(grant)) && (
                  <p role="status" className="text-weak">
                    {batchStatus.message}
                  </p>
                )}
                {!temporary && (
                  <p role="status" className="text-weak">
                    正在读取临时授权…
                  </p>
                )}
                {temporary?.error && (
                  <p role="alert" className="break-words text-danger">
                    {temporary.error}
                  </p>
                )}
                {temporary && !temporary.error && !temporary.items.length && (
                  <p role="status" className="text-weak">
                    本次交接没有可用的临时授权。
                  </p>
                )}
              </div>
              {record.reviewReceipts && (
                <KubernetesIncidentReviews
                  key={`${record.id}:${record.revision}`}
                  incident={record.id}
                  revision={record.revision}
                  initial={record.reviewReceipts}
                  disabled={disabled || busy}
                />
              )}
              <ul aria-label="复查目标" className="divide-y divide-edge rounded border border-edge">
                {targets.map((target, index) => {
                  const key = incidentTargetKey(target);
                  const cluster = localChoice(target);
                  const unavailable = busy || disabled || !clusters.some((item) => item.value === cluster);
                  const sharedClusters = eligibleGrants(target);
                  const source = selectedGrant(target, sharedClusters, record.kind === "incident");
                  const shared = source?.id ?? "";
                  const archive = source?.archive && !retained;
                  const reviewResult = currentEvidence(target);
                  const localTarget = localSelected.find((item) => item.target === target);
                  const reviews = reviewResult?.reviews ?? [];
                  const open = (view: "logs" | "events") =>
                    void run(async () => {
                      await onOpen(await reopen(record), target, cluster, view);
                      onClose();
                    });
                  return (
                    <li
                      key={key}
                      className="space-y-2 p-2"
                      aria-label={`${target.namespace} / ${target.pod} / ${target.container}`}
                    >
                      <div className="break-words font-medium">
                        {target.namespace} / {target.pod} / {target.container}
                      </div>
                      {target.clusterLabel && <p className="break-words text-weak">{target.clusterLabel}</p>}
                      {target.clusterUid && temporary && !temporary.error && !sharedClusters.length && (
                        <p className="text-weak">此目标没有匹配集群和命名空间的临时授权。</p>
                      )}
                      {clusters.length > 0 && (
                        <div className="flex flex-wrap items-center gap-2">
                          <Select
                            aria-label="复查集群"
                            searchLabel="搜索复查集群"
                            className="max-w-full"
                            options={clusters}
                            value={cluster}
                            onValueChange={(value) =>
                              setSelections((previous) => ({ ...previous, [key]: value }))
                            }
                            disabled={busy || disabled}
                          />
                          <button
                            type="button"
                            className="toolbar-button bg-accent/15 text-accent"
                            disabled={unavailable}
                            onClick={() => open("logs")}
                          >
                            打开时段日志
                          </button>
                          <button
                            type="button"
                            className="toolbar-button"
                            disabled={unavailable}
                            onClick={() => open("events")}
                          >
                            查看当前事件
                          </button>
                        </div>
                      )}
                      {sharedClusters.length > 0 && (
                        <div className="flex flex-wrap items-center gap-2">
                          <Select
                            aria-label="临时授权集群"
                            searchLabel="搜索临时授权集群"
                            className="max-w-full"
                            value={shared}
                            options={sharedClusters.map((option) => ({
                              value: option.id,
                              label: option.name,
                            }))}
                            disabled={busy}
                            onValueChange={(value) => {
                              setEvidence((previous) => {
                                const next = { ...previous };
                                delete next[key];
                                return next;
                              });
                              setBatchStatus(undefined);
                              setSelections((previous) => ({ ...previous, [`shared:${key}`]: value }));
                            }}
                          />
                          {(archive || retained) && source?.metrics && (
                            <button
                              type="button"
                              className="toolbar-button bg-accent/15 text-accent"
                              disabled={busy}
                              onClick={() => void fetchHistories(record, [{ target: index, shared }], false)}
                            >
                              同时查看历史日志和指标
                            </button>
                          )}
                          {(
                            [
                              ["details", "临时查看详情"],
                              ["events", "临时查看事件"],
                              ["logs", "临时打开时段日志"],
                            ] as const
                          )
                            .filter(([kind]) => kind !== "logs" || record.data.logQuery?.mode !== "loki")
                            .map(([kind, label]) => (
                              <button
                                key={kind}
                                type="button"
                                className="toolbar-button"
                                disabled={busy || !shared}
                                onClick={() => source && void fetchEvidence(record, target, source, kind)}
                              >
                                {label}
                              </button>
                            ))}
                          {archive && (
                            <button
                              type="button"
                              className="toolbar-button"
                              disabled={busy}
                              onClick={() => void fetchEvidence(record, target, source, "archive")}
                            >
                              查看 Loki 历史日志
                            </button>
                          )}
                          {source?.metrics && (
                            <button
                              type="button"
                              className="toolbar-button"
                              disabled={busy}
                              onClick={() => void fetchEvidence(record, target, source, "metrics")}
                            >
                              查看 CPU / 内存历史
                            </button>
                          )}
                        </div>
                      )}
                      {reviewResult?.error && (
                        <p role="alert" className="break-words text-danger">
                          {reviewResult.error}
                        </p>
                      )}
                      {reviewResult?.error && reviewResult.local && localTarget && (
                        <button
                          type="button"
                          className="toolbar-button"
                          disabled={busy || disabled}
                          onClick={() => void fetchLocal(record, [localTarget])}
                        >
                          重试此目标
                        </button>
                      )}
                      {reviewResult?.local && (
                        <p className="text-weak">
                          本机连接 ·{" "}
                          {clusters.find((item) => item.value === reviewResult.local?.cluster)?.label}
                        </p>
                      )}
                      {historySources.map(
                        (kind) =>
                          reviewResult?.historyErrors?.[kind] && (
                            <div key={kind} className="flex flex-wrap items-center gap-2">
                              <p role="alert" className="min-w-0 break-words text-warn">
                                {historyNames[kind]} · {reviewResult.historyErrors[kind]}
                              </p>
                              {reviewResult.local && localTarget && (
                                <button
                                  type="button"
                                  className="toolbar-button"
                                  disabled={busy || disabled}
                                  onClick={() => void retryLocalSource(record, localTarget, kind)}
                                >
                                  重试 {historyNames[kind]}
                                </button>
                              )}
                              {!reviewResult.local && (
                                <button
                                  type="button"
                                  className="toolbar-button"
                                  disabled={busy || !source || !(kind === "logs" ? retained : source[kind])}
                                  onClick={() =>
                                    void fetchHistories(record, [{ target: index, shared, kind }], false)
                                  }
                                >
                                  重试 {historyNames[kind]}
                                </button>
                              )}
                            </div>
                          ),
                      )}
                      {reviews.map((review) => (
                        <div key={review.kind}>
                          {review.kind === "details" && (
                            <dl
                              aria-label="临时 Pod 详情"
                              className="grid grid-cols-[auto_1fr] gap-x-3 gap-y-1 rounded border border-edge bg-bg p-2"
                            >
                              <dt className="text-weak">状态</dt>
                              <dd>{review.data.phase || "—"}</dd>
                              <dt className="text-weak">节点</dt>
                              <dd className="break-words">{review.data.node || "—"}</dd>
                              <dt className="text-weak">创建时间</dt>
                              <dd>
                                {review.data.created ? new Date(review.data.created).toLocaleString() : "—"}
                              </dd>
                            </dl>
                          )}
                          {review.kind === "events" && (
                            <section
                              aria-label="临时 Pod 事件"
                              className="space-y-2 rounded border border-edge bg-bg p-2"
                            >
                              {review.data.items.map((event, index) => (
                                <div key={index} className="break-words">
                                  <p className={event.type === "Warning" ? "text-warn" : "text-weak"}>
                                    {event.type} · {event.reason} · {event.time}
                                  </p>
                                  <p className="whitespace-pre-wrap">{event.message}</p>
                                </div>
                              ))}
                              {!review.data.items.length && (
                                <p className="text-weak">没有可用的 Pod 事件。</p>
                              )}
                              {review.data.limited && <p className="text-weak">仅显示首批事件。</p>}
                            </section>
                          )}
                          {(review.kind === "logs" || review.kind === "archive") && (
                            <section className="space-y-1">
                              <p className="text-weak">
                                {review.kind === "archive" ? "Loki 历史日志" : "Kubernetes 节点保留日志"} ·
                                交接时段
                              </p>
                              {review.data.text ? (
                                <KubernetesSearchableLog
                                  text={review.data.text}
                                  aria-label={reviewResult?.local ? "本机交接日志" : "临时交接日志"}
                                  tabIndex={0}
                                  className="max-h-52 overflow-auto rounded border border-edge bg-bg p-2 font-mono select-text"
                                />
                              ) : (
                                <p role="status" className="text-weak">
                                  此时段没有匹配的日志。
                                </p>
                              )}
                              {review.data.limited && (
                                <p className="text-warn">
                                  日志结果可能不完整。
                                  {reviewResult?.local
                                    ? "已达到本机单次显示上限。"
                                    : review.kind === "archive"
                                      ? "最多读取最近 200 条或 64 KiB。"
                                      : "每次读取上限约 64 KiB。"}
                                </p>
                              )}
                            </section>
                          )}
                          {review.kind === "metrics" && (
                            <section aria-label="交接历史指标" className="rounded border border-edge bg-bg">
                              <p className="border-b border-edge px-3 py-2 text-weak">
                                {reviewResult?.local
                                  ? (review.data.sampledService ?? "本机指标服务")
                                  : "Prometheus"}{" "}
                                · 交接时段 · Pod 用量
                                {review.data.archivedPodUid === target.uid && (
                                  <span title={target.uid}> · 原 Pod UID 已核对</span>
                                )}
                              </p>
                              {!review.data.cpu.length && !review.data.memory.length ? (
                                <p role="status" className="px-3 py-3 text-weak">
                                  该时段没有可核对原 Pod UID 的 CPU 或内存样本。
                                </p>
                              ) : (
                                <div className="grid divide-y divide-edge sm:grid-cols-2 sm:divide-x sm:divide-y-0">
                                  <HistoryChart key={`${key}:cpu`} data={review.data} kind="cpu" />
                                  <HistoryChart key={`${key}:memory`} data={review.data} kind="memory" />
                                </div>
                              )}
                            </section>
                          )}
                        </div>
                      ))}
                    </li>
                  );
                })}
              </ul>
              {!clusters.length && temporary && !temporary.items.length && (
                <p className="text-weak">也可以接入本机集群连接复查。</p>
              )}
              {!readOnly && (
                <div className="flex flex-wrap items-center gap-2">
                  <button
                    type="button"
                    className="toolbar-button text-danger"
                    disabled={busy}
                    onClick={() => {
                      if (!revoke) {
                        setRevoke(true);
                        return;
                      }
                      void run(async () => {
                        await ipc.teamRequest("DELETE", path(record.id), { revision: record.revision });
                        setRecords((previous) => previous?.filter((item) => item.id !== record.id));
                        setRecord(undefined);
                        setRevoke(false);
                        setEvidence({});
                        setBatchStatus(undefined);
                      });
                    }}
                  >
                    {revoke ? "确认撤销交接" : "撤销交接"}
                  </button>
                  {revoke && (
                    <button
                      type="button"
                      className="toolbar-button"
                      disabled={busy}
                      onClick={() => setRevoke(false)}
                    >
                      保留交接
                    </button>
                  )}
                </div>
              )}
            </section>
          )}
          {busy && (
            <p role="status" className="text-weak">
              正在处理团队请求…
            </p>
          )}
        </div>
        <footer className="flex justify-end border-t border-edge bg-sidebar px-4 py-2">
          <button className="toolbar-button" type="button" disabled={busy} onClick={onClose}>
            关闭
          </button>
        </footer>
      </div>
    </div>,
    document.body,
  );
}
