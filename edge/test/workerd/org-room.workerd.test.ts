import { env, runInDurableObject, SELF } from "cloudflare:test";
import { describe, expect, it } from "vitest";
import { purgeDevices } from "../../src/account-purge";
import { b64urlEncode } from "../../src/cloud/crypto";
import { callerDevice, deviceLinkMessage } from "../../src/device-link";
import { decodeDeviceFrame, encodeDeviceFrame, type DeviceFrameHeader } from "../../src/device-room";
import type { Env } from "../../src/env";
import { DEFAULT_ORG_POLICIES, type OrgPolicies } from "../../src/org-room";
import { PLUGIN_KEY_PROOF_PREFIX } from "../../src/plugin-keys";
import { MAX_LIVE_STEP_UPS, STEP_UP_TTL_MS, newStepUpToken, stepUpHash } from "../../src/step-up";
import { signWorkOsPayload } from "../../src/user-directory";

const SECRET = "workos_whsec_test";
const directory = () => env.USER_DIRECTORY!.get(env.USER_DIRECTORY!.idFromName("users1"));
const newId = (prefix: string) => `${prefix}_${crypto.randomUUID().replaceAll("-", "").slice(0, 14)}`;

const webhook = async (event: string, data: Record<string, unknown>) => {
  const payload = JSON.stringify({ id: `event_${crypto.randomUUID()}`, event, data, created_at: new Date().toISOString() });
  const t = Date.now();
  const v1 = await signWorkOsPayload(SECRET, t, payload);
  const res = await SELF.fetch("https://edge.test/workos/webhook", {
    method: "POST",
    headers: { "content-type": "application/json", "workos-signature": `t=${t}, v1=${v1}` },
    body: payload
  });
  expect(res.status).toBe(200);
};

const seedOrgMembers = async (orgId: string, adminId: string, memberId: string) => {
  const stamp = "2026-10-01T10:00:00.000Z";
  await webhook("organization.created", {
    object: "organization",
    id: orgId,
    name: `Org ${orgId}`,
    external_id: null,
    domains: [],
    created_at: stamp,
    updated_at: stamp
  });
  for (const [userId, role] of [
    [adminId, "admin"],
    [memberId, "member"]
  ] as const) {
    await webhook("user.created", {
      object: "user",
      id: userId,
      email: `${userId}@example.net`,
      first_name: role,
      last_name: "User",
      profile_picture_url: null,
      created_at: stamp,
      updated_at: stamp
    });
    await webhook("organization_membership.created", {
      object: "organization_membership",
      id: `om_${userId}_${orgId}`,
      user_id: userId,
      organization_id: orgId,
      status: "active",
      role: { slug: role },
      created_at: stamp,
      updated_at: stamp
    });
  }
};

const api = (method: string, path: string, bearer?: string, body?: unknown, extraHeaders: Record<string, string> = {}) =>
  SELF.fetch(`https://edge.test${path}`, {
    method,
    headers: {
      ...(bearer ? { authorization: `Bearer ${bearer}` } : {}),
      ...(body !== undefined ? { "content-type": "application/json" } : {}),
      ...extraHeaders
    },
    ...(body !== undefined ? { body: JSON.stringify(body) } : {})
  });

const connectOrgWs = async (bearer: string, orgId: string, device = "mac-1") => {
  const res = await SELF.fetch(`https://edge.test/org/${orgId}/ws?device=${encodeURIComponent(device)}`, {
    headers: { authorization: `Bearer ${bearer}`, upgrade: "websocket" }
  });
  if (res.status !== 101) return { status: res.status, res };
  const ws = res.webSocket!;
  ws.accept();
  const messages: Record<string, unknown>[] = [];
  let closed: { code: number; reason: string } | undefined;
  ws.addEventListener("message", (event) => {
    if (typeof event.data === "string") {
      try {
        messages.push(JSON.parse(event.data) as Record<string, unknown>);
      } catch {
      }
    }
  });
  ws.addEventListener("close", (event) => {
    closed = { code: event.code, reason: event.reason };
  });
  await expect.poll(() => messages.some((m) => m.type === "hello")).toBe(true);
  return { status: 101, ws, messages, getClosed: () => closed };
};

