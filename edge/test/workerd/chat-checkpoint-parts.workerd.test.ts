import { env, runDurableObjectAlarm, runInDurableObject } from "cloudflare:test";
import { expect, it } from "vitest";
import { appendRow, getMeta, logStats, setMeta } from "../../src/chat-log";
import { AUTH_USER_HEADER } from "../../src/env";
import { MAX_CHECKPOINT_BYTES, MAX_CHECKPOINT_PART_BYTES } from "../../src/chat-room";

const user = { [AUTH_USER_HEADER]: "user" };

const byteAt = (i: number): number => (i * 31 + (i >>> 16)) & 0xff;
const slice = (from: number, to: number): Uint8Array => {
  const bytes = new Uint8Array(to - from);
  for (let i = from; i < to; i++) bytes[i - from] = byteAt(i);
  return bytes;
};

const sendInParts = async (stub: DurableObjectStub, size: number): Promise<number[]> => {
  const statuses: number[] = [];
  for (let offset = 0; offset < size; offset += MAX_CHECKPOINT_PART_BYTES) {
    const part = slice(offset, Math.min(offset + MAX_CHECKPOINT_PART_BYTES, size));
    const res = await stub.fetch(`https://chat/checkpoint-part?offset=${offset}`, { method: "POST", headers: user, body: part });
    statuses.push(res.status);
    await res.arrayBuffer();
  }
  return statuses;
};

const check = async (res: Response, from: number): Promise<{ length: number; wrongAt: number }> => {
  const reader = res.body!.getReader();
  let at = from;
  let wrongAt = -1;
  for (;;) {
    const { done, value } = await reader.read();
    if (done) break;
    for (let i = 0; i < value.length && wrongAt < 0; i++) if (value[i] !== byteAt(at + i)) wrongAt = at + i;
    at += value.length;
  }
  return { length: at - from, wrongAt };
};

it("takes a checkpoint past one request's cap in parts, and serves it whole and from a range", async () => {
  const stub = env.CHAT_ROOMS.get(env.CHAT_ROOMS.idFromName("parts-checkpoint"));
  await runInDurableObject(stub, (_instance, state) => {
    for (let i = 1; i <= 3; i++) appendRow(state.storage.sql, "host", `row-${i}`, new Uint8Array([i]), 0);
  });
  const size = MAX_CHECKPOINT_BYTES + 3 * 1024 * 1024 + 12345;
  expect(new Set(await sendInParts(stub, size))).toEqual(new Set([200]));
  const commit = await stub.fetch(`https://chat/checkpoint?seqCovered=2&staged=${size}`, {
    method: "POST", headers: { ...user, "x-chat2-frontier": "AQ==" }
  });
  expect(commit.status).toBe(200);
  expect(await commit.json()).toMatchObject({ ok: true, seqFloor: 2, pruned: 2 });
  const stats = await runInDurableObject(stub, (_instance, state) => logStats(state.storage.sql));
  expect(stats.checkpointSeq).toBe(2);
  expect(stats.checkpointSize).toBe(size);
  expect(stats.rowCount).toBe(1);
  const read = await stub.fetch("https://chat/checkpoint", { headers: user });
  expect(read.status).toBe(200);
  expect(read.headers.get("content-length")).toBe(String(size));
  const etag = read.headers.get("etag")!;
  expect(await check(read, 0)).toEqual({ length: size, wrongAt: -1 });
  const at = 5_000_001;
  const resumed = await stub.fetch("https://chat/checkpoint", {
    headers: { ...user, range: `bytes=${at}-`, "if-range": etag }
  });
  expect(resumed.status).toBe(206);
  expect(resumed.headers.get("content-range")).toBe(`bytes ${at}-${size - 1}/${size}`);
  expect(await check(resumed, at)).toEqual({ length: size - at, wrongAt: -1 });
});

it("keeps a checkpoint sent in parts whole: out of order, cut short or too large is refused", async () => {
  const stub = env.CHAT_ROOMS.get(env.CHAT_ROOMS.idFromName("parts-guards"));
  await runInDurableObject(stub, (_instance, state) => {
    appendRow(state.storage.sql, "host", "row-1", new Uint8Array([1]), 0);
  });
  const post = async (path: string, body?: Uint8Array) => {
    const res = await stub.fetch(`https://chat${path}`, { method: "POST", headers: { ...user, "x-chat2-frontier": "AQ==" }, body });
    const out = { status: res.status, body: await res.json() as Record<string, unknown> };
    return out;
  };
  expect((await post("/checkpoint-part?offset=0", new Uint8Array(10).fill(1))).status).toBe(200);
  expect(await post("/checkpoint-part?offset=4", new Uint8Array(10))).toEqual({ status: 409, body: { error: "offset", staged: 10 } });
  expect(await post("/checkpoint?seqCovered=1&staged=20")).toEqual({ status: 409, body: { error: "incomplete" } });
  expect((await post("/checkpoint-part?offset=0", new Uint8Array(4).fill(2))).status).toBe(200);
  expect((await post("/checkpoint?seqCovered=1&staged=4")).status).toBe(200);
  const read = await stub.fetch("https://chat/checkpoint", { headers: user });
  expect(new Uint8Array(await read.arrayBuffer())).toEqual(new Uint8Array(4).fill(2));
  expect(await post("/checkpoint?seqCovered=1&staged=4")).toEqual({ status: 409, body: { error: "empty" } });
  expect((await post("/checkpoint-part?offset=0", new Uint8Array(MAX_CHECKPOINT_PART_BYTES + 1))).status).toBe(413);
});

