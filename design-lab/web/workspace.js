/* Design Lab web workspace (lane 29, audit 018/213/214).
 * A light browser editor served by the Lab's loopback review server at
 * /w/<sid>. It never stores a credential: the bearer lives in
 * sessionStorage ("zr:" + sid, lane 28), unsent changes in localStorage
 * partitioned by identity, and the offline handoff file carries changes
 * and the base version only.
 */
"use strict";

(function () {
  // ── pure helpers (also run under node for tests) ────────────────────────

  const HANDOFF = "zeron-web-handoff/1";
  const MAX_OUTBOX = 500;
  const SEND_BATCH = 50;
  const FORBIDDEN = ["token", "bearer", "auth", "session", "authorization"];

  function parseHash(hash) {
    const m = /(?:^#|&)k=([0-9a-fA-F]{32})(?:&|$)/.exec(hash || "");
    return m ? m[1] : null;
  }

  // Luau encodes an empty table as {}: every list the server sends comes
  // back as an array, however empty.
  const LIST_KEYS = new Set(["changed", "removed", "feed", "conflicts", "more", "snapshots", "here", "roots",
    "nodes", "applied", "fill", "stops", "parts", "dash", "r", "pictures", "scene", "colors"]);

  function lists(v, key) {
    if (Array.isArray(v)) {
      for (let i = 0; i < v.length; i++) v[i] = lists(v[i]);
      return v;
    }
    if (v && typeof v === "object") {
      const ks = Object.keys(v);
      if (ks.length === 0 && key !== undefined && LIST_KEYS.has(key)) return [];
      for (const k of ks) v[k] = lists(v[k], k);
    }
    return v;
  }

  function route(pathname) {
    const m = /^\/w\/([0-9a-f]{1,32})\/?$/.exec(pathname || "");
    if (m) return { page: "editor", sid: m[1] };
    return { page: "home" };
  }

  function outboxKey(sid, idkey) {
    return "zw:" + sid + ":" + idkey + ":outbox";
  }

  // Ops as they may be kept: only the fields the server reads.
  function cleanOp(op) {
    if (!op || typeof op !== "object" || typeof op.id !== "string") return null;
    if (op.op === "delete") return { op: "delete", id: op.id, was: op.was ? { name: op.was.name } : undefined, label: op.label };
    if (op.op !== "update" || !op.props || typeof op.props !== "object") return null;
    const props = {};
    const was = {};
    for (const k of Object.keys(op.props)) props[k] = op.props[k];
    if (op.was) for (const k of Object.keys(op.was)) if (op.was[k] !== undefined) was[k] = op.was[k];
    return { op: "update", id: op.id, props, was, label: op.label };
  }

  // Unsent changes for one identity on one design. `store` is localStorage
  // or a stand-in with getItem/setItem/removeItem.
  class Outbox {
    constructor(store, sid, idkey) {
      this.store = store;
      this.key = outboxKey(sid, idkey);
      this.sid = sid;
      this.idkey = idkey;
      this.data = this.read();
    }
    read() {
      try {
        const v = JSON.parse(this.store.getItem(this.key) || "null");
        if (v && Array.isArray(v.ops)) return { base: v.base || 0, ops: v.ops.map(cleanOp).filter(Boolean), at: v.at || 0 };
      } catch (e) { /* unreadable: start empty */ }
      return { base: 0, ops: [], at: 0 };
    }
    write() {
      if (this.data.ops.length === 0) {
        this.store.removeItem(this.key);
        return;
      }
      const text = JSON.stringify({ base: this.data.base, ops: this.data.ops, at: this.data.at });
      for (const f of FORBIDDEN) if (new RegExp('"' + f + '"', "i").test(text)) throw new Error("refusing to store a credential");
      this.store.setItem(this.key, text);
    }
    get ops() { return this.data.ops; }
    get size() { return this.data.ops.length; }
    // `sending` is how many ops at the head are on their way: those are never
    // changed. A change to a node whose last queued change is still here
    // joins it, keeping the first `was` of each field: the server checks the
    // pair as one change against what this browser saw before either.
    push(op, base, sending) {
      const c = cleanOp(op);
      if (!c) throw new Error("bad op");
      const last = this.data.ops[this.data.ops.length - 1];
      if (c.op === "update" && last && last.op === "update" && last.id === c.id && this.data.ops.length > (sending || 0)) {
        const was = Object.assign({}, c.was || {}, last.was || {});
        last.props = Object.assign({}, last.props, c.props);
        if (Object.keys(was).length) last.was = was;
        if (c.label) last.label = c.label;
        this.data.at = Date.now();
        this.write();
        return;
      }
      if (this.data.ops.length >= MAX_OUTBOX) throw new Error("Too many unsent changes. Download them, then discard");
      if (this.data.ops.length === 0) this.data.base = base || 0;
      this.data.ops.push(c);
      this.data.at = Date.now();
      this.write();
    }
    // Drops the first `n` ops (sent, applied or refused for good).
    shift(n) {
      this.data.ops.splice(0, n);
      this.write();
    }
    remove(indexes) {
      const drop = new Set(indexes);
      this.data.ops = this.data.ops.filter((_, i) => !drop.has(i));
      this.write();
    }
    clear() {
      this.data.ops = [];
      this.write();
    }
  }

  // Outboxes other identities left in this browser for this design: never
  // replayed, offered for download or discard only.
  function foreignOutboxes(store, sid, idkey) {
    const out = [];
    const prefix = "zw:" + sid + ":";
    for (let i = 0; i < store.length; i++) {
      const k = store.key(i);
      if (k && k.startsWith(prefix) && k.endsWith(":outbox") && k !== outboxKey(sid, idkey)) out.push(k);
    }
    return out;
  }

  function inverse(op) {
    if (op.op !== "update") return null;
    const props = {};
    const was = {};
    for (const k of Object.keys(op.props)) {
      if (op.was && op.was[k] !== undefined) {
        props[k] = op.was[k];
        was[k] = op.props[k];
      }
    }
    return Object.keys(props).length ? { op: "update", id: op.id, props, was, label: "Undo " + (op.label || "edit") } : null;
  }

  function handoffFile(info, ops) {
    const file = {
      format: HANDOFF,
      did: info.did,
      docId: info.docId || undefined,
      name: info.name,
      base: info.base,
      owner: info.owner,
      identity: info.identity,
      at: new Date().toISOString(),
      ops: ops.map(cleanOp).filter(Boolean).map((o) => { delete o.label; return o; }),
    };
    const text = JSON.stringify(file, null, 2);
    for (const f of FORBIDDEN) if (new RegExp('"' + f + '"\\s*:', "i").test(text)) throw new Error("refusing to write a credential");
    return text;
  }

  // ── the scene model: flat items in paint order (engine/scene.luau) ──────

  function indexItems(roots) {
    const items = [];
    const byId = new Map();
    for (const r of roots) {
      for (const it of r.nodes || []) {
        const c = Object.assign({}, it, { box: Object.assign({}, it.box), root: r.id });
        if (it.text) c.text = Object.assign({}, it.text);
        if (it.fill) c.fill = it.fill.map((p) => Object.assign({}, p));
        items.push(c);
        byId.set(c.id, c);
      }
    }
    return { items, byId };
  }

  // A node may be moved freely when it isn't laid out by a flex parent.
  function movable(it, byId) {
    if (it.xf || it.rot) return false;
    if (!it.p) return true;
    const parent = byId.get(it.p);
    if (!parent) return false;
    return !parent.lay || it.abs === true;
  }

  function resizable(it, byId) {
    if (!it.shape || it.shape.k === "path") return false;
    if (it.fl) return false;
    if (it.flow && it.flow.hug) return false;
    return movable(it, byId) || (it.p && byId.get(it.p) && byId.get(it.p).lay);
  }

  // Document x/y of a free node: relative to its parent's box.
  function docPos(it, byId) {
    const parent = it.p ? byId.get(it.p) : null;
    return { x: it.box.x - (parent ? parent.box.x : 0), y: it.box.y - (parent ? parent.box.y : 0) };
  }

  function descendants(model, it) {
    const i = model.items.indexOf(it);
    return i < 0 ? [] : model.items.slice(i + 1, i + 1 + (it.n || 0));
  }

  function solidOf(it) {
    for (const p of it.fill || []) if (p.k === "solid") return p.color;
    for (const p of it.fill || []) if (p.stops && p.stops.length) return p.stops[0].color;
    return null;
  }

  // ── fills as the document has them (`df`) ───────────────────────────────

  function hexA(c) {
    if (typeof c !== "string") return null;
    if (/^#[0-9a-fA-F]{6}$/.test(c)) return c.toUpperCase() + "FF";
    if (/^#[0-9a-fA-F]{8}$/.test(c)) return c.toUpperCase();
    return null;
  }

  // One document paint as the canvas draws it (engine/scene.luau's paint).
  function paintOf(v, pics) {
    if (typeof v === "string") { const c = hexA(v); return c ? { k: "solid", color: c } : null; }
    if (!v || typeof v !== "object" || v.enabled === false) return null;
    const op = typeof v.opacity === "number" && v.opacity < 1 ? v.opacity : undefined;
    if (v.type === "color") { const c = hexA(v.color); return c ? { k: "solid", color: c, op } : null; }
    if (v.type === "gradient") {
      const raw = Array.isArray(v.colors) ? v.colors : [];
      const stops = raw.map((st, i) => {
        const even = raw.length > 1 ? i / (raw.length - 1) : 0;
        const c = hexA(typeof st === "string" ? st : st && st.color);
        const at = st && Number.isFinite(st.position) ? Math.min(1, Math.max(0, st.position)) : even;
        return c ? { color: c, pos: at } : null;
      }).filter(Boolean).sort((a, b) => a.pos - b.pos);
      const kind = v.gradientType === "radial" || v.gradientType === "angular" ? v.gradientType : "linear";
      return stops.length >= 2 ? { k: kind, stops, rot: Number.isFinite(v.rotation) ? v.rotation : 0, op } : null;
    }
    if (v.type === "image") {
      const key = pics && pics.get(v.url);
      return { k: "image", src: key ? "img:" + key : "missing:" + v.url, mode: v.mode === "contain" || v.mode === "stretch" ? v.mode : "cover", op };
    }
    return null;
  }

  function paintsOf(df, pics) {
    if (df === false || df === null || df === undefined) return [];
    return (Array.isArray(df) ? df : [df]).map((p) => paintOf(p, pics)).filter(Boolean);
  }

  // What the fill editor offers for a document fill.
  function fillKind(df) {
    if (df === undefined) return "locked"; // drawn from a component: not editable here
    if (df === false || df === null || (Array.isArray(df) && df.length === 0)) return "none";
    const list = Array.isArray(df) ? df : [df];
    if (list.length > 1) return "several";
    const v = list[0];
    if (typeof v === "string") return v[0] === "$" ? "variable" : "solid";
    if (!v || typeof v !== "object") return "other";
    if (v.type === "color") return typeof v.color === "string" && v.color[0] === "$" ? "variable" : "solid";
    if (v.type === "gradient") return ["linear", "radial", "angular"].includes(v.gradientType || "linear") ? (v.gradientType || "linear") : "other";
    if (v.type === "image") return "image";
    return "other";
  }

  // The stops of a gradient fill, or two stops made from a colour.
  function stopsOf(df, fallback) {
    const v = Array.isArray(df) ? df[0] : df;
    if (v && v.type === "gradient" && Array.isArray(v.colors) && v.colors.length >= 2) {
      return v.colors.map((st, i) => ({
        color: hexA(typeof st === "string" ? st : st.color) || "#000000FF",
        position: typeof st === "object" && typeof st.position === "number" ? st.position : i / (v.colors.length - 1),
      }));
    }
    return [{ color: hexA(fallback) || "#D9D9D9FF", position: 0 }, { color: "#FFFFFFFF", position: 1 }];
  }

  // The part of an update about one field (a per-field conflict).
  function narrowOp(op, field) {
    if (!op || op.op !== "update" || !op.props || !(field in op.props)) return op;
    const was = {};
    if (op.was && op.was[field] !== undefined) was[field] = op.was[field];
    return { op: "update", id: op.id, props: { [field]: op.props[field] }, was, label: op.label };
  }

  // ── designs shared with this browser (no credentials kept) ──────────────

  const SHARES = "zw:shares";

  function readShares(store) {
    try {
      const v = JSON.parse(store.getItem(SHARES) || "[]");
      return Array.isArray(v) ? v.filter((x) => x && typeof x.sid === "string" && /^[0-9a-f]{1,32}$/.test(x.sid)).slice(0, 50) : [];
    } catch (e) {
      return [];
    }
  }

  function rememberShare(store, sid, name, role) {
    if (typeof sid !== "string" || !/^[0-9a-f]{1,32}$/.test(sid)) return readShares(store);
    const list = readShares(store).filter((x) => x.sid !== sid);
    list.unshift({ sid, name: String(name || "").slice(0, 120), role: role === "editor" ? "editor" : "viewer", at: Date.now() });
    store.setItem(SHARES, JSON.stringify(list.slice(0, 50)));
    return list;
  }

  function forgetShare(store, sid) {
    const list = readShares(store).filter((x) => x.sid !== sid);
    if (list.length) store.setItem(SHARES, JSON.stringify(list)); else store.removeItem(SHARES);
    return list;
  }

  // Applies one op to the local model (an optimistic preview; the server's
  // layout replaces it on the next sync).
  function applyLocal(model, op) {
    const it = model.byId.get(op.id);
    if (!it) return false;
    if (op.op === "delete") {
      const gone = [it].concat(descendants(model, it));
      const ids = new Set(gone.map((g) => g.id));
      model.items = model.items.filter((x) => !ids.has(x.id));
      for (const id of ids) model.byId.delete(id);
      const items = model.items;
      for (let i = 0; i < items.length; i++) {
        if (!items[i].n) continue;
        let n = 0;
        for (let j = i + 1; j < items.length && items[j].d > items[i].d; j++) n++;
        items[i].n = n;
      }
      return true;
    }
    const p = op.props || {};
    if ("x" in p || "y" in p) {
      const cur = docPos(it, model.byId);
      const dx = ("x" in p ? p.x : cur.x) - cur.x;
      const dy = ("y" in p ? p.y : cur.y) - cur.y;
      for (const x of [it].concat(descendants(model, it))) {
        x.box.x += dx;
        x.box.y += dy;
      }
    }
    if ("width" in p) it.box.w = Math.max(0, p.width);
    if ("height" in p) it.box.h = Math.max(0, p.height);
    if ("name" in p) it.name = p.name;
    if ("content" in p && it.text) it.text.s = p.content;
    if ("opacity" in p) it.op = p.opacity >= 1 ? undefined : p.opacity;
    if ("enabled" in p) it.hidden = p.enabled === false;
    if ("fill" in p) {
      // A variable can't be resolved here: the service's scene shows it.
      const unresolved = typeof p.fill === "string" && p.fill[0] === "$";
      if (!unresolved) {
        it.fill = paintsOf(p.fill, model.pics);
        const solid = it.fill.find((x) => x.k === "solid");
        if (it.icon && solid) it.icon.color = solid.color;
      }
      it.df = p.fill;
    }
    return true;
  }

  function hex6(c) {
    return typeof c === "string" && /^#[0-9a-fA-F]{6}/.test(c) ? c.slice(0, 7).toLowerCase() : "#000000";
  }

  function rgba(c) {
    if (typeof c !== "string" || !/^#[0-9a-fA-F]{6}/.test(c)) return "transparent";
    const a = c.length >= 9 ? parseInt(c.slice(7, 9), 16) / 255 : 1;
    return "rgba(" + parseInt(c.slice(1, 3), 16) + "," + parseInt(c.slice(3, 5), 16) + "," + parseInt(c.slice(5, 7), 16) + "," + a.toFixed(3) + ")";
  }

  function ago(at, now) {
    const s = Math.max(0, Math.round((now || Date.now() / 1000) - at));
    if (s < 60) return "now";
    if (s < 3600) return Math.floor(s / 60) + "m";
    if (s < 86400) return Math.floor(s / 3600) + "h";
    return Math.floor(s / 86400) + "d";
  }

  // Which answers end this tab's sight of the live workspace: an expired or
  // revoked session ("invite"), or rights cut down below the workspace grant
  // ("review"). A downgrade to watching only (no_edit) keeps it readable.
  function accessEnded(status, error) {
    if (status === 401) return "invite";
    if (status !== 403) return null;
    if (error === "no_workspace") return "review";
    if (error === "no_access" || error === "no_session") return "invite";
    return null;
  }

  const pure = { accessEnded, HANDOFF, lists, parseHash, route, outboxKey, cleanOp, Outbox, foreignOutboxes, inverse, handoffFile,
    indexItems, movable, resizable, docPos, applyLocal, solidOf, hex6, rgba, ago, hexA, paintOf, paintsOf, fillKind, stopsOf,
    narrowOp, readShares, rememberShare, forgetShare };
  if (typeof module !== "undefined" && module.exports) module.exports = pure;
  if (typeof document === "undefined") return;

  // ── the page ────────────────────────────────────────────────────────────

  const SVGNS = "http://www.w3.org/2000/svg";
  const ICONS = {
    pencil: '<path d="M17 3a2.8 2.8 0 1 1 4 4L7.5 20.5 2 22l1.5-5.5Z"/>',
    lock: '<rect x="3" y="11" width="18" height="11" rx="2"/><path d="M7 11V7a5 5 0 0 1 10 0v4"/>',
    eye: '<path d="M2 12s3-7 10-7 10 7 10 7-3 7-10 7S2 12 2 12Z"/><circle cx="12" cy="12" r="3"/>',
    undo: '<path d="M9 14 4 9l5-5"/><path d="M4 9h11a5 5 0 0 1 0 10h-1"/>',
    redo: '<path d="m15 14 5-5-5-5"/><path d="M20 9H9a5 5 0 0 0 0 10h1"/>',
    history: '<path d="M3 12a9 9 0 1 0 3-6.7L3 8"/><path d="M3 3v5h5"/><path d="M12 7v5l4 2"/>',
    download: '<path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4"/><path d="m7 10 5 5 5-5"/><path d="M12 15V3"/>',
    external: '<path d="M15 3h6v6"/><path d="M10 14 21 3"/><path d="M18 13v6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h6"/>',
    trash: '<path d="M3 6h18"/><path d="M19 6v14a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V6"/><path d="M8 6V4a2 2 0 0 1 2-2h4a2 2 0 0 1 2 2v2"/>',
    activity: '<path d="M22 12h-4l-3 9L9 3l-3 9H2"/>',
    plus: '<path d="M5 12h14"/><path d="M12 5v14"/>',
    minus: '<path d="M5 12h14"/>',
    fit: '<path d="M8 3H5a2 2 0 0 0-2 2v3"/><path d="M21 8V5a2 2 0 0 0-2-2h-3"/><path d="M3 16v3a2 2 0 0 0 2 2h3"/><path d="M16 21h3a2 2 0 0 0 2-2v-3"/>',
    alert: '<path d="m21.7 18-8-14a2 2 0 0 0-3.4 0l-8 14A2 2 0 0 0 4 21h16a2 2 0 0 0 1.7-3Z"/><path d="M12 9v4"/><path d="M12 17h.01"/>',
    cloud: '<path d="M17.5 19H9a7 7 0 1 1 6.7-9h1.8a4.5 4.5 0 1 1 0 9Z"/>',
    cloudOff: '<path d="m2 2 20 20"/><path d="M5.8 5.8A7 7 0 0 0 9 19h8.5a4.5 4.5 0 0 0 1.3-.2"/><path d="M21.5 15.5A4.5 4.5 0 0 0 17.5 10h-1.8A7 7 0 0 0 10 5.1"/>',
    link: '<path d="M10 13a5 5 0 0 0 7.5.5l3-3a5 5 0 0 0-7-7l-1.7 1.7"/><path d="M14 11a5 5 0 0 0-7.5-.5l-3 3a5 5 0 0 0 7 7l1.7-1.7"/>',
    frame: '<path d="M22 6H2"/><path d="M22 18H2"/><path d="M6 2v20"/><path d="M18 2v20"/>',
    sparkles: '<path d="m12 3-1.9 5.8L4 10.7l6.1 1.9L12 18.5l1.9-5.9 6.1-1.9-6.1-1.9Z"/>',
    layers: '<path d="m12 2 10 5-10 5L2 7Z"/><path d="m2 17 10 5 10-5"/><path d="m2 12 10 5 10-5"/>',
    x: '<path d="M18 6 6 18"/><path d="m6 6 12 12"/>',
    upload: '<path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4"/><path d="m17 8-5-5-5 5"/><path d="M12 3v12"/>',
  };

  function icon(name, size) {
    const s = document.createElementNS(SVGNS, "svg");
    s.setAttribute("viewBox", "0 0 24 24");
    s.setAttribute("width", String(size || 16));
    s.setAttribute("height", String(size || 16));
    s.setAttribute("fill", "none");
    s.setAttribute("stroke", "currentColor");
    s.setAttribute("stroke-width", "1.8");
    s.setAttribute("stroke-linecap", "round");
    s.setAttribute("stroke-linejoin", "round");
    s.setAttribute("aria-hidden", "true");
    s.innerHTML = ICONS[name] || "";
    return s;
  }

  function el(tag, attrs, ...kids) {
    const e = document.createElement(tag);
    for (const [k, v] of Object.entries(attrs || {})) {
      if (v === undefined || v === null || v === false) continue;
      if (k === "class") e.className = v;
      else if (k.startsWith("on")) e.addEventListener(k.slice(2), v);
      else if (k === "text") e.textContent = v;
      else e.setAttribute(k, v === true ? "" : String(v));
    }
    for (const k of kids.flat()) if (k !== null && k !== undefined && k !== false) e.append(k);
    return e;
  }

  function button(label, opts) {
    const o = opts || {};
    const b = el("button", { type: "button", class: "btn" + (o.kind ? " " + o.kind : "") + (o.iconOnly ? " icon" : ""),
      "aria-label": label, title: o.iconOnly || o.tip ? label : undefined, id: o.id, disabled: o.disabled, onclick: o.onclick });
    if (o.icon) b.append(icon(o.icon, 15));
    if (!o.iconOnly) b.append(el("span", { class: "label", text: label }));
    return b;
  }

  const app = document.getElementById("app");
  const tab = (() => {
    let t = sessionStorage.getItem("zw:tab");
    if (!t) {
      const a = new Uint8Array(8);
      crypto.getRandomValues(a);
      t = Array.from(a, (b) => b.toString(16).padStart(2, "0")).join("");
      sessionStorage.setItem("zw:tab", t);
    }
    return t;
  })();

  function bearer(sid) {
    return sessionStorage.getItem("zr:" + sid);
  }

  class HttpError extends Error {
    constructor(status, body) {
      super((body && body.message) || "Request failed");
      this.status = status;
      this.body = body || {};
    }
  }

  async function api(sid, name, body, opts) {
    const b = bearer(sid);
    const r = await fetch("/w/" + sid + "/api/" + name, {
      method: "POST",
      headers: { "Content-Type": "application/json", Authorization: "Bearer " + (b || "") },
      body: JSON.stringify(Object.assign({ tab }, body || {})),
      keepalive: !!(opts && opts.keepalive),
      cache: "no-store",
      credentials: "omit",
    });
    let data = {};
    try { data = lists(await r.json()); } catch (e) { data = {}; }
    if (!r.ok) {
      const err = new HttpError(r.status, data);
      const ended = accessEnded(r.status, data.error);
      if (ended && onEnded) onEnded(ended, err);
      throw err;
    }
    return data;
  }
  // The open editor's hook for "this tab may no longer see the workspace".
  let onEnded = null;

  async function exchange(sid, k) {
    const r = await fetch("/r/" + sid + "/api/exchange", {
      method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ k }), cache: "no-store", credentials: "omit",
    });
    const data = await r.json().catch(() => ({}));
    if (!r.ok || typeof data.session !== "string") throw new HttpError(r.status, data);
    sessionStorage.setItem("zr:" + sid, data.session);
  }

  // ── toasts and live notifications ───────────────────────────────────────

  const toasts = el("div", { class: "toasts", role: "status", "aria-live": "polite" });
  document.body.append(toasts);
  // Passing notes, above the canvas (never over the properties). A keyed note
  // replaces the earlier one of that key and can be taken back.
  function toast(text, tone, key) {
    if (key) clearToast(key);
    const t = el("div", { class: "toast" + (tone ? " " + tone : ""), "data-key": key || "" }, el("span", { text }));
    toasts.append(t);
    setTimeout(() => t.remove(), 4200);
  }
  function clearToast(key) {
    for (const t of toasts.querySelectorAll('[data-key="' + key + '"]')) t.remove();
  }

  function fatal(title, body, actions) {
    app.replaceChildren(el("main", { class: "empty" }, icon("alert", 20), el("h1", { text: title }), body ? el("p", { text: body }) : null,
      el("div", { class: "row" }, ...(actions || []))));
  }

  // ── home: designs shared with this browser ──────────────────────────────
  //
  // The list is what this browser opened before (localStorage, names only,
  // never a credential). A design opened in this tab has its bearer here and
  // shows live; the others ask for their invite link again.

  async function home() {
    document.title = "Shared with me";
    const known = new Map(readShares(localStorage).map((x) => [x.sid, x]));
    for (let i = 0; i < sessionStorage.length; i++) {
      const k = sessionStorage.key(i);
      if (k && /^zr:[0-9a-f]{1,32}$/.test(k) && !known.has(k.slice(3))) known.set(k.slice(3), { sid: k.slice(3), name: "", role: "viewer" });
    }
    const list = el("div", { class: "cards", id: "shared-list" });
    app.replaceChildren(el("main", { class: "home" },
      el("header", { class: "home-head" }, icon("layers", 18), el("h1", { text: "Shared with me" })), list));
    if (known.size === 0) {
      list.append(el("p", { class: "muted", text: "Open an invite link to see designs here." }));
      return;
    }
    const seen = new Map();
    const forget = (sid) => el("button", { type: "button", class: "btn", "aria-label": "Forget", onclick: (e) => {
      e.preventDefault();
      forgetShare(localStorage, sid);
      sessionStorage.removeItem("zr:" + sid);
      known.delete(sid);
      const card = list.querySelector('[data-sid="' + sid + '"]');
      if (card) card.remove();
      if (known.size === 0) list.append(el("p", { class: "muted", text: "Open an invite link to see designs here." }));
    } }, el("span", { class: "label", text: "Forget" }));
    async function refresh() {
      for (const x of [...known.values()]) {
        const sid = x.sid;
        const card = list.querySelector('[data-sid="' + sid + '"]');
        let fresh;
        if (!bearer(sid)) {
          fresh = el("div", { class: "card off", "data-sid": sid },
            el("div", { class: "card-name", text: x.name || "Design", title: x.name || "" }),
            el("div", { class: "card-meta" }, el("span", { class: "chip", text: x.role === "editor" ? "Can edit" : "Can view" })),
            el("div", { class: "card-meta muted", text: "Open your invite link again to see it live" }),
            el("div", { class: "row" }, forget(sid)));
        } else {
          try {
            const s = await api(sid, "state", {});
            rememberShare(localStorage, sid, s.name, s.role);
            const editing = s.lease && s.lease.holder ? s.lease.holder.name + " is editing" : (s.lease && s.lease.held ? "You are editing" : "Nobody is editing");
            fresh = el("a", { class: "card", href: "/w/" + sid, "data-sid": sid },
              el("div", { class: "card-name", text: s.name, title: s.name }),
              el("div", { class: "card-meta" },
                el("span", { class: "chip", text: s.role === "editor" ? "Can edit" : "Can view" }),
                s.owner ? el("span", { text: "Owner " + s.owner }) : null),
              el("div", { class: "card-meta muted", text: editing }));
            const before = seen.get(sid);
            if (before !== undefined && before !== s.version) {
              fresh.classList.add("updated");
              toast(s.name + " was updated");
            }
            seen.set(sid, s.version);
          } catch (e) {
            // Access ended: nothing of it is kept.
            if (e.status === 401 || e.status === 403) { forgetShare(localStorage, sid); sessionStorage.removeItem("zr:" + sid); known.delete(sid); }
            fresh = el("div", { class: "card off", "data-sid": sid }, el("div", { class: "card-name", text: "Unavailable" }),
              el("div", { class: "card-meta muted", text: e.message }));
          }
        }
        if (card) card.replaceWith(fresh); else list.append(fresh);
      }
    }
    await refresh();
    setInterval(refresh, 8000);
  }

  // ── the editor ──────────────────────────────────────────────────────────

  async function editor(sid) {
    const k = parseHash(location.hash);
    if (k) {
      history.replaceState(null, "", location.pathname);
      try { await exchange(sid, k); } catch (e) {
        return fatal("This link does not open", e.message);
      }
    }
    if (!bearer(sid)) {
      return fatal("Open your invite link", "This tab has no access to this design yet.");
    }
    let state;
    try {
      state = await api(sid, "state", {});
    } catch (e) {
      if (e.status === 403 && e.body.error === "no_workspace") {
        return fatal("Review only", e.message, [el("a", { class: "btn primary", href: "/r/" + sid }, el("span", { text: "Open the review" }))]);
      }
      return fatal(e.status === 401 ? "Open your invite link again" : "Cannot open this design", e.message);
    }
    new Editor(sid, state).start();
  }

  class Editor {
    constructor(sid, s) {
      this.sid = sid;
      this.s = s;
      this.did = s.did;
      this.name = s.name;
      this.version = s.version;
      this.lease = s.lease || {};
      this.token = this.lease.held ? this.lease.token : null;
      this.rights = s.rights || {};
      this.here = s.here || [];
      this.feedSeq = s.feed || 0;
      this.feed = [];
      this.snapshots = s.snapshots || [];
      this.roots = s.roots || [];
      this.rootsData = new Map();
      this.have = {};
      this.model = { items: [], byId: new Map() };
      this.sel = null;
      this.view = { x: 40, y: 40, z: 0.5 };
      this.outbox = new Outbox(localStorage, sid, s.identity.key);
      this.undo = [];
      this.redo = [];
      this.conflicts = [];
      this.online = true;
      this.sending = false;
      this.handedOff = false;
      this.resumed = this.outbox.size === 0; // earlier unsent changes wait for a decision
      this.images = new Map();
      this.panel = null;
      this.notice = null;
      this.setPictures(s.pictures || []);
    }

    setPictures(list) {
      this.pictures = list;
      this.picMap = new Map(list.map((p) => [p.url, p.key]));
      this.model.pics = this.picMap;
    }

    async start() {
      document.title = this.name + " in Design Lab";
      try { rememberShare(localStorage, this.sid, this.name, this.s.role); } catch (e) { /* storage full or off */ }
      this.build();
      await this.loadScene(this.roots.map((r) => r.id));
      this.fit();
      if (this.rights.edit && !this.lease.held && this.lease.claimable && this.resumed) await this.claim(false, true);
      this.renderAll();
      const others = foreignOutboxes(localStorage, this.sid, this.s.identity.key);
      if (others.length) this.notice = { kind: "foreign", keys: others };
      if (!this.resumed) this.notice = { kind: "resume" };
      this.renderNotice();
      this.timer = setInterval(() => this.sync(), 3000);
      onEnded = (kind, e) => this.close(kind, e);
      addEventListener("pagehide", () => this.leave());
      addEventListener("keydown", (e) => this.key(e));
    }

    // ─ layout ─
    build() {
      this.statusEl = el("div", { class: "status", id: "save-status", role: "status" });
      this.leaseEl = el("div", { class: "lease", id: "lease" });
      this.hereEl = el("div", { class: "here", id: "here", "aria-label": "Here now" });
      this.layersEl = el("nav", { class: "layers", id: "layers", "aria-label": "Layers" });
      this.propsEl = el("aside", { class: "props", id: "props", "aria-label": "Properties" });
      this.noticeEl = el("div", { class: "notice", id: "notice", hidden: true });
      this.svg = document.createElementNS(SVGNS, "svg");
      this.svg.setAttribute("class", "board");
      this.svg.setAttribute("role", "img");
      this.svg.setAttribute("aria-label", this.name);
      this.world = document.createElementNS(SVGNS, "g");
      this.world.id = "world";
      this.defs = document.createElementNS(SVGNS, "defs");
      this.svg.append(this.defs, this.world);
      this.selEl = document.createElementNS(SVGNS, "rect");
      this.selEl.setAttribute("class", "sel");
      const stage = el("section", { class: "stage", id: "stage", tabindex: "0", "aria-label": "Canvas" }, this.svg,
        el("div", { class: "zoom" },
          button("Zoom out", { icon: "minus", iconOnly: true, onclick: () => this.zoomBy(1 / 1.25) }),
          button("Zoom to fit", { icon: "fit", iconOnly: true, onclick: () => this.fit() }),
          button("Zoom in", { icon: "plus", iconOnly: true, onclick: () => this.zoomBy(1.25) })));
      this.stage = stage;
      // The other designs shared with this browser: only when there are some.
      const others = readShares(localStorage).filter((x) => x.sid !== this.sid);
      const home = others.length ? el("a", { class: "btn icon", href: "/w/", id: "shared-home", title: "Shared with me", "aria-label": "Shared with me" }, icon("layers", 15)) : null;
      this.titleEl = el("div", { class: "title" }, home, el("h1", { text: this.name, title: this.name }),
        this.s.owner ? el("span", { class: "chip", title: "Owner " + this.s.owner }, el("span", { class: "chip-text", text: "Owner " + this.s.owner })) : null);
      const tools = el("div", { class: "tools" },
        button("Undo", { icon: "undo", iconOnly: true, id: "undo", onclick: () => this.doUndo() }),
        button("Redo", { icon: "redo", iconOnly: true, id: "redo", onclick: () => this.doRedo() }),
        button("Activity", { icon: "activity", iconOnly: true, id: "activity-btn", onclick: () => this.toggle("activity") }),
        button("Snapshots", { icon: "history", iconOnly: true, id: "snapshots-btn", onclick: () => this.toggle("snapshots") }),
        button("Download changes", { icon: "download", iconOnly: true, id: "download", onclick: () => this.download() }));
      const bar = el("header", { class: "bar" }, this.titleEl, this.statusEl, el("div", { class: "grow" }), this.hereEl, this.leaseEl, tools,
        button("Continue in Design Lab", { icon: "external", kind: "primary", tip: true, id: "handoff", onclick: () => this.handoff() }));
      app.replaceChildren(el("div", { class: "shell" }, bar, this.noticeEl, el("div", { class: "body" }, this.layersEl, stage, this.propsEl)));
      this.pan();
      // The stage changes size (rotation, narrow layouts, the properties
      // sheet): keep the design fitted until the person zooms or pans.
      if (typeof ResizeObserver === "function") new ResizeObserver(() => { if (!this.userView && !this.closed) this.fit(); }).observe(this.stage);
    }

    toggle(which) {
      this.panel = this.panel === which ? null : which;
      this.renderProps();
    }

    // ─ scene ─
    async loadScene(ids) {
      if (this.closed) return;
      let want = ids.slice();
      while (want.length) {
        const page = await api(this.sid, "scene", { ids: want.slice(0, 64) });
        for (const r of page.roots) {
          this.rootsData.set(r.id, r);
          this.have[r.id] = r.v;
        }
        const got = new Set(page.roots.map((r) => r.id));
        const rest = want.slice(0, 64).filter((id) => !got.has(id) && page.more.includes(id));
        want = rest.concat(want.slice(64));
        if (page.roots.length === 0) break;
      }
      if (this.closed) return;
      this.rebuild();
    }

    rebuild() {
      const order = this.roots.map((r) => this.rootsData.get(r.id)).filter(Boolean);
      this.model = indexItems(order);
      this.model.pics = this.picMap;
      for (const op of this.outbox.ops) applyLocal(this.model, op);
      if (this.sel && !this.model.byId.has(this.sel)) this.sel = null;
    }

    async image(src) {
      const key = String(src).slice(4);
      if (this.images.has(key)) return this.images.get(key);
      const p = (async () => {
        const r = await fetch("/w/" + this.sid + "/api/image?key=" + encodeURIComponent(key), {
          headers: { Authorization: "Bearer " + (bearer(this.sid) || "") }, credentials: "omit",
        });
        if (!r.ok) return null;
        return URL.createObjectURL(await r.blob());
      })();
      this.images.set(key, p);
      return p;
    }

    // ─ drawing ─
    paintOf(p, id, i) {
      if (!p) return "none";
      if (p.k === "solid") return rgba(p.color);
      if (p.k === "linear" || p.k === "radial") {
        const gid = "g-" + id.replace(/[^\w-]/g, "_") + "-" + i;
        const g = document.createElementNS(SVGNS, p.k === "linear" ? "linearGradient" : "radialGradient");
        g.setAttribute("id", gid);
        if (p.k === "linear") {
          const a = ((p.rot || 0) - 90) * Math.PI / 180;
          g.setAttribute("x1", String(0.5 - Math.cos(a) / 2));
          g.setAttribute("y1", String(0.5 - Math.sin(a) / 2));
          g.setAttribute("x2", String(0.5 + Math.cos(a) / 2));
          g.setAttribute("y2", String(0.5 + Math.sin(a) / 2));
        }
        for (const s of p.stops || []) {
          const st = document.createElementNS(SVGNS, "stop");
          st.setAttribute("offset", String(s.pos));
          st.setAttribute("stop-color", rgba(s.color));
          g.append(st);
        }
        this.defs.append(g);
        return "url(#" + gid + ")";
      }
      return "none";
    }

    shapeEl(it) {
      const b = it.box;
      const sh = it.shape;
      let e;
      if (sh.k === "ellipse") {
        e = document.createElementNS(SVGNS, "ellipse");
        e.setAttribute("cx", String(b.w / 2));
        e.setAttribute("cy", String(b.h / 2));
        e.setAttribute("rx", String(b.w / 2));
        e.setAttribute("ry", String(b.h / 2));
      } else if (sh.k === "path" && sh.d) {
        e = document.createElementNS(SVGNS, "path");
        e.setAttribute("d", sh.d);
        if (sh.vb && sh.vb.w && sh.vb.h) {
          e.setAttribute("transform", "scale(" + b.w / sh.vb.w + "," + b.h / sh.vb.h + ") translate(" + -sh.vb.x + "," + -sh.vb.y + ")");
        }
        e.setAttribute("fill-rule", sh.rule || "nonzero");
      } else if (sh.k === "polygon") {
        e = document.createElementNS(SVGNS, "polygon");
        const pts = [];
        for (let i = 0; i < sh.sides; i++) {
          const a = -Math.PI / 2 + i * 2 * Math.PI / sh.sides;
          pts.push((b.w / 2 + Math.cos(a) * b.w / 2).toFixed(2) + "," + (b.h / 2 + Math.sin(a) * b.h / 2).toFixed(2));
        }
        e.setAttribute("points", pts.join(" "));
      } else {
        e = document.createElementNS(SVGNS, "rect");
        e.setAttribute("width", String(Math.max(0, b.w)));
        e.setAttribute("height", String(Math.max(0, b.h)));
        const r = (sh.r && sh.r[0]) || 0;
        if (r) e.setAttribute("rx", String(Math.min(r, b.w / 2, b.h / 2)));
      }
      return e;
    }

    clipFor(it, i) {
      const id = "c-" + it.id.replace(/[^\w-]/g, "_") + "-" + i;
      const cp = document.createElementNS(SVGNS, "clipPath");
      cp.setAttribute("id", id);
      cp.append(this.shapeEl(it));
      this.defs.append(cp);
      return "url(#" + id + ")";
    }

    place(g, it) {
      if (it.xf) g.setAttribute("transform", "matrix(" + [it.xf.a, it.xf.b, it.xf.c, it.xf.d, it.xf.e, it.xf.f].join(" ") + ")");
      else g.setAttribute("transform", "translate(" + it.box.x + " " + it.box.y + ")");
    }

    drawItem(it) {
      const g = document.createElementNS(SVGNS, "g");
      this.place(g, it);
      if (it.shape) {
        const fills = it.fill || [];
        if (fills.length === 0) {
          const e = this.shapeEl(it);
          e.setAttribute("fill", "none");
          g.append(e);
        }
        fills.forEach((p, i) => {
          if (p.k === "image" && String(p.src).startsWith("img:")) {
            const im = document.createElementNS(SVGNS, "image");
            im.setAttribute("width", String(it.box.w));
            im.setAttribute("height", String(it.box.h));
            im.setAttribute("preserveAspectRatio", p.mode === "contain" ? "xMidYMid meet" : p.mode === "stretch" ? "none" : "xMidYMid slice");
            im.setAttribute("clip-path", this.clipFor(it, i));
            if (p.op !== undefined) im.setAttribute("opacity", String(p.op));
            this.image(p.src).then((url) => { if (url) im.setAttribute("href", url); });
            g.append(im);
            return;
          }
          if (p.k === "angular") {
            // SVG has no conic gradient: a clipped HTML box draws it.
            const fo = document.createElementNS(SVGNS, "foreignObject");
            fo.setAttribute("width", String(Math.max(0, it.box.w)));
            fo.setAttribute("height", String(Math.max(0, it.box.h)));
            fo.setAttribute("clip-path", this.clipFor(it, i));
            const div = document.createElement("div");
            div.className = "conic";
            // numbers and rgba() only reach the style
            const turn = Number(p.rot) || 0;
            div.style.background = "conic-gradient(from " + turn + "deg, " + (p.stops || []).map((st) => rgba(st.color) + " " + (Math.round(Number(st.pos) * 100) || 0) + "%").join(", ") + ")";
            if (p.op !== undefined) div.style.opacity = String(Number(p.op) || 0);
            fo.append(div);
            g.append(fo);
            return;
          }
          if (p.k === "image") {
            const e = this.shapeEl(it);
            e.setAttribute("fill", "rgba(127,127,127,0.18)");
            g.append(e);
            return;
          }
          const e = this.shapeEl(it);
          e.setAttribute("fill", this.paintOf(p, it.id, i));
          if (p.op !== undefined) e.setAttribute("fill-opacity", String(p.op));
          g.append(e);
        });
        if (it.stroke && it.stroke.fill && it.stroke.fill[0]) {
          const e = this.shapeEl(it);
          e.setAttribute("fill", "none");
          e.setAttribute("stroke", this.paintOf(it.stroke.fill[0], it.id + "s", 0));
          e.setAttribute("stroke-width", String(Math.max(...it.stroke.w)));
          if (it.stroke.dash) e.setAttribute("stroke-dasharray", it.stroke.dash.join(" "));
          g.append(e);
        }
      }
      if (it.text) this.drawText(g, it);
      if (it.icon && it.icon.parts) {
        const vb = it.icon.vb || {};
        const vw = vb.w || vb[3] || 24;
        const vh = vb.h || vb[4] || 24;
        const ig = document.createElementNS(SVGNS, "g");
        ig.setAttribute("transform", "scale(" + it.box.w / vw + "," + it.box.h / vh + ")");
        for (const part of it.icon.parts) {
          const p = document.createElementNS(SVGNS, "path");
          p.setAttribute("d", part.d);
          p.setAttribute("fill", part.nofill ? "none" : rgba(it.icon.color));
          if (part.sw) {
            p.setAttribute("stroke", rgba(it.icon.color));
            p.setAttribute("stroke-width", String(part.sw));
          }
          ig.append(p);
        }
        g.append(ig);
      }
      return g;
    }

    measure(t) {
      if (!this.ctx2d) this.ctx2d = document.createElement("canvas").getContext("2d");
      this.ctx2d.font = (t.italic ? "italic " : "") + (t.weight || 400) + " " + (t.size || 14) + "px " + JSON.stringify(t.font || "Inter") + ", system-ui, sans-serif";
      return this.ctx2d;
    }

    drawText(g, it) {
      const t = it.text;
      const c = this.measure(t);
      const lh = t.lh || (t.size || 14) * 1.2;
      const lines = [];
      for (const para of String(t.s || "").split("\n")) {
        if (!t.wrap) { lines.push(para); continue; }
        let line = "";
        for (const word of para.split(/(\s+)/)) {
          const next = line + word;
          if (line && c.measureText(next).width > t.wrap) {
            lines.push(line.trimEnd());
            line = word.trimStart();
          } else line = next;
        }
        lines.push(line);
      }
      const color = solidOf(it) || "#000000FF";
      const total = lines.length * lh;
      let top = 0;
      if (t.valign === "middle") top = (it.box.h - total) / 2;
      else if (t.valign === "bottom") top = it.box.h - total;
      const anchor = t.align === "center" ? "middle" : t.align === "right" ? "end" : "start";
      const x = t.align === "center" ? it.box.w / 2 : t.align === "right" ? it.box.w : 0;
      const txt = document.createElementNS(SVGNS, "text");
      txt.setAttribute("fill", rgba(color));
      txt.setAttribute("font-family", (t.font || "Inter") + ", system-ui, sans-serif");
      txt.setAttribute("font-size", String(t.size || 14));
      txt.setAttribute("font-weight", String(t.weight || 400));
      if (t.italic) txt.setAttribute("font-style", "italic");
      if (t.ls) txt.setAttribute("letter-spacing", String(t.ls));
      txt.setAttribute("text-anchor", anchor);
      lines.forEach((line, i) => {
        const span = document.createElementNS(SVGNS, "tspan");
        span.setAttribute("x", String(x));
        span.setAttribute("y", String(top + i * lh + lh * 0.78));
        span.textContent = line;
        txt.append(span);
      });
      g.append(txt);
    }

    renderBoard() {
      this.world.replaceChildren();
      this.defs.replaceChildren();
      const stack = [{ g: this.world, until: Infinity }];
      const items = this.model.items;
      for (let i = 0; i < items.length; i++) {
        while (stack.length > 1 && i >= stack[stack.length - 1].until) stack.pop();
        const it = items[i];
        const top = stack[stack.length - 1];
        if (it.hidden) {
          // its subtree is hidden too
          stack.push({ g: document.createElementNS(SVGNS, "g"), until: i + 1 + (it.n || 0) });
          continue;
        }
        const node = this.drawItem(it);
        node.dataset.id = it.id;
        const wrap = document.createElementNS(SVGNS, "g");
        if (it.op !== undefined) wrap.setAttribute("opacity", String(it.op));
        wrap.append(node);
        top.g.append(wrap);
        if (it.n) {
          const kids = document.createElementNS(SVGNS, "g");
          if (it.clip && it.shape) {
            const cid = "c-" + it.id.replace(/[^\w-]/g, "_");
            const cp = document.createElementNS(SVGNS, "clipPath");
            cp.setAttribute("id", cid);
            const shape = this.shapeEl(it);
            const pg = document.createElementNS(SVGNS, "g");
            this.place(pg, it);
            pg.append(shape);
            cp.append(pg);
            this.defs.append(cp);
            kids.setAttribute("clip-path", "url(#" + cid + ")");
          }
          wrap.append(kids);
          stack.push({ g: kids, until: i + 1 + it.n });
        }
      }
      if (this.sel && this.model.byId.get(this.sel)) {
        const it = this.model.byId.get(this.sel);
        this.selEl.setAttribute("x", String(it.box.x));
        this.selEl.setAttribute("y", String(it.box.y));
        this.selEl.setAttribute("width", String(it.box.w));
        this.selEl.setAttribute("height", String(it.box.h));
        this.world.append(this.selEl);
      }
      this.applyView();
    }

    applyView() {
      this.world.setAttribute("transform", "translate(" + this.view.x + " " + this.view.y + ") scale(" + this.view.z + ")");
      this.selEl.setAttribute("stroke-width", String(1.5 / this.view.z));
    }

    fit() {
      this.userView = false;
      const r = this.stage.getBoundingClientRect();
      const boxes = this.roots.map((x) => x.box).filter(Boolean);
      if (!boxes.length || !r.width) return;
      const x0 = Math.min(...boxes.map((b) => b.x)), y0 = Math.min(...boxes.map((b) => b.y));
      const x1 = Math.max(...boxes.map((b) => b.x + b.w)), y1 = Math.max(...boxes.map((b) => b.y + b.h));
      const z = Math.min((r.width - 80) / Math.max(1, x1 - x0), (r.height - 80) / Math.max(1, y1 - y0), 2);
      this.view = { z, x: (r.width - (x1 - x0) * z) / 2 - x0 * z, y: (r.height - (y1 - y0) * z) / 2 - y0 * z };
      this.applyView();
    }

    zoomBy(f, cx, cy) {
      this.userView = true;
      const r = this.stage.getBoundingClientRect();
      const px = cx === undefined ? r.width / 2 : cx, py = cy === undefined ? r.height / 2 : cy;
      const z = Math.min(16, Math.max(0.02, this.view.z * f));
      this.view.x = px - (px - this.view.x) * (z / this.view.z);
      this.view.y = py - (py - this.view.y) * (z / this.view.z);
      this.view.z = z;
      this.applyView();
    }

    toWorld(e) {
      const r = this.stage.getBoundingClientRect();
      return { x: (e.clientX - r.left - this.view.x) / this.view.z, y: (e.clientY - r.top - this.view.y) / this.view.z };
    }

    hit(p) {
      const items = this.model.items;
      for (let i = items.length - 1; i >= 0; i--) {
        const it = items[i];
        if (it.hidden || it.d === 0 && items.some((x) => x.p === it.id && x.box.x <= p.x && p.x <= x.box.x + x.box.w && x.box.y <= p.y && p.y <= x.box.y + x.box.h)) continue;
        const b = it.box;
        if (p.x >= b.x && p.x <= b.x + b.w && p.y >= b.y && p.y <= b.y + b.h) return it;
      }
      return null;
    }

    pan() {
      let drag = null;
      this.stage.addEventListener("wheel", (e) => {
        e.preventDefault();
        const r = this.stage.getBoundingClientRect();
        if (e.ctrlKey || e.metaKey) this.zoomBy(Math.exp(-e.deltaY * 0.01), e.clientX - r.left, e.clientY - r.top);
        else { this.userView = true; this.view.x -= e.deltaX; this.view.y -= e.deltaY; this.applyView(); }
      }, { passive: false });
      this.stage.addEventListener("pointerdown", (e) => {
        // the zoom buttons sit on the canvas: leave their clicks to them
        if (e.target.closest && e.target.closest("button, input, select")) return;
        this.stage.focus();
        const p = this.toWorld(e);
        const it = e.button === 0 && !e.altKey ? this.hit(p) : null;
        if (it) {
          this.select(it.id);
          if (this.canEdit() && movable(it, this.model.byId)) {
            const start = docPos(it, this.model.byId);
            drag = { kind: "move", id: it.id, from: p, start, last: start };
          }
        } else {
          drag = { kind: "pan", x: e.clientX, y: e.clientY, vx: this.view.x, vy: this.view.y };
          if (e.button === 0) this.select(null);
        }
        this.stage.setPointerCapture(e.pointerId);
      });
      this.stage.addEventListener("pointermove", (e) => {
        if (!drag) return;
        if (drag.kind === "pan") {
          this.userView = true;
          this.view.x = drag.vx + e.clientX - drag.x;
          this.view.y = drag.vy + e.clientY - drag.y;
          this.applyView();
          return;
        }
        const p = this.toWorld(e);
        const x = Math.round(drag.start.x + p.x - drag.from.x), y = Math.round(drag.start.y + p.y - drag.from.y);
        if (x === drag.last.x && y === drag.last.y) return;
        applyLocal(this.model, { op: "update", id: drag.id, props: { x, y } });
        drag.last = { x, y };
        this.renderBoard();
      });
      this.stage.addEventListener("pointerup", () => {
        const d = drag;
        drag = null;
        if (d && d.kind === "move" && (d.last.x !== d.start.x || d.last.y !== d.start.y)) {
          // The preview already moved it: queue the change against where it was.
          this.queue({ op: "update", id: d.id, props: { x: d.last.x, y: d.last.y }, was: { x: d.start.x, y: d.start.y }, label: "Move" }, true);
        }
      });
    }

    // ─ editing ─
    canEdit() {
      return !!(this.rights.edit && this.lease.held);
    }

    select(id) {
      this.sel = id;
      // picking a layer shows its properties, whatever panel was open
      if (id) this.panel = null;
      this.renderBoard();
      this.renderLayers();
      this.renderProps();
    }

    // One change: shown now, kept in this browser, sent when it can be.
    queue(op, previewed) {
      if (!this.rights.edit) return toast("This link can view but not edit", "danger");
      if (!this.lease.held) return toast(this.leaseWords(), "danger");
      try {
        this.outbox.push(op, this.version, this.sending ? this.inFlight : 0);
      } catch (e) {
        return toast(e.message, "danger");
      }
      if (!previewed) applyLocal(this.model, op);
      const inv = inverse(op);
      if (inv) { this.undo.push(inv); this.redo = []; }
      this.renderAll();
      this.flush();
    }

    update(id, props, label) {
      const it = this.model.byId.get(id);
      if (!it) return;
      const was = {};
      for (const k of Object.keys(props)) {
        if (k === "x" || k === "y") was[k] = docPos(it, this.model.byId)[k];
        else if (k === "width") was.width = it.box.w;
        else if (k === "height") was.height = it.box.h;
        else if (k === "name") was.name = it.name;
        else if (k === "content" && it.text) was.content = it.text.s;
        else if (k === "opacity") was.opacity = it.op === undefined ? 1 : it.op;
        else if (k === "enabled") was.enabled = !it.hidden;
        // the fill as the document had it: the service compares paints
        else if (k === "fill" && it.df !== undefined) was.fill = it.df;
      }
      this.queue({ op: "update", id, props, was, label });
    }

    remove(id) {
      const it = this.model.byId.get(id);
      if (!it) return;
      this.queue({ op: "delete", id, was: { name: it.name }, label: "Delete" });
      this.select(null);
    }

    doUndo() {
      const op = this.undo.pop();
      if (!op) return;
      this.redo.push(inverse(op));
      this.queueRaw(op);
    }

    doRedo() {
      const op = this.redo.pop();
      if (!op) return;
      this.undo.push(inverse(op));
      this.queueRaw(op);
    }

    queueRaw(op) {
      if (!this.canEdit()) return toast(this.leaseWords(), "danger");
      // an explicit decision (Use mine, undo, redo) is sent as it is
      try { this.outbox.push(op, this.version, Infinity); } catch (e) { return toast(e.message, "danger"); }
      applyLocal(this.model, op);
      this.renderAll();
      this.flush();
    }

    async flush() {
      if (this.closed || this.sending || !this.resumed || this.outbox.size === 0 || !this.lease.held || this.handedOff) return;
      this.sending = true;
      this.renderStatus();
      try {
        while (this.outbox.size > 0 && this.lease.held) {
          const batch = this.outbox.ops.slice(0, SEND_BATCH);
          this.inFlight = batch.length;
          const label = batch.length === 1 ? batch[0].label || "Browser edit" : "Browser edits";
          const r = await api(this.sid, "edit", {
            token: this.token, base: this.outbox.data.base, label,
            ops: batch.map((o) => { const c = cleanOp(o); delete c.label; return c; }),
          });
          this.online = true;
          const stale = new Set();
          for (const c of r.conflicts || []) {
            const op = batch[c.i - 1];
            if (!op) continue;
            // Per field: the rest of that change was saved.
            this.conflicts.push({ op: c.field ? narrowOp(op, c.field) : op, field: c.field, why: c.why, now: c.now, rejected: c.rejected });
            const it = this.model.byId.get(op.id);
            if (it) stale.add(it.root);
          }
          this.outbox.shift(batch.length);
          this.outbox.data.base = r.version;
          this.version = r.version;
          if (r.lease) this.setLease(r.lease);
          // The service laid the changed screens out again: draw those.
          for (const root of r.scene || []) {
            this.rootsData.set(root.id, root);
            this.have[root.id] = root.v;
            stale.delete(root.id);
          }
          for (const id of r.more || []) stale.add(id);
          if (stale.size) await this.loadScene([...stale]);
          else if ((r.scene || []).length) this.rebuild();
          // Conflicts stay in the status and beside the field they concern,
          // until each is decided; the panel the person has open stays.
        }
      } catch (e) {
        if (e.status === 409 && e.body.error === "edit_locked") {
          if (e.body.lease) this.setLease(e.body.lease);
          this.token = null;
          this.notice = { kind: "locked", why: e.message };
          toast("Not saved. " + e.message + ". Your changes stay in this browser", "danger");
        } else if (e.status === 403 || e.status === 401) {
          this.rights = Object.assign({}, this.rights, { edit: false });
          this.notice = { kind: "denied", why: e.message };
          toast(e.message, "danger");
        } else if (e.status === 400) {
          // Unreadable for the server: keep it out of the queue but downloadable.
          this.conflicts.push(...this.outbox.ops.slice(0, SEND_BATCH).map((op) => ({ op, why: e.message, rejected: true })));
          this.outbox.shift(Math.min(SEND_BATCH, this.outbox.size));
        } else {
          this.online = false;
        }
      } finally {
        this.sending = false;
        this.inFlight = 0;
        if (this.closed) return;
        this.renderAll();
        this.renderNotice();
      }
    }

    // ─ lease ─
    setLease(l) {
      const wasHeld = this.lease.held;
      this.lease = l;
      if (l.held) this.token = l.token;
      else this.token = null;
      if (wasHeld && !l.held && l.lost) {
        toast((l.lost.revoked ? "Your access changed" : (l.lost.by || "Someone") + " took over editing"), "danger");
      }
    }

    leaseWords() {
      const l = this.lease;
      if (!this.rights.edit) return "View only";
      if (l.held) return "Editing";
      if (l.holder) return (l.holder.name || "Someone") + " is editing" + (l.holder.idle ? ", idle" : "");
      return "View only";
    }

    async claim(takeover, quiet) {
      this.stopped = false;
      try {
        const r = await api(this.sid, "lease", { action: takeover ? "takeover" : "claim", token: this.token });
        this.setLease(r.lease);
        this.handedOff = false;
        if (!quiet) toast("You are editing");
      } catch (e) {
        if (e.body && e.body.lease) this.setLease(e.body.lease);
        if (!quiet) toast(e.message, "danger");
      }
      if (this.closed) return;
      this.renderAll();
      this.flush();
    }

    async release() {
      // stopped on purpose: not taken back when free, until "Edit here"
      this.stopped = true;
      try {
        const r = await api(this.sid, "lease", { action: "release", token: this.token });
        this.setLease(r.lease);
      } catch (e) { toast(e.message, "danger"); }
      this.renderAll();
    }

    async handoff() {
      if (!this.lease.held) return toast("Take editing first, then hand it to Design Lab", "danger");
      await this.flush();
      if (this.outbox.size > 0) return toast("Some changes are not sent yet. Download them first", "danger");
      try {
        await api(this.sid, "handoff", { token: this.token });
        this.handedOff = true;
        this.setLease({ held: false, claimable: false });
        toast("Editing continues in Design Lab");
      } catch (e) { toast(e.message, "danger"); }
      this.renderAll();
    }

    leave() {
      if (this.lease.held) {
        api(this.sid, "lease", { action: "release", token: this.token }, { keepalive: true }).catch(() => {});
      }
    }

    // ─ access ended: nothing of the live workspace stays in the page ─
    close(kind, e) {
      if (this.closed) return;
      this.closed = true;
      onEnded = null;
      clearInterval(this.timer);
      // Only this person's own unsent typing is kept, to download.
      const mine = this.outbox.ops.concat(this.conflicts.map((c) => c.op));
      if (this.outbox.size === 0) this.outbox.clear();
      for (const p of this.images.values()) Promise.resolve(p).then((u) => u && URL.revokeObjectURL(u)).catch(() => {});
      this.images = new Map();
      this.model = { items: [], byId: new Map() };
      this.rootsData = new Map();
      this.roots = [];
      this.have = {};
      this.feed = [];
      this.snapshots = [];
      this.here = [];
      this.pictures = [];
      this.picMap = new Map();
      this.conflicts = [];
      this.undo = [];
      this.redo = [];
      this.sel = null;
      this.notice = null;
      this.lease = {};
      this.token = null;
      this.rights = {};
      this.s = { identity: this.s.identity, owner: this.s.owner };
      try { forgetShare(localStorage, this.sid); } catch (x) { /* storage off */ }
      if (kind === "invite") sessionStorage.removeItem("zr:" + this.sid);
      toasts.replaceChildren();
      document.title = "Design Lab";
      const acts = [];
      if (kind === "review") acts.push(el("a", { class: "btn primary", href: "/r/" + this.sid }, el("span", { text: "Open the review" })));
      if (mine.length) {
        this.conflicts = mine.slice(this.outbox.size).map((op) => ({ op }));
        acts.push(button("Download changes", { icon: "download", id: "download", onclick: () => this.download() }));
      }
      fatal(kind === "review" ? "Review only" : "Open your invite link again", e && e.message, acts);
    }

    // ─ sync: heartbeat, live changes, presence, activity ─
    async sync() {
      if (this.closed || (document.hidden && !this.lease.held)) return;
      let r;
      try {
        r = await api(this.sid, "sync", { token: this.token, have: this.have, feed: this.feedSeq });
        this.online = true;
      } catch (e) {
        if (e.status === 401 || e.status === 403) {
          clearInterval(this.timer);
          this.rights = { edit: false };
          if (!this.closed) {
            this.notice = { kind: "denied", why: e.message };
            this.renderNotice();
          }
        } else this.online = false;
        if (this.closed) return;
        this.renderStatus();
        return;
      }
      this.setLease(r.lease);
      this.rights = Object.assign({}, this.rights, r.rights);
      this.here = r.here || [];
      if (r.name && r.name !== this.name) {
        this.name = r.name;
        this.titleEl.querySelector("h1").textContent = r.name;
      }
      for (const e of r.feed || []) {
        this.feedSeq = Math.max(this.feedSeq, e.seq);
        this.feed.push(e);
        if (e.by !== "web" || e.who !== this.s.identity.label) toast(e.who + ": " + e.label);
      }
      if (this.feed.length > 50) this.feed.splice(0, this.feed.length - 50);
      this.version = r.version;
      this.roots = r.roots || this.roots;
      for (const id of r.removed || []) { this.rootsData.delete(id); delete this.have[id]; }
      if ((r.changed || []).length && !this.sending) await this.loadScene(r.changed);
      if (this.closed) return;
      else if ((r.removed || []).length) this.rebuild();
      // Free and nobody waiting on a decision: edit here again (the file format).
      if (this.rights.edit && !this.lease.held && this.lease.claimable && !this.handedOff && !this.stopped && this.resumed && !this.notice) await this.claim(false, true);
      this.renderAll();
      this.flush();
    }

    // ─ offline handoff ─
    download() {
      const ops = this.outbox.ops.concat(this.conflicts.map((c) => c.op));
      if (ops.length === 0) return toast("No unsent changes");
      const text = handoffFile({ did: this.did, name: this.name, base: this.outbox.data.base || this.version,
        owner: this.s.owner, identity: this.s.identity.label }, ops);
      const a = el("a", { href: URL.createObjectURL(new Blob([text], { type: "application/json" })),
        download: this.name.replace(/[\\/:*?"<>|]/g, "-") + ".zhandoff" });
      document.body.append(a);
      a.click();
      a.remove();
      toast("Saved. In Design Lab use Import browser changes");
    }

    key(e) {
      if (this.closed) return;
      const typing = e.target && /^(INPUT|TEXTAREA|SELECT)$/.test(e.target.tagName);
      if (typing) return;
      const mod = e.ctrlKey || e.metaKey;
      if (mod && e.key.toLowerCase() === "z") { e.preventDefault(); return e.shiftKey ? this.doRedo() : this.doUndo(); }
      if (mod && e.key.toLowerCase() === "y") { e.preventDefault(); return this.doRedo(); }
      if (e.key === "Escape") return this.select(null);
      if (!this.sel) return;
      const it = this.model.byId.get(this.sel);
      if (!it) return;
      if ((e.key === "Delete" || e.key === "Backspace") && this.canEdit()) { e.preventDefault(); return this.remove(it.id); }
      const step = e.shiftKey ? 10 : 1;
      const d = { ArrowLeft: [-step, 0], ArrowRight: [step, 0], ArrowUp: [0, -step], ArrowDown: [0, step] }[e.key];
      if (d && this.canEdit() && movable(it, this.model.byId)) {
        e.preventDefault();
        const p = docPos(it, this.model.byId);
        this.update(it.id, { x: p.x + d[0], y: p.y + d[1] }, "Nudge");
      }
    }

    // ─ panels ─
    renderAll() {
      if (this.closed) return;
      this.renderBoard();
      this.renderLayers();
      this.renderProps();
      this.renderLease();
      this.renderStatus();
    }

    renderStatus() {
      let name = "cloud", text = "Saved";
      if (!this.online) { name = "cloudOff"; text = this.outbox.size ? this.outbox.size + " unsent, offline" : "Offline"; }
      else if (this.sending) text = "Saving";
      else if (this.outbox.size) text = this.outbox.size + " unsent";
      else if (!this.canEdit()) { name = "eye"; text = "View only"; }
      this.statusEl.replaceChildren(icon(name, 14), el("span", { text }));
      this.statusEl.title = text;
      const n = this.conflicts.length;
      if (n) {
        const words = n === 1 ? "1 conflict to decide" : n + " conflicts to decide";
        this.statusEl.append(el("button", { type: "button", class: "conflicts-chip", id: "conflicts-chip", title: words, "aria-label": words,
          onclick: () => this.toggle("conflicts") }, icon("alert", 13), el("span", { class: "count", text: String(n) })));
      }
      document.getElementById("undo").disabled = !this.canEdit() || this.undo.length === 0;
      document.getElementById("redo").disabled = !this.canEdit() || this.redo.length === 0;
      document.getElementById("handoff").disabled = !this.canEdit();
    }

    renderLease() {
      const l = this.lease;
      // The state and its action are two things side by side, not one pill.
      const words = this.leaseWords();
      const kids = [el("span", { class: "lease-state" + (l.held ? " on" : ""), title: words, role: "status" },
        icon(l.held ? "pencil" : "lock", 14), el("span", { class: "chip-text", text: words }))];
      if (this.rights.edit) {
        if (l.held) kids.push(button("Stop editing", { icon: "eye", tip: true, id: "release", onclick: () => this.release() }));
        else if (l.claimable) kids.push(button("Edit here", { icon: "pencil", tip: true, id: "claim", onclick: () => this.claim(false) }));
        else if (l.canTakeOver) kids.push(button("Take over", { icon: "pencil", tip: true, id: "takeover", onclick: () => this.claim(true) }));
      }
      this.leaseEl.className = "lease";
      this.leaseEl.replaceChildren(...kids);
      const chips = [];
      for (const p of this.here.slice(0, 5)) {
        const kind = p.kind === "web" ? "link" : p.kind === "agent" ? "sparkles" : "frame";
        const full = p.name + (p.editing ? ", editing" : "");
        chips.push(el("span", { class: "chip" + (p.editing ? " on" : ""), title: full, "aria-label": full },
          icon(p.editing ? "pencil" : kind, 12), el("span", { class: "chip-text", text: p.name })));
      }
      if (this.here.length > 5) chips.push(el("span", { class: "chip", title: this.here.slice(5).map((p) => p.name).join(", "), text: "+" + (this.here.length - 5) }));
      this.hereEl.replaceChildren(...chips);
    }

    renderNotice() {
      if (this.closed) return;
      const n = this.notice;
      if (!n) { this.noticeEl.hidden = true; return; }
      this.noticeEl.hidden = false;
      const acts = [];
      let text = "";
      if (n.kind === "resume") {
        text = this.outbox.size + (this.outbox.size === 1 ? " change" : " changes") + " from before were not sent";
        acts.push(button("Send now", { kind: "primary", onclick: () => { this.resumed = true; this.notice = null; this.renderNotice(); if (!this.lease.held && this.lease.claimable) this.claim(false, true); else this.flush(); } }));
        acts.push(button("Download", { icon: "download", onclick: () => this.download() }));
        acts.push(button("Discard", { kind: "danger", onclick: () => { this.outbox.clear(); this.resumed = true; this.notice = null; this.rebuild(); this.renderAll(); this.renderNotice(); } }));
      } else if (n.kind === "foreign") {
        text = "Changes from another identity are kept in this browser";
        acts.push(button("Download", { icon: "download", onclick: () => this.downloadForeign(n.keys) }));
        acts.push(button("Discard", { kind: "danger", onclick: () => { for (const k of n.keys) localStorage.removeItem(k); this.notice = null; this.renderNotice(); } }));
      } else if (n.kind === "locked") {
        text = "Not saved: " + n.why + ". " + this.outbox.size + " kept in this browser";
        if (this.lease.canTakeOver) acts.push(button("Take over", { kind: "primary", onclick: () => { this.notice = null; this.claim(true); this.renderNotice(); } }));
        if (this.lease.claimable) acts.push(button("Edit here", { kind: "primary", onclick: () => { this.notice = null; this.claim(false); this.renderNotice(); } }));
        acts.push(button("Download", { icon: "download", onclick: () => this.download() }));
        acts.push(button("Discard", { kind: "danger", onclick: () => { this.outbox.clear(); this.notice = null; this.rebuild(); this.renderAll(); this.renderNotice(); } }));
      } else if (n.kind === "denied") {
        text = n.why;
        if (this.outbox.size) acts.push(button("Download changes", { icon: "download", onclick: () => this.download() }));
      }
      this.noticeEl.replaceChildren(icon("alert", 16), el("span", { class: "grow", text }), ...acts,
        button("Dismiss", { icon: "x", iconOnly: true, onclick: () => { this.notice = null; this.renderNotice(); } }));
    }

    downloadForeign(keys) {
      for (const k of keys) {
        let data = null;
        try { data = JSON.parse(localStorage.getItem(k) || "null"); } catch (e) { data = null; }
        if (!data || !Array.isArray(data.ops)) continue;
        const text = handoffFile({ did: this.did, name: this.name, base: data.base || 0, owner: this.s.owner }, data.ops);
        const a = el("a", { href: URL.createObjectURL(new Blob([text], { type: "application/json" })), download: this.name + " (other).zhandoff" });
        document.body.append(a);
        a.click();
        a.remove();
      }
    }

    renderLayers() {
      const rows = [];
      for (const it of this.model.items) {
        if (it.d > 3) continue;
        const b = el("button", { type: "button", class: "layer" + (it.id === this.sel ? " on" : ""), "aria-pressed": it.id === this.sel ? "true" : "false",
          onclick: () => this.select(it.id) }, el("span", { class: "indent", "data-d": String(Math.min(it.d, 3)) }), el("span", { text: it.name || it.t || it.id }));
        if (it.hidden) b.classList.add("hidden");
        rows.push(b);
      }
      this.layersEl.replaceChildren(el("h2", { text: "Layers" }), ...rows);
    }

    sideSwatch(label, paints) {
      const sw = el("span", { class: "swatch small", "aria-hidden": "true" });
      const p = paints[0];
      sw.style.background = !p ? "transparent" : p.k === "solid" ? rgba(p.color)
        : p.stops ? "linear-gradient(90deg, " + p.stops.map((st) => rgba(st.color)).join(", ") + ")" : "var(--field-on)";
      return el("span", { class: "side", title: label }, sw, el("span", { text: label }));
    }

    field(label, input) {
      return el("label", { class: "field" }, el("span", { text: label }), input);
    }

    // The server says "<field> changed since" / "deleted since": as words.
    whyText(c) {
      const w = c.why || "";
      if (/ changed since$/.test(w)) return "Changed elsewhere since you started";
      if (w === "deleted since") return "Deleted elsewhere since you started";
      return w ? w.charAt(0).toUpperCase() + w.slice(1) : "Changed elsewhere";
    }

    // Beside a control: someone else changed this field; decide in Conflicts.
    noteFor(id, fields) {
      const c = this.conflicts.find((x) => x.op.id === id && (!x.field || fields.includes(x.field)));
      if (!c) return null;
      return el("div", { class: "inline-conflict", role: "status" }, icon("alert", 13),
        el("span", { text: this.whyText(c) }),
        button("Decide", { onclick: () => this.toggle("conflicts") }));
    }

    // ─ fill: solid, gradient, picture or none, as the document keeps it ─
    fillEditor(it, ro) {
      const kind = fillKind(it.df);
      const box = el("div", { class: "fill", id: "fill-editor" });
      const head = el("div", { class: "fill-head" }, el("span", { text: "Fill" }));
      box.append(head);
      const editable = !ro && kind !== "locked";
      const KINDS = [["solid", "Solid"], ["linear", "Linear"], ["radial", "Radial"], ["angular", "Angular"], ["image", "Picture"], ["none", "None"]];
      const sel = el("select", { "aria-label": "Fill type", disabled: !editable });
      const shown = { several: "Several fills", variable: "Variable", other: "Custom", locked: "From component" }[kind];
      if (shown) sel.append(el("option", { value: kind, text: shown, disabled: true }));
      for (const [k, label] of KINDS) sel.append(el("option", { value: k, text: label }));
      sel.value = kind;
      sel.addEventListener("change", () => this.setFillKind(it, sel.value));
      head.append(sel);
      const set = (fill, label) => this.update(it.id, { fill }, label || "Fill");
      const v = Array.isArray(it.df) ? it.df[0] : it.df;
      if (kind === "solid") {
        const c = typeof v === "string" ? v : v && v.color;
        const col = el("input", { type: "color", value: hex6(c), disabled: !editable, "aria-label": "Fill colour" });
        const alpha = hexA(c) ? parseInt(hexA(c).slice(7, 9), 16) : 255;
        col.addEventListener("change", () => set(col.value.toUpperCase() + alpha.toString(16).padStart(2, "0").toUpperCase()));
        box.append(col);
      } else if (kind === "linear" || kind === "radial" || kind === "angular") {
        const stops = stopsOf(it.df);
        const bar = el("div", { class: "gradient-bar", role: "img", "aria-label": "Gradient" });
        bar.style.background = "linear-gradient(90deg, " + stops.map((st) => rgba(st.color) + " " + (Math.round(Number(st.position) * 100) || 0) + "%").join(", ") + ")";
        box.append(bar);
        const write = (next, rot) => set({ type: "gradient", gradientType: kind, rotation: rot === undefined ? (v.rotation || 0) : rot,
          colors: next.map((st) => ({ color: st.color, position: Math.min(1, Math.max(0, st.position)) })) }, "Gradient");
        if (kind !== "radial") {
          const ang = el("input", { type: "number", value: String(v.rotation || 0), step: "15", disabled: !editable, "aria-label": "Angle" });
          ang.addEventListener("change", () => { const a = Number(ang.value); if (Number.isFinite(a)) write(stops, a); });
          box.append(this.field("Angle", ang));
        }
        stops.forEach((st, i) => {
          const col = el("input", { type: "color", value: hex6(st.color), disabled: !editable, "aria-label": "Stop " + (i + 1) + " colour" });
          col.addEventListener("change", () => { const next = stops.slice(); next[i] = { color: col.value.toUpperCase() + st.color.slice(7, 9), position: st.position }; write(next); });
          const pos = el("input", { type: "number", min: "0", max: "100", value: String(Math.round(st.position * 100)), disabled: !editable, "aria-label": "Stop " + (i + 1) + " position" });
          pos.addEventListener("change", () => { const x = Number(pos.value); if (Number.isFinite(x)) { const next = stops.slice(); next[i] = { color: st.color, position: x / 100 }; write(next); } });
          const drop = stops.length > 2 ? button("Remove stop " + (i + 1), { icon: "x", iconOnly: true, disabled: !editable, onclick: () => write(stops.filter((_, j) => j !== i)) }) : null;
          box.append(el("div", { class: "stop" }, col, pos, drop));
        });
        if (stops.length < 8) box.append(button("Add stop", { icon: "plus", disabled: !editable, onclick: () => {
          // halfway between the last two stops, in the last one's colour
          const a = stops[stops.length - 2], b = stops[stops.length - 1];
          const next = stops.slice(0, -1).concat([{ color: b.color, position: (a.position + b.position) / 2 }, b]);
          write(next);
        } }));
      } else if (kind === "image") {
        const grid = el("div", { class: "pictures", role: "listbox", "aria-label": "Pictures" });
        for (const pic of this.pictures) {
          const on = v && v.url === pic.url;
          const b = el("button", { type: "button", class: "picture" + (on ? " on" : ""), role: "option", "aria-selected": on ? "true" : "false",
            title: pic.url, "aria-label": "Use picture " + pic.url, disabled: !editable,
            onclick: () => set({ type: "image", url: pic.url, mode: (v && v.mode) || "cover" }, "Picture") });
          const img = el("img", { alt: "" });
          this.image("img:" + pic.key).then((u) => { if (u) img.src = u; });
          b.append(img);
          grid.append(b);
        }
        box.append(grid);
        const fit = el("select", { "aria-label": "Picture fit", disabled: !editable || !v });
        for (const [m, label] of [["cover", "Fill"], ["contain", "Fit"], ["stretch", "Stretch"]]) fit.append(el("option", { value: m, text: label }));
        fit.value = (v && v.mode) || "cover";
        fit.addEventListener("change", () => set({ type: "image", url: v.url, mode: fit.value }, "Picture fit"));
        box.append(this.field("Fit", fit));
        box.append(this.uploadButton(it, editable));
      } else if (kind !== "none") {
        // a variable, several fills or a component's fill: shown, replaced only on purpose
        const sw = el("div", { class: "swatch", title: shown || "" });
        sw.style.background = rgba(solidOf(it) || "#00000000");
        box.append(sw);
      }
      return box;
    }

    setFillKind(it, kind) {
      const fallback = solidOf(it) || (it.icon && it.icon.color) || "#D9D9D9FF";
      if (kind === "solid") return this.update(it.id, { fill: hexA(fallback) || "#D9D9D9FF" }, "Fill");
      if (kind === "none") return this.update(it.id, { fill: false }, "No fill");
      if (kind === "image") {
        if (this.pictures.length) return this.update(it.id, { fill: { type: "image", url: this.pictures[0].url, mode: "cover" } }, "Picture");
        return this.pickPicture(it);
      }
      const v = Array.isArray(it.df) ? it.df[0] : it.df;
      this.update(it.id, { fill: { type: "gradient", gradientType: kind, rotation: (v && v.rotation) || 0, colors: stopsOf(it.df, fallback) } }, "Gradient");
    }

    uploadButton(it, editable) {
      return button("Upload picture", { icon: "upload", disabled: !editable, id: "upload-picture", onclick: () => this.pickPicture(it) });
    }

    pickPicture(it) {
      const input = el("input", { type: "file", accept: "image/png,image/jpeg,image/webp,image/gif", hidden: true });
      input.addEventListener("change", () => { const f = input.files && input.files[0]; input.remove(); if (f) this.upload(it.id, f); });
      document.body.append(input);
      input.click();
    }

    async upload(id, file) {
      if (!this.canEdit()) return toast(this.leaseWords(), "danger");
      if (file.size > 1300000) return toast("Not added: pictures up to 1.3 MB can be sent from the browser", "danger");
      const data = await new Promise((ok, no) => {
        const r = new FileReader();
        r.onload = () => ok(String(r.result).replace(/^data:[^,]*,/, ""));
        r.onerror = () => no(r.error);
        r.readAsDataURL(file);
      }).catch(() => null);
      if (!data) return toast("Not added: that file can't be read", "danger");
      try {
        const r = await api(this.sid, "upload", { token: this.token, data });
        this.setPictures(r.pictures || this.pictures.concat([r.picture]));
        const it = this.model.byId.get(id);
        const v = it && (Array.isArray(it.df) ? it.df[0] : it.df);
        this.update(id, { fill: { type: "image", url: r.picture.url, mode: (v && v.mode) || "cover" } }, "Picture");
      } catch (e) {
        if (e.status === 409 && e.body.lease) this.setLease(e.body.lease);
        toast(e.message, "danger");
      }
    }

    renderProps() {
      const out = [];
      if (this.panel === "activity") {
        out.push(el("h2", { text: "Activity" }));
        if (!this.feed.length) out.push(el("p", { class: "muted", text: "No changes since you opened this design" }));
        for (const e of this.feed.slice().reverse()) {
          out.push(el("div", { class: "feed" }, el("strong", { text: e.who }), el("span", { text: e.label }), el("span", { class: "muted", text: ago(e.at) })));
        }
      } else if (this.panel === "snapshots") {
        out.push(el("h2", { text: "Snapshots" }));
        out.push(button("Save snapshot", { icon: "history", disabled: !this.canEdit(), id: "save-snapshot", onclick: async () => {
          try {
            const r = await api(this.sid, "snapshot", { token: this.token });
            this.snapshots = r.snapshots;
            toast("Saved " + r.snapshot.label);
          } catch (e) { toast(e.message, "danger"); }
          this.renderProps();
        } }));
        for (const s of this.snapshots) out.push(el("div", { class: "feed" }, el("strong", { text: s.label }), el("span", { text: s.by || "" }), el("span", { class: "muted", text: ago(s.at) })));
      } else if (this.panel === "conflicts") {
        out.push(el("h2", { text: "Conflicts" }));
        if (!this.conflicts.length) out.push(el("p", { class: "muted", text: "None" }));
        this.conflicts.forEach((c, i) => {
          const target = this.model.byId.get(c.op.id);
          const sides = c.field === "fill" && c.now ? el("div", { class: "row sides" },
            this.sideSwatch("Theirs", paintsOf(c.now.fill, this.picMap)), this.sideSwatch("Mine", paintsOf(c.op.props.fill, this.picMap))) : null;
          out.push(el("div", { class: "conflict" },
            el("strong", { text: (target && target.name) || c.op.id }),
            el("span", { class: "muted", text: (c.field ? c.field[0].toUpperCase() + c.field.slice(1) + ": " : "") + this.whyText(c).toLowerCase() }),
            sides,
            el("div", { class: "row" },
              button("Keep theirs", { onclick: () => { this.conflicts.splice(i, 1); if (!this.conflicts.length) this.panel = null; this.rebuild(); this.renderAll(); } }),
              c.rejected || !c.now ? null : button("Use mine", { kind: "primary", onclick: () => {
                this.conflicts.splice(i, 1);
                if (!this.conflicts.length) this.panel = null;
                this.queueRaw(Object.assign({}, c.op, { was: c.now }));
              } }))));
        });
        if (this.conflicts.length) out.push(button("Download all", { icon: "download", onclick: () => this.download() }));
      } else {
        const it = this.sel && this.model.byId.get(this.sel);
        if (!it) {
          out.push(el("h2", { text: this.name }), el("p", { class: "muted", text: (this.roots.length) + (this.roots.length === 1 ? " screen" : " screens") }));
          if (this.conflicts.length) out.push(button(this.conflicts.length + " conflicts", { icon: "alert", onclick: () => this.toggle("conflicts") }));
        } else {
          const ro = !this.canEdit();
          out.push(el("h2", { text: it.name || it.t }));
          const nameIn = el("input", { type: "text", value: it.name || "", disabled: ro, "aria-label": "Name" });
          nameIn.addEventListener("change", () => this.update(it.id, { name: nameIn.value }, "Rename"));
          out.push(this.field("Name", nameIn));
          out.push(this.noteFor(it.id, ["name"]));
          if (it.text) {
            const ta = el("textarea", { rows: "4", disabled: ro, "aria-label": "Text" });
            ta.value = it.text.s || "";
            ta.addEventListener("change", () => this.update(it.id, { content: ta.value }, "Edit text"));
            out.push(this.field("Text", ta));
            out.push(this.noteFor(it.id, ["content"]));
          }
          if (it.shape || it.text || it.icon) out.push(this.fillEditor(it, ro), this.noteFor(it.id, ["fill"]));
          const op = el("input", { type: "range", min: "0", max: "100", value: String(Math.round((it.op === undefined ? 1 : it.op) * 100)), disabled: ro, "aria-label": "Opacity" });
          op.addEventListener("change", () => this.update(it.id, { opacity: Number(op.value) / 100 }, "Opacity"));
          out.push(this.field("Opacity", op), this.noteFor(it.id, ["opacity"]));
          const geo = el("div", { class: "grid" });
          const pos = docPos(it, this.model.byId);
          const canMove = movable(it, this.model.byId), canSize = resizable(it, this.model.byId);
          for (const [k, v, ok] of [["x", pos.x, canMove], ["y", pos.y, canMove], ["width", it.box.w, canSize], ["height", it.box.h, canSize]]) {
            const n = el("input", { type: "number", value: String(Math.round(v * 100) / 100), disabled: ro || !ok, "aria-label": k });
            n.addEventListener("change", () => { const x = Number(n.value); if (Number.isFinite(x)) this.update(it.id, { [k]: x }, k === "x" || k === "y" ? "Move" : "Resize"); });
            geo.append(this.field(k === "width" ? "W" : k === "height" ? "H" : k.toUpperCase(), n));
          }
          out.push(geo, this.noteFor(it.id, ["x", "y", "width", "height"]));
          const vis = el("input", { type: "checkbox", checked: !it.hidden, disabled: ro, "aria-label": "Visible" });
          vis.addEventListener("change", () => this.update(it.id, { enabled: vis.checked }, vis.checked ? "Show" : "Hide"));
          out.push(el("label", { class: "check" }, vis, el("span", { text: "Visible" })));
          out.push(button("Delete", { icon: "trash", kind: "danger", disabled: ro, onclick: () => this.remove(it.id) }));
        }
      }
      this.propsEl.replaceChildren(...out.filter(Boolean));
    }
  }

  const r = route(location.pathname);
  if (r.page === "editor") editor(r.sid);
  else home();
})();
