// design-lab/web/workspace.js pure logic (lane 29): routes, the link
// fragment, identity-partitioned outbox with no credentials, inverse ops,
// optimistic preview, movable/resizable rules and the offline handoff file.
// Run: node --test design-lab/tests/web_workspace_js_test.cjs
"use strict";
const test = require("node:test");
const assert = require("node:assert/strict");
const path = require("node:path");
const W = require(path.join(__dirname, "..", "web", "workspace.js"));

class Store {
  constructor() { this.m = new Map(); }
  getItem(k) { return this.m.has(k) ? this.m.get(k) : null; }
  setItem(k, v) { this.m.set(k, String(v)); }
  removeItem(k) { this.m.delete(k); }
  key(i) { return [...this.m.keys()][i] ?? null; }
  get length() { return this.m.size; }
}

const ROOTS = [{
  id: "home", v: 3, nodes: [
    { id: "home", d: 0, t: "frame", name: "Home", box: { x: 100, y: 50, w: 390, h: 844 }, n: 3, shape: { k: "rect", r: [0, 0, 0, 0] }, fill: [{ k: "solid", color: "#FFFFFFFF" }] },
    { id: "title", p: "home", d: 1, t: "text", name: "Title", box: { x: 120, y: 80, w: 200, h: 30 }, text: { s: "Hello", size: 20 } },
    { id: "row", p: "home", d: 1, t: "frame", name: "Row", lay: "horizontal", box: { x: 120, y: 200, w: 300, h: 48 }, n: 1, shape: { k: "rect", r: [0, 0, 0, 0] }, flow: { g: 8, p: [0, 0, 0, 0], hug: 2 } },
    { id: "chip", p: "row", d: 2, t: "rectangle", name: "Chip", box: { x: 120, y: 200, w: 80, h: 48 }, shape: { k: "rect", r: [8, 8, 8, 8] }, fl: 1 },
  ],
}];

test("routes and link fragment", () => {
  assert.deepEqual(W.route("/w/abc123"), { page: "editor", sid: "abc123" });
  assert.deepEqual(W.route("/w/abc123/"), { page: "editor", sid: "abc123" });
  assert.deepEqual(W.route("/w/"), { page: "home" });
  assert.deepEqual(W.route("/w/../etc"), { page: "home" });
  assert.equal(W.parseHash("#k=" + "a".repeat(32)), "a".repeat(32));
  assert.equal(W.parseHash("#x=1&k=" + "b".repeat(32)), "b".repeat(32));
  assert.equal(W.parseHash("#k=short"), null);
  assert.equal(W.parseHash(""), null);
});

test("outbox is partitioned by identity and never stores credentials", () => {
  const s = new Store();
  const a = new W.Outbox(s, "s1", "idA");
  a.push({ op: "update", id: "title", props: { content: "Hi" }, was: { content: "Hello" }, label: "Edit text", token: 9 }, 4);
  assert.equal(a.size, 1);
  const raw = s.getItem(W.outboxKey("s1", "idA"));
  assert.ok(raw && !/token/i.test(raw), "the token field was dropped");
  assert.equal(JSON.parse(raw).base, 4);
  const b = new W.Outbox(s, "s1", "idB");
  assert.equal(b.size, 0, "another identity starts empty");
  assert.deepEqual(W.foreignOutboxes(s, "s1", "idB"), [W.outboxKey("s1", "idA")]);
  assert.deepEqual(W.foreignOutboxes(s, "s1", "idA"), []);
  // A credential smuggled in a prop is refused, not stored.
  assert.throws(() => a.push({ op: "update", id: "x", props: { token: "abc" } }, 4), /credential/);
  const again = new W.Outbox(s, "s1", "idA");
  assert.equal(again.size, 1, "survives reload");
  again.shift(1);
  assert.equal(s.getItem(W.outboxKey("s1", "idA")), null, "empty outbox removed");
});

