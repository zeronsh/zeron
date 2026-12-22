--!nonstrict
-- Ties lane 20's agent grants to browser_live's policy (lane 19 owns the
-- policy; lane 20's relay checks it again). Whenever a session's consent must
-- end (it went live, was replaced or frozen, moved to present or Play or
-- back, lost the focus, or its page left its origin), every grant lane 20's
-- dom_session holds for that session goes, whatever origin it was given on.
-- Required once by tab/browser.luau; a no-op without lane 20.
local Live = require("./browser_live")

local M = {}

function M.revoke(sess: any, _url: string?, dom: any?)
	local D = dom
	if D == nil then
		local ok, m = pcall(function()
			return require("./dom_session")
		end)
		D = if ok then m else nil
	end
	if type(D) ~= "table" or type(D.agents) ~= "table" or type(D.set_agents) ~= "function" then
		return
	end
	local key = tostring(sess.key)
	for origin, who in table.clone(D.agents) do
		-- (lane 20 keys grants "key" or "key@epoch")
		if type(who) == "string" and (who == key or string.sub(who, 1, #key + 1) == key .. "@") then
			pcall(D.set_agents, origin, false)
		end
	end
end

M.off = Live.on_revoke(function(sess: any, url: string?)
	M.revoke(sess, url, nil)
end)

return M
