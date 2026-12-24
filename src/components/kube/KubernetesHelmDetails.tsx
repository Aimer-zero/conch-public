import { useEffect, useMemo, useRef, useState } from "react";
import { diffLines } from "diff";
import {
  Columns2,
  FileCode,
  FileDiff,
  History,
  RefreshCw,
  RotateCcw,
  ShieldAlert,
  Trash2,
} from "lucide-react";
import { ipc, type HelmDiffPreview } from "../../lib/ipc";
import type { KubeScope } from "../../lib/kube";
import type { HelmAction, HelmRevision } from "../../lib/operations";
import { readClusterPrefs } from "../../lib/kubeClusterPrefs";
import { Select } from "../Select";
import { HelmValuesEditor } from "./HelmValuesEditor";
import { useI18n } from "../../lib/i18n";

const field = "rounded border border-edge bg-raised px-2.5 py-2 text-xs";

function UnifiedManifestDiff({ diff }: { diff: HelmDiffPreview }) {
  const rawDiff = diff.diff ?? diff.unified_diff ?? "";
  const lines = useMemo(() => (rawDiff ? rawDiff.split("\n") : []), [rawDiff]);
  const summaryText =
    diff.summary ||
    (diff.added !== undefined || diff.removed !== undefined
      ? `+${diff.added ?? 0} / -${diff.removed ?? 0}${diff.changedResources?.length ? ` · ${diff.changedResources.length} 个资源变更` : ""}`
      : "");
  return (
    <section
      aria-label="渲染清单 Diff (helm diff)"
      className="space-y-1.5 rounded border border-edge bg-panel p-2.5"
    >
      <div className="flex flex-wrap items-center justify-between gap-2 text-[11px]">
        <span className="font-medium text-neutral-100">渲染清单 Diff（helm diff）</span>
        {summaryText && <span className="font-mono text-weak">{summaryText}</span>}
      </div>
      {!!diff.changedResources?.length && (
        <div className="flex flex-wrap gap-1">
          {diff.changedResources.map((res) => (
            <span
              key={res}
              className="rounded border border-edge bg-bg px-1.5 py-0.5 font-mono text-[10px] text-accent"
            >
              {res}
            </span>
          ))}
        </div>
      )}
      <div className="max-h-60 overflow-auto rounded border border-edge bg-bg p-2 font-mono text-[11px]">
        {lines.length === 0 ? (
          <p className="text-weak">目标渲染清单与线上实时清单完全一致，无变更。</p>
        ) : (
          lines.map((line, idx) => {
            const cls =
              line.startsWith("+++") || line.startsWith("---")
                ? "text-weak font-semibold"
                : line.startsWith("@@")
                  ? "text-accent bg-accent/12"
                  : line.startsWith("+")
                    ? "bg-ok/10 text-ok"
                    : line.startsWith("-")
                      ? "bg-danger/10 text-danger"
                      : "text-neutral-300";
            return (
              <div key={idx} className={`whitespace-pre px-1.5 ${cls}`}>
                {line || "\u00a0"}
              </div>
            );
          })
        )}
      </div>
    </section>
  );
}

