import { env, introspectWorkflow, runInDurableObject } from "cloudflare:test";
import { describe, expect, it } from "vitest";
import { handleAuthRoute } from "../../src/auth-routes";
import type { Env } from "../../src/env";
import worker from "./fixture";

const edgeEnv = { ...(env as unknown as Env), WORKOS_API_KEY: "sk_test" };
const directory = () => env.USER_DIRECTORY!.get(env.USER_DIRECTORY!.idFromName("users1"));
const newId = (prefix: string) => `${prefix}_${crypto.randomUUID().replaceAll("-", "").slice(0, 14)}`;

const makeCtx = (): ExecutionContext => ({
  waitUntil: () => {},
  passThroughOnException: () => {},
  props: {}
});

const authCall = async (method: string, path: string, bearer?: string, body?: unknown) => {
  const url = new URL(`https://edge.test${path}`);
  const res = (await handleAuthRoute(
    new Request(url, {
      method,
      headers: {
        ...(bearer ? { authorization: `Bearer ${bearer}` } : {}),
        ...(body !== undefined ? { "content-type": "application/json" } : {})
      },
      ...(body !== undefined ? { body: JSON.stringify(body) } : {})
    }),
    edgeEnv,
    url
  ))!;
  return { status: res.status, body: (await res.json()) as Record<string, unknown> };
};

const workerCall = (method: string, path: string, bearer: string, headers: Record<string, string> = {}) =>
  worker.fetch(
    new Request(`https://edge.test${path}`, {
      method,
      headers: { authorization: `Bearer ${bearer}`, ...headers }
    }),
    edgeEnv,
    makeCtx()
  );

const workosControl = (path: "__users" | "__memberships" | "__invitations" | "__orgs" | "__fail", body: unknown) =>
  fetch(`https://api.workos.com/${path}`, { method: "POST", body: JSON.stringify(body) }).then(
    (r) => r.json() as Promise<Record<string, string>>
  );

const workosState = async () =>
  (await (await fetch("https://api.workos.com/__state")).json()) as {
    orgs: { id: string; name: string }[];
    memberships: { id: string; user_id: string; organization_id: string; role: string }[];
    invitations: { id: string; email: string; organization_id: string; state: string }[];
    deletedOrgs: string[];
  };

const seedPerson = async (opts: { emailVerified?: boolean; orgId?: string; role?: "admin" | "member"; orgName?: string } = {}) => {
  const userId = newId("user");
  const email = `${newId("p")}@example.net`;
  const user = await workosControl("__users", {
    id: userId,
    email,
    email_verified: opts.emailVerified !== false,
    first_name: "Ada",
    last_name: "Lovelace"
  });
  await directory().upsert({ ...(user as never), profile_picture_url: null, created_at: user.updated_at });
  let membershipId: string | undefined;
  if (opts.orgId) {
    const m = await workosControl("__memberships", {
      user_id: userId,
      organization_id: opts.orgId,
      role: opts.role ?? "member",
      email,
      ...(opts.orgName ? { organization_name: opts.orgName } : {})
    });
    membershipId = m.id;
  }
  return { userId, email, membershipId };
};

const signIn = async (userId: string): Promise<string> => {
  const res = await authCall("POST", "/auth/exchange", undefined, { code: `code:${userId}` });
  expect(res.status).toBe(200);
  return (res.body.stepUp as { token: string }).token;
};

const connectOrgWs = async (bearer: string, orgId: string) => {
  const res = await workerCall("GET", `/org/${orgId}/ws`, bearer, { upgrade: "websocket" });
  expect(res.status).toBe(101);
  const ws = res.webSocket!;
  ws.accept();
  const messages: Record<string, unknown>[] = [];
  let closed: { code: number; reason: string } | undefined;
  ws.addEventListener("message", (event) => {
    if (typeof event.data === "string") messages.push(JSON.parse(event.data) as Record<string, unknown>);
  });
  ws.addEventListener("close", (event) => {
    closed = { code: event.code, reason: event.reason };
  });
  await expect.poll(() => messages.some((m) => m.type === "hello")).toBe(true);
  return { ws, messages, getClosed: () => closed };
};

