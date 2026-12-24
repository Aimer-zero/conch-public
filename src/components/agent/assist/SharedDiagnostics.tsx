import { Activity, Database, RefreshCw, Server, Square } from "lucide-react";
import { useCallback, useEffect, useRef, useState } from "react";
import { errMsg } from "../../../lib/error";
import { useI18n } from "../../../lib/i18n";
import type { ipc } from "../../../lib/ipc";
import type { RemoteAssistNodeInfo } from "../../../lib/types";
import { Select } from "../../Select";
import type { SharedResource } from "./share";

type Reading = {
  target: string;
  ok: boolean;
  error?: string;
  output?: unknown;
  duration_ms: number;
  sequence?: number;
  sample?: number;
  at_ms?: number;
};
type Progress = {
  job_id: number;
  state: "running" | "completed" | "cancelled" | "failed";
  completed: number;
  total: number;
  failed: number;
  results: Reading[];
};
type Inventory = { resources: SharedResource[]; job?: Progress | null };
const button =
  "inline-flex h-8 items-center justify-center gap-1.5 rounded-md border border-edge bg-panel px-3 text-xs hover:bg-hover disabled:opacity-40";
const presets = {
  ssh: ["metrics", "disk", "docker_ps", "top_procs", "ports"],
  mysql: ["overview", "locks", "processlist"],
  redis: ["overview", "memory", "clients", "stats", "slowlog"],
} as const;
const labels: Record<string, [string, string]> = {
  metrics: ["负载与内存", "Load and memory"],
  disk: ["磁盘", "Disk"],
  docker_ps: ["容器状态", "Containers"],
  top_procs: ["进程", "Processes"],
  ports: ["连接统计", "Sockets"],
  overview: ["概览", "Overview"],
  locks: ["锁等待", "Lock waits"],
  processlist: ["连接统计", "Connections"],
  memory: ["内存", "Memory"],
  clients: ["客户端", "Clients"],
  stats: ["请求统计", "Statistics"],
  slowlog: ["慢日志条数", "Slow log count"],
};

function validReading(row: Reading) {
  return (
    row &&
    typeof row.target === "string" &&
    typeof row.ok === "boolean" &&
    Number.isFinite(row.duration_ms) &&
    (row.error == null || typeof row.error === "string")
  );
}

function validProgress(progress: Progress) {
  return (
    progress &&
    Number.isSafeInteger(progress.job_id) &&
    ["running", "completed", "cancelled", "failed"].includes(progress.state) &&
    [progress.completed, progress.total, progress.failed].every(Number.isSafeInteger) &&
    Array.isArray(progress.results) &&
    progress.results.every(validReading)
  );
}

function formatReading(value: unknown) {
  if (typeof value === "string") return value;
  if (!value || typeof value !== "object") return "—";
  if ("rows" in value && Array.isArray(value.rows) && "columns" in value && Array.isArray(value.columns)) {
    return [value.columns, ...value.rows]
      .filter(Array.isArray)
      .map((row) => row.join("    "))
      .join("\n");
  }
  return Object.entries(value)
    .map(([key, v]) => key + "    " + String(v))
    .join("\n");
}

