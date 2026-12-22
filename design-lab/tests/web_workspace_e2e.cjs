// Browser half of web_workspace_e2e.py: headless Chromium, a fresh private
// context per person, no desktop. Pictures go straight into the page's file
// input (its click is stubbed), so no file chooser of any kind ever opens.
// "STEP name" lines ask the Python side to act outside the browser (an agent,
// the Lab window, the owner); it answers with one JSON line.
"use strict";
const fs = require("fs");
const path = require("path");
const readline = require("readline");
const { chromium } = require.main === module ? require(process.env.PWCORE) : {};

const A = require.main === module ? JSON.parse(process.argv[2]) : { browserHome: process.env.E2E_BROWSER_HOME };

// ── how Chromium is started (after lane 20's dom_bridge/launch.cjs) ──
// The browser binary itself: a distribution's /usr/bin/chromium is a shell
// wrapper that adds the person's own flags from ~/.config. A wrapper is
// never run, whatever path is given. Chromium's sandbox on, an allowlisted
// environment with a private HOME and XDG dirs (no display, session bus,
// proxies or config of the person's), and no name resolution but loopback.
const BINARIES = ["/usr/lib/chromium/chromium", "/usr/lib/chromium-browser/chromium-browser", "/usr/lib64/chromium-browser/chromium-browser"];
function isScript(file) {
  try {
    const fd = fs.openSync(file, "r");
    const head = Buffer.alloc(2);
    fs.readSync(fd, head, 0, 2, 0);
    fs.closeSync(fd);
    return head.toString("latin1") === "#!";
  } catch (e) { return true; }
}
function chromiumBinary(given) {
  const real = fs.realpathSync(given);
  if (!isScript(real)) return real;
  const bin = BINARIES.find((b) => fs.existsSync(b) && !isScript(b));
  if (!bin) throw new Error(given + " is a launcher script and no browser binary was found beside it");
  return bin;
}
function browserEnv() {
  const home = A.browserHome;
  if (!home || !path.isAbsolute(home)) throw new Error("no private browser home");
  for (const d of ["", ".config", ".cache", ".local/share"]) fs.mkdirSync(path.join(home, d), { recursive: true });
  // TMPDIR: the harness's short private folder (a socket path must be short)
  const tmp = process.env.TMPDIR && process.env.TMPDIR.startsWith("/tmp/ws29-") ? process.env.TMPDIR : path.join(home, "tmp");
  fs.mkdirSync(tmp, { recursive: true });
  return { PATH: "/usr/bin:/bin", HOME: home, XDG_CONFIG_HOME: path.join(home, ".config"), XDG_CACHE_HOME: path.join(home, ".cache"),
    XDG_DATA_HOME: path.join(home, ".local/share"), TMPDIR: tmp, LANG: "C.UTF-8", TZ: "UTC" };
}
const OFFLINE_ARGS = ["--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE localhost, EXCLUDE 127.0.0.1", "--no-proxy-server",
  "--disable-background-networking", "--disable-component-update", "--disable-sync", "--no-first-run"];
function launchOptions() {
  return { executablePath: chromiumBinary(process.env.CHROME), headless: true, chromiumSandbox: true, env: browserEnv(), args: OFFLINE_ARGS };
}
const checks = {};
const errors = [];
const lines = require.main === module ? readline.createInterface({ input: process.stdin }) : null;
const waiting = [];
if (lines) lines.on("line", (l) => { const w = waiting.shift(); if (w) w(JSON.parse(l)); });
function step(name) {
  return new Promise((ok) => { waiting.push(ok); process.stdout.write("STEP " + name + "\n"); });
}
function check(name, ok, detail) {
  checks[name] = [!!ok, ok ? "" : detail === undefined ? "" : detail];
  console.log((ok ? "ok   " : "FAIL ") + name + (ok ? "" : "  " + String(JSON.stringify(detail === undefined ? "" : detail)).slice(0, 400)));
}
const shot = (page, name) => page.screenshot({ path: path.join(A.shots, name + ".png") });
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

async function poll(fn, ms) {
  const end = Date.now() + (ms || 10000);
  let v;
  while (Date.now() < end) {
    v = await fn();
    if (v) return v;
    await sleep(200);
  }
  return v;
}

