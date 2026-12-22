--!nonstrict
-- The browser side of review links (engine/review_share.luau): one static
-- page, script and stylesheet with no data in them. The page swaps the
-- link's fragment key for a session token (sessionStorage["zr:"..sid],
-- scoped to this exact origin and port), then reads everything through the
-- bearer-authenticated API. Screens render in a sandboxed srcdoc iframe with
-- their pictures inlined as data: URIs, so no URL carries a credential.

local M = {}

function M.page(): string
	return [==[<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<meta name="referrer" content="no-referrer">
<title>Design review</title>
<link rel="stylesheet" href="/r/_/review.css">
</head>
<body>
<div id="app" class="app" aria-live="polite"><div class="center muted">Loading review</div></div>
<script src="/r/_/review.js"></script>
</body>
</html>
]==]
end

M.css = [==[
:root{--bg:#0f0f10;--panel:#18181a;--card:#1f1f22;--line:#2a2a2e;--fg:#ececee;--muted:#b4b4bc;--faint:#94949d;
--accent:#7c6cff;--on-accent:#fff;--danger:#ff6b6b;--ok:#3ecf8e;--warn:#f5b84b;--field:#26262a;--hover:#2c2c31;
color-scheme:dark}
@media (prefers-color-scheme:light){:root{--bg:#f6f6f7;--panel:#fff;--card:#fafafa;--line:#e4e4e7;--fg:#18181b;
--muted:#4e4e56;--faint:#66666f;--field:#ececef;--hover:#e4e4e7;--accent:#5b4ae8;color-scheme:light}}
*{box-sizing:border-box}
html,body{margin:0;height:100%;background:var(--bg);color:var(--fg);
font:13px/1.45 Inter,ui-sans-serif,system-ui,-apple-system,"Segoe UI",sans-serif}
button,input,textarea,select{font:inherit;color:inherit}
.app{height:100%;display:flex;flex-direction:column}
.center{margin:auto;max-width:380px;padding:32px;text-align:center}
.muted{color:var(--muted)}
.seen{font-size:11px;color:var(--faint);margin:0}
.faint{color:var(--faint)}
h1{font-size:15px;font-weight:600;margin:0}
h2{font-size:13px;font-weight:600;margin:0 0 8px}
.bar{display:flex;align-items:center;gap:8px;padding:6px 12px;min-height:56px;border-bottom:1px solid var(--line);
background:var(--panel);flex-shrink:0;min-width:0}
.bar h1{white-space:nowrap;overflow:hidden;text-overflow:ellipsis;min-width:0}
.title{display:flex;flex-direction:column;min-width:0;gap:2px}
.sub{display:flex;align-items:center;gap:6px;font-size:12px;color:var(--muted);min-width:0;flex-wrap:wrap}
.chip.right{background:color-mix(in srgb,var(--accent) 16%,transparent);color:var(--fg)}
.tabs{display:none}
.grow{flex:1}
.chip{display:inline-flex;align-items:center;gap:6px;height:24px;padding:0 8px;border-radius:999px;background:var(--field);
color:var(--muted);font-size:12px;white-space:nowrap}
.chip.warn{background:color-mix(in srgb,var(--warn) 18%,transparent);color:var(--warn)}
.chip.ok{background:color-mix(in srgb,var(--ok) 16%,transparent);color:var(--ok)}
.dot{width:6px;height:6px;border-radius:50%;background:currentColor}
.btn{height:28px;padding:0 10px;border-radius:8px;border:0;background:var(--field);cursor:pointer;display:inline-flex;
align-items:center;gap:6px;font-weight:500;font-size:12px;white-space:nowrap}
.btn:hover{background:var(--hover)}
.btn:focus-visible,.screen:focus-visible,.pin:focus-visible,select:focus-visible,input:focus-visible,textarea:focus-visible{
outline:2px solid var(--accent);outline-offset:1px}
.btn.primary{background:var(--accent);color:var(--on-accent)}
.btn.primary:hover{opacity:.9}
.btn.ghost{background:transparent}
.btn.ghost:hover{background:var(--hover)}
.btn[aria-pressed="true"]{background:var(--accent);color:var(--on-accent)}
.btn:disabled{opacity:.45;cursor:default}
select{height:28px;border-radius:8px;border:0;background:var(--field);padding:0 8px;font-size:12px}
.body{flex:1;display:flex;min-height:0}
.nav{width:200px;border-right:1px solid var(--line);background:var(--panel);overflow:auto;padding:8px;flex-shrink:0}
.screen{display:block;width:100%;text-align:left;border:0;background:transparent;padding:6px 8px;border-radius:6px;
cursor:pointer;white-space:nowrap;overflow:hidden;text-overflow:ellipsis;font-size:12px}
.screen:hover{background:var(--hover)}
.screen[aria-current="true"]{background:var(--field);font-weight:600}
.stage{flex:1;overflow:auto;position:relative;padding:24px;min-width:0}
.canvas{position:relative;margin:0 auto;transform-origin:0 0;box-shadow:0 1px 0 var(--line),0 8px 30px rgba(0,0,0,.25);
border-radius:4px;background:#fff}
.canvas iframe{border:0;display:block;position:absolute;inset:0;width:100%;height:100%;pointer-events:none}
.overlay{position:absolute;inset:0}
.overlay.placing{cursor:crosshair}
.pin{position:absolute;transform:translate(-50%,-100%);min-width:24px;height:24px;padding:0 6px;border-radius:12px 12px 12px 2px;
border:2px solid #fff;background:var(--accent);color:#fff;font-size:11px;font-weight:600;cursor:pointer;
box-shadow:0 2px 8px rgba(0,0,0,.35)}
.pin.resolved{background:#8a8a92}
.pin.active{outline:2px solid var(--accent);outline-offset:2px}
.pin.draft{background:var(--warn);color:#111}
.side{width:320px;border-left:1px solid var(--line);background:var(--panel);display:flex;flex-direction:column;flex-shrink:0}
.side-head{display:flex;align-items:center;gap:8px;padding:10px 12px;border-bottom:1px solid var(--line)}
.threads{flex:1;overflow:auto;padding:8px}
.thread{background:var(--card);border:1px solid var(--line);border-radius:10px;padding:10px;margin-bottom:8px}
.thread.active{border-color:var(--accent)}
.meta{display:flex;align-items:center;gap:6px;font-size:12px;color:var(--muted);min-width:0}
.meta b{color:var(--fg);font-weight:600;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
.num{display:inline-flex;align-items:center;justify-content:center;min-width:20px;height:20px;border-radius:10px;
background:var(--accent);color:#fff;font-size:11px;font-weight:600;padding:0 5px}
.text{margin:6px 0 0;white-space:pre-wrap;word-wrap:break-word}
.reply{margin:8px 0 0 12px;padding-left:10px;border-left:2px solid var(--line)}
.compose{display:flex;flex-direction:column;gap:6px;margin-top:8px}
textarea,input[type=text],input[type=email]{width:100%;border:0;border-radius:8px;background:var(--field);padding:7px 9px;resize:vertical}
textarea{min-height:56px}
.row{display:flex;gap:6px;align-items:center}
.empty{padding:24px 12px;text-align:center;color:var(--muted)}
.banner{display:flex;gap:8px;align-items:center;padding:8px 12px;background:color-mix(in srgb,var(--warn) 14%,var(--panel));
border-bottom:1px solid var(--line);font-size:12px}
.form{display:flex;flex-direction:column;gap:8px;text-align:left;margin-top:16px}
.err{color:var(--danger);font-size:12px;min-height:1em}
dialog{border:1px solid var(--line);border-radius:12px;background:var(--panel);color:var(--fg);padding:16px;width:min(360px,92vw)}
dialog::backdrop{background:rgba(0,0,0,.45)}
.toast{position:fixed;bottom:16px;left:50%;transform:translateX(-50%);background:var(--card);border:1px solid var(--line);
padding:8px 12px;border-radius:8px;box-shadow:0 8px 30px rgba(0,0,0,.3)}
.sr{position:absolute;width:1px;height:1px;overflow:hidden;clip:rect(0 0 0 0)}
@media (max-width:1000px){.nav{width:168px}.side{width:288px}}
@media (max-width:760px){
.bar{flex-wrap:wrap;row-gap:8px;padding:8px 12px}
.bar .title{flex:1 1 100%}
.bar .grow{display:none}
.btn,select{height:36px;padding:0 12px;font-size:13px}
.tabs{display:flex;gap:4px;padding:6px 8px;border-bottom:1px solid var(--line);background:var(--panel);flex-shrink:0}
.tab{flex:1;height:36px;border:0;border-radius:8px;background:transparent;color:var(--muted);font-weight:600;font-size:13px;
cursor:pointer;display:inline-flex;align-items:center;justify-content:center;gap:6px}
.tab[aria-selected="true"]{background:var(--field);color:var(--fg)}
.tab:focus-visible{outline:2px solid var(--accent);outline-offset:1px}
.body>.nav,.body>.stage,.body>.side{display:none}
.body.pane-screens>.nav{display:block;width:100%;border-right:0;padding:8px 12px}
.body.pane-design>.stage{display:block;padding:12px}
.body.pane-comments>.side{display:flex;width:100%;border-left:0}
.screen{padding:12px;font-size:14px}
.meta,.sub{font-size:12.5px}
}
]==]

M.js = [==[
(function () {
  "use strict";
  var m = location.pathname.match(/^\/r\/([0-9a-f]{1,32})(?:\/v\/(\d+))?\/?$/);
  var app = document.getElementById("app");
  if (!m) { app.textContent = "Not found"; return; }
  var sid = m[1];
  var pinned = m[2] ? Number(m[2]) : null;
  var KEY = "zr:" + sid;
  var base = "/r/" + sid + "/api/";
  var ss = {
    get: function () { try { return sessionStorage.getItem(KEY); } catch (e) { return null; } },
    set: function (v) { try { sessionStorage.setItem(KEY, v); } catch (e) {} },
    del: function () { try { sessionStorage.removeItem(KEY); } catch (e) {} }
  };
  var NARROW = window.matchMedia("(max-width: 760px)");
  var S = { pane: "design", state: null, screen: null, placing: false, draft: null, active: null, filter: "open", drafts: {}, draftRev: {}, assets: {}, frameKey: null, scale: 1, ended: null };

  function h(tag, attrs) {
    var el = document.createElement(tag);
    if (attrs) for (var k in attrs) {
      var v = attrs[k];
      if (v == null || v === false) continue;
      if (k === "on") { for (var ev in v) el.addEventListener(ev, v[ev]); }
      else if (k === "text") el.textContent = v;
      else if (k === "style") el.setAttribute("style", v);
      else if (k in el && k !== "list") el[k] = v;
      else el.setAttribute(k, v === true ? "" : v);
    }
    for (var i = 2; i < arguments.length; i++) add(el, arguments[i]);
    return el;
  }
  function add(el, c) {
    if (c == null || c === false) return;
    if (Array.isArray(c)) { c.forEach(function (x) { add(el, x); }); return; }
    el.appendChild(typeof c === "string" ? document.createTextNode(c) : c);
  }
  function clear(el) { while (el.firstChild) el.removeChild(el.firstChild); }
  function when(t) {
    if (!t) return "";
    var d = new Date(t * 1000);
    return d.toLocaleString(undefined, { month: "short", day: "numeric", hour: "2-digit", minute: "2-digit" });
  }
  function toast(text) {
    var t = h("div", { className: "toast", role: "status", text: text });
    document.body.appendChild(t);
    setTimeout(function () { t.remove(); }, 3200);
  }

  // zeron.json writes an empty list as {}: every list field is an array here.
  var LISTS = { threads: 1, screens: 1, revisions: 1, replies: 1, assets: 1 };
  function lists(v) {
    if (Array.isArray(v)) return v.map(lists);
    if (v && typeof v === "object") for (var k in v) v[k] = LISTS[k] && !Array.isArray(v[k]) ? [] : lists(v[k]);
    return v;
  }

  function call(name, opts) {
    opts = opts || {};
    var headers = {};
    var tok = ss.get();
    if (tok) headers["Authorization"] = "Bearer " + tok;
    var init = { method: "GET", headers: headers, credentials: "omit", cache: "no-store", referrerPolicy: "no-referrer" };
    if (opts.body !== undefined) { init.method = "POST"; headers["Content-Type"] = "application/json"; init.body = JSON.stringify(opts.body); }
    var url = base + name + (opts.query ? "?" + new URLSearchParams(opts.query).toString() : "");
    return fetch(url, init).then(function (res) {
      if (opts.raw && res.ok) return res;
      return res.json().catch(function () { return {}; }).then(function (data) {
        if (!res.ok) {
          var err = new Error(data.message || ("Request failed (" + res.status + ")"));
          err.status = res.status; err.code = data.error; err.data = data;
          throw err;
        }
        return lists(data);
      });
    });
  }

  // A link's key arrives in the fragment, never in a request line.
  function boot() {
    var k = (location.hash.match(/(?:^#|&)k=([0-9a-f]{32})/) || [])[1];
    if (location.hash) history.replaceState(null, "", location.pathname);
    if (!k) return load();
    return call("exchange", { body: { k: k } }).then(function (r) {
      ss.set(r.session);
      return load();
    }, function (e) {
      if (ss.get()) return load();
      ended(e.code === "restricted" ? "This design is restricted to invited people" : "This link is not valid or was turned off", e.code === "restricted");
    });
  }

  function load() {
    var q = pinned ? { rev: String(pinned) } : undefined;
    return call("state", { query: q }).then(function (st) {
      S.ended = null;
      S.state = st;
      if (st.pending) return pendingView();
      if (st.empty) return message("Nothing is published yet", "The owner has not published a revision.");
      if (!S.screen || !st.screens.some(function (s) { return s.id === S.screen; })) S.screen = st.screens[0] && st.screens[0].id;
      // a thread the owner made private (or removed) leaves the page with its draft
      var live = {};
      st.threads.forEach(function (t) { live[t.id] = true; });
      if (S.active && !live[S.active]) S.active = null;
      Object.keys(S.drafts).forEach(function (k) { if (!live[k]) delete S.drafts[k]; });
      Object.keys(S.draftRev).forEach(function (k) { if (!live[k]) delete S.draftRev[k]; });
      // the server can't read which threads are private: no commenting here either
      if (st.commentsOff) { st.granted = { comment: st.rights.comment }; st.rights.comment = false; S.placing = false; S.draft = null; }
      render();
    }, failed);
  }

  function failed(e) {
    if (e.status === 401) {
      ss.del();
      return ended(e.data && e.data.restricted ? "Request access to this design" : "Open the review link again", e.data && e.data.restricted);
    }
    if (e.status === 410) {
      if (pinned) { pinned = null; history.replaceState(null, "", "/r/" + sid); return load(); }
      return message("This revision was withdrawn", "Ask the owner for the current link.");
    }
    if (e.status === 403 && e.code === "pending") return pendingView();
    if (e.status === 403) { ss.del(); return ended(e.message, false); }
    toast(e.message);
  }

  function message(title, body) {
    clear(app);
    app.appendChild(h("div", { className: "center" }, h("h1", { text: title }), h("p", { className: "muted", text: body })));
  }

  function ended(title, canRequest) {
    S.ended = title;
    clear(app);
    var box = h("div", { className: "center" }, h("h1", { text: title }));
    if (canRequest) {
      var err = h("div", { className: "err", role: "alert" });
      var name = h("input", { type: "text", placeholder: "Your name", autocomplete: "name", maxLength: 80, required: true, "aria-label": "Your name" });
      var email = h("input", { type: "email", placeholder: "Email", autocomplete: "email", maxLength: 254, required: true, "aria-label": "Email" });
      var form = h("form", { className: "form", on: { submit: function (ev) {
        ev.preventDefault();
        err.textContent = "";
        call("request", { body: { name: name.value, email: email.value } }).then(function (r) {
          ss.set(r.session); pendingView();
        }, function (e) { err.textContent = e.message; });
      } } }, name, email, err, h("button", { className: "btn primary", type: "submit", text: "Request access" }));
      box.appendChild(h("p", { className: "muted", text: "The owner approves each request. Your email is not verified." }));
      box.appendChild(form);
    }
    app.appendChild(box);
  }

  function pendingView() {
    clear(app);
    var st = S.state || {};
    app.appendChild(h("div", { className: "center" },
      h("h1", { text: "Waiting for approval" }),
      h("p", { className: "muted", text: (st.identity && st.identity.label) || "" })));
  }

  // ── main view ─────────────────────────────────────────────────────────
  function render() {
    var st = S.state;
    clear(app);
    var revSel = h("select", { "aria-label": "Revision", on: { change: function () {
      var n = Number(revSel.value);
      pinned = n === st.latest ? null : n;
      history.replaceState(null, "", pinned ? "/r/" + sid + "/v/" + n : "/r/" + sid);
      S.frameKey = null; load();
    } } }, st.revisions.map(function (r) {
      return h("option", { value: String(r.n), selected: r.n === st.rev, text: "Revision " + r.n + (r.n === st.latest ? " (latest)" : "") });
    }));
    var who = st.identity || {};
    var can = st.granted ? st.granted.comment : st.rights.comment, dl = st.rights.download;
    var rightsText = can && dl ? "You can comment and download" : can ? "You can comment" : dl ? "View and download only" : "View only";
    var bar = h("header", { className: "bar" },
      h("div", { className: "title" },
        h("h1", { text: st.title || "Design" }),
        h("div", { className: "sub" },
          h("span", { className: "chip", title: "This page is a published snapshot, not the live design" }, h("span", { className: "dot" }), "Read-only snapshot"),
          h("span", { className: "chip right", id: "rights", text: rightsText }),
          h("span", { text: "Published " + when(st.at) }))),
      h("div", { className: "grow" }),
      revSel,
      st.rights.comment ? h("button", { className: "btn", "aria-pressed": S.placing ? "true" : "false", title: "Comment (C)",
        text: "Comment", on: { click: togglePlacing } }) : null,
      h("button", { className: "btn ghost", text: who.author || who.label || "Guest", title: "How others see you on comments", on: { click: identityDialog } }),
      st.rights.download ? h("button", { className: "btn", text: "Download", on: { click: download } }) : null
    );
    app.appendChild(bar);
    if (st.stale) {
      app.appendChild(h("div", { className: "banner", role: "status" },
        h("span", { text: "You are viewing revision " + st.rev + ". Revision " + st.latest + " is newer." }),
        h("button", { className: "btn", text: "View latest", on: { click: function () {
          pinned = null; history.replaceState(null, "", "/r/" + sid); S.frameKey = null; load();
        } } })));
    }
    var nav = h("nav", { className: "nav", id: "pane-screens", "aria-label": "Screens" }, st.screens.map(function (s) {
      return h("button", { className: "screen", "aria-current": s.id === S.screen ? "true" : "false", text: s.name, on: { click: function () {
        S.screen = s.id; S.draft = null; S.pane = "design"; render();
      } } });
    }));
    var stage = h("main", { className: "stage", id: "stage" });
    var side = h("aside", { className: "side", id: "pane-comments", "aria-label": "Comments" });
    var narrow = NARROW.matches;
    if (narrow) app.appendChild(tabs(st));
    app.appendChild(h("div", { className: "body pane-" + S.pane }, nav, stage, side));
    if (!narrow || S.pane === "design") drawStage(stage);
    drawSide(side);
  }

  // Narrow screens show one pane at a time: screens, the design, comments.
  function tabs(st) {
    var open = (st.threads || []).filter(function (t) { return !t.resolved; }).length;
    var panes = [["screens", "Screens"], ["design", "Design"], ["comments", "Comments"]];
    var bar = h("div", { className: "tabs", role: "tablist", "aria-label": "View" }, panes.map(function (p, i) {
      var sel = S.pane === p[0];
      return h("button", { className: "tab", role: "tab", id: "tab-" + p[0], "aria-selected": sel ? "true" : "false", tabIndex: sel ? 0 : -1,
        on: { click: function () { S.pane = p[0]; render(); var t = document.getElementById("tab-" + p[0]); if (t) t.focus(); },
          keydown: function (e) {
            if (e.key !== "ArrowRight" && e.key !== "ArrowLeft") return;
            e.preventDefault();
            var next = panes[(i + (e.key === "ArrowRight" ? 1 : panes.length - 1)) % panes.length][0];
            S.pane = next; render();
            var t = document.getElementById("tab-" + next); if (t) t.focus();
          } } },
        p[1], p[0] === "comments" && open ? h("span", { className: "num", text: String(open) }) : null);
    }));
    return bar;
  }

  function screenOf(id) {
    var st = S.state;
    for (var i = 0; i < st.screens.length; i++) if (st.screens[i].id === id) return st.screens[i];
    return null;
  }

  function drawStage(stage) {
    var s = screenOf(S.screen);
    if (!s) { stage.appendChild(h("div", { className: "empty", text: "No screens" })); return; }
    var pad = NARROW.matches ? 24 : 48;
    var avail = Math.max(160, stage.clientWidth - pad);
    var scale = Math.min(1, avail / s.w);
    S.scale = scale;
    var wrap = h("div", { style: "width:" + Math.round(s.w * scale) + "px;height:" + Math.round(s.h * scale) + "px;margin:0 auto;position:relative" });
    var canvas = h("div", { className: "canvas", style: "width:" + s.w + "px;height:" + s.h + "px;transform:scale(" + scale + ")" });
    var frame = h("iframe", { title: s.name, sandbox: "", referrerPolicy: "no-referrer", loading: "eager" });
    var overlay = h("div", { className: "overlay" + (S.placing ? " placing" : ""), on: { click: function (ev) {
      if (!S.placing || ev.target !== overlay) return;
      var r = overlay.getBoundingClientRect();
      // bound to the revision and screen shown now, whatever polling shows by the time it is posted
      S.draft = { x: (ev.clientX - r.left) / r.width, y: (ev.clientY - r.top) / r.height, rev: S.state.rev, screen: S.screen };
      S.placing = false;
      if (NARROW.matches) S.pane = "comments";
      render();
      var ta = document.getElementById("draft-text");
      if (ta) ta.focus();
    } } });
    canvas.appendChild(frame);
    canvas.appendChild(overlay);
    wrap.appendChild(canvas);
    stage.appendChild(wrap);
    threadsOn(s.id).forEach(function (t) {
      overlay.appendChild(h("button", { className: "pin" + (t.resolved ? " resolved" : "") + (S.active === t.id ? " active" : ""),
        style: "left:" + (t.x * 100) + "%;top:" + (t.y * 100) + "%", text: String(t.n), "aria-label": "Comment " + t.n + " by " + t.author,
        on: { click: function (ev) { ev.stopPropagation(); S.active = t.id; if (NARROW.matches) S.pane = "comments"; render(); } } }));
    });
    if (S.draft) overlay.appendChild(h("span", { className: "pin draft", style: "left:" + (S.draft.x * 100) + "%;top:" + (S.draft.y * 100) + "%", text: "+" }));
    loadFrame(frame, s);
  }

  function inline(html, hashes) {
    var need = hashes.filter(function (x) { return html.indexOf("zr-asset:" + x) >= 0 && !S.assets[x]; });
    return Promise.all(need.map(function (x) {
      return call("asset", { query: { h: x }, raw: true }).then(function (res) { return res.blob(); }).then(function (b) {
        return new Promise(function (ok) {
          var fr = new FileReader();
          fr.onload = function () { S.assets[x] = fr.result; ok(); };
          fr.onerror = function () { ok(); };
          fr.readAsDataURL(b);
        });
      });
    })).then(function () {
      hashes.forEach(function (x) { if (S.assets[x]) html = html.split("zr-asset:" + x).join(S.assets[x]); });
      return html;
    });
  }

  var CSP = '<meta http-equiv="Content-Security-Policy" content="default-src \'none\'; img-src data:; style-src \'unsafe-inline\'; font-src \'none\'">';
  function loadFrame(frame, s) {
    var key = S.state.rev + "/" + s.id;
    if (S.frameKey === key && S.frameHtml) { frame.srcdoc = S.frameHtml; return; }
    call("frame", { query: { rev: String(S.state.rev), screen: s.id } }).then(function (r) {
      return inline(r.html, r.assets || []);
    }).then(function (html) {
      html = /<head[^>]*>/i.test(html) ? html.replace(/<head[^>]*>/i, function (x) { return x + CSP; }) : CSP + html;
      S.frameKey = key; S.frameHtml = html;
      frame.srcdoc = html;
    }, failed);
  }

  function threadsOn(screen) {
    return (S.state.threads || []).filter(function (t) { return t.screen === screen; });
  }

  function drawSide(side) {
    var st = S.state;
    var all = st.threads || [];
    var open = all.filter(function (t) { return !t.resolved; }).length;
    var head = h("div", { className: "side-head" },
      h("h2", { style: "margin:0", text: "Comments" }),
      h("span", { className: "chip", text: open + " open" }),
      h("div", { className: "grow" }),
      h("select", { "aria-label": "Show", on: { change: function (e) { S.filter = e.target.value; render(); } } },
        h("option", { value: "open", selected: S.filter === "open", text: "Open" }),
        h("option", { value: "all", selected: S.filter === "all", text: "All" }),
        h("option", { value: "screen", selected: S.filter === "screen", text: "This screen" })));
    var list = h("div", { className: "threads" });
    if (S.draft) list.appendChild(draftBox());
    var shown = all.filter(function (t) {
      if (S.filter === "open") return !t.resolved;
      if (S.filter === "screen") return t.screen === S.screen;
      return true;
    });
    if (!shown.length && !S.draft) {
      list.appendChild(h("div", { className: "empty", text: st.rights.comment ? (NARROW.matches ? "No comments yet. Tap Comment, then the design." : "No comments yet. Press C to place one.") : "No comments" }));
    }
    shown.forEach(function (t) { list.appendChild(threadBox(t)); });
    side.appendChild(head);
    side.appendChild(list);
    if (!st.rights.comment) {
      side.appendChild(h("div", { className: "side-head muted", style: "border-top:1px solid var(--line);border-bottom:0" },
        st.commentsOff ? "Comments are unavailable right now" : "This link can read comments but not add them"));
    }
  }

  // Who sees what this guest writes: the server keeps it to the link or request.
  function seenBy() {
    var a = S.state.audience;
    var text = a === "request" ? "Only you and the owner can see this" :
      a === "invite" ? "Only the owner and people using this invite can see this" :
      "Only the owner and people using this link can see this";
    return h("p", { className: "seen", text: text });
  }

  function draftBox() {
    var ta = h("textarea", { id: "draft-text", placeholder: "Add a comment", maxLength: 4000, "aria-label": "New comment", value: (S.draft && S.draft.text) || "",
      on: { input: function () { if (S.draft) S.draft.text = ta.value; } } });
    var err = h("div", { className: "err", role: "alert" });
    return h("div", { className: "thread active" },
      h("div", { className: "meta" }, h("span", { className: "num", text: "+" }), h("b", { text: (S.state.identity || {}).author || (S.state.identity || {}).label || "Guest" })),
      h("div", { className: "compose" }, ta, seenBy(), err, h("div", { className: "row" },
        h("button", { className: "btn primary", text: "Post", on: { click: function () {
          var text = ta.value;
          var d = S.draft;
          if (!d) return;
          ensureIdentity(function () {
            call("comment", { body: { rev: d.rev, screen: d.screen, x: d.x, y: d.y, text: text } }).then(function (r) {
              S.draft = null; S.active = r.thread; load();
            }, function (e) {
              if (e.code === "identity") return identityDialog();
              err.textContent = e.message;
            });
          });
        } } }),
        h("button", { className: "btn ghost", text: "Cancel", on: { click: function () { S.draft = null; render(); } } }))));
  }

  function threadBox(t) {
    var can = S.state.rights.comment;
    var box = h("article", { className: "thread" + (S.active === t.id ? " active" : ""), on: { click: function () {
      if (t.screen !== S.screen || NARROW.matches) { S.screen = t.screen; S.active = t.id; if (NARROW.matches) S.pane = "design"; render(); }
    } } },
      h("div", { className: "meta" }, h("span", { className: "num", text: String(t.n) }), h("b", { text: t.author || "Guest" }),
        h("span", { text: when(t.at) }), t.rev && t.rev !== S.state.rev ? h("span", { className: "chip", text: "Rev " + t.rev }) : null,
        t.resolved ? h("span", { className: "chip ok", text: "Resolved" }) : null),
      h("p", { className: "text", text: t.text }),
      (t.replies || []).map(function (r) {
        return h("div", { className: "reply" }, h("div", { className: "meta" }, h("b", { text: r.author || "Guest" }), h("span", { text: when(r.at) })),
          h("p", { className: "text", text: r.text }));
      }));
    if (can) {
      var ta = h("textarea", { placeholder: "Reply", maxLength: 4000, "aria-label": "Reply to comment " + t.n, value: S.drafts[t.id] || "",
        on: { input: function () { S.drafts[t.id] = ta.value; if (S.draftRev[t.id] == null) S.draftRev[t.id] = S.state.rev; } } });
      var err = h("div", { className: "err", role: "alert" });
      box.appendChild(h("div", { className: "compose" }, ta, seenBy(), err, h("div", { className: "row" },
        h("button", { className: "btn", text: "Reply", on: { click: function (ev) {
          ev.stopPropagation();
          // the revision the reply was written on, kept across polling and the name dialog
          var rev = S.draftRev[t.id] != null ? S.draftRev[t.id] : S.state.rev, text = ta.value;
          ensureIdentity(function () {
            call("comment", { body: { thread: t.id, rev: rev, text: text } }).then(function () { S.drafts[t.id] = ""; delete S.draftRev[t.id]; load(); },
              function (e) { if (stale(e)) { delete S.draftRev[t.id]; return; } err.textContent = e.message; });
          });
        } } }),
        // only this link's own threads: a thread from the Lab is resolved by the owner
        !t.own ? null : h("button", { className: "btn ghost", text: t.resolved ? "Reopen" : "Resolve", on: { click: function (ev) {
          ev.stopPropagation();
          var rev = S.state.rev, action = t.resolved ? "reopen" : "resolve";
          ensureIdentity(function () {
            call("comment", { body: { thread: t.id, rev: rev, action: action } }).then(load, function (e) { if (!stale(e)) err.textContent = e.message; });
          });
        } } }))));
    }
    return box;
  }

  // A write the server refused because the page is behind (thread gone, revision
  // withdrawn, page from before revision binding): say so and reload the list.
  function stale(e) {
    if (e.status === 404 || e.status === 410 || (e.status === 409 && e.code === "reload")) { toast(e.message); load(); return true; }
    return false;
  }

  function ensureIdentity(then) {
    var id = S.state.identity || {};
    if (id.name || id.kind === "invited") return then();
    identityDialog(then);
  }

  function identityDialog(then) {
    var id = S.state.identity || {};
    var name = h("input", { type: "text", placeholder: "Your name", value: id.name || "", maxLength: 80, required: true, "aria-label": "Your name" });
    var email = h("input", { type: "email", placeholder: "Email (optional)", value: id.email || "", maxLength: 254, "aria-label": "Email", disabled: id.kind === "invited" });
    var err = h("div", { className: "err", role: "alert" });
    var dlg = h("dialog", { "aria-label": "Your name" });
    var form = h("form", { className: "form", style: "margin:0", on: { submit: function (ev) {
      ev.preventDefault();
      call("identity", { body: { name: name.value, email: id.kind === "invited" ? "" : email.value } }).then(function (r) {
        S.state.identity = r.identity; dlg.close(); dlg.remove();
        if (typeof then === "function") then(); else render();
      }, function (e) { err.textContent = e.message; });
    } } },
      h("h2", { text: "Your name on comments" }),
      h("p", { className: "muted", style: "margin:0", text: id.kind === "invited" ? "Invited as " + id.email : "Shown to the owner as unverified." }),
      name, id.kind === "invited" ? null : email, err,
      h("div", { className: "row" }, h("button", { className: "btn primary", type: "submit", text: "Save" }),
        h("button", { className: "btn ghost", type: "button", text: "Cancel", on: { click: function () { dlg.close(); dlg.remove(); } } })));
    dlg.appendChild(form);
    document.body.appendChild(dlg);
    dlg.showModal();
    name.focus();
  }

  function togglePlacing() {
    if (S.state.stale) { toast("Comments go on the latest revision"); return; }
    S.placing = !S.placing; S.draft = null;
    if (S.placing) S.pane = "design";
    render();
  }

  function download() {
    call("download", { query: { rev: String(S.state.rev) }, raw: true }).then(function (res) {
      var cd = res.headers.get("content-disposition") || "";
      var name = (cd.match(/filename="([^"]+)"/) || [])[1] || "design.zdesign";
      return res.blob().then(function (b) {
        var a = h("a", { href: URL.createObjectURL(b), download: name });
        document.body.appendChild(a); a.click(); a.remove();
        setTimeout(function () { URL.revokeObjectURL(a.href); }, 5000);
      });
    }, failed);
  }

  document.addEventListener("keydown", function (e) {
    var t = e.target;
    if (t && (t.tagName === "TEXTAREA" || t.tagName === "INPUT" || t.tagName === "SELECT")) return;
    if (!S.state || S.state.pending || S.state.empty || S.ended) return;
    if ((e.key === "c" || e.key === "C") && !e.ctrlKey && !e.metaKey && S.state.rights.comment) { e.preventDefault(); togglePlacing(); }
    if (e.key === "Escape" && (S.placing || S.draft)) { S.placing = false; S.draft = null; render(); }
  });

  // Rights, revocation and new comments arrive on the next poll.
  function busy() {
    var a = document.activeElement;
    return a && (a.tagName === "TEXTAREA" || a.tagName === "INPUT" || a.tagName === "SELECT") || document.querySelector("dialog[open]");
  }
  setInterval(function () {
    if (document.hidden || S.ended || !ss.get() || busy()) return;
    load();
  }, 5000);
  NARROW.addEventListener("change", function () { if (S.state && !S.state.pending && !S.state.empty && !S.ended) render(); });
  window.addEventListener("resize", function () { if (S.state && !S.state.pending && !S.state.empty && !S.ended) render(); });

  boot();
})();
]==]

return M
