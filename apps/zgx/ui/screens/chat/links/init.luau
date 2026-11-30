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
--     open(target, mods?),        a click: resolved and opened (open.luau)
--     open_path(target, mods?),   the same for a tool row's path (ds/activity;
--                                 the exact path, no lookup)
--     link_menu(target),          a link's context menu (the chat's own
--                                 screens/chat/link_menu until T1d4)
--     link_chip(target),          a file or skill drawn as a chip
--                                 (screens/chat/link_chips, likewise)
--   }
--
-- Not yet (their tasks add them here): `code_links` (T1f), `link_tip` and
-- ds/activity's `path_tip` (T1d4).
--
-- `ctx`: a Ctx (context.luau) or a function giving one, read at each use
-- (a page that follows the session on show: its Ctx is built again only
-- when what it holds changes, so it is one table meanwhile). `opts.session`:
-- the session record the old menu and chips read (`harness`, …); without
-- it, one made of the Ctx.
--
--   Links.for_view(function()
--     return Context.build(store.session:peek())
--   end, { session = function() return store.session:peek() end })
--
-- Modules beside it: context (what links resolve against), open (a click),
-- cache (what they resolved to), api (the host calls).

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
	open: (target: string, mods: Open.Mods?) -> (),
	open_path: (target: string, mods: Open.Mods?) -> (),
	link_menu: (target: string) -> { any }?,
	link_chip: (target: string) -> { file: boolean?, skill: string? }?,
}

function M.for_view(ctx: Context.Ctx | () -> Context.Ctx?, opts: { session: (() -> any?)? }?): View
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
	local function open(target: string, mods: Open.Mods?)
		Open.open(target, current(), mods)
	end
	return {
		owner = if type(ctx) == "function" then nil else (ctx :: Context.Ctx).owner,
		owner_of = function(): string?
			local c = current()
			return if c then c.owner else nil
		end,
		open = open,
		open_path = function(target: string, mods: Open.Mods?)
			Open.open(target, current(), mods, "tool")
		end,
		link_menu = LinkMenu(open, session),
		link_chip = LinkChips(session),
	}
end

return M
