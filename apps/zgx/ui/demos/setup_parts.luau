local ds = require("@ds")

local M = {}

M.account = ui.state("ex_setup_account", "in")

function M.signed_in(): boolean
	return M.account:get() == "in"
end

function M.count(): number
	return if M.signed_in() then 4 else 3
end

M.EMAIL = "mara@halcyon.dev"
M.DEVICE = "Mara's MacBook Pro"

function M.account_switch(): Node
	return ds.Segmented {
		value = M.account,
		label = "Account",
		options = { { value = "in", label = "Signed in" }, { value = "out", label = "Signed out" } },
	}
end

function M.counted(build: (count: number) -> Node): Node
	return ui.presence(function(): string
		return M.account:get()
	end, function(key: string): Node
		return build(if key == "in" then 4 else 3)
	end, { w_full = true, h_full = true })
end

return M
