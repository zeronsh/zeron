local Settings = require("@self/settings")
local Icon = require("@self/icon")
local FadeText = require("@self/fade_text")
local Button = require("@self/button")
local skeleton = require("@self/skeleton")
local control = require("@self/control")
local locale = require("@self/locale")
local Text = require("@self/text")
local motion = require("@self/motion")
local sizes = require("@self/sizes")

local M = {}

export type Org = { name: string, detail: (string | Message | () -> string)? }

-- A mark's size: an agent's in Your agents (ds.Mark at 32).
local MARK = sizes.ROW_LEAD
-- How far the wash stands in from the row's edges.
local WASH_INSET = 4

local function mark(name: string): Node
	return ui.row {
		w = MARK,
		h = MARK,
		shrink = 0,
		items = "center",
		justify = "center",
		rounded = control.tile_radius(MARK),
		bg = "$zeron.secondary.bg",
		Text { string.upper(string.sub(name, 1, 1)), style = "body_strong", tone = "secondary" },
	}
end

local function words(o: Org, picked: (() -> boolean)?): Node
	return ui.column {
		grow = 1,
		min_w = 0,
		gap = "$zeron.space.hair",
		FadeText {
			o.name,
			style = "body_strong",
			color = if picked
				then function()
					return if picked() then "$text.primary" else "$text.secondary"
				end
				else "$text.primary",
		},
		if o.detail
			then FadeText { o.detail, style = "caption", color = "$text.tertiary" }
			else nil,
	}
end

local function shape(props: { [any]: any }, wash: (() -> string)?, kids: { Node }): Node
	props.w_full = true
	props.px = "$space.4"
	props.py = "$space.3"
	props.gap = "$space.3"
	props.items = "center"
	props.relative = true
	if wash then
		table.insert(props, ui.div {
			absolute = true,
			left = WASH_INSET,
			right = WASH_INSET,
			top = WASH_INSET,
			bottom = WASH_INSET,
			rounded = control.nested("$radius.xl", 1, WASH_INSET),
			pointer_events = "none",
			bg = wash,
		})
	end
	for _, k in kids do
		table.insert(props, k)
	end
	return ui.row(props)
end

type OrgProps = { org: Org, on_open: () -> (), selected: () -> boolean, on_select: () -> () }

local function check(on: () -> boolean): Node
	return ui.div {
		shrink = 0,
		color = "$accent",
		opacity = ui.tween(ui.computed(function(): number
			return if on() then 1 else 0
		end), motion.step("fast")),
		Icon { name = "check", size = "md" },
	}
end

local OrgRow = ui.component(function(props: OrgProps): Node
	local hovered = ui.use_state(false)
	return shape({
		role = "radio",
		checked = props.selected,
		label = props.org.name,
		focusable = true,
		cursor = "pointer",
		focus = control.ring_inset,
		on_hover = function(inside: boolean)
			hovered:set(inside)
		end,
		on_press = function(e: any)
			props.on_select()
			if (e.clicks or 1) >= 2 then
				props.on_open()
			end
		end,
		on_key = function(e: any): boolean
			if e.key == "Enter" then
				props.on_select()
				props.on_open()
				return true
			elseif e.key == " " then
				props.on_select()
				return true
			end
			return false
		end,
	}, function(): string
		return if hovered:get() then "$hover" else "transparent"
	end, { mark(props.org.name), words(props.org, props.selected), check(props.selected) })
end)

function M.Org(props: OrgProps): Node
	return OrgRow(props)
end

function M.Invitation(props: { name: string, from: string, on_accept: () -> (), on_decline: () -> () }): Node
	return shape({}, nil, {
		mark(props.name),
		words({ name = props.name, detail = locale.t("ds.org_list.invited", { from = props.from }) }),
		ui.row {
			gap = "$space.1",
			items = "center",
			shrink = 0,
			Button { locale.t("ds.org_list.decline"), tone = "ghost", size = "sm", on_click = props.on_decline },
			Button { locale.t("ds.org_list.accept"), tone = "secondary", size = "sm", on_click = props.on_accept },
		},
	})
end

function M.List(items: { Node }): Node
	return Settings.Group(items :: any)
end

M.Each = Settings.Each

function M.Loading(): Node
	return Settings.Group {
		skeleton.Row { title = 120, line = 0, trail = 0 },
		skeleton.Row { title = 150, line = 0, trail = 0 },
	}
end

return M
