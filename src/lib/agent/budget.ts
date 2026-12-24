export interface AgentRoutingConfig {
  fastProvider: string;
  fallbackProvider: string;
  maxStepsPerTurn: number;
  autoCompactThresholdPct: number;
  /** Hard per-session estimated USD budget cap; 0 disables the cap. */
  maxCostUsd: number;
}

export const DEFAULT_ROUTING_CONFIG: AgentRoutingConfig = {
  fastProvider: "",
  fallbackProvider: "",
  maxStepsPerTurn: 100,
  autoCompactThresholdPct: 85,
  maxCostUsd: 0,
};

export interface ModelPricePer1M {
  input: number;
  output: number;
  /** Discounted USD per 1M cached input tokens (Prompt Caching). */
  cachedInput?: number;
}

export interface ResolvedModelPrice {
  input: number;
  output: number;
  cachedInput: number;
}

export const CUSTOM_PRICING_STORAGE_KEY = "conch.llm.pricing.overrides.v1";

export function parseRoutingConfig(raw: string | null | undefined): AgentRoutingConfig {
  if (!raw) return { ...DEFAULT_ROUTING_CONFIG };
  try {
    const parsed = JSON.parse(raw);
    const maxSteps = Number(parsed?.maxStepsPerTurn);
    const compactPct = Number(parsed?.autoCompactThresholdPct);
    const maxCost = Number(parsed?.maxCostUsd);
    return {
      fastProvider: typeof parsed?.fastProvider === "string" ? parsed.fastProvider.trim() : "",
      fallbackProvider: typeof parsed?.fallbackProvider === "string" ? parsed.fallbackProvider.trim() : "",
      maxStepsPerTurn: Number.isFinite(maxSteps) ? Math.min(200, Math.max(10, Math.round(maxSteps))) : 100,
      autoCompactThresholdPct: Number.isFinite(compactPct)
        ? Math.min(98, Math.max(50, Math.round(compactPct)))
        : 85,
      maxCostUsd:
        Number.isFinite(maxCost) && maxCost > 0 ? Math.min(100, Math.round(maxCost * 100) / 100) : 0,
    };
  } catch {
    return { ...DEFAULT_ROUTING_CONFIG };
  }
}

/**
 * Approximate USD per 1M tokens (input, output, cachedInput) for 2026 & common models
 * so operators get accurate live spend and Prompt Caching savings intuition.
 * More specific model patterns must appear before broader fallbacks.
 */
export const MODEL_PRICING_PER_1M: { match: RegExp; input: number; output: number; cachedInput: number }[] = [
  // Anthropic Claude 4 & 3.7 family (90% Prompt Cache read discount)
  { match: /claude[-_.]?opus[-_.]?4/i, input: 15.0, output: 75.0, cachedInput: 1.5 },
  { match: /claude[-_.]?sonnet[-_.]?4/i, input: 3.0, output: 15.0, cachedInput: 0.3 },
  { match: /claude[-_.]?3[-_.]?7[-_.]?sonnet/i, input: 3.0, output: 15.0, cachedInput: 0.3 },
  { match: /claude.*haiku/i, input: 0.8, output: 4.0, cachedInput: 0.08 },
  { match: /claude.*sonnet/i, input: 3.0, output: 15.0, cachedInput: 0.3 },
  { match: /claude.*opus/i, input: 15.0, output: 75.0, cachedInput: 1.5 },
  // OpenAI GPT-5 / GPT-4.1 / o3 / o4-mini family
  { match: /gpt[-_.]?5[-_.]?mini/i, input: 0.25, output: 2.0, cachedInput: 0.025 },
  { match: /gpt[-_.]?5/i, input: 1.25, output: 10.0, cachedInput: 0.125 },
  { match: /gpt[-_.]?4\.1[-_.]?nano/i, input: 0.1, output: 0.4, cachedInput: 0.025 },
  { match: /gpt[-_.]?4\.1[-_.]?mini/i, input: 0.4, output: 1.6, cachedInput: 0.1 },
  { match: /gpt[-_.]?4\.1/i, input: 2.0, output: 8.0, cachedInput: 0.5 },
  { match: /gpt[-_.]?4o[-_.]?mini/i, input: 0.15, output: 0.6, cachedInput: 0.075 },
  { match: /gpt[-_.]?4o/i, input: 2.5, output: 10.0, cachedInput: 1.25 },
  { match: /\bo4[-_.]?mini\b/i, input: 1.1, output: 4.4, cachedInput: 0.275 },
  { match: /\bo3[-_.]?mini\b/i, input: 1.1, output: 4.4, cachedInput: 0.275 },
  { match: /\bo3\b/i, input: 2.0, output: 8.0, cachedInput: 0.5 },
  // Google Gemini 2.5 family
  { match: /gemini[-_.]?2\.5[-_.]?flash/i, input: 0.15, output: 0.6, cachedInput: 0.0375 },
  { match: /gemini[-_.]?2\.5[-_.]?pro/i, input: 1.25, output: 10.0, cachedInput: 0.3125 },
  { match: /gemini.*flash/i, input: 0.15, output: 0.6, cachedInput: 0.0375 },
  { match: /gemini.*pro/i, input: 1.25, output: 5.0, cachedInput: 0.3125 },
  // DeepSeek & Qwen3 family
  { match: /deepseek[-_.]?reasoner|deepseek[-_.]?r1/i, input: 0.55, output: 2.19, cachedInput: 0.14 },
  { match: /deepseek[-_.]?chat|deepseek/i, input: 0.27, output: 1.1, cachedInput: 0.07 },
  { match: /qwen[-_.]?3/i, input: 0.35, output: 1.4, cachedInput: 0.09 },
  { match: /qwen/i, input: 0.4, output: 1.2, cachedInput: 0.1 },
];

