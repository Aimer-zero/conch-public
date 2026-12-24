import { type CSSProperties, useEffect, useState } from "react";
import { Check, RotateCcw, TerminalSquare } from "lucide-react";
import { TERMINAL_THEMES, type TerminalThemeId } from "../../lib/terminalTheme";
import { useI18n } from "../../lib/i18n";
import {
  DEFAULT_TERMINAL_PREFS,
  readTerminalPrefs,
  TERMINAL_FONT_PRESETS,
  TERMINAL_PREFS_EVENT,
  TERMINAL_SCROLLBACK_OPTIONS,
  writeTerminalPrefs,
  type RightClickPasteMode,
  type TerminalCursorStyle,
  type TerminalPrefs,
} from "../../lib/terminalPrefs";
import { Select } from "../Select";
import { SettingRow, SettingsGroup } from "../ui/SettingRow";
import { TerminalHighlightRulesModal } from "../terminal/TerminalHighlightRulesModal";
import "../../styles/terminal-m5.css";

const CUSTOM_FONT_VALUE = "__custom__";

function resolveFontSelectValue(fontFamily: string): string {
  const matched = TERMINAL_FONT_PRESETS.find((preset) => preset.fontFamily === fontFamily);
  return matched ? matched.fontFamily : CUSTOM_FONT_VALUE;
}

