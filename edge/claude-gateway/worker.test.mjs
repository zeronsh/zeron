import assert from "node:assert/strict";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { Miniflare } from "miniflare";
import { measure, creditError } from "./meter.mjs";

test("token prices and unsupported charges", () => {
  const usage = { input_tokens: 10, output_tokens: 5, cache_creation_input_tokens: 20,
    cache_creation: { ephemeral_1h_input_tokens: 4 }, cache_read_input_tokens: 9 };
  assert.equal(measure("claude-sonnet-5-5", usage, true).usd, (20 + 50 + 40 + 16 + .9) / 1e6);
  assert.equal(measure("unpriced", usage, true).usd, null);
  assert.equal(measure("claude-sonnet-5-5", usage, false).usd, null);
  assert.equal(creditError(429, { error: { type: "insufficient_credits" } }), false);
  assert.equal(creditError(400, { error: { type: "invalid_request_error", message: "Invalid max_tokens" } }), false);
});

test("authenticated gateway preserves requests across credit failover and accounts streamed usage exactly once", async t => {
  const attempts = [];
  let mode = "stream";
  const mf = new Miniflare({
    modules: true, modulesRoot: fileURLToPath(new URL(".", import.meta.url)),
    scriptPath: fileURLToPath(new URL("worker.mjs", import.meta.url)), compatibilityDate: "2026-07-01",
    durableObjects: { POOL: { className: "ClaudePool", useSQLite: true } },
    bindings: { PROXY_TOKEN: "test-client", UPSTREAM_KEYS: JSON.stringify(["test-first", "test-second"]), STARTING_CREDIT_USD: "200" },
    outboundService: async request => {
      const key = request.headers.get("x-api-key");
      attempts.push([key, await request.text(), request.url]);
      assert.equal(request.headers.get("authorization"), null);
      if (key === "test-first") return Response.json({ error: {
        type: "invalid_request_error", message: "Your credit balance is too low to access the Anthropic API"
      } }, { status: 400 });
      if (mode === "limited") return new Response("slow down", { status: 429 });
      const msg = { type: "message", model: "claude-sonnet-5-5", usage: { input_tokens: 200, output_tokens: 1 } };
      if (mode === "json") return Response.json(msg);
      const events = [{ type: "message_start", message: msg }, { type: "message_delta", usage: { output_tokens: 7 } },
        { type: "message_delta", usage: { output_tokens: 15 } }, { type: "message_stop" }];
      return new Response(events.map(e => "data: " + JSON.stringify(e) + "\n\n").join(""), { headers: { "content-type": "text/event-stream" } });
    }
  });
  t.after(() => mf.dispose());
  const headers = { "x-api-key": "test-client", authorization: "Bearer ignored" };
  const usage = async () => (await mf.dispatchFetch("https://gateway/usage", { headers })).json();
  assert.equal((await mf.dispatchFetch("https://gateway/usage")).status, 401);
  assert.equal((await usage()).active_key, "Key 1");
  const post = () => mf.dispatchFetch("https://gateway/v1/messages?beta=true", { method: "POST", headers, body: '{"stream":true}' });
  const reply = await post();
  assert.match(await reply.text(), /message_stop/);
  assert.equal(attempts.length, 2);
  assert.deepEqual(attempts[0].slice(1), attempts[1].slice(1));
  assert.equal(attempts[1][2], "https://api.anthropic.com/v1/messages?beta=true");
  const view = await usage();
  assert.equal(view.active_key, "Key 2");
  assert.equal(view.keys[0].exhausted, true);
  assert.equal(view.keys[1].month.requests, 1);
  assert.equal(view.keys[1].month.output_tokens, 15);
  assert.equal(view.keys[1].month.input_tokens, 200);
  assert.equal(view.keys[1].month.unpriced_requests, 0);
  assert.equal(view.keys[1].estimated_remaining_usd, 200 - .00055);
  assert.doesNotMatch(JSON.stringify(view), /test-first|test-second|test-client/);
  mode = "limited";
  assert.equal((await post()).status, 429);
  assert.equal((await usage()).active_key, "Key 2");
  mode = "json";
  await (await post()).json();
  for (let i = 0; i < 10 && (await usage()).keys[1].month.unpriced_requests; i++) await new Promise(r => setTimeout(r, 10));
  assert.equal((await usage()).keys[1].month.output_tokens, 16);
});
