-- The gallery's Faces page:
-- one face picked at the top, then what it does in every state, every face
-- and every colour, its sizes, and the rows it sits in, light and dark side
-- by side. Edit ds/orch_face, ds/orch_face_fluid or ds/orch_hue and it
-- reloads here.

local ds = require("@ds")
local face = require("@ds/orch_face")
local hue = require("@ds/orch_hue")
local Choice = require("@ds/orch_face_choice")

local picked_face = ui.state("faces_demo_face", "kawaii")
local picked_hue = ui.state("faces_demo_hue", 285)
local picked_state = ui.state("faces_demo_state", "idle")
-- (The page's own material, so trying one here never changes the app's.)
local picked_material = ui.state("faces_demo_material", "pixel")

local STATES = { "idle", "thinking", "working", "waits", "stuck", "done", "offline" }
local DOINGS = { "reading", "writing", "searching", "running", "browsing", "delegating" }

local function hue_now(): number
	return picked_hue:get()
end
local function face_now(): string
	return picked_face:get()
end
local function material_now(): string
	return picked_material:get()
end

-- A face with its words under it, in a column as wide as the face needs (88 at least, so a row
-- of small ones keeps an even step).
local function labelled(node: Node, words: string, face_w: number?): Node
	return ui.column {
		items = "center",
		gap = "$space.2",
		w = math.max(88, (face_w or 0) + 16),
		node,
		ds.Text { words, style = "caption", tone = "secondary" },
	}
end

