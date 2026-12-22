--!nonstrict
-- Lane 24: agent presence on the board, and the state the agent desk and
-- the canvas share (one module, so named states are the same everywhere).
--
--   cursors     a pointer and a label (name, model) at each active worker's
--               latest layer, in the worker's colour, sized S/M/L
--   progress    a badge on each frame a worker leases: name, done/total,
--               state, with a thin progress bar
--   hover       a highlight round a layer a ref or chip points at (hover
--               never moves the camera or changes the selection)
--   reveal      a click: lane 02's `reveal` call (page switch + fit) when
--               the service has it, else select and zoom here
--   follow      the camera follows one worker's newest change
local ui = require("./pointer").ui
local Kit = require("./kit")
local Look = require("./look")
local Guard = require("./guard")
local Runs = require("../engine/agent_runs")

local M = {}
M.Runs = Runs

-- did → { runs, prefs, usage, total, leases, can_start, undo, version }
M.data = ui.state("lab.agents.data", {} :: any)
-- did → true while the desk is open
M.open = ui.state("lab.agents.open", {} :: any)
-- did → { chip }
M.chips = ui.state("lab.agents.chips", {} :: any)
-- { did, id } or nil: a highlight only
M.hover = ui.state("lab.agents.hover", nil :: any)
-- { did, id, n } a reveal request
M.reveal_req = ui.state("lab.agents.reveal", nil :: any)
-- did → chat followed
M.follow = ui.state("lab.agents.follow", {} :: any)
-- did → { name, n }: the Design editors built in this window now (every
-- Design tab shares this plugin; a tab the panel isn't showing isn't built)
M.editors = ui.state("lab.agents.editors", {} :: any)

local z = nil
local function zeron(): any
	if not z then
		z = require("../zeron")("design-lab")
	end
	return z
end
M._set_zeron = function(v: any)
	z = v
end

local services = {}
local function service(): any
	if not services.s then
		services.s = Guard.service(zeron().service())
	end
	return services.s
end
M.service = service

local listening: { [string]: boolean } = {}
local loading: { [string]: boolean } = {}

local rewatch: () -> ()
local function put(state: any, key: string, value: any)
	local t = table.clone(state:peek() or {})
	t[key] = value
	state:set(t)
	if state == M.chips and rewatch then
		rewatch()
	end
end
M.put = put

-- Fetches a board's runs now (and listens for changes once per board).
function M.load(did: string)
	if not did or loading[did] then
		return
	end
	loading[did] = true
	service():call("agent_runs", { did = did }):after(function(r: any)
		loading[did] = nil
		if type(r) == "table" then
			put(M.data, did, Runs.plain(r))
		end
	end, function(err: any)
		loading[did] = nil
		print("agent runs: " .. tostring(err))
	end)
	if not listening[did] then
		listening[did] = true
		service():on("agent_runs", function(e: any)
			if type(e) == "table" and e.did == did then
				M.load(did)
			end
		end)
	end
end

-- A call that reloads the board after, with a toast on failure.
function M.call(name: string, args: any, done: ((any) -> ())?, toast: ((string, string?) -> ())?)
	service():call(name, args):after(function(r: any)
		if type(r) == "table" and r.error and toast then
			toast(tostring(r.error))
		end
		if args.did then
			M.load(args.did)
		end
		if done then
			done(r)
		end
	end, function(err: any)
		local msg = tostring(err)
		msg = string.gsub(msg, "^[%a_]+: ", "")
		if toast then
			toast(msg)
		else
			print("agent runs: " .. msg)
		end
	end)
end

function M.prefs(did: string): any
	local d = (M.data:get() or {})[did]
	local p = d and d.prefs or {}
	return {
		cursors = p.cursors ~= false, labels = p.labels ~= false, size = p.size or "m",
		hidden = p.hidden or {}, where = p.where, defaults = p.defaults,
	}
end

function M.set_prefs(did: string, p: any)
	local d = (M.data:peek() or {})[did]
	if d then
		-- shown at once; the service's event confirms it
		local c = table.clone(d)
		local prefs = table.clone(d.prefs or {})
		for k, v in p do
			prefs[k] = v
		end
		c.prefs = prefs
		put(M.data, did, c)
	end
	M.call("agent_runs_prefs", { did = did, prefs = p })
end

function M.reveal(did: string, id: string)
	local r = M.reveal_req:peek()
	M.reveal_req:set({ did = did, id = id, n = (r and r.n or 0) + 1 })
end

-- other shown Designs --
-- Every Design editor built in this window (the panel builds a pane's shown
-- tab only), one entry per live instance; a source is let go on cleanup.

