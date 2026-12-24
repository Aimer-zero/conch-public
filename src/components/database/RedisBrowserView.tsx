/**
 * Pure Ink-Black Redis Key-Value Browser & Interactive CLI Console.
 * Supports logical DB switching (db0-db15), non-blocking cursor SCAN,
 * typed inspection & mutation (string/hash/list/set/zset/stream), TTL editing,
 * and CodeMirror 6 JSON/Redis CLI editing.
 */
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  Clock,
  Copy,
  KeyRound,
  Play,
  Plus,
  RefreshCw,
  Save,
  Search,
  Terminal,
  Trash2,
  X,
} from "lucide-react";
import { formatBytes } from "../../lib/format";
import { useI18n } from "../../lib/i18n";
import {
  ultimateParityIpc,
  type DbConnectionRecord,
  type RedisDbInfo,
  type RedisKeyDetail,
  type RedisKeySummary,
} from "../../lib/ultimateParityIpc";
import { useToastStore } from "../../stores/toast";
import { ConfirmDialog } from "../ConfirmDialog";
import { Select } from "../Select";
import { CodeEditor, supportsRichCodeEditor } from "../editor/CodeEditor";

interface Props {
  conn: DbConnectionRecord;
  mode: "browser" | "cli";
  readOnly?: boolean;
  env?: string;
  onError: (msg: string) => void;
}

const REDIS_READONLY_CMDS = new Set([
  "GET",
  "MGET",
  "STRLEN",
  "GETRANGE",
  "EXISTS",
  "TYPE",
  "TTL",
  "PTTL",
  "SCAN",
  "HSCAN",
  "SSCAN",
  "ZSCAN",
  "KEYS",
  "HGET",
  "HGETALL",
  "HMGET",
  "HKEYS",
  "HVALS",
  "HLEN",
  "HEXISTS",
  "LRANGE",
  "LLEN",
  "LINDEX",
  "SMEMBERS",
  "SCARD",
  "SISMEMBER",
  "ZRANGE",
  "ZREVRANGE",
  "ZRANGEBYSCORE",
  "ZCARD",
  "ZSCORE",
  "ZRANK",
  "XLEN",
  "XRANGE",
  "XREVRANGE",
  "XINFO",
  "PING",
  "INFO",
  "DBSIZE",
  "TIME",
  "MEMORY",
  "OBJECT",
  "CLIENT",
  "CLUSTER",
  "SLOWLOG",
  "LATENCY",
  "CONFIG",
]);

const REDIS_DESTRUCTIVE_CMDS = new Set([
  "DEL",
  "UNLINK",
  "FLUSHDB",
  "FLUSHALL",
  "RENAME",
  "RENAMENX",
  "SWAPDB",
  "SHUTDOWN",
  "DEBUG",
]);

function isRedisCliReadOnly(cmd: string): boolean {
  const parts = cmd.trim().split(/\s+/);
  const head = (parts[0] ?? "").toUpperCase();
  if (!head) return true;
  if (head === "CONFIG") return (parts[1] ?? "").toUpperCase() === "GET";
  if (head === "CLIENT") return (parts[1] ?? "").toUpperCase() === "LIST";
  if (head === "SLOWLOG")
    return (parts[1] ?? "").toUpperCase() === "GET" || (parts[1] ?? "").toUpperCase() === "LEN";
  return REDIS_READONLY_CMDS.has(head);
}

function isRedisCliDestructive(cmd: string): boolean {
  const parts = cmd.trim().split(/\s+/);
  const head = (parts[0] ?? "").toUpperCase();
  if (REDIS_DESTRUCTIVE_CMDS.has(head)) return true;
  if (head === "CONFIG" && (parts[1] ?? "").toUpperCase() === "SET") return true;
  return false;
}

const TYPE_BADGE: Record<string, string> = {
  string: "border-edge bg-raised text-neutral-200",
  hash: "border-ok/30 bg-ok/10 text-ok",
  list: "border-warn/30 bg-warn/10 text-warn",
  set: "border-edge bg-panel text-neutral-300",
  zset: "border-warn/30 bg-warn/10 text-warn",
  stream: "border-edge bg-raised text-neutral-300",
};

const TYPE_LABEL: Record<string, string> = {
  string: "STR",
  hash: "HASH",
  list: "LIST",
  set: "SET",
  zset: "ZSET",
  stream: "STRM",
};

function formatTtl(ttl: number, permanentLabel: string): string {
  if (ttl === -1) return permanentLabel;
  if (ttl < 0) return "—";
  if (ttl < 60) return `${ttl}s`;
  if (ttl < 3600) return `${Math.floor(ttl / 60)}m ${ttl % 60}s`;
  const h = Math.floor(ttl / 3600);
  const m = Math.floor((ttl % 3600) / 60);
  return `${h}h ${m}m`;
}

