import { useEffect, useMemo, useState } from "react";
import { Check, Copy, Shield, X } from "lucide-react";
import {
  BASTION_RECIPES,
  buildBastionCommand,
  detectBastionEvidence,
  getBastionRecipeMeta,
  hasRejectedBastionParams,
  parseOrWrapBastionEvidence,
  type BastionEvidenceBundle,
  type BastionRecipeId,
  type BastionRecipeParamKey,
  type BastionRecipeParams,
} from "../../lib/bastionRecipes";
import { useI18n } from "../../lib/i18n";
import { useToastStore } from "../../stores/toast";

interface Props {
  open: boolean;
  onClose: () => void;
  onInsertEvidence: (bundle: BastionEvidenceBundle) => void;
}

const PARAM_I18N: Record<BastionRecipeParamKey, { labelKey: string; placeholderKey: string }> = {
  host: { labelKey: "bastion.param.host", placeholderKey: "bastion.param.hostPlaceholder" },
  port: { labelKey: "bastion.param.port", placeholderKey: "bastion.param.portPlaceholder" },
  user: { labelKey: "bastion.param.user", placeholderKey: "bastion.param.userPlaceholder" },
  container: {
    labelKey: "bastion.param.container",
    placeholderKey: "bastion.param.containerPlaceholder",
  },
  pid: { labelKey: "bastion.param.pid", placeholderKey: "bastion.param.pidPlaceholder" },
  namespace: {
    labelKey: "bastion.param.namespace",
    placeholderKey: "bastion.param.namespacePlaceholder",
  },
};

