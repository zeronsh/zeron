--!nonstrict
-- Lane 24: the agent desk under the board, beside the agent bar
-- (overlay/tab/board.luau). Launch parallel runs, watch workers, compare
-- versions side by side, keep or merge them, and read each chat's design
-- context use.
--
--   M.toggle(L, did)            the bar's Agents button
--   M.chips(L, source)          the context chips row (removable, live)
--   M.drawer(L, source, sid, prompt, toast)
local ui = require("./pointer").ui
local Kit = require("./kit")
local Look = require("./look")
local P = require("./agent_presence")
local Runs = P.Runs

local M = {}
M.MAX_H = 380

local STATE_LABEL = {
	queued = "Queued", starting = "Starting", working = "Working", waiting = "Needs you",
	done = "Done", failed = "Failed", stopped = "Stopped in its chat", revoked = "Frames taken back",
}
M.STATE_LABEL = STATE_LABEL

local function fmt_tokens(n: number): string
	if n >= 1e6 then
		return string.format("%.1fM", n / 1e6)
	elseif n >= 1000 then
		return string.format("%.1fk", n / 1000)
	end
	return tostring(math.floor(n))
end
M.fmt_tokens = fmt_tokens

local function fmt_cost(usd: number): string
	if usd <= 0 then
		return "$0"
	elseif usd < 0.01 then
		return "<$0.01"
	end
	return string.format("$%.2f", usd)
end
M.fmt_cost = fmt_cost

local function chunks(list: { any }, n: number): { { any } }
	local out, cur = {}, {}
	for _, x in list do
		table.insert(cur, x)
		if #cur == n then
			table.insert(out, cur)
			cur = {}
		end
	end
	if #cur > 0 then
		table.insert(out, cur)
	end
	return out
end

local function text(L: any, s: any, o: any?): Node
	o = o or {}
	return ui.text {
		s, literal = true, text_size = o.size or 12, weight = o.weight, font = Look.UI,
		color = o.color or L.fg, truncate = o.truncate ~= false, min_w = 0, grow = o.grow, shrink = o.shrink,
	}
end

local function chip_bg(L: any, status: string): string
	if status == "missing" then
		return L.danger .. "1f"
	elseif status == "changed" then
		return L.agent_soft or L.field
	end
	return L.field
end

-- A thin bar filled to `share` (0..1) with flex weights.
function M.bar(L: any, share: number, color: string, h: number): Node
	share = math.clamp(share or 0, 0, 1)
	return ui.row { w_full = true, h = h, rounded = h / 2, bg = L.border,
		ui.div { h = h, rounded = h / 2, bg = color, grow = share, basis = 0 },
		ui.div { h = h, grow = 1 - share, basis = 0 },
	}
end

-- toggle and chips --

function M.toggle(L: any, did: string): Node
	return ui.button {
		id = "lab-agent-desk-toggle",
		label = "Agent runs",
		h = 30, px = 8, gap = 6, rounded = 8, border = 0, items = "center", shrink = 0,
		bg = function(): string
			return if (P.open:get() or {})[did] then L.accent_soft or L.field else L.field
		end,
		hover = { bg = L.field_active },
		focus = { outline = 1, outline_color = L.accent },
		tooltip = Kit.tip(L, "Agent runs"),
		on_click = function()
			P.put(P.open, did, not (P.open:peek() or {})[did])
			if (P.open:peek() or {})[did] then
				P.load(did)
				P.refresh_chips(did)
			end
		end,
		ui.div { color = L.agent, Kit.icon("sparkles", 14) },
		ui.presence(function(): string
			local d = (P.data:get() or {})[did]
			local n = 0
			for _, r in (d and d.runs or {}) do
				for _, w in r.workers do
					if Runs.ACTIVE[w.state] then
						n += 1
					end
				end
			end
			return if n > 0 then tostring(n) else ""
		end, function(n: string): Node
			if n == "" then
				return ui.div { w = 0 }
			end
			return text(L, n, { weight = 600, color = L.agent_fg or L.fg })
		end, { shrink = 0 }),
	}
end

-- What a chip shows: its words, and what hovering it says.
local function chip_words(c: any, hidden: boolean): (string, string)
	local label, n, left = c.label, 0, 0
	if c.kind == "editor" and c.did then
		for _, x in c.nodes or {} do
			n += 1
			left += if x.gone then 0 else 1
		end
		label = `{left} {if left == 1 then "layer" else "layers"} in {c.label}`
	end
	local tip = if c.status == "missing" then "Deleted"
		elseif left < n then `{n - left} of {n} deleted since attached`
		elseif c.status == "changed" then "Changed since attached"
		elseif hidden then "Not shown here since attached"
		elseif c.kind == "tab" and c.did then `Shown in another pane, version {c.version}`
		elseif c.kind == "editor" and c.did then `Selected in another pane, version {c.version}`
		else c.ref or c.label
	return label, tip
end

