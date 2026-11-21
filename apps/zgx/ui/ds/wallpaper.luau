-- A new chat's wallpaper, as Zeron's: whatever stands in it (a picture of
-- your own, or what a plugin draws there) under one of Zeron's effects,
-- drawn over it as one picture (dither, ASCII, halftone, scanlines), faded
-- from the top, full, to nothing at its foot. The main window's new chat
-- draws it in its page's card; the gallery's App shell shows it (and every
-- effect).
--
--   Wallpaper {
--   	effect = state,              "none" | "dither" | "ascii" | "halftone" | "scanlines"
--   	shown = fn,                  whether it shows (a new chat's; a session has none)
--   	key = fn,                    what stands in it now ("" nothing), and
--   	content = function(key) … end   builds that, filling the art's box
--   	picture = fn,                the picture standing there (its grid, for the effects)
--   	width = state, beside = fn,  where the window is (below)
--   	provide = { … },             what its content reads (`ui.use_context`)
--   }
--
-- The art holds still in the window as its box moves under it: it's laid
-- `width` wide (the window's) from the box's right edge, moved right by
-- `beside` (what stands between the box and the window's right, a panel),
-- and the box shows what of it falls inside. A sidebar or a panel sliding
-- only moves the box's edges: the art, its effect and the effect's grid
-- (the picture's own pixels) stay where they are. A window resized lays
-- the art out again, covering it (zgx's `fit`), with no script when
-- `width` is a state.
-- Changing what stands in it, or the effect, crossfades (an effect is its
-- layer's shader, given as it is made); `intensity`, `density` and `faded`
-- change in place.
--
-- `Picture { src, w, h, x, y, zoom }` is a picture laid in it as Zeron lays
-- its new-thread background: covering the box, `zoom` times that (1 to 4),
-- the overflow cut at `x`, `y` (0 to 1: from the left or top edge, 0.5
-- centred). `w`, `h` are its size in pixels.
--
-- `follow(box, px, py)` is the props a page puts on its box so what
-- stands in it can follow the pointer (`px`, `py`, 0 to 1, 0.5 at rest).

local motion = require("@self/motion")
local effects = require("@self/effects")

local M = {}

export type Props = {
	effect: (State<string> | () -> string)?,
	shown: (() -> boolean)?,
	key: () -> string,
	content: (key: string) -> Node,
	picture: (() -> Picture?)?,
	provide: { [string]: any }?,
	intensity: (State<string> | () -> string)?,
	density: (State<string> | () -> string)?,
	faded: (State<boolean> | () -> boolean)?,
	width: (number | State<number> | () -> number)?,
	beside: (State<number> | () -> number)?,
}

export type Picture = { src: string, w: number, h: number, x: number?, y: number?, zoom: number? }

M.EFFECTS = { "none", "dither", "ascii", "halftone", "scanlines" }

M.MIN_ZOOM, M.MAX_ZOOM = 1, 4

M.INTENSITY = { subtle = 0.6, medium = 1, strong = 1.3 } :: { [string]: number }
M.DENSITY = { sparse = 0.25, medium = 0, dense = -0.2 } :: { [string]: number }

local function read<T>(v: any, fallback: T): T
	if v == nil then
		return fallback
	elseif type(v) == "function" then
		local f: () -> T = v
		return f()
	elseif type(v) == "userdata" or (type(v) == "table" and getmetatable(v) ~= nil) then
		return v:get()
	end
	return v
end

local function light(): boolean
	local kind = ui.theme.kind()
	return kind == "light" or kind == "high-contrast-light"
end

function M.follow(box: any, px: State<number>, py: State<number>, while_shown: (() -> boolean)?): ContainerProps
	return {
		on_pointer_move = function(e)
			if while_shown and not while_shown() then
				return
			end
			local w = box.width or 1
			local h = box.height or 1
			px:set(math.clamp((e.local_x or 0) / w, 0, 1))
			py:set(math.clamp((e.local_y or 0) / h, 0, 1))
		end,
		on_hover = function(inside: boolean)
			if not inside then
				px:set(0.5)
				py:set(0.5)
			end
		end,
	}
end

function M.cover(p: Picture, bw: number, bh: number): { left: number, top: number, w: number, h: number }
	local zoom = math.clamp(p.zoom or 1, M.MIN_ZOOM, M.MAX_ZOOM)
	local scale = math.max(bw / math.max(1, p.w), bh / math.max(1, p.h)) * zoom
	local w, h = p.w * scale, p.h * scale
	return { left = (bw - w) * math.clamp(p.x or 0.5, 0, 1), top = (bh - h) * math.clamp(p.y or 0.5, 0, 1), w = w, h = h }
end

function M.Picture(p: Picture): Node
	local x, y = math.clamp(p.x or 0.5, 0, 1), math.clamp(p.y or 0.5, 0, 1)
	return ui.div {
		absolute = true,
		left = 0,
		right = 0,
		top = 0,
		bottom = 0,
		overflow = "hidden",
		ui.image {
			src = p.src or "",
			w_full = true,
			h_full = true,
			fit = "cover",
			object_position = { x, y },
			origin = { x, y },
			scale = math.clamp(p.zoom or 1, M.MIN_ZOOM, M.MAX_ZOOM),
			aria_hidden = true,
		},
	}
end

local FADE = 320

function M.Wallpaper(props: Props): Node
	local function effect(): string
		return read(props.effect, "none")
	end
	local function shown(): boolean
		return props.shown == nil or props.shown()
	end
	local function what(): string
		if shown() or (props.picture and props.picture()) then
			return props.key()
		end
		return ""
	end
	local function key(): string
		local w = what()
		if w == "" then
			return ""
		end
		return `{effect()}|{w}`
	end
	local function strength(): number
		return M.INTENSITY[read(props.intensity, "medium")] or 1
	end
	local function threshold(): number
		return M.DENSITY[read(props.density, "medium")] or 0
	end
	local function faded(): boolean
		return read(props.faded, true)
	end
	return ui.div {
		absolute = true,
		left = 0,
		right = 0,
		top = 0,
		bottom = 0,
		pointer_events = "none",
		opacity = function(): number
			return if shown() then 1 else 0
		end,
		ui.presence(key, function(k: string): Node
			if k == "" then
				return ui.div {}
			end
			local how, w = string.match(k, "^([^|]*)|(.*)$")
			how = how or "none"
			local picture = if props.picture then props.picture() else nil
			return ui.div {
				id = "wallpaper-layer",
				absolute = true,
				right = 0,
				top = 0,
				bottom = 0,
				w = props.width or "100%",
				x = props.beside,
				overflow = "hidden",
				provide = props.provide,
				layer_on = shown,
				layer_shader = effects.shader(how),
				layer_params = function(): { any }
					return effects.params {
						strength = strength(),
						threshold = threshold(),
						light = light(),
						faded = faded(),
						picture = picture,
					}
				end,
				props.content(w or ""),
			}
		end, {
			absolute = true,
			left = 0,
			right = 0,
			top = 0,
			bottom = 0,
			pointer_events = "none",
			-- The new art fades in as itself (the box the effect already draws
			-- through, not a box of its own inside it) over the old leaving.
			-- The old holds on as the new comes (an ease in against the new's
			-- ease out), so the two together never let the card show between:
			-- both easing out dimmed the art by a fifth mid-way.
			enter = motion.transition({ opacity = { 0, 1 }, duration = FADE, ease = motion.CURVES.enter }),
			exit = motion.transition({ opacity = 0, duration = FADE, ease = "in(3)" }),
		}),
	}
end

return M