export function BastionHelperPopover({ open, onClose, onInsertEvidence }: Props) {
  const { t } = useI18n();
  const [recipeId, setRecipeId] = useState<BastionRecipeId>("linux-perf");
  const [params, setParams] = useState<BastionRecipeParams>({});
  const [pasteDraft, setPasteDraft] = useState("");
  const [copied, setCopied] = useState(false);

  const activeMeta = useMemo(() => getBastionRecipeMeta(recipeId), [recipeId]);
  const command = useMemo(() => buildBastionCommand(recipeId, params), [recipeId, params]);
  const hasInvalidParam = useMemo(() => hasRejectedBastionParams(recipeId, params), [recipeId, params]);
  const detectedDraft = useMemo(() => detectBastionEvidence(pasteDraft), [pasteDraft]);

  useEffect(() => {
    if (!copied) return;
    const timer = window.setTimeout(() => setCopied(false), 1800);
    return () => window.clearTimeout(timer);
  }, [copied]);

  if (!open) return null;

  const updateParam = (key: BastionRecipeParamKey, value: string) => {
    setParams((prev) => ({ ...prev, [key]: value }));
  };

  const handleCopyCommand = async () => {
    const push = useToastStore.getState().push;
    const recipeLabel = t(activeMeta.labelKey);
    try {
      await navigator.clipboard.writeText(command);
      setCopied(true);
      push("success", t("bastion.copyToastSuccess", { recipe: recipeLabel }));
    } catch (err) {
      push(
        "error",
        t("bastion.copyToastFailed", { error: err instanceof Error ? err.message : String(err) }),
      );
    }
  };

  const handleInsert = () => {
    const bundle = parseOrWrapBastionEvidence(pasteDraft, recipeId);
    if (!bundle) return;
    onInsertEvidence(bundle);
    setPasteDraft("");
    onClose();
  };

  const detectedRecipeLabel = detectedDraft ? t(getBastionRecipeMeta(detectedDraft.recipeId).labelKey) : "";

  return (
    <div
      role="dialog"
      aria-label={t("bastion.title")}
      data-testid="bastion-helper-popover"
      className="absolute bottom-full left-0 z-40 mb-2 w-[min(560px,calc(100vw-3rem))] rounded-lg border border-edge bg-panel text-left shadow-xl"
    >
      {/* Header */}
      <div className="flex items-start justify-between gap-3 border-b border-edge px-3.5 py-2.5">
        <div className="min-w-0">
          <div className="flex items-center gap-1.5 text-xs font-medium text-neutral-100">
            <Shield size={13} className="shrink-0 text-neutral-300" aria-hidden="true" />
            <span className="truncate">{t("bastion.title")}</span>
          </div>
          <p className="mt-0.5 text-[11px] text-weak">{t("bastion.subtitle")}</p>
        </div>
        <button
          type="button"
          onClick={onClose}
          aria-label={t("bastion.close")}
          className="rounded-md p-1 text-weak transition-colors hover:bg-raised hover:text-neutral-100"
        >
          <X size={13} aria-hidden="true" />
        </button>
      </div>

      <div className="divide-y divide-edge">
        {/* Recipe selector & optional parameters */}
        <div className="space-y-2.5 px-3.5 py-2.5">
          <div
            role="tablist"
            aria-label={t("bastion.recipeListAria")}
            className="flex flex-wrap items-center gap-1.5"
          >
            {BASTION_RECIPES.map((recipe) => {
              const active = recipe.id === recipeId;
              return (
                <button
                  key={recipe.id}
                  type="button"
                  role="tab"
                  aria-selected={active}
                  onClick={() => setRecipeId(recipe.id)}
                  className={`rounded-md border px-2.5 py-1 text-[11px] transition-colors ${
                    active
                      ? "border-neutral-500/70 bg-raised font-medium text-neutral-100"
                      : "border-edge bg-bg text-weak hover:border-neutral-600 hover:text-neutral-200"
                  }`}
                >
                  {t(recipe.labelKey)}
                </button>
              );
            })}
          </div>
          <p className="text-[11px] leading-relaxed text-weak">{t(activeMeta.descKey)}</p>

          {activeMeta.params.length > 0 && (
            <div
              className={`grid gap-2 ${activeMeta.params.length >= 3 ? "grid-cols-2 sm:grid-cols-4" : "grid-cols-2"}`}
            >
              {activeMeta.params.map((paramKey) => {
                const keys = PARAM_I18N[paramKey];
                const rawVal = params[paramKey];
                return (
                  <label key={paramKey} className="block space-y-1">
                    <span className="block text-[10px] text-weak">{t(keys.labelKey)}</span>
                    <input
                      type="text"
                      value={rawVal !== undefined ? String(rawVal) : ""}
                      onChange={(e) => updateParam(paramKey, e.target.value)}
                      placeholder={t(keys.placeholderKey)}
                      className="w-full rounded-md border border-edge bg-bg px-2 py-1 font-mono text-[11px] text-neutral-100 placeholder:text-neutral-600 focus:border-neutral-500 focus:outline-none"
                    />
                  </label>
                );
              })}
            </div>
          )}

          {hasInvalidParam && (
            <p role="alert" className="text-[10px] text-warn">
              {t("bastion.paramIgnoredWarn")}
            </p>
          )}
        </div>

        {/* Step 1: Read-only command preview & 1-click copy */}
        <div className="space-y-2 px-3.5 py-2.5">
          <div className="flex items-center justify-between gap-2">
            <span className="text-[11px] font-medium text-neutral-200">{t("bastion.step1Label")}</span>
            <span className="text-[10px] text-ok">{t("bastion.readOnlyBadge")}</span>
          </div>
          <pre
            data-testid="bastion-command-preview"
            className="max-h-24 overflow-y-auto whitespace-pre-wrap break-all rounded-md border border-edge bg-bg px-2.5 py-2 font-mono text-[11px] leading-relaxed text-neutral-200 select-text"
          >
            {command}
          </pre>
          <div className="flex items-center justify-end gap-2">
            <button
              type="button"
              onClick={() => void handleCopyCommand()}
              className="inline-flex shrink-0 items-center gap-1.5 rounded-md bg-neutral-100 px-3 py-1.5 text-[11px] font-medium text-bg transition-colors hover:bg-white"
            >
              {copied ? <Check size={12} aria-hidden="true" /> : <Copy size={12} aria-hidden="true" />}
              <span>{copied ? t("bastion.copiedCommand") : t("bastion.copyCommand")}</span>
            </button>
          </div>
        </div>

        {/* Step 2: Paste evidence into composer */}
        <div className="space-y-2 px-3.5 py-2.5">
          <span className="block text-[11px] font-medium text-neutral-200">{t("bastion.step2Label")}</span>
          <textarea
            aria-label={t("bastion.pasteAria")}
            rows={3}
            value={pasteDraft}
            onChange={(e) => setPasteDraft(e.target.value)}
            placeholder={t("bastion.pastePlaceholder")}
            className="w-full resize-none rounded-md border border-edge bg-bg px-2.5 py-1.5 font-mono text-[11px] leading-relaxed text-neutral-200 placeholder:text-neutral-600 focus:border-neutral-500 focus:outline-none"
          />
          <div className="flex items-center justify-between gap-2">
            {detectedDraft ? (
              <span className="inline-flex min-w-0 items-center gap-1.5 truncate text-[11px] text-ok">
                <Shield size={11} className="shrink-0" aria-hidden="true" />
                <span className="truncate">
                  {t("bastion.evidenceBadge", {
                    recipe: detectedRecipeLabel,
                    lines: detectedDraft.lineCount,
                  })}
                </span>
              </span>
            ) : (
              <span />
            )}
            <button
              type="button"
              disabled={!pasteDraft.trim()}
              onClick={handleInsert}
              className="shrink-0 rounded-md border border-edge bg-raised px-2.5 py-1 text-[11px] font-medium text-neutral-100 transition-colors hover:border-neutral-500 hover:bg-neutral-800 disabled:opacity-40"
            >
              {t("bastion.insertEvidence")}
            </button>
          </div>
        </div>
      </div>
    </div>
  );
}
