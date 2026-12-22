--!nocheck
-- Lane 21 window code (tab/fig_flow, tab/fig_sdk, tab/ext/p21_figma) in a
-- fake window with NO global `zeron`: the tab reaches the service only
-- through the plugin module require("../zeron")("design-lab").
--   luau window_test.luau -a NAME SOURCE …   (see run.sh)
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

assert(rawget(getfenv(1), "zeron") == nil and zeron == nil, "the test itself must have no global zeron")

local function settled(ok, v)
	return {
		after = function(_, on_ok, on_err)
			if ok then
				if on_ok then
					on_ok(v)
				end
			elseif on_err then
				on_err(v)
			end
		end,
	}
end

local CALLS, OPENED, SHEETS, PICKERS = {}, {}, {}, {}
local ANSWERS = {}
local SERVICE = {
	call = function(_, name, args, opts)
		table.insert(CALLS, { name = name, args = args, opts = opts })
		local a = ANSWERS[name]
		if type(a) == "function" then
			return a(args)
		end
		return settled(true, a or {})
	end,
}
local binding = "ok" -- "ok" | "fails"
local zeronModule = function(id)
	assert(id == "design-lab", "plugin id")
	if binding == "fails" then
		error("not inside Zeron", 0)
	end
	return {
		service = function()
			return SERVICE
		end,
		context = function(name)
			return if name == "panel" then { session = "s1" } else nil
		end,
	}
end
local CLIP = { html = nil, text = nil }
local FakeUI = setmetatable({
	clipboard = {
		read_html = function()
			return CLIP.html
		end,
		read = function()
			return CLIP.text
		end,
		read_type = function()
			return nil
		end,
	},
	invoke = function(name, tab)
		table.insert(OPENED, { name = name, tab = tab })
	end,
	open_files = function(opts)
		table.insert(PICKERS, opts)
		return settled(true, {})
	end,
	read_file = function()
		return settled(true, "ZmlnLWtpd2k=")
	end,
	state = function(_, init)
		local s = { v = init }
		function s:get()
			return self.v
		end
		function s:set(v)
			self.v = v
		end
		return s
	end,
}, { __index = function()
	return function(props)
		return props
	end
end })