describe("OrgRoom DO and /org/:orgId routes", () => {
  it("enforces auth, cross-org isolation, and admin-only strict policy patches with live WS broadcast", async () => {
    const orgId = newId("org");
    const adminId = newId("user");
    const memberId = newId("user");
    const outsiderId = newId("user");
    await seedOrgMembers(orgId, adminId, memberId);

    expect((await api("GET", `/org/${orgId}/policies`)).status).toBe(401);
    expect((await api("GET", `/org/${orgId}/policies`, `runner:${adminId}@${orgId}:cloud-1`)).status).toBe(403);
    expect((await api("PATCH", `/org/${orgId}/policies`, `runner:${adminId}@${orgId}:cloud-1`, { allowWholeOrgShare: false })).status).toBe(403);
    expect((await api("GET", `/org/${orgId}/policies`, `${outsiderId}@${orgId}`)).status).toBe(403);
    expect((await api("PATCH", `/org/${orgId}/policies`, `${memberId}@${orgId}`, { allowWholeOrgShare: false })).status).toBe(403);
    expect((await api("GET", `/org/${orgId}/ws`, `${adminId}@other_org`, undefined, { upgrade: "websocket" })).status).toBe(403);
    expect((await api("GET", `/org/${orgId}/ws`, `${adminId}@${orgId}`)).status).toBe(426);

    const initial = await api("GET", `/org/${orgId}/policies`, `${memberId}@${orgId}`);
    expect(initial.status).toBe(200);
    expect(await initial.json()).toEqual({ policies: DEFAULT_ORG_POLICIES });

    // Also allow active org member to fetch policies even if bearer orgId differs.
    const crossTokenRead = await api("GET", `/org/${orgId}/policies`, `${memberId}@another_org`);
    expect(crossTokenRead.status).toBe(200);

    const conn = await connectOrgWs(`${memberId}@${orgId}`, orgId, "laptop-1");
    expect(conn.status).toBe(101);
    expect(conn.messages![0]).toEqual({
      type: "hello",
      orgId,
      policies: DEFAULT_ORG_POLICIES,
      revocationEpoch: 0,
      shares: []
    });

    // Strict patch validation rejects bad types, unknown keys, negative caps, and empty objects.
    for (const badPatch of [
      {},
      { extraField: true },
      { allowWholeOrgShare: "false" },
      { allowLocalHostDrivers: 1 },
      { orgCloudMemberMonthlyCreditCap: -10 },
      { orgCloudMemberMonthlyCreditCap: "500" }
    ]) {
      const bad = await api("PATCH", `/org/${orgId}/policies`, `${adminId}@${orgId}`, badPatch);
      expect(bad.status, JSON.stringify(badPatch)).toBe(400);
    }

    const updated = await api("PATCH", `/org/${orgId}/policies`, `${adminId}@${orgId}`, {
      allowWholeOrgShare: false,
      allowLocalVaultLeases: true,
      orgCloudEnabled: true,
      orgCloudMemberMonthlyCreditCap: 2500
    });
    expect(updated.status).toBe(200);
    const expectedPolicies: OrgPolicies = {
      allowWholeOrgShare: false,
      allowLocalHostDrivers: true,
      allowLocalVaultLeases: true,
      defaultLocalApprovalOwnerOnly: true,
      orgCloudEnabled: true,
      orgCloudMemberMonthlyCreditCap: 2500
    };
    expect(await updated.json()).toEqual({ policies: expectedPolicies });

    await expect.poll(() => conn.messages!.some((m) => m.type === "policy_update")).toBe(true);
    expect(conn.messages!.find((m) => m.type === "policy_update")).toEqual({
      type: "policy_update",
      policies: expectedPolicies
    });

    // Persisted across fresh GET and new WS hello.
    expect(await (await api("GET", `/org/${orgId}/policies`, `${memberId}@${orgId}`)).json()).toEqual({
      policies: expectedPolicies
    });
    const secondConn = await connectOrgWs(`${adminId}@${orgId}`, orgId);
    expect(secondConn.messages![0]).toMatchObject({ type: "hello", policies: expectedPolicies });

    conn.ws!.close();
    secondConn.ws!.close();
  });

  it("supports dev-mode OrgRoom connections without UserDirectory rows while still blocking revoked users and unverified policy writes", async () => {
    const orgId = newId("org_dev");
    const devUser = newId("user_dev");

    // Unverified dev user cannot mutate policies.
    expect((await api("PATCH", `/org/${orgId}/policies`, `${devUser}@${orgId}`, { allowWholeOrgShare: false })).status).toBe(403);

    const conn = await connectOrgWs(`${devUser}@${orgId}`, orgId);
    expect(conn.status).toBe(101);
    expect(conn.messages![0]).toEqual({
      type: "hello",
      orgId,
      policies: DEFAULT_ORG_POLICIES,
      revocationEpoch: 0,
      shares: []
    });

    const stub = env.ORG_ROOMS.get(env.ORG_ROOMS.idFromName(`org1/${orgId}`));
    const epoch = await stub.onMemberRevoked(devUser);
    expect(epoch).toBe(1);
    await expect.poll(() => conn.getClosed!()).toEqual({ code: 4403, reason: "membership_revoked" });

    // Revoked user is blocked on reconnect and policy reads even in dev mode.
    expect((await api("GET", `/org/${orgId}/ws`, `${devUser}@${orgId}`, undefined, { upgrade: "websocket" })).status).toBe(403);
    expect((await api("GET", `/org/${orgId}/policies`, `${devUser}@${orgId}`)).status).toBe(403);

    await stub.clearRevocation(devUser);
    const reconnected = await connectOrgWs(`${devUser}@${orgId}`, orgId);
    expect(reconnected.status).toBe(101);
    expect(reconnected.messages![0]).toMatchObject({ type: "hello", revocationEpoch: 1 });
    reconnected.ws!.close();
  });

  it("evicts connected sockets on WorkOS organization_membership.deleted webhook and restores access when re-added", async () => {
    const orgId = newId("org");
    const adminId = newId("user");
    const memberId = newId("user");
    await seedOrgMembers(orgId, adminId, memberId);

    const memberWs = await connectOrgWs(`${memberId}@${orgId}`, orgId);
    const adminWs = await connectOrgWs(`${adminId}@${orgId}`, orgId);

    const stamp = "2026-10-02T10:00:00.000Z";
    await webhook("organization_membership.deleted", {
      object: "organization_membership",
      id: `om_${memberId}_${orgId}`,
      user_id: memberId,
      organization_id: orgId,
      status: "inactive",
      role: { slug: "member" },
      created_at: "2026-10-01T10:00:00.000Z",
      updated_at: stamp
    });

    await expect.poll(() => memberWs.getClosed!()).toEqual({ code: 4403, reason: "membership_revoked" });
    expect(adminWs.getClosed!()).toBeUndefined();
    expect((await api("GET", `/org/${orgId}/ws`, `${memberId}@${orgId}`, undefined, { upgrade: "websocket" })).status).toBe(403);
    expect((await api("GET", `/org/${orgId}/policies`, `${memberId}@${orgId}`)).status).toBe(403);

    // Re-adding the user with a new membership ID clears the revocation.
    await webhook("organization_membership.created", {
      object: "organization_membership",
      id: `om_${memberId}_${orgId}_rejoin`,
      user_id: memberId,
      organization_id: orgId,
      status: "active",
      role: { slug: "member" },
      created_at: "2026-10-03T10:00:00.000Z",
      updated_at: "2026-10-03T10:00:00.000Z"
    });

    const rejoined = await connectOrgWs(`${memberId}@${orgId}`, orgId);
    expect(rejoined.status).toBe(101);
    expect(rejoined.messages![0]).toMatchObject({ type: "hello", revocationEpoch: 1 });

    // Deleting the organization via webhook purges OrgRoom and closes sockets with 4403 org_deleted.
    await webhook("organization.deleted", {
      object: "organization",
      id: orgId,
      name: `Org ${orgId}`,
      external_id: null,
      domains: [],
      created_at: "2026-10-01T10:00:00.000Z",
      updated_at: "2026-10-04T10:00:00.000Z"
    });

    await expect.poll(() => adminWs.getClosed!()).toEqual({ code: 4403, reason: "org_deleted" });
    await expect.poll(() => rejoined.getClosed!()).toEqual({ code: 4403, reason: "org_deleted" });
    expect((await api("GET", `/org/${orgId}/policies`, `${adminId}@${orgId}`)).status).toBe(410);
    expect((await api("GET", `/org/${orgId}/ws`, `${adminId}@${orgId}`, undefined, { upgrade: "websocket" })).status).toBe(410);
  });
});

