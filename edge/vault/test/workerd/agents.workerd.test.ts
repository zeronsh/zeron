import { env, exports } from "cloudflare:workers";
import { runInDurableObject } from "cloudflare:test";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { GrantManyRequest, VaultProviderId } from "../../src/api";
import { accountStub } from "../../src/names";
import {
  ANTIGRAVITY_PROD_USAGE_URL,
  ANTIGRAVITY_TIER_URL,
  ANTIGRAVITY_USAGE_URL,
  ANTIGRAVITY_USER_AGENT
} from "../../src/providers/usage";
import { json, mockUpstream, nextTs, runnerCaller, setup, signedGrant, value, vault } from "./helpers";
import { fakeJwt, type TestDevice } from "../support";

afterEach(() => vi.restoreAllMocks());

const HOUR = 60 * 60_000;
const TOKEN_URL = "https://auth.x.ai/oauth2/token";

const batch = async (
  device: TestDevice,
  userId: string,
  providers: readonly VaultProviderId[],
  signed: readonly string[] = providers,
  ts = nextTs()
): Promise<GrantManyRequest> => ({
  providers,
  deviceId: device.deviceId,
  ts,
  sig: await device.sign(`zeron-vault-grant\n${userId}\n${device.deviceId}\n${signed.join(",")}\n${ts}`)
});

const grokMaterial = (accessToken: string, refreshToken: string, expiresAt: number) => ({
  grokAuth: {
    key: accessToken,
    refresh_token: refreshToken,
    expires_at: new Date(expiresAt).toISOString(),
    oidc_issuer: "https://auth.x.ai",
    oidc_client_id: "client-1",
    user_id: "user-1",
    email: "ada@x.ai"
  },
  scope: "https://auth.x.ai::client-1"
});

type Ctx = Awaited<ReturnType<typeof setup>>;
const put = async (ctx: Ctx, provider: VaultProviderId, material: Record<string, unknown>) =>
  value(await vault().putCredential(ctx.caller, provider, { material: material as never, authorizedDevices: [ctx.device.deviceId] }));

