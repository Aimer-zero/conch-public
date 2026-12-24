import { useEffect, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import {
  Activity,
  AlertTriangle,
  BookOpen,
  Check,
  ChevronDown,
  Copy,
  Database,
  Play,
  Plug,
  Radio,
  RefreshCw,
  ShieldAlert,
  ShieldCheck,
  Square,
  Terminal,
  Trash2,
  Wrench,
} from "lucide-react";
import { ipc, type McpLogEntry } from "../../lib/ipc";
import { errMsg } from "../../lib/error";
import { useI18n } from "../../lib/i18n";
import {
  DEFAULT_ALLOWED_ENVS,
  mcpSetPolicy,
  type McpAccessLevel,
  type McpPolicyPatch,
  type McpStatusV2,
} from "../../lib/mcpV2Ipc";
import { useToastStore } from "../../stores/toast";
import { Select } from "../Select";
import { McpClientPanel } from "./McpClientPanel";

type McpSubTab = "server" | "client";
type ClientTab = "claude" | "cursor" | "generic" | "headless" | "stdio";

const secondaryBtnCls = "ui-btn ui-btn-secondary";

const READONLY_TOOLS = [
  { name: "conch_system_triage", desc: "全栈跨层智能诊断", descEn: "Cross-layer system triage" },
  { name: "conch_service_topology", desc: "自动发现服务依赖拓扑", descEn: "Auto-discover service topology" },
  { name: "conch_search_logs", desc: "跨机日志聚合与堆栈折叠", descEn: "Log search & stacktrace folding" },
  { name: "conch_watch", desc: "持续监控变更与异常事件", descEn: "Continuous change & anomaly watch" },
  { name: "conch_assist_nodes", desc: "查看远程协助节点", descEn: "List Remote Assist nodes" },
  {
    name: "conch_assist_inspect",
    desc: "读取协助节点指标/日志/画面",
    descEn: "Inspect assist node metrics/logs/screen",
  },
  { name: "conch_list_sessions", desc: "列出活跃本地与 SSH 会话", descEn: "List open local & SSH sessions" },
  { name: "conch_exec_readonly", desc: "白名单只读命令排查", descEn: "Allowlisted read-only command" },
  { name: "conch_host_metrics", desc: "采集主机资源指标", descEn: "Collect host resource metrics" },
  {
    name: "conch_docker_query",
    desc: "Docker / Compose 只读查询",
    descEn: "Read-only Docker / Compose query",
  },
  { name: "conch_kube_contexts", desc: "列出已信任 K8s 上下文", descEn: "List trusted K8s contexts" },
  {
    name: "conch_kube_query",
    desc: "K8s 只读查询（屏蔽 Secret）",
    descEn: "Read-only K8s query (no Secrets)",
  },
  { name: "conch_helm_query", desc: "Helm 发布与修订历史", descEn: "Helm releases & revisions" },
  { name: "conch_sftp_read_head", desc: "SFTP 只读预览与脱敏", descEn: "Redacted SFTP preview" },
  { name: "conch_list_hosts", desc: "列出已授权 SSH 主机", descEn: "List authorized SSH hosts" },
  { name: "conch_job_submit", desc: "提交异步长耗时诊断任务", descEn: "Submit async diagnostic job" },
  { name: "conch_job_status", desc: "拉取异步任务状态与输出", descEn: "Poll async job status & output" },
  { name: "conch_job_cancel", desc: "取消运行中的异步任务", descEn: "Cancel running async job" },
  { name: "conch_job_list", desc: "列出活跃与历史异步任务", descEn: "List async diagnostic jobs" },
  { name: "conch_prom_query", desc: "即时 PromQL 查询", descEn: "Instant PromQL query" },
  { name: "conch_prom_range_query", desc: "区间 PromQL 趋势查询", descEn: "Range PromQL query" },
  { name: "conch_prom_alerts", desc: "查看 Prometheus 告警", descEn: "List Prometheus alerts" },
  { name: "conch_prom_targets", desc: "查看抓取目标健康度", descEn: "Prometheus target health" },
  { name: "conch_prom_label_values", desc: "查询 Prometheus 标签值", descEn: "Prometheus label values" },
  { name: "conch_prom_metric_metadata", desc: "查看指标元信息", descEn: "Prometheus metric metadata" },
  { name: "conch_prom_list_metrics", desc: "搜索可用指标名", descEn: "Search metric names" },
  { name: "conch_db_connections", desc: "列出已授权数据库连接", descEn: "List authorized DB connections" },
  { name: "conch_db_list_databases", desc: "列出数据库 / Schema", descEn: "List databases / schemas" },
  { name: "conch_db_list_tables", desc: "列出表 / 视图 / 集合", descEn: "List tables / views / collections" },
  {
    name: "conch_db_describe_table",
    desc: "查看表结构或集合字段",
    descEn: "Inspect table or collection schema",
  },
  { name: "conch_db_query", desc: "严格只读 SQL 查询（自动脱敏）", descEn: "Strict read-only SQL query" },
  {
    name: "conch_db_inspect",
    desc: "DBA 锁/死锁/慢 SQL/复制/结构对比",
    descEn: "DBA locks/deadlocks/slow SQL/diff",
  },
  { name: "conch_redis_databases", desc: "查看 Redis 逻辑库 Key 数", descEn: "Redis logical DB key counts" },
  { name: "conch_redis_scan_keys", desc: "非阻塞 SCAN 扫描 Key", descEn: "Non-blocking Redis SCAN" },
  { name: "conch_redis_get_key", desc: "读取 Key 类型/TTL/值", descEn: "Inspect Redis key & TTL" },
  { name: "conch_redis_query", desc: "只读 Redis 诊断命令", descEn: "Read-only Redis diagnostics" },
];

const UI_COOPERATIVE_TOOLS = [
  { name: "conch_kube_connect_cluster", desc: "桌面端切换并聚焦集群", descEn: "Focus K8s cluster in UI" },
  { name: "conch_kube_disconnect_cluster", desc: "返回集群目录视图", descEn: "Return to cluster catalog" },
  { name: "conch_kube_propose_yaml", desc: "预填 YAML 草稿待人工确认", descEn: "Open YAML draft for review" },
  { name: "conch_kube_open_view", desc: "跳转资源详情/日志/终端", descEn: "Open K8s resource view" },
  {
    name: "conch_terminal_prefill",
    desc: "预填单行命令（不自动回车）",
    descEn: "Prefill command (no Enter)",
  },
];

const WRITE_TOOLS: {
  name: string;
  tier: "data_rw" | "full";
  desc: string;
  descEn: string;
}[] = [
  {
    name: "conch_db_execute",
    tier: "data_rw",
    desc: "事务 SQL / MongoDB 写入",
    descEn: "Transactional SQL / MongoDB write",
  },
  {
    name: "conch_db_tx",
    tier: "data_rw",
    desc: "交互式事务、影响预览与回滚 SQL",
    descEn: "Interactive DB tx & rollback SQL",
  },
  {
    name: "conch_redis_execute",
    tier: "data_rw",
    desc: "Redis 数据读写（禁高危管理命令）",
    descEn: "Redis data read/write",
  },
  {
    name: "conch_exec",
    tier: "full",
    desc: "完整 Shell 执行（受白名单与禁止规则约束）",
    descEn: "Full shell execution within policy",
  },
];

const PROPOSAL_TOOLS = [
  {
    name: "conch_propose_exec",
    desc: "提议变更命令（需桌面确认）",
    descEn: "Propose command (desktop approval)",
  },
  {
    name: "conch_propose_kube_rollout",
    desc: "提议 K8s restart / undo / scale",
    descEn: "Propose K8s rollout action",
  },
];

const MCP_RESOURCES = [
  { uri: "conch://sessions", desc: "活跃本地与 SSH 会话", descEn: "Active local & SSH sessions" },
  { uri: "conch://kube/contexts", desc: "已授权 K8s 上下文", descEn: "Authorized K8s contexts" },
  { uri: "conch://scheduler/anomalies", desc: "近期巡检异常记录", descEn: "Recent inspection anomalies" },
  { uri: "conch://databases", desc: "已授权 SQL / Redis 连接", descEn: "Authorized SQL & Redis connections" },
];

const MCP_PROMPTS = [
  { name: "diagnose_host", desc: "主机资源与日志排查", descEn: "Host resource & log triage" },
  { name: "diagnose_kube_workload", desc: "Pod 异常与发布排查", descEn: "K8s workload & rollout triage" },
  { name: "triage_scheduler_anomaly", desc: "计划任务异常分诊", descEn: "Scheduled anomaly triage" },
  { name: "playbook:<id>", desc: "自定义排障剧本", descEn: "Custom ops playbooks" },
];

const ENV_SCOPE_OPTIONS: {
  id: string;
  label: string;
  labelEn?: string;
  hint: string;
  hintEn: string;
  danger?: boolean;
}[] = [
  { id: "dev", label: "DEV", hint: "开发环境", hintEn: "Development environment" },
  { id: "staging", label: "STG", hint: "预发环境", hintEn: "Staging environment" },
  {
    id: "prod",
    label: "PROD",
    hint: "生产环境（默认排除）",
    hintEn: "Production environment (excluded by default)",
    danger: true,
  },
  {
    id: "untagged",
    label: "未标记",
    labelEn: "Untagged",
    hint: "未打标主机与集群",
    hintEn: "Untagged hosts and clusters",
  },
];

const PROPOSAL_TIMEOUT_OPTIONS = [
  { value: "60", label: "60 秒", labelEn: "60s" },
  { value: "120", label: "120 秒（默认）", labelEn: "120s (Default)" },
  { value: "180", label: "180 秒", labelEn: "180s" },
  { value: "300", label: "300 秒", labelEn: "300s" },
];

export function buildClientSnippet(tab: ClientTab, url: string, token: string): string {
  const safeUrl = url || "http://127.0.0.1:38921/mcp";
  const safeTok = token || "<YOUR_CONCH_MCP_TOKEN>";
  switch (tab) {
    case "claude":
      return `claude mcp add --transport http conch ${safeUrl} --header "Authorization: Bearer ${safeTok}"`;
    case "cursor":
      return JSON.stringify(
        {
          mcpServers: {
            conch: {
              url: safeUrl,
              headers: {
                Authorization: `Bearer ${safeTok}`,
              },
            },
          },
        },
        null,
        2,
      );
    case "generic":
      return JSON.stringify(
        {
          servers: {
            conch: {
              type: "http",
              url: safeUrl,
              headers: {
                Authorization: `Bearer ${safeTok}`,
              },
            },
          },
        },
        null,
        2,
      );
    case "headless":
      return JSON.stringify(
        {
          mcpServers: {
            conch: {
              command: "/Applications/Conch.app/Contents/MacOS/conch",
              args: ["mcp-serve"],
            },
          },
        },
        null,
        2,
      );
    case "stdio":
      return JSON.stringify(
        {
          mcpServers: {
            conch: {
              command: "npx",
              args: ["-y", "mcp-remote", safeUrl, "--header", `Authorization: Bearer ${safeTok}`],
            },
          },
        },
        null,
        2,
      );
  }
}

export function McpSettingsPanel({ onBusy }: { onBusy?: (busy: boolean) => void } = {}) {
  const { t, en } = useI18n();
  const [subTab, setSubTab] = useState<McpSubTab>("server");
  const [status, setStatus] = useState<McpStatusV2 | null>(null);
  const [externalServerCount, setExternalServerCount] = useState<number | null>(null);
  const [logs, setLogs] = useState<McpLogEntry[]>([]);
  const [portInput, setPortInput] = useState("38921");
  const [busy, setBusy] = useState(false);
  const setWorking = (next: boolean) => {
    setBusy(next);
    onBusy?.(next);
  };
  const [clientTab, setClientTab] = useState<ClientTab>("claude");
  const [copiedKey, setCopiedKey] = useState<string | null>(null);
  const push = useToastStore((s) => s.push);

  const refreshExternalCount = () => {
    if (typeof ipc.mcpClientList !== "function") return;
    void ipc
      .mcpClientList()
      .then((list) => setExternalServerCount(Array.isArray(list) ? list.length : 0))
      .catch(() => {});
  };

  const loadAll = async () => {
    try {
      const [s, l] = await Promise.all([ipc.mcpStatus(), ipc.mcpLogs()]);
      setStatus(s as McpStatusV2);
      setPortInput(String(s.configuredPort || 38921));
      setLogs(l ?? []);
    } catch (e) {
      push("error", t("mcp.failedToLoadMcpServer", { error: errMsg(e) }));
    }
    refreshExternalCount();
  };

  useEffect(() => {
    void loadAll();
    let disposed = false;
    const unsubStatus = listen<McpStatusV2>("mcp-status-changed", ({ payload }) => {
      if (!disposed) setStatus(payload);
    });
    const unsubActivity = listen<McpLogEntry>("mcp-activity", ({ payload }) => {
      if (!disposed && payload) {
        setLogs((prev) => [payload, ...prev.filter((x) => x.id !== payload.id)].slice(0, 100));
        setStatus((prev) =>
          prev
            ? {
                ...prev,
                requestsTotal: prev.requestsTotal + 1,
                blockedTotal: prev.blockedTotal + (payload.allowed ? 0 : 1),
              }
            : prev,
        );
      }
    });
    return () => {
      disposed = true;
      void unsubStatus.then(
        (off) => off(),
        () => {},
      );
      void unsubActivity.then(
        (off) => off(),
        () => {},
      );
    };
  }, []);

  const flashCopied = (key: string) => {
    setCopiedKey(key);
    window.setTimeout(() => setCopiedKey((cur) => (cur === key ? null : cur)), 1800);
  };

  const toggleServer = async () => {
    if (busy) return;
    setWorking(true);
    try {
      if (status?.running) {
        const next = (await ipc.mcpStop()) as McpStatusV2;
        setStatus(next);
        push("success", t("mcp.localMcpServerStopped"));
      } else {
        const parsedPort = Number(portInput.trim());
        if (!Number.isInteger(parsedPort) || parsedPort < 1024 || parsedPort > 65535) {
          push("error", t("mcp.portMustBeAnInteger"));
          return;
        }
        const next = (await ipc.mcpStart(parsedPort)) as McpStatusV2;
        setStatus(next);
        setPortInput(String(next.configuredPort));
        push("success", t("mcp.localMcpServerStarted127", { port: next.port }));
      }
    } catch (e) {
      push("error", errMsg(e));
    } finally {
      setWorking(false);
    }
  };

  const toggleAutoStart = async (enabled: boolean) => {
    if (busy) return;
    setWorking(true);
    try {
      const next = (await ipc.mcpSetAutoStart(enabled)) as McpStatusV2;
      setStatus(next);
    } catch (e) {
      push("error", t("mcp.failedToSaveStartupSetting", { error: errMsg(e) }));
    } finally {
      setWorking(false);
    }
  };

  const updatePolicy = async (patch: McpPolicyPatch) => {
    if (busy) return;
    setWorking(true);
    try {
      const next = await mcpSetPolicy(patch);
      setStatus(next);
    } catch (e) {
      push("error", t("mcp.failedToSaveMcp2", { error: errMsg(e) }));
    } finally {
      setWorking(false);
    }
  };

  const rotateToken = async () => {
    if (busy) return;
    setWorking(true);
    try {
      const next = (await ipc.mcpRotateToken()) as McpStatusV2;
      setStatus(next);
      push("success", t("mcp.mcpAuthTokenRotatedPlease"));
    } catch (e) {
      push("error", t("mcp.failedToRotateToken", { error: errMsg(e) }));
    } finally {
      setWorking(false);
    }
  };

  const copyToken = async () => {
    try {
      const token = await ipc.mcpRevealToken();
      if (!status?.tokenConfigured) {
        void ipc
          .mcpStatus()
          .then((st) => setStatus(st as McpStatusV2))
          .catch(() => {});
      }
      await navigator.clipboard.writeText(token);
      flashCopied("token");
      push("success", t("mcp.copiedMcpBearerToken"));
    } catch (e) {
      push("error", t("mcp.failedToCopyToken", { error: errMsg(e) }));
    }
  };

  const copyClientConfig = async () => {
    try {
      const token = await ipc.mcpRevealToken();
      if (!status?.tokenConfigured) {
        void ipc
          .mcpStatus()
          .then((st) => setStatus(st as McpStatusV2))
          .catch(() => {});
      }
      const url = status?.url ?? `http://127.0.0.1:${status?.port ?? 38921}/mcp`;
      const snippet = buildClientSnippet(clientTab, url, token);
      await navigator.clipboard.writeText(snippet);
      flashCopied(`cfg-${clientTab}`);
      push("success", t("mcp.copiedClientConfigWithToken"));
    } catch (e) {
      push("error", t("mcp.failedToCopyConfig", { error: errMsg(e) }));
    }
  };

  const clearLogs = async () => {
    try {
      await ipc.mcpClearLogs();
      setLogs([]);
    } catch (e) {
      push("error", errMsg(e));
    }
  };

  const allowedEnvs = status?.allowedEnvs ?? [...DEFAULT_ALLOWED_ENVS];
  const allowLocalSession = status?.allowLocalSession ?? true;
  const accessLevel: McpAccessLevel =
    status?.accessLevel === "full" || status?.accessLevel === "data_rw"
      ? status.accessLevel
      : status?.mode === "full" || status?.mode === "data_rw"
        ? status.mode
        : "readonly";
  const followSwitchedShell = status?.followSwitchedShell ?? true;
  const allowProposals = Boolean(status?.allowProposals || status?.mode === "proposals_enabled");
  const proposalTimeoutSecs = status?.proposalTimeoutSecs ?? 120;
  const prodAllowed = allowedEnvs.includes("prod");

  const toggleAllowedEnv = (envId: string) => {
    const next = allowedEnvs.includes(envId)
      ? allowedEnvs.filter((e) => e !== envId)
      : [...allowedEnvs, envId];
    void updatePolicy({ allowedEnvs: next });
  };

  const endpointUrl = status?.url ?? `http://127.0.0.1:${status?.port ?? 38921}/mcp`;
  const previewSnippet = buildClientSnippet(
    clientTab,
    endpointUrl,
    status?.tokenPreview ?? "<CLICK_COPY_TO_FILL_TOKEN>",
  );

  return (
    <div className="space-y-4 text-xs">
      {/* Dual-Tab Mode Switcher: Outbound MCP Server vs External MCP Client */}
      <div role="tablist" aria-label={t("mcp.mcpModeSwitcher")} className="grid gap-2.5 sm:grid-cols-2">
        <button
          type="button"
          role="tab"
          aria-label={t("mcp.serverOutbound")}
          aria-selected={subTab === "server"}
          onClick={() => {
            setSubTab("server");
            refreshExternalCount();
          }}
          className={`flex items-start justify-between gap-3 rounded-lg border p-3.5 text-left transition-colors ${
            subTab === "server"
              ? "border-neutral-200/40 bg-raised"
              : "border-edge bg-panel hover:border-white/[0.18] hover:bg-raised/40"
          }`}
        >
          <span className="flex min-w-0 items-start gap-2.5">
            <Radio
              size={14}
              aria-hidden="true"
              className={`mt-0.5 shrink-0 ${status?.running ? "text-ok" : "text-weak"}`}
            />
            <span className="min-w-0">
              <span className="block text-xs font-semibold text-neutral-100">
                {t("mcp.exposeLocalMcpServer")}
              </span>
            </span>
          </span>
          <span
            className={`inline-flex shrink-0 items-center gap-1.5 rounded-md border px-2 py-0.5 font-mono text-[10px] font-medium ${
              status?.running ? "border-ok/30 bg-ok/12 text-ok" : "border-edge bg-bg text-weak"
            }`}
          >
            <span
              aria-hidden="true"
              className={`h-1.5 w-1.5 rounded-full ${status?.running ? "bg-ok" : "bg-neutral-500"}`}
            />
            {status?.running ? `:${status.port}` : t("mcp.stopped")}
          </span>
        </button>

        <button
          type="button"
          role="tab"
          aria-label={t("mcp.clientExternalMcp")}
          aria-selected={subTab === "client"}
          onClick={() => setSubTab("client")}
          className={`flex items-start justify-between gap-3 rounded-lg border p-3.5 text-left transition-colors ${
            subTab === "client"
              ? "border-neutral-200/40 bg-raised"
              : "border-edge bg-panel hover:border-white/[0.18] hover:bg-raised/40"
          }`}
        >
          <span className="flex min-w-0 items-start gap-2.5">
            <Plug size={14} aria-hidden="true" className="mt-0.5 shrink-0 text-weak" />
            <span className="min-w-0">
              <span className="block text-xs font-semibold text-neutral-100">
                {t("mcp.connectExternalMcpClient")}
              </span>
            </span>
          </span>
          <span className="shrink-0 rounded-md border border-edge bg-bg px-2 py-0.5 font-mono text-[10px] font-medium tabular-nums text-neutral-300">
            {externalServerCount !== null ? t("mcp.text", { externalServerCount }) : t("mcp.manage")}
          </span>
        </button>
      </div>

      {subTab === "client" ? (
        <McpClientPanel onBusy={onBusy} />
      ) : (
        <>
          {/* 1. Service status & controls */}
          <section aria-label={t("mcp.localMcpServerControls")} className="space-y-4 ui-card p-4">
            <div className="flex flex-wrap items-center justify-between gap-3">
              <div className="flex min-w-0 flex-1 flex-wrap items-center gap-2">
                <span
                  className={`h-2 w-2 rounded-full ${status?.running ? "bg-ok" : "bg-neutral-500"}`}
                  aria-hidden="true"
                />
                <h3 className="text-xs font-semibold text-neutral-100">
                  {status?.running ? t("mcp.localMcpServerRunning") : t("mcp.localMcpServerStopped2")}
                </h3>
                {accessLevel === "full" ? (
                  <span className="inline-flex items-center gap-1 rounded-md border border-danger/35 bg-danger/12 px-2 py-0.5 text-[10px] font-medium text-danger">
                    <ShieldAlert size={11} aria-hidden="true" />
                    {t("mcp.accessLevelFullBadge")}
                  </span>
                ) : accessLevel === "data_rw" ? (
                  <span className="inline-flex items-center gap-1 rounded-md border border-warn/35 bg-warn/12 px-2 py-0.5 text-[10px] font-medium text-warn">
                    <ShieldAlert size={11} aria-hidden="true" />
                    {t("mcp.accessLevelDataRwBadge")}
                  </span>
                ) : allowProposals ? (
                  <span className="inline-flex items-center gap-1 rounded-md border border-warn/30 bg-warn/12 px-2 py-0.5 text-[10px] font-medium text-warn">
                    <ShieldAlert size={11} aria-hidden="true" />
                    {t("mcp.controlledProposalsEnabledApprovalRe")}
                  </span>
                ) : (
                  <span className="inline-flex items-center gap-1 rounded-md border border-ok/30 bg-ok/12 px-2 py-0.5 text-[10px] font-medium text-ok">
                    <ShieldCheck size={11} aria-hidden="true" />
                    {t("mcp.strictReadOnlyAutoRedacted")}
                  </span>
                )}
              </div>
              <button
                type="button"
                disabled={busy}
                onClick={() => void toggleServer()}
                className={`inline-flex shrink-0 items-center gap-1.5 rounded-md px-3.5 py-1.5 text-xs font-medium transition-colors disabled:opacity-40 ${
                  status?.running
                    ? "border border-danger/30 bg-danger/10 text-danger hover:bg-danger/15"
                    : "bg-neutral-100 text-bg hover:bg-white"
                }`}
              >
                {status?.running ? (
                  <Square size={12} aria-hidden="true" />
                ) : (
                  <Play size={12} aria-hidden="true" />
                )}
                {status?.running ? t("mcp.stopServer") : t("mcp.startServer")}
              </button>
            </div>

            <div className="grid gap-3 border-y border-edge py-3.5 sm:grid-cols-3">
              <label className="space-y-1.5">
                <span className="block text-[11px] text-weak">{t("mcp.listenPort12700")}</span>
                <input
                  aria-label={t("mcp.mcpListenPort")}
                  type="number"
                  min={1024}
                  max={65535}
                  value={portInput}
                  disabled={busy || status?.running}
                  onChange={(e) => setPortInput(e.currentTarget.value)}
                  className="conch-input-glass w-full rounded-md px-2.5 py-1.5 font-mono text-xs text-neutral-100 disabled:opacity-50"
                />
              </label>
              <div className="space-y-1.5">
                <span className="block text-[11px] text-weak">{t("mcp.endpointUrl")}</span>
                <div className="truncate rounded-md border border-edge bg-bg px-2.5 py-1.5 font-mono text-xs text-neutral-200 select-all">
                  {endpointUrl}
                </div>
              </div>
              <div className="space-y-1.5">
                <span className="block text-[11px] text-weak">{t("mcp.sessionStats")}</span>
                <div className="flex items-center justify-between gap-3 rounded-md border border-edge bg-bg px-2.5 py-1.5 font-mono text-xs tabular-nums">
                  <span className="text-neutral-200">
                    {t("mcp.calls", { value: status?.requestsTotal ?? 0 })}
                  </span>
                  <span className="text-warn">{t("mcp.blocked", { value: status?.blockedTotal ?? 0 })}</span>
                </div>
              </div>
            </div>

            <label className="flex cursor-pointer items-center justify-between gap-4">
              <div className="min-w-0">
                <span className="block font-medium text-neutral-100">{t("mcp.autoStartLocalMcpServer")}</span>
              </div>
              <input
                type="checkbox"
                checked={!!status?.autoStart}
                disabled={busy}
                onChange={(e) => void toggleAutoStart(e.currentTarget.checked)}
                className="conch-switch conch-switch-ok shrink-0"
              />
            </label>

            {status?.lastError && (
              <p
                role="alert"
                className="rounded-lg border border-danger/30 bg-danger/12 px-3.5 py-2 text-[11px] text-danger"
              >
                {status.lastError}
              </p>
            )}
          </section>

          {/* 2. MCP 2.0 Scope & Approval Policy */}
          <section
            aria-label={t("mcp.mcp20ScopeApproval")}
            className="divide-y divide-edge overflow-hidden ui-card"
          >
            <div className="flex items-center gap-2 px-4 py-3">
              <ShieldCheck size={14} className="shrink-0 text-weak" aria-hidden="true" />
              <h3 className="text-xs font-semibold text-neutral-100">{t("mcp.mcp20ScopeApproval")}</h3>
            </div>

            <div className="flex flex-wrap items-center justify-between gap-3 px-4 py-3.5">
              <span className="text-[11px] font-medium text-neutral-300">{t("mcp.accessLevel")}</span>
              <div
                role="radiogroup"
                aria-label={t("mcp.accessLevel")}
                className="inline-flex gap-1 rounded-md border border-edge bg-bg p-0.5"
              >
                {(
                  [
                    {
                      id: "readonly",
                      label: t("mcp.accessLevelReadonly"),
                      tip: t("mcp.accessLevelReadonlyTip"),
                      activeCls: "border-ok/35 bg-ok/12 text-ok",
                    },
                    {
                      id: "data_rw",
                      label: t("mcp.accessLevelDataRw"),
                      tip: t("mcp.accessLevelDataRwTip"),
                      activeCls: "border-warn/40 bg-warn/12 text-warn",
                    },
                    {
                      id: "full",
                      label: t("mcp.accessLevelFull"),
                      tip: t("mcp.accessLevelFullTip"),
                      activeCls: "border-danger/40 bg-danger/12 text-danger",
                    },
                  ] as const
                ).map((opt) => {
                  const active = accessLevel === opt.id;
                  return (
                    <button
                      key={opt.id}
                      type="button"
                      role="radio"
                      aria-checked={active}
                      disabled={busy}
                      title={opt.tip}
                      onClick={() => {
                        if (!active) void updatePolicy({ accessLevel: opt.id });
                      }}
                      className={`rounded border px-2.5 py-1 text-[11px] font-medium transition-colors disabled:opacity-50 ${
                        active ? opt.activeCls : "border-transparent text-weak hover:text-neutral-200"
                      }`}
                    >
                      {opt.label}
                    </button>
                  );
                })}
              </div>
            </div>

            <div className="space-y-3 px-4 py-3.5">
              <div className="text-[11px] font-medium text-neutral-300">
                {t("mcp.allowedEnvironmentScope")}
              </div>
              <div className="flex flex-wrap gap-2">
                {ENV_SCOPE_OPTIONS.map((env) => {
                  const active = allowedEnvs.includes(env.id);
                  return (
                    <button
                      key={env.id}
                      type="button"
                      disabled={busy}
                      aria-pressed={active}
                      title={en ? env.hintEn : env.hint}
                      onClick={() => toggleAllowedEnv(env.id)}
                      className={`inline-flex items-center gap-1.5 rounded-md border px-2.5 py-1 text-[11px] font-medium transition-colors disabled:opacity-50 ${
                        active
                          ? env.danger
                            ? "border-danger/45 bg-danger/12 text-danger"
                            : "border-neutral-200/40 bg-raised text-neutral-100"
                          : "border-edge bg-bg/60 text-weak hover:border-white/[0.18] hover:text-neutral-200"
                      }`}
                    >
                      <span
                        className={`h-1.5 w-1.5 rounded-full ${
                          active ? (env.danger ? "bg-danger" : "bg-neutral-200") : "bg-neutral-600"
                        }`}
                      />
                      <span>{en && env.labelEn ? env.labelEn : env.label}</span>
                    </button>
                  );
                })}
                <button
                  type="button"
                  disabled={busy}
                  aria-pressed={allowLocalSession}
                  title={t("mcp.allowExternalMcpClientsTo")}
                  onClick={() => void updatePolicy({ allowLocalSession: !allowLocalSession })}
                  className={`inline-flex items-center gap-1.5 rounded-md border px-2.5 py-1 text-[11px] font-medium transition-colors disabled:opacity-50 ${
                    allowLocalSession
                      ? "border-ok/30 bg-ok/12 text-ok"
                      : "border-edge bg-bg/60 text-weak hover:border-white/[0.18] hover:text-neutral-200"
                  }`}
                >
                  <span
                    className={`h-1.5 w-1.5 rounded-full ${allowLocalSession ? "bg-ok" : "bg-neutral-600"}`}
                  />
                  <span>{t("mcp.localShell")}</span>
                </button>
              </div>
              {prodAllowed && (
                <p className="flex items-center gap-1.5 rounded-lg border border-danger/30 bg-danger/12 px-3 py-2 text-[11px] text-danger">
                  <AlertTriangle size={12} className="shrink-0" aria-hidden="true" />
                  <span>{t("mcp.prodEnvironmentIsExposedTo")}</span>
                </p>
              )}
            </div>

            <div className="px-4 py-3">
              <label
                className="flex cursor-pointer items-center justify-between gap-4"
                title={t("mcp.followSwitchedShellTip")}
              >
                <span className="font-medium text-neutral-100">{t("mcp.followSwitchedShell")}</span>
                <input
                  type="checkbox"
                  checked={followSwitchedShell}
                  disabled={busy}
                  onChange={(e) => void updatePolicy({ followSwitchedShell: e.currentTarget.checked })}
                  className="conch-switch conch-switch-ok shrink-0"
                />
              </label>
            </div>

            <div className="grid gap-4 px-4 py-3.5 sm:grid-cols-[minmax(0,1fr)_180px] sm:items-center">
              <label
                className="flex cursor-pointer items-center justify-between gap-4"
                title={t("mcp.controlledProposalsTip")}
              >
                <span className="flex min-w-0 flex-wrap items-center gap-2 font-medium text-neutral-100">
                  <span>{t("mcp.enableControlledChangeProposals")}</span>
                  <span className="rounded-md border border-warn/30 bg-warn/12 px-1.5 py-0.5 text-[10px] font-medium text-warn">
                    {t("mcp.offByDefaultDesktopApproval")}
                  </span>
                </span>
                <input
                  type="checkbox"
                  checked={allowProposals}
                  disabled={busy}
                  onChange={(e) => void updatePolicy({ allowProposals: e.currentTarget.checked })}
                  className="conch-switch conch-switch-warn shrink-0"
                />
              </label>

              <div className="space-y-1.5">
                <span className="block text-[11px] font-medium text-neutral-300">
                  {t("mcp.approvalTimeout")}
                </span>
                <Select
                  aria-label={t("mcp.proposalApprovalTimeout")}
                  className="w-full"
                  value={String(proposalTimeoutSecs)}
                  disabled={busy}
                  options={PROPOSAL_TIMEOUT_OPTIONS.map((o) => ({
                    value: o.value,
                    label: en ? o.labelEn : o.label,
                  }))}
                  onValueChange={(v) => void updatePolicy({ proposalTimeoutSecs: Number(v) })}
                />
              </div>
            </div>
          </section>

          {/* 3. Token & One-click client configuration */}
          <section aria-label={t("mcp.oneClickExternalClientSetup")} className="space-y-3.5 ui-card p-4">
            <div className="flex flex-wrap items-center justify-between gap-3">
              <div className="flex items-center gap-2">
                <Terminal size={14} className="shrink-0 text-weak" aria-hidden="true" />
                <h3 className="text-xs font-semibold text-neutral-100">
                  {t("mcp.oneClickExternalClientSetup")}
                </h3>
              </div>
              <div className="flex items-center gap-2">
                <button type="button" onClick={() => void copyToken()} className={secondaryBtnCls}>
                  {copiedKey === "token" ? (
                    <Check size={12} className="text-ok" aria-hidden="true" />
                  ) : (
                    <Copy size={12} aria-hidden="true" />
                  )}
                  {t("mcp.copyToken")}
                </button>
                <button
                  type="button"
                  disabled={busy}
                  onClick={() => void rotateToken()}
                  className={secondaryBtnCls}
                >
                  <RefreshCw size={12} aria-hidden="true" />
                  {t("mcp.rotateToken")}
                </button>
              </div>
            </div>

            <div className="flex flex-wrap items-center justify-between gap-2">
              <div
                className="inline-flex gap-0.5 rounded-md border border-edge bg-bg p-0.5"
                role="tablist"
                aria-label={t("mcp.clientType")}
              >
                {(
                  [
                    { id: "claude", label: "Claude Code" },
                    { id: "cursor", label: "Cursor" },
                    { id: "generic", label: "Codex / HTTP" },
                    { id: "headless", label: t("mcp.headlessCli") },
                    { id: "stdio", label: t("mcp.stdioBridge") },
                  ] as { id: ClientTab; label: string }[]
                ).map((item) => (
                  <button
                    key={item.id}
                    type="button"
                    role="tab"
                    aria-selected={clientTab === item.id}
                    onClick={() => setClientTab(item.id)}
                    className={`rounded px-2.5 py-1 text-[11px] transition-colors ${
                      clientTab === item.id
                        ? "bg-raised font-medium text-neutral-100"
                        : "text-weak hover:text-neutral-200"
                    }`}
                  >
                    {item.label}
                  </button>
                ))}
              </div>

              <button
                type="button"
                onClick={() => void copyClientConfig()}
                className="inline-flex items-center gap-1.5 rounded-md bg-neutral-100 px-3 py-1.5 text-[11px] font-medium text-bg transition-colors hover:bg-white"
              >
                {copiedKey === `cfg-${clientTab}` ? (
                  <Check size={12} className="text-bg" aria-hidden="true" />
                ) : (
                  <Copy size={12} aria-hidden="true" />
                )}
                {t("mcp.copyFullConfig")}
              </button>
            </div>

            <pre className="overflow-x-auto rounded-md border border-edge bg-bg p-3.5 font-mono text-[11px] leading-5 text-neutral-200">
              {previewSnippet}
            </pre>
          </section>

          {/* 4. Exposed Tools (collapsed by default to keep settings scannable) */}
          <details aria-label={t("mcp.exposedTools")} className="group ui-card">
            <summary className="flex cursor-pointer list-none items-center justify-between gap-3 px-4 py-3 [&::-webkit-details-marker]:hidden">
              <div className="flex min-w-0 items-center gap-2">
                <Wrench size={14} className="shrink-0 text-weak" aria-hidden="true" />
                <h3 className="truncate text-xs font-semibold text-neutral-100">
                  {t("mcp.exposedToolsSummary", {
                    readonlyCount: READONLY_TOOLS.length,
                    uiCount: UI_COOPERATIVE_TOOLS.length,
                    proposalSuffix: allowProposals
                      ? t("mcp.exposedToolsProposalSuffix", { count: PROPOSAL_TOOLS.length })
                      : "",
                  })}
                </h3>
              </div>
              <ChevronDown
                size={14}
                aria-hidden="true"
                className="shrink-0 text-weak transition-transform group-open:rotate-180"
              />
            </summary>
            <div className="space-y-3 border-t border-edge p-4">
              <div className="grid gap-1.5 sm:grid-cols-2">
                {READONLY_TOOLS.map((tool) => (
                  <div
                    key={tool.name}
                    className="flex items-baseline justify-between gap-2 rounded-md border border-edge bg-bg/60 px-2.5 py-1.5"
                  >
                    <code className="shrink-0 font-mono text-[11px] font-medium text-neutral-100">
                      {tool.name}
                    </code>
                    <span className="truncate text-[10.5px] text-weak">{en ? tool.descEn : tool.desc}</span>
                  </div>
                ))}
              </div>
              <div className="space-y-2 border-t border-edge pt-3">
                <div className="flex items-center justify-between gap-2">
                  <h4 className="text-[11px] font-semibold text-neutral-200">
                    {t("mcp.uiCooperativeTitle")}
                  </h4>
                  <span className="rounded border border-accent/30 bg-accent/10 px-1.5 py-0.5 text-[10px] font-medium text-accent">
                    {t("mcp.uiCooperativeBadge")}
                  </span>
                </div>
                <div className="grid gap-1.5 sm:grid-cols-2">
                  {UI_COOPERATIVE_TOOLS.map((tool) => (
                    <div
                      key={tool.name}
                      className="flex items-baseline justify-between gap-2 rounded-md border border-edge bg-bg/60 px-2.5 py-1.5"
                    >
                      <code className="shrink-0 font-mono text-[11px] font-medium text-accent">
                        {tool.name}
                      </code>
                      <span className="truncate text-[10.5px] text-weak">{en ? tool.descEn : tool.desc}</span>
                    </div>
                  ))}
                </div>
              </div>
              <div className="space-y-2 border-t border-edge pt-3">
                <h4 className="text-[11px] font-semibold text-neutral-200">{t("mcp.writeToolsTitle")}</h4>
                <div className="grid gap-1.5 sm:grid-cols-2">
                  {WRITE_TOOLS.map((tool) => {
                    const active =
                      tool.tier === "data_rw"
                        ? accessLevel === "data_rw" || accessLevel === "full"
                        : accessLevel === "full";
                    const tone =
                      tool.tier === "full"
                        ? active
                          ? "border-danger/35 bg-danger/10"
                          : "border-edge bg-bg/40 opacity-65"
                        : active
                          ? "border-warn/35 bg-warn/10"
                          : "border-edge bg-bg/40 opacity-65";
                    return (
                      <div key={tool.name} className={`rounded-md border px-2.5 py-1.5 ${tone}`}>
                        <div className="flex items-center justify-between gap-2">
                          <code
                            className={`font-mono text-[11px] font-medium ${
                              tool.tier === "full" ? "text-danger" : "text-warn"
                            }`}
                          >
                            {tool.name}
                          </code>
                          <span className="rounded border border-edge bg-raised px-1.5 py-0.5 text-[10px] font-medium text-weak">
                            {active ? t("mcp.enabled") : t("mcp.disabled")}
                          </span>
                        </div>
                        <p className="mt-0.5 truncate text-[10.5px] text-weak">
                          {en ? tool.descEn : tool.desc}
                        </p>
                      </div>
                    );
                  })}
                </div>
              </div>
              <div className="grid gap-1.5 border-t border-edge pt-3 sm:grid-cols-2">
                {PROPOSAL_TOOLS.map((tool) => (
                  <div
                    key={tool.name}
                    className={`rounded-md border px-2.5 py-1.5 ${
                      allowProposals ? "border-warn/30 bg-warn/10" : "border-edge bg-bg/40 opacity-65"
                    }`}
                  >
                    <div className="flex items-center justify-between gap-2">
                      <code className="font-mono text-[11px] font-medium text-warn">{tool.name}</code>
                      <span className="rounded border border-edge bg-raised px-1.5 py-0.5 text-[10px] font-medium text-weak">
                        {allowProposals ? t("mcp.enabledApproval") : t("mcp.disabled")}
                      </span>
                    </div>
                    <p className="mt-0.5 truncate text-[10.5px] text-weak">{en ? tool.descEn : tool.desc}</p>
                  </div>
                ))}
              </div>
            </div>
          </details>

          {/* 5. MCP Resources & Prompts Reference (collapsed by default) */}
          <details aria-label={t("mcp.mcpResourcesPrompts")} className="group ui-card">
            <summary className="flex cursor-pointer list-none items-center justify-between gap-3 px-4 py-3 [&::-webkit-details-marker]:hidden">
              <div className="flex min-w-0 items-center gap-2">
                <Database size={14} className="shrink-0 text-weak" aria-hidden="true" />
                <h3 className="truncate text-xs font-semibold text-neutral-100">
                  {t("mcp.mcpResourcesPrompts")}
                </h3>
                <span className="rounded border border-edge bg-bg px-1.5 py-0.5 font-mono text-[10px] text-weak">
                  {MCP_RESOURCES.length + MCP_PROMPTS.length}
                </span>
              </div>
              <ChevronDown
                size={14}
                aria-hidden="true"
                className="shrink-0 text-weak transition-transform group-open:rotate-180"
              />
            </summary>
            <div className="grid gap-4 border-t border-edge p-4 sm:grid-cols-2">
              <div className="space-y-2">
                <h4 className="flex items-center gap-2 text-[11px] font-semibold text-neutral-200">
                  <Database size={13} className="shrink-0 text-weak" aria-hidden="true" />
                  {t("mcp.mcpResourcesReadOnlyContext")}
                </h4>
                <ul className="divide-y divide-edge">
                  {MCP_RESOURCES.map((res) => (
                    <li
                      key={res.uri}
                      className="flex items-baseline justify-between gap-2 py-1.5 first:pt-0 last:pb-0"
                    >
                      <code className="shrink-0 font-mono text-[11px] text-neutral-100">{res.uri}</code>
                      <span className="truncate text-[10.5px] text-weak">{en ? res.descEn : res.desc}</span>
                    </li>
                  ))}
                </ul>
              </div>
              <div className="space-y-2">
                <h4 className="flex items-center gap-2 text-[11px] font-semibold text-neutral-200">
                  <BookOpen size={13} className="shrink-0 text-weak" aria-hidden="true" />
                  {t("mcp.mcpPromptsSreTemplates")}
                </h4>
                <ul className="divide-y divide-edge">
                  {MCP_PROMPTS.map((p) => (
                    <li
                      key={p.name}
                      className="flex items-baseline justify-between gap-2 py-1.5 first:pt-0 last:pb-0"
                    >
                      <code className="shrink-0 font-mono text-[11px] text-neutral-100">{p.name}</code>
                      <span className="truncate text-[10.5px] text-weak">{en ? p.descEn : p.desc}</span>
                    </li>
                  ))}
                </ul>
              </div>
            </div>
          </details>

          {/* 6. Live MCP Activity Stream */}
          <section aria-label={t("mcp.liveMcpActivityLog")} className="overflow-hidden ui-card">
            <div className="flex items-center justify-between gap-2 border-b border-edge px-4 py-3">
              <div className="flex items-center gap-2">
                <Activity size={14} className="shrink-0 text-weak" aria-hidden="true" />
                <h3 className="text-xs font-semibold text-neutral-100">
                  {t("mcp.liveActivityStreamLast", { count: logs.length })}
                </h3>
              </div>
              {logs.length > 0 && (
                <button type="button" onClick={() => void clearLogs()} className={secondaryBtnCls}>
                  <Trash2 size={12} aria-hidden="true" />
                  {t("mcp.clearLog")}
                </button>
              )}
            </div>
            {logs.length === 0 ? (
              <p className="px-4 py-6 text-center text-[11px] text-weak">{t("mcp.noExternalMcpCallsYet")}</p>
            ) : (
              <ul className="max-h-64 divide-y divide-edge overflow-y-auto">
                {logs.map((entry) => (
                  <li
                    key={entry.id}
                    className="flex flex-wrap items-center justify-between gap-2 px-4 py-2.5 text-[11px] transition-colors hover:bg-raised/35"
                  >
                    <div className="min-w-0 flex-1">
                      <div className="flex items-center gap-2">
                        <span
                          className={`rounded-md border px-1.5 py-0.5 text-[10px] font-medium ${
                            entry.allowed
                              ? "border-ok/30 bg-ok/12 text-ok"
                              : "border-danger/30 bg-danger/12 text-danger"
                          }`}
                        >
                          {entry.allowed ? t("mcp.allowed") : t("mcp.blocked2")}
                        </span>
                        <code className="font-mono text-neutral-100">{entry.tool}</code>
                        <span className="truncate font-mono text-[10px] text-weak">{entry.target}</span>
                      </div>
                      <p className="mt-1 truncate font-mono text-[10.5px] text-weak">{entry.summary}</p>
                    </div>
                    <div className="shrink-0 text-right font-mono text-[10px] text-weak tabular-nums">
                      <div>{entry.durationMs} ms</div>
                      <div>{new Date(entry.timestampMs).toLocaleTimeString()}</div>
                    </div>
                  </li>
                ))}
              </ul>
            )}
          </section>
        </>
      )}
    </div>
  );
}
