
local Links = require("@ds/links")
local Context = require("@app/screens/chat/links/context")
local Open = require("@app/screens/chat/links/open")
local LinkMenu = require("@app/screens/chat/link_menu")
local LinkChips = require("@app/screens/chat/link_chips")
local Cache = require("@app/screens/chat/links/cache")
local Code = require("@app/screens/chat/links/code")
local Agent = require("@app/screens/chat/links/agent")

local M = {}

M.context = Context
M.open = Open

export type CodeView = {
	links: (texts: { string }) -> any,
	epoch: () -> string,
	open: (target: string, mods: Open.Mods?) -> (),
	menu: (target: string) -> Links.Menu?,
}

export type View = {
	owner: string?,
	owner_of: () -> string?,
	web_owner: () -> string?,
	open: (target: string, mods: Open.Mods?, source: string?) -> (),
	open_path: (target: string, mods: Open.Mods?) -> (),
	link_menu: (target: string) -> Links.Menu?,
	path_menu: (target: string) -> Links.Menu?,
	open_code: (target: string, mods: Open.Mods?) -> (),
	code_menu: (target: string) -> Links.Menu?,
	code_tip: (target: string) -> any,
	code_links: (texts: { string }) -> any,
	code_epoch: () -> string,
	code: CodeView,
	busy: () -> string,
	link_chip: (target: string, label: string?) -> { file: boolean?, skill: string?, chat: { title: string?, unresolved: boolean? }? }?,
	link_tip: (target: string, label: string?) -> any,
	path_tip: (target: string) -> any,
	of_reply: (reply: string) -> View,
}

export type ViewOptions = {
	session: (() -> any?)?,
	before: ((ctx: Context.Ctx?, target: string) -> ())?,
	messages: (() -> { any })?,
}

function M.for_view(ctx: Context.Ctx | () -> Context.Ctx?, opts: ViewOptions?): View
	local kept: Context.Ctx? = nil
	local function current(): Context.Ctx?
		if type(ctx) ~= "function" then
			return ctx :: Context.Ctx
		end
		local now = (ctx :: () -> Context.Ctx?)()
		if not Context.same(kept, now) then
			kept = now
		end
		return kept
	end
	local made: any, made_for: Context.Ctx? = nil, nil
	local session = if opts and opts.session
		then opts.session :: () -> any?
		else function(): any?
			local c = current()
			if not c then
				return nil
			end
			if made_for ~= c then
				made_for = c
				made = { id = c.owner, cwd = c.root, device = c.device }
			end
			return made
		end
	local before = if opts then opts.before else nil
	local function open(target: string, mods: Open.Mods?, source: string?)
		local c = current()
		if before then
			before(c, target)
		end
		Open.open(target, c, mods, source)
	end
	local function open_path(target: string, mods: Open.Mods?)
		local c = current()
		if before then
			before(c, target)
		end
		Open.open(target, c, mods, "tool")
	end
	local function open_code(target: string, mods: Open.Mods?)
		local c = current()
		if before then
			before(c, target)
		end
		Open.open(target, c, mods, "code")
	end
	local function code_links(texts: { string }): any
		local c = current()
		return if c then Code.links(c, texts) else nil
	end
	local function code_epoch(): string
		local c = current()
		return if c then `{c.owner}|{c.device or ""}|{c.root or ""}|{Cache.epoch(c)}` else ""
	end
	local code_menu = LinkMenu(open_code, session, current, "code")
	local messages = if opts then opts.messages else nil
	local view: View
	local function of_reply(reply: string): View
		if not messages then
			return view
		end
		local base: Context.Ctx? = nil
		local derived: Context.Ctx? = nil
		local derived_key = ""
		return M.for_view(function(): Context.Ctx?
			local c = current()
			if not c then
				return nil
			end
			local cmds, key = Agent.cmds(c.owner, (messages :: () -> { any })(), reply)
			if derived and base == c and derived_key == key then
				return derived
			end
			base, derived_key = c, key
			derived = Context.with(c, cmds, key)
			return derived
		end, { session = if opts then opts.session else nil, before = before })
	end
	view = {
		owner = if type(ctx) == "function" then nil else (ctx :: Context.Ctx).owner,
		owner_of = function(): string?
			local c = current()
			return if c then c.owner else nil
		end,
		web_owner = function(): string?
			return Open.web_owner(current())
		end,
		open = open,
		open_path = open_path,
		open_code = open_code,
		code_menu = code_menu,
		code_tip = function(target: string): any
			return Open.tip(target, current(), "code")
		end,
		code_links = code_links,
		code_epoch = code_epoch,
		code = { links = code_links, epoch = code_epoch, open = open_code, menu = code_menu },
		busy = function(): string
			return Open.busy:get()
		end,
		link_menu = LinkMenu(open, session, current),
		path_menu = LinkMenu(open, session, current, "tool"),
		link_chip = LinkChips(session),
		link_tip = function(target: string, label: string?): any
			return Open.tip(target, current(), nil, label)
		end,
		path_tip = function(target: string): any
			return Open.tip(target, current(), "tool")
		end,
		of_reply = of_reply,
	}
	return view
end

return M
