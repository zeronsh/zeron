local ds = require("@ds")
local kit = require("@demos/example_kit")
local CardActions = require("@ds/card_actions")
local prefers = require("@ds/prefers")

local shown = ui.state("ex_card_state", "ready")
local direction = ui.state("ex_card_direction", "stage")

local SKY = "assets/cards/blossom/sky.webp"
local YOU = {
	number = 1378,
	name = "Mara",
	username = "mara",
	since = "Oct 30, 2026",
	layers = {
		{ src = SKY, depth = 0 },
		{ src = "assets/cards/blossom/far.webp", depth = 1 },
		{ src = "assets/cards/blossom/near.webp", depth = 2 },
		{ src = "assets/cards/blossom/detail.webp", depth = 3 },
	},
	holo = "glyph",
}

local W, H = 300, 420
local WIN_W, WIN_H = 680, 500

local STATES = {
	{ value = "ready", label = "Ready" },
	{ value = "shared", label = "Shared" },
	{ value = "copied", label = "Copied" },
	{ value = "failed", label = "Failed" },
}
local DIRECTIONS = {
	{ value = "stage", label = "Stage" },
	{ value = "tilt", label = "Tilt" },
	{ value = "deal", label = "Deal" },
}

local function reduced(): boolean
	return prefers.reduced_motion:get()
end

local function status(): string
	return if shown:get() == "failed" then "Couldn't save the picture. Try again." else ""
end

local function control(vertical: boolean?, w: number?): Node
	return CardActions { state = shown, vertical = vertical, w = w }
end

local function failure(align: TextAlign?, lines: number?): Node
	local line = ui.theme.get("font.line.md") :: number
	return ui.text {
		status,
		align = align,
		h = line * (lines or 1),
		text_size = "$font.size.md",
		line_height = "$font.line.md",
		color = "$zeron.tone.danger.ink",
		wrap = true,
	}
end

local function card(z: number): Node
	return ui.div {
		zoom = z,
		shrink = 0,
		ds.MemberCard {
			number = YOU.number,
			name = YOU.name,
			since = YOU.since,
			layers = YOU.layers,
			holo = YOU.holo,
			arrive = true,
		},
	}
end

local GLOW_BLUR = 36
local function glow(box: { left: number, right: number, top: number, bottom: number }): Node
	local w = WIN_W - box.left - box.right
	local h = WIN_H - box.top - box.bottom
	return ui.div {
		absolute = true,
		left = box.left,
		right = box.right,
		top = box.top,
		bottom = box.bottom,
		overflow = "hidden",
		fade_sides = { h / 2, w / 2, h / 2, w / 2 },
		pointer_events = "none",
		ui.div {
			w_full = true,
			h_full = true,
			blur = GLOW_BLUR,
			opacity = "$zeron.card.glow",
			ui.image { src = SKY, w_full = true, h_full = true, fit = "cover" },
		},
	}
end

local function later(after: number, node: Node): Node
	return ui.div {
		opacity = if reduced() then 1 else 0,
		on_mount = function(el)
			if reduced() then
				return
			end
			ui.after(after, function()
				anime.animate(el, { opacity = { 0, 1 }, y = { 10, 0 }, duration = 420, ease = "out(3)" })
			end)
		end,
		node,
	}
end

local function address(align: TextAlign?): Node
	return ui.text {
		`zeron.sh/c/{YOU.username}`,
		align = align,
		text_size = "$font.size.sm",
		line_height = "$font.line.sm",
		color = "$text.tertiary",
	}
end

local function headline(text: string, align: TextAlign?): Node
	return ui.text {
		text,
		align = align,
		text_size = "$font.size.xl",
		line_height = "$font.line.xl",
		weight = "$font.weight.semibold",
		color = "$text.primary",
		wrap = true,
	}
end

local function stage_direction(inset: number): Node
	local z = 0.64
	return ui.div {
		absolute = true,
		left = 0,
		right = 0,
		top = 0,
		bottom = 0,
		glow { left = 40, right = 40, top = -40, bottom = 40 },
		ui.column {
			absolute = true,
			left = 0,
			right = 0,
			top = 48,
			items = "center",
			gap = "$space.3",
			headline("Share your card", "center"),
			card(z),
			address(),
			control(),
			ui.div { mt = ui.raw(-4, "the failure's line a touch nearer the control than the control is to the card"), failure("center") },
		},
	}
end

local function tilt_direction(inset: number, pad: number): Node
	local z = 0.9
	return ui.div {
		absolute = true,
		left = 0,
		right = 0,
		top = 0,
		bottom = 0,
		glow { left = 240, right = -80, top = -80, bottom = 80 },
		ui.div {
			absolute = true,
			left = 372,
			top = -46,
			rotate = 8,
			card(z),
		},
		ui.column {
			absolute = true,
			left = inset + pad,
			top = 126,
			w = 300,
			gap = "$space.5",
			ds.Text { "Share\nyour card", style = "display", heading = 1, wrap = true },
			ui.column {
				items = "start",
				gap = "$space.3",
				address(),
				control(true, 168),
				failure(),
			},
		},
	}
end

local function deal_direction(inset: number, pad: number): Node
	local z = 0.8
	local side = 152
	return ui.div {
		absolute = true,
		left = 0,
		right = 0,
		top = 0,
		bottom = 0,
		ui.row {
			absolute = true,
			left = 0,
			right = 0,
			top = 76,
			justify = "center",
			card(z),
		},
		later(700, ui.column {
			absolute = true,
			left = inset + pad,
			top = 190,
			w = side,
			gap = "$space.2",
			ds.Text { "Share\nyour card", style = "title", heading = 1, wrap = true },
			ui.text { "Yours from today.", text_size = "$font.size.md", line_height = "$font.line.md", color = "$text.secondary", wrap = true },
			address(),
		}),
		later(820, ui.column {
			absolute = true,
			right = inset,
			top = 190,
			w = side,
			gap = "$space.3",
			control(true, side),
			failure(nil, 2),
		}),
	}
end

return {
	id = "ex_card",
	title = "Your card",
	about = "Right after an account is made: your member card, whole and in the light, dealt onto the screen with its foil catching the light once, tilting under the pointer. Share it on X, copy its link or keep the picture, from one quiet control beside it; or just continue. Three compositions to compare: centred on a glow, tilted off the corner, or alone at the centre with the rest arriving after. Each action settles in place; a failure says so without moving anything.",
	demo = function()
		local inset = ui.theme.get("space.6") :: number
		local pad = ui.theme.get("space.4") :: number
		local builders: { [string]: () -> Node } = {
			stage = function()
				return stage_direction(inset)
			end,
			tilt = function()
				return tilt_direction(inset, pad)
			end,
			deal = function()
				return deal_direction(inset, pad)
			end,
		}
		return kit.stage {
			states = STATES,
			state = shown,
			also = ui.row {
				gap = "$space.2",
				items = "center",
				ds.Text { "Direction", style = "caption", tone = "tertiary" },
				ds.Segmented { value = direction, options = DIRECTIONS, label = "Direction" },
			},
			w = WIN_W,
			h = WIN_H,
			kit.step {
				continue = { label = "Continue" },
				ui.presence(direction, function(d: string): Node
					return builders[d]()
				end, { enter = { opacity = { 0, 1 }, duration = 240 }, exit = { opacity = 0, duration = 160 } }),
			},
		}
	end,
}
