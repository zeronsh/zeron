local MenuAt = require("@ds/menu_at")
local locale = require("@self/locale")

local M = {}

export type Entry = MenuAt.Entry
-- Entries that aren't known yet (a file's menu waits for the host to say
-- what the link names): `wait(done)` calls `done` with them once they are
-- (at once if they are). A link's menu is opened with one in the meantime
-- and gets the entries in its place, if it is still the one shown.
export type Later = { wait: (done: (entries: { Entry }?) -> ()) -> () }
export type Menu = { Entry } | Later

M.opener = nil :: ((url: string) -> boolean)?
M.panel = nil :: ((url: string) -> boolean)?
M.panel_ready = nil :: (() -> boolean)?
M.in_app = nil :: (() -> boolean)?
M.can_copy = true
M.system = true

function M.taken(): boolean
	return M.opener ~= nil
end

local function app_first(): boolean
	local in_app = M.in_app
	if in_app then
		return in_app()
	end
	return M.opener ~= nil
end

M.last = ui.state("links_last", "")

function M.web(url: string): boolean
	return string.match(url, "^https?://") ~= nil or string.match(url, "^mailto:") ~= nil
end

function M.take(url: string): boolean
	local opener = M.opener
	if opener and app_first() and opener(url) then
		M.last:set(`app:{url}`)
		return true
	end
	M.last:set(`system:{url}`)
	return false
end

function M.outside(url: string)
	M.last:set(`system:{url}`)
	pcall(ui.invoke, "open_url", url)
end

function M.open(url: string)
	if not M.take(url) then
		pcall(ui.invoke, "open_url", url)
	end
end

function M.copy(text: string)
	if M.can_copy then
		pcall(ui.clipboard.write, text)
	end
end

local function item(key: string, icon: string, on_select: () -> (), args: { [string]: any }?): Entry
	return { label = locale.s(key, args), icon = icon :: any, on_select = on_select }
end

local function copy_item(into: { Entry }, key: string, text: string)
	if M.can_copy then
		table.insert(into, item(key, "copy", function()
			M.copy(text)
		end))
	end
end

function M.web_items(url: string): { Entry }
	local out: { Entry } = { item("ds.links.open", "arrow-up-right", function()
		M.open(url)
	end) }
	if string.match(url, "^mailto:") then
		local address = string.match(url, "^mailto:([^?]*)") or url
		copy_item(out, "ds.links.copy_address", address)
		return out
	end
	local panel = M.panel
	if app_first() then
		if not M.system then
			copy_item(out, "ds.links.copy_link", url)
			return out
		end
		table.insert(out, item("ds.links.open_outside", "global", function()
			M.outside(url)
		end))
	elseif panel and (M.panel_ready == nil or M.panel_ready()) then
		table.insert(out, item("ds.links.open_in_panel", "split-columns", function()
			if panel(url) then
				M.last:set(`app:{url}`)
			else
				M.outside(url)
			end
		end))
	end
	copy_item(out, "ds.links.copy_link", url)
	return out
end

function M.outside_items(url: string, open: (() -> ())?): { Entry }
	local out: { Entry } = { item("ds.links.open", "arrow-up-right", open or function()
		M.outside(url)
	end) }
	copy_item(out, "ds.links.copy_link", url)
	return out
end

function M.outside_menu(url: () -> string?, open: (() -> ())?): (e: PointerEvent) -> { Node }?
	return function(e: PointerEvent): { Node }?
		local now = url()
		if not now or now == "" then
			return nil
		end
		return MenuAt.show(e, M.outside_items(now, open))
	end
end

export type FileFacts = { open: (() -> ())?, reveal: (() -> ())?, path: string? }
function M.file(f: FileFacts): { Entry }
	local out: { Entry } = {}
	if f.open then
		table.insert(out, item("ds.links.open", "document", f.open))
	end
	if f.reveal then
		table.insert(out, item("ds.links.reveal", "folder", f.reveal, { platform = locale.platform() }))
	end
	if f.path then
		copy_item(out, "ds.links.copy_path", f.path)
	end
	return out
end

export type ChatFacts = { open: () -> (), copy: (() -> ())? }
function M.chat(c: ChatFacts): { Entry }
	local out: { Entry } = { item("ds.links.open", "chat-round-line", c.open) }
	if c.copy and M.can_copy then
		table.insert(out, item("ds.links.copy_link", "copy", c.copy))
	end
	return out
end

function M.other(target: string, open: (() -> ())?): { Entry }
	local out: { Entry } = {}
	if open then
		table.insert(out, item("ds.links.open", "arrow-up-right", open))
	end
	copy_item(out, "ds.links.copy_link", target)
	return out
end

-- Whether `menu` is a `Later`, not a list.
function M.later(menu: Menu?): boolean
	return type(menu) == "table" and type((menu :: any).wait) == "function"
end

-- The entries of a `Later`, once they come: shown in place of the menu
-- that said "Looking…" meanwhile, unless another menu has been opened since
-- or this one was closed. The host opens a menu a moment after `show`, so an
-- answer that comes before it has opened waits for it (a few frames), and
-- is dropped only if the menu doesn't open: another took its place.
local OPEN_WAIT = 12
local function after_looking(e: PointerEvent, later: Later): { Node }?
	local came, entries = false, nil :: { Entry }?
	local mine = 0
	local function replace(list: { Entry }?)
		MenuAt.show(e, if list and #list > 0 then list else { { label = locale.s("ds.links.nothing"), disabled = true } })
	end
	local function settle(list: { Entry }?, tries: number)
		if MenuAt.serial() ~= mine then
			return
		end
		if MenuAt.is_open() then
			replace(list)
		elseif tries < OPEN_WAIT then
			ui.after(16, function()
				settle(list, tries + 1)
			end)
		end
	end
	later.wait(function(list: { Entry }?)
		came, entries = true, list
		-- (An answer after the menu was asked to open.)
		if mine > 0 then
			settle(list, 0)
		end
	end)
	if came then
		return MenuAt.show(e, entries)
	end
	local shown = MenuAt.show(e, { { label = locale.s("ds.links.looking"), disabled = true } })
	mine = MenuAt.serial()
	return shown
end

-- it opens (a list, or a `Later`), else the web's for a web link; shown by
-- ds/menu_at.
function M.menu_for(target: string, entries: (() -> Menu?)?): (e: PointerEvent) -> { Node }?
	return function(e: PointerEvent): { Node }?
		local list = if entries then entries() else nil
		if M.later(list) then
			return after_looking(e, list :: Later)
		end
		if list == nil and M.web(target) then
			list = M.web_items(target)
		end
		return MenuAt.show(e, list :: { Entry }?)
	end
end

return M
