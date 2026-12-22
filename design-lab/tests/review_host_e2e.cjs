#!/usr/bin/env node
// Lanes 28 + 29 end to end on the real loopback host: tests/review_host (the
// `zeron plugin design-review` loop from plugin_cli.rs, with the plugin IPC
// replaced by a Luau REPL over the assembled service and one private fixture
// Design) driven by headless Chromium. No live data, no real profile, no
// download or other native dialog.
//
// Covers: a view link reads the snapshot and no workspace (403 everywhere on
// /w/); an invite with edit opens /w/, claims and edits the live draft; the
// draft never reaches the snapshot; a downgrade to comment drops the open
// editor (no draft text left in the page, its storage or the HTTP cache) and
// every /w/ route and the old lease token; a reload of /w/ shows nothing;
// revoking a link ends the open review page; the host logs carry no secret.
//   node review_host_e2e.cjs --host BIN --luau DIR --luau-bin LUAU --playwright DIR [--chrome BIN] [--shots DIR]
// Chromium, the host and its REPL start with a private HOME and minimal env (review_browser.cjs).
"use strict";
const { spawn } = require("node:child_process");
const net = require("node:net");
const path = require("node:path");
const readline = require("node:readline");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const { launchOptions, privateEnv, contextOptions, guard } = require("./review_browser.cjs");

const arg = (name) => { const i = process.argv.indexOf("--" + name); return i > 0 ? process.argv[i + 1] : undefined; };
const { chromium } = require(path.join(arg("playwright"), "index.js"));
const shots = arg("shots");
const DRAFT = "Draft only words";
const PUBLISHED = "Published title";

function startHost() {
  // The host and its Luau REPL get the same private environment as the
  // browser: PATH holds only the system dirs and the Luau binary's own.
  const luau = fs.realpathSync(arg("luau-bin"));
  assert.ok(path.basename(luau) === "luau" && !require("./review_browser.cjs").isScript(luau), "a real luau binary: " + luau);
  const env = privateEnv({ PATH: path.dirname(luau) + ":/usr/bin:/bin" });
  const child = spawn(arg("host"), [arg("luau")], { stdio: ["ignore", "pipe", "pipe"], env });
  const log = [];
  readline.createInterface({ input: child.stderr }).on("line", (l) => log.push(l));
  return new Promise((resolve, reject) => {
    let control;
    child.on("exit", (c) => reject(new Error("host exited " + c + "\n" + log.join("\n"))));
    readline.createInterface({ input: child.stdout }).on("line", (l) => {
      const c = l.match(/^control (\d+)$/);
      if (c) control = Number(c[1]);
      const r = l.match(/^review (http:\/\/127\.0\.0\.1:\d+)$/);
      if (r) resolve({ child, log, control, origin: r[1] });
    });
  });
}

// The Lab window's own service calls, one JSON line each.
function owner(port) {
  const sock = net.connect(port, "127.0.0.1");
  const lines = readline.createInterface({ input: sock });
  const waiting = [];
  lines.on("line", (l) => waiting.shift()(JSON.parse(l)));
  const call = (m, args) => new Promise((resolve) => {
    waiting.push(resolve);
    sock.write(JSON.stringify({ m, args: args || {} }) + "\n");
  }).then((r) => {
    if (!r.ok) throw new Error(m + ": " + r.message);
    return r.value;
  });
  call.close = () => sock.end();
  return call;
}

// Polls with page.evaluate (CDP, not eval): the pages' CSP forbids eval,
// which page.waitForFunction would need, and the test keeps that CSP.
async function until(page, fn, arg, ms) {
  const end = Date.now() + (ms || 15000);
  for (;;) {
    if (await page.evaluate(fn, arg).catch(() => false)) return;
    if (Date.now() > end) throw new Error("timed out waiting for " + fn.toString().slice(0, 120));
    await new Promise((r) => setTimeout(r, 150));
  }
}

