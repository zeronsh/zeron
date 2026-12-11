-- An orchestrator's hue: the one colour orchestration adds, the thread that
-- ties the map, the board, a dump's receipt and the sidebar together. Each
-- orchestrator has a hue (0–359, its row's `hue`); this turns it into paint
-- at one lightness and chroma for each scheme (OKLCH, so every hue reads
-- as bright as the next), the scheme read from the theme's own ink, so it
-- follows a theme change like a token does.
--
--   orch_hue.ink(hue)            `#rrggbbaa`: lines, dots, a name's mark (a
--                                canvas's paint)
--   orch_hue.canvas(hue, alpha)  the same at `alpha` (a canvas's)
--   orch_hue.paint(hue, alpha?)  for a node's `bg`/`color`/`border_color`
--   orch_hue.wash(hue)           a tint to lay under something of its own
--                                (a receipt's excerpt, a selected row)
--   orch_hue.line(hue)           its edges' paint (the map's tracks)
--   orch_hue.neutral             what has no hue (the inbox, a note)
--   orch_hue.Dot { hue, size?, pulse? }
--                                its dot: `hue` a number or a function of
--                                one (nil: neutral); `pulse` a function, true
--                                while something of it works (it breathes,
--                                still with motion reduced)

local motion = require("@self/motion")
-- (ds/status, asked for as it's needed: a cycle at load.)
local function status(): any
	return require("@self/status")
end

local M = {}

-- Lightness and chroma, per scheme: on dark glass a lighter, softer ink;
-- on light, deeper. The wash and the line are the ink, thinned.
local DARK = { l = 0.76, c = 0.125, wash = 0.17, line = 0.62 }
local LIGHT = { l = 0.56, c = 0.135, wash = 0.13, line = 0.7 }

M.neutral = -1

local function srgb(x: number): number
	local v = if x <= 0.0031308 then 12.92 * x else 1.055 * math.pow(x, 1 / 2.4) - 0.055
	return v
end

-- OKLCH to sRGB (0–1 each), the chroma brought in until it fits.
local function rgb(l: number, c: number, h: number): (number, number, number)
	local rad = math.rad(h)
	for _ = 1, 12 do
		local a, b = c * math.cos(rad), c * math.sin(rad)
		local l_ = l + 0.3963377774 * a + 0.2158037573 * b
		local m_ = l - 0.1055613458 * a - 0.0638541728 * b
		local s_ = l - 0.0894841775 * a - 1.2914855480 * b
		local L, Mv, S = l_ * l_ * l_, m_ * m_ * m_, s_ * s_ * s_
		local r = 4.0767416621 * L - 3.3077115913 * Mv + 0.2309699292 * S
		local g = -1.2684380046 * L + 2.6097574011 * Mv - 0.3413193965 * S
		local bl = -0.0041960863 * L - 0.7034186147 * Mv + 1.7076147010 * S
		if r >= -0.001 and r <= 1.001 and g >= -0.001 and g <= 1.001 and bl >= -0.001 and bl <= 1.001 then
			return srgb(math.clamp(r, 0, 1)), srgb(math.clamp(g, 0, 1)), srgb(math.clamp(bl, 0, 1))
		end
		c *= 0.88
	end
	return srgb(l), srgb(l), srgb(l)
end

local function byte(x: number): number
	return math.clamp(math.floor(x * 255 + 0.5), 0, 255)
end

-- Whether the theme now is a dark one: its primary ink is light. (Tracked:
-- read in a binding, a theme change paints again.)
local function dark(): boolean
	ui.theme.current:get()
	local ink = ui.theme.get("text.primary")
	if type(ink) ~= "string" or string.sub(ink, 1, 1) ~= "#" then
		return true
	end
	local r = (tonumber(string.sub(ink, 2, 3), 16) or 0) / 255
	local g = (tonumber(string.sub(ink, 4, 5), 16) or 0) / 255
	local b = (tonumber(string.sub(ink, 6, 7), 16) or 0) / 255
	return 0.2126 * r + 0.7152 * g + 0.0722 * b > 0.5
end
M.dark = dark

-- What's made, by scheme, hue and alpha (a few dozen at most).
local MADE: { [string]: string } = {}

local function hex(hue: number?, alpha: number): string
	local is_dark = dark()
	local key = `{if is_dark then "d" else "l"}{hue or -1}/{alpha}`
	local kept = MADE[key]
	if kept then
		return kept
	end
	local out
	if hue == nil or hue < 0 then
		-- No hue: the theme's own secondary ink.
		local ink = ui.theme.get("text.secondary")
		local base = if type(ink) == "string" and #ink >= 7 then string.sub(ink, 1, 7) else "#808080"
		local a = if type(ink) == "string" and #ink >= 9 then (tonumber(string.sub(ink, 8, 9), 16) or 255) / 255 else 1
		out = base .. string.format("%02x", byte(a * alpha))
	else
		local s = if is_dark then DARK else LIGHT
		local r, g, b = rgb(s.l, s.c, hue % 360)
		out = string.format("#%02x%02x%02x%02x", byte(r), byte(g), byte(b), byte(alpha))
	end
	MADE[key] = out
	return out
end

function M.ink(hue: number?): string
	return hex(hue, 1)
end

function M.canvas(hue: number?, alpha: number?): string
	return hex(hue, alpha or 1)
end

function M.paint(hue: number?, alpha: number?): any
	return ui.raw(hex(hue, alpha or 1), "an orchestrator's hue (ds/orch_hue)")
end

function M.wash_alpha(): number
	return if dark() then DARK.wash else LIGHT.wash
end

function M.wash(hue: number?): any
	return M.paint(hue, M.wash_alpha())
end

function M.line(hue: number?): string
	return hex(hue, if dark() then DARK.line else LIGHT.line)
end

local function read(v: any): number?
	if type(v) == "function" then
		return (v :: any)()
	end
	return v
end

-- Zimmer's faces in place of the dot (ds/orch_face). On by default
-- here; `orch_hue.faces:set(false)` brings the dots back.
M.faces = ui.state("orch_hue.faces", true)
-- How the sidebar shows the orchestrators: "auto" (a row each up to three,
-- then their faces in a grid that widens with them), "list" (a row each) or
-- "grid" (their faces, always); kept on this device.
M.sidebar_view = ui.persist("orch_hue.sidebar_layout", "auto")

-- The grid's columns for `n` orchestrators in `view`, 0 for a list: two by
-- two at four, three wide to six, four wide past, never wider.
function M.grid_cols(n: number, view: string): number
	if view == "list" or (view ~= "grid" and n <= 3) then
		return 0
	end
	return if n <= 4 then 2 elseif n <= 6 then 3 else 4
end
-- A face's size in a tile of a grid `cols` wide (the tile is a cols'th of the
-- sidebar; the face about two thirds of it).
M.GRID_FACE = { [2] = 76, [3] = 54, [4] = 42 } :: { [number]: number }

-- Zimmer's agent colours around OKLCH's wheel: their ink's hue in degrees,
-- their name, their ink (brand.agent.*). Choosing one sets the orchestrator's
-- hue to its angle, so the map and the board's ink match its face.
M.FACE_HUES = {
	{ 20, "cherry", "#f44f5d" },
	{ 42, "ember", "#ee5e14" },
	{ 65, "amber", "#cc7d1b" },
	{ 75, "sand", "#b38a50" },
	{ 95, "citron", "#ac9008" },
	{ 122, "lime", "#82a000" },
	{ 145, "sage", "#19b036" },
	{ 165, "mint", "#05ac7d" },
	{ 185, "lagoon", "#02a99b" },
	{ 219, "sky", "#0aa2c3" },
	{ 255, "cobalt", "#3692fe" },
	{ 285, "iris", "#8a7bfe" },
	{ 320, "orchid", "#c661dc" },
	{ 345, "rose", "#e253ae" },
} :: { { any } }

-- The Zimmer colour nearest a hue (none: graphite).
function M.face_hue(hue: number?): string
	if hue == nil or hue < 0 then
		return "graphite"
	end
	local best, gap = "graphite", 1000
	for _, h in M.FACE_HUES do
		local d = math.abs(((hue % 360) - h[1] + 540) % 360 - 180)
		if d < gap then
			best, gap = h[2], d
		end
	end
	return best
end

-- What a face shows of a thread's status (a chat's, as the Runtime says it): at work, what it
-- is doing (the kind of its `activity`, else plain working); a question for you, waiting on you;
-- failed, stuck; finished and not yet seen, done; else idle. (A paused or rate-limited thread is
-- only idle: its row says why.)
local STATUS_FACE: { [string]: string } = {
	working = "working",
	connecting = "thinking",
	waiting = "thinking",
	input = "waits",
	approval = "waits",
	plan = "waits",
	failed = "stuck",
	done = "done",
}
local ACT_FACE: { [string]: string } = {
	thinking = "thinking",
	reading = "reading",
	editing = "writing",
	running = "running",
	testing = "running",
	building = "running",
	installing = "running",
	merging = "running",
	pushing = "running",
	reviewing = "searching",
	browsing = "browsing",
	delegating = "delegating",
}
function M.status_face(st: string?, activity: any?): string
	local f = st and STATUS_FACE[st] or "idle"
	if f == "working" and type(activity) == "table" then
		return ACT_FACE[activity.kind] or f
	end
	return f
end
function M.chat_face(chat: any): string
	if type(chat) ~= "table" then
		return "idle"
	end
	return M.status_face(chat.status, chat.activity)
end
-- An orchestrator's face: anything of it asking you, waiting on you; else what its own thread
-- shows, its crew at work while it rests read as delegating.
function M.orchestrator_face(own: any, needs: number, working: number): string
	if needs > 0 then
		return "waits"
	end
	local f = M.chat_face(own)
	if (f == "idle" or f == "done") and working > 0 then
		return "delegating"
	end
	return f
end

-- Who wears which face, by hue (the thread that names an orchestrator in
-- every place a dot was): set by account/orchestration from the
-- orchestrators' rows. Its face as chosen, else the one drawn from its id,
-- and its seed. Read in a binding, a change of face paints again.
M.identity = nil :: ((hue: number) -> (string?, number?))?

-- A seed from a string (an orchestrator's id), in the faces' range.
function M.seed_of(id: string): number
	local n = 0
	for i = 1, #id do
		n = (n * 31 + string.byte(id, i)) % 1048576
	end
	return n
end

export type FaceProps = {
	hue: any,
	-- Its face by name (or a function of one); else whoever wears `hue`.
	face: any?,
	-- Its fluid's seed (a crew thread's own); else the wearer's.
	seed: number?,
	-- Its width (else sized for the dot's `size` row: 20, 24 or 28).
	w: number?,
	size: number?,
	pulse: (() -> boolean)?,
	-- A face's state (waits, working, reading…); else working while `pulse`.
	state: (() -> string)?,
	label: string?,
	-- What it is made of, "solid", "glass" or "pixel" (or a function of one); else the person's
	-- choice for every face (`face_material`).
	material: any?,
}

-- What every orchestrator's face is made of, the person's choice (Settings → Appearance, and
-- beside its face as it is chosen): solid, glass or pixel.
-- Pixel by default, and first wherever the materials are offered. (A key of its own since pixel
-- became the default: a choice saved while glass was, while trying them, isn't carried over.)
M.face_material = ui.persist("orch_hue.face_material.pixel", "pixel")
M.MATERIALS = { "pixel", "solid", "glass" }
local MATERIALS: { [string]: boolean } = { solid = true, glass = true, pixel = true }

-- An orchestrator's face, in its colour, doing what it does.
function M.Face(props: FaceProps): Node
	local face = require("@self/orch_face")
	local size = props.size or 8
	local w = props.w or (if size <= 7 then 20 elseif size <= 9 then 24 else 28)
	return ui.presence(function(): string
		local h = read(props.hue)
		local at = if h == nil then -1 else math.floor(h)
		local look, seed = read(props.face), nil
		if M.identity and at >= 0 then
			local worn, s = (M.identity :: any)(at)
			-- (A seed of its own, a crew thread's, wears its own face.)
			look = look or (if props.seed then nil else worn)
			seed = s
		end
		seed = props.seed or seed or (if at < 0 then 7 else (at * 7919 + 101) % 1048576)
		look = if look and look ~= "" and not face.retired[look] then look else face.face_for(seed)
		local made = tostring(if props.material ~= nil then read(props.material) else M.face_material:get())
		if not MATERIALS[made] then
			made = "pixel"
		end
		return `{at}/{look}/{seed}/{made}`
	end, function(key: string): Node
		local at, look, seed, made = string.match(key, "^(-?%d+)/([%w_]+)/(%d+)/(%a+)$")
		return face.Presence {
			w = w,
			seed = tonumber(seed),
			hue = M.face_hue(tonumber(at)) :: any,
			look = look :: any,
			material = made :: any,
			-- (Laid over its slot, as Zimmer's sidebar face is: nothing moves.)
			live = true,
			state = props.state or function(): string
				return if props.pulse and (props.pulse :: () -> boolean)() then "working" else "idle"
			end,
			label = props.label,
		}
	end, {
		-- (A face that changes, its look, colour or material, gives way to the next in a short
		-- crossfade, never a cut; it doesn't scale, as a sprite can't. The new one comes in quickly
		-- and the old one goes late, so the two never let the window show through.)
		enter = motion.transition { opacity = { 0, 1 }, duration = 160, ease = "out(2)" },
		exit = motion.transition { opacity = 0, duration = 160, ease = "in(3)" },
	})
end

-- Its dot. Breathing (dimming to half and back) while `pulse` says so,
-- only while it can be seen, and never with motion reduced.
-- A chat orchestrating, where a chat's glyph would be: a square of its
-- hue.
function M.Tile(props: { hue: any, size: number? }): Node
	local size = props.size or 16
	return ui.div {
		class = "orch-tile",
		w = size,
		h = size,
		shrink = 0,
		rounded = "$radius.sm",
		aria_hidden = true,
		bg = function(): any
			return M.paint(read(props.hue))
		end,
	}
end

function M.Dot(props: FaceProps): Node
	return ui.presence(M.faces, function(on: boolean): Node
		return if on then M.Face(props) else M.PlainDot(props)
	end)
end

function M.PlainDot(props: FaceProps): Node
	local size = props.size or 8
	local el_ref: Element? = nil
	local playing = false
	local seen = false
	local step_key = {}
	ui.on_cleanup(function()
		status().unstep(step_key)
	end)
	local function want(): boolean
		return props.pulse ~= nil and (props.pulse :: () -> boolean)()
	end
	local function sync()
		local el = el_ref
		if not el then
			return
		end
		local should = seen and want() and not motion.reduced_now()
		if status().stepped() then
			-- (Off macOS, stepped on the status clock: ds/status `step`.)
			if should and not playing then
				playing = true
				status().step(step_key, el, function(e: Element, now: number)
					anime.utils.set(e, { opacity = status().sine_at(now, 1, 0.45, 900) })
				end)
			elseif not should and playing then
				playing = false
				status().unstep(step_key)
				anime.utils.set(el, { opacity = 1 })
			end
			return
		end
		if should and not playing then
			playing = true
			local anim = anime.animate(el, {
				opacity = { 1, 0.45 },
				duration = 900,
				ease = "inOutSine",
				loop = true,
				alternate = true,
				frameRate = 30,
			})
			anim.currentTime = ui.now() % 1800
		elseif not should and playing then
			playing = false
			anime.utils.remove(el)
			anime.utils.set(el, { opacity = 1 })
		end
	end
	if props.pulse then
		ui.effect(function()
			want()
			ui.after(0, sync)
		end)
	end
	return ui.div {
		class = "orch-hue-dot",
		w = size,
		h = size,
		shrink = 0,
		rounded = "$radius.full",
		label = props.label,
		bg = function(): any
			return M.paint(read(props.hue))
		end,
		on_visible = if props.pulse
			then function(visible: boolean, el: Element)
				el_ref = el
				seen = visible
				sync()
			end
			else nil,
	}
end

return M
