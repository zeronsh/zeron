import { env, runInDurableObject } from "cloudflare:test";
import { describe, expect, it } from "vitest";
import { handleAuthRoute } from "../../src/auth-routes";
import type { Env } from "../../src/env";
import {
  MAX_CREATED_ORGS_PER_USER,
  ORG_CLAIM_STALE_MS,
  UserDirectory
} from "../../src/user-directory";

const edgeEnv = { ...(env as unknown as Env), WORKOS_API_KEY: "sk_test" };

const directory = () => env.USER_DIRECTORY!.get(env.USER_DIRECTORY!.idFromName("users1"));

const newUserId = () => `user_${crypto.randomUUID().replaceAll("-", "").slice(0, 16)}`;

const createOrg = async (bearer: string, name = "Acme") => {
  const url = new URL("https://edge.test/auth/orgs");
  const res = (await handleAuthRoute(
    new Request(url, {
      method: "POST",
      headers: { authorization: `Bearer ${bearer}`, "content-type": "application/json" },
      body: JSON.stringify({ name })
    }),
    edgeEnv,
    url
  ))!;
  return {
    status: res.status,
    body: (await res.json()) as { organizationId?: string | null; error?: string; limit?: number }
  };
};

interface WorkOsState {
  orgs: { id: string; name: string }[];
  memberships: { user_id: string; organization_id: string; role: string }[];
}

const workos = async (): Promise<WorkOsState> => (await fetch("https://api.workos.com/__state")).json();

const adminOrgs = async (userId: string) =>
  (await workos()).memberships.filter((m) => m.user_id === userId && m.role === "admin").map((m) => m.organization_id);

const workosControl = (path: "__fail" | "__memberships", body: unknown) =>
  fetch(`https://api.workos.com/${path}`, { method: "POST", body: JSON.stringify(body) });

