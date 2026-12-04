local MenuAt = require("@ds/menu_at")
local locale = require("@self/locale")

local M = {}

export type Entry = MenuAt.Entry
export type Later = { wait: (done: (entries: { Entry }?) -> ()) -> () }
export type Menu = { Entry } | Later

export type Mods = { cmd: boolean?, alt: boolean? }

M.opener = nil :: ((url: string, owner: string?) -> boolean)?
M.panel = nil :: ((url: string, owner: string?) -> boolean)?
M.panel_ready = nil :: ((owner: string?) -> boolean)?
M.in_app = nil :: (() -> boolean)?
M.can_copy = true
M.system = true

export type Where = { preview: string?, elsewhere: string? }
export type Gate = {
	open: (url: string, owner: string?, mods: Mods?) -> (),
	where: (url: string, owner: string?, done: (found: Where?) -> ()) -> (),
}
M.gate = nil :: Gate?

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

local UNSOUND = {
	"[%c%s\\]",
	"\xC2[\x80-\x9F\xA0]",
	"\xE1\x9A\x80",
	"\xE2\x80[\x80-\x8A\x8E\x8F\xA8-\xAF]",
	"\xE2\x81[\x9F\xA6-\xA9]",
	"\xE3\x80\x80",
}

local function groups(part: string, last: boolean): number?
	if part == "" then
		return 0
	end
	local n = 0
	local items = string.split(part, ":")
	for i, g in items do
		if string.find(g, "^%x%x?%x?%x?$") then
			n += 1
		elseif last and i == #items and string.find(g, "^%d+%.%d+%.%d+%.%d+$") then
			for octet in string.gmatch(g, "%d+") do
				if #octet > 3 or (tonumber(octet) :: number) > 255 then
					return nil
				end
			end
			n += 2
		else
			return nil
		end
	end
	return n
end

local function ipv6(host: string): boolean
	if not string.find(host, "^[%x:.]+$") then
		return false
	end
	local left, right = string.match(host, "^(.-)::(.*)$")
	if left and right then
		if string.find(right, "::", 1, true) then
			return false
		end
		local a, b = groups(left, false), groups(right, true)
		return a ~= nil and b ~= nil and a + b <= 7
	end
	return groups(host, true) == 8
end

local function authority_ok(authority: string): boolean
	if authority == "" or string.find(authority, "@", 1, true) then
		return false
	end
	local host, port = authority, nil :: string?
	if string.sub(authority, 1, 1) == "[" then
		local inner, rest = string.match(authority, "^%[([^%]]*)%](.*)$")
		if not inner or not ipv6(inner) then
			return false
		end
		host = inner
		if rest ~= "" then
			port = string.match(rest :: string, "^:(.*)$")
			if not port then
				return false
			end
		end
	else
		local h, p = string.match(authority, "^(.*):([^:]*)$")
		if h then
			host, port = h, p
		end
	end
	if host == "" or string.find(host, "%", 1, true) then
		return false
	end
	if port then
		if not string.find(port, "^%d+$") or #port > 5 then
			return false
		end
		local n = tonumber(port) :: number
		if n < 1 or n > 65535 then
			return false
		end
	end
	return true
end

local function sound(url: string): boolean
	for _, bad in UNSOUND do
		if string.find(url, bad) then
			return false
		end
	end
	for at in string.gmatch(url, "()%%") do
		if not string.find(url, "^%x%x", at + 1) then
			return false
		end
	end
	local rest = string.match(url, "^[Hh][Tt][Tt][Pp][Ss]?://(.*)$")
	if rest then
		return authority_ok(string.match(rest, "^[^/?#]*") :: string)
	end
	return #url > #"mailto:"
end

local function is_http(url: string): boolean
	return string.find(url, "^[Hh][Tt][Tt][Pp][Ss]?://") ~= nil
end

function M.web(url: string): boolean
	if not is_http(url) and string.find(url, "^[Mm][Aa][Ii][Ll][Tt][Oo]:") == nil then
		return false
	end
	return sound(url)
end