-- The chips attached to the next request: layers (revision aware, with a
-- status), other designs, other shown Designs and their selections, chats.
-- A layer of this board highlights on hover and reveals on click; the rest
-- only say what they are. x removes any.
function M.chips(L: any, source: any): Node
	local did = source.did
	P.track(source)
	local function hidden(c: any): boolean
		return P.opened(c) and not (P.editors:get() or {})[c.did]
	end
	return ui.presence(function(): string
		local keys = {}
		for _, c in P.chips_of(did) do
			local label, tip = chip_words(c, hidden(c))
			table.insert(keys, `{c.key}#{c.status or ""}#{label}#{tip}`)
		end
		return table.concat(keys, "|")
	end, function(k: string): Node
		if k == "" then
			return ui.div { h = 0 }
		end
		local row: any = { id = "lab-agent-chips", w_full = true, gap = 4, items = "center", h = 26 }
		for _, c in P.chips_of(did) do
			local icon = if not c.did and c.kind ~= "chat" then "link" else ({ layer = "frame", document = "layers", chat = "message", tab = "cols", editor = "click" })[c.kind]
			local shut = hidden(c)
			local label, tip = chip_words(c, shut)
			local here = c.kind == "layer" and c.did == did
			local face = {
				ui.div { color = if c.status == "missing" then L.danger else L.muted, Kit.icon(if c.status == "missing" then "alert" else icon, 12) },
				text(L, label, { size = 12 }),
			}
			table.insert(row, ui.row {
				h = 24, pl = 6, pr = 2, gap = 4, rounded = 7, items = "center", shrink = 1, min_w = 0, max_w = 200,
				bg = chip_bg(L, c.status or "current"),
				opacity = if shut then 0.6 else 1,
				if here then ui.button {
					label = `Reveal {label}`, h = 22, px = 2, gap = 4, border = 0, bg = "#00000000", items = "center",
					min_w = 0, shrink = 1, focus = { outline = 1, outline_color = L.accent },
					tooltip = Kit.tip(L, tip),
					on_hover = function(on: boolean)
						P.hover:set(if on and c.status ~= "missing" then { did = did, id = c.id } else nil)
					end,
					on_click = function()
						if c.status == "missing" then
							-- the nearest surviving ancestor
							local path = c.path or {}
							for i = #path - 1, 1, -1 do
								P.reveal(did, path[i])
								return
							end
						else
							P.reveal(did, c.id)
						end
					end,
					face[1], face[2],
				} else ui.row {
					label = `{label}: {tip}`, h = 22, px = 2, gap = 4, items = "center", min_w = 0, shrink = 1,
					tooltip = Kit.tip(L, tip), face[1], face[2],
				},
				Kit.icon_btn(L, { icon = "x", label = `Remove {label}`, size = 20, icon_size = 11, on_click = function()
					P.remove_chip(did, c.key)
					P.hover:set(nil)
				end }),
			})
		end
		return ui.row(row)
	end, { w_full = true })
end

-- a worker card --

local thumbs: { [string]: any } = {}
local thumb_rev = ui.state("lab.agents.thumbrev", 0)

local function thumb(L: any, did: string, id: string?, version: any): Node
	if not id then
		return ui.div { h = 0 }
	end
	local key = `{did}/{id}/{tostring(version)}`
	if thumbs[key] == nil then
		thumbs[key] = false
		P.service():call("agent_runs_thumb", { did = did, id = id, scale = 0.2 }):after(function(r: any)
			if type(r) == "table" and type(r.png) == "string" and (ui :: any).decode_image then
				ui.decode_image(r.png):after(function(bm: any)
					thumbs[key] = bm
					thumb_rev:set(thumb_rev:peek() + 1)
				end, function() end)
			end
		end, function() end)
	end
	return ui.presence(function(): string
		local _ = thumb_rev:get()
		return if thumbs[key] then "img" else "none"
	end, function(which: string): Node
		if which == "none" then
			return ui.div { w_full = true, h = 64, rounded = 6, bg = L.field }
		end
		return ui.image { src = thumbs[key], w_full = true, h = 64, fit = "contain", rounded = 6 }
	end, { w_full = true })
end

-- Layer names for ref chips, read once per board version: did/id -> name,
-- or false when the layer is gone.
local ref_names = ui.state("lab.agents.refnames", {} :: any)
local asked: { [string]: boolean } = {}
local function ref_name(did: string, version: any, id: string): (string?, boolean)
	local key = `{did}/{id}`
	local known = (ref_names:get() or {})[key]
	if known ~= nil then
		return if known then known else nil, known == false
	end
	local ask = `{key}@{tostring(version)}`
	if not asked[ask] then
		asked[ask] = true
		P.service():call("agent_runs_locate", { did = did, ids = { id } }):after(function(res: any)
			local n = type(res) == "table" and type(res.nodes) == "table" and res.nodes[id] or nil
			local t = table.clone(ref_names:peek() or {})
			t[key] = if type(n) == "table" then (if type(n.name) == "string" then n.name else id) else false
			ref_names:set(t)
		end, function() end)
	end
	return nil, false
end

local function ref_chips(L: any, did: string, w: any, version: any): Node
	local refs = w.refs or {}
	if #refs == 0 then
		return ui.div { h = 0 }
	end
	local row: any = { gap = 4, items = "center", w_full = true }
	for i, raw in refs do
		if i > 4 then
			break
		end
		local r = Runs.parse_ref(raw)
		if r and r.node then
			local linked = r.page == "*" or string.find(r.node, "[~:]") ~= nil
			local named = not linked and r.did == did
			-- the name arrives after a locate; the chip is rebuilt by its key
			-- (a reactive child inside a button is drawn once by the host)
			table.insert(row, ui.presence(function(): string
				if not named then
					return "id"
				end
				local name, gone = ref_name(did, version, r.node)
				return if gone then "gone" elseif name then "n:" .. name else "id"
			end, function(key: string): Node
				local label = if string.sub(key, 1, 2) == "n:" then string.sub(key, 3) else r.node
				return ui.button {
					label = `Reveal {raw}`, h = 22, px = 6, gap = 4, rounded = 6, border = 0, bg = L.field, items = "center",
					min_w = 0, shrink = 1, focus = { outline = 1, outline_color = L.accent },
					tooltip = Kit.tip(L, raw),
					on_hover = function(on: boolean)
						-- highlight only: no camera, no selection
						if r.did == did and not linked then
							P.hover:set(if on then { did = did, id = r.node } else nil)
						end
					end,
					on_click = function()
						if r.did ~= did then
							return
						end
						P.service():call("agent_runs_locate", { did = did, ids = { r.node } }):after(function(res: any)
							local info = res and res.nodes and res.nodes[r.node]
							local out = Runs.resolve(r, did, function(id: string): any
								local n = res and res.nodes and res.nodes[id]
								return n and { page = n.page, root = n.root, hidden = n.hidden } or nil
							end, nil)
							if out.status == "ok" or out.status == "moved" then
								P.reveal(did, r.node)
							elseif out.status == "linked" then
								-- document-level linked target: the libraries own it;
								-- never move the camera to a hidden root
								P.service():call("reveal", { did = did, ref = raw }):after(function() end, function() end)
							elseif info == nil and w.scope and w.scope[1] then
								-- deleted: reveal the worker's frame instead
								P.reveal(did, w.scope[1])
							end
						end, function() end)
					end,
					ui.div { color = L.muted, Kit.icon(if linked then "link" else "target", 11) },
					text(L, label, { size = 11, color = if key == "gone" then L.muted else nil }),
				}
			end, { min_w = 0, shrink = 1 }))
		end
	end
	return ui.row(row)
