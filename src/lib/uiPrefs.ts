/**
 * Global desktop UI appearance preferences: density, UI scale, and navigation rail expansion.
 * Applied directly to documentElement so every view responds immediately with zero reload.
 */
export type UiDensity = "comfortable" | "compact";
export type UiScale = 90 | 100 | 110;

export interface UiPrefs {
  density: UiDensity;
  scale: UiScale;
  railExpanded: boolean;
}

const UI_PREFS_KEY = "conch.ui.prefs.v1";
export const UI_PREFS_EVENT = "conch-ui-prefs-changed";

export const DEFAULT_UI_PREFS: UiPrefs = {
  density: "comfortable",
  scale: 100,
  railExpanded: true,
};

export function readUiPrefs(): UiPrefs {
  try {
    const raw = localStorage.getItem(UI_PREFS_KEY);
    if (!raw) return { ...DEFAULT_UI_PREFS };
    const parsed = JSON.parse(raw) as Partial<UiPrefs>;
    return {
      density: parsed.density === "compact" ? "compact" : "comfortable",
      scale: parsed.scale === 90 || parsed.scale === 110 ? parsed.scale : 100,
      railExpanded: typeof parsed.railExpanded === "boolean" ? parsed.railExpanded : true,
    };
  } catch {
    return { ...DEFAULT_UI_PREFS };
  }
}

export function applyUiPrefs(prefs: UiPrefs): void {
  if (typeof document === "undefined") return;
  const root = document.documentElement;
  root.dataset.density = prefs.density;
  if (prefs.scale === 100) {
    root.style.removeProperty("font-size");
  } else {
    root.style.fontSize = `${(16 * prefs.scale) / 100}px`;
  }
}

export function writeUiPrefs(patch: Partial<UiPrefs>): UiPrefs {
  const next: UiPrefs = { ...readUiPrefs(), ...patch };
  try {
    localStorage.setItem(UI_PREFS_KEY, JSON.stringify(next));
  } catch {
    /* ignore */
  }
  applyUiPrefs(next);
  window.dispatchEvent(new Event(UI_PREFS_EVENT));
  return next;
}