export function KubernetesHelmDetails({
  scope,
  release,
  summary,
  onChanged,
}: {
  scope: KubeScope;
  release: string;
  summary?: Pick<HelmRevision, "revision" | "status">;
  onChanged: () => void;
}) {
  const { context, namespace, profile, connectionId } = scope;
  const [history, setHistory] = useState<HelmRevision[]>([]);
  const { t } = useI18n();
  const historyCache = useRef("");
  const [historyLoading, setHistoryLoading] = useState(false);
  const [historyOpen, setHistoryOpen] = useState(!summary);
  const [query, setQuery] = useState("");
  const [limit, setLimit] = useState(20);
  const [valuesOpen, setValuesOpen] = useState(false);
  const [form, setForm] = useState(false);
  const [chart, setChart] = useState("");
  const [version, setVersion] = useState("");
  const [baselineValues, setBaselineValues] = useState("");
  const [values, setValues] = useState("");
  const [showDiff, setShowDiff] = useState(false);
  const [defaultValues, setDefaultValues] = useState<string | null>(null);
  const [manifestDiff, setManifestDiff] = useState<HelmDiffPreview | null>(null);
  const [revDiffOpen, setRevDiffOpen] = useState(false);
  const [revA, setRevA] = useState<number>(0);
  const [revB, setRevB] = useState<number>(0);
  const [revDiffParts, setRevDiffParts] = useState<
    { added?: boolean; removed?: boolean; value: string }[] | null
  >(null);
  const [prodConfirm, setProdConfirm] = useState("");
  const [preview, setPreview] = useState<{ id: number; summary: string; uninstall: boolean }>();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [notice, setNotice] = useState("");
  const [revision, reload] = useState(0);
  const isProdCluster = Boolean(readClusterPrefs(scope).production);
  const latest =
    summary && (!history[0] || summary.revision > history[0].revision) ? summary : (history[0] ?? summary);
  const activeRelease =
    latest &&
    !["uninstalled", "uninstalling"].includes(latest.status) &&
    !latest.status.startsWith("pending");
  const valueChanges = useMemo(() => {
    if (!showDiff || baselineValues === values) return [];
    const parts = diffLines(baselineValues, values);
    return parts.filter((p) => p.added || p.removed);
  }, [showDiff, baselineValues, values]);

  useEffect(() => {
    setHistory([]);
    setHistoryOpen(!summary);
    setQuery("");
    setLimit(20);
    setValuesOpen(false);
    setForm(false);
    setChart("");
    setVersion("");
    setBaselineValues("");
    setValues("");
    setShowDiff(false);
    setDefaultValues(null);
    setManifestDiff(null);
    setRevDiffOpen(false);
    setRevA(0);
    setRevB(0);
    setRevDiffParts(null);
    setProdConfirm("");
    setPreview(undefined);
    setNotice("");
  }, [context, namespace, profile, connectionId, release]);

  useEffect(() => {
    const key = JSON.stringify([
      context,
      profile,
      connectionId,
      namespace,
      release,
      revision,
      summary?.revision,
    ]);
    if (!historyOpen || historyCache.current === key) {
      setHistoryLoading(false);
      return;
    }
    let active = true;
    setError("");
    setHistoryLoading(true);
    void ipc
      .kubeHelmHistory(scope, release)
      .then(
        (rows) => {
          if (active) {
            historyCache.current = key;
            setHistory(rows);
          }
        },
        (reason) => {
          if (active) setError(String(reason));
        },
      )
      .finally(() => {
        if (active) setHistoryLoading(false);
      });
    return () => {
      active = false;
    };
  }, [context, namespace, profile, connectionId, release, revision, historyOpen, summary?.revision]);

  async function run(work: () => Promise<void>) {
    setBusy(true);
    setError("");
    setNotice("");
    try {
      await work();
    } catch (reason) {
      setError(String(reason));
    } finally {
      setBusy(false);
    }
  }

  function prepare(action: HelmAction) {
    if (!latest || !latest.revision) return;
    setProdConfirm("");
    void run(async () =>
      setPreview({
        ...(await ipc.kubeHelmPrepare(scope, release, latest.revision, action)),
        uninstall: action.kind === "uninstall",
      }),
    );
  }

  const needle = query.trim().toLowerCase();
  const filtered = useMemo(
    () =>
      history.filter(
        (h) =>
          !needle ||
          ["#" + h.revision, h.chart, h.status, h.updated, h.description].some((v) =>
            v.toLowerCase().includes(needle),
          ),
      ),
    [history, needle],
  );

  return (
    <section className="mt-3 space-y-3" aria-label="Helm 发布管理">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <button
          type="button"
          className="toolbar-button"
          aria-expanded={historyOpen}
          disabled={busy || !!preview}
          onClick={() => {
            setHistoryOpen(!historyOpen);
            setValuesOpen(false);
            setForm(false);
            setRevDiffOpen(false);
          }}
        >
          <History size={15} /> {t("kube.releaseHistory")}
        </button>
        <div className="flex flex-wrap gap-1">
          <button
            type="button"
            className="toolbar-button"
            disabled={busy || !!preview}
            onClick={() => {
              setHistoryOpen(true);
              setValuesOpen(false);
              setForm(false);
              reload((value) => value + 1);
            }}
          >
            <RefreshCw size={14} />
            刷新
          </button>
          <button
            type="button"
            className="toolbar-button"
            disabled={busy || !!preview}
            onClick={() =>
              void run(async () => {
                const loaded = await ipc.kubeHelmValues(scope, release);
                setBaselineValues(loaded);
                setValues(loaded);
                setHistoryOpen(false);
                setForm(false);
                setValuesOpen(true);
                setRevDiffOpen(false);
              })
            }
          >
            <FileCode size={14} />
            读取 Values
          </button>
          <button
            type="button"
            className="toolbar-button"
            disabled={!activeRelease || busy || !!preview}
            onClick={() => {
              const opening = !form;
              setForm(opening);
              setHistoryOpen(false);
              setValuesOpen(false);
              setRevDiffOpen(false);
              if (opening && !values.trim() && baselineValues === undefined) {
                void run(async () => {
                  const loaded = await ipc.kubeHelmValues(scope, release);
                  setBaselineValues(loaded);
                  setValues(loaded);
                });
              }
            }}
          >
            升级发布
          </button>
          {history.length >= 2 && (
            <button
              type="button"
              className={`toolbar-button ${revDiffOpen ? "text-accent" : ""}`}
              aria-pressed={revDiffOpen}
              disabled={busy || !!preview}
              onClick={() => {
                const next = !revDiffOpen;
                setRevDiffOpen(next);
                if (next) {
                  setHistoryOpen(false);
                  setForm(false);
                  setValuesOpen(false);
                  const validA = history.some((h) => h.revision === revA);
                  const validB = history.some((h) => h.revision === revB);
                  if (!validA || !validB) {
                    setRevA(history[1]?.revision ?? 0);
                    setRevB(history[0]?.revision ?? 0);
                    setRevDiffParts(null);
                  }
                }
              }}
            >
              <Columns2 size={14} aria-hidden="true" />
              历史版本对比
            </button>
          )}
          <button
            type="button"
            className="toolbar-button text-danger"
            disabled={!activeRelease || busy || !!preview}
            onClick={() => prepare({ kind: "uninstall" })}
          >
            <Trash2 size={14} aria-hidden="true" />
            卸载发布
          </button>
        </div>
      </div>
      {error && (
        <p role="alert" className="break-words text-danger">
          {error}
        </p>
      )}
      {notice && (
        <p role="status" className="text-ok">
          {notice}
        </p>
      )}
      {(busy || (historyOpen && historyLoading)) && (
        <p role="status" className="text-weak">
          正在处理 Helm 发布…
        </p>
      )}
      {historyOpen && (
        <>
          <input
            type="search"
            value={query}
            onChange={(e) => {
              setQuery(e.target.value);
              setLimit(20);
            }}
            aria-label={t("kube.findRevision")}
            placeholder={t("kube.findRevision")}
            className={field + " w-full"}
          />
          <ul className="divide-y divide-edge border-y border-edge">
            {filtered.slice(0, limit).map((row) => (
              <li className="flex items-start justify-between gap-2 py-2.5" key={row.revision}>
                <div className="min-w-0 break-words">
                  <p>
                    <strong className="tabular-nums">#{row.revision}</strong> · {row.chart}{" "}
                    <span className="text-weak">{row.status}</span>
                  </p>
                  <p className="mt-1 text-weak">
                    {row.description} · {row.updated}
                  </p>
                </div>
                {row.revision !== latest?.revision && (
                  <button
                    type="button"
                    className="toolbar-button shrink-0"
                    disabled={!activeRelease || busy || !!preview}
                    aria-label={`回滚到修订 ${row.revision}`}
                    onClick={() => prepare({ kind: "rollback", revision: row.revision })}
                  >
                    <RotateCcw size={13} />
                    回滚
                  </button>
                )}
              </li>
            ))}
          </ul>
          {needle && !filtered.length && <p className="text-weak">{t("kube.noRevisions")}</p>}
          {limit < filtered.length && (
            <button type="button" className="toolbar-button" onClick={() => setLimit(limit + 20)}>
              {t("kube.moreRevisions")}
            </button>
          )}
        </>
      )}
      {revDiffOpen && history.length >= 2 && (
        <section aria-label="Helm 历史修订对比" className="space-y-2 rounded border border-edge bg-panel p-3">
          <div className="flex flex-wrap items-center gap-2 text-xs">
            <span className="text-weak">对比修订</span>
            <Select
              aria-label="基准修订版本"
              value={String(revA)}
              disabled={busy}
              onValueChange={(v) => {
                setRevA(Number(v));
                setRevDiffParts(null);
              }}
              options={history.map((h) => ({
                value: String(h.revision),
                label: `#${h.revision} · ${h.chart}`,
              }))}
            />
            <span className="text-weak">→</span>
            <Select
              aria-label="目标修订版本"
              value={String(revB)}
              disabled={busy}
              onValueChange={(v) => {
                setRevB(Number(v));
                setRevDiffParts(null);
              }}
              options={history.map((h) => ({
                value: String(h.revision),
                label: `#${h.revision} · ${h.chart}`,
              }))}
            />
            <button
              type="button"
              className="toolbar-button text-accent"
              disabled={busy || !revA || !revB || revA === revB}
              onClick={() =>
                void run(async () => {
                  const [a, b] = await Promise.all([
                    ipc.kubeHelmRevisionValues(scope, release, revA),
                    ipc.kubeHelmRevisionValues(scope, release, revB),
                  ]);
                  setRevDiffParts(diffLines(a, b));
                })
              }
            >
              计算 Diff
            </button>
          </div>
          {revDiffParts && (
            <div className="max-h-56 overflow-auto rounded border border-edge bg-bg p-2 font-mono text-[11px]">
              {revDiffParts.every((p) => !p.added && !p.removed) ? (
                <p className="text-weak">
                  修订 #{revA} 与 #{revB} 的 Values 完全一致。
                </p>
              ) : (
                revDiffParts.map((part, idx) => (
                  <pre
                    key={idx}
                    className={`whitespace-pre-wrap px-1.5 py-0.5 ${part.added ? "bg-ok/10 text-ok" : part.removed ? "bg-danger/10 text-danger" : "text-weak"}`}
                  >
                    {(part.added ? "+ " : part.removed ? "- " : "  ") + part.value.trimEnd()}
                  </pre>
                ))
              )}
            </div>
          )}
        </section>
      )}
      {(valuesOpen || (form && activeRelease)) && (
        <form
          className="grid gap-2"
          onSubmit={(e) => {
            e.preventDefault();
            if (!form) return;
            prepare({
              kind: "upgrade",
              chart: chart.trim(),
              version: version.trim(),
              values: values || "{}\n",
            });
          }}
        >
          {form && (
            <div className="grid gap-2 grid-cols-[repeat(auto-fit,minmax(min(100%,224px),1fr))]">
              <input
                className={`${field} font-mono`}
                aria-label="Chart 仓库与名称"
                placeholder="repo/chart 或 oci://registry/chart"
                required
                value={chart}
                onChange={(e) => {
                  setChart(e.target.value);
                  setManifestDiff(null);
                }}
                disabled={busy || !!preview}
              />
              <input
                className={`${field} font-mono`}
                aria-label="Chart 目标版本"
                placeholder="目标版本（OCI 可留空或指定 tag）"
                required={!chart.trim().startsWith("oci://")}
                value={version}
                onChange={(e) => {
                  setVersion(e.target.value);
                  setManifestDiff(null);
                }}
                disabled={busy || !!preview}
              />
            </div>
          )}
          <HelmValuesEditor
            ariaLabel="Helm Values YAML"
            value={values}
            onChange={(next) => {
              setValues(next);
              setManifestDiff(null);
            }}
            disabled={busy || !!preview}
            placeholder="Values YAML"
            readOnly={!form}
          />
          {form && (
            <div className="flex flex-wrap items-center gap-2">
              <button className="toolbar-button w-fit text-accent" disabled={busy || !!preview}>
                预览升级
              </button>
              <button
                type="button"
                className="toolbar-button"
                disabled={busy || !!preview || !chart.trim()}
                onClick={() =>
                  void run(async () => {
                    const diff = await ipc.helmDiffPreview(
                      scope,
                      release,
                      chart.trim(),
                      values || "{}\n",
                      version.trim() || null,
                    );
                    setManifestDiff(diff);
                  })
                }
              >
                <FileDiff size={13} aria-hidden="true" />
                渲染清单 Diff (helm diff)
              </button>
              <button
                type="button"
                className="toolbar-button"
                disabled={busy || !chart.trim()}
                onClick={() =>
                  void run(async () => {
                    const defaults = await ipc.helmChartValues(chart.trim(), version.trim() || null);
                    setDefaultValues(defaults);
                  })
                }
              >
                <FileCode size={13} aria-hidden="true" />
                查看默认 values.yaml
              </button>
              <button
                type="button"
                className="toolbar-button"
                aria-pressed={showDiff}
                onClick={() => setShowDiff((v) => !v)}
              >
                <Columns2 size={13} aria-hidden="true" />
                {showDiff ? "隐藏 Values Diff" : "对比 Values Diff"}
              </button>
            </div>
          )}
          {form && defaultValues !== null && (
            <section
              aria-label="Chart 默认 values.yaml"
              className="space-y-1.5 rounded border border-edge bg-panel p-2.5"
            >
              <div className="flex items-center justify-between gap-2 text-[11px]">
                <span className="font-medium text-neutral-100">Chart 默认 values.yaml</span>
                <button type="button" className="toolbar-button" onClick={() => setDefaultValues(null)}>
                  收起
                </button>
              </div>
              <HelmValuesEditor
                ariaLabel="Chart 默认 values 预览"
                value={defaultValues}
                onChange={() => {}}
                readOnly
              />
            </section>
          )}
          {form && manifestDiff && <UnifiedManifestDiff diff={manifestDiff} />}
          {form && showDiff && (
            <div
              aria-label="Helm Values Diff"
              className="max-h-48 overflow-auto rounded border border-edge bg-bg p-2 font-mono text-[11px]"
            >
              {valueChanges.length === 0 ? (
                <p className="text-weak">当前 Values 与线上基线一致，无变更。</p>
              ) : (
                valueChanges.map((part, idx) => (
                  <pre
                    key={idx}
                    className={`whitespace-pre-wrap px-1.5 py-0.5 ${part.added ? "bg-ok/10 text-ok" : "bg-danger/10 text-danger"}`}
                  >
                    {(part.added ? "+ " : "- ") + part.value.trimEnd()}
                  </pre>
                ))
              )}
            </div>
          )}
        </form>
      )}
      {preview && (
        <section className="space-y-2 border border-edge bg-raised p-3" aria-label="Helm 变更预览">
          <p className="max-h-64 overflow-auto whitespace-pre-wrap break-words">{preview.summary}</p>
          {isProdCluster && (
            <div className="space-y-1.5 rounded border border-danger/40 bg-danger/10 p-2.5 text-xs">
              <p className="flex items-center gap-1.5 font-medium text-danger">
                <ShieldAlert size={13} aria-hidden="true" />
                生产集群安全护栏：请输入发布名称「{release}」以确认执行
              </p>
              <input
                aria-label="生产集群确认发布名称"
                value={prodConfirm}
                onChange={(e) => setProdConfirm(e.currentTarget.value)}
                placeholder={release}
                className="w-full rounded border border-danger/40 bg-bg px-2 py-1 font-mono text-xs outline-none"
              />
            </div>
          )}
          <div className="flex flex-wrap gap-2">
            <button
              type="button"
              className="toolbar-button"
              disabled={busy}
              onClick={() => setPreview(undefined)}
            >
              取消
            </button>
            <button
              type="button"
              className={`toolbar-button ${preview.uninstall ? "text-danger" : "text-accent"}`}
              disabled={busy || (isProdCluster && prodConfirm !== release)}
              onClick={() =>
                void run(async () => {
                  setPreview(undefined);
                  setHistory(await ipc.kubeHelmCommit(preview.id));
                  setNotice(preview.uninstall ? "Helm 发布已卸载，历史已保留。" : "Helm 发布已更新。");
                  onChanged();
                })
              }
            >
              {preview.uninstall ? "确认卸载" : "确认 Helm 变更"}
            </button>
          </div>
        </section>
      )}
    </section>
  );
}
