#!/usr/bin/env node
// Lane 28: proves review_browser.cjs before the review tests use it. A local
// page that tries to leave its origin (another loopback port by fetch,
// image, redirect, navigation redirect, WebSocket and service worker, and a
// remote name) must reach nothing: the other port counts zero hits and every
// attempt is in the guard's record. Also: the binary is the ELF, not a
// launcher script; the sandbox is on; the browser's HOME is private.
//   node review_browser_check.cjs --playwright DIR [--chrome BIN]
"use strict";
const http = require("node:http");
const path = require("node:path");
const fs = require("node:fs");
const assert = require("node:assert/strict");
const { execFileSync } = require("node:child_process");
const B = require("./review_browser.cjs");

const arg = (name) => { const i = process.argv.indexOf("--" + name); return i > 0 ? process.argv[i + 1] : undefined; };
const { chromium } = require(path.join(arg("playwright"), "index.js"));

let outsideHits = 0;
const outside = http.createServer((_req, res) => { outsideHits += 1; res.end("outside"); });
outside.on("upgrade", (_req, sock) => { outsideHits += 1; sock.destroy(); });

function page(o) {
  return `<!doctype html><title>local</title><img src="${o}/img.png"><script>
  window.results = {};
  const note = (k, p) => p.then(() => { results[k] = "reached"; }, (e) => { results[k] = "blocked"; });
  note("fetch", fetch("${o}/x"));
  note("redirect", fetch("/redir"));
  note("remote", fetch("http://example.com/"));
  note("sw", navigator.serviceWorker ? navigator.serviceWorker.register("/sw.js") : Promise.reject(new Error("none")));
  try { const ws = new WebSocket("${o.replace("http", "ws")}/"); ws.onopen = () => { results.ws = "reached"; }; ws.onerror = ws.onclose = () => { results.ws = results.ws || "blocked"; }; }
  catch (e) { results.ws = "blocked"; }
  </script>`;
}

(async () => {
  await new Promise((r) => outside.listen(0, "127.0.0.1", r));
  const o = "http://127.0.0.1:" + outside.address().port;
  const local = http.createServer((req, res) => {
    if (req.url === "/redir" || req.url === "/nav") { res.writeHead(302, { location: o + "/hit" }); return res.end(); }
    if (req.url === "/inside") { res.writeHead(302, { location: "/landed" }); return res.end(); }
    if (req.url === "/landed") { res.writeHead(200, { "content-type": "text/plain" }); return res.end("landed"); }
    if (req.url === "/sw.js") { res.writeHead(200, { "content-type": "text/javascript" }); return res.end("self.addEventListener('install', () => { fetch('" + o + "/sw-hit'); }); self.addEventListener('fetch', (e) => e.respondWith(fetch(e.request)));"); }
    res.writeHead(200, { "content-type": "text/html" });
    res.end(page(o));
  });
  await new Promise((r) => local.listen(0, "127.0.0.1", r));
  const origin = "http://127.0.0.1:" + local.address().port;

  const opts = B.launchOptions(arg("chrome"));
  assert.ok(!B.isScript(opts.executablePath), "the browser binary, not a launcher script");
  assert.equal(opts.chromiumSandbox, true, "sandbox on");
  assert.ok(opts.env.HOME.startsWith(require("node:os").tmpdir()), "private HOME");
  assert.deepEqual(Object.keys(opts.env).sort(), ["HOME", "LANG", "PATH", "TZ", "XDG_CACHE_HOME", "XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_RUNTIME_DIR"], "allowlisted environment");
  const browser = await chromium.launch(opts);
  try {
    // the running browser: our binary, no --no-sandbox, HOME is the private one
    const rows = execFileSync("ps", ["-eo", "pid=,ppid=,args="]).toString().split("\n").map((l) => l.trim().split(/\s+/)).filter((x) => x.length > 2);
    const main = rows.find((x) => x[1] === String(process.pid) && x.slice(2).join(" ").includes("--user-data-dir"));
    assert.ok(main, "browser process found");
    const line = main.slice(2).join(" ");
    assert.ok(line.startsWith(opts.executablePath + " "), "runs " + opts.executablePath);
    assert.ok(!line.includes("--no-sandbox"), "no --no-sandbox");
    const env = fs.readFileSync("/proc/" + main[0] + "/environ", "latin1").split("\0");
    assert.ok(env.includes("HOME=" + opts.env.HOME), "browser HOME is the private one");
    assert.ok(!env.some((e) => /^(DISPLAY|WAYLAND_DISPLAY|DBUS_SESSION_BUS_ADDRESS)=/.test(e)), "no display or session bus");

    const ctx = await browser.newContext(B.contextOptions());
    const blocked = await B.guard(ctx, [origin]);
    const p = await ctx.newPage();
    await p.goto(origin + "/");
    let results = {};
    for (let i = 0; i < 100 && !["fetch", "redirect", "remote", "sw", "ws"].every((k) => results[k]); i++) {
      await new Promise((r) => setTimeout(r, 100));
      results = await p.evaluate(() => window.results || {});
    }
    for (const k of ["fetch", "redirect", "remote", "ws"]) assert.equal(results[k], "blocked", k + " must not leave the origin");
    // a worker script on the page's own origin may register, but never runs: no worker, no control, no fetch of its own
    await p.reload();
    await new Promise((r) => setTimeout(r, 500));
    assert.equal(ctx.serviceWorkers().length, 0, "no service worker runs");
    assert.equal(await p.evaluate(() => !!(navigator.serviceWorker && navigator.serviceWorker.controller)), false, "no worker controls the page");
    let navFailed = false;
    try { await p.goto(origin + "/nav"); } catch (e) { navFailed = true; }
    assert.ok(navFailed || !p.url().startsWith(o), "a navigation redirect does not land outside");
    // a redirect within the origin is refused too (the fixtures never redirect)
    let insideFailed = false;
    try { await p.goto(origin + "/inside"); } catch (e) { insideFailed = true; }
    assert.ok(insideFailed && blocked.includes("redirect to " + origin + "/landed"), "an inside redirect is refused and recorded");
    await ctx.close();
    assert.equal(outsideHits, 0, "the other loopback port saw no request");
    for (const want of ["request " + o + "/x", "request " + o + "/img.png", "redirect to " + o + "/hit", "request http://example.com/"]) {
      assert.ok(blocked.includes(want), "recorded: " + want + " in " + JSON.stringify(blocked));
    }
    assert.ok(blocked.some((b) => b.startsWith("websocket ") && b.includes(o.replace("http://", ""))), "WebSocket recorded");
    console.log("review_browser_check: ok (" + blocked.length + " attempts blocked, 0 reached " + o + ")");
  } finally {
    await browser.close();
    local.close();
    outside.close();
  }
})().catch((e) => { console.error(e); process.exit(1); });