// Every context reaches the fixture's exact loopback origin and nothing else:
// other requests are aborted before they leave, service workers are blocked
// and WebSockets are refused, all set before a page opens.
const blocked = [];
async function guarded(browser, options) {
  const ctx = await browser.newContext(Object.assign({ serviceWorkers: "block", acceptDownloads: false }, options));
  const origin = new URL(A.origin).origin;
  await ctx.route("**/*", (r) => {
    let ok = false;
    try { ok = new URL(r.request().url()).origin === origin; } catch (e) { ok = false; }
    if (ok) return r.continue();
    blocked.push(r.request().url());
    return r.abort("blockedbyclient");
  });
  await ctx.routeWebSocket(/.*/, (ws) => { blocked.push(ws.url()); ws.close({ code: 1008, reason: "blocked" }); });
  return ctx;
}

async function context(browser, scheme) {
  const ctx = await guarded(browser, { viewport: { width: 1280, height: 800 }, colorScheme: scheme || "light" });
  await ctx.addInitScript(() => {
    const click = HTMLInputElement.prototype.click;
    HTMLInputElement.prototype.click = function () {
      if (this.type === "file") { this.dataset.e2ePicker = "1"; return; }
      return click.call(this);
    };
  });
  return ctx;
}

function watch(page, who) {
  page.on("pageerror", (e) => errors.push(who + ": " + e.message));
  page.on("console", (m) => {
    // refused requests (403 after a downgrade) are expected; script errors are not
    if (m.type() === "error" && !/Failed to load resource/.test(m.text())) errors.push(who + ": " + m.text());
  });
}

const edited = (page) => page.waitForResponse((r) => r.url().endsWith("/api/edit") && r.request().method() === "POST", { timeout: 15000 });
const layer = (page, name) => page.locator("#layers button.layer", { hasText: new RegExp("^" + name + "$") });
const fillType = (page) => page.locator('#fill-editor select[aria-label="Fill type"]');
const worldScale = (page) => page.evaluate(() => (/scale\(([^)]+)\)/.exec(document.querySelector("#world").getAttribute("transform")) || [])[1]);
// Stop editing, and wait until the server agrees, before the tab goes.
async function letGo(page) {
  await page.locator("#release").tap();
  const ok = await poll(async () => (await page.locator("#lease .lease-state").getAttribute("title").catch(() => "")) === "View only", 5000);
  if (!ok) console.log("release not confirmed: " + (await page.locator("#lease .lease-state").getAttribute("title").catch(() => "?")));
}
// a tap on the canvas at a document point of the first screen
async function tapItem(page, dx, dy) {
  const at = await page.evaluate(([x, y]) => {
    const g = document.querySelector("#world");
    const m = /translate\(([-\d.e]+)[ ,]+([-\d.e]+)\) scale\(([-\d.e]+)\)/.exec(g.getAttribute("transform"));
    const st = document.querySelector("#stage svg").getBoundingClientRect();
    return { x: st.left + Number(m[1]) + x * Number(m[3]), y: st.top + Number(m[2]) + y * Number(m[3]) };
  }, [dx, dy]);
  await page.touchscreen.tap(at.x, at.y);
}

