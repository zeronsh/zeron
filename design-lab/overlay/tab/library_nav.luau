--!nonstrict
-- Lane 14: per-editor targets for the Libraries tab. Every Design tab of a
-- window shares the plugin's one VM, and init.luau keeps one source per
-- Design, so two tabs on the same Design share the exact same source
-- object. Window state (the open dialog, Libraries or Variables, which
-- tab "Go to component" opens) therefore belongs to a mounted editor, not
-- to a source: each Shell mount registers here under a stable local key
-- ("e1", "e2"...) and gets an editor view of the shared source that
-- carries that key. States hold plain data keyed by editor key only (no
-- host handle, no source); the document state stays on the shared source.
--
--   Nav.use(ui)                               states (tests pass a mock)
--   Nav.mount(source, open_tab, ctx) -> key, stop   one Shell mount
--   Nav.editor(key) / Nav.for_ctx(ctx, source)  the editor's view of source
--   Nav.claim(comp_nav)                       lane 13's Go to component
--   Nav.show(x, view)                         open that editor's Libraries tab
--   Nav.dialog_* / Nav.view_*                 per editor plain-data state
-- `x` is an editor view, an editor key, an extension ctx, or a bare source
-- (then the editor of that source used last, else the newest).

local M = {}

local ui: any = nil
local dialogs: any = nil -- { [editor key] = dialog data }
local views: any = nil -- { [editor key] = "libraries" | "variables" }

-- key -> { key, source, open_tab, ctx, view, at, release? }
local editors: { [string]: any } = {}
local of_ctx: { [any]: string } = setmetatable({}, { __mode = "k" }) :: any
local made = 0
local tick = 0
-- the editor a comp_nav.go in progress started in (an older 13 calls
-- on_linked inside it with the main id only)
local going: any = nil
local wrapped = setmetatable({}, { __mode = "k" })
local nav: any = nil

function M.use(u: any)
	ui = u
	dialogs = u.state("p14.libraries.dialogs", {})
	views = u.state("p14.libraries.views", {})
	editors = {}
	of_ctx = setmetatable({}, { __mode = "k" }) :: any
	going = nil
	nav = nil
end

local function ensure()
	if not ui then
		M.use(require("./pointer").ui)
	end
end

local function alive(e: any): boolean
	return e ~= nil and not e.gone and not (type(e.source) == "table" and rawget(e.source, "lib_closed"))
end

local function touch(e: any)
	tick += 1
	e.at = tick
end

local function real(x: any): any
	if type(x) == "table" then
		local s = rawget(x, "lib_source")
		if s ~= nil then
			return s
		end
	end
	return x
end

-- The editor `x` stands for (see the header), or nil.
function M.find(x: any): any?
	if type(x) == "string" then
		local e = editors[x]
		return if alive(e) then e else nil
	end
	if type(x) ~= "table" then
		return nil
	end
	local k = rawget(x, "lib_editor")
	if type(k) == "string" then
		local e = editors[k]
		return if alive(e) then e else nil
	end
	k = of_ctx[x]
	if k then
		local e = editors[k]
		return if alive(e) then e else nil
	end
	local best = nil
	for _, e in editors do
		if e.source == x and alive(e) and (best == nil or e.at > best.at) then
			best = e
		end
	end
	return best
end

-- The state key for `x`: its editor's, else one per Design (no editor
-- mounted: tests, the agent), never a handle.
function M.key(x: any): string
	local e = M.find(x)
	if e then
		return e.key
	end
	local s = real(x)
	if type(s) == "table" and type(s.did) == "string" then
		return "d:" .. s.did
	end
	return "none"
end

local function with(state: any, k: string, v: any)
	local now = state:peek() or {}
	local out = {}
	for key, val in now do
		out[key] = val
	end
	out[k] = v
	state:set(out)
end

