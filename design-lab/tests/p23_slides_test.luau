--!nonstrict
-- Lane 23 (slides 152-154, HTML 148-149, motion 167), headless:
--   luau design-lab/tests/p23_slides_test.luau -a "$(cat <plugin>/tab/pdf.luau)"
-- Without the -a argument the PDF page-order checks are skipped (said so).
-- design-lab/tests/p23_apply_test.py runs it with the assembled pdf.luau.
local PDF_SRC = ...
local Deck = require("../overlay/engine/deck")
local Web = require("../overlay/engine/web_deliver")
local Motion = require("../overlay/engine/web_motion")
local SlidesPdf = require("../overlay/tab/slides_pdf")
local Ext = require("../overlay/engine/ext/p23_slides")

local failures, passed, skipped = 0, 0, 0
local function test(name: string, f: () -> ())
	local ok, err = pcall(f)
	if ok then
		passed += 1
	else
		failures += 1
		print("FAIL " .. name .. ": " .. tostring(err))
	end
end
local function eq(a, b, what)
	if a ~= b then
		error(`{what or "value"}: expected {tostring(b)}, got {tostring(a)}`, 2)
	end
end
local function ok(v, what)
	if not v then
		error(what or "expected true", 2)
	end
end
local function has(s: string, needle: string, what: string?)
	if not string.find(s, needle, 1, true) then
		error(`{what or "text"}: missing {needle}`, 2)
	end
end
local function ids(list)
	local out = {}
	for _, x in list do
		table.insert(out, if type(x) == "table" then x.id else x)
	end
	return table.concat(out, ",")
end

local function frame(id, name, w, h, extra)
	local n = { id = id, type = "frame", name = name, width = w, height = h, children = {} }
	for k, v in extra or {} do
		n[k] = v
	end
	return n
end

local function doc_basic()
	return {
		children = {
			frame("a", "Intro", 1920, 1080),
			frame("b", "Agenda", 1920, 1080),
			{ id = "loose", type = "rectangle", width = 10, height = 10 },
			frame("comp", "Button", 100, 40, { reusable = true }),
			frame("lib~x", "Library", 10, 10, { linked = { lid = "x", rev = 1 }, enabled = false }),
			frame("hidden", "Hidden", 100, 100, { enabled = false }),
			frame("c", "Intro", 1280, 720),
		},
	}
end

-- ── deck ────────────────────────────────────────────────────────────────

test("slide frames: visible top-level frames, no components or library roots", function()
	eq(ids(Deck.frames(doc_basic())), "a,b,c")
end)

test("deck order is document order until set", function()
	eq(ids(Deck.deck(doc_basic(), "document")), "a,b,c")
end)

test("stored order wins, new frames follow, stale ids ignored", function()
	local d = doc_basic()
	d.slides = { order = { "c", "gone", "a" } }
	eq(ids(Deck.ordered(d)), "c,a,b")
	table.insert(d.children, frame("n", "New", 10, 10))
	eq(ids(Deck.deck(d, "document")), "c,a,b,n")
end)

test("reordering slides leaves layer order alone", function()
	local d = doc_basic()
	local before = ids(d.children)
	local v = assert(Deck.apply(d, { move = { "c" }, before = "a" }))
	d.slides = v
	eq(ids(d.children), before, "children")
	eq(ids(Deck.deck(d, "document")), "c,a,b")
end)

test("move to the end and multi-move keep relative order", function()
	local d = doc_basic()
	d.slides = assert(Deck.apply(d, { move = { "a" } }))
	eq(ids(Deck.ordered(d)), "b,c,a")
	d.slides = assert(Deck.apply(d, { move = { "a", "c" }, before = "b" }))
	eq(ids(Deck.ordered(d)), "c,a,b", "move keeps deck order of moved ids")
end)

test("an order equal to document order stores nothing", function()
	local d = doc_basic()
	eq(Deck.apply(d, { order = { "a", "b", "c" } }), "__null")
	eq(Deck.apply(d, { reset = true }), "__null")
end)

