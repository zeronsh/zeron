local Avatar = require("@self/avatar")
local control = require("@self/control")
local status = require("@self/status")
local FadeText = require("@self/fade_text")
local skeleton = require("@self/skeleton")
local locale = require("@self/locale")
local Text = require("@self/text")

-- The name of someone not known yet, while it loads.
local UNKNOWN_NAME = { w = 72, h = 10 }

local M = {}

export type Who = { id: string, name: string, src: (string | () -> string?)?, unknown: boolean? }

local CUT = ui.layer_shader([[
fn layer(input:LayerInput)->vec4<f32> {
 let w=input.size.x;
 let d=distance(input.p,vec2(input.params[0].x*w,.5*input.size.y))-input.params[0].y*w;
 return vec4(input.color.rgb,input.color.a*smoothstep(-.5,.5,d));
}
]])
M.CUT = CUT

function M.cut_into(held: { [any]: any }, size: number, cut: { x: number, r: number })
	held.layer_shader = CUT
	held.layer_params = { { cut.x / size, cut.r / size, 0, 0 }, { 0, 0, 0, 0 }, { 0, 0, 0, 0 }, { 0, 0, 0, 0 } }
end

local function face(who: Who, size: number, cut: { x: number, r: number }?): Node
	if who.unknown then
		return skeleton.Bar { w = size, h = size, rounded = "$radius.full" }
	end
	if type(who.src) == "function" then
		local later = who.src :: () -> string?
		local held: { [any]: any } = {
			w = size,
			h = size,
			shrink = 0,
			relative = true,
			rounded = "$radius.full",
			overflow = "hidden",
			label = who.name,
			Avatar { seed = who.id, size = size, label = who.name },
			ui.image {
				absolute = true,
				left = 0,
				top = 0,
				w = size,
				h = size,
				fit = "cover",
				src = function(): string
					return later() or ""
				end,
			},
		}
		if cut then
			held.layer_shader = CUT
			held.layer_params = { { cut.x / size, cut.r / size, 0, 0 }, { 0, 0, 0, 0 }, { 0, 0, 0, 0 }, { 0, 0, 0, 0 } }
		end
		return ui.div(held)
	end
	if who.src then
		local picture: { [any]: any } = {
			w = size,
			h = size,
			shrink = 0,
			rounded = "$radius.full",
			overflow = "hidden",
			label = who.name,
			relative = true,
			ui.image { src = who.src :: string, w_full = true, h_full = true, fit = "cover" },
		}
		if cut then
			picture.layer_shader = CUT
			picture.layer_params = { { cut.x / size, cut.r / size, 0, 0 }, { 0, 0, 0, 0 }, { 0, 0, 0, 0 }, { 0, 0, 0, 0 } }
		end
		return ui.div(picture)
	end
	return Avatar { seed = who.id, size = size, label = who.name, cut = cut }
end
M.face = face

function M.name(who: Who, text: string?, weight: string?): Node
	if who.unknown then
		return skeleton.Bar { w = UNKNOWN_NAME.w, h = UNKNOWN_NAME.h, rounded = "$radius.sm" }
	end
	return ui.text { who.name, literal = true, shrink = 0, text_size = text, weight = weight or "$font.weight.medium", color = "$text.primary" }
end

export type StackProps = { people: { Who }, size: number?, max: number?, label: string? }

function M.AvatarStack(props: StackProps): Node
	local size = props.size or 20
	local max = props.max or 4
	local people = props.people
	local shown = math.min(#people, max)
	if #people == max + 1 then
		shown = #people
	end
	local overlap = math.floor(size * 0.3)
	local GAP = 1.5
	local next_cut = { x = size - overlap + size / 2, r = size / 2 + GAP }
	local names: { string } = {}
	for _, p in people do
		table.insert(names, p.name)
	end
	local rest = #people - shown
	local items: { Node } = {}
	for i = 1, shown do
		local covered = i < shown or rest > 0
		table.insert(items, ui.div {
			shrink = 0,
			ml = if i == 1 then 0 else control.overlap(overlap),
			face(people[i], size, if covered then next_cut else nil),
		})
	end
	if rest > 0 then
		table.insert(items, ui.div {
			shrink = 0,
			ml = control.overlap(overlap),
			ui.row {
				w = size,
				h = size,
				rounded = "$radius.full",
				bg = "$zeron.secondary.hover",
				items = "center",
				justify = "center",
				ui.text {
					`+{rest}`,
					text_size = if size >= 24 then "$font.size.xs" else ui.raw(9, "a count inside a face under 24 points"),
					weight = "$font.weight.medium",
					tabular = true,
					color = "$text.secondary",
				},
			},
		})
	end
	return ui.row {
		shrink = 0,
		items = "center",
		label = props.label or table.concat(names, ", "),
		tooltip = table.concat(names, ", "),
		table.unpack(items),
	}
end

export type PersonProps = Who & { size: number?, detail: (string | Node)? }

function M.Person(props: PersonProps): Node
	local size = props.size or 20
	local detail = props.detail
	return ui.row {
		gap = "$space.2",
		items = "center",
		min_w = 0,
		face(props, size),
		FadeText {
			props.name,
			text_size = if size >= 24 then "$font.size.md" else "$font.size.sm",
			weight = "$font.weight.medium",
			color = "$text.primary",
		},
		if type(detail) == "string"
			then Text { detail, style = "caption", tone = "tertiary", shrink = 0 }
			else detail,
	}
end

local long = locale.ago
M.long = long

local exact = locale.exact
M.exact = exact

export type TimestampProps = { at: number, compact: boolean?, size: ("xs" | "sm" | "md")?, tone: ("secondary" | "tertiary")? }

M.Timestamp = ui.component(function(props: TimestampProps): Node
	local now = ui.use_state(os.time())
	local timer = anime.createTimer {
		duration = 60000,
		loop = true,
		onLoop = function()
			now:set(os.time())
		end,
	}
	ui.on_cleanup(function()
		timer:cancel()
	end)
	local size = props.size or "sm"
	return ui.text {
		function()
			local ago = now:get() - props.at
			return if props.compact then status.ago(ago) else long(ago)
		end,
		shrink = 0,
		tabular = true,
		text_size = `$font.size.{size}`,
		color = if props.tone == "secondary" then "$text.secondary" else "$text.tertiary",
		tooltip = exact(props.at),
	}
end)

return M
