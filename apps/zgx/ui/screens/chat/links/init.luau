-- One transcript's links, as a view hands them to ds/markdown and ds/activity
-- (plan §16.4): `for_view(ctx)` returns the callbacks, all optional for a
-- reader of them (a plugin's VM without them keeps the old behaviour).
--
--   Links.for_view(ctx, opts?) -> {
--     owner,                      the chat that owns the words (ds/markdown's
--                                 `ctx.owner`): a string, for a `ctx` that is
--                                 one Ctx; nil for a function (its owner can
--                                 change: ask `owner_of()`)
--     owner_of(),                 the owner now
--     web_owner(),                the chat whose panel a web link opens in (a
--                                 transcript's `link_owner`; ds/markdown's
--                                 `owner`): the owner, or the chat a lane
--                                 is a tab of
--     open(target, mods?, source?), a click: resolved and opened (open.luau);
--                                 `source`: "href" (the default), "code" or "tool"
--     open_path(target, mods?),   the same for a tool row's path (ds/activity;
--                                 the exact path, no lookup)
--     link_menu(target),          a link's context menu (screens/chat/link_menu
--                                 by Open.menu): its entries, or a
--                                 `Links.Later` while the host says what
--                                 the link names
--     path_menu(target),          the same for a tool row's path (ds/activity),
--                                 resolved as `open_path` does (source "tool")
--     link_chip(target),          a file, a skill or a chat drawn as a chip
--                                 (screens/chat/link_chips)
--     open_code(target, mods?),   the same for an inline code the host found
--                                 to be a path (source "code": the cache
--                                 `code_links` filled)
--     code_menu(target)           its context menu, as `link_menu` (source "code")
--     code_tip(target)            its tooltip, as `link_tip`
--     code_links(texts),          §16.4: a promise of `{ [text] = Resolution }`
--                                 for a reply's inline codes, one
--                                 `links.resolve` for what the cache doesn't
--                                 know (code.luau); nil without a chat
--     code_epoch(),               a word that changes when the owner's folder
--                                 does (read as a state): what `code_links`
--                                 said may then be asked again
--     code,                       `code_links`, `code_epoch`, `open_code` and
--                                 `code_menu` as one table (`links`, `epoch`,
--                                 `open`, `menu`: ds/markdown's `code`)
--     busy(),                     the target a click is waiting for past 300
--                                 ms, "" when none (a view marks its cursor
--                                 busy by it; read as a state)
--     link_tip(target, label?),   a promise of a link's tooltip text
--                                 (Open.tip; its first line is what the link
--                                 names, a second a quieter word on how it
--                                 was found), nil for none. A web link's:
--                                 its host (bold), its address, and where
--                                 localhost goes for its chat; `label`: the
--                                 words it is written with
--     path_tip(target),           the same for a tool row's path (ds/activity)
--     of_reply(id),               this view for one reply: its context with
--                                 the commands the agent ran above it
--                                 (`agent_cmds`, links/agent), so a path it
--                                 wrote short is looked for where the agent
--                                 had moved to; ds/transcript's `link_reply`.
--                                 Without `opts.messages`, the view itself
--   }
--
-- `link_tip` (and `code_tip`) is not drawn yet: a span of ds/markdown has
-- no tooltip or hover event in the pinned zgx, so nothing calls it for a
-- Markdown link until zgx has them; ds/activity's rows (`path_tip`) are
-- nodes and can show it (T1d2).
--
-- `opts.messages`: the chat's transcript as the page has it (a function, read
-- when a reply's commands are asked for), for `of_reply`.
--
-- `ctx`: a Ctx (context.luau) or a function giving one, read at each use
-- (a page that follows the session on show: its Ctx is built again only
-- when what it holds changes, so it is one table meanwhile). `opts.session`:
-- the session record the old menu and chips read (`harness`, …); without
-- it, one made of the Ctx. `opts.before(ctx, target)`: called as a click
-- (or a menu's Open) begins, before anything is looked up (a lane brings its
-- chat on show: links/lane).
--
--   Links.for_view(function()
--     return Context.build(store.session:peek())
--   end, { session = function() return store.session:peek() end })
--
-- Modules beside it: context (what links resolve against), open (a click),
-- cache (what they resolved to), api (the host calls), lane (a side chat's,
-- a subagent's or a split pane's: whose they are).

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

-- What ds/markdown draws inline code as links by (its `code`).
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
		-- (Which chat's folder, on which device, and its frames.)
		return if c then `{c.owner}|{c.device or ""}|{c.root or ""}|{Cache.epoch(c)}` else ""
	end
	local code_menu = LinkMenu(open_code, session, current, "code")
	local messages = if opts then opts.messages else nil
	local view: View
	-- This view for one reply: its Ctx is this one's with the commands above
	-- the reply (the same table while neither changes).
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
