import { ExportMenu } from "./ExportMenu";
import { useState } from "react";
import {
  Bookmark,
  BookmarkPlus,
  Clock,
  Copy,
  Lock,
  Play,
  Sparkles,
  Terminal,
  Trash2,
  Zap,
} from "lucide-react";
import { askAi } from "../../lib/agent/askAi";
import { useI18n } from "../../lib/i18n";
import { formatShortcutDisplay } from "../../lib/shortcuts";
import { useVirtualRows } from "../../lib/virtualRows";
import type { DbConnectionRecord, SqlQueryResult } from "../../lib/ultimateParityIpc";
import { useToastStore } from "../../stores/toast";
import { CodeEditor, supportsRichCodeEditor } from "../editor/CodeEditor";
import {
  deleteSqlSnippet,
  loadSavedSnippets,
  saveSqlSnippet,
  type QueryHistoryEntry,
  type SavedSqlSnippet,
} from "./dbMeta";

export interface SqlQueryTabState {
  id: string;
  title: string;
  sql: string;
  result: SqlQueryResult | null;
}

interface Props {
  conn: DbConnectionRecord;
  activeDb: string;
  activeTable: string;
  readOnly: boolean;
  sqlSchema: Record<string, string[]>;
  tabState: SqlQueryTabState;
  running: boolean;
  disabled?: boolean;
  history: QueryHistoryEntry[];
  onChangeSql: (sql: string) => void;
  onRun: (sqlOverride?: string) => void;
  onExplain: () => void;
  onExport: (fmt: "csv" | "json" | "sql", cols: string[], rows: (string | null)[][]) => void;
  hydratedTables?: number;
}

