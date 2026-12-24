import { useMemo, useState } from "react";
import { Copy, Lock, Play, Plus, Table2, Terminal, Trash2, X } from "lucide-react";
import { useI18n } from "../../lib/i18n";
import { useDialog } from "../../lib/useDialog";
import type { SqlDbType } from "../../lib/ultimateParityIpc";
import { useToastStore } from "../../stores/toast";
import { Select } from "../Select";
import { buildAddColumnDdl, buildCreateTableDdl, type DdlColumnDraft } from "./dbMeta";

interface Props {
  dbType: SqlDbType;
  activeTable: string;
  readOnly: boolean;
  onExecuteDdl: (ddl: string) => Promise<void>;
  onOpenInSql: (ddl: string) => void;
  onClose: () => void;
}

function typePresetsForDialect(dbType: SqlDbType): string[] {
  if (dbType === "clickhouse") {
    return [
      "UInt64",
      "Int64",
      "String",
      "DateTime64(3)",
      "Float64",
      "Bool",
      "UUID",
      "LowCardinality(String)",
    ];
  }
  if (dbType === "postgres") {
    return [
      "BIGSERIAL",
      "BIGINT",
      "INTEGER",
      "VARCHAR(128)",
      "TEXT",
      "BOOLEAN",
      "TIMESTAMPTZ",
      "JSONB",
      "UUID",
      "NUMERIC(12,2)",
    ];
  }
  if (dbType === "sqlite") {
    return ["INTEGER", "TEXT", "REAL", "BLOB", "NUMERIC"];
  }
  return [
    "BIGINT AUTO_INCREMENT",
    "BIGINT",
    "INT",
    "VARCHAR(128)",
    "TEXT",
    "TINYINT(1)",
    "DATETIME",
    "JSON",
    "DECIMAL(12,2)",
  ];
}

function initialColumnsForDialect(dbType: SqlDbType): DdlColumnDraft[] {
  if (dbType === "clickhouse") {
    return [
      { name: "id", dataType: "UInt64", nullable: false, primaryKey: true, defaultValue: "" },
      {
        name: "created_at",
        dataType: "DateTime64(3)",
        nullable: false,
        primaryKey: false,
        defaultValue: "now64(3)",
      },
      { name: "payload", dataType: "String", nullable: true, primaryKey: false, defaultValue: "" },
    ];
  }
  if (dbType === "postgres") {
    return [
      { name: "id", dataType: "BIGSERIAL", nullable: false, primaryKey: true, defaultValue: "" },
      { name: "name", dataType: "VARCHAR(128)", nullable: false, primaryKey: false, defaultValue: "" },
      {
        name: "created_at",
        dataType: "TIMESTAMPTZ",
        nullable: false,
        primaryKey: false,
        defaultValue: "NOW()",
      },
    ];
  }
  if (dbType === "sqlite") {
    return [
      { name: "id", dataType: "INTEGER", nullable: false, primaryKey: true, defaultValue: "" },
      { name: "name", dataType: "TEXT", nullable: false, primaryKey: false, defaultValue: "" },
      {
        name: "created_at",
        dataType: "TEXT",
        nullable: false,
        primaryKey: false,
        defaultValue: "CURRENT_TIMESTAMP",
      },
    ];
  }
  return [
    { name: "id", dataType: "BIGINT AUTO_INCREMENT", nullable: false, primaryKey: true, defaultValue: "" },
    { name: "name", dataType: "VARCHAR(128)", nullable: false, primaryKey: false, defaultValue: "" },
    {
      name: "created_at",
      dataType: "DATETIME",
      nullable: false,
      primaryKey: false,
      defaultValue: "CURRENT_TIMESTAMP",
    },
  ];
}

