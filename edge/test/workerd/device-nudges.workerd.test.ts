import { SELF, env, runInDurableObject, runDurableObjectAlarm } from "cloudflare:test";
import { expect, it } from "vitest";
import { ensureNudges, enqueueNudge, pendingNudges, acknowledgeNudge, NUDGE_CAP, NUDGE_PAGE } from "../../src/device-nudges";
import {
  DeviceRoom,
  decodeDeviceFrame,
  encodeDeviceFrame,
  FRESH_NUDGE_RESERVE,
  MAX_FAST_NUDGE_RETRIES,
  NUDGE_MAX_BACKOFF_MS,
  NUDGE_SLOW_BACKOFF_BASE_MS,
  nudgeRetryDelayMs
} from "../../src/device-room";

it("migrates legacy receipts, keeps more than 256 wakes, and fences stale acknowledgments", async () => {
  const room = env.TEST_LOG.get(env.TEST_LOG.idFromName(crypto.randomUUID()));
  await runInDurableObject(room, (_instance, state) => {
    const sql = state.storage.sql;
    sql.exec("CREATE TABLE pending_nudges(chat_id TEXT PRIMARY KEY,queued_at INTEGER NOT NULL)");
    sql.exec("INSERT INTO pending_nudges VALUES ('old',1)");
    ensureNudges(sql);
    const old = pendingNudges(sql)[0];
    expect(old.token).not.toBe("");
    enqueueNudge(sql, "old");
    acknowledgeNudge(sql, "old", old.token);
    expect(pendingNudges(sql).find(r => r.chat_id === "old")).toBeDefined();
    for (let i=0; i<NUDGE_CAP-1; i++) expect(enqueueNudge(sql, `chat-${i}`)).toBe(true);
    expect(enqueueNudge(sql, "overflow")).toBe(false);
    expect([...sql.exec("SELECT count(*) AS n FROM pending_nudges")][0].n).toBe(NUDGE_CAP);
    expect(pendingNudges(sql)[0].chat_id).toBe("*");
  });
});

it("replays unacknowledged frames and retires only the matching token", async () => {
  const room = env.DEVICE_ROOMS.get(env.DEVICE_ROOMS.idFromName(crypto.randomUUID()));
  const headers = { "x-zeron-auth-user": "owner", upgrade: "websocket" };
  const response = await room.fetch("https://test/ws?role=host&nudgeAck=1", { headers });
  expect(response.status).toBe(101);
  const ws = response.webSocket!; ws.accept(); ws.binaryType = "arraybuffer";
  const messages: Array<{ chatId: string; token: string }> = [];
  ws.addEventListener("message", e => { const frame=decodeDeviceFrame(new Uint8Array(e.data as ArrayBuffer)); messages.push(JSON.parse(new TextDecoder().decode(frame.payload))); });
  const post = () => room.fetch("https://test/nudge", { method: "POST", headers: { "x-zeron-auth-user": "owner" }, body: JSON.stringify({chatId:"chat"}) });
  const posted = await post();
  expect(posted.status, await posted.text()).toBe(200);
  await expect.poll(() => messages.length).toBe(1);
  const first = messages[0];
  await runDurableObjectAlarm(room);
  await expect.poll(() => messages.length).toBe(2);
  expect(messages[1]).toEqual(first);
  // A newer wake for the same chat is stored durably without sending a second
  // concurrent frame until the earlier in-flight frame is acknowledged.
  const secondPost = await post();
  expect(await secondPost.json()).toEqual({ delivered: false, queued: true });
  const storedNewerToken = await runInDurableObject(room, (_i, state) => pendingNudges(state.storage.sql)[0]!.token);
  expect(storedNewerToken).not.toBe(first.token);
  expect(messages.length).toBe(2);
  // ACKing the stale first token must not retire the newer durable row, and must
  // free the chat's in-flight slot so the newer token is delivered immediately.
  ws.send(encodeDeviceFrame({s:"chat", k:"nudgeAck"}, new TextEncoder().encode(JSON.stringify(first))));
  await expect.poll(() => messages.length).toBe(3);
  const newer = messages[2];
  expect(newer.token).toBe(storedNewerToken);
  await runInDurableObject(room, (_i, state) => { expect(pendingNudges(state.storage.sql)[0].token).toBe(newer.token); });
  ws.send(encodeDeviceFrame({s:"chat", k:"nudgeAck"}, new TextEncoder().encode(JSON.stringify(newer))));
  await expect.poll(() => runInDurableObject(room, (_i, state) => pendingNudges(state.storage.sql).length)).toBe(0);
  ws.close();
});

it("drains 300 queued wakes through a bounded acknowledgment window", async () => {
  const room = env.DEVICE_ROOMS.get(env.DEVICE_ROOMS.idFromName(crypto.randomUUID()));
  const response = await room.fetch("https://test/ws?role=host&nudgeAck=1", { headers: { "x-zeron-auth-user": "owner", upgrade: "websocket" } });
  const ws = response.webSocket!; ws.accept(); ws.binaryType = "arraybuffer";
  const seen = new Set<string>();
  ws.addEventListener("message", e => {
    const frame = decodeDeviceFrame(new Uint8Array(e.data as ArrayBuffer));
    const receipt = JSON.parse(new TextDecoder().decode(frame.payload));
    seen.add(receipt.chatId);
    ws.send(encodeDeviceFrame({s:receipt.chatId,k:"nudgeAck"},frame.payload));
  });
  await runInDurableObject(room, async (_i, state) => {
    for (let i=0;i<300;i++) enqueueNudge(state.storage.sql, `chat-${i}`);
    await state.storage.setAlarm(Date.now()+5000);
  });
  await runDurableObjectAlarm(room);
  await expect.poll(() => seen.size, { timeout: 25000 }).toBe(300);
  await expect
    .poll(() => runInDurableObject(room, (_i, state) => pendingNudges(state.storage.sql).length), { timeout: 25000 })
    .toBe(0);
  await expect
    .poll(() => runInDurableObject(room, async (_i, state) => await state.storage.getAlarm()), { timeout: 25000 })
    .toBeNull();
  ws.close();
});

it("keeps legacy hosts usable without acknowledgment support and avoids spurious alarms", async () => {
  const room = env.DEVICE_ROOMS.get(env.DEVICE_ROOMS.idFromName(crypto.randomUUID()));
  const response = await room.fetch("https://test/ws?role=host", { headers: { "x-zeron-auth-user": "owner", upgrade: "websocket" } });
  const ws = response.webSocket!; ws.accept(); ws.binaryType = "arraybuffer";
  const messages: string[] = [];
  ws.addEventListener("message", e => {
    const frame = decodeDeviceFrame(new Uint8Array(e.data as ArrayBuffer));
    messages.push(JSON.parse(new TextDecoder().decode(frame.payload)).chatId);
  });
  await room.fetch("https://test/nudge", {method:"POST",headers:{"x-zeron-auth-user":"owner"},body:JSON.stringify({chatId:"legacy"})});
  await expect.poll(() => messages).toEqual(["legacy"]);
  await runInDurableObject(room, async (_i, state) => {
    expect(pendingNudges(state.storage.sql)).toEqual([]);
    expect(await state.storage.getAlarm()).toBeNull();
  });
  ws.close();
});

it("coalesces nudge setAlarm calls across bursts, avoids duplicate redeliveries, and cancels alarms once drained", async () => {
  const room = env.DEVICE_ROOMS.get(env.DEVICE_ROOMS.idFromName(crypto.randomUUID()));
  const response = await room.fetch("https://test/ws?role=host&nudgeAck=1", {
    headers: { "x-zeron-auth-user": "owner", upgrade: "websocket" }
  });
  const ws = response.webSocket!;
  ws.accept();
  ws.binaryType = "arraybuffer";
  const receipts: Array<{ chatId: string; token: string }> = [];
  ws.addEventListener("message", (e) => {
    const frame = decodeDeviceFrame(new Uint8Array(e.data as ArrayBuffer));
    receipts.push(JSON.parse(new TextDecoder().decode(frame.payload)));
  });

  // Connect with empty queue should not schedule an alarm.
  await runInDurableObject(room, async (_i, state) => {
    expect(await state.storage.getAlarm()).toBeNull();
  });

  // Burst of 10 nudges should set only one alarm timestamp and keep it stable across the burst.
  for (let i = 0; i < 10; i++) {
    const res = await room.fetch("https://test/nudge", {
      method: "POST",
      headers: { "x-zeron-auth-user": "owner" },
      body: JSON.stringify({ chatId: `burst-${i}` })
    });
    expect(res.status).toBe(200);
    await res.arrayBuffer();
  }
  await expect.poll(() => receipts.length).toBe(10);
  const firstAlarm = await runInDurableObject(room, async (_i, state) => await state.storage.getAlarm());
  expect(firstAlarm).not.toBeNull();

  // Acking 9 of 10 nudges should NOT rewrite the alarm timestamp or re-deliver inflight frames.
  for (const r of receipts.slice(0, 9)) {
    ws.send(encodeDeviceFrame({ s: r.chatId, k: "nudgeAck" }, new TextEncoder().encode(JSON.stringify(r))));
  }
  await expect
    .poll(() => runInDurableObject(room, (_i, state) => pendingNudges(state.storage.sql).length))
    .toBe(1);
  const midAlarm = await runInDurableObject(room, async (_i, state) => await state.storage.getAlarm());
  expect(midAlarm).toBe(firstAlarm);
  expect(receipts.length).toBe(10);

  // Acking the final nudge deletes the alarm so the room stays idle with zero wakeups.
  const last = receipts[9]!;
  ws.send(encodeDeviceFrame({ s: last.chatId, k: "nudgeAck" }, new TextEncoder().encode(JSON.stringify(last))));
  await expect
    .poll(() => runInDurableObject(room, (_i, state) => pendingNudges(state.storage.sql).length))
    .toBe(0);
  await expect
    .poll(() => runInDurableObject(room, async (_i, state) => await state.storage.getAlarm()))
    .toBeNull();
  expect(receipts.length).toBe(10);
  ws.close();
});

