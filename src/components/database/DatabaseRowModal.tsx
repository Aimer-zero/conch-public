import { useState } from "react";
import { X } from "lucide-react";
import { useI18n } from "../../lib/i18n";
import { useDialog } from "../../lib/useDialog";
import type { SqlTableColumn } from "../../lib/ultimateParityIpc";

export interface RowModalDraft {
  mode: "insert" | "edit";
  pkValues?: Record<string, string | null>;
  initialValues: Record<string, string | null>;
}

interface Props {
  tableName: string;
  columns: SqlTableColumn[];
  modal: RowModalDraft;
  onSubmit: (values: Record<string, string | null>) => Promise<void>;
  onClose: () => void;
}

export function DatabaseRowModal({ tableName, columns, modal, onSubmit, onClose }: Props) {
  const { t } = useI18n();
  const dialogRef = useDialog(onClose);

  const [values, setValues] = useState<Record<string, string | null>>(() => ({ ...modal.initialValues }));
  const [touched, setTouched] = useState<Record<string, boolean>>({});
  const [saving, setSaving] = useState(false);

  async function handleSave() {
    if (saving) return;
    const payload: Record<string, string | null> = {};
    for (const col of columns) {
      const val = values[col.name];
      if (modal.mode === "insert") {
        // Skip untouched auto-increment / defaulted columns on insert so DB fills defaults cleanly
        const hasAutoOrDefault =
          col.defaultValue !== null ||
          /auto_increment|serial|identity|nextval/i.test(`${col.extra} ${col.defaultValue ?? ""}`);
        if (!touched[col.name] && (val === undefined || val === "" || val === null) && hasAutoOrDefault) {
          continue;
        }
        if (!touched[col.name] && val === undefined) continue;
        payload[col.name] = val ?? null;
      } else {
        // Edit mode: only include fields actually modified (never needlessly overwrite PKs)
        if (!touched[col.name]) continue;
        payload[col.name] = val ?? null;
      }
    }
    if (Object.keys(payload).length === 0) {
      onClose();
      return;
    }
    setSaving(true);
    try {
      await onSubmit(payload);
    } finally {
      setSaving(false);
    }
  }

  return (
    <div
      className="fixed inset-0 z-50 grid place-items-center bg-black/70 p-4"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) onClose();
      }}
    >
      <div
        ref={dialogRef}
        role="dialog"
        aria-modal="true"
        aria-label={`${modal.mode === "insert" ? t("db.addRow") : t("db.editRow")} · ${tableName}`}
        tabIndex={-1}
        className="flex max-h-[80vh] w-full max-w-lg flex-col rounded-xl border border-edge bg-panel p-5 text-xs shadow-2xl outline-none"
      >
        <div className="mb-3 flex items-center justify-between">
          <h3 className="text-sm font-semibold text-neutral-100">
            {modal.mode === "insert" ? t("db.addRow") : t("db.editRow")} · {tableName}
          </h3>
          <button type="button" onClick={onClose} aria-label={t("common.close")} className="toolbar-button">
            <X size={14} />
          </button>
        </div>
        <div className="min-h-0 flex-1 space-y-2.5 overflow-y-auto pr-1">
          {columns.map((col) => {
            const isNull = values[col.name] === null;
            return (
              <div key={col.name} className="block">
                <div className="mb-1 flex items-center justify-between gap-2 text-weak">
                  <span className="flex items-center gap-1.5 font-mono text-neutral-200">
                    {col.name}
                    {col.primaryKey && (
                      <span className="rounded bg-ok/15 px-1 text-[9px] font-semibold text-ok">PK</span>
                    )}
                  </span>
                  <div className="flex items-center gap-2">
                    <span className="font-mono text-[10px]">
                      {col.dataType} {col.nullable ? "NULL" : "NOT NULL"}
                    </span>
                    {col.nullable && (
                      <button
                        type="button"
                        onClick={() => {
                          setTouched((prev) => ({ ...prev, [col.name]: true }));
                          setValues((cur) => ({ ...cur, [col.name]: cur[col.name] === null ? "" : null }));
                        }}
                        className={`rounded border px-1.5 py-0.5 font-mono text-[9px] ${
                          isNull
                            ? "border-warn/40 bg-warn/15 text-warn"
                            : "border-edge bg-bg text-weak hover:text-neutral-200"
                        }`}
                      >
                        NULL
                      </button>
                    )}
                  </div>
                </div>
                <input
                  disabled={isNull}
                  className="w-full rounded-md border border-edge bg-bg px-2.5 py-1.5 font-mono text-neutral-100 disabled:text-neutral-500"
                  value={isNull ? "" : (values[col.name] ?? "")}
                  onChange={(e) => {
                    setTouched((prev) => ({ ...prev, [col.name]: true }));
                    setValues((cur) => ({ ...cur, [col.name]: e.target.value }));
                  }}
                  placeholder={isNull ? "NULL" : col.defaultValue ? `DEFAULT (${col.defaultValue})` : ""}
                />
              </div>
            );
          })}
        </div>
        <div className="mt-4 flex justify-end gap-2">
          <button
            type="button"
            onClick={onClose}
            className="rounded-md border border-edge px-3 py-1.5 text-weak hover:bg-raised"
          >
            {t("common.cancel")}
          </button>
          <button
            type="button"
            disabled={saving}
            onClick={() => void handleSave()}
            className="rounded-md border border-edge bg-raised px-3.5 py-1.5 font-medium text-neutral-100 hover:bg-neutral-700/60 disabled:opacity-40"
          >
            {t("db.saveCell")}
          </button>
        </div>
      </div>
    </div>
  );
}
