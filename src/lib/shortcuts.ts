import { ipc } from "./ipc";

export type ShortcutActionId =
  | "commandPalette"
  | "newLocalTab"
  | "closeTab"
  | "splitRight"
  | "splitDown"
  | "toggleAgent"
  | "terminalSearch"
  | "clearTerminal"
  | "hideToTray"
  | "openDatabase";

export interface ShortcutDefinition {
  id: ShortcutActionId;
  defaultCombo: string;
  zhLabel: string;
  enLabel: string;
}

export const SHORTCUT_DEFINITIONS: ShortcutDefinition[] = [
  { id: "commandPalette", defaultCombo: "Mod+K", zhLabel: "打开命令面板", enLabel: "Command Palette" },
  { id: "newLocalTab", defaultCombo: "Mod+T", zhLabel: "新建本地终端标签", enLabel: "New Local Terminal" },
  { id: "closeTab", defaultCombo: "Mod+W", zhLabel: "关闭当前标签页", enLabel: "Close Current Tab" },
  { id: "splitRight", defaultCombo: "Mod+D", zhLabel: "向右分屏", enLabel: "Split Pane Right" },
  { id: "splitDown", defaultCombo: "Mod+Shift+D", zhLabel: "向下分屏", enLabel: "Split Pane Down" },
  {
    id: "toggleAgent",
    defaultCombo: "Mod+I",
    zhLabel: "切换 Shell / AI Agent",
    enLabel: "Toggle Shell / AI Agent",
  },
  { id: "terminalSearch", defaultCombo: "Mod+F", zhLabel: "终端内搜索", enLabel: "Find in Terminal" },
  {
    id: "clearTerminal",
    defaultCombo: "Mod+Shift+L",
    zhLabel: "清屏终端缓冲",
    enLabel: "Clear Terminal Buffer",
  },
  {
    id: "openDatabase",
    defaultCombo: "Mod+Shift+B",
    zhLabel: "打开 SQL 数据库工作台",
    enLabel: "Open SQL Database Workbench",
  },
  {
    id: "hideToTray",
    defaultCombo: "Mod+Shift+H",
    zhLabel: "隐藏到系统托盘",
    enLabel: "Hide to System Tray",
  },
];

export const SHORTCUTS_STORAGE_KEY = "conch.shortcuts.custom.v1";
export const SHORTCUTS_SETTING_KEY = "shortcuts.custom.v1";
export const SHORTCUTS_CHANGED_EVENT = "conch-shortcuts-changed";

export type CustomShortcutsMap = Partial<Record<ShortcutActionId, string>>;

export function readCustomShortcuts(): CustomShortcutsMap {
  try {
    const raw = localStorage.getItem(SHORTCUTS_STORAGE_KEY);
    if (!raw) return {};
    const parsed = JSON.parse(raw);
    return parsed && typeof parsed === "object" ? (parsed as CustomShortcutsMap) : {};
  } catch {
    return {};
  }
}

export async function hydrateShortcutsFromSettings(): Promise<CustomShortcutsMap> {
  try {
    const raw = await ipc.settingsGet(SHORTCUTS_SETTING_KEY);
    if (raw) {
      const parsed = JSON.parse(raw) as CustomShortcutsMap;
      if (parsed && typeof parsed === "object") {
        localStorage.setItem(SHORTCUTS_STORAGE_KEY, JSON.stringify(parsed));
        window.dispatchEvent(new Event(SHORTCUTS_CHANGED_EVENT));
        return parsed;
      }
    }
  } catch {
    // Ignore when running outside Tauri
  }
  return readCustomShortcuts();
}

export async function saveCustomShortcuts(map: CustomShortcutsMap): Promise<void> {
  const clean: CustomShortcutsMap = {};
  for (const def of SHORTCUT_DEFINITIONS) {
    const val = map[def.id]?.trim();
    if (val && val !== def.defaultCombo) {
      clean[def.id] = val;
    }
  }
  const serialized = JSON.stringify(clean);
  localStorage.setItem(SHORTCUTS_STORAGE_KEY, serialized);
  window.dispatchEvent(new Event(SHORTCUTS_CHANGED_EVENT));
  try {
    await ipc.settingsSet(SHORTCUTS_SETTING_KEY, serialized);
  } catch {
    // Non-fatal in browser/test mode
  }
}

export function getEffectiveShortcut(
  id: ShortcutActionId,
  custom: CustomShortcutsMap = readCustomShortcuts(),
): string {
  const def = SHORTCUT_DEFINITIONS.find((d) => d.id === id);
  return custom[id] || def?.defaultCombo || "";
}

export function isMacPlatform(): boolean {
  return (
    typeof navigator !== "undefined" &&
    /Mac|iPhone|iPad/i.test(navigator.platform || navigator.userAgent || "")
  );
}

export function formatShortcutDisplay(combo: string): string {
  const isMac = isMacPlatform();
  return combo
    .replace(/Mod\+/g, isMac ? "⌘" : "Ctrl+")
    .replace(/Ctrl\+/g, isMac ? "⌃" : "Ctrl+")
    .replace(/Shift\+/g, isMac ? "⇧" : "Shift+")
    .replace(/Alt\+/g, isMac ? "⌥" : "Alt+");
}

export function eventToShortcutCombo(e: KeyboardEvent, macOverride?: boolean): string | null {
  const key = e.key;
  if (["Meta", "Control", "Shift", "Alt"].includes(key)) return null;
  const isMac = macOverride ?? isMacPlatform();
  const parts: string[] = [];
  if (isMac) {
    // On macOS, keep Cmd (Mod) and Ctrl strictly separate so Unix terminal controls
    // (Ctrl+W, Ctrl+D, Ctrl+T, Ctrl+K, Ctrl+F, Ctrl+I, Ctrl+L) never trigger app shortcuts.
    if (e.metaKey) parts.push("Mod");
    if (e.ctrlKey) parts.push("Ctrl");
  } else {
    if (e.ctrlKey || e.metaKey) parts.push("Mod");
  }
  if (e.shiftKey) parts.push("Shift");
  if (e.altKey) parts.push("Alt");
  if (parts.length === 0) return null; // Require at least one modifier
  const normalizedKey = key.length === 1 ? key.toUpperCase() : key;
  parts.push(normalizedKey);
  return parts.join("+");
}

export function matchesShortcut(
  e: KeyboardEvent,
  id: ShortcutActionId,
  custom: CustomShortcutsMap = readCustomShortcuts(),
  macOverride?: boolean,
): boolean {
  const target = getEffectiveShortcut(id, custom);
  if (!target) return false;
  const actual = eventToShortcutCombo(e, macOverride);
  return actual !== null && actual.toLowerCase() === target.toLowerCase();
}

export function matchesAnyAppShortcut(
  e: KeyboardEvent,
  custom: CustomShortcutsMap = readCustomShortcuts(),
  macOverride?: boolean,
): boolean {
  const actual = eventToShortcutCombo(e, macOverride);
  if (!actual) return false;
  const lower = actual.toLowerCase();
  return SHORTCUT_DEFINITIONS.some((def) => getEffectiveShortcut(def.id, custom).toLowerCase() === lower);
}