it("drains active nudge alarm ops and clears alarms on purge", async () => {
  const room = env.DEVICE_ROOMS.get(env.DEVICE_ROOMS.idFromName(crypto.randomUUID()));
  const response = await room.fetch("https://test/ws?role=host&nudgeAck=1", {
    headers: { "x-zeron-auth-user": "owner", upgrade: "websocket" }
  });
  const ws = response.webSocket!;
  ws.accept();
  const nudgeRes = await room.fetch("https://test/nudge", {
    method: "POST",
    headers: { "x-zeron-auth-user": "owner" },
    body: JSON.stringify({ chatId: "chat-purge" })
  });
  expect(nudgeRes.status).toBe(200);
  await nudgeRes.arrayBuffer();

  const purgeRes = await room.fetch("https://test/purge", {
    method: "POST",
    headers: { "x-zeron-auth-user": "owner" }
  });
  expect(purgeRes.status).toBe(200);
  await purgeRes.arrayBuffer();

  await runInDurableObject(room, async (_i, state) => {
    expect(await state.storage.getAlarm()).toBeNull();
  });
  const afterPurge = await room.fetch("https://test/status", {
    headers: { "x-zeron-auth-user": "owner" }
  });
  expect(afterPurge.status).toBe(410);
  ws.close();
});

it("isolates inflight nudge windows across host replacement reusing the same connId", async () => {
  const room = env.DEVICE_ROOMS.get(env.DEVICE_ROOMS.idFromName(crypto.randomUUID()));
  const headers = { "x-zeron-auth-user": "owner", upgrade: "websocket" };

  // Host #1 connects with connId=shared-host and receives nudge #1 (unacked).
  const res1 = await room.fetch("https://test/ws?role=host&connId=shared-host&nudgeAck=1", { headers });
  expect(res1.status).toBe(101);
  const ws1 = res1.webSocket!;
  ws1.accept();
  ws1.binaryType = "arraybuffer";
  const seen1: string[] = [];
  ws1.addEventListener("message", (e) => {
    const frame = decodeDeviceFrame(new Uint8Array(e.data as ArrayBuffer));
    seen1.push(JSON.parse(new TextDecoder().decode(frame.payload)).chatId);
  });
  const post1 = await room.fetch("https://test/nudge", {
    method: "POST",
    headers: { "x-zeron-auth-user": "owner" },
    body: JSON.stringify({ chatId: "chat-1" })
  });
  expect(post1.status).toBe(200);
  await post1.arrayBuffer();
  await expect.poll(() => seen1).toEqual(["chat-1"]);

  const ws1Closed = new Promise<void>((resolve) => {
    ws1.addEventListener("close", () => resolve(), { once: true });
  });

  // Replacement host #2 reconnects with the SAME connId=shared-host; host #1 is superseded & closed.
  const res2 = await room.fetch("https://test/ws?role=host&connId=shared-host&nudgeAck=1", { headers });
  expect(res2.status).toBe(101);
  const ws2 = res2.webSocket!;
  ws2.accept();
  ws2.binaryType = "arraybuffer";
  const seen2: string[] = [];
  ws2.addEventListener("message", (e) => {
    const frame = decodeDeviceFrame(new Uint8Array(e.data as ArrayBuffer));
    seen2.push(JSON.parse(new TextDecoder().decode(frame.payload)).chatId);
  });
  await expect.poll(() => seen2).toEqual(["chat-1"]);

  // Wait for superseded ws1 close event to complete on the DO.
  await ws1Closed;
  await expect
    .poll(() => runInDurableObject(room, (_i, state) => state.getWebSockets("host").length))
    .toBe(1);

  // Enqueuing chat-2 must deliver ONLY chat-2 to host #2 (never re-send inflight chat-1).
  const post2 = await room.fetch("https://test/nudge", {
    method: "POST",
    headers: { "x-zeron-auth-user": "owner" },
    body: JSON.stringify({ chatId: "chat-2" })
  });
  expect(post2.status).toBe(200);
  await post2.arrayBuffer();
  await expect.poll(() => seen2).toEqual(["chat-1", "chat-2"]);
  ws2.close();
});

it("cancels persisted retry alarms on last-host disconnect even when cached alarmAt is cold/unknown", async () => {
  const room = env.DEVICE_ROOMS.get(env.DEVICE_ROOMS.idFromName(crypto.randomUUID()));
  const res = await room.fetch("https://test/ws?role=host&nudgeAck=1", {
    headers: { "x-zeron-auth-user": "owner", upgrade: "websocket" }
  });
  expect(res.status).toBe(101);
  const ws = res.webSocket!;
  ws.accept();

  // Persist a retry alarm directly in storage while the room's in-memory `alarmAt` remains undefined
  // (modeling a cold instance after hibernation/deploy with a surviving WebSocket).
  await runInDurableObject(room, async (_i, state) => {
    enqueueNudge(state.storage.sql, "cold-chat");
    await state.storage.setAlarm(Date.now() + 5000);
    expect(await state.storage.getAlarm()).not.toBeNull();
  });

  ws.close();
  await expect
    .poll(() => runInDurableObject(room, async (_i, state) => await state.storage.getAlarm()), { timeout: 5000 })
    .toBeNull();
});

it("does not acknowledge concurrent purge before wipe commits, enforces owner check, and propagates failures", async () => {
  const room = env.DEVICE_ROOMS.get(env.DEVICE_ROOMS.idFromName(crypto.randomUUID()));
  const claimRes = await room.fetch("https://test/claim", {
    method: "POST",
    headers: { "x-zeron-auth-user": "owner" }
  });
  expect(claimRes.status).toBe(200);
  await claimRes.arrayBuffer();

  await runInDurableObject(room, async (instance, state) => {
    const raw = instance as unknown as { alarmChain?: Promise<void> };
    const makePurgeReq = (user: string) =>
      new Request("https://test/purge", { method: "POST", headers: { "x-zeron-auth-user": user } });

    // 1. Failing in-flight purge: concurrent owner purge must wait and also fail (never return 200),
    //    intruder purge must get 403, and ordinary traffic must stay blocked with 410 during teardown.
    let failGate!: (err: Error) => void;
    const failingGate = new Promise<void>((_res, rej) => {
      failGate = rej;
    }).finally(() => {
      if (raw.alarmChain === failingGate) raw.alarmChain = undefined;
    });
    raw.alarmChain = failingGate;

    const p1 = instance.fetch(makePurgeReq("owner"));
    const intruderRes = await instance.fetch(makePurgeReq("intruder"));
    expect(intruderRes.status).toBe(403);
    const blockedStatus = await instance.fetch(
      new Request("https://test/status", { headers: { "x-zeron-auth-user": "owner" } })
    );
    expect(blockedStatus.status).toBe(410);

    const p2 = instance.fetch(makePurgeReq("owner"));
    const p2Early = await Promise.race([
      p2.then(() => "settled", () => "settled"),
      new Promise<string>((resolve) => setTimeout(() => resolve("pending"), 25))
    ]);
    expect(p2Early).toBe("pending");

    failGate(new Error("simulated wipe failure"));
    const [r1, r2] = await Promise.allSettled([p1, p2]);
    expect(r1.status).toBe("rejected");
    expect(r2.status).toBe("rejected");
    // Room must NOT be marked purged after a failed wipe and must remain usable by the owner.
    const recoveredStatus = await instance.fetch(
      new Request("https://test/status", { headers: { "x-zeron-auth-user": "owner" } })
    );
    expect(recoveredStatus.status).toBe(200);

    // 2. Succeeding in-flight purge: duplicate owner purge waits until wipe commits, then both return 200.
    let releaseGate!: () => void;
    const okGate = new Promise<void>((res) => {
      releaseGate = res;
    }).finally(() => {
      if (raw.alarmChain === okGate) raw.alarmChain = undefined;
    });
    raw.alarmChain = okGate;

    const p3 = instance.fetch(makePurgeReq("owner"));
    const p4 = instance.fetch(makePurgeReq("owner"));
    const p4Early = await Promise.race([
      p4.then(() => "settled"),
      new Promise<string>((resolve) => setTimeout(() => resolve("pending"), 25))
    ]);
    expect(p4Early).toBe("pending");

    releaseGate();
    const [res3, res4] = await Promise.all([p3, p4]);
    expect(res3.status).toBe(200);
    expect(res4.status).toBe(200);
    expect(
      state.storage.sql.exec("SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'purge_marker'").toArray()
        .length
    ).toBe(1);
    const afterStatus = await instance.fetch(
      new Request("https://test/status", { headers: { "x-zeron-auth-user": "owner" } })
    );
    expect(afterStatus.status).toBe(410);
  });
});

it("clears a persisted retry alarm when a cold room drains to a legacy replacement host", async () => {
  const room = env.DEVICE_ROOMS.get(env.DEVICE_ROOMS.idFromName(crypto.randomUUID()));
  const headers = { "x-zeron-auth-user": "owner", upgrade: "websocket" };

  // Attach an ACK-capable host first.
  const ackRes = await room.fetch("https://test/ws?role=host&nudgeAck=1", { headers });
  expect(ackRes.status).toBe(101);
  const ackWs = ackRes.webSocket!;
  ackWs.accept();

  // Seed a pending nudge + persisted alarm while resetting cached `alarmAt` to undefined
  // (modeling a cold instance after hibernation/deploy while the old host socket survived).
  await runInDurableObject(room, async (instance, state) => {
    enqueueNudge(state.storage.sql, "cold-legacy-chat");
    await state.storage.setAlarm(Date.now() + 5000);
    (instance as unknown as { alarmAt?: number | null }).alarmAt = undefined;
    expect(await state.storage.getAlarm()).not.toBeNull();
  });

  // Replace with a legacy host (no nudgeAck=1) which drains the queue in one page.
  const legacyRes = await room.fetch("https://test/ws?role=host", { headers });
  expect(legacyRes.status).toBe(101);
  const legacyWs = legacyRes.webSocket!;
  legacyWs.accept();
  legacyWs.binaryType = "arraybuffer";
  const received: string[] = [];
  legacyWs.addEventListener("message", (e) => {
    const frame = decodeDeviceFrame(new Uint8Array(e.data as ArrayBuffer));
    received.push(JSON.parse(new TextDecoder().decode(frame.payload)).chatId);
  });

  await expect.poll(() => received).toEqual(["cold-legacy-chat"]);
  await expect
    .poll(() => runInDurableObject(room, (_i, state) => pendingNudges(state.storage.sql).length))
    .toBe(0);
  await expect
    .poll(() => runInDurableObject(room, async (_i, state) => await state.storage.getAlarm()), { timeout: 5000 })
    .toBeNull();
  legacyWs.close();
  ackWs.close();
});