const DEFAULT_PRICE: ResolvedModelPrice = { input: 0.5, output: 1.5, cachedInput: 0.125 };

/**
 * Conservative character-to-token ratio for mixed CJK + ASCII terminal logs.
 * Keeps pre-flight auto-compaction safely below provider hard limits without premature slicing.
 */
export const CHARS_PER_TOKEN_ESTIMATE = 2.5;

export const MODEL_CONTEXT_WINDOW_TOKENS: { match: RegExp; tokens: number }[] = [
  { match: /gemini[-_.]?(?:2\.5|2\.0|1\.5)|gemini/i, tokens: 1_000_000 },
  { match: /gpt[-_.]?4\.1/i, tokens: 1_000_000 },
  { match: /gpt[-_.]?5/i, tokens: 400_000 },
  { match: /claude/i, tokens: 200_000 },
  { match: /\bo[34](?:[-_.]?mini)?\b/i, tokens: 200_000 },
  { match: /deepseek/i, tokens: 128_000 },
  { match: /gpt[-_.]?4o/i, tokens: 128_000 },
  { match: /qwen/i, tokens: 128_000 },
];

export const DEFAULT_CONTEXT_WINDOW_TOKENS = 128_000;

/** Resolve the effective context window (in tokens) for the active model name. */
export function resolveModelContextWindowTokens(model?: string): number {
  const m = (model ?? "").trim();
  if (!m) return DEFAULT_CONTEXT_WINDOW_TOKENS;
  for (const row of MODEL_CONTEXT_WINDOW_TOKENS) {
    if (row.match.test(m)) return row.tokens;
  }
  return DEFAULT_CONTEXT_WINDOW_TOKENS;
}

/** Resolve the estimated semantic character budget matching the model's context window. */
export function resolveModelContextCharBudget(model?: string): number {
  return Math.round(resolveModelContextWindowTokens(model) * CHARS_PER_TOKEN_ESTIMATE);
}

export function formatContextWindowLabel(tokens: number): string {
  if (tokens >= 1_000_000) return `${Math.round(tokens / 100_000) / 10}M`;
  return `${Math.round(tokens / 1000)}K`;
}

function sanitizePrice(raw: unknown): ModelPricePer1M | null {
  if (!raw || typeof raw !== "object") return null;
  const rec = raw as Record<string, unknown>;
  const input = Number(rec.input);
  const output = Number(rec.output);
  if (!Number.isFinite(input) || input < 0 || !Number.isFinite(output) || output < 0) return null;
  const cachedRaw = rec.cachedInput !== undefined ? Number(rec.cachedInput) : undefined;
  return {
    input,
    output,
    ...(cachedRaw !== undefined && Number.isFinite(cachedRaw) && cachedRaw >= 0
      ? { cachedInput: cachedRaw }
      : {}),
  };
}

