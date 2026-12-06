-- A toolbar: a row of controls over what they act on (a diff's view mode,
-- wrap and whitespace; an editor's find). One Tab stop, the arrows moving
-- between its controls, as a native toolbar's do (zgx gives `role =
-- "toolbar"` that). Groups sit apart with a hairline between;
-- `Toolbar.Spacer` pushes what follows to the far end. Its controls are the
-- design system's own: IconButton, ToggleButton, Segmented, Tabs (pill),
-- Button.
--
--   Toolbar { label = "Diff",
--     Toolbar.Group { Segmented { … } },
--     Toolbar.Group { ToggleButton { icon = "wrap-text", … }, ToggleButton { … } },
--     Toolbar.Spacer {},
--     Button { "Open file", size = "sm", tone = "ghost" } }
--
-- Looks: `bar`, a pane's band (the files' head's height, a hairline under
-- it); `strip`, a band as tall as what it holds (a find bar's); `island`,
-- floating on the island's glass; `plain`, nothing of its own.
--
-- A field keeps its arrows, so in a roving toolbar the controls past it
-- could never be reached: a band holding one is `roving = false` (a named
-- group, each control its own stop) with its runs of controls in labelled
-- `Toolbar.Group`s, each a toolbar of its own.

local glass = require("@self/glass")
local control = require("@self/control")

local M = {}

export type Look = "plain" | "bar" | "strip" | "island"
export type Props = {
	label: Label?,
	look: Look?,
	-- One Tab stop with the arrows between its controls (the default), or
	-- only their layout.
	roving: boolean?,
	-- The icon buttons it holds: the band's ends keep them as far from its
	-- sides as from its top and foot.
	control: ("md" | "lg")?,
	h: any?,
	min_h: any?,
	items: any?,
	gap: any?,
	inset_start: any?,
	inset_end: any?,
	-- The hairline under a `bar` or a `strip`.
	rule: boolean?,
	-- Its rows stacked (a find bar's, with what opens under it).
	stack: boolean?,
	glass: ("island" | "menu")?,
	-- Merged last: where it stands and how it shows.
	box: { [any]: any }?,
	[number]: Child,
}

-- In points: a number, or a token.
local function points(v: any, otherwise: number): number
	if type(v) == "number" then
		return v
	elseif type(v) == "string" and string.sub(v, 1, 1) == "$" then
		return (ui.theme.get(string.sub(v, 2)) :: number?) or otherwise
	end
	return otherwise
end

local function end_inset(h: any, size: "md" | "lg"): any
	local held = points(`$zeron.icon_button.{size}`, if size == "lg" then 28 else 24)
	return ui.raw((points(h, 40) - held) / 2, "a control as far from the end as from the band's top and foot")
end

function M.Toolbar(props: Props): Node
	local look = props.look or "plain"
	local roving = props.roving ~= false
	-- (Past a hole: a caller's `if … then … else nil` among its children.)
	local items: { any } = {}
	local last_group = false
	for i = 1, table.maxn(props :: any) do
		local c = (props :: any)[i]
		if c ~= nil then
			local is_group = type(c) == "table" and (c :: any).__toolbar_group == true
			if is_group and last_group then
				table.insert(items, M.Divider())
			end
			table.insert(items, if is_group then (c :: any).node else c)
			last_group = is_group
		end
	end
	local p: { [any]: any } = {
		role = if roving then "toolbar" elseif props.label then "group" else nil,
		label = props.label,
		gap = props.gap or (if look == "island" then "$zeron.island.gap" else "$space.1"),
		items = props.items or (if props.stack then nil else "center"),
		h = props.h,
		min_h = props.min_h,
		pl = props.inset_start,
		pr = props.inset_end,
	}
	if look == "bar" then
		local h = props.min_h or props.h or "$zeron.files.head"
		p.w_full = true
		p.shrink = 0
		p.h = if props.min_h then nil else h
		p.pl = props.inset_start or end_inset(h, props.control or "md")
		p.pr = props.inset_end or end_inset(h, props.control or "md")
	elseif look == "strip" then
		p.w_full = true
		p.shrink = 0
		p.p = "$space.1"
	end
	if (look == "bar" or look == "strip") and props.rule ~= false then
		p.border_sides = { 0, 0, 1, 0 }
		p.border_color = "$border.subtle"
	end
	local kind: ("island" | "menu")? = props.glass or (if look == "island" then "island" else nil)
	if kind then
		glass.style(p, kind)
	end
	if look == "island" then
		p.shrink = 0
		control.contain(p, { radius = "$zeron.island.radius", inset = "$zeron.island.pad", border = control.HAIRLINE })
	end
	for k, v in props.box or {} do
		p[k] = v
	end
	for _, c in items do
		table.insert(p, c)
	end
	return if props.stack then ui.column(p) else ui.row(p)
end

export type GroupProps = {
	-- Named, it's a toolbar of its own: one Tab stop, in a band that isn't.
	label: Label?,
	gap: any?,
	box: { [any]: any }?,
	[number]: Child,
}

-- A group of controls, kept together, a hairline from its neighbours.
function M.Group(props: GroupProps): any
	local p: { [any]: any } = {
		role = if props.label then "toolbar" else nil,
		label = props.label,
		gap = props.gap or "$zeron.space.hair",
		items = "center",
		shrink = 0,
	}
	for k, v in props.box or {} do
		p[k] = v
	end
	for i = 1, table.maxn(props :: any) do
		local c = (props :: any)[i]
		if c ~= nil then
			table.insert(p, c)
		end
	end
	return { __toolbar_group = true, node = ui.row(p) }
end

-- The hairline between groups.
function M.Divider(): Node
	return ui.div {
		w = control.HAIRLINE,
		h = 16,
		shrink = 0,
		mx = "$space.1",
		bg = "$border",
		aria_hidden = true,
	}
end

function M.Spacer(_props: { [any]: any }?): Node
	return ui.div { grow = 1 }
end

return M
