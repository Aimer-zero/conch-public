import { useEffect, useState } from "react";
import { Diff, RefreshCw, Shield, Sparkles } from "lucide-react";
import { askAi } from "../../lib/agent/askAi";
import { useI18n } from "../../lib/i18n";
import type {
  KubeGitOpsInventory,
  KubeGitOpsResource,
  KubeGitOpsResourceRef,
  KubeCostAllocation,
  KubeCostBucket,
  KubeCostGrouping,
  KubeCostSource,
  KubeResourceMinutes,
  KubeMetricSource,
  KubePodRef,
  KubeResourceKind,
  KubeResourceLink,
  KubeResourceRow,
  KubePage,
  KubeScope,
  KubeVulnerability,
} from "../../lib/kube";
import { ipc } from "../../lib/ipc";
import { KubernetesDataTable } from "./KubernetesDataTable";
import { Select } from "../Select";
import { KubernetesCostHistory } from "./KubernetesCostHistory";
import { KubernetesCostEstimate } from "./KubernetesCostEstimate";
import { parseKubeServiceAddress } from "../../lib/kube";
import { KubeProperty } from "./KubernetesDrawer";

const field = "min-w-0 rounded border border-edge bg-raised px-2 py-1.5 text-xs";

export function KubernetesArgoOwner({
  scope,
  target,
  busy,
  onOpen,
}: {
  scope: KubeScope;
  target: KubePodRef & { argoTracking?: string; argoLabelHint?: string };
  busy: boolean;
  onOpen: (resource: KubeResourceLink) => void;
}) {
  const { context, namespace, connectionId, profile } = scope;
  const { name, uid, argoTracking, argoLabelHint } = target;
  const [lookup, setLookup] = useState(false);
  const tracking = argoTracking ?? (lookup ? argoLabelHint : undefined);
  const [result, setResult] = useState<KubeResourceLink | null>();
  const [error, setError] = useState("");
  useEffect(() => {
    if (!tracking) return;
    let active = true;
    setResult(undefined);
    setError("");
    const [group, kind] = tracking.split("/", 2);
    void ipc.kubeArgoOwner(scope, { name, uid }, group, kind).then(
      (owner) => {
        if (active) setResult(owner);
      },
      (reason) => {
        if (active) setError(String(reason));
      },
    );
    return () => {
      active = false;
    };
  }, [context, namespace, connectionId, profile, uid, name, tracking]);
  if ((!tracking && !argoLabelHint) || (result === null && !!argoTracking)) return null;
  return (
    <KubeProperty label="所属 Argo CD 应用">
      {!tracking ? (
        <button type="button" className="toolbar-button" disabled={busy} onClick={() => setLookup(true)}>
          按标签核对归属
        </button>
      ) : result === null ? (
        <span className="text-weak">未找到可确认的应用归属</span>
      ) : result ? (
        <button
          type="button"
          className="kube-resource-link min-w-0 break-all text-left"
          disabled={busy}
          onClick={() => onOpen(result)}
        >
          {result.namespace}/{result.name}
        </button>
      ) : (
        <span className={error ? "text-warn" : "text-weak"} title={error || undefined}>
          {error ? "无法核对应用归属" : "正在核对应用归属…"}
        </span>
      )}
    </KubeProperty>
  );
}

