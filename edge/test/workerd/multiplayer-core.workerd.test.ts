import { SELF, env, runInDurableObject } from "cloudflare:test";
import { describe, expect, it } from "vitest";
import {
  SHA256_HEADER,
  attachmentKey,
  sharedAttachmentKey,
  sharedSidecarKey,
  sidecarKey
} from "../../src/attachment-blobs";
import { decodeFrame, encodeFrame, FRAME, type Frame } from "../../src/chat-frames";
import { encodeHlc, type Op } from "../../src/registry-core";
import type {
  OrgNotification,
  SessionComment,
  ShareRecord
} from "../../src/share-types";
import { signWorkOsPayload } from "../../src/user-directory";
import {
  REPO,
  call,
  enableCloud,
  enroll,
  enrollCodeFor,
  readySession,
  runnerKey,
  runnerToken,
  userBearer,
  type TestUser
} from "./cloud-helpers";

const SECRET = "workos_whsec_test";
const newId = (prefix: string) => `${prefix}_${crypto.randomUUID().replaceAll("-", "").slice(0, 12)}`;
const newUserId = (label: string) => newId(`user_${label}`);
const bearerOf = (userId: string, orgId: string) => `${userId}@${orgId}`;

let hlcClock = 0;
const upsert = (kind: string, id: string, set: Op["set"], device: string): Op => ({
  kind,
  id,
  op: "upsert",
  set,
  hlc: encodeHlc(Date.now(), hlcClock++, device)
});

const webhook = async (event: string, data: Record<string, unknown>) => {
  const payload = JSON.stringify({
    id: `evt_${crypto.randomUUID()}`,
    event,
    data,
    created_at: new Date().toISOString()
  });
  const t = Date.now();
  const v1 = await signWorkOsPayload(SECRET, t, payload);
  const res = await SELF.fetch("https://edge.test/workos/webhook", {
    method: "POST",
    headers: { "content-type": "application/json", "workos-signature": `t=${t}, v1=${v1}` },
    body: payload
  });
  expect(res.status).toBe(200);
  await res.body?.cancel();
};

