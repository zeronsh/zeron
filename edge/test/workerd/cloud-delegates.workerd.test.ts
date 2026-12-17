import { env } from "cloudflare:test";
import { describe, expect, it } from "vitest";
import { encodeHlc, type Op } from "../../src/registry-core";
import {
  call,
  enableCloud,
  enrollCodeFor,
  enroll,
  newUser,
  readySession,
  runnerKey,
  runnerToken,
  session,
  userBearer,
  waitForSession,
  type TestUser
} from "./cloud-helpers";

const readyChild = async (u: TestUser, runner: string, parent: string) => {
  const chatId = `child-${crypto.randomUUID().slice(0, 8)}`;
  const started = await call("POST", `/cloud/${u.orgId}/sessions`, runner, {
    chatId,
    parentChatId: parent,
    config: { harness: "codex" }
  });
  expect(started.status, await started.clone().text()).toBe(200);
  const { deviceId } = (await started.json()) as { deviceId: string };
  const key = await runnerKey();
  expect((await enroll(u, deviceId, await enrollCodeFor(deviceId), key.publicKey)).status).toBe(200);
  const bearer = `Bearer ${await runnerToken(u, deviceId, key)}`;
  await waitForSession(u, chatId, "ready");
  return { chatId, deviceId, bearer };
};

const rand = () => crypto.randomUUID().slice(0, 8);

