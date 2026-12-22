// How the review tests start Chromium (after lane 20's dom_bridge/launch.cjs):
// the browser binary itself, never a launcher script (a distribution's
// /usr/bin/chromium appends the person's own flags from ~/.config), an
// allowlisted environment with a private, disposable HOME (no display, session
// bus, config or proxy variables), Chromium's sandbox on, no name resolution
// beyond loopback, and (guard) only the run's own fixture origins.
"use strict";
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");

const BINARIES = ["/usr/lib/chromium/chromium", "/usr/lib/chromium-browser/chromium-browser", "/usr/lib64/chromium-browser/chromium-browser"];

function isScript(file) {
  try {
    const fd = fs.openSync(file, "r");
    const head = Buffer.alloc(2);
    fs.readSync(fd, head, 0, 2, 0);
    fs.closeSync(fd);
    return head.toString("latin1") === "#!";
  } catch (e) {
    return false;
  }
}

// A real ELF browser binary. A script given explicitly is replaced by the
// binary it wraps, never run.
function chromiumPath(explicit) {
  for (const p of [explicit, "/usr/bin/chromium", "/usr/bin/chromium-browser"]) {
    if (!p || !fs.existsSync(p)) continue;
    const real = fs.realpathSync(p);
    if (!isScript(real)) return real;
    const bin = BINARIES.find((b) => fs.existsSync(b) && !isScript(b));
    if (bin) return bin;
    throw new Error(p + " is a launcher script and no browser binary was found beside it");
  }
  throw new Error("no Chromium binary found");
}

let home = null;
// A private HOME for the browser and anything else a test starts, removed
// when the test exits.
function privateEnv(extra) {
  if (!home || !fs.existsSync(home)) {
    home = fs.mkdtempSync(path.join(os.tmpdir(), "p28-review-browser-"));
    process.once("exit", () => {
      try { fs.rmSync(home, { recursive: true, force: true }); } catch (e) { /* gone */ }
    });
  }
  return Object.assign({
    PATH: "/usr/bin:/bin", HOME: home, XDG_CONFIG_HOME: path.join(home, ".config"), XDG_CACHE_HOME: path.join(home, ".cache"),
    XDG_DATA_HOME: path.join(home, ".local/share"), XDG_RUNTIME_DIR: home, LANG: "C.UTF-8", TZ: "UTC",
  }, extra || {});
}

// Nothing but loopback resolves; no proxy; no extensions, sync or first-run work.
const ARGS = [
  "--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE localhost, EXCLUDE 127.0.0.1",
  "--no-proxy-server", "--disable-extensions", "--disable-sync", "--no-first-run", "--disable-background-networking",
  "--disable-component-update", "--disable-default-apps",
];

function launchOptions(explicit) {
  return { executablePath: chromiumPath(explicit), headless: true, chromiumSandbox: true, env: privateEnv(), args: ARGS };
}

// Context options for every page a test opens: no service workers (their
// fetches would pass the route below).
function contextOptions(extra) {
  return Object.assign({}, extra || {}, { serviceWorkers: "block" });
}

// Before any navigation: only the run's own fixture origins load. Every
// request, every redirect (see the route), every Location header and every
// WebSocket is checked
// against `origins`; anything else is aborted and recorded. DNS rules alone
// would still let another loopback port through. Returns the record: a test
// asserts it stays empty.
async function guard(ctx, origins) {
  const allowed = new Set(origins.map((o) => new URL(o).origin));
  const blocked = [];
  const inline = (u) => u.startsWith("data:") || u.startsWith("blob:") || u === "about:blank" || u === "about:srcdoc";
  const ok = (u) => {
    if (inline(u)) return true;
    try {
      const x = new URL(u);
      const asHttp = x.protocol === "ws:" ? "http:" : x.protocol === "wss:" ? "https:" : x.protocol;
      return allowed.has(asHttp + "//" + x.host);
    } catch (e) {
      return false;
    }
  };
  // Chromium follows a redirect without routing its next hop again (a 302
  // from an allowed origin reached another port in review_browser_check), so
  // an allowed request is fetched here without following redirects, and any
  // redirect is refused: the review fixtures never redirect, so one is
  // recorded (outside or not) and fails the test.
  await ctx.route("**/*", async (route) => {
    const u = route.request().url();
    if (!ok(u)) {
      blocked.push("request " + u);
      return route.abort("blockedbyclient");
    }
    let resp;
    try {
      resp = await route.fetch({ maxRedirects: 0 });
    } catch (e) {
      return route.abort("failed");
    }
    const loc = resp.headers()["location"];
    if (loc !== undefined || (resp.status() >= 300 && resp.status() < 400)) {
      let abs = String(loc);
      try { abs = new URL(loc, u).href; } catch (e) { /* kept as written */ }
      blocked.push("redirect to " + abs);
      return route.abort("blockedbyclient");
    }
    return route.fulfill({ response: resp });
  });
  if (typeof ctx.routeWebSocket === "function") {
    await ctx.routeWebSocket(/.*/, (ws) => {
      if (ok(ws.url())) return ws.connectToServer();
      blocked.push("websocket " + ws.url());
      return ws.close();
    });
  }
  ctx.on("request", (r) => {
    for (let x = r.redirectedFrom(); x; x = x.redirectedFrom()) if (!ok(x.url())) blocked.push("redirect from " + x.url());
  });
  ctx.on("response", (r) => {
    const loc = r.headers()["location"];
    if (!loc) return;
    let abs = loc;
    try { abs = new URL(loc, r.url()).href; } catch (e) { /* kept as written */ }
    if (!ok(abs)) blocked.push("redirect to " + abs);
  });
  ctx.on("serviceworker", (w) => blocked.push("service worker " + w.url()));
  ctx.on("page", (p) => p.on("websocket", (ws) => { if (!ok(ws.url())) blocked.push("websocket seen " + ws.url()); }));
  return blocked;
}

module.exports = { chromiumPath, privateEnv, launchOptions, contextOptions, guard, isScript, ARGS };
