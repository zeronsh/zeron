-- Fixed sizes a screen or a plugin has to name: what isn't a step of a
-- control's height (`control.SCALE`), a hairline or a dot (`control`). A
-- component's own geometry stays in its recipe.

local M = {}

export type SelectWidth = "sm" | "md" | "lg"

-- The main window's frame: the top bar's height, and the window's edge
-- round the cards.
M.FRAME = { top = 42, edge = 5 }

-- A small chip on a line of words (a commit's ref, its id), and the line
-- that holds one.
M.CHIP = 20
-- The smallest chip: a count or a state on a row.
M.CHIP_SM = 16
-- A breadcrumb's step and its copy button.
M.CRUMB = 22
-- A chat's tile in its tab.
M.TAB_TILE = 20
-- The band of a window's open chats.
M.TAB_BAND = 34
-- The grip on a split pane's top edge.
M.PANE_GRIP = { w = 26, h = 16 }

-- Fields at the end of a settings row: a number, a search, a line of text.
M.FIELD = { number = 96, search = 180, text = 220 }
-- A select's width, by what it holds. `sm`: a short choice, up to "Last 24
-- hours" or "13 pt (default)". `md`: a phrase, or a short name with a glyph
-- ("Default browser"). `lg`: a name of any length (a device, a theme, a model).
M.SELECT = { sm = 132, md = 168, lg = 240 }
-- What leads a row of a settings list (a tile, a face, a glyph in its box),
-- so every list's names start on one edge.
M.ROW_LEAD = 32
-- A chosen file's name, before the button that changes it.
M.PICKED_NAME = 160
-- A menu's search field.
M.MENU_SEARCH = 36
-- A split button's menu.
M.SPLIT_MENU = 248
-- An empty state's words, and a tooltip's, before they wrap.
M.EMPTY_WORDS = 340
M.TOOLTIP = 320
-- The floating find bar.
M.FIND_BAR = 380
-- A file attached to a sent message: its card and its picture.
M.ATTACHMENT = { h = 56, max_w = 260, thumb = 36 }

-- A choice of glyph in a grid (the panel home's editor).
M.GLYPH_CHOICE = 34
-- A radio row with room for its name and a line under it.
M.OPTION_ROW = 36
-- A plan's card: the least it narrows to.
M.PLAN_CARD = 150
-- A meter's track.
M.METER = 4
-- An embedded terminal, signing in.
M.TERMINAL = 320
-- A card's share glyphs, as one control.
M.CARD_SHARE = 156
-- A page of rows that holds together on a wide window.
M.PAGE_COLUMN = 960
-- A short date, right-aligned so a column of them lines up.
M.SHORT_DATE = 30

-- What stands in for content while it loads: a sent message, a short line,
-- a line's height, two longer lines, and a face.
M.PLACEHOLDER = {
	bubble = { w = 220, h = 36 },
	short = 120,
	line = 14,
	medium = 220,
	long = 260,
	face = 18,
}

return M