describe("a machine and machine sizes", () => {
  it("starts a delegate on its own size or smaller, never bigger", async () => {
    const u: TestUser = { ...newUser("dg"), orgId: "org1" };
    const main = await readySession(u);
    const bearer = `Bearer ${await runnerToken(u, main.deviceId, main.key)}`;
    const start = (machine: string) =>
      call("POST", `/cloud/${u.orgId}/sessions`, bearer, { chatId: `child-${rand()}`, parentChatId: main.chatId, machine });
    const bigger = await start("large");
    expect(bigger.status).toBe(403);
    expect(await bigger.json()).toMatchObject({ error: "machine_too_big", machine: "default" });
    expect((await start("huge")).status).toBe(400);
    const smaller = await start("small");
    expect(smaller.status, await smaller.clone().text()).toBe(200);
    expect(await smaller.json()).toMatchObject({ machine: "small" });
  });

  it("caps a delegate that omits its size at the parent's size when the account default is larger", async () => {
    const u: TestUser = { ...newUser("dg-cap"), orgId: "org1" };
    const { spaceId } = await enableCloud(u);
    const setDefault = await call("PUT", `/cloud/${u.orgId}/machine`, userBearer(u), { machine: "large" });
    expect(setDefault.status, await setDefault.clone().text()).toBe(200);

    // Start the parent chat explicitly on a smaller machine than the account default.
    const parentChatId = `parent-${rand()}`;
    const createdParent = await call("POST", `/cloud/${u.orgId}/sessions`, userBearer(u), {
      chatId: parentChatId,
      spaceId,
      repo: { fullName: "acme/app", cloneUrl: "https://github.com/acme/app.git", defaultBranch: "main" },
      machine: "small"
    });
    expect(createdParent.status, await createdParent.clone().text()).toBe(200);
    const { deviceId: parentDeviceId } = (await createdParent.json()) as { deviceId: string };
    const parentKey = await runnerKey();
    expect((await enroll(u, parentDeviceId, await enrollCodeFor(parentDeviceId), parentKey.publicKey)).status).toBe(200);
    await waitForSession(u, parentChatId, "ready");
    const parentBearer = `Bearer ${await runnerToken(u, parentDeviceId, parentKey)}`;

    // Omit `machine` when starting a delegate: must be capped at the parent's "small", not account default "large".
    const childChatId = `child-${rand()}`;
    const started = await call("POST", `/cloud/${u.orgId}/sessions`, parentBearer, {
      chatId: childChatId,
      parentChatId,
      config: { harness: "codex" }
    });
    expect(started.status, await started.clone().text()).toBe(200);
    expect(await started.json()).toMatchObject({ machine: "small" });
    expect(await session(u, childChatId)).toMatchObject({ machine: "small" });
  });

  it("can wake its delegate, but never chooses the size it wakes on", async () => {
    const u: TestUser = { ...newUser("dg"), orgId: "org1" };
    const main = await readySession(u);
    const bearer = `Bearer ${await runnerToken(u, main.deviceId, main.key)}`;
    const child = await readyChild(u, bearer, main.chatId);
    const sized = await call("POST", `/cloud/${u.orgId}/sessions/${child.chatId}/wake`, bearer, { machine: "xlarge" });
    expect(sized.status).toBe(403);
    expect((await call("POST", `/cloud/${u.orgId}/sessions/${child.chatId}/wake`, bearer, {})).status).toBe(200);
  });

  it("allows an idempotent retry of an existing delegate after the parent shrinks, while capping new delegates", async () => {
    const u: TestUser = { ...newUser("dg-retry"), orgId: "org1" };
    const main = await readySession(u);
    const bearer = `Bearer ${await runnerToken(u, main.deviceId, main.key)}`;
    const childChatId = `child-${rand()}`;
    const first = await call("POST", `/cloud/${u.orgId}/sessions`, bearer, {
      chatId: childChatId,
      parentChatId: main.chatId,
      machine: "default",
      config: { harness: "codex" }
    });
    expect(first.status, await first.clone().text()).toBe(200);
    const firstBody = (await first.json()) as { deviceId: string; machine: string };
    expect(firstBody.machine).toBe("default");

    // Sleep the parent and wake it on a smaller machine ("small").
    const slept = await call("POST", `/cloud/${u.orgId}/sessions/${main.chatId}/sleep`, userBearer(u), {});
    expect(slept.status, await slept.clone().text()).toBe(200);
    await waitForSession(u, main.chatId, "sleeping");
    const resized = await call("POST", `/cloud/${u.orgId}/sessions/${main.chatId}/wake`, userBearer(u), {
      machine: "small"
    });
    expect(resized.status, await resized.clone().text()).toBe(200);
    await expect.poll(async () => (await session(u, main.chatId))?.machine).toBe("small");
    const refreshedBearer = `Bearer ${await runnerToken(u, main.deviceId, main.key)}`;
    await waitForSession(u, main.chatId, "ready");
    expect(await session(u, main.chatId)).toMatchObject({ machine: "small" });

    // Repeating the same child creation request with the original machine size succeeds idempotently.
    const retry = await call("POST", `/cloud/${u.orgId}/sessions`, refreshedBearer, {
      chatId: childChatId,
      parentChatId: main.chatId,
      machine: "default",
      config: { harness: "codex" }
    });
    expect(retry.status, await retry.clone().text()).toBe(200);
    expect(await retry.json()).toMatchObject({ deviceId: firstBody.deviceId, machine: "default" });

    // A brand-new delegate requesting the larger size is still rejected against the shrunk parent.
    const newer = await call("POST", `/cloud/${u.orgId}/sessions`, refreshedBearer, {
      chatId: `child-${rand()}`,
      parentChatId: main.chatId,
      machine: "default",
      config: { harness: "codex" }
    });
    expect(newer.status).toBe(403);
    expect(await newer.json()).toMatchObject({ error: "machine_too_big", machine: "small" });
  });
});
let clock = 0;
const upsert = (kind: string, id: string, set: Op["set"], device: string): Op => ({
  kind,
  id,
  op: "upsert",
  set,
  hlc: encodeHlc(Date.now(), clock++, device)
});

type WireRow = { kind: string; id: string; deleted: boolean; fields: Record<string, unknown> };
const rows = async (bearer: string) =>
  ((await (await call("GET", "/registry/org1/rows", bearer)).json()) as { rows: WireRow[] }).rows;