describe(`POST /auth/orgs: up to ${MAX_CREATED_ORGS_PER_USER} active admin orgs per user`, () => {
  it("allows creating up to 10 orgs and rejects the 11th with 409 org_limit", async () => {
    const userId = newUserId();
    const createdIds: string[] = [];
    for (let i = 1; i <= MAX_CREATED_ORGS_PER_USER; i++) {
      const res = await createOrg(userId, `Acme ${i}`);
      expect(res.status, `org ${i}`).toBe(200);
      expect(res.body.organizationId).toMatch(/^org_/);
      createdIds.push(res.body.organizationId!);
    }

    const eleventh = await createOrg(userId, "Acme 11");
    expect(eleventh).toEqual({
      status: 409,
      body: { error: "org_limit", limit: MAX_CREATED_ORGS_PER_USER }
    });
    expect(await adminOrgs(userId)).toEqual(createdIds);
  });

  it("lets concurrent double-submits from one user create only one org per batch and never exceed quota", async () => {
    const userId = newUserId();
    const firstBatch = await Promise.all(Array.from({ length: 5 }, (_, i) => createOrg(userId, `Concurrent ${i}`)));
    const created = firstBatch.filter((r) => r.status === 200);
    expect(created).toHaveLength(1);
    for (const r of firstBatch.filter((r) => r.status !== 200)) {
      expect(r).toEqual({ status: 409, body: { error: "busy" } });
    }
    expect(await adminOrgs(userId)).toEqual([created[0]!.body.organizationId]);

    // Bring user to 9 orgs, then fire a concurrent batch for the 10th slot.
    for (let i = 2; i <= MAX_CREATED_ORGS_PER_USER - 1; i++) {
      expect((await createOrg(userId, `Batch ${i}`)).status).toBe(200);
    }
    const tenthBatch = await Promise.all(Array.from({ length: 5 }, (_, i) => createOrg(userId, `Tenth ${i}`)));
    expect(tenthBatch.filter((r) => r.status === 200)).toHaveLength(1);
    for (const r of tenthBatch.filter((r) => r.status !== 200)) {
      expect(r).toEqual({ status: 409, body: { error: "busy" } });
    }
    expect(await adminOrgs(userId)).toHaveLength(MAX_CREATED_ORGS_PER_USER);

    expect(await createOrg(userId, "Eleventh")).toEqual({
      status: 409,
      body: { error: "org_limit", limit: MAX_CREATED_ORGS_PER_USER }
    });
  });

  it("gives the claim back when WorkOS fails, so the user can try again", async () => {
    const userId = newUserId();
    await workosControl("__fail", { path: "/organizations", times: 1 });
    const failed = await createOrg(userId);
    expect(failed.status).toBe(401);
    expect(await adminOrgs(userId)).toEqual([]);

    const retried = await createOrg(userId);
    expect(retried.status).toBe(200);
    expect(await adminOrgs(userId)).toEqual([retried.body.organizationId]);
  });

  it("counts legacy admin orgs from WorkOS toward the 10-org limit", async () => {
    const userId = newUserId();
    for (let i = 1; i <= MAX_CREATED_ORGS_PER_USER - 1; i++) {
      await workosControl("__memberships", { user_id: userId, organization_id: `org_legacy_${userId}_${i}`, role: "admin" });
    }
    const tenth = await createOrg(userId, "Tenth");
    expect(tenth.status).toBe(200);
    expect(await adminOrgs(userId)).toHaveLength(MAX_CREATED_ORGS_PER_USER);

    expect(await createOrg(userId, "Eleventh")).toEqual({
      status: 409,
      body: { error: "org_limit", limit: MAX_CREATED_ORGS_PER_USER }
    });
    expect(await adminOrgs(userId)).toHaveLength(MAX_CREATED_ORGS_PER_USER);
  });

  it("does not count member-only orgs against the 10-org creation limit", async () => {
    const userId = newUserId();
    for (let i = 1; i <= 12; i++) {
      await workosControl("__memberships", { user_id: userId, organization_id: `org_invited_${userId}_${i}`, role: "member" });
    }
    const created = await createOrg(userId);
    expect(created.status).toBe(200);
    expect(await adminOrgs(userId)).toEqual([created.body.organizationId]);
  });

  it("still forbids a runner token", async () => {
    const userId = newUserId();
    expect((await createOrg(`runner:${userId}@org1:cloud-1`)).status).toBe(403);
    expect(await adminOrgs(userId)).toEqual([]);
  });

  it("holds a claim in flight, and takes over one a crashed create left behind", async () => {
    const userId = newUserId();
    const claim = await directory().claimOrgCreation(userId);
    expect(claim).toEqual({ claimId: expect.any(String) });
    expect(await createOrg(userId)).toEqual({ status: 409, body: { error: "busy" } });

    await runInDurableObject(directory(), (_instance: UserDirectory, state) => {
      state.storage.sql.exec(
        "UPDATE org_creation_claims SET claimed_at = ? WHERE user_id = ?",
        Date.now() - ORG_CLAIM_STALE_MS - 1,
        userId
      );
    });
    const created = await createOrg(userId);
    expect(created.status).toBe(200);
    await directory().finishOrgCreation(userId, (claim as { claimId: string }).claimId, "org_dead");
    const orgs = await directory().listOrganizations();
    expect(orgs.find((o) => o.orgId === "org_dead")).toBeUndefined();
    expect(await adminOrgs(userId)).toEqual([created.body.organizationId]);
  });

  it("answers org_limit from WorkOS when a crashed create got as far as the 10th org", async () => {
    const userId = newUserId();
    await directory().claimOrgCreation(userId);
    for (let i = 1; i <= MAX_CREATED_ORGS_PER_USER; i++) {
      await workosControl("__memberships", { user_id: userId, organization_id: `org_halfmade_${userId}_${i}`, role: "admin" });
    }
    await runInDurableObject(directory(), (_instance: UserDirectory, state) => {
      state.storage.sql.exec("UPDATE org_creation_claims SET claimed_at = 0 WHERE user_id = ?", userId);
    });
    expect(await createOrg(userId)).toEqual({
      status: 409,
      body: { error: "org_limit", limit: MAX_CREATED_ORGS_PER_USER }
    });
    expect(await adminOrgs(userId)).toHaveLength(MAX_CREATED_ORGS_PER_USER);
  });

  it("tracks createdBy on every created org and createdOrgId on the creator without duplicating user rows", async () => {
    const userId = newUserId();
    const first = await createOrg(userId, "First");
    const second = await createOrg(userId, "Second");
    const orgId1 = first.body.organizationId!;
    const orgId2 = second.body.organizationId!;
    const stamp = "2026-10-30T10:00:00.000Z";
    await directory().upsert({
      id: userId,
      email: `${userId}@example.com`,
      first_name: "Ada",
      last_name: null,
      profile_picture_url: null,
      created_at: stamp,
      updated_at: stamp
    });
    await directory().upsertOrganization({ id: orgId1, name: "First", external_id: null, domains: [], created_at: stamp, updated_at: stamp });
    await directory().upsertOrganization({ id: orgId2, name: "Second", external_id: null, domains: [], created_at: stamp, updated_at: stamp });

    const users = (await directory().list()).filter((u) => u.userId === userId);
    expect(users).toHaveLength(1);
    expect(users[0]?.createdOrgId).toBe(orgId1);
    const orgs = await directory().listOrganizations();
    expect(orgs.find((o) => o.orgId === orgId1)?.createdBy).toBe(userId);
    expect(orgs.find((o) => o.orgId === orgId2)?.createdBy).toBe(userId);
  });

  it("frees a quota slot when a created org is deleted", async () => {
    const userId = newUserId();
    const created: string[] = [];
    for (let i = 1; i <= MAX_CREATED_ORGS_PER_USER; i++) {
      const res = await createOrg(userId, `Org ${i}`);
      expect(res.status).toBe(200);
      created.push(res.body.organizationId!);
    }
    expect((await createOrg(userId, "Too Many")).status).toBe(409);

    const stamp = new Date().toISOString();
    await fetch(`https://api.workos.com/organizations/${created[0]}`, { method: "DELETE" });
    await directory().removeOrganization(
      { id: created[0]!, name: "Org 1", external_id: null, domains: [], created_at: stamp, updated_at: stamp },
      stamp
    );

    const replacement = await createOrg(userId, "Replacement");
    expect(replacement.status).toBe(200);
    expect((await createOrg(userId, "Over Limit Again")).status).toBe(409);
  });

  it("migrates legacy single-row org_creations schema seamlessly", async () => {
    const stub = env.USER_DIRECTORY!.get(env.USER_DIRECTORY!.idFromName("legacy-org-creations"));
    await runInDurableObject(stub, (_instance: UserDirectory, state) => {
      const sql = state.storage.sql;
      sql.exec("DROP TABLE org_creations");
      sql.exec("DROP TABLE org_creation_claims");
      sql.exec(
        "CREATE TABLE org_creations (user_id TEXT PRIMARY KEY, claim_id TEXT NOT NULL, claimed_at INTEGER NOT NULL, org_id TEXT, created_at INTEGER)"
      );
      sql.exec(
        "INSERT INTO org_creations (user_id, claim_id, claimed_at, org_id, created_at) VALUES ('u_done', 'c1', 1000, 'org_old1', 2000)"
      );
      sql.exec(
        "INSERT INTO org_creations (user_id, claim_id, claimed_at, org_id, created_at) VALUES ('u_inflight', 'c2', ?, NULL, NULL)",
        Date.now()
      );

      const dir = new UserDirectory(state, env as never);
      expect(dir.claimOrgCreation("u_inflight")).toEqual({ error: "busy" });
      const next = dir.claimOrgCreation("u_done");
      expect(next).toEqual({ claimId: expect.any(String) });
      dir.finishOrgCreation("u_done", (next as { claimId: string }).claimId, "org_new2");

      const rows = sql.exec("SELECT org_id, user_id FROM org_creations ORDER BY org_id").toArray();
      expect(rows).toEqual([
        { org_id: "org_new2", user_id: "u_done" },
        { org_id: "org_old1", user_id: "u_done" }
      ]);
    });
  });
});
