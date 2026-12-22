#!/usr/bin/env node
// Lane 28: the browser review page in headless Chromium against real engine
// output (review_web_fixture.luau) behind a small stand-in for the plugin's
// review_http semantics. Checks the fragment key exchange, sessionStorage
// bearer (never a cookie, never a key in a request line), the sandboxed
// srcdoc frame with inlined content-hash assets, placing a pin with a guest
// name, polling, and revocation on the open page.
//   node review_web_e2e.cjs --fixture F --playwright DIR [--chrome BIN] [--shots DIR]
// Chromium starts through review_browser.cjs: the real binary, a private HOME, sandbox on.
"use strict";
const http = require("node:http");
const path = require("node:path");
const fs = require("node:fs");
const assert = require("node:assert/strict");
const { launchOptions, contextOptions, guard } = require("./review_browser.cjs");

const arg = (name) => { const i = process.argv.indexOf("--" + name); return i > 0 ? process.argv[i + 1] : undefined; };
const fx = JSON.parse(fs.readFileSync(arg("fixture"), "utf8"));
const { chromium } = require(path.join(arg("playwright"), "index.js"));
const shots = arg("shots");

const TOKEN = "0123456789abcdef0123456789abcdef";
const SESSION = "fedcba9876543210fedcba9876543210";
const sid = fx.sid;
const seen = [];
let revoked = false;
let identity = null;
const threads = [];
const hidden = new Set(); // threads the Lab made internal
let commentsOff = false; // the server can't read the internal flag
let revShift = 0; // a newer revision the next state poll reports as the latest
let staleRev = null; // a revision withdrawn under an open page: writes naming it get 410
let statePolls = 0;
const posts = []; // every comment payload the page sent
const LABEL = (name) => name + " (guest 3fa9c1, unverified)";

async function waitFor(cond, ms) {
  const end = Date.now() + (ms || 15000);
  while (!cond()) {
    if (Date.now() > end) throw new Error("timed out waiting for " + cond.toString().slice(0, 120));
    await new Promise((r) => setTimeout(r, 100));
  }
}
const R0 = fx.state.rev;

// Polls with evaluate (CDP), not waitForFunction: the page's CSP forbids the eval that needs.
async function until(page, fn, arg, ms) {
  const end = Date.now() + (ms || 15000);
  for (;;) {
    if (await page.evaluate(fn, arg).catch(() => false)) return;
    if (Date.now() > end) throw new Error("timed out waiting for " + fn.toString().slice(0, 120));
    await new Promise((r) => setTimeout(r, 150));
  }
}

function reply(res, status, body, type, headers) {
  res.writeHead(status, Object.assign({ "content-type": type || "application/json; charset=utf-8", "cache-control": "no-store",
    "x-content-type-options": "nosniff", "referrer-policy": "no-referrer", "x-frame-options": "DENY" }, headers || {}));
  res.end(typeof body === "string" ? body : JSON.stringify(body));
}

