import { Bot, Loader2, Play } from "lucide-react";
import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { errMsg } from "../../../lib/error";
import { useI18n } from "../../../lib/i18n";
import type { ipc } from "../../../lib/ipc";
import type { RemoteAssistNodeInfo } from "../../../lib/types";
import { Select } from "../../Select";
import { parseDbResult, type ParsedDbResult, type ParsedDbTable } from "../remoteAssistParsers";

function DbTableView({ table }: { table: ParsedDbTable }) {
  return (
    <div className="overflow-auto rounded-md border border-edge bg-bg">
      <table className="w-full border-collapse text-left font-mono text-[11px]">
        <thead className="sticky top-0 bg-sidebar text-weak">
          <tr className="border-b border-edge">
            {table.columns.map((col, idx) => (
              <th key={`${col}-${idx}`} className="whitespace-nowrap px-2.5 py-1.5 font-medium">
                {col}
              </th>
            ))}
          </tr>
        </thead>
        <tbody className="divide-y divide-edge text-neutral-200">
          {table.rows.map((row, rIdx) => (
            <tr key={rIdx} className="hover:bg-raised/50">
              {row.map((cell, cIdx) => (
                <td
                  key={cIdx}
                  className="max-w-[340px] truncate whitespace-nowrap px-2.5 py-1.5"
                  title={cell}
                >
                  {cell}
                </td>
              ))}
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}

function dbActionsForEngine(engine: string): Array<{ action: string; labelKey: string }> {
  const norm = engine.toLowerCase();
  if (norm === "redis") {
    return [
      { action: "overview", labelKey: "assistWb.db.action.redisOverview" },
      { action: "slowlog", labelKey: "assistWb.db.action.slowlog" },
      { action: "clients", labelKey: "assistWb.db.action.clients" },
      { action: "latency", labelKey: "assistWb.db.action.latency" },
      { action: "keyspace", labelKey: "assistWb.db.action.keyspace" },
    ];
  }
  if (norm === "postgres" || norm === "postgresql") {
    return [
      { action: "overview", labelKey: "assistWb.db.action.overview" },
      { action: "activity", labelKey: "assistWb.db.action.activity" },
      { action: "locks", labelKey: "assistWb.db.action.locks" },
      { action: "databases", labelKey: "assistWb.db.action.databases" },
      { action: "tables", labelKey: "assistWb.db.action.tables" },
      { action: "indexes", labelKey: "assistWb.db.action.indexes" },
    ];
  }
  return [
    { action: "overview", labelKey: "assistWb.db.action.overview" },
    { action: "processlist", labelKey: "assistWb.db.action.processlist" },
    { action: "locks", labelKey: "assistWb.db.action.locks" },
    { action: "databases", labelKey: "assistWb.db.action.databases" },
    { action: "tables", labelKey: "assistWb.db.action.tables" },
    { action: "innodb_status", labelKey: "assistWb.db.action.innodb_status" },
    { action: "slow_vars", labelKey: "assistWb.db.action.slow_vars" },
  ];
}

export function AssistDatabasePanel({
  active,
  callNode,
  userApproved,
  onAskAi,
  dbNode,
}: {
  active: boolean;
  callNode: typeof ipc.remoteAssistCallNode;
  userApproved: boolean;
  onAskAi: (prompt: string) => void;
  dbNode: RemoteAssistNodeInfo | null;
}) {
  const { t } = useI18n();
  // DB state
  const [dbAlias, setDbAlias] = useState("");
  const [dbFilterSchema, setDbFilterSchema] = useState("");
  const [dbSql, setDbSql] = useState("");
  const [dbLoading, setDbLoading] = useState(false);
  const [dbError, setDbError] = useState<string | null>(null);
  const [dbResult, setDbResult] = useState<ParsedDbResult | null>(null);
  const [dbResultDurationMs, setDbResultDurationMs] = useState<number>(0);
  const [dbLastQueryLabel, setDbLastQueryLabel] = useState("");
  const [dbShowRaw, setDbShowRaw] = useState(false);

  // Sync selected DB alias when dbNode changes
  useEffect(() => {
    if (!dbNode || dbNode.dbAliases.length === 0) {
      setDbAlias("");
      return;
    }
    if (!dbNode.dbAliases.some((d) => d.alias === dbAlias)) {
      setDbAlias(dbNode.dbAliases[0].alias);
    }
  }, [dbNode, dbAlias]);

  const selectedDbMeta = useMemo(
    () => dbNode?.dbAliases.find((d) => d.alias === dbAlias) ?? dbNode?.dbAliases[0] ?? null,
    [dbNode, dbAlias],
  );

  const dbRequest = useRef(0);
  useLayoutEffect(() => {
    setDbSql("");
    setDbFilterSchema("");
    setDbResult(null);
    setDbResultDurationMs(0);
    setDbLastQueryLabel("");
    setDbError(null);
    setDbShowRaw(false);
    setDbLoading(false);
    return () => {
      dbRequest.current++;
    };
  }, [selectedDbMeta?.alias, selectedDbMeta?.engine]);

  const runDbRequest = async (tool: string, args: Record<string, unknown>, label: string) => {
    if (!dbNode) return;
    const request = ++dbRequest.current;
    setDbLoading(true);
    setDbError(null);
    setDbResult(null);
    setDbShowRaw(false);
    setDbLastQueryLabel(label);
    try {
      const res = await callNode(dbNode.peerId, tool, args, userApproved);
      if (request !== dbRequest.current) return;
      setDbResultDurationMs(res.durationMs ?? 0);
      if (!res.ok || res.isError) setDbError(res.content || `${tool} failed`);
      else setDbResult(parseDbResult(res.content));
    } catch (error) {
      if (request === dbRequest.current) setDbError(errMsg(error));
    } finally {
      if (request === dbRequest.current) setDbLoading(false);
    }
  };

  const runDbInspect = async (action: string, sql?: string) => {
    if (!selectedDbMeta) return;
    await runDbRequest(
      "probe_db_inspect",
      {
        alias: selectedDbMeta.alias,
        action,
        ...(dbFilterSchema.trim() ? { database: dbFilterSchema.trim() } : {}),
        ...(sql ? { sql } : {}),
      },
      sql ? `EXPLAIN ${sql}` : action,
    );
  };

  const runDbSqlQuery = async () => {
    if (!selectedDbMeta || !dbSql.trim()) return;
    await runDbRequest(
      "probe_sql_readonly",
      {
        alias: selectedDbMeta.alias,
        query: dbSql.trim(),
      },
      dbSql.trim(),
    );
  };

  const dbAliasOptions = useMemo(
    () =>
      (dbNode?.dbAliases ?? []).map((item) => ({
        value: item.alias,
        label: `${item.alias} (${item.engine})`,
      })),
    [dbNode],
  );

  if (!active) return null;
  return (
    <div className="flex min-h-0 flex-1 flex-col overflow-hidden">
      {!dbNode || !selectedDbMeta ? (
        <div className="flex flex-1 items-center justify-center p-6">
          <p className="max-w-md rounded-lg border border-edge bg-panel px-4 py-5 text-center text-xs leading-5 text-weak">
            {t("assistWb.db.empty")}
          </p>
        </div>
      ) : (
        <div className="min-h-0 flex-1 space-y-3 overflow-y-auto p-4">
          {/* Alias & Quick DBA Actions */}
          <div className="space-y-2.5 rounded-lg border border-edge bg-panel p-3.5">
            <div className="flex flex-wrap items-center gap-2">
              <span className="rounded border border-edge bg-bg px-2 py-0.5 font-mono text-[11px] text-neutral-300">
                {t("assistWb.targetNodeBadge", { label: dbNode.label })}
              </span>
              <div className="w-56">
                <Select
                  aria-label={t("assistWb.db.aliasAria")}
                  value={selectedDbMeta.alias}
                  options={dbAliasOptions}
                  onValueChange={(val) => setDbAlias(val)}
                  className="h-7 text-[11px]"
                />
              </div>
              {selectedDbMeta.engine.toLowerCase() !== "redis" && (
                <input
                  type="text"
                  value={dbFilterSchema}
                  onChange={(e) => setDbFilterSchema(e.target.value)}
                  placeholder={t("assistWb.db.databaseFilterPlaceholder")}
                  className="h-7 w-44 rounded-md border border-edge bg-bg px-2 font-mono text-[11px] text-neutral-100 placeholder:text-neutral-600 focus:border-neutral-400 focus:outline-none"
                />
              )}
            </div>

            {/* Quick DBA Action Pills */}
            <div className="flex flex-wrap items-center gap-1.5">
              {dbActionsForEngine(selectedDbMeta.engine).map(({ action, labelKey }) => (
                <button
                  key={action}
                  type="button"
                  disabled={dbLoading}
                  onClick={() => void runDbInspect(action)}
                  className="rounded-md border border-edge bg-bg px-2.5 py-1 text-[11px] text-neutral-200 transition-colors hover:border-neutral-500 hover:bg-raised disabled:opacity-40"
                >
                  {t(labelKey)}
                </button>
              ))}
            </div>
          </div>

          {/* Read-Only SQL / Command Box */}
          <div className="space-y-2 rounded-lg border border-edge bg-panel p-3.5">
            <span className="block text-[11px] font-medium text-neutral-200">
              {t("assistWb.db.queryLabel")}
            </span>
            <textarea
              rows={3}
              value={dbSql}
              onChange={(e) => setDbSql(e.target.value)}
              placeholder={
                selectedDbMeta.engine.toLowerCase() === "redis"
                  ? t("assistWb.db.redisPlaceholder")
                  : t("assistWb.db.sqlPlaceholder")
              }
              className="w-full rounded-md border border-edge bg-bg px-3 py-2 font-mono text-xs text-neutral-100 placeholder:text-neutral-600 focus:border-neutral-400 focus:outline-none"
            />
            <div className="flex flex-wrap items-center justify-between gap-2">
              <div className="flex flex-wrap items-center gap-2">
                <button
                  type="button"
                  disabled={dbLoading || !dbSql.trim()}
                  onClick={() => void runDbSqlQuery()}
                  className="inline-flex items-center gap-1.5 rounded-md bg-neutral-100 px-3 py-1.5 text-xs font-medium text-bg transition-colors hover:bg-white disabled:opacity-40"
                >
                  {dbLoading ? (
                    <Loader2 size={12} className="animate-spin" aria-hidden="true" />
                  ) : (
                    <Play size={12} aria-hidden="true" />
                  )}
                  <span>{t("assistWb.db.runQuery")}</span>
                </button>
                {selectedDbMeta.engine.toLowerCase() !== "redis" && (
                  <button
                    type="button"
                    disabled={dbLoading || !dbSql.trim()}
                    onClick={() => void runDbInspect("explain", dbSql.trim())}
                    className="inline-flex items-center gap-1.5 rounded-md border border-edge bg-bg px-3 py-1.5 text-xs text-neutral-200 transition-colors hover:bg-raised disabled:opacity-40"
                  >
                    <span>{t("assistWb.db.runExplain")}</span>
                  </button>
                )}
              </div>
              <button
                type="button"
                onClick={() =>
                  onAskAi(
                    t("assistWb.prompt.db", {
                      node: dbNode.label,
                      alias: selectedDbMeta.alias,
                      engine: selectedDbMeta.engine,
                      query: dbResult ? dbLastQueryLabel : dbSql.trim() || dbLastQueryLabel || "overview",
                      snippet: dbResult?.raw.slice(0, 4000) || "(no output yet)",
                    }),
                  )
                }
                className="inline-flex items-center gap-1.5 rounded-md border border-edge bg-bg px-2.5 py-1.5 text-xs text-neutral-200 transition-colors hover:bg-raised"
              >
                <Bot size={13} aria-hidden="true" />
                <span>{t("assistWb.db.askAi")}</span>
              </button>
            </div>
          </div>

          {dbError && (
            <p
              role="alert"
              className="rounded-md border border-danger/35 bg-danger/10 px-3 py-2 text-xs text-danger"
            >
              {dbError}
            </p>
          )}

          {/* Result Viewer */}
          {dbResult && (
            <div className="space-y-2 rounded-lg border border-edge bg-panel p-3.5">
              <div className="flex items-center justify-between gap-2">
                <span className="font-mono text-[11px] text-weak">
                  {dbResult.table
                    ? t("assistWb.db.rowsCount", {
                        count: dbResult.table.rows.length,
                        ms: dbResultDurationMs,
                      })
                    : t("assistWb.db.resultReady", { ms: dbResultDurationMs })}
                </span>
                {(dbResult.table || dbResult.sections.length > 0) && (
                  <button
                    type="button"
                    onClick={() => setDbShowRaw((v) => !v)}
                    className="rounded border border-edge bg-bg px-2 py-0.5 text-[10px] text-neutral-300 hover:bg-raised"
                  >
                    {dbShowRaw ? t("assistWb.tableView") : t("assistWb.rawOutput")}
                  </button>
                )}
              </div>

              {dbShowRaw ? (
                <pre className="max-h-96 overflow-auto whitespace-pre-wrap break-words rounded-md border border-edge bg-bg p-3 font-mono text-[11px] text-neutral-200 select-text">
                  {dbResult.raw}
                </pre>
              ) : dbResult.table ? (
                <div className="max-h-96 overflow-auto">
                  <DbTableView table={dbResult.table} />
                </div>
              ) : dbResult.sections.length > 0 ? (
                <div className="space-y-3">
                  {dbResult.sections.map((sec) => (
                    <div key={sec.title} className="space-y-1">
                      <span className="block font-mono text-[10px] uppercase tracking-wide text-weak">
                        {sec.title}
                      </span>
                      {sec.table ? (
                        <DbTableView table={sec.table} />
                      ) : (
                        <pre className="max-h-56 overflow-auto whitespace-pre-wrap break-words rounded-md border border-edge bg-bg p-2.5 font-mono text-[11px] text-neutral-200 select-text">
                          {sec.raw}
                        </pre>
                      )}
                    </div>
                  ))}
                </div>
              ) : (
                <pre className="max-h-96 overflow-auto whitespace-pre-wrap break-words rounded-md border border-edge bg-bg p-3 font-mono text-[11px] text-neutral-200 select-text">
                  {dbResult.raw || t("assistWb.noData")}
                </pre>
              )}
            </div>
          )}
        </div>
      )}
    </div>
  );
}