test("skip: hidden from presenting, kept in the panel", function()
	local d = doc_basic()
	d.slides = assert(Deck.apply(d, { skip = { "b" } }))
	eq(ids(Deck.deck(d, "document")), "a,c")
	eq(ids(Deck.deck(d, "document", { all = true })), "a,b,c")
	d.slides = assert(Deck.apply(d, { skip = { "b" }, value = false }))
	eq(d.slides, "__null", "unskipping the only skip clears the setting")
end)

test("bad ops are refused with a reason", function()
	local d = doc_basic()
	local v, err = Deck.apply(d, { order = { "a", "a" } })
	ok(v == nil and string.find(err, "twice", 1, true), "duplicate")
	v, err = Deck.apply(d, { order = { "comp" } })
	ok(v == nil and string.find(err, "not a slide", 1, true), "component is no slide")
	v, err = Deck.apply(d, { move = { "lib~x" } })
	ok(v == nil and err ~= nil, "library root")
	v, err = Deck.apply(d, { move = { "a" }, before = "loose" })
	ok(v == nil and err ~= nil, "before a non-slide")
	v, err = Deck.apply(d, "x")
	ok(v == nil and err ~= nil, "not a table")
end)

test("run() stores on the draft and fails through it", function()
	local d = doc_basic()
	local draft = { d = { doc = d }, fail = function(_, msg)
		error({ draft_error = msg }, 0)
	end }
	Deck.run(draft, { move = { "c" }, before = "a" })
	eq(table.concat(d.slides.order, ","), "c,a,b")
	ok(draft.slides_changed, "flag")
	local okr, e = pcall(Deck.run, draft, { order = { "zzz" } })
	ok(not okr and type(e) == "table" and e.draft_error, "fails")
	eq(table.concat(d.slides.order, ","), "c,a,b", "unchanged after a failure")
	Deck.run(draft, { reset = true })
	eq(d.slides, nil, "reset clears")
end)

