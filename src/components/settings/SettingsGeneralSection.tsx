import { useEffect, useState } from "react";
import { useI18nStore } from "../../lib/i18n";
import { ipc } from "../../lib/ipc";
import {
  readUiPrefs,
  UI_PREFS_EVENT,
  writeUiPrefs,
  type UiDensity,
  type UiPrefs,
  type UiScale,
} from "../../lib/uiPrefs";
import { useToastStore } from "../../stores/toast";
import { SettingRow, SettingsGroup } from "../ui/SettingRow";

export function SettingsGeneralSection() {
  const locale = useI18nStore((s) => s.locale);
  const setLocale = useI18nStore((s) => s.setLocale);
  const t = useI18nStore((s) => s.t);
  const toast = useToastStore((s) => s.push);

  const [uiPrefs, setUiPrefs] = useState<UiPrefs>(() => readUiPrefs());
  const [minimizeToTray, setMinimizeToTray] = useState<boolean>(true);
  const [trayLoaded, setTrayLoaded] = useState(false);

  useEffect(() => {
    const sync = () => setUiPrefs(readUiPrefs());
    window.addEventListener(UI_PREFS_EVENT, sync);
    return () => window.removeEventListener(UI_PREFS_EVENT, sync);
  }, []);

  useEffect(() => {
    let alive = true;
    if (typeof ipc.schedulerTrayPrefsGet !== "function") {
      setTrayLoaded(true);
      return;
    }
    void ipc
      .schedulerTrayPrefsGet()
      .then((res) => {
        if (alive && res && typeof res.minimizeToTray === "boolean") {
          setMinimizeToTray(res.minimizeToTray);
        }
      })
      .catch(() => {})
      .finally(() => {
        if (alive) setTrayLoaded(true);
      });
    return () => {
      alive = false;
    };
  }, []);

  const updateUi = (patch: Partial<UiPrefs>) => {
    setUiPrefs(writeUiPrefs(patch));
  };

  const toggleTray = async (checked: boolean) => {
    setMinimizeToTray(checked);
    if (typeof ipc.schedulerTrayPrefsSet !== "function") return;
    try {
      const updated = await ipc.schedulerTrayPrefsSet(checked);
      if (updated && typeof updated.minimizeToTray === "boolean") {
        setMinimizeToTray(updated.minimizeToTray);
      }
      toast(
        "success",
        checked ? t("scheduler.closeButtonNowMinimizesConch") : t("scheduler.closeButtonNowExitsConch"),
      );
    } catch {
      /* ignore when backend unavailable in browser preview */
    }
  };

  const scales: readonly UiScale[] = [90, 100, 110];
  const densities: readonly { id: UiDensity; label: string }[] = [
    { id: "compact", label: t("settings.densityCompact") },
    { id: "comfortable", label: t("settings.densityComfortable") },
  ];

  return (
    <div>
      <SettingsGroup title={t("settings.appearanceGroup")}>
        <SettingRow label={t("settings.language")}>
          <div className="ui-segmented" role="group" aria-label={t("settings.language")}>
            <button
              type="button"
              aria-pressed={locale === "zh"}
              onClick={() => setLocale("zh")}
              className="ui-segmented-item"
            >
              简体中文
            </button>
            <button
              type="button"
              aria-pressed={locale === "en"}
              onClick={() => setLocale("en")}
              className="ui-segmented-item"
            >
              English
            </button>
          </div>
        </SettingRow>

        <SettingRow label={t("settings.density")}>
          <div className="ui-segmented" role="group" aria-label={t("settings.density")}>
            {densities.map((d) => (
              <button
                key={d.id}
                type="button"
                aria-pressed={uiPrefs.density === d.id}
                onClick={() => updateUi({ density: d.id })}
                className="ui-segmented-item"
              >
                {d.label}
              </button>
            ))}
          </div>
        </SettingRow>

        <SettingRow label={t("settings.uiScale")}>
          <div className="ui-segmented" role="group" aria-label={t("settings.uiScale")}>
            {scales.map((sc) => (
              <button
                key={sc}
                type="button"
                aria-pressed={uiPrefs.scale === sc}
                onClick={() => updateUi({ scale: sc })}
                className="ui-segmented-item font-mono"
              >
                {sc}%
              </button>
            ))}
          </div>
        </SettingRow>

        <SettingRow label={t("settings.railMode")}>
          <div className="ui-segmented" role="group" aria-label={t("settings.railMode")}>
            <button
              type="button"
              aria-pressed={uiPrefs.railExpanded}
              onClick={() => updateUi({ railExpanded: true })}
              className="ui-segmented-item"
            >
              {t("settings.railModeExpanded")}
            </button>
            <button
              type="button"
              aria-pressed={!uiPrefs.railExpanded}
              onClick={() => updateUi({ railExpanded: false })}
              className="ui-segmented-item"
            >
              {t("settings.railModeCollapsed")}
            </button>
          </div>
        </SettingRow>
      </SettingsGroup>

      <SettingsGroup title={t("settings.behaviorGroup")}>
        <SettingRow
          htmlFor="settings-general-tray-switch"
          label={t("settings.trayClose")}
          title={t("settings.trayCloseDesc")}
        >
          <input
            id="settings-general-tray-switch"
            type="checkbox"
            disabled={!trayLoaded}
            checked={minimizeToTray}
            onChange={(e) => void toggleTray(e.target.checked)}
            className="conch-switch conch-switch-ok"
          />
        </SettingRow>
      </SettingsGroup>
    </div>
  );
}
