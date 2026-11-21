local M = {}

-- A display formula's clear space (markdown/math.rs's DISPLAY_PAD_Y).
local DISPLAY_PAD = 6

M.render = ui.persist("math_render", true)
M.face = ui.persist("math_face", "fira")
M.size = ui.persist("math_size", 100)

local locale = require("@self/locale")
local function face(value: string, label: string, style_key: string): { value: string, label: string, style: string }
	return setmetatable({ value = value, label = label }, {
		__index = function(_, field: string): string?
			return if field == "style" then locale.s(style_key) else nil
		end,
	}) :: any
end
M.FACES = {
	face("fira", "Fira Math", "ds.math.style.fira"),
	face("stix", "STIX Two", "ds.math.style.stix"),
	face("computer-modern", "Computer Modern", "ds.math.style.computer_modern"),
	face("libertinus", "Libertinus", "ds.math.style.libertinus"),
	face("pagella", "TeX Gyre Pagella", "ds.math.style.pagella"),
	face("euler", "Euler", "ds.math.style.euler"),
}
M.SIZES = { 90, 100, 110, 120, 135, 150 }

export type Layout = { w: number, ascent: number, descent: number, left: number, path: { number } }

function M.lay_out(tex: string, display: boolean?): any
	local ok, laid = pcall(ui.call_sync, "math.layout", { tex = tex, display = display == true, face = M.face:get() })
	return if ok then laid else nil
end

local function path_of(laid: Layout, scale: number): any
	local p = ui.path()
	local n = laid.path
	local i = 1
	while i <= #n do
		local op = n[i]
		if op == 0 then
			p = p:move(n[i + 1] * scale, n[i + 2] * scale)
			i += 3
		elseif op == 1 then
			p = p:line(n[i + 1] * scale, n[i + 2] * scale)
			i += 3
		elseif op == 2 then
			p = p:quad(n[i + 1] * scale, n[i + 2] * scale, n[i + 3] * scale, n[i + 4] * scale)
			i += 5
		elseif op == 3 then
			p = p:cubic(n[i + 1] * scale, n[i + 2] * scale, n[i + 3] * scale, n[i + 4] * scale, n[i + 5] * scale, n[i + 6] * scale)
			i += 7
		else
			p = p:close()
			i += 1
		end
	end
	return p
end

export type Props = {
	tex: string,
	display: boolean?,
	size: number?,
	ink: string?,
	laid: Layout?,
	[any]: any,
}

function M.Math(props: Props): Node?
	local first = props.laid or M.lay_out(props.tex, props.display)
	if first == nil or first.error ~= nil then
		return nil
	end
	local tex, display = props.tex, props.display
	local laid = ui.computed(function(): any
		local now = M.lay_out(tex, display)
		return if now and now.error == nil then now else first
	end)
	local text = props.size or (ui.theme.get("zeron.prose.size") :: number)
	local function scale(): number
		return text * M.size:get() / 100
	end
	local shape: any, shaped_for: any, shaped_at = nil, nil, 0
	local function current_shape(): any
		local l, at = laid:get(), scale()
		if l ~= shaped_for or at ~= shaped_at then
			shape, shaped_for, shaped_at = path_of(l, at), l, at
		end
		return shape
	end
	local ink = props.ink or "$text.primary"
	local node: { [any]: any } = {
		w = function(): number
			return math.ceil(laid:get().w * scale())
		end,
		h = function(): number
			local l = laid:get()
			return math.ceil((l.ascent + l.descent) * scale())
		end,
		shrink = 0,
		role = "img",
		label = tex,
		draw = function(c: any)
			c:fill(current_shape(), ink)
		end,
	}
	for k, v in props do
		if k ~= "tex" and k ~= "display" and k ~= "size" and k ~= "ink" and k ~= "laid" then
			node[k] = v
		end
	end
	return ui.canvas(node)
end

M.prepare = require("@self/math_source").prepare

function M.Display(tex: string, fallback: () -> Node): Node
	return ui.presence(function(): string
		return if M.render:get() then "math" else "code"
	end, function(kind: string): Node
		local box = ui.ref()
		local formula = if kind == "math" then M.Math { tex = tex, display = true, ref = box } else nil
		if not formula then
			return fallback()
		end
		local function w(): number
			return box.width or 0
		end
		local function h(): number
			return box.height or 0
		end
		local source = `$${tex}$$`
		local function size(): number
			return math.max(1, w() / (0.6 * math.max(1, #source)) * 1.3)
		end
		return ui.div {
			class = "md-math",
			relative = true,
			w_full = true,
			min_w = 0,
			overflow = "hidden",
			-- Room above and below, as the shipping app keeps (6 at the text's
			-- size), with the blocks' gap around it.
			py = ui.raw(DISPLAY_PAD, "a display formula's clear space"),
			-- Its source, unseen, under the formula and as large: selecting
			-- across it washes the formula's box behind its ink, as a picture
			-- selects, and copying gives `$$tex$$`. (First, so it paints
			-- under the formula.)
			ui.text {
				source,
				literal = true,
				aria_hidden = true,
				font = "$font.mono",
				text_size = size,
				absolute = true,
				left = 0,
				top = DISPLAY_PAD,
				w = w,
				h = h,
				line_height = h,
				wrap = false,
				overflow = "hidden",
				-- (Unseen: only selection and copy read it.)
				color = "transparent",
			},
			formula,
		}
	end, { w_full = true })
end

return M
