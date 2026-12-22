--!nonstrict
-- Lane 20, DOM bridge: web captures into editable layers with references back
-- to their elements, comparison with the running page, and agent browser
-- calls relayed to the window that shows the page.
--
-- Service calls: dom_import, dom_sources, dom_compare, dom_reply, dom_status.
-- Agent tools: design_dom_import, design_dom_compare, design_browser.
-- Sources live in kv "dom:<did>" = { captures = { [cid] = meta },
--   layers = { [layer id] = { c, selector, tag, component, text, kind } } }.
local Import = require("../dom_import")
local Compare = require("../dom_compare")

local M = { id = "20-dom" }
M.MAX_TEXT = 48 * 1024 * 1024
M.RELAY_TIMEOUT = 20

local function message_of(e: any): string
	if type(e) == "table" and e.draft_error then
		return tostring(e.draft_error)
	end
	local s = tostring(e)
	return (string.gsub(s, "^[^:]*:%d+: ", ""))
end

-- Dependencies, replaceable by tests.
local function deps_of(d: any?): any
	d = if type(d) == "table" then d else {}
	return {
		Edit = d.Edit or require("../edit"),
		Designs = d.Designs or require("../designs"),
		Images = d.Images or require("../images"),
		Svg = d.Svg or require("../svg"),
		Text = d.Text or require("../text"),
		json = d.json,
		now = d.now or os.time,
	}
end
M.deps_of = deps_of

local function decode_capture(args: any, json: any): (any?, string?)
	local cap = args.capture
	if cap == nil and type(args.text) == "string" then
		if #args.text > M.MAX_TEXT then
			return nil, "The capture is larger than 48 MB: capture a smaller part of the page"
		end
		local text = string.gsub(args.text, "^\239\187\191", "")
		local ok, v = pcall(json.decode, text)
		if not ok then
			return nil, "The capture is not valid JSON"
		end
		cap = v
	end
	if type(cap) ~= "table" or cap.format ~= Import.FORMAT then
		return nil, "Expected a web capture (zeron-dom-capture/1) from the Design Lab browser, extension or capture tool"
	end
	if type(cap.root) ~= "table" then
		return nil, "The capture has no elements"
	end
	return cap
end
M.decode_capture = decode_capture

local function kv_key(did: string): string
	return "dom:" .. did
end

function M.sources(D: any, did: string): any
	local s = D.Designs.kv_get(kv_key(did))
	if type(s) ~= "table" then
		s = {}
	end
	s.captures = if type(s.captures) == "table" then s.captures else {}
	s.layers = if type(s.layers) == "table" then s.layers else {}
	return s
end

local function count_keys(t: any): number
	local n = 0
	for _ in t do
		n += 1
	end
	return n
end

-- Layers that no longer exist lose their sources; captures nobody refers to go.
local function prune(D: any, d: any, s: any)
	local alive = {}
	local function walk(n: any)
		if type(n) ~= "table" then
			return
		end
		if type(n.id) == "string" then
			alive[n.id] = true
		end
		for _, c in (if type(n.children) == "table" then n.children else {}) do
			walk(c)
		end
	end
	for _, n in d.doc.children or {} do
		walk(n)
	end
	local used = {}
	for id, src in s.layers do
		if not alive[id] then
			s.layers[id] = nil
		elseif type(src) == "table" and src.c then
			used[src.c] = true
		end
	end
	for cid in s.captures do
		if not used[cid] then
			s.captures[cid] = nil
		end
	end
end

local function finite_xy(args: any): boolean
	return type(args.x) == "number" and type(args.y) == "number" and args.x == args.x and args.y == args.y
end

