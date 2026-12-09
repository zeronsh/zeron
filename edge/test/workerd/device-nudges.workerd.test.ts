import { SELF, env, runInDurableObject, runDurableObjectAlarm } from "cloudflare:test";
import { expect, it } from "vitest";
import { ensureNudges, enqueueNudge, pendingNudges, acknowledgeNudge, NUDGE_CAP } from "../../src/device-nudges";
import { decodeDeviceFrame, encodeDeviceFrame } from "../../src/device-room";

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
  await post();
  await expect.poll(() => messages.length).toBe(3);
  const newer = messages[2];
  ws.send(encodeDeviceFrame({s:"chat", k:"nudgeAck"}, new TextEncoder().encode(JSON.stringify(first))));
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

  // Alarm retry also sees the refreshed liveness and redelivers unacked chat-b.
  await runDurableObjectAlarm(room);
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
