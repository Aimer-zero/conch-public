import { useEffect, useMemo, useState } from "react";
import { GitBranch, RefreshCw, Undo2, X } from "lucide-react";
import { ipc } from "../../lib/ipc";
import type {
  KubePage,
  KubeResourceLink,
  KubeResourceRow,
  KubeScope,
  KubeTrackedRollout,
} from "../../lib/kube";
import type { RolloutTracking } from "../../lib/kubeWorkspace";
import { rolloutObservationLabel, rolloutObservationState, useRolloutRetry } from "./useRolloutRetry";
import { RolloutReviewShare } from "./KubernetesRolloutReview";

type OpenTracking = (entry: RolloutTracking, evidence?: KubeResourceLink) => void;
type RecoverTracking = (
  entry: RolloutTracking,
  action: "rolloutRetry" | "rolloutRollback",
  tracked: KubeTrackedRollout,
) => void;

export function KubernetesRolloutTracking({
  entries,
  available,
  onOpen,
  onRecover,
  onRemove,
}: {
  entries: RolloutTracking[];
  available: (scope: KubeScope) => boolean;
  onOpen?: OpenTracking;
  onRecover?: RecoverTracking;
  onRemove: (id: string) => void;
}) {
  return (
    <section
      aria-label="发布跟踪"
      className="kube-rollout-tracking shrink-0 border-t border-edge bg-bg text-xs"
    >
      <h3 className="flex items-center gap-2 border-b border-edge bg-sidebar px-3 py-1.5 font-semibold">
        <GitBranch size={14} aria-hidden="true" className="text-accent" />
        发布跟踪
      </h3>
      <ul className="max-h-48 divide-y divide-edge overflow-auto">
        {entries.map((entry) => (
          <TrackedRollout
            key={entry.id}
            entry={entry}
            unavailable={!available(entry.scope)}
            onOpen={onOpen}
            onRecover={onRecover}
            onRemove={() => onRemove(entry.id)}
          />
        ))}
      </ul>
    </section>
  );
}

function TrackedRollout({
  entry,
  unavailable,
  onOpen,
  onRecover,
  onRemove,
}: {
  entry: RolloutTracking;
  unavailable: boolean;
  onOpen?: OpenTracking;
  onRecover?: RecoverTracking;
  onRemove: () => void;
}) {
  const [read, setRead] = useState(0);
  const [showEvidence, setShowEvidence] = useState(false);
  const expected = useMemo(
    () => (read ? { ...entry.expected, resourceVersion: undefined } : entry.expected),
    [entry.expected, read],
  );
  const observation = useRolloutRetry(entry.scope, entry.target, expected, unavailable, 10 * 60 * 1000);
  const state = rolloutObservationState(expected, observation);
  const attention =
    state === "aborted" ||
    state === "superseded" ||
    state === "unverified" ||
    state === "error" ||
    state === "expired" ||
    state === "reconnecting";
  const detail =
    unavailable || state === "superseded"
      ? undefined
      : observation?.error || observation?.reconnecting || observation?.rollout?.message;
  const counts =
    unavailable || state === "superseded" || state === "error" ? undefined : observation?.rollout;
  const path = `${entry.clusterName} / ${entry.scope.namespace} / ${entry.target.name}`;
  const evidenceKind =
    unavailable || !expected.current
      ? undefined
      : state === "healthy"
        ? "replicaSets"
        : state === "aborted"
          ? "argoAnalysisRuns"
          : undefined;
  const tracked =
    state === "aborted" && expected.generation && counts?.current === expected.current && !counts.paused
      ? { generation: expected.generation, current: expected.current }
      : undefined;
  return (
    <li className="flex flex-wrap items-start gap-x-3 gap-y-1 px-3 py-1.5">
      <div className="min-w-0 flex-1 basis-52 space-y-1">
        <p className="truncate" title={path}>
          {path}
        </p>
        <div role="status" className="flex flex-wrap items-baseline gap-x-3 gap-y-0.5 text-weak">
          <span
            className={unavailable || attention ? "text-warn" : state === "healthy" ? "text-ok" : undefined}
          >
            {unavailable ? "原集群连接不可用" : rolloutObservationLabel(state, entry.rollback)}
          </span>
          {expected.current && <span className="break-all font-mono">目标版本 {expected.current}</span>}
          {counts?.readyReplicas !== undefined && (
            <span className="tabular-nums">就绪 Pod {counts.readyReplicas}</span>
          )}
          {counts?.updatedReplicas !== undefined && (
            <span className="tabular-nums">目标版本 Pod {counts.updatedReplicas}</span>
          )}
        </div>
        {detail && <p className="whitespace-pre-wrap break-words text-weak">{detail}</p>}
      </div>
      {!unavailable && (state === "error" || state === "expired") && (
        <button type="button" className="toolbar-button" onClick={() => setRead((value) => value + 1)}>
          继续跟踪
        </button>
      )}
      {!unavailable && tracked && (
        <>
          <button
            type="button"
            className="toolbar-button text-accent"
            disabled={!onRecover}
            onClick={() => onRecover?.(entry, "rolloutRetry", tracked)}
          >
            <RefreshCw size={14} aria-hidden="true" />
            预览再次重试
          </button>
          {counts?.canary && counts.stable && counts.stable !== tracked.current && (
            <button
              type="button"
              className="toolbar-button"
              disabled={!onRecover}
              onClick={() => onRecover?.(entry, "rolloutRollback", tracked)}
            >
              <Undo2 size={14} aria-hidden="true" />
              预览回退
            </button>
          )}
        </>
      )}
      {!unavailable && state === "aborted" && (
        <button type="button" className="toolbar-button" onClick={() => setRead((value) => value + 1)}>
          重新核对发布
        </button>
      )}
      {evidenceKind && (
        <button
          type="button"
          className="toolbar-button"
          aria-expanded={showEvidence}
          onClick={() => setShowEvidence((value) => !value)}
        >
          复查证据
        </button>
      )}
      <RolloutReviewShare
        scope={entry.scope}
        target={entry.target}
        expected={entry.expected}
        unavailable={unavailable}
      />
      <button
        type="button"
        className="toolbar-button"
        disabled={unavailable || !onOpen}
        onClick={() => onOpen?.(entry)}
      >
        查看 Rollout
      </button>
      <button
        type="button"
        className="toolbar-button"
        aria-label={`移除跟踪 ${path}`}
        title="移除跟踪"
        onClick={onRemove}
      >
        <X size={14} aria-hidden="true" />
      </button>
      {showEvidence && evidenceKind && (
        <RolloutEvidence
          key={evidenceKind}
          entry={entry}
          kind={evidenceKind}
          analysisRun={observation?.analysisRun}
          onOpen={onOpen}
        />
      )}
    </li>
  );
}

