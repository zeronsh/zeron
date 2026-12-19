import { env } from "cloudflare:workers";
import { runInDurableObject } from "cloudflare:test";
import { afterEach, describe, expect, it, vi } from "vitest";
import { fromBase64, fromBase64Url, fromUtf8, utf8 } from "../../src/encoding";
import { accountStub } from "../../src/names";
import {
  connectGithub,
  githubConnectRoutes,
  json,
  mockUpstream,
  setup,
  signedGrant,
  value,
  vault,
  type UpstreamCall
} from "./helpers";

afterEach(() => vi.restoreAllMocks());

const API = "https://api.github.com";
const INSTALLATIONS = `${API}/user/installations?per_page=100`;
const USER_TOKEN = "ghu_user_SECRET_token_0001";
const mintUrl = (id: number) => `${API}/app/installations/${id}/access_tokens`;
const HOUR = 60 * 60_000;

const installation = (id: number, login: string, extra: Record<string, unknown> = {}) => ({
  id,
  account: { login, type: "Organization" },
  suspended_at: null,
  ...extra
});

const minted = (token: string, expiresAt = Date.now() + HOUR) =>
  json({ token, expires_at: new Date(expiresAt).toISOString(), permissions: { contents: "write" } }, 201);

const bearer = (call: UpstreamCall) => new Headers(call.init?.headers).get("authorization")?.replace(/^Bearer /, "");

const verifyAppJwt = async (jwt: string): Promise<Record<string, number | string>> => {
  const [header, claims, signature] = jwt.split(".");
  const spki = fromBase64(env.TEST_GITHUB_APP_PUBLIC_KEY.replace(/-----[A-Z ]+-----/g, "").replace(/\s+/g, ""));
  const key = await crypto.subtle.importKey("spki", spki, { name: "RSASSA-PKCS1-v1_5", hash: "SHA-256" }, false, [
    "verify"
  ]);
  const valid = await crypto.subtle.verify(
    "RSASSA-PKCS1-v1_5",
    key,
    fromBase64Url(signature!),
    utf8(`${header}.${claims}`)
  );
  expect(valid).toBe(true);
  expect(JSON.parse(fromUtf8(fromBase64Url(header!)))).toEqual({ alg: "RS256", typ: "JWT" });
  return JSON.parse(fromUtf8(fromBase64Url(claims!)));
};

const tokenRows = (userId: string) =>
  runInDurableObject(accountStub(env, userId, "github"), (_instance, state) =>
    state.storage.sql
      .exec<{ key: string; login: string; installation_id: number; envelope: string; expires_at: number }>("SELECT * FROM github_tokens")
      .toArray()
  );

const connected = async (routes: Parameters<typeof mockUpstream>[0]) => {
  const ctx = await setup("cloud");
  const upstream = mockUpstream({ ...githubConnectRoutes(), ...routes });
  await connectGithub(ctx.caller, ctx.device.deviceId);
  const grant = async (repo?: string) =>
    vault().grant(ctx.caller, await signedGrant(ctx.device, ctx.userId, "github", undefined, repo));
  return { ...ctx, upstream, grant };
};

