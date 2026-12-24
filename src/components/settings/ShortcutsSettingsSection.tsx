import { useEffect, useState } from "react";
import { Keyboard, RotateCcw } from "lucide-react";
import { useI18n } from "../../lib/i18n";
import {
  eventToShortcutCombo,
  formatShortcutDisplay,
  getEffectiveShortcut,
  hydrateShortcutsFromSettings,
  readCustomShortcuts,
  saveCustomShortcuts,
  SHORTCUT_DEFINITIONS,
  SHORTCUTS_CHANGED_EVENT,
  type CustomShortcutsMap,
  type ShortcutActionId,
} from "../../lib/shortcuts";
import { useToastStore } from "../../stores/toast";

export function ShortcutsSettingsSection() {
  const { t, en } = useI18n();
  const pushToast = useToastStore((s) => s.push);
  const [custom, setCustom] = useState<CustomShortcutsMap>(() => readCustomShortcuts());
  const [recordingId, setRecordingId] = useState<ShortcutActionId | null>(null);

  useEffect(() => {
    void hydrateShortcutsFromSettings().then(setCustom);
    const sync = () => setCustom(readCustomShortcuts());
    window.addEventListener(SHORTCUTS_CHANGED_EVENT, sync);
    return () => window.removeEventListener(SHORTCUTS_CHANGED_EVENT, sync);
  }, []);

  useEffect(() => {
    if (!recordingId) return;
    const onKeyDown = (e: KeyboardEvent) => {
      e.preventDefault();
      e.stopPropagation();
      if (e.key === "Escape") {
        setRecordingId(null);
        return;
      }
      const combo = eventToShortcutCombo(e);
      if (!combo) return;

      // Conflict detection across all actions
      const conflict = SHORTCUT_DEFINITIONS.find(
        (d) =>
          d.id !== recordingId && getEffectiveShortcut(d.id, custom).toLowerCase() === combo.toLowerCase(),
      );
      if (conflict) {
        pushToast(
          "error",
          t("shortcuts.conflict", {
            combo: formatShortcutDisplay(combo),
            other: en ? conflict.enLabel : conflict.zhLabel,
          }),
        );
        return;
      }

      const next: CustomShortcutsMap = { ...custom, [recordingId]: combo };
      setCustom(next);
      setRecordingId(null);
      void saveCustomShortcuts(next);
      pushToast("success", t("shortcuts.saved"));
    };
    window.addEventListener("keydown", onKeyDown, true);
    return () => window.removeEventListener("keydown", onKeyDown, true);
  }, [recordingId, custom, en, pushToast, t]);

  async function resetAll() {
    setCustom({});
    await saveCustomShortcuts({});
    pushToast("success", t("shortcuts.resetDone"));
  }

  return (
    <div className="rounded-xl border border-edge bg-panel p-4 text-xs">
      <div className="mb-3 flex flex-wrap items-center justify-between gap-2">
        <h4 className="flex items-center gap-1.5 text-sm font-semibold text-neutral-100">
          <Keyboard size={14} className="text-neutral-300" />
          {t("shortcuts.title")}
        </h4>
        <button
          type="button"
          onClick={() => void resetAll()}
          className="flex items-center gap-1 rounded-md border border-edge bg-bg px-2.5 py-1 text-[11px] text-weak hover:bg-raised hover:text-neutral-100"
        >
          <RotateCcw size={11} />
          {t("shortcuts.resetAll")}
        </button>
      </div>

      <div className="divide-y divide-edge/60 rounded-lg border border-edge bg-bg/60">
        {SHORTCUT_DEFINITIONS.map((def) => {
          const effective = getEffectiveShortcut(def.id, custom);
          const isCustom = Boolean(custom[def.id] && custom[def.id] !== def.defaultCombo);
          const isRecording = recordingId === def.id;
          return (
            <div key={def.id} className="flex items-center justify-between gap-3 px-3 py-2">
              <span className="text-neutral-200">{en ? def.enLabel : def.zhLabel}</span>
              <div className="flex items-center gap-2">
                {isCustom && (
                  <button
                    type="button"
                    onClick={() => {
                      const next = { ...custom };
                      delete next[def.id];
                      setCustom(next);
                      void saveCustomShortcuts(next);
                    }}
                    className="text-[10.5px] text-weak hover:text-neutral-200"
                  >
                    {t("shortcuts.resetOne")}
                  </button>
                )}
                <button
                  type="button"
                  onClick={() => setRecordingId(isRecording ? null : def.id)}
                  className={`min-w-24 rounded-md border px-2.5 py-1 font-mono text-[11px] transition-colors ${
                    isRecording
                      ? "border-warn/60 bg-warn/15 text-warn"
                      : isCustom
                        ? "border-ok/40 bg-ok/10 text-ok"
                        : "border-edge bg-panel text-neutral-200 hover:bg-raised"
                  }`}
                >
                  {isRecording ? t("shortcuts.recording") : formatShortcutDisplay(effective)}
                </button>
              </div>
            </div>
          );
        })}
      </div>
    </div>
  );
}
