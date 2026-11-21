-- Menu rows' states: each kind of row at rest, lit (under the pointer or
-- the keys: one wash), checked and disabled, each on the menus' own panel.
local ds = require("@ds")
local specimen = require("@styleguide/doc/specimen")

local Menu = ds.Menu

local function yes(): boolean
	return true
end

-- One row on a panel of its own, as wide as a cell.
local function on_panel(row: Node): Node
	return Menu.Panel { w = 200, shrink = 0, Menu.Group { row } }
end

-- A kind of row: its props, and which states it has (a submenu and a
-- danger row don't toggle).
local KINDS: { { label: string, row: { [string]: any }, checks: boolean, h: number? } } = {
	{ label = "glyph", row = { icon = "git-branch", label = "Branch" }, checks = true },
	{ label = "no glyph", row = { label = "Pull request" }, checks = true },
	{ label = "keys", row = { icon = "copy", label = "Copy link", shortcut = "cmd+shift+c" }, checks = true },
	{ label = "submenu", row = { icon = "split-columns", label = "Open beside", submenu = true }, checks = false },
	{
		label = "description",
		row = { icon = "worktree", label = "Worktree", description = "A copy on its own branch." },
		checks = true,
		h = 88,
	},
	{ label = "danger", row = { icon = "trash-bin-minimalistic", label = "Delete", danger = true }, checks = false },
}

local function row(base: { [string]: any }, extra: { [string]: any }): Node
	local p = table.clone(base)
	for k, v in extra do
		p[k] = v
	end
	return on_panel(Menu.Row(p :: any))
end

return function(): { Child }
	local rows: { any } = {}
	for _, kind in KINDS do
		table.insert(rows, {
			label = kind.label,
			h = kind.h or 52,
			cells = {
				row(kind.row, {}),
				row(kind.row, { lit = yes }),
				if kind.checks then row(kind.row, { checked = yes }) else ui.div {},
				row(kind.row, { disabled = true }),
			},
		})
	end
	return {
		specimen.Set {
			id = "states-menu-1",
			specimen.Matrix { columns = { "rest", "lit", "checked", "disabled" }, rows = rows, cell_w = 210, split = 2 },
		},
	}
end