export function DatabaseDdlModal({
  dbType,
  activeTable,
  readOnly,
  onExecuteDdl,
  onOpenInSql,
  onClose,
}: Props) {
  const { t } = useI18n();
  const pushToast = useToastStore((s) => s.push);
  const dialogRef = useDialog(onClose);

  const [mode, setMode] = useState<"create" | "alter">(activeTable ? "create" : "create");
  const [tableName, setTableName] = useState(mode === "alter" && activeTable ? activeTable : "new_events");
  const [chEngine, setChEngine] = useState("MergeTree()");
  const [columns, setColumns] = useState<DdlColumnDraft[]>(() => initialColumnsForDialect(dbType));
  const [alterCol, setAlterCol] = useState<DdlColumnDraft>(() => ({
    name: "extra_note",
    dataType: dbType === "clickhouse" ? "String" : dbType === "sqlite" ? "TEXT" : "VARCHAR(255)",
    nullable: true,
    primaryKey: false,
    defaultValue: "",
  }));
  const [executing, setExecuting] = useState(false);

  const presets = useMemo(() => typePresetsForDialect(dbType), [dbType]);

  const ddlPreview = useMemo(() => {
    if (mode === "alter") {
      return buildAddColumnDdl(activeTable || tableName, alterCol, dbType);
    }
    return buildCreateTableDdl(tableName, columns, dbType, chEngine);
  }, [mode, activeTable, tableName, columns, alterCol, dbType, chEngine]);

  function updateCol(idx: number, patch: Partial<DdlColumnDraft>) {
    setColumns((prev) => prev.map((c, i) => (i === idx ? { ...c, ...patch } : c)));
  }

  function addRow() {
    setColumns((prev) => [
      ...prev,
      {
        name: `col_${prev.length + 1}`,
        dataType: presets[2] ?? "TEXT",
        nullable: true,
        primaryKey: false,
        defaultValue: "",
      },
    ]);
  }

  async function handleExecute() {
    if (!ddlPreview.trim() || executing) return;
    if (readOnly) {
      pushToast("error", t("db.readOnlyBlocked"));
      return;
    }
    setExecuting(true);
    try {
      await onExecuteDdl(ddlPreview);
      pushToast("success", t("db.ddlExecuted"));
      onClose();
    } catch (e) {
      pushToast("error", String(e));
    } finally {
      setExecuting(false);
    }
  }

  return (
    <div
      className="fixed inset-0 z-50 grid place-items-center bg-black/75 p-4"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) onClose();
      }}
    >
      <div
        ref={dialogRef}
        role="dialog"
        aria-modal="true"
        aria-label={t("db.ddlTitle")}
        tabIndex={-1}
        className="flex max-h-[86vh] w-full max-w-4xl flex-col overflow-hidden rounded-xl border border-edge bg-panel text-xs shadow-2xl outline-none"
      >
        {/* Header */}
        <div className="flex shrink-0 items-center justify-between border-b border-edge bg-sidebar px-5 py-3">
          <div className="flex items-center gap-2.5">
            <Table2 size={15} className="text-neutral-300" />
            <h3 className="text-sm font-semibold text-neutral-100">{t("db.ddlTitle")}</h3>
            <span className="rounded border border-edge bg-panel px-1.5 py-0.5 font-mono text-[10px] uppercase text-weak">
              {dbType}
            </span>
            {readOnly && (
              <span className="inline-flex items-center gap-1 rounded border border-warn/35 bg-warn/10 px-1.5 py-0.5 font-mono text-[10px] text-warn">
                <Lock size={10} />
                RO
              </span>
            )}
          </div>
          <div className="flex items-center gap-2">
            <div className="flex rounded-md border border-edge bg-bg p-0.5">
              <button
                type="button"
                onClick={() => setMode("create")}
                className={`rounded px-2.5 py-1 text-[11px] font-medium transition-colors ${
                  mode === "create" ? "bg-panel text-neutral-100" : "text-weak hover:text-neutral-200"
                }`}
              >
                {t("db.ddlCreateTable")}
              </button>
              <button
                type="button"
                disabled={!activeTable}
                onClick={() => {
                  setMode("alter");
                  if (activeTable) setTableName(activeTable);
                }}
                className={`rounded px-2.5 py-1 text-[11px] font-medium transition-colors disabled:opacity-40 ${
                  mode === "alter" ? "bg-panel text-neutral-100" : "text-weak hover:text-neutral-200"
                }`}
              >
                {t("db.ddlAddColumn")}
              </button>
            </div>
            <button type="button" onClick={onClose} aria-label={t("common.close")} className="toolbar-button">
              <X size={14} />
            </button>
          </div>
        </div>

        {/* 2-Column Body: Visual Builder Left | Live DDL Preview Right */}
        <div className="grid min-h-0 flex-1 grid-cols-1 divide-y divide-edge md:grid-cols-[minmax(0,1.45fr)_minmax(260px,1fr)] md:divide-x md:divide-y-0">
          {/* Left: Visual Designer */}
          <div className="flex min-h-0 flex-col overflow-auto p-4">
            <div className="mb-3 grid grid-cols-2 gap-3">
              <label className="block">
                <span className="mb-1 block text-[11px] text-weak">{t("db.ddlTableName")}</span>
                <input
                  value={mode === "alter" ? activeTable : tableName}
                  disabled={mode === "alter"}
                  onChange={(e) => setTableName(e.target.value)}
                  className="w-full rounded-md border border-edge bg-bg px-2.5 py-1.5 font-mono text-neutral-100 disabled:opacity-60"
                  placeholder="public.audit_events"
                />
              </label>
              {mode === "create" && dbType === "clickhouse" && (
                <label className="block">
                  <span className="mb-1 block text-[11px] text-weak">{t("db.ddlEngine")}</span>
                  <Select
                    aria-label={t("db.ddlEngine")}
                    className="w-full"
                    value={chEngine}
                    options={[
                      { value: "MergeTree()", label: "MergeTree()" },
                      { value: "ReplacingMergeTree()", label: "ReplacingMergeTree()" },
                      { value: "SummingMergeTree()", label: "SummingMergeTree()" },
                    ]}
                    onValueChange={setChEngine}
                  />
                </label>
              )}
            </div>

            {mode === "create" ? (
              <div className="space-y-2">
                <div className="grid grid-cols-[minmax(0,1fr)_130px_44px_38px_minmax(0,0.8fr)_28px] items-center gap-1.5 px-1 text-[10px] font-medium text-weak">
                  <span>{t("db.ddlColumnName")}</span>
                  <span>{t("db.ddlColumnType")}</span>
                  <span className="text-center">{t("db.ddlNullable")}</span>
                  <span className="text-center">{t("db.ddlPrimaryKey")}</span>
                  <span>{t("db.ddlDefault")}</span>
                  <span />
                </div>
                {columns.map((col, idx) => (
                  <div
                    key={idx}
                    className="grid grid-cols-[minmax(0,1fr)_130px_44px_38px_minmax(0,0.8fr)_28px] items-center gap-1.5"
                  >
                    <input
                      aria-label={`${t("db.ddlColumnName")} ${idx + 1}`}
                      value={col.name}
                      onChange={(e) => updateCol(idx, { name: e.target.value })}
                      className="rounded border border-edge bg-bg px-2 py-1 font-mono text-[11px] text-neutral-100"
                    />
                    <Select
                      aria-label={`${t("db.ddlColumnType")} ${idx + 1}`}
                      className="w-full"
                      value={presets.includes(col.dataType) ? col.dataType : presets[0]}
                      options={presets.map((p) => ({ value: p, label: p }))}
                      onValueChange={(v) => updateCol(idx, { dataType: v })}
                    />
                    <label className="flex justify-center">
                      <input
                        type="checkbox"
                        checked={col.nullable}
                        onChange={(e) => updateCol(idx, { nullable: e.target.checked })}
                        className="accent-neutral-300"
                      />
                    </label>
                    <label className="flex justify-center">
                      <input
                        type="checkbox"
                        checked={col.primaryKey}
                        onChange={(e) => updateCol(idx, { primaryKey: e.target.checked })}
                        className="accent-neutral-300"
                      />
                    </label>
                    <input
                      aria-label={`${t("db.ddlDefault")} ${idx + 1}`}
                      value={col.defaultValue}
                      onChange={(e) => updateCol(idx, { defaultValue: e.target.value })}
                      placeholder="—"
                      className="rounded border border-edge bg-bg px-2 py-1 font-mono text-[11px] text-neutral-100"
                    />
                    <button
                      type="button"
                      disabled={columns.length <= 1}
                      onClick={() => setColumns((prev) => prev.filter((_, i) => i !== idx))}
                      className="inline-flex h-6 w-6 items-center justify-center rounded text-weak hover:bg-raised hover:text-danger disabled:opacity-30"
                    >
                      <Trash2 size={11} />
                    </button>
                  </div>
                ))}
                <button
                  type="button"
                  onClick={addRow}
                  className="mt-1 inline-flex items-center gap-1 rounded-md border border-edge bg-bg px-2.5 py-1 text-[11px] text-neutral-200 hover:bg-raised"
                >
                  <Plus size={11} />
                  {t("db.ddlAddField")}
                </button>
              </div>
            ) : (
              <div className="space-y-3 rounded-lg border border-edge bg-bg/60 p-3">
                <div className="grid grid-cols-2 gap-3">
                  <label className="block">
                    <span className="mb-1 block text-[11px] text-weak">{t("db.ddlColumnName")}</span>
                    <input
                      value={alterCol.name}
                      onChange={(e) => setAlterCol((prev) => ({ ...prev, name: e.target.value }))}
                      className="w-full rounded-md border border-edge bg-bg px-2.5 py-1.5 font-mono text-neutral-100"
                    />
                  </label>
                  <label className="block">
                    <span className="mb-1 block text-[11px] text-weak">{t("db.ddlColumnType")}</span>
                    <Select
                      aria-label={t("db.ddlColumnType")}
                      className="w-full"
                      value={presets.includes(alterCol.dataType) ? alterCol.dataType : presets[0]}
                      options={presets.map((p) => ({ value: p, label: p }))}
                      onValueChange={(v) => setAlterCol((prev) => ({ ...prev, dataType: v }))}
                    />
                  </label>
                </div>
                <div className="grid grid-cols-2 items-center gap-3">
                  <label className="block">
                    <span className="mb-1 block text-[11px] text-weak">{t("db.ddlDefault")}</span>
                    <input
                      value={alterCol.defaultValue}
                      onChange={(e) => setAlterCol((prev) => ({ ...prev, defaultValue: e.target.value }))}
                      placeholder="NULL / 'active' / 0"
                      className="w-full rounded-md border border-edge bg-bg px-2.5 py-1.5 font-mono text-neutral-100"
                    />
                  </label>
                  <label className="mt-4 inline-flex items-center gap-2 text-neutral-200">
                    <input
                      type="checkbox"
                      checked={alterCol.nullable}
                      onChange={(e) => setAlterCol((prev) => ({ ...prev, nullable: e.target.checked }))}
                      className="accent-neutral-300"
                    />
                    {t("db.ddlNullable")}
                  </label>
                </div>
              </div>
            )}
          </div>

          {/* Right: Live DDL Preview */}
          <div className="flex min-h-0 flex-col bg-bg/60 p-4">
            <div className="mb-2 flex items-center justify-between">
              <span className="text-[11px] font-medium text-neutral-300">{t("db.ddlPreview")}</span>
              <button
                type="button"
                disabled={!ddlPreview}
                onClick={() => {
                  void navigator.clipboard?.writeText(ddlPreview);
                  pushToast("success", t("db.copiedCell"));
                }}
                className="toolbar-button text-[11px] disabled:opacity-40"
              >
                <Copy size={11} />
              </button>
            </div>
            <pre className="min-h-[160px] flex-1 overflow-auto rounded-md border border-edge bg-bg p-3 font-mono text-[11px] leading-relaxed text-neutral-200">
              {ddlPreview || "--"}
            </pre>
          </div>
        </div>

        {/* Footer */}
        <div className="flex shrink-0 items-center justify-between border-t border-edge bg-sidebar px-5 py-3">
          <button
            type="button"
            disabled={!ddlPreview}
            onClick={() => {
              onOpenInSql(ddlPreview);
              onClose();
            }}
            className="toolbar-button text-[11px] disabled:opacity-40"
          >
            <Terminal size={12} />
            {t("db.ddlOpenInSql")}
          </button>
          <div className="flex items-center gap-2">
            <button
              type="button"
              onClick={onClose}
              className="rounded-md border border-edge px-3 py-1.5 text-weak hover:bg-raised"
            >
              {t("common.cancel")}
            </button>
            <button
              type="button"
              disabled={!ddlPreview || readOnly || executing}
              onClick={() => void handleExecute()}
              className="inline-flex items-center gap-1.5 rounded-md border border-edge bg-raised px-3.5 py-1.5 font-medium text-neutral-100 hover:bg-neutral-700/60 disabled:opacity-40"
            >
              <Play size={11} />
              {executing ? t("db.running") : t("db.ddlExecute")}
            </button>
          </div>
        </div>
      </div>
    </div>
  );
}
