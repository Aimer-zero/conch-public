import type { Locale } from "./types";

export const LOADED_MESSAGES: Record<Locale, Record<string, string>> = {
  zh: {},
  en: {},
};

export const LOADED_FLAG: Record<Locale, boolean> = {
  zh: false,
  en: false,
};

export function registerLocaleMessages(locale: Locale, dict: Record<string, string>): void {
  LOADED_MESSAGES[locale] = dict;
  LOADED_FLAG[locale] = true;
}
