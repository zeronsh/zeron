-- makes a link; the shell sets it. `opener(url, owner)` answers true when it
-- took the link, false to let it open outside. `owner` is the chat whose
-- panel the link belongs to (a lane's, a split pane's: not always the chat
-- on show); nil where the words have none (a plugin's), and the chat on
-- show is it.
--   Links.opener = function(url, owner) return panel.open_url(owner or session, url) end
--   Links.panel = function(url, owner) … end   the browser tab, whatever the setting
-- A click's keys (`Links.mods`: ds/markdown reads them from the span's
-- event; a middle click comes as ⌘-click): ⌘ opens a web link in the
-- system's browser whatever the setting, ⌥ in the app's browser tab.
--
--   span.on_click = function(e) return Links.take(url, owner, Links.mods(e)) end
--
-- What isn't a link (`Links.inert`: a scheme Zeron doesn't open, as
-- `slack://…` or `tel:…`; a web address that isn't sound: credentials in
-- it, a space, a `\`, a broken `%`) is drawn as words and has no menu but
-- Copy link (`Links.other(target)`); it never reaches an opener.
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

export type Mods = { cmd: boolean?, alt: boolean? }

M.opener = nil :: ((url: string, owner: string?) -> boolean)?
-- The app's browser tab beside what shows (or of `owner`'s panel), whatever
-- "Open links in" says: true when it took the link (nil: the app has none).
M.panel = nil :: ((url: string, owner: string?) -> boolean)?
-- Whether that tab can take one now (a chat or a page open, or `owner`);
-- without it, whenever there's `panel`.
M.panel_ready = nil :: ((owner: string?) -> boolean)?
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

-- What a web address never holds: control characters, a space (Unicode's
-- too: no-break, line and paragraph separators), `\`, a direction mark
-- (bidi controls, which spoof where a link goes). The host refuses the same
-- (zeron_proto::links::web `validate`), as UTF-8 bytes here.
local UNSOUND = {
	"[%c%s\\]",
	"\xC2[\x80-\x9F\xA0]",
	"\xE1\x9A\x80",
	"\xE2\x80[\x80-\x8A\x8E\x8F\xA8-\xAF]",
	"\xE2\x81[\x9F\xA6-\xA9]",
	"\xE3\x80\x80",
}

-- `n` groups of an IPv6 address's part (`last`: it may end in an IPv4 tail,
-- two groups), nil if a group is not one.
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

-- Whether a web address's authority (`host[:port]`, `[v6][:port]`) is one:
-- no credentials, a host that isn't empty and holds no `%`, a real IPv6 in
-- brackets, a port of 1 to 65535.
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

-- Whether a web or mail address is one to open: nothing in it unsound
-- (above), every `%` followed by two hex digits, a good authority for a web
-- one and an address for a mail one. The scheme in any case.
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

-- Whether `url` is an `http:` or `https:` one, as written in any case.
local function is_http(url: string): boolean
	return string.find(url, "^[Hh][Tt][Tt][Pp][Ss]?://") ~= nil
end

function M.web(url: string): boolean
	if not is_http(url) and string.find(url, "^[Mm][Aa][Ii][Ll][Tt][Oo]:") == nil then
		return false
	end
	return sound(url)
end

-- Whether `target` is not a link: it has a scheme Zeron doesn't open
-- (`slack://x`, `tel:1`, `javascript:…`; plan §7b), or is a web or mail
-- address that isn't sound. A path (`src/a.rs:12`, `Cargo.toml:12`,
-- `C:\x`) and a document's own (`#a`) have no scheme, so they are not this.
-- The schemes Zeron knows are its own (`zeron…`, `sandbox:`, `file:`), the
-- web's, and an editor's `vscode|cursor|windsurf://file/…`.
local EDITORS = { vscode = true, cursor = true, windsurf = true }
local ZERON_ROUTES = { "^//open/chat/", "^//settings/", "^//notification/" }
function M.inert(target: string): boolean
	local written, rest = string.match(target, "^(%a[%w+.%-]*):(.*)$")
	-- (One letter is a drive: a path.)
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
	-- Another scheme (`slack://x`, `tel:1`), unless it is a path with a place
	-- in it: `Cargo.toml:12`, `Makefile:3` (a dot, or a capital, as no scheme
	-- is written), or `Foo::bar`.
	if string.find(rest :: string, "^:") then
		return false
	elseif string.find(rest :: string, "^%d") and (string.find(written, "%.") or string.find(written, "%u")) then
		return false
	end
	return true
end

-- The keys a click held, as a span's `on_click` is told them (`cmd` the
-- platform's command key, Control off a Mac: a middle click comes as one).
-- nil when it held none that mean anything to a link.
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

-- its href stays shut), else the system's browser through `open_url`
-- (true too; a VM that may not open outside, a plugin's: false, and zgx opens
-- the href). Check the preference before the opener: a plugin can claim a link
-- before the shell reaches its browser fallback. `owner`: the chat whose
-- panel it belongs to. `mods`: ⌘ (or a middle click) opens it in the
-- system's browser whatever the setting (true: handled here, through the
-- host's `open_url`, which asks it sound), ⌥ in the app's browser tab, where
-- it has one.
function M.take(url: string, owner: string?, mods: Mods?): boolean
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
	-- No opener of the app's took it: the system's browser, through the host's
	-- `open_url` (which asks it sound), not zgx's own `href`, which doesn't.
	-- (A plugin's VM may not open outside: zgx's `href` it is.)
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

-- Opens a route inside the app (`zeron://settings/…`, `zeron://notification/…`):
-- the host's `open_url` takes it (Settings' page opens), as no browser's.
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

-- Copy link. A mail link's: Open, Copy address. `owner`: the chat whose
-- panel the link belongs to.
function M.web_items(url: string, owner: string?): { Entry }
	local out: { Entry } = { item("ds.links.open", "arrow-up-right", function()
		M.open(url, owner)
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
	elseif panel and (M.panel_ready == nil or M.panel_ready(owner)) then
		table.insert(out, item("ds.links.open_in_panel", "split-columns", function()
			if panel(url, owner) then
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
