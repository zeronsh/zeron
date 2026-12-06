import { creditError, measure, StreamUsage } from "./meter.mjs";

const MAX_MESSAGE = 32 * 1024 * 1024;
const RECHECK_CREDITS = 60 * 60 * 1000;
const json = (body, status = 200) => Response.json(body, { status, headers: { "cache-control": "no-store" } });
const error = (message, status, type = "api_error") => json({ type: "error", error: { type, message } }, status);
const digest = value => crypto.subtle.digest("SHA-256", new TextEncoder().encode(value));

async function bytes(body, limit) {
  if (!body) return new Uint8Array();
  const reader = body.getReader();
  const chunks = [];
  let size = 0;
  for (;;) {
    const { done, value } = await reader.read();
    if (done) break;
    size += value.byteLength;
    if (size > limit) {
      void reader.cancel();
      throw new RangeError("body too large");
    }
    chunks.push(value);
  }
  const joined = new Uint8Array(size);
  let offset = 0;
  for (const part of chunks) {
    joined.set(part, offset);
    offset += part.length;
  }
  return joined;
}

export default {
  async fetch(request, env) {
    const token = request.headers.get("x-api-key") || request.headers.get("authorization")?.replace(/^Bearer /i, "");
    if (!env.PROXY_TOKEN || !token || !crypto.subtle.timingSafeEqual(await digest(token), await digest(env.PROXY_TOKEN))) {
      return error("A gateway key is required", 401, "authentication_error");
    }
    return env.POOL.getByName("claude").fetch(request);
  }
};

export class ClaudePool {
  constructor(ctx, env) {
    this.ctx = ctx;
    this.sql = ctx.storage.sql;
    this.env = env;
    this.sql.exec(`CREATE TABLE IF NOT EXISTS totals (
      id TEXT, period TEXT, requests INTEGER DEFAULT 0, input INTEGER DEFAULT 0, output INTEGER DEFAULT 0,
      reads INTEGER DEFAULT 0, writes INTEGER DEFAULT 0, usd REAL DEFAULT 0, unpriced INTEGER DEFAULT 0,
      updated INTEGER DEFAULT 0, PRIMARY KEY (id,period))`);
    this.sql.exec("CREATE TABLE IF NOT EXISTS exhausted (id TEXT PRIMARY KEY, at INTEGER)");
  }

  async keys() {
    // Identify each credential by a digest so reordering or replacing a secret preserves its own ledger.
    const configured = JSON.parse(this.env.UPSTREAM_KEYS || "[]");
    if (!Array.isArray(configured) || configured.length > 64 ||
        configured.some(k => typeof k !== "string" || !k.trim()) || new Set(configured).size !== configured.length) {
      throw new Error("Invalid upstream key configuration");
    }
    return Promise.all(configured.map(async (secret, i) => {
      const id = Array.from(new Uint8Array(await digest(secret)), n => n.toString(16).padStart(2, "0")).join("");
      const blocked = this.sql.exec("SELECT at FROM exhausted WHERE id=?", id).toArray()[0]?.at;
      return { secret, id, label: `Key ${i + 1}`, blocked: blocked !== undefined, retryAt: (blocked ?? 0) + RECHECK_CREDITS };
    }));
  }

  usage(keys, period) {
    const budget = Number(this.env.STARTING_CREDIT_USD) || null;
    const entries = keys.map(key => {
      const rows = this.sql.exec("SELECT * FROM totals WHERE id=?", key.id).toArray();
      const m = rows.find(row => row.period === period);
      const spent = rows.reduce((acc, r) => acc + r.usd, 0);
      const unknown = rows.some(r => r.unpriced > 0);
      return {
        label: key.label, exhausted: key.blocked, starting_credit_usd: budget,
        estimated_remaining_usd: key.blocked ? 0 : (budget && !unknown ? Math.max(0, budget - spent) : null),
        estimated_spend_usd: unknown ? null : spent,
        month: { requests: m?.requests ?? 0, input_tokens: m?.input ?? 0, output_tokens: m?.output ?? 0,
          cache_read_input_tokens: m?.reads ?? 0, cache_creation_input_tokens: m?.writes ?? 0,
          estimated_spend_usd: m?.unpriced ? null : (m?.usd ?? 0), unpriced_requests: m?.unpriced ?? 0 },
        last_request_at: rows.length ? new Date(Math.max(...rows.map(r => r.updated))).toISOString() : null
      };
    });
    return json({ schema: "zeron.claude-usage.v1", active_key: keys.find(k => !k.blocked)?.label ?? null,
      period, updated_at: new Date().toISOString(), keys: entries });
  }