const server = http.createServer((req, res) => {
  let body = "";
  req.on("data", (c) => { body += c; });
  req.on("end", () => {
    const url = new URL(req.url, "http://127.0.0.1");
    seen.push({ method: req.method, url: req.url, auth: req.headers.authorization, cookie: req.headers.cookie, origin: req.headers.origin });
    if (url.pathname === "/r/_/review.js") return reply(res, 200, fx.js, "text/javascript; charset=utf-8");
    if (url.pathname === "/r/_/review.css") return reply(res, 200, fx.css, "text/css; charset=utf-8");
    if (url.pathname === "/r/" + sid) return reply(res, 200, fx.page, "text/html; charset=utf-8", { "content-security-policy": fx.pageCsp });
    const m = url.pathname.match(/^\/r\/([0-9a-f]+)\/api\/(\w+)$/);
    if (!m || m[1] !== sid) return reply(res, 404, { error: "not_found" });
    const name = m[2];
    if (name === "exchange") {
      const k = JSON.parse(body || "{}").k;
      return k === TOKEN && !revoked ? reply(res, 200, { session: SESSION, id: "s1" }) : reply(res, 403, { error: "no_access", message: "This link is not valid" });
    }
    if (req.headers.authorization !== "Bearer " + SESSION || revoked) return reply(res, 401, { error: "no_session", message: "Open the review link again" });
    if (name === "state") {
      statePolls++;
      const st = JSON.parse(JSON.stringify(fx.state));
      st.rev += revShift; st.latest += revShift;
      delete st.commentsOff;
      // as zeron.json writes them: an empty list is {}
      const visible = commentsOff ? [] : threads.filter((t) => !hidden.has(t.id)).map((t) => Object.assign({}, t, { replies: t.replies.length ? t.replies : {} }));
      st.threads = visible.length ? visible : {};
      if (commentsOff) st.commentsOff = true;
      st.identity = identity ? { kind: "guest", name: identity.name, label: identity.name + " (guest, unverified)", author: LABEL(identity.name) } : { kind: "anonymous", label: "Guest" };
      return reply(res, 200, st);
    }
    if (name === "frame") return reply(res, 200, fx.frames[url.searchParams.get("screen")]);
    if (name === "asset") {
      if (url.searchParams.get("h") !== fx.asset.h) return reply(res, 404, { error: "not_found" });
      res.writeHead(200, { "content-type": fx.asset.mime });
      return res.end(Buffer.from(fx.asset.data, "base64"));
    }
    if (name === "identity") { identity = JSON.parse(body); return reply(res, 200, { identity: { kind: "guest", name: identity.name, label: identity.name + " (guest, unverified)", author: LABEL(identity.name) } }); }
    if (name === "comment") {
      if (!identity) return reply(res, 428, { error: "identity", message: "Add your name before commenting" });
      const b = JSON.parse(body);
      posts.push(b);
      if (b.thread) {
        const t = threads.find((x) => x.id === b.thread);
        if (!t || hidden.has(t.id) || commentsOff) return reply(res, 404, { error: "not_found", message: "No such thread" });
        // as the server: bound to a live revision, never guessed
        if (typeof b.rev !== "number") return reply(res, 409, { error: "reload", message: "This page is out of date. Reload it and try again" });
        if (b.rev === staleRev) return reply(res, 410, { error: "withdrawn", message: "This revision was withdrawn. Nothing was sent" });
        if (b.action && !t.own) return reply(res, 403, { error: "lab_thread", message: "Only the owner can resolve or reopen this thread" });
        if (b.action === "resolve" || b.action === "reopen") t.resolved = b.action === "resolve";
        else t.replies.push({ id: t.id + "r" + (t.replies.length + 1), text: b.text, author: LABEL(identity.name), at: 1800000001 });
        return reply(res, 200, { ok: true, thread: t.id });
      }
      if (commentsOff) return reply(res, 503, { error: "comments_off", message: "Comments are unavailable right now" });
      threads.push({ id: "c" + (threads.length + 1), n: threads.length + 1, screen: b.screen, x: b.x, y: b.y, text: b.text,
        author: LABEL(identity.name), at: 1800000000, resolved: false, rev: b.rev, replies: [], own: true });
      return reply(res, 200, { ok: true, thread: "c" + threads.length });
    }
    return reply(res, 404, { error: "not_found" });
  });
});

