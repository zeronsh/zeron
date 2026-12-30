local zeron = require("./zeron")("account-pin")

local PROVIDER = "claude-code"

local function fewest(): (string?, string?)
	local accounts = zeron.accounts({ provider = PROVIDER }):await()
	local count: { [string]: number } = {}
	for _, pin in zeron.pins({ provider = PROVIDER }):await() do
		count[pin.account] = (count[pin.account] or 0) + 1
	end
	local best: any = nil
	for _, a in accounts do
		if a.pinnable and not a.signed_out and (best == nil or (count[a.account] or 0) < (count[best.account] or 0)) then
			best = a
		end
	end
	if best == nil then
		return nil, nil
	end
	return best.account, best.email
end

zeron.on("run.preparing", function(e)
	local account, email = fewest()
	if account == nil then
		return nil
	end
	zeron.emit("pinned", { chat = e.chat, to = email or account })
	return { account = account }
end, { provider = PROVIDER })

zeron.on("account.unpinned", function(e)
	if e.reason == "removed" then
		zeron.emit("lost", { account = e.account, chat = e.chat })
	end
end, { provider = PROVIDER })
