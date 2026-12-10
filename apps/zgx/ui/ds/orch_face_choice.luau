-- Choosing an orchestrator's face, its colour, and what every face is made of.
--
--   FaceChoice { id, hue, value, on_pick }    the eight faces, five a row, each
--                                             in the colour chosen; `hue` and
--                                             `value` functions, `on_pick(look)`
--   ColourChoice { id, value, on_pick }       the twelve colours (a hue, 0–359)
--   MaterialChoice { id }                     solid, glass or pixel, for every
--                                             face (orch_hue.face_material)
--   Preview { hue, face, state? }             the face as chosen, large, moving

local face = require("@self/orch_face")
local hue = require("@self/orch_hue")
local Segmented = require("@self/segmented")
local control = require("@self/control")

local M = {}

local function tile(props: { id: string, hue: () -> number, value: () -> string, on_pick: (string) -> () }, look: string): Node
	local function on(): boolean
		return props.value() == look
	end
	return ui.button {
		id = `{props.id}-{look}`,
		label = face.look_names[look],
		tooltip = face.look_names[look],
		role = "radio",
		checked = on,
		-- (Five to a row across a dialog's 504: a button keeps its own width.)
		w = 96,
		h = 72,
		px = 0,
		py = "$space.1",
		rounded = "$radius.md",
		items = "center",
		justify = "center",
		bg = function(): string
			return if on() then "$zeron.selected.flat.bg" else "transparent"
		end,
		cursor = "pointer",
		hover = control.wash(),
		focus = { outline = 1, outline_offset = 1, outline_color = "$focus.ring" },
		on_click = function()
			props.on_pick(look)
		end,
		ui.column {
			items = "center",
			gap = "$space.1",
			hue.Face { hue = props.hue, face = look, w = 40, state = function(): string
				return "idle"
			end },
			ui.text {
				face.look_names[look],
				text_size = "$font.size.sm",
				color = function(): string
					return if on() then "$text.primary" else "$text.secondary"
				end,
			},
		},
	}
end

function M.FaceChoice(props: { id: string, hue: () -> number, value: () -> string, on_pick: (string) -> () }): Node
	local looks: { string } = face.offered
	local rows: { Node } = {}
	for start = 1, #looks, 5 do
		local cells: { Node } = {}
		for i = start, math.min(start + 4, #looks) do
			table.insert(cells, tile(props, looks[i]))
		end
		-- (A short last row keeps the columns: the rest of it held empty.)
		for _ = #cells + 1, 5 do
			table.insert(cells, ui.div { w = 96, h = 72, shrink = 0 })
		end
		table.insert(rows, ui.row { w_full = true, gap = "$space.1", justify = "between", table.unpack(cells) })
	end
	return ui.column { id = props.id, w_full = true, gap = "$space.1", role = "radiogroup", label = "Face", table.unpack(rows) }
end

local RING, SWATCH = 26, 18

function M.ColourChoice(props: { id: string, value: () -> number, on_pick: (number) -> () }): Node
	local swatches: { Node } = {}
	for _, h in hue.FACE_HUES do
		local angle, name, ink = h[1] :: number, h[2] :: string, h[3] :: string
		local function chosen(): boolean
			return hue.face_hue(props.value()) == name
		end
		local words = string.upper(string.sub(name, 1, 1)) .. string.sub(name, 2)
		table.insert(
			swatches,
			ui.button {
				id = `{props.id}-{name}`,
				label = words,
				tooltip = words,
				role = "radio",
				checked = chosen,
				w = RING,
				h = RING,
				px = 0,
				py = 0,
				shrink = 0,
				rounded = "$radius.full",
				items = "center",
				justify = "center",
				bg = "transparent",
				border = control.RING,
				border_color = function(): string
					return if chosen() then "$text.primary" else "transparent"
				end,
				cursor = "pointer",
				hover = { border_color = "$border" },
				focus = { outline = 1, outline_offset = 1, outline_color = "$focus.ring" },
				on_click = function()
					props.on_pick(angle)
				end,
				ui.div {
					w = SWATCH,
					h = SWATCH,
					rounded = "$radius.full",
					bg = ui.raw(ink, "a Zimmer agent colour (brand.agent.*)"),
				},
			}
		)
	end
	return ui.row { id = props.id, role = "radiogroup", label = "Colour", gap = "$space.1", flex_wrap = true, items = "center", table.unpack(swatches) }
end

-- What every orchestrator's face is made of: one choice, kept on this Mac.
function M.MaterialChoice(props: { id: string }): Node
	local options = {}
	for _, m in hue.MATERIALS do
		table.insert(options, { value = m, label = ui.t(`orch.face_material.{m}`) })
	end
	return Segmented { id = props.id, value = hue.face_material, label = ui.t("orch.dialog.material"), options = options :: any }
end

-- The face as chosen, at the size a page's head would wear it, moving.
function M.Preview(props: { hue: () -> number, face: () -> string, state: (() -> string)? }): Node
	return hue.Face {
		hue = props.hue,
		face = props.face,
		w = 72,
		state = props.state or function(): string
			return "working"
		end,
	}
end

return M
