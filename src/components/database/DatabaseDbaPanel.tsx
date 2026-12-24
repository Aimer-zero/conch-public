import { useCallback, useEffect, useRef, useState } from "react";
import { Activity, Bot, RefreshCw, Skull } from "lucide-react";
import { askAi } from "../../lib/agent/askAi";
import { useI18n } from "../../lib/i18n";
import {
  ultimateParityIpc,
  type DbConnectionRecord,
  type DbaInspectResult,
} from "../../lib/ultimateParityIpc";
import { useToastStore } from "../../stores/toast";
import { ConfirmDialog } from "../ConfirmDialog";

interface Props {
  conn: DbConnectionRecord;
  activeDb?: string;
}

export function DatabaseDbaPanel({ conn, activeDb }: Props) {
  const { t, locale } = useI18n();
  const pushToast = useToastStore((s) => s.push);

  const isRedis = conn.dbType === "redis";
  const isSqlite = conn.dbType === "sqlite";

  const sections = isRedis
    ? [
        { id: "redis_info", label: t("db.dbaRedisInfo") },
        { id: "redis_slowlog", label: t("db.dbaRedisSlowlog") },
        { id: "redis_bigkeys", label: t("db.dbaRedisBigkeys") },
      ]
    : isSqlite
      ? [
          { id: "overview", label: t("db.dbaOverview") },
          { id: "tables", label: t("db.dbaTables") },
        ]
      : [
          { id: "overview", label: t("db.dbaOverview") },
          { id: "sessions", label: t("db.dbaSessions") },
          { id: "locks", label: t("db.dbaLocks") },
          { id: "tables", label: t("db.dbaTables") },
          { id: "slow", label: t("db.dbaSlow") },
        ];

  const [section, setSection] = useState<string>(sections[0].id);
  const [result, setResult] = useState<DbaInspectResult | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState("");
  const [killPid, setKillPid] = useState<number | null>(null);
  const reqSeqRef = useRef(0);

  useEffect(() => {
    reqSeqRef.current += 1;
    setSection(sections[0].id);
    setResult(null);
    setError("");
    setKillPid(null);
  }, [conn.id, conn.dbType]);

  useEffect(() => {
    reqSeqRef.current += 1;
    setResult(null);
    setKillPid(null);
  }, [activeDb]);

  const loadSection = useCallback(
    async (sec: string) => {
      const seq = ++reqSeqRef.current;
      setLoading(true);
      setError("");
      try {
        const res = await ultimateParityIpc.sqlDbaInspect(conn.id, sec, activeDb || undefined);
        if (reqSeqRef.current !== seq) return;
        setResult(res);
      } catch (e) {
        if (reqSeqRef.current === seq) {
          setError(String(e));
          setResult(null);
        }
      } finally {
        if (reqSeqRef.current === seq) setLoading(false);
      }
    },
    [conn.id, activeDb],
  );

  useEffect(() => {
    void loadSection(section);
  }, [section, loadSection]);

  async function confirmKill() {
    if (killPid === null) return;
    const pid = killPid;
    setKillPid(null);
    try {
      const msg = await ultimateParityIpc.sqlKillSession(conn.id, pid, true);
      pushToast("success", msg);
      void loadSection(section);
    } catch (e) {
      pushToast("error", String(e));
    }
  }

  function handleAskAi() {
    const excerpt = result
      ? [
          `Database: ${conn.name} (${conn.dbType}, env=${conn.envTag || "untagged"})`,
          `Section: ${result.summary}`,
          `Metrics: ${result.metrics.map((m) => `${m.label}=${m.value}`).join(", ")}`,
          `Columns: ${result.columns.join(" | ")}`,
          ...result.rows.slice(0, 25).map((r) => r.map((v) => v ?? "NULL").join(" | ")),
        ].join("\n")
      : `Database: ${conn.name} (${conn.dbType}) section=${section}`;
    askAi({
      prompt:
        locale === "en"
          ? `Analyze these read-only DBA diagnostics for ${conn.name} (${section}), identify bottlenecks, lock waits, or memory/slow-query risks, and provide safe read-only findings before suggesting optimizations:`
          : `请基于以下数据库只读 DBA 诊断证据（${conn.name} / ${section}），分析潜在性能瓶颈、锁阻塞或内存/慢查询风险，先给出只读排查结论再提出安全优化建议：`,
      selection: excerpt,
    });
  }

  const canKillSession =
    !isRedis && !isSqlite && (section === "sessions" || section === "slow" || section === "locks");

  return (
    <div className="flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden">
      <div className="flex flex-wrap items-center gap-2 border-b border-edge bg-panel px-3.5 py-2">
        <Activity size={13} className="text-neutral-400" aria-hidden="true" />
        <div className="ui-segmented">
          {sections.map((s) => (
            <button
              key={s.id}
              type="button"
              aria-pressed={section === s.id}
              onClick={() => setSection(s.id)}
              className="ui-segmented-item"
            >
              {s.label}
            </button>
          ))}
        </div>
        <div className="ml-auto flex items-center gap-1.5">
          <button
            type="button"
            disabled={loading}
            onClick={() => void loadSection(section)}
            className="ui-btn ui-btn-ghost ui-btn-sm"
          >
            <RefreshCw size={11} className={loading ? "animate-spin" : ""} aria-hidden="true" />
            {t("hostOps.refresh")}
          </button>
          <button type="button" onClick={handleAskAi} className="ui-btn ui-btn-secondary ui-btn-sm">
            <Bot size={12} aria-hidden="true" />
            {t("db.askAiDba")}
          </button>
        </div>
      </div>

      {error && (
        <div className="border-b border-danger/30 bg-danger/10 px-3.5 py-2 text-xs text-danger">{error}</div>
      )}

      {result && result.metrics.length > 0 && (
        <div className="grid grid-cols-2 gap-2.5 border-b border-edge bg-sidebar/70 px-3.5 py-2.5 sm:grid-cols-3 lg:grid-cols-6">
          {result.metrics.map((m) => (
            <div key={m.label} className="ui-stat-card">
              <div className="ui-stat-label truncate">{m.label}</div>
              <div
                className={`ui-stat-value truncate ${
                  m.status === "danger"
                    ? "!text-danger"
                    : m.status === "warn"
                      ? "!text-warn"
                      : m.status === "ok"
                        ? "!text-ok"
                        : ""
                }`}
              >
                {m.value}
              </div>
            </div>
          ))}
        </div>
      )}

      <div className="db-grid-scroll min-h-0 min-w-0 flex-1 overflow-auto">
        {result && result.columns.length > 0 && result.rows.length > 0 ? (
          <table className="w-max min-w-full border-collapse text-left font-mono text-[11px]">
            <thead className="sticky top-0 z-10 bg-sidebar text-weak">
              <tr>
                {result.columns.map((c) => (
                  <th
                    key={c}
                    className="whitespace-nowrap border-b border-r border-edge px-2.5 py-1.5 font-medium"
                  >
                    {c}
                  </th>
                ))}
                {canKillSession && <th className="w-20 border-b border-edge px-2 py-1.5" />}
              </tr>
            </thead>
            <tbody>
              {result.rows.map((row, idx) => {
                const rawPid = Number(row[0] ?? "");
                return (
                  <tr key={idx} className="border-b border-edge/60 hover:bg-panel/70">
                    {row.map((val, cIdx) => (
                      <td
                        key={cIdx}
                        className="max-w-sm truncate border-r border-edge/40 px-2.5 py-1.5"
                        title={val ?? "NULL"}
                      >
                        {val === null ? <span className="italic text-neutral-500">NULL</span> : val}
                      </td>
                    ))}
                    {canKillSession && (
                      <td className="px-2 py-1">
                        {Number.isFinite(rawPid) && rawPid > 0 && (
                          <button
                            type="button"
                            onClick={() => setKillPid(rawPid)}
                            className="inline-flex items-center gap-1 rounded border border-edge px-1.5 py-0.5 text-[10px] text-weak hover:border-danger/40 hover:text-danger"
                          >
                            <Skull size={10} />
                            {t("db.killSession")}
                          </button>
                        )}
                      </td>
                    )}
                  </tr>
                );
              })}
            </tbody>
          </table>
        ) : (
          <div className="flex h-full items-center justify-center text-xs text-weak">
            {loading ? t("db.running") : t("db.noDbaData")}
          </div>
        )}
      </div>

      {killPid !== null && (
        <ConfirmDialog
          title={t("db.killSessionTitle")}
          message={t("db.killSessionMsg", { pid: killPid })}
          confirmLabel={t("db.killSession")}
          onConfirm={() => void confirmKill()}
          onCancel={() => setKillPid(null)}
        />
      )}
    </div>
  );
}