it("lets the current host's ACK advance the queue after its heartbeat expires while blocking superseded hosts", async () => {
  const room = env.DEVICE_ROOMS.get(env.DEVICE_ROOMS.idFromName(crypto.randomUUID()));
  const headers = { "x-zeron-auth-user": "owner", upgrade: "websocket" };

  const res1 = await room.fetch("https://test/ws?role=host&nudgeAck=1", { headers });
  expect(res1.status).toBe(101);
  const ws1 = res1.webSocket!;
  ws1.accept();
  ws1.binaryType = "arraybuffer";
  const receipts: Array<{ chatId: string; token: string }> = [];
  ws1.addEventListener("message", (e) => {
    const frame = decodeDeviceFrame(new Uint8Array(e.data as ArrayBuffer));
    receipts.push(JSON.parse(new TextDecoder().decode(frame.payload)));
  });

  const postA = await room.fetch("https://test/nudge", {
    method: "POST",
    headers: { "x-zeron-auth-user": "owner" },
    body: JSON.stringify({ chatId: "chat-a" })
  });
  expect(postA.status).toBe(200);
  await postA.arrayBuffer();
  await expect.poll(() => receipts.map((r) => r.chatId)).toEqual(["chat-a"]);

  // Age the current host's recorded joinedAt past HOST_LIVENESS_MS (75s) and clear hostLastSeenAt.
  await runInDurableObject(room, (instance, state) => {
    for (const sock of state.getWebSockets("host")) {
      const att = sock.deserializeAttachment() as Record<string, unknown>;
      sock.serializeAttachment({ ...att, joinedAt: Date.now() - 120_000 });
    }
    (instance as unknown as { hostLastSeenAt: Map<string, number> }).hostLastSeenAt.clear();
  });

  // Status now considers the host expired; posting chat-b queues it without immediate delivery.
  const expiredStatus = await room.fetch("https://test/status", {
    headers: { "x-zeron-auth-user": "owner" }
  });
  expect(await expiredStatus.json()).toMatchObject({ hostConnected: false, hostSockets: 1 });
  const postB = await room.fetch("https://test/nudge", {
    method: "POST",
    headers: { "x-zeron-auth-user": "owner" },
    body: JSON.stringify({ chatId: "chat-b" })
  });
  expect(await postB.json()).toEqual({ delivered: false, queued: true });
  expect(receipts.length).toBe(1);

  // Sending nudgeAck for chat-a from the still-open current host must immediately advance to chat-b
  // and refresh host liveness so subsequent retries/status recognize the active host.
  const ackA = receipts[0]!;
  ws1.send(encodeDeviceFrame({ s: ackA.chatId, k: "nudgeAck" }, new TextEncoder().encode(JSON.stringify(ackA))));
  await expect.poll(() => receipts.map((r) => r.chatId)).toEqual(["chat-a", "chat-b"]);

  const liveStatus = await room.fetch("https://test/status", {
    headers: { "x-zeron-auth-user": "owner" }
  });
  expect(await liveStatus.json()).toMatchObject({ hostConnected: true, hostSockets: 1 });

  // Alarm retry also sees the refreshed liveness and redelivers unacked chat-b once chat-b's
  // own 5s ACK window elapses (the first alarm is chat-a's earlier deadline, which rearms for chat-b).
  await runDurableObjectAlarm(room);
  if (receipts.length < 3) {
    await runDurableObjectAlarm(room);
  }
  await expect.poll(() => receipts.map((r) => r.chatId)).toEqual(["chat-a", "chat-b", "chat-b"]);
  ws1.close();
});

it("forwards nudgeAck=1 through the public /device/:id/ws route and keeps nudges queued until acknowledged", async () => {
  const deviceId = `pub-ack-${crypto.randomUUID().slice(0, 8)}`;
  const authHeader = { authorization: "Bearer owner@org" };

  const wsRes = await SELF.fetch(`https://edge.test/device/${deviceId}/ws?role=host&nudgeAck=1`, {
    headers: { ...authHeader, upgrade: "websocket" }
  });
  expect(wsRes.status).toBe(101);
  const ws = wsRes.webSocket!;
  ws.accept();
  ws.binaryType = "arraybuffer";
  const receipts: Array<{ chatId: string; token: string }> = [];
  ws.addEventListener("message", (e) => {
    const frame = decodeDeviceFrame(new Uint8Array(e.data as ArrayBuffer));
    receipts.push(JSON.parse(new TextDecoder().decode(frame.payload)));
  });

  const nudgeRes = await SELF.fetch(`https://edge.test/device/${deviceId}/nudge`, {
    method: "POST",
    headers: { ...authHeader, "content-type": "application/json" },
    body: JSON.stringify({ chatId: "public-ack-chat" })
  });
  expect(nudgeRes.status).toBe(200);
  await nudgeRes.arrayBuffer();

  // Host receives the nudge frame; leaving it unacknowledged MUST keep it queued in DeviceRoom SQLite.
  await expect.poll(() => receipts.length).toBe(1);
  expect(receipts[0]!.chatId).toBe("public-ack-chat");
  const room = env.DEVICE_ROOMS.get(env.DEVICE_ROOMS.idFromName(`d2/${deviceId}`));
  await runInDurableObject(room, async (_i, state) => {
    const rows = pendingNudges(state.storage.sql);
    expect(rows.length).toBe(1);
    expect(rows[0]!.chat_id).toBe("public-ack-chat");
    expect(await state.storage.getAlarm()).not.toBeNull();
  });

  // Acknowledging the receipt drains the queue and clears the retry alarm.
  ws.send(
    encodeDeviceFrame(
      { s: receipts[0]!.chatId, k: "nudgeAck" },
      new TextEncoder().encode(JSON.stringify(receipts[0]))
    )
  );
  await expect
    .poll(() => runInDurableObject(room, (_i, state) => pendingNudges(state.storage.sql).length))
    .toBe(0);
  await expect
    .poll(() => runInDurableObject(room, async (_i, state) => await state.storage.getAlarm()), { timeout: 5000 })
    .toBeNull();
  ws.close();
});

it("rechecks the purge fence after streaming request bodies complete", async () => {
  const room = env.DEVICE_ROOMS.get(env.DEVICE_ROOMS.idFromName(crypto.randomUUID()));
  const claimRes = await room.fetch("https://test/claim", {
    method: "POST",
    headers: { "x-zeron-auth-user": "owner" }
  });
  expect(claimRes.status).toBe(200);
  await claimRes.arrayBuffer();

  const makeDeferredStream = () => {
    let ctrl!: ReadableStreamDefaultController<Uint8Array>;
    const stream = new ReadableStream<Uint8Array>({
      start(controller) {
        ctrl = controller;
      }
    });
    return {
      stream,
      finish(jsonText: string) {
        ctrl.enqueue(new TextEncoder().encode(jsonText));
        ctrl.close();
      }
    };
  };

  await runInDurableObject(room, async (instance, state) => {
    const sidecarBody = makeDeferredStream();
    const nudgeBody = makeDeferredStream();

    // Start both writes so they pass the pre-await purge check and suspend inside request.json().
    const sidecarReq = new Request("https://test/sidecar/prefs", {
      method: "POST",
      headers: { "x-zeron-auth-user": "owner", "content-type": "application/json" },
      body: sidecarBody.stream
    });
    const nudgeReq = new Request("https://test/nudge", {
      method: "POST",
      headers: { "x-zeron-auth-user": "owner", "content-type": "application/json" },
      body: nudgeBody.stream
    });
    const sidecarPromise = instance.fetch(sidecarReq);
    const nudgePromise = instance.fetch(nudgeReq);
    await new Promise((resolve) => setTimeout(resolve, 15));

    // Complete a purge while both body reads are suspended.
    const purgeRes = await instance.fetch(
      new Request("https://test/purge", { method: "POST", headers: { "x-zeron-auth-user": "owner" } })
    );
    expect(purgeRes.status).toBe(200);

    // Resume both body reads: each must observe the post-await purge fence and return 410 cleanly.
    sidecarBody.finish(JSON.stringify({ theme: "dark" }));
    nudgeBody.finish(JSON.stringify({ chatId: "late-chat" }));
    const [sidecarRes, nudgeRes] = await Promise.all([sidecarPromise, nudgePromise]);
    expect(sidecarRes.status).toBe(410);
    expect(nudgeRes.status).toBe(410);
    expect(
      state.storage.sql.exec("SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'purge_marker'").toArray()
        .length
    ).toBe(1);
  });
});

it("clears a persisted alarm when a cold surviving legacy host drains via POST /nudge", async () => {
  const room = env.DEVICE_ROOMS.get(env.DEVICE_ROOMS.idFromName(crypto.randomUUID()));
  const res = await room.fetch("https://test/ws?role=host", {
    headers: { "x-zeron-auth-user": "owner", upgrade: "websocket" }
  });
  expect(res.status).toBe(101);
  const ws = res.webSocket!;
  ws.accept();
  ws.binaryType = "arraybuffer";
  const received: string[] = [];
  ws.addEventListener("message", (e) => {
    const frame = decodeDeviceFrame(new Uint8Array(e.data as ArrayBuffer));
    received.push(JSON.parse(new TextDecoder().decode(frame.payload)).chatId);
  });

  // Model a cold start where a legacy host survived with a persisted alarm and a small queued backlog.
  await runInDurableObject(room, async (instance, state) => {
    enqueueNudge(state.storage.sql, "leftover-chat");
    await state.storage.setAlarm(Date.now() + 5000);
    (instance as unknown as { alarmAt?: number | null }).alarmAt = undefined;
    expect(await state.storage.getAlarm()).not.toBeNull();
  });

  const nudgeRes = await room.fetch("https://test/nudge", {
    method: "POST",
    headers: { "x-zeron-auth-user": "owner" },
    body: JSON.stringify({ chatId: "fresh-chat" })
  });
  expect(nudgeRes.status).toBe(200);
  await nudgeRes.arrayBuffer();

  await expect.poll(() => received).toEqual(["leftover-chat", "fresh-chat"]);
  await expect
    .poll(() => runInDurableObject(room, (_i, state) => pendingNudges(state.storage.sql).length))
    .toBe(0);
  await expect
    .poll(() => runInDurableObject(room, async (_i, state) => await state.storage.getAlarm()), { timeout: 5000 })
    .toBeNull();
  ws.close();
});

