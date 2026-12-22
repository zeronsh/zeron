--!nonstrict
-- Go to main component and back (lane 13, audit 087/088): each jump to a
-- main component remembers the layer it left, per design, across boards
-- and pages; "Back to instance" returns there. Window-only state (a
-- session's navigation, as in the file format): not saved, not undone.
--
--   Nav.go(source, from_id, main_id, select, via?)  remember from_id, show main_id
--   Nav.back(source, select, via?)                  the last remembered layer
--   Nav.peek(key) / Nav.size(key) / Nav.clear(key?)  key: a did, or an editor
-- Every Design tab shares the window's one plugin VM, and two tabs showing
-- one Design share its source (init.luau caches sources by did), so neither
-- a module global nor the source may stand for "the" tab. `via` says where
-- the jump started:
--   an editor: the mounted editor's own table (the shell's ext_ctx, the
--     same table the extensions get as ctx), with `.api` its canvas. The
--     editor keeps its own back stack, gets its own library handler, and
--     after Nav.forget(editor) (the shell, as the editor goes) a callback
--     that arrives late does nothing;
--   a function: a canvas getter (no editor of its own);
--   nil: the canvas bound to the source (Nav.bind), else Nav.api.
-- A library main (lane 14) goes to, in order:
--   Nav.claim_linked(editor, fn(main_id, origin)) -> release()   that editor's
--   Nav.claim_linked(source, fn(main_id, origin)) -> release()   that Design's (newest)
--   Nav.on_linked(main_id, origin)                               window-wide
-- origin = { source, api, from, editor }: where the jump started.
-- `Nav.service` (tests replace it) answers lane 02's `locate` / `page_view`.

local M = {}

M.MAX = 32
local stacks: { [string]: { any } } = {}
local ed_stacks: { [any]: { any } } = setmetatable({}, { __mode = "k" }) :: any
local listeners: { (any) -> () } = {}
local closed: { [any]: boolean } = setmetatable({}, { __mode = "k" }) :: any

M.api = nil :: (() -> any)?
M.service = nil :: any

local function changed(did: any)
	for _, f in listeners do
		pcall(f, did)
	end
end

-- f(key): a did, or an editor (its own stack)
function M.on_change(f: (any) -> ()): () -> ()
	table.insert(listeners, f)
	return function()
		local i = table.find(listeners, f)
		if i then
			table.remove(listeners, i)
		end
	end
end

local function store(key: any): { [any]: { any } }
	return if type(key) == "table" then ed_stacks else stacks :: any
end

local function stack(key: any): { any }
	local t = store(key)
	local s = t[key]
	if not s then
		s = {}
		t[key] = s
	end
	return s
end