test("outbox caps its size and drops unreadable data", () => {
  const s = new Store();
  s.setItem(W.outboxKey("s", "i"), "{not json");
  const o = new W.Outbox(s, "s", "i");
  assert.equal(o.size, 0);
  for (let i = 0; i < 500; i++) o.push({ op: "update", id: "n" + i, props: { x: i } }, 1);
  assert.throws(() => o.push({ op: "update", id: "z", props: { x: 1 } }, 1), /Too many/);
});

test("inverse ops swap props and was", () => {
  const inv = W.inverse({ op: "update", id: "t", props: { content: "B", fill: "#000000FF" }, was: { content: "A" }, label: "Edit" });
  assert.deepEqual(inv.props, { content: "A" });
  assert.deepEqual(inv.was, { content: "B" });
  assert.equal(W.inverse({ op: "delete", id: "t" }), null);
  assert.equal(W.inverse({ op: "update", id: "t", props: { fill: "#000000FF" }, was: {} }), null);
});

test("movable and resizable follow layout", () => {
  const m = W.indexItems(ROOTS);
  assert.equal(W.movable(m.byId.get("home"), m.byId), true);
  assert.equal(W.movable(m.byId.get("title"), m.byId), true);
  assert.equal(W.movable(m.byId.get("chip"), m.byId), false, "in a flex row");
  assert.equal(Boolean(W.resizable(m.byId.get("row"), m.byId)), false, "hugs its content");
  assert.equal(Boolean(W.resizable(m.byId.get("chip"), m.byId)), false, "fills its row");
  assert.deepEqual(W.docPos(m.byId.get("title"), m.byId), { x: 20, y: 30 });
});

test("applyLocal previews moves, text, fill, opacity and delete", () => {
  const m = W.indexItems(ROOTS);
  W.applyLocal(m, { op: "update", id: "home", props: { x: 110, y: 60 } });
  assert.equal(m.byId.get("home").box.x, 110);
  assert.equal(m.byId.get("title").box.x, 130, "children move with their parent");
  assert.equal(m.byId.get("chip").box.y, 210);
  W.applyLocal(m, { op: "update", id: "title", props: { content: "Welcome", fill: "#FF0000" } });
  assert.equal(m.byId.get("title").text.s, "Welcome");
  assert.equal(W.solidOf(m.byId.get("title")), "#FF0000FF");
  W.applyLocal(m, { op: "update", id: "title", props: { opacity: 0.5, enabled: false } });
  assert.equal(m.byId.get("title").op, 0.5);
  assert.equal(m.byId.get("title").hidden, true);
  W.applyLocal(m, { op: "delete", id: "row" });
  assert.equal(m.byId.has("row"), false);
  assert.equal(m.byId.has("chip"), false, "subtree goes too");
  assert.equal(m.byId.get("home").n, 1, "parent's count updated");
  assert.equal(W.applyLocal(m, { op: "update", id: "gone", props: { x: 1 } }), false);
  // The original scene isn't touched (copies).
  assert.equal(ROOTS[0].nodes[0].box.x, 100);
});

test("handoff file carries changes and base, never credentials", () => {
  const text = W.handoffFile({ did: "d1", name: "Shop", base: 7, owner: "Ana", identity: "Dana (invited)" },
    [{ op: "update", id: "title", props: { content: "Hi" }, was: { content: "Hello" }, label: "Edit", token: 3 }]);
  const f = JSON.parse(text);
  assert.equal(f.format, W.HANDOFF);
  assert.equal(f.base, 7);
  assert.equal(f.ops.length, 1);
  assert.equal(f.ops[0].label, undefined);
  assert.ok(!/"(token|bearer|auth|session)"\s*:/i.test(text));
});

test("colours", () => {
  assert.equal(W.hex6("#AABBCCFF"), "#aabbcc");
  assert.equal(W.hex6(null), "#000000");
  assert.equal(W.rgba("#FF000080"), "rgba(255,0,0,0.502)");
  assert.equal(W.rgba("red"), "transparent");
  assert.equal(W.ago(1000, 1030), "now");
  assert.equal(W.ago(1000, 1000 + 7200), "2h");
});