const find = (list: WireRow[], kind: string, id: string) => list.find((r) => r.kind === kind && r.id === id && !r.deleted);

const world = async () => {
  const u: TestUser = { ...newUser("dg"), orgId: "org1" };
  const user = userBearer(u);
  const main = await readySession(u);
  const other = await readySession(u, undefined, { accountDeviceId: main.accountDeviceId, spaceId: main.spaceId });
  const push = await call("POST", "/registry/org1/push?device=laptop", user, {
    batch: `b-${rand()}`,
    ops: [
      upsert("chats", main.chatId, { deviceId: main.deviceId, spaceId: main.spaceId, title: "main" }, "laptop"),
      upsert("chats", other.chatId, { deviceId: other.deviceId, spaceId: other.spaceId, title: "other main" }, "laptop")
    ]
  });
  expect(push.status, await push.clone().text()).toBe(200);
  const slept = await call("POST", `/cloud/${u.orgId}/sessions/${other.chatId}/sleep`, user, {});
  expect(slept.status, await slept.clone().text()).toBe(200);
  await waitForSession(u, other.chatId, "sleeping");
  const runner = `Bearer ${await runnerToken(u, main.deviceId, main.key)}`;
  return { u, user, main, other, runner };
};

const startChild = (u: TestUser, runner: string, chatId: string, parentChatId: string, body: Record<string, unknown> = {}) =>
  call("POST", `/cloud/${u.orgId}/sessions`, runner, { chatId, parentChatId, config: { harness: "codex" }, ...body });

