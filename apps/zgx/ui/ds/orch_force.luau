-- The Map's Graph as a web that holds still: the Brain dump in the middle
-- (Material's Ghostish), each orchestrator a cookie (more scallops the more
-- crew it leads: ds/orch_force_draw) on a strong line to it, ringed and its
-- lines tinted in its own hue, its chats fanned round it on strong lines of
-- their own, thin weak lines between chats that talk or command each other,
-- a dashed "live" arc for a message in flight. A chat or an orchestrator is
-- filled with its machine's colour (ds/orch_force_palette: soft, never a
-- status's), its provider's mark in it, black or white; a chat's state is
-- its ring, as the sidebar draws it (working: the sidebar's own ring;
-- asking, approving, failed: the sidebar's glyph by it). A legend names the
-- machines.
--
-- Laid out by ds/orch_force_sim, like Obsidian's graph: stiff short
-- springs for strong links, soft long ones for weak, nodes pushing apart.
-- It opens where it last settled (the places kept, by node), a new node
-- beside its parent; a change wakes only what changed and its neighbours;
-- dragging a node pulls its own. The settling runs a few milliseconds a
-- frame and stops when still: nothing runs while nothing moves, nor off
-- screen. A pan or a zoom moves the drawing as it stands.
--
--   Force.View { world, chat, comms, on_open_chat, on_open_orchestrator,
--                menu?, register? }

local IconButton = require("@self/icon_button").IconButton
local HoverCard = require("@self/hover_card")
local ForceCard = require("@self/orch_force_card")
local Segmented = require("@self/segmented")
local FadeText = require("@self/fade_text")
local status = require("@self/status")
local locale = require("@self/locale")
local motion = require("@self/motion")
local hue = require("@self/orch_hue")
local kit = require("@self/orch_map_kit")
local model = require("@self/orch_map_model")
local sim = require("@self/orch_force_sim")
local fm = require("@self/orch_force_model")
local Visibility = require("@self/orch_map_visibility")
local labels = require("@self/orch_force_labels")
local draw = require("@self/orch_force_draw")
local fpal = require("@self/orch_force_palette")
local look = require("@self/look")

local M = {}

-- Where each node last settled, by id: { x, y } (kept on this device).
M.places = ui.persist("control_map_force_places", {} :: { [string]: { number } })
-- The pivot: "orchestrator" (orchestrators the hubs, machines the colour)
-- or "machine" (machines the hubs, orchestrators the colour). Kept; each
-- its own places and pins.
M.PIVOTS = { "orchestrator", "machine" }
M.pivot = ui.persist("control_map_force_pivot", "orchestrator")
-- Each pivot's own view (pan and zoom), as the person left it: kept; a
-- pivot never shown yet, or fitted, has none (it fits its web).
-- (With the field's size it was made for, `w` and `h`: put back only at that
-- size; at another it may show none of the web, and the web is fitted.)
M.views = ui.persist("control_map_force_views", {} :: { [string]: { x: number, y: number, zoom: number, w: number?, h: number? } })
M.places_m = ui.persist("control_map_force_places_machine", {} :: { [string]: { number } })
M.pins_m = ui.persist("control_map_force_pins_machine", {} :: { [string]: boolean })
function M.places_of(): any
	return if M.pivot:peek() == "machine" then M.places_m else M.places
end
function M.pins_of(): any
	return if M.pivot:peek() == "machine" then M.pins_m else M.pins
end
-- The hubs whose quiet threads the person opened out of their fold, by
-- hub id (`fold:<hub>` the fold; kept on this device).
M.open_folds = ui.persist("control_map_force_open_folds", {} :: { [string]: boolean })
function M.set_open(hub: string, on: boolean)
	M.open_folds:set_key({ hub }, if on then true else nil)
end
-- The nodes pinned by hand (dropped there), by id (kept on this device).
M.pins = ui.persist("control_map_force_pins", {} :: { [string]: boolean })
-- The field each pivot's web was laid out for (and by which layout), kept
-- with its places: { [pivot] = { w, h, v } }.
M.layouts = ui.persist("control_map_force_layout", {} :: { [string]: any })
-- The least the field stands where its height is given (a page's room):
-- room for the web and its names at the fit's least zoom.
M.MIN_FIELD_H = 240
-- The field's height set from outside (tests, offscreen shots), else nil.
M.field_height = ui.state("control_map_force_field_h", nil :: number?)
-- (A node's menu, as the mounted Graph has it: for tests.)
M.menu_of = function(_id: string): { any }?
	return nil
end
-- The node the pointer is on.
M.hover = ui.state("control_map_force_hover", nil :: string?)
-- The node lit, it and its lines in white: the one the pointer is on (or
-- dragging), gone the moment it's off it. (The card and the pin hang off
-- `hover`, which keeps a moment's grace for the pointer to reach them.)
M.lit = ui.state("control_map_force_lit", nil :: string?)
-- The node held by the pointer (pressed on, not yet let go), or nil: the
-- drawing's mode is this alone, never whether anything moves.
M.held = ui.state("control_map_force_held", nil :: string?)
-- For tests and numbers: builds, wakes, steps, draws, the settling.
M.stats = ui.state("control_map_force_stats", {} :: any)
M.zoom_by = function(_k: number) end
M.pan_by = function(_dx: number, _dy: number) end
M.drag_to = function(_id: string, _x: number, _y: number) end
-- (For tests and numbers: a drag held, moved by dx, dy each call; let go.)
M.drag_by = function(_id: string, _dx: number, _dy: number) end
M.drag_end = function(_id: string) end
M.recentre = function() end
M.unpin_children = function(_id: string) end
-- (No Map built: its kept pins let go of, as the Map would on its next
-- build. A Map built does it in place, its nodes settling.)
M.unpin_all = function()
	M.pins_of():set({} :: any)
end
M.done_unread_ids = function(): { string }
	return {}
end
M.current = nil :: any

-- The sidebar's glyph over a chat at `zoom`, in points: its working ring
-- (the ring's radius is 10 of its 24 units) round the chat exactly where its
-- status ring is (R_RING), or the glyph by it.
function M.ring_size(ring: boolean, zoom: number): number
	return if ring then draw.R_RING * 24 / 10 * zoom else 13 * zoom
end

-- What's gone for good from a world loaded whole: an id whose chat is
-- archived, or that's in none of its chats nor its orchestrators (an
-- archived orchestrator too); never one in `keep` (the web shown: a crew
-- chat not heard yet shows while it's new).
function M.gone(world: any, keep: { [string]: any }?): (id: string) -> boolean
	local chats = world.chats or {}
	local devices: { [string]: boolean } = {}
	for _, d in world.devices or {} do
		devices[d.id] = true
	end
	local leads: { [string]: boolean } = {}
	for _, o in (world.now or {}).orchestrators or {} do
		leads[o.id] = not o.archived
	end
	return function(id: string): boolean
		if keep and keep[id] then
			return false
		end
		-- (A machine's hub: gone with its machine.)
		if string.sub(id, 1, #fm.MACHINE) == fm.MACHINE then
			return not devices[string.sub(id, #fm.MACHINE + 1)]
		end
		local c = chats[id]
		if c then
			return c.archived == true or leads[id] == false
		end
		return not leads[id]
	end
end

-- The kept places and pins with what's gone dropped (`model`: the web
-- shown, kept whatever). Only for a world loaded whole (`world.loaded`).
function M.prune(world: any, model: any?): number
	local gone = M.gone(world, model and model.index)
	local dropped = 0
	for _, st in { M.places :: any, M.pins :: any, M.places_m :: any, M.pins_m :: any } do
		local cur = st:peek() or {}
		local out, n = {}, 0
		for id, v in cur do
			if gone(id) then
				n += 1
			else
				out[id] = v
			end
		end
		if n > 0 then
			st:set(out :: any)
			dropped += n
		end
	end
	return dropped
end

-- A frame's share of the settling (seconds), and how often it's drawn
-- while settling (frames).
local STEP_BUDGET = 0.006
-- While a node is held: a frame's share of the relaxation round it.
local DRAG_BUDGET = 0.0015
local DRAG_STEPS = 8
-- On letting go: what's left of the settling round it, in that frame.
local RELEASE_BUDGET = 0.004
local PULSE_MS = 900
local PLACES_MAX = 4000
-- How long the web keeps its shape on data loaded whole before what's gone
-- from it is swept from the places and pins (ms).
local PRUNE_MS = 3000
-- A frame's share of placing the threads' names (seconds).
local NAME_SLICE = 0.003
-- How long the node lit (and its card) stays once the pointer has left it,
-- its card and its pin (ms): time to cross to the card.
local CLOSE_MS = 250
-- Unpin all: the balanced layout worked out at once (at most this long,
-- seconds), then eased to on screen in this long (ms).
local RELAYOUT_SOLVE_S = 0.08
local RELAYOUT_MS = 450
-- (How far round the node and its card the pointer may stray on its way
-- across: past it, the card goes at once.)
local WAY_MARGIN = 16
-- How long a zoom rests before the names are placed again at its scale (ms).
local ZOOM_SETTLE_MS = 250
-- A machine's hub on the machines pivot: Material's Clover (four leaves),
-- never a cookie (an orchestrator's).
local MACHINE_SHAPE = "clover4"
-- What a secondary click on the space (no node) is, for its menu.
local BACKGROUND = "force:background"
local TILE_H = kit.TILE_H
-- Names show from this zoom up (the important ones; others on hover).
local NAMES_ZOOM = 0.3
local R_BRAIN, R_HUB, R_CHAT, R_RING = draw.BRAIN_D / 2, draw.HUB_D / 2, draw.R_CHAT, draw.R_RING
-- The fit's least zoom: past it the web is spaced closer, never drawn
-- smaller.
-- (Fit zooms out this far before a name is cut by the field's edge: names
-- keep their size whatever the zoom.)
local MIN_FIT = 0.5
-- (Round the web, for its names, when it's stretched to the field.)
local STRETCH_PAD = 70
-- (The layout's version: places kept by an older one are laid out anew,
-- pins kept. And how much the field may change before the web is laid out
-- for it again.)
local LAYOUT_V = 2
local LAYOUT_SLACK = 0.12
-- A chat asking for the person; one the sidebar draws its working ring
-- for (waiting on its own work too); one it draws a glyph for, by it.
local NEED: { [string]: boolean } = { input = true }

-- (An orchestrator's face in place of its hub, while the faces are on
-- (ds/orch_hue): as wide as the hub's fill, playing its thread's state.)
local FACE_W = 38
local function faced(): boolean
	return hue.faces:get()
end
local RINGED: { [string]: boolean } = { working = true, waiting = true }
local GLYPHED: { [string]: boolean } = { input = true, approval = true, failed = true, limited = true }
-- (Where a chat's glyph sits: up and right of its middle.)
local BADGE_AT = 10.5

local T_NAME: any = { size = 11.5, baseline = "top", align = "center" }
local T_HUB: any = { size = 12.5, weight = 600, baseline = "top", align = "center" }
local T_NAME_BASE, T_HUB_BASE = T_NAME.size, T_HUB.size
-- (A fold's count, in its ring.)
local T_FOLD: any = { size = 11, weight = 600, baseline = "middle", align = "center" }
local T_NAME_HALO: any = table.clone(T_NAME)
local T_HUB_HALO: any = table.clone(T_HUB)
-- A name's halo: its text again in the page's colour, these offsets round
-- it (a thread's four, fine; a fixed one's eight, fuller).
local HALO_NAME = { -1, -1, 1, -1, -1, 1, 1, 1 }
local HALO_FIXED = { -1.4, 0, 1.4, 0, 0, -1.4, 0, 1.4, -1, -1, 1, -1, -1, 1, 1, 1 }
local M_NAME = { size = 11.5 }
local M_HUB = { size = 12.5, weight = 600 }
-- (The same, in world units at the names' scale: on screen, always the
-- sizes above.)
local M_NAME_S: any = table.clone(M_NAME)
local M_HUB_S: any = table.clone(M_HUB)
local function name_opts(hub: boolean, k: number): any
	local o = if hub then M_HUB_S else M_NAME_S
	o.size = (if hub then M_HUB.size else M_NAME.size) * k
	return o
end
-- (Each drawn or measured in the interface's font: its `font` set as the
-- field draws, halos and measures alike, so a name's box is its text's.)
local FONTED: { any } = { T_NAME, T_HUB, T_FOLD, T_NAME_HALO, T_HUB_HALO, M_NAME_S, M_HUB_S }
local DASH = { dash = { 4, 4 } }
local ROUND = { cap = "round" :: "round", join = "round" :: "round" }


-- The pivot's switch: orchestrators as the hubs, or machines.
function M.Pivot(): Node
	return Segmented {
		id = "orch-force-pivot",
		value = M.pivot,
		label = locale.t("ds.orch.map.pivot"),
		options = {
			{ value = "orchestrator", label = locale.t("ds.orch.map.pivot_orchestrators") },
			{ value = "machine", label = locale.t("ds.orch.map.pivot_machines") },
		},
	}
end

M.View = ui.component(function(props: {
	world: () -> any,
	chat: (id: string) -> any,
	comms: () -> { any },
	on_open_chat: (id: string) -> (),
	on_open_orchestrator: (id: string) -> (),
	menu: ((id: string) -> { any }?)?,
	register: ((key: string, open: ((id: string) -> boolean)?) -> ())?,
	-- Marks these chats done as read (the space's menu), with its Undo.
	mark_read: ((ids: { string }) -> ())?,
	-- Archives every closed board card (the space's menu), with its Undo.
	archive_done: { count: () -> number, run: () -> () }?,
	-- Progress's row of a chat (its note, steps, ETA), for the hover card.
	progress: ((id: string) -> any)?,
	-- Shows a board card (the hover card's Open card).
	on_open_card: ((item: string) -> ())?,
	-- Resumes a paused card (the hover card's Resume).
	on_resume_card: ((item: string) -> ())?,
	-- The field's height, where the Map's room decides it (a full page);
	-- else about 0.62 of its width.
	height: (() -> number)?,
	-- The pivot shown by the host, out of the field (`M.Pivot`, in the
	-- Control room's Map head): none in the field's corner.
	pivot_outside: boolean?,
}): Node
	local width = ui.use_state(0)
	-- (The field's height as last worked out: read where nothing should
	-- follow it.)
	local field_h_seen = 0
	local function field_h(): number
		local h
		local forced = M.field_height:get()
		if type(forced) == "number" and forced > 0 then
			h = forced
		elseif props.height then
			h = math.max(M.MIN_FIELD_H, props.height())
		else
			h = math.clamp(math.floor(width:get() * 0.62), 420, 760)
		end
		field_h_seen = h
		return h
	end
	local view = ui.use_state({ x = 0, y = 0, zoom = 1 })
	-- (Bumped by each zoom: the names' rescale waits for it to settle.)
	local zoom_req = ui.use_state(0)
	-- (Bumped when a pivot's own view is put back: what's drawn culled anew.)
	local view_reset = ui.use_state(0)
	local moved_view = false

	-- On screen: in view, in a window that shows. Off screen nothing runs.
	local in_view = ui.use_state(false)
	local function window_shown(): boolean
		local ok, shown = pcall(function()
			return ui.window.shown:get()
		end)
		return not ok or shown ~= false
	end
	local function window_shown_now(): boolean
		local ok, shown = pcall(function()
			return ui.window.shown:peek()
		end)
		return not ok or shown ~= false
	end
	local function on_screen(): boolean
		return in_view:get() and window_shown()
	end
	local function on_screen_now(): boolean
		return in_view:peek() and window_shown_now()
	end

	-- (Counts for tests and numbers, published once a frame.)
	local counts: any = { relayouts = 0, relayout_ms = 0, layouts = 0, resize_fits = 0, unfolds = 0, corner_replaces = 0, pin_clicks = 0, rescales = 0, leaders = 0, name_size = 0, label_halos = 0, names = 0, names_ms = 0, prunes = 0, pruned = 0, pins = 0, status = 0, rings = 0, builds = 0, wakes = 0, steps = 0, draws = 0, overlay = 0, frames = 0, settled = 0, settle_ms = 0, first_ms = 0, nodes = 0, drawn = 0, worst_ms = 0 }
	local dirty = ui.use_state(false)
	local function count(key: string, by: number?)
		counts[key] += by or 1
		if not dirty:peek() then
			dirty:set(true)
		end
	end
	ui.effect(function()
		if dirty:get() then
			ui.after(0, function()
				M.stats:set(table.clone(counts))
				dirty:set(false)
			end)
		end
	end)

	-- What's shown: the model, its sim; `version` bumps when they change
	-- (a new model, or one settled: the markers follow it then, never a
	-- frame of the settling).
	local fmodel: fm.Model = fm.build({}, {}, 0)
	local s: sim.Sim = sim.new({}, {}, 7)
	local version = ui.use_state(0)
	-- Drawn now (the settling draws every few frames).
	local tick = ui.use_state(0)
	local settled = ui.use_state(true)
	-- Where things rest: bumped when the web settles (its shapes, names and
	-- markers made again for where they now are).
	local geo = ui.use_state(0)
	-- The overlay's frames (what moves, what's lit, the dots), and the
	-- working rings' steps.
	local ptick = ui.use_state(0)
	local status_tick = ui.use_state(0)
	-- Each marker's own title's version (a rename wakes that marker alone).
	local title_versions: { [string]: State<number> } = {}
	local run = ui.use_state(0)
	local woke_at = 0
	local holding = false
	-- (A node dragged since the web was last laid out: the view isn't fitted
	-- again for its settling.)
	local dragged_since = false
	local first_pending = false
	local open_t0 = os.clock()

	-- The chats as of the last world, for states (never a world built
	-- while drawing).
	local chats_now: { [string]: any } = {}
	local function state_of(id: string): string
		return model.status_of(chats_now[id])
	end
	-- (Which threads are named now: names placed again as this changes.)
	local NAMED: { [string]: boolean } = { working = true, waiting = true, input = true, approval = true, failed = true, limited = true }
	local named_key = ""
	-- (Set with the names, below.)
	local names_dirty_req: () -> () = function() end
	local function named_now(): string
		local out = {}
		for _, n in fmodel.nodes do
			if n.kind == "chat" and n.folded == nil and NAMED[state_of(n.id)] then
				table.insert(out, n.id)
			end
		end
		return table.concat(out, ",")
	end

	-- Fitting the view to the web: its box in the field, at most 1.4x.
	-- (The names too, once placed: none cut by the field's edge.)
	local fit_names: { [number]: labels.Label } = {}
	-- (A fit's zoom: the names placed again at it, however near the last;
	-- a wheel's step only past 2%.)
	local fitted = false
	local function fit()
		local bx0, by0, bx1, by1 = sim.bounds(s)
		local x0: number, y0: number, x1: number, y1: number = bx0, by0, bx1, by1
		local any_name = false
		for _, lab in fit_names do
			any_name = true
			local l: labels.Label = lab
			x0, y0, x1, y1 = math.min(x0, l.x0), math.min(y0, l.y0), math.max(x1, l.x1), math.max(y1, l.y1)
		end
		local w, h = math.max(1, width:peek()), field_h()
		local pad = if any_name then 24 else 70
		local z = math.clamp(math.min((w - pad * 2) / math.max(1, x1 - x0), (h - pad * 2 - 30) / math.max(1, y1 - y0)), MIN_FIT, 1.4)
		local vx, vy = w / 2 - (x0 + x1) / 2 * z, (h - 30) / 2 - (y0 + y1) / 2 * z
		view:set({ x = vx, y = vy, zoom = z })
		fitted = true
		-- (Where the fitted web stands in the field, for tests: x0, y0, x1, y1.)
		counts.fit_box = { vx + x0 * z, vy + y0 * z, vx + x1 * z, vy + y1 * z, w, h }
		zoom_req:set(zoom_req:peek() + 1)
		counts.zoom = z
		count("frames", 0)
	end

	-- Settled: kept (by node), drawn, the markers to their places.
	local function done_settling()
		counts.settled += 1
		counts.settle_ms = (os.clock() - woke_at) * 1000
		-- (Kept for every node seen, so a node shown again, or another
		-- world's, opens where it was; at most PLACES_MAX, the web's own
		-- first.)
		local kept = table.clone(M.places_of():peek() or {})
		local n_kept = 0
		for _ in kept do
			n_kept += 1
		end
		if n_kept > PLACES_MAX then
			kept = {}
		end
		for id, at in sim.positions(s) do
			kept[id] = at
		end
		M.places_of():set(kept :: any)
		-- (Fitted after a web's own settling, never after a drag: what's
		-- shown stays where it is.)
		if not moved_view and not dragged_since then
			fit()
		end
		settled:set(true)
		geo:set(geo:peek() + 1)
		tick:set(tick:peek() + 1)
		-- (The overlay drawn once more, without what moved: its last frame of
		-- the settling would stay over the settled drawing.)
		ptick:set(ptick:peek() + 1)
		count("frames", 0)
	end

	-- The settling: a few milliseconds a frame, drawn every few frames;
	-- stopped off screen (taken up again when back).
	ui.effect(function()
		if run:get() == 0 or not on_screen() then
			return
		end
		if sim.still(s) then
			return
		end
		local frames = 0
		ui.every(16, function(): boolean?
			-- (Settled already, by a let go: nothing left. Unpin all easing
			-- its own way: nothing to step.)
			if not on_screen_now() or settled:peek() or easing then
				return false
			end
			local f0 = os.clock()
			local steps0 = s.steps
			-- (A node held by the pointer: a short relaxation a frame round
			-- it, and never at rest while it's held.)
			local still
			if holding then
				local t0 = os.clock()
				local n = 0
				repeat
					sim.step(s)
					n += 1
				until n >= DRAG_STEPS or os.clock() - t0 >= DRAG_BUDGET
				still = false
			else
				still = sim.run(s, STEP_BUDGET, os.clock)
			end
			count("steps", s.steps - steps0)
			frames += 1
			count("frames")
			counts.worst_ms = math.max(counts.worst_ms, (os.clock() - f0) * 1000)
			-- (A long settling, past MAX_STEPS since waking: held where it is.)
			if not still and not holding and s.steps - counts.wake_steps > sim.MAX_STEPS then
				sim.sleep(s)
				still = true
			end
			if still then
				done_settling()
				return false
			end
			-- (What moves is the overlay's: drawn each frame, alone; the
			-- rest stands drawn.)
			ptick:set(ptick:peek() + 1)
			return nil
		end)
	end)
	counts.wake_steps = 0
	local function wake_down(i: number)
		sim.wake_down(s, i)
		counts.wake_steps = s.steps
		woke_at = os.clock()
		count("wakes")
		settled:set(false)
		tick:set(tick:peek() + 1)
		run:set(run:peek() + 1)
	end
	local function wake(ids: { number }?)
		sim.wake(s, ids)
		counts.wake_steps = s.steps
		woke_at = os.clock()
		count("wakes")
		settled:set(false)
		-- (The rest drawn once without what's awake: that's the overlay's
		-- while it moves.)
		tick:set(tick:peek() + 1)
		run:set(run:peek() + 1)
	end

	-- A new model when what's shown changes: the same nodes and links, its
	-- states and names taken in place; else a new web, from where its
	-- nodes were (this one, else kept), waking only what's new and round it.
	-- The sweep of places and pins (M.prune), a while after the web last
	-- changed shape on data loaded whole: a world that's replaced at once
	-- (opening on a sample, a reconnect's first answer) never sweeps.
	local prune_req = ui.use_state(0)
	local prune_world: any, prune_model: any = nil, nil
	ui.effect(function()
		if prune_req:get() == 0 then
			return
		end
		ui.after(PRUNE_MS, function()
			if prune_world and prune_world.loaded == true then
				count("prunes")
				counts.pruned += M.prune(prune_world, prune_model)
			end
		end)
	end)
	-- A pivot's kept view, if it was made for the field as it is now.
	local function kept_view(pivot: string): any
		local kept = (M.views:peek() or {})[pivot]
		if type(kept) ~= "table" or type(kept.zoom) ~= "number" or type(kept.w) ~= "number" or type(kept.h) ~= "number" then
			return nil
		end
		if math.abs(kept.w - width:peek()) > 1 or math.abs(kept.h - field_h()) > 1 then
			return nil
		end
		return kept
	end
	local built_pivot: string? = nil
	-- (The field the web was laid out for, this pivot's: laid out again,
	-- fresh, when the field changes by more than LAYOUT_SLACK.)
	local function same_frame(f: any, w: number, h: number): boolean
		return type(f) == "table" and f.v == LAYOUT_V and type(f.w) == "number" and type(f.h) == "number"
			and math.abs(w / math.max(1, f.w) - 1) <= LAYOUT_SLACK and math.abs(h / math.max(1, f.h) - 1) <= LAYOUT_SLACK
	end
	-- (Asked by Unpin all: the web laid out afresh, as on a cold start,
	-- nothing kept of where it was.)
	local fresh_req = false
	-- (Unpin all's easing under way: the settling stands aside.)
	local easing = false
	local function rebuild(world: any, comms: { any })
		local pivot = M.pivot:peek()
		-- (Not before the field is laid out: the web is laid out for it.)
		if width:peek() < 50 then
			return
		end
		local fw0, fh0 = width:peek(), field_h()
		local frame_ok = not fresh_req and same_frame((M.layouts:peek() or {})[pivot], fw0, fh0)
		local next_m = fm.build(world, comms, world.clock or os.time(), pivot, { open = M.open_folds:peek() or {} })
		if next_m.sig == fmodel.sig and frame_ok then
			-- The same web: what changed taken in place. A state alone (a
			-- live push): the status layer drawn again, nothing else; a
			-- name, a fade, a colour, a message in flight: the rest too.
			local marks, colours = #next_m.arcs ~= #fmodel.arcs, false
			-- (Names alone: the drawing again and each renamed node's own
			-- label, not every node's place and label.)
			local renamed: { string } = {}
			fmodel.arcs = next_m.arcs
			for i, n in next_m.nodes do
				local o = fmodel.nodes[i]
				if o.fade ~= n.fade or o.provider ~= n.provider then
					marks = true
				end
				if o.title ~= n.title then
					table.insert(renamed, n.id)
				end
				if o.hue ~= n.hue or o.device ~= n.device then
					colours = true
				end
				o.title, o.fade, o.done, o.total, o.hue, o.device, o.provider, o.folded = n.title, n.fade, n.done, n.total, n.hue, n.device, n.provider, n.folded
			end
			fmodel.machines = next_m.machines
			if colours or marks then
				version:set(version:peek() + 1)
				tick:set(tick:peek() + 1)
			elseif #renamed > 0 then
				ui.batch(function()
					for _, id in renamed do
						local v = title_versions[id]
						if v then
							v:set(v:peek() + 1)
						end
					end
					tick:set(tick:peek() + 1)
				end)
			end
			status_tick:set(status_tick:peek() + 1)
			-- (A thread come to work or gone quiet: named, or not, from now.)
			if named_now() ~= named_key then
				names_dirty_req()
			end
			return
		end
		count("builds")
		local t0 = os.clock()
		local nodes: { sim.Node } = table.create(#next_m.nodes) :: any
		for i, n in next_m.nodes do
			nodes[i] = { id = n.id, parent = if n.parent > 0 then n.parent else nil, mass = if n.kind == "brain" then 4 elseif n.kind == "orchestrator" or n.kind == "machine" then 2.5 else 1, fixed = n.kind == "brain" }
		end
		local links: { sim.Link } = table.create(#next_m.links) :: any
		for i, l in next_m.links do
			links[i] = { a = l.a, b = l.b, strong = l.strong, hub = l.hub }
		end
		-- (Laid out for the field: each crew round its hub, wider and roomier
		-- as it grows; each hub as close in as its crew lets it; the first two
		-- along the diagonal of a field near square; then the whole web
		-- stretched to the field's room each way. Closer for a crowded web,
		-- its nodes never drawn smaller.)
		local fw, fh = math.max(1, width:peek()), field_h()
		local dense = math.clamp(1 - (#nodes - 60) / 400, 0.7, 1)
		local next_s = sim.new(nodes, links, 7, { aspect = fw / fh, dense = dense, wide = true, space = true, tight = true, turn = true, flat = true, even = true })
		-- (Where they were: this web, else kept from before; laid out for
		-- another field (or by an older layout), only what was pinned there.)
		local from: { [string]: any } = table.clone(M.places_of():peek() or {})
		-- (The web as it stands, on the same pivot: a pivot's own places
		-- are never the other's.)
		if pivot == built_pivot and not fresh_req then
			for i = 1, s.n do
				from[s.ids[i]] = { s.x[i], s.y[i] }
			end
		end
		if not frame_ok then
			local pins = M.pins_of():peek() or {}
			for id in table.clone(from) do
				if not pins[id] then
					from[id] = nil
				end
			end
			M.layouts:set_key({ pivot }, { w = fw0, h = fh0, v = LAYOUT_V })
			count("layouts")
		end
		-- (A pivot opened: its own view as it was left, at the field's size
		-- it was left at; else fitted to its web once it rests; the other's
		-- left as it is.)
		if pivot ~= built_pivot then
			local kept = kept_view(pivot)
			if kept then
				view:set({ x = kept.x, y = kept.y, zoom = kept.zoom })
				zoom_req:set(zoom_req:peek() + 1)
				view_reset:set(view_reset:peek() + 1)
				counts.zoom = kept.zoom
				moved_view = true
			else
				moved_view = false
			end
		end
		built_pivot = pivot
		-- (Stretched to the field: worked out again only where something is
		-- placed afresh; everything where it was, the last stretch kept.)
		local kept_frame = (M.layouts:peek() or {})[pivot]
		local all_kept = frame_ok and type(kept_frame) == "table" and type(kept_frame.fx) == "number"
		if all_kept then
			for _, nd in nodes do
				if not from[nd.id] then
					all_kept = false
					break
				end
			end
		end
		if all_kept then
			next_s.fx, next_s.fy = kept_frame.fx, kept_frame.fy
			sim.reach_hubs(next_s)
		else
			sim.stretch(next_s, fw, fh - 30, STRETCH_PAD)
			M.layouts:set_key({ pivot }, { w = fw0, h = fh0, v = LAYOUT_V, fx = next_s.fx, fy = next_s.fy })
		end
		local fresh = sim.place(next_s, from)
		-- (Pinned ones held where they were dropped; a pin of a node not
		-- shown kept for when it is, till the data says it's gone.)
		for id in M.pins_of():peek() or {} do
			local i = next_s.index[id]
			if i then
				sim.pin(next_s, i, true)
			end
		end
		-- (The data loaded whole, never a world still loading: the places
		-- and pins of what's archived or gone from it go, the web's own
		-- kept.)
		-- (Loading again: a sweep due for the world before is called off.)
		prune_world, prune_model = if world.loaded == true then world else nil, next_m
		prune_req:set(prune_req:peek() + 1)
		local old_m = fmodel
		fmodel = next_m
		s = next_s
		M.current = { sim = s, model = fmodel }
		chats_now = world.chats or {}
		counts.nodes = s.n
		-- What to wake: all, on a cold start (most new); else what's new,
		-- what lost or gained a link, and their neighbours; nothing when
		-- all were where they are.
		if fresh > s.n / 2 then
			wake(nil)
		else
			local woke: { number } = {}
			local had: { [string]: number } = {}
			for _, l in old_m.links do
				local a, b = old_m.nodes[l.a].id, old_m.nodes[l.b].id
				had[if a < b then `{a}|{b}` else `{b}|{a}`] = 1
			end
			-- (A new node wakes with its neighbours; a new weak link wakes
			-- its two ends. A new node's link to its parent wakes the node,
			-- not the parent's whole crew.)
			local touched: { [number]: boolean } = {}
			for _, l in fmodel.links do
				local a, b = fmodel.nodes[l.a].id, fmodel.nodes[l.b].id
				-- (Formed between two already in the web: a world new to it
				-- opens where its places were kept.)
				if not l.strong and old_m.index[a] and old_m.index[b] and not had[if a < b then `{a}|{b}` else `{b}|{a}`] then
					touched[l.a] = true
					touched[l.b] = true
				end
			end
			-- (New to the web but with a place kept: where it rests already.)
			for i = 1, s.n do
				if s.fresh[i] then
					touched[i] = true
				end
			end
			for i in touched do
				table.insert(woke, i)
			end
			table.sort(woke)
			if #woke > 0 then
				wake(woke)
			else
				sim.sleep(s)
				settled:set(true)
				ptick:set(ptick:peek() + 1)
			end
		end
		counts.build_ms = (os.clock() - t0) * 1000
		if not moved_view and (first_pending or fresh == 0) then
			fit()
		end
		version:set(version:peek() + 1)
		tick:set(tick:peek() + 1)
	end

	ui.effect(function()
		if not on_screen() then
			return
		end
		local world = props.world()
		local comms = props.comms() or {}
		chats_now = world.chats or {}
		width:get()
		M.pivot:get()
		M.open_folds:get()
		rebuild(world, comms)
	end)

	-- The palette, once per theme and model: no string made while drawing.
	local pal: any = nil
	local pal_theme: any, pal_ver = nil, -1
	-- Each node's fill (its machine's colour, faded with it), its mark's
	-- ink on it, the strong line to it (its orchestrator's hue), an
	-- orchestrator's outline (its hue).
	local node_fill: { string } = {}
	local node_mark: { string } = {}
	local node_line: { string } = {}
	local node_edge: { [number]: string } = {}
	local function is_dark(): boolean
		local ink = kit.ink("text.primary")
		local r, g, b = tonumber(string.sub(ink, 2, 3), 16) or 0, tonumber(string.sub(ink, 4, 5), 16) or 0, tonumber(string.sub(ink, 6, 7), 16) or 0
		return r + g + b > 384
	end
	-- A machine's colour, by its place among the machines (the same each
	-- time for the same machines).
	local function machine_fills(): { [string]: string }
		local fills = fpal.machines(is_dark())
		local out: { [string]: string } = {}
		for k, m in fmodel.machines do
			out[m.id] = fills[(k - 1) % #fills + 1]
		end
		return out
	end
	local function alpha(hex: string, a: number): string
		return string.sub(hex, 1, 7) .. string.format("%02x", math.clamp(math.floor(a * 255 + 0.5), 0, 255))
	end
	-- An orchestrator's hue as a soft fill (the machines' tone), by theme.
	local soft_made: { [string]: string } = {}
	local function soft_hue(h: number): string
		local key = `{ui.theme.current:peek()}/{h}`
		local kept = soft_made[key]
		if not kept then
			local _, _, deg = fpal.hue_of(string.sub(hue.canvas(h, 1), 1, 7))
			local tone = if is_dark() then fpal.TONE.dark else fpal.TONE.light
			kept = fpal.oklch(tone.l, tone.c, deg)
			soft_made[key] = kept
		end
		return kept
	end
	local function palette(): any
		local theme = ui.theme.current:get()
		local ver = version:get()
		if pal and pal_theme == theme and pal_ver == ver then
			return pal
		end
		pal_theme, pal_ver = theme, ver
		local dark = is_dark()
		pal = {
			dark = dark,
			fg = kit.ink("text.primary", 0.92),
			secondary = kit.ink("text.primary", 0.6),
			fold_ring = kit.ink("text.primary", 0.35),
			bg = kit.ink("background"),
			brain = kit.ink("text.primary", if dark then 0.88 else 0.82),
			-- (A node on no machine known: a plain fill.)
			body = kit.ink("text.primary", if dark then 0.2 else 0.14),
			idle = kit.ink("text.primary", 0.25),
			weak = kit.ink("text.primary", 0.14),
			-- (A weak link's dashed curve, idle; with a message in flight, `live`.)
			weak_curve = kit.ink("text.primary", 0.3),
			-- (A strong link to a thread no orchestrator leads: structural,
			-- solid, never as faint as the dashed talk.)
			own_line = kit.ink("text.primary", 0.32),
			live = kit.ink("text.primary", 0.78),
			ask = kit.ink("zeron.status.input"),
			approval = kit.ink("zeron.status.approval"),
			done = kit.ink("zeron.status.done"),
			failed = kit.ink("zeron.status.failed"),
			limited = kit.ink("zeron.status.limited"),
			-- (A name's halo: the page's colour, a touch see-through on the
			-- frosted glass.)
			halo = kit.ink("background", 0.85),
			-- (A name's pointer to its mark: fine, faint, never a link.)
			leader = kit.ink("text.primary", 0.35),
			lit = kit.ink("text.primary", 0.85),
			-- (A fading chat's ring, by its strength in tenths.)
			fade = {},
		}
		for k = 1, 10 do
			pal.fade[k] = kit.ink("text.primary", 0.25 * k / 10)
		end
		table.clear(node_fill)
		table.clear(node_mark)
		table.clear(node_line)
		table.clear(node_edge)
		local fills = machine_fills()
		local by_machine = M.pivot:peek() ~= "machine"
		for i, n in fmodel.nodes do
			local a = if n.kind == "chat" then n.fade / 10 else 1
			-- (Its machine's colour; on the machines pivot, a thread's its
			-- orchestrator's hue, soft, and a machine hub its own colour.)
			local f = if by_machine or n.kind == "machine" then fills[n.device or ""] else (if n.hue then soft_hue(n.hue) else nil)
			if f then
				node_fill[i] = alpha(f, a)
				node_mark[i] = alpha(fpal.mark_ink(f), a)
			else
				node_fill[i] = pal.body
				node_mark[i] = alpha(pal.fg, a)
			end
			node_line[i] = if n.hue then hue.canvas(n.hue, if n.kind == "orchestrator" then 0.55 else 0.5) elseif n.kind == "machine" and f then alpha(f, 0.6) else pal.own_line
			if n.kind == "orchestrator" then
				node_edge[i] = if n.hue then hue.canvas(n.hue, 1) else pal.secondary
			elseif n.kind == "machine" then
				node_edge[i] = pal.secondary
			end
		end
		return pal
	end

	-- The settled web's drawing, made once when it rests (its shapes, its
	-- marks, its names and where they go): never a frame of the settling,
	-- which draws plain discs.
	local shapes: { [number]: any } = {}
	local marks: { [number]: { { any } } } = {}
	local hub_shape: { [number]: string } = {}
	local rings: { [number]: any } = {}
	-- (Each node's name, where it goes: ds/orch_force_labels.)
	local labs: { [number]: labels.Label } = {}
	local labs_by_id: { [string]: labels.Label } = {}
	local made_for = -1
	-- (The model the shapes were made for: still right for what isn't
	-- moving while something is.)
	local made_version = -1
	local function crew_of(i: number): number
		local crew = 0
		for _, j in s.nbrs[i] do
			if s.parent[j] == i then
				crew += 1
			end
		end
		return crew
	end
	-- Every name, placed (ds/orch_force_labels): the Brain's and the
	-- orchestrators' fixed under their marks, the threads' round theirs, the
	-- ones whose node didn't move where they were while still free.
	local NAME_RANK: { [string]: number } = { input = 0, approval = 0, failed = 1, limited = 1, working = 2, waiting = 2, done = 3 }
	local names_job: any = nil
	-- The scale names are placed and drawn at (world units an on-screen
	-- point), and whether the zoom has moved off it since.
	local names_k = 1
	local names_dirty = false
	names_dirty_req = function()
		names_dirty = true
		tick:set(tick:peek() + 1)
	end
	-- The field's own controls in its corners (the legend bottom left, the
	-- pivot bottom right, Fit top right): their sizes as laid out, and the
	-- room each takes (field points, a little round it). No name goes
	-- there: they're placed clear of it for the view at the time, and placed
	-- again once a moved view (a pan, a zoom, Fit) settles with one under.
	local CORNER_PAD = 4
	local corner_size: { [string]: { w: number, h: number } } = {}
	local corner_ver = ui.use_state(0)
	local names_for_corners = false
	local names_after_fit = false
	local function corners(): { { number } }
		local w, h = math.max(1, width:peek()), field_h()
		local out: { { number } } = {}
		local function add(x0: number, y0: number, x1: number, y1: number)
			table.insert(out, { x0 - CORNER_PAD, y0 - CORNER_PAD, x1 + CORNER_PAD, y1 + CORNER_PAD })
		end
		local lg, pv, ft = corner_size.legend, corner_size.pivot, corner_size.fit
		if lg and lg.w > 0 then
			add(10, h - 8 - lg.h, 10 + lg.w, h - 8)
		end
		if pv and pv.w > 0 then
			add(w - 8 - pv.w, h - 6 - pv.h, w - 8, h - 6)
		end
		if ft and ft.w > 0 then
			add(w - 8 - ft.w, 8, w - 8, 8 + ft.h)
		end
		return out
	end
	local function reserved_world(): { { number } }
		local v = view:peek()
		local out: { { number } } = {}
		for _, r in corners() do
			table.insert(out, { (r[1] - v.x) / v.zoom, (r[2] - v.y) / v.zoom, (r[3] - v.x) / v.zoom, (r[4] - v.y) / v.zoom })
		end
		return out
	end
	local function measured(which: string, size: { w: number, h: number })
		local was = corner_size[which]
		if not was or math.abs(was.w - size.w) >= 1 or math.abs(was.h - size.h) >= 1 then
			corner_size[which] = { w = size.w, h = size.h }
			corner_ver:set(corner_ver:peek() + 1)
		end
	end
	-- (Whether a name placed lies under one, in this view.)
	local function corners_covered(): boolean
		local rs = reserved_world()
		for _, lab in labs do
			local l: labels.Label = lab
			for _, r in rs do
				if l.x0 < r[3] and l.x1 > r[1] and l.y0 < r[4] and l.y1 > r[2] then
					return true
				end
			end
		end
		return false
	end
	-- (A zoom, settled ZOOM_SETTLE_MS: the names placed again at its scale;
	-- never a wheel step's frame.)
	ui.effect(function()
		if zoom_req:get() == 0 then
			return
		end
		ui.after(ZOOM_SETTLE_MS, function()
			local k = 1 / math.max(0.05, view:peek().zoom)
			local refit = fitted
			fitted = false
			if math.abs(k - names_k) / names_k > (if refit then 0.001 else 0.02) then
				names_dirty = true
				count("rescales")
				tick:set(tick:peek() + 1)
			end
		end)
	end)
	local names_ms = 0
	-- (Each text's width, kept: measured once.)
	local name_widths: { [string]: number } = {}
	-- The font the names are measured and drawn in: the interface's, read
	-- as the field draws (so it draws again once one's chosen, or the
	-- theme's changes). Another: every width measured again, every name
	-- placed afresh.
	local names_font: string? = nil
	local function fonted()
		local f = look.interface_family()
		if f == names_font then
			return
		end
		for _, t in FONTED do
			t.font = f
		end
		if names_font ~= nil then
			table.clear(name_widths)
			table.clear(labs_by_id)
			names_dirty = true
		end
		names_font = f
	end
	-- A slice of the threads' names (NAME_SLICE seconds); another frame for
	-- the rest, till all are placed.
	-- (Defined with the view, below.)
	local recull: () -> () = function() end
	local names_tick = -1
	local function names_ran_this_tick(): boolean
		return names_tick == tick:peek()
	end
	local function run_names(c: any)
		local job = names_job
		if not job then
			return
		end
		names_tick = tick:peek()
		local t0 = os.clock()
		local done = labels.run(job, NAME_SLICE, function(t: string, hub: boolean): number
			return (c:measure_text(t, name_opts(hub, names_k)))
		end)
		names_ms += (os.clock() - t0) * 1000
		if not done then
			ui.after(0, function()
				if names_job == job then
					tick:set(tick:peek() + 1)
				end
			end)
			return
		end
		names_job = nil
		counts.names_ms = names_ms
		count("names")
		fit_names = job.out
		-- (Fitted again round the names, as after its own settling: never
		-- once the view's been moved or a node dragged, nor when they were
		-- placed again only to clear the field's controls.)
		-- (Placed once more at the zoom it settled on: fitted round them
		-- again, nothing placed again after.)
		if job.after_fit and not moved_view and not dragged_since then
			fit()
			recull()
		end
		if not moved_view and not dragged_since and not job.for_corners and not job.after_fit then
			fit()
			recull()
			-- (Fitted round them, the zoom moved a little: placed once more at
			-- its scale, not fitted again.)
			local k = 1 / math.max(0.05, view:peek().zoom)
			if math.abs(k - names_k) / names_k > 0.003 then
				names_dirty = true
				names_after_fit = true
				tick:set(tick:peek() + 1)
			end
		end
		table.clear(labs_by_id)
		local list = {}
		for i, lab in job.out do
			labs_by_id[fmodel.nodes[i].id] = lab
			table.insert(list, { id = fmodel.nodes[i].id, kind = fmodel.nodes[i].kind, x0 = lab.x0, y0 = lab.y0, x1 = lab.x1, y1 = lab.y1, lines = lab.lines, leader = lab.leader })
		end
		if M.current then
			M.current.labels = list
			-- (For tests: the view now, and the controls' room in the field.)
			M.current.live = function(): (any, { { number } })
				return view:peek(), corners()
			end
		end
	end
	local function place_names(c: any)
		named_key = named_now()
		local nodes = {}
		for i, n in fmodel.nodes do
			local p = n.parent
			table.insert(nodes, {
				id = n.id,
				kind = n.kind,
				x = s.x[i],
				y = s.y[i],
				r = if n.kind == "brain" then R_BRAIN elseif n.kind == "chat" then R_RING else R_HUB,
				title = if n.kind == "brain" then locale.s("ds.orch.map.brain") else (n.title or ""),
				hx = if p > 0 then s.x[p] else nil,
				hy = if p > 0 then s.y[p] else nil,
				rank = if n.kind == "chat" then (NAME_RANK[state_of(n.id)] or 4) else 0,
				-- (Named while it's at work, waiting or asking; an idle or
				-- finished one where there's room once those are placed (else
				-- on its card as the pointer rests on it); a fold never.)
				quiet = n.folded ~= nil,
				spare = n.kind == "chat" and n.folded == nil and not NAMED[state_of(n.id)],
			})
		end
		local links = {}
		for _, l in fmodel.links do
			table.insert(links, { a = l.a, b = l.b, ax = s.x[l.a], ay = s.y[l.a], bx = s.x[l.b], by = s.y[l.b] })
		end
		local ts = os.clock()
		-- (At this zoom: names keep their size on screen. A new scale: every
		-- name placed afresh, its widths measured again.)
		local k = 1 / math.max(0.05, view:peek().zoom)
		if math.abs(k - names_k) > 1e-6 then
			table.clear(name_widths)
			table.clear(labs_by_id)
			names_k = k
		end
		names_dirty = false
		names_job = labels.start({
			scale = names_k,
			nodes = nodes,
			links = links,
			reserved = reserved_world(),
			prev = labs_by_id,
			widths = name_widths,
			measure = function(t: string, hub: boolean): number
				return (c:measure_text(t, name_opts(hub, names_k)))
			end,
		})
		names_job.for_corners = names_for_corners
		names_for_corners = false
		names_job.after_fit = names_after_fit
		names_after_fit = false
		names_ms = 0
		counts.names_start_ms = (os.clock() - ts) * 1000
		-- (The fixed ones at once; the threads' a slice a frame, from here.)
		labs = names_job.out
		run_names(c)
	end
	local function make(c: any)
		local key = version:peek() * 100000 + geo:peek()
		if made_for == key or not settled:peek() then
			return
		end
		made_for = key
		made_version = version:peek()
		local tm = os.clock()
		table.clear(shapes)
		table.clear(marks)
		table.clear(hub_shape)
		table.clear(rings)
		for i, n in fmodel.nodes do
			local x, y = s.x[i], s.y[i]
			if n.kind == "brain" then
				shapes[i] = draw.shape("ghostish", x, y, draw.BRAIN_D)
			elseif n.kind == "machine" then
				hub_shape[i] = MACHINE_SHAPE
				shapes[i] = { draw.shape(MACHINE_SHAPE, x, y, draw.HUB_D), draw.shape(MACHINE_SHAPE, x, y, draw.HUB_GAP_D), draw.shape(MACHINE_SHAPE, x, y, draw.HUB_FILL_D) }
			elseif n.kind == "orchestrator" then
				local shape = draw.cookie_of(crew_of(i))
				hub_shape[i] = shape
				shapes[i] = { draw.shape(shape, x, y, draw.HUB_D), draw.shape(shape, x, y, draw.HUB_GAP_D), draw.shape(shape, x, y, draw.HUB_FILL_D) }
				local mk = draw.mark_of(n.provider)
				if mk then
					marks[i] = draw.mark(mk, x, y, draw.mark_hub(shape))
				end
			else
				local mk = draw.mark_of(n.provider)
				if mk then
					marks[i] = draw.mark(mk, x, y, draw.MARK_CHAT)
				end
				rings[i] = ui.path():arc(x, y, R_RING, 0, 360)
			end
		end
		counts.make_ms = (os.clock() - tm) * 1000
		local tp = os.clock()
		place_names(c)
		counts.place_ms = (os.clock() - tp) * 1000
	end
	local names_shown = ui.computed(function(): boolean
		return view:get().zoom >= NAMES_ZOOM
	end)

	-- What's drawn: the view's reach (world), a field past it each way;
	-- drawn again only when the view nears its edge.
	local cull = ui.use_state({ x0 = -1e9, y0 = -1e9, x1 = 1e9, y1 = 1e9 })
	ui.effect(function()
		if view_reset:get() > 0 then
			cull:set({ x0 = -1e9, y0 = -1e9, x1 = 1e9, y1 = 1e9 })
		end
	end)
	recull = function()
		local v = view:peek()
		local w, h = math.max(1, width:peek()), field_h()
		local wx0, wy0 = -v.x / v.zoom, -v.y / v.zoom
		local wx1, wy1 = (w - v.x) / v.zoom, (h - v.y) / v.zoom
		local b = cull:peek()
		if wx0 >= b.x0 and wy0 >= b.y0 and wx1 <= b.x1 and wy1 <= b.y1 and (b.x1 - b.x0) <= 4 * (wx1 - wx0) then
			return
		end
		local dw, dh = wx1 - wx0, wy1 - wy0
		cull:set({ x0 = wx0 - dw / 2, y0 = wy0 - dh / 2, x1 = wx1 + dw / 2, y1 = wy1 + dh / 2 })
	end

	-- The drawing (world space; each band of the field a canvas of its own,
	-- under zgx's raster cap, moved by the view).
	local function label(c: any, i: number, t: any, ink: string, p: any)
		local lab = labs[i]
		local k = names_k
		local ld = lab.leader
		if ld then
			-- (A short pointer from the name toward its mark, a dot at the
			-- name: never a line that reads as a link.)
			c:line(ld[1], ld[2], ld[3], ld[4], p.leader, 0.7 * k, ROUND)
			c:circle(ld[1], ld[2], 1.6 * k, p.leader)
			counts.leaders += 1
		end
		-- (No box: the text alone, a halo of the page's colour round it, as
		-- the first Graph's names stand clear; heavier for the fixed names,
		-- which may sit on a line.)
		local halo: any = if t == T_HUB then T_HUB_HALO else T_NAME_HALO
		local size = (if t == T_HUB then T_HUB_BASE else T_NAME_BASE) * k
		halo.color = p.halo
		halo.align = lab.align
		halo.size = size
		t.color = ink
		t.align = lab.align
		t.size = size
		counts.name_size = T_NAME_BASE * k
		-- (For tests: names are drawn with no box behind them.)
		counts.label_boxes = 0
		local lh = lab.h / #lab.lines
		local offs = if lab.fixed then HALO_FIXED else HALO_NAME
		for li, line in lab.lines do
			local ly = lab.y + (li - 1) * lh
			for o = 1, #offs, 2 do
				c:text(line, lab.x + offs[o] * k, ly + offs[o + 1] * k, halo)
			end
			counts.label_halos += 1
			c:text(line, lab.x, ly, t)
		end
	end
	-- One line a pair: a pair with a message in flight is drawn by its arc
	-- alone (dashed, curved), never its straight weak line as well; lit, the
	-- same arc is restyled. (By the pair, either way round.)
	local function pair_of(a: number, b: number): number
		return if a < b then a * 65536 + b else b * 65536 + a
	end
	local function arc_of(a: number, b: number): any
		local key = pair_of(a, b)
		for _, arc in fmodel.arcs do
			if pair_of(arc.a, arc.b) == key then
				return arc
			end
		end
		return nil
	end
	-- A weak link's line: the dashed curve, always the same way round for
	-- the pair (idle or with a message in flight: one line, restyled).
	local function curve(a: number, b: number): any
		local x, y = s.x, s.y
		local lo, hi = math.min(a, b), math.max(a, b)
		local ax, ay, bx, byy = x[lo], y[lo], x[hi], y[hi]
		local mx, my = (ax + bx) / 2, (ay + byy) / 2
		local dx, dy = bx - ax, byy - ay
		return ui.path():move(ax, ay):quad(mx - dy * 0.18, my + dx * 0.18, bx, byy)
	end
	local function fill_mark(c: any, i: number)
		local m = marks[i]
		if m then
			local ink = node_mark[i]
			for _, part in m do
				c:fill(part[1], ink, part[2])
			end
		end
	end
	-- (For tests: how each weak pair was drawn last, and lit.)
	local edge_style: { [number]: string } = {}
	local lit_style: { [number]: string } = {}
	local function draw_web(c: any)
		local p = palette()
		table.clear(edge_style)
		if M.current then
			M.current.edge_style, M.current.lit_style = edge_style, lit_style
		end
		local b = cull:get()
		local still = settled:peek()
		fonted()
		make(c)
		if names_dirty and made_version == version:peek() and settled:peek() and not names_job then
			place_names(c)
		elseif names_job and made_version == version:peek() and not names_ran_this_tick() then
			run_names(c)
		end
		local full = made_version == version:peek()
		-- (What's awake moves on the overlay: left out here.)
		local moving = not still
		-- (Each band draws all the view reaches, not only its own strip: a
		-- pan moves the drawing without drawing it again, so what comes into
		-- a band's strip must be there already. The canvas clips to its
		-- strip; the view's reach is what culls.)
		local x0, y0, x1, y1 = b.x0, b.y0, b.x1, b.y1
		local x, y = s.x, s.y
		local nodes = fmodel.nodes
		local awake = s.awake
		-- Links: weak (hairlines), then strong (in the orchestrator's hue, a
		-- hub's heavier).
		for _, l in fmodel.links do
			if moving and (awake[l.a] or awake[l.b]) then
				continue
			end
			local ax, ay, bx, byy = x[l.a], y[l.a], x[l.b], y[l.b]
			if math.max(ax, bx) < x0 or math.min(ax, bx) > x1 or math.max(ay, byy) < y0 or math.min(ay, byy) > y1 then
				continue
			end
			-- (Who talks to whom: the dashed curve, never a straight line;
			-- quiet idle, a little heavier with its traffic; bright with a
			-- message in flight.)
			if not l.strong then
				local live = full and not moving and arc_of(l.a, l.b) ~= nil
				if live then
					c:stroke(curve(l.a, l.b), p.live, 1.4, DASH)
				else
					c:stroke(curve(l.a, l.b), p.weak_curve, 0.9 + math.min((l :: any).count or 0, 7) * 0.08, DASH)
				end
				edge_style[pair_of(l.a, l.b)] = if live then "live" else "curve"
			end
		end
		for _, l in fmodel.links do
			if l.strong and not (moving and (awake[l.a] or awake[l.b])) then
				local ax, ay, bx, byy = x[l.a], y[l.a], x[l.b], y[l.b]
				if math.max(ax, bx) < x0 or math.min(ax, bx) > x1 or math.max(ay, byy) < y0 or math.min(ay, byy) > y1 then
					continue
				end
				c:line(ax, ay, bx, byy, node_line[l.b], if l.hub then 2.4 else 1.3)
			end
		end
		-- Marks: the shape, its fill, its provider's mark.
		local show_names = names_shown:get() and full
		local drawn = 0
		for i, n in nodes do
			local nx, ny = x[i], y[i]
			if (moving and awake[i]) or nx < x0 - 40 or nx > x1 + 40 or ny < y0 - 40 or ny > y1 + 40 then
				continue
			end
			drawn += 1
			if n.kind == "brain" then
				if full then
					c:fill(shapes[i], p.brain)
				else
					c:circle(nx, ny, R_BRAIN, p.brain)
				end
			elseif n.kind == "orchestrator" and faced() then
				-- (Its face, laid over it: the marker.)
			elseif n.kind == "orchestrator" or n.kind == "machine" then
				-- (Its outline in its hue, following its shape; a gap; its
				-- machine's fill.)
				if full then
					local sh = shapes[i]
					c:fill(sh[1], node_edge[i])
					c:fill(sh[2], p.bg)
					c:fill(sh[3], node_fill[i])
					fill_mark(c, i)
				else
					c:circle(nx, ny, R_HUB, node_edge[i])
					c:circle(nx, ny, draw.HUB_GAP_D / 2, p.bg)
					c:circle(nx, ny, draw.HUB_FILL_D / 2, node_fill[i])
				end
			elseif n.folded then
				-- (A fold: an open ring, how many it holds inside it.)
				c:circle(nx, ny, R_RING, p.fold_ring)
				c:circle(nx, ny, R_RING - 1.3, p.bg)
				T_FOLD.color = p.secondary
				c:text(n.title, nx, ny, T_FOLD)
			else
				-- (Its state's ring, glyph and name are the status layer's:
				-- a state changing draws that alone.)
				c:circle(nx, ny, R_CHAT, node_fill[i])
				if full then
					fill_mark(c, i)
				end
			end
		end
		-- Names after every mark, their ground over what's under them (in a
		-- crowd, a name sits over chats).
		if show_names then
			for i, n in nodes do
				local lab = labs[i]
				if lab and lab.x1 >= x0 and lab.x0 <= x1 and lab.y1 >= y0 and lab.y0 <= y1 and not (moving and awake[i]) then
					label(c, i, if n.kind == "chat" then T_NAME else T_HUB, if n.kind == "chat" then p.secondary else p.fg, p)
				end
			end
		end
		return drawn
	end

	-- The overlay: what moves (plain shapes, a frame at a time), what's lit
	-- (the node under the pointer: its shape's outline, its links; pinned, a
	-- pin by it), the dots running lines.
	local pulses: { any } = {}
	local function draw_over(c: any)
		local p = palette()
		local x, y = s.x, s.y
		-- (For tests: how many moving it drew last, none once settled.)
		local moving_drawn = 0
		if not settled:peek() then
			local awake = s.awake
			for _, l in fmodel.links do
				if awake[l.a] or awake[l.b] then
					if l.strong then
						c:line(x[l.a], y[l.a], x[l.b], y[l.b], node_line[l.b], if l.hub then 2.4 else 1.3)
					else
						c:stroke(curve(l.a, l.b), p.weak_curve, 0.9, DASH)
					end
				end
			end
			for i, n in fmodel.nodes do
				if awake[i] then
					moving_drawn += 1
					if n.kind == "brain" then
						c:circle(x[i], y[i], R_BRAIN, p.brain)
					elseif n.kind == "orchestrator" and faced() then
						-- (Its face: the marker.)
					elseif n.kind == "orchestrator" or n.kind == "machine" then
						c:circle(x[i], y[i], R_HUB, node_edge[i])
						c:circle(x[i], y[i], draw.HUB_GAP_D / 2, p.bg)
						c:circle(x[i], y[i], draw.HUB_FILL_D / 2, node_fill[i])
					else
						local st = state_of(n.id)
						local ring = if NEED[st] then p.ask elseif st == "approval" then p.approval elseif st == "done" then p.done elseif st == "failed" then p.failed elseif st == "limited" then p.limited else p.idle
						c:circle(x[i], y[i], R_RING + 0.8, ring)
						c:circle(x[i], y[i], R_RING - 0.8, p.bg)
						c:circle(x[i], y[i], R_CHAT, node_fill[i])
					end
				end
			end
		end
		if counts.over_moving ~= moving_drawn then
			counts.over_moving = moving_drawn
			count("overlay", 0)
		end
		table.clear(lit_style)
		local over = M.lit:get()
		-- (What's drawn lit, for tests: its id, "" for none.)
		if counts.lit ~= (over or "") then
			counts.lit = over or ""
			count("overlay", 0)
		end
		local i = over and fmodel.index[over]
		if i then
			local n = fmodel.nodes[i]
			for _, l in fmodel.links do
				if l.a == i or l.b == i then
					-- (Lit as it's drawn: a pair's arc restyled, not a second,
					-- straight line.)
					if not l.strong then
						c:stroke(curve(l.a, l.b), p.lit, 1.6, DASH)
						lit_style[pair_of(l.a, l.b)] = "curve"
					else
						c:line(x[l.a], y[l.a], x[l.b], y[l.b], p.lit, 1.8)
						lit_style[pair_of(l.a, l.b)] = "line"
					end
				end
			end
			local nx, ny = x[i], y[i]
			if n.kind == "brain" then
				c:stroke(draw.shape("ghostish", nx, ny, draw.BRAIN_D + 9), p.lit, 1.6)
			elseif n.kind == "orchestrator" or n.kind == "machine" then
				c:stroke(draw.shape(hub_shape[i] or draw.cookie_of(crew_of(i)), nx, ny, draw.HUB_D + 8), p.lit, 1.6)
			else
				c:stroke(ui.path():arc(nx, ny, R_RING + 3.5, 0, 360), p.lit, 1.6)
			end
			-- (Pinned by hand: a pin at its top left, while it's lit.)
			if s.pinned[i] and not s.fixed[i] then
				-- (Drawn as a button over the canvas, that unpins it.)
				count("pins")
			end
		end
		local now = ui.now()
		for _, q in pulses do
			local t = (now - q.t0) / PULSE_MS
			if t >= 0 and t <= 1 then
				local a, b = q.a, q.b
				local e = 1 - (1 - t) ^ 3
				c:circle(x[a] + (x[b] - x[a]) * e, y[a] + (y[b] - y[a]) * e, 3, p.live)
			end
		end
	end
	-- The status layer: each chat's ring for its state (working's is the
	-- sidebar's own ring, over the canvas), the ground under the sidebar's
	-- glyph for one asking, approving or failed, and the names of those
	-- asking, placed free of the rest. Drawn again for a state's change
	-- alone (a live push), nothing else with it.
	local function draw_status(c: any)
		local p = palette()
		if made_version ~= version:peek() then
			return
		end
		local still = settled:peek()
		local x, y = s.x, s.y
		local b = cull:get()
		for i, n in fmodel.nodes do
			if n.kind ~= "chat" or not rings[i] or (not still and s.awake[i]) then
				continue
			end
			local nx, ny = x[i], y[i]
			if nx < b.x0 - 40 or nx > b.x1 + 40 or ny < b.y0 - 40 or ny > b.y1 + 40 then
				continue
			end
			local st = state_of(n.id)
			if RINGED[st] then
				continue
			end
			local ink = if NEED[st] then p.ask elseif st == "approval" then p.approval elseif st == "done" then p.done elseif st == "failed" then p.failed elseif st == "limited" then p.limited elseif n.fade < 10 then p.fade[n.fade] else p.idle
			c:stroke(rings[i], ink, if st == "idle" then 1.1 else 1.6)
			if GLYPHED[st] then
				c:circle(nx + BADGE_AT, ny - BADGE_AT, 7.2, p.bg)
			end
		end
	end
	-- Dots: once per message, along a straight line between its ends.
	local seen: { [string]: boolean }? = nil
	local pulse_run = ui.use_state(0)
	ui.effect(function()
		local list = props.comms() or {}
		if seen == nil or not on_screen_now() then
			seen = seen or {}
			for _, e in list do
				(seen :: any)[e.id] = true
			end
			return
		end
		local fresh = false
		for _, e in list do
			if not (seen :: any)[e.id] then
				(seen :: any)[e.id] = true
				local a, b = fmodel.index[e.from or ""], fmodel.index[e.to or ""]
				if a and b and not motion.reduced_now() then
					table.insert(pulses, { a = a, b = b, t0 = ui.now() })
					fresh = true
				end
			end
		end
		if fresh then
			pulse_run:set(pulse_run:peek() + 1)
		end
	end)
	ui.effect(function()
		if pulse_run:get() == 0 then
			return
		end
		ui.every(33, function(): boolean?
			local now = ui.now()
			local k = 1
			while k <= #pulses do
				if now - pulses[k].t0 > PULSE_MS or not on_screen_now() then
					table.remove(pulses, k)
				else
					k += 1
				end
			end
			ptick:set(ptick:peek() + 1)
			return if #pulses > 0 then nil else false
		end)
	end)

	-- The view.
	local function set_view(x: number, y: number, zoom: number)
		local was = view:peek().zoom
		view:set({ x = x, y = y, zoom = zoom })
		if math.abs(zoom - was) > 1e-6 then
			zoom_req:set(zoom_req:peek() + 1)
		end
		counts.zoom = zoom
		count("frames", 0)
		recull()
		-- (The person's own view: kept for this pivot alone.)
		if moved_view then
			M.views:set_key({ M.pivot:peek() }, { x = x, y = y, zoom = zoom, w = width:peek(), h = field_h_seen })
		end
	end
	local function zoom_at(px: number, py: number, k: number)
		moved_view = true
		local v = view:peek()
		local zoom = math.clamp(v.zoom * k, 0.25, 3)
		local wx, wy = (px - v.x) / v.zoom, (py - v.y) / v.zoom
		set_view(px - wx * zoom, py - wy * zoom, zoom)
	end
	M.zoom_by = function(k: number)
		zoom_at(width:peek() / 2, field_h() / 2, k)
	end
	M.pan_by = function(dx: number, dy: number)
		moved_view = true
		local v = view:peek()
		set_view(v.x + dx, v.y + dy, v.zoom)
	end
	ui.effect(function()
		width:get()
		cull:set({ x0 = -1e9, y0 = -1e9, x1 = 1e9, y1 = 1e9 })
	end)

	-- The pointer: a node under it (nearest, within its reach); a press on
	-- a node and a drag moves it (its neighbours follow), on the space pans.
	local function to_world(px: number, py: number): (number, number)
		local v = view:peek()
		return (px - v.x) / v.zoom, (py - v.y) / v.zoom
	end
	local function hit(px: number, py: number): string?
		local wx, wy = to_world(px, py)
		local z = view:peek().zoom
		local best, best_d = nil, math.huge
		for i, n in fmodel.nodes do
			local r = (if n.kind == "brain" then R_BRAIN elseif n.kind == "chat" then R_RING else R_HUB) + 4 / z
			local dx, dy = s.x[i] - wx, s.y[i] - wy
			local d = dx * dx + dy * dy
			if d <= r * r and d < best_d then
				best, best_d = n.id, d
			end
		end
		return best
	end
	local function drag(id: string, wx: number, wy: number)
		local i = fmodel.index[id]
		if not i then
			return
		end
		-- (The Brain too: it moves, its hubs pulled along; let go, it stays
		-- there, the web's anchor where it was dropped.)
		s.held[i] = true
		dragged_since = true
		if not holding then
			holding = true
			if M.held:peek() ~= fmodel.nodes[i].id then
				M.held:set(fmodel.nodes[i].id)
			end
		end
		s.x[i], s.y[i] = wx, wy
		-- (Woken once: held, it never rests, so nothing wakes it again.)
		-- (The Brain wakes the whole web: its hubs follow, their crews
		-- after them.)
		if not s.awake[i] then
			if s.fixed[i] then
				wake(nil)
			else
				wake_down(i)
			end
		end
	end
	-- Let go: it stays where it was dropped (its slot now), the few round
	-- it settle in this frame, and the drawing is still again at once.
	local function let_go(i: number, dropped: boolean?)
		s.held[i] = s.fixed[i] or s.pinned[i]
		if M.held:peek() ~= nil then
			M.held:set(nil)
		end
		if not holding then
			return
		end
		holding = false
		sim.adopt(s, i)
		-- (Dropped, moved there: pinned, its parent moving or not; a click
		-- pins nothing.)
		if dropped ~= false and not s.fixed[i] then
			sim.pin(s, i, true)
			if not (M.pins_of():peek() or {})[s.ids[i]] then
				M.pins_of():set_key({ s.ids[i] }, true)
			end
		end
		if not settled:peek() then
			local steps0 = s.steps
			sim.run(s, RELEASE_BUDGET, os.clock)
			count("steps", s.steps - steps0)
			sim.sleep(s)
			done_settling()
		end
	end
	-- Let go of pins: a parent's children's (the Brain's: its own children,
	-- orchestrators and its chats, not theirs), or all; they settle back
	-- into the web round their parents.
	local function unpin(which: (i: number) -> boolean)
		local woke: { number } = {}
		local pins = table.clone(M.pins_of():peek() or {})
		for i = 1, s.n do
			if s.pinned[i] and which(i) then
				sim.pin(s, i, false)
				pins[s.ids[i]] = nil
				table.insert(woke, i)
			end
		end
		if #woke > 0 then
			M.pins_of():set(pins :: any)
			wake(woke)
		end
	end
	M.unpin_children = function(id: string)
		local p = fmodel.index[id]
		if p then
			unpin(function(i: number): boolean
				return s.parent[i] == p
			end)
		end
	end
	-- The chats on it finished and not yet read, the Map may mark read.
	M.done_unread_ids = function(): { string }
		local world = props.world()
		local ctx = model.visibility(world)
		local ids = {}
		for _, n in fmodel.nodes do
			if n.kind == "chat" or n.kind == "orchestrator" then
				table.insert(ids, n.id)
			end
		end
		return Visibility.done_unread(ids, world.chats or {}, ctx)
	end
	-- Unpin all: back to the balanced layout, as a fresh web is laid out
	-- (what the places kept from drags pulled it from), worked out at once,
	-- then eased to on screen in RELAYOUT_MS: every hub clear of the others
	-- and every node in the field each frame of it, the names placed again
	-- once it's there. (Unpinning alone, everything was still pulled to the
	-- places it was dropped at, and drifted for seconds.)
	M.unpin_all = function()
		local pivot = M.pivot:peek()
		local pins = M.pins_of():peek() or {}
		local any = false
		for _ in pins do
			any = true
			break
		end
		for i = 1, s.n do
			if s.pinned[i] then
				any = true
				sim.pin(s, i, false)
			end
		end
		if not any then
			return
		end
		-- (Where each is on screen now; and where each hub stands from the
		-- Brain, in the web.)
		local v0 = view:peek()
		local from: { [string]: { number } } = {}
		local hub_from: { [string]: { number } } = {}
		local bx0, by0 = 0, 0
		for i = 1, s.n do
			if s.fixed[i] then
				bx0, by0 = s.x[i], s.y[i]
			end
		end
		for i = 1, s.n do
			from[s.ids[i]] = { s.x[i] * v0.zoom + v0.x, s.y[i] * v0.zoom + v0.y }
			local kind = fmodel.nodes[i].kind
			if kind == "orchestrator" or kind == "machine" then
				hub_from[s.ids[i]] = { s.x[i] - bx0, s.y[i] - by0 }
			end
		end
		M.pins_of():set({} :: any)
		-- (Nothing kept of this web's places, its field's layout, or its view.)
		local places = table.clone(M.places_of():peek() or {})
		for i = 1, s.n do
			places[s.ids[i]] = nil
		end
		M.places_of():set(places :: any)
		M.layouts:set_key({ pivot }, nil)
		M.views:set_key({ pivot }, nil)
		moved_view, dragged_since = false, false
		fresh_req = true
		rebuild(props.world(), props.comms() or {})
		fresh_req = false
		-- The balanced layout, worked out here (a few dozen milliseconds at
		-- most), and the view fitted to it (round the marks: the names are
		-- placed again once it rests).
		sim.run(s, RELAYOUT_SOLVE_S, os.clock)
		sim.sleep(s)
		-- (Turned to match: of the layout and its mirror images about the
		-- Brain, as balanced each, the one that keeps each hub the side it
		-- was, so no crew sweeps across the web on its way.)
		local cx, cy = 0, 0
		for i = 1, s.n do
			if s.fixed[i] then
				cx, cy = s.x[i], s.y[i]
			end
		end
		-- (Each hub weighed by its crew: the biggest crews move least.)
		local crew: { number } = table.create(s.n, 0)
		for i = 1, s.n do
			local p = s.parent[i]
			if p > 0 then
				crew[p] += 1
			end
		end
		local best_mx, best_my, best_cost = 1, 1, math.huge
		for _, m in { { 1, 1 }, { -1, 1 }, { 1, -1 }, { -1, -1 } } do
			local cost = 0
			for i = 1, s.n do
				local f = hub_from[s.ids[i]]
				if f then
					local nx, ny = (s.x[i] - cx) * m[1], (s.y[i] - cy) * m[2]
					local fl = math.max(1e-6, math.sqrt(f[1] ^ 2 + f[2] ^ 2))
					local nl = math.max(1e-6, math.sqrt(nx ^ 2 + ny ^ 2))
					cost += (1 + crew[i]) * ((f[1] / fl - nx / nl) ^ 2 + (f[2] / fl - ny / nl) ^ 2)
				end
			end
			if cost < best_cost - 1e-9 then
				best_mx, best_my, best_cost = m[1], m[2], cost
			end
		end
		if best_mx ~= 1 or best_my ~= 1 then
			for i = 1, s.n do
				s.x[i] = cx + (s.x[i] - cx) * best_mx
				s.y[i] = cy + (s.y[i] - cy) * best_my
			end
			-- (Each slot mirrored with it: what rests there stays.)
			for i = 1, s.n do
				if not s.fixed[i] then
					sim.adopt(s, i)
				end
			end
		end
		table.clear(fit_names)
		fit()
		local v1 = view:peek()
		local n = s.n
		local x1, y1 = table.create(n, 0), table.create(n, 0)
		local ax, ay, bx, by = table.create(n, 0), table.create(n, 0), table.create(n, 0), table.create(n, 0)
		local hubs: { number } = {}
		for i = 1, n do
			x1[i], y1[i] = s.x[i], s.y[i]
			bx[i], by[i] = s.x[i] * v1.zoom + v1.x, s.y[i] * v1.zoom + v1.y
			local f = from[s.ids[i]]
			ax[i], ay[i] = if f then f[1] else bx[i], if f then f[2] else by[i]
			local kind = fmodel.nodes[i].kind
			if kind == "brain" or kind == "orchestrator" or kind == "machine" then
				table.insert(hubs, i)
			end
		end
		-- Eased on screen, in the fitted view: each frame a step of the way
		-- from where it was to where it goes, hubs pushed clear of each
		-- other, everything kept in the field. (Drawn as moving: the names
		-- wait for it to rest.)
		easing = true
		for i = 1, n do
			s.awake[i] = true
		end
		settled:set(false)
		tick:set(tick:peek() + 1)
		count("relayouts")
		local t0 = ui.now()
		local function radius(i: number): number
			local kind = fmodel.nodes[i].kind
			return (if kind == "brain" then R_BRAIN else R_HUB) * v1.zoom
		end
		local function frame(t: number)
			local e = 1 - (1 - t) ^ 3
			local w, h = math.max(1, width:peek()), field_h()
			local sx, sy = table.create(n, 0), table.create(n, 0)
			for i = 1, n do
				sx[i], sy[i] = ax[i] + (bx[i] - ax[i]) * e, ay[i] + (by[i] - ay[i]) * e
			end
			if t < 1 then
				for _ = 1, 3 do
					for a = 1, #hubs do
						local i = hubs[a]
						for b = a + 1, #hubs do
							local j = hubs[b]
							local need = radius(i) + radius(j) + 6
							local dx, dy = sx[j] - sx[i], sy[j] - sy[i]
							local d = math.sqrt(dx * dx + dy * dy)
							if d < need then
								if d < 0.01 then
									dx, dy, d = 1, 0, 1
								end
								local push = (need - d) / 2
								sx[i] -= dx / d * push
								sy[i] -= dy / d * push
								sx[j] += dx / d * push
								sy[j] += dy / d * push
							end
						end
					end
				end
				for i = 1, n do
					local m = (if fmodel.nodes[i].kind == "chat" then R_RING * v1.zoom else radius(i)) + 2
					sx[i] = math.clamp(sx[i], m, math.max(m, w - m))
					sy[i] = math.clamp(sy[i], m, math.max(m, h - m))
				end
			end
			for i = 1, n do
				if t >= 1 then
					s.x[i], s.y[i] = x1[i], y1[i]
				else
					s.x[i], s.y[i] = (sx[i] - v1.x) / v1.zoom, (sy[i] - v1.y) / v1.zoom
				end
			end
			ptick:set(ptick:peek() + 1)
		end
		frame(0)
		ui.every(16, function(): boolean?
			if not easing then
				return false
			end
			local t = math.clamp((ui.now() - t0) / RELAYOUT_MS, 0, 1)
			frame(t)
			if t >= 1 then
				easing = false
				sim.sleep(s)
				counts.relayout_ms = ui.now() - t0
				done_settling()
				return false
			end
			return nil
		end)
		-- (And what's kept of nodes not on it now.)
		M.pins_of():set({} :: any)
	end

	-- Fit: the Brain back in the centre (where it was dragged, if it was),
	-- its hubs following, the rest where they are round them.
	local function recentre()
		local bx, by = 0, 0
		for i = 1, s.n do
			if s.fixed[i] then
				bx, by = s.x[i], s.y[i]
			end
		end
		if bx == 0 and by == 0 then
			return
		end
		-- (The whole web moved with it: nothing else changes shape.)
		for i = 1, s.n do
			s.x[i] -= bx
			s.y[i] -= by
		end
		if settled:peek() then
			done_settling()
		end
	end
	M.recentre = recentre

	-- Fitted again whenever the field's size changes (the window, the room
	-- a page gives it, Capture's bar opening out over its foot), however
	-- little and whatever view was moved to: a view made for another size
	-- may show none of the web. (Once it has held still a moment; a web laid
	-- out anew for the size is fitted as it settles, and again here.)
	local sized_w, sized_h = 0, 0
	local RESIZE_FIT_MS = 120
	ui.effect(function()
		local w, h = width:get(), field_h()
		if w < 50 or h < 1 then
			return
		end
		if sized_w == 0 then
			sized_w, sized_h = w, h
			return
		end
		if math.abs(w - sized_w) < 1 and math.abs(h - sized_h) < 1 then
			return
		end
		sized_w, sized_h = w, h
		ui.after(RESIZE_FIT_MS, function()
			if sized_w ~= w or sized_h ~= h or s.n == 0 then
				return
			end
			-- (The view kept for this size, as it was left: put back; else
			-- fitted.)
			local kept = kept_view(M.pivot:peek())
			if kept then
				view:set({ x = kept.x, y = kept.y, zoom = kept.zoom })
				zoom_req:set(zoom_req:peek() + 1)
				view_reset:set(view_reset:peek() + 1)
				counts.zoom = kept.zoom
				moved_view = true
			else
				count("resize_fits")
				moved_view = false
				fit()
			end
			recull()
		end)
	end)
	M.drag_by = function(id: string, dx: number, dy: number)
		local i = fmodel.index[id]
		if i then
			drag(id, s.x[i] + dx, s.y[i] + dy)
		end
	end
	M.drag_end = function(id: string)
		local i = fmodel.index[id]
		if i then
			let_go(i)
		end
	end
	M.drag_to = function(id: string, wx: number, wy: number)
		drag(id, wx, wy)
		local i = fmodel.index[id]
		if i then
			let_go(i)
		end
	end
	local press: any = nil
	local grip_hot = ui.use_state(false)
	local in_field = false
	-- (The pointer on the field, or on the lit node's anchor over it: out
	-- of the Map only when on neither, a frame on. The anchor moving off
	-- a still pointer, to another node, is no leaving.)
	local field_hot, anchor_hot = false, false
	-- A moved view (or the controls resized), settled: a name now under one
	-- of the field's controls has the names placed again, clear of them
	-- (once a view; the rest keep their places).
	local corners_token = 0
	local corners_tried: string? = nil
	ui.effect(function()
		local v = view:get()
		corner_ver:get()
		corners_token += 1
		local token = corners_token
		ui.after(ZOOM_SETTLE_MS, function()
			if token ~= corners_token or press or names_job or names_dirty or not settled:peek() then
				return
			end
			local key = string.format("%.1f/%.1f/%.4f/%d", v.x, v.y, v.zoom, corner_ver:peek())
			if key == corners_tried or not corners_covered() then
				return
			end
			corners_tried = key
			names_dirty = true
			names_for_corners = true
			count("corner_replaces")
			tick:set(tick:peek() + 1)
		end)
	end)
	-- Hover intent: the node lit stays while the pointer goes from it to its
	-- card (or its pin) and while it's on them; off all of them, it goes
	-- after CLOSE_MS. The card's own grace (ds/hover_card) holds the card
	-- across the gap; this holds the node it hangs off.
	local card_hot = false
	local close_token = 0
	-- (The field's and the card's elements, as laid out: where the card
	-- stands in the field, for the way to it. The pointer's last place in
	-- the field.)
	local field_el: any = nil
	local card_el: any = nil
	local last_x, last_y = -1e9, -1e9
	local function lit_to(id: string?)
		if M.lit:peek() ~= id then
			M.lit:set(id)
		end
	end
	-- Where a lit, pinned node's pin is (screen): its middle and reach.
	local function pin_at(id: string?): (number?, number?, number?)
		local i = id and fmodel.index[id]
		if not i or not s.pinned[i] or s.fixed[i] then
			return nil, nil, nil
		end
		local n = fmodel.nodes[i]
		local r = if n.kind == "brain" then R_BRAIN elseif n.kind == "chat" then R_RING else R_HUB
		local v = view:peek()
		local d = r * 0.72 + 10
		return (s.x[i] - d) * v.zoom + v.x, (s.y[i] - d) * v.zoom + v.y, 12 * math.max(0.6, v.zoom)
	end
	local function on_pin(id: string?, px: number, py: number): boolean
		local x, y, r = pin_at(id)
		return x ~= nil and (px - (x :: number)) ^ 2 + (py - (y :: number)) ^ 2 <= (r :: number) ^ 2
	end
	local function keep()
		close_token += 1
	end
	local function close_later()
		close_token += 1
		local token = close_token
		ui.after(CLOSE_MS, function()
			if token == close_token and not card_hot and not press and not grip_hot:peek() then
				M.hover:set(nil)
			end
		end)
	end
	-- (A new node to hang the card off: a close asked for the last one is
	-- called off.)
	ui.effect(function()
		M.hover:get()
		close_token += 1
	end)
	-- Gone now: the pointer clearly elsewhere (not on its way to the card).
	local function close_now()
		close_token += 1
		if not card_hot and not press and not grip_hot:peek() and M.hover:peek() ~= nil then
			M.hover:set(nil)
		end
	end
	-- Whether a place in the field is on the way from the lit node to its
	-- card: in the box round both, a little past it. (No card shown yet:
	-- nothing to reach.)
	local function on_the_way(px: number, py: number): boolean
		local id = M.hover:peek()
		local i = id and fmodel.index[id]
		local ce, fe = card_el, field_el
		if not i or not ce or not fe or not ce.width or ce.width <= 0 or not fe.x then
			return false
		end
		local cx0, cy0 = ce.x - fe.x, ce.y - fe.y
		local cx1, cy1 = cx0 + ce.width, cy0 + ce.height
		local v = view:peek()
		local nx, ny = s.x[i] * v.zoom + v.x, s.y[i] * v.zoom + v.y
		local n = fmodel.nodes[i]
		local r = (if n.kind == "brain" then R_BRAIN elseif n.kind == "chat" then R_RING else R_HUB) * v.zoom
		-- (A card that isn't this node's, left from another: none to reach.)
		local near = cx0 <= nx + r + 1 and cx1 >= nx - r - 1
			and (math.abs(cy0 - (ny + r)) <= 40 or math.abs((ny - r) - cy1) <= 40)
		if not near then
			return false
		end
		local m = WAY_MARGIN
		local x0, y0 = math.min(cx0, nx - r) - m, math.min(cy0, ny - r) - m
		local x1, y1 = math.max(cx1, nx + r) + m, math.max(cy1, ny + r) + m
		return px >= x0 and px <= x1 and py >= y0 and py <= y1
	end
	-- Off the node: the card's grace on the way to it, else gone now.
	local function off_node(px: number, py: number)
		-- (Its last place still on the node, or the pointer's place not known:
		-- not clearly elsewhere yet.)
		local unknown = px < -1e8
		if unknown or on_the_way(px, py) or hit(px, py) == M.hover:peek() then
			close_later()
		else
			close_now()
		end
	end
	-- Pressed on a node: held from now (the drawing's dragging mode) till
	-- let go or cancelled, moved or not.
	local function on_press(px: number, py: number)
		-- (On the lit node's pin: let go of its pin, nothing dragged.)
		local lit = M.hover:peek()
		if lit and on_pin(lit, px, py) then
			press = nil
			local i = fmodel.index[lit]
			if i then
				unpin(function(j: number): boolean
					return j == i
				end)
				count("pin_clicks")
			end
			return
		end
		local id = hit(px, py)
		press = { id = id, x = px, y = py, moved = false, view = view:peek() }
		local i = id and fmodel.index[id]
		if i then
			-- (Lit while it's held, its card and pin with it.)
			keep()
			lit_to(id)
			if M.hover:peek() ~= id then
				M.hover:set(id)
			end
			drag(id :: string, s.x[i], s.y[i])
		end
	end
	-- (Cancelled, the window hidden or covered mid-drag: let go where it is.)
	local function cancel()
		local p = press
		press = nil
		local i = p and p.id and fmodel.index[p.id]
		if i then
			let_go(i)
		end
	end
	local function on_move(px: number, py: number)
		if press then
			local dx, dy = px - press.x, py - press.y
			if not press.moved and dx * dx + dy * dy < 16 then
				return
			end
			press.moved = true
			if press.id then
				local wx, wy = to_world(px, py)
				drag(press.id, wx, wy)
			else
				moved_view = true
				set_view(press.view.x + dx, press.view.y + dy, press.view.zoom)
			end
			return
		end
		last_x, last_y = px, py
		-- (On the lit node's pin: it, not whatever's under the pin.)
		if M.hover:peek() ~= nil and on_pin(M.hover:peek(), px, py) then
			keep()
			lit_to(M.hover:peek())
			return
		end
		local id = hit(px, py)
		lit_to(id)
		if id then
			keep()
			if id ~= M.hover:peek() then
				M.hover:set(id)
			end
		elseif M.hover:peek() ~= nil then
			-- (Off it: on the way to its card, it stays a moment; anywhere
			-- else, it goes now.)
			off_node(px, py)
		end
	end
	ui.effect(function()
		if not window_shown() and press then
			cancel()
		end
	end)
	local function open(id: string)
		local i = fmodel.index[id]
		local n = i and fmodel.nodes[i]
		if not n then
			return
		end
		if n.folded then
			-- (A fold: its threads out, each standing alone.)
			M.set_open(string.sub(id, #fm.FOLD + 1), true)
			count("unfolds")
		elseif n.kind == "chat" then
			props.on_open_chat(id)
		elseif n.kind ~= "machine" then
			props.on_open_orchestrator(id)
		end
	end
	local function on_release(px: number, py: number)
		local p = press
		press = nil
		if not p then
			return
		end
		local i = p.id and fmodel.index[p.id]
		if i then
			let_go(i, p.moved)
		end
		-- (Let go: lit is what's under the pointer now.)
		local under = hit(px, py)
		lit_to(under)
		if not under and M.hover:peek() ~= nil and not on_pin(M.hover:peek(), px, py) then
			off_node(px, py)
		end
		if not p.moved then
			local id = hit(px, py)
			if id then
				open(id)
			end
		end
	end
	-- Out of the Map: nothing lit; the card a moment's grace only where
	-- the pointer left on the way to it.
	local function leave_later()
		if not in_field and not press then
			lit_to(nil)
			off_node(last_x, last_y)
		end
	end
	local function hot_changed()
		in_field = field_hot or anchor_hot
		if in_field then
			return
		end
		ui.after(0, function()
			in_field = field_hot or anchor_hot
			leave_later()
		end)
	end
	local function screen_of(id: string): (number, number, number)
		local i = fmodel.index[id]
		if not i then
			return -1000, -1000, 0
		end
		local v = view:peek()
		local n = fmodel.nodes[i]
		local r = if n.kind == "brain" then R_BRAIN elseif n.kind == "chat" then R_RING else R_HUB
		return s.x[i] * v.zoom + v.x, s.y[i] * v.zoom + v.y, r * v.zoom
	end

	-- The pointer on the field, by hand (tests: a press, a move, a let go,
	-- leaving the Map, at field points), and where a node stands on screen.
	M.pointer = {
		press = on_press,
		move = on_move,
		release = on_release,
		leave = function()
			field_hot, anchor_hot, in_field = false, false, false
			leave_later()
		end,
		at = screen_of,
	}

	-- The card of what the pointer rests on (ds/hover_card's anchored).
	-- The card of what the pointer rests on (ds/orch_force_card), made as
	-- it shows: what the Map holds of it, never a transcript.
	local function card(): Node
		return ForceCard.Card {
			node = function(): any
				version:get()
				local x = M.hover:get()
				local i = x and fmodel.index[x]
				return if i then fmodel.nodes[i] else nil
			end,
			world = props.world,
			chat = function(cid: string): any
				return props.chat(cid)
			end,
			state_of = state_of,
			machine_name = function(dev: string?): string
				for _, m in fmodel.machines do
					if m.id == dev then
						return m.name
					end
				end
				return ""
			end,
			progress = props.progress,
			pinned = function(): boolean
				local x = M.hover:get()
				return x ~= nil and (M.pins_of():get() or {})[x] == true
			end,
			on_pin = function()
				local x = M.hover:peek()
				local i = x and fmodel.index[x]
				if not i then
					return
				end
				local on = not s.pinned[i]
				sim.pin(s, i, on)
				local pins = table.clone(M.pins_of():peek() or {})
				pins[x :: string] = if on then true else nil
				M.pins_of():set(pins :: any)
				if not on then
					wake({ i })
				end
			end,
			on_open_chat = function(cid: string)
				props.on_open_chat(cid)
			end,
			on_open_orchestrator = function(oid: string)
				props.on_open_orchestrator(oid)
			end,
			on_open_card = props.on_open_card,
			on_resume = props.on_resume_card,
			on_mark_read = props.mark_read,
			on_open_fold = function(fid: string)
				M.set_open(string.sub(fid, #fm.FOLD + 1), true)
				count("unfolds")
			end,
		}
	end
	local function hover_box(): (number, number, number)
		view:get()
		ptick:get()
		geo:get()
		local id = M.hover:get()
		if not id then
			return -1000, -1000, 0
		end
		return screen_of(id)
	end
	local anchor_at = { x = 0, y = 0 }
	-- (Made anew for each node hovered: a card closed by its own action
	-- (Open card) never stays closed for the next.)
	local function make_anchor(): Node
		return HoverCard.Anchored {
			class = "orch-force-anchor",
			w = 300,
			delay = 350,
			placement = { side = "bottom", align = "start", offset = 6 },
			-- (The pointer on the card: the node it's of stays lit.)
			on_card_hover = function(inside: boolean)
				card_hot = inside
				if inside then
					keep()
				else
					close_later()
				end
			end,
			on_card_box = function(el: any)
				card_el = el
			end,
			anchor = ui.div {
				class = "orch-force-anchor-box",
				w = function(): number
					local _, _, r = hover_box()
					return math.max(1, r * 2)
				end,
				h = function(): number
					local _, _, r = hover_box()
					return math.max(1, r * 2)
				end,
				on_press = function(e: any)
					on_press(anchor_at.x + e.local_x, anchor_at.y + e.local_y)
				end,
				on_pointer_move = function(e: any)
					on_move(anchor_at.x + e.local_x, anchor_at.y + e.local_y)
				end,
				on_release = function(e: any)
					on_release(anchor_at.x + e.local_x, anchor_at.y + e.local_y)
				end,
				on_hover = function(inside: boolean)
					anchor_hot = inside
					hot_changed()
				end,
			},
			card = function(_c: any): Node
				return card()
			end,
		}
	end

	-- Markers (assistive technology, tests): each node's place once
	-- settled, in a layer the pan moves whole; none off screen.
	local items = ui.computed(function(): { any }
		version:get()
		local out = {}
		for _, n in fmodel.nodes do
			table.insert(out, { id = n.id, kind = n.kind })
		end
		return out
	end)
	local function marker(item: any): Node
		local title_v = ui.use_state(0)
		title_versions[item.id] = title_v
		ui.on_cleanup(function()
			if title_versions[item.id] == title_v then
				title_versions[item.id] = nil
			end
		end)
		local function at(): (number, number)
			version:get()
			geo:get()
			local i = fmodel.index[item.id]
			if not i then
				return -1000, -1000
			end
			local z = view:get().zoom
			return s.x[i] * z, s.y[i] * z
		end
		return ui.div {
			class = `orch-force-node orch-force-{item.kind}`,
			label = function(): string
				version:get()
				title_v:get()
				local i = fmodel.index[item.id]
				local n = i and fmodel.nodes[i]
				if n and n.folded then
					return locale.s("ds.orch.map.fold_label", { count = #n.folded })
				end
				local t = if n then n.title else ""
				local st = state_of(item.id)
				if item.kind == "chat" and st ~= "idle" and status.KINDS[st :: any] then
					return `{t}, {status.KINDS[st :: any].long}`
				end
				return t
			end,
			absolute = true,
			pointer_events = "none",
			left = function(): number
				local x = at()
				return x - 4
			end,
			top = function(): number
				local _, y = at()
				return y - 4
			end,
			w = 8,
			h = 8,
			items = "center",
			justify = "center",
			-- (An orchestrator's face where its hub was, at the map's zoom.)
			ui.show(function(): boolean
				return item.kind == "orchestrator" and faced()
			end, function(): Node
				return ui.div {
					shrink = 0,
					scale = function(): number
						return view:get().zoom
					end,
					hue.Face {
						hue = function(): number?
							version:get()
							local i = fmodel.index[item.id]
							local n = i and fmodel.nodes[i]
							return if n then n.hue else nil
						end,
						w = FACE_W,
						state = function(): string
							props.world()
							return hue.chat_face(chats_now[item.id])
						end,
					},
				}
			end),
		}
	end

	-- The sidebar's own status glyphs over the canvas (ds/status's
	-- StatusIcon): working's ring round a working chat (its animation
	-- the sidebar's, nothing when none works), asking's, approving's and
	-- failed's glyph by one; in the layer the pan moves whole. One moving
	-- (awake, dragged) is left out till it rests: the overlay draws it.
	local zoom = ui.computed(function(): number
		return view:get().zoom
	end)
	-- (Made the frame after the web's first drawing, not with it; only for
	-- the chats in the view's reach.)
	local glyphs_on = ui.use_state(false)
	local glyphed = ui.computed(function(): { any }
		version:get()
		status_tick:get()
		geo:get()
		local b = cull:get()
		local out = {}
		for i, n in fmodel.nodes do
			local x, y = s.x[i], s.y[i]
			if n.kind == "chat" and x >= b.x0 - 40 and x <= b.x1 + 40 and y >= b.y0 - 40 and y <= b.y1 + 40 then
				local st = state_of(n.id)
				if RINGED[st] or GLYPHED[st] then
					table.insert(out, { id = n.id, ring = RINGED[st] == true })
				end
			end
		end
		return out
	end)
	local ring_size = M.ring_size
	local function glyph_el(item: any): Node
		-- (The ring's radius is 10 of its 24: sized to the chat's ring.)
		-- (Followed as the zoom moves, never the size it was made at.)
		local function size(): number
			return ring_size(item.ring, zoom:get())
		end
		local function at(): (number, number)
			version:get()
			geo:get()
			local i = fmodel.index[item.id]
			if not i then
				return -1000, -1000
			end
			local z = zoom:get()
			if item.ring then
				return s.x[i] * z, s.y[i] * z
			end
			return (s.x[i] + BADGE_AT) * z, (s.y[i] - BADGE_AT) * z
		end
		return ui.div {
			class = if item.ring then "orch-force-ring" else "orch-force-glyph",
			absolute = true,
			pointer_events = "none",
			left = function(): number
				return (at()) - size() / 2
			end,
			top = function(): number
				local _, y = at()
				return y - size() / 2
			end,
			opacity = function(): number
				tick:get()
				local i = fmodel.index[item.id]
				return if i and not settled:peek() and s.awake[i] then 0 else 1
			end,
			status.StatusIcon {
				-- (Its own chat's state, read by itself when the page gives a
				-- reader of one chat (account/rows): a push wakes the glyph of
				-- the chat it changed, not every glyph on the web.)
				kind = function(): any
					local k = if props.chat then model.status_of(props.chat(item.id)) else nil
					if not (k and status.KINDS[k :: any]) then
						status_tick:get()
						k = state_of(item.id)
					end
					-- (Gone quiet before the layer drops it: a kind it knows.)
					return if status.KINDS[k :: any] then k else "done"
				end,
				size = size,
			},
		}
	end

	-- The machines' colours declared as this theme's tokens (again as it
	-- changes), for the legend to wear.
	ui.effect(function()
		ui.theme.current:get()
		fpal.declare(is_dark())
	end)
	-- The machines' legend: each one's colour and name, at the bottom left.
	local legend = ui.computed(function(): { any }
		version:get()
		ui.theme.current:get()
		local fills = machine_fills()
		local used: { [string]: boolean } = {}
		for _, n in fmodel.nodes do
			if n.device then
				used[n.device] = true
			end
		end
		local out = {}
		-- (On the machines pivot: the orchestrators, by their hue, as the
		-- canvas fills them: a hue is the orchestrator's own, no token's.)
		if M.pivot:get() == "machine" then
			for _, n in fmodel.nodes do
				if n.lead_of and n.hue then
					table.insert(out, { id = n.id, name = n.title, color = soft_hue(n.hue), hue = true })
				end
			end
			return out
		end
		-- (Machines: their colours as this theme's tokens, by the same place
		-- among the machines the canvas fills them by.)
		local count_of = #fpal.machines(is_dark())
		for k, m in fmodel.machines do
			if used[m.id] and fills[m.id] then
				table.insert(out, { id = m.id, name = m.name, color = fpal.token((k - 1) % count_of + 1) })
			end
		end
		return out
	end)
	local function legend_item(item: any): Node
		return ui.row {
			class = "orch-force-legend-item",
			gap = "$space.1",
			items = "center",
			ui.div { w = 8, h = 8, shrink = 0, rounded = "$radius.full", bg = if item.hue then ui.raw(item.color, "an orchestrator's own hue, in the machines' soft tone (ds/orch_hue)") else item.color },
			FadeText { item.name or item.id, style = "footnote", tone = "secondary", max_w = 140 },
		}
	end

	-- The bands: the field in canvases TILE_H high (zgx rasterizes a canvas
	-- whole, up to 32 MiB), each moved by the view.
	local bands = ui.computed(function(): { number }
		local out = {}
		for k = 0, math.max(0, math.ceil(field_h() / TILE_H) - 1) do
			table.insert(out, k)
		end
		return out
	end)
	local function band(k: number): Node
		local top = k * TILE_H
		local function band_view(): any
			local v = view:get()
			return { x = v.x, y = v.y - top, zoom = v.zoom }
		end
		local function bottom(): number
			return math.min(top + TILE_H, field_h())
		end
		return ui.div {
			absolute = true,
			left = 0,
			right = 0,
			top = top,
			h = function(): number
				return math.max(1, bottom() - top)
			end,
			pointer_events = "none",
			ui.canvas {
				class = "orch-force-canvas",
				absolute = true,
				left = 0,
				right = 0,
				top = 0,
				bottom = 0,
				pointer_events = "none",
				view = band_view,
				draw = function(c: any, _w: number, _h: number)
					if not on_screen() then
						return
					end
					tick:get()
					version:get()
					local t0 = os.clock()
					local n = draw_web(c)
					if not glyphs_on:peek() then
						ui.after(0, function()
							glyphs_on:set(true)
						end)
					end
					count("draws")
					counts.drawn = n
					-- (Each band's own count: every band draws the view's
					-- whole reach.)
					counts[`drawn_{k}`] = n
					local ms = (os.clock() - t0) * 1000
					counts.draw_ms = ms
					if first_pending then
						first_pending = false
						counts.first_ms = (os.clock() - open_t0) * 1000
					end
				end,
			},
			ui.canvas {
				class = "orch-force-status",
				absolute = true,
				left = 0,
				right = 0,
				top = 0,
				bottom = 0,
				pointer_events = "none",
				view = band_view,
				draw = function(c: any, _w: number, _h: number)
					if not on_screen() then
						return
					end
					status_tick:get()
					tick:get()
					version:get()
					count("status")
					draw_status(c)
				end,
			},
			ui.canvas {
				class = "orch-force-overlay",
				absolute = true,
				left = 0,
				right = 0,
				top = 0,
				bottom = 0,
				pointer_events = "none",
				view = band_view,
				draw = function(c: any, _w: number, _h: number)
					if not on_screen() then
						return
					end
					ptick:get()
					count("overlay")
					draw_over(c)
				end,
			},
		}
	end

	-- A node's menu (the space's: BACKGROUND).
	local node_menu = function(id: string): { any }?
		if id == BACKGROUND then
			-- (Every chat on it finished and not yet read: marked read at
			-- once, gone from it, an Undo for a moment; none at work,
			-- asking or in Review.)
			local ids = M.done_unread_ids()
			local n = #ids
			return {
				{ label = locale.s("ds.orch.map.unpin_all"), icon = "pin", on_select = function()
					M.unpin_all()
				end },
				{
					label = if n > 0 then locale.s("ds.orch.map.mark_done_read", { count = n }) else locale.s("ds.orch.map.mark_done_read_none"),
					icon = "check-circle",
					disabled = n == 0 or props.mark_read == nil,
					on_select = function()
						if props.mark_read and n > 0 then
							props.mark_read(ids)
						end
					end,
				},
				-- (Every closed board card off the board, and its threads off
				-- the Map, an Undo for a moment.)
				if props.archive_done
					then {
						label = locale.s("orch.board.archive_done"),
						icon = "archive-minimalistic",
						disabled = props.archive_done.count() == 0,
						on_select = function()
							(props.archive_done :: any).run()
						end,
					}
					else nil,
			}
		end
		local i = fmodel.index[id]
		-- (A machine's hub has no menu of its own: its pins.)
		-- (A fold: its own menu, showing what it holds.)
		if i and fmodel.nodes[i].folded then
			return { { label = locale.s("ds.orch.map.card.fold_open"), icon = "eye", on_select = function()
				M.set_open(string.sub(id, #fm.FOLD + 1), true)
			end } }
		end
		local base = if props.menu and not (i and fmodel.nodes[i].kind == "machine") then props.menu(id) else nil
		if i and fmodel.nodes[i].kind ~= "chat" then
			local out = table.clone(base or {})
			table.insert(out, { separator = true })
			table.insert(out, { label = locale.s("ds.orch.map.unpin_children"), icon = "pin", on_select = function()
				M.unpin_children(id)
			end })
			-- (Its quiet threads opened out of their fold: back into it.)
			if (M.open_folds:peek() or {})[id] then
				table.insert(out, { label = locale.s("ds.orch.map.fold_quiet"), icon = "collapse-arrows", on_select = function()
					M.set_open(id, false)
				end })
			end
			return out
		end
		return base
	end
	M.menu_of = node_menu

	return ui.column {
		class = "orch-map-force",
		w_full = true,
		relative = true,
		gap = "$space.2",
		on_resize = function(size: { w: number, h: number })
			if math.abs(size.w - width:peek()) >= 1 then
				width:set(size.w)
			end
		end,
		kit.MenuField {
			-- (The node's menu, and for a parent its children's pins; the
			-- space's: every pin.)
			menu = node_menu,
			register = props.register,
			key = "force",
			hit = function(px: number, py: number): string?
				return hit(px, py) or BACKGROUND
			end,
			center = function(id: string): (number?, number?)
				-- (The space's own menu: low at its left, clear of the web.)
				if id == BACKGROUND then
					return 24, field_h() - 60
				end
				local x, y = screen_of(id)
				if x < -999 then
					return nil, nil
				end
				return x, y
			end,
			child = ui.div {
				class = "orch-force-field",
				id = "orch-force-field",
				relative = true,
				w_full = true,
				h = field_h,
				overflow = "hidden",
				rounded = "$radius.lg",
				on_visible = function(visible: boolean, _el: any)
					if visible ~= in_view:peek() then
						if visible and not in_view:peek() then
							open_t0 = os.clock()
							first_pending = true
						end
						in_view:set(visible)
					end
				end,
				on_press = function(e: any)
					on_press(e.local_x, e.local_y)
				end,
				on_pointer_move = function(e: any)
					on_move(e.local_x, e.local_y)
				end,
				on_release = function(e: any)
					on_release(e.local_x, e.local_y)
				end,
				on_hover = function(inside: boolean)
					field_hot = inside
					hot_changed()
				end,
				on_resize = function(_size: any, el: any)
					field_el = el
				end,
				on_wheel = function(e: any): boolean
					if e.ctrl or e.cmd then
						zoom_at(e.local_x, e.local_y, math.exp(-e.dy * 0.01))
						return true
					end
					return false
				end,
				on_pinch = function(e: any): boolean
					zoom_at(e.local_x, e.local_y, e.scale)
					return true
				end,
				ui.each(bands, band, { key = function(k: number): string
					return tostring(k)
				end, absolute = true, left = 0, top = 0, right = 0, bottom = 0, pointer_events = "none" }),
				ui.show(function(): boolean
					return on_screen() and glyphs_on:get()
				end, ui.div {
					class = "orch-force-glyphs",
					absolute = true,
					pointer_events = "none",
					left = function(): number
						return view:get().x
					end,
					top = function(): number
						return view:get().y
					end,
					w = 1,
					h = 1,
					ui.each(glyphed, glyph_el, { key = function(item: any): string
						return `{item.id}/{item.ring}`
					end, absolute = true, left = 0, top = 0, w = 1, h = 1, pointer_events = "none" }),
				}),
				ui.show(function(): boolean
					return on_screen() and settled:get()
				end, ui.div {
					class = "orch-force-layer",
					absolute = true,
					pointer_events = "none",
					left = function(): number
						return view:get().x
					end,
					top = function(): number
						return view:get().y
					end,
					w = 1,
					h = 1,
					ui.each(items, marker, { key = function(item: any): string
						return item.id
					end, absolute = true, left = 0, top = 0, w = 1, h = 1, pointer_events = "none" }),
				}),
				-- The lit node's pin, while it's pinned: a button (Unpin), on the
				-- way to the card as much as the node is.
				ui.show(function(): boolean
					local x = M.hover:get()
					geo:get()
					M.pins_of():get()
					return x ~= nil and (pin_at(x)) ~= nil
				end, ui.div {
					absolute = true,
					-- (Following its node each frame it moves: dragged, or
					-- settling round it.)
					left = function(): number
						view:get()
						ptick:get()
						geo:get()
						local x = pin_at(M.hover:get())
						return (x or -1000) - 11
					end,
					top = function(): number
						view:get()
						ptick:get()
						geo:get()
						local _, y = pin_at(M.hover:get())
						return (y or -1000) - 11
					end,
					on_hover = function(inside: boolean)
						if inside then
							keep()
						elseif not card_hot then
							close_later()
						end
					end,
					IconButton {
						id = "orch-force-pin",
						icon = "pin",
						label = locale.t("ds.orch.map.card.unpin"),
						size = "sm",
						tone = "quiet",
						on_click = function()
							local lit = M.hover:peek()
							local i = lit and fmodel.index[lit]
							if i then
								unpin(function(j: number): boolean
									return j == i
								end)
								count("pin_clicks")
							end
						end,
					},
				}),
				ui.div {
					class = "orch-force-anchor-at",
					absolute = true,
					left = function(): number
						local x, _, r = hover_box()
						anchor_at.x = x - r
						return x - r
					end,
					top = function(): number
						local _, y, r = hover_box()
						anchor_at.y = y - r
						return y - r
					end,
					ui.presence(function(): string?
						return M.hover:get()
					end, function(_id: string): Node
						return make_anchor()
					end),
				},
				-- The machines, at the bottom left.
				ui.div {
					absolute = true,
					left = 10,
					bottom = 8,
					pointer_events = "none",
					on_resize = function(size: { w: number, h: number })
						measured("legend", size)
					end,
					ui.each(legend, legend_item, { key = function(item: any): string
						return item.id
					end, class = "orch-force-legend", gap = "$space.3", direction = "row", pointer_events = "none" }),
				},
				-- The pivot, at the bottom right (unless its host shows it):
				-- orchestrators as the hubs (their machines the colour), or
				-- machines (their orchestrators').
				ui.show(function(): boolean
					return not props.pivot_outside
				end, ui.div {
					class = "orch-force-pivot",
					absolute = true,
					right = 8,
					bottom = 6,
					on_resize = function(size: { w: number, h: number })
						measured("pivot", size)
					end,
					M.Pivot(),
				}),
				-- Fit, at the top right.
				ui.row {
					absolute = true,
					right = 8,
					top = 8,
					on_resize = function(size: { w: number, h: number })
						measured("fit", size)
					end,
					IconButton {
						id = "orch-force-fit",
						icon = "expand-arrows",
						label = locale.t("ds.orch.map.fit"),
						size = "sm",
						tone = "quiet",
						on_click = function()
							moved_view = false
							-- (This pivot's view only: fitted, its kept one gone.)
							M.views:set_key({ M.pivot:peek() }, nil)
							recentre()
							fit()
							recull()
						end,
					},
				},
			},
		},
		-- (No grip: a node is referenced from its menu, Mention in
		-- composer; the hover card alone shows what it is.)
	}
end)

return M
