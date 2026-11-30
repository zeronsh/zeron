-- A lane's links (plan §1, §6.1): a side chat's or a subagent's transcript, in
-- a tab of a chat's panel (screens/chat/lane_tab), or a pane of a split.
-- What it names is resolved and opened as its **owner's**: the chat the words
-- are about, never just the chat whose page happens to be on show.
--
--   Lane.view(lane, messages?)   links.for_view's callbacks (`open`,
--       `open_path`, `link_menu`, `path_menu`, `path_tip`, `link_chip`,
--       `of_reply`) for the lane; `messages`: its transcript, for the
--       commands the agent ran above a reply
--   Lane.owner(lane) -> owner, panel                      who owns them, and
--       whose panel they open in (session records; panel nil: the owner's)
--
-- `lane`: `kind` "side_chat" | "subagent"; `chat`, the lane's own chat (a
-- subagent's is its ref, no chat of its own); `parent`, the chat a subagent
-- belongs to (its tab's `data.parent`), `parent_session` its record
-- (`{ id, cwd?, device? }`: `data.parent_session`, kept by the tab as it is
-- opened from a side chat, whose folder and device are not the page's);
-- `split`, a pane of the split page
-- (a chat of its own, with its own panel); `session()`, the lane's own
-- session record as the host publishes it (nil before it has one: an unsent
-- side chat, a subagent).
--
-- The owner, and the panel:
--   a split's pane     itself; its own panel, which shows as the pane is
--                      focused (a link opened brings it on show first, as a
--                      file in it always did, unless it is a web link or a
--                      chat's, which don't open there)
--   a side chat        itself, its folder and device: what its replies
--                      write is relative to where it works. It has no panel
--                      (the page can't be on a side chat: only the chats the
--                      sessions list holds are), so its files open in the
--                      panel it is a tab of, the chat on show's, as that
--                      panel's own paths when it reads the same folder, as
--                      read-only `file` tabs by their whole path when not
--                      (links/open: `ctx.panel`, `ctx.in_panel`)
--   an unsent side chat  the chat on show (no folder of its own yet)
--   a subagent         the chat it belongs to (the shipping app: "links in a
--                      subagent transcript belong to its containing
--                      conversation"; the ref has no folder or panel): the
--                      chat on show, or, spawned in a side chat's tab, that
--                      side chat (`parent_session`), opened as one is: in the
--                      panel it is a tab of
--
-- A split's pane is focused before a link in it is looked up, not after
-- (§6.1: "focus the pane, then open"): its panel is the chat's own, which
-- shows only as it is the chat on show, and what is looked up for the link
-- is the chat's, whichever pane was clicked.

local Links = require("@app/screens/chat/links")
local Context = require("@app/screens/chat/links/context")
local ChatLinks = require("@app/screens/chat/chat_links")
local DsLinks = require("@ds/links")
local route = require("@app/screens/shell/route")

local M = {}

export type Lane = {
	kind: string,
	chat: string,
	parent: string?,
	parent_session: any?,
	split: boolean?,
	session: () -> any?,
}

-- The chat on show, as the page's route has it (the panel a lane's tab is in).
local function shown(): any
	return route.session:peek()
end

-- The owner and the panel's chat of a lane (see above).
function M.owner(lane: Lane): (any, any)
	local on_show = shown()
	if lane.kind == "subagent" then
		local kept = lane.parent_session
		if type(kept) == "table" and type(kept.id) == "string" then
			-- (Spawned in a side chat's tab: that chat's folder and device; the
			-- chat on show's record, if it is that chat, is the live one.)
			if on_show and on_show.id == kept.id then
				return on_show, nil
			end
			return kept, on_show
		end
		local parent = lane.parent or (if on_show then on_show.id else nil)
		if not parent then
			return nil, nil
		end
		return if on_show and on_show.id == parent then on_show else { id = parent }, nil
	end
	local own = lane.session()
	if own and (own.state == "missing" or own.id ~= lane.chat) then
		own = nil
	end
	if lane.split then
		return own or { id = lane.chat }, nil
	end
	-- (Not yet sent: the chat on show's.)
	if not own then
		return on_show, nil
	end
	return own, on_show
end

function M.view(lane: Lane, messages: (() -> { any })?): Links.View
	local function owner(): any
		return (M.owner(lane))
	end
	return Links.for_view(function(): Context.Ctx?
		local o, panel = M.owner(lane)
		return Context.build(o, { panel = panel })
	end, {
		session = owner,
		messages = messages,
		-- (A split's pane: focused first, its panel being the chat's own.)
		before = if lane.split
			then function(ctx: Context.Ctx?, target: string)
				if not ctx or DsLinks.web(target) or ChatLinks.id_of(target) then
					return
				end
				local on_show = shown()
				if not on_show or on_show.id ~= ctx.owner then
					route.open_session(ctx.owner)
				end
			end
			else nil,
	})
end

return M
