import { ActionMenu } from "../ui/ActionMenu";
import { useEffect, useState } from "react";
import {
  ArrowLeft,
  BookmarkCheck,
  CheckCircle2,
  ClipboardList,
  Clock,
  Copy,
  FileText,
  History,
  RefreshCw,
  Save,
  ShieldAlert,
  X,
} from "lucide-react";
import { Select } from "../Select";
import type {
  InvestigationHandoffPreview,
  InvestigationRecord,
  TriageScopeSnapshot,
} from "../../lib/opsEngineIpc";
import { useI18nStore } from "../../lib/i18n";
import { useToastStore } from "../../stores/toast";

export interface ReturnOriginInfo {
  label: string;
  onReturn: () => void;
}

export interface SnapshotFrozenInfo {
  incidentId: string;
  createdAt: string;
  scopeLabel: string;
  requestScope?: TriageScopeSnapshot;
  scopeResolvable?: boolean;
}

interface Props {
  historyOpen?: boolean;
  onToggleHistory?: () => void;
  envFilter: string;
  currentService?: string;
  currentGroup?: string;
  targetFilterBadges: string[];
  timeWindow: string;
  onTimeWindowChange: (next: string) => void;
  onClearTargetFilter: () => void;
  returnOrigin?: ReturnOriginInfo | null;
  snapshotFrozen?: SnapshotFrozenInfo | null;
  onExitSnapshot?: () => void;
  onRecollectSnapshot?: () => void;
  investigations: InvestigationRecord[];
  activeInvestigation: InvestigationRecord | null;
  savingInvestigation: boolean;
  onSelectInvestigation: (id: string) => void;
  onSaveInvestigation: (
    statusOverride?: "active" | "resolved" | "no_change_needed",
    notesPatch?: {
      operator?: string;
      confirmedFacts?: string[];
      openLeads?: string[];
      nextSteps?: string[];
    },
  ) => Promise<InvestigationRecord | null>;
  onOpenHandoff: () => Promise<InvestigationHandoffPreview | null>;
}

const TIME_WINDOWS = ["15m", "1h", "6h", "24h"] as const;