local function v6_values(h: string): { number }?
	local function part(text: string, tail: boolean): { number }?
		local out: { number } = {}
		if text == "" then
			return out
		end
		local items = string.split(text, ":")
		for i, g in items do
			if tail and i == #items and string.find(g, "^%d+%.%d+%.%d+%.%d+$") then
				local a, b, c, d = string.match(g, "^(%d+)%.(%d+)%.(%d+)%.(%d+)$")
				table.insert(out, (tonumber(a) :: number) * 256 + (tonumber(b) :: number))
				table.insert(out, (tonumber(c) :: number) * 256 + (tonumber(d) :: number))
			elseif string.find(g, "^%x%x?%x?%x?$") then
				table.insert(out, tonumber(g, 16) :: number)
			else
				return nil
			end
		end
		return out
	end
	local left, right = string.match(h, "^(.-)::(.*)$")
	if left and right then
		local a, b = part(left, false), part(right, true)
		if not a or not b or #a + #b > 7 then
			return nil
		end
		local out = table.clone(a)
		for _ = 1, 8 - #a - #b do
			table.insert(out, 0)
		end
		for _, v in b do
			table.insert(out, v)
		end
		return out
	end
	local all = part(h, true)
	return if all and #all == 8 then all else nil
end

local function v6_loopback(h: string): boolean
	local g = v6_values(h)
	if not g then
		return false
	end
	for i = 1, 5 do
		if g[i] ~= 0 then
			return false
		end
	end
	if g[6] == 0 then
		return g[7] == 0 and (g[8] == 0 or g[8] == 1)
	end
	return g[6] == 0xffff and ((g[7] >= 0x7f00 and g[7] <= 0x7fff) or (g[7] == 0 and g[8] == 0))
end

function M.loopback(url: string): number?
	local scheme, authority = string.match(url, "^(%a[%w+.%-]*)://([^/?#]*)")
	if not scheme then
		return nil
	end
	authority = (string.match(authority :: string, "([^@]*)$")) :: string
	local host, port = authority, nil :: string?
	if string.sub(authority, 1, 1) == "[" then
		local inner, rest = string.match(authority, "^%[([^%]]*)%](.*)$")
		if not inner then
			return nil
		end
		host = inner
		port = string.match(rest :: string, "^:(.*)$")
	else
		local h, p = string.match(authority, "^(.*):([^:]*)$")
		if h then
			host, port = h, p
		end
	end
	local h = string.lower((string.gsub(host, "%.+$", "")))
	local own
	if string.find(h, ":", 1, true) then
		own = v6_loopback(h)
	else
		own = h == "localhost"
			or string.sub(h, -10) == ".localhost"
			or h == "0"
			or h == "0.0.0.0"
			or (string.sub(h, 1, 4) == "127." and string.find(string.sub(h, 5), "^[%d.]*$") ~= nil)
	end
	if not own then
		return nil
	end
	if port then
		if not string.find(port, "^%d+$") then
			return nil
		end
		local n = tonumber(port) :: number
		return if n <= 65535 then n else nil
	end
	local lower = string.lower(scheme)
	return if lower == "http" then 80 elseif lower == "https" then 443 else nil
end

function M.destination(url: string): string?
	local authority = string.match(url, "^%a[%w+.%-]*://([^/?#]*)")
	if authority then
		return authority
	end
	local address = string.match(url, "^[Mm][Aa][Ii][Ll][Tt][Oo]:([^?]*)")
	return if address and address ~= "" then address else nil
end

local EDITORS = { vscode = true, cursor = true, windsurf = true }
local ZERON_ROUTES = { "^//open/chat/", "^//settings/", "^//notification/" }
function M.inert(target: string): boolean
	local written, rest = string.match(target, "^(%a[%w+.%-]*):(.*)$")
	if not written or #written == 1 then
		return false
	end
	local scheme = string.lower(written)
	if scheme == "http" or scheme == "https" or scheme == "mailto" then
		return not sound(target) or (scheme ~= "mailto" and not is_http(target))
	elseif EDITORS[scheme] then
		local after = string.lower(rest :: string)
		return string.find(after, "^//file[/?#]") == nil and after ~= "//file"
	elseif scheme == "zeron" then
		for _, route in ZERON_ROUTES do
			if string.find(rest :: string, route) then
				return false
			end
		end
		return true
	elseif scheme == "sandbox" or scheme == "file" or string.find(scheme, "^zeron%-") then
		return false
	end
	if string.find(rest :: string, "^:") then
		return false
	elseif string.find(rest :: string, "^%d") and (string.find(written, "%.") or string.find(written, "%u")) then
		return false
	end
	return true
end