export function KubernetesGitOpsInventory({
  scope,
  kind,
  row,
  busy,
  onOpen,
}: {
  scope: KubeScope;
  kind: "argoApplications" | "fluxKustomizations" | "fluxHelmReleases";
  row: KubeResourceRow;
  busy: boolean;
  onOpen: (resource: KubeGitOpsResourceRef) => void;
}) {
  const { context, namespace, profile, connectionId } = scope;
  const { uid, name, resourceVersion } = row;
  const flux = kind !== "argoApplications";
  const [data, setData] = useState<KubeGitOpsInventory>();
  const [error, setError] = useState("");
  const [query, setQuery] = useState("");
  const [refresh, setRefresh] = useState(0);
  const [loading, setLoading] = useState(true);
  const [limit, setLimit] = useState(40);
  useEffect(() => {
    let active = true;
    setLoading(true);
    setError("");
    void ipc
      .kubeGitOpsInventory(scope, kind, { uid, name })
      .then(
        (data) => {
          if (active) setData(data);
        },
        (reason) => {
          if (active) {
            setData(undefined);
            setError(String(reason));
          }
        },
      )
      .finally(() => {
        if (active) setLoading(false);
      });
    return () => {
      active = false;
    };
  }, [context, namespace, profile, connectionId, kind, uid, name, resourceVersion, refresh]);

  const attention = (item: KubeGitOpsResource) =>
    item.sync === "OutOfSync" || item.prune || ["Missing", "Degraded", "Unknown"].includes(item.health);
  const filter = query.trim().toLowerCase();
  const items = (data?.items ?? [])
    .filter((item) =>
      [item.name, item.kind, item.namespace, item.sync, item.health].some((value) =>
        value.toLowerCase().includes(filter),
      ),
    )
    .sort(
      (a, b) =>
        Number(attention(b)) - Number(attention(a)) ||
        a.kind.localeCompare(b.kind) ||
        a.name.localeCompare(b.name),
    );

  return (
    <section
      className="mt-4 space-y-2 border-t border-edge pt-3"
      aria-label={flux ? "Flux 受管资源" : "Argo CD 受管资源"}
    >
      <div className="flex items-center justify-between gap-2">
        <h4 className="font-semibold">
          {flux ? "上次应用的资源" : "受管资源"}{" "}
          {data?.reported && <span className="text-weak">· {data.items.length}</span>}
        </h4>
        <button
          type="button"
          className="toolbar-button"
          aria-label="刷新受管资源"
          disabled={loading}
          onClick={() => setRefresh((value) => value + 1)}
        >
          <RefreshCw size={14} />
        </button>
      </div>
      {data && (
        <p className="break-words text-weak">
          目标集群 {data.destination || "待确认"}
          {!data.local && " · 在对应集群查看资源详情"}
          {data.local && !data.current && (flux ? " · 等待控制器观察当前配置" : " · 等待控制器确认目标")}
        </p>
      )}
      {data?.healthInTree && (
        <p className={data.healthError ? "text-warn" : "text-weak"} title={data.healthError}>
          {data.healthError
            ? "暂时无法读取 Argo CD 资源树，显示已知的同步状态。"
            : "健康状态来自 Argo CD 资源树。"}
        </p>
      )}
      {error && (
        <p role="alert" className="break-words text-warn">
          {error}
        </p>
      )}
      {loading && !data && (
        <p role="status" className="text-weak">
          正在读取受管资源…
        </p>
      )}
      {!!data?.items.length && (
        <input
          type="search"
          className={`${field} w-full`}
          aria-label="搜索受管资源"
          placeholder={flux ? "搜索名称、类型或命名空间" : "搜索名称、类型、命名空间或状态"}
          value={query}
          onChange={(event) => {
            setQuery(event.target.value);
            setLimit(40);
          }}
        />
      )}
      {data && !items.length && (
        <p className="text-weak">
          {filter ? "没有匹配的资源。" : data.reported ? "控制器清单为空。" : "控制器尚未报告受管资源。"}
        </p>
      )}
      {items.length > 0 && (
        <ul className="divide-y divide-edge">
          {items
            .slice(0, limit)
            .map(({ group, version, kind, namespace, name, sync, health, message, hook, prune, canOpen }) => {
              const resource = { group, version, kind, namespace, name };
              return (
                <li key={JSON.stringify(resource)} className="grid gap-1 py-2">
                  <div className="flex flex-wrap items-baseline justify-between gap-x-3 gap-y-1">
                    {canOpen ? (
                      <button
                        type="button"
                        className="kube-resource-link min-w-0 break-all text-left"
                        disabled={busy || loading}
                        onClick={() => onOpen(resource)}
                      >
                        {name}
                      </button>
                    ) : (
                      <span className="break-all">{name}</span>
                    )}
                    {!flux && (
                      <span
                        className={
                          sync === "OutOfSync" || prune || ["Missing", "Degraded"].includes(health)
                            ? "text-warn"
                            : "text-weak"
                        }
                      >
                        {sync || "未报告同步状态"}
                        {health && ` · ${health}`}
                      </span>
                    )}
                  </div>
                  <p className="break-words text-weak" title={[group, version].filter(Boolean).join("/")}>
                    {kind} · {namespace || "集群级"}
                    {hook && " · Hook"}
                    {prune && " · 待清理"}
                  </p>
                  {message && <p className="break-words text-weak">{message}</p>}
                </li>
              );
            })}
        </ul>
      )}
      {items.length > limit && (
        <button type="button" className="toolbar-button" onClick={() => setLimit((value) => value + 40)}>
          显示更多资源
        </button>
      )}
    </section>
  );
}

export function KubernetesGitOpsDiff({
  scope,
  kind,
  row,
}: {
  scope: KubeScope;
  kind: KubeResourceKind;
  row: KubeResourceRow;
}) {
  const [directory, setDirectory] = useState("");
  const [result, setResult] = useState<string>();
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const flux = kind === "fluxKustomizations";
  return (
    <section className="mt-4 space-y-2 border-t border-edge pt-3" aria-label="GitOps 差异">
      {flux && (
        <label className="grid gap-1">
          本地检出目录
          <input
            className={field}
            placeholder="与 Flux spec.path 对应的绝对路径"
            value={directory}
            onChange={(event) => setDirectory(event.target.value)}
            disabled={busy}
          />
        </label>
      )}
      <button
        className="toolbar-button"
        disabled={busy || (flux && !directory.trim())}
        onClick={() => {
          setBusy(true);
          setError("");
          setResult(undefined);
          void ipc
            .kubeGitOpsDiff(scope, kind, row, flux ? directory.trim() : undefined)
            .then(setResult, (reason) => setError(String(reason)))
            .finally(() => setBusy(false));
        }}
      >
        <Diff size={14} />
        {busy ? "正在比较…" : "比较期望与实时资源"}
      </button>
      {error && (
        <p role="alert" className="whitespace-pre-wrap break-words text-danger">
          {error}
        </p>
      )}
      {result !== undefined && (
        <pre className="max-h-96 overflow-auto whitespace-pre-wrap break-words border border-edge bg-bg p-2 font-mono select-text">
          {result || "未发现差异。"}
        </pre>
      )}
    </section>
  );
}

