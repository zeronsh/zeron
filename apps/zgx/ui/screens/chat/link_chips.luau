-- What a chat's reply draws a link as (ds/markdown `link_chip`), rather than as a link: one of its agent's skills (a link to its SKILL.md, wherever the agent keep

local FileLinks = require("@app/screens/chat/file_links")
local ChatLinks = require("@app/screens/chat/chat_links")
local Invocations = require("@app/screens/chat/invocations")

-- Whether `label` names the file `target` links to, as a path does: the
-- same file (its path, or a tail of it from a folder, `a.rs` for
-- `src/a.rs`) and, where the label has a place in it (`:12`, `#L12`), the
-- same place.
local function names(label: string, target: string, root: string?): boolean
	local to = FileLinks.resolve(target, root)
	local said = FileLinks.resolve(label, root)
	if not to or not said then
		return false
	end
	local function plain(path: string): string
		return (string.gsub(string.gsub(path, "^%./", ""), "/+$", ""))
	end
	if (said.line ~= nil and said.line ~= to.line) or (said.column ~= nil and said.column ~= to.column) or (said.end_line ~= nil and said.end_line ~= to.end_line) then
		return false
	end
	local want, got = plain(to.path), plain(said.path)
	return got == "" or want == got or string.sub(want, -#got - 1) == "/" .. got
end

type Chip = { file: boolean?, skill: string?, chat: { title: string?, unresolved: boolean? }? }

return function(session: () -> any?): (target: string, label: string?) -> Chip?
	return function(target: string, label: string?): Chip?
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
		local root = if s then s.cwd else nil
		if FileLinks.chip(target, root) and (label == nil or string.match(target, "^zeron%-file:") ~= nil or names(label, target, root)) then
			return { file = true }
		end
		return nil
	end
end