local STUBS = {
	["tab/pointer"] = { ui = FakeUI },
	["tab/fig_sheet"] = { open = function(o) table.insert(SHEETS, o) end, Sheet = function() return nil end },
	["tab/assets"] = { put_pictures = function() error("no picker may open by itself") end },
	["zeron"] = zeronModule,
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
	error("window_test: no module " .. full .. " (from " .. from .. ")")
end
function load_tab(name)
	if loaded[name] ~= nil then
		return loaded[name]
	end
	local chunk = assert(loadstring(assert(SOURCES[name], "no source for " .. name), name))
	-- the window's globals: ui, but no zeron (reading it is an error, as in the tab)
	setfenv(chunk, setmetatable({
		ui = FakeUI,
		require = function(p)
			return resolve(name, p)
		end,
	}, {
		__index = function(_, k)
			if k == "zeron" then
				error("global zeron read by " .. name, 2)
			end
			return getfenv(1)[k]
		end,
	}))
	local m = chunk()
	loaded[name] = m
	return m
end

local Flow = load_tab("tab/fig_flow")
local Sdk = load_tab("tab/fig_sdk")
local Ext = load_tab("tab/ext/p21_figma")

local function toaster()
	local t = {}
	return t, function(title, body, tone)
		table.insert(t, { title = title, body = body, tone = tone })
	end
end
local function reset()
	table.clear(CALLS)
	table.clear(OPENED)
	table.clear(SHEETS)
	table.clear(PICKERS)
	table.clear(ANSWERS)
end

test("Figma import report opens through the plugin module", function()
	reset()
	ANSWERS.fig_report = { report = { summary = { "1 page" }, notes = {}, unresolved = {} } }
	local toasts, toast = toaster()
	Flow.report({ did = "d1" }, toast)
	eq(#CALLS, 1)
	eq(CALLS[1].name, "fig_report")
	eq(CALLS[1].args.did, "d1")
	eq(#SHEETS, 1, "report sheet opened")
	eq(SHEETS[1].mode, "report")
	eq(#toasts, 0)
end)

test("no report yet says so", function()
	reset()
	ANSWERS.fig_report = {}
	local toasts, toast = toaster()
	Flow.report({ did = "d1" }, toast)
	eq(toasts[1] and toasts[1].title, "No Figma import in this design")
end)

test("a service error becomes a toast", function()
	reset()
	ANSWERS.fig_report = function()
		return settled(false, "bad_params: broken")
	end
	local toasts, toast = toaster()
	Flow.report({ did = "d1" }, toast)
	eq(toasts[1] and toasts[1].title, "Figma report unavailable")
	eq(toasts[1].body, "broken")
end)

test("the inspector's report button works with no global zeron", function()
	reset()
	ANSWERS.fig_report = { report = { summary = {}, notes = {}, unresolved = {} } }
	local toasts, toast = toaster()
	local L = setmetatable({}, { __index = function() return "#000000" end })
	local Kit = setmetatable({}, { __index = function()
		return function(_, a, b, c)
			return { a, b, c }
		end
	end })
	local ictx = { L = L, Kit = Kit, Look = { UI = "ui" }, toast = toast,
		source = { did = "d1", node = function(_, cb) cb({ node = { metadata = { type = "figma", figma = "1:2" } } }) end } }
	-- the first render asks for the layer's metadata; the next one shows it
	Ext.inspector(ictx, { "x1" })
	local node = Ext.inspector(ictx, { "x1" })
	assert(node, "inspector section")
	-- find the button's on_click in what Kit.icon_btn was given
	local clicked = false
	local function find(v, depth)
		if depth > 8 or type(v) ~= "table" then
			return
		end
		if type(v.on_click) == "function" and v.id == "figma-report-open" then
			v.on_click()
			clicked = true
			return
		end
		for _, x in v do
			find(x, depth + 1)
		end
	end
	find(node, 0)
	assert(clicked, "report button found")
	eq(CALLS[#CALLS].name, "fig_report")
	eq(#toasts, 0)
end)

test("outside Zeron the report fails with a message, not an error", function()
	reset()
	binding = "fails"
	Sdk.lib = nil
	local toasts, toast = toaster()
	local ok, err = pcall(Flow.report, { did = "d1" }, toast)
	binding = "ok"
	Sdk.lib = nil
	assert(ok, err)
	eq(#CALLS, 0)
	eq(toasts[1] and toasts[1].title, "Figma report unavailable")
end)

test("paste passes its timeout and the current page", function()
	reset()
	ANSWERS.page_view = { current = "p2" }
	ANSWERS.fig_paste = { ids = { "n1" }, kind = "figma", summary = { "1 page" }, report = { notes = {}, unresolved = {} } }
	CLIP.html = '<span data-buffer="<!--(figma)ZmlnLWtpd2k=(/figma)-->"></span>'
	local selected
	local toasts, toast = toaster()
	Flow.paste({ source = { did = "d1", select = function(ids) selected = ids end }, toast = toast,
		selection = function() return {} end }, false)
	CLIP.html = nil
	local paste = CALLS[#CALLS]
	eq(paste.name, "fig_paste")
	eq(paste.opts and paste.opts.timeout, 180, "timeout kept")
	eq(paste.args.page, "p2")
	eq(selected and selected[1], "n1")
	eq(toasts[1].title, "Pasted from Figma")
end)

test("a new design opens in the panel's session", function()
	reset()
	ANSWERS.fig_scan = { ticket = "t1", name = "Board", pages = {} }
	ANSWERS.fig_import = { did = "d9", name = "Board" }
	local got
	Flow.open_new({ name = "Board.fig" }, function(res) got = res end, function(e) error(e) end)
	eq(CALLS[1].name, "fig_scan")
	eq(CALLS[1].args.name, "Board")
	eq(CALLS[2].opts and CALLS[2].opts.timeout, 300)
	eq(got and got.did, "d9")
	Flow.open_design("d9", "Board")
	eq(OPENED[1].tab.session, "s1")
end)

test("missing pictures are a toast, never a picker opening by itself", function()
	reset()
	local toasts, toast = toaster()
	Flow.pictures("d1", { "images/a.png", "images/b.png" }, toast)
	eq(#PICKERS, 0)
	eq(toasts[1].title, "2 pictures to link")
end)

test("a throwing answer handler is contained", function()
	reset()
	local ok = pcall(Sdk.call, "fig_report", { did = "d1" }, nil, function()
		error("boom")
	end, nil)
	assert(ok, "contained")
end)

-- ── page changed between scan and import ──
test("This page means the page current at import time, not at scan time", function()
	reset()
	ANSWERS.page_view = { current = "p1" }
	ANSWERS.fig_scan = { ticket = "t2", name = "Board", pages = { { name = "Cover" } } }
	local scan
	Flow.scan({ name = "Board.fig" }, function(r) scan = r end, function(e) error(e) end)
	-- the person switches to page p3 while the sheet is open
	ANSWERS.page_view = { current = "p3" }
	ANSWERS.fig_import = { did = "d1", ids = { "a" }, summary = { "1 page" } }
	local selected, finished
	local toasts, toast = toaster()
	Flow.import({ did = "d1", select = function(ids) selected = ids end }, scan, { 1 }, "page", toast, function(r) finished = r end)
	local imp = CALLS[#CALLS]
	eq(imp.name, "fig_import")
	eq(imp.args.page, "p3", "the page current at import")
	eq(imp.args.ticket, "t2")
	eq(imp.opts and imp.opts.timeout, 300)
	eq(finished and finished.did, "d1")
	eq(selected and selected[1], "a")
	eq(toasts[1].title, "Imported from Figma")
end)

test("no current page answer: the import still goes ahead", function()
	reset()
	ANSWERS.page_view = function()
		return settled(false, "no pages")
	end
	ANSWERS.fig_import = { did = "d1", ids = {}, summary = {} }
	local toasts, toast = toaster()
	Flow.import({ did = "d1" }, { ticket = "t3" }, { 1 }, "page", toast, function() end)
	eq(CALLS[#CALLS].name, "fig_import")
	eq(CALLS[#CALLS].args.page, nil)
end)

-- ── every callback handles errors without a global zeron ──
test("import failure: a toast and done(nil)", function()
	reset()
	ANSWERS.fig_import = function()
		return settled(false, "bad_file: This Figma file is no longer open. Choose it again.")
	end
	local toasts, toast = toaster()
	local finished = "unset"
	Flow.import({ did = "d1" }, { ticket = "t4" }, { 1 }, "pages", toast, function(r) finished = r end)
	eq(finished, nil, "done told")
	eq(toasts[1].title, "Figma import failed")
	eq(toasts[1].body, "This Figma file is no longer open. Choose it again.")
	eq(toasts[1].tone, "danger")
end)

test("scan failure and unreadable file reach fail()", function()
	reset()
	ANSWERS.fig_scan = function()
		return settled(false, "bad_params: Not a readable Figma file: corrupt ZIP directory")
	end
	local why
	Flow.scan({ name = "x.fig" }, function() error("no scan expected") end, function(e) why = e end)
	eq(why, "Not a readable Figma file: corrupt ZIP directory")
	local readFile = FakeUI.read_file
	FakeUI.read_file = function()
		return settled(false, "permission denied")
	end
	why = nil
	Flow.scan({ name = "y.fig" }, function() error("no scan expected") end, function(e) why = e end)
	FakeUI.read_file = readFile
	eq(why, "Could not read y.fig: permission denied")
end)

test("paste failure is a toast", function()
	reset()
	ANSWERS.page_view = { current = "p1" }
	ANSWERS.fig_paste = function()
		return settled(false, "bad_params: The Figma clipboard data is unreadable. Copy the layers again.")
	end
	CLIP.html = '<span data-buffer="<!--(figma)AAAA(/figma)-->"></span>'
	local toasts, toast = toaster()
	Flow.paste({ source = { did = "d1" }, toast = toast, selection = function() return {} end }, false)
	CLIP.html = nil
	eq(toasts[1].title, "Paste from Figma failed")
	eq(toasts[1].tone, "danger")
end)

test("new design failure reaches fail()", function()
	reset()
	ANSWERS.fig_scan = { ticket = "t5", name = "B" }
	ANSWERS.fig_import = function()
		return settled(false, "bad_params: Choose at least one page")
	end
	local why
	Flow.open_new({ name = "B.fig" }, function() error("no design expected") end, function(e) why = e end)
	eq(why, "Choose at least one page")
end)

test("a call while the service can't be bound answers with a message", function()
	reset()
	binding = "fails"
	Sdk.lib = nil
	local toasts, toast = toaster()
	local finished = "unset"
	local ok = pcall(Flow.import, { did = "d1" }, { ticket = "t6" }, { 1 }, "pages", toast, function(r) finished = r end)
	local okCancel = pcall(Sdk.call, "fig_cancel", { ticket = "t6" }, nil, nil, nil)
	binding = "ok"
	Sdk.lib = nil
	assert(ok and okCancel, "no error thrown")
	eq(finished, nil)
	eq(toasts[1].title, "Figma import failed")
	eq(toasts[1].body, "the Design Lab service isn't available")
end)

test("a throwing service call is a message too", function()
	reset()
	local call0 = SERVICE.call
	SERVICE.call = function()
		error("socket closed", 0)
	end
	local toasts, toast = toaster()
	local ok = pcall(Flow.report, { did = "d1" }, toast)
	SERVICE.call = call0
	assert(ok, "contained")
	eq(toasts[1].title, "Figma report unavailable")
	eq(toasts[1].body, "socket closed")
end)

test("a file that isn't .fig is refused before reading", function()
	reset()
	local open0 = FakeUI.open_files
	FakeUI.open_files = function()
		return settled(true, { { name = "notes.txt" } })
	end
	local toasts, toast = toaster()
	Flow.pick({ did = "d1" }, toast)
	FakeUI.open_files = open0
	eq(#CALLS, 0)
	eq(toasts[1].title, "Choose a .fig file")
end)

print(`window_test: {passed} passed, {failed} failed`)
if failed > 0 then
	error("window_test failed")
end