describe("grantMany", () => {
  it("grants every connected provider in one signed call and lists the rest as missing", async () => {
    const ctx = await setup();
    await put(ctx, "openrouter-key", { key: "sk-or-v1-batch-0001" });
    await put(ctx, "copilot", { copilotToken: "gho_abcdefghijklmnopqrstuvwxyz0123", login: "octocat" });
    await put(ctx, "grok", grokMaterial("xai-access-1", "xai-refresh-1", Date.now() + 2 * HOUR));

    const reply = value(
      await vault().grantMany(ctx.caller, await batch(ctx.device, ctx.userId, ["copilot", "deepseek-key", "grok", "openrouter-key"]))
    );
    expect(reply.grants.map((g) => [g.provider, g.accessToken])).toEqual([
      ["copilot", "gho_abcdefghijklmnopqrstuvwxyz0123"],
      ["grok", "xai-access-1"],
      ["openrouter-key", "sk-or-v1-batch-0001"]
    ]);
    expect(reply.grants.find((g) => g.provider === "grok")?.settings).toMatchObject({
      scope: "https://auth.x.ai::client-1",
      user_id: "user-1"
    });
    expect(reply.missing).toEqual([{ provider: "deepseek-key", error: "not_found", message: "no deepseek-key credential" }]);
  });

  it("works through the VaultApi entrypoint (real RPC)", async () => {
    const ctx = await setup();
    await put(ctx, "xai-key", { key: "xai-key-rpc-0001" });
    const reply = await exports.VaultApi.grantMany(ctx.caller, await batch(ctx.device, ctx.userId, ["xai-key"]));
    expect(reply.ok && reply.value.grants[0]?.accessToken).toBe("xai-key-rpc-0001");
  });

  it("refuses a list that isn't sorted and distinct, or names github", async () => {
    const ctx = await setup();
    for (const providers of [["xai-key", "copilot"], ["copilot", "copilot"], ["copilot", "github"], []] as VaultProviderId[][]) {
      const result = await vault().grantMany(ctx.caller, await batch(ctx.device, ctx.userId, providers));
      expect(result.ok ? "ok" : result.error, providers.join(",")).toBe("bad_request");
    }
  });

  it("the signature covers the whole list, and one ts is spent once", async () => {
    const ctx = await setup();
    await put(ctx, "xai-key", { key: "xai-key-sig-0001" });
    const forged = await batch(ctx.device, ctx.userId, ["copilot", "xai-key"], ["xai-key"]);
    const refused = await vault().grantMany(ctx.caller, forged);
    expect(refused.ok ? "ok" : refused.error).toBe("bad_signature");

    const ts = nextTs();
    expect((await vault().grantMany(ctx.caller, await batch(ctx.device, ctx.userId, ["xai-key"], ["xai-key"], ts))).ok).toBe(true);
    const replay = await vault().grantMany(ctx.caller, await batch(ctx.device, ctx.userId, ["xai-key"], ["xai-key"], ts));
    expect(replay.ok ? "ok" : replay.error).toBe("stale");
    const single = await vault().grant(ctx.caller, await signedGrant(ctx.device, ctx.userId, "xai-key", ts));
    expect(single.ok ? "ok" : single.error).toBe("stale");
  });

  it("a runner draws only its own device's grants; an unauthorized device is refused per provider", async () => {
    const ctx = await setup();
    await put(ctx, "gemini-key", { key: "gemini-key-0000001" });
    const other = runnerCaller(ctx.userId, "some-other-device");
    const forbidden = await vault().grantMany(other, await batch(ctx.device, ctx.userId, ["gemini-key"]));
    expect(forbidden.ok ? "ok" : forbidden.error).toBe("forbidden");

    value(await vault().authorize(ctx.caller, "gemini-key", ["somewhere-else"]));
    const reply = value(await vault().grantMany(ctx.caller, await batch(ctx.device, ctx.userId, ["gemini-key"])));
    expect(reply.missing.map((m) => m.error)).toEqual(["not_authorized"]);
  });
});

describe("grok in the vault", () => {
  it("refreshes at xAI once due, persisting the rotated refresh token first", async () => {
    const ctx = await setup();
    await put(ctx, "grok", grokMaterial("xai-access-1", "xai-refresh-1", Date.now() + 10 * 60_000));
    let refreshes = 0;
    const upstream = mockUpstream({
      [TOKEN_URL]: ({ body }) => {
        refreshes++;
        const form = new URLSearchParams(body);
        expect(form.get("client_id")).toBe("client-1");
        return form.get("refresh_token") === `xai-refresh-${refreshes}`
          ? json({ access_token: `xai-access-${refreshes + 1}`, refresh_token: `xai-refresh-${refreshes + 1}`, expires_in: 3600 })
          : json({ error: "invalid_grant" }, 400);
      }
    });
    const grant = value(await vault().grant(ctx.caller, await signedGrant(ctx.device, ctx.userId, "grok")));
    expect(grant.accessToken).toBe("xai-access-2");
    expect(grant.expiresAt).toBeGreaterThan(Date.now() + 50 * 60_000);
    value(await vault().grant(ctx.caller, await signedGrant(ctx.device, ctx.userId, "grok")));
    expect(upstream.count(TOKEN_URL)).toBe(1);
  });

  it("a refused refresh token marks the account for reconnecting", async () => {
    const ctx = await setup();
    await put(ctx, "grok", grokMaterial("xai-access-1", "xai-refresh-dead", Date.now() - 60_000));
    mockUpstream({ [TOKEN_URL]: () => json({ error: "invalid_grant" }, 400) });
    const refused = await vault().grant(ctx.caller, await signedGrant(ctx.device, ctx.userId, "grok"));
    expect(refused.ok ? "ok" : refused.error).toBe("needs_reconnect");
    const accounts = value(await vault().accounts(ctx.caller, "grok"));
    expect(accounts[0]).toMatchObject({ status: "needsReconnect", kind: "oauth", account: "ada@x.ai" });
  });

  it("the same Grok user signed in again replaces its account", async () => {
    const ctx = await setup();
    await put(ctx, "grok", grokMaterial("xai-access-1", "xai-refresh-1", Date.now() + 2 * HOUR));
    await put(ctx, "grok", grokMaterial("xai-access-9", "xai-refresh-9", Date.now() + 2 * HOUR));
    expect(value(await vault().accounts(ctx.caller, "grok"))).toHaveLength(1);
  });
});

