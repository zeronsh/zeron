import { env, runInDurableObject } from "cloudflare:test";
import { expect, it } from "vitest";
import { CHUNK_BYTES, createBlobStore } from "../../src/blobs";
import { appendRow, CHECKPOINT_BLOB, FRONTIER_BLOB, getMeta, logStats, setMeta } from "../../src/chat-log";
import { AUTH_USER_HEADER } from "../../src/env";
import { MAX_CHECKPOINT_BYTES } from "../../src/chat-room";

it("accepts a 21 MiB checkpoint through the production route and advances the floor", async () => {
  const stub = env.CHAT_ROOMS.get(env.CHAT_ROOMS.idFromName("whale-checkpoint"));
  await runInDurableObject(stub, (_instance, state) => {
    appendRow(state.storage.sql, "host", "row-1", new Uint8Array([1]), 0);
  });
  const bytes = new Uint8Array(21 * 1024 * 1024).fill(37);
  const response = await stub.fetch("https://chat/checkpoint?seqCovered=1", {
    method: "POST",
    headers: { [AUTH_USER_HEADER]: "user", "x-chat2-frontier": "AQ==" },
    body: bytes
  });
  expect(response.status).toBe(200);
  await response.arrayBuffer();
  const stats = await runInDurableObject(stub, (_instance, state) => logStats(state.storage.sql));
  expect(stats.checkpointSeq).toBe(1);
  expect(stats.checkpointSize).toBe(bytes.length);
  expect(stats.rowCount).toBe(0);
  const initial = await stub.fetch("https://chat/checkpoint", {
    headers: { [AUTH_USER_HEADER]: "user" }
  });
  expect(initial.status).toBe(200);
  const etag = initial.headers.get("etag")!;
  await initial.arrayBuffer();
  const resumed = await stub.fetch("https://chat/checkpoint", {
    headers: { [AUTH_USER_HEADER]: "user", range: `bytes=${bytes.length - 1024}-`, "if-range": etag }
  });
  expect(resumed.status).toBe(206);
  expect(new Uint8Array(await resumed.arrayBuffer())).toEqual(new Uint8Array(1024).fill(37));
});

it("retains a finite checkpoint upload cap", async () => {
  const stub = env.CHAT_ROOMS.get(env.CHAT_ROOMS.idFromName("oversize-checkpoint"));
  const response = await stub.fetch("https://chat/checkpoint?seqCovered=0", {
    method: "POST", headers: { [AUTH_USER_HEADER]: "user" },
    body: new Uint8Array(MAX_CHECKPOINT_BYTES + 1)
  });
  expect(response.status).toBe(413);
  await response.arrayBuffer();
});

it("rotates checkpoint ETag at the same sequence and enforces If-Range on resume", async () => {
  const stub = env.CHAT_ROOMS.get(env.CHAT_ROOMS.idFromName("same-seq-if-range"));
  await runInDurableObject(stub, (_instance, state) => {
    appendRow(state.storage.sql, "host", "row-1", new Uint8Array([1]), 0);
  });
  const firstBody = new Uint8Array(64).fill(0x11);
  const firstPost = await stub.fetch("https://chat/checkpoint?seqCovered=1", {
    method: "POST",
    headers: { [AUTH_USER_HEADER]: "user", "x-chat2-frontier": "AQEU" },
    body: firstBody
  });
  expect(firstPost.status).toBe(200);
  await firstPost.arrayBuffer();

  const firstGet = await stub.fetch("https://chat/checkpoint", {
    headers: { [AUTH_USER_HEADER]: "user" }
  });
  expect(firstGet.status).toBe(200);
  const etag1 = firstGet.headers.get("etag");
  expect(etag1).toBeTruthy();
  await firstGet.arrayBuffer();

  const bareUnchanged = await stub.fetch("https://chat/checkpoint", {
    headers: { [AUTH_USER_HEADER]: "user", range: "bytes=32-" }
  });
  expect(bareUnchanged.status).toBe(206);
  expect(new Uint8Array(await bareUnchanged.arrayBuffer())).toEqual(firstBody.subarray(32));

  const secondBody = new Uint8Array(96).fill(0x22);
  const secondPost = await stub.fetch("https://chat/checkpoint?seqCovered=1", {
    method: "POST",
    headers: { [AUTH_USER_HEADER]: "user", "x-chat2-frontier": "AgEUAgY=" },
    body: secondBody
  });
  expect(secondPost.status).toBe(200);
  await secondPost.arrayBuffer();

  const staleResume = await stub.fetch("https://chat/checkpoint", {
    headers: { [AUTH_USER_HEADER]: "user", range: "bytes=32-", "if-range": etag1! }
  });
  expect(staleResume.status).toBe(200);
  const etag2 = staleResume.headers.get("etag");
  expect(etag2).toBeTruthy();
  expect(etag2).not.toBe(etag1);
  expect(new Uint8Array(await staleResume.arrayBuffer())).toEqual(secondBody);

  const bareResume = await stub.fetch("https://chat/checkpoint", {
    headers: { [AUTH_USER_HEADER]: "user", range: "bytes=32-" }
  });
  expect(bareResume.status).toBe(200);
  expect(bareResume.headers.get("etag")).toBe(etag2);
  expect(new Uint8Array(await bareResume.arrayBuffer())).toEqual(secondBody);

  const matchingResume = await stub.fetch("https://chat/checkpoint", {
    headers: { [AUTH_USER_HEADER]: "user", range: "bytes=32-", "if-range": etag2! }
  });
  expect(matchingResume.status).toBe(206);
  expect(matchingResume.headers.get("etag")).toBe(etag2);
  expect(new Uint8Array(await matchingResume.arrayBuffer())).toEqual(secondBody.subarray(32));
});

