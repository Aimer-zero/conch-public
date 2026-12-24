import { ExportMenu } from "./ExportMenu";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  CheckCircle2,
  Code2,
  Database,
  Lock,
  LockOpen,
  Pencil,
  Play,
  Plus,
  RefreshCw,
  Search,
  Shield,
  ShieldOff,
  Sparkles,
  Table2,
  Terminal,
  Trash2,
  X,
} from "lucide-react";
import { encodeCsv } from "../../lib/format";
import { useScopedAsync } from "../../lib/asyncScope";
import { useI18n } from "../../lib/i18n";
import { openAiOpsWorkbench } from "../../lib/opsEngineIpc";
import { ipc } from "../../lib/ipc";
import { useVirtualRows } from "../../lib/virtualRows";
import type { Host } from "../../lib/types";
import {
  ultimateParityIpc,
  type DbConnectionInput,
  type DbConnectionRecord,
  type SqlTableColumn,
  type SqlTablePage,
} from "../../lib/ultimateParityIpc";
import { useToastStore } from "../../stores/toast";
import { ConfirmDialog } from "../ConfirmDialog";
import { Select } from "../Select";
import { DatabaseConnectionModal } from "./DatabaseConnectionModal";
import { DatabaseDbaPanel } from "./DatabaseDbaPanel";
import { DatabaseDdlModal } from "./DatabaseDdlModal";
import { DatabaseRowModal, type RowModalDraft } from "./DatabaseRowModal";
import { MongoBrowserView } from "./MongoBrowserView";
import { RedisBrowserView } from "./RedisBrowserView";
import { SqlQueryWorkspace, type SqlQueryTabState } from "./SqlQueryWorkspace";
import {
  appendQueryHistory,
  buildCreateTablePreview,
  buildSqlInsertDump,
  DB_ENV_STYLE,
  isWriteSqlStatement,
  loadQueryHistory,
  parseDbMeta,
  patchDbMetaJson,
  wrapExplainSql,
  type QueryHistoryEntry,
} from "./dbMeta";

interface Props {
  onClose?: () => void;
}

type StudioTab =
  | { kind: "table"; id: string; table: string; subView: "data" | "structure" }
  | { kind: "query"; id: string; title: string };

let querySeq = 1;

function makeQueryTab(sql = "SELECT 1;", title?: string): { tab: StudioTab; state: SqlQueryTabState } {
  const idx = querySeq++;
  const id = `query-${idx}`;
  const label = title ?? `SQL ${idx}`;
  return {
    tab: { kind: "query", id, title: label },
    state: { id, title: label, sql, result: null },
  };
}

function resolveDbMeta(conn: DbConnectionRecord | null | undefined) {
  const parsed = parseDbMeta(conn?.optionsJson);
  const env =
    conn?.envTag === "prod" || conn?.envTag === "staging" || conn?.envTag === "dev"
      ? conn.envTag
      : parsed.env;
  const readOnly = Boolean(conn?.readOnly) || parsed.readOnly;
  return { ...parsed, env, readOnly };
}