end

local function worker_card(L: any, ctx: any, run: any, w: any): Node
	local did = ctx.did
	local d = ctx.data
	local u = w.chat and d.usage and d.usage[w.chat] or nil
	local active = Runs.ACTIVE[w.state] == true
	local hidden = w.chat and (P.prefs(did).hidden or {})[w.chat]
	local followed = w.chat and (P.follow:peek() or {})[did] == w.chat
	local frame = w.version_frame or (w.scope and w.scope[1])
	local actions: any = { gap = 2, items = "center", w_full = true }
	local function act(icon: string, label: string, fn: () -> (), on: boolean?)
		table.insert(actions, Kit.icon_btn(L, { icon = icon, label = label, size = 24, icon_size = 13, on = on, on_click = fn }))
	end
	if frame then
		act("target", "Reveal frame", function()
			P.reveal(did, frame)
		end)
	end
	if w.chat then
		act(if followed then "eye" else "play", if followed then "Stop following" else "Follow agent", function()
			P.put(P.follow, did, if followed then nil else w.chat)
			ctx.rerender()
		end, followed)
		act(if hidden then "eyeOff" else "eye", if hidden then "Show on board" else "Hide on board", function()
			local h = table.clone(P.prefs(did).hidden or {})
			h[w.chat] = if hidden then nil else true
			P.set_prefs(did, { hidden = h })
		end, not hidden)
		act("message", "Message worker", function()
			ctx.compose(run.id, w.id)
		end)
	end
	if active then
		act("x", "Take back frames", function()
			P.call("agent_runs_revoke", { did = did, run = run.id, worker = w.id }, nil, ctx.toast)
		end)
	elseif w.state == "failed" then
		act("refresh", "Retry worker", function()
			P.call("agent_runs_retry", { did = did, run = run.id, worker = w.id, where = P.prefs(did).where }, nil, ctx.toast)
		end)
	end
	if run.mode ~= "split" and w.version_frame and not active and w.state ~= "failed" then
		act("check", "Keep this version", function()
			P.call("agent_runs_keep", { did = did, run = run.id, worker = w.id }, function(r: any)
				if type(r) == "table" and r.kept then
					ctx.toast(`Kept {r.kept}`, "Undo with Ctrl+Z")
				end
			end, ctx.toast)
		end)
		act("layers", "Merge selected region into the original", function()
			local sel = ctx.source.selection:peek() or {}
			if #sel ~= 1 then
				ctx.toast("Select one layer inside this version")
				return
			end
			P.call("agent_runs_merge", { did = did, run = run.id, worker = w.id, region = sel[1] }, function(r: any)
				if type(r) == "table" and r.merged then
					ctx.pick:set(nil)
					ctx.toast(r.merged, "Undo with Ctrl+Z")
				elseif type(r) == "table" and type(r.choose) == "table" then
					ctx.pick:set(Runs.plain({ run = run.id, worker = w.id, region = r.region, choices = r.choose }))
					ctx.rerender()
				end
			end, ctx.toast)
		end)
	end
	local pick = ctx.pick:peek()
	local chooser: Node = ui.div { h = 0 }
	if pick and pick.run == run.id and pick.worker == w.id then
		chooser = M.merge_chooser(L, did, pick, function(id: string?)
			ctx.pick:set(nil)
			P.hover:set(nil)
			ctx.rerender()
			if id then
				P.call("agent_runs_merge", { did = did, run = run.id, worker = w.id, region = pick.region, into = id }, function(r: any)
					if type(r) == "table" and r.merged then
						ctx.toast(r.merged, "Undo with Ctrl+Z")
					end
				end, ctx.toast)
			end
		end)
	end
	if u and u.compact and w.chat then
		act("minus", "Compact context", function()
			P.call("agent_runs_compact", { chat = w.chat, board = did }, function()
				ctx.toast("Asked the chat to compact its context")
			end, ctx.toast)
		end)
	end
	local progress = if w.total and w.total > 0 then math.clamp((w.done or 0) / w.total, 0, 1) elseif w.state == "done" then 1 else 0
	local status = STATE_LABEL[w.state] or w.state
	local detail = w.error or w.note or (if w.direction then w.direction else "")
	return ui.column {
		id = `lab-agent-worker-{run.id}-{w.id}`,
		grow = 1, basis = 0, min_w = 0, p = 8, gap = 6, rounded = 10, bg = L.panel_solid or L.card,
		border = 1, border_color = if w.state == "waiting" then L.agent else L.border,
		ui.row {
			w_full = true, gap = 6, items = "center",
			ui.div { w = 8, h = 8, rounded = 4, bg = w.color, shrink = 0 },
			text(L, w.name, { weight = 600, size = 13, grow = 1 }),
			ui.row { h = 20, px = 6, rounded = 6, items = "center", shrink = 0,
				bg = if w.state == "failed" then L.danger .. "1f" elseif active then (L.agent_soft or L.field) else L.field,
				text(L, status, { size = 11, color = if w.state == "failed" then L.danger elseif active then (L.agent_fg or L.fg) else L.muted }) },
		},
		ui.row { w_full = true, gap = 6, items = "center",
			text(L, Runs.worker_model_label(w.harness, w.model), { size = 11, color = L.muted, grow = 1 }),
			text(L, if u and (u.total or 0) > 0 then `{fmt_tokens(u.total)} tok  {fmt_cost(u.cost)}` else "", { size = 11, color = L.muted, shrink = 0 }),
		},
		thumb(L, did, frame, d.version),
		M.bar(L, progress, w.color, 3),
		if detail ~= "" then text(L, detail, { size = 11, color = if w.error then L.danger else L.muted }) else ui.div { h = 0 },
		ref_chips(L, did, w, d.version),
		chooser,
		ui.row(actions),
	}