export function loadCustomPricingOverrides(): Record<string, ModelPricePer1M> {
  try {
    const raw = localStorage.getItem(CUSTOM_PRICING_STORAGE_KEY);
    if (!raw) return {};
    const parsed = JSON.parse(raw);
    if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) return {};
    const result: Record<string, ModelPricePer1M> = {};
    for (const [k, v] of Object.entries(parsed as Record<string, unknown>)) {
      const key = k.trim();
      const price = sanitizePrice(v);
      if (key && price) result[key] = price;
    }
    return result;
  } catch {
    return {};
  }
}

export function saveCustomPricingOverrides(overrides: Record<string, ModelPricePer1M>): void {
  try {
    const clean: Record<string, ModelPricePer1M> = {};
    for (const [k, v] of Object.entries(overrides)) {
      const key = k.trim();
      const price = sanitizePrice(v);
      if (key && price) clean[key] = price;
    }
    localStorage.setItem(CUSTOM_PRICING_STORAGE_KEY, JSON.stringify(clean));
  } catch {
    /* ignore storage quota / private mode */
  }
}

export function setCustomModelPricing(
  modelPattern: string,
  price: ModelPricePer1M,
): Record<string, ModelPricePer1M> {
  const key = modelPattern.trim();
  const current = loadCustomPricingOverrides();
  if (!key) return current;
  const clean = sanitizePrice(price);
  if (!clean) return current;
  const next = { ...current, [key]: clean };
  saveCustomPricingOverrides(next);
  return next;
}

export function removeCustomModelPricing(modelPattern: string): Record<string, ModelPricePer1M> {
  const current = loadCustomPricingOverrides();
  delete current[modelPattern.trim()];
  saveCustomPricingOverrides(current);
  return current;
}

export function resolveModelPricing(model: string): ResolvedModelPrice {
  const normalized = (model || "").trim().toLowerCase();
  if (normalized) {
    const overrides = loadCustomPricingOverrides();
    let bestMatch: { len: number; price: ModelPricePer1M } | null = null;
    for (const [pattern, price] of Object.entries(overrides)) {
      const p = pattern.toLowerCase();
      if (normalized === p) {
        return {
          input: price.input,
          output: price.output,
          cachedInput: price.cachedInput ?? Math.round(price.input * 0.25 * 10000) / 10000,
        };
      }
      if (normalized.includes(p) && (!bestMatch || p.length > bestMatch.len)) {
        bestMatch = { len: p.length, price };
      }
    }
    if (bestMatch) {
      return {
        input: bestMatch.price.input,
        output: bestMatch.price.output,
        cachedInput: bestMatch.price.cachedInput ?? Math.round(bestMatch.price.input * 0.25 * 10000) / 10000,
      };
    }
  }
  const matched = MODEL_PRICING_PER_1M.find((p) => p.match.test(model));
  return matched
    ? { input: matched.input, output: matched.output, cachedInput: matched.cachedInput }
    : DEFAULT_PRICE;
}

export function estimateSessionCostUsd(
  model: string,
  tokens: { input: number; output: number; cached?: number },
): number {
  const input = Math.max(0, tokens.input || 0);
  const output = Math.max(0, tokens.output || 0);
  const cached = Math.max(0, tokens.cached || 0);
  if (input === 0 && output === 0 && cached === 0) return 0;
  const price = resolveModelPricing(model);
  // If cached <= input (OpenAI style: prompt_tokens includes cached_tokens), subtract cached from full-rate input.
  // If cached > input (Anthropic style: input_tokens is uncached and cache_read is reported separately), bill both.
  const uncachedInput = cached <= input ? input - cached : input;
  return (
    (uncachedInput / 1_000_000) * price.input +
    (cached / 1_000_000) * price.cachedInput +
    (output / 1_000_000) * price.output
  );
}

export function estimateCacheSavingsUsd(model: string, cachedTokens: number): number {
  const cached = Math.max(0, cachedTokens || 0);
  if (cached === 0) return 0;
  const price = resolveModelPricing(model);
  const delta = Math.max(0, price.input - price.cachedInput);
  return (cached / 1_000_000) * delta;
}

export function formatCostUsd(usd: number): string {
  if (usd <= 0) return "";
  if (usd < 0.001) return "<$0.001";
  if (usd < 0.01) return `$${usd.toFixed(4)}`;
  return `$${usd.toFixed(3)}`;
}

export function isCostBudgetExceeded(
  model: string,
  tokens: { input: number; output: number; cached?: number },
  maxCostUsd?: number,
): boolean {
  if (!maxCostUsd || maxCostUsd <= 0) return false;
  return estimateSessionCostUsd(model, tokens) >= maxCostUsd;
}
