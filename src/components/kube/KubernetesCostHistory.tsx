import { useMemo, useState } from "react";
import { useI18n } from "../../lib/i18n";
import type { KubeCostBucket } from "../../lib/kube";

const palette = ["bg-accent", "bg-ok", "bg-neutral-300", "bg-warn"];
const idle = "__idle__";
const other = "__other__";
const amount = (n: number) =>
  n.toLocaleString(undefined, { minimumFractionDigits: 2, maximumFractionDigits: 4 });

function summarize(buckets: KubeCostBucket[]) {
  const totals = new Map<string, number>();
  for (const { costs } of buckets) {
    for (const [name, cost] of Object.entries(costs ?? {})) totals.set(name, (totals.get(name) ?? 0) + cost);
  }
  const largest = [...totals.keys()]
    .filter((name) => !name.startsWith("__"))
    .sort((a, b) => totals.get(b)! - totals.get(a)! || a.localeCompare(b))
    .slice(0, palette.length);
  const retained = new Set(largest);
  const names = [...largest];
  if ([...totals.keys()].some((name) => !retained.has(name) && name !== idle)) names.push(other);
  if (totals.has(idle)) names.push(idle);
  const columns = buckets.map(({ costs }) => {
    const sums = new Map<string, number>();
    for (const [name, cost] of Object.entries(costs ?? {})) {
      const group = retained.has(name) || name === idle ? name : other;
      sums.set(group, (sums.get(group) ?? 0) + cost);
    }
    return names.map((name) => sums.get(name) ?? 0);
  });
  const sums = names.map((_, i) => columns.reduce((sum, column) => sum + column[i], 0));
  const positive = Math.max(
    0,
    ...columns.map((column) => column.reduce((sum, v) => sum + Math.max(0, v), 0)),
  );
  const negative = Math.max(
    0,
    ...columns.map((column) => column.reduce((sum, v) => sum - Math.min(0, v), 0)),
  );
  return { names, columns, sums, total: sums.reduce((a, b) => a + b, 0), positive, negative };
}

