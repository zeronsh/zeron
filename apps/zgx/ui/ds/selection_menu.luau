local ContextMenu = require("@self/context_menu")
local locale = require("@self/locale")

local M = {}

local has_selection, selection = pcall(ui.shared, "selection", nil :: any)
local has_looks_up, looks_up = pcall(ui.shared, "looks_up", false)

function M.read(): any
	if not has_selection or not pcall(ui.invoke, "read_selection", nil) then
		return nil
	end
	local s = selection:peek()
	return if s and string.find(s.text, "%S") then s else nil
end

function M.clear()
	pcall(ui.invoke, "clear_selection", nil)
end

function M.on(s: any, x: number, y: number): boolean
	local t, b = s.top, s.bottom
	if not t or not b or y < t.y or y >= b.y + b.h then
		return false
	end
	if y < t.y + t.h and x < t.x then
		return false
	end
	if y >= b.y and x > b.x + b.w then
		return false
	end
	return true
end

local function look_up_label(text: string): string
	local line = string.gsub(string.gsub(text, "%s+", " "), "^ ", "")
	local short = if (utf8.len(line) or 0) > 24 then string.sub(line, 1, (utf8.offset(line, 25) :: number) - 1) .. "…" else line
	return locale.s("ds.selection_menu.look_up", { text = short })
end
M.look_up_label = look_up_label

local function entries(s: any, more: ((s: any) -> { any })?): { any }
	local list: { any } = {}
	if has_looks_up and looks_up:peek() then
		table.insert(list, {
			label = look_up_label(s.text),
			icon = "search",
			on_select = function()
				pcall(ui.invoke, "look_up_selection", nil)
			end,
		})
	end
	table.insert(list, {
		label = locale.s("common.copy"),
		icon = "copy",
		shortcut = "cmd+c",
		on_select = function()
			pcall(ui.invoke, "copy_selection", nil)
		end,
	})
	table.insert(list, {
		label = locale.s("ds.selection_menu.select_all"),
		icon = "wrap-text",
		shortcut = "cmd+a",
		on_select = function()
			pcall(ui.invoke, "select_all", nil)
		end,
	})
	local added = if more then more(s) else {}
	if #added > 0 then
		table.insert(list, { separator = true })
		for _, entry in added do
			table.insert(list, entry)
		end
	end
	return list
end

return setmetatable(M, {
	__call = function(_, props: { [any]: any }): Node
		local box = table.clone(props)
		local more = box.more
		box.more = nil
		box.selectable = true
		box.label = box.label or locale.t("ds.selection_menu.selection")
		box.items = function(at: any): { any }?
			local s = M.read()
			if not s or not M.on(s, at.x, at.y) then
				return nil
			end
			return entries(s, more)
		end
		return ContextMenu(box)
	end,
}) :: any
