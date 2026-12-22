--!nonstrict
-- Lane 20, DOM bridge, editor side: palette actions to import or compare a
-- web capture file, a "Web source" inspector section for layers that came
-- from a page, and the relay that lets approved agents reach the live page.
local ui = require("../pointer").ui
local zeron = require("../../zeron")("design-lab")
local Session = require("../dom_session")

-- agents' design_browser calls work as soon as the editor has loaded
pcall(Session.start_relay)

local M = { id = "20-dom" }

-- the last comparison per Design: { [did] = { [layer id] = diffs } }
local last_compare = ui.state("design-lab.dom.compare", {} :: any)
local sources_rev = ui.state("design-lab.dom.rev", 0)

local function service()
	return zeron.service()
end

local function read_capture(title: string, done: (string) -> (), fail: (string) -> ())
	ui.open_files({ title = title }):after(function(files: any)
		local f = files and files[1]
		if not f then
			return
		end
		ui.read_file(f):after(function(text: any)
			if type(text) ~= "string" or text == "" then
				fail("The file is empty")
				return
			end
			done(text)
		end, function(err: any)
			fail(tostring(err))
		end)
	end, function(err: any)
		fail(tostring(err))
	end)
end

-- Web captures are data: they are decoded and checked by the service, never
-- run, and nothing in them is loaded from the network.
M.MAX_CAPTURE = 48 * 1024 * 1024 -- the engine's dom_import limit

local function toast_any(ctx: any?, title: string, body: string?, tone: string?)
	if ctx and ctx.toast then
		ctx.toast(title, body, tone)
		return
	end
	local ok = pcall(function()
		require("../toast").show({ title = title, body = body, tone = tone :: any })
	end)
	if not ok then
		zeron.toast(title .. (if body then ": " .. body else ""))
	end
end

-- Imports capture `text` into Design `did` (nil: a new Design). `prefer` is the
-- selected layer: used when it is a Frame that can take it.
local function import_text(ctx: any?, did: string?, text: string, mode: string, prefer: string?, done: ((any) -> ())?)
	if #text > M.MAX_CAPTURE then
		toast_any(ctx, "Import web capture failed", "The capture is larger than 48 MB", "danger")
		return
	end
	service():call("dom_import", { did = did, text = text, mode = mode, prefer = prefer }, { timeout = 120 }):after(function(r: any)
		if r.error then
			toast_any(ctx, "Import web capture failed", r.error, "danger")
			return
		end
		sources_rev:set(sources_rev:peek() + 1)
		toast_any(ctx, `Imported {r.layers or 0} layers`, if r.warnings then r.warnings[1] else nil)
		if done then
			done(r)
		end
	end, function(err: any)
		toast_any(ctx, "Import web capture failed", tostring(err), "danger")
	end)
end
M._import_text = import_text