it("aborts an open multi-chunk checkpoint stream if replaced mid-read", async () => {
  const stub = env.CHAT_ROOMS.get(env.CHAT_ROOMS.idFromName("mid-stream-replace"));
  await runInDurableObject(stub, (_instance, state) => {
    appendRow(state.storage.sql, "host", "row-1", new Uint8Array([1]), 0);
  });
  const size = CHUNK_BYTES * 2 + 128;
  const firstPost = await stub.fetch("https://chat/checkpoint?seqCovered=1", {
    method: "POST",
    headers: { [AUTH_USER_HEADER]: "user", "x-chat2-frontier": "AQEU" },
    body: new Uint8Array(size).fill(0x33)
  });
  expect(firstPost.status).toBe(200);
  await firstPost.arrayBuffer();

  const res = await stub.fetch("https://chat/checkpoint", {
    headers: { [AUTH_USER_HEADER]: "user" }
  });
  expect(res.status).toBe(200);
  const reader = res.body!.getReader();
  const firstChunk = await reader.read();
  expect(firstChunk.done).toBe(false);
  expect(firstChunk.value![0]).toBe(0x33);

  const secondPost = await stub.fetch("https://chat/checkpoint?seqCovered=1", {
    method: "POST",
    headers: { [AUTH_USER_HEADER]: "user", "x-chat2-frontier": "AgEUAgY=" },
    body: new Uint8Array(size).fill(0x44)
  });
  expect(secondPost.status).toBe(200);
  await secondPost.arrayBuffer();

  let failed = false;
  try {
    for (;;) {
      const next = await reader.read();
      if (next.done) break;
    }
  } catch {
    failed = true;
  }
  expect(failed).toBe(true);
});

it("backs up a same-head recovery checkpoint that advances checkpointRev", async () => {
  const stub = env.CHAT_ROOMS.get(env.CHAT_ROOMS.idFromName("same-head-backup"));
  await runInDurableObject(stub, (_instance, state) => {
    appendRow(state.storage.sql, "host", "row-1", new Uint8Array([1]), 0);
  });
  const firstPost = await stub.fetch("https://chat/checkpoint?seqCovered=1", {
    method: "POST",
    headers: { [AUTH_USER_HEADER]: "user", "x-chat2-frontier": "AQEU" },
    body: new Uint8Array(32).fill(0x55)
  });
  expect(firstPost.status).toBe(200);
  await firstPost.arrayBuffer();

  const id = await runInDurableObject(stub, async (instance, state) => {
    await (instance as unknown as { backup(): Promise<void> }).backup();
    return state.id.toString();
  });
  const snap1 = (await (await env.BLOBS.get(`backup/chat2/${id}/latest.json`))!.json()) as Record<string, unknown>;
  expect(snap1.frontier).toBe("AQEU");

  const secondPost = await stub.fetch("https://chat/checkpoint?seqCovered=1", {
    method: "POST",
    headers: { [AUTH_USER_HEADER]: "user", "x-chat2-frontier": "AgEUAgY=" },
    body: new Uint8Array(48).fill(0x66)
  });
  expect(secondPost.status).toBe(200);
  await secondPost.arrayBuffer();

  const dirtyAfter = await runInDurableObject(stub, async (instance, state) => {
    await (instance as unknown as { backup(): Promise<void> }).backup();
    return getMeta(state.storage.sql, "backupDirty");
  });
  expect(dirtyAfter).toBe("0");
  const snap2 = (await (await env.BLOBS.get(`backup/chat2/${id}/latest.json`))!.json()) as Record<string, unknown>;
  expect(snap2.frontier).toBe("AgEUAgY=");
  expect(snap2.checkpointSize).toBe(48);
});

