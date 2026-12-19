local MenuAt = require("@self/menu_at")
local SelectionMenu = require("@self/selection_menu")
local locale = require("@self/locale")

local M = {}

export type State = {
	selected: string,
	copyable: boolean,
	editable: boolean,
	clipboard: boolean,
	platform: boolean,
	looks_up: boolean,
}
export type Options = { takes_paste: boolean?, more: ((state: State) -> { any })? }

local has_said, said = pcall(ui.shared, "editor_menu", nil :: any)

local function run(action: string): () -> ()
	return function()
		pcall(ui.invoke, `editor_menu.{action}`, nil)
	end
end

function M.entries(state: State, options: Options?): { any }
	local o = options or {}
	local list: { any } = {}
	if state.looks_up and state.copyable then
		table.insert(list, {
			label = SelectionMenu.look_up_label(state.selected),
			icon = "search",
			on_select = run("look_up"),
		})
		table.insert(list, { separator = true })
	end
	table.insert(list, {
		label = locale.s("ds.editor_menu.cut"),
		icon = "scissors",
		shortcut = "cmd+x",
		disabled = not (state.copyable and state.editable and state.platform),
		on_select = run("cut"),
	})
	table.insert(list, {
		label = locale.s("common.copy"),
		icon = "copy",
		shortcut = "cmd+c",
		disabled = not (state.copyable and state.platform),
		on_select = run("copy"),
	})
	table.insert(list, {
		label = locale.s("ds.editor_menu.paste"),
		icon = "clipboard",
		shortcut = "cmd+v",
		disabled = not state.editable or (not state.clipboard and o.takes_paste ~= true),
		on_select = run("paste"),
	})
	table.insert(list, {
		label = locale.s("ds.selection_menu.select_all"),
		icon = "wrap-text",
		shortcut = "cmd+a",
		on_select = run("select_all"),
	})
	local added = if o.more then o.more(state) else {}
	if #added > 0 then
		table.insert(list, { separator = true })
		for _, entry in added do
			table.insert(list, entry)
		end
	end
	return list
end

function M.on(props: { [any]: any }, options: Options?): { [any]: any }
	if not has_said or props.context_menu ~= nil then
		return props
	end
	props.context_menu = function(e: PointerEvent): { Node }?
		if not pcall(ui.invoke, "editor_menu.at", { x = e.x, y = e.y }) then
			return nil
		end
		local state = said:peek()
		if not state then
			return nil
		end
		return MenuAt.show(e, M.entries(state, options))
	end
	return props
end

return M
