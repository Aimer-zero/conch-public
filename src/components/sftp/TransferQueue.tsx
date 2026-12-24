import { useEffect, useMemo, useRef, useState } from "react";
import { Gauge, Pause, Play, Trash2 } from "lucide-react";
import { ipc } from "../../lib/ipc";
import { shellParityIpc } from "../../lib/shellParityIpc";
import { ultimateParityIpc } from "../../lib/ultimateParityIpc";
import { useI18n } from "../../lib/i18n";
import { Select, type SelectOption } from "../Select";
import {
  DEFAULT_TRANSFER_QUEUE_CONFIG,
  formatRateLimitKbps,
  formatTransferEta,
  transferQueueClearFinished,
  transferQueueConfigGet,
  transferQueueConfigSet,
  type TransferQueueConfig,
} from "../../lib/transferQueueIpc";
import type { TransferQueueRow } from "../../lib/types";
import { formatBytes } from "./sftpShared";
import "./TransferQueue.css";

const button =
  "inline-flex items-center justify-center gap-1 rounded-md border border-white/[0.1] bg-white/[0.04] px-2.5 py-1 text-[11px] text-neutral-200 transition-colors hover:border-white/[0.2] hover:bg-white/[0.09] hover:text-white disabled:opacity-40";
const primaryBtn =
  "inline-flex items-center justify-center gap-1 rounded-md bg-neutral-100 px-2.5 py-1 text-[11px] font-medium text-bg transition-colors hover:bg-white disabled:opacity-40";
const dangerBtn =
  "inline-flex items-center justify-center gap-1 rounded-md border border-danger/25 bg-danger/10 px-2.5 py-1 text-[11px] text-danger transition-colors hover:border-danger/45 hover:bg-danger/20 disabled:opacity-40";

const phases: Record<string, string> = {
  queued: "排队中",
  cancelling: "正在取消",
  scanning: "正在扫描",
  transferring: "传输中",
  complete: "已完成",
  cancelled: "已取消",
  interrupted: "已中断",
  permission: "权限不足",
  conflict: "同名冲突",
};

type StatusFilter = "all" | "active" | "failed" | "complete";

const GLOBAL_OPTIONS: SelectOption[] = [1, 2, 3, 4, 5, 6].map((n) => ({
  value: String(n),
  label: `全局并发 ${n}`,
}));

const HOST_OPTIONS: SelectOption[] = [1, 2, 3, 4].map((n) => ({
  value: String(n),
  label: `单主机 ${n}`,
}));

const PRESET_RATES = new Set([0, 512, 2048, 10240]);

const RATE_OPTIONS: SelectOption[] = [
  { value: "0", label: "限速：不限" },
  { value: "512", label: "限速：512 KB/s" },
  { value: "2048", label: "限速：2 MB/s" },
  { value: "10240", label: "限速：10 MB/s" },
  { value: "custom", label: "限速：自定义 KB/s" },
];

function isRowFailed(row: TransferQueueRow): boolean {
  return !row.active && row.phase !== "complete";
}

function isRowComplete(row: TransferQueueRow): boolean {
  return !row.active && row.phase === "complete";
}

function matchesFilter(row: TransferQueueRow, filter: StatusFilter): boolean {
  if (filter === "all") return true;
  if (filter === "active") return row.active;
  if (filter === "failed") return isRowFailed(row);
  return isRowComplete(row);
}

