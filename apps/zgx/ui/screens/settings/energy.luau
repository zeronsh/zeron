-- Energy saving is separate from Reduce motion and the surface preference:
-- it never rewrites either.
local ds = require("@ds")
local motion = require("@ds/motion")
local material = require("@ds/material")
local host = require("@app/screens/settings/host")
local search = require("@app/screens/settings/search")
local M = {}

M.mode = ui.state("settings_energy_mode", "onBattery")
M.on_battery = ui.state("settings_energy_battery", false)
M.low_power = ui.state("settings_energy_low_power", false)
M.transparency = ui.state("settings_energy_transparency", false)
M.problem = ui.state("settings_energy_problem", "")

M.active = ui.computed(function(): boolean
	local mode = M.mode:get()
	return mode == "on" or (mode == "onBattery" and (M.on_battery:get() or M.low_power:get()))
end)
M.opaque = ui.computed(function(): boolean
	return M.active:get() and not M.transparency:get()
end)

-- The design system has no dependency on the app or its host. These two
-- short hooks leave standalone fixtures and plugin sandboxes alone.
local dm, surfaces = motion :: any, material :: any
dm.energy_saving = M.active
surfaces.energy_opaque = M.opaque

local function took(answer: any)
	if type(answer) ~= "table" then return end
	if answer.mode == "off" or answer.mode == "on" or answer.mode == "onBattery" then M.mode:set(answer.mode) end
	M.on_battery:set(answer.on_battery == true)
	M.low_power:set(answer.low_power == true)
	M.transparency:set(answer.transparency == true)
	M.problem:set("")
end

local ok, shared = pcall(ui.shared, "app.energy", { mode = "onBattery", on_battery = false, low_power = false, transparency = false })
if ok and shared then
	ui.effect(function()
		took(shared:get())
	end)
end

function M.refresh()
	local fine, promise = pcall(host.call, "app.energy.get")
	if fine and promise then promise:after(took, function() end) end
end

ui.effect(function()
	if ui.window.active:get() ~= false then M.refresh() end
end)

local function change(args: any, rollback: () -> ())
	local function failed(error: any)
		rollback()
		M.problem:set(if type(error) == "table" and type(error.message) == "string" then error.message else "Couldn't save energy settings.")
	end
	local fine, promise = pcall(host.call, "app.energy.set", args)
	if fine and promise then promise:after(took, failed) else failed(nil) end
end

local chosen = {
	get = function(_) return M.mode:get() end,
	peek = function(_) return M.mode:peek() end,
	set = function(_, mode: string)
		local before = M.mode:peek()
		M.mode:set(mode)
		change({ mode = mode }, function() M.mode:set(before) end)
	end,
}

function M.description(): string
	if M.problem:get() ~= "" then return M.problem:get() end
	local source = if M.on_battery:get() then "On battery." else "Connected to power."
	if M.low_power:get() then source ..= " System Low Power Mode is on." end
	return source .. (if M.active:get() then " Energy saving is on." else " Energy saving is off.")
end

function M.Section(): Node
	return ds.Settings.Section {
		title = "Energy saving",
		description = "Calmer UI transitions and solid surfaces. Your normal motion and transparency choices are restored when energy saving turns off.",
		ds.Settings.Group {
			search.anchor("energy_saving", ds.Settings.Row {
				label = "Energy saving",
				description = M.description,
				control = ds.Select {
					value = chosen :: any,
					name = "Energy saving",
					w = 160,
					options = {
						{ value = "off", label = "Off" },
						{ value = "onBattery", label = "On battery" },
						{ value = "on", label = "Always" },
					},
				},
			}),
			search.anchor("energy_transparency", ds.Settings.Row {
				label = "Keep transparency",
				description = "Keep frosted surfaces while energy saving is on. macOS Reduce transparency and your Appearance setting still take priority.",
				control = ds.Switch {
					value = M.transparency,
					label = "Keep transparency",
					on_change = function(on: boolean)
						change({ transparency = on }, function() M.transparency:set(not on) end)
					end,
				},
			}),
		},
	}
end

return M
