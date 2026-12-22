--!nonstrict
-- Lane 23 probe inside an assembled copy (copied to <copy>/engine/ by
-- tests/p23_apply_test.py): the patched engine/export.luau with the
-- delivery options, then the service's page builder over it.
--   luau p23_export_probe.luau -a <mode>   mode: checks (default) | page
-- "page" prints one delivered page (Tailwind, embedded picture, motion,
-- responsive, centred) for the browser check.
local MODE = ...
local Text = require("./text")
Text.use(function(s, o)
	return #s * (o.size or 16) * 0.55, (o.line_height or (o.size or 16) * 1.25)
end)
local Export = require("./export")
local Ext = require("./ext/p23_slides")
local Deck = require("./deck")

local PNG = "iVBORw0KGgoAAAANSUhEUgAAAAIAAAACCAYAAABytg0kAAAAEklEQVR4nGP4z8DwnwEIGGEMAEH/A/0b3BXyAAAAAElFTkSuQmCC"

local doc = { children = {
	{ id = "hero", type = "frame", name = "Hero", x = 0, y = 0, width = 600, height = 360, fill = "#0f172a", children = {
		{ id = "title", type = "text", name = "Title", x = 40, y = 40, content = "Launch", fontFamily = "Inter", fontSize = 48, fill = "#ffffff" },
		{ id = "pic", type = "rectangle", name = "Picture", x = 40, y = 140, width = 240, height = 160, fill = { type = "image", url = "images/hero.png", mode = "fill" } },
		{ id = "card", type = "rectangle", name = "Card", x = 320, y = 140, width = 240, height = 160, cornerRadius = 12, fill = "#38bdf8", opacity = 0.8 },
		{ id = "btn", type = "rectangle", name = "Button", x = 40, y = 310, width = 120, height = 40, cornerRadius = 8, fill = "#22c55e",
			states = { hover = { fill = "#ef4444" }, press = { fill = "#1d4ed8" }, transition = { duration = 100 } } },
	} },
	{ id = "next", type = "frame", name = "Next", x = 700, y = 0, width = 600, height = 360, fill = "#ffffff", children = {} },
	{ id = "comp", type = "frame", name = "Button", reusable = true, x = 0, y = 500, width = 120, height = 40, children = {} },
	{ id = "lib~k", type = "frame", name = "Library", enabled = false, linked = { lid = "k", rev = 1 }, children = {} },
} }

local TL = { v = 1, duration = 800, loop = false, tracks = {
	title = { y = { { t = 0, v = 40, ease = "out" }, { t = 600, v = 0 } }, opacity = { { t = 0, v = 0 }, { t = 600, v = 1 } } },
	card = { x = { { t = 0, v = 80, ease = "back" }, { t = 800, v = 0 } } },
} }

local function io()
	return {
		export = function(d, ids, opts)
			return Export.html(d, ids, opts)
		end,
		timeline = function()
			return TL
		end,
		image = function(url)
			return if url == "images/hero.png" then { key = "p1-hero", mime = "image/png", base64 = PNG } else nil
		end,
	}
end

local design = { did = "probe", name = "Probe", doc = doc }

if MODE == "page" then
	local out = Ext.build(design, { did = "probe", css = "tailwind", assets = "embed", center = true, motion = true, stagger = 150, responsive = true, ids_attr = true, ids = { "hero" } }, io())
	print(out.html)
	return
end

local failures, passed = 0, 0
local function test(name, f)
	local ok, err = pcall(f)
	if ok then
		passed += 1
	else
		failures += 1
		print("FAIL " .. name .. ": " .. tostring(err))
	end
end
local function has(s, needle, what)
	if not string.find(s, needle, 1, true) then
		error(`{what or "html"}: missing {needle}`, 2)
	end
end
local function hasnt(s, needle, what)
	if string.find(s, needle, 1, true) then
		error(`{what or "html"}: unexpected {needle}`, 2)
	end
end

test("css mode: classes per layer, ids on request, no utility CSS", function()
	local html = Export.html(doc, { "hero" }, { css = "css", scaffold = true, layerIds = true })
	has(html, 'class="n-hero"')
	has(html, 'data-id="title"')
	hasnt(html, "Utility classes")
	hasnt(html, "data-zm-root")
end)

test("unpatched calls unchanged: no data-id without the options", function()
	local html = Export.html(doc, { "hero" }, { css = "css", scaffold = true })
	hasnt(html, "data-id=")
end)

