import type { LocalEchoMode } from "./predictiveEcho";
import type { TerminalThemeId } from "./terminalTheme";

export type TerminalCursorStyle = "block" | "underline" | "bar";
export type RightClickPasteMode = "disabled" | "always" | "ifContent";

export const DEFAULT_TERMINAL_FONT = "'JetBrains Mono', 'SF Mono', Menlo, monospace";

export interface TerminalFontPreset {
  id: string;
  label: string;
  fontFamily: string;
  nerdFont?: boolean;
}

export const TERMINAL_FONT_PRESETS: TerminalFontPreset[] = [
  { id: "default", label: "默认等宽", fontFamily: DEFAULT_TERMINAL_FONT },
  { id: "jetbrains-mono", label: "JetBrains Mono", fontFamily: "'JetBrains Mono', Menlo, monospace" },
  {
    id: "jetbrains-nf",
    label: "JetBrainsMono Nerd Font",
    fontFamily: "'JetBrainsMono Nerd Font', 'JetBrainsMono NF', 'JetBrains Mono', monospace",
    nerdFont: true,
  },
  {
    id: "meslo-nf",
    label: "MesloLGS NF",
    fontFamily: "'MesloLGS NF', 'MesloLGS Nerd Font', Menlo, monospace",
    nerdFont: true,
  },
  {
    id: "firacode-nf",
    label: "FiraCode Nerd Font",
    fontFamily: "'FiraCode Nerd Font', 'FiraCode NF', 'Fira Code', monospace",
    nerdFont: true,
  },
  {
    id: "hack-nf",
    label: "Hack Nerd Font",
    fontFamily: "'Hack Nerd Font', 'Hack NF', Hack, monospace",
    nerdFont: true,
  },
  {
    id: "caskaydia-nf",
    label: "CaskaydiaCove Nerd Font",
    fontFamily: "'CaskaydiaCove Nerd Font', 'CaskaydiaCove NF', 'Cascadia Code', monospace",
    nerdFont: true,
  },
];

export const TERMINAL_SCROLLBACK_OPTIONS = [2500, 5000, 10000, 25000, 50000, 100000] as const;

export interface TerminalPrefs {
  fontSize: number;
  lineHeight: number;
  fontFamily: string;
  fontLigatures: boolean;
  cursorStyle: TerminalCursorStyle;
  themeId: TerminalThemeId;
  scrollback: number;
  osc52Clipboard: boolean;
  copyOnSelect: boolean;
  rightClickPaste: boolean;
  rightClickPasteMode: RightClickPasteMode;
  middleClickPaste: boolean;
  filePasteAutoUpload: boolean;
  highlightRulesEnabled: boolean;
  rainbowBracketsEnabled: boolean;
  cursorLineHighlight: boolean;
  wideMode: boolean;
  wideModeCols: number;
  shellSuggestions: boolean;
  hostStatusStrip: boolean;
  autoTmux: boolean;
  localEchoMode: LocalEchoMode;
  restoreWorkspaceOnStart: boolean;
  autoReconnectTmuxOnStart: boolean;
}

export const DEFAULT_TERMINAL_PREFS: TerminalPrefs = {
  fontSize: 13,
  lineHeight: 1.35,
  fontFamily: DEFAULT_TERMINAL_FONT,
  fontLigatures: false,
  cursorStyle: "block",
  themeId: "conch-dark",
  scrollback: 10000,
  osc52Clipboard: true,
  copyOnSelect: false,
  rightClickPaste: false,
  rightClickPasteMode: "disabled",
  middleClickPaste: false,
  filePasteAutoUpload: true,
  highlightRulesEnabled: true,
  rainbowBracketsEnabled: false,
  cursorLineHighlight: false,
  wideMode: false,
  wideModeCols: 300,
  shellSuggestions: true,
  hostStatusStrip: true,
  autoTmux: false,
  localEchoMode: "auto",
  restoreWorkspaceOnStart: true,
  autoReconnectTmuxOnStart: false,
};

export const TERMINAL_PREFS_KEY = "conch.terminal.prefs.v1";
export const TERMINAL_PREFS_EVENT = "conch-terminal-prefs-changed";

export function clampFontSize(size: number): number {
  if (!Number.isFinite(size)) return DEFAULT_TERMINAL_PREFS.fontSize;
  return Math.max(10, Math.min(24, Math.round(size)));
}

export function clampScrollback(lines: number): number {
  if (!Number.isFinite(lines)) return DEFAULT_TERMINAL_PREFS.scrollback;
  return Math.max(2500, Math.min(100000, Math.round(lines)));
}

export function clampWideModeCols(cols: number): number {
  if (!Number.isFinite(cols)) return DEFAULT_TERMINAL_PREFS.wideModeCols;
  return Math.max(120, Math.min(500, Math.round(cols)));
}

export function sanitizeFontFamily(value: unknown): string {
  if (typeof value !== "string") return DEFAULT_TERMINAL_FONT;
  const trimmed = value.trim();
  if (!trimmed || trimmed.length > 256 || /[\x00-\x1f\x7f;{}]/.test(trimmed)) {
    return DEFAULT_TERMINAL_FONT;
  }
  return trimmed;
}

function resolveRightClickMode(parsed: Partial<TerminalPrefs>): RightClickPasteMode {
  if (
    parsed.rightClickPasteMode === "disabled" ||
    parsed.rightClickPasteMode === "always" ||
    parsed.rightClickPasteMode === "ifContent"
  ) {
    return parsed.rightClickPasteMode;
  }
  return parsed.rightClickPaste ? "always" : "disabled";
}