export function SharedDiagnostics({
  node,
  call,
  every,
}: {
  node: RemoteAssistNodeInfo;
  call: typeof ipc.remoteAssistCallNode;
  every: boolean;
}) {
  const { en, t } = useI18n();
  const [resources, setResources] = useState<SharedResource[]>([]);
  const [targets, setTargets] = useState<string[]>([]);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [progress, setProgress] = useState<Progress | null>(null);
  const [samples, setSamples] = useState("6");
  const [interval, setIntervalSecs] = useState("5");
  const [single, setSingle] = useState<Reading | null>(null);
  const sequence = useRef(0);
  const running = progress?.state === "running";
  const invoke = useCallback(
    async <T,>(tool: string, args: Record<string, unknown>, manual: boolean, receive: (value: T) => void) => {
      const request = ++sequence.current;
      if (manual) setBusy(true);
      setError("");
      try {
        const res = await call(node.peerId, tool, args, manual && every);
        if (!res.ok) throw new Error(res.content);
        const data = JSON.parse(res.content) as T;
        if (request === sequence.current) receive(data);
      } catch (e) {
        if (request === sequence.current) setError(errMsg(e));
      } finally {
        if (request === sequence.current) setBusy(false);
      }
    },
    [call, every, node.peerId],
  );
  const load = useCallback(
    (manual: boolean) =>
      invoke<Inventory>("probe_shared_resources", {}, manual, (data) => {
        if (
          !Array.isArray(data.resources) ||
          data.resources.length > 16 ||
          (data.job != null && !validProgress(data.job)) ||
          !data.resources.every(
            (r) =>
              Object.keys(presets).includes(r.engine) &&
              typeof r.alias === "string" &&
              typeof r.name === "string" &&
              typeof r.env === "string",
          )
        )
          throw new Error(t("share.badResponse"));
        setResources(data.resources);
        setTargets(data.resources.map((r) => r.alias));
        setProgress(data.job ?? null);
        setSingle(null);
      }),
    [invoke, t],
  );
  useEffect(() => {
    if (!every) void load(false);
    return () => {
      sequence.current++;
    };
  }, [every, load]);
  const job = useCallback(
    (args: Record<string, unknown>, manual = true) =>
      invoke<Progress>("probe_diagnostic_job", args, manual, (next) => {
        if (!validProgress(next)) throw new Error(t("share.badResponse"));
        setProgress(next);
      }),
    [invoke, t],
  );
  useEffect(() => {
    if (!running || !progress || busy || every || error) return;
    const timer = window.setTimeout(
      () => void job({ action: "status", job_id: progress.job_id }, false),
      1200,
    );
    return () => window.clearTimeout(timer);
  }, [running, progress, busy, every, error, job]);
  const inspect = (resource: SharedResource, action: string) => {
    setSingle(null);
    const display = (result: Reading) => {
      if (!validReading(result) || result.target !== resource.alias) throw new Error(t("share.badResponse"));
      setSingle(result);
    };
    if (resource.engine === "ssh") {
      void invoke<{ results: Reading[] }>(
        "probe_cluster_ssh_ro",
        { preset: action, targets: [resource.alias] },
        true,
        (d) => display(d.results[0]),
      );
    } else {
      void invoke<Reading>("probe_db_inspect", { alias: resource.alias, action }, true, display);
    }
  };
  return (
    <section className="min-h-0 flex-1 overflow-auto px-5 py-4">
      <div className="mx-auto max-w-5xl space-y-3">
        <div className="flex flex-wrap items-center gap-2">
          <h2 className="mr-auto text-[13px] font-semibold">{t("share.resources")}</h2>
          <button type="button" className={button} disabled={busy || running} onClick={() => void load(true)}>
            <RefreshCw size={13} />
            {t("share.refresh")}
          </button>
          <div className="w-32">
            <Select
              aria-label={t("share.samples")}
              value={samples}
              disabled={running}
              onValueChange={setSamples}
              options={[1, 6, 12, 30, 60].map((n) => ({ value: String(n), label: t("share.times", { n }) }))}
            />
          </div>
          <div className="w-24">
            <Select
              aria-label={t("share.interval")}
              value={interval}
              disabled={running}
              onValueChange={setIntervalSecs}
              options={[2, 5, 10, 30, 60].map((n) => ({
                value: String(n),
                label: t("share.seconds", { n }),
              }))}
            />
          </div>
          {running && progress ? (
            <button
              type="button"
              className={button + " text-danger"}
              disabled={busy}
              onClick={() => void job({ action: "cancel", job_id: progress.job_id })}
            >
              <Square size={12} />
              {t("share.cancel")}
            </button>
          ) : (
            <button
              type="button"
              disabled={busy || !targets.length}
              className={button}
              onClick={() => {
                setSingle(null);
                void job({
                  action: "start",
                  targets,
                  samples: Number(samples),
                  interval_secs: Number(interval),
                });
              }}
            >
              <Activity size={14} />
              {t("share.collect")}
            </button>
          )}
        </div>
        {error && (
          <p role="alert" className="text-danger">
            {error}
          </p>
        )}
        {progress && (
          <div role="status" className="flex flex-wrap items-center gap-3 text-weak">
            <span className={running ? "text-ok" : "text-neutral-200"}>{t("share." + progress.state)}</span>
            <span className="font-mono">
              {progress.completed} / {progress.total}
            </span>
            <progress
              value={progress.completed}
              max={progress.total}
              className="h-1 min-w-24 flex-1 accent-neutral-300"
            />
            <span>{t("share.failures", { n: progress.failed })}</span>
            {running && (every || error) && (
              <button
                type="button"
                className={button}
                disabled={busy}
                onClick={() => void job({ action: "status", job_id: progress.job_id })}
              >
                {t("share.progress")}
              </button>
            )}
          </div>
        )}
        {!resources.length && !error && (
          <p className="py-6 text-weak">{t(every ? "share.manual" : "share.loading")}</p>
        )}
        <div className="divide-y divide-edge rounded-md border border-edge bg-panel">
          {resources.map((r) => {
            const samplesForHost = (progress?.results ?? []).filter((v) => v.target === r.alias);
            const row = single?.target === r.alias ? single : samplesForHost[samplesForHost.length - 1];
            const picked = targets.includes(r.alias);
            return (
              <article key={r.alias} className="space-y-2 px-3 py-3">
                <div className="flex flex-wrap items-center gap-2">
                  <label className="flex min-w-40 flex-1 items-center gap-2">
                    <input
                      type="checkbox"
                      className="accent-neutral-200"
                      disabled={running || busy}
                      checked={picked}
                      onChange={() =>
                        setTargets((prev) =>
                          picked ? prev.filter((a) => a !== r.alias) : [...prev, r.alias],
                        )
                      }
                    />
                    {r.engine === "ssh" ? <Server size={14} /> : <Database size={14} />}
                    <span className="truncate font-medium">{r.name || r.alias}</span>
                    <span className="font-mono text-weak">{r.alias}</span>
                    <span className={r.env === "prod" ? "text-warn" : "text-weak"}>{r.env}</span>
                  </label>
                  {presets[r.engine].map((action) => (
                    <button
                      type="button"
                      disabled={!!busy || running}
                      key={action}
                      className="px-1 py-1 text-weak hover:text-neutral-100 disabled:opacity-50"
                      onClick={() => inspect(r, action)}
                    >
                      {labels[action][en ? 1 : 0]}
                    </button>
                  ))}
                </div>
                {row && (
                  <div className="flex items-start gap-3 pl-5">
                    <span
                      className={
                        row.ok
                          ? "mt-1.5 size-1.5 rounded-full bg-ok"
                          : "mt-1.5 size-1.5 rounded-full bg-danger"
                      }
                    />
                    <pre
                      className={
                        "max-h-36 min-w-0 flex-1 overflow-auto whitespace-pre-wrap break-all font-mono text-[11px] leading-5 " +
                        (row.ok ? "text-neutral-300" : "text-danger")
                      }
                    >
                      {row.ok ? formatReading(row.output) : row.error}
                    </pre>
                    <span className="text-[11px] tabular-nums text-weak">{row.duration_ms} ms</span>
                  </div>
                )}
                {samplesForHost.length > 1 && (
                  <details className="pl-9 text-weak">
                    <summary className="cursor-pointer">
                      {t("share.recent", { n: samplesForHost.length })}
                    </summary>
                    {samplesForHost.map((s) => (
                      <div key={s.sequence} className="my-1 border-t border-edge py-1">
                        <span>{s.at_ms ? new Date(s.at_ms).toLocaleTimeString() : s.sample}</span>
                        <pre className="whitespace-pre-wrap break-all">
                          {s.ok ? formatReading(s.output) : s.error}
                        </pre>
                      </div>
                    ))}
                  </details>
                )}
              </article>
            );
          })}
        </div>
      </div>
    </section>
  );
}
