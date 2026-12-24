import { useEffect, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { AlertTriangle, Check, Clock, ShieldAlert, Terminal, X } from "lucide-react";
import { mcpProposalRespond, type McpProposalEvent } from "../../lib/mcpV2Ipc";
import { useToastStore } from "../../stores/toast";
import { useDialog } from "../../lib/useDialog";
import { useI18nStore } from "../../lib/i18n";

function envBadge(env: string, t: (k: string) => string): { label: string; cls: string } {
  switch (env.toLowerCase()) {
    case "prod":
      return { label: t("mcp.proposal.envProd"), cls: "border-danger/45 bg-danger/15 text-danger" };
    case "staging":
      return { label: t("mcp.proposal.envStaging"), cls: "border-warn/35 bg-warn/12 text-warn" };
    case "dev":
      return { label: t("mcp.proposal.envDev"), cls: "border-edge bg-raised text-neutral-200" };
    case "local":
      return { label: t("mcp.proposal.envLocal"), cls: "border-edge bg-raised text-neutral-200" };
    default:
      return { label: t("mcp.proposal.envUntagged"), cls: "border-edge bg-bg text-weak" };
  }
}

function riskBadge(level: string, t: (k: string) => string): { label: string; cls: string } {
  switch (level.toLowerCase()) {
    case "dangerous":
      return { label: t("mcp.proposal.riskDangerous"), cls: "border-danger/50 bg-danger/15 text-danger" };
    case "safe":
      return { label: t("mcp.proposal.riskSafe"), cls: "border-ok/40 bg-ok/15 text-ok" };
    default:
      return { label: t("mcp.proposal.riskCautious"), cls: "border-warn/40 bg-warn/15 text-warn" };
  }
}

function secondsLeft(expiresAtMs: number): number {
  return Math.max(0, Math.ceil((expiresAtMs - Date.now()) / 1000));
}

function isExpiredOrMissingProposalError(error: unknown): boolean {
  const msg = (error instanceof Error ? error.message : String(error)).toLowerCase();
  return (
    msg.includes("expired") ||
    msg.includes("not found") ||
    msg.includes("unknown proposal") ||
    msg.includes("already") ||
    msg.includes("closed") ||
    msg.includes("超时") ||
    msg.includes("过期") ||
    msg.includes("不存在") ||
    msg.includes("已失效") ||
    msg.includes("已关闭") ||
    msg.includes("已处理")
  );
}

function ProposalCard({ proposal, onDone }: { proposal: McpProposalEvent; onDone: (id: string) => void }) {
  const t = useI18nStore((s) => s.t);
  const [note, setNote] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [remaining, setRemaining] = useState(() => secondsLeft(proposal.expiresAtMs));

  useEffect(() => {
    setRemaining(secondsLeft(proposal.expiresAtMs));
    const timer = window.setInterval(() => {
      setRemaining(secondsLeft(proposal.expiresAtMs));
    }, 1000);
    return () => window.clearInterval(timer);
  }, [proposal.id, proposal.expiresAtMs]);

  const expired = remaining <= 0;

  const respond = async (approved: boolean) => {
    if (busy) return;
    if (!approved && (remaining <= 0 || secondsLeft(proposal.expiresAtMs) <= 0)) {
      void mcpProposalRespond(proposal.id, false, null).catch(() => {});
      onDone(proposal.id);
      return;
    }
    setBusy(true);
    setError("");
    try {
      await mcpProposalRespond(proposal.id, approved, note.trim() || null);
      onDone(proposal.id);
    } catch (e) {
      if (isExpiredOrMissingProposalError(e)) {
        onDone(proposal.id);
        return;
      }
      setError(e instanceof Error ? e.message : String(e));
      setBusy(false);
    }
  };

  const ref = useDialog(() => void respond(false), busy);
  const env = envBadge(proposal.env, t);
  const risk = riskBadge(proposal.riskLevel, t);
  const isProd = proposal.env.toLowerCase() === "prod";
  const isDangerous = isProd || proposal.riskLevel.toLowerCase() === "dangerous";

  return (
    <div
      ref={ref}
      role="dialog"
      aria-modal="true"
      aria-label={t("mcp.proposal.title")}
      className="fixed inset-0 z-[75] flex items-center justify-center bg-black/75 p-4 backdrop-blur-[2px]"
    >
      <div className="w-[560px] max-w-[96vw] max-h-[90vh] overflow-y-auto ui-card p-4 text-xs shadow-2xl">
        <div className="flex items-start justify-between gap-3 border-b border-edge pb-3">
          <div className="min-w-0 space-y-1">
            <div className="flex flex-wrap items-center gap-2">
              <ShieldAlert
                size={15}
                aria-hidden="true"
                className={isDangerous ? "text-danger" : "text-warn"}
              />
              <h2 className="text-sm font-semibold text-neutral-100">{t("mcp.proposal.title")}</h2>
              <span
                className={`rounded-md border px-1.5 py-0.5 font-mono text-[10px] font-semibold ${env.cls}`}
              >
                {env.label}
              </span>
              <span className={`rounded-md border px-1.5 py-0.5 text-[10px] font-medium ${risk.cls}`}>
                {risk.label}
              </span>
            </div>
            <div className="flex flex-wrap items-center gap-2 text-[11px] text-weak">
              <code className="rounded border border-edge bg-raised px-1.5 py-0.5 font-mono text-neutral-200">
                {proposal.tool}
              </code>
              <span className="truncate font-mono text-neutral-300" title={proposal.targetLabel}>
                {proposal.targetLabel}
              </span>
            </div>
          </div>
          <div
            aria-label={t("mcp.proposal.timeLeftAria")}
            className={`inline-flex shrink-0 items-center gap-1 rounded-md border px-2 py-1 font-mono text-[11px] ${
              remaining <= 15
                ? "border-danger/40 bg-danger/12 text-danger"
                : "border-edge bg-bg text-neutral-200"
            }`}
          >
            <Clock size={12} aria-hidden="true" />
            <span>
              {expired ? t("mcp.proposal.expired") : t("mcp.proposal.timeLeft", { seconds: remaining })}
            </span>
          </div>
        </div>

        {isProd && (
          <div
            role="alert"
            className="mt-3 flex items-start gap-2 rounded-lg border border-danger/40 bg-danger/12 px-3 py-2 text-[11px] leading-5 text-danger"
          >
            <AlertTriangle size={14} className="mt-0.5 shrink-0" aria-hidden="true" />
            <div>
              <strong>{t("mcp.proposal.prodWarningTitle")}</strong>
              {t("mcp.proposal.prodWarningBody")}
            </div>
          </div>
        )}

        <div className="mt-3 space-y-3">
          <div className="rounded-md border border-edge bg-bg p-3">
            <div className="mb-1 flex items-center justify-between text-[11px] text-weak">
              <span className="inline-flex items-center gap-1.5 font-medium text-neutral-300">
                <Terminal size={12} aria-hidden="true" />
                {t("mcp.proposal.exactCommand")}
              </span>
              <span className="text-[10px] text-weak">{proposal.riskReason}</span>
            </div>
            <pre className="overflow-x-auto whitespace-pre-wrap break-all font-mono text-[11.5px] leading-5 text-neutral-100 select-all">
              {proposal.command}
            </pre>
          </div>

          {proposal.diffPreview && proposal.diffPreview !== proposal.command && (
            <div className="rounded-md border border-edge bg-bg p-3">
              <div className="mb-1 text-[11px] font-medium text-weak">{t("mcp.proposal.diffPreview")}</div>
              <pre className="overflow-x-auto whitespace-pre-wrap break-all font-mono text-[11px] leading-5 text-neutral-300">
                {proposal.diffPreview}
              </pre>
            </div>
          )}

          <div className="rounded-md border border-edge bg-bg px-3 py-2">
            <div className="text-[10.5px] text-weak">{t("mcp.proposal.reasonLabel")}</div>
            <p className="mt-0.5 whitespace-pre-wrap text-xs text-neutral-200">{proposal.reason}</p>
          </div>

          <label className="block space-y-1">
            <span className="text-[11px] text-weak">{t("mcp.proposal.noteLabel")}</span>
            <input
              type="text"
              value={note}
              disabled={busy}
              maxLength={500}
              placeholder={t("mcp.proposal.notePlaceholder")}
              onChange={(e) => setNote(e.currentTarget.value)}
              className="w-full rounded-md border border-edge bg-bg px-2.5 py-1.5 text-xs text-neutral-100 placeholder:text-weak/60 disabled:opacity-50"
            />
          </label>
        </div>

        {error && (
          <p
            role="alert"
            className="mt-3 rounded-md border border-danger/30 bg-danger/12 px-3 py-2 text-[11px] text-danger"
          >
            {error}
          </p>
        )}

        <div className="mt-4 flex flex-wrap items-center justify-end gap-2 border-t border-edge pt-3">
          <button
            type="button"
            disabled={busy}
            onClick={() => void respond(false)}
            className="inline-flex items-center gap-1.5 rounded-md border border-edge bg-raised/60 px-3.5 py-1.5 text-xs font-medium text-neutral-200 transition-colors hover:bg-raised disabled:opacity-50"
          >
            <X size={13} aria-hidden="true" />
            {expired ? t("mcp.proposal.close") : t("mcp.proposal.reject")}
          </button>
          <button
            type="button"
            disabled={busy || expired}
            onClick={() => void respond(true)}
            className={`inline-flex items-center gap-1.5 rounded-md px-4 py-1.5 text-xs font-medium transition-colors disabled:opacity-50 ${
              isDangerous
                ? "bg-danger text-white hover:bg-danger/90"
                : "bg-neutral-100 text-bg hover:bg-white"
            }`}
          >
            <Check size={13} aria-hidden="true" />
            {busy ? t("mcp.proposal.processing") : t("mcp.proposal.approveAndRun")}
          </button>
        </div>
      </div>
    </div>
  );
}

export function McpProposalDialog() {
  const [queue, setQueue] = useState<McpProposalEvent[]>([]);

  useEffect(() => {
    let disposed = false;
    const off: (() => void)[] = [];
    const add = (promise: Promise<() => void>) => {
      void promise
        .then((un) => {
          if (disposed) un();
          else off.push(un);
        })
        .catch((e) => {
          if (!disposed) {
            useToastStore
              .getState()
              .push("error", useI18nStore.getState().t("mcp.proposal.listenFailed", { error: String(e) }));
          }
        });
    };
    add(
      listen<McpProposalEvent>("mcp-proposal", ({ payload }) => {
        if (!payload?.id) return;
        setQueue((q) => [...q.filter((v) => v.id !== payload.id), payload]);
      }),
    );
    add(
      listen<string>("mcp-proposal-closed", ({ payload }) => {
        setQueue((q) => q.filter((v) => v.id !== payload));
      }),
    );
    return () => {
      disposed = true;
      off.forEach((un) => un());
    };
  }, []);

  const current = queue[0];
  if (!current) return null;

  return (
    <ProposalCard
      key={current.id}
      proposal={current}
      onDone={(id) => setQueue((q) => q.filter((v) => v.id !== id))}
    />
  );
}