export function KubernetesRolloutRevisions({
  scope,
  row,
  onOpen,
}: {
  scope: KubeScope;
  row: KubeResourceRow;
  onOpen: (link: KubeResourceLink) => void;
}) {
  const { context, namespace, profile, connectionId } = scope;
  const [page, setPage] = useState<KubePage<KubeResourceRow>>();
  const [error, setError] = useState("");
  const [request, requestPage] = useState<{ cursor?: string }>({});
  const [loading, setLoading] = useState(true);
  useEffect(() => {
    let active = true;
    setError("");
    setLoading(true);
    void ipc
      .kubeResources(scope, "replicaSets", request.cursor, row.uid)
      .then(
        (result) => {
          if (active)
            setPage((previous) =>
              request.cursor && previous
                ? {
                    ...result,
                    items: [
                      ...new Map(
                        [...previous.items, ...result.items].map((item) => [item.uid, item]),
                      ).values(),
                    ],
                  }
                : result,
            );
        },
        (error) => {
          if (active) setError(String(error));
        },
      )
      .finally(() => {
        if (active) setLoading(false);
      });
    return () => {
      active = false;
    };
  }, [context, namespace, profile, connectionId, row.uid, row.resourceVersion, request]);
  const property = (item: KubeResourceRow, label: string) => item.details.find(([key]) => key === label)?.[1];
  const stable = property(row, "稳定版本");
  const current = property(row, "当前版本");
  const activeRevision = property(row, "活动版本");
  const previewRevision = property(row, "预览版本");
  const sets = [...(page?.items ?? [])].sort(
    (a, b) => (Number(property(b, "修订")) || 0) - (Number(property(a, "修订")) || 0),
  );
  return (
    <section className="mt-4 border-t border-edge pt-3" aria-label="发布修订">
      <h4 className="font-semibold">修订</h4>
      {error && (
        <p role="alert" className="break-words text-warn">
          {error}
        </p>
      )}
      {!page && !error && (
        <p role="status" className="py-2 text-weak">
          正在读取 ReplicaSets…
        </p>
      )}
      {page?.limited && <p className="text-warn">仅显示已读取的 ReplicaSets。</p>}
      {page && !page.limited && !sets.length && (
        <p className="py-2 text-weak">没有找到此 Rollout 的 ReplicaSets。</p>
      )}
      <ul className="divide-y divide-edge">
        {sets.map((set) => {
          const hash = property(set, "Pod 模板哈希");
          const revision = property(set, "修订");
          const role = !hash
            ? "未知"
            : hash === activeRevision
              ? "活动"
              : hash === previewRevision
                ? "预览"
                : hash === stable
                  ? "稳定"
                  : hash === current
                    ? row.columns[1] === "Canary"
                      ? "金丝雀"
                      : "当前"
                    : "历史";
          return (
            <li key={set.uid} className="flex flex-wrap items-center gap-2 py-2">
              <button
                type="button"
                className="kube-resource-link min-w-0 truncate text-left"
                title={set.name}
                onClick={() =>
                  onOpen({ kind: "ReplicaSet", name: set.name, uid: set.uid, namespace: set.namespace })
                }
              >
                {set.name}
              </button>
              <span className="ml-auto text-weak">
                {role} · {set.columns[0]} 就绪{revision && ` · 修订 ${revision}`}
              </span>
            </li>
          );
        })}
      </ul>
      {page?.cursor && (
        <button
          type="button"
          className="toolbar-button"
          disabled={loading}
          onClick={() => requestPage({ cursor: page.cursor })}
        >
          加载更多修订
        </button>
      )}
    </section>
  );
}

const gitOpsChildren = {
  argoAnalysisRuns: { label: "分析运行", resource: "AnalysisRun", message: "消息" },
  argoExperiments: { label: "实验", resource: "Experiment", message: "实验消息" },
  argoApplications: { label: "生成的 Applications", resource: "ArgoApplication", message: "同步消息" },
};