function M.push(key: any, entry: any)
	if type(key) == "table" and entry == nil then
		-- (lane 02's page_nav pushes one entry carrying its did)
		entry = key
		key = entry.did
	end
	if (type(key) ~= "string" and type(key) ~= "table") or type(entry) ~= "table" or type(entry.id) ~= "string" then
		return -- (nothing to come back to: a page switched with nothing selected)
	end
	local s = stack(key)
	local top = s[#s]
	if top and top.id == entry.id then
		top.to = entry.to
	else
		table.insert(s, entry)
		while #s > M.MAX do
			table.remove(s, 1)
		end
	end
	changed(key)
end

function M.peek(key: any): any?
	local s = store(key)[key]
	return s and s[#s]
end

function M.size(key: any): number
	local s = store(key)[key]
	return if s then #s else 0
end

function M.pop(key: any): any?
	local s = store(key)[key]
	if not s or #s == 0 then
		return nil
	end
	local e = table.remove(s)
	changed(key)
	return e
end

function M.clear(key: any?)
	if key ~= nil then
		store(key)[key] = nil
		changed(key)
	else
		stacks = {}
		table.clear(ed_stacks)
	end
end

-- The id a library Component has (lane 14 namespaces them "<prefix>:<id>").
function M.is_linked(id: string): boolean
	return string.find(id, ":", 1, true) ~= nil
end

-- The plugin's service (Guard wraps handlers so their errors read well).
-- Tests set M.service; nil when the tab runs without Zeron.
local live: any = nil
local function svc(): any
	if M.service then
		return M.service
	end
	if live == nil then
		local ok, s = pcall(function()
			local Guard = require("./guard")
			return Guard.service(require("../zeron")("design-lab").service())
		end)
		live = if ok then s else false
	end
	return live or nil
end
M.svc = svc

-- Lane 02's page navigation in the tab, when the pages lane is there.
local page_nav_mod: any = nil
local function page_nav(): any
	if page_nav_mod == nil then
		local ok, m = pcall(function()
			return require("./page_nav")
		end)
		page_nav_mod = if ok and type(m) == "table" and type(m.reveal) == "function" then m else false
	end
	return page_nav_mod or nil
end
M._set_page_nav = function(m: any)
	page_nav_mod = if m == nil then nil else m
end

-- Shows `id`: lane 02 switches to its page, waits for it on the board,
-- selects it and fits its Screen at most 100%. Without pages: select it and
-- fit it, again at most 100% (never the canvas's maximum zoom).
-- The canvases showing a source, the newest bound last (two tabs can show one Design). A canvas
-- leads to its source, the weak key here, and Luau never frees such a pair: `forget` takes an
-- editor's own canvas out, or a closed Design would stay in memory whole.
local apis: { [any]: { () -> any } } = setmetatable({}, { __mode = "k" }) :: any
local function unbind(source: any, api: any)
	local list = if type(source) == "table" then apis[source] else nil
	local i = list and table.find(list, api)
	if i then
		table.remove(list :: any, i)
		if #(list :: any) == 0 then
			apis[source] = nil
		end
	end
end
-- `editor`, when the canvas is one's: a closed one binds nothing any more.
function M.bind(source: any, api: (() -> any)?, editor: any?)
	if type(source) ~= "table" or (editor ~= nil and closed[editor]) then
		return
	end
	if not api then
		apis[source] = nil
		return
	end
	local list = apis[source]
	if list and list[#list] == api then
		return
	end
	unbind(source, api)
	list = apis[source] or {}
	apis[source] = list
	table.insert(list, api)
end

-- `via` (see the top) as (editor?, canvas getter?)
local function resolve(source: any, via: any): (any?, (() -> any)?)
	local editor = if type(via) == "table" then via else nil
	local api = if editor then editor.api elseif type(via) == "function" then via else nil
	local bound = if type(source) == "table" then apis[source] else nil
	api = api or (bound and bound[#bound]) or M.api
	if editor and api then
		-- (a forgotten editor's canvas is gone: late callbacks find none)
		local inner = api
		api = function(): any
			if closed[editor] then
				return nil
			end
			return inner()
		end
	end
	return editor, api
end
function M.api_for(source: any, via: any): (() -> any)?
	local _, api = resolve(source, via)
	return api
end

-- The editor went (its tab closed): its stack, claims and canvas go, and
-- anything still on its way to it does nothing.
local claims: { [any]: { (string, any) -> () } } = setmetatable({}, { __mode = "k" }) :: any
function M.forget(editor: any)
	if type(editor) ~= "table" then
		return
	end
	closed[editor] = true
	ed_stacks[editor] = nil
	claims[editor] = nil
	unbind(editor.source, editor.api)
	changed(editor)
end
function M.is_open(editor: any): boolean
	return type(editor) == "table" and not closed[editor]
end

function M.reveal(source: any, id: string, select: (ids: { string }) -> (), via: any)
	local editor, get = resolve(source, via)
	if editor and closed[editor] then
		return
	end
	local pn = page_nav()
	if pn and source.page_source and get then
		if pcall(pn.reveal, source, get, id) then
			return
		end
	end
	select({ id })
	local api = get and get()
	if api then
		if api.zoom_to_node then
			pcall(api.zoom_to_node, id)
		elseif api.zoom_to_selection then
			pcall(api.zoom_to_selection)
		end
	end
end

-- (set by the extension: a library's main component lives in a hidden
-- root of lane 14; the extension says where instead of selecting it)
M.on_linked = nil :: ((main_id: string, origin: any?) -> ())?

-- by editor, or by source (two tabs can show one Design): newest last
function M.claim_linked(key: any, fn: (main_id: string, origin: any) -> ()): () -> ()
	if type(key) ~= "table" or closed[key] then
		return function() end
	end
	local list = claims[key] or {}
	claims[key] = list
	table.insert(list, fn)
	return function()
		local l = claims[key]
		local i = l and table.find(l, fn)
		if i then
			table.remove(l, i)
		end
	end
end

local function newest(key: any): ((string, any) -> ())?
	local l = if type(key) == "table" then claims[key] else nil
	return l and l[#l]
end

-- How many steps Back has for this editor (its own, then the Design's).
function M.depth(source: any, via: any): number
	local editor = if type(via) == "table" then via else nil
	local did = if type(source) == "table" then source.did else nil
	return (if editor then M.size(editor) else 0) + (if type(did) == "string" then M.size(did) else 0)
end

function M.go(source: any, from_id: string, main_id: string, select: (ids: { string }) -> (), via: any): boolean
	local editor, api = resolve(source, via)
	if editor and closed[editor] then
		return false
	end
	if M.is_linked(main_id) then
		local origin = { source = source, api = api, from = from_id, editor = editor }
		local fn = (if editor then newest(editor) else nil) or newest(source)
		if fn then
			fn(main_id, origin)
		elseif M.on_linked then
			M.on_linked(main_id, origin)
		end
		return false
	end
	if type(source.did) ~= "string" then
		select({ main_id })
		return true
	end
	M.push(editor or source.did, { id = from_id, to = main_id })
	M.reveal(source, main_id, select, via)
	return true
end

function M.back(source: any, select: (ids: { string }) -> (), via: any): any?
	if type(source.did) ~= "string" then
		return nil
	end
	local editor = if type(via) == "table" then via else nil
	if editor and closed[editor] then
		return nil
	end
	local e = (if editor then M.pop(editor) else nil) or M.pop(source.did)
	if e then
		M.reveal(source, e.id, select, via)
	end
	return e
end

return M
