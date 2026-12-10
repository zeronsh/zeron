local Button = require("@self/button")
local Icon = require("@self/icon")
local Menu = require("@self/menu")
local Kbd = require("@self/kbd")
local FadeText = require("@self/fade_text")
local locale = require("@self/locale")
local control = require("@self/control")
local Text = require("@self/text")
local motion = require("@self/motion")
local sizes = require("@self/sizes")

-- The seam between its two halves: the label's ink, this faint.
local SEAM_OPACITY = 0.25

export type Item = {
	label: string | Message,
	icon: Icon.Name?,
	description: (string | Message)?,
	shortcut: string?,
	danger: boolean?,
	disabled: boolean?,
	on_click: (() -> ())?,
}
export type Props = {
	[number]: Child,
	on_click: (() -> ())?,
	items: { Item },
	tone: Button.Tone?,
	size: Button.Size?,
	disabled: (boolean | () -> boolean)?,
	menu_label: (string | Message)?,
}

local RADIUS: { [Button.Size]: string } = { xs = "$radius.lg", sm = "$radius.md", md = "$radius.lg", lg = "$radius.lg" }
local SQUARE: { [Button.Size]: number } = { xs = 24, sm = 28, md = 32, lg = 40 }
local FILL: { [Button.Tone]: string } = {
	primary = "$zeron.primary.bg",
	secondary = "$zeron.secondary.bg",
	ghost = "transparent",
	accent = "$accent",
	danger = "$zeron.destructive.bg",
}

return ui.component(function(props: Props): Node
	local open = ui.use_state(false)
	local size: Button.Size = props.size or "md"
	local tone: Button.Tone = props.tone or "primary"
	local function off(): boolean
		local d = props.disabled
		return if type(d) == "function" then d() else d == true
	end
	-- Inside the halves: the row round them clips anything outside.
	local ring: Styles = control.ring_inset
	local face: Button.Props = {
		tone = tone,
		size = size,
		disabled = props.disabled,
		on_click = props.on_click,
		focus = ring,
		rounded = 0,
	}
	for _, c in ipairs(props :: any) do
		table.insert(face, c)
	end
	local chevron = Button(Menu.trigger {
		tone = tone,
		size = size,
		icon = true,
		label = props.menu_label or locale.t("ds.split_button.more"),
		disabled = props.disabled,
		w = SQUARE[size] - 4,
		rounded = 0,
		focus = ring,
		expanded = function()
			return open:get()
		end,
		on_click = function()
			open:toggle()
		end,
		ui.div {
			rotate = motion.spring(open, motion.sprung({ from = 0, to = 180 }, "control")),
			Icon { name = "alt-arrow-down", size = "sm" },
		},
	})
	local lit = ui.use_state(0)
	local els: { any } = {}
	local rows: { Node } = {}
	for i, item in props.items do
		local ink = if item.disabled then "$text.disabled" elseif item.danger then "$danger" else "$text.primary"
		table.insert(rows, ui.menu_item(Menu.lights(Menu.look({
			label = item.label,
			disabled = item.disabled,
			on_click = item.on_click,
			if item.icon then Menu.glyph(item.icon, if item.disabled then "$text.disabled" elseif item.danger then "$danger" else nil) else nil,
			if item.description
				then ui.column {
					grow = 1,
					min_w = 0,
					gap = "$zeron.space.hair",
					FadeText { item.label, style = "body", color = ink },
					Text { item.description, style = "caption", tone = "tertiary", wrap = true },
				}
				else FadeText { item.label, style = "body", grow = 1, color = ink },
			if item.shortcut then Kbd { keys = item.shortcut, tone = "quiet" } else nil,
		}, item.description ~= nil), i, lit, els)))
	end
	return ui.row {
		shrink = 0,
		items = "center",
		rounded = RADIUS[size],
		overflow = "hidden",
		Button(face),
		ui.div {
			w = control.HAIRLINE,
			h = SQUARE[size],
			shrink = 0,
			relative = true,
			-- Behind it, the tone's own fill, so the two halves read as one
			-- (dimmed with them).
			-- (A disabled primary wears the quiet fill, as Button does.)
			bg = function(): string
				return if tone == "primary" and off() then "$zeron.secondary.bg" else FILL[tone]
			end,
			opacity = function()
				return if off() then 0.4 else 1
			end,
			ui.div {
				absolute = true,
				left = 0,
				top = ui.theme.get("space.2") :: number,
				bottom = ui.theme.get("space.2") :: number,
				w = control.HAIRLINE,
				bg = function(): string
					if tone == "primary" then
						return if off() then "$text.primary" else "$zeron.primary.text"
					end
					return if tone == "accent" then "$accent.text" elseif tone == "danger" then "$zeron.destructive.text" else "$text.primary"
				end,
				opacity = SEAM_OPACITY,
			},
		},
		ui.menu(Menu.panel {
			open = open,
			anchor = chevron,
			placement = { side = "bottom", align = "end", offset = 4 },
			w = sizes.SPLIT_MENU,
			ui.column { w_full = true, p = "$space.1", gap = "$zeron.list.gap", table.unpack(rows) },
		}),
	}
end)
