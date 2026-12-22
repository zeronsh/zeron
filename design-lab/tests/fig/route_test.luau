--!nocheck
-- Ctrl+V routing between lane 12 (pictures, SVG) and lane 21 (Figma layers)
-- through the editor's real extension chain (tab/parity_ext and the index the
-- loader wrote), with a fake window: Figma's clipboard HTML usually comes with
-- a PNG of the selection, which lane 12 must leave to lane 21.
--   luau route_test.luau -a NAME SOURCE NAME SOURCE …   (see route_test.sh)
local ARGS = { ... }
local SOURCES = {}
for i = 1, #ARGS, 2 do
	SOURCES[ARGS[i]] = ARGS[i + 1]
end

local passed, failed = 0, 0
local function test(name, fn)
	local ok, err = pcall(fn)
	if ok then
		passed += 1
	else
		failed += 1
		print("FAIL " .. name .. ": " .. tostring(err))
	end
end
local function eq(a, b, what)
	if a ~= b then
		error(`{what or "value"}: expected {tostring(b)}, got {tostring(a)}`, 2)
	end
end

local function settled(ok, v)
	return {
		after = function(_, on_ok, on_err)
			if ok then
				on_ok(v)
			elseif on_err then
				on_err(v)
			end
		end,
	}
end

-- ── the fake window ─────────────────────────────────────────────────────
local CLIP = { types = {}, text = nil, html = nil, image = nil }
local CALLS = {}
local SERVICE = {
	call = function(_, name, args)
		table.insert(CALLS, { name = name, args = args })
		if name == "page_view" then
			return settled(true, { current = "p2" })
		elseif name == "fig_paste" then
			return settled(true, { ids = { "n9" }, kind = if args.html then "figma" elseif args.svg then "svg" else "picture",
				summary = { "1 page, 3 layers" }, report = { notes = {}, unresolved = {} } })
		elseif name == "image_put" then
			return settled(true, { key = "k" .. #CALLS, w = 10, h = 10 })
		end
		return settled(true, { key = "pic1", w = 10, h = 10 })
	end,
}
local function permissive()
	return setmetatable({}, { __index = function()
		return function() end
	end })
end
local FakeClipboard = {
	read_type = function(mime)
		return CLIP.types[mime]
	end,
	read = function()
		return CLIP.text
	end,
	read_html = function()
		return CLIP.html
	end,
	read_image = function()
		return settled(true, CLIP.image)
	end,
	write = function()
		return true
	end,
}
local FakeUI = setmetatable({
	clipboard = FakeClipboard,
	state = function(_, init)
		local s = { v = init }
		function s:get()
			return self.v
		end
		function s:peek()
			return self.v
		end
		function s:set(v)
			self.v = v
		end
		return s
	end,
	-- the picture paste re-encodes the bitmap through an offscreen canvas
	render_canvas = function()
		return settled(true, "iVBORw0KGgo=")
	end,
	use_state = function(v)
		return { v = v, get = function(s) return s.v end, peek = function(s) return s.v end, set = function(s, x) s.v = x end }
	end,
}, { __index = function()
	return function(props)
		return props
	end
end })
local zeronFake = {
	service = function()
		return SERVICE
	end,
	context = function(name)
		return { name = name }
	end,
	json = { decode = function() return nil end, encode = function() return "{}" end },
	toast = function() end,
}

local STUBS = {
	["tab/pointer"] = { ui = FakeUI },
	["tab/kit"] = permissive(),
	["tab/look"] = permissive(),
	["tab/a11y"] = permissive(),
	["tab/toast"] = { show = function() end },
	["tab/ia_clip"] = { newer = function() return false end },
	["ia_clip"] = { newer = function() return false end },
	["tab/draw"] = { images = {}, ensure = function(_, done) done() end },
	["tab/file_session"] = { drop = function() end },
	["tab/image_crop_editor"] = permissive(),
	["tab/fig_sheet"] = { open = function() end, Sheet = function() return nil end },
	["tab/assets"] = {},
	["zeron"] = function()
		return zeronFake
	end,
}
local loaded = {}
local load_tab
local function resolve(from, path)
	local dir = string.match(from, "^(.*)/[^/]+$") or ""
	local parts = {}
	for seg in string.gmatch(dir, "[^/]+") do
		table.insert(parts, seg)
	end
	for seg in string.gmatch(path, "[^/]+") do
		if seg == ".." then
			table.remove(parts)
		elseif seg ~= "." then
			table.insert(parts, seg)
		end
	end
	local full = table.concat(parts, "/")
	if STUBS[full] ~= nil then
		return STUBS[full]
	end
	if SOURCES[full] then
		return load_tab(full)
	end
	error("route_test: no module " .. full .. " (from " .. from .. ")")
end
function load_tab(name)
	if loaded[name] ~= nil then
		return loaded[name]
	end
	local chunk = assert(loadstring(assert(SOURCES[name], "no source for " .. name), name))
	setfenv(chunk, setmetatable({
		ui = FakeUI,
		require = function(p)
			return resolve(name, p)
		end,
	}, { __index = getfenv(1) }))
	local m = chunk()
	loaded[name] = m
	return m
end

local Ext = load_tab("tab/parity_ext")

local function ctx()
	local edits, toasts = {}, {}
	local c = {
		source = {
			did = "d1",
			page = { peek = function() return "p2" end },
			edit = function(ops, label, opts)
				table.insert(edits, { ops = ops, label = label })
				if opts and opts.done then
					opts.done(true, { ids = { "n1" } })
				end
			end,
			select = function() end,
			node = function(_, cb)
				cb(nil)
			end,
		},
		selection = function()
			return {}
		end,
		api = function()
			return nil
		end,
		toast = function(title, body, tone)
			table.insert(toasts, { title = title, body = body, tone = tone })
		end,
	}
	return c, edits, toasts
end
local CTRL_V = { key = "v", cmd = true, shift = false, alt = false, editing = false }
local CTRL_SHIFT_V = { key = "V", cmd = true, shift = true, alt = false, editing = false }
local function reset(html, text, image, types)
	table.clear(CALLS)
	CLIP.html, CLIP.text, CLIP.image, CLIP.types = html, text, image, types or {}
end
local function called(name)
	for _, c in CALLS do
		if c.name == name then
			return c
		end
	end
	return nil
end
local function picture()
	local u = newproxy(true)
	getmetatable(u).__index = { w = 10, h = 10 }
	return u
end

-- Figma's clipboard: the layers in a data-buffer span, beside a PNG of the selection
local FIGMA_HTML = '<meta charset="utf-8"><div><span data-metadata="<!--(figmeta)e30=(/figmeta)-->"></span>'
	.. '<span data-buffer="<!--(figma)ZmlnLWtpd2kAAAAA(/figma)-->"></span></div>'
local PNG = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg=="

test("both lanes are in the chain, lane 12 first", function()
	local ids = {}
	for _, e in Ext.list() do
		table.insert(ids, e.id)
	end
	local s = table.concat(ids, " ")
	local a, b = s:find("12", 1, true), s:find("21-figma", 1, true)
	assert(a and b and a < b, "chain: " .. s)
end)

test("Ctrl+V with Figma layers and their PNG pastes the layers", function()
	reset(FIGMA_HTML, "", picture(), { ["image/png"] = PNG })
	local c, edits = ctx()
	eq(Ext.key(c, CTRL_V), true, "handled")
	eq(#edits, 0, "no picture placed")
	eq(called("image_put"), nil, "no picture stored")
	local p = called("fig_paste")
	assert(p, "fig_paste called")
	eq(p.args.html, FIGMA_HTML, "the Figma data")
	eq(p.args.picture, nil, "not the picture")
	eq(p.args.page, "p2", "on the current page")
end)

test("Ctrl+V with only a picture stays lane 12's", function()
	reset(nil, "", picture(), { ["image/png"] = PNG })
	local c = ctx()
	eq(Ext.key(c, CTRL_V), true, "handled by lane 12")
	eq(called("fig_paste"), nil, "lane 21 stays out")
end)

test("Ctrl+V with SVG text stays lane 12's", function()
	reset(nil, '<svg xmlns="http://www.w3.org/2000/svg"><rect width="4" height="4"/></svg>', nil)
	local c = ctx()
	eq(Ext.key(c, CTRL_V), true, "handled by lane 12")
	eq(called("fig_paste"), nil, "lane 21 stays out")
end)

test("Ctrl+V with ordinary HTML and text is the board's", function()
	reset("<b>hello</b>", "hello", nil)
	local c, edits = ctx()
	eq(Ext.key(c, CTRL_V), nil, "nobody handles it")
	eq(#edits, 0)
	eq(called("fig_paste"), nil)
end)

test("Ctrl+Shift+V pastes Figma layers explicitly", function()
	reset(FIGMA_HTML, "", picture(), { ["image/png"] = PNG })
	local c = ctx()
	eq(Ext.key(c, CTRL_SHIFT_V), true)
	local p = called("fig_paste")
	assert(p and p.args.html == FIGMA_HTML, "Figma data pasted")
end)

test("Ctrl+Shift+V without Figma layers falls back to the picture", function()
	reset(nil, "", nil, { ["image/png"] = PNG })
	local c = ctx()
	eq(Ext.key(c, CTRL_SHIFT_V), true)
	local p = called("fig_paste")
	assert(p and p.args.picture == PNG and p.args.html == nil, "picture fallback")
end)

test("while typing, Ctrl+V is the text field's", function()
	reset(FIGMA_HTML, "", nil)
	local c = ctx()
	eq(Ext.key(c, { key = "v", cmd = true, editing = true }), nil)
	eq(called("fig_paste"), nil)
end)

if #Ext.errors > 0 then
	failed += 1
	print("FAIL extension errors: " .. table.concat(Ext.errors, "; "))
end
print(`route_test: {passed} passed, {failed} failed`)
if failed > 0 then
	error("route_test failed")
end
