local Surface = require("@self/surface")
local Avatar = require("@self/avatar")
local ToggleButton = require("@self/toggle_button")
local FadeText = require("@self/fade_text")
local locale = require("@self/locale")

export type Props = {
	name: () -> string,
	id: (() -> string?)?,
	avatar: (() -> string?)?,
	on_user: () -> (),
	user_open: () -> boolean,
	on_settings: () -> (),
	settings_open: () -> boolean,
}

return function(props: Props): Node
	local on = ui.use_state(props.settings_open())
	ui.effect(function()
		local v = props.settings_open()
		if on:peek() ~= v then
			on:set(v)
		end
	end)
	return ui.row {
		w_full = true,
		gap = "$zeron.list.gap",
		items = "center",
		Surface {
			depth = "flat",
			selected = props.user_open,
			on_click = props.on_user,
			label = props.name,
			grow = 1,
			min_w = 0,
			h = "$zeron.sidebar.row",
			border = 0,
			items = "center",
			direction = "row",
			ui.div {
				w = "$zeron.sidebar.row",
				h = "$zeron.sidebar.row",
				shrink = 0,
				items = "center",
				justify = "center",
				ui.presence(function(): string
					return (if props.id then props.id() else nil) or props.name()
				end, function(seed: string): Node
					return Avatar {
						seed = seed,
						size = 20,
						label = props.name(),
						src = function(): string?
							return if props.avatar then props.avatar() else nil
						end,
					}
				end),
			},
			FadeText {
				props.name,
				style = "body_strong",
				grow = 1,
				min_w = 0,
				mr = "$space.2",
				color = "$text.primary",
			},
		},
		ToggleButton {
			on = on,
			label = locale.s("ds.account_row.settings"),
			icon = "settings",
			tone = "quiet",
			w = "$zeron.sidebar.row",
			h = "$zeron.sidebar.row",
			rounded = "$radius.lg",
			shrink = 0,
			on_change = function()
				props.on_settings()
			end,
		},
	}
end