-- The capture as layers, inserted into a Frame (target) or onto the board,
-- or as a new Design. One undo step. Returns { did, version, id, layers,
-- warnings, stats, capture } or { error }.
function M.import(d: any?, args: any, chat: string?, tell_changed: any?, deps: any?): any
	local D = deps_of(deps)
	local json = D.json
	local cap, why = decode_capture(args, json)
	if not cap then
		return { error = why }
	end
	local created = false
	if not d then
		local name = if type(args.name) == "string" and string.find(args.name, "%S") then args.name
			elseif type(cap.title) == "string" and cap.title ~= "" then cap.title else "Web capture"
		d = D.Designs.create(name)
		created = true
	end
	local function bad(msg: string): any
		if created then
			pcall(D.Designs.delete, d.did)
		end
		return { error = msg, version = d.version, did = if created then nil else d.did }
	end
	if args.expectedVersion ~= nil and args.expectedVersion ~= d.version then
		return bad("Design changed. Read state and rebase this edit.")
	end
	local okdr, draft = pcall(D.Edit.draft, d)
	if not okdr then
		return bad("Couldn't read the Design: " .. message_of(draft))
	end
	-- why `id` can't take the import, or nil when it can
	local function unfit(id: string): string?
		if string.find(id, "/", 1, true) then
			return `"{id}" is inside an Instance: pick a Frame of your own`
		end
		local f = draft:find(id)
		if not f then
			return `No layer "{id}" in this Design`
		end
		if f.node.type ~= "frame" then
			return `"{tostring(f.node.name or id)}" is a {tostring(f.node.type)}: pick a Frame`
		end
		local p = f
		while p do
			if p.node.locked == true then
				return `"{tostring(f.node.name or id)}" is locked`
			end
			p = if p.parent then draft:find(p.parent.id) else nil
		end
		return nil
	end
	local target = if type(args.target) == "string" and args.target ~= "" then args.target else nil
	if target then
		local why_not = unfit(target)
		if why_not then
			return bad(why_not)
		end
	elseif type(args.prefer) == "string" and args.prefer ~= "" and not unfit(args.prefer) then
		-- the person's selected Frame, when it can take it (otherwise placed on the board)
		target = args.prefer
	end

	-- pictures: stored once each, linked to this Design
	local asset_urls: { [string]: string | false } = {}
	local linked: { { string } } = {}
	local stored_bytes = 0
	local function asset(id: string): string?
		local hit = asset_urls[id]
		if hit ~= nil then
			return if hit then hit else nil
		end
		asset_urls[id] = false
		local a = type(cap.assets) == "table" and cap.assets[id]
		if type(a) ~= "table" or type(a.data) ~= "string" then
			return nil
		end
		local b64 = string.match(a.data, "^data:image/[%w.+-]+;base64,(.+)$")
		if not b64 then
			return nil
		end
		stored_bytes += #b64
		local ok, img = pcall(D.Images.put, b64)
		if not ok or type(img) ~= "table" or type(img.key) ~= "string" then
			return nil
		end
		local url = "media:" .. img.key
		asset_urls[id] = url
		table.insert(linked, { url, img.key })
		return url
	end
	local function svg(markup: string, w: number, h: number): any?
		local doc = D.Svg.fromSvg(markup, {})
		local top = doc and doc.children and doc.children[1]
		if type(top) ~= "table" then
			return nil
		end
		if type(top.children) ~= "table" or #top.children == 0 then
			return nil
		end
		top.clip = true
		return top
	end
	local function family(list: { string }): string?
		for _, f in list do
			if Import.GENERIC[f] then
				return Import.GENERIC[f]
			end
			local _, fell = D.Text.family(f)
			if not fell then
				return f
			end
		end
		return nil
	end
	local mode = if args.mode == "responsive" then "responsive" else "fixed"
	local layer, sources, warnings, stats = Import.convert(cap, { mode = mode, name = args.name, asset = asset, svg = svg, family = family })
	if not layer then
		return bad(warnings[1] or "The capture has nothing to draw")
	end

	-- where it goes: a drop point (board coordinates, from dragging an element
	-- onto the board) inside the target or on the board; else inside the
	-- target at its top left, else right of the board
	local dropped = type(args.drop_x) == "number" and type(args.drop_y) == "number"
		and args.drop_x == args.drop_x and args.drop_y == args.drop_y
		and math.abs(args.drop_x) < 1e7 and math.abs(args.drop_y) < 1e7
	if target then
		local f = draft:find(target)
		layer.x, layer.y = 0, 0
		if dropped then
			-- the target's board position: its own plus every parent's
			local ax, ay, n = 0, 0, f
			while n do
				ax += tonumber(n.node.x) or 0
				ay += tonumber(n.node.y) or 0
				n = if n.parent then draft:find(n.parent.id) else nil
			end
			layer.x, layer.y = math.floor(args.drop_x - ax + 0.5), math.floor(args.drop_y - ay + 0.5)
		end
		if f.node.layout == "horizontal" or f.node.layout == "vertical" then
			layer.absolute = true
		end
	elseif dropped then
		layer.x, layer.y = math.floor(args.drop_x + 0.5), math.floor(args.drop_y + 0.5)
	elseif finite_xy(args) then
		layer.x, layer.y = args.x, args.y
	elseif type(args.beside) == "string" and draft:find(args.beside) and not draft:find(args.beside).parent then
		-- right of the browser layer the page is live in
		local n = draft:find(args.beside).node
		layer.x = (tonumber(n.x) or 0) + (tonumber(n.width) or 0) + 40
		layer.y = tonumber(n.y) or 0
	else
		local right = 0
		for _, n in d.doc.children or {} do
			if type(n.x) == "number" and type(n.width) == "number" then
				right = math.max(right, n.x + n.width + 120)
			end
		end
		layer.x, layer.y = right, 0
	end

	local before = #draft.created
	local okins, id = pcall(draft.insert, draft, target, layer)
	if not okins then
		pcall(D.Designs.rollback, d)
		return bad("The capture couldn't be added: " .. message_of(id))
	end
	local okfin, efin = pcall(draft.finish, draft)
	if not okfin then
		pcall(D.Designs.rollback, d)
		return bad("The capture couldn't be added: " .. message_of(efin))
	end
	for _, link in linked do
		pcall(D.Images.link, d.did, link[1], link[2])
	end
	local label = "Import " .. tostring(layer.name or "web capture")
	local okc, c = pcall(D.Designs.commit, d, label, if chat then "agent" else "you", chat)
	if not okc then
		pcall(D.Designs.rollback, d)
		return bad("The capture couldn't be saved: " .. message_of(c))
	end

	-- layer ids in Insert's order, zipped with the converter's sources
	local s = M.sources(D, d.did)
	local cid = "c" .. tostring(D.now()) .. "-" .. tostring(count_keys(s.captures) + 1)
	s.captures[cid] = Import.meta(cap)
	local made = 0
	for i = before + 1, #draft.created do
		local m = draft.created[i]
		local src = sources[i - before]
		if type(m) == "table" and type(m.id) == "string" and type(src) == "table" then
			s.layers[m.id] = { c = cid, selector = src.selector, tag = src.tag, component = src.component, text = src.text, kind = src.kind }
			made += 1
		end
	end
	prune(D, d, s)
	pcall(D.Designs.kv_set, kv_key(d.did), s)
	if c and type(tell_changed) == "function" then
		pcall(tell_changed, d, c, if chat then "agent" else "you", label, chat, { id })
	end
	for _, w in draft.warnings or {} do
		if #warnings >= 30 then
			break
		end
		if type(w) == "table" and w.message then
			table.insert(warnings, tostring(w.message))
		end
	end
	return {
		did = d.did, name = d.name, version = d.version, id = id, created = created or nil,
		layers = #draft.created - before, linked = made, capture = cid,
		width = layer.width, height = layer.height, stats = stats,
		warnings = if #warnings > 0 then warnings else nil,
	}
