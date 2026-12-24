import { useCallback, useEffect, useRef, useState } from "react";
import { CornerDownLeft, Globe, RefreshCw, Search, Sparkles, X } from "lucide-react";
import type { KubeScope } from "../../lib/kube";
import { useI18n } from "../../lib/i18n";
import { parityV2Ipc, type KubeQuickSearchHit, type KubeQuickSearchResponse } from "../../lib/parityV2Ipc";
import {
  clusterOperationsIpc,
  type MultiClusterSearchHit,
  type MultiClusterSearchResponse,
  type MultiClusterSearchScope,
} from "../../lib/clusterOperationsIpc";
import { useDialog } from "../../lib/useDialog";

type CategoryId = "all" | "workloads" | "network" | "config" | "cluster";

const KIND_BADGE_TONE: Record<string, string> = {
  workloads: "border-accent/35 bg-accent/15 text-[#93c5fd]",
  network: "border-ok/35 bg-ok/10 text-ok",
  config: "border-warn/35 bg-warn/10 text-warn",
  cluster: "border-white/15 bg-white/[0.06] text-neutral-200",
};

interface Props {
  scope: KubeScope;
  clusterName: string;
  allClusters?: MultiClusterSearchScope[];
  onSelect: (hit: KubeQuickSearchHit) => void;
  onSelectMultiCluster?: (hit: MultiClusterSearchHit) => void;
  onClose: () => void;
}

