--!strict
-- Lane 11: the paint picker's mesh gradient editor and its link to the
-- board's handles (paint_handles.luau). Picker.Picker calls `state` once
-- (the mode, the last mesh, the board session) and `editor` for its
-- Gradient tab: Linear / Radial / Angular as before, or Mesh:
--
--   a preview; the type; the grid (1 to 5 cells each way, picked on a
--   5 by 5 board of cells); handles Mirrored or Independent; the outline
--   on the board On or Off; the points' colours laid out as the grid
--   (a click selects that point on the board too, Shift adds); for the
--   selected points their colour, Reset position and Reset curve; and
--   Shuffle colours (of the selected points, when there are).
local ui = require("./pointer").ui
local Kit = require("./kit")
local Look = require("./look")
local Mesh = require("./mesh_paint")
local Handles = require("./paint_handles")
local Clip = require("./paint_clipboard")

local M = {}

export type State = { mode: any, last: any }

-- In Picker.Picker's body: its mesh mode and the board session.
function M.state(p: any, props: any): State
	local is = type(p) == "table" and p.type == "mesh_gradient"
	local st: State = {
		mode = ui.use_state(if is then "mesh" else "grad"),
		last = ui.use_state(if is then p else nil),
	}
	local token = Handles.open(props.target, p, props.resolve, props.commit)
	ui.on_cleanup(function()
		-- (an edit builds the picker again: a new session opens first, or
		-- the next moment; only a picker that's gone closes it)
		local ok = pcall(function()
			ui.after(0, function()
				Handles.close(token)
			end)
		end)
		if not ok then
			Handles.close(token)
		end
	end)
	return st
end

-- The paint the Gradient tab stands for (switching tabs commits it).
function M.current(st: State, grad: any): any
	if st.mode:peek() == "mesh" then
		return st.last:peek() or Mesh.to_paint(Mesh.default(3, 3))
	end
	return grad:peek()
end

local function mesh_of(st: State): any
	local m = Mesh.normalize(st.last:peek())
	return m or Mesh.default(3, 3)
end

-- A plain gradient from a mesh's colours (switching Mesh back to a type).
local function gradient_from(m: any, kind: string, resolve: (any) -> any): any
	local stops = Mesh.stand_in(Mesh.rgba(m, resolve))
	local colors = {}
	for i, c in stops do
		table.insert(colors, { color = c, position = (i - 1) / math.max(#stops - 1, 1) })
	end
	return { type = "gradient", gradientType = kind, rotation = 0, colors = colors }
end

function M.to_mesh(st: State, props: any)
	local np = st.last:peek() or Mesh.to_paint(Mesh.default(3, 3))
	st.last:set(np)
	st.mode:set("mesh")
	props.commit(np, false)
end

-- The preview: the mesh's triangles, drawn natively at the panel's size
-- (tab/mesh_draw.luau), a lighter grid than a final picture.
local function preview(L: any, props: any, m: any): Node
	local colors = Mesh.rgba(m, props.resolve)
	local p = { mesh = m, colors = colors }
	local H = 64
	return ui.div {
		w_full = true,
		h = H,
		rounded = 6,
		overflow = "hidden",
		ui.canvas {
			id = "picker-mesh-preview",
			w_full = true,
			h_full = true,
			draw = function(c: any, w: number?, h: number?)
				local cw, ch = w or 238, h or H
				local MD = require("./mesh_draw")
				local id = { a = 1, b = 0, c = 0, d = 1, e = 0, f = 0 }
				c:clip(ui.path():rect(0, 0, cw, ch, 6))
				MD.draw_mesh(c, p, cw, ch, id, MD.steps_for(m, MD.BOARD_TRIS), MD.GROW, nil)
				c:restore()
			end,
		},
		ui.div { absolute = true, left = 0, top = 0, right = 0, bottom = 0, rounded = 6, border = 1, border_color = L.border },
	}
end

-- The grid picker: 5 by 5 cells, the chosen size (or the one under the
-- pointer) filled.
local function grid_picker(L: any, cells: () -> (number, number), pick: (cx: number, cy: number) -> ()): Node
	local hover = ui.use_state(nil :: { number }?)
	local rows: any = { id = "picker-mesh-grid", gap = 2, shrink = 0 }
	for y = 1, Mesh.MAX_CELLS do
		local row: any = { gap = 2 }
		for x = 1, Mesh.MAX_CELLS do
			table.insert(
				row,
				ui.button {
					id = `picker-mesh-grid-{x}-{y}`,
					label = `{x} by {y} cells`,
					w = 12,
					h = 12,
					p = 0,
					rounded = 3,
					border = 0,
					focus = { outline = 1, outline_color = L.accent },
					bg = function(): string
						local hv = hover:get()
						local cx, cy
						if hv then
							cx, cy = hv[1], hv[2]
						else
							cx, cy = cells()
						end
						if x <= cx and y <= cy then
							return if hv then L.accent_soft else L.accent
						end
						return L.field_active
					end,
					on_hover = function(on: boolean)
						if on then
							hover:set({ x, y })
						elseif hover:peek() and hover:peek()[1] == x and hover:peek()[2] == y then
							hover:set(nil)
						end
					end,
					on_click = function()
						hover:set(nil)
						pick(x, y)
					end,
				}
			)
		end
		table.insert(rows, ui.row(row))
	end
	return ui.column(rows)
end

-- The paint's blend mode (the format's per-fill blendMode): a dropdown like the
-- colour format's, Normal first.
local BLENDS = {
	{ "normal", "Normal" }, { "darken", "Darken" }, { "multiply", "Multiply" }, { "colorBurn", "Color burn" },
	{ "lighten", "Lighten" }, { "screen", "Screen" }, { "colorDodge", "Color dodge" }, { "linearDodge", "Linear dodge" },
	{ "overlay", "Overlay" }, { "softLight", "Soft light" }, { "hardLight", "Hard light" },
	{ "difference", "Difference" }, { "exclusion", "Exclusion" }, { "hue", "Hue" }, { "saturation", "Saturation" },
	{ "color", "Color" }, { "luminosity", "Luminosity" },
}
local function blend_menu(L: any, current: string, pick: (mode: string) -> ()): Node
	local open = ui.use_state(false)
	local label = "Normal"
	for _, b in BLENDS do
		if b[1] == current then
			label = b[2]
		end
	end
	local menu: any = {
		open = open,
		label = "Blend mode",
		anchor = ui.button {
			id = "picker-mesh-blend",
			label = "Blend mode",
			w_full = true,
			h = 28,
			px = 8,
			gap = 6,
			rounded = 8,
			border = 0,
			bg = function(): string
				return if open:get() then L.field_active else L.field
			end,
			hover = { bg = L.field_active },
			focus = { outline = 1, outline_color = L.accent },
			items = "center",
			on_click = ui.toggle(open),
			ui.text { label, text_size = 12, color = L.fg, font = Look.UI, grow = 1 },
			Kit.icon("chevDown", 13, L.faint),
		},
	}
	for _, b in BLENDS do
		table.insert(menu, ui.menu_item {
			label = b[2],
			on_click = function()
				pick(b[1])
			end,
			h = 28,
			px = 8,
			rounded = 6,
			hover = { bg = L.pop_hl },
			ui.row {
				w_full = true,
				h = 28,
				gap = 8,
				items = "center",
				ui.div { w = 14, h = 14, shrink = 0, opacity = if b[1] == current then 1 else 0, Kit.icon("check", 14, L.fg) },
				ui.text { b[2], text_size = 12, color = L.fg, font = Look.UI, grow = 1 },
			},
		})
	end
	for k, v in Kit.pop_style(L) do
		menu[k] = v
	end
	menu.w = 160
	return ui.menu(menu)
end

local function body(ctx: any): Node
	local L, props, st, seg, square_btn, sub_title = ctx.L, ctx.props, ctx.st, ctx.seg, ctx.square_btn, ctx.sub_title
	local m = mesh_of(st)
	local base = st.last:peek()
	local function commit(nm: any)
		local np = Mesh.to_paint(nm, base)
		st.last:set(np)
		props.commit(np, false)
	end
	local function selected(): { [number]: boolean }
		Handles.revision()
		local out = {}
		for i in Handles.points() do
			if i <= #m.points then
				out[i] = true
			end
		end
		return out
	end
	local function any_selected(): boolean
		return next(selected()) ~= nil
	end
	local colors = Mesh.rgba(m, props.resolve)
	local cell = if m.rows > 4 or m.cols > 4 then 18 else 22

	-- the colours, laid out as the grid
	local swatch_rows: any = { id = "picker-mesh-colors", gap = 4 }
	for row = 0, m.rows - 1 do
		local r: any = { gap = 4 }
		for col = 0, m.cols - 1 do
			local i = row * m.cols + col + 1
			local hex = Mesh.hex(colors[i])
			table.insert(
				r,
				ui.button {
					id = `picker-mesh-color-{i}`,
					label = `Point {i}`,
					w = cell,
					h = cell,
					p = 0,
					rounded = 5,
					border = function(): number
						return if selected()[i] then 2 else 1
					end,
					border_color = function(): string
						return if selected()[i] then L.accent else L.border
					end,
					focus = { outline = 1, outline_color = L.accent },
					bg = hex,
					on_click = function(e: any)
						local cur = selected()
						local set: { [number]: boolean } = if e and e.shift then table.clone(cur) else {}
						if e and e.shift and cur[i] then
							set[i] = nil
						elseif not (e and e.shift) and cur[i] and next(cur, i) == nil and next(cur) == i then
							set = {}
						else
							set[i] = true
						end
						Handles.set_points(set)
					end,
				}
			)
		end
		table.insert(swatch_rows, ui.row(r))
	end

	local function selected_hex(): string?
		local seen: string? = nil
		for i in selected() do
			local h = Mesh.hex(colors[i])
			if seen and seen ~= h then
				return nil
			end
			seen = h
		end
		return seen
	end

	return ui.column {
		id = "picker-mesh",
		w_full = true,
		gap = 10,
		preview(L, props, m),
		seg(L, {
			id = "picker-mesh-type",
			value = function(): any
				return "mesh"
			end,
			options = { { value = "linear", label = "Linear" }, { value = "radial", label = "Radial" }, { value = "angular", label = "Angular" }, { value = "mesh", label = "Mesh" } },
			commit = function(v: any)
				if v == "mesh" then
					return
				end
				local g = gradient_from(m, v, props.resolve)
				ctx.grad:set(g)
				st.mode:set("grad")
				props.commit(g, false)
			end,
		}),
		ui.row {
			w_full = true,
			gap = 12,
			items = "start",
			ui.column {
				gap = 6,
				shrink = 0,
				sub_title("Grid"),
				grid_picker(L, function(): (number, number)
					return m.cols - 1, m.rows - 1
				end, function(cx: number, cy: number)
					local nm = Mesh.resize(m, cx, cy)
					if nm ~= m then
						Handles.set_points({})
						commit(nm)
					end
				end),
			},
			ui.column {
				grow = 1,
				min_w = 0,
				gap = 6,
				sub_title("Handles"),
				seg(L, {
					id = "picker-mesh-mirroring",
					value = function(): any
						Handles.revision()
						return Handles.mirrored
					end,
					options = { { value = true, label = "Mirrored" }, { value = false, label = "Free" } },
					commit = function(v: any)
						Handles.set_mirrored(v == true)
					end,
				}),
				sub_title("Outline"),
				seg(L, {
					id = "picker-mesh-outline",
					value = function(): any
						Handles.revision()
						return Handles.outline
					end,
					options = { { value = true, label = "On" }, { value = false, label = "Off" } },
					commit = function(v: any)
						Handles.set_outline(v == true)
					end,
				}),
			},
		},
		ui.column {
			w_full = true,
			gap = 6,
			sub_title("Colors"),
			ui.column(swatch_rows),
		},
		ui.column {
			w_full = true,
			gap = 6,
			sub_title("Blend"),
			blend_menu(L, (base and base.blendMode) or "normal", function(mode: string)
				local np = Mesh.to_paint(m, base)
				np.blendMode = if mode == "normal" then nil else mode
				st.last:set(np)
				props.commit(np, false)
			end),
		},
		ui.presence(function(): string
			return if any_selected() then "points" else "none"
		end, function(which: string): Node
			if which == "none" then
				return Kit.button(L, {
					id = "picker-mesh-shuffle",
					label = "Shuffle colors",
					icon = "swap",
					w = "100%",
					on_click = function()
						commit(Mesh.shuffle(m, nil))
					end,
				})
			end
			return ui.row {
				w_full = true,
				gap = 4,
				items = "center",
				ui.div {
					grow = 1,
					min_w = 0,
					Kit.field(L, {
						id = "picker-mesh-point-color",
						tip = "Point color",
						leading = ui.div {
							pl = 8,
							pr = 6,
							shrink = 0,
							ui.div {
								w = 16,
								h = 16,
								rounded = 4,
								border = 1,
								border_color = L.border,
								bg = function(): string
									return selected_hex() or "#00000000"
								end,
							},
						},
						placeholder = "Mixed",
						value = function(): string?
							local h = selected_hex()
							return if h then string.sub(h, 2, if string.sub(h, 8, 9) == "FF" then 7 else 9) else ""
						end,
						commit = function(t: string)
							local c = Mesh.parse("#" .. string.gsub(t, "#", ""))
							if c then
								commit(Mesh.set_colors(m, selected(), Mesh.hex(c)))
							end
						end,
					}),
				},
				square_btn(L, {
					id = "picker-mesh-reset-position",
					icon = "target",
					label = "Reset position",
					on_click = function()
						commit(Mesh.reset_position(m, selected()))
					end,
				}),
				square_btn(L, {
					id = "picker-mesh-reset-curve",
					icon = "path",
					label = "Reset curve",
					on_click = function()
						commit(Mesh.reset_curve(m, selected()))
					end,
				}),
				square_btn(L, {
					id = "picker-mesh-shuffle-selected",
					icon = "swap",
					label = "Shuffle selected colors",
					on_click = function()
						commit(Mesh.shuffle(m, selected()))
					end,
				}),
			}
		end, { w_full = true }),
	}
end

-- The Gradient tab: the mesh editor in Mesh mode, else the picker's own.
-- ctx = { L, props, st, grad, linear, seg, square_btn, sub_title }
function M.editor(ctx: any): Node
	return ui.presence(function(): string
		return ctx.st.mode:get()
	end, function(mode: string): Node
		if mode == "mesh" then
			return ui.component(function(): Node
				return body(ctx)
			end)({})
		end
		return ctx.linear()
	end, { w_full = true })
end

-- The picker's copy and paste of this one paint (a fill's or a stroke's):
-- beside its kinds, while it edits a layer's paint.
function M.clip_buttons(L: any, props: any, square_btn: any): Node
	if type(props.target) ~= "table" then
		return ui.div {}
	end
	local function tokens(): { [string]: any }
		local map = {}
		for _, t in props.tokens or {} do
			map[t.name] = { type = "color", value = t.value }
		end
		return map
	end
	return ui.row {
		gap = 6,
		shrink = 0,
		square_btn(L, {
			id = "picker-copy-paint",
			icon = "copy",
			label = "Copy paint",
			on_click = function()
				Clip.set(Clip.capture_paint(props.paint, tokens()))
			end,
		}),
		ui.show(function(): boolean
			return Clip.has(Clip.watch(), "paint")
		end, square_btn(L, {
			id = "picker-paste-paint",
			icon = "download",
			label = "Paste paint",
			on_click = function()
				local np = Clip.one_paint(Clip.held(), tokens())
				if np ~= nil then
					props.commit(np, false)
				end
			end,
		})),
	}
end

M.gradient_from = gradient_from
M.body = body

return M
