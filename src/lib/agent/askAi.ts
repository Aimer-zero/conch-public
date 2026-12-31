// Cross-panel "Ask AI" bridge: any K8s, Docker/Compose, or log panel can open the
// Agent with structured context instead of running a one-shot read-only summary.
import type { KubeScope } from "../kube";

export interface AskAiRequest {
  prompt: string;
  intent?: "diagnose" | "advice";
  selection?: string;
  /** SSH sessionId for remote host / Compose; omit for local terminal (local kubeconfig / Docker). */
  sessionId?: string;
  /** Preserve the cluster origin across panels and detached windows. */
  kubeScope?: KubeScope;
  autoSend?: boolean;
  /** How to route when target tab already has a conversation: prompt user (default), start new, or append to current. */
  sessionMode?: "ask" | "new" | "current";
}

export const ASK_AI_EVENT = "conch-ask-ai";

export function askAi(request: AskAiRequest) {
  window.dispatchEvent(new CustomEvent<AskAiRequest>(ASK_AI_EVENT, { detail: request }));
}

function kubeScopePrefix(scope: KubeScope, clusterName?: string): string {
  const parts = [];
  if (clusterName) parts.push(`集群 ${clusterName}`);
  if (scope.context) parts.push(`context=${scope.context}`);
  if (scope.namespace) parts.push(`namespace=${scope.namespace}`);
  if (scope.profile) parts.push(`kubeconfig 凭据源=${scope.profile}`);
  return parts.length ? `（${parts.join("，")}）` : "";
}

export function askAiAboutKubeResource(opts: {
  scope: KubeScope;
  clusterName?: string;
  kind: string;
  name: string;
  namespace?: string;
  status?: string;
  selection?: string;
  extra?: string;
}) {
  const ns = opts.namespace || opts.scope.namespace;
  const target = ns ? `${opts.kind}/${opts.name}（命名空间 ${ns}）` : `${opts.kind}/${opts.name}`;
  const ctxHint = opts.scope.profile
    ? `注意：该集群来自独立接入源（${opts.scope.profile}），若执行目标的 kubeconfig 不含 context="${opts.scope.context}"，请先确认可用 context 或说明需切换 kubeconfig`
    : opts.scope.context
      ? `请指定 context="${opts.scope.context}"`
      : "使用当前 kubeconfig context";
  const statusLine = opts.status ? `当前状态：${opts.status}。` : "";
  const extraLine = opts.extra ? `\n补充信息：${opts.extra}` : "";
  const linkHint = opts.scope.context
    ? `\n当回复提及具体 K8s 资源时，请渲染为可点击链接 \`[资源名](conch://app/resource?cluster=${encodeURIComponent(opts.scope.context)}&type=<plural>&namespace=<ns>&name=<name>)\`（集群级资源省略 namespace）。`
    : "";
  const prompt = `排查 Kubernetes 资源 ${target}${kubeScopePrefix(opts.scope, opts.clusterName)}。${statusLine}\n请启动跨层 AIOps 诊断：\n1. 用 \`kubernetes_query\` 并行查询该资源的详情、相关事件和容器日志（如适用，${ctxHint}）；\n2. 若集群接入了 Prometheus/VictoriaMetrics，可调用 \`mcp__conch_prom__conch_prom_alerts\` / \`mcp__conch_prom__conch_prom_range_query\` 交叉核对 CPU、内存 OOM、重启与延迟趋势；\n3. 若日志显示数据库/Redis 连接超时或慢查询，可调用 \`mcp__conch_db__list_connections\` 与只读 DB/Redis 工具进一步下钻定位根因并给出修复建议。${linkHint}${extraLine}`;
  askAi({
    prompt,
    intent: "diagnose",
    selection: opts.selection,
    kubeScope: { ...opts.scope, namespace: ns },
  });
}

export function askAiAboutComposeService(opts: {
  sessionId?: string;
  /** Preserve the cluster origin across panels and detached windows. */
  kubeScope?: KubeScope;
  project: string;
  service: string;
  targetLabel?: string;
  selection?: string;
}) {
  const host = opts.targetLabel ? `（目标 ${opts.targetLabel}）` : "";
  const prompt = `排查 Docker Compose 项目 ${opts.project} 的服务 ${opts.service}${host}。请用 docker_query 并行查询 compose_ps、compose_logs 和容器状态，定位异常根因并给出修复建议。`;
  askAi({ prompt, intent: "diagnose", selection: opts.selection, sessionId: opts.sessionId });
}
