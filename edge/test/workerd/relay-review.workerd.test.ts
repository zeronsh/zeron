import { env, runInDurableObject } from "cloudflare:test";
import { describe, expect, it } from "vitest";
import { decodeFrame, encodeFrame, FRAME, type Frame } from "../../src/chat-frames";
import { AUTH_USER_HEADER } from "../../src/env";

const user = "review-owner";
const room = (name: string) => env.CHAT_ROOMS.get(env.CHAT_ROOMS.idFromName(`chat2/${name}`));
const enableRelay = (name: string) =>
  runInDurableObject(room(name), instance => {
    const target = instance as unknown as { env: Record<string, unknown> };
    target.env = { ...target.env, CHAT_RELAY_LAYER: "1" };
  });

const connect = async (name: string, device: string) => {
  const response = await room(name).fetch(`https://chat/ws?device=${device}&chatId=${name}`, {
    headers: { [AUTH_USER_HEADER]: user, upgrade: "websocket" }
  });
  const socket = response.webSocket!;
  socket.accept();
  socket.binaryType = "arraybuffer";
  const frames: Frame[] = [];
  const waiters: Array<() => void> = [];
  socket.addEventListener("message", event => {
    const frame = decodeFrame(new Uint8Array(event.data as ArrayBuffer));
    if (frame) frames.push(frame);
    waiters.splice(0).forEach(wake => wake());
  });
  const nextOf = async (type: Frame["type"], ms = 3000): Promise<Frame> => {
    const deadline = Date.now() + ms;
    for (;;) {
      const index = frames.findIndex(f => f.type === type);
      if (index >= 0) return frames.splice(index, 1)[0]!;
      const left = deadline - Date.now();
      if (left <= 0) throw new Error(`timed out waiting for frame ${type}`);
      await Promise.race([
        new Promise<void>(resolve => waiters.push(resolve)),
        new Promise<void>(resolve => setTimeout(resolve, left))
      ]);
    }
  };
  const sendFrame = (type: Frame["type"], header: Record<string, unknown>, payload?: Uint8Array) => {
    const frame = encodeFrame(type, header, payload);
    socket.send(frame.buffer.slice(frame.byteOffset, frame.byteOffset + frame.byteLength) as ArrayBuffer);
  };
  sendFrame(FRAME.hello, { cursor: 0, device });
  const state = await nextOf(FRAME.state);
  return { socket, state, nextOf, sendFrame };
};

const VV_PEER1_AT_10 = "AQEU";
const VV_PEER1_AT_3 = "AQEG";
const VV_PEER2_AT_3 = "AQIG";
const VV_MERGED = "AgEUAgY=";

const post = (name: string, query: string, frontier: string, fill: number) =>
  room(name).fetch(`https://chat/checkpoint?${query}`, {
    method: "POST",
    headers: { [AUTH_USER_HEADER]: user, "x-chat2-frontier": frontier },
    body: new Uint8Array(64).fill(fill)
  });

describe("relay checkpoints", () => {
  it("a non-relay checkpoint can't replace a relay-era one with less", async () => {
    const name = crypto.randomUUID();
    await enableRelay(name);
    const cloud = await post(name, "seqCovered=0&atFloor=1", VV_PEER1_AT_10, 9);
    await cloud.arrayBuffer();
    expect(cloud.status).toBe(200);
    const viewer = await post(name, "seqCovered=0", VV_PEER1_AT_3, 3);
    await viewer.arrayBuffer();
    const held = await room(name).fetch("https://chat/checkpoint", { headers: { [AUTH_USER_HEADER]: user } });
    const body = new Uint8Array(await held.arrayBuffer());
    expect(body[0]).toBe(9);
  });

  it("stored-room checkpoints reject stale or non-covering frontiers and accept a merged frontier", async () => {
    const name = crypto.randomUUID();
    const first = await post(name, "seqCovered=0", VV_PEER1_AT_10, 9);
    await first.arrayBuffer();
    expect(first.status).toBe(200);
    const regressed = await post(name, "seqCovered=0", VV_PEER1_AT_3, 3);
    expect(regressed.status).toBe(409);
    expect(await regressed.json()).toEqual({ error: "stale" });
    const divergent = await post(name, "seqCovered=0", VV_PEER2_AT_3, 4);
    expect(divergent.status).toBe(409);
    expect(await divergent.json()).toEqual({ error: "stale" });
    const held = await room(name).fetch("https://chat/checkpoint", { headers: { [AUTH_USER_HEADER]: user } });
    expect(new Uint8Array(await held.arrayBuffer())[0]).toBe(9);
    const merged = await post(name, "seqCovered=0", VV_MERGED, 7);
    await merged.arrayBuffer();
    expect(merged.status).toBe(200);
    const updated = await room(name).fetch("https://chat/checkpoint", { headers: { [AUTH_USER_HEADER]: user } });
    expect(new Uint8Array(await updated.arrayBuffer())[0]).toBe(7);
  });

  it("notifies connected stored-room readers when a recovery checkpoint lands without a follow-up row", async () => {
    const name = crypto.randomUUID();
    const writer = await connect(name, "writer");
    const reader = await connect(name, "reader");
    let writerClosed = false;
    writer.socket.addEventListener("close", () => {
      writerClosed = true;
    });
    const readerClosed = new Promise<number>(resolve =>
      reader.socket.addEventListener("close", event => resolve(event.code))
    );

    const recovery = await post(name, "seqCovered=0&notify=1&device=writer", VV_PEER1_AT_10, 42);
    expect(recovery.status).toBe(200);
    await recovery.arrayBuffer();

    expect(await readerClosed).toBe(1012);
    expect(writerClosed).toBe(false);

    const reconnected = await connect(name, "reader");
    expect(reconnected.state.header).toMatchObject({ headSeq: 0, checkpointSeq: 0, checkpointSize: 64 });
    expect(Array.from(reconnected.state.payload)).toEqual([1, 1, 20]);

    const fetched = await room(name).fetch("https://chat/checkpoint", { headers: { [AUTH_USER_HEADER]: user } });
    expect(fetched.status).toBe(200);
    expect(new Uint8Array(await fetched.arrayBuffer())[0]).toBe(42);

    writer.socket.close();
    reconnected.socket.close();
  });
});