describe("d3/{orgId}/{deviceId} org-scoped DeviceRoom isolation", () => {
  const dialDevice = async (
    bearer: string,
    path: string,
    headers: Record<string, string> = {}
  ) => {
    const res = await SELF.fetch(`https://edge.test${path}`, {
      headers: { authorization: `Bearer ${bearer}`, upgrade: "websocket", ...headers }
    });
    if (res.status !== 101) return { status: res.status };
    const ws = res.webSocket!;
    ws.accept();
    ws.binaryType = "arraybuffer";
    const headersSeen: DeviceFrameHeader[] = [];
    let closed: { code: number; reason: string } | undefined;
    ws.addEventListener("message", (event) => {
      if (event.data instanceof ArrayBuffer) {
        headersSeen.push(decodeDeviceFrame(new Uint8Array(event.data)).header);
      }
    });
    ws.addEventListener("close", (event) => {
      closed = { code: event.code, reason: event.reason };
    });
    return { status: 101, ws, resHeaders: res.headers, headersSeen, getClosed: () => closed };
  };

  it("isolates concurrent hosts for the same userId and deviceId across Org A, Org B, and legacy d2", async () => {
    const userId = newId("user");
    const deviceId = newId("mac");
    const orgA = newId("orgA");
    const orgB = newId("orgB");

    // Host simultaneously in Org A (/org/:orgId/device/:deviceId/ws),
    // Org B (/device/:deviceId/ws with x-zeron-device-v3: 1),
    // and legacy global d2 (/device/:deviceId/ws).
    const hostA = await dialDevice(`${userId}@${orgA}`, `/org/${orgA}/device/${deviceId}/ws?role=host`);
    const hostB = await dialDevice(`${userId}@${orgB}`, `/device/${deviceId}/ws?role=host`, {
      "x-zeron-device-v3": "1"
    });
    const hostLegacy = await dialDevice(`${userId}@${orgA}`, `/device/${deviceId}/ws?role=host`);

    expect(hostA.status).toBe(101);
    expect(hostB.status).toBe(101);
    expect(hostLegacy.status).toBe(101);

    // None of the three hosts superseded each other (4409).
    await new Promise((r) => setTimeout(r, 20));
    expect(hostA.getClosed!()).toBeUndefined();
    expect(hostB.getClosed!()).toBeUndefined();
    expect(hostLegacy.getClosed!()).toBeUndefined();

    // Sidecar & status isolation across d3(orgA), d3(orgB), and d2.
    expect(
      (await api("POST", `/org/${orgA}/device/${deviceId}/sidecar/repos`, `${userId}@${orgA}`, { org: "A" })).status
    ).toBe(200);
    expect(
      (await api("POST", `/device/${deviceId}/sidecar/repos?scope=org`, `${userId}@${orgB}`, { org: "B" })).status
    ).toBe(200);
    expect(
      (await api("POST", `/device/${deviceId}/sidecar/repos`, `${userId}@${orgA}`, { org: "legacy" })).status
    ).toBe(200);

    expect(await (await api("GET", `/device/${deviceId}/sidecar/repos`, `${userId}@${orgA}`, undefined, { "x-zeron-device-v3": "1" })).json()).toEqual({ org: "A" });
    expect(await (await api("GET", `/org/${orgB}/device/${deviceId}/sidecar/repos`, `${userId}@${orgB}`)).json()).toEqual({ org: "B" });
    expect(await (await api("GET", `/device/${deviceId}/sidecar/repos`, `${userId}@${orgB}`)).json()).toEqual({ org: "legacy" });

    // Cross-org access on /org/:orgId/device/:deviceId or v3 without orgId is forbidden.
    expect((await api("GET", `/org/${orgA}/device/${deviceId}/status`, `${userId}@${orgB}`)).status).toBe(403);
    expect((await api("GET", `/device/${deviceId}/status`, userId, undefined, { "x-zeron-device-v3": "1" })).status).toBe(403);
    expect((await api("GET", `/device/${deviceId}/status?scope=org`, userId)).status).toBe(403);

    // Client dial with plugin key proof preserves target=deviceId compatibility on d3.
    const pair = (await crypto.subtle.generateKey({ name: "Ed25519" }, true, ["sign", "verify"])) as CryptoKeyPair;
    const pubKey = b64urlEncode(new Uint8Array((await crypto.subtle.exportKey("raw", pair.publicKey)) as ArrayBuffer));
    const sign = async (msg: string) =>
      b64urlEncode(new Uint8Array(await crypto.subtle.sign({ name: "Ed25519" }, pair.privateKey, new TextEncoder().encode(msg))));

    const stepUp = newStepUpToken();
    await directory().issueStepUp(userId, (await stepUpHash(stepUp))!, STEP_UP_TTL_MS, MAX_LIVE_STEP_UPS);
    const reg = await api("POST", "/plugin-keys", userId, {
      key: pubKey,
      deviceId: "caller-laptop",
      proof: await sign(PLUGIN_KEY_PROOF_PREFIX + pubKey),
      stepUp
    });
    expect(reg.status).toBe(201);

    const ts = Date.now();
    const connId = "conn-v3";
    const proof = await sign(deviceLinkMessage(deviceId, connId, ts));
    const clientA = await dialDevice(
      `${userId}@${orgA}`,
      `/org/${orgA}/device/${deviceId}/ws?role=client&connId=${connId}&callerDevice=caller-laptop&callerKey=${pubKey}&callerTs=${ts}&callerProof=${proof}`
    );
    expect(clientA.status).toBe(101);
    expect(clientA.resHeaders!.get("x-zeron-caller-device")).toBe("caller-laptop");
    expect(await callerDevice(env as unknown as Env, { userId, orgId: orgA, kind: "user" }, new URL(`https://edge.test/org/${orgA}/device/${deviceId}/ws?callerDevice=caller-laptop&callerKey=${pubKey}&callerTs=${ts}&callerProof=${proof}`), deviceId, connId)).toBe("caller-laptop");

    clientA.ws!.send(encodeDeviceFrame({ s: "s1", k: "rpc" }, new Uint8Array([9])));
    await expect.poll(() => hostA.headersSeen!.length).toBe(1);
    expect(hostA.headersSeen![0]).toEqual({ s: "s1", k: "rpc", from: connId, fromDevice: "caller-laptop" });
    expect(hostB.headersSeen).toEqual([]);
    expect(hostLegacy.headersSeen).toEqual([]);

    clientA.ws!.close();
    hostA.ws!.close();
    hostB.ws!.close();
    hostLegacy.ws!.close();

    // purgeDevices purges both d2 and d3 across orgs.
    const purged = await purgeDevices(env as unknown as Env, userId, [deviceId], [orgA, orgB]);
    expect(purged).toEqual({ purged: 1, skipped: 0 });
    for (const roomName of [`d2/${deviceId}`, `d3/${orgA}/${deviceId}`, `d3/${orgB}/${deviceId}`]) {
      const tables = await runInDurableObject(env.DEVICE_ROOMS.get(env.DEVICE_ROOMS.idFromName(roomName)), (_i, state) =>
        state.storage.sql
          .exec<{ name: string }>("SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE '\\_%' ESCAPE '\\' AND name NOT LIKE 'sqlite_%'")
          .toArray()
          .map((r) => r.name)
      );
      expect(tables, roomName).toEqual(["purge_marker"]);
    }
  });
});