test("pages: page scope, document scope in page order, orphans on the first page", function()
	local d = {
		pages = { { id = "p1", name = "Main" }, { id = "p2", name = "Appendix" } },
		children = {
			frame("x", "X", 10, 10, { page = "p2" }),
			frame("y", "Y", 10, 10, { page = "p1" }),
			frame("z", "Z", 10, 10, { page = "nope" }),
			frame("w", "W", 10, 10, { page = "p2" }),
		},
		slides = { order = { "w", "x", "z", "y" } },
	}
	eq(ids(Deck.deck(d, { page = "p1" })), "z,y")
	eq(ids(Deck.deck(d, { page = "p2" })), "w,x")
	eq(ids(Deck.deck(d, {})), "z,y", "no page: the first")
	local all = Deck.deck(d, "document")
	eq(ids(all), "z,y,w,x")
	eq(all[3].page_name, "Appendix")
	eq(all[4].index, 4)
	local s = Deck.summary(d, "document")
	eq(s.count, 4)
	eq(#s.pages, 2)
end)

test("adjacent wraps, unknown id gives the first (the format's getAdjacentSlide)", function()
	local deck = Deck.deck(doc_basic(), "document")
	eq(Deck.adjacent(deck, "c", 1).id, "a")
	eq(Deck.adjacent(deck, "a", -1).id, "c")
	eq(Deck.adjacent(deck, "b", 1).id, "c")
	eq(Deck.adjacent(deck, "zzz", 1).id, "a")
	eq(Deck.adjacent({}, "a", 1), nil)
end)

test("presenter steps through linearly: keys, wrap, Home/End, zoom, exit", function()
	local at, n = 1, 3
	local seen = {}
	for _, key in { "ArrowRight", " ", "Enter", "ArrowLeft", "PageUp", "Home", "End", "n", "p", "Backspace" } do
		local what, i = Deck.present_key(key, at, n)
		eq(what, "go", key)
		at = i
		table.insert(seen, tostring(at))
	end
	eq(table.concat(seen, ","), "2,3,1,3,2,1,3,1,3,2", "wraps both ways (the format's getAdjacentSlide)")
	eq((Deck.present_key("f", 2, 3)), "zoom")
	eq((Deck.present_key("0", 2, 3)), "zoom")
	eq((Deck.present_key("Escape", 2, 3)), "close")
	local what, i = Deck.present_key("Tab", 2, 3)
	eq(what, nil, "other keys pass through")
	eq(i, nil)
	what, i = Deck.present_key("ArrowRight", 1, 0)
	eq(what, "go", "an empty deck takes the key")
	eq(i, nil, "and goes nowhere")
	-- the deck the presenter steps through skips skipped slides, in deck order
	local doc = doc_basic()
	local deck = Deck.deck(doc, "document")
	ok(#deck >= 2)
	eq(Deck.adjacent(deck, deck[#deck].id, 1).id, deck[1].id, "last wraps to first")
	-- skipped slides take no number: the presenter's "i / n" and the PDF labels agree
	doc.slides = assert(Deck.apply(doc, { skip = { "b" }, value = true }))
	local rows = Deck.deck(doc, "document", { all = true })
	local nums = {}
	for _, r in rows do
		table.insert(nums, `{r.id}={r.number or "-"}`)
	end
	eq(table.concat(nums, ","), "a=1,b=-,c=2")
	local shown = Deck.deck(doc, "document")
	eq(table.concat(SlidesPdf.labels(shown), ","), "1,2")
	eq(Deck.summary(doc, "document").slides[3].number, 2)
end)

test("selected slides export in deck order whatever the selection order", function()
	local d = doc_basic()
	d.slides = assert(Deck.apply(d, { order = { "c", "b", "a" } }))
	local deck = Deck.deck(d, "document")
	eq(ids(Deck.pick(deck, { "a", "c" })), "c,a")
	eq(ids(Deck.pick(deck, { "loose", "b" })), "b")
	eq(#Deck.pick(deck, {}), 3, "no ids: the whole deck")
end)

-- ── PDF page order ──────────────────────────────────────────────────────

-- Pages of a PDF as written: each /Page's MediaBox, in /Kids order.
local function pdf_pages(text: string): { string }
	local objects = {}
	for id, body in string.gmatch(text, "(%d+) 0 obj\n(.-)\nendobj") do
		objects[tonumber(id)] = body
	end
	local kids = string.match(objects[2] or "", "/Kids %[(.-)%]") or ""
	local out = {}
	for id in string.gmatch(kids, "(%d+) 0 R") do
		local box = string.match(objects[tonumber(id)] or "", "/MediaBox %[0 0 ([%d%.]+ [%d%.]+)%]")
		table.insert(out, box or "?")
	end
	return out
end

if type(PDF_SRC) == "string" and #PDF_SRC > 0 then
	local Pdf = assert(loadstring(PDF_SRC, "=tab/pdf.luau"))()
	test("PDF: a selected subset in non-tree order with repeated names, pages in deck order", function()
		local d = {
			children = {
				frame("s1", "Title", 1920, 1080),
				frame("s2", "Title", 1280, 720),
				frame("s3", "Chart", 800, 600),
				frame("s4", "Title", 1024, 768),
			},
		}
		d.slides = assert(Deck.apply(d, { order = { "s4", "s2", "s3", "s1" } }))
		local deck = Deck.deck(d, "document")
		-- the selection as the board gives it: tree order, one not a slide
		local picked = Deck.pick(deck, { "s1", "s2", "s4", "nope" })
		eq(ids(picked), "s4,s2,s1")
		eq(table.concat(SlidesPdf.labels(picked), ","), "1,2,4", "labels keep deck numbers")
		local parts, drawn = {}, {}
		local pages = {}
		for _, s in picked do
			table.insert(pages, { id = s.id, name = s.name, w = s.w, h = s.h })
		end
		local n = SlidesPdf.write_pdf(pages, {
			Pdf = Pdf,
			write = function(data, first)
				if first then
					table.clear(parts)
				end
				table.insert(parts, if type(data) == "string" then data else "<jpeg>")
				return nil
			end,
			render = function(id)
				table.insert(drawn, id)
				return "AAAA", 2, 2
			end,
		})
		eq(n, 3)
		eq(table.concat(drawn, ","), "s4,s2,s1", "drawn in deck order")
		local text = table.concat(parts)
		ok(string.sub(text, 1, 8) == "%PDF-1.4", "header")
		eq(table.concat(pdf_pages(text), " | "), "1024 768 | 1280 720 | 1920 1080", "pages in deck order at their own sizes")
		has(text, "/Count 3")
	end)
	test("PDF: appended pages (zgx writes the JPEG) keep the order too", function()
		local parts, order = {}, {}
		local pages = { { id = "b", w = 300, h = 200 }, { id = "a", w = 100, h = 50 } }
		SlidesPdf.write_pdf(pages, {
			Pdf = Pdf,
			write = function(data, first)
				table.insert(parts, if type(data) == "string" then data else "<b64>")
			end,
			appended = function(id)
				return { px_w = 2, px_h = 2, append = function()
					table.insert(order, id)
					table.insert(parts, "JPEGBYTES")
					return { bytes = 9, width = 2, height = 2 }
				end }
			end,
		})
		eq(table.concat(order, ","), "b,a")
		eq(table.concat(pdf_pages(table.concat(parts)), " | "), "300 200 | 100 50")
	end)
	test("PDF: a slide that can't be drawn stops with its name", function()
		local okw, e = pcall(SlidesPdf.write_pdf, { { id = "q", name = "Quarter", w = 1, h = 1 } }, {
			Pdf = Pdf,
			write = function() end,
			render = function()
				return nil, 0, 0
			end,
		})
		ok(not okw and string.find(tostring(e), "Quarter", 1, true), "named")
	end)
else
	skipped += 3
	print("SKIP PDF page-order checks: pass the assembled tab/pdf.luau source with -a")
end

-- ── delivery ────────────────────────────────────────────────────────────

test("urls, rewrite and kinds", function()
	local html = 'a{background: url("images/a.png") center / cover no-repeat, url("data:image/png;base64,QQ==")} b{background:url("images/a.png")} c{background:url("https://x/y.png")} d{background:url("say \\"hi\\".png")}'
	local u = Web.urls(html)
	eq(table.concat(u, "|"), 'images/a.png|data:image/png;base64,QQ==|https://x/y.png|say "hi".png')
	eq(Web.kind(u[1]), "local")
	eq(Web.kind(u[2]), "inline")
	eq(Web.kind(u[3]), "remote")
	local out = Web.rewrite(html, { ["images/a.png"] = "assets/k.png", ['say "hi".png'] = "assets/q.png" })
	eq(select(2, string.gsub(out, 'url%("assets/k%.png"%)', "")), 2, "both uses rewritten")
	has(out, 'url("https://x/y.png")', "remote kept")
	has(out, 'url("assets/q.png")', "escaped one rewritten")
end)

test("asset paths, CSP, file URLs, folder names", function()
	eq(Web.asset_path("p1-ab/cd", "image/jpeg"), "assets/p1-ab_cd.jpg")
	eq(Web.asset_path("k", nil), "assets/k.bin")
	local csp = [[<meta http-equiv="Content-Security-Policy" content="default-src 'none'; img-src data: blob:; style-src 'unsafe-inline'">]]
	has(Web.allow_files(csp), "img-src 'self' file: data: blob:;")
	eq(Web.file_url("/home/me/My Deck/assets/a.png"), "file:///home/me/My%20Deck/assets/a.png")
	eq(Web.file_url("C:\\x\\a b.png"), "file:///C:/x/a%20b.png")
	eq((Web.clean_folder("  Deck: v2/ ")), "Deck_ v2")
	local f, why = Web.clean_folder("../up")
	ok(f == nil and why, "no ..")
	f, why = Web.clean_folder("  ")
	ok(f == nil and why, "empty")
	eq((Web.clean_folder("/home/me/proj/site")), "/home/me/proj/site", "absolute kept for project folders")
	for _, bad in { "/etc/x", "~/.ssh", "C:/Windows", "\\\\host\\share", "a/../../b" } do
		local g, w = Web.clean_folder(bad, true)
		eq(g, nil, "agent folder refused: " .. bad)
		assert(type(w) == "string")
	end
	eq((Web.clean_folder("site/v2", true)), "site/v2", "relative agent folder kept")
end)

test("utility CSS: escaped selectors, sorted, one rule per class", function()
	eq(Web.class_selector("w-[120px]"), ".w-\\[120px\\]")
	eq(Web.class_selector("bg-[color:#ff0000]"), ".bg-\\[color\\:\\#ff0000\\]")
	eq(Web.class_selector("2xl"), ".\\32 xl")
	local css = Web.utility_css({ ["w-[120px]"] = { "width", "120px" }, flex = { "display", "flex" } })
	has(css, ".flex { display: flex; }")
	has(css, ".w-\\[120px\\] { width: 120px; }")
	ok(string.find(css, ".flex", 1, true) < string.find(css, ".w-", 1, true), "sorted")
	eq(Web.utility_css({}), "")
end)

test("state classes: hover in a hover media query, press after, group and path forms", function()
	eq(Web.unarbitrary("0_0_0_1px_rgb(0,0,0)"), "0 0 0 1px rgb(0,0,0)")
	eq(Web.unarbitrary("a\\_b"), "a_b")
	local css = Web.variant_css({
		["group"] = true,
		["hover:[background:#ef4444]"] = true,
		["group-hover:[&_path]:[fill:#ffffff]"] = true,
		["active:[opacity:0.5]"] = true,
		["group-active:[transform:scale(0.95)]"] = true,
		["[transition:background_150ms_ease]"] = true,
		["origin-center"] = true,
		["n-pic"] = true,
		["sm:[color:red]"] = true,
	})
	has(css, "@media (hover: hover) {")
	has(css, ".hover\\:\\[background\\:\\#ef4444\\]:hover { background: #ef4444; }")
	has(css, ".group:hover .group-hover\\:\\[\\&_path\\]\\:\\[fill\\:\\#ffffff\\] path { fill: #ffffff; }")
	has(css, ":active { opacity: 0.5; }")
	has(css, ".group:active .group-active")
	has(css, "{ transition: background 150ms ease; }")
	has(css, ".origin-center { transform-origin: center; }")
	ok(not string.find(css, "n-pic", 1, true), "plain class names get nothing")
	ok(not string.find(css, "sm\\:", 1, true), "unknown variants get nothing")
	local h = string.find(css, ":hover", 1, true)
	local a = string.find(css, ":active", 1, true)
	ok(h and a and h < a, "press rules follow hover rules")
	eq(Web.variant_css({ group = true }), "")
end)

test("options: defaults and coercion", function()
	local o = Web.options({})
	eq(o.css, "tailwind")
	eq(o.assets, "embed")
	eq(o.target, "file")
	o = Web.options({ target = "file", assets = "relative" })
	eq(o.assets, "embed")
	ok(o.coerced, "said")
	o = Web.options({ target = "zip", assets = "absolute" })
	eq(o.assets, "relative")
	o = Web.options({ target = "folder", assets = "absolute", stagger = 99999, trigger = "view" })
	eq(o.assets, "absolute")
	eq(o.stagger, 2000)
	eq(o.trigger, "view")
end)

test("font families used, sorted, nested", function()
	local d = { children = { { id = "t", fontFamily = "Inter", children = { { id = "u", fontFamily = "Arial" } } }, { id = "v", fontFamily = "Inter" } } }
	eq(table.concat(Web.families(d), ","), "Arial,Inter")
end)

-- ── motion ──────────────────────────────────────────────────────────────

local TL = {
	v = 1,
	duration = 1000,
	loop = false,
	tracks = {
		title = {
			x = { { t = 200, v = -40, ease = "out" }, { t = 600, v = 0 } },
			opacity = { { t = 0, v = 0, ease = { 0.2, 0, 0, 1 } }, { t = 1000, v = 1 } },
		},
		card = { scale = { { t = 0, v = 0.9, ease = "back" }, { t = 500, v = 1 } } },
		offpage = { y = { { t = 0, v = 10 } } },
		empty = {},
	},
}

test("motion: keyframes hold before and after keys, eases per segment", function()
	local m = Motion.css(TL, { "card", "title", "other" }, {}, { title = 0.5 })
	eq(table.concat(m.used, ","), "card,title", "page order")
	eq(table.concat(m.skipped, ","), "offpage")
	has(m.css, "@keyframes zm-title-x {")
	has(m.css, "0% { --zm-x: -40px; animation-timing-function: linear; }")
	has(m.css, "20% { --zm-x: -40px; animation-timing-function: cubic-bezier(0, 0, 0.58, 1); }")
	has(m.css, "60% { --zm-x: 0px; }")
	has(m.css, "100% { --zm-x: 0px; }")
	has(m.css, "animation-timing-function: cubic-bezier(0.2, 0, 0, 1)")
	has(m.css, "animation-timing-function: cubic-bezier(0.34, 1.56, 0.64, 1)")
	has(m.css, '@property --zm-x { syntax: "<length>"; inherits: false; initial-value: 0px; }')
	has(m.css, "opacity: calc(0.5 * var(--zm-o, 1));", "own opacity kept")
	has(m.css, "zm-title-x 1000ms linear 0ms 1 both")
	has(m.css, "prefers-reduced-motion")
	eq(m.js, "", "no script on load")
end)

test("motion: stagger by page order, loop, in-view trigger", function()
	local tl = table.clone(TL)
	tl.loop = true
	local m = Motion.css(tl, { "title", "card" }, { stagger = 120, trigger = "view" })
	has(m.css, "zm-title-x 1000ms linear 0ms infinite both")
	has(m.css, "zm-card-scale 1000ms linear 120ms infinite both")
	has(m.css, "animation-play-state: paused;")
	has(m.css, "[data-zm-run] [data-id]")
	has(m.js, "IntersectionObserver")
	local m2 = Motion.css(tl, { "title" }, { loop = false })
	has(m2.css, "1000ms linear 0ms 1 both", "loop override")
end)

test("motion: nothing to animate gives nothing", function()
	local m = Motion.css({ v = 1, tracks = {} }, { "a" })
	eq(m.css, "")
	eq(Motion.css(nil, {}).css, "")
	eq(Motion.ease("step"), "steps(1, end)")
	eq(Motion.ease({ 2, 0, -1, 1 }), "cubic-bezier(1, 0, 0, 1)", "x clamped to 0..1")
end)

-- ── the service's page builder with fake io ─────────────────────────────

local PAGE = table.concat({
	"<!doctype html>",
	"<html>",
	"<head>",
	[[<meta http-equiv="Content-Security-Policy" content="default-src 'none'; img-src data: blob:; style-src 'unsafe-inline'">]],
	"  <style>",
	'.n-a { background: url("images/hero.png") center / cover no-repeat; }',
	'.n-b { background: url("images/missing.png"); }',
	'.n-c { background: url("https://cdn.example/x.png"); }',
	"  </style>",
	"</head>",
	"<body>",
	Web.WRAP,
	'    <div class="n-a" data-id="title"></div>',
	'    <div class="n-b" data-id="card"></div>',
	"  </div>",
	"</body>",
	"</html>",
}, "\n")

local function fake_design()
	return {
		did = "d1",
		name = "Deck",
		doc = {
			children = {
				frame("a", "Intro", 100, 100, { children = { { id = "title", type = "text", fontFamily = "Inter", opacity = 0.5 } } }),
				frame("b", "Next", 100, 100),
			},
		},
	}
end

local function fake_io(log)
	return {
		export = function(doc, ids_, opts)
			log.ids = table.concat(ids_, ",")
			log.opts = opts
			return PAGE
		end,
		timeline = function()
			return TL
		end,
		image = function(url)
			if url == "images/hero.png" then
				return { key = "p1-hero", mime = "image/png", base64 = "iVBORw0KGgo=" }
			end
			return nil
		end,
		write = function(path, data, b64)
			table.insert(log.writes, { path = path, b64 = b64, data = data })
			return "/home/me/Documents/Design Lab/" .. path
		end,
	}
end

test("build: embed, centre, motion, missing and remote reported", function()
	local log = { writes = {} }
	local out = Ext.build(fake_design(), { did = "d1", css = "css", assets = "embed", center = true, trigger = "view", stagger = 50 }, fake_io(log))
	eq(log.ids, "a,b", "the page's slide frames")
	ok(log.opts.motionIds and log.opts.motionIds.title, "animated layers get data-id")
	ok(log.opts.rootMarks, "in-view marks roots")
	eq(log.opts.twcss, false)
	has(out.html, 'url("data:image/png;base64,iVBORw0KGgo=")')
	has(out.html, 'url("images/missing.png")', "missing kept")
	has(out.html, Web.WRAP_CENTER)
	has(out.html, "@keyframes zm-title-x")
	has(out.html, "IntersectionObserver")
	ok(string.find(out.html, "</style>\n</head>", 1, true) ~= nil, "motion style in head")
	local text = {}
	for _, p in out.preflight do
		table.insert(text, p.level .. ":" .. p.text)
	end
	local all = table.concat(text, "\n")
	has(all, "warn:Missing: images/missing.png")
	has(all, "remote picture")
	has(all, "Not embedded: Inter")
	has(all, "Motion on 2 layers")
	eq(#log.writes, 0, "file target writes nothing in the service")
end)

test("build: ZIP with relative pictures and a CSP that allows them", function()
	local log = { writes = {} }
	local out = Ext.build(fake_design(), { did = "d1", assets = "relative", target = "zip", motion = false }, fake_io(log))
	eq(#out.files, 1)
	eq(out.files[1].path, "assets/p1-hero.png")
	has(out.html, 'url("assets/p1-hero.png")')
	has(out.html, "img-src 'self' file: data: blob:;")
	ok(not string.find(out.html, "@keyframes", 1, true), "motion off")
	eq(log.opts.motionIds, nil)
end)

test("build: folder with absolute paths writes pictures first, then the page", function()
	local log = { writes = {} }
	local out = Ext.build(fake_design(), { did = "d1", assets = "absolute", target = "folder", folder = "My Deck", ids = { "b", "a" } }, fake_io(log))
	eq(log.ids, "b,a", "explicit ids keep their order")
	eq(#log.writes, 2)
	eq(log.writes[1].path, "My Deck/assets/p1-hero.png")
	ok(log.writes[1].b64, "binary")
	eq(log.writes[2].path, "My Deck/index.html")
	has(log.writes[2].data, 'url("file:///home/me/Documents/Design%20Lab/My%20Deck/assets/p1-hero.png")')
	eq(out.path, "/home/me/Documents/Design Lab/My Deck/index.html")
	eq(out.written[1], out.path)
end)

test("build: errors are messages", function()
	local log = { writes = {} }
	local empty = { did = "d", name = "x", doc = { children = {} } }
	local okb, e = pcall(Ext.build, empty, { did = "d" }, fake_io(log))
	ok(not okb and type(e) == "table" and string.find(e.draft_error, "no frames", 1, true), "no frames")
	okb, e = pcall(Ext.build, fake_design(), { did = "d", target = "folder", folder = "../x" }, fake_io(log))
	ok(not okb and string.find(e.draft_error, "up a level", 1, true), "bad folder")
	local io2 = fake_io(log)
	io2.write = nil
	okb, e = pcall(Ext.build, fake_design(), { did = "d", target = "folder", folder = "x" }, io2)
	ok(not okb and string.find(e.draft_error, "can't write folders", 1, true), "no write_file")
end)

test("build: Tailwind asks for generated CSS, ids attribute on request", function()
	local log = { writes = {} }
	Ext.build(fake_design(), { did = "d1", css = "tailwind", ids_attr = true, responsive = true, motion = false }, fake_io(log))
	eq(log.opts.twcss, true)
	eq(log.opts.layerIds, true)
	eq(log.opts.rootMarks, true)
end)

test("shaders (lane 15): effects left out, fills use their still, never silent", function()
	local doc = {
		children = {
			frame("a", "Intro", 100, 100, {
				effect = { { type = "shader", url = "shaders/glow.glsl", labKey = "ab12" }, { type = "shadow" } },
				fill = { { type = "image", url = "lab:custom/ab12.p9-still" } },
				children = {
					{ id = "t", type = "rectangle", fill = { type = "image", url = "lab:custom/cd34" } },
					{ id = "off", type = "rectangle", enabled = false, effect = { { type = "shader" } } },
				},
			}),
			frame("b", "Other", 100, 100, { effect = { { type = "shader" } } }),
		},
	}
	local sh = Web.shaders(doc, { "a" })
	eq(sh.effects, 1, "only the exported frame, hidden layers skipped")
	eq(sh.stills, 1)
	eq(sh.fills, 1)
	eq(string.match("lab:custom/ab12.p9-still", Web.SHADER_STILL), "p9-still")
	eq(string.match("lab:custom/ab12", Web.SHADER_STILL), nil)
	eq(Web.still_picture("lab:custom/ab12.5f3e9a-0123456789"), "5f3e9a", "a signed still: its picture without the signature")
	eq(Web.still_picture("lab:custom/ab12.p9-still"), "p9-still", "an older still without a signature")
	eq(Web.still_picture("lab:custom/ab12"), nil)

	local page = string.gsub(PAGE, 'url%("images/missing.png"%)', 'url("lab:custom/cd34")')
	page = string.gsub(page, 'url%("images/hero.png"%)', 'url("lab:custom/ab12.p9-still")')
	local log = { writes = {} }
	local io = fake_io(log)
	io.export = function()
		return page
	end
	io.image = function(url)
		local pic = string.match(url, Web.SHADER_STILL)
		if pic == "p9-still" then
			return { key = pic, mime = "image/png", base64 = "U1RJTEw=" }
		end
		return nil
	end
	local d = { did = "d1", name = "Deck", doc = doc }
	local out = Ext.build(d, { did = "d1", ids = { "a" }, assets = "embed", motion = false }, io)
	has(out.html, 'url("data:image/png;base64,U1RJTEw=")', "the still is embedded")
	has(out.html, 'url("lab:custom/cd34")', "a fill without a still keeps its reference")
	local text = {}
	for _, p in out.preflight do
		table.insert(text, p.level .. ":" .. p.text)
	end
	local all = table.concat(text, "\n")
	has(all, "warn:1 shader effect is left out")
	has(all, "info:1 shader fill exported as a still")
	has(all, "warn:1 shader fill has no still yet")
	ok(not string.find(all, "Missing: lab:custom", 1, true), "not reported twice as a missing picture")
end)

test("ids_in: page order, entities decoded", function()
	eq(table.concat(Ext.ids_in('<a data-id="x&amp;y"></a><b data-id="z"></b><c data-id="x&amp;y"></c>'), ","), "x&y,z")
end)

print(`p23_slides_test: {passed} passed, {failures} failed, {skipped} skipped`)
if failures > 0 then
	error(`{failures} failed`)
end