async function main() {
  const opts = launchOptions();
  const browser = await chromium.launch(opts);
  check("Chromium is the binary, not a wrapper, sandboxed, offline, with a private home",
    !isScript(opts.executablePath) && opts.chromiumSandbox && opts.env.HOME === A.browserHome && !("DISPLAY" in opts.env) && !("DBUS_SESSION_BUS_ADDRESS" in opts.env),
    { bin: opts.executablePath, env: Object.keys(opts.env) });

    // inert refusal checks: nothing here can leave the browser
    {
      const rc = await guarded(browser, {});
      const rp = await rc.newPage();
      // from about:blank (no page CSP): only the context's guard can refuse
      const tries = await rp.evaluate(async () => {
        const go = (u) => fetch(u, { cache: "no-store", mode: "no-cors" }).then(() => "reached", () => "refused");
        const ws = () => new Promise((ok) => { try { const w = new WebSocket("ws://127.0.0.1:9/"); w.onopen = () => ok("open"); w.onerror = w.onclose = () => ok("refused"); } catch (e) { ok("refused"); } setTimeout(() => ok("refused"), 3000); });
        return { ip: await go("http://192.0.2.1/"), otherPort: await go("http://127.0.0.1:9/"), name: await go("http://example.invalid/"), ws: await ws() };
      });
      const seen = blocked.slice();
      await rp.goto(A.origin + "/w/");
      // Playwright's block stubs register() to resolve with nothing: what
      // counts is whether a registration exists afterwards, in the page and
      // in the context.
      tries.sw = await rp.evaluate(async () => {
        if (!navigator.serviceWorker) return "refused";
        const reg = await navigator.serviceWorker.register("/w/_/app.js").catch(() => null);
        await new Promise((r) => setTimeout(r, 300));
        const all = await navigator.serviceWorker.getRegistrations().catch(() => []);
        return reg || all.length || navigator.serviceWorker.controller ? "registered" : "refused";
      });
      if (tries.sw === "refused" && rp.context().serviceWorkers().length) tries.sw = "registered";
      check("only the fixture origin is reachable: other hosts, other loopback ports, sockets and service workers are refused",
        Object.values(tries).every((v) => v === "refused") && seen.some((u) => u.startsWith("http://192.0.2.1")) && seen.some((u) => u.startsWith("http://127.0.0.1:9")) && seen.some((u) => u.startsWith("ws://127.0.0.1:9")),
        { tries, seen });
      await rc.close();
      blocked.length = 0;
    }
  try {
    // ── the invited editor ──
    const ctx = await context(browser, "light");
    const page = await ctx.newPage();
    watch(page, "editor");
    await page.goto(A.origin + "/w/" + A.sid + "#k=" + A.invite);
    const editing = await poll(async () => (await page.locator("#lease .lease-state").textContent().catch(() => "")) === "Editing", 15000);
    check("invited editor opens the live design and edits it at once", editing, await page.locator("#lease").textContent().catch(() => ""));
    check("the invite token leaves the address bar", !(await page.evaluate(() => location.href)).includes(A.invite) && !(await page.evaluate(() => location.hash)), await page.evaluate(() => location.href));
    const stores = await page.evaluate(() => JSON.stringify({ l: { ...localStorage }, s: { ...sessionStorage } }));
    check("the invite token is kept in no storage", !stores.includes(A.invite), stores.slice(0, 300));

    // top bar: long names truncate, full name on hover
    const chip = page.locator("#here .chip").first();
    const chipTitle = await chip.getAttribute("title");
    check("presence chip carries the full email as its tooltip", chipTitle && chipTitle.includes(A.email), chipTitle);
    const trunc = await page.evaluate(() => {
      const t = document.querySelector("#here .chip .chip-text");
      const cs = t && getComputedStyle(t);
      return t && { ellipsis: cs.textOverflow, cut: t.scrollWidth > t.clientWidth };
    });
    check("the long email is cut with an ellipsis, not clipped at the edge", trunc && trunc.ellipsis === "ellipsis" && trunc.cut, trunc);
    const gap = await page.evaluate(() => {
      const st = document.querySelector("#lease .lease-state").getBoundingClientRect();
      const act = document.querySelector("#lease .btn");
      const chip = document.querySelector("#here .chip").getBoundingClientRect();
      const bar = document.querySelector("#here").parentElement.getBoundingClientRect();
      return { stateToAction: act ? act.getBoundingClientRect().left - st.right : null, chipRight: bar.right - chip.right };
    });
    check("lease state and its action are apart", gap.stateToAction !== null && gap.stateToAction >= 4, gap);
    await shot(page, "01-editor-light");

    // ── fill: solid to linear gradient ──
    await layer(page, "Card").click();
    check("Card's fill shows as solid", (await fillType(page).inputValue()) === "solid", await fillType(page).inputValue());
    let saved = edited(page);
    await fillType(page).selectOption("linear");
    await saved;
    let f = (await step("fill-of-Card")).fill;
    check("linear gradient saved to the document", f && f.type === "gradient" && f.gradientType === "linear", f);
    await page.locator('#fill-editor input[aria-label="Angle"]').fill("45");
    saved = edited(page);
    await page.locator('#fill-editor input[aria-label="Angle"]').press("Enter");
    await saved;
    f = (await step("fill-of-Card")).fill;
    check("gradient angle saved", f && f.rotation === 45, f);

    // two quick changes to one field before the first is acknowledged:
    // slow acknowledgements, then no connection at all
    const replies = [];
    const onEdit = async (r) => { if (r.url().endsWith("/api/edit")) replies.push(await r.json().catch(() => ({}))); };
    page.on("response", onEdit);
    const angle = () => page.locator('#fill-editor input[aria-label="Angle"]');
    const savedAll = () => poll(async () => (await page.locator("#save-status").getAttribute("title")) === "Saved", 20000);
    for (const [mode, a1, a2] of [["slow", 90, 135], ["offline", 180, 225]]) {
      if (mode === "slow") await page.route("**/api/edit", async (r) => { await sleep(1500); await r.continue(); });
      else await page.route("**/api/edit", (r) => r.abort());
      await angle().fill(String(a1));
      await angle().press("Enter");
      await sleep(100);
      await angle().fill(String(a2));
      await angle().press("Enter");
      if (mode === "offline") { await sleep(500); await page.unroute("**/api/edit"); }
      const done = await savedAll();
      if (mode === "slow") await page.unroute("**/api/edit");
      f = (await step("fill-of-Card")).fill;
      const own = replies.flatMap((r) => (Array.isArray(r.conflicts) ? r.conflicts : []));
      check("two quick angle changes (" + mode + ") both land, no conflict with your own", done && f && f.rotation === a2 && own.length === 0, { done, rotation: f && f.rotation, own });
    }
    page.off("response", onEdit);
    saved = edited(page);
    await page.locator("#fill-editor button", { hasText: "Add stop" }).click();
    await saved;
    f = (await step("fill-of-Card")).fill;
    check("a third stop saved", f && Array.isArray(f.colors) && f.colors.length === 3, f);
    await shot(page, "02-gradient-light");

    // ── an agent changes the fill while this browser hasn't seen it ──
    await page.route("**/api/sync", (r) => r.abort());
    const agent = await step("agent-red");
    check("agent's fill written outside the lease", agent.ok && agent.fill === "#DC2626", agent);
    saved = edited(page);
    await fillType(page).selectOption("radial");
    const reply = await (await saved).json();
    await page.unroute("**/api/sync");
    check("the stale fill comes back as a per-field conflict", (reply.conflicts || []).some((c) => c.field === "fill" && c.now && c.now.fill === "#DC2626"), reply.conflicts);
    f = (await step("fill-of-Card")).fill;
    check("the agent's newer fill is not overwritten", f === "#DC2626", f);
    const inline = await poll(() => page.locator("#props .inline-conflict").count(), 5000);
    check("the conflict shows beside the fill, the properties stay open", inline === 1 && (await fillType(page).count()) === 1, inline);
    check("the status holds the conflict until it is decided", await page.locator("#conflicts-chip").isVisible());
    check("no passing note covers it", (await page.locator(".toast.danger").count()) === 0, await page.locator(".toasts").innerText());
    await shot(page, "03-conflict-light");
    await page.locator("#props .inline-conflict button", { hasText: "Decide" }).click();
    check("conflict shown with theirs and mine", (await page.locator("#props .conflict .side").count()) === 2);
    saved = edited(page);
    await page.locator("#props .conflict button", { hasText: "Use mine" }).click();
    await saved;
    f = (await step("fill-of-Card")).fill;
    check("Use mine applies on purpose, against what the agent wrote", f && f.type === "gradient" && f.gradientType === "radial", f);
    check("once decided, the conflict leaves the status", (await page.locator("#conflicts-chip").count()) === 0);

    // ── a picture, uploaded and used as the fill ──
    await page.locator("#props h2").first().waitFor();
    await layer(page, "Card").click();
    await fillType(page).selectOption("image");
    const picker = page.locator('input[type=file][data-e2e-picker="1"]');
    await picker.waitFor({ state: "attached", timeout: 5000 });
    saved = edited(page);
    await picker.setInputFiles(A.picture);
    await saved;
    f = (await step("fill-of-Card")).fill;
    check("uploaded picture becomes the fill", f && f.type === "image" && /^media:/.test(f.url || ""), f);
    const thumb = await poll(() => page.evaluate(() => { const i = document.querySelector("#fill-editor .picture img"); return i && i.complete && i.naturalWidth; }), 8000);
    check("the picture loads back through the workspace", thumb === 160, thumb);
    const drawn = await poll(() => page.locator("#stage svg image").count(), 8000);
    check("the canvas draws the picture fill", drawn > 0, drawn);
    await shot(page, "04-picture-light");

    // ── a width change; the service lays the row out again ──
    await layer(page, "A").click();
    const w = page.locator('#props input[aria-label="width"]');
    await w.fill("120");
    saved = edited(page);
    await w.press("Enter");
    const er = await (await saved).json();
    check("the edit reply carries the laid-out screen", (er.scene || []).length > 0, Object.keys(er));
    const boxes = await step("row-boxes");
    check("B moves after A in the document's layout", boxes.b.x - boxes.a.x === 130, boxes);
    await layer(page, "B").click();
    const bx = Number(await page.locator('#props input[aria-label="x"]').inputValue());
    await layer(page, "A").click();
    const ax = Number(await page.locator('#props input[aria-label="x"]').inputValue());
    check("the browser shows B moved, without a reload", bx - ax === 130, { ax, bx });

    // ── a zoom the person chose is kept when the window changes size ──
    const fitted = await worldScale(page);
    await page.locator('button[aria-label="Zoom in"]').click();
    const zoomed = await worldScale(page);
    check("the zoom buttons on the canvas work", Number(zoomed) > Number(fitted), { fitted, zoomed });
    await page.setViewportSize({ width: 1000, height: 760 });
    await sleep(300);
    check("manual zoom is not reset by a resize", (await worldScale(page)) === zoomed, { zoomed, now: await worldScale(page) });
    await page.locator('button[aria-label="Zoom to fit"]').click();
    await page.setViewportSize({ width: 1280, height: 800 });
    await page.emulateMedia({ colorScheme: "dark" });
    await sleep(300);
    await shot(page, "05-editor-dark");
    await page.emulateMedia({ colorScheme: "light" });

    // ── phones and tablets, touch, light and dark ──
    await page.locator("#release").click();
    await poll(async () => (await page.locator("#lease .lease-state").textContent()) === "View only", 5000);
    let color = 0;
    for (const cfg of [
      { w: 390, h: 844, scheme: "dark", mobile: true, name: "06-phone-390-dark", flow: true },
      { w: 390, h: 844, scheme: "light", mobile: true, name: "07-phone-390-light" },
      { w: 760, h: 1024, scheme: "light", mobile: false, name: "08-tablet-760-light", flow: true },
      { w: 760, h: 1024, scheme: "dark", mobile: false, name: "09-tablet-760-dark" },
    ]) {
      const tctx = await guarded(browser, { viewport: { width: cfg.w, height: cfg.h }, colorScheme: cfg.scheme, hasTouch: true, isMobile: cfg.mobile });
      await tctx.addInitScript(() => { HTMLInputElement.prototype.click = function () {}; });
      const tp = await tctx.newPage();
      watch(tp, cfg.name);
      await tp.goto(A.origin + "/w/" + A.sid + "#k=" + A.invite2);
      const ed = await poll(async () => /^Editing$/.test(await tp.locator("#lease .lease-state").getAttribute("title").catch(() => "")), 15000);
      check(cfg.name + ": a second invitee edits on a touch screen", ed, await tp.locator("#lease").evaluate((n) => n.innerHTML).catch((e) => String(e)));
      const fit = await tp.evaluate(() => {
        const st = document.querySelector("#stage").getBoundingClientRect();
        const w = document.querySelector("#world").getBoundingClientRect();
        return { inside: w.left >= st.left - 1 && w.right <= st.right + 1 && w.top >= st.top - 1 && w.bottom <= st.bottom + 1,
          fills: w.width >= st.width * 0.6 || w.height >= st.height * 0.6 };
      });
      check(cfg.name + ": the design is fitted to the screen at first", fit.inside && fit.fills, fit);
      if (!cfg.flow) { await shot(tp, cfg.name); await letGo(tp); await tctx.close(); continue; }

      // a conflict on a phone: beside the field, nothing over the controls
      await tp.route("**/api/sync", (r) => r.abort());
      const hex = ["#7C3AED", "#0EA5E9"][color++];
      await step("agent-fill-" + hex.slice(1));
      await tapItem(tp, 124, 84);
      await poll(async () => (await tp.locator("#props h2").first().textContent()) === "Card", 5000);
      const sent = edited(tp);
      await tp.locator('#fill-editor select[aria-label="Fill type"]').selectOption("linear");
      await sent;
      await tp.unroute("**/api/sync");
      const note = tp.locator("#props .inline-conflict");
      await note.waitFor({ timeout: 5000 });
      check(cfg.name + ": the conflict shows beside the fill and in the status", (await note.isVisible()) && (await tp.locator("#conflicts-chip").isVisible()));
      const x = tp.locator('#props input[aria-label="x"]');
      await x.scrollIntoViewIfNeeded();
      await x.tap();
      const clear = await x.evaluate((n) => {
        const r = n.getBoundingClientRect();
        const top = document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2);
        const toastOver = [...document.querySelectorAll(".toast")].some((t) => { const q = t.getBoundingClientRect(); return q.bottom > r.top && q.top < r.bottom && q.right > r.left && q.left < r.right; });
        return { focused: document.activeElement === n, onTop: top === n, toastOver, inView: r.top >= 0 && r.bottom <= innerHeight };
      });
      check(cfg.name + ": the focused X field is in view and nothing covers it", clear.focused && clear.onTop && !clear.toastOver && clear.inView, clear);
      await shot(tp, cfg.name + "-conflict");
      await note.locator("button", { hasText: "Decide" }).tap();
      await tp.locator("#props .conflict button", { hasText: "Keep theirs" }).tap();
      const gone = await poll(async () => (await tp.locator("#conflicts-chip").count()) === 0 && (await tp.locator(".inline-conflict").count()) === 0, 4000);
      check(cfg.name + ": deciding clears the conflict everywhere", gone);
      const kept = (await step("fill-of-Card")).fill;
      check(cfg.name + ": Keep theirs leaves the agent's fill", kept === hex, kept);
      await shot(tp, cfg.name);
      await letGo(tp);
      await tctx.close();
    }

    // ── Shared with me ──
    await page.goto(A.origin + "/w/");
    const card = await poll(() => page.locator('#shared-list a.card[data-sid="' + A.sid + '"]').count(), 10000);
    check("Shared with me lists the design live", card === 1, card);
    await shot(page, "10-shared-with-me-light");
    await page.goto(A.origin + "/w/" + A.sid);
    const back = await poll(async () => /editing|Editing/.test(await page.locator("#lease .lease-state").textContent().catch(() => "")), 15000);
    check("the design reopens from the list in this tab", back);

    // ── the Lab window takes over ──
    const took = await step("window-takeover");
    check("the Lab window took editing", took.held === true, took);
    const lost = await poll(async () => /Design Lab is editing/.test(await page.locator("#lease .lease-state").textContent().catch(() => "")), 10000);
    check("the browser shows the Lab editing and stops writing", lost, await page.locator("#lease").textContent().catch(() => ""));
    const state = page.locator("#lease .lease-state");
    check("the lease state has its full words as a tooltip", (await state.getAttribute("title")) === (await state.textContent()));
    await shot(page, "11-taken-over-light");

    // ── the owner cuts the invite to comments: nothing of the draft stays ──
    const down = await step("downgrade");
    check("invite cut to comments", down.rights && down.rights.comment && !down.rights.live && !down.rights.edit, down);
    const closed = await poll(async () => (await page.locator("main.empty h1").textContent().catch(() => "")) === "Review only", 8000);
    check("the open editor closes to Review only", closed, await page.locator("body").innerText().catch(() => ""));
    const leftover = await page.evaluate((d) => {
      const html = document.documentElement.outerHTML;
      const inputs = [...document.querySelectorAll("input,textarea")].map((e) => e.value).join(" ");
      const st = JSON.stringify({ ...localStorage }) + JSON.stringify({ ...sessionStorage });
      return { html: html.includes(d), inputs: inputs.includes(d), storage: st.includes(d), svg: !!document.querySelector("#stage, #layers, #props") };
    }, A.draft);
    check("no draft text, canvas, layers or panels left in the page or storage", !leftover.html && !leftover.inputs && !leftover.storage && !leftover.svg, leftover);
    await shot(page, "12-downgraded-light");
    await ctx.close();

    // ── a review-only link never sees the workspace ──
    const rctx = await context(browser, "dark");
    const rp = await rctx.newPage();
    watch(rp, "reviewer");
    await rp.goto(A.origin + "/w/" + A.sid + "#k=" + A.anyone);
    const ro = await poll(async () => (await rp.locator("main.empty h1").textContent().catch(() => "")) === "Review only", 10000);
    check("an anyone link opens Review only", ro, await rp.locator("body").innerText().catch(() => ""));
    const leak = await rp.evaluate((d) => document.documentElement.outerHTML.includes(d), A.draft);
    check("the review-only page holds no draft", !leak);
    await shot(rp, "13-review-only-dark");
    await rctx.close();
  } catch (e) {
    check("browser script ran to the end", false, String(e && e.stack || e));
  } finally {
    await browser.close();
  }
  checks["no request outside the fixture origin"] = [blocked.length === 0, blocked.slice(0, 10)];
  process.stdout.write("RESULT " + JSON.stringify({ checks, errors }) + "\n");
  lines.close();
}

if (require.main === module) main();
else module.exports = { chromiumBinary, isScript, browserEnv, launchOptions, OFFLINE_ARGS };
