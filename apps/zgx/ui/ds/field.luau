local Icon = require("@self/icon")
local Hint = require("@self/hint")
local control = require("@self/control")
local material = require("@self/material")
local EditorMenu = require("@self/editor_menu")
local Text = require("@self/text")

local M = {}

export type Count = {
	of: () -> number,
	soft: number?,
	max: number?,
	say: ((n: number) -> (string?, boolean?))?,
}

export type FrameProps = Merge<ContainerProps, {
	size: control.Size?,
	focused: State<boolean>,
	hovered: State<boolean>,
	grows: boolean?,
	joined: (() -> boolean)?,
}>

export type WrapProps = {
	label: any,
	hint: any,
	error: Props_error,
	count: Count?,
	size: control.Size?,
	box: Node,
	disabled: Props_disabled,
	w: Props_w,
	w_full: boolean?,
	grow: number?,
	min_w: Props_min_w,
	max_w: Props_max_w,
	shrink: number?,
}

local function notes(props: WrapProps): Node?
	local hint, err, count = props.hint, props.error, props.count
	if not hint and not err and not count then
		return nil
	end
	local function problem(): string?
		return control.read(err)
	end
	local count_node = nil
	if count then
		local function tone(): string
			local n = count.of()
			if count.say then
				local _, warns = count.say(n)
				if warns then
					return "$zeron.tone.warning.ink"
				end
			end
			if count.max and n > count.max then
				return "$zeron.tone.danger.ink"
			elseif count.soft and n > count.soft then
				return "$zeron.tone.warning.ink"
			end
			return "$text.tertiary"
		end
		count_node = Text {
			function()
				local n = count.of()
				local said = if count.say then count.say(n) else nil
				if said then
					return said
				end
				local limit = count.soft or count.max
				return if limit then `{n}/{limit}` else tostring(n)
			end,
			style = "footnote",
			shrink = 0,
			tabular = true,
			color = tone,
		}
	end
	return ui.row {
		gap = "$space.2",
		items = "start",
		ui.column {
			grow = 1,
			min_w = 0,
			if err
				then ui.show(problem, ui.row {
					gap = "$space.1",
					items = "center",
					color = "$zeron.tone.danger.ink",
					live = "polite",
					-- Half a point up: an icon beside text sits on its
					-- x-height, not its box.
					ui.div { y = -0.5, Icon { name = "danger-triangle", size = "xs" } },
					Text {
						function()
							return problem() or ""
						end,
						style = "caption",
						tone = "inherit",
						wrap = true,
					},
				}, if hint then M.hint(hint) else nil)
				elseif hint then M.hint(hint)
				else nil,
		},
		count_node,
	}
end

function M.hint(text: any): Node
	return Hint { text }
end

function M.label(text: any, size: control.Size?): Node
	return Text {
		text,
		literal = true,
		style = if size == "lg" then "body_strong" else "caption_strong",
		tone = "secondary",
	}
end

function M.wrap(props: WrapProps): Node
	local label = props.label
	local n = notes(props)
	return ui.column {
		gap = "$zeron.space.tight",
		w = props.w,
		w_full = props.w_full,
		grow = props.grow,
		min_w = props.min_w,
		max_w = props.max_w,
		shrink = props.shrink,
		disabled = props.disabled,
		opacity = if props.disabled
			then function(): any
				return if control.value(props.disabled) then "$zeron.disabled" else nil
			end
			else nil,
		if label then M.label(label, props.size) else nil,
		props.box,
		n,
	}
end

function M.frame(props: FrameProps): Node
	local size: control.Size = props.size or "md"
	local focused = props.focused
	local hovered = props.hovered
	local err = props.error
	local function invalid(): boolean
		local e = control.read(err)
		return if e and e ~= "" then true else false
	end
	local joined: () -> boolean = props.joined or function(): boolean
		return false
	end
	local p: { [any]: any } = {
		h = control.H[size],
		px = control.PAD[size],
		gap = "$space.2",
		items = "center",
		rounded = control.RADIUS[size],
		border = 1,
		bg = function()
			if joined() then
				return "$zeron.menu.solid"
			end
			return if material.see_through() then (if hovered:get() and not focused:get() then "$zeron.field.glass_hover" else "$zeron.field.glass") elseif hovered:get() and not focused:get() then "$zeron.field.hover" else "$zeron.field.bg"
		end,
		border_color = function()
			if invalid() then
				return "$zeron.field.edge_error"
			elseif focused:get() or joined() then
				return "$zeron.field.edge_focus"
			elseif hovered:get() then
				return "$zeron.field.edge_hover"
			end
			return "$zeron.field.edge"
		end,
		cursor = "text",
		role = "group",
		focusable = false,
		on_hover = function(inside: boolean)
			hovered:set(inside)
		end,
	}
	local function has_focus(): boolean
		return focused:get() and not joined()
	end
	for k, v in control.ring_when(has_focus, invalid) do
		p[k] = v
	end
	for k, v in props :: { [string | number]: unknown } do
		if k ~= "size" and k ~= "focused" and k ~= "hovered" and k ~= "error" and k ~= "grows" and k ~= "joined" then
			p[k] = v
		end
	end
	if props.joined then
		local r = p.rounded
		local corner: number = if type(r) == "number"
			then r
			elseif r == "$radius.full" then (control.H[size] :: number) / 2
			else ((ui.theme.get(string.sub(tostring(r), 2)) :: number?) or 0)
		p.rounded = nil
		p.corners = function(): { [string]: number }
			local low = if joined() then 0 else corner
			return { tl = corner, tr = corner, br = low, bl = low }
		end
		p.border_sides = function(): { number }
			return if joined() then { 1, 1, 0, 1 } else { 1, 1, 1, 1 }
		end
	end
	if props.grows then
		p.min_h = p.h
		p.h = nil
	end
	return ui.row(p)
end

function M.input(props: InputProps, size: control.Size, focused: State<boolean>): InputProps
	local p = table.clone(props)
	p.dim = control.dim(props.disabled)
	p.bg = "transparent"
	p.border = 0
	p.rounded = 0
	p.px = 0
	p.py = 0
	p.grow = 1
	p.min_w = 0
	p.h_full = true
	p.focus = { border = 0, outline = 0 }
	p.text_size = control.TEXT[size]
	p.color = "$text.primary"
	p.placeholder_color = "$zeron.field.placeholder"
	p.caret_color = "$accent"
	local on_focus, on_blur = props.on_focus, props.on_blur
	p.on_focus = function(...)
		focused:set(true)
		if type(on_focus) == "function" then
			on_focus(...)
		end
	end
	p.on_blur = function(...)
		focused:set(false)
		if type(on_blur) == "function" then
			on_blur(...)
		end
	end
	return EditorMenu.on(p)
end

-- An input with no frame of its own, standing in a row that is the frame (a
-- rename in place at its row's height, the search at a panel's top edge):
-- the props for `ui.input`, no fill, border or ring.
function M.bare(props: { [any]: any }): { [any]: any }
	local p = table.clone(props)
	p.px = if p.px == nil then 0 else p.px
	p.border = if p.border == nil then 0 else p.border
	p.bg = if p.bg == nil then "transparent" else p.bg
	p.focus = if p.focus == nil then { border = 0, outline = 0 } else p.focus
	return EditorMenu.on(p)
end

return M