describe("other sign-ins", () => {
  it("a Cursor sign-in key turns needs-reconnect at its expiry", async () => {
    const ctx = await setup();
    const expiresAt = Date.now() + 30 * 60_000;
    await put(ctx, "cursor-key", { key: "crsr_abcdefgh12345678", expiresAt });
    const grant = value(await vault().grant(ctx.caller, await signedGrant(ctx.device, ctx.userId, "cursor-key")));
    expect(grant.expiresAt).toBe(expiresAt);
    vi.spyOn(Date, "now").mockReturnValue(expiresAt + 1);
    const status = value(await vault().status(ctx.caller));
    expect(status.connections.find((c) => c.provider === "cursor-key")?.status).toBe("needsReconnect");
  });

  it("Devin keeps its servers beside the key and lists as a sign-in", async () => {
    const ctx = await setup();
    await put(ctx, "devin", {
      devinCredentials: { windsurf_api_key: "devin-key-0123456789", api_server_url: "https://server.codeium.com" }
    });
    const grant = value(await vault().grant(ctx.caller, await signedGrant(ctx.device, ctx.userId, "devin")));
    expect(grant).toMatchObject({ accessToken: "devin-key-0123456789", settings: { api_server_url: "https://server.codeium.com" } });
    expect(value(await vault().accounts(ctx.caller, "devin"))[0]?.kind).toBe("oauth");
    expect(value(await vault().accounts(ctx.caller, "xai-key"))).toEqual([]);
  });

  it("vendor keys list as API keys", async () => {
    const ctx = await setup();
    await put(ctx, "ai-gateway-key", { key: "vck_gateway_000001" });
    expect(value(await vault().accounts(ctx.caller, "ai-gateway-key"))[0]).toMatchObject({ kind: "api-key", account: "…0001" });
  });

  it("names a key when it's added, renames it, and clears the name", async () => {
    const ctx = await setup();
    value(
      await vault().putCredential(ctx.caller, "openrouter-key", {
        material: { key: "sk-or-v1-named-0001" } as never,
        authorizedDevices: [ctx.device.deviceId],
        profile: { displayName: "Work" }
      })
    );
    const [added] = value(await vault().accounts(ctx.caller, "openrouter-key"));
    expect(added).toMatchObject({ kind: "api-key", account: "…0001", displayName: "Work" });
    const renamed = value(await vault().renameAccount(ctx.caller, "openrouter-key", added!.slot, "  Personal  "));
    expect(renamed[0]).toMatchObject({ slot: added!.slot, account: "…0001", displayName: "Personal" });
    const cleared = value(await vault().renameAccount(ctx.caller, "openrouter-key", added!.slot, null));
    expect(cleared[0]).not.toHaveProperty("displayName");
    expect(cleared[0]).toMatchObject({ account: "…0001", updatedAt: added!.updatedAt });
    const grant = value(await vault().grant(ctx.caller, await signedGrant(ctx.device, ctx.userId, "openrouter-key")));
    expect(grant.accessToken).toBe("sk-or-v1-named-0001");

    for (const name of [
      "sk-or-v1-named-0001",
      "mine: sk-or-v1-named-0001",
      "named-0001",
      "sk-or-v1-named",
      "sk-ant-api03-someOtherAccountsKey",
      "backup a1B2c3D4e5F6g7H8i9",
      "Backup named-0001",
      "work (v1-named-0001)",
      "Backup=named-0001",
      "x".repeat(49),
      "two\nlines"
    ]) {
      expect(await vault().renameAccount(ctx.caller, "openrouter-key", added!.slot, name), name).toMatchObject({
        ok: false,
        error: "bad_request"
      });
    }
    expect(value(await vault().renameAccount(ctx.caller, "openrouter-key", added!.slot, "0001"))[0]).toMatchObject({ displayName: "0001" });
    expect(
      await vault().putCredential(ctx.caller, "xai-key", {
        material: { key: "xai-short-key-01" } as never,
        authorizedDevices: [ctx.device.deviceId],
        profile: { displayName: "key xai-short-key-01" }
      })
    ).toMatchObject({ ok: false, error: "bad_request" });
    expect(value(await vault().accounts(ctx.caller, "xai-key"))).toEqual([]);

    expect(await vault().renameAccount(ctx.caller, "openrouter-key", "nope", "x")).toMatchObject({ ok: false, error: "not_found" });
    expect(await vault().renameAccount(ctx.caller, "openrouter-key", "bad id!", "x")).toMatchObject({ ok: false, error: "bad_request" });
    expect(await vault().renameAccount(ctx.caller, "openrouter-key", added!.slot, "x".repeat(201))).toMatchObject({
      ok: false,
      error: "bad_request"
    });
    await put(ctx, "devin", {
      devinCredentials: { windsurf_api_key: "devin-key-0123456789", api_server_url: "https://server.codeium.com" }
    });
    const devin = value(await vault().accounts(ctx.caller, "devin"))[0]!;
    expect(await vault().renameAccount(ctx.caller, "devin", devin.slot, "x")).toMatchObject({ ok: false, error: "bad_request" });
  });
});

