/**
 * Token usage extraction and USD cost estimation for Codex / OpenAI Responses API
 * calls made by the `PrReviewer` Durable Object.
 */

export interface LlmTokenUsage {
  readonly inputTokens: number;
  readonly cachedInputTokens: number;
  readonly outputTokens: number;
  readonly reasoningTokens: number;
  readonly totalTokens: number;
}

export interface ReviewUsageSummary {
  readonly inputTokens: number;
  readonly cachedInputTokens: number;
  readonly outputTokens: number;
  readonly reasoningTokens: number;
  readonly totalTokens: number;
  readonly llmCalls: number;
  readonly estimatedCostUsd: number;
}

export interface ModelPricingRate {
  readonly inputPer1M: number;
  readonly cachedInputPer1M: number;
  readonly outputPer1M: number;
}

export const emptyReviewUsage = (): ReviewUsageSummary => ({
  inputTokens: 0,
  cachedInputTokens: 0,
  outputTokens: 0,
  reasoningTokens: 0,
  totalTokens: 0,
  llmCalls: 0,
  estimatedCostUsd: 0
});

const DEFAULT_PRICING: ModelPricingRate = {
  inputPer1M: 2.0,
  cachedInputPer1M: 0.2,
  outputPer1M: 12.0
};

/**
 * Per-1M-token USD reference pricing for Codex & OpenAI models.
 * Used both for OpenAI API billing tracking and estimated API-equivalent value
 * when running through ChatGPT OAuth subscriptions.
 */
const MODEL_PRICING_RULES: readonly { readonly match: (id: string) => boolean; readonly rate: ModelPricingRate }[] = [
  // Codex 6.x high-capability Astra tier
  {
    match: (id) => id.includes("astra"),
    rate: { inputPer1M: 2.5, cachedInputPer1M: 0.25, outputPer1M: 20.0 }
  },
  // Codex 6.x everyday coding Sol tier
  {
    match: (id) => id.includes("sol"),
    rate: { inputPer1M: 1.75, cachedInputPer1M: 0.175, outputPer1M: 14.0 }
  },
  // Codex 6.1 Terra tier
  {
    match: (id) => id.includes("terra"),
    rate: { inputPer1M: 2.0, cachedInputPer1M: 0.2, outputPer1M: 12.0 }
  },
  // Codex Luna fast/affordable tier
  {
    match: (id) => id.includes("luna"),
    rate: { inputPer1M: 0.4, cachedInputPer1M: 0.04, outputPer1M: 2.0 }
  },
  // Mini / nano models
  {
    match: (id) => id.includes("nano"),
    rate: { inputPer1M: 0.1, cachedInputPer1M: 0.01, outputPer1M: 0.4 }
  },
  {
    match: (id) => id.includes("mini"),
    rate: { inputPer1M: 0.75, cachedInputPer1M: 0.075, outputPer1M: 4.5 }
  },
  // o3 / o1 reasoning models
  {
    match: (id) => id === "o3" || id.startsWith("o3-"),
    rate: { inputPer1M: 2.0, cachedInputPer1M: 0.5, outputPer1M: 8.0 }
  },
  // GPT-5.x / Codex 5.x models
  {
    match: (id) => id.startsWith("gpt-5"),
    rate: { inputPer1M: 2.5, cachedInputPer1M: 0.25, outputPer1M: 15.0 }
  },
  // GPT-4.1 / GPT-4o legacy models
  {
    match: (id) => id.startsWith("gpt-4"),
    rate: { inputPer1M: 2.0, cachedInputPer1M: 0.5, outputPer1M: 8.0 }
  }
];

export const getModelPricing = (model: string): ModelPricingRate => {
  const normalized = model.trim().toLowerCase();
  for (const rule of MODEL_PRICING_RULES) {
    if (rule.match(normalized)) return rule.rate;
  }
  return DEFAULT_PRICING;
};

export const estimateLlmCostUsd = (
  model: string,
  usage: Pick<LlmTokenUsage, "inputTokens" | "cachedInputTokens" | "outputTokens">
): number => {
  const rate = getModelPricing(model);
  const inputTokens = Math.max(0, Number.isFinite(usage.inputTokens) ? usage.inputTokens : 0);
  const cachedInputTokens = Math.min(
    inputTokens,
    Math.max(0, Number.isFinite(usage.cachedInputTokens) ? usage.cachedInputTokens : 0)
  );
  const uncachedInputTokens = Math.max(0, inputTokens - cachedInputTokens);
  const outputTokens = Math.max(0, Number.isFinite(usage.outputTokens) ? usage.outputTokens : 0);

  const raw =
    (uncachedInputTokens * rate.inputPer1M +
      cachedInputTokens * rate.cachedInputPer1M +
      outputTokens * rate.outputPer1M) /
    1_000_000;

  return Math.round(raw * 1_000_000) / 1_000_000;
};