describe("POST /auth/orgs/:orgId/leave", () => {
  it("enforces bearer, lock, membership, sole_member, and last_admin invariants", async () => {
    const orgId = newId("org");
    const admin = await seedPerson({ orgId, role: "admin", orgName: "Solo Lab" });

    expect((await authCall("POST", `/auth/orgs/${orgId}/leave`)).status).toBe(401);
    expect((await authCall("POST", `/auth/orgs/${orgId}/leave`, `runner:${admin.userId}@${orgId}:cloud-1`)).status).toBe(403);
    expect((await authCall("POST", `/auth/orgs/${orgId}/leave`, (await seedPerson()).userId)).status).toBe(403);

    expect(await directory().lockOrg(orgId, "holder-1")).toBe(true);
    expect(await authCall("POST", `/auth/orgs/${orgId}/leave`, admin.userId)).toEqual({
      status: 409,
      body: { error: "busy" }
    });
    await directory().unlockOrg(orgId, "holder-1");

    expect(await authCall("POST", `/auth/orgs/${orgId}/leave`, admin.userId)).toEqual({
      status: 409,
      body: { error: "sole_member" }
    });

    const member = await seedPerson({ orgId, role: "member" });
    expect(await authCall("POST", `/auth/orgs/${orgId}/leave`, admin.userId)).toEqual({
      status: 409,
      body: { error: "last_admin" }
    });

    // Regular member can leave and is immediately evicted from OrgRoom.
    const memberWs = await connectOrgWs(`${member.userId}@${orgId}`, orgId);
    expect(await authCall("POST", `/auth/orgs/${orgId}/leave`, member.userId)).toEqual({
      status: 200,
      body: { ok: true }
    });
    await expect.poll(() => memberWs.getClosed()).toEqual({ code: 4403, reason: "membership_revoked" });
    expect((await workerCall("GET", `/org/${orgId}/ws`, `${member.userId}@${orgId}`, { upgrade: "websocket" })).status).toBe(403);
    expect((await workosState()).memberships.some((m) => m.id === member.membershipId)).toBe(false);

    // Non-last admin can leave when another admin exists.
    const secondAdmin = await seedPerson({ orgId, role: "admin" });
    const firstAdminWs = await connectOrgWs(`${admin.userId}@${orgId}`, orgId);
    expect(await authCall("POST", `/auth/orgs/${orgId}/leave`, admin.userId)).toEqual({
      status: 200,
      body: { ok: true }
    });
    await expect.poll(() => firstAdminWs.getClosed()).toEqual({ code: 4403, reason: "membership_revoked" });
    expect((await workosState()).memberships.filter((m) => m.organization_id === orgId).map((m) => m.user_id)).toEqual([
      secondAdmin.userId
    ]);
  });
});

