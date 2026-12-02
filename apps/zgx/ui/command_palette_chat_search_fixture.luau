-- Async chat message hits in the command palette (In Chats), with snippet
-- highlights and scope filtering, for tests/command_palette_chat_search.test.luau.

ui.theme.strict("warn")
local ds = require("@ds")
ds.setup()
local CommandPalette = require("@ds/command_palette")

local picked = ui.state("test_chat_search_picked", "")

local items: { CommandPalette.Item } = {
	{
		id = "session:c1",
		label = "Deploy checklist",
		section = "Sessions",
		session = { time = 1700000000, project = "api" },
		run = function()
			picked:set("session:c1")
		end,
	},
}

local function search(query: string): any
	if query == "" then
		return nil
	end
	return {
		after = function(_, ok: (any) -> ())
			if string.find("restart the gateway", string.lower(query), 1, true) then
				ok({
					{
						id = "chat-msg:c1:m9",
						label = "Deploy checklist",
						section = "In Chats",
						scope = "sessions",
						session = {
							time = 1700000000,
							project = "api",
							snippet = "Please restart the gateway before release",
						},
						matches = { snippet = { 20, 21, 22, 23, 24, 25, 26 } },
						run = function()
							picked:set("chat-msg:c1:m9")
						end,
					},
				})
			else
				ok({})
			end
		end,
	}
end

local open = ui.state("test_palette_open", true)
local root: CommandPalette.Page = {
	id = "root",
	title = "Zeron",
	items = items,
	search = search,
	scopes = true,
}

return CommandPalette {
	open = open,
	root = root,
	recent = ui.state("test_palette_recent", {} :: { string }),
}
