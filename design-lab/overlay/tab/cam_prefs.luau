-- Camera, snapping and nudge preferences for every Design canvas in the
-- window (version 2.0.2 settings.general "Canvas" and "Custom nudge amount").
-- Kept plugin-wide in zeron.store("camera"), so they survive a restart; the
-- harness and tests get an in-memory state instead. Not part of a Design and
-- not undoable, as in the file format.
local M = {}

-- the format's defaults: snapToObjects, roundToPixels and showPixelGrid on,
-- scrollWheelZoom and invertZoomDirection off, canvasMomentum on, nudges 1/10.
M.DEFAULTS = {
	pixel_grid = true, -- Show pixel grid (Shift+')
	snap_pixels = true, -- Snap to pixel grid (Ctrl+Shift+'): whole points for moves, sizes, drawn shapes; pixel centres for lines
	snap_objects = true, -- Snap to objects (edges, centres, parent); Ctrl held while dragging skips it once
	snap_spacing = true, -- Equal-spacing snaps between siblings
	spacing_hints = true, -- Gap measurements beside the smart guides
	wheel_zoom = false, -- Use scroll wheel to zoom
	invert_zoom = false, -- Invert zoom direction (wheel zoom, not pinch)
	momentum = true, -- Momentum scrolling after a hand, Space or middle-button pan
	reduce_motion = false, -- Camera moves jump: no wheel easing, no glide, no animated zoom commands
	small_nudge = 1,
	big_nudge = 10,
}

M.LABELS = {
	pixel_grid = "Show pixel grid",
	snap_pixels = "Snap to pixel grid",
	snap_objects = "Snap to objects",
	snap_spacing = "Snap to equal spacing",
	spacing_hints = "Show spacing hints",
	wheel_zoom = "Use scroll wheel to zoom",
	invert_zoom = "Invert zoom direction",
	momentum = "Momentum scrolling",
	reduce_motion = "Reduce camera motion",
	small_nudge = "Small nudge",
	big_nudge = "Big nudge",
}

M.ORDER = { "pixel_grid", "snap_pixels", "snap_objects", "snap_spacing", "spacing_hints", "wheel_zoom", "invert_zoom", "momentum", "reduce_motion" }

M.NUDGE_MIN, M.NUDGE_MAX = 0.01, 1000

local backing: any = nil

-- A store whose shared state can't be peeked (an offline host fake) would
-- fail on every untracked read: it is read with get there instead.
local function peekable(store: any): any?
	if pcall(function() return store:peek() end) then
		return store
	end
	if not pcall(function() return store:get() end) then
		return nil -- not readable at all: the next backing
	end
	return {
		get = function(_self: any): any return store:get() end,
		peek = function(_self: any): any return store:get() end,
		set = function(_self: any, v: any) store:set(v) end,
	}
end

local function make_backing(): any
	-- zeron.store from the plugin's own zeron library (init.luau keeps its
	-- instance local; a second one shares the same store, as tab/lab.luau's
	-- does). Required inside a closure: a bare require passed to pcall loses
	-- the module's relative context in Zeron.
	local okz, store = pcall(function(): any
		local z = require("../zeron")("design-lab")
		if type(z) == "table" and type(z.store) == "function" then
			return z.store("camera", {})
		end
		return nil
	end)
	local readable = if okz and store then peekable(store) else nil
	if readable then
		return readable
	end
	-- (the harness: the window's state, for this run only)
	local oku, st = pcall(function(): any
		local u = (ui :: any)
		if type(u) == "table" and type(u.state) == "function" then
			return u.state("design.camera_prefs", {})
		end
		return nil
	end)
	if oku and st then
		return st
	end
	-- Plain Luau (tests): a minimal state.
	local value = {}
	return {
		get = function(_self: any): any
			return value
		end,
		peek = function(_self: any): any
			return value
		end,
		set = function(_self: any, v: any)
			value = v
		end,
	}
end

local function store(): any
	if not backing then
		backing = make_backing()
	end
	return backing
end

-- zeron.store's set goes to Zeron and comes back a moment later: until the
-- store shows what was set last, reads see that instead, so a second change
-- right after the first (two toggles, a toggle then a reset) builds on it
-- rather than on the old value, and a toggle's toast says what it did.
local written: { [string]: any }? = nil

-- Tests and the harness swap the backing state.
function M.use(s: any)
	backing = if s then peekable(s) or s else s
	written = nil
end

local function table_of(t: any): { [string]: any }
	return if type(t) == "table" then t else {}
end

local function same(a: { [string]: any }, b: { [string]: any }): boolean
	for k, v in a do
		if b[k] ~= v then
			return false
		end
	end
	for k in b do
		if a[k] == nil then
			return false
		end
	end
	return true
end

-- The table now: reactive (`get`) or not; the last write until it lands.
local function current(reactive: boolean): { [string]: any }
	local s = store()
	local t = table_of(if reactive and s.get then s:get() elseif s.peek then s:peek() else s:get())
	local w = written
	if w then
		if same(t, w) then
			written = nil
		else
			return w
		end
	end
	return t
end

local function write(t: { [string]: any })
	local s = store()
	written = t
	s:set(t)
	-- (a store that takes it at once, ui.state or the tests': nothing pending)
	if same(table_of(if s.peek then s:peek() else s:get()), t) then
		written = nil
	end
end

-- A value checked against its default's type: a damaged store reads as defaults.
function M.clean(key: string, v: any): any
	local d = M.DEFAULTS[key]
	if d == nil then
		return nil
	end
	if type(d) == "boolean" then
		return if type(v) == "boolean" then v else d
	end
	if type(v) ~= "number" or v ~= v or v == math.huge or v == -math.huge then
		return d
	end
	return math.clamp(math.floor(v * 100 + 0.5) / 100, M.NUDGE_MIN, M.NUDGE_MAX)
end

local function read(t: any, key: string): any
	return M.clean(key, table_of(t)[key])
end

-- Reactive read (inside a component or a canvas draw).
function M.get(key: string): any
	return read(current(true), key)
end

-- Non-reactive read (event handlers, per frame).
function M.peek(key: string): any
	return read(current(false), key)
end

-- Sets a preference. Returns the stored value, or raises on an unknown key
-- or a value of the wrong kind.
function M.set(key: string, v: any): any
	local d = M.DEFAULTS[key]
	if d == nil then
		error(`unknown camera preference {key}`, 2)
	end
	if type(v) ~= type(d) then
		error(`{key} takes a {type(d)}, got {type(v)}`, 2)
	end
	local clean = M.clean(key, v)
	local copy = table.clone(current(false))
	if read(copy, key) == clean and copy[key] ~= nil then
		return clean
	end
	copy[key] = clean
	write(copy)
	return clean
end

function M.toggle(key: string): boolean
	return M.set(key, not M.peek(key))
end

function M.reset()
	write({})
end

function M.snapshot(): { [string]: any }
	local out = {}
	for k in M.DEFAULTS do
		out[k] = M.peek(k)
	end
	return out
end

return M