it("cancels the retry alarm when the replacement host closes before a superseded host finishes closing", async () => {
  const room = env.DEVICE_ROOMS.get(env.DEVICE_ROOMS.idFromName(crypto.randomUUID()));
  const headers = { "x-zeron-auth-user": "owner", upgrade: "websocket" };

  // Host A connects, but keep its client side unaccepted so its close handshake remains pending when superseded.
  const resA = await room.fetch("https://test/ws?role=host&nudgeAck=1", { headers });
  expect(resA.status).toBe(101);
  const wsA = resA.webSocket!;

  // Host B supersedes Host A and receives a nudge, arming the retry alarm.
  const resB = await room.fetch("https://test/ws?role=host&nudgeAck=1", { headers });
  expect(resB.status).toBe(101);
  const wsB = resB.webSocket!;
  wsB.accept();

  const nudgeRes = await room.fetch("https://test/nudge", {
    method: "POST",
    headers: { "x-zeron-auth-user": "owner" },
    body: JSON.stringify({ chatId: "closing-race-chat" })
  });
  expect(nudgeRes.status).toBe(200);
  await nudgeRes.arrayBuffer();
  await expect
    .poll(() => runInDurableObject(room, async (_i, state) => await state.storage.getAlarm()))
    .not.toBeNull();

  // Host B closes while Host A is still in CLOSING state; alarm must still cancel and status must report disconnected.
  wsB.close();
  await expect
    .poll(() => runInDurableObject(room, async (_i, state) => await state.storage.getAlarm()), { timeout: 5000 })
    .toBeNull();
  const statusRes = await room.fetch("https://test/status", {
    headers: { "x-zeron-auth-user": "owner" }
  });
  expect(await statusRes.json()).toMatchObject({ hostConnected: false });

  wsA.accept();
  wsA.close();
});

it("switches from fast retries to capped slow backoff without ACK progress, ignores mismatched ACKs, and recovers on the same socket or reconnect", async () => {
  expect(nudgeRetryDelayMs(0)).toBe(5000);
  expect(nudgeRetryDelayMs(MAX_FAST_NUDGE_RETRIES - 1)).toBe(5000);
  expect(nudgeRetryDelayMs(MAX_FAST_NUDGE_RETRIES)).toBe(NUDGE_SLOW_BACKOFF_BASE_MS);
  expect(nudgeRetryDelayMs(MAX_FAST_NUDGE_RETRIES + 1)).toBe(NUDGE_SLOW_BACKOFF_BASE_MS * 2);
  expect(nudgeRetryDelayMs(MAX_FAST_NUDGE_RETRIES + 20)).toBe(NUDGE_MAX_BACKOFF_MS);

  const deviceId = `cap-ack-${crypto.randomUUID().slice(0, 8)}`;
  const authHeader = { authorization: "Bearer owner@org" };

  const wsRes = await SELF.fetch(`https://edge.test/device/${deviceId}/ws?role=host&nudgeAck=1`, {
    headers: { ...authHeader, upgrade: "websocket" }
  });
  expect(wsRes.status).toBe(101);
  const ws1 = wsRes.webSocket!;
  ws1.accept();
  ws1.binaryType = "arraybuffer";
  const receipts1: Array<{ chatId: string; token: string }> = [];
  ws1.addEventListener("message", (e) => {
    const frame = decodeDeviceFrame(new Uint8Array(e.data as ArrayBuffer));
    receipts1.push(JSON.parse(new TextDecoder().decode(frame.payload)));
  });

  const nudge1 = await SELF.fetch(`https://edge.test/device/${deviceId}/nudge`, {
    method: "POST",
    headers: { ...authHeader, "content-type": "application/json" },
    body: JSON.stringify({ chatId: "stalled-1" })
  });
  expect(nudge1.status).toBe(200);
  await nudge1.arrayBuffer();
  await expect.poll(() => receipts1.length).toBe(1);

  const room = env.DEVICE_ROOMS.get(env.DEVICE_ROOMS.idFromName(`d2/${deviceId}`));

  // Run MAX_FAST_NUDGE_RETRIES automatic alarms without any ACK progress, resetting in-memory cache mid-way
  // to verify the retry counter persists across hibernation.
  for (let i = 0; i < MAX_FAST_NUDGE_RETRIES; i++) {
    if (i === Math.floor(MAX_FAST_NUDGE_RETRIES / 2)) {
      await runInDurableObject(room, (instance) => {
        (instance as unknown as { nudgeRetries?: number }).nudgeRetries = undefined;
      });
    }
    expect(await runDurableObjectAlarm(room)).toBe(true);
  }
  await expect.poll(() => receipts1.length).toBe(1 + MAX_FAST_NUDGE_RETRIES);

  // Fast retry budget is exhausted: room switches to slow capped backoff (30s+), keeping the row durable.
  const slowAlarm = await runInDurableObject(room, async (_i, state) => await state.storage.getAlarm());
  expect(slowAlarm).not.toBeNull();
  expect(slowAlarm! - Date.now()).toBeGreaterThan(20_000);
  await runInDurableObject(room, (_i, state) => {
    expect(pendingNudges(state.storage.sql).map((r) => r.chat_id)).toEqual(["stalled-1"]);
  });

  // Neither an unknown token nor a real inflight token with a mismatched chatId may trigger replay or reset backoff.
  const realReceipt = receipts1[0]!;
  ws1.send(
    encodeDeviceFrame(
      { s: "stalled-1", k: "nudgeAck" },
      new TextEncoder().encode(JSON.stringify({ chatId: "stalled-1", token: "bogus-token" }))
    )
  );
  ws1.send(
    encodeDeviceFrame(
      { s: "wrong-chat", k: "nudgeAck" },
      new TextEncoder().encode(JSON.stringify({ chatId: "wrong-chat", token: realReceipt.token }))
    )
  );
  await new Promise((resolve) => setTimeout(resolve, 40));
  expect(receipts1.length).toBe(1 + MAX_FAST_NUDGE_RETRIES);
  expect(await runInDurableObject(room, async (_i, state) => await state.storage.getAlarm())).toBe(slowAlarm);

  // Recovery on the SAME open socket after the fast retry budget expires: the slow-backoff alarm redelivers the
  // wake, the host now accepts and ACKs it, the queue drains, the alarm cancels, and retry backoff resets to 0.
  expect(await runDurableObjectAlarm(room)).toBe(true);
  await expect.poll(() => receipts1.length).toBe(2 + MAX_FAST_NUDGE_RETRIES);
  const laterAlarm = await runInDurableObject(room, async (_i, state) => await state.storage.getAlarm());
  expect(laterAlarm).not.toBeNull();
  expect(laterAlarm! - Date.now()).toBeGreaterThan(45_000);

  const recoveredReceipt = receipts1[receipts1.length - 1]!;
  ws1.send(
    encodeDeviceFrame(
      { s: recoveredReceipt.chatId, k: "nudgeAck" },
      new TextEncoder().encode(JSON.stringify(recoveredReceipt))
    )
  );
  await expect
    .poll(() => runInDurableObject(room, (_i, state) => pendingNudges(state.storage.sql).length))
    .toBe(0);
  await expect
    .poll(() => runInDurableObject(room, async (_i, state) => await state.storage.getAlarm()), { timeout: 5000 })
    .toBeNull();

  // Enqueue another wake, exhaust fast retries again, then verify host reconnect resets slow backoff back to 5s.
  const nudge2 = await SELF.fetch(`https://edge.test/device/${deviceId}/nudge`, {
    method: "POST",
    headers: { ...authHeader, "content-type": "application/json" },
    body: JSON.stringify({ chatId: "stalled-2" })
  });
  expect(nudge2.status).toBe(200);
  await nudge2.arrayBuffer();
  await expect.poll(() => receipts1.some((r) => r.chatId === "stalled-2")).toBe(true);
  for (let i = 0; i < MAX_FAST_NUDGE_RETRIES; i++) {
    expect(await runDurableObjectAlarm(room)).toBe(true);
  }
  const slowAlarm2 = await runInDurableObject(room, async (_i, state) => await state.storage.getAlarm());
  expect(slowAlarm2! - Date.now()).toBeGreaterThan(20_000);

  const wsRes2 = await SELF.fetch(`https://edge.test/device/${deviceId}/ws?role=host&nudgeAck=1`, {
    headers: { ...authHeader, upgrade: "websocket" }
  });
  expect(wsRes2.status).toBe(101);
  const ws2 = wsRes2.webSocket!;
  ws2.accept();
  ws2.binaryType = "arraybuffer";
  const receipts2: Array<{ chatId: string; token: string }> = [];
  ws2.addEventListener("message", (e) => {
    const frame = decodeDeviceFrame(new Uint8Array(e.data as ArrayBuffer));
    receipts2.push(JSON.parse(new TextDecoder().decode(frame.payload)));
  });
  await expect.poll(() => receipts2.map((r) => r.chatId)).toEqual(["stalled-2"]);
  await expect
    .poll(async () => {
      const a = await runInDurableObject(room, async (_i, state) => await state.storage.getAlarm());
      return a !== null && a - Date.now() <= 10_000;
    })
    .toBe(true);

  ws2.close();
  ws1.close();
});

it("preserves the replacement host's retry alarm when a delayed superseded close arrives after heartbeat expiry", async () => {
  const room = env.DEVICE_ROOMS.get(env.DEVICE_ROOMS.idFromName(crypto.randomUUID()));
  const headers = { "x-zeron-auth-user": "owner", upgrade: "websocket" };

  // Host A connects; keep client side unaccepted so its close event is delayed until we accept it.
  const resA = await room.fetch("https://test/ws?role=host&nudgeAck=1", { headers });
  expect(resA.status).toBe(101);
  const wsA = resA.webSocket!;

  // Host B supersedes Host A and receives a nudge, arming a retry alarm.
  const resB = await room.fetch("https://test/ws?role=host&nudgeAck=1", { headers });
  expect(resB.status).toBe(101);
  const wsB = resB.webSocket!;
  wsB.accept();

  const nudgeRes = await room.fetch("https://test/nudge", {
    method: "POST",
    headers: { "x-zeron-auth-user": "owner" },
    body: JSON.stringify({ chatId: "preserve-alarm-chat" })
  });
  expect(nudgeRes.status).toBe(200);
  await nudgeRes.arrayBuffer();
  const armedAlarm = await runInDurableObject(room, async (_i, state) => await state.storage.getAlarm());
  expect(armedAlarm).not.toBeNull();

  // Age Host B past HOST_LIVENESS_MS (75s) while Host B remains open, then deliver Host A's delayed close.
  await runInDurableObject(room, (instance, state) => {
    for (const sock of state.getWebSockets("host")) {
      const att = sock.deserializeAttachment() as Record<string, unknown>;
      sock.serializeAttachment({ ...att, joinedAt: Date.now() - 120_000 });
    }
    (instance as unknown as { hostLastSeenAt: Map<string, number> }).hostLastSeenAt.clear();
  });

  const wsAClosed = new Promise<void>((resolve) => {
    wsA.addEventListener("close", () => resolve(), { once: true });
  });
  wsA.accept();
  await wsAClosed;
  await expect
    .poll(() => runInDurableObject(room, (_i, state) => state.getWebSockets("host").length))
    .toBe(1);

  // Superseded Host A's close MUST NOT cancel Host B's armed retry alarm.
  expect(await runInDurableObject(room, async (_i, state) => await state.storage.getAlarm())).toBe(armedAlarm);
  wsB.close();
});