end

-- The source of each layer, inherited from the nearest imported ancestor.
function M.lookup(D: any, d: any, ids: { string }): any
	local s = M.sources(D, d.did)
	local out = {}
	local okdr, draft = pcall(D.Edit.draft, d)
	for _, id in ids do
		local src = s.layers[id]
		local own = src ~= nil
		if not src and okdr then
			local f = draft:find(id)
			while f and f.parent and not src do
				src = s.layers[f.parent.id]
				f = draft:find(f.parent.id)
			end
		end
		if type(src) == "table" then
			local cap = s.captures[src.c] or {}
			out[id] = { selector = src.selector, tag = src.tag, component = src.component, text = src.text, kind = src.kind,
				own = own, url = cap.url, title = cap.title, scope = cap.scope, at = cap.at, viewport = cap.viewport }
		end
	end
	return out
end

-- Imported roots (layers with a source whose parent has none).
function M.roots(D: any, d: any): { string }
	local s = M.sources(D, d.did)
	local out = {}
	local function walk(n: any, parent_has: boolean)
		if type(n) ~= "table" then
			return
		end
		local has = type(n.id) == "string" and s.layers[n.id] ~= nil
		if has and not parent_has then
			table.insert(out, n.id)
		end
		for _, c in (if type(n.children) == "table" then n.children else {}) do
			walk(c, has)
		end
	end
	for _, n in d.doc.children or {} do
		walk(n, false)
	end
	return out