export function TerminalAppearanceSettings() {
  const { t, en } = useI18n();
  const [prefs, setPrefs] = useState<TerminalPrefs>(readTerminalPrefs);
  const [highlightRulesOpen, setHighlightRulesOpen] = useState(false);
  const [customMode, setCustomMode] = useState<boolean>(
    () => resolveFontSelectValue(readTerminalPrefs().fontFamily) === CUSTOM_FONT_VALUE,
  );
  const [customFontDraft, setCustomFontDraft] = useState<string>(() => readTerminalPrefs().fontFamily);

  useEffect(() => {
    const sync = (e: Event) => {
      const next = (e as CustomEvent<TerminalPrefs>).detail ?? readTerminalPrefs();
      setPrefs(next);
      setCustomFontDraft(next.fontFamily);
      if (resolveFontSelectValue(next.fontFamily) === CUSTOM_FONT_VALUE) {
        setCustomMode(true);
      }
    };
    window.addEventListener(TERMINAL_PREFS_EVENT, sync);
    return () => window.removeEventListener(TERMINAL_PREFS_EVENT, sync);
  }, []);

  const update = (patch: Partial<TerminalPrefs>) => setPrefs(writeTerminalPrefs(patch));
  const themeLabel = (id: TerminalThemeId) =>
    id === "conch-dark" && en ? "Conch Dark (Default)" : TERMINAL_THEMES[id].label;
  const activeThemeEntry = TERMINAL_THEMES[prefs.themeId];
  const activeTheme = activeThemeEntry.theme;
  const selectValue = customMode ? CUSTOM_FONT_VALUE : resolveFontSelectValue(prefs.fontFamily);
  const fontOptions = [
    ...TERMINAL_FONT_PRESETS.map((preset) => ({
      value: preset.fontFamily,
      label: preset.id === "default" && en ? "Default Monospace" : preset.label,
    })),
    { value: CUSTOM_FONT_VALUE, label: t("settings.custom") },
  ];

  const fontPct = ((prefs.fontSize - 10) / (24 - 10)) * 100;
  const switchRow = (
    id: string,
    label: string,
    checked: boolean,
    onChange: (next: boolean) => void,
    tooltip?: string,
    disabled?: boolean,
  ) => (
    <SettingRow label={label} title={tooltip} htmlFor={id} className={disabled ? "opacity-55" : undefined}>
      <input
        id={id}
        type="checkbox"
        checked={checked}
        disabled={disabled}
        onChange={(e) => onChange(e.currentTarget.checked)}
        className="conch-switch conch-switch-ok shrink-0"
      />
    </SettingRow>
  );
  const cursorGlyph = (
    <span
      aria-hidden="true"
      className="inline-block align-middle"
      style={{
        width: prefs.cursorStyle === "bar" ? 2 : "0.6em",
        height: prefs.cursorStyle === "underline" ? 2 : "1.15em",
        marginTop: prefs.cursorStyle === "underline" ? "0.9em" : undefined,
        background: activeTheme.cursor ?? activeTheme.foreground,
      }}
    />
  );

  const anchors = [
    { id: "term-section-theme", label: t("settings.anchorTheme") },
    { id: "term-section-font", label: t("settings.anchorFont") },
    { id: "term-section-cursor", label: t("settings.anchorCursor") },
    { id: "term-section-session", label: t("settings.anchorSession") },
  ] as const;

  return (
    <div className="space-y-5 text-xs">
      {/* Quick section jump pills */}
      <nav aria-label={t("settings.terminal")} className="flex flex-wrap items-center gap-1.5">
        {anchors.map((a) => (
          <button
            key={a.id}
            type="button"
            onClick={() =>
              document.getElementById(a.id)?.scrollIntoView({ behavior: "smooth", block: "start" })
            }
            className="settings-chip"
          >
            {a.label}
          </button>
        ))}
      </nav>

      {/* 1. Live terminal preview */}
      <div className="settings-term-preview" style={{ background: activeTheme.background }}>
        <div className="settings-term-preview-bar">
          <span className="flex items-center gap-2.5">
            <span aria-hidden="true" className="flex items-center gap-1.5">
              <span className="h-2.5 w-2.5 rounded-full bg-[#ff5f56]/85" />
              <span className="h-2.5 w-2.5 rounded-full bg-[#ffbd2e]/85" />
              <span className="h-2.5 w-2.5 rounded-full bg-[#27c93f]/85" />
            </span>
            <span className="inline-flex items-center gap-1.5 font-mono text-[11px] text-white/45">
              <TerminalSquare size={11} aria-hidden="true" />
              zsh — {t("settings.terminalPreview")}
            </span>
          </span>
          <span className="flex items-center gap-1.5 font-mono text-[10px] text-white/55">
            <span className="rounded bg-white/[0.07] px-1.5 py-0.5">{themeLabel(prefs.themeId)}</span>
            <span className="rounded bg-white/[0.07] px-1.5 py-0.5 tabular-nums">
              {prefs.fontSize}px / {prefs.lineHeight}x
            </span>
          </span>
        </div>
        <div
          aria-label={t("settings.terminalColorPreview")}
          className={`settings-term-preview-body ${prefs.fontLigatures ? "conch-ligatures-on" : "conch-ligatures-off"}`}
          style={{
            color: activeTheme.foreground,
            fontFamily: prefs.fontFamily,
            fontSize: `${prefs.fontSize}px`,
            lineHeight: prefs.lineHeight,
          }}
        >
          <div>
            <span style={{ color: activeTheme.green }}>deploy@prod-web-01</span>
            <span>:</span>
            <span style={{ color: activeTheme.blue }}>~/app</span>
            <span style={{ color: activeTheme.magenta }}> (main)</span>
            <span> $ ls -la</span>
          </div>
          <div>
            <span style={{ color: activeTheme.blue }}>drwxr-xr-x</span>
            <span> deploy staff </span>
            <span style={{ color: activeTheme.blue }}>config/</span>
            <span> </span>
            <span style={{ color: activeTheme.cyan }}>nginx.conf</span>
            <span> </span>
            <span style={{ color: activeTheme.yellow }}>README.md</span>
          </div>
          <div>
            <span style={{ color: activeTheme.green }}>✓</span>
            <span> healthcheck passed </span>
            <span style={{ color: activeTheme.red }}>0 errors</span>
            <span className="opacity-80">{"  -> => !== === >= <="}</span>
          </div>
          <div>
            <span style={{ color: activeTheme.green }}>deploy@prod-web-01</span>
            <span>:</span>
            <span style={{ color: activeTheme.blue }}>~/app</span>
            <span> $ </span>
            {cursorGlyph}
          </div>
        </div>
      </div>

      {/* 2. Theme picker */}
      <SettingsGroup id="term-section-theme" title={t("settings.colorTheme")}>
        <div className="settings-theme-grid" role="group" aria-label={t("settings.colorTheme")}>
          {(Object.keys(TERMINAL_THEMES) as TerminalThemeId[]).map((id) => {
            const { theme } = TERMINAL_THEMES[id];
            const selected = prefs.themeId === id;
            return (
              <button
                key={id}
                type="button"
                aria-pressed={selected}
                aria-label={themeLabel(id)}
                onClick={() => update({ themeId: id })}
                className="settings-theme-card"
              >
                <span
                  aria-hidden="true"
                  className="settings-theme-thumb block"
                  style={{ background: theme.background, color: theme.foreground }}
                >
                  <span className="block">
                    <span style={{ color: theme.green }}>user@prod</span>
                    <span style={{ color: theme.blue }}> ~/app</span>
                    <span> $</span>
                  </span>
                  <span className="block">
                    <span style={{ color: theme.blue }}>src/</span>
                    <span style={{ color: theme.cyan }}> app.ts</span>
                    <span style={{ color: theme.yellow }}> .env</span>
                  </span>
                  <span className="mt-1.5 flex gap-1">
                    {[theme.red, theme.green, theme.yellow, theme.blue, theme.magenta, theme.cyan].map(
                      (swatch, idx) => (
                        <span key={idx} className="h-1.5 w-3 rounded-sm" style={{ background: swatch }} />
                      ),
                    )}
                  </span>
                </span>
                <span className="settings-theme-name">
                  {selected && <Check size={11} aria-hidden="true" className="shrink-0" />}
                  <span className="truncate">{themeLabel(id)}</span>
                </span>
              </button>
            );
          })}
        </div>
      </SettingsGroup>

      {/* 3. Typography */}
      <SettingsGroup id="term-section-font" title={t("settings.fontTypography")}>
        <SettingRow label={t("settings.terminalFontNerdFontSupported")}>
          <Select
            aria-label={t("settings.terminalFont")}
            className="w-56"
            value={selectValue}
            options={fontOptions}
            onValueChange={(nextVal) => {
              if (nextVal === CUSTOM_FONT_VALUE) {
                setCustomMode(true);
                setCustomFontDraft(prefs.fontFamily);
              } else {
                setCustomMode(false);
                setCustomFontDraft(nextVal);
                update({ fontFamily: nextVal });
              }
            }}
          />
        </SettingRow>
        {customMode && (
          <SettingRow label={t("settings.customTerminalFont")} htmlFor="terminal-custom-font">
            <input
              id="terminal-custom-font"
              aria-label={t("settings.customTerminalFont")}
              type="text"
              value={customFontDraft}
              placeholder="'JetBrainsMono Nerd Font', Menlo, monospace"
              onChange={(e) => {
                const val = e.currentTarget.value;
                setCustomFontDraft(val);
                if (val.trim()) update({ fontFamily: val });
              }}
              className="settings-input w-80 font-mono"
            />
          </SettingRow>
        )}
        <SettingRow label={t("settings.fontSize")} htmlFor="terminal-font-size">
          <button
            type="button"
            aria-label={t("settings.decreaseFontSize")}
            className="ui-btn ui-btn-ghost ui-btn-sm font-mono"
            onClick={() => update({ fontSize: prefs.fontSize - 1 })}
          >
            A-
          </button>
          <input
            id="terminal-font-size"
            type="range"
            min={10}
            max={24}
            value={prefs.fontSize}
            onChange={(e) => update({ fontSize: Number(e.currentTarget.value) })}
            className="settings-range"
            style={{ "--fill": `${fontPct}%` } as CSSProperties}
          />
          <button
            type="button"
            aria-label={t("settings.increaseFontSize")}
            className="ui-btn ui-btn-ghost ui-btn-sm font-mono"
            onClick={() => update({ fontSize: prefs.fontSize + 1 })}
          >
            A+
          </button>
          <span className="settings-value">{prefs.fontSize} px</span>
        </SettingRow>
        <SettingRow label={t("settings.lineHeight")}>
          <div className="ui-segmented" role="group" aria-label={t("settings.terminalLineHeight")}>
            {[1.2, 1.35, 1.5].map((lh) => (
              <button
                key={lh}
                type="button"
                aria-pressed={prefs.lineHeight === lh}
                className="ui-segmented-item font-mono"
                onClick={() => update({ lineHeight: lh })}
              >
                {lh}x
              </button>
            ))}
          </div>
        </SettingRow>
        {switchRow(
          "terminal-ligatures",
          t("settings.enableProgrammingLigaturesFontLigatu"),
          prefs.fontLigatures,
          (v) => update({ fontLigatures: v }),
        )}
        <SettingRow label={t("settings.scrollbackBufferLines")}>
          <Select
            aria-label={t("settings.scrollbackLines")}
            className="w-56"
            value={String(prefs.scrollback)}
            options={TERMINAL_SCROLLBACK_OPTIONS.map((n) => ({
              value: String(n),
              label: t("settings.lines", { value: n.toLocaleString() }),
            }))}
            onValueChange={(v) => update({ scrollback: Number(v) })}
          />
        </SettingRow>
      </SettingsGroup>

      {/* 4. Cursor & interaction */}
      <SettingsGroup id="term-section-cursor" title={t("settings.cursorInteraction")}>
        <SettingRow label={t("settings.cursorStyle")}>
          <div className="ui-segmented" role="group" aria-label={t("settings.terminalCursorStyle")}>
            {(
              [
                { id: "block", label: t("settings.block") },
                { id: "bar", label: t("settings.bar") },
                { id: "underline", label: t("settings.underline") },
              ] as { id: TerminalCursorStyle; label: string }[]
            ).map((opt) => (
              <button
                key={opt.id}
                type="button"
                aria-pressed={prefs.cursorStyle === opt.id}
                className="ui-segmented-item"
                onClick={() => update({ cursorStyle: opt.id })}
              >
                {opt.label}
              </button>
            ))}
          </div>
        </SettingRow>
        {switchRow(
          "terminal-osc52",
          t("settings.allowRemoteAppsToWrite"),
          prefs.osc52Clipboard,
          (v) => update({ osc52Clipboard: v }),
          t("settings.supportsRemoteCopyInTmux"),
        )}
        {switchRow(
          "terminal-copy-on-select",
          t("settings.autoCopySelectedTerminalText"),
          prefs.copyOnSelect,
          (v) => update({ copyOnSelect: v }),
        )}
        <SettingRow
          label={t("shellParity.rightClickPasteMode")}
          title={t("settings.copiesWhenTextIsSelected")}
        >
          <Select
            aria-label={t("shellParity.rightClickPasteMode")}
            className="w-60"
            value={prefs.rightClickPasteMode}
            onValueChange={(v) => update({ rightClickPasteMode: v as RightClickPasteMode })}
            options={[
              { value: "disabled", label: t("shellParity.rightClickDisabled") },
              { value: "always", label: t("shellParity.rightClickAlways") },
              { value: "ifContent", label: t("shellParity.rightClickIfContent") },
            ]}
          />
        </SettingRow>
        {switchRow(
          "terminal-middle-click-paste",
          t("shellParity.middleClickPaste"),
          prefs.middleClickPaste,
          (v) => update({ middleClickPaste: v }),
        )}
        {switchRow(
          "terminal-file-paste-upload",
          t("shellParity.filePasteUpload"),
          prefs.filePasteAutoUpload,
          (v) => update({ filePasteAutoUpload: v }),
        )}
        <SettingRow label={t("shellParity.highlightRules")}>
          <div className="flex items-center gap-2">
            <button
              type="button"
              onClick={() => setHighlightRulesOpen(true)}
              className="ui-btn ui-btn-secondary"
            >
              {t("shellParity.highlightRules")}
            </button>
            <input
              id="terminal-highlight-rules"
              type="checkbox"
              checked={prefs.highlightRulesEnabled}
              onChange={(e) => update({ highlightRulesEnabled: e.currentTarget.checked })}
              aria-label={t("shellParity.highlightRules")}
              className="conch-switch conch-switch-ok shrink-0"
            />
          </div>
        </SettingRow>
        {switchRow(
          "terminal-rainbow-brackets",
          t("shellParity.rainbowBrackets"),
          prefs.rainbowBracketsEnabled,
          (v) => update({ rainbowBracketsEnabled: v }),
        )}
        {switchRow(
          "terminal-cursor-line-highlight",
          t("shellParity.cursorLineHighlight"),
          prefs.cursorLineHighlight,
          (v) => update({ cursorLineHighlight: v }),
        )}
        <SettingRow label={t("shellParity.wideMode")}>
          <div className="flex items-center gap-2">
            {prefs.wideMode && (
              <Select
                aria-label={t("shellParity.wideModeCols")}
                className="w-28"
                value={String(prefs.wideModeCols)}
                onValueChange={(v) => update({ wideModeCols: Number(v) })}
                options={[180, 240, 300, 400, 500].map((c) => ({ value: String(c), label: `${c} cols` }))}
              />
            )}
            <input
              id="terminal-wide-mode"
              type="checkbox"
              checked={prefs.wideMode}
              onChange={(e) => update({ wideMode: e.currentTarget.checked })}
              aria-label={t("shellParity.wideMode")}
              className="conch-switch conch-switch-ok shrink-0"
            />
          </div>
        </SettingRow>
        {switchRow(
          "terminal-host-status",
          t("settings.showCompactHostStatusBar"),
          prefs.hostStatusStrip,
          (v) => update({ hostStatusStrip: v }),
        )}
        {switchRow(
          "terminal-shell-suggestions",
          t("settings.showSmartShellCommandSuggestions"),
          prefs.shellSuggestions,
          (v) => update({ shellSuggestions: v }),
        )}
      </SettingsGroup>

      {/* 5. Session recovery */}
      <SettingsGroup id="term-section-session" title={t("settings.sessionRecoveryWorkspace")}>
        {switchRow(
          "terminal-auto-tmux",
          t("settings.autoAttachPersistentTmuxSession"),
          prefs.autoTmux,
          (v) => update({ autoTmux: v }),
          t("settings.attachesAutomaticallyWhenRemoteTmux"),
        )}
        <SettingRow label={t("settings.localEchoMode")} title={t("settings.localEchoModeHint")}>
          <Select
            aria-label={t("settings.localEchoMode")}
            className="w-56"
            value={prefs.localEchoMode}
            onValueChange={(v) => update({ localEchoMode: v as "auto" | "always" | "off" })}
            options={[
              { value: "auto", label: t("settings.localEchoAuto") },
              { value: "always", label: t("settings.localEchoAlways") },
              { value: "off", label: t("settings.localEchoOff") },
            ]}
          />
        </SettingRow>
        {switchRow(
          "terminal-restore-workspace",
          t("settings.restoreLastWorkspaceTabsAnd"),
          prefs.restoreWorkspaceOnStart,
          (v) => update({ restoreWorkspaceOnStart: v }),
        )}
        {switchRow(
          "terminal-auto-reconnect-tmux",
          t("settings.autoReconnectRestoredPersistentTmux"),
          prefs.autoReconnectTmuxOnStart,
          (v) => update({ autoReconnectTmuxOnStart: v }),
          undefined,
          !prefs.restoreWorkspaceOnStart,
        )}
      </SettingsGroup>

      <div className="flex flex-wrap items-center justify-end gap-3 px-0.5">
        <button
          type="button"
          className="ui-btn ui-btn-secondary"
          onClick={() => {
            setCustomMode(false);
            setCustomFontDraft(DEFAULT_TERMINAL_PREFS.fontFamily);
            update(DEFAULT_TERMINAL_PREFS);
          }}
        >
          <RotateCcw size={12} aria-hidden="true" />
          {t("settings.resetDefaults")}
        </button>
      </div>
      {highlightRulesOpen && <TerminalHighlightRulesModal onClose={() => setHighlightRulesOpen(false)} />}
    </div>
  );
}
