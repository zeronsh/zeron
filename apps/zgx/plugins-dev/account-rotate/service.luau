local zeron = require("./zeron")("account-rotate")

local PROVIDER = "claude-code"
local BELOW = 10

local function least_left(row: any): number
	local least = 100
	for _, w in row.windows or {} do
		least = math.min(least, w.remaining)
	end
	return least
end

local function next_account(): (string?, string?)
	local accounts = zeron.accounts({ provider = PROVIDER }):await()
	local usage = zeron.usage({ provider = PROVIDER }):await()
	local left: { [string]: number } = {}
	for _, row in usage do
		left[row.account] = least_left(row)
	end
	local start = 1
	for i, a in accounts do
		if a.active then
			start = i
		end
	end
	for step = 1, #accounts - 1 do
		local a = accounts[(start - 1 + step) % #accounts + 1]
		if a.switchable and not a.active and (left[a.account] or 100) >= BELOW then
			return a.account, a.email
		end
	end
	return nil, nil
end

zeron.on("usage.threshold", function(e)
	local account, email = next_account()
	if not account then
		zeron.emit("stuck", { remaining = e.remaining, window = e.window })
		return
	end
	local done = zeron.switch_account({ provider = PROVIDER, account = account, when_idle = true }):await()
	zeron.emit("rotating", { status = done.status, to = email or account, window = e.window, remaining = e.remaining })
end, { below = BELOW, provider = PROVIDER })

zeron.on("account.switched", function(e)
	if e.by and e.by.plugin == "account-rotate" then
		zeron.emit("rotated", { to = e.email or e.account })
	end
end, { provider = PROVIDER })
