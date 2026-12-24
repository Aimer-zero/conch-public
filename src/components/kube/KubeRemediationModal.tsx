import { useCallback, useEffect, useState } from "react";
import {
  AlertTriangle,
  CheckCircle2,
  Copy,
  FlaskConical,
  Play,
  RefreshCw,
  Sparkles,
  Wrench,
  X,
} from "lucide-react";
import { useI18n } from "../../lib/i18n";
import type { KubePodRef, KubeScope } from "../../lib/kube";
import {
  clusterOperationsIpc,
  type RemediationDryRunResult,
  type RemediationPlan,
  type RemediationProposal,
} from "../../lib/clusterOperationsIpc";
import { useDialog } from "../../lib/useDialog";
import { useToastStore } from "../../stores/toast";

interface KubeRemediationModalProps {
  scope: KubeScope;
  kind: "pod" | "deployment";
  target: KubePodRef;
  onClose: () => void;
  onApplied?: () => void;
}

export function KubeRemediationModal({ scope, kind, target, onClose, onApplied }: KubeRemediationModalProps) {
  const { t } = useI18n();
  const pushToast = useToastStore((s) => s.push);
  const dialogRef = useDialog(onClose);

  const [plan, setPlan] = useState<RemediationPlan | null>(null);
  const [selectedId, setSelectedId] = useState<string>("");
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState("");
  const [dryRunBusy, setDryRunBusy] = useState(false);
  const [dryRunResult, setDryRunResult] = useState<RemediationDryRunResult | null>(null);
  const [applying, setApplying] = useState(false);

  const analyze = useCallback(async () => {
    setLoading(true);
    setError("");
    setDryRunResult(null);
    try {
      const res = await clusterOperationsIpc.remediationAnalyze(scope, kind, target);
      if (!res || !Array.isArray(res.proposals)) {
        setPlan(null);
        return;
      }
      setPlan(res);
      setSelectedId(res.proposals[0]?.id ?? "");
    } catch (err) {
      setError(String(err));
    } finally {
      setLoading(false);
    }
  }, [scope, kind, target]);

  useEffect(() => {
    void analyze();
  }, [analyze]);

  const activeProposal: RemediationProposal | undefined =
    plan?.proposals.find((p) => p.id === selectedId) ?? plan?.proposals[0];

  const handleDryRun = async () => {
    if (!activeProposal) return;
    setDryRunBusy(true);
    setError("");
    try {
      const res = await clusterOperationsIpc.remediationDryRun(scope, activeProposal);
      setDryRunResult(res);
    } catch (err) {
      setDryRunResult({ passed: false, message: String(err) });
    } finally {
      setDryRunBusy(false);
    }
  };

  const handleApply = async () => {
    if (!activeProposal || !dryRunResult?.passed) return;
    setApplying(true);
    setError("");
    try {
      await clusterOperationsIpc.remediationApply(scope, activeProposal);
      pushToast("success", t("remediate.applied"));
      onApplied?.();
      onClose();
    } catch (err) {
      setError(String(err));
    } finally {
      setApplying(false);
    }
  };

  const handleCopyPrompt = () => {
    if (!plan?.aiPrompt) return;
    void navigator.clipboard?.writeText(plan.aiPrompt);
    pushToast("info", t("remediate.copied"));
  };

  const riskBadge = (risk: string) => {
    if (risk === "high")
      return { label: t("remediate.riskHigh"), cls: "border-danger/40 bg-danger/12 text-danger" };
    if (risk === "medium")
      return { label: t("remediate.riskMedium"), cls: "border-warn/40 bg-warn/12 text-warn" };
    return { label: t("remediate.riskLow"), cls: "border-ok/40 bg-ok/10 text-ok" };
  };

  return (
    <div
      className="fixed inset-0 z-[80] flex items-center justify-center bg-black/75 p-4 backdrop-blur-[2px]"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) onClose();
      }}
    >
      <div
        ref={dialogRef}
        role="dialog"
        aria-modal="true"
        aria-label={t("remediate.title")}
        tabIndex={-1}
        className="flex max-h-[84vh] w-full max-w-4xl flex-col overflow-hidden rounded-xl border border-edge bg-panel text-xs text-neutral-200 shadow-2xl outline-none"
      >
        <header className="flex items-center justify-between gap-2 border-b border-edge bg-sidebar px-4 py-3">
          <div className="flex min-w-0 items-center gap-2">
            <Wrench size={15} className="shrink-0 text-neutral-200" aria-hidden="true" />
            <h3 className="truncate text-sm font-semibold text-neutral-100">{t("remediate.title")}</h3>
            <span className="shrink-0 rounded border border-edge bg-panel px-1.5 py-0.5 font-mono text-[10px] text-weak">
              {plan ? `${plan.targetKind}/${plan.namespace}/${plan.targetName}` : target.name}
            </span>
          </div>
          <div className="flex items-center gap-1.5">
            <button
              type="button"
              onClick={handleCopyPrompt}
              disabled={!plan?.aiPrompt}
              className="toolbar-button border border-edge text-neutral-200 hover:bg-raised disabled:opacity-45"
            >
              <Copy size={11} aria-hidden="true" />
              {t("remediate.copyAiPrompt")}
            </button>
            <button
              type="button"
              onClick={() => void analyze()}
              disabled={loading}
              className="toolbar-button border border-edge text-weak hover:text-neutral-200"
              aria-label={t("common.refresh")}
            >
              <RefreshCw size={12} className={loading ? "animate-spin" : ""} aria-hidden="true" />
            </button>
            <button
              type="button"
              onClick={onClose}
              aria-label={t("common.close")}
              className="ui-icon-btn ui-icon-btn-sm"
            >
              <X size={14} aria-hidden="true" />
            </button>
          </div>
        </header>

        {error && (
          <div role="alert" className="border-b border-danger/30 bg-danger/10 px-4 py-2 text-danger">
            {error}
          </div>
        )}

        <div className="min-h-0 flex-1 overflow-auto p-4">
          {loading ? (
            <div className="flex items-center justify-center gap-2 py-12 text-weak">
              <RefreshCw size={14} className="animate-spin" aria-hidden="true" />
              <span>{t("remediate.analyzing")}</span>
            </div>
          ) : !plan || plan.proposals.length === 0 ? (
            <div className="rounded-lg border border-edge bg-bg p-6 text-center text-weak">
              <Sparkles size={18} className="mx-auto mb-2 text-neutral-400" aria-hidden="true" />
              <p>{t("remediate.noProposals")}</p>
            </div>
          ) : (
            <div className="grid gap-4 lg:grid-cols-[260px_minmax(0,1fr)]">
              {/* Left column: proposals list */}
              <div className="space-y-2">
                <div className="rounded border border-edge bg-sidebar px-2.5 py-2 text-[11px] text-neutral-200">
                  {plan.statusSummary}
                </div>
                {plan.proposals.map((prop) => {
                  const badge = riskBadge(prop.risk);
                  const active = activeProposal?.id === prop.id;
                  return (
                    <button
                      key={prop.id}
                      type="button"
                      onClick={() => {
                        setSelectedId(prop.id);
                        setDryRunResult(null);
                      }}
                      className={`w-full rounded-lg border p-2.5 text-left transition-colors ${
                        active
                          ? "border-neutral-400 bg-raised text-neutral-100"
                          : "border-edge bg-bg text-neutral-300 hover:bg-sidebar"
                      }`}
                    >
                      <div className="flex items-center justify-between gap-2">
                        <span className={`rounded border px-1.5 py-0.5 font-mono text-[10px] ${badge.cls}`}>
                          {badge.label}
                        </span>
                        <span className="font-mono text-[10px] text-weak">{prop.targetKind}</span>
                      </div>
                      <div className="mt-1.5 text-xs font-medium leading-4">{prop.title}</div>
                    </button>
                  );
                })}
              </div>

              {/* Right column: Diff + Server-Side Dry-Run + Apply */}
              {activeProposal && (
                <div className="space-y-3">
                  <div className="rounded-lg border border-edge bg-bg p-3">
                    <div className="text-xs font-semibold text-neutral-100">{activeProposal.title}</div>
                    <p className="mt-1 text-[11px] leading-relaxed text-weak">{activeProposal.diagnosis}</p>
                  </div>

                  <div className="overflow-hidden rounded-lg border border-edge bg-bg">
                    <div className="border-b border-edge bg-sidebar px-3 py-1.5 font-mono text-[10.5px] text-weak">
                      YAML Diff · {activeProposal.targetKind}/{activeProposal.namespace}/
                      {activeProposal.targetName}
                    </div>
                    <pre className="max-h-60 overflow-auto p-3 font-mono text-[11px] leading-5">
                      {activeProposal.diffPreview.split("\n").map((line, i) => (
                        <div
                          key={i}
                          className={
                            line.startsWith("+ ")
                              ? "bg-ok/10 text-ok"
                              : line.startsWith("- ")
                                ? "bg-danger/10 text-danger"
                                : "text-weak"
                          }
                        >
                          {line}
                        </div>
                      ))}
                    </pre>
                  </div>

                  {dryRunResult && (
                    <div
                      role="status"
                      className={`flex items-start gap-2 rounded-lg border px-3 py-2.5 text-xs ${
                        dryRunResult.passed
                          ? "border-ok/40 bg-ok/10 text-ok"
                          : "border-danger/40 bg-danger/10 text-danger"
                      }`}
                    >
                      {dryRunResult.passed ? (
                        <CheckCircle2 size={14} className="mt-0.5 shrink-0" aria-hidden="true" />
                      ) : (
                        <AlertTriangle size={14} className="mt-0.5 shrink-0" aria-hidden="true" />
                      )}
                      <div className="min-w-0">
                        <div className="font-medium">
                          {dryRunResult.passed ? t("remediate.dryRunOk") : t("remediate.dryRunFail")}
                        </div>
                        <div className="mt-0.5 break-words font-mono text-[11px] opacity-90">
                          {dryRunResult.message}
                        </div>
                      </div>
                    </div>
                  )}

                  <div className="flex flex-wrap items-center justify-end gap-2 pt-1">
                    <button
                      type="button"
                      disabled={dryRunBusy || applying}
                      onClick={() => void handleDryRun()}
                      className="inline-flex items-center gap-1.5 rounded-md border border-edge bg-raised px-3 py-1.5 text-xs font-medium text-neutral-100 hover:bg-panel disabled:opacity-45"
                    >
                      <FlaskConical size={12} aria-hidden="true" />
                      {dryRunBusy ? t("remediate.dryRunRunning") : t("remediate.dryRunBtn")}
                    </button>
                    <button
                      type="button"
                      disabled={!dryRunResult?.passed || applying}
                      onClick={() => void handleApply()}
                      className="inline-flex items-center gap-1.5 rounded-md border border-neutral-300/20 bg-neutral-100 px-3 py-1.5 text-xs font-semibold text-neutral-950 hover:bg-white disabled:opacity-40"
                    >
                      <Play size={12} aria-hidden="true" />
                      {applying ? t("remediate.applying") : t("remediate.applyBtn")}
                    </button>
                  </div>
                </div>
              )}
            </div>
          )}
        </div>
      </div>
    </div>
  );
}