export function InvestigationContextBar({
  historyOpen,
  onToggleHistory,
  envFilter,
  currentService,
  currentGroup,
  targetFilterBadges,
  timeWindow,
  onTimeWindowChange,
  onClearTargetFilter,
  returnOrigin,
  snapshotFrozen,
  onExitSnapshot,
  onRecollectSnapshot,
  investigations,
  activeInvestigation,
  savingInvestigation,
  onSelectInvestigation,
  onSaveInvestigation,
  onOpenHandoff,
}: Props) {
  const t = useI18nStore((s) => s.t);
  const [handoffOpen, setHandoffOpen] = useState(false);
  const [handoffDraft, setHandoffDraft] = useState("");
  const [handoffRedactedCount, setHandoffRedactedCount] = useState(0);
  const [handoffBusy, setHandoffBusy] = useState(false);
  const [notesOpen, setNotesOpen] = useState(false);
  const [operatorDraft, setOperatorDraft] = useState("");
  const [factsDraft, setFactsDraft] = useState("");
  const [leadsDraft, setLeadsDraft] = useState("");
  const [stepsDraft, setStepsDraft] = useState("");

  useEffect(() => {
    if (!handoffOpen && !notesOpen) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        if (handoffOpen) setHandoffOpen(false);
        if (notesOpen) setNotesOpen(false);
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [handoffOpen, notesOpen]);

  const handleOpenNotes = () => {
    setOperatorDraft(activeInvestigation?.operator ?? "");
    setFactsDraft((activeInvestigation?.confirmedFacts ?? []).join("\n"));
    setLeadsDraft((activeInvestigation?.openLeads ?? []).join("\n"));
    setStepsDraft((activeInvestigation?.nextSteps ?? []).join("\n"));
    setNotesOpen(true);
  };

  const handleSaveNotes = async () => {
    const splitLines = (raw: string) =>
      raw
        .split("\n")
        .map((line) => line.trim())
        .filter(Boolean);
    const saved = await onSaveInvestigation(undefined, {
      operator: operatorDraft.trim(),
      confirmedFacts: splitLines(factsDraft),
      openLeads: splitLines(leadsDraft),
      nextSteps: splitLines(stepsDraft),
    });
    if (saved) setNotesOpen(false);
  };

  const scopeModeLabel =
    targetFilterBadges.length > 0
      ? t("aiops.scopeModeObject")
      : currentService || currentGroup
        ? t("aiops.scopeModeRelated")
        : t("aiops.scopeModeAll");

  const effectiveEnv =
    envFilter !== "all"
      ? envFilter
      : activeInvestigation?.env && activeInvestigation.env !== "all"
        ? activeInvestigation.env
        : "all";
  const isProd = effectiveEnv.toLowerCase() === "prod";

  const statusText = (status?: string) => {
    if (status === "resolved") return t("aiops.invStatusResolved");
    if (status === "no_change_needed") return t("aiops.invStatusNoChange");
    return t("aiops.invStatusActive");
  };

  const handleOpenHandoff = async () => {
    setHandoffBusy(true);
    try {
      const preview = await onOpenHandoff();
      if (preview) {
        setHandoffDraft(preview.markdown);
        setHandoffRedactedCount(preview.redactedItems);
        setHandoffOpen(true);
      }
    } finally {
      setHandoffBusy(false);
    }
  };

  const handleCopyHandoff = async () => {
    try {
      await navigator.clipboard.writeText(handoffDraft);
      useToastStore.getState().push("success", t("aiops.invHandoffCopied"));
    } catch {
      useToastStore.getState().push("error", t("common.copy"));
    }
  };

  return (
    <>
      <div
        data-testid="aiops-active-scope-bar"
        className="flex shrink-0 flex-wrap items-center justify-between gap-2 border-b border-edge bg-panel/70 px-3.5 py-1.5 text-[11px]"
      >
        <div className="flex min-w-0 flex-wrap items-center gap-1.5">
          {returnOrigin && (
            <button
              type="button"
              data-testid="aiops-return-origin"
              onClick={returnOrigin.onReturn}
              className="inline-flex shrink-0 items-center gap-1 rounded border border-white/15 bg-white/[0.06] px-2 py-0.5 text-[10.5px] font-medium text-neutral-100 transition-colors hover:bg-white/[0.12]"
            >
              <ArrowLeft size={10} />
              <span>{t("aiops.returnToOrigin", { origin: returnOrigin.label })}</span>
            </button>
          )}
          {effectiveEnv !== "all" && (
            <span
              className={`inline-flex shrink-0 items-center gap-1 rounded border px-1.5 py-0.5 font-mono text-[10px] font-medium uppercase ${
                isProd ? "border-danger/40 bg-danger/10 text-danger" : "border-edge bg-bg text-neutral-300"
              }`}
            >
              {isProd && <ShieldAlert size={10} />}
              {effectiveEnv}
            </span>
          )}
          {(currentService || currentGroup || targetFilterBadges.length > 0 || effectiveEnv !== "all") && (
            <span className="rounded border border-edge bg-bg px-1.5 py-0.5 font-medium text-neutral-200">
              {scopeModeLabel}
            </span>
          )}
          {currentService && (
            <span className="rounded border border-edge bg-bg px-1.5 py-0.5 font-mono text-[10.5px] text-neutral-200">
              {t("aiops.scopeServicePrefix")}: {currentService}
            </span>
          )}
          {currentGroup && (
            <span className="rounded border border-edge bg-bg px-1.5 py-0.5 font-mono text-[10.5px] text-neutral-300">
              {t("aiops.scopeGroupPrefix")}: {currentGroup}
            </span>
          )}
          {targetFilterBadges.map((badge) => (
            <span
              key={badge}
              className="rounded border border-white/15 bg-white/[0.06] px-1.5 py-0.5 font-mono text-[10.5px] text-neutral-100"
            >
              {badge}
            </span>
          ))}
          {targetFilterBadges.length > 0 && (
            <button
              type="button"
              onClick={onClearTargetFilter}
              className="inline-flex items-center gap-1 rounded border border-edge bg-bg px-2 py-0.5 text-[10.5px] text-weak hover:border-white/20 hover:text-neutral-200"
            >
              <X size={10} />
              <span>{t("aiops.scopeClearPinned")}</span>
            </button>
          )}
        </div>

        <div className="flex min-w-0 max-w-full flex-wrap items-center gap-1.5">
          {snapshotFrozen ? (
            <div className="inline-flex flex-wrap items-center gap-1.5">
              <span
                data-testid="aiops-snapshot-frozen-badge"
                title={snapshotFrozen.scopeLabel}
                className="inline-flex max-w-[280px] items-center gap-1 rounded border border-warn/40 bg-warn/10 px-2 py-0.5 font-mono text-[10.5px] text-warn"
              >
                <History size={10} className="shrink-0" />
                <span className="truncate">
                  {t("aiops.snapshotFrozen", {
                    time: snapshotFrozen.createdAt.slice(5, 16).replace("T", " "),
                  })}
                  {snapshotFrozen.scopeLabel ? ` · ${snapshotFrozen.scopeLabel}` : ""}
                </span>
              </span>
              {onRecollectSnapshot && snapshotFrozen.scopeResolvable !== false && (
                <button
                  type="button"
                  data-testid="aiops-snapshot-recollect"
                  onClick={onRecollectSnapshot}
                  className="inline-flex h-6 items-center gap-1 rounded border border-white/15 bg-white/[0.08] px-2 text-[10.5px] text-neutral-100 hover:bg-white/[0.14]"
                >
                  <RefreshCw size={10} />
                  <span>{t("aiops.snapshotRecollect")}</span>
                </button>
              )}
              {onExitSnapshot && (
                <button
                  type="button"
                  data-testid="aiops-snapshot-back-live"
                  onClick={onExitSnapshot}
                  className="inline-flex h-6 items-center rounded border border-edge bg-bg px-2 text-[10.5px] text-neutral-200 hover:border-white/20 hover:text-white"
                >
                  {t("aiops.snapshotBackLive")}
                </button>
              )}
            </div>
          ) : (
            <div className="inline-flex items-center gap-1 text-weak">
              <Clock size={11} />
              <div className="w-18">
                <Select
                  aria-label={t("aiops.invWindow")}
                  value={timeWindow}
                  onValueChange={onTimeWindowChange}
                  className="w-full !h-6 !min-h-0 !py-0 !text-[10.5px]"
                  options={TIME_WINDOWS.map((w) => ({ value: w, label: w }))}
                />
              </div>
            </div>
          )}

          {(investigations.length > 0 || activeInvestigation) && (
            <div className="w-44">
              <Select
                aria-label={t("aiops.invBarLabel")}
                value={activeInvestigation?.id ?? ""}
                onValueChange={onSelectInvestigation}
                className="w-full !h-6 !min-h-0 !py-0 !text-[10.5px]"
                options={[
                  { value: "", label: t("aiops.invUnsaved") },
                  ...investigations.map((inv) => ({
                    value: inv.id,
                    label: `${inv.title} · ${statusText(inv.status)}`,
                  })),
                ]}
              />
            </div>
          )}

          {activeInvestigation && (
            <span
              data-testid="investigation-status-badge"
              className={`rounded border px-1.5 py-0.5 text-[10px] ${
                activeInvestigation.status === "resolved"
                  ? "border-ok/35 bg-ok/10 text-ok"
                  : activeInvestigation.status === "no_change_needed"
                    ? "border-edge bg-bg text-neutral-300"
                    : "border-warn/35 bg-warn/10 text-warn"
              }`}
            >
              {statusText(activeInvestigation.status)}
            </span>
          )}

          <button
            type="button"
            disabled={savingInvestigation}
            onClick={() => void onSaveInvestigation()}
            data-testid="investigation-save-btn"
            className="inline-flex h-6 items-center gap-1 rounded border border-edge bg-bg px-2 text-[10.5px] text-neutral-200 transition-colors hover:border-white/20 hover:text-white disabled:opacity-45"
          >
            <Save size={10} />
            <span>{t("aiops.invSave")}</span>
          </button>

          <ActionMenu label={t("aiops.notesAndHandoff")}>
            {onToggleHistory && (
              <button
                type="button"
                onClick={onToggleHistory}
                aria-expanded={historyOpen}
                className="inline-flex h-6 items-center gap-1 rounded border px-2 text-neutral-300"
              >
                <Clock size={11} aria-hidden="true" />
                <span>{t("aiops.historyTitle")}</span>
              </button>
            )}
            <button
              type="button"
              disabled={savingInvestigation}
              onClick={() => void onSaveInvestigation("no_change_needed")}
              data-testid="investigation-no-change-btn"
              className="inline-flex h-6 items-center gap-1 rounded border border-edge bg-bg px-2 text-[10.5px] text-neutral-300 transition-colors hover:border-white/20 hover:text-white disabled:opacity-45"
            >
              <CheckCircle2 size={10} />
              <span>{t("aiops.invMarkNoChange")}</span>
            </button>

            <button
              type="button"
              onClick={handleOpenNotes}
              data-testid="investigation-notes-btn"
              className="inline-flex h-6 items-center gap-1 rounded border border-edge bg-bg px-2 text-[10.5px] text-neutral-300 transition-colors hover:border-white/20 hover:text-white"
            >
              <ClipboardList size={10} />
              <span>{t("aiops.invNotesBtn")}</span>
              {activeInvestigation &&
                activeInvestigation.confirmedFacts.length + activeInvestigation.openLeads.length > 0 && (
                  <span className="font-mono text-[9.5px] text-weak">
                    ({activeInvestigation.confirmedFacts.length + activeInvestigation.openLeads.length})
                  </span>
                )}
            </button>

            <button
              type="button"
              disabled={handoffBusy}
              onClick={() => void handleOpenHandoff()}
              data-testid="investigation-handoff-btn"
              className="inline-flex h-6 items-center gap-1 rounded border border-white/15 bg-white/[0.08] px-2 text-[10.5px] text-white transition-colors hover:bg-white/[0.14] disabled:opacity-45"
            >
              <FileText size={10} />
              <span>{t("aiops.invHandoffBtn")}</span>
            </button>
          </ActionMenu>
        </div>
      </div>

      {notesOpen && (
        <div
          role="dialog"
          aria-modal="true"
          aria-label={t("aiops.invNotesBtn")}
          data-testid="investigation-notes-modal"
          onClick={(e) => {
            if (e.target === e.currentTarget) setNotesOpen(false);
          }}
          className="fixed inset-0 z-50 flex items-center justify-center bg-black/65 p-4"
        >
          <div className="flex max-h-[85vh] w-full max-w-xl flex-col rounded-xl border border-edge bg-panel shadow-2xl">
            <div className="flex items-center justify-between border-b border-edge px-4 py-3">
              <div className="flex items-center gap-2">
                <ClipboardList size={14} className="text-neutral-200" />
                <span className="text-xs font-medium text-neutral-100">{t("aiops.invNotesBtn")}</span>
              </div>
              <button
                type="button"
                aria-label={t("aiops.close")}
                onClick={() => setNotesOpen(false)}
                className="rounded p-1 text-weak hover:bg-bg hover:text-neutral-200"
              >
                <X size={14} />
              </button>
            </div>
            <div className="min-h-0 flex-1 space-y-3 overflow-y-auto p-4 text-xs">
              <div>
                <label className="mb-1 block text-[11px] text-weak">{t("aiops.invOperator")}</label>
                <input
                  value={operatorDraft}
                  onChange={(e) => setOperatorDraft(e.target.value)}
                  className="w-full rounded-lg border border-edge bg-bg px-3 py-1.5 text-xs text-neutral-100 focus:border-white/25 focus:outline-none"
                />
              </div>
              <div>
                <label className="mb-1 block text-[11px] text-weak">{t("aiops.invConfirmedFacts")}</label>
                <textarea
                  rows={3}
                  value={factsDraft}
                  onChange={(e) => setFactsDraft(e.target.value)}
                  className="w-full rounded-lg border border-edge bg-bg p-2.5 text-xs text-neutral-200 focus:border-white/25 focus:outline-none"
                />
              </div>
              <div>
                <label className="mb-1 block text-[11px] text-weak">{t("aiops.invOpenLeads")}</label>
                <textarea
                  rows={3}
                  value={leadsDraft}
                  onChange={(e) => setLeadsDraft(e.target.value)}
                  className="w-full rounded-lg border border-edge bg-bg p-2.5 text-xs text-neutral-200 focus:border-white/25 focus:outline-none"
                />
              </div>
              <div>
                <label className="mb-1 block text-[11px] text-weak">{t("aiops.invNextSteps")}</label>
                <textarea
                  rows={3}
                  value={stepsDraft}
                  onChange={(e) => setStepsDraft(e.target.value)}
                  className="w-full rounded-lg border border-edge bg-bg p-2.5 text-xs text-neutral-200 focus:border-white/25 focus:outline-none"
                />
              </div>
              {activeInvestigation && activeInvestigation.evidence.length > 0 && (
                <div>
                  <div className="mb-1 text-[11px] text-weak">
                    {t("aiops.traceEvidence")} ({activeInvestigation.evidence.length})
                  </div>
                  <div className="space-y-1">
                    {activeInvestigation.evidence.slice(0, 8).map((ev) => (
                      <div
                        key={ev.id}
                        className="rounded border border-edge/70 bg-bg/70 px-2.5 py-1.5 font-mono text-[10.5px] text-neutral-300"
                      >
                        [{ev.layer}/{ev.asset}] {ev.summary}
                      </div>
                    ))}
                  </div>
                </div>
              )}
            </div>
            <div className="flex items-center justify-end gap-2 border-t border-edge px-4 py-3">
              <button
                type="button"
                onClick={() => setNotesOpen(false)}
                className="rounded-md border border-edge px-3 py-1.5 text-xs text-weak hover:text-neutral-200"
              >
                {t("aiops.cancel")}
              </button>
              <button
                type="button"
                disabled={savingInvestigation}
                onClick={() => void handleSaveNotes()}
                className="inline-flex items-center gap-1.5 rounded-md border border-white/20 bg-white/[0.1] px-3 py-1.5 text-xs font-medium text-white hover:bg-white/[0.16] disabled:opacity-45"
              >
                <Save size={12} />
                <span>{t("aiops.invSave")}</span>
              </button>
            </div>
          </div>
        </div>
      )}

      {handoffOpen && (
        <div
          role="dialog"
          aria-modal="true"
          aria-label={t("aiops.invHandoffTitle")}
          data-testid="investigation-handoff-modal"
          onClick={(e) => {
            if (e.target === e.currentTarget) setHandoffOpen(false);
          }}
          className="fixed inset-0 z-50 flex items-center justify-center bg-black/65 p-4"
        >
          <div className="flex max-h-[82vh] w-full max-w-2xl flex-col rounded-xl border border-edge bg-panel shadow-2xl">
            <div className="flex items-center justify-between border-b border-edge px-4 py-3">
              <div className="flex items-center gap-2">
                <BookmarkCheck size={14} className="text-neutral-200" />
                <span className="text-xs font-medium text-neutral-100">{t("aiops.invHandoffTitle")}</span>
                {handoffRedactedCount > 0 && (
                  <span className="rounded border border-ok/35 bg-ok/10 px-1.5 py-0.5 font-mono text-[10px] text-ok">
                    {t("aiops.invHandoffRedacted", { count: handoffRedactedCount })}
                  </span>
                )}
              </div>
              <button
                type="button"
                aria-label={t("aiops.close")}
                onClick={() => setHandoffOpen(false)}
                className="rounded p-1 text-weak hover:bg-bg hover:text-neutral-200"
              >
                <X size={14} />
              </button>
            </div>
            <div className="px-4 pt-2.5 text-[11px] text-weak">{t("aiops.invHandoffHint")}</div>
            <div className="min-h-0 flex-1 p-4">
              <textarea
                data-testid="investigation-handoff-textarea"
                aria-label={t("aiops.invHandoffTitle")}
                value={handoffDraft}
                onChange={(e) => setHandoffDraft(e.target.value)}
                rows={16}
                className="h-full w-full resize-none rounded-lg border border-edge bg-bg p-3 font-mono text-[11px] leading-relaxed text-neutral-200 focus:border-white/25 focus:outline-none"
              />
            </div>
            <div className="flex items-center justify-end gap-2 border-t border-edge px-4 py-3">
              <button
                type="button"
                onClick={() => setHandoffOpen(false)}
                className="rounded-md border border-edge px-3 py-1.5 text-xs text-weak hover:text-neutral-200"
              >
                {t("aiops.close")}
              </button>
              <button
                type="button"
                onClick={() => void handleCopyHandoff()}
                className="inline-flex items-center gap-1.5 rounded-md border border-white/20 bg-white/[0.1] px-3 py-1.5 text-xs font-medium text-white hover:bg-white/[0.16]"
              >
                <Copy size={12} />
                <span>{t("aiops.invHandoffCopy")}</span>
              </button>
            </div>
          </div>
        </div>
      )}
    </>
  );
}