it("skips queued alarm storage writes once purge advances the epoch and waits for in-flight alarm I/O before wiping", async () => {
  const room = env.DEVICE_ROOMS.get(env.DEVICE_ROOMS.idFromName(crypto.randomUUID()));
  const claimRes = await room.fetch("https://test/claim", {
    method: "POST",
    headers: { "x-zeron-auth-user": "owner" }
  });
  expect(claimRes.status).toBe(200);
  await claimRes.arrayBuffer();

  await runInDurableObject(room, async (instance, state) => {
    const raw = instance as unknown as {
      ctx: DurableObjectState;
      enqueueAlarmOp: (target: number | null) => void;
    };
    const origCtx = raw.ctx;
    let setAlarmCalls = 0;
    let releaseFirstSetAlarm!: () => void;
    const firstSetAlarmGate = new Promise<void>((resolve) => {
      releaseFirstSetAlarm = resolve;
    });

    const storageProxy = new Proxy(origCtx.storage, {
      get(target, prop, receiver) {
        if (prop === "setAlarm") {
          return async (scheduledTime: number | Date) => {
            setAlarmCalls += 1;
            if (setAlarmCalls === 1) {
              await firstSetAlarmGate;
            }
            return target.setAlarm(scheduledTime);
          };
        }
        const value = Reflect.get(target, prop, receiver);
        return typeof value === "function" ? value.bind(target) : value;
      }
    });
    const ctxProxy = new Proxy(origCtx, {
      get(target, prop, receiver) {
        if (prop === "storage") return storageProxy;
        const value = Reflect.get(target, prop, receiver);
        return typeof value === "function" ? value.bind(target) : value;
      }
    });

    raw.ctx = ctxProxy;
    try {
      // 1. Start alarm write #1 (pauses inside setAlarm on firstSetAlarmGate).
      raw.enqueueAlarmOp(Date.now() + 5000);
      expect(setAlarmCalls).toBe(1);

      // 2. Queue alarm write #2 behind #1 on alarmChain.
      raw.enqueueAlarmOp(Date.now() + 10_000);
      expect(setAlarmCalls).toBe(1);

      // 3. Start purge: advances alarmEpoch and waits for in-flight alarmChain before calling wipeRoom.
      const purgePromise = instance.fetch(
        new Request("https://test/purge", { method: "POST", headers: { "x-zeron-auth-user": "owner" } })
      );
      const earlyState = await Promise.race([
        purgePromise.then(() => "settled"),
        new Promise<string>((resolve) => setTimeout(() => resolve("pending"), 25))
      ]);
      expect(earlyState).toBe("pending");

      // 4. Release alarm write #1: queued write #2 must see the advanced epoch/purge fence and NEVER touch storage,
      //    and purge must finish with no alarm left in storage.
      releaseFirstSetAlarm();
      const purgeRes = await purgePromise;
      expect(purgeRes.status).toBe(200);
      expect(setAlarmCalls).toBe(1);
      expect(await origCtx.storage.getAlarm()).toBeNull();
    } finally {
      raw.ctx = origCtx;
    }
  });
});

it("keeps a bounded recovery alarm during a temporary heartbeat lapse and delivers once pings resume", async () => {
  const room = env.DEVICE_ROOMS.get(env.DEVICE_ROOMS.idFromName(crypto.randomUUID()));
  const headers = { "x-zeron-auth-user": "owner" };
  const res = await room.fetch("https://test/ws?role=host&nudgeAck=1", {
    headers: { ...headers, upgrade: "websocket" }
  });
  expect(res.status).toBe(101);
  const ws = res.webSocket!;
  ws.accept();
  ws.binaryType = "arraybuffer";
  const receipts: Array<{ chatId: string; token: string }> = [];
  let onPong: (() => void) | undefined;
  ws.addEventListener("message", (e) => {
    if (e.data === "pong") {
      onPong?.();
      return;
    }
    const frame = decodeDeviceFrame(new Uint8Array(e.data as ArrayBuffer));
    receipts.push(JSON.parse(new TextDecoder().decode(frame.payload)));
  });

  try {
    const posted = await room.fetch("https://test/nudge", {
      method: "POST",
      headers,
      body: JSON.stringify({ chatId: "lapse-chat" })
    });
    expect(await posted.json()).toEqual({ delivered: true, queued: true });
    await expect.poll(() => receipts.length).toBe(1);

    // Expire host heartbeat while the socket stays open and enters slow backoff.
    await runInDurableObject(room, async (instance, state) => {
      const host = state.getWebSockets("host")[0]!;
      host.serializeAttachment({ ...(host.deserializeAttachment() as object), joinedAt: Date.now() - 120_000 });
      (instance as unknown as { hostLastSeenAt: Map<string, number> }).hostLastSeenAt.clear();
      state.storage.sql.exec("INSERT OR REPLACE INTO meta VALUES ('nudge_retries', '6')");
      (instance as unknown as { nudgeRetries?: number }).nudgeRetries = undefined;
      expect(await state.storage.getAlarm()).not.toBeNull();
    });

    // Alarm fires during heartbeat lapse: must rearm at slow backoff instead of stranding the wake.
    expect(await runDurableObjectAlarm(room)).toBe(true);
    const rearmed = await runInDurableObject(room, async (_i, state) => await state.storage.getAlarm());
    expect(rearmed).not.toBeNull();
    expect(rearmed! - Date.now()).toBeGreaterThan(45_000);
    expect(receipts.length).toBe(1);

    // Host resumes pings via WebSocket auto-response without reconnecting or posting another nudge.
    const pong = new Promise<void>((resolve) => {
      onPong = resolve;
    });
    ws.send("ping");
    await pong;
    const status = await room.fetch("https://test/status", { headers });
    expect(await status.json()).toMatchObject({ hostConnected: true });

    // Next alarm sees the live host, redelivers the wake, and ACK drains + cancels alarm.
    expect(await runDurableObjectAlarm(room)).toBe(true);
    await expect.poll(() => receipts.length).toBe(2);
    const ack = receipts[1]!;
    ws.send(encodeDeviceFrame({ s: ack.chatId, k: "nudgeAck" }, new TextEncoder().encode(JSON.stringify(ack))));
    await expect
      .poll(() => runInDurableObject(room, (_i, state) => pendingNudges(state.storage.sql).length))
      .toBe(0);
    await expect
      .poll(() => runInDurableObject(room, async (_i, state) => await state.storage.getAlarm()), { timeout: 5000 })
      .toBeNull();
  } finally {
    ws.close();
  }
});