-- Light and dark side by side, each its own theme (the face's ink follows it).
-- `items` lines a row's faces up: "end" sets faces of different sizes on one line, their
-- words under them level.
local function both(make: () -> { Node }, items: string?): Node
	local function side(theme: string, name: string): Node
		return ui.column {
			grow = 1,
			basis = 0,
			min_w = 0,
			gap = "$space.2",
			ds.Text { name, style = "label", tone = "tertiary" },
			ui.row {
				theme = theme,
				w_full = true,
				p = "$space.5",
				gap = "$space.3",
				flex_wrap = true,
				justify = "center",
				items = (items or "start") :: any,
				rounded = "$radius.lg",
				bg = "$zeron.window",
				border = 1,
				border_color = "$border",
				table.unpack(make()),
			},
		}
	end
	return ui.row { w_full = true, gap = "$space.4", items = "start", side("zeron-light", "Light"), side("zeron-dark", "Dark") }
end

local function chips(values: { string }, state: State<string>): Node
	local out: { Node } = {}
	for _, v in values do
		local function on(): boolean
			return state:get() == v
		end
		table.insert(out, ui.button {
			id = `faces-state-{v}`,
			label = v,
			role = "radio",
			checked = on,
			h = 28,
			px = "$space.3",
			rounded = "$radius.full",
			items = "center",
			bg = function(): string
				return if on() then "$zeron.selected.flat.bg" else "#00000000"
			end,
			border = 1,
			border_color = "$border",
			cursor = "pointer",
			hover = { bg = "$hover" },
			on_click = function()
				state:set(v)
			end,
			ui.text { v, text_size = "$font.size.sm", color = function(): string
				return if on() then "$text.primary" else "$text.secondary"
			end },
		})
	end
	return ui.row { gap = "$space.1", flex_wrap = true, role = "radiogroup", table.unpack(out) }
end

-- Each material in the states that show it best.
local MATERIAL_STATES = { "idle", "thinking", "reading", "searching", "waits", "stuck", "done", "offline" }

local function section(title: string, ...: Node): Node
	return ui.column { w_full = true, gap = "$space.3", ds.SectionTitle { title }, ... }
end

-- What the sidebar's sample orchestrators are doing: a few states side by side, as a busy day has.
local SIDEBAR_STATES = { "idle", "reading", "waits", "thinking", "done", "stuck", "delegating" }

-- The sidebar's grid as it lays its tiles (orch_hue.GRID_FACE): four across in its 240, each
-- face in a square slot of the grid's width.
local GRID_W, GRID_GAP = 240, 4
local function grid_slot(n: number): number
	return (GRID_W - GRID_GAP * (n - 1)) / n
end

-- A row as the sidebar lays it: a 30 slot, the lead in an 18 box, the name.
local function sidebar_row(lead: Node, name: string): Node
	return ui.row {
		w = 240,
		h = 30,
		items = "center",
		ui.div { w = 30, h = 30, shrink = 0, items = "center", justify = "center", lead },
		ui.text { name, text_size = "$font.size.sm", color = "$text.primary" },
	}
end

return {
	id = "orch-faces",
	title = "Faces",
	about = "An orchestrator's face: who it is (a face and a colour) and what it's doing (its state). Pick one at the top; everything under follows.",
	demo = function(): Node
		return ui.column {
			w_full = true,
			gap = "$space.8",
			-- Who: the face large, the pickers beside it.
			ui.row {
				w_full = true,
				gap = "$space.6",
				items = "start",
				ui.column {
					items = "center",
					gap = "$space.3",
					hue.Face { hue = hue_now, face = face_now, w = 140, material = material_now, state = function(): string
						return picked_state:get()
					end },
					ds.Text { function(): string
						return `{(face.look_names :: any)[picked_face:get()] or picked_face:get()}, {hue.face_hue(picked_hue:get())}, {picked_state:get()}`
					end, style = "caption", tone = "secondary" },
				},
				ui.column {
					grow = 1,
					min_w = 0,
					max_w = 520,
					gap = "$space.4",
					Choice.ColourChoice { id = "faces-colour", value = hue_now, on_pick = function(a: number)
						picked_hue:set(a)
					end },
					Choice.FaceChoice { id = "faces-face", hue = hue_now, value = face_now, on_pick = function(l: string)
						picked_face:set(l)
					end },
					ds.Segmented { id = "faces-material", value = picked_material, label = "Material", options = {
						{ value = "pixel", label = "Pixel" },
						{ value = "solid", label = "Solid" },
						{ value = "glass", label = "Glass" },
					} :: any },
					chips(STATES, picked_state),
					chips(DOINGS, picked_state),
				},
			},
			section("States", both(function(): { Node }
				local out: { Node } = {}
				for _, s in STATES do
					table.insert(out, labelled(hue.Face { hue = hue_now, face = face_now, w = 56, material = material_now, state = function(): string
						return s
					end }, s))
				end
				return out
			end)),
			section("Working, by what it does", both(function(): { Node }
				local out: { Node } = {}
				for _, s in DOINGS do
					table.insert(out, labelled(hue.Face { hue = hue_now, face = face_now, w = 56, material = material_now, state = function(): string
						return s
					end }, s))
				end
				return out
			end)),
			section("Every face", both(function(): { Node }
				local out: { Node } = {}
				for _, look in face.offered do
					table.insert(out, labelled(hue.Face { hue = hue_now, face = look, w = 56, material = material_now, state = function(): string
						return picked_state:get()
					end }, face.look_names[look]))
				end
				return out
			end)),
			section("Materials", (function(): Node
				local out: { Node } = {}
				-- (Each material's faces all one size, its name over them: none is larger than the rest.)
				for _, m in hue.MATERIALS do
					table.insert(out, ds.Text { face.material_names[m], style = "label", tone = "secondary" })
					table.insert(out, both(function(): { Node }
						local row: { Node } = {}
						for _, st in MATERIAL_STATES do
							table.insert(row, labelled(hue.Face { hue = hue_now, face = face_now, w = 40, material = m, state = function(): string
								return st
							end }, st))
						end
						return row
					end))
				end
				return ui.column { w_full = true, gap = "$space.4", table.unpack(out) }
			end)()),
			section("Every colour", both(function(): { Node }
				local out: { Node } = {}
				for _, h in hue.FACE_HUES do
					table.insert(out, labelled(hue.Face { hue = h[1], face = face_now, w = 56, material = material_now, state = function(): string
						return picked_state:get()
					end }, h[2]))
				end
				return out
			end)),
			section("Every face in every state", both(function(): { Node }
				-- (One row a face, one column a state, in the picked colour and material: where a
				-- face reads a state its own way, it shows here beside the others.)
				local rows: { Node } = {
					ui.row { gap = "$space.1", ui.div { w = 56 }, table.unpack((function(): { Node }
						local heads: { Node } = {}
						for _, st in STATES do
							table.insert(heads, ui.div { w = 40, items = "center", ds.Text { st, style = "caption", tone = "tertiary" } })
						end
						return heads
					end)()) },
				}
				for _, look in face.offered do
					local cells: { Node } = { ui.div { w = 56, justify = "center", ds.Text { face.look_names[look], style = "caption", tone = "secondary" } } }
					for _, st in STATES do
						table.insert(cells, ui.div { w = 40, items = "center", hue.Face { hue = hue_now, face = look, w = 32, material = material_now, state = function(): string
							return st
						end } })
					end
					table.insert(rows, ui.row { gap = "$space.1", items = "center", table.unpack(cells) })
				end
				return { ui.column { gap = "$space.2", table.unpack(rows) } }
			end)),
			section("Sizes", both(function(): { Node }
				local out: { Node } = {}
				for _, s in { { 18, "Sidebar list" }, { 24, "Crew" }, { 28, "Page head" }, { 40, "Face picker" }, { 42, "Sidebar grid" }, { 54, "Grid of three" }, { 72, "Settings" }, { 76, "Grid of two" }, { 120, "Hero" } } do
					table.insert(out, labelled(hue.Face { hue = hue_now, face = face_now, w = s[1] :: number, material = material_now, state = function(): string
						return picked_state:get()
					end }, `{s[2]}, {s[1]}`, s[1] :: number))
				end
				return out
			end, "end")),
			section("In the sidebar", both(function(): { Node }
				local rows: { Node } = {
					sidebar_row(ui.div { w = 18, h = 18, rounded = "$radius.sm", bg = "$palette.orange.500" }, "A project, for its spacing"),
				}
				for i, h in hue.FACE_HUES do
					if i > 6 then
						break
					end
					table.insert(rows, sidebar_row(hue.Face { hue = h[1], face = face.looks[1 + i], w = 18, material = material_now, state = function(): string
						return SIDEBAR_STATES[i] or "idle"
					end }, `{face.look_names[face.looks[1 + i]]} orchestrator`))
				end
				return { ui.column { gap = 0, table.unpack(rows) } }
			end)),
			section("In the sidebar's grid", both(function(): { Node }
				-- (Seven orchestrators, four across: the faces at the grid's size, a state each.)
				local slot = grid_slot(4)
				local tiles: { Node } = {}
				for i = 1, 7 do
					local h = hue.FACE_HUES[1 + (i * 2) % #hue.FACE_HUES]
					table.insert(tiles, ui.div {
						w = slot,
						h = slot,
						items = "center",
						justify = "center",
						rounded = "$radius.lg",
						bg = if i == 1 then "$zeron.menu.selected" else "#00000000",
						hue.Face { hue = h[1], face = face.offered[1 + (i - 1) % #face.offered], w = hue.GRID_FACE[4], material = material_now, state = function(): string
							return SIDEBAR_STATES[i] or "idle"
						end },
					})
				end
				return { ui.row { w = GRID_W, gap = GRID_GAP, flex_wrap = true, table.unpack(tiles) } }
			end)),
		}
	end,
}