end

-- Which layer of the original a merged region replaces, when the match is
-- not certain. Hover highlights a candidate, click merges into it.
function M.merge_chooser(L: any, did: string, pick: any, done: (string?) -> ()): Node
	local col: any = { id = "lab-agent-merge-pick", w_full = true, gap = 2, p = 6, rounded = 8, bg = L.field }
	table.insert(col, ui.row { w_full = true, h = 22, items = "center", gap = 6,
		text(L, "Replace which layer?", { size = 12, weight = 600, grow = 1 }),
		Kit.icon_btn(L, { icon = "x", label = "Cancel merge", size = 22, icon_size = 12, on_click = function()
			done(nil)
		end }),
	})
	for i, c in pick.choices or {} do
		if i > 12 then
			break
		end
		table.insert(col, ui.button {
			id = `lab-agent-merge-into-{i}`, label = `Merge into {c.name}`, w_full = true, h = 26, px = 6, gap = 6,
			rounded = 6, border = 0, bg = "#00000000", items = "center", min_w = 0,
			hover = { bg = L.hover }, focus = { outline = 1, outline_color = L.accent },
			on_hover = function(on: boolean)
				P.hover:set(if on then { did = did, id = c.id } else nil)
			end,
			on_click = function()
				done(c.id)
			end,
			ui.div { color = if c.likely then L.accent else L.muted, Kit.icon(if c.likely then "target" else "layers", 12) },
			text(L, c.name or c.id, { size = 12, shrink = 0 }),
			text(L, c.path or "", { size = 11, color = L.muted, grow = 1, truncate = true }),
		})
	end
	return ui.column(col)
end

-- panes --

