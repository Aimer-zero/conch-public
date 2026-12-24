import { useEffect, useLayoutEffect, useRef, useState } from "react";
import {
  AlertCircle,
  ChevronRight,
  ClipboardList,
  History,
  RotateCcw,
  Search,
  ShieldCheck,
  Trash2,
} from "lucide-react";
import { ipc } from "../../lib/ipc";
import type { HistoryCursor, HistoryHead } from "../../lib/batchRecords";
import { useI18n } from "../../lib/i18n";
import { Select } from "../Select";

const button =
  "inline-flex items-center justify-center gap-1.5 rounded-md border border-white/[0.1] bg-white/[0.04] px-3 py-1.5 text-xs text-neutral-200 transition-colors hover:border-white/[0.18] hover:bg-white/[0.09] disabled:opacity-40";

export type BatchHistoryChange = { kind: "delete"; id: string } | { kind: "clear"; recordKind: string };

export function BatchHistory({
  active,
  busy,
  onSelect,
  onChanged,
  refreshVersion = 0,
}: {
  active: boolean;
  busy: boolean;
  onSelect: (id: string) => void;
  onChanged?: (change: BatchHistoryChange) => void;
  refreshVersion?: number;
}) {
  const { t, en } = useI18n();
  const [query, setQuery] = useState("");
  const [kind, setKind] = useState("");
  const [pageSize, setPageSize] = useState(20);
  const [pageIndex, setPageIndex] = useState(0);
  const [records, setRecords] = useState<HistoryHead[]>([]);
  const [next, setNext] = useState<HistoryCursor | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState("");
  const [confirmClear, setConfirmClear] = useState(false);
  const [submitted, setSubmitted] = useState({ query: "", kind: "" });
  const request = useRef(0);
  const initialized = useRef(false);
  const list = useRef<HTMLDivElement>(null);
  const more = useRef<HTMLButtonElement>(null);
  const retryButton = useRef<HTMLButtonElement>(null);
  const status = useRef<HTMLParagraphElement>(null);
  const focusIndex = useRef<number | null>(null);
  const focusRetry = useRef(false);
  const retry = useRef<() => void>(() => {});

  async function load(q: string, k: string, before: HistoryCursor | null = null) {
    const id = ++request.current;
    const focusPage =
      !!before && (document.activeElement === more.current || document.activeElement === retryButton.current);
    setLoading(true);
    setError("");
    if (!before) {
      setRecords([]);
      setNext(null);
      setPageIndex(0);
    }
    retry.current = () => {
      void load(q, k, before);
    };
    try {
      const page = await ipc.batchHistorySearch(q, k, before);
      if (id !== request.current) return;
      if (
        focusPage &&
        (document.activeElement === more.current ||
          document.activeElement === retryButton.current ||
          document.activeElement === document.body)
      ) {
        focusIndex.current = records.length;
      }
      setRecords((old) =>
        before ? [...old, ...page.records.filter((r) => !old.some((o) => o.id === r.id))] : page.records,
      );
      setNext(page.next);
      setSubmitted({ query: q, kind: k });
    } catch (e) {
      if (id === request.current) {
        focusRetry.current =
          focusPage &&
          (document.activeElement === more.current ||
            document.activeElement === retryButton.current ||
            document.activeElement === document.body);
        setError(t("batch.failedToLoadHistory", { error: String(e) }));
      }
    } finally {
      if (id === request.current) setLoading(false);
    }
  }

  async function handleDelete(id: string) {
    setError("");
    try {
      await ipc.batchHistoryDelete(id);
      setRecords((old) => {
        const remaining = old.filter((r) => r.id !== id);
        const maxPage = Math.max(0, Math.ceil(remaining.length / pageSize) - 1);
        setPageIndex((p) => Math.min(p, maxPage));
        return remaining;
      });
      onChanged?.({ kind: "delete", id });
    } catch (e) {
      setError(t("common.deleteFailed", { error: String(e) }));
    }
  }

  async function handleClear() {
    setError("");
    setConfirmClear(false);
    try {
      await ipc.batchHistoryClear(submitted.kind);
      setRecords([]);
      setNext(null);
      setPageIndex(0);
      onChanged?.({ kind: "clear", recordKind: submitted.kind });
    } catch (e) {
      setError(t("batch.clearFailed", { error: String(e) }));
    }
  }

  const lastRefreshVersion = useRef(refreshVersion);
  useEffect(() => {
    if (active && !initialized.current) {
      initialized.current = true;
      lastRefreshVersion.current = refreshVersion;
      void load("", "");
    } else if (active && refreshVersion !== lastRefreshVersion.current) {
      lastRefreshVersion.current = refreshVersion;
      void load(submitted.query, submitted.kind);
    }
  }, [active, refreshVersion]);
  useEffect(
    () => () => {
      request.current++;
      initialized.current = false;
    },
    [],
  );
  useLayoutEffect(() => {
    if (loading) return;
    if (focusRetry.current) {
      retryButton.current?.focus();
      focusRetry.current = false;
    }
    if (focusIndex.current === null) return;
    const globalIdx = focusIndex.current;
    const pageOffset = pageIndex * pageSize;
    const localIdx = globalIdx - pageOffset;
    const buttons = list.current?.querySelectorAll<HTMLButtonElement>("button[data-history-item]");
    const target = localIdx >= 0 ? buttons?.[localIdx] : undefined;
    (target ?? status.current)?.focus();
    focusIndex.current = null;
  }, [loading, records, error, pageIndex, pageSize]);

  const totalPages = Math.max(1, Math.ceil(records.length / pageSize));
  const safePage = Math.min(pageIndex, totalPages - 1);
  const pageRecords = records.slice(safePage * pageSize, (safePage + 1) * pageSize);

  return (
    <section
      aria-label={t("batch.inspectionOperationHistory")}
      hidden={!active}
      className={active ? "min-h-0 flex-1 overflow-y-auto px-5 py-5 sm:px-6" : "hidden"}
    >
      <div className="mx-auto max-w-4xl">
        <div className="mb-4 flex flex-wrap items-center justify-between gap-2">
          <div className="flex items-center gap-2">
            <History size={14} className="shrink-0 text-weak" aria-hidden="true" />
            <h3 className="text-base font-semibold text-neutral-100">{t("batch.history")}</h3>
          </div>
          {records.length > 0 &&
            (confirmClear ? (
              <div className="flex items-center gap-2.5 rounded-lg border border-danger/35 bg-danger/10 px-3 py-1.5 text-xs">
                <span className="text-danger">
                  {en
                    ? `Clear all ${submitted.kind === "inspection" ? "inspection " : submitted.kind === "operation" ? "operation " : ""}records?`
                    : `确认清空${submitted.kind === "inspection" ? "全部巡检" : submitted.kind === "operation" ? "全部运维" : "全部"}记录？`}
                </span>
                <button
                  type="button"
                  className="font-medium text-danger hover:underline"
                  disabled={busy || loading}
                  onClick={() => void handleClear()}
                >
                  {t("common.confirmClear")}
                </button>
                <button
                  type="button"
                  className="text-weak transition-colors hover:text-neutral-200"
                  onClick={() => setConfirmClear(false)}
                >
                  {t("common.cancel")}
                </button>
              </div>
            ) : (
              <button
                type="button"
                className="inline-flex items-center justify-center gap-1.5 rounded-lg border border-danger/30 bg-danger/[0.07] px-3 py-1.5 text-xs text-danger transition-colors hover:border-danger/50 hover:bg-danger/15 disabled:opacity-40"
                disabled={busy || loading}
                onClick={() => setConfirmClear(true)}
              >
                <Trash2 size={12} aria-hidden="true" />
                {t("batch.clearHistory")}
              </button>
            ))}
        </div>

        <form
          className="conch-glass-card mb-4 flex flex-wrap items-end gap-3 rounded-lg p-4"
          onSubmit={(e) => {
            e.preventDefault();
            void load(query.trim(), kind);
          }}
        >
          <label className="min-w-0 flex-[2] basis-52 text-xs font-medium text-neutral-300">
            {t("batch.searchHistory")}
            <div className="relative mt-1.5">
              <Search
                size={13}
                aria-hidden="true"
                className="pointer-events-none absolute top-1/2 left-2.5 -translate-y-1/2 text-weak"
              />
              <input
                placeholder={t("batch.timeHostTask")}
                maxLength={512}
                className="conch-input-glass h-[34px] w-full rounded-lg pr-3 pl-8 text-xs text-neutral-100 placeholder:text-neutral-500"
                value={query}
                onChange={(e) => setQuery(e.target.value)}
                disabled={busy}
              />
            </div>
          </label>
          <label className="min-w-0 flex-1 basis-36 text-xs font-medium text-neutral-300">
            {t("batch.recordType")}
            <Select
              aria-label={t("batch.historyRecordType")}
              className="mt-1.5 w-full text-xs text-neutral-200"
              value={kind}
              onValueChange={(value) => {
                setKind(value);
                void load(query.trim(), value);
              }}
              disabled={busy}
              options={[
                { value: "", label: t("batch.allTypes") },
                { value: "inspection", label: t("batch.readOnlyInspection") },
                { value: "operation", label: t("batch.controlledOps") },
              ]}
            />
          </label>
          <label className="min-w-0 basis-28 text-xs font-medium text-neutral-300">
            {t("batch.perPage")}
            <Select
              aria-label={t("batch.perPage")}
              className="mt-1.5 w-full text-xs text-neutral-200"
              value={String(pageSize)}
              disabled={busy}
              onValueChange={(v) => {
                setPageSize(Number(v));
                setPageIndex(0);
              }}
              options={[
                { value: "10", label: t("common.n10Page") },
                { value: "20", label: t("common.n20Page") },
                { value: "50", label: t("common.n50Page") },
              ]}
            />
          </label>
          <button type="submit" className={`${button} h-[34px] px-3.5 font-medium`} disabled={busy}>
            <Search size={12} aria-hidden="true" />
            {t("common.search")}
          </button>
        </form>

        {error && (
          <div
            role="alert"
            className="mb-4 flex min-w-0 flex-wrap items-center justify-between gap-3 rounded-lg border border-warn/30 bg-warn/[0.08] px-4 py-3 text-xs text-warn"
          >
            <span className="flex min-w-0 flex-1 items-center gap-2 break-all">
              <AlertCircle size={14} aria-hidden="true" className="shrink-0" />
              {error}
            </span>
            <button
              ref={retryButton}
              type="button"
              className={button}
              disabled={busy || loading}
              onClick={() => retry.current()}
            >
              <RotateCcw size={12} aria-hidden="true" />
              {t("batch.retry")}
            </button>
          </div>
        )}

        <p
          ref={status}
          tabIndex={-1}
          role="status"
          className="mb-3 text-xs tabular-nums text-weak outline-none"
        >
          {loading
            ? t("batch.loadingHistory")
            : error
              ? records.length
                ? t("batch.loadingIncompleteAlreadyLoadedRecord")
                : t("batch.loadingIncompletePleaseRetry")
              : en
                ? `Loaded ${records.length}${records.length > pageSize ? ` · Page ${safePage + 1}/${totalPages}` : ""}${next ? " · more available" : " · all results shown"}`
                : `已加载 ${records.length} 条${
                    records.length > pageSize ? ` · 第 ${safePage + 1}/${totalPages} 页` : ""
                  }${next ? "，可继续加载" : "，已显示全部结果"}`}
        </p>

        {!loading && !error && !records.length && (
          <div className="conch-glass-card rounded-lg border-dashed px-6 py-12 text-center text-xs text-weak">
            {submitted.query || submitted.kind
              ? t("batch.noMatchingHistoryRecordsTry")
              : t("batch.noHistoryRecordsYet")}
          </div>
        )}

        <div
          ref={list}
          className={
            pageRecords.length
              ? "conch-glass-card divide-y divide-white/[0.06] overflow-hidden rounded-lg"
              : ""
          }
          aria-busy={loading}
        >
          {pageRecords.map((h) => {
            const isInspection = h.kind === "inspection";
            return (
              <div
                key={h.id}
                className="group flex items-center gap-3 px-4 py-3.5 transition-colors hover:bg-white/[0.035]"
              >
                <button
                  type="button"
                  data-history-item
                  className="min-w-0 flex-1 text-left disabled:opacity-40"
                  disabled={busy || loading}
                  onClick={() => onSelect(h.id)}
                >
                  <span className="flex flex-wrap items-center gap-2 text-xs">
                    <span
                      className={`inline-flex items-center gap-1 rounded-full border px-2 py-0.5 text-[10px] font-medium leading-none ${
                        isInspection
                          ? "border-white/[0.12] bg-white/[0.06] text-neutral-200"
                          : "border-warn/30 bg-warn/10 text-warn"
                      }`}
                    >
                      {isInspection ? (
                        <ClipboardList size={10} aria-hidden="true" />
                      ) : (
                        <ShieldCheck size={10} aria-hidden="true" />
                      )}
                      {isInspection ? t("batch.inspection") : t("batch.controlledOps")}
                    </span>
                    <span className="font-mono text-[11px] tabular-nums text-weak">
                      {new Date(h.createdAt).toLocaleString()}
                    </span>
                  </span>
                  <span className="mt-1.5 flex items-center justify-between gap-2 text-[13px] font-medium text-neutral-100 transition-colors group-hover:text-white">
                    <span className="min-w-0 break-words">{h.title}</span>
                    <ChevronRight
                      size={14}
                      aria-hidden="true"
                      className="shrink-0 text-weak opacity-0 transition-all group-hover:translate-x-0.5 group-hover:text-neutral-200 group-hover:opacity-100"
                    />
                  </span>
                </button>
                <button
                  type="button"
                  aria-label={t("batch.delete", { id: h.id })}
                  title={t("batch.deleteThisRecord")}
                  disabled={busy || loading}
                  onClick={() => void handleDelete(h.id)}
                  className="shrink-0 rounded-lg border border-transparent p-2 text-weak opacity-0 transition-all hover:border-danger/30 hover:bg-danger/15 hover:text-danger group-hover:opacity-100 focus:opacity-100 disabled:opacity-30"
                >
                  <Trash2 size={14} aria-hidden="true" />
                </button>
              </div>
            );
          })}
        </div>

        <div className="mt-4 flex flex-wrap items-center justify-between gap-2">
          {totalPages > 1 && (
            <div className="flex items-center gap-2 text-xs">
              <button
                type="button"
                className={button}
                disabled={safePage === 0}
                onClick={() => setPageIndex((p) => Math.max(0, p - 1))}
              >
                {t("common.previous")}
              </button>
              <span className="rounded-lg border border-white/[0.08] bg-white/[0.03] px-2.5 py-1 font-mono text-[11px] tabular-nums text-weak">
                {safePage + 1} / {totalPages}
              </span>
              <button
                type="button"
                className={button}
                disabled={safePage >= totalPages - 1}
                onClick={() => setPageIndex((p) => Math.min(totalPages - 1, p + 1))}
              >
                {t("common.next")}
              </button>
            </div>
          )}
          {next && (
            <button
              ref={more}
              type="button"
              className={button}
              disabled={busy || loading || !!error}
              onClick={() => void load(submitted.query, submitted.kind, next)}
            >
              {t("batch.loadMore")}
            </button>
          )}
        </div>
      </div>
    </section>
  );
}