export function KubernetesGitOpsChildren({
  scope,
  row,
  onOpen,
  onRetry,
  onRollback,
  kind = "argoAnalysisRuns",
}: {
  scope: KubeScope;
  row: KubeResourceRow;
  onOpen: (target: KubeResourceLink) => void;
  onRetry?: () => void;
  onRollback?: () => void;
  kind?: keyof typeof gitOpsChildren;
}) {
  const { context, connectionId, namespace, profile } = scope;
  const [loaded, setPage] = useState<{ key: string; page: KubePage<KubeResourceRow> }>();
  const [error, setError] = useState("");
  const [loading, setLoading] = useState(true);
  const [request, requestPage] = useState<{ cursor?: string; key?: string }>({});
  const { label, resource, message: messageField } = gitOpsChildren[kind];
  const revisionKey = JSON.stringify([
    context,
    connectionId,
    namespace,
    profile,
    row.uid,
    row.resourceVersion,
    kind,
  ]);
  const page = loaded?.key === revisionKey ? loaded.page : undefined;
  useEffect(() => {
    let active = true;
    setError("");
    setLoading(true);
    const next = request.key === revisionKey ? request.cursor : undefined;
    void ipc
      .kubeResources(scope, kind, next, row.uid)
      .then(
        (result) => {
          if (active)
            setPage((current) => ({
              key: revisionKey,
              page:
                next && current?.key === revisionKey
                  ? { ...result, items: [...current.page.items, ...result.items] }
                  : result,
            }));
        },
        (error) => {
          if (active) setError(String(error));
        },
      )
      .finally(() => {
        if (active) setLoading(false);
      });
    return () => {
      active = false;
    };
  }, [revisionKey, request]);
  const runs = [...(page?.items ?? [])].sort((a, b) => {
    const created = (run: KubeResourceRow) => run.details.find(([label]) => label === "创建时间")?.[1] ?? "";
    return created(b).localeCompare(created(a));
  });
  const detail = (item: KubeResourceRow, key: string) => item.details.find(([label]) => label === key)?.[1];
  const current = detail(row, "当前版本");
  const stepRun = detail(row, "当前步骤分析");
  const currentRun =
    kind === "argoAnalysisRuns" &&
    row.attention &&
    runs.find((run) =>
      stepRun
        ? run.name === stepRun
        : current && current !== detail(row, "稳定版本") && detail(run, "Pod 模板哈希") === current,
    );
  const failure = currentRun && currentRun.attention ? currentRun : undefined;
  return (
    <section
      className="border-b border-edge px-4 py-3"
      aria-label={kind === "argoApplications" ? label : `关联${label}`}
    >
      <div className="flex items-center justify-between gap-2">
        <h4 className="font-semibold">{label}</h4>
        <button
          type="button"
          className="toolbar-button"
          aria-label={`刷新${label}`}
          disabled={loading}
          onClick={() => requestPage({})}
        >
          <RefreshCw size={14} />
        </button>
      </div>
      {error && (
        <p role="alert" className="break-words text-warn">
          {error}
        </p>
      )}
      {page?.limited && <p className="text-warn">只显示已读取的{label}。</p>}
      {!page && !error && (
        <p role="status" className="py-2 text-weak">
          正在读取{label}…
        </p>
      )}
      {page && !page.limited && !runs.length && !error && (
        <p className="py-2 text-weak">没有找到关联{label}。</p>
      )}
      {failure && (
        <section
          aria-label="当前发布分析失败"
          className="mt-2 space-y-1 rounded border border-edge bg-bg p-2"
        >
          <div className="flex flex-wrap items-center gap-2">
            <h5 className="font-semibold text-warn">当前发布分析失败 · {failure.columns[0]}</h5>
            {(onRetry || onRollback) && (
              <div className="ml-auto flex flex-wrap gap-1">
                {onRetry && (
                  <button type="button" className="toolbar-button bg-accent/15 text-accent" onClick={onRetry}>
                    <RefreshCw size={14} aria-hidden="true" />
                    重试当前发布
                  </button>
                )}
                {onRollback && (
                  <button type="button" className="toolbar-button" onClick={onRollback}>
                    回退到稳定版本
                  </button>
                )}
              </div>
            )}
          </div>
          {detail(failure, "消息") && <p className="break-words text-weak">{detail(failure, "消息")}</p>}
          {detail(failure, "最近一次测量") && (
            <pre className="max-h-40 overflow-auto whitespace-pre-wrap break-words font-mono text-weak">
              {detail(failure, "最近一次测量")}
            </pre>
          )}
        </section>
      )}
      <ul className="divide-y divide-edge">
        {runs.map((run) => {
          const message = detail(run, messageField);
          const status =
            kind === "argoApplications"
              ? run.columns.slice(0, 2).filter(Boolean).join(" · ")
              : run.columns[0];
          return (
            <li key={run.uid} className="py-2">
              <div className="flex items-center justify-between gap-2">
                <button
                  type="button"
                  className="kube-resource-link min-w-0 truncate text-left"
                  title={run.name}
                  onClick={() =>
                    onOpen({ kind: resource, name: run.name, uid: run.uid, namespace: run.namespace })
                  }
                >
                  {run.name}
                </button>
                <span className={run.attention ? "text-warn" : "text-weak"}>{status || "待上报"}</span>
              </div>
              {message && <p className="mt-1 break-words text-weak">{message}</p>}
            </li>
          );
        })}
      </ul>
      {page?.cursor && (
        <button
          type="button"
          className="toolbar-button"
          disabled={loading}
          onClick={() => requestPage({ cursor: page.cursor, key: revisionKey })}
        >
          加载更多{label}
        </button>
      )}
    </section>
  );
}

