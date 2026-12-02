-- Keep Mac awake setting (macOS). The Rust host owns the preference and pmset;
-- this component only requests changes when switched by the user. Missing host
-- calls in fixtures are harmless and never simulate administrator access.
local ds = require("@ds")
local host = require("@app/screens/settings/host")
local search = require("@app/screens/settings/search")
local M = {}

M.enabled = ui.state("settings_awake_enabled", false)
M.supported = ui.state("settings_awake_supported", true)
M.working = ui.state("settings_awake_working", false)
M.holding = ui.state("settings_awake_holding", false)
M.busy = ui.state("settings_awake_busy", false)
M.problem = ui.state("settings_awake_problem", "")

local function took(answer: any)
	if type(answer) ~= "table" then return end
	M.enabled:set(answer.enabled == true)
	M.supported:set(answer.supported ~= false)
	M.working:set(answer.working == true)
	M.holding:set(answer.holding == true)
	M.busy:set(answer.busy == true)
	M.problem:set(if type(answer.error) == "string" then answer.error else "")
end

local ok_shared, shared = pcall(ui.shared, "app.awake", nil :: any)
if ok_shared and shared then
	ui.effect(function()
		took(shared:get())
	end)
end

function M.refresh()
	local ok, promise = pcall(host.call, "app.awake.get")
	if ok and promise then promise:after(took, function() end) end
end

local function change(on: boolean)
	local before = not on
	if M.busy:peek() then M.enabled:set(before); return end
	M.busy:set(true)
	local function failed(error: any)
		M.enabled:set(before)
		M.busy:set(false)
		M.problem:set(if type(error) == "table" and type(error.message) == "string" then error.message else "Keep awake isn't available in this preview.")
	end
	local ok, promise = pcall(host.call, "app.awake.set", { enabled = on })
	if ok and promise then promise:after(took, failed) else failed(nil) end
end

function M.description(): string
	if M.problem:get() ~= "" then return M.problem:get() end
	if not M.supported:get() then return "Available on macOS only." end
	if M.busy:get() then return "Applying. macOS may ask for administrator permission the first time." end
	if M.holding:get() then
		return if M.working:get() then "Keeping this Mac awake while local agents work." else "Work finished. Normal sleep returns in 20 seconds unless work resumes."
	end
	return "Local agents, subagents and background processes keep working, even with the lid closed. The built-in display sleeps separately; external monitors are left alone. Normal sleep returns 20 seconds after work ends."
end

function M.Section(): Node
	M.refresh()
	return ds.Settings.Section {
		title = "Power",
		description = "Keep awake changes system sleep only while there is fresh work on this Mac. A crash watchdog restores sleep, and a sleep setting held by another app is never changed.",
		ds.Settings.Group {
			search.anchor("keep_awake", ds.Settings.Row {
				label = "Keep Mac awake",
				description = M.description,
				control = ui.show(M.supported, ds.Switch { value = M.enabled, label = "Keep Mac awake", on_change = change }),
			}),
		},
	}
end

return M