local inst: { [string]: { any } } = {}
local function opened(c: any): boolean
	return (c.kind == "tab" or c.kind == "editor") and c.did ~= nil
end
M.opened = opened

local function newest(did: string): any?
	local l = inst[did]
	return l and l[#l]
end
local function alive(me: any): boolean
	return me ~= nil and table.find(inst[me.did] or {}, me) ~= nil
end

local function sync(did: string)
	local me = newest(did)
	put(M.editors, did, if me then { name = me.source.name or "Design", n = #inst[did] } else nil)
end

local seq = 0
local function next_seq(): number
	seq += 1
	return seq
end

-- Counts an editor in while the calling component is built.
function M.track(source: any)
	local did = source.did
	local me = { did = did, source = source, n = next_seq() }
	inst[did] = inst[did] or {}
	table.insert(inst[did], me)
	sync(did)
	ui.on_cleanup(function()
		local l = inst[did] or {}
		local i = table.find(l, me)
		if i then
			table.remove(l, i)
		end
		if #l == 0 then
			inst[did] = nil
		end
		sync(did)
	end)
end

-- The other Designs shown here: { { did, name } } by name.
function M.others(did: string): { any }
	local out = {}
	for d, e in M.editors:get() or {} do
		if d ~= did then
			table.insert(out, { did = d, name = e.name })
		end
	end
	table.sort(out, function(a, b)
		return a.name .. a.did < b.name .. b.did
	end)
	return out
end

local latest: { [string]: number } = {}
local function pick_key(did: string, kind: string, other: string): string
	return `{did}|{if kind == "editor" then "editor" else "tab"}|{other}`
end

-- The menu (or other caller) a pick belongs to: alive until the component
-- it is made in is cleaned up. One per menu, so two editors of one Design,
-- even on one shared source, never answer for each other.
function M.owner(did: string): any
	local o = { did = did, live = true }
	ui.on_cleanup(function()
		o.live = false
	end)
	return o
end

-- On a click: another shown Design ("tab") or the layers selected in its
-- editor ("editor"), the selection as it is now (at most 12), located once.
-- done(error?, note?). Only the newest pick per target counts (an empty or
-- refused one too, and removing that chip cancels it); a reply attaches
-- only while `owner` (P.owner, the asking menu) and the editor read from
-- are still there. Once its owner is gone a pick says nothing.
function M.attach_open(did: string, kind: string, other: string, done: (string?, string?) -> (), owner: any)
	if not owner or not owner.live or owner.did ~= did then
		return
	end
	local key, mine = pick_key(did, kind, other), next_seq()
	latest[key] = mine
	local src = newest(other)
	local gone = "That Design is no longer shown"
	if not src or other == did then
		return done(gone)
	end
	local name = src.source.name or "Design"
	local ids = if kind == "editor" then table.clone(src.source.selection:peek() or {}) else {}
	local total = #ids
	if kind == "editor" and total == 0 then
		return done(`Nothing selected in {name}`)
	end
	if total > Runs.MAX_CHIPS then
		ids = table.move(ids, 1, Runs.MAX_CHIPS, 1, {})
	end
	service():call("agent_runs_locate", { did = other, ids = ids }):after(function(r: any)
		if latest[key] ~= mine or not owner.live then
			return
		elseif not alive(src) then
			return done(gone)
		end
		local nodes = {}
		for _, id in ids do
			local i = type(r) == "table" and type(r.nodes) == "table" and r.nodes[id]
			if type(i) == "table" then
				table.insert(nodes, { id = id, page = i.page, sig = i.sig })
			end
		end
		local chip = Runs.chip(kind, { did = other, label = name, version = type(r) == "table" and r.version, nodes = nodes, at = mine })
		if not chip then
			return done("Nothing attached")
		elseif not M.add_chip(did, chip) then
			return done("At most 12 chips")
		end
		-- what was attached: layers deleted before the reply are not counted
		local n = if chip.nodes then #chip.nodes else total
		done(nil, if n < total then `Attached {n} of {total} selected layers{if total > Runs.MAX_CHIPS then `, at most {Runs.MAX_CHIPS}` else ""}` else nil)
	end, function()
		if latest[key] == mine and owner.live then
			done(gone)
		end
	end)
end

local function ident(c: any): string
	return `{c.key}#{c.at or 0}`
end

-- Re-checks a board's chips on other shown Designs. Only the newest check
-- per Design applies, and only to the chips it was asked for (a chip
-- removed or picked again meanwhile is left alone). A Design that no longer
-- exists makes them missing; any other failure changes nothing.
local function refresh_open(did: string)
	local per = {}
	for _, c in (M.chips:peek() or {})[did] or {} do
		if opened(c) then
			local p = per[c.did] or { ids = {}, want = {} }
			per[c.did] = p
			p.want[ident(c)] = true
			for _, x in c.nodes or {} do
				table.insert(p.ids, x.id)
			end
		end
	end
	for other, p in per do
		local key, mine = `{did}|{other}`, next_seq()
		latest[key] = mine
		local function apply(r: any?, err: any?)
			if latest[key] ~= mine then
				return
			end
			local fresh, moved = Runs.refresh_chips((M.chips:peek() or {})[did] or {}, function(c: any): any
				if c.did ~= other or not opened(c) or not p.want[ident(c)] then
					return { keep = true }
				elseif err ~= nil then
					return if string.find(tostring(err), "not_found", 1, true) then { exists = false } else { keep = true }
				end
				return Runs.open_now(c, r)
			end)
			if moved then
				put(M.chips, did, fresh)
			end
		end
		service():call("agent_runs_locate", { did = other, ids = p.ids }):after(apply, function(err: any)
			apply(nil, err or "failed")
		end)
	end
end

-- Chips on other Designs follow their edits, subscribed only while a board
-- has one.
local off: any = nil
function rewatch()
	local need = false
	for _, list in M.chips:peek() or {} do
		for _, c in list do
			need = need or opened(c)
		end
	end
	if need and not off then
		off = service():on("changed", function(e: any)
			for d, list in M.chips:peek() or {} do
				for _, c in list do
					if opened(c) and type(e) == "table" and c.did == e.did then
						refresh_open(d)
						break
					end
				end
			end
		end) or true
	elseif not need and off then
		if type(off) == "function" then
			off()
		end
		off = nil
	end
end
M._watching = function(): boolean
	return off ~= nil
end

-- chips --

function M.chips_of(did: string): { any }
	return (M.chips:get() or {})[did] or {}
end

function M.add_chip(did: string, chip: any): boolean
	if not chip then
		return false
	end
	local list, ok = Runs.add_chip((M.chips:peek() or {})[did] or {}, chip)
	if ok then
		put(M.chips, did, list)
	end
	return ok
end

-- Removing a chip also cancels a pick of the same target still out (a
-- Design and its tab are one target; a selection is another).
function M.remove_chip(did: string, key: string)
	for _, c in (M.chips:peek() or {})[did] or {} do
		if c.key == key and c.did and (opened(c) or c.kind == "document") then
			latest[pick_key(did, c.kind, c.did)] = next_seq()
		end
	end
	put(M.chips, did, Runs.remove_chip((M.chips:peek() or {})[did] or {}, key))
end

-- Layer chips for ids, located by the service (page, path, signature).
function M.add_layers(did: string, ids: { string }, version: number?, done: ((number) -> ())?)
	if #ids == 0 then
		if done then
			done(0)
		end
		return
	end
	service():call("agent_runs_locate", { did = did, ids = ids }):after(function(r: any)
		local n = 0
		for _, id in ids do
			local info = r and r.nodes and r.nodes[id]
			if info and M.add_chip(did, Runs.chip("layer", {
				did = did, id = id, label = info.name, page = info.page, version = r.version or version,
				sig = info.sig, path = info.path, root = info.root,
			})) then
				n += 1
			end
		end
		if done then
			done(n)
		end
	end, function()
		if done then
			done(0)
		end
	end)
end

-- Re-checks a board's chips (status current / changed / missing).
function M.refresh_chips(did: string)
	local chips = (M.chips:peek() or {})[did] or {}
	local ids = {}
	for _, c in chips do
		if c.kind == "layer" and c.did == did then
			table.insert(ids, c.id)
		end
	end
	refresh_open(did)
	if #ids == 0 then
		return
	end
	service():call("agent_runs_locate", { did = did, ids = ids }):after(function(r: any)
		local now = (M.chips:peek() or {})[did] or {}
		local fresh, moved = Runs.refresh_chips(now, function(c: any): any
			if c.kind ~= "layer" then
				return { keep = true }
			end
			local info = r and r.nodes and r.nodes[c.id]
			return if info then { exists = true, sig = info.sig } else { exists = false }
		end)
		if moved then
			put(M.chips, did, fresh)
		end
	end, function() end)
end

-- The lines a chat message carries for the board's chips.
-- The chips as a brief carries them (chat message and agent runs alike):
-- one on a Design no longer shown here is marked hidden.
function M.brief_chips(did: string): { any }
	local shown, list = M.editors:peek() or {}, {}
	for _, c in (M.chips:peek() or {})[did] or {} do
		if opened(c) and not shown[c.did] then
			c = table.clone(c)
			c.hidden = true
		end
		table.insert(list, c)
	end
	return list
end

function M.chip_lines(did: string): { string }
	local lines = Runs.chip_lines(M.brief_chips(did))
	if #lines > 0 then
		table.insert(lines, 1, "Context:")
	end
	return lines
end

-- the canvas layer --

local function alpha(c: string, a: number): string
	return string.sub(c, 1, 7) .. string.format("%02x", math.clamp(math.floor(a * 255 + 0.5), 0, 255))
end

-- o = { id, did, source, api = () -> api?, ready = () -> boolean,
--       size = () -> {w,h}, dark = () -> boolean, hidden = () -> boolean }
function M.Layer(o: any): Node
	local did = o.did
	M.load(did)
	local function L(): any
		return Look.of(o.dark())
	end
	local function view(): any
		local api = o.api()
		return if o.ready() and api and api.view then api.view:get() else nil
	end
	local function ix(): any
		local api = o.api()
		return if o.ready() and api and api.index then api.index:get() else nil
	end
	local function box_of(id: string?): { number }?
		if not id then
			return nil
		end
		local i, v = ix(), view()
		local n = i and i.by and i.by[id]
		if not (n and v and n.bounds) then
			return nil
		end
		local b = n.bounds
		return { v.x + b[1] * v.zoom, v.y + b[2] * v.zoom, b[3] * v.zoom, b[4] * v.zoom }
	end
	local function runs(): { any }
		local d = (M.data:get() or {})[did]
		return d and d.runs or {}
	end
	local function fx(): { any }
		local s = o.source
		return if s and s.agent_fx then s.agent_fx:get() or {} else {}
	end
	local presence = ui.computed(function(): { any }
		if o.hidden and o.hidden() then
			return {}
		end
		local p = M.prefs(did)
		local out = {}
		for _, w in Runs.presence(runs(), fx()) do
			if not p.hidden[w.chat] then
				table.insert(out, w)
			end
		end
		return out
	end)

	-- reveal requests for this board, each handled once (state values are
	-- frozen: the handled count is kept here, never written into them)
	local handled = (M.reveal_req:peek() or {}).n or 0
	ui.effect(function()
		local r = M.reveal_req:get()
		if not r or r.did ~= did or (r.n or 0) <= handled then
			return
		end
		handled = r.n or 0
		local api = o.api()
		local function here()
			if api and api.select then
				pcall(api.select, { r.id })
			end
			if api and api.zoom_to_node then
				pcall(api.zoom_to_node, r.id)
			end
		end
		-- lane 02: page switch + fit when the service knows pages
		service():call("reveal", { did = did, id = r.id }):after(function(res: any)
			if type(res) ~= "table" or res.error then
				here()
			elseif api and api.select then
				pcall(api.select, { r.id })
			end
		end, function()
			here()
		end)
	end)

	-- follow: the camera goes to the followed worker's newest change
	local last_follow = 0
	ui.effect(function()
		local chat = (M.follow:get() or {})[did]
		if not chat then
			return
		end
		local list = fx()
		local newest = nil
		for _, e in list do
			if e.chat == chat and e.id and e.kind ~= "delete" and (not newest or (e.at or 0) >= (newest.at or 0)) then
				newest = e
			end
		end
		if not newest then
			for _, w in Runs.presence(runs(), nil) do
				local id = w.focus or (w.frames and w.frames[1])
				if w.chat == chat and id then
					-- nothing changed yet: its reported focus, else its frame
					newest = { id = id, at = 0 }
				end
			end
		end
		local t = ui.now()
		if newest and t - last_follow > 600 then
			last_follow = t
			local api = o.api()
			if api and api.zoom_to_node then
				pcall(api.zoom_to_node, newest.id)
			end
		end
	end)

	local function cursor(w: any): Node
		local function b(): { number }?
			return box_of(w.focus) or box_of(w.frames and w.frames[1])
		end
		local size = Runs.SIZES[w.size] or 12
		local label = if w.labels then ui.row {
			gap = 4, px = 6, h = size + 8, items = "center", rounded = 6, bg = w.color, ml = 10,
			ui.text { w.name, text_size = size, weight = 600, font = Look.UI, color = "#ffffff", literal = true },
			ui.text { Runs.short_model(w.model), text_size = size - 1, font = Look.UI, color = "#ffffffcc", literal = true },
		} else ui.div {}
		return ui.div {
			id = `{o.id}-agent-cursor-{w.chat}`,
			absolute = true,
			pointer_events = "none",
			left = function(): number
				local bb = b()
				return if bb then math.floor(bb[1] + bb[3] * 0.5) else -4000
			end,
			top = function(): number
				local bb = b()
				return if bb then math.floor(bb[2] + math.min(bb[4] * 0.5, 40)) else -4000
			end,
			ui.column {
				gap = 2,
				ui.div { color = w.color, Kit.icon("click", size + 6) },
				label,
			},
		}
	end

	local function badge(item: any): Node
		local function b(): { number }?
			return box_of(item.frame)
		end
		local w = item.w
		local function progress(): number
			if w.total and w.total > 0 then
				return math.clamp((w.done or 0) / w.total, 0, 1)
			end
			return if w.state == "done" then 1 else 0
		end
		return ui.div {
			id = `{o.id}-agent-frame-{item.frame}`,
			absolute = true,
			pointer_events = "none",
			left = function(): number
				local bb = b()
				return if bb then math.floor(bb[1]) else -4000
			end,
			top = function(): number
				local bb = b()
				return if bb then math.floor(bb[2]) - 2 else -4000
			end,
			w = function(): number
				local bb = b()
				return if bb then math.max(1, math.floor(bb[3])) else 1
			end,
			h = function(): number
				local bb = b()
				return if bb then math.max(1, math.floor(bb[4])) + 4 else 1
			end,
			border = 2,
			border_color = alpha(w.color, if w.active then 0.85 else 0.35),
			rounded = 4,
			ui.row {
				-- under the frame, so the frame's own name stays readable
				absolute = true, left = 0, bottom = -32, h = 22, px = 8, gap = 6, items = "center", rounded = 6,
				bg = w.color,
				ui.div { color = "#ffffff", Kit.icon(if w.state == "done" then "check" elseif w.state == "waiting" then "message" else "sparkles", 12) },
				ui.text { w.name, text_size = 11, weight = 600, font = Look.UI, color = "#ffffff", literal = true },
				ui.text { if w.total and w.total > 0 then `{w.done or 0}/{w.total}` else (if w.state == "done" then "Done" elseif w.state == "waiting" then "Waiting" else "Working"), text_size = 11, font = Look.UI, color = "#ffffffd9", literal = true },
			},
			ui.div {
				absolute = true, left = 0, bottom = -4, h = 3, rounded = 2,
				w = function(): number
					local bb = b()
					return if bb then math.floor(bb[3] * progress()) else 0
				end,
				bg = w.color,
			},
		}
	end

	local frames = ui.computed(function(): { any }
		local out = {}
		for _, w in presence:get() do
			for _, f in w.frames or {} do
				table.insert(out, { key = `{w.chat}/{f}/{w.state}/{w.done or 0}/{w.total or 0}`, frame = f, w = w })
			end
		end
		return out
	end)
	local cursors = ui.computed(function(): { any }
		local p = M.prefs(did)
		if not p.cursors then
			return {}
		end
		local out = {}
		for _, w in presence:get() do
			if w.active then
				local c = table.clone(w)
				c.size, c.labels = p.size, p.labels
				table.insert(out, c)
			end
		end
		return out
	end)

	-- hover highlight (no camera move, no selection change)
	local function hbox(): { number }?
		local h = M.hover:get()
		if not h or h.did ~= did then
			return nil
		end
		return box_of(h.id)
	end
	local highlight = ui.div {
		id = `{o.id}-agent-ref-highlight`,
		absolute = true,
		pointer_events = "none",
		left = function(): number
			local bb = hbox()
			return if bb then math.floor(bb[1]) - 3 else -4000
		end,
		top = function(): number
			local bb = hbox()
			return if bb then math.floor(bb[2]) - 3 else -4000
		end,
		w = function(): number
			local bb = hbox()
			return if bb then math.ceil(bb[3]) + 6 else 1
		end,
		h = function(): number
			local bb = hbox()
			return if bb then math.ceil(bb[4]) + 6 else 1
		end,
		border = 2,
		border_color = function(): string
			return L().accent
		end,
		bg = function(): string
			return alpha(L().accent, 0.08)
		end,
		rounded = 4,
	}

	return ui.div {
		id = `{o.id}-agent-presence`,
		absolute = true, left = 0, top = 0, right = 0, bottom = 0,
		pointer_events = "none",
		ui.each(frames, badge, { key = function(it: any): string
			return it.key
		end }),
		ui.each(cursors, cursor, { key = function(w: any): string
			return `{w.chat}/{w.color}/{w.name}/{w.size}/{tostring(w.labels)}/{w.model or ""}`
		end }),
		ui.show(function(): boolean
			return hbox() ~= nil
		end, highlight),
	}
end

return M
