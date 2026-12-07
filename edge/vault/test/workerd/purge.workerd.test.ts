import { env } from "cloudflare:workers";
import { runInDurableObject } from "cloudflare:test";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { Env } from "../../src/env";
import { accountStub, connectionsStub, devicesStub } from "../../src/names";
import { DAY, codexMaterial, codexTokens, connectGithub, githubConnectRoutes, json, mockUpstream, setup, value, vault } from "./helpers";

afterEach(() => vi.restoreAllMocks());

const vaultEnv = env as unknown as Env;
const REVOKE_USER_TOKEN = "https://api.github.com/applications/Iv1.testclient/token";

const dumpStorage = (stub: DurableObjectStub) =>
  runInDurableObject(stub, (_instance, state) => {
    const tables = state.storage.sql
      .exec<{ name: string }>("SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE '\\_%' ESCAPE '\\' AND name NOT LIKE 'sqlite_%'")
      .toArray();
    return {
      tables: tables.map(({ name }) => name).sort(),
      rows: JSON.stringify(tables.map(({ name }) => state.storage.sql.exec(`SELECT * FROM "${name}"`).toArray()))
    };
  });

describe("purgeUser", () => {
  it("drops every credential, connection, device and audit row, and revokes GitHub upstream", async () => {
    const { userId, caller, device } = await setup();
    const anthropicKey = "sk-ant-api03-PURGEPURGEPURGE-wxyz";
    const upstream = mockUpstream({
      ...githubConnectRoutes({ access_token: "ghu_PURGE_user_token", token_type: "bearer" }),
      [REVOKE_USER_TOKEN]: () => new Response(null, { status: 204 })
    });
    const devices = [device.deviceId];
    value(await vault().putCredential(caller, "codex", { material: codexMaterial(codexTokens(Date.now() + 5 * DAY)), authorizedDevices: devices }));
    value(await vault().putCredential(caller, "anthropic-key", { material: { key: anthropicKey }, authorizedDevices: devices }));
    await connectGithub(caller, device.deviceId);
    value(
      await vault().putConnection(caller, "mcp:linear", {
        name: "Linear",
        url: "https://mcp.linear.app/mcp",
        authKind: "headers",
        material: { kind: "headers", headers: { Authorization: "Bearer PURGE-mcp-secret" } }
      })
    );

    expect(value(await vault().purgeUser(userId))).toEqual({ pendingRevocations: 0 });
    expect(upstream.count(REVOKE_USER_TOKEN)).toBe(1);

    for (const stub of [
      accountStub(vaultEnv, userId, "codex"),
      accountStub(vaultEnv, userId, "anthropic-key"),
      accountStub(vaultEnv, userId, "github"),
      connectionsStub(vaultEnv, userId),
      devicesStub(vaultEnv, userId)
    ]) {
      const dump = await dumpStorage(stub);
      expect(dump.tables).toEqual(["purge_marker"]);
      expect(dump.rows).not.toMatch(/PURGE|ghu_|sk-ant|rt-/);
    }

    const after = await vault().status(caller);
    expect(after.ok).toBe(false);
    expect(await vault().putCredential(caller, "anthropic-key", { material: { key: anthropicKey }, authorizedDevices: devices })).toMatchObject({
      ok: false,
      error: "forbidden"
    });
    expect(value(await vault().purgeUser(userId))).toEqual({ pendingRevocations: 0 });
  });

  it("keeps retrying a GitHub revocation that failed, then wipes the leftovers", async () => {
    const { userId, caller, device } = await setup();
    let down = true;
    mockUpstream({
      ...githubConnectRoutes({ access_token: "ghu_PURGE_retry_token", token_type: "bearer" }),
      [REVOKE_USER_TOKEN]: () => (down ? json({ message: "boom" }, 502) : new Response(null, { status: 204 }))
    });
    await connectGithub(caller, device.deviceId);

    const first = value(await vault().purgeUser(userId));
    expect(first.pendingRevocations).toBe(1);
    expect((await vault().status(caller)).ok).toBe(false);

    down = false;
    const github = accountStub(vaultEnv, userId, "github");
    await runInDurableObject(github, async (instance, state) => {
      state.storage.sql.exec("UPDATE github_revocations SET next_at = 0");
      await (instance as unknown as { alarm(): Promise<void> }).alarm();
    });
    const dump = await dumpStorage(github);
    expect(dump.tables).toEqual(["purge_marker"]);
  });

  it("refuses to purge an object that belongs to someone else", async () => {
    const { userId } = await setup();
    const result = await accountStub(vaultEnv, userId, "codex").purge("user_someone_else", "codex");
    expect(result).toMatchObject({ ok: false, error: "forbidden" });
    const devices = await devicesStub(vaultEnv, userId).purge("user_someone_else");
    expect(devices).toMatchObject({ ok: false, error: "forbidden" });
  });
});
