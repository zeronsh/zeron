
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

local function shown(): any
	return route.session:peek()
end

function M.owner(lane: Lane): (any, any)
	local on_show = shown()
	if lane.kind == "subagent" then
		local kept = lane.parent_session
		if type(kept) == "table" and type(kept.id) == "string" then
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
