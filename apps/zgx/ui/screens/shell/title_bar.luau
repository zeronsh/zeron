-- The main window's title bar: the design system's (ds.TitleBar: the window's buttons, the sidebar's toggle, back and forward, at Zeron's places), over the window

local ds = require("@ds")
local auth = require("@account/auth")
local route = require("@app/screens/shell/route")
local fit = require("@app/screens/shell/fit")
local boundary = require("@app/screens/shell/boundary")
local locale = require("@ds/locale")

local actions_width = ui.state("shell_titlebar_actions_w", 0)

export type Props = {
	collapsed: State<boolean>,
	files: State<boolean>,
	art: () -> boolean,
	caption_over_art: boolean?,
	panel_on_home: boolean?,
}

local function corner_card(size: number): Node
	local s = size / 24
	local stroke = 1.75
	local function raw(v: number): any
		return ui.raw(v, "the glyph's own geometry, scaled from its 24-unit source")
	end
	return ui.div {
		w = size,
		h = size,
		shrink = 0,
		ui.div {
			absolute = true,
			left = (3 - stroke / 2) * s,
			top = (4 - stroke / 2) * s,
			w = (18 + stroke) * s,
			h = (16 + stroke) * s,
			rounded = raw((4 + stroke / 2) * s),
			border = "$zeron.glyph.stroke",
			border_color = "$zeron.bar.ink",
		},
		ui.div {
			absolute = true,
			right = 6.5 * s,
			top = 7.5 * s,
			w = 5.5 * s,
			h = 4.5 * s,
			rounded = raw(0.875 * s),
			bg = "$zeron.bar.ink",
		},
	}
end

return function(props: Props): Node
	local size = ds.island.metrics().control
	local function lanes(): any
		return boundary.load("@app/screens/chat/lanes")
	end
	local function badge(): number
		local l = lanes()
		return if l and l.badge then (l.badge :: any)() else 0
	end
	local actions = ui.row {
		id = "titlebar-actions",
		items = "center",
		gap = "$zeron.island.gap",
		ui.show(function(): boolean
			return auth.signed_in:get() and route.current:get().name == "session"
		end, function(): Node?
			local controls: any = boundary.load("@app/screens/chat/share_controls")
			return if controls then controls.View() else nil
		end),
		ui.show(
			function(): boolean
				local l = lanes()
				return route.current:get().name == "session" and l ~= nil and l.on ~= nil and (l.on :: any)() == true
			end,
			ui.div {
				relative = true,
				ds.IconButton {
					id = "titlebar-session-details",
					label = function(): string
						local l = lanes()
						local open = l and l.shown and (l.shown :: any)()
						return locale.s(if open then "shell.title_bar.hide_details" else "shell.title_bar.show_details")
					end,
					tooltip_side = "bottom",
					w = size,
					h = size,
					tone = "bar",
					lit = function(): boolean
						local l = lanes()
						return l ~= nil and l.shown ~= nil and (l.shown :: any)() == true
					end,
					on_click = function()
						local l = lanes()
						if l and l.toggle then
							(l.toggle :: any)()
						end
					end,
					corner_card(16),
				},
				ui.show(
					function(): boolean
						return badge() > 0
					end,
					ui.row {
						absolute = true,
						right = -2,
						top = -2,
						h = 13,
						min_w = 13,
						px = ui.raw(3, "production's titlebar count badge (running_pill.rs): its digits 3 in from its round ends"),
						items = "center",
						justify = "center",
						rounded = "$radius.full",
						bg = "$zeron.status.working",
						pointer_events = "none",
						ui.text {
							function(): string
								local n = badge()
								return if n > 99 then "99+" else tostring(n)
							end,
							text_size = "$font.size.xs",
							weight = "$font.weight.medium",
							color = "$background",
							tabular = true,
						},
					}
				),
			}
		),
		ui.show(
			function(): boolean
				local name = if props.panel_on_home == true then route.chat:get().name else route.current:get().name
				return name == "session" or name == "plugin" or (props.panel_on_home == true and name == "home")
			end,
			ds.IconButton {
				label = ui.t("shell.title_bar.panel"),
				tooltip = locale.s("shell.title_bar.panel_tooltip", { key = ui.shortcut_text("cmd+r") }),
				tooltip_side = "bottom",
				w = size,
				h = size,
				tone = "bar",
				on_click = function()
					fit.toggle_panel()
				end,
				ds.SidebarIcon { open = props.files, side = "right", size = 16, ink = "$zeron.bar.ink" },
			}
		),
	}
	return ui.div {
		id = "titlebar",
		absolute = true,
		left = 0,
		right = 0,
		top = 0,
		pointer_events = "none",
		ds.TitleBar {
			collapsed = props.collapsed,
			on_toggle = fit.toggle_sidebar,
			island = function(): boolean
				return props.collapsed:get() and props.art()
			end,
			can_back = route.can_back,
			can_forward = route.can_forward,
			on_back = route.back,
			on_forward = route.forward,
			actions = actions,
			actions_island = props.art,
			caption_over_art = props.caption_over_art,
			actions_width = actions_width,
		},
	}
end
