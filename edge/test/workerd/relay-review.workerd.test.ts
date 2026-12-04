import { env } from "cloudflare:test";
import { describe, expect, it } from "vitest";
import { AUTH_USER_HEADER } from "../../src/env";

const user = "review-owner";
const room = (name: string) => env.CHAT_ROOMS.get(env.CHAT_ROOMS.idFromName(`chat2/${name}`));
import { runInDurableObject } from "cloudflare:test";
const enableRelay = (name: string) =>
  runInDurableObject(room(name), instance => {
    const target = instance as unknown as { env: Record<string, unknown> };
    target.env = { ...target.env, CHAT_RELAY_LAYER: "1" };
  });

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
});
