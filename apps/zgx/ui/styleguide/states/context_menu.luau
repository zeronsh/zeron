-- Context menu items' states, drawn as its open panel (`still`): each kind
-- of item at rest, checked, out of reach, and out of reach saying why.
local ContextMenu = require("@ds/context_menu")
local specimen = require("@styleguide/doc/specimen")

type Entry = ContextMenu.Entry

local function yes(): boolean
	return true
end

-- (A specimen opens nothing.)
local function none(): { Entry }?
	return nil
end

local function panel(entry: Entry): Node
	return ContextMenu { still = { entry }, items = none, width = 220 }
end

local function with(base: { [string]: any }, extra: { [string]: any }): Entry
	local e = table.clone(base)
	for k, v in extra do
		e[k] = v
	end
	return e :: any
end

local REASON = "Stop it first: its agent is working"

-- A kind of item, whether it toggles (a submenu and a danger item don't),
-- and whether it can be out of reach (a submenu can't).
local KINDS: { { label: string, entry: { [string]: any }, checks: boolean, shut: boolean? } } = {
	{ label = "item", entry = { icon = "pen", label = "Rename" }, checks = true, shut = true },
	{
		label = "keys",
		entry = { icon = "copy", label = "Copy path", shortcut = "cmd+shift+c" },
		checks = true,
		shut = true,
	},
	{
		label = "submenu",
		entry = { icon = "split-columns", label = "Open in", submenu = { { label = "Zed" }, { label = "Cursor" } } },
		checks = false,
	},
	{
		label = "danger",
		entry = { icon = "trash-bin-minimalistic", label = "Delete", danger = true, confirm = "Delete it?" },
		checks = false,
		shut = true,
	},
}

return function(): { Child }
	local rows: { any } = {}
	for _, kind in KINDS do
		table.insert(rows, {
			label = kind.label,
			h = 88,
			cells = {
				panel(with(kind.entry, {})),
				if kind.checks then panel(with(kind.entry, { checked = yes })) else ui.div {},
				if kind.shut then panel(with(kind.entry, { disabled = true })) else ui.div {},
				if kind.shut then panel(with(kind.entry, { disabled = REASON })) else ui.div {},
			},
		})
	end
	return {
		specimen.Set {
			id = "states-context-menu-1",
			specimen.Matrix {
				columns = { "rest", "checked", "out of reach", "saying why" },
				rows = rows,
				cell_w = 230,
				split = 2,
			},
		},
	}
end