(async () => {
  await new Promise((r) => server.listen(0, "127.0.0.1", r));
  const origin = "http://127.0.0.1:" + server.address().port;
  const browser = await chromium.launch(launchOptions(arg("chrome")));
  const errors = [];
  const blocked = [];
  const open = async (o) => {
    const c = await browser.newContext(contextOptions(o));
    const rec = await guard(c, [origin]);
    c.on("close", () => blocked.push(...rec));
    return { c, rec };
  };
  try {
    for (const scheme of ["dark", "light"]) {
      revoked = false; identity = null; threads.length = 0; hidden.clear(); commentsOff = false; revShift = 0; staleRev = null;
      const { c: ctx } = await open({ colorScheme: scheme, viewport: { width: 1280, height: 800 } });
      const page = await ctx.newPage();
      page.on("console", (m) => { if (m.type() === "error") errors.push(m.text()); });
      page.on("pageerror", (e) => errors.push(String(e)));
      await page.goto(origin + "/r/" + sid + "#k=" + TOKEN);
      await page.waitForSelector("header h1");
      assert.equal(await page.textContent("header h1"), "Checkout");
      assert.equal(await page.evaluate(() => location.hash), "", "key removed from the address");
      assert.equal(await page.evaluate((k) => sessionStorage.getItem(k), "zr:" + sid), SESSION, "bearer in sessionStorage");
      assert.equal(await page.evaluate(() => document.cookie), "", "no cookies");
      const frame = page.locator(".canvas iframe");
      await until(page, () => { const f = document.querySelector(".canvas iframe"); return f && f.srcdoc.includes("data:image/png;base64"); });
      assert.equal(await frame.getAttribute("sandbox"), "", "sandboxed");
      const srcdoc = await frame.evaluate((f) => f.srcdoc);
      assert.ok(!srcdoc.includes("zr-asset:"), "assets inlined");
      assert.ok(srcdoc.includes("Content-Security-Policy"), "frame CSP");
      const inner = page.frames().find((f) => f !== page.mainFrame());
      await inner.waitForSelector("text=Checkout");
      assert.ok(await page.isVisible("text=Read-only snapshot"), "snapshot state shown");
      // place a pin with C, name prompt, post
      await page.keyboard.press("c");
      const box = await page.locator(".overlay").boundingBox();
      await page.mouse.click(box.x + box.width * 0.5, box.y + box.height * 0.25);
      await page.fill("#draft-text", "Make the hero taller");
      // a newer revision arrives on a poll before Post, then the name prompt: the pin
      // still names the revision it was placed on, and its text survives the poll
      await page.click("header h1");
      revShift = 1;
      const p0 = statePolls;
      await waitFor(() => statePolls > p0, 9000);
      await page.waitForTimeout(300);
      assert.equal(await page.inputValue("#draft-text"), "Make the hero taller", "the draft text survived the poll");
      await page.click("text=Post");
      await page.waitForSelector("dialog[open]");
      await page.fill("dialog input[type=text]", "Ana");
      await page.click("dialog button[type=submit]");
      await page.waitForSelector(".thread >> text=Make the hero taller");
      assert.equal(posts[posts.length - 1].rev, R0, "the pin names the revision it was placed on, not the one polled since");
      revShift = 0;
      assert.ok(await page.isVisible(".pin >> text=1"), "pin drawn");
      const t = threads[0];
      assert.ok(Math.abs(t.x - 0.5) < 0.02 && Math.abs(t.y - 0.25) < 0.02, "normalized position " + t.x + "," + t.y);
      assert.equal(t.screen, "home");
      assert.ok(await page.isVisible("text=" + LABEL("Ana")), "guest label: name, opaque tag, unverified");
      if (shots) await page.screenshot({ path: path.join(shots, "review-page-" + scheme + ".png") });
      assert.equal(await page.textContent("#rights"), "You can comment", "rights stated");
      assert.equal(await page.isVisible(".tabs"), false, "no pane tabs on a desktop");
      // a phone: one pane at a time, all of it usable
      const { c: phone } = await open({ colorScheme: scheme, viewport: { width: 390, height: 844 }, isMobile: true, hasTouch: true });
      const p = await phone.newPage();
      p.on("console", (m) => { if (m.type() === "error") errors.push(m.text()); });
      p.on("pageerror", (e) => errors.push(String(e)));
      await p.goto(origin + "/r/" + sid + "#k=" + TOKEN);
      await p.waitForSelector("#tab-design[aria-selected=true]");
      await until(p, () => { const f = document.querySelector(".canvas iframe"); return f && f.srcdoc.includes("data:image/png;base64"); });
      const canvasW = (await p.locator(".stage > div").boundingBox()).width;
      assert.ok(canvasW >= 340, "the design gets the width: " + canvasW);
      assert.equal(await p.isVisible("#pane-comments"), false, "comments are a pane of their own");
      assert.equal(await p.textContent("#rights"), "You can comment", "rights on a phone");
      assert.equal(await p.textContent("#tab-comments .num"), "1", "open comments counted on the tab");
      // secondary labels: at least 4.5:1 against their background
      const ratio = await p.evaluate(() => {
        const rgb = (c) => c.match(/[\d.]+/g).slice(0, 3).map(Number);
        const lum = (c) => { const v = rgb(c).map((x) => { x /= 255; return x <= 0.03928 ? x / 12.92 : Math.pow((x + 0.055) / 1.055, 2.4); }); return 0.2126 * v[0] + 0.7152 * v[1] + 0.0722 * v[2]; };
        const sub = document.querySelector(".sub > span:last-child");
        const fg = getComputedStyle(sub).color, bg = getComputedStyle(document.querySelector(".bar")).backgroundColor;
        const a = lum(fg), b = lum(bg);
        return (Math.max(a, b) + 0.05) / (Math.min(a, b) + 0.05);
      });
      assert.ok(ratio >= 4.5, "secondary label contrast " + ratio.toFixed(2));
      if (shots) await p.screenshot({ path: path.join(shots, "review-phone-" + scheme + "-design.png") });
      await p.tap("#tab-comments");
      await p.waitForSelector("#pane-comments .thread >> text=Make the hero taller");
      assert.ok((await p.locator("#pane-comments").boundingBox()).width >= 380, "comments use the full width");
      if (shots) await p.screenshot({ path: path.join(shots, "review-phone-" + scheme + "-comments.png") });
      await p.tap("#pane-comments .thread");
      await p.waitForSelector("#tab-design[aria-selected=true]");
      await p.tap("#tab-screens");
      await p.tap("#pane-screens >> text=Done");
      await p.waitForSelector("#tab-design[aria-selected=true]");
      assert.equal(await p.getAttribute(".canvas iframe", "title"), "Done", "screen switched");
      // comment from a phone: Comment, tap the design, write, post
      await p.tap("#tab-screens");
      await p.tap("#pane-screens >> text=Home");
      await p.getByRole("button", { name: "Comment", exact: true }).tap();
      const ob = await p.locator(".overlay").boundingBox();
      await p.touchscreen.tap(ob.x + ob.width * 0.3, ob.y + ob.height * 0.6);
      await p.waitForSelector("#tab-comments[aria-selected=true]");
      await p.fill("#draft-text", "Footer feels tight");
      assert.equal(fx.state.audience, "link", "the real state names the audience");
      assert.equal(await p.textContent(".thread.active .seen"), "Only the owner and people using this link can see this", "the composer says who sees a new comment");
      await p.tap("text=Post");
      await p.waitForSelector(".thread >> text=Footer feels tight");
      const t2 = threads[threads.length - 1];
      assert.ok(Math.abs(t2.x - 0.3) < 0.03 && Math.abs(t2.y - 0.6) < 0.03, "phone pin position " + t2.x + "," + t2.y);
      // arrow keys move between the tabs
      await p.focus("#tab-comments");
      await p.keyboard.press("ArrowLeft");
      await p.waitForSelector("#tab-design[aria-selected=true]");
      await phone.close();
      threads.pop();
      // the Lab makes the open thread internal (or withdraws its revision) while a reply is
      // being written: the stale page's reply is refused, and the thread, its pin and its draft leave
      await page.click(".overlay .pin");
      await page.waitForSelector(".thread.active >> text=Make the hero taller");
      assert.equal(await page.textContent(".thread.active .seen"), "Only the owner and people using this link can see this", "the reply box says who sees a reply");
      await page.fill("textarea[aria-label='Reply to comment 1']", "Draft that must vanish");
      hidden.add("c1");
      await page.click(".thread >> button:has-text('Reply')");
      await page.waitForSelector(".thread >> text=Make the hero taller", { state: "detached", timeout: 9000 });
      const body1 = await page.evaluate(() => document.body.innerText + document.body.innerHTML);
      assert.ok(!body1.includes("Make the hero taller") && !body1.includes("Draft that must vanish"), "no text of the private thread or its draft");
      assert.equal(await page.locator(".overlay .pin").count(), 0, "no pin left on the design");
      assert.equal(threads[0].replies.length, 0, "the stale reply never landed");
      // shared again: back without the old draft
      hidden.delete("c1");
      await page.waitForSelector(".thread >> text=Make the hero taller", { timeout: 9000 });
      assert.equal(await page.locator(".thread.active").count(), 0, "it is no longer the selected thread");
      assert.equal(await page.inputValue("textarea[aria-label='Reply to comment 1']"), "", "the draft did not come back");
      // a reply is bound to the revision it was written on, across polling
      await page.fill("textarea[aria-label='Reply to comment 1']", "Written on the first revision");
      await page.click("header h1");
      revShift = 1;
      const p1 = statePolls;
      await waitFor(() => statePolls > p1, 9000);
      await page.waitForTimeout(300);
      assert.equal(await page.inputValue("textarea[aria-label='Reply to comment 1']"), "Written on the first revision", "reply draft kept across the poll");
      await page.click(".thread >> button:has-text('Reply')");
      await waitFor(() => threads[0].replies.length === 1, 9000);
      assert.equal(posts[posts.length - 1].rev, R0, "the reply names the revision it was written on");
      // the revision the page shows is withdrawn under it: reply and resolve are refused, nothing lands
      staleRev = R0 + 1;
      await page.fill("textarea[aria-label='Reply to comment 1']", "Sent from a withdrawn page");
      await page.click(".thread >> button:has-text('Reply')");
      await page.waitForSelector(".toast >> text=This revision was withdrawn. Nothing was sent");
      assert.equal(posts[posts.length - 1].rev, R0 + 1, "named the withdrawn revision");
      assert.equal(threads[0].replies.length, 1, "the stale reply never landed");
      const n0 = posts.length;
      await page.click(".thread >> button:has-text('Resolve')");
      await waitFor(() => posts.length > n0, 9000);
      assert.equal(posts[posts.length - 1].action, "resolve");
      assert.equal(posts[posts.length - 1].rev, R0 + 1, "resolve names the page's revision");
      assert.equal(threads[0].resolved, false, "the stale resolve never landed");
      staleRev = null; revShift = 0; threads[0].replies.length = 0;
      const p2 = statePolls;
      await waitFor(() => statePolls > p2, 9000);
      // a thread from the Lab: guests reply, only the owner resolves (no Resolve or Reopen here)
      threads.push({ id: "lab1", n: 9, screen: "home", x: 0.8, y: 0.8, text: "Owner asks everyone", author: "Owner", at: 1800000002, resolved: false, replies: [] });
      const p3 = statePolls;
      await waitFor(() => statePolls > p3, 9000);
      await page.waitForSelector(".thread >> text=Owner asks everyone");
      const labBox = page.locator(".thread", { hasText: "Owner asks everyone" });
      assert.equal(await labBox.locator("button:has-text('Resolve'), button:has-text('Reopen')").count(), 0, "no Resolve or Reopen on a Lab thread");
      assert.equal(await labBox.locator("button:has-text('Reply')").count(), 1, "Reply is there");
      const ownBox = page.locator(".thread", { hasText: "Make the hero taller" });
      assert.equal(await ownBox.locator("button:has-text('Resolve')").count(), 1, "the guest's own thread keeps Resolve");
      await labBox.locator("textarea").fill("Guest answers the owner");
      await labBox.locator("button:has-text('Reply')").click();
      await waitFor(() => threads[threads.length - 1].replies.length === 1, 9000);
      threads[threads.length - 1].resolved = true; // the owner resolves it in the Lab
      const p4 = statePolls;
      await waitFor(() => statePolls > p4, 9000);
      // it leaves the open list, and shows as resolved under All
      await page.waitForSelector(".thread >> text=Owner asks everyone", { state: "detached", timeout: 9000 });
      await page.selectOption("select[aria-label=Show]", "all");
      await page.waitForSelector(".thread:has-text('Owner asks everyone') >> .chip.ok");
      await page.selectOption("select[aria-label=Show]", "open");
      threads.pop();
      // every thread write named a revision
      assert.ok(posts.filter((b) => b.thread).every((b) => typeof b.rev === "number"), "no thread write without a revision");
      // private again with nothing focused: the next poll drops it
      await page.click("header h1");
      hidden.add("c1");
      await page.waitForSelector(".thread >> text=Make the hero taller", { state: "detached", timeout: 9000 });
      hidden.delete("c1");
      // the server can't read the flag: no threads and no commenting
      commentsOff = true;
      await page.waitForSelector("text=Comments are unavailable right now", { timeout: 9000 });
      assert.equal(await page.getByRole("button", { name: "Comment", exact: true }).count(), 0, "no Comment button");
      assert.equal(await page.textContent("#rights"), "You can comment", "the link's rights are still stated");
      assert.equal(await page.locator(".overlay .pin").count(), 0, "no pins");
      if (shots) await page.screenshot({ path: path.join(shots, "review-comments-off-" + scheme + ".png") });
      commentsOff = false;
      await page.waitForSelector(".thread >> text=Make the hero taller", { timeout: 9000 });
      // revocation reaches the open page on its next poll
      revoked = true;
      await page.waitForSelector("text=Open the review link again", { timeout: 9000 });
      assert.equal(await page.evaluate((k) => sessionStorage.getItem(k), "zr:" + sid), null, "bearer dropped");
      // a second tab without the key has no access
      const other = await ctx.newPage();
      await other.goto(origin + "/r/" + sid);
      await other.waitForSelector("text=Open the review link again");
      await ctx.close();
    }
  } catch (e) {
    console.error("page errors:", JSON.stringify(errors), "blocked:", JSON.stringify(blocked));
    if (shots) for (const c of browser.contexts()) for (const pg of c.pages()) await pg.screenshot({ path: path.join(shots, "failure-" + Math.random().toString(16).slice(2, 6) + ".png") }).catch(() => {});
    throw e;
  } finally {
    await browser.close();
    server.close();
  }
  for (const r of seen) {
    assert.ok(!r.cookie, "a request carried a cookie: " + r.url);
    assert.ok(!/[?&]k=/.test(r.url), "a key in a request line: " + r.url);
    if (r.method === "POST") assert.equal(r.origin, origin, "same-origin POST");
    if (/\/api\/(state|frame|asset|comment|identity)/.test(r.url) && r.auth) assert.ok(r.auth.startsWith("Bearer "), "bearer");
  }
  assert.deepEqual(blocked, [], "nothing outside the fixture origin was requested");
  const csp = errors.filter((e) => /Content Security Policy|Refused/.test(e));
  assert.deepEqual(csp, [], "no CSP violations");
  // (Playwright's service worker block touches navigator.serviceWorker in the sandboxed design frame)
  const other = errors.filter((e) => !/401|403|Failed to load resource/.test(e) && !/Failed to read the 'serviceWorker' property/.test(e));
  assert.deepEqual(other, [], "no page errors");
  console.log("review_web_e2e: ok (" + seen.length + " requests, dark and light)");
})().catch((e) => { console.error(e); process.exit(1); });
