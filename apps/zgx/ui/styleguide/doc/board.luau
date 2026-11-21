-- A styleguide page's frame: its title, what it is for (the lede), the
-- files its values come from (the source line), then sections, each a
-- title, a line of description and its specimens. Every value on it is the
-- design system's own: the page is drawn with ds, as the app is.
--
--   Board { title = "Colour", lede = "…", source = "ds/themes/zeron-dark.json", Section { … } }
local ds = require("@ds")

export type BoardProps = {
	id: string?,
	title: string,
	lede: string,
	-- The files the page's values live in, as a reader would open them.
	source: string?,
	[number]: Child,
}

export type SectionProps = {
	id: string?,
	title: string,
	description: string?,
	gap: string?,
	[number]: Child,
}

local M = {}

-- What the board's text runs to: a line a reader takes in at once.
local MEASURE = 720

local function children(props: { [number]: Child }): { Child }
	local out: { Child } = {}
	for _, child in ipairs(props) do
		table.insert(out, child)
	end
	return out
end

-- The header alone: a page that isn't a board wears it over its demo.
function M.Header(props: BoardProps): Node
	return ui.column {
		self = "stretch",
		gap = "$space.3",
		pb = "$space.6",
		border_sides = { 0, 0, 1, 0 },
		border_color = "$border.subtle",
		ds.Text { props.title, style = "display", heading = 1, wrap = true },
		ds.Text {
			props.lede,
			style = "heading",
			weight = "$font.weight.regular",
			tone = "secondary",
			wrap = true,
			max_w = MEASURE,
		},
		if props.source
			then ui.row {
				gap = "$space.3",
				items = "baseline",
				pt = "$space.2",
				ds.Text {
					"SOURCE",
					style = "label",
					tone = "tertiary",
					shrink = 0,
				},
				ds.Text { props.source, style = "mono", tone = "secondary", wrap = true, min_w = 0 },
			}
			else nil,
	}
end

-- A page: its header over its sections, 48 apart.
function M.Board(props: BoardProps): Node
	local body = children(props)
	table.insert(body, 1, M.Header(props))
	return ui.column {
		id = props.id,
		w_full = true,
		gap = "$space.7",
		items = "start",
		body,
	}
end

-- A section's title and what it shows.
function M.Heading(title: string, description: string?): Node
	return ui.column {
		self = "stretch",
		gap = "$space.1",
		ds.Text {
			title,
			style = "title",
			heading = 2,
		},
		if description then ds.Text { description, tone = "secondary", wrap = true, max_w = MEASURE } else nil,
	}
end

function M.Section(props: SectionProps): Node
	local body = children(props)
	table.insert(body, 1, M.Heading(props.title, props.description))
	return ui.column {
		id = props.id,
		self = "stretch",
		gap = props.gap or "$space.4",
		items = "start",
		body,
	}
end

return M
