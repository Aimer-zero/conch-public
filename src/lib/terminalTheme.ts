import type { ITheme } from "@xterm/xterm";

/**
 * High-contrast dark terminal palettes shared across SSH/local shells,
 * Kubernetes Pod/Node shells, and session recordings.
 *
 * Ensures directory colors (ANSI blue/brightBlue, cyan, green, and
 * other-writable background combos like LS_COLORS ow=34;42) stay clearly
 * legible on dark surfaces.
 */
export const CONCH_TERMINAL_CONTRAST = 4.5;

export const CONCH_TERMINAL_THEME: ITheme = {
  background: "#0e0e10",
  foreground: "#f4f4f6",
  cursor: "#f4f4f6",
  selectionBackground: "#ffffff26",
  scrollbarSliderBackground: "transparent",
  scrollbarSliderHoverBackground: "transparent",
  scrollbarSliderActiveBackground: "transparent",
  black: "#27272a",
  red: "#f87171",
  green: "#4ade80",
  yellow: "#facc15",
  blue: "#6ea8fe",
  magenta: "#c084fc",
  cyan: "#67e8f9",
  white: "#e4e4e7",
  brightBlack: "#8b92a5",
  brightRed: "#fca5a5",
  brightGreen: "#86efac",
  brightYellow: "#fde047",
  brightBlue: "#93c5fd",
  brightMagenta: "#d8b4fe",
  brightCyan: "#a5f3fc",
  brightWhite: "#fafafa",
};

export type TerminalThemeId = "conch-dark" | "tokyo-night" | "dracula" | "solarized-dark";

export const TERMINAL_THEMES: Record<TerminalThemeId, { label: string; theme: ITheme }> = {
  "conch-dark": {
    label: "Conch 深色（默认）",
    theme: CONCH_TERMINAL_THEME,
  },
  "tokyo-night": {
    label: "Tokyo Night",
    theme: {
      background: "#1a1b26",
      foreground: "#c0caf5",
      cursor: "#c0caf5",
      selectionBackground: "#33467c80",
      black: "#24283b",
      red: "#f7768e",
      green: "#9ece6a",
      yellow: "#e0af68",
      blue: "#7aa2f7",
      magenta: "#bb9af7",
      cyan: "#7dcfff",
      white: "#c0caf5",
      brightBlack: "#8994b8",
      brightRed: "#ff9e64",
      brightGreen: "#b9f27c",
      brightYellow: "#f5d08a",
      brightBlue: "#89b4fa",
      brightMagenta: "#d2b5ff",
      brightCyan: "#9de4ff",
      brightWhite: "#eef2ff",
    },
  },
  dracula: {
    label: "Dracula",
    theme: {
      background: "#1e1f29",
      foreground: "#f8f8f2",
      cursor: "#f8f8f2",
      selectionBackground: "#44475a99",
      black: "#282a36",
      red: "#ff6e6e",
      green: "#50fa7b",
      yellow: "#f1fa8c",
      blue: "#8be9fd",
      magenta: "#ff79c6",
      cyan: "#8be9fd",
      white: "#f8f8f2",
      brightBlack: "#939bc2",
      brightRed: "#ff9292",
      brightGreen: "#69ff94",
      brightYellow: "#ffffa5",
      brightBlue: "#a4f0ff",
      brightMagenta: "#ff92df",
      brightCyan: "#a4ffff",
      brightWhite: "#ffffff",
    },
  },
  "solarized-dark": {
    label: "Solarized Dark",
    theme: {
      background: "#002b36",
      foreground: "#eee8d5",
      cursor: "#93a1a1",
      selectionBackground: "#073642cc",
      black: "#073642",
      red: "#f87171",
      green: "#a3be4c",
      yellow: "#e5b537",
      blue: "#6ea8fe",
      magenta: "#e07ab5",
      cyan: "#4ecdc4",
      white: "#eee8d5",
      brightBlack: "#8ea8ad",
      brightRed: "#fca5a5",
      brightGreen: "#b8d968",
      brightYellow: "#f6cf65",
      brightBlue: "#93c5fd",
      brightMagenta: "#f0a3cf",
      brightCyan: "#7fe3dc",
      brightWhite: "#fdf6e3",
    },
  },
};

export function resolveTerminalTheme(id: TerminalThemeId | string): ITheme {
  const base =
    (TERMINAL_THEMES as Record<string, { label: string; theme: ITheme } | undefined>)[id]?.theme ??
    CONCH_TERMINAL_THEME;
  return {
    ...base,
    scrollbarSliderBackground: "transparent",
    scrollbarSliderHoverBackground: "transparent",
    scrollbarSliderActiveBackground: "transparent",
  };
}