const nonNegInt = (v: unknown): number => {
  if (typeof v !== "number" || !Number.isFinite(v) || v < 0) return 0;
  return Math.floor(v);
};

/**
 * Parse token usage from an OpenAI / Codex Responses API object (or Chat Completions fallback).
 * Responses API shape:
 *   usage: {
 *     input_tokens: number,
 *     input_tokens_details?: { cached_tokens?: number },
 *     output_tokens: number,
 *     output_tokens_details?: { reasoning_tokens?: number },
 *     total_tokens?: number
 *   }
 */
export const extractResponseUsage = (body: Record<string, unknown>): LlmTokenUsage | undefined => {
  const raw = body.usage;
  if (typeof raw !== "object" || raw === null) return undefined;
  const u = raw as Record<string, unknown>;

  const hasAny =
    typeof u.input_tokens === "number" ||
    typeof u.output_tokens === "number" ||
    typeof u.total_tokens === "number" ||
    typeof u.prompt_tokens === "number" ||
    typeof u.completion_tokens === "number";
  if (!hasAny) return undefined;

  const inputTokens = nonNegInt(u.input_tokens ?? u.prompt_tokens);
  const outputTokens = nonNegInt(u.output_tokens ?? u.completion_tokens);

  const inputDetails =
    typeof u.input_tokens_details === "object" && u.input_tokens_details !== null
      ? (u.input_tokens_details as Record<string, unknown>)
      : typeof u.prompt_tokens_details === "object" && u.prompt_tokens_details !== null
        ? (u.prompt_tokens_details as Record<string, unknown>)
        : undefined;
  const outputDetails =
    typeof u.output_tokens_details === "object" && u.output_tokens_details !== null
      ? (u.output_tokens_details as Record<string, unknown>)
      : typeof u.completion_tokens_details === "object" && u.completion_tokens_details !== null
        ? (u.completion_tokens_details as Record<string, unknown>)
        : undefined;

  const cachedInputTokens = Math.min(inputTokens, nonNegInt(inputDetails?.cached_tokens));
  const reasoningTokens = Math.min(outputTokens, nonNegInt(outputDetails?.reasoning_tokens));
  const reportedTotal = nonNegInt(u.total_tokens);
  const totalTokens = reportedTotal > 0 ? reportedTotal : inputTokens + outputTokens;

  return {
    inputTokens,
    cachedInputTokens,
    outputTokens,
    reasoningTokens,
    totalTokens
  };
};

export const accumulateReviewUsage = (
  current: ReviewUsageSummary,
  model: string,
  delta?: LlmTokenUsage
): ReviewUsageSummary => {
  const inputTokens = current.inputTokens + (delta?.inputTokens ?? 0);
  const cachedInputTokens = current.cachedInputTokens + (delta?.cachedInputTokens ?? 0);
  const outputTokens = current.outputTokens + (delta?.outputTokens ?? 0);
  const reasoningTokens = current.reasoningTokens + (delta?.reasoningTokens ?? 0);
  const totalTokens = current.totalTokens + (delta?.totalTokens ?? 0);
  const llmCalls = current.llmCalls + 1;
  const estimatedCostUsd = estimateLlmCostUsd(model, {
    inputTokens,
    cachedInputTokens,
    outputTokens
  });

  return {
    inputTokens,
    cachedInputTokens,
    outputTokens,
    reasoningTokens,
    totalTokens,
    llmCalls,
    estimatedCostUsd
  };
};

export const formatCompactTokens = (tokens: number): string => {
  if (!Number.isFinite(tokens) || tokens <= 0) return "0";
  if (tokens >= 1_000_000) return `${(tokens / 1_000_000).toFixed(2)}M`;
  if (tokens >= 10_000) return `${(tokens / 1_000).toFixed(1)}k`;
  if (tokens >= 1_000) return `${(tokens / 1_000).toFixed(2)}k`;
  return String(Math.round(tokens));
};

export const formatUsdCost = (usd: number): string => {
  if (!Number.isFinite(usd) || usd <= 0) return "$0.00";
  if (usd < 0.005) return "<$0.01";
  if (usd < 1) return `$${usd.toFixed(2)}`;
  if (usd < 100) return `$${usd.toFixed(2)}`;
  return `$${usd.toFixed(0)}`;
};