describe("github installation grants", () => {
  it("mint an App installation token for the repository's owner; the user token never leaves", async () => {
    const { upstream, grant } = await connected({
      [INSTALLATIONS]: () => json({ installations: [installation(11, "octo-org"), installation(12, "octocat")] }),
      [mintUrl(11)]: () => minted("ghs_install_eleven")
    });
    const before = Date.now();
    const result = value(await grant("Octo-Org/app"));
    expect(result).toMatchObject({ provider: "github", accessToken: "ghs_install_eleven", account: "octocat", generation: 1 });
    expect(result.expiresAt).toBeGreaterThan(before + HOUR - 60_000);
    expect(JSON.stringify(result)).not.toContain(USER_TOKEN);

    const lookup = upstream.calls.find((call) => call.url === INSTALLATIONS)!;
    expect(bearer(lookup)).toBe(USER_TOKEN);
    const mint = upstream.calls.find((call) => call.url === mintUrl(11))!;
    expect(mint.init?.method).toBe("POST");
    const claims = await verifyAppJwt(bearer(mint)!);
    expect(claims.iss).toBe("Iv1.testclient");
    expect(Number(claims.exp) - Number(claims.iat)).toBeLessThanOrEqual(600);
    expect(Number(claims.iat)).toBeLessThanOrEqual(Math.floor(Date.now() / 1000));
    expect(upstream.count(mintUrl(12))).toBe(0);
  });

  it("reuse a sealed token until 15 minutes before it expires, re-checking access every time", async () => {
    let mints = 0;
    const { userId, upstream, grant } = await connected({
      [INSTALLATIONS]: () => json({ installations: [installation(21, "octocat", { account: { login: "octocat" } })] }),
      [mintUrl(21)]: () => minted(`ghs_install_${++mints}`)
    });
    expect(value(await grant("octocat/one")).accessToken).toBe("ghs_install_1");
    expect(value(await grant("octocat/one")).accessToken).toBe("ghs_install_1");
    expect(mints).toBe(1);
    expect(upstream.count(INSTALLATIONS)).toBe(2);
    expect(value(await grant("octocat/two")).accessToken).toBe("ghs_install_2");
    expect(mints).toBe(2);
    const rows = await tokenRows(userId);
    expect(rows.map((r) => r.key).sort()).toEqual(["21:octocat/one:write", "21:octocat/two:write"]);
    expect(rows.every((r) => r.installation_id === 21 && !r.envelope.includes("ghs_install_"))).toBe(true);
    expect(rows.every((r) => r.login === "login:octocat")).toBe(true);

    await runInDurableObject(accountStub(env, userId, "github"), (_instance, state) => {
      state.storage.sql.exec("UPDATE github_tokens SET expires_at = ?", Date.now() + 10 * 60_000);
    });
    expect(value(await grant("octocat/one")).accessToken).toBe("ghs_install_3");
    expect(mints).toBe(3);
  });

  it("mint for the one repository asked for, read-only when the user can't push, nothing when they can't see it", async () => {
    let mints = 0;
    const { upstream, grant } = await connected({
      [INSTALLATIONS]: () => json({ installations: [installation(41, "octo-org")] }),
      [mintUrl(41)]: () => minted(`ghs_scoped_${++mints}`),
      [`${API}/repos/octo-org/readable`]: () => json({ permissions: { pull: true, push: false } }),
      [`${API}/repos/octo-org/hidden`]: () => json({ message: "Not Found" }, 404)
    });
    value(await grant("octo-org/writable"));
    value(await grant("octo-org/readable"));
    const bodies = upstream.calls.filter((call) => call.url === mintUrl(41)).map((call) => JSON.parse(call.body));
    expect(bodies[0]).toEqual({ repositories: ["writable"] });
    expect(bodies[1]).toEqual({ repositories: ["readable"], permissions: { contents: "read", metadata: "read", pull_requests: "read" } });
    expect(bearer(upstream.calls.find((call) => call.url === `${API}/repos/octo-org/readable`)!)).toBe(USER_TOKEN);

    const hidden = await grant("octo-org/hidden");
    expect(hidden).toMatchObject({ ok: false, error: "not_found" });
    expect(mints).toBe(2);
  });

  it("refuse an owner the App isn't installed on (or is suspended on), naming the install link", async () => {
    const { upstream, grant } = await connected({
      [INSTALLATIONS]: () =>
        json({ installations: [installation(31, "elsewhere"), installation(32, "acme", { suspended_at: "2026-09-01T00:00:00Z" })] })
    });
    for (const repo of ["octocat/app", "acme/app"]) {
      const result = await grant(repo);
      expect(result).toMatchObject({ ok: false, error: "not_found", status: 404 });
      expect(!result.ok && result.message).toContain("github_app_not_installed");
      expect(!result.ok && result.message).toContain("https://github.com/apps/zeron-test/installations/new");
    }
    expect(upstream.calls.some((call) => call.url.includes("/access_tokens"))).toBe(false);
  });

  it("need a well-formed repository, checked before the device's ts is spent", async () => {
    const { userId, caller, device } = await connected({
      [INSTALLATIONS]: () => json({ installations: [] })
    });
    const ts = Date.now();
    const at = (repo?: string) => signedGrant(device, userId, "github", ts, repo);
    expect(await vault().grant(caller, await at())).toMatchObject({ ok: false, error: "bad_request" });
    for (const repo of ["octocat", "../x", "octocat/app/extra", "-bad/app"]) {
      expect(await vault().grant(caller, await at(repo))).toMatchObject({ ok: false, error: "bad_request" });
    }
    expect(await vault().grant(caller, await at("octocat/app"))).toMatchObject({ ok: false, error: "not_found" });
  });

  it("a 401 on the installation lookup means the user must reconnect", async () => {
    const { caller, grant } = await connected({
      [INSTALLATIONS]: () => json({ message: "Bad credentials" }, 401)
    });
    expect(await grant("octocat/app")).toMatchObject({ ok: false, error: "needs_reconnect", status: 409 });
    const status = value(await vault().status(caller));
    expect(status.connections.find((c) => c.provider === "github")?.status).toBe("needsReconnect");
  });

  it("an uninstalled App is not_found; rejected App credentials are ours and leave the user connected", async () => {
    let mintStatus = 404;
    const { caller, grant } = await connected({
      [INSTALLATIONS]: () => json({ installations: [installation(41, "octocat")] }),
      [mintUrl(41)]: () => json({ message: "nope" }, mintStatus)
    });
    expect(await grant("octocat/app")).toMatchObject({ ok: false, error: "not_found" });
    mintStatus = 401;
    expect(await grant("octocat/app")).toMatchObject({ ok: false, error: "unavailable", status: 503 });
    mintStatus = 500;
    expect(await grant("octocat/app")).toMatchObject({ ok: false, error: "upstream", status: 502 });
    const status = value(await vault().status(caller));
    expect(status.connections.find((c) => c.provider === "github")?.status).toBe("connected");
  });

  it("disconnecting GitHub revokes the installation tokens and the user token", async () => {
    const { userId, caller, grant, upstream } = await connected({
      [INSTALLATIONS]: () => json({ installations: [installation(51, "octocat")] }),
      [mintUrl(51)]: () => minted("ghs_install_51"),
      [`${API}/installation/token`]: () => new Response(null, { status: 204 }),
      [`${API}/applications/Iv1.testclient/token`]: () => new Response(null, { status: 204 })
    });
    value(await grant("octocat/app"));
    expect(await tokenRows(userId)).toHaveLength(1);
    value(await vault().disconnect(caller, "github"));
    expect(await tokenRows(userId)).toHaveLength(0);
    const installationRevoke = upstream.calls.find((call) => call.url === `${API}/installation/token`)!;
    expect(installationRevoke.init?.method).toBe("DELETE");
    expect(bearer(installationRevoke)).toBe("ghs_install_51");
    const userRevoke = upstream.calls.find((call) => call.url === `${API}/applications/Iv1.testclient/token`)!;
    expect(userRevoke.init?.method).toBe("DELETE");
    expect(JSON.parse(userRevoke.body)).toEqual({ access_token: USER_TOKEN });
    expect(new Headers(userRevoke.init?.headers).get("authorization")).toBe(`Basic ${btoa("Iv1.testclient:test-client-secret")}`);
  });

  it("status carries the App's install link", async () => {
    const { caller } = await setup();
    expect(value(await vault().status(caller)).githubInstallUrl).toBe(
      "https://github.com/apps/zeron-test/installations/new"
    );
  });

  it("adminGithubAppInfo and adminGithubBotToken strictly restrict access to first-party zeronsh installations", async () => {
    const upstream = mockUpstream({
      [`${API}/app/installations?per_page=100`]: () =>
        json([
          installation(701, "external-customer"),
          installation(702, "zeronsh")
        ]),
      [mintUrl(702)]: () => minted("ghs_zeronsh_only_token"),
      [`${API}/installation/repositories?per_page=100`]: () =>
        json({
          repositories: [
            { full_name: "zeronsh/zeron", default_branch: "main", private: true, pushed_at: "2026-12-01T00:00:00Z" }
          ]
        })
    });

    const info = value(await vault().adminGithubAppInfo());
    expect(info.configured).toBe(true);
    expect(info.installations.map((i) => i.target)).toEqual(["zeronsh"]);
    expect(info.installations[0]?.repos.map((r) => r.fullName)).toEqual(["zeronsh/zeron"]);
    // Never minted an installation token for the external customer installation!
    expect(upstream.count(mintUrl(701))).toBe(0);
    expect(upstream.count(mintUrl(702))).toBe(1);

    // Rejecting external customer repo/owner in adminGithubBotToken with 403 forbidden
    const blockedRepo = await vault().adminGithubBotToken({ repo: "external-customer/secret" });
    expect(blockedRepo).toMatchObject({ ok: false, error: "forbidden", status: 403 });
    const blockedOwner = await vault().adminGithubBotToken({ owner: "external-customer" });
    expect(blockedOwner).toMatchObject({ ok: false, error: "forbidden", status: 403 });
    expect(upstream.count(mintUrl(701))).toBe(0);

    // First-party zeronsh repo succeeds
    const allowed = value(await vault().adminGithubBotToken({ repo: "zeronsh/zeron" }));
    expect(allowed.owner).toBe("zeronsh");
    expect(allowed.token).toBe("ghs_zeronsh_only_token");
  });

  it("adminGithubBotToken allows an external repo only when ownerProofToken and expectedRepoId match", async () => {
    const upstream = mockUpstream({
      [`${API}/app/installations?per_page=100`]: () =>
        json([
          installation(701, "external-customer"),
          installation(703, "alice-gh")
        ]),
      [`${API}/repos/external-customer/secret`]: () =>
        json({ id: 8001, full_name: "external-customer/secret", owner: { login: "external-customer" }, permissions: { admin: false, push: false, pull: true } }),
      [`${API}/repos/alice-gh/my-app`]: () =>
        json({ id: 9001, full_name: "alice-gh/my-app", owner: { login: "alice-gh" }, permissions: { admin: true, push: true, pull: true } }),
      [`${API}/user`]: () => json({ login: "alice-gh" }),
      [mintUrl(703)]: () => minted("ghs_alice_scoped_token")
    });

    // Unowned external repo rejected even with ownerProofToken and expectedRepoId
    const denied = await vault().adminGithubBotToken({
      repo: "external-customer/secret",
      ownerProofToken: "ghu_alice_token",
      expectedRepoId: 8001
    });
    expect(denied).toMatchObject({ ok: false, error: "forbidden", status: 403 });
    expect(upstream.count(mintUrl(701))).toBe(0);

    // Owned external repo WITHOUT expectedRepoId is rejected (immutable ID binding required)
    const missingId = await vault().adminGithubBotToken({
      repo: "alice-gh/my-app",
      ownerProofToken: "ghu_alice_token",
      permissions: "read"
    });
    expect(missingId).toMatchObject({ ok: false, error: "forbidden", status: 403 });

    // Owned external repo with MISMATCHED expectedRepoId (e.g. replaced repo under same name) is rejected
    const wrongId = await vault().adminGithubBotToken({
      repo: "alice-gh/my-app",
      ownerProofToken: "ghu_alice_token",
      expectedRepoId: 9999,
      permissions: "read"
    });
    expect(wrongId).toMatchObject({ ok: false, error: "forbidden", status: 403 });
    expect(upstream.count(mintUrl(703))).toBe(0);

    // Owned external repo with matching expectedRepoId succeeds and scopes minted token via repository_ids
    const allowed = value(
      await vault().adminGithubBotToken({
        repo: "alice-gh/my-app",
        ownerProofToken: "ghu_alice_token",
        expectedRepoId: 9001,
        permissions: "read"
      })
    );
    expect(allowed.owner).toBe("alice-gh");
    expect(allowed.token).toBe("ghs_alice_scoped_token");
    const mintCall = upstream.calls.find((c) => c.url === mintUrl(703))!;
    expect(JSON.parse(mintCall.body)).toMatchObject({ repository_ids: [9001] });
  });
});
