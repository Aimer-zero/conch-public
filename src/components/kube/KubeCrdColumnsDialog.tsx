import { useState } from "react";
import { ArrowDown, ArrowUp, Columns3, Plus, RotateCcw, Trash2, X } from "lucide-react";
import type { KubeCrdColumnSpec } from "../../lib/kube";
import {
  CRD_JSONPATH_PRESETS,
  MAX_CRD_CUSTOM_COLUMNS,
  validateCrdColumnSpecs,
} from "../../lib/kubeCrdColumns";
import { tr, useI18nStore } from "../../lib/i18n";
import { useDialog } from "../../lib/useDialog";

interface Props {
  crdName: string;
  initialColumns: KubeCrdColumnSpec[];
  defaultColumns?: KubeCrdColumnSpec[];
  onSave: (columns: KubeCrdColumnSpec[]) => void;
  onReset: () => void;
  onClose: () => void;
}

export function KubeCrdColumnsDialog({
  crdName,
  initialColumns,
  defaultColumns,
  onSave,
  onReset,
  onClose,
}: Props) {
  const en = useI18nStore((s) => s.locale) === "en";
  const dialogRef = useDialog(onClose);
  const [rows, setRows] = useState<KubeCrdColumnSpec[]>(() =>
    initialColumns.length > 0
      ? initialColumns.map((c) => ({ ...c }))
      : defaultColumns?.length
        ? defaultColumns.map((c) => ({ ...c }))
        : [{ name: "Phase", jsonPath: ".status.phase" }],
  );
  const [error, setError] = useState<string | null>(null);

  const canAdd = rows.length < MAX_CRD_CUSTOM_COLUMNS;

  const updateRow = (index: number, patch: Partial<KubeCrdColumnSpec>) => {
    setError(null);
    setRows((prev) => prev.map((r, i) => (i === index ? { ...r, ...patch } : r)));
  };

  const moveRow = (index: number, delta: -1 | 1) => {
    const nextIdx = index + delta;
    if (nextIdx < 0 || nextIdx >= rows.length) return;
    setRows((prev) => {
      const copy = [...prev];
      const [item] = copy.splice(index, 1);
      copy.splice(nextIdx, 0, item);
      return copy;
    });
  };

  const removeRow = (index: number) => {
    setError(null);
    setRows((prev) => prev.filter((_, i) => i !== index));
  };

  const addPreset = (spec: KubeCrdColumnSpec) => {
    setError(null);
    setRows((prev) => {
      if (prev.length >= MAX_CRD_CUSTOM_COLUMNS) return prev;
      if (prev.some((item) => item.jsonPath.trim() === spec.jsonPath)) return prev;
      return [...prev, { ...spec }];
    });
  };

  const handleSubmit = (e: React.FormEvent) => {
    e.preventDefault();
    if (rows.length === 0) {
      onReset();
      return;
    }
    const err = validateCrdColumnSpecs(rows, en);
    if (err) {
      setError(err);
      return;
    }
    onSave(rows.map((r) => ({ name: r.name.trim(), jsonPath: r.jsonPath.trim() })));
  };

  return (
    <div
      ref={dialogRef}
      role="dialog"
      aria-modal="true"
      aria-label={tr(en, "kube.crdCols.dialogAria", { crdName })}
      tabIndex={-1}
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) onClose();
      }}
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/75 p-4 backdrop-blur-sm"
    >
      <form
        onSubmit={handleSubmit}
        className="flex max-h-[88vh] w-[580px] max-w-[95vw] flex-col overflow-hidden rounded-xl border border-edge bg-panel text-xs text-neutral-100 shadow-2xl"
      >
        <header className="flex items-center justify-between border-b border-edge bg-sidebar px-4 py-3">
          <div className="flex min-w-0 items-center gap-2">
            <Columns3 size={15} className="shrink-0 text-neutral-300" aria-hidden="true" />
            <div className="min-w-0">
              <h3 className="text-xs font-semibold text-neutral-100">{tr(en, "kube.crdCols.title")}</h3>
              <p className="truncate font-mono text-[11px] text-weak">{crdName}</p>
            </div>
          </div>
          <button
            type="button"
            aria-label={tr(en, "kube.crdCols.close")}
            onClick={onClose}
            className="rounded p-1 text-weak hover:bg-raised hover:text-neutral-100"
          >
            <X size={14} />
          </button>
        </header>

        <div className="min-h-0 flex-1 space-y-3 overflow-y-auto px-4 py-3.5">
          <p className="text-[11px] leading-4 text-weak">{tr(en, "kube.crdCols.hint")}</p>

          <div className="flex flex-wrap items-center gap-1.5">
            <span className="text-[11px] text-weak">{tr(en, "kube.crdCols.quickInsert")}</span>
            {CRD_JSONPATH_PRESETS.map((preset) => (
              <button
                key={preset.spec.jsonPath}
                type="button"
                disabled={!canAdd}
                onClick={() => addPreset(preset.spec)}
                className="rounded border border-edge bg-bg px-2 py-0.5 text-[11px] text-neutral-300 hover:border-white/20 hover:bg-raised hover:text-neutral-100 disabled:opacity-40"
              >
                + {en ? preset.labelEn : preset.labelZh}
              </button>
            ))}
          </div>

          <div className="space-y-2">
            {rows.map((row, index) => (
              <div
                key={index}
                className="grid grid-cols-[120px_minmax(0,1fr)_auto] items-center gap-2 rounded-lg border border-edge bg-bg/60 p-2"
              >
                <input
                  aria-label={tr(en, "kube.crdCols.colNameAria", { index: index + 1 })}
                  value={row.name}
                  onChange={(e) => updateRow(index, { name: e.target.value })}
                  placeholder={tr(en, "kube.crdCols.colNamePlaceholder")}
                  className="h-7 rounded border border-edge bg-bg px-2 text-xs text-neutral-100 outline-none focus:border-neutral-400"
                />
                <input
                  aria-label={tr(en, "kube.crdCols.colJsonPathAria", { index: index + 1 })}
                  value={row.jsonPath}
                  onChange={(e) => updateRow(index, { jsonPath: e.target.value })}
                  placeholder=".spec.replicas"
                  className="h-7 rounded border border-edge bg-bg px-2 font-mono text-[11.5px] text-neutral-100 outline-none focus:border-neutral-400"
                />
                <div className="flex items-center gap-0.5">
                  <button
                    type="button"
                    disabled={index === 0}
                    aria-label={tr(en, "kube.crdCols.moveUp")}
                    onClick={() => moveRow(index, -1)}
                    className="rounded p-1 text-weak hover:bg-raised hover:text-neutral-100 disabled:opacity-30"
                  >
                    <ArrowUp size={12} />
                  </button>
                  <button
                    type="button"
                    disabled={index === rows.length - 1}
                    aria-label={tr(en, "kube.crdCols.moveDown")}
                    onClick={() => moveRow(index, 1)}
                    className="rounded p-1 text-weak hover:bg-raised hover:text-neutral-100 disabled:opacity-30"
                  >
                    <ArrowDown size={12} />
                  </button>
                  <button
                    type="button"
                    aria-label={tr(en, "kube.crdCols.removeCol")}
                    onClick={() => removeRow(index)}
                    className="rounded p-1 text-weak hover:bg-danger/15 hover:text-danger"
                  >
                    <Trash2 size={12} />
                  </button>
                </div>
              </div>
            ))}
          </div>

          <div className="flex flex-wrap items-center justify-between gap-2 pt-1">
            <button
              type="button"
              disabled={!canAdd}
              onClick={() => setRows((prev) => [...prev, { name: "", jsonPath: "." }])}
              className="inline-flex items-center gap-1 rounded border border-edge bg-bg px-2.5 py-1 text-xs text-neutral-200 hover:bg-raised disabled:opacity-40"
            >
              <Plus size={12} />
              {tr(en, "kube.crdCols.addCol", { count: rows.length, max: MAX_CRD_CUSTOM_COLUMNS })}
            </button>

            {defaultColumns && defaultColumns.length > 0 && (
              <button
                type="button"
                onClick={() => {
                  setError(null);
                  setRows(defaultColumns.map((c) => ({ ...c })));
                }}
                className="text-[11px] text-weak hover:text-neutral-200"
              >
                {tr(en, "kube.crdCols.loadPrinterCols")}
              </button>
            )}
          </div>

          {error && (
            <p
              role="alert"
              className="rounded border border-danger/35 bg-danger/10 px-2.5 py-1.5 text-xs text-danger"
            >
              {error}
            </p>
          )}
        </div>

        <footer className="flex items-center justify-between border-t border-edge bg-sidebar px-4 py-2.5">
          <button
            type="button"
            onClick={onReset}
            className="inline-flex items-center gap-1 rounded border border-edge bg-panel px-2.5 py-1 text-xs text-weak hover:bg-raised hover:text-neutral-100"
          >
            <RotateCcw size={12} />
            {tr(en, "kube.crdCols.resetDefault")}
          </button>
          <div className="flex items-center gap-2">
            <button
              type="button"
              onClick={onClose}
              className="rounded border border-edge bg-panel px-3 py-1 text-xs text-neutral-300 hover:bg-raised"
            >
              {tr(en, "kube.crdCols.cancel")}
            </button>
            <button
              type="submit"
              className="rounded bg-neutral-100 px-3.5 py-1 text-xs font-medium text-bg hover:bg-white"
            >
              {tr(en, "kube.crdCols.saveRefresh")}
            </button>
          </div>
        </footer>
      </form>
    </div>
  );
}
