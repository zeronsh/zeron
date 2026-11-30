-- What a chat's reply draws a link as (ds/markdown `link_chip`), rather than as a link: one of its agent's skills (a link to its SKILL.md, wherever the agent keep

local FileLinks = require("@app/screens/chat/file_links")
local ChatLinks = require("@app/screens/chat/chat_links")
local Invocations = require("@app/screens/chat/invocations")

type Chip = { file: boolean?, skill: string?, chat: { title: string?, unresolved: boolean? }? }

return function(session: () -> any?): (target: string) -> Chip?
	return function(target: string): Chip?
		local chat = ChatLinks.chip_id(target)
		if chat then
			-- (Read as a state: the chip follows the chat's renaming.)
			local found = ChatLinks.listed(chat)
			if found == nil then
				return { chat = { unresolved = true } }
			end
			-- (A list still loading says nothing yet; an untitled chat keeps
			-- the words the link was written with.)
			return { chat = { title = if found and string.find(found.title, "%S") then ChatLinks.title(found.title) else nil } }
		end
		local s = session()
		local place: Invocations.Target? = if s and s.id then { chat = s.id, device = s.device } else nil
		local skill = Invocations.skill_of(target, if s then s.harness else nil, place)
		if skill then
			return { skill = skill }
		end
		if FileLinks.chip(target, if s then s.cwd else nil) then
			return { file = true }
		end
		return nil
	end
end
