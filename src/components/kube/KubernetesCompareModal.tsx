import { useMemo, useState } from "react";
import { createPortal } from "react-dom";
import { Columns2, X } from "lucide-react";
import { useI18n } from "../../lib/i18n";
import type { KubeResourceRow } from "../../lib/kube";
import { useDialog } from "../../lib/useDialog";

export interface CompareResourceSnapshot {
  kindLabel: string;
  row: KubeResourceRow;
  columnTitles: [string, string, string];
}

export function KubernetesCompareModal({
  left,
  right,
  onClose,
}: {
  left: CompareResourceSnapshot;
  right: CompareResourceSnapshot;
  onClose: () => void;
}) {
  const { t } = useI18n();
  const [onlyDiff, setOnlyDiff] = useState(false);
  const dialogRef = useDialog(onClose, false);

  const fields = useMemo(() => {
    const mapOf = (snap: CompareResourceSnapshot) => {
      const m = new Map<string, string>();
      m.set("Name", snap.row.name);
      m.set("Namespace", snap.row.namespace || "-");
      snap.columnTitles.forEach((title, idx) => {
        if (title) m.set(title, snap.row.columns[idx] || "-");
      });
      for (const [k, v] of snap.row.details ?? []) {
        m.set(k, v || "-");
      }
      return m;
    };
    const leftMap = mapOf(left);
    const rightMap = mapOf(right);
    const keys = Array.from(new Set([...leftMap.keys(), ...rightMap.keys()]));
    return keys
      .map((key) => {
        const lv = leftMap.get(key) ?? "-";
        const rv = rightMap.get(key) ?? "-";
        return { key, left: lv, right: rv, changed: lv !== rv };
      })
      .filter((row) => !onlyDiff || row.changed);
  }, [left, right, onlyDiff]);

  return createPortal(
    <div className="fixed inset-0 z-50 grid place-items-center bg-black/65 p-4">
      <div
        ref={dialogRef}
        role="dialog"
        aria-modal="true"
        aria-label={t("kube.compare.title")}
        tabIndex={-1}
        className="flex max-h-[88vh] w-full max-w-5xl flex-col overflow-hidden rounded-xl border border-edge bg-panel text-xs text-neutral-200 shadow-2xl"
      >
        <header className="flex flex-wrap items-center justify-between gap-2 border-b border-edge px-4 py-3">
          <div className="flex items-center gap-2">
            <Columns2 size={15} className="text-accent" aria-hidden="true" />
            <h2 className="text-sm font-semibold text-neutral-100">{t("kube.compare.title")}</h2>
          </div>
          <div className="flex items-center gap-3">
            <label className="inline-flex cursor-pointer items-center gap-1.5 text-[11px] text-weak">
              <input
                type="checkbox"
                checked={onlyDiff}
                onChange={(e) => setOnlyDiff(e.currentTarget.checked)}
                className="accent-[var(--color-accent)]"
              />
              {t("kube.compare.onlyDiff")}
            </label>
            <button
              type="button"
              aria-label={t("kube.compare.close")}
              onClick={onClose}
              className="ui-icon-btn"
            >
              <X size={14} aria-hidden="true" />
            </button>
          </div>
        </header>

        <div className="grid grid-cols-[180px_minmax(0,1fr)_minmax(0,1fr)] border-b border-edge bg-bg px-4 py-2 text-[11px] font-semibold">
          <span className="text-weak">Field</span>
          <span className="truncate pr-2 text-neutral-100">
            {left.kindLabel} · {left.row.namespace ? `${left.row.namespace}/` : ""}
            {left.row.name}
          </span>
          <span className="truncate text-neutral-100">
            {right.kindLabel} · {right.row.namespace ? `${right.row.namespace}/` : ""}
            {right.row.name}
          </span>
        </div>

        <div className="min-h-0 flex-1 divide-y divide-edge overflow-auto">
          {fields.map((row) => (
            <div
              key={row.key}
              className={`grid grid-cols-[180px_minmax(0,1fr)_minmax(0,1fr)] gap-3 px-4 py-2 font-mono text-[11px] ${
                row.changed ? "bg-accent/[0.06]" : ""
              }`}
            >
              <div className="flex items-center gap-1.5 text-weak">
                <span className="truncate font-sans font-medium">{row.key}</span>
                {row.changed && (
                  <span className="rounded border border-accent/35 bg-accent/12 px-1 py-0.5 font-sans text-[9px] text-accent">
                    {t("kube.compare.diff")}
                  </span>
                )}
              </div>
              <div className="break-all text-neutral-200">{row.left}</div>
              <div className={`break-all ${row.changed ? "text-accent" : "text-neutral-200"}`}>
                {row.right}
              </div>
            </div>
          ))}
        </div>
      </div>
    </div>,
    document.body,
  );
}