// (Moves a few large checkpoints through R2: over 30 s on a busy CI runner.)
it("backs a large checkpoint up as an object of its own, streamed", async () => {
  const stub = env.CHAT_ROOMS.get(env.CHAT_ROOMS.idFromName("parts-backup"));
  await runInDurableObject(stub, (_instance, state) => {
    appendRow(state.storage.sql, "host", "row-1", new Uint8Array([1]), 0);
    appendRow(state.storage.sql, "host", "row-2", new Uint8Array([2]), 0);
  });
  const size = MAX_CHECKPOINT_PART_BYTES * 2 + 77;
  await sendInParts(stub, size);
  const commit = await stub.fetch(`https://chat/checkpoint?seqCovered=1&staged=${size}`, {
    method: "POST", headers: { ...user, "x-chat2-frontier": "AQ==" }
  });
  expect(commit.status).toBe(200);
  await commit.arrayBuffer();
  const id = await runInDurableObject(stub, async (instance, state) => {
    await (instance as unknown as { backup(): Promise<void> }).backup();
    return state.id.toString();
  });
  const latest = await env.BLOBS.get(`backup/chat2/${id}/latest.json`);
  const json = (await latest!.json()) as Record<string, unknown>;
  expect(json.checkpoint).toBeNull();
  const obj1Key = json.checkpointObject as string;
  expect(obj1Key).toMatch(new RegExp(`^backup/chat2/${id}/checkpoint-[^/]+\\.bin$`));
  expect(json.checkpointSize).toBe(size);
  const object = await env.BLOBS.get(obj1Key);
  expect(await check(new Response(object!.body), 0)).toEqual({ length: size, wrongAt: -1 });

  await runInDurableObject(stub, async (instance, state) => {
    appendRow(state.storage.sql, "host", "row-3", new Uint8Array([3]), 0);
    setMeta(state.storage.sql, "backupDirty", "1");
    await (instance as unknown as { backup(): Promise<void> }).backup();
  });
  const latestRowsOnly = await env.BLOBS.get(`backup/chat2/${id}/latest.json`);
  const jsonRowsOnly = (await latestRowsOnly!.json()) as Record<string, unknown>;
  expect(jsonRowsOnly.checkpointObject).toBe(obj1Key);
  expect(await env.BLOBS.get(obj1Key)).not.toBeNull();

  const size2 = MAX_CHECKPOINT_PART_BYTES + 512;
  const rev2Bytes = new Uint8Array(size2).fill(0x7a);
  const rev2Commit = await stub.fetch(`https://chat/checkpoint?seqCovered=1`, {
    method: "POST",
    headers: { ...user, "x-chat2-frontier": "AgEUAgY=" },
    body: rev2Bytes
  });
  expect(rev2Commit.status).toBe(200);
  await rev2Commit.arrayBuffer();
  await runInDurableObject(stub, async (instance) => {
    await (instance as unknown as { backup(): Promise<void> }).backup();
  });
  const latest2 = await env.BLOBS.get(`backup/chat2/${id}/latest.json`);
  const json2 = (await latest2!.json()) as Record<string, unknown>;
  const obj2Key = json2.checkpointObject as string;
  expect(obj2Key).toMatch(new RegExp(`^backup/chat2/${id}/checkpoint-[^/]+\\.bin$`));
  expect(obj2Key).not.toBe(obj1Key);
  expect(json2.checkpointSize).toBe(size2);
  expect(await env.BLOBS.get(obj1Key)).toBeNull();
  const object2 = await env.BLOBS.get(obj2Key);
  expect(new Uint8Array(await object2!.arrayBuffer())).toEqual(rev2Bytes);
}, 120_000);