  async fetch(request) {
    const url = new URL(request.url);
    const path = url.pathname;
    const period = new Date().toISOString().slice(0, 7);
    const keys = await this.keys();
    if (request.method === "GET" && path === "/usage") return this.usage(keys, period);
    const messages = request.method === "POST" && path === "/v1/messages";
    const count = request.method === "POST" && path === "/v1/messages/count_tokens";
    const models = request.method === "GET" && /^\/v1\/models(?:\/[a-zA-Z0-9._-]+)?$/.test(path);
    if (!messages && !count && !models) return error("Unknown endpoint", 404, "not_found_error");
    if (!keys.length) return error("No upstream keys configured", 503);
    let payload;
    if (!models) {
      try { payload = await bytes(request.body, MAX_MESSAGE); }
      catch { return error("Request body exceeds the gateway limit", 413, "request_too_large"); }
    }
    const headers = new Headers();
    for (const name of ["content-type", "accept", "anthropic-version", "anthropic-beta"]) {
      if (request.headers.has(name)) headers.set(name, request.headers.get(name));
    }
    headers.set("anthropic-version", headers.get("anthropic-version") || "2023-06-01");
    const candidates = [...keys.filter(k => !k.blocked), ...keys.filter(k => k.blocked && k.retryAt <= Date.now())];
    for (const key of candidates) {
      headers.set("x-api-key", key.secret);
      const response = await fetch("https://api.anthropic.com" + path + url.search, {
        method: request.method, headers, body: payload, redirect: "manual"
      });
      if ([400, 402, 403].includes(response.status)) {
        const raw = await bytes(response.body, 1024 * 1024);
        let body;
        try { body = JSON.parse(new TextDecoder().decode(raw)); } catch {}
        if (creditError(response.status, body)) {
          this.sql.exec("INSERT OR REPLACE INTO exhausted(id,at) VALUES (?,?)", key.id, Date.now());
          continue;
        }
        return new Response(raw, response);
      }
      if (response.status >= 300 && response.status < 400) return error("Unexpected upstream redirect", 502);
      if (key.blocked && response.ok && messages) this.sql.exec("DELETE FROM exhausted WHERE id=?", key.id);
      if (!response.ok || !messages || !response.body) return response;
      this.sql.exec(`INSERT INTO totals(id,period,requests,unpriced,updated) VALUES (?,?,1,1,?)
          ON CONFLICT(id,period) DO UPDATE SET requests=requests+1, unpriced=unpriced+1, updated=excluded.updated`,
        key.id, period, Date.now());
      const finish = (model, usage, complete) => {
        const m = measure(model, usage, complete);
        this.sql.exec(`UPDATE totals SET input=input+?,output=output+?,reads=reads+?,writes=writes+?,
          usd=usd+?,unpriced=unpriced-?,updated=? WHERE id=? AND period=?`,
          m.input, m.output, m.read, m.write, m.usd ?? 0, m.usd === null ? 0 : 1, Date.now(), key.id, period);
      };
      if (response.headers.get("content-type")?.includes("text/event-stream")) {
        const stream = new StreamUsage();
        return new Response(response.body.pipeThrough(new TransformStream({
          transform(chunk, controller) { stream.push(chunk); controller.enqueue(chunk); },
          flush() { finish(stream.model, stream.usage, stream.complete && !stream.invalid); }
        })), response);
      }
      const copy = response.clone();
      // Keep forwarding the original even if the accounting copy is oversized or incomplete.
      this.ctx.waitUntil((async () => {
        const raw = await bytes(copy.body, MAX_MESSAGE);
        const msg = JSON.parse(new TextDecoder().decode(raw));
        finish(msg.model, msg.usage ?? {}, msg.type === "message");
      })().catch(() => {}));
      return response;
    }
    return error("All upstream keys reported insufficient credits", 402, "billing_error");
  }
}