export function KubernetesVulnerabilityDetail({ scope, row }: { scope: KubeScope; row: KubeResourceRow }) {
  const [data, setData] = useState<KubeVulnerability[]>();
  const [error, setError] = useState("");
  const [query, setQuery] = useState("");
  const { context, profile, namespace, connectionId } = scope;
  const { uid, name } = row;
  useEffect(() => {
    let active = true;
    void ipc.kubeVulnerabilities(scope, { uid, name }).then(
      (data) => {
        if (active) setData(data);
      },
      (reason) => {
        if (active) setError(String(reason));
      },
    );
    return () => {
      active = false;
    };
  }, [context, profile, namespace, connectionId, uid, name]);
  const filter = query.trim().toLowerCase();
  const visible = data?.filter((item) =>
    [item.id, item.package, item.severity, item.title].some((value) => value.toLowerCase().includes(filter)),
  );
  return (
    <section className="mt-4 space-y-2" aria-label="漏洞详情">
      <h4 className="flex items-center gap-2 font-semibold">
        <Shield size={14} />
        Trivy 扫描结果 {data ? `· ${data.length} 项` : ""}
      </h4>
      {error && (
        <p role="alert" className="break-words text-danger">
          {error}
        </p>
      )}
      {!data && !error && <p role="status">读取报告…</p>}
      {!!data?.length && (
        <input
          type="search"
          className={`${field} w-full`}
          placeholder="搜索 CVE、软件包或严重级别"
          aria-label="搜索漏洞"
          value={query}
          onChange={(event) => setQuery(event.target.value)}
        />
      )}
      {visible?.length === 0 && (
        <p className="text-weak">{data?.length ? "没有匹配的漏洞。" : "报告未列出漏洞。"}</p>
      )}
      <ul className="divide-y divide-edge">
        {visible?.map((item, index) => (
          <li key={`${item.id}/${item.package}/${index}`} className="py-2">
            <p className="break-all font-mono">
              {item.id} ·{" "}
              <span className={["CRITICAL", "HIGH"].includes(item.severity) ? "text-warn" : "text-weak"}>
                {item.severity}
              </span>
            </p>
            <p className="break-all text-weak">
              {item.package} {item.installed}
              {item.fixed && ` → ${item.fixed}`}
            </p>
            <p className="break-words">{item.title}</p>
          </li>
        ))}
      </ul>
    </section>
  );
}
const sourceLabel = (source: KubeMetricSource) => `${source.namespace}/${source.name}:${source.port}`;
const amount = (value: number | null) =>
  value === null
    ? "—"
    : value.toLocaleString(undefined, { minimumFractionDigits: 2, maximumFractionDigits: 4 });
type CostPreference = "auto" | "estimate" | "off" | KubeCostSource;
const costGroups = { namespace: "命名空间", pod: "Pod", node: "节点" } as const;
const costOnlyGroups = new Set(["__idle__", "__unmounted__", "__shared__", "__external__"]);
const isWorkloadCost = (row: KubeCostAllocation) =>
  !row.name.split("/").some((part) => costOnlyGroups.has(part));

function combinedMinutes(rows: KubeCostAllocation[], field: "cpuResourceMinutes" | "ramResourceMinutes") {
  if (!rows.length) return null;
  let used = 0;
  let requested = 0;
  for (const row of rows) {
    const sample = row[field];
    if (!sample) return null;
    used += sample.used;
    requested += sample.requested;
  }
  return { used, requested };
}

function efficiency(sample: KubeResourceMinutes | null | undefined) {
  if (!sample || sample.requested <= 0) return undefined;
  const ratio = sample.used / sample.requested;
  return Number.isFinite(ratio) ? ratio : undefined;
}

function efficiencyText(sample: KubeResourceMinutes | null | undefined) {
  const ratio = efficiency(sample);
  if (ratio === undefined) return sample?.requested === 0 ? "无请求量" : "—";
  return ratio.toLocaleString(undefined, { style: "percent", maximumFractionDigits: 1 });
}

function readCostPreference(key: string): CostPreference {
  try {
    const value = JSON.parse(localStorage.getItem(key) ?? "null");
    if (value === "estimate" || value === "off") return value;
    if (value?.provider === "kubecost" || value?.provider === "opencost") {
      const service = parseKubeServiceAddress(value.address);
      if (service) return { ...service, provider: value.provider };
    }
  } catch {}
  return "auto";
}