const seedOrg = async (
  orgId: string,
  members: ReadonlyArray<{ readonly userId: string; readonly role: "admin" | "member" }>
) => {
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
  for (const { userId, role } of members) {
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

const api = (
  method: string,
  path: string,
  token?: string,
  body?: unknown,
  extraHeaders: Record<string, string> = {}
) =>
  SELF.fetch(`https://edge.test${path}`, {
    method,
    headers: {
      ...(token ? { authorization: token.startsWith("Bearer ") ? token : `Bearer ${token}` } : {}),
      ...(body !== undefined ? { "content-type": "application/json" } : {}),
      ...extraHeaders
    },
    ...(body !== undefined ? { body: JSON.stringify(body) } : {})
  });

const putBytes = (
  path: string,
  token: string,
  bytes: Uint8Array,
  extraHeaders: Record<string, string> = {}
) =>
  SELF.fetch(`https://edge.test${path}`, {
    method: "PUT",
    headers: {
      authorization: token.startsWith("Bearer ") ? token : `Bearer ${token}`,
      ...extraHeaders
    },
    body: bytes
  });

const sha256Hex = async (bytes: Uint8Array) =>
  [...new Uint8Array(await crypto.subtle.digest("SHA-256", bytes))]
    .map((b) => b.toString(16).padStart(2, "0"))
    .join("");

interface OrgWsClient {
  ws: WebSocket;
  messages: Record<string, unknown>[];
  getClosed: () => { code: number; reason: string } | undefined;
}

const connectOrgWs = async (token: string, orgId: string, device = "mac-1"): Promise<OrgWsClient> => {
  const res = await SELF.fetch(
    `https://edge.test/org/${orgId}/ws?device=${encodeURIComponent(device)}`,
    {
      headers: {
        authorization: token.startsWith("Bearer ") ? token : `Bearer ${token}`,
        upgrade: "websocket"
      }
    }
  );
  expect(res.status).toBe(101);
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
  return { ws, messages, getClosed: () => closed };
};

interface ChatWsClient {
  socket: WebSocket;
  state: Frame;
  frames: Frame[];
  getClosed: () => { code: number; reason: string } | undefined;
  sendFrame: (type: Frame["type"], header: Record<string, unknown>, payload?: Uint8Array) => void;
  nextOf: (type: Frame["type"]) => Promise<Frame>;
  waitForClosed: () => Promise<{ code: number; reason: string }>;
}

const connectChatWs = async (
  chatId: string,
  token: string,
  device: string,
  opts: { relay?: boolean; relaying?: boolean; cursor?: number; hostDevice?: string } = {}
): Promise<ChatWsClient> => {
  const hostQ = opts.hostDevice ? `&hostDevice=${encodeURIComponent(opts.hostDevice)}` : "";
  const res = await SELF.fetch(
    `https://edge.test/chat2/${encodeURIComponent(chatId)}/ws?device=${encodeURIComponent(device)}&chatId=${encodeURIComponent(chatId)}${hostQ}`,
    {
      headers: {
        authorization: token.startsWith("Bearer ") ? token : `Bearer ${token}`,
        upgrade: "websocket"
      }
    }
  );
  expect(res.status, `chat ws upgrade failed for ${chatId}`).toBe(101);
  const socket = res.webSocket!;
  socket.accept();
  socket.binaryType = "arraybuffer";
  const frames: Frame[] = [];
  const waiters: Array<() => void> = [];
  let closed: { code: number; reason: string } | undefined;
  socket.addEventListener("message", (event) => {
    if (!(event.data instanceof ArrayBuffer)) return;
    const frame = decodeFrame(new Uint8Array(event.data));
    if (frame) frames.push(frame);
    waiters.splice(0).forEach((wake) => wake());
  });
  socket.addEventListener("close", (event) => {
    closed = { code: event.code, reason: event.reason };
    waiters.splice(0).forEach((wake) => wake());
  });
  const sendFrame = (
    type: Frame["type"],
    header: Record<string, unknown>,
    payload?: Uint8Array
  ) => {
    const encoded = encodeFrame(type, header, payload);
    socket.send(
      encoded.buffer.slice(encoded.byteOffset, encoded.byteOffset + encoded.byteLength) as ArrayBuffer
    );
  };
  const nextOf = async (type: Frame["type"]): Promise<Frame> => {
    for (;;) {
      const idx = frames.findIndex((f) => f.type === type);
      if (idx >= 0) return frames.splice(idx, 1)[0]!;
      if (closed) throw new Error(`socket closed (${closed.code}: ${closed.reason}) before frame 0x${type.toString(16)}`);
      await new Promise<void>((resolve) => waiters.push(resolve));
    }
  };
  const waitForClosed = async (): Promise<{ code: number; reason: string }> => {
    await expect.poll(() => closed).toBeDefined();
    return closed!;
  };
  sendFrame(FRAME.hello, {
    cursor: opts.cursor ?? 0,
    device,
    ...(opts.relay ? { relay: 1 } : {}),
    ...(opts.relaying ? { relaying: 1 } : {})
  });
  const state = await nextOf(FRAME.state);
  return {
    socket,
    state,
    frames,
    getClosed: () => closed,
    sendFrame,
    nextOf,
    waitForClosed
  };
};

const enc = new TextEncoder();
const dec = new TextDecoder();
const rowPayload = (obj: Record<string, unknown>) => enc.encode(JSON.stringify(obj));

describe("Multiplayer Session Core (Milestone 2)", () => {
  it("manages org shares CRUD, selective WS broadcasts, policy gates, and notifications", async () => {
    const orgId = newId("org");
    const adminId = newUserId("admin");
    const ownerId = newUserId("owner");
    const driverId = newUserId("driver");
    const viewerId = newUserId("viewer");
    const uninvitedId = newUserId("uninv");
    const outsiderId = newUserId("out");

    await seedOrg(orgId, [
      { userId: adminId, role: "admin" },
      { userId: ownerId, role: "member" },
      { userId: driverId, role: "member" },
      { userId: viewerId, role: "member" },
      { userId: uninvitedId, role: "member" }
    ]);

    const ownerTok = bearerOf(ownerId, orgId);
    const adminTok = bearerOf(adminId, orgId);
    const driverTok = bearerOf(driverId, orgId);
    const viewerTok = bearerOf(viewerId, orgId);
    const uninvitedTok = bearerOf(uninvitedId, orgId);
    const outsiderTok = bearerOf(outsiderId, orgId);

    const ownerWs = await connectOrgWs(ownerTok, orgId, "mac-owner");
    const driverWs = await connectOrgWs(driverTok, orgId, "mac-driver");
    const uninvitedWs = await connectOrgWs(uninvitedTok, orgId, "mac-uninv");
    expect((ownerWs.messages[0] as { shares: ShareRecord[] }).shares).toEqual([]);

    const chatId = newId("chat");
    const putRes = await api("PUT", `/org/${orgId}/shares/${chatId}`, ownerTok, {
      hostDeviceId: "dev-owner-1",
      hostKind: "local",
      spaceId: "sp-1",
      repoId: "repo-1",
      githubRepo: "acme/app",
      branch: "main",
      title: "Multiplayer Architecture",
      orgRole: "none",
      localTerminalOptIn: false,
      localWriteOptIn: true,
      members: [{ userId: driverId, role: "driver" }]
    });
    expect(putRes.status).toBe(200);
    const { share: createdShare } = (await putRes.json()) as { share: ShareRecord };
    expect(createdShare).toMatchObject({
      chatId,
      rootChatId: chatId,
      orgId,
      ownerUserId: ownerId,
      hostDeviceId: "dev-owner-1",
      hostKind: "local",
      spaceId: "sp-1",
      repoId: "repo-1",
      githubRepo: "acme/app",
      branch: "main",
      title: "Multiplayer Architecture",
      orgRole: "none",
      localTerminalOptIn: false,
      localWriteOptIn: true,
      ownerOnlyApprovals: true,
      frozen: false,
      aclVersion: 1,
      role: "owner"
    });
    expect(createdShare.members).toHaveLength(1);
    expect(createdShare.members[0]).toMatchObject({
      userId: driverId,
      role: "driver",
      invitedBy: ownerId
    });

    // Selective WS push: owner gets role="owner", driver gets role="driver", uninvited gets nothing.
    await expect
      .poll(() =>
        driverWs.messages.find(
          (m) => m.type === "share_upsert" && (m.share as ShareRecord).chatId === chatId
        )
      )
      .toBeDefined();
    const driverUpsert = driverWs.messages.find(
      (m) => m.type === "share_upsert" && (m.share as ShareRecord).chatId === chatId
    ) as { type: "share_upsert"; share: ShareRecord };
    expect(driverUpsert.share.role).toBe("driver");
    expect(uninvitedWs.messages.some((m) => m.type === "share_upsert")).toBe(false);

    // Non-owner cannot PUT local share.
    const forbiddenPut = await api("PUT", `/org/${orgId}/shares/${chatId}`, driverTok, {
      title: "Hijacked"
    });
    expect(forbiddenPut.status).toBe(403);
    await forbiddenPut.body?.cancel();

    // Invalid/duplicate members list rejected.
    const badMembers = await api("PUT", `/org/${orgId}/shares/${chatId}`, ownerTok, {
      members: [
        { userId: driverId, role: "owner" }
      ]
    });
    expect(badMembers.status).toBe(400);
    await badMembers.body?.cancel();

    const dupMembers = await api("PUT", `/org/${orgId}/shares/${chatId}`, ownerTok, {
      members: [
        { userId: driverId, role: "driver" },
        { userId: driverId, role: "viewer" }
      ]
    });
    expect(dupMembers.status).toBe(400);
    await dupMembers.body?.cancel();

    // Another user cannot claim ownership of a ChatRoom already owned by ownerId.
    const ownedRoomChat = newId("ownedchat");
    const preWrite = await SELF.fetch(
      `https://edge.test/chat2/${ownedRoomChat}/rows?device=dev-owner&batchId=b-pre`,
      {
        method: "POST",
        headers: { authorization: `Bearer ${ownerTok}` },
        body: rowPayload({ text: "hello" })
      }
    );
    expect(preWrite.status).toBe(200);
    await preWrite.body?.cancel();
    const stealShare = await api("PUT", `/org/${orgId}/shares/${ownedRoomChat}`, driverTok, {
      hostKind: "local",
      title: "Stolen"
    });
    expect(stealShare.status).toBe(403);
    await stealShare.body?.cancel();

    // Add viewer via POST /members & verify targeted notification + GET /shares filtering.
    const addViewerRes = await api("POST", `/org/${orgId}/shares/${chatId}/members`, ownerTok, {
      userId: viewerId,
      role: "viewer"
    });
    expect(addViewerRes.status).toBe(200);
    const { share: afterViewer } = (await addViewerRes.json()) as { share: ShareRecord };
    expect(afterViewer.members).toHaveLength(2);
    expect(afterViewer.aclVersion).toBe(2);

    const viewerNotesRes = await api("GET", `/org/${orgId}/notifications`, viewerTok);
    expect(viewerNotesRes.status).toBe(200);
    const { notifications: viewerNotes } = (await viewerNotesRes.json()) as {
      notifications: OrgNotification[];
    };
    expect(viewerNotes.some((n) => n.kind === "share_invited" && n.chatId === chatId && n.recipientUserId === viewerId)).toBe(true);
    expect(driverWs.messages.some((m) => m.type === "notification" && (m.notification as OrgNotification).recipientUserId === viewerId)).toBe(false);

    const viewerSharesRes = await api("GET", `/org/${orgId}/shares`, viewerTok);
    expect(viewerSharesRes.status).toBe(200);
    const { shares: viewerShares } = (await viewerSharesRes.json()) as { shares: ShareRecord[] };
    expect(viewerShares).toHaveLength(1);
    expect(viewerShares[0]!.role).toBe("viewer");

    const uninvitedSharesRes = await api("GET", `/org/${orgId}/shares`, uninvitedTok);
    expect(uninvitedSharesRes.status).toBe(200);
    expect(((await uninvitedSharesRes.json()) as { shares: ShareRecord[] }).shares).toEqual([]);
    expect((await api("GET", `/org/${orgId}/shares/${chatId}`, uninvitedTok)).status).toBe(403);
    expect((await api("GET", `/org/${orgId}/shares/${chatId}`, outsiderTok)).status).toBe(403);

    // Org admin can create/manage an org_cloud share.
    const orgCloudChat = newId("orgcloud");
    const orgCloudRes = await api("PUT", `/org/${orgId}/shares/${orgCloudChat}`, adminTok, {
      hostKind: "org_cloud",
      hostDeviceId: "cloud-org-1",
      title: "Shared Org Repo"
    });
    expect(orgCloudRes.status).toBe(200);
    await orgCloudRes.body?.cancel();

    // Policy enforcement: disable allowWholeOrgShare and allowLocalHostDrivers.
    const patchPolicyRes = await api("PATCH", `/org/${orgId}/policies`, adminTok, {
      allowWholeOrgShare: false,
      allowLocalHostDrivers: false
    });
    expect(patchPolicyRes.status).toBe(200);
    await patchPolicyRes.body?.cancel();

    const blockedWholeOrg = await api("PUT", `/org/${orgId}/shares/${chatId}`, ownerTok, {
      orgRole: "viewer"
    });
    expect(blockedWholeOrg.status).toBe(403);
    await blockedWholeOrg.body?.cancel();

    const blockedLocalDriverPut = await api("PUT", `/org/${orgId}/shares/${newId("localdrv")}`, ownerTok, {
      hostKind: "local",
      members: [{ userId: driverId, role: "driver" }]
    });
    expect(blockedLocalDriverPut.status).toBe(403);
    await blockedLocalDriverPut.body?.cancel();

    const blockedLocalDriverPost = await api(
      "POST",
      `/org/${orgId}/shares/${chatId}/members`,
      ownerTok,
      { userId: uninvitedId, role: "driver" }
    );
    expect(blockedLocalDriverPost.status).toBe(403);
    await blockedLocalDriverPost.body?.cancel();

    // Viewer still permitted on local, and driver permitted on personal_cloud.
    const okLocalViewer = await api(
      "POST",
      `/org/${orgId}/shares/${chatId}/members`,
      ownerTok,
      { userId: uninvitedId, role: "viewer" }
    );
    expect(okLocalViewer.status).toBe(200);
    await okLocalViewer.body?.cancel();

    const okPersonalCloudDriver = await api("PUT", `/org/${orgId}/shares/${newId("pcloud")}`, ownerTok, {
      hostKind: "personal_cloud",
      hostDeviceId: "cloud-personal-1",
      members: [{ userId: driverId, role: "driver" }]
    });
    expect(okPersonalCloudDriver.status).toBe(200);
    await okPersonalCloudDriver.body?.cancel();

    // Removing member pushes share_remove to removed member & share_upsert to remaining members.
    const removeMemberRes = await api(
      "DELETE",
      `/org/${orgId}/shares/${chatId}/members/${driverId}`,
      ownerTok
    );
    expect(removeMemberRes.status).toBe(200);
    await removeMemberRes.body?.cancel();
    await expect
      .poll(() =>
        driverWs.messages.some((m) => m.type === "share_remove" && m.chatId === chatId)
      )
      .toBe(true);

    // Deleting share returns 404 on GET afterward.
    const delShareRes = await api("DELETE", `/org/${orgId}/shares/${chatId}`, ownerTok);
    expect(delShareRes.status).toBe(200);
    expect(await delShareRes.json()).toEqual({ ok: true });
    expect((await api("GET", `/org/${orgId}/shares/${chatId}`, ownerTok)).status).toBe(404);

    ownerWs.ws.close();
    driverWs.ws.close();
    uninvitedWs.ws.close();
  });

  it("enforces viewer/frozen read-only guards, preserves unshared FRAME.state, and validates FRAME.presence", async () => {
    const orgId = newId("org");
    const ownerId = newUserId("owner");
    const driverId = newUserId("driver");
    const viewerId = newUserId("viewer");
    const outsiderId = newUserId("out");

    await seedOrg(orgId, [
      { userId: ownerId, role: "admin" },
      { userId: driverId, role: "member" },
      { userId: viewerId, role: "member" }
    ]);

    const ownerTok = bearerOf(ownerId, orgId);
    const driverTok = bearerOf(driverId, orgId);
    const viewerTok = bearerOf(viewerId, orgId);
    const outsiderTok = bearerOf(outsiderId, orgId);

    // Unshared ChatRoom without org context keeps legacy exact 6-field header; org-scoped unshared adds role/frozen.
    const rawUnshared = newId("unsharedraw");
    const rawRoom = env.CHAT_ROOMS.get(env.CHAT_ROOMS.idFromName(`chat2/${rawUnshared}`));
    const rawUpgrade = await rawRoom.fetch(`https://chat/ws?device=dev-owner&chatId=${rawUnshared}`, {
      headers: { "x-zeron-auth-user": ownerId, upgrade: "websocket" }
    });
    expect(rawUpgrade.status).toBe(101);
    const rawWs = rawUpgrade.webSocket!;
    rawWs.accept();
    rawWs.binaryType = "arraybuffer";
    const rawFrames: Frame[] = [];
    rawWs.addEventListener("message", (ev) => {
      if (ev.data instanceof ArrayBuffer) {
        const f = decodeFrame(new Uint8Array(ev.data));
        if (f) rawFrames.push(f);
      }
    });
    const helloEnc = encodeFrame(FRAME.hello, { cursor: 0, device: "dev-owner" });
    rawWs.send(helloEnc.buffer.slice(helloEnc.byteOffset, helloEnc.byteOffset + helloEnc.byteLength) as ArrayBuffer);
    await expect.poll(() => rawFrames.some((f) => f.type === FRAME.state)).toBe(true);
    expect(rawFrames.find((f) => f.type === FRAME.state)!.header).toEqual({
      headSeq: 0,
      seqFloor: 0,
      checkpointSeq: 0,
      checkpointSize: 0,
      rowCount: 0,
      rowBytes: 0
    });
    rawWs.close();

    const unsharedChat = newId("unshared");
    const unsharedWs = await connectChatWs(unsharedChat, ownerTok, "dev-owner");
    expect(unsharedWs.state.header).toEqual({
      headSeq: 0,
      seqFloor: 0,
      checkpointSeq: 0,
      checkpointSize: 0,
      rowCount: 0,
      rowBytes: 0,
      role: "owner",
      frozen: false
    });
    unsharedWs.socket.close();

    // Shared chat setup.
    const chatId = newId("sharedchat");
    expect(
      (
        await api("PUT", `/org/${orgId}/shares/${chatId}`, ownerTok, {
          hostKind: "personal_cloud",
          hostDeviceId: "cloud-1",
          orgRole: "none",
          members: [
            { userId: driverId, role: "driver" },
            { userId: viewerId, role: "viewer" }
          ]
        })
      ).status
    ).toBe(200);

    // Outsider cannot connect or read ChatRoom.
    expect((await api("GET", `/chat2/${chatId}/stats`, outsiderTok)).status).toBe(403);
    expect(
      (
        await api("GET", `/chat2/${chatId}/ws?device=dev-x&chatId=${chatId}`, outsiderTok, undefined, {
          upgrade: "websocket"
        })
      ).status
    ).toBe(403);

    // Owner writes initial row.
    const chatRoomStub = env.CHAT_ROOMS.get(env.CHAT_ROOMS.idFromName(`chat2/${chatId}`));
    await runInDurableObject(chatRoomStub, (instance) => {
      const target = instance as unknown as { env: Record<string, unknown> };
      target.env = { ...target.env, CHAT_RELAY_LAYER: "1" };
    });
    const ownerWs = await connectChatWs(chatId, ownerTok, "dev-owner");
    ownerWs.sendFrame(FRAME.push, { batchId: "b-owner-1" }, rowPayload({ msg: "from-owner" }));
    const ownerAck = await ownerWs.nextOf(FRAME.ack);
    expect(ownerAck.header.seq).toBe(1);

    // Driver connects with relay=1 and can write.
    const driverWs = await connectChatWs(chatId, driverTok, "dev-driver", { relay: true });
    expect(driverWs.state.header).toMatchObject({ role: "driver", frozen: false, relay: 1 });
    driverWs.sendFrame(FRAME.push, { batchId: "b-driver-1" }, rowPayload({ msg: "from-driver" }));
    const driverAck = await driverWs.nextOf(FRAME.ack);
    expect(driverAck.header.seq).toBe(2);

    // Viewer connects requesting relay=1 & relaying=1 -> server disables relay and stamps role="viewer".
    const viewerWs = await connectChatWs(chatId, viewerTok, "dev-viewer", {
      relay: true,
      relaying: true
    });
    expect(viewerWs.state.header).toMatchObject({ role: "viewer", frozen: false });
    expect(viewerWs.state.header.relay).toBeUndefined();

    // Owner seeds tail and diff sidecars so GET reads verify 200 vs 403.
    expect((await api("PUT", `/chat2/${chatId}/tail`, ownerTok, { lines: ["t1"] })).status).toBe(200);
    expect((await api("PUT", `/chat2/${chatId}/diff`, ownerTok, { patch: "diff --git" })).status).toBe(200);

    // Viewer blocked on ALL HTTP write routes with 403.
    const httpWriteAttempts: Array<Promise<Response>> = [
      api("POST", `/chat2/${chatId}/rows`, viewerTok, { rows: [{ msg: "illegal" }] }),
      api("POST", `/chat2/${chatId}/checkpoint`, viewerTok, new Uint8Array([1, 2])),
      api("POST", `/chat2/${chatId}/checkpoint-part?id=u1&part=0`, viewerTok, new Uint8Array([1])),
      api("POST", `/chat2/${chatId}/checkpoint-upload-part?id=u1&part=0`, viewerTok, new Uint8Array([1])),
      api("POST", `/chat2/${chatId}/checkpoint-upload-commit?id=u1`, viewerTok, { parts: 1 }),
      api("POST", `/chat2/${chatId}/reset`, viewerTok, {}),
      api("PUT", `/chat2/${chatId}/tail`, viewerTok, { tail: [] }),
      api("PUT", `/chat2/${chatId}/diff`, viewerTok, { diff: "" })
    ];
    for (const attempt of httpWriteAttempts) {
      const res = await attempt;
      expect(res.status).toBe(403);
      await res.body?.cancel();
    }

    // Viewer allowed on HTTP reads.
    for (const readPath of [`/chat2/${chatId}/stats`, `/chat2/${chatId}/rows`, `/chat2/${chatId}/tail`, `/chat2/${chatId}/diff`]) {
      const res = await api("GET", readPath, viewerTok);
      expect(res.status, readPath).toBe(200);
      await res.body?.cancel();
    }

    // Viewer blocked on all WS write/relay frames with FRAME.error.
    const blockedWsOps: Array<[Frame["type"], Record<string, unknown>, Uint8Array?]> = [
      [FRAME.push, { batchId: "bad-push" }, rowPayload({ illegal: true })],
      [FRAME.enqueue, { queueId: "q1" }, rowPayload({ illegal: true })],
      [FRAME.queueReq, { queueId: "q1" }],
      [FRAME.queueDone, { queueId: "q1" }],
      [FRAME.delivered, { headSeq: 2 }],
      [FRAME.relay, { to: "dev-owner" }, rowPayload({ x: 1 })],
      [FRAME.syncReq, { cursor: 0 }],
      [FRAME.syncData, { cursor: 2 }]
    ];
    for (const [frameType, header, payload] of blockedWsOps) {
      viewerWs.sendFrame(frameType, header, payload);
      const err = await viewerWs.nextOf(FRAME.error);
      expect(err.header.message ?? err.header.error).toBeDefined();
    }

    // Viewer CAN send rowsReq and probe.
    viewerWs.sendFrame(FRAME.rowsReq, { afterSeq: 0 });
    const rowFrame = await viewerWs.nextOf(FRAME.row);
    expect(rowFrame.header.seq).toBe(1);
    viewerWs.sendFrame(FRAME.probe, { id: "p-1" });
    await viewerWs.nextOf(FRAME.probeOk);

    // FRAME.presence overwrites spoofed userId/device/role, preserves payload, and updates /stats presenceMembers.
    const presenceOpaquePayload = enc.encode(JSON.stringify({ note: "cursor-here" }));
    viewerWs.sendFrame(
      FRAME.presence,
      {
        userId: "spoofed-user",
        device: "spoofed-device",
        role: "owner",
        state: "typing"
      },
      presenceOpaquePayload
    );
    const peerPresence = await ownerWs.nextOf(FRAME.presence);
    expect(peerPresence.header).toMatchObject({
      userId: viewerId,
      device: "dev-viewer",
      role: "viewer",
      state: "typing"
    });
    expect(typeof peerPresence.header.at).toBe("number");
    expect(peerPresence.payload).toEqual(presenceOpaquePayload);

    const presenceStatsRes = await api("GET", `/chat2/${chatId}/stats`, ownerTok);
    expect(presenceStatsRes.status).toBe(200);
    const presenceStats = (await presenceStatsRes.json()) as {
      presenceMembers?: Array<Record<string, unknown>>;
    };
    expect(presenceStats.presenceMembers).toEqual([
      expect.objectContaining({
        userId: viewerId,
        deviceId: "dev-viewer",
        state: "typing",
        role: "viewer"
      })
    ]);

    // Omitted/legacy state normalizes to "viewing" without spoofing userId/role.
    viewerWs.sendFrame(FRAME.presence, { userId: "other", role: "owner", state: "commenting" });
    const commentingPresence = await ownerWs.nextOf(FRAME.presence);
    expect(commentingPresence.header).toMatchObject({
      userId: viewerId,
      device: "dev-viewer",
      role: "viewer",
      state: "commenting"
    });

    // Closing a socket that announced presence broadcasts state="left".
    viewerWs.socket.close();
    const leftPresence = await ownerWs.nextOf(FRAME.presence);
    expect(leftPresence.header).toMatchObject({
      userId: viewerId,
      device: "dev-viewer",
      role: "viewer",
      state: "left"
    });

    // Freezing share blocks driver & owner writes too!
    expect(
      (await api("PUT", `/org/${orgId}/shares/${chatId}`, ownerTok, { frozen: true })).status
    ).toBe(200);
    const driverHttpWhileFrozen = await SELF.fetch(
      `https://edge.test/chat2/${chatId}/rows?device=dev-driver&batchId=b-frozen-http`,
      {
        method: "POST",
        headers: { authorization: `Bearer ${driverTok}` },
        body: rowPayload({ msg: "after-freeze" })
      }
    );
    expect(driverHttpWhileFrozen.status).toBe(403);
    await driverHttpWhileFrozen.body?.cancel();
    driverWs.sendFrame(FRAME.push, { batchId: "b-frozen" }, rowPayload({ frozen: true }));
    await driverWs.nextOf(FRAME.error);

    ownerWs.socket.close();
    driverWs.socket.close();
  });

  it("runs human-only comments lane (0x16..0x18 + REST + @mentions notifications) isolated from agent rows", async () => {
    const orgId = newId("org");
    const ownerId = newUserId("owner");
    const driverId = newUserId("driver");
    const viewerId = newUserId("viewer");
    const outsiderId = newUserId("out");

    await seedOrg(orgId, [
      { userId: ownerId, role: "admin" },
      { userId: driverId, role: "member" },
      { userId: viewerId, role: "member" }
    ]);

    const ownerTok = bearerOf(ownerId, orgId);
    const driverTok = bearerOf(driverId, orgId);
    const viewerTok = bearerOf(viewerId, orgId);

    const chatId = newId("commentchat");
    expect(
      (
        await api("PUT", `/org/${orgId}/shares/${chatId}`, ownerTok, {
          hostKind: "local",
          hostDeviceId: "mac-host",
          members: [
            { userId: driverId, role: "driver" },
            { userId: viewerId, role: "viewer" }
          ]
        })
      ).status
    ).toBe(200);

    // Push 1 agent row first so we verify rows stay untouched by comments.
    const initRowRes = await SELF.fetch(
      `https://edge.test/chat2/${chatId}/rows?device=dev-owner&batchId=b-init-1`,
      {
        method: "POST",
        headers: { authorization: `Bearer ${ownerTok}` },
        body: rowPayload({ role: "assistant", text: "agent output" })
      }
    );
    expect(initRowRes.status).toBe(200);
    await initRowRes.body?.cancel();

    const driverOrgWs = await connectOrgWs(driverTok, orgId, "mac-driver");
    const ownerChatWs = await connectChatWs(chatId, ownerTok, "dev-owner");
    const viewerChatWs = await connectChatWs(chatId, viewerTok, "dev-viewer");

    // Viewer posts comment via WS 0x16 with spoofed authorUserId & mixed mentions.
    viewerChatWs.sendFrame(
      FRAME.commentPost,
      { clientId: "cl-1" },
      enc.encode(
        JSON.stringify({
          authorUserId: "spoofed-author",
          body: "Check @driver please",
          replyToMessageId: "msg-42",
          mentions: [driverId, viewerId, outsiderId]
        })
      )
    );

    const ownerEvent = await ownerChatWs.nextOf(FRAME.commentEvent);
    const viewerEvent = await viewerChatWs.nextOf(FRAME.commentEvent);
    expect(ownerEvent.header).toMatchObject({ op: "add", seq: 1, clientId: "cl-1" });
    expect(viewerEvent.header).toMatchObject({ op: "add", seq: 1, clientId: "cl-1" });

    const addPayload = JSON.parse(dec.decode(ownerEvent.payload)) as {
      op: string;
      comment: SessionComment;
    };
    expect(addPayload.op).toBe("add");
    expect(addPayload.comment).toMatchObject({
      seq: 1,
      chatId,
      authorUserId: viewerId,
      body: "Check @driver please",
      replyToMessageId: "msg-42",
      editedAt: null,
      deletedAt: null
    });
    expect(addPayload.comment.mentions).toEqual([driverId, viewerId, outsiderId]);

    // Mention notification pushed ONLY to driverId (viewerId is self, outsiderId lacks access).
    await expect
      .poll(() =>
        driverOrgWs.messages.find(
          (m) =>
            m.type === "notification" &&
            (m.notification as OrgNotification).kind === "mention" &&
            (m.notification as OrgNotification).chatId === chatId
        )
      )
      .toBeDefined();
    const driverNoteRes = await api("GET", `/org/${orgId}/notifications`, driverTok);
    const { notifications: driverNotes } = (await driverNoteRes.json()) as {
      notifications: OrgNotification[];
    };
    const mentionNote = driverNotes.find((n) => n.kind === "mention" && n.chatId === chatId)!;
    expect(mentionNote).toMatchObject({
      recipientUserId: driverId,
      kind: "mention",
      chatId,
      actorUserId: viewerId,
      readAt: null
    });
    expect((await api("GET", `/org/${orgId}/notifications`, outsiderId + "@" + orgId)).status).toBe(403);

    // Mark notification as read.
    const markReadRes = await api(
      "POST",
      `/org/${orgId}/notifications/${mentionNote.id}/read`,
      driverTok,
      {}
    );
    expect(markReadRes.status).toBe(200);
    const { notifications: afterRead } = (await (
      await api("GET", `/org/${orgId}/notifications`, driverTok)
    ).json()) as { notifications: OrgNotification[] };
    expect(afterRead.find((n) => n.id === mentionNote.id)?.readAt).not.toBeNull();

    // REST POST comment also ignores spoofed authorUserId and broadcasts commentEvent(add).
    const restPostRes = await api("POST", `/chat2/${chatId}/comments`, driverTok, {
      authorUserId: ownerId,
      body: "Driver reply"
    });
    expect(restPostRes.status).toBe(200);
    const { comment: driverComment } = (await restPostRes.json()) as { comment: SessionComment };
    expect(driverComment.authorUserId).toBe(driverId);
    expect(driverComment.seq).toBe(2);
    const restAddEv = await ownerChatWs.nextOf(FRAME.commentEvent);
    expect(restAddEv.header).toMatchObject({ op: "add", seq: 2 });

    // WS 0x18 commentsSync returns both comments in payload.
    viewerChatWs.sendFrame(FRAME.commentsSync, { afterSeq: 0 });
    const syncFrame = await viewerChatWs.nextOf(FRAME.commentsSync);
    expect(syncFrame.header).toEqual({ headSeq: 2, afterSeq: 0, count: 2 });
    const syncBody = JSON.parse(dec.decode(syncFrame.payload)) as {
      comments: SessionComment[];
      headSeq: number;
    };
    expect(syncBody.headSeq).toBe(2);
    expect(syncBody.comments).toHaveLength(2);

    // REST GET /comments?afterSeq=1 returns seq > 1.
    const listRes = await api("GET", `/chat2/${chatId}/comments?afterSeq=1`, viewerTok);
    expect(listRes.status).toBe(200);
    const listBody = (await listRes.json()) as { comments: SessionComment[]; headSeq: number };
    expect(listBody.comments.map((c) => c.seq)).toEqual([2]);

    // Author-only edit: driver cannot PATCH viewer's comment, viewer can PATCH it.
    const badPatch = await api(
      "PATCH",
      `/chat2/${chatId}/comments/${addPayload.comment.id}`,
      driverTok,
      { body: "hijack" }
    );
    expect(badPatch.status).toBe(403);
    await badPatch.body?.cancel();

    const goodPatch = await api(
      "PATCH",
      `/chat2/${chatId}/comments/${addPayload.comment.id}`,
      viewerTok,
      { body: "Edited body" }
    );
    expect(goodPatch.status).toBe(200);
    const { comment: edited } = (await goodPatch.json()) as { comment: SessionComment };
    expect(edited.body).toBe("Edited body");
    expect(edited.editedAt).not.toBeNull();
    const editEv = await ownerChatWs.nextOf(FRAME.commentEvent);
    expect(editEv.header.op).toBe("edit");

    // Share owner can soft-delete viewer's comment.
    const ownerDel = await api(
      "DELETE",
      `/chat2/${chatId}/comments/${addPayload.comment.id}`,
      ownerTok
    );
    expect(ownerDel.status).toBe(200);
    const { comment: deleted } = (await ownerDel.json()) as { comment: SessionComment };
    expect(deleted.body).toBe("");
    expect(deleted.deletedAt).not.toBeNull();
    const delEv = await ownerChatWs.nextOf(FRAME.commentEvent);
    expect(delEv.header.op).toBe("delete");

    // Verify agent rows remain completely untouched (comments NEVER enter rows).
    const statsRes = await api("GET", `/chat2/${chatId}/stats`, ownerTok);
    expect(statsRes.status).toBe(200);
    const statsBody = (await statsRes.json()) as { headSeq: number; rowCount: number };
    expect(statsBody.headSeq).toBe(1);
    expect(statsBody.rowCount).toBe(1);

    driverOrgWs.ws.close();
    ownerChatWs.socket.close();
    viewerChatWs.socket.close();
  });

  it("isolates shared R2 attachments and tool sidecars under chat/ while falling back to legacy keys", async () => {
    const orgId = newId("org");
    const ownerId = newUserId("owner");
    const driverId = newUserId("driver");
    const viewerId = newUserId("viewer");
    const uninvitedId = newUserId("uninv");

    await seedOrg(orgId, [
      { userId: ownerId, role: "admin" },
      { userId: driverId, role: "member" },
      { userId: viewerId, role: "member" },
      { userId: uninvitedId, role: "member" }
    ]);

    const ownerTok = bearerOf(ownerId, orgId);
    const driverTok = bearerOf(driverId, orgId);
    const viewerTok = bearerOf(viewerId, orgId);
    const uninvitedTok = bearerOf(uninvitedId, orgId);

    const chatId = newId("blobchat");
    expect(attachmentKey(ownerId, chatId, "up1")).toBe(`attachments/${ownerId}/${chatId}/up1`);
    expect(sharedAttachmentKey(chatId, "up1")).toBe(`attachments/chat/${chatId}/up1`);
    expect(sidecarKey(ownerId, chatId, "p1")).toBe(`blob/${ownerId}/${chatId}/p1`);
    expect(sharedSidecarKey(chatId, "p1")).toBe(`blob/chat/${chatId}/p1`);

    // 1. Store legacy attachment & sidecar BEFORE sharing (under {ownerId}/{chatId}/...).
    const legacyBytes = enc.encode("legacy-attachment-bytes");
    const legacySidecar = enc.encode("legacy-sidecar-bytes");
    expect(
      (
        await putBytes(`/blob/${chatId}/attachments/leg-att`, ownerTok, legacyBytes, {
          [SHA256_HEADER]: await sha256Hex(legacyBytes)
        })
      ).status
    ).toBe(200);
    expect((await putBytes(`/blob/${chatId}/leg-part`, ownerTok, legacySidecar)).status).toBe(200);
    expect(await env.BLOBS.head(attachmentKey(ownerId, chatId, "leg-att"))).not.toBeNull();
    expect(await env.BLOBS.head(sidecarKey(ownerId, chatId, "leg-part"))).not.toBeNull();

    // 2. Share the chat with driver and viewer.
    expect(
      (
        await api("PUT", `/org/${orgId}/shares/${chatId}`, ownerTok, {
          hostKind: "local",
          hostDeviceId: "mac-1",
          members: [
            { userId: driverId, role: "driver" },
            { userId: viewerId, role: "viewer" }
          ]
        })
      ).status
    ).toBe(200);

    // 3. Driver PUTs new attachment & sidecar -> stored under chat/ prefix!
    const sharedAttBytes = enc.encode("shared-driver-png");
    const sharedSideBytes = enc.encode("shared-driver-sidecar");
    const drvAttPut = await putBytes(`/blob/${chatId}/attachments/drv-att`, driverTok, sharedAttBytes, {
      [SHA256_HEADER]: await sha256Hex(sharedAttBytes)
    });
    expect(drvAttPut.status).toBe(200);
    expect(await env.BLOBS.head(sharedAttachmentKey(chatId, "drv-att"))).not.toBeNull();

    const drvSidePut = await putBytes(`/blob/${chatId}/drv-part`, driverTok, sharedSideBytes);
    expect(drvSidePut.status).toBe(200);
    expect(await env.BLOBS.head(sharedSidecarKey(chatId, "drv-part"))).not.toBeNull();

    // 4. Viewer blocked from PUT (403), allowed on GET/HEAD for both shared chat/ AND legacy fallback!
    expect(
      (await putBytes(`/blob/${chatId}/attachments/v-att`, viewerTok, sharedAttBytes)).status
    ).toBe(403);
    expect((await putBytes(`/blob/${chatId}/v-part`, viewerTok, sharedSideBytes)).status).toBe(403);

    for (const p of [
      `/blob/${chatId}/attachments/drv-att`,
      `/blob/${chatId}/drv-part`,
      `/blob/${chatId}/attachments/leg-att`,
      `/blob/${chatId}/leg-part`
    ]) {
      const h = await api("HEAD", p, viewerTok);
      expect(h.status, `HEAD ${p}`).toBe(200);
      await h.body?.cancel();
      const g = await api("GET", p, viewerTok);
      expect(g.status, `GET ${p}`).toBe(200);
      await g.body?.cancel();
    }
    expect(
      new Uint8Array(await (await api("GET", `/blob/${chatId}/attachments/leg-att`, viewerTok)).arrayBuffer())
    ).toEqual(legacyBytes);

    // 5. Uninvited user is rejected by shared blob gate (403).
    expect((await api("GET", `/blob/${chatId}/attachments/drv-att`, uninvitedTok)).status).toBe(403);
    expect((await api("GET", `/blob/${chatId}/drv-part`, uninvitedTok)).status).toBe(403);

    // 6. DELETE restricted to owner only on attachments (driver gets 403, owner gets 200); sidecars disallow DELETE (405).
    expect((await api("DELETE", `/blob/${chatId}/attachments/drv-att`, driverTok)).status).toBe(403);
    expect((await api("DELETE", `/blob/${chatId}/drv-part`, driverTok)).status).toBe(403);
    expect((await api("DELETE", `/blob/${chatId}/attachments/drv-att`, ownerTok)).status).toBe(200);
    expect((await api("DELETE", `/blob/${chatId}/drv-part`, ownerTok)).status).toBe(405);

    // 7. Freezing share blocks driver PUTs (403) while keeping GET working (200).
    expect(
      (await api("PUT", `/org/${orgId}/shares/${chatId}`, ownerTok, { frozen: true })).status
    ).toBe(200);
    expect(
      (await putBytes(`/blob/${chatId}/attachments/after-freeze`, driverTok, sharedAttBytes)).status
    ).toBe(403);
    const readAfterFreeze = await api("GET", `/blob/${chatId}/attachments/leg-att`, viewerTok);
    expect(readAfterFreeze.status).toBe(200);
    await readAfterFreeze.body?.cancel();
  });

  it("propagates delegated child/subagent ACL & runner access and restricts DeviceRoom to owners", async () => {
    const orgId = newId("org");
    const ownerId = newUserId("owner");
    const driverId = newUserId("driver");
    const viewerId = newUserId("viewer");
    const isoOwnerId = newUserId("iso");

    await seedOrg(orgId, [
      { userId: ownerId, role: "admin" },
      { userId: driverId, role: "member" },
      { userId: viewerId, role: "member" },
      { userId: isoOwnerId, role: "member" }
    ]);

    const ownerUser: TestUser = { userId: ownerId, orgId };
    const main = await readySession(ownerUser);
    const ownerTok = userBearer(ownerUser);
    const driverTok = bearerOf(driverId, orgId);
    const viewerTok = bearerOf(viewerId, orgId);

    // Mint runner token for ownerUser's already-enrolled cloud device.
    const runnerTok = `Bearer ${await runnerToken(ownerUser, main.deviceId, main.key)}`;

    // Push chats/sessions into RegistryRoom so RegistryRoom recognizes main.chatId for runner.
    const pushRes = await call("POST", `/registry/${orgId}/push?device=laptop-1`, ownerTok, {
      batch: `b-${crypto.randomUUID().slice(0, 8)}`,
      ops: [
        upsert("chats", main.chatId, { deviceId: main.deviceId, spaceId: main.spaceId, title: "Root" }, "laptop-1")
      ]
    });
    expect(pushRes.status).toBe(200);

    // Share root chat with driver & viewer.
    expect(
      (
        await api("PUT", `/org/${orgId}/shares/${main.chatId}`, ownerTok, {
          hostKind: "personal_cloud",
          hostDeviceId: main.deviceId,
          members: [
            { userId: driverId, role: "driver" },
            { userId: viewerId, role: "viewer" }
          ]
        })
      ).status
    ).toBe(200);

    // Runner creates delegated children (multi-hop: main -> child1 -> child2) without pushing to RegistryRoom.
    const child1 = newId("child1");
    const child2 = newId("child2");
    const regChild1 = await api("POST", `/org/${orgId}/shares/children`, runnerTok, {
      childChatId: child1,
      parentChatId: main.chatId
    });
    expect(regChild1.status).toBe(200);
    expect(await regChild1.json()).toEqual({
      childChatId: child1,
      parentChatId: main.chatId,
      rootChatId: main.chatId
    });

    const regChild2 = await api("POST", `/org/${orgId}/shares/children`, runnerTok, {
      childChatId: child2,
      parentChatId: child1
    });
    expect(regChild2.status).toBe(200);
    expect(await regChild2.json()).toEqual({
      childChatId: child2,
      parentChatId: child1,
      rootChatId: main.chatId
    });

    // Viewer cannot register children (403); cycle creation fails (400).
    expect(
      (
        await api("POST", `/org/${orgId}/shares/children`, viewerTok, {
          childChatId: newId("badchild"),
          parentChatId: main.chatId
        })
      ).status
    ).toBe(403);
    expect(
      (
        await api("POST", `/org/${orgId}/shares/children`, ownerTok, {
          childChatId: main.chatId,
          parentChatId: child2
        })
      ).status
    ).toBe(400);

    // Parent's runner inherits access to child2 AND --sub-- subagent chats!
    expect((await api("GET", `/chat2/${child2}/stats`, runnerTok)).status).toBe(200);
    expect((await api("GET", `/chat2/${child2}--sub--worker1/stats`, runnerTok)).status).toBe(200);
    const runnerPushChild = await SELF.fetch(
      `https://edge.test/chat2/${child2}/rows?device=${encodeURIComponent(main.deviceId)}&batchId=b-child-1`,
      {
        method: "POST",
        headers: { authorization: runnerTok },
        body: rowPayload({ role: "assistant", text: "delegated result" })
      }
    );
    expect(runnerPushChild.status).toBe(200);
    await runnerPushChild.body?.cancel();

    // Viewer inherits read-only access on child2 & --sub-- and its shared attachments.
    expect((await api("GET", `/chat2/${child2}/rows`, viewerTok)).status).toBe(200);
    expect((await api("GET", `/chat2/${child2}--sub--worker1/stats`, viewerTok)).status).toBe(200);
    expect(
      (
        await api("POST", `/chat2/${child2}/rows`, viewerTok, {
          rows: [{ illegal: true }]
        })
      ).status
    ).toBe(403);
    const childAtt = enc.encode("child-attachment");
    expect(
      (
        await putBytes(`/blob/${child2}/attachments/ca-1`, runnerTok, childAtt, {
          [SHA256_HEADER]: await sha256Hex(childAtt)
        })
      ).status
    ).toBe(200);
    const viewerReadChildAtt = await api("GET", `/blob/${child2}/attachments/ca-1`, viewerTok);
    expect(viewerReadChildAtt.status).toBe(200);
    expect(new Uint8Array(await viewerReadChildAtt.arrayBuffer())).toEqual(childAtt);

    // An isolated runner session belonging to another user cannot access main.chatId or child2!
    const isoUser: TestUser = { userId: isoOwnerId, orgId };
    const { spaceId: isoSpace } = await enableCloud(isoUser);
    const isoChatId = newId("isochat");
    const isoCreate = await api("POST", `/cloud/${orgId}/sessions`, userBearer(isoUser), {
      chatId: isoChatId,
      spaceId: isoSpace,
      repo: REPO,
      reach: "isolated"
    });
    expect(isoCreate.status).toBe(200);
    const { deviceId: isoDeviceId } = (await isoCreate.json()) as { deviceId: string };
    const isoKey = await runnerKey();
    expect(
      (await enroll(isoUser, isoDeviceId, await enrollCodeFor(isoDeviceId), isoKey.publicKey)).status
    ).toBe(200);
    const isoRunnerTok = `Bearer ${await runnerToken(isoUser, isoDeviceId, isoKey)}`;
    expect((await api("GET", `/chat2/${child2}/stats`, isoRunnerTok)).status).toBe(403);

    // DeviceRoom isolation: viewer/driver blocked on owner's shared DeviceRoom (local share), owner allowed.
    const localDeviceId = newId("devhost");
    const localChatId = newId("localchat");
    expect(
      (
        await api("PUT", `/org/${orgId}/shares/${localChatId}`, ownerTok, {
          hostKind: "local",
          hostDeviceId: localDeviceId,
          members: [
            { userId: driverId, role: "driver" },
            { userId: viewerId, role: "viewer" }
          ]
        })
      ).status
    ).toBe(200);

    const hostWsRes = await api(
      "GET",
      `/org/${orgId}/device/${localDeviceId}/ws?role=host`,
      ownerTok,
      undefined,
      { upgrade: "websocket" }
    );
    expect(hostWsRes.status).toBe(101);
    const hostWs = hostWsRes.webSocket!;
    hostWs.accept();

    for (const badTok of [viewerTok, driverTok]) {
      expect((await api("GET", `/org/${orgId}/device/${localDeviceId}/status`, badTok)).status).toBe(403);
      expect((await api("GET", `/org/${orgId}/device/${localDeviceId}/sidecar/repos`, badTok)).status).toBe(403);
      expect(
        (await api("POST", `/org/${orgId}/device/${localDeviceId}/nudge`, badTok, { chatId: localChatId })).status
      ).toBe(403);
      expect(
        (
          await api("GET", `/org/${orgId}/device/${localDeviceId}/ws?role=client`, badTok, undefined, {
            upgrade: "websocket"
          })
        ).status
      ).toBe(403);
      expect((await api("GET", `/device/${localDeviceId}/status`, badTok)).status).toBe(403);
    }
    const ownerDevStatus = await api("GET", `/org/${orgId}/device/${localDeviceId}/status`, ownerTok);
    expect(ownerDevStatus.status).toBe(200);
    expect(await ownerDevStatus.json()).toMatchObject({ hostConnected: true });

    hostWs.close();
  });

  it("evicts revoked member sockets with 4403, freezes personal shares, and leaves org_cloud shares unfrozen", async () => {
    const orgId = newId("org");
    const adminId = newUserId("admin");
    const victimId = newUserId("victim");
    const peerId = newUserId("peer");

    await seedOrg(orgId, [
      { userId: adminId, role: "admin" },
      { userId: victimId, role: "member" },
      { userId: peerId, role: "member" }
    ]);

    const adminTok = bearerOf(adminId, orgId);
    const victimTok = bearerOf(victimId, orgId);
    const peerTok = bearerOf(peerId, orgId);

    // 1. Victim owns a local share (peer is driver).
    const victimLocalChat = newId("vlocal");
    expect(
      (
        await api("PUT", `/org/${orgId}/shares/${victimLocalChat}`, victimTok, {
          hostKind: "local",
          hostDeviceId: "victim-mac",
          members: [{ userId: peerId, role: "driver" }]
        })
      ).status
    ).toBe(200);

    // 2. Victim owns an org_cloud share (peer is driver) -> must remain unfrozen on revocation.
    const victimOrgCloudChat = newId("vorgcloud");
    expect(
      (
        await api("PUT", `/org/${orgId}/shares/${victimOrgCloudChat}`, victimTok, {
          hostKind: "org_cloud",
          hostDeviceId: "org-cloud-1",
          members: [{ userId: peerId, role: "driver" }]
        })
      ).status
    ).toBe(200);

    // 3. Peer owns a direct share with victim as member, plus a child chat, AND a whole-org share.
    const peerDirectChat = newId("pdirect");
    const peerChildChat = newId("pchild");
    const wholeOrgChat = newId("wholeorg");
    expect(
      (
        await api("PUT", `/org/${orgId}/shares/${peerDirectChat}`, peerTok, {
          hostKind: "personal_cloud",
          hostDeviceId: "peer-cloud",
          members: [{ userId: victimId, role: "driver" }]
        })
      ).status
    ).toBe(200);
    expect(
      (
        await api("POST", `/org/${orgId}/shares/children`, peerTok, {
          childChatId: peerChildChat,
          parentChatId: peerDirectChat
        })
      ).status
    ).toBe(200);
    expect(
      (
        await api("PUT", `/org/${orgId}/shares/${wholeOrgChat}`, peerTok, {
          hostKind: "local",
          hostDeviceId: "peer-mac",
          orgRole: "viewer"
        })
      ).status
    ).toBe(200);

    // Open sockets for victim and peer across OrgRoom & ChatRooms.
    const victimOrgWs = await connectOrgWs(victimTok, orgId, "v-mac");
    const peerOrgWs = await connectOrgWs(peerTok, orgId, "p-mac");
    const victimDirectChatWs = await connectChatWs(peerDirectChat, victimTok, "v-mac");
    const victimChildChatWs = await connectChatWs(peerChildChat, victimTok, "v-mac");
    const victimWholeOrgChatWs = await connectChatWs(wholeOrgChat, victimTok, "v-mac");
    const peerLocalChatWs = await connectChatWs(victimLocalChat, peerTok, "p-mac");

    // Revoke victim via WorkOS membership deletion webhook.
    await webhook("organization_membership.deleted", {
      object: "organization_membership",
      id: `om_${victimId}_${orgId}`,
      user_id: victimId,
      organization_id: orgId,
      status: "inactive",
      role: { slug: "member" },
      created_at: "2026-10-01T10:00:00.000Z",
      updated_at: new Date().toISOString()
    });

    // All of victim's open sockets close with 4403.
    await expect.poll(() => victimOrgWs.getClosed()?.code).toBe(4403);
    expect((await victimDirectChatWs.waitForClosed()).code).toBe(4403);
    expect((await victimChildChatWs.waitForClosed()).code).toBe(4403);
    expect((await victimWholeOrgChatWs.waitForClosed()).code).toBe(4403);

    // Peer's OrgRoom WS receives member_revoked AND frozen share_upsert for victimLocalChat.
    await expect
      .poll(() =>
        peerOrgWs.messages.find(
          (m) => m.type === "member_revoked" && m.userId === victimId
        )
      )
      .toBeDefined();
    await expect
      .poll(() =>
        peerOrgWs.messages.find(
          (m) =>
            m.type === "share_upsert" &&
            (m.share as ShareRecord).chatId === victimLocalChat &&
            (m.share as ShareRecord).frozen === true
        )
      )
      .toBeDefined();

    // Verify victim's local share is frozen and org_cloud share remains unfrozen.
    const localAfter = (await (
      await api("GET", `/org/${orgId}/shares/${victimLocalChat}`, peerTok)
    ).json()) as { share: ShareRecord };
    expect(localAfter.share.frozen).toBe(true);
    expect(localAfter.share.aclVersion).toBeGreaterThanOrEqual(2);

    const orgCloudAfter = (await (
      await api("GET", `/org/${orgId}/shares/${victimOrgCloudChat}`, adminTok)
    ).json()) as { share: ShareRecord };
    expect(orgCloudAfter.share.frozen).toBe(false);

    // Live socket for peer on victimLocalChat is now frozen and rejects WS push + HTTP rows.
    peerLocalChatWs.sendFrame(FRAME.push, { batchId: "b-after-freeze" }, rowPayload({ x: 1 }));
    await peerLocalChatWs.nextOf(FRAME.error);
    const frozenHttpWrite = await api("POST", `/chat2/${victimLocalChat}/rows`, peerTok, {
      rows: [{ x: 1 }]
    });
    expect(frozenHttpWrite.status).toBe(403);
    await frozenHttpWrite.body?.cancel();

    // Victim's direct share membership was stripped & victim HTTP access is 403 across all surfaces.
    const directAfter = (await (
      await api("GET", `/org/${orgId}/shares/${peerDirectChat}`, peerTok)
    ).json()) as { share: ShareRecord };
    expect(directAfter.share.members.some((m) => m.userId === victimId)).toBe(false);
    expect((await api("GET", `/org/${orgId}/shares`, victimTok)).status).toBe(403);
    expect((await api("GET", `/chat2/${peerDirectChat}/rows`, victimTok)).status).toBe(403);
    expect((await api("GET", `/chat2/${peerDirectChat}/comments`, victimTok)).status).toBe(403);

    peerOrgWs.ws.close();
    peerLocalChatWs.socket.close();
  });
});
