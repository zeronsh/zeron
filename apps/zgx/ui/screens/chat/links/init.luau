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
--     open(target, mods?),        a click: resolved and opened (open.luau)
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
--     link_tip(target),           a promise of a link's tooltip text
--                                 (Open.tip; its first line is what the link
--                                 names, a second a quieter word on how it
--                                 was found), nil for none
--     path_tip(target),           the same for a tool row's path (ds/activity)
--   }
--
-- Not yet (their tasks add them here): `code_links` (T1f). `link_tip` is
-- not drawn yet: a span of ds/markdown has no tooltip or hover event in the
-- pinned zgx, so nothing calls it for a Markdown link until zgx has them;
-- ds/activity's rows (`path_tip`) are nodes and can show it (T1d2).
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

local M = {}

M.context = Context
M.open = Open

export type View = {
	owner: string?,
	owner_of: () -> string?,
	web_owner: () -> string?,
	open: (target: string, mods: Open.Mods?) -> (),
	open_path: (target: string, mods: Open.Mods?) -> (),
	link_menu: (target: string) -> Links.Menu?,
	path_menu: (target: string) -> Links.Menu?,
	link_chip: (target: string) -> { file: boolean?, skill: string?, chat: { title: string?, unresolved: boolean? }? }?,
	link_tip: (target: string) -> any,
	path_tip: (target: string) -> any,
}

export type ViewOptions = { session: (() -> any?)?, before: ((ctx: Context.Ctx?, target: string) -> ())? }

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
	local function open(target: string, mods: Open.Mods?)
		local c = current()
		if before then
			before(c, target)
		end
		Open.open(target, c, mods)
	end
	local function open_path(target: string, mods: Open.Mods?)
		local c = current()
		if before then
			before(c, target)
		end
		Open.open(target, c, mods, "tool")
	end
	return {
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
		link_menu = LinkMenu(open, session, current),
		path_menu = LinkMenu(open, session, current, "tool"),
		link_chip = LinkChips(session),
		link_tip = function(target: string): any
			return Open.tip(target, current())
		end,
		path_tip = function(target: string): any
			return Open.tip(target, current(), "tool")
		end,
	}
end

return M
