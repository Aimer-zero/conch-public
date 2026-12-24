import { useCallback, useEffect, useRef, useState } from "react";
import {
  Braces,
  Copy,
  Download,
  Lock,
  Play,
  Plus,
  RefreshCw,
  Sparkles,
  Table2,
  Terminal,
  Trash2,
  X,
} from "lucide-react";
import { askAi } from "../../lib/agent/askAi";
import { useScopedAsync } from "../../lib/asyncScope";
import { useI18n } from "../../lib/i18n";
import { useDialog } from "../../lib/useDialog";
import {
  ultimateParityIpc,
  type DbConnectionRecord,
  type MongoFindResult,
  type SqlTableColumn,
} from "../../lib/ultimateParityIpc";
import { useToastStore } from "../../stores/toast";
import { ConfirmDialog } from "../ConfirmDialog";
import { CodeEditor, supportsRichCodeEditor } from "../editor/CodeEditor";
import { isReadOnlyMongoCommand } from "./dbMeta";

interface Props {
  conn: DbConnectionRecord;
  activeDb: string;
  activeCollection: string;
  readOnly: boolean;
  onError: (msg: string) => void;
}

function isDestructiveMongoCommand(cmd: Record<string, unknown>): boolean {
  const keys = Object.keys(cmd).map((k) => k.toLowerCase());
  return keys.some((k) =>
    [
      "drop",
      "dropdatabase",
      "delete",
      "deletemany",
      "remove",
      "dropindexes",
      "renamecollection",
      "shutdown",
    ].includes(k),
  );
}

function MongoInsertModal({
  activeCollection,
  insertDraft,
  onChangeDraft,
  onSave,
  onClose,
}: {
  activeCollection: string;
  insertDraft: string;
  onChangeDraft: (v: string) => void;
  onSave: () => void;
  onClose: () => void;
}) {
  const { t } = useI18n();
  const dialogRef = useDialog(onClose);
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
        aria-label={t("db.mongoInsertDoc")}
        tabIndex={-1}
        className="w-full max-w-lg rounded-xl border border-edge bg-panel p-4 text-xs shadow-2xl outline-none"
      >
        <div className="mb-3 flex items-center justify-between">
          <span className="font-semibold text-neutral-100">
            {t("db.mongoInsertDoc")} · {activeCollection}
          </span>
          <button type="button" aria-label={t("common.close")} onClick={onClose} className="toolbar-button">
            <X size={13} />
          </button>
        </div>
        {supportsRichCodeEditor() ? (
          <div className="h-48 w-full overflow-hidden rounded-md border border-edge bg-bg">
            <CodeEditor
              value={insertDraft}
              onChange={onChangeDraft}
              language="json"
              ariaLabel={t("db.mongoInsertDoc")}
            />
          </div>
        ) : (
          <textarea
            aria-label={t("db.mongoInsertDoc")}
            value={insertDraft}
            onChange={(e) => onChangeDraft(e.target.value)}
            rows={8}
            spellCheck={false}
            className="w-full rounded-md border border-edge bg-bg p-2.5 font-mono text-xs text-neutral-100"
          />
        )}
        <div className="mt-3 flex justify-end gap-2">
          <button
            type="button"
            onClick={onClose}
            className="rounded-md border border-edge px-3 py-1.5 text-weak hover:bg-raised"
          >
            {t("common.cancel")}
          </button>
          <button
            type="button"
            onClick={onSave}
            className="rounded-md border border-edge bg-raised px-3 py-1.5 font-medium text-neutral-100 hover:bg-neutral-700/60"
          >
            {t("common.save")}
          </button>
        </div>
      </div>
    </div>
  );
}