describe("DELETE /auth/orgs/:orgId and removeMember eviction", () => {
  it("requires admin role, matching confirm, and fresh step-up; purges OrgRoom + triggers ORG_PURGE", async () => {
    const admin = await seedPerson();
    const created = await authCall("POST", "/auth/orgs", admin.userId, { name: "Acme Rocketry" });
    expect(created.status).toBe(200);
    const orgId = created.body.organizationId as string;

    const member = await seedPerson({ orgId, role: "member" });
    const outsider = await seedPerson();
    const adminTicket = await signIn(admin.userId);
    const memberTicket = await signIn(member.userId);

    expect((await authCall("DELETE", `/auth/orgs/${orgId}`, undefined, { confirm: "Acme Rocketry" })).status).toBe(401);
    expect((await authCall("DELETE", `/auth/orgs/${orgId}`, `runner:${admin.userId}@${orgId}:cloud-1`, { confirm: "Acme Rocketry" })).status).toBe(403);
    expect(await authCall("DELETE", `/auth/orgs/${orgId}`, member.userId, { confirm: "Acme Rocketry", stepUp: memberTicket })).toEqual({
      status: 403,
      body: { error: "forbidden" }
    });
    expect(await authCall("DELETE", `/auth/orgs/${orgId}`, outsider.userId, { confirm: "Acme Rocketry", stepUp: adminTicket })).toEqual({
      status: 403,
      body: { error: "forbidden" }
    });

    // Wrong or empty confirm returns 400 invalid.
    expect(await authCall("DELETE", `/auth/orgs/${orgId}`, admin.userId, { confirm: "Wrong Corp", stepUp: adminTicket })).toEqual({
      status: 400,
      body: { error: "invalid" }
    });
    expect(await authCall("DELETE", `/auth/orgs/${orgId}`, admin.userId, { confirm: "   ", stepUp: adminTicket })).toEqual({
      status: 400,
      body: { error: "invalid" }
    });

    // Missing, malformed, or another user's stepUp returns 403 step_up_required.
    expect(await authCall("DELETE", `/auth/orgs/${orgId}`, admin.userId, { confirm: "Acme Rocketry" })).toMatchObject({
      status: 403,
      body: { error: "step_up_required" }
    });
    expect(await authCall("DELETE", `/auth/orgs/${orgId}`, admin.userId, { confirm: "Acme Rocketry", stepUp: "bad" })).toMatchObject({
      status: 403,
      body: { error: "step_up_required" }
    });
    expect(await authCall("DELETE", `/auth/orgs/${orgId}`, admin.userId, { confirm: "Acme Rocketry", stepUp: memberTicket })).toMatchObject({
      status: 403,
      body: { error: "step_up_required" }
    });

    // Seed OrgRoom socket + org-scoped registry/chat/d3 + legacy d2 to verify OrgPurgeWorkflow scope.
    const adminWs = await connectOrgWs(`${admin.userId}@${orgId}`, orgId);
    const memberWs = await connectOrgWs(`${member.userId}@${orgId}`, orgId);

    const chatId = newId("chat");
    const deviceId = newId("mac");
    await runInDurableObject(env.REGISTRY_ROOMS.get(env.REGISTRY_ROOMS.idFromName(`reg1/${orgId}/${admin.userId}`)), (_i, state) => {
      state.storage.sql.exec(
        "INSERT INTO rows (kind, id, seq, deleted, del_hlc, fields, clocks) VALUES ('chats', ?, 1, 0, NULL, '{}', '{}'), ('devices', ?, 2, 0, NULL, '{}', '{}')",
        chatId,
        deviceId
      );
    });
    await runInDurableObject(env.CHAT_ROOMS.get(env.CHAT_ROOMS.idFromName(`chat2/${chatId}`)), (_i, state) => {
      state.storage.sql.exec("INSERT INTO meta (key, value) VALUES ('owner', ?)", admin.userId);
    });
    await runInDurableObject(env.DEVICE_ROOMS.get(env.DEVICE_ROOMS.idFromName(`d3/${orgId}/${deviceId}`)), (_i, state) => {
      state.storage.sql.exec("INSERT INTO meta (key, value) VALUES ('owner', ?)", admin.userId);
    });
    await runInDurableObject(env.DEVICE_ROOMS.get(env.DEVICE_ROOMS.idFromName(`d2/${deviceId}`)), (_i, state) => {
      state.storage.sql.exec("INSERT INTO meta (key, value) VALUES ('owner', ?)", admin.userId);
    });

    await using orgPurges = await introspectWorkflow(env.ORG_PURGE);
    const del = await authCall("DELETE", `/auth/orgs/${orgId}`, admin.userId, {
      confirm: "  acme rocketry ",
      stepUp: adminTicket
    });
    expect(del).toEqual({ status: 200, body: { ok: true } });

    // Consumed step-up ticket cannot be reused to delete another org.
    const secondOrg = await authCall("POST", "/auth/orgs", admin.userId, { name: "Second Rocketry" });
    expect(secondOrg.status).toBe(200);
    expect(
      await authCall("DELETE", `/auth/orgs/${secondOrg.body.organizationId as string}`, admin.userId, {
        confirm: "Second Rocketry",
        stepUp: adminTicket
      })
    ).toMatchObject({ status: 403, body: { error: "step_up_required" } });

    await expect.poll(() => adminWs.getClosed()).toEqual({ code: 4403, reason: "org_deleted" });
    await expect.poll(() => memberWs.getClosed()).toEqual({ code: 4403, reason: "org_deleted" });
    expect((await workosState()).deletedOrgs).toContain(orgId);
    expect((await workerCall("GET", `/org/${orgId}/policies`, `${admin.userId}@${orgId}`)).status).toBe(410);
    expect((await workerCall("GET", `/org/${orgId}/ws`, `${admin.userId}@${orgId}`, { upgrade: "websocket" })).status).toBe(410);

    const [workflow] = await orgPurges.get();
    await workflow!.waitForStatus("complete");

    const tableNames = (stub: DurableObjectStub) =>
      runInDurableObject(stub, (_i, state) =>
        state.storage.sql
          .exec<{ name: string }>("SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE '\\_%' ESCAPE '\\' AND name NOT LIKE 'sqlite_%'")
          .toArray()
          .map((r) => r.name)
      );

    expect(await tableNames(env.REGISTRY_ROOMS.get(env.REGISTRY_ROOMS.idFromName(`reg1/${orgId}/${admin.userId}`)))).toEqual(["purge_marker"]);
    expect(await tableNames(env.CHAT_ROOMS.get(env.CHAT_ROOMS.idFromName(`chat2/${chatId}`)))).toEqual(["purge_marker"]);
    expect(await tableNames(env.DEVICE_ROOMS.get(env.DEVICE_ROOMS.idFromName(`d3/${orgId}/${deviceId}`)))).toEqual(["purge_marker"]);
    // Legacy d2 room must NOT be deleted when a single org is deleted.
    expect(await tableNames(env.DEVICE_ROOMS.get(env.DEVICE_ROOMS.idFromName(`d2/${deviceId}`)))).not.toEqual(["purge_marker"]);
  });

  it("evicts removed members immediately from OrgRoom when admin calls DELETE /members/:id", async () => {
    const orgId = newId("org");
    const admin = await seedPerson({ orgId, role: "admin", orgName: "Evict Co" });
    const member = await seedPerson({ orgId, role: "member" });
    const ws = await connectOrgWs(`${member.userId}@${orgId}`, orgId);

    const removed = await authCall("DELETE", `/auth/orgs/${orgId}/members/${member.membershipId}`, admin.userId);
    expect(removed).toEqual({ status: 200, body: { ok: true } });
    await expect.poll(() => ws.getClosed()).toEqual({ code: 4403, reason: "membership_revoked" });
    expect((await workerCall("GET", `/org/${orgId}/ws`, `${member.userId}@${orgId}`, { upgrade: "websocket" })).status).toBe(403);
  });
});