end

-- Imported roots with the top-level layer holding each and where it came from.
function M.tops(D: any, d: any): { any }
	local s = M.sources(D, d.did)
	local out = {}
	local function walk(n: any, top: string, parent_has: boolean)
		if type(n) ~= "table" then
			return
		end
		local src = type(n.id) == "string" and s.layers[n.id]
		if src and not parent_has then
			local meta = s.captures[src.c] or {}
			table.insert(out, { id = n.id, top = top, name = n.name, selector = src.selector, url = meta.url, scope = meta.scope, kind = src.kind })
		end
		for _, c in (if type(n.children) == "table" then n.children else {}) do
			walk(c, top, src ~= nil and src ~= false)
		end
	end
	for _, n in d.doc.children or {} do
		walk(n, n.id, false)
	end
	return out
end

-- A screenshot as an image layer that keeps its page, viewport and element.
function M.picture(d: any, args: any, chat: string?, tell_changed: any?, deps: any?): any
	local D = deps_of(deps)
	local b64 = type(args.dataUrl) == "string" and string.match(args.dataUrl, "^data:image/png;base64,(.+)$")
		or (type(args.base64) == "string" and args.base64)
	if not b64 then
		return { error = "Expected a PNG picture" }
	end
	if #b64 > 64 * 1024 * 1024 then
		return { error = "The picture is larger than 48 MB" }
	end
	local ok, img = pcall(D.Images.put, b64)
	if not ok or type(img) ~= "table" or not img.key then
		return { error = "The picture couldn't be stored: " .. message_of(img) }
	end
	local okdr, draft = pcall(D.Edit.draft, d)
	if not okdr then
		return { error = "Couldn't read the Design" }
	end
	local rect = if type(args.rect) == "table" then args.rect else {}
	local w = if type(rect.width) == "number" and rect.width > 0 then rect.width else (img.w or 100)
	local h = if type(rect.height) == "number" and rect.height > 0 then rect.height else (img.h or 100)
	local right = 0
	for _, n in d.doc.children or {} do
		if type(n.x) == "number" and type(n.width) == "number" then
			right = math.max(right, n.x + n.width + 120)
		end
	end
	local url = "media:" .. img.key
	local scope = if args.scope == "element" or args.scope == "page" then args.scope else "viewport"
	local host = type(args.url) == "string" and string.match(args.url, "^%a+://([^/]+)") or nil
	local name = if type(args.name) == "string" and args.name ~= "" then args.name
		else (if host then host .. " " else "") .. (if scope == "element" then "element" elseif scope == "page" then "page" else "view")
	local node = { type = "rectangle", name = string.sub(name, 1, 80), x = right, y = 0, width = w, height = h, fill = { type = "image", url = url, mode = "stretch" } }
	local okins, id = pcall(draft.insert, draft, nil, node)
	if not okins then
		pcall(D.Designs.rollback, d)
		return { error = "The picture couldn't be added: " .. message_of(id) }
	end
	pcall(draft.finish, draft)
	pcall(D.Images.link, d.did, url, img.key)
	local label = "Picture of " .. node.name
	local okc, c = pcall(D.Designs.commit, d, label, if chat then "agent" else "you", chat)
	if not okc then
		pcall(D.Designs.rollback, d)
		return { error = "The picture couldn't be saved: " .. message_of(c) }
	end
	local s = M.sources(D, d.did)
	local cid = "p" .. tostring(D.now()) .. "-" .. tostring(count_keys(s.captures) + 1)
	s.captures[cid] = Import.meta({ url = args.url, title = args.title, scope = scope, capturedAt = args.at, viewport = args.viewport, origin = rect })
	s.layers[id] = { c = cid, selector = if type(args.selector) == "string" then args.selector else nil, kind = "picture" }
	prune(D, d, s)
	pcall(D.Designs.kv_set, kv_key(d.did), s)
	if c and type(tell_changed) == "function" then
		pcall(tell_changed, d, c, if chat then "agent" else "you", label, chat, { id })
	end
	return { did = d.did, version = d.version, id = id, width = w, height = h, url = url }