it("does not reuse checkpoint ETags across a room reset", async () => {
  const stub = env.CHAT_ROOMS.get(env.CHAT_ROOMS.idFromName("reset-etag-uniqueness"));
  const beforeBody = new Uint8Array(64).fill(0x19);
  const firstPost = await stub.fetch("https://chat/checkpoint?seqCovered=0", {
    method: "POST",
    headers: { [AUTH_USER_HEADER]: "user", "x-chat2-frontier": "AQEU" },
    body: beforeBody
  });
  expect(firstPost.status).toBe(200);
  await firstPost.arrayBuffer();

  const beforeGet = await stub.fetch("https://chat/checkpoint", {
    headers: { [AUTH_USER_HEADER]: "user" }
  });
  expect(beforeGet.status).toBe(200);
  const etagBeforeReset = beforeGet.headers.get("etag")!;
  await beforeGet.arrayBuffer();

  const reset = await stub.fetch("https://chat/reset", {
    method: "POST",
    headers: { [AUTH_USER_HEADER]: "user" }
  });
  expect(reset.status).toBe(200);
  await reset.arrayBuffer();

  const afterBody = new Uint8Array(96).fill(0x82);
  const afterPost = await stub.fetch("https://chat/checkpoint?seqCovered=0", {
    method: "POST",
    headers: { [AUTH_USER_HEADER]: "user", "x-chat2-frontier": "AQIG" },
    body: afterBody
  });
  expect(afterPost.status).toBe(200);
  await afterPost.arrayBuffer();

  const resumeWithPreResetEtag = await stub.fetch("https://chat/checkpoint", {
    headers: {
      [AUTH_USER_HEADER]: "user",
      range: "bytes=16-",
      "if-range": etagBeforeReset
    }
  });
  expect(resumeWithPreResetEtag.status).toBe(200);
  const etagAfterReset = resumeWithPreResetEtag.headers.get("etag")!;
  expect(etagAfterReset).not.toBe(etagBeforeReset);
  expect(new Uint8Array(await resumeWithPreResetEtag.arrayBuffer())).toEqual(afterBody);

  const bareResumeAfterReset = await stub.fetch("https://chat/checkpoint", {
    headers: { [AUTH_USER_HEADER]: "user", range: "bytes=16-" }
  });
  expect(bareResumeAfterReset.status).toBe(200);
  expect(new Uint8Array(await bareResumeAfterReset.arrayBuffer())).toEqual(afterBody);
});

it("detects first same-sequence replacement of a pre-upgrade checkpoint without checkpointRev", async () => {
  const stub = env.CHAT_ROOMS.get(env.CHAT_ROOMS.idFromName("pre-upgrade-same-seq"));
  await runInDurableObject(stub, (_instance, state) => {
    const sql = state.storage.sql;
    const blobs = createBlobStore(sql);
    blobs.put(CHECKPOINT_BLOB, new Uint8Array(64).fill(0x11));
    blobs.put(FRONTIER_BLOB, new Uint8Array([1, 1, 20]));
    setMeta(sql, "owner", "user");
    setMeta(sql, "seqFloor", "1");
    setMeta(sql, "checkpointSeq", "1");
    setMeta(sql, "checkpointSize", "64");
    setMeta(sql, "checkpointAt", "1000");
    setMeta(sql, "headSeq", "1");
  });

  const replacement = new Uint8Array(96).fill(0x22);
  const post = await stub.fetch("https://chat/checkpoint?seqCovered=1", {
    method: "POST",
    headers: { [AUTH_USER_HEADER]: "user", "x-chat2-frontier": "AgEUAgY=" },
    body: replacement
  });
  expect(post.status).toBe(200);
  await post.arrayBuffer();

  const bareResume = await stub.fetch("https://chat/checkpoint", {
    headers: { [AUTH_USER_HEADER]: "user", range: "bytes=32-" }
  });
  expect(bareResume.status).toBe(200);
  expect(new Uint8Array(await bareResume.arrayBuffer())).toEqual(replacement);
});