describe("In-app pending invitations (/auth/invitations)", () => {
  const future = () => new Date(Date.now() + 7 * 86_400_000).toISOString();
  const past = () => new Date(Date.now() - 86_400_000).toISOString();

  it("lists pending unexpired invitations enriched with organizationName and enforces verified email", async () => {
    const orgA = newId("org");
    const orgB = newId("org");
    await workosControl("__orgs", { id: orgA, name: "Alpha Labs" });
    await workosControl("__orgs", { id: orgB, name: "Beta Studio" });
    const user = await seedPerson({ emailVerified: true });
    const unverified = await seedPerson({ emailVerified: false });

    const invPendingA = await workosControl("__invitations", {
      email: user.email,
      organization_id: orgA,
      state: "pending",
      expires_at: future(),
      role_slug: "member"
    });
    const invPendingB = await workosControl("__invitations", {
      email: user.email.toUpperCase(),
      organization_id: orgB,
      state: "pending",
      expires_at: future(),
      role_slug: "admin"
    });
    await workosControl("__invitations", { email: user.email, organization_id: orgA, state: "pending", expires_at: past() });
    await workosControl("__invitations", { email: user.email, organization_id: orgA, state: "revoked", expires_at: future() });
    await workosControl("__invitations", { email: unverified.email, organization_id: orgA, state: "pending", expires_at: future() });

    expect((await authCall("GET", "/auth/invitations")).status).toBe(401);
    expect((await authCall("GET", "/auth/invitations", `runner:${user.userId}@${orgA}:cloud-1`)).status).toBe(403);

    expect(await authCall("GET", "/auth/invitations", unverified.userId)).toEqual({
      status: 200,
      body: { invitations: [] }
    });

    const list = await authCall("GET", "/auth/invitations", user.userId);
    expect(list.status).toBe(200);
    expect(list.body.invitations).toEqual([
      expect.objectContaining({
        id: invPendingB.id,
        organizationId: orgB,
        organizationName: "Beta Studio",
        email: user.email.toUpperCase(),
        role: "admin",
        state: "pending"
      }),
      expect.objectContaining({
        id: invPendingA.id,
        organizationId: orgA,
        organizationName: "Alpha Labs",
        email: user.email,
        role: "member",
        state: "pending"
      })
    ]);
  });

  it("accepts and declines invitations with email/expiry guards, updates directory, and clears prior revocations", async () => {
    const orgId = newId("org");
    await workosControl("__orgs", { id: orgId, name: "Gamma Corp" });
    const admin = await seedPerson({ orgId, role: "admin", orgName: "Gamma Corp" });
    const invitee = await seedPerson({ emailVerified: true });
    const other = await seedPerson({ emailVerified: true });
    const unverified = await seedPerson({ emailVerified: false });

    const validInvite = await workosControl("__invitations", {
      email: invitee.email,
      organization_id: orgId,
      state: "pending",
      expires_at: future(),
      role_slug: "member"
    });
    const expiredInvite = await workosControl("__invitations", {
      email: invitee.email,
      organization_id: orgId,
      state: "pending",
      expires_at: past()
    });
    const declineInvite = await workosControl("__invitations", {
      email: invitee.email,
      organization_id: orgId,
      state: "pending",
      expires_at: future()
    });
    const unverifiedInvite = await workosControl("__invitations", {
      email: unverified.email,
      organization_id: orgId,
      state: "pending",
      expires_at: future()
    });

    expect((await authCall("POST", "/auth/invitations/invitation_missing/accept", invitee.userId)).status).toBe(404);
    expect((await authCall("POST", `/auth/invitations/${validInvite.id}/accept`, other.userId)).status).toBe(403);
    expect((await authCall("POST", `/auth/invitations/${validInvite.id}/decline`, other.userId)).status).toBe(403);
    expect((await authCall("POST", `/auth/invitations/${unverifiedInvite.id}/accept`, unverified.userId)).status).toBe(403);
    expect(await authCall("POST", `/auth/invitations/${expiredInvite.id}/accept`, invitee.userId)).toEqual({
      status: 409,
      body: { error: "expired" }
    });

    // Simulate a previously revoked user being re-invited and accepting.
    const orgRoom = env.ORG_ROOMS.get(env.ORG_ROOMS.idFromName(`org1/${orgId}`));
    await orgRoom.onMemberRevoked(invitee.userId);
    expect((await workerCall("GET", `/org/${orgId}/ws`, `${invitee.userId}@${orgId}`, { upgrade: "websocket" })).status).toBe(403);

    const accepted = await authCall("POST", `/auth/invitations/${validInvite.id}/accept`, invitee.userId);
    expect(accepted).toEqual({ status: 200, body: { ok: true, organizationId: orgId, role: "member" } });
    expect((await workosState()).memberships.some((m) => m.organization_id === orgId && m.user_id === invitee.userId)).toBe(true);
    expect((await workosState()).invitations.find((i) => i.id === validInvite.id)?.state).toBe("revoked");
    expect((await directory().orgMembershipStatus(orgId, invitee.userId))).toMatchObject({
      memberRole: "member",
      memberStatus: "active",
      memberDeleted: false
    });

    // Re-accepting is refused as not_pending, and OrgRoom revocation is cleared!
    expect(await authCall("POST", `/auth/invitations/${validInvite.id}/accept`, invitee.userId)).toEqual({
      status: 409,
      body: { error: "not_pending" }
    });
    const ws = await connectOrgWs(`${invitee.userId}@${orgId}`, orgId);
    ws.ws.close();

    // Declining revokes the invitation.
    expect(await authCall("POST", `/auth/invitations/${declineInvite.id}/decline`, invitee.userId)).toEqual({
      status: 200,
      body: { ok: true }
    });
    expect((await workosState()).invitations.find((i) => i.id === declineInvite.id)?.state).toBe("revoked");
    expect((await authCall("GET", "/auth/invitations", invitee.userId)).body.invitations).toEqual([]);
    void admin;
  });
});