export function MongoBrowserView({ conn, activeDb, activeCollection, readOnly, onError }: Props) {
  const { t, locale } = useI18n();
  const pushToast = useToastStore((s) => s.push);

  const [mode, setMode] = useState<"docs" | "schema" | "command">("docs");
  const [filterText, setFilterText] = useState("{}");
  const [sortText, setSortText] = useState('{"_id": -1}');
  const [skip, setSkip] = useState(0);
  const limit = 50;
  const [result, setResult] = useState<MongoFindResult | null>(null);
  const [schemaCols, setSchemaCols] = useState<SqlTableColumn[]>([]);
  const [loading, setLoading] = useState(false);

  const [insertOpen, setInsertOpen] = useState(false);
  const [insertDraft, setInsertDraft] = useState('{\n  "status": "active",\n  "note": ""\n}');
  const [pendingConfirm, setPendingConfirm] = useState<{
    title: string;
    message: string;
    confirmLabel: string;
    onConfirm: () => void;
  } | null>(null);
  const filterRef = useRef(filterText);
  filterRef.current = filterText;
  const sortRef = useRef(sortText);
  sortRef.current = sortText;

  const [cmdText, setCmdText] = useState('{\n  "dbStats": 1\n}');
  const [cmdOutput, setCmdOutput] = useState("");
  const [cmdRunning, setCmdRunning] = useState(false);
  const viewScope = useScopedAsync(`${conn.id}::${activeDb}::${activeCollection}::${skip}`);
  const collectionScope = useScopedAsync(`${conn.id}::${activeDb}::${activeCollection}`);

  const loadDocs = useCallback(
    async (offset: number) => {
      const token = viewScope.begin("docs");
      if (!activeCollection) {
        setResult(null);
        return;
      }
      setLoading(true);
      onError("");
      try {
        const filter = filterRef.current.trim() ? JSON.parse(filterRef.current) : {};
        const sort = sortRef.current.trim() ? JSON.parse(sortRef.current) : undefined;
        const page = await ultimateParityIpc.mongoFindDocuments({
          connectionId: conn.id,
          collection: activeCollection,
          database: activeDb || undefined,
          filter,
          sort,
          limit,
          skip: offset,
        });
        if (!viewScope.isCurrent(token, "docs")) return;
        setResult(page);
      } catch (e) {
        if (viewScope.isCurrent(token, "docs")) onError(String(e));
      } finally {
        if (viewScope.isCurrent(token, "docs")) setLoading(false);
      }
    },
    [conn.id, activeDb, activeCollection, onError, viewScope],
  );

  const loadSchema = useCallback(async () => {
    const token = collectionScope.begin("schema");
    if (!activeCollection) {
      setSchemaCols([]);
      return;
    }
    setLoading(true);
    onError("");
    try {
      const cols = await ultimateParityIpc.sqlDescribeTable(conn.id, activeCollection, activeDb || undefined);
      if (!collectionScope.isCurrent(token, "schema")) return;
      setSchemaCols(cols);
    } catch (e) {
      if (collectionScope.isCurrent(token, "schema")) onError(String(e));
    } finally {
      if (collectionScope.isCurrent(token, "schema")) setLoading(false);
    }
  }, [conn.id, activeDb, activeCollection, onError, collectionScope]);

  useEffect(() => {
    setSkip(0);
    setResult(null);
    setSchemaCols([]);
    setCmdOutput("");
    setPendingConfirm(null);
    setInsertOpen(false);
  }, [conn.id, activeDb, activeCollection]);

  useEffect(() => {
    if (mode === "docs" && activeCollection) {
      void loadDocs(skip);
    } else if (mode === "schema" && activeCollection) {
      void loadSchema();
    }
  }, [mode, activeCollection, skip, loadDocs, loadSchema]);

  async function handleInsert() {
    if (!activeCollection) return;
    if (readOnly) {
      pushToast("error", t("db.mongoReadOnlyBlocked"));
      return;
    }
    const bound = collectionScope.bind({
      connId: conn.id,
      db: activeDb,
      collection: activeCollection,
    });
    try {
      const doc = JSON.parse(insertDraft);
      if (!doc || typeof doc !== "object" || Array.isArray(doc)) {
        throw new Error("Document must be a JSON object");
      }
      await ultimateParityIpc.mongoInsertDocument(
        bound.payload.connId,
        bound.payload.collection,
        doc as Record<string, unknown>,
        bound.payload.db || undefined,
      );
      pushToast("success", t("db.rowInserted"));
      if (!collectionScope.isBoundValid(bound)) return;
      setInsertOpen(false);
      void loadDocs(0);
    } catch (e) {
      if (collectionScope.isBoundValid(bound)) pushToast("error", String(e));
    }
  }

  function handleDelete(doc: Record<string, unknown>) {
    if (!activeCollection || doc._id === undefined) return;
    if (readOnly) {
      pushToast("error", t("db.mongoReadOnlyBlocked"));
      return;
    }
    const bound = viewScope.bind({
      connId: conn.id,
      connName: conn.name,
      db: activeDb,
      collection: activeCollection,
      docId: doc._id,
      offset: skip,
    });
    const envPrefix = conn.envTag === "prod" ? "[PROD] " : "";
    setPendingConfirm({
      title: `${envPrefix}${t("db.mongoDeleteDoc")}`,
      message: `${bound.payload.connName} · ${bound.payload.collection} (_id=${String(bound.payload.docId)})`,
      confirmLabel: t("common.delete"),
      onConfirm: () => {
        setPendingConfirm(null);
        if (!viewScope.isBoundValid(bound)) return;
        void (async () => {
          try {
            await ultimateParityIpc.mongoDeleteDocument(
              bound.payload.connId,
              bound.payload.collection,
              { _id: bound.payload.docId },
              bound.payload.db || undefined,
            );
            pushToast("success", t("db.rowDeleted"));
            if (!viewScope.isBoundValid(bound)) return;
            void loadDocs(bound.payload.offset);
          } catch (e) {
            if (viewScope.isBoundValid(bound)) pushToast("error", String(e));
          }
        })();
      },
    });
  }

  async function executeMongoCommand(
    parsed: Record<string, unknown>,
    bound = collectionScope.bind({ connId: conn.id, db: activeDb }),
  ) {
    setCmdRunning(true);
    onError("");
    try {
      const res = await ultimateParityIpc.mongoRunCommand(
        bound.payload.connId,
        parsed,
        bound.payload.db || undefined,
      );
      if (!collectionScope.isBoundValid(bound)) return;
      setCmdOutput(JSON.stringify(res.output, null, 2));
    } catch (e) {
      if (collectionScope.isBoundValid(bound)) onError(String(e));
    } finally {
      if (collectionScope.isBoundValid(bound)) setCmdRunning(false);
    }
  }

  async function handleRunCommand() {
    onError("");
    const bound = collectionScope.bind({ connId: conn.id, db: activeDb });
    try {
      const parsed = JSON.parse(cmdText) as Record<string, unknown>;
      if (readOnly && !isReadOnlyMongoCommand(parsed)) {
        const msg = t("db.mongoReadOnlyBlocked");
        onError(msg);
        pushToast("error", msg);
        return;
      }
      if (isDestructiveMongoCommand(parsed)) {
        const envPrefix = conn.envTag === "prod" ? "[PROD] " : "";
        setPendingConfirm({
          title: `${envPrefix}${conn.name}`,
          message: cmdText.trim(),
          confirmLabel: t("db.run"),
          onConfirm: () => {
            setPendingConfirm(null);
            if (!collectionScope.isBoundValid(bound)) return;
            void executeMongoCommand(parsed, bound);
          },
        });
        return;
      }
      await executeMongoCommand(parsed, bound);
    } catch (e) {
      onError(String(e));
    }
  }

  function exportJson() {
    if (!result || result.documents.length === 0) return;
    const text = JSON.stringify(result.documents, null, 2);
    const blob = new Blob([text], { type: "application/json;charset=utf-8;" });
    const url = URL.createObjectURL(blob);
    const a = document.createElement("a");
    a.href = url;
    a.download = `${activeCollection || "mongo-docs"}.json`;
    a.click();
    URL.revokeObjectURL(url);
  }

  function handleAskAi() {
    const sample = result?.documents.slice(0, 3) ?? [];
    const dbName = activeDb || conn.databaseName || "admin";
    const prompt =
      locale === "en"
        ? `Analyze MongoDB collection "${activeCollection || "unspecified"}" on ${conn.name} (database: ${dbName}).\nFilter: \`${filterText}\`\nSort: \`${sortText}\`\n${sample.length > 0 ? `Sample documents:\n\`\`\`json\n${JSON.stringify(sample, null, 2).slice(0, 2000)}\n\`\`\`` : ""}\nReview index coverage, slow query risks, and schema modeling, then suggest safe read-only checks and index improvements.`
        : `请分析 MongoDB 集合（连接：${conn.name}，库：${dbName}，集合：${activeCollection || "未指定"}）。\n当前过滤条件：\`${filterText}\`\n排序：\`${sortText}\`\n${sample.length > 0 ? `抽样文档：\n\`\`\`json\n${JSON.stringify(sample, null, 2).slice(0, 2000)}\n\`\`\`` : ""}\n请检查索引覆盖、慢查询风险与数据建模合理性，先给出只读排查结论，再提供索引与查询优化建议。`;
    askAi({ prompt, autoSend: false });
  }

  return (
    <div className="flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden">
      {/* Studio Sub-tabs */}
      <div className="flex shrink-0 items-center justify-between gap-2 border-b border-edge bg-sidebar px-3 py-1.5">
        <div className="flex min-w-0 flex-1 items-center gap-1 overflow-hidden">
          <button
            type="button"
            onClick={() => setMode("docs")}
            className={`inline-flex min-w-0 items-center gap-1.5 rounded-md px-2.5 py-1 text-[11px] font-medium transition-colors ${
              mode === "docs"
                ? "bg-panel text-neutral-100 ring-1 ring-edge"
                : "text-weak hover:bg-raised/60 hover:text-neutral-200"
            }`}
          >
            <Braces size={12} className="shrink-0" />
            <span className="shrink-0">{t("db.mongoDocs")}</span>
            {activeCollection && (
              <span
                className="max-w-[220px] truncate font-mono text-[10px] text-weak"
                title={activeCollection}
              >
                · {activeCollection}
              </span>
            )}
          </button>
          <button
            type="button"
            onClick={() => setMode("schema")}
            className={`inline-flex shrink-0 items-center gap-1.5 rounded-md px-2.5 py-1 text-[11px] font-medium transition-colors ${
              mode === "schema"
                ? "bg-panel text-neutral-100 ring-1 ring-edge"
                : "text-weak hover:bg-raised/60 hover:text-neutral-200"
            }`}
          >
            <Table2 size={12} className="shrink-0" />
            {t("db.mongoSchema")}
          </button>
          <button
            type="button"
            onClick={() => setMode("command")}
            className={`inline-flex shrink-0 items-center gap-1.5 rounded-md px-2.5 py-1 text-[11px] font-medium transition-colors ${
              mode === "command"
                ? "bg-panel text-neutral-100 ring-1 ring-edge"
                : "text-weak hover:bg-raised/60 hover:text-neutral-200"
            }`}
          >
            <Terminal size={12} className="shrink-0" />
            {t("db.mongoCommand")}
          </button>
        </div>

        <div className="flex shrink-0 items-center gap-1.5">
          {readOnly && (
            <span className="inline-flex items-center gap-1 rounded border border-warn/35 bg-warn/10 px-1.5 py-0.5 font-mono text-[10px] text-warn">
              <Lock size={10} />
              RO
            </span>
          )}
          <button type="button" onClick={handleAskAi} className="toolbar-button text-[11px]">
            <Sparkles size={11} />
            {t("db.mongoAskAi")}
          </button>
        </div>
      </div>

      {mode === "command" ? (
        <div className="flex min-h-0 flex-1 flex-col">
          <div className="flex shrink-0 flex-col border-b border-edge bg-panel p-3">
            {supportsRichCodeEditor() ? (
              <div className="h-36 w-full overflow-hidden rounded-md border border-edge bg-bg">
                <CodeEditor
                  value={cmdText}
                  onChange={setCmdText}
                  language="json"
                  ariaLabel={t("db.mongoCommand")}
                  onSubmitModEnter={() => void handleRunCommand()}
                />
              </div>
            ) : (
              <textarea
                aria-label={t("db.mongoCommand")}
                value={cmdText}
                onChange={(e) => setCmdText(e.target.value)}
                rows={6}
                spellCheck={false}
                className="w-full rounded-md border border-edge bg-bg p-2.5 font-mono text-xs text-neutral-100"
              />
            )}
            <div className="mt-2 flex items-center justify-between gap-2">
              <div className="flex items-center gap-1.5">
                <button
                  type="button"
                  disabled={cmdRunning}
                  onClick={() => void handleRunCommand()}
                  className="inline-flex items-center gap-1.5 rounded-md border border-edge bg-raised px-3 py-1 text-xs font-medium text-neutral-100 hover:bg-neutral-700/60 disabled:opacity-50"
                >
                  <Play size={11} />
                  {cmdRunning ? t("db.running") : t("db.mongoRunCommand")}
                </button>
                <button
                  type="button"
                  onClick={() => setCmdText('{\n  "dbStats": 1\n}')}
                  className="toolbar-button text-[11px]"
                >
                  dbStats
                </button>
                {activeCollection && (
                  <button
                    type="button"
                    onClick={() => setCmdText(JSON.stringify({ listIndexes: activeCollection }, null, 2))}
                    className="toolbar-button text-[11px]"
                  >
                    listIndexes
                  </button>
                )}
              </div>
              <span className="font-mono text-[10px] text-weak">⌘ / Ctrl + Enter</span>
            </div>
          </div>
          <div className="min-h-0 flex-1 overflow-auto p-3">
            {cmdOutput ? (
              <pre className="rounded-md border border-edge bg-panel p-3 font-mono text-[11px] leading-relaxed text-neutral-200">
                {cmdOutput}
              </pre>
            ) : (
              <div className="flex h-full items-center justify-center text-xs text-weak">
                {t("db.queryEmptyHint")}
              </div>
            )}
          </div>
        </div>
      ) : mode === "schema" ? (
        <div className="min-h-0 flex-1 overflow-auto p-3">
          {schemaCols.length > 0 ? (
            <table className="w-full border-collapse text-left font-mono text-[11px]">
              <thead className="sticky top-0 bg-panel text-weak">
                <tr className="border-b border-edge">
                  <th className="px-3 py-2 font-medium">{t("db.ddlColumnName")}</th>
                  <th className="px-3 py-2 font-medium">{t("db.ddlColumnType")}</th>
                  <th className="px-3 py-2 font-medium">{t("db.ddlNullable")}</th>
                  <th className="px-3 py-2 font-medium">Coverage</th>
                </tr>
              </thead>
              <tbody className="divide-y divide-edge/50">
                {schemaCols.map((col) => (
                  <tr key={col.name} className="hover:bg-panel/60">
                    <td className="px-3 py-1.5 text-neutral-100">
                      {col.name}
                      {col.primaryKey && (
                        <span className="ml-1.5 rounded border border-edge bg-raised px-1 text-[9px] text-neutral-300">
                          PK
                        </span>
                      )}
                    </td>
                    <td className="px-3 py-1.5 text-neutral-300">{col.dataType}</td>
                    <td className="px-3 py-1.5 text-weak">{col.nullable ? "YES" : "NO"}</td>
                    <td className="px-3 py-1.5 text-weak">{col.extra}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          ) : (
            <div className="flex h-full items-center justify-center text-xs text-weak">
              {loading ? t("db.running") : t("db.selectTableHint")}
            </div>
          )}
        </div>
      ) : (
        <>
          {/* Filter / Sort Toolbar */}
          <div className="flex shrink-0 flex-wrap items-center gap-2 border-b border-edge bg-panel px-3 py-2">
            <input
              aria-label={t("db.mongoFilter")}
              value={filterText}
              onChange={(e) => setFilterText(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "Enter") {
                  setSkip(0);
                  void loadDocs(0);
                }
              }}
              placeholder='{"status": "settled"}'
              className="min-w-[180px] flex-1 rounded-md border border-edge bg-bg px-2.5 py-1 font-mono text-[11px] text-neutral-100 outline-none focus:border-neutral-500"
            />
            <input
              aria-label={t("db.mongoSort")}
              value={sortText}
              onChange={(e) => setSortText(e.target.value)}
              placeholder='{"_id": -1}'
              className="w-36 rounded-md border border-edge bg-bg px-2.5 py-1 font-mono text-[11px] text-neutral-100 outline-none focus:border-neutral-500"
            />
            <button
              type="button"
              disabled={loading}
              onClick={() => {
                setSkip(0);
                void loadDocs(0);
              }}
              className="toolbar-button text-[11px]"
            >
              <RefreshCw size={11} className={loading ? "animate-spin" : ""} />
              {t("common.refresh")}
            </button>
            {activeCollection && (
              <button
                type="button"
                disabled={readOnly}
                onClick={() => setInsertOpen(true)}
                className="toolbar-button text-[11px] disabled:opacity-40"
              >
                <Plus size={11} />
                {t("db.mongoInsertDoc")}
              </button>
            )}
            <button
              type="button"
              disabled={!result || !Array.isArray(result.documents) || result.documents.length === 0}
              onClick={exportJson}
              className="toolbar-button text-[11px] disabled:opacity-40"
            >
              <Download size={11} />
              JSON
            </button>
            {result && Array.isArray(result.documents) && (
              <span className="font-mono text-[11px] tabular-nums text-weak">
                {result.documents.length} / {result.totalCount} · {result.elapsedMs}ms
              </span>
            )}
            <div className="flex items-center gap-1">
              <button
                type="button"
                disabled={skip === 0 || loading}
                onClick={() => setSkip((s) => Math.max(0, s - limit))}
                className="toolbar-button text-[11px] disabled:opacity-40"
              >
                ←
              </button>
              <button
                type="button"
                disabled={!result || skip + limit >= result.totalCount || loading}
                onClick={() => setSkip((s) => s + limit)}
                className="toolbar-button text-[11px] disabled:opacity-40"
              >
                →
              </button>
            </div>
          </div>

          {/* Document Cards */}
          <div className="min-h-0 flex-1 space-y-2 overflow-auto p-3">
            {result && result.documents.length > 0 ? (
              result.documents.map((doc, idx) => {
                const pretty = JSON.stringify(doc, null, 2);
                return (
                  <div key={idx} className="rounded-lg border border-edge bg-panel p-2.5">
                    <div className="mb-1.5 flex items-center justify-between text-[10px] text-weak">
                      <span className="font-mono text-neutral-400">#{skip + idx + 1}</span>
                      <div className="flex items-center gap-1">
                        <button
                          type="button"
                          onClick={() => {
                            void navigator.clipboard?.writeText(pretty);
                            pushToast("success", t("db.copiedCell"));
                          }}
                          className="inline-flex items-center gap-1 rounded px-1.5 py-0.5 text-weak hover:bg-raised hover:text-neutral-200"
                        >
                          <Copy size={10} />
                        </button>
                        {doc._id !== undefined && !readOnly && (
                          <button
                            type="button"
                            onClick={() => void handleDelete(doc)}
                            className="inline-flex items-center gap-1 rounded px-1.5 py-0.5 text-weak hover:bg-raised hover:text-danger"
                          >
                            <Trash2 size={10} />
                            {t("db.mongoDeleteDoc")}
                          </button>
                        )}
                      </div>
                    </div>
                    <pre className="max-h-60 overflow-auto rounded border border-edge/60 bg-bg p-2.5 font-mono text-[11px] leading-relaxed text-neutral-200">
                      {pretty}
                    </pre>
                  </div>
                );
              })
            ) : (
              <div className="flex h-full items-center justify-center text-xs text-weak">
                {loading ? t("db.running") : activeCollection ? t("db.noRows") : t("db.selectTableHint")}
              </div>
            )}
          </div>
        </>
      )}

      {insertOpen && (
        <MongoInsertModal
          activeCollection={activeCollection}
          insertDraft={insertDraft}
          onChangeDraft={setInsertDraft}
          onSave={() => void handleInsert()}
          onClose={() => setInsertOpen(false)}
        />
      )}

      {pendingConfirm && (
        <ConfirmDialog
          title={pendingConfirm.title}
          message={pendingConfirm.message}
          confirmLabel={pendingConfirm.confirmLabel}
          danger
          onConfirm={pendingConfirm.onConfirm}
          onCancel={() => setPendingConfirm(null)}
        />
      )}
    </div>
  );
}