describe("Hermes, Antigravity and Muse sign-ins", () => {
  it("grants every login in one batch, refreshing Antigravity's at Google first", async () => {
    const ctx = await setup();
    const exp = (ms: number) => Math.floor(ms / 1000);
    await put(ctx, "nous", {
      nousAuth: {
        access_token: fakeJwt({ exp: exp(Date.now() + 5 * HOUR), email: "ada@nous.example" }),
        refresh_token: "nous-rt",
        portal_base_url: "https://portal.nousresearch.com",
        inference_base_url: "https://inference-api.nousresearch.com/v1"
      }
    });
    await put(ctx, "xai-oauth", {
      xaiOauth: { tokens: { access_token: fakeJwt({ exp: exp(Date.now() + 6 * HOUR), sub: "u1" }), refresh_token: "xai-rt" } }
    });
    await put(ctx, "antigravity", {
      antigravityToken: {
        client_id: "1071006060591-abc.apps.googleusercontent.com",
        client_secret: "GOCSPX-test",
        refresh_token: "1//google-rt",
        scopes: ["https://www.googleapis.com/auth/cloud-platform"],
        project_id: "proj-1"
      }
    });
    await put(ctx, "muse", {
      museAuth: { providers: { meta: { access_token: "meta-at", refresh_token: "meta-rt", expires_at: exp(Date.now() + 30 * 24 * HOUR) } } }
    });
    const upstream = mockUpstream({
      "https://oauth2.googleapis.com/token": () => json({ access_token: "ya29.fresh", expires_in: 3599 })
    });
    const reply = value(
      await vault().grantMany(ctx.caller, await batch(ctx.device, ctx.userId, ["antigravity", "muse", "nous", "xai-oauth"]))
    );
    expect(reply.missing).toEqual([]);
    const by = Object.fromEntries(reply.grants.map((g) => [g.provider, g]));
    expect(by.antigravity?.accessToken).toBe("ya29.fresh");
    expect(by.nous?.settings?.portal_base_url).toBe("https://portal.nousresearch.com");
    expect(JSON.parse(by.muse!.settings!.document!).providers.meta.refresh_token).toBe("");
    expect(upstream.count("https://oauth2.googleapis.com/token")).toBe(1);
    expect(JSON.stringify(reply)).not.toMatch(/nous-rt|xai-rt|google-rt|meta-rt/);
  });

  it("reads an Antigravity login's limits for its project, with its tiers beside them", async () => {
    const ctx = await setup();
    await put(ctx, "antigravity", {
      antigravityToken: {
        client_id: "1071006060591-abc.apps.googleusercontent.com",
        client_secret: "GOCSPX-test",
        refresh_token: "1//google-rt",
        scopes: ["https://www.googleapis.com/auth/cloud-platform"],
        project_id: "proj-1"
      }
    });
    const slot = value(await vault().accounts(ctx.caller, "antigravity"))[0]!.slot;
    const groups = [{ displayName: "Claude and GPT models", buckets: [{ window: "5h", remainingFraction: 0.4 }] }];
    let tier = () => json({ cloudaicompanionProject: "proj-assist", paidTier: { id: "g1-ultra-tier", name: "Google AI Ultra" } });
    const upstream = mockUpstream({
      "https://oauth2.googleapis.com/token": () => json({ access_token: "ya29.fresh", expires_in: 3599 }),
      [ANTIGRAVITY_TIER_URL]: () => tier(),
      [ANTIGRAVITY_USAGE_URL]: () => json({ groups }),
      [ANTIGRAVITY_PROD_USAGE_URL]: () => json({ groups: [{ displayName: "Prod GCP ToS", buckets: [] }] })
    });
    const usage = value(await vault().accountUsage(ctx.caller, "antigravity", slot));
    expect(usage.body).toEqual({ groups, paidTier: { id: "g1-ultra-tier", name: "Google AI Ultra" } });
    const asked = upstream.calls.find((c) => c.url === ANTIGRAVITY_USAGE_URL)!;
    expect(new Headers(asked.init?.headers).get("authorization")).toBe("Bearer ya29.fresh");
    expect(new Headers(asked.init?.headers).get("user-agent")).toBe(ANTIGRAVITY_USER_AGENT);
    expect(JSON.parse(String(asked.init?.body))).toEqual({ project: "proj-1" });

    tier = () =>
      json({
        cloudaicompanionProject: "proj-assist",
        paidTier: { id: "g1-gcp-tier", name: "Google AI Enterprise", usesGcpTos: true }
      });
    const prodUsage = value(await vault().accountUsage(ctx.caller, "antigravity", slot));
    expect(prodUsage.body).toEqual({
      groups: [{ displayName: "Prod GCP ToS", buckets: [] }],
      paidTier: { id: "g1-gcp-tier", name: "Google AI Enterprise", usesGcpTos: true }
    });
    expect(upstream.calls.some((c) => c.url === ANTIGRAVITY_PROD_USAGE_URL)).toBe(true);

    tier = () => json({ error: { code: 403 } }, 403);
    const refused = await vault().accountUsage(ctx.caller, "antigravity", slot);
    expect(!refused.ok && refused.error).toBe("upstream");
    expect(value(await vault().accounts(ctx.caller, "antigravity"))[0]!.status).toBe("connected");
  });

  it("binds forceRefresh to the device signature and rate-limits rapid retries", async () => {
    const ctx = await setup();
    await put(ctx, "grok", grokMaterial("xai-initial", "xai-rt", Date.now() + 2 * HOUR));
    let refreshes = 0;
    mockUpstream({
      [TOKEN_URL]: () => {
        refreshes += 1;
        return json({ access_token: `xai-forced-${refreshes}`, refresh_token: "xai-rt-2", expires_in: 7200 });
      }
    });
    const normal = value(await vault().grant(ctx.caller, await signedGrant(ctx.device, ctx.userId, "grok")));
    expect(normal.accessToken).toBe("xai-initial");
    expect(refreshes).toBe(0);

    // An ordinary grant proof must be rejected when forceRefresh is true.
    const downgraded = await vault().grant(ctx.caller, {
      ...(await signedGrant(ctx.device, ctx.userId, "grok")),
      forceRefresh: true
    });
    expect(downgraded).toMatchObject({ ok: false, error: "bad_signature" });
    expect(refreshes).toBe(0);

    const signedForceGrant = async () => {
      const ts = nextTs();
      return {
        provider: "grok" as const,
        deviceId: ctx.device.deviceId,
        ts,
        sig: await ctx.device.grantSig(ctx.userId, "grok:refresh", ts),
        forceRefresh: true as const
      };
    };

    // A force-refresh proof must be rejected when forceRefresh is omitted.
    const tsMismatch = nextTs();
    const mismatched = await vault().grant(ctx.caller, {
      provider: "grok",
      deviceId: ctx.device.deviceId,
      ts: tsMismatch,
      sig: await ctx.device.grantSig(ctx.userId, "grok:refresh", tsMismatch)
    });
    expect(mismatched).toMatchObject({ ok: false, error: "bad_signature" });
    expect(refreshes).toBe(0);

    const forced = value(await vault().grant(ctx.caller, await signedForceGrant()));
    expect(forced.accessToken).toBe("xai-forced-1");
    expect(refreshes).toBe(1);

    // Immediate second forceRefresh within REFRESH_BACKOFF_MS returns cached fresh token without re-hitting upstream.
    const throttled = value(await vault().grant(ctx.caller, await signedForceGrant()));
    expect(throttled.accessToken).toBe("xai-forced-1");
    expect(refreshes).toBe(1);
  });

  it("enforces backoff on concurrent forced grants after a transient refresh failure", async () => {
    const ctx = await setup();
    await put(ctx, "grok", grokMaterial("xai-still-valid", "xai-rt", Date.now() + 2 * HOUR));
    let refreshes = 0;
    mockUpstream({
      [TOKEN_URL]: () => {
        refreshes += 1;
        return json({ error: "temporarily_unavailable" }, 503);
      }
    });
    const signedForceGrant = async () => {
      const ts = nextTs();
      return {
        provider: "grok" as const,
        deviceId: ctx.device.deviceId,
        ts,
        sig: await ctx.device.grantSig(ctx.userId, "grok:refresh", ts),
        forceRefresh: true as const
      };
    };
    const first = value(await vault().grant(ctx.caller, await signedForceGrant()));
    expect(first.accessToken).toBe("xai-still-valid");
    expect(refreshes).toBe(1);

    const second = value(await vault().grant(ctx.caller, await signedForceGrant()));
    expect(second.accessToken).toBe("xai-still-valid");
    expect(refreshes).toBe(1);
  });

  it("rejects a normal grant paused during open() if a concurrent forced refresh marks needs_reconnect", async () => {
    const ctx = await setup();
    await put(ctx, "grok", grokMaterial("xai-revoked", "xai-rt-bad", Date.now() + 2 * HOUR));
    mockUpstream({
      [TOKEN_URL]: () => json({ error: "invalid_grant" }, 400)
    });

    const result = await runInDurableObject(
      accountStub(env, ctx.userId, "grok"),
      async (instance) => {
        const acc = instance as unknown as {
          open(row: unknown): Promise<unknown>;
          grant(
            userId: string,
            provider: VaultProviderId,
            deviceId: string,
            parentId?: string,
            repo?: string,
            inheritFrom?: string,
            supportsClaudeBaseUrl?: boolean,
            forceRefresh?: boolean
          ): Promise<unknown>;
        };
        const origOpen = acc.open.bind(acc);
        let pausedFirst = false;
        let releaseNormal!: () => void;
        let markOpened!: () => void;
        const opened = new Promise<void>((resolve) => {
          markOpened = resolve;
        });
        const gate = new Promise<void>((resolve) => {
          releaseNormal = resolve;
        });
        acc.open = async (row: unknown) => {
          const secret = await origOpen(row);
          if (!pausedFirst) {
            pausedFirst = true;
            markOpened();
            await gate;
          }
          return secret;
        };

        const normalPromise = acc.grant(
          ctx.userId,
          "grok",
          ctx.device.deviceId,
          undefined,
          undefined,
          undefined,
          false,
          false
        );
        await opened;
        const forcedOutcome = await acc.grant(
          ctx.userId,
          "grok",
          ctx.device.deviceId,
          undefined,
          undefined,
          undefined,
          false,
          true
        );
        releaseNormal();
        const normalOutcome = await normalPromise;
        return { forcedOutcome, normalOutcome };
      }
    );

    expect(result.forcedOutcome).toMatchObject({ ok: false, error: "needs_reconnect" });
    expect(result.normalOutcome).toMatchObject({ ok: false, error: "needs_reconnect" });
  });

  it("rejects slot-bound forced refresh before refreshOnce when the active account changed and binds slot into signature", async () => {
    const ctx = await setup();
    const putGrok = async (email: string, userId: string, access: string, refresh: string) =>
      value(
        await vault().putCredential(ctx.caller, "grok", {
          material: {
            grokAuth: {
              key: access,
              refresh_token: refresh,
              expires_at: new Date(Date.now() + 2 * HOUR).toISOString(),
              oidc_issuer: "https://auth.x.ai",
              oidc_client_id: "client-1",
              user_id: userId,
              email
            },
            scope: "https://auth.x.ai::client-1"
          } as never,
          authorizedDevices: [ctx.device.deviceId],
          profile: { email }
        })
      );

    await putGrok("slot-a@x.ai", "user-a", "xai-a-initial", "xai-rt-a");
    const firstGrant = value(await vault().grant(ctx.caller, await signedGrant(ctx.device, ctx.userId, "grok")));
    const slotA = firstGrant.slot!;
    expect(slotA).toBeTruthy();

    // Add and activate slot B whose refresh token would fail with invalid_grant if refreshed.
    await putGrok("slot-b@x.ai", "user-b", "xai-b-valid", "xai-rt-b-bad");
    const accounts = value(await vault().accounts(ctx.caller, "grok"));
    const slotB = accounts.find((a) => a.slot !== slotA)!.slot;
    value(await vault().activateAccount(ctx.caller, "grok", slotB));
    const grantBBefore = value(await vault().grant(ctx.caller, await signedGrant(ctx.device, ctx.userId, "grok")));
    expect(grantBBefore.slot).toBe(slotB);

    let refreshCalls = 0;
    mockUpstream({
      [TOKEN_URL]: () => {
        refreshCalls += 1;
        return json({ error: "invalid_grant" }, 400);
      }
    });

    // 1. A refresh proof without slot cannot be replayed with a slot field attached.
    const tsUnsignedSlot = nextTs();
    const forgedSlot = await vault().grant(ctx.caller, {
      provider: "grok",
      deviceId: ctx.device.deviceId,
      ts: tsUnsignedSlot,
      sig: await ctx.device.grantSig(ctx.userId, "grok:refresh", tsUnsignedSlot),
      forceRefresh: true,
      slot: slotA
    });
    expect(forgedSlot).toMatchObject({ ok: false, error: "bad_signature" });
    expect(refreshCalls).toBe(0);

    // 2. A properly signed slot-bound forced refresh for slot A must be rejected with slot_mismatch
    // BEFORE calling refreshOnce, leaving active slot B untouched and still connected.
    const tsMismatch = nextTs();
    const mismatch = await vault().grant(ctx.caller, {
      provider: "grok",
      deviceId: ctx.device.deviceId,
      ts: tsMismatch,
      sig: await ctx.device.grantSig(ctx.userId, `grok:refresh:${slotA}`, tsMismatch),
      forceRefresh: true,
      slot: slotA
    });
    expect(mismatch).toMatchObject({ ok: false, error: "slot_mismatch", status: 409 });
    expect(refreshCalls).toBe(0);

    // Slot B must still be connected and grantable without having been refreshed or marked needs_reconnect.
    const grantB = value(await vault().grant(ctx.caller, await signedGrant(ctx.device, ctx.userId, "grok")));
    expect(grantB.slot).toBe(slotB);
    expect(grantB.accessToken).toBe("xai-b-valid");
    expect(grantB.generation).toBe(grantBBefore.generation);

    // 3. A properly signed slot-bound forced refresh for the active slot B succeeds when upstream succeeds.
    mockUpstream({
      [TOKEN_URL]: () => {
        refreshCalls += 1;
        return json({ access_token: "xai-b-refreshed", refresh_token: "xai-rt-b-2", expires_in: 7200 });
      }
    });
    const tsMatch = nextTs();
    const refreshedB = value(
      await vault().grant(ctx.caller, {
        provider: "grok",
        deviceId: ctx.device.deviceId,
        ts: tsMatch,
        sig: await ctx.device.grantSig(ctx.userId, `grok:refresh:${slotB}`, tsMatch),
        forceRefresh: true,
        slot: slotB
      })
    );
    expect(refreshedB.slot).toBe(slotB);
    expect(refreshedB.accessToken).toBe("xai-b-refreshed");
    expect(refreshCalls).toBe(1);
  });

  it("returns slot_mismatch instead of needs_reconnect when the active account switches during refreshOnce", async () => {
    const ctx = await setup();
    const putGrok = async (email: string, userId: string, access: string, refresh: string) =>
      value(
        await vault().putCredential(ctx.caller, "grok", {
          material: {
            grokAuth: {
              key: access,
              refresh_token: refresh,
              expires_at: new Date(Date.now() + 2 * HOUR).toISOString(),
              oidc_issuer: "https://auth.x.ai",
              oidc_client_id: "client-1",
              user_id: userId,
              email
            },
            scope: "https://auth.x.ai::client-1"
          } as never,
          authorizedDevices: [ctx.device.deviceId],
          profile: { email }
        })
      );

    await putGrok("slot-a@x.ai", "user-a", "xai-a-old", "xai-rt-a-revoked");
    const firstGrant = value(await vault().grant(ctx.caller, await signedGrant(ctx.device, ctx.userId, "grok")));
    const slotA = firstGrant.slot!;

    await putGrok("slot-b@x.ai", "user-b", "xai-b-healthy", "xai-rt-b-ok");
    const allAccounts = value(await vault().accounts(ctx.caller, "grok"));
    const slotB = allAccounts.find((a) => a.slot !== slotA)!.slot;
    // Keep slot A active when the forced refresh starts.
    value(await vault().activateAccount(ctx.caller, "grok", slotA));

    let enteredRefresh!: () => void;
    let releaseRefresh!: () => void;
    const refreshStarted = new Promise<void>((resolve) => {
      enteredRefresh = resolve;
    });
    const refreshGate = new Promise<void>((resolve) => {
      releaseRefresh = resolve;
    });
    mockUpstream({
      [TOKEN_URL]: async () => {
        enteredRefresh();
        await refreshGate;
        return json({ error: "invalid_grant" }, 400);
      }
    });

    const ts = nextTs();
    const forcedPromise = vault().grant(ctx.caller, {
      provider: "grok",
      deviceId: ctx.device.deviceId,
      ts,
      sig: await ctx.device.grantSig(ctx.userId, `grok:refresh:${slotA}`, ts),
      forceRefresh: true,
      slot: slotA
    });

    await refreshStarted;
    // Switch active account to slot B while slot A's refresh is still awaiting upstream.
    value(await vault().activateAccount(ctx.caller, "grok", slotB));
    releaseRefresh();

    // Must return slot_mismatch (409) instead of needs_reconnect so the runner does not
    // negative-cache Missing for the newly active slot B.
    const outcome = await forcedPromise;
    expect(outcome).toMatchObject({ ok: false, error: "slot_mismatch", status: 409 });

    const grantB = value(await vault().grant(ctx.caller, await signedGrant(ctx.device, ctx.userId, "grok")));
    expect(grantB.slot).toBe(slotB);
    expect(grantB.accessToken).toBe("xai-b-healthy");
  });
});