const api = (page, url, opts) => page.evaluate(async ([url, opts]) => {
  const sid = url.match(/\/[rw]\/([0-9a-f]+)/)[1];
  const bearer = sessionStorage.getItem("zr:" + sid);
  const r = await fetch(url, { method: opts.method || "GET", credentials: "omit", cache: "no-store",
    headers: Object.assign({ "content-type": "application/json" }, bearer ? { authorization: "Bearer " + bearer } : {}),
    body: opts.body ? JSON.stringify(opts.body) : undefined });
  let data = null;
  try { data = await r.json(); } catch (e) { data = null; }
  return { status: r.status, data };
}, [url, opts || {}]);

// Everything the page could still show or keep: DOM text, form values,
// attributes (SVG text, titles), web storage.
const leftovers = (page) => page.evaluate(() => {
  const parts = [document.documentElement.outerHTML];
  for (const el of document.querySelectorAll("input,textarea")) parts.push(el.value);
  for (const s of [localStorage, sessionStorage]) for (let i = 0; i < s.length; i++) parts.push(s.getItem(s.key(i)));
  return parts.join("\n");
});

(async () => {
  const host = await startHost();
  const { origin } = host;
  const call = owner(host.control);
  const browser = await chromium.launch(launchOptions(arg("chrome")));
  const errors = [];
  const watch = (page, who) => {
    page.on("pageerror", (e) => errors.push(who + " pageerror: " + (e.stack || e.message)));
    page.on("console", (m) => { if (m.type() === "error") errors.push(who + " console: " + m.text()); });
  };
  const steps = [];
  const step = (s) => { steps.push(s); };
  try {
    // ── owner publishes and makes two links ───────────────────────────────
    const { did } = await call("fixture");
    let pub = await call("share_publish", { did });
    if (pub.needsConfirm) pub = await call("share_publish", { did, force: true });
    assert.equal(pub.n, 1, "revision 1 published");
    const sid = pub.sid;
    const view = await call("share_link", { did, action: "create", kind: "anyone", rights: { comment: true, live: true, edit: true } });
    const invite = await call("share_link", { did, action: "create", kind: "invite", email: "editor@fixture.test", rights: { comment: true, live: true, edit: true } });
    assert.ok(view.url.startsWith(origin + "/r/" + sid + "#k="), "link on the loopback host: " + view.url);
    const st0 = await call("share_state", { did });
    const anyone = st0.share.links.find((l) => l.id === view.link.id);
    assert.ok(!anyone.rights.live && !anyone.rights.edit, "an anyone link never gets live or edit");
    step("published rev 1, anyone link (live/edit stripped), invite with edit");

    // ── a view link: the snapshot, and no workspace ───────────────────────
    const vctx = await browser.newContext(contextOptions({ viewport: { width: 1280, height: 800 }, acceptDownloads: false }));
    const vblocked = await guard(vctx, [origin]);
    const vpage = await vctx.newPage();
    watch(vpage, "viewer");
    await vpage.goto(view.url);
    await vpage.waitForSelector("header h1");
    assert.equal(await vpage.textContent("header h1"), "Checkout fixture");
    await until(vpage, (t) => { const f = document.querySelector(".canvas iframe"); return f && f.srcdoc.includes(t) && f.srcdoc.includes("data:image/png;base64"); }, PUBLISHED);
    assert.equal(await vpage.evaluate(() => location.hash), "", "key gone from the address");
    for (const name of ["state", "scene", "sync", "lease", "edit", "snapshot", "handoff", "upload"]) {
      const r = await api(vpage, origin + "/w/" + sid + "/api/" + name, { method: "POST", body: {} });
      assert.equal(r.status, 403, "view link /w/ " + name);
      assert.equal(r.data.error, "no_workspace");
    }
    assert.equal((await api(vpage, origin + "/w/" + sid + "/api/image?k=x")).status, 403, "view link /w/ image");
    await vpage.goto(origin + "/w/" + sid);
    await vpage.waitForSelector("text=Review only");
    assert.ok(!(await leftovers(vpage)).includes("Hero"), "no workspace data for a view link");
    await vpage.goto(origin + "/r/" + sid);
    await vpage.waitForSelector("header h1");
    step("view link: snapshot renders, /w/ state|scene|sync|lease|edit|snapshot|handoff|upload|image all 403 no_workspace");

    // ── an invite with edit: the live workspace ───────────────────────────
    const ectx = await browser.newContext(contextOptions({ viewport: { width: 1400, height: 860 }, acceptDownloads: false }));
    const eblocked = await guard(ectx, [origin]);
    const imageCache = new Map();
    const epage = await ectx.newPage();
    watch(epage, "editor");
    let leaseToken = null;
    const images = new Set();
    epage.on("response", async (r) => {
      if (/\/w\/[0-9a-f]+\/api\/image\?/.test(r.url()) && r.status() === 200) { images.add(r.url()); imageCache.set(r.url(), r.headers()["cache-control"] || ""); }
      if (!/\/w\/[0-9a-f]+\/api\/lease$/.test(r.url())) return;
      try { const d = await r.json(); if (d && d.token) leaseToken = d.token; if (d && d.lease && d.lease.token) leaseToken = d.lease.token; } catch (e) { /* not JSON */ }
    });
    await epage.goto(invite.url);
    await epage.waitForSelector("header h1");
    await epage.goto(origin + "/w/" + sid);
    await epage.waitForSelector("#stage svg", { timeout: 15000 });
    await epage.waitForSelector("#release", { timeout: 15000 });
    await epage.click("#layers >> text=Title");
    const text = epage.getByLabel("Text");
    await text.fill(DRAFT);
    await text.press("Tab"); // blur: one change, as a person makes it
    let draft;
    for (let i = 0; i < 40; i++) {
      draft = await call("draft", { did });
      if (draft.names["title.content"] === DRAFT) break;
      await epage.waitForTimeout(250);
    }
    assert.equal(draft.names["title.content"], DRAFT, "the browser edit reached the Lab's live draft");
    await until(epage, (t) => document.querySelector("#stage svg").textContent.includes(t), DRAFT);
    await epage.waitForTimeout(600);
    assert.ok(!(await epage.isVisible("text=conflicted")), "a single edit never conflicts with itself");
    if (shots) await epage.screenshot({ path: path.join(shots, "host-editor-live.png") });
    const wstate = await api(epage, origin + "/w/" + sid + "/api/state", { method: "POST", body: {} });
    assert.equal(wstate.status, 200, "editor reads workspace state");
    assert.ok(leaseToken, "the editor holds a lease token");
    step("invite: /w/ editor claimed the lease and edited the live draft through the host");

    // The draft never reaches the snapshot.
    await vpage.reload();
    await until(vpage, (t) => { const f = document.querySelector(".canvas iframe"); return f && f.srcdoc.includes(t); }, PUBLISHED);
    assert.ok(!(await leftovers(vpage)).includes(DRAFT), "view page shows no live draft");
    for (const scr of ["home", "done"]) {
      const f = await api(vpage, origin + "/r/" + sid + "/api/frame?rev=1&screen=" + scr);
      assert.equal(f.status, 200);
      assert.ok(!JSON.stringify(f.data).includes(DRAFT), "frame " + scr + " is the snapshot");
    }
    step("view link after the edit: snapshot frames still the published text, no draft");

    // ── downgrade the invite to comment only, editor open ─────────────────
    const token = await epage.evaluate(() => { for (let i = 0; i < sessionStorage.length; i++) { const k = sessionStorage.key(i); if (k.startsWith("zr:")) return sessionStorage.getItem(k); } return null; });
    assert.ok(token, "editor bearer");
    await call("share_link", { did, action: "update", id: invite.link.id, rights: { comment: true } });
    // Within one heartbeat the open editor must stop showing the live draft.
    let cleared = false;
    for (let i = 0; i < 24 && !cleared; i++) {
      await epage.waitForTimeout(250);
      cleared = !(await leftovers(epage)).includes(DRAFT);
    }
    if (shots) await epage.screenshot({ path: path.join(shots, "host-editor-downgraded.png") });
    const stillShown = !cleared;
    for (const name of ["state", "scene", "sync", "lease", "edit", "snapshot", "handoff", "upload"]) {
      const r = await api(epage, origin + "/w/" + sid + "/api/" + name, { method: "POST", body: { token: leaseToken, ops: [{ id: "title", set: { content: "after downgrade" } }] } });
      assert.equal(r.status, 403, "downgraded /w/ " + name);
      assert.equal(r.data.error, "no_workspace");
    }
    assert.equal((await api(epage, origin + "/w/" + sid + "/api/image?k=x")).status, 403, "downgraded /w/ image");
    assert.equal((await call("draft", { did })).names["title.content"], DRAFT, "no write after the downgrade");
    assert.ok(images.size > 0, "the editor loaded the fixture picture through /w/");
    for (const u of images) {
      // the guard's routing bypasses the browser's HTTP cache, so the header is what proves it
      assert.ok(/no-store/.test(imageCache.get(u)), "workspace picture served no-store: " + u + " (" + imageCache.get(u) + ")");
      const cached = await epage.evaluate(async (u) => {
        try { const r = await fetch(u, { cache: "only-if-cached", mode: "same-origin" }); return r.status; } catch (e) { return "none"; }
      }, u);
      assert.notEqual(cached, 200, "workspace picture still in the HTTP cache: " + u);
      assert.equal((await api(epage, u)).status, 403, "downgraded picture " + u);
    }
    const ws = await call("ws_state", { did, session: "win:test" });
    assert.ok(!ws.lease.holder || ws.lease.holder.kind !== "web", "the browser lease was dropped");
    // A reload shows nothing of the workspace.
    await epage.goto(origin + "/w/" + sid);
    await epage.waitForSelector("text=Review only");
    assert.ok(!(await leftovers(epage)).includes(DRAFT), "reloaded /w/ shows no draft");
    // The same session still reviews the snapshot and may comment.
    await epage.goto(origin + "/r/" + sid);
    await until(epage, (t) => { const f = document.querySelector(".canvas iframe"); return f && f.srcdoc.includes(t); }, PUBLISHED);
    assert.ok(!(await leftovers(epage)).includes(DRAFT), "review page after downgrade: snapshot only");
    step("downgrade to comment: every /w/ route 403 no_workspace, old lease token refused, lease dropped, reload and review page show no draft"
      + (stillShown ? "; OPEN EDITOR STILL SHOWED THE DRAFT" : "; open editor cleared the draft"));

    // ── revoke the view link with its page open ───────────────────────────
    await call("share_link", { did, action: "revoke", id: view.link.id });
    await vpage.waitForSelector("text=Open the review link again", { timeout: 9000 });
    assert.ok(!(await leftovers(vpage)).includes(PUBLISHED), "revoked page keeps no snapshot");
    assert.equal(await vpage.evaluate((k) => sessionStorage.getItem(k), "zr:" + sid), null, "bearer dropped");
    step("revoke: open review page ended, snapshot and bearer gone");

    // ── the host logged no secret ─────────────────────────────────────────
    const secrets = [view.token, invite.token, token].filter(Boolean);
    for (const l of host.log) for (const s of secrets) assert.ok(!l.includes(s), "secret in the host log: " + l);
    assert.ok(host.log.some((l) => /^GET \/w\/[0-9a-f]+ 200$/.test(l)), "host logs method, path, status");
    step("host log: " + host.log.length + " lines, method/path/status only, no token or session");

    await vctx.close();
    await ectx.close();
    assert.deepEqual([...vblocked, ...eblocked], [], "nothing outside the host's loopback origin was requested");
    step("origin guard: every request, redirect, WebSocket and worker stayed on " + origin);
    // (Playwright's service worker block touches navigator.serviceWorker in the sandboxed design frame)
    const other = errors.filter((e) => !/401|403|409|Failed to load resource/.test(e) && !/Failed to read the 'serviceWorker' property/.test(e));
    assert.deepEqual(other, [], "no page errors");
    console.log(steps.map((s) => "  " + s).join("\n"));
    if (stillShown) {
      console.log("review_host_e2e: FAILED open editor kept showing the live draft after the downgrade");
      process.exitCode = 1;
    } else {
      console.log("review_host_e2e: ok");
    }
  } catch (e) {
    console.log(steps.map((s) => "  " + s).join("\n"));
    console.log(host.log.slice(-15).join("\n"));
    console.log("page errors:\n" + errors.join("\n"));
    throw e;
  } finally {
    await browser.close();
    call.close();
    host.child.kill("SIGINT");
  }
})().catch((e) => { console.error(e); process.exit(1); });
