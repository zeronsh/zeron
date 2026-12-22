--!nonstrict
local SavedNames = (function() for _, f in { function() return require("../overlay/engine/saved_names") end, function() return require("./saved_names") end, function() return require("./engine/saved_names") end, function() return require("../engine/saved_names") end, function() return require("../build/design-lab/engine/saved_names") end } do local ok, m = pcall(f) if ok then return m end end error("saved_names not found") end)()
-- Lane 06: Hide UI gating, eyedropper ops, sticky notes, metadata rows,
-- the keyboard reference index, gallery kinds and views.
--   luau design-lab/tests/p06_controls_test.luau
local C = require("../overlay/tab/p06_controls")
local G = require("../overlay/p06_gallery")
local D = require("../overlay/engine/p06_designs")

local n = 0
local function check(ok, what)
	assert(ok, what)
	n += 1
end
local function state(v)
	return {
		get = function(self)
			return self.v
		end,
		peek = function(self)
			return self.v
		end,
		set = function(self, nv)
			self.v = nv
		end,
		v = v,
	}
end

-- ── Hide UI (038) ────────────────────────────────────────────────────────
do
	local src = {}
	local f = C.focus(src, state)
	check(C.focus(src) == f, "one focus state per editor")
	check(C.focus({}) ~= f, "another editor has its own")
	local left, props = state(true), state(false)
	local gl, gp = C.gate(left, f), C.gate(props, f)
	check(gl:get() == true and gp:get() == false, "panels as they were")
	check(C.toggle_focus(src) == true, "hide")
	check(gl:get() == false and gl:peek() == false and gp:get() == false, "everything hidden")
	check(left.v == true and props.v == false, "the layout itself is untouched while hidden (no pref written)")
	check(C.toggle_focus(src) == false, "show")
	check(gl:get() == true and gp:get() == false, "exactly the layout that was there")
	-- showing a panel by hand while hidden leaves focus and shows it
	C.toggle_focus(src)
	gp:set(true)
	check(f:peek() == false, "a panel toggle leaves Hide UI")
	check(gp:get() == true and gl:get() == true, "the rest comes back too")
end

