import { LoroWebsocketClient } from "loro-websocket";
import { LoroAdaptor } from "loro-adaptors/loro";
import { randomUUID } from "node:crypto";

const base = process.argv[2] ?? "http://127.0.0.1:27640";
const wsBase = base.replace(/^http/, "ws");
const orgId = `org-reset-${randomUUID().slice(0, 8)}`;
const token = `alice@${orgId}`;
const room = `ws3/${orgId}/alice`;
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const stats = async () =>
  (await fetch(`${base}/workspace/${orgId}/stats`, { headers: { authorization: `Bearer ${token}` } })).json();

let failures = 0;
const check = (n, c, d = "") => { console.log(`${c ? "PASS" : "FAIL"}  ${n}${d ? " — " + d : ""}`); if (!c) failures++; };

const c1 = new LoroWebsocketClient({ url: `${wsBase}/workspace/${orgId}/ws?token=${token}` });
await c1.waitConnected();
const a1 = new LoroAdaptor();
await c1.join({ roomId: room, crdtAdaptor: a1 });
const d1 = a1.getDoc();
for (let i = 0; i < 50; i++) { d1.getMap("devices").set(`k${i}`, i); d1.commit(); }
d1.getMap("devices").set("keeper", "before-reset");
d1.commit();
await sleep(200);
const s0 = await stats();
check("log has rows before reset", s0.updateRows > 0, `updateRows=${s0.updateRows}`);

const res = await fetch(`${base}/workspace/${orgId}/reset-log`, {
  method: "POST",
  headers: { authorization: `Bearer ${token}` }
});
const body = await res.json();
check("reset-log ok", res.status === 200 && body.ok === true, JSON.stringify(body));
await sleep(300);
const s1 = await stats();
check("log cleared after reset", s1.updateRows === 0, `updateRows=${s1.updateRows}, snapshotBytes=${s1.snapshotBytes}`);

await sleep(400);
const c2 = new LoroWebsocketClient({ url: `${wsBase}/workspace/${orgId}/ws?token=${token}` });
await c2.waitConnected();
const a2 = new LoroAdaptor();
await c2.join({ roomId: room, crdtAdaptor: a2 });
const d2 = a2.getDoc();
d2.getMap("devices").set("after", "reset-write");
d2.commit();
let persisted = false;
for (let i = 0; i < 60; i++) {
  const s = await stats().catch(() => null);
  if (s && s.updateRows > 0) { persisted = true; break; }
  await sleep(100);
}
check("empty room accepts a fresh join + write", persisted);

c1.close?.(); c2.close?.();
console.log(failures === 0 ? "\nRESET OK" : `\n${failures} FAILED`);
process.exit(failures === 0 ? 0 : 1);