it("isolates interleaved multipart uploads by upload id and drops stale staged blobs", async () => {
  const stub = env.CHAT_ROOMS.get(env.CHAT_ROOMS.idFromName("parts-isolated"));
  await runInDurableObject(stub, (_instance, state) => {
    appendRow(state.storage.sql, "host", "row-1", new Uint8Array([1]), 0);
  });
  const postPart = async (offset: number, upload: string, bytes: Uint8Array) => {
    const res = await stub.fetch(
      `https://chat/checkpoint-upload-part?offset=${offset}&upload=${encodeURIComponent(upload)}`,
      { method: "POST", headers: user, body: bytes }
    );
    return { status: res.status, body: (await res.json()) as Record<string, unknown> };
  };
  const commit = async (upload: string, staged: number, frontier: string) => {
    const res = await stub.fetch(
      `https://chat/checkpoint-upload-commit?seqCovered=1&staged=${staged}&upload=${encodeURIComponent(upload)}`,
      { method: "POST", headers: { ...user, "x-chat2-frontier": frontier } }
    );
    return { status: res.status, body: (await res.json()) as Record<string, unknown> };
  };

  expect(
    (
      await stub.fetch("https://chat/checkpoint-upload-part?offset=0", {
        method: "POST",
        headers: user,
        body: new Uint8Array(4)
      })
    ).status
  ).toBe(400);
  expect(
    (
      await stub.fetch("https://chat/checkpoint-upload-commit?seqCovered=1&staged=4", {
        method: "POST",
        headers: { ...user, "x-chat2-frontier": "AQEU" }
      })
    ).status
  ).toBe(400);

  expect((await postPart(0, "bad/id", new Uint8Array(4))).status).toBe(400);
  expect(await postPart(0, "upload-a", new Uint8Array(8).fill(0xaa))).toEqual({
    status: 200,
    body: { ok: true, staged: 8, upload: "upload-a" }
  });
  expect(await postPart(0, "upload-b", new Uint8Array(8).fill(0xbb))).toEqual({
    status: 200,
    body: { ok: true, staged: 8, upload: "upload-b" }
  });
  expect(await postPart(8, "upload-a", new Uint8Array(8).fill(0xac))).toEqual({
    status: 200,
    body: { ok: true, staged: 16, upload: "upload-a" }
  });
  expect(await postPart(8, "upload-b", new Uint8Array(8).fill(0xbd))).toEqual({
    status: 200,
    body: { ok: true, staged: 16, upload: "upload-b" }
  });

  expect((await commit("upload-a", 16, "AQEU")).status).toBe(200);
  const expectedA = new Uint8Array(16);
  expectedA.fill(0xaa, 0, 8);
  expectedA.fill(0xac, 8, 16);
  const readAfterA = await stub.fetch("https://chat/checkpoint", { headers: user });
  expect(new Uint8Array(await readAfterA.arrayBuffer())).toEqual(expectedA);

  expect(await commit("upload-b", 16, "AQIG")).toEqual({ status: 409, body: { error: "stale" } });
  const readAfterB = await stub.fetch("https://chat/checkpoint", { headers: user });
  expect(new Uint8Array(await readAfterB.arrayBuffer())).toEqual(expectedA);

  const leftover = await runInDurableObject(stub, (_instance, state) => [
    ...state.storage.sql.exec("SELECT name FROM blobs WHERE name LIKE 'checkpoint-upload:%'")
  ]);
  expect(leftover).toEqual([]);

  const legacyStage = await stub.fetch("https://chat/checkpoint-part?offset=0", {
    method: "POST",
    headers: user,
    body: new Uint8Array(12).fill(0x5a)
  });
  expect(legacyStage.status).toBe(200);
  await legacyStage.arrayBuffer();
  const staleLegacyCommit = await stub.fetch("https://chat/checkpoint?seqCovered=1&staged=12", {
    method: "POST",
    headers: { ...user, "x-chat2-frontier": "AQIG" }
  });
  expect(staleLegacyCommit.status).toBe(409);
  await staleLegacyCommit.arrayBuffer();
  const legacyNextPart = await stub.fetch("https://chat/checkpoint-part?offset=12", {
    method: "POST",
    headers: user,
    body: new Uint8Array(4).fill(0x5b)
  });
  expect(legacyNextPart.status).toBe(200);
  await legacyNextPart.arrayBuffer();
});

it("expires abandoned multipart uploads via alarm without further upload traffic", async () => {
  const stub = env.CHAT_ROOMS.get(env.CHAT_ROOMS.idFromName("parts-alarm-expiry"));
  const r1 = await stub.fetch("https://chat/checkpoint-part?offset=0&upload=abandoned-1", {
    method: "POST",
    headers: user,
    body: new Uint8Array(16).fill(1)
  });
  expect(r1.status).toBe(200);
  await r1.arrayBuffer();
  const r2 = await stub.fetch("https://chat/checkpoint-part?offset=0&upload=abandoned-2", {
    method: "POST",
    headers: user,
    body: new Uint8Array(16).fill(2)
  });
  expect(r2.status).toBe(200);
  await r2.arrayBuffer();

  const alarmBefore = await runInDurableObject(stub, (_instance, state) => state.storage.getAlarm());
  expect(alarmBefore).not.toBeNull();

  await runInDurableObject(stub, (_instance, state) => {
    const expired = Date.now() - 20 * 60_000;
    setMeta(
      state.storage.sql,
      "stagedUploads",
      JSON.stringify({
        "checkpoint-upload:abandoned-1": expired,
        "checkpoint-upload:abandoned-2": expired
      })
    );
  });

  await runDurableObjectAlarm(stub);

  const after = await runInDurableObject(stub, async (_instance, state) => ({
    blobs: [...state.storage.sql.exec("SELECT name FROM blobs WHERE name LIKE 'checkpoint-upload:%'")],
    meta: getMeta(state.storage.sql, "stagedUploads"),
    alarm: await state.storage.getAlarm()
  }));
  expect(after.blobs).toEqual([]);
  expect(after.meta).toBeUndefined();
  expect(after.alarm).toBeNull();
});