test("tailwind full page: utility classes plus generated CSS, picture in a class rule", function()
	local html = Export.html(doc, { "hero" }, { css = "tailwind", scaffold = true, twcss = true })
	has(html, "/* Utility classes (Tailwind names, generated CSS) */")
	has(html, ".w-\\[600px\\] { width: 600px; }")
	has(html, 'class="relative w-[600px] h-[360px]')
	has(html, '.n-pic {\n  background: url("images/hero.png")')
	hasnt(html, "[background:url(", "no URL inside a class name")
end)

test("tailwind full page: hover and press classes get CSS, as CSS mode does", function()
	local html = Export.html(doc, { "hero" }, { css = "tailwind", scaffold = true, twcss = true })
	has(html, "/* Hover, press and transitions (Tailwind names, generated CSS) */")
	has(html, "@media (hover: hover) {")
	has(html, [[  .hover\:\[background-color\:\#EF4444\]:hover { background-color: #EF4444; }]])
	has(html, [[.active\:\[background-color\:\#1D4ED8\]:active { background-color: #1D4ED8; }]])
	has(html, [[hover:[background-color:#EF4444] active:[background-color:#1D4ED8] ]], "class attribute")
	has(html, "transition:", "a transition rule")
	-- the same states in CSS mode, for comparison
	local plain = Export.html(doc, { "hero" }, { css = "css", scaffold = true })
	has(plain, ":hover")
	has(plain, ":active")
	hasnt(html, "hover:[background:url(", "no URL in a state class")
end)

test("code service full page in Tailwind (lane 30's 194): arbitrary-value classes on a full page", function()
	-- the options service.luau's `code` now passes for { css = "tailwind", scaffold = true }
	local html = Export.html(doc, { "hero" }, { css = "tailwind", scaffold = true, layerNames = false, twcss = true })
	has(string.lower(html), "<!doctype html>", "full page")
	if string.find(html, 'class="[^"]*%[') == nil then
		error("no Tailwind arbitrary-value class on the full page")
	end
	has(html, "/* Utility classes (Tailwind names, generated CSS) */", "renders without a CDN")
	-- before: scaffold switched Tailwind off and the page had plain CSS classes only
	local old = Export.html(doc, { "hero" }, { css = "tailwind", scaffold = true })
	if string.find(old, 'class="[^"]*%[') ~= nil then
		error("expected the unpatched options to give plain CSS (control)")
	end
end)

test("tailwind fragment (Code panel) keeps its old shape", function()
	local html = Export.html(doc, { "hero" }, { css = "tailwind", scaffold = false })
	hasnt(html, "Utility classes")
	has(html, "w-[600px]")
end)

test("motion ids only on animated layers, roots marked when asked", function()
	local html = Export.html(doc, { "hero" }, { css = "css", scaffold = true, motionIds = { title = true }, rootMarks = true })
	has(html, 'data-id="title"')
	hasnt(html, 'data-id="pic"')
	has(html, 'data-zm-root data-zm-w="600"')
end)

test("service builder over the real export: page scope skips components and library roots", function()
	local out = Ext.build(design, { did = "probe", css = "css", motion = false, ids_attr = true }, io())
	if out.frames ~= 2 then
		error("frames " .. tostring(out.frames))
	end
	has(out.html, 'data-id="next"')
	hasnt(out.html, 'data-id="comp"')
	hasnt(out.html, 'data-id="lib~k"')
end)

test("page scope frames", function()
	local ids = Ext.frame_ids(doc, {})
	if table.concat(ids, ",") ~= "hero,next" then
		error("frames: " .. table.concat(ids, ","))
	end
	local deck = Deck.deck(doc, "document")
	if #deck ~= 2 then
		error("deck size " .. #deck)
	end
end)

test("delivered page: embedded picture, motion, fonts note, centring", function()
	local out = Ext.build(design, { did = "probe", css = "tailwind", assets = "embed", center = true, trigger = "view", stagger = 100, ids = { "hero" } }, io())
	has(out.html, 'url("data:image/png;base64,' .. PNG .. '")')
	has(out.html, "@keyframes zm-title-y")
	has(out.html, "zm-card-x 800ms linear 100ms 1 both", "stagger by page order")
	has(out.html, "calc(0.8 * var(--zm-o, 1))", "card keeps its opacity")
	has(out.html, "data-zm-root")
	has(out.html, "align-items: center; justify-content: center")
	local notes = {}
	for _, p in out.preflight do
		table.insert(notes, p.text)
	end
	has(table.concat(notes, "\n"), "1 picture embedded")
end)

print(`p23_export_probe: {passed} passed, {failures} failed`)
if failures > 0 then
	error(`{failures} failed`)
end
