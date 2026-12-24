import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  Activity,
  Bot,
  CheckCircle2,
  Clock,
  Download,
  ExternalLink,
  RefreshCw,
  Search,
  TriangleAlert,
  X,
} from "lucide-react";
import { ipc, type KubeClusterHealthReport, type KubeHealthFinding } from "../../lib/ipc";
import type { KubeScope } from "../../lib/kube";
import { askAi, askAiAboutKubeResource } from "../../lib/agent/askAi";
import { useI18n } from "../../lib/i18n";
import { useToastStore } from "../../stores/toast";
import { Select } from "../Select";
import { useExperimentalFeatures } from "../../lib/experimental";

function formatReportMarkdown(label: string, scope: KubeScope, report: KubeClusterHealthReport): string {
  const nsLabel = report.namespace || "全部命名空间";
  const lines = [
    `# Kubernetes 集群健康巡检报告`,
    ``,
    `- 集群：${label} (${scope.context})`,
    `- 范围：${nsLabel}`,
    `- 健康评分：${report.score} / 100`,
    `- 节点：${report.counts.nodesTotal} 总计（${report.counts.nodesUnhealthy} 异常）`,
    `- Pod：${report.counts.podsTotal} 总计（${report.counts.podsUnhealthy} 异常）`,
    `- Deployment：${report.counts.deploymentsTotal} 总计（${report.counts.deploymentsUnhealthy} 异常）`,
    `- PVC：${report.counts.pvcsTotal} 总计（${report.counts.pvcsPending} 异常）`,
    `- Warning 事件：${report.counts.warningEvents}`,
    ``,
    `## 发现项 (${report.findings.length})`,
    ``,
  ];
  if (report.findings.length === 0) {
    lines.push("未发现异常，集群状态健康。");
  } else {
    for (const f of report.findings) {
      const target = f.namespace ? `${f.namespace}/${f.name}` : f.name;
      lines.push(
        `- **[${f.severity.toUpperCase()}] [${f.category}]** \`${target}\`: ${f.summary}${f.detail ? ` — ${f.detail}` : ""}`,
      );
    }
  }
  return lines.join("\n");
}