it("delivers fresh wakes via a bounded reserve when the 64-slot ACK page is stalled in slow backoff", async () => {
  const room = env.DEVICE_ROOMS.get(env.DEVICE_ROOMS.idFromName(crypto.randomUUID()));
  const headers = { "x-zeron-auth-user": "owner" };
  const res = await room.fetch("https://test/ws?role=host&nudgeAck=1", {
    headers: { ...headers, upgrade: "websocket" }
  });
  expect(res.status).toBe(101);
  const ws = res.webSocket!;
  ws.accept();
  ws.binaryType = "arraybuffer";
  const receipts: Array<{ chatId: string; token: string }> = [];
  ws.addEventListener("message", (e) => {
    const frame = decodeDeviceFrame(new Uint8Array(e.data as ArrayBuffer));
    receipts.push(JSON.parse(new TextDecoder().decode(frame.payload)));
  });

  try {
    // Fill all NUDGE_PAGE (64) inflight slots and drive them into slow backoff without ACKs.
    await runInDurableObject(room, async (_i, state) => {
      for (let i = 0; i < NUDGE_PAGE; i++) enqueueNudge(state.storage.sql, `stalled-${i}`);
      await state.storage.setAlarm(Date.now() + 5000);
    });
    for (let i = 0; i < MAX_FAST_NUDGE_RETRIES; i++) {
      expect(await runDurableObjectAlarm(room)).toBe(true);
    }
    await expect.poll(() => receipts.length).toBe(NUDGE_PAGE * MAX_FAST_NUDGE_RETRIES);
    const slowAlarm = await runInDurableObject(room, async (_i, state) => await state.storage.getAlarm());
    expect(slowAlarm).not.toBeNull();
    expect(slowAlarm! - Date.now()).toBeGreaterThan(20_000);

    // Enqueue a fresh wake WITHOUT forcing the old alarm: delivered immediately via reserve while preserving slowAlarm.
    const freshRes = await room.fetch("https://test/nudge", {
      method: "POST",
      headers,
      body: JSON.stringify({ chatId: "fresh-wake" })
    });
    expect(await freshRes.json()).toEqual({ delivered: true, queued: true });
    await expect.poll(() => receipts.filter((r) => r.chatId === "fresh-wake").length).toBe(1);
    expect(await runInDurableObject(room, async (_i, state) => await state.storage.getAlarm())).toBe(slowAlarm);

    // If the fresh reserve wake's first ACK is missed while all 64 oldest wakes stay stalled,
    // bounded rotating tail retries in alarm() must still redeliver it without exceeding 64 frames/alarm.
    const beforeTailRetries = receipts.length;
    expect(await runDurableObjectAlarm(room)).toBe(true);
    expect(await runDurableObjectAlarm(room)).toBe(true);
    await expect.poll(() => receipts.filter((r) => r.chatId === "fresh-wake").length).toBe(2);
    expect(receipts.length - beforeTailRetries).toBeLessThanOrEqual(NUDGE_PAGE * 2);

    // Preserve an already-due alarm until alarm() actually starts: a new POST /nudge arriving
    // after the deadline must NOT postpone the due alarm by another full backoff interval.
    // Store a sentinel timestamp in storage (a past timestamp would auto-fire in workerd before
    // POST /nudge runs) while caching a past `alarmAt` to verify ensureNudgeAlarm skips setAlarm.
    const dueTime = Date.now() - 500;
    const sentinelAlarm = Date.now() + 120_000;
    await runInDurableObject(room, async (instance, state) => {
      await state.storage.setAlarm(sentinelAlarm);
      (instance as unknown as { alarmAt?: number | null }).alarmAt = dueTime;
    });
    const duringDueRes = await room.fetch("https://test/nudge", {
      method: "POST",
      headers,
      body: JSON.stringify({ chatId: "during-due" })
    });
    expect(await duringDueRes.json()).toEqual({ delivered: true, queued: true });
    const afterDue = await runInDurableObject(room, async (instance, state) => ({
      storageAlarm: await state.storage.getAlarm(),
      cachedAlarmAt: (instance as unknown as { alarmAt?: number | null }).alarmAt
    }));
    expect(afterDue).toEqual({ storageAlarm: sentinelAlarm, cachedAlarmAt: dueTime });

    // Exhaust the rest of the fresh reserve: once full, an extra wake reports delivered: false (still durably queued).
    // (Note: `fresh-wake` is already in the 64-slot page after the tail retry; `during-due` took 1 reserve slot.)
    for (let i = 1; i < FRESH_NUDGE_RESERVE; i++) {
      const r = await room.fetch("https://test/nudge", {
        method: "POST",
        headers,
        body: JSON.stringify({ chatId: `reserve-${i}` })
      });
      expect(await r.json()).toEqual({ delivered: true, queued: true });
    }
    const overflowReserve = await room.fetch("https://test/nudge", {
      method: "POST",
      headers,
      body: JSON.stringify({ chatId: "beyond-reserve" })
    });
    expect(await overflowReserve.json()).toEqual({ delivered: false, queued: true });

    // ACKing the fresh wake proves host recovery, resets backoff, and tightens the retry alarm back to ~5s.
    // Re-arm a slow alarm first so we observe tightening from slow backoff down to ~5s.
    await runInDurableObject(room, async (instance, state) => {
      const far = Date.now() + NUDGE_MAX_BACKOFF_MS;
      await state.storage.setAlarm(far);
      (instance as unknown as { alarmAt?: number | null }).alarmAt = far;
    });
    const freshReceipt = receipts.find((r) => r.chatId === "fresh-wake")!;
    ws.send(
      encodeDeviceFrame(
        { s: freshReceipt.chatId, k: "nudgeAck" },
        new TextEncoder().encode(JSON.stringify(freshReceipt))
      )
    );
    await expect
      .poll(async () => {
        const a = await runInDurableObject(room, async (_i, state) => await state.storage.getAlarm());
        return a !== null && a - Date.now() <= 10_000;
      })
      .toBe(true);
  } finally {
    ws.close();
  }
});

it("propagates failed retry-alarm storage writes from alarm() so Cloudflare retries the alarm", async () => {
  const room = env.DEVICE_ROOMS.get(env.DEVICE_ROOMS.idFromName(crypto.randomUUID()));
  const headers = { "x-zeron-auth-user": "owner" };
  const res = await room.fetch("https://test/ws?role=host&nudgeAck=1", {
    headers: { ...headers, upgrade: "websocket" }
  });
  expect(res.status).toBe(101);
  const ws = res.webSocket!;
  ws.accept();

  try {
    const post = await room.fetch("https://test/nudge", {
      method: "POST",
      headers,
      body: JSON.stringify({ chatId: "alarm-fail-chat" })
    });
    expect(post.status).toBe(200);
    await post.arrayBuffer();

    await runInDurableObject(room, async (instance) => {
      const raw = instance as unknown as {
        ctx: DurableObjectState;
        alarmAt?: number | null;
      };
      const origCtx = raw.ctx;
      const storageProxy = new Proxy(origCtx.storage, {
        get(target, prop, receiver) {
          if (prop === "setAlarm") {
            return async () => {
              throw new Error("simulated setAlarm storage failure");
            };
          }
          const value = Reflect.get(target, prop, receiver);
          return typeof value === "function" ? value.bind(target) : value;
        }
      });
      raw.ctx = new Proxy(origCtx, {
        get(target, prop, receiver) {
          if (prop === "storage") return storageProxy;
          const value = Reflect.get(target, prop, receiver);
          return typeof value === "function" ? value.bind(target) : value;
        }
      });
      try {
        await expect(instance.alarm()).rejects.toThrow("simulated setAlarm storage failure");
        expect(raw.alarmAt).toBeUndefined();
      } finally {
        raw.ctx = origCtx;
      }
    });
  } finally {
    ws.close();
  }
});

it("arms a recovery alarm when a wake is first queued during a heartbeat lapse and delivers once pings resume", async () => {
  const room = env.DEVICE_ROOMS.get(env.DEVICE_ROOMS.idFromName(crypto.randomUUID()));
  const headers = { "x-zeron-auth-user": "owner" };
  const res = await room.fetch("https://test/ws?role=host&nudgeAck=1", {
    headers: { ...headers, upgrade: "websocket" }
  });
  expect(res.status).toBe(101);
  const ws = res.webSocket!;
  ws.accept();
  ws.binaryType = "arraybuffer";
  const receipts: Array<{ chatId: string; token: string }> = [];
  let onPong: (() => void) | undefined;
  ws.addEventListener("message", (e) => {
    if (e.data === "pong") {
      onPong?.();
      return;
    }
    const frame = decodeDeviceFrame(new Uint8Array(e.data as ArrayBuffer));
    receipts.push(JSON.parse(new TextDecoder().decode(frame.payload)));
  });

  try {
    // Queue is empty and no alarm is armed. Expire host heartbeat while socket stays OPEN.
    await runInDurableObject(room, async (instance, state) => {
      expect(await state.storage.getAlarm()).toBeNull();
      const host = state.getWebSockets("host")[0]!;
      host.serializeAttachment({ ...(host.deserializeAttachment() as object), joinedAt: Date.now() - 120_000 });
      (instance as unknown as { hostLastSeenAt: Map<string, number> }).hostLastSeenAt.clear();
    });

    // Enqueue during heartbeat lapse: must arm a recovery alarm even though liveHost() is undefined.
    const posted = await room.fetch("https://test/nudge", {
      method: "POST",
      headers,
      body: JSON.stringify({ chatId: "queued-during-lapse" })
    });
    expect(await posted.json()).toEqual({ delivered: false, queued: true });
    expect(receipts.length).toBe(0);
    await expect
      .poll(() => runInDurableObject(room, async (_i, state) => await state.storage.getAlarm()))
      .not.toBeNull();

    // Resume pings via auto-response without reconnecting or posting another nudge, then run alarm.
    const pong = new Promise<void>((resolve) => {
      onPong = resolve;
    });
    ws.send("ping");
    await pong;
    expect(await runDurableObjectAlarm(room)).toBe(true);
    await expect.poll(() => receipts.map((r) => r.chatId)).toEqual(["queued-during-lapse"]);

    const ack = receipts[0]!;
    ws.send(encodeDeviceFrame({ s: ack.chatId, k: "nudgeAck" }, new TextEncoder().encode(JSON.stringify(ack))));
    await expect
      .poll(() => runInDurableObject(room, async (_i, state) => await state.storage.getAlarm()), { timeout: 5000 })
      .toBeNull();
  } finally {
    ws.close();
  }
});

it("backs off recovery alarms for stale open legacy hosts and keeps superseded tokens in a single per-chat slot", async () => {
  // 1. Stale legacy host with remaining queued pages backs off instead of spinning every 5s.
  {
    const room = env.DEVICE_ROOMS.get(env.DEVICE_ROOMS.idFromName(crypto.randomUUID()));
    const headers = { "x-zeron-auth-user": "owner" };
    const res = await room.fetch("https://test/ws?role=host", {
      headers: { ...headers, upgrade: "websocket" }
    });
    expect(res.status).toBe(101);
    const ws = res.webSocket!;
    ws.accept();
    try {
      await runInDurableObject(room, async (instance, state) => {
        for (let i = 0; i < NUDGE_PAGE + 5; i++) enqueueNudge(state.storage.sql, `legacy-stale-${i}`);
        const host = state.getWebSockets("host")[0]!;
        host.serializeAttachment({ ...(host.deserializeAttachment() as object), joinedAt: Date.now() - 120_000 });
        (instance as unknown as { hostLastSeenAt: Map<string, number> }).hostLastSeenAt.clear();
        await state.storage.setAlarm(Date.now() + 5000);
      });
      for (let i = 0; i < MAX_FAST_NUDGE_RETRIES; i++) {
        expect(await runDurableObjectAlarm(room)).toBe(true);
      }
      const backedOff = await runInDurableObject(room, async (_i, state) => await state.storage.getAlarm());
      expect(backedOff).not.toBeNull();
      expect(backedOff! - Date.now()).toBeGreaterThan(20_000);
    } finally {
      ws.close();
    }
  }

  // 2. Repeated updates to one chat keep strictly 1 unacknowledged frame in flight
  //    until ACK, coalesce intermediate bursts, and never starve other chats.
  {
    const room = env.DEVICE_ROOMS.get(env.DEVICE_ROOMS.idFromName(crypto.randomUUID()));
    const headers = { "x-zeron-auth-user": "owner" };
    const res = await room.fetch("https://test/ws?role=host&nudgeAck=1", {
      headers: { ...headers, upgrade: "websocket" }
    });
    expect(res.status).toBe(101);
    const ws = res.webSocket!;
    ws.accept();
    ws.binaryType = "arraybuffer";
    const receipts: Array<{ chatId: string; token: string }> = [];
    ws.addEventListener("message", (e) => {
      const frame = decodeDeviceFrame(new Uint8Array(e.data as ArrayBuffer));
      receipts.push(JSON.parse(new TextDecoder().decode(frame.payload)));
    });
    try {
      const burstCount = NUDGE_PAGE + FRESH_NUDGE_RESERVE + 5;
      for (let i = 0; i < burstCount; i++) {
        const r = await room.fetch("https://test/nudge", {
          method: "POST",
          headers,
          body: JSON.stringify({ chatId: "noisy-chat" })
        });
        expect(await r.json()).toEqual({ delivered: i === 0, queued: true });
      }
      const other = await room.fetch("https://test/nudge", {
        method: "POST",
        headers,
        body: JSON.stringify({ chatId: "other-chat" })
      });
      expect(await other.json()).toEqual({ delivered: true, queued: true });
      await expect.poll(() => receipts.some((r) => r.chatId === "other-chat")).toBe(true);
      // Only the first frame for noisy-chat was sent; all intermediate updates coalesced.
      const noisyBeforeAck = receipts.filter((r) => r.chatId === "noisy-chat");
      expect(noisyBeforeAck.length).toBe(1);

      // ACKing the first frame delivers the latest coalesced token (not every burst frame).
      const firstNoisy = noisyBeforeAck[0]!;
      const latestStored = await runInDurableObject(
        room,
        (_i, state) => pendingNudges(state.storage.sql).find((r) => r.chat_id === "noisy-chat")!.token
      );
      expect(latestStored).not.toBe(firstNoisy.token);
      ws.send(
        encodeDeviceFrame(
          { s: firstNoisy.chatId, k: "nudgeAck" },
          new TextEncoder().encode(JSON.stringify(firstNoisy))
        )
      );
      await expect.poll(() => receipts.filter((r) => r.chatId === "noisy-chat").length).toBe(2);
      const coalesced = receipts.filter((r) => r.chatId === "noisy-chat")[1]!;
      expect(coalesced.token).toBe(latestStored);
      ws.send(
        encodeDeviceFrame(
          { s: coalesced.chatId, k: "nudgeAck" },
          new TextEncoder().encode(JSON.stringify(coalesced))
        )
      );
      await expect
        .poll(() =>
          runInDurableObject(room, (_i, state) =>
            pendingNudges(state.storage.sql).some((r) => r.chat_id === "noisy-chat")
          )
        )
        .toBe(false);
    } finally {
      ws.close();
    }
  }
});

