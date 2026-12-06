// Standard token prices in USD per million tokens from platform.claude.com/docs/en/about-claude/pricing.
// Monetary values are estimates for traffic observed here. Unpriced requests invalidate the balance estimate.
function tokenPrice(model, promptSize) {
  const name = model?.replace(/-\d{8}$/, "");
  switch (name) {
    case "claude-opus-5-5": return [4, 20, .2];
    case "claude-sonnet-5-5": return [2, 10, .1];
    case "claude-haiku-5-5": return promptSize > 100000 ? [.5, 2.5, .05] : [.1, .5, .01];
    case "claude-fable-5-2":
    case "claude-mythos-5-2": return [8, 40, .2];
    case "claude-fable-5-1":
    case "claude-mythos-5-1": return [10, 50, .25];
    case "claude-sonnet-5": return [2, 10, .2];
    case "claude-opus-5":
    case "claude-opus-4-8":
    case "claude-opus-4-7":
    case "claude-opus-4-6":
    case "claude-opus-4-5": return [5, 25, .5];
    case "claude-sonnet-4-6":
    case "claude-sonnet-4-5":
    case "claude-sonnet-4": return [3, 15, .3];
    case "claude-haiku-4-5": return [1, 5, .1];
    default: return null;
  }
}

export function measure(model, usage, complete) {
  const input = usage.input_tokens ?? 0;
  const output = usage.output_tokens ?? 0;
  const read = usage.cache_read_input_tokens ?? 0;
  const write = usage.cache_creation_input_tokens ?? 0;
  const hour = usage.cache_creation?.ephemeral_1h_input_tokens ?? 0;
  const rates = tokenPrice(model, input + read + write);
  const known = complete && Number.isSafeInteger(usage.input_tokens) && Number.isSafeInteger(usage.output_tokens)
    && rates && ["standard", "auto", undefined].includes(usage.service_tier)
    && !Object.values(usage.server_tool_use ?? {}).some(Boolean)
    && (!usage.speed || usage.speed === "standard") && !usage.iterations?.length;
  const geo = usage.inference_geo === "us" ? 1.1 : 1;
  const usd = known ? geo * (rates[0] * (input + 1.25 * (write - hour) + 2 * hour) +
    rates[1] * output + rates[2] * read) / 1e6 : null;
  return { input, output, read, write, usd };
}

export class StreamUsage {
  decoder = new TextDecoder();
  tail = "";
  usage = {};
  model;
  complete = false;
  invalid = false;

  push(bytes) {
    if (this.invalid) return;
    this.tail += this.decoder.decode(bytes, { stream: true });
    const lines = this.tail.split("\n");
    this.tail = lines.pop();
    for (const line of lines) {
      if (!line.startsWith("data:")) continue;
      try {
        const event = JSON.parse(line.slice(5));
        if (event.type === "message_start") {
          this.model = event.message.model;
          this.usage = { ...event.message.usage };
        } else if (event.type === "message_delta") {
          Object.assign(this.usage, event.usage);
        } else if (event.type === "message_stop") {
          this.complete = true;
        }
      } catch {
        this.invalid = true;
      }
    }
    if (this.tail.length > 1024 * 1024) this.invalid = true;
  }
}

export function creditError(status, body) {
  if (![400, 402, 403].includes(status)) return false;
  const err = body?.error;
  return err?.type === "insufficient_credits" || err?.type === "insufficient_credit_balance" ||
    (["invalid_request_error", "billing_error"].includes(err?.type) &&
      /\b(?:credit balance is too low|insufficient (?:credit balance|credits)|out of credits)\b/i.test(err.message));
}
