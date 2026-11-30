-- A chat's links' context menus where they aren't the web's (ds/markdown's `link_menu`; ds/links makes the entries): a chat mentioned   Open, Copy link (its Zeron

local Links = require("@ds/links")
local ChatLinks = require("@app/screens/chat/chat_links")
local Context = require("@app/screens/chat/links/context")
local Menu = require("@app/screens/chat/links/menu")
local Open = require("@app/screens/chat/links/open")

return function(open: (target: string) -> (), session: () -> any?, ctx_of: (() -> Context.Ctx?)?, source: string?): (target: string) -> Links.Menu?
	return function(target: string): Links.Menu?
		local chat = ChatLinks.chip_id(target)
		if chat then
			-- (A chat that isn't there any more has nothing to open or to link:
			-- the message's own menu shows.)
			if ChatLinks.listed(chat) == nil then
				return {}
			end
			return Menu.chat(chat, function()
				open(target)
			end)
		end
		if Links.web(target) then
			return nil
		end
		local ctx = if ctx_of then ctx_of() else Context.build(session())
		return Open.menu(target, ctx, source)
	end
end