end

function M.compare(D: any, d: any, args: any): any
	local cap, why = decode_capture(args, D.json)
	if not cap then
		return { error = why }
	end
	local s = M.sources(D, d.did)
	local okdr, draft = pcall(D.Edit.draft, d)
	if not okdr then
		return { error = "Couldn't read the Design" }
	end
	local ids = if type(args.id) == "string" then { args.id } else M.roots(D, d)
	if #ids == 0 then
		return { error = "This Design has no imported web layers: import a capture first" }
	end
	local reports = {}
	for _, id in ids do
		local f = draft:find(id)
		if f then
			local r = Compare.compare(f.node, s.layers, cap, { tolerance = args.tolerance })
			r.id = id
			r.name = f.node.name
			local src = s.layers[id]
			local meta = src and s.captures[src.c]
			r.url = meta and meta.url
			table.insert(reports, r)
		end
	end
	return { did = d.did, version = d.version, live = Import.meta(cap), reports = reports }
end

-- Agent browser calls go to the window that shows the page (tab/dom_session),
-- which applies the person's agent-control setting, and wait for its reply.
local READS = { ping = true, inspect = true, query = true, capture = true, screenshot = true, measure = true, verify = true, responsive = true, select = true, clear = true, overlay = true }
local WRITES = { act = true }
M.READS, M.WRITES = READS, WRITES

