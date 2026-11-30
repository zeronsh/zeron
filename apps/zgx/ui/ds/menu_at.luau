local ContextMenu = require("@self/context_menu")

local M = {}

export type Entry = ContextMenu.Entry

local hosts: { (x: number, y: number) -> boolean } = {}
local pending: { Entry } = {}
-- Which opening is the latest (each `show` that opens one counts), and
-- whether the host's menu is open now: for a menu shown for what isn't
-- known yet, replaced by its entries only while it is still the one open.
local opened = 0
local showing = ui.state("menu_at_open", false)

local function rows(entries: { Entry }): { Node }
	local out: { Node } = {}
	for _, e in entries do
		if e.label and not e.disabled then
			table.insert(out, ui.menu_item { label = e.label, on_click = e.on_select })
		end
	end
	return out
end

function M.show(e: PointerEvent, entries: { Entry }?): { Node }?
	if not entries or #entries == 0 then
		return nil
	end
	local host = hosts[#hosts]
	if host then
		pending = entries
		opened += 1
		host(e.x, e.y)
		return nil
	end
	return rows(entries)
end

-- The latest opening's number, and whether the host's menu shows now.
function M.serial(): number
	return opened
end
function M.is_open(): boolean
	return showing:peek()
end

function M.Host(_props: {}?): Node
	local function opener(open_at: (x: number, y: number) -> boolean)
		table.insert(hosts, open_at)
		ui.on_cleanup(function()
			local i = table.find(hosts, open_at)
			if i then
				table.remove(hosts, i)
			end
		end)
	end
	return ContextMenu {
		items = function(): { Entry }?
			return pending
		end,
		open = showing,
		hook = opener,
		absolute = true,
		left = 0,
		top = 0,
		w = 0,
		h = 0,
		pointer_events = "none",
	}
end

return M