function isDestructiveSql(sql: string): boolean {
  const cleaned = sql
    .replace(/\/\*[\s\S]*?\*\//g, " ")
    .replace(/--[^\n]*/g, " ")
    .trim();
  return /^(DROP|TRUNCATE|DELETE|ALTER|GRANT|REVOKE)\b/i.test(cleaned);
}

export function DatabasePanel({ onClose }: Props) {
  const { t } = useI18n();
  const pushToast = useToastStore((s) => s.push);

  const [connections, setConnections] = useState<DbConnectionRecord[]>([]);
  const [sshHosts, setSshHosts] = useState<Host[]>([]);
  const [activeConnId, setActiveConnId] = useState<string>("");
  const [connFilter, setConnFilter] = useState("");
  const [databases, setDatabases] = useState<string[]>([]);
  const [activeDb, setActiveDb] = useState<string>("");
  const [tables, setTables] = useState<string[]>([]);
  const [tableFilter, setTableFilter] = useState("");
  const [redisMode, setRedisMode] = useState<"browser" | "cli">("browser");
  const [dbaMode, setDbaMode] = useState(false);

  const initialQuery = useMemo(() => makeQueryTab("SELECT 1;", "SQL 1"), []);
  const [studioTabs, setStudioTabs] = useState<StudioTab[]>([initialQuery.tab]);
  const [activeTabId, setActiveTabId] = useState<string>(initialQuery.tab.id);
  const [queryStates, setQueryStates] = useState<Record<string, SqlQueryTabState>>({
    [initialQuery.tab.id]: initialQuery.state,
  });
  const [history, setHistory] = useState<QueryHistoryEntry[]>(() => loadQueryHistory());

  // Table browsing state for the active table tab
  const [tablePage, setTablePage] = useState<SqlTablePage | null>(null);
  const [structure, setStructure] = useState<SqlTableColumn[]>([]);
  const [pageOffset, setPageOffset] = useState(0);
  const pageLimit = 100;
  const [orderBy, setOrderBy] = useState<string>("");
  const [orderDesc, setOrderDesc] = useState(false);
  const [rowQuickFilter, setRowQuickFilter] = useState("");
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState("");
  const [queryRunning, setQueryRunning] = useState(false);

  // Modals
  const [connModal, setConnModal] = useState<{ open: boolean; editing: DbConnectionRecord | null }>({
    open: false,
    editing: null,
  });
  const [testing, setTesting] = useState(false);
  const [rowModal, setRowModal] = useState<RowModalDraft | null>(null);
  const [ddlModalOpen, setDdlModalOpen] = useState(false);
  const [pendingConfirm, setPendingConfirm] = useState<{
    title: string;
    message: string;
    confirmLabel: string;
    danger?: boolean;
    onConfirm: () => void;
  } | null>(null);
  const [activeCollection, setActiveCollection] = useState("");
  const [schemaColumnsByTable, setSchemaColumnsByTable] = useState<Record<string, string[]>>({});
  const initialLoadedRef = useRef(false);
  const schemaSeqRef = useRef(0);
  const tableSeqRef = useRef(0);
  const querySeqRef = useRef(0);

  const activeConn = useMemo(
    () => connections.find((c) => c.id === activeConnId) ?? null,
    [connections, activeConnId],
  );
  const activeMeta = useMemo(() => resolveDbMeta(activeConn), [activeConn]);
  const activeTab = useMemo(
    () => studioTabs.find((item) => item.id === activeTabId) ?? studioTabs[0] ?? null,
    [studioTabs, activeTabId],
  );
  const activeTable = activeTab?.kind === "table" ? activeTab.table : "";
  const isRedis = activeConn?.dbType === "redis";
  const isMongo = activeConn?.dbType === "mongodb";

  const openTableTab = useCallback((table: string, subView: "data" | "structure" = "data") => {
    const tabId = `table:${table}`;
    setStudioTabs((prev) => {
      const existing = prev.find((item) => item.id === tabId);
      if (existing) {
        return prev.map((item) => (item.id === tabId && item.kind === "table" ? { ...item, subView } : item));
      }
      return [...prev, { kind: "table", id: tabId, table, subView }];
    });
    setActiveTabId(tabId);
    setPageOffset(0);
    setOrderBy("");
    setOrderDesc(false);
    setRowQuickFilter("");
  }, []);

  const openNewQueryTab = useCallback((initialSql = "SELECT 1;", title?: string) => {
    const created = makeQueryTab(initialSql, title);
    setQueryStates((prev) => ({ ...prev, [created.tab.id]: created.state }));
    setStudioTabs((prev) => [...prev, created.tab]);
    setActiveTabId(created.tab.id);
  }, []);

  const closeStudioTab = useCallback(
    (id: string) => {
      setStudioTabs((prev) => {
        if (prev.length <= 1) return prev;
        const idx = prev.findIndex((item) => item.id === id);
        const next = prev.filter((item) => item.id !== id);
        if (activeTabId === id) {
          const fallback = next[Math.max(0, idx - 1)] ?? next[0];
          if (fallback) setActiveTabId(fallback.id);
        }
        return next;
      });
      setQueryStates((prev) => {
        if (!(id in prev)) return prev;
        const copy = { ...prev };
        delete copy[id];
        return copy;
      });
    },
    [activeTabId],
  );

  const [schemaReady, setSchemaReady] = useState(false);
  const sqlDraftsByConnRef = useRef<
    Record<string, { tabs: StudioTab[]; states: Record<string, SqlQueryTabState>; activeId: string }>
  >({});
  const studioSnapshotRef = useRef<{
    connId: string;
    tabs: StudioTab[];
    states: Record<string, SqlQueryTabState>;
    activeId: string;
  }>({ connId: "", tabs: [], states: {}, activeId: "" });
  studioSnapshotRef.current = {
    connId: activeConnId,
    tabs: studioTabs,
    states: queryStates,
    activeId: activeTabId,
  };
  const tableScope = useScopedAsync(
    `${activeConnId}::${activeDb}::${activeTable}::${pageOffset}::${orderBy}::${orderDesc}`,
  );

  const loadSchemaForConnection = useCallback(async (conn: DbConnectionRecord, selectedDb?: string) => {
    const schemaSeq = ++schemaSeqRef.current;
    tableSeqRef.current += 1;
    querySeqRef.current += 1;
    const switchingConn = conn.id !== studioSnapshotRef.current.connId;
    setQueryRunning(false);
    setTablePage(null);
    setStructure([]);
    setPendingConfirm(null);
    setRowModal(null);

    // Immediately isolate connection state BEFORE awaiting network calls:
    // save outgoing SQL drafts (without results) and wipe query results so a failed load
    // on Connection B NEVER displays Connection A's SQL results!
    if (switchingConn) {
      const prev = studioSnapshotRef.current;
      if (prev.connId) {
        const draftStates: Record<string, SqlQueryTabState> = {};
        for (const [k, v] of Object.entries(prev.states)) {
          draftStates[k] = { ...v, result: null };
        }
        sqlDraftsByConnRef.current[prev.connId] = {
          tabs: prev.tabs.filter((item) => item.kind === "query"),
          states: draftStates,
          activeId: prev.activeId,
        };
      }
      setDatabases([]);
      setTables([]);
      setActiveDb(selectedDb ?? conn.databaseName ?? "");
      setActiveCollection("");
      const restored = sqlDraftsByConnRef.current[conn.id];
      if (restored && restored.tabs.length > 0) {
        setStudioTabs(restored.tabs);
        setQueryStates(restored.states);
        setActiveTabId(restored.tabs[0].id);
      } else {
        const fresh = makeQueryTab("SELECT 1;", "SQL 1");
        setStudioTabs([fresh.tab]);
        setQueryStates({ [fresh.tab.id]: fresh.state });
        setActiveTabId(fresh.tab.id);
      }
    } else {
      setQueryStates((prev) => {
        const cleared: Record<string, SqlQueryTabState> = {};
        for (const [k, v] of Object.entries(prev)) {
          cleared[k] = { ...v, result: null };
        }
        return cleared;
      });
    }

    if (conn.dbType === "redis") {
      setSchemaReady(true);
      setDatabases([]);
      setTables([]);
      setError("");
      return;
    }
    setSchemaReady(false);
    setLoading(true);
    setError("");
    setSchemaColumnsByTable({});
    try {
      const dbs = await ultimateParityIpc.sqlListDatabases(conn.id);
      if (schemaSeqRef.current !== schemaSeq) return;
      setDatabases(dbs);
      const targetDb =
        selectedDb ??
        (conn.databaseName && dbs.includes(conn.databaseName) ? conn.databaseName : (dbs[0] ?? ""));
      setActiveDb(targetDb);
      const tbls = await ultimateParityIpc.sqlListTables(conn.id, targetDb || undefined);
      if (schemaSeqRef.current !== schemaSeq) return;
      setTables(tbls);
      setSchemaReady(true);
      setPageOffset(0);
      setOrderBy("");
      setOrderDesc(false);
      setRowQuickFilter("");
      if (conn.dbType === "mongodb") {
        setActiveCollection(tbls[0] ?? "");
        setTablePage(null);
        setStructure([]);
      } else if (selectedDb !== undefined && !switchingConn) {
        // Switching schema/database on the same connection: preserve SQL query drafts,
        // but ALWAYS clear prior database's query results so old DB rows never bleed across databases!
        const first = tbls[0];
        const fallbackQuery = makeQueryTab("SELECT 1;", "SQL 1");
        setStudioTabs((prev) => {
          const keptQueries = prev.filter((item) => item.kind === "query");
          const nextTabs: StudioTab[] = first
            ? [{ kind: "table", id: `table:${first}`, table: first, subView: "data" }, ...keptQueries]
            : keptQueries.length > 0
              ? keptQueries
              : [fallbackQuery.tab];
          setActiveTabId(nextTabs[0].id);
          return nextTabs;
        });
        setQueryStates((prev) => {
          const entries = Object.entries(prev);
          if (entries.length === 0) {
            return first ? {} : { [fallbackQuery.tab.id]: fallbackQuery.state };
          }
          const cleared: Record<string, SqlQueryTabState> = {};
          for (const [k, v] of entries) {
            cleared[k] = { ...v, result: null };
          }
          return cleared;
        });
      } else if (tbls.length > 0) {
        const first = tbls[0];
        const tableTab: StudioTab = { kind: "table", id: `table:${first}`, table: first, subView: "data" };
        const restored = sqlDraftsByConnRef.current[conn.id];
        if (restored && restored.tabs.length > 0) {
          setStudioTabs([tableTab, ...restored.tabs]);
          setQueryStates(restored.states);
        } else {
          const sqlTab = makeQueryTab(`SELECT * FROM ${first} LIMIT 100;`, "SQL 1");
          setStudioTabs([tableTab, sqlTab.tab]);
          setQueryStates({ [sqlTab.tab.id]: sqlTab.state });
        }
        setActiveTabId(tableTab.id);
      } else {
        const restored = sqlDraftsByConnRef.current[conn.id];
        if (restored && restored.tabs.length > 0) {
          setStudioTabs(restored.tabs);
          setQueryStates(restored.states);
          setActiveTabId(restored.tabs[0].id);
        } else {
          const sqlTab = makeQueryTab("SELECT 1;", "SQL 1");
          setStudioTabs([sqlTab.tab]);
          setQueryStates({ [sqlTab.tab.id]: sqlTab.state });
          setActiveTabId(sqlTab.tab.id);
        }
      }
    } catch (e) {
      if (schemaSeqRef.current === schemaSeq) {
        setSchemaReady(false);
        setError(String(e));
        setTables([]);
      }
    } finally {
      if (schemaSeqRef.current === schemaSeq) setLoading(false);
    }
  }, []);

  const refreshConnections = useCallback(async () => {
    try {
      const [list, hosts] = await Promise.all([
        ultimateParityIpc.sqlConnectionList(),
        ipc.hostList().catch(() => [] as Host[]),
      ]);
      setConnections(list);
      setSshHosts(hosts.filter((h) => !h.protocol || h.protocol === "ssh"));
      if (!initialLoadedRef.current && list.length > 0) {
        initialLoadedRef.current = true;
        setActiveConnId(list[0].id);
        void loadSchemaForConnection(list[0], list[0].databaseName || undefined);
      }
    } catch (e) {
      setError(String(e));
    }
  }, [loadSchemaForConnection]);

  useEffect(() => {
    void refreshConnections();
  }, [refreshConnections]);

  const loadTableData = useCallback(
    async (connId: string, table: string, db: string, offset: number, sortCol: string, desc: boolean) => {
      const seq = ++tableSeqRef.current;
      // 切表或翻页后立即撤下旧行，避免请求失败时在新表名下编辑旧数据。
      setTablePage(null);
      setStructure([]);
      if (!connId || !table) return;
      setLoading(true);
      setError("");
      try {
        const page = await ultimateParityIpc.sqlReadTable({
          connectionId: connId,
          table,
          database: db || undefined,
          limit: pageLimit,
          offset,
          orderBy: sortCol || undefined,
          orderDesc: desc,
        });
        if (tableSeqRef.current !== seq) return;
        setTablePage(page ?? null);
        const cols = Array.isArray(page?.columns) ? page.columns : [];
        setStructure(cols);
        if (cols.length > 0) {
          setSchemaColumnsByTable((prev) => ({
            ...prev,
            [table]: cols.map((c) => c.name),
          }));
        }
      } catch (e) {
        if (tableSeqRef.current === seq) setError(String(e));
      } finally {
        if (tableSeqRef.current === seq) setLoading(false);
      }
    },
    [],
  );

  useEffect(() => {
    // Switching table/db/connection immediately clears pending row delete/edit confirmations.
    setPendingConfirm(null);
    setRowModal(null);
  }, [activeConnId, activeDb, activeTable]);

  useEffect(() => {
    if (activeConn && !isRedis && !isMongo && activeTable) {
      void loadTableData(activeConn.id, activeTable, activeDb, pageOffset, orderBy, orderDesc);
    }
  }, [activeConn, isRedis, isMongo, activeTable, activeDb, pageOffset, orderBy, orderDesc, loadTableData]);

  // Background multi-table SQL schema hydration for cross-table JOIN autocomplete in CodeMirror 6.
  useEffect(() => {
    if (!activeConn || isRedis || isMongo || tables.length === 0) return;
    let cancelled = false;
    const targets = tables.slice(0, 16);
    void (async () => {
      for (const tbl of targets) {
        if (cancelled) return;
        try {
          const cols = await ultimateParityIpc.sqlDescribeTable(activeConn.id, tbl, activeDb || undefined);
          if (cancelled || !Array.isArray(cols) || cols.length === 0) continue;
          const names = cols.map((c) => c.name).filter(Boolean);
          if (names.length > 0) {
            setSchemaColumnsByTable((prev) => (prev[tbl]?.length ? prev : { ...prev, [tbl]: names }));
          }
        } catch {
          // Non-fatal: autocomplete still works with table names and opened tables.
        }
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [activeConn, isRedis, isMongo, activeDb, tables]);

  function openNewForm() {
    setConnModal({ open: true, editing: null });
  }

  function openEditForm(conn: DbConnectionRecord) {
    setConnModal({ open: true, editing: conn });
  }

  async function saveConnection(input: DbConnectionInput) {
    try {
      const saved = await ultimateParityIpc.sqlConnectionSave(input);
      pushToast("success", t("db.savedToast"));
      setConnModal({ open: false, editing: null });
      await refreshConnections();
      setActiveConnId(saved.id);
      void loadSchemaForConnection(saved, saved.databaseName || undefined);
    } catch (e) {
      pushToast("error", String(e));
    }
  }

  async function applyQuickReadOnly(nextRo: boolean) {
    if (!activeConn) return;
    try {
      const saved = await ultimateParityIpc.sqlConnectionSave({
        id: activeConn.id,
        name: activeConn.name,
        dbType: activeConn.dbType,
        host: activeConn.host,
        port: activeConn.port,
        username: activeConn.username,
        password: null,
        databaseName: activeConn.databaseName,
        filePath: activeConn.filePath,
        sslMode: activeConn.sslMode,
        sshHostId: activeConn.sshHostId,
        envTag: activeConn.envTag ?? (activeMeta.env === "local" ? "" : activeMeta.env),
        readOnly: nextRo,
        kubeContext: activeConn.kubeContext ?? "",
        kubeNamespace: activeConn.kubeNamespace ?? "",
        kubeService: activeConn.kubeService ?? "",
        kubePort: activeConn.kubePort ?? 0,
        optionsJson: patchDbMetaJson(activeConn.optionsJson, { readOnly: nextRo }),
      });
      setConnections((prev) => prev.map((c) => (c.id === saved.id ? saved : c)));
      pushToast("info", nextRo ? t("db.readOnlyActive") : t("db.savedToast"));
    } catch (e) {
      pushToast("error", String(e));
    }
  }

  function toggleQuickReadOnly() {
    if (!activeConn) return;
    const nextRo = !activeMeta.readOnly;
    if (!nextRo && activeMeta.env === "prod") {
      setPendingConfirm({
        title: `${t("db.readOnlyLock")} · PROD`,
        message: `${activeConn.name} (PROD): ${t("db.readOnlyBlocked")}`,
        confirmLabel: "RW",
        danger: true,
        onConfirm: () => {
          setPendingConfirm(null);
          void applyQuickReadOnly(false);
        },
      });
      return;
    }
    void applyQuickReadOnly(nextRo);
  }

  async function deleteConnection(id: string) {
    try {
      await ultimateParityIpc.sqlConnectionDelete(id);
      pushToast("success", t("db.deletedToast"));
      const next = connections.filter((c) => c.id !== id);
      setConnections(next);
      if (activeConnId === id) {
        schemaSeqRef.current += 1;
        tableSeqRef.current += 1;
        querySeqRef.current += 1;
        setActiveConnId(next[0]?.id ?? "");
        setDatabases([]);
        setActiveDb("");
        setActiveCollection("");
        setTables([]);
        setTablePage(null);
        setStructure([]);
        setStudioTabs([]);
        setQueryStates({});
        if (next[0]) {
          void loadSchemaForConnection(next[0], next[0].databaseName || undefined);
        }
      }
    } catch (e) {
      pushToast("error", String(e));
    }
  }

  function requestDeleteConnection(conn: DbConnectionRecord) {
    setPendingConfirm({
      title: t("db.deleteConnection"),
      message: `${conn.name} (${conn.dbType.toUpperCase()})`,
      confirmLabel: t("common.delete"),
      danger: true,
      onConfirm: () => {
        setPendingConfirm(null);
        void deleteConnection(conn.id);
      },
    });
  }

  async function testConnection(id: string) {
    setTesting(true);
    try {
      const res = await ultimateParityIpc.sqlTestConnection(id);
      pushToast("success", `${res.message} (${res.elapsedMs}ms)`);
    } catch (e) {
      pushToast("error", String(e));
    } finally {
      setTesting(false);
    }
  }

  async function executeSqlForTab(tabId: string, sqlToRun: string) {
    if (!activeConn) return;
    const seq = ++querySeqRef.current;
    const targetConnId = activeConn.id;
    const targetConnName = activeConn.name;
    const targetDb = activeDb || activeConn.databaseName || "";
    setQueryRunning(true);
    setError("");
    try {
      const res = await ultimateParityIpc.sqlExecuteQuery(targetConnId, sqlToRun, activeDb || undefined);
      if (querySeqRef.current !== seq) return;
      setQueryStates((prev) => ({
        ...prev,
        [tabId]: {
          ...(prev[tabId] ?? { id: tabId, title: "SQL", sql: sqlToRun, result: null }),
          result: res,
        },
      }));
      setHistory(
        appendQueryHistory({
          id: `hist-${Date.now()}`,
          connId: targetConnId,
          connName: targetConnName,
          db: targetDb,
          sql: sqlToRun,
          elapsedMs: res.elapsedMs,
          rowCount: res.rows.length,
          ts: Date.now(),
        }),
      );
    } catch (e) {
      if (querySeqRef.current !== seq) return;
      const msg = String(e);
      setError(msg);
      setHistory(
        appendQueryHistory({
          id: `hist-${Date.now()}`,
          connId: targetConnId,
          connName: targetConnName,
          db: targetDb,
          sql: sqlToRun,
          elapsedMs: 0,
          rowCount: 0,
          error: msg,
          ts: Date.now(),
        }),
      );
    } finally {
      if (querySeqRef.current === seq) setQueryRunning(false);
    }
  }

  async function runSqlForTab(tabId: string, sqlOverride?: string) {
    if (!activeConn) return;
    const qState = queryStates[tabId];
    const sqlToRun = (sqlOverride ?? qState?.sql ?? "").trim();
    if (!sqlToRun) return;
    if (activeMeta.readOnly && isWriteSqlStatement(sqlToRun)) {
      setError(t("db.readOnlyBlocked"));
      return;
    }
    if (isDestructiveSql(sqlToRun)) {
      const envPrefix = activeMeta.env === "prod" ? "[PROD] " : "";
      setPendingConfirm({
        title: `${envPrefix}${activeConn.name}`,
        message: sqlToRun.slice(0, 400),
        confirmLabel: t("db.run"),
        danger: true,
        onConfirm: () => {
          setPendingConfirm(null);
          void executeSqlForTab(tabId, sqlToRun);
        },
      });
      return;
    }
    await executeSqlForTab(tabId, sqlToRun);
  }

  function pkColumns(): SqlTableColumn[] {
    return structure.filter((c) => c.primaryKey);
  }

  function extractPk(row: (string | null)[]): Record<string, string | null> | null {
    const pks = pkColumns();
    if (pks.length === 0) return null;
    const out: Record<string, string | null> = {};
    for (const pk of pks) {
      const idx = structure.findIndex((c) => c.name === pk.name);
      if (idx >= 0) out[pk.name] = row[idx] ?? null;
    }
    return out;
  }

  function handleDeleteRow(row: (string | null)[]) {
    if (!activeConn || !activeTable) return;
    if (activeMeta.readOnly) {
      pushToast("error", t("db.readOnlyBlocked"));
      return;
    }
    const pk = extractPk(row);
    if (!pk) {
      pushToast("error", t("db.pkRequired"));
      return;
    }
    const bound = tableScope.bind({
      connId: activeConn.id,
      connName: activeConn.name,
      table: activeTable,
      db: activeDb,
      offset: pageOffset,
      sortCol: orderBy,
      desc: orderDesc,
      pk,
    });
    const pkSummary = Object.entries(pk)
      .map(([k, v]) => `${k}=${v}`)
      .join(", ");
    const envPrefix = activeMeta.env === "prod" ? "[PROD] " : "";
    setPendingConfirm({
      title: `${envPrefix}${t("db.deleteRow")}`,
      message: `${bound.payload.connName} · ${bound.payload.db ? `${bound.payload.db}.` : ""}${bound.payload.table} (${pkSummary})`,
      confirmLabel: t("common.delete"),
      danger: true,
      onConfirm: () => {
        setPendingConfirm(null);
        if (!tableScope.isBoundValid(bound)) return;
        void (async () => {
          try {
            await ultimateParityIpc.sqlDeleteRow(
              bound.payload.connId,
              bound.payload.table,
              bound.payload.pk,
              bound.payload.db || undefined,
            );
            pushToast("success", t("db.rowDeleted"));
            // Guard against switching tables/DBs/connections while delete was in flight:
            // NEVER reload Table A over Table B!
            if (!tableScope.isBoundValid(bound)) return;
            void loadTableData(
              bound.payload.connId,
              bound.payload.table,
              bound.payload.db,
              bound.payload.offset,
              bound.payload.sortCol,
              bound.payload.desc,
            );
          } catch (e) {
            if (tableScope.isBoundValid(bound)) pushToast("error", String(e));
          }
        })();
      },
    });
  }

  async function handleSaveRowModal(values: Record<string, string | null>) {
    if (!activeConn || !activeTable || !rowModal) return;
    if (activeMeta.readOnly) {
      pushToast("error", t("db.readOnlyBlocked"));
      return;
    }
    const bound = tableScope.bind({
      connId: activeConn.id,
      table: activeTable,
      db: activeDb,
      offset: pageOffset,
      sortCol: orderBy,
      desc: orderDesc,
      mode: rowModal.mode,
      pkValues: rowModal.pkValues,
    });
    try {
      if (bound.payload.mode === "insert") {
        await ultimateParityIpc.sqlInsertRow(
          bound.payload.connId,
          bound.payload.table,
          values,
          bound.payload.db || undefined,
        );
        pushToast("success", t("db.rowInserted"));
      } else if (bound.payload.pkValues) {
        await ultimateParityIpc.sqlUpdateRow(
          bound.payload.connId,
          bound.payload.table,
          bound.payload.pkValues,
          values,
          bound.payload.db || undefined,
        );
        pushToast("success", t("db.rowUpdated"));
      }
      if (!tableScope.isBoundValid(bound)) return;
      setRowModal(null);
      void loadTableData(
        bound.payload.connId,
        bound.payload.table,
        bound.payload.db,
        bound.payload.offset,
        bound.payload.sortCol,
        bound.payload.desc,
      );
    } catch (e) {
      if (tableScope.isBoundValid(bound)) pushToast("error", String(e));
    }
  }

  async function exportRows(fmt: "csv" | "json" | "sql", cols: string[], rows: (string | null)[][]) {
    if (!cols.length) return;
    const baseName = activeTable || activeConn?.name || "query";
    const filename = `${baseName}.${fmt}`;
    const content =
      fmt === "csv"
        ? encodeCsv(cols, rows)
        : fmt === "sql"
          ? buildSqlInsertDump(activeTable || baseName, cols, rows, activeConn?.dbType ?? "postgres")
          : JSON.stringify(
              rows.map((r) => Object.fromEntries(cols.map((c, i) => [c, r[i] ?? null]))),
              null,
              2,
            );
    try {
      const saved = await ipc.exportTextFile(filename, content);
      if (saved) pushToast("success", `${fmt.toUpperCase()} -> ${filename}`);
    } catch (e) {
      pushToast("error", String(e));
    }
  }

  const filteredConnections = useMemo(() => {
    const q = connFilter.trim().toLowerCase();
    if (!q) return connections;
    return connections.filter(
      (c) =>
        c.name.toLowerCase().includes(q) ||
        c.host.toLowerCase().includes(q) ||
        c.dbType.toLowerCase().includes(q),
    );
  }, [connections, connFilter]);

  const filteredTables = useMemo(() => {
    const q = tableFilter.trim().toLowerCase();
    if (!q) return tables;
    return tables.filter((tbl) => tbl.toLowerCase().includes(q));
  }, [tables, tableFilter]);

  const filteredTableRows = useMemo(() => {
    const rows = tablePage?.rows ?? [];
    const q = rowQuickFilter.trim().toLowerCase();
    if (!q) return rows;
    return rows.filter((row) => row.some((cell) => (cell ?? "").toLowerCase().includes(q)));
  }, [tablePage?.rows, rowQuickFilter]);

  const totalPages = tablePage ? Math.max(1, Math.ceil(tablePage.totalRows / pageLimit)) : 1;
  const currentPage = Math.floor(pageOffset / pageLimit) + 1;

  const sqlSchema = useMemo<Record<string, string[]>>(() => {
    const map: Record<string, string[]> = {};
    for (const tbl of tables) {
      const cached = schemaColumnsByTable[tbl];
      map[tbl] = tbl === activeTable && structure.length > 0 ? structure.map((c) => c.name) : (cached ?? []);
      const dot = tbl.indexOf(".");
      if (dot > 0) {
        const bare = tbl.slice(dot + 1);
        if (!map[bare] || map[bare].length === 0) map[bare] = map[tbl];
      }
    }
    return map;
  }, [tables, activeTable, structure, schemaColumnsByTable]);

  const hydratedTableCount = useMemo(
    () => Object.values(schemaColumnsByTable).filter((cols) => cols.length > 0).length,
    [schemaColumnsByTable],
  );

  const dataVirtual = useVirtualRows(filteredTableRows.length, 27);
  const ddlPreview = useMemo(() => buildCreateTablePreview(activeTable, structure), [activeTable, structure]);
  const envBadge = DB_ENV_STYLE[activeMeta.env];

  const activeQueryTab =
    activeTab?.kind === "query"
      ? (queryStates[activeTab.id] ?? {
          id: activeTab.id,
          title: activeTab.title,
          sql: "SELECT 1;",
          result: null,
        })
      : null;

  return (
    <div className="ops-workspace flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden bg-bg text-neutral-200">
      {/* Studio Top Bar */}
      <header className="database-header grid h-11 shrink-0 grid-cols-[minmax(0,1fr)_auto_minmax(0,1fr)] items-center gap-2 border-b border-edge bg-sidebar px-3.5">
        <div className="flex min-w-0 items-center gap-2">
          <Database size={15} className="shrink-0 text-neutral-300" aria-hidden="true" />
          <span className="ui-page-header-title shrink-0">{t("nav.database")}</span>
          {activeConn && (
            <div className="hidden min-w-0 items-center gap-1.5 sm:flex">
              <span
                className={`shrink-0 rounded border px-1.5 py-0.5 font-mono text-[10px] font-medium ${envBadge.badge}`}
              >
                {envBadge.short}
              </span>
              <span
                title={`${activeConn.dbType.toUpperCase()} · ${activeConn.dbType === "sqlite" ? activeConn.filePath : `${activeConn.host}:${activeConn.port}`}`}
                className="hidden min-w-0 truncate font-mono text-[11px] text-weak xl:inline-block"
              >
                {activeConn.dbType.toUpperCase()} ·{" "}
                {activeConn.dbType === "sqlite"
                  ? activeConn.filePath
                  : `${activeConn.host}:${activeConn.port}`}
                {activeConn.dbType !== "sqlite" && activeConn.sslMode !== "disable" ? ` · TLS` : ""}
                {activeConn.kubeService
                  ? ` · k8s:${activeConn.kubeNamespace || "default"}/${activeConn.kubeService}:${activeConn.kubePort || activeConn.port}`
                  : activeConn.sshHostId
                    ? " · SSH"
                    : ""}
              </span>
              <button
                type="button"
                onClick={() => void toggleQuickReadOnly()}
                title={activeMeta.readOnly ? t("db.readOnlyTitle") : t("db.readWriteTitle")}
                className={`inline-flex shrink-0 items-center gap-1 rounded border px-1.5 py-0.5 text-[10px] transition-colors ${
                  activeMeta.readOnly
                    ? "border-warn/40 bg-warn/10 text-warn hover:bg-warn/15"
                    : "border-edge bg-panel text-weak hover:text-neutral-200"
                }`}
              >
                {activeMeta.readOnly ? (
                  <Lock size={10} aria-hidden="true" />
                ) : (
                  <LockOpen size={10} aria-hidden="true" />
                )}
                <span>{activeMeta.readOnly ? t("db.readOnlyShort") : "RW"}</span>
              </button>
              <span
                className={`inline-flex shrink-0 items-center gap-1 rounded border px-1.5 py-0.5 text-[10px] ${
                  activeMeta.mcpAccess === "disabled"
                    ? "border-edge bg-panel text-neutral-500"
                    : activeMeta.mcpAccess === "readwrite"
                      ? "border-warn/35 bg-warn/10 text-warn"
                      : "border-edge bg-panel text-neutral-300"
                }`}
              >
                {activeMeta.mcpAccess === "disabled" ? (
                  <ShieldOff size={10} aria-hidden="true" />
                ) : (
                  <Shield size={10} aria-hidden="true" />
                )}
                {activeMeta.mcpAccess === "disabled"
                  ? t("db.mcpBlockedBadge")
                  : activeMeta.mcpAccess === "readwrite"
                    ? t("db.mcpReadwriteBadge")
                    : t("db.mcpAllowedBadge")}
              </span>
            </div>
          )}
        </div>

        {/* 工作台模式 */}
        <div className="flex min-w-0 items-center gap-1 justify-self-center">
          {isRedis ? (
            <div className="ui-header-tabs">
              {(["browser", "cli"] as const).map((k) => (
                <button
                  key={k}
                  type="button"
                  aria-pressed={!dbaMode && redisMode === k}
                  onClick={() => {
                    setDbaMode(false);
                    setRedisMode(k);
                  }}
                  className="ui-header-tab"
                >
                  {k === "browser" ? t("redis.browser") : t("redis.cli")}
                </button>
              ))}
              <button
                type="button"
                aria-pressed={dbaMode}
                onClick={() => setDbaMode(true)}
                className="ui-header-tab"
              >
                {t("db.tabDba")}
              </button>
            </div>
          ) : activeConn && !isMongo ? (
            <div className="ui-header-tabs">
              <button
                type="button"
                aria-pressed={!dbaMode && activeTab?.kind === "table"}
                onClick={() => {
                  setDbaMode(false);
                  const tableTab = studioTabs.find((x) => x.kind === "table");
                  if (tableTab) setActiveTabId(tableTab.id);
                  else if (tables[0]) openTableTab(tables[0], "data");
                }}
                className="ui-header-tab"
              >
                {t("db.studioBrowse")}
              </button>
              <button
                type="button"
                aria-pressed={!dbaMode && activeTab?.kind === "query"}
                onClick={() => {
                  setDbaMode(false);
                  const qTab = studioTabs.find((x) => x.kind === "query");
                  if (qTab) setActiveTabId(qTab.id);
                  else openNewQueryTab(activeTable ? `SELECT * FROM ${activeTable} LIMIT 100;` : "SELECT 1;");
                }}
                className="ui-header-tab"
              >
                {t("db.studioSql")}
              </button>
              <button
                type="button"
                aria-pressed={dbaMode}
                onClick={() => setDbaMode(true)}
                className="ui-header-tab"
              >
                {t("db.tabDba")}
              </button>
            </div>
          ) : null}
        </div>

        {/* Right Actions */}
        <div className="flex shrink-0 items-center gap-1.5 justify-self-end">
          {activeConn && (
            <button
              type="button"
              title={t("aiops.diagnoseDb")}
              aria-label={t("aiops.diagnoseDb")}
              onClick={() =>
                openAiOpsWorkbench({
                  tab: "triage",
                  dbIds: [activeConn.id],
                  autoRun: true,
                })
              }
              className="ui-btn ui-btn-secondary ui-btn-sm"
            >
              <Sparkles size={12} aria-hidden="true" />
              <span className="hidden xl:inline">{t("aiops.diagnoseDb")}</span>
            </button>
          )}
          {activeConn && !isRedis && (
            <button
              type="button"
              title={t("db.newQueryTab")}
              aria-label={t("db.newQueryTab")}
              onClick={() =>
                openNewQueryTab(activeTable ? `SELECT * FROM ${activeTable} LIMIT 100;` : "SELECT 1;")
              }
              className="ui-btn ui-btn-secondary ui-btn-sm"
            >
              <Terminal size={12} aria-hidden="true" />
              <span className="hidden xl:inline">{t("db.newQueryTab")}</span>
            </button>
          )}
          {connections.length > 0 && (
            <button
              type="button"
              title={t("db.newConnection")}
              aria-label={t("db.newConnection")}
              onClick={openNewForm}
              className="ui-btn ui-btn-primary ui-btn-sm"
            >
              <Plus size={12} aria-hidden="true" />
              <span className="hidden lg:inline">{t("db.newConnection")}</span>
            </button>
          )}
          {onClose && (
            <button type="button" onClick={onClose} aria-label={t("common.close")} className="ui-icon-btn">
              <X size={14} aria-hidden="true" />
            </button>
          )}
        </div>
      </header>

      {/* Main Split */}
      <div className="flex min-h-0 min-w-0 flex-1 overflow-hidden">
        {/* Left Connections & Schema Explorer */}
        <aside className="flex min-h-0 w-[206px] lg:w-[244px] xl:w-[268px] shrink-0 flex-col overflow-hidden border-r border-edge bg-sidebar">
          <div className="border-b border-edge p-2.5">
            <div className="mb-1.5 flex items-center justify-between text-[11px] font-medium text-weak">
              <span>{t("db.connections")}</span>
              {activeConn && (
                <div className="flex items-center gap-0.5">
                  <button
                    type="button"
                    title={t("db.test")}
                    disabled={testing}
                    onClick={() => void testConnection(activeConn.id)}
                    className="rounded p-1 text-weak hover:bg-raised hover:text-ok"
                  >
                    <CheckCircle2 size={12} />
                  </button>
                  <button
                    type="button"
                    title={t("db.editConnection")}
                    onClick={() => openEditForm(activeConn)}
                    className="rounded p-1 text-weak hover:bg-raised hover:text-neutral-100"
                  >
                    <Pencil size={12} />
                  </button>
                  <button
                    type="button"
                    title={t("db.deleteConnection")}
                    onClick={() => requestDeleteConnection(activeConn)}
                    className="rounded p-1 text-weak hover:bg-raised hover:text-danger"
                  >
                    <Trash2 size={12} />
                  </button>
                </div>
              )}
            </div>
            {connections.length > 4 && (
              <div className="relative mb-1.5">
                <Search
                  size={11}
                  className="pointer-events-none absolute left-2 top-1/2 -translate-y-1/2 text-weak"
                />
                <input
                  type="search"
                  value={connFilter}
                  onChange={(e) => setConnFilter(e.target.value)}
                  placeholder={t("db.connectionsFilter")}
                  className="w-full rounded border border-edge bg-bg py-1 pl-6 pr-2 text-[11px] text-neutral-200 placeholder:text-weak"
                />
              </div>
            )}
            {connections.length === 0 ? (
              <div className="py-3 text-center text-[11px] text-weak">—</div>
            ) : (
              <div className="max-h-48 space-y-0.5 overflow-y-auto">
                {filteredConnections.map((conn) => {
                  const selected = conn.id === activeConnId;
                  const meta = resolveDbMeta(conn);
                  const envStyle = DB_ENV_STYLE[meta.env];
                  return (
                    <button
                      key={conn.id}
                      type="button"
                      aria-pressed={selected}
                      onClick={() => {
                        // 重选当前连接应保留 SQL 草稿，连接失败时仍允许点击重试。
                        if (selected && (loading || databases.length > 0 || !error)) return;
                        setActiveConnId(conn.id);
                        void loadSchemaForConnection(conn);
                      }}
                      className={`flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-left text-xs transition-colors ${
                        selected
                          ? "bg-raised font-medium text-neutral-100"
                          : "text-neutral-400 hover:bg-raised/50 hover:text-neutral-200"
                      }`}
                    >
                      <span
                        className={`h-1.5 w-1.5 shrink-0 rounded-full ${envStyle.dot}`}
                        aria-hidden="true"
                      />
                      <span className="min-w-0 flex-1 truncate">{conn.name}</span>
                      {meta.readOnly && (
                        <Lock size={10} className="shrink-0 text-warn/80" aria-hidden="true" />
                      )}
                      <span className="rounded bg-panel px-1 py-0.5 font-mono text-[9px] uppercase text-weak">
                        {conn.dbType === "postgres"
                          ? "PG"
                          : conn.dbType === "sqlite"
                            ? "SQLITE"
                            : conn.dbType === "clickhouse"
                              ? "CH"
                              : conn.dbType === "mongodb"
                                ? "MONGO"
                                : conn.dbType.toUpperCase()}
                      </span>
                    </button>
                  );
                })}
              </div>
            )}
          </div>

          {activeConn && !isRedis && (
            <>
              {databases.length > 0 && (
                <div className="border-b border-edge px-2.5 py-2">
                  <div className="flex items-center gap-1.5">
                    <Select
                      aria-label={t("db.databases")}
                      className="min-w-0 flex-1 !h-7 !min-h-0 !py-0.5 !px-2 !text-[11.5px] font-mono"
                      value={activeDb}
                      options={databases.map((d) => ({ value: d, label: d }))}
                      onValueChange={(nextDb) => {
                        setActiveDb(nextDb);
                        void loadSchemaForConnection(activeConn, nextDb);
                      }}
                    />
                    <button
                      type="button"
                      onClick={() => void loadSchemaForConnection(activeConn, activeDb)}
                      className="flex h-7 w-7 shrink-0 items-center justify-center rounded-md border border-edge bg-bg text-weak hover:border-white/15 hover:text-neutral-100"
                      title={t("common.refresh")}
                      aria-label={t("common.refresh")}
                    >
                      <RefreshCw size={11} className={loading ? "animate-spin" : ""} />
                    </button>
                  </div>
                </div>
              )}

              <div className="flex min-h-0 flex-1 flex-col px-2 py-2">
                <div className="mb-1.5 flex items-center justify-between px-1 text-[10.5px] font-medium text-weak">
                  <span className="flex items-center gap-1.5">
                    <span>{isMongo ? t("db.mongoCollections") : t("db.tables")}</span>
                    <span className="rounded bg-panel px-1.5 py-0.2 font-mono text-[10px] tabular-nums text-neutral-400">
                      {filteredTables.length}
                    </span>
                  </span>
                  {!isMongo && (
                    <button
                      type="button"
                      onClick={() => setDdlModalOpen(true)}
                      title={t("db.designTable")}
                      className="inline-flex items-center gap-0.5 rounded px-1.5 py-0.5 text-[10.5px] text-weak transition-colors hover:bg-raised hover:text-neutral-100"
                    >
                      <Plus size={10} />
                      {t("db.designTable")}
                    </button>
                  )}
                </div>
                {tables.length > 0 && (
                  <div className="relative mb-1.5">
                    <Search
                      size={11}
                      className="pointer-events-none absolute left-2 top-1/2 -translate-y-1/2 text-weak"
                    />
                    <input
                      type="search"
                      value={tableFilter}
                      onChange={(e) => setTableFilter(e.target.value)}
                      placeholder={t("db.filterTables")}
                      className="h-7 w-full rounded-md border border-edge bg-bg pl-6 pr-2 text-[11px] text-neutral-200 placeholder:text-weak focus:border-white/20 focus:outline-none"
                    />
                  </div>
                )}
                <div className="db-grid-scroll min-h-0 flex-1 overflow-y-auto">
                  {filteredTables.length === 0 ? (
                    <p className="px-2 py-3 text-[11px] text-weak">{t("db.noTables")}</p>
                  ) : (
                    <div className="space-y-0.5">
                      {filteredTables.map((tbl) => {
                        const isSelectedItem = isMongo ? activeCollection === tbl : activeTable === tbl;
                        return (
                          <div
                            key={tbl}
                            className={`group flex items-center rounded-md border-l-2 transition-colors ${
                              isSelectedItem
                                ? "border-l-accent bg-raised/90 font-medium text-neutral-100"
                                : "border-l-transparent text-neutral-400 hover:bg-raised/45 hover:text-neutral-200"
                            }`}
                          >
                            <button
                              type="button"
                              onClick={() => (isMongo ? setActiveCollection(tbl) : openTableTab(tbl, "data"))}
                              className="flex min-w-0 flex-1 items-center gap-1.5 px-2 py-1 text-left font-mono text-[11.5px]"
                            >
                              <Table2
                                size={11}
                                className={`shrink-0 ${isSelectedItem ? "text-neutral-200" : "text-weak"}`}
                              />
                              <span className="truncate">{tbl}</span>
                            </button>
                            {!isMongo && (
                              <button
                                type="button"
                                title={t("db.openInSql")}
                                onClick={() =>
                                  openNewQueryTab(`SELECT * FROM ${tbl} LIMIT 100;`, `SQL: ${tbl}`)
                                }
                                className="mr-1 hidden rounded p-0.5 text-weak hover:bg-panel hover:text-neutral-100 group-hover:inline-flex"
                              >
                                <Play size={10} />
                              </button>
                            )}
                          </div>
                        );
                      })}
                    </div>
                  )}
                </div>
              </div>
            </>
          )}
        </aside>

        {/* Right Multi-Tab Content Area */}
        <main className="flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden bg-bg">
          {error && (
            <div
              role="alert"
              className="flex items-center justify-between border-b border-danger/30 bg-danger/10 px-4 py-2 text-xs text-danger"
            >
              <span className="break-all">{error}</span>
              <button
                type="button"
                aria-label={t("common.close")}
                onClick={() => setError("")}
                className="ml-2 text-danger"
              >
                <X size={12} />
              </button>
            </div>
          )}

          {!activeConn ? (
            <div className="flex flex-1 flex-col items-center justify-center gap-3 p-8 text-center">
              <Database size={32} className="text-neutral-500" />
              <p className="text-sm font-medium text-neutral-200">{t("db.noConnections")}</p>
              <button
                type="button"
                onClick={openNewForm}
                className="flex items-center gap-1.5 rounded-md border border-edge bg-panel px-3 py-1.5 text-xs text-neutral-100 hover:bg-raised"
              >
                <Plus size={13} />
                {t("db.newConnection")}
              </button>
            </div>
          ) : dbaMode ? (
            <DatabaseDbaPanel key={activeConn.id} conn={activeConn} activeDb={activeDb} />
          ) : isRedis ? (
            <RedisBrowserView
              key={activeConn.id}
              conn={activeConn}
              mode={redisMode}
              readOnly={activeMeta.readOnly}
              env={activeMeta.env}
              onError={setError}
            />
          ) : isMongo ? (
            <MongoBrowserView
              key={activeConn.id}
              conn={activeConn}
              activeDb={activeDb}
              activeCollection={activeCollection}
              readOnly={activeMeta.readOnly}
              onError={setError}
            />
          ) : (
            <>
              <div className="flex h-8 shrink-0 items-center gap-0.5 overflow-x-auto border-b border-edge bg-sidebar px-2">
                {studioTabs.map((item) => {
                  const selected = item.id === activeTab?.id;
                  return (
                    <div
                      key={item.id}
                      className={`group flex h-6 max-w-[180px] shrink-0 items-center gap-1.5 rounded-md border px-2 text-[11px] transition-colors ${
                        selected
                          ? "border-edge bg-panel font-medium text-neutral-100"
                          : "border-transparent text-weak hover:bg-raised/60 hover:text-neutral-200"
                      }`}
                    >
                      <button
                        type="button"
                        onClick={() => {
                          if (item.id !== activeTabId && item.kind === "table") {
                            setOrderBy("");
                            setOrderDesc(false);
                            setPageOffset(0);
                            setRowQuickFilter("");
                          }
                          setActiveTabId(item.id);
                        }}
                        className="flex min-w-0 flex-1 items-center gap-1.5 truncate"
                      >
                        {item.kind === "table" ? (
                          <Table2 size={11} className="shrink-0 text-weak" />
                        ) : (
                          <Terminal size={11} className="shrink-0 text-weak" />
                        )}
                        <span className="truncate font-mono">
                          {item.kind === "table"
                            ? activeDb
                              ? `${activeDb}.${item.table}`
                              : item.table
                            : item.title}
                        </span>
                      </button>
                      {studioTabs.length > 1 && (
                        <button
                          type="button"
                          onClick={() => closeStudioTab(item.id)}
                          aria-label={t("common.close")}
                          className="rounded p-0.5 text-neutral-500 opacity-60 hover:bg-raised hover:text-neutral-100 group-hover:opacity-100"
                        >
                          <X size={10} />
                        </button>
                      )}
                    </div>
                  );
                })}
                <button
                  type="button"
                  onClick={() => openNewQueryTab("SELECT 1;")}
                  title={t("db.newQueryTab")}
                  aria-label={t("db.newQueryTab")}
                  className="ml-0.5 flex h-6 w-6 shrink-0 items-center justify-center rounded-md text-weak hover:bg-raised hover:text-neutral-100"
                >
                  <Plus size={12} />
                </button>
              </div>

              {activeTab?.kind === "query" && activeQueryTab ? (
                <SqlQueryWorkspace
                  conn={activeConn}
                  activeDb={activeDb}
                  activeTable={activeTable}
                  readOnly={activeMeta.readOnly}
                  sqlSchema={sqlSchema}
                  tabState={activeQueryTab}
                  running={queryRunning}
                  disabled={!schemaReady}
                  history={history}
                  onChangeSql={(nextSql) =>
                    setQueryStates((prev) => ({
                      ...prev,
                      [activeTab.id]: { ...activeQueryTab, sql: nextSql },
                    }))
                  }
                  onRun={(override) => void runSqlForTab(activeTab.id, override)}
                  onExplain={() => {
                    const explained = wrapExplainSql(activeQueryTab.sql, activeConn.dbType);
                    void runSqlForTab(activeTab.id, explained);
                  }}
                  onExport={(fmt, cols, rows) => void exportRows(fmt, cols, rows)}
                  hydratedTables={hydratedTableCount}
                />
              ) : activeTab?.kind === "table" ? (
                <div className="flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden">
                  {/* Table Toolbar */}
                  <div className="flex flex-wrap items-center gap-2 border-b border-edge bg-panel px-3 py-1.5 text-xs">
                    <div className="ui-segmented">
                      <button
                        type="button"
                        aria-pressed={activeTab.subView === "data"}
                        onClick={() => openTableTab(activeTab.table, "data")}
                        className="ui-segmented-item !h-6 !px-2.5 !text-[11px]"
                      >
                        {t("db.tabData")}
                      </button>
                      <button
                        type="button"
                        aria-pressed={activeTab.subView === "structure"}
                        onClick={() => openTableTab(activeTab.table, "structure")}
                        className="ui-segmented-item !h-6 !px-2.5 !text-[11px]"
                      >
                        {t("db.tabStructure")}
                      </button>
                    </div>

                    {activeTab.subView === "data" && (
                      <div className="relative w-52">
                        <Search
                          size={11}
                          className="pointer-events-none absolute left-2.5 top-1/2 -translate-y-1/2 text-weak"
                        />
                        <input
                          type="search"
                          value={rowQuickFilter}
                          onChange={(e) => setRowQuickFilter(e.target.value)}
                          placeholder={t("db.filterRows")}
                          className="h-7 w-full rounded-md border border-edge bg-bg pl-7 pr-2 text-[11px] text-neutral-200 placeholder:text-weak focus:border-white/20 focus:outline-none"
                        />
                      </div>
                    )}

                    <div className="ml-auto flex min-w-0 flex-wrap items-center justify-end gap-1.5">
                      <button
                        type="button"
                        onClick={() =>
                          openNewQueryTab(
                            `SELECT * FROM ${activeTab.table} LIMIT 100;`,
                            `SQL: ${activeTab.table}`,
                          )
                        }
                        className="ui-btn ui-btn-ghost ui-btn-sm"
                      >
                        <Code2 size={11} aria-hidden="true" />
                        {t("db.openInSql")}
                      </button>
                      {activeTab.subView === "data" && (
                        <>
                          <button
                            type="button"
                            disabled={activeMeta.readOnly || structure.length === 0}
                            title={activeMeta.readOnly ? t("db.readOnlyBlocked") : t("db.addRow")}
                            onClick={() =>
                              setRowModal({
                                mode: "insert",
                                initialValues: Object.fromEntries(
                                  structure.map((c) => [c.name, c.nullable ? null : ""]),
                                ),
                              })
                            }
                            className="ui-btn ui-btn-secondary ui-btn-sm"
                          >
                            <Plus size={11} />
                            {t("db.addRow")}
                          </button>
                          {tablePage && (
                            <ExportMenu
                              onExport={(format) =>
                                void exportRows(
                                  format,
                                  tablePage.columns.map((column) => column.name),
                                  filteredTableRows,
                                )
                              }
                            />
                          )}
                          <button
                            type="button"
                            disabled={loading}
                            aria-label={t("common.refresh")}
                            title={t("common.refresh")}
                            onClick={() =>
                              void loadTableData(
                                activeConn.id,
                                activeTab.table,
                                activeDb,
                                pageOffset,
                                orderBy,
                                orderDesc,
                              )
                            }
                            className="ui-icon-btn ui-icon-btn-sm"
                          >
                            <RefreshCw
                              size={11}
                              className={loading ? "animate-spin" : ""}
                              aria-hidden="true"
                            />
                          </button>
                        </>
                      )}
                    </div>
                  </div>

                  {activeTab.subView === "structure" ? (
                    <div className="db-grid-scroll min-h-0 min-w-0 flex-1 overflow-auto p-4 space-y-4">
                      <table className="w-full border-collapse text-left text-xs">
                        <thead>
                          <tr className="border-b border-edge text-weak">
                            <th className="px-3 py-2 font-medium">{t("db.colName")}</th>
                            <th className="px-3 py-2 font-medium">{t("db.colType")}</th>
                            <th className="px-3 py-2 font-medium">{t("db.colNullable")}</th>
                            <th className="px-3 py-2 font-medium">{t("db.colKey")}</th>
                            <th className="px-3 py-2 font-medium">{t("db.colDefault")}</th>
                            <th className="px-3 py-2 font-medium">{t("db.colExtra")}</th>
                          </tr>
                        </thead>
                        <tbody>
                          {structure.map((col) => (
                            <tr key={col.name} className="border-b border-edge/50 hover:bg-panel/60">
                              <td className="px-3 py-1.5 font-mono text-neutral-100">{col.name}</td>
                              <td className="px-3 py-1.5 font-mono text-neutral-300">
                                {col.dataType || "—"}
                              </td>
                              <td className="px-3 py-1.5 text-weak">{col.nullable ? "YES" : "NO"}</td>
                              <td className="px-3 py-1.5">
                                {col.primaryKey ? (
                                  <span className="rounded bg-ok/15 px-1.5 py-0.5 font-mono text-[10px] text-ok">
                                    PK
                                  </span>
                                ) : (
                                  "—"
                                )}
                              </td>
                              <td className="px-3 py-1.5 font-mono text-weak">{col.defaultValue ?? "—"}</td>
                              <td className="px-3 py-1.5 text-weak">{col.extra || "—"}</td>
                            </tr>
                          ))}
                        </tbody>
                      </table>

                      {ddlPreview && (
                        <div className="rounded-lg border border-edge bg-panel p-3">
                          <div className="mb-2 text-[11px] font-medium text-weak">{t("db.ddlPreview")}</div>
                          <pre className="overflow-x-auto font-mono text-[11px] leading-relaxed text-neutral-200 select-text">
                            {ddlPreview}
                          </pre>
                        </div>
                      )}
                    </div>
                  ) : (
                    <div className="flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden">
                      <div
                        ref={dataVirtual.containerRef}
                        onScroll={dataVirtual.onScroll}
                        className="db-grid-scroll relative min-h-0 min-w-0 flex-1 overflow-auto"
                      >
                        {tablePage && tablePage.columns.length > 0 ? (
                          <div className="flex min-h-full flex-col">
                            <table className="w-max min-w-full border-separate border-spacing-0 text-left font-mono text-[11px]">
                              <thead className="sticky top-0 z-10 bg-sidebar text-neutral-300">
                                <tr>
                                  <th className="sticky left-0 z-20 w-10 border-b border-r border-edge bg-sidebar px-2 py-1.5 text-right text-[10px] font-normal text-neutral-500">
                                    #
                                  </th>
                                  {tablePage.columns.map((col) => (
                                    <th
                                      key={col.name}
                                      onClick={() => {
                                        if (orderBy === col.name) setOrderDesc((d) => !d);
                                        else {
                                          setOrderBy(col.name);
                                          setOrderDesc(false);
                                        }
                                      }}
                                      className="cursor-pointer select-none whitespace-nowrap border-b border-r border-edge bg-sidebar px-2.5 py-1.5 font-medium hover:bg-raised/60 hover:text-neutral-100"
                                    >
                                      <div className="flex items-center gap-1">
                                        <span>{col.name}</span>
                                        {col.primaryKey && (
                                          <span className="rounded bg-ok/15 px-1 py-0.2 text-[9px] text-ok">
                                            PK
                                          </span>
                                        )}
                                        {orderBy === col.name && (
                                          <span className="text-accent">{orderDesc ? "↓" : "↑"}</span>
                                        )}
                                      </div>
                                      {col.dataType && (
                                        <div className="text-[9.5px] font-normal text-neutral-500">
                                          {col.dataType}
                                        </div>
                                      )}
                                    </th>
                                  ))}
                                  <th className="sticky right-0 z-20 w-16 border-b border-l border-edge bg-sidebar px-2 py-1.5" />
                                </tr>
                              </thead>
                              <tbody>
                                {dataVirtual.topSpacerPx > 0 && (
                                  <tr aria-hidden="true">
                                    <td
                                      colSpan={tablePage.columns.length + 2}
                                      style={{ height: dataVirtual.topSpacerPx, padding: 0 }}
                                    />
                                  </tr>
                                )}
                                {filteredTableRows
                                  .slice(dataVirtual.startIndex, dataVirtual.endIndex)
                                  .map((row, idx) => {
                                    const rIdx = dataVirtual.startIndex + idx;
                                    return (
                                      <tr key={rIdx} className="even:bg-panel/25 hover:bg-white/[0.04]">
                                        <td className="sticky left-0 border-b border-r border-edge/50 bg-sidebar/80 px-2 py-1 text-right text-[10px] tabular-nums text-neutral-500">
                                          {pageOffset + rIdx + 1}
                                        </td>
                                        {row.map((val, cIdx) => (
                                          <td
                                            key={cIdx}
                                            className="max-w-xs truncate border-b border-r border-edge/45 px-2.5 py-1 text-neutral-200"
                                            title={val ?? "NULL"}
                                            onDoubleClick={() => {
                                              if (val !== null) {
                                                void navigator.clipboard?.writeText(val);
                                                pushToast("success", t("db.copiedCell"));
                                              }
                                            }}
                                          >
                                            {val === null ? (
                                              <span className="rounded bg-white/[0.04] px-1 py-0.2 italic text-neutral-500">
                                                NULL
                                              </span>
                                            ) : (
                                              val
                                            )}
                                          </td>
                                        ))}
                                        <td className="sticky right-0 border-b border-l border-edge/50 bg-bg/95 px-2 py-1">
                                          <div className="flex items-center gap-2">
                                            <button
                                              type="button"
                                              disabled={activeMeta.readOnly}
                                              title={
                                                activeMeta.readOnly
                                                  ? t("db.readOnlyBlocked")
                                                  : t("db.editRow")
                                              }
                                              onClick={() => {
                                                const pk = extractPk(row);
                                                if (!pk) {
                                                  pushToast("error", t("db.pkRequired"));
                                                  return;
                                                }
                                                setRowModal({
                                                  mode: "edit",
                                                  pkValues: pk,
                                                  initialValues: Object.fromEntries(
                                                    structure.map((c, i) => [c.name, row[i] ?? null]),
                                                  ),
                                                });
                                              }}
                                              className="rounded p-0.5 text-weak hover:bg-raised hover:text-neutral-100 disabled:opacity-30"
                                            >
                                              <Pencil size={11} />
                                            </button>
                                            <button
                                              type="button"
                                              disabled={activeMeta.readOnly}
                                              title={
                                                activeMeta.readOnly
                                                  ? t("db.readOnlyBlocked")
                                                  : t("db.deleteRow")
                                              }
                                              onClick={() => void handleDeleteRow(row)}
                                              className="rounded p-0.5 text-weak hover:bg-raised hover:text-danger disabled:opacity-30"
                                            >
                                              <Trash2 size={11} />
                                            </button>
                                          </div>
                                        </td>
                                      </tr>
                                    );
                                  })}
                                {dataVirtual.bottomSpacerPx > 0 && (
                                  <tr aria-hidden="true">
                                    <td
                                      colSpan={tablePage.columns.length + 2}
                                      style={{ height: dataVirtual.bottomSpacerPx, padding: 0 }}
                                    />
                                  </tr>
                                )}
                              </tbody>
                            </table>

                            {filteredTableRows.length === 0 && (
                              <div className="flex flex-1 flex-col items-center justify-center gap-2.5 px-6 py-14 text-center">
                                <div className="flex h-10 w-10 items-center justify-center rounded-xl border border-edge bg-panel text-weak">
                                  <Table2 size={18} aria-hidden="true" />
                                </div>
                                <p className="text-xs font-medium text-neutral-300">
                                  {rowQuickFilter.trim() ? t("db.emptyFilterHint") : t("db.emptyTableHint")}
                                </p>
                                <div className="flex flex-wrap items-center justify-center gap-2">
                                  {rowQuickFilter.trim() ? (
                                    <button
                                      type="button"
                                      onClick={() => setRowQuickFilter("")}
                                      className="ui-btn ui-btn-secondary ui-btn-sm"
                                    >
                                      {t("db.clearFilter")}
                                    </button>
                                  ) : (
                                    <>
                                      {!activeMeta.readOnly && structure.length > 0 && (
                                        <button
                                          type="button"
                                          onClick={() =>
                                            setRowModal({
                                              mode: "insert",
                                              initialValues: Object.fromEntries(
                                                structure.map((c) => [c.name, c.nullable ? null : ""]),
                                              ),
                                            })
                                          }
                                          className="ui-btn ui-btn-primary ui-btn-sm"
                                        >
                                          <Plus size={11} />
                                          {t("db.addRow")}
                                        </button>
                                      )}
                                      <button
                                        type="button"
                                        onClick={() =>
                                          openNewQueryTab(
                                            `SELECT * FROM ${activeTab.table} LIMIT 100;`,
                                            `SQL: ${activeTab.table}`,
                                          )
                                        }
                                        className="ui-btn ui-btn-secondary ui-btn-sm"
                                      >
                                        <Code2 size={11} />
                                        {t("db.openInSql")}
                                      </button>
                                    </>
                                  )}
                                </div>
                              </div>
                            )}
                          </div>
                        ) : (
                          <div className="flex h-full flex-col items-center justify-center gap-2 px-6 text-center text-xs text-weak">
                            {loading ? (
                              <span>{t("db.running")}</span>
                            ) : error ? (
                              <button
                                type="button"
                                className="ui-btn ui-btn-secondary"
                                onClick={() =>
                                  void loadTableData(
                                    activeConn.id,
                                    activeTable,
                                    activeDb,
                                    pageOffset,
                                    orderBy,
                                    orderDesc,
                                  )
                                }
                              >
                                {t("common.refresh")}
                              </button>
                            ) : (
                              <span>{tables.length > 0 ? t("db.selectTableHint") : t("db.noTables")}</span>
                            )}
                          </div>
                        )}
                      </div>

                      <div className="flex h-8 shrink-0 items-center justify-between gap-2 border-t border-edge bg-sidebar px-3 text-[11px] text-weak">
                        <div className="flex min-w-0 items-center gap-2 font-mono tabular-nums">
                          {tablePage ? (
                            <span className="truncate">
                              {t("db.rowsTotal", {
                                total: tablePage.totalRows,
                                page: currentPage,
                                pages: totalPages,
                                ms: tablePage.elapsedMs,
                              })}
                            </span>
                          ) : (
                            <span className="truncate">
                              {activeDb ? `${activeDb}.${activeTab.table}` : activeTab.table}
                            </span>
                          )}
                        </div>
                        <div className="flex shrink-0 items-center gap-1">
                          <button
                            type="button"
                            aria-label={t("common.previous")}
                            disabled={pageOffset === 0 || loading}
                            onClick={() => setPageOffset((o) => Math.max(0, o - pageLimit))}
                            className="inline-flex h-6 items-center rounded border border-edge bg-panel px-2 text-[11px] text-neutral-200 hover:bg-raised disabled:opacity-40"
                          >
                            ←
                          </button>
                          <span className="px-1.5 font-mono text-[10.5px] tabular-nums text-neutral-300">
                            {currentPage} / {totalPages}
                          </span>
                          <button
                            type="button"
                            aria-label={t("common.next")}
                            disabled={!tablePage || pageOffset + pageLimit >= tablePage.totalRows || loading}
                            onClick={() => setPageOffset((o) => o + pageLimit)}
                            className="inline-flex h-6 items-center rounded border border-edge bg-panel px-2 text-[11px] text-neutral-200 hover:bg-raised disabled:opacity-40"
                          >
                            →
                          </button>
                        </div>
                      </div>
                    </div>
                  )}
                </div>
              ) : null}
            </>
          )}
        </main>
      </div>

      {connModal.open && (
        <DatabaseConnectionModal
          editing={connModal.editing}
          sshHosts={sshHosts}
          onSave={saveConnection}
          onClose={() => setConnModal({ open: false, editing: null })}
        />
      )}

      {rowModal && (
        <DatabaseRowModal
          tableName={activeTable}
          columns={structure}
          modal={rowModal}
          onSubmit={handleSaveRowModal}
          onClose={() => setRowModal(null)}
        />
      )}

      {ddlModalOpen && activeConn && !isRedis && !isMongo && (
        <DatabaseDdlModal
          dbType={activeConn.dbType}
          activeTable={activeTable}
          readOnly={activeMeta.readOnly}
          onExecuteDdl={async (ddl) => {
            await ultimateParityIpc.sqlExecuteQuery(activeConn.id, ddl, activeDb || undefined);
            void loadSchemaForConnection(activeConn, activeDb || undefined);
          }}
          onOpenInSql={(ddl) => openNewQueryTab(ddl, "DDL")}
          onClose={() => setDdlModalOpen(false)}
        />
      )}

      {pendingConfirm && (
        <ConfirmDialog
          title={pendingConfirm.title}
          message={pendingConfirm.message}
          confirmLabel={pendingConfirm.confirmLabel}
          danger={pendingConfirm.danger}
          onConfirm={pendingConfirm.onConfirm}
          onCancel={() => setPendingConfirm(null)}
        />
      )}
    </div>
  );
}
