-- Surfaces: what content sits in when it doesn't sit straight on the glass.
-- `Surface { kind = "raised", … }`. Depth is the theme's to say (lighter and
-- lit in dark, whiter and lined in light): the kinds only name it through
-- tokens. Selection (`selected = true`, or a state or function choosing it)
-- is its own fill, ring, highlight and lift; hover is a wash.

local control = require("@self/control")
local Tooltip = require("@self/tooltip")

local recipe = ui.variants {
	base = {
		rounded = "$radius.lg",
		border = control.HAIRLINE,
		border_color = "transparent",
	},
	variants = {
		kind = {
			plain = {},
			raised = {
				bg = "$surface.raised",
				border_color = "$zeron.edge",
				inset_shadow = "$zeron.highlight",
				shadow = "$zeron.lift",
			},
			sunken = {
				bg = "$surface.sunken",
				border_color = "$zeron.well.edge",
				inset_shadow = "$zeron.well.inset",
			},
			overlay = {
				bg = "$surface.overlay",
				border_color = "$border",
				inset_shadow = "$zeron.highlight",
				shadow = "$shadow.lg",
			},
		},
		interactive = {
			[true] = { cursor = "pointer", hover = control.wash(), active = { bg = "$pressed" } },
			[false] = {},
		},
		selected = { [true] = {}, [false] = {} },
		current = { [true] = {}, [false] = {} },
		depth = { raised = {}, flat = {} },
		-- The keys' ring over its edge (control.ring_inset), for a row its
		-- card clips (ds/list_row).
		ring = { [true] = { focus = control.ring_inset }, [false] = {} },
	},
	compound = {
		{
			selected = true,
			depth = "raised",
			bg = "$zeron.selected.bg",
			border_color = "$zeron.selected.ring",
			inset_shadow = "$zeron.selected.highlight",
			shadow = "$zeron.selected.lift",
			hover = { bg = "$zeron.selected.bg" },
			active = { bg = "$zeron.selected.bg" },
		},
		{
			selected = true,
			depth = "flat",
			bg = "$zeron.selected.flat.bg",
			hover = control.WASH_SELECTED,
			active = control.WASH_SELECTED,
		},
		{ current = true, selected = false, depth = "flat", bg = "$hover" },
	},
	defaults = { kind = "plain", interactive = false, selected = false, current = false, depth = "raised", ring = false },
}

export type Kind = "plain" | "raised" | "sunken" | "overlay"
export type Depth = "raised" | "flat"
export type Props = Merge<ContainerProps, {
	kind: Kind?,
	depth: Depth?,
	interactive: boolean?,
	selected: (boolean | State<boolean> | () -> boolean)?,
	current: (boolean | State<boolean> | () -> boolean)?,
	ring: (boolean | () -> boolean)?,
	[number]: Child,
}>

return function(props: Props): Node
	local p = table.clone(props) :: any
	p.variants = recipe {
		kind = props.kind,
		depth = props.depth,
		interactive = props.interactive or props.on_click ~= nil,
		selected = props.selected :: any,
		current = props.current :: any,
		ring = props.ring :: any,
	}
	p.kind, p.depth, p.interactive, p.selected, p.current, p.ring = nil, nil, nil, nil, nil, nil
	-- An overlay is glass as a menu's is: the menus' blur where popups see
	-- through, solid with the Opaque setting.
	if props.kind == "overlay" then
		local material = require("@self/material")
		if p.backdrop_blur == nil then
			p.backdrop_blur = function(): any
				return if material.menus_see_through() then "$zeron.menu.blur" else 0
			end
		end
		if p.bg == nil then
			p.bg = function(): any
				return if not material.menus_see_through() then "$zeron.menu.solid" else "$surface.overlay"
			end
		end
	end
	-- A raised surface that's clicked (a card, an option) is reached from
	-- the keys and pressed by Enter or Space, as a button is, and says it's
	-- chosen when it can be. (Flat ones are rows: their list keys them.)
	local on_click = props.on_click
	if on_click ~= nil and props.depth ~= "flat" then
		if p.focusable == nil then
			p.focusable = true
		end
		if p.role == nil then
			p.role = if props.selected ~= nil then "option" else "button"
		end
		if props.selected ~= nil then
			p.selected = props.selected
		end
		if p.on_key == nil then
			p.on_key = function(e: any): boolean?
				if (e.key == "Enter" or e.key == " " or e.key == "Space") and not (e.cmd or e.ctrl or e.alt) then
					(on_click :: any)()
					return true
				end
				return nil
			end
		end
	end
	if props.tooltip ~= nil then
		p.tooltip = Tooltip.of(props.tooltip)
	end
	return ui.column(p)
end