local function import_file(ctx: any, mode: string)
	local did = ctx.source and ctx.source.did
	if not did then
		ctx.toast("Open a Design first")
		return
	end
	read_capture("Import web capture", function(text: string)
		local ids = ctx.selection()
		import_text(ctx, did, text, mode, if #ids == 1 then ids[1] else nil)
	end, function(err: string)
		ctx.toast("Import web capture failed", err, "danger")
	end)
end

-- .zcapture.json files dropped, opened or picked from recents (lane 03 routes
-- them here). In the editor they go into the open Design; on home they make a
-- new one.
function M.is_capture(name: any): boolean
	return type(name) == "string" and string.match(string.lower(name), "%.zcapture%.json$") ~= nil
end
function M.claimed(file: any, info: any)
	local ctx = type(info) == "table" and info.ctx or nil
	local where = type(info) == "table" and info.where or "editor"
	local did = (ctx and ctx.source and ctx.source.did) or (type(info) == "table" and info.source and info.source.did) or nil
	-- refuse oversized files before reading them, when the size is known
	local size = type(file) == "table" and tonumber(file.size) or nil
	if size and size > M.MAX_CAPTURE then
		toast_any(ctx, "Import web capture failed", "The capture is larger than 48 MB", "danger")
		return
	end
	ui.read_file(file):after(function(text: any)
		if type(text) ~= "string" or text == "" then
			toast_any(ctx, "Import web capture failed", "The file is empty", "danger")
			return
		end
		local prefer = nil
		if ctx and ctx.selection then
			local ids = ctx.selection()
			prefer = if #ids == 1 then ids[1] else nil
		end
		import_text(ctx, if where == "home" then nil else did, text, "fixed", prefer)
	end, function(err: any)
		toast_any(ctx, "Import web capture failed", tostring(err), "danger")
	end)
end
do
	local okf, FS = pcall(function()
		return require("../file_session")
	end)
	if okf and type(FS) == "table" and FS.claim then
		pcall(FS.claim, "20-capture", M.is_capture, M.claimed)
	end
end

local function compare_file(ctx: any)
	local did = ctx.source and ctx.source.did
	if not did then
		ctx.toast("Open a Design first")
		return
	end
	read_capture("Compare with web capture", function(text: string)
		local ids = ctx.selection()
		service():call("dom_compare", { did = did, text = text, id = if #ids == 1 then ids[1] else nil }, { timeout = 60 }):after(function(r: any)
			if r.error then
				-- a selected layer that isn't an imported root: compare them all
				if #ids == 1 then
					service():call("dom_compare", { did = did, text = text }, { timeout = 60 }):after(function(r2: any)
						M.took_compare(ctx, did, r2)
					end, function(err: any)
						ctx.toast("Compare failed", tostring(err), "danger")
					end)
					return
				end
				ctx.toast("Compare failed", r.error, "danger")
				return
			end
			M.took_compare(ctx, did, r)
		end, function(err: any)
			ctx.toast("Compare failed", tostring(err), "danger")
		end)
	end, function(err: string)
		ctx.toast("Compare failed", err, "danger")
	end)
end

function M.took_compare(ctx: any, did: string, r: any)
	if type(r) ~= "table" or r.error then
		ctx.toast("Compare failed", r and r.error or "No answer", "danger")
		return
	end
	local by = {}
	local changed, matched = 0, 0
	for _, rep in r.reports or {} do
		matched += rep.matched or 0
		for _, c in rep.changed or {} do
			by[c.id] = c.diffs
			changed += 1
		end
		for _, m in rep.missing or {} do
			by[m.id] = { { prop = "gone", design = m.selector, live = nil } }
			changed += 1
		end
	end
	local all = table.clone(last_compare:peek())
	all[did] = by
	last_compare:set(all)
	if changed == 0 then
		ctx.toast(`Matches the page: {matched} layers`)
	else
		ctx.toast(`{changed} layers differ from the page`, "Select one to see what changed")
	end
end

local function capture_script(): string
	return Session.script() .. "\n;(async () => {\n  const c = await window.__zeronDom.call({ fn: 'capture', scope: 'page', preScroll: true, post: false });\n"
		.. "  if (c.error) { console.error('Design Lab capture:', c.error); return; }\n"
		.. "  const a = document.createElement('a');\n  a.href = URL.createObjectURL(new Blob([JSON.stringify(c)], { type: 'application/json' }));\n"
		.. "  a.download = (document.title || 'page').replace(/[\\\\/:*?\"<>|]+/g, '-').slice(0, 80) + '.zcapture.json';\n  a.click();\n})();\n"
end
M.capture_script = capture_script

function M.actions(ctx: any, add: any)
	add({ section = "Insert", label = "Import web capture", icon = "download", run = function()
		import_file(ctx, "fixed")
	end })
	add({ section = "Insert", label = "Import web capture with auto layout", icon = "layH", run = function()
		import_file(ctx, "responsive")
	end })
	add({ section = "Review", label = "Compare with web capture", icon = "swap", run = function()
		compare_file(ctx)
	end })
	add({ section = "Tools", label = "Copy page capture script", icon = "code", run = function()
		ui.clipboard.write(capture_script())
		ctx.toast("Capture script copied", "Paste it in the page's developer console to save a .zcapture.json")
	end })
	add({ section = "Agent", label = "Stop agent control of web pages", icon = "lock", why = function()
		for _, on in Session.agents do
			if on then
				return nil
			end
		end
		return "No page allows agent control"
	end, run = function()
		for k in table.clone(Session.agents) do
			Session.set_agents(k, false)
		end
		ctx.toast("Agents can no longer control web pages")
	end })
end

-- A selected layer's page source, fetched once per selection.
local function source_view(ctx: any, did: string, id: string): any
	local L, Kit = ctx.L, ctx.Kit
	return ui.component(function(): any
		local src = ui.use_state(nil :: any)
		local loaded = ui.use_state(false)
		ui.effect(function()
			local _ = sources_rev:get()
			service():call("dom_sources", { did = did, ids = { id } }):after(function(r: any)
				src:set(r and r.sources and r.sources[id] or nil)
				loaded:set(true)
			end, function()
				loaded:set(true)
			end)
		end)
		return ui.presence(function(): string
			local s = src:get()
			local cmp = last_compare:get()[did]
			return (if loaded:get() then "1" else "0") .. (if s then tostring(s.selector) else "-") .. (if cmp and cmp[id] then "c" else "")
		end, function(_k: string): any
			local s = src:peek()
			if not s then
				return ui.div {}
			end
			local function row(label: string, value: string, copy: boolean?): any
				local r: any = {
					w_full = true, h = 24, gap = 8, items = "center",
					Kit.text(L, label, { size = 12, color = L.muted }),
					ui.div { grow = 1, min_w = 0, Kit.text(L, value, { size = 12, truncate = true }) },
				}
				if copy then
					table.insert(r, Kit.icon_btn(L, { icon = "copy", label = "Copy " .. string.lower(label), size = 24, icon_size = 13, on_click = function()
						ui.clipboard.write(value)
						ctx.toast(label .. " copied")
					end }))
				end
				return ui.row(r)
			end
			local body = {}
			if s.component then
				table.insert(body, row("Component", s.component))
			end
			if s.selector then
				table.insert(body, row("Element", s.selector, true))
			end
			if s.url then
				table.insert(body, row("Page", s.url, true))
			end
			local vp = s.viewport
			if type(vp) == "table" and (vp.width or 0) > 0 then
				table.insert(body, row("Viewport", `{math.floor(vp.width)} × {math.floor(vp.height)}`))
			end
			if type(s.at) == "string" then
				table.insert(body, row("Captured", (string.gsub(string.sub(s.at, 1, 16), "T", " "))))
			end
			local diffs = (last_compare:peek()[did] or {})[id]
			for i, d in diffs or {} do
				if i > 6 then
					break
				end
				local function v(x: any): string
					if type(x) == "table" then
						return `{x.x}, {x.y}`
					end
					return tostring(x)
				end
				table.insert(body, row(if d.prop == "gone" then "Gone" else "Differs", if d.prop == "gone" then "not on the page" else `{d.prop} {v(d.design)} to {v(d.live)}`))
			end
			local actions = {}
			local ok, Live = pcall(function() return require("../browser_live") end)
			if ok and Live and Live.current and s.selector then
				table.insert(actions, Kit.icon_btn(L, { id = "dom-show-in-page", icon = "target", label = "Show in live page", size = 24, icon_size = 14, on_click = function()
					local cur = Live.current()
					if not cur or not cur.web then
						ctx.toast("No live page", "Open the page in a browser layer and choose Go live")
						return
					end
					local sess = Session.for_web(cur.web, tostring(cur.key))
					sess.eval = Live.eval
					sess:call({ fn = "select", selector = s.selector }, function(_r, err)
						if err then
							ctx.toast("Show in live page failed", err, "danger")
						end
					end)
				end }))
			end
			return ui.div { id = "dom-source-section", w_full = true, Kit.section(L, "Web source", actions, body) }
		end, { w_full = true })
	end)({})
end

function M.inspector(ctx: any, ids: { string }): any
	-- the browser's Inspect panel adds into this selection when it is a Frame
	Session.board = { did = ctx.source and ctx.source.did, ids = table.clone(ids) }
	if #ids ~= 1 or not ctx.source or not ctx.source.did then
		return nil
	end
	return source_view(ctx, ctx.source.did, ids[1])
end

function M.context_menu(ctx: any, ids: { string }, add: any)
	if #ids == 0 then
		add("Import web capture", nil, function()
			import_file(ctx, "fixed")
		end)
	end
end

return M