test("server lists arrive as arrays even when Luau sent {}", () => {
  const r = W.lists(JSON.parse('{"changed":{},"feed":{},"removed":{},"conflicts":{},"lease":{},"rights":{},' +
    '"roots":[{"id":"home","nodes":[{"id":"a","fill":{},"stroke":{"dash":{}},"box":{}}]}],"version":3}'));
  assert.deepEqual(r.changed, []);
  assert.deepEqual(r.feed, []);
  assert.deepEqual(r.conflicts, []);
  assert.deepEqual(r.roots[0].nodes[0].fill, []);
  assert.deepEqual(r.roots[0].nodes[0].stroke.dash, []);
  assert.ok(!Array.isArray(r.lease) && !Array.isArray(r.rights) && !Array.isArray(r.roots[0].nodes[0].box), "objects stay objects");
  assert.equal(W.lists(JSON.parse('{"feed":4}')).feed, 4, "state's feed head is a number");
  // a design with no pictures yet, an edit that laid nothing out (seen from the real engine)
  const st = W.lists(JSON.parse('{"pictures":{},"scene":{},"more":{},"df":{"type":"gradient","colors":{}}}'));
  assert.deepEqual(st.pictures, []);
  assert.deepEqual(st.scene, []);
  assert.deepEqual(st.more, []);
  assert.deepEqual(st.df.colors, []);
});

test("document fills draw as the canvas paints them", () => {
  const pics = new Map([["media:k1", "k1"]]);
  assert.deepEqual(W.paintsOf("#2563eb", pics), [{ k: "solid", color: "#2563EBFF" }]);
  assert.deepEqual(W.paintsOf(false, pics), []);
  const g = W.paintsOf({ type: "gradient", gradientType: "radial", colors: ["#000000", { color: "#FFFFFF80", position: 0.25 }] }, pics)[0];
  assert.equal(g.k, "radial");
  assert.deepEqual(g.stops.map((s) => s.pos), [0, 0.25].sort());
  assert.equal(W.paintsOf({ type: "image", url: "media:k1", mode: "contain" }, pics)[0].src, "img:k1");
  assert.equal(W.paintsOf({ type: "image", url: "nope.png" }, pics)[0].src, "missing:nope.png");
  assert.equal(W.paintsOf(["#000000", "#FFFFFF"], pics).length, 2);
});

test("fill kinds: what the editor offers, and what it only shows", () => {
  assert.equal(W.fillKind(undefined), "locked");
  assert.equal(W.fillKind(false), "none");
  assert.equal(W.fillKind("#000000FF"), "solid");
  assert.equal(W.fillKind("$color.primary"), "variable");
  assert.equal(W.fillKind({ type: "gradient", colors: [] }), "linear");
  assert.equal(W.fillKind({ type: "gradient", gradientType: "angular", colors: [] }), "angular");
  assert.equal(W.fillKind({ type: "image", url: "x" }), "image");
  assert.equal(W.fillKind(["#000000", "#FFFFFF"]), "several");
  assert.deepEqual(W.stopsOf("#112233", "#112233"), [{ color: "#112233FF", position: 0 }, { color: "#FFFFFFFF", position: 1 }]);
});

test("a fill edit previews locally and remembers the document form for the next was", () => {
  const model = W.indexItems([{ id: "home", nodes: [{ id: "cta", d: 0, box: { x: 0, y: 0, w: 10, h: 10 }, shape: { k: "rect" }, fill: [{ k: "solid", color: "#000000FF" }], df: "#000000FF" }] }]);
  const grad = { type: "gradient", gradientType: "linear", rotation: 45, colors: [{ color: "#FF0000FF", position: 0 }, { color: "#0000FFFF", position: 1 }] };
  W.applyLocal(model, { op: "update", id: "cta", props: { fill: grad } });
  const it = model.byId.get("cta");
  assert.equal(it.fill[0].k, "linear");
  assert.equal(it.fill[0].rot, 45);
  assert.deepEqual(it.df, grad);
  W.applyLocal(model, { op: "update", id: "cta", props: { fill: "$brand" } });
  assert.equal(it.fill[0].k, "linear", "a variable waits for the service's scene");
  assert.equal(it.df, "$brand");
});

