-- A context menu with submenus side by side, for
-- tests/context_menu_intent.test.luau: the session menu's shape (Copy, Move
-- to and Sleep one under another), a plain row, an armed row, a disabled one.

ui.theme.strict("warn")
local ds = require("@ds")
local ContextMenu = require("@ds/context_menu")
ds.setup()

local chosen = ui.state("test_chosen", "")
local function pick(name: string): () -> ()
	return function()
		chosen:set(name)
	end
end
local function leaves(...: string): { ContextMenu.Entry }
	local out: { ContextMenu.Entry } = {}
	for _, name in { ... } do
		table.insert(out, { label = name, on_select = pick(name) })
	end
	return out
end

local direction = ui.state("test_dir", "ltr")

return ui.column {
	w_full = true,
	h_full = true,
	dir = function(): "ltr" | "rtl"
		return if direction:get() == "rtl" then "rtl" else "ltr"
	end,
	p = "$space.6",
	ContextMenu {
		id = "menu-target",
		w = 200,
		h = 60,
		label = "Row actions",
		items = function(): { ContextMenu.Entry }
			return {
				{ label = "Rename", icon = "pen", on_select = pick("Rename") },
				{
					label = "Copy",
					icon = "copy",
					shortcut = "cmd+1",
					submenu = leaves("Link", "Path", "Title", "Id", "Branch", "Summary"),
				},
				{ label = "Move to", icon = "folder", shortcut = "cmd+2", submenu = leaves("Inbox", "Later") },
				{ label = "Sleep", icon = "moon", shortcut = "cmd+3", submenu = leaves("An hour", "Tomorrow") },
				{ label = "Stop waiting", icon = "close-circle", shortcut = "cmd+4", on_select = pick("Stop waiting") },
				{ label = "Locked", disabled = "Not now" },
				{ separator = true },
				{
					label = "Delete",
					icon = "trash-bin-minimalistic",
					danger = true,
					confirm = "Delete for good?",
					on_select = pick("Delete"),
				},
			}
		end,
		ui.text { "Target" },
	},
}