export function SqlQueryWorkspace({
  conn,
  activeDb,
  activeTable,
  readOnly,
  sqlSchema,
  tabState,
  running,
  disabled = false,
  history,
  onChangeSql,
  onRun,
  onExplain,
  onExport,
  hydratedTables = 0,
}: Props) {
  const { t, locale } = useI18n();
  const pushToast = useToastStore((s) => s.push);
  const [drawer, setDrawer] = useState<"none" | "history" | "snippets">("none");
  const [snippets, setSnippets] = useState<SavedSqlSnippet[]>(() => loadSavedSnippets());

  const queryVirtual = useVirtualRows(tabState.result?.rows.length ?? 0, 27);
  const sqlDialect =
    conn.dbType === "mysql" || conn.dbType === "clickhouse"
      ? "mysql"
      : conn.dbType === "sqlite"
        ? "sqlite"
        : "postgres";

  function handleSaveSnippet() {
    const clean = tabState.sql.trim();
    if (!clean) return;
    const firstLine = clean.split("\n")[0].slice(0, 42);
    const next = saveSqlSnippet({
      id: `snip-${Date.now()}`,
      name: firstLine,
      sql: clean,
      dbType: conn.dbType,
    });
    setSnippets(next);
    pushToast("success", t("db.snippetSaved"));
  }

  function handleAskAi() {
    const sql = tabState.sql.trim();
    const schemaSummary = Object.keys(sqlSchema).slice(0, 30).join(", ");
    const dbName = activeDb || conn.databaseName || "default";
    const prompt =
      locale === "en"
        ? `Analyze and optimize this ${conn.dbType.toUpperCase()} query on ${conn.name} (database: ${dbName}).\nAvailable tables: ${schemaSummary || "unknown"}\n\n\`\`\`sql\n${sql || "SELECT 1;"}\n\`\`\`\n\nPlease inspect referenced table schemas and indexes, run a read-only EXPLAIN plan to check for full table scans or lock waits, and recommend safer SQL and index improvements.`
        : `请分析并优化以下 ${conn.dbType.toUpperCase()} SQL 查询（连接：${conn.name}，库：${dbName}）。\n可用表：${schemaSummary || "未知"}\n\n\`\`\`sql\n${sql || "SELECT 1;"}\n\`\`\`\n\n请先检查相关表结构与索引，通过只读 EXPLAIN 评估执行计划与全表扫描/锁等待风险，最后给出优化后的 SQL 与索引建议。`;
    askAi({ prompt, autoSend: false });
  }

  function copyCell(val: string | null) {
    if (val === null) return;
    void navigator.clipboard?.writeText(val).then(
      () => pushToast("success", t("db.copiedCell")),
      () => {},
    );
  }

  const connHistory = history.filter((h) => h.connId === conn.id);

  return (
    <div className="flex min-h-0 min-w-0 flex-1 overflow-hidden">
      <div className="flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden">
        {/* Editor Pane */}
        <div className="flex shrink-0 flex-col border-b border-edge bg-panel p-3">
          {supportsRichCodeEditor() ? (
            <div className="h-40 w-full overflow-hidden rounded-md border border-edge bg-bg">
              <CodeEditor
                value={tabState.sql}
                onChange={onChangeSql}
                language="sql"
                sqlDialect={sqlDialect}
                sqlSchema={sqlSchema}
                defaultTable={activeTable || undefined}
                ariaLabel={t("db.tabQuery")}
                placeholder={t("db.queryPlaceholder")}
                onSubmitModEnter={() => onRun()}
                className="h-full w-full"
              />
            </div>
          ) : (
            <textarea
              aria-label={t("db.tabQuery")}
              value={tabState.sql}
              onChange={(e) => onChangeSql(e.target.value)}
              onKeyDown={(e) => {
                if ((e.metaKey || e.ctrlKey) && e.key === "Enter") {
                  e.preventDefault();
                  onRun();
                }
              }}
              placeholder={t("db.queryPlaceholder")}
              rows={5}
              spellCheck={false}
              className="w-full resize-y rounded-md border border-edge bg-bg p-2.5 font-mono text-xs text-neutral-100 focus:border-neutral-500 focus:outline-none"
            />
          )}

          {/* Action Bar */}
          <div className="mt-2 flex flex-wrap items-center gap-1.5">
            <button
              type="button"
              disabled={running || disabled}
              onClick={() => onRun()}
              title={`${t("db.runQuery")} (${formatShortcutDisplay("Mod+↵")})`}
              className="flex items-center gap-1.5 rounded-md border border-edge bg-raised px-3 py-1 text-xs font-medium text-neutral-100 hover:bg-neutral-700/60 disabled:opacity-50"
            >
              <Play size={12} aria-hidden="true" />
              <span>{running ? t("db.running") : t("db.runQuery")}</span>
              {!running && (
                <kbd className="rounded border border-edge bg-bg px-1 py-0.5 font-mono text-[10px] text-weak">
                  {formatShortcutDisplay("Mod+↵")}
                </kbd>
              )}
            </button>
            <button
              type="button"
              disabled={running || disabled || !tabState.sql.trim()}
              onClick={onExplain}
              className="toolbar-button text-[11px] disabled:opacity-40"
              title={t("db.explainPlan")}
            >
              <Zap size={11} aria-hidden="true" />
              {t("db.explainPlan")}
            </button>
            <button
              type="button"
              onClick={handleAskAi}
              className="toolbar-button text-[11px]"
              title={t("db.askAiSql")}
            >
              <Sparkles size={11} aria-hidden="true" />
              {t("db.askAiSql")}
            </button>
            <button
              type="button"
              disabled={!tabState.sql.trim()}
              onClick={handleSaveSnippet}
              className="toolbar-button text-[11px] disabled:opacity-40"
              title={t("db.saveSnippet")}
            >
              <BookmarkPlus size={11} aria-hidden="true" />
              {t("db.saveSnippet")}
            </button>

            {readOnly && (
              <span className="inline-flex items-center gap-1 rounded border border-warn/35 bg-warn/10 px-1.5 py-0.5 text-[10px] font-medium text-warn">
                <Lock size={10} aria-hidden="true" />
                {t("db.readOnlyActive")}
              </span>
            )}
            {hydratedTables > 0 && (
              <span className="hidden rounded border border-edge bg-bg px-1.5 py-0.5 font-mono text-[10px] text-weak lg:inline-flex">
                {t("db.schemaHydrated", { count: hydratedTables })}
              </span>
            )}

            <div className="ml-auto flex items-center gap-1">
              {tabState.result && (
                <span className="mr-1.5 font-mono text-[11px] text-weak tabular-nums">
                  {t("db.queryResult", {
                    msg: tabState.result.message,
                    ms: tabState.result.elapsedMs,
                  })}
                </span>
              )}
              {tabState.result && tabState.result.columns.length > 0 && (
                <ExportMenu
                  onExport={(format) => onExport(format, tabState.result!.columns, tabState.result!.rows)}
                />
              )}
              <button
                type="button"
                aria-pressed={drawer === "history"}
                onClick={() => setDrawer((d) => (d === "history" ? "none" : "history"))}
                className={`toolbar-button text-[11px] ${drawer === "history" ? "bg-raised text-neutral-100" : ""}`}
              >
                <Clock size={11} aria-hidden="true" />
                {t("db.history")}
              </button>
              <button
                type="button"
                aria-pressed={drawer === "snippets"}
                onClick={() => setDrawer((d) => (d === "snippets" ? "none" : "snippets"))}
                className={`toolbar-button text-[11px] ${drawer === "snippets" ? "bg-raised text-neutral-100" : ""}`}
              >
                <Bookmark size={11} aria-hidden="true" />
                {t("db.snippets")}
              </button>
            </div>
          </div>
        </div>

        {/* Result Grid */}
        <div
          ref={queryVirtual.containerRef}
          onScroll={queryVirtual.onScroll}
          className="db-grid-scroll min-h-0 min-w-0 flex-1 overflow-auto"
        >
          {tabState.result && tabState.result.columns.length > 0 ? (
            <table className="w-max min-w-full border-separate border-spacing-0 text-left font-mono text-[11px]">
              <thead className="sticky top-0 z-10 bg-sidebar text-weak">
                <tr>
                  <th className="sticky left-0 z-20 w-10 whitespace-nowrap border-b border-r border-edge bg-sidebar px-2 py-1.5 text-right font-normal text-neutral-500">
                    #
                  </th>
                  {tabState.result.columns.map((c) => (
                    <th
                      key={c}
                      className="whitespace-nowrap border-b border-r border-edge bg-sidebar px-2.5 py-1.5 font-medium"
                    >
                      {c}
                    </th>
                  ))}
                </tr>
              </thead>
              <tbody>
                {queryVirtual.topSpacerPx > 0 && (
                  <tr aria-hidden="true">
                    <td
                      colSpan={tabState.result.columns.length + 1}
                      style={{ height: queryVirtual.topSpacerPx, padding: 0 }}
                    />
                  </tr>
                )}
                {tabState.result.rows
                  .slice(queryVirtual.startIndex, queryVirtual.endIndex)
                  .map((row, idx) => {
                    const rIdx = queryVirtual.startIndex + idx;
                    return (
                      <tr key={rIdx} className="group hover:bg-panel/70">
                        <td className="sticky left-0 z-[1] border-b border-r border-edge/60 bg-bg px-2 py-1 text-right text-[10px] text-neutral-500 tabular-nums group-hover:bg-panel">
                          {rIdx + 1}
                        </td>
                        {row.map((val, cIdx) => (
                          <td
                            key={cIdx}
                            onDoubleClick={() => copyCell(val)}
                            title={val ?? "NULL"}
                            className="group max-w-xs truncate border-b border-r border-edge/50 px-2.5 py-1"
                          >
                            {val === null ? <span className="italic text-neutral-500">NULL</span> : val}
                          </td>
                        ))}
                      </tr>
                    );
                  })}
                {queryVirtual.bottomSpacerPx > 0 && (
                  <tr aria-hidden="true">
                    <td
                      colSpan={tabState.result.columns.length + 1}
                      style={{ height: queryVirtual.bottomSpacerPx, padding: 0 }}
                    />
                  </tr>
                )}
              </tbody>
            </table>
          ) : (
            <div className="flex h-full items-center justify-center text-xs text-weak">
              <Terminal size={14} className="mr-1.5" aria-hidden="true" />
              {tabState.result ? tabState.result.message : t("db.notExecuted")}
            </div>
          )}
        </div>
      </div>

      {/* Right Collapsible History / Snippets Drawer */}
      {drawer !== "none" && (
        <aside className="flex w-72 shrink-0 flex-col border-l border-edge bg-sidebar">
          <div className="flex h-9 items-center justify-between border-b border-edge px-3 text-[11px] font-medium text-neutral-200">
            <span>{drawer === "history" ? t("db.history") : t("db.snippets")}</span>
            <span className="font-mono text-[10px] text-weak">
              {drawer === "history" ? connHistory.length : snippets.length}
            </span>
          </div>
          <div className="min-h-0 flex-1 overflow-y-auto p-2 space-y-1.5">
            {drawer === "history" ? (
              connHistory.length === 0 ? (
                <p className="py-6 text-center text-[11px] text-weak">{t("db.noHistory")}</p>
              ) : (
                connHistory.map((item) => (
                  <button
                    key={item.id}
                    type="button"
                    onClick={() => onChangeSql(item.sql)}
                    className="block w-full rounded-md border border-edge/80 bg-panel p-2 text-left transition-colors hover:border-neutral-600 hover:bg-raised"
                  >
                    <pre className="line-clamp-3 whitespace-pre-wrap break-all font-mono text-[10px] text-neutral-200">
                      {item.sql}
                    </pre>
                    <div className="mt-1.5 flex items-center justify-between font-mono text-[10px] text-weak">
                      <span className={item.error ? "text-danger" : "text-ok"}>
                        {item.error ? "ERR" : `${item.rowCount} rows · ${item.elapsedMs}ms`}
                      </span>
                      <span>{new Date(item.ts).toLocaleTimeString()}</span>
                    </div>
                  </button>
                ))
              )
            ) : snippets.length === 0 ? (
              <p className="py-6 text-center text-[11px] text-weak">{t("db.noSnippets")}</p>
            ) : (
              snippets.map((snip) => (
                <div
                  key={snip.id}
                  className="rounded-md border border-edge/80 bg-panel p-2 transition-colors hover:border-neutral-600"
                >
                  <div className="flex items-center justify-between gap-1">
                    <button
                      type="button"
                      onClick={() => onChangeSql(snip.sql)}
                      className="min-w-0 flex-1 truncate text-left font-mono text-[11px] font-medium text-neutral-200 hover:text-white"
                    >
                      {snip.name}
                    </button>
                    <button
                      type="button"
                      onClick={() => {
                        void navigator.clipboard?.writeText(snip.sql);
                        pushToast("success", t("db.copiedCell"));
                      }}
                      className="rounded p-0.5 text-weak hover:bg-raised hover:text-neutral-200"
                      aria-label={t("db.copiedCell")}
                    >
                      <Copy size={11} />
                    </button>
                    <button
                      type="button"
                      onClick={() => setSnippets(deleteSqlSnippet(snip.id))}
                      className="rounded p-0.5 text-weak hover:bg-raised hover:text-danger"
                      aria-label={t("db.deleteRow")}
                    >
                      <Trash2 size={11} />
                    </button>
                  </div>
                  <pre className="mt-1 line-clamp-2 whitespace-pre-wrap break-all font-mono text-[10px] text-weak">
                    {snip.sql}
                  </pre>
                </div>
              ))
            )}
          </div>
        </aside>
      )}
    </div>
  );
}