test("per-field conflicts narrow the change to that field", () => {
  const op = { op: "update", id: "cta", props: { fill: "#00FF00FF", x: 4 }, was: { fill: "#0000FFFF", x: 0 }, label: "Edit" };
  assert.deepEqual(W.narrowOp(op, "fill"), { op: "update", id: "cta", props: { fill: "#00FF00FF" }, was: { fill: "#0000FFFF" }, label: "Edit" });
  assert.equal(W.narrowOp({ op: "delete", id: "x" }, "name").op, "delete");
});

test("shared with me: names kept per browser, never a credential", () => {
  const store = new Map();
  const s = { getItem: (k) => (store.has(k) ? store.get(k) : null), setItem: (k, v) => store.set(k, String(v)), removeItem: (k) => store.delete(k) };
  W.rememberShare(s, "ab12", "Shop", "editor");
  W.rememberShare(s, "cd34", "Landing", "viewer");
  W.rememberShare(s, "ab12", "Shop v2", "editor");
  const list = W.readShares(s);
  assert.deepEqual(list.map((x) => x.sid), ["ab12", "cd34"], "latest first, no duplicates");
  assert.equal(list[0].name, "Shop v2");
  assert.ok(!/token|bearer|session|auth|"k"/i.test(store.get("zw:shares")));
  W.rememberShare(s, "../x", "bad", "editor");
  assert.ok(!store.get("zw:shares").includes("../x"), "only share ids are kept");
  W.forgetShare(s, "ab12");
  W.forgetShare(s, "cd34");
  assert.equal(store.has("zw:shares"), false, "nothing left behind");
});

test("which answers end this tab's sight of the live workspace", () => {
  assert.equal(W.accessEnded(401, "no_session"), "invite");
  assert.equal(W.accessEnded(403, "no_session"), "invite");
  assert.equal(W.accessEnded(403, "no_access"), "invite");
  assert.equal(W.accessEnded(403, "no_workspace"), "review");
  assert.equal(W.accessEnded(403, "no_edit"), null, "watching only keeps reading");
  assert.equal(W.accessEnded(409, "edit_locked"), null);
  assert.equal(W.accessEnded(200, undefined), null);
});

test("paints carry only numbers and known kinds to the canvas style", () => {
  const p = W.paintOf({ type: "gradient", gradientType: "x);background:url(//e)", rotation: "0deg);background:url(//e)//",
    colors: [{ color: "#FF0000", position: "1);" }, { color: "#0000FF", position: 9 }] }, new Map());
  assert.equal(p.k, "linear");
  assert.equal(p.rot, 0);
  assert.deepEqual(p.stops.map((s) => s.pos), [0, 1]);
});

test("quick changes to one node join while unsent, never once on their way", () => {
  const store = new Map();
  const s = { getItem: (k) => (store.has(k) ? store.get(k) : null), setItem: (k, v) => store.set(k, String(v)), removeItem: (k) => store.delete(k) };
  const box = new W.Outbox(s, "ab12", "k");
  box.push({ op: "update", id: "cta", props: { fill: "#111111FF" }, was: { fill: "#2563EBFF" }, label: "Fill" }, 3);
  box.push({ op: "update", id: "cta", props: { fill: "#222222FF", x: 5 }, was: { fill: "#111111FF", x: 0 }, label: "Fill" }, 3);
  assert.equal(box.size, 1, "joined");
  assert.deepEqual(box.ops[0].props, { fill: "#222222FF", x: 5 });
  assert.deepEqual(box.ops[0].was, { fill: "#2563EBFF", x: 0 }, "the first was of each field is kept");
  box.push({ op: "update", id: "cta", props: { fill: "#333333FF" }, was: { fill: "#222222FF" } }, 3, 1);
  assert.equal(box.size, 2, "the first is on its way: a new op");
  assert.equal(box.ops[1].was.fill, "#222222FF");
  box.push({ op: "update", id: "other", props: { x: 1 }, was: { x: 0 } }, 3);
  box.push({ op: "update", id: "cta", props: { fill: "#444444FF" }, was: { fill: "#333333FF" } }, 3, Infinity);
  assert.equal(box.size, 4, "another node, and an explicit decision, stay apart");
});
