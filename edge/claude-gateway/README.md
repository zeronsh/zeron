# Staging Claude gateway

Each deployment serves one private pool. Set the Worker secret `PROXY_TOKEN` to a gateway credential and `UPSTREAM_KEYS` to a JSON array of distinct Anthropic inference keys in priority order. On home-laptop, run `python3 ~/claude-endpoint-workers/edge/claude-gateway/provision.py` to enter the five keys with hidden input. The staging configuration uses a $200 starting-credit estimate per key. Keys in the same billing organization can share credits.

Enter the gateway origin as the Claude provider’s base URL and its gateway credential as the API key. It forwards Messages, token counting, and model discovery to Anthropic. A confirmed low-credit error before a response starts triggers failover. Unused keys have priority over previously exhausted keys, which become eligible for a credit recheck after an hour.

## Compatible usage endpoint

Zeron appends `/usage` to the configured base URL, preserves any path prefix, and sends the gateway credential in `x-api-key`. Devices accept HTTPS and local HTTP. Cloud uses public HTTPS. The endpoint should return HTTP 200 and a JSON object under 64 KiB.

```json
{
  "schema": "zeron.claude-usage.v1",
  "active_key": "Key 2",
  "period": "2026-12",
  "updated_at": "2026-12-06T05:00:00Z",
  "keys": [{
    "label": "Key 2",
    "exhausted": false,
    "starting_credit_usd": 200,
    "estimated_remaining_usd": 150,
    "estimated_spend_usd": 50,
    "last_request_at": "2026-12-06T04:59:00Z",
    "month": {
      "requests": 3,
      "input_tokens": 4000000,
      "output_tokens": 4200000,
      "cache_read_input_tokens": 0,
      "cache_creation_input_tokens": 0,
      "estimated_spend_usd": 50,
      "unpriced_requests": 0
    }
  }]
}
```

The example illustrates one active key. Return a public display label for each key. Use an empty list for an unconfigured pool and a null active key when all keys are exhausted. The provider row reads the active label, monthly request count, starting credit, and estimated remaining credit. Null dollar amounts suppress the credit meter.

Request and token counters cover successful Messages calls observed by this deployment in the UTC calendar month. The remaining estimate subtracts lifetime observed token charges from starting credit. Unknown prices, incomplete replies, and unsupported billing features suppress the affected dollar estimates. The gateway stores aggregate counters and a key digest in its Durable Object. Run `node --test edge/claude-gateway/worker.test.mjs` from the repository root after installing the edge dependencies.