let cachedPrefsRaw: string | null | undefined;
let cachedPrefsVal: TerminalPrefs | null = null;

export function readTerminalPrefs(): TerminalPrefs {
  try {
    const raw = localStorage.getItem(TERMINAL_PREFS_KEY);
    if (cachedPrefsVal && raw === cachedPrefsRaw) return cachedPrefsVal;
    if (!raw) {
      cachedPrefsRaw = raw;
      cachedPrefsVal = { ...DEFAULT_TERMINAL_PREFS };
      return cachedPrefsVal;
    }
    const parsed = JSON.parse(raw) as Partial<TerminalPrefs>;
    const rightClickPasteMode = resolveRightClickMode(parsed);
    const val: TerminalPrefs = {
      fontSize: clampFontSize(parsed.fontSize ?? DEFAULT_TERMINAL_PREFS.fontSize),
      lineHeight:
        typeof parsed.lineHeight === "number" && parsed.lineHeight >= 1.1 && parsed.lineHeight <= 1.8
          ? parsed.lineHeight
          : DEFAULT_TERMINAL_PREFS.lineHeight,
      fontFamily: sanitizeFontFamily(parsed.fontFamily),
      fontLigatures: Boolean(parsed.fontLigatures),
      cursorStyle:
        parsed.cursorStyle === "underline" || parsed.cursorStyle === "bar" ? parsed.cursorStyle : "block",
      themeId:
        parsed.themeId === "tokyo-night" ||
        parsed.themeId === "dracula" ||
        parsed.themeId === "solarized-dark"
          ? parsed.themeId
          : "conch-dark",
      scrollback: clampScrollback(parsed.scrollback ?? DEFAULT_TERMINAL_PREFS.scrollback),
      osc52Clipboard: parsed.osc52Clipboard !== false,
      copyOnSelect: Boolean(parsed.copyOnSelect),
      rightClickPaste: rightClickPasteMode !== "disabled",
      rightClickPasteMode,
      middleClickPaste: Boolean(parsed.middleClickPaste),
      filePasteAutoUpload: parsed.filePasteAutoUpload !== false,
      highlightRulesEnabled: parsed.highlightRulesEnabled !== false,
      rainbowBracketsEnabled: Boolean(parsed.rainbowBracketsEnabled),
      cursorLineHighlight: Boolean(parsed.cursorLineHighlight),
      wideMode: Boolean(parsed.wideMode),
      wideModeCols: clampWideModeCols(parsed.wideModeCols ?? DEFAULT_TERMINAL_PREFS.wideModeCols),
      shellSuggestions: parsed.shellSuggestions !== false,
      hostStatusStrip: parsed.hostStatusStrip !== false,
      autoTmux: Boolean(parsed.autoTmux),
      localEchoMode:
        parsed.localEchoMode === "always" || parsed.localEchoMode === "off" ? parsed.localEchoMode : "auto",
      restoreWorkspaceOnStart: parsed.restoreWorkspaceOnStart !== false,
      autoReconnectTmuxOnStart: Boolean(parsed.autoReconnectTmuxOnStart),
    };
    cachedPrefsRaw = raw;
    cachedPrefsVal = val;
    return val;
  } catch {
    return { ...DEFAULT_TERMINAL_PREFS };
  }
}

export function writeTerminalPrefs(patch: Partial<TerminalPrefs>): TerminalPrefs {
  const prev = readTerminalPrefs();
  let rightClickPasteMode = prev.rightClickPasteMode;
  if (patch.rightClickPasteMode !== undefined) {
    rightClickPasteMode = patch.rightClickPasteMode;
  } else if (patch.rightClickPaste !== undefined) {
    rightClickPasteMode = patch.rightClickPaste ? "always" : "disabled";
  }
  const next: TerminalPrefs = {
    ...prev,
    ...patch,
    rightClickPasteMode,
    rightClickPaste: rightClickPasteMode !== "disabled",
    ...(patch.fontSize !== undefined ? { fontSize: clampFontSize(patch.fontSize) } : {}),
    ...(patch.scrollback !== undefined ? { scrollback: clampScrollback(patch.scrollback) } : {}),
    ...(patch.wideModeCols !== undefined ? { wideModeCols: clampWideModeCols(patch.wideModeCols) } : {}),
    ...(patch.fontFamily !== undefined ? { fontFamily: sanitizeFontFamily(patch.fontFamily) } : {}),
  };
  try {
    const serialized = JSON.stringify(next);
    localStorage.setItem(TERMINAL_PREFS_KEY, serialized);
    cachedPrefsRaw = serialized;
    cachedPrefsVal = next;
  } catch {
    cachedPrefsRaw = undefined;
    cachedPrefsVal = null;
    /* ignore storage quota errors */
  }
  window.dispatchEvent(new CustomEvent<TerminalPrefs>(TERMINAL_PREFS_EVENT, { detail: next }));
  return next;
}

export function extractUrlsFromLine(line: string): { url: string; start: number; end: number }[] {
  const results: { url: string; start: number; end: number }[] = [];
  const regex = /https?:\/\/[^\s"'<>`)\]]+/g;
  for (let match = regex.exec(line); match !== null; match = regex.exec(line)) {
    let url = match[0];
    while (/[.,;:!?]$/.test(url)) url = url.slice(0, -1);
    if (url.length > 8) {
      results.push({ url, start: match.index, end: match.index + url.length });
    }
  }
  return results;
}
