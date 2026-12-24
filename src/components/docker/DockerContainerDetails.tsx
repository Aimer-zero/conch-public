import { useCallback, useEffect, useState } from "react";
import {
  Activity,
  Bot,
  Box,
  Database,
  Download,
  Eye,
  EyeOff,
  FolderOpen,
  Globe,
  RefreshCw,
  Upload,
  X,
} from "lucide-react";
import { ipc, type DockerContainerInspect, type DockerContainerStats } from "../../lib/ipc";
import { askAi } from "../../lib/agent/askAi";
import { useI18n } from "../../lib/i18n";
import { detectDockerEndpoints, openInfraTarget } from "../../lib/infraContextLink";
import { DockerContainerFiles } from "./DockerContainerFiles";

const SENSITIVE_KEY = /PASS|SECRET|TOKEN|KEY|CREDENTIAL|AUTH/i;

export function DockerContainerDetails({
  context,
  engine,
  id,
  name,
  running,
  onClose,
}: {
  context: string;
  engine: string;
  id: string;
  name: string;
  running: boolean;
  onClose: () => void;
}) {
  const { t } = useI18n();
  const [activeTab, setActiveTab] = useState<"overview" | "files">("overview");
  const [inspect, setInspect] = useState<DockerContainerInspect | null>(null);
  const [stats, setStats] = useState<DockerContainerStats | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState("");
  const [revealSecrets, setRevealSecrets] = useState(false);
  const [cpPath, setCpPath] = useState("/tmp/");
  const [cpBusy, setCpBusy] = useState(false);
  const [cpNotice, setCpNotice] = useState("");

  const load = useCallback(async () => {
    setLoading(true);
    setError("");
    try {
      const [ins, st] = await Promise.all([
        ipc.dockerInspect(context, engine, id),
        running ? ipc.dockerStats(context, engine, id).catch(() => null) : Promise.resolve(null),
      ]);
      setInspect(ins);
      setStats(st);
    } catch (e) {
      setError(String(e));
    } finally {
      setLoading(false);
    }
  }, [context, engine, id, running]);

  useEffect(() => {
    void load();
  }, [load]);

  return (
    <section aria-label="Docker 容器详情" className="border-t border-edge bg-bg px-4 py-3 text-xs">
      <div className="mb-3 flex flex-wrap items-center justify-between gap-2">
        <div className="flex min-w-0 flex-1 items-center gap-2">
          <Box size={15} className="shrink-0 text-accent" aria-hidden="true" />
          <h3 className="min-w-0 truncate text-sm font-semibold" title={name}>
            {name}
          </h3>
          {inspect && (
            <span className="shrink-0 rounded bg-panel px-1.5 py-0.5 text-[11px] text-weak">
              {inspect.state}
              {inspect.health !== "none" ? ` · ${inspect.health}` : ""}
            </span>
          )}
          <div className="ml-1 inline-flex shrink-0 rounded-md border border-edge bg-panel p-0.5 text-[11px]">
            <button
              type="button"
              onClick={() => setActiveTab("overview")}
              className={`rounded px-2 py-0.5 ${
                activeTab === "overview"
                  ? "bg-raised font-medium text-neutral-100"
                  : "text-weak hover:text-neutral-200"
              }`}
            >
              Overview
            </button>
            <button
              type="button"
              onClick={() => setActiveTab("files")}
              className={`inline-flex items-center gap-1 rounded px-2 py-0.5 ${
                activeTab === "files"
                  ? "bg-raised font-medium text-neutral-100"
                  : "text-weak hover:text-neutral-200"
              }`}
            >
              <FolderOpen size={11} aria-hidden="true" />
              {t("shellParity.dockerFilesTab")}
            </button>
          </div>
        </div>
        <div className="flex items-center gap-1.5">
          <button
            type="button"
            className="toolbar-button text-accent"
            onClick={() =>
              askAi({
                sessionId: context.startsWith("ssh:") ? context.slice(4) : undefined,
                prompt: `分析 Docker 容器 ${name}（context=${context}，镜像 ${inspect?.image ?? "未知"}，状态 ${inspect?.state ?? "未知"}，CPU ${stats?.cpuPerc ?? "—"}，内存 ${stats?.memUsage ?? "—"}）。请结合日志与配置给出健康诊断或优化建议。`,
              })
            }
          >
            <Bot size={13} aria-hidden="true" />问 AI
          </button>
          <button type="button" className="toolbar-button" disabled={loading} onClick={() => void load()}>
            <RefreshCw size={13} className={loading ? "animate-spin" : ""} aria-hidden="true" />
            刷新监控
          </button>
          <button type="button" className="toolbar-button" aria-label="关闭容器详情" onClick={onClose}>
            <X size={14} aria-hidden="true" />
          </button>
        </div>
      </div>

      {error && (
        <p role="alert" className="mb-2 text-danger">
          {error}
        </p>
      )}

      {activeTab === "files" ? (
        <DockerContainerFiles context={context} engine={engine} containerId={id} />
      ) : (
        <>
          <div className="mb-3 flex flex-wrap items-center gap-2 rounded-md border border-edge bg-panel px-3 py-2">
            <span className="text-[11px] font-medium text-weak">容器文件互传</span>
            <input
              type="text"
              aria-label="容器文件路径"
              value={cpPath}
              onChange={(e) => setCpPath(e.currentTarget.value)}
              placeholder="/etc/nginx/nginx.conf 或 /tmp/"
              className="h-7 min-w-48 flex-1 rounded border border-edge bg-bg px-2 font-mono text-xs outline-none focus:border-accent"
            />
            <button
              type="button"
              className="toolbar-button"
              disabled={cpBusy || !cpPath.trim()}
              onClick={() => {
                setCpBusy(true);
                setCpNotice("");
                setError("");
                void ipc
                  .dockerCopyFrom(context, engine, id, cpPath.trim())
                  .then((saved) => {
                    if (saved) setCpNotice(`已下载至 ${saved}`);
                  })
                  .catch((e) => setError(String(e)))
                  .finally(() => setCpBusy(false));
              }}
            >
              <Download size={12} aria-hidden="true" />
              下载
            </button>
            <button
              type="button"
              className="toolbar-button"
              disabled={cpBusy || !cpPath.trim()}
              onClick={() => {
                setCpBusy(true);
                setCpNotice("");
                setError("");
                void ipc
                  .dockerCopyTo(context, engine, id, cpPath.trim())
                  .then((uploaded) => {
                    if (uploaded) setCpNotice(`已上传 ${uploaded} 至 ${cpPath.trim()}`);
                  })
                  .catch((e) => setError(String(e)))
                  .finally(() => setCpBusy(false));
              }}
            >
              <Upload size={12} aria-hidden="true" />
              上传
            </button>
            {cpNotice && (
              <span role="status" className="text-[11px] text-ok">
                {cpNotice}
              </span>
            )}
          </div>

          {stats && (
            <div className="mb-3 grid grid-cols-2 gap-2 sm:grid-cols-5">
              {[
                { label: "CPU", value: stats.cpuPerc },
                { label: "内存", value: `${stats.memUsage} (${stats.memPerc})` },
                { label: "网络 I/O", value: stats.netIo },
                { label: "磁盘 I/O", value: stats.blockIo },
                { label: "进程数 (PIDs)", value: stats.pids },
              ].map((card) => (
                <div key={card.label} className="rounded-md border border-edge bg-panel px-3 py-2">
                  <div className="flex items-center gap-1 text-[10px] text-weak">
                    <Activity size={11} aria-hidden="true" />
                    {card.label}
                  </div>
                  <div className="mt-1 truncate font-mono text-xs font-semibold" title={card.value}>
                    {card.value || "—"}
                  </div>
                </div>
              ))}
            </div>
          )}

          {loading && !inspect ? (
            <p className="py-4 text-center text-weak">正在读取容器配置与实时负载…</p>
          ) : (
            inspect && (
              <div className="grid gap-3 md:grid-cols-2">
                <div className="space-y-2 rounded-md border border-edge bg-panel p-3">
                  <h4 className="font-semibold">基础与网络</h4>
                  <dl className="space-y-1.5 text-[11px]">
                    <div className="flex justify-between gap-2">
                      <dt className="text-weak">镜像</dt>
                      <dd className="truncate font-mono">{inspect.image}</dd>
                    </div>
                    <div className="flex justify-between gap-2">
                      <dt className="text-weak">重启策略</dt>
                      <dd className="font-mono">
                        {inspect.restartPolicy}（已重启 {inspect.restartCount} 次）
                      </dd>
                    </div>
                    <div className="flex justify-between gap-2">
                      <dt className="text-weak">网络 IP</dt>
                      <dd className="truncate font-mono">
                        {inspect.ipAddresses.map(([n, ip]) => `${n}: ${ip}`).join(", ") || "—"}
                      </dd>
                    </div>
                    <div className="flex justify-between gap-2">
                      <dt className="text-weak">端口映射</dt>
                      <dd className="truncate font-mono">{inspect.ports.join(", ") || "—"}</dd>
                    </div>
                  </dl>
                  {(() => {
                    const hints = detectDockerEndpoints(inspect.ports, inspect.env);
                    if (hints.length === 0) return null;
                    return (
                      <div className="border-t border-edge pt-2">
                        <div className="mb-1.5 font-medium text-weak">{t("infraLink.detectedEndpoints")}</div>
                        <div className="flex flex-wrap gap-1.5">
                          {hints.map((h) => (
                            <button
                              key={h.label}
                              type="button"
                              onClick={() =>
                                h.kind === "db"
                                  ? openInfraTarget({ destination: "database" })
                                  : openInfraTarget({
                                      destination: "infra",
                                      tab: "http",
                                      url: h.url,
                                      channel: "direct",
                                    })
                              }
                              className="inline-flex items-center gap-1 rounded border border-edge bg-bg px-2 py-0.5 font-mono text-[10px] text-neutral-200 hover:bg-raised"
                            >
                              {h.kind === "db" ? (
                                <Database size={10} aria-hidden="true" />
                              ) : (
                                <Globe size={10} aria-hidden="true" />
                              )}
                              <span>{h.label}</span>
                            </button>
                          ))}
                        </div>
                      </div>
                    );
                  })()}
                  {!!inspect.mounts.length && (
                    <div className="border-t border-edge pt-2">
                      <div className="mb-1 font-medium text-weak">挂载卷 ({inspect.mounts.length})</div>
                      <ul className="max-h-24 space-y-1 overflow-y-auto font-mono text-[11px]">
                        {inspect.mounts.map(([t, src, dst], idx) => (
                          <li key={idx} className="truncate" title={`${src} -> ${dst}`}>
                            [{t}] {src} → {dst}
                          </li>
                        ))}
                      </ul>
                    </div>
                  )}
                </div>

                <div className="space-y-2 rounded-md border border-edge bg-panel p-3">
                  <div className="flex items-center justify-between gap-2">
                    <h4 className="font-semibold">环境变量 ({inspect.env.length})</h4>
                    <button
                      type="button"
                      className="toolbar-button"
                      onClick={() => setRevealSecrets((v) => !v)}
                    >
                      {revealSecrets ? (
                        <EyeOff size={12} aria-hidden="true" />
                      ) : (
                        <Eye size={12} aria-hidden="true" />
                      )}
                      {revealSecrets ? "隐藏敏感值" : "显示敏感值"}
                    </button>
                  </div>
                  <ul className="max-h-40 space-y-1 overflow-y-auto font-mono text-[11px]">
                    {inspect.env.map(([k, v], idx) => {
                      const masked = !revealSecrets && SENSITIVE_KEY.test(k);
                      return (
                        <li key={`${k}-${idx}`} className="flex gap-1.5">
                          <span className="shrink-0 text-accent">{k}=</span>
                          <span className="min-w-0 truncate text-weak" title={masked ? "已脱敏" : v}>
                            {masked ? "••••••••" : v}
                          </span>
                        </li>
                      );
                    })}
                  </ul>
                </div>
              </div>
            )
          )}
        </>
      )}
    </section>
  );
}