-- ── eyedropper (039) ─────────────────────────────────────────────────────
do
	check(C.hex("#a1b2c3") == "#A1B2C3", "hex upper")
	check(C.hex("abc") == "#AABBCC", "short hex")
	check(C.hex("#A1B2C3FF") == "#A1B2C3", "opaque alpha dropped")
	check(C.hex("#A1B2C380") == "#A1B2C380", "alpha kept")
	check(C.hex("red") == nil and C.hex(nil) == nil and C.hex("#12345") == nil, "not colours")

	local ops, k = C.eyedrop_ops({
		{ id = "a", node = { type = "rectangle", fill = "#000000" } },
		{ id = "b", node = { type = "rectangle", fill = { "#111111", { type = "image", url = "x" } } } },
		{ id = "c", node = { type = "rectangle", fill = { type = "image", url = "x" }, stroke = { fill = "#222222", thickness = 1 } } },
		{ id = "d", node = { type = "frame" } },
		{ id = "e", node = { type = "text", fill = { type = "gradient", colors = {} } } },
		{ id = "f", node = { type = "rectangle", fill = { type = "color", color = "#333333", enabled = false } } },
		{ id = "g", node = { type = "rectangle", fill = "$brand" } },
	}, "#FF0000")
	check(k == 7 and #ops == 7, "every layer took the colour")
	check(ops[1].props.fill == "#FF0000", "solid replaced")
	check(type(ops[2].props.fill) == "table" and ops[2].props.fill[1] == "#FF0000" and ops[2].props.fill[2].type == "image", "the solid under an image replaced, the image kept")
	check(ops[3].props.stroke and ops[3].props.stroke.fill == "#FF0000" and ops[3].props.stroke.thickness == 1 and ops[3].props.fill == nil, "image only: the stroke takes it")
	check(ops[4].props.fill == "#FF0000", "no fill: added")
	check(ops[5].props.fill == "#FF0000", "a gradient becomes the solid")
	check(type(ops[6].props.fill) == "table" and ops[6].props.fill.color == "#FF0000" and ops[6].props.fill.enabled == false, "a hidden paint stays hidden")
	check(ops[7].props.fill == "#FF0000", "a token-bound colour is replaced, as the reference editor does")
	-- topmost of several
	local o2 = C.eyedrop_ops({ { id = "x", node = { type = "rectangle", fill = { "#111111", "#222222" } } } }, "#00FF00")
	check(o2[1].props.fill[1] == "#111111" and o2[1].props.fill[2] == "#00FF00", "the top solid of several")
	-- an image layer with an image stroke: a fill is added on top
	local o3 = C.eyedrop_ops({ { id = "y", node = { type = "rectangle", fill = { type = "image", url = "u" } } } }, "#0000FF")
	check(type(o3[1].props.fill) == "table" and o3[1].props.fill[1].type == "image" and o3[1].props.fill[2] == "#0000FF", "added above an image")
	local none = C.eyedrop_ops({}, "#000000")
	check(none == nil, "nothing selected: copy instead")
	local unknown = C.eyedrop_ops({ { id = "z", node = {} } }, "#000000")
	check(unknown == nil, "a node without a type is left alone")
end

-- ── sticky notes (053) ───────────────────────────────────────────────────
do
	check(#C.NOTE_COLORS == 8, "the format's eight colours")
	check(C.NOTE_COLORS[1].color == "#FEE484" and C.NOTE_COLORS[8].name == "Gray", "the format's order")
	local nn = C.note_node()
	check(nn.type == "frame" and nn.note == true and nn.width == 250 and nn.height == 219 and nn.fill == "#FEE484", "a click's note")
	check(nn.children[1].type == "text" and nn.children[1].name == "content" and nn.children[1].content == "", "an empty text to type in")
	check(C.note_node(10, 10, "#abc").width == 40 and C.note_node(10, 10, "#abc").fill == "#AABBCC", "minimum size, custom colour")
	local x, y, w, h = C.note_place(false, 500, 400, 100, 100)
	check(x == 375 and y == 290.5 and w == 250 and h == 219, "a click centres the format's note")
	x, y, w, h = C.note_place(true, 10, 20, 300, 160)
	check(x == 10 and y == 20 and w == 300 and h == 160, "a drag sizes it")
	x, y, w, h = C.note_place(true, 10, 20, 3, 3)
	check(w == 250, "a tiny drag is a click")
	check(C.is_note(nn) and not C.is_note({ type = "frame" }) and not C.is_note({ type = "text", note = true }), "is_note")
	check(C.note_color({ fill = "#aedeff" }) == "#AEDEFF" and C.note_color({}) == "#FEE484" and C.note_color({ fill = { type = "color", color = "#B3EBBD" } }) == "#B3EBBD", "note colour")
	local note = { id = "n1", type = "frame", note = true, name = "Ideas", children = { { type = "text", name = "content", content = "  Make the CTA bigger \n" } } }
	check(C.note_text(note) == "  Make the CTA bigger \n", "note text")
	local p = C.note_prompt(note, nil)
	check(p ~= nil and string.find(p, "^Make the CTA bigger\n\nFrom sticky note “Ideas” %(n1%)%.") ~= nil, "prompt: trimmed words and where they came from")
	check(C.note_prompt({ type = "frame", note = true, children = { { type = "text", content = "   " } } }) == nil, "an empty note is not sendable")
	check(C.note_prompt({ type = "frame", note = true }) == nil, "no text at all")
	local long = C.note_prompt({ type = "frame", note = true, children = { { type = "text", content = string.rep("a", 9000) } } })
	check(#long < 8100, "long notes are capped")
	-- the content child wins over other texts
	check(C.note_text({ children = { { type = "text", content = "first" }, { type = "text", name = "content", content = "body" } } }) == "body", "content child first")
end

-- ── metadata (054) ───────────────────────────────────────────────────────
do
	local md = { type = "dom-import", sourceUrl = "https://example.com/a/page.html", tag = "h1", htmlId = "top", href = "../b", dataTestid = "hero", ariaLabel = "Main", vu = { locked = true } }
	local rows = C.meta_rows(md)
	check(rows[1].label == "Source" and rows[1].value == "example.com" and rows[1].url == md.sourceUrl, "source as host, linkable")
	check(rows[2].label == "Tag" and rows[2].value == "h1 #top", "tag with id")
	check(rows[3].label == "Link" and rows[3].value == "../b" and rows[3].url == "https://example.com/a/../b", "relative link resolved against the source")
	check(rows[4].label == "data-aria-label", "data keys kebab-cased, sorted")
	check(rows[5].label == "data-data-testid" and rows[5].value == "hero", "data-* rows")
	check(#rows == 5, "vu stays private")
	local u = C.meta_rows({ type = "unsplash", author = "Ada", link = "https://unsplash.com/photos/x" })
	check(#u == 1 and u[1].value == "Ada on Unsplash" and u[1].url ~= nil and u[1].credit, "photo credit")
	check(#C.meta_rows({ type = "unsplash", author = "Ada", link = "javascript:alert(1)" }) == 1 and C.meta_rows({ type = "unsplash", author = "Ada", link = "javascript:alert(1)" })[1].url == nil, "an unsafe credit link is text only")
	check(#C.meta_rows(nil) == 0 and #C.meta_rows({ type = "zeron", vu = {} }) == 0, "nothing to show")
	check(C.meta_rows({ type = "figma" })[1].value == "figma", "an unknown kind still shows")
	check(C.resolve("javascript:alert(1)", "https://a.example/") == nil, "no script links")
	check(C.resolve("/x", "https://a.example/p/q") == "https://a.example/x", "root-relative")
	check(C.resolve("//cdn.example/x", "https://a.example/") == "https://cdn.example/x", "scheme-relative")
	check(C.resolve("y", "https://a.example") == "https://a.example/y", "same folder at the origin")
	check(C.resolve("y", nil) == nil, "no base")
	check(C.safe_url("http://x.example/ a") == nil and C.safe_url("ftp://x") == nil, "only http(s)")
	check(C.meta_link(md) == md.sourceUrl, "copy link: the source")
	check(C.meta_link({ href = "https://b.example/" }) == "https://b.example/", "else the link")
	check(C.meta_link({}) == nil, "no link")
	check(C.meta_without(md).vu.locked == true and C.meta_without(md).sourceUrl == nil, "remove keeps vu")
	check(C.meta_without({ type = "dom-import" }) == nil, "remove clears")
	check(C.has_meta(md) and not C.has_meta({ type = "zeron" }), "has_meta")
end

-- ── keyboard reference (037) ─────────────────────────────────────────────
do
	local groups = {
		{ name = "App", sections = { { title = "History", rows = { { label = "Undo", keys = { "Ctrl", "Z" } } } } } },
		{ name = "Prototype", sections = { { title = "P", rows = { { label = "Play", keys = { "Ctrl", "Enter" } } } } } },
	}
	local acts = {
		{ section = "Edit", label = "Undo", keys = { "Ctrl", "Z" } },
		{ section = "Prototype", label = "Play prototype", keys = { "Ctrl", "Enter" } },
		{ section = "Component", label = "Create component", keys = { "Ctrl", "Alt", "K" } },
		{ section = "Paint", label = "Eyedropper", keys = { "I" } },
		{ section = "View", label = "Hide UI", keys = { "Ctrl", "\\" } },
		{ section = "View", label = "Variables" },
		{ section = "Paint", label = "Eyedropper", keys = { "I" } },
	}
	local out = C.index(groups, acts)
	check(#out == 3 and out[3].name == "Commands", "a Commands tab")
	local secs = out[3].sections
	check(secs[1].title == "Component" and secs[1].rows[1].label == "Create component", "missing shortcuts indexed by section")
	check(secs[2].title == "Paint" and #secs[2].rows == 1, "duplicates once")
	check(secs[3].title == "View" and secs[3].rows[1].label == "Hide UI", "lane actions indexed")
	check(#secs == 3, "already listed and keyless actions left out")
	check(#groups == 2, "the sheet's own groups unchanged")
	check(C.index(groups, { acts[1] }) == groups, "nothing new: the same groups")
end

-- ── gallery (002) ────────────────────────────────────────────────────────
do
	check(D.kind({ source = "review" }) == "shared", "review copy")
	check(D.kind({ source = "library" }) == "library", "library copy")
	local k, f = D.kind({ source = ("/home/u/Designs/app" .. SavedNames.EXT) })
	check(k == "file" and f == ("app" .. SavedNames.EXT), "opened from a file")
	check(D.kind({ did = "d1", source = "" }) == "draft", "draft")
	local sql = { query = function(_q, p)
		return if p[1] == "dpen" then { { did = "dpen" } } else {}
	end }
	check(D.kind({ did = "dpen", source = "" }, sql) == "file", "a design file project")
	local kv = function(key)
		return if key == "file:link:dl" then { name = ("linked" .. SavedNames.EXT) } else nil
	end
	local k2, f2 = D.kind({ did = "dl" }, sql, kv)
	check(k2 == "file" and f2 == ("linked" .. SavedNames.EXT), "a file link from the file session")
	check(D.kind({ did = "dx" }, { query = function()
		error("no table")
	end }) == "draft", "a missing table is a draft")
	local out = D.decorate({ did = "d1" }, { did = "d1", created = 5, source = "review" }, nil)
	check(out.created == 5 and out.kind == "shared", "decorated row")
	local executed = nil
	D.mark({ sql = { exec = function(q, p)
		executed = { q, p }
	end } }, "d9", "library")
	check(executed and executed[2][1] == "library" and executed[2][2] == "d9" and string.find(executed[1], "source = ''", 1, true), "mark only an unmarked design")
	executed = nil
	D.mark({ sql = { exec = function()
		executed = true
	end } }, "d9", "bogus")
	check(executed == nil, "unknown kinds refused")

	local list = {
		{ did = "a", name = "Beta", kind = "draft", created = 3, updated = 10 },
		{ did = "b", name = "alpha", kind = "file", created = 1, updated = 30 },
		{ did = "c", name = "Gamma", kind = "shared", created = 2, updated = 20, opened = 40 },
		{ did = "d", name = "delta", created = 4, updated = 5 },
	}
	check(#G.filter(list, "all") == 4 and #G.filter(list, "draft") == 2 and #G.filter(list, "file") == 1 and #G.filter(list, "library") == 0, "filters (no kind is a draft)")
	check(#G.filter(list, "bogus") == 4, "an unknown filter shows all")
	local l = table.clone(list)
	G.sort(l, "name")
	check(l[1].did == "b" and l[4].did == "c", "by name, case-insensitive")
	G.sort(l, "created")
	check(l[1].did == "d" and l[4].did == "b", "newest first")
	G.sort(l, "recent")
	check(l[1].did == "c" and l[2].did == "b" and l[4].did == "d", "last edit or open first")
	local c = G.counts(list)
	check(c.all == 4 and c.draft == 2 and c.file == 1 and c.shared == 1 and c.library == 0, "counts")
	check(G.pref({ get = function()
		return "list"
	end }, "gallery_view", G.VIEWS, "grid") == "list", "kept view")
	check(G.pref({ get = function()
		return "nope"
	end }, "gallery_view", G.VIEWS, "grid") == "grid", "unknown kept value falls back")
	check(G.pref(nil, "x", G.VIEWS, "grid") == "grid", "no prefs")
	check(G.nomatch("", "file") == "No files yet" and G.nomatch("x", "all") == "No designs match “x”", "empty messages")
	check(G.when(0, nil, nil, "Created") == "", "unknown time")
	check(G.when(100, function(s)
		return if s < 60 then "now" else "3d"
	end, function(t)
		return 200 - t
	end, "Created") == "Created 3d ago", "relative time")
	check(G.PER_ROW * 44 + (G.PER_ROW - 1) * 4 <= 200, "list rows fit a virtual row")
end

print(`p06_controls_test: {n} checks passed`)
