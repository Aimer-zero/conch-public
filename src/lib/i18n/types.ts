export type Locale = "zh" | "en";

export type TranslationParams = Record<string, string | number | boolean | null | undefined>;

export interface MessageCatalog {
  zh: Record<string, string>;
  en: Record<string, string>;
}
