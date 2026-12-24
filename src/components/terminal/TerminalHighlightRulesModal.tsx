import { useState } from "react";
import { Plus, RotateCcw, Sparkles, Trash2, X } from "lucide-react";
import { useI18n } from "../../lib/i18n";
import { useDialog } from "../../lib/useDialog";
import {
  BUILTIN_HIGHLIGHT_RULES,
  loadHighlightRules,
  saveHighlightRules,
  validateHighlightPattern,
  type TerminalHighlightRule,
} from "../../lib/terminalDecorations";

const COLOR_SWATCHES = [
  "#e56b6f",
  "#d99b52",
  "#eab308",
  "#4cc38a",
  "#2dd4bf",
  "#38bdf8",
  "#60a5fa",
  "#a78bfa",
  "#f472b6",
  "#a1a1aa",
] as const;

export function TerminalHighlightRulesModal({ onClose }: { onClose: () => void }) {
  const { t } = useI18n();
  const dialogRef = useDialog(onClose);
  const [rules, setRules] = useState<TerminalHighlightRule[]>(() => loadHighlightRules());
  const [newName, setNewName] = useState("");
  const [newPattern, setNewPattern] = useState("");
  const [newColor, setNewColor] = useState<string>("#4cc38a");
  const [patternError, setPatternError] = useState<string | null>(null);

  const commit = (next: TerminalHighlightRule[]) => {
    setRules(next);
    saveHighlightRules(next);
  };

  const handleToggle = (id: string) => {
    commit(rules.map((r) => (r.id === id ? { ...r, enabled: !r.enabled } : r)));
  };

  const handleColor = (id: string, color: string) => {
    commit(rules.map((r) => (r.id === id ? { ...r, color } : r)));
  };

  const handleDelete = (id: string) => {
    commit(rules.filter((r) => r.id !== id));
  };

  const handleReset = () => {
    commit(BUILTIN_HIGHLIGHT_RULES.map((r) => ({ ...r })));
  };

  const handleAdd = (e: React.FormEvent) => {
    e.preventDefault();
    const err = validateHighlightPattern(newPattern);
    if (err) {
      setPatternError(err);
      return;
    }
    const name = newName.trim() || newPattern.trim().slice(0, 24);
    const created: TerminalHighlightRule = {
      id: `custom-${Date.now()}-${Math.random().toString(36).slice(2, 6)}`,
      name,
      pattern: newPattern.trim(),
      color: newColor,
      enabled: true,
      builtin: false,
    };
    commit([created, ...rules]);
    setNewName("");
    setNewPattern("");
    setPatternError(null);
  };

  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/75 p-4 backdrop-blur-sm">
      <div
        ref={dialogRef}
        role="dialog"
        aria-modal="true"
        aria-label={t("shellParity.highlightRulesTitle")}
        tabIndex={-1}
        className="flex max-h-[85vh] w-[720px] max-w-full flex-col overflow-hidden rounded-xl border border-edge bg-panel text-xs shadow-2xl"
      >
        <div className="flex items-center justify-between border-b border-edge bg-sidebar px-4 py-3">
          <h2 className="flex min-w-0 items-center gap-2 text-sm font-semibold text-neutral-100">
            <Sparkles size={14} className="shrink-0 text-neutral-300" aria-hidden="true" />
            <span className="truncate">{t("shellParity.highlightRulesTitle")}</span>
          </h2>
          <div className="flex shrink-0 items-center gap-1.5">
            <button
              type="button"
              onClick={handleReset}
              className="inline-flex items-center gap-1 rounded-md border border-edge bg-bg px-2.5 py-1 text-xs text-neutral-300 hover:bg-raised hover:text-neutral-100"
            >
              <RotateCcw size={12} aria-hidden="true" />
              {t("shellParity.highlightResetDefaults")}
            </button>
            <button
              type="button"
              onClick={onClose}
              aria-label={t("common.close")}
              className="rounded-md p-1.5 text-weak hover:bg-raised hover:text-neutral-100"
            >
              <X size={14} />
            </button>
          </div>
        </div>

        <form onSubmit={handleAdd} className="border-b border-edge bg-bg/70 px-4 py-3">
          <div className="grid grid-cols-1 gap-2 sm:grid-cols-[160px_minmax(0,1fr)_auto]">
            <input
              type="text"
              value={newName}
              onChange={(e) => setNewName(e.target.value)}
              placeholder={t("shellParity.highlightRuleName")}
              aria-label={t("shellParity.highlightRuleName")}
              className="rounded-md border border-edge bg-panel px-2.5 py-1.5 text-xs text-neutral-100 outline-none placeholder:text-weak focus:border-neutral-400"
            />
            <input
              type="text"
              value={newPattern}
              onChange={(e) => {
                setNewPattern(e.target.value);
                setPatternError(e.target.value.trim() ? validateHighlightPattern(e.target.value) : null);
              }}
              placeholder={t("shellParity.highlightRulePattern")}
              aria-label={t("shellParity.highlightRulePattern")}
              className="rounded-md border border-edge bg-panel px-2.5 py-1.5 font-mono text-xs text-neutral-100 outline-none placeholder:text-weak focus:border-neutral-400"
            />
            <button
              type="submit"
              disabled={!newPattern.trim() || !!patternError}
              className="inline-flex items-center justify-center gap-1 rounded-md bg-neutral-100 px-3 py-1.5 font-medium text-bg hover:bg-white disabled:opacity-40"
            >
              <Plus size={12} aria-hidden="true" />
              {t("shellParity.highlightAddRule")}
            </button>
          </div>
          <div className="mt-2 flex flex-wrap items-center justify-between gap-2">
            <div className="flex items-center gap-1.5">
              {COLOR_SWATCHES.map((swatch) => (
                <button
                  key={swatch}
                  type="button"
                  aria-label={swatch}
                  onClick={() => setNewColor(swatch)}
                  className={`h-4 w-4 rounded-full border transition-transform ${
                    newColor === swatch
                      ? "scale-110 border-white"
                      : "border-white/15 opacity-75 hover:opacity-100"
                  }`}
                  style={{ backgroundColor: swatch }}
                />
              ))}
            </div>
            {patternError && (
              <span role="alert" className="font-mono text-[11px] text-danger">
                {patternError}
              </span>
            )}
          </div>
        </form>

        <div className="min-h-0 flex-1 overflow-y-auto divide-y divide-edge/70">
          {rules.map((rule) => (
            <div
              key={rule.id}
              className="flex items-center gap-3 px-4 py-2.5 transition-colors hover:bg-white/[0.02]"
            >
              <input
                type="checkbox"
                checked={rule.enabled}
                onChange={() => handleToggle(rule.id)}
                aria-label={rule.name}
                className="conch-switch conch-switch-ok shrink-0"
              />
              <div className="min-w-0 flex-1">
                <div className="flex items-center gap-2">
                  <span
                    className="h-2.5 w-2.5 shrink-0 rounded-full border border-white/15"
                    style={{ backgroundColor: rule.color }}
                  />
                  <span className="truncate font-medium text-neutral-100">{rule.name}</span>
                  <span
                    className="rounded border border-edge bg-bg px-1.5 py-0.5 font-mono text-[10px]"
                    style={{ color: rule.color }}
                  >
                    Abc 123
                  </span>
                </div>
                <p className="mt-0.5 truncate font-mono text-[11px] text-weak" title={rule.pattern}>
                  {rule.pattern}
                </p>
              </div>
              <div className="flex shrink-0 items-center gap-1">
                {COLOR_SWATCHES.slice(0, 6).map((swatch) => (
                  <button
                    key={swatch}
                    type="button"
                    aria-label={`${rule.name} ${swatch}`}
                    onClick={() => handleColor(rule.id, swatch)}
                    className={`h-3.5 w-3.5 rounded-full border ${
                      rule.color === swatch ? "border-white" : "border-white/10 opacity-55 hover:opacity-100"
                    }`}
                    style={{ backgroundColor: swatch }}
                  />
                ))}
                {!rule.builtin && (
                  <button
                    type="button"
                    aria-label={t("common.delete")}
                    onClick={() => handleDelete(rule.id)}
                    className="ml-1 rounded p-1 text-weak hover:bg-raised hover:text-danger"
                  >
                    <Trash2 size={12} />
                  </button>
                )}
              </div>
            </div>
          ))}
        </div>
      </div>
    </div>
  );
}