-- The editor's view of the shared source: reads and writes go to the
-- source; it only carries the editor key.
local function view_of(e: any): any
	if not e.view then
		e.view = setmetatable({ lib_editor = e.key, lib_source = e.source }, {
			__index = e.source,
			__newindex = e.source,
		})
	end
	return e.view
end

function M.editor(key: string): any?
	local e = editors[key]
	return if e then view_of(e) else nil
end

-- The editor view for an extension ctx (one per Shell mount; mounted
-- here when its Dialogs has not run yet), else the source.
function M.for_ctx(ctx: any, source: any?): any
	local s = source or (if type(ctx) == "table" then ctx.source else nil)
	if type(ctx) ~= "table" then
		return s
	end
	local k = of_ctx[ctx]
	if not (k and alive(editors[k])) then
		if s == nil or (type(s) == "table" and rawget(real(s), "lib_closed")) then
			return s
		end
		k = M.mount(s, nil, ctx)
	end
	local e = editors[k]
	touch(e)
	return view_of(e)
end

-- lane 13: Nav.claim_linked(key, fn) -> release. From 889cc971a (it has
-- Nav.forget) the key may be the editor (the shell's ext_ctx): 13 calls
-- that editor's own claim, so it opens this editor. Before, or without a
-- ctx, the key is the source, whose newest claim may be another editor's:
-- that handler routes by the origin instead.
local function bind(e: any)
	if e.release or not nav or type(nav.claim_linked) ~= "function" then
		return
	end
	if type(e.ctx) == "table" and type(nav.forget) == "function" then
		e.release = nav.claim_linked(e.ctx, function(_main: string, _origin: any)
			M.show(e.key, "libraries")
		end)
	else
		e.release = nav.claim_linked(e.source, function(main: string, origin: any)
			M.route(main, origin or e.key)
		end)
	end
end

-- One editor per ctx: mounting again with the same ctx (the Tab before
-- or after the Dialogs of one Shell) reuses it and fills open_tab.
local stops: { [string]: () -> () } = {}

function M.mount(source: any, open_tab: (() -> ())?, ctx: any?): (string, () -> ())
	ensure()
	local had = if type(ctx) == "table" then of_ctx[ctx] else nil
	if had and alive(editors[had]) then
		local e = editors[had]
		if open_tab then
			e.open_tab = open_tab
		end
		return had, stops[had]
	end
	made += 1
	local key = `e{made}`
	local e = { key = key, source = real(source), open_tab = open_tab, ctx = ctx, at = 0 }
	touch(e)
	editors[key] = e
	if type(ctx) == "table" then
		of_ctx[ctx] = key
	end
	bind(e)
	local function stop()
		if e.gone then
			return
		end
		e.gone = true
		stops[key] = nil
		if e.release then
			e.release()
			e.release = nil
		end
		editors[key] = nil
		if type(ctx) == "table" and of_ctx[ctx] == key then
			of_ctx[ctx] = nil
		end
		if (dialogs:peek() or {})[key] ~= nil then
			with(dialogs, key, nil)
		end
		if (views:peek() or {})[key] ~= nil then
			with(views, key, nil)
		end
	end
	stops[key] = stop
	return key, stop
end

function M.count(source: any?): number
	local n = 0
	for _, e in editors do
		if alive(e) and (source == nil or e.source == real(source)) then
			n += 1
		end
	end
	return n
end

-- The person used this editor (its panel, menu, inspector, palette).
function M.touch(x: any)
	local e = M.find(x)
	if e then
		touch(e)
	end
end

-- ── view ────────────────────────────────────────────────────────────────

function M.view_get(x: any): string
	ensure()
	return (views:get() or {})[M.key(x)] or "libraries"
end

function M.view_set(x: any, v: string)
	ensure()
	local k = M.key(x)
	if (views:peek() or {})[k] ~= v then
		with(views, k, v)
	end
end

-- Open this editor's left panel on its Libraries tab. Nothing for a
-- closed or unknown editor.
function M.show(x: any, view: string?): boolean
	ensure()
	local e = M.find(x)
	if not e then
		return false
	end
	touch(e)
	if view then
		M.view_set(e.key, if view == "variables" then "variables" else "libraries")
	end
	if e.open_tab then
		e.open_tab()
	end
	return true
end

-- ── dialogs ─────────────────────────────────────────────────────────────

function M.dialog_get(x: any): any?
	ensure()
	return (dialogs:get() or {})[M.key(x)]
end

function M.dialog_peek(x: any): any?
	ensure()
	return (dialogs:peek() or {})[M.key(x)]
end

function M.dialog_set(x: any, data: any)
	ensure()
	local e = M.find(x)
	if e then
		touch(e)
	end
	with(dialogs, M.key(x), data)
end

function M.dialog_close(x: any)
	ensure()
	local k = M.key(x)
	if (dialogs:peek() or {})[k] ~= nil then
		with(dialogs, k, nil)
	end
end

-- Close whichever editor shows dialog n (its buttons know only n).
function M.dialog_close_n(n: number)
	ensure()
	for k, d in dialogs:peek() or {} do
		if type(d) == "table" and d.n == n then
			with(dialogs, k, nil)
			return
		end
	end
end

-- ── lane 13 ─────────────────────────────────────────────────────────────

-- The editor a library Instance's "Go to component" started in:
-- origin.editor (a key or ctx), origin.ctx, an editor whose ctx.api is
-- origin.api, an editor view or key, the go in progress, then the editor
-- of origin.source used last, then the only open editor. Nothing opens
-- rather than another editor.
local function origin_editor(origin: any): any?
	if type(origin) == "string" then
		return M.find(origin)
	end
	if type(origin) ~= "table" then
		return nil
	end
	if rawget(origin, "lib_editor") then
		return M.find(origin)
	end
	if origin.editor ~= nil then
		local e = M.find(origin.editor)
		if e then
			return e
		end
	end
	if origin.ctx ~= nil then
		local e = M.find(origin.ctx)
		if e then
			return e
		end
	end
	if origin.api ~= nil then
		for _, e in editors do
			if alive(e) and type(e.ctx) == "table" and e.ctx.api == origin.api then
				return e
			end
		end
	end
	return nil
end

function M.route(main_id: string, origin: any?): boolean
	local e = origin_editor(origin) or origin_editor(going)
	if not e then
		local s = if type(origin) == "table" then (if type(origin.source) == "table" then origin.source else origin) else nil
		if s == nil and type(going) == "table" then
			s = going
		end
		if s ~= nil then
			e = M.find(real(s))
		end
	end
	if not e and origin == nil and going == nil then
		local only = nil
		for _, x in editors do
			if alive(x) then
				if only then
					return false
				end
				only = x
			end
		end
		e = only
	end
	if e then
		return M.show(e.key, "libraries")
	end
	-- (an older shell or a test with no editor mounted at all)
	if M.count() == 0 and M.legacy then
		return M.legacy(main_id, origin)
	end
	return false
end

-- Set by tab/libraries.luau: its window-wide open_tab of before, used
-- only while no editor is mounted.
M.legacy = nil :: ((string, any) -> boolean)?

function M.claim(Nav: any)
	ensure()
	if type(Nav) ~= "table" then
		return
	end
	nav = Nav
	Nav.on_linked = M.route
	for _, e in editors do
		if alive(e) then
			bind(e)
		end
	end
	if wrapped[Nav] or type(Nav.claim_linked) == "function" then
		return
	end
	wrapped[Nav] = true
	local go = Nav.go
	if type(go) == "function" then
		Nav.go = function(source: any, ...: any): ...any
			local before = going
			going = source
			local r = table.pack(pcall(go, source, ...))
			going = before
			if not r[1] then
				error(r[2], 0)
			end
			return table.unpack(r, 2, r.n)
		end
	end
end

M.state = function()
	return dialogs
end

return M
