local tokens = require("@self/mention_tokens")

local M = {}

local in_place: boolean? = nil
local function native(s: any): boolean
	if in_place == nil then
		in_place = pcall(function()
			return s:sub(1, 0)
		end)
	end
	return in_place :: boolean
end

function M.track(s: any)
	s:len()
end

function M.size(s: any): number
	return if native(s) then s:len() else #(s:get() :: string)
end

function M.sub(s: any, i: number, j: number?): string
	return if native(s) then s:sub(i, j) else string.sub(s:get(), i, j)
end

local HEAD = 256

function M.has_text(s: any): boolean
	if not native(s) then
		return string.find(s:get(), "%S") ~= nil
	end
	if string.find(s:sub(1, HEAD), "%S") then
		return true
	end
	return s:len() > HEAD and string.find(s:get(), "%S") ~= nil
end

function M.holds(s: any, text: string): boolean
	if not native(s) then
		return string.find(s:get(), text, 1, true) ~= nil
	end
	return (s:count(text, { limit = 1 })) > 0
end

function M.multiline(s: any): boolean
	return #s:find("\n", { limit = 1 }) > 0
end

local NEAR = 1024

function M.token(s: any, caret: number): tokens.Token?
	if not native(s) then
		return tokens.token(s:get(), caret)
	end
	local lo = math.max(1, caret - NEAR + 1)
	local near = s:sub(lo, caret + NEAR)
	if tokens.token(near, caret - lo + 1) == nil then
		local fence = string.find(near, "```", 1, true)
		if fence == nil or fence > caret - lo + 1 then
			return nil
		end
	end
	return tokens.token(s:get(), caret)
end

function M.end_token(s: any): tokens.Token?
	if not native(s) then
		local text: string = s:get()
		return tokens.token(text, #text)
	end
	return M.token(s, s:len())
end

return M