function looksLikeJson(raw: string): boolean {
  const s = raw.trim();
  if (!(s.startsWith("{") || s.startsWith("["))) return false;
  try {
    JSON.parse(s);
    return true;
  } catch {
    return false;
  }
}

export function RedisBrowserView({ conn, mode, readOnly = false, env, onError }: Props) {
  const { t } = useI18n();
  const pushToast = useToastStore((s) => s.push);
  const [pendingConfirm, setPendingConfirm] = useState<{
    title: string;
    message: string;
    confirmLabel: string;
    onConfirm: () => void;
  } | null>(null);
  const envPrefix = (env || conn.envTag) === "prod" ? "[PROD] " : "";

  const [dbs, setDbs] = useState<RedisDbInfo[]>([]);
  const [activeDb, setActiveDb] = useState<number>(() => {
    const raw = conn.databaseName.trim().toLowerCase().replace(/^db/, "");
    const n = Number(raw);
    return Number.isFinite(n) && n >= 0 ? n : 0;
  });
  const [pattern, setPattern] = useState("*");
  const [keys, setKeys] = useState<RedisKeySummary[]>([]);
  const [scanCursor, setScanCursor] = useState("0");
  const [scanning, setScanning] = useState(false);

  const [selectedKey, setSelectedKey] = useState<string>("");
  const [detail, setDetail] = useState<RedisKeyDetail | null>(null);
  const [loadingKey, setLoadingKey] = useState(false);

  // Value editing state
  const [stringDraft, setStringDraft] = useState("");
  const [ttlDraft, setTtlDraft] = useState("");
  const [newEntryField, setNewEntryField] = useState("");
  const [newEntryValue, setNewEntryValue] = useState("");
  const [newEntryScore, setNewEntryScore] = useState("0");
  const [saving, setSaving] = useState(false);

  // Create new key drawer
  const [createOpen, setCreateOpen] = useState(false);
  const [createKeyName, setCreateKeyName] = useState("");
  const [createKeyType, setCreateKeyType] = useState<"string" | "hash" | "list" | "set" | "zset">("string");
  const [createField, setCreateField] = useState("");
  const [createValue, setCreateValue] = useState("");
  const [createScore, setCreateScore] = useState("0");
  const [createTtl, setCreateTtl] = useState("");

  // CLI Console state
  const [cliInput, setCliInput] = useState("INFO keyspace");
  const [cliRunning, setCliRunning] = useState(false);
  const [cliHistory, setCliHistory] = useState<
    Array<{ command: string; output: string; elapsedMs: number; isError: boolean }>
  >([]);

  const dbSeqRef = useRef(0);
  const scanSeqRef = useRef(0);
  const keySeqRef = useRef(0);
  const contextEpochRef = useRef(0);
  const prevConnIdRef = useRef(conn.id);

  const loadDatabases = useCallback(async () => {
    const seq = ++dbSeqRef.current;
    const epoch = contextEpochRef.current;
    try {
      const list = await ultimateParityIpc.redisListDatabases(conn.id);
      if (dbSeqRef.current !== seq || contextEpochRef.current !== epoch) return;
      setDbs(list);
    } catch (e) {
      if (dbSeqRef.current !== seq || contextEpochRef.current !== epoch) return;
      onError(String(e));
    }
  }, [conn.id, onError]);

  const scan = useCallback(
    async (db: number, pat: string, cursor = "0", append = false) => {
      const seq = ++scanSeqRef.current;
      const epoch = contextEpochRef.current;
      setScanning(true);
      onError("");
      try {
        const page = await ultimateParityIpc.redisScanKeys(conn.id, db, cursor, pat || "*", 120);
        if (scanSeqRef.current !== seq || contextEpochRef.current !== epoch) return;
        setScanCursor(page.cursor);
        setKeys((prev) => {
          if (!append) return page.keys;
          const seen = new Set(prev.map((k) => k.key));
          return [...prev, ...page.keys.filter((k) => !seen.has(k.key))];
        });
      } catch (e) {
        if (scanSeqRef.current !== seq || contextEpochRef.current !== epoch) return;
        if (!append) setKeys([]);
        onError(String(e));
      } finally {
        if (scanSeqRef.current === seq && contextEpochRef.current === epoch) setScanning(false);
      }
    },
    [conn.id, onError],
  );

  const inspectKey = useCallback(
    async (db: number, key: string) => {
      const seq = ++keySeqRef.current;
      const epoch = contextEpochRef.current;
      setSelectedKey(key);
      setDetail(null);
      setStringDraft("");
      setTtlDraft("");
      setLoadingKey(true);
      onError("");
      try {
        const info = await ultimateParityIpc.redisGetKey(conn.id, db, key);
        if (keySeqRef.current !== seq || contextEpochRef.current !== epoch) return;
        setDetail(info);
        setStringDraft(info.stringValue ?? "");
        setTtlDraft(info.ttl >= 0 ? String(info.ttl) : "");
      } catch (e) {
        if (keySeqRef.current !== seq || contextEpochRef.current !== epoch) return;
        setDetail(null);
        setStringDraft("");
        setTtlDraft("");
        onError(String(e));
      } finally {
        if (keySeqRef.current === seq && contextEpochRef.current === epoch) setLoadingKey(false);
      }
    },
    [conn.id, onError],
  );

  useEffect(() => {
    contextEpochRef.current += 1;
    dbSeqRef.current += 1;
    scanSeqRef.current += 1;
    keySeqRef.current += 1;
    setSelectedKey("");
    setDetail(null);
    setStringDraft("");
    setTtlDraft("");
    setKeys([]);
    setScanCursor("0");
    setPendingConfirm(null);
    setCreateOpen(false);
    setSaving(false);
    setLoadingKey(false);
    if (prevConnIdRef.current !== conn.id) {
      prevConnIdRef.current = conn.id;
      setDbs([]);
      setCliHistory([]);
    }
    void loadDatabases();
    void scan(activeDb, "*", "0", false);
  }, [conn.id, activeDb, loadDatabases, scan]);

  async function saveStringValue() {
    if (!detail) return;
    if (readOnly) {
      pushToast("error", t("db.readOnlyBlocked"));
      return;
    }
    const startEpoch = contextEpochRef.current;
    const startKeySeq = keySeqRef.current;
    const targetConnId = conn.id;
    const targetDb = activeDb;
    const targetKey = detail.key;
    const draftValue = stringDraft;
    setSaving(true);
    try {
      await ultimateParityIpc.redisSetKey(targetConnId, targetDb, {
        key: targetKey,
        keyType: "string",
        action: "set",
        value: draftValue,
      });
      pushToast("success", t("redis.saved"));
      // Guard against switching logical DB / connection / selected key while save was in flight:
      // NEVER backfill db0's key/value onto db1's screen or overwrite another selected key!
      if (contextEpochRef.current !== startEpoch || keySeqRef.current !== startKeySeq) return;
      await inspectKey(targetDb, targetKey);
    } catch (e) {
      if (contextEpochRef.current === startEpoch) onError(String(e));
    } finally {
      if (contextEpochRef.current === startEpoch) setSaving(false);
    }
  }

  async function applyTtl(persist = false) {
    if (!detail) return;
    if (readOnly) {
      pushToast("error", t("db.readOnlyBlocked"));
      return;
    }
    const secs = persist ? -1 : Number(ttlDraft);
    if (!persist && (!Number.isFinite(secs) || secs < 0)) return;
    const startEpoch = contextEpochRef.current;
    const startKeySeq = keySeqRef.current;
    const targetConnId = conn.id;
    const targetDb = activeDb;
    const targetKey = detail.key;
    setSaving(true);
    try {
      await ultimateParityIpc.redisSetTtl(targetConnId, targetDb, targetKey, Math.floor(secs));
      pushToast("success", t("redis.ttlUpdated"));
      if (contextEpochRef.current !== startEpoch) return;
      if (keySeqRef.current === startKeySeq) {
        await inspectKey(targetDb, targetKey);
      }
      if (contextEpochRef.current !== startEpoch) return;
      await scan(targetDb, pattern, "0", false);
    } catch (e) {
      if (contextEpochRef.current === startEpoch) onError(String(e));
    } finally {
      if (contextEpochRef.current === startEpoch) setSaving(false);
    }
  }

  async function addEntry() {
    if (!detail) return;
    if (readOnly) {
      pushToast("error", t("db.readOnlyBlocked"));
      return;
    }
    if (detail.keyType === "hash" && !newEntryField.trim()) return;
    if (!newEntryValue.trim() && detail.keyType !== "hash") return;
    const startEpoch = contextEpochRef.current;
    const startKeySeq = keySeqRef.current;
    const targetConnId = conn.id;
    const targetDb = activeDb;
    const targetKey = detail.key;
    const targetKeyType = detail.keyType;
    setSaving(true);
    try {
      await ultimateParityIpc.redisSetKey(targetConnId, targetDb, {
        key: targetKey,
        keyType: targetKeyType,
        action: "add",
        field: newEntryField,
        value: newEntryValue,
        score: targetKeyType === "zset" ? Number(newEntryScore) || 0 : undefined,
      });
      if (contextEpochRef.current !== startEpoch || keySeqRef.current !== startKeySeq) return;
      setNewEntryField("");
      setNewEntryValue("");
      setNewEntryScore("0");
      await inspectKey(targetDb, targetKey);
    } catch (e) {
      if (contextEpochRef.current === startEpoch) onError(String(e));
    } finally {
      if (contextEpochRef.current === startEpoch) setSaving(false);
    }
  }

  function removeEntry(field: string, value: string) {
    if (!detail) return;
    if (readOnly) {
      pushToast("error", t("db.readOnlyBlocked"));
      return;
    }
    const startEpoch = contextEpochRef.current;
    const startKeySeq = keySeqRef.current;
    const targetConnId = conn.id;
    const targetDb = activeDb;
    const targetKey = detail.key;
    const targetKeyType = detail.keyType;
    setPendingConfirm({
      title: `${envPrefix}${t("common.delete")}`,
      message: `${conn.name} (db${targetDb}) · ${targetKey} (${field || value})`,
      confirmLabel: t("common.delete"),
      onConfirm: () => {
        setPendingConfirm(null);
        if (contextEpochRef.current !== startEpoch) return;
        void (async () => {
          setSaving(true);
          try {
            await ultimateParityIpc.redisSetKey(targetConnId, targetDb, {
              key: targetKey,
              keyType: targetKeyType,
              action: "remove",
              field,
              value,
            });
            if (contextEpochRef.current !== startEpoch || keySeqRef.current !== startKeySeq) return;
            await inspectKey(targetDb, targetKey);
          } catch (e) {
            if (contextEpochRef.current === startEpoch) onError(String(e));
          } finally {
            if (contextEpochRef.current === startEpoch) setSaving(false);
          }
        })();
      },
    });
  }

  function deleteKey(key: string) {
    if (readOnly) {
      pushToast("error", t("db.readOnlyBlocked"));
      return;
    }
    const startEpoch = contextEpochRef.current;
    const targetConnId = conn.id;
    const targetDb = activeDb;
    setPendingConfirm({
      title: `${envPrefix}${t("redis.deleteKey")}`,
      message: `${conn.name} (db${targetDb}) · ${key}`,
      confirmLabel: t("common.delete"),
      onConfirm: () => {
        setPendingConfirm(null);
        if (contextEpochRef.current !== startEpoch) return;
        void (async () => {
          setSaving(true);
          try {
            await ultimateParityIpc.redisDeleteKey(targetConnId, targetDb, key);
            pushToast("success", t("redis.keyDeleted"));
            if (contextEpochRef.current !== startEpoch) return;
            if (selectedKey === key) {
              setSelectedKey("");
              setDetail(null);
            }
            await scan(targetDb, pattern, "0", false);
            if (contextEpochRef.current !== startEpoch) return;
            await loadDatabases();
          } catch (e) {
            if (contextEpochRef.current === startEpoch) onError(String(e));
          } finally {
            if (contextEpochRef.current === startEpoch) setSaving(false);
          }
        })();
      },
    });
  }

  async function createNewKey() {
    if (readOnly) {
      pushToast("error", t("db.readOnlyBlocked"));
      return;
    }
    if (!createKeyName.trim()) return;
    const startEpoch = contextEpochRef.current;
    const targetConnId = conn.id;
    const targetDb = activeDb;
    const created = createKeyName.trim();
    setSaving(true);
    try {
      const ttl = createTtl.trim() ? Number(createTtl) : undefined;
      await ultimateParityIpc.redisSetKey(targetConnId, targetDb, {
        key: created,
        keyType: createKeyType,
        action: "set",
        field: createField,
        value: createValue,
        score: createKeyType === "zset" ? Number(createScore) || 0 : undefined,
        ttl: ttl && Number.isFinite(ttl) && ttl > 0 ? Math.floor(ttl) : undefined,
      });
      pushToast("success", t("redis.saved"));
      if (contextEpochRef.current !== startEpoch) return;
      setCreateOpen(false);
      setCreateKeyName("");
      setCreateField("");
      setCreateValue("");
      setCreateTtl("");
      await scan(targetDb, pattern, "0", false);
      if (contextEpochRef.current !== startEpoch) return;
      await inspectKey(targetDb, created);
      if (contextEpochRef.current !== startEpoch) return;
      await loadDatabases();
    } catch (e) {
      if (contextEpochRef.current === startEpoch) onError(String(e));
    } finally {
      if (contextEpochRef.current === startEpoch) setSaving(false);
    }
  }

  async function executeCliCommand(
    cmd: string,
    targetConnId = conn.id,
    targetDb = activeDb,
    startEpoch = contextEpochRef.current,
  ) {
    setCliRunning(true);
    onError("");
    try {
      const res = await ultimateParityIpc.redisExecuteCommand(targetConnId, targetDb, cmd);
      if (contextEpochRef.current !== startEpoch) return;
      setCliHistory((prev) => [{ command: cmd, ...res }, ...prev].slice(0, 60));
    } catch (e) {
      if (contextEpochRef.current !== startEpoch) return;
      setCliHistory((prev) => [{ command: cmd, output: String(e), elapsedMs: 0, isError: true }, ...prev]);
    } finally {
      if (contextEpochRef.current === startEpoch) setCliRunning(false);
    }
  }

  async function runCliCommand() {
    const cmd = cliInput.trim();
    if (!cmd || cliRunning) return;
    if (readOnly && !isRedisCliReadOnly(cmd)) {
      onError(t("db.readOnlyBlocked"));
      pushToast("error", t("db.readOnlyBlocked"));
      return;
    }
    const startEpoch = contextEpochRef.current;
    const targetConnId = conn.id;
    const targetDb = activeDb;
    if (isRedisCliDestructive(cmd)) {
      setPendingConfirm({
        title: `${envPrefix}${conn.name} (db${targetDb})`,
        message: cmd,
        confirmLabel: t("redis.runCommand"),
        onConfirm: () => {
          setPendingConfirm(null);
          if (contextEpochRef.current !== startEpoch) return;
          void executeCliCommand(cmd, targetConnId, targetDb, startEpoch);
        },
      });
      return;
    }
    await executeCliCommand(cmd, targetConnId, targetDb, startEpoch);
  }

  const stringIsJson = useMemo(() => looksLikeJson(stringDraft), [stringDraft]);

  if (mode === "cli") {
    return (
      <div className="flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden">
        <div className="flex flex-col border-b border-edge bg-panel p-3">
          <div className="mb-2 flex items-center justify-between text-xs">
            <span className="font-mono text-weak">
              redis://{conn.host}:{conn.port}/db{activeDb}
            </span>
            <Select
              aria-label={t("redis.dbSelect")}
              className="w-40"
              value={String(activeDb)}
              options={(dbs.length ? dbs : [{ index: 0, label: "db0", keys: 0, expires: 0 }]).map((d) => ({
                value: String(d.index),
                label: `${d.label} (${d.keys})`,
              }))}
              onValueChange={(v) => setActiveDb(Number(v) || 0)}
            />
          </div>
          {supportsRichCodeEditor() ? (
            <div className="h-24 w-full overflow-hidden rounded-md border border-edge">
              <CodeEditor
                value={cliInput}
                onChange={setCliInput}
                language="redis"
                ariaLabel={t("redis.cli")}
                placeholder={t("redis.cliPlaceholder")}
                showFoldGutter={false}
                onSubmitModEnter={() => void runCliCommand()}
                className="h-full w-full"
              />
            </div>
          ) : (
            <textarea
              aria-label={t("redis.cli")}
              value={cliInput}
              onChange={(e) => setCliInput(e.target.value)}
              onKeyDown={(e) => {
                if ((e.metaKey || e.ctrlKey) && e.key === "Enter") {
                  e.preventDefault();
                  void runCliCommand();
                }
              }}
              rows={3}
              placeholder={t("redis.cliPlaceholder")}
              className="w-full rounded-md border border-edge bg-bg p-2 font-mono text-xs text-neutral-100"
            />
          )}
          <div className="mt-2 flex items-center gap-2">
            <button
              type="button"
              disabled={cliRunning}
              onClick={() => void runCliCommand()}
              className="flex items-center gap-1.5 rounded-md border border-edge bg-raised px-3 py-1 text-xs font-medium text-neutral-100 hover:bg-neutral-700/60 disabled:opacity-50"
            >
              <Play size={12} />
              {cliRunning ? t("db.running") : t("redis.runCommand")}
            </button>
            <span className="text-[11px] text-weak">⌘/Ctrl + Enter</span>
          </div>
        </div>
        <div className="min-h-0 flex-1 space-y-2 overflow-y-auto p-3 font-mono text-xs">
          {cliHistory.length === 0 ? (
            <div className="flex h-full items-center justify-center text-weak">
              <Terminal size={14} className="mr-1.5" />
              {t("redis.cliPlaceholder")}
            </div>
          ) : (
            cliHistory.map((item, idx) => (
              <div key={idx} className="rounded-lg border border-edge bg-panel p-2.5">
                <div className="mb-1 flex items-center justify-between text-[11px] text-weak">
                  <span className="font-semibold text-neutral-100">&gt; {item.command}</span>
                  <span>{item.elapsedMs} ms</span>
                </div>
                <pre
                  className={`max-h-72 overflow-auto whitespace-pre-wrap break-all text-[11px] ${
                    item.isError ? "text-danger" : "text-neutral-300"
                  }`}
                >
                  {item.output}
                </pre>
              </div>
            ))
          )}
        </div>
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

  return (
    <div className="flex min-h-0 min-w-0 flex-1 overflow-hidden">
      {/* Middle Key Scanner Column */}
      <div className="flex min-h-0 w-72 shrink-0 flex-col overflow-hidden border-r border-edge bg-sidebar/60">
        <div className="space-y-2 border-b border-edge p-2.5">
          <div className="flex items-center gap-1.5">
            <Select
              aria-label={t("redis.dbSelect")}
              className="flex-1"
              value={String(activeDb)}
              options={(dbs.length ? dbs : [{ index: 0, label: "db0", keys: 0, expires: 0 }]).map((d) => ({
                value: String(d.index),
                label: `${d.label} (${d.keys})`,
              }))}
              onValueChange={(v) => setActiveDb(Number(v) || 0)}
            />
            <button
              type="button"
              onClick={() => setCreateOpen((v) => !v)}
              title={t("redis.newKey")}
              className="toolbar-button"
            >
              <Plus size={12} />
            </button>
            <button
              type="button"
              onClick={() => void scan(activeDb, pattern, "0", false)}
              title={t("common.refresh")}
              className="toolbar-button"
            >
              <RefreshCw size={12} className={scanning ? "animate-spin" : ""} />
            </button>
          </div>
          <form
            onSubmit={(e) => {
              e.preventDefault();
              void scan(activeDb, pattern, "0", false);
            }}
            className="flex items-center gap-1 rounded-md border border-edge bg-bg px-2 py-1"
          >
            <Search size={12} className="shrink-0 text-weak" />
            <input
              aria-label={t("redis.patternPlaceholder")}
              value={pattern}
              onChange={(e) => setPattern(e.target.value)}
              placeholder={t("redis.patternPlaceholder")}
              className="w-full bg-transparent font-mono text-[11px] text-neutral-100 outline-none"
            />
          </form>
        </div>

        {createOpen && (
          <div className="space-y-2 border-b border-edge bg-panel p-2.5 text-[11px]">
            <div className="flex items-center justify-between font-medium text-neutral-100">
              <span>{t("redis.newKey")}</span>
              <button
                type="button"
                onClick={() => setCreateOpen(false)}
                className="text-weak hover:text-neutral-100"
              >
                <X size={12} />
              </button>
            </div>
            <input
              value={createKeyName}
              onChange={(e) => setCreateKeyName(e.target.value)}
              placeholder="namespace:key"
              className="w-full rounded border border-edge bg-bg px-2 py-1 font-mono text-neutral-100"
            />
            <div className="grid grid-cols-2 gap-1.5">
              <Select
                aria-label={t("db.type")}
                value={createKeyType}
                options={[
                  { value: "string", label: "string" },
                  { value: "hash", label: "hash" },
                  { value: "list", label: "list" },
                  { value: "set", label: "set" },
                  { value: "zset", label: "zset" },
                ]}
                onValueChange={(v) => setCreateKeyType(v as typeof createKeyType)}
              />
              <input
                type="number"
                value={createTtl}
                onChange={(e) => setCreateTtl(e.target.value)}
                placeholder="TTL (s)"
                className="rounded border border-edge bg-bg px-2 py-1 font-mono text-neutral-100"
              />
            </div>
            {createKeyType === "hash" && (
              <input
                value={createField}
                onChange={(e) => setCreateField(e.target.value)}
                placeholder={t("redis.field")}
                className="w-full rounded border border-edge bg-bg px-2 py-1 font-mono text-neutral-100"
              />
            )}
            {createKeyType === "zset" && (
              <input
                type="number"
                step="any"
                value={createScore}
                onChange={(e) => setCreateScore(e.target.value)}
                placeholder={t("redis.score")}
                className="w-full rounded border border-edge bg-bg px-2 py-1 font-mono text-neutral-100"
              />
            )}
            <textarea
              rows={2}
              value={createValue}
              onChange={(e) => setCreateValue(e.target.value)}
              placeholder={t("redis.value")}
              className="w-full rounded border border-edge bg-bg px-2 py-1 font-mono text-neutral-100"
            />
            <button
              type="button"
              disabled={saving || !createKeyName.trim()}
              onClick={() => void createNewKey()}
              className="w-full rounded bg-raised py-1 font-medium text-neutral-100 hover:bg-neutral-700/60 disabled:opacity-40"
            >
              {t("common.save")}
            </button>
          </div>
        )}

        <div className="min-h-0 flex-1 overflow-y-auto p-1.5">
          {keys.length === 0 ? (
            <p className="py-6 text-center text-[11px] text-weak">
              {scanning ? t("db.running") : t("redis.noKeys")}
            </p>
          ) : (
            <div className="space-y-0.5">
              {keys.map((item) => (
                <button
                  key={item.key}
                  type="button"
                  onClick={() => void inspectKey(activeDb, item.key)}
                  className={`flex w-full items-center gap-1.5 rounded px-2 py-1.5 text-left font-mono text-[11px] transition-colors ${
                    selectedKey === item.key
                      ? "bg-raised text-neutral-100"
                      : "text-neutral-400 hover:bg-raised/40 hover:text-neutral-200"
                  }`}
                >
                  <span
                    className={`shrink-0 rounded border px-1 py-0.5 text-[9px] uppercase ${
                      TYPE_BADGE[item.keyType] ?? "border-edge bg-panel text-weak"
                    }`}
                  >
                    {TYPE_LABEL[item.keyType] ?? item.keyType.slice(0, 4).toUpperCase()}
                  </span>
                  <span className="min-w-0 flex-1 truncate" title={item.key}>
                    {item.key}
                  </span>
                  {item.ttl >= 0 && (
                    <span className="shrink-0 text-[9px] text-warn">
                      {formatTtl(item.ttl, t("redis.permanent"))}
                    </span>
                  )}
                </button>
              ))}
              {scanCursor !== "0" && (
                <button
                  type="button"
                  disabled={scanning}
                  onClick={() => void scan(activeDb, pattern, scanCursor, true)}
                  className="mt-1 w-full rounded border border-edge bg-panel py-1 text-[11px] text-weak hover:bg-raised hover:text-neutral-100"
                >
                  {t("redis.loadMore")}
                </button>
              )}
            </div>
          )}
        </div>
      </div>

      {/* Right Key Detail & Value Editor */}
      <div className="flex min-h-0 min-w-0 flex-1 flex-col bg-bg">
        {!detail ? (
          <div className="flex flex-1 flex-col items-center justify-center gap-2 text-xs text-weak">
            <KeyRound size={24} className="text-neutral-500" />
            <span>{loadingKey ? t("db.running") : t("redis.selectKeyHint")}</span>
          </div>
        ) : (
          <>
            <div className="flex flex-wrap items-center gap-2 border-b border-edge bg-panel px-3 py-2 text-xs">
              <span
                className={`rounded border px-1.5 py-0.5 font-mono text-[10px] uppercase ${
                  TYPE_BADGE[detail.keyType] ?? "border-edge text-weak"
                }`}
              >
                {detail.keyType}
              </span>
              <span
                className="min-w-0 flex-1 truncate font-mono font-medium text-neutral-100"
                title={detail.key}
              >
                {detail.key}
              </span>
              <span className="font-mono text-[11px] text-weak">
                {detail.keyType === "string" ? formatBytes(detail.size) : `${detail.size} items`}
                {detail.memoryBytes != null ? ` · ${formatBytes(detail.memoryBytes)}` : ""}
              </span>
              <div className="flex items-center gap-1">
                <Clock size={11} className="text-weak" />
                <input
                  type="number"
                  value={ttlDraft}
                  onChange={(e) => setTtlDraft(e.target.value)}
                  placeholder={t("redis.permanent")}
                  aria-label="TTL"
                  className="w-20 rounded border border-edge bg-bg px-1.5 py-0.5 font-mono text-[11px] text-neutral-100"
                />
                <button
                  type="button"
                  disabled={saving}
                  onClick={() => void applyTtl(false)}
                  className="toolbar-button text-[11px]"
                >
                  TTL
                </button>
                {detail.ttl >= 0 && (
                  <button
                    type="button"
                    disabled={saving || readOnly}
                    onClick={() => void applyTtl(true)}
                    className="toolbar-button text-[11px] disabled:opacity-40"
                  >
                    PERSIST
                  </button>
                )}
                <button
                  type="button"
                  onClick={() => {
                    void navigator.clipboard?.writeText(detail.key).catch(() => {});
                    pushToast("success", t("common.copied"));
                  }}
                  className="toolbar-button text-[11px]"
                  title={t("common.copy")}
                >
                  <Copy size={11} />
                </button>
                <button
                  type="button"
                  disabled={saving || readOnly}
                  onClick={() => deleteKey(detail.key)}
                  className="toolbar-button text-[11px] text-danger disabled:opacity-40"
                  title={readOnly ? t("db.readOnlyBlocked") : t("redis.deleteKey")}
                >
                  <Trash2 size={11} />
                </button>
              </div>
            </div>

            {detail.keyType === "string" ? (
              <div className="flex min-h-0 flex-1 flex-col p-3">
                <div className="mb-2 flex items-center justify-between text-[11px]">
                  <span className="text-weak">
                    {stringIsJson ? "JSON" : "TEXT"} · {detail.elapsedMs} ms
                  </span>
                  <div className="flex items-center gap-1.5">
                    {stringIsJson && (
                      <button
                        type="button"
                        onClick={() => {
                          try {
                            setStringDraft(JSON.stringify(JSON.parse(stringDraft), null, 2));
                          } catch {}
                        }}
                        className="toolbar-button text-[11px]"
                      >
                        {t("redis.formatJson")}
                      </button>
                    )}
                    <button
                      type="button"
                      disabled={saving || readOnly}
                      onClick={() => void saveStringValue()}
                      className="flex items-center gap-1 rounded-md border border-edge bg-raised px-2.5 py-1 text-[11px] font-medium text-neutral-100 hover:bg-neutral-700/60 disabled:opacity-40"
                    >
                      <Save size={11} />
                      {t("common.save")}
                    </button>
                  </div>
                </div>
                {supportsRichCodeEditor() ? (
                  <div className="min-h-0 flex-1 overflow-hidden rounded-md border border-edge">
                    <CodeEditor
                      value={stringDraft}
                      onChange={setStringDraft}
                      language={stringIsJson ? "json" : "plain"}
                      ariaLabel={t("redis.value")}
                      onSaveModS={() => void saveStringValue()}
                      lineWrapping
                      className="h-full w-full"
                    />
                  </div>
                ) : (
                  <textarea
                    aria-label={t("redis.value")}
                    value={stringDraft}
                    onChange={(e) => setStringDraft(e.target.value)}
                    className="min-h-0 flex-1 rounded-md border border-edge bg-panel p-2.5 font-mono text-xs text-neutral-100"
                  />
                )}
              </div>
            ) : (
              <div className="flex min-h-0 flex-1 flex-col">
                {detail.keyType !== "stream" && (
                  <div className="flex flex-wrap items-center gap-1.5 border-b border-edge bg-panel/60 px-3 py-2 text-xs">
                    {detail.keyType === "hash" && (
                      <input
                        value={newEntryField}
                        onChange={(e) => setNewEntryField(e.target.value)}
                        placeholder={t("redis.field")}
                        className="w-40 rounded border border-edge bg-bg px-2 py-1 font-mono text-[11px] text-neutral-100"
                      />
                    )}
                    {detail.keyType === "zset" && (
                      <input
                        type="number"
                        step="any"
                        value={newEntryScore}
                        onChange={(e) => setNewEntryScore(e.target.value)}
                        placeholder={t("redis.score")}
                        className="w-24 rounded border border-edge bg-bg px-2 py-1 font-mono text-[11px] text-neutral-100"
                      />
                    )}
                    <input
                      value={newEntryValue}
                      onChange={(e) => setNewEntryValue(e.target.value)}
                      placeholder={t("redis.value")}
                      className="min-w-44 flex-1 rounded border border-edge bg-bg px-2 py-1 font-mono text-[11px] text-neutral-100"
                    />
                    <button
                      type="button"
                      disabled={saving || readOnly}
                      onClick={() => void addEntry()}
                      className="flex items-center gap-1 rounded border border-edge bg-raised px-2.5 py-1 text-[11px] text-neutral-100 hover:bg-neutral-700/60 disabled:opacity-40"
                    >
                      <Plus size={11} />
                      {t("redis.addEntry")}
                    </button>
                  </div>
                )}
                <div className="min-h-0 flex-1 overflow-auto">
                  <table className="w-full border-collapse text-left font-mono text-[11px]">
                    <thead className="sticky top-0 bg-sidebar text-weak">
                      <tr>
                        <th className="w-44 border-b border-r border-edge px-2.5 py-1.5 font-medium">
                          {detail.keyType === "hash"
                            ? t("redis.field")
                            : detail.keyType === "stream"
                              ? "ID"
                              : "#"}
                        </th>
                        {detail.keyType === "zset" && (
                          <th className="w-28 border-b border-r border-edge px-2.5 py-1.5 font-medium">
                            {t("redis.score")}
                          </th>
                        )}
                        <th className="border-b border-r border-edge px-2.5 py-1.5 font-medium">
                          {t("redis.value")}
                        </th>
                        {detail.keyType !== "stream" && (
                          <th className="w-12 border-b border-edge px-2 py-1.5" />
                        )}
                      </tr>
                    </thead>
                    <tbody>
                      {detail.entries.map((entry, idx) => (
                        <tr
                          key={`${entry.field}-${idx}`}
                          className="border-b border-edge/50 hover:bg-panel/60"
                        >
                          <td className="border-r border-edge/40 px-2.5 py-1 text-neutral-300">
                            {entry.field}
                          </td>
                          {detail.keyType === "zset" && (
                            <td className="border-r border-edge/40 px-2.5 py-1 text-warn">
                              {entry.score ?? 0}
                            </td>
                          )}
                          <td className="break-all border-r border-edge/40 px-2.5 py-1 text-neutral-100">
                            {entry.value}
                          </td>
                          {detail.keyType !== "stream" && (
                            <td className="px-2 py-1 text-center">
                              <button
                                type="button"
                                disabled={saving || readOnly}
                                onClick={() => removeEntry(entry.field, entry.value)}
                                className="rounded p-0.5 text-weak hover:bg-raised hover:text-danger disabled:opacity-40"
                                title={readOnly ? t("db.readOnlyBlocked") : t("common.delete")}
                              >
                                <Trash2 size={11} />
                              </button>
                            </td>
                          )}
                        </tr>
                      ))}
                    </tbody>
                  </table>
                </div>
              </div>
            )}
          </>
        )}
      </div>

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