it("persists retry-window progress across hibernation and does not rewind it on unrelated ACKs", async () => {
  const room = env.DEVICE_ROOMS.get(env.DEVICE_ROOMS.idFromName(crypto.randomUUID()));
  const headers = { "x-zeron-auth-user": "owner" };
  const res = await room.fetch("https://test/ws?role=host&nudgeAck=1", {
    headers: { ...headers, upgrade: "websocket" }
  });
  expect(res.status).toBe(101);
  const ws = res.webSocket!;
  ws.accept();
  ws.binaryType = "arraybuffer";
  const receipts: Array<{ chatId: string; token: string }> = [];
  ws.addEventListener("message", (e) => {
    const frame = decodeDeviceFrame(new Uint8Array(e.data as ArrayBuffer));
    receipts.push(JSON.parse(new TextDecoder().decode(frame.payload)));
  });

  try {
    // Queue 64 stalled wakes plus a 65th queued wake behind them with a strictly newer timestamp.
    await runInDurableObject(room, async (_i, state) => {
      const base = Date.now() - 10_000;
      for (let i = 0; i < NUDGE_PAGE; i++) {
        state.storage.sql.exec(
          "INSERT INTO pending_nudges(chat_id,queued_at,token) VALUES (?,?,?)",
          `stalled-${String(i).padStart(2, "0")}`,
          base + i,
          crypto.randomUUID()
        );
      }
      state.storage.sql.exec(
        "INSERT INTO pending_nudges(chat_id,queued_at,token) VALUES (?,?,?)",
        "queued-behind-page",
        base + NUDGE_PAGE + 100,
        crypto.randomUUID()
      );
      await state.storage.setAlarm(Date.now() + 5000);
    });

    // Alarm 1 retries stalled-00..63 and persists the tail cursor after stalled-63.
    expect(await runDurableObjectAlarm(room)).toBe(true);
    await expect.poll(() => receipts.length).toBe(NUDGE_PAGE);
    expect(receipts.some((r) => r.chatId === "queued-behind-page")).toBe(false);

    // Interleave an unrelated fresh-reserve wake + ACK on the warm room:
    // this resets backoff delay but MUST NOT rewind the persisted retry tail cursor.
    const freshRes = await room.fetch("https://test/nudge", {
      method: "POST",
      headers,
      body: JSON.stringify({ chatId: "unrelated-fresh" })
    });
    expect(await freshRes.json()).toEqual({ delivered: true, queued: true });
    await expect.poll(() => receipts.some((r) => r.chatId === "unrelated-fresh")).toBe(true);
    const freshReceipt = receipts.find((r) => r.chatId === "unrelated-fresh")!;
    ws.send(
      encodeDeviceFrame(
        { s: freshReceipt.chatId, k: "nudgeAck" },
        new TextEncoder().encode(JSON.stringify(freshReceipt))
      )
    );
    await expect
      .poll(() =>
        runInDurableObject(room, (_i, state) =>
          pendingNudges(state.storage.sql).some((r) => r.chat_id === "unrelated-fresh")
        )
      )
      .toBe(false);

    // Recreate a brand-new cold DeviceRoom instance sharing the same storage and open host socket
    // (simulating DO hibernation between alarms), then run alarm() on the cold instance.
    await runInDurableObject(room, async (_i, state) => {
      const coldRoom = new DeviceRoom(state, env);
      await coldRoom.alarm();
    });
    await expect.poll(() => receipts.some((r) => r.chatId === "queued-behind-page")).toBe(true);
  } finally {
    ws.close();
  }
});

it("preserves an earlier persisted alarm deadline when a cold room receives a new nudge", async () => {
  const room = env.DEVICE_ROOMS.get(env.DEVICE_ROOMS.idFromName(crypto.randomUUID()));
  const headers = { "x-zeron-auth-user": "owner" };
  const res = await room.fetch("https://test/ws?role=host&nudgeAck=1", {
    headers: { ...headers, upgrade: "websocket" }
  });
  expect(res.status).toBe(101);
  const ws = res.webSocket!;
  ws.accept();

  try {
    const earlierAlarm = Date.now() + 25_000;
    await runInDurableObject(room, async (_i, state) => {
      // Seed high retry count (would compute a 15-minute backoff deadline) alongside an
      // already-persisted earlier alarm deadline, then recreate a cold DeviceRoom instance.
      state.storage.sql.exec("INSERT OR REPLACE INTO meta (key, value) VALUES ('nudge_retries', '12')");
      enqueueNudge(state.storage.sql, "existing-stalled");
      await state.storage.setAlarm(earlierAlarm);

      const coldRoom = new DeviceRoom(state, env);
      const postRes = await coldRoom.fetch(
        new Request("https://test/nudge", {
          method: "POST",
          headers,
          body: JSON.stringify({ chatId: "arrived-on-cold-room" })
        })
      );
      expect(await postRes.json()).toEqual({ delivered: true, queued: true });
      const chain = (coldRoom as unknown as { alarmChain?: Promise<void> }).alarmChain;
      if (chain) await chain;

      // The cold room reconciled against storage.getAlarm() and kept the earlier deadline.
      expect(await state.storage.getAlarm()).toBe(earlierAlarm);
      expect((coldRoom as unknown as { alarmAt?: number | null }).alarmAt).toBe(earlierAlarm);
    });
  } finally {
    ws.close();
  }
});