function M.mods(e: any): Mods?
	if type(e) ~= "table" then
		return nil
	end
	local cmd = if type(e.cmd) == "boolean" then e.cmd else e.meta == true
	local alt = e.alt == true
	if not cmd and not alt then
		return nil
	end
	return { cmd = cmd, alt = alt }
end

function M.take(url: string, owner: string?, mods: Mods?): boolean
	local gate = M.gate
	if gate and is_http(url) and M.loopback(url) then
		gate.open(url, owner, mods)
		return true
	end
	return M.deliver(url, owner, mods)
end

function M.deliver(url: string, owner: string?, mods: Mods?): boolean
	if mods and M.system then
		if mods.cmd then
			M.outside(url)
			return true
		elseif mods.alt and is_http(url) then
			local panel = M.panel
			if panel and (M.panel_ready == nil or M.panel_ready(owner)) and panel(url, owner) then
				M.last:set(`app:{url}`)
				return true
			end
		end
	end
	local opener = M.opener
	if opener and app_first() and opener(url, owner) then
		M.last:set(`app:{url}`)
		return true
	end
	if M.system then
		M.outside(url)
		return true
	end
	M.last:set(`system:{url}`)
	return false
end

function M.outside(url: string)
	M.last:set(`system:{url}`)
	pcall(ui.invoke, "open_url", url)
end

function M.route(url: string)
	M.last:set(`route:{url}`)
	pcall(ui.invoke, "open_url", url)
end

function M.open(url: string, owner: string?, mods: Mods?)
	if not M.take(url, owner, mods) then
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

local function heading(url: string, label: string?, found: Where?): string?
	local dest = M.destination(url)
	if not dest then
		return nil
	end
	if found and found.preview then
		return locale.s("ds.links.preview_of", { host = dest, name = found.preview })
	elseif found and found.elsewhere then
		return locale.s("ds.links.elsewhere", { host = dest, device = found.elsewhere })
	end
	local written = if label then string.match(label, "^%s*(.-)%s*$") else nil
	if written == nil or written == "" or written == url or written == dest then
		return nil
	end
	return dest
end

local function web_entries(url: string, owner: string?, label: string?, found: Where?): { Entry }
	local out: { Entry } = {}
	local says = heading(url, label, found)
	if says then
		table.insert(out, { heading = says })
	end
	local own = M.gate ~= nil and is_http(url) and M.loopback(url) ~= nil
	table.insert(out, item("ds.links.open", "arrow-up-right", function()
		M.open(url, owner)
	end))
	if string.match(url, "^mailto:") then
		local address = string.match(url, "^mailto:([^?]*)") or url
		copy_item(out, "ds.links.copy_address", address)
		return out
	end
	if found and found.preview and M.system then
		table.insert(out, item("ds.links.open_preview", "global", function()
			M.open(url, owner, { alt = true })
		end))
	end
	local panel = M.panel
	if app_first() then
		if not M.system then
			copy_item(out, "ds.links.copy_link", url)
			return out
		end
		table.insert(out, item("ds.links.open_outside", "global", function()
			if own then
				M.open(url, owner, { cmd = true })
			else
				M.outside(url)
			end
		end))
	elseif panel and (M.panel_ready == nil or M.panel_ready(owner)) then
		table.insert(out, item("ds.links.open_in_panel", "split-columns", function()
			if own then
				M.open(url, owner, { alt = true })
			elseif panel(url, owner) then
				M.last:set(`app:{url}`)
			else
				M.outside(url)
			end
		end))
	end
	copy_item(out, "ds.links.copy_link", url)
	return out
end

function M.web_items(url: string, owner: string?, label: string?): Menu
	local gate = M.gate
	if gate and is_http(url) and M.loopback(url) then
		return {
			wait = function(done: (entries: { Entry }?) -> ())
				gate.where(url, owner, function(found: Where?)
					done(web_entries(url, owner, label, found))
				end)
			end,
		}
	end
	return web_entries(url, owner, label, nil)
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

function M.later(menu: Menu?): boolean
	return type(menu) == "table" and type((menu :: any).wait) == "function"
end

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

function M.menu_for(target: string, entries: (() -> Menu?)?): (e: PointerEvent) -> { Node }?
	return function(e: PointerEvent): { Node }?
		local list = if entries then entries() else nil
		if list == nil and M.web(target) then
			list = M.web_items(target)
		end
		if M.later(list) then
			return after_looking(e, list :: Later)
		end
		return MenuAt.show(e, list :: { Entry }?)
	end
end

return M