function CostChart({ buckets, hourly }: { buckets: KubeCostBucket[]; hourly: boolean }) {
  const { t, locale } = useI18n();
  const [picked, setPicked] = useState<number>();
  const { names, columns, sums, total, positive, negative } = useMemo(() => summarize(buckets), [buckets]);
  const dates = useMemo(
    () =>
      new Intl.DateTimeFormat(locale, {
        month: "short",
        day: "numeric",
        ...(hourly && { hour: "2-digit", minute: "2-digit", hourCycle: "h23" as const }),
      }),
    [locale, hourly],
  );
  const stamp = (seconds: number) => dates.format(seconds * 1000);
  const measured = buckets.filter((bucket) => bucket.costs !== null).length;
  if (!measured) return <p className="text-weak">{t("kube.costHistory.noSamples")}</p>;
  const selected =
    picked === undefined
      ? buckets.reduce((last, b, i) => (b.costs === null ? last : i), 0)
      : Math.min(picked, buckets.length - 1);
  const chosen = buckets[selected];
  const scale = positive + negative || 1;
  const zero = (100 * negative) / scale;
  const label = (name: string) =>
    name === idle ? t("kube.costHistory.idle") : name === other ? t("kube.costHistory.other") : name;
  const color = (i: number) =>
    names[i] === idle ? "bg-weak" : names[i] === other ? "bg-neutral-400" : palette[i];
  return (
    <>
      <div className="mb-1 flex items-baseline justify-between gap-3 text-weak">
        <span>{t(hourly ? "kube.costHistory.hourly" : "kube.costHistory.daily")}</span>
        <span>{t("kube.costHistory.coverage", { measured, count: buckets.length })}</span>
      </div>
      <div
        className="relative flex h-24 gap-px border-b border-edge"
        role="group"
        aria-label={t("kube.costHistory.intervals")}
      >
        <div
          aria-hidden="true"
          className="pointer-events-none absolute inset-x-0 border-t border-edge"
          style={{ bottom: `${zero}%` }}
        />
        {buckets.map((bucket, i) => {
          const net = columns[i].reduce((a, b) => a + b, 0);
          const title = `${stamp(bucket.start)} · ${bucket.costs === null ? t("kube.costHistory.missing") : amount(net)}`;
          return (
            <button
              key={bucket.start}
              type="button"
              aria-label={title}
              title={title}
              aria-pressed={selected === i}
              tabIndex={selected === i ? 0 : -1}
              className={`relative min-w-0 flex-1 rounded-sm hover:bg-raised ${selected === i ? "bg-raised outline-1 outline-weak" : ""}`}
              onFocus={() => setPicked(i)}
              onMouseEnter={() => setPicked(i)}
              onClick={() => setPicked(i)}
              onKeyDown={(event) => {
                const moves: Record<string, number> = {
                  ArrowLeft: i - 1,
                  ArrowRight: i + 1,
                  Home: 0,
                  End: buckets.length - 1,
                };
                const next = moves[event.key];
                if (next === undefined) return;
                event.preventDefault();
                event.currentTarget.parentElement
                  ?.querySelectorAll("button")
                  [Math.max(0, Math.min(buckets.length - 1, next))]?.focus();
              }}
            >
              {bucket.costs === null ? (
                <span
                  aria-hidden="true"
                  className="absolute inset-x-0 bottom-0 border-b border-dashed border-weak"
                />
              ) : (
                ([1, -1] as const).map((sign) => {
                  const values = columns[i].map((v) => Math.max(0, sign * v));
                  const height = values.reduce((a, b) => a + b, 0);
                  if (!height) return null;
                  return (
                    <span
                      key={sign}
                      aria-hidden="true"
                      className={`absolute inset-x-0 flex ${sign > 0 ? "flex-col-reverse" : "flex-col"}`}
                      style={{
                        [sign > 0 ? "bottom" : "top"]: `${sign > 0 ? zero : 100 - zero}%`,
                        height: `${(100 * height) / scale}%`,
                      }}
                    >
                      {values.map(
                        (value, j) =>
                          value > 0 && (
                            <span key={names[j]} className={color(j)} style={{ flexGrow: value / height }} />
                          ),
                      )}
                    </span>
                  );
                })
              )}
            </button>
          );
        })}
      </div>
      <div className="mt-1 flex justify-between text-weak">
        <span>{stamp(buckets[0].start)}</span>
        <span>{stamp(buckets[buckets.length - 1].end)}</span>
      </div>
      <ul className="mt-2 flex flex-wrap gap-x-4 gap-y-1" aria-label={t("kube.costHistory.legend")}>
        {names.map((name, i) => (
          <li key={name} className="inline-flex items-center gap-1.5">
            <span aria-hidden="true" className={`h-2 w-2 rounded-sm ${color(i)}`} />
            {label(name)}
            <span className="font-mono">{amount(sums[i])}</span>
            {total > 0 && (
              <span className="text-weak">
                {(sums[i] / total).toLocaleString(locale, { style: "percent", maximumFractionDigits: 1 })}
              </span>
            )}
          </li>
        ))}
      </ul>
      <div
        className="mt-2 flex flex-wrap gap-x-3 gap-y-1 text-weak"
        aria-label={t("kube.costHistory.selected")}
      >
        <span>
          {stamp(chosen.start)} – {stamp(chosen.end)}
        </span>
        {chosen.costs === null ? (
          <span>{t("kube.costHistory.missing")}</span>
        ) : (
          names.map((name, j) => (
            <span key={name}>
              {label(name)} <span className="font-mono">{amount(columns[selected][j])}</span>
            </span>
          ))
        )}
      </div>
    </>
  );
}

export function KubernetesCostHistory({
  window,
  buckets,
  error,
}: {
  window: string;
  buckets?: KubeCostBucket[];
  error?: string;
}) {
  const { t } = useI18n();
  return (
    <section className="border-b border-edge px-4 py-3" aria-label={t("kube.costHistory.title")}>
      <h3 className="mb-2 font-semibold">{t("kube.costHistory.title")}</h3>
      {error ? (
        <p className="break-words text-warn">{t("kube.costHistory.failed", { error })}</p>
      ) : buckets ? (
        <CostChart key={window} buckets={buckets} hourly={window === "24h"} />
      ) : (
        <p className="text-weak">{t("common.loading2")}</p>
      )}
    </section>
  );
}