it("reconciles the active host nudge window and alarm when a superseded host retires a receipt", async () => {
  // 1. Backlog case: superseded host A retires w0 after replacement host B replayed w0..w63 -> B immediately sends w64.
  {
    const room = env.DEVICE_ROOMS.get(env.DEVICE_ROOMS.idFromName(crypto.randomUUID()));
    const headers = { "x-zeron-auth-user": "owner" };
    const resA = await room.fetch("https://test/ws?role=host&nudgeAck=1", {
      headers: { ...headers, upgrade: "websocket" }
    });
    expect(resA.status).toBe(101);
    const wsA = resA.webSocket!;
    wsA.accept();
    wsA.binaryType = "arraybuffer";
    const receiptsA: Array<{ chatId: string; token: string }> = [];
    wsA.addEventListener("message", (e) => {
      const frame = decodeDeviceFrame(new Uint8Array(e.data as ArrayBuffer));
      receiptsA.push(JSON.parse(new TextDecoder().decode(frame.payload)));
    });

    await runInDurableObject(room, async (_i, state) => {
      const base = Date.now() - 10_000;
      for (let i = 0; i < NUDGE_PAGE + 1; i++) {
        state.storage.sql.exec(
          "INSERT INTO pending_nudges(chat_id,queued_at,token) VALUES (?,?,?)",
          `handoff-${String(i).padStart(2, "0")}`,
          base + i,
          crypto.randomUUID()
        );
      }
      await state.storage.setAlarm(Date.now() + 5000);
    });
    expect(await runDurableObjectAlarm(room)).toBe(true);
    await expect.poll(() => receiptsA.length).toBe(NUDGE_PAGE);

    // Host B supersedes Host A and receives its own 64-slot replay window (handoff-00..63).
    const resB = await room.fetch("https://test/ws?role=host&nudgeAck=1", {
      headers: { ...headers, upgrade: "websocket" }
    });
    expect(resB.status).toBe(101);
    const wsB = resB.webSocket!;
    wsB.accept();
    wsB.binaryType = "arraybuffer";
    const receiptsB: Array<{ chatId: string; token: string }> = [];
    wsB.addEventListener("message", (e) => {
      const frame = decodeDeviceFrame(new Uint8Array(e.data as ArrayBuffer));
      receiptsB.push(JSON.parse(new TextDecoder().decode(frame.payload)));
    });

    try {
      await expect.poll(() => receiptsB.length).toBe(NUDGE_PAGE);
      const firstOnB = receiptsB[0]!;
      expect(receiptsB.some((r) => r.chatId === "handoff-64")).toBe(false);

      // Process a late ACK from superseded Host A for the receipt currently occupying a slot on B.
      await runInDurableObject(room, async (instance, state) => {
        const fakeSupersededA = {
          deserializeAttachment: () => ({
            userId: "owner",
            role: "host",
            connId: "superseded-a",
            socketId: "superseded-a-sock",
            joinedAt: Date.now() - 1000,
            nudgeAck: true
          }),
          close: () => {}
        } as unknown as WebSocket;
        const ackFrame = encodeDeviceFrame(
          { s: firstOnB.chatId, k: "nudgeAck" },
          new TextEncoder().encode(JSON.stringify(firstOnB))
        );
        instance.webSocketMessage(
          fakeSupersededA,
          ackFrame.buffer.slice(ackFrame.byteOffset, ackFrame.byteOffset + ackFrame.byteLength)
        );
        const chain = (instance as unknown as { alarmChain?: Promise<void> }).alarmChain;
        if (chain) await chain;
        expect(pendingNudges(state.storage.sql).some((r) => r.chat_id === firstOnB.chatId)).toBe(false);
      });

      // Freed slot on B immediately replays the 65th wake (handoff-64).
      await expect.poll(() => receiptsB.some((r) => r.chatId === "handoff-64")).toBe(true);
    } finally {
      wsA.close();
      wsB.close();
    }
  }

  // 2. Last-wake case: superseded Host A retires the only remaining wake -> replacement Host B's alarm clears.
  {
    const room = env.DEVICE_ROOMS.get(env.DEVICE_ROOMS.idFromName(crypto.randomUUID()));
    const headers = { "x-zeron-auth-user": "owner" };
    const resA = await room.fetch("https://test/ws?role=host&nudgeAck=1", {
      headers: { ...headers, upgrade: "websocket" }
    });
    expect(resA.status).toBe(101);
    const wsA = resA.webSocket!;
    wsA.accept();

    const post = await room.fetch("https://test/nudge", {
      method: "POST",
      headers,
      body: JSON.stringify({ chatId: "only-wake" })
    });
    expect(await post.json()).toEqual({ delivered: true, queued: true });

    const resB = await room.fetch("https://test/ws?role=host&nudgeAck=1", {
      headers: { ...headers, upgrade: "websocket" }
    });
    expect(resB.status).toBe(101);
    const wsB = resB.webSocket!;
    wsB.accept();
    wsB.binaryType = "arraybuffer";
    const receiptsB: Array<{ chatId: string; token: string }> = [];
    wsB.addEventListener("message", (e) => {
      const frame = decodeDeviceFrame(new Uint8Array(e.data as ArrayBuffer));
      receiptsB.push(JSON.parse(new TextDecoder().decode(frame.payload)));
    });

    try {
      await expect.poll(() => receiptsB.length).toBe(1);
      const receipt = receiptsB[0]!;
      await runInDurableObject(room, async (instance, state) => {
        const fakeSupersededA = {
          deserializeAttachment: () => ({
            userId: "owner",
            role: "host",
            connId: "superseded-a2",
            socketId: "superseded-a2-sock",
            joinedAt: Date.now() - 1000,
            nudgeAck: true
          }),
          close: () => {}
        } as unknown as WebSocket;
        const ackFrame = encodeDeviceFrame(
          { s: receipt.chatId, k: "nudgeAck" },
          new TextEncoder().encode(JSON.stringify(receipt))
        );
        instance.webSocketMessage(
          fakeSupersededA,
          ackFrame.buffer.slice(ackFrame.byteOffset, ackFrame.byteOffset + ackFrame.byteLength)
        );
        const chain = (instance as unknown as { alarmChain?: Promise<void> }).alarmChain;
        if (chain) await chain;
        expect(pendingNudges(state.storage.sql).length).toBe(0);
        expect(await state.storage.getAlarm()).toBeNull();
      });
    } finally {
      wsA.close();
      wsB.close();
    }
  }

  // 3. Stale-heartbeat replacement case: superseded Host A retires the receipt while B's heartbeat is stale ->
  //    B's in-flight entry is STILL cleared so once B resumes heartbeats a new wake for that chat sends immediately.
  {
    const room = env.DEVICE_ROOMS.get(env.DEVICE_ROOMS.idFromName(crypto.randomUUID()));
    const headers = { "x-zeron-auth-user": "owner" };
    const resA = await room.fetch("https://test/ws?role=host&nudgeAck=1", {
      headers: { ...headers, upgrade: "websocket" }
    });
    expect(resA.status).toBe(101);
    const wsA = resA.webSocket!;
    wsA.accept();

    const post = await room.fetch("https://test/nudge", {
      method: "POST",
      headers,
      body: JSON.stringify({ chatId: "stale-handoff-chat" })
    });
    expect(await post.json()).toEqual({ delivered: true, queued: true });

    const resB = await room.fetch("https://test/ws?role=host&nudgeAck=1", {
      headers: { ...headers, upgrade: "websocket" }
    });
    expect(resB.status).toBe(101);
    const wsB = resB.webSocket!;
    wsB.accept();
    wsB.binaryType = "arraybuffer";
    const receiptsB: Array<{ chatId: string; token: string }> = [];
    let onPong: (() => void) | undefined;
    wsB.addEventListener("message", (e) => {
      if (typeof e.data === "string") {
        if (e.data === "pong") onPong?.();
        return;
      }
      const frame = decodeDeviceFrame(new Uint8Array(e.data as ArrayBuffer));
      receiptsB.push(JSON.parse(new TextDecoder().decode(frame.payload)));
    });

    try {
      await expect.poll(() => receiptsB.length).toBe(1);
      const firstReceipt = receiptsB[0]!;
      await runInDurableObject(room, async (instance, state) => {
        // Age replacement host B past heartbeat cutoff so liveHost() returns undefined while B stays OPEN.
        for (const h of state.getWebSockets("host")) {
          h.serializeAttachment({ ...(h.deserializeAttachment() as object), joinedAt: Date.now() - 120_000 });
        }
        (instance as unknown as { hostLastSeenAt: Map<string, number> }).hostLastSeenAt.clear();

        const fakeSupersededA = {
          deserializeAttachment: () => ({
            userId: "owner",
            role: "host",
            connId: "superseded-a3",
            socketId: "superseded-a3-sock",
            joinedAt: Date.now() - 130_000,
            nudgeAck: true
          }),
          close: () => {}
        } as unknown as WebSocket;
        const ackFrame = encodeDeviceFrame(
          { s: firstReceipt.chatId, k: "nudgeAck" },
          new TextEncoder().encode(JSON.stringify(firstReceipt))
        );
        instance.webSocketMessage(
          fakeSupersededA,
          ackFrame.buffer.slice(ackFrame.byteOffset, ackFrame.byteOffset + ackFrame.byteLength)
        );
        const chain = (instance as unknown as { alarmChain?: Promise<void> }).alarmChain;
        if (chain) await chain;
        expect(pendingNudges(state.storage.sql).length).toBe(0);
        expect(await state.storage.getAlarm()).toBeNull();
      });

      // Resume heartbeats on B, then enqueue a brand-new wake for the same chat: it must deliver immediately.
      const pong = new Promise<void>((resolve) => {
        onPong = resolve;
      });
      wsB.send("ping");
      await pong;
      const fresh = await room.fetch("https://test/nudge", {
        method: "POST",
        headers,
        body: JSON.stringify({ chatId: "stale-handoff-chat" })
      });
      expect(await fresh.json()).toEqual({ delivered: true, queued: true });
      await expect.poll(() => receiptsB.length).toBe(2);
      expect(receiptsB[1]!.token).not.toBe(firstReceipt.token);
    } finally {
      wsA.close();
      wsB.close();
    }
  }
});

it("does not expire fresh in-flight sends on an older wake's earlier alarm", async () => {
  const room = env.DEVICE_ROOMS.get(env.DEVICE_ROOMS.idFromName(crypto.randomUUID()));
  const headers = { "x-zeron-auth-user": "owner" };
  const res = await room.fetch("https://test/ws?role=host&nudgeAck=1", {
    headers: { ...headers, upgrade: "websocket" }
  });
  expect(res.status).toBe(101);
  const ws = res.webSocket!;
  ws.accept();
  ws.binaryType = "arraybuffer";
  const receipts: Array<{ chatId: string; token: string }> = [];
  ws.addEventListener("message", (e) => {
    const frame = decodeDeviceFrame(new Uint8Array(e.data as ArrayBuffer));
    receipts.push(JSON.parse(new TextDecoder().decode(frame.payload)));
  });

  try {
    // 1. Send Wake A, then age Wake A by 4.9s so its alarm is only 100ms away.
    const postA = await room.fetch("https://test/nudge", {
      method: "POST",
      headers,
      body: JSON.stringify({ chatId: "wake-a" })
    });
    expect(await postA.json()).toEqual({ delivered: true, queued: true });
    await expect.poll(() => receipts.length).toBe(1);

    await runInDurableObject(room, async (instance, state) => {
      const now = Date.now();
      const soonAlarm = now + 100;
      const inflightMap = (
        instance as unknown as { nudgeInflight: Map<string, Map<string, { token: string; sentAt: number }>> }
      ).nudgeInflight;
      for (const map of inflightMap.values()) {
        const entry = map.get("wake-a");
        if (entry) entry.sentAt = now - 4900;
      }
      await state.storage.setAlarm(soonAlarm);
      (instance as unknown as { alarmAt?: number | null }).alarmAt = soonAlarm;
    });

    // 2. Wake B arrives 100ms before Wake A's alarm, then a second POST supersedes Wake B's durable token.
    const postB1 = await room.fetch("https://test/nudge", {
      method: "POST",
      headers,
      body: JSON.stringify({ chatId: "wake-b" })
    });
    expect(await postB1.json()).toEqual({ delivered: true, queued: true });
    await expect.poll(() => receipts.length).toBe(2);
    const postB2 = await room.fetch("https://test/nudge", {
      method: "POST",
      headers,
      body: JSON.stringify({ chatId: "wake-b" })
    });
    expect(await postB2.json()).toEqual({ delivered: false, queued: true });
    const replacementTokenB = await runInDurableObject(
      room,
      (_i, state) => pendingNudges(state.storage.sql).find((r) => r.chat_id === "wake-b")!.token
    );

    // 3. Wake A's alarm fires: Wake A expires and retries, but Wake B (only ~100ms old) MUST NOT expire yet.
    expect(await runDurableObjectAlarm(room)).toBe(true);
    await expect.poll(() => receipts.filter((r) => r.chatId === "wake-a").length).toBe(2);
    expect(receipts.filter((r) => r.chatId === "wake-b").length).toBe(1);

    // 4. On the next alarm (full 5s ACK window elapsed), Wake B expires and delivers its replacement token.
    expect(await runDurableObjectAlarm(room)).toBe(true);
    await expect.poll(() => receipts.filter((r) => r.chatId === "wake-b").length).toBe(2);
    expect(receipts.filter((r) => r.chatId === "wake-b")[1]!.token).toBe(replacementTokenB);
  } finally {
    ws.close();
  }
});
