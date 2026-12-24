// Bilingual i18n store (zh-CN / en-US): persisted in localStorage + settings `ui.locale`,
// lazy-loads only the active locale chunk (~240 kB) at startup, and injects language
// instructions into the Agent system prompt.
import { useCallback } from "react";
import { create } from "zustand";
import { ipc } from "./ipc";
import { LOADED_FLAG, LOADED_MESSAGES, registerLocaleMessages } from "./i18n/registry";
import type { Locale, TranslationParams } from "./i18n/types";

export { registerLocaleMessages };
export type { Locale, TranslationParams };

const STORAGE_KEY = "conch.locale";

const INFLIGHT_LOADS: Partial<Record<Locale, Promise<void>>> = {};

export async function ensureLocaleLoaded(locale: Locale): Promise<void> {
  if (LOADED_FLAG[locale]) return;
  let pending = INFLIGHT_LOADS[locale];
  if (!pending) {
    pending = (locale === "en" ? import("virtual:conch-i18n/en") : import("virtual:conch-i18n/zh"))
      .then((mod) => {
        registerLocaleMessages(locale, mod.default);
        useI18nStore.setState((s) => ({ revision: s.revision + 1 }));
      })
      .finally(() => {
        delete INFLIGHT_LOADS[locale];
      });
    INFLIGHT_LOADS[locale] = pending;
  }
  await pending;
}

function detectLocale(): Locale {
  try {
    const saved = localStorage.getItem(STORAGE_KEY);
    if (saved === "zh" || saved === "en") return saved;
  } catch {
    /* ignore */
  }
  return "zh";
}

export function hasChineseChars(text: string): boolean {
  return /[\u4e00-\u9fff]/.test(text);
}

interface I18nState {
  locale: Locale;
  revision: number;
  setLocale: (locale: Locale) => void;
  t: (key: string, params?: TranslationParams) => string;
}

function interpolate(template: string, params?: TranslationParams): string {
  if (!params) return template;
  return template.replace(/\{(\w+)\}/g, (_, k: string) => {
    const value = params[k];
    return value === undefined || value === null ? `{${k}}` : String(value);
  });
}

export function translate(key: string, params?: TranslationParams, locale: Locale = getLocale()): string {
  const raw = LOADED_MESSAGES[locale][key] ?? LOADED_MESSAGES.zh[key] ?? LOADED_MESSAGES.en[key] ?? key;
  return interpolate(raw, params);
}

/**
 * Convenience helper for prop-driven components or pure utilities receiving an `en: boolean` flag
 * or explicit `Locale` outside the Zustand hook.
 */
export function tr(
  localeOrEn: Locale | boolean | undefined,
  key: string,
  params?: TranslationParams,
): string {
  const locale: Locale = typeof localeOrEn === "string" ? localeOrEn : localeOrEn ? "en" : "zh";
  return translate(key, params, locale);
}

export const useI18nStore = create<I18nState>((set, get) => ({
  locale: detectLocale(),
  revision: 0,
  setLocale: (locale) => {
    try {
      localStorage.setItem(STORAGE_KEY, locale);
    } catch {
      /* ignore */
    }
    void Promise.resolve(ipc.settingsSet("ui.locale", locale)).catch(() => {});
    if (LOADED_FLAG[locale]) {
      set({ locale });
    } else {
      set({ locale });
      void ensureLocaleLoaded(locale);
    }
  },
  t: (key, params) => translate(key, params, get().locale),
}));

export function useI18n() {
  const locale = useI18nStore((s) => s.locale);
  const revision = useI18nStore((s) => s.revision);
  const setLocale = useI18nStore((s) => s.setLocale);
  const t = useCallback(
    (key: string, params?: TranslationParams) => translate(key, params, locale),
    [locale, revision],
  );
  return { locale, en: locale === "en", setLocale, t };
}

export function getLocale(): Locale {
  return useI18nStore.getState().locale;
}

export function agentLanguageInstruction(locale = getLocale()): string {
  return locale === "en"
    ? "\n\n# Reply Language\nRespond in concise, clear English for all natural-language explanations, tool titles, and final summaries. Keep commands, paths, and raw logs verbatim."
    : "";
}