export function KubernetesHealthAudit({
  scope,
  label,
  onClose,
  onOpenFinding,
}: {
  scope: KubeScope;
  label: string;
  onClose: () => void;
  onOpenFinding?: (finding: KubeHealthFinding) => void;
}) {
  const [experimental] = useExperimentalFeatures();
  const { t } = useI18n();
  const [report, setReport] = useState<KubeClusterHealthReport | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState("");
  const [severity, setSeverity] = useState<"all" | "critical" | "warning">("all");
  const [search, setSearch] = useState("");
  const [exported, setExported] = useState(false);
  const [scheduleMins, setScheduleMins] = useState<number>(0);
  const lastScoreRef = useRef<number | null>(null);
  const pushToast = useToastStore((s) => s.push);
  const scopeContext = scope.context;
  const scopeNamespace = scope.namespace;
  const scopeProfile = scope.profile ?? "";
  const scopeConnectionId = scope.connectionId ?? "";
  const scopeKey = JSON.stringify([scopeContext, scopeNamespace, scopeProfile, scopeConnectionId]);
  const scopeRef = useRef<KubeScope>(scope);
  scopeRef.current = scope;
  const requestSeqRef = useRef(0);
  const mountedRef = useRef(true);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  const load = useCallback(
    async (fromSchedule = false) => {
      const seq = ++requestSeqRef.current;
      setLoading(true);
      setError("");
      setExported(false);
      try {
        const res = await ipc.kubeHealthReport(scopeRef.current);
        if (!mountedRef.current || seq !== requestSeqRef.current) return;
        if (fromSchedule && lastScoreRef.current !== null && res.score < lastScoreRef.current) {
          pushToast(
            "error",
            `定时巡检预警：${label} 健康评分降至 ${res.score}/100（发现 ${res.findings.length} 项异常）`,
          );
        }
        lastScoreRef.current = res.score;
        setReport(res);
      } catch (e) {
        if (mountedRef.current && seq === requestSeqRef.current) setError(String(e));
      } finally {
        if (mountedRef.current && seq === requestSeqRef.current) setLoading(false);
      }
    },
    [scopeKey, label, pushToast],
  );

  useEffect(() => {
    void load(false);
  }, [load]);

  useEffect(() => {
    if (!scheduleMins) return;
    const timer = window.setInterval(() => {
      void load(true);
    }, scheduleMins * 60_000);
    return () => window.clearInterval(timer);
  }, [scheduleMins, load]);

  const filtered = useMemo(() => {
    if (!report) return [];
    const q = search.trim().toLowerCase();
    return report.findings.filter((f) => {
      if (severity !== "all" && f.severity !== severity) return false;
      if (q && !`${f.category} ${f.name} ${f.namespace} ${f.summary} ${f.detail}`.toLowerCase().includes(q))
        return false;
      return true;
    });
  }, [report, severity, search]);

  async function handleExport() {
    if (!report) return;
    const md = formatReportMarkdown(label, scope, report);
    const filename = `k8s-health-${(scope.context || "cluster").replace(/[^a-zA-Z0-9_-]/g, "_")}.md`;
    const ok = await ipc.kubeExportLog(filename, md);
    if (ok) setExported(true);
  }

  function handleAskAiAll() {
    if (!report) return;
    const top = report.findings
      .slice(0, 12)
      .map((f, i) => {
        const target = f.namespace ? `${f.namespace}/${f.name}` : f.name;
        return `${i + 1}. [${f.severity}] ${f.category} ${target}: ${f.summary}${f.detail ? ` (${f.detail.slice(0, 120)})` : ""}`;
      })
      .join("\n");
    const prompt = `请对 Kubernetes 集群 ${label}（context="${scope.context}"，范围：${report.namespace || "全部命名空间"}）执行全集群健康根因诊断并给出安全可执行的修复方案。\n当前健康评分：${report.score}/100，发现 ${report.findings.length} 项异常。\n请优先使用 kubernetes_query 核实以下关键异常并按优先级排序：\n${top || "当前无异常项，请给出稳定性巡检建议。"}`;
    askAi({ prompt, kubeScope: scope });
  }

  return (
    <section aria-label="全集群健康巡检" className="min-w-0 p-4 text-xs">
      <div className="mb-3 flex flex-wrap items-center justify-between gap-2">
        <div className="flex min-w-0 items-center gap-2">
          <Activity size={15} className="shrink-0 text-weak" aria-hidden="true" />
          <h3 className="shrink-0 text-sm font-medium">{t("kube.audit.title")}</h3>
          {report && (
            <span className="shrink-0 font-mono tabular-nums">
              {t("kube.audit.score", { score: report.score })}
            </span>
          )}
          <span className="truncate text-[11px] text-weak" title={label}>
            {scope.namespace || t("kube.security.allNamespaces")}
          </span>
        </div>
        <div className="flex flex-wrap items-center gap-1.5">
          {report && (
            <>
              <button
                type="button"
                aria-label="一键 AI 根因诊断"
                className="toolbar-button"
                onClick={handleAskAiAll}
              >
                <Bot size={13} aria-hidden="true" />
                {t("kube.overview.aiDiagnose")}
              </button>
              <button type="button" className="toolbar-button" onClick={() => void handleExport()}>
                <Download size={13} aria-hidden="true" />
                {exported ? "已导出报告" : "导出报告"}
              </button>
            </>
          )}
          {experimental.k8sMultiCluster && (
            <div
              className="inline-flex items-center gap-1.5 text-[11px] text-weak"
              title="开启本机定时自动巡检，评分下降时自动预警"
            >
              <Clock size={12} aria-hidden="true" />
              <Select
                aria-label="定时巡检间隔"
                value={String(scheduleMins)}
                onValueChange={(v) => setScheduleMins(Number(v))}
                options={[
                  { value: "0", label: "定时关闭" },
                  { value: "5", label: "每 5 分钟" },
                  { value: "15", label: "每 15 分钟" },
                  { value: "30", label: "每 30 分钟" },
                ]}
              />
            </div>
          )}
          <button
            type="button"
            className="toolbar-button"
            disabled={loading}
            onClick={() => void load(false)}
          >
            <RefreshCw size={13} className={loading ? "animate-spin" : ""} aria-hidden="true" />
            重新巡检
          </button>
          <button type="button" className="toolbar-button" aria-label="关闭全集群健康巡检" onClick={onClose}>
            <X size={14} aria-hidden="true" />
          </button>
        </div>
      </div>

      {error && (
        <div
          role="alert"
          className="mb-3 flex items-center gap-1.5 rounded-md border border-danger/30 bg-danger/10 px-3 py-2 text-danger"
        >
          <TriangleAlert size={13} aria-hidden="true" />
          <span>巡检失败：{error}</span>
        </div>
      )}

      {report && (
        <div className="kube-summary-strip mb-3">
          {[
            {
              label: t("kube.nav.res.nodes"),
              total: report.counts.nodesTotal,
              bad: report.counts.nodesUnhealthy,
              badLabel: "异常",
            },
            {
              label: "Pod",
              total: report.counts.podsTotal,
              bad: report.counts.podsUnhealthy,
              badLabel: "异常",
            },
            {
              label: "Deployment",
              total: report.counts.deploymentsTotal,
              bad: report.counts.deploymentsUnhealthy,
              badLabel: "异常",
            },
            {
              label: "PVC",
              total: report.counts.pvcsTotal,
              bad: report.counts.pvcsPending,
              badLabel: "待定",
            },
            {
              label: t("kube.audit.warningEvents"),
              total: report.counts.warningEvents,
            },
          ].map((item) => (
            <div key={item.label}>
              <div className="text-[11px] text-weak">{item.label}</div>
              <div className="mt-1 flex flex-wrap items-baseline justify-between gap-x-2">
                <span className="font-mono text-base font-medium tabular-nums">{item.total}</span>
                {item.bad != null && item.bad > 0 && (
                  <span className="text-[11px] text-warn">
                    {item.badLabel} {item.bad}
                  </span>
                )}
              </div>
            </div>
          ))}
        </div>
      )}

      {report && (
        <div className="mb-2.5 flex flex-wrap items-center justify-between gap-2">
          <div className="flex items-center gap-1 rounded-md border border-edge bg-panel p-0.5">
            {(["all", "critical", "warning"] as const).map((level) => (
              <button
                key={level}
                type="button"
                aria-pressed={severity === level}
                className={`rounded px-2.5 py-1 text-[11px] transition ${
                  severity === level ? "bg-raised text-white font-medium" : "text-weak hover:text-neutral-200"
                }`}
                onClick={() => setSeverity(level)}
              >
                {level === "all" ? "全部" : level === "critical" ? "严重" : "警告"}
              </button>
            ))}
          </div>
          <div className="relative">
            <Search
              size={12}
              className="pointer-events-none absolute left-2.5 top-1/2 -translate-y-1/2 text-weak"
              aria-hidden="true"
            />
            <input
              type="search"
              value={search}
              onChange={(e) => setSearch(e.currentTarget.value)}
              placeholder="筛选异常项..."
              aria-label="筛选健康巡检异常"
              className="h-7 w-48 rounded-md border border-edge bg-panel pl-7 pr-2 text-xs outline-none focus:border-accent"
            />
          </div>
        </div>
      )}

      {loading && !report ? (
        <div className="py-6 text-center text-weak">正在并行巡检集群资源与事件…</div>
      ) : report && filtered.length === 0 ? (
        <div role="status" className="flex items-center justify-center gap-2 py-6 text-weak">
          {!report.findings.length && !error && (
            <CheckCircle2 size={14} className="text-ok" aria-hidden="true" />
          )}
          <span>
            {report.findings.length || error ? t("kube.audit.noMatches") : t("kube.issues.healthy")}
          </span>
        </div>
      ) : (
        <ul className="divide-y divide-edge border-y border-edge">
          {filtered.map((f, idx) => (
            <li
              key={`${f.category}-${f.namespace}-${f.name}-${idx}`}
              className="kube-health-row px-2 py-1.5 hover:bg-raised/40"
            >
              <span className={f.severity === "critical" ? "text-danger" : "text-warn"}>
                {t(f.severity === "critical" ? "kube.issues.critical" : "kube.issues.warning")}
              </span>
              <span className="truncate text-weak" title={f.category}>
                {f.category}
              </span>
              <span className="truncate font-mono" title={[f.namespace, f.name].filter(Boolean).join("/")}>
                {f.namespace ? `${f.namespace}/${f.name}` : f.name}
              </span>
              <div className="min-w-0">
                <p className="truncate" title={f.summary}>
                  {f.summary}
                </p>
                {f.detail && f.detail.trim() !== f.summary.trim() && (
                  <p className="truncate text-[11px] text-weak" title={f.detail}>
                    {f.detail}
                  </p>
                )}
              </div>
              <div className="flex shrink-0 items-center gap-1">
                {onOpenFinding && (
                  <button type="button" className="toolbar-button" onClick={() => onOpenFinding(f)}>
                    <ExternalLink size={12} aria-hidden="true" />
                    查看
                  </button>
                )}
                <button
                  type="button"
                  className="toolbar-button text-accent"
                  onClick={() =>
                    askAiAboutKubeResource({
                      scope,
                      clusterName: label,
                      kind: f.category.toLowerCase(),
                      name: f.name,
                      namespace: f.namespace || scope.namespace,
                      status: f.summary,
                      extra: f.detail || undefined,
                    })
                  }
                >
                  <Bot size={12} aria-hidden="true" />问 AI
                </button>
              </div>
            </li>
          ))}
        </ul>
      )}
    </section>
  );
}