-- A segmented control at a fixed width, so a wide desk keeps it compact.
local function seg(L: any, value: () -> any, options: { any }, commit: (any) -> (), w: number?): Node
	return ui.div { w = w or (#options * 84), shrink = 0, Kit.seg(L, { value = value, options = options, commit = commit }) }
end

local function launcher(L: any, ctx: any): Node
	local did = ctx.did
	local s = ctx.settings
	local function set(k: string, v: any)
		local c = table.clone(s:peek())
		c[k] = v
		s:set(c)
		ctx.preview:set(nil)
	end
	local cur = s:peek()
	local max = if cur.mode == "iterate" then Runs.MAX_ITERATIONS else Runs.MAX_WORKERS
	local rows: any = { id = "lab-agent-launcher", w_full = true, gap = 8 }
	table.insert(rows, ui.row { w_full = true, gap = 8, items = "center",
		seg(L, function(): any
			return s:get().mode
		end, {
			{ value = "split", label = "Split", tip = "Share the selected frames between workers" },
			{ value = "compete", label = "Versions", tip = "Competing versions side by side" },
			{ value = "iterate", label = "Iterations", tip = "Successive variations along one axis" },
		}, function(v: any)
			set("mode", v)
			ctx.rerender()
		end),
		ui.div { w = 96, shrink = 0, Kit.num(L, { id = "lab-agent-count", label = "Workers", icon = "sparkles", tip = "Workers",
			get = function(): number?
				return s:get().count
			end,
			set = function(n: number)
				set("count", math.clamp(math.floor(n), 1, max))
				ctx.rerender()
			end, min = 1, max = max, step = 1 }) },
		ui.div { grow = 1 },
		ui.div { shrink = 0, Kit.button(L, { id = "lab-agent-preview", label = "Preview", icon = "eye", h = 28, on_click = function()
			ctx.run_preview()
		end }) },
		ui.div { shrink = 0, Kit.button(L, { id = "lab-agent-launch", label = "Run", icon = "play", kind = "primary", h = 28,
			disabled = not (ctx.data and ctx.data.can_start ~= false), on_click = function()
				ctx.launch()
			end }) },
	})
	if cur.mode ~= "split" then
		table.insert(rows, ui.row { w_full = true, gap = 8, items = "center",
			seg(L, function(): any
				return s:get().axis
			end, {
				{ value = "layout", label = "Layout" }, { value = "style", label = "Style" }, { value = "direction", label = "Direction" },
			}, function(v: any)
				set("axis", v)
			end),
		})
	end
	table.insert(rows, ui.row { w_full = true, gap = 8, items = "center",
		seg(L, function(): any
			return s:get().explore
		end, {
			{ value = "faithful", label = "Faithful" }, { value = "balanced", label = "Balanced" },
			{ value = "experiment", label = "Experiment" }, { value = "surprise", label = "Surprise me" },
		}, function(v: any)
			set("explore", v)
			ctx.run_preview()
			ctx.rerender()
		end),
		if cur.explore == "surprise" then Kit.icon_btn(L, { id = "lab-agent-reroll", icon = "refresh", label = "New surprise", on_click = function()
			set("seed", (s:peek().seed % 2147483646) + math.random(1, 9973))
			ctx.run_preview()
		end }) else ui.div { w = 0 },
	})
	-- one row per worker: colour, name, harness and model
	local catalog = ctx.models:peek() or {}
	for i = 1, cur.count do
		local w = (cur.workers or {})[i] or {}
		local color = w.color or Runs.COLORS[(i - 1) % #Runs.COLORS + 1]
		local function model_menu(): Node
			return ui.component(function(): Node
				-- kept by the desk: reading the catalog rebuilds this row
				local open = ctx.menus[i]
				local label = Runs.worker_model_label(w.harness, w.model)
				local mp: any = {
					open = open, label = `Model for worker {i}`,
					anchor = ui.button { id = `lab-agent-model-{i}`, h = 26, px = 8, gap = 6, rounded = 7, border = 0, bg = L.field, items = "center",
						hover = { bg = L.field_active }, focus = { outline = 1, outline_color = L.accent }, on_click = function()
							open:set(not open:peek())
							if open:peek() then
								ctx.load_models(false)
							end
						end,
						label = `Model for worker {i}`,
						text(L, label, { size = 12 }), ui.div { color = L.muted, Kit.icon("chevDown", 12) } },
				}
				local function pick(h: string?, m: string?)
					local c = table.clone(s:peek())
					local ws = table.clone(c.workers or {})
					local one = table.clone(ws[i] or {})
					one.model = m
					one.harness = h
					ws[i] = one
					for k = 1, c.count do
						ws[k] = ws[k] or {}
					end
					c.workers = ws
					s:set(c)
					open:set(false)
					ctx.rerender()
				end
				table.insert(mp, Kit.menu_item(L, { label = "Default model", checked = w.model == nil and w.harness == nil, on_click = function()
					pick(nil, nil)
				end }))
				local hs = catalog.harnesses or {}
				local list: any = { id = `lab-agent-model-list-{i}`, w_full = true, max_h = 340, overflow_y = "auto" }
				-- rows keep their height inside the scrolling list
				local function add(n: Node)
					table.insert(list, ui.div { w_full = true, shrink = 0, n })
				end
				for _, h in hs do
					add(Kit.menu_sep(L))
					add(Kit.menu_head(L, h.label or h.id))
					if #(h.models or {}) == 0 then
						add(Kit.menu_item(L, { label = `{h.label or h.id} default`, checked = w.harness == h.id and w.model == nil, on_click = function()
							pick(h.id, nil)
						end }))
					end
					for _, m in h.models or {} do
						add(Kit.menu_item(L, { label = m.label or m.id, checked = w.harness == h.id and w.model == m.id, on_click = function()
							pick(h.id, m.id)
						end }))
					end
				end
				table.insert(mp, ui.column(list))
				if catalog.loading then
					table.insert(mp, ui.row { h = 26, px = 8, items = "center", text(L, "Reading models", { size = 12, color = L.muted }) })
				elseif catalog.error or #hs == 0 then
					table.insert(mp, ui.row { h = 26, px = 8, items = "center",
						text(L, catalog.error or "No harnesses found", { size = 12, color = L.muted }) })
				end
				table.insert(mp, Kit.menu_sep(L))
				table.insert(mp, Kit.menu_item(L, { label = "Refresh models", on_click = function()
					ctx.load_models(true)
				end }))
				for k2, v2 in Kit.pop_style(L) do
					mp[k2] = v2
				end
				mp.w = 240
				return ui.menu(mp)
			end)({})
		end
		table.insert(rows, ui.row { w_full = true, gap = 8, items = "center", h = 28,
			ui.button { id = `lab-agent-color-{i}`, label = `Colour for worker {i}`, w = 24, h = 24, p = 0, rounded = 12,
				border = 0, bg = "#00000000", items = "center", justify = "center", shrink = 0,
				hover = { bg = L.hover }, focus = { outline = 1, outline_color = L.accent },
				tooltip = Kit.tip(L, "Colour"),
				on_click = function()
					local c = table.clone(s:peek())
					local ws = table.clone(c.workers or {})
					for k = 1, c.count do
						ws[k] = ws[k] or {}
					end
					local one = table.clone(ws[i])
					local at = table.find(Runs.COLORS, color) or i
					one.color = Runs.COLORS[at % #Runs.COLORS + 1]
					ws[i] = one
					c.workers = ws
					s:set(c)
					ctx.rerender()
				end,
				ui.div { w = 10, h = 10, rounded = 5, bg = color } },
			ui.input { id = `lab-agent-name-{i}`, w = 140, h = 26, px = 8, rounded = 7, border = 0, bg = L.field, color = L.fg,
				text_size = 12, font = Look.UI, label = `Worker {i} name`, value = w.name or `Agent {i}`,
				on_commit = function(t: string)
					local c = table.clone(s:peek())
					local ws = table.clone(c.workers or {})
					local one = table.clone(ws[i] or {})
					one.name = Runs.str(t, 40)
					ws[i] = one
					for k = 1, c.count do
						ws[k] = ws[k] or {}
					end
					c.workers = ws
					s:set(c)
				end },
			model_menu(),
		})
	end
	-- the preview: assignments, directions and what the exploration setting changes
	local pv = ctx.preview:get()
	if pv then
		local col: any = { id = "lab-agent-preview-pane", w_full = true, gap = 4, p = 8, rounded = 8, bg = L.field }
		for _, e in pv.errors or {} do
			table.insert(col, ui.row { gap = 6, items = "center", ui.div { color = L.danger, Kit.icon("alert", 12) }, text(L, e, { color = L.danger }) })
		end
		for _, w in pv.workers or {} do
			local names = {}
			for _, id in w.scope or {} do
				for _, f in pv.frames or {} do
					if f.id == id then
						table.insert(names, f.name or id)
					end
				end
			end
			table.insert(col, ui.row { gap = 6, items = "center", w_full = true,
				ui.div { w = 8, h = 8, rounded = 4, bg = w.color, shrink = 0 },
				text(L, w.name, { weight = 600, shrink = 0 }),
				text(L, if w.direction then w.direction elseif #names > 0 then table.concat(names, ", ") else (w.version_name or ""), { color = L.muted, grow = 1 }),
			})
		end
		for i, dl in pv.diff or {} do
			if i > 8 then
				break
			end
			table.insert(col, ui.row { gap = 6, items = "center", w_full = true,
				ui.div { color = if dl.op == "+" then L.accent else L.danger, Kit.icon(if dl.op == "+" then "plus" else "minus", 11) },
				text(L, dl.text, { size = 11, color = if dl.op == "+" then L.fg else L.muted }),
			})
		end
		table.insert(rows, ui.column(col))
	end
	return ui.column(rows)
end

local function runs_pane(L: any, ctx: any): Node
	local did = ctx.did
	local d = ctx.data or {}
	local rows: any = { id = "lab-agent-runs", w_full = true, gap = 8 }
	local p = P.prefs(did)
	table.insert(rows, ui.row { w_full = true, gap = 8, items = "center",
		Kit.check(L, { id = "lab-agent-cursors", label = "Cursors", get = function(): boolean?
			return P.prefs(did).cursors
		end, set = function(on: boolean)
			P.set_prefs(did, { cursors = on })
		end }),
		Kit.check(L, { id = "lab-agent-labels", label = "Labels", get = function(): boolean?
			return P.prefs(did).labels
		end, set = function(on: boolean)
			P.set_prefs(did, { labels = on })
		end }),
		seg(L, function(): any
			return P.prefs(did).size
		end, { { value = "s", label = "S", tip = "Small labels" }, { value = "m", label = "M", tip = "Medium labels" }, { value = "l", label = "L", tip = "Large labels" } }, function(v: any)
			P.set_prefs(did, { size = v })
		end, 108),
		ui.div { grow = 1 },
		if d.undo then Kit.button(L, { id = "lab-agent-undo", label = "Undo " .. string.lower(d.undo), icon = "undo", h = 26, kind = "ghost", on_click = function()
			P.call("agent_runs_undo", { did = did }, nil, ctx.toast)
		end }) else ui.div { w = 0 },
	})
	if #(d.runs or {}) == 0 then
		table.insert(rows, Kit.empty(L, { icon = "sparkles", title = "No agent runs on this board" }))
		return ui.column(rows)
	end
	local _ = p
	for _, run in d.runs do
		local active = run.state == "working" or run.state == "starting"
		local head: any = { w_full = true, gap = 6, items = "center", h = 28,
			ui.div { color = L.agent, Kit.icon(if run.mode == "split" then "cols" elseif run.mode == "iterate" then "rows" else "layers", 13) },
			text(L, Runs.MODE_LABEL[run.mode] or run.mode, { weight = 600, size = 12, shrink = 0 }),
			text(L, STATE_LABEL[run.state] or run.state, { size = 12, color = L.muted, shrink = 0 }),
			text(L, if run.brief ~= "" then run.brief else "", { size = 12, color = L.muted, grow = 1 }),
		}
		local has_versions = false
		for _, w in run.workers do
			if w.version_frame and not Runs.ACTIVE[w.state] then
				has_versions = true
			end
		end
		if active then
			table.insert(head, Kit.button(L, { label = "Take back all frames", icon = "x", h = 26, kind = "ghost", on_click = function()
				P.call("agent_runs_revoke", { did = did, run = run.id }, nil, ctx.toast)
			end }))
		end
		if run.mode ~= "split" and has_versions then
			table.insert(head, Kit.button(L, { label = "Compare as variations", icon = "swap", h = 26, kind = "ghost", on_click = function()
				P.call("agent_runs_variations", { did = did, run = run.id }, function(r: any)
					if type(r) == "table" and r.count then
						ctx.toast(`{r.count} versions in the Variations bar`, "Undo with Ctrl+Z")
					end
				end, ctx.toast)
			end }))
			table.insert(head, Kit.button(L, { label = "Discard versions", icon = "trash", h = 26, kind = "ghost", on_click = function()
				P.call("agent_runs_discard", { did = did, run = run.id }, nil, ctx.toast)
			end }))
		end
		if not active then
			table.insert(head, Kit.icon_btn(L, { icon = "x", label = "Dismiss run", size = 24, on_click = function()
				P.call("agent_runs_dismiss", { did = did, run = run.id }, nil, ctx.toast)
			end }))
		end
		table.insert(rows, ui.row(head))
		for _, group in chunks(run.workers, 3) do
			local r: any = { w_full = true, gap = 8, items = "stretch" }
			for _, w in group do
				table.insert(r, worker_card(L, ctx, run, w))
			end
			for _ = #group + 1, 3 do
				table.insert(r, ui.div { grow = 1, basis = 0 })
			end
			table.insert(rows, ui.row(r))
		end
	end
	return ui.column(rows)
end

local function usage_pane(L: any, ctx: any): Node
	local d = ctx.data or {}
	local rows: any = { id = "lab-agent-usage", w_full = true, gap = 6 }
	local function breakdown(title: string, b: any, chat: string?): Node
		local col: any = { w_full = true, gap = 4, p = 8, rounded = 8, bg = L.field }
		table.insert(col, ui.row { w_full = true, gap = 6, items = "center",
			text(L, title, { weight = 600, grow = 1 }),
			text(L, `{fmt_tokens(b.total)} of {fmt_tokens(b.window)}  {string.format("%d%%", math.floor((b.used or 0) * 100))}`, { color = if (b.used or 0) >= 0.6 then L.agent_fg or L.fg else L.muted, shrink = 0 }),
			text(L, fmt_cost(b.cost), { color = L.muted, shrink = 0 }),
			if chat and b.compact then Kit.button(L, { label = "Compact", icon = "minus", h = 24, on_click = function()
				P.call("agent_runs_compact", { chat = chat, board = ctx.did }, function()
					ctx.toast("Asked the chat to compact its context")
				end, ctx.toast)
			end }) else ui.div { w = 0 },
		})
		for _, r in b.rows do
			local hot = r.cat == "captures" and (b.captures_share or 0) >= Runs.OVERSIZED_SHARE
			table.insert(col, ui.row { w_full = true, gap = 8, items = "center", h = 18,
				ui.div { w = 120, shrink = 0, text(L, r.label, { size = 11, color = if hot then L.danger else L.muted }) },
				ui.div { grow = 1, min_w = 0, M.bar(L, r.share, if hot then L.danger else L.accent, 4) },
				ui.row { w = 48, shrink = 0, justify = "end", text(L, fmt_tokens(r.tokens), { size = 11, color = L.muted }) },
			})
		end
		for i, cap in b.oversized or {} do
			if i > 3 then
				break
			end
			table.insert(col, ui.row { gap = 6, items = "center",
				ui.div { color = L.danger, Kit.icon("image", 11) },
				text(L, `Large capture {fmt_tokens(cap.tokens)} tok{if cap.w then string.format("  %dx%d", cap.w, cap.h) else ""}`, { size = 11, color = L.danger }),
			})
		end
		return ui.column(col)
	end
	if d.total then
		table.insert(rows, breakdown("All workers", d.total, nil))
	end
	for _, run in d.runs or {} do
		for _, w in run.workers do
			local b = w.chat and d.usage and d.usage[w.chat]
			if b then
				table.insert(rows, breakdown(`{w.name}  {Runs.short_model(w.model)}`, b, w.chat))
			end
		end
	end
	if #rows == 0 or (not d.total or d.total.total == 0) and #rows <= 1 then
		table.insert(rows, Kit.empty(L, { icon = "sliders", title = "No design context used yet" }))
	end
	return ui.column(rows)
end

-- A name cut to fit a menu row.
local function short(s: string): string
	if utf8.len(s) and utf8.len(s) > 28 then
		return string.sub(s, 1, utf8.offset(s, 29) - 1)
	end
	return s
end

-- The context menu: selected layers, the Designs shown in this window's
-- other panes (whole, or what is selected there), any design (eight at a
-- time), another chat.
function M.add_menu(L: any, source: any, sid: string?, toast: (string, string?) -> ()): Node
	local did = source.did
	return ui.component(function(): Node
		local open = ui.use_state(false)
		local designs = ui.use_state({} :: any)
		local from = ui.use_state(0)
		-- this menu's own picks: answered only while it is built
		local owner = P.owner(did)
		P.service():call("designs", {}):after(function(r: any)
			if type(r) == "table" and type(r.designs) == "table" then
				designs:set(r.designs)
			end
		end, function() end)
		return ui.presence(function(): string
			local key = `{#designs:get()}@{from:get()}`
			for _, e in P.others(did) do
				key ..= `|{e.did}={e.name}`
			end
			return key
		end, function(_k: string): Node
			local mp: any = {
				open = open, label = "Add context",
				anchor = ui.button { id = "lab-agent-add-context", label = "Add context", w = 28, h = 28, p = 0, rounded = 8,
					border = 0, bg = "#00000000", items = "center", justify = "center", color = L.fg,
					hover = { bg = L.hover }, focus = { outline = 1, outline_color = L.accent },
					tooltip = Kit.tip(L, "Add context"), on_click = ui.toggle(open), Kit.icon("plus", 14) },
			}
			table.insert(mp, Kit.menu_item(L, { label = "Selected layers", on_click = function()
				local ids = source.selection:peek() or {}
				if #ids == 0 then
					toast("Select layers to attach")
					return
				end
				P.add_layers(did, ids, nil, function(n: number)
					if n == 0 then
						toast("Nothing attached", "At most 12 chips")
					end
				end)
			end }))
			-- Designs in this window's other panes, read only on a click
			local here = P.others(did)
			for _, kind in { "tab", "editor" } do
				if kind == "tab" or #here > 0 then
					table.insert(mp, Kit.menu_head(L, if kind == "tab" then "In other panes" else "Selected in other panes"))
				end
				for _, e in here do
					table.insert(mp, Kit.menu_item(L, { label = if kind == "tab" then short(e.name) else `Selection in {short(e.name)}`, on_click = function()
						P.attach_open(did, kind, e.did, function(err: string?, note: string?)
							if err or note then
								toast(if err then "Nothing attached" else "Attached", err or note)
							end
						end, owner)
					end }))
				end
			end
			if #here == 0 then
				table.insert(mp, Kit.menu_item(L, { label = "No other Design in view", disabled = true, on_click = function() end }))
			end
			local shown = { [did] = true }
			for _, e in here do
				shown[e.did] = true
			end
			local others = {}
			for _, dz in designs:peek() do
				if not shown[dz.did] then
					table.insert(others, dz)
				end
			end
			if #others > 0 then
				table.insert(mp, Kit.menu_head(L, "Designs"))
				local first = if from:peek() < #others then from:peek() else 0
				for i = first + 1, math.min(first + 8, #others) do
					local dz = others[i]
					table.insert(mp, Kit.menu_item(L, { label = short(dz.name or dz.did), on_click = function()
						P.add_chip(did, Runs.chip("document", { did = dz.did, label = dz.name, version = dz.version }))
					end }))
				end
				if #others > 8 then
					local last = first + 8 >= #others
					table.insert(mp, Kit.menu_item(L, { label = if last then "First designs" else "More designs",
						shortcut = `{math.min(first + 8, #others)} of {#others}`, on_click = function()
							from:set(if last then 0 else first + 8)
						end }))
				end
			end
			local chats = {}
			local okc, list = pcall(function()
				return require("../zeron")("design-lab").sessions()
			end)
			if okc and type(list) == "table" then
				for id, se in list do
					if id ~= sid and type(se) == "table" then
						table.insert(chats, { id = id, title = se.title or "Chat", at = se.updated or 0 })
					end
				end
				table.sort(chats, function(a, b)
					return (a.at or 0) > (b.at or 0)
				end)
			end
			if #chats > 0 then
				table.insert(mp, Kit.menu_head(L, "Chats"))
				for i, c in chats do
					if i > 8 then
						break
					end
					table.insert(mp, Kit.menu_item(L, { label = c.title, on_click = function()
						P.add_chip(did, Runs.chip("chat", { chat = c.id, label = c.title }))
					end }))
				end
			end
			for k2, v2 in Kit.pop_style(L) do
				mp[k2] = v2
			end
			mp.w = 240
			return ui.menu(mp)
		end, { shrink = 0 })
	end)({})
end

-- the drawer --

-- A short key that changes whenever what the desk shows changes.
local function data_key(d: any): string
	local parts = { tostring(d.version or 0), tostring(d.undo or "") }
	for _, r in d.runs or {} do
		table.insert(parts, r.id .. r.state)
		for _, w in r.workers do
			table.insert(parts, `{w.id}{w.state}{w.done or 0}/{w.total or 0}{w.chat or ""}{w.version_frame or ""}{w.note or ""}{w.error or ""}{#(w.refs or {})}`)
		end
	end
	if d.total then
		table.insert(parts, tostring(d.total.total))
	end
	local p = d.prefs or {}
	table.insert(parts, `{tostring(p.cursors)}{tostring(p.labels)}{p.size or ""}`)
	for k in p.hidden or {} do
		table.insert(parts, k)
	end
	return table.concat(parts, ";")
end


function M.drawer(L: any, source: any, sid: string?, prompt: any, toast: (string, string?) -> ()): Node
	local did = source.did
	return ui.show(function(): boolean
		return (P.open:get() or {})[did] == true
	end, ui.component(function(): Node
		P.load(did)
		local tab = ui.use_state("new")
		local rev = ui.use_state(0)
		local settings = ui.use_state({ mode = "compete", count = 3, axis = "layout", explore = "balanced", seed = math.random(1, 100000), workers = {} })
		local preview = ui.use_state(nil :: any)
		local models = ui.use_state({} :: any)
		local message = ui.use_state(nil :: any) -- { run, worker }
		local msg_text = ui.use_state("")
		local pick = ui.use_state(nil :: any) -- merge target choice
		local menus = {}
		for i = 1, Runs.MAX_WORKERS do
			menus[i] = ui.use_state(false)
		end
		local function load_models(refresh: boolean)
			local cur = models:peek() or {}
			if cur.loading or (cur.harnesses and not refresh) then
				return
			end
			models:set({ loading = true, harnesses = cur.harnesses })
			rev:set(rev:peek() + 1)
			P.service():call("agent_runs_harnesses", { refresh = refresh }):after(function(r: any)
				if type(r) == "table" then
					models:set(Runs.plain({ harnesses = if type(r.harnesses) == "table" then r.harnesses else {}, error = r.error }))
				else
					models:set({ harnesses = {} })
				end
				rev:set(rev:peek() + 1)
			end, function(err: any)
				models:set({ harnesses = {}, error = (string.gsub(tostring(err), "^[%a_]+: ", "")) })
				rev:set(rev:peek() + 1)
			end)
		end
		local function where(): any
			local w = P.prefs(did).where
			if w then
				return w
			end
			if sid then
				local ok, s = pcall(function()
					return require("../zeron")("design-lab").context_of("session", sid)
				end)
				if ok and type(s) == "table" then
					return { project = s.project, device = s.device }
				end
			end
			return nil
		end
		local function args(): any
			local s = table.clone(settings:peek())
			s.brief = if prompt then prompt:peek() else ""
			return { did = did, settings = s, chips = P.brief_chips(did), ids = source.selection:peek() or {}, where = where() }
		end
		local ctx: any = {
			did = did, source = source, settings = settings, preview = preview, models = models, toast = toast,
			pick = pick, load_models = load_models, menus = menus,
		}
		function ctx.rerender()
			rev:set(rev:peek() + 1)
		end
		function ctx.run_preview()
			P.service():call("agent_runs_preview", args()):after(function(r: any)
				preview:set(Runs.plain(r))
			end, function(err: any)
				toast((string.gsub(tostring(err), "^[%a_]+: ", "")))
			end)
		end
		function ctx.launch()
			local a = args()
			P.service():call("agent_runs_launch", a):after(function(r: any)
				if type(r) ~= "table" or r.error then
					toast(if type(r) == "table" then tostring(r.error) else "The run did not start", "Check the selection and settings")
					return
				end
				if prompt then
					prompt:set("")
				end
				preview:set(nil)
				tab:set("runs")
				P.load(did)
				local n = #r.run.workers
				toast(`{n} {if n == 1 then "agent" else "agents"} starting`)
			end, function(err: any)
				toast((string.gsub(tostring(err), "^[%a_]+: ", "")), "Nothing was started")
			end)
		end
		function ctx.compose(run: string, worker: string)
			message:set({ run = run, worker = worker })
			msg_text:set("")
		end
		local body = ui.presence(function(): string
			local _ = rev:get()
			local d = (P.data:get() or {})[did]
			local pv = preview:get()
			local sel = #(source.selection:get() or {})
			return `{tab:get()}|{rev:peek()}|{d and data_key(d) or ""}|{pv and "p" or ""}|{sel}`
		end, function(_k: string): Node
			ctx.data = (P.data:peek() or {})[did] or {}
			local which = tab:peek()
			if which == "runs" then
				return runs_pane(L, ctx)
			elseif which == "usage" then
				return usage_pane(L, ctx)
			end
			return launcher(L, ctx)
		end, { w_full = true })
		local compose = ui.presence(function(): string
			local m = message:get()
			return if m then `{m.run}/{m.worker}` else ""
		end, function(k: string): Node
			if k == "" then
				return ui.div { h = 0 }
			end
			local m = message:peek()
			local function send()
				local t = msg_text:peek()
				if not Runs.str(t) then
					return
				end
				P.call("agent_runs_message", { did = did, run = m.run, worker = m.worker, text = t }, function()
					message:set(nil)
					toast("Message sent")
				end, toast)
			end
			return ui.row { id = "lab-agent-message", w_full = true, gap = 6, items = "center",
				ui.input { id = "lab-agent-message-input", grow = 1, min_w = 0, h = 30, px = 8, rounded = 8, border = 0,
					bg = L.field, color = L.fg, text_size = 12, font = Look.UI, value = msg_text, label = "Message worker",
					placeholder = "Message this worker", on_key = function(e: any): boolean
						if e.key == "Enter" or e.key == "Return" then
							send()
							return true
						elseif e.key == "Escape" then
							message:set(nil)
							return true
						end
						return false
					end },
				Kit.button(L, { label = "Send", kind = "primary", h = 28, on_click = send }),
				Kit.icon_btn(L, { icon = "x", label = "Cancel", on_click = function()
					message:set(nil)
				end }),
			}
		end, { w_full = true })
		return ui.column {
			id = "lab-agent-runs-desk", w_full = true, gap = 8, pb = 4,
			ui.row { w_full = true, gap = 8, items = "center",
				seg(L, function(): any
					return tab:get()
				end, {
					{ value = "new", label = "New run" },
					{ value = "runs", label = "Runs" },
					{ value = "usage", label = "Context" },
				}, function(v: any)
					tab:set(v)
					if v ~= "new" then
						P.load(did)
					end
				end, 252),
				ui.div { grow = 1 },
				M.add_menu(L, source, sid, toast),
				Kit.icon_btn(L, { icon = "x", label = "Close agent runs", on_click = function()
					P.put(P.open, did, false)
				end }),
			},
			ui.scroll { w_full = true, max_h = M.MAX_H, body },
			compose,
		}
	end)({}))
end

return M