describe("Cloud delegates", () => {
  it("a delegate never takes an existing or deleted chat's id", async () => {
    const { u, user, main, other, runner } = await world();
    const laptopChat = `laptop-${rand()}`;
    const gone = `gone-${rand()}`;
    const push = await call("POST", "/registry/org1/push?device=laptop", user, {
      batch: `b-${rand()}`,
      ops: [
        upsert("chats", laptopChat, { deviceId: "laptop", spaceId: main.spaceId, title: "on the laptop" }, "laptop"),
        upsert("chats", gone, { deviceId: "laptop", spaceId: main.spaceId, title: "deleted" }, "laptop")
      ]
    });
    expect(push.status, await push.clone().text()).toBe(200);
    const del = await call("POST", "/registry/org1/push?device=laptop", user, {
      batch: `b-${rand()}`,
      ops: [{ kind: "chats", id: gone, op: "delete", hlc: encodeHlc(Date.now(), clock++, "laptop") }]
    });
    expect(del.status, await del.clone().text()).toBe(200);
    for (const taken of [laptopChat, gone, other.chatId]) {
      expect((await startChild(u, runner, taken, main.chatId)).status, taken).toBe(409);
    }
    const after = await rows(user);
    expect(find(after, "chats", laptopChat)?.fields.deviceId).toBe("laptop");
    expect(find(after, "chats", gone)).toBeUndefined();
  });

  it("a main chat's machine starts a child on a machine of its own, with its chat row", async () => {
    const { u, user, main, runner } = await world();
    const child = `child-${rand()}`;
    const started = await startChild(u, runner, child, main.chatId);
    expect(started.status, await started.clone().text()).toBe(200);
    const { deviceId } = (await started.json()) as { deviceId: string };
    expect(deviceId).not.toBe(main.deviceId);

    const row = find(await rows(user), "chats", child)!;
    expect(row.fields).toMatchObject({
      deviceId,
      parentChatId: main.chatId,
      childKind: "subagent",
      spaceId: main.spaceId,
      roomGen: 2,
      archived: false,
      config: { harness: "codex" }
    });
    const again = await startChild(u, runner, child, main.chatId);
    expect(((await again.json()) as { deviceId: string }).deviceId).toBe(deviceId);

    expect((await startChild(u, runner, `bad-kind-${rand()}`, main.chatId, { childKind: "bogus" })).status).toBe(400);
    expect((await call("DELETE", `/cloud/${u.orgId}/sessions/${child}`, runner)).status).toBe(200);
    const side = `side-${rand()}`;
    const startedSide = await startChild(u, runner, side, main.chatId, { childKind: "side" });
    expect(startedSide.status, await startedSide.clone().text()).toBe(200);
    expect(find(await rows(user), "chats", side)?.fields.childKind).toBe("side");
  });

  it("sees and reaches its children and every other chat, but hosts only its own room", async () => {
    const { u, main, other, runner } = await world();
    const child = `child-${rand()}`;
    const { deviceId } = (await (await startChild(u, runner, child, main.chatId)).json()) as { deviceId: string };

    const seen = await rows(runner);
    expect(find(seen, "chats", child)).toBeDefined();
    expect(find(seen, "chats", main.chatId)).toBeDefined();
    expect(find(seen, "chats", other.chatId)).toBeDefined();

    expect((await call("GET", `/chat2/${child}/stats`, runner)).status).toBe(200);
    expect((await call("GET", `/chat2/${other.chatId}/stats`, runner)).status).toBe(200);
    for (const device of [deviceId, other.deviceId]) {
      const link = await call("GET", `/device/${device}/ws?role=client`, runner, undefined, { upgrade: "websocket" });
      expect(link.status, device).toBe(101);
      link.webSocket!.accept();
      link.webSocket!.close();
    }
    expect((await call("GET", `/device/${deviceId}/ws?role=host`, runner, undefined, { upgrade: "websocket" })).status).toBe(403);
    expect((await call("GET", `/device/${other.deviceId}/ws?role=host`, runner, undefined, { upgrade: "websocket" })).status).toBe(403);
  });

  it("manages its children's machines, and only theirs", async () => {
    const { u, main, other, runner } = await world();
    const child = `child-${rand()}`;
    expect((await startChild(u, runner, child, main.chatId)).status).toBe(200);
    expect((await call("POST", `/cloud/${u.orgId}/sessions/${child}/sleep`, runner, {})).status).toBe(200);
    expect((await call("POST", `/cloud/${u.orgId}/sessions/${other.chatId}/sleep`, runner, {})).status).toBe(403);
    expect((await call("DELETE", `/cloud/${u.orgId}/sessions/${other.chatId}`, runner)).status).toBe(403);
    expect((await call("DELETE", `/cloud/${u.orgId}/sessions/${main.chatId}`, runner)).status).toBe(403);
    expect((await call("DELETE", `/cloud/${u.orgId}/sessions/${child}`, runner)).status).toBe(200);
    expect((await call("GET", `/cloud/${u.orgId}/sessions`, runner)).status).toBe(403);
    expect((await call("DELETE", `/cloud/${u.orgId}`, runner)).status).toBe(403);
  });

  it("starts children only for the chat it hosts, and children start none", async () => {
    const { u, main, other, runner } = await world();
    expect((await startChild(u, runner, `x-${rand()}`, other.chatId)).status).toBe(403);
    const asUser = await call("POST", `/cloud/${u.orgId}/sessions`, runner, {
      chatId: `x-${rand()}`,
      spaceId: main.spaceId,
      repo: { fullName: "someone/else", cloneUrl: "https://github.com/someone/else.git", defaultBranch: "main" }
    });
    expect(asUser.status).toBe(403);
    expect((await startChild(u, runner, `x-${rand()}`, main.chatId, { config: { harness: "cursor" } })).status).toBe(400);

    const child = `child-${rand()}`;
    const { deviceId } = (await (await startChild(u, runner, child, main.chatId)).json()) as { deviceId: string };
    const key = await runnerKey();
    expect((await enroll(u, deviceId, await enrollCodeFor(deviceId), key.publicKey)).status).toBe(200);
    const childRunner = `Bearer ${await runnerToken(u, deviceId, key)}`;
    const grandchild = await startChild(u, childRunner, `g-${rand()}`, child);
    expect(grandchild.status).toBe(403);
    expect(await grandchild.json()).toMatchObject({ error: "too_deep" });
  });

  it("wakes a sleeping Cloud chat when it sends to it, as a person's send would", async () => {
    const { u, main, runner } = await world();
    const child = await readyChild(u, runner, main.chatId);
    expect((await call("POST", `/cloud/${u.orgId}/sessions/${child.chatId}/sleep`, runner, {})).status).toBe(200);
    await waitForSession(u, child.chatId, "sleeping");
    expect((await call("POST", `/device/${child.deviceId}/nudge`, runner, { chatId: child.chatId })).status).toBe(200);
    await waitForSession(u, child.chatId, "starting");
  });

  it("wakes another of the person's sleeping Cloud chats it sends to, not only its children", async () => {
    const { u, other, runner } = await world();
    expect((await session(u, other.chatId))?.state).toBe("sleeping");
    expect((await call("POST", `/device/${other.deviceId}/nudge`, runner, { chatId: other.chatId })).status).toBe(200);
    await waitForSession(u, other.chatId, "starting");
  });

  it("wakes its sleeping parent once it stops working: finished, or waiting on an answer", async () => {
    const { u, user, main, runner } = await world();
    const child = await readyChild(u, runner, main.chatId);
    const state = async () => (await session(u, main.chatId))?.state;
    const beat = (body: Record<string, number>) =>
      call("POST", "/runner/heartbeat", child.bearer, { activeRuns: 0, clients: 0, ...body });
    expect((await beat({ activeRuns: 1 })).status).toBe(200);
    expect((await call("POST", `/cloud/${u.orgId}/sessions/${main.chatId}/sleep`, user, {})).status).toBe(200);
    await waitForSession(u, main.chatId, "sleeping");
    expect((await beat({ activeRuns: 1 })).status).toBe(200);
    await new Promise((r) => setTimeout(r, 200));
    expect(await state()).toBe("sleeping");
    expect((await beat({ activeRuns: 1, waitingRuns: 1 })).status).toBe(200);
    await waitForSession(u, main.chatId, "starting");
  });

  it("a delegate's GitHub grant names its parent's machine; a main chat's names none, and no body can", async () => {
    const { u, main, runner } = await world();
    const github = { provider: "github", ts: Date.now(), sig: "c2ln", repo: "acme/app" };
    const lastGrant = async () => (await env.VAULT.calls()).filter((c) => c.method === "grant").at(-1)!.args[1];

    const asMain = { ...github, deviceId: main.deviceId };
    expect((await call("POST", "/vault/org1/grant", runner, { ...asMain, inheritFrom: "cloud-other" })).status).toBe(200);
    expect(await lastGrant()).toEqual(asMain);

    const { deviceId } = (await (await startChild(u, runner, `child-${rand()}`, main.chatId)).json()) as { deviceId: string };
    const key = await runnerKey();
    expect((await enroll(u, deviceId, await enrollCodeFor(deviceId), key.publicKey)).status).toBe(200);
    const childRunner = `Bearer ${await runnerToken(u, deviceId, key)}`;
    const asChild = { ...github, deviceId };
    expect((await call("POST", "/vault/org1/grant", childRunner, { ...asChild, inheritFrom: "cloud-other" })).status).toBe(200);
    expect(await lastGrant()).toEqual({ ...asChild, inheritFrom: main.deviceId });
    expect((await call("POST", "/vault/org1/grant", childRunner, { ...asChild, repo: "acme/other" })).status).toBe(403);

    const codex = { provider: "codex", deviceId, ts: Date.now(), sig: "c2ln" };
    expect((await call("POST", "/vault/org1/grant", childRunner, codex)).status).toBe(200);
    expect(await lastGrant()).toEqual(codex);
  });
});