export function KubernetesQuickJumpModal({
  scope,
  clusterName,
  allClusters,
  onSelect,
  onSelectMultiCluster,
  onClose,
}: Props) {
  const { t } = useI18n();
  const dialogRef = useDialog(onClose);
  const inputRef = useRef<HTMLInputElement>(null);
  const listRef = useRef<HTMLDivElement>(null);

  const canMulti = Boolean(allClusters && allClusters.length > 1 && onSelectMultiCluster);
  const [searchAll, setSearchAll] = useState(false);
  const [query, setQuery] = useState("");
  const [category, setCategory] = useState<CategoryId>("all");
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState("");
  const [resp, setResp] = useState<KubeQuickSearchResponse | null>(null);
  const [multiResp, setMultiResp] = useState<MultiClusterSearchResponse | null>(null);
  const [activeIdx, setActiveIdx] = useState(0);
  const reqSeqRef = useRef(0);

  const runSearch = useCallback(
    async (q: string, cat: CategoryId, refresh = false) => {
      const seq = ++reqSeqRef.current;
      setLoading(true);
      setError("");
      try {
        if (searchAll && allClusters && allClusters.length > 1) {
          const res = await clusterOperationsIpc.multiClusterSearch(allClusters, q, cat, 80, refresh);
          if (seq !== reqSeqRef.current) return;
          setMultiResp(res);
          setActiveIdx(0);
        } else {
          const res = await parityV2Ipc.kubeQuickSearch(scope, {
            query: q,
            category: cat,
            limit: 60,
            refresh,
          });
          if (seq !== reqSeqRef.current) return;
          setResp(res);
          setActiveIdx(0);
        }
      } catch (e) {
        if (seq !== reqSeqRef.current) return;
        setError(String(e));
      } finally {
        if (seq === reqSeqRef.current) setLoading(false);
      }
    },
    [scope, searchAll, allClusters],
  );

  useEffect(() => {
    inputRef.current?.focus();
  }, []);

  useEffect(() => {
    const timer = window.setTimeout(
      () => {
        void runSearch(query, category, false);
      },
      query ? 55 : 0,
    );
    return () => window.clearTimeout(timer);
  }, [query, category, runSearch]);

  const hits: (KubeQuickSearchHit & { clusterKey?: string; clusterLabel?: string })[] = searchAll
    ? (multiResp?.hits ?? [])
    : (resp?.hits ?? []);

  const chooseHit = (hit: KubeQuickSearchHit & { clusterKey?: string; clusterLabel?: string }) => {
    if (searchAll && hit.clusterKey && hit.clusterLabel && onSelectMultiCluster) {
      onSelectMultiCluster(hit as MultiClusterSearchHit);
    } else {
      onSelect(hit);
    }
  };

  useEffect(() => {
    const el = listRef.current?.querySelector<HTMLElement>(`[data-hit-idx="${activeIdx}"]`);
    el?.scrollIntoView?.({ block: "nearest" });
  }, [activeIdx]);

  const categories: { id: CategoryId; label: string }[] = [
    { id: "all", label: t("kube.quickJump.catAll") },
    { id: "workloads", label: t("kube.quickJump.catWorkloads") },
    { id: "network", label: t("kube.quickJump.catNetwork") },
    { id: "config", label: t("kube.quickJump.catConfig") },
    { id: "cluster", label: t("kube.quickJump.catCluster") },
  ];

  const handleKeyDown = (e: React.KeyboardEvent) => {
    if (e.key === "ArrowDown") {
      e.preventDefault();
      if (hits.length > 0) setActiveIdx((i) => (i + 1) % hits.length);
    } else if (e.key === "ArrowUp") {
      e.preventDefault();
      if (hits.length > 0) setActiveIdx((i) => (i - 1 + hits.length) % hits.length);
    } else if (e.key === "Enter" && hits[activeIdx]) {
      e.preventDefault();
      chooseHit(hits[activeIdx]);
    }
  };

  return (
    <div
      className="fixed inset-0 z-[70] flex items-start justify-center bg-black/70 px-4 pt-[10vh] backdrop-blur-[2px]"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) onClose();
      }}
    >
      <div
        ref={dialogRef}
        role="dialog"
        aria-modal="true"
        aria-label={t("kube.quickJump.title")}
        tabIndex={-1}
        onKeyDown={handleKeyDown}
        className="flex max-h-[72vh] w-full max-w-2xl flex-col overflow-hidden rounded-xl border border-white/[0.1] bg-panel text-xs text-neutral-200 shadow-2xl outline-none"
      >
        {/* Top search bar */}
        <div className="flex items-center gap-2 border-b border-edge bg-sidebar px-3.5 py-2.5">
          <Search size={15} className="shrink-0 text-neutral-400" aria-hidden="true" />
          <input
            ref={inputRef}
            type="search"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder={t("kube.quickJump.placeholder")}
            aria-label={t("kube.quickJump.title")}
            spellCheck={false}
            className="min-w-0 flex-1 bg-transparent text-[13px] text-neutral-100 outline-none placeholder:text-weak"
          />
          {canMulti ? (
            <div className="ui-segmented shrink-0">
              <button
                type="button"
                aria-pressed={!searchAll}
                onClick={() => setSearchAll(false)}
                className="ui-segmented-item !h-6 !px-2 !text-[10.5px]"
              >
                {t("multiSearch.scopeCurrent")}
              </button>
              <button
                type="button"
                aria-pressed={searchAll}
                onClick={() => setSearchAll(true)}
                className="ui-segmented-item inline-flex items-center gap-1 !h-6 !px-2 !text-[10.5px]"
              >
                <Globe size={10} aria-hidden="true" />
                {t("multiSearch.scopeAll", { count: allClusters!.length })}
              </button>
            </div>
          ) : (
            <span
              title={clusterName}
              className="hidden max-w-[190px] shrink-0 truncate rounded border border-edge bg-bg px-1.5 py-0.5 font-mono text-[10px] text-weak sm:inline"
            >
              {clusterName}
            </span>
          )}
          <button
            type="button"
            disabled={loading}
            title={t("kube.quickJump.refresh")}
            aria-label={t("kube.quickJump.refresh")}
            onClick={() => void runSearch(query, category, true)}
            className="ui-icon-btn ui-icon-btn-sm"
          >
            <RefreshCw size={12} className={loading ? "animate-spin" : ""} aria-hidden="true" />
          </button>
          <button
            type="button"
            onClick={onClose}
            aria-label={t("common.close")}
            className="ui-icon-btn ui-icon-btn-sm"
          >
            <X size={13} aria-hidden="true" />
          </button>
        </div>

        {/* Category segmented pills + stats */}
        <div className="flex flex-wrap items-center justify-between gap-2 border-b border-edge bg-bg/60 px-3.5 py-2">
          <div className="ui-segmented">
            {categories.map((cat) => (
              <button
                key={cat.id}
                type="button"
                aria-pressed={category === cat.id}
                onClick={() => setCategory(cat.id)}
                className="ui-segmented-item !h-6 !px-2.5 !text-[11px]"
              >
                {cat.label}
              </button>
            ))}
          </div>
          {searchAll && multiResp ? (
            <span className="font-mono text-[10.5px] tabular-nums text-weak">
              {t("multiSearch.statsAll", {
                ok: multiResp.succeededClusters,
                total: multiResp.totalClusters,
                indexed: multiResp.totalIndexed,
                matched: multiResp.totalMatched,
                ms: multiResp.elapsedMs,
              })}
            </span>
          ) : resp ? (
            <span className="font-mono text-[10.5px] tabular-nums text-weak">
              {t("kube.quickJump.indexed", {
                total: resp.totalIndexed,
                matched: resp.totalMatched,
                ms: resp.elapsedMs,
              })}
            </span>
          ) : null}
        </div>

        {error && (
          <div
            role="alert"
            className="border-b border-danger/30 bg-danger/10 px-3.5 py-2 text-xs text-danger"
          >
            {error}
          </div>
        )}

        {/* Results list */}
        <div ref={listRef} className="min-h-0 flex-1 overflow-y-auto p-2">
          {loading && !resp ? (
            <div className="flex items-center justify-center gap-2 py-12 text-xs text-weak">
              <RefreshCw size={13} className="animate-spin" aria-hidden="true" />
              <span>{t("kube.quickJump.loading")}</span>
            </div>
          ) : hits.length === 0 ? (
            <div className="ui-empty-state py-10">
              <div className="ui-empty-icon">
                <Sparkles size={17} aria-hidden="true" />
              </div>
              <p className="max-w-md text-xs text-weak">{t("kube.quickJump.empty")}</p>
            </div>
          ) : (
            <div className="space-y-0.5">
              {hits.map((hit, idx) => {
                const selected = idx === activeIdx;
                const tone = KIND_BADGE_TONE[hit.category] ?? KIND_BADGE_TONE.cluster;
                return (
                  <button
                    key={`${hit.clusterKey ?? "cur"}:${hit.resourceKey}:${hit.uid}`}
                    type="button"
                    data-hit-idx={idx}
                    onMouseEnter={() => setActiveIdx(idx)}
                    onClick={() => chooseHit(hit)}
                    className={`flex w-full items-center gap-2.5 rounded-lg border px-2.5 py-2 text-left transition-colors ${
                      selected
                        ? "border-accent/40 bg-accent/[0.12] text-neutral-100"
                        : "border-transparent text-neutral-300 hover:bg-white/[0.04]"
                    }`}
                  >
                    <span
                      className={`w-22 shrink-0 rounded border px-1.5 py-0.5 text-center font-mono text-[10px] font-medium ${tone}`}
                    >
                      {hit.kindLabel}
                    </span>
                    <div className="min-w-0 flex-1">
                      <div className="flex items-center gap-1.5 font-mono text-xs">
                        {hit.clusterLabel && (
                          <span className="shrink-0 rounded border border-edge bg-bg px-1.5 py-0.5 text-[10px] text-neutral-300">
                            {hit.clusterLabel}
                          </span>
                        )}
                        {hit.namespace && <span className="shrink-0 text-weak">{hit.namespace}/</span>}
                        <span className="truncate font-medium text-neutral-100">{hit.name}</span>
                      </div>
                      {hit.labels.length > 0 && (
                        <div className="mt-0.5 flex flex-wrap gap-1">
                          {hit.labels.slice(0, 3).map((lbl) => (
                            <span
                              key={lbl}
                              className="max-w-[180px] truncate rounded bg-bg/90 px-1.5 py-0.5 font-mono text-[9.5px] text-weak"
                            >
                              {lbl}
                            </span>
                          ))}
                        </div>
                      )}
                    </div>
                    {selected && (
                      <CornerDownLeft size={12} className="shrink-0 text-accent" aria-hidden="true" />
                    )}
                  </button>
                );
              })}
            </div>
          )}
        </div>

        {/* Footer keyboard legend */}
        <div className="flex items-center justify-between border-t border-edge bg-sidebar px-3.5 py-1.5 text-[10.5px] text-weak">
          <span>{t("kube.quickJump.hint")}</span>
          <span className="ui-kbd">ESC</span>
        </div>
      </div>
    </div>
  );
}