export function KubernetesCost({ scope }: { scope: KubeScope }) {
  const { context, profile, connectionId } = scope;
  const settingsKey = `conch.kube.cost.source.${JSON.stringify([context, profile, connectionId])}`;
  const [preference, setPreference] = useState(() => readCostPreference(settingsKey));
  const pinned = typeof preference === "object" ? preference : undefined;
  const off = preference === "off";
  const [configure, setConfigure] = useState(false);
  const [draft, setDraft] = useState(pinned ? sourceLabel(pinned) : "");
  const [provider, setProvider] = useState<"kubecost" | "opencost">(pinned?.provider ?? "kubecost");
  const [sources, setSources] = useState<KubeCostSource[]>();
  const rangeKey = `conch.kube.cost.window.${JSON.stringify([context, profile, connectionId])}`;
  const [window, setWindow] = useState(() => {
    try {
      const saved = localStorage.getItem(rangeKey);
      if (saved === "7d" || saved === "30d") return saved;
    } catch {}
    return "24h";
  });
  const [grouping, setGrouping] = useState<KubeCostGrouping>("namespace");
  const [includeIdle, setIncludeIdle] = useState(true);
  const [result, setResult] = useState<{
    source: KubeCostSource;
    grouping: KubeCostGrouping;
    window: string;
    rows: KubeCostAllocation[];
    buckets?: KubeCostBucket[];
    historyError?: string;
  }>();
  const [error, setError] = useState("");
  const [failures, setFailures] = useState<string[]>([]);
  const [fallback, setFallback] = useState(false);
  const [revision, reload] = useState(0);
  const [active, setActive] = useState("");
  const estimate = preference === "estimate" || (preference === "auto" && fallback);
  useEffect(() => {
    let alive = true;
    const target = { context, profile, connectionId, namespace: "" };
    if (preference === "auto") setSources(undefined);
    setResult(undefined);
    setFailures([]);
    setFallback(false);
    setError("");
    async function read() {
      if (preference === "off" || preference === "estimate") return;
      const automatic = preference === "auto";
      const candidates = automatic ? await ipc.kubeCostSources(target) : [preference];
      if (!alive) return;
      if (automatic) setSources(candidates);
      const skipped: string[] = [];
      for (const candidate of candidates) {
        try {
          let rows: KubeCostAllocation[];
          let buckets: KubeCostBucket[] | undefined;
          let historyError: string | undefined;
          try {
            ({ rows, buckets } = await ipc.kubeCostReport(target, candidate, window, includeIdle, grouping));
          } catch (reason) {
            if (!alive) return;
            historyError = String(reason);
            rows = await ipc.kubeCostAllocations(target, candidate, window, includeIdle, grouping);
          }
          if (alive) {
            setFailures(skipped);
            setResult({
              source: candidate,
              grouping,
              window,
              rows: [...rows].sort((a, b) => b.total - a.total),
              buckets,
              historyError,
            });
          }
          return;
        } catch (reason) {
          if (!alive) return;
          if (!automatic) throw reason;
          skipped.push(`${sourceLabel(candidate)} · ${String(reason)}`);
        }
      }
      if (alive) {
        setFailures(skipped);
        if (grouping === "namespace") setFallback(true);
        else setError(`当前成本服务未能按${costGroups[grouping]}返回费用，可切回命名空间查看用量估算。`);
      }
    }
    void read().catch((reason) => {
      if (alive) setError(String(reason));
    });
    return () => {
      alive = false;
    };
  }, [context, profile, connectionId, preference, window, includeIdle, grouping, revision]);
  const parsed = parseKubeServiceAddress(draft);
  function choose(value: CostPreference) {
    setConfigure(false);
    if (
      value === preference ||
      (typeof value === "object" &&
        pinned &&
        value.provider === pinned.provider &&
        sourceLabel(value) === sourceLabel(pinned))
    )
      return;
    setPreference(value);
    setResult(undefined);
    setError("");
    setFailures([]);
    setFallback(false);
    if (typeof value === "object") {
      setDraft(sourceLabel(value));
      setProvider(value.provider ?? "opencost");
    }
    try {
      if (value === "auto") localStorage.removeItem(settingsKey);
      else
        localStorage.setItem(
          settingsKey,
          JSON.stringify(
            typeof value === "object"
              ? { address: sourceLabel(value), provider: value.provider ?? "opencost" }
              : value,
          ),
        );
    } catch {}
  }
  const { t } = useI18n();
  const source = result?.source ?? pinned;
  const rows = result?.grouping === grouping ? result.rows : undefined;
  const totalCost = rows?.reduce((sum, row) => sum + row.total, 0) ?? 0;
  const workloads = rows?.filter(isWorkloadCost) ?? [];
  const idleRows = rows?.filter((row) => row.name === "__idle__" || row.name.endsWith("/__idle__"));
  const idleCost = idleRows?.length ? idleRows.reduce((sum, row) => sum + row.total, 0) : null;
  const idleShare =
    idleCost !== null && totalCost > 0
      ? (idleCost / totalCost).toLocaleString(undefined, { style: "percent", maximumFractionDigits: 1 })
      : null;
  const handleAskAiSavings = () => {
    const topLines = (rows ?? [])
      .slice()
      .sort((a, b) => b.total - a.total)
      .slice(0, 8)
      .map(
        (r) =>
          `- ${r.name}: total=${amount(r.total)}, cpu=${amount(r.cpu)}, ram=${amount(r.ram)}, storage=${amount(r.storage)}, network=${amount(r.network)}, cpuEff=${isWorkloadCost(r) ? efficiencyText(r.cpuResourceMinutes) : "n/a"}, memEff=${isWorkloadCost(r) ? efficiencyText(r.ramResourceMinutes) : "n/a"}`,
      );
    const summary = [
      `Cluster: ${scope.context || scope.connectionId || "active"} | Window: ${window} | Grouping: ${grouping} | Source: ${source ? `${source.provider ?? "opencost"} (${sourceLabel(source)})` : "estimate"}`,
      `Total: ${amount(totalCost)} | Idle: ${idleCost !== null ? `${amount(idleCost)} (${idleShare ?? "—"})` : "n/a"} | CPU Eff: ${efficiencyText(combinedMinutes(workloads, "cpuResourceMinutes"))} | Mem Eff: ${efficiencyText(combinedMinutes(workloads, "ramResourceMinutes"))}`,
      ...(topLines.length ? ["Top spend items:", ...topLines] : []),
    ].join("\n");
    askAi({
      kubeScope: scope,
      prompt: t("kubeCost.askAiPrompt"),
      selection: summary,
      autoSend: true,
    });
  };
  const options = [...(sources ?? [])];
  if (pinned && !options.some((item) => sourceLabel(item) === sourceLabel(pinned))) options.push(pinned);
  return (
    <section aria-label="成本监控" className="min-w-0 text-xs">
      <div className="flex flex-wrap items-center gap-2 border-b border-edge px-4 py-2.5">
        <Select
          aria-label="成本来源"
          value={pinned ? sourceLabel(pinned) : String(preference)}
          options={[
            { value: "auto", label: "自动选择" },
            ...options.map((item) => ({
              value: sourceLabel(item),
              label: `${item.provider === "kubecost" ? "Kubecost" : "OpenCost"} · ${sourceLabel(item)}`,
            })),
            { value: "estimate", label: "按用量估算" },
            { value: "off", label: "关闭成本监控" },
          ]}
          onValueChange={(value) => {
            if (value === "auto" || value === "estimate" || value === "off") choose(value);
            else {
              const match = options.find((item) => sourceLabel(item) === value);
              if (match) choose(match);
            }
          }}
        />
        <Select
          aria-label="成本时间范围"
          disabled={off}
          value={window}
          options={["24h", "7d", "30d"].map((value) => ({ value, label: value }))}
          onValueChange={(value) => {
            setWindow(value);
            try {
              localStorage.setItem(rangeKey, value);
            } catch {}
          }}
        />
        <Select
          aria-label="成本分组"
          disabled={estimate || off}
          value={estimate ? "namespace" : grouping}
          options={Object.entries(costGroups).map(([value, label]) => ({ value, label }))}
          onValueChange={(value) => {
            if (value === "namespace" || value === "pod" || value === "node") {
              setActive("");
              setGrouping(value);
            }
          }}
        />
        <button
          type="button"
          className="toolbar-button"
          aria-expanded={configure}
          onClick={() => setConfigure(!configure)}
        >
          指定成本服务
        </button>
        <label className="flex items-center gap-1">
          <input
            type="checkbox"
            disabled={estimate || off}
            checked={includeIdle}
            onChange={(event) => setIncludeIdle(event.target.checked)}
          />
          包含闲置容量
        </label>
        <button className="toolbar-button" disabled={off} onClick={() => reload((value) => value + 1)}>
          <RefreshCw size={14} />
          刷新成本
        </button>
        <button
          type="button"
          className="toolbar-button"
          disabled={off || (!estimate && !rows?.length)}
          onClick={handleAskAiSavings}
        >
          <Sparkles size={14} aria-hidden="true" />
          {t("kubeCost.askAi")}
        </button>
      </div>
      {configure && (
        <form
          className="flex flex-wrap items-center gap-2 border-b border-edge px-4 py-2"
          onSubmit={(event) => {
            event.preventDefault();
            if (parsed) choose({ ...parsed, provider });
          }}
        >
          <Select
            aria-label="成本服务类型"
            value={provider}
            options={[
              { value: "kubecost", label: "Kubecost" },
              { value: "opencost", label: "OpenCost" },
            ]}
            onValueChange={(value) => setProvider(value === "opencost" ? "opencost" : "kubecost")}
          />
          <input
            aria-label="成本服务地址"
            placeholder="namespace/service:port"
            className="rounded border border-edge bg-raised px-2 py-1.5"
            value={draft}
            onChange={(event) => setDraft(event.target.value)}
          />
          <button type="submit" className="toolbar-button" disabled={!parsed}>
            使用服务
          </button>
          {pinned && (
            <button type="button" className="toolbar-button" onClick={() => choose("auto")}>
              恢复自动发现
            </button>
          )}
        </form>
      )}
      {estimate && <KubernetesCostEstimate scope={scope} window={window} revision={revision} />}
      {source && !estimate && (
        <p className="border-b border-edge px-4 py-2 text-weak">
          {source.provider === "kubecost" ? "Kubecost" : "OpenCost"} · {sourceLabel(source)} · 按
          {costGroups[grouping]}分摊 · 使用成本服务的计价单位
        </p>
      )}
      {off && (
        <p className="p-4 text-weak" role="status">
          此集群已关闭成本监控。
        </p>
      )}
      {preference === "auto" && !sources && !error && (
        <p className="p-4 text-weak" role="status">
          正在查找 Kubecost 和 OpenCost 服务…
        </p>
      )}
      {preference === "auto" && !estimate && sources?.length === 0 && (
        <p className="p-4 text-weak">未发现 Kubecost 或 OpenCost 服务。</p>
      )}
      {failures.length > 0 && (
        <details className="px-4 py-2 text-warn">
          <summary>有 {failures.length} 个成本服务未能返回数据</summary>
          {failures.map((message) => (
            <p key={message} className="break-words">
              {message}
            </p>
          ))}
        </details>
      )}
      {error && (
        <p className="p-4 text-warn" role="alert">
          {error}
        </p>
      )}
      {!off && !estimate && (pinned || sources?.length) && !rows && !error ? (
        <p className="p-4 text-weak" role="status">
          读取分摊成本…
        </p>
      ) : null}
      {source && !estimate && rows && (
        <>
          <dl className="flex flex-wrap gap-x-6 gap-y-1 border-b border-edge px-4 py-2">
            <div className="flex items-baseline gap-2">
              <dt>总成本</dt>
              <dd className="font-mono font-semibold">{amount(totalCost)}</dd>
            </div>
            {includeIdle && (
              <div className="flex items-baseline gap-2">
                <dt>闲置成本</dt>
                <dd className="font-mono">
                  {idleCost === null ? "数据源未单列" : amount(idleCost)}
                  {idleShare !== null && <span className="ml-2 text-weak">占总成本 {idleShare}</span>}
                </dd>
              </div>
            )}
            {(["cpuResourceMinutes", "ramResourceMinutes"] as const).map((field) => (
              <div
                key={field}
                className="flex items-baseline gap-2"
                title="所选时段内工作负载的累计用量 ÷ 累计请求量"
              >
                <dt>{field === "cpuResourceMinutes" ? "集群 CPU 效率" : "集群内存效率"}</dt>
                <dd className="font-mono">{efficiencyText(combinedMinutes(workloads, field))}</dd>
              </div>
            ))}
          </dl>
          {result && (
            <KubernetesCostHistory
              window={result.window}
              buckets={result.buckets}
              error={result.historyError}
            />
          )}
          <KubernetesDataTable
            label={`${costGroups[grouping]}成本`}
            items={rows.map((row) => ({ ...row, uid: row.name }))}
            columns={[
              { label: "CPU", sortValue: (row) => row.cpu ?? undefined },
              { label: "内存", sortValue: (row) => row.ram ?? undefined },
              { label: "存储", extra: true, sortValue: (row) => row.storage ?? undefined },
              { label: "网络", extra: true, sortValue: (row) => row.network ?? undefined },
              { label: "总计", sortValue: (row) => row.total },
              {
                label: "CPU 效率",
                sortValue: (row) => (isWorkloadCost(row) ? efficiency(row.cpuResourceMinutes) : undefined),
              },
              {
                label: "内存效率",
                sortValue: (row) => (isWorkloadCost(row) ? efficiency(row.ramResourceMinutes) : undefined),
              },
            ]}
            values={(row) => [
              amount(row.cpu),
              amount(row.ram),
              amount(row.storage),
              amount(row.network),
              amount(row.total),
              isWorkloadCost(row) ? efficiencyText(row.cpuResourceMinutes) : "—",
              isWorkloadCost(row) ? efficiencyText(row.ramResourceMinutes) : "—",
            ]}
            selected={active}
            rowLabel={(row) => row.name}
            onSelect={(row) => setActive(row.uid)}
            empty="此时段没有分配数据。"
          />
        </>
      )}
    </section>
  );
}