function M.install(env: any)
	local z, serve, emit, held, exclusive, tell_changed = env.zeron, env.serve, env.emit, env.held, env.exclusive, env.tell_changed
	local D = if type(env.deps) == "table" then env.deps else deps_of({ json = z.json })
	local pending: { [string]: any } = {}
	local seq = 0
	local windows: { [string]: any } = {}
	local closed: { [string]: string } = {} -- windows presenting their browser, and why

	local function import(args: any, chat: string?): any
		if type(args.did) == "string" and args.did ~= "" then
			return exclusive(args.did, function()
				return M.import(held(args.did), args, chat, tell_changed, D)
			end)
		end
		local r = M.import(nil, args, chat, tell_changed, D)
		if r.did then
			emit("designs", {})
		end
		return r
	end
	serve("dom_import", function(args)
		return import(args, nil)
	end, true)
	serve("dom_sources", function(args)
		local d = held(args.did)
		local ids = if type(args.ids) == "table" then args.ids else {}
		return { did = d.did, sources = M.lookup(D, d, ids), roots = M.roots(D, d), tops = M.tops(D, d) }
	end, true)
	serve("dom_picture", function(args)
		return exclusive(args.did, function()
			return M.picture(held(args.did), args, nil, tell_changed, D)
		end)
	end, true)
	serve("dom_compare", function(args)
		return M.compare(D, held(args.did), args)
	end, true)

	-- windows that can answer (a page open with the bridge); they say so
	serve("dom_status", function(args)
		if type(args.window) == "string" then
			if args.open then
				windows[args.window] = { url = args.url, title = args.title, agents = args.agents == true, at = os.clock() }
				closed[args.window] = nil
			else
				windows[args.window] = nil
				-- a browser being presented: say so, and end what agents are waiting on
				closed[args.window] = if type(args.closed) == "string" then string.sub(args.closed, 1, 200) else nil
				if closed[args.window] then
					for _, p in pending do
						if not p.done then
							p.result = { error = closed[args.window] }
							p.done = true
						end
					end
				end
			end
		end
		local list = {}
		for id, w in windows do
			table.insert(list, { window = id, url = w.url, title = w.title, agents = w.agents })
		end
		return { windows = list }
	end, true)
	serve("dom_reply", function(args)
		local p = type(args.id) == "string" and pending[args.id]
		if p and not p.done then -- (an answer after the browser closed to agents is dropped)
			p.result = if type(args.result) == "table" then args.result else { error = "No result" }
			p.done = true
		end
		return { ok = p ~= nil }
	end, true)

	local function relay(call: any, chat: string?, timeout: number?): any
		if next(windows) == nil then
			local _, why = next(closed)
			return { error = why or "No live browser in Design Lab. Ask the person to select a browser layer and choose Go live." }
		end
		seq += 1
		local id = "r" .. tostring(seq)
		local p = { done = false }
		pending[id] = p
		emit("dom_request", { id = id, call = call, chat = chat })
		local limit = math.clamp(tonumber(timeout) or M.RELAY_TIMEOUT, 1, 120)
		local waited = 0
		while not p.done and waited < limit do
			z.sleep(0.05):await()
			waited += 0.05
		end
		pending[id] = nil
		if not p.done then
			return { error = "The browser did not answer in time" }
		end
		return p.result
	end
	M.relay = relay

	z.tool({ name = "design_dom_import", run = function(args, call)
		return import(args, call and call.chat)
	end })
	z.tool({ name = "design_dom_compare", run = function(args, call)
		if type(args.did) ~= "string" then
			return { error = "Pass did" }
		end
		if args.text == nil and args.capture == nil then
			-- capture the open page now
			local cap = relay({ fn = "capture", scope = "page", images = false }, call and call.chat, 60)
			if type(cap) ~= "table" or cap.error then
				return cap
			end
			args.capture = cap
		end
		return M.compare(D, held(args.did), args)
	end })
	z.tool({ name = "design_browser", run = function(args, call)
		local chat = call and call.chat
		local action = if type(args.action) == "string" then args.action else "ping"
		local c: any = { fn = action }
		for _, k in { "ref", "selector", "text", "x", "y", "scope", "key", "dx", "dy", "value", "replace", "role", "limit", "widths", "expect", "tolerance", "mode", "opacity", "maxNodes" } do
			if args[k] ~= nil then
				c[k] = args[k]
			end
		end
		if type(args.expect) == "string" then
			local ok, v = pcall(z.json.decode, args.expect)
			c.expect = if ok then v else nil
		end
		if action == "import" then
			c.fn = "capture"
			local cap = relay(c, chat, 90)
			if type(cap) ~= "table" or cap.error then
				return cap
			end
			return import({ capture = cap, did = args.did, target = args.target, expectedVersion = args.expectedVersion, mode = args.mode, name = args.name }, chat)
		end
		if action == "click" or action == "type" or action == "scroll" or action == "hover" or action == "press" or action == "focus" then
			c.fn = "act"
			c.action = action
		end
		if (not READS[c.fn] and not WRITES[c.fn]) or (c.fn == "act" and not c.action) then
			return { error = "Unknown action. Use ping, inspect, query, capture, import, screenshot, measure, verify, responsive, click, type, scroll, hover, press, focus" }
		end
		if c.fn == "measure" then
			c.a = { selector = args.selector, ref = args.ref }
			c.b = { selector = args.to }
		end
		local r = relay(c, chat, if c.fn == "capture" or c.fn == "responsive" or c.fn == "screenshot" then 60 else nil)
		if c.fn == "screenshot" and type(r) == "table" and type(r.dataUrl) == "string" then
			local b64 = string.match(r.dataUrl, "^data:image/png;base64,(.+)$")
			r.dataUrl = nil
			if b64 then
				r.imageContent = { { type = "image", data = b64, mimeType = "image/png" } }
			end
		end
		if c.fn == "capture" and type(r) == "table" and r.assets then
			-- pictures stay in the page; the agent gets structure and styles
			local n = 0
			for _ in r.assets do
				n += 1
			end
			r.assets = nil
			r.pictures = n
		end
		return r
	end })
end

return M