function RolloutEvidence({
  entry,
  kind,
  analysisRun,
  onOpen,
}: {
  entry: RolloutTracking;
  kind: "replicaSets" | "argoAnalysisRuns";
  analysisRun?: string;
  onOpen?: OpenTracking;
}) {
  const [request, setRequest] = useState<{ cursor?: string }>({});
  const [page, setPage] = useState<KubePage<KubeResourceRow>>();
  const [busy, setBusy] = useState(true);
  const [error, setError] = useState("");
  const isAnalysis = kind === "argoAnalysisRuns";
  const label = isAnalysis ? "同修订分析" : "目标 ReplicaSet";
  const detail = (row: KubeResourceRow, field: string) => row.details.find(([key]) => key === field)?.[1];
  useEffect(() => {
    let active = true;
    setError("");
    setBusy(true);
    void ipc
      .kubeResources(entry.scope, kind, request.cursor, entry.target.uid, entry.expected.current)
      .then(
        (page) => {
          if (!active) return;
          const matching = page.items.filter(
            (row) =>
              row.uid &&
              row.namespace === entry.scope.namespace &&
              row.related?.kind === "Rollout" &&
              row.related.name === entry.target.name &&
              row.related.uid === entry.target.uid &&
              detail(row, "Pod 模板哈希") === entry.expected.current,
          );
          setPage((previous) => ({
            ...page,
            items:
              request.cursor && previous
                ? [...new Map([...previous.items, ...matching].map((row) => [row.uid, row])).values()]
                : matching,
          }));
        },
        (error) => {
          if (active) setError(String(error));
        },
      )
      .finally(() => {
        if (active) setBusy(false);
      });
    return () => {
      active = false;
    };
  }, [entry, kind, request]);
  const rows = [...(page?.items ?? [])].sort(
    (a, b) =>
      Number(b.name === analysisRun) - Number(a.name === analysisRun) ||
      (detail(b, "创建时间") ?? "").localeCompare(detail(a, "创建时间") ?? ""),
  );
  const ambiguous = !isAnalysis && (rows.length > 1 || !!page?.limited);
  return (
    <section className="w-full min-w-0 space-y-1 border-t border-edge pt-1.5" aria-label={label}>
      <h4 className="font-medium">{label}</h4>
      {busy && (
        <p role="status" className="text-weak">
          正在读取…
        </p>
      )}
      {error && (
        <div className="flex flex-wrap items-center gap-2">
          <p role="alert" className="break-words text-warn">
            {error}
          </p>
          <button type="button" className="toolbar-button" onClick={() => setRequest({ ...request })}>
            重试读取
          </button>
        </div>
      )}
      {ambiguous && (
        <p role="alert" className="text-warn">
          目标 ReplicaSet 查询不完整或存在多个匹配，请在 Rollout 修订里核对。
        </p>
      )}
      {!busy && !error && !ambiguous && !rows.length && (
        <p className="text-weak">没有找到可复查的{label}。</p>
      )}
      {!ambiguous &&
        rows.map((row) => (
          <div key={row.uid} className="flex flex-wrap items-center gap-x-2 gap-y-1">
            <button
              type="button"
              className="kube-resource-link min-w-0 break-all text-left"
              disabled={!onOpen}
              onClick={() =>
                onOpen?.(entry, {
                  kind: isAnalysis ? "AnalysisRun" : "ReplicaSet",
                  name: row.name,
                  uid: row.uid,
                  namespace: row.namespace,
                })
              }
            >
              {row.name}
            </button>
            {isAnalysis && row.name === analysisRun && <span className="text-accent">本轮引用</span>}
            <span className="text-weak">
              {row.columns[0]}
              {!isAnalysis && " 就绪"}
            </span>
            {isAnalysis && <time className="text-weak">{detail(row, "创建时间")}</time>}
          </div>
        ))}
      {isAnalysis && page?.cursor && !error && (
        <button
          type="button"
          className="toolbar-button"
          disabled={busy}
          onClick={() => setRequest({ cursor: page.cursor })}
        >
          加载更多分析
        </button>
      )}
    </section>
  );
}
