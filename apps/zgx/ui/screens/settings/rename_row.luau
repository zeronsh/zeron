-- A Settings row renamed where it stands (Devices', Projects'): its name turns into a field over the row, the field's words exactly where the name's were, Save an

local ds = require("@ds")
local control = require("@ds/control")
local sizes = require("@ds/sizes")

local M = {}

function M.lead(icon: any): Node
	return ui.row {
		w = sizes.ROW_LEAD,
		h = sizes.ROW_LEAD,
		shrink = 0,
		items = "center",
		justify = "center",
		rounded = "$radius.lg",
		bg = "$zeron.secondary.bg",
		color = "$text.secondary",
		ds.Icon { name = icon, size = "md" },
	}
end

export type Props = {
	row: Node,
	lead: () -> Node,
	editing: () -> boolean,
	value: State<string>,
	name: Message | string,
	can_save: () -> boolean,
	on_save: () -> (),
	on_cancel: () -> (),
}

function M.Row(props: Props): Node
	local function save()
		if props.can_save() then
			props.on_save()
		end
	end
	return ui.div {
		w_full = true,
		relative = true,
		ui.div {
			w_full = true,
			opacity = function(): number
				return if props.editing() then 0 else 1
			end,
			pointer_events = function(): any
				return if props.editing() then "none" else "auto"
			end,
			disabled = props.editing,
			props.row,
		},
		ui.show(
			props.editing,
			ui.row {
				absolute = true,
				left = 0,
				right = 0,
				top = 0,
				bottom = 0,
				px = "$space.4",
				-- (The field's words on the name's: the row's 12 between its
				-- lead and its name, less the field's 8 of padding and 1 edge.)
				gap = ui.raw((ui.theme.get("space.3") :: number) - (ui.theme.get("space.2") :: number) - control.HAIRLINE, "the field's text on the row's name"),
				items = "center",
				props.lead(),
				ds.TextField {
					value = props.value,
					name = props.name,
					size = "sm",
					grow = 1,
					autofocus = true,
					select_on_focus = true,
					on_commit = function()
						save()
					end,
					on_key = function(e: any): boolean?
						if e.key == "Escape" then
							props.on_cancel()
							return true
						end
						return nil
					end,
				},
				ui.row {
					shrink = 0,
					pl = "$space.3",
					gap = "$space.1",
					items = "center",
					ds.Button {
						ui.t("common.save"),
						size = "sm",
						disabled = function(): boolean
							return not props.can_save()
						end,
						on_click = save,
					},
					ds.Button { ui.t("common.cancel"), tone = "ghost", size = "sm", on_click = props.on_cancel },
				},
			}
		),
	}
end

return M
