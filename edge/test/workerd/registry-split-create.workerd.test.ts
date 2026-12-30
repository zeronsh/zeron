/**
 * A chat create too big for one op reaches the room split
 * (crates/doc/src/registry/op_budget.rs `fit_op`): an `upsert` that creates
 * the row, then `update`s with the rest of its fields, same hlc, in one
 * batch. Pushed by a Cloud runner, the room checks every piece against the
 * runner's ownership (registry-runner.ts): a create naming no host is
 * skipped, the batch is still acked, and the later updates land on a row
 * that isn't there. So the host field must lead the split.
 */
import { describe, expect, it } from "vitest";
import { encodeHlc, MAX_OP_BYTES, type Op } from "../../src/registry-core";
import { call, newUser, userBearer } from "./cloud-helpers";

const rand = () => crypto.randomUUID().slice(0, 8);
let clock = 0;

type WireRow = { kind: string; id: string; deleted: boolean; fields: Record<string, unknown> };
type PushReply = { applied: number; rejected?: { kind: string; id: string; error: string }[] };

/** A user and their Cloud device's runner bearer. */
const world = () => {
  const u = newUser("split");
  const cloud = `cloud-${rand()}`;
  return { user: userBearer(u), runner: `Bearer runner:${u.userId}@org1:${cloud}`, cloud };
};

/** The chat's fields: a long title, a big config and a cwd, together over
 * the room's op limit, each piece under it. */
const chatFields = (cloud: string) => ({
  config: { instructions: "keep the tests green\n".repeat(500) },
  cwd: "/workspace/zeron",
  deviceId: cloud,
  title: "Fix login ".repeat(1000)
});

/** The client's split of a create of `chat` with `fields`: an upsert with
 * `first`'s fields, then updates with each of `rest`, all at one hlc. */
const split = (chat: string, cloud: string, fields: Record<string, unknown>, first: string[], ...rest: string[][]): Op[] => {
  const hlc = encodeHlc(Date.now(), clock++, cloud);
  const pick = (keys: string[]) => Object.fromEntries(keys.map((key) => [key, fields[key]]));
  return [
    { kind: "chats", id: chat, op: "upsert", hlc, set: pick(first) },
    ...rest.map((keys): Op => ({ kind: "chats", id: chat, op: "update", hlc, set: pick(keys) }))
  ];
};

const push = async (bearer: string, device: string, ops: Op[]): Promise<PushReply> => {
  const reply = await call("POST", `/registry/org1/push?device=${device}`, bearer, { batch: `b-${rand()}`, ops });
  expect(reply.status, await reply.clone().text()).toBe(200);
  return (await reply.json()) as PushReply;
};

const chatRow = async (bearer: string, chat: string): Promise<WireRow | undefined> =>
  ((await (await call("GET", "/registry/org1/rows", bearer)).json()) as { rows: WireRow[] }).rows.find(
    (row) => row.kind === "chats" && row.id === chat
  );

describe("a Cloud runner's split chat create", () => {
  it("stores the whole row when the creating piece names the host", async () => {
    const { user, runner, cloud } = world();
    const chat = `c-${rand()}`;
    const fields = chatFields(cloud);
    const whole: Op = { kind: "chats", id: chat, op: "upsert", hlc: encodeHlc(Date.now(), 0, cloud), set: fields };
    expect(JSON.stringify(whole).length).toBeGreaterThan(MAX_OP_BYTES);
    const ops = split(chat, cloud, fields, ["deviceId", "title"], ["config"], ["cwd"]);
    for (const op of ops) expect(JSON.stringify(op).length).toBeLessThanOrEqual(MAX_OP_BYTES);

    const reply = await push(runner, cloud, ops);
    expect(reply.rejected).toBeUndefined();
    expect(reply.applied).toBe(3);
    const row = await chatRow(user, chat);
    expect(row?.deleted).toBe(false);
    expect(row?.fields).toEqual(fields);
    expect(row?.fields.deviceId).toBe(cloud);
  });

  it("skips the create, and the row is lost, when the host comes in a later piece", async () => {
    // Fields in key order, as before the fix: `config` closes the first
    // piece and `deviceId` goes in an update of a row that isn't there.
    const { user, runner, cloud } = world();
    const chat = `c-${rand()}`;
    const fields = chatFields(cloud);
    const reply = await push(runner, cloud, split(chat, cloud, fields, ["config"], ["cwd", "deviceId"], ["title"]));
    expect(reply.applied).toBe(0);
    expect(reply.rejected).toEqual([{ kind: "chats", id: chat, error: "the row would not be hosted by this runner" }]);
    expect(await chatRow(user, chat)).toBeUndefined();
  });
});
