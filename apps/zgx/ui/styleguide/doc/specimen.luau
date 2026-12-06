-- How a styleguide page lays its specimens out: a Set (the panel they sit
-- on), a Matrix of states (captions over the columns, one leading each
-- row), a Spec (a live component over its name) and a Captioned run (a key
-- and a line over what it shows). A Set in a row wraps; a Matrix keeps its
-- columns' widths and scrolls sideways when the page is narrower.
--
--   Set { Matrix { columns = { "rest", "disabled" }, rows = { { label = "primary", cells = { a, b } } } } }
--   Set { direction = "row", Spec { name = "Button", ds.Button { "Save" } } }
local ds = require("@ds")

type Align = "start" | "center" | "end" | "stretch"

export type SetProps = {
	id: string?,
	-- A column of rows by default; a row wraps its specimens.
	direction: ("row" | "column")?,
	gap: string?,
	items: Align?,
	[number]: Child,
}

local M = {}

local function children(props: { [number]: Child }): { Child }
	local out: { Child } = {}
	for _, child in ipairs(props) do
		table.insert(out, child)
	end
	return out
end

-- The panel a section's specimens sit on: the page's card.
function M.Set(props: SetProps): Node
	local row = props.direction == "row"
	return ui.div {
		id = props.id,
		direction = if row then "row" else "column",
		flex_wrap = row,
		self = "stretch",
		min_w = 0,
		gap = props.gap or "$space.6",
		items = props.items or "start",
		p = "$space.6",
		bg = "$surface.raised",
		rounded = "$radius.xl",
		border = 1,
		border_color = "$border.subtle",
		children(props),
	}
end

export type MatrixRow = {
	label: string,
	cells: { Child },
	-- The row's least height (56 by default; less for small controls).
	h: number?,
}

export type MatrixProps = {
	id: string?,
	columns: { string },
	rows: { MatrixRow },
	-- The row captions' column (140) and the least a column takes (180).
	label_w: number?,
	cell_w: number?,
	-- At most this many states across: past it, the states go on in a second
	-- grid under the first (wide specimens, a menu's, need the room).
	split: number?,
}

local function caption(words: string, w: number?): Node
	-- (Past its room it fades, never "…".)
	return ds.FadeText { words, text_size = "$font.size.sm", line_height = "$font.line.sm", color = "$text.tertiary", w = w }
end

-- How much past `cell_w` a column's content may take: enough for a label and
-- its line side by side, not for a paragraph on one line.
local ROOM = 96

-- States across, kinds down: each column as wide as its content wants, at
-- least `cell_w`, each row as tall as its tallest. What doesn't fit the page
-- scrolls sideways, out to the panel's edges, rather than being squeezed.
function M.Matrix(props: MatrixProps): Node
	local split = props.split
	if split and #props.columns > split then
		local parts: { Child } = {}
		for from = 1, #props.columns, split do
			local to = math.min(from + split - 1, #props.columns)
			local rows: { MatrixRow } = {}
			for _, r in props.rows do
				table.insert(rows, { label = r.label, h = r.h, cells = { table.unpack(r.cells, from, to) } })
			end
			local part = table.clone(props)
			part.id, part.split = nil, nil
			part.columns = { table.unpack(props.columns, from, to) }
			part.rows = rows
			table.insert(parts, M.Matrix(part))
		end
		return ui.column { id = props.id, self = "stretch", min_w = 0, gap = "$space.5", parts }
	end
	local label_w = props.label_w or 140
	local cell_w = props.cell_w or 180
	local function cell(child: Child, h: number): Node
		return ui.row { id = "matrix-cell", min_h = h, max_w = cell_w + ROOM, items = "center", child }
	end
	local cells: { Child } = { ui.div {} }
	for _, column in props.columns do
		table.insert(cells, cell(caption(column), 32))
	end
	for _, r in props.rows do
		local h = r.h or 56
		table.insert(cells, ui.row { min_h = h, items = "center", caption(r.label, label_w) })
		for i = 1, #props.columns do
			table.insert(cells, cell(r.cells[i], h))
		end
	end
	-- Out to the panel's edges, the padding put back inside, so a row runs
	-- under the panel's edge rather than stopping short of it.
	local edge = (ui.theme.get("space.6") :: number?) or 32
	local box, content = ui.ref(), ui.ref()
	local offset = ui.use_state(0)
	local over = ui.use_state(false)
	return ui.column {
		id = props.id,
		relative = true,
		self = "stretch",
		min_w = 0,
		mx = ui.raw(-edge, "the Set's padding, undone so the scroll reaches its edges"),
		on_hover = function(inside: boolean)
			over:set(inside)
		end,
		ui.scroll_x {
			ref = box,
			offset = offset,
			w_full = true,
			-- Each edge fades as far as there's more past it: nothing on a
			-- matrix that fits.
			fade_x = function(): { number }
				local at = offset:get()
				local more = (content.width or 0) - (box.width or 0) - at
				return { math.clamp(at, 0, 24), math.clamp(more, 0, 40) }
			end,
			ui.div {
				id = "matrix-grid",
				ref = content,
				grid = true,
				cols = `{label_w} repeat({#props.columns}, minmax({cell_w}, max-content))`,
				gap_x = "$space.5",
				px = "$space.6",
				cells,
			},
		},
		-- (The app's thin rail, there as the pointer rests on the grid: a
		-- mouse's way across, the wheel staying the page's.)
		ds.Rail {
			horizontal = true,
			offset = offset,
			extent = function(): number
				return content.width or 0
			end,
			view = function(): number
				return box.width or 0
			end,
			hint = function(): boolean
				return over:get()
			end,
		},
	}
end

export type SpecProps = {
	id: string?,
	-- What the specimen is, as code names it ("Button", "ds.IconButton").
	name: string,
	-- A second line: its size, its props (a function follows the theme).
	detail: (string | () -> string)?,
	w: number?,
	[number]: Child,
}

-- A specimen over its name.
function M.Spec(props: SpecProps): Node
	local body = children(props)
	table.insert(
		body,
		ui.column {
			gap = "$zeron.space.hair",
			ds.Text { props.name, style = "mono", tone = "secondary" },
			if props.detail then ds.Text { props.detail, style = "caption", tone = "tertiary" } else nil,
		}
	)
	return ui.column {
		id = props.id,
		w = props.w,
		max_w = props.w,
		min_w = 0,
		shrink = 1,
		gap = "$space.3",
		items = "start",
		body,
	}
end

export type CaptionedProps = {
	id: string?,
	title: string,
	text: string?,
	[number]: Child,
}

-- A key and a line over what they caption.
function M.Captioned(props: CaptionedProps): Node
	local body = children(props)
	table.insert(body, 1, ds.Text { props.title, style = "label", tone = "tertiary" })
	if props.text then
		table.insert(body, 2, ds.Text { props.text, tone = "secondary", wrap = true })
	end
	return ui.column { id = props.id, self = "stretch", min_w = 0, gap = "$space.2", items = "start", body }
end

return M