export function TransferQueue() {
  const { t } = useI18n();
  const [rows, setRows] = useState<TransferQueueRow[]>([]);
  const [error, setError] = useState("");
  const [pending, setPending] = useState<Set<string>>(new Set());
  const [cancelling, setCancelling] = useState<Set<string>>(new Set());
  const [pausedIds, setPausedIds] = useState<Set<string>>(new Set());
  const [perfMode, setPerfMode] = useState<boolean>(false);
  const [asciiLineMode, setAsciiLineMode] = useState<boolean>(false);
  const [filter, setFilter] = useState<StatusFilter>("all");
  const [config, setConfig] = useState<TransferQueueConfig>(DEFAULT_TRANSFER_QUEUE_CONFIG);
  const [customRateMode, setCustomRateMode] = useState(false);
  const [customRateInput, setCustomRateInput] = useState("1024");
  const [savingConfig, setSavingConfig] = useState(false);
  const [clearing, setClearing] = useState(false);
  const mounted = useRef(true);

  async function refresh() {
    try {
      const next = await ipc.transferQueueList();
      if (mounted.current) setRows(next);
    } catch (e) {
      if (mounted.current) setError(String(e));
    }
  }

  useEffect(() => {
    mounted.current = true;
    void refresh();
    void shellParityIpc
      .sftpGetTransferMode()
      .then((perf) => {
        if (mounted.current) setPerfMode(Boolean(perf));
      })
      .catch(() => {});
    void ultimateParityIpc
      .sftpGetLineMode()
      .then((ascii) => {
        if (mounted.current) setAsciiLineMode(Boolean(ascii));
      })
      .catch(() => {});
    void transferQueueConfigGet()
      .then((cfg) => {
        if (!mounted.current || !cfg) return;
        setConfig(cfg);
        if (!PRESET_RATES.has(cfg.rateLimitKbps)) {
          setCustomRateMode(true);
          setCustomRateInput(String(cfg.rateLimitKbps));
        }
      })
      .catch(() => {
        // Keep defaults when running outside full Tauri runtime or before config command registration.
      });
    let timer: ReturnType<typeof setInterval> | null = null;
    const stopPolling = () => {
      if (timer !== null) {
        clearInterval(timer);
        timer = null;
      }
    };
    const startPolling = () => {
      if (timer !== null || document.hidden) return;
      timer = setInterval(() => void refresh(), 1000);
    };
    const onVisibilityChange = () => {
      if (document.hidden) {
        stopPolling();
      } else {
        void refresh();
        startPolling();
      }
    };
    startPolling();
    document.addEventListener("visibilitychange", onVisibilityChange);
    return () => {
      mounted.current = false;
      stopPolling();
      document.removeEventListener("visibilitychange", onVisibilityChange);
    };
  }, []);

  async function updateConfig(next: TransferQueueConfig) {
    setSavingConfig(true);
    setError("");
    try {
      const saved = await transferQueueConfigSet(next);
      if (mounted.current) {
        setConfig(saved ?? next);
      }
    } catch (e) {
      if (mounted.current) setError(String(e));
    } finally {
      if (mounted.current) setSavingConfig(false);
    }
  }

  async function act(row: TransferQueueRow, action: "cancel" | "retry" | "forget") {
    if (action === "cancel") {
      if (cancelling.has(row.id) || row.phase === "cancelling") return;
      setCancelling((old) => new Set(old).add(row.id));
    } else {
      if (pending.has(row.id)) return;
      setPending((old) => new Set(old).add(row.id));
    }
    setError("");
    try {
      if (action === "cancel") {
        setRows((old) => old.map((item) => (item.id === row.id ? { ...item, phase: "cancelling" } : item)));
        await ipc.transferQueueCancel(row.id);
      } else if (action === "forget") {
        await ipc.transferQueueForget(row.id);
      } else if (row.sid) {
        await ipc.sftpTransfer(row.sid, ".", null, row.direction, () => {}, true, null, row.id);
      }
    } catch (e) {
      if (mounted.current) setError(String(e));
    } finally {
      if (mounted.current) {
        if (action === "cancel") {
          setCancelling((old) => {
            const next = new Set(old);
            next.delete(row.id);
            return next;
          });
        } else {
          setPending((old) => {
            const next = new Set(old);
            next.delete(row.id);
            return next;
          });
        }
        await refresh();
      }
    }
  }

  async function clearFinished() {
    if (clearing) return;
    setClearing(true);
    setError("");
    try {
      try {
        await transferQueueClearFinished();
      } catch (e) {
        const msg = String(e);
        if (/not found|unknown command|cannot read properties/i.test(msg)) {
          const completed = rows.filter(isRowComplete);
          await Promise.all(completed.map((r) => ipc.transferQueueForget(r.id)));
        } else {
          throw e;
        }
      }
      await refresh();
    } catch (e) {
      if (mounted.current) setError(String(e));
    } finally {
      if (mounted.current) setClearing(false);
    }
  }

  const counts = useMemo(() => {
    let active = 0;
    let failed = 0;
    let complete = 0;
    for (const row of rows) {
      if (row.active) active++;
      else if (row.phase === "complete") complete++;
      else failed++;
    }
    return { all: rows.length, active, failed, complete };
  }, [rows]);

  const visibleRows = useMemo(() => rows.filter((row) => matchesFilter(row, filter)), [rows, filter]);

  const rateSelectValue =
    customRateMode || !PRESET_RATES.has(config.rateLimitKbps) ? "custom" : String(config.rateLimitKbps);

  function handleRateSelect(val: string) {
    if (val === "custom") {
      setCustomRateMode(true);
      setCustomRateInput(config.rateLimitKbps > 0 ? String(config.rateLimitKbps) : "1024");
      return;
    }
    setCustomRateMode(false);
    const kbps = Number(val);
    if (Number.isFinite(kbps)) {
      void updateConfig({ ...config, rateLimitKbps: Math.max(0, kbps) });
    }
  }

  function applyCustomRate() {
    const parsed = Number(customRateInput.trim());
    if (!Number.isFinite(parsed) || parsed < 0) {
      setError("请输入有效的限速数值（KB/s，0 表示不限）");
      return;
    }
    const clamped = Math.min(1_048_576, Math.round(parsed));
    setCustomRateInput(String(clamped));
    if (PRESET_RATES.has(clamped)) setCustomRateMode(false);
    void updateConfig({ ...config, rateLimitKbps: clamped });
  }

  const filterItems: Array<{ key: StatusFilter; label: string; count: number }> = [
    { key: "all", label: "全部", count: counts.all },
    { key: "active", label: "进行中", count: counts.active },
    { key: "failed", label: "失败", count: counts.failed },
    { key: "complete", label: "已完成", count: counts.complete },
  ];

  return (
    <section className="min-h-0 flex-1 overflow-auto px-5 py-4" aria-label="所有服务器的传输任务">
      <div className="mx-auto max-w-5xl">
        <div className="tq-controls conch-glass-card !rounded-lg">
          <div className="tq-controls-row">
            <Select
              aria-label="全局并发数"
              className="tq-select"
              disabled={savingConfig}
              value={String(config.maxGlobal)}
              options={GLOBAL_OPTIONS}
              onValueChange={(v) => void updateConfig({ ...config, maxGlobal: Number(v) })}
            />
            <Select
              aria-label="单主机并发数"
              className="tq-select"
              disabled={savingConfig}
              value={String(config.maxPerHost)}
              options={HOST_OPTIONS}
              onValueChange={(v) => void updateConfig({ ...config, maxPerHost: Number(v) })}
            />
            <Select
              aria-label="传输限速"
              className="tq-select"
              disabled={savingConfig}
              value={rateSelectValue}
              valueLabel={
                rateSelectValue === "custom"
                  ? `限速：${formatRateLimitKbps(config.rateLimitKbps)}`
                  : undefined
              }
              options={RATE_OPTIONS}
              onValueChange={handleRateSelect}
            />
            {customRateMode && (
              <form
                className="tq-custom-rate"
                onSubmit={(e) => {
                  e.preventDefault();
                  applyCustomRate();
                }}
              >
                <input
                  type="number"
                  min={0}
                  max={1048576}
                  aria-label="自定义限速 KB/s"
                  placeholder="KB/s"
                  disabled={savingConfig}
                  value={customRateInput}
                  onChange={(e) => setCustomRateInput(e.target.value)}
                  className="conch-input-glass"
                />
                <button type="submit" className={primaryBtn} disabled={savingConfig}>
                  应用
                </button>
              </form>
            )}
            <button
              type="button"
              aria-pressed={perfMode}
              onClick={() => {
                const next = !perfMode;
                setPerfMode(next);
                void shellParityIpc
                  .sftpSetTransferMode(next)
                  .then((applied) => {
                    if (mounted.current) setPerfMode(Boolean(applied));
                  })
                  .catch((e) => {
                    if (mounted.current) {
                      setPerfMode(!next);
                      setError(String(e));
                    }
                  });
              }}
              className={`${button} ${perfMode ? "!border-white/25 !bg-white/[0.12] !text-white" : ""}`}
            >
              <Gauge size={11} aria-hidden="true" />
              {perfMode ? t("shellParity.sftpPerfMode") : t("shellParity.sftpInteractiveMode")}
            </button>
            <button
              type="button"
              aria-pressed={asciiLineMode}
              title={t("sftp.lineMode")}
              onClick={() => {
                const next = !asciiLineMode;
                setAsciiLineMode(next);
                void ultimateParityIpc
                  .sftpSetLineMode(next)
                  .then((applied) => {
                    if (mounted.current) setAsciiLineMode(Boolean(applied));
                  })
                  .catch((e) => {
                    if (mounted.current) {
                      setAsciiLineMode(!next);
                      setError(String(e));
                    }
                  });
              }}
              className={`${button} ${asciiLineMode ? "!border-white/25 !bg-white/[0.12] !text-white" : ""}`}
            >
              {asciiLineMode ? t("sftp.lineModeAscii") : t("sftp.lineModeBinary")}
            </button>
          </div>

          <div className="tq-controls-row justify-between">
            <div className="tq-filter-group conch-glass-bar" role="group" aria-label="按状态筛选传输任务">
              {filterItems.map((item) => (
                <button
                  key={item.key}
                  type="button"
                  className="tq-filter-pill"
                  aria-pressed={filter === item.key}
                  onClick={() => setFilter(item.key)}
                >
                  <span>{item.label}</span>
                  <span className="tq-filter-count">{item.count}</span>
                </button>
              ))}
            </div>
            <button
              type="button"
              className={button}
              disabled={clearing || counts.complete === 0}
              onClick={() => void clearFinished()}
            >
              <Trash2 size={11} aria-hidden="true" />
              清理已完成
            </button>
          </div>
        </div>

        <p className="mb-3 px-0.5 text-[11px] tabular-nums text-weak">
          每台主机同时传输 {config.maxPerHost} 项，全局最多 {config.maxGlobal} 项（
          {formatRateLimitKbps(config.rateLimitKbps)}）。任务使用开始时的目标目录。
        </p>

        {error && (
          <p
            role="alert"
            className="my-2 rounded-lg border border-danger/35 bg-danger/10 px-3 py-2 text-xs break-words text-danger select-text"
          >
            {error}
          </p>
        )}
        {!rows.length && (
          <p className="conch-glass-card rounded-lg py-10 text-center text-xs text-weak">暂无传输任务</p>
        )}
        {rows.length > 0 && !visibleRows.length && (
          <p className="conch-glass-card rounded-lg py-10 text-center text-xs text-weak">
            当前筛选条件下无匹配任务
          </p>
        )}

        {visibleRows.length > 0 && (
          <ul className="conch-glass-card divide-y divide-white/[0.06] overflow-hidden rounded-lg">
            {visibleRows.map((row) => {
              const eta = row.active ? formatTransferEta(row.transferred, row.total, row.speed) : null;
              const pct =
                row.active && row.total > 0
                  ? Math.min(100, Math.round((row.transferred / row.total) * 100))
                  : null;
              const tone = row.active ? "active" : row.phase === "complete" ? "ok" : "warn";

              return (
                <li key={row.id} className="px-4 py-3.5 transition-colors hover:bg-white/[0.025]">
                  <div className="flex flex-wrap items-center gap-2">
                    <span
                      className="min-w-0 flex-1 truncate text-xs font-medium text-neutral-100"
                      title={row.server}
                    >
                      {row.server} · {row.account} · {row.protocol}
                    </span>
                    <span className="tq-phase-badge" data-tone={tone}>
                      {phases[row.phase] ?? row.phase}
                    </span>
                  </div>
                  <p className="my-1.5 flex items-baseline gap-1.5 break-all font-mono text-[11px] text-neutral-200 select-text">
                    <span
                      className={
                        row.direction === "upload"
                          ? "font-semibold text-neutral-100"
                          : "font-semibold text-neutral-400"
                      }
                    >
                      {row.direction === "upload" ? "↑" : "↓"}
                    </span>
                    <span>{row.destination}</span>
                  </p>
                  <div className="tq-row-meta justify-between text-[11px] text-weak">
                    <div className="flex flex-wrap items-center gap-2">
                      <span className="font-mono tabular-nums">
                        {row.done}/{row.items} 项 · {formatBytes(row.transferred)} / {formatBytes(row.total)}
                        {pct !== null ? ` (${pct}%)` : ""}
                        {row.speed > 0 ? ` · ${formatBytes(row.speed)}/s` : ""}
                      </span>
                      {eta && <span className="tq-eta font-mono text-[11px]">{eta}</span>}
                    </div>
                    <div className="flex items-center gap-1.5">
                      {row.active ? (
                        <>
                          {(() => {
                            const rowPaused = row.phase === "paused" || pausedIds.has(row.id);
                            return (
                              <button
                                type="button"
                                className={button}
                                disabled={cancelling.has(row.id) || row.phase === "cancelling"}
                                onClick={() => {
                                  void (
                                    rowPaused
                                      ? shellParityIpc.sftpResume(row.id)
                                      : shellParityIpc.sftpPause(row.id)
                                  )
                                    .then(() => {
                                      if (!mounted.current) return;
                                      setPausedIds((old) => {
                                        const next = new Set(old);
                                        if (rowPaused) next.delete(row.id);
                                        else next.add(row.id);
                                        return next;
                                      });
                                    })
                                    .catch((e) => {
                                      if (mounted.current) setError(String(e));
                                    });
                                }}
                              >
                                {rowPaused ? (
                                  <>
                                    <Play size={10} aria-hidden="true" />
                                    {t("shellParity.sftpResume")}
                                  </>
                                ) : (
                                  <>
                                    <Pause size={10} aria-hidden="true" />
                                    {t("shellParity.sftpPause")}
                                  </>
                                )}
                              </button>
                            );
                          })()}
                          <button
                            className={dangerBtn}
                            disabled={cancelling.has(row.id) || row.phase === "cancelling"}
                            onClick={() => void act(row, "cancel")}
                          >
                            取消
                          </button>
                        </>
                      ) : (
                        <>
                          {row.resumable && (
                            <button
                              className={primaryBtn}
                              disabled={!row.sid || pending.has(row.id)}
                              title={!row.sid ? "先连接原主机与账号，再继续传输" : undefined}
                              onClick={() => void act(row, "retry")}
                            >
                              校验并继续
                            </button>
                          )}
                          <button
                            className={button}
                            disabled={pending.has(row.id)}
                            onClick={() => void act(row, "forget")}
                          >
                            移除记录
                          </button>
                        </>
                      )}
                    </div>
                  </div>
                  {row.active && (
                    <progress
                      aria-label={`${row.destination} 传输进度`}
                      className="mt-2.5 block h-1.5 w-full overflow-hidden rounded-full bg-white/[0.08] accent-neutral-300 [&::-webkit-progress-bar]:rounded-full [&::-webkit-progress-bar]:bg-white/[0.08] [&::-webkit-progress-value]:rounded-full [&::-webkit-progress-value]:bg-neutral-300 [&::-webkit-progress-value]:transition-all"
                      max={Math.max(row.total, 1)}
                      value={row.total ? row.transferred : undefined}
                    />
                  )}
                  {row.error && (
                    <p className="mt-2 rounded-lg border border-warn/25 bg-warn/10 px-2.5 py-1.5 text-[11px] break-words text-warn select-text">
                      {row.error}
                    </p>
                  )}
                  {row.resumable && !row.sid && (
                    <p className="mt-1.5 text-[11px] text-weak">连接原主机和账号后可继续。</p>
                  )}
                  {!row.active && row.phase !== "complete" && !row.resumable && (
                    <p className="mt-1.5 text-[11px] text-weak">
                      此任务不支持直接续传，请回到文件列表检查目标后重新选择文件。
                    </p>
                  )}
                </li>
              );
            })}
          </ul>
        )}
      </div>
    </section>
  );
}
